//! Length tuning for the person: the settings of the tool and of a pattern on the board in one form, and the
//! keys that make meanders higher or wider by a step.
use super::*;
use crate::editors::tune::{Kind as Tunes, Meander, Placed, Tuned};

const STEP: f64 = 0.05;
const BY: &str = "Tune by";
const LENGTH: &str = "Target length (0 = as long as there is room)";
const DELAY: &str = "Target delay in ps (0 = as long as there is room)";
const SKEW: &str = "Target skew";
const OVER: &str = "Override custom rules";
const LEAST: &str = "Min amplitude";
const MOST: &str = "Max amplitude";
const SPACING: &str = "Min spacing";
const CORNERS: &str = "Corners";
const RADIUS: &str = "Corner radius in %";
const ONE_SIDE: &str = "Single-sided";

#[derive(Default)]
pub(super) struct TuningForm {
    /// The one that is changed. Without, the form is for the tool.
    was: Option<Placed>,
    kind: Tunes,
    meander: Meander,
    /// The rule that sets the length.
    rule: String,
}

/// The project of a board, where there is one that can be read.
pub(in super::super) fn project_of(board: &Path) -> Option<serde_json::Value> {
    crate::engine::jsonc::parse(&std::fs::read(board.with_extension("kicad_pro")).ok()?).ok()
}

/// What the status bar says of what the tool has found or makes.
pub(in super::super) fn said(t: &Tuned, makes: bool, mm: &dyn Fn(f64) -> String) -> String {
    let net = crate::engine::net_shown(&t.net);
    if let Some(why) = &t.why {
        return format!("{net}  {}  {why}", mm(t.now));
    }
    if !makes {
        return format!("{net}  {}  Click where the meanders start", mm(t.now));
    }
    if t.status.is_empty() {
        return format!("{net}  Point at where the meanders end");
    }
    let goal = match (t.goal, t.late) {
        (Some(goal), Some(late)) => format!(" of {} ({late:.3} ps)", mm(goal)),
        (Some(goal), None) => format!(" of {}", mm(goal)),
        _ => String::new(),
    };
    let rule = if t.rule.is_empty() { String::new() } else { format!(" by rule {}", t.rule) };
    let end = if t.track != 0 && t.bends > 0 { "  Click to end" } else if t.bends == 0 { "  No meanders fit here" } else { "" };
    let how = if t.goal.is_none() { String::new() } else { format!(", {}", t.said()) };
    format!("{net}  {}{goal}{rule}{how}{end}", mm(t.then))
}

/// One step on. Two runs keep their clearance, and a meander its least height.
fn stepped(now: &Meander, track: &Tuned, spacing: bool, up: bool) -> f64 {
    let (now, least) = if spacing { (now.spacing, (track.width + track.gap).max(2. * track.width)) } else { (now.most, now.least) };
    let next = ((now + if up { STEP } else { -STEP }) * 1e6).round() / 1e6;
    next.max(least)
}

impl Form {
    fn lay_out_tuning(&mut self) {
        let TuningForm { kind, meander: m, rule, .. } = &self.tuning;
        let (kind, m, rule) = (*kind, *m, rule.clone());
        self.head(kind.label());
        if !rule.is_empty() {
            self.head(&format!("The rule {rule} sets the {}", if kind == Tunes::Skew { "skew" } else { "length" }));
        }
        if kind == Tunes::Skew {
            self.text(SKEW, self.fmt_len(m.target));
        } else {
            self.one(BY, "length", ["delay".to_owned()]);
            if let Some(Field { value: Value::One(_, at), .. }) = self.fields.last_mut() {
                *at = usize::from(m.timed);
            }
            self.text(LENGTH, self.fmt_len(m.target));
            self.when(BY, 0);
            self.text(DELAY, crate::editors::sexpr::num(m.late).text());
            self.when(BY, 1);
        }
        self.active = self.fields.len() - 1 - usize::from(kind != Tunes::Skew && !m.timed);
        self.tick(OVER, m.over);
        for (name, v) in [(LEAST, m.least), (MOST, m.most), (SPACING, m.spacing)] {
            self.text(name, self.fmt_len(v));
        }
        self.one(CORNERS, "rounded", ["cut".to_owned()]);
        if let Some(Field { value: Value::One(_, at), .. }) = self.fields.last_mut() {
            *at = usize::from(!m.round);
        }
        self.text(RADIUS, crate::editors::sexpr::num(m.radius).text());
        self.tick(ONE_SIDE, m.one_side);
    }
    /// The settings that the form asks for.
    fn tuning_asked(&self) -> Result<Meander, String> {
        let was = &self.tuning.meander;
        let plain = |name: &str, unit: &str| {
            let text = self.typed(name)?.trim();
            text.strip_suffix(unit).unwrap_or(text).trim().parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("{name}: enter a number"))
        };
        // What is not touched stays as it is to the last digit.
        let long = |name: &str, was: f64| if self.typed(name)? == self.fmt_len(was) { Ok(was) } else { self.long(name) };
        let mut new = Meander {
            over: self.is(OVER), least: long(LEAST, was.least)?, most: long(MOST, was.most)?, spacing: long(SPACING, was.spacing)?,
            round: self.index(CORNERS) == 0, radius: plain(RADIUS, "%")?, one_side: self.is(ONE_SIDE), ..*was
        };
        if self.tuning.kind == Tunes::Skew {
            new.target = long(SKEW, was.target)?;
        } else {
            new.timed = self.index(BY) == 1;
            if new.timed { new.late = plain(DELAY, "ps")? } else { new.target = long(LENGTH, was.target)? }
            if new.target < 0. {
                return Err("The length cannot be less than zero".into());
            }
        }
        new.check()?;
        Ok(new)
    }
    pub(super) fn tuning_said(&self) -> Result<String, String> {
        let new = self.tuning_asked()?;
        if self.tuning.was.is_some() && new == self.tuning.meander {
            return Err("Nothing to change yet".into());
        }
        let goal = match (self.tuning.kind, new.timed) {
            _ if !self.tuning.rule.is_empty() && !new.over => format!("As the rule {} says", self.tuning.rule),
            (Tunes::Skew, _) => format!("Skew {}", self.fmt_len(new.target)),
            (_, true) if new.late > 0. => format!("Delay {} ps", new.late),
            (_, false) if new.target > 0. => format!("Length {}", self.fmt_len(new.target)),
            _ => "As long as there is room".into(),
        };
        Ok(format!("{goal}, amplitude {} to {}, spacing {}", self.fmt_len(new.least), self.fmt_len(new.most), self.fmt_len(new.spacing)))
    }
}

impl KicadBloodPane {
    pub(in super::super) fn step_meanders(&mut self, spacing: bool, up: bool) -> Result<(), String> {
        let unit = self.ui.status_bar.unit();
        let tools = &mut self.board()?.0.tools;
        let next = stepped(tools.tune.now(), tools.tuned().ok_or("Point at a track to tune first")?, spacing, up);
        let (opt, what) = if spacing {
            tools.tune.now_mut().spacing = next;
            (Opt::BumpSpacing, "Spacing")
        } else {
            tools.tune.now_mut().most = next;
            (Opt::BumpHeight, "Max amplitude")
        };
        self.message = Some(format!("{what} of the meanders: {}", opt.value(tools, unit)));
        self.keep_tuning()?;
        self.guide_on()
    }
    /// How meanders look goes into the project, as in KiCad. A board without one has nowhere to keep it.
    fn keep_tuning(&mut self) -> Result<(), String> {
        let sheet = self.board()?.0;
        let file = sheet.doc.path().with_extension("kicad_pro");
        let Some(mut project) = project_of(sheet.doc.path()) else { return Ok(()) };
        if sheet.tools.tune.put_down(&mut project) {
            let text = serde_json::to_string_pretty(&project).map_err(|e| e.to_string())?;
            crate::engine::write_atomic(&file, format!("{text}\n").as_bytes()).map_err(|e| format!("{}: {e}", file.display()))?;
        }
        Ok(())
    }
    pub(in super::super) fn open_tune_settings(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Length Tuning Settings is only available in the PCB Editor.".into());
        }
        if self.open_tuning_at()? {
            return Ok(());
        }
        let unit = self.ui.status_bar.unit();
        let sheet = self.board()?.0;
        if !sheet.tools.tune.known {
            sheet.tools.tune.take_up(&project_of(sheet.doc.path()).unwrap_or_default());
        }
        let spec = sheet.tools.tune;
        let rule = sheet.tools.tuned().map(|t| t.rule.clone()).unwrap_or_default();
        let tuning = TuningForm { was: None, kind: spec.kind, meander: *spec.now(), rule };
        let mut form = Form { unit, tuning, ..Form::new(Kind::TuneSettings, sheet.doc.path().to_owned(), sheet.doc.revision()) };
        form.lay_out_tuning();
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }
    /// The form of the tuning pattern that is selected. False when there is none.
    pub(super) fn open_tuning_at(&mut self) -> Result<bool, String> {
        let unit = self.ui.status_bar.unit();
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Ok(false);
        }
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        let Some(placed) = sheet.doc.tuning_at(&ids)? else { return Ok(false) };
        let tuning = TuningForm { kind: placed.kind, meander: placed.meander, rule: placed.rule.clone(), was: Some(placed) };
        let mut form = Form { unit, tuning, ..Form::new(Kind::TuneSettings, sheet.doc.path().to_owned(), sheet.doc.revision()) };
        form.lay_out_tuning();
        form.settle();
        self.bulk = Some(form);
        Ok(true)
    }
    pub(super) fn apply_tune_settings(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else { return Ok(()) };
        let new = form.tuning_asked()?;
        let summary = form.tuning_said()?;
        if let Some(was) = &form.tuning.was {
            let edit = Edit::Retune { ids: was.ids.clone(), pattern: was.with(&new).compact() };
            self.apply(&[edit])?;
            self.message = Some(format!("Tuning pattern changed: {summary}"));
            return Ok(());
        }
        let sheet = self.board()?.0;
        *sheet.tools.tune.now_mut() = new;
        self.keep_tuning()?;
        self.guide_on()?;
        self.message = Some(format!("Length tuning settings: {summary}"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::*;
    use crate::editors::tune::TuneSpec;
    use core::prelude::v1::test;

    #[test]
    fn steps_stop_where_there_is_no_room() {
        let track = |width, gap| Tuned { width, gap, ..Tuned::default() };
        let spec = |spacing, most| Meander { spacing, most, ..Meander::default() };
        let thin = track(0.2, 0.3);
        assert_eq!([(true, true), (true, false), (false, true), (false, false)].map(|(s, up)| stepped(&spec(0.6, 1.), &thin, s, up)), [0.65, 0.55, 1.05, 0.95]);
        assert_eq!(stepped(&spec(0.52, 1.), &thin, true, false), 0.5);
        assert_eq!(stepped(&spec(0.6, 0.2), &thin, false, false), 0.2);
        // Thicker than its clearance.
        assert_eq!(stepped(&spec(0.8, 1.), &track(0.4, 0.2), true, false), 0.8);
        // One that is too close already goes to the least there is.
        assert_eq!(stepped(&spec(0.6, 1.), &track(0.5, 0.2), true, true), 1.);
    }

    #[test]
    fn the_form_changes_a_pattern_and_the_tool() {
        let laid = |kind, meander, was, rule: &str| {
            let mut form = Form { tuning: TuningForm { was, kind, meander, rule: rule.into() }, ..blank(Kind::TuneSettings) };
            form.lay_out_tuning();
            form
        };
        for kind in Tunes::ALL {
            let mut spec = TuneSpec { kind, ..TuneSpec::default() };
            spec.now_mut().target = 1.2345678;
            let placed = Placed::read(&spec.pattern("u", [0.; 2], [9., 0.]), vec![1]).unwrap();
            let mut form = laid(kind, placed.meander, Some(placed.clone()), "");
            assert_eq!(form.tuning_said().unwrap_err(), "Nothing to change yet");
            assert_eq!(form.tuning_asked().unwrap(), placed.meander);
            set(&mut form, MOST, "2");
            set(&mut form, CORNERS, "cut");
            set(&mut form, RADIUS, "50 %");
            set(&mut form, if kind == Tunes::Skew { SKEW } else { LENGTH }, "20 mil");
            let new = form.tuning_asked().unwrap();
            assert_eq!((new.most, new.round, new.radius), (2., false, 50.));
            assert!((new.target - 0.508).abs() < 1e-9 && form.tuning_said().is_ok());
            set(&mut form, LEAST, "3");
            assert!(form.tuning_asked().unwrap_err().contains("least height"));
        }
        let mut form = laid(Tunes::Single, Meander::default(), None, "Long");
        assert!(form.tuning_said().unwrap().starts_with("As the rule Long says"));
        set(&mut form, BY, "delay");
        set(&mut form, DELAY, "140 ps");
        form.set_tick(OVER, true);
        let new = form.tuning_asked().unwrap();
        assert!(new.timed && new.over && new.late == 140. && form.tuning_said().unwrap().starts_with("Delay 140 ps"));
        set(&mut form, DELAY, "long");
        assert!(form.tuning_asked().is_err());
    }
}
