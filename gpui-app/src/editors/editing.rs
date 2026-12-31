//! How the person likes the editors to work, kept beside their choice of colours: KiCad's
//! `editing.rotation_angle` and `editing.flip_left_right`.
use super::arc_draw::ArcDraw;
use super::arc_edit::ArcEdit;
use super::line_modes::Lines;
use super::tools::Mirror;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Editing {
    /// What `R` goes on by, in degrees.
    pub step: f64,
    /// Which way `F` turns things over.
    pub flip: Mirror,
    /// A click on a free end on a sheet starts a wire: KiCad's `drawing.auto_start_wires`.
    pub start_wires: bool,
    /// Automatically place sheet pins for hierarchical labels when placing a sheet from file:
    /// KiCad's `drawing.auto_place_sheet_pins` (default `true`).
    pub auto_place_sheet_pins: bool,
    /// At what angles lines run on a sheet, `drawing.line_mode`, and on a board.
    pub sheet_lines: Lines,
    pub board_lines: Lines,
    /// What an arc keeps when one of its points is pulled. KiCad keeps this for each of its editors.
    pub sheet_arcs: ArcEdit,
    pub board_arcs: ArcEdit,
    pub symbol_arcs: ArcEdit,
    pub footprint_arcs: ArcEdit,
    /// How arcs are drawn, in each of them.
    pub sheet_draws: ArcDraw,
    pub board_draws: ArcDraw,
    pub symbol_draws: ArcDraw,
    pub footprint_draws: ArcDraw,
    /// Design Blocks panel placement options (persisted like KiCad's `m_DesignBlockChooserPanel`).
    pub design_block_repeated: bool,
    pub design_block_as_group: bool,
    pub design_block_as_sheet: bool,
    pub design_block_keep_annotations: bool,
}
impl Default for Editing {
    fn default() -> Self {
        Self {
            step: 90.,
            flip: Mirror::Horizontal,
            start_wires: true,
            auto_place_sheet_pins: true,
            sheet_lines: Lines::Right,
            board_lines: Lines::Free,
            sheet_arcs: ArcEdit::Center,
            board_arcs: ArcEdit::Center,
            symbol_arcs: ArcEdit::Center,
            footprint_arcs: ArcEdit::Center,
            sheet_draws: ArcDraw::Center,
            board_draws: ArcDraw::Center,
            symbol_draws: ArcDraw::Center,
            footprint_draws: ArcDraw::Center,
            design_block_repeated: false,
            design_block_as_group: true,
            design_block_as_sheet: false,
            design_block_keep_annotations: false,
        }
    }
}

/// Above 0 and up to a whole turn, to the tenth of a degree that KiCad keeps.
pub fn step(text: &str) -> Result<f64, String> {
    let wrong = || "The step is a number of degrees from 0.1 to 360".to_owned();
    let text = text.trim();
    let text = text.strip_suffix("deg").or(text.strip_suffix('°')).unwrap_or(text).trim().replace(',', ".");
    let v: f64 = text.parse().map_err(|_| wrong())?;
    let v = (v * 10.).round() / 10.;
    if (0.1..=360.).contains(&v) { Ok(v) } else { Err(wrong()) }
}

/// What holds from now on, and why perhaps not the next time.
pub fn said(what: &str, kept: Result<(), String>) -> String {
    kept.map_or_else(|why| format!("{what}, for now only: {why}"), |()| what.into())
}

impl Editing {
    fn file() -> Option<PathBuf> {
        crate::theme::settings_file("editing.json")
    }
    fn read(file: &Path) -> Option<Self> {
        let mut own: Self = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        own.step = step(&own.step.to_string()).unwrap_or(Self::default().step);
        Some(own)
    }
    fn write(self, file: &Path) -> Result<(), String> {
        let shown = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
        std::fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).map_err(|e| shown(&e))?;
        let text = serde_json::to_vec_pretty(&self).map_err(|e| shown(&e))?;
        std::fs::write(file, text).map_err(|e| shown(&e))
    }
    /// As it was left, or as KiCad has it at first.
    pub fn kept() -> Self {
        if cfg!(test) { Self::default() } else { Self::file().and_then(|f| Self::read(&f)).unwrap_or_default() }
    }
    pub fn remember(self) -> Result<(), String> {
        let now = Self::kept();
        // The library editors and design block panel write their own.
        Self {
            symbol_arcs: now.symbol_arcs,
            footprint_arcs: now.footprint_arcs,
            symbol_draws: now.symbol_draws,
            footprint_draws: now.footprint_draws,
            design_block_repeated: now.design_block_repeated,
            design_block_as_group: now.design_block_as_group,
            design_block_as_sheet: now.design_block_as_sheet,
            design_block_keep_annotations: now.design_block_keep_annotations,
            ..self
        }
        .store()
    }
    pub fn remember_design_block_options(
        repeated: bool,
        as_group: bool,
        as_sheet: bool,
        keep_annotations: bool,
    ) -> Result<(), String> {
        let mut own = Self::kept();
        own.design_block_repeated = repeated;
        own.design_block_as_group = as_group;
        own.design_block_as_sheet = as_sheet;
        own.design_block_keep_annotations = keep_annotations;
        own.store()
    }
    fn store(self) -> Result<(), String> {
        self.write(&Self::file().ok_or("There is no settings folder")?)
    }
    /// What arcs keep in the symbol or the footprint editor from now on. `None` takes the way after `now`.
    pub fn choose_library_arcs(symbols: bool, to: Option<ArcEdit>, now: ArcEdit) -> (ArcEdit, String) {
        let mut own = Self::kept();
        let kept = if symbols { &mut own.symbol_arcs } else { &mut own.footprint_arcs };
        *kept = to.unwrap_or(now.next());
        let mode = *kept;
        (mode, said(mode.said(), own.store()))
    }
    /// How arcs are drawn in the symbol or the footprint editor from now on.
    pub fn choose_library_draws(symbols: bool, to: ArcDraw) -> String {
        let mut own = Self::kept();
        *if symbols { &mut own.symbol_draws } else { &mut own.footprint_draws } = to;
        said(to.said(), own.store())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_step_is_an_angle() {
        for (text, is) in [("45", 45.), (" 22,5 ", 22.5), ("30°", 30.), ("15 deg", 15.), ("360", 360.), ("7.46", 7.5)] {
            assert_eq!(step(text), Ok(is), "{text}");
        }
        for text in ["", "0", "-45", "0.04", "361", "NaN", "inf", "x"] {
            assert!(step(text).is_err(), "{text}");
        }
    }
    #[test]
    fn they_are_kept() {
        let folder = std::env::temp_dir().join(format!("blood-editing-{}", std::process::id()));
        let file = folder.join("deep/editing.json");
        assert_eq!(Editing::read(&file), None);
        let own = Editing { step: 22.5, flip: Mirror::Vertical, start_wires: false, sheet_lines: Lines::Eighth, board_lines: Lines::Right, sheet_arcs: ArcEdit::Radius, footprint_arcs: ArcEdit::Ends, board_draws: ArcDraw::Tangent, symbol_draws: ArcDraw::EndsMiddle, ..Editing::default() };
        own.write(&file).unwrap();
        assert_eq!(Editing::read(&file), Some(own));
        for (text, is) in [(r#"{"flip":"vertical"}"#, Some(Editing { flip: Mirror::Vertical, ..Editing::default() })), (r#"{"step":0}"#, Some(Editing::default())), ("{", None)] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(Editing::read(&file), is, "{text}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}
