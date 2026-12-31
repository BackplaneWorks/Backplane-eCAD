//! Length tuning on a real board: how long a net is, as KiCad counts it, and where a tuning pattern may start.
//! What comes of one is in `tuning.rs`.
use super::*;
use super::review::Copper;
use crate::editors::pair::{dot, partner, plus, span, toward};
use crate::editors::sexpr::{self, Sexpr};
use crate::editors::tune::{Kind, Placed, TuneSpec, Tuned};

/// What was measured of the way over a track, until the board changes.
#[derive(Default)]
pub(super) struct Measured {
    key: (u64, u64, Kind),
    now: f64,
    why: Option<String>,
}

fn ends(s: &Sexpr) -> Option<[XY; 2]> {
    let end = |k: &str| s.get(k).and_then(|p| Some([p.num(0)?, p.num(1)?]));
    Some([end("start")?, end("end")?])
}
/// The length of an arc through three points.
fn arc(a: XY, m: XY, b: XY) -> f64 {
    let (ab, am, mb) = (span(&[a, b]), span(&[a, m]), span(&[m, b]));
    let area = ((m[0] - a[0]) * (b[1] - a[1]) - (m[1] - a[1]) * (b[0] - a[0])).abs() / 2.;
    if area < 1e-9 {
        return am + mb;
    }
    let r = ab * am * mb / (4. * area);
    2. * r * ((am / (2. * r)).clamp(-1., 1.).asin() + (mb / (2. * r)).clamp(-1., 1.).asin())
}

impl Doc {
    /// Where each copper layer begins and ends, from the top of the board, from the stackup or spread over the thickness.
    pub(super) fn depths(&mut self) -> R<Vec<(i32, f64, f64)>> {
        let copper: Vec<(i32, String)> = self.layers.iter().filter(|l| l.copper).map(|l| (l.id, l.name.clone())).collect();
        let text = crate::engine::decode_snapshot(self.render()?)?;
        let list = |key: &str| -> Option<Sexpr> {
            let from = text.find(&format!("({key}"))?;
            let (mut open, mut quoted, mut escaped) = (0, false, false);
            for (i, c) in text[from..].char_indices() {
                match c {
                    _ if escaped => escaped = false,
                    '\\' if quoted => escaped = true,
                    '"' => quoted = !quoted,
                    '(' if !quoted => open += 1,
                    ')' if !quoted => {
                        open -= 1;
                        if open == 0 {
                            return sexpr::parse(&text[from..from + i + 1]).ok();
                        }
                    }
                    _ => {}
                }
            }
            None
        };
        let mut out = vec![];
        if let Some(stack) = list("stackup") {
            let mut at = 0.;
            for l in stack.all("layer") {
                let thick = l.all("thickness").filter_map(|t| t.num(0)).sum::<f64>();
                if let Some((id, _)) = copper.iter().find(|c| c.1 == l.arg(0)) {
                    out.push((*id, at, at + thick));
                }
                if copper.iter().any(|c| c.1 == l.arg(0)) || !out.is_empty() {
                    at += thick;
                }
            }
        }
        if out.len() != copper.len() {
            let thick = list("general").and_then(|g| g.get("thickness")?.num(0)).unwrap_or(1.6);
            // F.Cu, the inner layers, then B.Cu.
            let mut order: Vec<i32> = copper.iter().map(|c| c.0).collect();
            order.sort_by_key(|&id| if id == 2 { i32::MAX } else { id });
            let step = thick / (order.len().max(2) - 1) as f64;
            out = order.into_iter().enumerate().map(|(i, id)| (id, i as f64 * step, i as f64 * step)).collect();
        }
        Ok(out)
    }

    /// The length of these tracks of `net`, and how far its current goes down these vias. Without
    /// the net's `pads`, the board is searched for them.
    pub(super) fn lengths(&mut self, net: &str, items: &[usize], depths: &[(i32, f64, f64)], pads: Option<&[Copper]>) -> R<(f64, f64)> {
        let (mut tracks, mut down) = (0., 0.);
        let mut touched: Vec<(i32, XY)> = vec![];
        let mut vias = vec![];
        for &i in items {
            let t = self.items[i];
            let s = self.expression(t)?;
            if t.kind == KB_ITEM_VIA {
                vias.push((xy(t.at_x, t.at_y), s.get("size").and_then(|s| s.num(0)).unwrap_or(0.) / 2.));
                continue;
            }
            let Some([a, b]) = ends(&s) else { continue };
            tracks += match s.get("mid").and_then(|p| Some([p.num(0)?, p.num(1)?])) {
                Some(m) => arc(a, m, b),
                None => span(&[a, b]),
            };
            touched.extend([(t.layer, a), (t.layer, b)]);
        }
        for (v, ring) in vias {
            // Tracks that end on it and pads it sits in. One that only passes does not count.
            let mut used = vec![];
            for d in depths {
                if touched.iter().any(|(l, p)| *l == d.0 && span(&[*p, v]) < ring) {
                    used.push(*d);
                    continue;
                }
                if let Some(pads) = pads {
                    if pads.iter().any(|p| p.layer == d.0 && p.holds(v, 0., None)) {
                        used.push(*d);
                    }
                    continue;
                }
                let hits = read(16, |p, n, want| unsafe {
                    api().kb_hit_test(self.h, units(v[0]).unwrap_or(0), units(v[1]).unwrap_or(0), 1, &d.0, 1, p, n, want)
                })?;
                for i in hits {
                    let t = self.items[i as usize];
                    if t.kind == KB_ITEM_PAD && self.text_at(t.net_off, t.net_len)? == net {
                        used.push(*d);
                        break;
                    }
                }
            }
            // From the top of the upper track to the bottom of the lower one.
            if used.iter().any(|d| d.0 != used[0].0) {
                let top = used.iter().map(|d| d.1).fold(f64::MAX, f64::min);
                down += used.iter().map(|d| d.2).fold(0., f64::max) - top;
            }
        }
        Ok((tracks, down))
    }

    /// The track under `at`, right under it before near it, and on `layer` before any other.
    fn track_at(&mut self, at: XY, layer: &str, reach: f64) -> R<Option<Raw>> {
        for (near, only) in [(0., Some(layer)), (0., None), (reach, Some(layer)), (reach, None)] {
            let ids: Vec<i32> = self.layers.iter().filter(|l| l.copper && only.is_none_or(|n| n == l.name)).map(|l| l.id).collect();
            let (x, y, r) = (units(at[0])?, units(at[1])?, units(near)?);
            let hits = read(16, |p, n, want| unsafe { api().kb_hit_test(self.h, x, y, r, ids.as_ptr(), ids.len(), p, n, want) })?;
            let found = hits.iter().map(|&i| self.items[i as usize]).find(|t| t.kind == KB_ITEM_TRACK && t.net_len > 0);
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    /// The track under `at` and how long its net is, to start a tuning pattern there.
    pub(super) fn tune_start(&mut self, path: &Path, at: XY, layer: &str, reach: f64, spec: &TuneSpec) -> R<Option<Tuned>> {
        let Some(track) = self.track_at(at, layer, reach)? else { return Ok(None) };
        let net = self.text_at(track.net_off, track.net_len)?.to_owned();
        let id = self.stable.get(&(track.uuid_hi, track.uuid_lo)).copied().unwrap_or_default();
        let key = (self.rev, id, spec.kind);
        if self.measured.key != key {
            // The rules of this net's class, too.
            self.load_rules(path, &net)?;
            let (now, why) = self.tune_now(id, xy(track.at_x, track.at_y), spec)?;
            self.measured = Measured { key, now, why };
        }
        let s = self.expression(track)?;
        let [a, b] = ends(&s).ok_or("A track without ends")?;
        // On its middle line. A curved one is left to Blood.
        let from = match toward(a, b).filter(|_| s.key() == "segment") {
            Some(way) => plus(a, way, dot([at[0] - a[0], at[1] - a[1]], way).clamp(0., span(&[a, b]))),
            None => at,
        };
        let mut out = Tuned {
            track: id, from, net: net.clone(), gap: self.rules.clearance(), now: self.measured.now,
            width: s.get("width").and_then(|w| w.num(0)).ok_or("A track without a width")?,
            layer: self.layers.iter().find(|l| l.id == track.layer).map(|l| l.name.clone()).unwrap_or_default(), why: self.measured.why.clone(), ..Tuned::default()
        };
        if !self.tunings_of(&[id], true)?.is_empty() {
            out.why = Some("This track is part of a tuning pattern already. Select it to change that".into());
        }
        out.then = out.now;
        Ok(Some(out))
    }
}

impl Document {
    pub fn tune_start(&mut self, at: XY, layer: &str, reach: f64, spec: &TuneSpec) -> Result<Option<Tuned>, String> {
        let _turn = agents::person();
        self.engine.tune_start(&self.path, at, layer, reach, spec)
    }
    /// What the meanders from there to `to` come to.
    pub fn tune_lead(&mut self, start: &Tuned, to: XY, spec: &TuneSpec) -> Result<Tuned, String> {
        let _turn = agents::person();
        self.engine.tune_lead(start, &spec.pattern(tuning::DRAFT, start.from, to))
    }
    /// The same for one that is on the board, with other settings or ends.
    pub fn retune_lead(&mut self, ids: &[u64], pattern: &str) -> Result<Tuned, String> {
        let _turn = agents::person();
        let node = crate::editors::sexpr::parse(pattern).map_err(|e| format!("{e:?}"))?;
        self.engine.tune_lead(&Tuned { track: 0, net: node.get("last_netname").map(|n| n.arg(0)).unwrap_or_default(), ..Tuned::default() }, &node).map(|t| Tuned { track: ids.first().copied().unwrap_or(0), ..t })
    }
    /// The points of the tuning pattern that all of these are.
    pub fn tuning_box(&mut self, ids: &[u64]) -> Result<Option<crate::editors::tune::TuningBox>, String> {
        self.engine.tuning_box(ids)
    }
    /// The tuning pattern that all of these are, for its form.
    pub fn tuning_at(&mut self, ids: &[u64]) -> Result<Option<Placed>, String> {
        self.engine.tuning_at(ids)
    }
}

#[cfg(test)]
#[path = "tune_tests.rs"]
mod tests;
