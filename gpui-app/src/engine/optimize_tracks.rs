//! Optimize Selected Track(s): each track from one joint to the next, handed to KiCad's optimizer with the
//! shapes of the pads it ends on, and what comes back written in one step.
use super::*;
use crate::editors::track_corners::Corners;
use crate::editors::track_optimizer::{self, Hold, P};
use crate::engine::blood::convert::solid::covered_by;
use crate::engine::pads;

/// What became of the tracks between joints that were asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub done: usize,
    /// As simple as they get, or not clear of something now.
    pub same: usize,
    /// Halves of differential pairs.
    pub paired: usize,
    pub locked: usize,
    /// Those with an arc in them.
    pub curved: usize,
}
struct Found {
    points: Vec<XY>,
    all: Vec<usize>,
    curved: bool,
}
/// How pieces go on from one to the next.
struct Way<'a> {
    pieces: &'a [Piece],
    on: HashMap<At, Vec<usize>>,
    stops: &'a HashSet<At>,
    /// Of those the ones where another track is joined.
    firm: &'a HashSet<At>,
    lands: Vec<&'a Land>,
}
impl Way<'_> {
    fn far(&self, i: usize, end: At) -> XY {
        let [a, b] = self.pieces[i].ends;
        if key(a) == end { b } else { a }
    }
    /// The other of the two pieces that meet here.
    fn next(&self, last: usize, end: At) -> Option<usize> {
        match self.on.get(&end)?[..] {
            [a, b] if a != b => Some(if a == last { b } else { a }),
            _ => None,
        }
    }
    /// Whether a track goes on over this place, but for `kept`. A corner on a pad only may.
    fn passes(&self, end: At, kept: &HashSet<At>) -> bool {
        let on = || self.lands.iter().filter(|l| l.holds(end));
        !self.stops.contains(&end) || !self.firm.contains(&end) && !kept.contains(&end) && on().next().is_some() && on().all(|l| key(l.at) != end)
    }
    /// A corner on a pad holds on to it, unless the track ends in the middle of that pad: then it still does when
    /// the corner is gone.
    fn track(&self, from: usize, held: &mut dyn FnMut(u64) -> R<bool>) -> R<(Vec<XY>, Vec<usize>)> {
        let mut kept = HashSet::new();
        loop {
            let (points, all) = self.line(from, &kept, held)?;
            let last = points.len() - 1;
            let ends = [key(points[0]), key(points[last])];
            let holds = |p: &At| self.stops.contains(p) && self.lands.iter().any(|l| l.holds(*p) && !ends.contains(&key(l.at)));
            let more: Vec<At> = points[1..last.max(1)].iter().map(|p| key(*p)).filter(holds).collect();
            if more.is_empty() {
                return Ok((points, all));
            }
            kept.extend(more);
        }
    }
    fn line(&self, from: usize, kept: &HashSet<At>, held: &mut dyn FnMut(u64) -> R<bool>) -> R<(Vec<XY>, Vec<usize>)> {
        let (mut points, mut all) = (self.pieces[from].ends.to_vec(), vec![from]);
        for _ in 0..2 {
            // First one way, then the other; the second time round it is the right way again.
            points.reverse();
            all.reverse();
            loop {
                let (last, end) = (all[all.len() - 1], key(points[points.len() - 1]));
                let Some(next) = self.next(last, end) else { break };
                let wide = (self.pieces[next].width - self.pieces[from].width).abs() > 1e-6;
                if all.contains(&next) || wide || !self.passes(end, kept) || held(self.pieces[next].id)? {
                    break;
                }
                points.push(self.far(next, end));
                all.push(next);
            }
        }
        Ok((points, all))
    }
}

/// The other half's name by KiCad's `DRC_ENGINE::MatchDpSuffix`.
fn mate(net: &str) -> Option<String> {
    let end = net.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_');
    let (stem, other) = [("+", "-"), ("-", "+"), ("P", "N"), ("N", "P")].iter().find_map(|(a, b)| Some((end.strip_suffix(a)?, b)))?;
    Some(format!("{stem}{other}{}", &net[end.len()..]))
}
fn whole(p: XY) -> P {
    let (x, y) = key(p);
    [x, y]
}
fn back([x, y]: P) -> XY {
    [x as f64 / 1e6, y as f64 / 1e6]
}

impl Doc {
    /// The track that a piece is part of, and whether it runs on into an arc.
    fn line_from(&mut self, copper: &NetCopper, layer: &str, (pieces, stops, firm): (&[Piece], &HashSet<At>, &HashSet<At>), from: usize, made: &HashSet<(u64, u64)>) -> R<Found> {
        let mut on: HashMap<At, Vec<usize>> = HashMap::new();
        for (i, p) in pieces.iter().enumerate() {
            p.ends.iter().for_each(|e| on.entry(key(*e)).or_default().push(i));
        }
        let lands = copper.lands.iter().filter(|l| l.layers.is_empty() || l.layers.iter().any(|n| n == layer)).collect();
        let way = Way { pieces, on, stops, firm, lands };
        let (points, all) = way.track(from, &mut |id| self.stays(id, made))?;
        let curved = [points[0], points[points.len() - 1]].iter().map(|p| key(*p)).any(|end| {
            let on_arc = |t: &&Strip| t.layer == layer && t.mid.is_some() && t.ends.iter().any(|e| key(*e) == end);
            way.on.get(&end).is_some_and(|here| here.len() == 1)
                && !way.lands.iter().any(|l| key(l.at) == end)
                && copper.tracks.iter().filter(on_arc).count() == 1
                && copper.tracks.iter().find(on_arc).is_some_and(|t| (t.width - pieces[from].width).abs() < 1e-6)
        });
        Ok(Found { points, all, curved })
    }
    /// A track that is locked, or part of a tuning pattern or a via stack.
    fn stays(&mut self, id: u64, made: &HashSet<(u64, u64)>) -> R<bool> {
        let t = self.get(id)?;
        Ok(made.contains(&(t.uuid_hi, t.uuid_lo)) || Session::kind(self, id)?.1)
    }
    /// What holds an end of a track here, if it is in the middle of that.
    fn hold_at(&self, copper: &NetCopper, layer: &str, end: XY) -> R<Option<Hold>> {
        let here = key(end);
        if !copper.lands.iter().any(|l| key(l.at) == here && (l.layers.is_empty() || l.layers.iter().any(|n| n == layer))) {
            return Ok(None);
        }
        for (i, t) in self.items.iter().enumerate() {
            if t.kind != KB_ITEM_PAD || (t.at_x, t.at_y) != here || self.text_at(t.net_off, t.net_len)? != copper.name {
                continue;
            }
            // Another pad can lie at the same place on the other side.
            let lands = self.copper_among(&copper.name, vec![(self.ids[i], *t)], &None)?.lands;
            if !lands.iter().any(|l| l.layers.is_empty() || l.layers.iter().any(|n| n == layer)) {
                continue;
            }
            let (owner, place, _) = self.pad_in_file(i)?;
            let all = self.coppers(owner)?;
            let Some((_, pad)) = all.get(place) else { continue };
            let face = pad.faces[1..].iter().find(|f| f.0 == layer).or_else(|| {
                // The layers in between are alike unless each has its own.
                pad.faces[1..].iter().find(|_| layer.starts_with("In"))
            });
            return Ok(Some(shape_of(pad, face.map_or(&pad.faces[0].1, |f| &f.1), || self.solid_pad(i, layer))?));
        }
        Ok(Some(Hold::Fixed))
    }
    /// The corners of a pad as it is drawn, for shapes that are not worked out here.
    fn solid_pad(&self, i: usize, layer: &str) -> R<Vec<P>> {
        let scene = self.scene.as_ref().ok_or("No Blood scene available")?;
        let on = self.layers.iter().find(|l| l.name == layer).map(|l| l.id);
        let pad = [self.pieces.of.get(i).copied().unwrap_or_default()].into();
        let areas = covered_by(scene.among(&pad).filter(|(_, s)| Some(s.layer) == on).map(|(_, s)| (&s.shape, false)));
        Ok(match &areas[..] {
            [area] => area.first().map(|c| c.iter().map(|p| [p.x.into(), p.y.into()]).collect()).unwrap_or_default(),
            _ => vec![],
        })
    }

    /// Each track that one of `ids` is part of, made simpler where there is room for it.
    pub(in super::super) fn optimize_tracks(&mut self, ids: &[u64], corners: Corners) -> R<Batch> {
        let mut tally = Tally::default();
        let board = self.folder.join(format!("{}.kicad_pcb", self.project));
        let made = self.generated()?;
        let mut known: HashMap<String, NetCopper> = HashMap::new();
        let mut seen: HashSet<(String, String, At, At)> = HashSet::new();
        let mut runs: Vec<Run> = vec![];
        let mut lines: Vec<Vec<XY>> = vec![];
        let mut gaps: HashMap<String, f64> = HashMap::new();
        for &id in ids {
            let t = self.get(id)?;
            if t.kind != KB_ITEM_TRACK {
                continue;
            }
            let net = self.text_at(t.net_off, t.net_len)?.to_owned();
            if let Some(mate) = mate(&net) && !self.on_net(&mate, &[KB_ITEM_TRACK, KB_ITEM_VIA, KB_ITEM_PAD])?.is_empty() {
                tally.paired += 1;
                continue;
            }
            let n = self.expression(t)?;
            if n.key() != "segment" {
                tally.curved += 1;
                continue;
            }
            if self.stays(id, &made)? {
                tally.locked += 1;
                continue;
            }
            let layer = exposed::copper(&n).ok_or("A track without a layer")?;
            let mut copper = match known.remove(&net) {
                Some(c) => c,
                None => self.copper_of(&net)?,
            };
            // A pad on another layer holds nothing here, though it is right under a corner.
            let (here, under): (Vec<Land>, Vec<Land>) = std::mem::take(&mut copper.lands).into_iter().partition(|l| l.layers.is_empty() || l.layers.contains(&layer));
            let firm = copper.pieces(&layer).1;
            copper.lands = here;
            let (pieces, stops) = copper.pieces(&layer);
            copper.lands.extend(under);
            for from in (0..pieces.len()).filter(|i| pieces[*i].id == id) {
                let name = |p: &Piece| (net.clone(), layer.clone(), key(p.ends[0]), key(p.ends[1]));
                if seen.contains(&name(&pieces[from])) {
                    continue;
                }
                let found = self.line_from(&copper, &layer, (&pieces, &stops, &firm), from, &made)?;
                seen.extend(found.all.iter().map(|i| name(&pieces[*i])));
                if found.curved {
                    tally.curved += 1;
                    continue;
                }
                let ends = [found.points[0], found.points[found.points.len() - 1]];
                let holds = [self.hold_at(&copper, &layer, ends[0])?, self.hold_at(&copper, &layer, ends[1])?];
                let width = pieces[from].width;
                self.load_rules(&board, &net)?;
                let gap = self.rules.clearance();
                let (mask, own) = (self.mask(&layer)?, runs.iter().flat_map(|r| &r.from).map(|id| self.uuid(*id)).collect::<R<HashSet<String>>>()?);
                let mut clear = |line: &[P]| -> R<bool> {
                    let line: Vec<XY> = line.iter().copied().map(back).collect();
                    // Those that have just been laid anew are not in the way where they were, but where they are now.
                    for (other, laid) in runs.iter().zip(&lines).filter(|(r, _)| r.net != net && r.layer == layer) {
                        let least = gaps.get(&other.net).copied().unwrap_or(0.).max(gap) + (other.width + width) / 2.;
                        let near = line.windows(2).any(|a| laid.windows(2).any(|b| between([a[0], a[1]], [b[0], b[1]]) < least - 5e-4));
                        if near {
                            return Ok(false);
                        }
                    }
                    let path = self.legs(&line, width, mask)?;
                    let hits = self.ask_route("route.board_hits", &net, &path, 0.)?;
                    Ok(hits.as_array().ok_or("Invalid Blood reply")?.iter().all(|h| h["uuid"].as_str().is_some_and(|u| own.contains(u))))
                };
                let old: Vec<P> = found.points.iter().copied().map(whole).collect();
                let new = track_optimizer::optimized(&old, whole([width, 0.])[0], corners, holds, &mut clear)?;
                let Some(new) = new else {
                    tally.same += 1;
                    continue;
                };
                tally.done += 1;
                gaps.insert(net.clone(), gap);
                runs.push(self.made_run(&pieces, found.points, &found.all, &net, &layer));
                lines.push(new.into_iter().map(back).collect());
            }
            known.insert(net, copper);
        }
        self.optimized = tally;
        let mut batch = Batch::default();
        if let Some(first) = runs.first() {
            let to = nm([0, 1].map(|k| (first.points[0][k] + first.points[1][k]) / 2.));
            let lead = Dragged { aim: to, to, runs: runs.iter().zip(lines).map(|(r, line)| (r.layer.clone(), r.width, line)).collect(), clear: true, ..Dragged::default() };
            let held = Held { net: first.net.clone(), runs, grip: Grip::Ends, own: vec![], gaps, free: false, stack: false, trail: vec![] };
            self.write_runs(&held, &lead, ids, &mut batch)?;
        }
        Ok(batch)
    }
}

impl Document {
    /// What became of the tracks that were last optimized.
    pub fn optimized(&self) -> Tally {
        self.engine.optimized()
    }
}

/// The shape that KiCad's router has a pad by. `solid` draws one that is none of the usual.
fn shape_of(pad: &pads::Copper, face: &pads::Face, solid: impl Fn() -> R<Vec<P>>) -> R<Hold> {
    if face.offset != [0.; 2] {
        return Ok(Hold::Fixed);
    }
    let size = whole(face.size);
    let half = size.map(|v| v / 2);
    let least = half[0].min(half[1]);
    let at = whole(pad.at);
    let (sin, cos) = pad.angle.to_radians().sin_cos();
    let there = |[x, y]: XY| [at[0] + (x * cos + y * sin).round() as i64, at[1] + (y * cos - x * sin).round() as i64];
    let upright = pad.angle.rem_euclid(90.) == 0.;
    let across = pad.angle.rem_euclid(180.) != 0.;
    let box_of = || if across { [2 * half[1], 2 * half[0]] } else { [2 * half[0], 2 * half[1]] };
    Ok(match face.shape {
        pads::CIRCLE => Hold::Round(half[0]),
        pads::OVAL if size[0] == size[1] => Hold::Round(half[0]),
        pads::OVAL => {
            // KiCad takes an oval for the box from its one round end to the other.
            let v = [(half[0] - least) as f64, (half[1] - least) as f64];
            let (a, b) = (there([-v[0], -v[1]]), there(v));
            Hold::Rect([0, 1].map(|k| (b[k] - a[k] + 2 * least).abs()))
        }
        pads::RECT if upright => Hold::Rect(box_of()),
        pads::RECT | pads::ROUNDED => {
            let r = if face.shape == pads::ROUNDED { (size[0].min(size[1]) as f64 * face.radius).round() } else { 0. };
            let flat = half.map(|v| v as f64 - r);
            if r == 0. && upright {
                return Ok(Hold::Rect(box_of()));
            }
            if r > 0. && flat[0] < 100. && flat[1] < 100. {
                return Ok(Hold::Round(r as i64));
            }
            let steps = if r > 0. { 16 } else { 0 };
            let corner = |k: usize| {
                let ([sx, sy], first) = ([[1., 1.], [-1., 1.], [-1., -1.], [1., -1.]][k], k as f64 * 90.);
                (0..=steps).map(move |i| {
                    let (s, c) = (first + 90. * f64::from(i) / f64::from(steps.max(1))).to_radians().sin_cos();
                    [sx * flat[0] + r * c, sy * flat[1] + r * s]
                })
            };
            Hold::Outline((0..4).flat_map(corner).map(there).collect())
        }
        _ => {
            let points = solid()?;
            if points.len() < 3 { Hold::Fixed } else { Hold::Outline(points) }
        }
    })
}

#[cfg(test)]
#[path = "optimize_tracks_tests.rs"]
mod tests;
