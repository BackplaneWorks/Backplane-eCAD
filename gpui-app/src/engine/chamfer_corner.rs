//! `pcbnew.PointEditor.chamferCorner`, matching KiCad 17.4
//! `PCB_POINT_EDITOR::chamferCorner` (`pcbnew/tools/pcb_point_editor.cpp:6349-6430`) and
//! `ComputeChamferPoints` (`libs/kimath/src/geometry/corner_operations.cpp:67-125`).

use super::board_edits::Batch;
use super::{Doc, KB_FLAG_LOCKED, KB_NONE, R};
use crate::editors::sexpr::{Sexpr, list, num};

const MAX_SETBACK_NM: i64 = 5_000_000;

fn xy_of(node: &Sexpr) -> Option<[f64; 2]> {
    if node.key() != "xy" {
        return None;
    }
    Some([node.num(0)?, node.num(1)?])
}

fn is_locally_locked(node: &Sexpr) -> bool {
    if let Some(l) = node.get("locked") {
        let v = l.arg(0);
        return v.is_empty() || v == "yes" || v == "true";
    }
    node.items()
        .iter()
        .skip(1)
        .any(|n| matches!(n, Sexpr::Atom(a) if a == "locked"))
}

/// Pure planner for `pcbnew.PointEditor.chamferCorner` on a PCB `zone` or `gr_poly`:
/// finds the nearest corner vertex across all contours (main outline + zone holes) to `cursor`,
/// computes integer-nanometre truncated setback
/// `min(5_000_000 nm, (0.25 * len_a_nm) as i64, (0.25 * len_b_nm) as i64)`
/// (`pcb_point_editor.cpp:6412-6414`), replaces that vertex with `[p_a, p_b]`, and on zones
/// strips `(filled_polygon ...)` so the zone is marked dirty for refill.
pub(crate) fn plan_chamfer_corner(
    item: &Sexpr,
    cursor: [f64; 2],
    group_locked: bool,
    has_vertex_constraint: bool,
) -> R<Sexpr> {
    if !matches!(item.key(), "zone" | "gr_poly") {
        return Err("Chamfer Corner works on a selected polygon or zone".into());
    }
    if group_locked || is_locally_locked(item) {
        return Err("Chamfer Corner: item is locked".into());
    }
    if has_vertex_constraint {
        return Err("Chamfer Corner: polygon has geometric vertex constraints that must be removed first".into());
    }

    let mut out = item.clone();
    // Collect child indices of all contour `(pts ...)` nodes:
    // - `gr_poly`: direct `(pts ...)` child (contour_child = None)
    // - `zone`: every `(polygon (pts ...))` or `(hole (pts ...))` child (contour_child = Some(idx))
    let contour_indices: Vec<Option<usize>> = if out.key() == "gr_poly" {
        if out.get("pts").is_some() { vec![None] } else { vec![] }
    } else {
        out.items()
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(|(i, n)| {
                matches!(n.key(), "polygon" | "hole")
                    .then(|| n.get("pts").is_some().then_some(Some(i)))
                    .flatten()
            })
            .collect()
    };
    if contour_indices.is_empty() {
        return Err("Chamfer Corner: polygon has no outline points".into());
    }

    // Pass 1: find the contour & vertex index nearest to `cursor` (`pcb_point_editor.cpp:6389-6405`),
    // including `(arc (start ...) (mid ...) (end ...))` endpoints so clicking on an arc endpoint
    // refuses cleanly instead of silently cutting a farther `(xy ...)` corner.
    let mut best: Option<(Option<usize>, usize, f64, bool)> = None;
    for &c_idx in &contour_indices {
        let pts = match c_idx {
            None => out.get("pts").unwrap(),
            Some(i) => out.items()[i].get("pts").unwrap(),
        };
        for (child_i, node) in pts.items().iter().enumerate().skip(1) {
            if let Some(p) = xy_of(node) {
                let d = (p[0] - cursor[0]).hypot(p[1] - cursor[1]);
                if best.is_none_or(|(_, _, bd, _)| d < bd) {
                    best = Some((c_idx, child_i, d, false));
                }
            } else if node.key() == "arc" {
                for key in ["start", "end"] {
                    if let Some(p) = node.xy(key) {
                        let d = (p[0] - cursor[0]).hypot(p[1] - cursor[1]);
                        if best.is_none_or(|(_, _, bd, _)| d < bd) {
                            best = Some((c_idx, child_i, d, true));
                        }
                    }
                }
            }
        }
    }
    let Some((best_contour, best_child_idx, _, is_arc_hit)) = best else {
        return Err("Chamfer Corner: no corner vertex found".into());
    };
    if is_arc_hit {
        return Err("Chamfer Corner: cannot chamfer a corner adjacent to an arc".into());
    }

    // Pass 2: chamfer the chosen contour in place.
    {
        let pts = match best_contour {
            None => out.get_mut("pts").unwrap(),
            Some(i) => out.items_mut()[i].get_mut("pts").unwrap(),
        };
        let children = pts.items_mut();
        let mut verts: Vec<(usize, Option<[f64; 2]>)> = children
            .iter()
            .enumerate()
            .skip(1)
            .map(|(idx, n)| (idx, xy_of(n)))
            .collect();

        // Drop a redundant closing duplicate vertex if present (last == first).
        let mut target_child_idx = best_child_idx;
        if verts.len() >= 4
            && let (Some(a), Some(b)) = (verts.first().and_then(|v| v.1), verts.last().and_then(|v| v.1))
            && (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-6
        {
            let (dup_idx, _) = verts.pop().unwrap();
            if target_child_idx == dup_idx {
                target_child_idx = verts[0].0;
            }
            children.remove(dup_idx);
        }

        let n = verts.len();
        if n < 3 {
            return Err("Chamfer Corner: polygon needs at least 3 corners".into());
        }
        let Some(vi) = verts.iter().position(|&(idx, _)| idx == target_child_idx) else {
            return Err("Chamfer Corner: no corner vertex found".into());
        };

        let prev_vi = (vi + n - 1) % n;
        let next_vi = (vi + 1) % n;
        let (Some(prev), Some(curr), Some(next)) =
            (verts[prev_vi].1, verts[vi].1, verts[next_vi].1)
        else {
            return Err("Chamfer Corner: cannot chamfer a corner adjacent to an arc".into());
        };

        let len_a_nm = ((prev[0] - curr[0]).hypot(prev[1] - curr[1]) * 1e6).round() as i64;
        let len_b_nm = ((next[0] - curr[0]).hypot(next[1] - curr[1]) * 1e6).round() as i64;
        let setback_nm = MAX_SETBACK_NM
            .min(((len_a_nm as f64) * 0.25) as i64)
            .min(((len_b_nm as f64) * 0.25) as i64);
        if setback_nm <= 0 || len_a_nm <= 0 || len_b_nm <= 0 {
            return Err("Chamfer Corner: corner edges are too short".into());
        }
        let setback = (setback_nm as f64) / 1e6;
        let len_a = (prev[0] - curr[0]).hypot(prev[1] - curr[1]);
        let len_b = (next[0] - curr[0]).hypot(next[1] - curr[1]);
        let ua = [(prev[0] - curr[0]) / len_a, (prev[1] - curr[1]) / len_a];
        let ub = [(next[0] - curr[0]) / len_b, (next[1] - curr[1]) / len_b];
        let pa = [curr[0] + ua[0] * setback, curr[1] + ua[1] * setback];
        let pb = [curr[0] + ub[0] * setback, curr[1] + ub[1] * setback];

        let child_idx = verts[vi].0;
        children.remove(child_idx);
        children.insert(child_idx, list("xy", [num(pb[0]), num(pb[1])]));
        children.insert(child_idx, list("xy", [num(pa[0]), num(pa[1])]));
    }

    if out.key() == "zone" {
        out.items_mut().retain(|n| n.key() != "filled_polygon");
    }
    Ok(out)
}

fn constraint_has_vertex_member_for(constraint: &Sexpr, item_uuid: &str) -> bool {
    let Some(members) = constraint.get("members") else {
        return false;
    };
    members
        .all("member")
        .any(|m| m.arg(0) == item_uuid && m.arg(1) == "vertex")
}

/// True if any board-level or footprint-level `(constraint (members (member "<uuid>" vertex ...)))`
/// references `item_uuid` with a `vertex` anchor (`constraint_builder.cpp:1203-1257`,
/// `pcb_io_kicad_sexpr.cpp:1823,3164-3186`). Non-vertex anchors (e.g. `center`) do not block.
pub(crate) fn board_has_vertex_constraint_for(root: &Sexpr, item_uuid: &str) -> bool {
    if item_uuid.is_empty() {
        return false;
    }
    root.all("constraint")
        .chain(root.all("footprint").flat_map(|fp| fp.all("constraint")))
        .any(|c| constraint_has_vertex_member_for(c, item_uuid))
}

impl Doc {
    pub(super) fn chamfer_corner(&mut self, actor: &str, ids: &[u64], cursor: [f64; 2]) -> R<()> {
        if ids.len() != 1 {
            return Err("Chamfer Corner: select a single polygon or zone".into());
        }
        let id = ids[0];
        let raw = self.get(id)?;
        if raw.parent != KB_NONE {
            return Err("Chamfer Corner: select a single polygon or zone".into());
        }
        let group_locked = raw.flags & KB_FLAG_LOCKED != 0 || self.inherited_lock(id).is_some();
        let expr = self.expression(raw)?;
        let item_uuid = if (raw.uuid_hi, raw.uuid_lo) != (0, 0) {
            super::uuid_text(raw.uuid_hi, raw.uuid_lo)
        } else {
            String::new()
        };
        let has_constraint = if expr.key() == "gr_poly" && !item_uuid.is_empty() {
            let bytes = self.written_out()?;
            let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
            let root = crate::editors::sexpr::parse(&text).map_err(|e| e.to_string())?;
            board_has_vertex_constraint_for(&root, &item_uuid)
        } else {
            false
        };
        let next = plan_chamfer_corner(&expr, cursor, group_locked, has_constraint)?;
        let batch = Batch { put: vec![next], ..Batch::default() };
        self.commit_batch(actor, "Chamfer Corner", batch)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    fn poly_points(node: &Sexpr) -> Vec<[f64; 2]> {
        let pts = match node.key() {
            "gr_poly" => node.get("pts").unwrap(),
            "zone" => node.get("polygon").unwrap().get("pts").unwrap(),
            _ => unreachable!(),
        };
        pts.items().iter().skip(1).filter_map(xy_of).collect()
    }

    #[test]
    fn chamfer_corner_clamps_to_5mm_or_quarter_edge_and_strips_zone_fill() {
        // Large 40x40 square -> 0.25*40 = 10 clamped to 5 mm at (0,0).
        let big = parse(
            r#"(gr_poly (pts (xy 0 0) (xy 40 0) (xy 40 40) (xy 0 40)) (layer "F.SilkS"))"#,
        )
        .unwrap();
        let out_big = plan_chamfer_corner(&big, [1.0, 1.0], false, false).unwrap();
        assert_eq!(
            poly_points(&out_big),
            vec![[0.0, 5.0], [5.0, 0.0], [40.0, 0.0], [40.0, 40.0], [0.0, 40.0]]
        );

        // Truncated integer-nm setback: 4.000003 mm edge -> 1.000000 mm setback (`pcb_point_editor.cpp:6413`).
        let trunc = parse(
            r#"(gr_poly (pts (xy 0 0) (xy 8 0) (xy 8 4.000003) (xy 0 4.000003)) (layer "F.SilkS"))"#,
        )
        .unwrap();
        let out_trunc = plan_chamfer_corner(&trunc, [0.2, 0.2], false, false).unwrap();
        assert_eq!(
            poly_points(&out_trunc)[..2],
            [[0.0, 1.0], [1.0, 0.0]]
        );

        // Zone with outer outline (0..40) and smaller hole (10..14): cursor near hole corner (10,10)
        // chamfers the hole with setback 0.25*4 = 1 mm while leaving the outer outline untouched!
        let zone = parse(
            r#"(zone (net 1) (layer "F.Cu")
                (polygon (pts (xy 0 0) (xy 40 0) (xy 40 40) (xy 0 40)))
                (polygon (pts (xy 10 10) (xy 14 10) (xy 14 14) (xy 10 14)))
                (filled_polygon (layer "F.Cu") (pts (xy 0 0) (xy 40 0) (xy 40 40))))"#,
        )
        .unwrap();
        let out_zone = plan_chamfer_corner(&zone, [10.2, 10.2], false, false).unwrap();
        assert!(out_zone.get("filled_polygon").is_none());
        let polys: Vec<Vec<[f64; 2]>> = out_zone
            .all("polygon")
            .map(|p| p.get("pts").unwrap().items().iter().skip(1).filter_map(xy_of).collect())
            .collect();
        assert_eq!(polys[0], vec![[0.0, 0.0], [40.0, 0.0], [40.0, 40.0], [0.0, 40.0]]);
        assert_eq!(polys[1], vec![[10.0, 11.0], [11.0, 10.0], [14.0, 10.0], [14.0, 14.0], [10.0, 14.0]]);

        // Refuses locked (local or group-inherited), vertex-constrained poly, non-poly, and arc-adjacent corners.
        assert!(plan_chamfer_corner(&big, [1.0, 1.0], true, false).is_err());
        assert!(plan_chamfer_corner(&big, [1.0, 1.0], false, true).is_err());
        let locked_poly = parse(
            r#"(gr_poly (locked yes) (pts (xy 0 0) (xy 40 0) (xy 40 40)) (layer "F.SilkS"))"#,
        )
        .unwrap();
        assert!(plan_chamfer_corner(&locked_poly, [1.0, 1.0], false, false).is_err());
        let arc_poly = parse(
            r#"(gr_poly (pts (xy 0 0) (xy 10 16) (xy 20 0) (xy 20 20) (arc (start 10 20) (mid 2.928932 17.071068) (end 0 10))) (layer "F.SilkS"))"#,
        )
        .unwrap();
        // Cursor on arc start (10,20) must refuse rather than silently cutting (10,16).
        assert!(plan_chamfer_corner(&arc_poly, [10.0, 20.0], false, false).is_err());
        // Cursor on (20,20), which is adjacent to the arc, must also refuse.
        assert!(plan_chamfer_corner(&arc_poly, [20.0, 20.0], false, false).is_err());
        let rect = parse(r#"(gr_rect (start 0 0) (end 10 10) (layer "F.SilkS"))"#).unwrap();
        assert!(plan_chamfer_corner(&rect, [0.0, 0.0], false, false).is_err());

        // Constraint lookup matches `vertex` anchor on both board and footprint constraints,
        // and ignores non-vertex anchors like `center`.
        let board_v = parse(r#"(kicad_pcb (constraint (type coincident) (members (member "u1" vertex 1))))"#).unwrap();
        assert!(board_has_vertex_constraint_for(&board_v, "u1"));
        assert!(!board_has_vertex_constraint_for(&board_v, "u2"));
        let fp_v = parse(r#"(kicad_pcb (footprint "U1" (constraint (type coincident) (members (member "u1" vertex 0)))))"#).unwrap();
        assert!(board_has_vertex_constraint_for(&fp_v, "u1"));
        let center_only = parse(r#"(kicad_pcb (constraint (type coincident) (members (member "u1" center))))"#).unwrap();
        assert!(!board_has_vertex_constraint_for(&center_only, "u1"));
    }
}
