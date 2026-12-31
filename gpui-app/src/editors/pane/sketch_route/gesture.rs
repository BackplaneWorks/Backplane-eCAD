//! What a hand drawn line picks, and the guide it becomes.
use crate::canvas::XY;
use i_overlay::{core::fill_rule::FillRule, float::simplify::SimplifyShape};

/// A missing connection as the pointer finds it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Ratline {
    pub at: [XY; 2],
    /// How far from each end the pointer still touches what is there.
    pub reach: [f64; 2],
    /// The area of what is at each end.
    pub size: [f64; 2],
}

fn away(a: XY, b: XY) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
/// The point of a line nearest to `p`.
fn nearest(p: XY, [a, b]: [XY; 2]) -> XY {
    let d = [b[0] - a[0], b[1] - a[1]];
    let long = d[0] * d[0] + d[1] * d[1];
    let t = if long > 0. { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / long).clamp(0., 1.) } else { 0. };
    [a[0] + t * d[0], a[1] + t * d[1]]
}
/// Where two lines cross.
fn crossing([a, b]: [XY; 2], [c, d]: [XY; 2]) -> Option<XY> {
    let (u, v) = ([b[0] - a[0], b[1] - a[1]], [d[0] - c[0], d[1] - c[1]]);
    let by = u[0] * v[1] - u[1] * v[0];
    let w = [c[0] - a[0], c[1] - a[1]];
    if by.abs() < 1e-12 {
        // Side by side, or a point: they meet where an end of one lies on the other.
        let on = |p: XY, l: [XY; 2]| away(nearest(p, l), p) < 1e-6;
        return [(a, [c, d]), (c, [a, b]), (d, [a, b])].into_iter().find(|(p, l)| on(*p, *l)).map(|f| f.0);
    }
    let (s, t) = ((w[0] * v[1] - w[1] * v[0]) / by, (w[0] * u[1] - w[1] * u[0]) / by);
    ((0. ..=1.).contains(&s) && (0. ..=1.).contains(&t)).then(|| [a[0] + s * u[0], a[1] + s * u[1]])
}
/// The connections this piece of a stroke picks, in the order it meets them.
pub(super) fn sweep<'a>(piece: [XY; 2], lines: impl Iterator<Item = &'a Ratline>, brush: f64) -> Vec<usize> {
    let mut hits: Vec<(f64, usize)> = lines
        .enumerate()
        .filter_map(|(i, l)| {
            let ends = [0, 1].into_iter().map(|k| nearest(l.at[k], piece)).enumerate().filter(|(k, p)| away(*p, l.at[*k]) <= brush + l.reach[*k]).map(|e| e.1);
            Some((ends.chain(crossing(piece, l.at)).map(|p| away(p, piece[0])).reduce(f64::min)?, i))
        })
        .collect();
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    hits.into_iter().map(|h| h.1).collect()
}
/// The same line with only the points that matter, none of it further off than `within`.
pub(super) fn simplify(points: &[XY], within: f64) -> Vec<XY> {
    let mut all = points.to_vec();
    all.dedup();
    if all.len() < 3 || within <= 0. {
        return all;
    }
    let mut keep = vec![false; all.len()];
    (keep[0], keep[all.len() - 1]) = (true, true);
    let mut spans = vec![(0, all.len() - 1)];
    while let Some((first, last)) = spans.pop() {
        let off = |i: usize| away(nearest(all[i], [all[first], all[last]]), all[i]);
        let Some(far) = (first + 1..last).filter(|&i| off(i) > within).max_by(|&a, &b| off(a).total_cmp(&off(b)).then(b.cmp(&a))) else { continue };
        keep[far] = true;
        spans.extend([(first, far), (far, last)]);
    }
    all.into_iter().zip(keep).filter(|p| p.1).map(|p| p.0).collect()
}
/// Half of what tracks take side by side: neighbours keep the larger of their two clearances apart, and the bundle
/// half of the largest from what is beside it.
pub(super) fn ribbon_half_width(widths: &[f64], clearances: &[f64]) -> f64 {
    if widths.len() != clearances.len() {
        return 0.;
    }
    let between: f64 = clearances.windows(2).map(|c| c[0].max(c[1])).sum();
    (widths.iter().sum::<f64>() + between + clearances.iter().copied().fold(0., f64::max)) / 2.
}
/// What a round pen covers along these points, without overlaps: a clear colour would be darker there.
pub(super) fn band(line: &[XY], half: f64) -> Vec<Vec<XY>> {
    let shapes = pen(line, half).simplify_shape(FillRule::NonZero);
    shapes.into_iter().map(|mut contours| {
        // A hole is joined to the outline by a line there and back.
        let mut out = contours.remove(0);
        let first = out[0];
        for hole in contours {
            out.extend([first, hole[0]]);
            out.extend(hole.iter().skip(1).copied());
            out.push(hole[0]);
        }
        out
    }).collect()
}
fn pen(line: &[XY], half: f64) -> Vec<XY> {
    let mut line = line.to_vec();
    line.dedup();
    let Some(last) = line.len().checked_sub(1).filter(|n| *n > 0) else { return vec![] };
    let back: Vec<XY> = line[1..last].iter().rev().copied().collect();
    let round: Vec<XY> = line.iter().copied().chain(back).collect();
    let n = round.len();
    let turn = |a: XY, b: XY| (b[1] - a[1]).atan2(b[0] - a[0]);
    let mut out = vec![];
    // Once there on its left side and back on the other.
    for i in 0..n {
        let (before, at, next) = (round[(i + n - 1) % n], round[i], round[(i + 1) % n]);
        let (from, to) = (turn(before, at), turn(at, next));
        let mut by = to - from;
        while by <= -std::f64::consts::PI + 1e-9 {
            by += std::f64::consts::TAU;
        }
        while by > std::f64::consts::PI + 1e-9 {
            by -= std::f64::consts::TAU;
        }
        let beside = |angle: f64| [at[0] + half * angle.sin(), at[1] - half * angle.cos()];
        if by >= 0. {
            let steps = (by / 0.3).ceil().max(1.) as usize;
            out.extend((0..=steps).map(|k| beside(from + by * k as f64 / steps as f64)));
        } else {
            // On the inside of a corner by way of the corner itself.
            out.extend([beside(from), at, beside(to)]);
        }
    }
    out
}
