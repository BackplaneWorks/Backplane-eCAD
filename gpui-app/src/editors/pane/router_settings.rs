//! Live PCB routing settings dialogs backed directly by `sheet.tools`:
//! - `pcbnew.InteractiveRouter.SettingsDialog` (`route.settings`, "Interactive Router Settings...")
//! - `pcbnew.InteractiveRouter.DiffPairDialog` (`route.diff_pair_dimensions`, "Differential Pair Dimensions...")

use super::*;
use crate::editors::tools::{Tools, Way};
use crate::editors::track_corners::Corners;

const WAY_LABELS: [(Way, &str); 3] = [
    (Way::Walk, "Walk around"),
    (Way::Shove, "Shove"),
    (Way::Free, "Highlight collisions / Free"),
];

const CORNER_LABELS: [(Corners, &str); 4] = [
    (Corners::Sharp45, "45° sharp"),
    (Corners::Round45, "45° rounded"),
    (Corners::Sharp90, "90° sharp"),
    (Corners::Round90, "90° rounded"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RouterSettingsEdit {
    pub way: Way,
    pub corners: Corners,
    pub remove_redundant: bool,
    pub square_pads: bool,
    pub starting_width: bool,
    pub drag_pairs_independently: bool,
    pub use_custom_sizes: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct DiffPairDimensionsEdit {
    pub use_netclass: bool,
    pub width_mm: f64,
    pub gap_mm: f64,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RouterSettingsForm {
    pub orig_pair_width_mm: f64,
    pub orig_pair_gap_mm: f64,
    pub unit: crate::engine::LengthUnit,
}

impl Default for RouterSettingsForm {
    fn default() -> Self {
        Self {
            orig_pair_width_mm: 0.0,
            orig_pair_gap_mm: 0.0,
            unit: crate::engine::LengthUnit::Mm,
        }
    }
}

fn to_nm(mm: f64) -> i64 {
    (mm * 1e6).round() as i64
}

/// Parse a length using KiCad's shared unit parser (`crate::engine::length_in`: accepts `mm`,
/// `mil`/`mils`, `in`, `um`, or bare numbers in `unit`).
pub(super) fn parse_length_value(
    raw: &str,
    label: &str,
    unit: crate::engine::LengthUnit,
) -> Result<f64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} cannot be empty."));
    }
    let v = crate::engine::length_in(trimmed, unit)
        .map_err(|_| format!("{label} must be a valid length (e.g. 0.2 mm, 10 mil)."))?;
    if !v.is_finite() || v.abs() > 1e10 {
        return Err(format!("{label} is out of range."));
    }
    Ok(v)
}

#[cfg(test)]
pub(super) fn parse_mm_value(raw: &str, label: &str) -> Result<f64, String> {
    parse_length_value(raw, label, crate::engine::LengthUnit::Mm)
}

pub(super) fn validate_diff_pair_dimensions_in(
    use_netclass: bool,
    width_raw: &str,
    gap_raw: &str,
    orig_width_mm: Option<f64>,
    orig_gap_mm: Option<f64>,
    unit: crate::engine::LengthUnit,
) -> Result<DiffPairDimensionsEdit, String> {
    let width_mm = parse_length_value(width_raw, "Trace width", unit)?;
    let gap_mm = parse_length_value(gap_raw, "Trace gap", unit)?;
    if to_nm(width_mm) <= 0 {
        return Err("Trace width must be greater than zero.".into());
    }
    if to_nm(gap_mm) <= 0 {
        return Err("Trace gap must be greater than zero.".into());
    }
    if use_netclass
        && (orig_width_mm.is_some_and(|w| to_nm(width_mm) != to_nm(w))
            || orig_gap_mm.is_some_and(|g| to_nm(gap_mm) != to_nm(g)))
    {
        return Err(
            "Uncheck 'Use netclass values' to apply custom pair width or gap.".into(),
        );
    }
    Ok(DiffPairDimensionsEdit {
        use_netclass,
        width_mm,
        gap_mm,
    })
}

#[cfg(test)]
pub(super) fn validate_diff_pair_dimensions(
    use_netclass: bool,
    width_raw: &str,
    gap_raw: &str,
    orig_width_mm: Option<f64>,
    orig_gap_mm: Option<f64>,
) -> Result<DiffPairDimensionsEdit, String> {
    validate_diff_pair_dimensions_in(
        use_netclass,
        width_raw,
        gap_raw,
        orig_width_mm,
        orig_gap_mm,
        crate::engine::LengthUnit::Mm,
    )
}

pub(super) fn apply_router_settings_to_tools(tools: &mut Tools, edit: &RouterSettingsEdit) {
    tools.way = edit.way;
    tools.corners = edit.corners;
    tools.keep_loops = !edit.remove_redundant;
    tools.square_pads = edit.square_pads;
    tools.starting_width = edit.starting_width;
    tools.alone = edit.drag_pairs_independently;
    tools.own_sizes = edit.use_custom_sizes;
}

/// Apply differential pair dimensions to `tools` without touching `tools.own_sizes`
/// (single-track/via custom-size flag remains independent per `board_design_settings.h:432,504`).
pub(super) fn apply_diff_pair_dimensions_to_tools(
    tools: &mut Tools,
    edit: &DiffPairDimensionsEdit,
) {
    tools.rules.pair_width = edit.width_mm;
    tools.rules.pair_gap = edit.gap_mm;
    tools.own_pair_sizes = !edit.use_netclass;
    if tools.own_pair_sizes {
        tools.lent_pair = None;
    }
}

impl Form {
    pub(super) fn lay_out_router_settings(&mut self, tools: &Tools) {
        let way_idx = WAY_LABELS
            .iter()
            .position(|(w, _)| *w == tools.way)
            .unwrap_or(0);
        let corner_idx = CORNER_LABELS
            .iter()
            .position(|(c, _)| *c == tools.corners)
            .unwrap_or(0);
        self.fields = vec![
            Field::new(
                "Router mode",
                Value::One(
                    WAY_LABELS.iter().map(|(_, s)| (*s).to_owned()).collect(),
                    way_idx,
                ),
            ),
            Field::new(
                "Track corners",
                Value::One(
                    CORNER_LABELS.iter().map(|(_, s)| (*s).to_owned()).collect(),
                    corner_idx,
                ),
            ),
            Field::new("Remove redundant tracks", Value::Tick(!tools.keep_loops)),
            Field::new("Orthogonal pad entry/exit", Value::Tick(tools.square_pads)),
            Field::new("Use starting track width", Value::Tick(tools.starting_width)),
            Field::new(
                "Drag differential pair tracks independently",
                Value::Tick(tools.alone),
            ),
            Field::new(
                "Use custom track & via sizes",
                Value::Tick(tools.own_sizes),
            ),
        ];
        self.active = 0;
    }

    pub(super) fn lay_out_diff_pair_dimensions(&mut self, tools: &Tools) {
        let unit = self.router_settings.unit;
        self.router_settings.orig_pair_width_mm = tools.rules.pair_width;
        self.router_settings.orig_pair_gap_mm = tools.rules.pair_gap;
        self.fields = vec![
            Field::new("Use netclass values", Value::Tick(!tools.own_pair_sizes)),
            Field::new(
                "Trace width",
                Value::Text(TextBox::line(tool_options::shown(tools.rules.pair_width, unit))),
            ),
            Field::new(
                "Trace gap",
                Value::Text(TextBox::line(tool_options::shown(tools.rules.pair_gap, unit))),
            ),
        ];
        self.active = 1;
    }

    pub(super) fn read_router_settings(&self) -> RouterSettingsEdit {
        let way = match self.fields.first().map(|f| &f.value) {
            Some(Value::One(_, idx)) => WAY_LABELS
                .get(*idx)
                .map(|(w, _)| *w)
                .unwrap_or(Way::Walk),
            _ => Way::Walk,
        };
        let corners = match self.fields.get(1).map(|f| &f.value) {
            Some(Value::One(_, idx)) => CORNER_LABELS
                .get(*idx)
                .map(|(c, _)| *c)
                .unwrap_or(Corners::Sharp45),
            _ => Corners::Sharp45,
        };
        RouterSettingsEdit {
            way,
            corners,
            remove_redundant: self.is("Remove redundant tracks"),
            square_pads: self.is("Orthogonal pad entry/exit"),
            starting_width: self.is("Use starting track width"),
            drag_pairs_independently: self.is("Drag differential pair tracks independently"),
            use_custom_sizes: self.is("Use custom track & via sizes"),
        }
    }

    pub(super) fn read_diff_pair_dimensions(&self) -> Result<DiffPairDimensionsEdit, String> {
        let use_netclass = self.is("Use netclass values");
        let width_raw = self
            .fields
            .get(1)
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.as_str()),
                _ => None,
            })
            .unwrap_or("");
        let gap_raw = self
            .fields
            .get(2)
            .and_then(|f| match &f.value {
                Value::Text(tb) => Some(tb.text.as_str()),
                _ => None,
            })
            .unwrap_or("");
        validate_diff_pair_dimensions_in(
            use_netclass,
            width_raw,
            gap_raw,
            Some(self.router_settings.orig_pair_width_mm),
            Some(self.router_settings.orig_pair_gap_mm),
            self.router_settings.unit,
        )
    }

    pub(super) fn router_settings_said(&self) -> Result<String, String> {
        let edit = self.read_router_settings();
        let way_label = WAY_LABELS
            .iter()
            .find(|(w, _)| *w == edit.way)
            .map(|(_, s)| *s)
            .unwrap_or("Walk around");
        let corner_label = CORNER_LABELS
            .iter()
            .find(|(c, _)| *c == edit.corners)
            .map(|(_, s)| *s)
            .unwrap_or("45° sharp");
        Ok(format!("{way_label}, {corner_label}"))
    }

    pub(super) fn diff_pair_dimensions_said(&self) -> Result<String, String> {
        let edit = self.read_diff_pair_dimensions()?;
        let unit = self.router_settings.unit;
        if edit.use_netclass {
            Ok(format!(
                "Netclass pair dimensions (fallback {} / {})",
                tool_options::shown(edit.width_mm, unit),
                tool_options::shown(edit.gap_mm, unit)
            ))
        } else {
            Ok(format!(
                "Custom pair {} / {}",
                tool_options::shown(edit.width_mm, unit),
                tool_options::shown(edit.gap_mm, unit)
            ))
        }
    }

}

impl KicadBloodPane {
    pub(in super::super) fn open_router_settings(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Interactive Router Settings is only available in the PCB Editor.".into());
        }
        let form = {
            let sheet = self.board()?.0;
            let mut form = Form::new(Kind::RouterSettings, sheet.doc.path().to_owned(), sheet.doc.revision());
            form.lay_out_router_settings(&sheet.tools);
            form
        };
        self.bulk = Some(form);
        Ok(())
    }

    pub(in super::super) fn open_diff_pair_dimensions(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Differential Pair Dimensions is only available in the PCB Editor.".into());
        }
        let unit = self.ui.status_bar.unit();
        let form = {
            let sheet = self.board()?.0;
            let mut form = Form::new(Kind::DiffPairDimensions, sheet.doc.path().to_owned(), sheet.doc.revision());
            form.router_settings.unit = unit;
            form.lay_out_diff_pair_dimensions(&sheet.tools);
            form
        };
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_router_settings(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let edit = form.read_router_settings();
        let summary = form.router_settings_said()?;
        let sheet = self.board()?.0;
        apply_router_settings_to_tools(&mut sheet.tools, &edit);
        self.sized_anew()?;
        self.message = Some(format!("Interactive router settings: {summary}."));
        Ok(())
    }

    pub(super) fn apply_diff_pair_dimensions(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let edit = form.read_diff_pair_dimensions()?;
        let summary = form.diff_pair_dimensions_said()?;
        let sheet = self.board()?.0;
        apply_diff_pair_dimensions_to_tools(&mut sheet.tools, &edit);
        self.sized_anew()?;
        self.message = Some(format!("Differential pair dimensions: {summary}."));
        Ok(())
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn router_and_diff_pair_settings_keep_flags_independent() {
        let mut tools = Tools::default();
        assert!(!tools.own_sizes);
        assert!(!tools.own_pair_sizes);

        // 1. Custom diff pair dimensions MUST NOT set own_sizes (ordinary tracks keep netclass).
        let dp = validate_diff_pair_dimensions(false, "0.15 mm", "0.18", None, None).unwrap();
        apply_diff_pair_dimensions_to_tools(&mut tools, &dp);
        assert!((tools.rules.pair_width - 0.15).abs() < 1e-9);
        assert!((tools.rules.pair_gap - 0.18).abs() < 1e-9);
        assert!(tools.own_pair_sizes);
        assert!(!tools.own_sizes);

        // 1b. Mil/inch units work via crate::engine::length, and typing new values while
        // "Use netclass values" is ticked is refused instead of silently discarded.
        let dp_mil = validate_diff_pair_dimensions(false, "10 mil", "8 mil", Some(0.15), Some(0.18)).unwrap();
        assert!((dp_mil.width_mm - 0.254).abs() < 1e-6);
        assert!((dp_mil.gap_mm - 0.2032).abs() < 1e-6);
        assert!(validate_diff_pair_dimensions(true, "10 mil", "0.18", Some(0.15), Some(0.18)).is_err());

        // 2. Enabling custom track/via sizes in Router Settings does not touch own_pair_sizes.
        apply_router_settings_to_tools(
            &mut tools,
            &RouterSettingsEdit {
                way: Way::Shove,
                corners: Corners::Round45,
                remove_redundant: false,
                square_pads: true,
                starting_width: false,
                drag_pairs_independently: true,
                use_custom_sizes: true,
            },
        );
        assert_eq!(tools.way, Way::Shove);
        assert_eq!(tools.corners, Corners::Round45);
        assert!(tools.keep_loops);
        assert!(tools.square_pads);
        assert!(!tools.starting_width);
        assert!(tools.alone);
        assert!(tools.own_sizes);
        assert!(tools.own_pair_sizes);

        // 3. Re-enabling "Use netclass values" in Diff Pair dialog clears ONLY own_pair_sizes.
        let dp_nc = validate_diff_pair_dimensions(true, "0.15", "0.18", Some(0.15), Some(0.18)).unwrap();
        apply_diff_pair_dimensions_to_tools(&mut tools, &dp_nc);
        assert!(!tools.own_pair_sizes);
        assert!(tools.own_sizes);

        // 4. Validation rejects non-positive / sub-nm-rounding / malformed diff pair values,
        // and compares rounded integer nm for netclass-checked edit detection.
        assert!(validate_diff_pair_dimensions(false, "0", "0.2", None, None).is_err());
        assert!(validate_diff_pair_dimensions(false, "0.2", "-0.1", None, None).is_err());
        assert!(validate_diff_pair_dimensions(false, "0.0000001", "0.2", None, None).is_err());
        assert!(validate_diff_pair_dimensions(false, "0.2", "0.0000001", None, None).is_err());
        assert!(validate_diff_pair_dimensions(false, "abc", "0.2", None, None).is_err());
        assert!(validate_diff_pair_dimensions(true, "0.254001", "0.254", Some(0.254), Some(0.254)).is_err());
        assert!(validate_diff_pair_dimensions(true, "0.254", "0.254001", Some(0.254), Some(0.254)).is_err());
        assert!(validate_diff_pair_dimensions(true, "10 mil", "254 um", Some(0.254), Some(0.254)).is_ok());

        // 5. Toggling starting width with typed ordinary track width clears own_sizes ONLY,
        // preserving own_pair_sizes.
        tools.own_sizes = true;
        tools.own_pair_sizes = true;
        tools.turn_starting_width(true);
        assert!(!tools.own_sizes);
        assert!(tools.own_pair_sizes);

        // 6. Summary strings never duplicate "mm".
        let mut dp_form = Form::new(Kind::DiffPairDimensions, std::path::PathBuf::new(), 0);
        dp_form.lay_out_diff_pair_dimensions(&tools);
        let dp_msg = dp_form.diff_pair_dimensions_said().unwrap();
        assert!(!dp_msg.contains("mm mm"), "unexpected double mm: {dp_msg}");

        // 7. Mil and inch units round-trip untouched values and parse bare numbers in active unit.
        for unit in [crate::engine::LengthUnit::Mil, crate::engine::LengthUnit::In] {
            let mut dp = Form::new(Kind::DiffPairDimensions, std::path::PathBuf::new(), 0);
            dp.router_settings.unit = unit;
            dp.lay_out_diff_pair_dimensions(&tools);
            let unchanged = dp.read_diff_pair_dimensions().unwrap();
            assert_eq!(to_nm(unchanged.width_mm), to_nm(tools.rules.pair_width));
            assert_eq!(to_nm(unchanged.gap_mm), to_nm(tools.rules.pair_gap));
        }
        let mil_dp = validate_diff_pair_dimensions_in(
            false,
            "10",
            "5 + 1mm",
            None,
            None,
            crate::engine::LengthUnit::Mil,
        )
        .unwrap();
        assert_eq!(to_nm(mil_dp.width_mm), 254_000);
        assert_eq!(to_nm(mil_dp.gap_mm), 1_127_000);
    }
}
