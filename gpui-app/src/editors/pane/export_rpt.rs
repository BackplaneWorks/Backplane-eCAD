//! KiCad's Generate Footprint Report (`.rpt`) File
//! (`pcbnew.EditorControl.generateReportFile`,
//! `pcbnew/dialogs/dialog_gen_footprint_position.cpp:564-616`,
//! `pcbnew/exporters/place_file_exporter.cpp:293-429`,
//! `pcbnew/pad.cpp:2544-2557`).
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use std::cmp::Ordering;
use std::collections::HashSet;

/// Case-insensitive natural string comparison matching KiCad's `StrNumCmp(..., CMP_T::IGNORE_CASE)`.
pub(super) fn natural_cmp_nocase(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let (mut i, mut j) = (0usize, 0usize);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let i0 = i;
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            let j0 = j;
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let na = &a[i0..i];
            let nb = &b[j0..j];
            let sa = na.trim_start_matches('0');
            let sb = nb.trim_start_matches('0');
            let ord = sa.len().cmp(&sb.len()).then_with(|| sa.cmp(sb));
            if ord != Ordering::Equal {
                return ord;
            }
            // Equal numeric values: continue comparing suffixes immediately (`common/string_utils.cpp:911-975`),
            // so e.g. "R01A" precedes "R1B".
        } else {
            let ca = ab[i].to_ascii_uppercase();
            let cb = bb[j].to_ascii_uppercase();
            let ord = ca.cmp(&cb);
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    (i < ab.len()).cmp(&(j < bb.len()))
}

fn footprint_prop(fp: &Sexpr, prop_name: &str, legacy_kind: &str) -> String {
    for prop in fp.all("property") {
        let is_private = matches!(prop.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
        let name_idx = if is_private { 2 } else { 1 };
        let val_idx = name_idx + 1;
        if prop
            .items()
            .get(name_idx)
            .is_some_and(|n| n.text() == prop_name)
        {
            return prop
                .items()
                .get(val_idx)
                .map(|v| v.text().to_owned())
                .unwrap_or_default();
        }
    }
    for t in fp.all("fp_text") {
        if t.arg(0) == legacy_kind {
            return t.arg(1);
        }
    }
    String::new()
}

/// KiCad's `UnescapeString` (`common/string_utils.cpp`) for field values in `.rpt`.
pub(super) fn unescape_kicad_string(s: &str) -> String {
    if !s.contains('{') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('{') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        if let Some(end) = after.find('}') {
            let token = &after[..end];
            let repl = match token {
                "slash" => Some("/"),
                "colon" => Some(":"),
                "lt" => Some("<"),
                "gt" => Some(">"),
                "dblquote" => Some("\""),
                "backslash" => Some("\\"),
                "bar" => Some("|"),
                "qmark" => Some("?"),
                "star" => Some("*"),
                "lbrace" => Some("{"),
                "rbrace" => Some("}"),
                _ => None,
            };
            if let Some(r) = repl {
                out.push_str(r);
                rest = &after[end + 1..];
                continue;
            }
        }
        out.push('{');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn footprint_value_for_variant(fp: &Sexpr, active_variant: Option<&str>) -> String {
    let mut val = footprint_prop(fp, "Value", "value");
    if let Some(variant) = active_variant.filter(|v| !v.is_empty()) {
        for v in fp.all("variant") {
            let vname = v
                .get("name")
                .map(|n| n.arg(0))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| v.arg(0));
            if !crate::engine::same_variant_name(&vname, variant) {
                continue;
            }
            for f in v.all("field") {
                if f.get("name").is_some_and(|n| n.arg(0) == "Value")
                    && let Some(ov) = f.get("value")
                {
                    val = ov.arg(0);
                }
            }
        }
    }
    unescape_kicad_string(&val)
}

fn legacy_pad_shape(pad: &Sexpr) -> &'static str {
    let raw = pad.arg(2);
    if raw == "roundrect" {
        let has_pos_ratio = pad
            .get("chamfer_ratio")
            .and_then(|c| c.num(0))
            .is_some_and(|r| r > 0.0);
        let has_chamfer_corners = pad
            .get("chamfer")
            .is_some_and(|c| c.items().len() > 1);
        if has_pos_ratio || has_chamfer_corners {
            return "Chamferedrect";
        }
    }
    match raw.as_str() {
        "circle" => "Circle",
        "oval" => "Oval",
        "rect" => "Rect",
        "trapezoid" => "Trap",
        "roundrect" => "Roundrect",
        "chamfered_rect" => "Chamferedrect",
        "custom" => "CustomShape",
        _ => "???",
    }
}

fn pad_layer_name(pad: &Sexpr) -> &'static str {
    let mut mask = 0usize;
    if let Some(layers) = pad.get("layers") {
        for item in layers.items().iter().skip(1) {
            match item.text().as_str() {
                "B.Cu" => mask |= 1,
                "F.Cu" => mask |= 2,
                "*.Cu" | "F&B.Cu" => mask |= 3,
                _ => {}
            }
        }
    }
    ["nocopper", "back", "front", "both"][mask]
}

fn pad_drill_and_offset(pad: &Sexpr) -> (f64, (f64, f64)) {
    let Some(drill) = pad.get("drill") else {
        return (0.0, (0.0, 0.0));
    };
    let mut drill_x = 0.0f64;
    for item in drill.items().iter().skip(1) {
        if let Sexpr::Atom(a) = item {
            if a == "oval" {
                continue;
            }
            if let Ok(v) = a.parse::<f64>() {
                drill_x = v;
                break;
            }
        }
    }
    let offset = drill
        .get("offset")
        .map(|o| (o.num(0).unwrap_or(0.0), o.num(1).unwrap_or(0.0)))
        .unwrap_or((0.0, 0.0));
    (drill_x, offset)
}

/// Physical PCB layers in KiCad's `LSET::PhysicalLayersMask()` (`common/lset.cpp:651-696`):
/// copper, silk, mask, adhesive, and paste (excludes `Edge.Cuts`, `*.Fab`, `*.CrtYd`, `Dwgs.User`,
/// `Cmts.User`, `Eco*.User`, `User.*`, `Margin`, `Rescue`).
fn is_physical_layer(name: &str) -> bool {
    name.ends_with(".Cu")
        || name.ends_with(".SilkS")
        || name.ends_with(".Silkscreen")
        || name.ends_with(".Mask")
        || name.ends_with(".Paste")
        || name.ends_with(".Adhes")
        || name.ends_with(".Adhesive")
}

fn layer_visible_physical(name: &str, hidden_layers: &HashSet<String>) -> bool {
    if name == "*.Cu" || name == "F&B.Cu" {
        return !hidden_layers.contains("F.Cu") || !hidden_layers.contains("B.Cu");
    }
    is_physical_layer(name) && !hidden_layers.contains(name)
}

fn node_visible_physical(node: &Sexpr, hidden_layers: &HashSet<String>) -> bool {
    if let Some(l) = node.get("layer") {
        return layer_visible_physical(&l.arg(0), hidden_layers);
    }
    if let Some(ls) = node.get("layers") {
        return ls
            .items()
            .iter()
            .skip(1)
            .any(|it| layer_visible_physical(&it.text(), hidden_layers));
    }
    false
}

fn stroke_half_width(node: &Sexpr) -> f64 {
    let w = node
        .get("width")
        .and_then(|n| n.num(0))
        .or_else(|| {
            node.get("stroke")
                .and_then(|s| s.get("width"))
                .and_then(|w| w.num(0))
        })
        .unwrap_or(0.0);
    if w.is_finite() && w > 0.0 {
        w * 0.5
    } else {
        0.0
    }
}

fn extend_bbox_pad(bbox: &mut Option<(f64, f64, f64, f64)>, x: f64, y: f64, pad: f64) {
    if !x.is_finite() || !y.is_finite() {
        return;
    }
    let p = if pad.is_finite() && pad > 0.0 { pad } else { 0.0 };
    match bbox {
        Some((min_x, min_y, max_x, max_y)) => {
            *min_x = min_x.min(x - p);
            *min_y = min_y.min(y - p);
            *max_x = max_x.max(x + p);
            *max_y = max_y.max(y + p);
        }
        None => *bbox = Some((x - p, y - p, x + p, y + p)),
    }
}

/// Read a footprint's pose `(x, y, rot_deg, scale_x, scale_y)` from either KiCad 10+
/// `(transform (translate x y) (rotate deg) (scale sx sy))` or classic `(at x y [deg])`
/// (`engine/drills.rs:301-304`).
fn footprint_pose(fp: &Sexpr) -> (f64, f64, f64, f64, f64) {
    if let Some(t) = fp.get("transform") {
        let (x, y) = t
            .get("translate")
            .map(|p| (p.num(0).unwrap_or(0.0), p.num(1).unwrap_or(0.0)))
            .unwrap_or((0.0, 0.0));
        let rot = t.get("rotate").and_then(|r| r.num(0)).unwrap_or(0.0);
        let (sx, sy) = t
            .get("scale")
            .map(|s| (s.num(0).unwrap_or(1.0), s.num(1).unwrap_or(1.0)))
            .unwrap_or((1.0, 1.0));
        return (x, y, rot, sx, sy);
    }
    let (x, y, rot) = fp
        .get("at")
        .map(|a| (a.num(0).unwrap_or(0.0), a.num(1).unwrap_or(0.0), a.num(2).unwrap_or(0.0)))
        .unwrap_or((0.0, 0.0, 0.0));
    (x, y, rot, 1.0, 1.0)
}

fn collect_shape_bbox(
    node: &Sexpr,
    transform: impl Fn(f64, f64) -> (f64, f64),
    bbox: &mut Option<(f64, f64, f64, f64)>,
) {
    let hw = stroke_half_width(node);
    match node.key() {
        "segment" | "gr_line" | "fp_line" => {
            for k in ["start", "end"] {
                if let Some(p) = node.get(k) {
                    let (x, y) = transform(p.num(0).unwrap_or(0.0), p.num(1).unwrap_or(0.0));
                    extend_bbox_pad(bbox, x, y, hw);
                }
            }
        }
        "gr_rect" | "fp_rect" => {
            if let (Some(p0), Some(p1)) = (node.get("start"), node.get("end")) {
                let (x0, y0) = (p0.num(0).unwrap_or(0.0), p0.num(1).unwrap_or(0.0));
                let (x1, y1) = (p1.num(0).unwrap_or(0.0), p1.num(1).unwrap_or(0.0));
                for (lx, ly) in [(x0, y0), (x0, y1), (x1, y0), (x1, y1)] {
                    let (x, y) = transform(lx, ly);
                    extend_bbox_pad(bbox, x, y, hw);
                }
            }
        }
        "arc" | "gr_arc" | "fp_arc" => {
            let pts: [Option<(f64, f64)>; 3] = ["start", "mid", "end"].map(|k| {
                node.get(k)
                    .map(|p| transform(p.num(0).unwrap_or(0.0), p.num(1).unwrap_or(0.0)))
            });
            for (x, y) in pts.into_iter().flatten() {
                extend_bbox_pad(bbox, x, y, hw);
            }
            if let [Some((x0, y0)), Some((x1, y1)), Some((x2, y2))] = pts {
                let d = 2.0 * (x0 * (y1 - y2) + x1 * (y2 - y0) + x2 * (y0 - y1));
                if d.abs() > 1e-12 {
                    let u0 = x0 * x0 + y0 * y0;
                    let u1 = x1 * x1 + y1 * y1;
                    let u2 = x2 * x2 + y2 * y2;
                    let cx = (u0 * (y1 - y2) + u1 * (y2 - y0) + u2 * (y0 - y1)) / d;
                    let cy = (u0 * (x2 - x1) + u1 * (x0 - x2) + u2 * (x1 - x0)) / d;
                    let r = (x0 - cx).hypot(y0 - cy);
                    if cx.is_finite() && cy.is_finite() && r.is_finite() {
                        let tau = std::f64::consts::TAU;
                        let norm = |a: f64| a.rem_euclid(tau);
                        let a0 = (y0 - cy).atan2(x0 - cx);
                        let a1 = (y1 - cy).atan2(x1 - cx);
                        let a2 = (y2 - cy).atan2(x2 - cx);
                        let ccw_end = norm(a2 - a0);
                        let ccw_mid = norm(a1 - a0);
                        let (sweep_start, sweep_len) = if ccw_mid <= ccw_end {
                            (a0, ccw_end)
                        } else {
                            (a2, norm(a0 - a2))
                        };
                        let cardinals = [
                            (0.0, cx + r, cy),
                            (std::f64::consts::FRAC_PI_2, cx, cy + r),
                            (std::f64::consts::PI, cx - r, cy),
                            (3.0 * std::f64::consts::FRAC_PI_2, cx, cy - r),
                        ];
                        for (theta, px, py) in cardinals {
                            if norm(theta - sweep_start) <= sweep_len + 1e-9 {
                                extend_bbox_pad(bbox, px, py, hw);
                            }
                        }
                    }
                }
            }
        }
        "via" => {
            if let Some(p) = node.get("at") {
                let r = node.get("size").and_then(|s| s.num(0)).unwrap_or(0.0) * 0.5;
                let (x, y) = transform(p.num(0).unwrap_or(0.0), p.num(1).unwrap_or(0.0));
                extend_bbox_pad(bbox, x, y, r);
            }
        }
        "pad" => {
            if let Some(p) = node.get("at") {
                let (sx, sy) = node
                    .get("size")
                    .map(|s| (s.num(0).unwrap_or(0.0), s.num(1).unwrap_or(0.0)))
                    .unwrap_or((0.0, 0.0));
                let (rx, ry) = (sx * 0.5, sy * 0.5);
                let prot = p.num(2).unwrap_or(0.0);
                let (s, c) = prot.to_radians().sin_cos();
                let shape = node.arg(2);
                let (hx, hy) = if shape == "circle" {
                    let r = rx.max(ry);
                    (r, r)
                } else if shape == "oval" {
                    // `pad.cpp:1356-1368`: oval pads are a stroked segment (stadium).
                    let r = rx.min(ry);
                    (
                        r + (rx - r) * c.abs() + (ry - r) * s.abs(),
                        r + (rx - r) * s.abs() + (ry - r) * c.abs(),
                    )
                } else {
                    (rx * c.abs() + ry * s.abs(), rx * s.abs() + ry * c.abs())
                };
                let (cx, cy) = transform(p.num(0).unwrap_or(0.0), p.num(1).unwrap_or(0.0));
                extend_bbox_pad(bbox, cx - hx, cy - hy, 0.0);
                extend_bbox_pad(bbox, cx + hx, cy + hy, 0.0);
            }
        }
        "gr_circle" | "fp_circle" => {
            if let (Some(c), Some(e)) = (node.get("center"), node.get("end")) {
                let (cx, cy) = transform(c.num(0).unwrap_or(0.0), c.num(1).unwrap_or(0.0));
                let (ex, ey) = transform(e.num(0).unwrap_or(0.0), e.num(1).unwrap_or(0.0));
                let r = (ex - cx).hypot(ey - cy) + hw;
                extend_bbox_pad(bbox, cx, cy, r);
            }
        }
        "gr_poly" | "fp_poly" | "gr_curve" | "fp_curve" => {
            if let Some(pts) = node.get("pts") {
                for xy in pts.all("xy") {
                    let (x, y) = transform(xy.num(0).unwrap_or(0.0), xy.num(1).unwrap_or(0.0));
                    extend_bbox_pad(bbox, x, y, hw);
                }
            }
        }
        "zone" => {
            if let Some(poly) = node.get("polygon").and_then(|p| p.get("pts")) {
                for xy in poly.all("xy") {
                    let (x, y) = transform(xy.num(0).unwrap_or(0.0), xy.num(1).unwrap_or(0.0));
                    extend_bbox_pad(bbox, x, y, 0.0);
                }
            }
        }
        _ => {}
    }
}

/// Compute the board upper-left corner `(min_x, min_y)` in mm over visible physical layers
/// (`BOARD::ComputeBoundingBox(false, true)`, `board.cpp:2573-2639`; `(0, 0)` if empty).
pub(super) fn board_visible_physical_upper_left(
    board: &Sexpr,
    hidden_layers: &HashSet<String>,
) -> (f64, f64) {
    let mut bbox = None;
    for node in board.items() {
        if matches!(node.key(), "footprint" | "module") {
            let fp_layer = node.get("layer").map(|l| l.arg(0)).unwrap_or_default();
            if hidden_layers.contains(&fp_layer) {
                continue;
            }
            let (fx, fy, rot_deg, sx, sy) = footprint_pose(node);
            // `footprint.cpp:2413-2465`: seed ±0.25 mm at anchor and merge all pads and non-private
            // footprint graphics (including Fab/CrtYd) when the footprint itself is visible.
            extend_bbox_pad(&mut bbox, fx, fy, 0.25);
            let rad = rot_deg.to_radians();
            let (s, c) = rad.sin_cos();
            let xform = |lx: f64, ly: f64| {
                let lx = lx * sx;
                let ly = ly * sy;
                (fx + lx * c + ly * s, fy - lx * s + ly * c)
            };
            let is_transform = node.get("transform").is_some();
            let private_layers: HashSet<String> = node
                .get("private_layers")
                .map(|pl| pl.items().iter().skip(1).map(|it| it.text()).collect())
                .unwrap_or_default();
            for child in node.items() {
                if child.key() == "pad" {
                    collect_shape_bbox(child, xform, &mut bbox);
                } else if child.key() == "zone" {
                    // `pcb_writer_v10.cpp:2669` writes board-space `GetBoardOutline()` for legacy
                    // `(at ...)` footprints, whereas `pcb_io_kicad_sexpr.cpp:3836` writes local
                    // `Outline()` for modern `(transform ...)` footprints.
                    if is_transform {
                        collect_shape_bbox(child, xform, &mut bbox);
                    } else {
                        collect_shape_bbox(child, |x, y| (x, y), &mut bbox);
                    }
                } else if child.key().starts_with("fp_") && child.key() != "fp_text" {
                    let is_private_flag = child
                        .items()
                        .iter()
                        .skip(1)
                        .any(|it| matches!(it, Sexpr::Atom(a) if a == "private"));
                    let on_private_layer = child
                        .get("layer")
                        .is_some_and(|l| private_layers.contains(&l.arg(0)));
                    if !is_private_flag && !on_private_layer {
                        collect_shape_bbox(child, xform, &mut bbox);
                    }
                }
            }
        } else if node_visible_physical(node, hidden_layers) {
            collect_shape_bbox(node, |x, y| (x, y), &mut bbox);
        }
    }
    bbox.map_or((0.0, 0.0), |(min_x, min_y, _, _)| (min_x, min_y))
}

/// Format KiCad's `.rpt` footprint report (`PLACE_FILE_EXPORTER::GenReportData`,
/// `place_file_exporter.cpp:293-429`).
pub(super) fn format_rpt_file(
    board: &Sexpr,
    units_mm: bool,
    active_variant: Option<&str>,
    hidden_layers: &HashSet<String>,
    date_iso: &str,
) -> (String, usize) {
    let conv = if units_mm { 1.0 } else { 1.0 / 25.4 };
    let unit_text = if units_mm {
        "## Unit = mm, Angle = deg.\n"
    } else {
        "## Unit = inches, Angle = deg.\n"
    };

    let mut out = String::new();
    out.push_str(&format!("## Footprint report - date {date_iso}\n"));
    out.push_str("## Printed by KiCad version Blood\n");
    out.push_str(unit_text);
    out.push_str("\n$BeginDESCRIPTION\n");

    let (ul_x, ul_y) = board_visible_physical_upper_left(board, hidden_layers);
    out.push_str("\n$BOARD\n");
    out.push_str(&format!(
        "upper_left_corner {:9.6} {:9.6}\n",
        ul_x * conv,
        ul_y * conv
    ));
    out.push_str("$EndBOARD\n\n");

    let mut footprints: Vec<(&Sexpr, String)> = board
        .items()
        .iter()
        .filter(|n| matches!(n.key(), "footprint" | "module"))
        .map(|fp| (fp, footprint_prop(fp, "Reference", "reference")))
        .collect();
    footprints.sort_by(|a, b| natural_cmp_nocase(&a.1, &b.1));

    let count = footprints.len();
    for (fp, reference) in footprints {
        let value = footprint_value_for_variant(fp, active_variant);
        let fpid = fp.arg(0);

        out.push_str(&format!("$MODULE {reference}\n"));
        out.push_str(&format!("reference {reference}\n"));
        out.push_str(&format!("value {value}\n"));
        out.push_str(&format!("footprint {fpid}\n"));

        let mut is_smd = false;
        let mut is_tht = false;
        if let Some(attr) = fp.get("attr") {
            for item in attr.items().iter().skip(1) {
                match item.text().as_str() {
                    "smd" => is_smd = true,
                    "through_hole" => is_tht = true,
                    _ => {}
                }
            }
        }
        out.push_str("attribut");
        if !is_smd && !is_tht {
            out.push_str(" virtual");
        }
        if is_smd {
            out.push_str(" smd");
        }
        if is_tht {
            out.push_str(" none");
        }
        out.push('\n');

        let (fx, fy, frot, _, _) = footprint_pose(fp);
        out.push_str(&format!(
            "position {:9.6} {:9.6}  orientation {:.2}\n",
            fx * conv,
            fy * conv,
            frot
        ));

        let layer = fp.get("layer").map(|l| l.arg(0)).unwrap_or_default();
        match layer.as_str() {
            "F.Cu" => out.push_str("layer front\n"),
            "B.Cu" => out.push_str("layer back\n"),
            _ => out.push_str("layer other\n"),
        }

        let mut pads: Vec<(&Sexpr, String)> = fp
            .all("pad")
            .map(|p| (p, p.arg(0)))
            .collect();
        pads.sort_by(|a, b| natural_cmp_nocase(&a.1, &b.1));

        for (pad, num) in pads {
            out.push_str(&format!("$PAD \"{num}\"\n"));
            let shape = legacy_pad_shape(pad);
            let layer_str = pad_layer_name(pad);
            out.push_str(&format!("Shape {shape} Layer {layer_str}\n"));

            let (px, py, prot) = pad
                .get("at")
                .map(|a| (a.num(0).unwrap_or(0.0), a.num(1).unwrap_or(0.0), a.num(2).unwrap_or(0.0)))
                .unwrap_or((0.0, 0.0, 0.0));
            let (sx, sy) = pad
                .get("size")
                .map(|s| (s.num(0).unwrap_or(0.0), s.num(1).unwrap_or(0.0)))
                .unwrap_or((0.0, 0.0));
            out.push_str(&format!(
                "position {:9.6} {:9.6} size {:9.6} {:9.6} orientation {:.2}\n",
                px * conv,
                py * conv,
                sx * conv,
                sy * conv,
                prot
            ));

            let (drill_x, (ox, oy)) = pad_drill_and_offset(pad);
            out.push_str(&format!("drill {:9.6}\n", drill_x * conv));
            out.push_str(&format!(
                "shape_offset {:9.6} {:9.6}\n",
                ox * conv,
                oy * conv
            ));
            out.push_str("$EndPAD\n");
        }

        out.push_str(&format!("$EndMODULE {reference}\n\n"));
    }

    out.push_str("$EndDESCRIPTION\n");
    (out, count)
}

impl KicadBloodPane {
    pub(super) fn export_footprint_report(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Export Footprint Report (.rpt) is only available on boards.".into());
        }
        let units_mm = !self.ui.status_bar.use_inches && !self.ui.status_bar.use_mils;
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let _turn = sheet.doc.turn()?;
        let active_variant = crate::engine::agents::current_variant(sheet.doc.handle(), 3)?;
        let board_path = sheet.doc.path().to_owned();
        let text = sheet.doc.text()?;
        let tree =
            sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", board_path.display()))?;
        let hidden_layers: HashSet<String> = sheet
            .layers
            .iter()
            .filter(|l| sheet.scene.hidden.contains(&l.id))
            .map(|l| l.name.clone())
            .collect();
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let date_iso = super::export_cmp::iso8601_from_secs(now_secs);
        let (rpt_text, count) = format_rpt_file(
            &tree,
            units_mm,
            active_variant.as_deref(),
            &hidden_layers,
            &date_iso,
        );

        let dir = board_path.parent().unwrap_or(Path::new("."));
        let suggested = board_path.with_extension("rpt");
        let suggested_name = suggested.file_name().and_then(|n| n.to_str());
        let prompt = cx.prompt_for_new_path(dir, suggested_name);
        cx.spawn(async move |this, cx| {
            let note = match prompt.await {
                Ok(Ok(None)) => return,
                Ok(Ok(Some(dest))) => {
                    let shown = dest.display().to_string();
                    match cx
                        .background_executor()
                        .spawn(async move { std::fs::write(&dest, rpt_text) })
                        .await
                    {
                        Ok(()) => format!(
                            "Exported footprint report ({} footprint{}) to {shown}",
                            count,
                            if count == 1 { "" } else { "s" }
                        ),
                        Err(e) => format!("Failed to create file '{shown}': {e}"),
                    }
                }
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |this, cx| {
                this.message = Some(note);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn format_rpt_sorts_naturally_honors_variant_and_formats_pads() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_rect (start 10 20) (end 60 50) (layer "F.SilkS"))
                (footprint "Resistor_SMD:R_0603" (layer "F.Cu") (at 25 30 90) (attr smd)
                    (property "Reference" "R10")
                    (property "Value" "10k")
                    (variant (name "Prod") (field (name "Value") (value "22k")))
                    (pad "10" smd roundrect (at 0.8 0 90) (size 0.8 0.9) (layers "F.Cu" "F.Paste" "F.Mask"))
                    (pad "2" smd rect (at -0.8 0 90) (size 0.8 0.9) (layers "F.Cu")))
                (module "Connector:PinHeader_1x02" (layer "B.Cu") (at 40 35 0) (attr through_hole)
                    (fp_text reference "R2")
                    (fp_text value "HDR")
                    (pad "1" thru_hole oval (at 0 0 0) (size 1.7 1.7) (drill oval 1.0 1.2 (offset 0.1 -0.2)) (layers "*.Cu" "*.Mask"))))"#,
        )
        .unwrap();

        let (text, count) = format_rpt_file(
            &board,
            true,
            Some("Prod"),
            &HashSet::new(),
            "2026-01-01T00:00:00",
        );
        assert_eq!(count, 2);
        // R2 must sort before R10 (natural order), and pad "2" before pad "10".
        let pos_r2 = text.find("$MODULE R2\n").unwrap();
        let pos_r10 = text.find("$MODULE R10\n").unwrap();
        assert!(pos_r2 < pos_r10);
        assert!(text.contains("upper_left_corner 10.000000 20.000000\n"));
        assert!(text.contains("value 22k\n"));
        assert!(text.contains("attribut none\n"));
        assert!(text.contains("attribut smd\n"));
        assert!(text.contains("layer back\n"));
        assert!(text.contains("layer front\n"));
        assert!(text.contains("Shape Oval Layer both\n"));
        assert!(text.contains("drill  1.000000\n"));
        assert!(text.contains("shape_offset  0.100000 -0.200000\n"));
        let pos_p2 = text.find("$PAD \"2\"\n").unwrap();
        let pos_p10 = text.find("$PAD \"10\"\n").unwrap();
        assert!(pos_p2 < pos_p10);
        assert!(text.ends_with("$EndDESCRIPTION\n"));
    }

    #[test]
    fn format_rpt_converts_to_inches_when_metric_off() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_rect (start 25.4 50.8) (end 76.2 101.6) (layer "F.SilkS"))
                (footprint "Test:FP" (layer "F.Cu") (at 50.8 76.2 0)
                    (property "Reference" "U1")
                    (property "Value" "V")))"#,
        )
        .unwrap();
        let (text, count) = format_rpt_file(&board, false, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert_eq!(count, 1);
        assert!(text.contains("## Unit = inches, Angle = deg.\n"));
        assert!(text.contains("upper_left_corner  1.000000  2.000000\n"));
        assert!(text.contains("attribut virtual\n"));
        assert!(text.contains("position  2.000000  3.000000  orientation 0.00\n"));
    }

    #[test]
    fn upper_left_tracks_visible_physical_layers_and_unescapes_value() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (gr_rect (start 0 0) (end 60 50) (layer "Edge.Cuts"))
                (gr_line (start -50 -50) (end 0 0) (layer "F.Fab"))
                (gr_line (start -40 -40) (end 0 0) (layer "F.CrtYd"))
                (segment (start 10 10) (end 20 10) (width 0.2) (layer "F.Cu"))
                (gr_line (start -100 -100) (end 0 0) (layer "Dwgs.User"))
                (footprint "Test:FP" (layer "F.Cu") (at 20 25 0)
                    (property "Reference" "R1")
                    (property "Value" "10k{slash}1%")))"#,
        )
        .unwrap();

        // Edge.Cuts, F.Fab, F.CrtYd, and Dwgs.User are excluded from PhysicalLayersMask;
        // 0.2-wide F.Cu segment from (10,10) extends to (9.9, 9.9).
        let (vis, _) = format_rpt_file(&board, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert!(vis.contains("upper_left_corner  9.900000  9.900000\n"));
        assert!(vis.contains("value 10k/1%\n"));

        // With F.Cu hidden: no visible physical items remain -> (0, 0).
        let hidden = HashSet::from(["F.Cu".to_owned()]);
        let (hid, _) = format_rpt_file(&board, true, None, &hidden, "2026-01-01T00:00:00");
        assert!(hid.contains("upper_left_corner  0.000000  0.000000\n"));

        // Arc cardinal extrema: (3,4)-(0,-5)-(-3,4) width 0.2 sweeps through (-5,0),(0,-5),(5,0).
        let arc_board = sexpr::parse(
            r#"(kicad_pcb
                (gr_arc (start 3 4) (mid 0 -5) (end -3 4) (stroke (width 0.2)) (layer "F.Cu")))"#,
        )
        .unwrap();
        let (arc_rpt, _) =
            format_rpt_file(&arc_board, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert!(arc_rpt.contains("upper_left_corner -5.100000 -5.100000\n"));
    }

    #[test]
    fn chamfered_roundrect_fb_cu_and_natural_suffix_sort() {
        assert_eq!(natural_cmp_nocase("R01A", "R1B"), Ordering::Less);
        assert_eq!(natural_cmp_nocase("R1B", "R01A"), Ordering::Greater);
        // `string_utils.cpp:950-991`: EOF precedes remaining suffix, uppercase folds before `_`.
        assert_eq!(natural_cmp_nocase("R001", "R1A"), Ordering::Less);
        assert_eq!(natural_cmp_nocase("R1A", "R001"), Ordering::Greater);
        assert_eq!(natural_cmp_nocase("R1A", "R1_"), Ordering::Less);
        assert_eq!(natural_cmp_nocase("R1_", "R1A"), Ordering::Greater);
        assert_eq!(natural_cmp_nocase("R01", "R1A"), Ordering::Less);
        assert_eq!(natural_cmp_nocase("R01", "R1B"), Ordering::Less);

        let board = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Test:FP" (layer "F.Cu") (at 0 0 0)
                    (property "Reference" "R1B")
                    (property "Value" "V")
                    (pad "1" smd roundrect (at 0 0 0) (size 1 1)
                        (chamfer_ratio 0.2) (chamfer top_left) (layers "F&B.Cu"))
                    (pad "2" smd roundrect (at 2 0 0) (size 1 1)
                        (chamfer top_right) (layers "F.Cu")))
                (footprint "Test:FP" (layer "F.Cu") (at 5 0 0)
                    (property "Reference" "R01A")
                    (property "Value" "V")))"#,
        )
        .unwrap();

        let (text, count) =
            format_rpt_file(&board, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert_eq!(count, 2);
        let pos_r01a = text.find("$MODULE R01A\n").unwrap();
        let pos_r1b = text.find("$MODULE R1B\n").unwrap();
        assert!(pos_r01a < pos_r1b, "R01A must precede R1B");
        assert!(text.contains("Shape Chamferedrect Layer both\n"));
        assert!(text.contains("Shape Chamferedrect Layer front\n"));
    }

    #[test]
    fn footprint_bbox_handles_rotated_rect_oriented_pad_fab_line_and_transform_pose() {
        // 1) Rotated 45° fp_rect (-2,-2)-(2,2) width 0.2 at (10,10): 4 corners -> 10 - 2*sqrt(2) - 0.1 = 7.071573.
        let rot_rect = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Test:FP" (layer "F.Cu") (at 10 10 45)
                    (fp_rect (start -2 -2) (end 2 2) (stroke (width 0.2)) (layer "F.SilkS"))))"#,
        )
        .unwrap();
        let (r1, _) = format_rpt_file(&rot_rect, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert!(r1.contains("upper_left_corner  7.071573  7.071573\n"), "{r1}");

        // 2) Rect pad 4x1 rotated 90° at (0,0) on footprint at (10,10) -> (9.5, 8.0).
        let rot_pad = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Test:FP" (layer "F.Cu") (at 10 10 0)
                    (pad "1" smd rect (at 0 0 90) (size 4 1) (layers "F.Cu"))))"#,
        )
        .unwrap();
        let (r2, _) = format_rpt_file(&rot_pad, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert!(r2.contains("upper_left_corner  9.500000  8.000000\n"), "{r2}");

        // 3) F.Fab fp_line (-5,-5)-(0,0) width 0.2 on visible F.Cu footprint at (10,10) -> (4.9, 4.9).
        let fab_fp = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Test:FP" (layer "F.Cu") (at 10 10 0)
                    (fp_line (start -5 -5) (end 0 0) (stroke (width 0.2)) (layer "F.Fab"))))"#,
        )
        .unwrap();
        let (r3, _) = format_rpt_file(&fab_fp, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert!(r3.contains("upper_left_corner  4.900000  4.900000\n"), "{r3}");

        // 4) KiCad 10+ `(transform (translate 10 20) (rotate 90) (scale 1 1))` matches `(at 10 20 90)`.
        let xform_fp = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Test:FP" (layer "F.Cu") (transform (translate 10 20) (rotate 90) (scale 1 1))
                    (property "Reference" "U1")
                    (property "Value" "V")
                    (pad "1" smd circle (at 2 1 90) (size 1 1) (layers "F.Cu"))))"#,
        )
        .unwrap();
        let at_fp = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Test:FP" (layer "F.Cu") (at 10 20 90)
                    (property "Reference" "U1")
                    (property "Value" "V")
                    (pad "1" smd circle (at 2 1 90) (size 1 1) (layers "F.Cu"))))"#,
        )
        .unwrap();
        let (rx, _) = format_rpt_file(&xform_fp, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        let (ra, _) = format_rpt_file(&at_fp, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert_eq!(rx, ra);
        assert!(rx.contains("position 10.000000 20.000000  orientation 90.00\n"));
        assert!(rx.contains("position  2.000000  1.000000 size  1.000000  1.000000 orientation 90.00\n"));

        // 5) Oval pad 4x1 at 45° centered at (10,10) -> stadium extents (8.439340, 8.439340).
        let oval_pad = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Test:FP" (layer "F.Cu") (at 10 10 0)
                    (pad "1" smd oval (at 0 0 45) (size 4 1) (layers "F.Cu"))))"#,
        )
        .unwrap();
        let (ro, _) = format_rpt_file(&oval_pad, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert!(ro.contains("upper_left_corner  8.439340  8.439340\n"), "{ro}");

        // 6) Footprint-embedded zone: legacy `(at 10 20 90)` uses board-space `(8,18)-(12,22)`,
        //    modern `(transform (translate 10 20) (rotate 90) (scale 1 1))` uses local `(-2,-2)-(2,2)`.
        //    Both must yield (8.000000, 18.000000).
        let legacy_zone = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Test:FP" (layer "F.Cu") (at 10 20 90)
                    (zone (layer "F.Cu") (polygon (pts (xy 8 18) (xy 12 18) (xy 12 22) (xy 8 22))))))"#,
        )
        .unwrap();
        let modern_zone = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Test:FP" (layer "F.Cu") (transform (translate 10 20) (rotate 90) (scale 1 1))
                    (zone (layer "F.Cu") (polygon (pts (xy -2 -2) (xy 2 -2) (xy 2 2) (xy -2 2))))))"#,
        )
        .unwrap();
        let (rlz, _) = format_rpt_file(&legacy_zone, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        let (rmz, _) = format_rpt_file(&modern_zone, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert!(rlz.contains("upper_left_corner  8.000000 18.000000\n"), "{rlz}");
        assert!(rmz.contains("upper_left_corner  8.000000 18.000000\n"), "{rmz}");

        // 7) Footprint `(private_layers "User.1")` excludes `fp_line` on `User.1` -> anchor (9.75, 9.75).
        let priv_fp = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Test:FP" (layer "F.Cu") (at 10 10 0)
                    (private_layers "User.1")
                    (fp_line (start -5 -5) (end 0 0) (stroke (width 0.2)) (layer "User.1"))))"#,
        )
        .unwrap();
        let (rp, _) = format_rpt_file(&priv_fp, true, None, &HashSet::new(), "2026-01-01T00:00:00");
        assert!(rp.contains("upper_left_corner  9.750000  9.750000\n"), "{rp}");
    }
}
