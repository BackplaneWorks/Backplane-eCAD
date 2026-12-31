//! Spread Tracks from the menu, a key or another program, and the distance that it keeps.
use super::*;
use crate::editors::tools::spread_tool::FURTHEST;

/// Keys that mean something else while tracks are spread, as in KiCad.
pub(super) fn while_spreading(key: &str) -> Option<Command> {
    Some(Command::SpreadDistance(match key {
        "e" => None,
        "]" => Some(true),
        "[" => Some(false),
        _ => return None,
    }))
}
impl KicadBloodPane {
    pub(super) fn start_spreading(&mut self) -> Result<(), String> {
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish what you are drawing first".into());
        }
        let mut ids = vec![];
        for id in sheet.tools.ordered() {
            if sheet.doc.kind(id)?.0 == "track" {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return Err("Please select a group of tracks you want to spread.".into());
        }
        sheet.tools.set_mode(Mode::Spread(ids));
        self.message = Some(format!("Pick a track you want to spread other tracks around. {}", self.spread_said()?));
        Ok(())
    }
    fn spread_said(&mut self) -> Result<String, String> {
        let unit = self.ui.status_bar.unit();
        let far = self.board()?.0.tools.spreading.distance;
        Ok(format!("Distance {}, E to set, ] and [ to step", tool_options::shown(far, unit)))
    }
    pub(super) fn change_spreading(&mut self, step: Option<bool>) -> Result<(), String> {
        let unit = self.ui.status_bar.unit();
        let sheet = self.board()?.0;
        let grid = sheet.view.active_grid_mm();
        let Some(up) = step else {
            let now = tool_options::shown(sheet.tools.spreading.distance, unit);
            self.ask(Ask::SpreadDistance, now);
            return Ok(());
        };
        sheet.tools.spreading.step(up, grid);
        self.spread_again()
    }
    pub(super) fn spread_answer(&mut self, value: &str) -> Result<(), String> {
        let mm = self.typed(value)?;
        if !(0. ..=FURTHEST).contains(&mm) {
            return Err("The distance is from 0 to 10 mm".into());
        }
        self.board()?.0.tools.spreading.distance = mm;
        self.spread_again()
    }
    /// What is being spread, at once with the new distance.
    fn spread_again(&mut self) -> Result<(), String> {
        self.message = Some(self.spread_said()?);
        self.guide_on()
    }
}

#[cfg(test)]
#[path = "spread_tests.rs"]
mod tests;
