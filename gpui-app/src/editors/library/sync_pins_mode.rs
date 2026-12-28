//! Symbol Editor Synchronized Pins Mode
//! (`eeschema.SymbolLibraryControl.toggleSyncedPinsMode`, `symbol_editor_control.cpp:790`,
//! `symbol_edit_frame.cpp:1428-1431`, `symbol_editor_move_tool.cpp:187-222`,
//! `symbol_editor_edit_tool.cpp:706-731`, `symbol_editor_pin_tool.cpp:115-380`).

use std::collections::{BTreeSet, HashSet};

use crate::editors::sexpr::{Sexpr, list, quote};

use super::{id, node};

fn mm_to_iu(mm: f64) -> i64 {
    (mm * 10_000.0).round() as i64
}

fn angle_key(deg: f64) -> i64 {
    (deg.rem_euclid(360.0) * 10.0).round() as i64 % 3600
}

fn sub_unit_style(sub: &Sexpr) -> Option<(u32, u32)> {
    if sub.key() != "symbol" {
        return None;
    }
    let name = sub.arg(0);
    let parts: Vec<&str> = name.rsplitn(3, '_').collect();
    if parts.len() == 3
        && let (Ok(style), Ok(unit)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>())
    {
        return Some((unit, style));
    }
    None
}

fn pin_is_hidden(pin: &Sexpr) -> bool {
    pin.items().iter().skip(1).any(|c| match c {
        Sexpr::Atom(tok) => tok == "hide",
        Sexpr::List(_) => c.key() == "hide" && c.arg(0) != "no",
    })
}

/// True when the symbol carries `(property [private] "ki_locked" ...)`
/// (`sch_io_kicad_sexpr_lib_cache.cpp:534`).
pub(super) fn has_ki_locked(cell: &Sexpr) -> bool {
    cell.all("property").any(|p| {
        let shifted = matches!(p.items().get(1), Some(Sexpr::Atom(tok)) if tok == "private");
        p.arg(usize::from(shifted)) == "ki_locked"
    })
}

/// Highest unit number across sub-symbols (minimum 1).
pub(super) fn symbol_unit_count(cell: &Sexpr) -> u32 {
    cell.all("symbol")
        .filter_map(sub_unit_style)
        .map(|(u, _)| u)
        .max()
        .unwrap_or(1)
        .max(1)
}

/// KiCad `SYMBOL_EDIT_FRAME::SynchronizePins()` (`symbol_edit_frame.cpp:1428-1431`):
/// active only when the setting is enabled, the symbol is not derived, has >1 units,
/// and its units are interchangeable (not `ki_locked`).
pub(super) fn is_sync_pins_active(cell: &Sexpr, enabled: bool) -> bool {
    enabled
        && cell.get("extends").is_none()
        && symbol_unit_count(cell) > 1
        && !has_ki_locked(cell)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SyncOp {
    /// `symbol_editor_move_tool.cpp:200-217`: pos, angle, body_style, type, name.
    Move,
    /// `symbol_editor_edit_tool.cpp:706-731`: pos, body_style, type, name (no angle).
    Delete,
    /// `symbol_editor_pin_tool.cpp:115-`: pos, angle, type, visibility, name (any body_style).
    Property,
}

#[derive(Clone, Debug)]
struct PinInfo {
    x_iu: i64,
    y_iu: i64,
    angle: i64,
    style: u32,
    etype: String,
    name: String,
    hidden: bool,
}

fn pin_info(pin: &Sexpr, style: u32) -> Option<PinInfo> {
    if pin.key() != "pin" {
        return None;
    }
    let at = pin.get("at")?;
    let x = at.num(0)?;
    let y = at.num(1)?;
    let a = at.num(2).unwrap_or(0.0);
    Some(PinInfo {
        x_iu: mm_to_iu(x),
        y_iu: mm_to_iu(y),
        angle: angle_key(a),
        style,
        etype: pin.arg(0),
        name: pin.get("name").map(|n| n.arg(0)).unwrap_or_default(),
        hidden: pin_is_hidden(pin),
    })
}

fn pins_match(a: &PinInfo, b: &PinInfo, op: SyncOp) -> bool {
    match op {
        SyncOp::Move => {
            a.x_iu == b.x_iu
                && a.y_iu == b.y_iu
                && a.angle == b.angle
                && a.style == b.style
                && a.etype == b.etype
                && a.name == b.name
        }
        SyncOp::Delete => {
            a.x_iu == b.x_iu
                && a.y_iu == b.y_iu
                && a.style == b.style
                && a.etype == b.etype
                && a.name == b.name
        }
        SyncOp::Property => {
            a.x_iu == b.x_iu
                && a.y_iu == b.y_iu
                && a.angle == b.angle
                && a.etype == b.etype
                && a.hidden == b.hidden
                && a.name == b.name
        }
    }
}

/// Whether `field_label` propagates to a synchronized sibling in a DIFFERENT body style
/// (`symbol_editor_pin_tool.cpp:115-`: orientation, type, visibility, name, text sizes only;
/// NOT length, position, shape, or number).
pub(super) fn field_propagates_across_body_style(field_label: &str) -> bool {
    matches!(
        field_label,
        "Angle" | "Type" | "Hidden" | "Name" | "Number size" | "Name size"
    )
}

/// Find synchronized sibling pin IDs for `pin_id` under `op`.
/// Includes unit 0 (common pins) in both directions and tracks `got_units` by unit alone
/// (`symbol_editor_move_tool.cpp:200-217`, `edit_tool.cpp:706-731`,
/// `symbol_editor_pin_tool.cpp:117-148, 179`), so at most one match per other unit is ever
/// returned (never another body style of `cur_unit` and never two styles of the same unit).
/// For `SyncOp::Move`, skips candidates already in `already_taken` so stacked pins (e.g. two
/// VCC pins on the same spot in units 1 and 2) each claim their own sibling (`move_tool.cpp:213`).
/// For `SyncOp::Property`, intentionally scans `cur_style` before other styles (named deviation
/// from KiCad's single drawing-order pass) so editing length/position/shape on a style-2 pin
/// stays synced with unit 2's style-2 pin instead of stalling on unit 2's style-1 pin.
pub(super) fn find_synced_pins(
    cell: &Sexpr,
    pin_id: u64,
    op: SyncOp,
    already_taken: Option<&BTreeSet<u64>>,
) -> Vec<(u64, bool)> {
    let outer = (pin_id >> 32) as usize;
    let Some(sub) = cell.items().get(outer) else {
        return Vec::new();
    };
    let Some((cur_unit, cur_style)) = sub_unit_style(sub) else {
        return Vec::new();
    };
    let Some(cur_pin) = node(cell, pin_id) else {
        return Vec::new();
    };
    let Some(want) = pin_info(cur_pin, cur_style) else {
        return Vec::new();
    };

    let mut got_units: HashSet<u32> = HashSet::new();
    got_units.insert(cur_unit);

    let mut out = Vec::new();
    let style_passes: &[bool] = if op == SyncOp::Property {
        &[true, false]
    } else {
        &[true]
    };
    for &want_same_style in style_passes {
        for (o, child) in cell.items().iter().enumerate() {
            let Some((u, s)) = sub_unit_style(child) else {
                continue;
            };
            if (s == cur_style) != want_same_style || got_units.contains(&u) {
                continue;
            }
            for (i, item) in child.items().iter().enumerate() {
                let cand_id = id(o, i);
                if already_taken.is_some_and(|taken| taken.contains(&cand_id)) {
                    continue;
                }
                if let Some(cand) = pin_info(item, s)
                    && pins_match(&want, &cand, op)
                {
                    out.push((cand_id, s == cur_style));
                    got_units.insert(u);
                    break;
                }
            }
        }
    }
    out
}

/// Expand `ids` with synchronized sibling pins for `SyncOp::Move` or `SyncOp::Delete`.
pub(super) fn expanded_synced_selection(
    cell: &Sexpr,
    ids: &BTreeSet<u64>,
    enabled: bool,
    op: SyncOp,
) -> BTreeSet<u64> {
    if !is_sync_pins_active(cell, enabled) {
        return ids.clone();
    }
    let mut out = ids.clone();
    for &pin_id in ids {
        let taken = (op == SyncOp::Move).then_some(&out);
        let found = find_synced_pins(cell, pin_id, op, taken);
        for (sib, _) in found {
            out.insert(sib);
        }
    }
    out
}

/// Expand `ids` for a pin property edit (`field_label`), excluding `"Number"` and filtering
/// cross-body-style siblings to KiCad's cross-style field subset (`pin_tool.cpp:115-`).
pub(super) fn expanded_synced_property_targets(
    cell: &Sexpr,
    ids: &BTreeSet<u64>,
    field_label: &str,
    enabled: bool,
) -> BTreeSet<u64> {
    if !is_sync_pins_active(cell, enabled) || field_label == "Number" {
        return ids.clone();
    }
    let allow_cross_style = field_propagates_across_body_style(field_label);
    let mut out = ids.clone();
    for &pin_id in ids {
        for (sib, same_style) in find_synced_pins(cell, pin_id, SyncOp::Property, None) {
            if same_style || allow_cross_style {
                out.insert(sib);
            }
        }
    }
    out
}

/// KiCad unit letter (`1 -> "A"`, `2 -> "B"`, ..., `26 -> "Z"`, `27 -> "AA"`).
fn unit_letter(unit: u32) -> String {
    let mut n = unit;
    let mut chars = Vec::new();
    while n > 0 {
        let rem = ((n - 1) % 26) as u8;
        chars.push((b'A' + rem) as char);
        n = (n - 1) / 26;
    }
    chars.into_iter().rev().collect()
}

/// KiCad `SYMBOL_EDITOR_PIN_TOOL::PlacePin` occupied-position check
/// (`symbol_editor_pin_tool.cpp:252-285`): when Synchronized Pins Mode is active, returns
/// `Some(unit)` if any existing pin in the same or common body style (`s == 0 || s == style`)
/// already occupies `pos` (at 100 nm IU precision).
pub(super) fn occupied_pin_unit(
    cell: &Sexpr,
    pos: [f64; 2],
    style: u32,
    enabled: bool,
) -> Option<u32> {
    if !is_sync_pins_active(cell, enabled) {
        return None;
    }
    let want_x = mm_to_iu(pos[0]);
    let want_y = mm_to_iu(pos[1]);
    for child in cell.items() {
        let Some((u, s)) = sub_unit_style(child) else {
            continue;
        };
        if s != 0 && s != style {
            continue;
        }
        for pin in child.all("pin") {
            if let Some(at) = pin.get("at")
                && let (Some(px), Some(py)) = (at.num(0), at.num(1))
                && mm_to_iu(px) == want_x
                && mm_to_iu(py) == want_y
            {
                return Some(u);
            }
        }
    }
    None
}

/// KiCad `CreateImagePins` (`symbol_editor_pin_tool.cpp:358-`):
/// clones a newly placed pin from unit `u > 0` into every other unit `ii` (`1..=unit_count`)
/// with placeholder number `"<number>-U<letter>"` (e.g. pin `"5"` in unit 1 -> `"5-UB"`, `"5-UC"`).
/// Returns early for unit 0 (already common to all units).
pub(super) fn clone_new_pin_to_other_units(cell: &mut Sexpr, new_pin_id: u64, enabled: bool) {
    if !is_sync_pins_active(cell, enabled) {
        return;
    }
    let outer = (new_pin_id >> 32) as usize;
    let Some((pin_unit, pin_style)) = cell.items().get(outer).and_then(sub_unit_style) else {
        return;
    };
    if pin_unit == 0 {
        return;
    }
    let Some(pin_template) = node(cell, new_pin_id).filter(|n| n.key() == "pin").cloned() else {
        return;
    };
    let unit_count = symbol_unit_count(cell);
    let raw_name = cell.arg(0);
    let base_name = raw_name
        .split_once(':')
        .map_or(raw_name.as_str(), |(_, n)| n)
        .to_string();
    let orig_num = pin_template
        .get("number")
        .map(|n| n.arg(0))
        .unwrap_or_default();

    for u in 1..=unit_count {
        if u == pin_unit {
            continue;
        }
        let placeholder = format!("{orig_num}-U{}", unit_letter(u));
        let mut cloned = pin_template.clone();
        if let Some(num_node) = cloned.get_mut("number")
            && num_node.items().len() > 1
        {
            num_node.items_mut()[1] = quote(&placeholder);
        }

        let target_idx = cell
            .items()
            .iter()
            .position(|c| sub_unit_style(c) == Some((u, pin_style)));
        if let Some(idx) = target_idx {
            cell.items_mut()[idx].items_mut().push(cloned);
        } else {
            let sub = list(
                "symbol",
                [quote(&format!("{base_name}_{u}_{pin_style}")), cloned],
            );
            cell.items_mut().push(sub);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    fn triple_opamp() -> Sexpr {
        parse(
            r#"(symbol "TripleOpAmp"
                (property "Reference" "U" (at 0 0 0))
                (symbol "TripleOpAmp_0_1"
                    (pin input line (at -5.08 2.54 0) (length 2.54) (name "+") (number "99"))
                )
                (symbol "TripleOpAmp_1_1"
                    (pin input line (at -5.08 2.54 0) (length 2.54) (name "+") (number "3"))
                    (pin output line (at 5.08 0 180) (length 2.54) (name "OUT") (number "1"))
                )
                (symbol "TripleOpAmp_2_1"
                    (pin input line (at -5.08 2.54 0) (length 2.54) (name "+") (number "5"))
                    (pin output line (at 5.08 0 90) (length 2.54) (name "OUT") (number "7"))
                )
                (symbol "TripleOpAmp_2_2"
                    (pin input line (at -5.08 2.54 0) (length 2.54) (name "+") (number "5"))
                )
                (symbol "TripleOpAmp_3_1"
                    (pin input line (at -5.08 2.54 0) (length 2.54) (name "+") (number "10"))
                )
            )"#,
        )
        .unwrap()
    }

    #[test]
    fn active_guard_respects_enabled_unit_count_extends_and_ki_locked() {
        let sym = triple_opamp();
        assert!(is_sync_pins_active(&sym, true));
        assert!(!is_sync_pins_active(&sym, false));

        let locked = parse(
            r#"(symbol "Locked" (property "ki_locked" "") (symbol "Locked_1_1") (symbol "Locked_2_1"))"#,
        )
        .unwrap();
        assert!(!is_sync_pins_active(&locked, true));

        let single = parse(r#"(symbol "Single" (symbol "Single_1_1"))"#).unwrap();
        assert!(!is_sync_pins_active(&single, true));

        let derived = parse(
            r#"(symbol "Child" (extends "TripleOpAmp") (symbol "Child_1_1") (symbol "Child_2_1"))"#,
        )
        .unwrap();
        assert!(!is_sync_pins_active(&derived, true));
    }

    #[test]
    fn move_delete_and_property_matching_follow_kicad_rules_including_unit_zero() {
        let sym = triple_opamp();
        let idx = |u, s| {
            sym.items()
                .iter()
                .position(|c| sub_unit_style(c) == Some((u, s)))
                .unwrap()
        };
        let u0_plus = id(idx(0, 1), 2);
        let u1_plus = id(idx(1, 1), 2);
        let u2_plus = id(idx(2, 1), 2);
        let u2_s2_plus = id(idx(2, 2), 2);
        let u3_plus = id(idx(3, 1), 2);
        let u1_out = id(idx(1, 1), 3);
        let u2_out = id(idx(2, 1), 3);

        // Move: matches same body style + angle, INCLUDING unit 0.
        let mv = expanded_synced_selection(&sym, &[u1_plus].into(), true, SyncOp::Move);
        assert_eq!(mv, [u0_plus, u1_plus, u2_plus, u3_plus].into());

        // Move on OUT: unit 2 OUT is at 90° (vs 180°), so Move does NOT match it.
        let mv_out = expanded_synced_selection(&sym, &[u1_out].into(), true, SyncOp::Move);
        assert_eq!(mv_out, [u1_out].into());

        // Delete on OUT: ignores orientation, so Delete DOES match unit 2 OUT.
        let del_out = expanded_synced_selection(&sym, &[u1_out].into(), true, SyncOp::Delete);
        assert_eq!(del_out, [u1_out, u2_out].into());

        // Property edit: at most ONE match per other unit (prefers same style, never targets
        // two styles of unit 2).
        let prop_name =
            expanded_synced_property_targets(&sym, &[u1_plus].into(), "Name", true);
        assert_eq!(prop_name, [u0_plus, u1_plus, u2_plus, u3_plus].into());
        assert!(!prop_name.contains(&u2_s2_plus));
        let prop_len =
            expanded_synced_property_targets(&sym, &[u1_plus].into(), "Length", true);
        assert_eq!(prop_len, [u0_plus, u1_plus, u2_plus, u3_plus].into());
        let prop_num =
            expanded_synced_property_targets(&sym, &[u1_plus].into(), "Number", true);
        assert_eq!(prop_num, [u1_plus].into());

        // Four identical pins 11, 12, 21, 22 in X_1_1, X_1_2, X_2_1, X_2_2:
        // editing Name on 11 targets 11 and one unit-2 pin (21), never 12 or 22.
        let quad = parse(
            r#"(symbol "X"
                (symbol "X_1_1" (pin input line (at 0 0 0) (length 2.54) (name "A") (number "11")))
                (symbol "X_1_2" (pin input line (at 0 0 0) (length 2.54) (name "A") (number "12")))
                (symbol "X_2_1" (pin input line (at 0 0 0) (length 2.54) (name "A") (number "21")))
                (symbol "X_2_2" (pin input line (at 0 0 0) (length 2.54) (name "A") (number "22")))
            )"#,
        )
        .unwrap();
        let q = |u, s| {
            let o = quad
                .items()
                .iter()
                .position(|c| sub_unit_style(c) == Some((u, s)))
                .unwrap();
            id(o, 2)
        };
        let p11 = q(1, 1);
        let p12 = q(1, 2);
        let p21 = q(2, 1);
        let p22 = q(2, 2);
        let res = expanded_synced_property_targets(&quad, &[p11].into(), "Name", true);
        assert_eq!(res, [p11, p21].into());
        assert!(!res.contains(&p12));
        assert!(!res.contains(&p22));
        // Named same-style-first deviation: editing Length on style-2 pin 12 keeps 12 and 22 together.
        let res12 = expanded_synced_property_targets(&quad, &[p12].into(), "Length", true);
        assert_eq!(res12, [p12, p22].into());

        // Stacked pins on the same spot: Move takes both unit-2 siblings (1,2 -> 1,2,3,4),
        // Delete takes one (1,2 -> 1,2,3), matching KiCad move_tool.cpp:213 / edit_tool.cpp:706.
        let stacked = parse(
            r#"(symbol "Stacked"
                (symbol "Stacked_1_1"
                    (pin power_in line (at 0 5.08 270) (length 2.54) (name "VCC") (number "1"))
                    (pin power_in line (at 0 5.08 270) (length 2.54) (name "VCC") (number "2"))
                )
                (symbol "Stacked_2_1"
                    (pin power_in line (at 0 5.08 270) (length 2.54) (name "VCC") (number "3"))
                    (pin power_in line (at 0 5.08 270) (length 2.54) (name "VCC") (number "4"))
                )
            )"#,
        )
        .unwrap();
        let (s1, s2, s3, s4) = (id(2, 2), id(2, 3), id(3, 2), id(3, 3));
        assert_eq!(
            expanded_synced_selection(&stacked, &[s1, s2].into(), true, SyncOp::Move),
            [s1, s2, s3, s4].into()
        );
        assert_eq!(
            expanded_synced_selection(&stacked, &[s1, s2].into(), true, SyncOp::Delete),
            [s1, s2, s3].into()
        );

        // When unit 2 only has a match in style 2, Name crosses body style while Length does not.
        let cross = parse(
            r#"(symbol "X"
                (symbol "X_1_1" (pin input line (at 0 0 0) (length 2.54) (name "A") (number "11")))
                (symbol "X_2_2" (pin input line (at 0 0 0) (length 2.54) (name "A") (number "22")))
            )"#,
        )
        .unwrap();
        let c11 = id(2, 2);
        let c22 = id(3, 2);
        assert_eq!(
            expanded_synced_property_targets(&cross, &[c11].into(), "Name", true),
            [c11, c22].into()
        );
        assert_eq!(
            expanded_synced_property_targets(&cross, &[c11].into(), "Length", true),
            [c11].into()
        );
    }

    #[test]
    fn create_image_pins_uses_kicad_u_letter_placeholders() {
        let mut sym = triple_opamp();
        let u1_idx = sym
            .items()
            .iter()
            .position(|c| sub_unit_style(c) == Some((1, 1)))
            .unwrap();
        let new_pin = parse(
            r#"(pin input line (at -5.08 -2.54 0) (length 2.54) (name "-") (number "5"))"#,
        )
        .unwrap();
        sym.items_mut()[u1_idx].items_mut().push(new_pin);
        let new_id = id(u1_idx, sym.items()[u1_idx].items().len() - 1);

        clone_new_pin_to_other_units(&mut sym, new_id, true);

        let num_in = |u: u32| {
            sym.all("symbol")
                .find(|c| sub_unit_style(c) == Some((u, 1)))
                .unwrap()
                .all("pin")
                .find(|p| p.get("name").is_some_and(|n| n.arg(0) == "-"))
                .unwrap()
                .get("number")
                .unwrap()
                .arg(0)
        };
        assert_eq!(num_in(1), "5");
        assert_eq!(num_in(2), "5-UB");
        assert_eq!(num_in(3), "5-UC");
    }

    #[test]
    fn occupied_pin_unit_detects_same_and_common_body_style_only_when_sync_active() {
        let sym = parse(
            r#"(symbol "Occ"
                (symbol "Occ_0_0"
                    (pin power_in line (at 0 10 270) (length 2.54) (name "VCC") (number "8"))
                )
                (symbol "Occ_1_1"
                    (pin input line (at -5.08 2.54 0) (length 2.54) (name "A") (number "1"))
                )
                (symbol "Occ_2_1"
                    (pin output line (at 5.08 0 180) (length 2.54) (name "Y") (number "2"))
                )
                (symbol "Occ_2_2"
                    (pin input line (at -10 0 0) (length 2.54) (name "ALT") (number "3"))
                )
            )"#,
        )
        .unwrap();

        // Same body style in unit 2.
        assert_eq!(occupied_pin_unit(&sym, [5.08, 0.0], 1, true), Some(2));
        // Same body style in unit 1.
        assert_eq!(occupied_pin_unit(&sym, [-5.08, 2.54], 1, true), Some(1));
        // Common body style (0) matches style 1 and style 2.
        assert_eq!(occupied_pin_unit(&sym, [0.0, 10.0], 1, true), Some(0));
        assert_eq!(occupied_pin_unit(&sym, [0.0, 10.0], 2, true), Some(0));
        // Pin only in style 2 is NOT an obstacle for style 1, IS for style 2.
        assert_eq!(occupied_pin_unit(&sym, [-10.0, 0.0], 1, true), None);
        assert_eq!(occupied_pin_unit(&sym, [-10.0, 0.0], 2, true), Some(2));
        // Empty spot.
        assert_eq!(occupied_pin_unit(&sym, [20.0, 20.0], 1, true), None);
        // Disabled sync mode: never blocks.
        assert_eq!(occupied_pin_unit(&sym, [5.08, 0.0], 1, false), None);
    }
}
