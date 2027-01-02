//! Pour every layer on one detached board. Install all layers of each zone together
//! in a single undoable edit after checking the live revision.
use super::board_edits::{Batch, fracture, identity};
use super::*;
use crate::editors::sexpr::{Sexpr, atom, list, num, quote};
use i_overlay::{
    core::{fill_rule::FillRule, overlay::Overlay, overlay_rule::OverlayRule},
    i_float::int::{angle::Angle, point::IntPoint},
    mesh::int::{
        arc::ArcOptions,
        outline::offset::IntOutlineOffset,
        style::{IntLineJoin, IntOutlineStyle},
    },
};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, atomic::{AtomicBool, AtomicUsize, Ordering}};

/// The refusal when the board is no longer the one that was poured.
pub const STALE: &str = "The board changed while its zones were being filled. Fill them again";

/// A board to be poured, detached from the document it came from.
pub struct Fill {
    text: Vec<u8>,
    /// Those of copper first: older engines know only how to fill these.
    layers: Vec<String>,
    copper: usize,
    revision: u64,
    /// The project's settings and custom rules, which set the clearances.
    project: Option<String>,
    dru: Option<String>,
    /// When set, restrict the fill to these top-level zone UUIDs (original spelling) via
    /// `RefillBoard`'s `selected_rings: true` contract.
    only_zones: Option<Vec<String>>,
}
#[derive(serde::Deserialize)]
struct BoardFill {
    rules: bool,
    base_seq: u64,
    replacements: Vec<Replacement>,
    /// The text of all the teardrops the board is to have. None when it has none to do with them.
    #[serde(default)]
    drops: Option<Vec<String>>,
    /// Older engines say nothing of these.
    #[serde(default)]
    rings: Vec<Ring>,
    /// Confirms the engine honoured `selected_rings: true`.
    #[serde(default)]
    selected_rings: bool,
    /// Re-poured higher-priority zones outside `uuids`. Never installed; used to detect stale
    /// neighbours that the selected pour was cut around.
    #[serde(default)]
    neighbours: Vec<Replacement>,
}
/// The layers on which a pad or via without its unused ones keeps a ring, as a pour joins it there.
#[derive(serde::Deserialize)]
struct Ring {
    uuid: String,
    layers: Vec<String>,
}
#[derive(serde::Deserialize)]
struct Replacement {
    uuid: String,
    layer: String,
    pours: Vec<Contour>,
}
#[derive(serde::Deserialize)]
struct Contour {
    points: Vec<PointNm>,
    #[serde(default)]
    island: bool,
}
#[derive(serde::Deserialize)]
struct PointNm {
    x: i64,
    y: i64,
}
type Pour = Vec<Contour>;
/// Every zone's copper, by UUID and layer.
pub struct Filled {
    revision: u64,
    zones: BTreeMap<String, BTreeMap<usize, Pour>>,
    layers: Vec<String>,
    pub(super) drops: Option<Vec<String>>,
    /// By the pad's or via's UUID. One that is not here keeps what it has.
    rings: HashMap<(u64, u64), Vec<String>>,
    /// The project's rules were applied to every zone.
    pub ruled: bool,
    /// Optional non-blocking warning (e.g. lower-priority saved copper now overlapping a selected
    /// zone pour, or an unfilled same-net higher-priority zone leaving a gap).
    pub warning: Option<String>,
}

impl Filled {
    /// The zones that it has copper for.
    pub(super) fn poured(&self) -> Vec<String> {
        self.zones.keys().cloned().collect()
    }
}

const NEED_SELECTED_FILL: &str = "Update the Blood engine to fill selected zones.";
const CLEARANCE_TOL_NM: i64 = 5_000; // 0.005 mm

type PolyNm = Vec<[i64; 2]>;

fn uuid_matches_set(uuid: &str, set: &HashSet<String>) -> bool {
    if set.contains(uuid) {
        return true;
    }
    let Some(target) = uuid_words(uuid) else {
        return false;
    };
    set.iter().any(|u| uuid_words(u) == Some(target))
}

fn zone_has_outline(node: &Sexpr) -> bool {
    node.get("polygon")
        .and_then(|p| p.get("pts"))
        .is_some_and(|pts| parse_pts_nm(pts).len() >= 3)
}

fn zone_layers(node: &Sexpr, board_copper: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |tok: &str| {
        if tok == "*.Cu" {
            for c in board_copper {
                if !out.contains(c) {
                    out.push(c.clone());
                }
            }
        } else if tok == "F&B.Cu" {
            for c in ["F.Cu", "B.Cu"] {
                if board_copper.iter().any(|b| b == c) && !out.iter().any(|o| o == c) {
                    out.push(c.to_owned());
                }
            }
        } else if !tok.is_empty() && !out.iter().any(|o| o == tok) {
            out.push(tok.to_owned());
        }
    };
    if let Some(layer) = node.get("layer") {
        push(&layer.arg(0));
    }
    if let Some(layers) = node.get("layers") {
        for item in layers.items().iter().skip(1) {
            push(&item.text());
        }
    }
    out
}

fn tessellate_arc_nm(start: [f64; 2], mid: [f64; 2], end: [f64; 2], out: &mut PolyNm) {
    let push_pt = |out: &mut PolyNm, x: f64, y: f64| {
        let p = [(x * 1e6).round() as i64, (y * 1e6).round() as i64];
        if out.last() != Some(&p) {
            out.push(p);
        }
    };
    let (ax, ay) = (start[0], start[1]);
    let (bx, by) = (mid[0], mid[1]);
    let (cx, cy) = (end[0], end[1]);
    let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() < 1e-12 {
        push_pt(out, ax, ay);
        push_pt(out, bx, by);
        push_pt(out, cx, cy);
        return;
    }
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    let r = (ax - ux).hypot(ay - uy);
    let a0 = (ay - uy).atan2(ax - ux);
    let am = (by - uy).atan2(bx - ux);
    let a1 = (cy - uy).atan2(cx - ux);
    let norm = |mut ang: f64| {
        while ang < 0.0 {
            ang += std::f64::consts::TAU;
        }
        while ang >= std::f64::consts::TAU {
            ang -= std::f64::consts::TAU;
        }
        ang
    };
    let ccw_m = norm(am - a0);
    let ccw_1 = norm(a1 - a0);
    let sweep = if ccw_m <= ccw_1 {
        ccw_1
    } else {
        ccw_1 - std::f64::consts::TAU
    };
    let steps = ((sweep.abs() / (std::f64::consts::PI / 16.0)).ceil() as usize).clamp(4, 64);
    for i in 0..=steps {
        let ang = a0 + sweep * (i as f64) / (steps as f64);
        push_pt(out, ux + r * ang.cos(), uy + r * ang.sin());
    }
}

fn parse_pts_nm(pts_node: &Sexpr) -> PolyNm {
    let mut out = PolyNm::new();
    for item in pts_node.items().iter().skip(1) {
        match item.key() {
            "xy" => {
                if let (Some(x), Some(y)) = (item.num(0), item.num(1)) {
                    let p = [(x * 1e6).round() as i64, (y * 1e6).round() as i64];
                    if out.last() != Some(&p) {
                        out.push(p);
                    }
                }
            }
            "arc" => {
                let pt = |k: &str| {
                    item.get(k)
                        .and_then(|n| Some([n.num(0)?, n.num(1)?]))
                };
                if let (Some(s), Some(m), Some(e)) = (pt("start"), pt("mid"), pt("end")) {
                    tessellate_arc_nm(s, m, e, &mut out);
                }
            }
            _ => {}
        }
    }
    if out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    out
}

#[derive(Clone, Debug)]
struct SavedZoneInfo {
    uuid: String,
    uuid_lower: String,
    label: String,
    net: String,
    priority: u32,
    clearance_nm: i64,
    /// Legacy stroked-fill half-width expansion (`min_thickness / 2`) for `version < UNSTROKED_SINCE`.
    stroke_radius_nm: i64,
    layers: Vec<String>,
    outline: PolyNm,
    saved_pours: BTreeMap<String, Vec<PolyNm>>,
}

fn parse_saved_zones(board: &Sexpr, board_copper: &[String]) -> Vec<SavedZoneInfo> {
    let board_version = board
        .get("version")
        .and_then(|v| v.arg(0).parse::<i64>().ok())
        .unwrap_or(UNSTROKED_SINCE);
    let mut out = Vec::new();
    for node in board.all("zone") {
        if node.get("keepout").is_some()
            || node.get("attr").is_some_and(|a| a.get("teardrop").is_some())
        {
            continue;
        }
        let uuid = node
            .get("uuid")
            .or_else(|| node.get("tstamp"))
            .map(|u| u.arg(0))
            .unwrap_or_default();
        if uuid.is_empty() {
            continue;
        }
        let layers = zone_layers(node, board_copper);
        let outline = node
            .get("polygon")
            .and_then(|p| p.get("pts"))
            .map(parse_pts_nm)
            .unwrap_or_default();
        let mut saved_pours: BTreeMap<String, Vec<PolyNm>> = BTreeMap::new();
        for fp in node.all("filled_polygon") {
            let explicit_layer = fp.get("layer").map(|l| l.arg(0)).unwrap_or_default();
            if let Some(pts) = fp.get("pts") {
                let poly = parse_pts_nm(pts);
                if poly.len() >= 3 {
                    if !explicit_layer.is_empty() {
                        saved_pours.entry(explicit_layer).or_default().push(poly);
                    } else {
                        // Legacy `(filled_polygon (pts ...))` without `(layer ...)` inherits the
                        // zone's layers (`pcb_io_kicad_sexpr_parser.cpp:10225-10245`, `board.blood:2972-2975`).
                        for l in &layers {
                            saved_pours.entry(l.clone()).or_default().push(poly.clone());
                        }
                    }
                }
            }
        }
        // Never drop a neighbour that has saved copper even if its outline is missing/unreadable.
        if outline.len() < 3 && saved_pours.is_empty() {
            continue;
        }
        let net = node
            .get("net_name")
            .map(|n| n.arg(0))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                node.get("net")
                    .map(|n| n.arg(0))
                    .filter(|s| !s.is_empty() && s != "0")
            })
            .unwrap_or_default();
        let name = node.get("name").map(|n| n.arg(0)).unwrap_or_default();
        let label = if !name.is_empty() {
            name
        } else if !net.is_empty() {
            net.clone()
        } else {
            uuid.clone()
        };
        let priority = node
            .get("priority")
            .and_then(|p| p.arg(0).parse::<u32>().ok())
            .unwrap_or(0);
        // KiCad / Blood default zone clearance when omitted from `(connect_pads ...)` is 0.5 mm
        // (`board.blood:2856`).
        let clearance_nm = node
            .get("connect_pads")
            .and_then(|cp| cp.get("clearance"))
            .and_then(|c| c.num(0))
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| (v * 1e6).round() as i64)
            .unwrap_or(500_000);
        // Legacy stroked fills (`version < UNSTROKED_SINCE && filled_areas_thickness != no`)
        // expand copper by `min_thickness / 2` (default `125_000 nm`, `board.blood:2864-2865,2967`).
        let legacy_stroked = board_version < UNSTROKED_SINCE
            && node
                .get("filled_areas_thickness")
                .is_none_or(|f| f.arg(0) != "no");
        let stroke_radius_nm = if legacy_stroked {
            node.get("min_thickness")
                .and_then(|m| m.num(0))
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| (v * 5e5).round() as i64)
                .unwrap_or(125_000)
        } else {
            0
        };
        let uuid_lower = uuid.to_ascii_lowercase();
        out.push(SavedZoneInfo {
            uuid,
            uuid_lower,
            label,
            net,
            priority,
            clearance_nm,
            stroke_radius_nm,
            layers,
            outline,
            saved_pours,
        });
    }
    out
}

/// KiCad's zone priority order (`zone.cpp:545-556`): higher priority wins, ties go to the
/// larger UUID (case-insensitive).
fn zone_outranks(a: &SavedZoneInfo, b: &SavedZoneInfo) -> bool {
    a.priority > b.priority || (a.priority == b.priority && a.uuid_lower > b.uuid_lower)
}

fn poly_bbox(poly: &[[i64; 2]]) -> Option<[i64; 4]> {
    let first = *poly.first()?;
    let mut b = [first[0], first[1], first[0], first[1]];
    for &[x, y] in &poly[1..] {
        b[0] = b[0].min(x);
        b[1] = b[1].min(y);
        b[2] = b[2].max(x);
        b[3] = b[3].max(y);
    }
    Some(b)
}

fn polys_bbox(polys: &[PolyNm]) -> Option<[i64; 4]> {
    let mut out: Option<[i64; 4]> = None;
    for p in polys {
        if let Some(b) = poly_bbox(p) {
            out = Some(match out {
                None => b,
                Some(a) => [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])],
            });
        }
    }
    out
}

fn bboxes_within(a: [i64; 4], b: [i64; 4], dist: i64) -> bool {
    a[0] <= b[2].saturating_add(dist)
        && b[0] <= a[2].saturating_add(dist)
        && a[1] <= b[3].saturating_add(dist)
        && b[1] <= a[3].saturating_add(dist)
}

fn point_in_poly(p: [i64; 2], poly: &[[i64; 2]]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let (px, py) = (p[0] as f64, p[1] as f64);
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (poly[i][0] as f64, poly[i][1] as f64);
        let (xj, yj) = (poly[j][0] as f64, poly[j][1] as f64);
        let crosses = (yi > py) != (yj > py);
        if crosses && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn pt_seg_dist_sq(p: [i64; 2], a: [i64; 2], b: [i64; 2]) -> f64 {
    let (px, py) = (p[0] as f64, p[1] as f64);
    let (ax, ay) = (a[0] as f64, a[1] as f64);
    let (bx, by) = (b[0] as f64, b[1] as f64);
    let (dx, dy) = (bx - ax, by - ay);
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq == 0.0 {
        0.0
    } else {
        (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0)
    };
    let (cx, cy) = (ax + t * dx - px, ay + t * dy - py);
    cx * cx + cy * cy
}

fn segs_intersect(a0: [i64; 2], a1: [i64; 2], b0: [i64; 2], b1: [i64; 2]) -> bool {
    let orient = |p: [i64; 2], q: [i64; 2], r: [i64; 2]| -> f64 {
        (q[0] - p[0]) as f64 * (r[1] - p[1]) as f64 - (q[1] - p[1]) as f64 * (r[0] - p[0]) as f64
    };
    let on_seg = |p: [i64; 2], q: [i64; 2], r: [i64; 2]| -> bool {
        q[0] >= p[0].min(r[0])
            && q[0] <= p[0].max(r[0])
            && q[1] >= p[1].min(r[1])
            && q[1] <= p[1].max(r[1])
    };
    let o1 = orient(a0, a1, b0);
    let o2 = orient(a0, a1, b1);
    let o3 = orient(b0, b1, a0);
    let o4 = orient(b0, b1, a1);
    if (o1 > 0.0) != (o2 > 0.0) && (o3 > 0.0) != (o4 > 0.0) {
        return true;
    }
    (o1 == 0.0 && on_seg(a0, b0, a1))
        || (o2 == 0.0 && on_seg(a0, b1, a1))
        || (o3 == 0.0 && on_seg(b0, a0, b1))
        || (o4 == 0.0 && on_seg(b0, a1, b1))
}

fn seg_seg_dist_sq(a0: [i64; 2], a1: [i64; 2], b0: [i64; 2], b1: [i64; 2]) -> f64 {
    if segs_intersect(a0, a1, b0, b1) {
        return 0.0;
    }
    pt_seg_dist_sq(a0, b0, b1)
        .min(pt_seg_dist_sq(a1, b0, b1))
        .min(pt_seg_dist_sq(b0, a0, a1))
        .min(pt_seg_dist_sq(b1, a0, a1))
}

fn bboxes_min_dist_sq(a: [i64; 4], b: [i64; 4]) -> f64 {
    let dx = (a[0] - b[2]).max(b[0] - a[2]).max(0) as f64;
    let dy = (a[1] - b[3]).max(b[1] - a[3]).max(0) as f64;
    dx * dx + dy * dy
}

fn seg_bbox(a: [i64; 2], b: [i64; 2]) -> [i64; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])]
}

fn to_overlay_contour(poly: &[[i64; 2]]) -> Vec<IntPoint<i32>> {
    poly.iter()
        .map(|&[x, y]| {
            IntPoint::new(
                x.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
                y.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            )
        })
        .collect()
}

/// True if `(fresh ∩ sel_outline) - saved` contains any uncovered region wider than `tol_nm`.
/// Uses `i_overlay` plus inward erosion by `tol_nm / 2` so internal notches and split gaps are
/// caught while hairline rounding/tessellation rings (<= `tol_nm`) and zero/hairline-overlap
/// empty-saved cases stay quiet. When `stroke_radius_nm > 0` (legacy stroked fills), `saved` is
/// normalized and round-expanded by `stroke_radius_nm` (matching KiCad `ROUND_ALL_CORNERS` and
/// Blood `.Round`) before taking a `NonZero` difference.
fn same_net_has_uncovered_copper(
    fresh: &[PolyNm],
    saved: &[PolyNm],
    sel_outline: &[[i64; 2]],
    stroke_radius_nm: i64,
    tol_nm: i64,
) -> bool {
    if fresh == saved {
        return false;
    }
    let fresh_c: Vec<Vec<IntPoint<i32>>> = fresh
        .iter()
        .filter(|p| p.len() >= 3)
        .map(|p| to_overlay_contour(p))
        .collect();
    if fresh_c.is_empty() || sel_outline.len() < 3 {
        return false;
    }
    let outline_c = vec![to_overlay_contour(sel_outline)];
    let clipped = Overlay::from_subj_and_clip(&fresh_c, &outline_c)
        .overlay(OverlayRule::Intersect, FillRule::EvenOdd);
    if clipped.is_empty() {
        return false;
    }
    let saved_c: Vec<Vec<IntPoint<i32>>> = saved
        .iter()
        .filter(|p| p.len() >= 3)
        .map(|p| to_overlay_contour(p))
        .collect();
    let diff = if saved_c.is_empty() {
        clipped
    } else {
        let clipped_rings: Vec<Vec<IntPoint<i32>>> = clipped.into_iter().flatten().collect();
        if stroke_radius_nm > 0 {
            let norm = Overlay::from_subj(&saved_c).overlay(OverlayRule::Subject, FillRule::EvenOdd);
            let mut arc = ArcOptions::default();
            arc.max_step = Angle::from_radians(0.1_f64).unwrap();
            let expand = IntOutlineStyle::new(stroke_radius_nm as i32)
                .line_join(IntLineJoin::Round(arc));
            let mut expanded_rings: Vec<Vec<IntPoint<i32>>> = Vec::new();
            for shape in &norm {
                match shape.outline(&expand) {
                    Ok(grown) => expanded_rings.extend(grown.into_iter().flatten()),
                    Err(_) => expanded_rings.extend(shape.iter().cloned()),
                }
            }
            Overlay::from_subj_and_clip(&clipped_rings, &expanded_rings)
                .overlay(OverlayRule::Difference, FillRule::NonZero)
        } else {
            Overlay::from_subj_and_clip(&clipped_rings, &saved_c)
                .overlay(OverlayRule::Difference, FillRule::EvenOdd)
        }
    };
    // Only what is wider than the tolerance is left when each side moves in by half of it.
    let style = IntOutlineStyle::new(-(tol_nm as i32) / 2);
    diff.iter()
        .any(|shape| shape.outline(&style).map_or(true, |left| !left.is_empty()))
}

/// Buckets of the edges of `poly` on a square grid, for finding those near a box.
struct EdgeGrid {
    x0: i64,
    y0: i64,
    cell: i64,
    nx: i64,
    ny: i64,
    start: Vec<u32>,
    edges: Vec<u32>,
}
impl EdgeGrid {
    fn new(poly: &[[i64; 2]], bb: [i64; 4]) -> Self {
        let span = (bb[2] - bb[0]).max(bb[3] - bb[1]).max(1);
        let side = ((poly.len() as f64).sqrt().ceil() as i64).clamp(1, 512);
        let cell = span / side + 1;
        let (nx, ny) = ((bb[2] - bb[0]) / cell + 1, (bb[3] - bb[1]) / cell + 1);
        let mut g = Self {
            x0: bb[0],
            y0: bb[1],
            cell,
            nx,
            ny,
            start: vec![0; (nx * ny + 1) as usize],
            edges: vec![],
        };
        let n = poly.len();
        for i in 0..n {
            g.cells(seg_bbox(poly[i], poly[(i + 1) % n]))
                .for_each(|c| g.start[c + 1] += 1);
        }
        for c in 1..g.start.len() {
            g.start[c] += g.start[c - 1];
        }
        let mut at = g.start.clone();
        g.edges = vec![0; *g.start.last().unwrap() as usize];
        for i in 0..n {
            for c in g.cells(seg_bbox(poly[i], poly[(i + 1) % n])) {
                g.edges[at[c] as usize] = i as u32;
                at[c] += 1;
            }
        }
        g
    }
    fn cells(&self, b: [i64; 4]) -> impl Iterator<Item = usize> + use<> {
        let (nx, x0, y0, cell) = (self.nx, self.x0, self.y0, self.cell);
        let cx = |v: i64| (v - x0).div_euclid(cell);
        let cy = |v: i64| (v - y0).div_euclid(cell);
        let (l, r) = (cx(b[0]).max(0), cx(b[2]).min(nx - 1));
        let (t, d) = (cy(b[1]).max(0), cy(b[3]).min(self.ny - 1));
        (t..=d).flat_map(move |y| (l..=r).map(move |x| (y * nx + x) as usize))
    }
}

/// Minimum Euclidean distance in nm between two polygon sets (`0.0` if overlapping or touching).
fn polys_min_dist_nm(a: &[PolyNm], b: &[PolyNm]) -> f64 {
    let mut best_sq = f64::INFINITY;
    for pa in a.iter().filter(|p| p.len() >= 3) {
        let Some(ba) = poly_bbox(pa) else { continue };
        for pb in b.iter().filter(|p| p.len() >= 3) {
            let Some(bb) = poly_bbox(pb) else { continue };
            if bboxes_min_dist_sq(ba, bb) >= best_sq {
                continue;
            }
            // If no edges cross, one polygon holds all of the other or nothing of it, so one vertex tells.
            if bboxes_within(ba, bb, 0) && (point_in_poly(pa[0], pb) || point_in_poly(pb[0], pa)) {
                return 0.0;
            }
            // Any vertex pair bounds the distance: first b's nearest to one of a, then a's nearest to that, and so on.
            let near = |p: [i64; 2], q: &[[i64; 2]]| {
                let d = |v: [i64; 2]| {
                    let (x, y) = ((v[0] - p[0]) as f64, (v[1] - p[1]) as f64);
                    x * x + y * y
                };
                q.iter()
                    .map(|&v| (d(v), v))
                    .min_by(|m, n| m.0.total_cmp(&n.0))
                    .unwrap()
            };
            let mut at = pa[0];
            for _ in 0..3 {
                let (_, v) = near(at, pb);
                let (d, w) = near(v, pa);
                best_sq = best_sq.min(d);
                at = w;
            }
            let grid = EdgeGrid::new(pb, bb);
            for i in 0..pa.len() {
                let (a0, a1) = (pa[i], pa[(i + 1) % pa.len()]);
                let ab = seg_bbox(a0, a1);
                if bboxes_min_dist_sq(ab, bb) > best_sq {
                    continue;
                }
                let r = best_sq.sqrt().ceil() as i64;
                for c in grid.cells([ab[0] - r, ab[1] - r, ab[2] + r, ab[3] + r]) {
                    for &j in &grid.edges[grid.start[c] as usize..grid.start[c + 1] as usize] {
                        let (b0, b1) = (pb[j as usize], pb[(j as usize + 1) % pb.len()]);
                        if bboxes_min_dist_sq(ab, seg_bbox(b0, b1)) > best_sq {
                            continue;
                        }
                        let d = seg_seg_dist_sq(a0, a1, b0, b1);
                        if d == 0.0 {
                            return 0.0;
                        }
                        best_sq = best_sq.min(d);
                    }
                }
            }
        }
    }
    best_sq.sqrt()
}

fn contour_to_poly(c: &Contour) -> PolyNm {
    c.points.iter().map(|p| [p.x, p.y]).collect()
}

/// Validate a `selected_rings` `RefillBoard` reply against the board's saved copper:
/// 1. Every requested `(UUID, copper_layer)` pair must be present in `filled_zones`.
/// 2. Conflict against any unselected different-net zone that outranks the selected zone
///    (higher priority, or equal priority with larger UUID) refuses.
/// 3. Conflict against any lower-ranking unselected different-net zone (using local zone
///    clearances; wider project/custom DRC rules are caught by DRC), or a same-net
///    higher-priority neighbour whose fresh copper isn't covered by its saved copper where it
///    meets the selected zone's outline, returns a user-visible warning.
fn check_selected_fill_conflicts(
    board: &Sexpr,
    board_copper: &[String],
    layers: &[String],
    only: &[String],
    filled_zones: &BTreeMap<String, BTreeMap<usize, Pour>>,
    neighbours: &[Replacement],
) -> R<Option<String>> {
    let saved = parse_saved_zones(board, board_copper);
    let only_set: HashSet<String> = only.iter().cloned().collect();

    // 1. Verify every requested zone and every one of its layers (copper and graphic) is present
    // in `filled_zones` so `install_fill` can never erase an unreturned layer.
    let mut selected_infos: Vec<&SavedZoneInfo> = Vec::new();
    for req_uuid in only {
        let Some(info) = saved
            .iter()
            .find(|z| uuid_matches_set(&z.uuid, &HashSet::from([req_uuid.clone()])))
        else {
            return Err("A selected zone could not be filled (it may have been removed or has no outline).".into());
        };
        let returned_layers = filled_zones
            .iter()
            .find(|(u, _)| uuid_matches_set(u, &HashSet::from([info.uuid.clone()])))
            .map(|(_, m)| m);
        for z_layer in &info.layers {
            let Some(idx) = layers.iter().position(|l| l == z_layer) else {
                continue;
            };
            if returned_layers.is_none_or(|m| !m.contains_key(&idx)) {
                return Err(format!(
                    "Engine did not return a fill for zone {} on {z_layer}; aborting to avoid erasing existing fill.",
                    info.label
                ));
            }
        }
        selected_infos.push(info);
    }

    // Index fresh neighbour pours by `(uuid_lower, layer)`.
    let mut fresh_neighbours: BTreeMap<(String, String), Vec<PolyNm>> = BTreeMap::new();
    for rep in neighbours {
        let polys: Vec<PolyNm> = rep.pours.iter().map(contour_to_poly).collect();
        fresh_neighbours.insert((rep.uuid.to_ascii_lowercase(), rep.layer.clone()), polys);
    }

    let mut warnings: Vec<String> = Vec::new();
    let mut seen_warn: HashSet<String> = HashSet::new();

    for sel in &selected_infos {
        let Some((_, sel_layers)) = filled_zones
            .iter()
            .find(|(u, _)| u.eq_ignore_ascii_case(&sel.uuid))
        else {
            continue;
        };
        let sel_outline_slice = std::slice::from_ref(&sel.outline);
        let sel_outline_bbox = poly_bbox(&sel.outline);

        for (&layer_idx, sel_pour) in sel_layers {
            let layer_name = &layers[layer_idx];
            // Copper conflict checks apply only to copper layers; non-copper graphic zones
            // (e.g. F.SilkS) are allowed to overlap (`zone_board.blood:491-547`).
            if !board_copper.contains(layer_name) {
                continue;
            }
            let new_polys: Vec<PolyNm> = sel_pour.iter().map(contour_to_poly).collect();
            let new_bbox = polys_bbox(&new_polys);

            for other in &saved {
                if uuid_matches_set(&other.uuid, &only_set) {
                    continue;
                }
                // Match KiCad `zone.cpp:559` / `zone_board.blood:662`: net 0 == net 0 counts as same net.
                let same_net = sel.net == other.net;

                // Same-net higher-priority neighbour whose fresh copper isn't covered by saved
                // copper where it meets the selected zone's outline -> warn (no short, possible gap).
                if same_net {
                    if zone_outranks(other, sel)
                        && let Some(fresh) = fresh_neighbours
                            .get(&(other.uuid_lower.clone(), layer_name.clone()))
                        && !fresh.is_empty()
                    {
                        let other_saved = other
                            .saved_pours
                            .get(layer_name)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        let meets_outline = sel_outline_bbox.is_some_and(|sb| {
                            polys_bbox(fresh).is_some_and(|fb| {
                                bboxes_within(sb, fb, 0)
                                    && polys_min_dist_nm(fresh, sel_outline_slice) == 0.0
                            })
                        });
                        if meets_outline
                            && same_net_has_uncovered_copper(
                                fresh,
                                other_saved,
                                &sel.outline,
                                other.stroke_radius_nm,
                                CLEARANCE_TOL_NM,
                            )
                        {
                            let msg = format!(
                                "{} (priority {}) on {} isn't filled or is out of date, so the plane has a gap there",
                                other.label, other.priority, layer_name
                            );
                            if seen_warn.insert(msg.clone()) {
                                warnings.push(msg);
                            }
                        }
                    }
                    continue;
                }

                // Different-net unselected zone with saved copper on this layer.
                let Some(other_saved) = other.saved_pours.get(layer_name) else {
                    continue;
                };
                if other_saved.is_empty() || new_polys.is_empty() {
                    continue;
                }
                let req_clr = sel.clearance_nm.max(other.clearance_nm);
                let stroke_exp = other.stroke_radius_nm;
                let check_margin = req_clr.saturating_add(stroke_exp).max(CLEARANCE_TOL_NM);
                let Some(nb) = new_bbox else { continue };
                let Some(ob) = polys_bbox(other_saved) else { continue };

                let outranks = zone_outranks(other, sel);
                let fresh_other = outranks
                    .then(|| {
                        fresh_neighbours
                            .get(&(other.uuid_lower.clone(), layer_name.clone()))
                            .map(Vec::as_slice)
                    })
                    .flatten()
                    .filter(|f| !f.is_empty());

                // Fast-path: if an outranking neighbour's fresh copper is bit-for-bit identical
                // to its saved copper (and no legacy stroke expansion), it is up to date.
                if stroke_exp == 0 && fresh_other == Some(other_saved.as_slice()) {
                    continue;
                }

                // Fast bbox skip for lower-ranking zones (only clearance matters) and for
                // outranking zones whose fresh pour is outside `sel.outline` by more than clearance.
                if !outranks && !bboxes_within(nb, ob, check_margin) {
                    continue;
                }
                let fresh_dist = fresh_other.and_then(|f| {
                    let fb = polys_bbox(f)?;
                    if !bboxes_within(nb, ob, check_margin)
                        && sel_outline_bbox.is_some_and(|sb| {
                            bboxes_min_dist_sq(sb, fb).sqrt() + (CLEARANCE_TOL_NM as f64)
                                >= bboxes_min_dist_sq(nb, fb).sqrt()
                                && bboxes_min_dist_sq(nb, ob).sqrt() - (stroke_exp as f64)
                                    >= bboxes_min_dist_sq(nb, fb).sqrt()
                        })
                    {
                        return None;
                    }
                    Some(polys_min_dist_nm(&new_polys, f))
                });

                let dist_limit = fresh_dist
                    .map(|d| (d.ceil() as i64).saturating_add(stroke_exp).max(check_margin))
                    .unwrap_or(check_margin);
                if !bboxes_within(nb, ob, dist_limit) {
                    continue;
                }

                let saved_dist = (polys_min_dist_nm(&new_polys, other_saved) - (stroke_exp as f64)).max(0.0);
                // When `fresh_dist` is available for an outranking neighbour, it already reflects
                // active custom rules (including rules narrower than the zone's own clearance), so
                // compare against `fd` rather than falsely refusing against local `req_clr`.
                let conflict = if let Some((f, fd)) = fresh_other.zip(fresh_dist) {
                    if saved_dist == 0.0 {
                        true
                    } else if saved_dist + (CLEARANCE_TOL_NM as f64) < fd {
                        let outline_to_fresh = polys_min_dist_nm(sel_outline_slice, f);
                        outline_to_fresh + (CLEARANCE_TOL_NM as f64) < fd
                            || (req_clr > 0 && saved_dist + (CLEARANCE_TOL_NM as f64) < (req_clr as f64))
                    } else {
                        false
                    }
                } else {
                    saved_dist == 0.0
                        || (req_clr > 0 && saved_dist + (CLEARANCE_TOL_NM as f64) < (req_clr as f64))
                };

                if !conflict {
                    continue;
                }

                if outranks {
                    return Err(format!(
                        "Higher-priority zone {} on {} is out of date and conflicts with the new pour. Select it too, or use Fill All Zones.",
                        other.label, layer_name
                    ));
                } else {
                    let msg = format!("{} on {} now overlaps it", other.label, layer_name);
                    if seen_warn.insert(msg.clone()) {
                        warnings.push(msg);
                    }
                }
            }
        }
    }

    if warnings.is_empty() {
        Ok(None)
    } else {
        Ok(Some(format!(
            "Filled selected zone(s). {}. Select those too, or use Fill All Zones.",
            warnings.join("; ")
        )))
    }
}

impl Fill {
    /// Collect top-level fillable zone UUIDs (original spelling) matching `selected_uuids`,
    /// excluding rule areas (`keepout`), teardrop zones, zones without a valid outline, and
    /// footprint-owned zones.
    pub fn selected_zone_uuids(
        board: &Sexpr,
        selected_uuids: &HashSet<String>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        if selected_uuids.is_empty() {
            return out;
        }
        for node in board.all("zone") {
            if node.get("keepout").is_some()
                || node.get("attr").is_some_and(|a| a.get("teardrop").is_some())
                || !zone_has_outline(node)
            {
                continue;
            }
            let uuid = node
                .get("uuid")
                .or_else(|| node.get("tstamp"))
                .map(|u| u.arg(0))
                .unwrap_or_default();
            if !uuid.is_empty() && uuid_matches_set(&uuid, selected_uuids) {
                out.push(uuid);
            }
        }
        out
    }

    /// Restrict this fill to `uuids` via `RefillBoard`'s `selected_rings: true` contract.
    pub fn with_only_zones(mut self, uuids: Vec<String>) -> Self {
        self.only_zones = Some(uuids);
        self
    }
}

/// A private copy of the board.
pub(super) struct Copy(u64);
impl Copy {
    pub(super) fn open(text: &[u8]) -> R<Self> {
        let mut h = 0;
        status("open", unsafe { api().kb_doc_open_bytes(text.as_ptr(), text.len(), &mut h) })?;
        Ok(Self(h))
    }
    pub(super) fn handle(&self) -> u64 {
        self.0
    }
    /// `room` spares a second computation when the answer fits.
    pub(super) fn ask(&self, op: &str, input: &Value, room: u64) -> R<Value> {
        self.query(op, input, room)?.ok_or_else(|| format!("Blood does not support {op}"))
    }

    fn query<T: serde::de::DeserializeOwned>(&self, op: &str, input: &Value, room: u64) -> R<Option<T>> {
        let mut unsupported = false;
        let bytes = serde_json::to_vec(input).map_err(|e| e.to_string())?;
        let reply = read(room, |p, n, r| loop {
            let code = unsafe {
                api().kb_doc_engine_dispatch(self.0, op.as_ptr(), op.len(), bytes.as_ptr(), bytes.len(), p, n, r)
            };
            unsupported = code == KB_E_NOT_FOUND;
            if code != KB_E_BUSY {
                break code;
            }
            // Another worker is reading the same copy.
            std::thread::sleep(std::time::Duration::from_micros(200));
        });
        if unsupported {
            return Ok(None);
        }
        serde_json::from_slice(&reply?).map(Some).map_err(|e| format!("Invalid Blood zone data: {e}"))
    }
}
impl Drop for Copy {
    fn drop(&mut self) {
        unsafe { api().kb_doc_close(self.0) };
    }
}

// Old engines accept an unknown "teardrops" request field and return ordinary
// pours. Installing those would silently leave missing or obsolete copper.
const NEED_DROPS: &str = "Update the Blood engine to rebuild teardrops. No zones were changed";

impl Fill {
    // Only for older libraries. Match pcbnew.teardrops.in_use, including the
    // project-only settings for track ends and T-junctions.
    fn needs_teardrops(&self) -> R<bool> {
        let tracks = self.project.as_deref().and_then(|s| serde_json::from_str(s).ok()).is_some_and(|p| {
            [teardrops::TRACK, teardrops::JUNCTION].iter().any(|&i| teardrops::Style::of_project(&p, i).on)
        });
        let text = String::from_utf8_lossy(&self.text);
        if !tracks && !text.match_indices("teardrop").any(|(i, _)| !text[..i].ends_with("legacy_")) {
            return Ok(false);
        }
        let board = sexpr::parse(&text).map_err(|_| "Cannot check the board for teardrops")?;
        let flag = |n: &Sexpr, key: &str| n.get(key).is_some_and(|f| f.arg(0) != "no")
            || n.items().iter().skip(1).any(|a| a.items().is_empty() && a.text() == key);
        if board.get("general").is_some_and(|g| flag(g, "legacy_teardrops")) {
            return Ok(false);
        }
        if board.all("zone").any(|z| z.get("attr").is_some_and(|a| a.get("teardrop").is_some())) {
            return Ok(board.get("version").and_then(|v| v.num(0)).unwrap_or(0.) >= 20230517.);
        }
        let enabled = |n: &Sexpr| n.get("teardrops").is_some_and(|t| flag(t, "enabled"));
        let sites = tracks || board.all("via").any(enabled)
            || board.all("footprint").chain(board.all("module")).any(|f| f.all("pad").any(enabled));
        Ok(sites)
    }

    pub fn run(self) -> R<Filled> {
        library()?;
        let scoped = self.only_zones.is_some();
        let supported = sections::section_id("teardrops").is_ok();
        if !scoped && !supported && self.needs_teardrops()? {
            return Err(NEED_DROPS.into());
        }
        if let Some(filled) = self.parallel()? {
            return Ok(filled);
        }
        if scoped {
            return Err(NEED_SELECTED_FILL.into());
        }
        if supported && self.needs_teardrops()? {
            return Err(NEED_DROPS.into());
        }
        self.legacy()
    }

    fn parallel(&self) -> R<Option<Filled>> {
        let copy = Copy::open(&self.text)?;
        let mut info = kicad_ffi_Info::default();
        status("info", waited(|| unsafe { api().kb_doc_info(copy.0, &mut info) }))?;
        let input = match &self.only_zones {
            Some(uuids) => json!({
                "base_seq": info.revision,
                "project": self.project.as_deref().unwrap_or_default(),
                "dru": self.dru.as_deref().unwrap_or_default(),
                "uuids": uuids,
                "teardrops": false,
                "selected_rings": true,
            }),
            None => json!({
                "base_seq": info.revision,
                "project": self.project.as_deref().unwrap_or_default(),
                "dru": self.dru.as_deref().unwrap_or_default(),
                "teardrops": true,
            }),
        };
        let Some(reply) = copy.query::<BoardFill>("RefillBoard", &input, 8 << 20)? else {
            return Ok(None);
        };
        if reply.base_seq != info.revision {
            return Err(STALE.into());
        }
        self.collect_board(reply).map(Some)
    }

    fn collect_board(&self, reply: BoardFill) -> R<Filled> {
        if let Some(only) = &self.only_zones {
            if !reply.selected_rings {
                return Err(NEED_SELECTED_FILL.into());
            }
            if reply.drops.is_some() {
                return Err("Engine returned unexpected teardrop updates for a selected-zone fill.".into());
            }
            let only_set: HashSet<String> = only.iter().cloned().collect();
            for rep in &reply.replacements {
                if !uuid_matches_set(&rep.uuid, &only_set) {
                    return Err(format!(
                        "Engine returned unrequested zone {} for a selected-zone fill.",
                        rep.uuid
                    ));
                }
            }
        }
        let mut zones = BTreeMap::<String, BTreeMap<usize, Pour>>::new();
        for Replacement { uuid, layer, pours } in reply.replacements {
            let i = self.layers.iter().position(|l| *l == layer)
                .ok_or_else(|| format!("Unknown zone layer {layer}"))?;
            if uuid_words(&uuid).is_none() || pours.iter().any(|p| p.points.len() < 3) {
                return Err(format!("Invalid zone geometry for {uuid} on {layer}"));
            }
            // RefillBoard has already fractured the polygons, including hole bridges.
            if zones.entry(uuid.clone()).or_default().insert(i, pours).is_some() {
                return Err(format!("Repeated fill for {uuid} on {layer}"));
            }
        }
        if zones.is_empty() && reply.drops.is_none() {
            return Err(if self.only_zones.is_some() {
                "Selected zone(s) could not be filled.".into()
            } else {
                "The board has no zones".into()
            });
        }
        let warning = if let Some(only) = &self.only_zones {
            let board_text = decode_snapshot(self.text.clone())?;
            let board = sexpr::parse(&board_text).map_err(|e| e.to_string())?;
            check_selected_fill_conflicts(
                &board,
                &self.layers[..self.copper],
                &self.layers,
                only,
                &zones,
                &reply.neighbours,
            )?
        } else {
            None
        };
        let mut rings = HashMap::new();
        for Ring { uuid, layers } in reply.rings {
            let id = uuid_words(&uuid).ok_or_else(|| format!("Invalid UUID {uuid} for the rings of a pad or via"))?;
            if let Some(odd) = layers.iter().find(|l| !self.layers[..self.copper].contains(l)) {
                return Err(format!("Unknown layer {odd} for the rings of {uuid}"));
            }
            rings.insert(id, layers);
        }
        Ok(Filled { revision: self.revision, zones, layers: self.layers.clone(), drops: reply.drops, rings, ruled: reply.rules, warning })
    }

    /// Older libraries only expose per-zone rings.
    fn legacy(self) -> R<Filled> {
        let text = &self.text;
        let copies = std::thread::scope(|s| {
            let all: Vec<_> = self
                .layers[..self.copper]
                .iter()
                .map(|layer| {
                    s.spawn(move || -> R<(Copy, u64, Vec<String>)> {
                        let copy = Copy::open(text)?;
                        let mut info = kicad_ffi_Info::default();
                        status("info", waited(|| unsafe { api().kb_doc_info(copy.0, &mut info) }))?;
                        let rows = copy.ask("QueryNetPoursAndIslands", &json!({ "layer": layer }), 1 << 20)?;
                        let zones = rows.as_array().into_iter().flatten();
                        let zones = zones.filter(|r| r["keepout"] != true);
                        Ok((copy, info.revision, zones.filter_map(|r| Some(r["uuid"].as_str()?.to_owned())).collect()))
                    })
                })
                .collect();
            all.into_iter().map(|t| t.join().map_err(|_| "Filling failed unexpectedly".to_string())?).collect::<R<Vec<_>>>()
        })?;
        let jobs: Vec<(usize, &str)> =
            copies.iter().enumerate().flat_map(|(l, c)| c.2.iter().map(move |z| (l, z.as_str()))).collect();
        if jobs.is_empty() {
            return Err("The board has no zones".into());
        }
        let next = AtomicUsize::new(0);
        let ruled = AtomicBool::new(self.project.is_some());
        let zones = Mutex::new(BTreeMap::<String, BTreeMap<usize, Pour>>::new());
        // Leave the person's machine some room.
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 12).min(jobs.len());
        std::thread::scope(|s| {
            let all: Vec<_> = (0..workers)
                .map(|_| {
                    s.spawn(|| -> R<()> {
                        while let Some(&(l, zone)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                            let (copy, revision, _) = &copies[l];
                            let mut request = json!({ "base_seq": revision, "layer": self.layers[l], "uuids": [zone] });
                            if let Some(project) = &self.project {
                                request["project"] = json!(project);
                            }
                            if let Some(dru) = &self.dru {
                                request["dru"] = json!(dru);
                            }
                            let reply = copy.ask("RefillZones", &request, 8 << 20).map_err(|e| {
                                next.store(jobs.len(), Ordering::Relaxed);
                                format!("{} on {}: {e}", zone, self.layers[l])
                            })?;
                            if reply["rules"] != true {
                                ruled.store(false, Ordering::Relaxed);
                            }
                            let rings: Vec<Vec<[i64; 2]>> = reply["rings"][0]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|r| r.as_array().into_iter().flatten().filter_map(|p| Some([p["x"].as_i64()?, p["y"].as_i64()?])).collect())
                                .collect();
                            let pour = fracture(rings).into_iter().map(|ring| Contour {
                                points: ring.into_iter().map(|[x, y]| PointNm { x, y }).collect(),
                                island: false,
                            }).collect();
                            zones.lock().unwrap().entry(zone.to_owned()).or_default().insert(l, pour);
                        }
                        Ok(())
                    })
                })
                .collect();
            all.into_iter().try_for_each(|t| t.join().map_err(|_| "Filling failed unexpectedly".to_string())?)
        })?;
        Ok(Filled { revision: self.revision, zones: zones.into_inner().unwrap(), layers: self.layers, drops: None, rings: HashMap::new(), ruled: ruled.into_inner(), warning: None })
    }
}

// KiCad changed the meaning of polygon edges before it stopped numbering nets.
pub(super) const UNSTROKED_SINCE: i64 = 20250210;
pub(super) const NAMED_NETS_SINCE: i64 = 20251028;

fn before_outline(n: &mut Sexpr, child: Sexpr) {
    let at = n.items().iter().position(|c| matches!(c.key(), "fill" | "polygon" | "filled_polygon"))
        .unwrap_or(n.items().len());
    n.items_mut().insert(at, child);
}

pub(super) fn unstroked(n: &mut Sexpr) {
    let marker = list("filled_areas_thickness", [atom("no")]);
    if n.get("filled_areas_thickness").is_some() {
        n.set(marker);
    } else {
        before_outline(n, marker);
    }
}

fn mark_filled(n: &mut Sexpr) {
    if let Some(fill) = n.get_mut("fill") {
        let fields = fill.items_mut();
        fields.retain(|c| !matches!(c.text().as_str(), "yes" | "no"));
        fields.insert(1, atom("yes"));
    } else {
        before_outline(n, list("fill", [atom("yes")]));
    }
}

fn zone_flags(n: &mut Sexpr, version: i64) {
    let poured = n.get("filled_polygon").is_some() || n.get("fill_segments").is_some();
    if poured {
        mark_filled(n);
    } else if version < UNSTROKED_SINCE {
        // Only empty outlines can change convention without recomputing the copper.
        unstroked(n);
    }
}

/// Gives the pads or the via in `n` their layers. As the engine writes them into a file, those
/// that keep all their copper get no list.
fn put_rings(n: &mut Sexpr, rings: &HashMap<(u64, u64), Vec<String>>) {
    const KEY: &str = "zone_layer_connections";
    if n.key() == "footprint" || n.key() == "module" {
        n.items_mut().iter_mut().filter(|c| c.key() == "pad").for_each(|p| put_rings(p, rings));
        return;
    }
    let Some(layers) = identity(n).and_then(|i| rings.get(&uuid_words(&i.arg(0))?)) else { return };
    if n.get(KEY).is_some() || n.flag("remove_unused_layers") || n.flag("start_end_only") {
        let order: &[&str] = if n.key() == "pad" { &pads::ORDER } else { &padstack::VIA };
        pads::put(n, order, KEY, Some(list(KEY, layers.iter().map(|l| quote(l)))));
    }
}

impl Doc {
    pub(super) fn prepare_zones(&mut self, items: &mut [Sexpr]) -> R<()> {
        let version = self.file_version()?;
        let mut codes = None;
        for n in items.iter_mut().filter(|n| n.key() == "zone") {
            zone_flags(n, version);
            if version >= NAMED_NETS_SINCE || n.get("net").is_some_and(|net| net.num(0).is_some()) {
                continue;
            }
            let name = n.get("net").map(|net| net.arg(0)).unwrap_or_default();
            let code = if name.is_empty() {
                0
            } else {
                if codes.is_none() {
                    let board = sexpr::parse(&decode_snapshot(self.render()?)?).map_err(|e| e.to_string())?;
                    codes = Some(board.all("net").filter_map(|net| Some((net.arg(1), net.arg(0).parse::<u32>().ok()?)))
                        .collect::<BTreeMap<_, _>>());
                }
                *codes.as_ref().unwrap().get(&name).ok_or_else(|| format!("No net {name} on this board"))?
            };
            n.items_mut().retain(|c| !matches!(c.key(), "net" | "net_name"));
            n.items_mut().insert(1, list("net", [atom(&code.to_string())]));
            n.items_mut().insert(2, list("net_name", [quote(&name)]));
        }
        Ok(())
    }

    pub(super) fn start_fill(&mut self) -> R<Fill> {
        if self.kind != KB_DOC_BOARD {
            return Err("Only a board has zones".into());
        }
        let of = |copper: bool| self.layers.iter().filter(move |l| l.copper == copper).map(|l| l.name.clone());
        let (copper, layers) = (of(true).count(), of(true).chain(of(false)).collect());
        Ok(Fill { text: self.render()?, layers, copper, revision: self.rev, project: None, dru: None, only_zones: None })
    }
    pub(super) fn install_fill(&mut self, actor: &str, filled: &Filled) -> R<Vec<u64>> {
        if filled.revision != self.rev {
            return Err(STALE.into());
        }
        let legacy = self.file_version()? < UNSTROKED_SINCE;
        let mut batch = Batch::default();
        for (uuid, layers) in &filled.zones {
            // A footprint's own zone is stored with the footprint.
            let Some(t) = uuid_words(uuid).and_then(|k| self.stable.get(&k)).and_then(|id| self.index.get(id)) else {
                continue;
            };
            let old = self.expression(self.items[*t])?;
            if old.key() != "zone" {
                continue;
            }
            let mut n = old.clone();
            n.items_mut().retain(|c| !matches!(c.key(), "filled_polygon" | "fill_segments"));
            if legacy {
                unstroked(&mut n);
            }
            mark_filled(&mut n);
            // The outline comes first, then the copper, then any custom properties.
            let at = n.items().iter().rposition(|c| c.key() == "polygon").map_or(n.items().len(), |i| i + 1);
            let copper = layers.iter().flat_map(|(l, pour)| pour.iter().map(move |ring| (l, ring))).map(|(l, ring)| {
                let points = ring.points.iter().map(|p| list("xy", [num(mm(p.x)), num(mm(p.y))]));
                let mut fields = vec![list("layer", [quote(&filled.layers[*l])])];
                if ring.island {
                    fields.push(list("island", [atom("yes")]));
                }
                fields.push(list("pts", points));
                list("filled_polygon", fields)
            });
            n.items_mut().splice(at..at, copper.collect::<Vec<Sexpr>>());
            if n != old {
                batch.put.push(n);
            }
        }
        if !filled.rings.is_empty() {
            // A pad is written with its footprint, and that once.
            let mut owners = std::collections::BTreeSet::new();
            for (i, t) in self.items.iter().enumerate().filter(|(_, t)| filled.rings.contains_key(&(t.uuid_hi, t.uuid_lo))) {
                match t.kind {
                    KB_ITEM_VIA => owners.insert(i),
                    KB_ITEM_PAD if t.parent != KB_NONE => owners.insert(t.parent as usize),
                    _ => false,
                };
            }
            for i in owners {
                let old = self.expression(self.items[i])?;
                let mut n = old.clone();
                put_rings(&mut n, &filled.rings);
                if n != old {
                    batch.put.push(n);
                }
            }
        }
        let mut keys = batch.put.iter().map(|n| identity(n).and_then(|i| uuid_words(&i.arg(0))).ok_or("The item has no UUID")).collect::<Result<Vec<_>, _>>()?;
        if let Some(drops) = &filled.drops {
            self.put_drops(drops, &mut batch, &mut keys)?;
        }
        if batch.put.is_empty() && batch.gone.is_empty() {
            return Ok(vec![]);
        }
        self.commit_keyed(actor, "Fill zones", batch, keys, sections::board_item)
    }
}

impl Document {
    /// Pour the zones away from the document: `run` the result on another thread, then `finish_fill`.
    pub fn start_fill(&mut self) -> Result<Fill, String> {
        let _turn = self.turn()?;
        let mut fill = self.engine.start_fill()?;
        let beside = |e| std::fs::read_to_string(self.path.with_extension(e)).ok();
        (fill.project, fill.dru) = (beside("kicad_pro"), beside("kicad_dru"));
        Ok(fill)
    }
    pub fn finish_fill(&mut self, actor: Option<&str>, filled: Filled) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        let who = Actor::from_optional(actor)?;
        steps::together(|| {
            let made = self.mutate(who, Step::Edit, |engine, id| engine.install_fill(id, &filled))?;
            self.stitch_poured(who, &filled.poured())?;
            self.pour_around(who)?;
            Ok(made)
        })
    }
    /// The same, but for the zones of other nets that new stitching vias went into: `take_repour` has them, to be poured
    /// away from the document too and put in with `finish_around`.
    pub fn finish_fill_first(&mut self, actor: Option<&str>, filled: Filled) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        let who = Actor::from_optional(actor)?;
        steps::together(|| {
            let made = self.mutate(who, Step::Edit, |engine, id| engine.install_fill(id, &filled))?;
            self.stitch_poured(who, &filled.poured())?;
            Ok(made)
        })
    }
    pub fn finish_around(&mut self, actor: Option<&str>, filled: Filled) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::from_optional(actor)?, Step::Edit, |engine, id| engine.install_fill(id, &filled))
    }
}

#[test]
fn board_fill_groups_layers_but_rejects_duplicate_layer() {
    let fill = Fill {
        text: vec![], layers: vec!["F.Cu".into(), "B.Cu".into()],
        copper: 1, revision: 42, project: None, dru: None, only_zones: None,
    };
    let reply = |second: &str| {
        let row = |layer: &str| json!({
            "uuid": "00000000-0000-4000-8000-000000000001", "layer": layer,
            "pours": [{"points": [{"x":1,"y":2},{"x":0,"y":0},{"x":3,"y":1}], "island":true}]
        });
        serde_json::from_value(json!({
            "base_seq":0, "rules":true, "replacements":[row("B.Cu"), row(second)]
        })).unwrap()
    };
    let done = fill.collect_board(reply("F.Cu")).unwrap();
    assert_eq!(done.revision, 42);
    assert_eq!(done.zones.len(), 1);
    let layers = done.zones.values().next().unwrap();
    assert_eq!(layers.len(), 2);
    assert!(layers[&1][0].island);
    assert!(fill.collect_board(reply("B.Cu")).is_err());
    assert!(fill.collect_board(reply("In1.Cu")).is_err());
}

#[test]
fn rings_go_to_the_pads_and_vias_they_are_for() {
    let id = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let fill = Fill { text: vec![], layers: ["F.Cu", "In1.Cu", "B.Cu", "F.SilkS"].map(String::from).to_vec(), copper: 3, revision: 1, project: None, dru: None, only_zones: None };
    let reply = |rings: Value| serde_json::from_value::<BoardFill>(json!({"base_seq":0, "rules":true, "replacements":[], "drops":[], "rings":rings})).unwrap();
    let rows = json!([{"uuid":id(1), "layers":["In1.Cu"]}, {"uuid":id(2), "layers":[]}, {"uuid":id(4), "layers":["In1.Cu"]}]);
    let rings = fill.collect_board(reply(rows)).unwrap().rings;
    assert!(fill.collect_board(reply(json!([{"uuid":id(1), "layers":["In7.Cu"]}]))).is_err());
    // A zone can lie on silkscreen, a ring cannot.
    assert!(fill.collect_board(reply(json!([{"uuid":id(1), "layers":["F.SilkS"]}]))).is_err());
    let silk = json!({"base_seq":0, "rules":true, "replacements":[{"uuid":id(5), "layer":"F.SilkS", "pours":[]}], "rings":[]});
    assert_eq!(fill.collect_board(serde_json::from_value(silk).unwrap()).unwrap().zones[&id(5)].keys().collect::<Vec<_>>(), [&3]);
    assert!(fill.collect_board(reply(json!([{"uuid":"x", "layers":[]}]))).is_err());
    let after = |text: String| {
        let mut n = sexpr::parse(&text).unwrap();
        put_rings(&mut n, &rings);
        n.compact()
    };
    let via = |n: u32, own: &str| format!("(via (at 1 1) (size 1) (drill 0.5) (layers \"F.Cu\" \"B.Cu\"){own} (net \"A\") (uuid \"{}\"))", id(n));
    let less = " (remove_unused_layers yes) (keep_end_layers yes) (free yes)";
    assert_eq!(after(via(1, less)), via(1, &format!("{less} (zone_layer_connections \"In1.Cu\")")));
    // An empty list clears it, and what is not named stays.
    let kept = format!("{less} (zone_layer_connections \"In1.Cu\")");
    assert_eq!(after(via(2, &kept)), via(2, &format!("{less} (zone_layer_connections)")));
    assert_eq!(after(via(3, &kept)), via(3, &kept));
    assert_eq!(after(via(4, "")), via(4, ""));
    let pads = |a: &str, b: &str| {
        let pad = |n: u32, own: &str| format!("(pad \"{n}\" thru_hole circle (at 0 0) (size 2 2) (drill 1) (layers \"*.Cu\") (remove_unused_layers yes) (keep_end_layers no){own} (net \"A\") (uuid \"{}\"))", id(n));
        format!("(footprint \"F\" (uuid \"{}\") {} {})", id(9), pad(1, a), pad(3, b))
    };
    assert_eq!(after(pads(" (zone_layer_connections)", " (zone_layer_connections \"B.Cu\")")), pads(" (zone_layer_connections \"In1.Cu\")", " (zone_layer_connections \"B.Cu\")"));
}

/// A refill gives the lists that the engine works out, along with the copper, and in one step.
#[test]
#[ignore = "KB_TEST_BOARD with zones and with vias or pads without their unused layers"]
fn rings_and_pours_share_one_undo_step() {
    let mut doc = Document::open(&std::path::PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let fill = doc.start_fill().unwrap().run().unwrap();
    let rings = fill.rings.clone();
    assert!(!rings.is_empty(), "the engine says nothing of rings");
    doc.finish_fill(None, fill).unwrap();
    let text = doc.text().unwrap();
    let board = sexpr::parse(&text).unwrap();
    let all: Vec<_> = board.all("via").chain(board.all("footprint").flat_map(|f| f.all("pad"))).collect();
    let mut seen = 0;
    for n in &all {
        if let Some(layers) = identity(n).and_then(|i| rings.get(&uuid_words(&i.arg(0))?)) {
            let own: Vec<String> = n.get("zone_layer_connections").expect("a list").items()[1..].iter().map(Sexpr::text).collect();
            assert_eq!(&own, layers);
            seen += 1;
        }
    }
    eprintln!("{seen} pads and vias, {} with rings", rings.values().filter(|l| !l.is_empty()).count());
    if let Some(out) = std::env::var_os("KICAD_TEST_OUT") {
        std::fs::write(out, &text).unwrap();
    }
    assert!(seen >= rings.len());
    doc.undo().unwrap();
    assert!(before == doc.text().unwrap());
}

#[test]
#[ignore = "real Blood library and KB_TEST_BOARD with zones"]
fn refill_board_undo() {
    let path = std::path::PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap());
    let mut doc = Document::open(&path).unwrap();
    let before = doc.text().unwrap();
    let start = std::time::Instant::now();
    let fill = doc.start_fill().unwrap();
    let result = fill.parallel().unwrap().expect("RefillBoard support");
    eprintln!("{} zones, {} layers in {:?}", result.zones.len(),
        result.zones.values().map(|layers| layers.len()).sum::<usize>(), start.elapsed());
    assert_eq!(result.ruled, fill.project.is_some() || fill.dru.is_some());
    assert!(!doc.finish_fill(None, result).unwrap().is_empty());
    eprintln!("including install {:?}", start.elapsed());
    doc.undo().unwrap();
    assert!(before == doc.text().unwrap());
}

#[test]
fn zone_edge_convention_survives_edits_until_refill() {
    for flag in ["", "(fill no (thermal_gap 0.3))", "(fill (thermal_gap 0.3))", "(fill yes)"] {
        let mut zone = sexpr::parse(&format!("(zone {flag} (polygon) (filled_polygon))")).unwrap();
        zone_flags(&mut zone, 20241229);
        assert!(zone.get("filled_areas_thickness").is_none());
        assert_eq!(zone.get("fill").unwrap().arg(0), "yes");
        assert_eq!(zone.get("fill").unwrap().arg(1), "");
        assert_eq!(zone.get("fill").unwrap().get("thermal_gap").is_some(), flag.contains("thermal_gap"));
        let once = zone.clone();
        zone_flags(&mut zone, 20241229);
        assert_eq!(zone, once);
    }
    let mut zone = sexpr::parse("(zone (fill (thermal_gap 0.3)) (polygon))").unwrap();
    zone_flags(&mut zone, 20250210);
    assert!(zone.get("filled_areas_thickness").is_none());
    zone_flags(&mut zone, 20250209);
    assert_eq!(zone.get("filled_areas_thickness").unwrap().arg(0), "no");
    assert_eq!(zone.get("fill").unwrap().arg(0), "");
}

#[test]
fn older_fill_engines_must_not_silently_skip_generated_copper() {
    let needs = |version: u32, items: &str, target: &str| Fill {
        text: format!("(kicad_pcb (version {version}) {items})").into_bytes(),
        layers: vec![], copper: 1, revision: 0, dru: None, only_zones: None,
        project: Some(json!({"board":{"design_settings":{"teardrop_parameters":[
            {"td_target_name":target,"td_enabled":true}
        ]}}}).to_string()),
    }.needs_teardrops().unwrap();
    let zone = "(zone (attr (teardrop (type padvia))))";
    assert!(needs(20250101, zone, ""));
    assert!(!needs(20230101, zone, ""));
    assert!(!needs(20250101, "(general (legacy_teardrops yes))", "td_track_end"));
    assert!(needs(20250101, "(via (teardrops (enabled yes)))", ""));
    assert!(needs(20250101, "(footprint F (pad 1 (teardrops (enabled))))", ""));
    assert!(!needs(20250101, "(via (teardrops (enabled no)))", "td_round_shape"));
    assert!(needs(20250101, "", "td_track_end"));
    assert!(needs(20250101, "", "td_t_junction"));
}

#[test]
#[ignore = "KB_TEST_BOARD with ordinary pours and no enabled teardrops, e.g. interf_u"]
fn refill_requires_teardrop_support_only_when_in_use() {
    let mut doc = Document::open(&std::path::PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap())).unwrap();
    let before = doc.text().unwrap();
    let ordinary = doc.start_fill().unwrap().run().unwrap();
    assert!(!ordinary.zones.is_empty());
    let mut fill = doc.start_fill().unwrap();
    fill.project = Some(json!({"board":{"design_settings":{"teardrop_parameters":[
        {"td_target_name":"td_track_end","td_enabled":true}
    ]}}}).to_string());
    if sections::section_id("teardrops").is_ok() {
        assert!(fill.run().unwrap().drops.is_some());
    } else {
        // This same library would otherwise report a successful pour.
        assert!(fill.parallel().unwrap().unwrap().drops.is_none());
        assert_eq!(fill.run().err().as_deref(), Some(NEED_DROPS));
    }
    assert!(before == doc.text().unwrap());
}

#[test]
#[ignore = "KB_TEST_BOARD with connected pads and vias (interf_u) and a teardrop-capable engine"]
fn generated_teardrops_and_pours_share_one_undo_step() {
    use super::teardrops::{Change, Style};
    let path = std::path::PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap());
    let mut doc = Document::open(&path).unwrap();
    let original = doc.text().unwrap();
    let sites = doc.drop_sites().unwrap().into_iter().map(|s| (s.id, s.pad)).collect();
    // Use a non-default length so boards already carrying standard drops change too.
    let style = Style { length: 0.45, ..Style::default() };
    doc.apply(&Edit::Teardrops { sites, change: Change::Usual(Box::new([style; 2])) }).unwrap();
    let enabled = doc.text().unwrap();
    assert!(enabled != original);

    let fill = doc.start_fill().unwrap().run().unwrap();
    let count = fill.drops.as_ref().expect("generated teardrops").len();
    assert!(count > 0 && !fill.zones.is_empty());
    doc.finish_fill(None, fill).unwrap();
    let filled = doc.text().unwrap();
    let board = sexpr::parse(&filled).unwrap();
    let drops: Vec<_> = board.all("zone").filter(|z| z.get("attr").is_some_and(|a| a.get("teardrop").is_some())).collect();
    assert_eq!(drops.len(), count);
    assert!(drops.iter().any(|z|
        z.get("layer").is_some_and(|l| l.arg(0).ends_with(".Cu"))
        && z.get("filled_polygon").is_some()));
    eprintln!("{count} generated teardrop zones");
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == enabled);
    doc.redo().unwrap();
    assert!(doc.text().unwrap() == filled);
    doc.undo().unwrap();
    doc.undo().unwrap();
    assert!(doc.text().unwrap() == original);
}

#[test]
fn selected_zone_fill_contract_refuses_old_engine_missing_layer_and_higher_conflict_and_warns_lower() {
    let u_low = "00000000-0000-4000-8000-000000000001";
    let u_high = "00000000-0000-4000-8000-000000000002";
    let u_far = "00000000-0000-4000-8000-000000000003";
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
        format!("(pts (xy {x0} {y0}) (xy {x1} {y0}) (xy {x1} {y1}) (xy {x0} {y1}))")
    };
    let rect_json = |x0: i64, y0: i64, x1: i64, y1: i64| {
        json!([{"points": [
            {"x": x0, "y": y0}, {"x": x1, "y": y0}, {"x": x1, "y": y1}, {"x": x0, "y": y1}
        ]}])
    };

    // 1. Old engine (selected_rings: false) is refused.
    let board_text = format!(
        r#"(kicad_pcb
            (zone (net 1) (net_name "GND") (layers "F.Cu" "B.Cu") (uuid "{u_low}") (priority 0)
                (connect_pads (clearance 0.2))
                (polygon {})
                (filled_polygon (layer "F.Cu") {})
            )
            (zone (net 2) (net_name "3V3") (layer "F.Cu") (uuid "{u_high}") (priority 1)
                (connect_pads (clearance 0.2))
                (polygon {})
                (filled_polygon (layer "F.Cu") {})
            )
            (zone (net 3) (net_name "5V") (layer "F.Cu") (uuid "{u_far}") (priority 2)
                (connect_pads (clearance 0.2))
                (polygon {})
                (filled_polygon (layer "F.Cu") {})
            )
        )"#,
        rect(0.0, 0.0, 20.0, 20.0),
        rect(0.0, 0.0, 20.0, 20.0),
        rect(5.0, 5.0, 15.0, 15.0),
        rect(5.0, 5.0, 15.0, 15.0),
        rect(80.0, 80.0, 90.0, 90.0),
        rect(80.0, 80.0, 90.0, 90.0),
    );
    let make_fill = |uuids: Vec<&str>| Fill {
        text: board_text.as_bytes().to_vec(),
        layers: vec!["F.Cu".into(), "B.Cu".into()],
        copper: 2,
        revision: 1,
        project: None,
        dru: None,
        only_zones: Some(uuids.into_iter().map(String::from).collect()),
    };

    let old_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": false,
        "replacements": [{"uuid": u_high, "layer": "F.Cu", "pours": rect_json(5_000_000, 5_000_000, 15_000_000, 15_000_000)}]
    })).unwrap();
    assert_eq!(make_fill(vec![u_high]).collect_board(old_reply).err().as_deref(), Some(NEED_SELECTED_FILL));

    // 2. Missing requested copper layer (B.Cu omitted for F.Cu+B.Cu zone) is refused.
    let partial_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_low, "layer": "F.Cu", "pours": rect_json(0, 0, 2_000_000, 2_000_000)}]
    })).unwrap();
    let err = make_fill(vec![u_low]).collect_board(partial_reply).err().unwrap();
    assert!(err.contains("B.Cu"), "expected missing B.Cu error, got: {err}");

    // 3. Filling higher-priority 3V3 inside already-filled lower-priority GND succeeds with warning
    // naming GND on F.Cu, and far-away stale 5V zone does NOT block it.
    let ok_warn_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_high, "layer": "F.Cu", "pours": rect_json(5_000_000, 5_000_000, 15_000_000, 15_000_000)}],
        "neighbours": [{"uuid": u_far, "layer": "F.Cu", "pours": rect_json(81_000_000, 81_000_000, 89_000_000, 89_000_000)}]
    })).unwrap();
    let done = make_fill(vec![u_high]).collect_board(ok_warn_reply).unwrap();
    let warn = done.warning.expect("expected overlap warning for GND");
    assert!(warn.contains("GND") && warn.contains("F.Cu"), "unexpected warning: {warn}");

    // 4. Filling lower-priority GND when its new pour violates clearance to saved higher-priority
    // 3V3 copper is refused.
    let conflict_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [
            {"uuid": u_low, "layer": "F.Cu", "pours": rect_json(0, 0, 6_000_000, 20_000_000)},
            {"uuid": u_low, "layer": "B.Cu", "pours": []}
        ],
        "neighbours": [{"uuid": u_high, "layer": "F.Cu", "pours": rect_json(7_000_000, 5_000_000, 15_000_000, 15_000_000)}]
    })).unwrap();
    let err = make_fill(vec![u_low]).collect_board(conflict_reply).err().unwrap();
    assert!(err.contains("3V3") && err.contains("Select it too"), "unexpected error: {err}");

    // 5. Equal-priority different-net tie-breaker: larger UUID wins (refuses when selecting smaller
    // UUID, fills + warns when selecting larger UUID).
    let eq_board = format!(
        r#"(kicad_pcb
            (zone (net 1) (net_name "NET_A") (layer "F.Cu") (uuid "{u_low}") (priority 1)
                (connect_pads (clearance 0.2))
                (polygon {})
                (filled_polygon (layer "F.Cu") {})
            )
            (zone (net 2) (net_name "NET_B") (layer "F.Cu") (uuid "{u_high}") (priority 1)
                (connect_pads (clearance 0.2))
                (polygon {})
                (filled_polygon (layer "F.Cu") {})
            )
        )"#,
        rect(0.0, 0.0, 10.0, 10.0),
        rect(0.0, 0.0, 10.0, 10.0),
        rect(4.0, 0.0, 14.0, 10.0),
        rect(4.0, 0.0, 14.0, 10.0),
    );
    let eq_fill = |u: &str| Fill {
        text: eq_board.as_bytes().to_vec(),
        layers: vec!["F.Cu".into()],
        copper: 1,
        revision: 1,
        project: None,
        dru: None,
        only_zones: Some(vec![u.into()]),
    };
    let eq_small_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_low, "layer": "F.Cu", "pours": rect_json(0, 0, 5_000_000, 10_000_000)}]
    })).unwrap();
    assert!(eq_fill(u_low).collect_board(eq_small_reply).is_err());

    let eq_large_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_high, "layer": "F.Cu", "pours": rect_json(4_000_000, 0, 14_000_000, 10_000_000)}]
    })).unwrap();
    let eq_done = eq_fill(u_high).collect_board(eq_large_reply).unwrap();
    assert!(eq_done.warning.as_deref().is_some_and(|w| w.contains("NET_A")));

    // 6. Same-net higher-priority unfilled zone inside selected plane fills and warns.
    let same_net_board = format!(
        r#"(kicad_pcb
            (zone (net 1) (net_name "GND") (layer "F.Cu") (uuid "{u_low}") (priority 0)
                (polygon {})
            )
            (zone (net 1) (net_name "GND") (layer "F.Cu") (uuid "{u_high}") (priority 1)
                (polygon {})
            )
        )"#,
        rect(0.0, 0.0, 20.0, 20.0),
        rect(5.0, 5.0, 10.0, 10.0),
    );
    let sn_fill = Fill {
        text: same_net_board.as_bytes().to_vec(),
        layers: vec!["F.Cu".into()],
        copper: 1,
        revision: 1,
        project: None,
        dru: None,
        only_zones: Some(vec![u_low.into()]),
    };
    let sn_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_low, "layer": "F.Cu", "pours": rect_json(0, 0, 4_000_000, 20_000_000)}],
        "neighbours": [{"uuid": u_high, "layer": "F.Cu", "pours": rect_json(5_000_000, 5_000_000, 10_000_000, 10_000_000)}]
    })).unwrap();
    let sn_done = sn_fill.collect_board(sn_reply).unwrap();
    assert!(sn_done.warning.as_deref().is_some_and(|w| w.contains("isn't filled")));

    // 7. Same-net higher-priority zone saved at x=2..3, now pouring at x=2..8 inside selected
    // GND plane -> warns; when saved already covers x=2..8 -> no warning.
    let same_net_moved_board = format!(
        r#"(kicad_pcb
            (zone (net 1) (net_name "GND") (layer "F.Cu") (uuid "{u_low}") (priority 0)
                (polygon {})
            )
            (zone (net 1) (net_name "GND") (layer "F.Cu") (uuid "{u_high}") (priority 1)
                (polygon {})
                (filled_polygon (layer "F.Cu") {})
            )
        )"#,
        rect(0.0, 0.0, 20.0, 20.0),
        rect(2.0, 2.0, 8.0, 8.0),
        rect(2.0, 2.0, 3.0, 8.0),
    );
    let sn_moved_fill = Fill {
        text: same_net_moved_board.as_bytes().to_vec(),
        layers: vec!["F.Cu".into()],
        copper: 1,
        revision: 1,
        project: None,
        dru: None,
        only_zones: Some(vec![u_low.into()]),
    };
    let sn_moved_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_low, "layer": "F.Cu", "pours": rect_json(0, 0, 2_000_000, 20_000_000)}],
        "neighbours": [{"uuid": u_high, "layer": "F.Cu", "pours": rect_json(2_000_000, 2_000_000, 8_000_000, 8_000_000)}]
    })).unwrap();
    let sn_moved_done = sn_moved_fill.collect_board(sn_moved_reply).unwrap();
    assert!(sn_moved_done.warning.as_deref().is_some_and(|w| w.contains("out of date")));

    // Matching saved coverage stays quiet.
    let same_net_fresh_board = format!(
        r#"(kicad_pcb
            (zone (net 1) (net_name "GND") (layer "F.Cu") (uuid "{u_low}") (priority 0)
                (polygon {})
            )
            (zone (net 1) (net_name "GND") (layer "F.Cu") (uuid "{u_high}") (priority 1)
                (polygon {})
                (filled_polygon (layer "F.Cu") {})
            )
        )"#,
        rect(0.0, 0.0, 20.0, 20.0),
        rect(2.0, 2.0, 8.0, 8.0),
        rect(2.0, 2.0, 8.0, 8.0),
    );
    let sn_fresh_fill = Fill {
        text: same_net_fresh_board.as_bytes().to_vec(),
        layers: vec!["F.Cu".into()],
        copper: 1,
        revision: 1,
        project: None,
        dru: None,
        only_zones: Some(vec![u_low.into()]),
    };
    let sn_fresh_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_low, "layer": "F.Cu", "pours": rect_json(0, 0, 2_000_000, 20_000_000)}],
        "neighbours": [{"uuid": u_high, "layer": "F.Cu", "pours": rect_json(2_000_000, 2_000_000, 8_000_000, 8_000_000)}]
    })).unwrap();
    assert!(sn_fresh_fill.collect_board(sn_fresh_reply).unwrap().warning.is_none());

    // 8. High-vertex distant polygons (1k-vertex circles 50 mm apart) compute exact distance cleanly.
    let circle = |cx: f64, cy: f64, r: f64, n: usize| -> PolyNm {
        (0..n)
            .map(|i| {
                let a = std::f64::consts::TAU * (i as f64) / (n as f64);
                [((cx + r * a.cos()) * 1e6).round() as i64, ((cy + r * a.sin()) * 1e6).round() as i64]
            })
            .collect()
    };
    let c1 = vec![circle(0.0, 0.0, 5.0, 1000)];
    let c2 = vec![circle(60.0, 0.0, 5.0, 1000)];
    let dist = polys_min_dist_nm(&c1, &c2);
    assert!((dist - 50_000_000.0).abs() < 2_000.0, "expected ~50 mm, got {dist} nm");

    // 9. Non-copper (F.SilkS) overlapping zones do not trigger copper conflicts, and missing
    // graphic layers still fail completeness.
    let silk_board = format!(
        r#"(kicad_pcb
            (zone (net 0) (layer "F.SilkS") (uuid "{u_low}") (priority 1)
                (polygon {})
                (filled_polygon (layer "F.SilkS") {})
            )
            (zone (net 0) (layer "F.SilkS") (uuid "{u_high}") (priority 2)
                (polygon {})
                (filled_polygon (layer "F.SilkS") {})
            )
        )"#,
        rect(0.0, 0.0, 5.0, 5.0),
        rect(0.0, 0.0, 5.0, 5.0),
        rect(0.0, 0.0, 5.0, 5.0),
        rect(0.0, 0.0, 5.0, 5.0),
    );
    let silk_fill = Fill {
        text: silk_board.as_bytes().to_vec(),
        layers: vec!["F.Cu".into(), "F.SilkS".into()],
        copper: 1,
        revision: 1,
        project: None,
        dru: None,
        only_zones: Some(vec![u_low.into()]),
    };
    let silk_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_low, "layer": "F.SilkS", "pours": rect_json(0, 0, 5_000_000, 5_000_000)}]
    })).unwrap();
    assert!(silk_fill.collect_board(silk_reply).unwrap().warning.is_none());

    // 10. Legacy `(filled_polygon (pts ...))` without `(layer ...)` + legacy stroked fill radius
    // + default 0.5 mm clearance + arc-only round zone outline.
    let legacy_board = format!(
        r#"(kicad_pcb
            (version 20240101)
            (zone (net 1) (net_name "GND") (layer "F.Cu") (uuid "{u_low}") (priority 0)
                (connect_pads yes)
                (polygon {})
                (filled_polygon {})
            )
            (zone (net 2) (net_name "3V3") (layer "F.Cu") (uuid "{u_high}") (priority 1)
                (connect_pads yes)
                (polygon (pts (arc (start 5 0) (mid 10 5) (end 5 10)) (arc (start 5 10) (mid 0 5) (end 5 0))))
            )
        )"#,
        rect(0.0, 0.0, 20.0, 20.0),
        rect(0.0, 0.0, 4.45, 20.0),
    );
    let legacy_sexpr = sexpr::parse(&legacy_board).unwrap();
    let sel_arc = Fill::selected_zone_uuids(&legacy_sexpr, &HashSet::from([u_high.to_owned()]));
    assert_eq!(sel_arc, vec![u_high.to_owned()]);
    let legacy_fill = Fill {
        text: legacy_board.as_bytes().to_vec(),
        layers: vec!["F.Cu".into()],
        copper: 1,
        revision: 1,
        project: None,
        dru: None,
        only_zones: Some(vec![u_high.into()]),
    };
    // Raw gap 0.55 mm minus legacy 0.125 mm stroke radius = 0.425 mm < default 0.5 mm clearance -> warns!
    let legacy_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_high, "layer": "F.Cu", "pours": rect_json(5_000_000, 0, 10_000_000, 10_000_000)}]
    })).unwrap();
    let leg_done = legacy_fill.collect_board(legacy_reply).unwrap();
    assert!(leg_done.warning.as_deref().is_some_and(|w| w.contains("GND")));

    // 11. Custom rule narrower than zone clearance (0.1 mm gap vs 0.5 mm local clearance) on an
    // up-to-date outranking neighbour does NOT falsely refuse.
    let narrow_board = format!(
        r#"(kicad_pcb
            (zone (net 1) (net_name "GND") (layer "F.Cu") (uuid "{u_low}") (priority 0)
                (connect_pads (clearance 0.5))
                (polygon {})
            )
            (zone (net 2) (net_name "3V3") (layer "F.Cu") (uuid "{u_high}") (priority 1)
                (connect_pads (clearance 0.5))
                (polygon {})
                (filled_polygon (layer "F.Cu") {})
            )
        )"#,
        rect(0.0, 0.0, 20.0, 20.0),
        rect(5.1, 0.0, 15.0, 20.0),
        rect(5.1, 0.0, 15.0, 20.0),
    );
    let narrow_fill = Fill {
        text: narrow_board.as_bytes().to_vec(),
        layers: vec!["F.Cu".into()],
        copper: 1,
        revision: 1,
        project: None,
        dru: None,
        only_zones: Some(vec![u_low.into()]),
    };
    let narrow_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_low, "layer": "F.Cu", "pours": rect_json(0, 0, 5_000_000, 20_000_000)}],
        "neighbours": [{"uuid": u_high, "layer": "F.Cu", "pours": rect_json(5_100_000, 0, 15_000_000, 20_000_000)}]
    })).unwrap();
    assert!(narrow_fill.collect_board(narrow_reply).unwrap().warning.is_none());

    // 12. Unexpected unrequested replacement UUID or drops in selected-fill reply is refused.
    let extra_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [
            {"uuid": u_low, "layer": "F.Cu", "pours": rect_json(0, 0, 5_000_000, 20_000_000)},
            {"uuid": u_high, "layer": "F.Cu", "pours": rect_json(5_100_000, 0, 15_000_000, 20_000_000)}
        ]
    })).unwrap();
    assert!(narrow_fill.collect_board(extra_reply).is_err());

    let drops_reply: BoardFill = serde_json::from_value(json!({
        "base_seq": 0, "rules": true, "selected_rings": true,
        "replacements": [{"uuid": u_low, "layer": "F.Cu", "pours": rect_json(0, 0, 5_000_000, 20_000_000)}],
        "drops": ["(zone)"]
    })).unwrap();
    assert!(narrow_fill.collect_board(drops_reply).is_err());

    // 13. Same-net polygon difference catches split-rectangle gaps and internal notches.
    let sel_box = vec![[0, 0], [12_000_000, 0], [12_000_000, 12_000_000], [0, 12_000_000]];
    let fresh_sq = vec![vec![
        [2_000_000, 2_000_000],
        [8_000_000, 2_000_000],
        [8_000_000, 8_000_000],
        [2_000_000, 8_000_000],
    ]];
    let saved_split = vec![
        vec![[2_000_000, 2_000_000], [3_000_000, 2_000_000], [3_000_000, 8_000_000], [2_000_000, 8_000_000]],
        vec![[4_000_000, 2_000_000], [8_000_000, 2_000_000], [8_000_000, 8_000_000], [4_000_000, 8_000_000]],
    ];
    assert!(same_net_has_uncovered_copper(&fresh_sq, &saved_split, &sel_box, 0, CLEARANCE_TOL_NM));
    let saved_notch = vec![vec![
        [1_000_000, 1_000_000],
        [2_000_000, 1_000_000],
        [2_000_000, 4_000_000],
        [3_000_000, 4_000_000],
        [3_000_000, 1_000_000],
        [11_000_000, 1_000_000],
        [11_000_000, 11_000_000],
        [1_000_000, 11_000_000],
    ]];
    let fresh_11 = vec![vec![
        [1_000_000, 1_000_000],
        [11_000_000, 1_000_000],
        [11_000_000, 11_000_000],
        [1_000_000, 11_000_000],
    ]];
    assert!(same_net_has_uncovered_copper(&fresh_11, &saved_notch, &sel_box, 0, CLEARANCE_TOL_NM));
    assert!(!same_net_has_uncovered_copper(&fresh_11, &fresh_11, &sel_box, 0, CLEARANCE_TOL_NM));

    // 14. Hairline differences stay quiet via erosion; real slots/notches still warn.
    let saved_1nm_inset = vec![vec![
        [1_000_001, 1_000_001],
        [10_999_999, 1_000_001],
        [10_999_999, 10_999_999],
        [1_000_001, 10_999_999],
    ]];
    assert!(!same_net_has_uncovered_copper(&fresh_11, &saved_1nm_inset, &sel_box, 0, CLEARANCE_TOL_NM));
    let saved_100nm_shift = vec![vec![
        [1_000_100, 1_000_100],
        [11_000_100, 1_000_100],
        [11_000_100, 11_000_100],
        [1_000_100, 11_000_100],
    ]];
    assert!(!same_net_has_uncovered_copper(&fresh_11, &saved_100nm_shift, &sel_box, 0, CLEARANCE_TOL_NM));
    let circle = |n: usize| -> PolyNm {
        (0..n)
            .map(|i| {
                let a = (i as f64) * std::f64::consts::TAU / (n as f64);
                [
                    (6_000_000.0 + 4_000_000.0 * a.cos()).round() as i64,
                    (6_000_000.0 + 4_000_000.0 * a.sin()).round() as i64,
                ]
            })
            .collect()
    };
    assert!(!same_net_has_uncovered_copper(&[circle(360)], &[circle(180)], &sel_box, 0, CLEARANCE_TOL_NM));
    let saved_4um_slot = vec![
        vec![[2_000_000, 2_000_000], [5_000_000, 2_000_000], [5_000_000, 8_000_000], [2_000_000, 8_000_000]],
        vec![[5_004_000, 2_000_000], [8_000_000, 2_000_000], [8_000_000, 8_000_000], [5_004_000, 8_000_000]],
    ];
    assert!(!same_net_has_uncovered_copper(&fresh_sq, &saved_4um_slot, &sel_box, 0, CLEARANCE_TOL_NM));
    let saved_8um_slot = vec![
        vec![[2_000_000, 2_000_000], [5_000_000, 2_000_000], [5_000_000, 8_000_000], [2_000_000, 8_000_000]],
        vec![[5_008_000, 2_000_000], [8_000_000, 2_000_000], [8_000_000, 8_000_000], [5_008_000, 8_000_000]],
    ];
    assert!(same_net_has_uncovered_copper(&fresh_sq, &saved_8um_slot, &sel_box, 0, CLEARANCE_TOL_NM));

    // 15. Empty saved copper runs through clip+erosion: edge-touch and <=4 um stay quiet, >=8 um warns.
    let sel_10 = vec![[0, 0], [10_000_000, 0], [10_000_000, 10_000_000], [0, 10_000_000]];
    for d in [0_i64, 1, 100, 4_000] {
        let fresh_touch = vec![vec![
            [10_000_000 - d, 0],
            [12_000_000, 0],
            [12_000_000, 10_000_000],
            [10_000_000 - d, 10_000_000],
        ]];
        assert!(!same_net_has_uncovered_copper(&fresh_touch, &[], &sel_10, 0, CLEARANCE_TOL_NM));
    }
    for d in [8_000_i64, 1_000_000] {
        let fresh_ov = vec![vec![
            [10_000_000 - d, 0],
            [12_000_000, 0],
            [12_000_000, 10_000_000],
            [10_000_000 - d, 10_000_000],
        ]];
        assert!(same_net_has_uncovered_copper(&fresh_ov, &[], &sel_10, 0, CLEARANCE_TOL_NM));
    }

    // 16. Legacy stroked same-net neighbour expands saved by stroke_radius_nm with round join (0.1 rad)
    //     and NonZero diff.
    let sel_20 = vec![[0, 0], [20_000_000, 0], [20_000_000, 10_000_000], [0, 10_000_000]];
    // Real-engine 0.1 mm rounded-corner pour of (10,0)-(20,10).
    let fresh_leg_rounded = vec![vec![
        [10_099_000, 0],
        [19_901_000, 0],
        [19_950_500, 13_263],
        [19_986_737, 49_500],
        [20_000_000, 99_000],
        [20_000_000, 9_901_000],
        [19_986_737, 9_950_500],
        [19_950_500, 9_986_737],
        [19_901_000, 10_000_000],
        [10_099_000, 10_000_000],
        [10_049_500, 9_986_737],
        [10_013_263, 9_950_500],
        [10_000_000, 9_901_000],
        [10_000_000, 99_000],
        [10_013_263, 49_500],
        [10_049_500, 13_263],
    ]];
    let saved_leg_ccw = vec![
        [10_100_000, 100_000],
        [19_900_000, 100_000],
        [19_900_000, 9_900_000],
        [10_100_000, 9_900_000],
    ];
    let mut saved_leg_cw = saved_leg_ccw.clone();
    saved_leg_cw.reverse();
    assert!(!same_net_has_uncovered_copper(&fresh_leg_rounded, &[saved_leg_ccw.clone()], &sel_20, 100_000, CLEARANCE_TOL_NM));
    assert!(!same_net_has_uncovered_copper(&fresh_leg_rounded, &[saved_leg_cw], &sel_20, 100_000, CLEARANCE_TOL_NM));
    // A sharp-cornered fresh square genuinely extends past rounded saved copper at the corners -> warns.
    let fresh_leg_sharp = vec![vec![
        [10_000_000, 0],
        [20_000_000, 0],
        [20_000_000, 10_000_000],
        [10_000_000, 10_000_000],
    ]];
    assert!(same_net_has_uncovered_copper(&fresh_leg_sharp, &[saved_leg_ccw], &sel_20, 100_000, CLEARANCE_TOL_NM));
    // Adjacent legacy islands whose round-expanded rims overlap stay quiet under NonZero.
    let saved_two_islands = vec![
        vec![[10_100_000, 100_000], [15_000_000, 100_000], [15_000_000, 9_900_000], [10_100_000, 9_900_000]],
        vec![[15_050_000, 100_000], [19_900_000, 100_000], [19_900_000, 9_900_000], [15_050_000, 9_900_000]],
    ];
    assert!(!same_net_has_uncovered_copper(&fresh_leg_rounded, &saved_two_islands, &sel_20, 100_000, CLEARANCE_TOL_NM));
    // Legacy stroked rim with a 1 mm notch still warns in both winding directions.
    let saved_leg_notch_ccw = vec![
        [10_100_000, 100_000],
        [14_000_000, 100_000],
        [14_000_000, 3_000_000],
        [15_000_000, 3_000_000],
        [15_000_000, 100_000],
        [19_900_000, 100_000],
        [19_900_000, 9_900_000],
        [10_100_000, 9_900_000],
    ];
    let mut saved_leg_notch_cw = saved_leg_notch_ccw.clone();
    saved_leg_notch_cw.reverse();
    assert!(same_net_has_uncovered_copper(&fresh_leg_rounded, &[saved_leg_notch_ccw], &sel_20, 100_000, CLEARANCE_TOL_NM));
    assert!(same_net_has_uncovered_copper(&fresh_leg_rounded, &[saved_leg_notch_cw], &sel_20, 100_000, CLEARANCE_TOL_NM));
}
