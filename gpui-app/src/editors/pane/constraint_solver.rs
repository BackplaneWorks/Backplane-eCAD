//! 2D Geometric Constraint Solver, Auto-Constraints, and Canvas Overlay
//! (`pcbnew/constraints/board_constraint_adapter.cpp`, `constraint_system_2d.cpp`,
//! `constraint_builder.cpp`).
//!
//! Solves connected constraint clusters via damped Levenberg-Marquardt / Gauss-Newton over
//! normalized 2D coordinates, updating constrained shapes in the same undo step as the new
//! constraint, detecting locked-member and over-constrained conflicts, auto-constraining newly
//! drawn shapes (`SelectShapeAutoConstraints`), and building canvas overlay markers.
use super::geometric_constraints::{
    ConstraintKind, arc_center_radius_angle, is_arc, is_centered, is_circle, is_circle_or_arc,
    is_segment, measure_corner_angle_deg, xy_of,
};
use crate::canvas::{Item, Shape, XY};
use crate::editors::library::uuid;
use crate::editors::sexpr::{Sexpr, atom, list, num, quote};
use crate::engine::Delta;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Per-revision cache of board geometric constraints so hover/redraw and edit hooks do zero work
/// (no `doc.text()` and no `sexpr::parse`) on boards without constraints or unchanged revisions.
#[derive(Default)]
pub(in crate::editors::pane) struct ConstraintBoardCache {
    key: Option<(PathBuf, u64)>,
    has_constraints: bool,
    board: Option<Sexpr>,
}

impl ConstraintBoardCache {
    /// Goes on to this revision of a board without constraints if none was made since.
    pub(in crate::editors::pane) fn follow(&mut self, path: &Path, rev: u64, since: impl FnOnce(u64) -> Option<Arc<Delta>>) {
        if let Some((known, at)) = &mut self.key
            && known == path && *at != rev && !self.has_constraints
            && since(*at).is_some_and(|d| d.to == rev && !d.made("constraint"))
        {
            *at = rev;
        }
    }

    /// Whether the board is known to have no constraints at this revision.
    pub(in crate::editors::pane) fn known_empty(&self, path: &Path, rev: u64) -> bool {
        !self.has_constraints && self.key.as_ref().is_some_and(|(p, r)| p == path && *r == rev)
    }
    /// Takes in the text of the board when it was read for something else.
    pub(in crate::editors::pane) fn learn(&mut self, path: &Path, rev: u64, text: &str) {
        if !text.contains("(constraint") {
            (self.key, self.has_constraints, self.board) = (Some((path.to_path_buf(), rev)), false, None);
        }
    }

    pub(in crate::editors::pane) fn board_if_constrained(
        &mut self,
        path: &Path,
        rev: u64,
        read_text: impl FnOnce() -> Result<String, String>,
    ) -> Option<&Sexpr> {
        if self.key.as_ref().is_some_and(|(p, r)| p == path && *r == rev) {
            return if self.has_constraints { self.board.as_ref() } else { None };
        }
        let Ok(text) = read_text() else {
            return None;
        };
        let has = text.contains("(constraint");
        let parsed = if has {
            crate::editors::sexpr::parse(&text).ok()
        } else {
            None
        };
        let actually_has = parsed
            .as_ref()
            .is_some_and(|b| b.all("constraint").next().is_some());
        self.key = Some((path.to_path_buf(), rev));
        self.has_constraints = actually_has;
        self.board = if actually_has { parsed } else { None };
        self.board.as_ref()
    }
}

const SOLVE_TOL: f64 = 1e-5;
const CONFLICT_TOL: f64 = 1e-3;
const MOVE_EPS: f64 = 1e-6;
const AUTO_SNAP_MM: f64 = 0.05;

/// Cyan badge color for active driving constraints; amber for reference (`driving no`).
const DRIVING_COLOR: u32 = 0x22d3eee6;
const REFERENCE_COLOR: u32 = 0xf59e0be6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SolveStatus {
    Solved,
    AllLocked,
    Conflicting,
}

#[derive(Clone, Debug)]
pub(crate) struct SolveResult {
    pub status: SolveStatus,
    /// Modified board shape S-expressions (only shapes whose geometry actually moved).
    pub modified_shapes: Vec<Sexpr>,
    /// Updated reference-constraint S-expressions whose measured value changed.
    pub updated_refs: Vec<Sexpr>,
    pub max_residual: f64,
}

#[derive(Clone, Debug)]
enum ShapeGeom {
    Line {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Circle {
        cx: f64,
        cy: f64,
        r: f64,
        handle_angle: f64,
    },
    Arc {
        cx: f64,
        cy: f64,
        r: f64,
        a_start: f64,
        a_end: f64,
        ccw: bool,
    },
    Rect {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Point {
        x: f64,
        y: f64,
    },
}

#[derive(Clone, Debug)]
struct ClusterShape {
    uuid: String,
    node: Sexpr,
    locked: bool,
    geom: ShapeGeom,
    /// Starting index in the free parameter vector, if unlocked.
    param_offset: Option<usize>,
    param_count: usize,
}

#[derive(Clone, Debug)]
struct ParsedConstraint {
    uuid: String,
    kind: ConstraintKind,
    members: Vec<(String, String)>,
    value: Option<f64>,
    driving: bool,
    node: Sexpr,
}

fn kind_from_token(tok: &str) -> Option<ConstraintKind> {
    match tok {
        "parallel" => Some(ConstraintKind::Parallel),
        "perpendicular" => Some(ConstraintKind::Perpendicular),
        "equal_length" => Some(ConstraintKind::EqualLength),
        "collinear" => Some(ConstraintKind::Collinear),
        "angular_dimension" => Some(ConstraintKind::Angular),
        "tangent" => Some(ConstraintKind::Tangent),
        "horizontal" => Some(ConstraintKind::Horizontal),
        "vertical" => Some(ConstraintKind::Vertical),
        "fixed_length" => Some(ConstraintKind::FixedLength),
        "concentric" => Some(ConstraintKind::Concentric),
        "equal_radius" => Some(ConstraintKind::EqualRadius),
        "fixed_radius" => Some(ConstraintKind::FixedRadius),
        "arc_angle" => Some(ConstraintKind::ArcAngle),
        "fixed_position" => Some(ConstraintKind::FixedPosition),
        "coincident" => Some(ConstraintKind::Coincident),
        "point_on_line" => Some(ConstraintKind::PointOnLine),
        "midpoint" => Some(ConstraintKind::Midpoint),
        "symmetric" => Some(ConstraintKind::Symmetric),
        _ => None,
    }
}

fn is_node_locked(node: &Sexpr) -> bool {
    node.get("locked")
        .is_some_and(|l| l.arg(0).is_empty() || l.arg(0) == "yes")
}

fn parse_constraint_node(node: &Sexpr) -> Option<ParsedConstraint> {
    if node.key() != "constraint" {
        return None;
    }
    let kind = kind_from_token(&node.get("type")?.arg(0))?;
    let uuid = node.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
    let members: Vec<(String, String)> = node
        .get("members")?
        .all("member")
        .map(|m| (m.arg(0).to_ascii_lowercase(), m.arg(1)))
        .collect();
    let value = node
        .get("value")
        .and_then(|v| v.arg(0).parse::<f64>().ok())
        .filter(|v| v.is_finite());
    let driving = node
        .get("driving")
        .map(|d| d.arg(0) != "no")
        .unwrap_or(true);
    Some(ParsedConstraint {
        uuid,
        kind,
        members,
        value,
        driving,
        node: node.clone(),
    })
}

fn parse_shape_geom(node: &Sexpr) -> Option<ShapeGeom> {
    match node.key() {
        "gr_line" | "fp_line" => {
            let s = xy_of(node, "start")?;
            let e = xy_of(node, "end")?;
            Some(ShapeGeom::Line {
                x1: s.0,
                y1: s.1,
                x2: e.0,
                y2: e.1,
            })
        }
        "gr_circle" | "fp_circle" => {
            let c = xy_of(node, "center")?;
            let e = xy_of(node, "end")?;
            let dx = e.0 - c.0;
            let dy = e.1 - c.1;
            let r = dx.hypot(dy).max(1e-6);
            Some(ShapeGeom::Circle {
                cx: c.0,
                cy: c.1,
                r,
                handle_angle: dy.atan2(dx),
            })
        }
        "gr_arc" | "fp_arc" => {
            let s = xy_of(node, "start")?;
            let m = xy_of(node, "mid")?;
            let e = xy_of(node, "end")?;
            let ((cx, cy), r, _) = arc_center_radius_angle(s, m, e)?;
            let a_start = (s.1 - cy).atan2(s.0 - cx);
            let a_mid = (m.1 - cy).atan2(m.0 - cx);
            let a_end = (e.1 - cy).atan2(e.0 - cx);
            let norm = |a: f64| a.rem_euclid(std::f64::consts::TAU);
            let ccw = norm(a_mid - a_start) <= norm(a_end - a_start);
            Some(ShapeGeom::Arc {
                cx,
                cy,
                r,
                a_start,
                a_end,
                ccw,
            })
        }
        "gr_rect" | "fp_rect" => {
            let s = xy_of(node, "start")?;
            let e = xy_of(node, "end")?;
            Some(ShapeGeom::Rect {
                x1: s.0,
                y1: s.1,
                x2: e.0,
                y2: e.1,
            })
        }
        _ => {
            let p = xy_of(node, "at")
                .or_else(|| xy_of(node, "center"))
                .or_else(|| xy_of(node, "start"))?;
            Some(ShapeGeom::Point { x: p.0, y: p.1 })
        }
    }
}

fn geom_from_params(shape: &ClusterShape, params: &[f64]) -> ShapeGeom {
    let Some(off) = shape.param_offset else {
        return shape.geom.clone();
    };
    match &shape.geom {
        ShapeGeom::Line { .. } => ShapeGeom::Line {
            x1: params[off],
            y1: params[off + 1],
            x2: params[off + 2],
            y2: params[off + 3],
        },
        ShapeGeom::Circle { handle_angle, .. } => ShapeGeom::Circle {
            cx: params[off],
            cy: params[off + 1],
            r: params[off + 2].abs().max(1e-4),
            handle_angle: *handle_angle,
        },
        ShapeGeom::Arc { ccw, .. } => ShapeGeom::Arc {
            cx: params[off],
            cy: params[off + 1],
            r: params[off + 2].abs().max(1e-4),
            a_start: params[off + 3],
            a_end: params[off + 4],
            ccw: *ccw,
        },
        ShapeGeom::Rect { .. } => ShapeGeom::Rect {
            x1: params[off],
            y1: params[off + 1],
            x2: params[off + 2],
            y2: params[off + 3],
        },
        ShapeGeom::Point { .. } => ShapeGeom::Point {
            x: params[off],
            y: params[off + 1],
        },
    }
}

fn anchor_pos(geom: &ShapeGeom, anchor: &str) -> Option<(f64, f64)> {
    match geom {
        ShapeGeom::Line { x1, y1, x2, y2 } | ShapeGeom::Rect { x1, y1, x2, y2 } => match anchor {
            "start" | "whole" | "shape" => Some((*x1, *y1)),
            "end" => Some((*x2, *y2)),
            "mid" | "center" => Some(((x1 + x2) * 0.5, (y1 + y2) * 0.5)),
            _ => Some((*x1, *y1)),
        },
        ShapeGeom::Circle { cx, cy, r, handle_angle } => match anchor {
            "end" => Some((cx + r * handle_angle.cos(), cy + r * handle_angle.sin())),
            _ => Some((*cx, *cy)),
        },
        ShapeGeom::Arc { cx, cy, r, a_start, a_end, ccw } => match anchor {
            "center" => Some((*cx, *cy)),
            "end" => Some((cx + r * a_end.cos(), cy + r * a_end.sin())),
            "mid" => {
                let sweep = arc_sweep_rad(*a_start, *a_end, *ccw);
                let am = if *ccw { a_start + sweep * 0.5 } else { a_start - sweep * 0.5 };
                Some((cx + r * am.cos(), cy + r * am.sin()))
            }
            _ => Some((cx + r * a_start.cos(), cy + r * a_start.sin())),
        },
        ShapeGeom::Point { x, y } => Some((*x, *y)),
    }
}

fn arc_sweep_rad(a_start: f64, a_end: f64, ccw: bool) -> f64 {
    let norm = |a: f64| a.rem_euclid(std::f64::consts::TAU);
    if ccw {
        norm(a_end - a_start)
    } else {
        norm(a_start - a_end)
    }
}

fn set_xy(node: &mut Sexpr, key: &str, x: f64, y: f64) {
    if let Some(sub) = node.get_mut(key) {
        *sub = list(key, [num(x), num(y)]);
    }
}

fn apply_geom_to_sexpr(orig: &Sexpr, orig_geom: &ShapeGeom, new_geom: &ShapeGeom) -> Option<Sexpr> {
    let mut moved = false;
    let mut node = orig.clone();
    match (orig_geom, new_geom) {
        (
            ShapeGeom::Line { x1: ox1, y1: oy1, x2: ox2, y2: oy2 },
            ShapeGeom::Line { x1, y1, x2, y2 },
        )
        | (
            ShapeGeom::Rect { x1: ox1, y1: oy1, x2: ox2, y2: oy2 },
            ShapeGeom::Rect { x1, y1, x2, y2 },
        ) => {
            if (x1 - ox1).hypot(y1 - oy1) > MOVE_EPS || (x2 - ox2).hypot(y2 - oy2) > MOVE_EPS {
                set_xy(&mut node, "start", *x1, *y1);
                set_xy(&mut node, "end", *x2, *y2);
                moved = true;
            }
        }
        (
            ShapeGeom::Circle { cx: ocx, cy: ocy, r: or, .. },
            ShapeGeom::Circle { cx, cy, r, handle_angle },
        ) => {
            if (cx - ocx).hypot(cy - ocy) > MOVE_EPS || (r - or).abs() > MOVE_EPS {
                set_xy(&mut node, "center", *cx, *cy);
                set_xy(
                    &mut node,
                    "end",
                    cx + r * handle_angle.cos(),
                    cy + r * handle_angle.sin(),
                );
                moved = true;
            }
        }
        (
            ShapeGeom::Arc { cx: ocx, cy: ocy, r: or, a_start: oas, a_end: oae, .. },
            ShapeGeom::Arc { cx, cy, r, a_start, a_end, ccw },
        ) => {
            if (cx - ocx).hypot(cy - ocy) > MOVE_EPS
                || (r - or).abs() > MOVE_EPS
                || (a_start - oas).abs() > 1e-7
                || (a_end - oae).abs() > 1e-7
            {
                let sx = cx + r * a_start.cos();
                let sy = cy + r * a_start.sin();
                let ex = cx + r * a_end.cos();
                let ey = cy + r * a_end.sin();
                let sweep = arc_sweep_rad(*a_start, *a_end, *ccw);
                let am = if *ccw { a_start + sweep * 0.5 } else { a_start - sweep * 0.5 };
                let mx = cx + r * am.cos();
                let my = cy + r * am.sin();
                set_xy(&mut node, "start", sx, sy);
                set_xy(&mut node, "mid", mx, my);
                set_xy(&mut node, "end", ex, ey);
                moved = true;
            }
        }
        (ShapeGeom::Point { x: ox, y: oy }, ShapeGeom::Point { x, y }) => {
            if (x - ox).hypot(y - oy) > MOVE_EPS {
                if node.get("at").is_some() {
                    set_xy(&mut node, "at", *x, *y);
                } else if node.get("center").is_some() {
                    set_xy(&mut node, "center", *x, *y);
                } else {
                    set_xy(&mut node, "start", *x, *y);
                }
                moved = true;
            }
        }
        _ => {}
    }
    moved.then_some(node)
}

/// Evaluate all driving constraint residuals + optional pin anchor on the cluster.
fn eval_residuals(
    shapes: &[ClusterShape],
    idx_by_uuid: &HashMap<String, usize>,
    constraints: &[ParsedConstraint],
    initial_geoms: &[ShapeGeom],
    pin: Option<(usize, &'static str, (f64, f64))>,
    params: &[f64],
    initial_params: &[f64],
) -> (Vec<f64>, f64) {
    let cur: Vec<ShapeGeom> = shapes.iter().map(|s| geom_from_params(s, params)).collect();
    let mut res = Vec::new();
    let mut max_constraint_res: f64 = 0.0;

    let mut push_c = |v: f64| {
        max_constraint_res = max_constraint_res.max(v.abs());
        res.push(v);
    };

    for c in constraints {
        if !c.driving {
            continue;
        }
        let get = |i: usize| -> Option<(usize, &ShapeGeom, &str)> {
            let (u, a) = c.members.get(i)?;
            let &idx = idx_by_uuid.get(u)?;
            Some((idx, &cur[idx], a.as_str()))
        };
        match c.kind {
            ConstraintKind::Parallel => {
                if let (Some((_, ShapeGeom::Line { x1, y1, x2, y2 }, _)), Some((_, ShapeGeom::Line { x1: x3, y1: y3, x2: x4, y2: y4 }, _))) =
                    (get(0), get(1))
                {
                    let (dx1, dy1) = (x2 - x1, y2 - y1);
                    let (dx2, dy2) = (x4 - x3, y4 - y3);
                    let l1 = dx1.hypot(dy1).max(1e-6);
                    let l2 = dx2.hypot(dy2).max(1e-6);
                    push_c((dx1 * dy2 - dy1 * dx2) / l1.min(l2).max(1e-6) * (l1.min(l2) / l1.max(l2)).max(0.25));
                }
            }
            ConstraintKind::Perpendicular => {
                if let (Some((_, ShapeGeom::Line { x1, y1, x2, y2 }, _)), Some((_, ShapeGeom::Line { x1: x3, y1: y3, x2: x4, y2: y4 }, _))) =
                    (get(0), get(1))
                {
                    let (dx1, dy1) = (x2 - x1, y2 - y1);
                    let (dx2, dy2) = (x4 - x3, y4 - y3);
                    let l1 = dx1.hypot(dy1).max(1e-6);
                    let l2 = dx2.hypot(dy2).max(1e-6);
                    push_c((dx1 * dx2 + dy1 * dy2) / l1.max(l2));
                }
            }
            ConstraintKind::EqualLength => {
                if let (Some((_, ShapeGeom::Line { x1, y1, x2, y2 }, _)), Some((_, ShapeGeom::Line { x1: x3, y1: y3, x2: x4, y2: y4 }, _))) =
                    (get(0), get(1))
                {
                    push_c((x2 - x1).hypot(y2 - y1) - (x4 - x3).hypot(y4 - y3));
                }
            }
            ConstraintKind::Collinear => {
                if let (Some((_, ShapeGeom::Line { x1, y1, x2, y2 }, _)), Some((_, ShapeGeom::Line { x1: x3, y1: y3, x2: x4, y2: y4 }, _))) =
                    (get(0), get(1))
                {
                    let (dx1, dy1) = (x2 - x1, y2 - y1);
                    let l1 = dx1.hypot(dy1).max(1e-6);
                    // Both endpoints of line 2 lie on line 1.
                    push_c(((x3 - x1) * dy1 - (y3 - y1) * dx1) / l1);
                    push_c(((x4 - x1) * dy1 - (y4 - y1) * dx1) / l1);
                }
            }
            ConstraintKind::Horizontal => {
                if c.members.len() == 1 {
                    if let Some((_, ShapeGeom::Line { y1, y2, .. }, _)) = get(0) {
                        push_c(y2 - y1);
                    }
                } else if let (Some((_, g0, a0)), Some((_, g1, a1))) = (get(0), get(1))
                    && let (Some(p0), Some(p1)) = (anchor_pos(g0, a0), anchor_pos(g1, a1))
                {
                    push_c(p1.1 - p0.1);
                }
            }
            ConstraintKind::Vertical => {
                if c.members.len() == 1 {
                    if let Some((_, ShapeGeom::Line { x1, x2, .. }, _)) = get(0) {
                        push_c(x2 - x1);
                    }
                } else if let (Some((_, g0, a0)), Some((_, g1, a1))) = (get(0), get(1))
                    && let (Some(p0), Some(p1)) = (anchor_pos(g0, a0), anchor_pos(g1, a1))
                {
                    push_c(p1.0 - p0.0);
                }
            }
            ConstraintKind::FixedLength => {
                if let (Some(target), Some((_, ShapeGeom::Line { x1, y1, x2, y2 }, _))) = (c.value, get(0)) {
                    push_c((x2 - x1).hypot(y2 - y1) - target);
                }
            }
            ConstraintKind::Concentric => {
                if let (Some((_, g0, _)), Some((_, g1, _))) = (get(0), get(1))
                    && let (Some(c0), Some(c1)) = (anchor_pos(g0, "center"), anchor_pos(g1, "center"))
                {
                    push_c(c0.0 - c1.0);
                    push_c(c0.1 - c1.1);
                }
            }
            ConstraintKind::EqualRadius => {
                let rad = |g: &ShapeGeom| match g {
                    ShapeGeom::Circle { r, .. } | ShapeGeom::Arc { r, .. } => Some(*r),
                    _ => None,
                };
                if let (Some((_, g0, _)), Some((_, g1, _))) = (get(0), get(1))
                    && let (Some(r0), Some(r1)) = (rad(g0), rad(g1))
                {
                    push_c(r0 - r1);
                }
            }
            ConstraintKind::FixedRadius => {
                let rad = |g: &ShapeGeom| match g {
                    ShapeGeom::Circle { r, .. } | ShapeGeom::Arc { r, .. } => Some(*r),
                    _ => None,
                };
                if let (Some(target), Some((_, g0, _))) = (c.value, get(0))
                    && let Some(r0) = rad(g0)
                {
                    push_c(r0 - target);
                }
            }
            ConstraintKind::ArcAngle => {
                if let (Some(target_deg), Some((_, ShapeGeom::Arc { a_start, a_end, ccw, r, .. }, _))) =
                    (c.value, get(0))
                {
                    let sweep_deg = arc_sweep_rad(*a_start, *a_end, *ccw).to_degrees();
                    // Scale angle error into mm-equivalent magnitude so tolerance matches.
                    push_c((sweep_deg - target_deg).to_radians() * r.max(1.0));
                }
            }
            ConstraintKind::Angular => {
                if let (
                    Some(target_deg),
                    Some((_, ShapeGeom::Line { x1, y1, x2, y2 }, _)),
                    Some((_, ShapeGeom::Line { x1: x3, y1: y3, x2: x4, y2: y4 }, _)),
                ) = (c.value, get(0), get(1))
                    && let Some(deg) = measure_corner_angle_deg(((*x1, *y1), (*x2, *y2)), ((*x3, *y3), (*x4, *y4)))
                {
                    let scale = (x2 - x1).hypot(y2 - y1).min((x4 - x3).hypot(y4 - y3)).max(1.0);
                    push_c((deg - target_deg).to_radians() * scale);
                }
            }
            ConstraintKind::Tangent => {
                if let (Some((_, g0, _)), Some((_, g1, _))) = (get(0), get(1)) {
                    let circle_of = |g: &ShapeGeom| match g {
                        ShapeGeom::Circle { cx, cy, r, .. } | ShapeGeom::Arc { cx, cy, r, .. } => {
                            Some((*cx, *cy, *r))
                        }
                        _ => None,
                    };
                    match (g0, g1) {
                        (ShapeGeom::Line { x1, y1, x2, y2 }, other)
                        | (other, ShapeGeom::Line { x1, y1, x2, y2 }) => {
                            if let Some((cx, cy, r)) = circle_of(other) {
                                let (dx, dy) = (x2 - x1, y2 - y1);
                                let l = dx.hypot(dy).max(1e-6);
                                let dist = ((cx - x1) * dy - (cy - y1) * dx).abs() / l;
                                push_c(dist - r);
                            }
                        }
                        _ => {
                            if let (Some((c1x, c1y, r1)), Some((c2x, c2y, r2))) =
                                (circle_of(g0), circle_of(g1))
                            {
                                let d = (c2x - c1x).hypot(c2y - c1y);
                                let ext = (d - (r1 + r2)).abs();
                                let int = (d - (r1 - r2).abs()).abs();
                                if ext <= int {
                                    push_c(d - (r1 + r2));
                                } else {
                                    push_c(d - (r1 - r2).abs());
                                }
                            }
                        }
                    }
                }
            }
            ConstraintKind::FixedPosition => {
                if let Some((idx, g0, a0)) = get(0)
                    && let (Some(p), Some(p0)) =
                        (anchor_pos(g0, a0), anchor_pos(&initial_geoms[idx], a0))
                {
                    push_c(p.0 - p0.0);
                    push_c(p.1 - p0.1);
                }
            }
            ConstraintKind::Coincident => {
                if let (Some((_, g0, a0)), Some((_, g1, a1))) = (get(0), get(1))
                    && let (Some(p0), Some(p1)) = (anchor_pos(g0, a0), anchor_pos(g1, a1))
                {
                    push_c(p0.0 - p1.0);
                    push_c(p0.1 - p1.1);
                }
            }
            ConstraintKind::PointOnLine => {
                if let (Some((_, g0, a0)), Some((_, g1, _))) = (get(0), get(1))
                    && let Some(p) = anchor_pos(g0, a0)
                {
                    match g1 {
                        ShapeGeom::Line { x1, y1, x2, y2 } => {
                            let (dx, dy) = (x2 - x1, y2 - y1);
                            let l = dx.hypot(dy).max(1e-6);
                            push_c(((p.0 - x1) * dy - (p.1 - y1) * dx) / l);
                        }
                        ShapeGeom::Circle { cx, cy, r, .. } | ShapeGeom::Arc { cx, cy, r, .. } => {
                            push_c((p.0 - cx).hypot(p.1 - cy) - r);
                        }
                        _ => {}
                    }
                }
            }
            ConstraintKind::Midpoint => {
                if let (Some((_, g0, a0)), Some((_, ShapeGeom::Line { x1, y1, x2, y2 }, _))) =
                    (get(0), get(1))
                    && let Some(p) = anchor_pos(g0, a0)
                {
                    push_c(p.0 - (x1 + x2) * 0.5);
                    push_c(p.1 - (y1 + y2) * 0.5);
                }
            }
            ConstraintKind::Symmetric => {
                if let (
                    Some((_, g0, a0)),
                    Some((_, g1, a1)),
                    Some((_, ShapeGeom::Line { x1, y1, x2, y2 }, _)),
                ) = (get(0), get(1), get(2))
                    && let (Some(p0), Some(p1)) = (anchor_pos(g0, a0), anchor_pos(g1, a1))
                {
                    let (dx, dy) = (x2 - x1, y2 - y1);
                    let l = dx.hypot(dy).max(1e-6);
                    let mx = (p0.0 + p1.0) * 0.5;
                    let my = (p0.1 + p1.1) * 0.5;
                    // Midpoint lies on axis line.
                    push_c(((mx - x1) * dy - (my - y1) * dx) / l);
                    // Vector (p1 - p0) is perpendicular to axis line.
                    push_c(((p1.0 - p0.0) * dx + (p1.1 - p0.1) * dy) / l);
                }
            }
        }
    }

    // Soft pin on the first member's primary anchor (matches ApplyConstraintImmediately).
    if let Some((idx, anc, target)) = pin
        && let Some(p) = anchor_pos(&cur[idx], anc)
    {
        const W_PIN: f64 = 0.05;
        res.push((p.0 - target.0) * W_PIN);
        res.push((p.1 - target.1) * W_PIN);
    }

    // Tiny stabilization toward initial parameters for minimum-movement under-constrained solves.
    const W_STAB: f64 = 1e-4;
    for (p, p0) in params.iter().zip(initial_params.iter()) {
        res.push((p - p0) * W_STAB);
    }

    (res, max_constraint_res)
}

/// Solve `A x = b` via Gaussian elimination with partial pivoting.
fn solve_linear(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for col in 0..n {
        let mut pivot = col;
        let mut max_val = a[col][col].abs();
        for (row, rvec) in a.iter().enumerate().skip(col + 1) {
            if rvec[col].abs() > max_val {
                max_val = rvec[col].abs();
                pivot = row;
            }
        }
        if max_val < 1e-14 {
            return None;
        }
        if pivot != col {
            a.swap(col, pivot);
            b.swap(col, pivot);
        }
        let diag = a[col][col];
        for row in (col + 1)..n {
            let f = a[row][col] / diag;
            if f.abs() < 1e-15 {
                continue;
            }
            for k in col..n {
                a[row][k] -= f * a[col][k];
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = vec![0.0; n];
    for row in (0..n).rev() {
        let mut sum = b[row];
        for k in (row + 1)..n {
            sum -= a[row][k] * x[k];
        }
        x[row] = sum / a[row][row];
    }
    Some(x)
}

/// Solve the connected constraint cluster on `board` containing `extra_constraint` (or `seed_uuids`).
/// Returns `SolveStatus::AllLocked` if every member of the new constraint is locked and unsatisfied,
/// `SolveStatus::Conflicting` if constraints cannot be simultaneously satisfied, or
/// `SolveStatus::Solved` with all modified shape `Sexpr`s.
pub(crate) fn solve_cluster(
    board: &Sexpr,
    extra_constraint: Option<&Sexpr>,
    seed_uuids: &[String],
) -> SolveResult {
    // 1. Collect all top-level shapes and constraints.
    let mut shape_nodes: HashMap<String, Sexpr> = HashMap::new();
    let mut all_constraints: Vec<ParsedConstraint> = Vec::new();
    for child in board.items().iter().skip(1) {
        if child.key() == "constraint" {
            if let Some(pc) = parse_constraint_node(child) {
                all_constraints.push(pc);
            }
        } else if let Some(u) = child.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty()) {
            shape_nodes.insert(u.to_ascii_lowercase(), child.clone());
        }
    }
    let new_pc = extra_constraint.and_then(parse_constraint_node);
    if let Some(ref pc) = new_pc {
        all_constraints.push(pc.clone());
    }

    // 2. BFS connected component from seeds.
    let mut cluster_shapes: BTreeSet<String> = seed_uuids
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if let Some(ref pc) = new_pc {
        for (u, _) in &pc.members {
            cluster_shapes.insert(u.clone());
        }
    }
    let mut queue: VecDeque<String> = cluster_shapes.iter().cloned().collect();
    let mut cluster_c_idx: BTreeSet<usize> = BTreeSet::new();
    while let Some(u) = queue.pop_front() {
        for (ci, c) in all_constraints.iter().enumerate() {
            if cluster_c_idx.contains(&ci) {
                continue;
            }
            if c.members.iter().any(|(mu, _)| mu == &u) {
                cluster_c_idx.insert(ci);
                for (mu, _) in &c.members {
                    if cluster_shapes.insert(mu.clone()) {
                        queue.push_back(mu.clone());
                    }
                }
            }
        }
    }

    let constraints: Vec<ParsedConstraint> = cluster_c_idx
        .into_iter()
        .map(|i| all_constraints[i].clone())
        .collect();

    // 3. Parameterize shapes in cluster.
    let mut shapes: Vec<ClusterShape> = Vec::new();
    let mut idx_by_uuid: HashMap<String, usize> = HashMap::new();
    let mut params: Vec<f64> = Vec::new();
    for u in &cluster_shapes {
        let Some(node) = shape_nodes.get(u) else {
            continue;
        };
        let Some(geom) = parse_shape_geom(node) else {
            continue;
        };
        let locked = is_node_locked(node);
        let (param_offset, param_count) = if locked {
            (None, 0)
        } else {
            let off = params.len();
            match &geom {
                ShapeGeom::Line { x1, y1, x2, y2 } | ShapeGeom::Rect { x1, y1, x2, y2 } => {
                    params.extend_from_slice(&[*x1, *y1, *x2, *y2]);
                    (Some(off), 4)
                }
                ShapeGeom::Circle { cx, cy, r, .. } => {
                    params.extend_from_slice(&[*cx, *cy, *r]);
                    (Some(off), 3)
                }
                ShapeGeom::Arc { cx, cy, r, a_start, a_end, .. } => {
                    params.extend_from_slice(&[*cx, *cy, *r, *a_start, *a_end]);
                    (Some(off), 5)
                }
                ShapeGeom::Point { x, y } => {
                    params.extend_from_slice(&[*x, *y]);
                    (Some(off), 2)
                }
            }
        };
        let idx = shapes.len();
        idx_by_uuid.insert(u.clone(), idx);
        shapes.push(ClusterShape {
            uuid: u.clone(),
            node: node.clone(),
            locked,
            geom,
            param_offset,
            param_count,
        });
    }

    let initial_geoms: Vec<ShapeGeom> = shapes.iter().map(|s| s.geom.clone()).collect();
    let initial_params = params.clone();

    // Pin first member's primary anchor if we're adding a new constraint (matches ApplyConstraintImmediately).
    let pin = new_pc.as_ref().and_then(|pc| {
        let (u, anc) = pc.members.first()?;
        let &idx = idx_by_uuid.get(u)?;
        let pin_anc: &'static str = match anc.as_str() {
            "end" => "end",
            "center" => "center",
            "mid" => "mid",
            _ => match shapes[idx].geom {
                ShapeGeom::Circle { .. } => "center",
                _ => "start",
            },
        };
        let p = anchor_pos(&shapes[idx].geom, pin_anc)?;
        Some((idx, pin_anc, p))
    });

    // Check if already satisfied (or all locked).
    let (_, init_max) = eval_residuals(
        &shapes,
        &idx_by_uuid,
        &constraints,
        &initial_geoms,
        pin,
        &params,
        &initial_params,
    );
    if let Some(ref pc) = new_pc {
        let all_locked = pc.members.iter().all(|(u, _)| {
            idx_by_uuid
                .get(u)
                .is_none_or(|&i| shapes[i].locked)
        });
        if all_locked && init_max > CONFLICT_TOL {
            return SolveResult {
                status: SolveStatus::AllLocked,
                modified_shapes: vec![],
                updated_refs: vec![],
                max_residual: init_max,
            };
        }
    }

    // 4. Levenberg-Marquardt iterations.
    let n = params.len();
    let mut lambda = 1e-3;
    let mut max_res = init_max;
    if n > 0 && init_max > SOLVE_TOL {
        for _iter in 0..80 {
            let (r0, mr) = eval_residuals(
                &shapes,
                &idx_by_uuid,
                &constraints,
                &initial_geoms,
                pin,
                &params,
                &initial_params,
            );
            max_res = mr;
            if max_res <= SOLVE_TOL {
                break;
            }
            let m = r0.len();
            let cost0: f64 = r0.iter().map(|v| v * v).sum();

            // Numerical Jacobian (central differences for accuracy).
            let mut j = vec![vec![0.0; n]; m];
            let eps = 1e-6;
            for col in 0..n {
                let saved = params[col];
                params[col] = saved + eps;
                let (rp, _) = eval_residuals(
                    &shapes,
                    &idx_by_uuid,
                    &constraints,
                    &initial_geoms,
                    pin,
                    &params,
                    &initial_params,
                );
                params[col] = saved - eps;
                let (rm, _) = eval_residuals(
                    &shapes,
                    &idx_by_uuid,
                    &constraints,
                    &initial_geoms,
                    pin,
                    &params,
                    &initial_params,
                );
                params[col] = saved;
                for row in 0..m {
                    j[row][col] = (rp[row] - rm[row]) / (2.0 * eps);
                }
            }

            // Build normal equations J^T J and -J^T r0.
            let mut jtj = vec![vec![0.0; n]; n];
            let mut rhs = vec![0.0; n];
            for row in 0..m {
                for a in 0..n {
                    let ja = j[row][a];
                    rhs[a] -= ja * r0[row];
                    for b in a..n {
                        jtj[a][b] += ja * j[row][b];
                    }
                }
            }
            for a in 0..n {
                for b in 0..a {
                    jtj[a][b] = jtj[b][a];
                }
                jtj[a][a] += lambda * jtj[a][a].max(1.0) + 1e-9;
            }

            let Some(step) = solve_linear(jtj, rhs) else {
                lambda *= 10.0;
                continue;
            };
            let trial: Vec<f64> = params.iter().zip(&step).map(|(p, d)| p + d).collect();
            let (rt, mr_t) = eval_residuals(
                &shapes,
                &idx_by_uuid,
                &constraints,
                &initial_geoms,
                pin,
                &trial,
                &initial_params,
            );
            let cost_t: f64 = rt.iter().map(|v| v * v).sum();
            if cost_t < cost0 {
                params = trial;
                max_res = mr_t;
                lambda = (lambda * 0.3).max(1e-9);
                if step.iter().map(|d| d.abs()).fold(0.0_f64, f64::max) < 1e-7 && max_res <= SOLVE_TOL {
                    break;
                }
            } else {
                lambda = (lambda * 5.0).min(1e6);
            }
        }
    }

    if max_res > CONFLICT_TOL {
        return SolveResult {
            status: SolveStatus::Conflicting,
            modified_shapes: vec![],
            updated_refs: vec![],
            max_residual: max_res,
        };
    }

    let mut modified_shapes = Vec::new();
    for (i, shape) in shapes.iter().enumerate() {
        let solved_geom = geom_from_params(shape, &params);
        if let Some(updated) = apply_geom_to_sexpr(&shape.node, &initial_geoms[i], &solved_geom) {
            modified_shapes.push(updated);
        }
    }

    // Update any reference (`driving no`) constraints in the cluster whose measured value changed.
    let solved_geoms: Vec<ShapeGeom> = shapes.iter().map(|s| geom_from_params(s, &params)).collect();
    let mut updated_refs = Vec::new();
    for c in &constraints {
        if c.driving || c.value.is_none() {
            continue;
        }
        let measured = match c.kind {
            ConstraintKind::FixedLength => c
                .members
                .first()
                .and_then(|(u, _)| idx_by_uuid.get(u))
                .and_then(|&i| match solved_geoms[i] {
                    ShapeGeom::Line { x1, y1, x2, y2 } => Some((x2 - x1).hypot(y2 - y1)),
                    _ => None,
                }),
            ConstraintKind::FixedRadius => c
                .members
                .first()
                .and_then(|(u, _)| idx_by_uuid.get(u))
                .and_then(|&i| match solved_geoms[i] {
                    ShapeGeom::Circle { r, .. } | ShapeGeom::Arc { r, .. } => Some(r),
                    _ => None,
                }),
            ConstraintKind::ArcAngle => c
                .members
                .first()
                .and_then(|(u, _)| idx_by_uuid.get(u))
                .and_then(|&i| match solved_geoms[i] {
                    ShapeGeom::Arc { a_start, a_end, ccw, .. } => {
                        Some(arc_sweep_rad(a_start, a_end, ccw).to_degrees())
                    }
                    _ => None,
                }),
            ConstraintKind::Angular => {
                if let (Some((u0, _)), Some((u1, _))) = (c.members.first(), c.members.get(1))
                    && let (Some(&i0), Some(&i1)) = (idx_by_uuid.get(u0), idx_by_uuid.get(u1))
                    && let (
                        ShapeGeom::Line { x1, y1, x2, y2 },
                        ShapeGeom::Line { x1: x3, y1: y3, x2: x4, y2: y4 },
                    ) = (&solved_geoms[i0], &solved_geoms[i1])
                {
                    measure_corner_angle_deg(((*x1, *y1), (*x2, *y2)), ((*x3, *y3), (*x4, *y4)))
                } else {
                    None
                }
            }
            _ => None,
        };
        if let (Some(old_v), Some(new_v)) = (c.value, measured)
            && (new_v - old_v).abs() > 1e-4
        {
            let mut node = c.node.clone();
            if let Some(vn) = node.get_mut("value") {
                *vn = list("value", [num(new_v)]);
            }
            updated_refs.push(node);
        }
    }

    SolveResult {
        status: SolveStatus::Solved,
        modified_shapes,
        updated_refs,
        max_residual: max_res,
    }
}

/// Auto-constrain a newly drawn shape against existing board geometry (`SelectShapeAutoConstraints`,
/// `constraint_builder.cpp:1570-1593`).
pub(crate) fn select_shape_auto_constraints(
    board: &Sexpr,
    new_shape: &Sexpr,
    axis_constraint: bool,
) -> Vec<Sexpr> {
    let Some(new_uuid) = new_shape
        .get("uuid")
        .map(|u| u.arg(0))
        .filter(|s| !s.is_empty())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let make_c = |kind: ConstraintKind, members: Vec<(&str, &str)>| -> Sexpr {
        let uid = uuid();
        let mnodes: Vec<Sexpr> = members
            .into_iter()
            .map(|(u, a)| list("member", [quote(u), atom(a)]))
            .collect();
        list(
            "constraint",
            [
                list("type", [atom(kind.sexpr_type())]),
                list("uuid", [uid]),
                list("members", mnodes),
            ],
        )
    };

    // 1. Circle / ellipse: center concentricity with existing centered shapes.
    if is_centered(new_shape) && !is_arc(new_shape) {
        if let Some(c_new) = xy_of(new_shape, "center") {
            for child in board.items().iter().skip(1) {
                let Some(u) = child.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty()) else {
                    continue;
                };
                if u.eq_ignore_ascii_case(&new_uuid) || !is_centered(child) {
                    continue;
                }
                let c_other = if is_arc(child) {
                    xy_of(child, "start")
                        .and_then(|s| xy_of(child, "mid").and_then(|m| xy_of(child, "end").and_then(|e| arc_center_radius_angle(s, m, e))))
                        .map(|(c, _, _)| c)
                } else {
                    xy_of(child, "center")
                };
                if let Some(co) = c_other
                    && (co.0 - c_new.0).hypot(co.1 - c_new.1) <= AUTO_SNAP_MM
                {
                    out.push(make_c(
                        ConstraintKind::Concentric,
                        vec![(&new_uuid, "whole"), (&u, "whole")],
                    ));
                    break;
                }
            }
        }
        return out;
    }

    // 2. Segment / arc: endpoint coincidents with existing board shapes.
    let mut new_ends: Vec<(&str, (f64, f64))> = Vec::new();
    if is_segment(new_shape) || is_arc(new_shape) {
        if let Some(s) = xy_of(new_shape, "start") {
            new_ends.push(("start", s));
        }
        if let Some(e) = xy_of(new_shape, "end") {
            new_ends.push(("end", e));
        }
    }
    for (end_anc, ep) in &new_ends {
        for child in board.items().iter().skip(1) {
            let Some(u) = child.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty()) else {
                continue;
            };
            if u.eq_ignore_ascii_case(&new_uuid) || child.key() == "constraint" {
                continue;
            }
            let Some(geom) = parse_shape_geom(child) else {
                continue;
            };
            let candidates: &[&str] = match geom {
                ShapeGeom::Line { .. } | ShapeGeom::Rect { .. } => &["start", "end"],
                ShapeGeom::Arc { .. } => &["start", "end", "center"],
                ShapeGeom::Circle { .. } => &["center"],
                ShapeGeom::Point { .. } => &["center"],
            };
            let mut matched = false;
            for &oa in candidates {
                if let Some(op) = anchor_pos(&geom, oa)
                    && (op.0 - ep.0).hypot(op.1 - ep.1) <= AUTO_SNAP_MM
                {
                    out.push(make_c(
                        ConstraintKind::Coincident,
                        vec![(&new_uuid, end_anc), (&u, oa)],
                    ));
                    matched = true;
                    break;
                }
            }
            if matched {
                break;
            }
        }
    }

    // 3. Axis constraint (Horizontal / Vertical) for newly drawn segments.
    if axis_constraint
        && is_segment(new_shape)
        && let (Some(s), Some(e)) = (xy_of(new_shape, "start"), xy_of(new_shape, "end"))
    {
        let dx = (e.0 - s.0).abs();
        let dy = (e.1 - s.1).abs();
        if dy <= 1e-3 && dx > 1e-3 {
            out.push(make_c(ConstraintKind::Horizontal, vec![(&new_uuid, "whole")]));
        } else if dx <= 1e-3 && dy > 1e-3 {
            out.push(make_c(ConstraintKind::Vertical, vec![(&new_uuid, "whole")]));
        }
    }
    out
}

/// Build canvas overlay markers for geometric constraints (`showConstraints` always vs hover).
pub(crate) fn build_constraint_overlay(
    board: &Sexpr,
    always_show: bool,
    hovered_uuid: Option<&str>,
) -> Vec<Item> {
    if !always_show && hovered_uuid.is_none() {
        return Vec::new();
    }
    let hovered_lower = hovered_uuid.map(|s| s.to_ascii_lowercase());
    let mut geoms: HashMap<String, ShapeGeom> = HashMap::new();
    for child in board.items().iter().skip(1) {
        if child.key() == "constraint" {
            continue;
        }
        if let Some(u) = child.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty())
            && let Some(g) = parse_shape_geom(child)
        {
            geoms.insert(u.to_ascii_lowercase(), g);
        }
    }

    let mut items = Vec::new();
    let badge_r = 0.45;
    let stroke = 0.08;
    for node in board.all("constraint") {
        let Some(pc) = parse_constraint_node(node) else {
            continue;
        };
        if !always_show
            && let Some(ref hu) = hovered_lower
            && !pc.members.iter().any(|(u, _)| u == hu)
        {
            continue;
        }
        // Compute badge anchor position (midpoint of member anchor positions).
        let mut pts = Vec::new();
        for (u, a) in &pc.members {
            if let Some(g) = geoms.get(u) {
                let pos = if a == "whole" || a == "shape" {
                    anchor_pos(g, "mid").or_else(|| anchor_pos(g, "center"))
                } else {
                    anchor_pos(g, a)
                };
                if let Some(p) = pos {
                    pts.push(p);
                }
            }
        }
        if pts.is_empty() {
            continue;
        }
        let cx = pts.iter().map(|p| p.0).sum::<f64>() / pts.len() as f64;
        let cy = pts.iter().map(|p| p.1).sum::<f64>() / pts.len() as f64;
        let color = if pc.driving { DRIVING_COLOR } else { REFERENCE_COLOR };
        items.push(Item {
            id: 0,
            layer: 0,
            color,
            shape: Shape::Circle([cx, cy], badge_r, stroke),
        });
        // Add a crisp inner glyph stroke for horizontal/vertical/parallel/perpendicular/coincident.
        let half = badge_r * 0.55;
        let mut add_line = |p0: XY, p1: XY| {
            items.push(Item {
                id: 0,
                layer: 0,
                color,
                shape: Shape::Line(p0, p1, stroke),
            });
        };
        match pc.kind {
            ConstraintKind::Horizontal => add_line([cx - half, cy], [cx + half, cy]),
            ConstraintKind::Vertical => add_line([cx, cy - half], [cx, cy + half]),
            ConstraintKind::Parallel => {
                add_line([cx - half * 0.6, cy + half], [cx, cy - half]);
                add_line([cx, cy + half], [cx + half * 0.6, cy - half]);
            }
            ConstraintKind::Perpendicular => {
                add_line([cx - half, cy + half * 0.5], [cx + half, cy + half * 0.5]);
                add_line([cx, cy + half * 0.5], [cx, cy - half]);
            }
            ConstraintKind::Coincident | ConstraintKind::FixedPosition => {
                items.push(Item {
                    id: 0,
                    layer: 0,
                    color,
                    shape: Shape::Circle([cx, cy], half * 0.5, 0.0),
                });
            }
            _ => {
                add_line([cx - half * 0.6, cy - half * 0.3], [cx + half * 0.6, cy - half * 0.3]);
                add_line([cx - half * 0.6, cy + half * 0.3], [cx + half * 0.6, cy + half * 0.3]);
            }
        }
    }
    items
}

/// Find the closest concrete anchor `(uuid, anchor_name)` on `board` to a canvas click `xy`.
pub(crate) fn pick_anchor_at(board: &Sexpr, xy: XY, max_dist_mm: f64) -> Option<(String, &'static str)> {
    let mut best: Option<(f64, String, &'static str)> = None;
    for child in board.items().iter().skip(1) {
        if child.key() == "constraint" {
            continue;
        }
        let Some(u) = child.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(geom) = parse_shape_geom(child) else {
            continue;
        };
        let anchors: &[&str] = match geom {
            ShapeGeom::Line { .. } | ShapeGeom::Rect { .. } => &["start", "end", "mid"],
            ShapeGeom::Arc { .. } => &["start", "end", "center", "mid"],
            ShapeGeom::Circle { .. } => &["center", "end"],
            ShapeGeom::Point { .. } => &["center"],
        };
        for &anc in anchors {
            if let Some(p) = anchor_pos(&geom, anc) {
                let d = (p.0 - xy[0]).hypot(p.1 - xy[1]);
                if d <= max_dist_mm && best.as_ref().is_none_or(|(bd, _, _)| d < *bd) {
                    best = Some((d, u.clone(), anc));
                }
            }
        }
    }
    best.map(|(_, u, a)| (u, a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::geometric_constraints::{build_constraint_from_board, ConstraintKind};
    use core::prelude::v1::test;

    const L1: &str = "11111111-0000-0000-0000-000000000001";
    const L2: &str = "11111111-0000-0000-0000-000000000002";
    const L3: &str = "11111111-0000-0000-0000-000000000003";
    const C1: &str = "22222222-0000-0000-0000-000000000001";
    const C2: &str = "22222222-0000-0000-0000-000000000002";
    const A1: &str = "33333333-0000-0000-0000-000000000001";

    fn line_of(solved: &SolveResult, uuid: &str) -> ((f64, f64), (f64, f64)) {
        let n = solved
            .modified_shapes
            .iter()
            .find(|s| s.get("uuid").is_some_and(|u| u.arg(0).eq_ignore_ascii_case(uuid)))
            .expect("shape should have been modified");
        (xy_of(n, "start").unwrap(), xy_of(n, "end").unwrap())
    }

    #[test]
    fn solves_horizontal_vertical_fixed_length_and_parallel_perpendicular() {
        // Slanted line (0,0)->(10,3) constrained Horizontal -> y2 becomes 0.
        let board = crate::editors::sexpr::parse(
            r#"(kicad_pcb (version 20261031)
                (gr_line (start 0 0) (end 10 3) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000001"))
                (gr_line (start 0 10) (end 8 14) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000002"))
            )"#,
        )
        .unwrap();
        let hc = build_constraint_from_board(&board, ConstraintKind::Horizontal, &[L1.into()]).unwrap();
        let res = solve_cluster(&board, Some(&hc.sexpr), &[]);
        assert_eq!(res.status, SolveStatus::Solved);
        let (s, e) = line_of(&res, L1);
        assert!((s.1 - e.1).abs() < 1e-4, "expected horizontal: {s:?} -> {e:?}");

        // Fixed length 20mm on (0,0)->(10,0) -> length becomes 20mm.
        let board2 = crate::editors::sexpr::parse(
            r#"(kicad_pcb (version 20261031)
                (gr_line (start 0 0) (end 10 0) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000001"))
            )"#,
        )
        .unwrap();
        let mut fl = build_constraint_from_board(&board2, ConstraintKind::FixedLength, &[L1.into()]).unwrap();
        *fl.sexpr.get_mut("value").unwrap() = list("value", [num(20.0)]);
        let res = solve_cluster(&board2, Some(&fl.sexpr), &[]);
        assert_eq!(res.status, SolveStatus::Solved);
        let (s, e) = line_of(&res, L1);
        assert!(((e.0 - s.0).hypot(e.1 - s.1) - 20.0).abs() < 1e-4);

        // Parallel on L1 (0,0)->(10,0) and L2 (0,10)->(8,14).
        let pc = build_constraint_from_board(&board, ConstraintKind::Parallel, &[L1.into(), L2.into()]).unwrap();
        let res = solve_cluster(&board, Some(&pc.sexpr), &[]);
        assert_eq!(res.status, SolveStatus::Solved);
        assert!(res.max_residual < 1e-4);

        // Perpendicular on L1 and L2.
        let perp = build_constraint_from_board(&board, ConstraintKind::Perpendicular, &[L1.into(), L2.into()]).unwrap();
        let res = solve_cluster(&board, Some(&perp.sexpr), &[]);
        assert_eq!(res.status, SolveStatus::Solved);
        assert!(res.max_residual < 1e-4);
    }

    #[test]
    fn solves_circles_arcs_coincident_midpoint_symmetric_and_detects_locked_and_conflict() {
        let board = crate::editors::sexpr::parse(
            r#"(kicad_pcb (version 20261031)
                (gr_circle (center 0 0) (end 5 0) (layer "F.SilkS") (uuid "22222222-0000-0000-0000-000000000001"))
                (gr_circle (center 4 3) (end 7 3) (layer "F.SilkS") (uuid "22222222-0000-0000-0000-000000000002"))
                (gr_arc (start 5 0) (mid 0 5) (end -5 0) (layer "F.SilkS") (uuid "33333333-0000-0000-0000-000000000001"))
                (gr_line (start 0 0) (end 10 0) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000001"))
                (gr_line (start 12 2) (end 12 10) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000002"))
                (gr_line (start 2 0) (end 2 10) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000003"))
            )"#,
        )
        .unwrap();

        // Concentric C1 & C2 -> centers coincide.
        let conc = build_constraint_from_board(&board, ConstraintKind::Concentric, &[C1.into(), C2.into()]).unwrap();
        let res = solve_cluster(&board, Some(&conc.sexpr), &[]);
        assert_eq!(res.status, SolveStatus::Solved);
        assert!(res.max_residual < 1e-4);

        // Equal radius C1 (5mm) & C2 (3mm).
        let eqr = build_constraint_from_board(&board, ConstraintKind::EqualRadius, &[C1.into(), C2.into()]).unwrap();
        let res = solve_cluster(&board, Some(&eqr.sexpr), &[]);
        assert_eq!(res.status, SolveStatus::Solved);
        assert!(res.max_residual < 1e-4);

        // ArcAngle changed from 180 deg to 90 deg.
        let mut aa = build_constraint_from_board(&board, ConstraintKind::ArcAngle, &[A1.into()]).unwrap();
        *aa.sexpr.get_mut("value").unwrap() = list("value", [num(90.0)]);
        let res = solve_cluster(&board, Some(&aa.sexpr), &[]);
        assert_eq!(res.status, SolveStatus::Solved);
        assert!(res.max_residual < 1e-4);

        // Coincident L1.end (10,0) and L2.start (12,2).
        let coinc = build_constraint_from_board(&board, ConstraintKind::Coincident, &[L1.into(), L2.into()]).unwrap();
        let res = solve_cluster(&board, Some(&coinc.sexpr), &[]);
        assert_eq!(res.status, SolveStatus::Solved);
        assert!(res.max_residual < 1e-4);

        // Symmetric C1 and C2 about L3.
        let sym = build_constraint_from_board(&board, ConstraintKind::Symmetric, &[C1.into(), C2.into(), L3.into()]).unwrap();
        let res = solve_cluster(&board, Some(&sym.sexpr), &[]);
        assert_eq!(res.status, SolveStatus::Solved);
        assert!(res.max_residual < 1e-4);

        // All-locked refusal: locked slanted line cannot be made horizontal.
        let locked_board = crate::editors::sexpr::parse(
            r#"(kicad_pcb (version 20261031)
                (gr_line (start 0 0) (end 10 3) (layer "Edge.Cuts") (locked yes) (uuid "11111111-0000-0000-0000-000000000001"))
            )"#,
        )
        .unwrap();
        let hc = build_constraint_from_board(&locked_board, ConstraintKind::Horizontal, &[L1.into()]).unwrap();
        let res = solve_cluster(&locked_board, Some(&hc.sexpr), &[]);
        assert_eq!(res.status, SolveStatus::AllLocked);

        // Conflict detection: line constrained to BOTH FixedLength 10 and FixedLength 20.
        let conflict_board = crate::editors::sexpr::parse(
            r#"(kicad_pcb (version 20261031)
                (gr_line (start 0 0) (end 10 0) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000001"))
                (constraint (type fixed_length) (uuid "cccccccc-0000-0000-0000-000000000001")
                    (members (member "11111111-0000-0000-0000-000000000001" whole)) (value 10))
            )"#,
        )
        .unwrap();
        let bad = crate::editors::sexpr::parse(
            r#"(constraint (type fixed_length) (uuid "cccccccc-0000-0000-0000-000000000002")
                (members (member "11111111-0000-0000-0000-000000000001" whole)) (value 20))"#,
        )
        .unwrap();
        let res = solve_cluster(&conflict_board, Some(&bad), &[]);
        assert_eq!(res.status, SolveStatus::Conflicting);
    }

    #[test]
    fn auto_constraints_overlay_and_anchor_picking_work() {
        let board = crate::editors::sexpr::parse(
            r#"(kicad_pcb (version 20261031)
                (gr_line (start 0 0) (end 10 0) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000001"))
                (constraint (type horizontal) (uuid "cccccccc-0000-0000-0000-000000000001")
                    (members (member "11111111-0000-0000-0000-000000000001" whole)))
            )"#,
        )
        .unwrap();
        // Overlay: hidden when always=false & no hover; shown when hovered or always=true.
        assert!(build_constraint_overlay(&board, false, None).is_empty());
        assert!(!build_constraint_overlay(&board, false, Some(L1)).is_empty());
        assert!(!build_constraint_overlay(&board, true, None).is_empty());

        // Click near L1 end (10, 0) picks ("11111...", "end"); click near start (0, 0) picks "start".
        assert_eq!(pick_anchor_at(&board, [9.9, 0.1], 1.0), Some((L1.into(), "end")));
        assert_eq!(pick_anchor_at(&board, [0.1, 0.0], 1.0), Some((L1.into(), "start")));

        // Auto-constraints on a newly drawn vertical line starting at (10, 0) -> coincident + vertical!
        let new_line = crate::editors::sexpr::parse(
            r#"(gr_line (start 10 0) (end 10 8) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000002"))"#,
        )
        .unwrap();
        let autos = select_shape_auto_constraints(&board, &new_line, true);
        let types: Vec<String> = autos.iter().map(|c| c.get("type").unwrap().arg(0)).collect();
        assert!(types.contains(&"coincident".to_string()), "{types:?}");
        assert!(types.contains(&"vertical".to_string()), "{types:?}");

        // Cache: unconstrained board is read once per revision and skipped on subsequent calls.
        let mut cache = ConstraintBoardCache::default();
        let mut reads = 0usize;
        let path = Path::new("plain.kicad_pcb");
        assert!(cache.board_if_constrained(path, 1, || { reads += 1; Ok("(kicad_pcb (version 20261031))".into()) }).is_none());
        assert!(cache.board_if_constrained(path, 1, || { reads += 1; Ok("(kicad_pcb (version 20261031))".into()) }).is_none());
        assert_eq!(reads, 1, "unconstrained board should not re-read on same revision");

        // Constrained board is parsed once per revision and reused.
        let cpath = Path::new("constrained.kicad_pcb");
        let mut creads = 0usize;
        let raw = r#"(kicad_pcb (version 20261031) (constraint (type horizontal) (uuid "cccccccc-0000-0000-0000-000000000001") (members (member "11111111-0000-0000-0000-000000000001" whole))))"#;
        assert!(cache.board_if_constrained(cpath, 7, || { creads += 1; Ok(raw.into()) }).is_some());
        assert!(cache.board_if_constrained(cpath, 7, || { creads += 1; Ok(raw.into()) }).is_some());
        assert_eq!(creads, 1, "constrained board should reuse parsed cache on same revision");
    }
}
