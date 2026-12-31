//! The key of a drawing tool also starts at the cursor, as KiCad's `TOOL_MANAGER::PrimeTool` has it, unless
//! "First hotkey selects tool" is on in the preferences. From a toolbar, a menu or the palette a tool is only taken up.
use super::*;
use serde_json::{Value, json};

/// The tools that KiCad starts with their key. Those that ask for something first, as a label for its text, do so
/// however they are taken up.
fn starts(command: Command) -> bool {
    use Command::*;
    matches!(command, Wire | Bus | Junction | NoConnect | Route | RoutePair | TuneLength | TunePair | TuneSkew | Zone | RuleArea | Line | Dimension)
}
/// `input.immediate_actions` of what is kept here, or else of KiCad's `kicad_common.json`. It is on in a new KiCad.
fn immediate(own: &Value, kicad: &Value) -> bool {
    own["immediate_actions"].as_bool().or_else(|| kicad["input"]["immediate_actions"].as_bool()).unwrap_or(true)
}
fn of_kicad() -> Value {
    if cfg!(test) {
        return Value::Null;
    }
    let file = crate::engine::kicad_settings().map(|d| d.join("kicad_common.json"));
    file.and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
/// Whether the key clicks too: the tool was in hand already, or a first key starts at once. What was being drawn is
/// only given up.
fn clicks(command: Command, before: &Mode, busy: bool, now: &Mode, immediate: bool) -> bool {
    starts(command) && !busy && *now != Mode::Select && (immediate || before == now)
}

impl KicadBloodPane {
    fn starts_at_once(&mut self) -> bool {
        *self.immediate_keys.get_or_insert_with(|| immediate(&choices::load("keys"), &of_kicad()))
    }
    pub(super) fn run_by_key(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.sheet().ok().map(|s| (s.tools.mode().clone(), s.tools.busy()));
        self.run(command, window, cx);
        let Some((before, busy)) = before else { return };
        let immediate = self.starts_at_once();
        let Ok(sheet) = self.sheet() else { return };
        // Before the mouse has been over the drawing there is no place to start at.
        if sheet.view.cursor.is_none() || sheet.tools.busy() || !clicks(command, &before, busy, sheet.tools.mode(), immediate) {
            return;
        }
        // KiCad takes the cursor for the click, which is on the grid. What is to be tuned is under the mouse.
        let place = if matches!(command, Command::Route | Command::RoutePair) { Place::Cursor } else { Place::Mouse };
        let done = self.click_from(false, place, cx);
        self.say(done);
        cx.notify();
    }
    pub(super) fn turn_first_key(&mut self) {
        let on = !self.starts_at_once();
        self.immediate_keys = Some(on);
        choices::save("keys", &json!({ "immediate_actions": on }));
        self.message = Some(if on { "The key of a tool starts at the cursor" } else { "The first key only selects the tool" }.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_key_starts_unless_it_is_only_to_select() {
        use Command::*;
        let (idle, route) = (Mode::Select, Mode::Route);
        assert!(clicks(Route, &idle, false, &route, true));
        assert!(!clicks(Route, &idle, false, &route, false));
        // The second time it starts in any case.
        assert!(clicks(Route, &route, false, &route, false));
        // A track in hand is given up and no new one started.
        assert!(!clicks(Route, &route, true, &route, true));
        // The tool was refused, or the key is of something else.
        assert!(!clicks(Route, &idle, false, &idle, true));
        assert!(!clicks(Measure, &idle, false, &Mode::Measure, true) && !clicks(Move, &idle, false, &route, true));
    }
    #[test]
    fn the_preference_is_kicads() {
        let kicad = |on: bool| json!({ "input": { "immediate_actions": on } });
        assert!(immediate(&Value::Null, &Value::Null) && immediate(&Value::Null, &kicad(true)));
        assert!(!immediate(&Value::Null, &kicad(false)));
        // What is set here goes before it.
        assert!(immediate(&json!({ "immediate_actions": true }), &kicad(false)));
        assert!(!immediate(&json!({ "immediate_actions": false }), &kicad(true)));
    }
}
