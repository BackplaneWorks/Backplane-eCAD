//! KiCad-parity Schematic Align Items to Grid (`sch_item_alignment.cpp` + `sch_move_tool.cpp`).
//!
//! - Wires, buses, and polylines snap each endpoint independently (order-independent).
//! - Symbols vote by connection-point (`Part::Pin`) shift (tie-break: minimum movement;
//!   falls back to symbol origin if pinless).
//! - Hierarchical sheets snap top-left and bottom-right independently (resizing to at least
//!   one grid step), shifting properties and clamping/snapping sheet pins to their edges.
//! - Unselected connected wires, buses, labels, junctions, no-connects, and bus entries
//!   follow moved endpoints and pins in the same single undoable batch.
use super::board_edits::{Batch, points, shift};
use super::sheet_drag::Part;
use super::*;
use crate::editors::sexpr::{Sexpr, list, num};
use std::collections::{HashMap, HashSet};

const EPS: f64 = 1e-6;
const EDGE_EPS: f64 = 1e-4;

fn nm_key(p: XY) -> (i64, i64) {
    ((p[0] * 1e6).round() as i64, (p[1] * 1e6).round() as i64)
}

fn snap_1d(v: f64, grid_mm: f64, origin: f64) -> f64 {
    let s = ((v - origin) / grid_mm).round() * grid_mm + origin;
    (s * 1e6).round() / 1e6 + 0.0
}

fn snap_xy(p: XY, grid_mm: f64, origin: XY) -> XY {
    [snap_1d(p[0], grid_mm, origin[0]), snap_1d(p[1], grid_mm, origin[1])]
}

fn moved_by(a: XY, b: XY) -> bool {
    (a[0] - b[0]).abs() > EPS || (a[1] - b[1]).abs() > EPS
}

fn pts_of(n: &Sexpr) -> Vec<XY> {
    n.get("pts")
        .into_iter()
        .flat_map(|p| p.all("xy"))
        .filter_map(|xy| Some([xy.num(0)?, xy.num(1)?]))
        .collect()
}

fn set_xy_pair(n: &mut Sexpr, key: &str, p: XY) {
    if let Some(child) = n.get_mut(key) {
        let items = child.items_mut();
        if items.len() >= 3 {
            items[1] = num(p[0]);
            items[2] = num(p[1]);
        }
    } else {
        n.set(list(key, [num(p[0]), num(p[1])]));
    }
}

/// Choose the symbol translation delta by voting across its pin snap deltas in connection
/// order (matching KiCad `sch_item_alignment.cpp:287-306`): updates only on strict `count > max_count`,
/// so the first shift to reach the winning count wins. Empty connections return `None` (zero shift).
fn vote_pin_delta(pins: &[XY], grid_mm: f64, origin: XY) -> Option<XY> {
    if pins.is_empty() {
        return None;
    }
    let mut counts: HashMap<(i64, i64), usize> = HashMap::new();
    let mut best_count = 0usize;
    let mut best_delta = [0.0, 0.0];
    for &p in pins {
        let to = snap_xy(p, grid_mm, origin);
        let d = [to[0] - p[0], to[1] - p[1]];
        let count = counts.entry(nm_key(d)).or_insert(0);
        *count += 1;
        if *count > best_count {
            best_count = *count;
            best_delta = d;
        }
    }
    Some(best_delta)
}

/// Pure planner for schematic Align Items to Grid. Returns all modified `Sexpr` nodes
/// (selected items plus any unselected connected items dragged along) for one `Batch`.
pub(crate) fn plan_schematic_align(
    all_items: &[(u64, Sexpr)],
    pins_by_symbol: &HashMap<u64, Vec<XY>>,
    selected: &[u64],
    grid_mm: f64,
    grid_origin: XY,
) -> R<Vec<Sexpr>> {
    if selected.is_empty() {
        return Err("Align Items to Grid requires at least 1 selected item (have 0)".into());
    }
    if !grid_mm.is_finite() || grid_mm <= 0.0 {
        return Err("Align Items to Grid requires a positive grid size".into());
    }

    let by_id: HashMap<u64, &Sexpr> = all_items.iter().map(|(id, n)| (*id, n)).collect();
    let selected_set: HashSet<u64> = selected.iter().copied().collect();
    // Pre-collect unselected wires/buses so sheet pins wired orthogonally to an unselected
    // external wire preserve their orthogonal axis (KiCad sch_item_alignment.cpp:214-259).
    let unselected_wires: Vec<[XY; 2]> = all_items
        .iter()
        .filter(|(id, n)| !selected_set.contains(id) && matches!(n.key(), "wire" | "bus"))
        .filter_map(|(_, n)| {
            let v = pts_of(n);
            (v.len() == 2).then(|| [v[0], v[1]])
        })
        .collect();
    let has_unselected_horiz_at = |p: XY| {
        let k = nm_key(p);
        unselected_wires.iter().any(|&[a, b]| {
            (nm_key(a) == k || nm_key(b) == k) && (a[1] - b[1]).abs() < EDGE_EPS && (a[0] - b[0]).abs() > EDGE_EPS
        })
    };
    let has_unselected_vert_at = |p: XY| {
        let k = nm_key(p);
        unselected_wires.iter().any(|&[a, b]| {
            (nm_key(a) == k || nm_key(b) == k) && (a[0] - b[0]).abs() < EDGE_EPS && (a[1] - b[1]).abs() > EDGE_EPS
        })
    };
    let mut seen_selected: HashSet<u64> = HashSet::new();
    let mut moved_points: HashMap<(i64, i64), XY> = HashMap::new();
    let mut put: Vec<Sexpr> = Vec::new();

    for &id in selected {
        if !seen_selected.insert(id) {
            continue;
        }
        let Some(&orig) = by_id.get(&id) else { continue };
        let mut n = orig.clone();
        match orig.key() {
            "wire" | "bus" | "polyline" => {
                let old_pts = pts_of(&n);
                if old_pts.is_empty() {
                    continue;
                }
                let new_pts: Vec<XY> = old_pts.iter().map(|&p| snap_xy(p, grid_mm, grid_origin)).collect();
                // Avoid collapsing a 2-point wire/bus into a zero-length segment.
                if matches!(n.key(), "wire" | "bus")
                    && new_pts.len() == 2
                    && !moved_by(new_pts[0], new_pts[1])
                {
                    continue;
                }
                let mut changed = false;
                for (&from, &to) in old_pts.iter().zip(&new_pts) {
                    if moved_by(from, to) {
                        changed = true;
                        if matches!(n.key(), "wire" | "bus") {
                            moved_points.entry(nm_key(from)).or_insert(to);
                        }
                    }
                }
                if changed {
                    n.set(points(&new_pts)?);
                    put.push(n);
                }
            }
            "sheet" => {
                let (Some(tl), Some(sz)) = (n.xy("at"), n.xy("size")) else { continue };
                let br = [tl[0] + sz[0], tl[1] + sz[1]];
                let tl_new = snap_xy(tl, grid_mm, grid_origin);
                let br_new = snap_xy(br, grid_mm, grid_origin);
                let new_w = (br_new[0] - tl_new[0]).max(grid_mm);
                let new_h = (br_new[1] - tl_new[1]).max(grid_mm);
                let tl_delta = [tl_new[0] - tl[0], tl_new[1] - tl[1]];
                let mut changed = moved_by(tl, tl_new) || moved_by(sz, [new_w, new_h]);

                if moved_by(tl, tl_new) {
                    set_xy_pair(&mut n, "at", tl_new);
                }
                if moved_by(sz, [new_w, new_h]) {
                    set_xy_pair(&mut n, "size", [new_w, new_h]);
                }
                for child in n.items_mut().iter_mut().skip(1) {
                    if child.key() == "property" && moved_by(tl, tl_new) {
                        shift(child, tl_delta);
                    } else if child.key() == "pin"
                        && let Some(pin_at) = child.xy("at")
                    {
                        let on_left = (pin_at[0] - tl[0]).abs() < EDGE_EPS;
                        let on_right = (pin_at[0] - br[0]).abs() < EDGE_EPS;
                        let on_top = (pin_at[1] - tl[1]).abs() < EDGE_EPS;
                        let on_bottom = (pin_at[1] - br[1]).abs() < EDGE_EPS;
                        let new_pin = if on_left {
                            let y = if has_unselected_horiz_at(pin_at) {
                                pin_at[1]
                            } else {
                                snap_1d(pin_at[1], grid_mm, grid_origin[1])
                            };
                            [tl_new[0], y.clamp(tl_new[1], tl_new[1] + new_h)]
                        } else if on_right {
                            let y = if has_unselected_horiz_at(pin_at) {
                                pin_at[1]
                            } else {
                                snap_1d(pin_at[1], grid_mm, grid_origin[1])
                            };
                            [tl_new[0] + new_w, y.clamp(tl_new[1], tl_new[1] + new_h)]
                        } else if on_top {
                            let x = if has_unselected_vert_at(pin_at) {
                                pin_at[0]
                            } else {
                                snap_1d(pin_at[0], grid_mm, grid_origin[0])
                            };
                            [x.clamp(tl_new[0], tl_new[0] + new_w), tl_new[1]]
                        } else if on_bottom {
                            let x = if has_unselected_vert_at(pin_at) {
                                pin_at[0]
                            } else {
                                snap_1d(pin_at[0], grid_mm, grid_origin[0])
                            };
                            [x.clamp(tl_new[0], tl_new[0] + new_w), tl_new[1] + new_h]
                        } else {
                            snap_xy(pin_at, grid_mm, grid_origin)
                        };
                        if moved_by(pin_at, new_pin) {
                            set_xy_pair(child, "at", new_pin);
                            moved_points.entry(nm_key(pin_at)).or_insert(new_pin);
                            changed = true;
                        }
                    }
                }
                if changed {
                    put.push(n);
                }
            }
            "symbol" => {
                let pins = pins_by_symbol.get(&id).map(Vec::as_slice).unwrap_or(&[]);
                let Some(delta) = vote_pin_delta(pins, grid_mm, grid_origin) else {
                    continue;
                };
                if moved_by([0.0, 0.0], delta) {
                    shift(&mut n, delta);
                    put.push(n);
                    for &p in pins {
                        let to = [p[0] + delta[0], p[1] + delta[1]];
                        moved_points.entry(nm_key(p)).or_insert(to);
                    }
                }
            }
            "bus_entry" => {
                let (Some(at), Some(sz)) = (n.xy("at"), n.xy("size")) else { continue };
                let to = snap_xy(at, grid_mm, grid_origin);
                if moved_by(at, to) {
                    let delta = [to[0] - at[0], to[1] - at[1]];
                    shift(&mut n, delta);
                    put.push(n);
                    moved_points.entry(nm_key(at)).or_insert(to);
                    let end = [at[0] + sz[0], at[1] + sz[1]];
                    moved_points.entry(nm_key(end)).or_insert([end[0] + delta[0], end[1] + delta[1]]);
                }
            }
            key => {
                let Some(at) = n.xy("at").or_else(|| n.xy("start")).or_else(|| n.xy("center")) else {
                    continue;
                };
                let to = snap_xy(at, grid_mm, grid_origin);
                if moved_by(at, to) {
                    let delta = [to[0] - at[0], to[1] - at[1]];
                    shift(&mut n, delta);
                    put.push(n);
                    if matches!(
                        key,
                        "label" | "global_label" | "hierarchical_label" | "junction" | "no_connect"
                    ) {
                        moved_points.entry(nm_key(at)).or_insert(to);
                    }
                }
            }
        }
    }

    // Follow unselected connected items at any moved endpoint/pin (KiCad sch_move_tool.cpp:3122-3148).
    if !moved_points.is_empty() {
        for (other_id, orig) in all_items {
            if selected_set.contains(other_id) {
                continue;
            }
            match orig.key() {
                "wire" | "bus" => {
                    let old_pts = pts_of(orig);
                    if old_pts.len() != 2 {
                        continue;
                    }
                    let mut new_pts = old_pts.clone();
                    let mut changed = false;
                    for (slot, &pt) in new_pts.iter_mut().zip(&old_pts) {
                        if let Some(&to) = moved_points.get(&nm_key(pt))
                            && moved_by(pt, to)
                        {
                            *slot = to;
                            changed = true;
                        }
                    }
                    if changed && moved_by(new_pts[0], new_pts[1]) {
                        let mut n = orig.clone();
                        n.set(points(&new_pts)?);
                        put.push(n);
                    }
                }
                "label" | "global_label" | "hierarchical_label" => {
                    if orig.get("locked").is_some_and(|l| l.arg(0) != "no") {
                        continue;
                    }
                    if let Some(at) = orig.xy("at")
                        && let Some(&to) = moved_points.get(&nm_key(at))
                        && moved_by(at, to)
                    {
                        let mut n = orig.clone();
                        shift(&mut n, [to[0] - at[0], to[1] - at[1]]);
                        put.push(n);
                    }
                }
                "junction" | "no_connect" | "bus_entry" => {
                    if let Some(at) = orig.xy("at")
                        && let Some(&to) = moved_points.get(&nm_key(at))
                        && moved_by(at, to)
                    {
                        let mut n = orig.clone();
                        shift(&mut n, [to[0] - at[0], to[1] - at[1]]);
                        put.push(n);
                    }
                }
                _ => {}
            }
        }
    }

    Ok(put)
}

impl Doc {
    pub(super) fn align_to_grid(&self, ids: &[u64], grid_mm: f64, grid_origin: XY) -> R<Batch> {
        let parts = self.parts(&[])?;
        let mut pins_by_symbol: HashMap<u64, Vec<XY>> = HashMap::new();
        for (owner_id, part) in parts {
            if let Part::Pin(at, false) = part {
                pins_by_symbol.entry(owner_id).or_default().push(at);
            }
        }
        let mut seen = HashSet::new();
        let mut all_items = Vec::new();
        for (t, &id) in self.items.iter().zip(&self.ids) {
            if t.parent != KB_NONE || !seen.insert(id) {
                continue;
            }
            if let Ok(expr) = self.expression(*t) {
                all_items.push((id, expr));
            }
        }
        let put = plan_schematic_align(&all_items, &pins_by_symbol, ids, grid_mm, grid_origin)?;
        Ok(Batch { put, ..Batch::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    #[test]
    fn wire_endpoints_snap_independently_in_both_orders_and_drag_attached_label() {
        for (w_str, expected_pts) in [
            (
                r#"(wire (pts (xy 0 0) (xy 2.4 0)) (uuid "w1"))"#,
                vec![[0.0, 0.0], [2.0, 0.0]],
            ),
            (
                r#"(wire (pts (xy 2.4 0) (xy 0 0)) (uuid "w1"))"#,
                vec![[2.0, 0.0], [0.0, 0.0]],
            ),
        ] {
            let items = vec![
                (1, parse(w_str).unwrap()),
                (2, parse(r#"(label "SIG" (at 2.4 0 0) (uuid "l1"))"#).unwrap()),
            ];
            let put = plan_schematic_align(&items, &HashMap::new(), &[1], 1.0, [0.0, 0.0]).unwrap();
            assert_eq!(put.len(), 2, "expected wire + dragged label");
            assert_eq!(pts_of(&put[0]), expected_pts);
            assert_eq!(put[1].xy("at"), Some([2.0, 0.0]));
        }
    }

    #[test]
    fn wire_drags_unselected_connected_wire_end() {
        let items = vec![
            (1, parse(r#"(wire (pts (xy 0 0) (xy 2.3 0)) (uuid "w1"))"#).unwrap()),
            (2, parse(r#"(wire (pts (xy 2.3 0) (xy 2.3 5)) (uuid "w2"))"#).unwrap()),
        ];
        let put = plan_schematic_align(&items, &HashMap::new(), &[1], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put.len(), 2);
        assert_eq!(pts_of(&put[0]), vec![[0.0, 0.0], [2.0, 0.0]]);
        assert_eq!(pts_of(&put[1]), vec![[2.0, 0.0], [2.3, 5.0]]);
    }

    #[test]
    fn symbol_votes_by_pin_shift_and_drags_attached_wire() {
        let items = vec![
            (
                10,
                parse(
                    r#"(symbol (lib_id "Device:R") (at 5 5 0) (uuid "s1")
                        (property "Reference" "R1" (at 5 3 0)))"#,
                )
                .unwrap(),
            ),
            (20, parse(r#"(wire (pts (xy 4.2 5) (xy 0 5)) (uuid "w1"))"#).unwrap()),
        ];
        let mut pins = HashMap::new();
        pins.insert(10, vec![[4.2, 5.0], [6.2, 5.0]]);
        let put = plan_schematic_align(&items, &pins, &[10], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put.len(), 2);
        let sym_at = put[0].xy("at").unwrap();
        assert!((sym_at[0] - 4.8).abs() < 1e-6 && (sym_at[1] - 5.0).abs() < 1e-6);
        let wire_pts = pts_of(&put[1]);
        assert!((wire_pts[0][0] - 4.0).abs() < 1e-6 && (wire_pts[0][1] - 5.0).abs() < 1e-6);
        assert_eq!(wire_pts[1], [0.0, 5.0]);
    }

    #[test]
    fn sheet_resizes_off_grid_bottom_right_and_drags_pin_and_wire() {
        let items = vec![
            (
                30,
                parse(
                    r#"(sheet (at 10 10) (size 20.4 15.3) (uuid "sh1")
                        (property "Sheetname" "Sub" (at 10 9 0))
                        (pin "OUT" output (at 30.4 15.2 0) (uuid "p1")))"#,
                )
                .unwrap(),
            ),
            (31, parse(r#"(wire (pts (xy 30.4 15.2) (xy 40 15.2)) (uuid "w1"))"#).unwrap()),
        ];
        let put = plan_schematic_align(&items, &HashMap::new(), &[30], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put.len(), 2);
        assert_eq!(put[0].xy("at"), Some([10.0, 10.0]));
        assert_eq!(put[0].xy("size"), Some([20.0, 15.0]));
        let pin = put[0].all("pin").next().unwrap();
        // Attached unselected horizontal wire keeps pin Y at 15.2 so wire stays horizontal!
        assert_eq!(pin.xy("at"), Some([30.0, 15.2]));
        assert_eq!(pts_of(&put[1]), vec![[30.0, 15.2], [40.0, 15.2]]);

        // When the wire is also selected, both wire and pin snap Y to 15.0.
        let put_both = plan_schematic_align(&items, &HashMap::new(), &[30, 31], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put_both.len(), 2);
        assert_eq!(put_both[0].all("pin").next().unwrap().xy("at"), Some([30.0, 15.0]));
        assert_eq!(pts_of(&put_both[1]), vec![[30.0, 15.0], [40.0, 15.0]]);
    }

    #[test]
    fn symbol_vote_uses_strict_gt_and_pinless_symbol_stays_put() {
        // Ordered X [1.1, 2.4, 3.4, 4.1] -> shifts [-0.1, -0.4, -0.4, -0.1]:
        // -0.4 reaches count 2 first, so strict > selects -0.4 over shorter -0.1.
        let delta = vote_pin_delta(&[[1.1, 0.0], [2.4, 0.0], [3.4, 0.0], [4.1, 0.0]], 1.0, [0.0, 0.0]).unwrap();
        assert!((delta[0] - (-0.4)).abs() < 1e-6 && delta[1].abs() < 1e-6);

        // Pinless off-grid symbol stays put.
        let items = vec![(
            40,
            parse(r#"(symbol (lib_id "Device:Logo") (at 5.3 5.7 0) (uuid "s2"))"#).unwrap(),
        )];
        let put = plan_schematic_align(&items, &HashMap::new(), &[40], 1.0, [0.0, 0.0]).unwrap();
        assert!(put.is_empty());
    }
}
