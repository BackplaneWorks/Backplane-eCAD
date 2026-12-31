//! KiCad 17.4 Microwave Footprint Generators:
//! - `pcbnew.MicrowaveTool.createGap` (`muwave_gap`, `microwave_footprint.cpp`)
//! - `pcbnew.MicrowaveTool.createStub` (`muwave_stub`, `microwave_footprint.cpp`)
//! - `pcbnew.MicrowaveTool.createStubArc` (`muwave_arcstub`, `microwave_footprint.cpp`)
//! - `pcbnew.MicrowaveTool.createLine` (`mw_inductor`, `microwave_inductor.cpp`)
//! - `pcbnew.MicrowaveTool.createFunctionShape` (`muwave_polygon`, `microwave_polygon.cpp`)
//!
//! Generates exact KiCad SMD copper-only (`F.Cu`) footprints with `exclude_from_pos_files`
//! and `exclude_from_bom`, and attaches them to the pointer via `hold_clip` for interactive
//! placement (`R` rotate, `F` flip, grid snap, and full Undo/Redo).

use super::{Ask, Edit, EditorMode, KicadBloodPane, Mods, XY, bulk, origins, tool_options};
use crate::canvas;
use crate::editors::library::uuid;
use crate::editors::line_modes::Lines;
use crate::editors::sexpr::{Sexpr, atom, list, quote};
use crate::editors::tools::Mode;
use crate::engine::LengthUnit;
use gpui::{Context, PathPromptOptions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum MicrowaveKind {
    Gap,
    Stub,
    StubArc,
}

impl MicrowaveKind {
    pub(super) fn prompt_label(self) -> &'static str {
        match self {
            Self::Gap => "Microwave Gap Size (mm, mil, in, um)",
            Self::Stub => "Microwave Stub Size (mm, mil, in, um)",
            Self::StubArc => "Microwave Arc Stub Radius (mm, mil, in, um)",
        }
    }

    pub(super) fn value_name(self) -> &'static str {
        match self {
            Self::Gap => "muwave_gap",
            Self::Stub => "muwave_stub",
            Self::StubArc => "muwave_arcstub",
        }
    }
}

/// Format an exact integer nanometre coordinate as a KiCad mm decimal string without float drift.
pub(super) fn format_nm_as_mm(nm: i64) -> String {
    let neg = nm < 0;
    let abs = nm.unsigned_abs();
    let whole = abs / 1_000_000;
    let frac = abs % 1_000_000;
    let sign = if neg && abs > 0 { "-" } else { "" };
    if frac == 0 {
        format!("{sign}{whole}")
    } else {
        let frac_str = format!("{frac:06}");
        let trimmed = frac_str.trim_end_matches('0');
        format!("{sign}{whole}.{trimmed}")
    }
}

fn nm_atom(nm: i64) -> Sexpr {
    atom(&format_nm_as_mm(nm))
}

fn uuid_node() -> Sexpr {
    list("uuid", [uuid()])
}

/// Parse a positive microwave dimension (mm, mil, in, um, or bare in `unit`) into exact integer nanometres.
pub(super) fn parse_microwave_length_nm_in(raw: &str, unit: LengthUnit) -> Result<i64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a positive length.".into());
    }
    let mm = crate::engine::length_in(trimmed, unit)?;
    if !mm.is_finite() || mm <= 0.0 {
        return Err("Length must be greater than zero.".into());
    }
    let nm = (mm * 1e6).round() as i64;
    if nm <= 0 {
        return Err("Length is too small (must be at least 1 nm).".into());
    }
    Ok(nm)
}

#[cfg(test)]
pub(super) fn parse_microwave_length_nm(raw: &str) -> Result<i64, String> {
    parse_microwave_length_nm_in(raw, LengthUnit::Mm)
}

/// Parse a microwave arc stub angle in degrees (`microwave_footprint.cpp:106-111`):
/// negative values are negated, values above 180° are clamped to 180°, and angles under 5°
/// are refused because KiCad's 5° step loop produces a degenerate polygon fan.
pub(super) fn parse_microwave_angle_deg(raw: &str) -> Result<f64, String> {
    let trimmed = raw.trim().trim_end_matches("deg").trim_end_matches('°').trim();
    let val: f64 = trimmed
        .parse()
        .map_err(|_| format!("Invalid angle '{trimmed}'. Enter degrees (5 to 180)."))?;
    if !val.is_finite() {
        return Err("Angle must be a finite number.".into());
    }
    let clamped = val.abs().min(180.0);
    if clamped < 5.0 {
        return Err("Arc stub angle must be at least 5 degrees.".into());
    }
    Ok(clamped)
}

/// Board default silkscreen and fabrication text settings from `/board/design_settings/defaults`
/// (`pcbnew/footprint_libraries_utils.cpp:1468-1510`, `board_design_settings.cpp:88,118,900,952`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BoardTextDefaults {
    pub silk_h_nm: i64,
    pub silk_v_nm: i64,
    pub silk_thick_nm: i64,
    pub silk_upright: bool,
    pub silk_italic: bool,
    pub fab_h_nm: i64,
    pub fab_v_nm: i64,
    pub fab_thick_nm: i64,
    pub fab_upright: bool,
    pub fab_italic: bool,
}

impl Default for BoardTextDefaults {
    fn default() -> Self {
        // Constructor defaults when no `.kicad_pro` is loaded (`board_design_settings.cpp:88,118`):
        // upright = false, italic = false.
        Self {
            silk_h_nm: 1_000_000,
            silk_v_nm: 1_000_000,
            silk_thick_nm: 100_000, // `DEFAULT_SILK_TEXT_WIDTH` = 0.1 mm
            silk_upright: false,
            silk_italic: false,
            fab_h_nm: 1_000_000,
            fab_v_nm: 1_000_000,
            fab_thick_nm: 150_000, // `DEFAULT_TEXT_WIDTH` = 0.15 mm
            fab_upright: false,
            fab_italic: false,
        }
    }
}

impl BoardTextDefaults {
    pub(super) fn load_for_board(board_path: &std::path::Path) -> Self {
        let mut out = Self::default();
        let pro = board_path.with_extension("kicad_pro");
        let Ok(bytes) = std::fs::read(&pro) else {
            return out;
        };
        let Ok(root) = crate::engine::jsonc::parse(&bytes) else {
            return out;
        };
        let defs = root.pointer("/board/design_settings/defaults");
        // A key that the project leaves out keeps its first value, `false` (`m_resetParamsIfMissing`
        // in `board_design_settings.cpp`; recorded in `dialogs/edit_text_graphics_refs_pro_174`).
        out.silk_upright = defs
            .and_then(|d| d.get("silk_text_upright"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        out.fab_upright = defs
            .and_then(|d| d.get("fab_text_upright"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        out.silk_italic = defs
            .and_then(|d| d.get("silk_text_italic"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        out.fab_italic = defs
            .and_then(|d| d.get("fab_text_italic"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let read_pos_nm = |key: &str| -> Option<i64> {
            let mm = defs?.get(key)?.as_f64()?;
            if mm.is_finite() && mm > 0.0 {
                let nm = (mm * 1e6).round() as i64;
                (nm > 0).then_some(nm)
            } else {
                None
            }
        };
        if let Some(v) = read_pos_nm("silk_text_size_h") {
            out.silk_h_nm = v;
        }
        if let Some(v) = read_pos_nm("silk_text_size_v") {
            out.silk_v_nm = v;
        }
        if let Some(v) = read_pos_nm("silk_text_thickness") {
            out.silk_thick_nm = v;
        }
        if let Some(v) = read_pos_nm("fab_text_size_h") {
            out.fab_h_nm = v;
        }
        if let Some(v) = read_pos_nm("fab_text_size_v") {
            out.fab_v_nm = v;
        }
        if let Some(v) = read_pos_nm("fab_text_thickness") {
            out.fab_thick_nm = v;
        }
        out
    }

    /// Exact `PCB_BASE_FRAME::CreateNewFootprint` field Y positions (`footprint_libraries_utils.cpp:1468-1492`):
    /// `(reference_y_nm, value_y_nm, fab_ref_y_nm)`.
    pub(super) fn field_y_positions_nm(self) -> (i64, i64, i64) {
        let mut y = 0_i64;
        y -= self.silk_v_nm / 2;
        let ref_y = y;
        y += self.silk_v_nm;
        y += self.fab_v_nm / 2;
        let val_y = y;
        y += self.fab_v_nm;
        y += self.fab_v_nm / 2;
        let fab_ref_y = y;
        (ref_y, val_y, fab_ref_y)
    }
}

fn make_font_sexpr(v_nm: i64, h_nm: i64, thick_nm: i64, italic: bool) -> Sexpr {
    // `common/eda_text.cpp:1091-1092`: KiCad serializes `(size <height> <width>)`.
    let mut items = vec![
        list("size", [nm_atom(v_nm), nm_atom(h_nm)]),
        list("thickness", [nm_atom(thick_nm)]),
    ];
    if italic {
        items.push(list("italic", [atom("yes")]));
    }
    list("font", items)
}

#[allow(clippy::too_many_arguments)]
fn make_prop_sexpr(
    name: &str,
    value: &str,
    layer: &str,
    x_nm: i64,
    y_nm: i64,
    v_nm: i64,
    h_nm: i64,
    thick_nm: i64,
    upright: bool,
    italic: bool,
) -> Sexpr {
    let mut items = vec![
        quote(name),
        quote(value),
        list("at", [nm_atom(x_nm), nm_atom(y_nm), atom("0")]),
    ];
    // `pcb_io_kicad_sexpr.cpp:2762`: emit `(unlocked yes)` after `(at ...)` when `!KeepUpright`.
    if !upright {
        items.push(list("unlocked", [atom("yes")]));
    }
    items.push(list("layer", [quote(layer)]));
    items.push(uuid_node());
    items.push(list(
        "effects",
        [make_font_sexpr(v_nm, h_nm, thick_nm, italic)],
    ));
    list("property", items)
}

fn make_fab_ref_text(fab_ref_y_nm: i64, text_defaults: BoardTextDefaults) -> Sexpr {
    let mut fab_ref_items = vec![
        atom("user"),
        quote("${REFERENCE}"),
        list("at", [nm_atom(0), nm_atom(fab_ref_y_nm), atom("0")]),
    ];
    if !text_defaults.fab_upright {
        fab_ref_items.push(list("unlocked", [atom("yes")]));
    }
    fab_ref_items.push(list("layer", [quote("F.Fab")]));
    fab_ref_items.push(uuid_node());
    fab_ref_items.push(list(
        "effects",
        [make_font_sexpr(
            text_defaults.fab_v_nm,
            text_defaults.fab_h_nm,
            text_defaults.fab_thick_nm,
            text_defaults.fab_italic,
        )],
    ));
    list("fp_text", fab_ref_items)
}

fn make_smd_pad(shape: &str, num: &str, x_nm: i64, y_nm: i64, w_nm: i64, h_nm: i64) -> Sexpr {
    list(
        "pad",
        [
            quote(num),
            atom("smd"),
            atom(shape),
            list("at", [nm_atom(x_nm), nm_atom(y_nm)]),
            list("size", [nm_atom(w_nm), nm_atom(h_nm)]),
            list("layers", [quote("F.Cu")]),
            uuid_node(),
        ],
    )
}

/// Build the KiCad `(footprint ...)` S-expression for a microwave gap, stub, or arc stub,
/// matching `MICROWAVE_TOOL::createFootprint` (`pcbnew/microwave/microwave_footprint.cpp`).
pub(super) fn build_microwave_footprint_sexpr(
    kind: MicrowaveKind,
    track_width_nm: i64,
    size_nm: i64,
    angle_deg: Option<f64>,
    text_defaults: BoardTextDefaults,
) -> Result<Sexpr, String> {
    if track_width_nm <= 0 {
        return Err("Track width must be greater than zero.".into());
    }
    if size_nm <= 0 {
        return Err("Size must be greater than zero.".into());
    }

    // KiCad `microwave_footprint.cpp:48-63,195-200` overrides Reference and Value text size
    // with `track_width_nm` (thickness `track_width_nm / 5`) for Gap and Stub; Arc Stub keeps
    // board defaults (silk 0.1 mm, fab 0.15 mm). The third `${REFERENCE}` F.Fab text always
    // keeps board Fab defaults.
    let (ref_h_nm, ref_v_nm, ref_thick_nm, val_h_nm, val_v_nm, val_thick_nm) = match kind {
        MicrowaveKind::Gap | MicrowaveKind::Stub => {
            let t = (track_width_nm / 5).max(1);
            (track_width_nm, track_width_nm, t, track_width_nm, track_width_nm, t)
        }
        MicrowaveKind::StubArc => (
            text_defaults.silk_h_nm,
            text_defaults.silk_v_nm,
            text_defaults.silk_thick_nm,
            text_defaults.fab_h_nm,
            text_defaults.fab_v_nm,
            text_defaults.fab_thick_nm,
        ),
    };
    let (ref_y_nm, val_y_nm, fab_ref_y_nm) = text_defaults.field_y_positions_nm();
    let fab_ref_text = make_fab_ref_text(fab_ref_y_nm, text_defaults);

    let pads: Vec<Sexpr> = match kind {
        MicrowaveKind::Gap => {
            // `createBaseFootprint` uses `ADD_MODE::INSERT` (front push), so pad "2" is first
            // (left) and pad "1" is second (right), with exact integer nm division.
            let offset_x = -(size_nm + track_width_nm) / 2;
            let right_x = offset_x + size_nm + track_width_nm;
            vec![
                make_smd_pad("rect", "2", offset_x, 0, track_width_nm, track_width_nm),
                make_smd_pad("rect", "1", right_x, 0, track_width_nm, track_width_nm),
            ]
        }
        MicrowaveKind::Stub => {
            // `microwave_footprint.cpp:137` renumbers the front pad ("2") to "1" so both
            // touching pads share pad number "1".
            let offset_y = -(size_nm + track_width_nm) / 2;
            vec![
                make_smd_pad("rect", "1", 0, 0, track_width_nm, track_width_nm),
                make_smd_pad("rect", "1", 0, offset_y, track_width_nm, size_nm),
            ]
        }
        MicrowaveKind::StubArc => {
            let deg = angle_deg.ok_or("Arc stub requires an angle in degrees.")?;
            if !deg.is_finite() || deg < 5.0 || deg > 180.0 {
                return Err("Arc stub angle must be between 5 and 180 degrees.".into());
            }
            // Exact KiCad `microwave_footprint.cpp:150-173` loop: `floor(angle / 5) + 3` total
            // vertices: origin, `floor(angle / 5) + 1` arc samples starting at `-angle/2`
            // stepping by `+5°`, then closing back to origin.
            let num_points = (deg / 5.0).floor() as usize + 3;
            let mut pts = Vec::with_capacity(num_points);
            pts.push(list("xy", [nm_atom(0), nm_atom(0)]));
            let half = deg / 2.0;
            let mut theta = -half;
            for _ in 1..(num_points - 1) {
                let rad = theta.to_radians();
                let x_nm = (-(size_nm as f64) * rad.sin()).round() as i64;
                let y_nm = (-(size_nm as f64) * rad.cos()).round() as i64;
                pts.push(list("xy", [nm_atom(x_nm), nm_atom(y_nm)]));
                theta += 5.0;
                if theta > half {
                    theta = half;
                }
            }
            pts.push(list("xy", [nm_atom(0), nm_atom(0)]));

            let pad = list(
                "pad",
                [
                    quote("1"),
                    atom("smd"),
                    atom("custom"),
                    list("at", [nm_atom(0), nm_atom(0)]),
                    list("size", [nm_atom(track_width_nm), nm_atom(track_width_nm)]),
                    list("layers", [quote("F.Cu")]),
                    list(
                        "options",
                        [
                            list("clearance", [atom("outline")]),
                            list("anchor", [atom("rect")]),
                        ],
                    ),
                    list(
                        "primitives",
                        [list(
                            "gr_poly",
                            [
                                list("pts", pts),
                                list("width", [atom("0")]),
                                list("fill", [atom("yes")]),
                            ],
                        )],
                    ),
                    uuid_node(),
                ],
            );
            vec![pad]
        }
    };

    let mut children = vec![
        quote(kind.value_name()),
        list("layer", [quote("F.Cu")]),
        uuid_node(),
        list("at", [atom("0"), atom("0")]),
        make_prop_sexpr(
            "Reference",
            "REF**",
            "F.SilkS",
            0,
            ref_y_nm,
            ref_v_nm,
            ref_h_nm,
            ref_thick_nm,
            text_defaults.silk_upright,
            text_defaults.silk_italic,
        ),
        make_prop_sexpr(
            "Value",
            kind.value_name(),
            "F.Fab",
            0,
            val_y_nm,
            val_v_nm,
            val_h_nm,
            val_thick_nm,
            text_defaults.fab_upright,
            text_defaults.fab_italic,
        ),
        // `microwave_footprint.cpp:193` calls `SetAttributes(FP_EXCLUDE_FROM_POS_FILES | FP_EXCLUDE_FROM_BOM)`,
        // replacing `FP_SMD`.
        list(
            "attr",
            [atom("exclude_from_pos_files"), atom("exclude_from_bom")],
        ),
        fab_ref_text,
    ];
    children.extend(pads);
    Ok(list("footprint", children))
}

/// KiCad `ARC_HIGH_DEF` (0.005 mm = 5000 nm) used by `microwave_inductor.cpp:46`.
const ARC_HIGH_DEF_NM: i64 = 5_000;
/// KiCad `MIN_SEGCOUNT_FOR_CIRCLE` (`geometry_utils.cpp:36`).
const MIN_SEGCOUNT_FOR_CIRCLE: f64 = 8.0;
/// KiCad `ADJUST_SIZE` (`microwave_inductor.cpp:129`).
const INDUCTOR_ADJUST_SIZE: f64 = 0.988;

/// Exact port of KiCad `GetArcToSegmentCount` (`libs/kimath/src/geometry/geometry_utils.cpp:38`).
fn get_arc_to_segment_count(radius_nm: i64, error_max_nm: i64, arc_angle_deg: f64) -> i64 {
    let r = radius_nm.max(1) as f64;
    let err = error_max_nm.max(1) as f64;
    let rel_error = err / r;
    let arc_increment = if rel_error >= 2.0 {
        360.0 / MIN_SEGCOUNT_FOR_CIRCLE
    } else {
        (180.0 / std::f64::consts::PI * (1.0 - rel_error).clamp(-1.0, 1.0).acos() * 2.0)
            .min(360.0 / MIN_SEGCOUNT_FOR_CIRCLE)
    };
    let seg_count = (arc_angle_deg.abs() / arc_increment).round() as i64;
    seg_count.max(2)
}

/// Exact port of KiCad `EDA_ANGLE(const VECTOR2D&)` (`libs/kimath/include/geometry/eda_angle.h:71`).
fn eda_angle_deg_from_vec(dx: i64, dy: i64) -> f64 {
    if dx == 0 && dy == 0 {
        0.0
    } else if dy == 0 {
        if dx >= 0 { 0.0 } else { -180.0 }
    } else if dx == 0 {
        if dy >= 0 { 90.0 } else { -90.0 }
    } else if dx == dy {
        if dx >= 0 { 45.0 } else { -135.0 }
    } else if dx == -dy {
        if dx >= 0 { -45.0 } else { 135.0 }
    } else {
        (dy as f64).atan2(dx as f64).to_degrees()
    }
}

/// Exact port of KiCad `RotatePoint(int* pX, int* pY, int cx, int cy, const EDA_ANGLE&)`
/// (`libs/kimath/src/trigo.cpp:227-276`).
fn rotate_point_nm(pt: (i64, i64), center: (i64, i64), angle_deg: f64) -> (i64, i64) {
    let ox = pt.0 - center.0;
    let oy = pt.1 - center.1;
    let mut norm = angle_deg % 360.0;
    if norm < 0.0 {
        norm += 360.0;
    }
    let (rx, ry) = if (norm - 0.0).abs() < 1e-12 || (norm - 360.0).abs() < 1e-12 {
        (ox, oy)
    } else if (norm - 90.0).abs() < 1e-12 {
        (oy, -ox)
    } else if (norm - 180.0).abs() < 1e-12 {
        (-ox, -oy)
    } else if (norm - 270.0).abs() < 1e-12 {
        (-oy, ox)
    } else {
        let (sinus, cosinus) = norm.to_radians().sin_cos();
        (
            ((oy as f64) * sinus + (ox as f64) * cosinus).round() as i64,
            ((oy as f64) * cosinus - (ox as f64) * sinus).round() as i64,
        )
    };
    (rx + center.0, ry + center.1)
}

/// Exact port of KiCad `gen_arc` (`pcbnew/microwave/microwave_inductor.cpp:41-67`).
fn gen_inductor_arc(
    buffer: &mut Vec<(i64, i64)>,
    start_pt: (i64, i64),
    center: (i64, i64),
    arc_angle_deg: f64,
) {
    let first_x = (start_pt.0 - center.0) as f64;
    let first_y = (start_pt.1 - center.1) as f64;
    let radius = first_x.hypot(first_y);
    let seg_count = get_arc_to_segment_count(radius as i64, ARC_HIGH_DEF_NM, arc_angle_deg);
    let increment_angle = arc_angle_deg.to_radians() / (seg_count as f64);
    for ii in 1..=seg_count {
        let rot_angle = increment_angle * (ii as f64);
        let (fsin, fcos) = rot_angle.sin_cos();
        let curr_x = (first_x * fcos + first_y * fsin).round() as i64;
        let curr_y = (first_y * fcos - first_x * fsin).round() as i64;
        buffer.push((center.0 + curr_x, center.1 + curr_y));
    }
}

/// Exact port of KiCad `BuildCornersList_S_Shape` (`pcbnew/microwave/microwave_inductor.cpp:85-248`).
pub(super) fn build_inductor_corners_s_shape(
    start_nm: (i64, i64),
    end_nm: (i64, i64),
    length_nm: i64,
    width_nm: i64,
) -> Result<Vec<(i64, i64)>, String> {
    if width_nm <= 0 {
        return Err("Track width must be greater than zero.".into());
    }
    let dx = end_nm.0 - start_nm.0;
    let dy = end_nm.1 - start_nm.1;
    let min_len = (dx as f64).hypot(dy as f64).round() as i64;
    if min_len <= 0 {
        return Err("Start and end points must be distinct.".into());
    }
    if length_nm < min_len {
        return Err("Requested length < minimum length".into());
    }

    let mut angle_deg = -eda_angle_deg_from_vec(dx, dy);
    let size_x = min_len / 2;
    let size_y = min_len;
    let mut radius = (width_nm * 5).min(size_x / 4);
    if radius <= 0 {
        return Err("Requested length too large".into());
    }

    let mut segm_count: i64 = 0;
    let mut stubs_len: i64;
    let mut segm_len: i64;
    let mut full_len: i64;

    loop {
        stubs_len = (size_y - (radius * 2 * (segm_count + 2))) / 2;
        if stubs_len < size_y / 10 {
            stubs_len = size_y / 10;
            radius = (size_y - (2 * stubs_len)) / (2 * (segm_count + 2));
            if radius < width_nm {
                return Err("Requested length too large".into());
            }
        }
        segm_len = size_x - (radius * 2);
        full_len = 2 * stubs_len;
        full_len += segm_len * segm_count;
        full_len +=
            (((segm_count + 2) as f64) * std::f64::consts::PI * INDUCTOR_ADJUST_SIZE * (radius as f64))
                .round() as i64;
        full_len += segm_len - (2 * radius);

        if full_len >= length_nm {
            break;
        }
        segm_count += 1;
        if segm_count > 10_000 {
            return Err("Requested length too large".into());
        }
    }

    let delta_size = full_len - length_nm;
    segm_len -= delta_size / (segm_count + 1);

    let min_total_length =
        ((2 * stubs_len) as f64 + 2.0 * std::f64::consts::PI * INDUCTOR_ADJUST_SIZE * (radius as f64))
            as i64;
    if min_total_length > length_nm {
        return Err("Requested length too small".into());
    }

    if segm_len - 2 * radius < 0 {
        return Err("Requested length can't be represented".into());
    }

    let mut buffer: Vec<(i64, i64)> = Vec::new();
    let mut pt = start_nm;
    buffer.push(pt);
    pt.1 += stubs_len;
    buffer.push(pt);

    let centre = (pt.0 - radius, pt.1);
    gen_inductor_arc(&mut buffer, pt, centre, -90.0);
    pt = *buffer.last().unwrap();

    let half_size_seg_len = segm_len / 2 - radius;
    if half_size_seg_len != 0 {
        pt.0 -= half_size_seg_len;
        buffer.push(pt);
    }

    let mut sign: i64 = 1;
    let total_turns = segm_count + 1;
    for ii in 0..total_turns {
        sign = if (ii & 1) != 0 { -1 } else { 1 };
        let c = (pt.0, pt.1 + radius);
        gen_inductor_arc(&mut buffer, pt, c, 180.0 * (sign as f64));
        pt = *buffer.last().unwrap();
        pt.0 += segm_len * sign;
        buffer.push(pt);
    }

    sign *= -1;
    if let Some(last) = buffer.last_mut() {
        last.0 = start_nm.0 + radius * sign;
    }

    pt = *buffer.last().unwrap();
    let last_centre = (pt.0, pt.1 + radius);
    gen_inductor_arc(&mut buffer, pt, last_centre, 90.0 * (sign as f64));

    angle_deg += 90.0;
    for p in &mut buffer {
        *p = rotate_point_nm(*p, start_nm, angle_deg);
    }
    buffer.push(end_nm);

    Ok(buffer)
}

/// Build the KiCad `(footprint "mw_inductor" ...)` S-expression matching
/// `MICROWAVE_TOOL::createMicrowaveInductor` (`pcbnew/microwave/microwave_inductor.cpp:344-463`).
pub(super) fn build_microwave_inductor_sexpr(
    start_nm: (i64, i64),
    end_nm: (i64, i64),
    length_nm: i64,
    track_width_nm: i64,
    value_name: &str,
    text_defaults: BoardTextDefaults,
) -> Result<Sexpr, String> {
    let val = value_name.trim();
    if val.is_empty() {
        return Err("Component value cannot be empty.".into());
    }
    let corners = build_inductor_corners_s_shape(start_nm, end_nm, length_nm, track_width_nm)?;

    // KiCad sets `footprint->SetPosition(end_nm)`, so all child coordinates are relative to `end_nm`.
    let rel = |p: (i64, i64)| -> (i64, i64) { (p.0 - end_nm.0, p.1 - end_nm.1) };

    let (_, _, fab_ref_y_nm) = text_defaults.field_y_positions_nm();
    let fab_ref_text = make_fab_ref_text(fab_ref_y_nm, text_defaults);

    // `microwave_inductor.cpp:454-460`: Reference and Value centered at `(start + end) / 2`,
    // offset by `-ref_v_nm` and `+val_v_nm` respectively.
    let mid_world = ((start_nm.0 + end_nm.0) / 2, (start_nm.1 + end_nm.1) / 2);
    let mid_local = rel(mid_world);

    let mut children = vec![
        quote("mw_inductor"),
        list("layer", [quote("F.Cu")]),
        uuid_node(),
        list("at", [atom("0"), atom("0")]),
        make_prop_sexpr(
            "Reference",
            "REF**",
            "F.SilkS",
            mid_local.0,
            mid_local.1 - text_defaults.silk_v_nm,
            text_defaults.silk_v_nm,
            text_defaults.silk_h_nm,
            text_defaults.silk_thick_nm,
            text_defaults.silk_upright,
            text_defaults.silk_italic,
        ),
        make_prop_sexpr(
            "Value",
            val,
            "F.Fab",
            mid_local.0,
            mid_local.1 + text_defaults.fab_v_nm,
            text_defaults.fab_v_nm,
            text_defaults.fab_h_nm,
            text_defaults.fab_thick_nm,
            text_defaults.fab_upright,
            text_defaults.fab_italic,
        ),
        list(
            "attr",
            [atom("exclude_from_pos_files"), atom("exclude_from_bom")],
        ),
        fab_ref_text,
    ];

    for pair in corners.windows(2) {
        let a = rel(pair[0]);
        let b = rel(pair[1]);
        children.push(list(
            "fp_line",
            [
                list("start", [nm_atom(a.0), nm_atom(a.1)]),
                list("end", [nm_atom(b.0), nm_atom(b.1)]),
                list(
                    "stroke",
                    [
                        list("width", [nm_atom(track_width_nm)]),
                        list("type", [atom("solid")]),
                    ],
                ),
                list("layer", [quote("F.Cu")]),
                uuid_node(),
            ],
        ));
    }

    // `footprint->Add(pad)` uses `ADD_MODE::INSERT` (front push): pad "2" at `start`, pad "1" at `end`.
    let start_local = rel(start_nm);
    children.push(make_smd_pad(
        "circle",
        "2",
        start_local.0,
        start_local.1,
        track_width_nm,
        track_width_nm,
    ));
    children.push(make_smd_pad(
        "circle",
        "1",
        0,
        0,
        track_width_nm,
        track_width_nm,
    ));

    Ok(list("footprint", children))
}

pub(super) fn build_microwave_inductor_clip(
    start_nm: (i64, i64),
    end_nm: (i64, i64),
    length_nm: i64,
    track_width_nm: i64,
    value_name: &str,
    text_defaults: BoardTextDefaults,
    board_version: u32,
) -> Result<String, String> {
    let fp = build_microwave_inductor_sexpr(
        start_nm,
        end_nm,
        length_nm,
        track_width_nm,
        value_name,
        text_defaults,
    )?;
    Ok(list(
        "kicad_pcb",
        [list("version", [atom(&board_version.to_string())]), fp],
    )
    .to_file())
}

/// Symmetry mode for `pcbnew.MicrowaveTool.createFunctionShape` (`microwave_polygon.cpp:114`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PolygonShapeMode {
    Normal,
    Symmetrical,
    Mirrored,
}

/// Parsed KiCad microwave shape description file (`microwave_polygon.cpp:200-260`).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PolygonShapeFile {
    pub scale_x_nm_f64: f64,
    pub scale_y_nm_f64: f64,
    pub coords: Vec<(f64, f64)>,
}

/// KiCad signed 32-bit nanometre limit (`±2.147 m`, symmetric so negation never overflows).
const MAX_KICAD_COORD_NM: i64 = i32::MAX as i64;

fn starts_with_ascii_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|part| part.eq_ignore_ascii_case(prefix))
}

fn checked_kicad_nm_f64(val: f64, label: &str) -> Result<i64, String> {
    if !val.is_finite() {
        return Err(format!("{label} exceeds KiCad coordinate range."));
    }
    let rounded = val.round();
    if rounded < -(MAX_KICAD_COORD_NM as f64) || rounded > (MAX_KICAD_COORD_NM as f64) {
        return Err(format!("{label} exceeds KiCad coordinate range."));
    }
    Ok(rounded as i64)
}

fn checked_kicad_nm_i64(val: i64, label: &str) -> Result<i64, String> {
    if !(-MAX_KICAD_COORD_NM..=MAX_KICAD_COORD_NM).contains(&val) {
        return Err(format!("{label} exceeds KiCad coordinate range."));
    }
    Ok(val)
}

/// Parse a KiCad microwave shape description file (`Unit=MM|inch`, `XScale=`, `YScale=`,
/// `$COORD ... $ENDCOORD`), skipping `#` comment lines and blank lines like `FILTER_READER`.
pub(super) fn parse_polygon_shape_file(text: &str) -> Result<PolygonShapeFile, String> {
    let mut unit_nm: f64 = 1_000_000.0; // default MM
    let mut x_scale: f64 = 1.0;
    let mut y_scale: f64 = 1.0;
    let mut coords: Vec<(f64, f64)> = Vec::new();
    let mut in_coord = false;

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if in_coord {
            let mut parts = line.split_whitespace();
            let Some(p1) = parts.next() else {
                continue;
            };
            if starts_with_ascii_ci(p1, "$ENDCOORD") {
                in_coord = false;
                continue;
            }
            let Some(p2) = parts.next() else {
                continue;
            };
            let x: f64 = p1
                .parse()
                .map_err(|_| format!("Invalid X coordinate '{p1}' in shape file."))?;
            let y: f64 = p2
                .parse()
                .map_err(|_| format!("Invalid Y coordinate '{p2}' in shape file."))?;
            if !x.is_finite() || !y.is_finite() {
                return Err("Shape file contains non-finite coordinates.".into());
            }
            coords.push((x, y));
            continue;
        }

        // Tokenize on spaces and '=' matching `strtok(Line, " =\n\r")`.
        let mut tokens = line.split([' ', '\t', '=']).filter(|s| !s.is_empty());
        let Some(key) = tokens.next() else {
            continue;
        };
        if starts_with_ascii_ci(key, "$ENDCOORD") {
            break;
        }
        if starts_with_ascii_ci(key, "$COORD") {
            in_coord = true;
            continue;
        }
        let Some(val) = tokens.next() else {
            continue;
        };
        if starts_with_ascii_ci(key, "Unit") {
            if starts_with_ascii_ci(val, "inch") {
                unit_nm = 25_400_000.0;
            } else if starts_with_ascii_ci(val, "mm") {
                unit_nm = 1_000_000.0;
            }
        } else if starts_with_ascii_ci(key, "XScale") {
            let v: f64 = val
                .parse()
                .map_err(|_| format!("Invalid XScale '{val}' in shape file."))?;
            if !v.is_finite() {
                return Err("XScale must be finite.".into());
            }
            x_scale = v;
        } else if starts_with_ascii_ci(key, "YScale") {
            let v: f64 = val
                .parse()
                .map_err(|_| format!("Invalid YScale '{val}' in shape file."))?;
            if !v.is_finite() {
                return Err("YScale must be finite.".into());
            }
            y_scale = v;
        }
    }

    let scale_x_nm_f64 = x_scale * unit_nm;
    let scale_y_nm_f64 = y_scale * unit_nm;
    checked_kicad_nm_f64(scale_x_nm_f64, "Shape XScale")?;
    checked_kicad_nm_f64(scale_y_nm_f64, "Shape YScale")?;

    Ok(PolygonShapeFile {
        scale_x_nm_f64,
        scale_y_nm_f64,
        coords,
    })
}

/// Build the KiCad `(footprint "muwave_polygon" ...)` S-expression matching
/// `MICROWAVE_TOOL::createPolygonShape` (`pcbnew/microwave/microwave_polygon.cpp:263-390`).
pub(super) fn build_microwave_polygon_sexpr(
    shape: &PolygonShapeFile,
    mode: PolygonShapeMode,
    size_x_override_nm: Option<i64>,
    size_y_override_nm: Option<i64>,
    track_width_nm: i64,
    text_defaults: BoardTextDefaults,
) -> Result<Sexpr, String> {
    if track_width_nm <= 0 {
        return Err("Track width must be greater than zero.".into());
    }
    let scale_x = match size_x_override_nm {
        Some(v) => checked_kicad_nm_i64(v, "Shape X size")? as f64,
        None => shape.scale_x_nm_f64,
    };
    let mut scale_y = match size_y_override_nm {
        Some(v) => checked_kicad_nm_i64(v, "Shape Y size")? as f64,
        None => shape.scale_y_nm_f64,
    };
    if mode == PolygonShapeMode::Mirrored {
        scale_y = -scale_y;
    }
    let size_x_nm = checked_kicad_nm_f64(scale_x, "Shape X size")?;
    let size_y_nm = checked_kicad_nm_f64(scale_y, "Shape Y size")?;
    if size_x_nm == 0 || size_y_nm == 0 {
        return Err("Shape has a null size.".into());
    }
    if shape.coords.is_empty() {
        return Err("Shape has no points.".into());
    }

    let offset_x = checked_kicad_nm_i64(-size_x_nm / 2, "Shape offset")?;
    let right_pad_x = checked_kicad_nm_i64(
        offset_x
            .checked_add(size_x_nm)
            .ok_or("Shape pad position exceeds KiCad coordinate range.")?,
        "Shape pad position",
    )?;
    let mut poly_pts: Vec<(i64, i64)> = Vec::with_capacity(shape.coords.len() + 2);
    poly_pts.push((offset_x, 0));

    let mut last_coord = (offset_x, 0);
    for &(px, py) in &shape.coords {
        let sx = checked_kicad_nm_f64(px * scale_x, "Shape X coordinate")?;
        let sy = checked_kicad_nm_f64(py * scale_y, "Shape Y coordinate")?;
        let x = checked_kicad_nm_i64(
            sx.checked_add(offset_x)
                .ok_or("Shape X coordinate exceeds KiCad coordinate range.")?,
            "Shape X coordinate",
        )?;
        let y = checked_kicad_nm_i64(-sy, "Shape Y coordinate")?;
        last_coord = (x, y);
        poly_pts.push(last_coord);
    }
    if last_coord.1 != 0 {
        poly_pts.push((last_coord.0, 0));
    }

    if mode == PolygonShapeMode::Symmetrical {
        let n = poly_pts.len();
        poly_pts.reserve(n);
        for i in (0..n).rev() {
            let (x, y) = poly_pts[i];
            poly_pts.push((x, checked_kicad_nm_i64(-y, "Shape Y coordinate")?));
        }
    }

    let pts_sexpr: Vec<Sexpr> = poly_pts
        .into_iter()
        .map(|(x, y)| list("xy", [nm_atom(x), nm_atom(y)]))
        .collect();

    let (ref_y_nm, val_y_nm, fab_ref_y_nm) = text_defaults.field_y_positions_nm();
    let fab_ref_text = make_fab_ref_text(fab_ref_y_nm, text_defaults);

    let fp_poly = list(
        "fp_poly",
        [
            list("pts", pts_sexpr),
            list(
                "stroke",
                [list("width", [atom("0")]), list("type", [atom("solid")])],
            ),
            list("fill", [atom("yes")]),
            list("layer", [quote("F.Cu")]),
            uuid_node(),
        ],
    );

    // `createBaseFootprint("muwave_polygon", 0, 2)` inserts pad 1 then pad 2 at the front (`[2, 1]`).
    let pad_left = make_smd_pad("rect", "2", offset_x, 0, track_width_nm, track_width_nm);
    let pad_right = make_smd_pad(
        "rect",
        "1",
        right_pad_x,
        0,
        track_width_nm,
        track_width_nm,
    );

    Ok(list(
        "footprint",
        [
            quote("muwave_polygon"),
            list("layer", [quote("F.Cu")]),
            uuid_node(),
            list("at", [atom("0"), atom("0")]),
            make_prop_sexpr(
                "Reference",
                "REF**",
                "F.SilkS",
                0,
                ref_y_nm,
                text_defaults.silk_v_nm,
                text_defaults.silk_h_nm,
                text_defaults.silk_thick_nm,
                text_defaults.silk_upright,
                text_defaults.silk_italic,
            ),
            make_prop_sexpr(
                "Value",
                "muwave_polygon",
                "F.Fab",
                0,
                val_y_nm,
                text_defaults.fab_v_nm,
                text_defaults.fab_h_nm,
                text_defaults.fab_thick_nm,
                text_defaults.fab_upright,
                text_defaults.fab_italic,
            ),
            list(
                "attr",
                [atom("exclude_from_pos_files"), atom("exclude_from_bom")],
            ),
            fab_ref_text,
            fp_poly,
            pad_left,
            pad_right,
        ],
    ))
}

pub(super) fn build_microwave_polygon_clip(
    shape: &PolygonShapeFile,
    mode: PolygonShapeMode,
    size_x_override_nm: Option<i64>,
    size_y_override_nm: Option<i64>,
    track_width_nm: i64,
    text_defaults: BoardTextDefaults,
    board_version: u32,
) -> Result<String, String> {
    let fp = build_microwave_polygon_sexpr(
        shape,
        mode,
        size_x_override_nm,
        size_y_override_nm,
        track_width_nm,
        text_defaults,
    )?;
    Ok(list(
        "kicad_pcb",
        [list("version", [atom(&board_version.to_string())]), fp],
    )
    .to_file())
}

/// Wrap the microwave footprint in a `(kicad_pcb (version <board_ver>) (footprint ...))` clip
/// suitable for `KicadBloodPane::hold_clip`.
pub(super) fn build_microwave_clip(
    kind: MicrowaveKind,
    track_width_nm: i64,
    size_nm: i64,
    angle_deg: Option<f64>,
    text_defaults: BoardTextDefaults,
    board_version: u32,
) -> Result<String, String> {
    let fp =
        build_microwave_footprint_sexpr(kind, track_width_nm, size_nm, angle_deg, text_defaults)?;
    Ok(list(
        "kicad_pcb",
        [list("version", [atom(&board_version.to_string())]), fp],
    )
    .to_file())
}

/// Resolve the active track width in mm matching KiCad `GetCurrentTrackWidth`
/// (`board_design_settings.cpp:1941-1949`): when `own_sizes` is false, take the board's
/// Default netclass track width from the sibling `.kicad_pro` (falling back to `rules_width`).
/// Preserves any positive representable width (e.g. 0.04 mm) without clamping, and rejects `<= 0`.
pub(super) fn effective_track_width_mm(
    board_path: &std::path::Path,
    rules_width: f64,
    own_sizes: bool,
) -> Result<f64, String> {
    let mut width = rules_width;
    if !own_sizes {
        if let Some(&[w]) = super::routing::sizes(board_path, "Track width").0.as_deref() {
            width = w;
        }
    }
    if !width.is_finite() || width <= 0.0 || (width * 1e6).round() as i64 <= 0 {
        return Err("Current track width must be greater than zero.".into());
    }
    Ok(width)
}

/// Interactive two-point state for `pcbnew.MicrowaveTool.createLine` (`microwave_tool.cpp:96-215`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InductorPick {
    pub(super) from: Option<XY>,
    pub(super) held: Option<XY>,
}

pub(super) const INDUCTOR_FIRST: &str =
    "Click the start point of the microwave inductor. Shift leaves out items, Ctrl the grid, Esc cancels";
const INDUCTOR_SECOND: &str =
    "Click the end point of the microwave inductor (or release drag). Ctrl snaps 45°, Esc clears start";

/// Preview geometry for `CENTRELINE_RECT_ITEM` (`centreline_rect_item.cpp:46-69`, aspect `0.5`):
/// four corners at `start ± (-dy, dx)/4` and `end ± (-dy, dx)/4`, plus centreline.
pub(super) fn inductor_preview_corners(from: XY, to: XY) -> [XY; 4] {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let px = -dy * 0.25;
    let py = dx * 0.25;
    [
        [from[0] + px, from[1] + py],
        [to[0] + px, to[1] + py],
        [to[0] - px, to[1] - py],
        [from[0] - px, from[1] - py],
    ]
}

pub(super) fn inductor_preview_items(from: XY, to: XY, px_per_mm: f64) -> Vec<canvas::Item> {
    let stroke_w = 1.0 / px_per_mm.max(1e-3);
    let corners = inductor_preview_corners(from, to);
    vec![
        canvas::Item {
            id: 0,
            layer: 0,
            // KiCad `inductorAreaFill(0.3, 0.3, 0.5, 0.3)`
            color: 0x4c4c804d,
            shape: canvas::Shape::Polygon(corners.into(), 0.0),
        },
        canvas::Item {
            id: 0,
            layer: 0,
            // KiCad `inductorAreaStroke(0.4, 1.0, 1.0, 1.0)`
            color: 0x66ffffff,
            shape: canvas::Shape::Polygon(corners.into(), stroke_w),
        },
        canvas::Item {
            id: 0,
            layer: 0,
            color: 0x66ffffff,
            shape: canvas::Shape::Line(from, to, stroke_w),
        },
    ]
}

/// Parse a signed dimension (mm, mil, in, um, or bare in `unit`) or expression into KiCad's symmetric `±i32::MAX` nm range.
pub(super) fn parse_signed_microwave_length_nm_in(
    raw: &str,
    label: &str,
    unit: LengthUnit,
) -> Result<i64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} cannot be empty."));
    }
    let mm = crate::engine::length_in(trimmed, unit)?;
    if !mm.is_finite() {
        return Err(format!("{label} must be finite."));
    }
    checked_kicad_nm_f64(mm * 1e6, label)
}

#[cfg(test)]
pub(super) fn parse_signed_microwave_length_nm(raw: &str, label: &str) -> Result<i64, String> {
    parse_signed_microwave_length_nm_in(raw, label, LengthUnit::Mm)
}

impl KicadBloodPane {
    pub(super) fn start_microwave_inductor(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Microwave tools are only available in the PCB Editor.".into());
        }
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        sheet.doc.turn()?;
        sheet.tools.set_mode(Mode::Select);
        sheet.axis = None;
        sheet.inductor_preview = false;
        self.begin_wait(origins::Waits::Inductor(InductorPick::default()));
        self.message = Some(INDUCTOR_FIRST.into());
        Ok(())
    }

    pub(super) fn aim_inductor(
        &mut self,
        mut pick: InductorPick,
        raw: XY,
        at: XY,
        mods: Mods,
        click: bool,
    ) -> Result<(), String> {
        let lines = self.editing.board_lines;
        let sheet = self.board()?.0;
        let Some(from) = pick.from else {
            if click {
                (pick.from, pick.held) = (Some(at), Some(raw));
                sheet.axis = Some([at; 2]);
                sheet.inductor_preview = true;
                self.placing = Some(origins::Waits::Inductor(pick));
                self.message = Some(INDUCTOR_SECOND.into());
            }
            return Ok(());
        };
        let to = if mods.ctrl { Lines::Eighth } else { lines }.end(from, at);
        sheet.view.magnet = Some(to);
        sheet.axis = Some([from, to]);
        sheet.inductor_preview = true;
        if click {
            self.accept_inductor_endpoints(from, to)
        } else {
            Ok(())
        }
    }

    pub(super) fn drop_inductor(&mut self, raw: XY, mods: Mods) -> bool {
        let Some(origins::Waits::Inductor(mut pick)) = self.placing else {
            return false;
        };
        let Some(held) = pick.held.take() else {
            return true;
        };
        self.placing = Some(origins::Waits::Inductor(pick));
        let Ok((sheet, _)) = self.board() else {
            return true;
        };
        let far = (raw[0] - held[0]).hypot(raw[1] - held[1]) * sheet.view.px_per_mm() > 4.0;
        if far {
            let at = sheet.aimed(raw, mods);
            let done = self.aim_inductor(pick, raw, at, mods, true);
            self.say(done);
        }
        true
    }

    pub(super) fn step_back_inductor(&mut self) -> bool {
        let Some(origins::Waits::Inductor(_)) = self
            .placing
            .filter(|w| matches!(w, origins::Waits::Inductor(p) if p.from.is_some()))
        else {
            return false;
        };
        self.placing = Some(origins::Waits::Inductor(InductorPick::default()));
        self.message = Some(INDUCTOR_FIRST.into());
        if let Ok(sheet) = self.sheet() {
            sheet.axis = None;
            sheet.inductor_preview = false;
        }
        self.sync();
        true
    }

    fn accept_inductor_endpoints(&mut self, from: XY, to: XY) -> Result<(), String> {
        let start_nm = (
            checked_kicad_nm_f64(from[0] * 1e6, "Start X")?,
            checked_kicad_nm_f64(from[1] * 1e6, "Start Y")?,
        );
        let end_nm = (
            checked_kicad_nm_f64(to[0] * 1e6, "End X")?,
            checked_kicad_nm_f64(to[1] * 1e6, "End Y")?,
        );
        let dx = end_nm.0 - start_nm.0;
        let dy = end_nm.1 - start_nm.1;
        let min_len = (dx as f64).hypot(dy as f64).round() as i64;
        if min_len <= 0 {
            return Err("Start and end points must be distinct.".into());
        }
        let track_width_nm = {
            let sheet = self.sheet()?;
            let width_mm = effective_track_width_mm(
                sheet.doc.path(),
                sheet.tools.rules.width,
                sheet.tools.own_sizes,
            )?;
            (width_mm * 1e6).round() as i64
        };
        self.placing = None;
        self.message = None;
        if let Ok(sheet) = self.sheet() {
            sheet.view.magnet = None;
            sheet.axis = None;
            sheet.inductor_preview = false;
        }
        let unit = self.ui.status_bar.unit();
        self.ask(
            Ask::MicrowaveInductorLength {
                start_nm,
                end_nm,
                track_width_nm,
            },
            tool_options::shown(min_len as f64 / 1e6, unit),
        );
        Ok(())
    }

    pub(super) fn finish_microwave_inductor_length(
        &mut self,
        start_nm: (i64, i64),
        end_nm: (i64, i64),
        track_width_nm: i64,
        raw: &str,
    ) -> Result<(), String> {
        let unit = self.ui.status_bar.unit();
        let parsed = parse_microwave_length_nm_in(raw, unit).and_then(|length_nm| {
            // Validate geometry immediately so KiCad's exact refusal reason is shown right away.
            build_inductor_corners_s_shape(start_nm, end_nm, length_nm, track_width_nm)?;
            Ok(length_nm)
        });
        let length_nm = match parsed {
            Ok(v) => v,
            Err(e) => {
                // Keep both clicked endpoints and captured track width so the user can retry.
                self.ask(
                    Ask::MicrowaveInductorLength {
                        start_nm,
                        end_nm,
                        track_width_nm,
                    },
                    raw.trim(),
                );
                return Err(e);
            }
        };
        self.message = None;
        self.ask(
            Ask::MicrowaveInductorValue {
                start_nm,
                end_nm,
                length_nm,
                track_width_nm,
            },
            "L",
        );
        Ok(())
    }

    pub(super) fn finish_microwave_inductor_value(
        &mut self,
        start_nm: (i64, i64),
        end_nm: (i64, i64),
        length_nm: i64,
        track_width_nm: i64,
        raw: &str,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Microwave tools are only available in the PCB Editor.".into());
        }
        let val = raw.trim();
        if val.is_empty() {
            self.ask(
                Ask::MicrowaveInductorValue {
                    start_nm,
                    end_nm,
                    length_nm,
                    track_width_nm,
                },
                "L",
            );
            return Err("Component value cannot be empty.".into());
        }
        let (text_defaults, board_version) = {
            let sheet = self.sheet()?;
            let text_defaults = BoardTextDefaults::load_for_board(sheet.doc.path());
            let ver = sheet
                .doc
                .board_version()
                .ok()
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(20261031);
            (text_defaults, ver)
        };
        let clip = build_microwave_inductor_clip(
            start_nm,
            end_nm,
            length_nm,
            track_width_nm,
            val,
            text_defaults,
            board_version,
        )?;
        let to = [end_nm.0 as f64 / 1e6, end_nm.1 as f64 / 1e6];
        self.apply(&[Edit::Paste {
            text: clip,
            from: [0.; 2],
            to,
            numbers: None,
        }])?;
        // Stay ready for another first click just like `microwave_tool.cpp:192`.
        self.placing = Some(origins::Waits::Inductor(InductorPick::default()));
        self.message = Some(format!(
            "Placed microwave inductor {val}. Click next start point (Esc to exit)"
        ));
        Ok(())
    }

    pub(super) fn start_microwave_polygon(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Microwave tools are only available in the PCB Editor.".into());
        }
        let expected_board = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            sheet.doc.turn()?;
            sheet.doc.path().to_owned()
        };
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Shape Description File".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = match prompt.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                _ => None,
            };
            let Some(path) = chosen else { return };
            let text = std::fs::read_to_string(&path);
            let _ = this.update(cx, |this, cx| {
                if this.mode() != EditorMode::Pcb
                    || this
                        .sheet()
                        .map(|s| s.doc.path() != expected_board.as_path())
                        .unwrap_or(true)
                {
                    return;
                }
                let res = match text {
                    Ok(contents) => this.open_microwave_polygon_contents(&path, &contents),
                    Err(e) => Err(format!("Could not read {}: {e}", path.display())),
                };
                this.say(res);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    pub(super) fn open_microwave_polygon_contents(
        &mut self,
        path: &std::path::Path,
        contents: &str,
    ) -> Result<(), String> {
        let shape = parse_polygon_shape_file(contents)?;
        if shape.coords.is_empty() {
            return Err("Shape has no points.".into());
        }
        let unit = self.ui.status_bar.unit();
        let size_x_text = tool_options::shown(shape.scale_x_nm_f64.round() / 1e6, unit);
        let size_y_text = tool_options::shown(shape.scale_y_nm_f64.round() / 1e6, unit);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("shape")
            .to_owned();
        let (doc_path, revision) = {
            let sheet = self.sheet()?;
            (sheet.doc.path().to_owned(), sheet.doc.revision())
        };
        self.microwave_polygon = Some((file_name, shape));
        self.bulk = Some(bulk::Form::microwave_polygon_form(
            doc_path,
            revision,
            unit,
            size_x_text,
            size_y_text,
        ));
        Ok(())
    }

    pub(super) fn apply_microwave_polygon(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Microwave tools are only available in the PCB Editor.".into());
        }
        let Some((_, shape)) = self.microwave_polygon.clone() else {
            return Err("No microwave shape file is loaded.".into());
        };
        let (form_path, form_revision, mode_idx, x_raw, y_raw) = {
            let form = self
                .bulk
                .as_ref()
                .ok_or("No microwave polygon dialog is open.")?;
            let (p, rev) = form.microwave_polygon_meta();
            let (m, x, y) = form.microwave_polygon_values();
            (p, rev, m, x, y)
        };
        let mode = match mode_idx {
            1 => PolygonShapeMode::Symmetrical,
            2 => PolygonShapeMode::Mirrored,
            _ => PolygonShapeMode::Normal,
        };
        let unit = self.ui.status_bar.unit();
        let default_x = tool_options::shown(shape.scale_x_nm_f64.round() / 1e6, unit);
        let default_y = tool_options::shown(shape.scale_y_nm_f64.round() / 1e6, unit);
        let x_override = if x_raw == default_x {
            None
        } else {
            Some(parse_signed_microwave_length_nm_in(&x_raw, "X Size", unit)?)
        };
        let y_override = if y_raw == default_y {
            None
        } else {
            Some(parse_signed_microwave_length_nm_in(&y_raw, "Y Size", unit)?)
        };
        let (track_width_nm, text_defaults, board_version) = {
            let sheet = self.sheet()?;
            if sheet.doc.path() != form_path
                || sheet.doc.revision() != form_revision
                || sheet.doc.behind()?
            {
                return Err(
                    "The document changed meanwhile. Close this and open it again".into(),
                );
            }
            let width_mm = effective_track_width_mm(
                sheet.doc.path(),
                sheet.tools.rules.width,
                sheet.tools.own_sizes,
            )?;
            let tw = (width_mm * 1e6).round() as i64;
            let text_defaults = BoardTextDefaults::load_for_board(sheet.doc.path());
            let ver = sheet
                .doc
                .board_version()
                .ok()
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(20261031);
            (tw, text_defaults, ver)
        };
        let clip_text = build_microwave_polygon_clip(
            &shape,
            mode,
            x_override,
            y_override,
            track_width_nm,
            text_defaults,
            board_version,
        )?;
        // Keep `self.bulk` intact so `bulk_key` reports any `hold_clip` error on the form
        // and clears `self.bulk` only on `Ok(())`.
        self.hold_clip(clip_text)?;
        self.microwave_polygon = None;
        self.message = Some("Click to place muwave_polygon (R rotate, F flip)".into());
        Ok(())
    }

    pub(super) fn start_microwave_prompt(&mut self, kind: MicrowaveKind) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Microwave tools are only available in the PCB Editor.".into());
        }
        let default_mm = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            sheet.doc.turn()?;
            effective_track_width_mm(
                sheet.doc.path(),
                sheet.tools.rules.width,
                sheet.tools.own_sizes,
            )?
        };
        let unit = self.ui.status_bar.unit();
        let default_text = tool_options::shown((default_mm * 1e6).round() / 1e6, unit);
        self.ask(Ask::MicrowaveSize(kind), default_text);
        Ok(())
    }

    pub(super) fn finish_microwave_size(
        &mut self,
        kind: MicrowaveKind,
        raw: &str,
    ) -> Result<(), String> {
        let size_nm = parse_microwave_length_nm_in(raw, self.ui.status_bar.unit())?;
        if kind == MicrowaveKind::StubArc {
            self.ask(Ask::MicrowaveArcAngle { radius_nm: size_nm }, "90.0");
            return Ok(());
        }
        self.hold_microwave_footprint(kind, size_nm, None)
    }

    pub(super) fn finish_microwave_arc_angle(
        &mut self,
        radius_nm: i64,
        raw: &str,
    ) -> Result<(), String> {
        let angle_deg = parse_microwave_angle_deg(raw)?;
        self.hold_microwave_footprint(MicrowaveKind::StubArc, radius_nm, Some(angle_deg))
    }

    fn hold_microwave_footprint(
        &mut self,
        kind: MicrowaveKind,
        size_nm: i64,
        angle_deg: Option<f64>,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Microwave tools are only available in the PCB Editor.".into());
        }
        let (track_width_nm, text_defaults, board_version) = {
            let sheet = self.sheet()?;
            let width_mm = effective_track_width_mm(
                sheet.doc.path(),
                sheet.tools.rules.width,
                sheet.tools.own_sizes,
            )?;
            let tw = (width_mm * 1e6).round() as i64;
            let text_defaults = BoardTextDefaults::load_for_board(sheet.doc.path());
            let ver = sheet
                .doc
                .board_version()
                .ok()
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(20261031);
            (tw, text_defaults, ver)
        };
        let clip_text = build_microwave_clip(
            kind,
            track_width_nm,
            size_nm,
            angle_deg,
            text_defaults,
            board_version,
        )?;
        self.hold_clip(clip_text)?;
        self.message = Some(format!(
            "Click to place {} (R rotate, F flip)",
            kind.value_name()
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use super::*;

    #[test]
    fn gap_uses_exact_integer_nm_offsets_and_kicad_pad_order() {
        // KiCad `microwave_footprint.cpp`: tw=200_000 nm, gap=100_001 nm ->
        // offset_x = -(300_001)/2 = -150_000 nm (-0.15 mm), right = +150_001 nm (0.150001 mm).
        let fp = build_microwave_footprint_sexpr(
            MicrowaveKind::Gap,
            200_000,
            100_001,
            None,
            BoardTextDefaults::default(),
        )
        .unwrap();
        assert_eq!(fp.arg(0), "muwave_gap");
        let attr = fp.get("attr").unwrap();
        let attr_atoms: Vec<&str> = attr
            .items()
            .iter()
            .skip(1)
            .filter_map(|n| match n {
                Sexpr::Atom(a) => Some(a.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(attr_atoms, vec!["exclude_from_pos_files", "exclude_from_bom"]);

        let pads: Vec<&Sexpr> = fp.all("pad").collect();
        assert_eq!(pads.len(), 2);
        // Front-insertion: pad "2" left, pad "1" right.
        assert_eq!(pads[0].arg(0), "2");
        assert_eq!(pads[0].get("at").unwrap().arg(0), "-0.15");
        assert_eq!(pads[0].get("at").unwrap().arg(1), "0");
        assert_eq!(pads[0].get("size").unwrap().arg(0), "0.2");
        assert_eq!(pads[0].get("size").unwrap().arg(1), "0.2");
        assert_eq!(pads[0].get("layers").unwrap().arg(0), "F.Cu");

        assert_eq!(pads[1].arg(0), "1");
        assert_eq!(pads[1].get("at").unwrap().arg(0), "0.150001");
        assert_eq!(pads[1].get("at").unwrap().arg(1), "0");
    }

    #[test]
    fn stub_numbers_both_touching_pads_one_with_exact_nm_offset() {
        let fp = build_microwave_footprint_sexpr(
            MicrowaveKind::Stub,
            200_000,
            1_000_000,
            None,
            BoardTextDefaults::default(),
        )
        .unwrap();
        assert_eq!(fp.arg(0), "muwave_stub");
        let pads: Vec<&Sexpr> = fp.all("pad").collect();
        assert_eq!(pads.len(), 2);
        assert_eq!(pads[0].arg(0), "1");
        assert_eq!(pads[0].get("at").unwrap().arg(1), "0");
        assert_eq!(pads[0].get("size").unwrap().arg(1), "0.2");

        assert_eq!(pads[1].arg(0), "1");
        assert_eq!(pads[1].get("at").unwrap().arg(0), "0");
        assert_eq!(pads[1].get("at").unwrap().arg(1), "-0.6");
        assert_eq!(pads[1].get("size").unwrap().arg(0), "0.2");
        assert_eq!(pads[1].get("size").unwrap().arg(1), "1");
    }

    #[test]
    fn arc_stub_matches_kicad_5_degree_sampling_and_validates_angle() {
        // 12 deg -> floor(12/5) + 3 = 5 points: origin, -6°, -1°, +4°, origin (no +6°).
        let fp = build_microwave_footprint_sexpr(
            MicrowaveKind::StubArc,
            250_000,
            2_000_000,
            Some(12.0),
            BoardTextDefaults::default(),
        )
        .unwrap();
        assert_eq!(fp.arg(0), "muwave_arcstub");
        // Arc Stub Reference uses DEFAULT_SILK_TEXT_WIDTH (0.1 mm), Value uses 0.15 mm.
        let props: Vec<&Sexpr> = fp.all("property").collect();
        assert_eq!(props[0].get("at").unwrap().arg(1), "-0.5");
        assert_eq!(
            props[0]
                .get("effects")
                .unwrap()
                .get("font")
                .unwrap()
                .get("thickness")
                .unwrap()
                .arg(0),
            "0.1"
        );
        assert_eq!(props[1].get("at").unwrap().arg(1), "1");
        assert_eq!(
            props[1]
                .get("effects")
                .unwrap()
                .get("font")
                .unwrap()
                .get("thickness")
                .unwrap()
                .arg(0),
            "0.15"
        );
        let fab_ref = fp.get("fp_text").expect("F.Fab ${REFERENCE}");
        assert_eq!(fab_ref.arg(1), "${REFERENCE}");
        assert_eq!(fab_ref.get("at").unwrap().arg(1), "2.5");
        let pads: Vec<&Sexpr> = fp.all("pad").collect();
        assert_eq!(pads.len(), 1);
        assert_eq!(pads[0].arg(2), "custom");
        let poly = pads[0].get("primitives").unwrap().get("gr_poly").unwrap();
        let pts: Vec<&Sexpr> = poly.get("pts").unwrap().all("xy").collect();
        assert_eq!(pts.len(), 5);
        assert_eq!((pts[0].arg(0).as_str(), pts[0].arg(1).as_str()), ("0", "0"));
        assert_eq!((pts[4].arg(0).as_str(), pts[4].arg(1).as_str()), ("0", "0"));
        // -6°: x = -2 * sin(-6°) > 0, y = -2 * cos(-6°) < 0
        let x1: f64 = pts[1].arg(0).parse().unwrap();
        let y1: f64 = pts[1].arg(1).parse().unwrap();
        assert!((x1 - (-2.0 * (-6.0_f64).to_radians().sin())).abs() < 1e-5);
        assert!((y1 - (-2.0 * (-6.0_f64).to_radians().cos())).abs() < 1e-5);
        // +4° (pts[3]): x = -2 * sin(+4°) < 0
        let x3: f64 = pts[3].arg(0).parse().unwrap();
        assert!((x3 - (-2.0 * (4.0_f64).to_radians().sin())).abs() < 1e-5);

        // Angle parsing: abs + clamp to 180°, refuse < 5° and non-numeric.
        assert_eq!(parse_microwave_angle_deg("-90").unwrap(), 90.0);
        assert_eq!(parse_microwave_angle_deg("240").unwrap(), 180.0);
        assert_eq!(parse_microwave_angle_deg("5").unwrap(), 5.0);
        assert!(parse_microwave_angle_deg("4.9").is_err());
        assert!(parse_microwave_angle_deg("0").is_err());
        assert!(parse_microwave_angle_deg("abc").is_err());
    }

    #[test]
    fn length_parsing_supports_units_and_clip_round_trips() {
        assert_eq!(parse_microwave_length_nm("0.25").unwrap(), 250_000);
        assert_eq!(parse_microwave_length_nm("10 mil").unwrap(), 254_000);
        assert_eq!(parse_microwave_length_nm("500 um").unwrap(), 500_000);
        assert!(parse_microwave_length_nm("0").is_err());
        assert!(parse_microwave_length_nm("-1").is_err());

        let clip = build_microwave_clip(
            MicrowaveKind::Gap,
            250_000,
            500_000,
            None,
            BoardTextDefaults::default(),
            20261031,
        )
        .unwrap();
        let parsed = crate::editors::sexpr::parse(&clip).unwrap();
        assert_eq!(parsed.key(), "kicad_pcb");
        assert!(parsed.get("footprint").is_some());

        // Every generated footprint, both properties, `${REFERENCE}` fp_text, and every pad must
        // carry a distinct `(uuid "<36-char>")` list node (6 for Gap, 6 for Stub, 5 for StubArc),
        // and `glimpse` (what `hold_clip` runs) must accept every clip with non-empty shapes.
        for (kind, angle, expected_count) in [
            (MicrowaveKind::Gap, None, 6usize),
            (MicrowaveKind::Stub, None, 6usize),
            (MicrowaveKind::StubArc, Some(90.0), 5usize),
        ] {
            let clip_str = build_microwave_clip(
                kind,
                254_000,
                1_000_000,
                angle,
                BoardTextDefaults::default(),
                20261031,
            )
            .unwrap();
            let doc = crate::editors::sexpr::parse(&clip_str).unwrap();
            let fp = doc.get("footprint").unwrap();
            let mut seen = std::collections::HashSet::new();
            let fp_u = fp.get("uuid").expect("footprint uuid").arg(0);
            assert_eq!(fp_u.len(), 36);
            assert!(seen.insert(fp_u));
            for prop in fp.all("property") {
                let u = prop.get("uuid").expect("property uuid").arg(0);
                assert_eq!(u.len(), 36);
                assert!(seen.insert(u));
            }
            for txt in fp.all("fp_text") {
                let u = txt.get("uuid").expect("fp_text uuid").arg(0);
                assert_eq!(u.len(), 36);
                assert!(seen.insert(u));
            }
            for pad in fp.all("pad") {
                let u = pad.get("uuid").expect("pad uuid").arg(0);
                assert_eq!(u.len(), 36);
                assert!(seen.insert(u));
            }
            assert_eq!(seen.len(), expected_count, "{kind:?}");

            // Verify real `hold_clip` -> `glimpse` path accepts the clip.
            let preview = crate::engine::glimpse(&clip_str, true).expect("glimpse clip");
            assert!(!preview.shapes.is_empty(), "empty glimpse shapes for {kind:?}");
        }
    }

    #[test]
    fn effective_track_width_uses_default_netclass_when_not_own_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let pcb = dir.path().join("microwave.kicad_pcb");
        let pro = dir.path().join("microwave.kicad_pro");
        std::fs::write(&pcb, "(kicad_pcb)\n").unwrap();
        std::fs::write(
            &pro,
            r#"{
                "board": {
                    "design_settings": {
                        "defaults": {
                            "silk_text_size_h": 1.27,
                            "silk_text_size_v": 1.27,
                            "silk_text_thickness": 0.2032,
                            "fab_text_size_h": 1.0,
                            "fab_text_size_v": 1.0,
                            "fab_text_thickness": 0.15
                        }
                    }
                },
                "net_settings": {
                    "classes": [
                        { "name": "Default", "track_width": 0.254 }
                    ]
                }
            }"#,
        )
        .unwrap();
        // Fresh board (`own_sizes = false`) picks Default netclass 0.254 over initial 0.2.
        assert!((effective_track_width_mm(&pcb, 0.2, false).unwrap() - 0.254).abs() < 1e-9);
        // Custom width (`own_sizes = true`) uses 0.413, and fine 0.04 mm (40 um) is NOT clamped.
        assert!((effective_track_width_mm(&pcb, 0.413, true).unwrap() - 0.413).abs() < 1e-9);
        assert!((effective_track_width_mm(&pcb, 0.04, true).unwrap() - 0.04).abs() < 1e-9);
        assert!(effective_track_width_mm(&pcb, 0.0, true).is_err());
        // Switching back to class (`own_sizes = false`) returns 0.254 even while rules.width is 0.413.
        assert!((effective_track_width_mm(&pcb, 0.413, false).unwrap() - 0.254).abs() < 1e-9);

        // Non-default KiCad microwave demo text defaults give Y = -0.635 / +1.135 / +2.635 mm.
        let demo_defs = BoardTextDefaults::load_for_board(&pcb);
        assert_eq!(demo_defs.field_y_positions_nm(), (-635_000, 1_135_000, 2_635_000));

        // 40 um track width + 100 um gap -> centers at ±70 um (-0.07 / 0.07 mm).
        let fine_gap = build_microwave_footprint_sexpr(
            MicrowaveKind::Gap,
            40_000,
            100_000,
            None,
            BoardTextDefaults::default(),
        )
        .unwrap();
        let fine_pads: Vec<&Sexpr> = fine_gap.all("pad").collect();
        assert_eq!(fine_pads[0].get("at").unwrap().arg(0), "-0.07");
        assert_eq!(fine_pads[1].get("at").unwrap().arg(0), "0.07");

        // 10 mm stub with 0.254 mm width uses 0.254 mm text size and 0.0508 mm thickness for
        // Reference/Value while F.Fab `${REFERENCE}` keeps board Fab defaults (1.0 / 0.15 mm).
        let long_stub = build_microwave_footprint_sexpr(
            MicrowaveKind::Stub,
            254_000,
            10_000_000,
            None,
            demo_defs,
        )
        .unwrap();
        let ref_prop = long_stub.all("property").next().unwrap();
        let font = ref_prop.get("effects").unwrap().get("font").unwrap();
        assert_eq!(font.get("size").unwrap().arg(0), "0.254");
        assert_eq!(font.get("thickness").unwrap().arg(0), "0.0508");
        assert_eq!(ref_prop.get("at").unwrap().arg(1), "-0.635");
        let fab_ref = long_stub.get("fp_text").unwrap();
        assert_eq!(fab_ref.get("at").unwrap().arg(1), "2.635");
        let fab_font = fab_ref.get("effects").unwrap().get("font").unwrap();
        assert_eq!(fab_font.get("size").unwrap().arg(0), "1");
        assert_eq!(fab_font.get("thickness").unwrap().arg(0), "0.15");

        // Asymmetric odd-nm text sizes (`S=900001, F=700003`, `silk_h=0.8`, `fab_h=0.6`) and
        // mixed upright/italic flags: verify exact Y rounding, `(size height width)` order,
        // and `(unlocked yes)` / `(italic yes)`.
        let asym = BoardTextDefaults {
            silk_h_nm: 800_000,
            silk_v_nm: 900_001,
            silk_thick_nm: 100_000,
            silk_upright: true,
            silk_italic: false,
            fab_h_nm: 600_000,
            fab_v_nm: 700_003,
            fab_thick_nm: 150_000,
            fab_upright: false,
            fab_italic: true,
        };
        assert_eq!(asym.field_y_positions_nm(), (-450_000, 800_002, 1_850_006));
        let arc_asym =
            build_microwave_footprint_sexpr(MicrowaveKind::StubArc, 250_000, 2_000_000, Some(90.0), asym)
                .unwrap();
        let props: Vec<&Sexpr> = arc_asym.all("property").collect();
        // Reference: upright=true (no unlocked), size (height=0.900001, width=0.8), no italic.
        assert!(props[0].get("unlocked").is_none());
        let rf = props[0].get("effects").unwrap().get("font").unwrap();
        assert_eq!((rf.get("size").unwrap().arg(0).as_str(), rf.get("size").unwrap().arg(1).as_str()), ("0.900001", "0.8"));
        assert!(rf.get("italic").is_none());
        // Value & `${REFERENCE}`: upright=false -> `(unlocked yes)`, size (0.700003, 0.6), `(italic yes)`.
        assert_eq!(props[1].get("unlocked").unwrap().arg(0), "yes");
        let vf = props[1].get("effects").unwrap().get("font").unwrap();
        assert_eq!((vf.get("size").unwrap().arg(0).as_str(), vf.get("size").unwrap().arg(1).as_str()), ("0.700003", "0.6"));
        assert_eq!(vf.get("italic").unwrap().arg(0), "yes");
        let uf = arc_asym.get("fp_text").unwrap();
        assert_eq!(uf.get("unlocked").unwrap().arg(0), "yes");
        let ufont = uf.get("effects").unwrap().get("font").unwrap();
        assert_eq!((ufont.get("size").unwrap().arg(0).as_str(), ufont.get("size").unwrap().arg(1).as_str()), ("0.700003", "0.6"));
        assert_eq!(ufont.get("italic").unwrap().arg(0), "yes");
    }

    #[test]
    fn inductor_s_shape_matches_kicad_geometry_and_error_bounds() {
        // Horizontal 10 mm span, 20 mm requested length, 0.25 mm track width.
        let start = (0_i64, 0_i64);
        let end = (10_000_000_i64, 0_i64);
        let corners = build_inductor_corners_s_shape(start, end, 20_000_000, 250_000).unwrap();
        assert_eq!(corners.first().copied(), Some(start));
        assert_eq!(corners.last().copied(), Some(end));
        assert!(corners.len() > 10);

        // Total polyline length should closely approximate the requested 20 mm.
        let total_nm: f64 = corners
            .windows(2)
            .map(|w| ((w[1].0 - w[0].0) as f64).hypot((w[1].1 - w[0].1) as f64))
            .sum();
        assert!(
            (total_nm - 20_000_000.0).abs() < 400_000.0,
            "inductor total length {total_nm} nm too far from 20 mm"
        );

        // Error refusals match KiCad `microwave_inductor.cpp:382-403`.
        assert_eq!(
            build_inductor_corners_s_shape(start, end, 9_000_000, 250_000).unwrap_err(),
            "Requested length < minimum length"
        );
        assert_eq!(
            build_inductor_corners_s_shape(start, end, 500_000_000, 250_000).unwrap_err(),
            "Requested length too large"
        );
        assert_eq!(
            build_inductor_corners_s_shape(start, end, 10_000_000, 250_000).unwrap_err(),
            "Requested length too small"
        );

        // Footprint structure + distinct UUIDs + glimpse round-trip.
        let clip = build_microwave_inductor_clip(
            start,
            end,
            20_000_000,
            250_000,
            "L1",
            BoardTextDefaults::default(),
            20261031,
        )
        .unwrap();
        let parsed = crate::editors::sexpr::parse(&clip).unwrap();
        let fp = parsed.get("footprint").unwrap();
        assert_eq!(fp.arg(0), "mw_inductor");
        let lines: Vec<&Sexpr> = fp.all("fp_line").collect();
        assert_eq!(lines.len(), corners.len() - 1);
        let pads: Vec<&Sexpr> = fp.all("pad").collect();
        assert_eq!(pads.len(), 2);
        assert_eq!((pads[0].arg(0).as_str(), pads[0].arg(2).as_str()), ("2", "circle"));
        assert_eq!((pads[1].arg(0).as_str(), pads[1].arg(2).as_str()), ("1", "circle"));
        // Pad "2" at `start - end = (-10, 0)`, pad "1" at `(0, 0)`.
        assert_eq!((pads[0].get("at").unwrap().arg(0).as_str(), pads[0].get("at").unwrap().arg(1).as_str()), ("-10", "0"));
        assert_eq!((pads[1].get("at").unwrap().arg(0).as_str(), pads[1].get("at").unwrap().arg(1).as_str()), ("0", "0"));
        // Reference/Value at midpoint `(-5, ±1)`.
        let props: Vec<&Sexpr> = fp.all("property").collect();
        assert_eq!((props[0].get("at").unwrap().arg(0).as_str(), props[0].get("at").unwrap().arg(1).as_str()), ("-5", "-1"));
        assert_eq!((props[1].arg(1).as_str(), props[1].get("at").unwrap().arg(0).as_str(), props[1].get("at").unwrap().arg(1).as_str()), ("L1", "-5", "1"));

        let mut uuids = std::collections::HashSet::new();
        uuids.insert(fp.get("uuid").unwrap().arg(0));
        for p in &props {
            uuids.insert(p.get("uuid").unwrap().arg(0));
        }
        uuids.insert(fp.get("fp_text").unwrap().get("uuid").unwrap().arg(0));
        for l in &lines {
            uuids.insert(l.get("uuid").unwrap().arg(0));
        }
        for p in &pads {
            uuids.insert(p.get("uuid").unwrap().arg(0));
        }
        assert_eq!(uuids.len(), 1 + 2 + 1 + lines.len() + 2);
        let preview = crate::engine::glimpse(&clip, true).expect("glimpse mw_inductor clip");
        assert!(!preview.shapes.is_empty(), "glimpse must decode mw_inductor clip");
    }

    #[test]
    fn polygon_shape_parser_and_modes_match_kicad() {
        let sample = "\
# KiCad microwave shape comment
Unit=MM
XScale=10.0
YScale=2.0

$COORD
0.0 0.5
0.5 1.0
1.0 0.5
$ENDCOORD
";
        let shape = parse_polygon_shape_file(sample).unwrap();
        assert_eq!(shape.coords.len(), 3);
        assert!((shape.scale_x_nm_f64 - 10_000_000.0).abs() < 1e-6);
        assert!((shape.scale_y_nm_f64 - 2_000_000.0).abs() < 1e-6);

        // Normal: start (-5, 0), 3 scaled points (-5,-1), (0,-2), (5,-1), closing (5, 0) = 5 pts.
        let normal = build_microwave_polygon_sexpr(
            &shape,
            PolygonShapeMode::Normal,
            None,
            None,
            250_000,
            BoardTextDefaults::default(),
        )
        .unwrap();
        assert_eq!(normal.arg(0), "muwave_polygon");
        let poly = normal.get("fp_poly").unwrap();
        assert_eq!(poly.get("fill").unwrap().arg(0), "yes");
        assert_eq!(poly.get("stroke").unwrap().get("width").unwrap().arg(0), "0");
        let pts: Vec<&Sexpr> = poly.get("pts").unwrap().all("xy").collect();
        assert_eq!(pts.len(), 5);
        assert_eq!((pts[0].arg(0).as_str(), pts[0].arg(1).as_str()), ("-5", "0"));
        assert_eq!((pts[1].arg(0).as_str(), pts[1].arg(1).as_str()), ("-5", "-1"));
        assert_eq!((pts[2].arg(0).as_str(), pts[2].arg(1).as_str()), ("0", "-2"));
        assert_eq!((pts[4].arg(0).as_str(), pts[4].arg(1).as_str()), ("5", "0"));
        let pads: Vec<&Sexpr> = normal.all("pad").collect();
        assert_eq!((pads[0].arg(0).as_str(), pads[0].get("at").unwrap().arg(0).as_str()), ("2", "-5"));
        assert_eq!((pads[1].arg(0).as_str(), pads[1].get("at").unwrap().arg(0).as_str()), ("1", "5"));

        // Symmetrical doubles points with mirrored Y in reverse order (10 pts).
        let sym = build_microwave_polygon_sexpr(
            &shape,
            PolygonShapeMode::Symmetrical,
            None,
            None,
            250_000,
            BoardTextDefaults::default(),
        )
        .unwrap();
        let sym_pts: Vec<&Sexpr> = sym.get("fp_poly").unwrap().get("pts").unwrap().all("xy").collect();
        assert_eq!(sym_pts.len(), 10);
        assert_eq!((sym_pts[7].arg(0).as_str(), sym_pts[7].arg(1).as_str()), ("0", "2"));

        // Mirrored negates Y (peak at (0, +2)).
        let mir = build_microwave_polygon_sexpr(
            &shape,
            PolygonShapeMode::Mirrored,
            None,
            None,
            250_000,
            BoardTextDefaults::default(),
        )
        .unwrap();
        let mir_pts: Vec<&Sexpr> = mir.get("fp_poly").unwrap().get("pts").unwrap().all("xy").collect();
        assert_eq!((mir_pts[2].arg(0).as_str(), mir_pts[2].arg(1).as_str()), ("0", "2"));

        // Inch unit test.
        let inch_shape = parse_polygon_shape_file("Unit=inch\nXScale=1\nYScale=0.5\n$COORD\n0 1\n1 1\n$ENDCOORD\n").unwrap();
        assert!((inch_shape.scale_x_nm_f64 - 25_400_000.0).abs() < 1e-6);
        assert!((inch_shape.scale_y_nm_f64 - 12_700_000.0).abs() < 1e-6);

        // Null size and empty points refusals.
        assert_eq!(
            build_microwave_polygon_sexpr(&shape, PolygonShapeMode::Normal, Some(0), None, 250_000, BoardTextDefaults::default()).unwrap_err(),
            "Shape has a null size."
        );
        let empty = parse_polygon_shape_file("Unit=MM\nXScale=10\nYScale=2\n$COORD\n$ENDCOORD\n").unwrap();
        assert_eq!(
            build_microwave_polygon_sexpr(&empty, PolygonShapeMode::Normal, None, None, 250_000, BoardTextDefaults::default()).unwrap_err(),
            "Shape has no points."
        );

        let clip = build_microwave_polygon_clip(
            &shape,
            PolygonShapeMode::Symmetrical,
            None,
            None,
            250_000,
            BoardTextDefaults::default(),
            20261031,
        )
        .unwrap();
        // UTF-8 headers/values must not panic on byte slicing.
        let utf8 = parse_polygon_shape_file("Unit=毫米\nTolééé=1\nXScale=10\nYScale=2\n$COORD\n0.5 1\n1 0.5\n$ENDCOORD\n").unwrap();
        assert_eq!(utf8.coords.len(), 2);

        // Out-of-range scales / overrides must fail cleanly without overflow or i64::MIN negation panic.
        assert!(parse_polygon_shape_file("Unit=MM\nXScale=-1e20\nYScale=1\n$COORD\n0.5 1\n1 0.5\n$ENDCOORD\n").is_err());
        assert!(parse_polygon_shape_file("Unit=MM\nXScale=1e308\nYScale=1\n$COORD\n0.5 1\n1 0.5\n$ENDCOORD\n").is_err());
        assert!(build_microwave_polygon_sexpr(&shape, PolygonShapeMode::Normal, Some(i64::MIN), None, 250_000, BoardTextDefaults::default()).is_err());

        let preview = crate::engine::glimpse(&clip, true).expect("glimpse muwave_polygon clip");
        assert!(!preview.shapes.is_empty(), "glimpse must decode muwave_polygon clip");

        // Inductor preview rectangle aspect 0.5: (0,0)->(8,4) mm gives offsets ±(-1, 2) mm.
        let corners = inductor_preview_corners([0.0, 0.0], [8.0, 4.0]);
        assert_eq!(corners[0], [-1.0, 2.0]);
        assert_eq!(corners[1], [7.0, 6.0]);
        assert_eq!(corners[2], [9.0, 2.0]);
        assert_eq!(corners[3], [1.0, -2.0]);
        assert_eq!(inductor_preview_items([0.0, 0.0], [8.0, 4.0], 10.0).len(), 3);
        assert_eq!(parse_signed_microwave_length_nm("-2.5 mm", "Y Size").unwrap(), -2_500_000);
        assert_eq!(parse_signed_microwave_length_nm("-3+2", "X Size").unwrap(), -1_000_000);
        assert_eq!(parse_signed_microwave_length_nm("-3-2", "X Size").unwrap(), -5_000_000);
        assert_eq!(parse_signed_microwave_length_nm("-1+4", "X Size").unwrap(), 3_000_000);
        assert_eq!(parse_signed_microwave_length_nm("-(3+2)", "X Size").unwrap(), -5_000_000);
        assert!(parse_signed_microwave_length_nm("3000 mm", "X Size").is_err());

        // Active mil and inch units for bare numbers and mixed expressions.
        assert_eq!(parse_microwave_length_nm_in("100", LengthUnit::Mil).unwrap(), 2_540_000);
        assert_eq!(parse_microwave_length_nm_in("100 + 1mm", LengthUnit::Mil).unwrap(), 3_540_000);
        assert_eq!(parse_microwave_length_nm_in("0.1", LengthUnit::In).unwrap(), 2_540_000);
        assert_eq!(
            parse_signed_microwave_length_nm_in("-100 + 1mm", "X Size", LengthUnit::Mil).unwrap(),
            -1_540_000
        );
        assert_eq!(
            parse_signed_microwave_length_nm_in("-0.1 + 1mm", "Y Size", LengthUnit::In).unwrap(),
            -1_540_000
        );
    }
}
