//! The way of a differential pair in open space, as KiCad's `DIFF_PAIR_PLACER::routeHead` finds it: "gateways" at both ends,
//! where the traces can be side by side, are joined in every combination, and the best of these is taken. In whole nanometres,
//! and in the order of `pns_diff_pair.cpp`, since of two that are as good the later one counts.
//! What stands in the way is not looked at here.

pub(super) type P = [i64; 2];
pub(super) type Chain = Vec<P>;

const OBTUSE: u8 = 0x01;
const RIGHT: u8 = 0x02;
const ACUTE: u8 = 0x04;
const STRAIGHT: u8 = 0x08;
const HALF_FULL: u8 = 0x10;
const UNDEFINED: u8 = 0x20;
/// `DP_PARALLELITY_THRESHOLD`
const PARALLEL: i64 = 10;
/// `DP_DEFAULT_GAP_EPSILON`
const GAP_SLACK: i64 = 1000;
/// `DP_CPR_SWITCH_POSTURE_RATIO`
const SWITCH: f32 = 10.;
/// How far a gateway is led on before the pair turns: 0.4 mm.
const LED_ON: i64 = 400_000;

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}
fn times(a: P, k: i64) -> P {
    [a[0] * k, a[1] * k]
}
fn dot(a: P, b: P) -> i128 {
    i128::from(a[0]) * i128::from(b[0]) + i128::from(a[1]) * i128::from(b[1])
}
fn cross(a: P, b: P) -> i128 {
    i128::from(a[0]) * i128::from(b[1]) - i128::from(a[1]) * i128::from(b[0])
}
fn perpendicular(a: P) -> P {
    [-a[1], a[0]]
}
/// `rescale`: `a * b / c` to the nearest whole number.
fn scaled(a: i128, b: i128, c: i128) -> i128 {
    let n = a * b;
    if (n < 0) != (c < 0) { (n - c / 2) / c } else { (n + c / 2) / c }
}
fn root(v: i128) -> i64 {
    (v.max(0) as u128).isqrt() as i64
}
/// `EuclideanNorm`, to the nearest.
fn length(a: P) -> i64 {
    let n = dot(a, a);
    let f = i128::from(root(n));
    (f + i128::from(n - f * f > f)) as i64
}
/// `VECTOR2I::Resize`
fn resized(v: P, to: i64) -> P {
    if v == [0, 0] {
        return v;
    }
    let size = if v[0].abs() == v[1].abs() {
        [to.abs() as f64 * std::f64::consts::FRAC_1_SQRT_2; 2]
    } else {
        let (long, all) = (i128::from(to) * i128::from(to), dot(v, v));
        v.map(|k| (scaled(long, i128::from(k) * i128::from(k), all) as f64).sqrt())
    };
    [0, 1].map(|k| (if v[k] < 0 { -(size[k].round() as i64) } else { size[k].round() as i64 }) * to.signum())
}
/// `makeGapVector`: no shorter than `length` when it is taken twice.
fn gap_vector(dir: P, want: i64) -> P {
    if dir == [0, 0] {
        return dir;
    }
    let mut l = want / 2;
    loop {
        let v = resized(dir, l);
        l += 1;
        if length(times(v, 2)) >= want {
            return v;
        }
    }
}

/// `DIRECTION_45`, from north clockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Dir(Option<u8>);
impl Dir {
    fn of(v: P) -> Self {
        if v == [0, 0] {
            return Self(None);
        }
        let mut turn = 450. - (-(v[1] as f64)).atan2(v[0] as f64).to_degrees();
        if turn >= 360. {
            turn -= 360.;
        }
        if turn < 0. {
            turn += 360.;
        }
        Self(Some((((turn + 22.5) / 45.) as i64).rem_euclid(8) as u8))
    }
    fn along(s: Seg) -> Self {
        Self::of(sub(s.1, s.0))
    }
    fn turned(self, by: u8) -> Self {
        Self(self.0.map(|d| (d + by) % 8))
    }
    fn right(self) -> Self {
        self.turned(1)
    }
    fn left(self) -> Self {
        self.turned(7)
    }
    fn opposite(self) -> Self {
        self.turned(4)
    }
    fn mask(self) -> u32 {
        self.0.map_or(1 << 31, |d| 1 << d)
    }
    fn vector(self) -> P {
        self.0.map_or([0, 0], |d| [[0, -1], [1, -1], [1, 0], [1, 1], [0, 1], [-1, 1], [-1, 0], [-1, -1]][usize::from(d)])
    }
    fn diagonal(self) -> bool {
        self.0.is_some_and(|d| d % 2 == 1)
    }
    fn angle(self, other: Self) -> u8 {
        let (Some(a), Some(b)) = (self.0, other.0) else { return UNDEFINED };
        match a.abs_diff(b) {
            0 => STRAIGHT,
            1 | 7 => OBTUSE,
            2 | 6 => RIGHT,
            3 | 5 => ACUTE,
            _ => HALF_FULL,
        }
    }
}
const EVERY_WAY: u32 = 0xffff;

/// `SEG`
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seg(P, P);
impl Seg {
    fn way(self) -> P {
        sub(self.1, self.0)
    }
    fn along(self, t: i128) -> P {
        let (d, l) = (self.way(), dot(self.way(), self.way()));
        [0, 1].map(|k| self.0[k] + scaled(t, i128::from(d[k]), l) as i64)
    }
    /// `LineProject`
    fn project(self, p: P) -> P {
        if self.0 == self.1 { self.0 } else { self.along(self.on(p)) }
    }
    /// `TCoef`
    fn on(self, p: P) -> i128 {
        dot(self.way(), sub(p, self.0))
    }
    fn nearest(self, p: P) -> P {
        let t = self.on(p);
        if self.0 == self.1 || t < 0 {
            self.0
        } else if t > dot(self.way(), self.way()) {
            self.1
        } else {
            self.along(t)
        }
    }
    /// `SquaredDistance` to a point
    fn off(self, p: P) -> i128 {
        let (ab, ap) = (self.way(), sub(p, self.0));
        let (e, f) = (dot(ap, ab), dot(ab, ab));
        if e <= 0 {
            return dot(ap, ap);
        }
        if e >= f {
            let bp = sub(p, self.1);
            return dot(bp, bp);
        }
        let c = cross(ab, ap) as f64;
        (c * c / f as f64).round() as i128
    }
    fn holds(self, p: P) -> bool {
        self.off(p) <= 3
    }
    /// How far this is from the line of the other, squared and with its side.
    fn aside(self, p: P) -> i128 {
        let det = cross(self.way(), sub(p, self.0));
        let l = dot(self.way(), self.way());
        if l == 0 { 0 } else { det.signum() * scaled(det, det, l) }
    }
    /// `LineDistance` with its side
    fn line_distance(self, p: P) -> i64 {
        let d = self.aside(p);
        d.signum() as i64 * root(d.abs())
    }
    fn mutual(self, other: Self) -> Option<[i128; 2]> {
        let (a, b) = if dot(self.way(), self.way()) < dot(other.way(), other.way()) { (other, self) } else { (self, other) };
        (a.0 != a.1).then(|| [a.aside(b.0), a.aside(b.1)])
    }
    fn parallel(self, other: Self, within: i64) -> bool {
        self.mutual(other).is_some_and(|[a, b]| (a - b).abs() <= i128::from(within * within))
    }
    /// `ApproxCollinear`
    fn in_line(self, other: Self, within: i64) -> bool {
        self.mutual(other).is_some_and(|d| d.iter().all(|v| v.abs() <= i128::from(within * within)))
    }
    /// `Collinear`
    fn collinear(self, other: Self) -> bool {
        [other.0, other.1].iter().all(|p| cross(self.way(), sub(*p, self.0)).abs() <= 1)
    }
    fn meets(self, other: Self) -> bool {
        let apart = |k: usize| self.0[k].max(self.1[k]) < other.0[k].min(other.1[k]) || other.0[k].max(other.1[k]) < self.0[k].min(self.1[k]);
        if apart(0) || apart(1) {
            return false;
        }
        let (d1, d2, off) = (self.way(), other.way(), sub(other.0, self.0));
        let det = cross(d2, d1);
        if det == 0 {
            return cross(d1, off) == 0;
        }
        let within = |v: i128| if det > 0 { (0..=det).contains(&v) } else { (det..=0).contains(&v) };
        within(cross(d1, off)) && within(cross(d2, off))
    }
    /// `IntersectLines`: both without an end.
    fn crossing(self, other: Self) -> Option<P> {
        let (d1, d2, off) = (self.way(), other.way(), sub(other.0, self.0));
        let det = cross(d2, d1);
        if det == 0 {
            if cross(d1, off) != 0 {
                return None;
            }
            return Some(if other.0 == other.1 {
                other.0
            } else if self.0 == self.1 {
                self.0
            } else {
                [0, 1].map(|k| (self.0[k] + other.0[k]) / 2)
            });
        }
        let t = cross(d1, off);
        Some([0, 1].map(|k| other.0[k] + scaled(t, i128::from(d2[k]), det) as i64))
    }
    fn distance(self, other: Self) -> i64 {
        let least = if self.0 == self.1 {
            other.off(self.0)
        } else if other.0 == other.1 {
            self.off(other.0)
        } else if self.meets(other) {
            0
        } else {
            let from = |s: Self, p: P| {
                let d = sub(s.nearest(p), p);
                dot(d, d)
            };
            from(other, self.0).min(from(other, self.1)).min(from(self, other.0)).min(from(self, other.1))
        };
        root(least)
    }
}

fn segs(c: &[P]) -> impl DoubleEndedIterator<Item = Seg> + '_ {
    c.windows(2).map(|w| Seg(w[0], w[1]))
}
fn long(c: &[P]) -> i64 {
    segs(c).map(|s| length(s.way())).sum()
}
/// `SHAPE_LINE_CHAIN::Append`: a point that is there already is not put twice.
fn append(c: &mut Chain, more: &[P]) {
    let Some(first) = more.first() else { return };
    let skip = usize::from(c.last() == Some(first));
    c.extend(&more[skip..]);
}
/// `DIRECTION_45::BuildInitialTrace` with a sharp corner of 45 degrees
fn initial(a: P, b: P, diagonal: bool) -> Chain {
    let d = sub(b, a);
    let (w, h) = (d[0].abs(), d[1].abs());
    if w == 0 || h == 0 || w == h {
        return if a == b { vec![a] } else { vec![a, b] };
    }
    let (sw, sh) = (d[0].signum(), d[1].signum());
    let least = w.min(h);
    let corner = if diagonal {
        [least * sw, least * sh]
    } else if w > h {
        [(w - h) * sw, 0]
    } else {
        [0, (h - w) * sh]
    };
    vec![a, add(a, corner), b]
}
/// `SHAPE_LINE_CHAIN::Simplify2`
fn simplify(c: &mut Chain) {
    if c.len() < 3 {
        return;
    }
    if c.len() == 3 {
        if c[0] == c[1] || c[1] == c[2] {
            c.remove(1);
        }
        return;
    }
    c.dedup();
    let old = std::mem::take(c);
    let (mut i, n) = (0, old.len());
    while i + 2 < n {
        let from = old[i];
        let mut to = i;
        while to + 2 < n {
            let s = Seg(from, old[to + 2]);
            if s.line_distance(old[to + 1]).abs() > 1 && !s.collinear(Seg(from, old[to + 1])) {
                break;
            }
            to += 1;
        }
        c.push(from);
        i = to.max(i);
        if to == n - 2 {
            c.push(old[n - 1]);
            return;
        }
        i += 1;
    }
    if n > 1 {
        c.push(old[n - 2]);
    }
    c.push(old[n - 1]);
}
/// `SHAPE_LINE_CHAIN::Replace`: the points from `a` to `b` by those of another line.
fn replace(c: &mut Chain, mut a: usize, mut b: usize, with: &[P]) {
    let mut new = with.to_vec();
    if new.first() == Some(&c[a]) {
        a += 1;
        new.remove(0);
    }
    if !new.is_empty() && new.last() == Some(&c[b]) && b > 0 {
        b -= 1;
        new.pop();
    }
    if a <= b {
        c.drain(a..=b);
    }
    c.splice(a..a, new);
}

/// What a pair starts from or ends on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Prim {
    Round(i64),
    /// The box about it.
    Box(P),
    /// An oval: its width, and from the middle of one round end to that of the other.
    Oval(i64, i64),
    /// A track, from its start to its end as the board has it, and its width.
    Track(P, P, i64),
}
impl Prim {
    fn least(self) -> i64 {
        match self {
            Prim::Round(d) => d,
            Prim::Box(s) => s[0].min(s[1]),
            Prim::Oval(w, _) => w,
            Prim::Track(.., w) => w,
        }
    }
    /// `anchorDirection`
    fn dir(self, at: P) -> Dir {
        match self {
            Prim::Track(a, b, _) if a == at => Dir::of(sub(a, b)),
            Prim::Track(a, b, _) => Dir::of(sub(b, a)),
            _ => Dir(None),
        }
    }
}
/// The positive half, then the negative one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ends {
    pub at: [P; 2],
    pub prims: [Prim; 2],
}
impl Ends {
    fn dirs(&self) -> [Dir; 2] {
        [0, 1].map(|i| self.prims[i].dir(self.at[i]))
    }
    /// `CursorOrientation`: the middle, and which way the pair goes on from there.
    fn heading(&self, cursor: P) -> (P, P) {
        let mut at = self.at;
        if let [Prim::Track(a, b, _), Prim::Track(c, d, _)] = self.prims {
            at = [b, d];
            if a != b && c != d && Seg(a, b).parallel(Seg(c, d), 1) {
                return ([0, 1].map(|k| (b[k] + d[k]) / 2), resized(sub(b, a), length(sub(b, d))));
            }
        }
        let middle = [0, 1].map(|k| (at[0][k] + at[1][k]) / 2);
        let way = perpendicular(sub(at[0], at[1]));
        (middle, if dot(way, sub(cursor, middle)) < 0 { times(way, -1) } else { way })
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Dims {
    pub width: i64,
    pub gap: i64,
    pub via: i64,
    pub via_gap: i64,
    /// What the rules ask for between the two that it starts from, or ends on.
    pub clearance: i64,
}
impl Dims {
    fn pitch(&self) -> i64 {
        self.gap + self.width
    }
    fn coupled(&self, gap: i64) -> bool {
        (self.gap - GAP_SLACK..=self.gap + GAP_SLACK).contains(&gap)
    }
    /// `DIFF_PAIR::CoupledLength`; none where the two are too near.
    fn beside(&self, p: &[P], n: &[P]) -> Option<i64> {
        let least = self.clearance.min(self.gap - GAP_SLACK);
        let mut total = 0;
        for a in segs(p) {
            for b in segs(n) {
                let apart = a.distance(b) - self.width;
                if apart < least {
                    return None;
                }
                if a.parallel(b, PARALLEL) && self.coupled(apart) {
                    total += common(a, b).unwrap_or(0);
                }
            }
        }
        Some(total)
    }
}
/// `commonParallelProjection`: how much of the first is beside the second.
fn common(p: Seg, n: Seg) -> Option<i64> {
    let on = [p.on(p.project(n.0)), p.on(p.project(n.1))];
    let end = p.on(p.1);
    if end <= on[0].min(on[1]) || on[0].max(on[1]) <= 0 {
        return None;
    }
    let mut t = [0, end, on[0], on[1]];
    t.sort_unstable();
    Some(length(sub(p.along(t[2]), p.along(t[1]))))
}

/// `DP_GATEWAY`
#[derive(Clone, Debug)]
struct Gate {
    at: [P; 2],
    diagonal: bool,
    angles: u8,
    priority: i32,
    mask: u32,
    dirs: [Dir; 2],
    /// From what the pair starts from to here.
    lines: Option<[Chain; 2]>,
}
impl Gate {
    fn new(p: P, n: P, diagonal: bool) -> Self {
        Self { at: [p, n], diagonal, angles: OBTUSE, priority: 0, mask: 0, dirs: [Dir(None); 2], lines: None }
    }
    fn ranked(p: P, n: P, diagonal: bool, angles: u8, priority: i32, mask: u32) -> Self {
        Self { angles, priority, mask, ..Self::new(p, n, diagonal) }
    }
    fn led_on(&self, by: i64) -> Option<Self> {
        if self.dirs[0] != self.dirs[1] {
            return None;
        }
        let l = resized(self.dirs[0].vector(), by);
        let across = self.dirs[0].turned(2).vector();
        let [mut p, mut n] = self.at.map(|a| add(a, l));
        let (from_n, from_p) = (Seg(n, add(n, across)), Seg(p, add(p, across)));
        if from_n.line_distance(p) < -10 {
            p = from_n.project(p);
        } else if from_p.line_distance(n) < -10 {
            n = from_p.project(n);
        }
        let mut out = self.clone();
        let lines = out.lines.get_or_insert_default();
        append(&mut lines[0], &[p]);
        append(&mut lines[1], &[n]);
        out.at = [p, n];
        Some(out)
    }
    /// Turned by 45 degrees, the outer trace going a little further before that.
    fn turned(&self, left: bool, pitch: i64) -> Option<Self> {
        let invert = cross(self.dirs[0].vector(), sub(self.at[0], self.at[1])) > 0;
        let lead = (pitch as f64 * (22.5 * std::f64::consts::PI / 180.).tan()) as i64 + 1;
        let mut out = self.clone();
        let lines = out.lines.as_mut()?;
        let outer = usize::from(left);
        let to = add(*lines[outer].last()?, resized(self.dirs[outer].vector(), lead));
        append(&mut lines[outer], &[to]);
        out.at = [*lines[0].last()?, *lines[1].last()?];
        out.diagonal = !self.diagonal;
        out.dirs = self.dirs.map(|d| if left == invert { d.right() } else { d.left() });
        out.mask = out.dirs[0].mask();
        Some(out)
    }
    fn with_lines(&mut self, from: [P; 2]) {
        if self.lines.is_none() {
            self.lines = Some([0, 1].map(|i| {
                let mut c = initial(self.at[i], from[i], self.diagonal);
                c.reverse();
                c
            }));
        }
    }
}

struct Gates {
    dims: Dims,
    all: Vec<Gate>,
}
impl Gates {
    /// `addGateway` with its turns
    fn put_turning(&mut self, gate: Gate) {
        let (pitch, further) = (self.dims.pitch(), 3 * self.dims.width);
        let (left, right) = (gate.turned(true, pitch), gate.turned(false, pitch));
        self.all.push(gate);
        if let Some(left) = left {
            let on = left.led_on(further);
            self.all.push(left);
            if let Some(on) = on {
                let again = on.turned(true, pitch);
                self.all.push(on);
                self.all.extend(again);
            }
        }
        if let Some(right) = right {
            let again = right.led_on(further).and_then(|on| on.turned(false, pitch));
            self.all.push(right);
            self.all.extend(again);
        }
    }
    /// `BuildFromPrimitivePair`
    fn from_ends(dims: Dims, ends: &Ends, diagonal: bool) -> Self {
        let mut out = Self { dims, all: vec![] };
        let [p, n] = ends.at;
        let (ortho, slant) = match ends.prims {
            [Prim::Track(..), Prim::Track(..)] => {
                out.go_on(ends, diagonal);
                return out;
            }
            [Prim::Track(..), _] | [_, Prim::Track(..)] => return out,
            [Prim::Round(_), _] => (None, 0),
            [Prim::Box(s), _] => (Some((s[0].max(s[1]) + 1) * 3 / 2), (s[0] - s[1]).abs()),
            [Prim::Oval(w, l), _] => (Some(w + l), l),
        };
        let in_line = (0.1 * ends.prims[0].least().min(ends.prims[1].least()) as f64) as i64;
        let d = sub(p, n);
        if let (Some(ortho), true) = (ortho, d[0] == 0 || d[1] == 0 || d[0].abs() == d[1].abs()) {
            let off = (length(d) - dims.pitch()).max(0);
            for (k, far) in [ortho, slant].into_iter().enumerate() {
                let dir = gap_vector(perpendicular(d), far);
                let (dp, dv) = (gap_vector(dir, off), gap_vector(sub(n, p), off));
                for sign in [1, -1] {
                    let (on, out_to) = (times(dir, sign), times(add(dir, dp), sign));
                    let at = [add(add(p, out_to), dv), sub(add(n, out_to), dv)];
                    let way = Dir::of(on);
                    let gate = Gate {
                        priority: 101 - k as i32,
                        mask: way.mask(),
                        dirs: [way; 2],
                        lines: Some([vec![p, add(p, on), at[0]], vec![n, add(n, on), at[1]]]),
                        ..Gate::new(at[0], at[1], false)
                    };
                    let on = gate.led_on(LED_ON);
                    out.all.push(gate);
                    if let Some(on) = on {
                        out.put_turning(on);
                    }
                }
            }
        }
        out.generic(p, n, in_line, false);
        out
    }
    /// `buildDpContinuation`: from the ends of two tracks.
    fn go_on(&mut self, ends: &Ends, diagonal: bool) {
        let [p, n] = ends.at;
        self.all.push(Gate { priority: 100, ..Gate::new(p, n, diagonal) });
        let dirs = ends.dirs();
        let [Prim::Track(a, b, _), Prim::Track(c, d, _)] = ends.prims else { return };
        if dirs[0] != dirs[1] {
            return;
        }
        let across = dirs[0].turned(2).vector();
        let (on_p, on_n) = (Seg(a, b), Seg(c, d));
        let mut lines = [vec![p], vec![n]];
        // The one that is behind comes up beside the other.
        if let Some(at) = Seg(n, add(n, across)).crossing(on_p).filter(|q| !on_p.holds(*q)) {
            append(&mut lines[0], &[at]);
        }
        if let Some(at) = Seg(p, add(p, across)).crossing(on_n).filter(|q| !on_n.holds(*q)) {
            append(&mut lines[1], &[at]);
        }
        let at = [0, 1].map(|i| lines[i][lines[i].len() - 1]);
        let gate = Gate { priority: 100, mask: dirs[0].mask(), dirs, lines: Some(lines), ..Gate::new(at[0], at[1], !diagonal) };
        let back = Gate { dirs: dirs.map(Dir::opposite), ..gate.clone() };
        self.put_turning(gate);
        self.put_turning(back);
    }
    /// `BuildForCursor`
    fn at_cursor(dims: Dims, at: P, vias: bool) -> Self {
        let mut out = Self { dims, all: vec![] };
        let gap = if vias { dims.via_gap + dims.via } else { dims.pitch() };
        for diagonal in [false, true] {
            for i in 0..4 {
                let dir = if !diagonal {
                    let d = gap_vector([gap, gap], gap);
                    [if i % 2 == 0 { -d[0] } else { d[0] }, if i / 2 == 0 { -d[1] } else { d[1] }]
                } else {
                    let v = (gap + 1) / 2 * if i % 2 == 1 { -1 } else { 1 };
                    if i / 2 == 0 { [v, 0] } else { [0, v] }
                };
                let (p, n) = (add(at, dir), sub(at, dir));
                if vias {
                    out.generic(p, n, 0, true);
                } else {
                    let way = Dir::of(dir).turned(2);
                    out.all.push(Gate { mask: way.mask() | way.opposite().mask(), ..Gate::new(p, n, diagonal) });
                }
            }
        }
        out
    }
    /// `BuildGeneric`
    fn generic(&mut self, p: P, n: P, in_line: i64, vias: bool) {
        let gap = self.dims.pitch();
        let apart = length(sub(n, p));
        let cross_at = |at: P, ways: [P; 2]| ways.map(|w| Seg(sub(at, w), add(at, w)));
        let straight = |at: P| cross_at(at, [[100, 0], [0, 100]]);
        let slanting = |at: P| cross_at(at, [[100, 100], [-100, 100]]);
        let (st_p, st_n, d_p, d_n) = (straight(p), straight(n), slanting(p), slanting(n));
        let across = Dir::of(sub(p, n)).turned(2);
        self.all.push(Gate::ranked(p, n, false, UNDEFINED, -1, across.mask() | across.opposite().mask()));
        let within = if in_line == 0 { PARALLEL } else { in_line };
        for i in 0..2 {
            let slant = d_p[i].in_line(d_n[i], within);
            if !vias && (slant || st_p[i].in_line(st_n[i], within)) {
                let dir = gap_vector(sub(n, p), gap + gap / 2);
                let m = [0, 1].map(|k| (p[k] + n[k]) / 2);
                let mut put = |p, n, priority| self.all.push(Gate::ranked(p, n, slant, OBTUSE, priority, EVERY_WAY));
                put(sub(m, dir), add(m, dir), if apart > 3 * gap { 2 } else { 1 });
                let dir = gap_vector(sub(n, p), 2 * gap);
                let side = perpendicular(dir);
                put(sub(p, dir), add(sub(p, dir), side), 2);
                put(sub(p, dir), sub(sub(p, dir), side), 2);
                put(add(add(n, dir), side), add(n, dir), 2);
                put(sub(add(n, dir), side), add(n, dir), 2);
            }
        }
        let up = |k: f64| (gap as f64 * k).ceil() as i64;
        let (short, wide) = (up(std::f64::consts::FRAC_1_SQRT_2), up(std::f64::consts::SQRT_2));
        for i in 0..2 {
            for j in 0..2 {
                let ways = [
                    d_n[i].crossing(d_p[j]).filter(|_| !d_n[i].collinear(d_p[j])),
                    st_p[i].crossing(st_n[j]).filter(|_| !st_p[i].collinear(st_p[j])),
                ];
                let dir = Dir::of(sub(p, n)).turned(6);
                for (k, m) in ways.into_iter().enumerate() {
                    let Some(m) = m.filter(|m| *m != p && *m != n) else { continue };
                    let (to_p, to_n) = (resized(sub(p, m), short), resized(sub(n, m), short));
                    let next = if dir.angle(Dir::of(to_p)) == OBTUSE { dir.opposite() } else { dir };
                    let mut gate = Gate {
                        dirs: [next; 2],
                        ..Gate::ranked(add(m, to_p), add(m, to_n), k == 0, OBTUSE, if apart > 3 * gap { 10 } else { 20 }, next.mask())
                    };
                    gate.with_lines([p, n]);
                    let on = gate.led_on(LED_ON).filter(|_| !vias);
                    self.all.push(gate);
                    if let Some(on) = on {
                        self.put_turning(on);
                    }
                }
                if vias {
                    continue;
                }
                for m in [st_n[i].crossing(d_p[j]), st_p[i].crossing(d_n[j])].into_iter().flatten().filter(|m| *m != p && *m != n) {
                    for (a, b) in [(wide, gap), (gap, wide)] {
                        let (to_p, to_n) = (resized(sub(p, m), a), resized(sub(n, m), b));
                        if Dir::of(to_p).angle(Dir::of(to_n)) != ACUTE {
                            self.all.push(Gate::new(add(m, to_p), add(m, to_n), true));
                        }
                    }
                }
            }
        }
        for g in &mut self.all {
            g.with_lines([p, n]);
        }
    }
}

struct Fit {
    lines: [Chain; 2],
    diagonal: bool,
    score: i32,
    coupled: f32,
}
/// `CheckConnectionAngle`
fn goes_on(a: &[Chain; 2], b: &[Chain; 2], mask: u8) -> bool {
    (0..2).all(|i| match (segs(&a[i]).next_back(), segs(&b[i]).next()) {
        (Some(a), Some(b)) => Dir::along(a).angle(Dir::along(b)) & mask != 0,
        _ => true,
    })
}
/// `DIFF_PAIR::BuildInitial`
fn join(dims: &Dims, entry: &Gate, target: &Gate, diagonal: bool, vias: bool) -> Option<Fit> {
    let mid = [0, 1].map(|i| initial(entry.at[i], target.at[i], diagonal));
    if let (Some(first), Some(last)) = (segs(&mid[0]).next(), segs(&mid[0]).next_back()) {
        if entry.mask != 0 && entry.mask & Dir::along(first).mask() == 0 || target.mask != 0 && target.mask & Dir::along(last).opposite().mask() == 0 {
            return None;
        }
    }
    let mut lines = mid.clone();
    if let Some(from) = &entry.lines {
        if !goes_on(from, &mid, entry.angles | STRAIGHT | OBTUSE) {
            return None;
        }
        lines = from.clone();
        (0..2).for_each(|i| append(&mut lines[i], &mid[i]));
    }
    if let Some(to) = &target.lines {
        let mut to = to.clone();
        to.iter_mut().for_each(|c| c.reverse());
        if !goes_on(&lines, &to, target.angles | STRAIGHT | OBTUSE) {
            return None;
        }
        (0..2).for_each(|i| append(&mut lines[i], &to[i]));
    }
    lines.iter_mut().for_each(simplify);
    let beside = dims.beside(&lines[0], &lines[1])?;
    let least = long(&lines[0]).min(long(&lines[1]));
    let coupled = if least >= 1 { beside as f32 / least as f32 } else { 0. };
    // A last piece of a nanometre or two turns back on the one before.
    if mid.iter().any(|c| c.len() == 3 && Seg(c[0], c[1]).holds(c[2])) || segs(&lines[0]).any(|a| segs(&lines[1]).any(|b| a.meets(b))) {
        return None;
    }
    if vias {
        let least = dims.via / 2 + 1 + dims.clearance - dims.width / 2;
        let off = |i: usize| lines[i].last().and_then(|p| segs(&lines[1 - i]).map(|s| root(s.off(*p))).min());
        if (0..2).any(|i| off(i).is_none_or(|d| d < least)) {
            return None;
        }
    }
    Some(Fit { lines, diagonal, score: entry.priority + target.priority, coupled })
}

/// Where the pair is to go.
pub(super) enum Goal<'a> {
    /// Onto these two, with two vias there if they fit.
    On(&'a Ends, bool),
    /// Free, or with two vias. The middle of a pair that the vias go about is taken as it is.
    Cursor { at: P, vias: bool, middle: bool },
}
/// `routeHead`: both traces, or none where KiCad finds no way either. `diagonal` is the posture.
pub(super) fn route(dims: Dims, start: &Ends, goal: &Goal, diagonal: bool) -> Option<[Chain; 2]> {
    let entries = Gates::from_ends(dims, start, diagonal);
    let (targets, vias) = match goal {
        Goal::On(ends, vias) => (Gates::from_ends(dims, ends, diagonal), *vias),
        Goal::Cursor { at, vias, middle } => {
            // Close to the line that the pair is on already it stays there.
            let (from, way) = start.heading(*at);
            let on = Seg(from, add(from, way)).project(*at);
            let to = if *middle || length(sub(on, *at)) > dims.pitch() / 2 { *at } else { on };
            (Gates::at_cursor(dims, to, *vias), *vias)
        }
    };
    let mut fits = vec![];
    for diagonal in [true, false] {
        for e in &entries.all {
            fits.extend(targets.all.iter().filter_map(|t| join(&dims, e, t, diagonal, vias)));
        }
    }
    let dirs = start.dirs();
    let bends_well = |f: &Fit| {
        dirs.iter().any(|d| d.0.is_none())
            || (0..2).all(|i| dirs[i].angle(segs(&f.lines[i]).next().map_or(Dir(None), Dir::along)) & (OBTUSE | STRAIGHT) != 0)
    };
    for strict in [true, false] {
        let mut best: [Option<&Fit>; 2] = [None, None];
        let (mut score, mut coupled) = ([-100; 2], [0f32; 2]);
        for f in fits.iter().filter(|f| !strict || bends_well(f)) {
            let k = usize::from(f.diagonal);
            if f.score >= score[k] || f.coupled > coupled[k] * 5. && coupled[k] < 0.2 {
                (best[k], score[k], coupled[k]) = (Some(f), f.score, f.coupled);
            }
        }
        let [a, b] = best;
        let chosen = match (a, b) {
            (Some(a), Some(b)) if a.coupled > SWITCH * b.coupled => a,
            (Some(a), Some(b)) if b.coupled > SWITCH * a.coupled => b,
            (Some(a), Some(b)) => if diagonal { b } else { a },
            (Some(f), None) | (None, Some(f)) => f,
            (None, None) => continue,
        };
        return Some(chosen.lines.clone());
    }
    None
}

/// `OPTIMIZER::mergeDpSegments`: corners that both can do without go. `clear` is asked about the positive half and the negative one.
pub(super) fn smooth(dims: &Dims, lines: &mut [Chain; 2], mut clear: impl FnMut(&[Chain; 2]) -> bool) {
    let count = |c: &Chain| c.len() as i64 - 1;
    let mut step = [0, 1].map(|i| count(&lines[i]) - 2);
    loop {
        for i in 0..2 {
            step[i] = step[i].min(count(&lines[i]) - 2);
        }
        if step[0] < 1 && step[1] < 1 {
            return;
        }
        let mut found = false;
        for i in 0..2 {
            if step[i] > 1 {
                found |= merge(dims, lines, i, step[i] as usize, &mut clear);
            }
        }
        if !found {
            step = step.map(|s| s - 1);
        }
    }
}
fn merge(dims: &Dims, lines: &mut [Chain; 2], own: usize, step: usize, clear: &mut impl FnMut(&[Chain; 2]) -> bool) -> bool {
    let (line, mate) = (lines[own].clone(), lines[1 - own].clone());
    let least = dims.clearance.min(dims.gap - GAP_SLACK);
    let order = |own_line: Chain, mate: Chain| if own == 0 { [own_line, mate] } else { [mate, own_line] };
    let mut fits = |own_line: &Chain, mate: &Chain| {
        segs(own_line).all(|a| segs(mate).all(|b| a.distance(b) - dims.width >= least)) && clear(&order(own_line.clone(), mate.clone()))
    };
    let beside = |a: &[P], b: &[P]| dims.beside(a, b).unwrap_or(0);
    let before = beside(&line, &mate);
    let spare = before / 10 - before;
    let seg = |c: &Chain, i: usize| Seg(c[i], c[i + 1]);
    let mut n = 1;
    while n + step + 2 < line.len() {
        let (a, b) = (seg(&line, n), seg(&line, n + step));
        let from = Dir::along(a);
        if from.angle(Dir::along(b)) == OBTUSE {
            let bypass = initial(a.0, b.1, from.diagonal());
            let mut new = line.clone();
            replace(&mut new, n, n + step, &bypass);
            // The other half goes along where it is beside the start of the new piece.
            let mut best: Option<(i64, Chain)> = None;
            let first = Seg(bypass[0], bypass[1]);
            let way = Dir::along(first);
            for s in 0..mate.len() - 1 {
                let on = seg(&mate, s);
                if !on.parallel(first, 1) || !dims.coupled(length(sub(on.project(bypass[0]), bypass[0])) - dims.width) {
                    continue;
                }
                for j in 1..mate.len() - 1 {
                    if s.abs_diff(j) < 2 {
                        continue;
                    }
                    let mut round = initial(mate[s], mate[j], way.diagonal());
                    let length = beside(&new, &round);
                    if s > j {
                        round.reverse();
                    }
                    let mut other = mate.clone();
                    replace(&mut other, s.min(j), s.max(j), &round);
                    if best.as_ref().is_none_or(|b| length > b.0) && fits(&new, &other) {
                        best = Some((length, other));
                    }
                }
            }
            let kept = match best {
                Some((_, other)) => (beside(&new, &other) + spare >= 0).then_some(other),
                None => (beside(&new, &mate) + spare >= 0 && fits(&new, &mate)).then(|| mate.clone()),
            };
            if let Some(mut other) = kept {
                simplify(&mut new);
                simplify(&mut other);
                *lines = order(new, other);
                return true;
            }
        }
        n += 1;
    }
    false
}
