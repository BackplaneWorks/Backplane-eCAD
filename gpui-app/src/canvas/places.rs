//! Where the shapes of each item are in a scene, so that a click or a box looks at those of the few items it is over
//! and not at every shape of a large board.
use super::{Item, Rect, union};
use std::{ops::Range, sync::Arc};

/// The box around all shapes of one item, shown or not, and which of `Places::runs` they are in.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    id: u64,
    around: Rect,
    runs: Range<u32>,
}

/// Made once for a list of shapes, when it is first asked for.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Places {
    /// By number.
    entries: Vec<Entry>,
    /// Shapes of one item that follow each other. Those of an item are in the order they are drawn in.
    runs: Arc<[Range<u32>]>,
    /// Shapes on one layer that follow each other, in the order they are drawn in. A board has few of these.
    layers: Arc<[(i32, Range<u32>)]>,
}

impl Places {
    pub fn new(items: &[Item], boxes: &[Rect]) -> Self {
        let mut found: Vec<(u64, Range<u32>)> = Vec::new();
        let mut layers: Vec<(i32, Range<u32>)> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let i = i as u32;
            match found.last_mut() {
                Some((id, run)) if *id == item.id => run.end = i + 1,
                _ => found.push((item.id, i..i + 1)),
            }
            match layers.last_mut() {
                Some((layer, run)) if *layer == item.layer => run.end = i + 1,
                _ => layers.push((item.layer, i..i + 1)),
            }
        }
        found.sort_unstable_by_key(|(id, run)| (*id, run.start));
        let mut entries: Vec<Entry> = Vec::new();
        let mut runs = Vec::with_capacity(found.len());
        for (id, run) in found {
            let around = boxes[run.start as usize..run.end as usize].iter().copied().reduce(union).unwrap_or_default();
            runs.push(run);
            let end = runs.len() as u32;
            match entries.last_mut() {
                Some(e) if e.id == id => (e.around, e.runs.end) = (union(e.around, around), end),
                _ => entries.push(Entry { id, around, runs: end - 1..end }),
            }
        }
        Self { entries, runs: runs.into(), layers: layers.into() }
    }
    /// For the same shapes with other boxes, those of `changed`, each still of its item and on its layer.
    pub fn patched(&self, changed: impl Iterator<Item = u64>, boxes: &[Rect]) -> Self {
        let mut next = Self { entries: self.entries.clone(), runs: self.runs.clone(), layers: self.layers.clone() };
        let mut last = None;
        for id in changed {
            if last.replace(id) == Some(id) {
                continue;
            }
            if let Ok(i) = self.entries.binary_search_by_key(&id, |e| e.id) {
                next.entries[i].around = self.of(id).map(|i| boxes[i]).reduce(union).unwrap_or_default();
            }
        }
        next
    }
    fn entry(&self, id: u64) -> Option<&Entry> {
        self.entries.binary_search_by_key(&id, |e| e.id).ok().map(|i| &self.entries[i])
    }
    fn of_entry(&self, entry: &Entry) -> impl Iterator<Item = usize> + use<'_> {
        self.runs[entry.runs.start as usize..entry.runs.end as usize].iter().flat_map(|r| r.start as usize..r.end as usize)
    }
    /// The places of this item's shapes, in order.
    pub fn of(&self, id: u64) -> impl Iterator<Item = usize> + use<'_> {
        self.entry(id).into_iter().flat_map(|e| self.of_entry(e))
    }
    /// All items, by number.
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.entries.iter().map(|e| e.id)
    }
    /// The box around all shapes of this item.
    pub fn around(&self, id: u64) -> Option<Rect> {
        self.entry(id).map(|e| e.around)
    }
    /// The items whose box reaches into `area`, by number, with the places of their shapes. Nothing else can be
    /// inside it or touch it. An item can be among them without a shape there.
    pub fn over(&self, [x, y, r, b]: Rect) -> impl Iterator<Item = (u64, impl Iterator<Item = usize> + use<'_>)> {
        // One pass over these boxes takes less than a tenth of a millisecond for 25 000 items. What is in the cells
        // of a grid would have to be sorted and rid of doubles again.
        self.entries.iter().filter(move |e| e.around[0] <= r && e.around[2] >= x && e.around[1] <= b && e.around[3] >= y).map(|e| (e.id, self.of_entry(e)))
    }
    /// The places of all shapes on these layers, in order.
    pub fn on(&self, layer: impl Fn(i32) -> bool) -> impl Iterator<Item = usize> {
        self.layers.iter().filter(move |l| layer(l.0)).flat_map(|l| l.1.start as usize..l.1.end as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::{super::Shape, *};

    #[test]
    fn places_are_those_that_a_look_at_every_shape_finds() {
        // Numbers in no order, shapes of one item apart from each other, as the passes of a board have them.
        let items: Vec<Item> = (0..4000u64).map(|i| {
            let at = [(i * 37 % 211) as f64, (i * 53 % 197) as f64];
            Item { id: i * 7919 % 613 + 1, layer: (i / 250 % 5) as i32, color: 0, shape: Shape::Circle(at, 0.5, 0.) }
        }).collect();
        let boxes: Vec<Rect> = items.iter().map(Item::bounds).collect();
        let places = Places::new(&items, &boxes);
        for id in 0..620 {
            let want: Vec<usize> = (0..items.len()).filter(|&i| items[i].id == id).collect();
            assert_eq!(places.of(id).collect::<Vec<_>>(), want);
            assert_eq!(places.around(id), want.iter().map(|&i| boxes[i]).reduce(union));
        }
        for area in [[0., 0., 300., 300.], [10., 10., 12., 11.], [-5., -5., -4., -4.], [100., 0., 100., 300.]] {
            let mut want: Vec<u64> = (0..620).filter(|&id| places.around(id).is_some_and(|a| a[0] <= area[2] && a[2] >= area[0] && a[1] <= area[3] && a[3] >= area[1])).collect();
            want.sort_unstable();
            assert_eq!(places.over(area).map(|(id, _)| id).collect::<Vec<_>>(), want);
            assert!(places.over(area).all(|(id, found)| found.eq(places.of(id))));
        }
        let on: Vec<usize> = (0..items.len()).filter(|&i| matches!(items[i].layer, 1 | 3)).collect();
        assert_eq!(places.on(|l| l == 1 || l == 3).collect::<Vec<_>>(), on);
        assert!(Places::new(&[], &[]).over([0.; 4]).next().is_none());
        // Some shapes went elsewhere.
        let mut moved = items.clone();
        for item in moved.iter_mut().filter(|i| i.id % 50 == 3) {
            item.shape = Shape::Circle([500., -20.], 2., 0.);
        }
        let boxes: Vec<Rect> = moved.iter().map(Item::bounds).collect();
        let changed = moved.iter().zip(&items).filter(|(a, b)| a != b).map(|(a, _)| a.id);
        assert_eq!(places.patched(changed, &boxes), Places::new(&moved, &boxes));
    }
}
