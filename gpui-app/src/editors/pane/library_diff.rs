//! KiCad's Compare Footprint with Library (`pcbnew.InspectionTool.DiffFootprint`,
//! `pcbnew/tools/board_inspection_tool.cpp:1988-2016,2542-2610`,
//! `pcbnew/drc/drc_test_provider_library_parity.cpp:903-1180`)
//! and Compare Symbol with Library (`eeschema.InspectionTool.diffSymbol`,
//! `eeschema/tools/sch_inspection_tool.cpp:326-425`,
//! `eeschema/lib_symbol.cpp:2617-2810`).
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::resolution::{Kind as LineKind, Page, Part};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, PartialEq)]
pub(super) enum LibraryLookup {
    NotConfigured,
    Disabled,
    ItemMissing,
    Loaded(Sexpr),
}

fn nm_round(mm: f64) -> i64 {
    (mm * 1_000_000.0).round() as i64
}

fn sch_iu_round(mm: f64) -> i64 {
    (mm * 10_000.0).round() as i64
}

fn norm_deg_mdeg(deg: f64) -> i64 {
    let mut m = (deg * 1000.0).round() as i64 % 360_000;
    if m < 0 {
        m += 360_000;
    }
    m
}

fn flip_layer_name(layer: &str) -> String {
    if let Some(rest) = layer.strip_prefix("F.") {
        format!("B.{rest}")
    } else if let Some(rest) = layer.strip_prefix("B.") {
        format!("F.{rest}")
    } else {
        layer.to_owned()
    }
}

fn maybe_flip_layer(layer: &str, flipped: bool) -> String {
    if flipped {
        flip_layer_name(layer)
    } else {
        layer.to_owned()
    }
}

fn fp_prop(fp: &Sexpr, prop_name: &str, legacy_kind: &str) -> String {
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
                .map(|v| v.text())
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

fn fp_has_attr(fp: &Sexpr, attr: &str) -> bool {
    fp.get("attr")
        .is_some_and(|a| a.items().iter().skip(1).any(|it| it.text() == attr))
}

fn fp_type_code(fp: &Sexpr) -> u8 {
    let mut mask = 0u8;
    if fp_has_attr(fp, "through_hole") {
        mask |= 1;
    }
    if fp_has_attr(fp, "smd") {
        mask |= 2;
    }
    mask
}

fn fp_bool_flag(fp: &Sexpr, key: &str) -> bool {
    fp.get(key)
        .is_some_and(|n| matches!(n.arg(0).as_str(), "yes" | "true" | "1"))
}

fn fp_opt_nm(fp: &Sexpr, key: &str) -> Option<i64> {
    fp.get(key).and_then(|n| n.num(0)).map(nm_round)
}

fn fp_opt_ratio(fp: &Sexpr, key: &str) -> Option<i64> {
    fp.get(key)
        .and_then(|n| n.num(0))
        .map(|v| (v * 1_000_000.0).round() as i64)
}

fn fp_zone_connect(fp: &Sexpr) -> i64 {
    fp.get("zone_connect")
        .and_then(|n| n.arg(0).parse::<i64>().ok())
        .unwrap_or(0)
}

fn fp_net_tie_groups(fp: &Sexpr) -> Vec<String> {
    let mut groups: Vec<String> = fp
        .get("net_tie_pad_groups")
        .into_iter()
        .flat_map(|g| g.items().iter().skip(1))
        .map(|it| {
            let mut parts: Vec<String> = it
                .text()
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            parts.sort();
            parts.join(",")
        })
        .collect();
    groups.sort();
    groups
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct NormPad {
    number: String,
    kind: String,
    shape: String,
    x_nm: i64,
    y_nm: i64,
    rot_mdeg: i64,
    sx_nm: i64,
    sy_nm: i64,
    drill_oval: bool,
    drill_x_nm: i64,
    drill_y_nm: i64,
    drill_offset_x_nm: i64,
    drill_offset_y_nm: i64,
    layers: Vec<String>,
    roundrect_rratio: i64,
    chamfer_ratio: i64,
    chamfer_corners: Vec<String>,
    rect_delta_x_nm: i64,
    rect_delta_y_nm: i64,
}

fn flip_chamfer_corner(c: &str, flipped: bool) -> String {
    if !flipped {
        return c.to_owned();
    }
    match c {
        "top_left" => "bottom_left".to_owned(),
        "bottom_left" => "top_left".to_owned(),
        "top_right" => "bottom_right".to_owned(),
        "bottom_right" => "top_right".to_owned(),
        other => other.to_owned(),
    }
}

fn normalize_fp_pads(fp: &Sexpr) -> Vec<NormPad> {
    let flipped = fp.get("layer").is_some_and(|l| l.arg(0) == "B.Cu");
    let fp_rot = fp.get("at").and_then(|a| a.num(2)).unwrap_or(0.0);
    let mut out = Vec::new();
    for pad in fp.all("pad") {
        let number = pad.arg(0);
        let kind = pad.arg(1);
        let shape = pad.arg(2);
        let at = pad.get("at");
        let px = at.and_then(|a| a.num(0)).unwrap_or(0.0);
        let py = at.and_then(|a| a.num(1)).unwrap_or(0.0);
        let pad_rot = at.and_then(|a| a.num(2)).unwrap_or(0.0);
        let y_norm = if flipped { -py } else { py };
        let rel_rot = if flipped {
            norm_deg_mdeg(-(pad_rot - fp_rot))
        } else {
            norm_deg_mdeg(pad_rot - fp_rot)
        };
        let rot_mdeg = match shape.as_str() {
            "circle" => 0,
            "rect" | "roundrect" | "oval" => rel_rot % 180_000,
            _ => rel_rot,
        };
        let sz = pad.get("size");
        let sx_nm = sz.and_then(|s| s.num(0)).map(nm_round).unwrap_or(0);
        let sy_nm = sz.and_then(|s| s.num(1)).map(nm_round).unwrap_or(0);
        let (drill_oval, drill_x_nm, drill_y_nm, drill_offset_x_nm, drill_offset_y_nm) =
            match pad.get("drill") {
                Some(d) => {
                    let (ox, oy) = d
                        .get("offset")
                        .map(|o| norm_xy_nm(o, flipped))
                        .unwrap_or((0, 0));
                    if d.arg(0) == "oval" {
                        (
                            true,
                            d.num(1).map(nm_round).unwrap_or(0),
                            d.num(2).map(nm_round).unwrap_or(0),
                            ox,
                            oy,
                        )
                    } else {
                        let dx = d.num(0).map(nm_round).unwrap_or(0);
                        let dy = d.num(1).map(nm_round).unwrap_or(dx);
                        (false, dx, dy, ox, oy)
                    }
                }
                None => (false, 0, 0, 0, 0),
            };
        let mut layers: Vec<String> = pad
            .get("layers")
            .into_iter()
            .flat_map(|l| l.items().iter().skip(1))
            .map(|it| maybe_flip_layer(&it.text(), flipped))
            .collect();
        layers.sort();
        let roundrect_rratio = pad
            .get("roundrect_rratio")
            .and_then(|r| r.num(0))
            .map(|v| (v * 1_000_000.0).round() as i64)
            .unwrap_or(0);
        let chamfer_ratio = pad
            .get("chamfer_ratio")
            .and_then(|r| r.num(0))
            .map(|v| (v * 1_000_000.0).round() as i64)
            .unwrap_or(0);
        let mut chamfer_corners: Vec<String> = pad
            .get("chamfer")
            .into_iter()
            .flat_map(|c| c.items().iter().skip(1))
            .map(|it| flip_chamfer_corner(&it.text(), flipped))
            .collect();
        chamfer_corners.sort();
        let (rect_delta_x_nm, rect_delta_y_nm) = pad
            .get("rect_delta")
            .map(|rd| norm_xy_nm(rd, flipped))
            .unwrap_or((0, 0));
        out.push(NormPad {
            number,
            kind,
            shape,
            x_nm: nm_round(px),
            y_nm: nm_round(y_norm),
            rot_mdeg,
            sx_nm,
            sy_nm,
            drill_oval,
            drill_x_nm,
            drill_y_nm,
            drill_offset_x_nm,
            drill_offset_y_nm,
            layers,
            roundrect_rratio,
            chamfer_ratio,
            chamfer_corners,
            rect_delta_x_nm,
            rect_delta_y_nm,
        });
    }
    out.sort();
    out
}

fn fp_shape_stroke_nm(shape: &Sexpr) -> i64 {
    shape
        .get("stroke")
        .and_then(|s| s.get("width"))
        .and_then(|w| w.num(0))
        .or_else(|| shape.get("width").and_then(|w| w.num(0)))
        .map(nm_round)
        .unwrap_or(0)
}

fn fp_shape_fill(shape: &Sexpr) -> String {
    shape
        .get("fill")
        .map(|f| {
            let v = f.arg(0);
            if v == "yes" || v == "solid" {
                "solid".to_owned()
            } else if v == "no" || v == "none" {
                "none".to_owned()
            } else {
                v
            }
        })
        .unwrap_or_else(|| "none".to_owned())
}

fn norm_xy_nm(node: &Sexpr, flipped: bool) -> (i64, i64) {
    let x = node.num(0).unwrap_or(0.0);
    let y = node.num(1).unwrap_or(0.0);
    (nm_round(x), nm_round(if flipped { -y } else { y }))
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct NormFpShape {
    kind: String,
    layer: String,
    stroke_nm: i64,
    fill: String,
    pts: Vec<(i64, i64)>,
}

fn normalize_fp_shapes(fp: &Sexpr) -> Vec<NormFpShape> {
    let flipped = fp.get("layer").is_some_and(|l| l.arg(0) == "B.Cu");
    let mut out = Vec::new();
    for item in fp.items().iter().skip(1) {
        let kind = item.key();
        if !matches!(
            kind,
            "fp_line" | "fp_rect" | "fp_circle" | "fp_arc" | "fp_poly" | "fp_curve"
        ) {
            continue;
        }
        let layer = item
            .get("layer")
            .map(|l| maybe_flip_layer(&l.arg(0), flipped))
            .unwrap_or_default();
        let stroke_nm = fp_shape_stroke_nm(item);
        let fill = fp_shape_fill(item);
        let mut pts = Vec::new();
        match kind {
            "fp_line" => {
                if let (Some(s), Some(e)) = (item.get("start"), item.get("end")) {
                    let a = norm_xy_nm(s, flipped);
                    let b = norm_xy_nm(e, flipped);
                    if a <= b {
                        pts.push(a);
                        pts.push(b);
                    } else {
                        pts.push(b);
                        pts.push(a);
                    }
                }
            }
            "fp_rect" => {
                if let (Some(s), Some(e)) = (item.get("start"), item.get("end")) {
                    let a = norm_xy_nm(s, flipped);
                    let b = norm_xy_nm(e, flipped);
                    pts.push((a.0.min(b.0), a.1.min(b.1)));
                    pts.push((a.0.max(b.0), a.1.max(b.1)));
                }
            }
            "fp_circle" => {
                if let (Some(c), Some(e)) = (item.get("center"), item.get("end")) {
                    let (cx, cy) = norm_xy_nm(c, flipped);
                    let (ex, ey) = norm_xy_nm(e, flipped);
                    let r = (((ex - cx) as f64).hypot((ey - cy) as f64)).round() as i64;
                    pts.push((cx, cy));
                    pts.push((r, 0));
                }
            }
            "fp_arc" => {
                if let (Some(s), Some(m), Some(e)) =
                    (item.get("start"), item.get("mid"), item.get("end"))
                {
                    let a = norm_xy_nm(s, flipped);
                    let mid = norm_xy_nm(m, flipped);
                    let b = norm_xy_nm(e, flipped);
                    if a <= b {
                        pts.push(a);
                        pts.push(mid);
                        pts.push(b);
                    } else {
                        pts.push(b);
                        pts.push(mid);
                        pts.push(a);
                    }
                }
            }
            "fp_poly" | "fp_curve" => {
                if let Some(p) = item.get("pts") {
                    for xy in p.all("xy") {
                        pts.push(norm_xy_nm(xy, flipped));
                    }
                }
            }
            _ => {}
        }
        out.push(NormFpShape {
            kind: kind.to_owned(),
            layer,
            stroke_nm,
            fill,
            pts,
        });
    }
    out.sort();
    out
}

fn normalize_fp_models(fp: &Sexpr) -> Vec<String> {
    let mut out: Vec<String> = fp
        .all("model")
        .map(|m| m.arg(0).replace('\\', "/"))
        .collect();
    out.sort();
    out
}

fn close_nm(a: i64, b: i64) -> bool {
    (a - b).abs() <= 1
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ZonePt {
    Xy(i64, i64),
    Arc((i64, i64), (i64, i64), (i64, i64)),
}

impl ZonePt {
    fn reversed(&self) -> Self {
        match *self {
            Self::Xy(x, y) => Self::Xy(x, y),
            Self::Arc(s, m, e) => Self::Arc(e, m, s),
        }
    }
    fn close_to(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Xy(x1, y1), Self::Xy(x2, y2)) => close_nm(*x1, *x2) && close_nm(*y1, *y2),
            (Self::Arc(s1, m1, e1), Self::Arc(s2, m2, e2)) => {
                close_nm(s1.0, s2.0)
                    && close_nm(s1.1, s2.1)
                    && close_nm(m1.0, m2.0)
                    && close_nm(m1.1, m2.1)
                    && close_nm(e1.0, e2.0)
                    && close_nm(e1.1, e2.1)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct NormFpZone {
    layers: Vec<String>,
    keepout: Option<(String, String, String, String, String)>,
    contours: Vec<Vec<ZonePt>>,
}

fn contour_matches(a: &[ZonePt], b: &[ZonePt]) -> bool {
    let n = a.len();
    if n != b.len() {
        return false;
    }
    if n == 0 {
        return true;
    }
    // Try every cyclic start offset in forward and reversed directions so a 1 nm shift
    // never breaks matching by changing a lexicographic minimum vertex.
    for start in 0..n {
        if (0..n).all(|k| a[k].close_to(&b[(start + k) % n])) {
            return true;
        }
        if (0..n).all(|k| a[k].close_to(&b[(start + n - k) % n].reversed())) {
            return true;
        }
    }
    false
}

fn normalize_fp_zones(fp: &Sexpr) -> Vec<NormFpZone> {
    let flipped = fp.get("layer").is_some_and(|l| l.arg(0) == "B.Cu");
    let mut out = Vec::new();
    for z in fp.all("zone") {
        let mut layers: Vec<String> = if let Some(ls) = z.get("layers") {
            ls.items()
                .iter()
                .skip(1)
                .map(|it| maybe_flip_layer(&it.text(), flipped))
                .collect()
        } else if let Some(l) = z.get("layer") {
            vec![maybe_flip_layer(&l.arg(0), flipped)]
        } else {
            vec![]
        };
        layers.sort();
        let keepout = z.get("keepout").map(|k| {
            let field = |name: &str| {
                k.get(name)
                    .map(|n| n.arg(0))
                    .unwrap_or_else(|| "allowed".to_owned())
            };
            (
                field("tracks"),
                field("vias"),
                field("pads"),
                field("copperpour"),
                field("footprints"),
            )
        });
        let mut contours: Vec<Vec<ZonePt>> = Vec::new();
        for poly in z.all("polygon") {
            let Some(pts_node) = poly.get("pts") else {
                continue;
            };
            let mut contour = Vec::new();
            for item in pts_node.items().iter().skip(1) {
                match item.key() {
                    "xy" => {
                        let (x, y) = norm_xy_nm(item, flipped);
                        contour.push(ZonePt::Xy(x, y));
                    }
                    "arc" => {
                        if let (Some(s), Some(m), Some(e)) =
                            (item.get("start"), item.get("mid"), item.get("end"))
                        {
                            contour.push(ZonePt::Arc(
                                norm_xy_nm(s, flipped),
                                norm_xy_nm(m, flipped),
                                norm_xy_nm(e, flipped),
                            ));
                        }
                    }
                    _ => {}
                }
            }
            contours.push(contour);
        }
        out.push(NormFpZone {
            layers,
            keepout,
            contours,
        });
    }
    out
}

fn zones_match(a: &NormFpZone, b: &NormFpZone) -> bool {
    if a.layers != b.layers || a.keepout != b.keepout || a.contours.len() != b.contours.len() {
        return false;
    }
    let mut used = vec![false; b.contours.len()];
    for ca in &a.contours {
        let Some(idx) = b
            .contours
            .iter()
            .enumerate()
            .position(|(i, cb)| !used[i] && contour_matches(ca, cb))
        else {
            return false;
        };
        used[idx] = true;
    }
    true
}

fn pads_match(a: &NormPad, b: &NormPad) -> bool {
    a.number == b.number
        && a.kind == b.kind
        && a.shape == b.shape
        && close_nm(a.x_nm, b.x_nm)
        && close_nm(a.y_nm, b.y_nm)
        && (a.rot_mdeg - b.rot_mdeg).abs() <= 1
        && close_nm(a.sx_nm, b.sx_nm)
        && close_nm(a.sy_nm, b.sy_nm)
        && a.drill_oval == b.drill_oval
        && close_nm(a.drill_x_nm, b.drill_x_nm)
        && close_nm(a.drill_y_nm, b.drill_y_nm)
        && close_nm(a.drill_offset_x_nm, b.drill_offset_x_nm)
        && close_nm(a.drill_offset_y_nm, b.drill_offset_y_nm)
        && a.layers == b.layers
        && (a.roundrect_rratio - b.roundrect_rratio).abs() <= 1
        && (a.chamfer_ratio - b.chamfer_ratio).abs() <= 1
        && a.chamfer_corners == b.chamfer_corners
        && close_nm(a.rect_delta_x_nm, b.rect_delta_x_nm)
        && close_nm(a.rect_delta_y_nm, b.rect_delta_y_nm)
}

fn shapes_match(a: &NormFpShape, b: &NormFpShape) -> bool {
    a.kind == b.kind
        && a.layer == b.layer
        && close_nm(a.stroke_nm, b.stroke_nm)
        && a.fill == b.fill
        && a.pts.len() == b.pts.len()
        && a.pts
            .iter()
            .zip(&b.pts)
            .all(|(p, q)| close_nm(p.0, q.0) && close_nm(p.1, q.1))
}

/// Compare a board footprint S-expr against its library footprint S-expr, returning KiCad-style
/// diff summary lines (`drc_test_provider_library_parity.cpp:903-1180`). Empty means no differences.
/// Normalizes board footprints through `export_footprints::footprint_to_library_mod` so legacy
/// `(at ...)` and modern `(transform ...)`, `B.Cu` flips, chamfers, and zones align within 1 nm.
pub(super) fn diff_footprint_sexpr(
    board_fp: &Sexpr,
    lib_fp: &Sexpr,
    board_version: Option<u32>,
) -> Vec<String> {
    let normalized_board = super::export_footprints::footprint_to_library_mod(board_fp, board_version)
        .and_then(|(_, text)| sexpr::parse(&text).ok());
    let board_fp = normalized_board.as_ref().unwrap_or(board_fp);
    let mut diffs = Vec::new();

    if fp_type_code(board_fp) != fp_type_code(lib_fp) {
        diffs.push("Footprint types differ.".into());
    }
    if fp_has_attr(board_fp, "allow_solder_mask_bridges")
        != fp_has_attr(lib_fp, "allow_solder_mask_bridges")
    {
        diffs.push(
            "'Allow bridged solder mask apertures between pads' settings differ.".into(),
        );
    }
    for (attr, label) in [
        ("board_only", "Not in schematic"),
        ("exclude_from_pos_files", "Exclude from position files"),
        ("exclude_from_bom", "Exclude from bill of materials"),
        ("exclude_from_sim", "Exclude from simulation"),
        ("dnp", "Do not populate"),
    ] {
        let b = fp_has_attr(board_fp, attr) || (attr == "dnp" && fp_bool_flag(board_fp, "dnp"));
        let l = fp_has_attr(lib_fp, attr) || (attr == "dnp" && fp_bool_flag(lib_fp, "dnp"));
        if b != l {
            diffs.push(format!("'{label}' settings differ."));
        }
    }

    if let Some(v) = fp_opt_nm(board_fp, "clearance")
        && Some(v) != fp_opt_nm(lib_fp, "clearance")
    {
        diffs.push("Pad clearance overridden.".into());
    }
    if let Some(v) = fp_opt_nm(board_fp, "solder_mask_margin")
        && Some(v) != fp_opt_nm(lib_fp, "solder_mask_margin")
    {
        diffs.push("Solder mask expansion overridden.".into());
    }
    if let Some(v) = fp_opt_nm(board_fp, "solder_paste_margin")
        && Some(v) != fp_opt_nm(lib_fp, "solder_paste_margin")
    {
        diffs.push("Solder paste absolute clearance overridden.".into());
    }
    if let Some(v) = fp_opt_ratio(board_fp, "solder_paste_ratio")
        && Some(v) != fp_opt_ratio(lib_fp, "solder_paste_ratio")
    {
        diffs.push("Solder paste relative clearance overridden.".into());
    }
    let zc = fp_zone_connect(board_fp);
    if zc != 0 && zc != fp_zone_connect(lib_fp) {
        diffs.push("Zone connection overridden.".into());
    }

    if fp_net_tie_groups(board_fp) != fp_net_tie_groups(lib_fp) {
        diffs.push("Net tie pad groups differ.".into());
    }

    let b_shapes = normalize_fp_shapes(board_fp);
    let l_shapes = normalize_fp_shapes(lib_fp);
    if b_shapes.len() != l_shapes.len() {
        diffs.push(format!(
            "Graphic item count differs (board: {}, library: {}).",
            b_shapes.len(),
            l_shapes.len()
        ));
    } else {
        let changed = b_shapes
            .iter()
            .zip(&l_shapes)
            .filter(|(a, b)| !shapes_match(a, b))
            .count();
        if changed > 0 {
            diffs.push(format!("Graphic items differ ({changed} item(s))."));
        }
    }

    let b_pads = normalize_fp_pads(board_fp);
    let l_pads = normalize_fp_pads(lib_fp);
    if b_pads.len() != l_pads.len() {
        diffs.push(format!(
            "Pad count differs (board: {}, library: {}).",
            b_pads.len(),
            l_pads.len()
        ));
    } else {
        for (bp, lp) in b_pads.iter().zip(&l_pads) {
            if !pads_match(bp, lp) {
                let name = if bp.number.is_empty() {
                    "(unnumbered)".to_owned()
                } else {
                    bp.number.clone()
                };
                diffs.push(format!("Pad {name} differs."));
            }
        }
    }

    let b_zones = normalize_fp_zones(board_fp);
    let l_zones = normalize_fp_zones(lib_fp);
    if b_zones.len() != l_zones.len() {
        diffs.push(format!(
            "Rule area / zone count differs (board: {}, library: {}).",
            b_zones.len(),
            l_zones.len()
        ));
    } else {
        let mut used = vec![false; l_zones.len()];
        let mut changed = 0usize;
        for bz in &b_zones {
            if let Some(idx) = l_zones
                .iter()
                .enumerate()
                .position(|(i, lz)| !used[i] && zones_match(bz, lz))
            {
                used[idx] = true;
            } else {
                changed += 1;
            }
        }
        if changed > 0 {
            diffs.push(format!("Rule area / zone differs ({changed} item(s))."));
        }
    }

    let b_models = normalize_fp_models(board_fp);
    let l_models = normalize_fp_models(lib_fp);
    if b_models != l_models {
        diffs.push("3D models differ.".into());
    }

    diffs
}

/// Resolve a library footprint S-expr from `fp-lib-table`s (project then globals) with stock
/// `.pretty` fallback when the nickname is unregistered.
pub(super) fn lookup_library_footprint(
    tables: &[PathBuf],
    project_dir: &Path,
    stock_dirs: &[PathBuf],
    nickname: &str,
    fp_name: &str,
) -> LibraryLookup {
    if nickname.is_empty() {
        return LibraryLookup::NotConfigured;
    }
    let stock = stock_dirs.iter().find(|p| p.is_dir()).map(PathBuf::as_path);
    let vars = crate::editors::lib_tables::load_kicad_common_vars();
    for table_path in tables {
        let Some(root) = std::fs::read_to_string(table_path)
            .ok()
            .and_then(|s| sexpr::parse(&s).ok())
        else {
            continue;
        };
        for lib in root.all("lib") {
            if !lib.get("name").is_some_and(|n| n.arg(0) == nickname) {
                continue;
            }
            if lib.flag("disabled") {
                return LibraryLookup::Disabled;
            }
            if fp_name.is_empty() {
                return LibraryLookup::ItemMissing;
            }
            let Some(dir) = lib.get("uri").and_then(|u| {
                crate::editors::lib_tables::resolve(
                    &u.arg(0),
                    Some(project_dir),
                    stock,
                    false,
                    &|k| crate::editors::lib_tables::env_with_settings(&vars, k),
                )
            }) else {
                return LibraryLookup::ItemMissing;
            };
            let mod_path = dir.join(format!("{fp_name}.kicad_mod"));
            return load_kicad_mod(&mod_path);
        }
    }
    for dir in stock_dirs {
        let pretty = dir.join(format!("{nickname}.pretty"));
        if pretty.is_dir() {
            if fp_name.is_empty() {
                return LibraryLookup::ItemMissing;
            }
            return load_kicad_mod(&pretty.join(format!("{fp_name}.kicad_mod")));
        }
    }
    LibraryLookup::NotConfigured
}

fn load_kicad_mod(path: &Path) -> LibraryLookup {
    let Ok(text) = std::fs::read_to_string(path) else {
        return LibraryLookup::ItemMissing;
    };
    let Ok(tree) = sexpr::parse(&text) else {
        return LibraryLookup::ItemMissing;
    };
    if tree.key() == "kicad_footprint_lib" {
        match tree.get("footprint").or_else(|| tree.get("module")) {
            Some(fp) => LibraryLookup::Loaded(fp.clone()),
            None => LibraryLookup::ItemMissing,
        }
    } else if matches!(tree.key(), "footprint" | "module") {
        LibraryLookup::Loaded(tree)
    } else {
        LibraryLookup::ItemMissing
    }
}

pub(super) fn build_footprint_diff_pages(
    board_fp: &Sexpr,
    board_version: Option<u32>,
    lookup: &LibraryLookup,
) -> Vec<Page> {
    let reference = fp_prop(board_fp, "Reference", "reference");
    let value = fp_prop(board_fp, "Value", "value");
    let fpid = board_fp.arg(0);
    let (lib_name, fp_name) = super::footprint_associations::split_fpid(&fpid);

    let mut lines: Vec<(LineKind, String)> = Vec::new();
    lines.push((LineKind::Head, "Board vs library diff for:".into()));
    let desc = match (reference.is_empty(), value.is_empty()) {
        (false, false) => format!("Footprint {reference} ({value})"),
        (false, true) => format!("Footprint {reference}"),
        (true, false) => format!("Footprint ({value})"),
        (true, true) => "Footprint".into(),
    };
    lines.push((LineKind::Item, desc));
    lines.push((LineKind::Item, format!("Library: {lib_name}")));
    lines.push((LineKind::Item, format!("Library item: {fp_name}")));
    lines.push((LineKind::Gap, String::new()));

    match lookup {
        LibraryLookup::NotConfigured => {
            lines.push((
                LineKind::Text,
                "The library is not included in the current configuration.".into(),
            ));
        }
        LibraryLookup::Disabled => {
            lines.push((
                LineKind::Text,
                "The library is not enabled in the current configuration.".into(),
            ));
        }
        LibraryLookup::ItemMissing => {
            lines.push((
                LineKind::Text,
                format!("The library no longer contains the item {fp_name}."),
            ));
        }
        LibraryLookup::Loaded(lib_fp) => {
            let diffs = diff_footprint_sexpr(board_fp, lib_fp, board_version);
            if diffs.is_empty() {
                lines.push((LineKind::Text, "No relevant differences detected.".into()));
            } else {
                lines.push((LineKind::Head, format!("Differences ({})", diffs.len())));
                for d in diffs {
                    lines.push((LineKind::Item, d));
                }
            }
        }
    }

    vec![Page {
        title: "Summary".into(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }]
}

// ---------------------------------------------------------------------------
// Schematic symbol vs library diff (`eeschema.InspectionTool.diffSymbol`)
// ---------------------------------------------------------------------------

/// Flatten a `(symbol ...)` definition inside `container` (either a schematic's `(lib_symbols ...)`
/// or a `.kicad_sym` file's `(kicad_symbol_lib ...)`) by resolving `(extends ...)` chains and
/// merging descendant property/attribute overrides onto the root ancestor's pins and graphics.
pub(super) fn flatten_symbol_in_container(
    container: &Sexpr,
    key: &str,
    default_ns: Option<&str>,
) -> Option<Sexpr> {
    let find_def = |k: &str| -> Option<&Sexpr> { container.all("symbol").find(|s| s.arg(0) == k) };
    let first = find_def(key)?;
    let mut chain: Vec<&Sexpr> = vec![first];
    let mut seen: HashSet<String> = HashSet::from([first.arg(0)]);
    let mut cur = first;
    let mut cur_ns = cur
        .arg(0)
        .split_once(':')
        .map(|(n, _)| n.to_owned())
        .or_else(|| default_ns.map(str::to_owned));

    for _ in 0..32 {
        let Some(ext) = cur.get("extends") else {
            break;
        };
        let parent_raw = ext.arg(0);
        if parent_raw.is_empty() {
            break;
        }
        let next = if parent_raw.contains(':') {
            find_def(&parent_raw)
        } else {
            cur_ns
                .as_deref()
                .and_then(|n| find_def(&format!("{n}:{parent_raw}")))
                .or_else(|| find_def(&parent_raw))
        };
        let Some(p) = next else {
            break;
        };
        if !seen.insert(p.arg(0)) {
            break;
        }
        if let Some((n, _)) = p.arg(0).split_once(':') {
            cur_ns = Some(n.to_owned());
        }
        chain.push(p);
        cur = p;
    }

    if chain.len() == 1 {
        return Some(first.clone());
    }
    // Merge ancestor -> descendant: keep root ancestor's sub-symbols, override properties & flags.
    chain.reverse();
    let mut merged = chain[0].clone();
    for derived in &chain[1..] {
        for item in derived.items().iter().skip(2) {
            let k = item.key();
            if k == "extends" || k == "symbol" {
                continue;
            }
            if k == "property" {
                let pname = item.arg(0);
                merged
                    .items_mut()
                    .retain(|n| !(n.key() == "property" && n.arg(0) == pname));
                merged.items_mut().push(item.clone());
            } else if !k.is_empty() {
                merged.items_mut().retain(|n| n.key() != k);
                merged.items_mut().push(item.clone());
            }
        }
    }
    merged.items_mut().retain(|n| n.key() != "extends");
    Some(merged)
}

fn sym_bool_attr(def: &Sexpr, key: &str, default: bool) -> bool {
    match def.get(key) {
        Some(n) => match n.arg(0).as_str() {
            "yes" | "true" | "1" => true,
            "no" | "false" | "0" => false,
            _ => default,
        },
        None => default,
    }
}

fn sym_unit_style(sub_name: &str) -> Option<(i32, i32)> {
    let mut parts = sub_name.rsplitn(3, '_');
    let style: i32 = parts.next()?.parse().ok()?;
    let unit: i32 = parts.next()?.parse().ok()?;
    Some((unit, style))
}

fn sym_unit_and_style_counts(def: &Sexpr) -> (i32, i32) {
    let mut max_unit = 1i32;
    let mut max_style = 1i32;
    if let Some(styles) = def.get("body_styles") {
        let is_demorgan = styles
            .items()
            .iter()
            .skip(1)
            .any(|it| it.text() == "demorgan");
        let count = if is_demorgan {
            2
        } else {
            styles.items().len().saturating_sub(1) as i32
        };
        if count > max_style {
            max_style = count;
        }
    }
    for sub in def.all("symbol") {
        if let Some((u, s)) = sym_unit_style(&sub.arg(0)) {
            if u > max_unit {
                max_unit = u;
            }
            if s > max_style {
                max_style = s;
            }
        }
    }
    (max_unit, max_style)
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct NormSymPin {
    unit: i32,
    style: i32,
    number: String,
    name: String,
    elec_type: String,
    graphic_style: String,
    x_iu: i64,
    y_iu: i64,
    angle_mdeg: i64,
    length_iu: i64,
    name_size_iu: (i64, i64),
    number_size_iu: (i64, i64),
    alternates: Vec<(String, String, String)>,
}

fn pin_text_size_iu(node: Option<&Sexpr>) -> (i64, i64) {
    // KiCad default pin text size is 1.27 mm (50 mil = 12700 IU).
    let default = (12_700, 12_700);
    let Some(size) = node
        .and_then(|n| n.get("effects"))
        .and_then(|e| e.get("font"))
        .and_then(|f| f.get("size"))
    else {
        return default;
    };
    let w = size.num(0).map(sch_iu_round).unwrap_or(default.0);
    let h = size.num(1).map(sch_iu_round).unwrap_or(default.1);
    (w, h)
}

fn normalize_sym_pins(def: &Sexpr) -> Vec<NormSymPin> {
    let mut out = Vec::new();
    for sub in def.all("symbol") {
        let Some((unit, style)) = sym_unit_style(&sub.arg(0)) else {
            continue;
        };
        for pin in sub.all("pin") {
            let elec_type = pin.arg(0);
            let graphic_style = pin.arg(1);
            let at = pin.get("at");
            let x_iu = at.and_then(|a| a.num(0)).map(sch_iu_round).unwrap_or(0);
            let y_iu = at.and_then(|a| a.num(1)).map(sch_iu_round).unwrap_or(0);
            let angle_mdeg = at
                .and_then(|a| a.num(2))
                .map(norm_deg_mdeg)
                .unwrap_or(0);
            let length_iu = pin
                .get("length")
                .and_then(|l| l.num(0))
                .map(sch_iu_round)
                .unwrap_or(0);
            let name_node = pin.get("name");
            let number_node = pin.get("number");
            let name = name_node.map(|n| n.arg(0)).unwrap_or_default();
            let number = number_node.map(|n| n.arg(0)).unwrap_or_default();
            let name_size_iu = pin_text_size_iu(name_node);
            let number_size_iu = pin_text_size_iu(number_node);
            let mut alternates: Vec<(String, String, String)> = pin
                .all("alternate")
                .map(|a| (a.arg(0), a.arg(1), a.arg(2)))
                .collect();
            alternates.sort();
            out.push(NormSymPin {
                unit,
                style,
                number,
                name,
                elec_type,
                graphic_style,
                x_iu,
                y_iu,
                angle_mdeg,
                length_iu,
                name_size_iu,
                number_size_iu,
                alternates,
            });
        }
    }
    out.sort();
    out
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct NormSymShape {
    unit: i32,
    style: i32,
    kind: String,
    stroke_iu: i64,
    fill: String,
    pts: Vec<(i64, i64)>,
}

fn normalize_sym_shapes(def: &Sexpr) -> Vec<NormSymShape> {
    let mut out = Vec::new();
    for sub in def.all("symbol") {
        let Some((unit, style)) = sym_unit_style(&sub.arg(0)) else {
            continue;
        };
        for item in sub.items().iter().skip(2) {
            let kind = item.key();
            if !matches!(
                kind,
                "polyline" | "rectangle" | "circle" | "arc" | "bezier"
            ) {
                continue;
            }
            let stroke_iu = item
                .get("stroke")
                .and_then(|s| s.get("width"))
                .and_then(|w| w.num(0))
                .map(sch_iu_round)
                .unwrap_or(0);
            let fill = item
                .get("fill")
                .and_then(|f| f.get("type"))
                .map(|t| t.arg(0))
                .unwrap_or_else(|| "none".into());
            let mut pts = Vec::new();
            match kind {
                "rectangle" => {
                    if let (Some(s), Some(e)) = (item.get("start"), item.get("end")) {
                        let a = (
                            sch_iu_round(s.num(0).unwrap_or(0.0)),
                            sch_iu_round(s.num(1).unwrap_or(0.0)),
                        );
                        let b = (
                            sch_iu_round(e.num(0).unwrap_or(0.0)),
                            sch_iu_round(e.num(1).unwrap_or(0.0)),
                        );
                        pts.push((a.0.min(b.0), a.1.min(b.1)));
                        pts.push((a.0.max(b.0), a.1.max(b.1)));
                    }
                }
                "circle" => {
                    if let (Some(c), Some(r)) = (item.get("center"), item.get("radius")) {
                        pts.push((
                            sch_iu_round(c.num(0).unwrap_or(0.0)),
                            sch_iu_round(c.num(1).unwrap_or(0.0)),
                        ));
                        pts.push((sch_iu_round(r.num(0).unwrap_or(0.0)), 0));
                    }
                }
                "arc" => {
                    if let (Some(s), Some(m), Some(e)) =
                        (item.get("start"), item.get("mid"), item.get("end"))
                    {
                        let a = (
                            sch_iu_round(s.num(0).unwrap_or(0.0)),
                            sch_iu_round(s.num(1).unwrap_or(0.0)),
                        );
                        let mid = (
                            sch_iu_round(m.num(0).unwrap_or(0.0)),
                            sch_iu_round(m.num(1).unwrap_or(0.0)),
                        );
                        let b = (
                            sch_iu_round(e.num(0).unwrap_or(0.0)),
                            sch_iu_round(e.num(1).unwrap_or(0.0)),
                        );
                        if a <= b {
                            pts.extend([a, mid, b]);
                        } else {
                            pts.extend([b, mid, a]);
                        }
                    }
                }
                "polyline" | "bezier" => {
                    if let Some(p) = item.get("pts") {
                        for xy in p.all("xy") {
                            pts.push((
                                sch_iu_round(xy.num(0).unwrap_or(0.0)),
                                sch_iu_round(xy.num(1).unwrap_or(0.0)),
                            ));
                        }
                    }
                }
                _ => {}
            }
            out.push(NormSymShape {
                unit,
                style,
                kind: kind.to_owned(),
                stroke_iu,
                fill,
                pts,
            });
        }
    }
    out.sort();
    out
}

fn sym_prop_value(def: &Sexpr, name: &str) -> String {
    def.all("property")
        .find(|p| p.arg(0) == name)
        .map(|p| p.arg(1))
        .unwrap_or_default()
}

/// Compare a flattened schematic symbol definition (with `placed_sym`'s fields substituted,
/// matching `sch_inspection_tool.cpp:407-421` and `lib_symbol.cpp:2617-2839`) against its
/// flattened library symbol definition.
pub(super) fn diff_symbol_sexpr(
    sch_def: &Sexpr,
    placed_sym: Option<&Sexpr>,
    lib_def: &Sexpr,
) -> Vec<String> {
    let mut diffs = Vec::new();

    if sch_def.get("power").is_some() != lib_def.get("power").is_some() {
        diffs.push("Power flag differs.".into());
    }
    let (su, ss) = sym_unit_and_style_counts(sch_def);
    let (lu, ls) = sym_unit_and_style_counts(lib_def);
    if su != lu {
        diffs.push(format!("Unit count differs (schematic: {su}, library: {lu})."));
    }
    if ss != ls {
        diffs.push(format!(
            "Body style count differs (schematic: {ss}, library: {ls})."
        ));
    }

    // Default `schematic_settings.cpp:193-209`: `exclude_from_board_flags` (`on_board`) and
    // `exclude_from_position_file_flags` are enabled by default; `exclude_from_bom_flags`
    // (`in_bom`) and `dnp_flags` are off by default.
    for (key, default, label) in [
        ("on_board", true, "Include on board"),
        ("exclude_from_pos_files", false, "Exclude from position files"),
    ] {
        if sym_bool_attr(sch_def, key, default) != sym_bool_attr(lib_def, key, default) {
            diffs.push(format!("'{label}' settings differ."));
        }
    }

    let s_shapes = normalize_sym_shapes(sch_def);
    let l_shapes = normalize_sym_shapes(lib_def);
    if s_shapes.len() != l_shapes.len() {
        diffs.push(format!(
            "Graphic item count differs (schematic: {}, library: {}).",
            s_shapes.len(),
            l_shapes.len()
        ));
    } else if s_shapes != l_shapes {
        let changed = s_shapes
            .iter()
            .zip(&l_shapes)
            .filter(|(a, b)| a != b)
            .count();
        diffs.push(format!("Graphic items differ ({changed} item(s))."));
    }

    // Pair pins per (unit, style, number) preserving multiplicity (jumper pins can share numbers).
    let s_pins = normalize_sym_pins(sch_def);
    let l_pins = normalize_sym_pins(lib_def);
    let mut s_by_key: BTreeMap<(i32, i32, String), Vec<&NormSymPin>> = BTreeMap::new();
    let mut l_by_key: BTreeMap<(i32, i32, String), Vec<&NormSymPin>> = BTreeMap::new();
    for p in &s_pins {
        s_by_key
            .entry((p.unit, p.style, p.number.clone()))
            .or_default()
            .push(p);
    }
    for p in &l_pins {
        l_by_key
            .entry((p.unit, p.style, p.number.clone()))
            .or_default()
            .push(p);
    }
    let all_keys: Vec<(i32, i32, String)> = s_by_key
        .keys()
        .chain(l_by_key.keys())
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    for key in all_keys {
        let sp = s_by_key.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        let lp = l_by_key.get(&key).map(Vec::as_slice).unwrap_or(&[]);
        let mut l_used = vec![false; lp.len()];
        let mut s_unmatched = Vec::new();
        for p in sp {
            if let Some(idx) = lp
                .iter()
                .enumerate()
                .position(|(i, cand)| !l_used[i] && *cand == *p)
            {
                l_used[idx] = true;
            } else {
                s_unmatched.push(*p);
            }
        }
        let l_unmatched: Vec<&NormSymPin> = lp
            .iter()
            .enumerate()
            .filter(|(i, _)| !l_used[*i])
            .map(|(_, p)| *p)
            .collect();
        let paired = s_unmatched.len().min(l_unmatched.len());
        for i in 0..paired {
            let a = s_unmatched[i];
            let b = l_unmatched[i];
            let mut reasons = Vec::new();
            if a.name != b.name {
                reasons.push(format!("name '{}' vs '{}'", a.name, b.name));
            }
            if a.elec_type != b.elec_type {
                reasons.push(format!("type '{}' vs '{}'", a.elec_type, b.elec_type));
            }
            if a.graphic_style != b.graphic_style {
                reasons.push(format!(
                    "style '{}' vs '{}'",
                    a.graphic_style, b.graphic_style
                ));
            }
            if (a.x_iu, a.y_iu) != (b.x_iu, b.y_iu) {
                reasons.push("position".into());
            }
            if a.angle_mdeg != b.angle_mdeg {
                reasons.push("orientation".into());
            }
            if a.length_iu != b.length_iu {
                reasons.push("length".into());
            }
            if a.name_size_iu != b.name_size_iu {
                reasons.push("name text size".into());
            }
            if a.number_size_iu != b.number_size_iu {
                reasons.push("number text size".into());
            }
            if a.alternates != b.alternates {
                reasons.push("alternate functions".into());
            }
            diffs.push(format!(
                "Pin {} differs ({}).",
                key.2,
                reasons.join(", ")
            ));
        }
        for _ in paired..s_unmatched.len() {
            diffs.push(format!("Pin {} is missing from library symbol.", key.2));
        }
        for _ in paired..l_unmatched.len() {
            diffs.push(format!("Pin {} is missing from schematic symbol.", key.2));
        }
    }

    // Field comparison (`sch_inspection_tool.cpp:407-421`, `lib_symbol.cpp:2810-2839`):
    // Use the placed symbol's fields when available, exempt Reference text, skip KiCad `ki_*`
    // library metadata, report changed/missing library fields (including Value and custom fields
    // like Vendor), and leave added fields and position-only moves clean.
    let field_source = placed_sym.unwrap_or(sch_def);
    let mut placed_fields: BTreeMap<String, String> = BTreeMap::new();
    for prop in field_source.all("property") {
        let name = prop.arg(0);
        if !name.is_empty() {
            placed_fields.insert(name, prop.arg(1));
        }
    }
    let mut checked_fields = HashSet::new();
    for prop in lib_def.all("property") {
        let name = prop.arg(0);
        if name.is_empty()
            || name == "Reference"
            || name.starts_with("ki_")
            || !checked_fields.insert(name.clone())
        {
            continue;
        }
        let lib_val = prop.arg(1);
        match placed_fields.get(&name) {
            None => {
                diffs.push(format!("Field '{name}' is missing from schematic symbol."));
            }
            Some(sch_val) if sch_val != &lib_val => {
                diffs.push(format!("Field '{name}' differs ('{sch_val}' vs '{lib_val}')."));
            }
            Some(_) => {}
        }
    }

    diffs
}

/// Resolve and flatten a library symbol from `sym-lib-table`s (project then globals) with stock
/// `.kicad_sym` / `.kicad_symdir` fallback when the nickname is unregistered.
pub(super) fn lookup_library_symbol(
    tables: &[PathBuf],
    project_dir: &Path,
    stock_dirs: &[PathBuf],
    nickname: &str,
    sym_name: &str,
) -> LibraryLookup {
    if nickname.is_empty() {
        return LibraryLookup::NotConfigured;
    }
    let stock = stock_dirs.iter().find(|p| p.is_dir()).map(PathBuf::as_path);
    let vars = crate::editors::lib_tables::load_kicad_common_vars();
    for table_path in tables {
        let Some(root) = std::fs::read_to_string(table_path)
            .ok()
            .and_then(|s| sexpr::parse(&s).ok())
        else {
            continue;
        };
        for lib in root.all("lib") {
            if !lib.get("name").is_some_and(|n| n.arg(0) == nickname) {
                continue;
            }
            if lib.flag("disabled") {
                return LibraryLookup::Disabled;
            }
            if sym_name.is_empty() {
                return LibraryLookup::ItemMissing;
            }
            let Some(uri_path) = lib.get("uri").and_then(|u| {
                crate::editors::lib_tables::resolve(
                    &u.arg(0),
                    Some(project_dir),
                    stock,
                    true,
                    &|k| crate::editors::lib_tables::env_with_settings(&vars, k),
                )
            }) else {
                return LibraryLookup::ItemMissing;
            };
            return load_kicad_sym(&uri_path, sym_name);
        }
    }
    for dir in stock_dirs {
        let sym_file = dir.join(format!("{nickname}.kicad_sym"));
        if sym_file.is_file() {
            if sym_name.is_empty() {
                return LibraryLookup::ItemMissing;
            }
            return load_kicad_sym(&sym_file, sym_name);
        }
        let sym_dir = dir.join(format!("{nickname}.kicad_symdir"));
        if sym_dir.is_dir() {
            if sym_name.is_empty() {
                return LibraryLookup::ItemMissing;
            }
            return load_kicad_sym(&sym_dir, sym_name);
        }
    }
    LibraryLookup::NotConfigured
}

fn load_kicad_sym(lib_path: &Path, sym_name: &str) -> LibraryLookup {
    if lib_path.is_dir() {
        // Unpacked `.kicad_symdir`: each symbol lives in `<sym_name>.kicad_sym`.
        let file = lib_path.join(format!("{sym_name}.kicad_sym"));
        let Ok(text) = std::fs::read_to_string(&file) else {
            return LibraryLookup::ItemMissing;
        };
        let Ok(tree) = sexpr::parse(&text) else {
            return LibraryLookup::ItemMissing;
        };
        // If derived, follow `(extends ...)` across sibling `.kicad_sym` files in the dir.
        let mut combined_items = vec![sexpr::atom("kicad_symbol_lib")];
        if let Some(first) = tree.all("symbol").find(|s| s.arg(0) == sym_name) {
            combined_items.push(first.clone());
            let mut cur_ext = first.get("extends").map(|e| e.arg(0));
            let mut seen = HashSet::from([sym_name.to_owned()]);
            for _ in 0..32 {
                let Some(parent) = cur_ext.take().filter(|p| !p.is_empty()) else {
                    break;
                };
                if !seen.insert(parent.clone()) {
                    break;
                }
                let pfile = lib_path.join(format!("{parent}.kicad_sym"));
                let Ok(ptext) = std::fs::read_to_string(&pfile) else {
                    break;
                };
                let Ok(ptree) = sexpr::parse(&ptext) else {
                    break;
                };
                if let Some(psym) = ptree.all("symbol").find(|s| s.arg(0) == parent) {
                    cur_ext = psym.get("extends").map(|e| e.arg(0));
                    combined_items.push(psym.clone());
                }
            }
            let container = Sexpr::List(combined_items);
            return match flatten_symbol_in_container(&container, sym_name, None) {
                Some(def) => LibraryLookup::Loaded(def),
                None => LibraryLookup::ItemMissing,
            };
        }
        return LibraryLookup::ItemMissing;
    }
    let Ok(text) = std::fs::read_to_string(lib_path) else {
        return LibraryLookup::ItemMissing;
    };
    let Ok(tree) = sexpr::parse(&text) else {
        return LibraryLookup::ItemMissing;
    };
    match flatten_symbol_in_container(&tree, sym_name, None) {
        Some(def) => LibraryLookup::Loaded(def),
        None => LibraryLookup::ItemMissing,
    }
}

pub(super) fn build_symbol_diff_pages(
    reference: &str,
    lib_id: &str,
    sch_def: Option<&Sexpr>,
    placed_sym: Option<&Sexpr>,
    lookup: &LibraryLookup,
) -> Vec<Page> {
    let (lib_name, sym_name) = super::footprint_associations::split_fpid(lib_id);
    let mut lines: Vec<(LineKind, String)> = Vec::new();
    lines.push((LineKind::Head, "Schematic vs library diff for:".into()));
    let desc = if reference.is_empty() {
        "Symbol".into()
    } else {
        format!("Symbol {reference}")
    };
    lines.push((LineKind::Item, desc));
    lines.push((LineKind::Item, format!("Library: {lib_name}")));
    lines.push((LineKind::Item, format!("Library item: {sym_name}")));
    lines.push((LineKind::Gap, String::new()));

    match lookup {
        LibraryLookup::NotConfigured => {
            lines.push((
                LineKind::Text,
                "The library is not included in the current configuration.".into(),
            ));
        }
        LibraryLookup::Disabled => {
            lines.push((
                LineKind::Text,
                "The library is not enabled in the current configuration.".into(),
            ));
        }
        LibraryLookup::ItemMissing => {
            lines.push((
                LineKind::Text,
                format!("The library no longer contains the item {sym_name}."),
            ));
        }
        LibraryLookup::Loaded(lib_def) => match sch_def {
            None => {
                lines.push((
                    LineKind::Text,
                    "Embedded symbol definition is missing from the schematic.".into(),
                ));
            }
            Some(sch) => {
                let diffs = diff_symbol_sexpr(sch, placed_sym, lib_def);
                if diffs.is_empty() {
                    lines.push((LineKind::Text, "No relevant differences detected.".into()));
                } else {
                    lines.push((LineKind::Head, format!("Differences ({})", diffs.len())));
                    for d in diffs {
                        lines.push((LineKind::Item, d));
                    }
                }
            }
        },
    }

    vec![Page {
        title: "Summary".into(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }]
}

impl KicadBloodPane {
    pub(super) fn diff_footprint(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Compare Footprint with Library is only available on boards.".into());
        }
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let ordered = sheet.tools.ordered();
        if ordered.len() != 1 || crate::engine::is_piece(ordered[0]) {
            return Err("Select a footprint to diff with its library equivalent.".into());
        }
        let id = ordered[0];
        let (fp_uuid, board_path, text) = {
            let _turn = sheet.doc.turn()?;
            if sheet.doc.kind(id)?.0 != "footprint" {
                return Err("Select a footprint to diff with its library equivalent.".into());
            }
            (
                sheet.doc.uuid(id)?,
                sheet.doc.path().to_owned(),
                sheet.doc.text()?,
            )
        };
        let tree =
            sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", board_path.display()))?;
        let want_uuid = super::export_cmp::normalize_kiid(&fp_uuid);
        let fp = tree
            .items()
            .iter()
            .filter(|n| matches!(n.key(), "footprint" | "module"))
            .find(|n| {
                n.get("uuid")
                    .or_else(|| n.get("tstamp"))
                    .is_some_and(|u| super::export_cmp::normalize_kiid(&u.arg(0)) == want_uuid)
            })
            .ok_or("Select a footprint to diff with its library equivalent.")?;

        let project_dir = board_path.parent().unwrap_or(Path::new("."));
        let fpid = fp.arg(0);
        let (lib_name, fp_name) = super::footprint_associations::split_fpid(&fpid);
        let tables: Vec<PathBuf> = std::iter::once(project_dir.join(crate::editors::lib_tables::FP))
            .chain(crate::editors::lib_tables::globals(
                crate::editors::lib_tables::FP,
            ))
            .collect();
        let stock_dirs = crate::editors::symbol_browser::library_folders("FOOTPRINT");
        let lookup = lookup_library_footprint(&tables, project_dir, &stock_dirs, lib_name, fp_name);

        let board_version = tree.get("version").and_then(|v| v.arg(0).parse::<u32>().ok());
        let pages = build_footprint_diff_pages(fp, board_version, &lookup);
        self.resolution = Some(resolution::Report::static_report(
            "Compare Footprint with Library",
            pages,
        ));
        Ok(())
    }

    pub(super) fn diff_symbol(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Compare Symbol with Library is only available on schematics.".into());
        }
        let root_path = self.schematic_root_path();
        let (inst_path, _) = self.active_kicad_sheet_path();
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let ordered = sheet.tools.ordered();
        if ordered.is_empty() {
            return Err("Select a symbol to diff against its library equivalent.".into());
        }
        let (sym_uuid, sch_path, text) = {
            let _turn = sheet.doc.turn()?;
            let mut found = None;
            for raw_id in ordered {
                let id = if crate::engine::is_piece(raw_id) {
                    match sheet.doc.owner(raw_id) {
                        Ok(o) => o,
                        Err(_) => continue,
                    }
                } else {
                    raw_id
                };
                if sheet.doc.kind(id).is_ok_and(|k| k.0 == "symbol") {
                    found = Some(sheet.doc.uuid(id)?);
                    break;
                }
            }
            let Some(u) = found else {
                return Err("Select a symbol to diff against its library equivalent.".into());
            };
            (u, sheet.doc.path().to_owned(), sheet.doc.text()?)
        };
        let tree = sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", sch_path.display()))?;
        let want_uuid = super::export_cmp::normalize_kiid(&sym_uuid);
        let sym = tree
            .all("symbol")
            .find(|n| {
                n.get("uuid")
                    .is_some_and(|u| super::export_cmp::normalize_kiid(&u.arg(0)) == want_uuid)
            })
            .ok_or("Select a symbol to diff against its library equivalent.")?;

        let lib_id = sym.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
        let lib_name_key = sym.get("lib_name").map(|n| n.arg(0)).unwrap_or_default();
        let cache_key = if lib_name_key.is_empty() {
            lib_id.as_str()
        } else {
            lib_name_key.as_str()
        };
        let ns = lib_id.split_once(':').map(|(n, _)| n);
        let sch_def = tree
            .get("lib_symbols")
            .and_then(|ls| flatten_symbol_in_container(ls, cache_key, ns));

        let project_name = root_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let here = (!inst_path.is_empty()).then_some(inst_path.as_str());
        let reference = crate::engine::reference_unit(sym, project_name, here)
            .map(|(r, _)| r)
            .unwrap_or_else(|| sym_prop_value(sym, "Reference"));

        let project_dir = root_path
            .as_deref()
            .and_then(|p| p.parent())
            .or_else(|| sch_path.parent())
            .unwrap_or(Path::new("."));
        let (lib_nick, sym_name) = super::footprint_associations::split_fpid(&lib_id);
        let tables: Vec<PathBuf> = std::iter::once(project_dir.join(crate::editors::lib_tables::SYM))
            .chain(crate::editors::lib_tables::globals(
                crate::editors::lib_tables::SYM,
            ))
            .collect();
        let stock_dirs = crate::editors::symbol_browser::library_folders("SYMBOL");
        let lookup = lookup_library_symbol(&tables, project_dir, &stock_dirs, lib_nick, sym_name);

        let pages = build_symbol_diff_pages(&reference, &lib_id, sch_def.as_ref(), Some(sym), &lookup);
        self.resolution = Some(resolution::Report::static_report(
            "Compare Symbol with Library",
            pages,
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn identical_rotated_and_flipped_footprint_reports_no_differences() {
        let lib_fp = sexpr::parse(
            r#"(footprint "R_0603"
                (layer "F.Cu")
                (attr smd)
                (clearance 0.2)
                (fp_text user "LIB_TEXT" (at 0 1) (layer "F.Fab"))
                (fp_line (start -1 -0.5) (end 1 -0.5) (stroke (width 0.12) (type solid)) (layer "F.SilkS"))
                (pad "1" smd roundrect (at -0.8 0.2 0) (size 0.8 0.9) (layers "F.Cu" "F.Mask" "F.Paste") (roundrect_rratio 0.25))
                (pad "2" smd roundrect (at 0.8 -0.2 0) (size 0.8 0.9) (layers "F.Cu" "F.Mask" "F.Paste") (roundrect_rratio 0.25))
            )"#,
        )
        .unwrap();
        // Placed on B.Cu at (50, 30) rotated 90 deg; clearance absent on board (no override),
        // fp_text changed (ignored per KiCad).
        let board_fp = sexpr::parse(
            r#"(footprint "Resistor_SMD:R_0603"
                (layer "B.Cu")
                (at 50 30 90)
                (attr smd)
                (fp_text user "BOARD_TEXT" (at 0 -1) (layer "B.Fab"))
                (fp_line (start 1 0.5) (end -1 0.5) (stroke (width 0.12) (type solid)) (layer "B.SilkS"))
                (pad "2" smd roundrect (at 0.8 0.2 90) (size 0.8 0.9) (layers "B.Paste" "B.Cu" "B.Mask") (roundrect_rratio 0.25))
                (pad "1" smd roundrect (at -0.8 -0.2 90) (size 0.8 0.9) (layers "B.Cu" "B.Mask" "B.Paste") (roundrect_rratio 0.25))
            )"#,
        )
        .unwrap();
        assert!(diff_footprint_sexpr(&board_fp, &lib_fp, Some(20241229)).is_empty());

        // Same B.Cu 90 deg footprint using modern `(transform (translate 50 30) (rotate 90) (scale 1 1))`.
        let board_fp_transform = sexpr::parse(
            r#"(footprint "Resistor_SMD:R_0603"
                (layer "B.Cu")
                (transform (translate 50 30) (rotate 90) (scale 1 1))
                (attr smd)
                (fp_line (start 1 0.5) (end -1 0.5) (stroke (width 0.12) (type solid)) (layer "B.SilkS"))
                (pad "2" smd roundrect (at 0.8 0.2 90) (size 0.8 0.9) (layers "B.Paste" "B.Cu" "B.Mask") (roundrect_rratio 0.25))
                (pad "1" smd roundrect (at -0.8 -0.2 90) (size 0.8 0.9) (layers "B.Cu" "B.Mask" "B.Paste") (roundrect_rratio 0.25))
            )"#,
        )
        .unwrap();
        assert!(diff_footprint_sexpr(&board_fp_transform, &lib_fp, Some(20260826)).is_empty());
    }

    #[test]
    fn footprint_diff_detects_attrs_overrides_pads_and_graphics() {
        let lib_fp = sexpr::parse(
            r#"(footprint "R_0603"
                (layer "F.Cu")
                (attr smd)
                (fp_line (start -1 -0.5) (end 1 -0.5) (stroke (width 0.12)) (layer "F.SilkS"))
                (pad "1" smd rect (at -0.8 0) (size 0.8 0.9) (layers "F.Cu" "F.Mask" "F.Paste"))
            )"#,
        )
        .unwrap();
        let board_fp = sexpr::parse(
            r#"(footprint "Resistor_SMD:R_0603"
                (layer "F.Cu")
                (attr through_hole dnp exclude_from_bom)
                (clearance 0.25)
                (fp_line (start -1 -0.5) (end 1 -0.5) (stroke (width 0.12)) (layer "F.SilkS"))
                (pad "1" smd rect (at -0.8 0) (size 1.0 0.9) (layers "F.Cu" "F.Mask" "F.Paste"))
            )"#,
        )
        .unwrap();
        let diffs = diff_footprint_sexpr(&board_fp, &lib_fp, Some(20241229));
        assert!(diffs.iter().any(|d| d.contains("Footprint types differ")));
        assert!(diffs.iter().any(|d| d.contains("Do not populate")));
        assert!(diffs.iter().any(|d| d.contains("Exclude from bill of materials")));
        assert!(diffs.iter().any(|d| d.contains("Pad clearance overridden")));
        assert!(diffs.iter().any(|d| d.contains("Pad 1 differs")));
    }

    #[test]
    fn footprint_diff_detects_pad_chamfers_and_keepout_zone_changes() {
        let lib_fp = sexpr::parse(
            r#"(footprint "FP_KEEPOUT"
                (layer "F.Cu")
                (attr smd)
                (pad "1" smd roundrect (at 0 0) (size 2 2) (layers "F.Cu" "F.Mask")
                    (roundrect_rratio 0.25) (chamfer_ratio 0.25) (chamfer top_left))
                (zone (net 0) (net_name "") (layer "F.Cu")
                    (keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour not_allowed) (footprints allowed))
                    (polygon (pts (xy 0 0) (xy 2 0) (xy 2 2) (xy 0 2))))
            )"#,
        )
        .unwrap();
        assert!(diff_footprint_sexpr(&lib_fp, &lib_fp, Some(20241229)).is_empty());

        let chamfer_corner = sexpr::parse(
            &lib_fp.compact().replace("(chamfer top_left)", "(chamfer bottom_left)"),
        )
        .unwrap();
        assert!(
            diff_footprint_sexpr(&chamfer_corner, &lib_fp, Some(20241229))
                .iter()
                .any(|d| d.contains("Pad 1 differs"))
        );

        let chamfer_ratio = sexpr::parse(
            &lib_fp.compact().replace("(chamfer_ratio 0.25)", "(chamfer_ratio 0.3)"),
        )
        .unwrap();
        assert!(
            diff_footprint_sexpr(&chamfer_ratio, &lib_fp, Some(20241229))
                .iter()
                .any(|d| d.contains("Pad 1 differs"))
        );

        let keepout_rule = sexpr::parse(
            &lib_fp.compact().replace("(tracks allowed)", "(tracks not_allowed)"),
        )
        .unwrap();
        assert!(
            diff_footprint_sexpr(&keepout_rule, &lib_fp, Some(20241229))
                .iter()
                .any(|d| d.contains("Rule area / zone differs"))
        );

        let keepout_poly = sexpr::parse(
            &lib_fp.compact().replace("(xy 2 0)", "(xy 3 0)"),
        )
        .unwrap();
        assert!(
            diff_footprint_sexpr(&keepout_poly, &lib_fp, Some(20241229))
                .iter()
                .any(|d| d.contains("Rule area / zone differs"))
        );

        // 1 nm shift on a corner that would change the lexicographic min stays clean.
        let one_nm_shift = sexpr::parse(
            &lib_fp.compact().replace("(xy 0 2)", "(xy -0.000001 2)"),
        )
        .unwrap();
        assert!(diff_footprint_sexpr(&one_nm_shift, &lib_fp, Some(20241229)).is_empty());

        // Second polygon hole + arc mid change are both detected.
        let hole_and_arc_lib = sexpr::parse(
            r#"(footprint "FP_HOLE_ARC"
                (layer "F.Cu")
                (attr smd)
                (zone (net 0) (net_name "") (layer "F.Cu")
                    (keepout (tracks allowed) (vias allowed) (pads allowed) (copperpour not_allowed) (footprints allowed))
                    (polygon (pts (xy 0 0) (arc (start 2 0) (mid 3 1) (end 2 2)) (xy 0 2)))
                    (polygon (pts (xy 0.3 0.3) (xy 0.3 1) (xy 1 1))))
            )"#,
        )
        .unwrap();
        assert!(diff_footprint_sexpr(&hole_and_arc_lib, &hole_and_arc_lib, Some(20241229)).is_empty());

        let hole_moved = sexpr::parse(
            &hole_and_arc_lib.compact().replace("(xy 1 1)", "(xy 1.2 1)"),
        )
        .unwrap();
        assert!(
            diff_footprint_sexpr(&hole_moved, &hole_and_arc_lib, Some(20241229))
                .iter()
                .any(|d| d.contains("Rule area / zone differs"))
        );

        let arc_mid_moved = sexpr::parse(
            &hole_and_arc_lib.compact().replace("(mid 3 1)", "(mid 4 1)"),
        )
        .unwrap();
        assert!(
            diff_footprint_sexpr(&arc_mid_moved, &hole_and_arc_lib, Some(20241229))
                .iter()
                .any(|d| d.contains("Rule area / zone differs"))
        );
    }

    #[test]
    fn footprint_lookup_respects_disabled_and_wrapper() {
        let tmp = std::env::temp_dir().join(format!(
            "bp-fp-diff-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let proj = tmp.join("proj");
        let stock = tmp.join("stock");
        let pretty = stock.join("Custom.pretty");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&pretty).unwrap();
        std::fs::write(
            pretty.join("FP1.kicad_mod"),
            r#"(kicad_footprint_lib (footprint "FP1" (layer "F.Cu") (attr smd)))"#,
        )
        .unwrap();

        // Unregistered falls back to stock.
        assert!(matches!(
            lookup_library_footprint(&[], &proj, &[stock.clone()], "Custom", "FP1"),
            LibraryLookup::Loaded(_)
        ));

        // Disabled row in fp-lib-table shadows stock.
        let tbl = proj.join("fp-lib-table");
        std::fs::write(
            &tbl,
            format!(
                r#"(fp_lib_table (lib (name "Custom")(type "KiCad")(uri "{}")(options "")(descr "")(disabled)))"#,
                pretty.display()
            ),
        )
        .unwrap();
        assert_eq!(
            lookup_library_footprint(&[tbl.clone()], &proj, &[stock.clone()], "Custom", "FP1"),
            LibraryLookup::Disabled
        );

        // Missing item returns ItemMissing.
        std::fs::write(
            &tbl,
            format!(
                r#"(fp_lib_table (lib (name "Custom")(type "KiCad")(uri "{}")(options "")(descr "")))"#,
                pretty.display()
            ),
        )
        .unwrap();
        assert_eq!(
            lookup_library_footprint(&[tbl], &proj, &[stock], "Custom", "NO_SUCH"),
            LibraryLookup::ItemMissing
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn symbol_diff_flattens_extends_and_checks_placed_fields_and_jumper_pins() {
        let lib = sexpr::parse(
            r#"(kicad_symbol_lib
                (symbol "Base"
                    (property "Reference" "R" (at 0 0 0))
                    (property "Value" "R" (at 0 -1 0))
                    (property "Footprint" "Pkg:Base" (at 0 -2 0))
                    (property "Vendor" "Acme" (at 0 -3 0))
                    (property "ki_keywords" "res" (at 0 0 0))
                    (symbol "Base_0_1"
                        (rectangle (start -2 2) (end 2 -2) (stroke (width 0.254)) (fill (type none)))
                    )
                    (symbol "Base_1_1"
                        (pin passive line (at -5.08 0 0) (length 2.54) (name "A") (number "1"))
                        (pin passive line (at 5.08 0 180) (length 2.54) (name "B") (number "1"))
                    )
                )
                (symbol "Derived"
                    (extends "Base")
                    (property "Footprint" "Pkg:Derived" (at 0 -2 0))
                )
            )"#,
        )
        .unwrap();
        let flat_lib = flatten_symbol_in_container(&lib, "Derived", None).unwrap();

        // Placed symbol changes Reference, moves Value, and adds an extra custom field -> clean!
        let placed_clean = sexpr::parse(
            r#"(symbol (lib_id "Lib:Derived")
                (property "Reference" "R17" (at 10 10 0))
                (property "Value" "R" (at 5 5 0))
                (property "Footprint" "Pkg:Derived" (at 0 -2 0))
                (property "Vendor" "Acme" (at 0 -3 0))
                (property "Notes" "Added on sheet" (at 0 -4 0))
            )"#,
        )
        .unwrap();
        assert!(diff_symbol_sexpr(&flat_lib, Some(&placed_clean), &flat_lib).is_empty());

        // Placed symbol changes Value and removes library Vendor field -> both reported!
        let placed_changed = sexpr::parse(
            r#"(symbol (lib_id "Lib:Derived")
                (property "Reference" "R17" (at 0 0 0))
                (property "Value" "10k" (at 0 -1 0))
                (property "Footprint" "Pkg:Derived" (at 0 -2 0))
            )"#,
        )
        .unwrap();
        let fdiffs = diff_symbol_sexpr(&flat_lib, Some(&placed_changed), &flat_lib);
        assert!(fdiffs.iter().any(|d| d.contains("Field 'Value' differs")));
        assert!(fdiffs.iter().any(|d| d.contains("Field 'Vendor' is missing")));

        // Reordered duplicate jumper pins numbered "1" stay clean; removing one reports missing.
        let reordered = sexpr::parse(
            r#"(symbol "Derived"
                (property "Reference" "R")
                (property "Value" "R")
                (property "Footprint" "Pkg:Derived")
                (property "Vendor" "Acme")
                (symbol "Base_0_1"
                    (rectangle (start -2 2) (end 2 -2) (stroke (width 0.254)) (fill (type none)))
                )
                (symbol "Base_1_1"
                    (pin passive line (at 5.08 0 180) (length 2.54) (name "B") (number "1"))
                    (pin passive line (at -5.08 0 0) (length 2.54) (name "A") (number "1"))
                )
            )"#,
        )
        .unwrap();
        assert!(diff_symbol_sexpr(&reordered, Some(&placed_clean), &flat_lib).is_empty());

        let one_removed = sexpr::parse(
            r#"(symbol "Derived"
                (property "Reference" "R")
                (property "Value" "R")
                (property "Footprint" "Pkg:Derived")
                (property "Vendor" "Acme")
                (symbol "Base_0_1"
                    (rectangle (start -2 2) (end 2 -2) (stroke (width 0.254)) (fill (type none)))
                )
                (symbol "Base_1_1"
                    (pin passive line (at -5.08 0 0) (length 2.54) (name "A") (number "1"))
                )
            )"#,
        )
        .unwrap();
        let pdiffs = diff_symbol_sexpr(&one_removed, Some(&placed_clean), &flat_lib);
        assert!(pdiffs.iter().any(|d| d.contains("Pin 1 is missing from schematic symbol")));

        // Default `compare_symbols.*` checks: alternate function & pin text size report;
        // pin `hide` and `in_bom` stay clean by default.
        let lib_pin_opts = sexpr::parse(
            r#"(symbol "U"
                (in_bom yes)
                (symbol "U_1_1"
                    (pin input line (at 0 0 0) (length 2.54)
                        (name "A" (effects (font (size 1 1))))
                        (number "1" (effects (font (size 1 1))))
                        (alternate "B" input line))
                )
            )"#,
        )
        .unwrap();
        let hide_and_bom_only = sexpr::parse(
            r#"(symbol "U"
                (in_bom no)
                (symbol "U_1_1"
                    (pin input line (at 0 0 0) (length 2.54) (hide yes)
                        (name "A" (effects (font (size 1 1))))
                        (number "1" (effects (font (size 1 1))))
                        (alternate "B" input line))
                )
            )"#,
        )
        .unwrap();
        assert!(diff_symbol_sexpr(&hide_and_bom_only, None, &lib_pin_opts).is_empty());

        let alt_and_size_changed = sexpr::parse(
            r#"(symbol "U"
                (in_bom yes)
                (symbol "U_1_1"
                    (pin input line (at 0 0 0) (length 2.54)
                        (name "A" (effects (font (size 2 2))))
                        (number "1" (effects (font (size 1 1))))
                        (alternate "B" output line))
                )
            )"#,
        )
        .unwrap();
        let odiffs = diff_symbol_sexpr(&alt_and_size_changed, None, &lib_pin_opts);
        assert!(odiffs.iter().any(|d| d.contains("name text size")));
        assert!(odiffs.iter().any(|d| d.contains("alternate functions")));
    }
}
