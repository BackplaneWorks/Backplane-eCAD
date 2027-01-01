//! How long every larger edit of a real board takes, step by step as the pane does it, without a window.
//!
//! ```sh
//! KB_TEST_BOARD=/path/board.kicad_pcb BACKPLANE_ECAD_LIB=/path/libkicad_blood.so \
//!   cargo test --release --lib profile_all_pcb_ops -- --ignored --nocapture
//! ```
//!
//! `KB_OPS_ONLY=3,4` runs only these categories. `KB_OPS_CAP=180` is for how many seconds the zone fills and the
//! rules check may each take. `KB_OPS_VERIFY=1` compares the board with how it was after each case, not only at the
//! end, and disturbs the times a little. The board itself is only read: all of it happens to a copy in a temporary folder, and
//! each case is undone before the next one.
//!
//! What is timed is the work of the CPU for a mouse move or a command on the document, the tools, the scene and the
//! display lists. GPU time, GPUI's layout, the panels and the snapping of the pane (`apply_snap_inference`,
//! `apply_smart_guides`) are not in it.
use super::*;
use crate::canvas::{HighContrastMode, Prepared, profile_mesh, profile_overlays};
use crate::editors::corners::Figure;
use crate::editors::sexpr;
use crate::editors::tools::{Graphic, Way};
use crate::engine::{Class, Line, glimpse, steps};
use crate::nng::progress::Stop;
use core::prelude::v1::test;
use std::panic::{AssertUnwindSafe, catch_unwind};

type Done<T = ()> = Result<T, String>;

const FRAME: Rect = [0., 0., 1400., 900.];
/// A frame at 120 Hz, and at 60 Hz.
const FAST: f64 = 8.3;
const SLOW: f64 = 16.7;
const CATEGORIES: [&str; 8] = [
    "1. Load & startup",
    "2. Selection & hit testing",
    "3. Move (M)",
    "4. Drag (D)",
    "5. Transforms & clipboard",
    "6. Routing & placement",
    "7. Zones & pours",
    "8. Inspect, search, DRC, save",
];

fn timed<T>(work: impl FnOnce() -> T) -> (T, f64) {
    let began = Instant::now();
    let out = work();
    (out, began.elapsed().as_secs_f64() * 1000.)
}
/// The middle one and the slowest twentieth.
fn middle(mut all: Vec<f64>) -> (f64, f64) {
    all.sort_by(f64::total_cmp);
    if all.is_empty() { (0., 0.) } else { (all[all.len() / 2], all[(all.len() * 19 / 20).min(all.len() - 1)]) }
}
fn far(a: XY, b: XY) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
fn key(p: XY) -> [i64; 2] {
    p.map(|v| (v * 1000.).round() as i64)
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// The window waits for it.
    Blocks,
    /// The app does it on another thread.
    Behind,
    Skipped,
}
struct Row {
    cat: usize,
    op: String,
    /// For one frame.
    live: Option<f64>,
    commit: Option<f64>,
    refresh: Option<f64>,
    notes: String,
    kind: Kind,
}
impl Row {
    /// How long the window stands still for an edit: until the scene is the new one.
    fn once(&self) -> Option<f64> {
        self.commit.map(|c| c + self.refresh.unwrap_or(0.))
    }
    fn flag(&self) -> &'static str {
        match self.kind {
            Kind::Skipped => return "⏭️ SKIP",
            Kind::Behind => return "⏳ BACKGROUND",
            Kind::Blocks => {}
        }
        match (self.live, self.once()) {
            (Some(ms), _) if ms > SLOW => "🔴 STALL",
            (_, Some(ms)) if ms > 500. => "🔴 FREEZE",
            (Some(ms), _) if ms > FAST => "⚠️ FRAME",
            (_, Some(ms)) if ms > 150. => "⚠️ SLOW",
            _ => "",
        }
    }
    fn line(&self) -> String {
        let ms = |v: Option<f64>| v.map_or("–".into(), |v| format!("{v:.2}"));
        let notes = [self.flag(), &self.notes].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ").replace('|', "/").replace('\n', " ");
        format!("| {} | {} | {} | {} | {} | {notes} |", CATEGORIES[self.cat - 1], self.op.replace('|', "/"), ms(self.live), ms(self.commit), ms(self.refresh))
    }
}

/// What one mouse move, or what follows a command, takes before the GPU has it.
#[derive(Clone, Copy, Default)]
struct Split {
    edit: f64,
    show: f64,
    publish: f64,
    paint: f64,
    mesh: f64,
    /// Shapes whose triangles were made again, and whether the app does so on other threads.
    shapes: usize,
    behind: bool,
}
impl Split {
    fn total(&self) -> f64 {
        self.edit + self.show + self.publish + self.paint + if self.behind { 0. } else { self.mesh }
    }
    fn said(&self) -> String {
        let mut out = format!("tool {:.2}, show_tools {:.2}, publish {:.2}, overlays {:.2}", self.edit, self.show, self.publish, self.paint);
        if self.shapes > 0 {
            out += &format!(", mesh {:.1} ({} shapes{})", self.mesh, self.shapes, if self.behind { ", on other threads" } else { "" });
        }
        out
    }
}

/// The first line that is not the same.
fn differs(was: &str, now: &str) -> Option<String> {
    let (mut a, mut b) = (was.lines(), now.lines());
    (1..).find_map(|n| match (a.next(), b.next()) {
        (None, None) => Some(None),
        (x, y) if x != y => Some(Some(format!("line {n}: {:?}, now {:?}", x.unwrap_or("").trim(), y.unwrap_or("").trim()))),
        _ => None,
    })?
}

/// What the cases take hold of. All of it is unlocked.
#[derive(Default)]
struct Targets {
    /// By how near they are to the middle of the board.
    parts: Vec<(u64, XY)>,
    tracks: Vec<Line>,
    vias: Vec<Line>,
    /// A part with tracks at its pads, and how many of these there are.
    joined: Option<(u64, XY, usize)>,
    /// Net and place of its pads.
    pads: Vec<(String, XY)>,
    /// On a signal, with a track at it; and on the largest net.
    via: Option<Line>,
    plane_via: Option<Line>,
    /// With others at both of its ends.
    track: Option<Line>,
    large: String,
    medium: String,
}

struct Bench {
    sheet: Sheet,
    /// Another view of the document, as an agent or a second pane has: with it the document is shared.
    _peer: Document,
    dir: tempfile::TempDir,
    copy: PathBuf,
    filter: ui::SelectionFilterState,
    at: Targets,
    all: Vec<u64>,
    cat: usize,
    /// Steps of the history to undo after the case.
    made: usize,
    /// The board's text at first, until a case leaves something behind.
    first: Option<String>,
    rows: Vec<Row>,
}

impl Bench {
    fn row(&mut self, op: impl Into<String>, live: Option<f64>, commit: Option<f64>, refresh: Option<f64>, notes: impl Into<String>) {
        self.push(Row { cat: self.cat, op: op.into(), live, commit, refresh, notes: notes.into(), kind: Kind::Blocks });
    }
    fn behind(&mut self, op: impl Into<String>, commit: f64, notes: impl Into<String>) {
        self.push(Row { cat: self.cat, op: op.into(), live: None, commit: Some(commit), refresh: None, notes: notes.into(), kind: Kind::Behind });
    }
    fn push(&mut self, row: Row) {
        eprintln!("  {}", row.line());
        self.rows.push(row);
    }
    /// One after another: what goes wrong in one is a line in the table, and the next starts from the same board.
    fn case(&mut self, cat: usize, op: &str, work: impl FnOnce(&mut Self) -> Done) {
        static ONLY: std::sync::LazyLock<Vec<usize>> =
            std::sync::LazyLock::new(|| std::env::var("KB_OPS_ONLY").unwrap_or_default().split(',').filter_map(|n| n.trim().parse().ok()).collect());
        if !ONLY.is_empty() && !ONLY.contains(&cat) {
            return;
        }
        self.cat = cat;
        for (what, got) in [("", caught(|| work(self))), ("putting it back: ", caught(|| self.restore()))] {
            if let Err(why) = got {
                self.push(Row { cat, op: op.into(), live: None, commit: None, refresh: None, notes: format!("{what}{why}"), kind: Kind::Skipped });
            }
        }
        if std::env::var_os("KB_OPS_VERIFY").is_some() {
            self.verify(&format!("After {op}"));
        }
    }
    /// Says so once when the undos did not bring back the board as it was.
    fn verify(&mut self, when: &str) -> bool {
        let Some(why) = self.first.as_ref().and_then(|was| self.sheet.doc.text().map_or_else(Some, |now| differs(was, &now))) else { return true };
        eprintln!("{when} the board is not as it was: {why}");
        self.first = None;
        false
    }
    fn restore(&mut self) -> Done {
        let s = &mut self.sheet;
        s.tools.cancel();
        s.tools.set_mode(Mode::Select);
        s.tools.left.clear();
        s.tools.way = Way::default();
        s.tools.layer = FRONT.into();
        s.tools.choose(&[]);
        s.scene.hidden.clear();
        s.scene.high_contrast = HighContrastMode::Normal;
        s.view.fit(s.scene.bounds());
        if self.made > 0 {
            for _ in 0..std::mem::take(&mut self.made) {
                self.history(false)?;
            }
            self.sheet.refresh()?;
        }
        self.sheet.clear_highlight()?;
        self.sync().map(drop)
    }

    /// The view as it is when one edits here, fifteen times nearer than the whole board.
    fn near(&mut self, at: XY) {
        let view = &mut self.sheet.view;
        view.fit(self.sheet.scene.bounds());
        let scale = view.camera().1 * 15.;
        view.set_camera(at, scale);
    }
    /// What `sync` does for the canvas, and the next paint.
    fn sync(&mut self) -> Done<Split> {
        let s = &mut self.sheet;
        let (shown, show) = timed(|| s.show_tools());
        shown?;
        let (_, publish) = timed(|| s.publish());
        let (_, paint) = timed(|| profile_overlays(&s.scene, &s.view, FRAME));
        let (mesh, shapes, behind) = profile_mesh(&s.scene, &s.view, FRAME);
        Ok(Split { edit: 0., show, publish, paint, mesh: mesh.as_secs_f64() * 1000., shapes, behind })
    }
    /// A mouse move to here, as `mouse_move` has it, and why the tool refused it.
    fn mouse(&mut self, to: XY) -> Done<(Split, Option<String>)> {
        let s = &mut self.sheet;
        let (why, edit) = timed(|| {
            let at = s.meant(to, Mods::default());
            s.tools.moved_to(to, at, 4. / s.view.px_per_mm());
            let mut why = s.drag_along().err();
            if s.tools.guided() {
                let (tools, mut pick) = s.picking(&self.filter);
                tools.guide(to, &mut pick);
                why = why.or(pick.error);
            }
            why
        });
        Ok((Split { edit, ..self.sync()? }, why))
    }
    /// The first move and the average of `n` that follow. Where the mouse ends up.
    fn glide(&mut self, op: &str, from: XY, step: XY, n: usize) -> Done<XY> {
        let to = |i: usize| [from[0] + step[0] * i as f64, from[1] + step[1] * i as f64];
        let (first, why) = self.mouse(to(1))?;
        let also = |why: Option<String>| why.map_or(String::new(), |w| format!("; {w}"));
        self.row(format!("{op}: 1st mouse move"), Some(first.total()), None, Some(first.paint), first.said() + &also(why));
        let (mut sum, mut most, mut refused, mut last) = (Split::default(), 0f64, 0, None);
        for i in 2..n + 2 {
            let (s, why) = self.mouse(to(i))?;
            most = most.max(s.total());
            refused += usize::from(why.is_some());
            last = why.or(last);
            for (a, b) in [(&mut sum.edit, s.edit), (&mut sum.show, s.show), (&mut sum.publish, s.publish), (&mut sum.paint, s.paint), (&mut sum.mesh, s.mesh)] {
                *a += b / n as f64;
            }
            sum.shapes = sum.shapes.max(s.shapes);
            sum.behind |= s.behind;
        }
        let refusals = if refused > 0 { format!("; {refused} refused: {}", last.unwrap_or_default()) } else { String::new() };
        self.row(format!("{op}: steady move (avg of {n})"), Some(sum.total()), None, Some(sum.paint), format!("slowest {most:.2}; {}{refusals}", sum.said()));
        Ok(to(n + 1))
    }
    /// A click with the tool in hand.
    fn click(&mut self, at: XY, clicks: usize, mods: Mods) -> Done<Vec<Edit>> {
        let on = self.sheet.meant(at, mods);
        let (tools, mut pick) = self.sheet.picking(&self.filter);
        let edits = tools.down(at, on, clicks, mods, &mut pick);
        match pick.error {
            Some(why) if edits.is_empty() => Err(why),
            _ => Ok(edits),
        }
    }

    /// What the pane does with the edits of a tool: whom they concern, one step of the history, and the new scene.
    fn apply(&mut self, edits: &[Edit]) -> Done<(f64, f64)> {
        if edits.is_empty() {
            return Err("The tool gave no edit".into());
        }
        let s = &mut self.sheet;
        let was = s.doc.revision();
        let (done, apply) = timed(|| {
            edits.iter().for_each(|e| _ = s.reach(e));
            steps::together(|| edits.iter().try_for_each(|e| s.doc.apply(e).map(drop)))
        });
        self.made += usize::from(s.doc.revision() != was);
        done?;
        let (shown, refresh) = timed(|| s.refresh());
        shown?;
        Ok((apply, refresh))
    }
    /// The same as a line of the table, with the frame that follows. `before`: what the command took until here.
    fn commit(&mut self, op: impl Into<String>, edits: &[Edit], before: f64, notes: &str) -> Done {
        let (apply, refresh) = self.apply(edits)?;
        let next = self.sync()?;
        let notes = [notes, &format!("then a frame of {:.1}: {}", next.total(), next.said())].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("; ");
        self.row(op, None, Some(before + apply), Some(refresh), notes);
        Ok(())
    }

    /// `M`, `D` or Duplicate with these: picked up, moved, turned and put down.
    fn carry(&mut self, op: &str, ids: &[u64], from: XY, how: Carry) -> Done {
        if ids.is_empty() {
            return Err("The board has none that is not locked".into());
        }
        self.sheet.tools.choose(ids);
        self.sync()?;
        let (_, took) = timed(|| {
            let (tools, mut pick) = self.sheet.picking(&self.filter);
            tools.point(from);
            tools.pick_up(how.drag, how.copy, &mut pick);
        });
        if !self.sheet.tools.busy() {
            return Err("It was not picked up".into());
        }
        let split = Split { edit: took, ..self.sync()? };
        self.row(format!("{op}: pick up"), Some(split.total()), None, Some(split.paint), format!("{} items; {}", ids.len(), split.said()));
        let mut to = self.glide(op, from, how.step, how.moves)?;
        for (key, on) in [("R", how.turn), ("F", how.flip)] {
            if !on {
                continue;
            }
            let (_, took) = timed(|| {
                if key == "F" {
                    self.other_side();
                }
                let (tools, mut pick) = self.sheet.picking(&self.filter);
                if key == "R" { tools.rotate(90., None, None, &mut pick) } else { tools.flip(None, Mirror::Horizontal, &mut pick) }
            });
            let split = Split { edit: took, ..self.sync()? };
            self.row(format!("{op}: `{key}` in the hand"), Some(split.total()), None, Some(split.paint), split.said());
            to = [to[0] + how.step[0], to[1] + how.step[1]];
            let (split, why) = self.mouse(to)?;
            self.row(format!("{op}: 1st mouse move after `{key}`"), Some(split.total()), None, Some(split.paint), split.said() + &why.unwrap_or_default());
        }
        // Ctrl puts a block down where it has no room, which is as much work.
        let (mut note, mut began) = ("", Instant::now());
        let mut edits = match self.click(to, 1, Mods::default()) {
            Err(_) if how.drag => {
                note = "no room there: put down with Ctrl";
                self.click(to, 1, Mods { ctrl: true, ..Mods::default() })?
            }
            other => other?,
        };
        // A track or a via with no way there stays in the hand as it was. Nearer there may be one.
        for (x, y) in [5., 2., 1.].iter().flat_map(|n| [(1., 1.), (-1., -1.), (1., -1.), (-1., 1.)].map(|(x, y)| (x * n, y * n))) {
            if !edits.is_empty() || !how.drag || !self.sheet.tools.busy() {
                break;
            }
            note = "no way there: put down nearer";
            to = [from[0] + how.step[0] * x, from[1] + how.step[1] * y];
            self.mouse(to)?;
            began = Instant::now();
            edits = self.click(to, 1, Mods::default()).unwrap_or_default();
        }
        let before = began.elapsed().as_secs_f64() * 1000.;
        self.commit(format!("{op}: commit"), &edits, before, note)
    }
    fn other_side(&mut self) {
        let s = &mut self.sheet;
        let other = |l: &str| l.strip_prefix("F.").map(|r| format!("B.{r}")).or_else(|| Some(format!("F.{}", l.strip_prefix("B.")?)));
        s.tools.far = s.layers.iter().filter_map(|l| {
            let far = other(&l.name)?;
            Some((l.id, s.layers.iter().find(|l| l.name == far)?.color))
        }).collect();
    }
    /// `R` or `F` on a selection that stays where it is.
    fn turn(&mut self, op: &str, ids: &[u64], over: bool) -> Done {
        if ids.is_empty() {
            return Err("The board has none that is not locked".into());
        }
        self.sheet.tools.choose(ids);
        self.sync()?;
        let (edits, took) = timed(|| -> Done<Vec<Edit>> {
            let (tools, mut pick) = self.sheet.picking(&self.filter);
            let ids = tools.chosen(&mut pick);
            let ordered = tools.in_order();
            let stands = if over { None } else { Some(self.sheet.doc.orientation(&ordered)?) };
            let center = self.sheet.pivot(&ids, !over)?;
            if over {
                self.other_side();
            }
            let (tools, mut pick) = self.sheet.picking(&self.filter);
            Ok(if over { tools.flip(center, Mirror::Horizontal, &mut pick) } else { tools.rotate(90., center, stands, &mut pick) })
        });
        self.commit(op, &edits?, took, &format!("{} items", ids.len()))
    }
    /// As `KicadBloodPane::history` has it: one step can be several edits.
    fn history(&mut self, redo: bool) -> Done {
        let doc = &mut self.sheet.doc;
        let step = doc.user_step(redo).ok_or("There is nothing to undo or redo")?;
        while doc.user_step(redo) == Some(step) {
            if redo { doc.redo()? } else { doc.undo()? }
        }
        Ok(())
    }
    /// One step of the history back and forth.
    fn back_and_forth(&mut self, after: &str) -> Done {
        for (name, back) in [("Undo", true), ("Redo", false)] {
            let (done, took) = timed(|| self.history(!back));
            done?;
            // For what is put back after the case, should the redo fail.
            self.made = if back { self.made - 1 } else { self.made + 1 };
            let (done, refresh) = timed(|| self.sheet.refresh());
            done?;
            let next = self.sync()?;
            self.row(format!("{name} {after}"), None, Some(took), Some(refresh), format!("then a frame of {:.1}: {}", next.total(), next.said()));
        }
        Ok(())
    }

    /// Up to `n` of these kinds nearest to a place.
    fn around(&self, at: XY, parts: usize, tracks: usize, vias: usize) -> Vec<u64> {
        let near = |mut all: Vec<(u64, XY)>, n: usize| {
            all.sort_by(|a, b| far(a.1, at).total_cmp(&far(b.1, at)));
            all.into_iter().take(n).map(|i| i.0).collect::<Vec<_>>()
        };
        let places = |all: &[Line]| all.iter().map(|l| (l.id, mid(l))).collect::<Vec<_>>();
        [near(self.at.parts.clone(), parts), near(places(&self.at.tracks), tracks), near(places(&self.at.vias), vias)].concat()
    }
    fn part(&self) -> Done<(u64, XY)> {
        self.at.joined.map(|j| (j.0, j.1)).or(self.at.parts.first().copied()).ok_or("The board has no footprint that is not locked".into())
    }
    fn a_track(&self) -> Done<Line> {
        self.at.track.clone().or(self.at.tracks.first().cloned()).ok_or("The board has no track that is not locked".into())
    }
    fn a_via(&self) -> Done<Line> {
        self.at.via.clone().or(self.at.vias.first().cloned()).ok_or("The board has no via that is not locked".into())
    }
}

#[derive(Clone, Copy)]
struct Carry {
    drag: bool,
    copy: bool,
    turn: bool,
    flip: bool,
    step: XY,
    moves: usize,
}
const MOVE: Carry = Carry { drag: false, copy: false, turn: true, flip: false, step: [0.5, 0.25], moves: 10 };
const DRAG: Carry = Carry { drag: true, turn: false, step: [0.1, 0.05], ..MOVE };

fn mid(l: &Line) -> XY {
    match l.pts[..] {
        [a, b] => [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.],
        _ => l.pts.first().copied().unwrap_or_default(),
    }
}
fn caught<T>(work: impl FnOnce() -> Done<T>) -> Done<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|p| {
        let said = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()));
        Err(format!("PANIC: {}", said.unwrap_or_default()))
    })
}
/// How long fills and the rules check may take.
fn cap() -> Duration {
    Duration::from_secs(std::env::var("KB_OPS_CAP").ok().and_then(|s| s.parse().ok()).unwrap_or(180))
}
/// On another thread, as the app does it. `stop` is asked when it takes too long; what cannot be stopped is left to run.
fn capped<T: Send + 'static>(stop: Option<Stop>, work: impl FnOnce() -> Done<T> + Send + 'static) -> Done<(T, f64)> {
    let (tell, told) = std::sync::mpsc::channel();
    let began = Instant::now();
    std::thread::spawn(move || tell.send(caught(work)));
    match told.recv_timeout(cap()) {
        Ok(done) => Ok((done?, began.elapsed().as_secs_f64() * 1000.)),
        Err(_) => {
            if let Some(stop) = &stop {
                stop.ask();
                let _ = told.recv_timeout(Duration::from_secs(20));
            }
            let left = if stop.is_some() { "" } else { ". It goes on beside what follows" };
            Err(format!("TIMEOUT after {} s (KB_OPS_CAP){left}", cap().as_secs()))
        }
    }
}

fn targets(sheet: &mut Sheet) -> Done<Targets> {
    let mut out = Targets::default();
    let [x0, y0, x1, y1] = sheet.scene.bounds();
    let center = [(x0 + x1) / 2., (y0 + y1) / 2.];
    let lines = sheet.doc.lines()?;
    for l in &lines {
        // Arcs have more points than two.
        match l.class {
            _ if l.locked => {}
            Class::Track if l.pts.len() == 2 && !l.net.is_empty() => out.tracks.push(l.clone()),
            Class::Through | Class::Micro | Class::Blind | Class::Buried if !l.pts.is_empty() => out.vias.push(l.clone()),
            _ => {}
        }
    }
    for spot in sheet.doc.spots(&[], true)? {
        let (kind, locked) = sheet.doc.kind(spot.id)?;
        if kind == "footprint" && !locked {
            out.parts.push((spot.id, spot.at));
        }
    }
    out.parts.sort_by(|a, b| far(a.1, center).total_cmp(&far(b.1, center)).then(a.0.cmp(&b.0)));
    out.tracks.sort_by(|a, b| far(mid(a), center).total_cmp(&far(mid(b), center)).then(a.id.cmp(&b.id)));
    out.vias.sort_by(|a, b| far(mid(a), center).total_cmp(&far(mid(b), center)).then(a.id.cmp(&b.id)));

    let mut nets = sheet.doc.nets()?;
    nets.retain(|n| !n.0.is_empty());
    nets.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out.large = nets.first().map(|n| n.0.clone()).unwrap_or_default();
    let mut ends: HashMap<&str, Vec<XY>> = HashMap::new();
    for t in &out.tracks {
        ends.entry(&t.net).or_default().extend(&t.pts);
    }
    // As many pads as a bus or an enable has, and routed.
    out.medium = nets.iter().filter(|n| (3..=12).contains(&n.1)).max_by_key(|n| (ends.get(&*n.0).map_or(0, Vec::len), std::cmp::Reverse(&n.0))).or(nets.get(1))
        .map(|n| n.0.clone()).unwrap_or_default();

    let mut best: Option<(u64, XY, usize, Vec<(String, XY)>)> = None;
    for &(id, at) in out.parts.iter().take(400) {
        if !(2..=64).contains(&sheet.doc.own_pads(id).len()) {
            continue;
        }
        let pads = sheet.doc.looks(id)?.0;
        let joined = pads.iter().filter(|p| ends.get(&*p.net).is_some_and(|e| e.iter().any(|e| far(*e, p.at) < p.size[0].min(p.size[1]) / 2. + 0.01))).count();
        if best.as_ref().is_none_or(|b| b.2 < joined) {
            best = Some((id, at, joined, pads.iter().filter(|p| !p.net.is_empty()).map(|p| (p.net.clone(), p.at)).collect()));
        }
        // That is a part as most are. Larger ones may be all there is.
        if best.as_ref().is_some_and(|b| b.2 >= 6) {
            break;
        }
    }
    if let Some((id, at, joined, pads)) = best {
        (out.joined, out.pads) = (Some((id, at, joined)), pads);
    }
    let mut meet: HashMap<(&str, [i64; 2]), usize> = HashMap::new();
    for t in &out.tracks {
        t.pts.iter().for_each(|p| *meet.entry((&t.net, key(*p))).or_default() += 1);
    }
    let meets = |net: &str, p: XY| meet.get(&(net, key(p))).copied().unwrap_or(0);
    let via = out.vias.iter().find(|v| v.net != out.large && !v.net.is_empty() && meets(&v.net, v.pts[0]) > 0).cloned();
    let plane_via = out.vias.iter().find(|v| v.net == out.large).cloned();
    let track = out.tracks.iter().find(|t| t.net != out.large && (1. ..20.).contains(&far(t.pts[0], t.pts[1])) && t.pts.iter().all(|p| meets(&t.net, *p) == 2)).cloned();
    (out.via, out.plane_via, out.track) = (via, plane_via, track);
    Ok(out)
}

/// The board as a copy. Items that all have the nil UUID, as converted boards do, get their own: with several of
/// these the engine reads neither the zones nor the tracks of a board, and there would be nothing to time.
fn named(board: &str, copy: &Path) -> usize {
    const NIL: &str = "\"00000000-0000-0000-0000-000000000000\"";
    let mut parts = board.split(NIL);
    let mut out = parts.next().unwrap_or_default().to_owned();
    let mut n = 0;
    for part in parts {
        n += 1;
        out += &format!("\"0b5e55ed-0000-4000-8000-{n:012x}\"{part}");
    }
    std::fs::write(copy, out).unwrap();
    n
}

#[test]
#[ignore = "real Blood library and KB_TEST_BOARD: how long every edit of a board takes, as a table"]
fn profile_all_pcb_ops() {
    let src = PathBuf::from(std::env::var_os("KB_TEST_BOARD").expect("KB_TEST_BOARD names a board"));
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().canonicalize().unwrap().join(src.file_name().unwrap());
    let nameless = named(&std::fs::read_to_string(&src).unwrap(), &copy);
    for ext in ["kicad_pro", "kicad_dru"] {
        if src.with_extension(ext).exists() {
            std::fs::copy(src.with_extension(ext), copy.with_extension(ext)).unwrap();
        }
    }
    // The local history is a project's.
    if !copy.with_extension("kicad_pro").exists() {
        std::fs::write(copy.with_extension("kicad_pro"), "{}").unwrap();
    }

    let mut first: Vec<(&str, f64, Option<f64>, String)> = vec![];
    let (doc, took) = timed(|| Document::open(&copy));
    let mut doc = doc.unwrap();
    first.push(("`Document::open`", took, None, format!("{:.1} MB", std::fs::metadata(&copy).unwrap().len() as f64 / 1e6)));
    let (scene, took) = timed(|| doc.scene().unwrap());
    first.push(("`Document::scene`, cold", took, None, format!("{} shapes", scene.items().len())));
    let (lines, took) = timed(|| doc.unrouted().unwrap().iter().map(|u| u.lines.len()).sum::<usize>());
    first.push(("`unrouted`, cold", took, None, format!("{lines} missing connections")));
    let (mesh, took) = timed(|| canvas::prepare(&scene, FRAME));
    first.push(("Mesh of the whole board, 1×", 0., Some(took), String::new()));
    drop(mesh);
    let mut view = Viewport::default();
    view.measure(FRAME);
    view.fit(scene.bounds());
    let (center, scale) = view.camera();
    let (mesh, took) = timed(|| Prepared::at(&scene, FRAME, Some((center, scale * 15.))));
    first.push(("Mesh at 15× zoom", 0., Some(took), String::new()));
    drop((mesh, doc, scene));

    let (read, took) = timed(|| Sheet::load(&copy, Some(FRAME)).unwrap());
    let (mut sheet, new) = timed(|| Sheet::new(read));
    first.push(("`Sheet::load` + `Sheet::new`: all of it once more", took + new, None, format!("`Sheet::new` {new:.1}")));
    sheet.view.measure(FRAME);
    // As fine as one routes with. On a coarse one the clicks would miss what they are at.
    sheet.view.grid_mm = 0.05;
    sheet.tools.grid = sheet.view.active_grid_mm();
    sheet.tools.follow_board(dimensions::Style::of(sheet.doc.path()));
    sheet.tools.follow_layer();
    let peer = Document::join(&copy).unwrap();
    assert!(sheet.doc.served(), "The document is to be shared, as with agents at work");

    let mut b = Bench { sheet, _peer: peer, dir, copy, filter: Default::default(), at: Default::default(), all: vec![], cat: 1, made: 0, first: None, rows: vec![] };
    eprintln!("{} on {} {}{}", src.file_name().unwrap().to_string_lossy(), std::env::consts::OS, std::env::consts::ARCH, if cfg!(debug_assertions) { ", DEBUG BUILD" } else { "" });
    if nameless > 0 {
        eprintln!("NOTE: {nameless} items of this board have the nil UUID, with which the engine cannot read its zones or tracks. The copy has new ones for them.");
    }
    b.case(1, "Load", |b| {
        for (op, took, mesh, notes) in first {
            b.behind(op, took + mesh.unwrap_or(0.), notes);
        }
        Ok(())
    });
    b.case(1, "Outline panel", outline);
    let found = caught(|| targets(&mut b.sheet));
    match found {
        Ok(at) => b.at = at,
        Err(why) => eprintln!("Nothing to take hold of: {why}"),
    }
    let bounds = b.sheet.scene.bounds();
    b.all = b.sheet.picking(&b.filter).1.within(bounds, true);
    let t = &b.at;
    eprintln!(
        "{} shapes, {} selectable; not locked: {} footprints, {} tracks, {} vias; part with {} joined pads; nets {:?} and {:?}",
        b.sheet.scene.items().len(), b.all.len(), t.parts.len(), t.tracks.len(), t.vias.len(), t.joined.map_or(0, |j| j.2), t.large, t.medium,
    );
    b.first = b.sheet.doc.text().ok();

    selecting(&mut b);
    moving(&mut b);
    dragging(&mut b);
    transforming(&mut b);
    routing(&mut b);
    inspecting(&mut b);
    let same = b.first.is_some() && b.verify("At the end");
    zones(&mut b);
    checking(&mut b);

    report(&b.rows);
    eprintln!("\nAfter the undos of categories 1 to 6 and 8 the board {}.", if same { "is the same, byte for byte" } else { "IS NOT THE SAME as at first: KB_OPS_VERIFY=1 says after which case" });
}

fn report(rows: &[Row]) {
    let mut out = String::from("\n| Category | Operation | Interactive/Move (ms) | Commit/Apply (ms) | Refresh/Paint (ms) | Notes / Flag |\n|---|---|---:|---:|---:|---|\n");
    for cat in 1..=CATEGORIES.len() {
        rows.iter().filter(|r| r.cat == cat).for_each(|r| out += &(r.line() + "\n"));
    }
    out += "\nInteractive is one frame on the CPU, paint included: ⚠️ FRAME over 8.3 ms, 🔴 STALL over 16.7 ms. Commit and refresh count together: ⚠️ SLOW over 150 ms, 🔴 FREEZE over 500 ms. ⏳ BACKGROUND is on another thread in the app.\n";
    let mut top = |title: &str, kind: Kind, of: fn(&Row) -> Option<f64>| {
        let mut all: Vec<(f64, &Row)> = rows.iter().filter(|r| r.kind == kind).filter_map(|r| Some((of(r)?, r))).collect();
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
        out += &format!("\n### {title}\n\n| # | ms | Category | Operation | Flag |\n|---:|---:|---|---|---|\n");
        for (i, (ms, r)) in all.iter().take(15).enumerate() {
            out += &format!("| {} | {ms:.2} | {} | {} | {} |\n", i + 1, CATEGORIES[r.cat - 1], r.op, r.flag());
        }
    };
    top("Top 15 Slowest Interactive Ops", Kind::Blocks, |r| r.live);
    top("Top 15 Slowest Commit/One-Shot Ops", Kind::Blocks, Row::once);
    top("Slowest on another thread", Kind::Behind, Row::once);
    let skipped = rows.iter().filter(|r| r.kind == Kind::Skipped).count();
    eprintln!("{out}\n{} measured, {skipped} skipped.", rows.len() - skipped);
}

/// What `studio_outline` reads for the host's list after each change.
fn outline(b: &mut Bench) -> Done {
    let (s, mut first) = (&mut b.sheet, vec![]);
    for when in ["cold", "again"] {
        let (parts, a) = timed(|| s.doc.part_lines(&s.scene));
        let (_, sorted) = timed(|| s.outline_parts(true));
        let (nets, n) = timed(|| {
            s.doc.nets().map(|nets| {
                let mut nets: Vec<String> = nets.into_iter().map(|n| n.0).filter(|n| !n.is_empty()).collect();
                nets.sort_by_cached_key(|n| crate::editors::library::natural(n));
                nets
            })
        });
        let (zones, z) = timed(|| s.doc.zones());
        let notes = format!("part_lines {a:.1}, outline_parts {sorted:.1}, nets {n:.1}, zones {z:.1}; {} parts, {} nets, {} zones", parts?.len(), nets?.len(), zones?.len());
        first.push((format!("`studio_outline`, {when}"), sorted + n + z + if when == "cold" { a } else { 0. }, notes));
    }
    for (op, ms, notes) in first {
        b.row(op, None, Some(ms), None, notes);
    }
    Ok(())
}

fn selecting(b: &mut Bench) {
    b.case(2, "Click", |b| {
        b.near(b.part()?.1);
        let [x0, y0, x1, y1] = b.sheet.scene.bounds();
        let empty = (0..6).map(|i| [x1 + 3., y0 + (y1 - y0) * f64::from(i) / 6.]).collect();
        let kinds: [(&str, Vec<XY>); 5] = [
            ("footprint", b.at.parts.iter().take(6).map(|p| p.1).collect()),
            ("track", b.at.tracks.iter().take(6).map(mid).collect()),
            ("via", b.at.vias.iter().take(6).map(mid).collect()),
            ("pad", b.at.pads.iter().take(6).map(|p| p.1).collect()),
            ("empty", empty),
        ];
        let (mut all, mut said, mut found) = (vec![], vec![], 0);
        for (name, spots) in kinds {
            let ms: Vec<f64> = spots.iter().map(|&at| {
                let (hit, ms) = timed(|| b.sheet.picking(&b.filter).1.hit(at));
                found += usize::from(hit.is_some());
                ms
            }).collect();
            said.push(format!("{name} {:.2}", middle(ms.clone()).0));
            all.extend(ms);
        }
        let n = all.len();
        let (median, p95) = middle(all);
        b.row(format!("Click: hit test, median of {n}"), Some(median), None, None, format!("p95 {p95:.2}; {}; {found} hit; board {:.0}×{:.0} mm", said.join(", "), x1 - x0, y1 - y0));
        b.row(format!("Click: hit test, p95 of {n}"), Some(p95), None, None, "");
        Ok(())
    });
    b.case(2, "Marquee", |b| {
        b.near(b.part()?.1);
        let [x0, y0, x1, y1] = b.sheet.scene.bounds();
        for (name, touching) in [("crossing", true), ("enclosed", false)] {
            let (mut all, mut most) = (vec![], 0);
            for i in 0..30u32 {
                let at = [x0 + (x1 - x0) * f64::from(i * 37 % 30) / 30., y0 + (y1 - y0) * f64::from(i * 17 % 30) / 30.];
                let (got, ms) = timed(|| {
                    let mut pick = b.sheet.picking(&b.filter).1;
                    let area = [at[0], at[1], at[0] + 12., at[1] + 9.];
                    let got = pick.within(area, touching);
                    if touching { pick.whole(got) } else { pick.whole_contained_rect(got, area) }
                });
                all.push(ms);
                most = most.max(got.len());
            }
            let (median, p95) = middle(all);
            b.row(format!("Marquee 12×9 mm, {name}: median of 30"), Some(median), None, None, format!("p95 {p95:.2}; at most {most} items"));
        }
        Ok(())
    });
    b.case(2, "Select All", |b| {
        let bounds = b.sheet.scene.bounds();
        let (all, took) = timed(|| b.sheet.picking(&b.filter).1.within(bounds, true));
        b.sheet.tools.choose(&all);
        let split = Split { edit: took, ..b.sync()? };
        b.row("Select All: frame with `sel_cache_build`", Some(split.total()), None, Some(split.paint), format!("{} items; {}", all.len(), split.said()));
        let split = b.sync()?;
        b.row("Select All: the next frame", Some(split.total()), None, Some(split.paint), split.said());
        for again in ["", ", again"] {
            let (names, ms) = timed(|| comment::collect_names(&mut b.sheet, true).0);
            b.row(format!("Select All: `event_names`{again}"), Some(ms), None, None, format!("{} references, {} nets", names.references.len(), names.nets.len()));
            let (fields, ms) = timed(|| several::fields_typed(&mut b.sheet));
            fields?;
            b.row(format!("Select All: `fields_typed`{again}"), Some(ms), None, None, "");
        }
        Ok(())
    });
    for (size, net) in [("largest", b.at.large.clone()), ("medium", b.at.medium.clone())] {
        b.case(2, &format!("Connected net, {size}"), |b| {
            let line = b.at.tracks.iter().chain(&b.at.vias).find(|l| l.net == net).cloned().ok_or(format!("{net} has no track or via"))?;
            b.near(mid(&line));
            let (ids, a) = timed(|| b.sheet.doc.connection(&[line.id], None));
            let ids = ids?;
            b.sheet.tools.choose(&ids);
            let split = Split { edit: a, ..b.sync()? };
            b.row(format!("Select connected, {size} net"), Some(split.total()), None, Some(split.paint), format!("{net}: {} items; {}", ids.len(), split.said()));
            let (ids, a) = timed(|| b.sheet.doc.net_items(&net));
            let ids = ids?;
            b.sheet.tools.choose(&ids);
            let split = Split { edit: a, ..b.sync()? };
            b.row(format!("Select all of the {size} net"), Some(split.total()), None, Some(split.paint), format!("{net}: {} items; {}", ids.len(), split.said()));
            Ok(())
        });
        b.case(2, &format!("Highlight, {size}"), |b| {
            for (name, on) in [("Highlight", true), ("Clear highlight of", false)] {
                let (done, edit) = timed(|| if on { b.sheet.highlight(Some(&net)) } else { b.sheet.clear_highlight() });
                done?;
                let split = Split { edit, ..b.sync()? };
                b.row(format!("{name} the {size} net"), Some(split.total()), None, Some(split.paint), format!("{net}; {}", split.said()));
            }
            Ok(())
        });
    }
    b.case(2, "Layers", |b| {
        b.near(b.part()?.1);
        b.sync()?;
        let id = |b: &Bench, name: &str| b.sheet.layers.iter().find(|l| l.name == name).map(|l| l.id).ok_or(format!("There is no {name}"));
        let (front, back) = (id(b, FRONT)?, id(b, "B.Cu")?);
        b.sheet.scene.active_layer = Some(front);
        b.sync()?;
        type Change = fn(&mut Scene, i32, i32);
        let changes: [(&str, Change); 6] = [
            ("F.Cu → B.Cu", |s, _, back| s.active_layer = Some(back)),
            ("High contrast on", |s, _, _| s.high_contrast = s.high_contrast.toggle()),
            ("B.Cu → F.Cu in high contrast", |s, front, _| s.active_layer = Some(front)),
            ("High contrast off", |s, _, _| s.high_contrast = s.high_contrast.toggle()),
            ("Hide B.Cu", |s, _, back| _ = s.hidden.insert(back)),
            ("Show B.Cu", |s, _, back| _ = s.hidden.remove(&back)),
        ];
        for (op, change) in changes {
            let (_, edit) = timed(|| {
                change(&mut b.sheet.scene, front, back);
                b.sheet.tools.layer = if b.sheet.scene.active_layer == Some(back) { "B.Cu" } else { FRONT }.into();
                b.sheet.tools.follow_layer();
            });
            let split = Split { edit, ..b.sync()? };
            b.row(format!("Layers: {op}"), Some(split.total()), None, Some(split.paint + split.mesh), split.said());
        }
        Ok(())
    });
}

fn moving(b: &mut Bench) {
    b.case(3, "Move 1 footprint", |b| {
        let (id, at) = b.part()?;
        b.near(at);
        b.carry("Move 1 footprint", &[id], at, Carry { flip: true, ..MOVE })
    });
    b.case(3, "Move 1 via", |b| {
        let via = b.a_via()?;
        b.near(via.pts[0]);
        b.carry("Move 1 via", &[via.id], via.pts[0], Carry { turn: false, ..MOVE })
    });
    b.case(3, "Move 1 track", |b| {
        let track = b.a_track()?;
        b.near(mid(&track));
        b.carry("Move 1 track", &[track.id], mid(&track), Carry { turn: false, ..MOVE })
    });
    b.case(3, "Move 50 items", |b| {
        let at = b.part()?.1;
        b.near(at);
        let ids = b.around(at, 10, 25, 15);
        b.carry("Move 50 items", &ids, at, MOVE)
    });
    b.case(3, "Move the board", |b| {
        let [x0, y0, x1, y1] = b.sheet.scene.bounds();
        b.carry("Move the whole board", &b.all.clone(), [(x0 + x1) / 2., (y0 + y1) / 2.], MOVE)
    });
}

fn dragging(b: &mut Bench) {
    b.case(4, "Drag 1 footprint", |b| {
        let (id, at) = b.part()?;
        b.near(at);
        let op = format!("Drag 1 footprint, {} pads with tracks", b.at.joined.map_or(0, |j| j.2));
        b.carry(&op, &[id], at, DRAG)
    });
    for (name, via) in [("signal", b.at.via.clone()), ("largest net", b.at.plane_via.clone())] {
        b.case(4, &format!("Drag 1 via, {name}"), |b| {
            let via = via.ok_or("The board has none that is not locked")?;
            b.near(via.pts[0]);
            let op = format!("Drag 1 via, {name}");
            let Err(why) = b.carry(&op, &[via.id], via.pts[0], DRAG) else { return Ok(()) };
            // It is hemmed in. What a commit takes is then told by another that is not.
            let others: Vec<Line> = b.at.vias.iter().rev().filter(|v| (v.net == via.net) == (via.net == b.at.large) && !v.net.is_empty() && v.id != via.id).take(40).cloned().collect();
            for v in others {
                for step in [[0.1, 0.05], [-0.1, -0.05]] {
                    let at = v.pts[0];
                    b.near(at);
                    b.sheet.tools.choose(&[v.id]);
                    let (tools, mut pick) = b.sheet.picking(&b.filter);
                    tools.point(at);
                    tools.pick_up(true, false, &mut pick);
                    let to = [at[0] + step[0], at[1] + step[1]];
                    b.mouse(to)?;
                    let (edits, before) = timed(|| b.click(to, 1, Mods::default()));
                    if let Ok(edits) = edits && !edits.is_empty() {
                        return b.commit(format!("{op}: commit"), &edits, before, "another via, as the first had no way out");
                    }
                    b.sheet.tools.cancel();
                }
            }
            Err(why)
        });
    }
    b.case(4, "Drag 1 track", |b| {
        let track = b.a_track()?;
        b.near(mid(&track));
        // Aside, as along itself it has nowhere to go.
        let [from, to] = [track.pts[0], track.pts[1]];
        let long = far(from, to).max(1e-6);
        let step = [-(to[1] - from[1]) / long * 0.05, (to[0] - from[0]) / long * 0.05];
        b.carry("Drag 1 track", &[track.id], mid(&track), Carry { step, ..DRAG })
    });
    b.case(4, "Drag 10 footprints", |b| {
        let at = b.part()?.1;
        b.near(at);
        let ids = b.around(at, 10, 0, 0);
        b.carry("Drag 10 footprints", &ids, at, Carry { moves: 5, ..DRAG })
    });
}

fn transforming(b: &mut Bench) {
    for (n, over) in [(1, false), (50, false), (1, true), (10, true)] {
        let op = format!("{} {}", if over { "Flip" } else { "Rotate" }, if n == 50 { "50 items".into() } else { format!("{n} footprint{}", if n > 1 { "s" } else { "" }) });
        b.case(5, &op, |b| {
            let (id, at) = b.part()?;
            b.near(at);
            let ids = match n {
                1 => vec![id],
                50 => b.around(at, 10, 25, 15),
                n => b.around(at, n, 0, 0),
            };
            b.turn(&op, &ids, over)
        });
    }
    for n in [1, 50] {
        let what = if n == 1 { "1 footprint" } else { "50 items" };
        let pick = move |b: &mut Bench| -> Done<(Vec<u64>, XY)> {
            let (id, at) = b.part()?;
            b.near(at);
            Ok((if n == 1 { vec![id] } else { b.around(at, 10, 25, 15) }, at))
        };
        b.case(5, &format!("Copy and paste {what}"), |b| {
            let (ids, at) = pick(b)?;
            b.sheet.tools.choose(&ids);
            b.sync()?;
            let (text, copy) = timed(|| b.sheet.doc.copy_out(&ids, [0.; 2]));
            let text = text?;
            b.row(format!("Copy {what}"), None, Some(copy), None, format!("{:.0} kB", text.len() as f64 / 1e3));
            let (held, edit) = timed(|| -> Done {
                let text = crate::editors::board_format::fitted(text, b.sheet.doc.board_version()?)?.0;
                let shapes = glimpse(&text, true)?.shapes;
                b.sheet.tools.hold(text, shapes, at);
                Ok(())
            });
            held?;
            let split = Split { edit, ..b.sync()? };
            b.row(format!("Paste {what}: in the hand"), Some(split.total()), None, Some(split.paint), split.said());
            let to = b.glide(&format!("Paste {what}"), at, [0.5, 0.25], 10)?;
            let (edits, before) = timed(|| b.click(to, 1, Mods::default()));
            b.commit(format!("Paste {what}: commit"), &edits?, before, "")
        });
        b.case(5, &format!("Duplicate {what}"), |b| {
            let (ids, at) = pick(b)?;
            b.carry(&format!("Duplicate {what}"), &ids, at, Carry { copy: true, turn: false, ..MOVE })
        });
    }
    for n in [1, 500] {
        b.case(5, &format!("Lock {n}"), |b| {
            let (id, at) = b.part()?;
            let ids = if n == 1 { vec![id] } else { b.around(at, 100, 300, 100) };
            for (name, value) in [("Lock", "yes"), ("Unlock", "no")] {
                let changes = ids.iter().map(|id| (*id, "Locked".into(), value.into())).collect();
                b.commit(format!("{name} {} item{}", ids.len(), if n > 1 { "s" } else { "" }), &[Edit::SetProperties { changes }], 0., "")?;
            }
            Ok(())
        });
    }
    b.case(5, "Delete 1 track", |b| {
        let id = b.a_track()?.id;
        b.commit("Delete 1 track", &[Edit::Delete { ids: vec![id] }], 0., "")
    });
    b.case(5, "Delete 1 footprint", |b| {
        let id = b.part()?.0;
        b.commit("Delete 1 footprint", &[Edit::Delete { ids: vec![id] }], 0., "")
    });
    b.case(5, "Undo and redo after 1 edit", |b| {
        let id = b.part()?.0;
        b.apply(&[Edit::Move { ids: vec![id], delta: [1., 0.5] }])?;
        b.back_and_forth("the move of 1 footprint")
    });
    b.case(5, "Delete 100 items", |b| {
        let at = b.part()?.1;
        let ids = b.around(at, 10, 60, 30);
        b.commit(format!("Delete {} items", ids.len()), &[Edit::Delete { ids: ids.clone() }], 0., "")?;
        b.back_and_forth(&format!("the deletion of {} items", ids.len()))
    });
    b.case(5, "Undo and redo after a move of the board", |b| {
        b.apply(&[Edit::Move { ids: b.all.clone(), delta: [5., 2.] }])?;
        b.back_and_forth("the move of the whole board")
    });
}

fn routing(b: &mut Bench) {
    b.case(6, "Route 1 track", |b| {
        // Where nothing is missing a track may still start at any pad or via.
        let from: Vec<(XY, String)> = b.at.pads.iter().map(|p| (p.1, FRONT.to_owned())).chain(b.exits()).collect();
        let mut why = "The board has no pad or via with a net".to_owned();
        for (at, layer) in from {
            b.near(at);
            match b.take_up(Mode::Route, at, &layer)? {
                Err(e) => why = e,
                Ok(split) => {
                    b.row("Route: start at a pad or via", Some(split.total()), None, Some(split.paint), split.said());
                    let to = b.glide("Route", at, [0.15, 0.1], 10)?;
                    let (split, refused) = b.press_v(to)?;
                    b.row("Route: `V` where that ends", Some(split.total()), None, Some(split.paint), format!("{}{}", split.said(), refused.map_or(String::new(), |w| format!("; refused: {w}"))));
                    return Ok(());
                }
            }
        }
        Err(why)
    });
    b.case(6, "Route to another layer", |b| {
        // From vias to places with room for another, the nearest first. A full board refuses many.
        let (rooms, exits, began) = (b.rooms(400), b.exits(), Instant::now());
        let mut ways: Vec<(f64, XY, &str, XY)> = rooms.iter().flat_map(|to| exits.iter().map(|(at, layer)| (far(*at, *to), *at, &**layer, *to))).filter(|w| w.0 > 1.5).collect();
        ways.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut why, mut tries) = ("No place has room for a via".to_owned(), 0);
        for (_, at, layer, to) in ways {
            if began.elapsed() > Duration::from_secs(60) {
                break;
            }
            tries += 1;
            match b.route(at, layer, to) {
                Ok(()) => return Ok(()),
                Err(e) => why = e,
            }
            b.sheet.tools.set_mode(Mode::Select);
            b.sheet.tools.left.clear();
        }
        Err(format!("{tries} tries; the last: {why}"))
    });
    b.case(6, "Route a differential pair", |b| {
        let mut why = "The board has no pair with tracks of 1 mm".to_owned();
        for t in b.pairs()? {
            let at = mid(&t);
            b.near(at);
            match b.take_up(Mode::Pair, at, t.layers.first().map_or(FRONT, |l| l))? {
                Err(e) => why = e,
                Ok(split) => {
                    b.row("Pair: start", Some(split.total()), None, Some(split.paint), format!("{}; {}", t.net, split.said()));
                    return b.glide("Pair", at, [0.15, 0.1], 5).map(drop);
                }
            }
        }
        Err(why)
    });
    b.case(6, "Commit a differential pair", |b| {
        let (pairs, began) = (b.pairs()?, Instant::now());
        let (mut why, mut tries) = ("The board has no pair with tracks of 1 mm".to_owned(), 0);
        for t in pairs {
            // A little aside from the middle of one that is there, to either hand.
            let (at, long) = (mid(&t), far(t.pts[0], t.pts[1]));
            let along = [0, 1].map(|i| (t.pts[1][i] - t.pts[0][i]) / long);
            b.near(at);
            for turn in [0.5f64, -0.5, 1., -1.] {
                if began.elapsed() > Duration::from_secs(60) {
                    return Err(format!("{tries} tries in 60 s; the last: {why}"));
                }
                tries += 1;
                let to = [at[0] + along[0] - along[1] * turn, at[1] + along[1] + along[0] * turn];
                let (done, before) = timed(|| -> Done<Vec<Edit>> {
                    b.take_up(Mode::Pair, at, t.layers.first().map_or(FRONT, |l| l))??;
                    b.mouse(to)?.1.map_or(Ok(()), Err)?;
                    let edits = b.finish()?;
                    if edits.is_empty() { Err("Nothing of it was fixed".into()) } else { Ok(edits) }
                });
                match done.and_then(|edits| b.commit("Pair: start, finish and commit", &edits, before, &t.net)) {
                    Ok(()) => return Ok(()),
                    Err(e) => why = e,
                }
                b.sheet.tools.set_mode(Mode::Select);
                b.sheet.tools.left.clear();
            }
        }
        Err(format!("{tries} tries; the last: {why}"))
    });
    b.case(6, "Place a via", |b| {
        let mut why = "No place has room for a via".to_owned();
        for (i, at) in b.rooms(40).into_iter().enumerate() {
            b.near(at);
            b.sheet.tools.set_mode(Mode::Via);
            b.sync()?;
            if i == 0 {
                b.glide("Via: hover", [at[0] - 3.3, at[1] - 2.2], [0.3, 0.2], 10)?;
            }
            let (edits, before) = timed(|| b.click(at, 1, Mods::default()));
            match b.commit("Via: place and commit", &edits?, before, "") {
                Ok(()) => return Ok(()),
                Err(e) => why = e,
            }
        }
        Err(why)
    });
    b.case(6, "Draw a line", |b| {
        let at = b.part()?.1;
        b.near(at);
        b.sheet.tools.layer = "F.SilkS".into();
        b.sheet.tools.set_mode(Mode::Graphic(GraphicKind::Line));
        b.click(at, 1, Mods::default())?;
        b.glide("Line", at, [0.5, 0.25], 5)?;
        let (layer, to) = ("F.SilkS".to_owned(), [at[0] + 5., at[1]]);
        b.sheet.tools.cancel();
        b.commit("Line: commit", &[Edit::Graphic { layer: layer.clone(), width: 0.1, shape: Graphic::Line(at, to) }], 0., "")?;
        b.commit("Rectangle: commit", &[Edit::Graphic { layer: layer.clone(), width: 0.1, shape: Graphic::Rect(at, [to[0], to[1] + 3.]) }], 0., "")?;
        b.commit("Text: commit", &[Edit::Text { layer, at, text: "Benchmark".into(), height: 1., pen: None }], 0., "")
    });
    b.case(6, "Place a footprint", |b| {
        let lib = b.dir.path().join("T.pretty");
        std::fs::create_dir_all(&lib).map_err(|e| e.to_string())?;
        let table = r#"(fp_lib_table (version 7) (lib (name "T")(type "KiCad")(uri "${KIPRJMOD}/T.pretty")(options "")(descr "")))"#;
        let pad = |n: u32, x: f64| format!(r#"(pad "{n}" smd roundrect (at {x} 0) (size 0.54 0.64) (layers "F.Cu" "F.Mask" "F.Paste") (roundrect_rratio 0.25))"#);
        let part = format!(
            r#"(footprint "R" (version 20241229) (generator "pcbnew") (layer "F.Cu") (property "Reference" "REF**" (at 0 -1.2 0) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15)))) (property "Value" "R" (at 0 1.2 0) (layer "F.Fab") (effects (font (size 1 1) (thickness 0.15)))) (attr smd) (fp_rect (start -0.9 -0.5) (end 0.9 0.5) (stroke (width 0.05) (type solid)) (fill no) (layer "F.CrtYd")) {} {})"#,
            pad(1, -0.51), pad(2, 0.51),
        );
        std::fs::write(b.dir.path().join("fp-lib-table"), table).and_then(|_| std::fs::write(lib.join("R.kicad_mod"), part)).map_err(|e| e.to_string())?;
        let at = b.part()?.1;
        b.near(at);
        let (_, edit) = timed(|| b.sheet.tools.set_mode(Mode::PlaceFootprint("T:R".into())));
        let split = Split { edit, ..b.sync()? };
        b.row("Footprint: in the hand", Some(split.total()), None, Some(split.paint), split.said());
        let to = b.glide("Footprint", at, [0.5, 0.25], 10)?;
        let (edits, before) = timed(|| b.click(to, 1, Mods::default()));
        b.commit("Footprint: place and commit", &edits?, before, "")
    });
    for (n, key) in [(1, "Width"), (50, "Width"), (1, "Net"), (50, "Net")] {
        let op = format!("{key} of {n} track{}", if n > 1 { "s" } else { "" });
        b.case(6, &op, |b| {
            let track = b.a_track()?;
            let at = mid(&track);
            b.near(at);
            let ids = if n == 1 { vec![track.id] } else { b.around(at, 0, n, 0) };
            b.sheet.tools.choose(&ids);
            b.sync()?;
            let value = if key == "Net" { b.at.large.clone() } else { format!("{:.3} mm", track.size + 0.013) };
            let edit = match ids[..] {
                [id] => Edit::SetProperty { id, key: key.into(), value },
                _ => Edit::SetProperties { changes: ids.iter().map(|id| (*id, key.into(), value.clone())).collect() },
            };
            b.commit(&op, &[edit], 0., "")
        });
    }
    b.case(6, "Tune a length", |b| {
        b.sheet.tools.tune.take_up(&bulk::tuning::project_of(b.sheet.doc.path()).unwrap_or_default());
        // As much as there is room for, also where the net is as long as a rule asks.
        let spec = b.sheet.tools.tune.now_mut();
        (spec.over, spec.target) = (true, 0.);
        let mut long: Vec<Line> = b.at.tracks.iter().filter(|t| t.net != b.at.large && far(t.pts[0], t.pts[1]) > 3.).cloned().collect();
        long.sort_by_key(|t| (far(t.pts[0], t.pts[1]) - 12.).abs() as u64);
        let mut why = "The board has no track of 3 mm".to_owned();
        let tries = long.len().min(15);
        for (i, t) in long.into_iter().take(tries).enumerate() {
            let (from, to) = (t.pts[0], t.pts[1]);
            let on = |part: f64| [from[0] + (to[0] - from[0]) * part, from[1] + (to[1] - from[1]) * part];
            b.near(on(0.2));
            b.sheet.tools.set_mode(Mode::Tune);
            b.sheet.tools.layer = t.layers.first().cloned().unwrap_or(FRONT.into());
            b.sync()?;
            let (hover, refused) = b.mouse(on(0.2))?;
            if let Some(e) = refused {
                why = e;
                continue;
            }
            if let Err(e) = b.click(on(0.2), 1, Mods::default()) {
                why = e;
                continue;
            }
            if !b.sheet.tools.busy() {
                why = "No track was taken up".into();
                continue;
            }
            b.row("Tune: hover over a track", Some(hover.total()), None, Some(hover.paint), format!("{:.1} mm; {}", far(from, to), hover.said()));
            let step = [(to[0] - from[0]) * 0.1, (to[1] - from[1]) * 0.1];
            let rows = b.rows.len();
            let end = b.glide("Tune: meanders", on(0.2), step, 5)?;
            let (edits, before) = timed(|| b.click(end, 1, Mods::default()));
            match edits.and_then(|edits| b.commit("Tune: commit", &edits, before, "")) {
                Ok(()) => return Ok(()),
                Err(e) => why = e,
            }
            // Of several tries the last one stays in the table.
            if i + 1 < tries {
                b.rows.truncate(rows - 1);
            }
        }
        Err(why)
    });
}

impl Bench {
    /// Vias of signals, on either side.
    fn exits(&self) -> Vec<(XY, String)> {
        let vias = self.at.vias.iter().filter(|v| v.net != self.at.large && !v.net.is_empty());
        vias.flat_map(|v| [(v.pts[0], FRONT.to_owned()), (v.pts[0], "B.Cu".to_owned())]).collect()
    }
    /// Straight tracks of differential pairs, where one can be taken up if the other runs beside it.
    fn pairs(&mut self) -> Done<Vec<Line>> {
        let other = |net: &str| [("P", "N"), ("p", "n"), ("+", "-")].iter().find_map(|(p, n)| Some(format!("{}{n}", net.strip_suffix(p)?)));
        let nets: HashSet<String> = self.sheet.doc.nets()?.into_iter().map(|n| n.0).collect();
        let long = |t: &&Line| far(t.pts[0], t.pts[1]) > 1.;
        Ok(self.at.tracks.iter().filter(long).filter(|t| other(&t.net).is_some_and(|n| nets.contains(&n))).take(150).cloned().collect())
    }
    /// Places on the board, near the middle first, with nothing but pours for 1 mm around.
    fn rooms(&mut self, n: usize) -> Vec<XY> {
        let Ok((_, center)) = self.part() else { return vec![] };
        let [x0, y0, x1, y1] = self.sheet.scene.bounds();
        let mut spots: Vec<XY> = (1..60).flat_map(|i| (1..60).map(move |j| [x0 + (x1 - x0) * f64::from(i) / 60., y0 + (y1 - y0) * f64::from(j) / 60.])).collect();
        spots.sort_by(|a, b| far(*a, center).total_cmp(&far(*b, center)));
        let mut out = vec![];
        for [x, y] in spots {
            let found = self.sheet.picking(&self.filter).1.within([x - 1., y - 1., x + 1., y + 1.], true);
            if !found.is_empty() && found.iter().all(|id| self.sheet.doc.word_of(*id) == Ok("zone")) {
                out.push([x, y]);
                if out.len() == n {
                    break;
                }
            }
        }
        out
    }
    /// The click that a route or a pair starts with, and why there is none from here.
    fn take_up(&mut self, mode: Mode, at: XY, layer: &str) -> Done<Done<Split>> {
        self.sheet.tools.set_mode(mode);
        self.sheet.tools.layer = layer.into();
        self.sync()?;
        let (got, edit) = timed(|| self.click(at, 1, Mods::default()));
        if let Err(why) = got {
            return Ok(Err(why));
        }
        if !self.sheet.tools.busy() {
            return Ok(Err("Nothing starts here".into()));
        }
        Ok(Ok(Split { edit, ..self.sync()? }))
    }
    fn press_v(&mut self, at: XY) -> Done<(Split, Option<String>)> {
        let (why, edit) = timed(|| {
            let (tools, mut pick) = self.sheet.picking(&self.filter);
            tools.via(at, &mut pick);
            pick.error
        });
        Ok((Split { edit, ..self.sync()? }, why))
    }
    /// From a via to this place, through a new one, and a little further.
    fn route(&mut self, at: XY, layer: &str, to: XY) -> Done {
        self.near(to);
        self.take_up(Mode::Route, at, layer)??;
        let (_, refused) = self.mouse(to)?;
        refused.map_or(Ok(()), Err)?;
        let (split, refused) = self.press_v(to)?;
        refused.map_or(Ok(()), Err)?;
        self.mouse([to[0] + 0.5, to[1] + 0.25])?;
        let (edits, before) = timed(|| self.finish());
        let edits = edits?;
        self.commit("Route with a via: finish and commit", &edits, before, &format!("{:.1} mm", far(at, to)))?;
        self.row("Route with a via: `V`, with room for it", Some(split.total()), None, Some(split.paint), split.said());
        Ok(())
    }
    /// `End`: what is drawn is done here.
    fn finish(&mut self) -> Done<Vec<Edit>> {
        let (tools, mut pick) = self.sheet.picking(&self.filter);
        let edits = tools.finish_here(&mut pick);
        match pick.error {
            Some(why) if edits.is_empty() => Err(why),
            _ => Ok(edits),
        }
    }
    /// A fill, and its copper in the board.
    fn fill(&mut self, op: &str, only: Vec<String>, notes: &str) -> Done {
        let (fill, start) = timed(|| self.sheet.doc.start_fill());
        let fill = fill?.with_only_zones(only);
        self.row(format!("{op}: start"), None, Some(start), None, notes);
        let (filled, took) = capped(None, move || fill.run())?;
        self.behind(format!("{op}: fill"), took, "");
        let was = self.sheet.doc.revision();
        let (done, apply) = timed(|| self.sheet.doc.finish_fill(None, filled));
        self.made += usize::from(self.sheet.doc.revision() != was);
        done?;
        let (done, refresh) = timed(|| self.sheet.refresh());
        done?;
        let next = self.sync()?;
        self.row(format!("{op}: commit"), None, Some(apply), Some(refresh), format!("then a frame of {:.1}: {}", next.total(), next.said()));
        Ok(())
    }
}

fn zones(b: &mut Bench) {
    let area = |ring: &[XY]| ring.iter().zip(ring.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f64>().abs() / 2.;
    let mut all: Vec<(f64, crate::engine::ZoneLine)> = b.sheet.doc.zones().unwrap_or_default().into_iter().filter(|z| !z.rule && !z.outline.is_empty()).map(|z| (area(&z.outline[0]) * z.layers.len() as f64, z)).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    // KiCad's order of pours can forbid to fill one alone. The next one does then.
    let some = |all: Vec<&(f64, crate::engine::ZoneLine)>| all.into_iter().take(5).cloned().collect::<Vec<_>>();
    let ends = [("the smallest zone", some(all.iter().collect())), ("the largest zone", some(all.iter().rev().collect()))];
    let ids: Vec<u64> = all.iter().map(|z| z.1.id).collect();
    b.case(7, "Unfill", |b| {
        let filled = all.iter().rev().find(|z| z.1.filled).ok_or("No zone is filled")?;
        b.commit("Unfill 1 zone", &[Edit::Unfill { ids: vec![filled.1.id] }], 0., &format!("{:.0} mm²", filled.0))?;
        b.commit(format!("Unfill all {} zones", ids.len()), &[Edit::Unfill { ids: ids.clone() }], 0., "")
    });
    b.case(7, "Drag a corner of a zone", |b| {
        let (_, zone) = all.iter().find(|z| b.sheet.doc.kind(z.1.id).is_ok_and(|k| !k.1)).ok_or("The board has no zone that is not locked")?;
        // Away from the middle of the zone, so that the outline does not cross itself.
        let ring = &zone.outline[0];
        let corner = ring[0];
        let center = [0, 1].map(|i| ring.iter().map(|p| p[i]).sum::<f64>() / ring.len() as f64);
        let long = far(corner, center).max(1e-6);
        let step = [0, 1].map(|i| (corner[i] - center[i]) / long * 0.1);
        b.near(corner);
        b.sheet.tools.choose(&[zone.id]);
        b.sync()?;
        let reach = 5. / b.sheet.view.px_per_mm();
        if !b.sheet.tools.on_grip(corner, reach) {
            return Err("Its corner cannot be taken hold of".into());
        }
        b.click(corner, 1, Mods::default())?;
        let to = b.glide("Zone corner", corner, step, 10)?;
        let (edits, before) = timed(|| {
            let (tools, mut pick) = b.sheet.picking(&b.filter);
            tools.up(to, &mut pick)
        });
        let (edits, note) = if edits.is_empty() {
            let mut outline = zone.outline.clone();
            outline[0][0] = to;
            (vec![Edit::Redraw { id: zone.id, figure: Figure::Poly(outline), also: None }], "the tool gave no edit: written directly")
        } else {
            (edits, "")
        };
        b.commit("Zone corner: commit", &edits, before, note)
    });
    for (name, zones) in ends {
        b.case(7, &format!("Refill {name}"), |b| {
            let (mut why, n) = ("The board has no zone".to_owned(), zones.len());
            for (i, (size, zone)) in zones.into_iter().enumerate() {
                let (uuid, rows) = (b.sheet.doc.uuid(zone.id)?, b.rows.len());
                match b.fill(&format!("Refill {name}"), vec![uuid], &format!("no. {} by size: {size:.0} mm² on {} layers, {}", i + 1, zone.layers.len(), zone.layers.first().map_or("", |l| l))) {
                    Ok(()) => return Ok(()),
                    Err(e) if e.contains("TIMEOUT") => return Err(e),
                    Err(e) => why = e,
                }
                // Of several tries the last one stays in the table.
                if i + 1 < n {
                    b.rows.truncate(rows);
                }
            }
            Err(why)
        });
    }
}

fn inspecting(b: &mut Bench) {
    b.case(8, "Properties", |b| {
        let (id, at) = b.part()?;
        let pad = b.sheet.doc.own_pads(id).first().copied();
        let picks: [(&str, Vec<u64>); 6] = [
            ("1 footprint", vec![id]),
            ("1 track", b.a_track().map(|t| vec![t.id]).unwrap_or_default()),
            ("1 via", b.a_via().map(|v| vec![v.id]).unwrap_or_default()),
            ("1 pad", pad.into_iter().collect()),
            ("50 mixed items", b.around(at, 10, 25, 15)),
            ("Select All", b.all.clone()),
        ];
        for (name, ids) in picks {
            if ids.is_empty() {
                continue;
            }
            b.sheet.tools.choose(&ids);
            let (fields, ms) = timed(|| several::fields_typed(&mut b.sheet));
            fields?;
            let (again, ms2) = timed(|| several::fields_typed(&mut b.sheet));
            again?;
            b.row(format!("`fields_typed` of {name}"), Some(ms), None, None, format!("{} items; again {ms2:.2}", ids.len()));
        }
        Ok(())
    });
    b.case(8, "Search", |b| {
        let (text, t_text) = timed(|| b.sheet.doc.text());
        let text = text?;
        let (nets, t_nets) = timed(|| b.sheet.doc.net_rows());
        let nets = nets?;
        let file = b.copy.clone();
        let ((rows, t_parse), t_rows) = timed(|| {
            let (tree, parse) = timed(|| sexpr::parse(&text));
            (tree.map(|tree| search_rows::on_board(&tree, &file, &Value::Null, "", nets)), parse)
        });
        let rows = rows.map_err(|e| e.message.to_string())?;
        b.row("Search panel: take the board's text and nets", None, Some(t_text + t_nets), None, format!("text {t_text:.0}, net_rows {t_nets:.0}"));
        b.behind("Search panel: parse and list", t_rows, format!("parse {t_parse:.0}, rows {:.0}", t_rows - t_parse));
        let parts = b.sheet.doc.part_lines(&b.sheet.scene)?;
        let part = parts.iter().find(|p| !p.value.is_empty()).or(parts.first()).cloned().ok_or("The board has no footprint")?;
        for (name, tab, query) in [
            ("reference", search_rows::Tab::Footprints, part.reference),
            ("value", search_rows::Tab::Footprints, part.value),
            ("net", search_rows::Tab::Nets, b.at.medium.clone()),
        ] {
            let of = rows.get(&tab).map(|r| &r[..]).unwrap_or_default();
            let (found, ms) = timed(|| search_rows::arranged(of, tab, &query, [true, false], (0, false), LengthUnit::Mm).len());
            b.row(format!("Search by {name}"), Some(ms), None, None, format!("{query:?}: {found} of {}", of.len()));
        }
        Ok(())
    });
    b.case(8, "Ratsnest", |b| {
        let mut doc = Document::open(&b.copy)?;
        doc.scene()?;
        let (lines, cold) = timed(|| doc.unrouted());
        lines?;
        b.behind("Ratsnest, cold", cold, "`Document::unrouted` after opening");
        let id = b.part()?.0;
        let edit = Edit::Move { ids: vec![id], delta: [1., 0.5] };
        b.sheet.doc.apply(&edit)?;
        b.made += 1;
        b.sheet.doc.scene()?;
        let (lines, ms) = timed(|| b.sheet.doc.unrouted());
        let n: usize = lines?.iter().map(|u| u.lines.len()).sum();
        b.row("Ratsnest after the move of 1 footprint", None, Some(ms), None, format!("{n} missing connections; also part of the refresh of each commit"));
        b.sheet.refresh()
    });
    b.case(8, "Co-editing checks", |b| {
        let (id, at) = b.part()?;
        for (name, ids) in [("1 footprint", vec![id]), ("the whole board", b.all.clone())] {
            b.sheet.tools.choose(&ids);
            b.sync()?;
            {
                let (tools, mut pick) = b.sheet.picking(&b.filter);
                tools.point(at);
                tools.pick_up(false, false, &mut pick);
            }
            b.mouse([at[0] + 0.5, at[1]])?;
            let mut all: [Vec<f64>; 5] = Default::default();
            for i in 0..20 {
                let to = [at[0] + 0.5 + 0.1 * f64::from(i), at[1]];
                b.sheet.tools.moved_to(to, to, 0.1);
                b.sheet.show_tools()?;
                let s = &mut b.sheet;
                let took = [
                    timed(|| _ = s.doc.dirty()).1,
                    timed(|| _ = s.doc.turn().map(drop)).1,
                    timed(|| _ = s.doc.behind()).1,
                    timed(|| _ = s.publish()).1,
                    timed(|| _ = s.mirror()).1,
                ];
                all.iter_mut().zip(took).for_each(|(a, ms)| a.push(ms));
            }
            let of = all.map(middle);
            let said = ["dirty", "turn", "behind", "publish", "mirror"].iter().zip(of).map(|(n, (m, p))| format!("{n} {m:.3} (p95 {p:.3})")).collect::<Vec<_>>().join(", ");
            b.row(format!("Co-editing checks while {name} is moved"), Some(of.iter().map(|o| o.0).sum()), None, None, format!("medians of 20: {said}"));
            b.sheet.tools.cancel();
        }
        Ok(())
    });
    b.case(8, "Save", |b| {
        let id = b.part()?.0;
        b.apply(&[Edit::Move { ids: vec![id], delta: [1., 0.5] }])?;
        let (text, a) = timed(|| b.sheet.doc.text());
        let text = text?;
        b.row("`doc.text()` after an edit", None, Some(a), None, format!("{:.1} MB", text.len() as f64 / 1e6));
        let (done, ms) = timed(|| b.sheet.doc.save());
        done?;
        b.row("`doc.save()`, to the copy", None, Some(ms), None, "");
        // Not with the person's settings, which can put it into a folder of theirs.
        let settings = local_history::repo::Settings::default();
        let file = b.copy.clone();
        for name in ["first", "next"] {
            let now = if name == "first" { text.clone() } else { format!("{text}\n") };
            let (done, ms) = timed(|| local_history::keep_unsaved(&file, now, &settings));
            done?;
            b.behind(format!("Local history: the {name} version"), ms, "");
        }
        Ok(())
    });
}

/// KiCad's own, by its command line.
fn checking(b: &mut Bench) {
    b.case(8, "Rules check (DRC)", |b| {
        let (check, start) = timed(|| b.sheet.doc.start_check());
        let check = check?;
        b.row("Rules check (DRC): start", None, Some(start), None, "the text it is given");
        let stop = Stop::default();
        let theirs = stop.clone();
        let (report, took) = capped(Some(stop), move || check.run_until(&theirs))?;
        let (marks, shown) = timed(|| b.sheet.doc.markers(&report).map(|m| m.len()));
        b.behind("Rules check (DRC): run", took, "");
        b.row("Rules check (DRC): show", None, Some(shown), None, format!("{} markers", marks?));
        Ok(())
    });
}
