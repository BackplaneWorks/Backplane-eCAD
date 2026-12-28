//! Flatten a derived symbol (`(extends ...)`) in the open Symbol Editor library
//! (`eeschema.SymbolLibraryControl.flattenSymbol`, `symbol_editor_control.cpp:986-1020`,
//! `lib_symbol.cpp:919-1055`).
use crate::editors::sexpr::{Sexpr, quote};
use std::collections::{HashMap, HashSet};

/// The fields every symbol has. KiCad knows them without regard to case; `MPN` and `mpn` are two fields
/// (`sch_io_kicad_sexpr_parser.cpp:1441-1450`).
const STANDARD: [&str; 5] = ["Reference", "Value", "Footprint", "Datasheet", "Description"];

fn is_standard(name: &str) -> bool {
    STANDARD.iter().any(|s| s.eq_ignore_ascii_case(name))
}

/// Whether two field names are of one field.
fn same_field(a: &str, b: &str) -> bool {
    a == b || is_standard(a) && a.eq_ignore_ascii_case(b)
}

/// Whether a derived symbol leaves this field to its parent, as it does by having it empty
/// (`lib_symbol.cpp:960-965`, `1009-1020`, `1040-1045`). Before 20250318 `~` is empty, and footprint filters
/// are words with space between them (`sch_io_kicad_sexpr_parser.cpp:1460`, `1541`).
fn left_to_parent(name: &str, value: &str, version: u32) -> bool {
    let value = if version < 20250318 && value == "~" { "" } else { value };
    match name {
        "ki_fp_filters" => value.trim_matches([' ', '\t', '\r', '\n']).is_empty(),
        "ki_keywords" => value.is_empty(),
        _ => is_standard(name) && value.is_empty(),
    }
}

/// Where a field's name is: after the bare word `private`, if it has one. A quoted "private" is a name.
fn name_at(prop: &Sexpr) -> usize {
    usize::from(matches!(prop.items().get(1), Some(Sexpr::Atom(a)) if a == "private"))
}

fn prop_name(node: &Sexpr) -> Option<String> {
    (node.key() == "property").then(|| node.arg(name_at(node)))
}

fn prop_value(node: &Sexpr) -> String {
    node.arg(name_at(node) + 1)
}

fn rename_sub_symbols(sym: &mut Sexpr, old_root: &str, new_name: &str) {
    let prefix = format!("{old_root}_");
    for child in sym.items_mut().iter_mut().skip(1) {
        if child.key() == "symbol"
            && let Some(suffix) = child.arg(0).strip_prefix(&prefix).map(str::to_owned)
            && child.items().len() > 1
        {
            child.items_mut()[1] = quote(&format!("{new_name}_{suffix}"));
        }
    }
}

/// Merge `(embedded_files (file (name "...") ...))` from `derived` into `base`, letting `derived`
/// override any file with the same name while keeping unrelated ancestor files
/// (`lib_symbol.cpp:1049-1077`).
fn merge_embedded_files(base: &mut Sexpr, derived: &Sexpr) {
    let Some(der_ef) = derived.get("embedded_files") else {
        return;
    };
    let der_files: Vec<&Sexpr> = der_ef.all("file").collect();
    if der_files.is_empty() {
        return;
    }
    if let Some(base_ef) = base.get_mut("embedded_files") {
        for f in der_files {
            let fname = f.get("name").map(|n| n.arg(0)).unwrap_or_default();
            if let Some(pos) = base_ef.items().iter().enumerate().skip(1).find_map(|(i, c)| {
                (c.key() == "file" && c.get("name").map(|n| n.arg(0)).as_deref() == Some(fname.as_str()))
                    .then_some(i)
            }) {
                base_ef.items_mut()[pos] = f.clone();
            } else {
                base_ef.items_mut().push(f.clone());
            }
        }
    } else {
        base.items_mut().push(der_ef.clone());
    }
}

/// `pin_maps` and `associated_footprints` inherit together as a pair from the closest level
/// defining either non-empty collection (`lib_symbol.h:282-311`, `lib_symbol.cpp:1081-1082`).
fn apply_pin_maps_and_footprints(base: &mut Sexpr, derived: &Sexpr) {
    let pm = derived
        .get("pin_maps")
        .filter(|n| n.all("pin_map").next().is_some());
    let af = derived
        .get("associated_footprints")
        .filter(|n| n.all("footprint").next().is_some());
    if pm.is_none() && af.is_none() {
        return;
    }
    base.items_mut()
        .retain(|c| c.key() != "pin_maps" && c.key() != "associated_footprints");
    if let Some(pm) = pm {
        base.items_mut().push(pm.clone());
    }
    if let Some(af) = af {
        base.items_mut().push(af.clone());
    }
}

fn apply_derived_overrides(base: &mut Sexpr, derived: &Sexpr, version: u32) {
    for child in derived.items().iter().skip(1) {
        let Some(name) = prop_name(child) else {
            continue;
        };
        if left_to_parent(&name, &prop_value(child), version) {
            continue;
        }
        if let Some(pos) = base
            .items()
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(idx, c)| prop_name(c).is_some_and(|n| same_field(&n, &name)).then_some(idx))
        {
            base.items_mut()[pos] = child.clone();
        } else {
            // Insert before first sub-symbol so properties stay grouped above graphics/pins.
            let insert_at = base
                .items()
                .iter()
                .enumerate()
                .skip(1)
                .find_map(|(idx, c)| (c.key() == "symbol").then_some(idx))
                .unwrap_or(base.items().len());
            base.items_mut().insert(insert_at, child.clone());
        }
    }
    merge_embedded_files(base, derived);
    apply_pin_maps_and_footprints(base, derived);
}

/// Flatten a derived library symbol at `cell_index` against all symbols in `cells`.
/// Refuses if the symbol is not derived (`(extends ...)` absent), if any ancestor is missing,
/// or if inheritance is cyclic.
pub(crate) fn flatten_library_symbol(cells: &[Sexpr], cell_index: usize) -> Result<Sexpr, String> {
    let target = cells
        .get(cell_index)
        .filter(|n| n.key() == "symbol")
        .ok_or("No symbol selected to flatten.")?;
    let Some(first_parent) = target.get("extends").map(|e| e.arg(0)).filter(|s| !s.is_empty())
    else {
        return Err("Selected symbol is not derived (no extends).".into());
    };

    // Without one KiCad reads the file as an old one.
    let version = cells.iter().find(|n| n.key() == "version").and_then(|v| v.arg(0).parse().ok()).unwrap_or(0);

    let by_name: HashMap<String, &Sexpr> = cells
        .iter()
        .filter(|n| n.key() == "symbol")
        .map(|n| (n.arg(0), n))
        .collect();

    let target_name = target.arg(0);
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(target_name.clone());

    let mut chain: Vec<&Sexpr> = Vec::new();
    let mut next_name = Some(first_parent);
    while let Some(pname) = next_name {
        if !visited.insert(pname.clone()) {
            return Err(format!("Circular inheritance detected for symbol '{target_name}'."));
        }
        let &parent = by_name
            .get(&pname)
            .ok_or_else(|| format!("Parent symbol '{pname}' not found in this library."))?;
        chain.push(parent);
        next_name = parent
            .get("extends")
            .map(|e| e.arg(0))
            .filter(|s| !s.is_empty());
    }

    let root = *chain.last().ok_or("No ancestor symbol found.")?;
    let root_name = root.arg(0);
    let mut flat = root.clone();
    flat.items_mut().retain(|c| c.key() != "extends");

    // Apply intermediate derived symbols from root down to `target`.
    for &derived in chain[..chain.len() - 1].iter().rev() {
        apply_derived_overrides(&mut flat, derived, version);
    }
    apply_derived_overrides(&mut flat, target, version);

    if flat.items().len() > 1 {
        flat.items_mut()[1] = quote(&target_name);
    }
    rename_sub_symbols(&mut flat, &root_name, &target_name);

    Ok(flat)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;

    #[test]
    fn private_fields_are_told_apart_by_their_names() {
        let lib = sexpr::parse(
            r#"(kicad_symbol_lib
                (symbol "Base"
                    (property "Value" "Base") (property private "MPN" "ABC") (property private "Vendor" "Old")
                    (property "private" "kept") (property "mpn" "public"))
                (symbol "Leaf" (extends "Base")
                    (property private "Vendor" "New") (property private "Stock" "7") (property "MPN" "XYZ")))"#,
        )
        .unwrap();
        let flat = flatten_library_symbol(lib.items(), 2).unwrap();
        let mut fields: Vec<String> = flat.all("property").map(|p| p.compact()).collect();
        fields.sort();
        let mut want = [
            r#"(property "MPN" "XYZ")"#,
            r#"(property "Value" "Base")"#,
            r#"(property "mpn" "public")"#,
            r#"(property "private" "kept")"#,
            r#"(property private "Stock" "7")"#,
            r#"(property private "Vendor" "New")"#,
        ];
        want.sort();
        assert_eq!(fields, want);
    }

    #[test]
    fn flattens_multi_level_derived_symbol_and_preserves_nonempty_mandatory_fields() {
        let lib = sexpr::parse(
            r#"(kicad_symbol_lib
                (symbol "Base"
                    (pin_names (offset 1.016))
                    (in_bom yes)
                    (on_board yes)
                    (property "Reference" "U" (at 0 0 0))
                    (property "Value" "Base" (at 0 -2 0))
                    (property "Footprint" "Pkg:SOIC-8" (at 0 -4 0))
                    (property "Datasheet" "https://example.com/base.pdf" (at 0 0 0))
                    (property "Vendor" "BaseCo" (at 0 0 0))
                    (symbol "Base_0_1" (rectangle (start -2 2) (end 2 -2)))
                    (symbol "Base_1_1" (pin input line (at -4 0 0) (length 2) (name "IN") (number "1"))))
                (symbol "Mid"
                    (extends "Base")
                    (property "Value" "Mid" (at 0 -2 0))
                    (property "Vendor" "MidCo" (at 0 0 0))
                    (property "MidOnly" "M" (at 0 0 0)))
                (symbol "Leaf"
                    (extends "Mid")
                    (property "Value" "Leaf" (at 0 -2 0))
                    (property "Footprint" "" (at 0 -4 0))
                    (property "LeafOnly" "L" (at 0 0 0))))"#,
        )
        .unwrap();

        let cells = lib.items();
        // Leaf is at index 3 (0="kicad_symbol_lib", 1=Base, 2=Mid, 3=Leaf).
        let flat = flatten_library_symbol(cells, 3).unwrap();
        assert_eq!(flat.arg(0), "Leaf");
        assert!(flat.get("extends").is_none());

        let prop = |k: &str| {
            flat.all("property")
                .find(|p| p.arg(0) == k)
                .map(|p| p.arg(1))
        };
        assert_eq!(prop("Reference").as_deref(), Some("U"));
        assert_eq!(prop("Value").as_deref(), Some("Leaf"));
        // Empty Footprint on Leaf must NOT erase Base's Footprint.
        assert_eq!(prop("Footprint").as_deref(), Some("Pkg:SOIC-8"));
        assert_eq!(prop("Datasheet").as_deref(), Some("https://example.com/base.pdf"));
        assert_eq!(prop("Vendor").as_deref(), Some("MidCo"));
        assert_eq!(prop("MidOnly").as_deref(), Some("M"));
        assert_eq!(prop("LeafOnly").as_deref(), Some("L"));

        let subs: Vec<String> = flat.all("symbol").map(|s| s.arg(0)).collect();
        assert_eq!(subs, vec!["Leaf_0_1", "Leaf_1_1"]);

        // Non-derived symbol is refused.
        assert!(flatten_library_symbol(cells, 1).is_err());
    }

    #[test]
    fn standard_fields_are_the_same_in_any_case_and_own_fields_are_not() {
        let lib = sexpr::parse(
            r#"(kicad_symbol_lib
                (symbol "Base" (property "Value" "Base") (property "Datasheet" "old.pdf")
                    (property "Footprint" "P:SO8") (property "MPN" "ABC"))
                (symbol "Leaf" (extends "Base") (property "VALUE" "Leaf") (property private "datasheet" "new.pdf")
                    (property "footprint" "") (property "mpn" "xyz")))"#,
        )
        .unwrap();
        let flat = flatten_library_symbol(lib.items(), 2).unwrap();
        let fields: Vec<String> = flat.all("property").map(|p| p.compact()).collect();
        assert_eq!(
            fields,
            [
                r#"(property "VALUE" "Leaf")"#,
                r#"(property private "datasheet" "new.pdf")"#,
                r#"(property "Footprint" "P:SO8")"#,
                r#"(property "MPN" "ABC")"#,
                r#"(property "mpn" "xyz")"#,
            ]
        );
    }

    #[test]
    fn what_is_empty_depends_on_the_version() {
        let flat = |version: &str| {
            let lib = sexpr::parse(&format!(
                r#"(kicad_symbol_lib {version}
                    (symbol "Base" (property "Datasheet" "base.pdf") (property "ki_keywords" "amp")
                        (property "ki_fp_filters" "SO*") (property "MPN" "ABC"))
                    (symbol "Leaf" (extends "Base") (property "Datasheet" "~") (property "ki_keywords" "~")
                        (property "ki_fp_filters" "  ") (property "MPN" "~")))"#
            ))
            .unwrap();
            let leaf = lib.items().iter().position(|c| c.key() == "symbol" && c.arg(0) == "Leaf").unwrap();
            let flat = flatten_library_symbol(lib.items(), leaf).unwrap();
            flat.all("property").map(|p| p.arg(1)).collect::<Vec<_>>()
        };
        let old = ["base.pdf", "amp", "SO*", "~"];
        assert_eq!(flat("(version 20241209)"), old);
        assert_eq!(flat(""), old);
        assert_eq!(flat("(version 20250318)"), ["~", "~", "SO*", "~"]);
    }

    #[test]
    fn refuses_missing_parent_and_cycles() {
        let missing = sexpr::parse(
            r#"(kicad_symbol_lib (symbol "Orphan" (extends "Ghost")))"#,
        )
        .unwrap();
        assert!(flatten_library_symbol(missing.items(), 1).is_err());

        let cyclic = sexpr::parse(
            r#"(kicad_symbol_lib
                (symbol "A" (extends "B"))
                (symbol "B" (extends "A")))"#,
        )
        .unwrap();
        assert!(flatten_library_symbol(cyclic.items(), 1).is_err());
    }

    #[test]
    fn inherits_pin_maps_and_associated_footprints_together_and_merges_embedded_files() {
        // Root defines pin_maps + associated_footprints; Mid supplies only associated_footprints;
        // Leaf supplies neither -> Mid's associated_footprints and NO Root pin_maps.
        // Also tests empty custom field clearing parent and embedded_files merging by name.
        let lib = sexpr::parse(
            r#"(kicad_symbol_lib
                (symbol "Root"
                    (in_bom no)
                    (property "Reference" "U" (at 0 0 0))
                    (property "Vendor" "OldCo" (at 0 0 0))
                    (pin_maps (pin_map "A"))
                    (associated_footprints (footprint "Pkg:A"))
                    (embedded_files
                        (file (name "shared.pdf") (data "ROOT"))
                        (file (name "root_only.pdf") (data "R"))))
                (symbol "Mid"
                    (extends "Root")
                    (associated_footprints (footprint "Pkg:Mid")))
                (symbol "Leaf"
                    (extends "Mid")
                    (property "Vendor" "" (at 0 0 0))
                    (embedded_files
                        (file (name "shared.pdf") (data "LEAF"))
                        (file (name "leaf_only.pdf") (data "L")))))"#,
        )
        .unwrap();

        let flat = flatten_library_symbol(lib.items(), 3).unwrap();
        assert_eq!(flat.get("in_bom").unwrap().arg(0), "no");
        assert!(flat.get("pin_maps").is_none());
        assert_eq!(
            flat.get("associated_footprints").unwrap().get("footprint").unwrap().arg(0),
            "Pkg:Mid"
        );
        // Empty custom field clears parent.
        let vendor = flat
            .all("property")
            .find(|p| p.arg(0) == "Vendor")
            .map(|p| p.arg(1));
        assert_eq!(vendor.as_deref(), Some(""));
        // Embedded files merged by name with Leaf overriding shared.pdf.
        let ef = flat.get("embedded_files").unwrap();
        let files: HashMap<String, String> = ef
            .all("file")
            .map(|f| (f.get("name").unwrap().arg(0), f.get("data").unwrap().arg(0)))
            .collect();
        assert_eq!(files.len(), 3);
        assert_eq!(files.get("shared.pdf").map(String::as_str), Some("LEAF"));
        assert_eq!(files.get("root_only.pdf").map(String::as_str), Some("R"));
        assert_eq!(files.get("leaf_only.pdf").map(String::as_str), Some("L"));

        // Reverse: Mid supplies only pin_maps -> Root's associated_footprints is dropped.
        let rev = sexpr::parse(
            r#"(kicad_symbol_lib
                (symbol "Root"
                    (pin_maps (pin_map "A"))
                    (associated_footprints (footprint "Pkg:A")))
                (symbol "Mid"
                    (extends "Root")
                    (pin_maps (pin_map "MidMap")))
                (symbol "Leaf"
                    (extends "Mid")))"#,
        )
        .unwrap();
        let flat_rev = flatten_library_symbol(rev.items(), 3).unwrap();
        assert!(flat_rev.get("associated_footprints").is_none());
        assert_eq!(
            flat_rev.get("pin_maps").unwrap().get("pin_map").unwrap().arg(0),
            "MidMap"
        );

        // Empty (pin_maps) or (associated_footprints) on Mid must NOT clear Root's bundle.
        for empty_mid in ["(pin_maps)", "(associated_footprints)"] {
            let empty_case = sexpr::parse(&format!(
                r#"(kicad_symbol_lib
                    (symbol "Root" (associated_footprints (footprint "L:X")))
                    (symbol "Mid" (extends "Root") {empty_mid})
                    (symbol "Leaf" (extends "Mid")))"#
            ))
            .unwrap();
            let flat_empty = flatten_library_symbol(empty_case.items(), 3).unwrap();
            assert_eq!(
                flat_empty
                    .get("associated_footprints")
                    .unwrap()
                    .get("footprint")
                    .unwrap()
                    .arg(0),
                "L:X"
            );
        }
    }
}
