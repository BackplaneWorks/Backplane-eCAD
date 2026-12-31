//! KiCad's Edit Library Symbol / Footprint in Library Editor
//! (`eeschema.EditorControl.editLibSymbolWithSymbolEditor`,
//! `pcbnew.EditorControl.EditLibFpInFpEditor`, `Ctrl+Shift+E`),
//! plus Clear Local Ratsnest (`pcbnew.Control.hideDynamicRatsnest`).
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use std::fs;
use std::path::{Path, PathBuf};

/// Parsed schematic symbol target for `editLibSymbolWithSymbolEditor`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SymbolLibTarget {
    pub lib_id: String,
    pub unit: u32,
    pub style: u32,
}

/// Read `(lib_id, unit, body_style)` for a placed schematic symbol (`sch_editor_control.cpp:3472-3475`).
/// Always returns the base `(lib_id ...)` (`sch_symbol.h:166`), independent of active variant overrides.
pub(super) fn symbol_lib_target(
    symbol: &Sexpr,
    project: Option<&str>,
    instance_path: Option<&str>,
) -> Option<SymbolLibTarget> {
    let lib_id = symbol.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
    if lib_id.is_empty() {
        return None;
    }
    let unit = project
        .and_then(|p| crate::engine::reference_unit(symbol, p, instance_path))
        .and_then(|(_, u)| u)
        .or_else(|| symbol.get("unit").and_then(|u| u.arg(0).parse().ok()))
        .unwrap_or(1)
        .max(1);
    let style = symbol
        .get("body_style")
        .or_else(|| symbol.get("convert"))
        .and_then(|s| s.arg(0).parse().ok())
        .unwrap_or(1)
        .max(1);
    Some(SymbolLibTarget { lib_id, unit, style })
}

/// Split `"Lib:Item"` into `("Lib", "Item")`, refusing missing or empty components.
pub(super) fn split_lib_id(lib_id: &str) -> Result<(&str, &str), String> {
    let Some((lib, item)) = lib_id.split_once(':') else {
        return Err(format!("Expected Library:Name, got '{lib_id}'."));
    };
    if lib.is_empty() || item.is_empty() {
        return Err(format!("Expected Library:Name, got '{lib_id}'."));
    }
    Ok((lib, item))
}

/// Locate the `.kicad_sym` file for `item_name` inside a `.kicad_sym` file or `.kicad_symdir` folder.
pub(super) fn resolve_symbol_file_in_library(
    lib_path: &Path,
    item_name: &str,
) -> Result<PathBuf, String> {
    let contains_symbol = |file: &Path| -> bool {
        let Ok(text) = fs::read_to_string(file) else {
            return false;
        };
        let Ok(parsed) = sexpr::parse(&text) else {
            return false;
        };
        parsed.all("symbol").any(|s| s.arg(0) == item_name)
    };

    if lib_path.is_dir() {
        if !item_name.contains(['/', '\\']) {
            let direct = lib_path.join(format!("{item_name}.kicad_sym"));
            if direct.is_file() && contains_symbol(&direct) {
                return Ok(direct);
            }
        }
        let mut entries: Vec<PathBuf> = fs::read_dir(lib_path)
            .map_err(|e| format!("Cannot read {}: {e}", lib_path.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("kicad_sym"))
            .collect();
        entries.sort();
        for file in entries {
            if contains_symbol(&file) {
                return Ok(file);
            }
        }
        return Err(format!(
            "Symbol '{item_name}' not found in '{}'.",
            lib_path.display()
        ));
    }

    if !lib_path.is_file() {
        return Err(format!("Symbol library '{}' not found.", lib_path.display()));
    }
    if !contains_symbol(lib_path) {
        return Err(format!(
            "Symbol '{item_name}' not found in '{}'.",
            lib_path.display()
        ));
    }
    Ok(lib_path.to_path_buf())
}

/// Resolve `"Lib:Symbol"` against the project's `sym-lib-table` and stock symbol libraries.
pub(super) fn resolve_symbol_library_file(
    project_dir: &Path,
    lib_id: &str,
) -> Result<(PathBuf, String), String> {
    let (lib_name, item_name) = split_lib_id(lib_id)?;
    let libs = crate::editors::symbol_browser::discover_libraries(Some(project_dir));
    let lib = libs
        .into_iter()
        .find(|l| l.nickname == lib_name)
        .ok_or_else(|| format!("Symbol library '{lib_name}' not found."))?;
    let file = resolve_symbol_file_in_library(&lib.path, item_name)?;
    Ok((file, item_name.to_owned()))
}

/// Resolve `"Lib:Footprint"` against the project's `fp-lib-table` and stock `.pretty` libraries.
pub(super) fn resolve_footprint_library_file(
    project_dir: &Path,
    lib_id: &str,
) -> Result<PathBuf, String> {
    let (lib_name, item_name) = split_lib_id(lib_id)?;
    let want = format!("{lib_name}:{item_name}");
    crate::engine::footprint_files(project_dir)
        .into_iter()
        .find(|(id, _)| id == &want)
        .map(|(_, path)| path)
        .ok_or_else(|| format!("Footprint '{want}' not found in footprint libraries."))
}

/// Pure decision for `open_library_target` when an open (active or parked) `LibraryEditor`
/// matches the requested path by either `doc.path` or `doc.origin_path()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReuseDecision {
    ReuseExisting,
    ReloadFromDisk,
}

fn decide_open_library_reuse(
    mode: EditorMode,
    is_active: bool,
    active_dirty: bool,
    target_dirty: bool,
    target_busy: bool,
    target_written_elsewhere: bool,
    has_select: bool,
) -> Result<ReuseDecision, String> {
    if !target_dirty && !target_busy && target_written_elsewhere {
        return Ok(ReuseDecision::ReloadFromDisk);
    }
    if !is_active && active_dirty {
        let kind = if mode == EditorMode::Symbol {
            "Symbol Editor"
        } else {
            "Footprint Editor"
        };
        return Err(format!(
            "Save or discard unsaved edits in the {kind} before opening another library."
        ));
    }
    if has_select && target_busy {
        return Err(
            "Finish or cancel what you are doing in the Symbol Editor before jumping to another symbol."
                .into(),
        );
    }
    Ok(ReuseDecision::ReuseExisting)
}

impl KicadBloodPane {
    /// Open the selected (or hovered) schematic symbol or PCB footprint in its library editor
    /// (`eeschema.EditorControl.editLibSymbolWithSymbolEditor` / `pcbnew.EditorControl.EditLibFpInFpEditor`).
    pub(super) fn edit_in_library_editor(&mut self, cx: &mut Context<Self>) {
        match self.mode() {
            EditorMode::Schematic => self.edit_lib_symbol_in_editor(cx),
            EditorMode::Pcb => self.edit_lib_footprint_in_editor(cx),
            _ => {
                self.message = Some(
                    "Edit in Library Editor is only available in the schematic or PCB editor."
                        .into(),
                );
            }
        }
    }

    pub(super) fn open_library_target(
        &mut self,
        mode: EditorMode,
        path: &Path,
        select: Option<(&str, u32, u32)>,
        invoking_project: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let same_path = |a: &Path, b: &Path| {
            fs::canonicalize(a)
                .and_then(|ca| fs::canonicalize(b).map(|cb| ca == cb))
                .unwrap_or_else(|_| a == b)
        };

        let already_open = self
            .open_libraries()
            .find(|l| {
                let doc = &l.read(cx).doc;
                same_path(&doc.path, path) || same_path(doc.origin_path(), path)
            })
            .cloned();

        if let Some(existing) = already_open {
            let is_active = self.libraries.get(&mode) == Some(&existing);
            let active_dirty = self
                .libraries
                .get(&mode)
                .is_some_and(|active| active.read(cx).dirty());
            let (target_dirty, target_busy, target_written_elsewhere) = {
                let ed = existing.read(cx);
                (ed.dirty(), ed.busy(), ed.doc.written_elsewhere())
            };
            match decide_open_library_reuse(
                mode,
                is_active,
                active_dirty,
                target_dirty,
                target_busy,
                target_written_elsewhere,
                select.is_some(),
            )? {
                ReuseDecision::ReuseExisting => {
                    if let Some((name, unit, style)) = select {
                        if !existing.update(cx, |l, cx| l.select_part(name, unit, style, cx)) {
                            return Err(format!(
                                "Symbol '{name}' not found in '{}'.",
                                path.display()
                            ));
                        }
                    }
                    if !is_active {
                        let target_path = existing.read(cx).doc.path.clone();
                        if !self.show_library(&target_path, cx) {
                            return Err(format!(
                                "Could not switch to open library '{}'.",
                                target_path.display()
                            ));
                        }
                    }
                    self.library_project.insert(existing.entity_id(), invoking_project);
                    self.enter(mode, cx);
                    return Ok(());
                }
                ReuseDecision::ReloadFromDisk => {}
            }
        }

        if let Some(existing) = self.libraries.get(&mode).cloned() {
            if existing.read(cx).dirty() {
                let kind = if mode == EditorMode::Symbol {
                    "Symbol Editor"
                } else {
                    "Footprint Editor"
                };
                return Err(format!(
                    "Save or discard unsaved edits in the {kind} before opening another library."
                ));
            }
        }

        let doc = LibDoc::open(path)?;
        let editor = cx.new(|cx| LibraryEditor::new(doc, cx));
        let (theme, chrome, forwarder, fp_auto_zoom, sync_pins_mode, length_unit) = (
            self.theme,
            self.chrome,
            self.events.key_forwarder(),
            self.fp_auto_zoom,
            self.sync_pins_mode,
            self.ui.status_bar.unit(),
        );
        editor.update(cx, |l, cx| {
            l.set_theme(theme, cx);
            l.set_chrome(chrome, cx);
            l.set_key_forwarder(forwarder);
            l.set_fp_auto_zoom(fp_auto_zoom);
            l.set_synced_pins_mode(sync_pins_mode);
            l.set_length_unit(length_unit, cx);
        });
        if let Some((name, unit, style)) = select {
            if !editor.update(cx, |l, cx| l.select_part(name, unit, style, cx)) {
                return Err(format!("Symbol '{name}' not found in '{}'.", path.display()));
            }
        }
        cx.subscribe(&editor, |this, emitter, event: &LibraryEvent, cx| {
            match event {
                LibraryEvent::Created(path) => this.open(path.clone(), None, cx),
                LibraryEvent::Saved(path) => this.library_saved(path.clone(), cx),
                LibraryEvent::Renamed { from, to } => {
                    this.library_renamed(from.clone(), to.clone(), cx);
                }
                LibraryEvent::Deleted(path) => this.library_deleted(emitter, path.clone(), cx),
                LibraryEvent::Datasheet => this.show_datasheet(cx),
                LibraryEvent::Changed => {}
            }
            this.title(cx);
            cx.notify();
        })
        .detach();
        self.library_project.insert(editor.entity_id(), invoking_project);
        self.add_library(mode, editor, cx);
        self.enter(mode, cx);
        Ok(())
    }

    fn edit_lib_symbol_in_editor(&mut self, cx: &mut Context<Self>) {
        let filter = self.ui.selection_filter.clone();
        let (uuid, sheet_text, sheet_path) = {
            let Ok(sheet) = self.sheet() else {
                return;
            };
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
            let Some(symbol_id) = target_id else {
                self.message = Some("Select a symbol to edit in the Symbol Editor.".into());
                return;
            };
            let uuid = match sheet.doc.uuid(symbol_id) {
                Ok(u) if !u.is_empty() => u,
                Ok(_) => {
                    self.message = Some("Selected symbol has no UUID.".into());
                    return;
                }
                Err(e) => {
                    self.message = Some(e);
                    return;
                }
            };
            let text = match sheet.doc.text() {
                Ok(t) => t,
                Err(e) => {
                    self.message = Some(e);
                    return;
                }
            };
            (uuid, text, sheet.doc.path().to_path_buf())
        };

        let parsed = match sexpr::parse(&sheet_text) {
            Ok(s) => s,
            Err(e) => {
                self.message = Some(format!("Could not parse schematic: {e}"));
                return;
            }
        };
        let Some(symbol) = parsed
            .all("symbol")
            .find(|s| s.get("uuid").is_some_and(|u| u.arg(0).eq_ignore_ascii_case(&uuid)))
        else {
            self.message = Some("Could not find selected symbol in sheet.".into());
            return;
        };

        let root_path = self.schematic_root_path();
        let root_base = root_path.as_deref().unwrap_or(&sheet_path);
        let project_dir = root_base
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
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
        let Some(target) = symbol_lib_target(
            symbol,
            project_name.as_deref(),
            instance_path.as_deref(),
        ) else {
            self.message = Some("Selected symbol has no library link.".into());
            return;
        };

        let invoking_project = Some(root_base.with_extension("kicad_pro")).filter(|p| p.is_file());
        match resolve_symbol_library_file(&project_dir, &target.lib_id) {
            Ok((file, name)) => {
                match self.open_library_target(
                    EditorMode::Symbol,
                    &file,
                    Some((&name, target.unit, target.style)),
                    invoking_project,
                    cx,
                ) {
                    Ok(()) => {
                        self.message = Some(format!("Opened {} in Symbol Editor", target.lib_id));
                    }
                    Err(e) => self.message = Some(e),
                }
            }
            Err(e) => self.message = Some(e),
        }
    }

    fn edit_lib_footprint_in_editor(&mut self, cx: &mut Context<Self>) {
        let filter = self.ui.selection_filter.clone();
        let (uuid, board_text, board_path) = {
            let Ok(sheet) = self.sheet() else {
                return;
            };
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
            let Some(fp_id) = target_id else {
                self.message = Some("Select a footprint to edit in the Footprint Editor.".into());
                return;
            };
            let uuid = match sheet.doc.uuid(fp_id) {
                Ok(u) if !u.is_empty() => u,
                Ok(_) => {
                    self.message = Some("Selected footprint has no UUID.".into());
                    return;
                }
                Err(e) => {
                    self.message = Some(e);
                    return;
                }
            };
            let text = match sheet.doc.text() {
                Ok(t) => t,
                Err(e) => {
                    self.message = Some(e);
                    return;
                }
            };
            (uuid, text, sheet.doc.path().to_path_buf())
        };

        let parsed = match sexpr::parse(&board_text) {
            Ok(s) => s,
            Err(e) => {
                self.message = Some(format!("Could not parse board: {e}"));
                return;
            }
        };
        let Some(fp) = parsed
            .all("footprint")
            .find(|f| f.get("uuid").is_some_and(|u| u.arg(0).eq_ignore_ascii_case(&uuid)))
        else {
            self.message = Some("Could not find selected footprint in board.".into());
            return;
        };
        let lib_id = fp.arg(0);
        if lib_id.is_empty() {
            self.message = Some("Selected footprint has no library link.".into());
            return;
        }
        let project_dir = board_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let invoking_project = Some(board_path.with_extension("kicad_pro")).filter(|p| p.is_file());
        match resolve_footprint_library_file(&project_dir, &lib_id) {
            Ok(file) => match self.open_library_target(EditorMode::Footprint, &file, None, invoking_project, cx) {
                Ok(()) => {
                    self.message = Some(format!("Opened {lib_id} in Footprint Editor"));
                }
                Err(e) => self.message = Some(e),
            },
            Err(e) => self.message = Some(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn symbol_lib_target_uses_base_lib_id_unit_and_body_style() {
        let sym = sexpr::parse(
            r#"(symbol (lib_id "Lib:A") (unit 1) (body_style 2)
                (instances (project "Demo"
                    (path "/A" (reference "R1") (unit 2)
                        (variant (name "Alt") (symbol_override "Lib:B"))))))"#,
        )
        .unwrap();
        // Always opens base lib_id ("Lib:A") with instance unit 2 and body_style 2, ignoring variant override.
        assert_eq!(
            symbol_lib_target(&sym, Some("Demo"), Some("/A")),
            Some(SymbolLibTarget {
                lib_id: "Lib:A".into(),
                unit: 2,
                style: 2,
            })
        );
    }

    #[test]
    fn resolves_symbol_in_file_and_symdir_and_footprint_in_pretty() {
        let dir = tempdir().unwrap();
        let sym_file = dir.path().join("Parts.kicad_sym");
        fs::write(
            &sym_file,
            r#"(kicad_symbol_lib (version 20241209) (symbol "R_Small" (in_bom yes)))"#,
        )
        .unwrap();
        let symdir = dir.path().join("DirLib.kicad_symdir");
        fs::create_dir_all(&symdir).unwrap();
        fs::write(
            symdir.join("OpAmp.kicad_sym"),
            r#"(kicad_symbol_lib (version 20241209) (symbol "OpAmp" (in_bom yes)))"#,
        )
        .unwrap();
        fs::write(
            dir.path().join("sym-lib-table"),
            r#"(sym_lib_table
                (lib (name "Parts") (type "KiCad") (uri "${KIPRJMOD}/Parts.kicad_sym") (options "") (descr ""))
                (lib (name "DirLib") (type "KiCad") (uri "${KIPRJMOD}/DirLib.kicad_symdir") (options "") (descr "")))"#,
        )
        .unwrap();

        let (p1, n1) = resolve_symbol_library_file(dir.path(), "Parts:R_Small").unwrap();
        assert_eq!(p1, sym_file);
        assert_eq!(n1, "R_Small");

        let (p2, n2) = resolve_symbol_library_file(dir.path(), "DirLib:OpAmp").unwrap();
        assert_eq!(p2, symdir.join("OpAmp.kicad_sym"));
        assert_eq!(n2, "OpAmp");

        assert!(resolve_symbol_library_file(dir.path(), "Parts:Missing").is_err());
        assert!(resolve_symbol_library_file(dir.path(), "NoColon").is_err());

        let pretty = dir.path().join("Local.pretty");
        fs::create_dir_all(&pretty).unwrap();
        let fp_file = pretty.join("R_0402.kicad_mod");
        fs::write(&fp_file, r#"(footprint "R_0402" (layer "F.Cu"))"#).unwrap();
        fs::write(
            dir.path().join("fp-lib-table"),
            r#"(fp_lib_table (lib (name "Local") (type "KiCad") (uri "${KIPRJMOD}/Local.pretty") (options "") (descr "")))"#,
        )
        .unwrap();

        let fp = resolve_footprint_library_file(dir.path(), "Local:R_0402").unwrap();
        assert_eq!(fp, fp_file);
        assert!(resolve_footprint_library_file(dir.path(), "Local:Missing").is_err());
    }

    #[test]
    fn reuse_decision_preserves_dirty_parked_and_refuses_busy_symbol_jump() {
        // Parked dirty footprint A (even if written elsewhere on disk), active clean B -> reuse A.
        assert_eq!(
            decide_open_library_reuse(EditorMode::Footprint, false, false, true, false, true, false),
            Ok(ReuseDecision::ReuseExisting)
        );
        // Parked busy symbol library with a symbol jump -> refuse before select_part clears draft.
        let err = decide_open_library_reuse(
            EditorMode::Symbol,
            false,
            false,
            false,
            true,
            false,
            true,
        )
        .unwrap_err();
        assert!(err.contains("Finish or cancel"), "got: {err}");
        // Parked clean library changed on disk -> reload from disk.
        assert_eq!(
            decide_open_library_reuse(EditorMode::Footprint, false, false, false, false, true, false),
            Ok(ReuseDecision::ReloadFromDisk)
        );
        // Active dirty B while jumping to parked A -> refuse.
        assert!(
            decide_open_library_reuse(EditorMode::Symbol, false, true, true, false, false, true)
                .is_err()
        );
    }
}
