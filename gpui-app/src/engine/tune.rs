//! Length tuning on a real board: how long a net is, as KiCad counts it, and where a tuning pattern may start.
//! What comes of one is in `tuning.rs`.
use super::*;
use super::clipboard::excerpt::{Excerpt, area_of};
use super::review::Copper;
use crate::editors::pair::{dot, partner, plus, span, toward};
use crate::editors::sexpr::Sexpr;
use crate::editors::tune::{Kind, Placed, TuneSpec, Tuned};

/// What was measured of the way over a track, until the board changes.
#[derive(Default)]
pub(super) struct Measured {
    key: (u64, u64, Kind),
    now: f64,
    why: Option<String>,
}

/// How far from a track its meanders may look for room, apart from the clearances, in millimetres.
fn room(spec: &TuneSpec) -> f64 {
    spec.now().most.abs()
}
/// A net, its other half and all that is around them on one layer, as a board of its own. Blood goes through a whole
/// board each time it is asked about a pattern, so what is only shown is worked out on this. The edit is
/// made on the board itself.
struct Beside {
    of: std::sync::Weak<Open>,
    h: u64,
    rev: u64,
    net: String,
    layer: String,
    room: f64,
    small: Excerpt,
}
static BESIDE: std::sync::Mutex<Vec<Beside>> = std::sync::Mutex::new(vec![]);
struct Small(std::sync::MutexGuard<'static, Vec<Beside>>);
impl Beside {
    /// The last one asked for, when it still is of the board as it is and has enough around it.
    fn find(h: u64, rev: u64, net: &str, layer: &str, room: f64) -> Option<Small> {
        let mut all = BESIDE.lock().unwrap_or_else(|e| e.into_inner());
        // Of a closed board its handle may be another's by now.
        all.retain(|b| b.of.strong_count() > 0);
        let at = all.iter().position(|b| (b.h, b.rev) == (h, rev) && b.net == net && b.layer == layer && room <= b.room)?;
        let found = all.remove(at);
        all.push(found);
        Some(Small(all))
    }
}
impl Small {
    fn doc(&mut self) -> Option<&mut Doc> {
        self.0.last_mut().map(|b| &mut b.small.doc)
    }
    fn now(mut self, track: (u64, u64), at: XY, spec: &TuneSpec) -> Option<(f64, Option<String>)> {
        let doc = self.doc()?;
        let track = doc.known(track);
        doc.tune_now(track, at, spec).ok()
    }
    fn lead(mut self, start: &Tuned, track: (u64, u64), pattern: &Sexpr) -> Option<Tuned> {
        let doc = self.doc()?;
        let there = Tuned { track: doc.known(track), ..start.clone() };
        doc.tune_lead(&there, pattern).ok().map(|t| Tuned { track: start.track, ..t })
    }
}
/// The widest clearance that the rules can ask for. Every length in the custom rules counts as one.
fn widest(project: &str, dru: &str) -> f64 {
    fn each(v: &serde_json::Value, most: &mut f64) {
        match v {
            serde_json::Value::Object(all) => for (k, v) in all {
                if let Some(v) = v.as_f64().filter(|_| k.contains("clearance")) { *most = most.max(v) }
                each(v, most);
            },
            serde_json::Value::Array(all) => all.iter().for_each(|v| each(v, most)),
            _ => {}
        }
    }
    let mut most = 0.2;
    each(&serde_json::from_str(project).unwrap_or_default(), &mut most);
    for word in dru.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '"')) {
        let (number, unit) = word.split_at(word.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(word.len()));
        let each = match unit { "mm" => 1., "mil" | "mils" => 0.0254, "in" => 25.4, "um" => 0.001, _ => continue };
        most = number.parse::<f64>().map_or(most, |v| most.max(v * each));
    }
    most.min(WIDE)
}
/// No clearance of tracks is wider than this, in millimetres.
const WIDE: f64 = 10.;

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
        let mut out = vec![];
        if let Some(stack) = self.section("setup").ok().and_then(|s| s.get("stackup").cloned()) {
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
            let thick = self.section("general").ok().and_then(|g| g.get("thickness")?.num(0)).unwrap_or(1.6);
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

    /// The surroundings of a net, kept for the next question. `None` leaves it to the board itself.
    fn beside(&mut self, net: &str, layer: i32, room: f64) -> Option<Small> {
        let of = self.whose()?;
        let name = self.layers.iter().find(|l| l.id == layer)?.name.clone();
        if let Some(small) = Beside::find(self.h, self.rev, net, &name, room) {
            return Some(small);
        }
        // Somewhat more, for settings that change on the way.
        let room = room + room.max(1.);
        let small = self.cut_beside(net, layer, room).ok()?;
        let mut all = BESIDE.lock().unwrap_or_else(|e| e.into_inner());
        if all.len() > 1 {
            all.remove(0);
        }
        all.push(Beside { of, h: self.h, rev: self.rev, net: net.to_owned(), layer: name, room, small });
        Some(Small(all))
    }
    fn cut_beside(&self, net: &str, layer: i32, room: f64) -> R<Excerpt> {
        let mate = partner(net).map(|p| p.0);
        let (project, dru) = self.rules.texts();
        let more = units(room + widest(project, dru) + 1.)?;
        let mut own = vec![false; self.items.len()];
        let (mut places, mut ids) = (vec![], vec![]);
        for (i, t) in self.items.iter().enumerate().filter(|(_, t)| t.net_len > 0 && t.kind != KB_ITEM_ZONE) {
            let name = self.text_at(t.net_off, t.net_len)?;
            if name != net && Some(name) != mate.as_deref() {
                continue;
            }
            own[i] = true;
            if t.kind == KB_ITEM_TRACK {
                ids.extend(self.ids.get(i).copied());
                if t.layer == layer {
                    places.push(area_of(t, more));
                }
            }
        }
        let around = self.near(&places, Some(layer));
        own.iter_mut().zip(around).for_each(|(a, b)| *a |= b);
        // Which of its tracks are of a pattern already.
        let made: Vec<String> = self.tunings_of(&ids, true)?.iter().map(|(_, n)| n.compact()).collect();
        self.excerpt(&own, dru.contains("Area"), &made)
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
            let on = xy(track.at_x, track.at_y);
            let (now, why) = match self.beside(&net, track.layer, room(spec)).and_then(|small| small.now((track.uuid_hi, track.uuid_lo), on, spec)) {
                Some(found) => found,
                None => self.tune_now(id, on, spec)?,
            };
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
        self.settle();
        let _turn = agents::person();
        self.engine.tune_start(&self.path, at, layer, reach, spec)
    }
    /// What the meanders from there to `to` come to.
    pub fn tune_lead(&mut self, start: &Tuned, to: XY, spec: &TuneSpec) -> Result<Tuned, String> {
        self.settle();
        let _turn = agents::person();
        let pattern = spec.pattern(tuning::DRAFT, start.from, to);
        let key = self.engine.uuid(start.track).ok().and_then(|u| uuid_words(&u));
        let near = Beside::find(self.engine.handle(), self.engine.revision(), &start.net, &start.layer, room(spec));
        match near.zip(key).and_then(|(small, key)| small.lead(start, key, &pattern)) {
            Some(out) => Ok(out),
            None => self.engine.tune_lead(start, &pattern),
        }
    }
    /// The same for one that is on the board, with other settings or ends.
    pub fn retune_lead(&mut self, ids: &[u64], pattern: &str) -> Result<Tuned, String> {
        self.settle();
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
