//! Repair Board (`pcbnew.Control.repairBoard`, `board_editor_control.cpp:852-928`,
//! `board.cpp:2327-2398`):
//! repairs duplicate item UUIDs in KiCad's exact priority order.
use super::*;
use crate::editors::library::uuid as fresh_uuid_sexpr;
use crate::editors::sexpr::{self, Sexpr, quote};
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct RepairBoardResult {
    pub board: Sexpr,
    pub duplicates: usize,
    /// Number of duplicate UUIDs on top-level board items (footprints, tracks/arcs/vias,
    /// board graphics/zones/groups). `Document::rewrite` (`kb_tx_put`) keys by UUID, so
    /// top-level UUID changes cannot be applied in-place without index-based replacement.
    pub top_level_duplicates: usize,
    pub modified_items: Vec<Sexpr>,
}

fn uuid_field_key(node: &Sexpr) -> Option<&'static str> {
    if node.get("uuid").is_some() {
        Some("uuid")
    } else if node.get("tstamp").is_some() {
        Some("tstamp")
    } else if matches!(node.key(), "group" | "generated") && node.get("id").is_some() {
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

fn is_footprint_tag(tag: &str) -> bool {
    matches!(tag, "footprint" | "module")
}

fn is_track_tag(tag: &str) -> bool {
    matches!(tag, "segment" | "arc" | "via")
}

/// Top-level board items visited in `BOARD::RepairDuplicateItemUuids()` Pass 5
/// (`board.cpp:2382-2396`, everything in `GetItemSet()` other than footprints and tracks).
fn is_other_board_item_tag(tag: &str) -> bool {
    matches!(
        tag,
        "gr_line"
            | "gr_rect"
            | "gr_circle"
            | "gr_arc"
            | "gr_poly"
            | "gr_curve"
            | "gr_ellipse"
            | "gr_ellipse_arc"
            | "gr_text"
            | "gr_text_box"
            | "dimension"
            | "zone"
            | "group"
            | "table"
            | "barcode"
            | "image"
            | "target"
            | "point"
            | "generated"
            | "pcb_constraint"
            | "constraint"
    )
}

/// Footprint child priority buckets (`board.cpp:2363-2379`):
/// 2 = Reference, 3 = Value, 4 = other properties & graphics, 5 = 3D models, 6 = zones, 7 = groups.
/// (Pads are handled earlier in Pass 2 across all footprints.)
fn fp_child_priority(child: &Sexpr) -> Option<u8> {
    match child.key() {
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

/// Repair duplicate item UUIDs in a `.kicad_pcb` S-expression, following
/// `BOARD::RepairDuplicateItemUuids()` (`board.cpp:2327-2398`).
pub(super) fn repair_board_sexpr(board: &Sexpr) -> Result<RepairBoardResult, String> {
    if board.key() != "kicad_pcb" {
        return Err("Document is not a KiCad board.".into());
    }

    let mut next = board.clone();
    let mut reserved: HashSet<String> = HashSet::new();

    // Pre-reserve every existing UUID across all board and footprint items so newly generated
    // UUIDs never collide with items visited later.
    for top in next.items().iter().skip(1) {
        let key = top.key();
        if is_footprint_tag(key) {
            if let Some(u) = item_uuid_lower(top) {
                reserved.insert(u);
            }
            for child in top.items().iter().skip(1) {
                if (child.key() == "pad" || fp_child_priority(child).is_some())
                    && let Some(u) = item_uuid_lower(child)
                {
                    reserved.insert(u);
                }
            }
        } else if (is_track_tag(key) || is_other_board_item_tag(key))
            && let Some(u) = item_uuid_lower(top)
        {
            reserved.insert(u);
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut duplicates = 0usize;
    let mut top_level_duplicates = 0usize;
    let mut modified_top: BTreeSet<usize> = BTreeSet::new();

    let fp_indices: Vec<usize> = next
        .items()
        .iter()
        .enumerate()
        .skip(1)
        .filter_map(|(i, n)| is_footprint_tag(n.key()).then_some(i))
        .collect();
    let track_indices: Vec<usize> = next
        .items()
        .iter()
        .enumerate()
        .skip(1)
        .filter_map(|(i, n)| is_track_tag(n.key()).then_some(i))
        .collect();
    let other_indices: Vec<usize> = next
        .items()
        .iter()
        .enumerate()
        .skip(1)
        .filter_map(|(i, n)| is_other_board_item_tag(n.key()).then_some(i))
        .collect();

    // Pass 1: Top-level footprints claim their UUIDs first.
    for &idx in &fp_indices {
        let Some(u) = item_uuid_lower(&next.items()[idx]) else {
            continue;
        };
        if !seen.insert(u) {
            let fresh = next_unique_uuid(&mut reserved);
            seen.insert(fresh.to_ascii_lowercase());
            set_item_uuid(&mut next.items_mut()[idx], &fresh);
            modified_top.insert(idx);
            duplicates += 1;
            top_level_duplicates += 1;
        }
    }

    // Pass 2: Pads inside every footprint.
    for &fp_idx in &fp_indices {
        let pad_indices: Vec<usize> = next.items()[fp_idx]
            .items()
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(|(i, c)| (c.key() == "pad").then_some(i))
            .collect();
        for p_idx in pad_indices {
            let Some(u) = item_uuid_lower(&next.items()[fp_idx].items()[p_idx]) else {
                continue;
            };
            if !seen.insert(u) {
                let fresh = next_unique_uuid(&mut reserved);
                seen.insert(fresh.to_ascii_lowercase());
                set_item_uuid(&mut next.items_mut()[fp_idx].items_mut()[p_idx], &fresh);
                modified_top.insert(fp_idx);
                duplicates += 1;
            }
        }
    }

    // Pass 3: Top-level tracks, arcs, and vias.
    for &idx in &track_indices {
        let Some(u) = item_uuid_lower(&next.items()[idx]) else {
            continue;
        };
        if !seen.insert(u) {
            let fresh = next_unique_uuid(&mut reserved);
            seen.insert(fresh.to_ascii_lowercase());
            set_item_uuid(&mut next.items_mut()[idx], &fresh);
            modified_top.insert(idx);
            duplicates += 1;
            top_level_duplicates += 1;
        }
    }

    // Pass 4: Remaining items inside each footprint (Reference -> Value -> graphics -> models -> zones -> groups).
    for &fp_idx in &fp_indices {
        for prio in 2..=7u8 {
            let child_indices: Vec<usize> = next.items()[fp_idx]
                .items()
                .iter()
                .enumerate()
                .skip(1)
                .filter_map(|(i, c)| (fp_child_priority(c) == Some(prio)).then_some(i))
                .collect();
            for c_idx in child_indices {
                let Some(u) = item_uuid_lower(&next.items()[fp_idx].items()[c_idx]) else {
                    continue;
                };
                if !seen.insert(u) {
                    let fresh = next_unique_uuid(&mut reserved);
                    seen.insert(fresh.to_ascii_lowercase());
                    set_item_uuid(&mut next.items_mut()[fp_idx].items_mut()[c_idx], &fresh);
                    modified_top.insert(fp_idx);
                    duplicates += 1;
                }
            }
        }
    }

    // Pass 5: Everything else owned by the board.
    for &idx in &other_indices {
        let Some(u) = item_uuid_lower(&next.items()[idx]) else {
            continue;
        };
        if !seen.insert(u) {
            let fresh = next_unique_uuid(&mut reserved);
            seen.insert(fresh.to_ascii_lowercase());
            set_item_uuid(&mut next.items_mut()[idx], &fresh);
            modified_top.insert(idx);
            duplicates += 1;
            top_level_duplicates += 1;
        }
    }

    let modified_items: Vec<Sexpr> = modified_top
        .iter()
        .map(|&idx| next.items()[idx].clone())
        .collect();

    Ok(RepairBoardResult {
        board: next,
        duplicates,
        top_level_duplicates,
        modified_items,
    })
}

impl KicadBloodPane {
    pub(super) fn repair_board(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Repair Board is only available on boards.".into());
        }
        // Hold person_turn across snapshot and apply so no agent turn can race in between.
        let _turn = crate::engine::person_turn();
        let (sheet, _) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }

        let text = sheet.doc.text()?;
        let board = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let repaired = repair_board_sexpr(&board)?;
        if repaired.duplicates == 0 {
            self.message = Some("No board problems found.".into());
            return Ok(());
        }

        if repaired.top_level_duplicates > 0 {
            let n = repaired.top_level_duplicates;
            return Err(if n == 1 {
                "1 track or other board item shares an ID. Repair Board can't fix this yet; nothing was changed.".into()
            } else {
                format!(
                    "{n} tracks or other board items share an ID. Repair Board can't fix these yet; nothing was changed."
                )
            });
        }

        if !repaired.modified_items.is_empty() {
            sheet.doc.rewrite("Repair board", &repaired.modified_items)?;
            sheet.refresh()?;
        }

        self.message = Some(format!(
            "{} potential problem{} repaired ({} duplicate ID{} replaced).",
            repaired.duplicates,
            if repaired.duplicates == 1 { "" } else { "s" },
            repaired.duplicates,
            if repaired.duplicates == 1 { "" } else { "s" },
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn healthy_kicad10_board_without_net_declarations_reports_zero_problems() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (version 20260206)
                (segment (start 0 0) (end 5 0) (width 0.25) (layer "F.Cu") (net "GND") (uuid "11111111-1111-4111-8111-111111111111"))
                (footprint "Demo:R"
                    (uuid "22222222-2222-4222-8222-222222222222")
                    (property "Reference" "R1" (at 0 -1 0) (layer "F.SilkS") (uuid "33333333-3333-4333-8333-333333333333"))
                    (property "Value" "10k" (at 0 1 0) (layer "F.Fab") (uuid "44444444-4444-4444-8444-444444444444"))
                    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "GND") (uuid "55555555-5555-4555-8555-555555555555"))))"#,
        )
        .unwrap();

        let res = repair_board_sexpr(&board).unwrap();
        assert_eq!(res.duplicates, 0);
        assert_eq!(res.top_level_duplicates, 0);
        assert!(res.modified_items.is_empty());
    }

    #[test]
    fn repairs_board_duplicates_in_kicad_priority_order_and_flags_top_level_dups() {
        // Priority order:
        // 1. Footprint keeps "aaaa" over graphic
        // 2. Pad keeps "bbbb" over segment
        // 3. Pad 2 keeps "cccc" over segment and group
        // 4. Reference keeps "dddd" over Value and board zone
        let board = sexpr::parse(
            r#"(kicad_pcb
                (version 20260206)
                (gr_line (start 0 0) (end 1 1) (layer "F.SilkS") (uuid "AAAA"))
                (zone (net "GND") (layer "F.Cu") (uuid "dddd"))
                (segment (start 0 0) (end 5 0) (width 0.25) (layer "F.Cu") (net "GND") (uuid "BBBB"))
                (segment (start 5 0) (end 10 0) (width 0.25) (layer "F.Cu") (net "GND") (uuid "cccc"))
                (footprint "Demo:R"
                    (uuid "aaaa")
                    (property "Value" "10k" (at 0 1 0) (layer "F.Fab") (uuid "DDDD"))
                    (property "Reference" "R1" (at 0 -1 0) (layer "F.SilkS") (uuid "dddd"))
                    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "GND") (uuid "bbbb"))
                    (pad "2" smd rect (at 2 0) (size 1 1) (layers "F.Cu") (net "SIG") (uuid "cccc"))
                    (group "G" (id "CCCC") (members "bbbb"))))"#,
        )
        .unwrap();

        let res = repair_board_sexpr(&board).unwrap();
        // 6 total duplicates: 4 top-level (gr_line, zone, 2 segments) + 2 footprint children (Value, group).
        assert_eq!(res.duplicates, 6);
        assert_eq!(res.top_level_duplicates, 4);

        // Verify winners kept their exact UUIDs.
        let fp = res.board.get("footprint").unwrap();
        assert_eq!(fp.get("uuid").unwrap().arg(0), "aaaa");
        let pads: Vec<_> = fp.all("pad").collect();
        assert_eq!(pads[0].get("uuid").unwrap().arg(0), "bbbb");
        assert_eq!(pads[1].get("uuid").unwrap().arg(0), "cccc");
        let props: Vec<_> = fp.all("property").collect();
        let ref_p = props.iter().find(|p| p.arg(0) == "Reference").unwrap();
        let val_p = props.iter().find(|p| p.arg(0) == "Value").unwrap();
        assert_eq!(ref_p.get("uuid").unwrap().arg(0), "dddd");
        assert_ne!(val_p.get("uuid").unwrap().arg(0).to_ascii_lowercase(), "dddd");

        // Second pass must be a clean no-op!
        let second = repair_board_sexpr(&res.board).unwrap();
        assert_eq!(second.duplicates, 0);
        assert_eq!(second.top_level_duplicates, 0);
        assert!(second.modified_items.is_empty());
    }

    #[test]
    fn real_engine_repairs_footprint_child_duplicates_and_undoes_to_exact_bytes() {
        let dir = std::env::temp_dir().join(format!("bp-repair-board-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("child_dups.kicad_pcb");
        let content = r#"(kicad_pcb
	(version 20241229)
	(generator "pcbnew")
	(generator_version "9.0")
	(general (thickness 1.6))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(31 "B.Cu" signal)
		(37 "F.SilkS" user "F.Silkscreen")
		(49 "F.Fab" user)
	)
	(setup (pad_to_mask_clearance 0))
	(net 0 "")
	(net 1 "GND")
	(footprint "Demo:R"
		(layer "F.Cu")
		(uuid "11111111-1111-4111-8111-111111111111")
		(at 10 10)
		(property "Reference" "R1"
			(at 0 -1 0)
			(layer "F.SilkS")
			(uuid "22222222-2222-4222-8222-222222222222")
			(effects (font (size 1 1) (thickness 0.15)))
		)
		(property "Value" "10k"
			(at 0 1 0)
			(layer "F.Fab")
			(uuid "22222222-2222-4222-8222-222222222222")
			(effects (font (size 1 1) (thickness 0.15)))
		)
		(fp_line (start -1 -1) (end 1 -1) (stroke (width 0.12) (type solid)) (layer "F.SilkS") (uuid "33333333-3333-4333-8333-333333333333"))
		(pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "GND") (uuid "33333333-3333-4333-8333-333333333333"))
	)
)
"#;
        std::fs::write(&path, content).unwrap();

        let mut doc = crate::engine::Document::open(&path).unwrap();
        let before = doc.text().unwrap();
        let tree = sexpr::parse(&before).unwrap();
        let res = repair_board_sexpr(&tree).unwrap();
        assert_eq!(res.duplicates, 2);
        assert_eq!(res.top_level_duplicates, 0);
        assert_eq!(res.modified_items.len(), 1);

        doc.rewrite("Repair board", &res.modified_items).unwrap();
        let after = doc.text().unwrap();
        let after_tree = sexpr::parse(&after).unwrap();
        let second = repair_board_sexpr(&after_tree).unwrap();
        assert_eq!(second.duplicates, 0);
        assert_eq!(second.top_level_duplicates, 0);

        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
