//! What is still to be connected on a board, net by net, and where a route or a carried part is
//! heading. Only nets whose copper changed are worked out again after an edit.
use super::review::{Copper, join_with_ids, pieces};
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
    pub lines: Vec<[XY; 2]>,
    pub meta: Vec<crate::canvas::AirwireMeta>,
}
/// A net of some carried items: the ends that move, and those that stay.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loose {
    pub net: String,
    pub here: Vec<XY>,
    pub there: Vec<XY>,
}
/// By net, a digest of its copper, the lines found for it, and per-endpoint copper/owner metadata.
pub(super) type Known = HashMap<String, (u64, Vec<[XY; 2]>, Vec<crate::canvas::AirwireMeta>)>;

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

    pub(super) fn unrouted(&mut self) -> R<Vec<Unrouted>> {
        let mut pad_by_shape: HashMap<u32, u64> = HashMap::new();
        if let Some(scene) = self.scene.as_ref() {
            for &(shape_idx, piece_id) in scene.pieces.iter() {
                if super::is_pad(piece_id) {
                    pad_by_shape.insert(shape_idx, piece_id);
                }
            }
        }
        let mut digests: HashMap<&str, Digest> = HashMap::new();
        let mut shape_idx = 0u32;
        if let Some(scene) = self.scene.as_ref()
            && self.kind == KB_DOC_BOARD
            && self.owners.len() == scene.items().len()
        {
            let copper_layers: HashSet<i32> = self.layers.iter().filter(|l| l.copper).map(|l| l.id).collect();
            for (idx, (item, &owner)) in scene.items().iter().zip(&self.owners).enumerate() {
                let t = self.items[owner as usize];
                if t.net_len > 0 && copper_layers.contains(&item.layer) && !item.shape.is_text() {
                    let net = self.text_at(t.net_off, t.net_len)?;
                    let pad_id = pad_by_shape.get(&(idx as u32)).copied().unwrap_or(0);
                    let d = digests.entry(net).or_insert(Digest(0));
                    d.add((item.layer as u32 as u64) << 32 | t.kind as u64);
                    d.add(item.id);
                    d.add(pad_id);
                    d.shape(&item.shape);
                }
            }
            shape_idx = scene.items().len() as u32;
        }
        let _ = shape_idx;
        let mut known: Known = HashMap::with_capacity(digests.len());
        let mut changed: HashMap<&str, Vec<(Copper, u64, u64, i32)>> = HashMap::new();
        for (net, d) in &digests {
            match self.airwires.get(*net) {
                Some(old) if old.0 == d.0 => drop(known.insert((*net).into(), old.clone())),
                _ => drop(changed.insert(net, vec![])),
            }
        }
        if !changed.is_empty() {
            if let Some(scene) = self.scene.as_ref()
                && self.kind == KB_DOC_BOARD
                && self.owners.len() == scene.items().len()
            {
                let copper_layers: HashSet<i32> = self.layers.iter().filter(|l| l.copper).map(|l| l.id).collect();
                for (idx, (item, &owner)) in scene.items().iter().zip(&self.owners).enumerate() {
                    let t = self.items[owner as usize];
                    if t.net_len > 0 && copper_layers.contains(&item.layer) && !item.shape.is_text() {
                        let net = self.text_at(t.net_off, t.net_len)?;
                        if let Some(copper) = changed.get_mut(net) {
                            let pad_id = pad_by_shape.get(&(idx as u32)).copied().unwrap_or(0);
                            copper.push((Copper::new(item, owner, t.kind), item.id, pad_id, item.layer));
                        }
                    }
                }
            }
            // The largest first, so that no thread is left alone with it.
            let mut work: Vec<(&str, Vec<(Copper, u64, u64, i32)>)> = changed.into_iter().collect();
            work.sort_by_key(|w| w.1.len());
            let threads = std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 8).min(work.len().div_ceil(16));
            let work = std::sync::Mutex::new(work);
            let found = std::sync::Mutex::new(vec![]);
            let run = || loop {
                let Some((net, entries)) = work.lock().unwrap().pop() else { break };
                let copper: Vec<Copper> = entries.iter().map(|(c, _, _, _)| c.clone()).collect();
                let raw_pieces = pieces(&copper);
                // Keep per-island endpoint metadata separate so two disconnected islands at
                // identical XY (e.g. F.Cu and B.Cu SMD pads without a via) never merge layers.
                let mut island_maps: Vec<HashMap<[u64; 2], (u64, u64, u64)>> = Vec::with_capacity(raw_pieces.len());
                let mut groups: Vec<Vec<XY>> = Vec::with_capacity(raw_pieces.len());
                for (members, ends) in raw_pieces {
                    let mut map: HashMap<[u64; 2], (u64, u64, u64)> = HashMap::new();
                    for idx in members {
                        let (c, item_id, pad_id, layer) = &entries[idx];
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
                let net_hash = crate::canvas::net_key(net);
                for ([a, b], [ia, ib]) in joined {
                    lines.push([a, b]);
                    let (la, oa, pa) = island_maps[ia].get(&a.map(f64::to_bits)).copied().unwrap_or((u64::MAX, 0, 0));
                    let (lb, ob, pb) = island_maps[ib].get(&b.map(f64::to_bits)).copied().unwrap_or((u64::MAX, 0, 0));
                    meta.push(crate::canvas::AirwireMeta { layers: [la, lb], owners: [oa, ob], pads: [pa, pb], net: net_hash });
                }
                found.lock().unwrap().push((net, lines, meta));
            };
            std::thread::scope(|s| {
                (1..threads).for_each(|_| drop(s.spawn(run)));
                run();
            });
            for (net, lines, meta) in found.into_inner().unwrap() {
                known.insert(net.into(), (digests[net].0, lines, meta));
            }
        }
        let mut out: Vec<Unrouted> = known
            .iter()
            .filter(|(_, k)| !k.1.is_empty())
            .map(|(net, k)| Unrouted { net: net.clone(), lines: k.1.clone(), meta: k.2.clone() })
            .collect();
        out.sort_by(|a, b| a.net.cmp(&b.net));
        self.airwires = known;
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
        let mut copper = vec![];
        let mut owners = vec![];
        let mut faces = HashMap::<u32, u64>::new();
        self.each_copper(|n, item, owner, t| {
            if n == net {
                copper.push(Copper::new(item, owner, t.kind));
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
        for (i, id) in self.places_matching(at, t, scene, |_| true)? {
            // What can be picked by itself comes before what it belongs to.
            found.extend(self.pieces.of.get(i as usize).copied().filter(|p| *p != 0));
            // A symbol is not where its fields are.
            if !found.last().is_some_and(|f| pieces::is_sheet_field(*f)) {
                found.push(id);
            }
        }
        if self.kind == KB_DOC_SCHEMATIC {
            near = self.pins_first(at, &mut found)?;
        }
        if found.is_empty() && self.kind == KB_DOC_SCHEMATIC {
            found.extend(self.body_at(at, scene));
        }
        found.extend(near);
        Ok(found)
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
    /// What was hit: its place among the items, and its number or that of the part it is in.
    fn places_matching(&self, at: XY, t: f64, scene: &Scene, accept: impl Fn(u64) -> bool) -> R<Vec<(u32, u64)>> {
        let mut hits = self.hits(at, t)?;
        self.vias_first(at, &mut hits, scene)?;
        hits.retain(|&i| self.ids.get(i as usize).is_some_and(|&id| accept(id)));
        if self.owners.len() != scene.items().len() || hits.is_empty() {
            return Ok(hits.iter().map(|&i| (i, self.ids[i as usize])).collect());
        }
        let ids: Vec<u64> = hits.iter().map(|&i| self.ids.get(i as usize).copied().unwrap_or_default()).collect();
        // A piece of a footprint must itself be visible, the footprint only some of it.
        let mut seen = vec![false; hits.len()];
        let mut drawn = vec![false; hits.len()];
        for (i, (item, &owner)) in scene.items().iter().zip(&self.owners).enumerate() {
            if !ids.contains(&item.id) {
                continue;
            }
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
        for (shape, owner) in scene.items().iter().zip(&self.owners).filter(|(_, o)| items.contains(o)) {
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
}
