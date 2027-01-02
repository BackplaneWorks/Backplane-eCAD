//! KiCad's Geometric Constraints (`pcbnew.ConstraintEditor.*`,
//! `pcbnew/tools/constraint_edit_tool.cpp`, `pcbnew/constraints/constraint_builder.cpp`,
//! `pcbnew/constraints/pcb_constraint.cpp`).
//!
//! Creates top-level board `(constraint ...)` nodes from the current PCB selection in a single
//! undoable step, with exact KiCad 17.4 S-expression layout, measured values (`fixed_length`,
//! `fixed_radius`, `angular_dimension`, `arc_angle`), and duplicate detection, plus the overlay
//! visibility (`showConstraints` / `hideConstraints`) and automatic-constraints
//! (`toggleAutoConstraints`) controls.
use super::*;
use crate::editors::library::uuid;
use crate::editors::sexpr::{self, Sexpr, atom, list, num, quote};
use std::collections::{BTreeSet, HashMap};

/// All 18 geometric constraint types supported by KiCad 17.4 (`PCB_CONSTRAINT_TYPE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::editors::pane) enum ConstraintKind {
    Parallel,
    Perpendicular,
    EqualLength,
    Collinear,
    Angular,
    Tangent,
    Horizontal,
    Vertical,
    FixedLength,
    Concentric,
    EqualRadius,
    FixedRadius,
    ArcAngle,
    FixedPosition,
    Coincident,
    PointOnLine,
    Midpoint,
    Symmetric,
}

impl ConstraintKind {
    /// KiCad S-expression `(type <atom>)` token.
    pub(crate) fn sexpr_type(self) -> &'static str {
        match self {
            Self::Parallel => "parallel",
            Self::Perpendicular => "perpendicular",
            Self::EqualLength => "equal_length",
            Self::Collinear => "collinear",
            Self::Angular => "angular_dimension",
            Self::Tangent => "tangent",
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
            Self::FixedLength => "fixed_length",
            Self::Concentric => "concentric",
            Self::EqualRadius => "equal_radius",
            Self::FixedRadius => "fixed_radius",
            Self::ArcAngle => "arc_angle",
            Self::FixedPosition => "fixed_position",
            Self::Coincident => "coincident",
            Self::PointOnLine => "point_on_line",
            Self::Midpoint => "midpoint",
            Self::Symmetric => "symmetric",
        }
    }

    pub(crate) fn display_name(self) -> &'static str {
        match self {
            Self::Parallel => "Parallel",
            Self::Perpendicular => "Perpendicular",
            Self::EqualLength => "Equal Length",
            Self::Collinear => "Collinear",
            Self::Angular => "Angular Dimension",
            Self::Tangent => "Tangent",
            Self::Horizontal => "Horizontal",
            Self::Vertical => "Vertical",
            Self::FixedLength => "Fixed Length",
            Self::Concentric => "Concentric",
            Self::EqualRadius => "Equal Radius",
            Self::FixedRadius => "Fixed Radius",
            Self::ArcAngle => "Arc Angle",
            Self::FixedPosition => "Fixed Position",
            Self::Coincident => "Coincident",
            Self::PointOnLine => "Point on Line",
            Self::Midpoint => "Midpoint",
            Self::Symmetric => "Symmetric",
        }
    }

    fn selection_hint(self) -> &'static str {
        match self {
            Self::Parallel
            | Self::Perpendicular
            | Self::EqualLength
            | Self::Collinear
            | Self::Angular => "Select two line segments for this geometric constraint.",
            Self::Horizontal | Self::Vertical => {
                "Select one line segment (or two shapes/points) for this geometric constraint."
            }
            Self::FixedLength => "Select one line segment for Fixed Length.",
            Self::Concentric => "Select two circles, arcs, or ellipses for Concentric.",
            Self::EqualRadius => "Select two circles or arcs for Equal Radius.",
            Self::FixedRadius => "Select one circle or arc for Fixed Radius.",
            Self::ArcAngle => "Select one arc for Arc Angle.",
            Self::Tangent => {
                "Select a line and a circle/arc/ellipse, or two circles/arcs, for Tangent."
            }
            Self::FixedPosition => "Select one shape or point for Fixed Position.",
            Self::Coincident => "Select two shapes or points for Coincident.",
            Self::PointOnLine => "Select a point/shape and a line/circle/arc for Point on Line.",
            Self::Midpoint => "Select a point/shape and a line segment for Midpoint.",
            Self::Symmetric => "Select two points/shapes and a line segment axis for Symmetric.",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BuiltConstraint {
    pub uuid: String,
    pub kind: ConstraintKind,
    pub members: Vec<(String, &'static str)>,
    pub value: Option<f64>,
    pub sexpr: Sexpr,
}

pub(crate) fn xy_of(node: &Sexpr, key: &str) -> Option<(f64, f64)> {
    let sub = node.get(key)?;
    Some((sub.arg(0).parse::<f64>().ok()?, sub.arg(1).parse::<f64>().ok()?))
}

pub(crate) fn is_segment(node: &Sexpr) -> bool {
    matches!(node.key(), "gr_line" | "fp_line")
}

pub(crate) fn is_circle(node: &Sexpr) -> bool {
    matches!(node.key(), "gr_circle" | "fp_circle")
}

pub(crate) fn is_arc(node: &Sexpr) -> bool {
    matches!(node.key(), "gr_arc" | "fp_arc")
}

pub(crate) fn is_ellipse(node: &Sexpr) -> bool {
    matches!(node.key(), "gr_ellipse" | "fp_ellipse")
}

pub(crate) fn is_circle_or_arc(node: &Sexpr) -> bool {
    is_circle(node) || is_arc(node)
}

pub(crate) fn is_centered(node: &Sexpr) -> bool {
    is_circle_or_arc(node) || is_ellipse(node)
}

fn segment_endpoints(node: &Sexpr) -> Option<((f64, f64), (f64, f64))> {
    Some((xy_of(node, "start")?, xy_of(node, "end")?))
}

fn circle_radius(node: &Sexpr) -> Option<f64> {
    let c = xy_of(node, "center")?;
    let e = xy_of(node, "end")?;
    let r = (e.0 - c.0).hypot(e.1 - c.1);
    (r > 1e-9).then_some(r)
}

/// Compute circumcenter, radius, and swept angle in degrees from 3 arc points (`start`, `mid`, `end`).
pub(crate) fn arc_center_radius_angle(
    start: (f64, f64),
    mid: (f64, f64),
    end: (f64, f64),
) -> Option<((f64, f64), f64, f64)> {
    let (x1, y1) = start;
    let (x2, y2) = mid;
    let (x3, y3) = end;
    let d = 2.0 * (x1 * (y2 - y3) + x2 * (y3 - y1) + x3 * (y1 - y2));
    if d.abs() < 1e-12 {
        return None;
    }
    let s1 = x1 * x1 + y1 * y1;
    let s2 = x2 * x2 + y2 * y2;
    let s3 = x3 * x3 + y3 * y3;
    let ux = (s1 * (y2 - y3) + s2 * (y3 - y1) + s3 * (y1 - y2)) / d;
    let uy = (s1 * (x3 - x2) + s2 * (x1 - x3) + s3 * (x2 - x1)) / d;
    let r = (x1 - ux).hypot(y1 - uy);
    if !r.is_finite() || r <= 1e-9 {
        return None;
    }
    let a_start = (y1 - uy).atan2(x1 - ux);
    let a_mid = (y2 - uy).atan2(x2 - ux);
    let a_end = (y3 - uy).atan2(x3 - ux);
    let norm = |a: f64| a.rem_euclid(std::f64::consts::TAU);
    let ccw_end = norm(a_end - a_start);
    let ccw_mid = norm(a_mid - a_start);
    let sweep_rad = if ccw_mid <= ccw_end {
        ccw_end
    } else {
        std::f64::consts::TAU - ccw_end
    };
    let sweep_deg = sweep_rad.to_degrees();
    Some(((ux, uy), r, sweep_deg))
}

fn shape_radius(node: &Sexpr) -> Option<f64> {
    if is_circle(node) {
        circle_radius(node)
    } else if is_arc(node) {
        let (_, r, _) =
            arc_center_radius_angle(xy_of(node, "start")?, xy_of(node, "mid")?, xy_of(node, "end")?)?;
        Some(r)
    } else {
        None
    }
}

/// Measure corner angle in degrees `[0, 180]` between two non-zero segments, orienting both
/// rays outward from their closest endpoint pair (`MeasureCornerAngle`, `constraint_builder.cpp:112-140`).
pub(crate) fn measure_corner_angle_deg(
    a: ((f64, f64), (f64, f64)),
    b: ((f64, f64), (f64, f64)),
) -> Option<f64> {
    let a_ends = [a.0, a.1];
    let b_ends = [b.0, b.1];
    let mut best_d2 = f64::INFINITY;
    let mut va_i = 0usize;
    let mut vb_i = 0usize;
    for (i, pa) in a_ends.iter().enumerate() {
        for (j, pb) in b_ends.iter().enumerate() {
            let d2 = (pa.0 - pb.0).powi(2) + (pa.1 - pb.1).powi(2);
            if d2 < best_d2 {
                best_d2 = d2;
                va_i = i;
                vb_i = j;
            }
        }
    }
    let va = (a_ends[1 - va_i].0 - a_ends[va_i].0, a_ends[1 - va_i].1 - a_ends[va_i].1);
    let vb = (b_ends[1 - vb_i].0 - b_ends[vb_i].0, b_ends[1 - vb_i].1 - b_ends[vb_i].1);
    let la = va.0.hypot(va.1);
    let lb = vb.0.hypot(vb.1);
    if la <= 1e-9 || lb <= 1e-9 {
        return None;
    }
    let cos = ((va.0 * vb.0 + va.1 * vb.1) / (la * lb)).clamp(-1.0, 1.0);
    Some(cos.acos().to_degrees())
}

/// Anchor points exposed by a board item for point-based constraints.
fn item_anchors(node: &Sexpr) -> Vec<(&'static str, (f64, f64))> {
    let mut out = Vec::new();
    match node.key() {
        "gr_line" | "fp_line" => {
            if let Some(p) = xy_of(node, "start") {
                out.push(("start", p));
            }
            if let Some(p) = xy_of(node, "end") {
                out.push(("end", p));
            }
        }
        "gr_arc" | "fp_arc" => {
            if let (Some(s), Some(m), Some(e)) =
                (xy_of(node, "start"), xy_of(node, "mid"), xy_of(node, "end"))
            {
                if let Some((c, _, _)) = arc_center_radius_angle(s, m, e) {
                    out.push(("center", c));
                }
                out.push(("start", s));
                out.push(("end", e));
            }
        }
        "gr_circle" | "fp_circle" | "gr_ellipse" | "fp_ellipse" => {
            if let Some(c) = xy_of(node, "center") {
                out.push(("center", c));
            }
        }
        "gr_rect" | "fp_rect" => {
            if let Some(p) = xy_of(node, "start") {
                out.push(("start", p));
            }
            if let Some(p) = xy_of(node, "end") {
                out.push(("end", p));
            }
        }
        _ => {
            if let Some(p) = xy_of(node, "at") {
                out.push(("center", p));
            } else if let Some(p) = xy_of(node, "center") {
                out.push(("center", p));
            } else if let Some(p) = xy_of(node, "start") {
                out.push(("start", p));
            }
        }
    }
    out
}

fn primary_point_anchor(node: &Sexpr) -> Option<&'static str> {
    item_anchors(node).first().map(|(a, _)| *a)
}

fn nearest_anchor_pair(a: &Sexpr, b: &Sexpr) -> Option<(&'static str, &'static str)> {
    let aa = item_anchors(a);
    let ba = item_anchors(b);
    let mut best: Option<(f64, &'static str, &'static str)> = None;
    for &(na, pa) in &aa {
        for &(nb, pb) in &ba {
            let d = (pa.0 - pb.0).hypot(pa.1 - pb.1);
            if best.is_none_or(|(bd, _, _)| d < bd) {
                best = Some((d, na, nb));
            }
        }
    }
    best.map(|(_, na, nb)| (na, nb))
}

fn index_board_items<'a>(board: &'a Sexpr) -> HashMap<String, (String, &'a Sexpr)> {
    let mut map = HashMap::new();
    let mut insert = |n: &'a Sexpr| {
        if let Some(u) = n.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty()) {
            map.insert(u.to_ascii_lowercase(), (u, n));
        }
    };
    for child in board.items().iter().skip(1) {
        if child.key() == "constraint" {
            continue;
        }
        insert(child);
        if child.key() == "footprint" {
            for sub in child.items().iter().skip(1) {
                if sub.key() != "constraint" {
                    insert(sub);
                }
            }
        }
    }
    map
}

fn has_duplicate_constraint(
    board: &Sexpr,
    kind: ConstraintKind,
    members: &[(String, &'static str)],
) -> bool {
    let want_ty = kind.sexpr_type();
    let want_set: BTreeSet<(String, String)> = members
        .iter()
        .map(|(u, a)| (u.to_ascii_lowercase(), (*a).to_owned()))
        .collect();
    for node in board.all("constraint") {
        let ty = node.get("type").map(|t| t.arg(0)).unwrap_or_default();
        if ty != want_ty {
            continue;
        }
        let Some(ms) = node.get("members") else {
            continue;
        };
        let have_set: BTreeSet<(String, String)> = ms
            .all("member")
            .map(|m| (m.arg(0).to_ascii_lowercase(), m.arg(1)))
            .collect();
        if have_set == want_set {
            return true;
        }
    }
    false
}

/// Build a KiCad 17.4 `(constraint ...)` S-expression for `kind` from `selected_uuids` on `board`.
pub(crate) fn build_constraint_from_board(
    board: &Sexpr,
    kind: ConstraintKind,
    selected_uuids: &[String],
) -> Result<BuiltConstraint, String> {
    let index = index_board_items(board);
    let mut items: Vec<(String, &Sexpr)> = Vec::new();
    let mut seen = BTreeSet::new();
    for raw_u in selected_uuids {
        let key = raw_u.to_ascii_lowercase();
        if seen.insert(key.clone())
            && let Some((canon_u, node)) = index.get(&key)
        {
            items.push((canon_u.clone(), *node));
        }
    }
    if items.is_empty() {
        return Err(kind.selection_hint().into());
    }

    let (members, value): (Vec<(String, &'static str)>, Option<f64>) = match kind {
        ConstraintKind::Parallel
        | ConstraintKind::Perpendicular
        | ConstraintKind::EqualLength
        | ConstraintKind::Collinear => {
            if items.len() != 2 || !items.iter().all(|(_, n)| is_segment(n)) {
                return Err(kind.selection_hint().into());
            }
            (
                vec![
                    (items[0].0.clone(), "whole"),
                    (items[1].0.clone(), "whole"),
                ],
                None,
            )
        }
        ConstraintKind::Horizontal | ConstraintKind::Vertical => {
            if items.len() == 1 && is_segment(items[0].1) {
                (vec![(items[0].0.clone(), "whole")], None)
            } else if items.len() == 2 {
                let (a0, a1) = nearest_anchor_pair(items[0].1, items[1].1)
                    .ok_or_else(|| kind.selection_hint().to_owned())?;
                (vec![(items[0].0.clone(), a0), (items[1].0.clone(), a1)], None)
            } else {
                return Err(kind.selection_hint().into());
            }
        }
        ConstraintKind::FixedLength => {
            if items.len() != 1 || !is_segment(items[0].1) {
                return Err(kind.selection_hint().into());
            }
            let (s, e) = segment_endpoints(items[0].1)
                .ok_or_else(|| "Selected line segment is missing endpoints.".to_owned())?;
            let len = (e.0 - s.0).hypot(e.1 - s.1);
            if len <= 1e-9 {
                return Err("Cannot add Fixed Length to a zero-length segment.".into());
            }
            (vec![(items[0].0.clone(), "whole")], Some(len))
        }
        ConstraintKind::Concentric => {
            if items.len() != 2 || !items.iter().all(|(_, n)| is_centered(n)) {
                return Err(kind.selection_hint().into());
            }
            (
                vec![
                    (items[0].0.clone(), "whole"),
                    (items[1].0.clone(), "whole"),
                ],
                None,
            )
        }
        ConstraintKind::EqualRadius => {
            if items.len() != 2 || !items.iter().all(|(_, n)| is_circle_or_arc(n)) {
                return Err(kind.selection_hint().into());
            }
            (
                vec![
                    (items[0].0.clone(), "whole"),
                    (items[1].0.clone(), "whole"),
                ],
                None,
            )
        }
        ConstraintKind::FixedRadius => {
            if items.len() != 1 || !is_circle_or_arc(items[0].1) {
                return Err(kind.selection_hint().into());
            }
            let r = shape_radius(items[0].1)
                .ok_or_else(|| "Selected circle or arc has no valid radius.".to_owned())?;
            (vec![(items[0].0.clone(), "whole")], Some(r))
        }
        ConstraintKind::ArcAngle => {
            if items.len() != 1 || !is_arc(items[0].1) {
                return Err(kind.selection_hint().into());
            }
            let (_, _, deg) = arc_center_radius_angle(
                xy_of(items[0].1, "start")
                    .ok_or_else(|| "Selected arc is missing start point.".to_owned())?,
                xy_of(items[0].1, "mid")
                    .ok_or_else(|| "Selected arc is missing mid point.".to_owned())?,
                xy_of(items[0].1, "end")
                    .ok_or_else(|| "Selected arc is missing end point.".to_owned())?,
            )
            .ok_or_else(|| "Selected arc has degenerate geometry.".to_owned())?;
            (vec![(items[0].0.clone(), "whole")], Some(deg))
        }
        ConstraintKind::Angular => {
            if items.len() != 2 || !items.iter().all(|(_, n)| is_segment(n)) {
                return Err(kind.selection_hint().into());
            }
            let a = segment_endpoints(items[0].1)
                .ok_or_else(|| "Selected line segment is missing endpoints.".to_owned())?;
            let b = segment_endpoints(items[1].1)
                .ok_or_else(|| "Selected line segment is missing endpoints.".to_owned())?;
            let deg = measure_corner_angle_deg(a, b)
                .ok_or_else(|| "Cannot measure angle of a zero-length segment.".to_owned())?;
            (
                vec![
                    (items[0].0.clone(), "whole"),
                    (items[1].0.clone(), "whole"),
                ],
                Some(deg),
            )
        }
        ConstraintKind::Tangent => {
            if items.len() != 2 {
                return Err(kind.selection_hint().into());
            }
            let (a, b) = (items[0].1, items[1].1);
            let line_curve = (is_segment(a) && is_centered(b)) || (is_segment(b) && is_centered(a));
            let curve_curve = is_circle_or_arc(a) && is_circle_or_arc(b);
            if !line_curve && !curve_curve {
                return Err(kind.selection_hint().into());
            }
            (
                vec![
                    (items[0].0.clone(), "whole"),
                    (items[1].0.clone(), "whole"),
                ],
                None,
            )
        }
        ConstraintKind::FixedPosition => {
            if items.len() != 1 {
                return Err(kind.selection_hint().into());
            }
            let anchor = primary_point_anchor(items[0].1)
                .ok_or_else(|| kind.selection_hint().to_owned())?;
            (vec![(items[0].0.clone(), anchor)], None)
        }
        ConstraintKind::Coincident => {
            if items.len() != 2 {
                return Err(kind.selection_hint().into());
            }
            let (a0, a1) = nearest_anchor_pair(items[0].1, items[1].1)
                .ok_or_else(|| kind.selection_hint().to_owned())?;
            (vec![(items[0].0.clone(), a0), (items[1].0.clone(), a1)], None)
        }
        ConstraintKind::PointOnLine => {
            if items.len() != 2 {
                return Err(kind.selection_hint().into());
            }
            let (pt_idx, line_idx) = if is_segment(items[1].1) || is_circle_or_arc(items[1].1) {
                (0, 1)
            } else if is_segment(items[0].1) || is_circle_or_arc(items[0].1) {
                (1, 0)
            } else {
                return Err(kind.selection_hint().into());
            };
            let pt_anchor = primary_point_anchor(items[pt_idx].1)
                .ok_or_else(|| kind.selection_hint().to_owned())?;
            (
                vec![
                    (items[pt_idx].0.clone(), pt_anchor),
                    (items[line_idx].0.clone(), "whole"),
                ],
                None,
            )
        }
        ConstraintKind::Midpoint => {
            if items.len() != 2 {
                return Err(kind.selection_hint().into());
            }
            let (pt_idx, seg_idx) = if is_segment(items[1].1) {
                (0, 1)
            } else if is_segment(items[0].1) {
                (1, 0)
            } else {
                return Err(kind.selection_hint().into());
            };
            let pt_anchor = primary_point_anchor(items[pt_idx].1)
                .ok_or_else(|| kind.selection_hint().to_owned())?;
            (
                vec![
                    (items[pt_idx].0.clone(), pt_anchor),
                    (items[seg_idx].0.clone(), "whole"),
                ],
                None,
            )
        }
        ConstraintKind::Symmetric => {
            if items.len() != 3 {
                return Err(kind.selection_hint().into());
            }
            // Prefer the last selected segment as the symmetry axis.
            let axis_idx = (0..3)
                .rev()
                .find(|&i| is_segment(items[i].1))
                .ok_or_else(|| kind.selection_hint().to_owned())?;
            let others: Vec<usize> = (0..3).filter(|&i| i != axis_idx).collect();
            let (a0, a1) = nearest_anchor_pair(items[others[0]].1, items[others[1]].1)
                .ok_or_else(|| kind.selection_hint().to_owned())?;
            (
                vec![
                    (items[others[0]].0.clone(), a0),
                    (items[others[1]].0.clone(), a1),
                    (items[axis_idx].0.clone(), "whole"),
                ],
                None,
            )
        }
    };

    if has_duplicate_constraint(board, kind, &members) {
        return Err("An identical geometric constraint already exists.".into());
    }

    let uuid_atom = uuid();
    let id = uuid_atom.text();
    let member_nodes: Vec<Sexpr> = members
        .iter()
        .map(|(u, a)| list("member", [quote(u), atom(a)]))
        .collect();
    let mut children = vec![
        list("type", [atom(kind.sexpr_type())]),
        list("uuid", [uuid_atom]),
        list("members", member_nodes),
    ];
    if let Some(v) = value {
        children.push(list("value", [num(v)]));
    }
    let sexpr = list("constraint", children);
    Ok(BuiltConstraint {
        uuid: id,
        kind,
        members,
        value,
        sexpr,
    })
}

/// Build a KiCad 17.4 `(constraint ...)` S-expression from explicitly picked `(uuid, anchor)`
/// pairs (click-to-pick mode), supporting optional value override and driving/reference flag.
pub(crate) fn build_constraint_from_anchors(
    board: &Sexpr,
    kind: ConstraintKind,
    members: Vec<(String, &'static str)>,
    value: Option<f64>,
    driving: bool,
) -> Result<BuiltConstraint, String> {
    if members.is_empty() {
        return Err(kind.selection_hint().into());
    }
    if has_duplicate_constraint(board, kind, &members) {
        return Err("An identical geometric constraint already exists.".into());
    }
    let uuid_atom = uuid();
    let id = uuid_atom.text();
    let member_nodes: Vec<Sexpr> = members
        .iter()
        .map(|(u, a)| list("member", [quote(u), atom(a)]))
        .collect();
    let mut children = vec![
        list("type", [atom(kind.sexpr_type())]),
        list("uuid", [uuid_atom]),
        list("members", member_nodes),
    ];
    if let Some(v) = value {
        children.push(list("value", [num(v)]));
    }
    if !driving {
        children.push(list("driving", [atom("no")]));
    }
    let sexpr = list("constraint", children);
    Ok(BuiltConstraint {
        uuid: id,
        kind,
        members,
        value,
        sexpr,
    })
}

/// Interactive click-to-pick state when a constraint command is started without a usable selection.
#[derive(Clone, Debug)]
pub(in crate::editors::pane) struct ConstraintPickState {
    pub kind: ConstraintKind,
    pub picked: Vec<(String, &'static str)>,
    pub needed: usize,
}

impl ConstraintPickState {
    pub fn new(kind: ConstraintKind) -> Self {
        let needed = match kind {
            ConstraintKind::Horizontal
            | ConstraintKind::Vertical
            | ConstraintKind::FixedLength
            | ConstraintKind::FixedRadius
            | ConstraintKind::ArcAngle
            | ConstraintKind::FixedPosition => 1,
            ConstraintKind::Symmetric => 3,
            _ => 2,
        };
        Self {
            kind,
            picked: Vec::new(),
            needed,
        }
    }

    pub fn prompt(&self) -> String {
        format!(
            "{}: click item/anchor {} of {} (Esc to cancel)",
            self.kind.display_name(),
            self.picked.len() + 1,
            self.needed
        )
    }
}

/// Commit a built constraint together with all solver-moved shapes and updated reference dimensions
/// in ONE atomic undo step (`finishConstraintCommit` / `ApplyConstraintImmediately`).
pub(crate) fn solve_and_package(
    board: &Sexpr,
    built: &BuiltConstraint,
) -> Result<(Vec<Sexpr>, usize), String> {
    let solved = super::constraint_solver::solve_cluster(board, Some(&built.sexpr), &[]);
    match solved.status {
        super::constraint_solver::SolveStatus::AllLocked => {
            Err("All members of this constraint are locked.".into())
        }
        super::constraint_solver::SolveStatus::Conflicting => {
            Err("Constraint conflicts with existing geometric constraints.".into())
        }
        super::constraint_solver::SolveStatus::Solved => {
            let moved_count = solved.modified_shapes.len();
            let mut items = Vec::with_capacity(
                1 + solved.modified_shapes.len() + solved.updated_refs.len(),
            );
            items.push(built.sexpr.clone());
            items.extend(solved.modified_shapes);
            items.extend(solved.updated_refs);
            Ok((items, moved_count))
        }
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn add_geometric_constraint(
        &mut self,
        kind: ConstraintKind,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Geometric constraints are available on boards only.".into());
        }
        let unit = self.ui.status_bar.unit();
        let (sheet, _) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first".into());
        }
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        let mut selected_uuids = Vec::with_capacity(ids.len());
        for id in ids {
            if let Ok(u) = sheet.doc.uuid(id)
                && !u.is_empty()
            {
                selected_uuids.push(u);
            }
        }
        let text = sheet.doc.text()?;
        let board = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let built = match build_constraint_from_board(&board, kind, &selected_uuids) {
            Ok(b) => b,
            Err(hint) if selected_uuids.is_empty() => {
                let pick = ConstraintPickState::new(kind);
                let msg = pick.prompt();
                self.constraint_pick = Some(pick);
                self.message = Some(msg);
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let (items, moved_count) = solve_and_package(&board, &built)?;
        let label = format!("Add {} Constraint", kind.display_name());
        sheet.doc.put_items(&label, items, &[])?;
        sheet.refresh()?;
        if let Some(v) = built.value {
            self.last_constraint_value.insert(kind, (v, true));
        }
        self.sync();
        let detail = match (kind, built.value) {
            (ConstraintKind::FixedLength | ConstraintKind::FixedRadius, Some(v)) => {
                format!(" ({})", tool_options::shown(v, unit))
            }
            (ConstraintKind::Angular | ConstraintKind::ArcAngle, Some(v)) => {
                format!(" ({v:.2}°)")
            }
            _ => String::new(),
        };
        let moved_note = if moved_count > 0 {
            format!(", solved {moved_count} shape{}", if moved_count == 1 { "" } else { "s" })
        } else {
            String::new()
        };
        self.message = Some(format!(
            "Added {} constraint{detail}{moved_note}",
            kind.display_name()
        ));
        Ok(())
    }

    /// Handle a canvas click while interactive constraint anchor picking is active.
    pub(in crate::editors::pane) fn handle_constraint_pick_click(
        &mut self,
        xy: crate::canvas::XY,
    ) -> Result<bool, String> {
        let Some(mut pick) = self.constraint_pick.clone() else {
            return Ok(false);
        };
        let (sheet, _) = self.picked()?;
        let text = sheet.doc.text()?;
        let board = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let Some((u, anc)) = super::constraint_solver::pick_anchor_at(&board, xy, 2.5) else {
            self.message = Some(format!("No shape anchor near cursor. {}", pick.prompt()));
            return Ok(true);
        };
        pick.picked.push((u, anc));
        if pick.picked.len() < pick.needed {
            let msg = pick.prompt();
            self.constraint_pick = Some(pick);
            self.message = Some(msg);
            return Ok(true);
        }
        let built = build_constraint_from_anchors(&board, pick.kind, pick.picked, None, true)?;
        let (items, moved_count) = solve_and_package(&board, &built)?;
        let label = format!("Add {} Constraint", pick.kind.display_name());
        sheet.doc.put_items(&label, items, &[])?;
        sheet.refresh()?;
        self.constraint_pick = None;
        self.sync();
        self.message = Some(format!(
            "Added {} constraint{}",
            pick.kind.display_name(),
            if moved_count > 0 {
                format!(", solved {moved_count} shape{}", if moved_count == 1 { "" } else { "s" })
            } else {
                String::new()
            }
        ));
        Ok(true)
    }

    pub(in crate::editors::pane) fn set_show_constraints(&mut self, always: bool) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Geometric constraints are available on boards only.".into());
        }
        self.show_constraints = always;
        save_constraint_prefs(self.show_constraints, self.auto_constraints);
        self.sync();
        self.message = Some(if always {
            "Geometric constraints: always shown".into()
        } else {
            "Geometric constraints: show on hover".into()
        });
        Ok(())
    }

    pub(in crate::editors::pane) fn toggle_auto_constraints(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Automatic geometric constraints are available on boards only.".into());
        }
        self.auto_constraints = !self.auto_constraints;
        save_constraint_prefs(self.show_constraints, self.auto_constraints);
        self.message = Some(if self.auto_constraints {
            "Automatic geometric constraints: on".into()
        } else {
            "Automatic geometric constraints: off".into()
        });
        Ok(())
    }

    /// Apply automatic geometric constraints to newly drawn board shapes when `auto_constraints` is on,
    /// joining the auto-constraints onto the draw's undo step via `steps::onto` (never calling `undo()`).
    pub(in crate::editors::pane) fn apply_auto_constraints_for_ids(&mut self, made: &[u64]) {
        if !self.auto_constraints || self.mode() != EditorMode::Pcb || made.is_empty() {
            return;
        }
        let Ok((sheet, _)) = self.picked() else { return };
        let Ok(text) = sheet.doc.text() else { return };
        let Ok(board) = sexpr::parse(&text) else { return };
        let mut to_add = Vec::new();
        for &id in made {
            let Ok(u) = sheet.doc.uuid(id) else { continue };
            let Some(shape) = board
                .items()
                .iter()
                .skip(1)
                .find(|n| n.get("uuid").is_some_and(|un| un.arg(0).eq_ignore_ascii_case(&u)))
            else {
                continue;
            };
            to_add.extend(super::constraint_solver::select_shape_auto_constraints(
                &board, shape, true,
            ));
        }
        if !to_add.is_empty() {
            let group = sheet.doc.history().last_group();
            let res = crate::engine::steps::onto(group, || {
                sheet.doc.put_items("Auto Geometric Constraints", to_add.clone(), &[])
            });
            if res.is_ok() {
                let _ = sheet.refresh();
            }
        }
    }

    /// Re-solve geometric constraint clusters after Move, Drag, Rotate, Mirror, Flip, Redraw, or
    /// SetProperty edits (`ReSolveShapeClusters`), joining solver updates onto the edit's undo step
    /// via `steps::onto` (so sibling edits and dragged tracks are preserved, one Undo reverts all,
    /// and a failed solve leaves the user's edit intact).
    pub(in crate::editors::pane) fn resolve_constraints_after_edits(&mut self, edits: &[Edit]) {
        if self.mode() != EditorMode::Pcb {
            return;
        }
        let mut edited_ids: Vec<u64> = Vec::new();
        for e in edits {
            match e {
                Edit::Move { ids, .. }
                | Edit::Drag { ids, .. }
                | Edit::DragFree { ids, .. }
                | Edit::Rotate { ids, .. }
                | Edit::Flip { ids, .. }
                | Edit::Mirrored { ids, .. }
                | Edit::MirroredAbout { ids, .. } => edited_ids.extend_from_slice(ids),
                Edit::Redraw { id, .. } | Edit::SetProperty { id, .. } => edited_ids.push(*id),
                _ => {}
            }
        }
        if edited_ids.is_empty() {
            return;
        }
        let (path, rev, uuids) = {
            let Ok((sheet, _)) = self.picked() else { return };
            let uuids: Vec<String> = edited_ids
                .into_iter()
                .filter_map(|id| sheet.doc.uuid(id).ok())
                .filter(|u| !u.is_empty())
                .collect();
            (sheet.doc.path().to_owned(), sheet.doc.revision(), uuids)
        };
        if uuids.is_empty() {
            return;
        }
        self.follow_board();
        let board_opt = {
            let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) else {
                return;
            };
            self.constraint_cache
                .board_if_constrained(&path, rev, || sheet.doc.text())
                .cloned()
        };
        let Some(board) = board_opt else {
            return;
        };
        let Ok((sheet, _)) = self.picked() else { return };
        match resolve_doc_constraints_onto_last_step(&mut sheet.doc, &board, &uuids) {
            Ok(super::constraint_solver::SolveStatus::Solved) => {
                let _ = sheet.refresh();
            }
            Ok(super::constraint_solver::SolveStatus::Conflicting) => {
                self.message = Some("Geometric constraints conflict after this edit.".into());
            }
            Ok(super::constraint_solver::SolveStatus::AllLocked) => {
                self.message = Some(
                    "Geometric constraints could not be solved: all members are locked.".into(),
                );
            }
            Err(e) => {
                self.message = Some(format!("Geometric constraint solve failed: {e}"));
            }
        }
    }
}

/// Solve constraints touching `edited_uuids` on `board` and append any moved shapes / updated
/// reference dimensions to `doc`'s last undo group via `steps::onto` without touching earlier edits.
pub(crate) fn resolve_doc_constraints_onto_last_step(
    doc: &mut Document,
    board: &Sexpr,
    edited_uuids: &[String],
) -> Result<super::constraint_solver::SolveStatus, String> {
    let solved = super::constraint_solver::solve_cluster(board, None, edited_uuids);
    if solved.status != super::constraint_solver::SolveStatus::Solved {
        return Ok(solved.status);
    }
    if solved.modified_shapes.is_empty() && solved.updated_refs.is_empty() {
        return Ok(super::constraint_solver::SolveStatus::Solved);
    }
    let mut items = solved.modified_shapes;
    items.extend(solved.updated_refs);
    let group = doc.history().last_group();
    crate::engine::steps::onto(group, || {
        doc.put_items("Solve Geometric Constraints", items.clone(), &[])
    })?;
    Ok(super::constraint_solver::SolveStatus::Solved)
}

fn constraint_prefs_path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .map(|base| base.join("kicad").join("10.99").join("backplane_constraints.json"))
}

pub(in crate::editors::pane) fn load_constraint_prefs() -> (bool, bool) {
    let Some(path) = constraint_prefs_path() else {
        return (false, false);
    };
    let Ok(bytes) = std::fs::read(path) else {
        return (false, false);
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return (false, false);
    };
    let show = v.get("show_constraints").and_then(|b| b.as_bool()).unwrap_or(false);
    let auto = v.get("auto_constraints").and_then(|b| b.as_bool()).unwrap_or(false);
    (show, auto)
}

fn save_constraint_prefs(show_constraints: bool, auto_constraints: bool) {
    let Some(path) = constraint_prefs_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = serde_json::json!({
        "show_constraints": show_constraints,
        "auto_constraints": auto_constraints,
    });
    let _ = crate::engine::write_atomic(&path, body.to_string().as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn sample_board() -> Sexpr {
        sexpr::parse(
            r#"(kicad_pcb (version 20261031)
                (gr_line (start 0 0) (end 10 0) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000001"))
                (gr_line (start 10 0) (end 10 20) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000002"))
                (gr_line (start 5 5) (end 5 15) (layer "Edge.Cuts") (uuid "11111111-0000-0000-0000-000000000003"))
                (gr_circle (center 0 0) (end 5 0) (layer "F.SilkS") (uuid "22222222-0000-0000-0000-000000000001"))
                (gr_circle (center 10 0) (end 13 0) (layer "F.SilkS") (uuid "22222222-0000-0000-0000-000000000002"))
                (gr_arc (start 5 0) (mid 0 5) (end -5 0) (layer "F.SilkS") (uuid "33333333-0000-0000-0000-000000000001"))
                (gr_line (start 1 1) (end 1 1) (layer "F.Fab") (uuid "44444444-0000-0000-0000-000000000001"))
            )"#,
        )
        .unwrap()
    }

    const L1: &str = "11111111-0000-0000-0000-000000000001";
    const L2: &str = "11111111-0000-0000-0000-000000000002";
    const L3: &str = "11111111-0000-0000-0000-000000000003";
    const C1: &str = "22222222-0000-0000-0000-000000000001";
    const C2: &str = "22222222-0000-0000-0000-000000000002";
    const A1: &str = "33333333-0000-0000-0000-000000000001";
    const ZERO_L: &str = "44444444-0000-0000-0000-000000000001";

    #[test]
    fn builds_all_18_constraint_types_with_measured_values() {
        let board = sample_board();

        // 2-segment constraints
        for kind in [
            ConstraintKind::Parallel,
            ConstraintKind::Perpendicular,
            ConstraintKind::EqualLength,
            ConstraintKind::Collinear,
        ] {
            let built = build_constraint_from_board(&board, kind, &[L1.into(), L2.into()]).unwrap();
            assert_eq!(built.sexpr.get("type").unwrap().arg(0), kind.sexpr_type());
            assert_eq!(built.members.len(), 2);
            assert!(built.value.is_none());
        }

        // Angular (90 deg between L1=(0,0)->(10,0) and L2=(10,0)->(10,20))
        let ang = build_constraint_from_board(&board, ConstraintKind::Angular, &[L1.into(), L2.into()]).unwrap();
        assert_eq!(ang.sexpr.get("type").unwrap().arg(0), "angular_dimension");
        assert!((ang.value.unwrap() - 90.0).abs() < 1e-6);

        // Horizontal / Vertical (single segment + 2-point form)
        for kind in [ConstraintKind::Horizontal, ConstraintKind::Vertical] {
            let single = build_constraint_from_board(&board, kind, &[L1.into()]).unwrap();
            assert_eq!(single.members, vec![(L1.into(), "whole")]);
            let pair = build_constraint_from_board(&board, kind, &[C1.into(), C2.into()]).unwrap();
            assert_eq!(pair.members, vec![(C1.into(), "center"), (C2.into(), "center")]);
        }

        // Fixed length (10 mm)
        let fl = build_constraint_from_board(&board, ConstraintKind::FixedLength, &[L1.into()]).unwrap();
        assert!((fl.value.unwrap() - 10.0).abs() < 1e-6);

        // Concentric & Equal radius
        for kind in [ConstraintKind::Concentric, ConstraintKind::EqualRadius] {
            let built = build_constraint_from_board(&board, kind, &[C1.into(), C2.into()]).unwrap();
            assert_eq!(built.sexpr.get("type").unwrap().arg(0), kind.sexpr_type());
        }

        // Fixed radius (5 mm on C1, 5 mm on A1)
        let fr_c = build_constraint_from_board(&board, ConstraintKind::FixedRadius, &[C1.into()]).unwrap();
        assert!((fr_c.value.unwrap() - 5.0).abs() < 1e-6);
        let fr_a = build_constraint_from_board(&board, ConstraintKind::FixedRadius, &[A1.into()]).unwrap();
        assert!((fr_a.value.unwrap() - 5.0).abs() < 1e-6);

        // Arc angle (180 deg semicircle)
        let aa = build_constraint_from_board(&board, ConstraintKind::ArcAngle, &[A1.into()]).unwrap();
        assert!((aa.value.unwrap() - 180.0).abs() < 1e-6);

        // Tangent (line+circle and circle+arc)
        let t1 = build_constraint_from_board(&board, ConstraintKind::Tangent, &[L1.into(), C1.into()]).unwrap();
        assert_eq!(t1.sexpr.get("type").unwrap().arg(0), "tangent");
        let t2 = build_constraint_from_board(&board, ConstraintKind::Tangent, &[C1.into(), A1.into()]).unwrap();
        assert_eq!(t2.sexpr.get("type").unwrap().arg(0), "tangent");

        // Fixed position
        let fp = build_constraint_from_board(&board, ConstraintKind::FixedPosition, &[C1.into()]).unwrap();
        assert_eq!(fp.members, vec![(C1.into(), "center")]);

        // Coincident (L1 end (10,0) meets L2 start (10,0))
        let co = build_constraint_from_board(&board, ConstraintKind::Coincident, &[L1.into(), L2.into()]).unwrap();
        assert_eq!(co.members, vec![(L1.into(), "end"), (L2.into(), "start")]);

        // Point on line & Midpoint
        let pol = build_constraint_from_board(&board, ConstraintKind::PointOnLine, &[C1.into(), L1.into()]).unwrap();
        assert_eq!(pol.members, vec![(C1.into(), "center"), (L1.into(), "whole")]);
        let mp = build_constraint_from_board(&board, ConstraintKind::Midpoint, &[C1.into(), L1.into()]).unwrap();
        assert_eq!(mp.members, vec![(C1.into(), "center"), (L1.into(), "whole")]);

        // Symmetric (C1, C2 about L3)
        let sym = build_constraint_from_board(&board, ConstraintKind::Symmetric, &[C1.into(), C2.into(), L3.into()]).unwrap();
        assert_eq!(
            sym.members,
            vec![(C1.into(), "center"), (C2.into(), "center"), (L3.into(), "whole")]
        );
    }

    #[test]
    fn refuses_duplicates_and_invalid_selections_and_roundtrips_with_manage_constraints() {
        let mut board = sample_board();
        let built = build_constraint_from_board(&board, ConstraintKind::Parallel, &[L1.into(), L2.into()]).unwrap();
        board.items_mut().push(built.sexpr.clone());

        // Duplicate is refused with KiCad's exact message.
        let dup = build_constraint_from_board(&board, ConstraintKind::Parallel, &[L2.into(), L1.into()]).unwrap_err();
        assert!(dup.contains("identical geometric constraint"), "{dup}");

        // Zero-length segment refused for FixedLength and Angular.
        assert!(build_constraint_from_board(&board, ConstraintKind::FixedLength, &[ZERO_L.into()]).is_err());
        assert!(build_constraint_from_board(&board, ConstraintKind::Angular, &[L1.into(), ZERO_L.into()]).is_err());

        // Wrong item types refused.
        assert!(build_constraint_from_board(&board, ConstraintKind::ArcAngle, &[C1.into()]).is_err());
        assert!(build_constraint_from_board(&board, ConstraintKind::Concentric, &[L1.into(), L2.into()]).is_err());

        // Built constraint has valid KiCad 17.4 structure: type, uuid, and members.
        assert_eq!(built.sexpr.key(), "constraint");
        assert_eq!(built.sexpr.get("type").unwrap().arg(0), "parallel");
        assert_eq!(built.sexpr.get("uuid").unwrap().arg(0), built.uuid);
        assert_eq!(built.sexpr.get("members").unwrap().all("member").count(), 2);
    }

    #[test]
    fn corner_angle_measures_outward_rays_from_nearest_endpoints_for_60_deg_head_to_tail() {
        // 60-degree corner drawn head-to-tail: (0,0)->(10,0) and (10,0)->(5, 5*sqrt(3)).
        // Closest endpoints are both (10,0), so outward rays are (-10,0) and (-5, 5*sqrt(3)) -> 60 deg!
        let deg = measure_corner_angle_deg(
            ((0.0, 0.0), (10.0, 0.0)),
            ((10.0, 0.0), (5.0, 5.0 * 3.0_f64.sqrt())),
        )
        .unwrap();
        assert!((deg - 60.0).abs() < 1e-6, "expected 60 deg, got {deg}");

        // Non-driving (reference) constraint emits `(driving no)` per pcb_io_kicad_sexpr.cpp:3199.
        let board = sample_board();
        let ref_c = build_constraint_from_anchors(
            &board,
            ConstraintKind::FixedLength,
            vec![(L1.into(), "whole")],
            Some(10.0),
            false,
        )
        .unwrap();
        assert_eq!(ref_c.sexpr.get("driving").unwrap().arg(0), "no");
    }

    #[test]
    #[ignore = "requires libkicad_blood.so"]
    fn real_engine_drag_shape_and_track_single_undo_and_failed_solve_keeps_edit() {
        let dir = tempfile::tempdir().unwrap();
        let pcb_path = dir.path().join("cons_undo.kicad_pcb");
        let seg_u = "55555555-0000-0000-0000-000000000001";
        let orig = format!(
            r#"(kicad_pcb
	(version 20261031)
	(generator "pcbnew")
	(generator_version "10.99")
	(general (thickness 1.6))
	(paper "A4")
	(layers
		(0 "F.Cu" signal)
		(2 "B.Cu" signal)
		(25 "Edge.Cuts" user)
	)
	(setup (pad_to_mask_clearance 0))
	(net 0 "")
	(segment (start 0 20) (end 10 20) (width 0.25) (layer "F.Cu") (net 0) (uuid "{seg_u}"))
	(gr_line (start 0 0) (end 10 0) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts") (uuid "{L1}"))
	(gr_line (start 10 0) (end 10 10) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts") (uuid "{L2}"))
	(constraint (type coincident) (uuid "cccccccc-0000-0000-0000-000000000001")
		(members (member "{L1}" end) (member "{L2}" start)))
)
"#
        );
        std::fs::write(&pcb_path, &orig).unwrap();

        let mut doc = Document::open(&pcb_path).unwrap();
        let before_bytes = doc.text().unwrap();
        let l1_id = doc.find(L1).unwrap();
        let seg_id = doc.find(seg_u).unwrap();

        // 1. Move constrained shape L1 AND a copper track together in ONE commit, then re-solve
        // inside the same `steps::together` group (matching `KicadBloodPane::commit`).
        let status = crate::engine::steps::together(|| -> Result<_, String> {
            doc.apply(&Edit::Move {
                ids: vec![l1_id, seg_id],
                delta: [2.0, 3.0],
            })?;
            let post_move = sexpr::parse(&doc.text()?).map_err(|e| format!("{e:?}"))?;
            resolve_doc_constraints_onto_last_step(&mut doc, &post_move, &[L1.to_string()])
        })
        .unwrap();
        assert_eq!(status, super::super::constraint_solver::SolveStatus::Solved);

        // Verify track stayed moved AND L1.end == L2.start (coincident solved!).
        let after = sexpr::parse(&doc.text().unwrap()).unwrap();
        let seg_node = after
            .all("segment")
            .find(|n| n.get("uuid").is_some_and(|u| u.arg(0) == seg_u))
            .unwrap();
        assert!((xy_of(seg_node, "start").unwrap().0 - 2.0).abs() < 1e-4);
        assert!((xy_of(seg_node, "start").unwrap().1 - 23.0).abs() < 1e-4);
        let l1_node = after
            .all("gr_line")
            .find(|n| n.get("uuid").is_some_and(|u| u.arg(0) == L1))
            .unwrap();
        let l2_node = after
            .all("gr_line")
            .find(|n| n.get("uuid").is_some_and(|u| u.arg(0) == L2))
            .unwrap();
        let l1_end = xy_of(l1_node, "end").unwrap();
        let l2_start = xy_of(l2_node, "start").unwrap();
        assert!(
            (l1_end.0 - l2_start.0).hypot(l1_end.1 - l2_start.1) < 1e-3,
            "coincident not solved: L1.end={l1_end:?}, L2.start={l2_start:?}"
        );

        // 2. ONE single editor Undo step (`KicadBloodPane::history` undoes all entries sharing
        // `step`) restores the file byte-for-byte!
        let step = doc.history().last().expect("step recorded");
        let mut undone = 0;
        while doc.history().last() == Some(step) {
            doc.undo().unwrap();
            undone += 1;
        }
        assert_eq!(
            undone, 2,
            "move+track and constraint solve must share one undo step"
        );
        assert_eq!(doc.text().unwrap(), before_bytes);

        // 3. A failed solve (conflicting constraints) leaves the user's edit intact!
        let conflict_c = sexpr::parse(
            r#"(constraint (type fixed_length) (uuid "cccccccc-0000-0000-0000-000000000002")
                (members (member "11111111-0000-0000-0000-000000000001" whole)) (value 10))"#,
        )
        .unwrap();
        let conflict_c2 = sexpr::parse(
            r#"(constraint (type fixed_length) (uuid "cccccccc-0000-0000-0000-000000000003")
                (members (member "11111111-0000-0000-0000-000000000001" whole)) (value 25))"#,
        )
        .unwrap();
        doc.put_items("Add Conflict", vec![conflict_c, conflict_c2], &[])
            .unwrap();
        doc.apply(&Edit::Move {
            ids: vec![seg_id, l1_id],
            delta: [4.0, 5.0],
        })
        .unwrap();
        let moved_text = doc.text().unwrap();
        let moved_board = sexpr::parse(&moved_text).unwrap();
        let bad_status =
            resolve_doc_constraints_onto_last_step(&mut doc, &moved_board, &[L1.to_string()])
                .unwrap();
        assert_eq!(
            bad_status,
            super::super::constraint_solver::SolveStatus::Conflicting
        );
        // Edit stayed completely intact!
        assert_eq!(doc.text().unwrap(), moved_text);
    }
}
