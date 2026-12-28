//! What becomes of an arc whose start, end, middle or centre is pulled: KiCad's three arc edit modes
//! (`point_editor_behavior.cpp`). It goes round the same way as before in all of them.
use super::corners::circle;
use crate::canvas::XY;
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

/// KiCad's `ARC_EDIT_MODE`, in the order in which they follow one another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArcEdit {
    /// `KEEP_CENTER_ADJUST_ANGLE_RADIUS`: an end takes the other one along to its distance from the centre.
    #[default]
    Center,
    /// `KEEP_CENTER_ENDS_ADJUST_ANGLE`: an end runs round the circle.
    Radius,
    /// `KEEP_ENDPOINTS_OR_START_DIRECTION`: the ends stay, or the way it runs at the other end does.
    Ends,
}

/// The least radius, a mil.
const LEAST: f64 = 0.0254;
/// KiCad's `DrawArcCenterMaxAngle`: beyond this an arc is as good as straight.
const FLAT: f64 = 50.;
/// Farther out than this KiCad has no centre.
const FAR: f64 = 2147.;

fn sub(a: XY, b: XY) -> XY {
    [a[0] - b[0], a[1] - b[1]]
}
fn plus(a: XY, b: XY, by: f64) -> XY {
    [a[0] + b[0] * by, a[1] + b[1] * by]
}
fn dot(a: XY, b: XY) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn long(a: XY) -> f64 {
    a[0].hypot(a[1])
}
fn exact(p: XY) -> XY {
    p.map(|v| (v * 1e6).round() / 1e6)
}
/// As far from `c` as `radius`, on the side of `p`.
fn out(c: XY, p: XY, radius: f64, or: XY) -> XY {
    let v = sub(p, c);
    let v = if long(v) < 1e-9 { sub(or, c) } else { v };
    exact(plus(c, v, radius / long(v).max(1e-12)))
}

/// The arc from `a` to `b` about `c`, one way round or the other.
fn about(c: XY, a: XY, b: XY, forward: bool) -> [XY; 3] {
    let angle = |p: XY| (p[1] - c[1]).atan2(p[0] - c[0]);
    let on = if forward { angle(b) - angle(a) } else { angle(a) - angle(b) }.rem_euclid(TAU);
    let on = if on < 1e-12 { TAU } else { on } / if forward { 2. } else { -2. };
    let ([x, y], (s, k)) = (sub(a, c), on.sin_cos());
    [a, exact([c[0] + x * k - y * s, c[1] + x * s + y * k]), b]
}

/// The centre, to the nanometre that KiCad keeps. `None` for three points in a line.
pub fn center([a, m, b]: [XY; 3]) -> Option<XY> {
    circle(a, m, b).map(|c| exact(c.0))
}

impl ArcEdit {
    pub fn next(self) -> Self {
        match self {
            Self::Center => Self::Radius,
            Self::Radius => Self::Ends,
            Self::Ends => Self::Center,
        }
    }
    pub fn said(self) -> &'static str {
        match self {
            Self::Center => "Arcs keep their centre, and an end or the middle changes the radius",
            Self::Radius => "Arcs keep their centre and radius, and an end changes the angle",
            Self::Ends => "Arcs keep their ends, or the direction at the other end",
        }
    }
    /// The arc with that point at `to`: the start, the middle, the end or the centre.
    pub fn moved(self, arc: [XY; 3], point: usize, to: XY) -> [XY; 3] {
        let [a, m, b] = arc;
        let Some((_, _, _, turn)) = circle(a, m, b) else {
            let mut new = arc;
            if let Some(p) = new.get_mut(point) {
                *p = to;
            }
            return new;
        };
        let (forward, c) = (turn > 0., center(arc).unwrap_or(a));
        // An arc that comes out where it was stays as it was: `about` would put its middle halfway.
        let about = |to: XY, from: XY, on: XY| if [to, from, on].map(exact) == [c, a, b].map(exact) { arc } else { about(to, from, on, forward) };
        let new = match (self, point) {
            (Self::Ends, 1) => self::middle(arc, to),
            (_, 1) => {
                let r = long(sub(to, c)).max(LEAST);
                let grows = ((r - long(sub(a, c))) * 1e6).round() != 0.;
                Some(if grows { about(c, out(c, a, r, a), out(c, b, r, b)) } else { arc })
            }
            (Self::Ends, 3) => slid(a, b, to).map(|c| about(c, a, b)),
            (_, 3) => Some(arc.map(|p| exact(plus(p, sub(to, c), 1.)))),
            (Self::Ends, _) => {
                let stays = if point == 0 { b } else { a };
                tangent(c, stays, to).map(|c| if point == 0 { about(c, to, b) } else { about(c, a, to) })
            }
            _ => {
                let (was, other) = if point == 0 { (a, b) } else { (b, a) };
                let r = if self == Self::Radius { long(sub(a, c)) } else { long(sub(if to == c { was } else { to }, c)).max(LEAST) };
                let held = out(c, to, r, was);
                let held = if self == Self::Radius && held == out(c, was, r, was) { was } else { held };
                let other = if self == Self::Radius { other } else { out(c, other, r, other) };
                Some(if point == 0 { about(c, held, other) } else { about(c, other, held) })
            }
        };
        new.filter(|n| center(*n).is_some_and(|c| c.iter().all(|v| v.abs() < FAR))).unwrap_or(arc)
    }
}

/// The middle at `to`, on the line it is on already and never across the chord.
fn middle([a, m, b]: [XY; 3], to: XY) -> Option<[XY; 3]> {
    let (half, chord) = (exact([(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.]), long(sub(b, a)));
    let v = sub(m, half);
    let way = v.map(|x| x / long(v).max(1e-12));
    Some([a, exact(plus(half, way, dot(sub(to, half), way).max(chord / 100.))), b])
}
/// The centre between two ends that stay: straight across or up and down from `to`, whichever is nearer.
fn slid(a: XY, b: XY, to: XY) -> Option<XY> {
    let (half, d) = (exact([(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.]), sub(b, a));
    let way = [-d[1], d[0]];
    let at = |i: usize| (way[i].abs() > 1e-9).then(|| exact(plus(half, way, (to[i] - half[i]) / way[i])));
    let far = |p: XY| long(sub(p, to));
    match (at(1), at(0)) {
        (Some(p), Some(q)) => Some(if far(q) + 2e-6 < far(p) { q } else { p }),
        (p, q) => p.or(q),
    }
}
/// The centre of the circle through `to` that runs through `stays` the same way as the one about `c`.
fn tangent(c: XY, stays: XY, to: XY) -> Option<XY> {
    let (u, w) = (sub(stays, c), sub(to, stays));
    let u = u.map(|x| x / long(u).max(1e-12));
    let (rise, run) = (dot(w, u), dot(w, [-u[1], u[0]]));
    // Nearly straight it stays as it was.
    (rise != 0. && run.abs() <= FLAT * rise.abs()).then(|| exact(plus(stays, u, dot(w, w) / (2. * rise))))
}

#[cfg(test)]
mod tests {
    use super::*;
    const ARC: [XY; 3] = [[100., 100.], [105., 95.], [110., 100.]];

    #[test]
    fn a_point_that_comes_out_where_it_was_leaves_the_arc_alone() {
        use ArcEdit::*;
        // Its middle point is not halfway.
        let arc = [[0., 0.], [0.1, 0.1], [10., 0.]];
        assert_eq!(center(arc), Some([5., -4.9]));
        for (mode, point, to) in [
            (Ends, 3, [6., -4.9]),
            (Ends, 3, [5., -4.9]),
            (Ends, 1, [0.1, 0.1]),
            // Straight out from the centre.
            (Radius, 0, [-5., 4.9]),
            (Radius, 2, [15., 4.9]),
            (Center, 1, [10., 0.]),
            (Radius, 1, [10., 0.]),
        ] {
            assert_eq!(mode.moved(arc, point, to), arc, "{mode:?} {point} {to:?}");
        }
        for mode in [Center, Radius, Ends] {
            for (point, at) in [(0, arc[0]), (2, arc[2]), (3, [5., -4.9])] {
                assert_eq!(mode.moved(arc, point, at), arc, "{mode:?} {point}");
            }
        }
        // A nanometre is a change.
        assert_ne!(Ends.moved(arc, 2, [10.000001, 0.]), arc);
        assert_ne!(Ends.moved(arc, 3, [5., -4.900001]), arc);
    }
    /// What pcbnew 17.4 made of this arc, dragged in its window.
    #[test]
    fn a_pulled_point_does_what_it_does_in_kicad() {
        use ArcEdit::*;
        #[rustfmt::skip]
        let cases = [
            (Center, 2, [113., 97.], [[96.455996, 100.], [103.475538, 91.593097], [113., 97.]]),
            (Center, 2, [108., 106.], [[98.291796, 100.], [108.526712, 94.293661], [108., 106.]]),
            (Center, 0, [97., 104.], [[97., 104.], [102.945027, 91.294996], [113.944272, 100.]]),
            // KiCad's middle goes by where the pointer was a step before.
            (Center, 1, [106.5, 92.5], [[97.351471, 100.], [105., 92.351471], [112.648529, 100.]]),
            (Center, 3, [107., 97.], [[102., 97.], [107., 92.], [112., 97.]]),
            (Radius, 2, [113., 97.], [[100., 100.], [104.107876, 95.080232], [109.681646, 98.244383]]),
            (Radius, 2, [108., 106.], [[100., 100.], [107.628656, 95.746746], [107.236068, 104.472136]]),
            (Radius, 0, [97., 104.], [[100.527864, 102.236068], [103.851235, 95.133755], [110., 100.]]),
            (Radius, 1, [106.5, 92.5], [[97.351471, 100.], [105., 92.351471], [112.648529, 100.]]),
            (Radius, 3, [103., 104.], [[98., 104.], [103., 99.], [108., 104.]]),
            (Ends, 2, [113., 97.], [[100., 100.], [105.306731, 93.329169], [113., 97.]]),
            (Ends, 2, [108., 106.], [[100., 100.], [110., 95.], [108., 106.]]),
            (Ends, 0, [97., 104.], [[97., 104.], [100.792081, 93.199265], [110., 100.]]),
            // Across the line it runs along at the other end it goes the long way round.
            (Ends, 2, [98., 95.], [[100., 100.], [86.018544, 102.692582], [98., 95.]]),
            (Ends, 0, [112., 96.], [[112., 96.], [119.472136, 102.236068], [110., 100.]]),
            (Ends, 1, [106.5, 92.5], [[100., 100.], [105., 92.5], [110., 100.]]),
            (Ends, 1, [104., 103.], [[100., 100.], [105., 99.9], [110., 100.]]),
            (Ends, 3, [107., 97.], [[100., 100.], [105., 91.169048], [110., 100.]]),
            (Ends, 3, [103., 104.], [[100., 100.], [105., 97.596876], [110., 100.]]),
        ];
        for (mode, point, to, is) in cases {
            let near = |a: [XY; 3], b: [XY; 3]| a.iter().zip(&b).all(|(p, q)| long(sub(*p, *q)) < 2.5e-6);
            let new = mode.moved(ARC, point, to);
            assert!(near(new, is), "{mode:?} {point} {to:?}: {new:?}, not {is:?}");
            // The other way round, and with Y up as in a symbol, it is the same.
            let back = |[a, m, b]: [XY; 3]| [b, m, a];
            let new = mode.moved(back(ARC), [2, 1, 0, 3][point], to);
            assert!(near(back(new), is), "backwards {mode:?} {point} {to:?}: {new:?}");
            let up = |v: [XY; 3]| v.map(|[x, y]| [x, -y]);
            let new = mode.moved(up(ARC), point, [to[0], -to[1]]);
            assert!(near(up(new), is), "upwards {mode:?} {point} {to:?}: {new:?}");
        }
    }
    #[test]
    fn a_slanted_chord_takes_the_nearer_line() {
        // The chord goes up at 45 degrees, and the centre lies on x + y = 10.
        let arc = [[0., 0.], [0., 10.], [10., 10.]];
        assert_eq!(center(arc), Some([5., 5.]));
        for (to, c) in [([4., 9.], [1., 9.]), ([9., 4.], [6., 4.]), ([6., 4.], [6., 4.])] {
            let new = center(ArcEdit::Ends.moved(arc, 3, to)).unwrap();
            assert!(long(sub(new, c)) < 3e-6, "{to:?}: {new:?}");
        }
    }
    #[test]
    fn what_makes_no_arc_leaves_it() {
        // The way it runs already, to the end that stays, and farther than a board goes.
        for to in [[100., 80.], [100., 100.], [100.1, 90.]] {
            assert_eq!(ArcEdit::Ends.moved(ARC, 2, to), ARC, "{to:?}");
        }
        for mode in [ArcEdit::Center, ArcEdit::Radius] {
            let new = mode.moved(ARC, 1, [105., 100.]);
            assert!((new[2][0] - new[0][0] - 2. * LEAST).abs() < 1e-6, "{new:?}");
        }
        // An end put on the centre says no radius.
        assert_eq!(ArcEdit::Center.moved(ARC, 2, [105., 100.]), ARC);
        // Three points in a line are no arc: each of them goes where it is put.
        assert_eq!(ArcEdit::Ends.moved([[0., 0.], [1., 0.], [2., 0.]], 1, [1., 1.]), [[0., 0.], [1., 1.], [2., 0.]]);
    }
    #[test]
    fn they_follow_one_another_as_in_kicad() {
        let all: Vec<_> = std::iter::successors(Some(ArcEdit::default()), |m| Some(m.next())).take(4).collect();
        assert_eq!(all, [ArcEdit::Center, ArcEdit::Radius, ArcEdit::Ends, ArcEdit::Center]);
    }
}
