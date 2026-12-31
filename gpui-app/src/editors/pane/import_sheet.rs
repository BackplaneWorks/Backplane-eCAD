//! KiCad's Import Sheet: what is on another schematic's file is put on the open sheet.
use super::*;

/// Build a non-design-block `DesignBlockEntry` (`lib_name = ""`) for `drawSheetFromFile`,
/// validating that `file` exists, is a readable file, and parses as a `(kicad_sch ...)` document.
pub(super) fn sheet_file_entry(
    file: &Path,
) -> Result<crate::editors::design_block_io::DesignBlockEntry, String> {
    if file.as_os_str().is_empty() {
        return Err("Enter the path to a KiCad schematic (.kicad_sch) file.".into());
    }
    if !file.exists() {
        return Err(format!("File '{}' does not exist.", file.display()));
    }
    if !file.is_file() {
        return Err(format!("'{}' is not a schematic file.", file.display()));
    }
    let text = std::fs::read_to_string(file)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    let parsed = crate::editors::sexpr::parse(&text)
        .map_err(|e| format!("{}: invalid schematic ({e:?})", file.display()))?;
    if parsed.key() != "kicad_sch" {
        return Err(format!(
            "'{}' is not a KiCad schematic (.kicad_sch) file.",
            file.display()
        ));
    }
    let name = file
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Sheet")
        .to_owned();
    let dir = file.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    Ok(crate::editors::design_block_io::DesignBlockEntry {
        lib_name: String::new(),
        name,
        dir,
        symlinked: false,
        schematic: Some(file.to_path_buf()),
        board: None,
        metadata_path: PathBuf::new(),
        description: String::new(),
        keywords: String::new(),
        fields: vec![],
        raw_fields: serde_json::Map::new(),
        raw_description: None,
        raw_keywords: None,
        extra_json: serde_json::Map::new(),
        metadata_error: None,
    })
}

#[cfg(test)]
mod draw_sheet_from_file_tests {
    use super::sheet_file_entry;

    #[test]
    fn sheet_file_entry_validates_schematic_files_and_leaves_lib_name_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(sheet_file_entry(std::path::Path::new("")).is_err());
        assert!(sheet_file_entry(&dir.path().join("missing.kicad_sch")).is_err());
        assert!(sheet_file_entry(dir.path()).is_err());

        let bad = dir.path().join("not_a_sch.kicad_pcb");
        std::fs::write(&bad, "(kicad_pcb (version 20261031))").unwrap();
        assert!(sheet_file_entry(&bad).is_err());

        let good = dir.path().join("PowerStage.kicad_sch");
        std::fs::write(
            &good,
            r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols) (hierarchical_label "VIN" (shape input) (at 10 10 0) (uuid "00000000-0000-4000-8000-000000000002")))"#,
        )
        .unwrap();
        let entry = sheet_file_entry(&good).unwrap();
        assert!(entry.lib_name.is_empty());
        assert_eq!(entry.name, "PowerStage");
        assert_eq!(entry.schematic.as_deref(), Some(good.as_path()));
        assert_eq!(
            crate::editors::design_block_sheet::default_sheet_file(&entry),
            "PowerStage.kicad_sch"
        );

        // Even with a sibling PowerStage.json carrying block fields, plain-file preparation
        // must NOT reload sibling JSON or emit a non-empty lib_id, for both Copy and Link.
        std::fs::write(
            dir.path().join("PowerStage.json"),
            r#"{"description":"Block","fields":{"CustomField":"Secret"}}"#,
        )
        .unwrap();
        let proj = tempfile::tempdir().unwrap();
        let root_sch = proj.path().join("top.kicad_sch");
        std::fs::write(&root_sch, "(kicad_sch (version 20250114))").unwrap();
        let copy_prep = crate::editors::design_block_sheet::prepare_block_sheet_file(
            &entry,
            &root_sch,
            std::slice::from_ref(&root_sch),
            &std::collections::HashMap::new(),
            "PowerStage.kicad_sch",
            false,
        )
        .unwrap();
        assert!(copy_prep.fields.is_empty(), "must not import sibling JSON fields");
        assert!(copy_prep.lib_id.is_empty(), "must keep empty lib_id for plain file");
        assert_eq!(copy_prep.pins.len(), 1);
        assert_eq!(copy_prep.pins[0].0, "VIN");
        let link_prep = crate::editors::design_block_sheet::prepare_block_sheet_file(
            &entry,
            &root_sch,
            std::slice::from_ref(&root_sch),
            &std::collections::HashMap::new(),
            "PowerStage.kicad_sch",
            true,
        )
        .unwrap();
        assert!(link_prep.fields.is_empty());
        assert!(link_prep.lib_id.is_empty());
        assert_eq!(link_prep.pins.len(), 1);

        // Uppercase .KICAD_SCH extension must also work end-to-end without failing on extension case.
        let upper = dir.path().join("Upper.KICAD_SCH");
        std::fs::write(
            &upper,
            r#"(kicad_sch (version 20250114) (generator "eeschema") (uuid "00000000-0000-4000-8000-000000000010") (paper "A4") (lib_symbols) (hierarchical_label "OUT" (shape output) (at 10 10 0) (uuid "00000000-0000-4000-8000-000000000011")))"#,
        )
        .unwrap();
        let upper_entry = sheet_file_entry(&upper).unwrap();
        let upper_prep = crate::editors::design_block_sheet::prepare_block_sheet_file(
            &upper_entry,
            &root_sch,
            std::slice::from_ref(&root_sch),
            &std::collections::HashMap::new(),
            "Upper.kicad_sch",
            false,
        )
        .unwrap();
        assert_eq!(upper_prep.pins, vec![("OUT".to_string(), "output".to_string())]);
    }
}

/// What is said while it hangs on the pointer.
fn hint(name: &str, sheets: usize, left: &[String]) -> String {
    hint_with_missing(name, sheets, 0, left)
}

/// What is said while a block hangs on the pointer, distinguishing resolved child sheets from
/// missing ones so a missing sheet is never described as staying linked.
fn hint_with_missing(name: &str, linked_sheets: usize, missing_sheets: usize, left: &[String]) -> String {
    let below = match (linked_sheets, missing_sheets) {
        (0, 0) => String::new(),
        (1, 0) => ". One child sheet stays linked. Review annotation before saving changes to its source".into(),
        (_, 0) => ". Child sheets stay linked. Review annotation before saving changes to their sources".into(),
        (0, 1) => ". Partial schematic: 1 missing child sheet".into(),
        (0, m) => format!(". Partial schematic: {m} missing child sheets"),
        (1, 1) => ". Partial schematic: 1 child sheet stays linked, 1 missing".into(),
        (1, m) => format!(". Partial schematic: 1 child sheet stays linked, {m} missing"),
        (l, m) => format!(". Partial schematic: {l} child sheets stay linked, {m} missing"),
    };
    let left = if left.is_empty() { String::new() } else { format!(". Import skips {}", left.join(", ")) };
    format!("Click where {name} goes{below}{left}")
}

impl KicadBloodPane {
    /// Asks for the schematic's file. Without a file chooser its name is typed in.
    pub(super) fn import_sheet(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let path = self.sheet_for_import()?;
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Import".into()) };
        let answer = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let file = match answer.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => return,
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                // Another document may have come up meanwhile.
                if this.mode() == EditorMode::Schematic && this.sheet().is_ok_and(|s| s.doc.path() == path) {
                    match file {
                        Some(file) => {
                            let read = this.import_sheet_file(file, cx);
                            this.say(read);
                        }
                        None => this.ask(Ask::ImportSheet, ""),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        Ok(())
    }
    fn sheet_for_import(&mut self) -> Result<PathBuf, String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Open the sheet first that another one goes on".into());
        }
        let sheet = self.sheet()?;
        if sheet_busy_for_insert(&sheet.tools) {
            return Err("Finish or cancel the active tool first".into());
        }
        Ok(sheet.doc.path().to_owned())
    }
    /// What is on the sheet in this file follows the cursor until a click. A large one is read while the window goes on.
    pub(super) fn import_sheet_file(&mut self, file: PathBuf, cx: &mut Context<Self>) -> Result<(), String> {
        let path = self.sheet_for_import()?;
        let version = self.sheet()?.doc.board_version()?;
        // As in KiCad: all parts are numbered anew, or none has a number.
        let clear = !self.auto_annotate;
        let name = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.message = Some(format!("Reading {name}"));
        cx.spawn(async move |this, cx| {
            let onto = path.clone();
            let read = cx.background_executor().spawn(async move {
                let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                let text = crate::editors::board_format::sheet_fitted(text, version)?;
                crate::engine::imported(&text, &file, &onto, version, clear)
            }).await;
            let _ = this.update(cx, |this, cx| {
                let same = this.mode() == EditorMode::Schematic && this.sheet().is_ok_and(|s| s.doc.path() == path && !sheet_busy_for_insert(&s.tools));
                let held = match read {
                    Ok(_) if !same => Err(format!("{name} was not imported, as something else was begun")),
                    read => read.and_then(|got| this.hold_clip(got.clip).map(|()| (got.sheets, got.left))),
                };
                this.message = Some(held.map_or_else(|e| e, |(sheets, left)| hint(&name, sheets, &left)));
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    /// Step 5a: Resolve the single selected linked group (`lib_id`) in the active schematic or
    /// board to its `DesignBlockEntry`, refreshing the catalog synchronously if it has not been
    /// loaded yet (or if the linked block is not yet in the cached catalog).
    fn resolve_selected_linked_design_block(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<
        (
            crate::editors::design_block_write::SelectedLinkedGroup,
            crate::editors::design_block_io::DesignBlockEntry,
        ),
        String,
    > {
        let mode = self.mode();
        if !matches!(mode, EditorMode::Schematic | EditorMode::Pcb) {
            return Err("Open a schematic sheet or board first.".into());
        }
        let (live_text, selected_uuids, entered_uuid) = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            let ids = sheet.tools.ordered();
            let entered = sheet.entered_group;
            let text = sheet
                .doc
                .text()
                .map_err(|e| format!("Cannot read live document text: {e}"))?;
            let mut uuids = Vec::new();
            for id in ids {
                if mode == EditorMode::Pcb && crate::engine::is_piece(id) {
                    return Err("Select a single group linked to a design block.".into());
                }
                match sheet.doc.uuid(id) {
                    Ok(u) if !u.is_empty() => uuids.push(u),
                    Ok(_) => {
                        return Err(format!(
                            "Selected item #{id} has an empty UUID; cannot resolve linked design block."
                        ));
                    }
                    Err(e) => {
                        return Err(format!(
                            "Cannot read UUID for selected item #{id}: {e}."
                        ));
                    }
                }
            }
            let entered_uuid = match entered {
                Some(gid) => match sheet.doc.uuid(gid) {
                    Ok(u) if !u.is_empty() => Some(u),
                    Ok(_) => {
                        return Err(format!(
                            "Entered group #{gid} has an empty UUID; cannot resolve linked design block."
                        ));
                    }
                    Err(e) => {
                        return Err(format!(
                            "Cannot read UUID for entered group #{gid}: {e}."
                        ));
                    }
                },
                None => None,
            };
            (text, uuids, entered_uuid)
        };

        let group = crate::editors::design_block_write::find_single_selected_linked_group(
            &live_text,
            &selected_uuids,
            entered_uuid.as_deref(),
        )?;

        let cached = crate::editors::design_block_write::find_entry_by_lib_id(
            &self.design_blocks.catalog,
            &group.lib_id,
        )
        .cloned();
        let entry = if let Some(e) = cached {
            e
        } else {
            let proj_dir = self.design_block_project_dir(cx);
            let fresh_catalog =
                crate::editors::design_block_io::DesignBlockCatalog::load_for_project(
                    proj_dir.as_deref(),
                );
            let ticket = self.design_blocks.begin_refresh();
            self.design_blocks.finish_refresh(ticket, fresh_catalog, mode);
            crate::editors::design_block_write::find_entry_by_lib_id(
                &self.design_blocks.catalog,
                &group.lib_id,
            )
            .cloned()
            .ok_or_else(|| {
                format!(
                    "Design block '{}' not found in design block libraries.",
                    group.lib_id
                )
            })?
        };
        Ok((group, entry))
    }

    /// Step 5a: Place another copy of the design block linked to the currently selected group
    /// (`eeschema.InteractiveDrawing.placeLinkedDesignBlock` /
    /// `pcbnew.InteractiveDrawing.placeLinkedDesignBlock`).
    pub(super) fn place_linked_design_block(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mode = self.mode();
        let (group, entry) = self.resolve_selected_linked_design_block(cx)?;
        if mode == EditorMode::Pcb && entry.board.is_none() {
            return Err(format!(
                "Design block {} does not have a board file.",
                group.lib_id
            ));
        }
        if mode == EditorMode::Schematic && entry.schematic.is_none() {
            return Err(format!(
                "Design block {} does not have a schematic file.",
                group.lib_id
            ));
        }
        self.design_blocks
            .expanded_libs
            .insert(entry.lib_name.clone());
        self.design_blocks
            .select(entry.lib_name.clone(), entry.name.clone());
        self.spawn_design_block_preview(cx);
        self.place_design_block(entry, cx)
    }

    /// Step 5a: Update the design block linked to the currently selected group from the selection
    /// (`eeschema.InteractiveDrawing.saveToLinkedDesignBlock` /
    /// `pcbnew.InteractiveDrawing.saveToLinkedDesignBlock`).
    /// Selects the linked block in the Design Blocks panel and delegates to the normal
    /// `UpdateDesignBlockFromSelection` path (preserving overwrite prompts, full-directory stamps,
    /// no-overwrite safety, library-first write, and 1 undo step on the document).
    pub(super) fn save_to_linked_design_block(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (_group, entry) = self.resolve_selected_linked_design_block(cx)?;
        self.design_blocks
            .expanded_libs
            .insert(entry.lib_name.clone());
        self.design_blocks
            .select(entry.lib_name.clone(), entry.name.clone());
        self.spawn_design_block_preview(cx);
        self.open_update_design_block_from_selection(cx)
    }

    /// Step 5b: Apply each selected linked group's design block layout onto the open board
    /// (`pcbnew.InteractiveDrawing.applyDesignBlockLayout`).
    /// Runs replication on a background thread so the window never freezes, supports Cancel for
    /// multi-group runs, verifies the board stayed open and at the same revision before committing,
    /// and commits all groups + any grown layers in one `"Apply Design Block Layout"` undo step.
    pub(super) fn apply_design_block_layout(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Apply Design Block Layout is only available in the PCB editor.".into());
        }
        let (board_text, board_version, initial_rev, board_path, selected_uuids, entered_uuid) = {
            let sheet = self.sheet()?;
            let text = sheet.doc.text()?;
            let version = sheet.doc.board_version()?;
            let rev = sheet.doc.revision();
            let path = sheet.doc.path().to_path_buf();
            let selected = sheet.tools.ordered();
            let entered = sheet.entered_group;
            let mut uuids = Vec::with_capacity(selected.len());
            for id in selected {
                match sheet.doc.uuid(id) {
                    Ok(u) if !u.is_empty() => uuids.push(u),
                    Ok(_) => {
                        return Err(format!(
                            "Selected item #{id} has an empty UUID; cannot apply design block layout."
                        ));
                    }
                    Err(e) => {
                        return Err(format!(
                            "Cannot read UUID for selected item #{id}: {e}."
                        ));
                    }
                }
            }
            let entered_uuid = match entered {
                Some(gid) => match sheet.doc.uuid(gid) {
                    Ok(u) if !u.is_empty() => Some(u),
                    Ok(_) => {
                        return Err(format!(
                            "Entered group #{gid} has an empty UUID; cannot apply design block layout."
                        ));
                    }
                    Err(e) => {
                        return Err(format!(
                            "Cannot read UUID for entered group #{gid}: {e}."
                        ));
                    }
                },
                None => None,
            };
            (text, version, rev, path, uuids, entered_uuid)
        };

        let (linked_groups, skipped_no_link) =
            crate::engine::apply_design_block::collect_selected_groups_for_apply(
                &board_text,
                &selected_uuids,
                entered_uuid.as_deref(),
            )?;
        if linked_groups.is_empty() {
            return Err("No groups with a linked design block are selected.".into());
        }

        let override_locks = self
            .ui
            .selection_filter
            .is_enabled(crate::ui::selection_filter::FilterCategory::LockedItems);
        if !override_locks {
            let group_uuids: Vec<String> = linked_groups
                .iter()
                .map(|g| g.group_uuid.clone())
                .collect();
            if crate::engine::apply_design_block::any_group_has_locked_item(
                &board_text,
                &group_uuids,
            )? {
                return Err(
                    "Selection contains locked items. Enable 'Override locks' to operate on them."
                        .into(),
                );
            }
        }

        self.start_apply_design_block_layout_worker(
            board_text,
            board_version,
            initial_rev,
            board_path,
            linked_groups,
            skipped_no_link,
            false,
            false,
            cx,
        );
        Ok(())
    }

    /// Step 5c Part B: after Update PCB from Schematic commits, apply saved design-block layouts
    /// to newly added linked groups in creation order (preserving nested inner linked groups,
    /// reading the fresh updated board text, per-group lock checks from the editor's Override
    /// locks setting, one combined `"Apply Design Block Layout"` undo step if any succeed, and
    /// no empty undo step if none have links or all fail).
    pub(super) fn apply_design_block_layouts_to_added_groups(
        &mut self,
        added_groups: &[String],
        cx: &mut Context<Self>,
    ) {
        if added_groups.is_empty() {
            return;
        }
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) else {
            self.message = Some(
                "The board was updated, but the block layouts could not be applied because the board is not open."
                    .into(),
            );
            return;
        };
        let board_text = match sheet.doc.text() {
            Ok(text) => text,
            Err(e) => {
                self.message = Some(format!(
                    "The board was updated, but the block layouts could not be applied: {e}"
                ));
                return;
            }
        };
        let board_version = sheet.doc.board_version().unwrap_or(20260206);
        let initial_rev = sheet.doc.revision();
        let board_path = sheet.doc.path().to_owned();
        let linked_groups = match crate::engine::apply_design_block::collect_added_groups_for_apply(
            &board_text,
            added_groups,
        ) {
            Ok(g) => g,
            Err(e) => {
                self.message = Some(format!(
                    "The board was updated, but the block layouts could not be applied: {e}"
                ));
                return;
            }
        };
        if linked_groups.is_empty() {
            return;
        }
        // Clear selection (matches `dialog_update_pcb.cpp:128`: `selectionClear` + `m_runDragCommand = false`).
        sheet.tools.selection.clear();
        let override_locks = self
            .ui
            .selection_filter
            .is_enabled(crate::ui::selection_filter::FilterCategory::LockedItems);
        self.start_apply_design_block_layout_worker(
            board_text,
            board_version,
            initial_rev,
            board_path,
            linked_groups,
            0,
            !override_locks,
            true,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn start_apply_design_block_layout_worker(
        &mut self,
        board_text: String,
        board_version: i64,
        initial_rev: u64,
        board_path: PathBuf,
        linked_groups: Vec<crate::engine::apply_design_block::ApplyGroupTarget>,
        skipped_no_link: usize,
        check_locks_per_group: bool,
        after_update_pcb: bool,
        cx: &mut Context<Self>,
    ) {
        // Ensure the catalog has been loaded if any linked lib_id is not yet cached.
        let need_reload = linked_groups.iter().any(|g| {
            crate::editors::design_block_write::find_entry_by_lib_id(
                &self.design_blocks.catalog,
                &g.lib_id,
            )
            .is_none()
        });
        if need_reload {
            let proj_dir = self.design_block_project_dir(cx);
            let fresh_catalog =
                crate::editors::design_block_io::DesignBlockCatalog::load_for_project(
                    proj_dir.as_deref(),
                );
            let ticket = self.design_blocks.begin_refresh();
            self.design_blocks
                .finish_refresh(ticket, fresh_catalog, EditorMode::Pcb);
        }
        let catalog = self.design_blocks.catalog.clone();

        let (ticket, cancel_flag, progress_current) =
            self.design_blocks.begin_apply_layout(linked_groups.len());
        if linked_groups.len() <= 1 {
            self.message = Some("Applying design block layout…".into());
        }

        // Periodically wake the UI while a multi-group apply is running so the progress counter updates.
        if linked_groups.len() > 1 {
            let poll_progress = progress_current.clone();
            cx.spawn(async move |this, cx| {
                let mut last = 1usize;
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(50))
                        .await;
                    let cur = poll_progress.load(std::sync::atomic::Ordering::Relaxed);
                    let keep_going = this
                        .update(cx, |this, cx| {
                            if this.design_blocks.apply_gen != ticket
                                || this.design_blocks.apply_progress.is_none()
                            {
                                return false;
                            }
                            if cur != last {
                                last = cur;
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            })
            .detach();
        }

        let cancel_worker = cancel_flag.clone();
        let progress_worker = progress_current.clone();
        cx.spawn(async move |this, cx| {
            let bg = cx
                .background_executor()
                .spawn(async move {
                    crate::engine::apply_design_block::apply_design_blocks_to_board_text_with_locks(
                        &board_text,
                        board_version,
                        &linked_groups,
                        check_locks_per_group,
                        |lib_id| {
                            crate::editors::design_block_write::find_entry_by_lib_id(
                                &catalog, lib_id,
                            )
                            .cloned()
                            .ok_or_else(|| {
                                format!(
                                    "Design block '{lib_id}' not found in design block libraries."
                                )
                            })
                        },
                        &cancel_worker,
                        |idx, _total| {
                            progress_worker
                                .store(idx + 1, std::sync::atomic::Ordering::Relaxed);
                        },
                    )
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                let was_cancelled = cancel_flag.load(std::sync::atomic::Ordering::Relaxed);
                match this.design_blocks.finish_apply_layout(ticket, was_cancelled) {
                    None => {
                        // Stale completion from an older run: touch nothing so any newer run's
                        // progress dialog and status message remain undisturbed.
                        return;
                    }
                    Some(false) => {
                        this.message = Some(apply_layout_cancelled_message(after_update_pcb).into());
                        cx.notify();
                        return;
                    }
                    Some(true) => {}
                }
                let outcome = match bg {
                    Ok(o) => o,
                    Err(e) => {
                        this.message = Some(e);
                        cx.notify();
                        return;
                    }
                };

                // Verify the same board is still open and unchanged since we started.
                let still_same = this.mode() == EditorMode::Pcb
                    && this
                        .sheet()
                        .ok()
                        .is_some_and(|s| {
                            s.doc.path() == board_path && s.doc.revision() == initial_rev
                        });
                if !still_same {
                    this.message = Some(apply_layout_board_changed_message(after_update_pcb).into());
                    cx.notify();
                    return;
                }

                if outcome.applied > 0 && !outcome.diff.is_empty() {
                    let commit_res = this
                        .sheet()
                        .and_then(|s| s.doc.commit_apply_design_block(&outcome.diff));
                    if let Err(e) = commit_res {
                        this.message = Some(e);
                        cx.notify();
                        return;
                    }
                    this.sync();
                    if outcome.netless_copper_placed {
                        this.message = Some(
                            "Copied copper has no net assigned. Assign nets to connect it.".into(),
                        );
                    } else if outcome.total == 1 && outcome.failures.is_empty() && skipped_no_link == 0 {
                        this.message = Some("Applied design block layout.".into());
                    }
                }

                if skipped_no_link > 0 || !outcome.failures.is_empty() || outcome.total > 1 {
                    this.design_blocks.apply_summary =
                        Some(crate::editors::design_block_panel::ApplySummaryDialog {
                            applied: outcome.applied,
                            total: outcome.total,
                            skipped_no_link,
                            failures: outcome
                                .failures
                                .into_iter()
                                .map(|f| (f.group_name, f.reason))
                                .collect(),
                        });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Place the currently selected schematic design block's contents onto the open schematic (Step 2a).
    pub(super) fn place_selected_design_block(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(entry) = self.design_blocks.selected_entry().cloned() else {
            let msg = "Select a design block in the Design Blocks panel first.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.design_blocks.is_open = true;
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };
        self.place_design_block(entry, cx)
    }

    /// Place a specific schematic design block's contents onto the open schematic (Step 2a).
    /// Always reads `entry` fresh from disk with a verified stamp (once per placed copy),
    /// hangs the block from KiCad's exact `designBlockAnchor`, honors `place_as_group`,
    /// `keep_annotations`, `auto_annotate`, and `repeated_placement`, and reports any sub-sheets
    /// or skipped items (bus aliases, embedded files, pre-KiCad-9 group) before the click.
    pub(super) fn place_design_block(
        &mut self,
        entry: crate::editors::design_block_io::DesignBlockEntry,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.design_blocks.repeat_allow_partial = false;
        self.place_design_block_with_partial(entry, false, cx)
    }

    pub(super) fn place_design_block_with_partial(
        &mut self,
        entry: crate::editors::design_block_io::DesignBlockEntry,
        allow_partial: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() == EditorMode::Pcb {
            return self.place_board_design_block(entry, cx);
        }
        let path = self.sheet_for_import()?;
        self.design_blocks.panel_error = None;
        self.design_blocks.content_missing_dialog = None;
        if self.design_blocks.place_as_sheet {
            return self.begin_place_design_block_as_sheet(entry);
        }
        if entry.schematic.is_none() {
            let msg = "Design block has no schematic to place.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            return Err(msg);
        }

        let sheet = self.sheet()?;
        let version = sheet.doc.board_version()?;
        let existing_groups: std::collections::HashSet<String> = sheet
            .doc
            .text()
            .ok()
            .and_then(|t| crate::editors::sexpr::parse(&t).ok())
            .map(|root| {
                root.all("group")
                    .map(|g| g.arg(0))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let opts = crate::engine::DesignBlockPlaceOptions {
            lib_id: entry.lib_id(),
            block_name: entry.name.clone(),
            place_as_group: self.design_blocks.place_as_group,
            keep_annotations: self.design_blocks.keep_annotations,
            auto_annotate: self.auto_annotate,
            existing_groups,
        };
        let entry_for_repeat = entry.clone();
        let name = entry.name.clone();
        self.design_blocks.place_gen = self.design_blocks.place_gen.wrapping_add(1);
        let ticket = self.design_blocks.place_gen;
        self.message = Some(format!("Reading design block {name}…"));

        cx.spawn(async move |this, cx| {
            let onto = path.clone();
            let read = cx
                .background_executor()
                .spawn(async move {
                    let (fresh, _stamp) =
                        crate::editors::design_block_write::load_fresh_with_stamp(&entry)?;
                    let sch_path = fresh
                        .schematic
                        .as_ref()
                        .ok_or_else(|| "Design block has no schematic to place.".to_string())?;
                    let text = std::fs::read_to_string(sch_path)
                        .map_err(|e| format!("{}: {e}", sch_path.display()))?;
                    let text = crate::editors::board_format::sheet_fitted(text, version)?;
                    crate::engine::imported_design_block(&text, sch_path, &onto, version, &opts)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.design_blocks.place_gen != ticket {
                    return;
                }
                let same = this.mode() == EditorMode::Schematic
                    && this
                        .sheet()
                        .is_ok_and(|s| s.doc.path() == path && !sheet_busy_for_insert(&s.tools));
                match read {
                    Ok(_) if !same => {
                        let e = format!("{name} was not placed, as something else was begun");
                        this.design_blocks.placing_block = None;
                        this.design_blocks.rearm_repeat = None;
                        this.design_blocks.panel_error = Some(e.clone());
                        this.message = Some(e);
                    }
                    Ok(got) => {
                        let ancestors = this.current_sheet_ancestors();
                        let open_texts = this.open_schematic_texts();
                        let clip_tree = crate::editors::sexpr::parse(&got.clip).ok();
                        let (missing, linked_sheets, missing_direct_sheets) =
                            if let Some(ref tree) = clip_tree {
                                let m = crate::editors::design_block_sheet::find_missing_subsheets(
                                    &path,
                                    &ancestors,
                                    &open_texts,
                                    Some(tree),
                                );
                                let (linked, miss_direct) =
                                    crate::editors::design_block_sheet::count_direct_linked_and_missing_sheets(
                                        &path,
                                        &ancestors,
                                        &open_texts,
                                        tree,
                                    );
                                (m, linked, miss_direct)
                            } else {
                                (vec![], got.sheets, 0)
                            };
                        if !allow_partial && !missing.is_empty() {
                            this.design_blocks.placing_block = None;
                            this.design_blocks.rearm_repeat = None;
                            this.design_blocks.panel_error = None;
                            this.design_blocks.content_missing_dialog = Some(
                                crate::editors::design_block_panel::PendingContentMissingDialog {
                                    entry: entry_for_repeat,
                                    name,
                                    path,
                                    clip: got.clip,
                                    anchor: got.anchor,
                                    linked_sheets,
                                    missing_direct_sheets,
                                    left: got.left,
                                    group_skipped_old_format: got.group_skipped_old_format,
                                    missing_files: missing,
                                },
                            );
                            this.message = Some(
                                "The entire schematic could not be loaded. Missing or unreadable sub-sheets."
                                    .into(),
                            );
                        } else {
                            this.finish_hold_design_block_content(
                                entry_for_repeat,
                                &name,
                                got.clip,
                                got.anchor,
                                linked_sheets,
                                missing_direct_sheets,
                                &got.left,
                                got.group_skipped_old_format,
                            );
                        }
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

    #[allow(clippy::too_many_arguments)]
    fn finish_hold_design_block_content(
        &mut self,
        entry_for_repeat: crate::editors::design_block_io::DesignBlockEntry,
        name: &str,
        clip: String,
        anchor: XY,
        linked_sheets: usize,
        missing_direct_sheets: usize,
        left: &[String],
        group_skipped: bool,
    ) {
        let clip_text = clip.clone();
        match self.hold_clip_with_anchor(clip, Some(anchor)) {
            Ok(()) => {
                self.design_blocks.placing_block = Some((entry_for_repeat, clip_text));
                self.design_blocks.panel_error = None;
                let mut msg = hint_with_missing(name, linked_sheets, missing_direct_sheets, left);
                if group_skipped {
                    msg.push_str(". It will be placed without a group, because this sheet was saved in a format older than KiCad 9.");
                }
                self.message = Some(msg);
            }
            Err(e) => {
                self.design_blocks.placing_block = None;
                self.design_blocks.rearm_repeat = None;
                self.design_blocks.panel_error = Some(e.clone());
                self.message = Some(e);
            }
        }
    }

    /// Proceed with hanging a content-mode design block on the cursor after the user chooses
    /// "Use partial schematic" on the missing-subsheets warning dialog.
    pub(super) fn confirm_content_missing_subsheets(&mut self) {
        let Some(pending) = self.design_blocks.content_missing_dialog.take() else {
            return;
        };
        let same = self.mode() == EditorMode::Schematic
            && self
                .sheet()
                .is_ok_and(|s| s.doc.path() == pending.path && !sheet_busy_for_insert(&s.tools));
        if !same {
            let e = format!(
                "{} was not placed, as something else was begun",
                pending.name
            );
            self.design_blocks.placing_block = None;
            self.design_blocks.rearm_repeat = None;
            self.design_blocks.repeat_allow_partial = false;
            self.design_blocks.panel_error = Some(e.clone());
            self.message = Some(e);
            return;
        }
        self.design_blocks.repeat_allow_partial = true;
        self.finish_hold_design_block_content(
            pending.entry,
            &pending.name,
            pending.clip,
            pending.anchor,
            pending.linked_sheets,
            pending.missing_direct_sheets,
            &pending.left,
            pending.group_skipped_old_format,
        );
    }

    /// Cancel a content-mode design-block placement at the missing-subsheets warning dialog.
    /// Places nothing, creates no file, and adds no undo step.
    pub(super) fn cancel_content_missing_subsheets(&mut self) {
        let name = self
            .design_blocks
            .content_missing_dialog
            .take()
            .map(|p| p.name);
        self.design_blocks.placing_block = None;
        self.design_blocks.rearm_repeat = None;
        self.design_blocks.repeat_allow_partial = false;
        self.design_blocks.place_gen = self.design_blocks.place_gen.wrapping_add(1);
        if let Some(name) = name {
            self.message = Some(format!("Cancelled placing {name}."));
        }
        self.refocus = true;
    }

    /// Place the currently selected design block as a hierarchical sheet (`drawSheetFromDesignBlock`, Step 2b).
    pub(super) fn place_selected_design_block_as_sheet(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(entry) = self.design_blocks.selected_entry().cloned() else {
            let msg = "Select a design block in the Design Blocks panel first.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.design_blocks.is_open = true;
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };
        self.begin_place_design_block_as_sheet(entry)
    }

    /// Enter `Mode::BlockSheet` to draw the sheet rectangle for `entry` (Step 2b).
    /// Nothing is written to disk or the schematic until the Sheet Properties dialog is confirmed.
    pub(super) fn begin_place_design_block_as_sheet(
        &mut self,
        entry: crate::editors::design_block_io::DesignBlockEntry,
    ) -> Result<(), String> {
        let _path = self.sheet_for_import()?;
        self.design_blocks.panel_error = None;
        if entry.schematic.is_none() {
            let msg = "Design block has no schematic to place.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            return Err(msg);
        }
        self.design_blocks.placing_block = None;
        self.design_blocks.rearm_repeat = None;
        self.design_blocks.place_gen = self.design_blocks.place_gen.wrapping_add(1);
        self.design_blocks.placing_sheet = Some(entry.clone());
        self.sheet()?.tools.set_mode(Mode::BlockSheet);
        self.message = Some(format!(
            "Click and drag (or click two corners) to place {} as a sheet. Esc to cancel.",
            entry.name
        ));
        Ok(())
    }

    /// KiCad's `eeschema.InteractiveDrawing.drawSheetFromFile` (`sch_drawing_tools.cpp:2811-2930`):
    /// prompts for a `.kicad_sch` file (falling back to `Ask::DrawSheetFromFile`) and enters
    /// `Mode::BlockSheet` to draw a hierarchical sheet symbol backed by a copy of that file.
    pub(super) fn draw_sheet_from_file(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let path = self.sheet_for_import()?;
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Draw Sheet from File".into()),
        };
        let answer = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let file = match answer.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => return,
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                if this.mode() == EditorMode::Schematic
                    && this.sheet().is_ok_and(|s| s.doc.path() == path)
                {
                    match file {
                        Some(file) => {
                            let res = this.begin_draw_sheet_from_file(file);
                            this.say(res);
                        }
                        None => this.ask(Ask::DrawSheetFromFile, ""),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        Ok(())
    }

    /// Validate a chosen `.kicad_sch` file and enter `Mode::BlockSheet` to place it as a sheet.
    pub(super) fn begin_draw_sheet_from_file(&mut self, file: PathBuf) -> Result<(), String> {
        let _path = self.sheet_for_import()?;
        let entry = sheet_file_entry(&file)?;
        self.begin_place_design_block_as_sheet(entry)
    }

    /// Called after `Mode::BlockSheet` captures the drawn box `(corner, size)`:
    /// opens the Sheet Properties dialog pre-filled with KiCad's `UniqueSheetName` and `<Block>.kicad_sch`.
    pub(super) fn open_block_sheet_dialog(&mut self, corner: XY, size: XY) {
        let Some(entry) = self.design_blocks.placing_sheet.clone() else {
            return;
        };
        let existing_names: std::collections::HashSet<String> = self
            .sheet()
            .ok()
            .and_then(|s| s.doc.text().ok())
            .and_then(|t| crate::editors::sexpr::parse(&t).ok())
            .map(|root| {
                root.all("sheet")
                    .filter_map(|s| s.sheet_name())
                    .collect()
            })
            .unwrap_or_default();
        let sheet_name = if entry.lib_name.is_empty() {
            entry.name.clone()
        } else {
            crate::editors::design_block_sheet::unique_sheet_name(&existing_names, &entry.name)
        };
        let sheet_file = crate::editors::design_block_sheet::default_sheet_file(&entry);
        self.design_blocks.sheet_dialog = Some(crate::editors::design_block_panel::BlockSheetDialog {
            entry,
            corner,
            size,
            sheet_name,
            sheet_file,
            focus: crate::editors::design_block_panel::BlockSheetFocus::Name,
            existing_prompt: None,
            missing_subsheets_prompt: None,
            error: None,
        });
    }

    /// Ancestor files of the currently open schematic (including the current sheet itself)
    /// for hierarchy recursion checks.
    fn current_sheet_ancestors(&mut self) -> Vec<PathBuf> {
        let Some(cur) = self.sheet().ok().map(|s| s.doc.path().to_owned()) else {
            return vec![];
        };
        let mut ancestors = vec![cur.clone()];
        if let Some(tree) = &self.hierarchy.tree {
            for node in tree.nodes.iter().filter(|n| is_file(&n.file, &cur)) {
                let mut p = node.instance_path.trim_end_matches('/').to_string();
                while let Some((parent, _)) = p.rsplit_once('/') {
                    if let Some(anc) = tree
                        .nodes
                        .iter()
                        .find(|n| n.instance_path.trim_end_matches('/') == parent)
                    {
                        if !ancestors.iter().any(|a| is_file(a, &anc.file)) {
                            ancestors.push(anc.file.clone());
                        }
                    }
                    if parent.is_empty() {
                        break;
                    }
                    p = parent.to_string();
                }
            }
            // A repeated sheet can add ancestors after the first visit to the root.
            // Keep the owning project last for SheetPaths::for_ancestors.
            ancestors.retain(|a| !is_file(a, &tree.root_file));
            ancestors.push(tree.root_file.clone());
        }
        ancestors
    }

    /// Snapshot of all open schematic tabs' in-memory texts (`path -> text`).
    fn open_schematic_texts(&mut self) -> HashMap<PathBuf, String> {
        let mut out = HashMap::new();
        for s in self.open_schematics() {
            if let Ok(text) = s.doc.text() {
                out.insert(s.doc.path().to_owned(), text);
            }
        }
        out
    }

    /// Validate `BlockSheetDialog` when the user presses OK / Enter.
    /// If the target file already exists on disk or in the hierarchy, shows the 3-choice Link prompt;
    /// otherwise proceeds immediately to copy and commit.
    pub(super) fn confirm_block_sheet_dialog(&mut self) {
        let Some(dlg) = self.design_blocks.sheet_dialog.clone() else {
            return;
        };
        let sheet_name = dlg.sheet_name.trim().to_string();
        if sheet_name.is_empty() {
            if let Some(d) = &mut self.design_blocks.sheet_dialog {
                d.error = Some("Sheet name cannot be empty.".into());
            }
            return;
        }
        let rel_file = match crate::editors::design_block_sheet::normalize_sheet_file(&dlg.sheet_file) {
            Ok(f) => f,
            Err(e) => {
                if let Some(d) = &mut self.design_blocks.sheet_dialog {
                    d.error = Some(e);
                }
                return;
            }
        };
        let Ok(cur_path) = self.sheet().map(|s| s.doc.path().to_owned()) else {
            return;
        };
        let ancestors = self.current_sheet_ancestors();
        let target_path = match crate::editors::design_block_sheet::resolve_sheet_path_with_vars(
            &cur_path,
            &ancestors,
            &rel_file,
        ) {
            Ok(p) => p,
            Err(e) => {
                if let Some(d) = &mut self.design_blocks.sheet_dialog {
                    d.error = Some(e);
                }
                return;
            }
        };
        // Refuse an ancestor (including the current sheet itself) immediately; defer full
        // descendant recursion checks to `commit_block_sheet_dialog_inner` so an existing
        // non-ancestor cyclic file still reaches the 3-choice Link / Use new file prompt.
        if ancestors
            .iter()
            .any(|a| crate::editors::design_block_sheet::same_path(a, &target_path))
        {
            let target_name = target_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("this file");
            if let Some(d) = &mut self.design_blocks.sheet_dialog {
                d.error = Some(format!(
                    "Cannot link '{target_name}' here: it would create a recursive sheet hierarchy."
                ));
            }
            return;
        }
        let hierarchy_files: Vec<PathBuf> = self
            .hierarchy
            .tree
            .as_ref()
            .map(|t| t.unique_files())
            .unwrap_or_default();
        if let Some(existing_path) =
            crate::editors::design_block_sheet::find_existing_sheet_file(
                &target_path,
                &hierarchy_files,
            )
        {
            let real_spelling = crate::editors::design_block_sheet::relative_sheet_spelling(
                &cur_path,
                &existing_path,
            );
            let suggest_base = if rel_file.contains("${") {
                rel_file.as_str()
            } else {
                real_spelling.as_str()
            };
            let suggested = crate::editors::design_block_sheet::suggest_free_sheet_file_with_vars(
                &cur_path,
                &ancestors,
                &hierarchy_files,
                suggest_base,
            );
            if let Some(d) = &mut self.design_blocks.sheet_dialog {
                d.sheet_file = rel_file;
                d.error = None;
                d.existing_prompt = Some(crate::editors::design_block_panel::ExistingSheetPrompt {
                    display_file: real_spelling,
                    suggested_new_file: suggested,
                });
            }
            return;
        }
        self.commit_block_sheet_dialog(false);
    }

    /// Commit Step 2b after Sheet Properties OK (or after choosing Link / Use new file in the
    /// 3-choice existing-file prompt):
    /// - Holds `person_turn()` and refuses BEFORE copying or committing if numbering is enabled
    ///   and the linked file or any sheet below it has unsaved edits (in any pane or by an agent).
    /// - Freshly reads the block, copies or links the child schematic, rolls back any newly
    ///   created file on failure.
    /// - Commits `(sheet ...)` + hidden JSON fields + auto-placed sheet pins + optional
    ///   `(group ... (lib_id ...))` in ONE atomic undo step.
    /// - Annotates symbols in the newly placed sheet ONLY when `auto_annotate && !keep_annotations`,
    ///   using all-or-none file writes with put-back and reloading any clean open tabs.
    pub(super) fn commit_block_sheet_dialog(&mut self, link_existing: bool) {
        self.commit_block_sheet_dialog_inner(link_existing, false);
    }

    pub(super) fn commit_block_sheet_dialog_inner(
        &mut self,
        link_existing: bool,
        allow_partial: bool,
    ) {
        let _turn = crate::engine::person_turn();
        let Some(dlg) = self.design_blocks.sheet_dialog.clone() else {
            return;
        };
        let sheet_name = dlg.sheet_name.trim().to_string();
        let Ok(cur_path) = self.sheet().map(|s| s.doc.path().to_owned()) else {
            return;
        };
        let ancestors = self.current_sheet_ancestors();
        let open_texts = self.open_schematic_texts();

        // Validate target path, recursion (including self/descendant cycles), and missing
        // descendant sub-sheets BEFORE touching disk or mutating the schematic.
        let rel_check = match crate::editors::design_block_sheet::normalize_sheet_file(&dlg.sheet_file) {
            Ok(f) => f,
            Err(e) => {
                if let Some(d) = &mut self.design_blocks.sheet_dialog {
                    d.existing_prompt = None;
                    d.missing_subsheets_prompt = None;
                    d.error = Some(e);
                }
                return;
            }
        };
        let target_path = match crate::editors::design_block_sheet::resolve_sheet_path_with_vars(
            &cur_path,
            &ancestors,
            &rel_check,
        ) {
            Ok(p) => p,
            Err(e) => {
                if let Some(d) = &mut self.design_blocks.sheet_dialog {
                    d.existing_prompt = None;
                    d.missing_subsheets_prompt = None;
                    d.error = Some(e);
                }
                return;
            }
        };
        let root_tree_opt: Option<crate::editors::sexpr::Sexpr> = if link_existing {
            open_texts
                .iter()
                .find(|(p, _)| crate::editors::design_block_sheet::same_path(p, &target_path))
                .map(|(_, t)| t.clone())
                .or_else(|| std::fs::read_to_string(&target_path).ok())
                .and_then(|t| crate::editors::sexpr::parse(&t).ok())
                .filter(|t| t.key() == "kicad_sch")
        } else {
            dlg.entry
                .schematic
                .as_ref()
                .and_then(|src| std::fs::read_to_string(src).ok())
                .and_then(|t| crate::editors::sexpr::parse(&t).ok())
                .filter(|t| t.key() == "kicad_sch")
        };
        if let Some(ref root_tree) = root_tree_opt {
            if let Err(e) = crate::editors::design_block_sheet::check_sheet_recursion(
                &target_path,
                &ancestors,
                &open_texts,
                Some(root_tree),
            ) {
                if let Some(d) = &mut self.design_blocks.sheet_dialog {
                    d.existing_prompt = None;
                    d.missing_subsheets_prompt = None;
                    d.error = Some(e);
                }
                return;
            }
            if !allow_partial {
                if !link_existing
                    && let Some(parent) = target_path.parent()
                    && !parent.as_os_str().is_empty()
                    && !parent.exists()
                {
                    if let Some(d) = &mut self.design_blocks.sheet_dialog {
                        d.existing_prompt = None;
                        d.missing_subsheets_prompt = None;
                        d.error = Some(format!("Folder '{}' does not exist.", parent.display()));
                    }
                    return;
                }
                let missing = crate::editors::design_block_sheet::find_missing_subsheets(
                    &target_path,
                    &ancestors,
                    &open_texts,
                    Some(root_tree),
                );
                if !missing.is_empty() {
                    if let Some(d) = &mut self.design_blocks.sheet_dialog {
                        d.existing_prompt = None;
                        d.error = None;
                        d.missing_subsheets_prompt =
                            Some(crate::editors::design_block_panel::MissingSubsheetsPrompt {
                                link_existing,
                                missing_files: missing,
                            });
                    }
                    return;
                }
            }
        }

        let will_annotate = self.auto_annotate && !self.design_blocks.keep_annotations;
        let mut allowed_write_set: std::collections::HashSet<PathBuf> =
            std::collections::HashSet::new();
        if will_annotate {
            let mut affected = if link_existing {
                crate::editors::design_block_sheet::collect_sheet_subtree_files(
                    &ancestors,
                    &target_path,
                    &open_texts,
                    None,
                )
            } else {
                // Newly created child file + any existing sub-sheets referenced by the block.
                let mut sub = std::collections::HashSet::new();
                if let Some(ref tree) = root_tree_opt {
                    sub = crate::editors::design_block_sheet::collect_sheet_subtree_files(
                        &ancestors,
                        &target_path,
                        &open_texts,
                        Some(tree),
                    );
                } else {
                    sub.insert(
                        std::fs::canonicalize(&target_path).unwrap_or_else(|_| target_path.clone()),
                    );
                }
                sub
            };
            let cur_canon = std::fs::canonicalize(&cur_path).unwrap_or_else(|_| cur_path.clone());
            affected.remove(&cur_canon);
            match unsaved_names(&affected) {
                Ok(Some(names)) => {
                    if let Some(d) = &mut self.design_blocks.sheet_dialog {
                        d.existing_prompt = None;
                        d.error = Some(format!(
                            "Save the schematic first. Other sheets with unsaved changes: {names}"
                        ));
                    }
                    return;
                }
                Err(e) => {
                    if let Some(d) = &mut self.design_blocks.sheet_dialog {
                        d.existing_prompt = None;
                        d.error = Some(e);
                    }
                    return;
                }
                Ok(None) => {}
            }
            // Also check for agent-modified sheets outside the target subtree whose live text
            // cannot be read for planning, so we never silently ignore their references.
            match crate::engine::unsaved_apart() {
                Ok(apart) => {
                    let unreadable: Vec<String> = apart
                        .into_iter()
                        .filter(|p| crate::engine::text_of(p).is_err())
                        .map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned())
                        .collect();
                    if !unreadable.is_empty() {
                        if let Some(d) = &mut self.design_blocks.sheet_dialog {
                            d.existing_prompt = None;
                            d.error = Some(format!(
                                "Save or reload agent-modified sheets first: {}",
                                unreadable.join(", ")
                            ));
                        }
                        return;
                    }
                }
                Err(e) => {
                    if let Some(d) = &mut self.design_blocks.sheet_dialog {
                        d.existing_prompt = None;
                        d.error = Some(format!(
                            "Cannot tell whether an agent has changed a sheet: {e}. Try again"
                        ));
                    }
                    return;
                }
            }
            allowed_write_set = affected;
        }

        let prepared = match crate::editors::design_block_sheet::prepare_block_sheet_file(
            &dlg.entry,
            &cur_path,
            &ancestors,
            &open_texts,
            &dlg.sheet_file,
            link_existing,
        ) {
            Ok(p) => p,
            Err(e) => {
                if let Some(d) = &mut self.design_blocks.sheet_dialog {
                    d.existing_prompt = None;
                    d.error = Some(e);
                }
                return;
            }
        };

        let (version, existing_groups, before_sheet_uuids) = {
            let Ok(sheet) = self.sheet() else {
                crate::editors::design_block_sheet::rollback_created_sheet_file(
                    &prepared.created_file,
                );
                return;
            };
            let version = sheet.doc.board_version().unwrap_or(0);
            let parsed = sheet
                .doc
                .text()
                .ok()
                .and_then(|t| crate::editors::sexpr::parse(&t).ok());
            let groups: std::collections::HashSet<String> = parsed
                .as_ref()
                .map(|root| {
                    root.all("group")
                        .map(|g| g.arg(0))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let sheet_uuids: std::collections::HashSet<String> = parsed
                .as_ref()
                .map(|root| {
                    root.all("sheet")
                        .filter_map(|s| s.get("uuid").map(|u| u.arg(0)))
                        .collect()
                })
                .unwrap_or_default();
            (version, groups, sheet_uuids)
        };

        const GROUPED_SINCE: i64 = 20250101;
        let mut group_skipped_old_format = false;
        let group = if self.design_blocks.place_as_group && !dlg.entry.lib_name.is_empty() {
            if version >= GROUPED_SINCE {
                let gname = crate::engine::unique_group_name(&prepared.block_name, &existing_groups);
                Some((gname, prepared.lib_id.clone()))
            } else {
                group_skipped_old_format = true;
                None
            }
        } else {
            None
        };

        let edit = Edit::SheetFromDesignBlock {
            at: dlg.corner,
            size: dlg.size,
            name: sheet_name.clone(),
            file: prepared.rel_file.clone(),
            pages: self.pages(),
            fields: prepared.fields.clone(),
            pins: if self.editing.auto_place_sheet_pins {
                prepared.pins.clone()
            } else {
                Vec::new()
            },
            group: group.clone(),
        };

        let made = match self.apply(&[edit]) {
            Ok(ids) => ids,
            Err(e) => {
                // Rollback: delete the child schematic file ONLY if this run created it.
                crate::editors::design_block_sheet::rollback_created_sheet_file(
                    &prepared.created_file,
                );
                if let Some(d) = &mut self.design_blocks.sheet_dialog {
                    d.existing_prompt = None;
                    d.error = Some(e);
                }
                return;
            }
        };

        // Find the newly added sheet's UUID and actual (possibly uniquified) Sheetname so we
        // annotate only this sheet instance and report the real placed name in the status bar.
        let added_sheet: Option<(String, Option<String>)> = self
            .sheet()
            .ok()
            .and_then(|s| s.doc.text().ok())
            .and_then(|t| crate::editors::sexpr::parse(&t).ok())
            .and_then(|root| {
                root.all("sheet").find_map(|s| {
                    let u = s.get("uuid").map(|u| u.arg(0))?;
                    (!before_sheet_uuids.contains(&u)).then(|| (u, s.sheet_name()))
                })
            });
        let new_sheet_uuid = added_sheet.as_ref().map(|(u, _)| u.clone());
        let placed_sheet_name = added_sheet
            .and_then(|(_, n)| n)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| sheet_name.clone());

        self.follow_sheets();

        // KiCad 17.4 (`sch_drawing_tools.cpp:3057`): annotate ONLY when auto_annotate is ON and
        // keep_annotations is OFF. When both are OFF, do NOT clear references.
        let mut ann_note = String::new();
        if will_annotate
            && let Some(ref suuid) = new_sheet_uuid
        {
            // Canonicalize target_path now that it exists on disk (if newly created).
            allowed_write_set.insert(
                std::fs::canonicalize(&prepared.target_path)
                    .unwrap_or_else(|_| prepared.target_path.clone()),
            );
            match self.annotate_placed_design_block_sheet(&cur_path, suuid, &allowed_write_set) {
                Ok(n) if n > 0 => {
                    ann_note = format!(" ({n} sheet file{} annotated)", if n == 1 { "" } else { "s" });
                }
                Ok(_) => {}
                Err(e) => {
                    ann_note = format!(" (annotation skipped: {e})");
                }
            }
        }

        // Select the placed group (if grouped) or sheet, matching KiCad 17.4:3087-3090.
        let repeat = self.design_blocks.repeated_placement;
        if let Ok(sheet) = self.sheet() {
            sheet.tools.selection = if group.is_some() {
                made.last().copied().into_iter().collect()
            } else {
                made.first().copied().into_iter().collect()
            };
            if repeat {
                sheet.tools.set_mode(Mode::BlockSheet);
            } else {
                sheet.tools.set_mode(Mode::Select);
            }
        }
        if !repeat {
            self.design_blocks.placing_sheet = None;
        }

        self.design_blocks.sheet_dialog = None;
        self.refocus = true;
        let action_verb = if link_existing { "Linked" } else { "Placed" };
        let mut msg = format!(
            "{action_verb} sheet '{}' ({}){ann_note}",
            placed_sheet_name, prepared.rel_file
        );
        if group_skipped_old_format {
            msg.push_str(
                ". Placed without a group, because this sheet was saved in a format older than KiCad 9.",
            );
        }
        self.message = Some(msg);
    }

    /// Run `AnnotateSchematic` scoped recursively to the newly placed sheet instance only.
    /// Uses `select_parent_instance_path` (`shown_copy()` / `hierarchy.active_instance()`) so a
    /// parent sheet instantiated multiple times annotates the active copy on screen; passes live
    /// texts of all open/unsaved sheets to the planner; refuses to write any file outside
    /// `allowed_write_set`; writes atomically all-or-none with put-back; and reloads clean open tabs.
    fn annotate_placed_design_block_sheet(
        &mut self,
        parent_sheet_path: &Path,
        new_sheet_uuid: &str,
        allowed_write_set: &std::collections::HashSet<PathBuf>,
    ) -> Result<usize, String> {
        let root = self
            .hierarchy
            .tree
            .as_ref()
            .map(|t| t.root_file.clone())
            .unwrap_or_else(|| parent_sheet_path.to_owned());
        let shown_copy = self
            .sheet()
            .ok()
            .and_then(|s| s.doc.shown_copy())
            .map(|(_, path)| path);
        let active_instance = self.hierarchy.active_instance().map(|(_, path)| path);
        let fallback_first = self.hierarchy.tree.as_ref().and_then(|t| {
            t.nodes
                .iter()
                .find(|n| is_file(&n.file, parent_sheet_path))
                .map(|n| t.kicad_instance_path(n))
        });
        let root_uuid = self
            .sheet()
            .ok()
            .and_then(|s| s.doc.text().ok())
            .and_then(|t| crate::editors::sexpr::parse(&t).ok())
            .and_then(|r| r.get("uuid").map(|u| u.arg(0)));
        let parent_instance_path =
            crate::editors::design_block_sheet::select_parent_instance_path(
                shown_copy.as_deref(),
                active_instance.as_deref(),
                fallback_first.as_deref(),
                root_uuid.as_deref(),
            );
        let target_sheet_path = format!(
            "{}/{}",
            parent_instance_path.trim_end_matches('/'),
            new_sheet_uuid
        );
        let rules = self.numbering_rules();
        let algo = match rules.by {
            Some(100) => Some("sheet_x100".to_string()),
            Some(1000) => Some("sheet_x1000".to_string()),
            _ => Some("incremental".to_string()),
        };
        let how = crate::engine::Numbering {
            sheet: Some(target_sheet_path),
            by_y: rules.sort_by_y,
            reset: true,
            by_page: rules.by == Some(100),
            algo,
            recursive: true,
            start: rules.start as u32,
        };
        // Give the planner the live text of every open/unsaved sheet in this pane and other panes
        // (and any agent-modified sheet readable via `text_of`), so unsaved parent sheets and
        // unsaved symbols elsewhere in the project are counted accurately.
        let mut live_texts: HashMap<PathBuf, String> = self.open_schematic_texts();
        for p in crate::engine::unsaved_files()
            .into_iter()
            .chain(crate::engine::unsaved_apart().unwrap_or_default())
        {
            if !live_texts.keys().any(|k| is_file(k, &p))
                && let Ok(text) = crate::engine::text_of(&p)
            {
                live_texts.insert(p, text);
            }
        }
        let open_texts: Vec<(PathBuf, String)> = live_texts.into_iter().collect();
        let planned = crate::engine::annotate_sheet_files(&root, &open_texts, &how)?;

        // Safety invariant: write ONLY files that were checked in `allowed_write_set`.
        // If the planner returned any unexpected file (outside `allowed_write_set`), stop and write nothing.
        let mut to_write: Vec<(PathBuf, String)> = Vec::new();
        for (p, new_text) in planned {
            if is_file(&p, parent_sheet_path) {
                continue;
            }
            let canon = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
            if !allowed_write_set.contains(&canon)
                && !allowed_write_set.iter().any(|a| is_file(a, &p))
            {
                return Err(format!(
                    "Unexpected file '{}' returned by annotation; nothing was written",
                    p.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
            to_write.push((p, new_text));
        }

        let written = crate::editors::design_block_sheet::write_files_all_or_none(&to_write)?;

        // Reload any clean open parked schematic tabs whose file was just annotated on disk,
        // so switching to that tab shows the new numbers and Save never reports a disk conflict.
        for (path, _) in &to_write {
            for sheet in self.parked_schematics.values_mut() {
                if is_file(sheet.doc.path(), path)
                    && !sheet.doc.unsaved_now()
                    && let Ok(doc) = Document::open(path)
                    && let Ok(read) = Sheet::read(doc, None)
                {
                    read.0.publish();
                    let mut old = sheet.take_over(read);
                    old.doc.withdraw();
                }
            }
        }
        Ok(written)
    }

    /// Return the active sheet copy identifier (`shown_copy` or `active_instance`), if any.
    fn active_sheet_copy_id(&mut self) -> Option<String> {
        self.sheet()
            .ok()
            .and_then(|s| s.doc.shown_copy())
            .map(|(_, path)| path)
            .or_else(|| self.hierarchy.active_instance().map(|(_, path)| path))
    }

    /// Extract the default block name and non-mandatory user fields of the currently active sheet.
    /// For a root sheet, returns `(file_stem, vec![])`.
    /// For a child sheet, resolves the active `(sheet ...)` node in its parent schematic (requiring
    /// live text if the parent is open or unsaved elsewhere, never silently falling back to disk or
    /// dropping fields) and extracts `Sheetname` and all user-defined `(property ...)` fields
    /// (excluding `Sheetname` and `Sheetfile`), matching KiCad 17.4 (`sch_design_block_utils.cpp:95-103`).
    fn current_sheet_name_and_fields(&mut self) -> Result<(String, Vec<(String, String)>), String> {
        let cur_path = self.sheet()?.doc.path().to_owned();
        let fallback_name = cur_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();

        let copy_id = self.active_sheet_copy_id();
        let parent_lookup = match self.hierarchy.tree.as_ref() {
            None => None,
            Some(tree) => {
                let Some(active_node) = copy_id
                    .as_deref()
                    .and_then(|kp| {
                        let trimmed = kp.trim_end_matches('/');
                        tree.nodes.iter().find(|n| {
                            is_file(&n.file, &cur_path) && tree.kicad_instance_path(n) == trimmed
                        })
                    })
                    .or_else(|| tree.nodes.iter().find(|n| is_file(&n.file, &cur_path)))
                else {
                    return Err("Cannot find the active sheet in the schematic hierarchy.".into());
                };

                if active_node.instance_path == "/" {
                    None
                } else {
                    let trimmed = active_node.instance_path.trim_end_matches('/');
                    let (parent_inst, sheet_uuid) = trimmed
                        .rsplit_once('/')
                        .ok_or_else(|| "Cannot determine parent sheet for this child sheet.".to_string())?;
                    let parent_key = if parent_inst.is_empty() { "/" } else { parent_inst };
                    let parent_node = tree
                        .find_by_path(parent_key)
                        .ok_or_else(|| "Parent sheet is missing from the schematic hierarchy.".to_string())?;
                    Some((parent_node.file.clone(), sheet_uuid.to_string()))
                }
            }
        };

        let Some((parent_file, sheet_uuid)) = parent_lookup else {
            return Ok((fallback_name, Vec::new()));
        };

        // Check if parent sheet is open in this pane or has unsaved edits elsewhere:
        // in that case we MUST read its live text (never silently fall back to stale disk text).
        let open_texts = self.open_schematic_texts();
        let parent_open_here = open_texts
            .iter()
            .find(|(p, _)| is_file(p, &parent_file))
            .map(|(_, t)| t.clone());

        let parent_text = if let Some(t) = parent_open_here {
            t
        } else {
            let apart = crate::engine::unsaved_apart().map_err(|e| {
                format!(
                    "Cannot tell whether an agent has changed parent sheet '{}': {e}",
                    parent_file.file_name().unwrap_or_default().to_string_lossy()
                )
            })?;
            let parent_unsaved_elsewhere = crate::engine::unsaved_files()
                .into_iter()
                .chain(apart)
                .any(|p| is_file(&p, &parent_file));
            if parent_unsaved_elsewhere {
                crate::engine::text_of(&parent_file).map_err(|e| {
                    format!(
                        "Cannot read live text of unsaved parent sheet '{}': {e}",
                        parent_file.file_name().unwrap_or_default().to_string_lossy()
                    )
                })?
            } else if let Ok(t) = crate::engine::text_of(&parent_file) {
                t
            } else {
                std::fs::read_to_string(&parent_file).map_err(|e| {
                    format!(
                        "Cannot read parent sheet '{}': {e}",
                        parent_file.file_name().unwrap_or_default().to_string_lossy()
                    )
                })?
            }
        };

        let tree = crate::editors::sexpr::parse(&parent_text).map_err(|e| {
            format!(
                "Cannot parse parent sheet '{}': {e}",
                parent_file.file_name().unwrap_or_default().to_string_lossy()
            )
        })?;
        let sheet_node = tree
            .all("sheet")
            .find(|s| s.get("uuid").is_some_and(|u| u.arg(0) == sheet_uuid))
            .ok_or_else(|| {
                format!(
                    "Cannot find this child sheet in parent '{}'.",
                    parent_file.file_name().unwrap_or_default().to_string_lossy()
                )
            })?;

        let mut name = fallback_name;
        let mut fields = Vec::new();
        for prop in sheet_node.all("property") {
            let k = prop.arg(0);
            let v = prop.arg(1);
            if k.eq_ignore_ascii_case("Sheetname") {
                if !v.trim().is_empty() {
                    name = v.trim().to_string();
                }
            } else if !k.eq_ignore_ascii_case("Sheetfile") && !k.trim().is_empty() {
                fields.push((k, v));
            }
        }
        Ok((name, fields))
    }

    /// Read the active schematic's live in-memory text (never reading disk instead of unsaved
    /// edits, and never saving the open sheet) and verify it has no nested sheets.
    fn live_sheet_text_for_design_block(&mut self) -> Result<String, String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Open a schematic sheet first.".into());
        }
        let text = self
            .sheet()?
            .doc
            .text()
            .map_err(|e| format!("Cannot read live schematic text: {e}"))?;
        crate::editors::design_block_write::check_schematic_has_no_nested_sheets(&text)?;
        Ok(text)
    }

    /// Step 3a: Save the active schematic sheet as a design block (`SchDesignBlockControl.saveSheetAsDesignBlock`).
    /// Dialog order (matches KiCad 17.4): Properties dialog first, then Overwrite prompt if the
    /// chosen block name already exists in the selected library.
    pub(super) fn open_save_sheet_as_design_block(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() == EditorMode::Pcb {
            return self.open_save_board_as_design_block(cx);
        }
        let _ = self.live_sheet_text_for_design_block()?;
        self.design_blocks.is_open = true;
        self.design_blocks.search_focused = false;
        self.design_blocks.panel_error = None;

        let Some((lib_name, lib_dir)) = self.design_blocks.target_library_for_save() else {
            let msg = "Please select a library to save the design block to.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };

        let (default_name, sheet_fields) = self.current_sheet_name_and_fields()?;
        let source_sheet_path = self.sheet()?.doc.path().to_owned();
        let source_sheet_copy = self.active_sheet_copy_id();
        self.design_blocks.save_sheet_dialog =
            Some(crate::editors::design_block_panel::BlockSaveSheetDialog {
                is_update: false,
                lib_dir,
                lib_name,
                name: default_name,
                description: String::new(),
                keywords: String::new(),
                fields: sheet_fields,
                source: crate::editors::design_block_panel::SaveBlockSource::ActiveSheet {
                    path: source_sheet_path,
                    copy: source_sheet_copy,
                },
                focus: crate::editors::design_block_panel::BlockPropFocus::Name,
                overwrite_prompt: None,
                allow_overwrite: false,
                expected_stamp: None,
                damaged_meta: false,
                replace_damaged: false,
                external_conflict: false,
                busy: false,
                missing_subsheets: None,
                accepted_missing_subsheets: std::collections::BTreeSet::new(),
                warnings: Vec::new(),
                error: None,
            });
        Ok(())
    }

    /// Step 4b: Save the active PCB board as a design block (`PcbDesignBlockControl.saveBoardAsDesignBlock`).
    /// Dialog order (matches KiCad 17.4): Properties dialog first (default = board stem),
    /// then Overwrite prompt if the chosen block name already exists.
    fn open_save_board_as_design_block(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let board_path = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            let _ = sheet
                .doc
                .text()
                .map_err(|e| format!("Cannot read live board text: {e}"))?;
            sheet.doc.path().to_owned()
        };
        self.design_blocks.is_open = true;
        self.design_blocks.search_focused = false;
        self.design_blocks.panel_error = None;
        let Some((lib_name, lib_dir)) = self.design_blocks.target_library_for_save() else {
            let msg = "Please select a library to save the design block to.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };
        let default_name = board_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "board".into());
        self.design_blocks.save_sheet_dialog =
            Some(crate::editors::design_block_panel::BlockSaveSheetDialog {
                is_update: false,
                lib_dir,
                lib_name,
                name: default_name,
                description: String::new(),
                keywords: String::new(),
                fields: Vec::new(),
                source: crate::editors::design_block_panel::SaveBlockSource::ActiveBoard {
                    path: board_path,
                    skip_properties: false,
                },
                focus: crate::editors::design_block_panel::BlockPropFocus::Name,
                overwrite_prompt: None,
                allow_overwrite: false,
                expected_stamp: None,
                damaged_meta: false,
                replace_damaged: false,
                external_conflict: false,
                busy: false,
                missing_subsheets: None,
                accepted_missing_subsheets: std::collections::BTreeSet::new(),
                warnings: Vec::new(),
                error: None,
            });
        Ok(())
    }

    /// Step 4b: Update the selected design block from the active PCB board
    /// (`PcbDesignBlockControl.updateDesignBlockFromBoard`).
    /// Dialog order (matches KiCad 17.4): Overwrite existing layout prompt only (NO Properties dialog);
    /// writes `.kicad_pcb` only and preserves `.json`, `.kicad_sch`, and extra files.
    fn open_update_design_block_from_board(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let board_path = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            let _ = sheet
                .doc
                .text()
                .map_err(|e| format!("Cannot read live board text: {e}"))?;
            sheet.doc.path().to_owned()
        };
        self.design_blocks.is_open = true;
        self.design_blocks.search_focused = false;
        self.design_blocks.panel_error = None;
        let (Some(entry), Some(lib_dir)) = (
            self.design_blocks.selected_entry().cloned(),
            self.design_blocks.selected_library_dir(),
        ) else {
            let msg = "Please select a design block to save the layout to.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };
        let (fresh, stamp) = crate::editors::design_block_write::load_fresh_with_stamp(&entry)?;
        let has_pcb = fresh.board.is_some();
        let overwrite_prompt = if has_pcb {
            Some(format!(
                "Design block '{}' already contains a layout. Overwrite existing layout?",
                fresh.lib_id()
            ))
        } else {
            None
        };
        self.design_blocks.save_sheet_dialog =
            Some(crate::editors::design_block_panel::BlockSaveSheetDialog {
                is_update: true,
                lib_dir,
                lib_name: fresh.lib_name.clone(),
                name: fresh.name.clone(),
                description: fresh.description.clone(),
                keywords: fresh.keywords.clone(),
                fields: fresh.fields.clone(),
                source: crate::editors::design_block_panel::SaveBlockSource::ActiveBoard {
                    path: board_path,
                    skip_properties: true,
                },
                focus: crate::editors::design_block_panel::BlockPropFocus::Keywords,
                overwrite_prompt,
                allow_overwrite: !has_pcb,
                expected_stamp: Some(stamp),
                damaged_meta: fresh.metadata_error.is_some(),
                replace_damaged: false,
                external_conflict: false,
                busy: false,
                missing_subsheets: None,
                accepted_missing_subsheets: std::collections::BTreeSet::new(),
                warnings: Vec::new(),
                error: None,
            });
        if !has_pcb {
            self.execute_save_sheet_dialog(cx);
        }
        Ok(())
    }

    /// Collect selected top-level board UUIDs, entered group UUID, and descriptions of any
    /// selected footprint children (pads/texts) that cannot be saved standalone in a design block.
    fn collect_board_selection_for_design_block(
        &mut self,
    ) -> Result<(PathBuf, String, Vec<String>, Option<String>, Vec<String>), String> {
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let ids = sheet.tools.ordered();
        let children_count = sheet.children.len();
        let entered = sheet.entered_group;
        let path = sheet.doc.path().to_owned();
        let text = sheet
            .doc
            .text()
            .map_err(|e| format!("Cannot read live board text: {e}"))?;

        let mut top_uuids = Vec::new();
        let mut dropped_children = Vec::new();
        for id in ids {
            if crate::engine::is_piece(id) {
                let label = if crate::engine::is_pad(id) {
                    "footprint pad".to_string()
                } else {
                    "footprint text".to_string()
                };
                dropped_children.push(label);
                continue;
            }
            match sheet.doc.uuid(id) {
                Ok(u) if !u.is_empty() => top_uuids.push(u),
                Ok(_) => {
                    return Err(format!(
                        "Selected board item #{id} has an empty UUID; nothing was saved."
                    ));
                }
                Err(e) => {
                    return Err(format!(
                        "Cannot read UUID for selected board item #{id}: {e}; nothing was saved."
                    ));
                }
            }
        }
        if children_count > 0 && dropped_children.is_empty() {
            dropped_children.push(format!(
                "{children_count} footprint child item{}",
                if children_count == 1 { "" } else { "s" }
            ));
        }
        let entered_uuid = match entered {
            Some(gid) => match sheet.doc.uuid(gid) {
                Ok(u) if !u.is_empty() => Some(u),
                Ok(_) => {
                    return Err(format!(
                        "Entered group #{gid} has an empty UUID; nothing was saved."
                    ));
                }
                Err(e) => {
                    return Err(format!(
                        "Cannot read UUID for entered group #{gid}: {e}; nothing was saved."
                    ));
                }
            },
            None => None,
        };
        Ok((path, text, top_uuids, entered_uuid, dropped_children))
    }

    /// Step 4b: Save the current PCB selection as a design block
    /// (`PcbDesignBlockControl.saveSelectionAsDesignBlock`).
    fn open_save_board_selection_as_design_block(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (cur_path, live_text, selected_uuids, entered_group_uuid, dropped_children) =
            self.collect_board_selection_for_design_block()?;
        let prepared = crate::editors::design_block_write::prepare_selection_board(
            &live_text,
            &selected_uuids,
            entered_group_uuid.as_deref(),
            None,
            false,
            &dropped_children,
        )?;
        self.design_blocks.is_open = true;
        self.design_blocks.search_focused = false;
        self.design_blocks.panel_error = None;
        let Some((lib_name, lib_dir)) = self.design_blocks.target_library_for_save() else {
            let msg = "Please select a library to save the design block to.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };
        let fallback_name = cur_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "board".into());
        self.design_blocks.save_sheet_dialog =
            Some(crate::editors::design_block_panel::BlockSaveSheetDialog {
                is_update: false,
                lib_dir,
                lib_name,
                name: prepared.default_name.unwrap_or(fallback_name),
                description: String::new(),
                keywords: String::new(),
                fields: Vec::new(),
                source: crate::editors::design_block_panel::SaveBlockSource::BoardSelection {
                    path: cur_path,
                    selected_uuids,
                    entered_group_uuid,
                    dropped_child_descriptions: dropped_children,
                    skip_properties: false,
                },
                focus: crate::editors::design_block_panel::BlockPropFocus::Name,
                overwrite_prompt: None,
                allow_overwrite: false,
                expected_stamp: None,
                damaged_meta: false,
                replace_damaged: false,
                external_conflict: false,
                busy: false,
                missing_subsheets: None,
                accepted_missing_subsheets: std::collections::BTreeSet::new(),
                warnings: prepared.warnings,
                error: None,
            });
        Ok(())
    }

    /// Step 4b: Update the selected design block from the current PCB selection
    /// (`PcbDesignBlockControl.updateDesignBlockFromSelection`).
    fn open_update_design_block_from_board_selection(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (cur_path, live_text, selected_uuids, entered_group_uuid, dropped_children) =
            self.collect_board_selection_for_design_block()?;
        self.design_blocks.is_open = true;
        self.design_blocks.search_focused = false;
        self.design_blocks.panel_error = None;
        let (Some(entry), Some(lib_dir)) = (
            self.design_blocks.selected_entry().cloned(),
            self.design_blocks.selected_library_dir(),
        ) else {
            let msg = "Please select a design block to save the layout to.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };
        let (fresh, stamp) = crate::editors::design_block_write::load_fresh_with_stamp(&entry)?;
        let target_lib_id = fresh.lib_id();
        let prepared = crate::editors::design_block_write::prepare_selection_board(
            &live_text,
            &selected_uuids,
            entered_group_uuid.as_deref(),
            Some(&target_lib_id),
            true,
            &dropped_children,
        )?;
        let has_pcb = fresh.board.is_some();
        let needs_prompt = has_pcb || !prepared.warnings.is_empty();
        let overwrite_prompt = if has_pcb {
            Some(format!(
                "Design block '{}' already contains a layout. Overwrite existing layout?",
                target_lib_id
            ))
        } else if !prepared.warnings.is_empty() {
            Some(format!(
                "Save selected layout to design block '{}'?",
                target_lib_id
            ))
        } else {
            None
        };
        self.design_blocks.save_sheet_dialog =
            Some(crate::editors::design_block_panel::BlockSaveSheetDialog {
                is_update: true,
                lib_dir,
                lib_name: fresh.lib_name.clone(),
                name: fresh.name.clone(),
                description: fresh.description.clone(),
                keywords: fresh.keywords.clone(),
                fields: fresh.fields.clone(),
                source: crate::editors::design_block_panel::SaveBlockSource::BoardSelection {
                    path: cur_path,
                    selected_uuids,
                    entered_group_uuid,
                    dropped_child_descriptions: dropped_children,
                    skip_properties: true,
                },
                focus: crate::editors::design_block_panel::BlockPropFocus::Keywords,
                overwrite_prompt,
                allow_overwrite: !has_pcb,
                expected_stamp: Some(stamp),
                damaged_meta: fresh.metadata_error.is_some(),
                replace_damaged: false,
                external_conflict: false,
                busy: false,
                missing_subsheets: None,
                accepted_missing_subsheets: std::collections::BTreeSet::new(),
                warnings: prepared.warnings,
                error: None,
            });
        if !needs_prompt {
            self.execute_save_sheet_dialog(cx);
        }
        Ok(())
    }

    /// Step 3a: Update the selected design block from the active schematic sheet
    /// (`SchDesignBlockControl.updateDesignBlockFromSheet`).
    /// Dialog order (matches KiCad 17.4): Overwrite existing schematic prompt FIRST (only if the
    /// block already has a `.kicad_sch`), then Properties in Update mode (Name read-only).
    pub(super) fn open_update_design_block_from_sheet(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() == EditorMode::Pcb {
            return self.open_update_design_block_from_board(cx);
        }
        let _ = self.live_sheet_text_for_design_block()?;
        self.design_blocks.is_open = true;
        self.design_blocks.search_focused = false;
        self.design_blocks.panel_error = None;

        let (Some(entry), Some(lib_dir)) = (
            self.design_blocks.selected_entry().cloned(),
            self.design_blocks.selected_library_dir(),
        ) else {
            let msg = "Please select a design block to save the schematic to.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };

        let (fresh, stamp) = crate::editors::design_block_write::load_fresh_with_stamp(&entry)?;
        let (_, sheet_fields) = self.current_sheet_name_and_fields()?;
        let source_sheet_path = self.sheet()?.doc.path().to_owned();
        let source_sheet_copy = self.active_sheet_copy_id();
        let merged_fields = crate::editors::design_block_write::merge_sheet_fields_into_block(
            &fresh.fields,
            &sheet_fields,
        );
        let has_sch = fresh.schematic.is_some();
        let overwrite_prompt = if has_sch {
            Some(format!(
                "Design block '{}' already contains a schematic. Overwrite existing schematic?",
                fresh.lib_id()
            ))
        } else {
            None
        };

        self.design_blocks.save_sheet_dialog =
            Some(crate::editors::design_block_panel::BlockSaveSheetDialog {
                is_update: true,
                lib_dir,
                lib_name: fresh.lib_name.clone(),
                name: fresh.name.clone(),
                description: fresh.description.clone(),
                keywords: fresh.keywords.clone(),
                fields: merged_fields,
                source: crate::editors::design_block_panel::SaveBlockSource::ActiveSheet {
                    path: source_sheet_path,
                    copy: source_sheet_copy,
                },
                focus: crate::editors::design_block_panel::BlockPropFocus::Keywords,
                overwrite_prompt,
                allow_overwrite: !has_sch,
                expected_stamp: Some(stamp),
                damaged_meta: fresh.metadata_error.is_some(),
                replace_damaged: false,
                external_conflict: false,
                busy: false,
                missing_subsheets: None,
                accepted_missing_subsheets: std::collections::BTreeSet::new(),
                warnings: Vec::new(),
                error: None,
            });
        Ok(())
    }

    /// Read the live schematic text of a child sheet file (preferring open tab, then live engine
    /// text when unsaved elsewhere, never silently falling back to disk on error) and check it has
    /// no nested sheets.
    fn read_child_sheet_text_for_design_block(&mut self, child_path: &Path) -> Result<String, String> {
        let open_texts = self.open_schematic_texts();
        let text = if let Some((_, t)) = open_texts.iter().find(|(p, _)| is_file(p, child_path)) {
            t.clone()
        } else {
            let apart = crate::engine::unsaved_apart().map_err(|e| {
                format!(
                    "Cannot tell whether an agent has changed sheet '{}': {e}",
                    child_path.file_name().unwrap_or_default().to_string_lossy()
                )
            })?;
            let unsaved_elsewhere = crate::engine::unsaved_files()
                .into_iter()
                .chain(apart)
                .any(|p| is_file(&p, child_path));
            if unsaved_elsewhere {
                crate::engine::text_of(child_path).map_err(|e| {
                    format!(
                        "Cannot read live text of unsaved sheet '{}': {e}",
                        child_path.file_name().unwrap_or_default().to_string_lossy()
                    )
                })?
            } else if let Ok(t) = crate::engine::text_of(child_path) {
                t
            } else {
                std::fs::read_to_string(child_path).map_err(|e| {
                    format!(
                        "Cannot read sheet '{}': {e}",
                        child_path.file_name().unwrap_or_default().to_string_lossy()
                    )
                })?
            }
        };
        crate::editors::design_block_write::check_schematic_has_no_nested_sheets(&text)?;
        Ok(text)
    }

    /// Step 3b: Save the current schematic selection as a design block
    /// (`SchDesignBlockControl.saveSelectionAsDesignBlock`).
    pub(super) fn open_save_selection_as_design_block(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() == EditorMode::Pcb {
            return self.open_save_board_selection_as_design_block(cx);
        }
        if self.mode() != EditorMode::Schematic {
            return Err("Open a schematic sheet or board first.".into());
        }
        let (ids, entered, cur_path, live_text) = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            let ids = sheet.tools.ordered();
            let entered = sheet.entered_group;
            let path = sheet.doc.path().to_owned();
            let text = sheet
                .doc
                .text()
                .map_err(|e| format!("Cannot read live schematic text: {e}"))?;
            (ids, entered, path, text)
        };
        if ids.is_empty() {
            return Err("Please select some items to save as a design block.".into());
        }

        self.design_blocks.is_open = true;
        self.design_blocks.search_focused = false;
        self.design_blocks.panel_error = None;
        let Some((lib_name, lib_dir)) = self.design_blocks.target_library_for_save() else {
            let msg = "Please select a library to save the design block to.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };

        let selected_uuids = self.sheet()?.doc.selection_uuids(&ids, entered)?;
        let copy = self.active_sheet_copy_id();
        let fallback_name = cur_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();

        match crate::editors::design_block_write::prepare_selection_schematic(
            &live_text,
            &selected_uuids,
            None,
        )? {
            crate::editors::design_block_write::PreparedSelection::SingleSheet {
                sheet_uuid,
                sheet_name,
                sheet_file,
                fields,
            } => {
                let child_path =
                    crate::editors::design_block_sheet::resolve_sheet_path(&cur_path, &sheet_file);
                let _ = self.read_child_sheet_text_for_design_block(&child_path)?;
                let name = if !sheet_name.is_empty() {
                    sheet_name
                } else {
                    child_path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or(fallback_name)
                };
                self.design_blocks.save_sheet_dialog =
                    Some(crate::editors::design_block_panel::BlockSaveSheetDialog {
                        is_update: false,
                        lib_dir,
                        lib_name,
                        name,
                        description: String::new(),
                        keywords: String::new(),
                        fields,
                        source: crate::editors::design_block_panel::SaveBlockSource::SelectedSheet {
                            parent_path: cur_path,
                            parent_copy: copy,
                            sheet_uuid,
                            child_path,
                        },
                        focus: crate::editors::design_block_panel::BlockPropFocus::Name,
                        overwrite_prompt: None,
                        allow_overwrite: false,
                        expected_stamp: None,
                        damaged_meta: false,
                        replace_damaged: false,
                        external_conflict: false,
                        busy: false,
                        missing_subsheets: None,
                        accepted_missing_subsheets: std::collections::BTreeSet::new(),
                        warnings: Vec::new(),
                        error: None,
                    });
            }
            crate::editors::design_block_write::PreparedSelection::Items {
                default_name, ..
            } => {
                self.design_blocks.save_sheet_dialog =
                    Some(crate::editors::design_block_panel::BlockSaveSheetDialog {
                        is_update: false,
                        lib_dir,
                        lib_name,
                        name: default_name.unwrap_or(fallback_name),
                        description: String::new(),
                        keywords: String::new(),
                        fields: Vec::new(),
                        source: crate::editors::design_block_panel::SaveBlockSource::Selection {
                            path: cur_path,
                            copy,
                            selected_uuids,
                            skip_properties: false,
                        },
                        focus: crate::editors::design_block_panel::BlockPropFocus::Name,
                        overwrite_prompt: None,
                        allow_overwrite: false,
                        expected_stamp: None,
                        damaged_meta: false,
                        replace_damaged: false,
                        external_conflict: false,
                        busy: false,
                        missing_subsheets: None,
                        accepted_missing_subsheets: std::collections::BTreeSet::new(),
                        warnings: Vec::new(),
                        error: None,
                    });
            }
        }
        Ok(())
    }

    /// Step 3b: Update the selected design block from the current schematic selection
    /// (`SchDesignBlockControl.updateDesignBlockFromSelection`).
    /// Dialog order (matches KiCad 17.4): ONLY `"Overwrite existing schematic?"` (when the block
    /// already has a `.kicad_sch`) — no Properties dialog.
    pub(super) fn open_update_design_block_from_selection(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() == EditorMode::Pcb {
            return self.open_update_design_block_from_board_selection(cx);
        }
        if self.mode() != EditorMode::Schematic {
            return Err("Open a schematic sheet or board first.".into());
        }
        let (ids, entered, cur_path, live_text) = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            let ids = sheet.tools.ordered();
            let entered = sheet.entered_group;
            let path = sheet.doc.path().to_owned();
            let text = sheet
                .doc
                .text()
                .map_err(|e| format!("Cannot read live schematic text: {e}"))?;
            (ids, entered, path, text)
        };
        if ids.is_empty() {
            return Err("Please select some items to save as a design block.".into());
        }

        self.design_blocks.is_open = true;
        self.design_blocks.search_focused = false;
        self.design_blocks.panel_error = None;
        let (Some(entry), Some(lib_dir)) = (
            self.design_blocks.selected_entry().cloned(),
            self.design_blocks.selected_library_dir(),
        ) else {
            let msg = "Please select a design block to save the schematic to.".to_string();
            self.design_blocks.panel_error = Some(msg.clone());
            self.spawn_design_block_refresh(cx);
            return Err(msg);
        };

        let (fresh, stamp) = crate::editors::design_block_write::load_fresh_with_stamp(&entry)?;
        let selected_uuids = self.sheet()?.doc.selection_uuids(&ids, entered)?;
        let copy = self.active_sheet_copy_id();
        let target_lib_id = fresh.lib_id();

        match crate::editors::design_block_write::prepare_selection_schematic(
            &live_text,
            &selected_uuids,
            Some(&target_lib_id),
        )? {
            crate::editors::design_block_write::PreparedSelection::SingleSheet {
                sheet_uuid,
                sheet_file,
                fields,
                ..
            } => {
                let child_path =
                    crate::editors::design_block_sheet::resolve_sheet_path(&cur_path, &sheet_file);
                let _ = self.read_child_sheet_text_for_design_block(&child_path)?;
                let merged_fields =
                    crate::editors::design_block_write::merge_sheet_fields_into_block(
                        &fresh.fields,
                        &fields,
                    );
                let has_sch = fresh.schematic.is_some();
                let overwrite_prompt = if has_sch {
                    Some(format!(
                        "Design block '{}' already contains a schematic. Overwrite existing schematic?",
                        target_lib_id
                    ))
                } else {
                    None
                };
                self.design_blocks.save_sheet_dialog =
                    Some(crate::editors::design_block_panel::BlockSaveSheetDialog {
                        is_update: true,
                        lib_dir,
                        lib_name: fresh.lib_name.clone(),
                        name: fresh.name.clone(),
                        description: fresh.description.clone(),
                        keywords: fresh.keywords.clone(),
                        fields: merged_fields,
                        source: crate::editors::design_block_panel::SaveBlockSource::SelectedSheet {
                            parent_path: cur_path,
                            parent_copy: copy,
                            sheet_uuid,
                            child_path,
                        },
                        focus: crate::editors::design_block_panel::BlockPropFocus::Keywords,
                        overwrite_prompt,
                        allow_overwrite: !has_sch,
                        expected_stamp: Some(stamp),
                        damaged_meta: fresh.metadata_error.is_some(),
                        replace_damaged: false,
                        external_conflict: false,
                        busy: false,
                        missing_subsheets: None,
                        accepted_missing_subsheets: std::collections::BTreeSet::new(),
                        warnings: Vec::new(),
                        error: None,
                    });
            }
            crate::editors::design_block_write::PreparedSelection::Items { .. } => {
                let has_sch = fresh.schematic.is_some();
                let overwrite_prompt = if has_sch {
                    Some(format!(
                        "Design block '{}' already contains a schematic. Overwrite existing schematic?",
                        target_lib_id
                    ))
                } else {
                    None
                };
                self.design_blocks.save_sheet_dialog =
                    Some(crate::editors::design_block_panel::BlockSaveSheetDialog {
                        is_update: true,
                        lib_dir,
                        lib_name: fresh.lib_name.clone(),
                        name: fresh.name.clone(),
                        description: fresh.description.clone(),
                        keywords: fresh.keywords.clone(),
                        fields: fresh.fields.clone(),
                        source: crate::editors::design_block_panel::SaveBlockSource::Selection {
                            path: cur_path,
                            copy,
                            selected_uuids,
                            skip_properties: true,
                        },
                        focus: crate::editors::design_block_panel::BlockPropFocus::Keywords,
                        overwrite_prompt,
                        allow_overwrite: !has_sch,
                        expected_stamp: Some(stamp),
                        damaged_meta: fresh.metadata_error.is_some(),
                        replace_damaged: false,
                        external_conflict: false,
                        busy: false,
                        missing_subsheets: None,
                        accepted_missing_subsheets: std::collections::BTreeSet::new(),
                        warnings: Vec::new(),
                        error: None,
                    });
                // When the block has no schematic yet, KiCad 17.4 writes immediately without a dialog.
                if !has_sch {
                    self.execute_save_sheet_dialog(cx);
                }
            }
        }
        Ok(())
    }

    /// Handle confirmation on the Overwrite prompt inside `BlockSaveSheetDialog`.
    pub(super) fn confirm_save_sheet_overwrite(&mut self, cx: &mut Context<Self>) {
        let execute_now = match &mut self.design_blocks.save_sheet_dialog {
            Some(dlg) if !dlg.busy => {
                dlg.overwrite_prompt = None;
                dlg.allow_overwrite = true;
                dlg.error = None;
                let skip_props = dlg.source.skip_properties();
                if dlg.is_update && !skip_props {
                    dlg.focus = crate::editors::design_block_panel::BlockPropFocus::Keywords;
                    false
                } else {
                    true
                }
            }
            _ => return,
        };
        if execute_now {
            self.execute_save_sheet_dialog(cx);
        }
    }

    /// Validate `BlockSaveSheetDialog` on Save/Update click or Enter:
    /// for Save Sheet, if the target block already exists and overwrite hasn't been confirmed yet,
    /// capture its fresh stamp and show the overwrite confirmation prompt; otherwise write on a
    /// background thread.
    pub(super) fn submit_save_sheet_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() else {
            return;
        };
        if dlg.busy {
            return;
        }
        let trimmed = dlg.name.trim().to_string();
        if let Err(e) = crate::editors::design_block_write::validate_block_name(&trimmed) {
            dlg.error = Some(e);
            return;
        }
        if let Err(e) = crate::editors::design_block_write::validate_fields(&dlg.fields) {
            dlg.error = Some(e);
            return;
        }
        if !dlg.is_update
            && !dlg.allow_overwrite
            && let Some((actual_name, existing_dir)) =
                crate::editors::design_block_write::find_existing_block_dir(&dlg.lib_dir, &trimmed)
        {
            let entry = crate::editors::design_block_io::load_block_entry(
                &dlg.lib_name,
                &actual_name,
                existing_dir,
                false,
            );
            match crate::editors::design_block_write::load_fresh_with_stamp(&entry) {
                Ok((fresh, stamp)) => {
                    dlg.expected_stamp = Some(stamp);
                    dlg.damaged_meta = fresh.metadata_error.is_some();
                    dlg.error = None;
                    dlg.overwrite_prompt = Some(format!(
                        "Design block '{}:{}' already exists. Overwrite existing design block?",
                        dlg.lib_name, actual_name
                    ));
                }
                Err(e) => {
                    dlg.error = Some(e);
                }
            }
            return;
        }
        self.execute_save_sheet_dialog(cx);
    }

    /// Look up a selected `(sheet ...)` node in the live parent schematic by `sheet_uuid`,
    /// returning its resolved child path and non-mandatory user fields. Refuses if the sheet
    /// symbol was removed or its parent cannot be read.
    fn read_selected_sheet_node(
        &mut self,
        parent_path: &Path,
        sheet_uuid: &str,
    ) -> Result<(PathBuf, Vec<(String, String)>), String> {
        let parent_text = self
            .sheet()
            .and_then(|s| s.doc.text())
            .map_err(|e| format!("Cannot read live parent schematic: {e}"))?;
        let tree = crate::editors::sexpr::parse(&parent_text)
            .map_err(|e| format!("Cannot parse parent schematic: {e}"))?;
        let sheet_node = tree
            .all("sheet")
            .find(|s| s.get("uuid").is_some_and(|u| u.arg(0) == sheet_uuid))
            .ok_or_else(|| {
                "The selected sheet symbol no longer exists in the schematic; nothing was saved."
                    .to_string()
            })?;
        let mut sheet_file = String::new();
        let mut fields = Vec::new();
        for prop in sheet_node.all("property") {
            let k = prop.arg(0);
            let v = prop.arg(1);
            if k.eq_ignore_ascii_case("Sheetfile") {
                sheet_file = v.trim().to_string();
            } else if !k.eq_ignore_ascii_case("Sheetname") && !k.trim().is_empty() {
                fields.push((k, v));
            }
        }
        if sheet_file.is_empty() {
            return Err("Selected sheet has no Sheetfile property.".into());
        }
        let child_path =
            crate::editors::design_block_sheet::resolve_sheet_path(parent_path, &sheet_file);
        Ok((child_path, fields))
    }

    /// Reload existing block metadata/stamp after an `ExternalConflict` inside `BlockSaveSheetDialog`.
    /// Resets overwrite consent so a changed (or newly created) block is never overwritten without
    /// asking again.
    pub(super) fn reload_save_sheet_dialog(&mut self) {
        let source = self
            .design_blocks
            .save_sheet_dialog
            .as_ref()
            .map(|d| d.source.clone());
        let sheet_fields = match source {
            Some(crate::editors::design_block_panel::SaveBlockSource::ActiveSheet { .. }) => {
                match self.current_sheet_name_and_fields() {
                    Ok((_, fields)) => fields,
                    Err(e) => {
                        if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                            dlg.error = Some(e);
                        }
                        return;
                    }
                }
            }
            Some(crate::editors::design_block_panel::SaveBlockSource::SelectedSheet {
                parent_path,
                sheet_uuid,
                ..
            }) => match self.read_selected_sheet_node(&parent_path, &sheet_uuid) {
                Ok((new_child, fields)) => {
                    if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut()
                        && let crate::editors::design_block_panel::SaveBlockSource::SelectedSheet {
                            child_path,
                            ..
                        } = &mut dlg.source
                    {
                        *child_path = new_child;
                    }
                    fields
                }
                Err(e) => {
                    if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                        dlg.error = Some(e);
                    }
                    return;
                }
            },
            _ => Vec::new(),
        };
        let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() else {
            return;
        };
        if dlg.busy {
            return;
        }
        let trimmed = dlg.name.trim().to_string();
        if let Some((actual_name, existing_dir)) =
            crate::editors::design_block_write::find_existing_block_dir(&dlg.lib_dir, &trimmed)
        {
            let entry = crate::editors::design_block_io::load_block_entry(
                &dlg.lib_name,
                &actual_name,
                existing_dir,
                false,
            );
            match crate::editors::design_block_write::load_fresh_with_stamp(&entry) {
                Ok((fresh, stamp)) => {
                    dlg.expected_stamp = Some(stamp);
                    dlg.damaged_meta = fresh.metadata_error.is_some();
                    dlg.replace_damaged = false;
                    dlg.external_conflict = false;
                    dlg.error = None;
                    if dlg.is_update {
                        if dlg.source.is_board() {
                            if fresh.board.is_some() {
                                dlg.allow_overwrite = false;
                                dlg.overwrite_prompt = Some(format!(
                                    "Design block '{}:{}' already contains a layout. Overwrite existing layout?",
                                    dlg.lib_name, actual_name
                                ));
                            } else {
                                dlg.allow_overwrite = true;
                                dlg.overwrite_prompt = None;
                            }
                        } else {
                            dlg.description = fresh.description;
                            dlg.keywords = fresh.keywords;
                            dlg.fields =
                                crate::editors::design_block_write::merge_sheet_fields_into_block(
                                    &fresh.fields,
                                    &sheet_fields,
                                );
                            if fresh.schematic.is_some() {
                                dlg.allow_overwrite = false;
                                dlg.overwrite_prompt = Some(format!(
                                    "Design block '{}:{}' already contains a schematic. Overwrite existing schematic?",
                                    dlg.lib_name, actual_name
                                ));
                            } else {
                                dlg.allow_overwrite = true;
                                dlg.overwrite_prompt = None;
                            }
                        }
                    } else {
                        // Save Sheet: reset overwrite consent so submitting asks again.
                        dlg.allow_overwrite = false;
                        dlg.overwrite_prompt = None;
                    }
                }
                Err(e) => {
                    dlg.error = Some(e);
                }
            }
        } else {
            dlg.expected_stamp = None;
            dlg.damaged_meta = false;
            dlg.replace_damaged = false;
            dlg.allow_overwrite = false;
            dlg.overwrite_prompt = None;
            dlg.external_conflict = false;
            if dlg.is_update {
                dlg.error = Some(format!(
                    "Design block '{}:{}' no longer exists in library.",
                    dlg.lib_name, trimmed
                ));
            } else {
                dlg.error = None;
            }
        }
    }

    pub(super) fn execute_save_sheet_dialog(&mut self, cx: &mut Context<Self>) {
        use crate::editors::design_block_panel::SaveBlockSource;
        // Re-read the live schematic text right before writing, verifying the exact same sheet and
        // hierarchy copy are still active (matches KiCad 17.4).
        let (source, is_update, lib_dir_now, lib_name, block_name_now, accepted_missing) =
            match self.design_blocks.save_sheet_dialog.as_ref() {
                Some(dlg) if !dlg.busy => (
                    dlg.source.clone(),
                    dlg.is_update,
                    dlg.lib_dir.clone(),
                    dlg.lib_name.clone(),
                    dlg.name.trim().to_string(),
                    dlg.accepted_missing_subsheets.clone(),
                ),
                _ => return,
            };

        if source.is_board() {
            self.execute_save_board_dialog(source, is_update, lib_name, block_name_now, cx);
            return;
        }

        let (expected_path, expected_copy) = match &source {
            SaveBlockSource::ActiveSheet { path, copy } => (path.clone(), copy.clone()),
            SaveBlockSource::SelectedSheet {
                parent_path,
                parent_copy,
                ..
            } => (parent_path.clone(), parent_copy.clone()),
            SaveBlockSource::Selection { path, copy, .. } => (path.clone(), copy.clone()),
            SaveBlockSource::ActiveBoard { .. } | SaveBlockSource::BoardSelection { .. } => {
                unreachable!("handled by execute_save_board_dialog")
            }
        };

        let same_sheet = self.mode() == EditorMode::Schematic
            && self
                .sheet()
                .is_ok_and(|s| is_file(s.doc.path(), &expected_path))
            && self.active_sheet_copy_id() == expected_copy;
        if !same_sheet {
            if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                dlg.error = Some(
                    "The active sheet changed while the dialog was open; nothing was saved.".into(),
                );
            }
            return;
        }

        // Post-write group commit plan (Selection mode only; applied ONLY if library write succeeds).
        #[derive(Clone, Debug)]
        enum PostWriteGroup {
            None,
            Create { member_uuids: Vec<String> },
            Link { group_uuid: String },
            Extend { group_uuid: String, extra_uuids: Vec<String> },
        }

        let (
            fresh_schematic_text,
            post_group,
            allow_nested_sheets,
            expected_subsheet_targets,
            ancestor_files,
            subsheet_note,
        ) = match &source {
            SaveBlockSource::ActiveSheet { .. } => match self.live_sheet_text_for_design_block() {
                Ok(t) => (t, PostWriteGroup::None, false, Vec::new(), Vec::new(), None),
                Err(e) => {
                    if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                        dlg.error = Some(e);
                    }
                    return;
                }
            },
            SaveBlockSource::SelectedSheet {
                parent_path,
                sheet_uuid,
                child_path,
                ..
            } => {
                let (cur_child, _) = match self.read_selected_sheet_node(parent_path, sheet_uuid) {
                    Ok(v) => v,
                    Err(e) => {
                        if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                            dlg.error = Some(e);
                        }
                        return;
                    }
                };
                if !is_file(&cur_child, child_path) {
                    if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                        dlg.error = Some(
                            "The selected sheet symbol now points to a different file; nothing was saved."
                                .into(),
                        );
                    }
                    return;
                }
                match self.read_child_sheet_text_for_design_block(&cur_child) {
                    Ok(t) => (t, PostWriteGroup::None, false, Vec::new(), Vec::new(), None),
                    Err(e) => {
                        if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                            dlg.error = Some(e);
                        }
                        return;
                    }
                }
            }
            SaveBlockSource::Selection { selected_uuids, .. } => {
                let live_text = match self.sheet().and_then(|s| s.doc.text()) {
                    Ok(t) => t,
                    Err(e) => {
                        if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                            dlg.error = Some(format!("Cannot read live schematic text: {e}"));
                        }
                        return;
                    }
                };
                let target_lid = if is_update {
                    Some(format!("{lib_name}:{block_name_now}"))
                } else {
                    None
                };
                match crate::editors::design_block_write::prepare_selection_schematic(
                    &live_text,
                    selected_uuids,
                    target_lid.as_deref(),
                ) {
                    Ok(crate::editors::design_block_write::PreparedSelection::Items {
                        schematic_text,
                        outer_group_uuid,
                        outer_group_has_link,
                        member_uuids,
                        ..
                    }) => {
                        let ancestors = self.current_sheet_ancestors();
                        let open_texts = self.open_schematic_texts();
                        let target_block_dir =
                            crate::editors::design_block_write::find_existing_block_dir(
                                &lib_dir_now,
                                &block_name_now,
                            )
                            .map(|(_, d)| d)
                            .unwrap_or_else(|| {
                                lib_dir_now.join(format!("{block_name_now}.kicad_block"))
                            });
                        let plan = match crate::editors::design_block_write::rewrite_block_subsheet_paths(
                            &schematic_text,
                            &expected_path,
                            &ancestors,
                            &open_texts,
                            &target_block_dir,
                        ) {
                            Ok(p) => p,
                            Err(e) => {
                                if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                                    dlg.error = Some(e);
                                }
                                return;
                            }
                        };
                        if plan.missing_files.iter().any(|m| !accepted_missing.contains(m)) {
                            if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                                dlg.missing_subsheets = Some(plan.missing_files);
                                dlg.error = None;
                            }
                            return;
                        }
                        let note = crate::editors::design_block_write::subsheet_save_status_note(
                            plan.direct_sheet_count,
                            &plan.external_children,
                        );
                        let pg = match (is_update, outer_group_uuid) {
                            (false, None) => PostWriteGroup::Create { member_uuids },
                            (false, Some(g)) if !outer_group_has_link => {
                                PostWriteGroup::Link { group_uuid: g }
                            }
                            (false, Some(_)) => PostWriteGroup::None,
                            (true, None) => PostWriteGroup::Create { member_uuids },
                            (true, Some(g)) if !member_uuids.is_empty() || !outer_group_has_link => {
                                PostWriteGroup::Extend {
                                    group_uuid: g,
                                    extra_uuids: member_uuids,
                                }
                            }
                            (true, Some(_)) => PostWriteGroup::None,
                        };
                        (
                            plan.schematic_text,
                            pg,
                            true,
                            plan.expected_targets,
                            ancestors,
                            note,
                        )
                    }
                    Ok(crate::editors::design_block_write::PreparedSelection::SingleSheet { .. }) => {
                        if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                            dlg.error = Some(
                                "Selection changed to a sheet while the dialog was open; nothing was saved."
                                    .into(),
                            );
                        }
                        return;
                    }
                    Err(e) => {
                        if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                            dlg.error = Some(e);
                        }
                        return;
                    }
                }
            }
            SaveBlockSource::ActiveBoard { .. } | SaveBlockSource::BoardSelection { .. } => {
                unreachable!("handled by execute_save_board_dialog")
            }
        };

        let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() else {
            return;
        };
        dlg.busy = true;
        dlg.error = None;
        let req = crate::editors::design_block_write::SaveSchBlockRequest {
            lib_dir: dlg.lib_dir.clone(),
            lib_name: dlg.lib_name.clone(),
            name: dlg.name.clone(),
            description: dlg.description.clone(),
            keywords: dlg.keywords.clone(),
            fields: dlg.fields.clone(),
            schematic_text: fresh_schematic_text,
            is_update: dlg.is_update,
            allow_overwrite: dlg.allow_overwrite,
            replace_damaged: dlg.replace_damaged,
            expected_stamp: dlg.expected_stamp.clone(),
            allow_nested_sheets,
            expected_subsheet_targets,
            ancestor_files,
        };
        self.design_blocks.drop_preview();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::editors::design_block_write::save_schematic_design_block(&req)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(outcome) => {
                        this.design_blocks.save_sheet_dialog = None;
                        this.design_blocks.expanded_libs.insert(lib_name.clone());
                        this.design_blocks.selected_lib = Some(lib_name.clone());
                        this.design_blocks.selected =
                            Some((lib_name.clone(), outcome.final_name.clone()));
                        this.spawn_design_block_refresh(cx);
                        this.refocus = true;

                        // Step 3b: ONLY after library write succeeds, apply the single-undo-step
                        // group creation/linking/extension on the active sheet.
                        let final_lib_id = format!("{}:{}", lib_name, outcome.final_name);
                        let mut group_note = String::new();
                        let still_same = this.mode() == EditorMode::Schematic
                            && this
                                .sheet()
                                .is_ok_and(|s| is_file(s.doc.path(), &expected_path))
                            && this.active_sheet_copy_id() == expected_copy;
                        if still_same {
                            let op = match post_group {
                                PostWriteGroup::None => None,
                                PostWriteGroup::Create { member_uuids } => {
                                    Some((
                                        crate::engine::GroupOp::DesignBlockCreate {
                                            name: outcome.final_name.clone(),
                                            lib_id: final_lib_id.clone(),
                                            member_uuids,
                                        },
                                        "grouped & linked; undo reverts the group only, not the library",
                                    ))
                                }
                                PostWriteGroup::Link { group_uuid } => {
                                    Some((
                                        crate::engine::GroupOp::DesignBlockLink {
                                            group_uuid,
                                            lib_id: final_lib_id.clone(),
                                        },
                                        "linked group; undo reverts the link only, not the library",
                                    ))
                                }
                                PostWriteGroup::Extend {
                                    group_uuid,
                                    extra_uuids,
                                } => {
                                    Some((
                                        crate::engine::GroupOp::DesignBlockExtend {
                                            group_uuid,
                                            lib_id: final_lib_id.clone(),
                                            extra_uuids,
                                        },
                                        "updated linked group; undo reverts the group edit only, not the library",
                                    ))
                                }
                            };
                            if let Some((group_op, note)) = op {
                                match this.sheet().and_then(|s| s.doc.group_op(group_op)) {
                                    Ok(ids) => {
                                        if let Ok(sheet) = this.sheet() {
                                            let _ = sheet.refresh();
                                            if let Some(&gid) = ids.last() {
                                                sheet.tools.selection = [gid].into_iter().collect();
                                            }
                                        }
                                        this.sync();
                                        group_note = format!(" ({note})");
                                    }
                                    Err(e) => {
                                        group_note = format!(
                                            " (library was updated, but grouping failed: {e})"
                                        );
                                    }
                                }
                            }
                        }

                        let verb = if is_update { "Updated" } else { "Saved" };
                        let mut msg = format!(
                            "{verb} design block '{final_lib_id}' in library{group_note}."
                        );
                        if let Some(note) = &subsheet_note {
                            msg.push(' ');
                            msg.push_str(note);
                        }
                        if let Some(bak) = &outcome.backup_path {
                            msg.push_str(&format!(
                                " Previous unreadable metadata backed up to '{}'.",
                                bak.file_name().unwrap_or_default().to_string_lossy()
                            ));
                        }
                        this.message = Some(msg);
                    }
                    Err(err) => {
                        use crate::editors::design_block_write::WriteError;
                        if let Some(active) = &mut this.design_blocks.save_sheet_dialog {
                            active.busy = false;
                            match err {
                                WriteError::ExternalConflict(msg) => {
                                    active.external_conflict = true;
                                    active.error = Some(msg);
                                }
                                WriteError::NeedsDamagedConfirm(msg) => {
                                    active.damaged_meta = true;
                                    active.error = Some(msg);
                                }
                                WriteError::TargetExists(msg) => {
                                    let trimmed = active.name.trim().to_string();
                                    if let Some((actual_name, existing_dir)) =
                                        crate::editors::design_block_write::find_existing_block_dir(
                                            &active.lib_dir,
                                            &trimmed,
                                        )
                                    {
                                        let entry =
                                            crate::editors::design_block_io::load_block_entry(
                                                &active.lib_name,
                                                &actual_name,
                                                existing_dir,
                                                false,
                                            );
                                        if let Ok((fresh, stamp)) =
                                            crate::editors::design_block_write::load_fresh_with_stamp(
                                                &entry,
                                            )
                                        {
                                            active.expected_stamp = Some(stamp);
                                            active.damaged_meta = fresh.metadata_error.is_some();
                                        }
                                    }
                                    active.overwrite_prompt = Some(msg);
                                }
                                other => {
                                    active.error = Some(other.message());
                                }
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Step 4b: Execute a board design-block save/update on a background thread.
    /// Re-reads the live in-memory board text AFTER dialog OK; writes the library FIRST;
    /// only if the library write succeeds applies 1 board undo step for Selection actions
    /// and selects the resulting group's visible `group_leaves`.
    fn execute_save_board_dialog(
        &mut self,
        source: crate::editors::design_block_panel::SaveBlockSource,
        is_update: bool,
        lib_name: String,
        block_name_now: String,
        cx: &mut Context<Self>,
    ) {
        use crate::editors::design_block_panel::SaveBlockSource;

        let expected_path = match &source {
            SaveBlockSource::ActiveBoard { path, .. }
            | SaveBlockSource::BoardSelection { path, .. } => path.clone(),
            _ => return,
        };
        let same_board = self.mode() == EditorMode::Pcb
            && self
                .sheet()
                .is_ok_and(|s| is_file(s.doc.path(), &expected_path));
        if !same_board {
            if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                dlg.error = Some(
                    "The active board changed while the dialog was open; nothing was saved.".into(),
                );
            }
            return;
        }

        #[derive(Clone, Debug)]
        enum PostWriteBoardGroup {
            None,
            Create { member_uuids: Vec<String> },
            Link { group_uuid: String },
            Extend { group_uuid: String, extra_uuids: Vec<String> },
            Reselect { group_uuid: String },
        }

        let live_text = match self.sheet().and_then(|s| s.doc.text()) {
            Ok(t) => t,
            Err(e) => {
                if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                    dlg.error = Some(format!("Cannot read live board text: {e}"));
                }
                return;
            }
        };

        let (fresh_board_text, post_group) = match &source {
            SaveBlockSource::ActiveBoard { .. } => (live_text, PostWriteBoardGroup::None),
            SaveBlockSource::BoardSelection {
                selected_uuids,
                entered_group_uuid,
                dropped_child_descriptions,
                ..
            } => {
                let target_lid = if is_update {
                    Some(format!("{lib_name}:{block_name_now}"))
                } else {
                    None
                };
                match crate::editors::design_block_write::prepare_selection_board(
                    &live_text,
                    selected_uuids,
                    entered_group_uuid.as_deref(),
                    target_lid.as_deref(),
                    is_update,
                    dropped_child_descriptions,
                ) {
                    Ok(prep) => {
                        let pg = match (is_update, prep.outer_group_uuid, prep.outer_is_generator) {
                            (false, None, _) => PostWriteBoardGroup::Create {
                                member_uuids: prep.member_uuids,
                            },
                            (false, Some(g), false) if !prep.outer_group_has_link => {
                                PostWriteBoardGroup::Link { group_uuid: g }
                            }
                            (false, Some(g), _) => PostWriteBoardGroup::Reselect { group_uuid: g },
                            (true, None, _) => PostWriteBoardGroup::Create {
                                member_uuids: prep.member_uuids,
                            },
                            (true, Some(g), false)
                                if !prep.member_uuids.is_empty() || !prep.outer_group_has_link =>
                            {
                                PostWriteBoardGroup::Extend {
                                    group_uuid: g,
                                    extra_uuids: prep.member_uuids,
                                }
                            }
                            (true, Some(g), _) => PostWriteBoardGroup::Reselect { group_uuid: g },
                        };
                        (prep.board_text, pg)
                    }
                    Err(e) => {
                        if let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() {
                            dlg.error = Some(e);
                        }
                        return;
                    }
                }
            }
            _ => return,
        };

        let Some(dlg) = self.design_blocks.save_sheet_dialog.as_mut() else {
            return;
        };
        dlg.busy = true;
        dlg.error = None;
        let req = crate::editors::design_block_write::SaveBoardBlockRequest {
            lib_dir: dlg.lib_dir.clone(),
            lib_name: dlg.lib_name.clone(),
            name: dlg.name.clone(),
            description: dlg.description.clone(),
            keywords: dlg.keywords.clone(),
            fields: dlg.fields.clone(),
            board_text: fresh_board_text,
            is_update: dlg.is_update,
            allow_overwrite: dlg.allow_overwrite,
            replace_damaged: dlg.replace_damaged,
            expected_stamp: dlg.expected_stamp.clone(),
        };
        self.design_blocks.drop_preview();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::editors::design_block_write::save_board_design_block(&req)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(outcome) => {
                        this.design_blocks.save_sheet_dialog = None;
                        this.design_blocks.expanded_libs.insert(lib_name.clone());
                        this.design_blocks.selected_lib = Some(lib_name.clone());
                        this.design_blocks.selected =
                            Some((lib_name.clone(), outcome.final_name.clone()));
                        this.spawn_design_block_refresh(cx);
                        this.refocus = true;

                        // Step 4b: ONLY after library write succeeds, apply the single-undo-step
                        // group creation/linking/extension on the active board and select its leaves.
                        let final_lib_id = format!("{}:{}", lib_name, outcome.final_name);
                        let mut group_note = String::new();
                        let needs_board_group = !matches!(post_group, PostWriteBoardGroup::None);
                        let still_same = this.mode() == EditorMode::Pcb
                            && this
                                .sheet()
                                .is_ok_and(|s| is_file(s.doc.path(), &expected_path));
                        if !still_same && needs_board_group {
                            group_note = " — library was saved, but the board's group was not created or linked because the active board changed while saving. The library stays as saved".into();
                        } else if still_same {
                            let op = match post_group {
                                PostWriteBoardGroup::None => None,
                                PostWriteBoardGroup::Reselect { group_uuid } => {
                                    match this.sheet().and_then(|sheet| {
                                        let gid = sheet.doc.find(&group_uuid)?;
                                        sheet.tools.selection =
                                            Self::expand_group_selection(&mut sheet.doc, &[gid])
                                                .into_iter()
                                                .collect();
                                        let _ = sheet.refresh();
                                        Ok(())
                                    }) {
                                        Ok(()) => {
                                            this.sync();
                                        }
                                        Err(e) => {
                                            group_note = format!(
                                                " — library was saved, but the board group '{group_uuid}' could not be found to select: {e}. The library stays as saved"
                                            );
                                        }
                                    }
                                    None
                                }
                                PostWriteBoardGroup::Create { member_uuids } => Some((
                                    crate::engine::GroupOp::DesignBlockCreate {
                                        name: outcome.final_name.clone(),
                                        lib_id: final_lib_id.clone(),
                                        member_uuids,
                                    },
                                    "grouped & linked; undo reverts the group only, not the library",
                                )),
                                PostWriteBoardGroup::Link { group_uuid } => Some((
                                    crate::engine::GroupOp::DesignBlockLink {
                                        group_uuid,
                                        lib_id: final_lib_id.clone(),
                                    },
                                    "linked group; undo reverts the link only, not the library",
                                )),
                                PostWriteBoardGroup::Extend {
                                    group_uuid,
                                    extra_uuids,
                                } => Some((
                                    crate::engine::GroupOp::DesignBlockExtend {
                                        group_uuid,
                                        lib_id: final_lib_id.clone(),
                                        extra_uuids,
                                    },
                                    "updated linked group; undo reverts the group edit only, not the library",
                                )),
                            };
                            if let Some((group_op, note)) = op {
                                match this.sheet().and_then(|s| s.doc.group_op(group_op)) {
                                    Ok(ids) => {
                                        if let Ok(sheet) = this.sheet() {
                                            sheet.tools.selection =
                                                Self::expand_group_selection(&mut sheet.doc, &ids)
                                                    .into_iter()
                                                    .collect();
                                            let _ = sheet.refresh();
                                        }
                                        this.sync();
                                        group_note = format!(" ({note})");
                                    }
                                    Err(e) => {
                                        group_note = format!(
                                            " — library was saved, but board group update failed: {e}. The library stays as saved"
                                        );
                                    }
                                }
                            }
                        }

                        let verb = if is_update { "Updated" } else { "Saved" };
                        let mut msg = format!(
                            "{verb} design block '{final_lib_id}' in library{group_note}."
                        );
                        if let Some(bak) = &outcome.backup_path {
                            msg.push_str(&format!(
                                " Previous unreadable metadata backed up to '{}'.",
                                bak.file_name().unwrap_or_default().to_string_lossy()
                            ));
                        }
                        this.message = Some(msg);
                    }
                    Err(err) => {
                        use crate::editors::design_block_write::WriteError;
                        if let Some(active) = &mut this.design_blocks.save_sheet_dialog {
                            active.busy = false;
                            match err {
                                WriteError::ExternalConflict(msg) => {
                                    active.external_conflict = true;
                                    active.error = Some(msg);
                                }
                                WriteError::NeedsDamagedConfirm(msg) => {
                                    active.damaged_meta = true;
                                    active.error = Some(msg);
                                }
                                WriteError::TargetExists(msg) => {
                                    let trimmed = active.name.trim().to_string();
                                    if let Some((actual_name, existing_dir)) =
                                        crate::editors::design_block_write::find_existing_block_dir(
                                            &active.lib_dir,
                                            &trimmed,
                                        )
                                    {
                                        let entry =
                                            crate::editors::design_block_io::load_block_entry(
                                                &active.lib_name,
                                                &actual_name,
                                                existing_dir,
                                                false,
                                            );
                                        if let Ok((fresh, stamp)) =
                                            crate::editors::design_block_write::load_fresh_with_stamp(
                                                &entry,
                                            )
                                        {
                                            active.expected_stamp = Some(stamp);
                                            active.damaged_meta = fresh.metadata_error.is_some();
                                        }
                                    }
                                    active.overwrite_prompt = Some(msg);
                                }
                                other => {
                                    active.error = Some(other.message());
                                }
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn apply_layout_cancelled_message(after_update_pcb: bool) -> &'static str {
    if after_update_pcb {
        "The board was updated. Applying the block layouts was cancelled."
    } else {
        "Apply design block layout cancelled."
    }
}

fn apply_layout_board_changed_message(after_update_pcb: bool) -> &'static str {
    if after_update_pcb {
        "The board was updated, but the block layouts were not applied because the board changed."
    } else {
        "Board changed or closed while applying design block layout; nothing was committed."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn what_stays_behind_is_told_before_the_click() {
        assert_eq!(hint("psu", 0, &[]), "Click where psu goes");
        let told = hint("psu", 2, &["bus alias D".into()]);
        assert!(told.contains("Child sheets stay linked") && told.ends_with("Import skips bus alias D"));
        let partial_only = hint_with_missing("VarBlk", 0, 1, &[]);
        assert!(
            !partial_only.contains("stays linked") && !partial_only.contains("stay linked"),
            "missing sheet must never be described as staying linked: {partial_only}"
        );
        assert!(partial_only.contains("1 missing child sheet"));
        let mixed = hint_with_missing("VarBlk", 1, 1, &[]);
        assert!(mixed.contains("1 child sheet stays linked, 1 missing"));
    }

    #[test]
    fn apply_layout_post_update_messages_preserve_board_update_truth() {
        assert_eq!(
            apply_layout_cancelled_message(false),
            "Apply design block layout cancelled."
        );
        assert_eq!(
            apply_layout_cancelled_message(true),
            "The board was updated. Applying the block layouts was cancelled."
        );
        assert_eq!(
            apply_layout_board_changed_message(false),
            "Board changed or closed while applying design block layout; nothing was committed."
        );
        assert_eq!(
            apply_layout_board_changed_message(true),
            "The board was updated, but the block layouts were not applied because the board changed."
        );
    }

    fn make_missing_subsheet_block_fixture(
    ) -> (tempfile::TempDir, PathBuf, String, [f64; 2], Vec<String>) {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path();
        std::fs::write(
            proj.join("demo.kicad_pro"),
            r#"{"meta":{"filename":"demo.kicad_pro","version":1},"text_variables":{}}"#,
        )
        .unwrap();
        let dest_sch = proj.join("demo.kicad_sch");
        let initial_sch = r#"(kicad_sch
	(version 20260306)
	(generator "eeschema")
	(generator_version "10.99")
	(uuid "5b000000-0000-4000-8000-000000000000")
	(paper "A4")
	(lib_symbols)
	(sheet_instances (path "/" (page "1")))
	(embedded_fonts no)
)
"#;
        std::fs::write(&dest_sch, initial_sch).unwrap();

        let blk_dir = proj.join("TestLib.kicad_blocks/VarBlk.kicad_block");
        std::fs::create_dir_all(&blk_dir).unwrap();
        let blk_sch = blk_dir.join("VarBlk.kicad_sch");
        let blk_text = r#"(kicad_sch
	(version 20260306)
	(generator "eeschema")
	(generator_version "10.99")
	(uuid "5d000000-0000-4000-8000-000000000000")
	(paper "A4")
	(lib_symbols)
	(wire (pts (xy 101.6 96.52) (xy 101.6 91.44)) (stroke (width 0) (type default)) (uuid "5d000000-0000-4000-8000-000000000002"))
	(sheet (at 114.3 91.44) (size 15.24 12.7) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)
		(stroke (width 0.1524) (type solid)) (fill (color 0 0 0 0.0000))
		(uuid "5d000000-0000-4000-8000-000000000020")
		(property "Sheetname" "Child" (at 114.3 90.7284 0) (effects (font (size 1.27 1.27))))
		(property "Sheetfile" "${BLOCKS}/sub.kicad_sch" (at 114.3 104.7246 0) (effects (font (size 1.27 1.27))))
	)
	(sheet_instances (path "/" (page "1")))
	(embedded_fonts no)
)
"#;
        std::fs::write(&blk_sch, blk_text).unwrap();

        let opts = crate::engine::DesignBlockPlaceOptions {
            lib_id: "TestLib:VarBlk".into(),
            block_name: "VarBlk".into(),
            place_as_group: true,
            keep_annotations: false,
            auto_annotate: true,
            existing_groups: std::collections::HashSet::new(),
        };
        let got = crate::engine::imported_design_block(blk_text, &blk_sch, &dest_sch, 20260306, &opts)
            .expect("imported_design_block");
        (tmp, dest_sch, got.clip, got.anchor, got.left)
    }

    #[test]
    fn content_block_missing_subsheet_detects_before_paste() {
        let (_tmp, dest_sch, clip, _anchor, left) = make_missing_subsheet_block_fixture();
        let clip_tree = crate::editors::sexpr::parse(&clip).unwrap();
        let ancestors = vec![dest_sch.clone()];
        let open_texts = HashMap::new();
        let missing = crate::editors::design_block_sheet::find_missing_subsheets(
            &dest_sch,
            &ancestors,
            &open_texts,
            Some(&clip_tree),
        );
        assert_eq!(missing, vec!["${BLOCKS}/sub.kicad_sch".to_string()]);
        let (linked, miss_direct) =
            crate::editors::design_block_sheet::count_direct_linked_and_missing_sheets(
                &dest_sch,
                &ancestors,
                &open_texts,
                &clip_tree,
            );
        assert_eq!((linked, miss_direct), (0, 1));
        let partial_hint = hint_with_missing("VarBlk", linked, miss_direct, &left);
        assert!(
            !partial_hint.contains("stays linked"),
            "hint must not say stays linked for missing sheet: {partial_hint}"
        );
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn content_block_missing_subsheet_partial_paste_and_undo_restores() {
        let (_tmp, dest_sch, clip, anchor, _left) = make_missing_subsheet_block_fixture();
        let mut doc = crate::engine::Document::open(&dest_sch)
            .expect("open schematic with real Blood library");
        let before = doc.text().unwrap();
        let edit = Edit::Paste {
            text: clip,
            from: anchor,
            to: [140.0, 100.0],
            numbers: None,
        };
        doc.apply(&edit).expect("partial paste");
        let after = doc.text().unwrap();
        assert!(
            after.contains("${BLOCKS}/sub.kicad_sch"),
            "partial placement preserves variable Sheetfile"
        );
        assert!(after.contains("TestLib:VarBlk"));
        doc.undo().expect("undo partial paste");
        assert_eq!(
            doc.text().unwrap(),
            before,
            "1-step undo restores exact schematic"
        );
    }
}
