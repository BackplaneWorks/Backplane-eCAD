//! What is still to be connected on a board, net by net, and where a route or a carried part is
//! heading. Only nets whose copper changed are worked out again after an edit.
use super::review::{Copper, join_with_ids, pieces};
use crate::id_hash::IdSet;
use super::*;
use std::collections::HashSet;

/// A possible end of a single track, including all copper faces of its owner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RouteTarget {
    pub at: XY,
    pub layers: u64,
    pub hole_layers: u64,
}

/// The lines still missing in one net.
#[derive(Clone, Debug, PartialEq)]
pub struct Unrouted {
    pub net: String,
    pub lines: std::sync::Arc<[[XY; 2]]>,
    pub meta: std::sync::Arc<[crate::canvas::AirwireMeta]>,
}
/// A net of some carried items: the ends that move, and those that stay.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loose {
    pub net: String,
    pub here: Vec<XY>,
    pub there: Vec<XY>,
}
/// Around the shapes of each item. An item is looked up once for all its shapes that follow each other.
fn boxes_by_run(shapes: impl Iterator<Item = (u64, [f64; 4])>) -> HashMap<u64, [f64; 4]> {
    let around = |a: [f64; 4], b: [f64; 4]| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
    let mut out: HashMap<u64, [f64; 4]> = HashMap::new();
    let mut put = |(id, b): (u64, [f64; 4])| _ = out.entry(id).and_modify(|a| *a = around(*a, b)).or_insert(b);
    let mut run: Option<(u64, [f64; 4])> = None;
    for (id, b) in shapes {
        match &mut run {
            Some((of, a)) if *of == id => *a = around(*a, b),
            _ => if let Some(done) = run.replace((id, b)) { put(done) },
        }
    }
    if let Some(done) = run { put(done) }
    out
}

/// By net, a digest of its copper, the lines found for it, and per-endpoint copper/owner metadata.
type Known = HashMap<String, (u64, std::sync::Arc<[[XY; 2]]>, std::sync::Arc<[crate::canvas::AirwireMeta]>)>;
/// What is still to be joined, as it was when somebody asked.
#[derive(Clone, Default)]
pub(super) struct Airwires {
    /// The document and its revision.
    of: Option<(u64, u64)>,
    known: Known,
}
impl Airwires {
    pub(super) fn made(&self) -> bool {
        self.of.is_some()
    }
}

/// The bodies of footprints that were under the pointer, with the drawing and the revision they are of.
pub(super) type Bodies = (Option<(u64, u64)>, HashMap<u64, Body>);
/// A footprint without its texts, for telling whether a point is on it.
pub(super) struct Body {
    /// The shapes it has in the scene.
    places: Vec<u32>,
    drawn: bool,
    tf_box: [f64; 4],
    /// Until the hull is asked for.
    points: Option<Vec<XY>>,
    hull: Vec<XY>,
}

struct Digest(u64);
impl Digest {
    fn add(&mut self, bits: u64) {
        self.0 = (self.0.rotate_left(5) ^ bits).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn at(&mut self, p: &XY) {
        self.add(p[0].to_bits());
        self.add(p[1].to_bits());
    }
    fn shape(&mut self, shape: &Shape) {
        match shape {
            Shape::Line(a, b, w) => { self.at(a); self.at(b); self.add(w.to_bits()) }
            Shape::Circle(p, r, w) => { self.at(p); self.at(&[*r, *w]) }
            Shape::Arc(p, r, a, s, w) => { self.at(p); self.at(&[*r, *a]); self.at(&[*s, *w]) }
            Shape::Rect(p, s, a, r) => { self.at(p); self.at(s); self.at(&[*a, *r]) }
            Shape::Polygon(v, _) => v.iter().for_each(|p| self.at(p)),
            Shape::Text(..) | Shape::Strokes(..) => {}
        }
    }
}

impl Doc {
    /// Calls `each` with every copper shape that has a net.
    pub(super) fn each_copper<'a>(&'a self, mut each: impl FnMut(&'a str, &'a Item, u32, Raw)) -> R<()> {
        let scene = self.scene.as_ref().ok_or("No Blood scene available")?;
        if self.kind != KB_DOC_BOARD || self.owners.len() != scene.items().len() {
            return Ok(());
        }
        let copper: HashSet<i32> = self.layers.iter().filter(|l| l.copper).map(|l| l.id).collect();
        for (item, &owner) in scene.items().iter().zip(&self.owners) {
            let t = self.items[owner as usize];
            if t.net_len > 0 && copper.contains(&item.layer) && !item.shape.is_text() {
                each(self.text_at(t.net_off, t.net_len)?, item, owner, t);
            }
        }
        Ok(())
    }

    /// The names of all nets, and for each item which of them it has, or `KB_NONE`.
    fn numbered_nets(&self) -> R<(Vec<&str>, Vec<u32>)> {
        let (mut names, mut by_name, mut by_place) = (vec![], HashMap::new(), crate::id_hash::IdMap::default());
        let mut of = Vec::with_capacity(self.items.len());
        for t in &self.items {
            if t.net_len == 0 {
                of.push(KB_NONE);
                continue;
            }
            of.push(match by_place.get(&(t.net_off, t.net_len)) {
                Some(&net) => net,
                None => {
                    let name = self.text_at(t.net_off, t.net_len)?;
                    let net = *by_name.entry(name).or_insert_with(|| {
                        names.push(name);
                        names.len() as u32 - 1
                    });
                    by_place.insert((t.net_off, t.net_len), net);
                    net
                }
            });
        }
        Ok((names, of))
    }

    /// The same for these nets alone, by `net_key`.
    fn numbered_among(&self, nets: &IdSet) -> R<(Vec<&str>, Vec<u32>)> {
        let (mut names, mut by_name, mut of) = (vec![], HashMap::new(), vec![KB_NONE; self.items.len()]);
        let keys = self.keep.as_ref().map(|k| k.nets()).filter(|k| k.len() == self.items.len());
        for (i, t) in self.items.iter().enumerate().filter(|(i, t)| t.net_len != 0 && keys.is_none_or(|k| nets.contains(&k[*i]))) {
            let name = self.text_at(t.net_off, t.net_len)?;
            if keys.is_some() || nets.contains(&crate::canvas::net_key(name)) {
                of[i] = *by_name.entry(name).or_insert_with(|| {
                    names.push(name);
                    names.len() as u32 - 1
                });
            }
        }
        Ok((names, of))
    }

    pub(super) fn unrouted(&mut self) -> R<Vec<Unrouted>> {
        let jumpers = self.jumpers()?;
        // A board has many more shapes than items and nets, so what goes for each shape is looked up by number.
        let scene = self.scene.as_ref().filter(|scene| self.kind == KB_DOC_BOARD && self.owners.len() == scene.items().len());
        // Only the nets that something changed on since are looked at again.
        let stale: Option<IdSet> = match self.airwires.of {
            Some(of) if of == (self.h, self.rev) => Some(IdSet::default()),
            Some((h, rev)) if h == self.h && self.deltas.at() == Some(self.rev) => self.deltas.since(rev).and_then(|d| d.nets.as_ref().map(|n| n.iter().copied().collect())),
            _ => None,
        };
        let stale = stale.filter(|_| scene.is_some());
        let (names, net_of) = if scene.is_none() || stale.as_ref().is_some_and(|s| s.is_empty()) {
            Default::default()
        } else if let Some(stale) = &stale {
            self.numbered_among(stale)?
        } else {
            self.numbered_nets()?
        };
        let copper_layers: HashSet<i32> = self.layers.iter().filter(|l| l.copper).map(|l| l.id).collect();
        // By net, the places of its copper shapes, each with the number of its pad.
        let mut work: Vec<(usize, Vec<(u32, u64)>)> = (0..names.len()).map(|net| (net, vec![])).collect();
        if let Some(scene) = scene.filter(|_| !names.is_empty()) {
            let (pieces, owners) = (&scene.pieces, &self.owners);
            let found = |range: std::ops::Range<usize>, put: &mut dyn FnMut(u32, u32, u64)| {
                let mut pads = pieces[pieces.partition_point(|p| (p.0 as usize) < range.start)..].iter().filter(|p| super::is_pad(p.1)).peekable();
                let mut last = (i32::MIN, false);
                for i in range {
                    let (item, owner) = (&scene.items()[i], owners[i]);
                    if last.0 != item.layer {
                        last = (item.layer, copper_layers.contains(&item.layer));
                    }
                    let net = net_of[owner as usize];
                    if net == KB_NONE || !last.1 || item.shape.is_text() {
                        continue;
                    }
                    let mut pad = 0;
                    while let Some(p) = pads.next_if(|p| p.0 as usize <= i) {
                        if p.0 as usize == i {
                            pad = p.1;
                        }
                    }
                    put(net, i as u32, pad);
                }
            };
            let count = scene.items().len();
            if count < crate::canvas::LARGE {
                found(0..count, &mut |net, i, pad| work[net as usize].1.push((i, pad)));
            } else {
                let share = count.div_ceil(std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 8));
                let parts: Vec<Vec<(u32, u32, u64)>> = std::thread::scope(|s| {
                    let parts: Vec<_> = (0..count).step_by(share).map(|at| {
                        let found = &found;
                        s.spawn(move || {
                            let mut out = vec![];
                            found(at..(at + share).min(count), &mut |net, i, pad| out.push((net, i, pad)));
                            out
                        })
                    }).collect();
                    parts.into_iter().map(|part| part.join().expect("looking at shapes does not fail")).collect()
                });
                // In the order of the scene.
                for (net, i, pad) in parts.into_iter().flatten() {
                    work[net as usize].1.push((i, pad));
                }
            }
        }
        work.retain(|w| !w.1.is_empty());
        let mut known: Known = HashMap::with_capacity(work.len());
        if let Some(scene) = scene.filter(|_| !work.is_empty()) {
            // The largest first, so that no thread is left alone with it.
            work.sort_by_key(|w| w.1.len());
            let count: usize = work.iter().map(|w| w.1.len()).sum();
            let threads = std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 8).min(work.len().div_ceil(16)).min(count.div_ceil(2048));
            let work = std::sync::Mutex::new(work);
            let found = std::sync::Mutex::new(vec![]);
            let (items, owners, airwires, jumpers, names) = (&self.items, &self.owners, &self.airwires.known, &jumpers, &names);
            let run = || loop {
                let Some((net, places)) = work.lock().unwrap().pop() else { break };
                let shapes = || places.iter().map(|&(i, pad)| {
                    let owner = owners[i as usize];
                    (&scene.items()[i as usize], scene.boxes()[i as usize], owner, items[owner as usize].kind, pad)
                });
                let mut digest = Digest(0);
                for (item, _, owner, kind, pad) in shapes() {
                    digest.add((item.layer as u32 as u64) << 32 | kind as u64);
                    digest.add(item.id);
                    digest.add(pad);
                    digest.add(jumpers.get(&owner).map_or(0, |n| u64::from(*n) + 1));
                    digest.shape(&item.shape);
                }
                let digest = digest.0;
                if let Some(old) = airwires.get(names[net]).filter(|old| old.0 == digest) {
                    found.lock().unwrap().push((net, old.clone()));
                    continue;
                }
                let (copper, entries): (Vec<Copper>, Vec<(u64, u64, i32)>) =
                    shapes().map(|(item, area, owner, kind, pad)| (Copper::boxed(item, area, owner, kind).joined(jumpers), (item.id, pad, item.layer))).unzip();
                let raw_pieces = pieces(&copper);
                // Most nets are in one piece, with nothing to join.
                if raw_pieces.len() < 2 {
                    found.lock().unwrap().push((net, (digest, [].into(), [].into())));
                    continue;
                }
                // Keep per-island endpoint metadata separate so two disconnected islands at
                // identical XY (e.g. F.Cu and B.Cu SMD pads without a via) never merge layers.
                let mut island_maps: Vec<HashMap<[u64; 2], (u64, u64, u64)>> = Vec::with_capacity(raw_pieces.len());
                let mut groups: Vec<Vec<XY>> = Vec::with_capacity(raw_pieces.len());
                for (members, ends) in raw_pieces {
                    let mut map: HashMap<[u64; 2], (u64, u64, u64)> = HashMap::new();
                    for idx in members {
                        let (c, (item_id, pad_id, layer)) = (&copper[idx], &entries[idx]);
                        let bit = if (0..64).contains(layer) { 1u64 << *layer } else { 0 };
                        for pt in c.ends() {
                            let e = map.entry(pt.map(f64::to_bits)).or_insert((0, *item_id, *pad_id));
                            e.0 |= bit;
                            if e.2 == 0 && *pad_id != 0 {
                                e.1 = *item_id;
                                e.2 = *pad_id;
                            }
                        }
                    }
                    island_maps.push(map);
                    groups.push(ends);
                }
                let joined = join_with_ids(groups);
                let mut lines = Vec::with_capacity(joined.len());
                let mut meta = Vec::with_capacity(joined.len());
                let net_hash = crate::canvas::net_key(names[net]);
                for ([a, b], [ia, ib]) in joined {
                    lines.push([a, b]);
                    let (la, oa, pa) = island_maps[ia].get(&a.map(f64::to_bits)).copied().unwrap_or((u64::MAX, 0, 0));
                    let (lb, ob, pb) = island_maps[ib].get(&b.map(f64::to_bits)).copied().unwrap_or((u64::MAX, 0, 0));
                    meta.push(crate::canvas::AirwireMeta { layers: [la, lb], owners: [oa, ob], pads: [pa, pb], net: net_hash });
                }
                found.lock().unwrap().push((net, (digest, lines.into(), meta.into())));
            };
            std::thread::scope(|s| {
                (1..threads).for_each(|_| drop(s.spawn(run)));
                run();
            });
            known.extend(found.into_inner().unwrap().into_iter().map(|(net, of)| (names[net].to_owned(), of)));
        }
        if let Some(stale) = stale {
            let mut all = std::mem::take(&mut self.airwires.known);
            if !stale.is_empty() {
                all.retain(|name, _| !stale.contains(&crate::canvas::net_key(name)));
            }
            all.extend(known);
            known = all;
        }
        let mut out: Vec<Unrouted> = known
            .iter()
            .filter(|(_, k)| !k.1.is_empty())
            .map(|(net, k)| Unrouted { net: net.clone(), lines: k.1.clone(), meta: k.2.clone() })
            .collect();
        out.sort_by(|a, b| a.net.cmp(&b.net));
        self.airwires = Airwires { of: Some((self.h, self.rev)), known }.into();
        Ok(out)
    }

    /// The nets that `ids` share with something that stays where it is.
    pub(super) fn loose(&self, ids: &[u64]) -> R<Vec<Loose>> {
        let ids: HashSet<u64> = ids.iter().copied().collect();
        let mut nets: BTreeMap<&str, Loose> = BTreeMap::new();
        self.each_copper(|net, item, _, t| {
            if t.kind != KB_ITEM_ZONE && ids.contains(&item.id) {
                nets.entry(net).or_default();
            }
        })?;
        if nets.is_empty() {
            return Ok(vec![]);
        }
        self.each_copper(|net, item, owner, t| {
            if let Some(l) = nets.get_mut(net).filter(|_| t.kind != KB_ITEM_ZONE) {
                let ends = Copper::new(item, owner, t.kind).ends();
                if ids.contains(&item.id) { l.here.extend(ends) } else { l.there.extend(ends) }
            }
        })?;
        Ok(nets.into_iter().filter(|(_, l)| !l.there.is_empty()).map(|(net, l)| Loose { net: net.into(), ..l }).collect())
    }

    /// The ends of `net` that nothing connects to the copper at `from` yet: to that on `layer` when there is some,
    /// as what lies on another face there need not be joined to it.
    pub(super) fn targets(&self, net: &str, from: XY, layer: Option<&str>) -> R<Vec<RouteTarget>> {
        let on = layer.and_then(|l| self.layers.iter().find(|i| i.name == l)).map(|l| l.id);
        let jumpers = self.jumpers()?;
        let mut copper = vec![];
        let mut owners = vec![];
        let mut faces = HashMap::<u32, u64>::new();
        self.each_copper(|n, item, owner, t| {
            if n == net {
                copper.push(Copper::new(item, owner, t.kind).joined(&jumpers));
                owners.push(owner);
                if (0..64).contains(&item.layer) {
                    *faces.entry(owner).or_default() |= 1u64 << item.layer;
                }
            }
        })?;
        let under: Vec<usize> = (0..copper.len()).filter(|&i| copper[i].holds(from, 0., None)).collect();
        let same = |i: &usize| on == Some(copper[*i].layer);
        let under: HashSet<usize> = if under.iter().any(same) { under.into_iter().filter(same).collect() } else { under.into_iter().collect() };
        let (joined, apart): (Vec<_>, Vec<_>) = pieces(&copper).into_iter().partition(|(members, _)| members.iter().any(|i| under.contains(i)));
        if joined.is_empty() || apart.is_empty() {
            return Ok(vec![]);
        }
        // A drilled pad can have a through bore even when its copper is segmented.
        let scene = self.scene.as_ref().ok_or("No Blood scene available")?;
        let all = self.layers.iter().filter(|l| l.copper && (0..64).contains(&l.id)).fold(0u64, |mask, l| mask | (1u64 << l.id));
        let drilled: HashSet<_> = scene.items().iter().zip(&self.owners)
            .filter(|(item, _)| item.layer == KB_LAYER_HOLE as i32)
            .map(|(_, &owner)| owner).collect();
        let mut targets = vec![];
        for (members, _) in apart {
            for i in members {
                let owner = owners[i];
                let layers = faces.get(&owner).copied().unwrap_or_default();
                let hole_layers = match self.items[owner as usize].kind {
                    KB_ITEM_PAD if drilled.contains(&owner) => all,
                    KB_ITEM_VIA => layers,
                    _ => 0,
                };
                targets.extend(copper[i].ends().into_iter().map(|at| RouteTarget { at, layers, hole_layers }));
            }
        }
        Ok(targets)
    }

    /// What `canvas::class` calls this record.
    pub(super) fn classes(&self) -> Vec<u16> {
        use crate::canvas::class::*;
        if self.kind != KB_DOC_BOARD {
            return if self.kind == KB_DOC_SCHEMATIC { self.sheet_classes() } else { vec![] };
        }
        let back = self.layers.iter().find(|l| l.name == "B.Cu").map(|l| l.id);
        let mut out: Vec<u16> = Vec::with_capacity(self.items.len());
        for t in &self.items {
            let own = match t.kind {
                KB_ITEM_TRACK => TRACKS,
                KB_ITEM_VIA => VIAS,
                KB_ITEM_PAD => PADS,
                KB_ITEM_ZONE => ZONES,
                KB_ITEM_IMAGE => IMAGES,
                KB_ITEM_FOOTPRINT if Some(t.layer) == back => BACK,
                KB_ITEM_FOOTPRINT => FRONT,
                KB_ITEM_FIELD => match self.text_at(t.name_off, t.name_len) {
                    Ok("Reference") => REFERENCES,
                    Ok("Value") => VALUES,
                    _ => TEXT,
                },
                KB_ITEM_TEXT if t.parent != KB_NONE => TEXT,
                _ => 0,
            };
            // The side counts for all of a footprint, whatever layer a piece is on.
            let side = out.get(t.parent as usize).map_or(0, |p| p & (FRONT | BACK));
            out.push(own | side);
        }
        out
    }

    /// Like `hit`, among what `scene` shows.
    pub(super) fn hit_seen(&mut self, at: XY, t: f64, scene: &Scene) -> R<Option<u64>> {
        // On a sheet this asks for the symbol, not for its pin or its field.
        let sheet = self.kind == KB_DOC_SCHEMATIC;
        let Some(id) = self.hits_seen(at, t, scene)?.into_iter().find(|id| !sheet || !pieces::is_piece(*id) || pieces::is_sheet_field(*id)) else { return Ok(None) };
        if sheet { self.owner(id).map(Some) } else { Ok(Some(id)) }
    }
    /// All of what `hit_seen` takes the first of, so that a caller can pass over some.
    pub(super) fn hits_seen(&self, at: XY, t: f64, scene: &Scene) -> R<Vec<u64>> {
        let mut found = vec![];
        let mut near = vec![];
        let mut direct_text_piece_fps: HashSet<u64> = HashSet::new();
        for (i, id) in self.places_matching(at, t, scene, |_| true)? {
            // What can be picked by itself comes before what it belongs to.
            let piece = self.pieces.of.get(i as usize).copied().filter(|p| *p != 0);
            found.extend(piece);
            if self.kind == KB_DOC_BOARD
                && piece.is_some_and(|p| !pieces::is_pad(p) && !pieces::is_sheet_field(p))
                && self
                    .items
                    .get(i as usize)
                    .is_some_and(|r| r.kind == KB_ITEM_TEXT)
            {
                direct_text_piece_fps.insert(id);
            }
            // A symbol is not where its fields are.
            if !found.last().is_some_and(|f| pieces::is_sheet_field(*f)) {
                found.push(id);
            }
        }
        if self.kind == KB_DOC_SCHEMATIC {
            near = self.pins_first(at, &mut found)?;
        }
        if self.kind == KB_DOC_SCHEMATIC {
            self.cells_first(at, t, scene, &mut found);
        }
        if found.is_empty() && self.kind == KB_DOC_SCHEMATIC {
            found.extend(self.body_at(at, scene));
        }
        if self.kind == KB_DOC_BOARD {
            let is_fp = |id: u64| {
                self.index
                    .get(&id)
                    .and_then(|&k| self.items.get(k))
                    .is_some_and(|r| r.kind == KB_ITEM_FOOTPRINT)
            };
            let body_info = self.footprint_bodies_with_area_at(at, t, scene, None);
            let valid_fps: HashSet<u64> = body_info.iter().map(|b| b.4).collect();
            // KiCad `FOOTPRINT::HitTestAccurate`: drop any footprint whose hull & text-free box
            // are not within click tolerance `t` (e.g. reached only via an overhanging
            // Reference/Value field), even when it would be the sole remaining candidate after
            // filtering, while keeping footprints whose visible `fp_text` piece
            // was directly hit (`pieces_tests.rs:68`).
            found.retain(|&id| {
                !is_fp(id) || valid_fps.contains(&id) || direct_text_piece_fps.contains(&id)
            });
            let min_fp_dist = body_info.iter().map(|b| b.0).fold(f64::INFINITY, f64::min);
            let one_px = if t > 0.0 { t * 0.2 } else { 0.0 };
            let fp_tier_limit = min_fp_dist + one_px + 1e-9;
            let exact_bodies: Vec<u64> = body_info
                .iter()
                .filter(|b| b.0 <= fp_tier_limit)
                .map(|b| b.4)
                .collect();
            let near_bodies: Vec<u64> = body_info
                .iter()
                .filter(|b| b.0 > fp_tier_limit)
                .map(|b| b.4)
                .collect();
            if !exact_bodies.is_empty() || !near_bodies.is_empty() || (t > 0.0 && found.len() > 1) {
                if found.is_empty() {
                    found.extend(exact_bodies);
                    found.extend(near_bodies);
                } else {
                    // Build the front directly from the ordered 1 px (`t * 0.2`) exact non-zone
                    // hits, deferring footprints to the `exact_bodies` / `near_bodies` tiers right
                    // after exact pads/pieces/tracks/vias.
                    let is_zone = |id: u64| {
                        self.index
                            .get(&id)
                            .and_then(|&k| self.items.get(k))
                            .is_some_and(|r| r.kind == KB_ITEM_ZONE)
                    };
                    let mut before =
                        Vec::with_capacity(found.len() + exact_bodies.len() + near_bodies.len());
                    let mut seen: HashSet<u64> = HashSet::new();
                    if t > 0.0 {
                        for (i, id) in self.closer_places(at, t, t * 0.2, scene)? {
                            if let Some(p) = self.pieces.of.get(i as usize).copied().filter(|p| *p != 0)
                                && !is_zone(p)
                                && seen.insert(p)
                            {
                                before.push(p);
                            }
                            if !is_zone(id) && !is_fp(id) && seen.insert(id) {
                                before.push(id);
                            }
                        }
                    } else {
                        for &id in &found {
                            if !is_zone(id) && !is_fp(id) && seen.insert(id) {
                                before.push(id);
                            }
                        }
                    }
                    // Order exact 1 px hits by KiCad 17.4 `GuessSelectionCandidates` coverage
                    // score (`pcb_track.cpp:2975` width², `pcb_selection_tool.cpp:5080`
                    // (drill/2)², `pad.cpp:3019` pad polygon area) so thin tracks and vias ending
                    // on a pad win just as in KiCad 17.4, while preserving
                    // original order on ties.
                    if before.len() > 1 {
                        let mut scored: Vec<(f64, usize, u64)> = before
                            .into_iter()
                            .enumerate()
                            .map(|(ord, id)| (self.exact_coverage_score(id, scene), ord, id))
                            .collect();
                        scored.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                        before = scored.into_iter().map(|(_, _, id)| id).collect();
                    }
                    for id in exact_bodies {
                        if seen.insert(id) {
                            before.push(id);
                        }
                    }
                    for id in near_bodies {
                        if seen.insert(id) {
                            before.push(id);
                        }
                    }
                    for id in found {
                        if seen.insert(id) {
                            before.push(id);
                        }
                    }
                    found = before;
                }
            }
            // When F.SilkS or B.SilkS is active, KiCad collects silk text by its bounding box
            // (`EDA_TEXT::TextHitTest`) before measuring stroke distance. Append
            // visible silk text items whose box inflated by `t` contains `at` so `Pick::hits_allowed`
            // can filter them (respecting the Text filter and scope) before silk preference runs.
            if let Some(active) = scene.active_layer
                && self
                    .layers
                    .iter()
                    .any(|l| l.id == active && matches!(l.name.as_str(), "F.SilkS" | "B.SilkS"))
            {
                let f_silk = self.layers.iter().find(|l| l.name == "F.SilkS").map(|l| l.id);
                let b_silk = self.layers.iter().find(|l| l.name == "B.SilkS").map(|l| l.id);
                let on_silk = |layer: i32| f_silk == Some(layer) || b_silk == Some(layer);
                for i in scene.places().on(on_silk) {
                    let item = &scene.items()[i];
                    if !scene.shows(i) {
                        continue;
                    }
                    let owner_raw = self
                        .owners
                        .get(i)
                        .and_then(|&o| self.items.get(o as usize).map(|r| (o, r)));
                    let cached_box = owner_raw.and_then(|(o, r)| {
                        if !matches!(r.kind, KB_ITEM_TEXT | KB_ITEM_FIELD) {
                            return None;
                        }
                        let key = if (r.uuid_hi, r.uuid_lo) != (0, 0) {
                            (r.uuid_hi, r.uuid_lo)
                        } else {
                            (0, o as u64)
                        };
                        self.text_boxes.get(&key).copied()
                    });
                    // Admit both stroked/text shapes AND outline-font `Shape::Polygon` glyphs
                    // whose raw owner is a text/field with a cached `level_box`, keeping ordinary silk polygons excluded.
                    if !matches!(item.shape, Shape::Text(..) | Shape::Strokes(..))
                        && cached_box.is_none()
                    {
                        continue;
                    }
                    if let Some((origin, sin, cos, local)) = cached_box {
                        // KiCad `EDA_TEXT::TextHitTest` (`common/eda_text.cpp:891-896`):
                        // inverse-rotate `at` around `origin` and test against inflated `level_box`.
                        let dx = at[0] - origin[0];
                        let dy = at[1] - origin[1];
                        let u = dx * cos - dy * sin;
                        let v = dx * sin + dy * cos;
                        if u < local[0] - t
                            || u > local[2] + t
                            || v < local[1] - t
                            || v > local[3] + t
                        {
                            continue;
                        }
                    } else {
                        let b = item.bounds();
                        if at[0] < b[0] - t
                            || at[0] > b[2] + t
                            || at[1] < b[1] - t
                            || at[1] > b[3] + t
                        {
                            continue;
                        }
                        // Coarse AABB prefilter passed; for rotated `Shape::Strokes`, test distance
                        // to the tight stroke convex hull.
                        if matches!(item.shape, Shape::Strokes(..)) {
                            let mut pts = Vec::new();
                            collect_shape_hull_points(&item.shape, &mut pts);
                            let hull = convex_hull_2d(pts);
                            if !point_within_convex_hull(at, &hull, t) {
                                continue;
                            }
                        }
                    }
                    let piece_id = scene.piece_at(i);
                    let target_id = if let Some(pid) = piece_id.filter(|&p| !pieces::is_pad(p)) {
                        Some(pid)
                    } else if self
                        .index
                        .get(&item.id)
                        .and_then(|&k| self.items.get(k))
                        .is_some_and(|r| matches!(r.kind, KB_ITEM_TEXT | KB_ITEM_FIELD))
                    {
                        Some(item.id)
                    } else {
                        None
                    };
                    if let Some(tid) = target_id
                        && !found.contains(&tid)
                    {
                        found.push(tid);
                    }
                }
            }
        }
        // Within a stitching area there is nothing drawn of it. A click there means it when there is nothing but pours
        // of zones that are larger, away from their edges.
        if let Some((area, size)) = self.area_at(at)? {
            let mut only = true;
            for id in &found {
                let zone = self.index.get(id).and_then(|&k| self.items.get(k)).is_some_and(|r| r.kind == KB_ITEM_ZONE);
                only = zone && match self.figure(*id)?.map(|d| d.figure) {
                    Some(crate::editors::corners::Figure::Poly(rings)) => rings.first().is_some_and(|r| stitching::extent(r) >= size)
                        && !rings.iter().any(|r| (0..r.len()).any(|i| point_to_segment_dist(at, r[i], r[(i + 1) % r.len()]) <= t)),
                    _ => false,
                };
                if !only { break; }
            }
            if only && scene.places().of(area).any(|i| scene.shows(i)) {
                found.insert(0, area);
            }
        }
        found.extend(near);
        // Last on a board: the order by exact hits knows the lines and letters of a table, not its cells.
        if self.kind == KB_DOC_BOARD {
            self.cells_first(at, t, scene, &mut found);
        }
        Ok(found)
    }

    /// Apply KiCad 17.4's post-filter oversized-footprint last-resort penalty, silkscreen-layer
    /// preference, `1.5×` adjacent-score cutoff, and active-layer preference
    /// (`pcb_selection_tool.cpp:4714-5165`) to already-filtered board hit candidates.
    /// Puts the cell that is at `at` before its table, also where the click is on a letter or a line of it.
    fn cells_first(&self, at: XY, t: f64, scene: &Scene, found: &mut Vec<u64>) {
        for &table in self.pieces.table_cells.keys() {
            if scene.places().around(table).is_none() {
                continue;
            }
            let Some(cell) = self.table_cell_at(table, at, t) else { continue };
            found.retain(|id| *id != cell);
            let place = found.iter().position(|id| *id == table).unwrap_or_else(|| {
                found.push(table);
                found.len() - 1
            });
            found.insert(place, cell);
        }
    }
    /// The hits in the order in which KiCad would offer them. A cell stays right before its table.
    pub(super) fn prefer_active_layer_hits(&self, filtered: &[u64], at: XY, t: f64, view_mm: Option<XY>, scene: &Scene) -> R<Vec<u64>> {
        let cells: Vec<(u64, u64)> = filtered.iter().filter(|id| pieces::is_table_cell(**id)).filter_map(|id| Some((*id, self.owner(*id).ok()?))).filter(|(_, table)| filtered.contains(table)).collect();
        if cells.is_empty() {
            return self.ranked_hits(filtered, at, t, view_mm, scene);
        }
        let whole: Vec<u64> = filtered.iter().copied().filter(|id| !cells.iter().any(|c| c.0 == *id)).collect();
        let mut out = self.ranked_hits(&whole, at, t, view_mm, scene)?;
        for (cell, table) in cells {
            if let Some(place) = out.iter().position(|id| *id == table) {
                out.insert(place, cell);
            }
        }
        Ok(out)
    }
    fn ranked_hits(
        &self,
        filtered: &[u64],
        at: XY,
        t: f64,
        view_mm: Option<XY>,
        scene: &Scene,
    ) -> R<Vec<u64>> {
        if self.kind != KB_DOC_BOARD || filtered.is_empty() {
            return Ok(filtered.to_vec());
        }
        let is_fp = |id: u64| {
            self.index
                .get(&id)
                .and_then(|&k| self.items.get(k))
                .is_some_and(|r| r.kind == KB_ITEM_FOOTPRINT)
        };
        let fp_filter: HashSet<u64> = filtered.iter().copied().filter(|&id| is_fp(id)).collect();
        // Fast path: singleton non-footprint needs neither hull check nor ranking.
        if fp_filter.is_empty() && filtered.len() <= 1 {
            return Ok(filtered.to_vec());
        }
        let body_info = if fp_filter.is_empty() {
            Vec::new()
        } else {
            self.footprint_bodies_with_area_at(at, t, scene, Some(&fp_filter))
        };
        let body_dists: HashMap<u64, f64> = body_info
            .iter()
            .map(|&(dist, _, _, _, id)| (id, dist))
            .collect();
        let body_areas: HashMap<u64, f64> = body_info
            .iter()
            .map(|&(_, area, _, _, id)| (id, area))
            .collect();
        let body_center_dists: HashMap<u64, f64> = body_info
            .iter()
            .map(|&(_, _, _, cdist, id)| (id, cdist))
            .collect();
        let body_boxes: HashMap<u64, [f64; 4]> = body_info
            .iter()
            .map(|&(_, _, bbox, _, id)| (id, bbox))
            .collect();

        // 1. Oversized-footprint last-resort penalty (`pcb_selection_tool.cpp:4714-4732`) &
        //    non-hull footprint drop:
        //    - Drop any footprint not in `body_areas` (even when `filtered.len() == 1`) so
        //      overhanging fields or `fp_text user` pieces outside `GetBoundingBox(false) ± t`
        //      never select their owning footprint when Text is filtered off (`R34`/`TP9`/`R19`).
        //    - A hull-covering footprint whose text-free body box (`GetBoundingBox(false)`) is
        //      strictly wider or taller than the viewport yields to every non-oversized competitor
        //      while remaining selectable when alone.
        let valid_view = view_mm.filter(|[vw, vh]| vw.is_finite() && vh.is_finite() && *vw > 0.0 && *vh > 0.0);
        let mut normal = Vec::with_capacity(filtered.len());
        let mut oversized = Vec::new();
        for &id in filtered {
            if is_fp(id) {
                if !body_areas.contains_key(&id) {
                    continue;
                }
                if let Some([vw, vh]) = valid_view
                    && body_boxes
                        .get(&id)
                        .copied()
                        .or_else(|| self.footprint_text_free_aabb(id, scene))
                        .is_some_and(|b| (b[2] - b[0]) > vw || (b[3] - b[1]) > vh)
                {
                    oversized.push(id);
                } else {
                    normal.push(id);
                }
            } else {
                normal.push(id);
            }
        }

        // Compute `exact_ids` (1 px non-zone non-footprint hits) and `min_non_fp_dist` BEFORE
        // sorting `fp_slots`, so `minSlop + 1 px` accounts for both direct (0 mm) and near
        // (`<= 1 px`) non-footprint hits.
        let is_zone = |id: u64| {
            self.index
                .get(&id)
                .and_then(|&k| self.items.get(k))
                .is_some_and(|r| r.kind == KB_ITEM_ZONE)
        };
        let one_px = if t > 0.0 { t * 0.2 } else { 0.0 };
        let mut exact_ids: HashSet<u64> = HashSet::new();
        let mut min_non_fp_dist = f64::INFINITY;
        if normal.len() > 1 {
            if t > 0.0 {
                for (i, id) in self.places_matching(at, one_px, scene, |_| true)? {
                    if let Some(p) = self.pieces.of.get(i as usize).copied().filter(|p| *p != 0)
                        && !is_zone(p)
                    {
                        exact_ids.insert(p);
                    }
                    if !is_zone(id) && !is_fp(id) {
                        exact_ids.insert(id);
                    }
                }
                if !body_dists.is_empty() && normal.iter().any(|id| exact_ids.contains(id)) {
                    let mut zero_hit = false;
                    for (i, id) in self.places_matching(at, 0.0, scene, |_| true)? {
                        let p_hit = self
                            .pieces
                            .of
                            .get(i as usize)
                            .copied()
                            .filter(|&p| p != 0 && !is_zone(p))
                            .is_some_and(|p| normal.contains(&p));
                        let id_hit = !is_zone(id) && !is_fp(id) && normal.contains(&id);
                        if p_hit || id_hit {
                            zero_hit = true;
                            break;
                        }
                    }
                    if zero_hit {
                        min_non_fp_dist = 0.0;
                    } else {
                        for &id in &normal {
                            if exact_ids.contains(&id) {
                                min_non_fp_dist =
                                    min_non_fp_dist.min(self.non_fp_item_distance(id, at, scene));
                            }
                        }
                    }
                }
            } else {
                for &id in &normal {
                    if !is_zone(id) && !is_fp(id) {
                        exact_ids.insert(id);
                        min_non_fp_dist = 0.0;
                    }
                }
            }
        }

        // Recompute `minSlop + 1 px` tier over surviving `normal` footprints after selection
        // filtering and oversized demotion.
        let best_fp_dist = normal
            .iter()
            .filter_map(|id| body_dists.get(id).copied())
            .fold(f64::INFINITY, f64::min);
        let min_slop = best_fp_dist.min(min_non_fp_dist);
        let fp_tier_limit = min_slop + one_px + 1e-9;
        let fp_slots: Vec<usize> = normal
            .iter()
            .enumerate()
            .filter_map(|(idx, id)| body_dists.contains_key(id).then_some(idx))
            .collect();
        if fp_slots.len() > 1 {
            let mut fps: Vec<u64> = fp_slots.iter().map(|&idx| normal[idx]).collect();
            fps.sort_by(|a, b| {
                let da = body_dists.get(a).copied().unwrap_or(f64::INFINITY);
                let db = body_dists.get(b).copied().unwrap_or(f64::INFINITY);
                let ta = da <= fp_tier_limit;
                let tb = db <= fp_tier_limit;
                let aa = body_areas.get(a).copied().unwrap_or(f64::INFINITY);
                let ab = body_areas.get(b).copied().unwrap_or(f64::INFINITY);
                let ca = body_center_dists.get(a).copied().unwrap_or(f64::INFINITY);
                let cb = body_center_dists.get(b).copied().unwrap_or(f64::INFINITY);
                (!ta)
                    .cmp(&(!tb))
                    .then_with(|| if ta { std::cmp::Ordering::Equal } else { da.total_cmp(&db) })
                    .then(aa.total_cmp(&ab))
                    .then(ca.total_cmp(&cb))
                    .then(a.cmp(b))
            });
            for (slot, id) in fp_slots.into_iter().zip(fps) {
                normal[slot] = id;
            }
        }
        let exact_body_ids: HashSet<u64> = body_dists
            .iter()
            .filter(|&(_, &d)| d <= fp_tier_limit)
            .map(|(&id, _)| id)
            .collect();

        let Some(active) = scene.active_layer else {
            normal.extend(oversized);
            return Ok(normal);
        };
        if normal.len() <= 1 {
            normal.extend(oversized);
            return Ok(normal);
        }

        let active_name = self
            .layers
            .iter()
            .find(|l| l.id == active)
            .map(|l| l.name.as_str());

        // 2. Silkscreen-layer preference (`pcb_selection_tool.cpp:4988-5016`):
        //    when F.SilkS or B.SilkS is active, single-layer silk items on either silk layer
        //    take precedence over all non-silk items.
        let (mut primary, mut tail) = if matches!(active_name, Some("F.SilkS" | "B.SilkS")) {
            let f_silk = self.layers.iter().find(|l| l.name == "F.SilkS").map(|l| l.id);
            let b_silk = self.layers.iter().find(|l| l.name == "B.SilkS").map(|l| l.id);
            let mut silk = Vec::new();
            let mut other = Vec::new();
            for &id in &normal {
                if self.is_single_layer_silk_item(id, f_silk, b_silk, scene) {
                    silk.push(id);
                } else {
                    other.push(id);
                }
            }
            if !silk.is_empty() && !other.is_empty() {
                (silk, other)
            } else {
                (normal, Vec::new())
            }
        } else {
            (normal, Vec::new())
        };

        // 3. Exact 1 px + 1.5× adjacent-score cutoff + active-layer preference
        //    (`pcb_selection_tool.cpp:5115-5165`) on `primary`.
        if primary.len() > 1 {
            let exact_prefix_len = primary
                .iter()
                .take_while(|&&id| exact_ids.contains(&id) || exact_body_ids.contains(&id))
                .count();
            if exact_prefix_len > 1 {
                let score_of = |id: u64| -> f64 {
                    body_areas
                        .get(&id)
                        .copied()
                        .unwrap_or_else(|| self.exact_coverage_score(id, scene))
                };
                let mut surviving = 1usize;
                let mut prev = score_of(primary[0]);
                for &id in &primary[1..exact_prefix_len] {
                    let s = score_of(id);
                    if s.is_finite() && prev.is_finite() && s > prev * 1.5 {
                        break;
                    }
                    surviving += 1;
                    prev = s;
                }
                if surviving > 1 {
                    let active_cu = active_name.and_then(copper_stack_index);
                    let mut on_active = Vec::new();
                    let mut off_active = Vec::new();
                    for &id in &primary[..surviving] {
                        if self.is_item_on_layer(id, active, active_cu, scene) {
                            on_active.push(id);
                        } else {
                            off_active.push(id);
                        }
                    }
                    if !on_active.is_empty() && !off_active.is_empty() {
                        let mut reordered = Vec::with_capacity(primary.len());
                        reordered.extend(on_active);
                        reordered.extend(off_active);
                        reordered.extend_from_slice(&primary[surviving..]);
                        primary = reordered;
                    }
                }
            }
        }

        primary.append(&mut tail);
        primary.extend(oversized);
        Ok(primary)
    }

    /// Euclidean distance from `at` to the nearest drawn primitive of a non-footprint item
    /// (used for `minSlop + 1 px` when a track/via/pad is within 1 px but not at 0 mm).
    fn non_fp_item_distance(&self, id: u64, at: XY, scene: &Scene) -> f64 {
        let shape_dist = |shape: &Shape| -> f64 {
            match shape {
                Shape::Line(a, b, w) => (point_to_segment_dist(at, *a, *b) - *w * 0.5).max(0.0),
                Shape::Circle(c, r, w) => {
                    ((at[0] - c[0]).hypot(at[1] - c[1]) - (*r + *w * 0.5)).max(0.0)
                }
                _ => {
                    let mut pts = Vec::new();
                    collect_shape_hull_points(shape, &mut pts);
                    hull_distance(at, &convex_hull_2d(pts))
                }
            }
        };
        let mut best = f64::INFINITY;
        if pieces::is_piece(id) {
            for &(idx, pid) in scene.pieces.iter() {
                if pid == id
                    && let Some(item) = scene.items().get(idx as usize)
                {
                    best = best.min(shape_dist(&item.shape));
                }
            }
        } else {
            for i in scene.places().of(id) {
                best = best.min(shape_dist(&scene.items()[i].shape));
            }
        }
        best
    }

    fn is_single_layer_silk_item(
        &self,
        id: u64,
        f_silk: Option<i32>,
        b_silk: Option<i32>,
        scene: &Scene,
    ) -> bool {
        let on_silk = |layer: i32| f_silk == Some(layer) || b_silk == Some(layer);
        if pieces::is_piece(id) && !pieces::is_pad(id) {
            return scene.pieces.iter().any(|&(idx, pid)| {
                pid == id
                    && scene
                        .items()
                        .get(idx as usize)
                        .is_some_and(|item| on_silk(item.layer))
            });
        }
        // `pcb_selection_tool.cpp:4956-4962`: single-layer silk types exclude dimensions.
        let is_silk_type = self
            .index
            .get(&id)
            .and_then(|&k| self.items.get(k))
            .is_some_and(|r| matches!(r.kind, KB_ITEM_TEXT | KB_ITEM_FIELD | KB_ITEM_GRAPHIC));
        is_silk_type && scene.places().of(id).any(|i| on_silk(scene.items()[i].layer))
    }

    /// Text-free body AABB (`FOOTPRINT::GetBoundingBox(false)`, `footprint.cpp:2413-2450`) for a
    /// single footprint ID, excluding annotation layers (`Cmts.User`/`Dwgs.User`/`Eco1.User`/
    /// `Eco2.User`) when non-annotation body geometry exists.
    fn footprint_text_free_aabb(&self, fp_id: u64, scene: &Scene) -> Option<[f64; 4]> {
        let has_owners = self.owners.len() == scene.items().len();
        let annotation_layers: HashSet<i32> = self
            .layers
            .iter()
            .filter(|l| matches!(l.name.as_str(), "Cmts.User" | "Dwgs.User" | "Eco1.User" | "Eco2.User"))
            .map(|l| l.id)
            .collect();
        let mut core_bbox: Option<[f64; 4]> = None;
        let mut all_bbox: Option<[f64; 4]> = None;
        for i in scene.places().of(fp_id) {
            let item = &scene.items()[i];
            let piece_id = scene.piece_at(i);
            let is_text_or_img = if has_owners {
                self.owners
                    .get(i)
                    .and_then(|&o| self.items.get(o as usize))
                    .is_some_and(|r| {
                        matches!(r.kind, KB_ITEM_FIELD | KB_ITEM_TEXT | KB_ITEM_IMAGE)
                    })
            } else {
                piece_id.is_some_and(|p| !pieces::is_pad(p))
                    || matches!(item.shape, Shape::Text(..) | Shape::Strokes(..))
            };
            if is_text_or_img {
                continue;
            }
            let b = item.bounds();
            all_bbox = Some(match all_bbox {
                Some(a) => [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])],
                None => b,
            });
            if !annotation_layers.contains(&item.layer) {
                core_bbox = Some(match core_bbox {
                    Some(a) => [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])],
                    None => b,
                });
            }
        }
        let anchor_seed = self
            .index
            .get(&fp_id)
            .and_then(|&k| self.items.get(k))
            .map(|raw| {
                let (ax, ay) = (mm(raw.at_x), mm(raw.at_y));
                [ax - 0.25, ay - 0.25, ax + 0.25, ay + 0.25]
            });
        match (core_bbox.or(all_bbox), anchor_seed) {
            (Some(b), Some(s)) => Some([b[0].min(s[0]), b[1].min(s[1]), b[2].max(s[2]), b[3].max(s[3])]),
            (Some(b), None) => Some(b),
            (None, Some(s)) => Some(s),
            (None, None) => None,
        }
    }

    fn is_item_on_layer(
        &self,
        id: u64,
        active_layer: i32,
        active_cu: Option<u32>,
        scene: &Scene,
    ) -> bool {
        if pieces::is_pad(id) {
            return scene.pieces.iter().any(|&(idx, pid)| {
                pid == id
                    && scene
                        .items()
                        .get(idx as usize)
                        .is_some_and(|item| item.layer == active_layer)
            });
        }
        if let Some(raw) = self.index.get(&id).and_then(|&k| self.items.get(k)) {
            if raw.kind == KB_ITEM_VIA {
                // `PCB_VIA::IsOnLayer` (`pcb_track.cpp:1852`): every copper layer in its drill span.
                if let Some(ca) = active_cu
                    && let Ok(expr) = self.expression(*raw)
                    && let Some(layers_node) = expr.get("layers")
                {
                    let l1 = copper_stack_index(&layers_node.arg(0));
                    let l2 = copper_stack_index(&layers_node.arg(1));
                    if let (Some(a), Some(b)) = (l1, l2) {
                        return a.min(b) <= ca && ca <= a.max(b);
                    }
                }
                return false;
            }
        }
        scene.places().of(id).any(|i| scene.items()[i].layer == active_layer)
    }

    /// Visible board footprints whose convex body hull (pads + drawings, excluding text fields)
    /// contains `at`, sorted by smallest hull area first (`FOOTPRINT::HitTestAccurate`).
    /// Matches KiCad `GetBoundingHull` (`footprint.cpp:2608`) + `pcb_selection_tool.cpp:4194-4268`:
    /// hull geometry includes hidden non-text layers (e.g. `F.Fab`/`F.CrtYd`), while eligibility
    /// requires the footprint's `FRONT`/`BACK` side not to be veiled and at least one non-text
    /// body primitive to be visible.
    /// Returns `(hull_dist, hull_area, text_free_aabb, center_dist, footprint_id)` for each
    /// eligible footprint passing KiCad's two-test collector gate (`collectors.cpp:438,516`,
    /// `footprint.cpp:2413,2623,2958-2968`): `at` inside anchor-seeded `GetBoundingBox(false) ± tol`
    /// AND `hull_distance(at, GetBoundingHull) <= tol`.
    /// Sorted by KiCad's `minSlop + 1 px` tier (`hull_dist <= min_dist + tol * 0.2` grouped by
    /// smallest hull area first, followed by further hits ordered by `(hull_dist, area)`).
    fn footprint_bodies_with_area_at(
        &self,
        at: XY,
        tol: f64,
        scene: &Scene,
        only: Option<&HashSet<u64>>,
    ) -> Vec<(f64, f64, [f64; 4], f64, u64)> {
        use crate::canvas::class::{BACK, FRONT};
        let tol = tol.max(0.0);
        let back = self.layers.iter().find(|l| l.name == "B.Cu").map(|l| l.id);
        let has_owners = self.owners.len() == scene.items().len();
        let candidates: HashSet<u64> = if let Some(fp_set) = only {
            fp_set
                .iter()
                .copied()
                .filter(|id| {
                    self.index
                        .get(id)
                        .and_then(|&k| self.items.get(k))
                        .filter(|t| t.kind == KB_ITEM_FOOTPRINT)
                        .is_some_and(|raw| {
                            let side = if Some(raw.layer) == back { BACK } else { FRONT };
                            scene.veiled & side == 0
                        })
                })
                .collect()
        } else {
            // Pass 1: the boxes of the footprints that are not veiled, from those the scene already has for
            // its shapes. Without an owner for each shape, `boxes_by_run` goes by the item itself.
            let on_footprint = |i: usize| {
                let owner = self.items.get(self.owners[i] as usize)?;
                match owner.kind {
                    KB_ITEM_FIELD | KB_ITEM_IMAGE => None,
                    KB_ITEM_FOOTPRINT => Some(owner),
                    _ if owner.parent == KB_NONE => None,
                    _ => self.items.get(owner.parent as usize).filter(|p| p.kind == KB_ITEM_FOOTPRINT),
                }
            };
            // Only of those with anything here. The margin is for what gets lost in adding `tol`: the boxes below decide.
            let far = tol + 1e-6;
            let near = scene.places().over([at[0] - far, at[1] - far, at[0] + far, at[1] + far]);
            let aabbs = boxes_by_run(near.flat_map(|(_, places)| places).filter_map(|i| {
                let (item, b) = (&scene.items()[i], &scene.boxes()[i]);
                let raw = if has_owners {
                    on_footprint(i)?
                } else {
                    if scene.piece_at(i).is_some_and(|p| !pieces::is_pad(p)) || matches!(item.shape, Shape::Text(..) | Shape::Strokes(..)) {
                        return None;
                    }
                    self.index.get(&item.id).and_then(|&k| self.items.get(k)).filter(|t| t.kind == KB_ITEM_FOOTPRINT)?
                };
                let side = if Some(raw.layer) == back { BACK } else { FRONT };
                (scene.veiled & side == 0).then_some((item.id, *b))
            }));
            aabbs
                .into_iter()
                .filter(|(_, b)| {
                    at[0] >= b[0] - tol
                        && at[0] <= b[2] + tol
                        && at[1] >= b[1] - tol
                        && at[1] <= b[3] + tol
                })
                .map(|(id, _)| id)
                .collect()
        };
        if candidates.is_empty() {
            return Vec::new();
        }
        // A body stays what it is as long as the drawing does. Only what is shown of it can change.
        let keyed = has_owners.then(|| scene.named_state()).flatten().map(|state| (state, self.rev));
        let mut kept = self.bodies.borrow_mut();
        if keyed.is_none() || kept.0 != keyed {
            *kept = (keyed, HashMap::new());
        }
        let mut matched: Vec<(f64, f64, [f64; 4], f64, u64)> = Vec::new();
        for id in candidates {
            let body = kept.1.entry(id).or_insert_with(|| self.footprint_body(id, scene));
            if !body.drawn || !body.places.iter().any(|&i| scene.shows(i as usize)) {
                continue;
            }
            // Two-test collector gate (`collectors.cpp:438,516`): require `at` inside `tf_box ± tol` BEFORE running `convex_hull_2d`,
            // which also avoids computing hulls for footprints whose text-free box misses `at`.
            let tf_box = body.tf_box;
            if at[0] < tf_box[0] - tol
                || at[0] > tf_box[2] + tol
                || at[1] < tf_box[1] - tol
                || at[1] > tf_box[3] + tol
            {
                continue;
            }
            if let Some(points) = body.points.take() {
                body.hull = convex_hull_2d(outermost(points));
            }
            let hull = &body.hull;
            let hull_dist = hull_distance(at, hull);
            if hull_dist <= tol + 1e-9 {
                let area = convex_hull_area(hull);
                let (cx, cy) = hull.iter().fold((0.0, 0.0), |acc, p| (acc.0 + p[0], acc.1 + p[1]));
                let n = hull.len().max(1) as f64;
                let dist = (at[0] - cx / n).hypot(at[1] - cy / n);
                matched.push((hull_dist, area, tf_box, dist, id));
            }
        }
        let min_dist = matched.iter().map(|b| b.0).fold(f64::INFINITY, f64::min);
        let tier_limit = min_dist + (if tol > 0.0 { tol * 0.2 } else { 0.0 }) + 1e-9;
        matched.sort_by(|a, b| {
            let ta = a.0 <= tier_limit;
            let tb = b.0 <= tier_limit;
            (!ta)
                .cmp(&(!tb))
                .then_with(|| if ta { std::cmp::Ordering::Equal } else { a.0.total_cmp(&b.0) })
                .then(a.1.total_cmp(&b.1))
                .then(a.3.total_cmp(&b.3))
                .then(a.4.cmp(&b.4))
        });
        matched
    }

    /// What `footprint_bodies_with_area_at` has to know of one footprint, wherever the pointer is.
    fn footprint_body(&self, id: u64, scene: &Scene) -> Body {
        let has_owners = self.owners.len() == scene.items().len();
        let annotation_layers: HashSet<i32> = self
            .layers
            .iter()
            .filter(|l| matches!(l.name.as_str(), "Cmts.User" | "Dwgs.User" | "Eco1.User" | "Eco2.User"))
            .map(|l| l.id)
            .collect();
        // Per-parent cache for `fp_text user` / `fp_text_box` classification, supporting both
        // UUID-keyed nodes and legacy unkeyed siblings matched in visible source order.
        let mut fp_user_texts: HashMap<u32, (HashSet<(u64, u64)>, HashMap<u32, bool>)> =
            HashMap::new();
        let mut is_user_text = |owner_idx: u32| -> bool {
            let Some(child) = self.items.get(owner_idx as usize) else {
                return false;
            };
            if child.parent == KB_NONE {
                return false;
            }
            let (uuids, by_order) = fp_user_texts.entry(child.parent).or_insert_with(|| {
                let mut set = HashSet::new();
                let mut unkeyed_roles: Vec<bool> = Vec::new();
                if let Some(parent_raw) = self.items.get(child.parent as usize)
                    && let Ok(fp_expr) = self.expression(*parent_raw)
                {
                    for node in fp_expr.items().iter().skip(1) {
                        if !matches!(node.key(), "fp_text" | "fp_text_box") {
                            continue;
                        }
                        // Skip hidden text nodes just as `board.blood:130` does.
                        let hidden = node.flag("hide")
                            || node.get("hide").is_some_and(|h| h.arg(0) != "no")
                            || node.get("effects").is_some_and(|e| {
                                e.flag("hide") || e.get("hide").is_some_and(|h| h.arg(0) != "no")
                            });
                        if hidden {
                            continue;
                        }
                        let is_user = node.key() == "fp_text_box"
                            || (node.key() == "fp_text" && node.arg(0) == "user");
                        if let Some(u) = node
                            .get("uuid")
                            .or_else(|| node.get("tstamp"))
                            .and_then(|n| uuid_words(&n.arg(0)))
                        {
                            if is_user {
                                set.insert(u);
                            }
                        } else {
                            unkeyed_roles.push(is_user);
                        }
                    }
                }
                let mut order_map = HashMap::new();
                if !unkeyed_roles.is_empty() {
                    let mut k = 0usize;
                    for (idx, r) in self.items.iter().enumerate() {
                        if r.parent == child.parent
                            && r.kind == KB_ITEM_TEXT
                            && (r.uuid_hi, r.uuid_lo) == (0, 0)
                        {
                            if let Some(&role) = unkeyed_roles.get(k) {
                                order_map.insert(idx as u32, role);
                            }
                            k += 1;
                        }
                    }
                }
                (set, order_map)
            });
            if (child.uuid_hi, child.uuid_lo) != (0, 0) {
                uuids.contains(&(child.uuid_hi, child.uuid_lo))
            } else {
                by_order.get(&owner_idx).copied().unwrap_or(false)
            }
        };
        // Its hull points and text-free body box.
        let (mut points, mut drawn, mut places) = (Vec::new(), false, Vec::new());
        let mut user_text_ink: BTreeMap<u32, (XY, f64, f64, [f64; 4])> = BTreeMap::new();
        let mut core_aabb: Option<[f64; 4]> = None;
        let mut all_body_aabb: Option<[f64; 4]> = None;
        let grow = |a: &mut Option<[f64; 4]>, b: [f64; 4]| {
            *a = Some(a.map_or(b, |a| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]));
        };
        for i in scene.places().of(id) {
            let item = &scene.items()[i];
            let piece_id = scene.piece_at(i);
            let (in_hull, in_text_free) = if has_owners {
                let owner_idx = self.owners[i];
                match self.items.get(owner_idx as usize).map(|r| r.kind) {
                    Some(KB_ITEM_FIELD | KB_ITEM_IMAGE) => (false, false),
                    Some(KB_ITEM_TEXT) => (is_user_text(owner_idx), false),
                    _ => (true, true),
                }
            } else if piece_id.is_some_and(|p| !pieces::is_pad(p))
                || matches!(item.shape, Shape::Text(..) | Shape::Strokes(..))
            {
                (false, false)
            } else {
                (true, true)
            };
            if !in_hull {
                continue;
            }
            places.push(i as u32);
            if in_text_free {
                let b = item.bounds();
                grow(&mut all_body_aabb, b);
                if !annotation_layers.contains(&item.layer) {
                    grow(&mut core_aabb, b);
                }
            } else if has_owners {
                // KiCad `PCB_TEXT::buildBoundingHull` (`pcb_text.cpp:756-781, 857-865`): unrotate all rendered ink primitives of an
                // `fp_text user` into its local frame, take ONE ink bounding rectangle, then
                // rotate the 4 corners back into world coordinates.
                let owner_idx = self.owners[i];
                if let Some(raw) = self.items.get(owner_idx as usize) {
                    let key = if (raw.uuid_hi, raw.uuid_lo) != (0, 0) {
                        (raw.uuid_hi, raw.uuid_lo)
                    } else {
                        (0, owner_idx as u64)
                    };
                    let (origin, sin, cos) = self
                        .text_boxes
                        .get(&key)
                        .map(|&(o, s, c, _)| (o, s, c))
                        .unwrap_or(([mm(raw.at_x), mm(raw.at_y)], 0.0, 1.0));
                    let entry = user_text_ink.entry(owner_idx).or_insert((
                        origin,
                        sin,
                        cos,
                        [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY],
                    ));
                    let mut add_pt = |p: XY, hw: f64| {
                        let dx = p[0] - origin[0];
                        let dy = p[1] - origin[1];
                        let u = dx * cos - dy * sin;
                        let v = dx * sin + dy * cos;
                        entry.3[0] = entry.3[0].min(u - hw);
                        entry.3[1] = entry.3[1].min(v - hw);
                        entry.3[2] = entry.3[2].max(u + hw);
                        entry.3[3] = entry.3[3].max(v + hw);
                    };
                    const ARC_LOW_DEF: f64 = 0.020;
                    match &item.shape {
                        Shape::Strokes(lines, w, ..) => {
                            let hw = (*w * 0.5).max(0.0) + ARC_LOW_DEF;
                            for line in lines.iter() {
                                for &p in line {
                                    add_pt(p, hw);
                                }
                            }
                            continue;
                        }
                        Shape::Polygon(pts, w) => {
                            let hw = (*w * 0.5).max(0.0) + ARC_LOW_DEF;
                            for &p in pts.iter() {
                                add_pt(p, hw);
                            }
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            let is_pad = piece_id.is_some_and(pieces::is_pad)
                || (has_owners
                    && self
                        .items
                        .get(self.owners[i] as usize)
                        .is_some_and(|r| r.kind == KB_ITEM_PAD));
            collect_shape_hull_points_with_min(
                &item.shape,
                if is_pad { 16.0 } else { 8.0 },
                &mut points,
            );
            drawn = true;
        }
        for (origin, sin, cos, [u0, v0, u1, v1]) in user_text_ink.into_values() {
            if u0 <= u1 && v0 <= v1 {
                drawn = true;
                for [u, v] in [[u0, v0], [u1, v0], [u1, v1], [u0, v1]] {
                    points.push([origin[0] + u * cos + v * sin, origin[1] - u * sin + v * cos]);
                }
            }
        }
        // KiCad `FOOTPRINT::GetBoundingBox(false)` (`footprint.cpp:2413`): always seed ±0.25 mm
        // around the footprint anchor, unioned with non-annotation body geometry (falling back
        // to all body geometry when only annotation drawings exist).
        let anchor_seed = self
            .index
            .get(&id)
            .and_then(|&k| self.items.get(k))
            .map(|raw| {
                let (ax, ay) = (mm(raw.at_x), mm(raw.at_y));
                [ax - 0.25, ay - 0.25, ax + 0.25, ay + 0.25]
            });
        let mut tf_box = core_aabb.or(all_body_aabb);
        if let Some(seed) = anchor_seed {
            grow(&mut tf_box, seed);
        }
        Body { places, drawn, tf_box: tf_box.unwrap_or_default(), points: Some(points), hull: vec![] }
    }

    /// KiCad 17.4 `GuessSelectionCandidates` coverage area score for an exact 1 px board hit:
    /// - Track / routed arc (`PCB_TRACK::GetCoverageArea`, `pcb_track.cpp:2975`): `width²`.
    /// - Via (`pcb_selection_tool.cpp:5080`): `(drill / 2)²`.
    /// - Pad piece (`pad.cpp:3019`): convex-hull area of its drawn pad geometry.
    /// - Other items: bounding-box area (or `f64::INFINITY` if no drawn geometry).
    fn exact_coverage_score(&self, id: u64, scene: &Scene) -> f64 {
        if pieces::is_pad(id) {
            let shapes = scene.pieces.iter().filter_map(|&(idx, pid)| {
                (pid == id)
                    .then(|| scene.items().get(idx as usize).map(|item| &item.shape))
                    .flatten()
            });
            let area = statistics::pad_union_area_mm2(shapes);
            return if area > 0.0 { area } else { f64::INFINITY };
        }
        if let Some(raw) = self.index.get(&id).and_then(|&k| self.items.get(k)) {
            if raw.kind == KB_ITEM_TRACK {
                for i in scene.places().of(id) {
                    match scene.items()[i].shape {
                        Shape::Line(_, _, w) | Shape::Arc(_, _, _, _, w) if w > 0.0 => {
                            return w * w;
                        }
                        _ => {}
                    }
                }
            } else if raw.kind == KB_ITEM_VIA {
                if let Ok(expr) = self.expression(*raw)
                    && let Some(d) = expr.get("drill").and_then(|n| n.arg(0).parse::<f64>().ok())
                    && d > 0.0
                {
                    let r = d * 0.5;
                    return r * r;
                }
            }
        }
        if let Some(b) = scene.bounds_of(&[id]) {
            ((b[2] - b[0]).max(0.01)) * ((b[3] - b[1]).max(0.01))
        } else {
            f64::INFINITY
        }
    }
    /// The symbol whose body has `at` in its box, also where nothing is drawn: the one with the nearest middle.
    /// As in KiCad neither pins nor fields belong to the body.
    fn body_at(&self, at: XY, scene: &Scene) -> Option<u64> {
        let mut bodies: HashMap<u64, [f64; 4]> = HashMap::new();
        let fields: Vec<i32> = self.layers.iter().filter(|l| l.is_field()).map(|l| l.id).collect();
        let mut pins = scene.pieces.iter().map(|p| p.0 as usize).peekable();
        for (i, item) in scene.items().iter().enumerate() {
            while pins.next_if(|p| *p < i).is_some() {}
            if pins.peek() == Some(&i) || fields.contains(&item.layer) {
                continue;
            }
            let symbol = self.index.get(&item.id).and_then(|&k| self.items.get(k)).is_some_and(|t| t.kind == KB_ITEM_SYMBOL);
            if symbol && scene.shows(i) {
                let b = item.bounds();
                bodies.entry(item.id).and_modify(|a| *a = [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]).or_insert(b);
            }
        }
        let inside = bodies.into_iter().filter(|(_, b)| at[0] >= b[0] && at[0] <= b[2] && at[1] >= b[1] && at[1] <= b[3]);
        let off = |b: &[f64; 4]| (b[0] + b[2] - 2. * at[0]).hypot(b[1] + b[3] - 2. * at[1]);
        inside.min_by(|a, b| off(&a.1).total_cmp(&off(&b.1)).then(a.0.cmp(&b.0))).map(|(id, _)| id)
    }

    pub(super) fn hit_matching(&self, at: XY, t: f64, scene: &Scene, accept: impl Fn(u64) -> bool) -> R<Option<u64>> {
        Ok(self.hits_matching(at, t, scene, accept)?.first().copied())
    }
    fn hits_matching(&self, at: XY, t: f64, scene: &Scene, accept: impl Fn(u64) -> bool) -> R<Vec<u64>> {
        Ok(self.places_matching(at, t, scene, accept)?.into_iter().map(|h| h.1).collect())
    }
    /// `places_matching` within `t` without the zones, when it is known what lies within `wide`, which is more. The
    /// engine would go over every pour there again, which is nearly all that a hit test takes on a large board.
    fn closer_places(&self, at: XY, wide: f64, t: f64, scene: &Scene) -> R<Vec<(u32, u64)>> {
        match self.copper_within(&self.hits(at, wide)?, at, t, scene) {
            Some(hits) => self.places_of(hits, at, scene, |_| true),
            None => self.places_matching(at, t, scene, |_| true),
        }
    }
    /// Which of these are within `t`, the zones left out. Only of tracks and vias is that told here.
    fn copper_within(&self, hits: &[u32], at: XY, t: f64, scene: &Scene) -> Option<Vec<u32>> {
        if self.kind != KB_DOC_BOARD || self.owners.len() != scene.items().len() {
            return None;
        }
        let mut out = vec![];
        for &i in hits {
            let item = self.items.get(i as usize)?;
            match item.kind {
                _ if self.pieces.of.get(i as usize).is_some_and(|p| *p != 0) => return None,
                KB_ITEM_ZONE => {}
                KB_ITEM_TRACK | KB_ITEM_VIA => {
                    let shapes = scene.places().of(*self.ids.get(i as usize)?).filter(|&k| self.owners[k] == i);
                    let far = shapes.map(|k| past(&scene.items()[k].shape, at)).collect::<Option<Vec<f64>>>()?.into_iter().reduce(f64::min)?;
                    // In nanometres. What is as near to the edge as rounding goes is for the engine to say.
                    let left = (t * 1e6).round() - far;
                    if left.abs() < 2. {
                        return None;
                    }
                    if left > 0. {
                        out.push(i);
                    }
                }
                _ => return None,
            }
        }
        Some(out)
    }
    /// What was hit: its place among the items, and its number or that of the part it is in.
    fn places_matching(&self, at: XY, t: f64, scene: &Scene, accept: impl Fn(u64) -> bool) -> R<Vec<(u32, u64)>> {
        self.places_of(self.hits(at, t)?, at, scene, accept)
    }
    fn places_of(&self, mut hits: Vec<u32>, at: XY, scene: &Scene, accept: impl Fn(u64) -> bool) -> R<Vec<(u32, u64)>> {
        self.vias_first(at, &mut hits, scene)?;
        hits.retain(|&i| self.ids.get(i as usize).is_some_and(|&id| accept(id)));
        if self.owners.len() != scene.items().len() || hits.is_empty() {
            return Ok(hits.iter().map(|&i| (i, self.ids[i as usize])).collect());
        }
        let ids: Vec<u64> = hits.iter().map(|&i| self.ids.get(i as usize).copied().unwrap_or_default()).collect();
        // A piece of a footprint must itself be visible, the footprint only some of it.
        let mut seen = vec![false; hits.len()];
        let mut drawn = vec![false; hits.len()];
        let mut each = ids.clone();
        each.sort_unstable();
        each.dedup();
        for i in each.iter().flat_map(|&id| scene.places().of(id)) {
            let (item, owner) = (&scene.items()[i], self.owners[i]);
            let shown = scene.shows(i);
            for (k, &hit) in hits.iter().enumerate() {
                let whole = self.items[hit as usize].kind == KB_ITEM_FOOTPRINT && ids[k] == item.id;
                if owner == hit || whole {
                    drawn[k] = true;
                    seen[k] |= shown;
                }
            }
        }
        // What has no shape of its own cannot be hidden.
        Ok((0..hits.len()).filter(|&k| seen[k] || !drawn[k]).map(|k| (hits[k], ids[k])).collect())
    }
    /// Which of these tracks and vias are drawn over `at`. Asking the engine would look at all pours there again.
    fn covering(&self, items: &[u32], at: XY, scene: &Scene) -> R<Vec<u32>> {
        if self.owners.len() != scene.items().len() {
            return self.hits(at, 0.);
        }
        // In whole nanometres, as the engine has them: on a rim a rounding error in millimetres would decide.
        let nm = |v: f64| (v * 1e6).round();
        let at_nm = at.map(nm);
        let away = |q: XY| ((at_nm[0] - q[0]).powi(2) + (at_nm[1] - q[1]).powi(2)).sqrt();
        let mut under = vec![];
        let mut ids: Vec<u64> = items.iter().filter_map(|&i| self.ids.get(i as usize).copied()).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut places: Vec<usize> = ids.iter().flat_map(|&id| scene.places().of(id)).filter(|&i| items.contains(&self.owners[i])).collect();
        places.sort_unstable();
        for (shape, owner) in places.into_iter().map(|i| (&scene.items()[i], &self.owners[i])) {
            let within = match &shape.shape {
                Shape::Line(a, b, w) => {
                    let (a, b) = (a.map(nm), b.map(nm));
                    let d = [b[0] - a[0], b[1] - a[1]];
                    let long = d[0] * d[0] + d[1] * d[1];
                    let along = if long > 0. { (((at_nm[0] - a[0]) * d[0] + (at_nm[1] - a[1]) * d[1]) / long).clamp(0., 1.) } else { 0. };
                    away([a[0] + d[0] * along, a[1] + d[1] * along]) <= nm(*w) / 2.
                }
                Shape::Circle(c, r, w) => away(c.map(nm)) <= nm(*r) + nm(*w) / 2.,
                _ => return self.hits(at, 0.),
            };
            if within {
                under.push(*owner);
            }
        }
        Ok(under)
    }
    /// Orders the vias and tracks among `hits` as KiCad does: what is under `at` itself before what
    /// is only near, and a via before the tracks that end on it, which can be had anywhere along
    /// them. Everything else keeps its place.
    fn vias_first(&self, at: XY, hits: &mut [u32], scene: &Scene) -> R<()> {
        let kind = |i: u32| self.items.get(i as usize).map(|t| t.kind);
        let places: Vec<usize> = (0..hits.len()).filter(|&k| matches!(kind(hits[k]), Some(KB_ITEM_TRACK | KB_ITEM_VIA))).collect();
        if !places.iter().any(|&k| kind(hits[k]) == Some(KB_ITEM_VIA)) || places.len() < 2 {
            return Ok(());
        }
        let mut lines: Vec<u32> = places.iter().map(|&k| hits[k]).collect();
        let under = self.covering(&lines, at, scene)?;
        lines.sort_by_key(|i| match under.contains(i) {
            true if kind(*i) == Some(KB_ITEM_VIA) => 0,
            true => 1,
            false => 2,
        });
        for (k, i) in places.into_iter().zip(lines) {
            hits[k] = i;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "ratsnest_tests.rs"]
mod tests;

/// How far `at` is from what a track or via covers, in nanometres, less than 0 within it. `None` for other shapes.
fn past(shape: &Shape, at: XY) -> Option<f64> {
    // In whole nanometres, as the engine has them.
    let nm = |q: XY| q.map(|v| (v * 1e6).round());
    let at = nm(at);
    let away = |q: XY| (at[0] - q[0]).hypot(at[1] - q[1]);
    match shape {
        Shape::Line(a, b, w) => {
            let (a, b) = (nm(*a), nm(*b));
            let d = [b[0] - a[0], b[1] - a[1]];
            let long = d[0] * d[0] + d[1] * d[1];
            let along = if long > 0. { (((at[0] - a[0]) * d[0] + (at[1] - a[1]) * d[1]) / long).clamp(0., 1.) } else { 0. };
            Some(away([a[0] + d[0] * along, a[1] + d[1] * along]) - w * 5e5)
        }
        Shape::Circle(c, r, w) => Some(away(nm(*c)) - r * 1e6 - w * 5e5),
        _ => None,
    }
}

fn copper_stack_index(name: &str) -> Option<u32> {
    if name == "F.Cu" {
        return Some(0);
    }
    if name == "B.Cu" {
        return Some(100);
    }
    name.strip_prefix("In")
        .and_then(|s| s.strip_suffix(".Cu"))
        .and_then(|n| n.parse::<u32>().ok())
}

fn collect_shape_hull_points(shape: &Shape, out: &mut Vec<XY>) {
    collect_shape_hull_points_with_min(shape, 8.0, out);
}

fn collect_shape_hull_points_with_min(shape: &Shape, min_circle_sides: f64, out: &mut Vec<XY>) {
    match shape {
        Shape::Line(a, b, w) => {
            let hw = (*w * 0.5).max(0.0);
            if hw > 0.0 {
                let dx = b[0] - a[0];
                let dy = b[1] - a[1];
                let len = dx.hypot(dy);
                if len > 1e-9 {
                    // Sample both semicircular round caps (used by oval SMD pads & thick lines).
                    let base = dy.atan2(dx);
                    const CAP_STEPS: usize = 16;
                    for k in 0..=CAP_STEPS {
                        let ang = base - std::f64::consts::FRAC_PI_2
                            + std::f64::consts::PI * (k as f64 / CAP_STEPS as f64);
                        out.push([b[0] + hw * ang.cos(), b[1] + hw * ang.sin()]);
                    }
                    for k in 0..=CAP_STEPS {
                        let ang = base + std::f64::consts::FRAC_PI_2
                            + std::f64::consts::PI * (k as f64 / CAP_STEPS as f64);
                        out.push([a[0] + hw * ang.cos(), a[1] + hw * ang.sin()]);
                    }
                    return;
                }
                // Zero-length thick line is a disc of radius `hw`.
                const N: usize = 32;
                for k in 0..N {
                    let ang = (k as f64) * (std::f64::consts::TAU / N as f64);
                    out.push([a[0] + hw * ang.cos(), a[1] + hw * ang.sin()]);
                }
                return;
            }
            out.push(*a);
            out.push(*b);
        }
        Shape::Circle(c, r, w) => {
            let rad = (*r + *w * 0.5).max(0.0);
            if rad <= 0.0 {
                out.push(*c);
                return;
            }
            // KiCad 17.4 `FOOTPRINT::GetBoundingHull` (`footprint.cpp:2624-2636`, `pad.cpp:3044,3059`):
            // `ARC_LOW_DEF` (0.02 mm) with `ERROR_OUTSIDE` circumscribed polygon; 16-side minimum
            // for circular pads and 8-side minimum for drawings.
            let n = statistics::eighths(statistics::sides(rad, 0.02).max(min_circle_sides));
            let r_out = rad / (std::f64::consts::PI / n).cos();
            let count = n as usize;
            for k in 0..count {
                let ang = std::f64::consts::TAU * (k as f64 + 0.5) / n;
                out.push([c[0] + r_out * ang.cos(), c[1] + r_out * ang.sin()]);
            }
        }
        Shape::Polygon(pts, w) => {
            let hw = (*w * 0.5).max(0.0);
            if hw > 0.0 {
                // Stroked polygon outlines (`fp_rect`, `fp_poly`) inflate by half their pen width
                //.
                const N: usize = 12;
                for &p in pts.iter() {
                    for k in 0..N {
                        let ang = (k as f64) * (std::f64::consts::TAU / N as f64);
                        out.push([p[0] + hw * ang.cos(), p[1] + hw * ang.sin()]);
                    }
                }
            } else {
                out.extend_from_slice(pts);
            }
        }
        Shape::Rect(c, [w, h], angle_deg, _) => {
            // `Shape::Rect(center, [w, h], angle_deg, radius)` (`canvas/anchors.rs:30-33`).
            let (s, k) = angle_deg.to_radians().sin_cos();
            let hw = w * 0.5;
            let hh = h * 0.5;
            for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                out.push([c[0] + k * u * hw + s * v * hh, c[1] - s * u * hw + k * v * hh]);
            }
        }
        Shape::Arc(c, r, start_deg, sweep_deg, w) => {
            let rad = (*r + *w * 0.5).max(0.0);
            let steps = ((sweep_deg.abs() / 11.25).ceil() as usize).clamp(8, 32);
            for k in 0..=steps {
                let f = k as f64 / steps as f64;
                let ang = (start_deg + sweep_deg * f).to_radians();
                out.push([c[0] + rad * ang.cos(), c[1] - rad * ang.sin()]);
            }
        }
        Shape::Strokes(lines, w, ..) => {
            let hw = (*w * 0.5).max(0.0);
            for line in lines.iter() {
                for &p in line {
                    if hw > 0.0 {
                        out.push([p[0] - hw, p[1] - hw]);
                        out.push([p[0] + hw, p[1] - hw]);
                        out.push([p[0] + hw, p[1] + hw]);
                        out.push([p[0] - hw, p[1] + hw]);
                    } else {
                        out.push(p);
                    }
                }
            }
        }
        Shape::Text(..) => {}
    }
}

fn cross2(o: XY, a: XY, b: XY) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

/// Andrew's monotone chain 2D convex hull (CCW order, no collinear/duplicate vertices).
/// Without most of the points that are well inside the others, which the hull does not go by. Sorting them is what
/// takes time.
fn outermost(mut pts: Vec<XY>) -> Vec<XY> {
    if pts.len() < 64 {
        return pts;
    }
    const WAYS: [XY; 8] = [[1., 0.], [1., 1.], [0., 1.], [-1., 1.], [-1., 0.], [-1., -1.], [0., -1.], [1., -1.]];
    pts.retain(|p| p[0].is_finite() && p[1].is_finite());
    let along = |w: XY, p: &XY| w[0] * p[0] + w[1] * p[1];
    let ends = WAYS.map(|w| pts.iter().copied().max_by(|a, b| along(w, a).total_cmp(&along(w, b))).unwrap_or_default());
    // Between two ends, turned inwards, and how far a point has to be from the line to be left out.
    let sides: Vec<(XY, XY)> = (0..8).map(|i| (ends[i], ends[(i + 1) % 8])).filter(|(a, b)| a != b).map(|(a, b)| {
        let (x, y) = (b[0] - a[0], b[1] - a[1]);
        let long = x.hypot(y);
        (a, [-y / long, x / long])
    }).collect();
    if sides.len() >= 3 {
        pts.retain(|p| !sides.iter().all(|(a, n)| (p[0] - a[0]) * n[0] + (p[1] - a[1]) * n[1] > 1e-6));
    }
    pts
}

fn convex_hull_2d(mut pts: Vec<XY>) -> Vec<XY> {
    pts.retain(|p| p[0].is_finite() && p[1].is_finite());
    if pts.len() <= 1 {
        return pts;
    }
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9);
    if pts.len() <= 2 {
        return pts;
    }
    let mut lower: Vec<XY> = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 && cross2(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 1e-12 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<XY> = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross2(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 1e-12 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn point_in_convex_hull(pt: XY, hull: &[XY]) -> bool {
    match hull.len() {
        0 => false,
        1 => (pt[0] - hull[0][0]).hypot(pt[1] - hull[0][1]) <= 1e-6,
        2 => {
            let (a, b) = (hull[0], hull[1]);
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len2 = dx * dx + dy * dy;
            let f = if len2 > 1e-18 {
                (((pt[0] - a[0]) * dx + (pt[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (pt[0] - (a[0] + dx * f)).hypot(pt[1] - (a[1] + dy * f)) <= 1e-6
        }
        n => {
            for i in 0..n {
                if cross2(hull[i], hull[(i + 1) % n], pt) < -1e-9 {
                    return false;
                }
            }
            true
        }
    }
}

fn point_to_segment_dist(pt: XY, a: XY, b: XY) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len2 = dx * dx + dy * dy;
    let f = if len2 > 1e-18 {
        (((pt[0] - a[0]) * dx + (pt[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (pt[0] - (a[0] + dx * f)).hypot(pt[1] - (a[1] + dy * f))
}

fn hull_distance(pt: XY, hull: &[XY]) -> f64 {
    if hull.is_empty() {
        return f64::INFINITY;
    }
    if point_in_convex_hull(pt, hull) {
        return 0.0;
    }
    match hull.len() {
        1 => (pt[0] - hull[0][0]).hypot(pt[1] - hull[0][1]),
        2 => point_to_segment_dist(pt, hull[0], hull[1]),
        n => {
            let mut best = f64::INFINITY;
            for i in 0..n {
                best = best.min(point_to_segment_dist(pt, hull[i], hull[(i + 1) % n]));
            }
            best
        }
    }
}

fn point_within_convex_hull(pt: XY, hull: &[XY], tol: f64) -> bool {
    hull_distance(pt, hull) <= tol.max(0.0) + 1e-9
}

fn convex_hull_area(hull: &[XY]) -> f64 {
    if hull.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..hull.len() {
        let a = hull[i];
        let b = hull[(i + 1) % hull.len()];
        sum += a[0] * b[1] - a[1] * b[0];
    }
    sum.abs() * 0.5
}

#[cfg(test)]
mod meta_tests {
    use super::*;
    #[test]
    fn three_coincident_islands_keep_all_distinct_owners_and_layers() {
        let pt = [10.0, 20.0];
        let k = pt.map(f64::to_bits);
        let island_maps = [
            HashMap::from([(k, (1u64 << 0, 101u64))]), // F.Cu
            HashMap::from([(k, (1u64 << 1, 202u64))]), // In1.Cu
            HashMap::from([(k, (1u64 << 2, 303u64))]), // B.Cu
        ];
        let joined = join_with_ids(vec![vec![pt], vec![pt], vec![pt]]);
        assert_eq!(joined.len(), 2);
        let mut seen_owners = HashSet::new();
        for ([a, b], [ia, ib]) in joined {
            assert_ne!(ia, ib);
            let (la, oa) = island_maps[ia][&a.map(f64::to_bits)];
            let (lb, ob) = island_maps[ib][&b.map(f64::to_bits)];
            assert_ne!(la, lb);
            seen_owners.insert(oa);
            seen_owners.insert(ob);
        }
        assert_eq!(seen_owners, HashSet::from([101, 202, 303]));
    }

    #[test]
    fn track_before_pad_updates_owner_with_pad() {
        let track_item = Item { id: 50, layer: 0, color: 0, shape: Shape::Line([-2., 0.], [0., 0.], 0.25) };
        let pad_item = Item { id: 1, layer: 0, color: 0, shape: Shape::Circle([0., 0.], 0.5, 0.) };
        let entries = vec![
            (Copper::new(&track_item, 0, KB_ITEM_TRACK), 50u64, 0u64, 0i32),
            (Copper::new(&pad_item, 1, KB_ITEM_PAD), 1u64, 1001u64, 0i32),
        ];
        let mut map: HashMap<[u64; 2], (u64, u64, u64)> = HashMap::new();
        for (c, item_id, pad_id, layer) in &entries {
            let bit = 1u64 << *layer;
            for pt in c.ends() {
                let e = map.entry(pt.map(f64::to_bits)).or_insert((0, *item_id, *pad_id));
                e.0 |= bit;
                if e.2 == 0 && *pad_id != 0 {
                    e.1 = *item_id;
                    e.2 = *pad_id;
                }
            }
        }
        assert_eq!(map[&[0.0f64, 0.0].map(f64::to_bits)], (1u64, 1u64, 1001u64));
    }

    #[test]
    fn rotated_two_pad_convex_hull_hits_midpoint_and_misses_empty_aabb_corners() {
        // Two pads rotated 45° at (-5, -5) and (+5, +5) with radius 1 mm.
        let mut pts = Vec::new();
        collect_shape_hull_points(&Shape::Circle([-5.0, -5.0], 1.0, 0.0), &mut pts);
        collect_shape_hull_points(&Shape::Circle([5.0, 5.0], 1.0, 0.0), &mut pts);
        let hull = convex_hull_2d(pts);
        assert!(point_in_convex_hull([0.0, 0.0], &hull), "midpoint between pads must hit");
        assert!(!point_in_convex_hull([-5.0, 5.0], &hull), "empty AABB corner must miss");
        assert!(!point_in_convex_hull([5.0, -5.0], &hull), "opposite empty AABB corner must miss");

        // Shape::Arc uses degrees + signed sweep + screen Y-down (`canvas/mod.rs:278-292`).
        for (start, sweep) in [(90.0, 90.0), (180.0, -90.0)] {
            let mut arc_pts = Vec::new();
            collect_shape_hull_points(&Shape::Arc([0.0, 0.0], 5.0, start, sweep, 0.2), &mut arc_pts);
            let arc_hull = convex_hull_2d(arc_pts);
            assert!(point_in_convex_hull([-3.0, -3.0], &arc_hull), "arc ({start},{sweep}) must contain (-3,-3)");
            assert!(!point_in_convex_hull([-1.0, -1.0], &arc_hull), "arc ({start},{sweep}) must exclude (-1,-1)");
        }
        let mut q1_pts = Vec::new();
        collect_shape_hull_points(&Shape::Arc([0.0, 0.0], 10.0, 0.0, 90.0, 0.2), &mut q1_pts);
        let q1_hull = convex_hull_2d(q1_pts);
        assert!(point_in_convex_hull([6.0, -6.0], &q1_hull), "arc (0,+90) must contain (6,-6)");
        assert!(!point_in_convex_hull([1.0, -1.0], &q1_hull), "arc (0,+90) must exclude (1,-1) outside chord");

        // 32-point circle hull covers 0.99*R at the worst chord midpoint angle 5.625°.
        let mut circ_pts = Vec::new();
        collect_shape_hull_points(&Shape::Circle([0.0, 0.0], 10.0, 0.0), &mut circ_pts);
        let circ_hull = convex_hull_2d(circ_pts);
        let a_mid = 5.625f64.to_radians();
        assert!(
            point_in_convex_hull([9.9 * a_mid.cos(), 9.9 * a_mid.sin()], &circ_hull),
            "32-point circle hull must contain 0.99*R at worst chord midpoint 5.625°"
        );
    }

    #[test]
    fn board_footprint_body_beats_zone_fill_and_sloppy_track_but_yields_to_direct_track() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fp_body_hit.kicad_pcb");
        let u_fp = "33333333-3333-4333-8333-333333333301";
        let u_zn = "33333333-3333-4333-8333-333333333302";
        let u_tr = "33333333-3333-4333-8333-333333333303";
        let src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (net 1 "GND")
  (footprint "R_Test"
    (layer "F.Cu")
    (uuid "{u_fp}")
    (at 50 50)
    (pad "1" smd rect (at -3 0) (size 1 1) (layers "F.Cu"))
    (pad "2" smd rect (at 3 0) (size 1 1) (layers "F.Cu"))
  )
  (segment (start 46 50.45) (end 54 50.45) (width 0.1) (layer "F.Cu") (net 1) (uuid "{u_tr}"))
  (zone (net 1) (net_name "GND") (layer "F.Cu") (uuid "{u_zn}")
    (hatch edge 0.5)
    (connect_pads (clearance 0.2))
    (min_thickness 0.25)
    (fill yes (thermal_gap 0.5) (thermal_bridge_width 0.5))
    (polygon (pts (xy 40 40) (xy 60 40) (xy 60 60) (xy 40 60)))
    (filled_polygon (layer "F.Cu") (pts (xy 40 40) (xy 60 40) (xy 60 60) (xy 40 60)))
  )
)
"#
        );
        std::fs::write(&path, &src).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        let fp = doc.find(u_fp).unwrap();
        let tr = doc.find(u_tr).unwrap();

        // At 8 px/mm, 5 px reach = 0.625 mm. Track edge is at y = 50.40 (0.40 mm from y = 50.0).
        // Clicking the empty middle (50, 50) must select the footprint over both the sloppy track
        // and the copper pour zone.
        let mid_hits = doc.hits_seen([50.0, 50.0], 0.625, &scene).unwrap();
        assert_eq!(mid_hits.first().copied(), Some(fp), "footprint body must beat zone & sloppy track: {mid_hits:?}");

        // Clicking at (52.2, 50.0): inside the footprint body, 0.30 mm from pad 2's left edge
        // (x = 52.5) and 0.40 mm from the track edge — both within 5 px (0.625 mm) but beyond
        // 1 px (0.125 mm). Footprint body must beat both sloppy pad and sloppy track.
        let sloppy_pad_hits = doc.hits_seen([52.2, 50.0], 0.625, &scene).unwrap();
        assert_eq!(
            sloppy_pad_hits.first().copied(),
            Some(fp),
            "footprint body must beat sloppy pad hit & sloppy track: {sloppy_pad_hits:?}"
        );

        // Clicking directly on pad 2 at (53.0, 50.0) must still select the pad piece first.
        let direct_pad_hits = doc.hits_seen([53.0, 50.0], 0.625, &scene).unwrap();
        assert!(
            direct_pad_hits.first().copied().is_some_and(pieces::is_pad),
            "direct pad hit must still win: {direct_pad_hits:?}"
        );

        // Clicking directly on the track at (50, 50.45) must select the track first, with the
        // footprint still ranked before the zone.
        let tr_hits = doc.hits_seen([50.0, 50.45], 0.625, &scene).unwrap();
        assert_eq!(tr_hits.first().copied(), Some(tr), "direct track hit must win: {tr_hits:?}");
        let fp_pos = tr_hits.iter().position(|&id| id == fp).expect("fp must remain in hits");
        assert!(fp_pos >= 1, "fp must follow direct track hit: {tr_hits:?}");
    }

    #[test]
    fn footprint_hull_includes_hidden_drawings_but_respects_side_veil_and_body_visibility() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fp_hidden_hull.kicad_pcb");
        let u_fp = "44444444-4444-4444-8444-444444444401";
        let src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user) (49 "F.Fab" user))
  (net 0 "")
  (footprint "Pot_Test"
    (layer "F.Cu")
    (uuid "{u_fp}")
    (at 50 50)
    (property "Reference" "RV1" (at 0 -10) (layer "F.SilkS") (uuid "44444444-4444-4444-8444-444444444402"))
    (fp_rect (start -4 -4) (end 8 4) (stroke (width 0.1) (type solid)) (layer "F.Fab") (uuid "44444444-4444-4444-8444-444444444403"))
    (pad "1" thru_hole circle (at -2 0) (size 1.6 1.6) (drill 0.8) (layers "*.Cu" "*.Mask"))
    (pad "2" thru_hole circle (at 2 0) (size 1.6 1.6) (drill 0.8) (layers "*.Cu" "*.Mask"))
  )
)
"#
        );
        std::fs::write(&path, &src).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let mut scene = doc.scene().unwrap();
        let fp = doc.find(u_fp).unwrap();
        let layers = doc.layers().unwrap();
        let f_fab = layers.iter().find(|l| l.name == "F.Fab").unwrap().id;

        // 1. Hide F.Fab: pads are still visible, so hidden F.Fab still extends the hull to x = 58.
        scene.hidden.insert(f_fab);
        let hits = doc.hits_seen([56.0, 50.0], 0.25, &scene).unwrap();
        assert_eq!(hits.first().copied(), Some(fp), "hidden F.Fab must extend hull when pads are visible: {hits:?}");

        // 2. Veil Footprints Front (`class::FRONT`): gap between pads (50, 50) must NOT hit fp.
        scene.veiled |= crate::canvas::class::FRONT;
        let veiled_hits = doc.hits_seen([50.0, 50.0], 0.25, &scene).unwrap();
        assert!(!veiled_hits.contains(&fp), "veiled FRONT footprint must not hull-hit: {veiled_hits:?}");
        scene.veiled &= !crate::canvas::class::FRONT;

        // 3. Hide every layer except F.SilkS (leaving only Reference text visible): no body
        // geometry is visible, so gap (50, 50) must NOT hull-hit fp.
        for l in &layers {
            if l.name != "F.SilkS" {
                scene.hidden.insert(l.id);
            }
        }
        let text_only_hits = doc.hits_seen([50.0, 50.0], 0.25, &scene).unwrap();
        assert!(!text_only_hits.contains(&fp), "text-only visible footprint must not hull-hit: {text_only_hits:?}");
    }

    #[test]
    fn side_by_side_small_pads_rank_directly_clicked_pad_before_footprint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("side_by_side_pads.kicad_pcb");
        let u_fp = "55555555-5555-4555-8555-555555555501";
        let src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (footprint "Small_Dual"
    (layer "F.Cu")
    (uuid "{u_fp}")
    (at 50 50)
    (fp_line (start -0.6 0) (end 0.6 0) (stroke (width 0.1) (type solid)) (layer "F.SilkS") (uuid "55555555-5555-4555-8555-555555555502"))
    (pad "1" smd rect (at -0.3 0) (size 0.4 0.4) (layers "F.Cu"))
    (pad "2" smd rect (at 0.3 0) (size 0.4 0.4) (layers "F.Cu"))
  )
)
"#
        );
        std::fs::write(&path, &src).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        let fp = doc.find(u_fp).unwrap();

        // Two 0.4 mm pads 0.6 mm apart at 8 px/mm (5 px = 0.625 mm reach): clicking pad 2's
        // centre (50.3, 50.0) hits both pads at 5 px and an overlapping silk line, yet pad 2
        // must still rank first ahead of the footprint.
        let hits = doc.hits_seen([50.3, 50.0], 0.625, &scene).unwrap();
        assert!(
            hits.first().copied().is_some_and(pieces::is_pad),
            "directly-clicked pad 2 must rank before footprint: {hits:?}"
        );
        let pad1 = doc.hits_seen([49.7, 50.0], 0.05, &scene).unwrap()[0];
        let pad2 = doc.hits_seen([50.3, 50.0], 0.05, &scene).unwrap()[0];
        assert_ne!(pad1, pad2);
        assert_eq!(hits[0], pad2, "pad 2 must be first, not sibling pad 1: {hits:?}");
        assert!(hits.contains(&fp), "footprint must remain in hits after pad 2: {hits:?}");

        // Just outside pad 2's bottom edge (y = 50.25, 0.05 mm = 0.4 px away, outside the hull)
        // while pad 1 is > 0.4 mm away: 1 px split still runs and puts pad 2 first.
        let outside_hits = doc.hits_seen([50.3, 50.25], 0.625, &scene).unwrap();
        assert_eq!(
            outside_hits.first().copied(),
            Some(pad2),
            "just-outside pad 2 click must still rank pad 2 ahead of sloppy pad 1: {outside_hits:?}"
        );
    }

    #[test]
    fn exact_hits_order_by_kicad_coverage_score_via_track_pad() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coverage_score.kicad_pcb");
        let u_fp = "66666666-6666-4666-8666-666666666601";
        let u_tr_thin = "66666666-6666-4666-8666-666666666602";
        let u_via = "66666666-6666-4666-8666-666666666603";
        let u_tr_wide = "66666666-6666-4666-8666-666666666604";
        let src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "")
  (net 1 "SIG")
  (footprint "Score_Test"
    (layer "F.Cu")
    (uuid "{u_fp}")
    (at 50 50)
    (pad "1" smd rect (at 0 0) (size 1.0 1.0) (layers "F.Cu") (net 1 "SIG"))
    (pad "2" smd rect (at 5 0) (size 0.4 0.4) (layers "F.Cu") (net 1 "SIG"))
  )
  (segment (start 40 50) (end 50 50) (width 0.2) (layer "F.Cu") (net 1) (uuid "{u_tr_thin}"))
  (via (at 50 50) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 1) (uuid "{u_via}"))
  (segment (start 55 50) (end 65 50) (width 0.8) (layer "F.Cu") (net 1) (uuid "{u_tr_wide}"))
)
"#
        );
        std::fs::write(&path, &src).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        let fp = doc.find(u_fp).unwrap();
        let tr_thin = doc.find(u_tr_thin).unwrap();
        let via = doc.find(u_via).unwrap();
        let tr_wide = doc.find(u_tr_wide).unwrap();

        // Pad 1 (area 1.0) + thin 0.2 mm track (score 0.04) + 0.3 mm drill via (score 0.0225):
        // KiCad 17.4 order is via < thin track < pad 1 < footprint.
        let h1 = doc.hits_seen([50.0, 50.0], 0.625, &scene).unwrap();
        assert_eq!(h1[0], via, "0.3mm-drill via (0.0225) must beat 0.2mm track (0.04) and 1mm² pad: {h1:?}");
        assert_eq!(h1[1], tr_thin, "0.2mm track (0.04) must beat 1mm² pad (1.0): {h1:?}");
        assert!(pieces::is_pad(h1[2]), "pad 1 must follow thin track: {h1:?}");
        assert_eq!(h1[3], fp, "footprint body must follow pad 1: {h1:?}");

        // Pad 2 (area 0.16) + wide 0.8 mm track (score 0.64): pad 2 must beat wide track.
        let h2 = doc.hits_seen([55.0, 50.0], 0.625, &scene).unwrap();
        assert!(pieces::is_pad(h2[0]), "0.4x0.4 pad (0.16) must beat 0.8mm track (0.64): {h2:?}");
        assert_eq!(h2[1], tr_wide, "wide track must follow smaller pad: {h2:?}");
    }

    #[test]
    fn pad_union_area_and_hull_points_handle_oval_plus_and_rect_shapes() {
        // 1.2 x 1.0 mm SMD oval emitted as Line((-0.1, 0), (0.1, 0), 1.0): true area ≈ 0.9854 mm²,
        // circumscribed 16-gon ≈ 0.9956 mm².
        let oval = Shape::Line([-0.1, 0.0], [0.1, 0.0], 1.0);
        let oval_area = statistics::pad_union_area_mm2([&oval]);
        assert!((oval_area - 0.995).abs() < 0.02, "oval union area: {oval_area}");
        let mut oval_pts = Vec::new();
        collect_shape_hull_points(&oval, &mut oval_pts);
        let oval_hull_area = convex_hull_area(&convex_hull_2d(oval_pts));
        assert!((oval_hull_area - 0.985).abs() < 0.02, "oval hull area with round caps: {oval_hull_area}");

        // Custom plus-shaped pad (2 x 0.2 + 0.2 x 2 rectangles): exact union area = 0.76 mm²,
        // NOT convex-hull 2.38 mm².
        let h_bar = Shape::Rect([0.0, 0.0], [2.0, 0.2], 0.0, 0.0);
        let v_bar = Shape::Rect([0.0, 0.0], [0.2, 2.0], 0.0, 0.0);
        let plus_area = statistics::pad_union_area_mm2([&h_bar, &v_bar]);
        assert!((plus_area - 0.76).abs() < 1e-3, "plus pad union area: {plus_area}");

        // Shape::Rect(center=[50,50], size=[1,1], angle=0, radius=0): area = 1.0, not 2401.
        let rect = Shape::Rect([50.0, 50.0], [1.0, 1.0], 0.0, 0.0);
        let mut rect_pts = Vec::new();
        collect_shape_hull_points(&rect, &mut rect_pts);
        let rect_hull_area = convex_hull_area(&convex_hull_2d(rect_pts));
        assert!((rect_hull_area - 1.0).abs() < 1e-6, "Rect([50,50],[1,1],0,0) hull area: {rect_hull_area}");

        // 0.4 mm diameter round pad: circumscribed 16-gon ≈ 0.1273 mm².
        let round = Shape::Circle([0.0, 0.0], 0.2, 0.0);
        let round_area = statistics::pad_union_area_mm2([&round]);
        assert!((round_area - 0.1273).abs() < 0.002, "round 0.4mm pad area: {round_area}");
    }

    #[test]
    fn post_filter_15x_adjacent_cutoff_and_buried_via_bridge_respect_active_layer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("via_bridge.kicad_pcb");
        let u_back = "77777777-7777-4777-8777-777777777701";
        let u_mid = "77777777-7777-4777-8777-777777777702";
        let u_front = "77777777-7777-4777-8777-777777777703";
        let u_via = "77777777-7777-4777-8777-777777777704";
        let src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers
    (0 "F.Cu" signal)
    (4 "In1.Cu" signal)
    (6 "In2.Cu" signal)
    (2 "B.Cu" signal)
  )
  (net 0 "")
  (net 1 "N1")
  (segment (start 40 50) (end 60 50) (width 0.20) (layer "B.Cu") (net 1) (uuid "{u_back}"))
  (segment (start 40 50) (end 60 50) (width 0.24) (layer "In1.Cu") (net 1) (uuid "{u_mid}"))
  (segment (start 40 50) (end 60 50) (width 0.28) (layer "F.Cu") (net 1) (uuid "{u_front}"))
  (via (at 50 50) (size 0.70) (drill 0.48) (layers "In1.Cu" "In2.Cu") (net 1) (uuid "{u_via}"))
)
"#
        );
        std::fs::write(&path, &src).unwrap();
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let mut scene = doc.scene().unwrap();
        let f_cu = doc.layers().unwrap().iter().find(|l| l.name == "F.Cu").unwrap().id;
        scene.active_layer = Some(f_cu);

        let back = doc.find(u_back).unwrap();
        let mid = doc.find(u_mid).unwrap();
        let front = doc.find(u_front).unwrap();
        let via = doc.find(u_via).unwrap();

        let all = doc.hits_seen([50.0, 50.0], 0.625, &scene).unwrap();
        // 1. 3-track adjacent 1.5x cutoff (0.04 -> 0.0576 -> 0.0784): all three survive; F.Cu wins.
        let tracks_3: Vec<u64> = all.iter().copied().filter(|&id| id != via).collect();
        let ranked_3 = doc.prefer_active_layer_hits(&tracks_3, [50.0, 50.0], 0.625, None, &scene).unwrap();
        assert_eq!(ranked_3[0], front, "3 tracks 0.20/0.24/0.28 bridge 1.5x cutoff -> F.Cu wins: {ranked_3:?}");

        // 2. Drop the middle track: 0.04 -> 0.0784 (1.96x > 1.5x), so back_020 wins alone.
        let tracks_2: Vec<u64> = all.iter().copied().filter(|&id| id == back || id == front).collect();
        let ranked_2 = doc.prefer_active_layer_hits(&tracks_2, [50.0, 50.0], 0.625, None, &scene).unwrap();
        assert_eq!(ranked_2[0], back, "0.20 vs 0.28 (1.96x > 1.5x) must drop front before active-layer check: {ranked_2:?}");

        // 3. Buried In1.Cu–In2.Cu via (0.48 drill -> score 0.0576) bridges back_020 and front_028:
        //    - With Vias ON: buried via is NOT on F.Cu, so front_028 wins!
        //    - With Vias OFF (same as `tracks_2`): bridge disappears, so back_020 wins!
        let with_via: Vec<u64> = all.iter().copied().filter(|&id| id != mid).collect();
        let ranked_via = doc.prefer_active_layer_hits(&with_via, [50.0, 50.0], 0.625, None, &scene).unwrap();
        assert_eq!(ranked_via[0], front, "buried via bridges 0.20->0.0576->0.28 -> F.Cu track wins: {ranked_via:?}");

        // 4. `FOOTPRINT::IsOnLayer` (`footprint.cpp:2875-2887`): F.Cu footprint with a 0.4 mm
        //    through-hole pad (hull ≈ 0.16 mm²) crossed by a 0.38 mm F.Cu track (0.1444 mm²) with
        //    B.Cu active and pads filtered off -> both survive 1.5x cutoff and footprint wins on B.Cu.
        let fp_path = dir.path().join("fp_on_layer.kicad_pcb");
        let u_fp = "77777777-7777-4777-8777-777777777710";
        let u_tr = "77777777-7777-4777-8777-777777777711";
        let fp_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "")
  (footprint "THT_Single"
    (layer "F.Cu")
    (uuid "{u_fp}")
    (at 50 50)
    (pad "1" thru_hole rect (at 0 0) (size 0.4 0.4) (drill 0.2) (layers "*.Cu"))
  )
  (segment (start 40 50) (end 60 50) (width 0.38) (layer "F.Cu") (net 0) (uuid "{u_tr}"))
)
"#
        );
        std::fs::write(&fp_path, &fp_src).unwrap();
        let mut fp_doc = crate::engine::Document::open(&fp_path).unwrap();
        let mut fp_scene = fp_doc.scene().unwrap();
        let b_cu = fp_doc.layers().unwrap().iter().find(|l| l.name == "B.Cu").unwrap().id;
        fp_scene.active_layer = Some(b_cu);
        let fp_id = fp_doc.find(u_fp).unwrap();
        let fp_all = fp_doc.hits_seen([50.0, 50.0], 0.625, &fp_scene).unwrap();
        let no_pads: Vec<u64> = fp_all.into_iter().filter(|&id| !pieces::is_pad(id)).collect();
        let ranked_fp = fp_doc.prefer_active_layer_hits(&no_pads, [50.0, 50.0], 0.625, None, &fp_scene).unwrap();
        assert_eq!(ranked_fp[0], fp_id, "F.Cu footprint with *.Cu pad must win on B.Cu: {ranked_fp:?}");

        // 5. Silk-only front logo (`F.SilkS` rect, no copper children) crossed by a 0.38 mm B.Cu
        //    track with F.Cu active: neither item is on F.Cu, so the smaller track stays first
        //    (`footprint.cpp:2875-2887`).
        let logo_path = dir.path().join("silk_logo.kicad_pcb");
        let u_logo = "77777777-7777-4777-8777-777777777720";
        let u_btr = "77777777-7777-4777-8777-777777777721";
        let logo_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (footprint "Silk_Logo"
    (layer "F.Cu")
    (uuid "{u_logo}")
    (at 50 50)
    (fp_rect (start -0.2 -0.2) (end 0.2 0.2) (stroke (width 0.05) (type solid)) (fill yes) (layer "F.SilkS") (uuid "77777777-7777-4777-8777-777777777722"))
  )
  (segment (start 40 50) (end 60 50) (width 0.38) (layer "B.Cu") (net 0) (uuid "{u_btr}"))
)
"#
        );
        std::fs::write(&logo_path, &logo_src).unwrap();
        let mut logo_doc = crate::engine::Document::open(&logo_path).unwrap();
        let mut logo_scene = logo_doc.scene().unwrap();
        let f_cu_logo = logo_doc.layers().unwrap().iter().find(|l| l.name == "F.Cu").unwrap().id;
        logo_scene.active_layer = Some(f_cu_logo);
        let btr_id = logo_doc.find(u_btr).unwrap();
        let logo_hits = logo_doc.hits_seen([50.0, 50.0], 0.625, &logo_scene).unwrap();
        let ranked_logo = logo_doc.prefer_active_layer_hits(&logo_hits, [50.0, 50.0], 0.625, None, &logo_scene).unwrap();
        assert_eq!(ranked_logo[0], btr_id, "silk-only F.Cu logo must not beat B.Cu track on F.Cu: {ranked_logo:?}");

        // 6. Overhanging RefDes label (`R5` label over `R7` body): with Text ON,
        //    the label piece wins; with Text OFF, `R7` (whose body covers the point) beats `R5`.
        let lbl_path = dir.path().join("overhang_label.kicad_pcb");
        let u_r5 = "77777777-7777-4777-8777-777777777730";
        let u_r7 = "77777777-7777-4777-8777-777777777731";
        let lbl_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (footprint "R5_Overhang"
    (layer "F.Cu")
    (uuid "{u_r5}")
    (at 40 50)
    (property "Reference" "R5" (at 10 0) (layer "F.SilkS") (uuid "77777777-7777-4777-8777-777777777732")
      (effects (font (size 1.5 1.5) (thickness 0.2))))
    (pad "1" smd rect (at -1 0) (size 0.8 0.8) (layers "F.Cu"))
    (pad "2" smd rect (at 1 0) (size 0.8 0.8) (layers "F.Cu"))
  )
  (footprint "R7_Under"
    (layer "F.Cu")
    (uuid "{u_r7}")
    (at 50 50)
    (pad "1" smd rect (at -2 0) (size 0.8 0.8) (layers "F.Cu"))
    (pad "2" smd rect (at 2 0) (size 0.8 0.8) (layers "F.Cu"))
  )
)
"#
        );
        std::fs::write(&lbl_path, &lbl_src).unwrap();
        let mut lbl_doc = crate::engine::Document::open(&lbl_path).unwrap();
        let lbl_scene = lbl_doc.scene().unwrap();
        let r5 = lbl_doc.find(u_r5).unwrap();
        let r7 = lbl_doc.find(u_r7).unwrap();
        let lbl_hits = lbl_doc.hits_seen([50.0, 50.0], 0.625, &lbl_scene).unwrap();
        // With Text ON: R5's label piece (synthetic non-pad piece) is first.
        assert!(
            lbl_hits.first().copied().is_some_and(|id| pieces::is_piece(id) && !pieces::is_pad(id)),
            "with Text ON, overhanging label piece must win first: {lbl_hits:?}"
        );
        // With Text OFF (non-pad pieces filtered out): R7's body must beat R5!
        let no_text: Vec<u64> = lbl_hits
            .into_iter()
            .filter(|&id| !(pieces::is_piece(id) && !pieces::is_pad(id)))
            .collect();
        assert_eq!(no_text.first().copied(), Some(r7), "with Text OFF, R7 body must beat overhanging R5: {no_text:?}");
        let r7_pos = no_text.iter().position(|&id| id == r7).unwrap();
        if let Some(r5_pos) = no_text.iter().position(|&id| id == r5) {
            assert!(r7_pos < r5_pos, "R7 must precede R5: {no_text:?}");
        }
    }

    #[test]
    fn oversized_footprint_silk_preference_and_fp_text_user_hull() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Oversized footprint last-resort penalty (`pcb_selection_tool.cpp:4714-4732`): 80x60 mm body with distant Reference text at y=-120
        //    and a track 0.30 mm away (sloppy at 8 px/mm, t=0.625).
        //    - view_mm = [80.0, 60.0]: footprint fits (not strictly >), so footprint wins.
        //    - view_mm = [80.0, 59.99]: height > view, so sloppy track wins (even with active_layer=None).
        let ov_path = dir.path().join("oversized.kicad_pcb");
        let u_fp = "88888888-8888-4888-8888-888888888801";
        let u_tr = "88888888-8888-4888-8888-888888888802";
        let ov_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (footprint "Big_Part"
    (layer "F.Cu")
    (uuid "{u_fp}")
    (at 100 100)
    (property "Reference" "U1" (at 0 -120) (layer "F.SilkS") (uuid "88888888-8888-4888-8888-888888888803"))
    (pad "1" smd rect (at -39.5 -29.5) (size 1 1) (layers "F.Cu"))
    (pad "2" smd rect (at 39.5 29.5) (size 1 1) (layers "F.Cu"))
  )
  (segment (start 90 100.35) (end 110 100.35) (width 0.1) (layer "F.Cu") (net 0) (uuid "{u_tr}"))
)
"#
        );
        std::fs::write(&ov_path, &ov_src).unwrap();
        let mut ov_doc = crate::engine::Document::open(&ov_path).unwrap();
        let ov_scene = ov_doc.scene().unwrap();
        let fp = ov_doc.find(u_fp).unwrap();
        let tr = ov_doc.find(u_tr).unwrap();
        let hits = ov_doc.hits_seen([100.0, 100.0], 0.625, &ov_scene).unwrap();
        assert_eq!(hits[0], fp, "unconstrained hit puts footprint ahead of sloppy track: {hits:?}");

        let fit = ov_doc
            .prefer_active_layer_hits(&hits, [100.0, 100.0], 0.625, Some([80.0, 60.0]), &ov_scene)
            .unwrap();
        assert_eq!(fit[0], fp, "80x60 body on 80x60 view must stay eligible despite distant ref text: {fit:?}");

        let over = ov_doc
            .prefer_active_layer_hits(&hits, [100.0, 100.0], 0.625, Some([80.0, 59.99]), &ov_scene)
            .unwrap();
        assert_eq!(over[0], tr, "80x60 body on 80x59.99 view must yield to sloppy track: {over:?}");

        // Lone oversized footprint remains selectable when competing track is filtered off.
        let lone = ov_doc
            .prefer_active_layer_hits(&[fp], [100.0, 100.0], 0.625, Some([80.0, 59.99]), &ov_scene)
            .unwrap();
        assert_eq!(lone, vec![fp]);

        // 2. Silkscreen-layer preference (`pcb_selection_tool.cpp:4988-5016`):
        //    F.SilkS active -> board silk line beats thinner F.Cu track.
        let silk_path = dir.path().join("silk_pref.kicad_pcb");
        let u_cu = "88888888-8888-4888-8888-888888888810";
        let u_sk = "88888888-8888-4888-8888-888888888811";
        let silk_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (segment (start 40 50) (end 60 50) (width 0.15) (layer "F.Cu") (net 0) (uuid "{u_cu}"))
  (gr_line (start 40 50) (end 60 50) (stroke (width 0.15) (type solid)) (layer "F.SilkS") (uuid "{u_sk}"))
)
"#
        );
        std::fs::write(&silk_path, &silk_src).unwrap();
        let mut sk_doc = crate::engine::Document::open(&silk_path).unwrap();
        let mut sk_scene = sk_doc.scene().unwrap();
        let f_silk = sk_doc.layers().unwrap().iter().find(|l| l.name == "F.SilkS").unwrap().id;
        sk_scene.active_layer = Some(f_silk);
        let sk_id = sk_doc.find(u_sk).unwrap();
        let sk_hits = sk_doc.hits_seen([50.0, 50.0], 0.625, &sk_scene).unwrap();
        let sk_ranked = sk_doc
            .prefer_active_layer_hits(&sk_hits, [50.0, 50.0], 0.625, None, &sk_scene)
            .unwrap();
        assert_eq!(sk_ranked[0], sk_id, "F.SilkS active must prefer silk line over F.Cu track: {sk_ranked:?}");

        // 3. `fp_text user` extends footprint hull (`footprint.cpp:2623`),
        //    while legacy `fp_text reference` stays excluded.
        let ut_path = dir.path().join("fp_text_user.kicad_pcb");
        let u_ut = "88888888-8888-4888-8888-888888888820";
        let ut_src = format!(
            r#"(kicad_pcb
  (version 20241229)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (37 "F.SilkS" user) (49 "F.Fab" user))
  (net 0 "")
  (footprint "User_Text_Part"
    (layer "F.Cu")
    (uuid "{u_ut}")
    (at 50 50)
    (fp_text reference "R41" (at -10 0) (layer "F.SilkS") (uuid "88888888-8888-4888-8888-888888888821")
      (effects (font (size 1 1) (thickness 0.15))))
    (fp_text user "${{REFERENCE}}" (at 8 0) (layer "F.Fab") (uuid "88888888-8888-4888-8888-888888888822")
      (effects (font (size 1 1) (thickness 0.15))))
    (pad "1" smd rect (at -1 0) (size 0.8 0.8) (layers "F.Cu"))
    (pad "2" smd rect (at 1 0) (size 0.8 0.8) (layers "F.Cu"))
  )
)
"#
        );
        std::fs::write(&ut_path, &ut_src).unwrap();
        let mut ut_doc = crate::engine::Document::open(&ut_path).unwrap();
        let ut_scene = ut_doc.scene().unwrap();
        let ut_fp = ut_doc.find(u_ut).unwrap();
        // Inside `tf_box ± tol` (tf_box right edge 51.4, tol 0.25 -> 51.65) AND inside `fp_text user`
        // hull: hits! Outside `tf_box ± tol` at x=55 (R41 two-test gate): rejected!
        let user_near = ut_doc.hits_seen([51.55, 50.0], 0.25, &ut_scene).unwrap();
        assert_eq!(user_near.first().copied(), Some(ut_fp), "fp_text user inside tf_box+tol must hit: {user_near:?}");
        let user_far = ut_doc.hits_seen([55.0, 50.0], 0.25, &ut_scene).unwrap();
        assert!(!user_far.contains(&ut_fp), "outside text-free box + tol must be rejected by two-test gate (R41): {user_far:?}");
        // Gap between pad 1 (x=48.6) and legacy fp_text reference (x=40): x=44 is NOT in the hull!
        let ref_gap = ut_doc.hits_seen([44.0, 50.0], 0.25, &ut_scene).unwrap();
        assert!(!ref_gap.contains(&ut_fp), "legacy fp_text reference must NOT extend hull to x=44: {ref_gap:?}");

        // 4. Unkeyed legacy `fp_text` siblings: reference + value + user all
        //    without UUIDs -> only `fp_text user` extends the hull inside `tf_box ± tol`, NOT reference/value.
        let unk_path = dir.path().join("fp_text_unkeyed.kicad_pcb");
        let u_unk = "88888888-8888-4888-8888-888888888830";
        let unk_src = format!(
            r#"(kicad_pcb
  (version 20241229)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (37 "F.SilkS" user) (49 "F.Fab" user))
  (net 0 "")
  (footprint "Unkeyed_Text_Part"
    (layer "F.Cu")
    (uuid "{u_unk}")
    (at 50 50)
    (fp_text reference "R9" (at -10 0) (layer "F.SilkS")
      (effects (font (size 1 1) (thickness 0.15))))
    (fp_text value "10k" (at 0 -10) (layer "F.Fab")
      (effects (font (size 1 1) (thickness 0.15))))
    (fp_text user "NOTE" (at 8 0) (layer "F.Fab")
      (effects (font (size 1 1) (thickness 0.15))))
    (pad "1" smd rect (at -1 0) (size 0.8 0.8) (layers "F.Cu"))
    (pad "2" smd rect (at 1 0) (size 0.8 0.8) (layers "F.Cu"))
  )
)
"#
        );
        std::fs::write(&unk_path, &unk_src).unwrap();
        let mut unk_doc = crate::engine::Document::open(&unk_path).unwrap();
        let unk_scene = unk_doc.scene().unwrap();
        let unk_fp = unk_doc.find(u_unk).unwrap();
        assert_eq!(
            unk_doc.hits_seen([51.55, 50.0], 0.25, &unk_scene).unwrap().first().copied(),
            Some(unk_fp),
            "unkeyed fp_text user must extend hull inside tf_box+tol at x=51.55"
        );
        assert!(
            !unk_doc.hits_seen([55.0, 50.0], 0.25, &unk_scene).unwrap().contains(&unk_fp),
            "unkeyed fp_text user outside tf_box+tol must fail two-test gate"
        );
        assert!(
            !unk_doc.hits_seen([44.0, 50.0], 0.25, &unk_scene).unwrap().contains(&unk_fp),
            "unkeyed fp_text reference must NOT extend hull to x=44"
        );
        assert!(
            !unk_doc.hits_seen([50.0, 44.0], 0.25, &unk_scene).unwrap().contains(&unk_fp),
            "unkeyed fp_text value must NOT extend hull to y=44"
        );

        // 5. Oversized footprint vs overhanging non-hull neighbour:
        //    oversized `Big_Part` whose hull covers (100,100) must beat a non-hull neighbour
        //    reached only through an overhanging RefDes label when Text is filtered off.
        let nb_path = dir.path().join("oversized_vs_neighbour.kicad_pcb");
        let u_big = "88888888-8888-4888-8888-888888888840";
        let u_nb = "88888888-8888-4888-8888-888888888841";
        let nb_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (footprint "Big_Hull"
    (layer "F.Cu")
    (uuid "{u_big}")
    (at 100 100)
    (pad "1" smd rect (at -20 -20) (size 1 1) (layers "F.Cu"))
    (pad "2" smd rect (at 20 20) (size 1 1) (layers "F.Cu"))
  )
  (footprint "Small_Neighbour"
    (layer "F.Cu")
    (uuid "{u_nb}")
    (at 70 100)
    (property "Reference" "C17" (at 30 0) (layer "F.SilkS") (uuid "88888888-8888-4888-8888-888888888842")
      (effects (font (size 1.5 1.5) (thickness 0.2))))
    (pad "1" smd rect (at -1 0) (size 0.8 0.8) (layers "F.Cu"))
    (pad "2" smd rect (at 1 0) (size 0.8 0.8) (layers "F.Cu"))
  )
)
"#
        );
        std::fs::write(&nb_path, &nb_src).unwrap();
        let mut nb_doc = crate::engine::Document::open(&nb_path).unwrap();
        let nb_scene = nb_doc.scene().unwrap();
        let big = nb_doc.find(u_big).unwrap();
        let nb_hits = nb_doc.hits_seen([100.0, 100.0], 0.625, &nb_scene).unwrap();
        let nb_no_text: Vec<u64> = nb_hits
            .into_iter()
            .filter(|&id| !(pieces::is_piece(id) && !pieces::is_pad(id)))
            .collect();
        let nb_ranked = nb_doc
            .prefer_active_layer_hits(&nb_no_text, [100.0, 100.0], 0.625, Some([8.0, 6.0]), &nb_scene)
            .unwrap();
        assert_eq!(nb_ranked[0], big, "oversized hull-covering part must beat non-hull overhanging neighbour: {nb_ranked:?}");

        // 6. Locked J4 + overhanging C17 Value field: when J4 is filtered out
        //    (locked) and Text is off, C17 whose hull is far away must be dropped completely (`[]`).
        let nb_id = nb_doc.find(u_nb).unwrap();
        assert!(
            !nb_no_text.contains(&nb_id),
            "neighbour reached only via overhanging Reference/Value field must be dropped from hits_seen: {nb_no_text:?}"
        );

        // 7. `minSlop + 1 px` hull-distance tiering:
        //    Big16 (4x4 = 16 mm²) covering the click vs Small1 (1x1 = 1 mm²) 0.042 mm away.
        //    At 8 px/mm (t=0.625, 1 px = 0.125 mm): 0.042 <= 0.125 -> Small1 wins!
        //    At 40 px/mm (t=0.125, 1 px = 0.025 mm): 0.042 > 0.025 -> Big16 wins!
        let tier_path = dir.path().join("hull_dist_tier.kicad_pcb");
        let u_b16 = "88888888-8888-4888-8888-888888888850";
        let u_s1 = "88888888-8888-4888-8888-888888888851";
        let tier_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (footprint "Big16"
    (layer "F.Cu")
    (uuid "{u_b16}")
    (at 50 50)
    (fp_rect (start -2 -2) (end 2 2) (stroke (width 0.01)) (layer "F.SilkS"))
  )
  (footprint "Small1"
    (layer "F.Cu")
    (uuid "{u_s1}")
    (at 50.542 50)
    (fp_rect (start -0.5 -0.5) (end 0.5 0.5) (stroke (width 0.01)) (layer "F.SilkS"))
  )
)
"#
        );
        std::fs::write(&tier_path, &tier_src).unwrap();
        let mut tier_doc = crate::engine::Document::open(&tier_path).unwrap();
        let tier_scene = tier_doc.scene().unwrap();
        let b16 = tier_doc.find(u_b16).unwrap();
        let s1 = tier_doc.find(u_s1).unwrap();
        let hits_8 = tier_doc.hits_seen([50.0, 50.0], 0.625, &tier_scene).unwrap();
        assert_eq!(hits_8.first().copied(), Some(s1), "at 8 px/mm, 0.042 mm <= 1 px -> Small1 must win: {hits_8:?}");
        let hits_40 = tier_doc.hits_seen([50.0, 50.0], 0.125, &tier_scene).unwrap();
        assert_eq!(hits_40.first().copied(), Some(b16), "at 40 px/mm, 0.042 mm > 1 px -> Big16 must win: {hits_40:?}");

        // 8. Anchor-seeded `GetBoundingBox(false)` (`footprint.cpp:2413`):
        //    anchor at (0,0) + single 1 mm pad at (10,0) -> tf_box x spans [-0.25, 10.5] (width 10.75 mm),
        //    so on an 8 mm wide viewport the footprint is oversized and yields to a nearby track.
        let anc_path = dir.path().join("anchor_seed_tf_box.kicad_pcb");
        let u_anc = "88888888-8888-4888-8888-888888888860";
        let u_trk = "88888888-8888-4888-8888-888888888861";
        let anc_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal))
  (net 0 "")
  (footprint "Remote_Pad"
    (layer "F.Cu")
    (uuid "{u_anc}")
    (at 0 0)
    (pad "1" smd rect (at 10 0) (size 1 1) (layers "F.Cu"))
  )
  (segment (start 10.2 -2) (end 10.2 2) (width 0.2) (layer "F.Cu") (net 0) (uuid "{u_trk}"))
)
"#
        );
        std::fs::write(&anc_path, &anc_src).unwrap();
        let mut anc_doc = crate::engine::Document::open(&anc_path).unwrap();
        let anc_scene = anc_doc.scene().unwrap();
        let anc_fp = anc_doc.find(u_anc).unwrap();
        let anc_trk = anc_doc.find(u_trk).unwrap();
        let anc_hits = anc_doc.hits_seen([10.0, 0.0], 0.625, &anc_scene).unwrap();
        let anc_no_pads: Vec<u64> = anc_hits
            .into_iter()
            .filter(|&id| !pieces::is_pad(id))
            .collect();
        let anc_ranked = anc_doc
            .prefer_active_layer_hits(&anc_no_pads, [10.0, 0.0], 0.625, Some([8.0, 8.0]), &anc_scene)
            .unwrap();
        assert_eq!(
            anc_ranked.first().copied(),
            Some(anc_trk),
            "anchor-seeded tf_box width 10.75 mm > 8 mm viewport must demote Remote_Pad behind track: {anc_ranked:?} (fp={anc_fp}, trk={anc_trk})"
        );

        // 9. Direct track under cursor sets `minSlop = 0`:
        //    F.Cu active at 8 px/mm (t=0.625, 1 px=0.125 mm). B.Cu 0.38 mm track centred at (50,50)
        //    (score 0.1444), F.Cu 0.4 mm square fp at 0.30 mm away (score 0.16), plus 2x2 fp at
        //    0.20 mm away. With track present, neither fp is within 1 px of minSlop=0 -> track wins!
        //    With track filtered out, best_fp_dist=0.20 -> smaller fp at 0.30 mm wins!
        let trk_path = dir.path().join("min_slop_direct_track.kicad_pcb");
        let u_bt = "88888888-8888-4888-8888-888888888870";
        let u_fs = "88888888-8888-4888-8888-888888888871";
        let u_fl = "88888888-8888-4888-8888-888888888872";
        let trk_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "")
  (segment (start 48 50) (end 52 50) (width 0.38) (layer "B.Cu") (net 0) (uuid "{u_bt}"))
  (footprint "Small_F"
    (layer "F.Cu")
    (uuid "{u_fs}")
    (at 50 50.5)
    (pad "1" smd rect (at 0 0) (size 0.4 0.4) (layers "F.Cu"))
  )
  (footprint "Big_F"
    (layer "F.Cu")
    (uuid "{u_fl}")
    (at 50 48.8)
    (pad "1" smd rect (at 0 0) (size 2 2) (layers "F.Cu"))
  )
)
"#
        );
        std::fs::write(&trk_path, &trk_src).unwrap();
        let mut trk_doc = crate::engine::Document::open(&trk_path).unwrap();
        let mut trk_scene = trk_doc.scene().unwrap();
        trk_scene.active_layer = Some(0);
        let bt = trk_doc.find(u_bt).unwrap();
        let fs = trk_doc.find(u_fs).unwrap();
        let fl = trk_doc.find(u_fl).unwrap();
        let trk_hits = trk_doc.hits_seen([50.0, 50.0], 0.625, &trk_scene).unwrap();
        let no_pads: Vec<u64> = trk_hits.into_iter().filter(|&id| !pieces::is_pad(id)).collect();
        let with_track = trk_doc
            .prefer_active_layer_hits(&no_pads, [50.0, 50.0], 0.625, None, &trk_scene)
            .unwrap();
        assert_eq!(
            with_track.first().copied(),
            Some(bt),
            "direct B.Cu track sets minSlop=0 so F.Cu fp 0.30 mm away must NOT jump ahead: {with_track:?} (bt={bt}, fs={fs}, fl={fl})"
        );
        let without_track: Vec<u64> = no_pads.into_iter().filter(|&id| id != bt).collect();
        let fps_only = trk_doc
            .prefer_active_layer_hits(&without_track, [50.0, 50.0], 0.625, None, &trk_scene)
            .unwrap();
        assert_eq!(
            fps_only.first().copied(),
            Some(fs),
            "with track filtered out, best_fp_dist=0.20 admits Small_F (0.30 mm <= 0.325): {fps_only:?}"
        );

        // 10. Singleton non-hull footprint dropped in `prefer_active_layer_hits`:
        //     visible `fp_text user` 8 mm from pads -> after Text is filtered off, sole owner must
        //     be dropped (`[]`).
        let sole_fp = ut_doc
            .prefer_active_layer_hits(&[ut_fp], [58.0, 50.0], 0.25, None, &ut_scene)
            .unwrap();
        assert!(
            sole_fp.is_empty(),
            "singleton footprint outside tf_box+tol must be dropped in prefer_active_layer_hits: {sole_fp:?}"
        );

        // 11. Stroked `Shape::Polygon` stroke width in hull:
        //     1x1 fp_rect with 0.2 mm stroke extends to ±0.6 mm, so at 40 px/mm (t=0.125 mm)
        //     clicking 0.65 mm from center (0.05 mm from outer stroke edge) must hit!
        let poly_path = dir.path().join("stroked_poly_hull.kicad_pcb");
        let u_pl = "88888888-8888-4888-8888-888888888880";
        let poly_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (footprint "Stroked_Box"
    (layer "F.Cu")
    (uuid "{u_pl}")
    (at 50 50)
    (fp_rect (start -0.5 -0.5) (end 0.5 0.5) (stroke (width 0.2)) (layer "F.SilkS"))
  )
)
"#
        );
        std::fs::write(&poly_path, &poly_src).unwrap();
        let mut poly_doc = crate::engine::Document::open(&poly_path).unwrap();
        let poly_scene = poly_doc.scene().unwrap();
        let pl_fp = poly_doc.find(u_pl).unwrap();
        let poly_hits = poly_doc.hits_seen([50.70, 50.0], 0.125, &poly_scene).unwrap();
        assert_eq!(
            poly_hits.first().copied(),
            Some(pl_fp),
            "stroked fp_rect (half-width 0.1 mm -> edge at 50.6) must hit at 50.70 with t=0.125: {poly_hits:?}"
        );

        // 12. Mixed-tier `minSlop + 1 px` cap ordering:
        //     (a) Direct B.Cu track (0.38 wide) + F.Cu 0.4x0.4 part (0.16 mm²) at 0.10 mm +
        //         smaller F.Cu 0.3x0.3 part (0.09 mm²) at 0.20 mm -> 0.16 part must beat track
        //         even with the smaller farther part present!
        //     (b) Click 0.025 mm outside the track + single F.Cu 0.4x0.4 part at 0.30 mm ->
        //         minSlop = 0.025 -> tier = 0.150 < 0.30 -> track must stay first!
        let mix_path = dir.path().join("mixed_min_slop.kicad_pcb");
        let u_mt = "88888888-8888-4888-8888-888888888890";
        let u_ma = "88888888-8888-4888-8888-888888888891";
        let u_mb = "88888888-8888-4888-8888-888888888892";
        let mix_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (net 0 "")
  (segment (start 48 50) (end 52 50) (width 0.38) (layer "B.Cu") (net 0) (uuid "{u_mt}"))
  (footprint "Mid_F"
    (layer "F.Cu")
    (uuid "{u_ma}")
    (at 50 50.30)
    (pad "1" smd rect (at 0 0) (size 0.4 0.4) (layers "F.Cu"))
  )
  (footprint "Tiny_Far"
    (layer "F.Cu")
    (uuid "{u_mb}")
    (at 50 49.65)
    (pad "1" smd rect (at 0 0) (size 0.3 0.3) (layers "F.Cu"))
  )
)
"#
        );
        std::fs::write(&mix_path, &mix_src).unwrap();
        let mut mix_doc = crate::engine::Document::open(&mix_path).unwrap();
        let mut mix_scene = mix_doc.scene().unwrap();
        mix_scene.active_layer = Some(0);
        let ma = mix_doc.find(u_ma).unwrap();
        let mix_hits = mix_doc.hits_seen([50.0, 50.0], 0.625, &mix_scene).unwrap();
        let mix_no_pads: Vec<u64> = mix_hits.into_iter().filter(|&id| !pieces::is_pad(id)).collect();
        let mix_ranked = mix_doc
            .prefer_active_layer_hits(&mix_no_pads, [50.0, 50.0], 0.625, None, &mix_scene)
            .unwrap();
        assert_eq!(
            mix_ranked.first().copied(),
            Some(ma),
            "direct track + 0.10 mm F.Cu part + 0.20 mm tiny part -> 0.10 mm F.Cu part must win: {mix_ranked:?}"
        );
        // (b) Click 0.025 mm outside track (y = 50.215, track edge at 50.19) with Small_F 0.30 mm away:
        let near_hits = trk_doc.hits_seen([50.0, 49.785], 0.625, &trk_scene).unwrap();
        let near_no_pads: Vec<u64> = near_hits
            .into_iter()
            .filter(|&id| !pieces::is_pad(id) && id != fl)
            .collect();
        let near_ranked = trk_doc
            .prefer_active_layer_hits(&near_no_pads, [50.0, 49.785], 0.625, None, &trk_scene)
            .unwrap();
        assert_eq!(
            near_ranked.first().copied(),
            Some(bt),
            "0.025 mm outside track sets minSlop=0.025 -> F.Cu fp 0.515 mm away must NOT beat track: {near_ranked:?}"
        );

        // 13. Laid-out silk `level_box` (`C5` boundary control):
        //     1 mm text, 0.15 mm pen, angle 0° centered at (136.2, 82) -> level_box y = 81.15175..82.84825.
        //     At (136.96, 80.66), gap to box top is 0.49175 mm:
        //     - 10 px/mm (t = 0.500 mm): C5 silk text beats via!
        //     - 11 px/mm (t = 0.4545 mm): via beats C5 silk text!
        let silk_box_path = dir.path().join("silk_level_box_c5.kicad_pcb");
        let u_via = "88888888-8888-4888-8888-8888888888a0";
        let u_c5 = "88888888-8888-4888-8888-8888888888a1";
        let u_c5_ref = "88888888-8888-4888-8888-8888888888a2";
        let silk_box_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (via (at 136.96 80.66) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net 0) (uuid "{u_via}"))
  (footprint "C_0603"
    (layer "F.Cu")
    (uuid "{u_c5}")
    (at 136.2 82)
    (property "Reference" "C5" (at 0 0 0) (layer "F.SilkS") (uuid "{u_c5_ref}")
      (effects (font (size 1 1) (thickness 0.15))))
    (pad "1" smd rect (at -1 0) (size 0.6 0.6) (layers "F.Cu"))
  )
)
"#
        );
        std::fs::write(&silk_box_path, &silk_box_src).unwrap();
        let mut sb_doc = crate::engine::Document::open_shared(&silk_box_path).unwrap();
        let mut sb_scene = sb_doc.scene().unwrap();
        sb_scene.active_layer = Some(37); // F.SilkS active
        let via_id = sb_doc.find(u_via).unwrap();
        let sb_hits_10 = sb_doc.hits_seen([136.96, 80.66], 0.500, &sb_scene).unwrap();
        let sb_ranked_10 = sb_doc
            .prefer_active_layer_hits(&sb_hits_10, [136.96, 80.66], 0.500, None, &sb_scene)
            .unwrap();
        assert_ne!(
            sb_ranked_10.first().copied(),
            Some(via_id),
            "at 10 px/mm (t=0.500 >= 0.49175), C5 level_box must beat via on active F.SilkS: {sb_ranked_10:?}"
        );
        let sb_hits_11 = sb_doc.hits_seen([136.96, 80.66], 5.0 / 11.0, &sb_scene).unwrap();
        let sb_ranked_11 = sb_doc
            .prefer_active_layer_hits(&sb_hits_11, [136.96, 80.66], 5.0 / 11.0, None, &sb_scene)
            .unwrap();
        assert_eq!(
            sb_ranked_11.first().copied(),
            Some(via_id),
            "at 11 px/mm (t=0.4545 < 0.49175), C5 level_box must miss and via must win: {sb_ranked_11:?}"
        );

        // 14. Outline-font (`render_cache` -> `Shape::Polygon`) silk text (`TX` on Feather): cached `level_box` must be consulted
        //     even when glyphs are emitted as `Shape::Polygon(..., INK_FILL)`.
        let tx_path = dir.path().join("silk_outline_tx.kicad_pcb");
        let u_tx_via = "88888888-8888-4888-8888-8888888888b0";
        let u_tx_txt = "88888888-8888-4888-8888-8888888888b1";
        let tx_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
  (net 0 "")
  (via (at 169.19 112.07) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net 0) (uuid "{u_tx_via}"))
  (gr_text "TX"
    (at 168.62 113.33 0)
    (layer "F.SilkS")
    (uuid "{u_tx_txt}")
    (effects (font (face "Ubuntu Sans") (size 0.8 0.7) (thickness 0.16) (bold yes)))
    (render_cache "TX" 0
      (polygon (pts (xy 168.0 112.89) (xy 169.25 112.89) (xy 169.25 113.77) (xy 168.0 113.77)))
    )
  )
)
"#
        );
        std::fs::write(&tx_path, &tx_src).unwrap();
        let mut tx_doc = crate::engine::Document::open(&tx_path).unwrap();
        let mut tx_scene = tx_doc.scene().unwrap();
        tx_scene.active_layer = Some(37); // F.SilkS active
        let tx_id = tx_doc.find(u_tx_txt).unwrap();
        assert!(
            tx_scene
                .items()
                .iter()
                .any(|item| item.id == tx_id && matches!(item.shape, Shape::Polygon(..))),
            "TX render_cache fixture must emit Shape::Polygon (not stroke fallback)"
        );
        let tx_hits = tx_doc.hits_seen([169.19, 112.07], 0.625, &tx_scene).unwrap();
        let tx_ranked = tx_doc
            .prefer_active_layer_hits(&tx_hits, [169.19, 112.07], 0.625, None, &tx_scene)
            .unwrap();
        assert_eq!(
            tx_ranked.first().copied(),
            Some(tx_id),
            "outlined silk text TX must use cached level_box and beat via at (169.19, 112.07): {tx_ranked:?}"
        );

        // 16. Circumscribed `ARC_LOW_DEF` `ERROR_OUTSIDE` circle hull (`footprint.cpp:2624`): r=1.525 mm produces a 24-gon rotated 7.5° whose
        //     top horizontal edge spans x = ±0.20077 mm at y = -1.525 mm.
        let mut c24_pts = Vec::new();
        collect_shape_hull_points(&Shape::Circle([0.0, 0.0], 1.525, 0.0), &mut c24_pts);
        assert_eq!(c24_pts.len(), 24, "r=1.525 mm at ARC_LOW_DEF 0.02 mm must sample 24 vertices");
        let c24_hull = convex_hull_2d(c24_pts);
        let d_corner = hull_distance([0.20077, -1.525], &c24_hull);
        assert!(
            d_corner < 1e-4,
            "circumscribed 24-gon must cover KiCad top-edge corner (0.20077, -1.525): dist={d_corner}"
        );
        // 0.4 mm diameter (r=0.2 mm) at 22.5°, radius 0.210 mm:
        // pad (min 16 sides) misses (flat at 0.200 mm), drawing (min 8 sides) hits (corner at 0.2165 mm).
        let ray = [0.210 * 22.5f64.to_radians().cos(), 0.210 * 22.5f64.to_radians().sin()];
        let mut pad_pts = Vec::new();
        collect_shape_hull_points_with_min(&Shape::Circle([0.0, 0.0], 0.2, 0.0), 16.0, &mut pad_pts);
        assert_eq!(pad_pts.len(), 16, "0.4 mm pad must use 16-side minimum");
        assert!(
            !point_in_convex_hull(ray, &convex_hull_2d(pad_pts)),
            "0.4 mm pad 16-gon must miss 0.210 mm at 22.5°"
        );
        let mut drw_pts = Vec::new();
        collect_shape_hull_points_with_min(&Shape::Circle([0.0, 0.0], 0.2, 0.0), 8.0, &mut drw_pts);
        assert_eq!(drw_pts.len(), 8, "0.4 mm drawing must use 8-side minimum");
        assert!(
            point_in_convex_hull(ray, &convex_hull_2d(drw_pts)),
            "0.4 mm drawing 8-gon must hit 0.210 mm at 22.5°"
        );

        // 17. `PCB_TEXT::buildBoundingHull` local ink rectangle: two tiny pads at (-2,-2) and (+2,+2) keep `tf_box`
        //     covering (50.8, 49.2) while leaving that upper-right corner outside the pad hull;
        //     adding `fp_text user "L"` includes its empty upper-right glyph corner via the local
        //     ink bounding rectangle.
        let th_pad_only_path = dir.path().join("fp_text_user_ink_rect_pads_only.kicad_pcb");
        let u_th = "88888888-8888-4888-8888-8888888888c0";
        let u_th_t = "88888888-8888-4888-8888-8888888888c1";
        let th_pad_only_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (49 "F.Fab" user))
  (net 0 "")
  (footprint "L_Text_Part"
    (layer "F.Cu")
    (uuid "{u_th}")
    (at 50 50)
    (pad "1" smd rect (at -2 -2) (size 0.4 0.4) (layers "F.Cu"))
    (pad "2" smd rect (at 2 2) (size 0.4 0.4) (layers "F.Cu"))
  )
)
"#
        );
        std::fs::write(&th_pad_only_path, &th_pad_only_src).unwrap();
        let mut th_pad_doc = crate::engine::Document::open(&th_pad_only_path).unwrap();
        let th_pad_scene = th_pad_doc.scene().unwrap();
        let th_pad_fp = th_pad_doc.find(u_th).unwrap();
        assert!(
            !th_pad_doc.hits_seen([50.8, 49.2], 0.0, &th_pad_scene).unwrap().contains(&th_pad_fp),
            "control: pads-only diagonal hull must miss upper-right (50.8, 49.2)"
        );

        let th_path = dir.path().join("fp_text_user_ink_rect.kicad_pcb");
        let th_src = format!(
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (layers (0 "F.Cu" signal) (49 "F.Fab" user))
  (net 0 "")
  (footprint "L_Text_Part"
    (layer "F.Cu")
    (uuid "{u_th}")
    (at 50 50)
    (pad "1" smd rect (at -2 -2) (size 0.4 0.4) (layers "F.Cu"))
    (pad "2" smd rect (at 2 2) (size 0.4 0.4) (layers "F.Cu"))
    (fp_text user "L" (at 0 0 0) (layer "F.Fab") (uuid "{u_th_t}")
      (effects (font (size 3 3) (thickness 0.2))))
  )
)
"#
        );
        std::fs::write(&th_path, &th_src).unwrap();
        let mut th_doc = crate::engine::Document::open(&th_path).unwrap();
        let th_scene = th_doc.scene().unwrap();
        let th_fp = th_doc.find(u_th).unwrap();
        let th_hits = th_doc.hits_seen([50.8, 49.2], 0.0, &th_scene).unwrap();
        assert!(
            th_hits.contains(&th_fp),
            "fp_text user local ink rectangle must include upper-right corner of L: {th_hits:?}"
        );

        // 15. Background adoption (`Doc::install`): moving C5 +10 mm in view 1
        //     and adopting via `Document::reader().read() -> install` in view 2 must update
        //     `text_boxes` so old (136.96, 80.66) misses C5 and new (146.96, 80.66) hits C5.
        let mut sb_view2 = crate::engine::Document::open_shared(&silk_box_path).unwrap();
        let _ = sb_view2.scene().unwrap();
        let c5_fp = sb_doc.find(u_c5).unwrap();
        sb_doc
            .apply(&crate::editors::tools::Edit::Move {
                ids: vec![c5_fp],
                delta: [10.0, 0.0],
            })
            .unwrap();
        let reader = sb_view2.reader().read().unwrap();
        sb_view2.install(reader);
        let mut v2_scene = sb_view2.scene().unwrap();
        v2_scene.active_layer = Some(37);
        let v2_via = sb_view2.find(u_via).unwrap();
        let old_hits = sb_view2.hits_seen([136.96, 80.66], 0.500, &v2_scene).unwrap();
        let old_ranked = sb_view2
            .prefer_active_layer_hits(&old_hits, [136.96, 80.66], 0.500, None, &v2_scene)
            .unwrap();
        assert_eq!(
            old_ranked.first().copied(),
            Some(v2_via),
            "after moving C5 +10 mm, old (136.96, 80.66) must miss C5 in adopted view 2: {old_ranked:?}"
        );
        let new_hits = sb_view2.hits_seen([146.96, 80.66], 0.500, &v2_scene).unwrap();
        assert!(
            !new_hits.is_empty(),
            "after moving C5 +10 mm, new (146.96, 80.66) must hit C5 in adopted view 2"
        );
    }
}
