//! The keys that make the lines being drawn thicker or thinner, as KiCad's drawing tools have them.
use super::*;
use super::tool_options::shown;

/// In nanometres, so that ten steps up and ten down end where they began.
const STEP: i64 = 100_000;

/// One step on. A line that is no thicker than a step stays as it is.
fn stepped(mm: f64, up: bool) -> f64 {
    let now = (mm * 1e6).round() as i64;
    let next = if up {
        now + STEP
    } else if now > STEP {
        now - STEP
    } else {
        now
    };
    next as f64 / 1e6
}

/// What a key means while lines are drawn. On a Mac the same keys zoom otherwise, and F1 and F2
/// go on doing that.
pub(super) fn while_drawing(command: Command, cmd: bool) -> Command {
    match command {
        Command::TracksToNext => Command::LineWidth { up: true },
        Command::TracksToPrevious => Command::LineWidth { up: false },
        Command::ZoomIn if cmd && cfg!(target_os = "macos") => Command::LineWidth { up: true },
        Command::ZoomOut if cmd && cfg!(target_os = "macos") => Command::LineWidth { up: false },
        c => c,
    }
}

impl KicadBloodPane {
    pub(super) fn step_line_width(&mut self, up: bool) -> Result<(), String> {
        let mils = self.ui.status_bar.use_mils;
        let tools = &mut self.board()?.0.tools;
        let none = if tools.draws_lines() { "Set the first point of the dimension first" } else { "Take a tool that draws lines first" };
        let width = tools.line_width().ok_or(none)?;
        *width = stepped(*width, up);
        self.message = Some(format!("Line width: {}", shown(*width, mils)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, stepped, while_drawing};
    use core::prelude::v1::test;

    #[test]
    fn a_line_no_thicker_than_a_step_stays() {
        let down = |mm| std::iter::successors(Some(mm), |mm| Some(stepped(*mm, false))).take(4).collect::<Vec<_>>();
        assert_eq!(down(0.15), [0.15, 0.05, 0.05, 0.05]);
        assert_eq!(stepped(0.05, true), 0.15);
        assert_eq!(down(0.3), [0.3, 0.2, 0.1, 0.1]);
        assert_eq!((0..10).fold(0.1, |mm, _| stepped(mm, true)), 1.1);
    }
    #[test]
    fn only_the_keys_for_track_layers_change_their_meaning() {
        assert_eq!(while_drawing(Command::TracksToNext, true), Command::LineWidth { up: true });
        assert_eq!(while_drawing(Command::TracksToPrevious, true), Command::LineWidth { up: false });
        let zoom = while_drawing(Command::ZoomIn, true);
        assert_eq!(zoom, if cfg!(target_os = "macos") { Command::LineWidth { up: true } } else { Command::ZoomIn });
        assert_eq!(while_drawing(Command::ZoomIn, false), Command::ZoomIn);
    }
}
