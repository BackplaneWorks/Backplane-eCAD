//! Which copper a differential pair takes up or ends on, by the rules of KiCad's `DIFF_PAIR_PLACER::FindDpPrimitivePair`:
//! two loose ends of the same sort, or else a place on a straight track and the nearest one on the track beside it.
//! In whole nanometres, as there: whether two tracks are parallel is up to the last one.
use super::routing::{Joining, Picked, Run, whole_middle};
use super::*;
use crate::editors::pair::partner;
use std::collections::{HashMap, HashSet};

type At = [i64; 2];

fn nm(p: XY) -> At {
    p.map(|v| (v * 1e6).round() as i64)
}
fn sub(a: At, b: At) -> [i128; 2] {
    [i128::from(a[0] - b[0]), i128::from(a[1] - b[1])]
}
fn dot(a: [i128; 2], b: [i128; 2]) -> i128 {
    a[0] * b[0] + a[1] * b[1]
}
fn square(a: At, b: At) -> i128 {
    let d = sub(a, b);
    dot(d, d)
}
/// `rescale`: `a * b / c`, to the nearest whole number.
fn scaled(a: i128, b: i128, c: i128) -> i128 {
    let v = a * b;
    if v < 0 { -((-v + c / 2) / c) } else { (v + c / 2) / c }
}

struct Track {
    ends: [At; 2],
    mid: Option<XY>,
    width: i64,
    layer: i32,
    bare: (bool, Option<f64>),
    locked: bool,
    uuid: (u64, u64),
}
impl Track {
    /// `SEG::LineProject`, or on the track itself `SEG::NearestPoint`.
    fn along(&self, p: At, within: bool) -> At {
        let [a, b] = self.ends;
        let (d, long) = (sub(b, a), square(a, b));
        if long == 0 {
            return a;
        }
        let t = dot(d, sub(p, a));
        let t = if within { t.clamp(0, long) } else { t };
        [0, 1].map(|k| a[k] + scaled(t, d[k], long) as i64)
    }
    /// The middle of the circle that an arc is on.
    fn round(&self) -> Option<At> {
        let whole = |p: At| p.map(|v| v as f64);
        whole_middle(whole(self.ends[0]), whole(nm(self.mid?)), whole(self.ends[1])).map(|c| c.map(|v| v as i64))
    }
    /// The ends, and those between the chords of an arc: `SHAPE_ARC::ConvertToPolyline` for its outer edge, to a micrometre.
    fn points(&self) -> Vec<At> {
        let [a, b] = self.ends;
        let (Some(mid), Some(c)) = (self.mid, self.round()) else { return vec![a, b] };
        let angle = |p: At| ((p[1] - c[1]) as f64).atan2((p[0] - c[0]) as f64);
        let r = (square(a, c) as f64).sqrt();
        let (d, m) = (sub(b, a), sub(nm(mid), a));
        let mut sweep = angle(b) - angle(a);
        let left = m[0] * d[1] - m[1] * d[0] > 0;
        if left != (sweep > 0.) {
            sweep += if left { std::f64::consts::TAU } else { -std::f64::consts::TAU };
        }
        let straight = Track { ends: [a, b], mid: None, bare: self.bare, ..*self }.along(nm(mid), true);
        // KiCad measures the error at the outer edge.
        let edge = (r + self.width as f64 / 2.).floor();
        if edge < 500. || square(straight, nm(mid)) < 500i128.pow(2) {
            return vec![a, b];
        }
        let step = (2. * (1. - 1000. / edge).max(-1.).acos()).min(std::f64::consts::FRAC_PI_4);
        let n = (sweep.abs() / step).round().max(2.);
        let whole = (n * std::f64::consts::TAU / sweep.abs() + 1e-9).floor().max(3.);
        let r = r + (edge * (1. - 1. / (std::f64::consts::PI / whole).cos())).abs().round() / 2.;
        let mut out = vec![a];
        for i in 0..n as usize {
            let at = angle(a) + sweep * (2 * i + 1) as f64 / (2. * n);
            out.push([c[0] + (r * at.cos()).round() as i64, c[1] + (r * at.sin()).round() as i64]);
        }
        out.push(b);
        out
    }
    fn nearest(&self, p: At) -> At {
        let pieces = self.points();
        let on = pieces.windows(2).map(|w| Track { ends: [w[0], w[1]], mid: None, bare: self.bare, ..*self }.along(p, true));
        on.min_by_key(|q| square(*q, p)).unwrap_or(self.ends[0])
    }
    /// How far the other is from this one squared, if they run side by side: `SEG::ApproxParallel` within 10 nm and
    /// `commonParallelProjection`, or two arcs about the same middle.
    fn beside(&self, other: &Track) -> Option<i128> {
        if self.layer != other.layer || self.width != other.width || self.mid.is_some() != other.mid.is_some() {
            return None;
        }
        if self.mid.is_some() {
            let (c, d) = (self.round()?, other.round()?);
            let radius = |t: &Track, c: At| (square(t.ends[0], c) as f64).sqrt().round() as i128;
            return (square(c, d) <= 100).then(|| (radius(self, c) - radius(other, d)).pow(2));
        }
        let long = |t: &Track| square(t.ends[0], t.ends[1]);
        let (a, b) = if long(self) < long(other) { (other, self) } else { (self, other) };
        if long(a) == 0 {
            return None;
        }
        let d = sub(a.ends[1], a.ends[0]);
        let off = b.ends.map(|e| {
            let v = sub(e, a.ends[0]);
            let det = d[0] * v[1] - d[1] * v[0];
            det.signum() * scaled(det, det, long(a))
        });
        if (off[0] - off[1]).abs() > 100 || long(self) == 0 {
            return None;
        }
        let own = sub(self.ends[1], self.ends[0]);
        let on = other.ends.map(|e| dot(own, sub(self.along(e, false), self.ends[0])));
        if long(self) <= on[0].min(on[1]) || on[0].max(on[1]) <= 0 {
            return None;
        }
        let ends = [square(self.along(other.ends[0], true), other.ends[0]), square(self.along(other.ends[1], true), other.ends[1])];
        let back = [square(other.along(self.ends[0], true), self.ends[0]), square(other.along(self.ends[1], true), self.ends[1])];
        ends.into_iter().chain(back).min()
    }
}
/// A pad or a via.
struct Spot {
    at: At,
    /// None for all.
    layers: Vec<i32>,
    via: bool,
}

/// The copper of one net as KiCad's router has it.
pub(super) struct Net {
    tracks: Vec<Track>,
    spots: Vec<Spot>,
    /// Which tracks end where, and which pads and vias are there.
    at: HashMap<At, (Vec<usize>, Vec<usize>)>,
}
impl Net {
    fn new(tracks: Vec<Track>, spots: Vec<Spot>) -> Self {
        let mut net = Self { tracks: vec![], spots, at: HashMap::new() };
        for t in tracks {
            // Of two on the same place the router has one.
            if !net.at.get(&t.ends[0]).is_some_and(|n| n.0.iter().any(|&i| net.tracks[i].same(&t))) {
                for e in t.ends {
                    let on = &mut net.at.entry(e).or_default().0;
                    if on.last() != Some(&net.tracks.len()) {
                        on.push(net.tracks.len());
                    }
                }
                net.tracks.push(t);
            }
        }
        for i in 0..net.spots.len() {
            net.at.entry(net.spots[i].at).or_default().1.push(i);
        }
        net.add_vias();
        net
    }
    /// `NODE::FixupVirtualVias`: where straight tracks of different sorts meet without a pad or via, and at both ends of a
    /// locked one, the router has a via that is not on the board.
    fn add_vias(&mut self) {
        let mut new: HashSet<(At, i32)> = HashSet::new();
        for t in self.tracks.iter().filter(|t| t.mid.is_none()) {
            for e in t.ends {
                let changes = |i: &usize| {
                    let o = &self.tracks[*i];
                    o.mid.is_none() && o.layer == t.layer && (o.width, o.bare) != (t.width, t.bare)
                };
                if !self.spot_at(e, t.layer) && (t.locked || self.at[&e].0.iter().any(changes)) {
                    new.insert((e, t.layer));
                    new.extend(t.ends.iter().filter(|_| t.locked).map(|e| (*e, t.layer)));
                }
            }
        }
        for (at, layer) in new {
            self.at.entry(at).or_default().1.push(self.spots.len());
            self.spots.push(Spot { at, layers: vec![layer], via: true });
        }
    }
    fn spot_at(&self, at: At, layer: i32) -> bool {
        self.at.get(&at).is_some_and(|n| n.1.iter().any(|&i| self.spots[i].layers.is_empty() || self.spots[i].layers.contains(&layer)))
    }
    /// The other tracks on the layer of `i` that end where it does.
    fn joined(&self, i: usize, at: At) -> impl Iterator<Item = usize> {
        self.at.get(&at).into_iter().flat_map(|n| &n.0).copied().filter(move |&o| o != i && self.tracks[o].layer == self.tracks[i].layer)
    }
    /// `getDanglingAnchor`: the end that nothing else is on, the first one first.
    fn loose(&self, i: usize) -> Option<At> {
        let t = &self.tracks[i];
        t.ends.into_iter().find(|e| !self.spot_at(*e, t.layer) && self.joined(i, *e).next().is_none())
    }
    /// `NODE::AssembleLine`: the tracks that lead on from `i` both ways, up to a fork, a pad, a via or another width.
    fn line(&self, i: usize) -> Vec<usize> {
        let mut out = vec![i];
        for end in self.tracks[i].ends {
            let (mut now, mut at) = (i, end);
            loop {
                let mut on = self.joined(now, at);
                let (Some(next), None) = (on.next(), on.next()) else { break };
                let (a, b) = (&self.tracks[now], &self.tracks[next]);
                if self.spot_at(at, a.layer) || a.width != b.width || a.locked || b.locked || out.contains(&next) {
                    break;
                }
                out.push(next);
                at = if b.ends[0] == at { b.ends[1] } else { b.ends[0] };
                now = next;
            }
        }
        out
    }
    /// The place on these that is nearest to `p`.
    fn nearest(&self, line: &[usize], p: At) -> Option<At> {
        line.iter().map(|&i| self.tracks[i].nearest(p)).min_by_key(|q| square(*q, p))
    }
}
impl Track {
    fn same(&self, other: &Track) -> bool {
        let [a, b] = other.ends;
        self.layer == other.layer && self.mid.is_some() == other.mid.is_some() && (self.ends == [a, b] || self.ends == [b, a])
    }
    fn center(&self) -> At {
        [0, 1].map(|k| (self.ends[0][k] + self.ends[1][k]).div_euclid(2))
    }
}

/// Two places that a pair may start from or end on.
pub(super) struct Places<P = XY> {
    /// On the net that the pointer took up something of, and on the other.
    pub(super) at: [P; 2],
    /// Both lead the same way, to 45 degrees, or are pads or vias.
    pub(super) alike: bool,
}
/// `DP_PRIMITIVE_PAIR::anchorDirection`: which of eight ways the track goes on beyond `at`.
fn heading(t: &Track, at: At) -> u8 {
    let [a, b] = if t.ends[0] == at { [t.ends[1], t.ends[0]] } else { t.ends };
    let d = [b[0] - a[0], b[1] - a[1]].map(|v| v as f64);
    ((d[1].atan2(d[0]) / std::f64::consts::FRAC_PI_4).round() as i64).rem_euclid(8) as u8
}
fn two_places(own: &Net, other: &Net, half: Half, at: At) -> Option<Places<At>> {
    let near = |all: &mut dyn Iterator<Item = At>, to: At| all.min_by_key(|p| square(*p, to));
    match half {
        Half::Spot(i) => {
            let s = &own.spots[i];
            let mut alike = other.spots.iter().filter(|o| o.via == s.via && o.layers == s.layers).map(|o| o.at);
            // 10 mm
            (square(s.at, at) <= 10_000_000i128.pow(2)).then_some(())?;
            near(&mut alike, s.at).map(|m| Places { at: [s.at, m], alike: true })
        }
        Half::Track(i) => {
            let t = &own.tracks[i];
            let half = i128::from(t.width / 2);
            if let Some(end) = own.loose(i).filter(|e| square(*e, at) <= half * half) {
                let alike = other.tracks.iter().enumerate().filter(|o| o.1.mid.is_some() == t.mid.is_some());
                let ends = alike.filter_map(|(o, n)| Some((n, other.loose(o)?)));
                if let Some((n, mate)) = ends.min_by_key(|e| square(e.1, end)) {
                    return Some(Places { at: [end, mate], alike: heading(t, end) == heading(n, mate) });
                }
            }
            if t.mid.is_some() {
                return None;
            }
            // `TOPOLOGY::AssembleDiffPair`. KiCad then looks for a gap of up to a twentieth of the width, which no board
            // has, and without it takes the nearest place on the other line.
            let center = t.center();
            let beside = |i: usize, best: &mut Option<(i128, i128, usize)>| {
                for (o, n) in other.tracks.iter().enumerate() {
                    let Some(gap) = own.tracks[i].beside(n) else { continue };
                    let far = square(n.nearest(center), center);
                    if best.is_none_or(|b| gap <= b.0 && far < b.1) {
                        *best = Some((gap, far, o));
                    }
                }
            };
            let mut best = None;
            beside(i, &mut best);
            if best.is_none() {
                for next in t.ends.into_iter().flat_map(|e| own.joined(i, e)) {
                    beside(next, &mut best);
                }
            }
            let on = own.nearest(&own.line(i), at)?;
            let beside = other.line(best?.2);
            let mate = other.nearest(&beside, on)?;
            let way = |net: &Net, line: &[usize], p: At| {
                let straight = |i: &&usize| net.tracks[**i].mid.is_none() && square(net.tracks[**i].along(p, true), p) <= 3;
                line.iter().find(straight).map(|i| heading(&net.tracks[*i], p))
            };
            Some(Places { at: [on, mate], alike: way(own, &own.line(i), on) == way(other, &beside, mate) })
        }
    }
}
#[derive(Clone, Copy)]
enum Half {
    Track(usize),
    Spot(usize),
}

impl Doc {
    fn routed(&self, net: &str) -> R<std::sync::Arc<Net>> {
        self.kept_net(net, || self.read_net(net))
    }
    fn read_net(&self, net: &str) -> R<Net> {
        let id = |name: &String| self.layers.iter().find(|l| l.copper && l.name == *name).map(|l| l.id);
        let mut tracks = vec![];
        for (_, t) in self.on_net(net, &[KB_ITEM_TRACK])? {
            let Some(Run { a, mid, b, width, bare, locked }) = self.ends_of(t)? else { continue };
            tracks.push(Track { ends: [nm(a), nm(b)], mid, width: (width * 1e6).round() as i64, layer: t.layer, bare, locked, uuid: (t.uuid_hi, t.uuid_lo) });
        }
        let mut spots = vec![];
        for (kind, via) in [(KB_ITEM_PAD, false), (KB_ITEM_VIA, true)] {
            for l in self.copper_among(net, self.on_net(net, &[kind])?, &None)?.lands {
                spots.push(Spot { at: nm(l.at), layers: l.layers.iter().filter_map(id).collect(), via });
            }
        }
        Ok(Net::new(tracks, spots))
    }
    /// Where a pair takes up or ends on what the pointer picked: there and on the other net. None where KiCad says that it
    /// can't find a suitable starting point.
    pub(super) fn halves(&self, picked: &Picked) -> R<Option<Places>> {
        let Some((other, _)) = partner(&picked.net) else { return Ok(None) };
        let (own, other) = (self.routed(&picked.net)?, self.routed(&other)?);
        let (t, at) = (picked.item, nm(picked.at));
        let spot = |via: bool, at: At, layer: i32| own.spots.iter().position(|s| s.via == via && s.at == at && (s.layers.is_empty() || s.layers.contains(&layer)));
        let half = match t.kind {
            KB_ITEM_TRACK if !picked.no_item => own.tracks.iter().position(|o| o.uuid == (t.uuid_hi, t.uuid_lo)).map(Half::Track),
            KB_ITEM_TRACK => spot(true, at, t.layer).map(Half::Spot),
            _ => spot(t.kind == KB_ITEM_VIA, nm([mm(t.at_x), mm(t.at_y)]), t.layer).map(Half::Spot),
        };
        Ok(half.and_then(|h| two_places(&own, &other, h, at)).map(|p| Places { at: p.at.map(|p| p.map(mm)), alike: p.alike }))
    }
    /// How far a track, pad or via is from `at` in nanometres. Of a pad that is its box.
    fn about_as_far(&self, t: Raw, at: XY) -> R<f64> {
        let off = |p: XY| (at[0] - p[0]).hypot(at[1] - p[1]);
        let far = match t.kind {
            KB_ITEM_TRACK => self.ends_of(t)?.map(|r| {
                let d = [r.b[0] - r.a[0], r.b[1] - r.a[1]];
                let k = ((at[0] - r.a[0]) * d[0] + (at[1] - r.a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-18);
                let k = k.clamp(0., 1.);
                off([r.a[0] + d[0] * k, r.a[1] + d[1] * k]) - r.width / 2.
            }),
            KB_ITEM_VIA => Some(off(xy(t.at_x, t.at_y)) - mm(t.x1 - t.x0) / 2.),
            _ => Some(off([at[0].clamp(mm(t.x0), mm(t.x1)), at[1].clamp(mm(t.y0), mm(t.y1))])),
        };
        Ok(far.map_or(f64::MAX, |v| (v * 1e6).ceil().max(0.)))
    }
    /// `ROUTER::QueryHoverItems` while a pair is drawn: what is right under the pointer, or else what is nearest, if copper of
    /// both halves of a pair is nearer than the gap. With `any`, where vias come, copper of other layers will do as well.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pair_end(&mut self, nets: &[String; 2], layer: &str, any: bool, at: XY, grid: XY, gap: f64, reach: &Joining) -> R<Option<Picked>> {
        let under = |step: f64| Joining { step, ..reach.clone() };
        for net in nets {
            if let Some(p) = self.picked(at, Some(grid), Some(layer), !any, &under(0.), Some(net))? {
                return Ok(Some(p));
            }
        }
        let ids: Vec<i32> = self.layers.iter().filter(|l| l.copper).map(|l| l.id).collect();
        let (x, y) = (units(at[0])?, units(at[1])?);
        // About how far off the nearest copper of a pair is, in nanometres.
        let guess = std::cell::Cell::new(f64::MAX);
        let mut known: HashMap<String, Option<bool>> = HashMap::new();
        let board = self.looked_up()?;
        // Whether copper of either half of any pair is within this many nanometres.
        let mut within = |far: i64| -> R<[Option<String>; 2]> {
            let hits = self.hits_at([x, y], far, &ids)?;
            let mut out = [None, None];
            for &i in hits.iter() {
                let t = self.items[i as usize];
                if t.net_len == 0 || !matches!(t.kind, KB_ITEM_PAD | KB_ITEM_TRACK | KB_ITEM_VIA) {
                    continue;
                }
                let net = self.text_at(t.net_off, t.net_len)?;
                let sort = match known.get(net) {
                    Some(k) => *k,
                    None => {
                        let k = partner(net).filter(|(o, _)| !board.of_net(o).is_empty()).map(|p| p.1);
                        known.insert(net.to_owned(), k);
                        k
                    }
                };
                if let Some(positive) = sort {
                    guess.set(guess.get().min(self.about_as_far(t, at)?));
                    let half: &mut Option<String> = &mut out[usize::from(!positive)];
                    // Of the pair in hand first.
                    if half.as_ref().is_none_or(|h| !nets.contains(h)) {
                        *half = Some(net.to_owned());
                    }
                }
            }
            Ok(out)
        };
        let (mut low, mut high) = (0, units(gap)? - 1);
        if high < 1 || within(high)?.iter().any(Option::is_none) {
            return Ok(None);
        }
        // It is where a guess is right or nearly so: that saves most of the steps.
        let mut next = (guess.get() as i64).clamp(1, high);
        let mut step = 2;
        while high - low > 1 {
            let half = if step > 0 { next.clamp(low + 1, high - 1) } else { (low + high) / 2 };
            let found = within(half)?.iter().any(Option::is_some);
            if found { high = half } else { low = half }
            // Out from there in longer and longer steps, until it is passed.
            next = if found { high - step } else { low + step };
            step = if step == 0 || step > 1 << 20 { 0 } else { step * 8 };
        }
        // Of two as near it is the negative one.
        let [p, n] = within(high)?;
        match n.or(p).filter(|n| nets.contains(n)) {
            Some(net) => self.picked(at, Some(grid), Some(layer), !any, &under(mm(high)), Some(&net)),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(a: XY, b: XY, layer: i32) -> Track {
        Track { ends: [nm(a), nm(b)], mid: None, width: 200_000, layer, bare: (false, None), locked: false, uuid: (0, 0) }
    }
    fn spot(at: XY, layers: &[i32], via: bool) -> Spot {
        Spot { at: nm(at), layers: layers.to_vec(), via }
    }
    fn places(own: Net, other: Net, half: Half, at: XY) -> Option<[XY; 2]> {
        two_places(&own, &other, half, nm(at)).map(|p| p.at.map(|p| p.map(mm)))
    }

    #[test]
    fn halves_begin_where_kicads_do() {
        let net = |tracks: Vec<Track>| Net::new(tracks, vec![]);
        let first = Half::Track(0);
        // Of two loose ends the first one counts, and the nearest one of the other net wherever and on whichever layer.
        let own = || net(vec![track([0., 0.], [5., 0.], 0)]);
        let mates = || net(vec![track([0., 9.], [5., 9.], 0), track([0., 20.], [1., 1.], 2)]);
        assert_eq!(places(own(), mates(), first, [0., 0.1]), Some([[0., 0.], [0., 9.]]));
        // No more than half the width from it. Else it is a place on the track, beside one that is parallel.
        assert_eq!(places(own(), mates(), first, [0.100001, 0.]), Some([[0.100001, 0.], [0.100001, 9.]]));
        assert_eq!(places(own(), mates(), first, [5., 0.]), Some([[5., 0.], [5., 9.]]));
        assert_eq!(places(own(), net(vec![track([0., 9.], [5., 9.001], 0)]), first, [5., 0.]), None, "not parallel");
        assert_eq!(places(own(), net(vec![track([0., 9.], [5., 9.], 2)]), first, [5., 0.]), None, "on another layer");
        assert_eq!(places(own(), net(vec![track([6., 9.], [9., 9.], 0)]), first, [5., 0.]), None, "not beside it");
        // An end on a via is not loose, nor one that another track goes on from. A track on another layer is neither.
        let on_via = || Net::new(vec![track([0., 0.], [5., 0.], 0)], vec![spot([0., 0.], &[], true)]);
        assert_eq!(places(on_via(), mates(), first, [5., 0.]), Some([[5., 0.], [0., 9.]]));
        let bent = |layer| net(vec![track([0., 0.], [5., 0.], 0), track([0., 0.], [-3., 3.], layer)]);
        assert_eq!(bent(0).loose(0), Some(nm([5., 0.])));
        assert_eq!(bent(2).loose(0), Some(nm([0., 0.])));
        // The place beside may be further along the line of the other one.
        let around = net(vec![track([2., 1.], [5., 1.], 0), track([2., 1.], [0., 0.5], 0), track([0., 0.5], [0., 9.], 0)]);
        assert_eq!(places(on_via(), around, first, [0.2, 0.]).map(|p| p[1][1] < 0.6), Some(true));
        // One that has nothing beside it goes by those it is joined to.
        let beside = net(vec![track([-1., 1.], [-3., 3.], 0)]);
        let far = places(bent(0), beside, first, [2., 0.]).unwrap();
        assert_eq!(far, [[2., 0.], [-1., 1.]]);
        // Arcs have no places along them.
        let arc = |x: f64| Track { mid: Some([x + 1., 1.]), ..track([x, 0.], [x, 2.], 0) };
        let held = Net::new(vec![arc(0.)], vec![spot([0., 0.], &[], true), spot([0., 2.], &[], true)]);
        assert_eq!(places(held, net(vec![arc(5.)]), first, [1., 1.]), None);
    }

    #[test]
    fn halves_of_pads_and_vias_are_alike() {
        let of = |spots| Net::new(vec![], spots);
        let begin = |own, other, at| places(of(vec![own]), of(other), Half::Spot(0), at);
        // A near one on fewer layers, or of another sort, is passed over for one much further away.
        let mates = || vec![spot([1., 0.], &[0, 4], true), spot([2., 0.], &[], false), spot([30., 0.], &[], true)];
        assert_eq!(begin(spot([0., 0.], &[], true), mates(), [10., 0.]), Some([[0., 0.], [30., 0.]]));
        assert_eq!(begin(spot([0., 0.], &[], true), mates(), [10.000001, 0.]), None);
        assert_eq!(begin(spot([0., 0.], &[2], false), mates(), [0., 0.]), None);
    }

    #[test]
    fn halves_know_whether_they_lead_the_same_way() {
        let alike = |a: Track, b: Track, at: XY| two_places(&Net::new(vec![a], vec![]), &Net::new(vec![b], vec![]), Half::Track(0), nm(at)).unwrap().alike;
        let one = || track([0., 0.], [5., 0.], 0);
        assert!(alike(one(), track([0., 1.], [9., 1.], 0), [0., 0.]));
        assert!(alike(one(), track([0., 1.], [5., 2.], 0), [0., 0.]), "to 45 degrees");
        assert!(!alike(one(), track([0., 1.], [0., 5.], 0), [0., 0.]));
        // The other loose end is the first one, on the far side.
        assert!(!alike(one(), track([-1., 1.], [-5., 1.], 0), [0., 0.]));
        // Along two that are parallel the direction is that in which each was drawn.
        assert!(alike(one(), track([0., 1.], [5., 1.], 0), [2., 0.]));
        assert!(!alike(one(), track([5., 1.], [0., 1.], 0), [2., 0.]));
    }

    #[test]
    fn the_router_has_vias_of_its_own() {
        // Where the width changes, and at both ends of a locked track.
        let wide = Track { width: 300_000, ..track([5., 0.], [9., 0.], 0) };
        let net = Net::new(vec![track([0., 0.], [5., 0.], 0), wide], vec![]);
        assert_eq!(net.spots.iter().map(|s| s.at).collect::<Vec<_>>(), [nm([5., 0.])]);
        let net = Net::new(vec![Track { locked: true, ..track([0., 0.], [5., 0.], 0) }], vec![]);
        assert_eq!((net.spots.len(), net.loose(0)), (2, None));
    }
}
