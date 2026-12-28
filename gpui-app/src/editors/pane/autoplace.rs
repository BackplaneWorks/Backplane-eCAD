//! KiCad's PCB Autoplacer (`pcbnew.Autoplacer.autoplaceOffboard`,
//! `pcbnew.Autoplacer.autoplaceSelected`, `pcbnew/autorouter/autoplace_tool.cpp:58-144`,
//! `pcbnew/autorouter/ar_autoplacer.cpp`).
use super::export_cmp::normalize_kiid;
use super::KicadBloodPane;
use crate::editors::sexpr::{self, Sexpr, num};
use crate::ui::EditorMode;
use std::collections::{BTreeMap, BTreeSet};

const CLEARANCE_MM: f64 = 0.25;
const MIN_HALF_EXTENT_MM: f64 = 0.5;
const CHAIN_TOL_MM: f64 = 1e-2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::editors::pane) enum AutoplaceMode {
    Offboard,
    Selected(BTreeSet<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PlacementMove {
    pub uuid: String,
    pub reference: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug)]
pub(super) struct AutoplacePlan {
    pub moves: Vec<PlacementMove>,
    pub skipped_no_fit: usize,
    pub total_targets: usize,
}

#[derive(Clone, Copy, Debug)]
struct BBox {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl BBox {
    fn new_empty() -> Self {
        Self {
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    fn include(&mut self, x: f64, y: f64) {
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
    }

    fn valid(&self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
            && self.max_x > self.min_x
            && self.max_y > self.min_y
    }

    fn width(&self) -> f64 {
        (self.max_x - self.min_x).max(0.0)
    }

    fn height(&self) -> f64 {
        (self.max_y - self.min_y).max(0.0)
    }

    fn area(&self) -> f64 {
        self.width() * self.height()
    }

    fn overlaps(&self, other: &BBox, margin: f64) -> bool {
        self.min_x - margin < other.max_x
            && self.max_x + margin > other.min_x
            && self.min_y - margin < other.max_y
            && self.max_y + margin > other.min_y
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sides {
    front: bool,
    back: bool,
}

impl Sides {
    fn shares(self, other: Self) -> bool {
        (self.front && other.front) || (self.back && other.back)
    }
}

#[derive(Clone, Debug)]
struct FpInfo {
    uuid: String,
    reference: String,
    x: f64,
    y: f64,
    locked: bool,
    sides: Sides,
    /// Relative axis-aligned bounding box around `(x, y)` in board coordinates.
    rel_box: BBox,
    /// Connected pads: `(net_name, rel_dx, rel_dy)` in board coordinates.
    pads: Vec<(String, f64, f64)>,
}

impl FpInfo {
    fn world_box_at(&self, cx: f64, cy: f64) -> BBox {
        BBox {
            min_x: cx + self.rel_box.min_x,
            min_y: cy + self.rel_box.min_y,
            max_x: cx + self.rel_box.max_x,
            max_y: cy + self.rel_box.max_y,
        }
    }
}

fn is_edge_cuts(node: &Sexpr) -> bool {
    node.get("layer")
        .is_some_and(|l| l.arg(0) == "Edge.Cuts")
}

fn discretize_arc(start: [f64; 2], mid: [f64; 2], end: [f64; 2], steps: usize) -> Vec<[f64; 2]> {
    let ax = start[0];
    let ay = start[1];
    let bx = mid[0];
    let by = mid[1];
    let cx = end[0];
    let cy = end[1];
    let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() < 1e-9 {
        return vec![start, mid, end];
    }
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    let r = (ax - ux).hypot(ay - uy);
    let a_start = (ay - uy).atan2(ax - ux);
    let a_mid = (by - uy).atan2(bx - ux);
    let a_end = (cy - uy).atan2(cx - ux);
    let norm = |a: f64| a.rem_euclid(std::f64::consts::TAU);
    let d_mid = norm(a_mid - a_start);
    let d_end = norm(a_end - a_start);
    let sweep = if d_mid < d_end {
        d_end
    } else {
        d_end - std::f64::consts::TAU
    };
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let ang = a_start + sweep * t;
        pts.push([ux + r * ang.cos(), uy + r * ang.sin()]);
    }
    pts
}

fn pts_close(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) <= CHAIN_TOL_MM
}

/// Extract closed `Edge.Cuts` polygons from a board S-expression.
pub(super) fn extract_edge_cuts_polygons(board: &Sexpr) -> Vec<Vec<[f64; 2]>> {
    let mut polys: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut open_chains: Vec<Vec<[f64; 2]>> = Vec::new();

    for node in board.items().iter().skip(1) {
        if !is_edge_cuts(node) {
            continue;
        }
        match node.key() {
            "gr_rect" => {
                if let (Some(s), Some(e)) = (node.get("start"), node.get("end"))
                    && let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                        (s.num(0), s.num(1), e.num(0), e.num(1))
                {
                    polys.push(vec![[x1, y1], [x2, y1], [x2, y2], [x1, y2]]);
                }
            }
            "gr_circle" => {
                if let (Some(c), Some(e)) = (node.get("center"), node.get("end"))
                    && let (Some(cx), Some(cy), Some(ex), Some(ey)) =
                        (c.num(0), c.num(1), e.num(0), e.num(1))
                {
                    let r = (ex - cx).hypot(ey - cy);
                    if r > 0.0 {
                        let steps = 32;
                        let mut ring = Vec::with_capacity(steps);
                        for i in 0..steps {
                            let ang = std::f64::consts::TAU * (i as f64) / (steps as f64);
                            ring.push([cx + r * ang.cos(), cy + r * ang.sin()]);
                        }
                        polys.push(ring);
                    }
                }
            }
            "gr_poly" => {
                if let Some(pts_node) = node.get("pts") {
                    let ring: Vec<[f64; 2]> = pts_node
                        .all("xy")
                        .filter_map(|xy| Some([xy.num(0)?, xy.num(1)?]))
                        .collect();
                    if ring.len() >= 3 {
                        polys.push(ring);
                    }
                }
            }
            "gr_line" => {
                if let (Some(s), Some(e)) = (node.get("start"), node.get("end"))
                    && let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                        (s.num(0), s.num(1), e.num(0), e.num(1))
                    && !pts_close([x1, y1], [x2, y2])
                {
                    open_chains.push(vec![[x1, y1], [x2, y2]]);
                }
            }
            "gr_arc" => {
                if let (Some(s), Some(m), Some(e)) =
                    (node.get("start"), node.get("mid"), node.get("end"))
                    && let (Some(x1), Some(y1), Some(xm), Some(ym), Some(x2), Some(y2)) =
                        (s.num(0), s.num(1), m.num(0), m.num(1), e.num(0), e.num(1))
                {
                    let pts = discretize_arc([x1, y1], [xm, ym], [x2, y2], 16);
                    if pts.len() >= 2 {
                        open_chains.push(pts);
                    }
                }
            }
            _ => {}
        }
    }

    // Stitch open line/arc chains into closed polygons.
    let mut used = vec![false; open_chains.len()];
    for i in 0..open_chains.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let mut chain = open_chains[i].clone();
        loop {
            if chain.len() >= 3 && pts_close(*chain.first().unwrap(), *chain.last().unwrap()) {
                chain.pop();
                if chain.len() >= 3 {
                    polys.push(chain);
                }
                break;
            }
            let tail = *chain.last().unwrap();
            let mut extended = false;
            for j in 0..open_chains.len() {
                if used[j] {
                    continue;
                }
                let seg = &open_chains[j];
                if pts_close(tail, *seg.first().unwrap()) {
                    used[j] = true;
                    chain.extend_from_slice(&seg[1..]);
                    extended = true;
                    break;
                } else if pts_close(tail, *seg.last().unwrap()) {
                    used[j] = true;
                    for pt in seg[..seg.len() - 1].iter().rev() {
                        chain.push(*pt);
                    }
                    extended = true;
                    break;
                }
            }
            if !extended {
                break;
            }
        }
    }

    polys
}

fn point_in_ring(pt: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (ring[i][0], ring[i][1]);
        let (xj, yj) = (ring[j][0], ring[j][1]);
        let intersect = ((yi > pt[1]) != (yj > pt[1]))
            && (pt[0] < (xj - xi) * (pt[1] - yi) / (yj - yi) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Even-odd point-in-board check across all `Edge.Cuts` polygons (naturally excludes cutouts).
pub(super) fn point_in_board(pt: [f64; 2], polys: &[Vec<[f64; 2]>]) -> bool {
    let mut inside = false;
    for ring in polys {
        if point_in_ring(pt, ring) {
            inside = !inside;
        }
    }
    inside
}

/// Exact rectangle-vs-polygon containment check: `rect` lies completely inside the `Edge.Cuts`
/// board region (excluding cutouts and concave notches) iff:
/// 1. Center and all 4 corners lie inside the board (even-odd rule),
/// 2. No vertex of any `Edge.Cuts` polygon lies inside `rect` (catches enclosed cutouts), and
/// 3. No `Edge.Cuts` edge crosses any of the 4 edges of `rect`.
fn segments_properly_or_touch_intersect(a1: [f64; 2], a2: [f64; 2], b1: [f64; 2], b2: [f64; 2]) -> bool {
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let on_seg = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
        q[0] >= p[0].min(r[0]) - 1e-9
            && q[0] <= p[0].max(r[0]) + 1e-9
            && q[1] >= p[1].min(r[1]) - 1e-9
            && q[1] <= p[1].max(r[1]) + 1e-9
    };
    let o1 = orient(a1, a2, b1);
    let o2 = orient(a1, a2, b2);
    let o3 = orient(b1, b2, a1);
    let o4 = orient(b1, b2, a2);
    if (o1 > 1e-9 && o2 < -1e-9 || o1 < -1e-9 && o2 > 1e-9)
        && (o3 > 1e-9 && o4 < -1e-9 || o3 < -1e-9 && o4 > 1e-9)
    {
        return true;
    }
    if o1.abs() <= 1e-9 && on_seg(a1, b1, a2) {
        return true;
    }
    if o2.abs() <= 1e-9 && on_seg(a1, b2, a2) {
        return true;
    }
    if o3.abs() <= 1e-9 && on_seg(b1, a1, b2) {
        return true;
    }
    if o4.abs() <= 1e-9 && on_seg(b1, a2, b2) {
        return true;
    }
    false
}

fn rect_inside_board(rect: &BBox, cx: f64, cy: f64, polys: &[Vec<[f64; 2]>]) -> bool {
    let c0 = [rect.min_x, rect.min_y];
    let c1 = [rect.max_x, rect.min_y];
    let c2 = [rect.max_x, rect.max_y];
    let c3 = [rect.min_x, rect.max_y];
    if !(point_in_board([cx, cy], polys)
        && point_in_board(c0, polys)
        && point_in_board(c1, polys)
        && point_in_board(c2, polys)
        && point_in_board(c3, polys))
    {
        return false;
    }
    let rect_edges = [(c0, c1), (c1, c2), (c2, c3), (c3, c0)];
    for ring in polys {
        let n = ring.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let p = ring[i];
            let q = ring[(i + 1) % n];
            // Any polygon vertex inside the rectangle means a hole or concave corner intrudes.
            if p[0] >= rect.min_x - 1e-9
                && p[0] <= rect.max_x + 1e-9
                && p[1] >= rect.min_y - 1e-9
                && p[1] <= rect.max_y + 1e-9
            {
                return false;
            }
            for &(r0, r1) in &rect_edges {
                if segments_properly_or_touch_intersect(p, q, r0, r1) {
                    return false;
                }
            }
        }
    }
    true
}

fn footprint_pose(fp: &Sexpr) -> (f64, f64, f64) {
    if let Some(tr) = fp.get("transform") {
        let (x, y) = tr
            .get("translate")
            .map(|t| (t.num(0).unwrap_or(0.0), t.num(1).unwrap_or(0.0)))
            .unwrap_or((0.0, 0.0));
        let rot = tr.get("rotate").and_then(|r| r.num(0)).unwrap_or(0.0);
        return (x, y, rot);
    }
    fp.get("at")
        .map(|a| {
            (
                a.num(0).unwrap_or(0.0),
                a.num(1).unwrap_or(0.0),
                a.num(2).unwrap_or(0.0),
            )
        })
        .unwrap_or((0.0, 0.0, 0.0))
}

fn footprint_locked(fp: &Sexpr) -> bool {
    fp.items().iter().skip(1).any(|item| match item {
        Sexpr::Atom(a) => a == "locked",
        Sexpr::List(_) if item.key() == "locked" => item.arg(0) != "no",
        _ => false,
    })
}

fn footprint_reference(fp: &Sexpr) -> String {
    for prop in fp.all("property") {
        if prop.arg(0) == "Reference" {
            return prop.arg(1);
        }
    }
    for t in fp.all("fp_text") {
        if t.arg(0) == "reference" {
            return t.arg(1);
        }
    }
    String::new()
}

fn pad_net_name(pad: &Sexpr) -> Option<String> {
    let net = pad.get("net")?;
    // Legacy: `(net 1 "VCC")`; v10: `(net "VCC")`.
    let name = if net.items().len() >= 3 {
        net.arg(1)
    } else if matches!(net.items().get(1), Some(Sexpr::Atom(raw)) if raw.starts_with('"')) {
        net.arg(0)
    } else {
        return None;
    };
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// Rotate a footprint-local point `(lx, ly)` by KiCad's footprint rotation `rot_deg` into board
/// offsets `(dx, dy)` (Y-down board coordinates, CCW positive angle).
fn rotate_local(lx: f64, ly: f64, rot_deg: f64) -> (f64, f64) {
    let rad = -rot_deg.to_radians();
    let (s, c) = rad.sin_cos();
    (lx * c - ly * s, lx * s + ly * c)
}

fn extract_footprints(board: &Sexpr) -> Vec<FpInfo> {
    let mut out = Vec::new();
    for fp in board
        .items()
        .iter()
        .skip(1)
        .filter(|n| matches!(n.key(), "footprint" | "module"))
    {
        let Some(uuid_raw) = fp
            .get("uuid")
            .or_else(|| fp.get("tstamp"))
            .map(|u| u.arg(0))
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let uuid = normalize_kiid(&uuid_raw);
        let reference = footprint_reference(fp);
        let (x, y, rot) = footprint_pose(fp);
        let back_layer = fp
            .get("layer")
            .is_some_and(|l| l.arg(0) == "B.Cu");
        let mut sides = Sides {
            front: !back_layer,
            back: back_layer,
        };
        let locked = footprint_locked(fp);

        let mut crtyd_box = BBox::new_empty();
        let mut fallback_box = BBox::new_empty();
        let mut pads = Vec::new();

        for child in fp.items().iter().skip(1) {
            match child.key() {
                "pad" => {
                    let pad_kind = child.arg(1);
                    if pad_kind == "thru_hole" || pad_kind == "np_thru_hole" {
                        sides.front = true;
                        sides.back = true;
                    }
                    let (px, py, pad_rot) = child
                        .get("at")
                        .map(|a| {
                            (
                                a.num(0).unwrap_or(0.0),
                                a.num(1).unwrap_or(0.0),
                                a.num(2).unwrap_or(0.0),
                            )
                        })
                        .unwrap_or((0.0, 0.0, 0.0));
                    let (sx, sy) = child
                        .get("size")
                        .map(|s| (s.num(0).unwrap_or(0.5) * 0.5, s.num(1).unwrap_or(0.5) * 0.5))
                        .unwrap_or((0.25, 0.25));
                    // Local pad corners rotated by (pad_rot - rot) around (px, py), then into board space.
                    let local_ang = pad_rot - rot;
                    for &(cx, cy) in &[(-sx, -sy), (sx, -sy), (sx, sy), (-sx, sy)] {
                        let (rx, ry) = rotate_local(cx, cy, local_ang);
                        let (bx, by) = rotate_local(px + rx, py + ry, rot);
                        fallback_box.include(bx, by);
                    }
                    if let Some(net) = pad_net_name(child) {
                        let (bx, by) = rotate_local(px, py, rot);
                        pads.push((net, bx, by));
                    }
                }
                "fp_line" | "fp_rect" => {
                    let is_crtyd = child
                        .get("layer")
                        .is_some_and(|l| matches!(l.arg(0).as_str(), "F.CrtYd" | "B.CrtYd"));
                    let target = if is_crtyd { &mut crtyd_box } else { &mut fallback_box };
                    if let (Some(s), Some(e)) = (child.get("start"), child.get("end"))
                        && let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                            (s.num(0), s.num(1), e.num(0), e.num(1))
                    {
                        for &(lx, ly) in &[(x1, y1), (x2, y1), (x2, y2), (x1, y2)] {
                            let (bx, by) = rotate_local(lx, ly, rot);
                            target.include(bx, by);
                        }
                    }
                }
                "fp_circle" => {
                    let is_crtyd = child
                        .get("layer")
                        .is_some_and(|l| matches!(l.arg(0).as_str(), "F.CrtYd" | "B.CrtYd"));
                    let target = if is_crtyd { &mut crtyd_box } else { &mut fallback_box };
                    if let (Some(c), Some(e)) = (child.get("center"), child.get("end"))
                        && let (Some(cx), Some(cy), Some(ex), Some(ey)) =
                            (c.num(0), c.num(1), e.num(0), e.num(1))
                    {
                        let r = (ex - cx).hypot(ey - cy);
                        let (bx, by) = rotate_local(cx, cy, rot);
                        target.include(bx - r, by - r);
                        target.include(bx + r, by + r);
                    }
                }
                "fp_arc" => {
                    let is_crtyd = child
                        .get("layer")
                        .is_some_and(|l| matches!(l.arg(0).as_str(), "F.CrtYd" | "B.CrtYd"));
                    let target = if is_crtyd { &mut crtyd_box } else { &mut fallback_box };
                    if let (Some(s), Some(m), Some(e)) =
                        (child.get("start"), child.get("mid"), child.get("end"))
                        && let (Some(x1), Some(y1), Some(xm), Some(ym), Some(x2), Some(y2)) =
                            (s.num(0), s.num(1), m.num(0), m.num(1), e.num(0), e.num(1))
                    {
                        let (ax, ay) = rotate_local(x1, y1, rot);
                        let (bx, by) = rotate_local(xm, ym, rot);
                        let (cx, cy) = rotate_local(x2, y2, rot);
                        target.include(ax, ay);
                        target.include(bx, by);
                        target.include(cx, cy);
                        let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
                        if d.abs() >= 1e-9 {
                            let a2 = ax * ax + ay * ay;
                            let b2 = bx * bx + by * by;
                            let c2 = cx * cx + cy * cy;
                            let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
                            let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
                            let r = (ax - ux).hypot(ay - uy);
                            let a_start = (ay - uy).atan2(ax - ux);
                            let a_mid = (by - uy).atan2(bx - ux);
                            let a_end = (cy - uy).atan2(cx - ux);
                            let norm = |a: f64| a.rem_euclid(std::f64::consts::TAU);
                            let d_mid = norm(a_mid - a_start);
                            let d_end = norm(a_end - a_start);
                            let ccw = d_mid < d_end;
                            let sweep = if ccw { d_end } else { std::f64::consts::TAU - d_end };
                            for k in 0..4 {
                                let ang = (k as f64) * std::f64::consts::FRAC_PI_2;
                                let delta = if ccw {
                                    norm(ang - a_start)
                                } else {
                                    norm(a_start - ang)
                                };
                                if delta <= sweep + 1e-9 {
                                    target.include(ux + r * ang.cos(), uy + r * ang.sin());
                                }
                            }
                        }
                    }
                }
                "fp_poly" => {
                    let is_crtyd = child
                        .get("layer")
                        .is_some_and(|l| matches!(l.arg(0).as_str(), "F.CrtYd" | "B.CrtYd"));
                    let target = if is_crtyd { &mut crtyd_box } else { &mut fallback_box };
                    if let Some(pts_node) = child.get("pts") {
                        for xy in pts_node.all("xy") {
                            if let (Some(lx), Some(ly)) = (xy.num(0), xy.num(1)) {
                                let (bx, by) = rotate_local(lx, ly, rot);
                                target.include(bx, by);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        let rel_box = if crtyd_box.valid() {
            crtyd_box
        } else if fallback_box.valid() {
            fallback_box
        } else {
            BBox {
                min_x: -MIN_HALF_EXTENT_MM,
                min_y: -MIN_HALF_EXTENT_MM,
                max_x: MIN_HALF_EXTENT_MM,
                max_y: MIN_HALF_EXTENT_MM,
            }
        };

        out.push(FpInfo {
            uuid,
            reference,
            x,
            y,
            locked,
            sides,
            rel_box,
            pads,
        });
    }
    out
}

fn round_um(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Plan autoplacement moves for either offboard or selected footprints.
pub(super) fn plan_autoplace(
    board: &Sexpr,
    mode: &AutoplaceMode,
    runtime_locked: &BTreeSet<String>,
) -> Result<AutoplacePlan, String> {
    let polys = extract_edge_cuts_polygons(board);
    let mut board_box = BBox::new_empty();
    for ring in &polys {
        for &[x, y] in ring {
            board_box.include(x, y);
        }
    }
    if polys.is_empty() || !board_box.valid() {
        return Err("Board edges must be defined on the Edge.Cuts layer.".into());
    }

    let fps = extract_footprints(board);
    let mut target_indices = Vec::new();
    let mut fixed_indices = Vec::new();

    for (idx, fp) in fps.iter().enumerate() {
        let is_locked = fp.locked || runtime_locked.contains(&fp.uuid);
        let is_target = !is_locked
            && match mode {
                AutoplaceMode::Offboard => !point_in_board([fp.x, fp.y], &polys),
                AutoplaceMode::Selected(sel) => sel.contains(&fp.uuid),
            };
        if is_target {
            target_indices.push(idx);
        } else {
            fixed_indices.push(idx);
        }
    }

    let total_targets = target_indices.len();
    if total_targets == 0 {
        return Ok(AutoplacePlan {
            moves: Vec::new(),
            skipped_no_fit: 0,
            total_targets: 0,
        });
    }

    // Place largest footprints first (deterministic tie-break by UUID).
    target_indices.sort_by(|&a, &b| {
        fps[b]
            .rel_box
            .area()
            .total_cmp(&fps[a].rel_box.area())
            .then_with(|| fps[a].uuid.cmp(&fps[b].uuid))
    });

    // Step size defaults to KiCad's 1.0 mm, scaling down for tiny boards and up for huge boards
    // so evaluation stays bounded and responsive.
    let min_dim = board_box.width().min(board_box.height());
    let mut step = 1.0_f64.min((min_dim / 10.0).max(0.25));
    let max_dim = board_box.width().max(board_box.height());
    if max_dim / step > 160.0 {
        step = (max_dim / 160.0).ceil();
    }

    // Re-plan whenever any selected/offboard target cannot fit so skipped targets stay fixed at
    // their original positions and no placed target can land on top of a skipped target.
    let mut permanently_skipped = 0usize;
    loop {
        let mut obstacles: Vec<(BBox, Sides)> = Vec::with_capacity(fps.len());
        let mut net_pads: BTreeMap<String, Vec<[f64; 2]>> = BTreeMap::new();
        for &idx in &fixed_indices {
            let fp = &fps[idx];
            obstacles.push((fp.world_box_at(fp.x, fp.y), fp.sides));
            for (net, dx, dy) in &fp.pads {
                net_pads
                    .entry(net.clone())
                    .or_default()
                    .push([fp.x + dx, fp.y + dy]);
            }
        }

        let mut moves = Vec::new();
        let mut newly_skipped: Vec<usize> = Vec::new();

        for &idx in &target_indices {
            let fp = &fps[idx];
            // Precompute net centroids from already-placed / fixed pads.
            let mut connected_targets: Vec<([f64; 2], f64, f64)> = Vec::new();
            for (net, dx, dy) in &fp.pads {
                if let Some(pts) = net_pads.get(net)
                    && !pts.is_empty()
                {
                    let (mut sx, mut sy) = (0.0, 0.0);
                    for p in pts {
                        sx += p[0];
                        sy += p[1];
                    }
                    let n = pts.len() as f64;
                    connected_targets.push(([sx / n, sy / n], *dx, *dy));
                }
            }

            let start_x = board_box.min_x - fp.rel_box.min_x + CLEARANCE_MM;
            let end_x = board_box.max_x - fp.rel_box.max_x - CLEARANCE_MM;
            let start_y = board_box.min_y - fp.rel_box.min_y + CLEARANCE_MM;
            let end_y = board_box.max_y - fp.rel_box.max_y - CLEARANCE_MM;

            let mut best: Option<(f64, f64, f64)> = None;
            if start_x <= end_x && start_y <= end_y {
                let nx = ((end_x - start_x) / step).floor() as usize + 1;
                let ny = ((end_y - start_y) / step).floor() as usize + 1;
                for iy in 0..ny {
                    let cy = start_y + (iy as f64) * step;
                    if cy > end_y + 1e-6 {
                        break;
                    }
                    for ix in 0..nx {
                        let cx = start_x + (ix as f64) * step;
                        if cx > end_x + 1e-6 {
                            break;
                        }
                        let cand_box = fp.world_box_at(cx, cy);
                        if !rect_inside_board(&cand_box, cx, cy, &polys) {
                            continue;
                        }
                        if obstacles.iter().any(|(ob, osides)| {
                            fp.sides.shares(*osides) && cand_box.overlaps(ob, CLEARANCE_MM)
                        }) {
                            continue;
                        }
                        let mut cost = 0.0;
                        for &([tx, ty], dx, dy) in &connected_targets {
                            cost += (cx + dx - tx).abs() + (cy + dy - ty).abs();
                        }
                        // Deterministic top-left tiebreaker.
                        cost += (cy - board_box.min_y) * 1e-4 + (cx - board_box.min_x) * 1e-7;
                        if best.is_none_or(|(bc, _, _)| cost < bc) {
                            best = Some((cost, cx, cy));
                        }
                    }
                }
            }

            if let Some((_, bx, by)) = best {
                let rx = round_um(bx);
                let ry = round_um(by);
                obstacles.push((fp.world_box_at(rx, ry), fp.sides));
                for (net, dx, dy) in &fp.pads {
                    net_pads
                        .entry(net.clone())
                        .or_default()
                        .push([rx + dx, ry + dy]);
                }
                if (rx - fp.x).abs() > 1e-6 || (ry - fp.y).abs() > 1e-6 {
                    moves.push(PlacementMove {
                        uuid: fp.uuid.clone(),
                        reference: fp.reference.clone(),
                        x: rx,
                        y: ry,
                    });
                }
            } else {
                newly_skipped.push(idx);
            }
        }

        if newly_skipped.is_empty() {
            return Ok(AutoplacePlan {
                moves,
                skipped_no_fit: permanently_skipped,
                total_targets,
            });
        }

        permanently_skipped += newly_skipped.len();
        let skip_set: BTreeSet<usize> = newly_skipped.iter().copied().collect();
        target_indices.retain(|i| !skip_set.contains(i));
        fixed_indices.extend(newly_skipped);
        if target_indices.is_empty() {
            return Ok(AutoplacePlan {
                moves: Vec::new(),
                skipped_no_fit: permanently_skipped,
                total_targets,
            });
        }
    }
}

fn shift_board_points(n: &mut Sexpr, dx: f64, dy: f64) {
    match n.key() {
        "xy" | "at" | "start" | "mid" | "end" | "center" => {
            if let (Some(x), Some(y)) = (n.num(0), n.num(1)) {
                let items = n.items_mut();
                items[1] = num(x + dx);
                items[2] = num(y + dy);
            }
        }
        _ => {
            for c in n.items_mut().iter_mut().skip(1) {
                if !c.items().is_empty() {
                    shift_board_points(c, dx, dy);
                }
            }
        }
    }
}

/// Translate a footprint from its current pose to `(new_x, new_y)`, updating both legacy `(at ...)`
/// and modern `(transform (translate ...) ...)` poses as well as board-coordinate nested children
/// (`zone` on legacy footprints, `barcode`, `image`, `dimension`, and `render_cache` per
/// `engine/board_edits.rs:154`).
pub(super) fn apply_footprint_move(fp: &Sexpr, new_x: f64, new_y: f64) -> Sexpr {
    let (old_x, old_y, _) = footprint_pose(fp);
    let dx = new_x - old_x;
    let dy = new_y - old_y;
    let on_board_zones = fp.get("transform").is_none();
    let mut out = fp.clone();
    let mut moved_pose = false;
    for child in out.items_mut().iter_mut().skip(1) {
        match child.key() {
            "at" if child.items().len() >= 3 => {
                let items = child.items_mut();
                items[1] = num(new_x);
                items[2] = num(new_y);
                moved_pose = true;
            }
            "transform" => {
                if let Some(tr) = child.get_mut("translate")
                    && tr.items().len() >= 3
                {
                    let items = tr.items_mut();
                    items[1] = num(new_x);
                    items[2] = num(new_y);
                    moved_pose = true;
                } else {
                    child
                        .items_mut()
                        .push(sexpr::list("translate", [num(new_x), num(new_y)]));
                    moved_pose = true;
                }
            }
            "zone" if on_board_zones => shift_board_points(child, dx, dy),
            "barcode" | "image" | "dimension" => shift_board_points(child, dx, dy),
            "property" | "fp_text" | "fp_text_box" => {
                if let Some(rc) = child.get_mut("render_cache") {
                    shift_board_points(rc, dx, dy);
                }
            }
            _ => {}
        }
    }
    if !moved_pose {
        out.items_mut()
            .push(sexpr::list("at", [num(new_x), num(new_y)]));
    }
    out
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn run_autoplace(
        &mut self,
        selected_only: bool,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Autoplace Footprints is only available on boards.".into());
        }
        let _person = crate::engine::person_turn();
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let selected_ids = if selected_only {
            sheet.tools.ordered()
        } else {
            Vec::new()
        };

        let _turn = sheet.doc.turn()?;
        let text = sheet.doc.text()?;
        let tree =
            sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;

        // Collect runtime lock flags and selected footprint UUIDs under the same turn.
        let mut runtime_locked = BTreeSet::new();
        for fp in tree
            .items()
            .iter()
            .skip(1)
            .filter(|n| matches!(n.key(), "footprint" | "module"))
        {
            if let Some(u) = fp.get("uuid").or_else(|| fp.get("tstamp")) {
                let norm = normalize_kiid(&u.arg(0));
                if let Ok(id) = sheet.doc.find(&norm)
                    && let Ok((_, true)) = sheet.doc.kind(id)
                {
                    runtime_locked.insert(norm);
                }
            }
        }

        let mode = if selected_only {
            let mut sel_uuids = BTreeSet::new();
            for id in selected_ids {
                // `autoplace_tool.cpp:107-118`: only take directly selected footprints (do not
                // promote selected pads or other footprint pieces).
                if crate::engine::is_piece(id) {
                    continue;
                }
                if let Ok((kind_name, _)) = sheet.doc.kind(id)
                    && kind_name == "footprint"
                    && let Ok(u) = sheet.doc.uuid(id)
                {
                    sel_uuids.insert(normalize_kiid(&u));
                }
            }
            if sel_uuids.is_empty() {
                return Err("Select one or more footprints to autoplace.".into());
            }
            AutoplaceMode::Selected(sel_uuids)
        } else {
            AutoplaceMode::Offboard
        };

        let plan = plan_autoplace(&tree, &mode, &runtime_locked)?;
        if plan.total_targets == 0 {
            self.message = Some(if selected_only {
                "No unlocked selected footprints to autoplace.".into()
            } else {
                "No unlocked offboard footprints to autoplace.".into()
            });
            return Ok(());
        }
        if plan.moves.is_empty() {
            self.message = Some(if plan.skipped_no_fit > 0 {
                format!(
                    "Could not fit {} footprint{} inside the board outline.",
                    plan.skipped_no_fit,
                    if plan.skipped_no_fit == 1 { "" } else { "s" }
                )
            } else {
                "Footprints are already placed.".into()
            });
            return Ok(());
        }

        let mut rewrites = Vec::with_capacity(plan.moves.len());
        for mv in &plan.moves {
            let fp_node = tree
                .items()
                .iter()
                .skip(1)
                .filter(|n| matches!(n.key(), "footprint" | "module"))
                .find(|n| {
                    n.get("uuid")
                        .or_else(|| n.get("tstamp"))
                        .is_some_and(|u| normalize_kiid(&u.arg(0)) == mv.uuid)
                })
                .ok_or_else(|| format!("Footprint '{}' not found in board text.", mv.uuid))?;
            rewrites.push(apply_footprint_move(fp_node, mv.x, mv.y));
        }

        let moved = rewrites.len();
        sheet.doc.rewrite("Autoplace Footprints", &rewrites)?;
        self.message = Some(if plan.skipped_no_fit > 0 {
            format!(
                "Autoplaced {moved} footprint{} ({} did not fit).",
                if moved == 1 { "" } else { "s" },
                plan.skipped_no_fit
            )
        } else {
            format!("Autoplaced {moved} footprint{}.", if moved == 1 { "" } else { "s" })
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_board_without_edge_cuts() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (footprint "R_0603" (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000001")
                    (at 100 100) (property "Reference" "R1"))
            )"#,
        )
        .unwrap();
        let err = plan_autoplace(&board, &AutoplaceMode::Offboard, &BTreeSet::new()).unwrap_err();
        assert!(err.contains("Edge.Cuts"));
    }

    #[test]
    fn autoplaces_offboard_respecting_locks_sides_cutouts_and_ratsnest() {
        // 30x20 mm board at (0,0)-(30,20) with a locked anchor U1 at (25,10) on net "SIG",
        // an offboard unlocked R1 connected to "SIG", an offboard locked R2, and an onboard R3.
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_rect (start 0 0) (end 30 20) (layer "Edge.Cuts"))
                (footprint "U1" (layer "F.Cu") (locked yes) (uuid "00000000-0000-0000-0000-000000000001")
                    (at 25 10)
                    (property "Reference" "U1")
                    (pad "1" smd rect (at 0 0) (size 2 2) (net "SIG")))
                (footprint "R1" (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000002")
                    (at 80 50 90)
                    (property "Reference" "R1")
                    (pad "1" smd rect (at -1 0) (size 1 1) (net "SIG"))
                    (pad "2" smd rect (at 1 0) (size 1 1)))
                (footprint "R2" (layer "F.Cu") (locked yes) (uuid "00000000-0000-0000-0000-000000000003")
                    (at 90 50)
                    (property "Reference" "R2")
                    (pad "1" smd rect (at 0 0) (size 1 1)))
                (footprint "R3" (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000004")
                    (at 5 5)
                    (property "Reference" "R3")
                    (pad "1" smd rect (at 0 0) (size 1 1)))
            )"#,
        )
        .unwrap();

        let plan = plan_autoplace(&board, &AutoplaceMode::Offboard, &BTreeSet::new()).unwrap();
        // Only R1 (offboard & unlocked) should move; R2 is locked, U1 and R3 are onboard.
        assert_eq!(plan.total_targets, 1);
        assert_eq!(plan.moves.len(), 1);
        let mv = &plan.moves[0];
        assert_eq!(mv.reference, "R1");
        assert!(mv.x > 0.0 && mv.x < 30.0);
        assert!(mv.y > 0.0 && mv.y < 20.0);
        // Because R1 shares net "SIG" with U1 at (25,10), it should place near U1 (x > 18).
        assert!(mv.x > 18.0, "expected R1 near U1 (25,10), got ({}, {})", mv.x, mv.y);

        // apply_footprint_move preserves rotation 90.
        let r1_node = board.all("footprint").nth(1).unwrap();
        let moved = apply_footprint_move(r1_node, mv.x, mv.y);
        let at = moved.get("at").unwrap();
        assert_eq!(at.num(0), Some(mv.x));
        assert_eq!(at.num(1), Some(mv.y));
        assert_eq!(at.num(2), Some(90.0));
    }

    #[test]
    fn autoplace_selected_handles_line_chain_outline_and_cutout() {
        // 20x20 board built from 4 gr_line segments + a central 8x8 cutout at (6,6)-(14,14).
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_line (start 0 0) (end 20 0) (layer "Edge.Cuts"))
                (gr_line (start 20 0) (end 20 20) (layer "Edge.Cuts"))
                (gr_line (start 20 20) (end 0 20) (layer "Edge.Cuts"))
                (gr_line (start 0 20) (end 0 0) (layer "Edge.Cuts"))
                (gr_rect (start 6 6) (end 14 14) (layer "Edge.Cuts"))
                (footprint "C1" (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000010")
                    (at 10 10)
                    (property "Reference" "C1")
                    (pad "1" smd rect (at 0 0) (size 1 1)))
            )"#,
        )
        .unwrap();
        let mut sel = BTreeSet::new();
        sel.insert("00000000-0000-0000-0000-000000000010".to_owned());
        let plan = plan_autoplace(&board, &AutoplaceMode::Selected(sel), &BTreeSet::new()).unwrap();
        assert_eq!(plan.moves.len(), 1);
        let mv = &plan.moves[0];
        let polys = extract_edge_cuts_polygons(&board);
        assert!(point_in_board([mv.x, mv.y], &polys));
        assert!(!(mv.x > 6.0 && mv.x < 14.0 && mv.y > 6.0 && mv.y < 14.0));
    }

    #[test]
    fn translates_legacy_zone_and_modern_transform_without_adding_at() {
        // Legacy footprint with nested board-space zone including sub-micron vertex (40.0004,50):
        // moving (40,50,90) -> (3,4) preserves nm precision (3.0004,4).
        let legacy = sexpr::parse(
            r#"(footprint "Z" (layer "F.Cu") (at 40 50 90)
                (zone (polygon (pts (xy 40 50) (xy 40.0004 50) (xy 41 51)))))"#,
        )
        .unwrap();
        let moved_leg = apply_footprint_move(&legacy, 3.0, 4.0);
        assert_eq!(moved_leg.get("at").unwrap().num(0), Some(3.0));
        assert_eq!(moved_leg.get("at").unwrap().num(1), Some(4.0));
        assert_eq!(moved_leg.get("at").unwrap().num(2), Some(90.0));
        let zpts: Vec<(f64, f64)> = moved_leg
            .get("zone")
            .unwrap()
            .get("polygon")
            .unwrap()
            .get("pts")
            .unwrap()
            .all("xy")
            .map(|xy| (xy.num(0).unwrap(), xy.num(1).unwrap()))
            .collect();
        assert!((zpts[0].0 - 3.0).abs() < 1e-9 && (zpts[0].1 - 4.0).abs() < 1e-9);
        assert!((zpts[1].0 - 3.0004).abs() < 1e-9 && (zpts[1].1 - 4.0).abs() < 1e-9);
        assert!((zpts[2].0 - 4.0).abs() < 1e-9 && (zpts[2].1 - 5.0).abs() < 1e-9);

        // Modern footprint with (transform (translate 40 50) (rotate 90) (scale 1 1)): updates
        // translate in place and does NOT append a conflicting (at ...).
        let modern = sexpr::parse(
            r#"(footprint "M" (layer "F.Cu") (transform (translate 40 50) (rotate 90) (scale 1 1)))"#,
        )
        .unwrap();
        assert_eq!(footprint_pose(&modern), (40.0, 50.0, 90.0));
        let moved_mod = apply_footprint_move(&modern, 3.0, 4.0);
        assert!(moved_mod.get("at").is_none());
        let tr = moved_mod.get("transform").unwrap().get("translate").unwrap();
        assert_eq!(tr.num(0), Some(3.0));
        assert_eq!(tr.num(1), Some(4.0));
        assert_eq!(
            moved_mod.get("transform").unwrap().get("rotate").unwrap().num(0),
            Some(90.0)
        );
    }

    #[test]
    fn rejects_enclosed_cutout_and_replans_around_unplaceable_selected_footprint() {
        // (1) 10x10 board with cutout (1,1)-(2,2) strictly inside proposed ±4 footprint X: must NOT fit.
        let board_cutout = sexpr::parse(
            r#"(kicad_pcb
                (gr_rect (start 0 0) (end 10 10) (layer "Edge.Cuts"))
                (gr_rect (start 1 1) (end 2 2) (layer "Edge.Cuts"))
                (footprint "X" (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000020")
                    (at 20 20)
                    (fp_rect (start -4 -4) (end 4 4) (layer "F.CrtYd")))
            )"#,
        )
        .unwrap();
        let mut sel1 = BTreeSet::new();
        sel1.insert("00000000-0000-0000-0000-000000000020".to_owned());
        let plan1 = plan_autoplace(&board_cutout, &AutoplaceMode::Selected(sel1), &BTreeSet::new()).unwrap();
        assert!(plan1.moves.is_empty(), "X must not overlap enclosed cutout (1,1)..(2,2)");
        assert_eq!(plan1.skipped_no_fit, 1);

        // (2) 10x10 board, selected X (±4, at (20,20)) and selected Y (±1, at (3,3)):
        //     X cannot share the board with Y, so when Y cannot fit after X, replanning fixes Y
        //     at (3,3) and refuses to land X on top of Y.
        let board_pair = sexpr::parse(
            r#"(kicad_pcb
                (gr_rect (start 0 0) (end 10 10) (layer "Edge.Cuts"))
                (footprint "X" (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000020")
                    (at 20 20)
                    (fp_rect (start -4 -4) (end 4 4) (layer "F.CrtYd")))
                (footprint "Y" (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000021")
                    (at 3 3)
                    (fp_rect (start -1 -1) (end 1 1) (layer "F.CrtYd")))
            )"#,
        )
        .unwrap();
        let mut sel2 = BTreeSet::new();
        sel2.insert("00000000-0000-0000-0000-000000000020".to_owned());
        sel2.insert("00000000-0000-0000-0000-000000000021".to_owned());
        let plan2 = plan_autoplace(&board_pair, &AutoplaceMode::Selected(sel2), &BTreeSet::new()).unwrap();
        assert!(
            plan2.moves.is_empty(),
            "X must not land on skipped Y at (3,3): {:?}",
            plan2.moves
        );

        // (3) F.CrtYd formed by two fp_arc semicircles from (-4,0) to (4,0) through (0,±4) on a
        //     10x10 board must have [-4,4]x[-4,4] bounds so it places inside [4.25,5.75]^2, NOT (0.75,0.75).
        let board_arc = sexpr::parse(
            r#"(kicad_pcb
                (gr_rect (start 0 0) (end 10 10) (layer "Edge.Cuts"))
                (footprint "ArcPart" (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000022")
                    (at 20 20)
                    (fp_arc (start -4 0) (mid 0 -4) (end 4 0) (layer "F.CrtYd"))
                    (fp_arc (start 4 0) (mid 0 4) (end -4 0) (layer "F.CrtYd")))
            )"#,
        )
        .unwrap();
        let plan3 = plan_autoplace(&board_arc, &AutoplaceMode::Offboard, &BTreeSet::new()).unwrap();
        assert_eq!(plan3.moves.len(), 1);
        let mv3 = &plan3.moves[0];
        assert!(
            mv3.x >= 4.25 - 1e-6 && mv3.x <= 5.75 + 1e-6 && mv3.y >= 4.25 - 1e-6 && mv3.y <= 5.75 + 1e-6,
            "fp_arc courtyard must stay inside 10x10 board, got ({}, {})",
            mv3.x,
            mv3.y
        );
    }
}
