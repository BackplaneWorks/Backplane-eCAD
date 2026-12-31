//! Board Legacy BOM (`pcbnew.EditorControl.generateBOMLegacy`, matching KiCad's
//! `build_BOM_from_board.cpp` byte-for-byte) plus board & library fields table read/write helpers
//! for `pcbnew.EditorControl.editFootprintFields`, `pcbnew.EditorControl.generateBOM`,
//! `eeschema.SymbolLibraryControl.showLibraryFieldsTable`,
//! `eeschema.SymbolLibraryControl.showRelatedLibraryFieldsTable`, and
//! `pcbnew.ModuleEditor.showLibraryFootprintFieldsTable`.
use super::*;
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};
use std::collections::HashMap;

/// KiCad's `StrNumCmp(lhs, rhs, CMP_T::IGNORE_CASE)` natural case-insensitive comparison.
pub(crate) fn str_num_cmp_ci(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ia = a.chars().peekable();
    let mut ib = b.chars().peekable();
    loop {
        match (ia.peek(), ib.peek()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(&ca), Some(&cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(&c) = ia.peek() {
                    if c.is_ascii_digit() {
                        na.push(c);
                        ia.next();
                    } else {
                        break;
                    }
                }
                let mut nb = String::new();
                while let Some(&c) = ib.peek() {
                    if c.is_ascii_digit() {
                        nb.push(c);
                        ib.next();
                    } else {
                        break;
                    }
                }
                let va = na.trim_start_matches('0');
                let vb = nb.trim_start_matches('0');
                let ord = va.len().cmp(&vb.len()).then_with(|| va.cmp(vb));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            (Some(_), Some(_)) => {
                let ca = ia.next().unwrap().to_uppercase();
                let cb = ib.next().unwrap().to_uppercase();
                let ord = ca.cmp(cb);
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn expand_text_vars(s: &str, vars: &HashMap<String, String>) -> String {
    if vars.is_empty() || !s.contains("${") {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let key = &after[..end];
            if let Some(val) = vars.get(key) {
                out.push_str(val);
            } else {
                out.push_str(&rest[start..start + 2 + end + 1]);
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            return out;
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn fp_prop(fp: &Sexpr, name: &str) -> String {
    if let Some(p) = fp.all("property").find(|p| {
        !matches!(p.items().get(1), Some(Sexpr::Atom(tok)) if tok == "private")
            && p.arg(0) == name
    }) {
        return p.arg(1);
    }
    let legacy_kind = match name {
        "Reference" => Some("reference"),
        "Value" => Some("value"),
        _ => None,
    };
    if let Some(kind) = legacy_kind {
        if let Some(t) = fp.all("fp_text").find(|t| t.arg(0) == kind) {
            return t.arg(1);
        }
    }
    if name == "Description" {
        if let Some(d) = fp.get("descr") {
            return d.arg(0);
        }
    }
    String::new()
}

pub(crate) fn fp_has_attr(fp: &Sexpr, flag: &str) -> bool {
    if fp
        .get("attr")
        .is_some_and(|a| a.items().iter().skip(1).any(|x| x.text() == flag))
    {
        return true;
    }
    fp.get(flag).is_some_and(|n| n.arg(0) == "yes")
}

/// Generate KiCad's legacy board BOM CSV matching `pcbnew/build_BOM_from_board.cpp` byte-for-byte.
pub(crate) fn generate_bom_legacy_csv(
    board: &Sexpr,
    text_vars: &HashMap<String, String>,
) -> Result<String, String> {
    let fps: Vec<&Sexpr> = board.all("footprint").collect();
    if fps.is_empty() {
        return Err("Cannot export BOM: there are no footprints on the PCB.".into());
    }

    struct Entry {
        refs: Vec<String>,
        val: String,
        fpid: String,
        count: usize,
    }

    let mut entries: Vec<Entry> = Vec::new();
    for fp in fps {
        if fp_has_attr(fp, "exclude_from_bom") {
            continue;
        }
        let raw_val = fp_prop(fp, "Value");
        let resolved_val = expand_text_vars(&raw_val, text_vars);
        let resolved_ref = expand_text_vars(&fp_prop(fp, "Reference"), text_vars);
        let fpid = fp.arg(0);

        if let Some(existing) = entries
            .iter_mut()
            .find(|e| e.val == raw_val && e.fpid == fpid)
        {
            existing.refs.push(resolved_ref);
            existing.count += 1;
        } else {
            entries.push(Entry {
                refs: vec![resolved_ref],
                val: resolved_val,
                fpid,
                count: 1,
            });
        }
    }

    for entry in &mut entries {
        entry.refs.sort_by(|a, b| str_num_cmp_ci(a, b));
    }
    entries.sort_by(|a, b| str_num_cmp_ci(&a.refs[0], &b.refs[0]));

    let mut out = String::from(
        "\"Id\";\"Designator\";\"Footprint\";\"Quantity\";\"Designation\";\"Supplier and ref\";\n",
    );
    for (idx, entry) in entries.iter().enumerate() {
        let id = idx + 1;
        let refs = entry.refs.join(", ");
        let item_name = entry
            .fpid
            .rsplit_once(':')
            .map_or(entry.fpid.as_str(), |(_, item)| item);
        out.push_str(&format!(
            "{id};\"{refs}\";\"{item_name}\";{};\"{}\";;;\n",
            entry.count, entry.val
        ));
    }
    Ok(out)
}

/// Set or clear a footprint `(attr ...)` flag (e.g. `dnp`, `exclude_from_bom`,
/// `exclude_from_pos_files`, `board_only`, `exclude_from_sim`) while preserving mounting type
/// (`smd`, `through_hole`, `virtual`, `allow_missing_courtyard`, `allow_soldermask_bridges`).
pub(crate) fn set_fp_attr_flag(fp: &mut Sexpr, flag: &str, enabled: bool) {
    // Also remove any KiCad 10 standalone boolean form if present when clearing.
    if !enabled {
        fp.items_mut().retain(|c| c.key() != flag);
    }
    if let Some(attr) = fp.get_mut("attr") {
        let items = attr.items_mut();
        let has = items.iter().skip(1).any(|x| x.text() == flag);
        if enabled && !has {
            items.push(atom(flag));
        } else if !enabled && has {
            let mut i = 1;
            while i < items.len() {
                if items[i].text() == flag {
                    items.remove(i);
                } else {
                    i += 1;
                }
            }
        }
        if items.len() == 1 {
            fp.items_mut().retain(|c| c.key() != "attr");
        }
    } else if enabled {
        let insert_at = fp
            .items()
            .iter()
            .rposition(|c| c.key() == "property")
            .map_or(fp.items().len(), |i| i + 1);
        fp.items_mut().insert(insert_at, list("attr", [atom(flag)]));
    }
}

/// Map a `symbol_fields` mark column name to the corresponding KiCad footprint `(attr ...)` token.
pub(crate) fn fp_attr_for_mark(col: &str) -> Option<&'static str> {
    match col {
        "${DNP}" => Some("dnp"),
        "${EXCLUDE_FROM_BOM}" => Some("exclude_from_bom"),
        "${EXCLUDE_FROM_POS_FILES}" => Some("exclude_from_pos_files"),
        "${EXCLUDE_FROM_BOARD}" => Some("board_only"),
        "${EXCLUDE_FROM_SIM}" => Some("exclude_from_sim"),
        _ => None,
    }
}

/// Apply one edited field value onto a board or library `(footprint ...)` S-expression.
pub(crate) fn write_footprint_field(fp: &mut Sexpr, name: &str, text: &str) {
    if let Some(attr_flag) = fp_attr_for_mark(name) {
        set_fp_attr_flag(fp, attr_flag, !text.is_empty());
        return;
    }
    if name == "Keywords" {
        if let Some(tags) = fp.get_mut("tags") {
            if text.is_empty() {
                fp.items_mut().retain(|c| c.key() != "tags");
            } else if tags.items().len() >= 2 {
                tags.items_mut()[1] = quote(text);
            }
        } else if !text.is_empty() {
            let at = fp
                .items()
                .iter()
                .position(|c| c.key() == "property")
                .unwrap_or(fp.items().len());
            fp.items_mut().insert(at, list("tags", [quote(text)]));
        }
        return;
    }
    if name == "Description" {
        if let Some(descr) = fp.get_mut("descr") {
            if text.is_empty() {
                fp.items_mut().retain(|c| c.key() != "descr");
            } else if descr.items().len() >= 2 {
                descr.items_mut()[1] = quote(text);
            }
        }
    }
    if let Some(p) = fp.items_mut().iter_mut().find(|n| {
        n.key() == "property"
            && !matches!(n.items().get(1), Some(Sexpr::Atom(tok)) if tok == "private")
            && n.arg(0) == name
    }) {
        if let Some(val) = p.items_mut().get_mut(2) {
            *val = quote(text);
        }
        return;
    }
    // Legacy fp_text fallback for Reference / Value.
    let legacy_kind = match name {
        "Reference" => Some("reference"),
        "Value" => Some("value"),
        _ => None,
    };
    if let Some(kind) = legacy_kind {
        if let Some(t) = fp
            .items_mut()
            .iter_mut()
            .find(|n| n.key() == "fp_text" && n.arg(0) == kind)
        {
            if let Some(val) = t.items_mut().get_mut(2) {
                *val = quote(text);
            }
            return;
        }
    }
    if text.is_empty() {
        return;
    }
    // Add a new hidden property on F.Fab, matching KiCad's footprint field convention.
    let prop = list(
        "property",
        [
            quote(name),
            quote(text),
            list("at", [sexpr::num(0.0), sexpr::num(0.0), sexpr::num(0.0)]),
            list("layer", [quote("F.Fab")]),
            list("hide", [atom("yes")]),
            list("uuid", [crate::editors::library::uuid()]),
            list(
                "effects",
                [list("font", [list("size", [sexpr::num(1.0), sexpr::num(1.0)]), list("thickness", [sexpr::num(0.15)])])],
            ),
        ],
    );
    let end = fp
        .items()
        .iter()
        .rposition(|n| n.key() == "property")
        .map_or(fp.items().len(), |i| i + 1);
    fp.items_mut().insert(end, prop);
}

pub(crate) fn rename_footprint_field(fp: &mut Sexpr, was: &str, name: &str) {
    if let Some(p) = fp.items_mut().iter_mut().find(|n| {
        n.key() == "property"
            && !matches!(n.items().get(1), Some(Sexpr::Atom(tok)) if tok == "private")
            && n.arg(0) == was
    }) {
        if p.items().len() >= 2 {
            p.items_mut()[1] = quote(name);
        }
    }
}

/// Apply one edited field value onto a library `(symbol ...)` S-expression, skipping private
/// properties and mapping `Keywords` -> `ki_keywords`, `Footprint Filters` -> `ki_fp_filters`.
pub(crate) fn write_lib_symbol_field(sym: &mut Sexpr, name: &str, text: &str) {
    let prop_name = match name {
        "Ref Prefix" => "Reference",
        "Keywords" => "ki_keywords",
        "Footprint Filters" => "ki_fp_filters",
        other => other,
    };
    if let Some(m) = symbol_fields::mark_of(prop_name) {
        let value = list(m.key, [atom(if text.is_empty() { m.off } else { m.on })]);
        match sym.items().iter().position(|n| n.key() == m.key) {
            Some(i) => sym.items_mut()[i] = value,
            None => {
                let at = sym
                    .items()
                    .iter()
                    .position(|n| n.key() == "property")
                    .unwrap_or(sym.items().len());
                sym.items_mut().insert(at, value);
            }
        }
        return;
    }
    if let Some(p) = sym.items_mut().iter_mut().find(|n| {
        n.key() == "property"
            && !matches!(n.items().get(1), Some(Sexpr::Atom(tok)) if tok == "private")
            && n.arg(0) == prop_name
    }) {
        if let Some(val) = p.items_mut().get_mut(2) {
            *val = quote(text);
        }
        return;
    }
    if text.is_empty() {
        return;
    }
    let prop = list(
        "property",
        [
            quote(prop_name),
            quote(text),
            list("at", [sexpr::num(0.0), sexpr::num(0.0), sexpr::num(0.0)]),
            list(
                "effects",
                [
                    list("font", [list("size", [sexpr::num(1.27), sexpr::num(1.27)])]),
                    list("hide", [atom("yes")]),
                ],
            ),
        ],
    );
    let end = sym
        .items()
        .iter()
        .rposition(|n| n.key() == "property")
        .map_or(sym.items().len(), |i| i + 1);
    sym.items_mut().insert(end, prop);
}

pub(crate) fn rename_lib_symbol_field(sym: &mut Sexpr, was: &str, name: &str) {
    if let Some(p) = sym.items_mut().iter_mut().find(|n| {
        n.key() == "property"
            && !matches!(n.items().get(1), Some(Sexpr::Atom(tok)) if tok == "private")
            && n.arg(0) == was
    }) {
        if p.items().len() >= 2 {
            p.items_mut()[1] = quote(name);
        }
    }
}

impl KicadBloodPane {
    /// Export legacy semicolon-delimited board BOM CSV (`pcbnew.EditorControl.generateBOMLegacy`),
    /// matching KiCad's `build_BOM_from_board.cpp`.
    pub(super) fn export_bom_legacy(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Export BOM (Legacy) requires an open PCB document.".into());
        }
        let (board_path, board_text) = {
            let sheet = self.sheet()?;
            (sheet.doc.path().to_owned(), sheet.doc.text()?)
        };
        let board = sexpr::parse(&board_text).map_err(|e| e.to_string())?;
        let pro_path = board_path.with_extension("kicad_pro");
        let text_vars: HashMap<String, String> = std::fs::read(&pro_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v.get("text_variables")?.as_object().cloned())
            .map(|obj| {
                obj.into_iter()
                    .filter_map(|(k, v)| Some((k, v.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        let csv = generate_bom_legacy_csv(&board, &text_vars)?;
        let out_path = board_path.with_extension("csv");
        std::fs::write(&out_path, csv)
            .map_err(|e| format!("Failed to create file '{}': {e}", out_path.display()))?;
        self.message = Some(format!("Exported legacy BOM to {}", out_path.display()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn legacy_board_bom_matches_kicad_build_bom_from_board_bytes() {
        let board = sexpr::parse(
            r#"(kicad_pcb (version 20261031)
                (footprint "Resistor_SMD:R_0603" (layer "F.Cu") (uuid "u1")
                    (property "Reference" "R10") (property "Value" "10k"))
                (footprint "Resistor_SMD:R_0603" (layer "F.Cu") (uuid "u2")
                    (property "Reference" "R2") (property "Value" "10k"))
                (footprint "Resistor_SMD:R_0603" (layer "F.Cu") (uuid "u3")
                    (property "Reference" "R1") (property "Value" "10k"))
                (footprint "Capacitor_SMD:C_0603" (layer "F.Cu") (uuid "u4")
                    (property "Reference" "C1") (property "Value" "100nF"))
                (footprint "MountingHole:MH_3mm" (layer "F.Cu") (uuid "u5")
                    (property "Reference" "H1") (property "Value" "MH")
                    (attr smd exclude_from_bom))
            )"#,
        )
        .unwrap();

        let csv = generate_bom_legacy_csv(&board, &HashMap::new()).unwrap();
        let expected = concat!(
            "\"Id\";\"Designator\";\"Footprint\";\"Quantity\";\"Designation\";\"Supplier and ref\";\n",
            "1;\"C1\";\"C_0603\";1;\"100nF\";;;\n",
            "2;\"R1, R2, R10\";\"R_0603\";3;\"10k\";;;\n",
        );
        assert_eq!(csv, expected);
    }

    #[core::prelude::v1::test]
    fn legacy_board_bom_refuses_empty_board() {
        let board = sexpr::parse(r#"(kicad_pcb (version 20261031))"#).unwrap();
        let err = generate_bom_legacy_csv(&board, &HashMap::new()).unwrap_err();
        assert_eq!(err, "Cannot export BOM: there are no footprints on the PCB.");
    }

    #[core::prelude::v1::test]
    fn footprint_field_edits_preserve_mounting_attr_and_update_properties() {
        let mut fp = sexpr::parse(
            r#"(footprint "R:R_0603" (layer "F.Cu") (uuid "u1")
                (property "Reference" "R1")
                (property "Value" "10k")
                (attr smd)
            )"#,
        )
        .unwrap();
        write_footprint_field(&mut fp, "Value", "4.7k");
        write_footprint_field(&mut fp, "MPN", "RC0603FR-074K7L");
        write_footprint_field(&mut fp, "${EXCLUDE_FROM_BOM}", "Excluded from BOM");
        write_footprint_field(&mut fp, "${DNP}", "DNP");

        assert_eq!(fp_prop(&fp, "Value"), "4.7k");
        assert_eq!(fp_prop(&fp, "MPN"), "RC0603FR-074K7L");
        assert!(fp_has_attr(&fp, "smd"));
        assert!(fp_has_attr(&fp, "exclude_from_bom"));
        assert!(fp_has_attr(&fp, "dnp"));

        write_footprint_field(&mut fp, "${DNP}", "");
        assert!(!fp_has_attr(&fp, "dnp"));
        assert!(fp_has_attr(&fp, "smd"));
        assert!(fp_has_attr(&fp, "exclude_from_bom"));
    }

    #[core::prelude::v1::test]
    fn lib_symbol_field_edits_update_public_props_and_keep_private_untouched() {
        let mut sym = sexpr::parse(
            r#"(symbol "R"
                (in_bom yes)
                (property "Reference" "R")
                (property "Value" "R")
                (property private "Vendor" "Secret")
            )"#,
        )
        .unwrap();
        write_lib_symbol_field(&mut sym, "Value", "Resistor");
        write_lib_symbol_field(&mut sym, "Keywords", "res ohm");
        write_lib_symbol_field(&mut sym, "${EXCLUDE_FROM_BOM}", "Excluded from BOM");

        assert_eq!(
            sym.all("property").find(|p| p.arg(0) == "Value").map(|p| p.arg(1)).as_deref(),
            Some("Resistor")
        );
        assert_eq!(
            sym.all("property").find(|p| p.arg(0) == "ki_keywords").map(|p| p.arg(1)).as_deref(),
            Some("res ohm")
        );
        assert_eq!(sym.get("in_bom").map(|n| n.arg(0)).as_deref(), Some("no"));
        assert!(sym.to_file().contains(r#"(property private "Vendor" "Secret")"#));
    }

    #[core::prelude::v1::test]
    fn real_board_footprint_fields_rewrite_and_single_undo() {
        let dir = tempfile::tempdir().unwrap();
        let pcb = dir.path().join("bom.kicad_pcb");
        std::fs::write(
            &pcb,
            r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.0")
                (general (thickness 1.6)) (paper "A4")
                (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
                (setup (pad_to_mask_clearance 0))
                (net 0 "")
                (footprint "Resistor_SMD:R_0603" (layer "F.Cu") (uuid "11111111-1111-4111-8111-111111111111") (at 10 10)
                    (property "Reference" "R1" (at 0 -2 0) (layer "F.SilkS") (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1"))
                    (property "Value" "10k" (at 0 2 0) (layer "F.Fab") (uuid "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2"))
                    (attr smd)
                )
                (footprint "Resistor_SMD:R_0603" (layer "F.Cu") (uuid "22222222-2222-4222-8222-222222222222") (at 20 10)
                    (property "Reference" "R2" (at 0 -2 0) (layer "F.SilkS") (uuid "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb1"))
                    (property "Value" "10k" (at 0 2 0) (layer "F.Fab") (uuid "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb2"))
                    (attr smd)
                )
            )
"#,
        )
        .unwrap();

        let mut doc = Document::open(&pcb).unwrap();
        let board = sexpr::parse(&doc.text().unwrap()).unwrap();
        let mut changed = Vec::new();
        for mut fp in board.all("footprint").cloned() {
            write_footprint_field(&mut fp, "Value", "22k");
            write_footprint_field(&mut fp, "MPN", "RC0603-22K");
            if fp_prop(&fp, "Reference") == "R2" {
                write_footprint_field(&mut fp, "${EXCLUDE_FROM_BOM}", "Excluded from BOM");
            }
            changed.push(fp);
        }
        doc.rewrite("Edit footprint fields", &changed).unwrap();
        doc.save().unwrap();

        let after = sexpr::parse(&std::fs::read_to_string(&pcb).unwrap()).unwrap();
        let legacy = generate_bom_legacy_csv(&after, &HashMap::new()).unwrap();
        assert_eq!(
            legacy,
            concat!(
                "\"Id\";\"Designator\";\"Footprint\";\"Quantity\";\"Designation\";\"Supplier and ref\";\n",
                "1;\"R1\";\"R_0603\";1;\"22k\";;;\n",
            )
        );

        doc.undo().unwrap();
        doc.save().unwrap();
        let undone = sexpr::parse(&std::fs::read_to_string(&pcb).unwrap()).unwrap();
        let legacy_undone = generate_bom_legacy_csv(&undone, &HashMap::new()).unwrap();
        assert_eq!(
            legacy_undone,
            concat!(
                "\"Id\";\"Designator\";\"Footprint\";\"Quantity\";\"Designation\";\"Supplier and ref\";\n",
                "1;\"R1, R2\";\"R_0603\";2;\"10k\";;;\n",
            )
        );
    }

    #[core::prelude::v1::test]
    fn library_symbol_fields_swap_cells_edits_multiple_symbols_in_one_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let sym_path = dir.path().join("test.kicad_sym");
        std::fs::write(
            &sym_path,
            r#"(kicad_symbol_lib (version 20261130) (generator "kicad_symbol_editor") (generator_version "10.0")
                (symbol "R1" (property "Reference" "R") (property "Value" "R1"))
                (symbol "R2" (property "Reference" "R") (property "Value" "R2"))
            )
"#,
        )
        .unwrap();

        let mut doc = LibDoc::open(&sym_path).unwrap();
        let mut swaps = Vec::new();
        for (i, cell) in doc.cells().iter().enumerate() {
            if cell.key() == "symbol" {
                let mut next = cell.clone();
                write_lib_symbol_field(&mut next, "Description", "Thick film resistor");
                swaps.push((i, next));
            }
        }
        assert_eq!(doc.swap_cells(swaps), 2);
        assert!(doc.dirty());
        for cell in doc.cells().iter().filter(|c| c.key() == "symbol") {
            assert_eq!(
                cell.all("property").find(|p| p.arg(0) == "Description").map(|p| p.arg(1)).as_deref(),
                Some("Thick film resistor")
            );
        }
        assert!(doc.undo());
        assert!(!doc.dirty());
        for cell in doc.cells().iter().filter(|c| c.key() == "symbol") {
            assert!(cell.all("property").find(|p| p.arg(0) == "Description").is_none());
        }
    }
}
