//! Differential pairs on a real board: finding the other half, leaving and reaching pads side by
//! side, and asking the engine whether both traces clear what is there.
use super::board_edits::Batch;
use super::pair_gateways as gates;
use super::routing::{Joining, Sizes};
use super::*;
use crate::editors::pair::*;
use crate::editors::tools::{Half, Pushed, Span, Way, elbow45};

#[path = "board_index.rs"]
pub(super) mod board_index;

/// A way off two pads that clears the board: where the traces are side by side, heading `dir`.
#[derive(Clone, Debug)]
struct Fan {
    at: XY,
    dir: XY,
    /// Without pushing anything.
    clear: bool,
}
/// The ways off the pads last asked about, so the cursor can move freely, and what was looked up on the board.
#[derive(Default)]
pub(super) struct Fans(Vec<(String, Vec<Fan>)>, Option<(String, PairLead)>, PadCache, board_index::Lookup, Legs);

/// Whether single legs of the traces are clear, so that what many ways have in common is asked about once. By their net,
/// layer, width, drill and ends, for one revision and one set of rules.
#[derive(Default)]
struct Legs {
    about: u64,
    clear: std::collections::HashMap<(String, String, [i64; 6]), bool>,
    /// How long the questions would have taken whose answers were known without asking. A search that ends after
    /// some time counts it, and so looks at as many ways as when it asks them all.
    saved: std::time::Duration,
    /// How long the last one took.
    one: std::time::Duration,
}
/// When a search began, and what was saved up to then.
type Watch = (std::time::Instant, std::time::Duration);

/// How far a line runs straight before it bends.
const STUBS: [f64; 3] = [0., 1., 2.];
/// How many ways are checked against the board for each place of the cursor.
const TRIES: usize = 12;
/// How many ways round are looked for.
const WALKS: usize = 4;
const PATIENCE: std::time::Duration = std::time::Duration::from_millis(60);

struct Ask<'a> {
    nets: &'a Two<String>,
    layer: &'a str,
    sizes: PairSizes,
    /// The vias that it ends on.
    span: Option<&'a Span>,
    before: &'a Before,
    /// What the board asks for from a hole to copper and to another hole, and the rules from one via of the pair to the other.
    holes: [f64; 3],
}

fn sizes_of(s: PairSizes) -> Sizes {
    Sizes { width: s.width, via: s.via, drill: s.drill }
}
fn far(a: XY, b: XY) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[derive(Default)]
struct PadCache {
    revision: u64,
    pads: std::collections::HashMap<usize, super::pads::Look>,
}

/// Minimum translation of a circular head out of a rounded rectangle, in pad coordinates.
fn pad_force(point: XY, size: XY, corner: f64, reach: f64) -> Option<XY> {
    let half = size.map(|v| (v / 2. - corner).max(0.));
    let delta = [0, 1].map(|k| point[k].abs() - half[k]);
    let out = delta.map(|v| v.max(0.));
    let distance = out[0].hypot(out[1]);
    let radius = reach + corner;
    if distance >= radius {
        return None;
    }
    if distance > 0. {
        return Some([0, 1].map(|k| (out[k] * (radius / distance - 1.)).copysign(point[k])));
    }
    let axis = usize::from(delta[1] > delta[0]);
    let mut force = [0.; 2];
    force[axis] = (radius - delta[axis]).copysign(point[axis]);
    Some(force)
}

/// PNS walks the virtual head cumulatively, but applies only the strongest
/// single displacement to the original cursor. Equal forces keep the first.
fn pushed_head(at: XY, mut obstacle: impl FnMut(XY) -> Option<(usize, XY)>) -> XY {
    let mut pos = at;
    let mut force = [0.; 2];
    let mut seen = Vec::new();
    for _ in 0..40 {
        let Some((id, next)) = obstacle(pos) else { break };
        if seen.contains(&id) {
            break;
        }
        seen.push(id);
        if dot(next, next) > dot(force, force) {
            force = next;
        }
        pos = plus(pos, force, 1.);
    }
    if seen.len() == 40 { at } else { snapped(plus(at, force, 1.)) }
}

impl Doc {
    fn via_head(&mut self, ask: &Ask, span: &Span, at: XY) -> R<XY> {
        use super::pads::{self, Look, Place};
        use super::board_edits::rotate_ccw;
        if self.fans.2.revision != self.rev {
            self.fans.2 = PadCache { revision: self.rev, ..PadCache::default() };
        }
        let layers: Vec<_> = self.spanned(span)?.into_iter().map(|(_, name)| name.to_owned()).collect();
        let copper = self.copper_names();
        let radius = span.size + between_vias(&ask.sizes, ask.holes) / 2.;
        let clearance = self.rules.clearance();
        Ok(pushed_head(at, |pos| {
            let margin = radius + clearance;
            let near = self.pads_about(pos.map(|v| (v * 1e6).round() as i64), (margin * 1e6).ceil() as i64 + 1).unwrap_or_default();
            for i in near.into_iter().map(|i| i as usize) {
                let t = &self.items[i];
                if pos[0] < mm(t.x0) - margin || pos[0] > mm(t.x1) + margin ||
                   pos[1] < mm(t.y0) - margin || pos[1] > mm(t.y1) + margin {
                    continue;
                }
                if !self.fans.2.pads.contains_key(&i) {
                    let Ok((_, n, fp)) = self.pad_in_file(i) else { continue };
                    let (Some(pad), Ok(place)) = (fp.all("pad").nth(n), Place::of(&fp)) else { continue };
                    let mut look = Look::read(pad, &place, &copper);
                    look.angle += place.turn;
                    self.fans.2.pads.insert(i, look);
                }
                let pad = &self.fans.2.pads[&i];
                if ask.nets.contains(&pad.net) || pad.copper == pads::NONE {
                    continue;
                }
                let local = rotate_ccw([0.; 2], -pad.angle)(plus(pos, pad.at, -1.));
                let mut strongest = [0.; 2];
                for layer in &layers {
                    if pad.copper.ends_with(".Cu") && !pad.copper.split_whitespace().any(|l| l == layer) {
                        continue;
                    }
                    let inner = !matches!(layer.as_str(), "F.Cu" | "B.Cu");
                    let index = pad.layers.iter().position(|(l, _)| l == layer || inner && l == pads::INNER);
                    let face = pad.face(index.map_or(0, |n| n + 1));
                    let small = face.size[0].min(face.size[1]);
                    let corner = match face.shape {
                        pads::RECT => 0.,
                        pads::ROUNDED => small * face.radius.clamp(0., 0.5),
                        pads::OVAL | pads::CIRCLE => small / 2.,
                        _ => continue,
                    };
                    let reach = radius + pad.clearance.filter(|v| *v > 0.).unwrap_or(clearance);
                    if let Some(f) = pad_force(plus(local, face.offset, -1.), face.size, corner, reach) {
                        let f = snapped(rotate_ccw([0.; 2], pad.angle)(f));
                        if dot(f, f) > dot(strongest, strongest) {
                            strongest = f;
                        }
                    }
                }
                if strongest != [0.; 2] {
                    return Some((i, strongest));
                }
            }
            None
        }))
    }

    /// The shortest way out of pad `i` for something round at `pos`. From its very middle it is to the left or down, as in KiCad.
    pub(super) fn pad_way_off(&mut self, i: usize, pos: XY, layers: &[String]) -> R<Option<XY>> {
        use super::board_edits::rotate_ccw;
        use super::pads::{self, Look, Place};
        let (_, n, fp) = self.pad_in_file(i)?;
        let Some(pad) = fp.all("pad").nth(n) else { return Ok(None) };
        let place = Place::of(&fp)?;
        let mut look = Look::read(pad, &place, &self.copper_names());
        look.angle += place.turn;
        let inside = rotate_ccw([0.; 2], -look.angle);
        for layer in layers {
            if look.copper.ends_with(".Cu") && !look.copper.split_whitespace().any(|l| l == layer) {
                continue;
            }
            let inner = !matches!(layer.as_str(), "F.Cu" | "B.Cu");
            let index = look.layers.iter().position(|(l, _)| l == layer || inner && l == pads::INNER);
            let face = look.face(index.map_or(0, |n| n + 1));
            let small = face.size[0].min(face.size[1]);
            let corner = match face.shape {
                pads::RECT => 0.,
                pads::ROUNDED => small * face.radius.clamp(0., 0.5),
                pads::OVAL | pads::CIRCLE => small / 2.,
                _ => return Ok(None),
            };
            let local = plus(inside(plus(pos, look.at, -1.)), face.offset, -1.);
            let local = [0, 1].map(|k| if local[k].abs() > 1e-6 { local[k] } else { [-1e-9, 1e-9][k] });
            // Far enough that there is a way out from anywhere.
            let out = pad_force(local, face.size, corner, 1e3).map(rotate_ccw([0.; 2], look.angle));
            return Ok(out.map(|f| { let l = f[0].hypot(f[1]); f.map(|v| v / l) }));
        }
        Ok(None)
    }

    pub(super) fn pair_start(&mut self, path: &Path, at: XY, grid: Option<XY>, layer: &str, reach: Joining) -> R<PairStart> {
        let picked = self.picked(at, grid, Some(layer), false, &reach, None)?;
        let start = self.route_start(path, at, grid, layer, reach)?;
        let running = self.running_pair(&start, at)?;
        let (other, positive) = partner(&start.net).ok_or_else(|| {
            format!("{} is not half of a pair. Pairs are named with + and -, or P and N, at the end", start.net)
        })?;
        let found = match picked {
            Some(picked) => self.halves(&picked)?.map(|h| h.at),
            None => None,
        };
        let Some([own, mate]) = found else {
            let known = !self.looked_up()?.of_net(&other).is_empty();
            return Err(if known {
                format!("{other} has nothing to start from together with this. Start both at a pad, a via or a loose end, or on a straight track that has the other beside it")
            } else {
                format!("{} is not half of a pair: there is no {other} on this board", start.net)
            });
        };
        let mut out = PairStart {
            nets: [start.net.clone(), other.clone()],
            at: [own, mate],
            layer: start.layer,
            via_size: start.via_size,
            via_drill: start.via_drill,
            micro: start.micro,
            running,
            ..PairStart::default()
        };
        if !positive {
            out.nets.swap(0, 1);
            out.at.swap(0, 1);
        }
        let project = path.with_extension("kicad_pro");
        if project.is_file() {
            let class = dispatch("pcb.query_netclass", &serde_json::json!({ "project": project, "net": start.net }))?;
            let size = |k: &str| class[k].as_i64().filter(|&v| v > 0).map(mm);
            out.width = size("diff_pair_width_nm");
            out.gap = size("diff_pair_gap_nm");
        }
        if let Some(ruled) = self.ruled_sizes(&start.net, Some(&other), &out.layer, start.at, false, None)? {
            (out.width, out.gap) = (ruled.pair_width, ruled.pair_gap);
        }
        Ok(out)
    }

    /// Whether these traces, and the vias they end on, keep off what was drawn of the pair before:
    /// the board does not have that yet. Copper of its own net may touch, but no two holes.
    fn keeps_off(&self, ask: &Ask, vias: Option<Two>, traces: &Two<Vec<XY>>) -> R<bool> {
        let PairSizes { width, gap, .. } = ask.sizes;
        let [hole, holes, _] = ask.holes;
        if vias.is_none() && ask.before == &Before::default() {
            return Ok(true);
        }
        // From the middle of a via to the edge of what is beside it.
        let room = |s: &Span| (s.size / 2. + gap).max(s.drill / 2. + hole) - 3e-6;
        let off = |at: &Two, run: &Two<Vec<XY>>| (0..2).map(|i| apart(&[at[i], at[i]], &run[1 - i])).fold(f64::MAX, f64::min);
        let layers = |s: &Span| -> R<Vec<String>> { Ok(self.spanned(s)?.iter().map(|l| l.1.to_owned()).collect()) };
        let new = match vias.zip(ask.span) {
            Some((at, span)) => Some((at, span, layers(span)?)),
            None => None,
        };
        if new.as_ref().is_some_and(|(at, span, _)| {
            nearer(at[0], at[1], span.size + between_vias(&ask.sizes, ask.holes) - 2e-6)
                || off(at, traces) < room(span) + width / 2.
        }) {
            return Ok(false);
        }
        for (at, span) in &ask.before.vias {
            let on = layers(span)?;
            if on.iter().any(|l| l == ask.layer) && off(at, traces) < room(span) + width / 2. {
                return Ok(false);
            }
            let Some((to, other, _)) = new.as_ref().filter(|n| n.2.iter().any(|l| on.contains(l))) else { continue };
            // The hole of either keeps off the copper of the other, and off its hole.
            let copper = (room(span) + other.size / 2.).max(room(other) + span.size / 2.);
            // Only two holes that are both made by laser may be closer, as in KiCad.
            let drills = if span.micro && other.micro { 0. } else { (span.drill + other.drill) / 2. + holes };
            for i in 0..2 {
                if far(at[i], to[1 - i]) < copper || at.iter().any(|a| nearer(*a, to[i], drills)) {
                    return Ok(false);
                }
            }
        }
        for (layer, was, sizes) in &ask.before.traces {
            if layer == ask.layer && (0..2).any(|i| apart(&was[i], &traces[1 - i]) < (width + sizes.width) / 2. + gap - 3e-6) {
                return Ok(false);
            }
            if new.as_ref().is_some_and(|(at, span, on)| on.contains(layer) && off(at, was) < room(span) + sizes.width / 2.) {
                return Ok(false);
            }
        }
        Ok(true)
    }
    /// `Ask::holes` for a pair that ends on two of `vias` at `at`.
    fn via_rules(&mut self, nets: &Two<String>, layer: &str, vias: Option<&Span>, at: XY) -> R<[f64; 3]> {
        let [copper, hole] = self.hole_rules();
        let ruled = match vias {
            Some(span) => self.ruled_sizes(&nets[0], Some(&nets[1]), layer, at, false, Some(span))?,
            None => None,
        };
        Ok([copper, hole, ruled.and_then(|r| r.via_gap).unwrap_or(0.)])
    }
    fn hole_rules(&self) -> [f64; 2] {
        let project: Value = serde_json::from_str(self.rules.texts().0).unwrap_or(Value::Null);
        // A quarter of a millimetre for each, as in KiCad, where the project does not say.
        ["min_hole_clearance", "min_hole_to_hole"].map(|key| project.pointer(&format!("/board/design_settings/rules/{key}")).and_then(Value::as_f64).unwrap_or(0.25))
    }

    fn pair_clear(&mut self, ask: &Ask, traces: &Two<Vec<XY>>) -> R<bool> {
        if !self.keeps_off(ask, None, traces)? {
            return Ok(false);
        }
        let mask = self.mask(ask.layer)?;
        for (net, run) in ask.nets.iter().zip(traces) {
            let legs = self.legs(run, ask.sizes.width, mask)?;
            if !self.clear(net, &legs, ask.sizes.drill)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// What gives way to both traces, and the vias they end on.
    fn pair_push(&mut self, ask: &Ask, traces: &Two<Vec<XY>>, vias: Option<Two>) -> R<Option<Vec<Pushed>>> {
        if !self.keeps_off(ask, vias, traces)? || !self.holes_fit(ask, vias)? {
            return Ok(None);
        }
        let mask = self.mask(ask.layer)?;
        let mut paths = [vec![], vec![]];
        for i in 0..2 {
            paths[i] = self.legs(&traces[i], ask.sizes.width, mask)?;
            if let Some(at) = vias {
                paths[i].push(match ask.span {
                    Some(span) if self.sort(span)?.is_some() => self.span_copper(at[i], span)?,
                    _ => self.via(at[i], ask.sizes.via)?,
                });
            }
        }
        self.push_aside(&[(&ask.nets[0], &paths[0]), (&ask.nets[1], &paths[1])], ask.sizes.drill, &[])
    }

    /// The nearest clear way off two pads in each of the eight directions.
    fn fans(&mut self, ask: &Ask, ends: Two, way: Way) -> R<Vec<Fan>> {
        let key = format!("{} {:?} {way:?} {ends:?} {} {:?} {:?}", self.rev, ask.nets, ask.layer, ask.sizes, ask.before);
        if let Some(known) = self.fans.0.iter().find(|f| f.0 == key) {
            return Ok(known.1.clone());
        }
        let half = ask.sizes.pitch() / 2.;
        let from = middle(ends);
        let mut out = vec![];
        for i in 0..8 {
            let angle = f64::from(i) * std::f64::consts::FRAC_PI_4;
            let dir = [angle.cos(), angle.sin()];
            let off = [ends[0][0] - from[0], ends[0][1] - from[1]];
            let (ahead, across) = (dot(off, dir).abs(), dot(off, left(dir)));
            // One pad behind the other: no side to be on.
            if across.abs() < 0.3 * (ahead + across.abs()) {
                continue;
            }
            let least = ahead + (across.abs() - half).abs();
            let mut blocked = None;
            for more in [0., 0.15, 0.3, 0.5, 0.8, 1.2, 1.8, 2.5] {
                let at = plus(from, dir, least + more);
                let n = plus([0.; 2], left(dir), half * across.signum());
                let side = [plus(at, n, 1.), plus(at, n, -1.)];
                let Some(runs) = fan(ends, side, ask.sizes.pitch()) else { continue };
                if way == Way::Free || self.pair_clear(ask, &runs)? {
                    out.push(Fan { at, dir, clear: true });
                    blocked = None;
                    break;
                }
                blocked = blocked.or(Some(Fan { at, dir, clear: false }));
            }
            out.extend(blocked.filter(|_| way == Way::Shove));
        }
        if self.fans.0.len() > 7 {
            self.fans.0.remove(0);
        }
        self.fans.0.push((key, out.clone()));
        Ok(out)
    }

    /// The way on from `corners` to `to`, or onto pads of both nets near `raw`. With `vias`, it
    /// ends on two of them instead.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pair_lead(
        &mut self, nets: &Two<String>, leg: &PairLeg, sizes: PairSizes, to: XY, raw: XY, straight: bool, way: Way, reach: &Joining, vias: Option<&Span>,
    ) -> R<PairLead> {
        // Vias of another kind have a size of their own.
        let sizes = vias.map_or(sizes, |s| PairSizes { via: s.size, drill: s.drill, ..sizes });
        let holes = self.via_rules(nets, &leg.layer, vias, to)?;
        self.follow_legs();
        let lead = self.pair_lead_to(nets, leg, sizes, to, raw, straight, way, reach, vias, holes)?;
        if lead.clear || way == Way::Free {
            return Ok(lead);
        }
        let ask = Ask { nets, layer: &leg.layer, sizes, span: vias, before: &leg.before, holes };
        if let Some(end) = lead.end.filter(|_| vias.is_none()) {
            return Ok(self.finish_alone(&ask, leg, end)?.unwrap_or(lead));
        }
        if vias.is_some() {
            let began = std::time::Instant::now();
            for near in around(to) {
                let other = self.pair_lead_to(nets, leg, sizes, near, raw, straight, way, reach, vias, holes)?;
                if other.clear {
                    return Ok(other);
                }
                if began.elapsed() > PATIENCE * 5 {
                    break;
                }
            }
            return Ok(lead);
        }
        // In a narrow place the grid may miss the middle.
        let near = self.beside_obstacles(&ask, to)?;
        let fresh = leg.corners.is_empty() && leg.alone.is_none();
        if fresh && !self.fans(&ask, leg.from, way)?.iter().any(|f| f.clear) {
            return Ok(self.start_alone(&ask, leg.from, near)?.unwrap_or(lead));
        }
        if far(near, to) > 1e-6 {
            let other = self.pair_lead_to(nets, leg, sizes, near, raw, straight, way, reach, vias, holes)?;
            if other.clear {
                return Ok(other);
            }
        }
        if fresh {
            return Ok(self.start_alone(&ask, leg.from, near)?.unwrap_or(lead));
        }
        let began = std::time::Instant::now();
        for moved in self.given_way(&ask, leg)? {
            if began.elapsed() > PATIENCE * 3 {
                break;
            }
            let other = self.pair_lead_to(nets, &moved, sizes, near, raw, straight, way, reach, vias, holes)?;
            if other.clear {
                return Ok(other);
            }
        }
        Ok(lead)
    }

    /// Whether no rule of the project's own is about the shape of tracks. What is clear is then so leg by leg, and not
    /// where any part of it is not.
    fn plain_rules(&self) -> bool {
        self.rules.texts().1.trim().is_empty()
    }
    /// Forget which legs are clear if the board or the rules are others than they were.
    fn follow_legs(&mut self) {
        use std::hash::{Hash, Hasher};
        let mut all = std::collections::hash_map::DefaultHasher::new();
        (self.h, self.rev, self.rules.texts(), self.rules.clearance().to_bits()).hash(&mut all);
        let now = all.finish();
        if self.fans.4.about != now {
            self.fans.4 = Legs { about: now, ..Legs::default() };
        }
    }
    fn watch(&self) -> Watch {
        (std::time::Instant::now(), self.fans.4.saved)
    }
    fn spent(&self, began: &Watch) -> std::time::Duration {
        began.0.elapsed() + self.fans.4.saved.saturating_sub(began.1)
    }
    /// `clear` for one of many questions of the same sort.
    fn clear_timed(&mut self, net: &str, path: &[Value], drill: f64) -> R<bool> {
        let began = std::time::Instant::now();
        let clear = self.clear(net, path, drill);
        self.fans.4.one = began.elapsed();
        clear
    }
    /// Whether this one leg of the trace on `net` is clear.
    fn leg_clear(&mut self, ask: &Ask, net: &str, a: XY, b: XY, mask: u64) -> R<bool> {
        let PairSizes { width, drill, .. } = ask.sizes;
        let key = (net.to_owned(), ask.layer.to_owned(), [units(width)?, units(drill)?, units(a[0])?, units(a[1])?, units(b[0])?, units(b[1])?]);
        if let Some(known) = self.fans.4.clear.get(&key).copied() {
            if !known {
                self.fans.4.saved += self.fans.4.one;
            }
            return Ok(known);
        }
        let clear = self.clear_timed(net, &self.legs(&[a, b], width, mask)?, drill)?;
        self.fans.4.clear.insert(key, clear);
        Ok(clear)
    }

    /// Each trace on its own between its pad and its side of the pair, which goes on along `on`
    /// from there. The shortest two that keep off each other.
    fn alone(&mut self, ask: &Ask, pads: Two, sides: Two, on: XY) -> R<Option<Two<Vec<XY>>>> {
        let mask = self.mask(ask.layer)?;
        let mut ways: Two<Vec<Vec<XY>>> = Default::default();
        let plain = self.plain_rules();
        for i in (0..2).filter(|_| plain) {
            let side = sides[i];
            // A dot within the round end of whatever arrives there: no way does if that has no room.
            let spot = self.legs(&[side, plus(side, [1., 0.], 1e-6)], ask.sizes.width - 2e-6, mask)?;
            if !self.clear_timed(&ask.nets[i], &spot, ask.sizes.drill)? {
                let ways = 2 + ways_beside(pads[i], side, on).len() as u32;
                self.fans.4.saved += self.fans.4.one * ways;
                return Ok(None);
            }
        }
        for i in 0..2 {
            for turn in [true, false] {
                let mut run = vec![pads[i]];
                run.extend(elbow45(pads[i], sides[i], turn));
                if arrives(&run, on) && self.clear(&ask.nets[i], &self.legs(&run, ask.sizes.width, mask)?, ask.sizes.drill)? {
                    ways[i].push(run);
                }
            }
            if ways[i].is_empty() {
                // Clear of its neighbours first, then over.
                for run in ways_beside(pads[i], sides[i], on) {
                    // Many of them leave the pad in the same way.
                    let rest = if plain { &run[1..] } else { &run[..] };
                    if plain && !self.leg_clear(ask, &ask.nets[i], run[0], run[1], mask)? {
                        continue;
                    }
                    if self.clear(&ask.nets[i], &self.legs(rest, ask.sizes.width, mask)?, ask.sizes.drill)? {
                        ways[i].push(run);
                        if ways[i].len() == 3 {
                            break;
                        }
                    }
                }
            }
            if ways[i].is_empty() {
                let whole = self.legs(&[pads[i], sides[i]], ask.sizes.width, mask)?;
                if let Some(way) = self.walk(&ask.nets[i], &whole, ask.sizes.drill, Some((3., 128)))? {
                    let mut run = vec![pads[i]];
                    run.extend(way);
                    if arrives(&run, on) && run.last().is_some_and(|l| far(*l, sides[i]) < 2e-6) {
                        run.pop();
                        run.push(sides[i]);
                        ways[i].push(run);
                    }
                }
            }
            if ways[i].is_empty() {
                return Ok(None);
            }
        }
        let least = ask.sizes.pitch().min(far(pads[0], pads[1])) - 2e-6;
        let mut best: Option<(f64, Two<Vec<XY>>)> = None;
        for p in &ways[0] {
            for n in &ways[1] {
                let cost = span(p) + span(n);
                if best.as_ref().is_none_or(|b| cost < b.0) && apart(p, n) >= least {
                    let both = [p.clone(), n.clone()];
                    if self.keeps_off(ask, None, &both)? {
                        best = Some((cost, both));
                    }
                }
            }
        }
        Ok(best.map(|b| b.1))
    }

    /// From pads with no way out side by side: each trace alone to `to`, or close by, where the
    /// pair begins.
    fn start_alone(&mut self, ask: &Ask, pads: Two, to: XY) -> R<Option<PairLead>> {
        let from = middle(pads);
        if far(from, to) < ask.sizes.pitch() {
            return Ok(None);
        }
        let key = format!("{} {:?} start {pads:?} {to:?} {} {:?} {:?}", self.rev, ask.nets, ask.layer, ask.sizes, ask.before);
        if let Some((_, lead)) = self.fans.1.as_ref().filter(|k| k.0 == key) {
            return Ok(Some(lead.clone()).filter(|l| l.clear));
        }
        let mut lead = self.start_from(ask, pads, to, PATIENCE * 4)?;
        let began = self.watch();
        for near in ring(to, 0.25).chain(ring(to, 0.5)) {
            if lead.is_some() || self.spent(&began) > PATIENCE * 8 {
                break;
            }
            lead = self.start_from(ask, pads, near, PATIENCE * 2)?;
        }
        self.fans.1 = Some((key, lead.clone().unwrap_or_default()));
        Ok(lead)
    }

    fn start_from(&mut self, ask: &Ask, pads: Two, to: XY, patience: std::time::Duration) -> R<Option<PairLead>> {
        let from = middle(pads);
        let ahead = toward(from, to).unwrap_or([1., 0.]);
        let mut ways: Vec<XY> = (0..8).map(|i| f64::from(i) * std::f64::consts::FRAC_PI_4).map(|a| [a.cos(), a.sin()]).collect();
        ways.retain(|d| dot(*d, ahead) > 0.3);
        ways.sort_by(|a, b| dot(*b, ahead).total_cmp(&dot(*a, ahead)));
        let began = self.watch();
        let mut best: Option<(f64, PairLead)> = None;
        for d in ways {
            if best.is_some() {
                break;
            }
            let n = plus([0.; 2], left(d), ask.sizes.pitch() / 2.);
            for side in [1., -1.] {
                if self.spent(&began) > patience {
                    break;
                }
                let at = [plus(to, n, side), plus(to, n, -side)];
                let Some(traces) = self.alone(ask, pads, at, d)? else { continue };
                let [p, n] = [span(&traces[0]), span(&traces[1])];
                let cost = p + n + (p - n).abs();
                if best.as_ref().is_none_or(|b| cost < b.0) {
                    best = Some((cost, PairLead { traces, clear: true, gathered: Some(at), ..PairLead::default() }));
                }
            }
        }
        Ok(best.map(|b| b.1))
    }

    /// `leg` with its last corner moved a little or left out, where the board has room for that.
    fn given_way(&mut self, ask: &Ask, leg: &PairLeg) -> R<Vec<PairLeg>> {
        let Some((last, before)) = leg.corners.split_last() else { return Ok(vec![]) };
        let mut lines: Vec<Vec<XY>> = vec![];
        for near in ring(*last, 0.25).chain(ring(*last, 0.5)) {
            // The first corner is the way off the pads, and stays.
            if let Some(b) = before.last() {
                lines.extend([true, false].map(|turn| [before, &elbow45(*b, near, turn)].concat()));
            }
        }
        if before.len() > 1 {
            lines.push(before.to_vec());
        }
        let mut out = vec![];
        for corners in lines {
            let moved = PairLeg { corners, ..leg.clone() };
            let Some(runs) = moved.traces(&moved.corners, None, ask.sizes.pitch()) else { continue };
            if self.pair_clear(ask, &runs)? {
                out.push(moved);
            }
        }
        Ok(out)
    }

    /// Onto pads the pair cannot reach side by side. When there is no way on from the last corner,
    /// the corner gives way a little: a click on the grid seldom hits the middle of a narrow place.
    fn finish_alone(&mut self, ask: &Ask, leg: &PairLeg, pads: Two) -> R<Option<PairLead>> {
        let key = format!("{} {:?} end {leg:?} {pads:?} {:?}", self.rev, ask.nets, ask.sizes);
        if let Some((_, lead)) = self.fans.1.as_ref().filter(|k| k.0 == key) {
            return Ok(Some(lead.clone()).filter(|l| l.clear));
        }
        let mut lead = self.finish_from(ask, leg, pads, PATIENCE * 6)?;
        if lead.is_none() {
            let began = self.watch();
            for moved in self.given_way(ask, leg)? {
                if self.spent(&began) > PATIENCE * 15 {
                    break;
                }
                lead = self.finish_from(ask, &moved, pads, PATIENCE * 3)?;
                if lead.is_some() {
                    break;
                }
            }
        }
        self.fans.1 = Some((key, lead.clone().unwrap_or_default()));
        Ok(lead)
    }

    /// Together as far as there is room, then each trace alone.
    fn finish_from(&mut self, ask: &Ask, leg: &PairLeg, pads: Two, patience: std::time::Duration) -> R<Option<PairLead>> {
        let pitch = ask.sizes.pitch();
        let (mask, wide) = (self.mask(ask.layer)?, ask.sizes.width + pitch);
        let goal = middle(pads);
        // Straight from its pads, it first has to come off them.
        let mut bases = vec![];
        if leg.corners.is_empty() {
            for f in self.fans(ask, leg.from, Way::Walk)? {
                bases.push(vec![f.at, plus(f.at, f.dir, 0.1)]);
            }
            bases.sort_by(|a, b| far(a[1], goal).total_cmp(&far(b[1], goal)));
            bases.truncate(3);
        } else {
            bases.push(leg.corners.clone());
        }
        let Some(last) = bases.first().and_then(|b| b.last()).copied() else {
            return Ok(None);
        };
        let began = self.watch();
        let mut best: Option<(f64, PairLead)> = None;
        // From where it is now, then from nearer and nearer the pads' edge outwards.
        let mut rings: Vec<Vec<XY>> = vec![];
        for r in [0.8, 1.2, 1.8, 2.6, 3.6, 5.] {
            let mut ring: Vec<XY> = (0..8)
                .map(|i| f64::from(i) * std::f64::consts::FRAC_PI_4)
                .map(|a| snapped([goal[0] + r * a.cos(), goal[1] + r * a.sin()]))
                .filter(|p| far(*p, last) > pitch)
                .collect();
            ring.sort_by(|a, b| far(*a, last).total_cmp(&far(*b, last)));
            rings.push(ring);
        }
        rings.push(vec![last]);
        for ring in rings {
            let mut walked = false;
            for at in ring {
                if self.spent(&began) > patience {
                    break;
                }
                let mut lines: Vec<Vec<XY>> = vec![];
                if far(at, last) < 1e-6 {
                    lines.extend(bases.iter().cloned());
                } else {
                    let spot = self.legs(&[at, plus(at, [1., 0.], 1e-3)], wide, mask)?;
                    if !self.clear(&ask.nets[0], &spot, ask.sizes.drill)? {
                        continue;
                    }
                    for base in &bases {
                        for turn in [true, false] {
                            lines.push([&base[..], &elbow45(base[base.len() - 1], at, turn)].concat());
                        }
                    }
                }
                // When no simple bend gets there, round what is in the way.
                let mut open = false;
                for line in &lines {
                    if let Some(runs) = leg.traces(line, None, pitch) {
                        open |= self.pair_clear(ask, &runs)?;
                    }
                }
                if !open && !walked && far(at, last) > pitch {
                    walked = true;
                    let whole = self.legs(&[last, at], wide, mask)?;
                    let way = self.walk(&ask.nets[0], &whole, ask.sizes.drill, Some((4., 256)))?;
                    if let Some(way) = way.filter(|w| w.last().is_some_and(|l| far(*l, at) < 2e-6)) {
                        lines = vec![[&bases[0][..], &way].concat()];
                    }
                }
                for line in lines {
                    let (Some(runs), Some(on)) = (leg.traces(&line, None, pitch), line.windows(2).last().and_then(|w| toward(w[0], w[1]))) else { continue };
                    if !self.pair_clear(ask, &runs)? {
                        continue;
                    }
                    let sides = [0, 1].map(|i| runs[i][runs[i].len() - 1]);
                    let Some(tails) = self.alone(ask, pads, sides, [-on[0], -on[1]])? else { continue };
                    let back = tails.map(|t| t.into_iter().rev().collect());
                    let Some(traces) = follow(&runs, &back, pitch) else { continue };
                    let [p, n] = [span(&traces[0]), span(&traces[1])];
                    let cost = p + n + (p - n).abs();
                    if best.as_ref().is_none_or(|b| cost < b.0) {
                        best = Some((cost, PairLead { traces, clear: true, end: Some(pads), ..PairLead::default() }));
                    }
                }
            }
            if best.is_some() {
                break;
            }
        }
        Ok(best.map(|b| b.1))
    }

    /// What KiCad's router has at these two places, the positive half first.
    fn prims(&self, ask: &Ask, at: Two) -> R<Option<gates::Ends>> {
        let nm = |p: XY| p.map(|v| (v * 1e6).round() as i64);
        let at = at.map(nm);
        if let Some((_, span)) = ask.before.vias.last().filter(|v| v.0.map(nm) == at) {
            return Ok(Some(gates::Ends { at, prims: [gates::Prim::Round((span.size * 1e6).round() as i64); 2] }));
        }
        let mask = self.layers.iter().find(|l| l.name == ask.layer).map(|l| l.id);
        let mut found = [None; 2];
        let board = self.looked_up()?;
        for (half, net) in ask.nets.iter().enumerate() {
            let p = at[half];
            // A pad or a via before a track, and the end of a track before a place along one.
            let mut best: Option<(u8, gates::Prim)> = None;
            for i in board.of_net(net).iter().map(|i| *i as usize) {
                let t = &self.items[i];
                if p[0] < t.x0 - 2 || p[0] > t.x1 + 2 || p[1] < t.y0 - 2 || p[1] > t.y1 + 2 {
                    continue;
                }
                let new = match t.kind {
                    KB_ITEM_PAD => self.pad_prim(i, p, ask.layer)?.map(|s| (0, s)),
                    KB_ITEM_VIA if [t.at_x, t.at_y] == p => Some((1, gates::Prim::Round(t.x1 - t.x0))),
                    KB_ITEM_TRACK if Some(t.layer) == mask => self.ends_of(*t)?.map(|r| {
                        let [a, b] = [r.a, r.b].map(nm);
                        (if a == p || b == p { 2 } else { 3 }, gates::Prim::Track(a, b, (r.width * 1e6).round() as i64))
                    }),
                    _ => None,
                };
                best = [best, new].into_iter().flatten().min_by_key(|b| b.0);
            }
            found[half] = best.map(|b| b.1);
        }
        Ok(found[0].zip(found[1]).map(|(p, n)| gates::Ends { at, prims: [p, n] }))
    }
    fn pad_prim(&self, i: usize, at: [i64; 2], layer: &str) -> R<Option<gates::Prim>> {
        use super::pads::{self, Look, Place};
        let (_, n, fp) = self.pad_in_file(i)?;
        let Some(pad) = fp.all("pad").nth(n) else { return Ok(None) };
        let place = Place::of(&fp)?;
        let mut look = Look::read(pad, &place, &self.copper_names());
        look.angle += place.turn;
        if look.at.map(|v| (v * 1e6).round() as i64) != at {
            return Ok(None);
        }
        let inner = !matches!(layer, "F.Cu" | "B.Cu");
        let index = look.layers.iter().position(|(l, _)| l == layer || inner && l == pads::INNER);
        let face = look.face(index.map_or(0, |n| n + 1));
        let nm = |v: f64| (v * 1e6).round() as i64;
        let [w, h] = face.size;
        Ok(Some(match face.shape {
            pads::CIRCLE => gates::Prim::Round(nm(w)),
            pads::OVAL if w == h => gates::Prim::Round(nm(w)),
            pads::OVAL => gates::Prim::Oval(nm(w.min(h)), nm(w.max(h)) - nm(w.min(h))),
            pads::RECT | pads::ROUNDED => {
                let (s, c) = look.angle.to_radians().sin_cos();
                gates::Prim::Box([nm(w * c.abs() + h * s.abs()), nm(w * s.abs() + h * c.abs())])
            }
            // Any other shape by the room it takes.
            _ => {
                let t = self.items[i];
                gates::Prim::Box([t.x1 - t.x0, t.y1 - t.y0])
            }
        }))
    }

    /// KiCad's own way where nothing stands in it, or where what does can be pushed aside.
    #[allow(clippy::too_many_arguments)]
    fn straight_there(&mut self, ask: &Ask, leg: &PairLeg, to: XY, end: Option<Two>, middle: bool, diagonal: bool, way: Way) -> R<Option<PairLead>> {
        let nm = |v: f64| (v * 1e6).round() as i64;
        let place = |p: XY| p.map(nm);
        let s = ask.sizes;
        let drawn = if leg.corners.is_empty() { leg.alone.clone() } else { leg.traces(&leg.corners, None, s.pitch()) };
        let start = match &drawn {
            // From the last pieces of what is drawn.
            Some(runs) => {
                let last = runs.each_ref().map(|r| match r[..] {
                    [.., a, b] => Some((place(b), gates::Prim::Track(place(a), place(b), nm(s.width)))),
                    _ => None,
                });
                let [Some(p), Some(n)] = last else { return Ok(None) };
                gates::Ends { at: [p.0, n.0], prims: [p.1, n.1] }
            }
            None if !leg.corners.is_empty() => return Ok(None),
            None => match self.prims(ask, leg.from)? {
                Some(start) => start,
                None => return Ok(None),
            },
        };
        let dims = gates::Dims {
            width: nm(s.width), gap: nm(s.gap), via: nm(s.via), via_gap: nm(between_vias(&s, ask.holes)), clearance: nm(self.rules.clearance()),
        };
        let target = match end {
            Some(end) => match self.prims(ask, end)? {
                Some(there) => Some(there),
                None => return Ok(None),
            },
            None => None,
        };
        let vias = ask.span.is_some();
        let goal = match &target {
            Some(there) => gates::Goal::On(there, vias),
            None => gates::Goal::Cursor { at: place(to), vias, middle },
        };
        let Some(mut lines) = gates::route(dims, &start, &goal, diagonal) else { return Ok(None) };
        // Two bends that became one can leave a corner twice, which the engine does not take.
        let mms = |c: &gates::Chain| -> Vec<XY> {
            let mut c = c.clone();
            c.dedup();
            c.iter().map(|p| p.map(|v| v as f64 / 1e6)).collect()
        };
        let bare = Ask { span: None, ..*ask };
        if way != Way::Free {
            let mut failed = None;
            gates::smooth(&dims, &mut lines, |both| {
                self.pair_clear(&bare, &both.each_ref().map(&mms)).unwrap_or_else(|e| {
                    failed = Some(e);
                    false
                })
            });
            if let Some(e) = failed {
                return Err(e);
            }
        }
        let new = lines.each_ref().map(mms);
        if new.iter().any(|r| r.len() < 2) {
            return Ok(None);
        }
        let traces = match &drawn {
            Some(runs) => [0, 1].map(|i| crate::editors::tools::simplify(&[&runs[i][..], &new[i][1..]].concat())),
            None => new,
        };
        let last = traces.each_ref().map(|r| r[r.len() - 1]);
        let there = if vias { Some(last) } else { end };
        let lead = PairLead { corners: vec![], clear: true, end: there, gathered: there.is_none().then_some(last), pushed: vec![], traces };
        let holes = there.filter(|_| vias);
        if way == Way::Free || self.pair_clear(ask, &lead.traces)? && self.vias_fit(ask, holes, &lead.traces)? {
            return Ok(Some(lead));
        }
        if way == Way::Shove {
            return Ok(self.pair_push(ask, &lead.traces, holes)?.map(|pushed| PairLead { pushed, ..lead }));
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    fn pair_lead_to(
        &mut self, nets: &Two<String>, leg: &PairLeg, sizes: PairSizes, to: XY, raw: XY, straight: bool, way: Way, reach: &Joining, vias: Option<&Span>, holes: [f64; 3],
    ) -> R<PairLead> {
        let ask = Ask { nets, layer: &leg.layer, sizes, span: vias, before: &leg.before, holes };
        let pitch = sizes.pitch();
        let (mut to, mut end, mut middle_of) = (to, None, false);
        if let Some(picked) = self.pair_end(nets, &leg.layer, vias.is_some(), raw, to, sizes.gap, reach)? {
            // Tracks cannot finish on their own start. A layer change can
            // still use that pair as the centre for a new pair of vias.
            let at_start = |p: &XY| leg.from.iter().any(|q| far(*p, *q) < 1e-6);
            let there = self.halves(&picked)?.filter(|h| {
                !h.at.iter().any(at_start) || vias.is_some() && way == Way::Shove && h.at.iter().all(at_start)
            });
            if let Some(there) = there {
                // A nonparallel pair can be a direct target, but two new
                // vias cannot share its anchors if their rings would overlap.
                let tight = nearer(there.at[0], there.at[1], sizes.via + between_vias(&sizes, holes));
                if vias.is_some() && (there.alike || way == Way::Shove && (tight || there.at.iter().all(at_start))) {
                    // New vias go about the middle of the two, with half a nanometre rounded away from zero as in KiCad.
                    middle_of = true;
                    to = [0, 1].map(|k| (((there.at[0][k] + there.at[1][k]) * 1e6).round() / 2.).round() / 1e6);
                } else {
                    end = Some(if picked.net == nets[0] { there.at } else { [there.at[1], there.at[0]] });
                }
            }
        }
        if let Some(span) = vias.filter(|_| way == Way::Shove && end.is_none()) {
            to = self.via_head(&ask, span, to)?;
        }
        if let Some(lead) = self.straight_there(&ask, leg, to, end, middle_of, !straight, way)? {
            return Ok(lead);
        }
        let stub = |f: &Fan, k: f64| {
            let mut run = vec![f.at];
            if k > 0. {
                run.push(plus(f.at, f.dir, k * pitch));
            }
            run
        };
        // Everything it can start with, and everything it can end with.
        let starts: Vec<Vec<XY>> = if leg.corners.is_empty() {
            let fans = self.fans(&ask, leg.from, way)?;
            fans.iter().flat_map(|f| STUBS.map(|k| stub(f, k))).collect()
        } else {
            vec![leg.corners.clone()]
        };
        let ends: Vec<Vec<XY>> = match end {
            Some(ends) => {
                let fans = self.fans(&ask, ends, way)?;
                fans.iter().flat_map(|f| STUBS.map(|k| stub(f, k).into_iter().rev().collect())).collect()
            }
            None => vec![vec![to]],
        };
        let between = between_vias(&sizes, holes);
        let shape = |line: &[XY]| -> Option<(Two<Vec<XY>>, Option<Two>)> {
            // It leaves its pads the way it came off them.
            let mut line = line.to_vec();
            let there = if vias.is_some() && end.is_none() {
                let [.., a, b] = line[..] else { return None };
                let d = toward(a, b)?;
                let half = (sizes.via + between) / 2.;
                // The vias are on either side of its end, as in KiCad, and the traces turn off to them before that. Where
                // the last piece has no room for this they are a little further on.
                let turn = (half - pitch / 2.).max(0.);
                let room = far(a, b) > turn + pitch / 2.;
                let centre = if room { b } else { plus(b, d, turn) };
                if room {
                    *line.last_mut()? = plus(b, d, -turn);
                }
                let from = [leg.from[0][0] - leg.from[1][0], leg.from[0][1] - leg.from[1][1]];
                let side = dot(from, left(toward(line[0], line[1])?)).signum();
                let n = plus([0.; 2], left(d), side * half);
                Some([plus(centre, n, 1.), plus(centre, n, -1.)].map(snapped))
            } else {
                end
            };
            Some((leg.traces(&line, there, pitch)?, there))
        };
        let mut found: Vec<(f64, Vec<XY>, Two<Vec<XY>>, Option<Two>)> = vec![];
        for a in &starts {
            for b in &ends {
                for turn in [straight, !straight] {
                    let mut line = a.clone();
                    line.extend(elbow45(*a.last().unwrap_or(&to), b[0], turn));
                    line.extend(&b[1..]);
                    // The first bend belongs after the pads, not at them.
                    if leg.corners.is_empty() && line.len() > 1 {
                        let off = toward(middle(leg.from), line[0]);
                        if let (Some(off), Some(d)) = (off, toward(line[0], line[1])) {
                            if dot(off, d) < 0.999 {
                                continue;
                            }
                        }
                    }
                    if let (Some(ends), [.., y, z]) = (end, &line[..]) {
                        if let (Some(d), Some(off)) = (toward(*y, *z), toward(*z, middle(ends))) {
                            if dot(off, d) < 0.999 {
                                continue;
                            }
                        }
                    }
                    if let Some((runs, there)) = shape(&line) {
                        let (p, n) = (span(&runs[0]), span(&runs[1]));
                        let bends = crate::editors::tools::simplify(&line).len() as f64;
                        // Short first, then few bends and equal lengths. The person's posture breaks a tie.
                        let cost = (p + n) / 2. + 0.3 * bends + 0.5 * (p - n).abs() + if turn == straight { 0. } else { 0.2 };
                        found.push((cost, line, runs, there));
                    }
                }
            }
        }
        // At short range there may be no common straight section between the
        // start and the two vias. PNS also tries all eight via orientations.
        let short = far(middle(leg.from), to) <= far(leg.from[0], leg.from[1]) + sizes.via + between + pitch;
        if short && way == Way::Shove && vias.is_some() && end.is_none() && leg.corners.is_empty() && leg.alone.is_none() {
            let half = (sizes.via + between) / 2.;
            for i in 0..8 {
                let (s, c) = (f64::from(i) * std::f64::consts::FRAC_PI_4).sin_cos();
                let at = [half, -half].map(|k| snapped(plus(to, [c, s], k)));
                let Some(runs) = fan(leg.from, at, pitch) else { continue };
                // Like the coupled candidates, a blocked preview remains visible.
                // Both vias_fit and pair_push check keeps_off before accepting it.
                if runs.iter().any(|r| r.len() < 2) {
                    continue;
                }
                let (p, n) = (span(&runs[0]), span(&runs[1]));
                // Prefer coupled approaches over two independent elbows.
                found.push((p.max(n) + 1.2, vec![], runs, Some(at)));
            }
        }
        // Prefer an approach with room to spread the vias without shifting their centre.
        let shifted = |at: Option<Two>| vias.is_some() && end.is_none() && at.is_some_and(|v| far(middle(v), to) > 1e-6);
        // On a layer change centred on the start, the shortest elbows
        // put the new drills almost on top of the old anchors. Prefer the
        // orientation with most room for both holes before comparing length.
        let centred = way == Way::Shove && vias.is_some() && leg.corners.is_empty() && far(middle(leg.from), to) < 1e-6;
        let separation = |at: Option<Two>| {
            at.into_iter().flatten().flat_map(|p| leg.from.map(|q| far(p, q))).fold(f64::MAX, f64::min)
        };
        found.sort_by(|a, b| {
            shifted(a.3).cmp(&shifted(b.3))
                .then_with(|| if centred { separation(b.3).total_cmp(&separation(a.3)) } else { std::cmp::Ordering::Equal })
                .then_with(|| a.0.total_cmp(&b.0))
        });
        // Different ways off the pads can come to the same traces. Each is tried once.
        let mut seen: Vec<Two<Vec<XY>>> = vec![];
        found.retain(|f| !seen.contains(&f.2) && { seen.push(f.2.clone()); true });
        let kept = leg.corners.len();
        let lead = |(_, line, traces, there): (f64, Vec<XY>, Two<Vec<XY>>, Option<Two>), clear| PairLead {
            corners: line,
            traces,
            clear,
            end: there,
            gathered: None,
            pushed: vec![],
        };
        if found.is_empty() {
            return Ok(PairLead { end, ..PairLead::default() });
        }
        if way == Way::Free {
            return Ok(lead(found.remove(0), true));
        }
        for i in 0..found.len().min(TRIES) {
            if self.pair_clear(&ask, &found[i].2)? && self.vias_fit(&ask, found[i].3.filter(|_| vias.is_some()), &found[i].2)? {
                return Ok(lead(found.swap_remove(i), true));
            }
        }
        if way == Way::Shove {
            let began = std::time::Instant::now();
            for i in 0..found.len().min(TRIES) {
                if began.elapsed() > PATIENCE * 4 {
                    break;
                }
                if let Some(pushed) = self.pair_push(&ask, &found[i].2, found[i].3.filter(|_| vias.is_some()))? {
                    return Ok(PairLead { pushed, ..lead(found.swap_remove(i), true) });
                }
            }
        }
        // Round what is in the way, as one wide track between places where that has room.
        let mask = self.mask(&leg.layer)?;
        let wide = sizes.width + pitch;
        let mut ways_out = vec![];
        if kept == 0 {
            for f in self.fans(&ask, leg.from, way)?.into_iter().filter(|f| f.clear) {
                ways_out.extend(self.open(&ask, &f, wide)?);
            }
        } else {
            ways_out.push(leg.corners.clone());
        }
        let mut ways_in = vec![];
        match end {
            Some(ends) => {
                for f in self.fans(&ask, ends, way)?.into_iter().filter(|f| f.clear) {
                    ways_in.extend(self.open(&ask, &f, wide)?.map(|w| w.into_iter().rev().collect::<Vec<_>>()));
                }
            }
            None => ways_in.push(vec![to]),
        }
        let mut both: Vec<(&Vec<XY>, &Vec<XY>)> = ways_out.iter().flat_map(|a| ways_in.iter().map(move |b| (a, b))).collect();
        let reachable = |p: &(&Vec<XY>, &Vec<XY>)| far(p.0[p.0.len() - 1], p.1[0]);
        both.retain(|p| reachable(p) > pitch);
        both.sort_by(|p, q| reachable(p).total_cmp(&reachable(q)));
        let began = std::time::Instant::now();
        for (a, b) in both.into_iter().take(if end.is_some() { WALKS * 3 } else { WALKS }) {
            // The cursor is waiting. Over pads it is worth more.
            if began.elapsed() > PATIENCE * if end.is_some() { 4 } else { 1 } {
                break;
            }
            let whole = self.legs(&[a[a.len() - 1], b[0]], wide, mask)?;
            let Some(way) = self.walk(&nets[0], &whole, sizes.drill, Some((4., 256)))? else { continue };
            if way.last().is_none_or(|l| far(*l, b[0]) > 2e-6) {
                continue;
            }
            let mut line = a.clone();
            line.extend(way);
            line.extend(&b[1..]);
            let Some((runs, there)) = shape(&line) else { continue };
            if self.pair_clear(&ask, &runs)? && self.vias_fit(&ask, there.filter(|_| vias.is_some()), &runs)? {
                return Ok(lead((0., line, runs, there), true));
            }
        }
        Ok(lead(found.remove(0), false))
    }
    /// The nearest place to `at` where the pair has room, or `at` when there is none close by.
    fn beside_obstacles(&mut self, ask: &Ask, at: XY) -> R<XY> {
        let mask = self.mask(ask.layer)?;
        let wide = ask.sizes.width + ask.sizes.pitch();
        for p in std::iter::once(at).chain(around(at)) {
            let spot = self.legs(&[p, plus(p, [1., 0.], 1e-3)], wide, mask)?;
            if self.clear(&ask.nets[0], &spot, ask.sizes.drill)? {
                return Ok(p);
            }
        }
        Ok(at)
    }
    /// Straight on from a way off the pads to where one track as wide as the pair has room.
    fn open(&mut self, ask: &Ask, f: &Fan, wide: f64) -> R<Option<Vec<XY>>> {
        let mask = self.mask(ask.layer)?;
        for more in [0.3, 0.6, 1., 1.5, 2.2, 3.] {
            let p = plus(f.at, f.dir, more);
            let spot = self.legs(&[p, plus(p, f.dir, 1e-3)], wide, mask)?;
            if self.clear(&ask.nets[0], &spot, ask.sizes.drill)? {
                return Ok(Some(vec![f.at, p]));
            }
        }
        Ok(None)
    }
    /// Whether new holes keep off those that the board has on the pair's own nets. KiCad's router does not look at these, and
    /// its rules check then finds them.
    fn holes_fit(&self, ask: &Ask, vias: Option<Two>) -> R<bool> {
        let (Some(at), Some(span)) = (vias, ask.span) else { return Ok(true) };
        let board = self.looked_up()?;
        for i in ask.nets.iter().flat_map(|n| board.of_net(n)).map(|i| *i as usize) {
            let t = &self.items[i];
            let reach = ((span.drill + ask.holes[1]) * 1e6) as i64;
            let near = |p: &XY| {
                let [x, y] = p.map(|v| (v * 1e6).round() as i64);
                x > t.x0 - reach && x < t.x1 + reach && y > t.y0 - reach && y < t.y1 + reach
            };
            if !matches!(t.kind, KB_ITEM_PAD | KB_ITEM_VIA) || !at.iter().any(near) {
                continue;
            }
            let there = xy(t.at_x, t.at_y);
            let hole = |s: &crate::editors::sexpr::Sexpr| s.get("drill").and_then(|d| d.num(0).or_else(|| d.num(1)));
            let drill = if t.kind == KB_ITEM_VIA {
                hole(&*self.parsed_once(*t)?)
            } else {
                let (_, n, fp) = self.pad_in_file(i)?;
                fp.all("pad").nth(n).and_then(hole)
            };
            let Some(drill) = drill.filter(|d| *d > 0.) else { continue };
            // One in the same place is that via itself.
            if at.iter().any(|a| far(*a, there) > 1e-6 && nearer(*a, there, (drill + span.drill) / 2. + ask.holes[1])) {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn vias_fit(&mut self, ask: &Ask, vias: Option<Two>, traces: &Two<Vec<XY>>) -> R<bool> {
        if !self.keeps_off(ask, vias, traces)? || !self.holes_fit(ask, vias)? {
            return Ok(false);
        }
        for (net, at) in ask.nets.iter().zip(vias.into_iter().flatten()) {
            let fits = match ask.span {
                Some(span) if self.sort(span)?.is_some() => self.span_fits(net, at, span)?,
                _ => self.via_fits(net, at, sizes_of(ask.sizes))?,
            };
            if !fits {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Both halves as one step.
    pub(super) fn pair_batch(&mut self, halves: &Two<Half>, sizes: Sizes, shove: bool, keep_loops: bool) -> R<Batch> {
        let (mut paths, mut put) = (vec![], vec![]);
        for half in halves {
            let (net, path, nodes) = self.route(&half.legs, &half.vias, &half.spans, sizes.width, sizes.via, sizes.drill, !shove)?;
            paths.push((net, path));
            put.extend(nodes);
        }
        let mut batch = if shove {
            let both: Vec<_> = paths.iter().map(|(n, p)| (n.as_str(), &p[..])).collect();
            self.shove(&both, sizes.drill, &[], put)?
        } else {
            Batch { made: (0..put.len()).collect(), put, ..Batch::default() }
        };
        for (half, (net, _)) in halves.iter().zip(paths) {
            self.split_at_joints(&net, &half.legs, &half.vias, &half.spans, &mut batch)?;
            if !keep_loops {
                self.drop_loops(&net, &mut batch)?;
            }
        }
        Ok(batch)
    }
}
/// From the copper of one via of a pair to that of the other: the pair's gap, or more where a
/// clearance rule wants it, or the holes have to be farther from each other or from copper, as KiCad's router reckons it. Each hole also keeps
/// off the other trace, which comes in beside it and turns off at 45 degrees just before its own via.
fn between_vias(sizes: &PairSizes, [off, holes, copper]: [f64; 3]) -> f64 {
    let ring = (sizes.via - sizes.drill) / 2.;
    let (reach, beside) = (sizes.drill / 2. + off + sizes.width / 2., sizes.pitch() / 2.);
    // Up to the nanometre, so that rounding does not eat into it.
    let turned = if off > 0. { 2. * (reach * reach / 2. - beside * beside).max(0.).sqrt() - sizes.via + 4e-6 } else { 0. };
    sizes.gap.max(copper).max(holes - 2. * ring).max(off - ring).max(turned)
}
/// Whether it comes in without turning back from where the pair goes on, along `on`.
fn arrives(run: &[XY], on: XY) -> bool {
    match run {
        [.., a, b] => toward(*a, *b).is_some_and(|d| dot(d, on) > -1e-3),
        _ => false,
    }
}
/// Ways from a pad to this side of the pair that come clear of its neighbours first, the shortest first.
fn ways_beside(pad: XY, side: XY, on: XY) -> Vec<Vec<XY>> {
    let mut runs: Vec<(f64, Vec<XY>)> = vec![];
    for k in 0..8 {
        let angle = f64::from(k) * std::f64::consts::FRAC_PI_4;
        for off in [0.4, 0.7, 1., 1.4, 1.9] {
            let out = plus(pad, [angle.cos(), angle.sin()], off);
            for turn in [true, false] {
                let mut run = vec![pad, out];
                run.extend(elbow45(out, side, turn));
                let kinks = run.windows(3).any(|w| match (toward(w[0], w[1]), toward(w[1], w[2])) {
                    (Some(a), Some(b)) => dot(a, b) < -1e-3,
                    _ => false,
                });
                if arrives(&run, on) && !kinks {
                    runs.push((span(&run), run));
                }
            }
        }
    }
    runs.sort_by(|a, b| a.0.total_cmp(&b.0));
    runs.into_iter().map(|r| r.1).collect()
}
/// Places near `at`, the nearest first.
fn around(at: XY) -> impl Iterator<Item = XY> {
    [0.05, 0.1, 0.2, 0.3, 0.45].into_iter().flat_map(move |r| ring(at, r))
}
fn ring(at: XY, r: f64) -> impl Iterator<Item = XY> {
    (0..8).map(move |i| {
        let angle = f64::from(i) * std::f64::consts::FRAC_PI_4;
        snapped([at[0] + r * angle.cos(), at[1] + r * angle.sin()])
    })
}
/// Whether two vias are nearer than this, in whole nanometres as the board has them.
fn nearer(a: XY, b: XY, least: f64) -> bool {
    let nm = |v: f64| (v * 1e6).round() as i128;
    let [x, y] = [0, 1].map(|k| nm(a[k]) - nm(b[k]));
    x * x + y * y < nm(least).pow(2)
}
/// On the nanometre, where vias sit.
fn snapped(p: XY) -> XY {
    p.map(|v| (v * 1e6).round() / 1e6)
}

impl Document {
    pub fn pair_start(&mut self, at: XY, layer: &str, reach: impl Into<Joining>) -> Result<PairStart, String> {
        self.pair_start_on(at, None, layer, reach)
    }
    /// The same with the place on the grid that is nearest to `at`.
    pub fn pair_start_on(&mut self, at: XY, grid: Option<XY>, layer: &str, reach: impl Into<Joining>) -> Result<PairStart, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.pair_start(&self.path, at, grid, layer, reach.into())
    }
    #[allow(clippy::too_many_arguments)]
    pub fn pair_lead(
        &mut self, nets: &Two<String>, leg: &PairLeg, sizes: PairSizes, to: XY, raw: XY, straight: bool, way: Way, reach: impl Into<Joining>, vias: Option<&Span>,
    ) -> Result<PairLead, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.pair_lead(nets, leg, sizes, to, raw, straight, way, reach.into(), vias)
    }
}

#[cfg(test)]
#[path = "pair_tests.rs"]
mod tests;
