//! Length tuning patterns: what one asks for, the points it is taken hold of by, and what comes of it.
//! Blood works the meanders out as KiCad does; see `engine/tuning.rs`.
use super::pair::{dot, left, plus, toward};
use super::sexpr::{Sexpr, atom, list, num, quote};
use super::tools::Pushed;
use crate::canvas::XY;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const TYPE: &str = "tuning_pattern";
/// KiCad writes this where no length, or no delay, is asked for.
const ANY: f64 = 1_000_000.;
/// How far off a length in mm, or a delay in ps, may be that was typed.
const LOOSE: f64 = 0.1;
/// The least that a meander is changed by with its handles.
const GRID: f64 = 0.01;

/// What is made longer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Single,
    /// Both tracks of a differential pair, side by side.
    Pair,
    /// One of them, until it is as long as the other.
    Skew,
}
impl Kind {
    pub const ALL: [Self; 3] = [Self::Single, Self::Pair, Self::Skew];
    fn word(self) -> &'static str {
        ["single", "diff_pair", "diff_pair_skew"][self as usize]
    }
    /// Its place in the project file.
    pub(crate) fn place(self) -> String {
        format!("/board/design_settings/tuning_pattern_settings/{}", ["single_track_defaults", "diff_pair_defaults", "diff_pair_skew_defaults"][self as usize])
    }
    pub fn label(self) -> &'static str {
        ["One track", "Both of a pair", "Skew of a pair"][self as usize]
    }
}

/// How meanders look, and how long the net should be. In mm, ps and percent.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Meander {
    /// The length, or the skew. A length of 0 stands for as long as there is room.
    pub target: f64,
    /// The delay instead of the length.
    pub late: f64,
    pub timed: bool,
    /// What is typed here counts, also where a rule asks for something else.
    pub over: bool,
    pub least: f64,
    pub most: f64,
    pub spacing: f64,
    pub round: bool,
    pub radius: f64,
    pub one_side: bool,
}
impl Default for Meander {
    /// KiCad's defaults.
    fn default() -> Self {
        Self { target: 0., late: 0., timed: false, over: false, least: 0.2, most: 1., spacing: 0.6, round: true, radius: 80., one_side: false }
    }
}
fn yes(on: bool) -> Sexpr {
    atom(if on { "yes" } else { "no" })
}
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 5e-7
}
impl Meander {
    pub fn of(kind: Kind) -> Self {
        Self { spacing: if kind == Kind::Pair { 1. } else { 0.6 }, ..Self::default() }
    }
    /// What is wrong with it.
    pub fn check(&self) -> Result<(), String> {
        let size = |v: f64| v.is_finite() && v > 0. && v <= 100.;
        if !size(self.least) || !size(self.most) || !size(self.spacing) {
            return Err("The heights and the spacing must be more than zero, and at most 100 mm".into());
        }
        if self.least > self.most {
            return Err("The least height cannot be more than the greatest".into());
        }
        if !(0. ..=100.).contains(&self.radius) {
            return Err("The corner radius goes from 0 to 100 %".into());
        }
        if !self.target.is_finite() || self.target.abs() > ANY || !(0. ..=ANY).contains(&self.late) {
            return Err("That is too long".into());
        }
        Ok(())
    }
    fn read(kind: Kind, n: &Sexpr) -> Self {
        let v = |k: &str| n.get(k).and_then(|v| v.num(0));
        let on = |k: &str| n.get(k).is_some_and(|v| v.arg(0) == "yes");
        let length = |k: &str| v(k).filter(|v| *v < ANY - 1.).unwrap_or(0.);
        let was = Self::of(kind);
        Self {
            target: if kind == Kind::Skew { v("target_skew").unwrap_or(0.) } else { length("target_length") },
            late: length("target_delay"),
            timed: on("is_time_domain"),
            over: on("override_custom_rules"),
            least: v("min_amplitude").unwrap_or(was.least),
            most: v("max_amplitude").unwrap_or(was.most),
            spacing: v("min_spacing").unwrap_or(was.spacing),
            round: on("rounded"),
            radius: v("corner_radius_percent").unwrap_or(was.radius),
            one_side: on("single_sided"),
        }
    }
    /// Puts what is not as in `was` into a pattern. A range that a rule or a person gave stays.
    fn write(&self, kind: Kind, was: Option<&Self>, n: &mut Sexpr) {
        let mut aim = |key: &str, v: f64| {
            // No length or delay is asked for; no skew is a skew of 0.
            let [best, least, most] = if v == 0. && key != "target_skew" { [ANY, 0., ANY] } else { [v, v - LOOSE, v + LOOSE] };
            for (end, v) in [("", best), ("_max", most), ("_min", least)] {
                n.set(list(&format!("{key}{end}"), [num(v)]));
            }
        };
        let same = |of: fn(&Self) -> f64| was.is_some_and(|w| close(of(w), of(self)));
        let (length, skew) = if kind == Kind::Skew { (0., self.target) } else { (self.target, 0.) };
        if was.is_none() || !same(|m| m.late) {
            aim("target_delay", self.late);
        }
        if was.is_none() || kind != Kind::Skew && !same(|m| m.target) {
            aim("target_length", length);
        }
        if was.is_none() || kind == Kind::Skew && !same(|m| m.target) {
            aim("target_skew", skew);
        }
        for (key, v) in [("max_amplitude", self.most), ("min_amplitude", self.least), ("min_spacing", self.spacing), ("corner_radius_percent", self.radius.round())] {
            n.set(list(key, [num(v)]));
        }
        for (key, on) in [("is_time_domain", self.timed), ("override_custom_rules", self.over), ("rounded", self.round), ("single_sided", self.one_side)] {
            n.set(list(key, [yes(on)]));
        }
    }
}

/// The tool's settings, for each kind its own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TuneSpec {
    pub kind: Kind,
    pub own: Own,
    /// The board's own were taken up.
    pub known: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Own([Meander; 3]);
impl Default for Own {
    fn default() -> Self {
        Self(Kind::ALL.map(Meander::of))
    }
}
impl TuneSpec {
    pub fn now(&self) -> &Meander {
        &self.own.0[self.kind as usize]
    }
    pub fn now_mut(&mut self) -> &mut Meander {
        &mut self.own.0[self.kind as usize]
    }
    /// How meanders look on this board, which KiCad keeps in the project.
    pub fn take_up(&mut self, project: &Value) {
        self.known = true;
        for kind in Kind::ALL {
            let Some(from) = project.pointer(&kind.place()) else { continue };
            let m = &mut self.own.0[kind as usize];
            let mut new = *m;
            for (key, to) in [("min_amplitude", &mut new.least), ("max_amplitude", &mut new.most), ("spacing", &mut new.spacing), ("corner_radius_percentage", &mut new.radius)] {
                if let Some(v) = from[key].as_f64() {
                    *to = v;
                }
            }
            new.round = from["corner_style"].as_i64().map_or(new.round, |s| s != 0);
            new.one_side = from["single_sided"].as_bool().unwrap_or(new.one_side);
            if new.check().is_ok() {
                *m = new;
            }
        }
    }
    /// Puts them back. False when the project has them already.
    pub fn put_down(&self, project: &mut Value) -> bool {
        let was = project.clone();
        for kind in Kind::ALL {
            let m = &self.own.0[kind as usize];
            let new = [
                ("min_amplitude", json!(m.least)), ("max_amplitude", json!(m.most)), ("spacing", json!(m.spacing)),
                ("corner_style", json!(i32::from(m.round))), ("corner_radius_percentage", json!(m.radius.round() as i64)), ("single_sided", json!(m.one_side)),
            ];
            let mut at = &mut *project;
            for step in kind.place().split('/').skip(1) {
                if !at.is_object() {
                    *at = json!({});
                }
                at = &mut at[step];
            }
            if !at.is_object() {
                *at = json!({});
            }
            for (key, v) in new {
                // As it was written, where it is the same number.
                if at[key].as_f64().zip(v.as_f64()).is_none_or(|(a, b)| a != b) {
                    at[key] = v;
                }
            }
        }
        *project != was
    }
    /// A pattern of these settings, from where it starts to where the pointer is. Blood fills in the rest.
    pub fn pattern(&self, uuid: &str, from: XY, to: XY) -> Sexpr {
        let m = self.now();
        let mut n = list("generated", [list("uuid", [quote(uuid)]), list("type", [atom(TYPE)]), list("name", [quote("Tuning Pattern")]), list("layer", [quote("F.Cu")])]);
        n.set(list("tuning_mode", [quote(self.kind.word())]));
        m.write(self.kind, None, &mut n);
        put_ends(&mut n, from, to);
        n
    }
}
fn put_ends(n: &mut Sexpr, from: XY, to: XY) {
    for (key, p) in [("origin", from), ("end", to)] {
        n.set(list(key, [list("xy", p.map(num))]));
    }
}

/// What the tool has found under the pointer, or makes of a track.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tuned {
    pub track: u64,
    /// Where the meanders start.
    pub from: XY,
    pub layer: String,
    pub net: String,
    pub width: f64,
    /// The clearance of its net.
    pub gap: f64,
    /// How long the net is, or how much longer than its other half, and what it becomes.
    pub now: f64,
    pub then: f64,
    /// What it should be, and the delay that this stands for.
    pub goal: Option<f64>,
    pub late: Option<f64>,
    /// "tuned", "too_short" or "too_long".
    pub status: String,
    pub bends: usize,
    /// The rule that asks for it.
    pub rule: String,
    pub runs: Vec<Pushed>,
    /// Why there is nothing to make.
    pub why: Option<String>,
}
impl Tuned {
    pub fn reached(&self) -> bool {
        self.status == "tuned"
    }
    /// "too short", for a person.
    pub fn said(&self) -> String {
        self.status.replace('_', " ")
    }
}

/// A pattern on the board, for its form.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub ids: Vec<u64>,
    pub net: String,
    pub kind: Kind,
    pub meander: Meander,
    pub node: Sexpr,
    /// The rule that sets its length.
    pub rule: String,
}
fn kind_of(n: &Sexpr) -> Option<Kind> {
    let word = n.get("tuning_mode").map(|m| m.arg(0))?;
    Kind::ALL.into_iter().find(|k| k.word() == word)
}
impl Placed {
    pub fn read(n: &Sexpr, ids: Vec<u64>) -> Option<Self> {
        let kind = kind_of(n)?;
        let net = n.get("last_netname").map(|v| v.arg(0)).unwrap_or_default();
        Some(Self { ids, net, kind, meander: Meander::read(kind, n), node: n.clone(), rule: String::new() })
    }
    /// The same with other settings.
    pub fn with(&self, new: &Meander) -> Sexpr {
        let mut n = self.node.clone();
        new.write(self.kind, Some(&self.meander), &mut n);
        n
    }
}

/// The four points a pattern is taken hold of by: its two ends, how high its meanders are, and how far apart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TuningBox {
    pub ids: Vec<u64>,
    pub net: String,
    pattern: String,
    /// Both ends, halfway between the two tracks of a pair.
    ends: [XY; 2],
    /// From the track to there.
    off: [XY; 2],
    /// The first part of the line that the meanders are on.
    base: [XY; 2],
    /// What the tracks add to the height of a meander.
    beyond: f64,
    least: f64,
    most: f64,
    spacing: f64,
    right: bool,
    changed: bool,
}
impl TuningBox {
    pub fn read(n: &Sexpr, ids: Vec<u64>) -> Option<Self> {
        let kind = kind_of(n)?;
        let m = Meander::read(kind, n);
        let at = |key: &str| n.get(key).and_then(|v| v.xy("xy"));
        let points = |key: &str| -> Option<Vec<XY>> {
            let all = n.at(&[key, "pts"])?.items().iter();
            Some(all.flat_map(|p| match p.key() {
                "xy" => p.num(0).zip(p.num(1)).map(|(x, y)| [x, y]).into_iter().collect(),
                "arc" => ["start", "end"].iter().filter_map(|k| p.xy(k)).collect::<Vec<_>>(),
                _ => vec![],
            }).collect())
        };
        let (from, to) = (at("origin")?, at("end")?);
        let line = points("base_line")?;
        let mate = points("base_line_coupled").filter(|m| kind == Kind::Pair && m.len() > 1);
        let half = |a: XY, b: XY| [(a[0] - b[0]) / 2., (a[1] - b[1]) / 2.];
        let off = mate.map_or([[0.; 2]; 2], |m| [half(m[0], from), half(m[m.len() - 1], to)]);
        let v = |k: &str| n.get(k).and_then(|v| v.num(0)).unwrap_or(0.);
        let (width, gap) = (v("last_track_width"), v("last_diff_pair_gap"));
        let [a, b] = [*line.first()?, *line.get(1)?];
        toward(a, b)?;
        Some(Self {
            ids, net: n.get("last_netname").map(|v| v.arg(0)).unwrap_or_default(), pattern: n.compact(),
            ends: [plus(from, off[0], 1.), plus(to, off[1], 1.)], off, base: [plus(a, off[0], 1.), plus(b, off[0], 1.)],
            beyond: width / 2. + if kind == Kind::Pair { width + gap } else { 0. },
            least: m.least, most: m.most, spacing: m.spacing, right: n.get("initial_side").is_none_or(|s| s.arg(0) != "left"), changed: false,
        })
    }
    fn along(&self) -> XY {
        toward(self.base[0], self.base[1]).unwrap_or([1., 0.])
    }
    pub fn grips(&self) -> [XY; 4] {
        let way = self.along();
        let high = (self.most + self.beyond) * if self.right { 1. } else { -1. };
        let top = plus(self.base[0], left(way), high);
        [self.ends[0], self.ends[1], top, plus(top, way, 1.5 * self.spacing)]
    }
    pub fn moved(&mut self, i: usize, to: XY) {
        let way = self.along();
        let from = [to[0] - self.base[0][0], to[1] - self.base[0][1]];
        let fine = |v: f64| (v / GRID).round() * GRID;
        match i {
            0 | 1 => self.ends[i] = to,
            2 => {
                let high = dot(from, left(way));
                self.right = high >= 0.;
                self.most = fine(high.abs() - self.beyond).max(self.least);
            }
            _ => self.spacing = fine(dot(from, way).abs() / 1.5).max(GRID),
        }
        self.changed = true;
    }
    /// The pattern as it is to be.
    pub fn pattern(&self) -> String {
        let Ok(mut n) = super::sexpr::parse(&self.pattern) else { return self.pattern.clone() };
        if self.changed {
            put_ends(&mut n, plus(self.ends[0], self.off[0], -1.), plus(self.ends[1], self.off[1], -1.));
            n.set(list("max_amplitude", [num(self.most)]));
            n.set(list("min_spacing", [num(self.spacing)]));
            n.set(list("initial_side", [quote(if self.right { "right" } else { "left" })]));
        }
        n.compact()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    #[test]
    fn a_pattern_is_written_as_kicad_reads_it_and_read_again() {
        let mut spec = TuneSpec { kind: Kind::Single, ..TuneSpec::default() };
        let n = spec.pattern("u", [1., 2.], [3., 4.]);
        let one = |n: &Sexpr, k: &str| n.get(k).unwrap().num(0).unwrap();
        // Nothing is asked for.
        assert_eq!(["target_length", "target_length_min", "target_length_max", "target_delay"].map(|k| one(&n, k)), [1e6, 0., 1e6, 1e6]);
        assert_eq!((n.get("origin").unwrap().xy("xy"), n.get("end").unwrap().xy("xy")), (Some([1., 2.]), Some([3., 4.])));
        assert_eq!(n.get("tuning_mode").unwrap().arg(0), "single");
        assert_eq!(Placed::read(&n, vec![]).unwrap().meander, *spec.now());
        spec.kind = Kind::Skew;
        spec.now_mut().target = -1.5;
        let n = spec.pattern("u", [0.; 2], [1.; 2]);
        assert_eq!(["target_skew", "target_skew_min", "target_skew_max", "target_length"].map(|k| one(&n, k)), [-1.5, -1.6, -1.4, 1e6]);
        let placed = Placed::read(&n, vec![]).unwrap();
        assert_eq!((placed.kind, placed.meander), (Kind::Skew, *spec.now()));
        // What is not changed keeps the range that a rule gave.
        let ruled = parse(&n.compact().replace("-1.4", "7")).unwrap();
        let placed = Placed::read(&ruled, vec![]).unwrap();
        assert_eq!(one(&placed.with(&Meander { most: 2., ..placed.meander }), "target_skew_max"), 7.);
        assert_eq!(one(&placed.with(&Meander { target: 1., ..placed.meander }), "target_skew_max"), 1.1);
    }

    #[test]
    fn the_board_keeps_how_meanders_look() {
        let mut project = json!({"board": {"design_settings": {"other": 1, "tuning_pattern_settings": {"diff_pair_defaults": {
            "min_amplitude": 0.3, "max_amplitude": 2.0, "spacing": 1.5, "corner_style": 0, "corner_radius_percentage": 50, "single_sided": true}}}}});
        let mut spec = TuneSpec::default();
        spec.take_up(&project);
        spec.kind = Kind::Pair;
        assert_eq!(*spec.now(), Meander { least: 0.3, most: 2., spacing: 1.5, round: false, radius: 50., one_side: true, ..Meander::default() });
        assert!(spec.put_down(&mut project) && !spec.put_down(&mut project));
        assert_eq!(project["board"]["design_settings"]["other"], 1);
        spec.now_mut().most = 3.;
        assert!(spec.put_down(&mut project));
        let mut again = TuneSpec { kind: Kind::Pair, ..TuneSpec::default() };
        again.take_up(&project);
        assert_eq!(again.now(), spec.now());
        // Nonsense in the file is left out.
        let mut spec = TuneSpec::default();
        spec.take_up(&json!({"board": {"design_settings": {"tuning_pattern_settings": {"single_track_defaults": {"spacing": -4}}}}}));
        assert_eq!(*spec.now(), Meander::default());
    }

    #[test]
    fn the_points_of_a_pattern_are_where_kicad_has_them() {
        let text = r#"(generated (uuid "g") (type tuning_pattern) (layer "F.Cu") (base_line (pts (xy 2 10) (xy 28 10))) (base_line_coupled (pts (xy 2 10.4) (xy 28 10.4)))
            (origin (xy 2 10)) (end (xy 28 10)) (initial_side "right") (last_track_width 0.2) (last_diff_pair_gap 0.2) (last_netname "A") (max_amplitude 1) (min_amplitude 0.2)
            (min_spacing 0.6) (tuning_mode "diff_pair"))"#;
        let near = |a: XY, b: XY| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9;
        let was = TuningBox::read(&parse(text).unwrap(), vec![1]).unwrap();
        // Right of a line to the right is down on the board. The two tracks and half of one come on top.
        for (p, want) in was.grips().into_iter().zip([[2., 10.2], [28., 10.2], [2., 11.7], [2.9, 11.7]]) {
            assert!(near(p, want), "{p:?} {want:?}");
        }
        for (i, to) in [(0, [5., 10.2]), (1, [20., 10.2]), (2, [2., 7.7]), (3, [3.5, 11.7])] {
            let mut b = was.clone();
            b.moved(i, to);
            assert!(near(b.grips()[i], to), "{i} {:?}", b.grips());
            let n = parse(&b.pattern()).unwrap();
            assert_eq!(n.get("initial_side").unwrap().arg(0) == "left", i == 2);
            assert!(near(n.get("origin").unwrap().xy("xy").unwrap(), if i == 0 { [5., 10.] } else { [2., 10.] }));
        }
        // No lower than its least height.
        let mut b = was.clone();
        b.moved(2, [2., 10.3]);
        assert_eq!(b.most, 0.2);
    }
}
