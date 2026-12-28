//! Schematic Setup dialog (`eeschema.EditorControl.schematicSetup`, `file.schematic_setup`).
//!
//! Edits the root project's `.kicad_pro` `schematic.drawing` and `schematic.connection_grid_size`
//! settings (General -> Formatting & Connection Grid from KiCad's `PANEL_SETUP_FORMATTING` /
//! `SCHEMATIC_SETTINGS` in `eeschema/schematic_settings.cpp`), preserving all other `.kicad_pro`
//! keys, honoring `eeschema.json` fallback defaults, applying the schema `0 -> 1` migration,
//! detecting conflicting external edits, and skipping no-op writes via `board_setup::change_project`.

use std::path::PathBuf;

use serde_json::{Map, Value as JsonValue, json};

use super::*;
use crate::editors::board_setup::{change_project, project_of};

pub(super) const JUNCTION_SIZE_LABELS: [&str; 6] = [
    "None", "Smallest", "Small", "Default", "Large", "Largest",
];

pub(super) const HOP_OVER_SIZE_LABELS: [&str; 6] = [
    "None", "Smallest", "Small", "Medium", "Large", "Largest",
];

/// Operating-point overlay voltage range choices (`panel_setup_formatting_base.cpp:324`).
/// Display label vs stored `.kicad_pro` value (`"Auto"` -> `"~V"`).
pub(super) const OPO_V_RANGES: [(&str, &str); 12] = [
    ("Auto", "~V"),
    ("fV", "fV"),
    ("pV", "pV"),
    ("nV", "nV"),
    ("uV", "uV"),
    ("mV", "mV"),
    ("V", "V"),
    ("KV", "KV"),
    ("MV", "MV"),
    ("GV", "GV"),
    ("TV", "TV"),
    ("PV", "PV"),
];

/// Operating-point overlay current range choices (`panel_setup_formatting_base.cpp:343`).
/// Display label vs stored `.kicad_pro` value (`"Auto"` -> `"~A"`).
pub(super) const OPO_I_RANGES: [(&str, &str); 12] = [
    ("Auto", "~A"),
    ("fA", "fA"),
    ("pA", "pA"),
    ("nA", "nA"),
    ("uA", "uA"),
    ("mA", "mA"),
    ("A", "A"),
    ("KA", "KA"),
    ("MA", "MA"),
    ("GA", "GA"),
    ("TA", "TA"),
    ("PA", "PA"),
];

/// KiCad 17.4 schematic formatting & connection-grid settings stored in `.kicad_pro`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SchematicSetup {
    pub default_text_size_mils: f64,
    pub default_line_thickness_mils: f64,
    pub pin_symbol_size_mils: f64,
    pub connection_grid_size_mils: f64,
    pub text_offset_ratio: f64,
    pub label_size_ratio: f64,
    pub overbar_offset_ratio: f64,
    pub dashed_line_dash_ratio: f64,
    pub dashed_line_gap_ratio: f64,
    pub junction_size_choice: usize,
    pub hop_over_size_choice: usize,
    pub show_dnp_markers: bool,
    pub intersheets_ref_show: bool,
    pub intersheets_ref_own_page: bool,
    pub intersheets_ref_short: bool,
    pub intersheets_ref_prefix: String,
    pub intersheets_ref_suffix: String,
    pub opo_v_precision: usize,
    pub opo_v_range: String,
    pub opo_i_precision: usize,
    pub opo_i_range: String,
}

impl Default for SchematicSetup {
    fn default() -> Self {
        // Matches KiCad 17.4 `SCHEMATIC_SETTINGS` (`eeschema/schematic_settings.cpp:62-175`,
        // `eeschema/default_values.h`, `include/font/font_metrics.h:59`).
        Self {
            default_text_size_mils: 50.0,
            default_line_thickness_mils: 6.0,
            pin_symbol_size_mils: 25.0,
            connection_grid_size_mils: 50.0,
            text_offset_ratio: 0.15,
            label_size_ratio: 0.375,
            overbar_offset_ratio: 1.23,
            dashed_line_dash_ratio: 12.0,
            dashed_line_gap_ratio: 3.0,
            junction_size_choice: 3,
            hop_over_size_choice: 2,
            show_dnp_markers: true,
            intersheets_ref_show: false,
            intersheets_ref_own_page: true,
            intersheets_ref_short: false,
            intersheets_ref_prefix: "[".to_owned(),
            intersheets_ref_suffix: "]".to_owned(),
            opo_v_precision: 3,
            opo_v_range: "~V".to_owned(),
            opo_i_precision: 3,
            opo_i_range: "~A".to_owned(),
        }
    }
}

impl SchematicSetup {
    /// Build fallback defaults from user's `eeschema.json` (`eeschema/schematic_settings.cpp:91-105`,
    /// `eeschema/eeschema_settings.cpp:361-428`), falling back to KiCad built-in defaults when
    /// the file or any key is absent.
    pub(super) fn from_user_defaults(eeschema_json: Option<&JsonValue>) -> Self {
        let mut out = Self::default();
        let Some(root) = eeschema_json.and_then(JsonValue::as_object) else {
            return out;
        };
        if let Some(drawing) = root.get("drawing").and_then(JsonValue::as_object) {
            if let Some(v) = drawing
                .get("default_line_thickness")
                .and_then(JsonValue::as_f64)
                .filter(|v| v.is_finite() && (5.0..=1000.0).contains(v))
            {
                out.default_line_thickness_mils = v;
            }
            if let Some(v) = drawing
                .get("default_text_size")
                .and_then(JsonValue::as_f64)
                .filter(|v| v.is_finite() && (5.0..=1000.0).contains(v))
            {
                out.default_text_size_mils = v;
            }
            if let Some(v) = drawing
                .get("pin_symbol_size")
                .and_then(JsonValue::as_f64)
                .filter(|v| v.is_finite() && (0.0..=1000.0).contains(v))
            {
                out.pin_symbol_size_mils = v;
            }
            if let Some(v) = drawing
                .get("junction_size_choice")
                .and_then(JsonValue::as_u64)
            {
                out.junction_size_choice = (v as usize).min(5);
            }
            if let Some(v) = drawing
                .get("hop_over_size_choice")
                .and_then(JsonValue::as_u64)
            {
                out.hop_over_size_choice = (v as usize).min(5);
            }
        }
        // `eeschema_settings.cpp:409-416`: intersheet flags live under `find_replace.*`.
        if let Some(fr) = root.get("find_replace").and_then(JsonValue::as_object) {
            if let Some(v) = fr
                .get("intersheets_ref_show")
                .and_then(JsonValue::as_bool)
            {
                out.intersheets_ref_show = v;
            }
            if let Some(v) = fr
                .get("intersheets_ref_own_page")
                .and_then(JsonValue::as_bool)
            {
                out.intersheets_ref_own_page = v;
            }
            if let Some(v) = fr
                .get("intersheets_ref_short")
                .and_then(JsonValue::as_bool)
            {
                out.intersheets_ref_short = v;
            }
        }
        // `eeschema_settings.cpp:418-422`: intersheet prefix/suffix live under `remote_symbols.*`.
        if let Some(rs) = root.get("remote_symbols").and_then(JsonValue::as_object) {
            if let Some(v) = rs
                .get("intersheets_ref_prefix")
                .and_then(JsonValue::as_str)
            {
                out.intersheets_ref_prefix = v.to_owned();
            }
            if let Some(v) = rs
                .get("intersheets_ref_suffix")
                .and_then(JsonValue::as_str)
            {
                out.intersheets_ref_suffix = v.to_owned();
            }
        }
        out
    }
}

fn load_user_eeschema_defaults() -> SchematicSetup {
    let parsed = crate::engine::kicad_settings()
        .and_then(|dir| std::fs::read(dir.join("eeschema.json")).ok())
        .and_then(|bytes| crate::engine::jsonc::parse(&bytes).ok());
    SchematicSetup::from_user_defaults(parsed.as_ref())
}

#[derive(Clone, Debug, Default)]
pub(super) struct SchematicSetupForm {
    pub root: PathBuf,
    pub defaults: SchematicSetup,
    pub initial: SchematicSetup,
    pub written: bool,
}

fn round6(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

fn same_f64(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn fmt_clean(v: f64) -> String {
    let r = round6(v);
    let r = if r == 0.0 { 0.0 } else { r };
    format!("{r}")
}

pub(super) fn fmt_mils(mils: f64) -> String {
    format!("{} mil", fmt_clean(mils))
}

pub(super) fn fmt_percent(ratio: f64) -> String {
    format!("{}%", fmt_clean(ratio * 100.0))
}

/// Parse a length in mils (KiCad's `PANEL_SETUP_FORMATTING` uses `EDA_UNITS::MILS`).
/// Bare numbers are interpreted as mils; explicit units (`mil`, `mm`, `in`, `um`) are parsed
/// through `crate::engine::length` and converted to mils.
pub(super) fn parse_mils_value_or_unchanged(
    raw: &str,
    label: &str,
    min_mils: f64,
    max_mils: f64,
    initial: Option<f64>,
) -> Result<f64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} cannot be empty."));
    }
    let mils = if let Ok(bare) = trimmed.parse::<f64>() {
        bare
    } else {
        let mm = crate::engine::length(trimmed)
            .map_err(|_| format!("{label} must be a valid length (e.g. 50 mil, 1.27 mm)."))?;
        mm / 0.0254
    };
    if !mils.is_finite() {
        return Err(format!("{label} must be finite."));
    }
    let mils = round6(mils);
    if initial.is_some_and(|orig| same_f64(mils, round6(orig))) {
        return Ok(initial.unwrap());
    }
    if mils < min_mils || mils > max_mils {
        return Err(format!(
            "{label} must be between {} and {} mil.",
            fmt_clean(min_mils),
            fmt_clean(max_mils)
        ));
    }
    Ok(mils)
}

#[cfg(test)]
pub(super) fn parse_mils_value(
    raw: &str,
    label: &str,
    min_mils: f64,
    max_mils: f64,
) -> Result<f64, String> {
    parse_mils_value_or_unchanged(raw, label, min_mils, max_mils, None)
}

/// Parse a percentage field (e.g. `"15%"` or `"15"`) into a ratio (`0.15`), validating `min..=max`
/// unless the value matches `initial` unchanged.
pub(super) fn parse_percent_ratio_or_unchanged(
    raw: &str,
    label: &str,
    min_ratio: f64,
    max_ratio: f64,
    initial: Option<f64>,
) -> Result<f64, String> {
    let trimmed = raw.trim();
    let num_str = trimmed.strip_suffix('%').unwrap_or(trimmed).trim();
    if num_str.is_empty() {
        return Err(format!("{label} cannot be empty."));
    }
    let pct = num_str
        .parse::<f64>()
        .map_err(|_| format!("{label} must be a percentage (e.g. 15%)."))?;
    if !pct.is_finite() {
        return Err(format!("{label} must be finite."));
    }
    let ratio = round6(pct / 100.0);
    if initial.is_some_and(|orig| same_f64(ratio, round6(orig))) {
        return Ok(initial.unwrap());
    }
    if ratio < min_ratio || ratio > max_ratio {
        return Err(format!(
            "{label} must be between {}% and {}%.",
            fmt_clean(min_ratio * 100.0),
            fmt_clean(max_ratio * 100.0)
        ));
    }
    Ok(ratio)
}

#[cfg(test)]
pub(super) fn parse_percent_ratio(
    raw: &str,
    label: &str,
    min_ratio: f64,
    max_ratio: f64,
) -> Result<f64, String> {
    parse_percent_ratio_or_unchanged(raw, label, min_ratio, max_ratio, None)
}

/// Parse a positive unscaled ratio (e.g. dashed line dash/gap ratio), allowing an untouched
/// legacy `initial` value through unchanged.
pub(super) fn parse_positive_ratio_or_unchanged(
    raw: &str,
    label: &str,
    initial: Option<f64>,
) -> Result<f64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} cannot be empty."));
    }
    let v = trimmed
        .parse::<f64>()
        .map_err(|_| format!("{label} must be a positive number."))?;
    if !v.is_finite() {
        return Err(format!("{label} must be finite."));
    }
    let v = round6(v);
    if initial.is_some_and(|orig| same_f64(v, round6(orig))) {
        return Ok(initial.unwrap());
    }
    if v <= 0.0 || v > 1000.0 {
        return Err(format!("{label} must be greater than 0 and at most 1000."));
    }
    Ok(v)
}

#[cfg(test)]
pub(super) fn parse_positive_ratio(raw: &str, label: &str) -> Result<f64, String> {
    parse_positive_ratio_or_unchanged(raw, label, None)
}

/// Parse an integer precision in `1..=10` (matching `m_vPrecisionCtrl` / `m_iPrecisionCtrl`).
pub(super) fn parse_opo_precision(raw: &str, label: &str) -> Result<usize, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} cannot be empty."));
    }
    let n = trimmed
        .parse::<usize>()
        .map_err(|_| format!("{label} must be an integer from 1 to 10."))?;
    if !(1..=10).contains(&n) {
        return Err(format!("{label} must be between 1 and 10."));
    }
    Ok(n)
}

fn is_schema_v0(project: &JsonValue) -> bool {
    project
        .get("schematic")
        .and_then(|s| s.get("meta"))
        .and_then(|m| m.get("version"))
        .and_then(JsonValue::as_i64)
        == Some(0)
}

pub(super) fn read_schematic_setup_with_defaults(
    project: &JsonValue,
    def: &SchematicSetup,
) -> SchematicSetup {
    let sch = project.get("schematic").and_then(JsonValue::as_object);
    let drawing = sch
        .and_then(|s| s.get("drawing"))
        .and_then(JsonValue::as_object);

    let f_sch = |k: &str, d: f64| {
        sch.and_then(|s| s.get(k))
            .and_then(JsonValue::as_f64)
            .filter(|v| v.is_finite())
            .unwrap_or(d)
    };
    let f_draw = |k: &str, d: f64| {
        drawing
            .and_then(|s| s.get(k))
            .and_then(JsonValue::as_f64)
            .filter(|v| v.is_finite())
            .unwrap_or(d)
    };
    let u_draw = |k: &str, d: usize, min: usize, max: usize| {
        drawing
            .and_then(|s| s.get(k))
            .and_then(JsonValue::as_u64)
            .map(|v| (v as usize).clamp(min, max))
            .unwrap_or(d)
    };
    let b_draw = |k: &str, d: bool| {
        drawing
            .and_then(|s| s.get(k))
            .and_then(JsonValue::as_bool)
            .unwrap_or(d)
    };
    let s_draw = |k: &str, d: &str| {
        drawing
            .and_then(|s| s.get(k))
            .and_then(JsonValue::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| d.to_owned())
    };

    let text_offset_ratio = f_draw("text_offset_ratio", def.text_offset_ratio);
    // Honor KiCad schema 0 -> 1 migration (`eeschema/schematic_settings.cpp:322-331`,
    // `common/settings/nested_settings.cpp:79-97`): when `schematic.meta.version == 0` and
    // `drawing.text_offset_ratio` is present, `label_size_ratio` takes `text_offset_ratio`.
    let raw_tor = drawing
        .and_then(|s| s.get("text_offset_ratio"))
        .and_then(JsonValue::as_f64)
        .filter(|v| v.is_finite());
    let label_size_ratio = if is_schema_v0(project)
        && let Some(tor) = raw_tor
    {
        tor
    } else {
        f_draw("label_size_ratio", def.label_size_ratio)
    };

    SchematicSetup {
        default_text_size_mils: f_draw("default_text_size", def.default_text_size_mils),
        default_line_thickness_mils: f_draw(
            "default_line_thickness",
            def.default_line_thickness_mils,
        ),
        pin_symbol_size_mils: f_draw("pin_symbol_size", def.pin_symbol_size_mils),
        connection_grid_size_mils: f_sch("connection_grid_size", def.connection_grid_size_mils),
        text_offset_ratio,
        label_size_ratio,
        overbar_offset_ratio: f_draw("overbar_offset_ratio", def.overbar_offset_ratio),
        dashed_line_dash_ratio: f_draw(
            "dashed_lines_dash_length_ratio",
            def.dashed_line_dash_ratio,
        ),
        dashed_line_gap_ratio: f_draw("dashed_lines_gap_length_ratio", def.dashed_line_gap_ratio),
        junction_size_choice: u_draw("junction_size_choice", def.junction_size_choice, 0, 5),
        hop_over_size_choice: u_draw("hop_over_size_choice", def.hop_over_size_choice, 0, 5),
        show_dnp_markers: b_draw("show_dnp_markers", def.show_dnp_markers),
        intersheets_ref_show: b_draw("intersheets_ref_show", def.intersheets_ref_show),
        intersheets_ref_own_page: b_draw(
            "intersheets_ref_own_page",
            def.intersheets_ref_own_page,
        ),
        intersheets_ref_short: b_draw("intersheets_ref_short", def.intersheets_ref_short),
        intersheets_ref_prefix: s_draw("intersheets_ref_prefix", &def.intersheets_ref_prefix),
        intersheets_ref_suffix: s_draw("intersheets_ref_suffix", &def.intersheets_ref_suffix),
        opo_v_precision: u_draw(
            "operating_point_overlay_v_precision",
            def.opo_v_precision,
            1,
            10,
        ),
        opo_v_range: s_draw("operating_point_overlay_v_range", &def.opo_v_range),
        opo_i_precision: u_draw(
            "operating_point_overlay_i_precision",
            def.opo_i_precision,
            1,
            10,
        ),
        opo_i_range: s_draw("operating_point_overlay_i_range", &def.opo_i_range),
    }
}

#[cfg(test)]
pub(super) fn read_schematic_setup(project: &JsonValue) -> SchematicSetup {
    read_schematic_setup_with_defaults(project, &SchematicSetup::default())
}

const CONFLICT_ERR: &str =
    "Project file was modified externally while Schematic Setup was open; close and reopen it.";

/// Write only changed fields from `before -> after` into `project["schematic"]` /
/// `project["schematic"]["drawing"]`, preserving every other key in `.kicad_pro`.
///
/// - Checks each edited field against `read_schematic_setup_with_defaults(project, defaults)` so
///   conflicting external edits to the same key are refused while non-conflicting external edits
///   to other keys survive.
/// - When updating a schema-v0 project (`schematic.meta.version == 0`), bumps `meta.version` to
///   `1` (and persists the migrated `label_size_ratio` if needed) so KiCad will not overwrite a
///   distinct `label_size_ratio` on reopen.
///
/// Returns the count of updated settings.
pub(super) fn write_schematic_setup_checked(
    project: &mut JsonValue,
    defaults: &SchematicSetup,
    before: &SchematicSetup,
    after: &SchematicSetup,
) -> Result<usize, String> {
    if !project.is_object() {
        return Err("Project file root is not a JSON object.".to_owned());
    }
    if let Some(sch) = project.get("schematic")
        && !sch.is_object()
    {
        return Err("Project file 'schematic' entry is not a JSON object.".to_owned());
    }
    if let Some(draw) = project.get("schematic").and_then(|s| s.get("drawing"))
        && !draw.is_object()
    {
        return Err("Project file 'schematic.drawing' entry is not a JSON object.".to_owned());
    }

    let current = read_schematic_setup_with_defaults(project, defaults);
    let was_v0 = is_schema_v0(project);
    let v0_tor = project
        .get("schematic")
        .and_then(|s| s.get("drawing"))
        .and_then(|d| d.get("text_offset_ratio"))
        .and_then(JsonValue::as_f64)
        .filter(|v| v.is_finite());

    let mut sch_updates: Vec<(&str, JsonValue)> = Vec::new();
    let mut draw_updates: Vec<(&str, JsonValue)> = Vec::new();

    macro_rules! check_f64 {
        ($target:expr, $key:expr, $field:ident) => {
            if !same_f64(before.$field, after.$field) {
                if !same_f64(current.$field, before.$field) && !same_f64(current.$field, after.$field) {
                    return Err(CONFLICT_ERR.to_owned());
                }
                $target.push(($key, json!(after.$field)));
            }
        };
    }
    macro_rules! check_eq {
        ($target:expr, $key:expr, $field:ident) => {
            if before.$field != after.$field {
                if current.$field != before.$field && current.$field != after.$field {
                    return Err(CONFLICT_ERR.to_owned());
                }
                $target.push(($key, json!(after.$field)));
            }
        };
    }

    check_f64!(sch_updates, "connection_grid_size", connection_grid_size_mils);
    check_f64!(draw_updates, "default_text_size", default_text_size_mils);
    check_f64!(
        draw_updates,
        "default_line_thickness",
        default_line_thickness_mils
    );
    check_f64!(draw_updates, "pin_symbol_size", pin_symbol_size_mils);
    check_f64!(draw_updates, "text_offset_ratio", text_offset_ratio);
    check_f64!(draw_updates, "label_size_ratio", label_size_ratio);
    check_f64!(draw_updates, "overbar_offset_ratio", overbar_offset_ratio);
    check_f64!(
        draw_updates,
        "dashed_lines_dash_length_ratio",
        dashed_line_dash_ratio
    );
    check_f64!(
        draw_updates,
        "dashed_lines_gap_length_ratio",
        dashed_line_gap_ratio
    );
    check_eq!(draw_updates, "junction_size_choice", junction_size_choice);
    check_eq!(draw_updates, "hop_over_size_choice", hop_over_size_choice);
    check_eq!(draw_updates, "show_dnp_markers", show_dnp_markers);
    check_eq!(draw_updates, "intersheets_ref_show", intersheets_ref_show);
    check_eq!(
        draw_updates,
        "intersheets_ref_own_page",
        intersheets_ref_own_page
    );
    check_eq!(draw_updates, "intersheets_ref_short", intersheets_ref_short);
    check_eq!(
        draw_updates,
        "intersheets_ref_prefix",
        intersheets_ref_prefix
    );
    check_eq!(
        draw_updates,
        "intersheets_ref_suffix",
        intersheets_ref_suffix
    );
    check_eq!(
        draw_updates,
        "operating_point_overlay_v_precision",
        opo_v_precision
    );
    check_eq!(draw_updates, "operating_point_overlay_v_range", opo_v_range);
    check_eq!(
        draw_updates,
        "operating_point_overlay_i_precision",
        opo_i_precision
    );
    check_eq!(draw_updates, "operating_point_overlay_i_range", opo_i_range);

    if sch_updates.is_empty() && draw_updates.is_empty() {
        return Ok(0);
    }

    let updated = sch_updates.len() + draw_updates.len();

    let root = project
        .as_object_mut()
        .ok_or_else(|| "Project file root is not a JSON object.".to_owned())?;
    let sch_obj = root
        .entry("schematic")
        .or_insert_with(|| JsonValue::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "Project file 'schematic' entry is not a JSON object.".to_owned())?;

    for (k, v) in sch_updates {
        sch_obj.insert(k.to_owned(), v);
    }

    let label_ratio_written = draw_updates.iter().any(|(k, _)| *k == "label_size_ratio");
    if !draw_updates.is_empty() || (was_v0 && v0_tor.is_some()) {
        let draw_obj = sch_obj
            .entry("drawing")
            .or_insert_with(|| JsonValue::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| {
                "Project file 'schematic.drawing' entry is not a JSON object.".to_owned()
            })?;
        // Complete v0 -> v1 migration on a real update so KiCad won't overwrite label_size_ratio
        // on reopen (`schematic_settings.cpp:322-331`).
        if was_v0
            && !label_ratio_written
            && let Some(tor) = v0_tor
        {
            draw_obj.insert("label_size_ratio".to_owned(), json!(tor));
        }
        for (k, v) in draw_updates {
            draw_obj.insert(k.to_owned(), v);
        }
    }

    if was_v0 {
        let meta_obj = sch_obj
            .entry("meta")
            .or_insert_with(|| JsonValue::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| "Project file 'schematic.meta' entry is not a JSON object.".to_owned())?;
        meta_obj.insert("version".to_owned(), json!(1));
    }

    Ok(updated)
}

fn opo_range_index(ranges: &[(&str, &str)], stored: &str) -> usize {
    ranges
        .iter()
        .position(|(_, s)| *s == stored)
        .unwrap_or(0)
}

impl Form {
    pub(super) fn lay_out_schematic_setup(
        &mut self,
        root: PathBuf,
        defaults: SchematicSetup,
        setup: SchematicSetup,
    ) {
        self.schematic_setup = SchematicSetupForm {
            root,
            defaults,
            initial: setup.clone(),
            written: false,
        };
        self.fields = vec![
            Field::new(
                "Default text size",
                Value::Text(TextBox::line(fmt_mils(setup.default_text_size_mils))),
            ),
            Field::new(
                "Default line thickness",
                Value::Text(TextBox::line(fmt_mils(setup.default_line_thickness_mils))),
            ),
            Field::new(
                "Pin symbol size",
                Value::Text(TextBox::line(fmt_mils(setup.pin_symbol_size_mils))),
            ),
            Field::new(
                "Connection grid size",
                Value::Text(TextBox::line(fmt_mils(setup.connection_grid_size_mils))),
            ),
            Field::new(
                "Text offset ratio",
                Value::Text(TextBox::line(fmt_percent(setup.text_offset_ratio))),
            ),
            Field::new(
                "Label size ratio",
                Value::Text(TextBox::line(fmt_percent(setup.label_size_ratio))),
            ),
            Field::new(
                "Overbar height",
                Value::Text(TextBox::line(fmt_percent(setup.overbar_offset_ratio))),
            ),
            Field::new(
                "Dashed line dash ratio",
                Value::Text(TextBox::line(fmt_clean(setup.dashed_line_dash_ratio))),
            ),
            Field::new(
                "Dashed line gap ratio",
                Value::Text(TextBox::line(fmt_clean(setup.dashed_line_gap_ratio))),
            ),
            Field::new(
                "Junction dot size",
                Value::One(
                    JUNCTION_SIZE_LABELS.iter().map(|s| (*s).to_owned()).collect(),
                    setup.junction_size_choice.min(5),
                ),
            ),
            Field::new(
                "Wire hop-over size",
                Value::One(
                    HOP_OVER_SIZE_LABELS.iter().map(|s| (*s).to_owned()).collect(),
                    setup.hop_over_size_choice.min(5),
                ),
            ),
            Field::new("Show DNP markers", Value::Tick(setup.show_dnp_markers)),
            Field::new(
                "Show inter-sheet references",
                Value::Tick(setup.intersheets_ref_show),
            ),
            Field::new(
                "Include own sheet in references",
                Value::Tick(setup.intersheets_ref_own_page),
            ),
            Field::new(
                "Abbreviate inter-sheet references",
                Value::Tick(setup.intersheets_ref_short),
            ),
            Field::new(
                "Inter-sheet reference prefix",
                Value::Text(TextBox::line(setup.intersheets_ref_prefix)),
            ),
            Field::new(
                "Inter-sheet reference suffix",
                Value::Text(TextBox::line(setup.intersheets_ref_suffix)),
            ),
            Field::new(
                "OP voltage digits (1-10)",
                Value::Text(TextBox::line(setup.opo_v_precision.to_string())),
            ),
            Field::new(
                "OP voltage range",
                Value::One(
                    OPO_V_RANGES.iter().map(|(l, _)| (*l).to_owned()).collect(),
                    opo_range_index(&OPO_V_RANGES, &setup.opo_v_range),
                ),
            ),
            Field::new(
                "OP current digits (1-10)",
                Value::Text(TextBox::line(setup.opo_i_precision.to_string())),
            ),
            Field::new(
                "OP current range",
                Value::One(
                    OPO_I_RANGES.iter().map(|(l, _)| (*l).to_owned()).collect(),
                    opo_range_index(&OPO_I_RANGES, &setup.opo_i_range),
                ),
            ),
        ];
        self.active = 0;
    }

    pub(super) fn read_schematic_setup_form(&self) -> Result<SchematicSetup, String> {
        let text_at = |i: usize| {
            self.fields
                .get(i)
                .and_then(|f| match &f.value {
                    Value::Text(tb) => Some(tb.text.as_str()),
                    _ => None,
                })
                .unwrap_or("")
        };
        let one_at = |i: usize, def: usize, max: usize| {
            self.fields
                .get(i)
                .and_then(|f| match &f.value {
                    Value::One(_, idx) => Some(*idx),
                    _ => None,
                })
                .unwrap_or(def)
                .min(max)
        };

        let v_range_idx = one_at(18, 0, OPO_V_RANGES.len() - 1);
        let i_range_idx = one_at(20, 0, OPO_I_RANGES.len() - 1);

        let init = &self.schematic_setup.initial;
        Ok(SchematicSetup {
            default_text_size_mils: parse_mils_value_or_unchanged(
                text_at(0),
                "Default text size",
                5.0,
                1000.0,
                Some(init.default_text_size_mils),
            )?,
            default_line_thickness_mils: parse_mils_value_or_unchanged(
                text_at(1),
                "Default line thickness",
                5.0,
                1000.0,
                Some(init.default_line_thickness_mils),
            )?,
            pin_symbol_size_mils: parse_mils_value_or_unchanged(
                text_at(2),
                "Pin symbol size",
                0.0,
                1000.0,
                Some(init.pin_symbol_size_mils),
            )?,
            connection_grid_size_mils: parse_mils_value_or_unchanged(
                text_at(3),
                "Connection grid size",
                25.0,
                10000.0,
                Some(init.connection_grid_size_mils),
            )?,
            text_offset_ratio: parse_percent_ratio_or_unchanged(
                text_at(4),
                "Text offset ratio",
                0.0,
                2.0,
                Some(init.text_offset_ratio),
            )?,
            label_size_ratio: parse_percent_ratio_or_unchanged(
                text_at(5),
                "Label size ratio",
                0.0,
                2.0,
                Some(init.label_size_ratio),
            )?,
            overbar_offset_ratio: parse_percent_ratio_or_unchanged(
                text_at(6),
                "Overbar height",
                0.0,
                10.0,
                Some(init.overbar_offset_ratio),
            )?,
            dashed_line_dash_ratio: parse_positive_ratio_or_unchanged(
                text_at(7),
                "Dashed line dash ratio",
                Some(init.dashed_line_dash_ratio),
            )?,
            dashed_line_gap_ratio: parse_positive_ratio_or_unchanged(
                text_at(8),
                "Dashed line gap ratio",
                Some(init.dashed_line_gap_ratio),
            )?,
            junction_size_choice: one_at(9, 3, 5),
            hop_over_size_choice: one_at(10, 2, 5),
            show_dnp_markers: self.is("Show DNP markers"),
            intersheets_ref_show: self.is("Show inter-sheet references"),
            intersheets_ref_own_page: self.is("Include own sheet in references"),
            intersheets_ref_short: self.is("Abbreviate inter-sheet references"),
            intersheets_ref_prefix: text_at(15).to_owned(),
            intersheets_ref_suffix: text_at(16).to_owned(),
            opo_v_precision: parse_opo_precision(text_at(17), "OP voltage digits")?,
            opo_v_range: if v_range_idx == opo_range_index(&OPO_V_RANGES, &init.opo_v_range) {
                init.opo_v_range.clone()
            } else {
                OPO_V_RANGES[v_range_idx].1.to_owned()
            },
            opo_i_precision: parse_opo_precision(text_at(19), "OP current digits")?,
            opo_i_range: if i_range_idx == opo_range_index(&OPO_I_RANGES, &init.opo_i_range) {
                init.opo_i_range.clone()
            } else {
                OPO_I_RANGES[i_range_idx].1.to_owned()
            },
        })
    }

    pub(super) fn schematic_setup_said(&self) -> Result<String, String> {
        let s = self.read_schematic_setup_form()?;
        Ok(format!(
            "Text {}, line {}, grid {}, junction {}",
            fmt_mils(s.default_text_size_mils),
            fmt_mils(s.default_line_thickness_mils),
            fmt_mils(s.connection_grid_size_mils),
            JUNCTION_SIZE_LABELS[s.junction_size_choice],
        ))
    }
}

impl KicadBloodPane {
    pub(in super::super) fn open_schematic_setup(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Schematic Setup is only available in the Schematic Editor.".into());
        }
        let (doc_path, revision) = {
            let sheet = self.sheet()?;
            if sheet.tools.busy() {
                return Err("Finish or cancel the active tool before opening Schematic Setup.".into());
            }
            (sheet.doc.path().to_owned(), sheet.doc.revision())
        };
        let root = self
            .hierarchy
            .tree
            .as_ref()
            .map(|t| t.root_file.clone())
            .unwrap_or_else(|| doc_path.clone());
        let project = project_of(&root)?;
        let defaults = load_user_eeschema_defaults();
        let setup = read_schematic_setup_with_defaults(&project, &defaults);
        let mut form = Form::new(Kind::SchematicSetup, doc_path, revision);
        form.lay_out_schematic_setup(root, defaults, setup);
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_schematic_setup(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let edited = form.read_schematic_setup_form()?;
        let data = form.schematic_setup.clone();
        let path = form.path.clone();
        if self.sheet()?.doc.path() != path {
            return Err("Another sheet is open now. Close this and open it again.".into());
        }

        let _turn = crate::engine::person_turn();
        let mut updated = 0usize;
        change_project(&data.root, |project| {
            updated = write_schematic_setup_checked(
                project,
                &data.defaults,
                &data.initial,
                &edited,
            )?;
            Ok(())
        })?;

        if let Some(form) = self.bulk.as_mut() {
            form.schematic_setup.written = updated > 0;
        }
        if updated == 0 {
            self.message = Some("Schematic setup unchanged.".into());
        } else {
            self.message = Some(format!(
                "Schematic setup saved ({} setting{} updated in {}).",
                updated,
                if updated == 1 { "" } else { "s" },
                data.root
                    .with_extension("kicad_pro")
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(".kicad_pro"),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn schematic_setup_read_write_round_trip_and_preserves_other_keys() {
        let mut project = json!({
            "board": { "design_settings": { "rules": { "min_track_width": 0.2 } } },
            "schematic": {
                "connection_grid_size": 50.0,
                "drawing": {
                    "default_line_thickness": 6.0,
                    "default_text_size": 50.0,
                    "field_names": ["MPN"],
                    "junction_size_choice": 3
                },
                "meta": { "version": 1 },
                "subpart_first_id": 65
            }
        });
        let defaults = SchematicSetup::default();

        let before = read_schematic_setup(&project);
        assert_eq!(before.default_text_size_mils, 50.0);
        assert_eq!(before.default_line_thickness_mils, 6.0);
        assert_eq!(before.pin_symbol_size_mils, 25.0);
        assert_eq!(before.hop_over_size_choice, 2);
        assert_eq!(before.intersheets_ref_prefix, "[");
        assert_eq!(before.intersheets_ref_suffix, "]");
        assert_eq!(before.opo_v_precision, 3);
        assert_eq!(before.opo_v_range, "~V");
        assert_eq!(before.opo_i_precision, 3);
        assert_eq!(before.opo_i_range, "~A");

        // No-op write touches nothing.
        assert_eq!(
            write_schematic_setup_checked(&mut project, &defaults, &before, &before).unwrap(),
            0
        );
        assert!(project["schematic"]["drawing"].get("hop_over_size_choice").is_none());

        // Edit a few fields (including OPO) and verify only those change while unrelated keys stay intact.
        let mut after = before.clone();
        after.default_text_size_mils = 60.0;
        after.connection_grid_size_mils = 25.0;
        after.junction_size_choice = 4;
        after.intersheets_ref_show = true;
        after.intersheets_ref_prefix = "(".to_owned();
        after.intersheets_ref_suffix = ")".to_owned();
        after.opo_v_precision = 4;
        after.opo_v_range = "mV".to_owned();
        after.opo_i_precision = 2;
        after.opo_i_range = "uA".to_owned();

        let count =
            write_schematic_setup_checked(&mut project, &defaults, &before, &after).unwrap();
        assert_eq!(count, 10);
        assert_eq!(project["schematic"]["connection_grid_size"], json!(25.0));
        assert_eq!(project["schematic"]["drawing"]["default_text_size"], json!(60.0));
        assert_eq!(project["schematic"]["drawing"]["junction_size_choice"], json!(4));
        assert_eq!(project["schematic"]["drawing"]["intersheets_ref_show"], json!(true));
        assert_eq!(project["schematic"]["drawing"]["intersheets_ref_prefix"], json!("("));
        assert_eq!(project["schematic"]["drawing"]["intersheets_ref_suffix"], json!(")"));
        assert_eq!(
            project["schematic"]["drawing"]["operating_point_overlay_v_precision"],
            json!(4)
        );
        assert_eq!(
            project["schematic"]["drawing"]["operating_point_overlay_v_range"],
            json!("mV")
        );
        assert_eq!(
            project["schematic"]["drawing"]["operating_point_overlay_i_precision"],
            json!(2)
        );
        assert_eq!(
            project["schematic"]["drawing"]["operating_point_overlay_i_range"],
            json!("uA")
        );
        // Unrelated keys preserved:
        assert_eq!(project["board"]["design_settings"]["rules"]["min_track_width"], json!(0.2));
        assert_eq!(project["schematic"]["drawing"]["field_names"], json!(["MPN"]));
        assert_eq!(project["schematic"]["subpart_first_id"], json!(65));

        // Round-trip read matches edited struct.
        let reread = read_schematic_setup(&project);
        assert_eq!(reread, after);
    }

    #[test]
    fn schematic_setup_external_edit_preservation_and_conflict_detection() {
        let defaults = SchematicSetup::default();
        let mut project = json!({
            "schematic": {
                "connection_grid_size": 50.0,
                "drawing": { "default_text_size": 50.0 },
                "meta": { "version": 1 }
            }
        });
        let before = read_schematic_setup_with_defaults(&project, &defaults);

        // External save changes connection_grid_size to 100 while user only edits text size to 60.
        project["schematic"]["connection_grid_size"] = json!(100.0);
        let mut after = before.clone();
        after.default_text_size_mils = 60.0;
        let count =
            write_schematic_setup_checked(&mut project, &defaults, &before, &after).unwrap();
        assert_eq!(count, 1);
        assert_eq!(project["schematic"]["connection_grid_size"], json!(100.0));
        assert_eq!(project["schematic"]["drawing"]["default_text_size"], json!(60.0));

        // Conflicting external edit on the SAME field (text size changed externally to 80 while
        // user changed it from 50 -> 60) is refused without modifying the project.
        let mut conflict_proj = json!({
            "schematic": {
                "connection_grid_size": 50.0,
                "drawing": { "default_text_size": 80.0 },
                "meta": { "version": 1 }
            }
        });
        let err = write_schematic_setup_checked(&mut conflict_proj, &defaults, &before, &after)
            .unwrap_err();
        assert!(err.contains("modified externally"), "unexpected error: {err}");
        assert_eq!(conflict_proj["schematic"]["drawing"]["default_text_size"], json!(80.0));
    }

    #[test]
    fn schematic_setup_schema_v0_migration_and_user_defaults() {
        // Schema v0: label_size_ratio migrates from text_offset_ratio on load (`0.2`), and
        // writing a distinct label_size_ratio bumps meta.version to 1 so KiCad won't overwrite it.
        let defaults = SchematicSetup::default();
        let mut v0 = json!({
            "schematic": {
                "drawing": { "text_offset_ratio": 0.2 },
                "meta": { "version": 0 }
            }
        });
        let loaded = read_schematic_setup_with_defaults(&v0, &defaults);
        assert_eq!(loaded.text_offset_ratio, 0.2);
        assert_eq!(loaded.label_size_ratio, 0.2);

        let mut edited = loaded.clone();
        edited.label_size_ratio = 0.4;
        let count =
            write_schematic_setup_checked(&mut v0, &defaults, &loaded, &edited).unwrap();
        assert_eq!(count, 1);
        assert_eq!(v0["schematic"]["meta"]["version"], json!(1));
        assert_eq!(v0["schematic"]["drawing"]["label_size_ratio"], json!(0.4));
        assert_eq!(read_schematic_setup_with_defaults(&v0, &defaults).label_size_ratio, 0.4);

        // User eeschema.json defaults apply to missing keys (including `find_replace.*` and
        // `remote_symbols.*` per `eeschema_settings.cpp:409-422` and `hop_over_size_choice: 0`),
        // and untouched keys aren't stamped into `.kicad_pro`.
        let eeschema_cfg = json!({
            "drawing": {
                "default_text_size": 75.0,
                "default_line_thickness": 10.0,
                "junction_size_choice": 4,
                "hop_over_size_choice": 0
            },
            "find_replace": {
                "intersheets_ref_show": true,
                "intersheets_ref_own_page": false,
                "intersheets_ref_short": true
            },
            "remote_symbols": {
                "intersheets_ref_prefix": "<",
                "intersheets_ref_suffix": ">"
            }
        });
        let user_defaults = SchematicSetup::from_user_defaults(Some(&eeschema_cfg));
        assert_eq!(user_defaults.default_text_size_mils, 75.0);
        assert_eq!(user_defaults.default_line_thickness_mils, 10.0);
        assert_eq!(user_defaults.junction_size_choice, 4);
        assert_eq!(user_defaults.hop_over_size_choice, 0);
        assert!(user_defaults.intersheets_ref_show);
        assert!(!user_defaults.intersheets_ref_own_page);
        assert!(user_defaults.intersheets_ref_short);
        assert_eq!(user_defaults.intersheets_ref_prefix, "<");
        assert_eq!(user_defaults.intersheets_ref_suffix, ">");

        let mut empty_pro = json!({});
        let loaded_empty = read_schematic_setup_with_defaults(&empty_pro, &user_defaults);
        assert_eq!(loaded_empty.default_text_size_mils, 75.0);
        assert_eq!(loaded_empty.hop_over_size_choice, 0);
        // No-op does not write user defaults into `.kicad_pro`.
        assert_eq!(
            write_schematic_setup_checked(&mut empty_pro, &user_defaults, &loaded_empty, &loaded_empty)
                .unwrap(),
            0
        );
        assert_eq!(empty_pro, json!({}));

        // Picking "Small" (2) when eeschema.json default is 0 writes hop_over_size_choice: 2.
        let mut pick_small = loaded_empty.clone();
        pick_small.hop_over_size_choice = 2;
        assert_eq!(
            write_schematic_setup_checked(&mut empty_pro, &user_defaults, &loaded_empty, &pick_small)
                .unwrap(),
            1
        );
        assert_eq!(empty_pro["schematic"]["drawing"]["hop_over_size_choice"], json!(2));

        // Untouched out-of-range legacy value (e.g. 4 mil line thickness) and unknown OPO range
        // (e.g. "weird") do not block editing another field and stay intact on Apply, while
        // editing the out-of-range field to another out-of-range value (3 mil) is still refused.
        let mut legacy_proj = json!({
            "schematic": {
                "drawing": {
                    "default_line_thickness": 4.0,
                    "operating_point_overlay_v_range": "weird"
                },
                "meta": { "version": 1 }
            }
        });
        let legacy = read_schematic_setup_with_defaults(&legacy_proj, &defaults);
        let mut legacy_form = Form::new(Kind::SchematicSetup, PathBuf::from("a.kicad_sch"), 0);
        legacy_form.lay_out_schematic_setup(
            PathBuf::from("a.kicad_sch"),
            defaults.clone(),
            legacy.clone(),
        );
        if let Value::Text(tb) = &mut legacy_form.fields[0].value {
            tb.text = "60 mil".to_owned();
        }
        let parsed_legacy = legacy_form.read_schematic_setup_form().unwrap();
        assert_eq!(parsed_legacy.default_text_size_mils, 60.0);
        assert_eq!(parsed_legacy.default_line_thickness_mils, 4.0);
        assert_eq!(parsed_legacy.opo_v_range, "weird");
        assert_eq!(
            write_schematic_setup_checked(&mut legacy_proj, &defaults, &legacy, &parsed_legacy)
                .unwrap(),
            1
        );
        assert_eq!(legacy_proj["schematic"]["drawing"]["default_text_size"], json!(60.0));
        assert_eq!(legacy_proj["schematic"]["drawing"]["default_line_thickness"], json!(4.0));
        assert_eq!(
            legacy_proj["schematic"]["drawing"]["operating_point_overlay_v_range"],
            json!("weird")
        );
        if let Value::Text(tb) = &mut legacy_form.fields[1].value {
            tb.text = "3 mil".to_owned();
        }
        assert!(legacy_form.read_schematic_setup_form().is_err());
    }

    #[test]
    fn schematic_setup_parsers_accept_mils_mm_in_and_validate_ranges() {
        // Bare numbers are mils; explicit units convert to mils.
        assert_eq!(parse_mils_value("50", "Text", 5.0, 1000.0).unwrap(), 50.0);
        assert_eq!(parse_mils_value("50 mil", "Text", 5.0, 1000.0).unwrap(), 50.0);
        assert_eq!(parse_mils_value("1.27 mm", "Text", 5.0, 1000.0).unwrap(), 50.0);
        assert_eq!(parse_mils_value("0.05 in", "Text", 5.0, 1000.0).unwrap(), 50.0);
        assert_eq!(parse_mils_value("0.127 mm", "Line", 5.0, 1000.0).unwrap(), 5.0);

        // Out-of-range lengths rejected.
        assert!(parse_mils_value("4.9", "Text", 5.0, 1000.0).is_err());
        assert!(parse_mils_value("1001", "Text", 5.0, 1000.0).is_err());
        assert!(parse_mils_value("24 mil", "Grid", 25.0, 10000.0).is_err());
        assert!(parse_mils_value("abc", "Text", 5.0, 1000.0).is_err());

        // Percentages accept with or without `%`.
        assert_eq!(parse_percent_ratio("15%", "Offset", 0.0, 2.0).unwrap(), 0.15);
        assert_eq!(parse_percent_ratio("37.5", "Label", 0.0, 2.0).unwrap(), 0.375);
        assert_eq!(parse_percent_ratio("123%", "Overbar", 0.0, 10.0).unwrap(), 1.23);
        assert!(parse_percent_ratio("-1%", "Offset", 0.0, 2.0).is_err());
        assert!(parse_percent_ratio("201%", "Offset", 0.0, 2.0).is_err());

        // Positive dash/gap ratios.
        assert_eq!(parse_positive_ratio("12", "Dash").unwrap(), 12.0);
        assert!(parse_positive_ratio("0", "Dash").is_err());
        assert!(parse_positive_ratio("-3", "Gap").is_err());

        // OPO precision 1..=10.
        assert_eq!(parse_opo_precision("3", "OP V").unwrap(), 3);
        assert!(parse_opo_precision("0", "OP V").is_err());
        assert!(parse_opo_precision("11", "OP V").is_err());
    }

    #[test]
    fn schematic_setup_form_round_trips_and_rejects_corrupt_project_schema() {
        let mut form = Form::new(Kind::SchematicSetup, PathBuf::from("a.kicad_sch"), 0);
        let initial = SchematicSetup::default();
        form.lay_out_schematic_setup(
            PathBuf::from("a.kicad_sch"),
            initial.clone(),
            initial.clone(),
        );
        let parsed = form.read_schematic_setup_form().unwrap();
        assert_eq!(parsed, initial);
        assert!(form.schematic_setup_said().unwrap().contains("50 mil"));

        // Non-object schematic / drawing entries fail cleanly without clobbering.
        let mut bad = json!({ "schematic": "corrupt" });
        let mut changed = initial.clone();
        changed.default_text_size_mils = 60.0;
        assert!(write_schematic_setup_checked(&mut bad, &initial, &initial, &changed).is_err());
        assert_eq!(bad["schematic"], json!("corrupt"));
    }
}
