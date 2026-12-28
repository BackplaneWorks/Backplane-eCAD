//! KiCad's Append Board: another board file is put on the open one, with its nets and layers.
use super::*;

/// What is said while it hangs on the pointer, before the click commits it (Esc cancels).
pub(super) fn hint(name: &str, got: &crate::engine::Appended, older: bool) -> String {
    let (was, now) = got.copper;
    let mut notes = vec![];
    if now > was {
        notes.push(format!("This board goes from {was} to {now} copper layers. Look at the stackup in Board Setup then"));
    }
    if !got.layers_added.is_empty() {
        notes.push(format!("Added layers: {}", got.layers_added.join(", ")));
    }
    if !got.layers_renamed.is_empty() {
        let pairs: Vec<String> = got.layers_renamed.iter().map(|(l, a)| format!("{l} (there: {a})")).collect();
        notes.push(format!("This board's layer names stay: {}", pairs.join(", ")));
    }
    for loss in &got.layers_omitted {
        if !loss.is_empty() {
            notes.push(loss.summary());
        }
    }
    for note in &got.remap_notes {
        notes.push(note.clone());
    }
    for (target, srcs) in &got.duplicate_targets {
        notes.push(format!("Warning: {} map to {target} (nets may short)", srcs.join(", ")));
    }
    if !got.files_kept.is_empty() {
        let word = if got.files_kept.len() == 1 { "file stays" } else { "files stay" };
        notes.push(format!("This board's {word}: {}", got.files_kept.join(", ")));
    }
    if !got.chains_kept.is_empty() {
        let pairs: Vec<String> = got.chains_kept.iter().map(|(net, h, t)| format!("{net}: {h} (there: {t})")).collect();
        notes.push(format!("This board's net chains stay: {}", pairs.join(", ")));
    }
    if !got.chains_joined.is_empty() {
        notes.push(format!("Net chains joined by name: {}", got.chains_joined.join(", ")));
    }
    if !got.variants_kept.is_empty() {
        let pairs: Vec<String> = got.variants_kept.iter().map(|(h, t)| format!("{h} (there: {t})")).collect();
        notes.push(format!("This board's variants stay: {}", pairs.join(", ")));
    }
    if !got.variants_joined.is_empty() {
        notes.push(format!("Variants joined by name: {}", got.variants_joined.join(", ")));
    }
    if !got.text_vars_kept.is_empty() {
        let pairs: Vec<String> = got.text_vars_kept.iter().map(|(k, h, t)| format!("{k} (here: {h}, there: {t})")).collect();
        notes.push(format!("This project's text variables stay: {}", pairs.join(", ")));
    }
    if !got.missing_text_vars.is_empty() {
        if got.has_project {
            notes.push(format!("Text variables this project doesn't have: {}. Add them in Board Setup to keep them", got.missing_text_vars.join(", ")));
        } else {
            notes.push(format!("Text variables not taken along: {}. They belong in a project", got.missing_text_vars.join(", ")));
        }
    }
    if !got.omitted.is_empty() {
        notes.push(format!("Not carried over: {}", got.omitted.join(", ")));
    }
    if older {
        notes.push("This board is in an older format, so look at what that cannot hold".into());
    }
    if notes.is_empty() {
        format!("Click where {name} goes")
    } else {
        format!("Click where {name} goes (Esc to cancel). {}", notes.join(". "))
    }
}

impl KicadBloodPane {
    /// Asks for the board's file. Without a file chooser its name is typed in.
    pub(super) fn append_board(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Open the board first that another one goes on".into());
        }
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        crate::engine::fits_on(sheet.doc.board_version()?)?;
        let path = sheet.doc.path().to_owned();
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Append".into()) };
        let answer = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let file = match answer.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => return,
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                // Another document may have come up meanwhile.
                if this.sheet().is_ok_and(|s| s.doc.path() == path) {
                    match file {
                        Some(file) => {
                            let read = this.append_file(file, cx);
                            this.say(read);
                        }
                        None => this.ask(Ask::Board, ""),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        Ok(())
    }
    /// The board in this file follows the cursor until a click. A large one is read while the window goes on.
    /// Opens the Map Layers form first when incoming layers differ from the open board.
    pub(super) fn append_file(&mut self, file: PathBuf, cx: &mut Context<Self>) -> Result<(), String> {
        self.append_file_mode(file, true, cx)
    }
    /// Non-interactive Append Board for automation/agents: uses 17.4's automatic layer match
    /// without opening the Map Layers form, and sets the full notice text.
    #[allow(dead_code)]
    pub(super) fn append_file_auto(&mut self, file: PathBuf, cx: &mut Context<Self>) -> Result<(), String> {
        self.append_file_mode(file, false, cx)
    }
    fn append_file_mode(&mut self, file: PathBuf, interactive: bool, cx: &mut Context<Self>) -> Result<(), String> {
        let sheet = self.board()?.0;
        let (path, layers, own_files, own_chains, own_variants) = (
            sheet.doc.path().to_owned(),
            sheet.doc.section("layers")?,
            sheet.doc.section("embedded_files").ok(),
            sheet.doc.section("net_chains").ok(),
            sheet.doc.section("variants").ok(),
        );
        let version = sheet.doc.board_version()?;
        crate::engine::fits_on(version)?;
        let place_as_group = self.design_blocks.place_as_group;
        let name = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.message = Some(format!("Reading {name}"));
        cx.spawn(async move |this, cx| {
            let called = name.clone();
            let pro_path = path.with_extension("kicad_pro");
            let read = cx.background_executor().spawn(async move {
                let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                let (text, older) = crate::editors::board_format::fitted(text, version)?;
                let pvars: Option<HashMap<String, String>> = pro_path.is_file().then(|| {
                    let config: serde_json::Value = std::fs::read(&pro_path).ok().and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default();
                    crate::engine::of_project(&config).into_iter().collect()
                });
                let opts = crate::engine::AppendBoardOptions::plain_with_group(place_as_group);
                let got = crate::engine::appended_with_options(&text, &called, &layers, pvars.as_ref(), own_files.as_ref(), own_chains.as_ref(), own_variants.as_ref(), None, &opts)?;
                let parsed_items = if interactive && got.layer_plan.needs_prompt {
                    crate::engine::parse_append_items(&text)
                } else {
                    vec![]
                };
                Ok::<_, String>((got, older, text, parsed_items, layers, pvars, own_files, own_chains, own_variants))
            }).await;
            let _ = this.update(cx, |this, cx| {
                let same = this.sheet().is_ok_and(|s| s.doc.path() == path && !s.tools.busy());
                let held = match read {
                    Ok(_) if !same => Err(format!("{name} was not appended, as something else was begun")),
                    Ok((got, older, text, parsed_items, layers, pvars, own_files, own_chains, own_variants))
                        if interactive && got.layer_plan.needs_prompt =>
                    {
                        this.open_append_layers(
                            path,
                            bulk::append_layers_form::AppendLayersForm {
                                name: name.clone(),
                                text,
                                parsed_items,
                                older,
                                own_layers: Some(layers),
                                project_vars: pvars,
                                own_files,
                                own_chains,
                                own_variants,
                                plan: Some(got.layer_plan),
                                place_as_group,
                                design_block: None,
                            },
                        );
                        Ok(format!("Map layers for {name}"))
                    }
                    Ok((got, older, ..)) => {
                        let msg = hint(&name, &got, older);
                        this.hold_clip(got.clip).map(|()| msg)
                    }
                    Err(e) => Err(e),
                };
                this.message = Some(held.unwrap_or_else(|e| e));
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    /// Place a board design block (`pcbnew.InteractiveDrawing.placeDesignBlock`, Step 4a).
    /// Always reads `entry` fresh from disk with a verified stamp (once per placed copy),
    /// honors `place_as_group` and `repeated_placement`, opens the Map Layers form when layers
    /// differ, and commits with undo label `"Place Design Block"`.
    pub(super) fn place_board_design_block(
        &mut self,
        entry: crate::editors::design_block_io::DesignBlockEntry,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Open a board first to place a layout design block.".into());
        }
        self.design_blocks.panel_error = None;
        if entry.board.is_none() {
            let msg = "Design block has no layout to place.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            return Err(msg);
        }
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let (path, layers, own_files, own_chains, own_variants) = (
            sheet.doc.path().to_owned(),
            sheet.doc.section("layers")?,
            sheet.doc.section("embedded_files").ok(),
            sheet.doc.section("net_chains").ok(),
            sheet.doc.section("variants").ok(),
        );
        let version = sheet.doc.board_version()?;
        crate::engine::fits_on(version)?;
        let place_as_group = self.design_blocks.place_as_group;
        let entry_for_repeat = entry.clone();
        let name = entry.name.clone();
        self.design_blocks.place_gen = self.design_blocks.place_gen.wrapping_add(1);
        let ticket = self.design_blocks.place_gen;
        self.message = Some(format!("Reading design block {name}…"));

        cx.spawn(async move |this, cx| {
            let called = name.clone();
            let pro_path = path.with_extension("kicad_pro");
            let read = cx
                .background_executor()
                .spawn(async move {
                    let (fresh, _stamp) =
                        crate::editors::design_block_write::load_fresh_with_stamp(&entry)?;
                    let pcb_path = fresh
                        .board
                        .as_ref()
                        .ok_or_else(|| "Design block has no layout to place.".to_string())?;
                    let text = std::fs::read_to_string(pcb_path)
                        .map_err(|e| format!("{}: {e}", pcb_path.display()))?;
                    let (text, older) = crate::editors::board_format::fitted(text, version)?;
                    let pvars: Option<HashMap<String, String>> = pro_path.is_file().then(|| {
                        let config: serde_json::Value = std::fs::read(&pro_path)
                            .ok()
                            .and_then(|v| serde_json::from_slice(&v).ok())
                            .unwrap_or_default();
                        crate::engine::of_project(&config).into_iter().collect()
                    });
                    let opts = crate::engine::AppendBoardOptions::design_block(
                        fresh.lib_id(),
                        place_as_group,
                    );
                    let got = crate::engine::appended_with_options(
                        &text,
                        &called,
                        &layers,
                        pvars.as_ref(),
                        own_files.as_ref(),
                        own_chains.as_ref(),
                        own_variants.as_ref(),
                        None,
                        &opts,
                    )?;
                    let parsed_items = if got.layer_plan.needs_prompt {
                        crate::engine::parse_append_items(&text)
                    } else {
                        vec![]
                    };
                    Ok::<_, String>((
                        got,
                        older,
                        text,
                        parsed_items,
                        layers,
                        pvars,
                        own_files,
                        own_chains,
                        own_variants,
                    ))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.design_blocks.place_gen != ticket {
                    return;
                }
                let same = this.mode() == EditorMode::Pcb
                    && this
                        .sheet()
                        .is_ok_and(|s| s.doc.path() == path && !s.tools.busy());
                let held = match read {
                    Ok(_) if !same => {
                        Err(format!("{name} was not placed, as something else was begun"))
                    }
                    Ok((
                        got,
                        older,
                        text,
                        parsed_items,
                        layers,
                        pvars,
                        own_files,
                        own_chains,
                        own_variants,
                    )) if got.layer_plan.needs_prompt => {
                        this.open_append_layers(
                            path,
                            bulk::append_layers_form::AppendLayersForm {
                                name: name.clone(),
                                text,
                                parsed_items,
                                older,
                                own_layers: Some(layers),
                                project_vars: pvars,
                                own_files,
                                own_chains,
                                own_variants,
                                plan: Some(got.layer_plan),
                                place_as_group,
                                design_block: Some((entry_for_repeat, place_as_group)),
                            },
                        );
                        Ok((None, format!("Map layers for {name}")))
                    }
                    Ok((got, older, ..)) => {
                        let msg = hint(&name, &got, older);
                        let clip_text = got.clip.clone();
                        this.hold_clip(got.clip)
                            .map(|()| (Some((entry_for_repeat, clip_text)), msg))
                    }
                    Err(e) => Err(e),
                };
                match held {
                    Ok((placing, msg)) => {
                        this.design_blocks.placing_block = placing;
                        this.design_blocks.panel_error = None;
                        this.message = Some(msg);
                    }
                    Err(e) => {
                        this.design_blocks.placing_block = None;
                        this.design_blocks.rearm_repeat = None;
                        this.design_blocks.panel_error = Some(e.clone());
                        this.message = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn more_copper_is_told_before_the_click() {
        let empty_plan = || crate::engine::LayerPlan { rows: vec![], needs_prompt: false, copper_choices: vec![], keep_own_names: true };
        let plain = crate::engine::Appended { clip: String::new(), copper: (4, 4), layers_added: vec![], layers_renamed: vec![], has_project: true, missing_text_vars: vec![], text_vars_kept: vec![], files_kept: vec![], chains_kept: vec![], chains_joined: vec![], variants_kept: vec![], variants_joined: vec![], layer_plan: empty_plan(), layers_omitted: vec![], remap_notes: vec![], duplicate_targets: vec![], omitted: vec![] };
        assert_eq!(hint("psu", &plain, false), "Click where psu goes");
        let full = crate::engine::Appended {
            clip: String::new(),
            copper: (2, 4),
            layers_added: vec!["User.1".into()],
            layers_renamed: vec![("F.SilkS".into(), "Theirs".into())],
            has_project: true,
            missing_text_vars: vec!["SUB".into(), "ESC".into()],
            text_vars_kept: vec![("REV".into(), "A".into(), "B".into())],
            files_kept: vec!["shared.dat".into()],
            chains_kept: vec![("NET_A".into(), "CH_BASE".into(), "CH_INC".into())],
            chains_joined: vec!["CH_SHARED".into()],
            variants_kept: vec![("ALT".into(), "Incoming desc".into())],
            variants_joined: vec!["SAME".into()],
            layer_plan: empty_plan(),
            layers_omitted: vec![crate::engine::LayerLoss { source: "In2.Cu".into(), tracks: 3, zones: 1, texts: 2, ..Default::default() }],
            remap_notes: vec!["1 track loses its mask opening".into()],
            duplicate_targets: vec![("In1.Cu".into(), vec!["In1.Cu".into(), "In2.Cu".into()])],
            omitted: vec!["legacy net classes".into()],
        };
        let msg = hint("psu", &full, true);
        assert!(msg.contains("Esc to cancel"), "{msg}");
        assert!(msg.contains("from 2 to 4 copper layers"), "{msg}");
        assert!(msg.contains("Added layers: User.1"), "{msg}");
        assert!(msg.contains("This board's layer names stay: F.SilkS (there: Theirs)"), "{msg}");
        assert!(msg.contains("In2.Cu: 3 tracks, 1 zone, 2 texts left out"), "{msg}");
        assert!(msg.contains("1 track loses its mask opening"), "{msg}");
        assert!(msg.contains("Warning: In1.Cu, In2.Cu map to In1.Cu (nets may short)"), "{msg}");
        assert!(msg.contains("This board's file stays: shared.dat"), "{msg}");
        assert!(msg.contains("This board's net chains stay: NET_A: CH_BASE (there: CH_INC)"), "{msg}");
        assert!(msg.contains("Net chains joined by name: CH_SHARED"), "{msg}");
        assert!(msg.contains("This board's variants stay: ALT (there: Incoming desc)"), "{msg}");
        assert!(msg.contains("Variants joined by name: SAME"), "{msg}");
        assert!(msg.contains("This project's text variables stay: REV (here: A, there: B)"), "{msg}");
        assert!(msg.contains("Text variables this project doesn't have: SUB, ESC. Add them in Board Setup to keep them"), "{msg}");
        assert!(msg.contains("Not carried over: legacy net classes"), "{msg}");

        let no_proj = crate::engine::Appended {
            clip: String::new(),
            copper: (2, 2),
            layers_added: vec![],
            layers_renamed: vec![],
            has_project: false,
            missing_text_vars: vec!["SUB".into(), "ESC".into()],
            text_vars_kept: vec![],
            files_kept: vec![],
            chains_kept: vec![],
            chains_joined: vec![],
            variants_kept: vec![],
            variants_joined: vec![],
            layer_plan: empty_plan(),
            layers_omitted: vec![],
            remap_notes: vec![],
            duplicate_targets: vec![],
            omitted: vec![],
        };
        let nmsg = hint("psu", &no_proj, false);
        assert!(nmsg.contains("Text variables not taken along: SUB, ESC. They belong in a project"), "{nmsg}");
    }
}
