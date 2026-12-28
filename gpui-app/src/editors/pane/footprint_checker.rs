//! KiCad Footprint Checker (`pcbnew.ModuleEditor.checkFootprint`,
//! `dialog_footprint_checker.cpp:89-185`, `footprint_utils.cpp:200-485`).
use super::*;
use crate::editors::sexpr::Sexpr;
use crate::engine::resolution::{Kind as LineKind, Page, Part};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FpType {
    Smd,
    ThroughHole,
}

impl FpType {
    fn label(self) -> &'static str {
        match self {
            FpType::Smd => "SMD",
            FpType::ThroughHole => "Through hole",
        }
    }
}

#[derive(Clone, Debug)]
struct PadInfo {
    number: String,
    kind: String,
    shape: String,
    prop: String,
    x: f64,
    y: f64,
    copper_x: f64,
    copper_y: f64,
    rot_deg: f64,
    w: f64,
    h: f64,
    drill_w: f64,
    drill_h: f64,
    has_drill: bool,
    layers: Vec<String>,
    copper_mask: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct FootprintCheckReport {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl FootprintCheckReport {
    pub(super) fn total(&self) -> usize {
        self.errors.len() + self.warnings.len()
    }
}

fn copper_layer_mask(layers: &[String]) -> u64 {
    // Bit 0 = F.Cu, bit 31 = B.Cu, bits 1..=30 = In1.Cu..In30.Cu.
    const ALL_CU: u64 = 0xFFFF_FFFF;
    const FB_CU: u64 = (1u64 << 0) | (1u64 << 31);
    let mut mask = 0u64;
    for l in layers {
        match l.as_str() {
            "*.Cu" => mask |= ALL_CU,
            "F&B.Cu" => mask |= FB_CU,
            "F.Cu" => mask |= 1u64 << 0,
            "B.Cu" => mask |= 1u64 << 31,
            other => {
                if let Some(rest) = other.strip_prefix("In").and_then(|s| s.strip_suffix(".Cu"))
                    && let Ok(n) = rest.parse::<u32>()
                    && (1..=30).contains(&n)
                {
                    mask |= 1u64 << n;
                }
            }
        }
    }
    mask
}

fn parse_drill(pad: &Sexpr) -> (bool, f64, f64, f64, f64) {
    let Some(drill) = pad.get("drill") else {
        return (false, 0.0, 0.0, 0.0, 0.0);
    };
    let (off_x, off_y) = drill
        .get("offset")
        .map(|o| (o.num(0).unwrap_or(0.0), o.num(1).unwrap_or(0.0)))
        .unwrap_or((0.0, 0.0));
    let items = drill.items();
    if items.len() < 2 {
        return (true, 0.0, 0.0, off_x, off_y);
    }
    if drill.arg(0) == "oval" {
        let w = drill.num(1).unwrap_or(0.0);
        let h = drill.num(2).unwrap_or(w);
        (true, w, h, off_x, off_y)
    } else {
        let d = drill.num(0).unwrap_or(0.0);
        (true, d, d, off_x, off_y)
    }
}

fn parse_pad(pad: &Sexpr) -> PadInfo {
    let number = pad.arg(0);
    let kind = pad.arg(1);
    let shape = pad.arg(2);
    let prop = pad.get("property").map(|p| p.arg(0)).unwrap_or_default();
    let (x, y, rot_deg) = pad
        .get("at")
        .map(|a| {
            (
                a.num(0).unwrap_or(0.0),
                a.num(1).unwrap_or(0.0),
                a.num(2).unwrap_or(0.0),
            )
        })
        .unwrap_or((0.0, 0.0, 0.0));
    let (w, h) = pad
        .get("size")
        .map(|s| (s.num(0).unwrap_or(0.0), s.num(1).unwrap_or(0.0)))
        .unwrap_or((0.0, 0.0));
    let (has_drill, drill_w, drill_h, off_x, off_y) = parse_drill(pad);
    // KiCad `pad.cpp:1825-1833`: drill stays at `at`, while copper center shifts by rotated offset.
    let rad = (-rot_deg).to_radians();
    let (s, c) = rad.sin_cos();
    let copper_x = x + off_x * c - off_y * s;
    let copper_y = y + off_x * s + off_y * c;
    let layers: Vec<String> = pad
        .get("layers")
        .map(|l| l.items().iter().skip(1).map(|n| n.text()).collect())
        .unwrap_or_default();
    let copper_mask = copper_layer_mask(&layers);
    PadInfo {
        number,
        kind,
        shape,
        prop,
        x,
        y,
        copper_x,
        copper_y,
        rot_deg,
        w,
        h,
        drill_w,
        drill_h,
        has_drill,
        layers,
        copper_mask,
    }
}

fn layer_matches(child: &Sexpr, target: &str) -> bool {
    if let Some(layer) = child.get("layer")
        && layer.arg(0) == target
    {
        return true;
    }
    if let Some(layers) = child.get("layers")
        && layers
            .items()
            .iter()
            .skip(1)
            .any(|n| n.text() == target)
    {
        return true;
    }
    false
}

fn pt_key(x: f64, y: f64) -> (i64, i64) {
    // 1 um quantization for courtyard endpoint chaining.
    ((x * 1000.0).round() as i64, (y * 1000.0).round() as i64)
}

fn open_primitive_endpoints(child: &Sexpr) -> Option<((i64, i64), (i64, i64))> {
    match child.key() {
        "fp_line" | "gr_line" | "fp_arc" | "gr_arc" => {
            let s = child.get("start")?;
            let e = child.get("end")?;
            Some((
                pt_key(s.num(0)?, s.num(1)?),
                pt_key(e.num(0)?, e.num(1)?),
            ))
        }
        "fp_curve" | "gr_curve" => {
            let pts = child.get("pts")?;
            let xys: Vec<&Sexpr> = pts.all("xy").collect();
            let first = xys.first()?;
            let last = xys.last()?;
            Some((
                pt_key(first.num(0)?, first.num(1)?),
                pt_key(last.num(0)?, last.num(1)?),
            ))
        }
        _ => None,
    }
}

/// Evaluate courtyard outlines on `F.CrtYd` and `B.CrtYd` (`dialog_footprint_checker.cpp:122-133`).
/// Returns `(has_closed_outline, malformed_layers)`.
fn check_courtyards(fp: &Sexpr) -> (bool, Vec<&'static str>) {
    const CLOSED: &[&str] = &[
        "fp_rect",
        "fp_circle",
        "fp_poly",
        "fp_ellipse",
        "gr_rect",
        "gr_circle",
        "gr_poly",
        "gr_ellipse",
    ];
    let mut has_closed = false;
    let mut malformed = Vec::new();

    for layer in ["F.CrtYd", "B.CrtYd"] {
        let mut layer_closed = false;
        let mut degree: HashMap<(i64, i64), usize> = HashMap::new();
        let mut open_edges = 0usize;

        for child in fp.items().iter().skip(1) {
            if !layer_matches(child, layer) {
                continue;
            }
            if CLOSED.contains(&child.key()) {
                layer_closed = true;
            } else if let Some((a, b)) = open_primitive_endpoints(child) {
                open_edges += 1;
                *degree.entry(a).or_insert(0) += 1;
                *degree.entry(b).or_insert(0) += 1;
            }
        }

        if open_edges > 0 {
            let has_open_ends = degree.values().any(|&d| d % 2 != 0);
            if has_open_ends {
                malformed.push(layer);
            } else {
                layer_closed = true;
            }
        }
        if layer_closed {
            has_closed = true;
        }
    }

    (has_closed, malformed)
}

/// Minimum distance between two 2D line segments `[p0, p1]` and `[q0, q1]`.
fn seg_seg_distance(p0: [f64; 2], p1: [f64; 2], q0: [f64; 2], q1: [f64; 2]) -> f64 {
    let pt_seg = |p: [f64; 2], a: [f64; 2], b: [f64; 2]| -> f64 {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 1e-18 {
            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
    };
    let cross = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| -> f64 {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let d1 = cross(q0, q1, p0);
    let d2 = cross(q0, q1, p1);
    let d3 = cross(p0, p1, q0);
    let d4 = cross(p0, p1, q1);
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        return 0.0;
    }
    pt_seg(p0, q0, q1)
        .min(pt_seg(p1, q0, q1))
        .min(pt_seg(q0, p0, p1))
        .min(pt_seg(q1, p0, p1))
}

/// Capsule representation of a pad's drilled hole (round or oval) in KiCad's Y-down PCB frame
/// (`pad.cpp:1406`, `trigo.cpp:256-257`: `x' = x*cos + y*sin`, `y' = y*cos - x*sin`).
fn hole_capsule(p: &PadInfo) -> ([f64; 2], [f64; 2], f64) {
    let rad = (-p.rot_deg).to_radians();
    let (s, c) = rad.sin_cos();
    let (half_len, radius, along_x) = if p.drill_w >= p.drill_h {
        ((p.drill_w - p.drill_h) * 0.5, p.drill_h * 0.5, true)
    } else {
        ((p.drill_h - p.drill_w) * 0.5, p.drill_w * 0.5, false)
    };
    let (dx, dy) = if along_x {
        (half_len * c, half_len * s)
    } else {
        (-half_len * s, half_len * c)
    };
    ([p.x - dx, p.y - dy], [p.x + dx, p.y + dy], radius)
}

fn hole_shapes_overlap(a: &PadInfo, b: &PadInfo) -> bool {
    const EPS: f64 = 1e-6;
    let (a0, a1, ra) = hole_capsule(a);
    let (b0, b1, rb) = hole_capsule(b);
    seg_seg_distance(a0, a1, b0, b1) < ra + rb - EPS
}

/// Capsule representation of a `circle` or `oval` pad's copper shape in KiCad's Y-down PCB frame
/// (`pad.cpp:1356-1368`, centered at `(copper_x, copper_y)`).
fn copper_capsule(p: &PadInfo) -> ([f64; 2], [f64; 2], f64) {
    if p.shape == "circle" {
        return ([p.copper_x, p.copper_y], [p.copper_x, p.copper_y], p.w * 0.5);
    }
    let rad = (-p.rot_deg).to_radians();
    let (s, c) = rad.sin_cos();
    let (half_len, radius, along_x) = if p.w >= p.h {
        ((p.w - p.h) * 0.5, p.h * 0.5, true)
    } else {
        ((p.h - p.w) * 0.5, p.w * 0.5, false)
    };
    let (dx, dy) = if along_x {
        (half_len * c, half_len * s)
    } else {
        (-half_len * s, half_len * c)
    };
    (
        [p.copper_x - dx, p.copper_y - dy],
        [p.copper_x + dx, p.copper_y + dy],
        radius,
    )
}

/// Exact minimum distance between a 2D segment `[q0, q1]` and axis-aligned box `[-hw, hw] x [-hh, hh]`.
fn seg_aabb_distance(q0: [f64; 2], q1: [f64; 2], hw: f64, hh: f64) -> f64 {
    let inside = |p: [f64; 2]| p[0].abs() <= hw && p[1].abs() <= hh;
    if inside(q0) || inside(q1) {
        return 0.0;
    }
    let corners = [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]];
    let edges = [
        (corners[0], corners[1]),
        (corners[1], corners[2]),
        (corners[2], corners[3]),
        (corners[3], corners[0]),
    ];
    let mut best = f64::INFINITY;
    for (e0, e1) in edges {
        let d = seg_seg_distance(q0, q1, e0, e1);
        if d == 0.0 {
            return 0.0;
        }
        best = best.min(d);
    }
    best
}

/// Capsule (`circle` or `oval`) vs oriented rectangle overlap in KiCad's Y-down PCB frame.
fn capsule_obb_overlap(cap: &PadInfo, rect: &PadInfo, eps: f64) -> bool {
    let (p0, p1, r) = copper_capsule(cap);
    // Inverse of Y-down CCW rotation by `rect.rot_deg`: rotate by `+rect.rot_deg` in math coords.
    let rad = rect.rot_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let to_local = |p: [f64; 2]| -> [f64; 2] {
        let dx = p[0] - rect.copper_x;
        let dy = p[1] - rect.copper_y;
        [dx * c - dy * s, dx * s + dy * c]
    };
    let q0 = to_local(p0);
    let q1 = to_local(p1);
    seg_aabb_distance(q0, q1, rect.w * 0.5, rect.h * 0.5) < r - eps
}

/// Pad copper overlap test in KiCad's Y-down PCB frame (`pad.cpp:1356-1368, 1406, 1825-1833`,
/// `trigo.cpp:256-257`: `x' = x*cos(rot) + y*sin(rot)`, `y' = y*cos(rot) - x*sin(rot)`), with a
/// 1 nm shrink tolerance so edge-touching pads are not flagged as overlapping.
fn obbs_overlap(a: &PadInfo, b: &PadInfo) -> bool {
    if a.w <= 0.0 || a.h <= 0.0 || b.w <= 0.0 || b.h <= 0.0 {
        return false;
    }
    const EPS: f64 = 1e-6;
    let a_cap = matches!(a.shape.as_str(), "circle" | "oval");
    let b_cap = matches!(b.shape.as_str(), "circle" | "oval");
    if a_cap && b_cap {
        let (a0, a1, ra) = copper_capsule(a);
        let (b0, b1, rb) = copper_capsule(b);
        return seg_seg_distance(a0, a1, b0, b1) < ra + rb - EPS;
    }
    if a_cap {
        return capsule_obb_overlap(a, b, EPS);
    }
    if b_cap {
        return capsule_obb_overlap(b, a, EPS);
    }

    let corners = |p: &PadInfo| -> [[f64; 2]; 4] {
        let rad = (-p.rot_deg).to_radians();
        let (s, c) = rad.sin_cos();
        let hw = p.w * 0.5;
        let hh = p.h * 0.5;
        let pts = [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]];
        pts.map(|[lx, ly]| [p.copper_x + lx * c - ly * s, p.copper_y + lx * s + ly * c])
    };
    let axes = |p: &PadInfo| -> [[f64; 2]; 2] {
        let rad = (-p.rot_deg).to_radians();
        let (s, c) = rad.sin_cos();
        [[c, s], [-s, c]]
    };

    let ca = corners(a);
    let cb = corners(b);
    for axis in axes(a).into_iter().chain(axes(b)) {
        let proj = |pts: &[[f64; 2]; 4]| -> (f64, f64) {
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for &[px, py] in pts {
                let d = px * axis[0] + py * axis[1];
                min = min.min(d);
                max = max.max(d);
            }
            (min, max)
        };
        let (min_a, max_a) = proj(&ca);
        let (min_b, max_b) = proj(&cb);
        if max_a <= min_b + EPS || max_b <= min_a + EPS {
            return false;
        }
    }
    true
}

fn parse_net_tie_groups(fp: &Sexpr) -> Vec<Vec<String>> {
    let mut groups = Vec::new();
    for node in fp.all("net_tie_pad_groups") {
        for item in node.items().iter().skip(1) {
            let raw = item.text();
            let pads: Vec<String> = raw
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            groups.push(pads);
        }
    }
    groups
}

/// Run KiCad Footprint Checker rules on a `(footprint ...)` / `(module ...)` S-expression.
pub(super) fn check_footprint_sexpr(fp: &Sexpr) -> FootprintCheckReport {
    let mut report = FootprintCheckReport::default();
    if !matches!(fp.key(), "footprint" | "module") {
        report.errors.push("Active library item is not a footprint.".into());
        return report;
    }

    // 1. Missing courtyard (`DRCE_MISSING_COURTYARD`).
    let mut allow_missing_courtyard = false;
    let mut set_type: Option<FpType> = None;
    for attr in fp.all("attr") {
        for tok in attr.items().iter().skip(1) {
            match tok.text().as_str() {
                "allow_missing_courtyard" => allow_missing_courtyard = true,
                "smd" => set_type = Some(FpType::Smd),
                "through_hole" => set_type = Some(FpType::ThroughHole),
                _ => {}
            }
        }
    }
    // 1. Courtyard checks (`DRCE_MALFORMED_COURTYARD` & `DRCE_MISSING_COURTYARD`).
    let (has_closed_courtyard, malformed_courtyards) = check_courtyards(fp);
    for layer in malformed_courtyards {
        report.warnings.push(format!(
            "Malformed courtyard on {layer}: outline is not closed."
        ));
    }
    if !allow_missing_courtyard && !has_closed_courtyard {
        report
            .warnings
            .push("Footprint has no courtyard defined.".into());
    }

    let pads: Vec<PadInfo> = fp.all("pad").map(parse_pad).collect();

    // 2. Footprint type mismatch (`FOOTPRINT::GetLikelyAttribute`, `footprint.cpp:2233-2285`).
    let mut tht_count = 0usize;
    let mut smd_count = 0usize;
    for pad in &pads {
        if matches!(
            pad.prop.as_str(),
            "pad_prop_fiducial_glob"
                | "pad_prop_fiducial_loc"
                | "pad_prop_heatsink"
                | "pad_prop_castellated"
                | "pad_prop_mechanical"
        ) {
            continue;
        }
        match pad.kind.as_str() {
            "thru_hole" => tht_count += 1,
            "smd" if pad.copper_mask != 0 => smd_count += 1,
            _ => {}
        }
    }
    let likely_type = if tht_count > 0 {
        Some(FpType::ThroughHole)
    } else if smd_count > 0 {
        Some(FpType::Smd)
    } else {
        None
    };
    if let (Some(actual), Some(expected)) = (set_type, likely_type)
        && actual != expected
    {
        report.warnings.push(format!(
            "Footprint type does not match pads (expected '{}'; actual '{}').",
            expected.label(),
            actual.label()
        ));
    }

    // 3. Individual pad checks (`PAD_UTILS::CheckPad`).
    for pad in &pads {
        let label = if pad.number.is_empty() {
            "<unnamed>".to_owned()
        } else {
            pad.number.clone()
        };
        if pad.layers.is_empty() {
            report.warnings.push(format!(
                "Pad '{}' at ({:.4} mm, {:.4} mm) has no layers defined.",
                label, pad.x, pad.y
            ));
        }
        match pad.kind.as_str() {
            "thru_hole" | "np_thru_hole" => {
                if !pad.has_drill || pad.drill_w <= 0.0 || pad.drill_h <= 0.0 {
                    report.errors.push(format!(
                        "Through-hole pad '{}' at ({:.4} mm, {:.4} mm) has no hole.",
                        label, pad.x, pad.y
                    ));
                } else if pad.kind == "thru_hole"
                    && pad.copper_mask != 0
                    && (pad.drill_w >= pad.w - 1e-6 || pad.drill_h >= pad.h - 1e-6)
                {
                    report.warnings.push(format!(
                        "Through-hole pad '{}' at ({:.4} mm, {:.4} mm) drill is larger than or equal to pad size.",
                        label, pad.x, pad.y
                    ));
                }
            }
            "smd" => {
                if pad.has_drill && (pad.drill_w > 0.0 || pad.drill_h > 0.0) {
                    report.warnings.push(format!(
                        "SMD pad '{}' at ({:.4} mm, {:.4} mm) has a drill hole.",
                        label, pad.x, pad.y
                    ));
                }
            }
            _ => {}
        }
    }

    // 4. Net-tie pad groups (`FOOTPRINT_UTILS::CheckNetTiePadGroups`, `footprint_utils.cpp:439-485`).
    let pad_numbers: HashSet<&str> = pads.iter().map(|p| p.number.as_str()).collect();
    let net_tie_groups = parse_net_tie_groups(fp);
    let mut pad_to_group: HashMap<String, usize> = HashMap::new();
    let mut reported_net_tie: HashSet<String> = HashSet::new();
    for (g_idx, group) in net_tie_groups.iter().enumerate() {
        for num in group {
            if !pad_numbers.contains(num.as_str()) {
                if reported_net_tie.insert(num.clone()) {
                    report.errors.push(format!(
                        "Net-tie pad group contains unknown pad number '{}'.",
                        num
                    ));
                }
                continue;
            }
            if let Some(&prev) = pad_to_group.get(num) {
                if prev != g_idx && reported_net_tie.insert(num.clone()) {
                    report.errors.push(format!(
                        "Pad '{}' appears in more than one net-tie pad group.",
                        num
                    ));
                }
            } else {
                pad_to_group.insert(num.clone(), g_idx);
            }
        }
    }

    // 5. Pairwise pad checks: co-located drilled holes & overlapping distinct copper pads
    // (`FOOTPRINT_UTILS::CheckShortingPads`, `footprint_utils.cpp:234-308`).
    for i in 0..pads.len() {
        for j in (i + 1)..pads.len() {
            let a = &pads[i];
            let b = &pads[j];
            let a_drilled = a.has_drill && a.drill_w > 0.0 && a.drill_h > 0.0;
            let b_drilled = b.has_drill && b.drill_w > 0.0 && b.drill_h > 0.0;
            if a_drilled && b_drilled {
                if (a.x - b.x).abs() < 0.5e-6 && (a.y - b.y).abs() < 0.5e-6 {
                    report.errors.push(format!(
                        "Drilled holes co-located: pad '{}' and pad '{}' at ({:.4} mm, {:.4} mm).",
                        a.number, b.number, a.x, a.y
                    ));
                } else if hole_shapes_overlap(a, b) {
                    report.errors.push(format!(
                        "Drilled holes too close: pad '{}' and pad '{}' near ({:.4} mm, {:.4} mm).",
                        a.number,
                        b.number,
                        (a.x + b.x) * 0.5,
                        (a.y + b.y) * 0.5
                    ));
                }
            }

            // Same logical pad number -> allowed to overlap.
            if !a.number.is_empty() && a.number == b.number {
                continue;
            }
            // Same net-tie pad group -> allowed to overlap.
            if let (Some(ga), Some(gb)) = (pad_to_group.get(&a.number), pad_to_group.get(&b.number))
                && ga == gb
            {
                continue;
            }
            // Must share at least one copper layer.
            if (a.copper_mask & b.copper_mask) == 0 {
                continue;
            }
            if obbs_overlap(a, b) {
                report.errors.push(format!(
                    "Overlapping pads on copper layer: pad '{}' and pad '{}' near ({:.4} mm, {:.4} mm).",
                    a.number,
                    b.number,
                    (a.x + b.x) * 0.5,
                    (a.y + b.y) * 0.5
                ));
            }
        }
    }

    // 6. Duplicate item UUIDs inside the footprint (case-insensitive, matching `repair_footprint`).
    let dup_uuids = count_duplicate_footprint_uuids(fp);
    if dup_uuids > 0 {
        report.warnings.push(format!(
            "{dup_uuids} duplicate item UUID{} found (run Repair Footprint).",
            if dup_uuids == 1 { "" } else { "s" }
        ));
    }

    report
}

fn count_duplicate_footprint_uuids(fp: &Sexpr) -> usize {
    let mut seen: HashSet<String> = HashSet::new();
    let mut dups = 0usize;
    let uuid_of = |node: &Sexpr| -> Option<String> {
        let key = if node.get("uuid").is_some() {
            "uuid"
        } else if node.get("tstamp").is_some() {
            "tstamp"
        } else if node.key() == "group" && node.get("id").is_some() {
            "id"
        } else {
            return None;
        };
        let raw = node.get(key)?.arg(0);
        (!raw.is_empty()).then(|| raw.to_ascii_lowercase())
    };
    if let Some(u) = uuid_of(fp) {
        seen.insert(u);
    }
    for child in fp.items().iter().skip(1) {
        if let Some(u) = uuid_of(child)
            && !seen.insert(u)
        {
            dups += 1;
        }
    }
    dups
}

pub(super) fn build_footprint_checker_pages(
    footprint_name: &str,
    report: &FootprintCheckReport,
) -> Vec<Page> {
    let mut lines: Vec<(LineKind, String)> = Vec::new();
    lines.push((LineKind::Head, format!("Footprint Checker — {footprint_name}")));
    lines.push((LineKind::Gap, String::new()));
    if report.total() == 0 {
        lines.push((LineKind::Text, "No footprint issues found.".into()));
    } else {
        if !report.errors.is_empty() {
            lines.push((LineKind::Head, format!("Errors ({})", report.errors.len())));
            for e in &report.errors {
                lines.push((LineKind::Item, e.clone()));
            }
        }
        if !report.warnings.is_empty() {
            if !report.errors.is_empty() {
                lines.push((LineKind::Gap, String::new()));
            }
            lines.push((
                LineKind::Head,
                format!("Warnings ({})", report.warnings.len()),
            ));
            for w in &report.warnings {
                lines.push((LineKind::Item, w.clone()));
            }
        }
    }
    vec![Page {
        title: "Footprint Checker".into(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }]
}

impl KicadBloodPane {
    pub(super) fn check_footprint(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Footprint {
            return Err("Footprint Checker is only available in the Footprint Editor.".into());
        }
        let lib = self
            .libraries
            .get(&EditorMode::Footprint)
            .ok_or("No footprint library is open.")?;
        let (fp, _) = lib
            .read(cx)
            .current_symbol_for_check()
            .ok_or("No footprint is open in the Footprint Editor.")?;
        let name = fp.arg(0);
        let report = check_footprint_sexpr(&fp);
        let pages = build_footprint_checker_pages(&name, &report);
        self.resolution = Some(resolution::Report::static_report(
            "Footprint Checker",
            pages,
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;
    use core::prelude::v1::test;

    #[test]
    fn clean_smd_footprint_with_courtyard_has_zero_issues() {
        let fp = sexpr::parse(
            r#"(footprint "Demo:R_0603"
                (attr smd)
                (fp_rect (start -1.5 -0.8) (end 1.5 0.8) (layer "F.CrtYd"))
                (pad "1" smd rect (at -0.8 0) (size 0.8 0.9) (layers "F.Cu" "F.Paste" "F.Mask") (uuid "1111"))
                (pad "2" smd rect (at 0.8 0) (size 0.8 0.9) (layers "F.Cu" "F.Paste" "F.Mask") (uuid "2222")))"#,
        )
        .unwrap();
        let r = check_footprint_sexpr(&fp);
        assert_eq!(r.total(), 0, "expected clean footprint, got: {r:?}");
    }

    #[test]
    fn detects_missing_courtyard_type_mismatch_drill_overlap_and_net_tie_errors() {
        let fp = sexpr::parse(
            r#"(footprint "Demo:Bad"
                (attr smd)
                (net_tie_pad_groups "1,1,99" "1,2")
                (pad "1" thru_hole circle (at 0 0) (size 1.0 1.0) (layers "*.Cu") (uuid "aaaa"))
                (pad "2" thru_hole circle (at 0 0) (size 1.0 1.0) (drill 1.2) (layers "*.Cu") (uuid "bbbb"))
                (pad "3" thru_hole circle (at 0 0) (size 1.5 1.5) (drill 0.8) (layers "*.Cu") (uuid "cccc"))
                (pad "4" smd rect (at 5 0) (size 1 1) (drill 0.3) (layers "F.Cu") (uuid "dddd"))
                (pad "5" smd rect (at 5.4 0) (size 1 1) (layers "F.Cu") (uuid "dddd")))"#,
        )
        .unwrap();
        let r = check_footprint_sexpr(&fp);
        assert!(r.warnings.iter().any(|w| w.contains("no courtyard")));
        assert!(
            r.warnings
                .iter()
                .any(|w| w.contains("expected 'Through hole'; actual 'SMD'"))
        );
        assert!(r.errors.iter().any(|e| e.contains("pad '1'") && e.contains("no hole")));
        assert!(r.warnings.iter().any(|w| w.contains("pad '2'") && w.contains("drill is larger")));
        assert!(r.warnings.iter().any(|w| w.contains("SMD pad '4'") && w.contains("drill hole")));
        assert!(r.errors.iter().any(|e| e.contains("unknown pad number '99'")));
        // Pad 1 appears in group 0 (repeated harmlessly) AND group 1 -> reported once.
        assert_eq!(
            r.errors
                .iter()
                .filter(|e| e.contains("Pad '1' appears in more than one net-tie pad group"))
                .count(),
            1
        );
        // Pads 2 & 3 have co-located drilled holes at (0, 0).
        assert!(r.errors.iter().any(|e| e.contains("Drilled holes co-located")));
        // Pads 4 & 5 overlap on F.Cu.
        assert!(r.errors.iter().any(|e| e.contains("Overlapping pads on copper layer: pad '4' and pad '5'")));
        // Duplicate UUID "dddd" on pads 4 & 5.
        assert!(r.warnings.iter().any(|w| w.contains("1 duplicate item UUID")));
    }

    #[test]
    fn allow_missing_courtyard_and_same_logical_pad_and_net_tie_suppress_false_positives() {
        let fp = sexpr::parse(
            r#"(footprint "Demo:NetTie"
                (attr smd allow_missing_courtyard)
                (net_tie_pad_groups "1,2")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "1111"))
                (pad "1" smd rect (at 0.2 0) (size 1 1) (layers "F.Cu") (uuid "2222"))
                (pad "2" smd rect (at 0.4 0) (size 1 1) (layers "F.Cu") (uuid "3333"))
                (pad "3" smd rect (at 0 0) (size 1 1) (layers "B.Cu") (uuid "4444")))"#,
        )
        .unwrap();
        let r = check_footprint_sexpr(&fp);
        assert_eq!(r.total(), 0, "expected 0 issues, got: {r:?}");
    }

    #[test]
    fn circle_rect_rotation_drilled_hole_proximity_and_open_courtyard_match_kicad() {
        // 1. Circle vs rect: Ø2 SMD circle at (0,0) and 1x1 SMD rect at (1.4,1.4) do NOT overlap
        // (nearest corner distance = hypot(0.9, 0.9) = 1.273 > radius 1.0).
        let circle_rect = sexpr::parse(
            r#"(footprint "Demo:CR"
                (attr smd allow_missing_courtyard)
                (pad "1" smd circle (at 0 0) (size 2 2) (layers "F.Cu") (uuid "1111"))
                (pad "2" smd rect (at 1.4 1.4) (size 1 1) (layers "F.Cu") (uuid "2222")))"#,
        )
        .unwrap();
        assert_eq!(check_footprint_sexpr(&circle_rect).total(), 0);

        // 2. Y-down KiCad rotation sign: F.Cu SMD 1 at (0,0,45°) size 4x0.4 runs through (1,-1),
        // NOT (1,1).
        let rot_hit = sexpr::parse(
            r#"(footprint "Demo:RotHit"
                (attr smd allow_missing_courtyard)
                (pad "1" smd rect (at 0 0 45) (size 4 0.4) (layers "F.Cu") (uuid "1111"))
                (pad "2" smd rect (at 1 -1) (size 0.2 0.2) (layers "F.Cu") (uuid "2222")))"#,
        )
        .unwrap();
        assert!(
            check_footprint_sexpr(&rot_hit)
                .errors
                .iter()
                .any(|e| e.contains("Overlapping pads"))
        );
        let rot_miss = sexpr::parse(
            r#"(footprint "Demo:RotMiss"
                (attr smd allow_missing_courtyard)
                (pad "1" smd rect (at 0 0 45) (size 4 0.4) (layers "F.Cu") (uuid "1111"))
                (pad "2" smd rect (at 1 1) (size 0.2 0.2) (layers "F.Cu") (uuid "2222")))"#,
        )
        .unwrap();
        assert_eq!(check_footprint_sexpr(&rot_miss).total(), 0);

        // 3. Drilled holes too close checked BEFORE same-logical-pad exemption: two Ø2 PTH pads
        // both numbered "1" with Ø1 drills at (0,0) and (0.3,0).
        let holes_close = sexpr::parse(
            r#"(footprint "Demo:HolesClose"
                (attr through_hole allow_missing_courtyard)
                (pad "1" thru_hole circle (at 0 0) (size 2 2) (drill 1) (layers "*.Cu") (uuid "1111"))
                (pad "1" thru_hole circle (at 0.3 0) (size 2 2) (drill 1) (layers "*.Cu") (uuid "2222")))"#,
        )
        .unwrap();
        assert!(
            check_footprint_sexpr(&holes_close)
                .errors
                .iter()
                .any(|e| e.contains("Drilled holes too close"))
        );

        // 4. Open single F.CrtYd line is malformed AND does not satisfy closed courtyard.
        let open_crtyd = sexpr::parse(
            r#"(footprint "Demo:OpenCrtyd"
                (attr smd)
                (fp_line (start 0 0) (end 2 0) (layer "F.CrtYd"))
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (uuid "1111")))"#,
        )
        .unwrap();
        let r = check_footprint_sexpr(&open_crtyd);
        assert!(r.warnings.iter().any(|w| w.contains("Malformed courtyard on F.CrtYd")));
        assert!(r.warnings.iter().any(|w| w.contains("no courtyard")));

        // 5. Drill offset shifts copper center only (`pad.cpp:1825-1833`):
        // Ø2 PTH at (0,0) with (drill 0.4 (offset 0.5 0)) has copper centered at (0.5,0) r=1.0,
        // overlapping Ø0.4 SMD at (1.4,0) r=0.2 (distance 0.9 < 1.2).
        let drill_offset = sexpr::parse(
            r#"(footprint "Demo:Offset"
                (attr through_hole allow_missing_courtyard)
                (pad "1" thru_hole circle (at 0 0) (size 2 2) (drill 0.4 (offset 0.5 0)) (layers "*.Cu") (uuid "1111"))
                (pad "2" smd circle (at 1.4 0) (size 0.4 0.4) (layers "F.Cu") (uuid "2222")))"#,
        )
        .unwrap();
        assert!(
            check_footprint_sexpr(&drill_offset)
                .errors
                .iter()
                .any(|e| e.contains("Overlapping pads"))
        );

        // 6. Oval copper treated as capsule (`pad.cpp:1356-1368`):
        // F.Cu oval 4x2 at (0,0) has cap centers at (-1,0) and (1,0) with r=1.0;
        // rect 0.2x0.2 at (1.9, 0.9) has nearest corner (1.8, 0.8) at dist 1.131 > 1.0 -> clean.
        let oval_clear = sexpr::parse(
            r#"(footprint "Demo:OvalClear"
                (attr smd allow_missing_courtyard)
                (pad "1" smd oval (at 0 0) (size 4 2) (layers "F.Cu") (uuid "1111"))
                (pad "2" smd rect (at 1.9 0.9) (size 0.2 0.2) (layers "F.Cu") (uuid "2222")))"#,
        )
        .unwrap();
        assert_eq!(check_footprint_sexpr(&oval_clear).total(), 0);
    }
}
