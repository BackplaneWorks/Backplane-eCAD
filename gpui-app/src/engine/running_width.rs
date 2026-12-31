//! KiCad's "Use Starting Track Width": a new track is as wide as the one it goes on from.
//! KiCad also looks for the gap of the pair, but takes only one below a twentieth of the width, which no board has.
use super::*;
use super::corner_cuts::center;
use crate::editors::pair::{apart, partner, span};
use crate::editors::tools::Start;

/// How far two halves of a pair may be from parallel, in mm, as in KiCad's router.
const PARALLEL: f64 = 1e-5;
/// Two points are the same one, on the nanometre.
const SAME: f64 = 5e-7;

#[derive(Clone, Debug, PartialEq)]
struct Piece {
    ends: [XY; 2],
    mid: Option<XY>,
    width: f64,
    layer: i32,
}
fn sub(a: XY, b: XY) -> XY {
    [a[0] - b[0], a[1] - b[1]]
}

impl Piece {
    fn round(&self) -> Option<(XY, f64)> {
        let c = center([self.ends[0], self.mid?, self.ends[1]])?;
        Some((c, span(&[c, self.ends[0]])))
    }
    /// From its middle line to `p`, which is on or near it.
    fn off(&self, p: XY) -> f64 {
        self.round().map_or_else(|| apart(&[p, p], &self.ends), |(c, r)| (span(&[c, p]) - r).abs())
    }
    fn ends_at(&self, p: XY) -> bool {
        self.ends.iter().any(|e| span(&[*e, p]) < SAME)
    }
    /// Whether the two run side by side as halves of a pair.
    fn beside(&self, other: &Piece) -> bool {
        if self.layer != other.layer || (self.width - other.width).abs() > SAME || self.mid.is_some() != other.mid.is_some() {
            return false;
        }
        if let (Some((c, _)), Some((d, _))) = (self.round(), other.round()) {
            return span(&[c, d]) <= PARALLEL;
        }
        let ([a, b], long) = (self.ends, span(&self.ends));
        if long < SAME {
            return false;
        }
        let along = sub(b, a).map(|v| v / long);
        let [p, q] = other.ends.map(|e| sub(e, a)).map(|v| (v[0] * along[0] + v[1] * along[1], v[1] * along[0] - v[0] * along[1]));
        let shared = p.0.max(q.0).min(long) - p.0.min(q.0).max(0.);
        (p.1 - q.1).abs() <= PARALLEL && shared > SAME
    }
}

/// The width at a pad or via in `at` that these tracks end on: of the one on `layer` whose far end is nearest to the
/// pointer, or else the least there is.
fn from_middle(tracks: &[Piece], at: XY, layer: i32, raw: XY) -> Option<f64> {
    let far = |t: &Piece| {
        let [a, b] = t.ends;
        span(&[if span(&[a, at]) > span(&[b, at]) { a } else { b }, raw])
    };
    let here = tracks.iter().filter(|t| t.ends_at(at) && t.layer == layer).min_by(|a, b| far(a).total_cmp(&far(b)));
    here.map(|t| t.width).or_else(|| tracks.iter().filter(|t| t.ends_at(at)).map(|t| t.width).min_by(f64::total_cmp))
}
impl Doc {
    fn piece(&self, t: Raw) -> R<Option<Piece>> {
        let s = self.expression(t)?;
        let at = |k: &str| s.get(k).and_then(|p| Some([p.num(0)?, p.num(1)?]));
        let (Some(a), Some(b), Some(width)) = (at("start"), at("end"), s.get("width").and_then(|w| w.num(0))) else { return Ok(None) };
        Ok(Some(Piece { ends: [a, b], mid: at("mid"), width, layer: t.layer }))
    }
    /// What of the start's net is right under it: whether a pad or via has its middle there, and the tracks.
    fn at_start(&self, start: &Start) -> R<(bool, Vec<Piece>)> {
        let ids: Vec<i32> = self.layers.iter().filter(|l| l.copper).map(|l| l.id).collect();
        let (x, y) = (units(start.at[0])?, units(start.at[1])?);
        let hits = read(16, |p, n, want| unsafe { api().kb_hit_test(self.h, x, y, 0, ids.as_ptr(), ids.len(), p, n, want) })?;
        let (mut middle, mut tracks) = (false, vec![]);
        for i in hits {
            let t = self.items[i as usize];
            // One without a net goes on from those without.
            if self.text_at(t.net_off, t.net_len)? != start.net {
                continue;
            }
            match t.kind {
                KB_ITEM_PAD | KB_ITEM_VIA => middle |= (t.at_x, t.at_y) == (x, y),
                KB_ITEM_TRACK => tracks.extend(self.piece(t)?),
                _ => {}
            }
        }
        Ok((middle, tracks))
    }
    fn layer_id(&self, name: &str) -> Option<i32> {
        self.layers.iter().find(|l| l.copper && l.name == name).map(|l| l.id)
    }
    /// The width of the track that a route from `start` goes on from, the pointer being at `raw`.
    pub(super) fn running_width(&self, start: &Start, raw: XY) -> R<Option<f64>> {
        let Some(layer) = self.layer_id(&start.layer) else { return Ok(None) };
        let (middle, tracks) = self.at_start(start)?;
        if middle {
            return Ok(from_middle(&tracks, start.at, layer, raw));
        }
        Ok(tracks.iter().filter(|t| t.layer == layer).min_by(|a, b| a.off(raw).total_cmp(&b.off(raw))).map(|t| t.width))
    }
    /// The width of the pair that a new one goes on from. From pads and vias there is none, as in KiCad.
    pub(super) fn running_pair(&self, start: &Start, raw: XY) -> R<Option<f64>> {
        let (Some(layer), Some((other, _))) = (self.layer_id(&start.layer), partner(&start.net)) else { return Ok(None) };
        let (middle, tracks) = self.at_start(start)?;
        let track = tracks.into_iter().filter(|t| t.layer == layer).min_by(|a, b| a.off(raw).total_cmp(&b.off(raw)));
        let Some(track) = track.filter(|_| !middle) else { return Ok(None) };
        let (mut own, mut mates) = (vec![], vec![]);
        for &t in &self.items {
            if t.kind != KB_ITEM_TRACK || t.layer != layer || t.net_len == 0 {
                continue;
            }
            let net = self.text_at(t.net_off, t.net_len)?;
            if net == other {
                mates.extend(self.piece(t)?);
            } else if net == start.net {
                own.extend(self.piece(t)?.filter(|p| *p != track && track.ends.iter().any(|e| p.ends_at(*e))));
            }
        }
        // Where it has nothing beside it, the ones it is joined to may have.
        let paired = |t: &Piece| mates.iter().any(|m| t.beside(m));
        Ok((paired(&track) || own.iter().any(paired)).then_some(track.width))
    }
}

#[cfg(test)]
#[path = "running_width_tests.rs"]
mod tests;
