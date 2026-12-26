//! KiCad's Mirror Interactive: the selection is mirrored about a line that two clicks draw, or one drag.
use super::origins::Waits;
use super::*;
use crate::editors::line_modes::Lines;
use crate::engine::Skipped;

/// What is known of the axis so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Axis {
    /// Nothing was selected, so it is what was under the pointer.
    pointed: bool,
    from: Option<XY>,
    /// Where the button went down for the first point, until it is up again.
    held: Option<XY>,
}

const FIRST: &str = "Click the first point of the mirror axis. Shift leaves out items, Ctrl the grid, Esc cancels";
const SECOND: &str = "Click the second point of the mirror axis. Ctrl turns it by steps of 45°, Esc goes back";

/// The other end of an axis from `from`.
fn end(lines: Lines, ctrl: bool, from: XY, to: XY) -> XY {
    if ctrl { Lines::Eighth } else { lines }.end(from, to)
}

impl Axis {
    pub(super) fn pointed(&self) -> bool {
        self.pointed
    }
}
impl Sheet {
    /// The axis as it is drawn.
    pub(super) fn axis_line(&self) -> Option<canvas::Item> {
        let [a, b] = self.axis?;
        let shape = canvas::Shape::Line(a, b, 1.5 / self.view.px_per_mm());
        Some(canvas::Item { id: 0, layer: 0, color: 0x8ab4f8ff, shape })
    }
}
impl KicadBloodPane {
    pub(super) fn take_axis(&mut self) -> Result<(), String> {
        if self.board()?.0.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        self.leave_locked()?;
        let (sheet, filter) = self.board()?;
        let pointed = sheet.tools.selection.is_empty();
        let (tools, mut pick) = sheet.picking(filter);
        tools.set_mode(Mode::Select);
        let ids = tools.chosen(&mut pick);
        if let Some(e) = pick.error.take() {
            return Err(e);
        }
        if ids.is_empty() {
            return Err("Select what to mirror".into());
        }
        self.placing = Some(Waits::Axis(Axis { pointed, ..Default::default() }));
        self.message = Some(FIRST.into());
        Ok(())
    }
    /// The pointer moved or clicked, near `raw`, to `at`.
    pub(super) fn aim_axis(&mut self, mut axis: Axis, raw: XY, at: XY, mods: Mods, click: bool) -> Result<(), String> {
        let lines = self.editing.board_lines;
        let sheet = self.board()?.0;
        let Some(from) = axis.from else {
            if click {
                (axis.from, axis.held) = (Some(at), Some(raw));
                sheet.axis = Some([at; 2]);
                self.placing = Some(Waits::Axis(axis));
                self.message = Some(SECOND.into());
            }
            return Ok(());
        };
        let to = end(lines, mods.ctrl, from, at);
        sheet.view.magnet = Some(to);
        sheet.axis = Some([from, to]);
        if click { self.mirror_about(axis, from, to) } else { Ok(()) }
    }
    /// The button is up at `raw`, which the last move need not have reached. After a drag that is the second point.
    /// True when an axis is being drawn.
    pub(super) fn drop_axis(&mut self, raw: XY, mods: Mods) -> bool {
        let Some(Waits::Axis(mut axis)) = self.placing else { return false };
        let Some(held) = axis.held.take() else { return true };
        self.placing = Some(Waits::Axis(axis));
        let Ok((sheet, _)) = self.board() else { return true };
        let far = (raw[0] - held[0]).hypot(raw[1] - held[1]) * sheet.view.px_per_mm() > 4.;
        if far {
            let at = sheet.aimed(raw, mods);
            let done = self.aim_axis(axis, raw, at, mods, true);
            self.say(done);
        }
        true
    }
    /// Esc takes back the first point. False when there is none.
    pub(super) fn step_back_axis(&mut self) -> bool {
        let Some(Waits::Axis(axis)) = self.placing.filter(|w| matches!(w, Waits::Axis(a) if a.from.is_some())) else { return false };
        self.placing = Some(Waits::Axis(Axis { pointed: axis.pointed, ..Default::default() }));
        self.message = Some(FIRST.into());
        if let Ok(sheet) = self.sheet() {
            sheet.axis = None;
        }
        self.sync();
        true
    }
    fn mirror_about(&mut self, axis: Axis, from: XY, to: XY) -> Result<(), String> {
        if from == to {
            return Err("The mirror axis must have a length".into());
        }
        self.placing = None;
        self.message = None;
        let (sheet, _) = self.board()?;
        (sheet.view.magnet, sheet.axis) = (None, None);
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        if axis.pointed {
            sheet.tools.selection.clear();
        }
        let slanted = from[0] != to[0] && from[1] != to[1];
        let (ids, left) = sheet.doc.mirrorable(&ids, slanted)?;
        let why = left_alone(left, slanted || ids.is_empty());
        if !ids.is_empty() {
            self.apply(&[Edit::MirroredAbout { ids, from, to }])?;
        }
        if why.is_some() {
            self.message = why.map(str::to_owned);
        }
        Ok(())
    }
}
/// Why a mirror left something as it is. `others` when that is to be said of more than footprints and groups.
pub(super) fn left_alone(left: Skipped, others: bool) -> Option<&'static str> {
    match left {
        _ if left.footprints > 0 => Some("Footprints cannot be mirrored. Flip (F) moves them to the other side of the board"),
        _ if left.groups > 0 => Some("Groups with footprints or other items that cannot be mirrored were left alone"),
        _ if left.others > 0 && others => Some("Items that cannot be mirrored about such an axis were left alone"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Lines, Skipped, end, left_alone};

    #[test]
    fn ctrl_turns_the_axis_by_eighths_and_the_editors_own_lines_hold_without_it() {
        assert_eq!(end(Lines::Free, false, [1., 1.], [4., 3.]), [4., 3.]);
        assert_eq!(end(Lines::Free, true, [1., 1.], [4., 3.]), [4., 4.]);
        assert_eq!(end(Lines::Right, false, [1., 1.], [4., 3.]), [4., 1.]);
    }
    #[test]
    fn what_was_left_is_said_as_in_kicad() {
        let left = |footprints, groups, others| Skipped { footprints, groups, others };
        assert!(left_alone(left(1, 1, 1), true).unwrap().starts_with("Footprints"));
        assert!(left_alone(left(0, 1, 1), true).unwrap().starts_with("Groups"));
        assert!(left_alone(left(0, 0, 1), true).is_some() && left_alone(left(0, 0, 1), false).is_none());
        assert_eq!(left_alone(left(0, 0, 0), true), None);
    }
}
