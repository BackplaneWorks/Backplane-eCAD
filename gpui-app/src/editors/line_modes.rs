//! KiCad's line modes: at what angles lines, wires and outlines may run while they are drawn, one for schematics and
//! one for boards. On a sheet they also say whether a wire that is dragged bends or slants.
use super::tools::{elbow45, elbow90};
use crate::canvas::XY;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lines {
    #[default]
    Free,
    /// Across, or up and down.
    Right,
    /// Those and the diagonals.
    Eighth,
}

fn less(a: XY, b: XY) -> XY {
    [a[0] - b[0], a[1] - b[1]]
}
fn plus(a: XY, b: XY) -> XY {
    // To the nanometre, which is what a file holds.
    [0, 1].map(|i| ((a[i] + b[i]) * 1e6).round() / 1e6)
}
/// `GetVectorSnapped45`
fn eighth([x, y]: XY) -> XY {
    if x.abs() > 2. * y.abs() {
        [x, 0.]
    } else if y.abs() > 2. * x.abs() {
        [0., y]
    } else if x.abs() > y.abs() {
        [x, x.abs().copysign(y)]
    } else {
        [y.abs().copysign(x), y]
    }
}

impl Lines {
    /// The one after it, which goes another way round in KiCad's two editors.
    pub fn next(self, sheet: bool) -> Self {
        match (self, sheet) {
            (Self::Free, true) | (Self::Eighth, false) => Self::Right,
            (Self::Right, true) | (Self::Free, false) => Self::Eighth,
            _ => Self::Free,
        }
    }
    pub fn said(self) -> &'static str {
        match self {
            Self::Free => "Lines run at any angle",
            Self::Right => "Lines run across, or up and down",
            Self::Eighth => "Lines run across, up and down, or at 45°",
        }
    }
    /// Where one straight line from `a` ends that is drawn towards `b`.
    pub fn end(self, a: XY, b: XY) -> XY {
        let v = less(b, a);
        match self {
            Self::Free => b,
            Self::Right => plus(a, if v[0].abs() >= v[1].abs() { [v[0], 0.] } else { [0., v[1]] }),
            Self::Eighth => plus(a, eighth(v)),
        }
    }
    /// What a wire goes through after `a` to reach `b`, both ways of which are taken in turn by `/`.
    pub fn wire(self, a: XY, b: XY, straight_first: bool) -> Vec<XY> {
        match self {
            Self::Free if a == b => vec![],
            Self::Free => vec![b],
            Self::Right => elbow90(a, b, straight_first),
            Self::Eighth => elbow45(a, b, straight_first),
        }
    }
    /// What an outline goes through after these points to reach `to`: `build45DegLeader` and `build90DegLeader`.
    pub fn outline(self, points: &[XY], to: XY) -> Vec<XY> {
        let Some(&last) = points.last() else { return vec![to] };
        let v = less(to, last);
        match self {
            _ if v == [0.; 2] => vec![],
            Self::Free => vec![to],
            Self::Right => elbow90(last, to, true),
            Self::Eighth => {
                let Some(before) = points.len().checked_sub(2).map(|i| points[i]) else { return vec![self.end(last, to)] };
                let was = eighth(less(last, before));
                let degrees = |v: XY| v[1].atan2(v[0]).to_degrees();
                let turn = ((degrees(v) - degrees(was) + 180.).rem_euclid(360.) - 180.).abs();
                let slanted = was[0] != 0. && was[1] != 0.;
                elbow45(last, to, (turn < 45. || turn > 90. && turn < 135.) != slanted)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Lines::*;
    #[test]
    fn they_follow_one_another_as_in_kicad() {
        let round = |from: super::Lines, sheet| std::iter::successors(Some(from), move |l| Some(l.next(sheet))).take(4).collect::<Vec<_>>();
        assert_eq!(round(Free, true), [Free, Right, Eighth, Free]);
        assert_eq!(round(Free, false), [Free, Eighth, Right, Free]);
    }
    #[test]
    fn a_line_goes_the_nearest_way_there_is() {
        for (to, right, eighth) in [
            ([10., 3.], [10., 0.], [10., 0.]),
            ([10., -6.], [10., 0.], [10., -10.]),
            ([-6., 10.], [0., 10.], [-10., 10.]),
            ([1., -10.], [0., -10.], [0., -10.]),
            ([5., 5.], [5., 0.], [5., 5.]),
        ] {
            assert_eq!([Free, Right, Eighth].map(|l| l.end([1., 1.], [to[0] + 1., to[1] + 1.])), [to, right, eighth].map(|p: [f64; 2]| [p[0] + 1., p[1] + 1.]));
        }
    }
    #[test]
    fn wires_take_either_way() {
        let of = |l: super::Lines, first| l.wire([0., 0.], [10., 4.], first);
        assert_eq!([of(Free, true), of(Free, false)], [[[10., 4.]], [[10., 4.]]]);
        assert_eq!([of(Right, true), of(Right, false)], [[[10., 0.], [10., 4.]], [[0., 4.], [10., 4.]]]);
        assert_eq!([of(Eighth, true), of(Eighth, false)], [[[6., 0.], [10., 4.]], [[4., 4.], [10., 4.]]]);
        assert!([Free, Right, Eighth].iter().all(|l| l.wire([1., 1.], [1., 1.], true).is_empty()));
    }
    /// By `build45DegLeader`: `bendEnd` sets off straight.
    #[test]
    fn outlines_go_on_as_they_came() {
        assert_eq!(Eighth.outline(&[[0., 0.]], [10., 6.]), [[10., 10.]]);
        assert_eq!(Right.outline(&[[0., 0.]], [10., 4.]), [[10., 0.], [10., 4.]]);
        assert_eq!(Free.outline(&[[0., 0.], [5., 0.]], [10., 4.]), [[10., 4.]]);
        // On to the right, back, and after a slanted one.
        assert_eq!(Eighth.outline(&[[-5., 0.], [0., 0.]], [10., 4.]), [[6., 0.], [10., 4.]]);
        assert_eq!(Eighth.outline(&[[-5., 0.], [0., 0.]], [-10., 4.]), [[-4., 4.], [-10., 4.]]);
        assert_eq!(Eighth.outline(&[[-5., -5.], [0., 0.]], [10., 4.]), [[4., 4.], [10., 4.]]);
        assert!(Eighth.outline(&[[-5., 0.], [0., 0.]], [0., 0.]).is_empty());
    }
}
