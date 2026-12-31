//! KiCad-parity Schematic Align Items to Grid (`sch_item_alignment.cpp` + `sch_move_tool.cpp`).
//!
//! - Wires, buses, and polylines snap each endpoint independently (order-independent).
//! - Symbols vote by connection-point (`Part::Pin`) shift in connection order with strict `>`
//!   (first shift to reach the winning count wins; pinless symbols stay put).
//! - Hierarchical sheets snap top-left and bottom-right independently (resizing to at least
//!   one grid step), shifting properties and clamping/snapping sheet pins to their edges.
//! - Conflicting targets at a shared connection among selected items (including skipped
//!   zero-length collapses) refuse the batch cleanly with no partial edit.
//! - Unselected connected wires, buses, labels (endpoint or interior), junctions, no-connects,
//!   and bus entries (either end) follow moved endpoints and pins in the same single undoable batch.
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

fn on_segment(p: XY, [a, b]: [XY; 2], slack: f64) -> bool {
    let (v, w) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let long = v[0].hypot(v[1]);
    let along = v[0] * w[0] + v[1] * w[1];
    long > 0.0
        && ((v[0] * w[1] - v[1] * w[0]) / long).abs() < slack
        && along > -slack * long
        && along < (long + slack) * long
}

fn project_onto_segment(p: XY, [a, b]: [XY; 2]) -> XY {
    let v = [b[0] - a[0], b[1] - a[1]];
    let len2 = v[0] * v[0] + v[1] * v[1];
    if len2 <= 0.0 {
        return a;
    }
    let t = (((p[0] - a[0]) * v[0] + (p[1] - a[1]) * v[1]) / len2).clamp(0.0, 1.0);
    [a[0] + v[0] * t, a[1] + v[1] * t]
}

fn point_on_seg(p: XY, seg: [XY; 2]) -> bool {
    let k = nm_key(p);
    nm_key(seg[0]) == k || nm_key(seg[1]) == k || on_segment(p, seg, 1.3e-4)
}

fn wire_interior_target(p: XY, moved_wires: &[([XY; 2], [XY; 2])]) -> R<Option<XY>> {
    let k = nm_key(p);
    let mut found: Option<XY> = None;
    for &(old_seg, new_seg) in moved_wires {
        let to = if nm_key(old_seg[0]) == k {
            new_seg[0]
        } else if nm_key(old_seg[1]) == k {
            new_seg[1]
        } else if on_segment(p, old_seg, 1.3e-4) {
            let da = [new_seg[0][0] - old_seg[0][0], new_seg[0][1] - old_seg[0][1]];
            let db = [new_seg[1][0] - old_seg[1][0], new_seg[1][1] - old_seg[1][1]];
            if !moved_by(da, db) {
                [p[0] + da[0], p[1] + da[1]]
            } else {
                project_onto_segment(p, new_seg)
            }
        } else {
            continue;
        };
        if let Some(prev) = found {
            if moved_by(prev, to) {
                return Err("Align Items to Grid: conflicting moves at a shared connection".into());
            }
        } else {
            found = Some(to);
        }
    }
    Ok(found)
}

fn point_or_wire_target(
    p: XY,
    point_targets: &HashMap<(i64, i64), XY>,
    moved_wires: &[([XY; 2], [XY; 2])],
) -> R<Option<XY>> {
    let pt = point_targets.get(&nm_key(p)).copied();
    let wt = wire_interior_target(p, moved_wires)?;
    match (pt, wt) {
        (Some(a), Some(b)) => {
            if moved_by(a, b) {
                Err("Align Items to Grid: conflicting moves at a shared connection".into())
            } else {
                Ok(Some(a))
            }
        }
        (Some(a), None) => Ok(Some(a)),
        (None, Some(b)) => Ok(Some(b)),
        (None, None) => Ok(None),
    }
}

fn record_target(targets: &mut HashMap<(i64, i64), XY>, from: XY, to: XY) -> R<()> {
    let key = nm_key(from);
    if let Some(&prev) = targets.get(&key) {
        if moved_by(prev, to) {
            return Err("Align Items to Grid: conflicting moves at a shared connection".into());
        }
    } else {
        targets.insert(key, to);
    }
    Ok(())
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
    let mut point_targets: HashMap<(i64, i64), XY> = HashMap::new();
    let mut moved_wires: Vec<([XY; 2], [XY; 2])> = Vec::new();
    let mut final_wires: HashMap<u64, [XY; 2]> = all_items
        .iter()
        .filter(|(_, n)| matches!(n.key(), "wire" | "bus"))
        .filter_map(|(id, n)| {
            let v = pts_of(n);
            (v.len() == 2).then(|| (*id, [v[0], v[1]]))
        })
        .collect();
    let mut final_bus_entries: HashMap<u64, [XY; 2]> = all_items
        .iter()
        .filter(|(_, n)| n.key() == "bus_entry")
        .filter_map(|(id, n)| {
            let (at, sz) = (n.xy("at")?, n.xy("size")?);
            Some((*id, [at, [at[0] + sz[0], at[1] + sz[1]]]))
        })
        .collect();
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
                let is_electrical = matches!(orig.key(), "wire" | "bus");
                let new_pts: Vec<XY> = old_pts.iter().map(|&p| snap_xy(p, grid_mm, grid_origin)).collect();
                // Avoid collapsing a 2-point wire/bus into a zero-length segment; record its
                // unmoved endpoints so another selected item cannot silently disconnect from it.
                if is_electrical && new_pts.len() == 2 && !moved_by(new_pts[0], new_pts[1]) {
                    for &p in &old_pts {
                        record_target(&mut point_targets, p, p)?;
                    }
                    continue;
                }
                let mut changed = false;
                for (&from, &to) in old_pts.iter().zip(&new_pts) {
                    if is_electrical {
                        record_target(&mut point_targets, from, to)?;
                    }
                    if moved_by(from, to) {
                        changed = true;
                    }
                }
                if changed {
                    if is_electrical && old_pts.len() == 2 {
                        let new_seg = [new_pts[0], new_pts[1]];
                        moved_wires.push(([old_pts[0], old_pts[1]], new_seg));
                        final_wires.insert(id, new_seg);
                    }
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
                        record_target(&mut point_targets, pin_at, new_pin)?;
                        if moved_by(pin_at, new_pin) {
                            set_xy_pair(child, "at", new_pin);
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
                for &p in pins {
                    record_target(&mut point_targets, p, [p[0] + delta[0], p[1] + delta[1]])?;
                }
                if moved_by([0.0, 0.0], delta) {
                    shift(&mut n, delta);
                    put.push(n);
                }
            }
            "bus_entry" => {
                let (Some(at), Some(sz)) = (n.xy("at"), n.xy("size")) else { continue };
                let to = snap_xy(at, grid_mm, grid_origin);
                let delta = [to[0] - at[0], to[1] - at[1]];
                record_target(&mut point_targets, at, to)?;
                let end = [at[0] + sz[0], at[1] + sz[1]];
                record_target(&mut point_targets, end, [end[0] + delta[0], end[1] + delta[1]])?;
                if moved_by(at, to) {
                    final_bus_entries.insert(id, [to, [end[0] + delta[0], end[1] + delta[1]]]);
                    shift(&mut n, delta);
                    put.push(n);
                }
            }
            "table" => {
                let Some(at) = n.get("cells").and_then(|c| c.all("table_cell").next()).and_then(|c| c.xy("at")) else {
                    continue;
                };
                let to = snap_xy(at, grid_mm, grid_origin);
                if moved_by(at, to) {
                    shift(&mut n, [to[0] - at[0], to[1] - at[1]]);
                    put.push(n);
                }
            }
            key => {
                let Some(at) = n.xy("at").or_else(|| n.xy("start")).or_else(|| n.xy("center")) else {
                    continue;
                };
                let to = snap_xy(at, grid_mm, grid_origin);
                if matches!(
                    key,
                    "label" | "global_label" | "hierarchical_label" | "junction" | "no_connect"
                ) {
                    record_target(&mut point_targets, at, to)?;
                }
                if moved_by(at, to) {
                    let delta = [to[0] - at[0], to[1] - at[1]];
                    shift(&mut n, delta);
                    put.push(n);
                }
            }
        }
    }

    let moved_points: HashMap<(i64, i64), XY> = point_targets
        .iter()
        .filter(|((fx, fy), to)| nm_key(**to) != (*fx, *fy))
        .map(|(&k, &v)| (k, v))
        .collect();

    // Stage 1a: Follow unselected connected wires and buses first so every moved wire/bus
    // segment is in `moved_wires` and `final_wires` before resolving bus entries and labels.
    if !moved_points.is_empty() {
        for (other_id, orig) in all_items {
            if selected_set.contains(other_id) || !matches!(orig.key(), "wire" | "bus") {
                continue;
            }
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
            if changed {
                if !moved_by(new_pts[0], new_pts[1]) {
                    return Err("Align Items to Grid: move would collapse a connected wire".into());
                }
                let new_seg = [new_pts[0], new_pts[1]];
                moved_wires.push(([old_pts[0], old_pts[1]], new_seg));
                final_wires.insert(*other_id, new_seg);
                let mut n = orig.clone();
                n.set(points(&new_pts)?);
                put.push(n);
            }
        }
    }

    // Stage 1b: Follow unselected bus entries from either endpoint targets or moved wire/bus
    // interiors (e.g. a bus entry midway along a translating bus).
    if !moved_points.is_empty() || !moved_wires.is_empty() {
        for (other_id, orig) in all_items {
            if selected_set.contains(other_id) || orig.key() != "bus_entry" {
                continue;
            }
            let (Some(at), Some(sz)) = (orig.xy("at"), orig.xy("size")) else { continue };
            let end = [at[0] + sz[0], at[1] + sz[1]];
            let ta = point_or_wire_target(at, &point_targets, &moved_wires)?;
            let tb = point_or_wire_target(end, &point_targets, &moved_wires)?;
            let delta = match (ta, tb) {
                (Some(a_to), Some(b_to)) => {
                    let da = [a_to[0] - at[0], a_to[1] - at[1]];
                    let db = [b_to[0] - end[0], b_to[1] - end[1]];
                    if moved_by(da, db) {
                        return Err(
                            "Align Items to Grid: conflicting moves at bus entry ends".into(),
                        );
                    }
                    moved_by([0.0, 0.0], da).then_some(da)
                }
                (Some(a_to), None) => {
                    let d = [a_to[0] - at[0], a_to[1] - at[1]];
                    moved_by([0.0, 0.0], d).then_some(d)
                }
                (None, Some(b_to)) => {
                    let d = [b_to[0] - end[0], b_to[1] - end[1]];
                    moved_by([0.0, 0.0], d).then_some(d)
                }
                (None, None) => None,
            };
            if let Some(d) = delta {
                final_bus_entries
                    .insert(*other_id, [[at[0] + d[0], at[1] + d[1]], [end[0] + d[0], end[1] + d[1]]]);
                let mut n = orig.clone();
                shift(&mut n, d);
                put.push(n);
            }
        }
    }

    // Stage 1c: Verify every bus_entry (selected or unselected) retains all connections at both
    // ends against the final geometry, refusing rather than silently disconnecting either end.
    for (entry_id, orig) in all_items {
        if orig.key() != "bus_entry" {
            continue;
        }
        let (Some(old_at), Some(sz)) = (orig.xy("at"), orig.xy("size")) else { continue };
        let old_end = [old_at[0] + sz[0], old_at[1] + sz[1]];
        let &[new_at, new_end] = final_bus_entries.get(entry_id).unwrap_or(&[old_at, old_end]);
        for (old_p, new_p) in [(old_at, new_at), (old_end, new_end)] {
            let old_k = nm_key(old_p);
            let new_k = nm_key(new_p);
            for (other_id, other) in all_items {
                if other_id == entry_id {
                    continue;
                }
                match other.key() {
                    "wire" | "bus" => {
                        let old_pts = pts_of(other);
                        if old_pts.len() == 2 && point_on_seg(old_p, [old_pts[0], old_pts[1]]) {
                            let new_seg =
                                final_wires.get(other_id).copied().unwrap_or([old_pts[0], old_pts[1]]);
                            if !point_on_seg(new_p, new_seg) {
                                return Err(
                                    "Align Items to Grid: bus entry connection cannot follow"
                                        .into(),
                                );
                            }
                        }
                    }
                    "bus_entry" => {
                        let (Some(o_at), Some(o_sz)) = (other.xy("at"), other.xy("size")) else {
                            continue;
                        };
                        let o_end = [o_at[0] + o_sz[0], o_at[1] + o_sz[1]];
                        let &[o_new_at, o_new_end] =
                            final_bus_entries.get(other_id).unwrap_or(&[o_at, o_end]);
                        if (nm_key(o_at) == old_k && nm_key(o_new_at) != new_k)
                            || (nm_key(o_end) == old_k && nm_key(o_new_end) != new_k)
                        {
                            return Err(
                                "Align Items to Grid: bus entry connection cannot follow".into(),
                            );
                        }
                    }
                    "symbol" => {
                        if pins_by_symbol
                            .get(other_id)
                            .is_some_and(|pins| pins.iter().any(|&pin| nm_key(pin) == old_k))
                        {
                            let stays = if selected_set.contains(other_id) {
                                point_targets.get(&old_k).is_some_and(|&t| !moved_by(t, new_p))
                            } else {
                                !moved_by(old_p, new_p)
                            };
                            if !stays {
                                return Err(
                                    "Align Items to Grid: bus entry connection cannot follow"
                                        .into(),
                                );
                            }
                        }
                    }
                    "sheet" => {
                        if other
                            .all("pin")
                            .filter_map(|pin| pin.xy("at"))
                            .any(|pin_at| nm_key(pin_at) == old_k)
                        {
                            let stays = if selected_set.contains(other_id) {
                                point_targets.get(&old_k).is_some_and(|&t| !moved_by(t, new_p))
                            } else {
                                !moved_by(old_p, new_p)
                            };
                            if !stays {
                                return Err(
                                    "Align Items to Grid: bus entry connection cannot follow"
                                        .into(),
                                );
                            }
                        }
                    }
                    "label" | "global_label" | "hierarchical_label" => {
                        if other.get("locked").is_some_and(|l| l.arg(0) != "no")
                            && other.xy("at").is_some_and(|at| nm_key(at) == old_k)
                            && moved_by(old_p, new_p)
                        {
                            return Err(
                                "Align Items to Grid: bus entry connection cannot follow".into(),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Stage 2: Follow unselected labels, junctions, and no-connects (endpoint or interior of
    // any moved wire/bus; KiCad sch_move_tool.cpp:3122-3148).
    let mut final_points: HashMap<u64, XY> = HashMap::new();
    if !moved_points.is_empty() || !moved_wires.is_empty() {
        for (other_id, orig) in all_items {
            if selected_set.contains(other_id) {
                continue;
            }
            match orig.key() {
                "label" | "global_label" | "hierarchical_label" => {
                    if orig.get("locked").is_some_and(|l| l.arg(0) != "no") {
                        continue;
                    }
                    let Some(at) = orig.xy("at") else { continue };
                    let target = if let Some(&to) = moved_points.get(&nm_key(at)) {
                        Some(to)
                    } else {
                        moved_wires.iter().find_map(|&(old_seg, new_seg)| {
                            if !on_segment(at, old_seg, 1.3e-4) {
                                return None;
                            }
                            let da = [new_seg[0][0] - old_seg[0][0], new_seg[0][1] - old_seg[0][1]];
                            let db = [new_seg[1][0] - old_seg[1][0], new_seg[1][1] - old_seg[1][1]];
                            if !moved_by(da, db) {
                                Some([at[0] + da[0], at[1] + da[1]])
                            } else {
                                Some(project_onto_segment(at, new_seg))
                            }
                        })
                    };
                    if let Some(to) = target
                        && moved_by(at, to)
                    {
                        let mut n = orig.clone();
                        shift(&mut n, [to[0] - at[0], to[1] - at[1]]);
                        put.push(n);
                    }
                }
                "junction" | "no_connect" => {
                    let Some(at) = orig.xy("at") else { continue };
                    if let Some(to) = point_or_wire_target(at, &point_targets, &moved_wires)?
                        && moved_by(at, to)
                    {
                        final_points.insert(*other_id, to);
                        let mut n = orig.clone();
                        shift(&mut n, [to[0] - at[0], to[1] - at[1]]);
                        put.push(n);
                    }
                }
                _ => {}
            }
        }
    }

    // Stage 3: Verify every wire/bus (moved or stationary) retains all attached pins,
    // locked labels, junctions, no-connects, and selected labels on its final segment.
    for (wire_id, orig_wire) in all_items {
        if !matches!(orig_wire.key(), "wire" | "bus") {
            continue;
        }
        let old_pts = pts_of(orig_wire);
        if old_pts.len() != 2 {
            continue;
        }
        let old_seg = [old_pts[0], old_pts[1]];
        let new_seg = final_wires.get(wire_id).copied().unwrap_or(old_seg);
        for (other_id, other) in all_items {
            match other.key() {
                "symbol" => {
                    if let Some(pins) = pins_by_symbol.get(other_id) {
                        for &pin in pins {
                            if point_on_seg(pin, old_seg) {
                                let new_pin = if selected_set.contains(other_id) {
                                    point_targets.get(&nm_key(pin)).copied().unwrap_or(pin)
                                } else {
                                    pin
                                };
                                if !point_on_seg(new_pin, new_seg) {
                                    return Err(
                                        "Align Items to Grid: move would disconnect a symbol pin from its wire"
                                            .into(),
                                    );
                                }
                            }
                        }
                    }
                }
                "sheet" => {
                    for pin in other.all("pin") {
                        let Some(pin_at) = pin.xy("at") else { continue };
                        if point_on_seg(pin_at, old_seg) {
                            let new_pin = if selected_set.contains(other_id) {
                                point_targets.get(&nm_key(pin_at)).copied().unwrap_or(pin_at)
                            } else {
                                pin_at
                            };
                            if !point_on_seg(new_pin, new_seg) {
                                return Err(
                                    "Align Items to Grid: move would disconnect a sheet pin from its wire"
                                        .into(),
                                );
                            }
                        }
                    }
                }
                "label" | "global_label" | "hierarchical_label" => {
                    let is_selected = selected_set.contains(other_id);
                    let is_locked = other.get("locked").is_some_and(|l| l.arg(0) != "no");
                    if (is_selected || is_locked)
                        && let Some(at) = other.xy("at")
                        && point_on_seg(at, old_seg)
                    {
                        let new_at = if is_selected {
                            point_targets.get(&nm_key(at)).copied().unwrap_or(at)
                        } else {
                            at
                        };
                        if !point_on_seg(new_at, new_seg) {
                            return Err(
                                "Align Items to Grid: move would disconnect a label from its wire"
                                    .into(),
                            );
                        }
                    }
                }
                "junction" | "no_connect" => {
                    if let Some(at) = other.xy("at")
                        && point_on_seg(at, old_seg)
                    {
                        let new_at = if selected_set.contains(other_id) {
                            point_targets.get(&nm_key(at)).copied().unwrap_or(at)
                        } else {
                            final_points.get(other_id).copied().unwrap_or(at)
                        };
                        if !point_on_seg(new_at, new_seg) {
                            return Err(
                                "Align Items to Grid: move would disconnect a junction from its wire"
                                    .into(),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Stage 3b: Verify direct coincident connections (pin-to-pin, pin-to-sheet-pin,
    // pin-to-locked/selected label, or pin-to-junction/no-connect without a wire) do not split.
    let mut coincident_final: HashMap<(i64, i64), XY> = HashMap::new();
    let mut check_coincident = |old_p: XY, new_p: XY| -> R<()> {
        let k = nm_key(old_p);
        if let Some(&prev) = coincident_final.get(&k) {
            if moved_by(prev, new_p) {
                return Err(
                    "Align Items to Grid: move would disconnect a direct pin connection".into(),
                );
            }
        } else {
            coincident_final.insert(k, new_p);
        }
        Ok(())
    };
    for (other_id, other) in all_items {
        let is_selected = selected_set.contains(other_id);
        match other.key() {
            "symbol" => {
                if let Some(pins) = pins_by_symbol.get(other_id) {
                    for &pin in pins {
                        let new_pin = if is_selected {
                            point_targets.get(&nm_key(pin)).copied().unwrap_or(pin)
                        } else {
                            pin
                        };
                        check_coincident(pin, new_pin)?;
                    }
                }
            }
            "sheet" => {
                for pin in other.all("pin") {
                    let Some(pin_at) = pin.xy("at") else { continue };
                    let new_pin = if is_selected {
                        point_targets.get(&nm_key(pin_at)).copied().unwrap_or(pin_at)
                    } else {
                        pin_at
                    };
                    check_coincident(pin_at, new_pin)?;
                }
            }
            "label" | "global_label" | "hierarchical_label" => {
                let is_locked = other.get("locked").is_some_and(|l| l.arg(0) != "no");
                if (is_selected || is_locked)
                    && let Some(at) = other.xy("at")
                {
                    let new_at = if is_selected {
                        point_targets.get(&nm_key(at)).copied().unwrap_or(at)
                    } else {
                        at
                    };
                    check_coincident(at, new_at)?;
                }
            }
            "junction" | "no_connect" => {
                if let Some(at) = other.xy("at") {
                    let new_at = if is_selected {
                        point_targets.get(&nm_key(at)).copied().unwrap_or(at)
                    } else {
                        final_points.get(other_id).copied().unwrap_or(at)
                    };
                    check_coincident(at, new_at)?;
                }
            }
            _ => {}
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

    #[test]
    fn interior_label_and_bus_entry_second_end_follow_moved_wire() {
        // Wire (0.2, 0.2) -> (4.2, 0.2) shifts by (-0.2, -0.2); interior label at (2.2, 0.2) translates to (2.0, 0.0).
        let items = vec![
            (1, parse(r#"(wire (pts (xy 0.2 0.2) (xy 4.2 0.2)) (uuid "w1"))"#).unwrap()),
            (2, parse(r#"(label "SIG" (at 2.2 0.2 0) (uuid "l1"))"#).unwrap()),
        ];
        let put = plan_schematic_align(&items, &HashMap::new(), &[1], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put.len(), 2);
        assert_eq!(pts_of(&put[0]), vec![[0.0, 0.0], [4.0, 0.0]]);
        assert_eq!(put[1].xy("at"), Some([2.0, 0.0]));

        // Unselected bus_entry at (0, 0) size (1.2, 1.2) connected at its second end (1.2, 1.2) to selected wire.
        let be_items = vec![
            (1, parse(r#"(wire (pts (xy 1.2 1.2) (xy 5.0 1.2)) (uuid "w1"))"#).unwrap()),
            (2, parse(r#"(bus_entry (at 0 0) (size 1.2 1.2) (uuid "be1"))"#).unwrap()),
        ];
        let put = plan_schematic_align(&be_items, &HashMap::new(), &[1], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put.len(), 2);
        let be_at = put[1].xy("at").unwrap();
        assert!((be_at[0] - (-0.2)).abs() < 1e-6 && (be_at[1] - (-0.2)).abs() < 1e-6);
    }

    #[test]
    fn conflicting_selected_symbol_wire_and_skipped_collapse_refuse_in_both_orders() {
        // Symbol pin Xs 1.2, 2.2, 3.4 -> vote -0.2 (third pin -> 3.2), selected wire at (3.4, 0) -> 3.0: conflict!
        let sym_wire = vec![
            (10, parse(r#"(symbol (lib_id "Device:U") (at 2 0 0) (uuid "s1"))"#).unwrap()),
            (20, parse(r#"(wire (pts (xy 3.4 0) (xy 6 0)) (uuid "w1"))"#).unwrap()),
        ];
        let mut pins = HashMap::new();
        pins.insert(10, vec![[1.2, 0.0], [2.2, 0.0], [3.4, 0.0]]);
        assert!(plan_schematic_align(&sym_wire, &pins, &[10, 20], 1.0, [0.0, 0.0]).is_err());
        assert!(plan_schematic_align(&sym_wire, &pins, &[20, 10], 1.0, [0.0, 0.0]).is_err());

        // Short wire (0.2, 0.2) -> (0.4, 0.2) skipped to avoid collapse, long wire (0.4, 0.2) -> (0.4, 3.2): conflict!
        let collapse = vec![
            (1, parse(r#"(wire (pts (xy 0.2 0.2) (xy 0.4 0.2)) (uuid "w1"))"#).unwrap()),
            (2, parse(r#"(wire (pts (xy 0.4 0.2) (xy 0.4 3.2)) (uuid "w2"))"#).unwrap()),
        ];
        assert!(plan_schematic_align(&collapse, &HashMap::new(), &[1, 2], 1.0, [0.0, 0.0]).is_err());
        assert!(plan_schematic_align(&collapse, &HashMap::new(), &[2, 1], 1.0, [0.0, 0.0]).is_err());
    }

    #[test]
    fn bus_entry_refuses_when_bus_end_cannot_follow_and_label_follows_unselected_dragged_wire() {
        // Bus (0,0)->(0,5) + bus_entry (0,0) size (1.2,1.2) + wire (1.2,1.2)->(4,1.2).
        // Aligning wire alone, or wire + bus in either order, must refuse rather than disconnect the bus end.
        let bus_case = vec![
            (1, parse(r#"(bus (pts (xy 0 0) (xy 0 5)) (uuid "b1"))"#).unwrap()),
            (2, parse(r#"(bus_entry (at 0 0) (size 1.2 1.2) (uuid "be1"))"#).unwrap()),
            (3, parse(r#"(wire (pts (xy 1.2 1.2) (xy 4 1.2)) (uuid "w1"))"#).unwrap()),
        ];
        assert!(plan_schematic_align(&bus_case, &HashMap::new(), &[3], 1.0, [0.0, 0.0]).is_err());
        assert!(plan_schematic_align(&bus_case, &HashMap::new(), &[3, 1], 1.0, [0.0, 0.0]).is_err());
        assert!(plan_schematic_align(&bus_case, &HashMap::new(), &[1, 3], 1.0, [0.0, 0.0]).is_err());

        // When bus and wire shift by the same delta (-0.2, -0.2), bus_entry follows cleanly.
        let bus_same_delta = vec![
            (1, parse(r#"(bus (pts (xy 0.2 0.2) (xy 0.2 5.2)) (uuid "b1"))"#).unwrap()),
            (2, parse(r#"(bus_entry (at 0.2 0.2) (size 1.0 1.0) (uuid "be1"))"#).unwrap()),
            (3, parse(r#"(wire (pts (xy 1.2 1.2) (xy 4.2 1.2)) (uuid "w1"))"#).unwrap()),
        ];
        let put = plan_schematic_align(&bus_same_delta, &HashMap::new(), &[1, 3], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put.len(), 3);
        let be = put.iter().find(|n| n.key() == "bus_entry").unwrap();
        assert_eq!(be.xy("at"), Some([0.0, 0.0]));

        // Symbol with pin (1.2, 0.2) drags unselected wire (1.2, 0.2)->(5, 0.2) and interior label SIG at (3, 0.2).
        let sym_label = vec![
            (10, parse(r#"(symbol (lib_id "Device:R") (at 1.2 0.2 0) (uuid "s1"))"#).unwrap()),
            (20, parse(r#"(wire (pts (xy 1.2 0.2) (xy 5 0.2)) (uuid "w1"))"#).unwrap()),
            (30, parse(r#"(label "SIG" (at 3 0.2 0) (uuid "l1"))"#).unwrap()),
        ];
        let mut pins = HashMap::new();
        pins.insert(10, vec![[1.2, 0.2]]);
        let put = plan_schematic_align(&sym_label, &pins, &[10], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put.len(), 3, "expected symbol + dragged wire + interior label");
        let w = put.iter().find(|n| n.key() == "wire").unwrap();
        let l = put.iter().find(|n| n.key() == "label").unwrap();
        let w_pts = pts_of(w);
        assert_eq!(w_pts, vec![[1.0, 0.0], [5.0, 0.2]]);
        let l_at = l.xy("at").unwrap();
        assert!(
            on_segment(l_at, [w_pts[0], w_pts[1]], 1e-6),
            "SIG label {l_at:?} must stay on dragged wire {w_pts:?}"
        );
    }

    #[test]
    fn mid_bus_entry_follows_matching_bus_and_wire_and_refuses_partial_disconnect() {
        // Bus (0.2,0)->(0.2,5), entry at (0.2,2) size (1,1), wire (1.2,3)->(4,3).
        let mid_bus = vec![
            (1, parse(r#"(bus (pts (xy 0.2 0) (xy 0.2 5)) (uuid "b1"))"#).unwrap()),
            (2, parse(r#"(bus_entry (at 0.2 2) (size 1 1) (uuid "be1"))"#).unwrap()),
            (3, parse(r#"(wire (pts (xy 1.2 3) (xy 4 3)) (uuid "w1"))"#).unwrap()),
        ];
        // Bus alone, entry alone, or wire alone would disconnect one end -> must refuse.
        assert!(plan_schematic_align(&mid_bus, &HashMap::new(), &[1], 1.0, [0.0, 0.0]).is_err());
        assert!(plan_schematic_align(&mid_bus, &HashMap::new(), &[2], 1.0, [0.0, 0.0]).is_err());
        assert!(plan_schematic_align(&mid_bus, &HashMap::new(), &[3], 1.0, [0.0, 0.0]).is_err());

        // Bus + wire (either order) both translate the connection by (-0.2, 0) -> entry follows cleanly.
        for sel in [&[1, 3][..], &[3, 1][..]] {
            let put = plan_schematic_align(&mid_bus, &HashMap::new(), sel, 1.0, [0.0, 0.0]).unwrap();
            assert_eq!(put.len(), 3);
            let bus = put.iter().find(|n| n.key() == "bus").unwrap();
            let be = put.iter().find(|n| n.key() == "bus_entry").unwrap();
            let wire = put.iter().find(|n| n.key() == "wire").unwrap();
            assert_eq!(pts_of(bus), vec![[0.0, 0.0], [0.0, 5.0]]);
            assert_eq!(be.xy("at"), Some([0.0, 2.0]));
            assert_eq!(pts_of(wire), vec![[1.0, 3.0], [4.0, 3.0]]);
        }

        // Bus + entry (either order) -> wire follows too, all three stay connected.
        for sel in [&[1, 2][..], &[2, 1][..]] {
            let put = plan_schematic_align(&mid_bus, &HashMap::new(), sel, 1.0, [0.0, 0.0]).unwrap();
            assert_eq!(put.len(), 3);
            let be = put.iter().find(|n| n.key() == "bus_entry").unwrap();
            let wire = put.iter().find(|n| n.key() == "wire").unwrap();
            assert_eq!(be.xy("at"), Some([0.0, 2.0]));
            assert_eq!(pts_of(wire), vec![[1.0, 3.0], [4.0, 3.0]]);
        }
    }

    #[test]
    fn moved_wire_refuses_to_disconnect_stationary_symbol_pin_sheet_pin_or_locked_label() {
        let wire = parse(r#"(wire (pts (xy 1.2 0.2) (xy 5 0.2)) (uuid "w1"))"#).unwrap();

        // 1. Unselected symbol pin at (1.2, 0.2).
        let sym_items = vec![
            (1, wire.clone()),
            (2, parse(r#"(symbol (lib_id "Device:R") (at 1.2 0.2 0) (uuid "s1"))"#).unwrap()),
        ];
        let mut pins = HashMap::new();
        pins.insert(2, vec![[1.2, 0.2]]);
        assert!(plan_schematic_align(&sym_items, &pins, &[1], 1.0, [0.0, 0.0]).is_err());
        // Selecting both symbol + wire moves both to (1, 0) cleanly.
        assert!(plan_schematic_align(&sym_items, &pins, &[1, 2], 1.0, [0.0, 0.0]).is_ok());

        // 2. Unselected sheet pin at (1.2, 0.2).
        let sheet_items = vec![
            (1, wire.clone()),
            (
                2,
                parse(
                    r#"(sheet (at 0 0) (size 1.2 5) (uuid "sh1")
                        (pin "P" input (at 1.2 0.2 0) (uuid "p1")))"#,
                )
                .unwrap(),
            ),
        ];
        assert!(plan_schematic_align(&sheet_items, &HashMap::new(), &[1], 1.0, [0.0, 0.0]).is_err());

        // 3. Locked label at (1.2, 0.2) (endpoint) or (3, 0.2) (interior).
        for at in ["1.2 0.2", "3 0.2"] {
            let lbl_items = vec![
                (1, wire.clone()),
                (2, parse(&format!(r#"(label "SIG" (at {at} 0) (locked yes) (uuid "l1"))"#)).unwrap()),
            ];
            assert!(plan_schematic_align(&lbl_items, &HashMap::new(), &[1], 1.0, [0.0, 0.0]).is_err());
        }

        // 4. Reverse control: stationary wire (0, 0.2)->(5, 0.2) with selected symbol pin or label at (2, 0.2).
        let stat_wire = parse(r#"(wire (pts (xy 0 0.2) (xy 5 0.2)) (uuid "w2"))"#).unwrap();
        let sym_on_stat = vec![
            (1, stat_wire.clone()),
            (2, parse(r#"(symbol (lib_id "Device:R") (at 2 0.2 0) (uuid "s2"))"#).unwrap()),
        ];
        let mut stat_pins = HashMap::new();
        stat_pins.insert(2, vec![[2.0, 0.2]]);
        assert!(plan_schematic_align(&sym_on_stat, &stat_pins, &[2], 1.0, [0.0, 0.0]).is_err());

        let lbl_on_stat = vec![
            (1, stat_wire),
            (2, parse(r#"(label "SIG" (at 2 0.2 0) (uuid "l2"))"#).unwrap()),
        ];
        assert!(plan_schematic_align(&lbl_on_stat, &HashMap::new(), &[2], 1.0, [0.0, 0.0]).is_err());

        // Positive control: shifting along a stationary wire (0, 0)->(5, 0) stays on it and succeeds.
        let on_grid_wire = parse(r#"(wire (pts (xy 0 0) (xy 5 0)) (uuid "w3"))"#).unwrap();
        let along_lbl = vec![
            (1, on_grid_wire),
            (2, parse(r#"(label "SIG" (at 2.2 0 0) (uuid "l3"))"#).unwrap()),
        ];
        let put = plan_schematic_align(&along_lbl, &HashMap::new(), &[2], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put.len(), 1);
        assert_eq!(put[0].xy("at"), Some([2.0, 0.0]));

        // 5. Unselected interior junction on a moved wire follows onto the wire; with a stationary T-branch wire it refuses.
        let lone_junc = vec![
            (1, parse(r#"(wire (pts (xy 0 0.2) (xy 5 0.2)) (uuid "w4"))"#).unwrap()),
            (2, parse(r#"(junction (at 2 0.2) (uuid "j1"))"#).unwrap()),
        ];
        let put = plan_schematic_align(&lone_junc, &HashMap::new(), &[1], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put.len(), 2);
        assert_eq!(put.iter().find(|n| n.key() == "junction").unwrap().xy("at"), Some([2.0, 0.0]));

        let tee_junc = vec![
            (1, parse(r#"(wire (pts (xy 0 0.2) (xy 5 0.2)) (uuid "w4"))"#).unwrap()),
            (2, parse(r#"(junction (at 2 0.2) (uuid "j1"))"#).unwrap()),
            (3, parse(r#"(wire (pts (xy 2 0.2) (xy 2 5)) (uuid "w5"))"#).unwrap()),
        ];
        assert!(plan_schematic_align(&tee_junc, &HashMap::new(), &[1], 1.0, [0.0, 0.0]).is_err());

        // 6. Direct pin-to-pin contact without a wire (e.g. power symbol on component pin).
        let direct_pins = vec![
            (10, parse(r#"(symbol (lib_id "Device:R") (at 2 0.2 0) (uuid "s10"))"#).unwrap()),
            (11, parse(r#"(symbol (lib_id "power:VCC") (at 2 2.2 0) (uuid "s11"))"#).unwrap()),
        ];
        let mut dp = HashMap::new();
        dp.insert(10, vec![[2.0, 0.2]]);
        dp.insert(11, vec![[2.0, 0.2]]);
        assert!(plan_schematic_align(&direct_pins, &dp, &[10], 1.0, [0.0, 0.0]).is_err());
        assert!(plan_schematic_align(&direct_pins, &dp, &[11], 1.0, [0.0, 0.0]).is_err());
        let put = plan_schematic_align(&direct_pins, &dp, &[10, 11], 1.0, [0.0, 0.0]).unwrap();
        assert_eq!(put.len(), 2);
        assert_eq!(put[0].xy("at"), Some([2.0, 0.0]));
        assert_eq!(put[1].xy("at"), Some([2.0, 2.0]));
    }
}
