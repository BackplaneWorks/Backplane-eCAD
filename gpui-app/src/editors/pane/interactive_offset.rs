//! KiCad's Interactive Offset Tool (`pcbnew.PositionRelative.interactiveOffsetTool`,
//! `position_relative_tool.cpp:178-460`, `dialog_offset_item.cpp`):
//! click a reference point on the item(s) to move, then click (or drag to) the reference
//! point to measure the offset from, then edit the offset in Cartesian or Polar coordinates
//! to move the selection in a single undo step.
use super::origins::Waits;
use super::*;

/// Two-pick state for `pcbnew.PositionRelative.interactiveOffsetTool`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InteractiveOffsetPick {
    /// Nothing was selected when started, so we hover-picked under the pointer.
    pub pointed: bool,
    /// First click: reference point on the item(s) to move (KiCad `twoPtMgr.End`).
    pub item_pt: Option<XY>,
    /// Mouse-down position for drag-to-second-point (same as `mirror_axis::Axis::held`).
    pub held: Option<XY>,
    /// Document revision and selection fingerprint at start, so edits or selection changes cancel cleanly.
    pub revision: u64,
    pub selection_hash: u64,
}

/// Modal state carried by `bulk::Kind::InteractiveOffset`.
#[derive(Clone, Debug, Default)]
pub(super) struct InteractiveOffsetState {
    pub ids: Vec<u64>,
    pub original_offset: XY,
    pub pointed: bool,
    pub unit: LengthUnit,
    /// Exact 1-nm Cartesian offset currently represented by the dialog.
    pub exact_x: f64,
    pub exact_y: f64,
    /// Displayed/reparsed values for untouched-field comparison (KiCad `DIALOG_OFFSET_ITEM::OnPolarChanged`).
    pub shown_x: f64,
    pub shown_y: f64,
    pub shown_r: f64,
    pub shown_deg: f64,
    pub was_polar: bool,
}

impl InteractiveOffsetState {
    pub(super) fn new(ids: Vec<u64>, original_offset: XY, pointed: bool, unit: LengthUnit) -> Self {
        let original_offset = exact_nm(original_offset);
        let (r, deg) = cartesian_to_polar(original_offset);
        let shown_x = displayed_length_mm(original_offset[0], unit);
        let shown_y = displayed_length_mm(original_offset[1], unit);
        let shown_r = displayed_length_mm(r, unit);
        let shown_deg = round_6(deg);
        Self {
            ids,
            original_offset,
            pointed,
            unit,
            exact_x: original_offset[0],
            exact_y: original_offset[1],
            shown_x,
            shown_y,
            shown_r,
            shown_deg,
            was_polar: false,
        }
    }
}

/// Format a length in mm using the active user unit (`mm` or `mil`).
pub(super) fn format_offset_len(mm_val: f64, unit: LengthUnit) -> String {
    tool_options::shown(mm_val, unit)
}

/// Value in mm obtained by formatting `mm_val` in the active user unit and reparsing it.
pub(super) fn displayed_length_mm(mm_val: f64, unit: LengthUnit) -> f64 {
    let text = format_offset_len(mm_val, unit);
    eval_offset_length(&text, unit).unwrap_or_else(|_| round_6(mm_val))
}

/// Evaluate a KiCad-style length expression in the active user unit (`unit`), returning mm.
/// Empty input evaluates to `0.0` (`dialog_offset_item.cpp:49-50`); non-empty delegates to the
/// shared KiCad `grammar.lemon` parser (`crate::engine::length_in`).
pub(super) fn eval_offset_length(input: &str, unit: LengthUnit) -> Result<f64, String> {
    if input.trim().is_empty() {
        return Ok(0.0);
    }
    crate::engine::length_in(input, unit)
}

/// Evaluate an angle expression in degrees. Empty input evaluates to `0.0`; non-empty delegates
/// to the shared `crate::engine::angle_expr`.
pub(super) fn eval_offset_angle(input: &str) -> Result<f64, String> {
    if input.trim().is_empty() {
        return Ok(0.0);
    }
    crate::engine::angle_expr(input)
}

const FIRST: &str = "Select the reference point on the item to move. Shift leaves out items, Ctrl the grid, Esc cancels";
const SECOND: &str = "Select the point to define the new offset from. Esc goes back";

/// Round to 6 decimal places (matching `mm` and `format_deg` display precision) and normalize `-0.0` to `0.0`.
pub(super) fn round_6(v: f64) -> f64 {
    let r = (v * 1e6).round() / 1e6;
    if r.abs() < 1e-9 { 0.0 } else { r }
}

/// Round to KiCad's 1 nm board unit and normalize `-0.0` to `0.0`.
pub(super) fn exact_nm(p: XY) -> XY {
    p.map(round_6)
}

/// KiCad `DIALOG_OFFSET_ITEM` `ToPolar`: `(r, angle_deg)` with +Y down (90° is down) and `0°` when `r == 0`.
pub(super) fn cartesian_to_polar(v: XY) -> (f64, f64) {
    let r = v[0].hypot(v[1]);
    let deg = if r == 0.0 { 0.0 } else { v[1].atan2(v[0]).to_degrees() };
    let deg = if deg.abs() < 1e-9 { 0.0 } else { deg };
    (r, deg)
}

/// Inverse of `cartesian_to_polar`, rounded to 1 nm (`DIALOG_OFFSET_ITEM::TransferDataFromWindow`).
pub(super) fn polar_to_cartesian(r: f64, deg: f64) -> XY {
    let rad = deg.to_radians();
    exact_nm([r * rad.cos(), r * rad.sin()])
}

/// Translation vector to apply to the selection so `item_pt` moves to `ref_pt + desired_offset`.
/// Matches KiCad `position_relative_tool.cpp:344-351`:
/// `offsetVector = item_pt - ref_pt`, `toReferencePtVector = ref_pt - item_pt`,
/// `move = toReferencePtVector + desired_offset = desired_offset - original_offset`.
pub(super) fn move_delta(original_offset: XY, desired_offset: XY) -> XY {
    exact_nm([desired_offset[0] - original_offset[0], desired_offset[1] - original_offset[1]])
}

/// Format an angle in degrees cleanly without trailing zeroes or `-0`.
pub(super) fn format_deg(deg: f64) -> String {
    let v = (deg * 1e6).round() / 1e6;
    let v = if v.abs() < 1e-9 { 0.0 } else { v };
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.into() }
}

fn live_offset_message(offset: XY, unit: LengthUnit) -> String {
    let (r, deg) = cartesian_to_polar(offset);
    format!(
        "Offset X: {}, Y: {} ({} @ {}°) — {SECOND}",
        ui::format_coord(offset[0], unit),
        ui::format_coord(offset[1], unit),
        ui::format_coord(r, unit),
        format_deg(deg),
    )
}

impl KicadBloodPane {
    /// Start `pcbnew.PositionRelative.interactiveOffsetTool`.
    pub(super) fn take_interactive_offset(&mut self) -> Result<(), String> {
        if self.board()?.0.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        let (sheet, filter) = self.board()?;
        let prev_selection = sheet.tools.selection.clone();
        let pointed = prev_selection.is_empty();
        let setup: Result<(Vec<u64>, u64), String> = (|| {
            if pointed {
                let (tools, mut pick) = sheet.picking(filter);
                tools.set_mode(Mode::Select);
                tools.asked(&mut pick);
                if let Some(e) = pick.error.take() {
                    return Err(e);
                }
            } else {
                sheet.tools.set_mode(Mode::Select);
            }
            // KiCad `position_relative_tool.cpp:184-194`: abort the entire command if any selected
            // item (or descendant in a selected group/footprint) is locked.
            let locked_removed = sheet.leave_locked(filter)?;
            if locked_removed > 0 {
                return Err(format!(
                    "Cannot offset: {} locked. L unlocks it",
                    if locked_removed == 1 { "1 item is".into() } else { format!("{locked_removed} items are") }
                ));
            }
            sheet.for_pads_their_parts()?;
            let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
            if ids.is_empty() {
                return Err("Select something to offset".into());
            }
            Ok((ids, sheet.doc.revision()))
        })();
        let (ids, revision) = match setup {
            Ok(ok) => ok,
            Err(e) => {
                sheet.tools.selection = prev_selection;
                return Err(e);
            }
        };
        let selection_hash = Self::selection_fingerprint(&ids);
        self.begin_wait(Waits::InteractiveOffset(InteractiveOffsetPick {
            pointed,
            item_pt: None,
            held: None,
            revision,
            selection_hash,
        }));
        self.message = Some(FIRST.into());
        Ok(())
    }

    /// Return to Pick 1 with the same selection after dialog OK or Cancel
    /// (`position_relative_tool.cpp:350-384`), refreshing `revision` so subsequent offsets work.
    pub(super) fn rearm_interactive_offset(&mut self, pointed: bool, done_msg: Option<&str>) {
        let Ok((sheet, _)) = self.board() else { return };
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        if ids.is_empty() {
            return;
        }
        let revision = sheet.doc.revision();
        let selection_hash = Self::selection_fingerprint(&ids);
        self.begin_wait(Waits::InteractiveOffset(InteractiveOffsetPick {
            pointed,
            item_pt: None,
            held: None,
            revision,
            selection_hash,
        }));
        self.message = Some(match done_msg {
            Some(msg) if !msg.is_empty() => format!("{msg}. {FIRST}"),
            _ => FIRST.into(),
        });
    }

    /// After PCB Undo/Redo, reset an active `Waits::InteractiveOffset` to Pick 1 with refreshed
    /// revision if the exact selection is still live and unlocked; otherwise cancel cleanly
    /// (`position_relative_tool.cpp:433-442`).
    pub(super) fn sync_interactive_offset_after_history(&mut self) {
        let Some(Waits::InteractiveOffset(pick)) = self.placing else { return };
        let Ok((sheet, filter)) = self.board() else {
            self.drop_origin();
            return;
        };
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        if ids.is_empty() || Self::selection_fingerprint(&ids) != pick.selection_hash {
            self.drop_origin();
            return;
        }
        let prev_selection = sheet.tools.selection.clone();
        let locked = match sheet.leave_locked(filter) {
            Ok(n) => n > 0,
            Err(_) => true,
        };
        sheet.tools.selection = prev_selection;
        if locked {
            self.drop_origin();
            return;
        }
        self.rearm_interactive_offset(pick.pointed, None);
    }

    /// Pointer moved or clicked during `Waits::InteractiveOffset`.
    pub(super) fn aim_interactive_offset(
        &mut self,
        mut pick: InteractiveOffsetPick,
        raw: XY,
        at: XY,
        click: bool,
    ) -> Result<(), String> {
        let unit = self.ui.status_bar.unit();
        let sheet = self.board()?.0;
        let selected: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        if sheet.doc.revision() != pick.revision
            || sheet.doc.behind()?
            || Self::selection_fingerprint(&selected) != pick.selection_hash
            || selected.is_empty()
        {
            self.drop_origin();
            return Err("Interactive offset cancelled: selection or board changed".into());
        }
        let Some(item_pt) = pick.item_pt else {
            if click {
                pick.item_pt = Some(at);
                pick.held = Some(raw);
                sheet.axis = Some([at, at]);
                self.placing = Some(Waits::InteractiveOffset(pick));
                self.message = Some(SECOND.into());
            }
            return Ok(());
        };
        sheet.view.magnet = Some(at);
        sheet.axis = Some([at, item_pt]);
        let original_offset = exact_nm([item_pt[0] - at[0], item_pt[1] - at[1]]);
        if !click {
            self.message = Some(live_offset_message(original_offset, unit));
            return Ok(());
        }
        // Second click (or drag release): clear picker overlay and open the Offset Item modal.
        (sheet.view.magnet, sheet.axis) = (None, None);
        self.placing = None;
        self.message = None;
        self.open_interactive_offset(selected, original_offset, pick.pointed)
    }

    /// Mouse button released: after a drag (> 4 px from pick 1), treat release as pick 2
    /// (matching KiCad `position_relative_tool.cpp:337` and `mirror_axis::drop_axis`).
    pub(super) fn drop_interactive_offset(&mut self, raw: XY, mods: Mods) -> bool {
        let Some(Waits::InteractiveOffset(mut pick)) = self.placing else { return false };
        let Some(held) = pick.held.take() else { return true };
        self.placing = Some(Waits::InteractiveOffset(pick));
        let Ok((sheet, _)) = self.board() else { return true };
        let far = (raw[0] - held[0]).hypot(raw[1] - held[1]) * sheet.view.px_per_mm() > 4.;
        if far {
            let at = sheet.aimed(raw, mods);
            let done = self.aim_interactive_offset(pick, raw, at, true);
            self.say(done);
        }
        true
    }

    /// Esc during pick 2 steps back to pick 1 (matching `position_relative_tool.cpp:304-310`).
    pub(super) fn step_back_interactive_offset(&mut self) -> bool {
        let Some(Waits::InteractiveOffset(pick)) =
            self.placing.filter(|w| matches!(w, Waits::InteractiveOffset(p) if p.item_pt.is_some()))
        else {
            return false;
        };
        self.placing = Some(Waits::InteractiveOffset(InteractiveOffsetPick {
            pointed: pick.pointed,
            item_pt: None,
            held: None,
            revision: pick.revision,
            selection_hash: pick.selection_hash,
        }));
        self.message = Some(FIRST.into());
        if let Ok(sheet) = self.sheet() {
            sheet.axis = None;
        }
        self.sync();
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::engine::LengthUnit;
    use super::{
        cartesian_to_polar, eval_offset_angle, eval_offset_length, exact_nm, format_deg, move_delta, polar_to_cartesian,
    };

    #[test]
    fn polar_cartesian_round_trips_and_handles_zero_and_quadrants() {
        assert_eq!(cartesian_to_polar([0.0, 0.0]), (0.0, 0.0));
        assert_eq!(polar_to_cartesian(0.0, 45.0), [0.0, 0.0]);

        let (r, deg) = cartesian_to_polar([3.0, 4.0]);
        assert!((r - 5.0).abs() < 1e-9);
        assert!((deg - 53.130102354).abs() < 1e-6);
        assert_eq!(polar_to_cartesian(r, deg), [3.0, 4.0]);

        // +Y is down -> 90° is down.
        let (r2, deg2) = cartesian_to_polar([0.0, 10.0]);
        assert_eq!(r2, 10.0);
        assert_eq!(deg2, 90.0);
        assert_eq!(polar_to_cartesian(10.0, 90.0), [0.0, 10.0]);

        // Negative quadrant (-5, -5) -> -135°.
        let (r3, deg3) = cartesian_to_polar([-5.0, -5.0]);
        assert!((r3 - 50.0_f64.sqrt()).abs() < 1e-9);
        assert!((deg3 - (-135.0)).abs() < 1e-9);
        assert_eq!(polar_to_cartesian(r3, deg3), [-5.0, -5.0]);
    }

    #[test]
    fn move_delta_matches_kicad_relative_offset_formula() {
        // item_pt = (20, 15), ref_pt = (10, 10) => original_offset = (10, 5).
        let orig = exact_nm([20.0 - 10.0, 15.0 - 10.0]);
        assert_eq!(orig, [10.0, 5.0]);
        // User changes Offset X to 15, keeping Y = 5 -> selection shifts (+5, 0).
        assert_eq!(move_delta(orig, [15.0, 5.0]), [5.0, 0.0]);
        // User sets Offset (0, 0) -> item_pt lands directly on ref_pt -> shifts (-10, -5).
        assert_eq!(move_delta(orig, [0.0, 0.0]), [-10.0, -5.0]);
        // Unchanged offset -> zero move.
        assert_eq!(move_delta(orig, orig), [0.0, 0.0]);
        // Same-point pick (item_pt == ref_pt) -> original_offset = (0, 0), desired = (2.5, -1.25).
        assert_eq!(move_delta([0.0, 0.0], [2.5, -1.25]), [2.5, -1.25]);
        // KiCad control: item (13, 14), reference (10, 10) -> original (3, 4), desired polar 5 mm @ 90° -> move (-3, +1).
        let orig2 = exact_nm([13.0 - 10.0, 14.0 - 10.0]);
        assert_eq!(orig2, [3.0, 4.0]);
        assert_eq!(move_delta(orig2, polar_to_cartesian(5.0, 90.0)), [-3.0, 1.0]);
    }

    #[test]
    fn format_deg_strips_trailing_zeros_and_negative_zero() {
        assert_eq!(format_deg(-0.0), "0");
        assert_eq!(format_deg(90.0), "90");
        assert_eq!(format_deg(-45.5), "-45.5");
        assert_eq!(format_deg(53.130102354), "53.130102");
    }

    #[test]
    fn offset_expr_evaluates_empty_units_and_arithmetic() {
        // Empty -> 0 (KiCad dialog_offset_item.cpp:49-50).
        assert_eq!(eval_offset_length("", LengthUnit::Mm).unwrap(), 0.0);
        assert_eq!(eval_offset_length("   ", LengthUnit::Mil).unwrap(), 0.0);
        assert_eq!(eval_offset_angle("").unwrap(), 0.0);
        // Active unit mm vs mils (KiCad numeric_evaluator.cpp:451-499).
        assert!((eval_offset_length("100", LengthUnit::Mm).unwrap() - 100.0).abs() < 1e-9);
        assert!((eval_offset_length("100", LengthUnit::Mil).unwrap() - 2.54).abs() < 1e-9);
        assert_eq!(eval_offset_length("0.1", LengthUnit::In), Ok(2.54));
        assert_eq!(eval_offset_length("0.1 + 1mm", LengthUnit::In), Ok(3.54));
        assert!((eval_offset_length("100mm", LengthUnit::Mil).unwrap() - 100.0).abs() < 1e-9);
        assert!((eval_offset_length("100mil", LengthUnit::Mm).unwrap() - 2.54).abs() < 1e-9);
        assert!((eval_offset_length("100mil", LengthUnit::Mil).unwrap() - 2.54).abs() < 1e-9);
        // Mixed-unit arithmetic and scalar multiplication in mils & mm modes.
        assert!((eval_offset_length("3+2", LengthUnit::Mm).unwrap() - 5.0).abs() < 1e-9);
        assert!((eval_offset_length("100 + 1mm", LengthUnit::Mil).unwrap() - 3.54).abs() < 1e-9);
        assert!((eval_offset_length("100 * 2", LengthUnit::Mil).unwrap() - 5.08).abs() < 1e-9);
        assert!((eval_offset_length("(10 - 4) / 2", LengthUnit::Mm).unwrap() - 3.0).abs() < 1e-9);
        assert!((eval_offset_angle("90+45").unwrap() - 135.0).abs() < 1e-9);
        // KiCad grammar.lemon unit & unary precedence (%left PLUS MINUS < %right UNIT < %left DIVIDE MULT):
        assert!((eval_offset_length("3/2in", LengthUnit::Mm).unwrap() - 38.1).abs() < 1e-9);
        assert!((eval_offset_length("3/2in/2", LengthUnit::Mm).unwrap() - 19.05).abs() < 1e-9);
        assert!((eval_offset_length("8/2*2in", LengthUnit::Mm).unwrap() - 203.2).abs() < 1e-9);
        assert!((eval_offset_length("3/-2in", LengthUnit::Mm).unwrap() - (-3.0 / 50.8)).abs() < 1e-6);
        assert!((eval_offset_length("3/(-2)in", LengthUnit::Mm).unwrap() - (-38.1)).abs() < 1e-9);
        assert!((eval_offset_length("3/-2*2", LengthUnit::Mm).unwrap() - (-0.75)).abs() < 1e-9);
        assert!((eval_offset_length("8/-2*2", LengthUnit::Mm).unwrap() - (-2.0)).abs() < 1e-9);
        assert!((eval_offset_length("8/(-2)*2", LengthUnit::Mm).unwrap() - (-8.0)).abs() < 1e-9);
        assert!((eval_offset_length("2--3", LengthUnit::Mm).unwrap() - 5.0).abs() < 1e-9);
        assert!((eval_offset_length("100/4mil", LengthUnit::Mm).unwrap() - 0.635).abs() < 1e-9);
        assert!((eval_offset_length("10/2mm", LengthUnit::Mil).unwrap() - 5.0).abs() < 1e-9);
        assert!((eval_offset_length("1in/2", LengthUnit::Mm).unwrap() - 12.7).abs() < 1e-9);
        assert!((eval_offset_length("(1+2)in", LengthUnit::Mm).unwrap() - 76.2).abs() < 1e-9);
        assert!((eval_offset_length("(100+50)mil", LengthUnit::Mm).unwrap() - 3.81).abs() < 1e-9);
        assert!((eval_offset_length("100thou", LengthUnit::Mm).unwrap() - 2.54).abs() < 1e-9);
        assert!((eval_offset_length("1,5", LengthUnit::Mm).unwrap() - 1.5).abs() < 1e-9);
        assert!((eval_offset_angle("7200").unwrap() - 7200.0).abs() < 1e-9);
        // Non-ASCII trailing characters in angle field must not panic on UTF-8 boundaries.
        assert!(eval_offset_angle("90´´").is_err());
        assert!(eval_offset_angle("90 x€").is_err());
        assert!(eval_offset_length("1 / 0", LengthUnit::Mm).is_err());
        assert!(eval_offset_length("abc", LengthUnit::Mm).is_err());
    }
}
