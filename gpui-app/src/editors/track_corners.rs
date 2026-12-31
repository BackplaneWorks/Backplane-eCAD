//! KiCad's track corner modes: at 45° or 90°, sharp or rounded, and the arcs of the rounded ones.
use super::tools::{Lead, Leg, elbow45, elbow90};
use crate::canvas::XY;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Corners {
    #[default]
    Sharp45,
    Round45,
    Sharp90,
    Round90,
}
/// An arc from its first point through the second to the last.
pub type Curve = [XY; 3];

/// Which way a track bends on its way to somewhere.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bend {
    /// Along the axis first, and for right angles the long way first.
    pub straight: bool,
    pub corners: Corners,
}
impl From<bool> for Bend {
    fn from(straight: bool) -> Self {
        Self { straight, ..Self::default() }
    }
}

fn less(a: XY, b: XY) -> XY {
    [a[0] - b[0], a[1] - b[1]]
}
fn far(a: XY, b: XY) -> f64 {
    let [x, y] = less(a, b);
    x.hypot(y)
}
fn same(a: XY, b: XY) -> bool {
    far(a, b) < 1e-6
}
/// To the nanometre, which is what a file holds.
fn whole(p: XY) -> XY {
    p.map(|v| (v * 1e6).round() / 1e6)
}

impl Corners {
    /// The order that KiCad's `SwitchRoundingToNext` goes round in.
    pub fn next(self) -> Self {
        match self {
            Self::Sharp45 => Self::Round45,
            Self::Round45 => Self::Sharp90,
            Self::Sharp90 => Self::Round90,
            Self::Round90 => Self::Sharp45,
        }
    }
    pub fn said(self) -> &'static str {
        match self {
            Self::Sharp45 => "Track corners: 45°",
            Self::Round45 => "Track corners: 45°, rounded",
            Self::Sharp90 => "Track corners: 90°",
            Self::Round90 => "Track corners: 90°, rounded",
        }
    }
    pub fn right(self) -> bool {
        matches!(self, Self::Sharp90 | Self::Round90)
    }
    pub fn round(self) -> bool {
        matches!(self, Self::Round45 | Self::Round90)
    }
}

impl Bend {
    pub fn turned(self) -> Self {
        Self { straight: !self.straight, ..self }
    }
    /// What a track goes through after `a` to reach `b`, as KiCad's `BuildInitialTrace`, and the
    /// arc in it. A rounded corner takes up all of its shorter side.
    pub fn trace(self, a: XY, b: XY) -> (Vec<XY>, Vec<Curve>) {
        let points = match self.corners {
            Corners::Sharp45 | Corners::Round45 => elbow45(a, b, self.straight),
            _ => {
                let [w, h] = less(b, a).map(f64::abs);
                elbow90(a, b, (w > h) == self.straight)
            }
        };
        let [knee, end] = points[..] else { return (points, vec![]) };
        if !self.corners.round() {
            return (points, vec![]);
        }
        let t = far(a, knee).min(far(knee, end));
        let toward = |p: XY| {
            let (v, l) = (less(p, knee), far(p, knee));
            if l - t < 1e-6 { p } else { whole([knee[0] + v[0] * t / l, knee[1] + v[1] * t / l]) }
        };
        let (from, to) = (toward(a), toward(end));
        let half = far(from, to) / 2.;
        let chord = [(from[0] + to[0]) / 2., (from[1] + to[1]) / 2.];
        let deep = far(knee, chord);
        if deep < 1e-6 || half < 1e-6 {
            return (points, vec![]);
        }
        // The middle of the arc is as far from the corner as its centre less its radius.
        let (radius, centre) = (t * half / deep, t * t / deep);
        let by = (centre - radius) / deep;
        let mid = whole([knee[0] + (chord[0] - knee[0]) * by, knee[1] + (chord[1] - knee[1]) * by]);
        let mut out = vec![];
        for p in [from, to, end] {
            if !same(p, *out.last().unwrap_or(&a)) {
                out.push(p);
            }
        }
        (out, vec![[from, mid, to]])
    }
}

/// Centre, radius, where it starts and how far it turns, in radians.
fn round_of([a, m, b]: Curve) -> Option<(XY, f64, f64, f64)> {
    let (p, q) = (less(m, a), less(b, a));
    let d = 2. * (p[0] * q[1] - p[1] * q[0]);
    if d.abs() < 1e-12 {
        return None;
    }
    let (s, t) = (p[0] * p[0] + p[1] * p[1], q[0] * q[0] + q[1] * q[1]);
    let c = [a[0] + (q[1] * s - p[1] * t) / d, a[1] + (p[0] * t - q[0] * s) / d];
    let angle = |p: XY| (p[1] - c[1]).atan2(p[0] - c[0]);
    let turn = std::f64::consts::TAU;
    let (first, mid, end) = (angle(a), (angle(m) - angle(a)).rem_euclid(turn), (angle(b) - angle(a)).rem_euclid(turn));
    Some((c, far(a, c), first, if mid <= end { end } else { end - turn }))
}
pub fn long(arc: Curve) -> f64 {
    round_of(arc).map_or(far(arc[0], arc[2]), |(_, r, _, sweep)| r * sweep.abs())
}
/// The arc as short straight pieces, for an engine that is only asked about those, and how much
/// wider they have to be to cover what the arc itself covers.
pub fn chords(arc: Curve) -> (Vec<XY>, f64) {
    let Some((c, r, first, sweep)) = round_of(arc) else { return (vec![arc[0], arc[2]], 0.) };
    // A quarter of a micrometre between the pieces and the arc, or as near as 64 of them come.
    let n = (sweep.abs() / (8. * 2.5e-4 / r).sqrt()).ceil().clamp(2., 64.);
    let at = |i: usize| match i {
        0 => arc[0],
        i if i == n as usize => arc[2],
        i => { let a = first + sweep * i as f64 / n; whole([c[0] + r * a.cos(), c[1] + r * a.sin()]) }
    };
    // On either side, with a nanometre for rounding.
    let gap = r * (1. - (sweep / n / 2.).cos()) + 1e-6;
    ((0..=n as usize).map(at).collect(), 2. * gap)
}

impl Leg {
    pub fn new(layer: impl Into<String>, points: Vec<XY>) -> Self {
        Self { layer: layer.into(), points, arcs: vec![], width: None }
    }
    /// On along this way.
    pub fn follow(&mut self, lead: Lead) {
        self.prune();
        self.points.extend(lead.points);
        self.arcs.extend(lead.arcs);
    }
    /// The middle of the arc between two points that follow each other.
    pub fn mid(&self, a: XY, b: XY) -> Option<XY> {
        self.arcs.iter().find(|r| same(r[0], a) && same(r[2], b)).map(|r| r[1])
    }
    /// Forget the arcs whose points were taken back.
    pub fn prune(&mut self) {
        let points = &self.points;
        self.arcs.retain(|r| points.windows(2).any(|w| same(w[0], r[0]) && same(w[1], r[2])));
    }
    /// Without points that only divide a straight run.
    pub fn tidy(&mut self) {
        self.prune();
        let ends = |p: XY| self.arcs.iter().any(|r| same(r[0], p) || same(r[2], p));
        let mut out: Vec<XY> = vec![];
        for run in self.points.split_inclusive(|p| ends(*p)) {
            let run: Vec<XY> = out.last().copied().into_iter().chain(run.iter().copied()).collect();
            let run = super::tools::simplify(&run);
            out.extend(run.into_iter().skip(usize::from(!out.is_empty())));
        }
        self.points = out;
    }
    pub fn long(&self) -> f64 {
        self.points.windows(2).map(|w| self.mid(w[0], w[1]).map_or(far(w[0], w[1]), |m| long([w[0], m, w[1]]))).fold(0., |a, b| a + b)
    }
}

#[cfg(test)]
mod tests {
    use super::{Bend, Corners::*, Leg, Lead, chords, far, long, round_of};
    use crate::canvas::XY;

    fn trace(corners: super::Corners, straight: bool, b: XY) -> (Vec<XY>, Option<super::Curve>) {
        let (points, arcs) = Bend { straight, corners }.trace([0., 0.], b);
        (points, arcs.first().copied())
    }
    #[test]
    fn they_follow_one_another_as_in_kicad() {
        let round: Vec<_> = std::iter::successors(Some(Sharp45), |c| Some(c.next())).take(5).collect();
        assert_eq!(round, [Sharp45, Round45, Sharp90, Round90, Sharp45]);
    }
    #[test]
    fn right_angles_go_the_long_way_first() {
        assert_eq!([trace(Sharp90, true, [10., 4.]).0, trace(Sharp90, false, [10., 4.]).0], [[[10., 0.], [10., 4.]], [[0., 4.], [10., 4.]]]);
        assert_eq!([trace(Sharp90, true, [-4., 10.]).0, trace(Sharp90, false, [-4., 10.]).0], [[[0., 10.], [-4., 10.]], [[-4., 0.], [-4., 10.]]]);
        assert_eq!(trace(Round90, true, [0., 10.]), (vec![[0., 10.]], None));
    }
    #[test]
    fn a_rounded_corner_takes_up_its_shorter_side() {
        for corners in [Round45, Round90] {
            for to in [[10., 4.], [10., -4.], [-10., 4.], [4., 10.], [-4., -10.], [10., 9.], [7., 7.], [-9., 10.]] {
                for straight in [true, false] {
                    let sharp = Bend { straight, corners: if corners == Round45 { Sharp45 } else { Sharp90 } }.trace([0., 0.], to).0;
                    let (points, arc) = trace(corners, straight, to);
                    assert_eq!(points.last(), Some(&to));
                    let [knee, _] = sharp[..] else { assert_eq!((points, arc), (sharp, None)); continue };
                    let arc = arc.unwrap();
                    let (c, r, _, sweep) = round_of(arc).unwrap();
                    let turn = if corners == Round45 { 45. } else { 90. };
                    assert!((sweep.to_degrees().abs() - turn).abs() < 1e-3, "{to:?} {sweep}");
                    // It touches both sides, and the shorter one ends where the arc does.
                    for end in [arc[0], arc[2]] {
                        let (v, w) = ([end[0] - c[0], end[1] - c[1]], [knee[0] - end[0], knee[1] - end[1]]);
                        assert!((v[0] * w[0] + v[1] * w[1]).abs() < 1e-3 * r, "{to:?}");
                    }
                    assert!(arc[0] == [0., 0.] || arc[2] == to, "{to:?} {arc:?}");
                    let line: Vec<XY> = std::iter::once([0., 0.]).chain(points).collect();
                    assert!(line.windows(2).any(|w| w == [arc[0], arc[2]]));
                }
            }
        }
    }
    /// Control case: a round pad 0.195 mm from the arc, right outside the middle of a chord.
    #[test]
    fn wider_chords_cover_the_arc() {
        for turn in [1., -1.] {
            let on = |deg: f64, r: f64| { let a = deg.to_radians(); [r * a.cos(), turn * r * a.sin()] };
            let arc = [on(0., 2.), on(45., 2.), on(90., 2.)];
            assert!((long(arc) - std::f64::consts::PI).abs() < 1e-9);
            let (points, extra) = chords(arc);
            assert!(extra < 6e-4, "{extra}");
            let gap = |p: XY| points.windows(2).map(|w| {
                let (v, u) = ([w[1][0] - w[0][0], w[1][1] - w[0][1]], [p[0] - w[0][0], p[1] - w[0][1]]);
                let t = ((v[0] * u[0] + v[1] * u[1]) / (v[0] * v[0] + v[1] * v[1])).clamp(0., 1.);
                far(p, [w[0][0] + v[0] * t, w[0][1] + v[1] * t])
            }).fold(f64::MAX, f64::min) - 0.25 - (0.2 + extra) / 2.;
            for i in 0..=900 {
                let found = gap(on(i as f64 / 10., 2.545));
                assert!(found < 0.195 + 1e-9 && found > 0.195 - 1e-3, "{found}");
                let inside = gap(on(i as f64 / 10., 1.455));
                assert!(inside < 0.195 + 1e-9 && inside > 0.195 - 1e-3, "{inside}");
            }
        }
    }
    #[test]
    fn a_leg_keeps_its_arcs_and_forgets_those_taken_back() {
        let mut leg = Leg::new("F.Cu", vec![[0., 0.]]);
        let bend = Bend { straight: true, corners: Round90 };
        for to in [[10., 4.], [20., 8.]] {
            let (points, arcs) = bend.trace(*leg.points.last().unwrap(), to);
            leg.follow(Lead { points, arcs, ..Lead::default() });
        }
        leg.tidy();
        assert_eq!((leg.points.len(), leg.arcs.len()), (5, 2));
        assert!((leg.long() - (12. + 4. * std::f64::consts::PI)).abs() < 1e-5, "{}", leg.long());
        leg.points.pop();
        leg.follow(Lead { points: vec![[16., 5.], [16., 6.]], ..Lead::default() });
        leg.tidy();
        assert_eq!((leg.points.last(), leg.arcs.len()), (Some(&[16., 6.]), 1));
        assert_eq!(leg.mid([6., 0.], [10., 4.]), Some(leg.arcs[0][1]));
    }
}
