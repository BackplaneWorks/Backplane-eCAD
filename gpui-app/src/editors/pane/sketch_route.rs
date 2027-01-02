//! KiCad's Sketch Route: sweep across the connections to route, draw the way they should take, look at the
//! routes, and keep them or not. And its Autoroute Selected, which asks nothing.
use super::*;
use crate::canvas::{Item, Shape, XY};
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::NetSizes;
use std::collections::BTreeSet;
use std::sync::Mutex;

#[path = "sketch_route/gesture.rs"]
mod gesture;
#[cfg(test)]
#[path = "sketch_route/tests.rs"]
mod tests;
#[cfg(test)]
#[path = "sketch_route/window_tests.rs"]
mod window_tests;
use gesture::{Ratline, band, ribbon_half_width, simplify, sweep};

/// How long the engine looks for ways, in ms.
const LIMIT: u64 = 30_000;
/// A double click is a click, a double click and a click again: once one of them has been acted on, the rest of it
/// is not another answer.
const QUIET: Duration = Duration::from_millis(350);

/// A missing connection, from the end it is routed from.
#[derive(Clone, Debug, PartialEq)]
struct Link {
    net: String,
    ids: [u64; 2],
    at: [XY; 2],
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stroke {
    Pick,
    Guide,
}
/// What the engine is looking for.
struct Asked {
    guide: Vec<XY>,
    layer: String,
    /// The board's revision it was asked for.
    revision: u64,
    answer: Arc<Mutex<Option<Result<Value, String>>>>,
}
/// Routes that are not on the board yet.
#[derive(Clone, Debug, Default, PartialEq)]
struct Offer {
    guide: Vec<XY>,
    layer: String,
    revision: u64,
    items: Vec<Sexpr>,
    tracks: Vec<(XY, XY, f64)>,
    vias: Vec<(XY, f64)>,
    failed: Vec<usize>,
    routed: usize,
    of: usize,
    length: f64,
    seconds: f64,
    timed_out: bool,
}
impl Offer {
    fn read(reply: &Value) -> Result<Self, String> {
        if let Some(why) = reply["error"].as_str().filter(|e| !e.is_empty()) {
            return Err(why.to_owned());
        }
        let mut out = Self {
            failed: reply["failed"].as_array().into_iter().flatten().filter_map(|i| Some(i.as_u64()? as usize)).collect(),
            routed: reply["routed"].as_u64().unwrap_or_default() as usize,
            length: reply["length_nm"].as_i64().unwrap_or_default() as f64 / 1e6,
            seconds: reply["elapsed_ms"].as_u64().unwrap_or_default() as f64 / 1000.,
            timed_out: reply["timed_out"].as_bool().unwrap_or_default(),
            ..Self::default()
        };
        for text in reply["items"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let item = sexpr::parse(text).map_err(|e| format!("A route cannot be read: {e}"))?;
            let size = |key| item.get(key).and_then(|w| w.num(0)).unwrap_or_default();
            if let (Some(a), Some(b)) = (item.xy("start"), item.xy("end")) {
                out.tracks.push((a, b, size("width")));
            } else if let Some(at) = item.xy("at") {
                out.vias.push((at, size("size")));
            }
            out.items.push(item);
        }
        Ok(out)
    }
    fn summary(&self) -> String {
        format!("Routed {} of {} connections with {} vias in {:.1} s.", self.routed, self.of, self.vias.len(), self.seconds)
    }
}

/// The tool while it is in hand.
pub(super) struct Sketch {
    /// The items whose connections are picked, as they were picked.
    picks: Vec<Vec<u64>>,
    links: Vec<Link>,
    /// Every missing connection of the board, and what is at its ends.
    lines: Vec<(Link, Ratline)>,
    /// The revision of the board those are from.
    seen: u64,
    stroke: Option<Stroke>,
    press: Option<(XY, bool)>,
    points: Vec<XY>,
    swept: Vec<XY>,
    hits: Vec<usize>,
    asked: Option<Asked>,
    offer: Option<Offer>,
    /// What the last bundle came to.
    last: Option<String>,
    quiet: Option<Instant>,
    cursor: XY,
    /// Half the width the bundle takes, once a guide is drawn for it.
    half: Option<f64>,
    /// Autoroute Selected: straight onto the board, without questions.
    alone: bool,
}

/// The connections between these items, or, where there is none, those that end at one of them. They are routed from
/// the end that was picked, and between two of those from the smaller one.
fn chosen(lines: &[(Link, Ratline)], picks: &[Vec<u64>]) -> Vec<Link> {
    let ids: HashSet<u64> = picks.iter().flatten().copied().collect();
    let (mut between, mut touching) = (vec![], vec![]);
    for (link, line) in lines {
        let has = link.ids.map(|id| ids.contains(&id));
        let turned = match has {
            [false, false] => continue,
            [true, true] => line.size[1] < line.size[0],
            [from, _] => !from,
        };
        let mut link = link.clone();
        if turned {
            link.ids.reverse();
            link.at.reverse();
        }
        if has == [true, true] { between.push(link) } else { touching.push(link) }
    }
    if between.is_empty() { touching } else { between }
}

impl Sketch {
    fn new(picks: Vec<u64>, alone: bool) -> Self {
        Self { picks: if picks.is_empty() { vec![] } else { vec![picks] }, links: vec![], lines: vec![], seen: u64::MAX, stroke: None, press: None, points: vec![], swept: vec![], hits: vec![], asked: None, offer: None, last: None, quiet: None, cursor: [0.; 2], half: None, alone }
    }
    /// Whether it holds something that another program must not take away.
    pub(super) fn busy(&self) -> bool {
        self.stroke.is_some() || self.asked.is_some() || self.offer.is_some() || !self.points.is_empty() || !self.picks.is_empty()
    }
    /// The board has to stay as it is for these.
    fn holds(&self) -> bool {
        self.stroke.is_some() || self.asked.is_some() || self.offer.is_some() || !self.points.is_empty()
    }
    fn collect(&mut self) {
        self.links = chosen(&self.lines, &self.picks);
        self.half = None;
    }
    /// The picks become the ends of these connections, so that picking more adds to them.
    fn pick_only(&mut self, links: &[Link]) {
        self.picks.clear();
        if !links.is_empty() {
            self.picks.push(links.iter().flat_map(|l| l.ids).collect());
        }
    }
    fn drop_stroke(&mut self) {
        (self.stroke, self.press) = (None, None);
        self.points.clear();
        self.swept.clear();
        self.hits.clear();
    }
    fn hit(&mut self, from: XY, to: XY, brush: f64) {
        for i in sweep([from, to], self.lines.iter().map(|l| &l.1), brush) {
            if !self.hits.contains(&i) {
                self.hits.push(i);
            }
        }
    }
    fn end_pick(&mut self) {
        let batch: Vec<u64> = self.hits.iter().flat_map(|&i| self.lines[i].0.ids).collect();
        if !batch.is_empty() {
            self.picks.push(batch);
            self.collect();
        }
        (self.stroke, self.press) = (None, None);
        self.swept.clear();
        self.hits.clear();
    }
    /// The left button goes down. True when that asks for the routes, or takes them.
    fn down(&mut self, at: XY, shift: bool, clicks: usize, now: Instant) -> bool {
        self.cursor = at;
        self.press = None;
        if clicks % 2 == 1 {
            self.press = Some((at, shift));
            return false;
        }
        let answered = self.quiet.is_some_and(|q| now < q);
        if !answered {
            self.quiet = Some(now + QUIET);
        }
        !answered
    }
    /// The mouse, with `px` a pixel in mm.
    fn moved(&mut self, at: XY, px: f64, held: bool) {
        self.cursor = at;
        let away = |p: XY| (at[0] - p[0]).hypot(at[1] - p[1]);
        if !held || self.alone {
            return;
        }
        if self.stroke.is_none() {
            let Some((origin, shift)) = self.press.filter(|p| away(p.0) > 4. * px) else { return };
            // Over the routes on show it starts the guide again.
            (self.offer, self.asked) = (None, None);
            if self.links.is_empty() || shift {
                self.stroke = Some(Stroke::Pick);
                self.swept = vec![origin];
                self.hit(origin, origin, 6. * px);
            } else {
                self.stroke = Some(Stroke::Guide);
                self.points = vec![origin];
            }
        }
        // Points nearer than a few pixels add nothing but noise.
        match self.stroke {
            Some(Stroke::Pick) => {
                let last = self.swept.last().copied().unwrap_or(at);
                if away(last) > 4. * px {
                    self.hit(last, at, 6. * px);
                    self.swept.push(at);
                }
            }
            Some(Stroke::Guide) if self.points.last().is_none_or(|p| away(*p) > 8. * px) => self.points.push(at),
            _ => {}
        }
    }
    /// The button is up again.
    fn up(&mut self, at: XY, px: f64, now: Instant) -> Told {
        self.cursor = at;
        let Some((_, shift)) = self.press.take() else { return Told::Nothing };
        match self.stroke {
            Some(Stroke::Pick) => {
                let last = self.swept.last().copied().unwrap_or(at);
                self.hit(last, at, 6. * px);
                self.end_pick();
                Told::Nothing
            }
            Some(Stroke::Guide) => {
                // A guide by free hand is done by letting go.
                self.points.push(at);
                let guide = simplify(&self.points, 4. * px);
                self.drop_stroke();
                if guide.len() < 2 { Told::Nothing } else { Told::Route(guide) }
            }
            None if self.quiet.is_some_and(|q| now < q) || self.asked.is_some() || self.alone => Told::Nothing,
            None if self.offer.is_some() => {
                self.quiet = Some(now + QUIET);
                Told::Keep
            }
            None if self.links.is_empty() || shift => {
                self.hit(at, at, 6. * px);
                self.end_pick();
                Told::Nothing
            }
            None => {
                if self.points.last() != Some(&at) {
                    self.points.push(at);
                }
                Told::Nothing
            }
        }
    }
    /// Enter, or a double click.
    fn answer(&mut self) -> Told {
        if self.offer.is_some() {
            return Told::Keep;
        }
        if self.links.is_empty() || self.asked.is_some() || self.stroke.is_some() {
            return Told::Nothing;
        }
        let mut guide = std::mem::take(&mut self.points);
        guide.dedup();
        // Too short to be one: without it.
        if guide.len() < 2 {
            guide.clear();
        }
        Told::Route(guide)
    }
    /// Esc steps back before it leaves. False when there is nothing left to step back from.
    fn cancel(&mut self) -> bool {
        if self.alone {
            return false;
        }
        if self.offer.take().is_some() || self.asked.take().is_some() {
            return true;
        }
        let held = self.stroke.is_some() || !self.points.is_empty();
        self.drop_stroke();
        held
    }
    /// One step back: the routes on show, then the guide's last point, then the last pick. False when nothing is left.
    fn step_back(&mut self) -> bool {
        let guide = self.offer.take().map(|o| o.guide).or_else(|| self.asked.take().map(|a| a.guide));
        if let Some(guide) = guide {
            self.points = guide;
        } else if self.points.pop().is_none() {
            if self.picks.pop().is_none() {
                return false;
            }
            self.collect();
        }
        true
    }
    /// The guide as it would be used now.
    fn guide(&self, px: f64) -> Vec<XY> {
        if self.stroke == Some(Stroke::Guide) {
            return simplify(&self.points, 4. * px);
        }
        let mut guide = self.points.clone();
        if self.stroke.is_none() && guide.last().is_some_and(|p| *p != self.cursor) {
            guide.push(self.cursor);
        }
        guide
    }
    /// What the person is at, and the keys for it.
    fn steps(&self, unit: LengthUnit) -> (String, String) {
        const PICK: &str = "Step 1 of 3 · Pick: sweep across the pads or ratsnest lines to route";
        const GUIDE: &str = "Step 2 of 3 · Guide: drag or click the path the tracks should take, then Enter";
        const REVIEW: &str = "Step 3 of 3 · Review: Enter keeps the routes, Esc discards them";
        if self.asked.is_some() {
            return (format!("Routing {}…", routing::many(self.links.len(), "connection")), "Esc: stop".into());
        }
        if let Some(o) = &self.offer {
            let late = if o.timed_out { "Out of time, the rest is left unrouted  ·  " } else { "" };
            return (REVIEW.into(), format!("{late}{} in {:.1} s  ·  Drag: new guide  ·  Layer keys: reroute there  ·  Backspace: redraw the guide", ui::status_bar::format_coord(o.length, unit), o.seconds));
        }
        let (step, keys) = match self.stroke {
            Some(Stroke::Pick) => (PICK, "Release to pick  ·  Shift+sweep adds to the pick"),
            _ if self.links.is_empty() => (PICK, "Sweep: pick  ·  Esc: leave Sketch Route"),
            _ if self.points.is_empty() => (GUIDE, "Enter: route without a guide  ·  Shift+sweep: pick more  ·  Backspace: unpick"),
            _ => (GUIDE, "Enter or double-click: route  ·  Backspace: remove the last point"),
        };
        (step.into(), keys.into())
    }
    /// A few words beside the pointer.
    fn words(&self, layer: &str) -> Option<String> {
        if self.asked.is_some() || self.stroke == Some(Stroke::Guide) {
            // Nothing in the way of the line while it is drawn.
            return None;
        }
        if let Some(o) = &self.offer {
            return Some(match (o.routed, o.vias.len()) {
                (0, _) => "No way found".into(),
                (n, 0) => format!("{n} of {} routed", o.of),
                (n, vias) => format!("{n} of {} routed  ·  {vias} vias", o.of),
            });
        }
        if self.stroke == Some(Stroke::Pick) {
            return Some(format!("{} picked", self.links.len() + self.hits.len()));
        }
        if !self.links.is_empty() {
            return Some(format!("{} picked  ·  {layer}", self.links.len()));
        }
        if self.lines.is_empty() { Some("Nothing left to route".into()) } else { self.last.clone() }
    }
    /// What is drawn over the board, with `px` a pixel in mm and the colour of the layer in hand.
    fn drawn(&self, px: f64, layer: u32) -> Vec<Item> {
        const EDGE: u32 = 0x0000_0099;
        const WHITE: u32 = 0xffff_ffff;
        const PICKED: u32 = 0xffd6_33ff;
        const FAILED: u32 = 0xff4d_40ff;
        let mut out = vec![];
        let mut put = |color, shape| out.push(Item { id: 0, layer: 0, color, shape });
        // With a dark edge it reads on copper of any colour.
        let lines = |put: &mut dyn FnMut(u32, Shape), all: &[[XY; 2]], wide: f64, color: u32| {
            all.iter().for_each(|l| put(EDGE, Shape::Line(l[0], l[1], (wide + 3.) * px)));
            all.iter().for_each(|l| put(color, Shape::Line(l[0], l[1], wide * px)));
        };
        let dot = |put: &mut dyn FnMut(u32, Shape), at: XY, r: f64, color: u32| {
            put(EDGE, Shape::Circle(at, (r + 1.5) * px, 0.));
            put(color, Shape::Circle(at, r * px, 0.));
        };
        let along = |g: &[XY]| g.windows(2).map(|w| [w[0], w[1]]).collect::<Vec<_>>();
        if let Some(o) = &self.offer {
            // Lit up, so that what Enter would add stands apart from the board's own tracks.
            let mut runs: Vec<(Vec<XY>, f64)> = vec![];
            for &(a, b, w) in &o.tracks {
                match runs.last_mut().filter(|r| r.1 == w && r.0.last() == Some(&a)) {
                    Some(run) => run.0.push(b),
                    None => runs.push((vec![a, b], w)),
                }
            }
            runs.iter().flat_map(|(run, w)| band(run, w / 2. + 3. * px)).for_each(|b| put(0x59ff_f266, Shape::Polygon(b.into(), 0.)));
            o.tracks.iter().for_each(|&(a, b, _)| put(0xffff_fff2, Shape::Line(a, b, 1.5 * px)));
            o.vias.iter().for_each(|&(at, d)| put(0xffff_fff2, Shape::Circle(at, d / 2. + 3. * px, 2. * px)));
            along(&o.guide).iter().for_each(|l| put(0xffff_ff59, Shape::Line(l[0], l[1], px)));
            let failed: Vec<[XY; 2]> = o.failed.iter().filter_map(|&i| Some(self.links.get(i)?.at)).collect();
            let r = 6. * px;
            let crosses = failed.iter().flatten().flat_map(|c| [[[c[0] - r, c[1] - r], [c[0] + r, c[1] + r]], [[c[0] - r, c[1] + r], [c[0] + r, c[1] - r]]]);
            let all: Vec<_> = failed.iter().copied().chain(crosses).collect();
            lines(&mut put, &all, 2.5, FAILED);
            return out;
        }
        let guide = self.asked.as_ref().map_or_else(|| self.guide(px), |a| a.guide.clone());
        if guide.len() > 1 {
            if let Some(half) = self.half.filter(|h| *h > 0.) {
                band(&guide, half).into_iter().for_each(|b| put(layer & 0xffff_ff00 | 0x47, Shape::Polygon(b.into(), 0.)));
            }
            lines(&mut put, &along(&guide), 2.5, WHITE);
            // Where it starts, and which way the bundle runs.
            dot(&mut put, guide[0], 4., WHITE);
            let (tip, before) = (guide[guide.len() - 1], guide[guide.len() - 2]);
            let far = (tip[0] - before[0]).hypot(tip[1] - before[1]);
            if far > 0. {
                let head = |long: f64, wide: f64| -> Arc<[XY]> {
                    let d = [(tip[0] - before[0]) / far * px, (tip[1] - before[1]) / far * px];
                    [[tip[0] + d[0] * long * 0.4, tip[1] + d[1] * long * 0.4], [tip[0] - d[0] * long - d[1] * wide, tip[1] - d[1] * long + d[0] * wide], [tip[0] - d[0] * long + d[1] * wide, tip[1] - d[1] * long - d[0] * wide]].into()
                };
                put(EDGE, Shape::Polygon(head(18., 9.), 0.));
                put(WHITE, Shape::Polygon(head(14., 6.3), 0.));
            }
        }
        let picked: Vec<[XY; 2]> = self.links.iter().map(|l| l.at).chain(self.hits.iter().map(|&i| self.lines[i].0.at)).collect();
        lines(&mut put, &picked, 2., PICKED);
        picked.iter().flatten().for_each(|&p| dot(&mut put, p, 4.5, PICKED));
        lines(&mut put, &along(&self.swept), 3.5, 0xffd6_33e6);
        out
    }
}
/// What a gesture comes to.
#[derive(Clone, Debug, PartialEq)]
enum Told {
    Nothing,
    Route(Vec<XY>),
    Keep,
}

impl Sheet {
    pub(super) fn sketching(&self) -> bool {
        self.sketch.as_ref().is_some_and(Sketch::busy)
    }
    /// The missing connections as they are now, with how large the pads at their ends are.
    fn see_ratlines(&mut self) {
        let Some(mut sketch) = self.sketch.take() else { return };
        let mut lines = vec![];
        let all: Vec<(String, [XY; 2], [u64; 2])> = self.unrouted.iter().flat_map(|u| u.lines.iter().zip(u.meta.iter()).map(|(at, m)| {
            (u.net.clone(), *at, [0, 1].map(|i| if m.pads[i] == 0 { m.owners[i] } else { m.pads[i] }))
        })).collect();
        let ends: HashSet<u64> = all.iter().flat_map(|l| l.2).filter(|id| *id != 0).collect();
        // Of a pad only its copper, not the number on it.
        let shapes = self.scene.items();
        let mut boxes: HashMap<u64, canvas::Rect> = HashMap::new();
        let mut add = |id: u64, i: &Item| {
            if ends.contains(&id) && !matches!(i.shape, Shape::Text(..) | Shape::Strokes(..)) {
                let own = i.bounds();
                boxes.entry(id).and_modify(|b| *b = shared::union(*b, own)).or_insert(own);
            }
        };
        self.scene.pieces.iter().filter_map(|p| Some((p.1, shapes.get(p.0 as usize)?))).for_each(|(id, i)| add(id, i));
        shapes.iter().for_each(|i| add(i.id, i));
        for (net, at, ids) in all {
            if ids.iter().any(|&id| id == 0 || !crate::engine::is_pad(id) && self.zone(id)) {
                continue;
            }
            let sides = ids.map(|id| boxes.get(&id).map_or([0.; 2], |b| [b[2] - b[0], b[3] - b[1]]));
            // Only a pad is touched beside its middle.
            let reach = [0, 1].map(|i| if crate::engine::is_pad(ids[i]) { sides[i][0].min(sides[i][1]) / 2. } else { 0. });
            lines.push((Link { net, ids, at }, Ratline { at, reach, size: sides.map(|s| s[0] * s[1]) }));
        }
        (sketch.lines, sketch.seen) = (lines, self.shown);
        sketch.collect();
        self.sketch = Some(sketch);
    }
    /// How wide the picked tracks are side by side.
    fn see_ribbon(&mut self) -> Result<(), String> {
        let Some(sketch) = self.sketch.as_mut().filter(|s| s.half.is_none() && !s.points.is_empty()) else { return Ok(()) };
        let nets: Vec<String> = sketch.links.iter().map(|l| l.net.clone()).collect();
        let sizes = self.doc.net_sizes(nets.iter().cloned().collect::<BTreeSet<_>>())?;
        let of = |get: fn(&NetSizes) -> Option<f64>| nets.iter().filter_map(|n| sizes.get(n)).map(|s| get(s).unwrap_or_default()).collect::<Vec<_>>();
        sketch.half = Some(ribbon_half_width(&of(|s| s.width), &of(|s| s.clearance)));
        Ok(())
    }
    pub(super) fn sketched(&self) -> Vec<Item> {
        let Some(sketch) = &self.sketch else { return vec![] };
        if sketch.alone { vec![] } else { sketch.drawn(1. / self.view.px_per_mm(), Self::color(&self.layers, &self.tools.layer)) }
    }
}

impl KicadBloodPane {
    fn sketch(&mut self) -> Option<&mut Sketch> {
        if self.mode() != EditorMode::Pcb {
            return None;
        }
        self.sheets.get_mut(&EditorMode::Pcb)?.sketch.as_mut()
    }
    /// Sketch Route, or with `alone` Autoroute Selected.
    pub(super) fn sketch_route(&mut self, alone: bool, cx: &mut Context<Self>) -> Result<(), String> {
        let sheet = self.board()?.0;
        if sheet.tools.busy() || sheet.tools.turning().is_some() {
            return Err("Finish or cancel the drawing first".into());
        }
        // Footprints stand for their pads.
        let picks: Vec<u64> = sheet.tools.ordered().into_iter().flat_map(|id| {
            let pads = sheet.doc.own_pads(id);
            if pads.is_empty() { vec![id] } else { pads }
        }).collect();
        if alone && picks.is_empty() {
            return Err("Select the pads, footprints or tracks to route first.".into());
        }
        if sheet.shown != sheet.doc.revision() {
            sheet.refresh()?;
        }
        sheet.sketch = Some(Sketch::new(picks, alone));
        sheet.see_ratlines();
        let Some(sketch) = &mut sheet.sketch else { return Ok(()) };
        if alone {
            if sketch.links.is_empty() {
                sheet.sketch = None;
                return Err("The selection has no unrouted connections.".into());
            }
            sheet.tools.set_mode(Mode::Select);
            return self.ask_routes(vec![], cx);
        }
        // With nothing to do for what was selected, something else can still be picked.
        let links = std::mem::take(&mut sketch.links);
        sketch.pick_only(&links);
        sketch.collect();
        if let Some(at) = sheet.view.cursor {
            sketch.cursor = at;
        }
        sheet.tools.set_mode(Mode::Select);
        sheet.tools.selection.clear();
        Ok(())
    }
    /// Looks for ways on another thread, so that the editor goes on meanwhile.
    fn ask_routes(&mut self, guide: Vec<XY>, cx: &mut Context<Self>) -> Result<(), String> {
        let sheet = self.board()?.0;
        let text = sheet.doc.text()?;
        let revision = sheet.doc.revision();
        if sheet.shown != revision {
            sheet.refresh()?;
        }
        if sheet.sketch.as_ref().is_some_and(|s| s.seen != sheet.shown) {
            sheet.see_ratlines();
        }
        let nm = |v: f64| (v * 1e6).round() as i64;
        let point = |p: XY| json!([nm(p[0]), nm(p[1])]);
        let layer = sheet.tools.layer.clone();
        let copper = sheet.layers.iter().any(|l| l.copper && l.name == layer);
        let now = Instant::now();
        let keepouts: Vec<Value> = sheet.others.iter().filter(|(c, _)| c.expires > now).filter_map(|c| c.1).map(|[x, y, r, b]| json!({ "x1": nm(x), "y1": nm(y), "x2": nm(r), "y2": nm(b) })).collect();
        let Some(sketch) = &mut sheet.sketch else { return Ok(()) };
        (sketch.offer, sketch.asked) = (None, None);
        if sketch.links.is_empty() {
            return Ok(());
        }
        let end = |l: &Link, i: usize| json!({ "id": sheet.doc.uuid(l.ids[i]).unwrap_or_default(), "x": nm(l.at[i][0]), "y": nm(l.at[i][1]) });
        let request = json!({
            "text": text, "path": sheet.doc.path(), "limit_ms": LIMIT, "keepouts": keepouts, "layer": if copper { layer.as_str() } else { "" },
            "links": sketch.links.iter().map(|l| json!({ "net": l.net, "from": end(l, 0), "to": end(l, 1) })).collect::<Vec<_>>(),
            "guide": guide.iter().map(|p| point(*p)).collect::<Vec<_>>(),
        });
        let answer = Arc::new(Mutex::new(None));
        sketch.asked = Some(Asked { guide, layer, revision, answer: answer.clone() });
        let work = cx.background_executor().spawn(async move { crate::engine::preview("route.sketch", &request) });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            *answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
            let _ = this.update(cx, |this, cx| {
                this.tend_sketch(cx);
                this.sync();
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    /// The routes on show go onto the board, as one step. What has no way stays picked for another guide.
    fn keep_routes(&mut self) -> Result<Option<String>, String> {
        let sheet = self.board()?.0;
        let Some(sketch) = &mut sheet.sketch else { return Ok(None) };
        let Some(offer) = sketch.offer.clone().filter(|o| o.routed > 0) else { return Ok(None) };
        let left: Vec<Link> = offer.failed.iter().filter_map(|&i| sketch.links.get(i).cloned()).collect();
        sheet.doc.rewrite("Sketch route", &offer.items)?;
        let Some(sketch) = &mut sheet.sketch else { return Ok(None) };
        sketch.offer = None;
        sketch.points.clear();
        sketch.pick_only(&left);
        sketch.last = Some(format!("{} of {} routed", offer.routed, offer.of));
        sheet.refresh()?;
        sheet.see_ratlines();
        Ok(Some(offer.summary()))
    }
    fn follow(&mut self, told: Told, cx: &mut Context<Self>) {
        let done = match told {
            Told::Nothing => Ok(()),
            Told::Route(guide) => self.ask_routes(guide, cx),
            Told::Keep => {
                let stale = self.sheet().ok().and_then(|s| {
                    let now = s.doc.revision();
                    let o = s.sketch.as_ref()?.offer.as_ref()?;
                    (o.revision != now).then(|| o.guide.clone())
                });
                // The board changed under them: these are looked at first.
                match stale {
                    Some(guide) => self.ask_routes(guide, cx),
                    None => self.keep_routes().map(|_| ()),
                }
            }
        };
        self.say(done);
    }
    /// What came in or changed since: the answer, another layer, another board, or another tool.
    pub(super) fn tend_sketch(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) else { return };
        let Some(sketch) = &mut sheet.sketch else { return };
        if *sheet.tools.mode() != Mode::Select || sheet.tools.busy() || sheet.tools.turning().is_some() || sheet.construction.is_some() || self.plan_hand.is_some() {
            if sketch.alone {
                self.message = Some("Routing was stopped by the next tool".into());
            }
            return self.leave_sketch();
        }
        let (revision, layer) = (sheet.doc.revision(), sheet.tools.layer.clone());
        let copper = sheet.layers.iter().any(|l| l.copper && l.name == layer);
        let came = sketch.asked.as_ref().and_then(|a| a.answer.lock().unwrap_or_else(|e| e.into_inner()).take());
        if let Some(came) = came
            && let Some(asked) = sketch.asked.take()
        {
            match came.and_then(|v| Offer::read(&v)) {
                Ok(offer) => sketch.offer = Some(Offer { guide: asked.guide, layer: asked.layer, revision: asked.revision, of: sketch.links.len(), ..offer }),
                Err(why) => {
                    if sketch.alone {
                        sheet.sketch = None;
                    } else {
                        sketch.points = asked.guide;
                    }
                    self.message = Some(why);
                    return;
                }
            }
        }
        let held = sketch.offer.as_ref().map(|o| (&o.guide, &o.layer, o.revision)).or(sketch.asked.as_ref().map(|a| (&a.guide, &a.layer, a.revision)));
        let again = held.filter(|(_, l, r)| *r != revision && sketch.offer.is_some() || copper && **l != layer && !sketch.alone).map(|h| h.0.clone());
        if let Some(guide) = again {
            let done = self.ask_routes(guide, cx);
            return self.say(done);
        }
        if sketch.alone {
            let Some(offer) = &sketch.offer else { return };
            let said = offer.summary();
            let done = self.keep_routes();
            self.leave_sketch();
            self.message = Some(done.map_or_else(|e| e, |_| said));
            return;
        }
        if !sketch.holds() && sketch.seen != sheet.shown {
            sheet.see_ratlines();
        }
    }
    fn leave_sketch(&mut self) {
        if let Some(sheet) = self.sheets.get_mut(&EditorMode::Pcb) {
            sheet.sketch = None;
        }
    }
    /// A command while the tool is in hand. None when it is for the editor.
    pub(super) fn sketch_command(&mut self, command: Command, cx: &mut Context<Self>) -> Option<Result<(), String>> {
        let sketch = self.sketch()?;
        match command {
            Command::Cancel => {
                if !sketch.cancel() {
                    self.leave_sketch();
                }
            }
            _ if sketch.alone => return None,
            Command::CursorClick | Command::CursorDblClick | Command::Finish => {
                let told = sketch.answer();
                self.follow(told, cx);
            }
            Command::Redo if sketch.holds() => return Some(Err("Keep or drop the guide and the routes first".into())),
            Command::StepBack | Command::Delete | Command::Undo => {
                // Nothing of its own left to take back: then it is the board's undo.
                if !sketch.step_back() && command == Command::Undo {
                    return None;
                }
            }
            _ => return None,
        }
        let seen = self.sheet().and_then(Sheet::see_ribbon);
        self.say(seen);
        Some(self.message.take().map_or(Ok(()), Err))
    }
    pub(super) fn sketch_down(&mut self, at: XY, shift: bool, clicks: usize, cx: &mut Context<Self>) -> bool {
        self.tend_sketch(cx);
        let Some(sketch) = self.sketch().filter(|s| !s.alone) else { return false };
        let told = if sketch.down(at, shift, clicks, Instant::now()) { sketch.answer() } else { Told::Nothing };
        self.message = None;
        self.follow(told, cx);
        true
    }
    pub(super) fn sketch_move(&mut self, at: XY, held: bool) -> bool {
        let Ok(sheet) = self.sheet() else { return false };
        let px = 1. / sheet.view.px_per_mm();
        let Some(sketch) = self.sketch().filter(|s| !s.alone) else { return false };
        sketch.moved(at, px, held);
        let seen = self.sheet().and_then(Sheet::see_ribbon);
        self.say(seen);
        true
    }
    pub(super) fn sketch_up(&mut self, at: XY, cx: &mut Context<Self>) -> bool {
        let Ok(sheet) = self.sheet() else { return false };
        let px = 1. / sheet.view.px_per_mm();
        let Some(sketch) = self.sketch().filter(|s| !s.alone) else { return false };
        let told = sketch.up(at, px, Instant::now());
        self.follow(told, cx);
        let seen = self.sheet().and_then(Sheet::see_ribbon);
        self.say(seen);
        true
    }
    /// The step the person is at, above the board.
    pub(super) fn sketch_bar(&self) -> Option<gpui::Div> {
        let sheet = self.sheets.get(&self.mode())?;
        let (step, keys) = sheet.sketch.as_ref()?.steps(self.ui.status_bar.unit());
        let theme = &self.theme;
        Some(
            div().flex().flex_wrap().items_center().gap_x_4().px_3().py_1().bg(theme.raise()).border_b_1().border_color(theme.line())
                .child(div().text_color(theme.text()).child(step))
                .child(div().text_color(theme.dim()).child(keys)),
        )
    }
    /// A few words beside the pointer: left of it and above, unless that runs off the board.
    pub(super) fn sketch_words(&self) -> Option<gpui::Div> {
        let sheet = self.sheets.get(&self.mode())?;
        let sketch = sheet.sketch.as_ref().filter(|s| !s.alone)?;
        let words = sketch.words(&sheet.tools.layer)?;
        let [w, h] = sheet.view.size_px()?;
        let [x, y] = sheet.view.seen_at(sketch.cursor);
        let theme = &self.theme;
        let place = div().absolute().px_2().py_0p5().bg(theme.raise()).text_color(theme.text()).child(words);
        let place = if x < w / 2. { place.left(px((x + 14.) as f32)) } else { place.right(px((w - x + 14.) as f32)) };
        Some(if y < h / 5. { place.top(px((y + 14.) as f32)) } else { place.bottom(px((h - y + 14.) as f32)) })
    }
}
