//! Pictures of a large drawing that stay on the GPU, so that a frame in which only the camera moved is a few quads and not
//! millions of vertices. This decides which pictures there are and where they go. Who has a window draws them.
//!
//! A level is a plane of square cells of `INNER` texels, laid over the units of what is drawn (millimetres of a board). One texel of it is
//! one pixel of the screen at the zoom and the place it was made for; at others it is stretched until the camera rests.
//!
//! - texel of the plane = `level.at.project(unit)`
//! - pixel of the screen = texel * k + o, with `k = view.scale / at.scale` and `o = view.offset - at.offset * k`
//! - texel of a cell's picture = texel of the plane - cell * `INNER` + `PAD`
use super::{Rect, XY, view::Transform};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// Texels along a side of what a picture shows.
pub(super) const INNER: f64 = 512.;
/// More of the same around it, which smoothing and rounding reach into.
pub(super) const PAD: f64 = 2.;
/// The side of a picture.
pub(super) const SIDE: f64 = INNER + 2. * PAD;
pub(super) const BYTES: usize = (SIDE as usize).pow(2) * 4;
/// Pixels of a picture that are painted in the time of one vertex of a path, roughly. On an M5 Pro 3.75 million vertices take 5.4 ms, and
/// to lay a picture over a screen of 6 million pixels some 0.3 ms. It only has to be right within a few times: where the two cost about the
/// same it does not matter which is taken.
const PIXELS: f64 = 32.;
/// How much of what the paths themselves would cost may be spent in a frame on pictures that could wait.
const SHARE: f64 = 0.25;
/// Screens full of pictures that are kept: the one that is shown, and one of another zoom or place to show until there is a better one.
const SCREENS: usize = 2;
/// Bytes that the pictures of one drawing take at most. A whole 6K screen takes 120 MB, or twice that while it is zoomed. (The renderer
/// keeps up to 512 MB of vertices.)
const MOST: usize = 256 << 20;
/// How long the camera has to stand still before pictures are made for just where it is: longer than between two events of one gesture.
const REST: Duration = Duration::from_millis(100);
/// How much a level may be stretched before one is made that fits better: half an octave, and a little so that neighbours overlap.
const FIT: std::ops::RangeInclusive<f64> = 0.7..=1.43;
/// The same of one that is only shown until there is a better one. At 1/4 an edge rounded by half a pixel is just within `PAD`.
const MAKESHIFT: std::ops::RangeInclusive<f64> = 0.25..=16.;
pub(super) const EVERYWHERE: Rect = [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY];

/// Whether a frame by pictures costs less than one by the paths themselves, which have this many vertices `in_sight`: to lay them over so many
/// `pixels` and to make those that nothing can be shown for, all in vertices. This is all that decides between the two, for whatever is drawn.
fn pays(in_sight: f64, pixels: f64, making: f64) -> bool {
    pixels / PIXELS + making < in_sight
}
/// What it takes to make a picture of this many vertices, in vertices.
fn making(vertices: usize) -> f64 {
    vertices as f64 + SIDE * SIDE / PIXELS
}

#[derive(Debug)]
struct Tile<H> {
    /// None where nothing is drawn.
    handle: Option<H>,
    /// What of the plane it shows rightly: all of its cell but for what its paths were clipped to.
    good: Rect,
    used: u64,
}
#[derive(Debug)]
struct Level<H> {
    kind: u64,
    at: Transform,
    /// The scale that its paths were made for, which decides how thin their lines are.
    detail: f64,
    tiles: HashMap<(i32, i32), Tile<H>>,
    used: u64,
}

/// What is to be shown.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ask {
    /// Names what is drawn. Pictures of another name have nothing to do with it but the memory they share.
    pub kind: u64,
    /// From units to where the paths have them.
    pub paths: Transform,
    /// From units to pixels of the screen.
    pub view: Transform,
    /// Left, top, right and bottom of what is seen, in pixels.
    pub frame: Rect,
    /// What the paths are clipped to, as they have it.
    pub clip: Rect,
    /// Whether to make better pictures than there are. What is missing altogether is always made.
    pub refine: bool,
}
/// A part of a picture and where it goes: left, top, right and bottom, in whole pixels and in parts of the picture.
#[derive(Clone, Copy, Debug)]
pub(super) struct Quad<H> {
    pub tile: H,
    pub to: Rect,
    pub uv: Rect,
}
#[derive(Debug)]
pub(super) struct Shown<H> {
    /// None when the paths themselves are to be painted.
    pub quads: Option<Vec<Quad<H>>>,
    /// Pictures made.
    pub built: usize,
    /// Whether another frame would show it better.
    pub again: bool,
}

/// What is known of a kind from when it was last shown.
#[derive(Clone, Copy, Debug)]
struct Seen {
    view: Transform,
    since: Instant,
    /// The frame it was last in, and how many pictures a screen full of it takes.
    clock: u64,
    screen: usize,
    /// It has changed after that.
    fresh: bool,
}
/// The pictures of one window for a drawing, or for several that belong together. Those used longest ago go first, and never one that is
/// used in this frame.
#[derive(Debug)]
pub(super) struct Raster<H> {
    window: Option<gpui::WindowId>,
    levels: Vec<Level<H>>,
    clock: u64,
    seen: HashMap<u64, Seen>,
    /// How many are kept, from how large the screen is. A frame that needs more has them for as long as it does.
    most: usize,
}
impl<H> Default for Raster<H> {
    fn default() -> Self {
        Self { window: None, levels: vec![], clock: 0, seen: HashMap::new(), most: 0 }
    }
}

fn meet(a: Rect, b: Rect) -> Rect {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}
fn is_empty(a: Rect) -> bool {
    !(a[0] < a[2] && a[1] < a[3])
}
/// Whether `a` holds `b`, but for a hundredth.
fn holds(a: Rect, b: Rect) -> bool {
    a[0] <= b[0] + 0.01 && a[1] <= b[1] + 0.01 && a[2] >= b[2] - 0.01 && a[3] >= b[3] - 0.01
}
/// A box that `from` puts there, where `to` puts it.
pub(super) fn through(from: Transform, to: Transform, [l, u, r, d]: Rect) -> Rect {
    let (a, b) = (to.project(from.inverse([l, u])), to.project(from.inverse([r, d])));
    [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])]
}
fn cell_box((x, y): (i32, i32)) -> Rect {
    [f64::from(x) * INNER, f64::from(y) * INNER, f64::from(x + 1) * INNER, f64::from(y + 1) * INNER]
}
/// The cells that this reaches into by more than a rounding error.
fn cells([l, u, r, d]: Rect) -> impl Iterator<Item = (i32, i32)> {
    let low = |v: f64| ((v + 0.005) / INNER).floor() as i32;
    let high = |v: f64| ((v - 0.005) / INNER).ceil() as i32;
    (low(u)..high(d)).flat_map(move |y| (low(l)..high(r)).map(move |x| (x, y)))
}

/// From the texels of a plane to the pixels of the screen.
#[derive(Clone, Copy, Debug)]
struct Put {
    k: f64,
    o: XY,
}
impl Put {
    fn new(at: Transform, view: Transform) -> Self {
        let k = view.scale / at.scale;
        Self { k, o: std::array::from_fn(|i| view.offset[i] - at.offset[i] * k) }
    }
    fn to(self, r: Rect) -> Rect {
        std::array::from_fn(|i| r[i] * self.k + self.o[i % 2])
    }
    fn back(self, r: Rect) -> Rect {
        std::array::from_fn(|i| (r[i] - self.o[i % 2]) / self.k)
    }
    /// Where a cell goes, in whole pixels. Cells side by side share their edge, so there is neither a gap nor an overlap.
    fn pixels(self, cell: (i32, i32)) -> Rect {
        self.to(cell_box(cell)).map(f64::round)
    }
    /// The part of the cell's picture that belongs on these pixels: just that, however the edges were rounded.
    fn uv(self, cell: (i32, i32), to: Rect) -> Rect {
        let [l, u, ..] = cell_box(cell);
        let at = self.back(to);
        std::array::from_fn(|i| (at[i] - [l, u][i % 2] + PAD) / SIDE)
    }
}

impl<H> Level<H> {
    /// Whether it has all of `part` of its plane.
    fn covers(&self, part: Rect) -> bool {
        cells(part).all(|cell| self.tiles.get(&cell).is_some_and(|t| holds(t.good, meet(part, cell_box(cell)))))
    }
    /// Whether its texels are the pixels of `view`.
    fn fits(&self, view: Transform) -> bool {
        (self.at.scale / view.scale - 1.).abs() < 1e-9 && (0..2).all(|i| {
            let off = view.offset[i] - self.at.offset[i];
            // (a sixteenth of a pixel is not seen)
            (off - off.round()).abs() < 1. / 16.
        })
    }
}

impl<H: Clone> Raster<H> {
    /// Once a frame. What is shown from here on until the next time stays. A picture is of one window, so in another there is none.
    pub fn begin(&mut self, window: Option<gpui::WindowId>) {
        if self.window != window {
            self.changed(&[EVERYWHERE], EVERYWHERE);
            self.window = window;
        }
        self.clock += 1;
        self.levels.retain(|l| !l.tiles.is_empty());
        let (clock, levels) = (self.clock, &self.levels);
        self.seen.retain(|kind, s| s.clock + 1 >= clock || levels.iter().any(|l| l.kind == *kind));
    }
    fn textures(&self) -> usize {
        self.levels.iter().flat_map(|l| l.tiles.values()).filter(|t| t.handle.is_some()).count()
    }
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.textures() * BYTES
    }
    /// All that was drawn is now this much further back, in units.
    pub fn follow(&mut self, back: XY) {
        for level in &mut self.levels {
            level.at = level.at.moved(back);
        }
        for seen in self.seen.values_mut() {
            seen.view = seen.view.moved(back);
        }
    }
    /// What is drawn is another in these `regions`, whatever was done to it: there is no picture of them any more. Nor is there of what is
    /// not within `known`, where nobody looked. Both are in units.
    pub fn changed(&mut self, regions: &[Rect], known: Rect) {
        for seen in self.seen.values_mut() {
            seen.fresh = true;
        }
        let units = Transform { scale: 1., offset: [0.; 2], flipped: false };
        let reach = |[l, u, r, d]: Rect| [l - PAD - 1., u - PAD - 1., r + PAD + 1., d + PAD + 1.];
        for level in &mut self.levels {
            let known = through(units, level.at, known);
            level.tiles.retain(|cell, _| holds(known, reach(cell_box(*cell))));
            for region in regions {
                let region = reach(through(units, level.at, *region));
                // Most changes are smaller than a cell, and some are larger than all there are.
                let count = ((region[2] - region[0]) / INNER + 2.) * ((region[3] - region[1]) / INNER + 2.);
                if count < level.tiles.len() as f64 {
                    for cell in cells(region) {
                        level.tiles.remove(&cell);
                    }
                } else {
                    level.tiles.retain(|cell, _| is_empty(meet(cell_box(*cell), region)));
                }
            }
        }
        self.levels.retain(|l| !l.tiles.is_empty());
    }
    /// Makes room for `new` pictures by dropping those used longest ago, but none that this frame uses. False when those and the new ones
    /// are more than there may ever be.
    fn room(&mut self, new: usize) -> bool {
        let clock = self.clock;
        let in_use = self.levels.iter().flat_map(|l| l.tiles.values()).filter(|t| t.used == clock && t.handle.is_some()).count();
        if in_use + new > MOST / BYTES {
            return false;
        }
        for _ in self.most..self.textures() + new {
            let oldest = self.levels.iter().enumerate()
                .flat_map(|(i, l)| l.tiles.iter().map(move |(cell, t)| (t, i, *cell)))
                .filter(|(t, ..)| t.handle.is_some() && t.used != clock)
                .min_by_key(|(t, i, cell)| (t.used, *i, *cell))
                .map(|(_, i, cell)| (i, cell));
            let Some((i, cell)) = oldest else { break };
            self.levels[i].tiles.remove(&cell);
        }
        true
    }

    /// What to paint for `paths`, each given by the box around it as it has it and how many vertices it has. `make` draws a picture of those
    /// with these places: a vertex `v` of them goes on the texel `v * scale + offset`.
    ///
    /// A frame takes the cheaper of the two ways, and beyond that makes a few pictures for the frames to come. So none costs more than the
    /// paths do and a picture or two, however much there is to make: what is new is painted itself until its pictures are all there.
    pub fn show(&mut self, ask: &Ask, boxes: &[(Rect, usize)], now: Instant, make: &mut dyn FnMut(&[usize], f64, XY) -> Option<H>) -> Shown<H> {
        let Ask { kind, paths, view, .. } = *ask;
        let itself = |again: bool| Shown { quads: None, built: 0, again };
        if paths.flipped != view.flipped {
            return itself(false);
        }
        let clock = self.clock;
        let last = self.seen.get(&kind).copied().filter(|s| s.clock + 1 >= clock);
        let fresh = last.is_none_or(|s| s.fresh);
        // The first time it has not moved, as far as anybody can tell.
        let since = last.map_or(now.checked_sub(REST).unwrap_or(now), |s| if s.view == view { s.since } else { now });
        // As many as the screen takes, and some around it for the next pan.
        let [wide, high] = [0, 1].map(|i| ((ask.frame[i + 2] - ask.frame[i]) / INNER).ceil().max(0.) as usize + 1);
        let screen = SCREENS * wide * high + 2 * (wide + high);
        self.seen.insert(kind, Seen { view, since, clock, screen, fresh: false });
        self.most = self.seen.values().filter(|s| s.clock + 1 >= clock).map(|s| s.screen).sum::<usize>().min(MOST / BYTES);
        // What the last frame had is not marked as this one's yet, so this is only done when the screen got smaller.
        if last.is_some_and(|l| l.screen > screen) {
            self.room(0);
        }
        let frame = through(view, paths, ask.frame);
        let Some((content, in_sight)) = boxes.iter().filter(|(b, _)| !is_empty(meet(*b, frame))).fold(None, |all: Option<(Rect, usize)>, b| {
            Some(all.map_or(*b, |a| (super::union(a.0, b.0), a.1 + b.1)))
        }) else { return Shown { quads: Some(vec![]), built: 0, again: false } };
        let need = meet(ask.frame, through(paths, view, meet(content, ask.clip)));
        if is_empty(need) {
            return Shown { quads: Some(vec![]), built: 0, again: false };
        }
        let (in_sight, pixels) = (in_sight as f64, (need[2] - need[0]) * (need[3] - need[1]));
        if !pays(in_sight, pixels, 0.) {
            return itself(false);
        }
        // Which level to go by.
        let rests = now.saturating_duration_since(since) >= REST;
        let alike = |l: &Level<H>| l.kind == kind && l.at.flipped == view.flipped && !l.tiles.is_empty();
        let nearest = |levels: &[Level<H>], of: &dyn Fn(usize, &Level<H>, f64) -> bool| {
            let far = |l: &Level<H>| (view.scale / l.at.scale).ln().abs();
            levels.iter().enumerate()
                .filter(|(i, l)| alike(l) && of(*i, l, view.scale / l.at.scale))
                .min_by(|(_, a), (_, b)| far(a).total_cmp(&far(b)).then(b.used.cmp(&a.used)))
                .map(|(i, _)| i)
        };
        let any = self.levels.iter().any(alike);
        let want = nearest(&self.levels, &|_, l, _| l.detail == paths.scale && l.fits(view))
            .or_else(|| if rests && ask.refine { None } else { nearest(&self.levels, &|_, l, k| l.detail == paths.scale && FIT.contains(&k)) })
            .unwrap_or_else(|| {
                let at = if any && !(rests && ask.refine) {
                    // On the way to another zoom: one that serves all zooms around it.
                    Transform { scale: view.scale.log2().round().exp2(), offset: [0.; 2], ..view }
                } else {
                    Transform { offset: view.offset.map(|v| v - v.floor()), ..view }
                };
                self.levels.push(Level { kind, at, detail: paths.scale, tiles: HashMap::new(), used: clock });
                self.levels.len() - 1
            });
        self.levels[want].used = clock;
        let at = self.levels[want].at;
        let put = Put::new(at, view);
        let plane = put.back(need);
        if (need[2] - need[0]) * (need[3] - need[1]) / (INNER * put.k).powi(2) > (MOST / BYTES) as f64 {
            return itself(false);
        }
        let seen: Vec<(i32, i32)> = cells(plane).collect();
        // The paths that a cell's picture has.
        let scale = at.scale / paths.scale;
        let offset: XY = std::array::from_fn(|i| at.offset[i] - paths.offset[i] * scale);
        let on_plane = Put { k: scale, o: offset };
        let clip = on_plane.to(ask.clip);
        let within = |cell: (i32, i32)| -> Vec<usize> {
            let [l, u, r, d] = cell_box(cell);
            let [l, u, r, d] = on_plane.back([l - PAD, u - PAD, r + PAD, d + PAD]);
            boxes.iter().enumerate().filter(|(_, (b, _))| b[0] <= r && b[2] >= l && b[1] <= d && b[3] >= u).map(|(i, _)| i).collect()
        };
        // What is missing, each with the level to show meanwhile.
        let mut missing: Vec<((i32, i32), Option<usize>)> = vec![];
        for &cell in &seen {
            let part = meet(plane, cell_box(cell));
            if let Some(tile) = self.levels[want].tiles.get_mut(&cell).filter(|t| holds(t.good, part)) {
                tile.used = clock;
                continue;
            }
            if within(cell).is_empty() {
                self.levels[want].tiles.insert(cell, Tile { handle: None, good: meet(clip, cell_box(cell)), used: clock });
                continue;
            }
            let on_screen = put.to(part);
            let other = nearest(&self.levels, &|i, l, k| i != want && MAKESHIFT.contains(&k) && l.covers(Put::new(l.at, view).back(on_screen)));
            missing.push((cell, other));
        }
        // Those that nothing can be shown for first, and then from the middle outwards.
        let middle = [(plane[0] + plane[2]) * 0.5, (plane[1] + plane[3]) * 0.5];
        let off = |cell| { let [l, u, r, d] = cell_box(cell); ((l + r) * 0.5 - middle[0]).hypot((u + d) * 0.5 - middle[1]) };
        missing.sort_by(|a, b| a.1.is_some().cmp(&b.1.is_some()).then(off(a.0).total_cmp(&off(b.0))));
        let must = missing.iter().filter(|m| m.1.is_none()).count();
        let costs: Vec<f64> = missing.iter().map(|(cell, _)| making(within(*cell).iter().map(|&i| boxes[i].1).sum())).collect();
        // How many can be made when that many must be. What is fresh may not be there in the next frame, so nothing is made ahead of it.
        let affords = |must: usize| {
            let (mut count, mut spent) = (must, costs[..must].iter().sum::<f64>());
            // One at least, or it would never end.
            while ask.refine && !fresh && count < missing.len() && (spent == 0. || spent + costs[count] <= in_sight * SHARE) {
                spent += costs[count];
                count += 1;
            }
            count
        };
        let mut by_pictures = pays(in_sight, pixels, costs[..must].iter().sum());
        let mut count = affords(if by_pictures { must } else { 0 });
        if by_pictures {
            self.keep(&missing[count..], want, put, plane, view);
            if !self.room(count) {
                // What is shown meanwhile is in the way.
                for (i, level) in self.levels.iter_mut().enumerate() {
                    if level.kind == kind && i != want {
                        level.tiles.values_mut().for_each(|t| t.used = t.used.min(clock - 1));
                    }
                }
                (by_pictures, count) = (false, affords(0));
            }
        }
        // (and not the first of many that there is no room for)
        if !by_pictures && !self.room(if ask.refine { missing.len() } else { 0 }) {
            return itself(false);
        }
        for &(cell, _) in &missing[..count] {
            let [l, u, ..] = cell_box(cell);
            let Some(handle) = make(&within(cell), scale, [offset[0] - l + PAD, offset[1] - u + PAD]) else { return itself(false) };
            self.levels[want].tiles.insert(cell, Tile { handle: Some(handle), good: meet(clip, cell_box(cell)), used: clock });
        }
        let again = ask.refine && (count < missing.len() || !self.levels[want].fits(view));
        if !by_pictures && count < missing.len() {
            return Shown { quads: None, built: count, again };
        }
        let mut quads = vec![];
        let mut add = |level: &Level<H>, put: Put, cell: (i32, i32), to: Rect| {
            if let Some(tile) = level.tiles.get(&cell).and_then(|t| t.handle.clone()).filter(|_| !is_empty(to)) {
                quads.push(Quad { tile, to, uv: put.uv(cell, to) });
            }
        };
        let waiting: HashMap<(i32, i32), usize> = missing[count..].iter().filter_map(|(cell, other)| Some((*cell, (*other)?))).collect();
        for &cell in &seen {
            let to = put.pixels(cell);
            let Some(&other) = waiting.get(&cell) else {
                add(&self.levels[want], put, cell, to);
                continue;
            };
            let (level, part) = (&self.levels[other], put.to(meet(plane, cell_box(cell))));
            let other = Put::new(level.at, view);
            for under in cells(other.back(part)) {
                add(level, other, under, meet(to, other.pixels(under)));
            }
        }
        self.levels.retain(|l| l.used == clock || l.tiles.values().any(|t| t.handle.is_some()));
        Shown { quads: Some(quads), built: count, again }
    }
    /// Marks what is shown in place of cells that wait.
    fn keep(&mut self, waiting: &[((i32, i32), Option<usize>)], want: usize, put: Put, plane: Rect, view: Transform) {
        for (cell, other) in waiting {
            let Some(other) = other.filter(|o| *o != want) else { continue };
            let level = &mut self.levels[other];
            level.used = self.clock;
            for under in cells(Put::new(level.at, view).back(put.to(meet(plane, cell_box(*cell))))) {
                if let Some(tile) = level.tiles.get_mut(&under) {
                    tile.used = self.clock;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen, and what it was asked to draw: a picture is its place in that list.
    struct Bench {
        raster: Raster<usize>,
        made: Vec<(Vec<usize>, f64, XY)>,
        now: Instant,
        ask: Ask,
        boxes: Vec<(Rect, usize)>,
        /// Pictures made in the last frame, and whether another would be better.
        last: (usize, bool),
    }
    const UNITS: Transform = Transform { scale: 1., offset: [0.; 2], flipped: false };
    /// Vertices of each square: many, so that pictures pay unless a test says otherwise.
    const EACH: usize = 20_000;
    impl Bench {
        /// A board of 200 by 120 mm in squares of 10, drawn at 7 to the millimetre, on a screen of 2000 by 1500 pixels.
        fn new(view: Transform) -> Self {
            let paths = Transform { scale: 7., offset: [if view.flipped { 1500. } else { -31. }, 12.5], flipped: view.flipped };
            let boxes = (0..240).map(|i| [f64::from(i % 20) * 10., f64::from(i / 20) * 10.]).map(|[x, y]| through(UNITS, paths, [x, y, x + 10., y + 10.])).map(|b| (b, EACH)).collect();
            let ask = Ask { kind: 0, paths, view, frame: [100., 50., 2100., 1550.], clip: EVERYWHERE, refine: true };
            let mut bench = Self { raster: Raster::default(), made: vec![], now: Instant::now(), ask, boxes, last: (0, false) };
            // What nobody has seen yet is painted itself.
            assert!(bench.show().is_none() && bench.made.is_empty());
            bench.last.1 = true;
            bench
        }
        /// One frame. None when the paths are painted themselves.
        fn show(&mut self) -> Option<Vec<Quad<usize>>> {
            self.raster.begin(None);
            self.now += Duration::from_millis(8);
            let before = self.made.len();
            let made = &mut self.made;
            let shown = self.raster.show(&self.ask, &self.boxes, self.now, &mut |which, scale, offset| {
                made.push((which.to_vec(), scale, offset));
                Some(made.len() - 1)
            });
            assert_eq!(shown.built, self.made.len() - before);
            self.last = (shown.built, shown.again);
            // However much there is to do, a frame is not much more than one of the paths. (None of these is in two squares of the board only.)
            let most = |v: f64| v * (1. + SHARE);
            let frame = through(self.ask.view, self.ask.paths, self.ask.frame);
            let in_sight: f64 = self.boxes.iter().filter(|b| !is_empty(meet(b.0, frame))).map(|b| b.1 as f64).sum();
            let spent: Vec<f64> = self.made[before..].iter().map(|m| making(m.0.iter().map(|&i| self.boxes[i].1).sum())).collect();
            assert!(spent.len() <= 1 || spent.iter().sum::<f64>() <= most(in_sight), "{spent:?} of {in_sight}");
            let used = self.raster.levels.iter().flat_map(|l| l.tiles.values()).filter(|t| t.used == self.raster.clock && t.handle.is_some()).count();
            assert!(self.raster.textures() <= self.raster.most.max(used) && self.raster.bytes() <= MOST);
            if let Some(quads) = &shown.quads {
                self.check(quads);
            }
            shown.quads
        }
        /// Frames until nothing gets any better: what is shown then, how many that took and how many pictures.
        fn settle(&mut self) -> (Vec<Quad<usize>>, usize, usize) {
            let before = self.made.len();
            for i in 1..400 {
                let quads = self.show();
                if !self.last.1 {
                    return (quads.expect("pictures pay here"), i, self.made.len() - before);
                }
            }
            panic!("it never comes to rest")
        }
        /// Every point of every quad shows what is there, and together they cover what is to be seen, once.
        fn check(&self, quads: &[Quad<usize>]) {
            let Ask { paths, view, frame, clip, .. } = self.ask;
            let all = self.boxes.iter().map(|b| b.0).reduce(super::super::union).unwrap();
            let need = meet(frame, through(paths, view, meet(all, clip)));
            for quad in quads {
                assert!(quad.to.iter().all(|v| v.fract() == 0.) && !is_empty(quad.to));
                assert!(quad.uv.iter().all(|v| (0. ..=1.).contains(v)), "{quad:?} reaches past its picture");
                let (_, scale, offset) = &self.made[quad.tile];
                for (x, y) in [(0., 0.), (1., 0.), (0., 1.), (1., 1.), (0.3, 0.8)] {
                    let between = |a: f64, b: f64, v: f64| a + (b - a) * v;
                    let texel = [between(quad.uv[0], quad.uv[2], x) * SIDE, between(quad.uv[1], quad.uv[3], y) * SIDE];
                    let vertex = std::array::from_fn(|i| (texel[i] - offset[i]) / scale);
                    let want = [between(quad.to[0], quad.to[2], x), between(quad.to[1], quad.to[3], y)];
                    let got = view.project(paths.inverse(vertex));
                    assert!((0..2).all(|i| (got[i] - want[i]).abs() < 1e-6), "{quad:?}: {got:?} {want:?}");
                }
            }
            let inside = |p: XY| quads.iter().filter(|q| q.to[0] <= p[0] && p[0] < q.to[2] && q.to[1] <= p[1] && p[1] < q.to[3]).count();
            // The middles of pixels all over, and those along every edge.
            let mut lines: [Vec<f64>; 2] = std::array::from_fn(|i| (0..60).map(|k| (need[i] + (need[i + 2] - need[i]) * f64::from(k) / 60.).floor() + 0.5).collect());
            for q in quads.iter().step_by(quads.len() / 30 + 1) {
                for i in 0..4 {
                    lines[i % 2].extend([q.to[i] - 0.5, q.to[i] + 0.5]);
                }
            }
            for &x in &lines[0] {
                for &y in lines[1].iter().filter(|_| x > need[0] + 1. && x < need[2] - 1.) {
                    if y > need[1] + 1. && y < need[3] - 1. {
                        assert_eq!(inside([x, y]), 1, "at {x} {y}");
                    }
                }
            }
        }
        fn sharp(&self, quads: &[Quad<usize>]) -> bool {
            quads.iter().all(|q| (0..4).all(|i| {
                let texel = q.uv[i] * SIDE;
                (texel - texel.round()).abs() < 0.07 && ((q.uv[i % 2 + 2] - q.uv[i % 2]) * SIDE - (q.to[i % 2 + 2] - q.to[i % 2])).abs() < 1e-6
            }))
        }
    }
    fn views() -> Vec<Transform> {
        let mut out = vec![];
        for flipped in [false, true] {
            // Of the same board on a plain screen and on one with twice the pixels, also moved on by what the document does not know yet.
            for pixels in [1., 2.] {
                for shift in [[0.; 2], [12.7, -3.3]] {
                    let t = Transform { scale: 4.37, offset: [if flipped { 950.25 } else { 61.25 }, 40.625], flipped }.moved(shift);
                    out.push(Transform { scale: t.scale * pixels, offset: t.offset.map(|v| v * pixels), flipped });
                }
            }
        }
        out
    }

    #[test]
    fn a_picture_shows_what_is_there_pixel_for_pixel() {
        for view in views() {
            let mut bench = Bench::new(view);
            let (first, _, built) = bench.settle();
            assert!(built > 0 && built == bench.made.len());
            assert!(bench.sharp(&first), "{view:?}");
            // Each has only the paths that reach into it, and the border is part of it.
            for (which, scale, offset) in &bench.made {
                let reach: Rect = std::array::from_fn(|i| ([0., SIDE][i / 2] - offset[i % 2]) / scale);
                let want: Vec<usize> = (0..bench.boxes.len()).filter(|&i| !is_empty(meet(bench.boxes[i].0, reach))).collect();
                assert!(want.iter().all(|i| which.contains(i)) && which.len() < bench.boxes.len());
            }
            let next = bench.show().unwrap();
            assert!(bench.last == (0, false) && next.len() == first.len());
            // Further on by whole pixels it is as sharp, and only what comes into sight is made.
            bench.ask.view.offset[0] -= 300.;
            let moved = bench.show().unwrap();
            assert!(bench.last.0 <= 4 && !bench.last.1 && bench.sharp(&moved));
        }
    }
    #[test]
    fn the_border_is_outside_of_what_is_shown() {
        let put = Put { k: 1., o: [7., -5.] };
        let uv = put.uv((3, -2), put.pixels((3, -2)));
        assert_eq!(uv, [2. / 516., 2. / 516., 514. / 516., 514. / 516.]);
        // Smoothing reads half a texel further, and edges are rounded by half a pixel: always within the border.
        for k in [0.25, 0.7, 0.913, 1.37, 3.3] {
            for o in [0.1, 0.49, 0.77] {
                let put = Put { k, o: [o, -o] };
                let (here, next) = (put.pixels((0, 0)), put.pixels((1, 0)));
                assert_eq!(here[2], next[0]);
                let uv = put.uv((0, 0), here).map(|v| v * SIDE);
                assert!(uv[0] >= 0. && uv[2] <= SIDE && (k < 0.5 || uv[0] >= 0.5 && uv[2] <= SIDE - 0.5), "{k} {uv:?}");
            }
        }
    }
    #[test]
    fn a_move_by_part_of_a_pixel_is_made_sharp_once_it_rests() {
        let mut bench = Bench::new(views()[0]);
        bench.settle();
        bench.ask.view.offset[0] += 0.4;
        let moved = bench.show().unwrap();
        assert!(bench.last == (0, true) && !bench.sharp(&moved));
        let (at_rest, frames, _) = bench.settle();
        assert!(bench.sharp(&at_rest) && frames > 10);
    }
    #[test]
    fn a_zoom_makes_few_pictures_in_a_frame_and_ends_sharp() {
        for view in views() {
            let mut bench = Bench::new(view);
            bench.settle();
            let (middle, mut by_paths) = ([500., 400.], 0);
            for step in 0..60 {
                let z = if step < 30 { 1.05 } else { 1. / 1.04 };
                let v = &mut bench.ask.view;
                v.scale *= z;
                v.offset = std::array::from_fn(|i| middle[i] + (v.offset[i] - middle[i]) * z);
                by_paths += usize::from(bench.show().is_none());
                assert!(bench.last.1);
            }
            // (on the way out more comes into sight than there is time for)
            assert!(by_paths < 20, "{by_paths} frames of 60");
            let (at_rest, ..) = bench.settle();
            assert!(bench.sharp(&at_rest));
            bench.show();
            assert_eq!(bench.last, (0, false));
        }
    }
    #[test]
    fn a_window_of_any_size_keeps_what_it_shows() {
        // A small one, a laptop's, 6K, and a wall of them.
        for (frame, whole) in [([640., 400.], true), ([3024., 1900.], true), ([6016., 3384.], true), ([40_000., 20_000.], false)] {
            let mut bench = Bench::new(Transform { scale: frame[0] / 180., offset: [-20.; 2], flipped: false });
            bench.ask.frame = [0., 0., frame[0], frame[1]];
            bench.boxes.iter_mut().for_each(|b| b.1 *= 10);
            let screen = ((frame[0] / INNER + 1.) * (frame[1] / INNER + 1.)) as usize;
            if !whole {
                // More than may be kept is in sight: it is painted itself, time and again, and leaves nothing behind.
                for _ in 0..5 {
                    assert!(bench.show().is_none() && bench.last == (0, false));
                    assert!(bench.raster.textures() == 0 && bench.raster.levels.len() <= 1);
                }
                continue;
            }
            bench.settle();
            bench.show();
            assert!(bench.last == (0, false) && bench.raster.textures() > screen / 3, "what is shown stays");
            let mut random = 7u64;
            for step in 0..200 {
                random = random.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let pick = |from: u32, to: f64| (random >> from & 0xffff) as f64 / 65536. * to;
                if step % 20 == 0 {
                    bench.ask.view.scale = frame[0] / (100. + pick(8, 150.));
                }
                if step % 30 < 15 {
                    bench.ask.view.offset = [pick(20, frame[0]) - frame[0] * 0.5, pick(40, frame[1]) - frame[1] * 0.5];
                }
                // (`show` looks at the memory, and at what is seen)
                bench.show();
            }
            assert!(bench.raster.textures() <= 5 * screen + 30, "{} for {screen}", bench.raster.textures());
            // Smaller, it gives back what it has no use for.
            bench.ask.frame = [0., 0., 300., 300.];
            bench.show();
            assert!(bench.raster.textures() <= 2 * 4 + 8);
        }
    }
    #[test]
    fn the_pictures_used_longest_ago_go_first() {
        let mut bench = Bench::new(Transform { scale: 120., offset: [0.; 2], flipped: false });
        bench.ask.frame = [0., 0., 512., 512.];
        bench.boxes.iter_mut().for_each(|b| b.1 *= 10);
        let mut look = |cell: f64| {
            bench.ask.view.offset[0] = -cell * 512.;
            bench.settle().2
        };
        // Two screens of four and eight more around them: sixteen.
        for cell in 0..16 {
            assert_eq!(look(f64::from(cell)), 1);
        }
        assert_eq!([0., 16., 0., 2., 1.].map(&mut look), [0, 1, 0, 0, 1]);
    }
    #[test]
    fn the_cost_alone_decides() {
        // By what is in sight of it, and by how much of the screen it takes.
        let all = 1920. * 1080.;
        assert!(pays(all / PIXELS + 1., all, 0.) && !pays(all / PIXELS - 1., all, 0.) && !pays(all / PIXELS + 1., all, 2.));
        for (each, pictures) in [(20, false), (200, false), (2000, true), (20_000, true)] {
            let mut bench = Bench::new(views()[2]);
            bench.boxes.iter_mut().for_each(|b| b.1 = each);
            (0..100).for_each(|_| _ = bench.show());
            assert_eq!((bench.show().is_some(), bench.last), (pictures, (0, false)), "{each} vertices in each square");
            // Near enough that little of it is in sight it is not worth a picture, however large all of it is.
            bench.boxes.iter_mut().for_each(|b| b.1 = 2000);
            bench.ask.view.scale = 1200.;
            bench.ask.view.offset = [-1200. * 103., -1200. * 53.];
            assert!(bench.show().is_none());
        }
        // A large change of what is there is painted itself until it is made, a small one is made at once.
        let mut bench = Bench::new(views()[2]);
        let all = bench.settle().2;
        bench.raster.changed(&[EVERYWHERE], EVERYWHERE);
        assert!(bench.show().is_none() && bench.last == (0, true));
        assert!(bench.show().is_none() && bench.last.0 > 0);
        assert!(bench.settle().2 < all);
        bench.raster.changed(&[[100., 50., 101., 51.]], EVERYWHERE);
        assert!(bench.show().is_some() && bench.last.0 > 0 && !bench.last.1);
    }
    #[test]
    fn paths_all_over_the_board_cost_no_frame_much_more() {
        // Nothing tells what is in one part of them from what is in another, so each picture takes all of them.
        let mut bench = Bench::new(views()[2]);
        let all = bench.boxes.iter().map(|b| b.0).reduce(super::super::union).unwrap();
        bench.boxes = vec![(all, 300_000); 5];
        // (`show` looks at the cost: one picture in a frame)
        let (_, frames, built) = bench.settle();
        assert!(built > 8 && frames >= built);
    }
    #[test]
    fn only_pictures_of_what_changed_are_made_again() {
        for view in views() {
            let mut bench = Bench::new(view);
            let first = bench.settle().2;
            // One square, in millimetres, in the middle of what is seen.
            let at = view.inverse([700., 400.]);
            bench.raster.changed(&[[at[0], at[1], at[0] + 1., at[1] + 1.]], EVERYWHERE);
            let built = bench.settle().2;
            assert!((1..=4).contains(&built) && built < first, "{built} of {first}");
            bench.raster.changed(&[[900., 900., 901., 901.]], EVERYWHERE);
            assert_eq!(bench.settle().2, 0);
            // Nobody knows what is below the first row of pictures.
            bench.raster.changed(&[], [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, view.inverse([0., view.offset[1] + INNER + 2. * PAD + 2.])[1]]);
            let built = bench.settle().2;
            assert!(built > 0 && built < first);
        }
    }
    #[test]
    fn all_of_it_moves_without_a_new_picture() {
        for view in views() {
            let mut bench = Bench::new(view);
            bench.settle();
            // Shown further on.
            let by = [3.21, -1.7];
            bench.ask.view = view.moved(by);
            let (rest, ..) = bench.settle();
            let count = bench.made.len();
            // The document has it: everything is there now, and seen from where it was.
            bench.raster.follow([-by[0], -by[1]]);
            bench.ask.view = bench.ask.view.moved([-by[0], -by[1]]);
            bench.ask.paths = bench.ask.paths.moved([-by[0], -by[1]]);
            let landed = bench.show().unwrap();
            assert_eq!(bench.made.len(), count);
            assert!(landed.iter().zip(&rest).all(|(a, b)| a.tile == b.tile && a.to == b.to));
        }
    }
    #[test]
    fn what_was_cut_off_is_made_again_when_it_comes_into_sight() {
        let mut bench = Bench::new(views()[0]);
        let paths = bench.ask.paths;
        let on_paths = |r: Rect| through(UNITS, paths, r);
        bench.ask.clip = on_paths([0., 0., 100., 120.]);
        bench.settle();
        bench.ask.clip = on_paths([0., 0., 150., 120.]);
        assert!(bench.settle().2 > 0);
        assert_eq!(bench.settle().2, 0);
    }
    #[test]
    fn kinds_do_not_show_each_other() {
        let mut bench = Bench::new(views()[0]);
        let first = bench.settle().2;
        bench.ask.kind = 1;
        assert_eq!(bench.settle().2, first);
        bench.ask.kind = 0;
        bench.show();
        assert_eq!(bench.settle().2, 0);
    }
}
