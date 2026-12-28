//! The keys that make tuning bumps wider or higher by one step, as KiCad's length tuner has them.
use super::*;
use crate::editors::tune::{TuneSpec, Tuned};

const STEP: f64 = 0.05;
const LOWEST: f64 = 0.2;

/// One step on. Two runs keep their clearance, and stay as far apart as our bumps need.
fn stepped(now: &TuneSpec, track: &Tuned, spacing: bool, up: bool) -> f64 {
    let (now, least) = if spacing { (now.spacing, (track.width + track.gap).max(2. * track.width)) } else { (now.height, LOWEST) };
    let next = ((now + if up { STEP } else { -STEP }) * 1e6).round() / 1e6;
    next.max(least)
}

impl KicadBloodPane {
    pub(super) fn step_bumps(&mut self, spacing: bool, up: bool) -> Result<(), String> {
        let mils = self.ui.status_bar.use_mils;
        let tools = &mut self.board()?.0.tools;
        let next = stepped(&tools.tune, tools.tuned().ok_or("Point at a track to tune first")?, spacing, up);
        let (opt, what) = if spacing {
            tools.tune.spacing = next;
            (Opt::BumpSpacing, "Spacing")
        } else {
            tools.tune.height = next;
            (Opt::BumpHeight, "Height")
        };
        self.message = Some(format!("{what} of the bumps: {}", opt.value(tools, mils)));
        self.guide_on()
    }
}

#[cfg(test)]
mod tests {
    use super::{TuneSpec, Tuned, stepped};
    use core::prelude::v1::test;

    #[test]
    fn steps_stop_where_there_is_no_room() {
        let track = |width, gap| Tuned { width, gap, ..Tuned::default() };
        let spec = |spacing, height| TuneSpec { spacing, height, ..TuneSpec::default() };
        let thin = track(0.2, 0.3);
        assert_eq!([(true, true), (true, false), (false, true), (false, false)].map(|(s, up)| stepped(&spec(0.6, 1.), &thin, s, up)), [0.65, 0.55, 1.05, 0.95]);
        assert_eq!(stepped(&spec(0.52, 1.), &thin, true, false), 0.5);
        assert_eq!(stepped(&spec(0.6, 0.2), &thin, false, false), 0.2);
        // Thicker than its clearance.
        assert_eq!(stepped(&spec(0.8, 1.), &track(0.4, 0.2), true, false), 0.8);
        // One that is too close already goes to the least there is.
        assert_eq!(stepped(&spec(0.6, 1.), &track(0.5, 0.2), true, true), 1.);
    }
}
