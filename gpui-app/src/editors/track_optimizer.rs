//! A track from one joint to the next made simpler, as KiCad's `PNS::OPTIMIZER` does it for Optimize Selected
//! Track(s): fewer corners, better ways out of its pads, and short ones laid straight to their end.
use super::track_corners::Corners;
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_4, SQRT_2};

/// A place in whole nanometres.
pub type P = [i64; 2];

/// What holds an end of the track, by the shape its ways out go by.
#[derive(Clone, Debug, PartialEq)]
pub enum Hold {
    /// A via, or a pad whose copper is beside its place: the way out of it stays.
    Fixed,
    /// A round pad, by its radius.
    Round(i64),
    /// Width and height of an upright one.
    Rect([i64; 2]),
    /// Any other, by its corners.
    Outline(Vec<P>),
}
/// Whether a track through these places is clear of what is around it.
pub type Clear<'a> = &'a mut dyn FnMut(&[P]) -> Result<bool, String>;

#[derive(Clone, Copy, PartialEq)]
enum Turn {
    Straight,
    Obtuse,
    Right,
    Acute,
    Back,
    None,
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
fn long(a: P, b: P) -> i64 {
    let [x, y] = sub(a, b);
    (x as f64).hypot(y as f64).round() as i64
}
fn length(line: &[P]) -> i64 {
    line.windows(2).map(|w| long(w[0], w[1])).sum()
}
fn cross(a: P, b: P) -> i128 {
    i128::from(a[0]) * i128::from(b[1]) - i128::from(a[1]) * i128::from(b[0])
}
/// The nearest of the eight directions, clockwise from the top.
fn way(a: P, b: P) -> Option<i64> {
    let [x, y] = sub(b, a);
    (a != b).then(|| ((x as f64).atan2(-y as f64) / FRAC_PI_4).round().rem_euclid(8.) as i64)
}
fn turn(a: [P; 2], b: [P; 2]) -> Turn {
    let (Some(a), Some(b)) = (way(a[0], a[1]), way(b[0], b[1])) else { return Turn::None };
    match (a - b).abs() {
        0 => Turn::Straight,
        1 | 7 => Turn::Obtuse,
        2 | 6 => Turn::Right,
        4 => Turn::Back,
        _ => Turn::Acute,
    }
}
fn turns(line: &[P]) -> impl Iterator<Item = Turn> + '_ {
    line.windows(3).map(|w| turn([w[0], w[1]], [w[1], w[2]]))
}
/// `COST_ESTIMATOR::CornerCost`.
fn cost(line: &[P]) -> u32 {
    let one = |t| match t {
        Turn::Obtuse => 10,
        Turn::Straight => 5,
        Turn::Acute => 50,
        Turn::Right => 30,
        Turn::Back => 60,
        Turn::None => 100,
    };
    turns(line).map(one).sum()
}
fn push(line: &mut Vec<P>, p: P) {
    if line.last() != Some(&p) {
        line.push(p);
    }
}
/// `DIRECTION_45::BuildInitialTrace`. None for a way with a rounded corner.
fn trace(a: P, b: P, diagonal: bool, corners: Corners) -> Option<Vec<P>> {
    let [dx, dy] = sub(b, a);
    let (w, h) = (dx.abs(), dy.abs());
    let right = matches!(corners, Corners::Sharp90 | Corners::Round90);
    let mut out = vec![a];
    if w != 0 && h != 0 && (right || w != h) {
        if matches!(corners, Corners::Round45 | Corners::Round90) {
            return None;
        }
        let knee = if right {
            if diagonal == (h >= w) { [b[0], a[1]] } else { [a[0], b[1]] }
        } else {
            let m = w.min(h);
            let slope = [m * dx.signum(), m * dy.signum()];
            if diagonal { [a[0] + slope[0], a[1] + slope[1]] } else { sub(b, slope) }
        };
        push(&mut out, knee);
    }
    push(&mut out, b);
    Some(out)
}
/// `SHAPE_LINE_CHAIN::Simplify2`: without places that are there twice or that lie on the line between others.
fn simplified(line: &[P]) -> Vec<P> {
    let mut all = vec![];
    line.iter().for_each(|p| push(&mut all, *p));
    if line.len() < 4 {
        return if all.len() < 2 { line.to_vec() } else { all };
    }
    let on = |a: P, b: P, p: P| {
        let [x, y] = sub(b, a);
        let l = (x as f64).powi(2) + (y as f64).powi(2);
        // Up to one whole nanometre beside it, rounded down.
        l == 0. || (cross(sub(b, a), sub(p, a)) as f64).powi(2) / l < 3.5
    };
    let (mut out, mut i) = (vec![], 0);
    while i + 2 < all.len() {
        out.push(all[i]);
        while i + 2 < all.len() && on(*out.last().unwrap_or(&all[i]), all[i + 2], all[i + 1]) {
            i += 1;
        }
        i += 1;
    }
    out.extend(all.get(i..).unwrap_or_default());
    out
}

/// Fewer and blunter corners: any stretch gives way to the shortest way between its ends if that costs less.
fn merge(line: &mut Vec<P>, corners: Corners, clear: Clear) -> Result<(), String> {
    let mut step = line.len() as i64 - 2;
    *line = simplified(line);
    if line.len() < 3 {
        return Ok(());
    }
    loop {
        step = step.min(line.len() as i64 - 3);
        if step < 1 {
            return Ok(());
        }
        match merged(line, step as usize, corners, clear)? {
            Some(new) => *line = new,
            None => step -= 1,
        }
    }
}
fn merged(line: &[P], step: usize, corners: Corners, clear: Clear) -> Result<Option<Vec<P>>, String> {
    let now = cost(line);
    for n in 0..line.len() - 1 - step {
        let far = n + step + 1;
        let mut found = vec![];
        for diagonal in [false, true] {
            let Some(bypass) = trace(line[n], line[far], diagonal, corners) else { continue };
            // The far end is there twice, which decides as in KiCad whether it is simplified.
            let new = simplified(&[&line[..n], &bypass, &line[far..]].concat());
            let price = cost(&new);
            if price < now {
                found.push((price, !diagonal, bypass, new));
            }
        }
        // The cheaper one that is clear, and of two alike the one that begins with the slope.
        found.sort_by_key(|f| (f.0, f.1));
        for (_, _, bypass, new) in found {
            if clear(&bypass)? {
                return Ok(Some(new));
            }
        }
    }
    Ok(None)
}

/// Where two lines through these places meet.
fn meet([a, b]: [P; 2], [c, d]: [P; 2]) -> Option<P> {
    let (u, v) = (sub(b, a), sub(d, c));
    let by = cross(u, v);
    let t = cross(sub(c, a), v) as f64 / by as f64;
    (by != 0).then(|| [0, 1].map(|k| a[k] + (u[k] as f64 * t).round() as i64))
}
/// Two stretches that would meet at a blunt corner are led on until they do.
fn blunt(line: &mut Vec<P>, clear: Clear) -> Result<(), String> {
    let mut step = line.len() as i64 - 3;
    loop {
        step = step.min(line.len() as i64 - 3);
        if step < 2 {
            return Ok(());
        }
        let by = step as usize;
        let mut found = false;
        for n in 0..line.len() - 1 - by {
            let (s, e) = ([line[n], line[n + 1]], [line[n + by], line[n + by + 1]]);
            if turn(s, e) != Turn::Obtuse {
                continue;
            }
            let Some(p) = meet(s, e) else { continue };
            if turn([s[0], p], [p, e[1]]) == Turn::Obtuse && clear(&[s[0], p, e[1]])? {
                line.splice(n + 1..=n + by, [p]);
                found = true;
                break;
            }
        }
        if !found {
            step -= 1;
        }
    }
}
fn drop_straight(line: &mut Vec<P>) {
    let mut i = 0;
    while i + 2 < line.len() {
        let [a, b, c] = [line[i], line[i + 1], line[i + 2]];
        if a != b && b != c && cross(sub(b, a), sub(c, a)).abs() <= 1 {
            line.remove(i + 1);
        }
        i += 1;
    }
}

/// How a track can leave a pad from its middle, in KiCad's order: of ways that are as good the first is taken.
fn ways_out(hold: &Hold, c: P, width: i64) -> Vec<Vec<P>> {
    let to = |by: P| [c[0] + by[0], c[1] + by[1]];
    let around = |far: f64| (0..8).map(move |k| {
        let (s, c) = (f64::from(k) * FRAC_PI_4).sin_cos();
        [(far * c).round() as i64, (far * s).round() as i64]
    });
    match hold {
        Hold::Fixed => vec![],
        Hold::Round(r) => around((*r as f64 * SQRT_2).trunc()).map(|v| vec![c, to(v)]).collect(),
        Hold::Rect([w, h]) => {
            let (x, y) = (w / 2 + width, h / 2 + width);
            let mut out: Vec<Vec<P>> = [[x, 0], [-x, 0], [0, y], [0, -y]].map(|v| vec![c, to(v)]).into();
            // Along the longer way first, then off its end at a slope.
            let by = if w >= h { [(w - h) / 2, 0] } else { [0, (h - w) / 2] };
            let l = width + w.min(h) / 2;
            let slopes = if w >= h { [(1, [l, l]), (1, [l, -l]), (-1, [-l, l]), (-1, [-l, -l])] } else { [(1, [l, l]), (-1, [l, -l]), (1, [-l, l]), (-1, [-l, -l])] };
            // KiCad finds none of these out of a square: its middle is there twice, which counts as a bad corner.
            for (side, v) in slopes.into_iter().filter(|_| by != [0, 0]) {
                let on = [side * by[0], side * by[1]];
                out.push(vec![c, to(on), to([on[0] + v[0], on[1] + v[1]])]);
            }
            out
        }
        Hold::Outline(points) => {
            let size = [0, 1].map(|k| points.iter().map(|p| p[k]).max().unwrap_or(0) - points.iter().map(|p| p[k]).min().unwrap_or(0));
            // No farther than this, so that a square with small round corners has no way out across them.
            let far = size[0].max(size[1]) / 2 + 5;
            around(far as f64).filter_map(|v| {
                let hits = (0..points.len()).filter_map(|i| {
                    let (a, b) = (points[i], points[(i + 1) % points.len()]);
                    let (u, off) = (sub(b, a), sub(a, c));
                    let by = cross(v, u) as f64;
                    let (t, s) = (cross(off, u) as f64 / by, cross(off, v) as f64 / by);
                    (by != 0. && (0. ..=1.).contains(&t) && (0. ..=1.).contains(&s)).then_some(t)
                });
                let t = hits.min_by(f64::total_cmp).filter(|t| *t > 0.)?;
                Some(vec![c, to(v.map(|v| (v as f64 * t).round() as i64))])
            }).collect()
        }
    }
}
/// A better way out of the pad at one end, and at which place of the line it joins that.
fn leave(line: &mut Vec<P>, width: i64, hold: &Hold, at_end: bool, most: usize, clear: Clear) -> Result<Option<usize>, String> {
    let from: Vec<P> = if at_end { line.iter().rev().copied().collect() } else { line.clone() };
    let fits = |t| matches!(t, Turn::Straight | Turn::Obtuse);
    let whole = length(&from);
    let mut found = vec![];
    for p in 1..=most.min(3).min(from.len() - 1) {
        for out in ways_out(hold, from[0], width) {
            let ([.., a, b], far) = (&out[..], length(&out)) else { continue };
            if far > whole {
                continue;
            }
            for diagonal in [true, false] {
                let on = trace(*b, from[p], diagonal, Corners::Sharp45).unwrap_or_default();
                if on.len() < 2 || !fits(turn([*a, *b], [on[0], on[1]])) {
                    continue;
                }
                let mut new = out.clone();
                on.iter().chain(&from[p + 1..]).for_each(|q| push(&mut new, *q));
                if turns(&new).all(fits) {
                    if at_end {
                        new.reverse();
                    }
                    found.push((p, far, simplified(&new)));
                }
            }
        }
    }
    let (mut least, mut farthest, mut best) = (cost(line), 0, None);
    for (p, far, new) in found {
        let price = cost(&new);
        if (price < least || price == least && far > farthest) && clear(&new)? {
            // Of two as good the one that stays longer on the pad.
            (least, farthest, best) = (price, farthest.max(far), Some((p, new)));
        }
    }
    let Some((p, new)) = best else { return Ok(None) };
    *line = new;
    Ok(Some(p))
}

/// The track as KiCad would leave it, or nothing where it is as simple as it gets or not clear of something.
/// `corners` is how tracks are drawn; a rounded corner is not made here.
pub fn optimized(line: &[P], width: i64, corners: Corners, holds: [Option<Hold>; 2], clear: Clear) -> Result<Option<Vec<P>>, String> {
    if line.len() < 2 {
        return Ok(None);
    }
    // The same stretches are asked for again after every change.
    let mut known: HashMap<Vec<P>, bool> = HashMap::new();
    let mut clear = |way: &[P]| {
        if let Some(yes) = known.get(way) {
            return Ok(*yes);
        }
        let yes = clear(way)?;
        known.insert(way.to_vec(), yes);
        Ok::<bool, String>(yes)
    };
    let mut new = line.to_vec();
    merge(&mut new, corners, &mut clear)?;
    blunt(&mut new, &mut clear)?;
    drop_straight(&mut new);
    if new.len() > 2 {
        let first = match &holds[0] {
            Some(hold) => leave(&mut new, width, hold, false, 3, &mut clear)?,
            None => None,
        };
        if let Some(hold) = &holds[1] {
            let most = (new.len() - 1).saturating_sub(first.unwrap_or(0));
            leave(&mut new, width, hold, true, most, &mut clear)?;
        }
        new = simplified(&new);
    }
    if new.len() > 2 && holds.iter().all(Option::is_some) && length(&new) < width * 10 {
        for diagonal in [false, true] {
            if let Some(way) = trace(new[0], new[new.len() - 1], diagonal, corners) && clear(&way)? {
                new = way;
                break;
            }
        }
    }
    // One that is only split where it goes straight on is left as it is.
    let bends = |line: &[P]| {
        let mut out = simplified(line);
        if let [a, b, c] = out[..] && cross(sub(b, a), sub(c, a)).abs() <= 1 {
            out.remove(1);
        }
        out
    };
    let same = bends(&new) == bends(line);
    Ok(if !same && clear(&new)? { Some(new) } else { None })
}

#[cfg(test)]
#[path = "track_optimizer_tests.rs"]
mod tests;
