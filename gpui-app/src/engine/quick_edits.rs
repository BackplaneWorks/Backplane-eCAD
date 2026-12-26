//! Pure planners for quick interactive edits:
//! - `pcbnew.InteractiveEdit.{toggleExcludeFromBOM, toggleExcludeFromPosFiles, toggleExcludeFromSim}`
//!   (`pcbnew/tools/edit_tool.cpp:1245-1310`)
//! - `eeschema.InteractiveEdit.toggleDeMorgan` ("Cycle Body Style",
//!   `eeschema/tools/sch_edit_tool.cpp:2892-2914`)
use super::board_edits::Batch;
use super::*;
use crate::editors::sexpr::{Sexpr, atom, list, num};
use std::collections::HashSet;

/// Footprint exclusion attribute toggled by `pcbnew.InteractiveEdit.toggleExcludeFrom*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FootprintAttr {
    ExcludeFromBom,
    ExcludeFromPosFiles,
    ExcludeFromSim,
}

impl FootprintAttr {
    pub(crate) fn atom_name(self) -> &'static str {
        match self {
            Self::ExcludeFromBom => "exclude_from_bom",
            Self::ExcludeFromPosFiles => "exclude_from_pos_files",
            Self::ExcludeFromSim => "exclude_from_sim",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::ExcludeFromBom => "Exclude from BOM",
            Self::ExcludeFromPosFiles => "Exclude from Position Files",
            Self::ExcludeFromSim => "Exclude from Simulation",
        }
    }
}

/// Whether `footprint` currently has `flag` set inside its `(attr ...)` list.
pub(crate) fn has_fp_attr(footprint: &Sexpr, flag: FootprintAttr) -> bool {
    let want = flag.atom_name();
    let Some(attr) = footprint.get("attr") else {
        return false;
    };
    attr.items()
        .iter()
        .skip(1)
        .any(|child| child.text() == want)
}

/// Apply `enable` to `flag` on a single footprint S-expression, preserving mount type and all
/// other attributes in order. Returns `true` if the footprint changed.
fn set_fp_attr(footprint: &mut Sexpr, flag: FootprintAttr, enable: bool) -> bool {
    let want = flag.atom_name();
    let currently = has_fp_attr(footprint, flag);
    if currently == enable {
        return false;
    }
    if enable {
        if let Some(attr) = footprint.get_mut("attr") {
            attr.items_mut().push(atom(want));
        } else {
            let items = footprint.items_mut();
            let pos = items
                .iter()
                .position(|c| matches!(c.key(), "pad" | "fp_line" | "fp_rect" | "fp_circle" | "fp_arc" | "fp_poly" | "model" | "zone"))
                .unwrap_or(items.len());
            items.insert(pos, list("attr", [atom(want)]));
        }
    } else if let Some(attr_idx) = footprint.items().iter().position(|c| c.key() == "attr") {
        let attr = &mut footprint.items_mut()[attr_idx];
        attr.items_mut().retain(|c| c.text() != want);
        if attr.items().len() <= 1 {
            footprint.items_mut().remove(attr_idx);
        }
    }
    true
}

/// Effective boolean value of `flag` on `footprint`, honoring `active_variant` override if set
/// (`edit_tool.cpp:1249-1266`).
pub(crate) fn effective_fp_attr(
    footprint: &Sexpr,
    flag: FootprintAttr,
    active_variant: Option<&str>,
) -> bool {
    let want = flag.atom_name();
    if let Some(vname) = active_variant.filter(|s| !s.is_empty()) {
        for v in footprint.all("variant") {
            if v.arg(0) == vname {
                if let Some(entry) = v.get(want) {
                    return entry.arg(0) == "yes";
                }
                break;
            }
        }
    }
    has_fp_attr(footprint, flag)
}

/// Set or clear `flag` inside `(variant "<vname>" ...)` on `footprint` without modifying base
/// `(attr ...)`. Returns `true` if the footprint changed.
fn set_fp_variant_attr(
    footprint: &mut Sexpr,
    flag: FootprintAttr,
    vname: &str,
    enable: bool,
) -> bool {
    let want = flag.atom_name();
    let val = if enable { "yes" } else { "no" };
    if let Some(v) = footprint
        .items_mut()
        .iter_mut()
        .find(|c| c.key() == "variant" && c.arg(0) == vname)
    {
        if v.get(want).is_some_and(|e| e.arg(0) == val) {
            return false;
        }
        v.set(list(want, [atom(val)]));
        return true;
    }
    footprint
        .items_mut()
        .push(list("variant", [crate::editors::sexpr::quote(vname), list(want, [atom(val)])]));
    true
}

/// Pure planner for `EDIT_TOOL::ToggleFootprintAttribute` (`edit_tool.cpp:1245-1310`):
/// if ANY selected footprint lacks `flag` (in `active_variant` or base), enable it on all;
/// otherwise clear it on all. When `active_variant` is `Some`, writes only variant overrides
/// and leaves base `(attr ...)` untouched. Returns `(new_state, modified_footprints)`.
pub(crate) fn plan_toggle_footprint_attr(
    footprints: &[Sexpr],
    flag: FootprintAttr,
    active_variant: Option<&str>,
) -> R<(bool, Vec<Sexpr>)> {
    if footprints.is_empty() {
        return Err(format!("{}: select at least one footprint", flag.label()));
    }
    let active_variant = active_variant.filter(|s| !s.is_empty());
    let new_state = footprints
        .iter()
        .any(|fp| !effective_fp_attr(fp, flag, active_variant));
    let mut updated = Vec::new();
    for fp in footprints {
        let mut copy = fp.clone();
        let changed = match active_variant {
            Some(vname) => set_fp_variant_attr(&mut copy, flag, vname, new_state),
            None => set_fp_attr(&mut copy, flag, new_state),
        };
        if changed {
            updated.push(copy);
        }
    }
    Ok((new_state, updated))
}

/// Count how many body styles (`1..=N`) a symbol's library definition defines in `lib_symbols`,
/// following `(extends ...)` if present.
pub(crate) fn library_body_style_count(sheet_root: &Sexpr, lib_id: &str) -> u32 {
    let Some(lib_symbols) = sheet_root.get("lib_symbols") else {
        return 1;
    };
    let find_lib = |name: &str| {
        lib_symbols
            .all("symbol")
            .find(|s| s.arg(0) == name)
    };
    let mut max_style = 1u32;
    let mut visited = HashSet::new();
    let mut current = lib_id.to_owned();
    let lib_prefix = lib_id.split_once(':').map(|(l, _)| l);
    for _ in 0..16 {
        if !visited.insert(current.clone()) {
            break;
        }
        let Some(def) = find_lib(&current) else {
            break;
        };
        for sub in def.all("symbol") {
            let sub_name = sub.arg(0);
            let mut parts = sub_name.rsplitn(3, '_');
            if let (Some(style_str), Some(unit_str)) = (parts.next(), parts.next())
                && unit_str.parse::<u32>().is_ok()
                && let Ok(style) = style_str.parse::<u32>()
                && style >= 1
            {
                max_style = max_style.max(style);
            }
        }
        if let Some(ext) = def.get("extends") {
            let base = ext.arg(0);
            if base.is_empty() {
                break;
            }
            current = if base.contains(':') {
                base
            } else if let Some(prefix) = lib_prefix {
                format!("{prefix}:{base}")
            } else {
                base
            };
        } else {
            break;
        }
    }
    max_style
}

/// Pure planner for `SCH_EDIT_TOOL::CycleBodyStyle` (`eeschema.InteractiveEdit.toggleDeMorgan`,
/// `sch_edit_tool.cpp:2892-2914`). Returns `Ok(None)` when the symbol has only 1 body style.
pub(crate) fn plan_cycle_body_style(
    sheet_root: &Sexpr,
    symbol: &Sexpr,
) -> R<Option<(u32, Sexpr)>> {
    if symbol.key() != "symbol" {
        return Err("Cycle Body Style: select a schematic symbol".into());
    }
    let lib_id = symbol
        .get("lib_id")
        .map(|n| n.arg(0))
        .unwrap_or_default();
    if lib_id.is_empty() {
        return Err("Cycle Body Style: symbol has no lib_id".into());
    }
    let count = library_body_style_count(sheet_root, &lib_id);
    if count <= 1 {
        return Ok(None);
    }
    let (key, cur) = if let Some(bs) = symbol.get("body_style") {
        ("body_style", bs.arg(0).parse::<u32>().unwrap_or(1))
    } else if let Some(cv) = symbol.get("convert") {
        ("convert", cv.arg(0).parse::<u32>().unwrap_or(1))
    } else {
        ("body_style", 1)
    };
    let next = if cur >= count { 1 } else { cur + 1 };
    let mut updated = symbol.clone();
    let new_node = list(key, [num(f64::from(next))]);
    if updated.get(key).is_some() {
        updated.set(new_node);
    } else {
        let pos = updated
            .items()
            .iter()
            .position(|c| c.key() == "unit")
            .map(|i| i + 1)
            .unwrap_or(updated.items().len());
        updated.items_mut().insert(pos, new_node);
    }
    Ok(Some((next, updated)))
}

impl Doc {
    pub(super) fn toggle_footprint_attr(
        &mut self,
        actor: &str,
        ids: &[u64],
        flag: FootprintAttr,
        active_variant: Option<&str>,
    ) -> R<bool> {
        let mut fps = Vec::new();
        for &id in ids {
            let Ok(raw) = self.get(id) else { continue };
            if raw.kind == KB_ITEM_FOOTPRINT && raw.parent == KB_NONE {
                fps.push(self.expression(raw)?);
            }
        }
        let (new_state, put) = plan_toggle_footprint_attr(&fps, flag, active_variant)?;
        if !put.is_empty() {
            let batch = Batch { put, ..Batch::default() };
            self.commit_batch(actor, "Toggle Attribute", batch)?;
        }
        Ok(new_state)
    }

    pub(super) fn cycle_body_style(&mut self, actor: &str, id: u64) -> R<Option<u32>> {
        let raw = self.get(id)?;
        let sym = self.expression(raw)?;
        let bytes = self.written_out()?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let root = sexpr::parse(&text).map_err(|e| e.to_string())?;
        let Some((next, updated)) = plan_cycle_body_style(&root, &sym)? else {
            return Ok(None);
        };
        let batch = Batch {
            put: vec![updated],
            ..Batch::default()
        };
        self.commit_batch(actor, "Cycle Body Style", batch)?;
        Ok(Some(next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    #[test]
    fn toggle_footprint_attr_matches_kicad_any_unset_rule_and_preserves_other_attrs() {
        let fp1 = parse(r#"(footprint "R" (layer "F.Cu") (attr smd dnp) (pad "1" smd rect))"#).unwrap();
        let fp2 = parse(r#"(footprint "C" (layer "F.Cu") (attr smd exclude_from_bom))"#).unwrap();
        let fp3 = parse(r#"(footprint "J" (layer "F.Cu") (pad "1" thru_hole circle))"#).unwrap();

        // Mixed selection (fp1 lacks exclude_from_bom, fp2 has it): enables on all -> only fp1 changes.
        let (state, put) = plan_toggle_footprint_attr(&[fp1.clone(), fp2.clone()], FootprintAttr::ExcludeFromBom, None).unwrap();
        assert!(state);
        assert_eq!(put.len(), 1);
        assert!(has_fp_attr(&put[0], FootprintAttr::ExcludeFromBom));
        // Preserves existing `smd` and `dnp` atoms.
        let attr_atoms: Vec<_> = put[0].get("attr").unwrap().items().iter().skip(1).map(|c| c.text()).collect();
        assert_eq!(attr_atoms, vec!["smd", "dnp", "exclude_from_bom"]);

        // Now all have exclude_from_bom: toggles OFF on both.
        let fp1_set = put[0].clone();
        let (state2, put2) = plan_toggle_footprint_attr(&[fp1_set, fp2.clone()], FootprintAttr::ExcludeFromBom, None).unwrap();
        assert!(!state2);
        assert_eq!(put2.len(), 2);
        assert!(!has_fp_attr(&put2[0], FootprintAttr::ExcludeFromBom));
        assert!(!has_fp_attr(&put2[1], FootprintAttr::ExcludeFromBom));

        // Active variant control: base R1 excluded / R2 included under variant "V1".
        // First toggle sets both excluded in "V1" while leaving base `(attr ...)` unchanged;
        // second toggle sets both included in "V1" while still leaving base unchanged.
        let (vs1, vput1) = plan_toggle_footprint_attr(&[fp2.clone(), fp1.clone()], FootprintAttr::ExcludeFromBom, Some("V1")).unwrap();
        assert!(vs1);
        assert_eq!(vput1.len(), 2);
        assert!(effective_fp_attr(&vput1[0], FootprintAttr::ExcludeFromBom, Some("V1")));
        assert!(effective_fp_attr(&vput1[1], FootprintAttr::ExcludeFromBom, Some("V1")));
        // Switching back to base (None) sees original base attributes untouched!
        assert!(effective_fp_attr(&vput1[0], FootprintAttr::ExcludeFromBom, None));
        assert!(!effective_fp_attr(&vput1[1], FootprintAttr::ExcludeFromBom, None));
        let (vs2, vput2) = plan_toggle_footprint_attr(&vput1, FootprintAttr::ExcludeFromBom, Some("V1")).unwrap();
        assert!(!vs2);
        assert!(!effective_fp_attr(&vput2[0], FootprintAttr::ExcludeFromBom, Some("V1")));
        assert!(!effective_fp_attr(&vput2[1], FootprintAttr::ExcludeFromBom, Some("V1")));
        assert!(effective_fp_attr(&vput2[0], FootprintAttr::ExcludeFromBom, None));
        assert!(!effective_fp_attr(&vput2[1], FootprintAttr::ExcludeFromBom, None));

        // Footprint with no `(attr ...)` at all gets `(attr exclude_from_pos_files)` inserted before `(pad ...)`,
        // and toggling it back off removes the now-empty `(attr)` node completely.
        let (s_on, p_on) = plan_toggle_footprint_attr(&[fp3], FootprintAttr::ExcludeFromPosFiles, None).unwrap();
        assert!(s_on);
        assert!(has_fp_attr(&p_on[0], FootprintAttr::ExcludeFromPosFiles));
        let attr_idx = p_on[0].items().iter().position(|c| c.key() == "attr").unwrap();
        let pad_idx = p_on[0].items().iter().position(|c| c.key() == "pad").unwrap();
        assert!(attr_idx < pad_idx);
        let (s_off, p_off) = plan_toggle_footprint_attr(&p_on, FootprintAttr::ExcludeFromPosFiles, None).unwrap();
        assert!(!s_off);
        assert!(p_off[0].get("attr").is_none());

        // Empty selection refuses.
        assert!(plan_toggle_footprint_attr(&[], FootprintAttr::ExcludeFromSim, None).is_err());
    }

    #[test]
    fn cycle_body_style_counts_lib_symbols_including_extends_and_wraps() {
        let sch = parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "Logic:NAND"
                        (symbol "NAND_1_1")
                        (symbol "NAND_1_2")
                    )
                    (symbol "Logic:TRI"
                        (symbol "TRI_1_1")
                        (symbol "TRI_1_2")
                        (symbol "TRI_1_3")
                    )
                    (symbol "Logic:NAND_DERIVED"
                        (extends "NAND")
                    )
                    (symbol "Device:R"
                        (symbol "R_0_1")
                        (symbol "R_1_1")
                    )
                )
            )"#,
        )
        .unwrap();

        // Standard 2-style De Morgan symbol: 1 -> 2 -> 1.
        let sym1 = parse(r#"(symbol (lib_id "Logic:NAND") (at 10 10 0) (unit 1) (body_style 1))"#).unwrap();
        let (next, sym2) = plan_cycle_body_style(&sch, &sym1).unwrap().unwrap();
        assert_eq!(next, 2);
        assert_eq!(sym2.get("body_style").unwrap().arg(0), "2");
        let (wrapped, sym3) = plan_cycle_body_style(&sch, &sym2).unwrap().unwrap();
        assert_eq!(wrapped, 1);
        assert_eq!(sym3.get("body_style").unwrap().arg(0), "1");

        // 3-style symbol: 2 -> 3 -> 1.
        let tri2 = parse(r#"(symbol (lib_id "Logic:TRI") (at 15 15 0) (unit 1) (body_style 2))"#).unwrap();
        let (t3, tri3) = plan_cycle_body_style(&sch, &tri2).unwrap().unwrap();
        assert_eq!(t3, 3);
        assert_eq!(tri3.get("body_style").unwrap().arg(0), "3");
        let (t1, tri1) = plan_cycle_body_style(&sch, &tri3).unwrap().unwrap();
        assert_eq!(t1, 1);
        assert_eq!(tri1.get("body_style").unwrap().arg(0), "1");

        // Derived symbol via `(extends "NAND")` also discovers 2 body styles and respects legacy `(convert 1)`.
        let derived = parse(r#"(symbol (lib_id "Logic:NAND_DERIVED") (at 20 20 0) (unit 1) (convert 1))"#).unwrap();
        let (d_next, d_upd) = plan_cycle_body_style(&sch, &derived).unwrap().unwrap();
        assert_eq!(d_next, 2);
        assert_eq!(d_upd.get("convert").unwrap().arg(0), "2");

        // Single-style symbol returns Ok(None) (no-op).
        let single = parse(r#"(symbol (lib_id "Device:R") (at 30 30 0) (unit 1) (body_style 1))"#).unwrap();
        assert!(plan_cycle_body_style(&sch, &single).unwrap().is_none());
    }
}
