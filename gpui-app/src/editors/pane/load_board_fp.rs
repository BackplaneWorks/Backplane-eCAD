//! Load selected footprint from board into the Footprint Editor (`pcbnew.ModuleEditor.loadFootprintFromBoard`,
//! `pcbnew.EditorControl.EditFpInFpEditor`) and selected sheet symbol into the Symbol Editor
//! (`eeschema.EditorControl.editWithSymbolEditor`), syncing Save back to the open board or sheet
//! in one undo step.
use super::*;
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};
use crate::engine::apply_design_block::ApplyBoardDiff;

/// Tracks a temporary `.kicad_mod` opened from a board footprint so Save writes back to the
/// same footprint on the board (preserving placement, rotation, side, UUID, and pad nets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BoardFootprintLink {
    pub board_path: PathBuf,
    pub fp_uuid: String,
}

/// Tracks a temporary `.kicad_sym` opened from a schematic sheet's embedded `lib_symbols` so Save
/// writes the edited symbol back into the sheet for all uses of that symbol in one undo step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SheetSymbolLink {
    pub sheet_path: PathBuf,
    pub lib_symbol_key: String,
    pub sym_name: String,
}

fn board_version_of(board: &Sexpr) -> Option<u32> {
    board.get("version").and_then(|v| v.arg(0).parse::<u32>().ok())
}

fn copper_layer_count(board: &Sexpr) -> usize {
    board
        .get("layers")
        .map(|l| {
            l.items()
                .iter()
                .skip(1)
                .filter(|c| c.arg(1) == "signal" || c.arg(1) == "power" || c.arg(1) == "mixed")
                .count()
        })
        .unwrap_or(2)
        .max(2)
}

/// Convert a board footprint into a standalone front-side 0° `.kicad_mod` using
/// `export_footprints::footprint_to_library_mod` and write it into a temporary directory
/// (never polluting the project folder).
pub(crate) fn write_temp_board_footprint(
    temp_dir: &Path,
    fp: &Sexpr,
    board_version: Option<u32>,
) -> Result<(String, PathBuf), String> {
    let (item_name, mod_text) = super::export_footprints::footprint_to_library_mod(fp, board_version)
        .ok_or("Selected footprint has no valid name.")?;
    let safe_name: String = item_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') { c } else { '_' })
        .collect();
    models_3d_embed::write_new_unique(temp_dir, &format!("{safe_name}.kicad_mod"), mod_text.as_bytes())
}

/// Apply a saved `.kicad_mod` back onto the linked footprint inside `doc` in one atomic undo step.
pub(crate) fn sync_mod_into_board_doc(
    doc: &mut Document,
    fp_uuid: &str,
    mod_text: &str,
) -> Result<(), String> {
    let lib_mod = sexpr::parse(mod_text).map_err(|e| e.to_string())?;
    let board = sexpr::parse(&doc.text()?).map_err(|e| e.to_string())?;
    let version = board_version_of(&board).map(i64::from);
    let copper = copper_layer_count(&board);
    let old_fp = board
        .all("footprint")
        .find(|fp| {
            fp.get("uuid")
                .or_else(|| fp.get("tstamp"))
                .is_some_and(|u| u.arg(0) == fp_uuid)
        })
        .ok_or("Original footprint is no longer on the board.")?;
    let updated = crate::engine::apply_mod_to_board_footprint(old_fp, &lib_mod, version, copper)?;
    doc.commit_apply_design_block(&ApplyBoardDiff {
        put_sections: Vec::new(),
        delete_ids: Vec::new(),
        put_items: vec![(fp_uuid.to_owned(), updated)],
    })
}

fn placed_symbol_def_key(sym: &Sexpr) -> Option<String> {
    let lib_name = sym.get("lib_name").map(|n| n.arg(0)).unwrap_or_default();
    if !lib_name.is_empty() {
        return Some(lib_name);
    }
    let lib_id = sym.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
    (!lib_id.is_empty()).then_some(lib_id)
}

fn bare_sym_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, item)| item)
}

fn rename_symbol_for_sheet(def: &Sexpr, lib_symbol_key: &str) -> Sexpr {
    let mut out = def.clone();
    let old = def.arg(0);
    let old_bare = bare_sym_name(&old);
    let new_bare = bare_sym_name(lib_symbol_key);
    if out.items().len() >= 2 {
        out.items_mut()[1] = quote(lib_symbol_key);
    }
    for sub in out.items_mut().iter_mut().filter(|n| n.key() == "symbol") {
        let sub_name = sub.arg(0);
        let sub_bare = bare_sym_name(&sub_name);
        if let Some(rest) = sub_bare.strip_prefix(old_bare) {
            if rest.starts_with('_') && sub.items().len() >= 2 {
                sub.items_mut()[1] = quote(&format!("{new_bare}{rest}"));
            }
        }
    }
    out
}

/// Extract the flattened embedded symbol `(lib_symbols (symbol "<def_key>" ...))` from a schematic
/// and write a standalone temporary `.kicad_sym` file into `temp_dir` (never polluting the project).
pub(crate) fn write_temp_sheet_symbol(
    temp_dir: &Path,
    sch: &Sexpr,
    def_key: &str,
    fallback_ns: Option<&str>,
) -> Result<(String, String, PathBuf), String> {
    let bare = bare_sym_name(def_key).to_owned();
    let flat = super::export_symbols::flatten_embedded_symbol(sch, def_key, fallback_ns, &bare)
        .ok_or("Symbols with broken library symbol links cannot be edited.")?;
    let sch_ver = sch
        .get("version")
        .and_then(|v| v.arg(0).parse::<u32>().ok())
        .unwrap_or(super::export_symbols::CURRENT_SYM_LIB_VERSION);
    let lib_ver = super::export_symbols::sheet_to_lib_version(sch_ver);
    let lib = list(
        "kicad_symbol_lib",
        [
            list("version", [atom(&lib_ver.to_string())]),
            list("generator", [quote("kicad_symbol_editor")]),
            list("generator_version", [quote("10.0")]),
            flat,
        ],
    );
    let safe_name: String = bare
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') { c } else { '_' })
        .collect();
    let (fname, path) =
        models_3d_embed::write_new_unique(temp_dir, &format!("{safe_name}.kicad_sym"), lib.to_file().as_bytes())?;
    Ok((bare, fname, path))
}

fn sub_symbol_unit_style(sub_name: &str) -> Option<(u32, u32)> {
    let mut parts = sub_name.rsplitn(3, '_');
    let style = parts.next()?.parse::<u32>().ok()?;
    let unit = parts.next()?.parse::<u32>().ok()?;
    Some((unit, style))
}

/// Collect `(pin_number, alternate_names)` for a placed symbol's `(unit, body_style)`.
fn pins_for_unit_style(def: &Sexpr, unit: u32, style: u32) -> Vec<(String, HashSet<String>)> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for sub in def.all("symbol") {
        let Some((su, ss)) = sub_symbol_unit_style(&sub.arg(0)) else {
            continue;
        };
        if (su != 0 && su != unit) || (ss != 0 && ss != style) {
            continue;
        }
        for pin in sub.all("pin") {
            let num = pin.get("number").map(|n| n.arg(0)).unwrap_or_default();
            if num.is_empty() || !seen.insert(num.clone()) {
                continue;
            }
            let alts: HashSet<String> = pin
                .all("alternate")
                .map(|a| a.arg(0))
                .filter(|a| !a.is_empty())
                .collect();
            out.push((num, alts));
        }
    }
    out
}

fn sync_placed_symbol_pins(sym: &Sexpr, def: &Sexpr) -> Sexpr {
    let unit = sym
        .get("unit")
        .and_then(|u| u.arg(0).parse::<u32>().ok())
        .unwrap_or(1)
        .max(1);
    let style = sym
        .get("body_style")
        .or_else(|| sym.get("convert"))
        .and_then(|s| s.arg(0).parse::<u32>().ok())
        .unwrap_or(1)
        .max(1);
    let wanted = pins_for_unit_style(def, unit, style);
    let mut existing: HashMap<String, Sexpr> = HashMap::new();
    for p in sym.all("pin") {
        let num = p.arg(0);
        if !num.is_empty() {
            existing.entry(num).or_insert_with(|| p.clone());
        }
    }
    let mut new_pins = Vec::with_capacity(wanted.len());
    for (num, alts) in wanted {
        if let Some(mut pin) = existing.remove(&num) {
            // Clear any orphaned alternate pin name that no longer exists in the symbol definition.
            pin.items_mut().retain(|c| {
                !(c.key() == "alternate" && !alts.contains(&c.arg(0)))
            });
            new_pins.push(pin);
        } else {
            new_pins.push(list(
                "pin",
                [quote(&num), list("uuid", [crate::editors::library::uuid()])],
            ));
        }
    }
    let mut out = sym.clone();
    out.items_mut().retain(|c| c.key() != "pin");
    let insert_at = out
        .items()
        .iter()
        .position(|c| c.key() == "instances")
        .unwrap_or(out.items().len());
    for (i, pin) in new_pins.into_iter().enumerate() {
        out.items_mut().insert(insert_at + i, pin);
    }
    out
}

/// Apply a saved `.kicad_sym` back into the schematic's `(lib_symbols ...)` and sync pins on all
/// placed instances of `lib_symbol_key` on that sheet in one atomic undo step.
pub(crate) fn sync_sym_into_sheet_doc(
    doc: &mut Document,
    lib_symbol_key: &str,
    sym_name: &str,
    sym_text: &str,
) -> Result<usize, String> {
    let lib = sexpr::parse(sym_text).map_err(|e| e.to_string())?;
    let edited = lib
        .all("symbol")
        .find(|s| s.arg(0) == sym_name)
        .or_else(|| lib.all("symbol").next())
        .ok_or("Saved symbol file contains no symbol.")?;
    let renamed = rename_symbol_for_sheet(edited, lib_symbol_key);

    let sch = sexpr::parse(&doc.text()?).map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    let mut uses = 0usize;
    for placed in sch.all("symbol").filter(|s| s.get("lib_id").is_some()) {
        if placed_symbol_def_key(placed).as_deref() != Some(lib_symbol_key) {
            continue;
        }
        uses += 1;
        let synced = sync_placed_symbol_pins(placed, &renamed);
        if synced != *placed {
            items.push(synced);
        }
    }
    items.push(renamed);
    doc.rewrite("Save Symbol to Schematic", &items)?;
    Ok(uses)
}

impl KicadBloodPane {
    /// Edit the selected (or hovered) schematic symbol or PCB footprint in its editor (`Ctrl+E`),
    /// matching KiCad's `eeschema.EditorControl.editWithSymbolEditor` and
    /// `pcbnew.EditorControl.EditFpInFpEditor` (falling back to Edit Table when a table is selected).
    pub(super) fn edit_in_editor(&mut self, cx: &mut Context<Self>) {
        match self.mode() {
            EditorMode::Schematic => {
                if let Err(e) = self.load_symbol_from_schematic(cx) {
                    if self.open_edit_table().is_err() {
                        self.message = Some(e);
                    }
                }
            }
            EditorMode::Pcb => {
                if let Err(e) = self.load_footprint_from_board(cx) {
                    if self.open_edit_table().is_err() {
                        self.message = Some(e);
                    }
                }
            }
            _ => {
                self.message = Some(
                    "Edit in Symbol/Footprint Editor is only available in the schematic or PCB editor."
                        .into(),
                );
            }
        }
    }

    pub(super) fn load_symbol_from_schematic(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Edit Symbol in Symbol Editor requires an open schematic.".into());
        }
        let filter = self.ui.selection_filter.clone();
        let (sym_uuid, sheet_text, sheet_path) = {
            let sheet = self.sheet()?;
            let mut target_id = None;
            let selected = sheet.tools.ordered();
            if !selected.is_empty() {
                for id in selected {
                    let owner = if crate::engine::is_piece(id) {
                        sheet.doc.owner(id).unwrap_or(id)
                    } else {
                        id
                    };
                    if sheet.doc.filed(owner).is_ok_and(|f| f.key == "symbol") {
                        target_id = Some(owner);
                        break;
                    }
                }
            } else {
                let (tools, mut pick) = sheet.picking(&filter);
                if let Some(hit_id) = pick.hit(tools.at()) {
                    let owner = if crate::engine::is_piece(hit_id) {
                        sheet.doc.owner(hit_id).unwrap_or(hit_id)
                    } else {
                        hit_id
                    };
                    if sheet.doc.filed(owner).is_ok_and(|f| f.key == "symbol") {
                        target_id = Some(owner);
                    }
                }
            }
            let symbol_id = target_id.ok_or("Select a symbol on the sheet first.")?;
            let uuid = sheet.doc.uuid(symbol_id)?;
            if uuid.is_empty() {
                return Err("Selected symbol has no UUID.".into());
            }
            (uuid, sheet.doc.text()?, sheet.doc.path().to_owned())
        };

        let sch = sexpr::parse(&sheet_text).map_err(|e| e.to_string())?;
        let sym = sch
            .all("symbol")
            .find(|s| s.get("uuid").is_some_and(|u| u.arg(0).eq_ignore_ascii_case(&sym_uuid)))
            .ok_or("Could not find selected symbol in sheet.")?;
        let def_key = placed_symbol_def_key(sym)
            .ok_or("Symbols with broken library symbol links cannot be edited.")?;
        let lib_id = sym.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
        let fallback_ns = lib_id.split_once(':').map(|(ns, _)| ns).filter(|ns| !ns.is_empty());

        let root_path = self.schematic_root_path();
        let root_base = root_path.as_deref().unwrap_or(&sheet_path);
        let project_name = root_base
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_owned);
        let (raw_inst, _) = self.active_kicad_sheet_path();
        let instance_path = if raw_inst.is_empty() {
            Some("/".to_owned())
        } else {
            Some(raw_inst)
        };
        let (unit, style) = super::edit_in_library::symbol_lib_target(
            sym,
            project_name.as_deref(),
            instance_path.as_deref(),
        )
        .map(|t| (t.unit, t.style))
        .unwrap_or((1, 1));

        let project = Some(root_base.with_extension("kicad_pro")).filter(|p| p.is_file());
        let temp_dir = std::env::temp_dir().join("backplane-sheet-sym");
        let (sym_name, fname, out_path) = write_temp_sheet_symbol(&temp_dir, &sch, &def_key, fallback_ns)?;
        self.sheet_sym_links.insert(
            out_path.clone(),
            SheetSymbolLink {
                sheet_path,
                lib_symbol_key: def_key,
                sym_name: sym_name.clone(),
            },
        );
        self.open_library_target(EditorMode::Symbol, &out_path, Some((&sym_name, unit, style)), project, cx)?;
        self.message = Some(format!(
            "Loaded sheet symbol into Symbol Editor ({fname}). Save updates all uses on the sheet."
        ));
        Ok(())
    }

    pub(super) fn sync_saved_sheet_symbol(&mut self, saved_path: &Path, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(link) = self.sheet_sym_links.get(saved_path).cloned() else {
            return Ok(());
        };
        let sym_text = std::fs::read_to_string(saved_path)
            .map_err(|e| format!("{}: {e}", saved_path.display()))?;
        if let Some(sheet) = self.sheets.values_mut().find(|s| is_file(s.doc.path(), &link.sheet_path)) {
            let uses = sync_sym_into_sheet_doc(&mut sheet.doc, &link.lib_symbol_key, &link.sym_name, &sym_text)?;
            sheet.refresh()?;
            self.message = Some(format!(
                "Updated sheet symbol ({uses} {}) from Symbol Editor.",
                if uses == 1 { "use" } else { "uses" }
            ));
            return Ok(());
        }
        let peers = self.other_panes();
        let has_peer = peers.iter().any(|peer| {
            peer.read(cx)
                .sheets
                .values()
                .any(|s| is_file(s.doc.path(), &link.sheet_path))
        });
        if !has_peer {
            return Err("No schematic currently open.".into());
        }
        let sheet_path = link.sheet_path.clone();
        let lib_symbol_key = link.lib_symbol_key.clone();
        let sym_name = link.sym_name.clone();
        cx.defer(move |cx| {
            for peer in peers {
                let has_sheet = peer
                    .read(cx)
                    .sheets
                    .values()
                    .any(|s| is_file(s.doc.path(), &sheet_path));
                if !has_sheet {
                    continue;
                }
                let sheet_path = sheet_path.clone();
                let lib_symbol_key = lib_symbol_key.clone();
                let sym_name = sym_name.clone();
                let sym_text = sym_text.clone();
                peer.update(cx, |p, cx| {
                    if let Some(sheet) = p.sheets.values_mut().find(|s| is_file(s.doc.path(), &sheet_path)) {
                        let res = sync_sym_into_sheet_doc(&mut sheet.doc, &lib_symbol_key, &sym_name, &sym_text)
                            .and_then(|_| sheet.refresh());
                        p.say(res);
                        p.title(cx);
                        cx.notify();
                    }
                });
                break;
            }
        });
        self.message = Some("Updated sheet symbol from Symbol Editor.".into());
        Ok(())
    }

    pub(super) fn load_footprint_from_board(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Load Footprint from Board requires an open PCB document.".into());
        }
        let filter = self.ui.selection_filter.clone();
        let (fp_uuid, board_text, board_path) = {
            let sheet = self.sheet()?;
            let mut target_id = None;
            let selected = sheet.tools.ordered();
            if !selected.is_empty() {
                for id in selected {
                    let owner = if crate::engine::is_piece(id) {
                        sheet.doc.owner(id).unwrap_or(id)
                    } else {
                        id
                    };
                    if sheet.doc.filed(owner).is_ok_and(|f| f.key == "footprint") {
                        target_id = Some(owner);
                        break;
                    }
                }
            } else {
                let (tools, mut pick) = sheet.picking(&filter);
                if let Some(hit_id) = pick.hit(tools.at()) {
                    let owner = if crate::engine::is_piece(hit_id) {
                        sheet.doc.owner(hit_id).unwrap_or(hit_id)
                    } else {
                        hit_id
                    };
                    if sheet.doc.filed(owner).is_ok_and(|f| f.key == "footprint") {
                        target_id = Some(owner);
                    }
                }
            }
            let fp_id = target_id.ok_or("Select a footprint on the board first.")?;
            let uuid = sheet.doc.uuid(fp_id)?;
            if uuid.is_empty() {
                return Err("Selected footprint has no UUID.".into());
            }
            (uuid, sheet.doc.text()?, sheet.doc.path().to_owned())
        };
        let board = sexpr::parse(&board_text).map_err(|e| e.to_string())?;
        let board_version = board_version_of(&board);
        let fp = board
            .all("footprint")
            .find(|fp| {
                fp.get("uuid")
                    .or_else(|| fp.get("tstamp"))
                    .is_some_and(|u| u.arg(0).eq_ignore_ascii_case(&fp_uuid))
            })
            .cloned()
            .ok_or("Selected item is not a footprint.")?;

        let temp_dir = std::env::temp_dir().join("backplane-board-fp");
        let (fname, out_path) = write_temp_board_footprint(&temp_dir, &fp, board_version)?;
        self.board_fp_links.insert(
            out_path.clone(),
            BoardFootprintLink { board_path, fp_uuid },
        );
        self.open(out_path, None, cx);
        self.message = Some(format!(
            "Loaded board footprint into Footprint Editor ({fname}). Save updates the board footprint."
        ));
        Ok(())
    }

    pub(super) fn sync_saved_board_footprint(&mut self, saved_path: &Path, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(link) = self.board_fp_links.get(saved_path).cloned() else {
            return Ok(());
        };
        let mod_text = std::fs::read_to_string(saved_path)
            .map_err(|e| format!("{}: {e}", saved_path.display()))?;
        if let Some(sheet) = self.sheets.values_mut().find(|s| is_file(s.doc.path(), &link.board_path)) {
            sync_mod_into_board_doc(&mut sheet.doc, &link.fp_uuid, &mod_text)?;
            sheet.refresh()?;
            self.message = Some("Updated footprint on board from Footprint Editor.".into());
            return Ok(());
        }
        // Check peer panes / windows so we edit the live open board in memory instead of
        // writing behind an open editor's back. If no pane has it open, refuse cleanly.
        let peers = self.other_panes();
        let has_peer = peers.iter().any(|peer| {
            peer.read(cx)
                .sheets
                .values()
                .any(|s| is_file(s.doc.path(), &link.board_path))
        });
        if !has_peer {
            return Err("No board currently open.".into());
        }
        let board_path = link.board_path.clone();
        let fp_uuid = link.fp_uuid.clone();
        cx.defer(move |cx| {
            for peer in peers {
                let has_board = peer
                    .read(cx)
                    .sheets
                    .values()
                    .any(|s| is_file(s.doc.path(), &board_path));
                if !has_board {
                    continue;
                }
                let board_path = board_path.clone();
                let fp_uuid = fp_uuid.clone();
                let mod_text = mod_text.clone();
                peer.update(cx, |p, cx| {
                    if let Some(sheet) = p.sheets.values_mut().find(|s| is_file(s.doc.path(), &board_path)) {
                        let res = sync_mod_into_board_doc(&mut sheet.doc, &fp_uuid, &mod_text)
                            .and_then(|()| sheet.refresh());
                        p.say(res);
                        p.title(cx);
                        cx.notify();
                    }
                });
                break;
            }
        });
        self.message = Some("Updated footprint on board from Footprint Editor.".into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn rotated_90_footprint_loads_upright_and_saves_back_with_rotation_nets_and_undo() {
        let dir = tempfile::tempdir().unwrap();
        let temp_fp_dir = tempfile::tempdir().unwrap();
        let pcb = dir.path().join("rot90.kicad_pcb");
        let fp_uuid = "11111111-1111-4111-8111-111111111111";
        std::fs::write(
            &pcb,
            format!(
                r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.0")
                    (general (thickness 1.6)) (paper "A4")
                    (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
                    (setup (pad_to_mask_clearance 0))
                    (net 0 "") (net 1 "VCC")
                    (footprint "Package_SO:SOIC-8" (layer "F.Cu") (uuid "{fp_uuid}") (at 10 20 90)
                        (property "Reference" "U1" (at 0 -2 90) (layer "F.SilkS") (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1"))
                        (property "Value" "LM358" (at 0 2 90) (layer "F.Fab") (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2"))
                        (pad "1" smd roundrect (at -2 0 90) (size 1 0.5) (layers "F.Cu" "F.Paste" "F.Mask") (roundrect_rratio 0.25) (net 1 "VCC") (uuid "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1"))
                    )
                )
"#
            ),
        )
        .unwrap();

        let mut doc = Document::open(&pcb).unwrap();
        let board = sexpr::parse(&doc.text().unwrap()).unwrap();
        let fp = board.all("footprint").next().unwrap();

        // 1. Loaded into temp dir (NOT project dir), with 90° rotation un-rotated to 0°.
        let (_, temp_mod) = write_temp_board_footprint(temp_fp_dir.path(), fp, board_version_of(&board)).unwrap();
        assert!(temp_mod.starts_with(temp_fp_dir.path()));
        assert!(!dir.path().join("SOIC-8.kicad_mod").exists(), "must not pollute project folder");

        let mod_text = std::fs::read_to_string(&temp_mod).unwrap();
        let mod_sexpr = sexpr::parse(&mod_text).unwrap();
        let pad = mod_sexpr.all("pad").next().unwrap();
        let pad_angle = pad.get("at").and_then(|a| a.num(2)).unwrap_or(0.0);
        assert!(pad_angle.abs() < 1e-6, "90° rotated board pad must load at 0°, got {pad_angle}");
        assert!(pad.get("net").is_none());

        // 2. Edit pad size in the library mod and save back to the board.
        let edited_mod = mod_text.replace("(size 1 0.5)", "(size 1.4 0.7)");
        assert_ne!(edited_mod, mod_text);
        sync_mod_into_board_doc(&mut doc, fp_uuid, &edited_mod).unwrap();
        doc.save().unwrap();

        let after = sexpr::parse(&std::fs::read_to_string(&pcb).unwrap()).unwrap();
        let after_fp = after.all("footprint").next().unwrap();
        assert_eq!(after_fp.get("at").and_then(|a| a.num(2)), Some(90.0), "board rotation must be preserved");
        let after_pad = after_fp.all("pad").next().unwrap();
        assert_eq!(after_pad.xy("size"), Some([1.4, 0.7]), "edited pad size must be written back");
        assert_eq!(after_pad.get("at").and_then(|a| a.num(2)), Some(90.0), "pad angle must return to 90°");
        assert_eq!(after_pad.get("net").map(|n| n.arg(1)).as_deref(), Some("VCC"), "pad net must be preserved");

        // 3. Single undo restores original pad size.
        doc.undo().unwrap();
        doc.save().unwrap();
        let undone = sexpr::parse(&std::fs::read_to_string(&pcb).unwrap()).unwrap();
        assert_eq!(undone.all("footprint").next().unwrap().all("pad").next().unwrap().xy("size"), Some([1.0, 0.5]));
    }

    #[core::prelude::v1::test]
    fn back_side_footprint_loads_unmirrored_on_front_and_saves_back_to_back_layer() {
        let dir = tempfile::tempdir().unwrap();
        let temp_fp_dir = tempfile::tempdir().unwrap();
        let pcb = dir.path().join("back.kicad_pcb");
        let fp_uuid = "22222222-2222-4222-8222-222222222222";
        std::fs::write(
            &pcb,
            format!(
                r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.0")
                    (general (thickness 1.6)) (paper "A4")
                    (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
                    (setup (pad_to_mask_clearance 0))
                    (net 0 "") (net 2 "GND")
                    (footprint "Package_SO:SOT-23" (layer "B.Cu") (uuid "{fp_uuid}") (at 30 40)
                        (property "Reference" "Q1" (at 0 -2) (layer "B.SilkS") (uuid "cccccccc-cccc-4ccc-8ccc-ccccccccccc1"))
                        (property "Value" "2N7002" (at 0 2) (layer "B.Fab") (uuid "cccccccc-cccc-4ccc-8ccc-ccccccccccc2"))
                        (pad "1" smd roundrect (at -1 1.5) (size 0.8 0.6) (layers "B.Cu" "B.Paste" "B.Mask") (roundrect_rratio 0.25) (net 2 "GND") (uuid "dddddddd-dddd-4ddd-8ddd-ddddddddddd1"))
                    )
                )
"#
            ),
        )
        .unwrap();

        let mut doc = Document::open(&pcb).unwrap();
        let board = sexpr::parse(&doc.text().unwrap()).unwrap();
        let fp = board.all("footprint").next().unwrap();

        // Back-side footprint must load un-mirrored on F.Cu with Y flipped (-1, -1.5).
        let (_, temp_mod) = write_temp_board_footprint(temp_fp_dir.path(), fp, board_version_of(&board)).unwrap();
        let mod_text = std::fs::read_to_string(&temp_mod).unwrap();
        let mod_sexpr = sexpr::parse(&mod_text).unwrap();
        assert_eq!(mod_sexpr.get("layer").map(|l| l.arg(0)).as_deref(), Some("F.Cu"));
        let pad = mod_sexpr.all("pad").next().unwrap();
        assert_eq!(pad.xy("at"), Some([-1.0, -1.5]), "back-side pad Y must be un-mirrored on load");
        let pad_layers: Vec<String> = pad.get("layers").unwrap().items().iter().skip(1).map(|i| i.text()).collect();
        assert!(pad_layers.iter().any(|l| l == "F.Cu"), "back-side pad must load on F.Cu: {pad_layers:?}");

        // Edit pad size and save back -> stays on B.Cu with B.Cu pad layers and GND net.
        let edited_mod = mod_text.replace("(size 0.8 0.6)", "(size 1.1 0.9)");
        sync_mod_into_board_doc(&mut doc, fp_uuid, &edited_mod).unwrap();
        doc.save().unwrap();

        let after = sexpr::parse(&std::fs::read_to_string(&pcb).unwrap()).unwrap();
        let after_fp = after.all("footprint").next().unwrap();
        assert_eq!(after_fp.get("layer").map(|l| l.arg(0)).as_deref(), Some("B.Cu"), "must remain on B.Cu");
        let after_pad = after_fp.all("pad").next().unwrap();
        assert_eq!(after_pad.xy("size"), Some([1.1, 0.9]));
        let after_layers: Vec<String> = after_pad.get("layers").unwrap().items().iter().skip(1).map(|i| i.text()).collect();
        assert!(after_layers.iter().any(|l| l == "B.Cu"), "saved pad must be back on B.Cu: {after_layers:?}");
        assert_eq!(after_pad.get("net").map(|n| n.arg(1)).as_deref(), Some("GND"));
    }

    #[core::prelude::v1::test]
    fn text_move_resize_and_delete_save_back_to_board() {
        let dir = tempfile::tempdir().unwrap();
        let temp_fp_dir = tempfile::tempdir().unwrap();
        let pcb = dir.path().join("texts.kicad_pcb");
        let fp_uuid = "33333333-3333-4333-8333-333333333333";
        std::fs::write(
            &pcb,
            format!(
                r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.0")
                    (general (thickness 1.6)) (paper "A4")
                    (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
                    (setup (pad_to_mask_clearance 0))
                    (net 0 "") (net 1 "VCC")
                    (footprint "Package_SO:SOIC-8" (layer "F.Cu") (uuid "{fp_uuid}") (at 15 25)
                        (property "Reference" "U2" (at 0 -3) (layer "F.SilkS") (uuid "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeee1") (effects (font (size 1 1) (thickness 0.15))))
                        (property "Value" "NE555" (at 0 3) (layer "F.Fab") (uuid "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeee2") (effects (font (size 1 1) (thickness 0.15))))
                        (fp_text user "KEEP_ME" (at 1 2) (layer "F.SilkS") (uuid "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeee3") (effects (font (size 1 1) (thickness 0.15))))
                        (fp_text user "DELETE_ME" (at -1 -2) (layer "F.SilkS") (uuid "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeee4") (effects (font (size 1 1) (thickness 0.15))))
                        (pad "1" smd roundrect (at -2 0) (size 1 0.5) (layers "F.Cu" "F.Paste" "F.Mask") (roundrect_rratio 0.25) (net 1 "VCC") (uuid "ffffffff-ffff-4fff-8fff-fffffffffff1"))
                    )
                )
"#
            ),
        )
        .unwrap();

        let mut doc = Document::open(&pcb).unwrap();
        let board = sexpr::parse(&doc.text().unwrap()).unwrap();
        let fp = board.all("footprint").next().unwrap();

        let (_, temp_mod) = write_temp_board_footprint(temp_fp_dir.path(), fp, board_version_of(&board)).unwrap();
        let mut mod_sexpr = sexpr::parse(&std::fs::read_to_string(&temp_mod).unwrap()).unwrap();

        // Move "KEEP_ME" to (4, 5), resize its font to (2, 2), and delete "DELETE_ME".
        mod_sexpr.items_mut().retain(|c| !(c.key() == "fp_text" && c.arg(1) == "DELETE_ME"));
        for c in mod_sexpr.items_mut().iter_mut() {
            if c.key() == "fp_text" && c.arg(1) == "KEEP_ME" {
                c.set(sexpr::parse("(at 4 5)").unwrap());
                c.set(sexpr::parse("(effects (font (size 2 2) (thickness 0.3)))").unwrap());
            }
        }
        sync_mod_into_board_doc(&mut doc, fp_uuid, &mod_sexpr.to_file()).unwrap();
        doc.save().unwrap();

        let after = sexpr::parse(&std::fs::read_to_string(&pcb).unwrap()).unwrap();
        let after_fp = after.all("footprint").next().unwrap();
        let user_texts: Vec<&Sexpr> = after_fp.all("fp_text").collect();
        assert_eq!(user_texts.len(), 1, "deleted text must be removed on save back: {user_texts:?}");
        assert_eq!(user_texts[0].arg(1), "KEEP_ME");
        assert_eq!(user_texts[0].xy("at"), Some([4.0, 5.0]), "moved text position must be saved back");
        let font_size = user_texts[0].at(&["effects", "font", "size"]).and_then(|s| Some([s.num(0)?, s.num(1)?]));
        assert_eq!(font_size, Some([2.0, 2.0]), "resized text font must be saved back");

        // Reference, Value, placement, and pad net remain preserved.
        assert_eq!(after_fp.xy("at"), Some([15.0, 25.0]));
        assert_eq!(
            after_fp.all("property").find(|p| p.arg(0) == "Reference").map(|p| p.arg(1)).as_deref(),
            Some("U2")
        );
        assert_eq!(
            after_fp.all("property").find(|p| p.arg(0) == "Value").map(|p| p.arg(1)).as_deref(),
            Some("NE555")
        );
        assert_eq!(
            after_fp.all("pad").next().unwrap().get("net").map(|n| n.arg(1)).as_deref(),
            Some("VCC")
        );
    }

    #[core::prelude::v1::test]
    fn sheet_symbol_edits_save_back_to_all_instances_in_one_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let temp_sym_dir = tempfile::tempdir().unwrap();
        let sch_path = dir.path().join("sheet.kicad_sch");
        std::fs::write(
            &sch_path,
            r#"(kicad_sch
  (version 20260306)
  (generator "eeschema")
  (generator_version "10.0")
  (uuid "00000000-0000-4000-8000-000000000001")
  (paper "A4")
  (lib_symbols
    (symbol "Device:R"
      (property "Reference" "R" (at 0 0 0) (effects (font (size 1.27 1.27))))
      (property "Value" "R" (at 0 -2.54 0) (effects (font (size 1.27 1.27))))
      (symbol "R_0_1"
        (rectangle (start -1.016 -2.54) (end 1.016 2.54) (stroke (width 0.254) (type default)) (fill (type none)))
      )
      (symbol "R_1_1"
        (pin passive line (at 0 3.81 270) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
        (pin passive line (at 0 -3.81 90) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))
      )
    )
    (symbol "Device:C"
      (property "Reference" "C" (at 0 0 0) (effects (font (size 1.27 1.27))))
      (property "Value" "C" (at 0 -2.54 0) (effects (font (size 1.27 1.27))))
      (symbol "C_1_1"
        (pin passive line (at 0 2.54 270) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
      )
    )
  )
  (symbol (lib_id "Device:R") (at 25.4 25.4 0) (unit 1) (uuid "11111111-1111-4111-8111-111111111111")
    (property "Reference" "R1" (at 27 25 0) (effects (font (size 1.27 1.27))))
    (property "Value" "10k" (at 27 28 0) (effects (font (size 1.27 1.27))))
    (pin "1" (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1"))
    (pin "2" (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2"))
  )
  (symbol (lib_id "Device:R") (at 50.8 25.4 0) (unit 1) (uuid "22222222-2222-4222-8222-222222222222")
    (property "Reference" "R2" (at 52 25 0) (effects (font (size 1.27 1.27))))
    (property "Value" "4.7k" (at 52 28 0) (effects (font (size 1.27 1.27))))
    (pin "1" (uuid "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1"))
    (pin "2" (uuid "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb2"))
  )
  (symbol (lib_id "Device:C") (at 76.2 25.4 0) (unit 1) (uuid "33333333-3333-4333-8333-333333333333")
    (property "Reference" "C1" (at 78 25 0) (effects (font (size 1.27 1.27))))
    (property "Value" "100n" (at 78 28 0) (effects (font (size 1.27 1.27))))
    (pin "1" (uuid "cccccccc-cccc-4ccc-8ccc-ccccccccccc1"))
  )
  (sheet_instances (path "/" (page "1")))
)
"#,
        )
        .unwrap();

        let mut doc = Document::open(&sch_path).unwrap();
        let before_text = doc.text().unwrap();
        let sch = sexpr::parse(&before_text).unwrap();

        // 1. Export embedded Device:R to a temporary .kicad_sym outside the project folder.
        let (sym_name, _, temp_sym) =
            write_temp_sheet_symbol(temp_sym_dir.path(), &sch, "Device:R", Some("Device")).unwrap();
        assert_eq!(sym_name, "R");
        assert!(temp_sym.starts_with(temp_sym_dir.path()));
        assert!(!dir.path().join("R.kicad_sym").exists(), "must not pollute project folder");

        // 2. Edit the rectangle width and replace pin "2" with pin "3" in the Symbol Editor file.
        let orig_lib_text = std::fs::read_to_string(&temp_sym).unwrap();
        let edited_lib_text = orig_lib_text
            .replace("(start -1.016 -2.54)", "(start -2.032 -2.54)")
            .replace(r#"(number "2""#, r#"(number "3""#);
        assert_ne!(edited_lib_text, orig_lib_text);

        let uses = sync_sym_into_sheet_doc(&mut doc, "Device:R", &sym_name, &edited_lib_text).unwrap();
        assert_eq!(uses, 2, "must report both placed uses of Device:R");
        doc.save().unwrap();

        // 3. Verify lib_symbols was updated with the new geometry and pin "3", both R1 and R2
        //    synced their pin lists (preserving pin "1" UUIDs), and unrelated C1 was untouched.
        let after = sexpr::parse(&std::fs::read_to_string(&sch_path).unwrap()).unwrap();
        let lib_r = after
            .get("lib_symbols")
            .unwrap()
            .all("symbol")
            .find(|s| s.arg(0) == "Device:R")
            .unwrap();
        assert!(lib_r.to_file().contains("(start -2.032 -2.54)"));
        assert!(lib_r.all("symbol").any(|s| s.arg(0) == "R_0_1"));

        for (u, p1_uuid) in [
            ("11111111-1111-4111-8111-111111111111", "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1"),
            ("22222222-2222-4222-8222-222222222222", "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1"),
        ] {
            let placed = after
                .all("symbol")
                .find(|s| s.get("uuid").is_some_and(|id| id.arg(0) == u))
                .unwrap();
            let pin_nums: Vec<String> = placed.all("pin").map(|p| p.arg(0)).collect();
            assert_eq!(pin_nums, vec!["1", "3"], "placed symbol {u} pins must sync to edited definition");
            let p1 = placed.all("pin").find(|p| p.arg(0) == "1").unwrap();
            assert_eq!(p1.get("uuid").map(|x| x.arg(0)).as_deref(), Some(p1_uuid));
        }

        let c1 = after
            .all("symbol")
            .find(|s| s.get("uuid").is_some_and(|id| id.arg(0) == "33333333-3333-4333-8333-333333333333"))
            .unwrap();
        assert_eq!(c1.all("pin").map(|p| p.arg(0)).collect::<Vec<_>>(), vec!["1"]);

        // 4. One single undo restores both lib_symbols and both placed instances.
        doc.undo().unwrap();
        doc.save().unwrap();
        let undone = sexpr::parse(&std::fs::read_to_string(&sch_path).unwrap()).unwrap();
        let undone_lib_r = undone
            .get("lib_symbols")
            .unwrap()
            .all("symbol")
            .find(|s| s.arg(0) == "Device:R")
            .unwrap();
        assert!(undone_lib_r.to_file().contains("(start -1.016 -2.54)"));
        for u in ["11111111-1111-4111-8111-111111111111", "22222222-2222-4222-8222-222222222222"] {
            let placed = undone
                .all("symbol")
                .find(|s| s.get("uuid").is_some_and(|id| id.arg(0) == u))
                .unwrap();
            assert_eq!(placed.all("pin").map(|p| p.arg(0)).collect::<Vec<_>>(), vec!["1", "2"]);
        }
    }
}
