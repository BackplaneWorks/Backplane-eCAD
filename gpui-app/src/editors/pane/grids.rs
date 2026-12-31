//! Edit Grids dialog (`common.Control.editGrids`): configure current grid, fast grids 1/2, and per-tool grid overrides.
use super::*;
use crate::editors::tools::Mode;

const GRID: &str = "Grid spacing";
const FAST1: &str = "Fast grid 1";
const FAST2: &str = "Fast grid 2";
const OVERRIDES: &str = "Enable grid overrides";
const TRACKS: &str = "Tracks override";
const VIAS: &str = "Vias override";
const CONNECTED: &str = "Connected override";
const TEXT: &str = "Text override";
const GRAPHICS: &str = "Graphics override";
const WIRES: &str = "Wires override";

/// Per-tool grid override spacings in mm (`None` = override disabled / `GRID_CURRENT` for that tool).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(in crate::editors::pane) struct GridOverrides {
    pub tracks: Option<f64>,
    pub vias: Option<f64>,
    /// Connectable items (`GRID_CONNECTABLE`): footprints on PCB (blank/disabled by default), symbols on Schematic (`1.27 mm`).
    pub connected: Option<f64>,
    pub text: Option<f64>,
    pub graphics: Option<f64>,
    pub wires: Option<f64>,
}

impl GridOverrides {
    pub(in crate::editors::pane) fn for_mode(mode: EditorMode) -> Self {
        match mode {
            EditorMode::Schematic => Self {
                tracks: None,
                vias: None,
                connected: Some(1.27),
                text: Some(0.635),
                graphics: Some(0.635),
                wires: Some(1.27),
            },
            _ => Self {
                tracks: Some(0.25),
                vias: Some(0.25),
                connected: None,
                text: Some(0.1),
                graphics: Some(0.1),
                wires: None,
            },
        }
    }

    pub(in crate::editors::pane) fn for_tool(&self, mode: EditorMode, tool: &Mode) -> Option<f64> {
        match (mode, tool) {
            (_, Mode::Select) => None,
            // KiCad `pcb_grid_helper.cpp:1650-1702`: zones use GRID_CURRENT (`None`), footprints use GRID_CONNECTABLE.
            (EditorMode::Pcb, Mode::Route | Mode::Pair | Mode::Tune | Mode::Spread(_)) => self.tracks,
            (EditorMode::Pcb, Mode::Via | Mode::Stack(_)) => self.vias,
            (EditorMode::Pcb, Mode::PlaceFootprint(_)) => self.connected,
            (EditorMode::Pcb, Mode::Text(_)) => self.text,
            (EditorMode::Pcb, Mode::Graphic(_) | Mode::Plate(..) | Mode::Dimension(_)) => self.graphics,
            (EditorMode::Pcb, Mode::Zone | Mode::ZoneFrom { .. }) => None,
            // Schematic (`ee_grid_helper.cpp:823-857`, `sch_drawing_tools.cpp:1934-1941,2042`):
            // symbols, labels, sheets, sheet pins, and no-connects use Connected; wires, bus entries, and junctions use Wires.
            (
                EditorMode::Schematic,
                Mode::PlaceSymbol(_)
                | Mode::PlaceUnit { .. }
                | Mode::Label { .. }
                | Mode::Inside { .. }
                | Mode::Sheet { .. }
                | Mode::BlockSheet
                | Mode::SheetPin { .. }
                | Mode::NoConnect,
            ) => self.connected,
            (
                EditorMode::Schematic,
                Mode::Wire { .. } | Mode::BusEntry | Mode::Unfold { .. } | Mode::Junction,
            ) => self.wires,
            (EditorMode::Schematic, Mode::Text(_)) => self.text,
            (EditorMode::Schematic, Mode::Graphic(_) | Mode::Plate(..)) => self.graphics,
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct GridSettings {
    pub mode: EditorMode,
    pub grid_mm: f64,
    pub fast_grid_1: f64,
    pub fast_grid_2: f64,
    pub grid_overrides: bool,
    pub overrides: GridOverrides,
}

fn valid_grid_mm(raw: &str, label: &str, unit: LengthUnit) -> Result<f64, String> {
    let v = crate::engine::length_in(raw, unit).map_err(|e| format!("{label}: {e}"))?;
    if !v.is_finite() || !(0.001..=1000.0).contains(&v) {
        return Err(format!(
            "{label} must be between {} and {}",
            tool_options::shown(0.001, unit),
            tool_options::shown(1000.0, unit)
        ));
    }
    Ok(v)
}

fn optional_grid_mm(raw: &str, label: &str, unit: LengthUnit) -> Result<Option<f64>, String> {
    let s = raw.trim();
    if s.is_empty() {
        Ok(None)
    } else {
        valid_grid_mm(s, label, unit).map(Some)
    }
}

fn fmt_opt(v: Option<f64>, unit: LengthUnit) -> String {
    v.map(|x| tool_options::shown(x, unit)).unwrap_or_default()
}

impl Form {
    pub(super) fn lay_out_grids(&mut self, now: GridSettings) {
        let unit = self.unit;
        self.head("Grids");
        self.text(GRID, &tool_options::shown(now.grid_mm, unit));
        self.text(FAST1, &tool_options::shown(now.fast_grid_1, unit));
        self.text(FAST2, &tool_options::shown(now.fast_grid_2, unit));
        self.head("Grid overrides (blank = disabled)");
        self.tick(OVERRIDES, now.grid_overrides);
        if now.mode == EditorMode::Schematic {
            self.text(WIRES, &fmt_opt(now.overrides.wires, unit));
        } else {
            self.text(TRACKS, &fmt_opt(now.overrides.tracks, unit));
            self.text(VIAS, &fmt_opt(now.overrides.vias, unit));
        }
        self.text(CONNECTED, &fmt_opt(now.overrides.connected, unit));
        self.text(TEXT, &fmt_opt(now.overrides.text, unit));
        self.text(GRAPHICS, &fmt_opt(now.overrides.graphics, unit));
        self.active = 1;
    }

    pub(super) fn grids(&self, base: GridSettings) -> Result<GridSettings, String> {
        let unit = self.unit;
        let grid_mm = valid_grid_mm(self.typed(GRID)?, GRID, unit)?;
        let fast_grid_1 = valid_grid_mm(self.typed(FAST1)?, FAST1, unit)?;
        let fast_grid_2 = valid_grid_mm(self.typed(FAST2)?, FAST2, unit)?;
        let grid_overrides = self.is(OVERRIDES);
        let mut overrides = base.overrides;
        if base.mode == EditorMode::Schematic {
            overrides.wires = optional_grid_mm(self.typed(WIRES)?, WIRES, unit)?;
        } else {
            overrides.tracks = optional_grid_mm(self.typed(TRACKS)?, TRACKS, unit)?;
            overrides.vias = optional_grid_mm(self.typed(VIAS)?, VIAS, unit)?;
        }
        overrides.connected = optional_grid_mm(self.typed(CONNECTED)?, CONNECTED, unit)?;
        overrides.text = optional_grid_mm(self.typed(TEXT)?, TEXT, unit)?;
        overrides.graphics = optional_grid_mm(self.typed(GRAPHICS)?, GRAPHICS, unit)?;
        Ok(GridSettings { mode: base.mode, grid_mm, fast_grid_1, fast_grid_2, grid_overrides, overrides })
    }

    pub(super) fn grids_said(&self) -> Result<String, String> {
        let unit = self.unit;
        let mode = if self.typed(WIRES).is_ok() { EditorMode::Schematic } else { EditorMode::Pcb };
        let base = GridSettings {
            mode,
            grid_mm: 0.5,
            fast_grid_1: 0.5,
            fast_grid_2: 0.25,
            grid_overrides: false,
            overrides: GridOverrides::for_mode(mode),
        };
        let g = self.grids(base)?;
        let ov = if g.grid_overrides { ", overrides on" } else { "" };
        Ok(format!(
            "Grid {} (fast 1: {}, fast 2: {}{ov})",
            tool_options::shown(g.grid_mm, unit),
            tool_options::shown(g.fast_grid_1, unit),
            tool_options::shown(g.fast_grid_2, unit),
        ))
    }
}

impl KicadBloodPane {
    pub(super) fn open_grids(&mut self) -> Result<(), String> {
        let mode = self.mode();
        let grid_mm = self.ui.status_bar.grid_mm;
        let unit = self.ui.status_bar.unit();
        let sheet = self.sheet()?;
        let now = GridSettings {
            mode,
            grid_mm,
            fast_grid_1: sheet.view.fast_grid_1,
            fast_grid_2: sheet.view.fast_grid_2,
            grid_overrides: sheet.view.grid_overrides,
            overrides: sheet.grid_overrides,
        };
        let mut form = Form::new(Kind::Grids, PathBuf::new(), 0);
        form.unit = unit;
        form.lay_out_grids(now);
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn keep_grids(&mut self) -> Result<(), String> {
        let mode = self.mode();
        let grid_mm = self.ui.status_bar.grid_mm;
        let base = {
            let sheet = self.sheet()?;
            GridSettings {
                mode,
                grid_mm,
                fast_grid_1: sheet.view.fast_grid_1,
                fast_grid_2: sheet.view.fast_grid_2,
                grid_overrides: sheet.view.grid_overrides,
                overrides: sheet.grid_overrides,
            }
        };
        let Some(form) = &self.bulk else { return Ok(()) };
        let new = form.grids(base)?;
        let said = form.grids_said()?;
        let sheet = self.sheet()?;
        sheet.view.grid_mm = new.grid_mm;
        sheet.view.fast_grid_1 = new.fast_grid_1;
        sheet.view.fast_grid_2 = new.fast_grid_2;
        sheet.view.grid_overrides = new.grid_overrides;
        sheet.grid_overrides = new.overrides;
        sheet.view.grid_override_mm = sheet.grid_overrides.for_tool(mode, sheet.tools.mode());
        sheet.tools.grid = sheet.view.active_grid_mm();
        self.ui.status_bar.grid_mm = new.grid_mm;
        let kept = self.remember_grids();
        self.message = Some(crate::editors::editing::said(&said, kept));
        Ok(())
    }
    /// What the sheet on screen has now is for all of its kind that are shown here.
    pub(in crate::editors::pane) fn remember_grids(&mut self) -> Result<(), String> {
        let mode = self.mode();
        let base_grid_mm = self.ui.status_bar.grid_mm;
        if let Some(sheet) = self.sheets.get(&mode) {
            self.kept_grids.take_from(sheet, mode, base_grid_mm)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::*;
    use crate::editors::tools::GraphicKind;
    use core::prelude::v1::test;

    #[test]
    fn grids_form_persists_per_tool_overrides_and_validates_bounds() {
        let base = GridSettings {
            mode: EditorMode::Pcb,
            grid_mm: 0.5,
            fast_grid_1: 1.27,
            fast_grid_2: 0.635,
            grid_overrides: true,
            overrides: GridOverrides::for_mode(EditorMode::Pcb),
        };
        let mut f = blank(Kind::Grids);
        f.lay_out_grids(base);
        set(&mut f, GRID, "0.5");
        set(&mut f, TRACKS, "0.2");
        set(&mut f, VIAS, "0.4");
        set(&mut f, TEXT, "0.1");
        set(&mut f, GRAPHICS, "");
        f.settle();
        let applied = f.grids(base).unwrap();
        assert_eq!(applied.grid_mm, 0.5);
        assert_eq!(applied.overrides.for_tool(EditorMode::Pcb, &Mode::Select), None);
        assert_eq!(applied.overrides.for_tool(EditorMode::Pcb, &Mode::Route), Some(0.2));
        assert_eq!(applied.overrides.for_tool(EditorMode::Pcb, &Mode::Via), Some(0.4));
        assert_eq!(applied.overrides.for_tool(EditorMode::Pcb, &Mode::Text(String::new())), Some(0.1));
        assert_eq!(applied.overrides.for_tool(EditorMode::Pcb, &Mode::Graphic(GraphicKind::Line)), None);
        // Zone uses GRID_CURRENT (`None`) and PlaceFootprint uses Connected (blank by default).
        assert_eq!(applied.overrides.for_tool(EditorMode::Pcb, &Mode::Zone), None);
        assert_eq!(applied.overrides.for_tool(EditorMode::Pcb, &Mode::PlaceFootprint(String::new())), None);
        // Blanking every PCB override leaves zero hidden overrides across all tools.
        set(&mut f, GRID, "0.2");
        set(&mut f, TRACKS, "");
        set(&mut f, VIAS, "");
        set(&mut f, CONNECTED, "");
        set(&mut f, TEXT, "");
        set(&mut f, GRAPHICS, "");
        let blanked = f.grids(base).unwrap();
        assert_eq!(blanked.overrides.for_tool(EditorMode::Pcb, &Mode::Zone), None);
        assert_eq!(blanked.overrides.for_tool(EditorMode::Pcb, &Mode::PlaceFootprint(String::new())), None);
        assert_eq!(blanked.overrides.for_tool(EditorMode::Pcb, &Mode::Route), None);
        assert_eq!(blanked.overrides.for_tool(EditorMode::Pcb, &Mode::Via), None);
        // Setting Connected applies to PlaceFootprint while Zone stays GRID_CURRENT.
        set(&mut f, CONNECTED, "1.0");
        let with_conn = f.grids(base).unwrap();
        assert_eq!(with_conn.overrides.for_tool(EditorMode::Pcb, &Mode::PlaceFootprint(String::new())), Some(1.0));
        assert_eq!(with_conn.overrides.for_tool(EditorMode::Pcb, &Mode::Zone), None);
        // Reopen with applied settings preserves every override including disabled graphics.
        let mut reopened = blank(Kind::Grids);
        reopened.lay_out_grids(applied);
        assert_eq!(reopened.grids(applied), Ok(applied));
        // Validation rejects out-of-range values (< 0.001 or > 1000 mm).
        set(&mut f, GRID, "0.0001");
        f.settle();
        assert!(f.grids(base).is_err() && f.outcome().is_err());
        set(&mut f, GRID, "1001");
        f.settle();
        assert!(f.grids(base).is_err());
    }

    #[test]
    fn schematic_wire_override_is_separate_from_connected_symbol_placement() {
        let base = GridSettings {
            mode: EditorMode::Schematic,
            grid_mm: 1.27,
            fast_grid_1: 1.27,
            fast_grid_2: 0.635,
            grid_overrides: true,
            overrides: GridOverrides::for_mode(EditorMode::Schematic),
        };
        let mut f = blank(Kind::Grids);
        f.lay_out_grids(base);
        set(&mut f, WIRES, "0.254");
        f.settle();
        let applied = f.grids(base).unwrap();
        assert_eq!(applied.overrides.for_tool(EditorMode::Schematic, &Mode::Wire { bus: false }), Some(0.254));
        assert_eq!(applied.overrides.for_tool(EditorMode::Schematic, &Mode::BusEntry), Some(0.254));
        assert_eq!(applied.overrides.for_tool(EditorMode::Schematic, &Mode::Junction), Some(0.254));
        assert_eq!(applied.overrides.for_tool(EditorMode::Schematic, &Mode::PlaceSymbol(String::new())), Some(1.27));
        assert_eq!(
            applied.overrides.for_tool(EditorMode::Schematic, &Mode::Label { kind: crate::editors::tools::LabelKind::Local, text: String::new() }),
            Some(1.27)
        );
        assert_eq!(applied.overrides.for_tool(EditorMode::Schematic, &Mode::NoConnect), Some(1.27));
        assert_eq!(
            applied.overrides.for_tool(EditorMode::Schematic, &Mode::Sheet { name: String::new(), file: String::new() }),
            Some(1.27)
        );
        assert_eq!(
            applied.overrides.for_tool(EditorMode::Schematic, &Mode::SheetPin { left: vec![] }),
            Some(1.27)
        );
    }

    #[test]
    fn grids_form_honors_mm_mil_and_in_including_endpoints() {
        let base = GridSettings {
            mode: EditorMode::Pcb,
            grid_mm: 0.254,
            fast_grid_1: 1.27,
            fast_grid_2: 0.635,
            grid_overrides: true,
            overrides: GridOverrides {
                tracks: Some(0.127),
                vias: Some(0.254),
                connected: None,
                text: Some(0.1),
                graphics: Some(0.2),
                wires: None,
            },
        };
        // Untouched round-trip preserves exact nm values across mm, mil, and in.
        for unit in [LengthUnit::Mm, LengthUnit::Mil, LengthUnit::In] {
            let mut f = blank(Kind::Grids);
            f.unit = unit;
            f.lay_out_grids(base);
            assert_eq!(f.grids(base), Ok(base), "untouched round-trip unit={unit:?}");
            // Displayed lower/upper endpoints (0.001 mm and 1000 mm) are accepted.
            let lo = tool_options::shown(0.001, unit);
            let hi = tool_options::shown(1000.0, unit);
            set(&mut f, GRID, &lo);
            set(&mut f, FAST1, &hi);
            let parsed = f.grids(base).unwrap();
            assert_eq!(parsed.grid_mm, 0.001, "lo unit={unit:?}");
            assert_eq!(parsed.fast_grid_1, 1000.0, "hi unit={unit:?}");
        }
        // Mil mode: display, bare input, expression, and unit-aware summary.
        let mut f = blank(Kind::Grids);
        f.unit = LengthUnit::Mil;
        f.lay_out_grids(base);
        assert_eq!(f.typed(GRID).unwrap(), "10 mil");
        assert_eq!(f.typed(FAST1).unwrap(), "50 mil");
        set(&mut f, GRID, "25");
        set(&mut f, TRACKS, "10 + 1mm");
        let parsed = f.grids(base).unwrap();
        assert_eq!(parsed.grid_mm, 0.635);
        assert_eq!(parsed.overrides.tracks, Some(1.254));
        assert!(f.grids_said().unwrap().contains("25 mil"));

        // Inch mode: display, bare input, and out-of-range refusal (> 1000 mm).
        let mut f = blank(Kind::Grids);
        f.unit = LengthUnit::In;
        f.lay_out_grids(base);
        assert_eq!(f.typed(GRID).unwrap(), "0.01 in");
        set(&mut f, GRID, ".05");
        assert_eq!(f.grids(base).unwrap().grid_mm, 1.27);
        set(&mut f, GRID, "40"); // 1016 mm > 1000 mm
        assert!(f.grids(base).is_err());
    }
}
