//! KiCad's Add Board Characteristics Table (`pcbnew.InteractiveDrawing.placeCharacteristics`,
//! `pcb_control.cpp:3083-3100`, `board_characteristics_table.cpp:31-150`,
//! `board_statistics_report.cpp:172-284`):
//! computes board layer count, thickness, Edge.Cuts outline dimensions (without stroke inflation),
//! actual minimum track width & different-net track-to-copper clearance (segments, arcs, and vias
//! on overlapping copper layers), minimum circular hole diameter (excluding oval slots), copper
//! finish, impedance control, castellated/press-fit pads, plated edge, and edge card connectors,
//! then builds a 4-column borderless `(table ...)` on the active layer for interactive placement.
use super::*;
use crate::editors::library::uuid;
use crate::editors::sexpr::{self, Sexpr, atom, list, num, quote};

/// Display unit selector matching `ui.status_bar` (`mm` / `mils` / `in`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DisplayUnits {
    Mm,
    Mils,
    Inches,
}

/// Extracted board characteristics for `Build_Board_Characteristics_Table`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct BoardCharacteristics {
    pub copper_layers: usize,
    pub thickness_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub min_track_mm: f64,
    pub min_clearance_mm: f64,
    pub min_hole_mm: f64,
    pub copper_finish: String,
    pub impedance_control: bool,
    pub castellated_pads: bool,
    pub pressfit_pads: bool,
    pub plated_edge: bool,
    pub edge_connector: &'static str,
}

fn format_value(mm: f64, units: DisplayUnits) -> String {
    let clean = if mm.abs() < 1e-9 { 0.0 } else { mm };
    match units {
        DisplayUnits::Mm => format!("{:.4} mm", clean),
        DisplayUnits::Mils => format!("{:.2} mil", clean / 0.0254),
        DisplayUnits::Inches => format!("{:.4} in", clean / 25.4),
    }
}

/// Ordered copper layer names from the board's `(layers ...)` section.
fn board_copper_layers(board: &Sexpr) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(layers) = board.get("layers") {
        for entry in layers.items().iter().skip(1) {
            let name = entry.arg(0);
            let kind = entry.arg(1);
            let is_cu = matches!(kind.as_str(), "signal" | "power" | "mixed" | "jumper")
                || name == "F.Cu"
                || name == "B.Cu"
                || (name.starts_with("In") && name.ends_with(".Cu"));
            if is_cu && !name.is_empty() {
                out.push(name);
            }
        }
    }
    if out.is_empty() {
        out.push("F.Cu".into());
        out.push("B.Cu".into());
    }
    out
}

/// Resolve a via's `(layers a b)` span to a bitmask over `copper_layers`.
fn via_layer_mask(via: &Sexpr, copper: &[String]) -> u64 {
    let Some(layers) = via.get("layers") else {
        return (1u64 << copper.len().min(63)) - 1;
    };
    let a = layers.arg(0);
    let b = layers.arg(1);
    let ia = copper.iter().position(|l| l == &a);
    let ib = copper.iter().position(|l| l == &b);
    match (ia, ib) {
        (Some(i), Some(j)) => {
            let (lo, hi) = (i.min(j), i.max(j));
            let mut mask = 0u64;
            for k in lo..=hi.min(62) {
                mask |= 1u64 << k;
            }
            mask
        }
        (Some(i), None) | (None, Some(i)) if i < 63 => 1u64 << i,
        _ => (1u64 << copper.len().min(63)) - 1,
    }
}

fn single_layer_mask(layer: &str, copper: &[String]) -> u64 {
    copper
        .iter()
        .position(|l| l == layer)
        .filter(|&i| i < 63)
        .map_or(0, |i| 1u64 << i)
}

/// Extract a canonical net identity distinguishing quoted v10 `(net "GND")`/`(net "0")`
/// from legacy unquoted `(net 0)`/`(net 1)` so v10 net names never collapse to integer `0`.
fn net_identity(node: &Sexpr) -> String {
    let Some(net) = node.get("net") else {
        return "code:0".into();
    };
    let quoted = matches!(net.items().get(1), Some(Sexpr::Atom(raw)) if raw.starts_with('"'));
    if quoted {
        format!("name:{}", net.arg(0))
    } else {
        format!("code:{}", net.arg(0))
    }
}

#[derive(Clone, Debug)]
enum CopperItem {
    Seg {
        a: [f64; 2],
        b: [f64; 2],
        half_w: f64,
        net: String,
        mask: u64,
    },
    Arc {
        chords: Vec<([f64; 2], [f64; 2])>,
        half_w: f64,
        net: String,
        mask: u64,
    },
    Via {
        at: [f64; 2],
        radius: f64,
        net: String,
        mask: u64,
    },
}

impl CopperItem {
    fn net(&self) -> &str {
        match self {
            Self::Seg { net, .. } | Self::Arc { net, .. } | Self::Via { net, .. } => net,
        }
    }
    fn mask(&self) -> u64 {
        match *self {
            Self::Seg { mask, .. } | Self::Arc { mask, .. } | Self::Via { mask, .. } => mask,
        }
    }
}

fn dist_pt_seg(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-18 {
        return ((p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2)).sqrt();
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0);
    let qx = a[0] + t * dx;
    let qy = a[1] + t * dy;
    ((p[0] - qx).powi(2) + (p[1] - qy).powi(2)).sqrt()
}

fn segs_intersect(a1: [f64; 2], a2: [f64; 2], b1: [f64; 2], b2: [f64; 2]) -> bool {
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let o1 = orient(a1, a2, b1);
    let o2 = orient(a1, a2, b2);
    let o3 = orient(b1, b2, a1);
    let o4 = orient(b1, b2, a2);
    (o1 * o2 < 0.0) && (o3 * o4 < 0.0)
}

fn dist_seg_seg(a1: [f64; 2], a2: [f64; 2], b1: [f64; 2], b2: [f64; 2]) -> f64 {
    if segs_intersect(a1, a2, b1, b2) {
        return 0.0;
    }
    dist_pt_seg(a1, b1, b2)
        .min(dist_pt_seg(a2, b1, b2))
        .min(dist_pt_seg(b1, a1, a2))
        .min(dist_pt_seg(b2, a1, a2))
}

fn arc_chords(start: [f64; 2], mid: [f64; 2], end: [f64; 2]) -> Vec<([f64; 2], [f64; 2])> {
    let ax = start[0];
    let ay = start[1];
    let bx = mid[0];
    let by = mid[1];
    let cx = end[0];
    let cy = end[1];
    let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() < 1e-12 {
        return vec![(start, mid), (mid, end)];
    }
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    let r = ((ax - ux).powi(2) + (ay - uy).powi(2)).sqrt();
    let t0 = (ay - uy).atan2(ax - ux);
    let tm = (by - uy).atan2(bx - ux);
    let t1 = (cy - uy).atan2(cx - ux);

    let norm_pos = |a: f64| a.rem_euclid(std::f64::consts::TAU);
    let ccw_m = norm_pos(tm - t0);
    let ccw_1 = norm_pos(t1 - t0);
    let sweep = if ccw_m <= ccw_1 {
        ccw_1
    } else {
        ccw_1 - std::f64::consts::TAU
    };
    let steps = 16usize;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = t0 + sweep * (i as f64 / steps as f64);
        pts.push([ux + r * a.cos(), uy + r * a.sin()]);
    }
    pts.windows(2).map(|w| (w[0], w[1])).collect()
}

fn edge_clearance(a: &CopperItem, b: &CopperItem) -> f64 {
    match (a, b) {
        (
            CopperItem::Seg { a: a1, b: a2, half_w: wa, .. },
            CopperItem::Seg { a: b1, b: b2, half_w: wb, .. },
        ) => (dist_seg_seg(*a1, *a2, *b1, *b2) - wa - wb).max(0.0),
        (
            CopperItem::Seg { a: s1, b: s2, half_w: ws, .. },
            CopperItem::Via { at, radius, .. },
        )
        | (
            CopperItem::Via { at, radius, .. },
            CopperItem::Seg { a: s1, b: s2, half_w: ws, .. },
        ) => (dist_pt_seg(*at, *s1, *s2) - ws - radius).max(0.0),
        (
            CopperItem::Arc { chords, half_w: wa, .. },
            CopperItem::Via { at, radius, .. },
        )
        | (
            CopperItem::Via { at, radius, .. },
            CopperItem::Arc { chords, half_w: wa, .. },
        ) => chords
            .iter()
            .map(|&(s1, s2)| (dist_pt_seg(*at, s1, s2) - wa - radius).max(0.0))
            .fold(f64::INFINITY, f64::min),
        (
            CopperItem::Arc { chords, half_w: wa, .. },
            CopperItem::Seg { a: s1, b: s2, half_w: ws, .. },
        )
        | (
            CopperItem::Seg { a: s1, b: s2, half_w: ws, .. },
            CopperItem::Arc { chords, half_w: wa, .. },
        ) => chords
            .iter()
            .map(|&(c1, c2)| (dist_seg_seg(c1, c2, *s1, *s2) - wa - ws).max(0.0))
            .fold(f64::INFINITY, f64::min),
        (
            CopperItem::Arc { chords: ca, half_w: wa, .. },
            CopperItem::Arc { chords: cb, half_w: wb, .. },
        ) => {
            let mut best = f64::INFINITY;
            for &(a1, a2) in ca {
                for &(b1, b2) in cb {
                    best = best.min((dist_seg_seg(a1, a2, b1, b2) - wa - wb).max(0.0));
                }
            }
            best
        }
        (
            CopperItem::Via { at: a, radius: ra, .. },
            CopperItem::Via { at: b, radius: rb, .. },
        ) => (((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt() - ra - rb).max(0.0),
    }
}

/// Extend `[min_x, min_y, max_x, max_y]` with a point (no stroke inflation).
fn extend_bbox(bbox: &mut Option<[f64; 4]>, pt: [f64; 2]) {
    match bbox {
        Some(b) => {
            b[0] = b[0].min(pt[0]);
            b[1] = b[1].min(pt[1]);
            b[2] = b[2].max(pt[0]);
            b[3] = b[3].max(pt[1]);
        }
        None => *bbox = Some([pt[0], pt[1], pt[0], pt[1]]),
    }
}

#[derive(Clone, Copy)]
struct FpTransform {
    at: [f64; 2],
    scale: [f64; 2],
    sin: f64,
    cos: f64,
}

impl FpTransform {
    fn identity() -> Self {
        Self { at: [0.0, 0.0], scale: [1.0, 1.0], sin: 0.0, cos: 1.0 }
    }

    fn from_footprint(fp: &Sexpr) -> Self {
        let new = fp.get("transform");
        let at = new
            .and_then(|t| t.xy("translate"))
            .or_else(|| fp.xy("at"))
            .unwrap_or_default();
        let turn = new
            .and_then(|t| t.get("rotate").and_then(|r| r.num(0)))
            .or_else(|| fp.get("at").and_then(|a| a.num(2)))
            .unwrap_or(0.0);
        let scale = new.and_then(|t| t.xy("scale")).unwrap_or([1.0, 1.0]);
        let (sin, cos) = turn.to_radians().sin_cos();
        Self { at, scale, sin, cos }
    }

    fn apply(self, [x, y]: [f64; 2]) -> [f64; 2] {
        let sx = x * self.scale[0];
        let sy = y * self.scale[1];
        [
            self.at[0] + sx * self.cos + sy * self.sin,
            self.at[1] - sx * self.sin + sy * self.cos,
        ]
    }
}

fn extend_outline_item(bbox: &mut Option<[f64; 4]>, item: &Sexpr, xf: FpTransform) {
    let is_edge = item
        .get("layer")
        .is_some_and(|l| l.arg(0) == "Edge.Cuts");
    if !is_edge {
        return;
    }
    match item.key() {
        "gr_line" | "fp_line" => {
            if let Some(p) = item.xy("start") {
                extend_bbox(bbox, xf.apply(p));
            }
            if let Some(p) = item.xy("end") {
                extend_bbox(bbox, xf.apply(p));
            }
        }
        "gr_rect" | "fp_rect" => {
            if let (Some(a), Some(b)) = (item.xy("start"), item.xy("end")) {
                for corner in [a, [b[0], a[1]], b, [a[0], b[1]]] {
                    extend_bbox(bbox, xf.apply(corner));
                }
            }
        }
        "gr_arc" | "fp_arc" => {
            if let (Some(s), Some(m), Some(e)) = (item.xy("start"), item.xy("mid"), item.xy("end")) {
                for (a, b) in arc_chords(s, m, e) {
                    extend_bbox(bbox, xf.apply(a));
                    extend_bbox(bbox, xf.apply(b));
                }
            }
        }
        "gr_circle" | "fp_circle" => {
            if let (Some(c), Some(e)) = (item.xy("center"), item.xy("end")) {
                let r = ((e[0] - c[0]).powi(2) + (e[1] - c[1]).powi(2)).sqrt();
                let center = xf.apply(c);
                let rx = (r * xf.scale[0] * xf.cos).hypot(r * xf.scale[1] * xf.sin);
                let ry = (r * xf.scale[0] * xf.sin).hypot(r * xf.scale[1] * xf.cos);
                extend_bbox(bbox, [center[0] - rx, center[1] - ry]);
                extend_bbox(bbox, [center[0] + rx, center[1] + ry]);
            }
        }
        "gr_poly" | "fp_poly" => {
            if let Some(pts) = item.get("pts") {
                for pt in pts.items().iter().skip(1) {
                    match pt.key() {
                        "xy" => {
                            if let (Some(x), Some(y)) = (pt.num(0), pt.num(1)) {
                                extend_bbox(bbox, xf.apply([x, y]));
                            }
                        }
                        "arc" => {
                            if let (Some(s), Some(m), Some(e)) =
                                (pt.xy("start"), pt.xy("mid"), pt.xy("end"))
                            {
                                for (a, b) in arc_chords(s, m, e) {
                                    extend_bbox(bbox, xf.apply(a));
                                    extend_bbox(bbox, xf.apply(b));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        "gr_curve" | "fp_curve" => {
            if let Some(pts) = item.get("pts") {
                let ctrl: Vec<[f64; 2]> = pts
                    .all("xy")
                    .filter_map(|p| Some(xf.apply([p.num(0)?, p.num(1)?])))
                    .collect();
                if ctrl.len() == 4 {
                    extend_cubic_bezier_bbox(bbox, ctrl[0], ctrl[1], ctrl[2], ctrl[3]);
                } else {
                    for p in ctrl {
                        extend_bbox(bbox, p);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Extend `bbox` with exact endpoints and X/Y extrema of a cubic Bézier curve.
fn extend_cubic_bezier_bbox(
    bbox: &mut Option<[f64; 4]>,
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
) {
    let eval = |t: f64| -> [f64; 2] {
        let u = 1.0 - t;
        let u2 = u * u;
        let t2 = t * t;
        [
            u2 * u * p0[0] + 3.0 * u2 * t * p1[0] + 3.0 * u * t2 * p2[0] + t2 * t * p3[0],
            u2 * u * p0[1] + 3.0 * u2 * t * p1[1] + 3.0 * u * t2 * p2[1] + t2 * t * p3[1],
        ]
    };
    extend_bbox(bbox, p0);
    extend_bbox(bbox, p3);
    for axis in 0..2 {
        let a = -p0[axis] + 3.0 * p1[axis] - 3.0 * p2[axis] + p3[axis];
        let b = 2.0 * (p0[axis] - 2.0 * p1[axis] + p2[axis]);
        let c = p1[axis] - p0[axis];
        let mut roots = [None, None];
        if a.abs() < 1e-12 {
            if b.abs() > 1e-12 {
                roots[0] = Some(-c / b);
            }
        } else {
            let disc = b * b - 4.0 * a * c;
            if disc >= 0.0 {
                let s = disc.sqrt();
                roots[0] = Some((-b - s) / (2.0 * a));
                roots[1] = Some((-b + s) / (2.0 * a));
            }
        }
        for t in roots.into_iter().flatten() {
            if t > 0.0 && t < 1.0 {
                extend_bbox(bbox, eval(t));
            }
        }
    }
}

/// Extract circular drill diameter from a `(drill ...)` node, returning `None` for oval slots.
fn circular_drill_mm(drill: &Sexpr) -> Option<f64> {
    let first = drill.items().get(1)?;
    if first.text().eq_ignore_ascii_case("oval") {
        return None;
    }
    first.text().parse::<f64>().ok().filter(|&d| d > 0.0)
}

/// Compute all Board Characteristics fields from a parsed `.kicad_pcb` S-expression.
pub(super) fn compute_board_characteristics(board: &Sexpr) -> BoardCharacteristics {
    let copper = board_copper_layers(board);
    let copper_layers = copper.len();

    let stackup = board.get("setup").and_then(|s| s.get("stackup"));
    let stackup_thickness: f64 = stackup
        .map(|st| {
            st.all("layer")
                .filter(|l| l.get("enabled").is_none_or(|e| e.arg(0) != "no"))
                .flat_map(|l| l.all("thickness"))
                .filter_map(|t| t.num(0))
                .sum()
        })
        .unwrap_or(0.0);
    let thickness_mm = if stackup_thickness > 0.0 {
        stackup_thickness
    } else {
        board
            .get("general")
            .and_then(|g| g.get("thickness"))
            .and_then(|t| t.num(0))
            .unwrap_or(1.6)
    };

    let copper_finish = stackup
        .and_then(|st| st.get("copper_finish"))
        .map(|f| f.arg(0))
        .unwrap_or_default();
    let impedance_control = stackup
        .and_then(|st| st.get("dielectric_constraints"))
        .is_some_and(|d| d.arg(0) == "yes");
    let plated_edge = stackup
        .and_then(|st| st.get("edge_plating"))
        .is_some_and(|d| d.arg(0) == "yes");
    let edge_connector = match stackup
        .and_then(|st| st.get("edge_connector"))
        .map(|e| e.arg(0))
        .as_deref()
    {
        Some("bevelled") => "Yes, Bevelled",
        Some("yes") => "Yes",
        _ => "No",
    };

    let mut outline_bbox: Option<[f64; 4]> = None;
    let mut min_track = f64::INFINITY;
    let mut min_hole = f64::INFINITY;
    let mut castellated_pads = stackup
        .and_then(|st| st.get("castellated_pads"))
        .is_some_and(|d| d.arg(0) == "yes");
    let mut pressfit_pads = false;
    let mut copper_items: Vec<CopperItem> = Vec::new();

    for node in board.items().iter().skip(1) {
        extend_outline_item(&mut outline_bbox, node, FpTransform::identity());
        match node.key() {
            "segment" => {
                if let (Some(a), Some(b), Some(w)) = (
                    node.xy("start"),
                    node.xy("end"),
                    node.get("width").and_then(|w| w.num(0)),
                ) {
                    if w > 0.0 {
                        min_track = min_track.min(w);
                    }
                    let net = net_identity(node);
                    let layer = node.get("layer").map(|l| l.arg(0)).unwrap_or_default();
                    let mask = single_layer_mask(&layer, &copper);
                    copper_items.push(CopperItem::Seg {
                        a,
                        b,
                        half_w: w * 0.5,
                        net,
                        mask,
                    });
                }
            }
            "arc" => {
                if let (Some(s), Some(m), Some(e), Some(w)) = (
                    node.xy("start"),
                    node.xy("mid"),
                    node.xy("end"),
                    node.get("width").and_then(|w| w.num(0)),
                ) {
                    if w > 0.0 {
                        min_track = min_track.min(w);
                    }
                    let net = net_identity(node);
                    let layer = node.get("layer").map(|l| l.arg(0)).unwrap_or_default();
                    let mask = single_layer_mask(&layer, &copper);
                    copper_items.push(CopperItem::Arc {
                        chords: arc_chords(s, m, e),
                        half_w: w * 0.5,
                        net,
                        mask,
                    });
                }
            }
            "via" => {
                if let (Some(at), Some(size)) = (
                    node.xy("at"),
                    node.get("size").and_then(|s| s.num(0)),
                ) {
                    let net = net_identity(node);
                    let mask = via_layer_mask(node, &copper);
                    copper_items.push(CopperItem::Via {
                        at,
                        radius: size * 0.5,
                        net,
                        mask,
                    });
                }
                if let Some(d) = node.get("drill").and_then(circular_drill_mm) {
                    min_hole = min_hole.min(d);
                }
            }
            "footprint" | "module" => {
                let xf = FpTransform::from_footprint(node);
                for child in node.items().iter().skip(1) {
                    extend_outline_item(&mut outline_bbox, child, xf);
                }
                for pad in node.all("pad") {
                    if let Some(d) = pad.get("drill").and_then(circular_drill_mm) {
                        min_hole = min_hole.min(d);
                    }
                    if let Some(prop) = pad.get("property") {
                        match prop.arg(0).as_str() {
                            "pad_prop_castellated" => castellated_pads = true,
                            "pad_prop_pressfit" => pressfit_pads = true,
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // Actual minimum clearance between any two different-net tracks/arcs/vias on overlapping
    // copper layers (`board_statistics_report.cpp:172,211-250`).
    let mut min_clearance = f64::INFINITY;
    for i in 0..copper_items.len() {
        for j in (i + 1)..copper_items.len() {
            let a = &copper_items[i];
            let b = &copper_items[j];
            if (a.mask() & b.mask()) == 0 {
                continue;
            }
            if a.net() == b.net() {
                continue;
            }
            let gap = edge_clearance(a, b);
            min_clearance = min_clearance.min(gap);
        }
    }

    let (width_mm, height_mm) = outline_bbox
        .map(|b| ((b[2] - b[0]).max(0.0), (b[3] - b[1]).max(0.0)))
        .unwrap_or((0.0, 0.0));

    BoardCharacteristics {
        copper_layers,
        thickness_mm,
        width_mm,
        height_mm,
        min_track_mm: if min_track.is_finite() { min_track } else { 0.0 },
        min_clearance_mm: if min_clearance.is_finite() { min_clearance } else { 0.0 },
        min_hole_mm: if min_hole.is_finite() { min_hole } else { 0.0 },
        copper_finish,
        impedance_control,
        castellated_pads,
        pressfit_pads,
        plated_edge,
        edge_connector,
    }
}

/// Build KiCad's 4-column borderless `(table ...)` S-expression for `BOARD CHARACTERISTICS`.
pub(super) fn build_characteristics_table_sexpr(
    ch: &BoardCharacteristics,
    layer: &str,
    units: DisplayUnits,
) -> Sexpr {
    let yes_no = |b: bool| if b { "Yes" } else { "No" }.to_owned();
    let rows: [[String; 4]; 6] = [
        [
            "Copper layer count: ".into(),
            ch.copper_layers.to_string(),
            "Board thickness: ".into(),
            format_value(ch.thickness_mm, units),
        ],
        [
            "Board overall dimensions: ".into(),
            format!(
                "{} x {}",
                format_value(ch.width_mm, units),
                format_value(ch.height_mm, units)
            ),
            String::new(),
            String::new(),
        ],
        [
            "Min track/spacing: ".into(),
            format!(
                "{} / {}",
                format_value(ch.min_track_mm, units),
                format_value(ch.min_clearance_mm, units)
            ),
            "Min hole diameter: ".into(),
            format_value(ch.min_hole_mm, units),
        ],
        [
            "Copper finish: ".into(),
            ch.copper_finish.clone(),
            "Impedance control: ".into(),
            yes_no(ch.impedance_control),
        ],
        [
            "Castellated pads: ".into(),
            yes_no(ch.castellated_pads),
            "Press-fit pads: ".into(),
            yes_no(ch.pressfit_pads),
        ],
        [
            "Plated board edge: ".into(),
            yes_no(ch.plated_edge),
            "Edge card connectors: ".into(),
            ch.edge_connector.to_owned(),
        ],
    ];

    // Autosize column widths from cell content (approx 1.35 mm/char at 1.5 mm text + 3 mm padding).
    let mut col_w = [24.0f64; 4];
    for row in &rows {
        for (c, text) in row.iter().enumerate() {
            let needed = text.chars().count() as f64 * 1.35 + 3.0;
            col_w[c] = col_w[c].max(needed);
        }
    }
    let header_h = 5.5;
    let data_h = 4.5;
    let mut row_h = vec![header_h];
    row_h.extend(std::iter::repeat_n(data_h, rows.len()));

    let mut xs = [0.0f64; 5];
    for c in 0..4 {
        xs[c + 1] = xs[c] + col_w[c];
    }

    let make_cell = |text: &str,
                     start: [f64; 2],
                     end: [f64; 2],
                     span: Option<(usize, usize)>,
                     text_size: f64,
                     thickness: f64| {
        let mut items = vec![
            quote(text),
            list("exclude_from_sim", [atom("no")]),
            list("start", [num(start[0]), num(start[1])]),
            list("end", [num(end[0]), num(end[1])]),
            list("margins", [num(1.0), num(1.0), num(1.0), num(1.0)]),
        ];
        if let Some((sw, sh)) = span {
            items.push(list("span", [num(sw as f64), num(sh as f64)]));
        }
        items.push(list("layer", [quote(layer)]));
        items.push(uuid());
        items.push(list(
            "effects",
            [
                list(
                    "font",
                    [
                        list("size", [num(text_size), num(text_size)]),
                        list("thickness", [num(thickness)]),
                    ],
                ),
                list("justify", [atom("left")]),
            ],
        ));
        items.push(list("knockout", [atom("no")]));
        list("table_cell", items)
    };

    let mut cells = Vec::with_capacity(4 * (1 + rows.len()));
    // Row 0: merged header cell spanning all 4 columns + 3 covered cells (span 0 1).
    cells.push(make_cell(
        "BOARD CHARACTERISTICS",
        [xs[0], 0.0],
        [xs[4], header_h],
        Some((4, 1)),
        2.0,
        0.4,
    ));
    for c in 1..4 {
        cells.push(make_cell(
            "",
            [xs[c], 0.0],
            [xs[c + 1], header_h],
            Some((0, 1)),
            2.0,
            0.4,
        ));
    }

    let mut y = header_h;
    for row in &rows {
        for (c, text) in row.iter().enumerate() {
            cells.push(make_cell(
                text,
                [xs[c], y],
                [xs[c + 1], y + data_h],
                None,
                1.5,
                0.2,
            ));
        }
        y += data_h;
    }

    let stroke = || list("stroke", [list("width", [num(0.15)]), list("type", [atom("solid")])]);
    let off = |k: &str| list(k, [atom("no")]);
    list(
        "table",
        [
            uuid(),
            list("layer", [quote(layer)]),
            list("column_count", [atom("4")]),
            list("border", [off("external"), off("header"), stroke()]),
            list("separators", [off("rows"), off("cols"), stroke()]),
            list("column_widths", col_w.map(num)),
            list("row_heights", row_h.into_iter().map(num)),
            list("cells", cells),
        ],
    )
}

/// Wrap the characteristics table in a `(kicad_pcb (version <board_ver>) (table ...))` clip so
/// `Clip::parse` recognizes it as a board clip (`clip.board = true`) at the open board's version.
pub(super) fn build_characteristics_clip(
    ch: &BoardCharacteristics,
    layer: &str,
    units: DisplayUnits,
    board_version: u32,
) -> String {
    let table = build_characteristics_table_sexpr(ch, layer, units);
    list(
        "kicad_pcb",
        [list("version", [atom(&board_version.to_string())]), table],
    )
    .to_file()
}

impl KicadBloodPane {
    /// Build and attach a Board Characteristics Table to the pointer for placement
    /// (`pcbnew.InteractiveDrawing.placeCharacteristics`).
    pub(super) fn place_characteristics_table(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Board Characteristics Table is only available in the PCB editor.".into());
        }
        let units = if self.ui.status_bar.use_inches {
            DisplayUnits::Inches
        } else if self.ui.status_bar.use_mils {
            DisplayUnits::Mils
        } else {
            DisplayUnits::Mm
        };
        let (board_text, layer) = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            sheet.doc.turn()?;
            (sheet.doc.text()?, sheet.tools.layer.clone())
        };
        let parsed = sexpr::parse(&board_text)
            .map_err(|e| format!("Could not parse board: {e}"))?;
        let board_version = parsed
            .get("version")
            .and_then(|v| v.arg(0).parse::<u32>().ok())
            .unwrap_or(20261031);
        let ch = compute_board_characteristics(&parsed);
        let clip_text = build_characteristics_clip(&ch, &layer, units, board_version);
        self.hold_clip(clip_text)?;
        self.message = Some(format!(
            "Click where the board characteristics table goes on {layer}"
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use super::*;

    #[test]
    fn computes_actual_track_clearance_circular_drill_and_uninflated_outline() {
        // F.Cu track width 0.2, different-net through via diameter 0.6 centred 0.725 mm away ->
        // actual clearance = 0.725 - 0.1 - 0.3 = 0.325 mm.
        // Closer same-net via at 0.5 mm and closer B.Cu track on non-overlapping layer are ignored.
        // Circular drill 0.30 mm counts; oval slot 0.15x0.5 is ignored for min hole diameter.
        // 40x20 Edge.Cuts rectangle of width 0.2 gives 40 x 20 (no stroke inflation).
        let board = sexpr::parse(
            r#"(kicad_pcb
                (layers
                    (0 "F.Cu" signal)
                    (31 "B.Cu" signal)
                    (44 "Edge.Cuts" user))
                (setup
                    (stackup
                        (layer "F.Cu" (type "copper") (thickness 0.035))
                        (layer "dielectric 1" (type "core") (thickness 1.53))
                        (layer "B.Cu" (type "copper") (thickness 0.035))
                        (copper_finish "ENIG")
                        (dielectric_constraints yes)
                        (edge_plating yes)
                        (edge_connector bevelled)))
                (gr_rect (start 10 20) (end 50 40) (stroke (width 0.2) (type solid)) (layer "Edge.Cuts"))
                (segment (start 0 0) (end 10 0) (width 0.2) (layer "F.Cu") (net "GND"))
                (segment (start 0 0.25) (end 10 0.25) (width 0.2) (layer "B.Cu") (net "VCC"))
                (via (at 1 -0.5) (size 0.6) (drill 0.30) (layers "F.Cu" "B.Cu") (net "GND"))
                (via (at 5 0.725) (size 0.6) (drill 0.30) (layers "F.Cu" "B.Cu") (net "VCC"))
                (footprint "Demo:F" (layer "F.Cu") (at 0 0)
                    (pad "1" thru_hole oval (at 0 0) (size 0.5 1.0) (drill oval 0.15 0.5) (layers "*.Cu")
                        (property pad_prop_castellated))
                    (pad "2" thru_hole circle (at 2 0) (size 1.0 1.0) (drill 0.40) (layers "*.Cu")
                        (property pad_prop_pressfit))))"#,
        )
        .unwrap();

        let ch = compute_board_characteristics(&board);
        assert_eq!(ch.copper_layers, 2);
        assert!((ch.thickness_mm - 1.6).abs() < 1e-6, "got {}", ch.thickness_mm);
        assert!((ch.width_mm - 40.0).abs() < 1e-6, "got {}", ch.width_mm);
        assert!((ch.height_mm - 20.0).abs() < 1e-6, "got {}", ch.height_mm);
        assert!((ch.min_track_mm - 0.2).abs() < 1e-6, "got {}", ch.min_track_mm);
        assert!((ch.min_clearance_mm - 0.325).abs() < 1e-6, "got {}", ch.min_clearance_mm);
        assert!((ch.min_hole_mm - 0.30).abs() < 1e-6, "got {}", ch.min_hole_mm);
        assert_eq!(ch.copper_finish, "ENIG");
        assert!(ch.impedance_control);
        assert!(ch.castellated_pads);
        assert!(ch.pressfit_pads);
        assert!(ch.plated_edge);
        assert_eq!(ch.edge_connector, "Yes, Bevelled");

        let tbl = build_characteristics_table_sexpr(&ch, "F.SilkS", DisplayUnits::Mm);
        assert_eq!(tbl.key(), "table");
        assert_eq!(tbl.get("column_count").unwrap().arg(0), "4");
        let cells: Vec<&Sexpr> = tbl.get("cells").unwrap().all("table_cell").collect();
        assert_eq!(cells.len(), 28, "1 header row + 6 data rows = 28 cells");
        assert_eq!(cells[0].arg(0), "BOARD CHARACTERISTICS");
        assert_eq!(cells[9].arg(0), "40.0000 mm x 20.0000 mm");
        assert_eq!(cells[13].arg(0), "0.2000 mm / 0.3250 mm");
        assert_eq!(cells[15].arg(0), "0.3000 mm");

        // Wrapped clip sets board=true and preserves open board version and all 28 cells.
        let clip_text = build_characteristics_clip(&ch, "F.SilkS", DisplayUnits::Mm, 20261031);
        let clip_root = sexpr::parse(&clip_text).unwrap();
        assert_eq!(clip_root.key(), "kicad_pcb");
        assert_eq!(clip_root.get("version").unwrap().arg(0), "20261031");
        assert_eq!(
            clip_root.get("table").unwrap().get("cells").unwrap().all("table_cell").count(),
            28
        );

        // Via-to-via clearance: two different-net vias diameter 0.6 at (0,0) and (0.8,0) -> 0.2000 mm;
        // two equal net-0 vias closer together are skipped.
        let via_board = sexpr::parse(
            r#"(kicad_pcb (layers (0 "F.Cu" signal) (31 "B.Cu" signal))
                (via (at 0 0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net "0"))
                (via (at 0.8 0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 0))
                (via (at 10 0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 0))
                (via (at 10.65 0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 0)))"#,
        )
        .unwrap();
        let vch = compute_board_characteristics(&via_board);
        assert!((vch.min_clearance_mm - 0.2).abs() < 1e-6, "got {}", vch.min_clearance_mm);
    }

    #[test]
    fn handles_modern_layer_ids_addsublayer_thickness_and_footprint_edge_cuts() {
        // Modern layer IDs: 0 F.Cu, 2 B.Cu, 5 F.SilkS user, 25 Edge.Cuts user -> copper count 2.
        // Dielectric with addsublayer: 0.035 + (0.80 + 0.73) + 0.035 = 1.60 mm.
        // Only Edge.Cuts outline is fp_rect (0,0)-(40,20) inside footprint at (10,20,90°) -> 20x40.
        let board = sexpr::parse(
            r#"(kicad_pcb
                (layers
                    (0 "F.Cu" signal)
                    (2 "B.Cu" signal)
                    (5 "F.SilkS" user)
                    (25 "Edge.Cuts" user))
                (setup
                    (stackup
                        (layer "F.Cu" (type "copper") (thickness 0.035))
                        (layer "dielectric 1" (type "core") (thickness 0.80) addsublayer (thickness 0.73))
                        (layer "B.Cu" (type "copper") (thickness 0.035))))
                (footprint "Demo:Outline" (layer "F.Cu") (at 10 20 90)
                    (fp_rect (start 0 0) (end 40 20) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))))"#,
        )
        .unwrap();

        let ch = compute_board_characteristics(&board);
        assert_eq!(ch.copper_layers, 2);
        assert!((ch.thickness_mm - 1.6).abs() < 1e-6, "got {}", ch.thickness_mm);
        assert!((ch.width_mm - 20.0).abs() < 1e-6, "got {}", ch.width_mm);
        assert!((ch.height_mm - 40.0).abs() < 1e-6, "got {}", ch.height_mm);

        // 40x20 fp_rect at 45° requires all four transformed corners -> 42.4264 x 42.4264 mm.
        let rot45 = sexpr::parse(
            r#"(kicad_pcb
                (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
                (footprint "Demo:Rot45" (layer "F.Cu") (at 0 0 45)
                    (fp_rect (start 0 0) (end 40 20) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))))"#,
        )
        .unwrap();
        let ch45 = compute_board_characteristics(&rot45);
        let expected = 60.0 / 2.0_f64.sqrt();
        assert!((ch45.width_mm - expected).abs() < 1e-4, "got {}", ch45.width_mm);
        assert!((ch45.height_mm - expected).abs() < 1e-4, "got {}", ch45.height_mm);

        // Cubic Edge.Cuts curve (0,0)(0,20)(40,20)(40,0) closed with straight line -> 40x15 mm
        // (not 40x20 from control points), for both gr_curve and fp_curve.
        let gr_curve = sexpr::parse(
            r#"(kicad_pcb
                (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
                (gr_curve (pts (xy 0 0) (xy 0 20) (xy 40 20) (xy 40 0)) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))
                (gr_line (start 40 0) (end 0 0) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts")))"#,
        )
        .unwrap();
        let chc = compute_board_characteristics(&gr_curve);
        assert!((chc.width_mm - 40.0).abs() < 1e-6, "got {}", chc.width_mm);
        assert!((chc.height_mm - 15.0).abs() < 1e-6, "got {}", chc.height_mm);

        let fp_curve = sexpr::parse(
            r#"(kicad_pcb
                (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
                (footprint "Demo:Curve" (layer "F.Cu") (at 10 20 90)
                    (fp_curve (pts (xy 0 0) (xy 0 20) (xy 40 20) (xy 40 0)) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))
                    (fp_line (start 40 0) (end 0 0) (stroke (width 0.1) (type solid)) (layer "Edge.Cuts"))))"#,
        )
        .unwrap();
        let chfc = compute_board_characteristics(&fp_curve);
        assert!((chfc.width_mm - 15.0).abs() < 1e-6, "got {}", chfc.width_mm);
        assert!((chfc.height_mm - 40.0).abs() < 1e-6, "got {}", chfc.height_mm);
    }
}
