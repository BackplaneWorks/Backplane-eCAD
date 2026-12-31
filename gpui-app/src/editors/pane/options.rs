//! Editing Options: how `R` and `F` work on a board, and what a click on a sheet starts.
use super::*;
use super::snap_inference::{
    GridSnapMode, MagneticOption, MagneticSettings, SnapInferenceSettings, SnappingPreferences,
    save_snapping_preferences,
};
use super::smart_guides::{TOLERANCE_MAX_PX, TOLERANCE_MIN_PX, save_smart_guide_settings};
use crate::editors::{arc_draw::ArcDraw, arc_edit::ArcEdit, editing::{self, Editing}, line_modes::Lines, tools::Mirror};

const STEP: &str = "R turns by, in degrees";
const FLIP: &str = "F turns over";
const ACROSS: &str = "left to right";
const DOWN: &str = "top to bottom";
const STARTS: &str = "Start a wire by a click on a free end";
const AUTO_PINS: &str = "Automatically place sheet pins for hierarchical labels";

// Snapping preferences (matching KiCad 17.4 PANEL_SNAPPING)
const GRID_SNAP: &str = "Grid snapping";
const MAG_PADS: &str = "Magnetic pads";
const MAG_TRACKS: &str = "Magnetic tracks";
const MAG_GRAPHICS: &str = "Magnetic graphics";
const MAG_ALL_LAYERS: &str = "Snap to objects on all layers";
const SNAP_OBJ_GEOM: &str = "Object geometry (edges, intersections, points on items)";
const SNAP_CONST_EXT: &str = "Construction extensions (hovered segment lines)";
const SNAP_TANGENT_NORM: &str = "Tangent and normal snaps";
const SNAP_ALIGN_DIST: &str = "Alignment and equal-spacing distribution";
const SNAP_SMART_GUIDES: &str = "Smart alignment guides while moving";
const SNAP_SMART_DIAGS: &str = "Diagonal and two-point smart guides";
const SNAP_SMART_TOL: &str = "Smart guide snap distance (pixels, 2-40)";

impl Form {
    pub(super) fn lay_out_options(&mut self, now: Editing, snap: &SnappingPreferences) {
        self.head("On a board");
        self.text(STEP, &now.step.to_string());
        self.one(FLIP, ACROSS, [DOWN.to_owned()]);
        if let (Mirror::Vertical, Some(Field { value: Value::One(_, at), .. })) = (now.flip, self.fields.last_mut()) {
            *at = 1;
        }
        self.head("On a schematic");
        self.tick(STARTS, now.start_wires);
        self.tick(AUTO_PINS, now.auto_place_sheet_pins);
        self.head("Snapping");
        self.one(
            GRID_SNAP,
            GridSnapMode::Always.label(),
            [
                GridSnapMode::WithGrid.label().to_owned(),
                GridSnapMode::Never.label().to_owned(),
            ],
        );
        if let Some(Field { value: Value::One(_, at), .. }) = self.fields.last_mut() {
            *at = match snap.grid_snap {
                GridSnapMode::Always => 0,
                GridSnapMode::WithGrid => 1,
                GridSnapMode::Never => 2,
            };
        }
        self.one(
            MAG_PADS,
            MagneticOption::Never.label(),
            [
                MagneticOption::WhenRoutingTracks.label().to_owned(),
                MagneticOption::Always.label().to_owned(),
            ],
        );
        if let Some(Field { value: Value::One(_, at), .. }) = self.fields.last_mut() {
            *at = match snap.magnetics.pads {
                MagneticOption::Never => 0,
                MagneticOption::WhenRoutingTracks => 1,
                MagneticOption::Always => 2,
            };
        }
        self.one(
            MAG_TRACKS,
            MagneticOption::Never.label(),
            [
                MagneticOption::WhenRoutingTracks.label().to_owned(),
                MagneticOption::Always.label().to_owned(),
            ],
        );
        if let Some(Field { value: Value::One(_, at), .. }) = self.fields.last_mut() {
            *at = match snap.magnetics.tracks {
                MagneticOption::Never => 0,
                MagneticOption::WhenRoutingTracks => 1,
                MagneticOption::Always => 2,
            };
        }
        self.tick(MAG_GRAPHICS, snap.magnetics.graphics);
        self.tick(MAG_ALL_LAYERS, snap.magnetics.all_layers);
        self.tick(SNAP_OBJ_GEOM, snap.inference.object_geometry);
        self.tick(SNAP_CONST_EXT, snap.inference.construction_extensions);
        self.tick(SNAP_TANGENT_NORM, snap.inference.tangent_normal);
        self.tick(SNAP_ALIGN_DIST, snap.inference.alignment_distribution);
        self.tick(SNAP_SMART_GUIDES, snap.inference.smart_guides);
        self.tick(SNAP_SMART_DIAGS, snap.inference.smart_guide_diagonals);
        self.text(SNAP_SMART_TOL, &snap.inference.smart_guide_tolerance.to_string());
        self.active = 1;
    }
    pub(super) fn options(&self) -> Result<Editing, String> {
        let flip = if self.chosen(FLIP).is_some() { Mirror::Vertical } else { Mirror::Horizontal };
        Ok(Editing {
            step: editing::step(self.typed(STEP)?)?,
            flip,
            start_wires: self.is(STARTS),
            auto_place_sheet_pins: self.is(AUTO_PINS),
            ..Editing::default()
        })
    }
    pub(super) fn snapping_options(&self) -> Result<SnappingPreferences, String> {
        let grid_snap = self
            .chosen(GRID_SNAP)
            .map(GridSnapMode::from_label)
            .unwrap_or(GridSnapMode::Always);
        let pads = self
            .chosen(MAG_PADS)
            .map(MagneticOption::from_label)
            .unwrap_or(MagneticOption::Never);
        let tracks = self
            .chosen(MAG_TRACKS)
            .map(MagneticOption::from_label)
            .unwrap_or(MagneticOption::Never);
        let tol_raw: i32 = self
            .typed(SNAP_SMART_TOL)?
            .trim()
            .parse()
            .map_err(|_| format!("Smart guide snap distance must be an integer ({TOLERANCE_MIN_PX}-{TOLERANCE_MAX_PX})"))?;
        if !(TOLERANCE_MIN_PX..=TOLERANCE_MAX_PX).contains(&tol_raw) {
            return Err(format!("Smart guide snap distance must be between {TOLERANCE_MIN_PX} and {TOLERANCE_MAX_PX} pixels"));
        }
        Ok(SnappingPreferences {
            grid_snap,
            magnetics: MagneticSettings {
                pads,
                tracks,
                graphics: self.is(MAG_GRAPHICS),
                all_layers: self.is(MAG_ALL_LAYERS),
            },
            inference: SnapInferenceSettings {
                object_geometry: self.is(SNAP_OBJ_GEOM),
                construction_extensions: self.is(SNAP_CONST_EXT),
                tangent_normal: self.is(SNAP_TANGENT_NORM),
                alignment_distribution: self.is(SNAP_ALIGN_DIST),
                smart_guides: self.is(SNAP_SMART_GUIDES),
                smart_guide_diagonals: self.is(SNAP_SMART_DIAGS),
                smart_guide_tolerance: tol_raw,
            },
        })
    }
    pub(super) fn options_said(&self) -> Result<String, String> {
        let o = self.options()?;
        Ok(format!("R goes to the next multiple of {}°, F turns over {}", o.step, if o.flip == Mirror::Vertical { DOWN } else { ACROSS }))
    }
}
impl KicadBloodPane {
    pub(super) fn open_options(&mut self) -> Result<(), String> {
        let mut form = Form::new(Kind::Options, PathBuf::new(), 0);
        form.lay_out_options(self.editing, &self.snapping_prefs);
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }
    /// They hold from now on, also when they cannot be written down.
    pub(super) fn keep_options(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let (new, snap, said) = (form.options()?, form.snapping_options()?, form.options_said()?);
        let new = Editing {
            step: new.step,
            flip: new.flip,
            start_wires: new.start_wires,
            auto_place_sheet_pins: new.auto_place_sheet_pins,
            ..self.editing
        };
        self.editing = new;
        self.snapping_prefs = snap;
        self.smart_guide_settings.enabled = self.snapping_prefs.inference.smart_guides;
        self.smart_guide_settings.diagonals = self.snapping_prefs.inference.smart_guide_diagonals;
        self.smart_guide_settings.tolerance_px = self.snapping_prefs.inference.smart_guide_tolerance;
        save_snapping_preferences(&self.snapping_prefs);
        save_smart_guide_settings(&self.smart_guide_settings);
        if let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) {
            sheet.view.snap_all_layers = self.snapping_prefs.magnetics.all_layers;
        }
        self.message = Some(editing::said(&said, new.remember()));
        Ok(())
    }
    /// At what angles lines run in this editor from now on. `None` takes the next way.
    pub(in crate::editors::pane) fn choose_lines(&mut self, to: Option<Lines>) -> Result<(), String> {
        let sheet = self.mode() == EditorMode::Schematic;
        if !sheet && self.mode() != EditorMode::Pcb {
            return Err("Line modes are for schematics and boards".into());
        }
        let lines = if sheet { &mut self.editing.sheet_lines } else { &mut self.editing.board_lines };
        *lines = to.unwrap_or(lines.next(sheet));
        let said = lines.said();
        self.fit_lines(false);
        self.message = Some(editing::said(said, self.editing.remember()));
        Ok(())
    }
    /// What an arc keeps in this editor from now on when one of its points is pulled. `None` takes the next way.
    pub(in crate::editors::pane) fn choose_arcs(&mut self, to: Option<ArcEdit>, cx: &mut Context<Self>) -> Result<(), String> {
        let arcs = match self.mode() {
            EditorMode::Schematic => &mut self.editing.sheet_arcs,
            EditorMode::Pcb => &mut self.editing.board_arcs,
            mode => {
                let library = self.libraries.get(&mode).cloned().ok_or("This works where arcs are drawn")?;
                library.update(cx, |l, cx| l.choose_arcs(to, cx));
                return Ok(());
            }
        };
        *arcs = to.unwrap_or(arcs.next());
        let said = arcs.said();
        self.fit_lines(false);
        self.message = Some(editing::said(said, self.editing.remember()));
        Ok(())
    }
    /// How arcs are drawn in this editor from now on, with the tool in hand. `None` takes the next way, if it is in hand already.
    pub(in crate::editors::pane) fn draw_arcs(&mut self, to: Option<ArcDraw>, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        const NONE: &str = "Take up the arc tool first";
        let mode = self.mode();
        if let Some(library) = self.libraries.get(&mode).cloned() {
            return library.update(cx, |l, cx| l.draw_arcs(to, cx)).then_some(()).ok_or(NONE.into());
        }
        if !matches!(mode, EditorMode::Schematic | EditorMode::Pcb) {
            return Err("This works where arcs are drawn".into());
        }
        let tools = &self.sheet()?.tools;
        let (now, drawing) = (tools.arc_way(), tools.draws_arcs());
        if to.is_none() && !drawing {
            return Err(NONE.into());
        }
        if !drawing {
            // It takes the board's sizes for lines first.
            self.run_inner(Command::Line, window, cx)?;
            self.sheet()?.tools.set_mode(Mode::Graphic(GraphicKind::Arc));
        }
        let by = to.unwrap_or(now.next());
        *if mode == EditorMode::Schematic { &mut self.editing.sheet_draws } else { &mut self.editing.board_draws } = by;
        self.fit_lines(false);
        self.message = Some(editing::said(by.said(), self.editing.remember()));
        Ok(())
    }
    /// The tools and the sheet in hand go by the line mode. `aside`: Ctrl is held, which on a board frees lines meanwhile.
    pub(in crate::editors::pane) fn fit_lines(&mut self, aside: bool) {
        let (now, sheet) = (self.editing, self.mode() == EditorMode::Schematic);
        let Ok(held) = self.sheet() else { return };
        held.tools.keeps_wires = sheet;
        held.tools.wires = now.sheet_lines;
        held.tools.arcs = if sheet { now.sheet_arcs } else { now.board_arcs };
        held.tools.draw_arcs(if sheet { now.sheet_draws } else { now.board_draws });
        held.tools.lines = if aside { Lines::Free } else { now.board_lines };
        if sheet {
            held.doc.slant_wires(now.sheet_lines == Lines::Free);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn the_form_shows_what_is_set_and_says_what_will_be() {
        let of = |now| {
            let mut f = blank(Kind::Options);
            f.lay_out_options(now, &SnappingPreferences::default());
            f
        };
        for now in [
            Editing::default(),
            Editing { step: 22.5, flip: Mirror::Vertical, start_wires: false, auto_place_sheet_pins: false, ..Editing::default() },
        ] {
            assert_eq!(of(now).options(), Ok(now));
        }
        let mut f = of(Editing::default());
        assert_eq!(f.snapping_options(), Ok(SnappingPreferences::default()));
        set(&mut f, SNAP_SMART_TOL, "16");
        assert_eq!(f.snapping_options().unwrap().inference.smart_guide_tolerance, 16);
        set(&mut f, SNAP_SMART_TOL, "1");
        assert!(f.snapping_options().is_err());
        set(&mut f, SNAP_SMART_TOL, "10");
        set(&mut f, STEP, "45");
        set(&mut f, FLIP, DOWN);
        f.settle();
        assert_eq!(f.outcome().unwrap(), "R goes to the next multiple of 45°, F turns over top to bottom");
        set(&mut f, STEP, "0");
        f.settle();
        assert!(f.outcome().is_err() && f.options().is_err());
    }
}
