//! Repair duplicate item UUIDs in the active Footprint Editor footprint
//! (`pcbnew.ModuleEditor.repairFootprint`, `footprint_editor_control.cpp:1172-1245`).
use crate::editors::library::uuid as fresh_uuid_sexpr;
use crate::editors::sexpr::{Sexpr, quote};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RepairFootprintResult {
    pub cell: Sexpr,
    pub duplicates: usize,
}

fn uuid_field_key(node: &Sexpr) -> Option<&'static str> {
    if node.get("uuid").is_some() {
        Some("uuid")
    } else if node.get("tstamp").is_some() {
        Some("tstamp")
    } else if node.key() == "group" && node.get("id").is_some() {
        Some("id")
    } else {
        None
    }
}

fn item_uuid_lower(node: &Sexpr) -> Option<String> {
    let key = uuid_field_key(node)?;
    let raw = node.get(key)?.arg(0);
    (!raw.is_empty()).then(|| raw.to_ascii_lowercase())
}

fn set_item_uuid(node: &mut Sexpr, new_uuid: &str) {
    let Some(key) = uuid_field_key(node) else {
        return;
    };
    if let Some(u) = node.get_mut(key)
        && u.items().len() > 1
    {
        u.items_mut()[1] = quote(new_uuid);
    }
}

/// KiCad priority buckets (`footprint_editor_control.cpp:1195-1225`):
/// 0 = footprint root, 1 = pads, 2 = Reference, 3 = Value, 4 = other properties & graphics,
/// 5 = 3D models, 6 = zones, 7 = groups.
fn child_priority(child: &Sexpr) -> Option<u8> {
    match child.key() {
        "pad" => Some(1),
        "property" => match child.arg(0).as_str() {
            "Reference" => Some(2),
            "Value" => Some(3),
            _ => Some(4),
        },
        "fp_text" => match child.arg(0).as_str() {
            "reference" => Some(2),
            "value" => Some(3),
            _ => Some(4),
        },
        "fp_text_box" | "fp_line" | "fp_rect" | "fp_circle" | "fp_arc" | "fp_poly"
        | "fp_curve" | "fp_ellipse" | "fp_ellipse_arc" | "barcode" | "fp_barcode"
        | "table" | "image" | "dimension" => Some(4),
        "model" => Some(5),
        "zone" => Some(6),
        "group" => Some(7),
        _ => None,
    }
}

fn next_unique_uuid(reserved: &mut HashSet<String>) -> String {
    loop {
        let candidate = fresh_uuid_sexpr().text();
        if candidate.is_empty() {
            continue;
        }
        let lower = candidate.to_ascii_lowercase();
        if reserved.insert(lower) {
            return candidate;
        }
    }
}

/// Repair duplicate item UUIDs in `cell` following KiCad's exact priority order
/// (`footprint_editor_control.cpp:1172-1245`). Returns `duplicates == 0` when clean.
pub(crate) fn repair_footprint_cell(cell: &Sexpr) -> Result<RepairFootprintResult, String> {
    if !matches!(cell.key(), "footprint" | "module") {
        return Err("Active library item is not a footprint.".into());
    }

    let mut next = cell.clone();

    // Reserve every existing UUID in the footprint so newly minted UUIDs never collide with
    // items not yet visited.
    let mut reserved: HashSet<String> = HashSet::new();
    if let Some(u) = item_uuid_lower(&next) {
        reserved.insert(u);
    }
    for child in next.items().iter().skip(1) {
        if child_priority(child).is_some()
            && let Some(u) = item_uuid_lower(child)
        {
            reserved.insert(u);
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut duplicates = 0usize;

    // Priority 0: footprint root claims its UUID first.
    if let Some(u) = item_uuid_lower(&next) {
        seen.insert(u);
    }

    // Priorities 1..=7 in KiCad's exact order.
    for prio in 1..=7u8 {
        let indices: Vec<usize> = next
            .items()
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(|(i, c)| (child_priority(c) == Some(prio)).then_some(i))
            .collect();
        for idx in indices {
            let Some(u) = item_uuid_lower(&next.items()[idx]) else {
                continue;
            };
            if !seen.insert(u) {
                let fresh = next_unique_uuid(&mut reserved);
                seen.insert(fresh.to_ascii_lowercase());
                set_item_uuid(&mut next.items_mut()[idx], &fresh);
                duplicates += 1;
            }
        }
    }

    Ok(RepairFootprintResult {
        cell: next,
        duplicates,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;

    #[test]
    fn repairs_duplicates_in_kicad_priority_order_case_insensitively() {
        // Graphic appears BEFORE pad in file order, but pad has higher priority (1 vs 3),
        // so the pad MUST keep UUID "aaaa" and the graphic gets a fresh UUID.
        // Zone collides with footprint root "bbbb" (case-insensitively "BBBB") -> zone gets replaced.
        // Group collides with Reference "cccc" -> group gets replaced.
        let fp = sexpr::parse(
            r#"(footprint "Demo:R"
                (uuid "bbbb")
                (fp_line (start 0 0) (end 1 1) (layer "F.SilkS") (uuid "AAAA"))
                (property "Reference" "R1" (at 0 0 0) (layer "F.SilkS") (uuid "cccc"))
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "aaaa"))
                (zone (net 0) (layer "F.Cu") (uuid "BBBB"))
                (group "G" (uuid "CCCC") (members "aaaa")))"#,
        )
        .unwrap();

        let res = repair_footprint_cell(&fp).unwrap();
        assert_eq!(res.duplicates, 3);

        // Root, pad, and Reference keep their original UUIDs.
        assert_eq!(res.cell.get("uuid").unwrap().arg(0), "bbbb");
        assert_eq!(res.cell.get("pad").unwrap().get("uuid").unwrap().arg(0), "aaaa");
        assert_eq!(
            res.cell.get("property").unwrap().get("uuid").unwrap().arg(0),
            "cccc"
        );

        // Graphic, zone, and group received distinct fresh UUIDs.
        let line_u = res.cell.get("fp_line").unwrap().get("uuid").unwrap().arg(0);
        let zone_u = res.cell.get("zone").unwrap().get("uuid").unwrap().arg(0);
        let grp_u = res.cell.get("group").unwrap().get("uuid").unwrap().arg(0);
        assert_ne!(line_u.to_ascii_lowercase(), "aaaa");
        assert_ne!(zone_u.to_ascii_lowercase(), "bbbb");
        assert_ne!(grp_u.to_ascii_lowercase(), "cccc");

        // Second pass finds 0 duplicates (idempotent).
        let second = repair_footprint_cell(&res.cell).unwrap();
        assert_eq!(second.duplicates, 0);
        assert_eq!(second.cell, res.cell);

        // Three pads with one ID produce three non-empty distinct UUIDs; Value before Reference
        // still lets Reference keep its UUID; legacy group (id ...) is also repaired.
        let multi = sexpr::parse(
            r#"(footprint "Demo:Multi"
                (property "Value" "10k" (at 0 0 0) (layer "F.Fab") (uuid "rv01"))
                (property "Reference" "R1" (at 0 0 0) (layer "F.SilkS") (uuid "rv01"))
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "dup1"))
                (pad "2" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (uuid "dup1"))
                (pad "3" smd rect (at 4 0) (size 1 1) (layers "F.Cu") (uuid "dup1"))
                (group "G" (id "dup1") (members "dup1")))"#,
        )
        .unwrap();
        let mres = repair_footprint_cell(&multi).unwrap();
        assert_eq!(mres.duplicates, 4);
        let pad_uuids: Vec<String> = mres
            .cell
            .all("pad")
            .map(|p| p.get("uuid").unwrap().arg(0))
            .collect();
        assert_eq!(pad_uuids[0], "dup1");
        assert!(!pad_uuids[1].is_empty() && !pad_uuids[2].is_empty());
        assert_ne!(pad_uuids[1].to_ascii_lowercase(), "dup1");
        assert_ne!(pad_uuids[2].to_ascii_lowercase(), "dup1");
        assert_ne!(
            pad_uuids[1].to_ascii_lowercase(),
            pad_uuids[2].to_ascii_lowercase()
        );
        // Reference keeps "rv01"; Value (despite appearing first) was replaced.
        let props: Vec<&Sexpr> = mres.cell.all("property").collect();
        assert_eq!(props[0].arg(0), "Value");
        assert_ne!(props[0].get("uuid").unwrap().arg(0).to_ascii_lowercase(), "rv01");
        assert!(!props[0].get("uuid").unwrap().arg(0).is_empty());
        assert_eq!(props[1].arg(0), "Reference");
        assert_eq!(props[1].get("uuid").unwrap().arg(0), "rv01");
        // Legacy group (id ...) was replaced with a non-empty fresh UUID.
        let grp_id = mres.cell.get("group").unwrap().get("id").unwrap().arg(0);
        assert!(!grp_id.is_empty() && grp_id.to_ascii_lowercase() != "dup1");

        // All graphical item tokens (`fp_ellipse`, `fp_ellipse_arc`, `barcode`, `table`, `image`)
        // participate in priority 4 deduplication against a pad.
        let gfx = sexpr::parse(
            r#"(footprint "Demo:Gfx"
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "same"))
                (fp_ellipse (center 0 0) (major_radius 2) (minor_radius 1) (layer "F.SilkS") (uuid "same"))
                (fp_ellipse_arc (center 0 0) (major_radius 2) (minor_radius 1) (layer "F.SilkS") (uuid "same"))
                (barcode (at 0 0) (layer "F.SilkS") (uuid "same"))
                (table (column_count 1) (uuid "same"))
                (image (at 0 0) (uuid "same")))"#,
        )
        .unwrap();
        let gres = repair_footprint_cell(&gfx).unwrap();
        assert_eq!(gres.duplicates, 5);
        assert_eq!(gres.cell.get("pad").unwrap().get("uuid").unwrap().arg(0), "same");
        for key in ["fp_ellipse", "fp_ellipse_arc", "barcode", "table", "image"] {
            let u = gres.cell.get(key).unwrap().get("uuid").unwrap().arg(0);
            assert!(!u.is_empty() && u.to_ascii_lowercase() != "same", "{key} not repaired");
        }
    }

    #[test]
    fn clean_footprint_reports_zero_duplicates() {
        let fp = sexpr::parse(
            r#"(footprint "Demo:Clean"
                (uuid "1111")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "2222"))
                (fp_line (start 0 0) (end 1 0) (layer "F.SilkS") (tstamp "3333")))"#,
        )
        .unwrap();
        let res = repair_footprint_cell(&fp).unwrap();
        assert_eq!(res.duplicates, 0);
        assert_eq!(res.cell, fp);
    }
}
