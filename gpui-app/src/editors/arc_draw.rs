//! The five ways to draw an arc: KiCad's arc draw modes (`arc_geom_manager.cpp`, `arc_construction.cpp`,
//! `arc_mode_session.cpp`, `arc_tangent_seed.cpp`). The points that are clicked are kept by the tool; `Pen` knows what
//! they come to. Worked out in nanometres.
use super::corners::{Figure, circle};
use crate::canvas::XY;
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_4, TAU};

/// KiCad's `ARC_DRAW_MODE`, in the order in which they follow one another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArcDraw {
    /// Centre, start, end.
    #[default]
    Center,
    /// Start, end, then the middle.
    EndsMiddle,
    /// Start, end, then the centre.
    EndsCenter,
    /// On from the arc before, or from a line or an arc that is clicked.
    Tangent,
    /// Start, the way it sets off, end.
    Direction,
}
impl ArcDraw {
    pub const ALL: [Self; 5] = [Self::Center, Self::EndsMiddle, Self::EndsCenter, Self::Tangent, Self::Direction];
    pub fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Center => "Centre, start, end",
            Self::EndsMiddle => "Start, end, middle",
            Self::EndsCenter => "Start, end, centre",
            Self::Tangent => "Tangent",
            Self::Direction => "Start, direction, end",
        }
    }
    pub fn said(self) -> &'static str {
        match self {
            Self::Center => "Arcs are drawn by their centre, start and end. / takes the other way round",
            Self::EndsMiddle => "Arcs are drawn by their start, end and middle",
            Self::EndsCenter => "Arcs are drawn by their start, end and centre. / takes the larger or the smaller one",
            Self::Tangent => "Arcs go on from the one before, or from a line or an arc that is clicked. / sets off the other way",
            Self::Direction => "Arcs are drawn by their start, the way they set off, and their end",
        }
    }
}

/// Where an arc sets off, and which way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seed {
    pub at: XY,
    way: XY,
    /// Taken up in the middle of something: it may set off to either side.
    either: bool,
}

/// How near the pointer has to be to what an arc goes on from, in pixels: `ARC_SEED_PICK_PIXELS`.
pub const REACH: f64 = 5.;
const NM: f64 = 1e6;

fn sub(a: XY, b: XY) -> XY {
    [a[0] - b[0], a[1] - b[1]]
}
fn on(a: XY, way: XY, by: f64) -> XY {
    [a[0] + way[0] * by, a[1] + way[1] * by]
}
fn dot(a: XY, b: XY) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: XY, b: XY) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn long(a: XY) -> f64 {
    a[0].hypot(a[1])
}
fn unit(a: XY) -> Option<XY> {
    let l = long(a);
    (l > 0.).then(|| [a[0] / l, a[1] / l])
}
fn between(a: XY, b: XY) -> XY {
    [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.]
}
fn nm(p: XY) -> XY {
    p.map(|v| (v * NM).round())
}
fn mm(p: XY) -> XY {
    p.map(|v| v.round() / NM)
}
fn same(a: XY, b: XY) -> bool {
    nm(a) == nm(b)
}
/// The nearest of the eight ways, as long as it was.
fn eighth(v: XY) -> XY {
    const D: f64 = FRAC_1_SQRT_2;
    const WAYS: [XY; 8] = [[1., 0.], [D, D], [0., 1.], [-D, D], [-1., 0.], [-D, -D], [0., -1.], [D, -D]];
    let at = (v[1].atan2(v[0]) / FRAC_PI_4).round().rem_euclid(8.) as usize % 8;
    WAYS[at].map(|w| w * long(v))
}

/// The line across from `a` to `b`: its middle, and the way that stands on it.
fn chord(a: XY, b: XY) -> Option<(XY, XY)> {
    let [x, y] = unit(sub(b, a))?;
    Some((between(a, b), [-y, x]))
}
/// From `a` to `b` on the side `side` of the line between them, with the centre `off` out along its normal.
fn arched(a: XY, b: XY, side: f64, off: f64) -> Option<[XY; 3]> {
    let (half, (mid, normal)) = (long(sub(b, a)) / 2., chord(a, b)?);
    let radius = half.hypot(off);
    // A flat one loses its height in the difference, so it is had the other way.
    let height = if side * off <= 0. { half * half / (radius + off.abs()) } else { radius + off.abs() };
    let top = on(mid, normal, side * height).map(f64::round);
    let fits = top.iter().all(|v| v.is_finite() && v.abs() < i32::MAX as f64);
    (fits && cross(sub(b, a), sub(top, a)) != 0.).then_some([a, top, b])
}
/// The centre is as near to the line across as the pointer.
fn about(a: XY, b: XY, to: XY, larger: bool) -> Option<[XY; 3]> {
    let (mid, normal) = chord(a, b)?;
    let off = dot(sub(to, mid), normal);
    let side = if off < 0. { -1. } else { 1. };
    arched(a, b, if larger { side } else { -side }, off)
}
/// Its middle is as far from the line across as the pointer.
fn over(a: XY, b: XY, to: XY) -> Option<[XY; 3]> {
    let (mid, normal) = chord(a, b)?;
    let top = on(mid, normal, dot(sub(to, mid), normal)).map(f64::round);
    let d = cross(sub(b, a), sub(top, a));
    let fits = top.iter().all(|v| v.abs() < i32::MAX as f64);
    (fits && d != 0. && circle(a, top, b).is_some()).then_some([a, top, b])
}
fn leaving(a: XY, way: XY, b: XY) -> Option<[XY; 3]> {
    let (way, d) = (unit(way)?, sub(b, a));
    let turn = cross(d, way);
    if turn == 0. {
        return None;
    }
    let (_, normal) = chord(a, b)?;
    let off = -dot(d, d) / (2. * turn) * dot([-way[1], way[0]], normal);
    arched(a, b, turn.signum(), off)
}
/// A curve in lines that are nowhere farther from it than `off`.
fn bent([a, b, c, d]: [XY; 4], off: f64) -> Vec<XY> {
    let bend = |p: XY, q: XY, r: XY| long([p[0] - 2. * q[0] + r[0], p[1] - 2. * q[1] + r[1]]);
    // Its second derivative is at most six times that.
    let parts = (0.75 * bend(a, b, c).max(bend(b, c, d)) / off.max(1. / NM)).sqrt().ceil().clamp(1., 1e5) as usize;
    let at = |i: usize| {
        let t = i as f64 / parts as f64;
        let u = 1. - t;
        [0, 1].map(|k| u * u * u * a[k] + 3. * u * u * t * b[k] + 3. * u * t * t * c[k] + t * t * t * d[k])
    };
    (0..=parts).map(at).collect()
}
fn angle(v: XY) -> f64 {
    v[1].atan2(v[0]).rem_euclid(TAU)
}

impl Seed {
    /// Out of the end of an arc or a line.
    fn from_end(at: XY, way: XY) -> Option<Self> {
        Some(Self { at, way: unit(way)?, either: false })
    }
    /// The next arc goes on from the end of the last one that is nearer to `at`.
    pub fn after(arc: [XY; 3], at: XY) -> Option<Self> {
        let [a, _, b] = arc;
        Self::out_of(arc, if long(sub(a, at)) <= long(sub(b, at)) { 0 } else { 2 })
    }
    fn out_of([a, m, b]: [XY; 3], end: usize) -> Option<Self> {
        let (center, _, _, turn) = circle(a, m, b)?;
        let at = if end == 0 { a } else { b };
        let [x, y] = sub(at, center);
        // At the end it goes on as it went, at the start back out.
        Self::from_end(at, if (turn > 0.) == (end != 0) { [-y, x] } else { [y, -x] })
    }
    /// Along lines one after another: out of an end, or either way from in between.
    fn along(points: &[XY], closed: bool, at: XY, reach: f64) -> Option<Self> {
        let far = |p: XY| long(sub(p, at));
        let [first, second, ..] = *points else { return None };
        let [.., before, last] = *points else { return None };
        if !closed && far(first).min(far(last)) <= reach {
            return if far(first) <= far(last) { Self::from_end(first, sub(first, second)) } else { Self::from_end(last, sub(last, before)) };
        }
        let sides = points.windows(2).map(|w| [w[0], w[1]]).chain(closed.then_some([last, first]));
        let foot = |[a, b]: [XY; 2]| {
            let d = sub(b, a);
            let t = (dot(sub(at, a), d) / dot(d, d)).clamp(0., 1.);
            Some(Self { at: mm(nm(on(a, d, t))), way: unit(d)?, either: true })
        };
        sides.filter_map(foot).filter(|s| far(s.at) <= reach).min_by(|a, b| far(a.at).total_cmp(&far(b.at)))
    }
    /// The same where y runs the other way.
    pub fn flipped(self, y: f64) -> Self {
        Self { at: [self.at[0], self.at[1] * y], way: [self.way[0], self.way[1] * y], ..self }
    }
    /// An arc that is begun at `at` goes on from this one. KiCad asks lines, arcs, curves and outlines.
    pub fn on(figure: &Figure, at: XY, reach: f64) -> Option<Self> {
        let far = |p: XY| long(sub(p, at));
        match figure {
            Figure::Line(a, b) => Self::along(&[*a, *b], false, at, reach),
            Figure::Path(points) => Self::along(points, false, at, reach),
            Figure::Poly(rings) => rings.iter().filter_map(|r| Self::along(r, true, at, reach)).min_by(|a, b| far(a.at).total_cmp(&far(b.at))),
            Figure::Curve([a, c, d, b]) => {
                let seed = Self::along(&bent([*a, *c, *d, *b], reach / 10.), false, at, reach)?;
                if seed.either {
                    return Some(seed);
                }
                // The handles say how it runs at the end, unless they lie on it.
                let (end, rest) = if same(seed.at, *a) { (*a, [*c, *d, *b]) } else { (*b, [*d, *c, *a]) };
                rest.into_iter().find_map(|p| Self::from_end(end, sub(end, p)))
            }
            Figure::Arc(a, m, b) => {
                let arc = [*a, *m, *b];
                if far(*a).min(far(*b)) <= reach {
                    return Self::after(arc, at);
                }
                let (center, radius, from, turn) = circle(*a, *m, *b)?;
                let out = unit(sub(at, center))?;
                let by = if turn > 0. { angle(out) - from } else { from - angle(out) }.rem_euclid(TAU);
                let foot = mm(nm(on(center, out, radius)));
                (by <= turn.abs() && far(foot) <= reach).then_some(Self { at: foot, way: [-out[1], out[0]], either: true })
            }
            _ => None,
        }
    }
}

/// An arc that is being drawn, but for the points clicked so far. With a seed the first of them is the seed's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pen {
    pub by: ArcDraw,
    seed: Option<Seed>,
    /// About its centre it goes with the angle, not against it.
    forward: bool,
    /// It has gone so far round that it keeps its direction.
    held: bool,
    /// It has been given one.
    chosen: bool,
    /// The larger one of the two about a centre.
    larger: bool,
    /// It sets off the other way from the middle of something.
    back: bool,
}
impl Pen {
    pub fn new(by: ArcDraw) -> Self {
        Self { by, ..Self::default() }
    }
    /// Another arc begins, perhaps from this.
    pub fn begin(&mut self, seed: Option<Seed>) {
        *self = Self { by: self.by, seed, ..Self::default() };
    }
    fn seeded(&self) -> Option<Seed> {
        self.seed.filter(|_| self.by == ArcDraw::Tangent)
    }
    /// The start of an arc about `points[0]`, at an eighth of a turn when `snap` is on.
    fn start([center, start]: [XY; 2], snap: bool) -> XY {
        let v = sub(start, center);
        if snap { on(center, eighth(v), 1.) } else { start }
    }
    /// How far it goes round its centre up to `to`, with the angle or against it.
    fn sweep(&self, points: &[XY], to: XY, snap: bool) -> Option<(f64, f64)> {
        let (&[center, start], ArcDraw::Center) = (points, self.by) else { return None };
        let v = sub(to, center);
        let end = angle(if snap { eighth(v) } else { v });
        let up = (end - angle(sub(Self::start([center, start], snap), center))).rem_euclid(TAU);
        let up = if !(1e-9..TAU - 1e-9).contains(&up) { TAU } else { up };
        Some((up, TAU - up))
    }
    /// The pointer is here now. An arc about its centre goes the shorter way until it is far enough round.
    pub fn moved(&mut self, points: &[XY], to: XY, snap: bool) {
        let Some((up, down)) = self.sweep(points, to, snap) else { return };
        if self.held {
            self.held = if self.forward { up } else { down } >= FRAC_PI_2;
        } else if self.chosen && up.min(down) >= FRAC_PI_2 {
            self.held = true;
        } else {
            // KiCad always sets off against the angle, and so goes the longer way when the first move is a wide one.
            (self.forward, self.chosen) = (up <= down, true);
            self.held = up.min(down) >= FRAC_PI_2;
        }
    }
    /// The other one of the two arcs that there are, where the points leave a choice.
    pub fn turn_over(&mut self) {
        match self.by {
            ArcDraw::Center => (self.forward, self.held, self.chosen) = (!self.forward, true, true),
            ArcDraw::EndsCenter => self.larger = !self.larger,
            ArcDraw::Tangent if self.seed.is_some_and(|s| s.either) => self.back = !self.back,
            _ => {}
        }
    }
    /// Which way it sets off for `to`. Without a seed the second click has said it.
    fn way(&self, points: &[XY], to: XY, snap: bool) -> Option<XY> {
        match (self.by, self.seeded(), points) {
            (_, Some(s), _) => {
                let ahead = dot(sub(to, s.at), s.way) >= 0.;
                Some(if s.either && ahead == self.back { s.way.map(|v| -v) } else { s.way })
            }
            (ArcDraw::Tangent | ArcDraw::Direction, None, [start, more @ ..]) => {
                let v = sub(nm(*more.first().unwrap_or(&to)), nm(*start));
                Some(if snap && more.is_empty() { eighth(v) } else { v })
            }
            _ => None,
        }
    }
    /// The arc with its last point at `to`: start, middle and end. `None` until it is settled, and where there is none.
    pub fn arc(&self, points: &[XY], to: XY, snap: bool) -> Option<[XY; 3]> {
        if let Some((up, down)) = self.sweep(points, to, snap) {
            let (center, start) = (points[0], Self::start([points[0], points[1]], snap));
            let (radius, from) = (long(sub(start, center)), angle(sub(start, center)));
            if up.min(down) < 1e-9 || radius < 1. / NM || same(to, center) {
                return None;
            }
            let by = if self.forward { up } else { -down };
            let at = |turn: f64| mm(nm(on(center, [(from + turn).cos(), (from + turn).sin()], radius)));
            let (start, middle, end) = (mm(nm(start)), at(by / 2.), at(by));
            return Some(if self.forward { [start, middle, end] } else { [end, middle, start] });
        }
        let end = nm(to);
        let arc = match (self.by, points) {
            (ArcDraw::EndsMiddle, [a, b]) => over(nm(*a), nm(*b), end),
            (ArcDraw::EndsCenter, [a, b]) => about(nm(*a), nm(*b), end, self.larger),
            (ArcDraw::Tangent | ArcDraw::Direction, [a, more @ ..]) if self.seeded().is_some() || !more.is_empty() => leaving(nm(*a), self.way(points, to, snap)?, end),
            _ => None,
        };
        // KiCad has them all go with the angle.
        arc.map(|[a, m, b]| if cross(sub(m, a), sub(b, m)) < 0. { [b, m, a] } else { [a, m, b] }.map(mm))
    }
    /// A click. Gives the arc when it was the last one, and then `points` is empty again but where the next one goes on.
    pub fn click(&mut self, points: &mut Vec<XY>, at: XY, snap: bool, seed: impl FnOnce() -> Option<Seed>) -> Option<[XY; 3]> {
        if points.is_empty() {
            let seed = if self.by == ArcDraw::Tangent { seed() } else { None };
            self.begin(seed);
            points.push(seed.map_or(at, |s| s.at));
            return None;
        }
        self.moved(points, at, snap);
        if points.len() == 1 && self.seeded().is_none() {
            if !same(points[0], at) {
                let way = self.way(points, at, snap).map(|w| mm(on(nm(points[0]), w, 1.)));
                points.push(match self.by {
                    ArcDraw::Center => Self::start([points[0], at], snap),
                    _ => way.unwrap_or(at),
                });
            }
            return None;
        }
        let arc = self.arc(points, at, snap)?;
        points.clear();
        self.begin(Seed::after(arc, at).filter(|_| self.by == ArcDraw::Tangent));
        points.extend(self.seed.map(|s| s.at));
        Some(arc)
    }
    /// Draw another way from now on. A start that is clicked stays one.
    pub fn change(&mut self, to: ArcDraw, points: &mut Vec<XY>) {
        if to == self.by {
            return;
        }
        let stays = self.by != ArcDraw::Center && to != ArcDraw::Center && self.seeded().is_none();
        points.truncate(usize::from(stays));
        self.by = to;
        self.begin(None);
    }
    /// The thin lines that show how it comes about.
    pub fn guides(&self, points: &[XY], to: XY, snap: bool) -> Vec<[XY; 2]> {
        let arc = self.arc(points, to, snap);
        let mut out = vec![];
        match (self.by, points) {
            (_, []) => {}
            (ArcDraw::Center, [center]) => out.push([*center, Self::start([*center, to], snap)]),
            (ArcDraw::Center, [center, ..]) => {
                out.push([*center, points[1]]);
                out.extend(arc.map(|a| [*center, a[if self.forward { 2 } else { 0 }]]));
            }
            (ArcDraw::EndsMiddle | ArcDraw::EndsCenter, [a, rest @ ..]) => {
                let b = *rest.first().unwrap_or(&to);
                out.push([*a, b]);
                let Some(arc) = arc else { return out };
                if self.by == ArcDraw::EndsMiddle {
                    out.push([between(*a, b), arc[1]]);
                } else if let Some((center, ..)) = circle(arc[0], arc[1], arc[2]) {
                    out.extend([between(*a, b), *a, b].map(|p| [p, center]));
                }
            }
            (_, [start, ..]) => {
                let way = self.way(points, to, snap).and_then(unit);
                let far = long(sub(to, *start));
                out.extend(way.map(|w| [*start, on(*start, w, far)]));
                out.extend(arc.map(|a| [a[0], a[2]]));
            }
        }
        out
    }
    /// What the next click does.
    pub fn hint(&self, points: &[XY]) -> &'static str {
        match (self.by, points.len()) {
            (ArcDraw::Center, 0) => "Click the centre",
            (ArcDraw::Center, 1) | (ArcDraw::EndsMiddle | ArcDraw::EndsCenter | ArcDraw::Direction, 0) => "Click the start",
            (ArcDraw::Center, _) => "Click the end, / goes the other way round",
            (ArcDraw::EndsMiddle | ArcDraw::EndsCenter, 1) => "Click the end",
            (ArcDraw::EndsMiddle, _) => "Click how far it arches",
            (ArcDraw::EndsCenter, _) => "Click the centre, / takes the other arc",
            (ArcDraw::Tangent, 0) => "Click a line or an arc to go on from, or the start",
            (ArcDraw::Tangent, 1) if self.seed.is_some_and(|s| s.either) => "Click the end, / sets off the other way",
            (ArcDraw::Tangent, 1) if self.seed.is_some() => "Click the end",
            (ArcDraw::Tangent | ArcDraw::Direction, 1) => "Click the way it sets off",
            (ArcDraw::Tangent | ArcDraw::Direction, _) => "Click the end",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: XY, b: XY) -> bool {
        long(sub(a, b)) < 3e-6
    }
    fn drawn(by: ArcDraw, clicks: &[XY]) -> (Pen, Vec<XY>, Option<[XY; 3]>) {
        let (mut pen, mut points) = (Pen { by, ..Pen::default() }, vec![]);
        let done = clicks.iter().map(|p| pen.click(&mut points, *p, false, || None)).last().flatten();
        (pen, points, done)
    }
    fn turn([a, m, b]: [XY; 3]) -> f64 {
        circle(a, m, b).unwrap().3.to_degrees()
    }

    #[test]
    fn about_its_centre() {
        let (_, left, arc) = drawn(ArcDraw::Center, &[[0., 0.], [10., 0.], [0., 3.]]);
        let [a, m, b] = arc.unwrap();
        assert!(near(a, [10., 0.]) && near(b, [0., 10.]) && near(m, [7.0710678, 7.0710678]) && left.is_empty());
        // The other way round it is the same arc, with its ends the other way about.
        let [a, m, b] = drawn(ArcDraw::Center, &[[0., 0.], [10., 0.], [3., -3.]]).2.unwrap();
        assert!(near(b, [10., 0.]) && near(a, [7.0710678, -7.0710678]) && near(m, [9.2387953, -3.8268343]));
        // On itself, or without a radius.
        assert_eq!(drawn(ArcDraw::Center, &[[0., 0.], [0., 0.]]).1.len(), 1);
        assert_eq!(drawn(ArcDraw::Center, &[[0., 0.], [10., 0.], [5., 0.]]).1.len(), 2);
    }
    /// Arcs drawn by the same clicks in the window of KiCad 17.4, as it saved them.
    #[test]
    fn they_come_out_as_in_kicad() {
        let line = Figure::Line([90., 110.], [120., 110.]);
        let of = |by, turned: bool, clicks: &[XY], is: [XY; 3]| {
            let (mut pen, mut points) = (Pen::new(by), vec![]);
            let (last, before) = clicks.split_last().unwrap();
            for p in before {
                assert_eq!(pen.click(&mut points, *p, false, || Seed::on(&line, *p, 0.6)), None);
            }
            pen.moved(&points, *last, false);
            if turned {
                pen.turn_over();
            }
            let arc = pen.click(&mut points, *last, false, || None).unwrap();
            // The clicks are told in their order, the arc is saved with the angle.
            let is = if long(sub(arc[0], is[0])) < 2.5e-6 { is } else { [is[2], is[1], is[0]] };
            assert!(turn(arc) > 0. && arc.iter().zip(is).all(|(a, b)| long(sub(*a, b)) < 2.5e-6), "{by:?} {arc:?} {is:?}");
            (pen, points)
        };
        let (o, e) = ([100., 90.], [110., 90.]);
        of(ArcDraw::Center, false, &[o, e, [105., 98.]], [e, [108.746425, 94.847685], [105.299989, 98.479983]]);
        of(ArcDraw::Center, true, &[o, e, [105., 98.]], [[105.299989, 98.479983], [91.253575, 85.152315], e]);
        let (a, b, c) = ([95., 90.], [105., 90.], [103., 96.]);
        of(ArcDraw::EndsMiddle, false, &[a, b, c], [a, [100., 96.], b]);
        of(ArcDraw::EndsCenter, false, &[a, b, c], [a, [100., 88.18975], b]);
        of(ArcDraw::EndsCenter, true, &[a, b, c], [a, [100., 103.81025], b]);
        // There the second click went to the top of the arc drawn before.
        of(ArcDraw::Direction, false, &[a, [100., 88.18975], [106.708203, 100.]], [a, [103.764375, 91.592592], [106.708203, 100.]]);
        of(ArcDraw::Tangent, false, &[a, o, [105., 100.]], [a, [102.071068, 92.928932], [105., 100.]]);
        // Out of the end of a line, and on from there.
        let (mut pen, mut points) = of(ArcDraw::Tangent, false, &[[120., 110.], [130., 120.]], [[120., 110.], [127.071068, 112.928932], [130., 120.]]);
        let next = pen.click(&mut points, [120., 125.], false, || None).unwrap();
        assert!(long(sub(next[1], [126.545085, 125.59017])) < 2.5e-6);
        // From in between, either way.
        let (m, to) = ([105., 110.], [112., 117.]);
        of(ArcDraw::Tangent, false, &[m, to], [m, [109.949747, 112.050253], to]);
        of(ArcDraw::Tangent, true, &[m, to], [m, [100.050253, 121.949747], to]);
    }
    #[test]
    fn a_first_wide_move_goes_the_shorter_way() {
        for (to, is) in [([-1., 5.], 101.), ([-1., -5.], 101.)] {
            assert_eq!(turn(drawn(ArcDraw::Center, &[[0., 0.], [10., 0.], to]).2.unwrap()).round(), is);
        }
    }
    #[test]
    fn it_goes_on_round_once_it_is_far_enough() {
        let mut pen = Pen::default();
        let points = [[0., 0.], [10., 0.]];
        let to = |degrees: f64| [10. * degrees.to_radians().cos(), 10. * degrees.to_radians().sin()];
        let mut at = |pen: &mut Pen, degrees: f64| {
            pen.moved(&points, to(degrees), false);
            turn(pen.arc(&points, to(degrees), false).unwrap()).round()
        };
        assert_eq!([30., -30., 60., 100., 200., 300.].map(|d| at(&mut pen, d)), [30., 30., 60., 100., 200., 300.]);
        // Back past the start it goes the shorter way again.
        assert_eq!([200., 80., 30., -40.].map(|d| at(&mut pen, d)), [200., 80., 30., 40.]);
        pen.turn_over();
        assert_eq!(turn(pen.arc(&points, to(-40.), false).unwrap()).round(), 320.);
        assert_eq!(at(&mut pen, -50.), 310.);
    }
    #[test]
    fn by_its_ends() {
        // KiCad's `test_arc_construction.cpp`: the pointer counts by how far it is from the line across.
        let arc = drawn(ArcDraw::EndsMiddle, &[[0., 0.], [1., 0.], [0.7, 0.3]]).2;
        assert_eq!(arc, Some([[1., 0.], [0.5, 0.3], [0., 0.]]));
        assert_eq!(drawn(ArcDraw::EndsMiddle, &[[0., 0.], [1., 0.], [0.7, 0.]]).1.len(), 2);
        // The smaller one bulges away from its centre.
        let ends = [[0., 0.], [10., 0.]];
        let mut pen = Pen { by: ArcDraw::EndsCenter, ..Pen::default() };
        let small = pen.arc(&ends, [3., 5.], false).unwrap();
        assert!(near(small[1], [5., 5. - 50f64.sqrt()]) && turn(small).round() == 90.);
        pen.turn_over();
        let large = pen.arc(&ends, [3., 5.], false).unwrap();
        assert!(near(large[1], [5., 5. + 50f64.sqrt()]) && turn(large).round() == 270.);
        assert_eq!(pen.guides(&ends, [3., 5.], false).len(), 4);
    }
    #[test]
    fn by_the_way_it_sets_off() {
        for by in [ArcDraw::Direction, ArcDraw::Tangent] {
            let arc = drawn(by, &[[0., 0.], [5., 0.], [10., 10.]]).2.unwrap();
            assert!(near(arc[1], [7.0710678, 10. - 7.0710678]) && turn(arc).round() == 90., "{by:?} {arc:?}");
            // Straight ahead there is none.
            assert_eq!(drawn(by, &[[0., 0.], [5., 0.], [10., 0.]]).1.len(), 2);
        }
        // Kept to an eighth of a turn on a board where lines are.
        let (mut pen, mut points) = (Pen { by: ArcDraw::Direction, ..Pen::default() }, vec![]);
        for p in [[0., 0.], [5., 1.]] {
            pen.click(&mut points, p, true, || None);
        }
        assert!(points[1][1] == 0. && (points[1][0] - 26f64.sqrt()).abs() < 1e-6);
    }
    #[test]
    fn one_goes_on_from_another() {
        let (mut pen, mut points, first) = drawn(ArcDraw::Tangent, &[[0., 0.], [5., 0.], [10., 10.]]);
        assert_eq!(points, [[10., 10.]]);
        // It came in going down the page, and goes on so.
        let next = pen.click(&mut points, [20., 20.], false, || panic!("it has one")).unwrap();
        assert!(near(next[1], [10. + 10. - 7.0710678, 10. + 7.0710678]) && turn(next).round() == 90. && near(next[0], [20., 20.]), "{next:?} {first:?}");
        assert_eq!(points, [[20., 20.]]);
        // Another way to draw begins anew, and one that was begun by a click stays.
        pen.change(ArcDraw::Direction, &mut points);
        assert!(points.is_empty() && pen.seed.is_none());
        pen.click(&mut points, [1., 1.], false, || panic!("not asked"));
        pen.change(ArcDraw::EndsMiddle, &mut points);
        assert_eq!(points, [[1., 1.]]);
        pen.change(ArcDraw::Center, &mut points);
        assert!(points.is_empty());
    }
    #[test]
    fn it_sets_off_from_what_is_there() {
        let line = Figure::Line([0., 0.], [10., 0.]);
        assert_eq!(Seed::on(&line, [10.1, 0.1], 0.5), Some(Seed { at: [10., 0.], way: [1., 0.], either: false }));
        assert_eq!(Seed::on(&line, [0.1, 0.1], 0.5), Some(Seed { at: [0., 0.], way: [-1., 0.], either: false }));
        assert_eq!(Seed::on(&line, [4., 0.2], 0.5), Some(Seed { at: [4., 0.], way: [1., 0.], either: true }));
        assert_eq!(Seed::on(&line, [4., 0.6], 0.5), None);
        // From the middle to the nearer side, or the other with `/`.
        let mut pen = Pen { by: ArcDraw::Tangent, ..Pen::default() };
        pen.begin(Seed::on(&line, [4., 0.], 0.5));
        let points = [[4., 0.]];
        assert_eq!([[9., 5.], [-1., 5.]].map(|to| turn(pen.arc(&points, to, false).unwrap()).round()), [90., 90.]);
        pen.turn_over();
        assert_eq!(turn(pen.arc(&points, [9., 5.], false).unwrap()).round(), 270.);
        let arc = Figure::Arc([10., 0.], [7.071068, 7.071068], [0., 10.]);
        let way = |at| Seed::on(&arc, at, 0.5).map(|s| (s.way.map(|v| v.round()), s.either));
        assert_eq!([[10., 0.], [0., 10.], [-10., 0.]].map(way), [Some(([0., -1.], false)), Some(([-1., 0.], false)), None]);
        assert!(way([7., 7.]).unwrap().1);
        let square = Figure::Poly(vec![vec![[0., 0.], [10., 0.], [10., 10.], [0., 10.]]]);
        assert_eq!(Seed::on(&square, [0., 4.], 0.5).map(|s| (s.at, s.either)), Some(([0., 4.], true)));
        let curve = Figure::Curve([[0., 0.], [0., 5.], [10., 5.], [10., 0.]]);
        assert_eq!(Seed::on(&curve, [10., 0.], 0.5).map(|s| s.way), Some([0., -1.]));
        // A long one close up: between two of the points it is drawn with.
        let long_one = Figure::Curve([[0., 0.], [0., 96.], [96., 96.], [96., 0.]]);
        let seed = Seed::on(&long_one, [0.031033, 2.96875], 0.02).unwrap();
        assert!(seed.either && (seed.way[0] / seed.way[1] - 0.021).abs() < 2e-3, "{seed:?}");
        assert_eq!(Seed::on(&Figure::Circle([0., 0.], [10., 0.]), [10., 0.], 0.5), None);
    }
    #[test]
    fn they_follow_one_another() {
        assert!(ArcDraw::ALL.windows(2).all(|w| w[0].next() == w[1]) && ArcDraw::Direction.next() == ArcDraw::Center);
    }
}
