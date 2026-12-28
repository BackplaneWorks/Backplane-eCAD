//! Trim Shape and Extend Line or Arc: what is left of a drawn shape once the piece under the pointer is
//! gone, and how far one goes on to the next, by KiCad's rules (`graphic_trim.cpp`, `graphic_extend.cpp`).
//! Everything here is in whole nanometres.
use crate::canvas::{Item, Shape, XY};
use serde::{Deserialize, Serialize};
use std::f64::consts::{PI, TAU};

/// How much of a curve's own length still counts as the same place on it.
const SAME: f64 = 1e-7;
/// Of a turn, in radians: 1e-6 degrees.
const NO_TURN: f64 = 1e-6 * PI / 180.;
/// A line as near as this to a circle's edge touches it once.
const GRAZE: f64 = 4.;
/// Beyond this KiCad does not work with a circle.
const WIDEST: f64 = (i32::MAX / 2) as f64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Recut {
    Trim,
    Extend,
}
/// A drawn shape as far as it can be cut, or cuts another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Piece {
    Line([XY; 2]),
    /// Two corners across from each other.
    Rect([XY; 2]),
    /// Start, middle and end.
    Arc([XY; 3]),
    Circle(XY, f64),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum No {
    Nothing,
    Unclear,
    TooSmall,
    Locked,
}
impl No {
    /// As KiCad says it.
    pub fn why(self, how: Recut) -> &'static str {
        match self {
            No::Nothing if how == Recut::Trim => "Nothing crosses the shape here",
            No::Nothing => "There is nothing to reach in that direction",
            No::Unclear => "More than one shape meets this one here",
            No::TooSmall => "That shape is too small or too near a full circle to work with",
            No::Locked => "That shape is locked",
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// What the shape becomes. Nothing when all of it goes.
    pub left: Vec<Piece>,
    /// The piece that goes, or the shape as far as it will reach.
    pub shown: Vec<Piece>,
    /// Which of the others it ends at.
    pub by: Vec<usize>,
}

/// What a click would do to the shape under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct Lead {
    pub id: u64,
    pub source: Piece,
    pub outcome: Result<Outcome, No>,
    /// What it is cut by, or reaches.
    pub by: Vec<Piece>,
    /// The classes that were out of sight, and so did not cut it.
    pub unseen: u16,
}
impl Lead {
    /// The shape and what it is cut by a little brighter, and over them in red what goes, or in white what comes.
    pub fn sketch(&self, how: Recut, hair: f64) -> Vec<Item> {
        const LIT: u32 = 0x8ab4f8ff;
        let line = |pieces: &[Piece], color, width: f64| {
            let shape = move |p: Piece| match p {
                Piece::Line([a, b]) | Piece::Rect([a, b]) => Shape::Line(a, b, width),
                Piece::Arc([a, m, b]) => super::library::arc_through(a, m, b, width),
                Piece::Circle(c, r) => Shape::Circle(c, r, width),
            };
            pieces.iter().flat_map(Piece::to_draw).map(|p| Item { id: 0, layer: i32::MAX, color, shape: shape(p) }).collect::<Vec<_>>()
        };
        let mut out = line(&[self.source], LIT, 2. * hair);
        out.extend(line(&self.by, LIT, 2. * hair));
        if let Ok(done) = &self.outcome {
            out.extend(line(&done.shown, if how == Recut::Trim { 0xff4d4dff } else { 0xffffffff }, 4. * hair));
        }
        out
    }
}

fn sub(a: XY, b: XY) -> XY {
    [a[0] - b[0], a[1] - b[1]]
}
fn dot(a: XY, b: XY) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn len(a: XY) -> f64 {
    a[0].hypot(a[1])
}
fn round(p: XY) -> XY {
    p.map(f64::round)
}
/// Rounded one way and the other, two results for one place are this near.
fn same(a: XY, b: XY) -> bool {
    let d = sub(a, b);
    dot(d, d) <= 2.
}
fn whole(a: XY) -> [i128; 2] {
    a.map(|v| v as i128)
}
fn cross(a: XY, b: XY) -> i128 {
    let ([ax, ay], [bx, by]) = (whole(a), whole(b));
    ax * by - ay * bx
}
/// How far along a line a place is, 0 at its start and 1 at its end.
fn along([a, b]: [XY; 2], p: XY) -> f64 {
    let d = sub(b, a);
    let l = dot(d, d);
    if l == 0. { 0. } else { dot(sub(p, a), d) / l }
}
fn off(line @ [a, b]: [XY; 2], p: XY) -> f64 {
    let (t, d) = (along(line, p).clamp(0., 1.), sub(b, a));
    len(sub(p, [a[0] + d[0] * t, a[1] + d[1] * t]))
}

/// The middle of an arc on a rounder number, where its three points, which are rounded themselves, allow it.
fn even(c: XY, points: [XY; 3]) -> XY {
    let fits = |c: &XY| {
        let r = points.map(|p| len(sub(p, *c)));
        r.into_iter().fold(0., f64::max) - r.into_iter().fold(f64::INFINITY, f64::min) <= 1.0
    };
    [100., 10.].map(|grid| c.map(|v| (v / grid).round() * grid)).into_iter().find(fits).unwrap_or(c)
}

/// A circle, or the part of one that an arc is.
#[derive(Clone, Copy, Debug)]
struct Round {
    c: XY,
    r: f64,
    /// The two ends, the angle of the first, and how far it turns from there.
    part: Option<([XY; 2], f64, f64)>,
}
impl Round {
    fn arc([a, m, b]: [XY; 3]) -> Option<Self> {
        let turn = cross(sub(m, a), sub(b, a));
        let c = round(even(crate::engine::arc_center([a, m, b])?, [a, m, b]));
        let r = len(sub(a, c));
        let at = |p: XY| (p[1] - c[1]).atan2(p[0] - c[0]);
        let on = (at(b) - at(a)).rem_euclid(TAU);
        let sweep = if turn > 0 { on } else { on - TAU };
        let fits = r > 0. && r <= WIDEST && sweep.abs() >= NO_TURN && sweep.abs() < TAU - NO_TURN;
        fits.then_some(Self { c, r, part: Some(([a, b], at(a), sweep)) })
    }
    fn angle(&self, p: XY) -> f64 {
        (p[1] - self.c[1]).atan2(p[0] - self.c[0])
    }
    fn at(&self, angle: f64) -> XY {
        let (s, c) = angle.sin_cos();
        round([self.c[0] + self.r * c, self.c[1] + self.r * s])
    }
    /// How far round a place is: a part of the arc, or of the whole turn from the right on.
    fn share(&self, p: XY) -> f64 {
        let Some(([a, b], from, sweep)) = self.part else { return self.angle(p).rem_euclid(TAU) / TAU };
        if same(p, a) {
            return 0.;
        }
        if same(p, b) {
            return 1.;
        }
        let on = (self.angle(p) - from).rem_euclid(TAU);
        if sweep > 0. { on / sweep } else { (on - TAU) / sweep }
    }
    fn holds(&self, p: XY) -> bool {
        self.part.is_none() || self.share(p) <= 1.
    }
    /// From `a` on to `b` the way that this turns.
    fn between(&self, a: XY, b: XY) -> Piece {
        let on = (self.angle(b) - self.angle(a)).rem_euclid(TAU);
        let back = self.part.is_some_and(|p| p.2 < 0.);
        let half = if back { (on - TAU) / 2. } else { on / 2. };
        // As far from the middle as the ends are, which lie on whole nanometres.
        let r = len(sub(a, self.c));
        Piece::Arc([a, Round { r, ..*self }.at(self.angle(a) + half), b])
    }
}

#[derive(Clone, Copy)]
enum Path {
    Line([XY; 2]),
    /// From the first through the second and on.
    Ray([XY; 2]),
    Round(Round),
}
#[derive(Default)]
struct Met {
    at: Vec<XY>,
    /// They run together for a while, so there is no one place.
    together: bool,
}
impl Met {
    fn lines(&mut self, a: [XY; 2], ray: bool, b: [XY; 2]) {
        let (u, v, w) = (sub(a[1], a[0]), sub(b[1], b[0]), sub(b[0], a[0]));
        if u == [0., 0.] || v == [0., 0.] {
            return;
        }
        let d = cross(u, v);
        if d == 0 {
            if cross(u, w) != 0 {
                return;
            }
            let (p, q) = (along(a, b[0]), along(a, b[1]));
            let (from, to) = (p.min(q).max(0.), p.max(q).min(if ray { f64::INFINITY } else { 1. }));
            if to - from > SAME {
                self.together = true;
            } else if to >= from {
                self.at.push(if from <= SAME { a[0] } else { a[1] });
            }
            return;
        }
        // Of `a` and of `b`.
        let (s, t) = (cross(w, v) as f64 / d as f64, cross(w, u) as f64 / d as f64);
        let p = round([b[0][0] + v[0] * t, b[0][1] + v[1] * t]);
        let on = |line: [XY; 2]| off(line, p) <= 3f64.sqrt();
        // A line that ends on another one ends a nanometre beside it as often as not.
        if on(b) && if ray { s >= 0. } else { on(a) } {
            self.at.push(p);
        }
    }
    fn line_round(&mut self, a: [XY; 2], ray: bool, o: Round) {
        let d = sub(a[1], a[0]);
        if d == [0., 0.] {
            return;
        }
        let t = along(a, o.c);
        let foot = round([a[0][0] + d[0] * t, a[0][1] + d[1] * t]);
        let (far, r) = (len(sub(foot, o.c)), o.r.round());
        let at = if far > r + GRAZE {
            return;
        } else if far >= r - GRAZE {
            vec![foot]
        } else {
            let (h, l) = ((r * r - far * far).sqrt(), len(d));
            [h, -h].map(|h| round([foot[0] + d[0] * h / l, foot[1] + d[1] * h / l])).to_vec()
        };
        let on = |p: &XY| if ray { along(a, *p) >= 0. } else { off(a, *p) <= 3f64.sqrt() };
        self.at.extend(at.into_iter().filter(|p| on(p) && o.holds(*p)));
    }
    fn rounds(&mut self, a: Round, b: Round) {
        let (r, q) = (a.r.round(), b.r.round());
        let v = sub(b.c, a.c);
        // The middle of an arc is only known to a nanometre or so.
        if same(a.c, b.c) && (r - q).abs() <= 2. {
            let middle = |o: Round| o.part.map(|(_, from, sweep)| o.at(from + sweep / 2.));
            self.together |= middle(b).is_none_or(|p| a.holds(p)) || middle(a).is_none_or(|p| b.holds(p));
            if !self.together {
                let ends = |o: Round| o.part.map_or([[f64::NAN; 2]; 2], |p| p.0);
                self.at.extend(ends(a).into_iter().filter(|p| ends(b).iter().any(|e| same(*p, *e))));
            }
            return;
        }
        let d = len(v);
        if d == 0. || d > r + q + 0.5 || d < (r - q).abs() - 0.5 {
            return;
        }
        let x = (d * d + r * r - q * q) / (2. * d);
        let y = (r * r - x * x).max(0.).sqrt();
        let to = |y: f64| round([a.c[0] + (v[0] * x - v[1] * y) / d, a.c[1] + (v[1] * x + v[0] * y) / d]);
        let mut at = vec![to(y)];
        if y >= 0.5 {
            at.push(to(-y));
        }
        self.at.extend(at.into_iter().filter(|p| a.holds(*p) && b.holds(*p)));
    }
    /// Where a path meets another shape.
    fn of(path: Path, other: &Piece) -> Self {
        let mut met = Self::default();
        let mut line = |b: [XY; 2]| match path {
            Path::Line(a) => met.lines(a, false, b),
            Path::Ray(a) => met.lines(a, true, b),
            Path::Round(o) => met.line_round(b, false, o),
        };
        let o = match *other {
            Piece::Line(b) => {
                line(b);
                return met;
            }
            Piece::Rect(r) => {
                sides(r).into_iter().for_each(line);
                return met;
            }
            Piece::Arc(v) => Round::arc(v),
            Piece::Circle(c, r) => Some(Round { c, r, part: None }),
        };
        let Some(o) = o else { return met };
        match path {
            Path::Line(a) => met.line_round(a, false, o),
            Path::Ray(a) => met.line_round(a, true, o),
            Path::Round(a) => met.rounds(a, o),
        }
        met
    }
}
fn sides([a, b]: [XY; 2]) -> [[XY; 2]; 4] {
    let (p, q) = ([a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]);
    let v = [p, [q[0], p[1]], q, [p[0], q[1]]];
    [0, 1, 2, 3].map(|i| [v[i], v[(i + 1) % 4]])
}

impl Piece {
    /// How far a place is from its line. What fills it does not count.
    pub fn off(&self, p: XY) -> f64 {
        match *self {
            Piece::Line(l) => off(l, p),
            Piece::Rect(r) => sides(r).into_iter().map(|s| off(s, p)).fold(f64::INFINITY, f64::min),
            Piece::Circle(c, r) => (len(sub(p, c)) - r).abs(),
            Piece::Arc(v @ [a, m, b]) => {
                let ends = len(sub(p, a)).min(len(sub(p, b)));
                match Round::arc(v) {
                    Some(o) if o.holds(p) => (len(sub(p, o.c)) - o.r).abs().min(ends),
                    Some(_) => ends,
                    None => off([a, m], p).min(off([m, b], p)),
                }
            }
        }
    }
    /// The same in mm, as lines or an arc to draw.
    pub fn to_draw(&self) -> Vec<Self> {
        let mm = |p: XY| p.map(|v| v / 1e6);
        match *self {
            Piece::Line(l) => vec![Piece::Line(l.map(mm))],
            Piece::Rect(r) => sides(r).map(|s| Piece::Line(s.map(mm))).to_vec(),
            Piece::Arc(v) => vec![Piece::Arc(v.map(mm))],
            Piece::Circle(c, r) => vec![Piece::Circle(mm(c), r / 1e6)],
        }
    }
    /// The end of a line or an arc nearer to a place is its start.
    fn at_start(&self, p: XY) -> bool {
        let (Piece::Line([a, b]) | Piece::Arc([a, _, b])) = *self else { return false };
        len(sub(a, p)) < len(sub(b, p))
    }
    /// Where the others may matter: x, y, right and bottom. None is everywhere.
    pub fn reach(&self, how: Recut, at: XY) -> Option<[f64; 4]> {
        let of = |v: &[XY]| v.iter().fold([f64::INFINITY, f64::INFINITY, -f64::INFINITY, -f64::INFINITY], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]);
        Some(match *self {
            Piece::Line([a, b]) if how == Recut::Extend => {
                let (from, to) = if self.at_start(at) { (b, a) } else { (a, b) };
                let on = |k: usize| match to[k].partial_cmp(&from[k])? {
                    std::cmp::Ordering::Less => Some([-f64::INFINITY, to[k]]),
                    std::cmp::Ordering::Equal => Some([to[k]; 2]),
                    std::cmp::Ordering::Greater => Some([to[k], f64::INFINITY]),
                };
                let (x, y) = (on(0)?, on(1)?);
                [x[0], y[0], x[1], y[1]]
            }
            Piece::Line(v) | Piece::Rect(v) => of(&v),
            Piece::Arc(v) => {
                let o = Round::arc(v)?;
                [o.c[0] - o.r, o.c[1] - o.r, o.c[0] + o.r, o.c[1] + o.r]
            }
            Piece::Circle(c, r) => [c[0] - r, c[1] - r, c[0] + r, c[1] + r],
        })
    }
    pub fn recut(&self, how: Recut, at: XY, others: &[Piece]) -> Result<Outcome, No> {
        match how {
            Recut::Trim => self.trim(at, others),
            Recut::Extend => self.extend(at, others),
        }
    }

    /// Without the piece at `at`, between the nearest crossings on either side of it.
    fn trim(&self, at: XY, others: &[Piece]) -> Result<Outcome, No> {
        let mut spared = vec![];
        let path = match *self {
            Piece::Line(l) => Path::Line(l),
            Piece::Rect(r) => {
                if r[0][0] == r[1][0] || r[0][1] == r[1][1] {
                    return Err(No::TooSmall);
                }
                // Only the side that is nearest is cut.
                let all = sides(r);
                let near = (0..4).min_by(|&i, &j| off(all[i], at).total_cmp(&off(all[j], at))).unwrap_or(0);
                spared.extend((0..4).filter(|i| *i != near).map(|i| Piece::Line(all[i])));
                Path::Line(all[near])
            }
            Piece::Arc(v) => Path::Round(Round::arc(v).ok_or(No::TooSmall)?),
            Piece::Circle(c, r) => Path::Round(Round { c, r, part: None }),
        };
        let (closed, ends) = match path {
            Path::Line([a, b]) | Path::Ray([a, b]) if a == b => return Err(No::TooSmall),
            Path::Line(l) | Path::Ray(l) => (false, l),
            Path::Round(o) if !(o.r > 0. && o.r <= WIDEST) => return Err(No::TooSmall),
            Path::Round(o) => (o.part.is_none(), o.part.map_or([o.c; 2], |p| p.0)),
        };
        let share = |p: XY| match path {
            Path::Line(l) | Path::Ray(l) => along(l, p),
            Path::Round(o) => o.share(p),
        };
        let mut cuts: Vec<(f64, XY, usize)> = vec![];
        let (mut touched, mut together) = (false, false);
        for (i, other) in others.iter().enumerate() {
            let met = Met::of(path, other);
            if met.together {
                together = true;
                continue;
            }
            for p in met.at {
                touched = true;
                let t = share(p);
                // It ends there already.
                if !closed && !(SAME..=1. - SAME).contains(&t) || cuts.iter().any(|c| same(c.1, p)) {
                    continue;
                }
                cuts.push((t, p, i));
            }
        }
        if !touched {
            return Err(if together { No::Unclear } else { No::Nothing });
        }
        if closed && cuts.len() < 2 {
            return Err(No::Nothing);
        }
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let here = match path {
            Path::Line(l) | Path::Ray(l) => along(l, at).clamp(0., 1.),
            // Beside the arc it is the nearer end.
            Path::Round(o) if !closed && !o.holds(at) => f64::from(!self.at_start(at)),
            Path::Round(o) => o.share(at),
        };
        if cuts.iter().any(|c| (c.0 - here).abs() <= SAME) {
            return Err(No::Unclear);
        }
        let next = cuts.partition_point(|c| c.0 < here);
        let (before, after) = if closed {
            // Past the last one it is before the first again.
            (Some(cuts[(next + cuts.len() - 1) % cuts.len()]), Some(cuts[next % cuts.len()]))
        } else {
            (next.checked_sub(1).map(|i| cuts[i]), cuts.get(next).copied())
        };
        let span = |a: XY, b: XY| match path {
            Path::Line(_) | Path::Ray(_) => Piece::Line([a, b]),
            Path::Round(o) => o.between(a, b),
        };
        let (from, to) = (before.map_or(ends[0], |c| c.1), after.map_or(ends[1], |c| c.1));
        let mut left = vec![];
        if closed {
            left.push(span(to, from));
        } else {
            left.extend(before.map(|c| span(ends[0], c.1)));
            left.extend(after.map(|c| span(c.1, ends[1])));
        }
        left.extend(spared);
        let mut by: Vec<usize> = before.into_iter().chain(after).map(|c| c.2).collect();
        by.dedup();
        Ok(Outcome { left, shown: vec![span(from, to)], by })
    }

    /// The end nearer to `at` goes on until it meets something. An arc that meets nothing closes.
    fn extend(&self, at: XY, others: &[Piece]) -> Result<Outcome, No> {
        let start = self.at_start(at);
        let (from, end) = match *self {
            Piece::Line([a, b]) | Piece::Arc([a, _, b]) => if start { (b, a) } else { (a, b) },
            _ => return Err(No::Nothing),
        };
        let turned = match *self {
            Piece::Arc(v) => {
                let o = Round::arc(v).ok_or(No::TooSmall)?;
                Some((o, o.part.map_or(0., |p| p.2)))
            }
            _ if from == end => return Err(No::TooSmall),
            _ => None,
        };
        // An arc may go on all the way round.
        let path = turned.map_or(Path::Ray([from, end]), |(o, _)| Path::Round(Round { part: None, ..o }));
        let far = |p: XY| match turned {
            None => (len(sub(p, from)) > len(sub(end, from))).then(|| len(sub(p, end))),
            Some((o, sweep)) => {
                let on = (o.angle(p) - o.angle(end)).rem_euclid(TAU);
                let on = if (sweep > 0.) != start { on } else { (TAU - on).rem_euclid(TAU) };
                (on > NO_TURN && sweep.abs() + on < TAU - NO_TURN).then_some(on)
            }
        };
        let mut best: Option<(f64, XY, usize)> = None;
        for (i, other) in others.iter().enumerate() {
            let met = Met::of(path, other);
            if met.together {
                continue;
            }
            // One that ends at a shape already crosses it there, a nanometre or two beside its end. An arc has
            // nowhere to go between there and its end: it closes.
            let own = |p: XY| same(p, end) || turned.is_some() && len(sub(p, from)) <= 10.;
            for p in met.at.into_iter().filter(|p| !own(*p)) {
                if let Some(d) = far(p).filter(|d| best.is_none_or(|b| *d < b.0)) {
                    best = Some((d, p, i));
                }
            }
        }
        let made = match (best, turned) {
            (None, None) => return Err(No::Nothing),
            (None, Some((o, _))) => Piece::Circle(o.c, o.r.round()),
            (Some((_, p, _)), None) => Piece::Line(if start { [p, from] } else { [from, p] }),
            (Some((_, p, _)), Some((o, _))) => if start { o.between(p, from) } else { o.between(from, p) },
        };
        Ok(Outcome { left: vec![made], shown: vec![made], by: best.map(|b| b.2).into_iter().collect() })
    }
}

#[cfg(test)]
#[path = "recut_tests.rs"]
mod tests;
