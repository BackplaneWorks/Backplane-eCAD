//! What is drawn of a board apart from its texts, on several threads: nothing of this asks the engine.
use super::*;
use std::collections::HashSet;
use std::ops::Range;

pub(super) type Entry = (Item, u32);
pub(super) type Passes = [Vec<Entry>; 9];
/// Fewer are drawn before a thread would have started.
pub(super) const FEW: usize = 8192;

/// The lists that say how a primitive looks.
pub(super) struct Paint<'a> {
    pub items: &'a [Raw],
    pub ids: &'a [u64],
    pub points: &'a [kicad_scene_Pt],
    pub areas: &'a HashSet<(u64, u64)>,
    pub colors: &'a HashMap<i32, u32>,
    pub copper: &'a HashSet<i32>,
    pub back_non_copper: &'a HashSet<i32>,
    /// By item.
    pub th_pads: &'a [bool],
    pub front: Option<i32>,
    pub back: Option<i32>,
}

/// What one thread drew of a part of the primitives.
#[derive(Default)]
struct Part {
    passes: Passes,
    /// The primitives among them that were left, and how long each pass was there.
    left: Vec<(usize, [usize; 9])>,
}

/// All that was drawn, to be put together with the rest in the order of the primitives.
pub(super) struct Painted {
    /// The primitives that are still to be drawn, in order.
    pub left: Vec<usize>,
    /// For each of those and the end of each part, what comes before it.
    steps: std::vec::IntoIter<(bool, [usize; 9])>,
    parts: std::vec::IntoIter<[std::vec::IntoIter<Entry>; 9]>,
    now: Option<[std::vec::IntoIter<Entry>; 9]>,
}
impl Painted {
    fn new(parts: Vec<Part>) -> Self {
        let (mut left, mut steps, mut lists) = (vec![], vec![], vec![]);
        for part in parts {
            let mut at = [0; 9];
            for (i, lens) in part.left {
                left.push(i);
                steps.push((false, std::array::from_fn(|n| lens[n] - at[n])));
                at = lens;
            }
            steps.push((true, std::array::from_fn(|n| part.passes[n].len() - at[n])));
            lists.push(part.passes.map(Vec::into_iter));
        }
        let mut parts = lists.into_iter();
        Self { left, steps: steps.into_iter(), now: parts.next(), parts }
    }
    /// Put down everything that comes before the next of `left`, or what is left of it after the last.
    pub fn up_to_next(&mut self, passes: &mut Passes) {
        for (ends, counts) in self.steps.by_ref() {
            if let Some(now) = &mut self.now {
                for ((pass, more), count) in passes.iter_mut().zip(now).zip(counts) {
                    pass.extend(more.take(count));
                }
            }
            if !ends {
                return;
            }
            self.now = self.parts.next();
        }
    }
    pub fn rest(mut self, passes: &mut Passes) {
        self.up_to_next(passes);
    }
}

impl Paint<'_> {
    /// A plated through-hole pad on copper.
    pub fn is_th_pad(&self, p: &kicad_scene_Prim, kind: u32) -> bool {
        kind == KB_ITEM_PAD && self.th_pads.get(p.item as usize).copied().unwrap_or(false) && self.copper.contains(&p.layer)
    }
    pub fn color(&self, p: &kicad_scene_Prim, kind: u32) -> u32 {
        let color = if p.flags & (KB_FLAG_HOLE | KB_FLAG_BACKGROUND) != 0 || p.layer == KB_LAYER_HOLE as i32 {
            0x10161eff
        } else if self.is_th_pad(p, kind) {
            crate::canvas::TH_PAD_COLOR
        } else {
            self.line_color(p)
        };
        if kind == KB_ITEM_ZONE && p.flags & KB_FLAG_FILLED != 0 { (color & 0xffffff00) | 0x52 } else { color }
    }
    fn line_color(&self, p: &kicad_scene_Prim) -> u32 {
        *self.colors.get(&p.layer).unwrap_or(&0x9ca3afff)
    }
    pub fn pass(&self, p: &kicad_scene_Prim, kind: u32) -> usize {
        if p.layer == KB_LAYER_HOLE as i32 {
            8
        } else if kind == KB_ITEM_ZONE || self.back_non_copper.contains(&p.layer) {
            // Back silkscreen, fab, courtyard, mask, and paste sit below copper when viewed from the front.
            0
        } else if kind == KB_ITEM_VIA || self.is_th_pad(p, kind) {
            6
        } else if matches!(kind, KB_ITEM_TRACK | KB_ITEM_PAD) {
            let base = match Some(p.layer) {
                l if l == self.front => 5,
                l if l == self.back => 3,
                _ => 1,
            };
            base + usize::from(kind != KB_ITEM_TRACK)
        } else {
            7
        }
    }

    /// Draw one primitive, unless that takes more than these lists or something is wrong with it.
    fn one(&self, p: &kicad_scene_Prim, passes: &mut Passes) -> bool {
        let (Some(t), Some(&id)) = (self.items.get(p.item as usize), self.ids.get(p.item as usize)) else { return false };
        let kind = t.kind;
        if p.flags & KB_FLAG_DASHED != 0 || kind == KB_ITEM_DIMENSION {
            return false;
        }
        let filled = p.flags & KB_FLAG_FILLED != 0;
        let (a, b, w) = (xy(p.x0, p.y0), xy(p.x1, p.y1), mm(p.width));
        let stroke = if filled { 0. } else { w.max(0.001) };
        // The line around a filled shape. Copper of a zone has none.
        let edge = if filled && kind != KB_ITEM_ZONE { w } else { 0. };
        let (layer, color, pass) = (p.layer, self.color(p, kind), self.pass(p, kind));
        let mut put = |shape: Shape| passes[pass].push((Item { id, layer, color, shape }, p.item));
        let border = match p.kind {
            KB_PRIM_LINE => {
                put(Shape::Line(a, b, w));
                None
            }
            KB_PRIM_CIRCLE => {
                put(Shape::Circle(a, b[0], stroke));
                Some(Shape::Circle(a, b[0], edge))
            }
            KB_PRIM_ARC if !filled => {
                put(arc(a, b, xy(p.x2, p.y2), w));
                None
            }
            KB_PRIM_POLYGON | KB_PRIM_POLYLINE => {
                let Ok(points) = slice(self.points, p.first, p.count) else { return false };
                let place = |q: &kicad_scene_Pt| xy(q.x, q.y);
                let open = points.len() >= 3 && points.first().map(place) != points.last().map(place);
                if p.kind == KB_PRIM_POLYGON || open && self.areas.contains(&(t.uuid_hi, t.uuid_lo)) {
                    let v: std::sync::Arc<[XY]> = points.iter().map(place).collect();
                    put(Shape::Polygon(v.clone(), stroke));
                    // An outline that is closed for its fill keeps the line it has.
                    (p.kind == KB_PRIM_POLYGON).then_some(Shape::Polygon(v, edge))
                } else {
                    points.windows(2).for_each(|q| put(Shape::Line(place(&q[0]), place(&q[1]), w)));
                    None
                }
            }
            _ => return false,
        };
        if let Some(shape) = border.filter(|_| edge > 0.) {
            // Over the fills of the others too.
            let pass = if pass == 2 { 3 } else { pass };
            passes[pass].push((Item { id, layer, color: self.line_color(p), shape }, p.item));
        }
        true
    }
    fn part(&self, places: impl Iterator<Item = usize>, prims: &[kicad_scene_Prim]) -> Part {
        let mut part = Part::default();
        for i in places {
            if !self.one(&prims[i], &mut part.passes) {
                part.left.push((i, std::array::from_fn(|n| part.passes[n].len())));
            }
        }
        part
    }
    /// Draw the primitives in these ranges.
    pub fn all(&self, ranges: &[Range<usize>], prims: &[kicad_scene_Prim]) -> Painted {
        let count: usize = ranges.iter().map(Range::len).sum();
        let workers = if count < FEW { 1 } else { std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 8) };
        self.spread(ranges, prims, workers)
    }
    fn spread(&self, ranges: &[Range<usize>], prims: &[kicad_scene_Prim], workers: usize) -> Painted {
        #[cfg(test)]
        if ONE_BY_ONE.get() {
            return Painted::new(vec![Part { left: ranges.iter().cloned().flatten().map(|i| (i, [0; 9])).collect(), ..Part::default() }]);
        }
        let count: usize = ranges.iter().map(Range::len).sum();
        if workers < 2 {
            return Painted::new(vec![self.part(ranges.iter().cloned().flatten(), prims)]);
        }
        let share = count.div_ceil(workers).max(1);
        // Each thread has the primitives from `from` on, counted over all ranges.
        let of = |from: usize| {
            let mut before = 0;
            let cut = ranges.iter().filter_map(move |r| {
                let (start, end) = (from.saturating_sub(before), (from + share).saturating_sub(before));
                before += r.len();
                (start < r.len() && end > 0).then(|| r.start + start..r.start + end.min(r.len()))
            });
            self.part(cut.flatten(), prims)
        };
        Painted::new(std::thread::scope(|scope| {
            let of = &of;
            let started: Vec<_> = (0..count).step_by(share).map(|from| scope.spawn(move || of(from))).collect();
            started.into_iter().map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
        }))
    }
}

#[cfg(test)]
thread_local! {
    /// Leave everything to the thread that asked, which goes through the primitives one by one.
    static ONE_BY_ONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All that a board can have: what is drawn at once, what is left for later, and lists that are too short.
    fn board() -> (Vec<Raw>, Vec<u64>, Vec<kicad_scene_Pt>, Vec<kicad_scene_Prim>) {
        let kinds = [KB_ITEM_TRACK, KB_ITEM_VIA, KB_ITEM_PAD, KB_ITEM_ZONE, KB_ITEM_GRAPHIC, KB_ITEM_TEXT, KB_ITEM_DIMENSION];
        let items: Vec<Raw> = (0..3000u64).map(|i| Raw { uuid_lo: i + 1, kind: kinds[i as usize % 7], parent: KB_NONE, ..Default::default() }).collect();
        let points = (0..997i64).map(|i| kicad_scene_Pt { x: i * 7919 % 100_003, y: i * 104_729 % 99_991, ..Default::default() }).collect();
        let shapes = [KB_PRIM_LINE, KB_PRIM_CIRCLE, KB_PRIM_ARC, KB_PRIM_POLYGON, KB_PRIM_POLYLINE, KB_PRIM_TEXT, KB_PRIM_BEZIER];
        let layers = [0, 2, 4, 5, 9, KB_LAYER_HOLE as i32];
        let prims = (0..20_000u32).map(|i| kicad_scene_Prim {
            item: i * 3 / 20,
            kind: shapes[(i * 31 % 101 % 7) as usize],
            layer: layers[(i * 17 % 53 % 6) as usize],
            flags: [0, KB_FLAG_FILLED, 0, KB_FLAG_HOLE, KB_FLAG_DASHED][(i * 13 % 47 % 5) as usize],
            width: i64::from(i % 4) * 100_000,
            x0: i64::from(i) * 1000, y0: 5_000_000, x1: 2_000_000 + i64::from(i), y1: i64::from(i) * 77, x2: 9_000_000, y2: 4_000_000,
            // The last ones reach past the end.
            first: i * 11 % 1000, count: i % 6 + 1,
            ..Default::default()
        }).collect();
        (items, (1..=3000).collect(), points, prims)
    }

    #[test]
    fn threads_draw_the_same_in_the_same_order() {
        let (items, ids, points, prims) = board();
        let th_pads: Vec<bool> = (0..items.len()).map(|i| i % 5 == 0).collect();
        let paint = Paint {
            items: &items,
            ids: &ids,
            points: &points,
            areas: &items.iter().filter(|t| t.uuid_lo % 3 == 0).map(|t| (t.uuid_hi, t.uuid_lo)).collect(),
            colors: &[(0, 0xff0000ff), (2, 0x00ff00ff), (5, 0x0000ffff)].into(),
            copper: &[0, 2, 4].into(),
            back_non_copper: &[9].into(),
            th_pads: &th_pads,
            front: Some(0),
            back: Some(2),
        };
        // One after the other, as it was always done.
        let in_turn = |ranges: &[Range<usize>]| {
            let mut passes = Passes::default();
            let mut left = vec![];
            for i in ranges.iter().cloned().flatten() {
                if !paint.one(&prims[i], &mut passes) {
                    left.push(i);
                    // What the caller draws in its place.
                    passes[i % 9].push((Item { id: i as u64, layer: -7, color: 0, shape: Shape::Circle([0.; 2], 1., 0.) }, 0));
                }
            }
            (passes, left)
        };
        for ranges in [vec![0..prims.len()], vec![3..4, 10..9000, 9000..9001, 12_345..20_000], vec![], vec![7..7]] {
            let want = in_turn(&ranges);
            assert!(ranges.is_empty() || ranges[0].is_empty() || !want.1.is_empty());
            for workers in [1, 2, 3, 8] {
                let mut painted = paint.spread(&ranges, &prims, workers);
                let mut passes = Passes::default();
                let left = std::mem::take(&mut painted.left);
                for &i in &left {
                    painted.up_to_next(&mut passes);
                    passes[i % 9].push((Item { id: i as u64, layer: -7, color: 0, shape: Shape::Circle([0.; 2], 1., 0.) }, 0));
                }
                painted.rest(&mut passes);
                assert!((passes, left) == want, "{workers} threads, {ranges:?}");
            }
        }
    }

    /// The whole scene of a real board, drawn at once and one primitive after the other, as opened and after a move.
    #[test]
    #[ignore = "requires the real Blood library and KB_TEST_BOARD"]
    fn a_real_board_looks_the_same_either_way() {
        let file = std::env::var_os("KB_TEST_BOARD").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("board.kicad_pcb");
        fs::copy(file, &copy).unwrap();
        let mut doc = open_doc(&copy).unwrap();
        let compare = |doc: &mut Doc| {
            let drawn = [true, false].map(|slow| {
                ONE_BY_ONE.set(slow);
                // Nothing of the last scene is used.
                doc.keep = None;
                doc.refresh().unwrap();
                (doc.scene.clone().unwrap(), doc.owners.clone(), doc.text_boxes.clone())
            });
            let [(a, owners, texts), (b, other_owners, other_texts)] = drawn;
            assert!(a.items() == b.items() && a.boxes() == b.boxes() && owners == other_owners && texts == other_texts);
            assert!(a.nets == b.nets && a.classes == b.classes && a.pieces == b.pieces);
        };
        compare(&mut doc);
        let ids: Vec<u64> = doc.index.iter().map(|(id, _)| id).filter(|&id| doc.uuid_of(id)).collect();
        doc.apply("", &Edit::Move { ids, delta: [3., -2.] }).unwrap();
        compare(&mut doc);
    }
    impl Doc {
        fn uuid_of(&self, id: u64) -> bool {
            self.get(id).is_ok_and(|t| (t.uuid_hi, t.uuid_lo) != (0, 0))
        }
    }
}
