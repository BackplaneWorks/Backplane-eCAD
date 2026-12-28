//! KiCad's Bulk Edit Symbol Library Links (`eeschema.EditorControl.editSymbolLibraryLinks`,
//! `sch_editor_control.cpp:3583-3597`, `dialog_edit_symbols_libid.cpp:695-795`).
//!
//! Groups all placed symbols across all sheets by their current `(lib_id ...)` and remaps each
//! changed row to its new `Lib:Symbol` across all sheets in a single undo step, refusing when a
//! design variant is active, when a target library symbol is missing, or when a target has fewer
//! units than a placed symbol requires.
use super::*;
use crate::editors::sexpr::{Sexpr, quote};
use crate::engine::renew::{self, Numbers, Renewal, Renewed};
use std::collections::{BTreeMap, BTreeSet};

const UPDATE_FIELDS_FROM_LIB: &str = "Update symbol fields from new library";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LibLinkGroup {
    pub current_lib_id: String,
    pub symbol_count: usize,
    pub refs_summary: String,
}

fn word(n: &Sexpr, key: &str) -> String {
    n.get(key).map(|k| k.arg(0)).unwrap_or_default()
}

fn item_name(lib_id: &str) -> &str {
    lib_id.split_once(':').map_or(lib_id, |(_, sym)| sym)
}

/// Validate a target `Lib:Symbol` identifier (`dialog_edit_symbols_libid.cpp:695-720`).
pub(super) fn validate_lib_id(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let Some((lib, sym)) = s.split_once(':') else {
        return Err(format!("'{s}' must be formatted as Library:Symbol."));
    };
    if lib.trim().is_empty() || sym.trim().is_empty() {
        return Err(format!("'{s}' must have both a library and a symbol name."));
    }
    Ok(s.to_owned())
}

/// Group all placed symbols across `files` by their current `(lib_id ...)`.
pub(super) fn collect_lib_link_groups(
    files: &[(PathBuf, Sexpr)],
    project: &str,
) -> Vec<LibLinkGroup> {
    let mut by_id: BTreeMap<String, (usize, BTreeSet<String>)> = BTreeMap::new();
    for (_, tree) in files {
        for sym in tree.all("symbol") {
            let lib_id = word(sym, "lib_id");
            if lib_id.is_empty() {
                continue;
            }
            let entry = by_id.entry(lib_id).or_default();
            entry.0 += 1;
            for r in renew::numbers_of(sym, project) {
                if !r.is_empty() {
                    entry.1.insert(r);
                }
            }
        }
    }
    by_id
        .into_iter()
        .map(|(current_lib_id, (symbol_count, refs))| {
            let shown: Vec<&str> = refs.iter().take(3).map(String::as_str).collect();
            let refs_summary = if refs.len() > 3 {
                format!("{} (+{})", shown.join(", "), refs.len() - 3)
            } else if !shown.is_empty() {
                shown.join(", ")
            } else {
                format!("{symbol_count} symbol{}", if symbol_count == 1 { "" } else { "s" })
            };
            LibLinkGroup {
                current_lib_id,
                symbol_count,
                refs_summary,
            }
        })
        .collect()
}

/// Update a remapped symbol's `Value` property when it matched the old library item name
/// (`dialog_edit_symbols_libid.cpp:760`: proxy for itemName).
fn update_value_proxy(sym: &mut Sexpr, old_lib_id: &str, new_lib_id: &str) {
    let old_name = item_name(old_lib_id);
    let new_name = item_name(new_lib_id);
    if old_name == new_name {
        return;
    }
    for prop in sym.items_mut().iter_mut().filter(|n| n.key() == "property") {
        let is_private = matches!(prop.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
        let name_idx = if is_private { 2 } else { 1 };
        let val_idx = name_idx + 1;
        if prop.items().get(name_idx).is_some_and(|n| n.text() == "Value")
            && prop.items().get(val_idx).is_some_and(|n| n.text() == old_name)
        {
            prop.items_mut()[val_idx] = quote(new_name);
        }
    }
}

/// Apply all `(old_lib_id -> new_lib_id)` remappings to one sheet without double-remapping
/// chained or swapped targets (`A -> B` and `B -> A` in the same Apply).
pub(super) fn plan_remap_sheet_lib_links(
    sheet: &Sexpr,
    mappings: &BTreeMap<String, String>,
    library: &BTreeMap<String, Result<Sexpr, String>>,
    reset_other_fields: bool,
    numbers: &mut Numbers,
    project: &str,
) -> Result<Renewed, String> {
    // Snapshot original symbol UUIDs per old_lib_id before any mutation so swaps/chains are exact.
    let mut targets_by_old: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for sym in sheet.all("symbol") {
        let old_id = word(sym, "lib_id");
        if mappings.contains_key(&old_id) {
            let u = word(sym, "uuid");
            if !u.is_empty() {
                targets_by_old.entry(old_id).or_default().insert(u);
            }
        }
    }
    if targets_by_old.is_empty() {
        return Ok(Renewed::default());
    }

    // Build Renewal matching `dialog_edit_symbols_libid.cpp:768-776` & `sch_symbol.cpp:2596-2655`:
    // when "Update symbol fields from new library" is checked, replace non-Reference field texts
    // and import missing library fields while preserving existing positions and styles.
    let mut how = Renewal::default();
    if reset_other_fields {
        how.text = true;
        for def in library.values().filter_map(|r| r.as_ref().ok()) {
            for p in renew::given(def) {
                let name = renew::name_of(p);
                if name != "Reference" {
                    how.fields.insert(name);
                }
            }
        }
    }

    let mut working = sheet.clone();
    let mut final_symbols: BTreeMap<String, Sexpr> = BTreeMap::new();
    let mut final_defs: BTreeMap<String, Sexpr> = BTreeMap::new();
    let mut parts = Vec::new();

    for (old_id, uuids) in &targets_by_old {
        let new_id = &mappings[old_id];
        // Apply Value proxy BEFORE `renew::renew` (`dialog_edit_symbols_libid.cpp:760-776`) so
        // checked "Update symbol fields from new library" can replace it with the new library's
        // own Value even if that library Value happens to equal the old item name.
        for sym in working
            .items_mut()
            .iter_mut()
            .filter(|n| n.key() == "symbol" && uuids.contains(&word(n, "uuid")))
        {
            update_value_proxy(sym, old_id, new_id);
        }
        let step = renew::renew(
            &working,
            &|s| uuids.contains(&word(s, "uuid")),
            Some(new_id.as_str()),
            library,
            &how,
            numbers,
            project,
        );
        if let Some((why, syms)) = step.left.iter().next() {
            let names: Vec<&str> = syms.iter().take(3).map(String::as_str).collect();
            return Err(format!(
                "Cannot remap {} to '{new_id}': {why}",
                names.join(", ")
            ));
        }
        parts.extend(step.parts);
        for item in step.items {
            if item.get("lib_id").is_some() {
                // Placed symbol.
                let u = word(&item, "uuid");
                // Update working copy in place so later mappings see the new state.
                if let Some(slot) = working
                    .items_mut()
                    .iter_mut()
                    .find(|n| n.key() == "symbol" && word(n, "uuid") == u)
                {
                    *slot = item.clone();
                }
                final_symbols.insert(u, item);
            } else if item.key() == "symbol" {
                // Library symbol definition.
                let def_name = item.arg(0);
                if let Some(lib_syms) = working.get_mut("lib_symbols") {
                    if let Some(slot) = lib_syms
                        .items_mut()
                        .iter_mut()
                        .find(|n| n.key() == "symbol" && n.arg(0) == def_name)
                    {
                        *slot = item.clone();
                    } else {
                        lib_syms.items_mut().push(item.clone());
                    }
                }
                final_defs.insert(def_name, item);
            }
        }
    }

    let mut items: Vec<Sexpr> = final_symbols.into_values().collect();
    items.extend(final_defs.into_values());

    // Compute orphaned lib_symbols definitions no longer referenced on `working`:
    // include direct placements, variant `symbol_override`s, and transitive `(extends ...)`
    // parents (matching `renew.rs:447` with qualified-first namespace resolution).
    let mut seeds: Vec<(String, Option<String>)> = Vec::new();
    for sym in working.all("symbol") {
        let lib_name = word(sym, "lib_name");
        let lib_id = word(sym, "lib_id");
        let key = if !lib_name.is_empty() {
            lib_name
        } else {
            lib_id.clone()
        };
        if !key.is_empty() {
            let ns = key
                .split_once(':')
                .or_else(|| lib_id.split_once(':'))
                .map(|(l, _)| l.to_owned());
            seeds.push((key, ns));
        }
        if let Some(inst) = sym.get("instances") {
            for proj in inst.all("project") {
                for p in proj.all("path") {
                    for v in p.all("variant") {
                        let ov = word(v, "symbol_override");
                        if !ov.is_empty() {
                            let ns = ov.split_once(':').map(|(l, _)| l.to_owned());
                            seeds.push((ov, ns));
                        }
                    }
                }
            }
        }
    }
    let defs_by_name: HashMap<String, &Sexpr> = working
        .get("lib_symbols")
        .into_iter()
        .flat_map(|l| l.all("symbol"))
        .map(|d| (d.arg(0), d))
        .collect();
    let mut referenced = BTreeSet::new();
    let mut stack = seeds;
    while let Some((cur, fallback_ns)) = stack.pop() {
        if !referenced.insert(cur.clone()) {
            continue;
        }
        let Some(&def) = defs_by_name.get(&cur) else {
            continue;
        };
        let ext = word(def, "extends");
        if ext.is_empty() {
            continue;
        }
        let next = if ext.contains(':') {
            ext
        } else if let Some(prefix) = cur
            .split_once(':')
            .map(|(l, _)| l)
            .or(fallback_ns.as_deref())
        {
            let qualified = format!("{prefix}:{ext}");
            if defs_by_name.contains_key(&qualified) {
                qualified
            } else {
                ext
            }
        } else {
            ext
        };
        let next_ns = next
            .split_once(':')
            .map(|(l, _)| l.to_owned())
            .or(fallback_ns);
        stack.push((next, next_ns));
    }
    let spare: Vec<String> = sheet
        .get("lib_symbols")
        .into_iter()
        .flat_map(|l| l.all("symbol"))
        .map(|d| d.arg(0))
        .filter(|name| {
            !name.is_empty() && !referenced.contains(name) && !final_defs_contains(&items, name)
        })
        .collect();

    Ok(Renewed {
        items,
        parts,
        spare,
        left: BTreeMap::new(),
    })
}

fn final_defs_contains(items: &[Sexpr], name: &str) -> bool {
    items
        .iter()
        .any(|n| n.key() == "symbol" && n.get("lib_id").is_none() && n.arg(0) == name)
}

#[derive(Clone, Debug, Default)]
pub(super) struct EditLibLinksForm {
    pub files: Vec<(PathBuf, Sexpr)>,
    pub groups: Vec<LibLinkGroup>,
    pub project: String,
    pub variant_root: Option<PathBuf>,
}

impl Form {
    pub(super) fn lay_out_edit_lib_links(&mut self, data: EditLibLinksForm) {
        self.tick(UPDATE_FIELDS_FROM_LIB, false);
        for g in &data.groups {
            self.text(
                &format!("{} ({})", g.current_lib_id, g.refs_summary),
                g.current_lib_id.clone(),
            );
        }
        self.edit_lib_links = data;
        self.active = if self.fields.len() > 1 { 1 } else { 0 };
    }

    fn edit_lib_links_reset_fields(&self) -> bool {
        matches!(self.fields.first().map(|f| &f.value), Some(Value::Tick(true)))
    }

    fn parsed_lib_link_mappings(&self) -> Result<BTreeMap<String, String>, String> {
        let mut out = BTreeMap::new();
        for (i, g) in self.edit_lib_links.groups.iter().enumerate() {
            let raw = match self.fields.get(1 + i).map(|f| &f.value) {
                Some(Value::Text(tb)) => tb.text.as_str(),
                _ => return Err(format!("Row {} field missing.", i + 1)),
            };
            if raw.trim().is_empty() || raw == g.current_lib_id {
                continue;
            }
            let next = validate_lib_id(raw)?;
            if next != g.current_lib_id {
                out.insert(g.current_lib_id.clone(), next);
            }
        }
        Ok(out)
    }

    pub(super) fn edit_lib_links_said(&self) -> Result<String, String> {
        let mappings = self.parsed_lib_link_mappings()?;
        if mappings.is_empty() {
            return Ok("No symbol library links changed".into());
        }
        let syms: usize = self
            .edit_lib_links
            .groups
            .iter()
            .filter(|g| mappings.contains_key(&g.current_lib_id))
            .map(|g| g.symbol_count)
            .sum();
        Ok(format!(
            "Will remap {} ({} link{})",
            counted(syms, "symbol"),
            mappings.len(),
            if mappings.len() == 1 { "" } else { "s" }
        ))
    }
}

impl KicadBloodPane {
    fn ensure_default_variant_for_lib_links(
        &self,
        variant_root: Option<&Path>,
        doc_handle: u64,
    ) -> Result<(), String> {
        let active = match variant_root {
            Some(root) => crate::engine::agents::current_variant_for_path(root, 1)?,
            None => crate::engine::agents::current_variant(doc_handle, 1)?,
        };
        if active.as_deref().is_some_and(|v| !v.is_empty()) {
            return Err(
                "Bulk Edit Symbol Library Links is not available when a design variant is active. Switch to the default variant first."
                    .into(),
            );
        }
        Ok(())
    }

    pub(in crate::editors::pane) fn open_edit_lib_links(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Edit Symbol Library Links is only available on schematics.".into());
        }
        let _turn = crate::engine::person_turn();
        let variant_root = self.hierarchy.tree.as_ref().map(|t| t.root_file.clone());
        let project = variant_root
            .as_ref()
            .and_then(|p| p.file_stem())
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let doc_handle = sheet.doc.handle();
        let (path, revision) = (sheet.doc.path().to_owned(), sheet.doc.revision());
        self.ensure_default_variant_for_lib_links(variant_root.as_deref(), doc_handle)?;

        let files = self.sheets_now()?;
        let groups = collect_lib_link_groups(&files, &project);
        if groups.is_empty() {
            return Err("This schematic has no placed symbols.".into());
        }
        let mut form = Form::new(Kind::EditLibLinks, path, revision);
        form.lay_out_edit_lib_links(EditLibLinksForm {
            files,
            groups,
            project,
            variant_root,
        });
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_edit_lib_links(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let mappings = form.parsed_lib_link_mappings()?;
        let reset_fields = form.edit_lib_links_reset_fields();
        let data = form.edit_lib_links.clone();
        let path = form.path.clone();

        let sheet = self.sheet()?;
        if sheet.doc.path() != path {
            return Err("Another schematic is open now. Close this and open it again.".into());
        }
        let doc_handle = sheet.doc.handle();
        self.ensure_default_variant_for_lib_links(data.variant_root.as_deref(), doc_handle)?;

        if mappings.is_empty() {
            self.message = Some("No symbol library links changed".into());
            return Ok(());
        }

        let files = self.sheets_now()?;
        if files != data.files {
            return Err(
                "The schematic changed while Edit Symbol Library Links was open. Close and reopen it."
                    .into(),
            );
        }

        // Resolve libraries from the owning project's root folder (`dialog_edit_symbols_libid.cpp:734`
        // uses `Prj()`), not an external child sheet's folder.
        let project_root = data.variant_root.as_deref().unwrap_or(&path);
        let folder = project_root.parent().unwrap_or(Path::new(".")).to_owned();
        let target_ids: BTreeSet<&str> = mappings.values().map(String::as_str).collect();
        let library = crate::engine::library_symbols(&folder, target_ids.iter().copied());
        for id in &target_ids {
            match library.get(*id) {
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(format!("Could not load symbol '{id}': {e}")),
                None => return Err(format!("Symbol '{id}' was not found in any library.")),
            }
        }

        let taken: BTreeSet<String> = files
            .iter()
            .flat_map(|(_, t)| t.all("symbol"))
            .flat_map(|s| renew::numbers_of(s, &data.project))
            .collect();
        let mut numbers = Numbers {
            taken,
            ..Default::default()
        };

        let mut edits: HashMap<PathBuf, Renewed> = HashMap::new();
        let mut total_symbols = 0usize;
        for (file, tree) in &files {
            let renewed = plan_remap_sheet_lib_links(
                tree,
                &mappings,
                &library,
                reset_fields,
                &mut numbers,
                &data.project,
            )?;
            if !renewed.items.is_empty() {
                total_symbols += renewed.parts.len();
                edits.insert(file.clone(), renewed);
            }
        }
        if edits.is_empty() {
            self.message = Some("No symbol library links changed".into());
            return Ok(());
        }

        let names: Vec<PathBuf> = files
            .into_iter()
            .map(|(p, _)| p)
            .filter(|p| edits.contains_key(p))
            .collect();
        let sheet_count = names.len();
        self.on_sheets(&names, |file, doc| {
            doc.rewrite_without(
                "Edit Symbol Library Links",
                &edits[file].items,
                &edits[file].spare,
            )
        })?;
        self.message = Some(format!(
            "Remapped {} on {}",
            counted(total_symbols, "symbol"),
            counted(sheet_count, "sheet")
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;
    use core::prelude::v1::test;

    #[test]
    fn swaps_two_lib_ids_without_double_remapping_and_updates_value_proxy() {
        let sheet = sexpr::parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
                        (symbol "R_1_1" (pin passive line (at 0 0 0) (length 1) (name "~") (number "1"))))
                    (symbol "Device:R_Small" (property "Reference" "R") (property "Value" "R_Small")
                        (symbol "R_Small_1_1" (pin passive line (at 0 0 0) (length 1) (name "~") (number "1")))))
                (symbol (lib_id "Device:R") (at 0 0 0) (unit 1) (uuid "u1")
                    (property "Reference" "R1" (at 0 0 0))
                    (property "Value" "R" (at 0 0 0))
                    (pin "1" (uuid "p1")))
                (symbol (lib_id "Device:R") (at 5 0 0) (unit 1) (uuid "u2")
                    (property "Reference" "R2" (at 5 0 0))
                    (property "Value" "10k" (at 5 0 0))
                    (pin "1" (uuid "p2")))
                (symbol (lib_id "Device:R_Small") (at 10 0 0) (unit 1) (uuid "u3")
                    (property "Reference" "R3" (at 10 0 0))
                    (property "Value" "R_Small" (at 10 0 0))
                    (pin "1" (uuid "p3"))))"#,
        )
        .unwrap();

        let def_r = sheet.at(&["lib_symbols"]).unwrap().all("symbol").nth(0).unwrap().clone();
        let def_rs = sheet.at(&["lib_symbols"]).unwrap().all("symbol").nth(1).unwrap().clone();
        let mut library = BTreeMap::new();
        library.insert("Device:R".into(), Ok(def_r));
        library.insert("Device:R_Small".into(), Ok(def_rs));

        // Simultaneous swap: Device:R <-> Device:R_Small.
        let mut mappings = BTreeMap::new();
        mappings.insert("Device:R".into(), "Device:R_Small".into());
        mappings.insert("Device:R_Small".into(), "Device:R".into());

        let mut numbers = Numbers::default();
        let res = plan_remap_sheet_lib_links(&sheet, &mappings, &library, false, &mut numbers, "p")
            .unwrap();
        let by_uuid: HashMap<String, &Sexpr> = res
            .items
            .iter()
            .filter(|n| n.get("lib_id").is_some())
            .map(|n| (word(n, "uuid"), n))
            .collect();
        assert_eq!(by_uuid.len(), 3);
        assert_eq!(word(by_uuid["u1"], "lib_id"), "Device:R_Small");
        assert_eq!(
            by_uuid["u1"].all("property").find(|p| p.arg(0) == "Value").unwrap().arg(1),
            "R_Small"
        );
        assert_eq!(word(by_uuid["u2"], "lib_id"), "Device:R_Small");
        assert_eq!(
            by_uuid["u2"].all("property").find(|p| p.arg(0) == "Value").unwrap().arg(1),
            "10k"
        );
        assert_eq!(word(by_uuid["u3"], "lib_id"), "Device:R");
        assert_eq!(
            by_uuid["u3"].all("property").find(|p| p.arg(0) == "Value").unwrap().arg(1),
            "R"
        );
    }

    #[test]
    fn validates_lib_id_format_and_refuses_too_few_units() {
        assert!(validate_lib_id("NoColon").is_err());
        assert!(validate_lib_id(":Sym").is_err());
        assert!(validate_lib_id("Lib:").is_err());
        assert_eq!(validate_lib_id(" Device:R ").unwrap(), "Device:R");

        let sheet = sexpr::parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "Amp:Dual"
                        (symbol "Dual_1_1")
                        (symbol "Dual_2_1")))
                (symbol (lib_id "Amp:Dual") (at 0 0 0) (unit 2) (uuid "u1")
                    (property "Reference" "U1" (at 0 0 0))
                    (property "Value" "Dual" (at 0 0 0))))"#,
        )
        .unwrap();
        let single = sexpr::parse(r#"(symbol "Amp:Single" (symbol "Single_1_1"))"#).unwrap();
        let mut library = BTreeMap::new();
        library.insert("Amp:Single".into(), Ok(single));
        let mut mappings = BTreeMap::new();
        mappings.insert("Amp:Dual".into(), "Amp:Single".into());

        let mut numbers = Numbers::default();
        assert!(
            plan_remap_sheet_lib_links(&sheet, &mappings, &library, false, &mut numbers, "p")
                .is_err()
        );
    }

    #[test]
    fn update_fields_replaces_texts_and_imports_missing_fields_keeping_positions() {
        let sheet = sexpr::parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
                        (symbol "R_1_1" (pin passive line (at 0 0 0) (length 1) (name "~") (number "1")))))
                (symbol (lib_id "Device:R") (at 0 0 0) (unit 1) (uuid "u1")
                    (property "Reference" "R1" (at 0 0 0))
                    (property "Value" "10k" (at 12 34 0))
                    (property "Footprint" "Custom:FP" (at 5 6 0))
                    (pin "1" (uuid "p1"))))"#,
        )
        .unwrap();
        let new_def = sexpr::parse(
            r#"(symbol "Device:R_New"
                (property "Reference" "R" (at 0 0 0))
                (property "Value" "R_New" (at 0 0 0))
                (property "Footprint" "Lib:0603" (at 0 0 0))
                (property "Vendor" "Acme" (at 0 0 0))
                (symbol "R_New_1_1" (pin passive line (at 0 0 0) (length 1) (name "~") (number "1"))))"#,
        )
        .unwrap();
        let mut library = BTreeMap::new();
        library.insert("Device:R_New".into(), Ok(new_def));
        let mut mappings = BTreeMap::new();
        mappings.insert("Device:R".into(), "Device:R_New".into());

        // With update_fields = true: Value/Footprint texts update, Vendor is imported, moved Value (12, 34) keeps its position.
        let mut numbers = Numbers::default();
        let res = plan_remap_sheet_lib_links(&sheet, &mappings, &library, true, &mut numbers, "p")
            .unwrap();
        let sym = res.items.iter().find(|n| n.get("lib_id").is_some()).unwrap();
        let prop = |name: &str| sym.all("property").find(|p| p.arg(0) == name).unwrap();
        assert_eq!(prop("Value").arg(1), "R_New");
        assert_eq!(prop("Value").xy("at"), Some([12.0, 34.0]));
        assert_eq!(prop("Footprint").arg(1), "Lib:0603");
        assert_eq!(prop("Vendor").arg(1), "Acme");

        // Blank text row skips remapping.
        let mut form = Form::new(Kind::EditLibLinks, PathBuf::from("a.kicad_sch"), 1);
        form.lay_out_edit_lib_links(EditLibLinksForm {
            files: vec![],
            groups: vec![LibLinkGroup {
                current_lib_id: "Device:R".into(),
                symbol_count: 1,
                refs_summary: "R1".into(),
            }],
            project: "p".into(),
            variant_root: None,
        });
        if let Value::Text(tb) = &mut form.fields[1].value {
            tb.text.clear();
        }
        assert!(form.parsed_lib_link_mappings().unwrap().is_empty());
    }

    #[test]
    fn spare_preserves_transitive_extends_parents_and_variant_symbol_overrides() {
        let sheet = sexpr::parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
                        (symbol "R_1_1"))
                    (symbol "Lib:Base" (property "Reference" "U") (property "Value" "Base")
                        (symbol "Base_1_1"))
                    (symbol "Lib:Derived" (extends "Base"))
                    (symbol "Lib:VarAlt" (property "Reference" "U") (property "Value" "VarAlt")
                        (symbol "VarAlt_1_1")))
                (symbol (lib_id "Device:R") (at 0 0 0) (unit 1) (uuid "u-r")
                    (property "Reference" "R1" (at 0 0 0))
                    (property "Value" "R" (at 0 0 0)))
                (symbol (lib_id "Lib:Derived") (at 10 0 0) (unit 1) (uuid "u-d")
                    (property "Reference" "U1" (at 10 0 0))
                    (property "Value" "Derived" (at 10 0 0))
                    (instances (project "p" (path "/" (reference "U1") (unit 1)
                        (variant (name "Prod") (symbol_override "Lib:VarAlt")))))))"#,
        )
        .unwrap();
        let new_r = sexpr::parse(
            r#"(symbol "Device:R_New" (property "Reference" "R") (property "Value" "R_New")
                (symbol "R_New_1_1"))"#,
        )
        .unwrap();
        let mut library = BTreeMap::new();
        library.insert("Device:R_New".into(), Ok(new_r));
        let mut mappings = BTreeMap::new();
        mappings.insert("Device:R".into(), "Device:R_New".into());

        let mut numbers = Numbers::default();
        let res = plan_remap_sheet_lib_links(&sheet, &mappings, &library, false, &mut numbers, "p")
            .unwrap();
        // Device:R is orphaned and pruned; Lib:Base (via Derived's extends) and Lib:VarAlt
        // (via variant symbol_override) MUST NOT appear in `spare`!
        assert_eq!(res.spare, vec!["Device:R"]);
    }

    #[test]
    fn duplicate_pin_multiplicities_preserve_saved_order_and_update_fields_keeps_lib_value() {
        // 1. Duplicate pin numbers: 1/A, 1/B, 2/C -> (a) 1,1,3 preserves A & B + fresh 3;
        //    (b) 1,2 keeps A & C; (c) 1,1,1,2 keeps A & B + fresh 1 + C.
        let sheet = sexpr::parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "Lib:Old" (property "Reference" "U") (property "Value" "Old")
                        (symbol "Old_1_1"
                            (pin passive line (at 0 0 0) (length 1) (name "P1A") (number "1"))
                            (pin passive line (at 0 2 0) (length 1) (name "P1B") (number "1"))
                            (pin passive line (at 0 4 0) (length 1) (name "P2") (number "2")))))
                (symbol (lib_id "Lib:Old") (at 0 0 0) (unit 1) (uuid "u1")
                    (property "Reference" "U1" (at 0 0 0))
                    (property "Value" "Old" (at 0 0 0))
                    (pin "1" (uuid "A"))
                    (pin "1" (uuid "B"))
                    (pin "2" (uuid "C"))))"#,
        )
        .unwrap();

        let make_def = |name: &str, val: &str, nums: &[&str]| {
            let pins: String = nums
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    format!(
                        r#"(pin passive line (at 0 {} 0) (length 1) (name "P{i}") (number "{n}"))"#,
                        i * 2
                    )
                })
                .collect();
            sexpr::parse(&format!(
                r#"(symbol "{name}" (property "Reference" "U") (property "Value" "{val}")
                    (symbol "S_1_1" {pins}))"#
            ))
            .unwrap()
        };

        let pin_pairs = |res: &Renewed| -> Vec<(String, String)> {
            let sym = res.items.iter().find(|n| n.get("lib_id").is_some()).unwrap();
            sym.all("pin").map(|p| (p.arg(0), word(p, "uuid"))).collect()
        };

        // (a) 1/A,1/B,2/C -> 3,1,1: reserves exact 1/A and 1/B first, then reuses unmatched 2/C as 3/C!
        let mut lib_a = BTreeMap::new();
        lib_a.insert("Lib:T1".into(), Ok(make_def("Lib:T1", "T1", &["3", "1", "1"])));
        let map_a: BTreeMap<String, String> = [("Lib:Old".into(), "Lib:T1".into())].into();
        let res_a = plan_remap_sheet_lib_links(&sheet, &map_a, &lib_a, false, &mut Numbers::default(), "p").unwrap();
        assert_eq!(
            pin_pairs(&res_a),
            vec![
                ("3".into(), "C".into()),
                ("1".into(), "A".into()),
                ("1".into(), "B".into()),
            ]
        );

        // (d) DeMorgan body styles: common _0_0 + active _1_1 + inactive _1_2 must NOT double pins!
        let demorgan_def = sexpr::parse(
            r#"(symbol "Lib:DM" (property "Reference" "U") (property "Value" "DM")
                (symbol "DM_0_0" (pin passive line (at 0 0 0) (length 1) (name "COM") (number "0")))
                (symbol "DM_1_1" (pin passive line (at 0 2 0) (length 1) (name "A") (number "1")))
                (symbol "DM_1_2" (pin passive line (at 0 2 0) (length 1) (name "A_ALT") (number "1"))))"#,
        )
        .unwrap();
        let mut lib_dm = BTreeMap::new();
        lib_dm.insert("Lib:DM".into(), Ok(demorgan_def));
        let map_dm: BTreeMap<String, String> = [("Lib:Old".into(), "Lib:DM".into())].into();
        let res_dm = plan_remap_sheet_lib_links(&sheet, &map_dm, &lib_dm, false, &mut Numbers::default(), "p").unwrap();
        let pdm = pin_pairs(&res_dm);
        assert_eq!(pdm.len(), 2);
        assert_eq!(pdm[0].0, "0");
        assert_eq!(pdm[1], ("1".into(), "A".into()));

        // (b) 1,1,2 -> 1,2: keeps 1/A and 2/C, drops extra 1/B.
        let mut lib_b = BTreeMap::new();
        lib_b.insert("Lib:T2".into(), Ok(make_def("Lib:T2", "T2", &["1", "2"])));
        let map_b: BTreeMap<String, String> = [("Lib:Old".into(), "Lib:T2".into())].into();
        let res_b = plan_remap_sheet_lib_links(&sheet, &map_b, &lib_b, false, &mut Numbers::default(), "p").unwrap();
        assert_eq!(
            pin_pairs(&res_b),
            vec![("1".into(), "A".into()), ("2".into(), "C".into())]
        );

        // (c) 1,1,2 -> 1,1,1,2: keeps 1/A, 1/B, fresh 1, and 2/C.
        let mut lib_c = BTreeMap::new();
        lib_c.insert("Lib:T3".into(), Ok(make_def("Lib:T3", "T3", &["1", "1", "1", "2"])));
        let map_c: BTreeMap<String, String> = [("Lib:Old".into(), "Lib:T3".into())].into();
        let res_c = plan_remap_sheet_lib_links(&sheet, &map_c, &lib_c, false, &mut Numbers::default(), "p").unwrap();
        let pc = pin_pairs(&res_c);
        assert_eq!(pc.len(), 4);
        assert_eq!(pc[0], ("1".into(), "A".into()));
        assert_eq!(pc[1], ("1".into(), "B".into()));
        assert_eq!(pc[2].0, "1");
        assert_ne!(pc[2].1, "A");
        assert_ne!(pc[2].1, "B");
        assert_eq!(pc[3], ("2".into(), "C".into()));

        // 2. Checked "Update symbol fields from new library": Lib:Old -> Lib:New whose library
        //    Value is "Old" must keep "Old" (proxy runs before UpdateFields, not after).
        let mut lib_v = BTreeMap::new();
        lib_v.insert("Lib:New".into(), Ok(make_def("Lib:New", "Old", &["1", "1", "2"])));
        let map_v: BTreeMap<String, String> = [("Lib:Old".into(), "Lib:New".into())].into();
        let res_v = plan_remap_sheet_lib_links(&sheet, &map_v, &lib_v, true, &mut Numbers::default(), "p").unwrap();
        let sym_v = res_v.items.iter().find(|n| n.get("lib_id").is_some()).unwrap();
        assert_eq!(
            sym_v.all("property").find(|p| p.arg(0) == "Value").unwrap().arg(1),
            "Old"
        );
    }
}
