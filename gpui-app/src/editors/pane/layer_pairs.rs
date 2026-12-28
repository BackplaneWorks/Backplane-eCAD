//! KiCad's Set Layer Pair: the two copper layers that `V` goes between, and the presets that `Shift+V` goes through.
//! The presets are in the project file, under `board.layer_pairs`, as KiCad writes them.
use super::*;
use crate::editors::board_setup::{change_project, project_of};
use serde_json::json;

const TOP: &str = "Top layer";
const BOTTOM: &str = "Bottom layer";
const ADD: &str = "Keep this pair as a preset";
const USED: &str = "used";
const LEFT: &str = "left out";
const GONE: &str = "delete it";
const PATH: &str = "/board/layer_pairs";

type Two = [String; 2];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Preset {
    pair: Two,
    on: bool,
    name: Option<String>,
}
/// Whichever is on top, as in KiCad.
fn same(a: &Two, b: &Two) -> bool {
    a == b || a[0] == b[1] && a[1] == b[0]
}
fn shown(pair: &Two, name: Option<&str>) -> String {
    let layers = pair.join(" / ");
    name.filter(|n| !n.is_empty()).map_or(layers.clone(), |n| format!("{layers} ({n})"))
}
/// The number of a copper layer in the project file, whatever it is in the board.
fn number(layer: &str) -> Option<i64> {
    match layer {
        "F.Cu" => Some(0),
        "B.Cu" => Some(2),
        _ => layer.strip_prefix("In")?.strip_suffix(".Cu")?.parse::<i64>().ok().filter(|n| (1..=30).contains(n)).map(|n| 2 * n + 2),
    }
}
fn layer(number: i64) -> Option<String> {
    match number {
        0 => Some("F.Cu".into()),
        2 => Some("B.Cu".into()),
        n if n % 2 == 0 && (4..=62).contains(&n) => Some(format!("In{}.Cu", n / 2 - 1)),
        _ => None,
    }
}
fn read(project: &serde_json::Value) -> Vec<Preset> {
    let mut out: Vec<Preset> = vec![];
    for v in project.pointer(PATH).and_then(|v| v.as_array()).into_iter().flatten() {
        let end = |key: &str| v[key].as_i64().and_then(layer);
        let (Some(a), Some(b)) = (end("topLayer"), end("bottomLayer")) else { continue };
        let new = Preset { pair: [a, b], on: v["enabled"].as_bool().unwrap_or(true), name: v["name"].as_str().map(str::to_owned) };
        // KiCad keeps the first of two that are the same.
        if !out.iter().any(|p| same(&p.pair, &new.pair)) {
            out.push(new);
        }
    }
    out
}
fn written(presets: &[Preset]) -> serde_json::Value {
    let one = |p: &Preset| {
        let mut v = json!({ "bottomLayer": number(&p.pair[1]), "enabled": p.on, "topLayer": number(&p.pair[0]) });
        if let Some(name) = &p.name {
            v["name"] = json!(name);
        }
        v
    };
    presets.iter().map(one).collect()
}
/// What `Shift+V` goes through: the pair last chosen that is no preset, and then the presets on this board.
fn round(manual: Option<&Two>, presets: &[Preset], copper: &[String]) -> Vec<(Two, Option<String>)> {
    let has = |p: &Two| p.iter().all(|l| copper.contains(l));
    let on = || presets.iter().filter(|p| p.on && has(&p.pair));
    let own = manual.filter(|m| has(m) && !on().any(|p| same(&p.pair, m))).map(|m| (m.clone(), Some("chosen by hand".into())));
    own.into_iter().chain(on().map(|p| (p.pair.clone(), p.name.clone()))).collect()
}
/// The pair that stays in the round by hand once `now` is chosen.
fn by_hand(before: Option<Two>, now: &Two, presets: &[Preset]) -> Option<Two> {
    if presets.iter().any(|p| p.on && same(&p.pair, now)) {
        before.filter(|m| !presets.iter().any(|p| same(&p.pair, m)))
    } else {
        Some(now.clone())
    }
}

/// What the form was opened with.
#[derive(Default)]
pub(super) struct Pairs {
    presets: Vec<Preset>,
}
impl Pairs {
    fn title(&self, i: usize) -> String {
        format!("{}. {}", i + 1, self.presets[i].pair.join(" / "))
    }
    fn name(i: usize) -> String {
        format!("Name of {}", i + 1)
    }
}

impl Form {
    fn lay_out_pairs(&mut self, now: &Two, presets: Vec<Preset>, copper: &[String]) {
        self.head("Switched between by V");
        for (name, layer) in [(TOP, &now[0]), (BOTTOM, &now[1])] {
            let at = copper.iter().position(|l| l == layer).unwrap_or(0);
            self.fields.push(Field::new(name, Value::One(copper.to_vec(), at)));
        }
        self.tick(ADD, false);
        self.pairs = Pairs { presets };
        if !self.pairs.presets.is_empty() {
            self.head("Presets, which Shift+V goes through");
        }
        for i in 0..self.pairs.presets.len() {
            let on = self.pairs.presets[i].on;
            self.fields.push(Field::new(self.pairs.title(i), Value::One([USED, LEFT, GONE].map(String::from).to_vec(), usize::from(!on))));
            let name = self.pairs.presets[i].name.clone().unwrap_or_default();
            self.text(&Pairs::name(i), name);
        }
        self.active = 1;
    }
    /// The one of a list that is at hand, the first as well.
    fn at_hand(&self, name: &str) -> Result<&str, String> {
        let found = self.fields.iter().find(|f| f.name == name).and_then(|f| if let Value::One(all, i) = &f.value { all.get(*i) } else { None });
        found.map(String::as_str).ok_or_else(|| format!("{name} is missing"))
    }
    fn chosen_pairs(&self) -> Result<(Two, Vec<Preset>), String> {
        let now = [self.at_hand(TOP)?.to_owned(), self.at_hand(BOTTOM)?.to_owned()];
        let mut presets = vec![];
        for (i, p) in self.pairs.presets.iter().enumerate() {
            let how = self.at_hand(&self.pairs.title(i))?;
            if how == GONE {
                continue;
            }
            let name = Some(self.typed(&Pairs::name(i))?.to_owned()).filter(|n| !n.is_empty() || p.name.is_some());
            presets.push(Preset { pair: p.pair.clone(), on: how == USED, name });
        }
        if self.is(ADD) && !presets.iter().any(|p| same(&p.pair, &now)) {
            presets.push(Preset { pair: now.clone(), on: true, name: None });
        }
        Ok((now, presets))
    }
    pub(super) fn pairs_said(&self) -> Result<String, String> {
        let (now, presets) = self.chosen_pairs()?;
        let same = if now[0] == now[1] { ". Both are the same layer" } else { "" };
        let on = presets.iter().filter(|p| p.on).count();
        Ok(format!("V goes between {} and {}{same}. {} for Shift+V", now[0], now[1], counted(on, "preset")))
    }
}

impl KicadBloodPane {
    fn copper_names(&mut self) -> Result<(Vec<String>, PathBuf), String> {
        let sheet = self.board()?.0;
        Ok((sheet.copper(), sheet.doc.path().to_owned()))
    }
    pub(super) fn open_pairs(&mut self) -> Result<(), String> {
        let (copper, path) = self.copper_names()?;
        let presets = read(&project_of(&path)?);
        let mut form = Form::new(Kind::Pairs, path, 0);
        form.lay_out_pairs(&self.sheet()?.tools.rules.pair.clone(), presets, &copper);
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }
    pub(super) fn keep_pairs(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let ((now, presets), said, path, was) = (form.chosen_pairs()?, form.pairs_said()?, form.path.clone(), form.pairs.presets.clone());
        if self.board()?.0.doc.path() != path {
            return Err("Another board is open now. Close this and open it again".into());
        }
        let presets = store(&path, &was, presets)?;
        let sheet = self.sheet()?;
        sheet.manual_pair = by_hand(sheet.manual_pair.take(), &now, &presets);
        sheet.tools.rules.pair = now;
        self.message = Some(said);
        Ok(())
    }
    /// `Shift+V`: the next pair of the round. As in KiCad nothing changes with fewer than two.
    pub(in crate::editors::pane) fn next_pair(&mut self) -> Result<(), String> {
        let (copper, path) = self.copper_names()?;
        let presets = read(&project_of(&path)?);
        let sheet = self.sheet()?;
        let all = round(sheet.manual_pair.as_ref(), &presets, &copper);
        if all.len() < 2 {
            self.message = Some("There is only one layer pair. Set Layer Pair keeps more".into());
            return Ok(());
        }
        let at = all.iter().position(|p| same(&p.0, &sheet.tools.rules.pair)).unwrap_or(0);
        let next = (at + 1) % all.len();
        let (pair, name) = &all[next];
        sheet.tools.rules.pair = pair.clone();
        self.message = Some(format!("Layer pair {}, {} of {}", shown(pair, name.as_deref()), next + 1, all.len()));
        Ok(())
    }
}
/// Puts the presets into the project when the form changed them, and gives those that hold now. Ones
/// that came or went since the form was opened are not written over.
fn store(board: &Path, was: &[Preset], now: Vec<Preset>) -> Result<Vec<Preset>, String> {
    if now == was {
        return Ok(read(&project_of(board)?));
    }
    change_project(board, |project| {
        if read(project) != was {
            return Err("The presets were changed by another program. Close this and open it again".into());
        }
        put(project, &now);
        Ok(())
    })?;
    Ok(now)
}
fn put(project: &mut serde_json::Value, presets: &[Preset]) {
    if !project["board"].is_object() {
        project["board"] = json!({});
    }
    project["board"]["layer_pairs"] = written(presets);
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::{ADD, BOTTOM, GONE, Kind, LEFT, Preset, Two, by_hand, layer, number, put, read, round, store};
    use core::prelude::v1::test;
    use serde_json::json;

    fn two(a: &str, b: &str) -> Two {
        [a.into(), b.into()]
    }
    fn preset(a: &str, b: &str, on: bool, name: Option<&str>) -> Preset {
        Preset { pair: two(a, b), on, name: name.map(String::from) }
    }

    #[test]
    fn presets_are_read_and_written_as_kicad_does() {
        let mut project = json!({ "board": { "layer_pairs": [
            { "topLayer": 0, "bottomLayer": 4, "enabled": true, "name": "upper" },
            { "topLayer": 6, "bottomLayer": 2, "enabled": false },
            { "topLayer": 4, "bottomLayer": 0 },
        ], "viewports": [] }, "boards": [] });
        let all = read(&project);
        assert_eq!(all, [preset("F.Cu", "In1.Cu", true, Some("upper")), preset("In2.Cu", "B.Cu", false, None)]);
        put(&mut project, &all);
        assert_eq!(project, json!({ "board": { "layer_pairs": [
            { "topLayer": 0, "bottomLayer": 4, "enabled": true, "name": "upper" }, { "topLayer": 6, "bottomLayer": 2, "enabled": false },
        ], "viewports": [] }, "boards": [] }));
        let mut none = json!({});
        put(&mut none, &all);
        assert_eq!(read(&none), all);
        for l in ["F.Cu", "B.Cu", "In1.Cu", "In30.Cu"] {
            assert_eq!(number(l).and_then(layer).as_deref(), Some(l));
        }
        assert_eq!((number("In31.Cu"), number("F.Mask"), layer(1), layer(64)), (None, None, None, None));
    }
    /// A project with a comment, which KiCad reads as well, and a preset that comes while the form is open.
    #[test]
    fn presets_of_another_program_are_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let (board, project) = (dir.path().join("a.kicad_pcb"), dir.path().join("a.kicad_pro"));
        let text = |more: &str| format!(r#"{{ /* ours */ "board": {{ "layer_pairs": [{{ "topLayer": 0, "bottomLayer": 4 }}{more}] }}, "sheets": [] }}"#);
        std::fs::write(&project, text("")).unwrap();
        let was = read(&super::project_of(&board).unwrap());
        let now = vec![preset("F.Cu", "In1.Cu", true, Some("upper"))];
        assert_eq!(store(&board, &was, now.clone()).unwrap(), now);
        let kept = super::project_of(&board).unwrap();
        assert_eq!((read(&kept), &kept["sheets"]), (now.clone(), &json!([])));

        let newer = text(r#", { "topLayer": 4, "bottomLayer": 2 }"#);
        std::fs::write(&project, &newer).unwrap();
        assert!(store(&board, &was, now).unwrap_err().contains("another program"));
        assert_eq!(std::fs::read_to_string(&project).unwrap(), newer);
        // With nothing changed in the form, those in the file hold.
        assert_eq!(store(&board, &was, was.clone()).unwrap().len(), 2);
    }
    #[test]
    fn the_round_has_the_pair_by_hand_and_the_presets() {
        let copper = ["F.Cu", "In1.Cu", "B.Cu"].map(String::from);
        let all = [preset("F.Cu", "In1.Cu", true, None), preset("In1.Cu", "B.Cu", false, None), preset("In2.Cu", "B.Cu", true, None)];
        let of = |m: &Two| round(Some(m), &all, &copper).into_iter().map(|p| p.0).collect::<Vec<_>>();
        assert_eq!(of(&two("F.Cu", "B.Cu")), [two("F.Cu", "B.Cu"), two("F.Cu", "In1.Cu")]);
        // It is not there twice, whichever way round.
        assert_eq!(of(&two("In1.Cu", "F.Cu")), [two("F.Cu", "In1.Cu")]);
        // A preset leaves the one by hand in the round, unless that is a preset now, also one that is left out.
        let hand = |m: &Two, now: &Two| by_hand(Some(m.clone()), now, &all);
        assert_eq!(hand(&two("F.Cu", "B.Cu"), &two("In1.Cu", "F.Cu")), Some(two("F.Cu", "B.Cu")));
        assert_eq!(hand(&two("B.Cu", "In1.Cu"), &two("F.Cu", "In1.Cu")), None);
        assert_eq!(hand(&two("F.Cu", "B.Cu"), &two("B.Cu", "In1.Cu")), Some(two("B.Cu", "In1.Cu")));
    }
    /// Set to a pair that is listed but left out, and on from there: that pair stays in the round.
    #[test]
    fn the_pair_by_hand_stays_after_a_preset() {
        let copper = ["F.Cu", "In1.Cu", "B.Cu"].map(String::from);
        let all = [preset("F.Cu", "B.Cu", true, None), preset("F.Cu", "In1.Cu", false, None)];
        let next = |hand: &Option<Two>, now: &Two| {
            let all = round(hand.as_ref(), &all, &copper);
            let at = all.iter().position(|p| super::same(&p.0, now)).unwrap();
            all[(at + 1) % all.len()].0.clone()
        };
        let hand = by_hand(None, &two("F.Cu", "In1.Cu"), &all);
        let one = next(&hand, &two("F.Cu", "In1.Cu"));
        assert_eq!((&one, next(&hand, &one)), (&two("F.Cu", "B.Cu"), two("F.Cu", "In1.Cu")));
        // One by hand that is an enabled preset, the other way round, adds nothing.
        assert_eq!(by_hand(None, &two("B.Cu", "F.Cu"), &all), None);
    }
    #[test]
    fn the_form_adds_names_leaves_out_and_deletes() {
        let copper = ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"].map(String::from);
        let mut f = blank(Kind::Pairs);
        f.lay_out_pairs(&two("F.Cu", "B.Cu"), vec![preset("F.Cu", "In1.Cu", true, None), preset("In1.Cu", "In2.Cu", true, Some("core")), preset("F.Cu", "B.Cu", false, None)], &copper);
        assert_eq!(f.chosen_pairs().unwrap(), (two("F.Cu", "B.Cu"), f.pairs.presets.clone()));
        set(&mut f, BOTTOM, "In2.Cu");
        set(&mut f, ADD, "yes");
        set(&mut f, "1. F.Cu / In1.Cu", LEFT);
        set(&mut f, "Name of 1", "upper");
        set(&mut f, "2. In1.Cu / In2.Cu", GONE);
        f.settle();
        let want = vec![preset("F.Cu", "In1.Cu", false, Some("upper")), preset("F.Cu", "B.Cu", false, None), preset("F.Cu", "In2.Cu", true, None)];
        assert_eq!(f.chosen_pairs().unwrap(), (two("F.Cu", "In2.Cu"), want));
        assert_eq!(f.outcome().unwrap(), "V goes between F.Cu and In2.Cu. 1 preset for Shift+V");
    }
}
