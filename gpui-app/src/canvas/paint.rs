use super::{
    Rect, Scene, Viewport, XY,
    raster_tiles::{self, Ask, EVERYWHERE, Raster, through},
    tiles::{self, Tiles},
};
use crate::id_hash::{IdMap, IdSet};
use gpui::{Path, Pixels, Point, Window, point, px, rgba};

// Transform each submitted path once. The mesh stays reusable across theme
// switches, and layer values from the engine never change.
/// The hole of a selected or a lit pad: darker than its copper, and the number still reads on it.
const CHOSEN_HOLE: u32 = 0xb08f2cff;
const LIT_HOLE: u32 = 0x239f97ff;

fn paper_theme_color(color: u32) -> Option<u32> {
    let a = color & 0xff;
    match color >> 8 {
        // Schematic knockouts and board / footprint drill holes.
        0x10161e | 0x0a0e14 => Some(0xfafbfb00 | a),
        c if c == super::PAD_HOLE >> 8 => Some(0x33290c00 | a), // holes under pad numbers
        0x3a3520 => Some(0xfff2c600 | a), // symbol body
        0xff9494 | 0xe05252 => Some(0xa1293000 | a), // symbol outlines and pins
        0x70dbda | 0x4ec9b0 => Some(0x00686600 | a), // pin names
        0xa3bffa | 0x7fb2e5 => Some(0x23589600 | a),
        0xf1f5fa | 0xe5edf4 => Some(0x20354800 | a), // labels and references
        0xffcc80 => Some(0x8d450000 | a),
        0x737378 => Some(0xa8a8a800 | a), // hidden pins and fields
        0xffffff => Some(color), // footprint pad numbers
        0xf2eda1 => Some(0x45330000 | a), // front silk
        0xe8b2a7 => Some(0x66221b00 | a), // back silk
        _ => None,
    }
}

/// Map only recognized dark-theme colours for filled shapes, leaving user-chosen fill colours
/// (such as yellow schematic note boxes) intact with all 256 alpha levels preserved.
fn paper_fill(color: u32) -> u32 {
    paper_theme_color(color).unwrap_or(color)
}

fn paper_ink(color: u32) -> u32 {
    if let Some(mapped) = paper_theme_color(color) {
        return mapped;
    }
    let [r, g, b, a] = color.to_be_bytes();
    // Preserve hue and transparency. Leave already-dark copper intact.
    let luma = (54 * r as u32 + 183 * g as u32 + 19 * b as u32) / 256;
    if luma <= 102 {
        return color;
    }
    let shade = |v: u8| (v as u32 * 102 / luma) as u8;
    u32::from_be_bytes([shade(r), shade(g), shade(b), a])
}

fn paper_layer(color: u32) -> u32 {
    let ink = paper_ink(color);
    // Muted translucent fills overlap on multilayer boards. Leave enough
    // paper visible for the fine traces and silk printed above the pours.
    let alpha = ink & 0xff;
    if alpha < 0x80 {
        (ink & 0xffffff00) | (alpha / 3)
    } else {
        ink
    }
}

fn paper_fill_layer(color: u32) -> u32 {
    let fill = paper_fill(color);
    let alpha = fill & 0xff;
    if alpha < 0x80 {
        (fill & 0xffffff00) | (alpha / 3)
    } else {
        fill
    }
}

fn light_paint_color(color: u32, preserve_fill: bool, light: bool) -> u32 {
    if !light {
        color
    } else if preserve_fill {
        paper_fill_layer(color)
    } else {
        paper_layer(color)
    }
}

fn canvas_paint_color(color: u32, preserve_fill: bool, background: u32, light: bool) -> u32 {
    if !light {
        if matches!(color >> 8, 0x10161e | 0x0a0e14) {
            return (background << 8) | (color & 0xff);
        }
        return color;
    }
    light_paint_color(color, preserve_fill, true)
}

fn screen([x, y]: XY) -> Point<Pixels> {
    point(px(x as f32), px(y as f32))
}

#[derive(Debug)]
enum CaptureSurface {
    Rgb(image::RgbImage),
    Rgba(image::RgbaImage),
}

impl CaptureSurface {
    fn width(&self) -> u32 {
        match self {
            Self::Rgb(img) => img.width(),
            Self::Rgba(img) => img.width(),
        }
    }

    fn height(&self) -> u32 {
        match self {
            Self::Rgb(img) => img.height(),
            Self::Rgba(img) => img.height(),
        }
    }
}

/// How what is selected looks while it is carried, kept beside its vertices: these are drawn in yellow where it is, and in
/// this colour where it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Own {
    /// Opaque. `GHOST` makes it transparent.
    color: u32,
    /// The copper of a pour that has a line around it, which tells enough of it in a bulk.
    is_zone_fill: bool,
}
/// How much of a colour shows of what is carried: the same as the `0xb0` of the shapes that are made on the CPU.
const GHOST: f32 = 0xb0 as f32 / 0xff as f32;

/// Batches consecutive same-colour convex shapes without a Lyon tessellation
/// per wire, glyph or grid dot. Preserve painter order across colour changes.
#[derive(Default, Debug)]
pub(super) struct Batch {
    capture: Option<CaptureSurface>,
    paths: Vec<(Path<Pixels>, u32)>,
    fills: Vec<bool>,
    /// None for what is not carried along.
    owns: Vec<Option<Own>>,
    color: u32,
    fill: bool,
    preserve_fill: bool,
    own: Option<Own>,
    /// That of what is drawn next.
    next_own: Option<Own>,
    path: Option<Path<Pixels>>,
    /// With these, what has one colour is kept apart by where it is: in `open`, and then with its cell in `cells`.
    tiles: Option<Tiles>,
    open: Vec<(u16, Path<Pixels>)>,
    /// Where each cell is in `open`, counted from 1.
    places: Vec<u16>,
    cells: Vec<u16>,
}

fn path_box(path: &Path<Pixels>) -> Rect {
    let b = path.bounds();
    [b.origin.x, b.origin.y, b.origin.x + b.size.width, b.origin.y + b.size.height].map(|v| f64::from(f32::from(v)))
}

/// Vertices from which on a path takes no more: 4 MB.
const FULL: usize = 1 << 18;

impl Batch {
    fn tiled(tiles: Option<Tiles>) -> Self {
        Self { tiles, ..Self::default() }
    }
    fn clear_paths(&mut self) {
        self.paths.clear();
        self.fills.clear();
        self.owns.clear();
        self.cells.clear();
    }
    fn flush(&mut self) {
        for (cell, mut path) in self.open.drain(..).chain(self.path.take().map(|path| (tiles::WIDE, path))) {
            // The box must not cut the soft edge of the outermost shapes.
            path.outset(px(1.));
            self.paths.push((path, self.color));
            self.fills.push(self.fill);
            self.owns.push(self.own);
            self.cells.push(cell);
            if let Some(place) = self.places.get_mut(usize::from(cell)) {
                *place = 0;
            }
        }
    }
    /// Ends what was drawn so far unless something of this colour can go on with it.
    fn go_on(&mut self, color: u32) {
        if color != self.color
            || self.preserve_fill != self.fill
            || self.next_own != self.own
            || self.path.as_ref().is_some_and(|path| path.vertex_count() >= FULL)
        {
            self.flush();
            self.color = color;
            self.fill = self.preserve_fill;
            self.own = self.next_own;
        }
    }
    /// Where the next triangles in this box go. One colour over itself is the same in any order, so those of one cell
    /// can share a path though others were drawn in between.
    fn slot(&mut self, around: impl FnOnce() -> Rect, start: impl FnOnce() -> Path<Pixels>) -> &mut Path<Pixels> {
        let Some(tiles) = &self.tiles else { return self.path.get_or_insert_with(start) };
        let cell = tiles.cell(around());
        if self.places.is_empty() {
            self.places.resize(usize::from(tiles::WIDE) + 1, 0);
        }
        let place = &mut self.places[usize::from(cell)];
        if *place == 0 {
            self.open.push((cell, start()));
            *place = self.open.len() as u16;
        }
        let i = usize::from(*place) - 1;
        &mut self.open[i].1
    }
    /// Adds triangles made elsewhere. Every path costs time in every frame, so those of one colour share theirs.
    fn join(&mut self, path: Path<Pixels>, color: u32) {
        self.go_on(color);
        if self.tiles.is_some() {
            let start = Path::new(path.bounds().origin);
            return self.slot(|| path_box(&path), || start).append(&path);
        }
        match &mut self.path {
            Some(last) => last.append(&path),
            None => self.path = Some(path),
        }
    }
    fn convex(&mut self, color: u32, vertices: &[XY]) {
        if let Some(surface) = self.capture.as_mut() {
            raster_polygon(surface, vertices, color);
            return;
        }
        self.go_on(color);
        let a = screen(vertices[0]);
        let around = || vertices.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]);
        let path = self.slot(around, || Path::new(a));
        let st = point(0., 1.);
        let mut b = screen(vertices[1]);
        for &p in &vertices[2..] {
            let c = screen(p);
            path.push_triangle((a, b, c), (st, st, st));
            b = c;
        }
    }
    pub(super) fn rect(&mut self, color: u32, [x, y, r, b]: Rect) {
        self.convex(color, &[[x, y], [r, y], [r, b], [x, b]]);
    }
    /// A picture has no soft edges, so a thinner stroke would fall between its pixels.
    fn pen(&self, width: f64) -> f64 {
        if self.capture.is_some() { width.max(1.) } else { width }
    }
    pub(super) fn line(&mut self, color: u32, [x, y]: XY, [r, b]: XY, width: f64) {
        let width = self.pen(width);
        let (dx, dy) = (r - x, b - y);
        let len = dx.hypot(dy);
        if len < 1e-8 {
            return;
        }
        let k = 0.5 * width / len;
        let (u, v) = (-dy * k, dx * k);
        self.convex(
            color,
            &[
                [x + u, y + v],
                [x - u, y - v],
                [r - u, b - v],
                [r + u, b + v],
            ],
        );
    }
    fn grid(&mut self, view: &Viewport, [x, y, w, h]: Rect, light: bool, custom: Option<(u32, u32)>) {
        let Some(step) = view.grid_step() else { return };
        // The lattice goes through the grid origin.
        let [ox, oy] = view.transform().project(view.grid_at);
        let first = |a: f64, o: f64| a + (o - a).rem_euclid(step);
        let mut i = first(x, ox);
        let j0 = first(y, oy);
        let (color, line) = match custom {
            Some((dot, ln)) if !light => (dot, ln),
            _ if light => (0xb7c7cdff, 0xe1e9ebff),
            _ => (0x394654ff, 0x202b36ff),
        };
        if view.lines {
            let mut j = j0;
            while j < y + h {
                self.rect(line, [x, j.floor(), x + w, j.floor() + 1.]);
                j += step;
            }
        }
        while i < x + w {
            let a = i.floor();
            if view.lines {
                self.rect(line, [a, y, a + 1., y + h]);
            } else {
                let mut j = j0;
                while j < y + h {
                    let b = j.floor();
                    self.rect(color, [a, b, a + 1.25, b + 1.25]);
                    j += step;
                }
            }
            i += step;
        }
    }
}

const MARGIN: f64 = 112.;
pub(super) const CHUNK: usize = 1024;
/// Smooth GPU-zoom octave band: within `[ZOOM_MIN, ZOOM_MAX]` of the cached mesh's scale,
/// `paint_path_zoomed` scales the GPU-resident `KeptVertices` directly with zero CPU re-tessellation.
const ZOOM_MIN: f64 = 0.55;
const ZOOM_MAX: f64 = 1.85;

#[derive(Debug)]
struct Mesh {
    transform: Transform,
    size: XY,
    margin: f64,
    /// How its shapes are kept apart by where they are, on a large board.
    tiles: Option<Tiles>,
    /// One for each run of the scene. They are kept so that an edit draws only what it changed.
    chunks: Vec<std::sync::Arc<Batch>>,
    /// What is drawn: all of `chunks`, in order. After an edit those of it that hold the same are the same, and so are
    /// their vertices on the GPU.
    blocks: Vec<Block>,
}

/// Chunks that follow each other, with everything of one colour in them in few paths, each in one part of the board.
#[derive(Clone, Debug)]
struct Block {
    chunks: std::ops::Range<usize>,
    /// Empty until a worker has made it.
    drawn: Arc<Batch>,
}
/// Chunks in a block: what an edit puts together again on the UI thread, a millisecond or two.
const BLOCK: usize = 16;

/// What is seen of a mesh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Seen {
    paths: usize,
    vertices: usize,
}

/// `frame` where a mesh has it that is drawn `zoom` times as large and moved by `delta`. A pixel more on each side.
fn sight([x, y, w, h]: Rect, zoom: f64, delta: XY) -> Rect {
    [(x - 1. - delta[0]) / zoom, (y - 1. - delta[1]) / zoom, (x + w + 1. - delta[0]) / zoom, (y + h + 1. - delta[1]) / zoom]
}
fn in_sight(path: &Path<Pixels>, sight: Rect) -> bool {
    let b = path_box(path);
    b[0] <= sight[2] && b[2] >= sight[0] && b[1] <= sight[3] && b[3] >= sight[1]
}

impl Mesh {
    fn placement(&self, t: Transform) -> (f64, XY) {
        let z = t.scale / self.transform.scale;
        (
            z,
            std::array::from_fn(|i| t.offset[i] - self.transform.offset[i] * z),
        )
    }
    fn covers_area(&self, t: Transform, [x, y, w, h]: Rect, scene: &Scene) -> bool {
        if self.margin.is_infinite() {
            return true;
        }
        let (z, [a, b]) = self.placement(t);
        let m = self.margin;
        let [right, bottom] = self.size.map(|v| v + m);
        (a - m * z <= x && b - m * z <= y && a + right * z >= x + w && b + bottom * z >= y + h)
            || scene.bounds.is_none_or(|[l, u, r, d]| {
                let ([l, u], [r, d]) = (self.transform.project([l, u]), self.transform.project([r, d]));
                let (l, r) = (l.min(r), l.max(r));
                l >= -m && u >= -m && r <= right && d <= bottom
            })
    }
    /// Whether this shows all there is of `scene` in the frame: the frame is within what was drawn, or the scene is.
    fn covers(&self, t: Transform, frame: Rect, scene: &Scene) -> bool {
        if self.transform.flipped != t.flipped {
            return false;
        }
        let (z, _) = self.placement(t);
        z == 1. && self.covers_area(t, frame, scene)
    }
    /// Whether GPU-zooming this cached mesh covers the frame cleanly within the LOD octave band.
    fn covers_zoomed(&self, t: Transform, frame: Rect, scene: &Scene) -> bool {
        if self.transform.flipped != t.flipped {
            return false;
        }
        let (z, _) = self.placement(t);
        (ZOOM_MIN..=ZOOM_MAX).contains(&z) && self.covers_area(t, frame, scene)
    }
    /// Which chunks go in which block, given those that can be used again. A block that `was` there of the same chunks
    /// stays as it is, the others are to be made.
    fn plan(chunks: &[Option<Arc<Batch>>], was: Option<&Mesh>) -> Vec<(std::ops::Range<usize>, Option<Arc<Batch>>)> {
        type Planned = Vec<(std::ops::Range<usize>, Option<Arc<Batch>>)>;
        fn close(out: &mut Planned, mut open: std::ops::Range<usize>) {
            if open.is_empty() {
                return;
            }
            // Adding to a board again and again must not leave many small ones behind.
            if let Some((before, _)) = out.last().filter(|(before, _)| before.len() < BLOCK / 2 && before.len() + open.len() <= BLOCK) {
                open.start = before.start;
                out.pop();
            }
            out.push((open, None));
        }
        let known: IdMap<usize, &Block> = was.into_iter().flat_map(|m| m.blocks.iter().filter_map(|b| Some((Arc::as_ptr(m.chunks.get(b.chunks.start)?) as usize, b)))).collect();
        let (mut out, mut start, mut i) = (vec![], 0, 0);
        while i < chunks.len() {
            let same = chunks[i].as_ref().and_then(|c| known.get(&(Arc::as_ptr(c) as usize))).filter(|b| {
                was.and_then(|m| m.chunks.get(b.chunks.clone())).is_some_and(|old| {
                    chunks.get(i..i + old.len()).is_some_and(|new| new.iter().zip(old).all(|(n, o)| n.as_ref().is_some_and(|n| Arc::ptr_eq(n, o))))
                })
            });
            if let Some(block) = same {
                close(&mut out, start..i);
                i += block.chunks.len();
                out.push((i - block.chunks.len()..i, Some(block.drawn.clone())));
                start = i;
                continue;
            }
            i += 1;
            if i - start == BLOCK {
                close(&mut out, start..i);
                start = i;
            }
        }
        close(&mut out, start..i);
        out
    }
    /// All there is of it, in sight or not.
    fn whole(&self) -> Seen {
        self.blocks.iter().fold(Seen::default(), |all, b| Seen { paths: all.paths + b.drawn.paths.len(), vertices: all.vertices + b.drawn.vertices() })
    }
    fn vertices(&self) -> usize {
        self.whole().vertices
    }
    /// The paths that reach into `frame`, from the bottom up, with their colours and whether these are of an area.
    #[cfg(test)]
    fn shown(&self, t: Transform, frame: Rect) -> impl Iterator<Item = (&Path<Pixels>, u32, bool)> {
        let (zoom, delta) = self.placement(t);
        let sight = sight(frame, zoom, delta);
        self.blocks
            .iter()
            .flat_map(|b| b.drawn.paths.iter().zip(&b.drawn.fills))
            .filter(move |((path, _), _)| in_sight(path, sight))
            .map(|((path, color), fill)| (path, *color, *fill))
    }
    fn shapes(&self, t: Transform, background: u32, light: bool) -> Shapes<'_> {
        let (zoom, offset) = self.placement(t);
        let all = self.blocks.iter().flat_map(|b| b.drawn.paths.iter().zip(&b.drawn.fills));
        Shapes {
            paths: all.map(|((path, color), fill)| (path, rgba(canvas_paint_color(*color, *fill, background, light)).into())).collect(),
            drawn: self.transform,
            clip: clip(self.size, self.margin),
            put: Put { offset, zoom, turn: [1., 0.], pivot: [0.; 2] },
        }
    }
}

/// Everything in `parts`, in order, in as few paths as tell what is in sight from what is not. What has one colour and
/// nothing of another in between is sorted by where it is. That leaves every pixel as it was.
fn assemble<'a>(parts: impl IntoIterator<Item = &'a Batch>, workers: usize) -> Batch {
    let parts: Vec<&Batch> = parts.into_iter().collect();
    let tiles = parts.iter().find_map(|b| b.tiles);
    let enough = tiles.map_or(FULL, |t| t.enough());
    // One for each path that will be: its look, its cell and what goes in it.
    type Look = (u32, bool, Option<Own>);
    let mut out: Vec<(Look, u16, Vec<&Path<Pixels>>)> = vec![];
    let mut all = parts.iter().flat_map(|b| b.paths.iter().zip(&b.fills).zip(&b.owns).zip(&b.cells)).map(|((((path, color), fill), own), cell)| (path, (*color, *fill, *own), *cell)).peekable();
    let mut alike = vec![];
    while let Some((path, look, cell)) = all.next() {
        alike.push((cell, path));
        while let Some((path, _, cell)) = all.next_if(|n| n.1 == look) {
            alike.push((cell, path));
        }
        // Without cells everything is in one.
        alike.sort_by_key(|a| a.0);
        let few = alike.iter().map(|a| a.1.vertex_count()).sum::<usize>() <= enough;
        let (mut count, mut last) = (usize::MAX, tiles::WIDE);
        for (cell, path) in alike.drain(..) {
            let most = if few { FULL } else { enough };
            if count >= most || !few && cell == tiles::WIDE && last != cell {
                out.push((look, cell, vec![]));
                count = 0;
            }
            count += path.vertex_count();
            last = cell;
            out.last_mut().unwrap().2.push(path);
        }
    }
    let join = |of: &[&Path<Pixels>]| match of {
        [one] => (*one).clone(),
        _ => {
            let mut path = Path::new(of[0].bounds().origin);
            of.iter().for_each(|p| path.append(p));
            path
        }
    };
    let paths: Vec<Path<Pixels>> = if workers <= 1 || out.len() < 2 {
        out.iter().map(|o| join(&o.2)).collect()
    } else {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let made: Vec<std::sync::OnceLock<Path<Pixels>>> = out.iter().map(|_| Default::default()).collect();
        std::thread::scope(|scope| {
            let work = || {
                while let Some((slot, (.., of))) = Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).and_then(|i| made.get(i).zip(out.get(i))) {
                    _ = slot.set(join(of));
                }
            };
            for _ in 1..workers.min(out.len()) {
                scope.spawn(work);
            }
            work();
        });
        made.into_iter().map(|p| p.into_inner().expect("every path is made")).collect()
    };
    Batch {
        fills: out.iter().map(|o| o.0.1).collect(),
        owns: out.iter().map(|o| o.0.2).collect(),
        cells: out.iter().map(|o| o.1).collect(),
        paths: paths.into_iter().zip(out.iter().map(|o| o.0.0)).collect(),
        tiles,
        ..Batch::default()
    }
}

/// Cached GPU-resident net name labels so panning/slight zooming never rebuilds label geometry per frame.
#[derive(Debug)]
pub(super) struct LabelCache {
    /// See `Scene::labels`.
    labels: u64,
    /// How far the document had been moved when this was drawn or last shown.
    travel: XY,
    transform: Transform,
    size: XY,
    margin: f64,
    light: bool,
    veiled: u16,
    high_contrast: super::HighContrastMode,
    active_layer: Option<i32>,
    hidden: std::collections::HashSet<i32>,
    selected_len: usize,
    highlighted_len: usize,
    batch: Batch,
}

impl LabelCache {
    fn matches(&self, scene: &Scene, t: Transform, [x, y, w, h]: Rect, light: bool) -> bool {
        if self.labels != scene.labels
            || self.light != light
            || self.veiled != (scene.veiled & (super::class::PADS | super::class::TRACKS | super::class::VIAS))
            || self.high_contrast != scene.high_contrast
            || (self.high_contrast != super::HighContrastMode::Normal && self.active_layer != scene.active_layer)
            || self.hidden != scene.hidden
            || self.selected_len != scene.selected.len()
            || self.highlighted_len != scene.highlighted.len()
            || self.transform.flipped != t.flipped
        {
            return false;
        }
        // Only rebuild labels when zoom drifts by > 12% or pan moves past the cached overscan frame.
        let z = t.scale / self.transform.scale;
        if !(0.88..=1.14).contains(&z) {
            return false;
        }
        let a = t.offset[0] - self.transform.offset[0] * z;
        let b = t.offset[1] - self.transform.offset[1] * z;
        let m = self.margin;
        a - m * z <= x && b - m * z <= y && a + (self.size[0] + m) * z >= x + w && b + (self.size[1] + m) * z >= y + h
    }
}

/// What was drawn of a document goes on being good for it once all of it was moved: only its view is another.
fn follow<'a>(travel: &mut XY, scene: &Scene, drawn: impl IntoIterator<Item = &'a mut Transform>) {
    let back = [travel[0] - scene.travel[0], travel[1] - scene.travel[1]];
    if back != [0.; 2] {
        drawn.into_iter().for_each(|t| *t = t.moved(back));
        *travel = scene.travel;
    }
}

fn apply_light_overlay_colors(batch: &mut Batch, light: bool) {
    if !light {
        return;
    }
    for ((_, color), &is_fill) in batch.paths.iter_mut().zip(&batch.fills) {
        *color = match *color {
            0x10161eff => 0xffffffff,
            0xffffffff => 0x163e62ff,
            0xffe26aff => 0xad4c00ff,
            CHOSEN_HOLE => 0x6b2c00ff,
            LIT_HOLE => 0x0d3b38ff,
            _ if is_fill => paper_fill(*color),
            _ => paper_ink(*color),
        };
    }
}

/// What stands out, as it lies on the GPU. What is carried is drawn with the same vertices: only its colour, and where it
/// is and how far it is turned, differ. Made again in parallel only when the selection, the highlight, the document or how
/// it is shown changes, or the view leaves what was drawn.
#[derive(Debug)]
pub(super) struct SelectionCache {
    document_ptr: usize,
    revisions_ptr: usize,
    /// What was drawn: shared with the scene, and as good as free to compare with it until one of them changes.
    selected: Ids,
    highlighted: Ids,
    lit_nets: Ids,
    hidden: std::collections::HashSet<i32>,
    veiled: u16,
    light: bool,
    zone_display: super::ZoneDisplayMode,
    sketch: u8,
    keep_fills: bool,
    high_contrast: super::HighContrastMode,
    active_layer: Option<i32>,
    /// What gives shapes their own colours. The net colours are empty unless they are shown.
    colors: std::collections::HashMap<i32, u32>,
    part_colors: [Option<u32>; 2],
    net_colors: IdMap<u64, u32>,
    travel: XY,
    transform: Transform,
    /// What of the plane that it was drawn on is in it.
    clip: Rect,
    /// All that stands out, and what of it is carried.
    sel_batch: Batch,
    /// Pictures of it, laid out as its paths are: they go wherever those go.
    pictures: Raster<gpui::RetainedTile>,
}
type Ids = crate::tracked::Tracked<IdSet>;
fn within(some: &Ids, all: &Ids) -> bool {
    some == all || some.len() < all.len() && some.iter().all(|id| all.contains(id))
}

/// Above this many items what is carried is drawn with as little as tells what it is.
pub(crate) const BULK: usize = 256;
fn bulk_carry(scene: &Scene) -> bool {
    scene.carry.is_some() && scene.selected.len() > BULK
}
/// Whether what stands out is drawn where it is. A bulk of items that is carried is seen where it goes, and the board
/// still shows where it was.
fn shows_standing(scene: &Scene) -> bool {
    !bulk_carry(scene) || !scene.highlighted.is_empty() || !scene.lit_nets.is_empty()
}
/// The copper of a pour, as opposed to the line around its zone.
fn is_pour(scene: &Scene, i: usize) -> bool {
    scene.classes.get(i).is_some_and(|c| c & super::class::ZONES != 0) && matches!(scene.items[i].shape, Shape::Polygon(_, w) if w == 0.)
}
/// The shapes that stand out and are shown.
fn standing(scene: &Scene) -> Vec<(usize, bool, bool)> {
    let chosen = scene.apart();
    let (held, lit_held) = (scene.held(chosen), scene.held(&scene.highlighted));
    let among = |places: &mut dyn Iterator<Item = usize>| {
        let mut out = vec![];
        // The shapes of an item follow each other, and most are of none of these.
        let mut last = (0, held.has_whole(0), lit_held.has_whole(0));
        for i in places {
            let id = scene.items[i].id;
            if last.0 != id {
                last = (id, held.has_whole(id), lit_held.has_whole(id));
            }
            let chosen = last.1 || held.has_place(i);
            let lit = last.2 || lit_held.has_place(i) || scene.on_lit_net(i);
            if chosen && !scene.veils_chosen(i) || lit && !scene.veils(i) {
                out.push((i, lit, chosen));
            }
        }
        out
    };
    let count = scene.items.len();
    if count < super::LARGE {
        return among(&mut (0..count));
    }
    // A few items are found by their number. Their shapes are in the order of the picture again once sorted.
    if scene.lit_nets.is_empty() && chosen.len() + scene.highlighted.len() < super::LARGE / 10 {
        let places = scene.places();
        let mut all: Vec<usize> = chosen.iter().chain(scene.highlighted.iter()).flat_map(|id| places.of(*id)).collect();
        all.extend(held.places.iter().chain(&lit_held.places).map(|i| *i as usize));
        all.sort_unstable();
        all.dedup();
        return among(&mut all.into_iter());
    }
    let share = count.div_ceil(std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 8));
    std::thread::scope(|scope| {
        let parts: Vec<_> = (0..count).step_by(share).map(|at| {
            let among = &among;
            scope.spawn(move || among(&mut (at..(at + share).min(count))))
        }).collect();
        parts.into_iter().flat_map(|part| part.join().expect("looking at shapes does not fail")).collect()
    })
}
/// Whether an entry of `standing` goes along with what is carried.
fn is_carried(scene: &Scene, &(i, _, chosen): &(usize, bool, bool)) -> bool {
    chosen && !scene.veils_chosen(i) && scene.items[i].color != super::pictures::FRAME
}
/// The carried zones that have a line around them.
fn outlined(scene: &Scene, standing: &[(usize, bool, bool)]) -> IdSet {
    let of_zone = |i: usize| scene.classes.get(i).is_some_and(|c| c & super::class::ZONES != 0);
    standing.iter().filter(|e| of_zone(e.0) && !is_pour(scene, e.0) && is_carried(scene, e)).map(|e| scene.items[e.0].id).collect()
}
/// How an entry of `standing` looks while it is carried.
fn own(scene: &Scene, entry: &(usize, bool, bool), outlined: &IdSet, light: bool) -> Option<Own> {
    if !is_carried(scene, entry) {
        return None;
    }
    let item = &scene.items[entry.0];
    let color = own_color(scene, item).0 | 0xff;
    let color = match light {
        false => color,
        true if keeps_fill(scene, item) => paper_fill(color),
        true => paper_ink(color),
    };
    Some(Own { color, is_zone_fill: is_pour(scene, entry.0) && outlined.contains(&item.id) })
}
fn shown_net_colors(scene: &Scene) -> Option<&IdMap<u64, u32>> {
    Some(&scene.net_colors).filter(|_| scene.net_color_mode == super::NetColorMode::All)
}

/// How what is carried goes over the screen: turned about `pivot` by this cosine and sine, and then moved.
#[derive(Clone, Copy, Debug)]
struct Going {
    by: XY,
    turn: XY,
    pivot: XY,
}
impl Going {
    fn new(carry: &super::GpuCarryTransform, t: Transform) -> Self {
        let (s, c) = carry.angle_deg.to_radians().sin_cos();
        // Counterclockwise is against the way in which the screen counts, whose y goes down. Seen from behind it is not.
        let (sx, s) = if t.flipped { (-t.scale, s) } else { (t.scale, -s) };
        Self { by: [carry.delta[0] * sx, carry.delta[1] * t.scale], turn: [c, s], pivot: t.project(carry.pivot_world) }
    }
    /// A box around all that gets into `frame`.
    fn back(&self, [x, y, w, h]: Rect) -> Rect {
        let [c, s] = self.turn;
        let corner = |[a, b]: XY| {
            let d = [a - self.by[0] - self.pivot[0], b - self.by[1] - self.pivot[1]];
            [d[0] * c + d[1] * s + self.pivot[0], d[1] * c - d[0] * s + self.pivot[1]]
        };
        let all = [[x, y], [x + w, y], [x, y + h], [x + w, y + h]].map(corner);
        let low: XY = std::array::from_fn(|i| all.iter().fold(f64::MAX, |v, p| v.min(p[i])));
        let high: XY = std::array::from_fn(|i| all.iter().fold(f64::MIN, |v, p| v.max(p[i])));
        [low[0], low[1], high[0] - low[0], high[1] - low[1]]
    }
}
/// What `Window::paint_path_transformed` takes for a path that was drawn elsewhere on the plane.
#[derive(Clone, Copy, Debug)]
struct Put {
    offset: XY,
    zoom: f64,
    turn: XY,
    pivot: XY,
}
impl Put {
    /// A box around all of the paths' plane that gets into `frame`, as the paths have it. A pixel more on each side.
    fn sight(&self, [x, y, w, h]: Rect) -> Rect {
        let ([c, s], [p, q]) = (self.turn, self.pivot);
        let corners = [[x - 1., y - 1.], [x + w + 1., y - 1.], [x - 1., y + h + 1.], [x + w + 1., y + h + 1.]].map(|[a, b]| {
            let d = [(a - self.offset[0]) / self.zoom - p, (b - self.offset[1]) / self.zoom - q];
            [d[0] * c + d[1] * s + p, d[1] * c - d[0] * s + q]
        });
        corners.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, v| [b[0].min(v[0]), b[1].min(v[1]), b[2].max(v[0]), b[3].max(v[1])])
    }
}

impl SelectionCache {
    /// The paths of what is carried, in its own colours.
    fn in_hand(&self, bulk: bool) -> impl Iterator<Item = (&Path<Pixels>, u32)> {
        self.sel_batch.paths.iter().zip(&self.sel_batch.owns).filter_map(move |((path, _), own)| own.filter(|o| !(bulk && o.is_zone_fill)).map(|o| (path, o.color)))
    }
    /// The same as they stand out, or what stands out and was not carried.
    fn let_go(&self, dropped: bool) -> impl Iterator<Item = (&Path<Pixels>, u32)> {
        self.sel_batch.paths.iter().zip(&self.sel_batch.owns).filter(move |(_, own)| own.is_some() == dropped).map(|((path, color), _)| (path, *color))
    }
    /// Where its paths go with the camera at `t`, also those that are carried.
    fn put(&self, t: Transform, going: Option<&Going>) -> Put {
        let zoom = t.scale / self.transform.scale;
        let rest: XY = std::array::from_fn(|i| t.offset[i] - self.transform.offset[i] * zoom);
        match going {
            None => Put { offset: rest, zoom, turn: [1., 0.], pivot: [0.; 2] },
            // The pivot is where the paths have it, before they are zoomed.
            Some(g) => Put { offset: [rest[0] + g.by[0], rest[1] + g.by[1]], zoom, turn: g.turn, pivot: std::array::from_fn(|i| (g.pivot[i] - rest[i]) / zoom) },
        }
    }
    /// What stands out, where it is and where it goes, from the bottom up and each with the name of its span.
    fn shapes<'a>(&'a self, scene: &Scene, t: Transform) -> Vec<(&'static str, Shapes<'a>)> {
        // Each path is as transparent in a picture as it is on the screen, so that they cover each other as they do there.
        fn of<'a>(clip: Rect, paths: impl Iterator<Item = (&'a Path<Pixels>, u32)>, put: Put, alpha: f32) -> Shapes<'a> {
            Shapes { paths: paths.map(|(path, color)| (path, gpui::Hsla::from(rgba(color)).opacity(alpha))).collect(), drawn: UNITS, clip, put }
        }
        let (rest, mut out) = (self.put(t, None), vec![]);
        if let Some(dropped) = &scene.dropped {
            out.push(("sel_paint", of(self.clip, self.let_go(false), rest, 1.)));
            let put = self.put(t, Some(&Going::new(&super::GpuCarryTransform::shift(dropped.by), t)));
            if !bulk_carry(scene) {
                out.push(("sel_paint", match scene.selected == dropped.chosen {
                    true => of(self.clip, self.let_go(true), put, 1.),
                    // Nobody has it selected any more, and the board does not have it there yet.
                    false => of(self.clip, self.in_hand(false), put, 1.),
                }));
            }
        } else if shows_standing(scene) {
            out.push(("sel_paint", of(self.clip, self.sel_batch.paths.iter().map(|(path, color)| (path, *color)), rest, 1.)));
        }
        if let Some(goes) = scene.goes().filter(|_| scene.carry.is_some()) {
            out.push(("carry_paint", of(self.clip, self.in_hand(bulk_carry(scene)), self.put(t, Some(&Going::new(&goes, t))), GHOST)));
        }
        out
    }
    /// What was drawn of items that were moved since is still good, only that they are seen from elsewhere.
    fn bring(&mut self, scene: &Scene) {
        let Some(moved) = scene.brought.as_deref().filter(|b| std::sync::Arc::ptr_eq(&b.now, &scene.revisions)) else { return };
        if self.revisions_ptr != moved.was.as_ptr() as usize
            || self.document_ptr != std::sync::Arc::as_ptr(&scene.document) as usize
            || !self.lit_nets.is_empty()
            || !within(&self.selected, &moved.ids)
            || !within(&self.highlighted, &moved.ids)
        {
            return;
        }
        self.revisions_ptr = scene.revisions.as_ptr() as usize;
        self.transform = self.transform.moved([-moved.by[0], -moved.by[1]]);
    }
    /// Whether it may be seen until there is another. What is carried has to be what was picked up.
    fn stands_in(&self, scene: &Scene, t: Transform, light: bool) -> bool {
        self.document_ptr == std::sync::Arc::as_ptr(&scene.document) as usize
            && self.light == light
            && self.transform.flipped == t.flipped
            && (scene.goes().is_none() && scene.dropped.is_none() || self.selected == *scene.apart())
    }
    fn matches(
        &self,
        scene: &Scene,
        t: Transform,
        frame: Rect,
        light: bool,
    ) -> bool {
        if self.document_ptr != std::sync::Arc::as_ptr(&scene.document) as usize
            || self.revisions_ptr != scene.revisions.as_ptr() as usize
            || self.selected != *scene.apart()
            || self.highlighted != scene.highlighted
            || self.lit_nets != scene.lit_nets
            || self.light != light
            || self.veiled != (scene.veiled & !super::class::OVER)
            || self.zone_display != scene.zone_display
            || self.sketch != scene.sketch
            || self.keep_fills != scene.keep_fills
            || self.high_contrast != scene.high_contrast
            || (self.high_contrast != super::HighContrastMode::Normal && self.active_layer != scene.active_layer)
            || self.hidden != scene.hidden
            || self.colors != scene.colors
            || self.part_colors != [scene.via_color, scene.th_pad_color]
            || shown_net_colors(scene).map_or(!self.net_colors.is_empty(), |c| *c != self.net_colors)
            || self.transform.flipped != t.flipped
        {
            return false;
        }
        let Put { offset: [a, b], zoom: z, .. } = self.put(t, None);
        let ([x, y, w, h], [l, u, r, d]) = (frame, self.clip);
        (ZOOM_MIN..=ZOOM_MAX).contains(&z) && a + l * z <= x && b + u * z <= y && a + r * z >= x + w && b + d * z >= y + h
    }
}

fn build_parallel_overlay_batch(
    scene: &Scene,
    t: Transform,
    clip: Rect,
    entries: &[(usize, bool, bool)],
    light: bool,
) -> Batch {
    if entries.is_empty() {
        return Batch::default();
    }
    let tiles = Tiles::over(scene, t, clip, tiles::is_large(entries.iter().map(|e| &scene.items[e.0].shape)));
    let outlined = outlined(scene, entries);
    let build_slice = |slice: &[(usize, bool, bool)]| -> Batch {
        let mut b = Batch::tiled(tiles);
        for entry @ &(i, lit, chosen) in slice {
            b.next_own = own(scene, entry, &outlined, light);
            shapes(&mut b, scene, t, clip, (lit, chosen), std::iter::once((&scene.items[i], scene.boxes[i])));
        }
        b.flush();
        b
    };
    let mut batch = if entries.len() <= CHUNK {
        assemble([&build_slice(entries)], 1)
    } else {
        // Split by polygon vertex budget / item count so large pours balance cleanly across cores.
        let mut chunks: Vec<&[(usize, bool, bool)]> = Vec::new();
        let mut order: Vec<(usize, usize)> = Vec::new();
        let workers = std::thread::available_parallelism().map_or(1, usize::from).clamp(1, 16);
        let work = |e: &(usize, bool, bool)| tiles::work(&scene.items[e.0].shape);
        // Enough parts that no thread waits long for the others.
        let part = (entries.iter().map(work).sum::<usize>() / (workers * 8)).clamp(8192, 32768);
        let mut start = 0usize;
        let mut points = 0usize;
        for (idx, entry) in entries.iter().enumerate() {
            points += work(entry);
            if points >= part || idx + 1 == entries.len() {
                order.push((points, chunks.len()));
                chunks.push(&entries[start..=idx]);
                start = idx + 1;
                points = 0;
            }
        }
        // One large pour can take as long as all the rest, so those come first.
        order.sort_unstable_by_key(|o| std::cmp::Reverse(o.0));
        let workers = workers.min(chunks.len());
        if workers <= 1 {
            assemble([&build_slice(entries)], 1)
        } else {
            let next_job = std::sync::atomic::AtomicUsize::new(0);
            let out: Vec<Mutex<Option<Batch>>> = (0..chunks.len()).map(|_| Mutex::new(None)).collect();
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    scope.spawn(|| loop {
                        let Some(&(_, k)) = order.get(next_job.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) else { break };
                        let b = build_slice(chunks[k]);
                        *out[k].lock().unwrap() = Some(b);
                    });
                }
            });
            let made: Vec<Batch> = out.into_iter().filter_map(|slot| slot.into_inner().unwrap()).collect();
            assemble(&made, workers)
        }
    };
    apply_light_overlay_colors(&mut batch, light);
    batch
}

/// What stands out, while another thread draws it.
#[derive(Debug)]
pub(super) struct Drawing {
    /// All of it but the paths.
    of: SelectionCache,
    drawn: std::sync::mpsc::Receiver<Batch>,
}
impl Drawing {
    fn start(of: SelectionCache, scene: &Scene) -> Self {
        let (send, drawn) = std::sync::mpsc::channel();
        let (transform, clip, light) = (of.transform, of.clip, of.light);
        let draw = move |scene: &Scene| {
            let mut span = crate::profiler::scope("paint", "sel_cache_build");
            span.arg("selected", scene.apart().len());
            // Nobody may want it any more.
            _ = send.send(build_parallel_overlay_batch(scene, transform, clip, &standing(scene), light));
        };
        let (there, other) = (draw.clone(), scene.clone());
        if std::thread::Builder::new().name("selection".into()).spawn(move || there(&other)).is_err() {
            draw(scene);
        }
        Self { of, drawn }
    }
    /// What was drawn, if that is done within `patience`. A drawing that failed is an empty one, and is not tried again.
    fn take(slot: &mut Option<Self>, patience: std::time::Duration) -> Option<SelectionCache> {
        use std::sync::mpsc::RecvTimeoutError::Timeout;
        let sel_batch = match slot.as_ref()?.drawn.recv_timeout(patience) {
            Err(Timeout) => return None,
            drawn => drawn.unwrap_or_default(),
        };
        slot.take().map(|d| SelectionCache { sel_batch, ..d.of })
    }
}
/// How long a frame waits for the drawing it began, so that what is soon drawn is seen at once. The rest of a frame at
/// 120 Hz is needed for other things. It says when a selection is seen, never what is. The tests see it at once.
const PATIENCE: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 600_000 } else { 2 });

/// Has what `paint_selection_and_carry` draws, which is made on another thread. It is made anew when something selected
/// is picked up. Until that is done the last one stands in for it. False when there is nothing to show.
fn ensure_selection_cache(view: &Viewport, scene: &Scene, t: Transform, frame: Rect, light: bool) -> bool {
    ensure_selection_within(PATIENCE, view, scene, t, frame, light).0
}
/// The same, and whether another frame has to look for what is still being drawn.
fn ensure_selection_within(patience: std::time::Duration, view: &Viewport, scene: &Scene, t: Transform, frame: Rect, light: bool) -> (bool, bool) {
    let (mut slot, mut drawing) = (view.selection.borrow_mut(), view.selecting.borrow_mut());
    let any = !scene.apart().is_empty()
        || !scene.highlighted.is_empty()
        || !scene.lit_nets.is_empty();
    if !any {
        (*slot, *drawing) = (None, None);
        return (false, false);
    }
    let [x, y, width, height] = frame;
    // What is carried into the frame may come from outside of it.
    let need = scene.goes().map_or(frame, |goes| {
        let [l, u, w, h] = Going::new(&goes, t).back(frame);
        let (x0, y0) = (l.min(x), u.min(y));
        [x0, y0, (l + w).max(x + width) - x0, (u + h).max(y + height) - y0]
    });
    for c in slot.as_mut().into_iter().chain(drawing.as_mut().map(|d| &mut d.of)) {
        follow(&mut c.travel, scene, [&mut c.transform]);
        c.bring(scene);
    }
    let fits = |slot: &mut Option<SelectionCache>| {
        let Some(cache) = slot.as_mut().filter(|c| c.matches(scene, t, need, light)) else { return false };
        // The same ids in another set need not be compared again.
        (cache.selected, cache.highlighted, cache.lit_nets) = (scene.apart().clone(), scene.highlighted.clone(), scene.lit_nets.clone());
        true
    };
    if fits(&mut slot) {
        return (true, false);
    }
    // One at a time: what changes faster than it is drawn is seen as often as it can be.
    if let Some(done) = Drawing::take(&mut drawing, std::time::Duration::ZERO) {
        *slot = Some(done);
        if fits(&mut slot) {
            return (true, false);
        }
    }
    if drawing.is_none() {
        let m = choose_margin(scene, t, [width, height]);
        let (l, u) = (need[0] - x, need[1] - y);
        let of = SelectionCache {
            document_ptr: std::sync::Arc::as_ptr(&scene.document) as usize,
            revisions_ptr: scene.revisions.as_ptr() as usize,
            selected: scene.apart().clone(),
            highlighted: scene.highlighted.clone(),
            lit_nets: scene.lit_nets.clone(),
            hidden: scene.hidden.clone(),
            veiled: scene.veiled & !super::class::OVER,
            light,
            zone_display: scene.zone_display,
            sketch: scene.sketch,
            keep_fills: scene.keep_fills,
            high_contrast: scene.high_contrast,
            active_layer: scene.active_layer,
            colors: scene.colors.clone(),
            part_colors: [scene.via_color, scene.th_pad_color],
            net_colors: shown_net_colors(scene).cloned().unwrap_or_default(),
            travel: scene.travel,
            transform: Transform { offset: [t.offset[0] - x, t.offset[1] - y], ..t },
            clip: [l - m, u - m, l + need[2] + m, u + need[3] + m],
            sel_batch: Batch::default(),
            pictures: Raster::default(),
        };
        *drawing = Some(Drawing::start(of, scene));
        let _span = crate::profiler::scope("paint", "sel_cache_wait");
        if let Some(done) = Drawing::take(&mut drawing, patience) {
            *slot = Some(done);
            return (true, false);
        }
    }
    if slot.as_ref().is_some_and(|c| !c.stands_in(scene, t, light)) {
        *slot = None;
    }
    (slot.is_some(), true)
}

fn paint_selection_and_carry(
    w: &mut Window,
    view: &Viewport,
    scene: &Scene,
    t: Transform,
    frame: Rect,
    light: bool,
) -> (usize, usize) {
    let (shown, awaited) = ensure_selection_within(PATIENCE, view, scene, t, frame, light);
    if awaited {
        w.request_animation_frame();
    }
    if !shown {
        return (0, 0);
    }
    let mut slot = view.selection.borrow_mut();
    let cache = slot.as_mut().unwrap();
    let mut pictures = std::mem::take(&mut cache.pictures);
    pictures.begin(Some(w.window_handle().window_id()));
    let keeps = keeps_pictures(w);
    let mut all = Seen::default();
    for (span, shapes) in cache.shapes(scene, t) {
        let mut span = crate::profiler::scope("paint", span);
        let seen = shapes.paint(w, Some(&mut pictures).filter(|_| keeps), Shapes::name, frame, true);
        span.arg("calls", seen.paths);
        span.arg("verts", seen.vertices);
        all = Seen { paths: all.paths + seen.paths, vertices: all.vertices + seen.vertices };
    }
    cache.pictures = pictures;
    (all.paths, all.vertices)
}

#[derive(Debug)]
pub(super) struct Cache {
    scene: Scene,
    mesh: Mesh,
    previous: Option<Mesh>,
    stream: Option<Stream>,
    /// Blocks that came from the stream and have not been sent to the GPU ahead of being shown.
    unsent: Vec<usize>,
    /// Frames still to be drawn before all of the mesh is on the GPU.
    settling: usize,
    failed: bool,
}

/// Vertices sent ahead in one frame, 32 MB: half of what the renderer sends in one. The Mac's GPU reads them where they
/// are written, without a copy pass, and takes 64 MB in the same time. On Windows (Radeon 780M, VCU118) a frame costs
/// 27 ms with 32 MB and 34 ms with 64 MB, so fewer frames are sooner done; 128 MB holds single frames up for 80 ms.
/// (Few in the tests, whose pictures are small.)
const AHEAD: usize = if cfg!(test) {
    1 << 13
} else if cfg!(any(target_os = "macos", target_os = "windows")) {
    1 << 22
} else {
    1 << 21
};
/// Vertices that go with the frame that shows them, as the renderer keeps that many at once: most pictures whole.
const AT_ONCE: usize = if cfg!(test) { AHEAD } else { 1 << 22 };

/// Whether shapes of one document look the same in both: what has not changed need not be drawn again.
fn same_look(was: &Scene, scene: &Scene) -> bool {
    Arc::ptr_eq(&scene.document, &was.document)
        && scene.hidden == was.hidden
        // What is drawn over the document is not in the mesh.
        && (scene.veiled ^ was.veiled) & !super::class::OVER == 0
        && scene.colors == was.colors
        && scene.via_color == was.via_color
        && scene.th_pad_color == was.th_pad_color
        && scene.layer_alpha == was.layer_alpha
        && scene.high_contrast == was.high_contrast
        && (scene.high_contrast == super::HighContrastMode::Normal || scene.active_layer == was.active_layer)
        && scene.sketch == was.sketch
        && scene.net_color_mode == was.net_color_mode
        && (scene.net_color_mode != super::NetColorMode::All
            || (scene.net_colors == was.net_colors
                && scene.copper_layers == was.copper_layers))
        && scene.zone_display == was.zone_display
        && scene.keep_fills == was.keep_fills
}

impl Cache {
    /// What the mesh was made with, once all of it is there.
    fn whole(&self) -> Option<&Scene> {
        Some(&self.scene).filter(|_| self.stream.is_none() && !self.failed)
    }
    fn matches(&self, scene: &Scene) -> bool {
        self.same_source(scene) && std::sync::Arc::ptr_eq(&scene.revisions, &self.scene.revisions)
    }
    fn same_document(&self, scene: &Scene) -> bool {
        std::sync::Arc::ptr_eq(&scene.document, &self.scene.document)
    }
    fn same_source(&self, scene: &Scene) -> bool {
        same_look(&self.scene, scene)
    }
    /// Only reuse geometry when its projection, clipping and style are
    /// unchanged. The active cache retains its revision keys until lookup
    /// finishes, so raw pointer identity here never outlives the Arc.
    fn reuse(&self, scene: &Scene) -> Vec<Option<std::sync::Arc<Batch>>> {
        let mut available: IdMap<usize, _> = self
            .scene
            .revisions
            .iter()
            .zip(&self.mesh.chunks)
            .map(|(run, batch)| (std::sync::Arc::as_ptr(&run.key) as usize, batch))
            .collect();
        scene
            .revisions
            .iter()
            .map(|run| available.remove(&(std::sync::Arc::as_ptr(&run.key) as usize)).cloned())
            .collect()
    }

    /// What to show until the next picture of `scene` is ready.
    fn retire(self, scene: &Scene) -> Option<Mesh> {
        match self.stream {
            _ if !self.same_document(scene) => None,
            Some(_) => self.previous,
            // Part of a picture.
            None if self.failed => self.previous,
            // One not on the GPU yet holds up the frame that shows it.
            None if self.previous.is_some() && !self.unsent.is_empty() => self.previous,
            None => Some(self.mesh),
        }
    }

    fn receive(&mut self) {
        if let Some(stream) = &mut self.stream {
            loop {
                use std::sync::mpsc::TryRecvError;
                let (index, block, chunks) = match stream.rx.try_recv() {
                    Ok(message) => message,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.failed = true;
                        self.stream = None;
                        eprintln!("Canvas worker stopped before completing the scene");
                        break;
                    }
                };
                self.mesh.blocks[index].drawn = block;
                chunks.into_iter().for_each(|(i, chunk)| self.mesh.chunks[i] = chunk);
                if Window::KEPT_VERTICES > 0 {
                    self.unsent.push(index);
                }
                stream.remaining -= 1;
                if stream.remaining == 0 {
                    self.stream = None;
                    break;
                }
            }
        }
        self.settle();
    }

    /// Lets go of the last picture once this one is whole and on the GPU but for what goes with one frame.
    fn settle(&mut self) {
        if self.stream.is_none() && !self.failed && self.unsent.iter().map(|&i| self.mesh.blocks[i].drawn.vertices()).sum::<usize>() <= AT_ONCE {
            self.unsent.clear();
            if let Some(last) = self.previous.take() {
                // Both together may have been more than is kept: the rest follows with the frames that show it.
                let over = (last.vertices() + self.mesh.vertices()).saturating_sub(Window::KEPT_VERTICES);
                self.settling = if Window::KEPT_VERTICES > 0 { over.div_ceil(AHEAD) } else { 0 };
            }
        }
    }

    /// The blocks whose turn it is to be sent.
    fn next(&mut self) -> Vec<std::sync::Arc<Batch>> {
        let mut out = vec![];
        let mut room = AHEAD;
        while let Some(&i) = self.unsent.last() {
            let count = self.mesh.blocks[i].drawn.vertices();
            if count > room && !out.is_empty() {
                break;
            }
            self.unsent.pop();
            room = room.saturating_sub(count);
            if count > 0 {
                out.push(self.mesh.blocks[i].drawn.clone());
            }
        }
        out
    }

    /// Send some of the new picture while the last is shown. A picture sent as a whole with the first frame that
    /// shows it holds that frame up, or the next one that somebody waits for.
    fn send(&mut self, w: &mut Window) {
        for batch in self.next() {
            for (path, _) in &batch.paths {
                w.send_path_ahead(path);
            }
        }
        if self.stream.is_some() || self.previous.is_some() && !self.failed || !self.unsent.is_empty() || self.settling > 0 {
            w.request_animation_frame();
        }
        self.settling = self.settling.saturating_sub(1);
    }
}

/// Pictures stay out of it with this, to compare.
static NO_PICTURES: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var_os("KB_NO_RASTER_TILES").is_some());
fn keeps_pictures(w: &Window) -> bool {
    w.supports_retained_tiles() && !*NO_PICTURES
}
/// The pictures of a mesh, and what they were drawn of. They are laid out in millimetres, so they stay when the mesh is made again for
/// another zoom and when the document moves under them, and after any change those of what is as it was.
#[derive(Debug)]
pub(super) struct Board<H> {
    raster: Raster<H>,
    /// How the mesh looked, as `Cache::scene` has it.
    scene: Scene,
    chunks: Vec<Arc<Batch>>,
    transform: Transform,
    clip: Rect,
    /// What is under it decides the colours too.
    paper: (u32, bool),
}
impl<H: Clone> Default for Board<H> {
    fn default() -> Self {
        Self { raster: Raster::default(), scene: Scene::default(), chunks: vec![], transform: UNITS, clip: EVERYWHERE, paper: (0, false) }
    }
}
impl<H: Clone> Board<H> {
    /// Where the document has it now, and on which paper.
    fn bring(&mut self, scene: &Scene, paper: (u32, bool)) {
        if self.paper != paper {
            self.raster.changed(&[EVERYWHERE], EVERYWHERE);
            self.paper = paper;
        }
        let back = [self.scene.travel[0] - scene.travel[0], self.scene.travel[1] - scene.travel[1]];
        if back != [0.; 2] {
            self.raster.follow(back);
        }
        follow(&mut self.scene.travel, scene, [&mut self.transform]);
    }
    /// Whether the pictures are of this mesh. Whatever changes how it looks makes new chunks.
    fn is_of(&self, mesh: &Mesh) -> bool {
        self.chunks.len() == mesh.chunks.len() && self.chunks.iter().zip(&mesh.chunks).all(|(a, b)| Arc::ptr_eq(a, b))
    }
    /// Takes in a mesh of `scene` that is all there. `style` is what of the scene it was made with.
    fn take_in(&mut self, style: &Scene, scene: &Scene, mesh: &Mesh) {
        if self.is_of(mesh) && Arc::ptr_eq(&self.scene.document, &style.document) {
            return;
        }
        let clip = clip(mesh.size, mesh.margin);
        if let Some(regions) = self.regions(style, scene, mesh) {
            // What changed beyond what either was clipped to is in none of the two.
            let same = Arc::ptr_eq(&self.scene.revisions, &style.revisions) && self.scene.hidden == style.hidden;
            if !same {
                let (a, b) = (through(self.transform, UNITS, self.clip), through(mesh.transform, UNITS, clip));
                self.raster.changed(&regions, [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]);
            }
        } else {
            self.raster.changed(&[EVERYWHERE], EVERYWHERE);
        }
        self.scene = Scene { travel: self.scene.travel, ..style.clone() };
        (self.chunks, self.transform, self.clip) = (mesh.chunks.clone(), mesh.transform, clip);
    }
    /// Where a mesh looks otherwise than the last one, in millimetres: around the runs of shapes that only one of the two has, whatever was
    /// done to them, and around what is on a layer that was switched. None when that is everywhere.
    fn regions(&self, style: &Scene, scene: &Scene, mesh: &Mesh) -> Option<Vec<Rect>> {
        if !same_look(&Scene { hidden: style.hidden.clone(), ..self.scene.clone() }, style) {
            return None;
        }
        let keys = |runs: &[super::Run]| -> IdSet<usize> { runs.iter().map(|r| Arc::as_ptr(&r.key) as usize).collect() };
        let (was, now) = (keys(&self.scene.revisions), keys(&style.revisions));
        let mut regions = vec![];
        for (runs, chunks, others, t) in [(&self.scene.revisions, &self.chunks, &now, self.transform), (&style.revisions, &mesh.chunks, &was, mesh.transform)] {
            for (_, chunk) in runs.iter().zip(chunks).filter(|(run, _)| !others.contains(&(Arc::as_ptr(&run.key) as usize))) {
                regions.extend(chunk.paths.iter().map(|(path, _)| through(t, UNITS, path_box(path))));
            }
        }
        if self.scene.hidden != style.hidden {
            let switched: std::collections::HashSet<i32> = self.scene.hidden.symmetric_difference(&style.hidden).copied().collect();
            // A line has a least width on the screen.
            let more = 1. / mesh.transform.scale.min(self.transform.scale);
            regions.extend(scene.items.iter().zip(scene.boxes.iter()).filter(|(item, _)| switched.contains(&item.layer)).map(|(_, b)| super::pad(*b, more)));
        }
        Some(regions)
    }
}
const UNITS: Transform = Transform { scale: 1., offset: [0.; 2], flipped: false };

/// Paths to be painted from the bottom up, and where.
struct Shapes<'a> {
    paths: Vec<(&'a Path<Pixels>, gpui::Hsla)>,
    /// Where they were drawn: what gives their pictures a place that outlasts them.
    drawn: Transform,
    /// What they were clipped to there.
    clip: Rect,
    put: Put,
}
impl Shapes<'_> {
    /// Names them by what they are. The same paths in the same colours can share their pictures, whatever they stand for.
    fn name(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut name = std::hash::DefaultHasher::new();
        for (path, ink) in &self.paths {
            (std::ptr::from_ref(*path) as usize, [ink.h, ink.s, ink.l, ink.a].map(f32::to_bits)).hash(&mut name);
        }
        name.finish()
    }
    /// What to ask for to have them in pictures. None where that cannot be: pictures are not turned.
    fn ask(&self, kind: u64, [x, y, w, h]: Rect, pixels: f64, refine: bool) -> Option<Ask> {
        let Put { offset, zoom, turn, .. } = self.put;
        let view = Transform {
            scale: self.drawn.scale * zoom * pixels,
            offset: std::array::from_fn(|i| (self.drawn.offset[i] * zoom + offset[i]) * pixels),
            flipped: self.drawn.flipped,
        };
        (turn == [1., 0.]).then_some(Ask { kind, paths: self.drawn, view, frame: [x * pixels, y * pixels, (x + w) * pixels, (y + h) * pixels], clip: self.clip, refine })
    }
    fn boxes(&self) -> Vec<(Rect, usize)> {
        self.paths.iter().map(|(path, _)| (path_box(path), path.vertex_count())).collect()
    }
    /// Those that are seen.
    fn in_sight(&self, frame: Rect) -> impl Iterator<Item = &(&Path<Pixels>, gpui::Hsla)> {
        let sight = self.put.sight(frame);
        self.paths.iter().filter(move |p| in_sight(p.0, sight))
    }
    /// Paints them by what `raster` keeps of them, or themselves: `Raster::show` says which.
    fn paint<K: FnOnce(&Self) -> u64>(&self, w: &mut Window, raster: Option<&mut Raster<gpui::RetainedTile>>, kind: K, frame: Rect, refine: bool) -> Seen {
        let mut made = Seen::default();
        if let Some(raster) = raster
            && let Some(ask) = self.ask(kind(self), frame, f64::from(w.scale_factor()), refine)
        {
            let (by_pictures, seen) = self.paint_pictures(w, raster, &ask);
            made = seen;
            if by_pictures {
                return seen;
            }
        }
        let Put { offset, zoom, turn, pivot } = self.put;
        self.in_sight(frame).fold(made, |seen, (path, ink)| {
            w.paint_path_transformed(path, *ink, screen(offset), zoom as f32, turn.map(|v| v as f32), screen(pivot), 1.);
            Seen { paths: seen.paths + 1, vertices: seen.vertices + path.vertex_count() }
        })
    }
    /// Whether it has painted them by pictures, and what that took. It may also have made some without.
    fn paint_pictures(&self, w: &mut Window, raster: &mut Raster<gpui::RetainedTile>, ask: &Ask) -> (bool, Seen) {
        let (pixels, mut seen) = (w.scale_factor(), Seen::default());
        let mut span = crate::profiler::scope("paint", "raster_tile_build");
        let side = gpui::DevicePixels(raster_tiles::SIDE as i32);
        let shown = raster.show(ask, &self.boxes(), std::time::Instant::now(), &mut |which, scale, offset| {
            let paths: Vec<_> = which.iter().map(|&i| self.paths[i]).collect();
            seen.paths += paths.len();
            seen.vertices += paths.iter().map(|p| p.0.vertex_count()).sum::<usize>();
            w.rasterize_tile(gpui::size(side, side), &paths, scale as f32, screen(offset), true)
        });
        span.arg("tiles_built", shown.built);
        span.arg("verts", seen.vertices);
        drop(span);
        if shown.again {
            w.request_animation_frame();
        }
        let quads = shown.quads.as_deref().unwrap_or_default();
        let mut span = crate::profiler::scope("paint", "raster_tile_paint");
        span.arg("tiles_drawn", quads.len());
        for quad in quads {
            let [l, u, r, d] = quad.to.map(|v| px(v as f32 / pixels));
            let uv = quad.uv.map(|v| v as f32);
            // (not in a layer of its own: it lies over all that it covers of what was painted before, and under what comes after)
            w.paint_retained_tile(
                &quad.tile,
                gpui::Bounds::from_corners(point(l, u), point(r, d)),
                gpui::Bounds { origin: point(uv[0], uv[1]), size: gpui::size(uv[2] - uv[0], uv[3] - uv[1]) },
                1.,
            );
        }
        if crate::profiler::active() {
            crate::profiler::counter("paint", "tiles_drawn", quads.len() as f64);
            crate::profiler::counter("paint", "tiles_built", shown.built as f64);
        }
        // What was drawn into pictures is this frame's work too.
        (shown.quads.is_some(), Seen { paths: seen.paths + quads.len(), vertices: seen.vertices + quads.len() * 6 })
    }
}
/// Paints a mesh. `style` is how it looks once all of it is there.
fn paint_mesh(w: &mut Window, board: &std::cell::RefCell<Board<gpui::RetainedTile>>, mesh: &Mesh, style: Option<&Scene>, scene: &Scene, t: Transform, frame: Rect, background: u32, light: bool) -> Seen {
    let shapes = mesh.shapes(t, background, light);
    let mut board = board.borrow_mut();
    board.bring(scene, (background, light));
    if let Some(style) = style {
        board.take_in(style, scene, mesh);
    }
    // The last picture stays until the next is there. One that is not whole yet is painted itself.
    let known = keeps_pictures(w) && board.is_of(mesh);
    board.raster.begin(Some(w.window_handle().window_id()));
    shapes.paint(w, Some(&mut board.raster).filter(|_| known), |_| 0, frame, style.is_some())
}

impl Batch {
    fn vertices(&self) -> usize {
        self.paths.iter().map(|(path, _)| path.vertex_count()).sum()
    }
    fn paint(&self, w: &mut Window, delta: XY) {
        for (path, color) in &self.paths {
            w.paint_path_at(path, screen(delta), rgba(*color));
        }
    }
}

/// What a mesh is clipped to, where it is drawn itself.
fn clip(size: XY, margin: f64) -> Rect {
    if margin.is_infinite() {
        [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY]
    } else {
        [-margin, -margin, size[0] + margin, size[1] + margin]
    }
}

fn chunk(scene: &Scene, t: Transform, clip: Rect, tiles: Option<Tiles>, range: std::ops::Range<usize>) -> Batch {
    let mut span = crate::profiler::scope("paint", "mesh_chunk");
    span.arg("items", range.len());
    let (start, end) = (range.start, range.end);
    let mut paths = Batch::tiled(tiles);
    geometry(
        &mut paths,
        scene,
        t,
        clip,
        false,
        (start..end).filter(|&i| !scene.veils(i)).map(|i| (&scene.items[i], scene.boxes[i])),
    );
    paths.flush();
    paths
}

use std::sync::{Arc, Mutex};

#[derive(Debug)]
struct Stream {
    started: std::time::Instant,
    // Dropping this queue cancels pending work at the next job boundary.
    _jobs: Arc<Mutex<Vec<(usize, std::ops::Range<usize>)>>>,
    rx: std::sync::mpsc::Receiver<Made>,
    /// Blocks that are still to come.
    remaining: usize,
}
/// A block by its place, and the chunks in it that are new.
type Made = (usize, Arc<Batch>, Vec<(usize, Arc<Batch>)>);
/// What a worker has of a block: how many of its chunks are missing, and those that are there.
#[derive(Default)]
struct Gathered {
    missing: usize,
    chunks: Vec<(usize, Arc<Batch>)>,
}

/// A pour can have many more vertices than an entire run of tracks. Split
/// those runs by vertex count without changing the revision cache boundaries.
#[derive(Default)]
struct Parts {
    batches: Vec<(usize, Batch)>,
    remaining: usize,
}

impl Parts {
    fn finish(&mut self, start: usize, batch: Batch) -> Option<Batch> {
        self.remaining -= 1;
        if self.remaining == 0 && self.batches.is_empty() {
            return Some(batch);
        }
        self.batches.push((start, batch));
        if self.remaining != 0 {
            return None;
        }
        self.batches.sort_unstable_by_key(|p| p.0);
        // Cells stay apart: the block they go in puts them together.
        let mut whole = Batch::default();
        for (_, b) in self.batches.drain(..) {
            whole.tiles = b.tiles;
            whole.paths.extend(b.paths);
            whole.fills.extend(b.fills);
            whole.owns.extend(b.owns);
            whole.cells.extend(b.cells);
        }
        Some(whole)
    }
}

fn stream_mesh(
    executor: Option<&gpui::BackgroundExecutor>,
    scene: Scene,
    mesh: &mut Mesh,
    mut reuse: Vec<Option<Arc<Batch>>>,
    was: Option<&Mesh>,
) -> Stream {
    let (tx, rx) = std::sync::mpsc::channel();
    // Runs of shapes of a chunk. Without one a block is to be put together of chunks that are there.
    let mut jobs: Vec<(usize, usize, std::ops::Range<usize>)> = Vec::new();
    let mut parts = Vec::new();
    let empty = Arc::new(Batch::default());
    reuse.resize(scene.revisions.len(), None);
    let (mut gathered, mut block_of, mut remaining) = (vec![], vec![0; reuse.len()], 0);
    for (b, (chunks, drawn)) in Mesh::plan(&reuse, was).into_iter().enumerate() {
        block_of[chunks.clone()].fill(b);
        let mut block = Gathered::default();
        if drawn.is_none() {
            remaining += 1;
            block.chunks = chunks.clone().filter_map(|i| Some((i, reuse[i].clone()?))).collect();
            block.missing = chunks.len() - block.chunks.len();
            if block.missing == 0 {
                jobs.push((0, chunks.start, 0..0));
            }
        }
        gathered.push(Mutex::new(block));
        mesh.blocks.push(Block { chunks, drawn: drawn.unwrap_or_else(|| empty.clone()) });
    }
    for (i, (run, cached)) in scene.revisions.iter().zip(reuse).enumerate() {
        let mut part = Parts::default();
        if let Some(batch) = cached {
            mesh.chunks.push(batch);
        } else {
            mesh.chunks.push(empty.clone());
            let mut start = run.range.start;
            let mut points = 0;
            for j in run.range.clone() {
                if let Shape::Polygon(v, _) = &scene.items[j].shape {
                    points += v.len();
                }
                if points >= 8192 || j + 1 == run.range.end {
                    jobs.push((points, i, start..j + 1));
                    part.remaining += 1;
                    start = j + 1;
                    points = 0;
                }
            }
        }
        parts.push(Mutex::new(part));
    }
    // Start the largest pours first to reduce the tail. Each completed
    // run has its own slot, so foreground items can appear independently.
    jobs.sort_by_key(|job| job.0);
    let workers = executor
        .map_or_else(
            || std::thread::available_parallelism().map_or(1, usize::from),
            |pool| pool.num_cpus(),
        )
        .clamp(1, 8)
        .min(jobs.len());
    let pending = Arc::new(Mutex::new(
        jobs.into_iter()
            .map(|(_, i, range)| (i, range))
            .collect::<Vec<_>>(),
    ));
    let queue = Arc::downgrade(&pending);
    let parts = Arc::new(parts);
    let (scene, gathered, block_of) = (Arc::new(scene), Arc::new(gathered), Arc::new(block_of));
    let (t, tiles, clip) = (mesh.transform, mesh.tiles, clip(mesh.size, mesh.margin));
    let worker = move || {
        loop {
            let Some((i, range)) = queue.upgrade().and_then(|q| q.lock().unwrap().pop()) else {
                break;
            };
            let ready = if range.is_empty() {
                std::mem::take(&mut *gathered[block_of[i]].lock().unwrap()).chunks
            } else {
                let start = range.start;
                let batch = chunk(&scene, t, clip, tiles, range);
                let Some(batch) = parts[i].lock().unwrap().finish(start, batch) else { continue };
                let mut block = gathered[block_of[i]].lock().unwrap();
                block.chunks.push((i, Arc::new(batch)));
                block.missing -= 1;
                if block.missing > 0 {
                    continue;
                }
                std::mem::take(&mut block.chunks)
            };
            // Here and not by who draws it: the vertices go to the GPU as they are, and only once.
            let mut ready = ready;
            ready.sort_unstable_by_key(|c| c.0);
            let block = Arc::new(assemble(ready.iter().map(|c| &*c.1), 1));
            if tx.send((block_of[i], block, ready)).is_err() {
                break;
            }
        }
    };
    if let Some(pool) = executor {
        for _ in 0..workers {
            let work = worker.clone();
            pool.spawn(async move { work() }).detach();
        }
    } else {
        // Loading has no GPUI runtime. Count the reading thread as a worker
        // and keep draining the queue even if a helper cannot be started.
        std::thread::scope(|scope| {
            for _ in 1..workers {
                if std::thread::Builder::new()
                    .spawn_scoped(scope, &worker)
                    .is_err()
                {
                    break;
                }
            }
            worker();
        });
    }
    Stream {
        started: std::time::Instant::now(),
        _jobs: pending,
        rx,
        remaining,
    }
}

fn tessellate(
    scene: &Scene,
    t: Transform,
    clip: Rect,
    tiles: Option<Tiles>,
    reuse: Vec<Option<std::sync::Arc<Batch>>>,
    mut emit: impl FnMut(std::sync::Arc<Batch>, bool) -> bool,
) {
    let mut reuse = reuse.into_iter();
    for run in scene.revisions.iter() {
        let paths = reuse
            .next()
            .flatten()
            .unwrap_or_else(|| std::sync::Arc::new(chunk(scene, t, clip, tiles, run.range.clone())));
        if !emit(paths, run.range.end == scene.items.len()) {
            break;
        }
    }
}

/// A fitted mesh prepared on a document reader. No window or GPUI entity
/// crosses threads. Only the scene revision keys and style are retained.
#[derive(Debug)]
pub struct Prepared {
    frame: Rect,
    bounds: Rect,
    camera: Option<(XY, f64)>,
    cache: Cache,
}

/// Build the initial display list on a worker thread. The frame uses logical
/// window coordinates [left, top, width, height]. The first paint validates
/// the actual layout, document, revisions and layer state before reuse.
pub fn prepare(scene: &Scene, frame: Rect) -> Prepared {
    Prepared::at(scene, frame, None)
}

impl Prepared {
    /// The same from where a view already looks, for a file that is read again.
    pub fn at(scene: &Scene, frame: Rect, camera: Option<(XY, f64)>) -> Prepared {
        let mut view = Viewport::default();
        let bounds = scene.bounds();
        view.measure(frame);
        view.fit(bounds);
        if let Some((center, scale)) = camera {
            view.set_camera(center, scale);
        }
        ensure_mesh(None, &view, &view.cache, scene, frame);
        let cache = view.cache.take().expect("mesh initialized");
        debug_assert!(cache.stream.is_none() && !cache.failed);
        Prepared {
            frame,
            bounds,
            camera,
            cache,
        }
    }
}

impl Viewport {
    /// Install a worker's fitted view for a newly opened document.
    pub fn adopt(&mut self, prepared: Prepared) {
        self.measure(prepared.frame);
        self.fit(prepared.bounds);
        if let Some((center, scale)) = prepared.camera {
            self.set_camera(center, scale);
        }
        self.stats.set(Default::default());
        self.cache.replace(Some(prepared.cache));
    }
}

/// Choose tessellation overscan margin: whole-board (`INFINITY`) up to ~3.5× fit zoom so panning
/// never triggers a CPU rebuild, and generous 1.5× viewport overscan at deep zoom.
fn choose_margin(scene: &Scene, t: Transform, size: XY) -> f64 {
    if let Some([l, u, r, d]) = scene.bounds {
        let bw = (r - l).abs() * t.scale;
        let bh = (d - u).abs() * t.scale;
        if bw <= size[0].max(1.0) * 3.5 && bh <= size[1].max(1.0) * 3.5 {
            return f64::INFINITY;
        }
    }
    (size[0].max(size[1]) * 1.5).max(MARGIN)
}

fn ensure_mesh(
    executor: Option<&gpui::BackgroundExecutor>,
    view: &Viewport,
    slot: &std::cell::RefCell<Option<Cache>>,
    scene: &Scene,
    frame: Rect,
) {
    let _span = crate::profiler::scope("paint", "ensure_mesh");
    let t = view.transform().moved(scene.shift);
    let [x, y, width, height] = frame;
    let mut slot = slot.borrow_mut();
    if let Some(c) = slot.as_mut() {
        follow(&mut c.scene.travel, scene, std::iter::once(&mut c.mesh.transform).chain(c.previous.as_mut().map(|m| &mut m.transform)));
        c.receive();
    }
    let interactive = executor.is_some();
    let usable = slot.as_ref().is_some_and(|c| {
        if !c.matches(scene) {
            return false;
        }
        if c.mesh.covers(t, frame, scene) {
            return true;
        }
        // Interactive GPU-zoom octave fast path: keep scaling the GPU-resident mesh smoothly
        // within [ZOOM_MIN, ZOOM_MAX] with zero CPU re-tessellation, and never kill an in-flight
        // background stream on every trackpad tick while it is already building this octave.
        if interactive && !c.failed && c.mesh.covers_zoomed(t, frame, scene) {
            return true;
        }
        false
    });
    if !usable {
        let mut span = crate::profiler::scope("paint", "mesh_build");
        span.arg("items", scene.items.len());
        let mut transform = Transform {
            scale: t.scale,
            offset: [t.offset[0] - x, t.offset[1] - y],
            flipped: t.flipped,
        };
        let mut size = [width, height];
        let mut margin = choose_margin(scene, t, size);
        let mut reuse = Vec::new();
        let mut tiles = None;
        let mut was = None;
        // The last picture stays up while a layer or a class is being switched, too.
        let previous = slot.take().and_then(|c| {
            if c.same_source(scene) && !c.failed && c.stream.is_none() && c.mesh.covers(t, frame, scene) {
                transform = c.mesh.transform;
                size = c.mesh.size;
                margin = c.mesh.margin;
                tiles = c.mesh.tiles;
                reuse = c.reuse(scene);
                // The lists of it only: what it draws stays where it is.
                was = Some(Mesh { chunks: c.mesh.chunks.clone(), blocks: c.mesh.blocks.clone(), ..c.mesh });
            }
            if c.mesh.transform.flipped == t.flipped {
                c.retire(scene)
            } else {
                None
            }
        });
        let dirty = if reuse.is_empty() {
            scene.items.len()
        } else {
            scene
                .revisions
                .iter()
                .zip(&reuse)
                .filter(|(_, batch)| batch.is_none())
                .map(|(run, _)| run.range.len())
                .sum()
        };
        let mut mesh = Mesh {
            transform,
            size,
            margin,
            tiles: tiles.or_else(|| Tiles::over(scene, transform, clip(size, margin), tiles::is_large(scene.items.iter().map(|i| &i.shape)))),
            chunks: Vec::new(),
            blocks: Vec::new(),
        };
        let base = Scene {
            document: scene.document.clone(),
            revisions: scene.revisions.clone(),
            items: scene.items.clone(),
            boxes: scene.boxes.clone(),
            bounds: scene.bounds,
            hidden: scene.hidden.clone(),
            classes: scene.classes.clone(),
            nets: scene.nets.clone(),
            veiled: scene.veiled,
            colors: scene.colors.clone(),
            via_color: scene.via_color,
            th_pad_color: scene.th_pad_color,
            layer_alpha: scene.layer_alpha.clone(),
            high_contrast: scene.high_contrast,
            active_layer: scene.active_layer,
            sketch: scene.sketch,
            net_color_mode: scene.net_color_mode,
            net_colors: scene.net_colors.clone(),
            copper_layers: scene.copper_layers.clone(),
            zone_display: scene.zone_display,
            keep_fills: scene.keep_fills,
            ..Scene::default()
        };
        let stream = if dirty > CHUNK {
            Some(stream_mesh(executor, base.clone(), &mut mesh, reuse, was.as_ref()))
        } else {
            reuse.resize(base.revisions.len(), None);
            let plan = Mesh::plan(&reuse, was.as_ref());
            tessellate(&base, transform, clip(size, margin), mesh.tiles, reuse, |paths, _| {
                mesh.chunks.push(paths);
                true
            });
            mesh.blocks = plan.into_iter().map(|(chunks, drawn)| Block {
                drawn: drawn.unwrap_or_else(|| Arc::new(assemble(mesh.chunks[chunks.clone()].iter().map(|c| &**c), 1))),
                chunks,
            }).collect();
            None
        };
        // Cache identity and colour state only. Retaining coordinates here
        // would force a deep clone on each Arc::make_mut during live edits.
        *slot = Some(Cache {
            scene: Scene {
                document: base.document,
                revisions: base.revisions,
                hidden: base.hidden,
                veiled: base.veiled,
                colors: base.colors,
                via_color: base.via_color,
                th_pad_color: base.th_pad_color,
                layer_alpha: base.layer_alpha,
                high_contrast: base.high_contrast,
                active_layer: base.active_layer,
                sketch: base.sketch,
                net_color_mode: base.net_color_mode,
                net_colors: base.net_colors,
                copper_layers: base.copper_layers,
                zone_display: base.zone_display,
                keep_fills: base.keep_fills,
                travel: scene.travel,
                ..Scene::default()
            },
            mesh,
            previous: previous.filter(|_| stream.is_some()),
            stream,
            unsent: vec![],
            settling: 0,
            failed: false,
        });
    }
    let cache = slot.as_mut().unwrap();
    cache.receive();
}

/// Lock-free snapshot of the active canvas frame for the Unreal-style top-bar stat counter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LivePerfStats {
    pub items: u64,
    pub draws: u64,
    pub verts: u64,
    pub paint_us: u64,
    pub present_us: u64,
    pub frames: u64,
}

static LIVE_ITEMS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LIVE_DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LIVE_VERTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LIVE_PAINT_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LIVE_PRESENT_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LIVE_FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Latest canvas frame telemetry (zero-overhead relaxed atomic reads).
pub fn live_perf_stats() -> LivePerfStats {
    use std::sync::atomic::Ordering::Relaxed;
    LivePerfStats {
        items: LIVE_ITEMS.load(Relaxed),
        draws: LIVE_DRAWS.load(Relaxed),
        verts: LIVE_VERTS.load(Relaxed),
        paint_us: LIVE_PAINT_US.load(Relaxed),
        present_us: LIVE_PRESENT_US.load(Relaxed),
        frames: LIVE_FRAMES.load(Relaxed),
    }
}

static PROFILE_GPU: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var_os("KB_PROFILE_GPU").is_some());

pub(super) fn draw(w: &mut Window, cx: &gpui::App, view: &Viewport, scene: &Scene, frame: Rect, background: u32, light: bool) {
    let start = std::time::Instant::now();
    let prof = *PROFILE_GPU;
    let mut frame_span = crate::profiler::scope("paint", "paint_frame");
    let span = crate::profiler::scope("paint", "grid");
    let mut batch = Batch::default();
    if scene.veiled & super::class::GRID == 0 {
        batch.grid(view, frame, light, scene.grid_colors);
    }
    let t = view.transform();
    let [x, y, width, height] = frame;
    geometry(&mut batch, scene, t, [x, y, x + width, y + height], false,
        scene.worksheet.iter().map(|i| (i, i.bounds())));
    batch.flush();
    let grid_paths = if prof { batch.paths.len() } else { 0 };
    let grid_verts = if prof { batch.vertices() } else { 0 };
    batch.paint(w, [0.; 2]);
    batch.clear_paths();
    drop(span);
    let t_grid = std::time::Instant::now();
    // The paper stays where it is when all of the document was moved.
    let page = t;
    let t = page.moved(scene.shift);
    for picture in scene.logos.iter() { picture.paint(w, page, frame); }
    for picture in scene.own_prints() { picture.paint(w, t, frame); }
    super::pictures::forget(w, &view.prints, &[&scene.logos, &scene.pictures]);
    let miss_reason: &'static str = if prof {
        match view.cache.borrow().as_ref() {
            None => "empty",
            Some(c) if !c.same_document(scene) => "doc",
            Some(c) if !c.same_source(scene) => "source",
            Some(c) if !std::sync::Arc::ptr_eq(&scene.revisions, &c.scene.revisions) => "revs",
            Some(c) if c.mesh.covers(t, frame, scene) => "hit",
            Some(c) if !c.failed && c.mesh.covers_zoomed(t, frame, scene) => "gpu_zoom",
            Some(c) if (t.scale / c.mesh.transform.scale - 1.0).abs() > 1e-12 => "zoom_miss",
            Some(_) => "pan_miss",
        }
    } else {
        ""
    };
    ensure_mesh(Some(cx.background_executor()), view, &view.cache, scene, frame);
    let t_ensure = std::time::Instant::now();
    let mut span = crate::profiler::scope("paint", "mesh_paint");
    let mut slot = view.cache.borrow_mut();
    let cache = slot.as_mut().unwrap();
    cache.send(w);
    let (mut mesh_chunks, mut mesh_paths, mut mesh_verts, mut mesh_zoom, mut using_prev) = (0usize, 0usize, 0usize, 1.0f64, false);
    // Avoid submitting a nearly full mesh twice on consecutive frames.
    // Keep the previous picture during edits, but allow progressive display
    // on slow opens after the typical board's first-frame budget.
    if let Some(previous) = &cache.previous {
        using_prev = true;
        if prof {
            mesh_chunks = previous.chunks.len();
            mesh_zoom = previous.placement(t).0;
        }
        Seen { paths: mesh_paths, vertices: mesh_verts } = paint_mesh(w, &view.board, previous, None, scene, t, frame, background, light);
    } else if cache
        .stream
        .as_ref()
        .is_none_or(|s| s.started.elapsed().as_millis() >= 50)
    {
        if prof {
            mesh_chunks = cache.mesh.chunks.len();
            mesh_zoom = cache.mesh.placement(t).0;
        }
        Seen { paths: mesh_paths, vertices: mesh_verts } = paint_mesh(w, &view.board, &cache.mesh, cache.whole(), scene, t, frame, background, light);
    }
    span.arg("calls", mesh_paths);
    span.arg("verts", mesh_verts);
    drop(span);
    let t_mesh = std::time::Instant::now();
    let mut complete = cache.stream.is_none() && cache.previous.is_none() && !cache.failed;
    let streaming = cache.stream.is_some();
    let unsent_chunks = cache.unsent.len();
    drop(slot);
    match &scene.review {
        None => drop(view.review.take()),
        Some(review) => {
            batch.rect(review.veil(background), [x, y, x + width, y + height]);
            batch.flush();
            batch.paint(w, [0.; 2]);
            batch.clear_paths();
            let shown = review.visible(scene);
            ensure_mesh(Some(cx.background_executor()), view, &view.review, &shown, frame);
            let mut slot = view.review.borrow_mut();
            let cache = slot.as_mut().unwrap();
            cache.send(w);
            complete &= cache.stream.is_none() && cache.previous.is_none() && !cache.failed;
            // A schematic has thin strokes on bare paper. A board has
            // solid copper and dark pad labels that need bright fills.
            let (mesh, whole) = cache.previous.as_ref().map_or((&cache.mesh, cache.whole()), |last| (last, None));
            paint_mesh(w, &view.review_board, mesh, whole, &shown, t, frame, background, light && scene.nets.is_empty());
        }
    }

    let t_before_labels = std::time::Instant::now();
    let label_verts = paint_net_labels(w, view, scene, t, frame, light);
    let t_labels = std::time::Instant::now();
    let (sel_paths, sel_verts) = paint_selection_and_carry(w, view, scene, t, frame, light);
    let mut span = crate::profiler::scope("paint", "overlays");
    let t = page;
    overlays_inner(&mut batch, scene, t, frame, false, light, false);
    let t_overlays = std::time::Instant::now();
    // KiCad marks the origins with a cross in a circle, one of them slanted. None at the page's corner.
    let grid = view.grid_at != [0.; 2] && scene.veiled & super::class::GRID == 0;
    let ink = if light { 0x50646eff } else { 0xb4c3cdff };
    for (at, color, slant) in [(view.grid_at, ink, true)].into_iter().filter(|_| grid).chain([(view.drill_at, 0xd23c3cff, false)].into_iter().filter(|m| m.0 != [0.; 2])) {
        let [a, b] = t.project(at);
        if a < x - 20. || a > x + width + 20. || b < y - 20. || b > y + height + 20. {
            continue;
        }
        batch.arc(color, [a, b], 9., 0., 360., 1.25);
        let (u, v) = if slant { (9., 9.) } else { (13., 0.) };
        batch.line(color, [a - u, b - v], [a + u, b + v], 1.25);
        batch.line(color, [a - v, b + u], [a + v, b - u], 1.25);
    }
    if let Some(shown) = view.display_cursor().filter(|_| view.force_cursor || view.tool_active) {
        let [a, b] = t.project(shown).map(f64::floor);
        let color = if light { 0x164f63c0 } else { 0xcbf1ffa0 };
        match view.crosshair {
            super::CrosshairMode::Small => {
                // KiCad 17.4 opengl_gal.cpp / cairo_gal.cpp: 80 px across (±40 px).
                batch.rect(color, [a - 40., b, a + 41., b + 1.]);
                batch.rect(color, [a, b - 40., a + 1., b + 41.]);
            }
            super::CrosshairMode::Full => {
                batch.rect(color, [x, b, x + width, b + 1.]);
                batch.rect(color, [a, y, a + 1., y + height]);
            }
            super::CrosshairMode::Diag45 => {
                let span = width.max(height).max(1.);
                batch.line(color, [a - span, b - span], [a + span, b + span], 1.);
                batch.line(color, [a - span, b + span], [a + span, b - span], 1.);
            }
        }
    }
    batch.flush();
    let over_paths = batch.paths.len();
    let over_verts = if prof { batch.vertices() } else { 0 };
    batch.paint(w, [0.; 2]);
    span.arg("calls", over_paths);
    drop(span);
    let submitted = std::time::Instant::now();
    let (draws, verts) = ((mesh_paths + sel_paths + over_paths) as u64, (mesh_verts + label_verts + sel_verts) as u64);
    if crate::profiler::active() {
        let labels = view.labels.borrow().as_ref().map_or(0, |c| c.batch.paths.len());
        crate::profiler::counter("paint", "paint_path_zoomed_calls", (mesh_paths + sel_paths + labels) as f64);
        frame_span.arg("items", scene.items.len());
        frame_span.arg("draws", draws as usize);
        frame_span.arg("verts", verts as usize);
    }
    drop(frame_span);
    {
        use std::sync::atomic::Ordering::Relaxed;
        LIVE_ITEMS.store(scene.items.len() as u64, Relaxed);
        LIVE_DRAWS.store(draws, Relaxed);
        LIVE_VERTS.store(verts, Relaxed);
        LIVE_PAINT_US.store((submitted - start).as_micros() as u64, Relaxed);
        LIVE_FRAMES.fetch_add(1, Relaxed);
    }
    let last = view.stats.get();
    let frame = last.frames + 1;
    let total_airwires = scene.airwires.len();
    let scale = t.scale;
    view.stats.set(super::FrameStats {
        submitted: Some(submitted),
        paint_time: submitted - start,
        complete,
        frames: frame,
        items: scene.items.len(),
        ..last
    });
    let stats = std::rc::Rc::downgrade(&view.stats);
    let (items, selected) = (scene.items.len() as u64, scene.selected.len() as u64);
    w.after_present(move |_, _| {
        crate::profiler::record_frame_stats(draws, verts, items, selected, 0, (submitted - start).as_micros() as u64, submitted.elapsed().as_micros() as u64);
        if let Some(stats) = stats.upgrade() {
            let presented = std::time::Instant::now();
            LIVE_PRESENT_US.store(presented.saturating_duration_since(submitted).as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
            let mut latest = stats.get();
            latest.record_present(frame, presented);
            if prof {
                let dt_ms = latest.present_interval.map_or(0.0, |d| d.as_secs_f64() * 1000.0);
                eprintln!(
                    "canvas frame {frame} dt={dt_ms:.1}ms complete={} mesh={miss_reason} prev={using_prev} stream={streaming} unsent={unsent_chunks} scale={scale:.2} z={mesh_zoom:.3} | paint={:.2}ms (grid={:.2}ms/{grid_paths}p/{grid_verts}v ensure={:.2}ms mesh={:.2}ms/{mesh_chunks}c/{mesh_paths}p/{mesh_verts}v labels={:.2}ms/{label_verts}v over={:.2}ms/{total_airwires}aw/{over_paths}p/{over_verts}v submit={:.2}ms) present={:.2}ms",
                    latest.complete,
                    (submitted - start).as_secs_f64() * 1000.0,
                    (t_grid - start).as_secs_f64() * 1000.0,
                    (t_ensure - t_grid).as_secs_f64() * 1000.0,
                    (t_mesh - t_ensure).as_secs_f64() * 1000.0,
                    (t_labels - t_before_labels).as_secs_f64() * 1000.0,
                    (t_overlays - t_labels).as_secs_f64() * 1000.0,
                    (submitted - t_overlays).as_secs_f64() * 1000.0,
                    (presented - submitted).as_secs_f64() * 1000.0,
                );
            }
            stats.set(latest);
        }
    });
}

/// The view's triangles made to fit the scene as a paint does, but all of it before it returns. How long that took,
/// the shapes that were made again, and whether a window does it on other threads.
#[cfg(test)]
pub(crate) fn profile_mesh(scene: &Scene, view: &Viewport, frame: Rect) -> (std::time::Duration, usize, bool) {
    let made = || view.cache.borrow().as_ref().map(|c| c.mesh.chunks.clone()).unwrap_or_default();
    let was: std::collections::HashSet<_> = made().iter().map(Arc::as_ptr).collect();
    let kept = made();
    let began = std::time::Instant::now();
    ensure_mesh(None, view, &view.cache, scene, frame);
    let took = began.elapsed();
    drop(kept);
    let shapes = scene.revisions.iter().zip(made()).filter(|(_, c)| !was.contains(&Arc::as_ptr(c))).map(|(run, _)| run.range.len()).sum();
    (took, shapes, shapes > CHUNK)
}
#[cfg(test)]
pub(crate) fn profile_overlays(scene: &Scene, view: &Viewport, frame: Rect) -> (usize, usize) {
    let t = view.transform();
    let cached = ensure_selection_cache(view, scene, t.moved(scene.shift), frame, false);
    let (mut paths, mut verts) = (0usize, 0usize);
    if cached {
        let slot = view.selection.borrow();
        let cache = slot.as_ref().unwrap();
        if shows_standing(scene) {
            paths += cache.sel_batch.paths.len();
            verts += cache.sel_batch.vertices();
        }
        for (path, _) in cache.in_hand(bulk_carry(scene)).filter(|_| scene.carry.is_some()) {
            paths += 1;
            verts += path.vertex_count();
        }
    }
    let mut b = Batch::default();
    overlays_inner(&mut b, scene, t, frame, false, false, false);
    b.flush();
    (paths + b.paths.len(), verts + b.vertices())
}

fn overlays(batch: &mut Batch, scene: &Scene, t: Transform, frame: Rect, picture: bool, light: bool) {
    overlays_inner(batch, scene, t, frame, picture, light, true);
}

fn overlays_inner(batch: &mut Batch, scene: &Scene, t: Transform, [x, y, width, height]: Rect, picture: bool, light: bool, draw_selection: bool) {
    // Where the document is shown, as opposed to what tools and people show on it.
    let page = t;
    let t = page.moved(scene.shift);
    if let Some(plan) = scene.plan.as_ref().filter(|_| scene.review.is_none()) {
        super::plan::draw(batch, plan, t, [x, y, x + width, y + height]);
        batch.flush();
    }
    let planned = batch.paths.len();
    let badges = super::presence::layout(&scene.presence, page, [x, y, width, height]);
    for badge in &badges {
        let [a, b, r, d] = badge.region;
        let color = (badge.color & 0xffffff00) | if badge.active { 0xdb } else { 0xa0 };
        let step = if badge.active { f64::INFINITY } else { 10. };
        // Clip each edge before dashing. Only draw true boundaries, even
        // when a high zoom puts the other corners far outside the viewport.
        for row in [b, d] {
            if row < y || row > y + height {
                continue;
            }
            let mut left = a.max(x);
            while left < r.min(x + width) {
                let end = if badge.active { r } else { left + 6. };
                batch.rect(color, [left, row, end.min(r).min(x + width), row + 1.5]);
                left += step;
            }
        }
        for col in [a, r] {
            if col < x || col > x + width {
                continue;
            }
            let mut top = b.max(y);
            while top < d.min(y + height) {
                let end = if badge.active { d } else { top + 6. };
                batch.rect(color, [col, top, col + 1.5, end.min(d).min(y + height)]);
                top += step;
            }
        }
    }
    geometry(batch, scene, t, [x, y, x + width, y + height], false, scene.unseen.iter().map(|i| (i, i.bounds())));
    // Draw transient probes below local selection. Skip overlaps so translucent pours
    // are only highlighted once, and leave the cached board geometry alone.
    if let Some(probe) = &scene.probe {
        let (held, lit_held) = (scene.held(&scene.selected), scene.held(&scene.highlighted));
        let items = probe.indices.iter().copied().filter_map(|i| {
            let item = scene.items.get(i)?;
            if scene.veils(i) || held.has(i, item) || scene.stands_out_held(i, item, &lit_held) {
                return None;
            }
            Some((item, scene.boxes[i]))
        });
        shapes(batch, scene, t, [x, y, x + width, y + height], (true, false), items);
    }
    // Selection and highlight changes must not invalidate board geometry.
    if draw_selection && (!scene.selected.is_empty() || !scene.highlighted.is_empty() || !scene.lit_nets.is_empty()) {
        for (i, lit, chosen) in standing(scene) {
            shapes(batch, scene, t, [x, y, x + width, y + height], (lit, chosen), std::iter::once((&scene.items[i], scene.boxes[i])));
        }
    }
    if scene.review.is_none() {
        let show_global = scene.veiled & super::class::RATSNEST == 0;
        let has_local = !scene.local_ratsnest_ids.is_empty();
        let show_guides = show_global && !scene.guides.is_empty();
        if show_global || has_local || show_guides {
            let across = width;
            let mut wire = |[a, b]: [XY; 2], t: Transform, color, width, curved| {
                if curved {
                    let (p0, pc, p3) = curved_airwire_control(a, b, t);
                    let min_x = p0[0].min(pc[0]).min(p3[0]);
                    let max_x = p0[0].max(pc[0]).max(p3[0]);
                    let min_y = p0[1].min(pc[1]).min(p3[1]);
                    let max_y = p0[1].max(pc[1]).max(p3[1]);
                    if max_x >= x && min_x <= x + across && max_y >= y && min_y <= y + height {
                        let pts = (0..=8).map(|i| cubic_point(p0, pc, pc, p3, i as f64 / 8.));
                        batch.strokes(color, pts, width);
                    }
                } else {
                    let ([a, b], [c, d]) = (t.project(a), t.project(b));
                    if a.max(c) >= x && a.min(c) <= x + across && b.max(d) >= y && b.min(d) <= y + height {
                        batch.line(color, [a, b], [c, d], width);
                    }
                }
            };
            if show_global || has_local {
                let vis_mask = visible_copper_mask(scene);
                let visible_only = scene.ratsnest_mode == super::RatsnestMode::Visible;
                for (i, &w) in scene.airwires.iter().enumerate() {
                    let meta = scene.airwire_meta.get(i).copied().unwrap_or(super::AirwireMeta {
                        layers: [u64::MAX; 2],
                        owners: [0; 2],
                        pads: [0; 2],
                        net: 0,
                    });
                    let visible_ok = !visible_only
                        || (meta.layers[0] & vis_mask != 0 && meta.layers[1] & vis_mask != 0);
                    let toggled = has_local
                        && meta.pads.iter().any(|id| *id != 0 && scene.local_ratsnest_ids.contains(id));
                    if visible_ok && (show_global ^ toggled) {
                        let color = if scene.net_color_mode != super::NetColorMode::Off && meta.net != 0 {
                            scene.net_colors.get(&meta.net).map(|&c| (c & 0xffffff00) | 0xd8).unwrap_or(0xe6fbffd8)
                        } else {
                            0xe6fbffd8
                        };
                        wire(w, t, color, 1.2, scene.curved_ratsnest);
                    }
                }
            }
            if show_guides {
                scene.guides.iter().for_each(|w| wire(*w, page, 0xffffffff, 2., false));
            }
        }
    }
    if scene.draw_bounding_boxes {
        // Match KiCad `pcb_painter.cpp:941-955`: one enclosing box per logical item ID
        // (red when selected, magenta for footprints, grey otherwise) plus one box per visible
        // pad piece ID (red when selected, grey otherwise).
        let mut by_id: std::collections::HashMap<u64, ([f64; 4], bool)> = std::collections::HashMap::new();
        for (i, (&[l, u, h, v], item)) in scene.boxes.iter().zip(scene.items.iter()).enumerate() {
            if !scene.shows(i) || item.id == 0 {
                continue;
            }
            let cls = scene.classes.get(i).copied().unwrap_or(0);
            let is_fp = cls & (super::class::FRONT | super::class::BACK) != 0;
            by_id
                .entry(item.id)
                .and_modify(|(b, fp)| {
                    b[0] = b[0].min(l);
                    b[1] = b[1].min(u);
                    b[2] = b[2].max(h);
                    b[3] = b[3].max(v);
                    *fp |= is_fp;
                })
                .or_insert(([l, u, h, v], is_fp));
        }
        let mut by_pad: std::collections::HashMap<u64, [f64; 4]> = std::collections::HashMap::new();
        for &(shape_idx, piece_id) in scene.pieces.iter() {
            let idx = shape_idx as usize;
            if !crate::engine::is_pad(piece_id) || !scene.shows(idx) {
                continue;
            }
            let Some(&[l, u, h, v]) = scene.boxes.get(idx) else { continue };
            by_pad
                .entry(piece_id)
                .and_modify(|b| {
                    b[0] = b[0].min(l);
                    b[1] = b[1].min(u);
                    b[2] = b[2].max(h);
                    b[3] = b[3].max(v);
                })
                .or_insert([l, u, h, v]);
        }
        let mut draw_box = |[l, u, h, v]: [f64; 4], color: u32| {
            let p00 = t.project([l, u]);
            let p10 = t.project([h, u]);
            let p11 = t.project([h, v]);
            let p01 = t.project([l, v]);
            let bx0 = p00[0].min(p10[0]);
            let bx1 = p00[0].max(p10[0]);
            let by0 = p00[1].min(p01[1]);
            let by1 = p00[1].max(p01[1]);
            if bx0 > x + width + 1. || bx1 < x - 1. || by0 > y + height + 1. || by1 < y - 1. {
                return;
            }
            batch.strokes(color, [p00, p10, p11, p01, p00].into_iter(), 1.0);
        };
        for (id, (b, is_fp)) in by_id {
            let color = if scene.selected.contains(&id) {
                0xff3030ff
            } else if is_fp {
                0xff40ffff
            } else {
                0xb0b0b0cc
            };
            draw_box(b, color);
        }
        for (pad_id, b) in by_pad {
            let color = if scene.selected.contains(&pad_id) { 0xff3030ff } else { 0xb0b0b0cc };
            draw_box(b, color);
        }
    }
    // Highlight individually selected or highlighted table cells (fill + crisp border).
    if !scene.cell_boxes.is_empty() && (!scene.selected.is_empty() || !scene.highlighted.is_empty()) {
        let mut cell_items: Vec<super::Item> = Vec::new();
        let edge_w = (2.0 / t.scale).max(0.05);
        for &(cid, corners) in scene.cell_boxes.iter() {
            let sel = scene.selected.contains(&cid);
            let lit = !sel && scene.highlighted.contains(&cid);
            if !sel && !lit {
                continue;
            }
            let (fill_c, edge_c) = if sel { (0xffe26a40, 0xffe26aff) } else { (0x48fff338, 0x48fff3ff) };
            cell_items.push(super::Item {
                id: 0,
                layer: -1,
                color: fill_c,
                shape: Shape::Polygon(corners.into(), 0.0),
            });
            for k in 0..4 {
                cell_items.push(super::Item {
                    id: 0,
                    layer: -1,
                    color: edge_c,
                    shape: Shape::Line(corners[k], corners[(k + 1) % 4], edge_w),
                });
            }
        }
        if !cell_items.is_empty() {
            geometry(
                batch,
                scene,
                t,
                [x, y, x + width, y + height],
                false,
                cell_items.iter().map(|i| (i, i.bounds())),
            );
        }
    }
    let t = page;
    geometry(
        batch,
        scene,
        t,
        [x, y, x + width, y + height],
        false,
        scene.overlay.iter().map(|i| (i, i.bounds())),
    );
    // Editor ink goes on paper. Badges and callout text below have their
    // own opaque dark plates and keep the actor / net colour.
    if light {
        batch.flush();
        for ((_, color), &is_fill) in batch.paths[planned..].iter_mut().zip(&batch.fills[planned..]) {
            *color = match *color {
                0x10161eff => 0xffffffff, // selected pad number
                0xffffffff => 0x163e62ff, // routing guides
                0xffe26aff => 0xad4c00ff,
                CHOSEN_HOLE => 0x6b2c00ff,
                LIT_HOLE => 0x0d3b38ff,
                _ if is_fill => paper_fill(*color),
                _ => paper_ink(*color),
            };
        }
    }
    for badge in badges {
        let [a, b, r, d] = badge.rect;
        batch.rect(0x111c29f8, badge.rect);
        batch.rect(badge.color, [a, b, a + 2., d]);
        if badge.active {
            batch.disk(badge.color, [a + 9., b + 10.], 3.);
        } else {
            batch.arc(badge.color, [a + 9., b + 10.], 3., 0., 360., 1.);
        }
        batch.text(
            badge.color,
            [(a + r + 10.) * 0.5, b + 10.],
            &badge.label,
            9.,
            0.,
        );
    }
    let markers = scene.review.as_ref().is_none_or(|r| r.markers) && scene.veiled & super::class::MARKERS == 0;
    for marker in scene.markers.iter().filter(|_| markers) {
        let [a, b] = t.project(marker.at);
        if a < x - 10. || a > x + width + 10. || b < y - 10. || b > y + height + 10. {
            continue;
        }
        batch.arc(0x10161eff, [a, b], 7., 0., 360., 4.);
        batch.arc(marker.color, [a, b], 7., 0., 360., 2.);
        batch.disk(marker.color, [a, b], 2.);
    }
    // Host review markers (SetHostMarkers): fixed screen-size halo + ring + dot in host colours,
    // independent of DRC/ERC markers and `class::MARKERS` (KiCad `host_markers_item.cpp`).
    for marker in &scene.host_markers {
        let [a, b] = t.project(marker.at);
        if a < x - 14. || a > x + width + 14. || b < y - 14. || b > y + height + 14. {
            continue;
        }
        batch.disk((marker.color & 0xffffff00) | 0x38, [a, b], 9.);
        batch.arc(marker.color, [a, b], 9., 0., 360., 2.5);
        batch.disk(marker.color, [a, b], 3.);
    }
    if let Some(review) = &scene.review {
        super::review::notes(batch, review, t, [x, y, x + width, y + height], picture);
    }
}

use super::{Shape, view::Transform};
use std::f64::consts::{PI, TAU};

fn rotate([x, y]: XY, (s, c): (f64, f64), [a, b]: XY) -> XY {
    [a + c * x - s * y, b + s * x + c * y]
}
fn segments(r: f64) -> usize {
    // Keep chord sagitta below about a quarter pixel at ordinary zoom.
    ((PI * (2. * r).sqrt()).ceil() as usize).clamp(12, 2048)
}
/// How far `p` is from the line from `a` to `b`.
fn off(p: XY, a: XY, b: XY) -> f64 {
    let ([u, v], [x, y]) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let len = u * u + v * v;
    let k = if len > 0. { ((x * u + y * v) / len).clamp(0., 1.) } else { 0. };
    (x - k * u).hypot(y - k * v)
}
fn disk([x, y]: XY, r: f64) -> Vec<XY> {
    // Few corners for a dot, as large as the circle: one with less in it looks fainter. Off by 0.11 pixels at most.
    let (n, r) = match r {
        _ if r < 0.434 => (4, r * 1.2533),
        _ if r < 1.1 => (6, r * 1.0996),
        _ if r < 2. => (8, r * 1.0539),
        _ => (segments(r), r),
    };
    let corner = |i| {
        let (s, c) = (TAU * i as f64 / n as f64).sin_cos();
        [x + c * r, y + s * r]
    };
    (0..n).map(corner).collect()
}
/// A line with round ends as one outline: half a circle round each end.
fn capsule(a: XY, b: XY, r: f64) -> Vec<XY> {
    let half = if r < 1.5 { 4 } else { segments(r).div_ceil(2) };
    let from = (b[1] - a[1]).atan2(b[0] - a[0]) - PI * 0.5;
    let corner = |[x, y]: XY, from: f64, i: usize| {
        let (s, c) = (from + PI * i as f64 / half as f64).sin_cos();
        [x + c * r, y + s * r]
    };
    (0..=half).map(|i| corner(b, from, i)).chain((0..=half).map(|i| corner(a, from + PI, i))).collect()
}
/// The triangles that `gpui::PathBuilder::fill` makes of this contour, one by one. None where it fails.
fn fill(pts: &[XY], mut each: impl FnMut([lyon::math::Point; 3])) {
    use lyon::tessellation::{BuffersBuilder, FillOptions, FillTessellator, FillVertex, VertexBuffers};
    let mut path = lyon::path::Path::builder().with_svg();
    path.move_to(screen(pts[0]).into());
    for &p in &pts[1..] {
        path.line_to(screen(p).into());
    }
    path.close();
    let mut all: VertexBuffers<lyon::math::Point, u16> = VertexBuffers::new();
    if FillTessellator::new().tessellate_path(&path.build(), &FillOptions::default(), &mut BuffersBuilder::new(&mut all, |v: FillVertex| v.position())).is_ok() {
        all.indices.chunks_exact(3).for_each(|t| each([t[0], t[1], t[2]].map(|i| all.vertices[i as usize])));
    }
}

/// The triangles of a pour about a point within it, in micrometres: a tenth of one is as near as Lyon tells points apart.
struct Pour {
    about: XY,
    /// Those of a pour that was moved are the same about its own first point, so the two share them.
    triangles: Triangles,
}
type Triangles = Arc<Vec<[[f32; 2]; 3]>>;
/// From this many points on, the triangles of a pour are kept: they take longer to find than to draw, and the same are
/// drawn with the board, when it is selected, and when its net is lit.
const POUR: usize = 512;
/// No more triangles than this are kept for all pours together, which is 96 MB.
const POURED: usize = 4 << 20;

/// How many points a contour has, and a hash of where they are from the first.
type Outline = (usize, u64);
/// The triangles of an outline wherever it lies.
struct Poured {
    /// Every point from the first, in whole nanometres as boards have them. The sums that move a board are off by
    /// far less, and a hash alone could take one pour for another.
    from_first: Arc<[[i32; 2]]>,
    triangles: Triangles,
    used: u64,
}
#[derive(Default)]
struct Pours {
    /// By the place of the points in memory, which is not another's while there is a reference to them.
    at: std::collections::HashMap<usize, (std::sync::Weak<[XY]>, Arc<Pour>)>,
    /// By the outline. These outlive the points: an edit that moves a pour makes a scene with other points.
    outlines: std::collections::HashMap<Outline, Poured>,
    clock: u64,
}
static POURS: std::sync::LazyLock<Mutex<Pours>> = std::sync::LazyLock::new(Mutex::default);

impl Pours {
    fn get(&self, key: usize) -> Option<Arc<Pour>> {
        self.at.get(&key).filter(|p| p.0.strong_count() > 0).map(|p| p.1.clone())
    }
    /// The triangles of an outline that may be this one.
    fn like(&mut self, outline: Outline) -> Option<(Arc<[[i32; 2]]>, Triangles)> {
        self.clock += 1;
        let poured = self.outlines.get_mut(&outline)?;
        poured.used = self.clock;
        Some((poured.from_first.clone(), poured.triangles.clone()))
    }
    /// Makes room for `new` more triangles within `most`. What is still drawn stays, and of the rest what was used
    /// last, so that a board with more than fits does not push out its own pours in turn.
    fn room(&mut self, new: usize, most: usize) -> bool {
        self.at.retain(|_, p| p.0.strong_count() > 0);
        let mut all = self.outlines.values().map(|p| p.triangles.len()).sum::<usize>();
        if all + new <= most {
            return true;
        }
        let drawn: std::collections::HashSet<_> = self.at.values().map(|p| Arc::as_ptr(&p.1.triangles)).collect();
        let mut idle: Vec<_> = self.outlines.iter().filter(|(_, p)| !drawn.contains(&Arc::as_ptr(&p.triangles))).map(|(k, p)| (p.used, *k)).collect();
        idle.sort_unstable();
        for (_, outline) in idle {
            all -= self.outlines.remove(&outline).map_or(0, |p| p.triangles.len());
            if all + new <= most {
                return true;
            }
        }
        false
    }
    fn keep(&mut self, points: &Arc<[XY]>, outline: Outline, from_first: Arc<[[i32; 2]]>, pour: &Arc<Pour>, most: usize) {
        let known = self.outlines.get(&outline).is_some_and(|p| Arc::ptr_eq(&p.triangles, &pour.triangles));
        if !known {
            // Another with the same hash makes way.
            self.outlines.remove(&outline);
            if !self.room(pour.triangles.len(), most) {
                return;
            }
            self.clock += 1;
            self.outlines.insert(outline, Poured { from_first, triangles: pour.triangles.clone(), used: self.clock });
        }
        self.at.insert(Arc::as_ptr(points) as *const XY as usize, (Arc::downgrade(points), pour.clone()));
    }
}

fn from_first(points: &[XY]) -> (Outline, Arc<[[i32; 2]]>) {
    let [x, y] = points[0];
    let nm = |v: f64| (v * 1e6).round() as i32;
    let all: Arc<[[i32; 2]]> = points.iter().map(|p| [nm(p[0] - x), nm(p[1] - y)]).collect();
    let hash = all.iter().fold(0u64, |h, p| {
        let both = u64::from(p[0] as u32) << 32 | u64::from(p[1] as u32);
        (h.rotate_left(5) ^ both).wrapping_mul(0x517c_c1b7_2722_0a95)
    });
    ((points.len(), hash), all)
}

fn pour(points: &Arc<[XY]>) -> Arc<Pour> {
    let kept = || POURS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pour) = kept().get(Arc::as_ptr(points) as *const XY as usize) {
        return pour;
    }
    let (outline, from_first) = from_first(points);
    let like = kept().like(outline).filter(|like| like.0 == from_first).map(|like| like.1);
    let made = Arc::new(match like {
        Some(triangles) => Pour { about: points[0], triangles },
        None => pour_of(points),
    });
    let mut all = kept();
    all.at.retain(|_, p| p.0.strong_count() > 0);
    all.keep(points, outline, from_first, &made, POURED);
    made
}
fn pour_of(points: &[XY]) -> Pour {
    use lyon::tessellation::{BuffersBuilder, FillOptions, FillTessellator, FillVertex, VertexBuffers};
    let about = points[0];
    let near = |p: XY| lyon::math::point(((p[0] - about[0]) * 1e3) as f32, ((p[1] - about[1]) * 1e3) as f32);
    let mut path = lyon::path::Path::builder();
    path.begin(near(points[0]));
    for &p in &points[1..] {
        path.line_to(near(p));
    }
    path.end(true);
    // A pour over a large board has more corners than 16 bits can tell apart.
    let mut all: VertexBuffers<[f32; 2], u32> = VertexBuffers::new();
    let done = FillTessellator::new().tessellate_path(&path.build(), &FillOptions::default(), &mut BuffersBuilder::new(&mut all, |v: FillVertex| v.position().to_array()));
    let triangles = match done {
        Ok(()) => all.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]].map(|i| all.vertices[i as usize])).collect(),
        Err(_) => vec![],
    };
    Pour { about, triangles: Arc::new(triangles) }
}

impl Batch {
    /// A pour whose triangles are known. Those that no view of this picture reaches go nowhere.
    fn pour(&mut self, color: u32, pour: &Pour, t: Transform) {
        self.go_on(color);
        let [x, y] = t.project(pour.about);
        let (sx, sy) = (if t.flipped { -t.scale } else { t.scale } * 1e-3, t.scale * 1e-3);
        for corners in pour.triangles.iter() {
            let [a, b, c] = corners.map(|[u, v]| [x + f64::from(u) * sx, y + f64::from(v) * sy]);
            let around = [a[0].min(b[0]).min(c[0]), a[1].min(b[1]).min(c[1]), a[0].max(b[0]).max(c[0]), a[1].max(b[1]).max(c[1])];
            if self.tiles.is_none_or(|tiles| tiles.keeps(around)) {
                let [a, b, c] = [a, b, c].map(screen);
                let st = point(0., 1.);
                self.slot(|| around, || Path::new(a)).push_triangle((a, b, c), (st, st, st));
            }
        }
    }
    /// Fills any contour, even-odd.
    pub(super) fn area(&mut self, color: u32, pts: &[XY]) {
        if pts.len() < 2 {
            return;
        }
        if let Some(surface) = self.capture.as_mut() {
            return raster_polygon(surface, pts, color);
        }
        // Copper over the whole board is most of what there is to draw. Its triangles go where they are, and those that
        // no view of this picture reaches go nowhere.
        if let Some(tiles) = self.tiles.filter(|_| pts.len() > 16) {
            self.go_on(color);
            fill(pts, |corners| {
                let [a, b, c] = corners.map(|p| [f64::from(p.x), f64::from(p.y)]);
                let around = [a[0].min(b[0]).min(c[0]), a[1].min(b[1]).min(c[1]), a[0].max(b[0]).max(c[0]), a[1].max(b[1]).max(c[1])];
                if tiles.keeps(around) {
                    let [a, b, c] = corners.map(Point::<Pixels>::from);
                    let st = point(0., 1.);
                    self.slot(|| around, || Path::new(a)).push_triangle((a, b, c), (st, st, st));
                }
            });
            return;
        }
        let mut pb = gpui::PathBuilder::fill();
        pb.move_to(screen(pts[0]));
        for &p in &pts[1..] {
            pb.line_to(screen(p));
        }
        pb.close();
        // Triangles, not outlines, are joined: outlines that overlap would cut each other out.
        if let Ok(path) = pb.build() {
            self.join(path, color);
        }
    }
    pub(super) fn disk(&mut self, color: u32, p: XY, r: f64) {
        self.convex(color, &disk(p, r));
    }
    fn stroke(&mut self, color: u32, a: XY, b: XY, width: f64) {
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if len <= 1e-8 {
            return self.disk(color, a, width * 0.5);
        }
        if width <= 1.5 {
            // Too thin for round ends, but a dot would not be seen without any.
            let [u, v] = if len < 2. * width { [0, 1].map(|i| (b[i] - a[i]) * 0.5 * width / len) } else { [0., 0.] };
            return self.line(color, [a[0] - u, a[1] - v], [b[0] + u, b[1] + v], width);
        }
        self.convex(color, &capsule(a, b, width * 0.5));
    }
    /// Lines through `points`, without those that are less than a tenth of a pixel off the line past them.
    fn strokes(&mut self, color: u32, mut points: impl Iterator<Item = XY>, width: f64) {
        let Some(mut last) = points.next() else { return };
        let Some(mut end) = points.next() else { return self.stroke(color, last, last, width) };
        let mut passed = Vec::new();
        for q in points {
            passed.push(end);
            if passed.len() > 16 || passed.iter().any(|&p| off(p, last, q) > 0.1) {
                self.stroke(color, last, end, width);
                last = end;
                passed.clear();
            }
            end = q;
        }
        self.stroke(color, last, end, width);
    }
    pub(super) fn arc(&mut self, color: u32, [x, y]: XY, r: f64, start: f64, sweep: f64, width: f64) {
        let width = self.pen(width);
        let n = ((segments(r) as f64 * sweep.abs() / 360.).ceil() as usize).clamp(1, 2048);
        let inner = (r - width * 0.5).max(0.);
        let outer = r + width * 0.5;
        let mut last = None;
        for i in 0..=n {
            let (s, c) = (-(start + sweep * i as f64 / n as f64))
                .to_radians()
                .sin_cos();
            let at = |d: f64| [x + d * c, y + d * s];
            let (a, b) = (at(inner), at(outer));
            if let Some((p, q)) = last {
                self.convex(color, &[p, q, b, a]);
            }
            if (i == 0 || i == n) && sweep.abs() < 360. && width > 1.5 {
                self.disk(color, at(r), width * 0.5);
            }
            last = Some((a, b));
        }
    }
    fn pad_points(p: XY, [w, h]: XY, angle: f64, r: f64) -> Vec<XY> {
        let rot = (-angle).to_radians().sin_cos();
        let r = r.min(w * 0.5).min(h * 0.5).max(0.);
        let n = if r > 0. { segments(r).div_ceil(4) } else { 1 };
        let mut points = Vec::with_capacity((n + 1) * 4);
        for (i, (sx, sy)) in [(1., 1.), (-1., 1.), (-1., -1.), (1., -1.)]
            .into_iter()
            .enumerate()
        {
            for j in 0..=n {
                let (s, c) = ((i as f64 + j as f64 / n as f64) * PI * 0.5).sin_cos();
                points.push(rotate(
                    [sx * (w * 0.5 - r) + c * r, sy * (h * 0.5 - r) + s * r],
                    rot,
                    p,
                ));
                if r == 0. {
                    break;
                }
            }
        }
        points
    }
    fn pad(&mut self, color: u32, p: XY, size: XY, angle: f64, r: f64) {
        let points = Self::pad_points(p, size, angle, r);
        self.convex(color, &points);
    }
    fn pad_outline(&mut self, color: u32, p: XY, size: XY, angle: f64, r: f64) {
        let points = Self::pad_points(p, size, angle, r);
        self.strokes(color, points.last().into_iter().chain(points.iter()).copied(), 1.2);
    }
    fn stroke_outline(&mut self, color: u32, a: XY, b: XY, width: f64) {
        if width <= 2.5 {
            return self.stroke(color, a, b, width);
        }
        let outline = capsule(a, b, width * 0.5);
        self.strokes(color, outline.last().into_iter().chain(outline.iter()).copied(), 1.2);
    }
    fn arc_outline(&mut self, color: u32, p: XY, r: f64, start: f64, sweep: f64, width: f64) {
        if width <= 2.5 {
            return self.arc(color, p, r, start, sweep, width);
        }
        let inner = (r - width * 0.5).max(0.);
        let outer = r + width * 0.5;
        if inner > 0.5 {
            self.arc(color, p, inner, start, sweep, 1.2);
        }
        self.arc(color, p, outer, start, sweep, 1.2);
    }
    /// Fast net-label stroke text using 4-vertex line quads instead of 12-vertex round capsules
    /// (~3× fewer vertices and visually identical at 5–14 px label height).
    fn thin_text(&mut self, color: u32, p: XY, text: &str, text_w: f64, h: f64, angle: f64) {
        if h < 1.5 {
            return;
        }
        let rot = (-angle).to_radians().sin_cos();
        let center = text_w * 0.5;
        super::text::layout(text, |x, advance, run, glyph| {
            let at = |dx, dy| rotate([(x - center + dx) * h, dy * h], rot, p);
            let width =
                (h * run.scale / if glyph.starts_with(b"Po") { 15. } else { 7. }).max(0.85);
            if let Some(y) = run.bar {
                self.line(color, at(0., y), at(advance, y), width);
            }
            let mut prev = None;
            for pair in glyph[2..].chunks_exact(2) {
                if pair == b" R" {
                    prev = None;
                    continue;
                }
                let dx = (pair[0] as f64 - glyph[0] as f64) / 21.;
                let dy = (pair[1] as f64 - 90.) / 21. + 0.5;
                let q = at(dx * run.scale, dy * run.scale + run.y);
                if let Some(a) = prev {
                    self.line(color, a, q, width);
                }
                prev = Some(q);
            }
        });
    }
    pub(super) fn text(&mut self, color: u32, p: XY, text: &str, h: f64, angle: f64) {
        if h < 1.5 {
            return;
        }
        let rot = (-angle).to_radians().sin_cos();
        let lines = text.lines().count();
        for (index, line) in text.lines().enumerate() {
            let center = super::text_width(line) * 0.5;
            let row = (index as f64 - (lines as f64 - 1.) * 0.5) * 1.6;
            super::text::layout(line, |x, advance, run, glyph| {
                let at = |dx, dy| rotate([(x - center + dx) * h, (row + dy) * h], rot, p);
                let width =
                    (h * run.scale / if glyph.starts_with(b"Po") { 15. } else { 7. }).max(0.8);
                if let Some(y) = run.bar {
                    self.stroke(color, at(0., y), at(advance, y), width);
                }
                let mut prev = None;
                for pair in glyph[2..].chunks_exact(2) {
                    if pair == b" R" {
                        prev = None;
                        continue;
                    }
                    let dx = (pair[0] as f64 - glyph[0] as f64) / 21.;
                    let dy = (pair[1] as f64 - 90.) / 21. + 0.5;
                    let q = at(dx * run.scale, dy * run.scale + run.y);
                    if let Some(a) = prev {
                        self.stroke(color, a, q, width);
                    }
                    prev = Some(q);
                }
            });
        }
    }
}

/// Bitmask of copper layers currently visible (honouring both `scene.hidden` and `HighContrastMode::Hidden`).
fn visible_copper_mask(scene: &Scene) -> u64 {
    let mut mask = if scene.high_contrast == super::HighContrastMode::Hidden {
        match scene.active_layer {
            Some(a) if (0..64).contains(&a) => 1u64 << a,
            _ => u64::MAX,
        }
    } else {
        u64::MAX
    };
    for &h in &scene.hidden {
        if (0..64).contains(&h) {
            mask &= !(1u64 << h);
        }
    }
    mask
}

/// KiCad `ratsnest_view_item.cpp`: compute control = midpoint + 0.1 * perpendicular in board space
/// before projection so Flip Board mirrors the bow consistently and culling includes the control point.
fn curved_airwire_control(a: XY, b: XY, t: Transform) -> (XY, XY, XY) {
    let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
    let ctrl_world = [mid[0] - (b[1] - a[1]) * 0.1, mid[1] + (b[0] - a[0]) * 0.1];
    (t.project(a), t.project(ctrl_world), t.project(b))
}

fn cubic_point(p0: XY, p1: XY, p2: XY, p3: XY, u: f64) -> XY {
    let v = 1. - u;
    let b0 = v * v * v;
    let b1 = 3. * v * v * u;
    let b2 = 3. * v * u * u;
    let b3 = u * u * u;
    [
        b0 * p0[0] + b1 * p1[0] + b2 * p2[0] + b3 * p3[0],
        b0 * p0[1] + b1 * p1[1] + b2 * p2[1] + b3 * p3[1],
    ]
}

fn item_index(scene: &Scene, item: &super::Item) -> Option<usize> {
    let base = scene.items.as_ptr() as usize;
    let ptr = item as *const super::Item as usize;
    let stride = std::mem::size_of::<super::Item>();
    if ptr >= base && ptr < base + scene.items.len() * stride && (ptr - base) % stride == 0 {
        Some((ptr - base) / stride)
    } else {
        None
    }
}

fn item_class(scene: &Scene, item: &super::Item) -> Option<u16> {
    item_index(scene, item).map(|idx| scene.classes.get(idx).copied().unwrap_or(0))
}

fn item_net(scene: &Scene, item: &super::Item) -> u64 {
    item_index(scene, item).and_then(|idx| scene.nets.get(idx).copied()).unwrap_or(0)
}

/// Simple ear-clipping triangulation of a 2D polygon into triangle index triples.
fn triangulate_polygon(pts: &[XY]) -> Vec<[usize; 3]> {
    let n = pts.len();
    if n < 3 {
        return vec![];
    }
    let mut area2 = 0.0;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        area2 += a[0] * b[1] - b[0] * a[1];
    }
    let sign = if area2 >= 0.0 { 1.0 } else { -1.0 };
    let cross = |a: XY, b: XY, c: XY| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let in_tri = |p: XY, a: XY, b: XY, c: XY| {
        cross(a, b, p) * sign >= -1e-9 && cross(b, c, p) * sign >= -1e-9 && cross(c, a, p) * sign >= -1e-9
    };
    let mut rem: Vec<usize> = (0..n).collect();
    let mut tris = Vec::with_capacity(n - 2);
    let mut guard = 0usize;
    while rem.len() > 3 && guard < n * n {
        guard += 1;
        let m = rem.len();
        let mut clipped = false;
        for i in 0..m {
            let prev = rem[(i + m - 1) % m];
            let curr = rem[i];
            let next = rem[(i + 1) % m];
            let (a, b, c) = (pts[prev], pts[curr], pts[next]);
            if cross(a, b, c) * sign <= 1e-12 {
                continue;
            }
            if rem.iter().all(|&k| k == prev || k == curr || k == next || !in_tri(pts[k], a, b, c)) {
                tris.push([prev, curr, next]);
                rem.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            break;
        }
    }
    if rem.len() == 3 {
        tris.push([rem[0], rem[1], rem[2]]);
    } else if rem.len() > 3 {
        for i in 1..rem.len() - 1 {
            tris.push([rem[0], rem[i], rem[i + 1]]);
        }
    }
    tris
}

fn draw_triangulated(batch: &mut Batch, color: u32, pts: &[XY]) {
    for [i, j, k] in triangulate_polygon(pts) {
        batch.stroke(color, pts[i], pts[j], 1.0);
        batch.stroke(color, pts[j], pts[k], 1.0);
        batch.stroke(color, pts[k], pts[i], 1.0);
    }
}

/// Normalize a screen text angle in degrees into `(-90, 90]` so labels always read upright.
fn upright_angle(mut deg: f64) -> f64 {
    deg = deg.rem_euclid(360.0);
    if deg > 270.0 {
        deg -= 360.0;
    } else if deg > 90.0 {
        deg -= 180.0;
    }
    deg
}

/// Paint zoom-adaptive KiCad net name labels using a GPU-resident overscanned `LabelCache`
/// so panning and slight zooming cost 0.00 ms CPU instead of rebuilding label triangles every frame.
fn paint_net_labels(
    w: &mut Window,
    view: &Viewport,
    scene: &Scene,
    t: Transform,
    frame: Rect,
    light: bool,
) -> usize {
    if scene.net_names.is_empty() || t.scale < LABELLED {
        view.labels.borrow_mut().take();
        return 0;
    }
    let mut span = crate::profiler::scope("paint", "labels");
    let [x, y, width, height] = frame;
    let mut slot = view.labels.borrow_mut();
    if let Some(c) = slot.as_mut() {
        follow(&mut c.travel, scene, [&mut c.transform]);
    }
    if !slot.as_ref().is_some_and(|c| c.matches(scene, t, frame, light)) {
        let _span = crate::profiler::scope("paint", "label_cache_build");
        let margin = 256.0;
        let transform = Transform {
            scale: t.scale,
            offset: [t.offset[0] - x, t.offset[1] - y],
            flipped: t.flipped,
        };
        let mut batch = Batch::default();
        draw_net_labels(
            &mut batch,
            scene,
            transform,
            [-margin, -margin, width + margin * 2.0, height + margin * 2.0],
            light,
        );
        batch.flush();
        *slot = Some(LabelCache {
            labels: scene.labels,
            travel: scene.travel,
            transform,
            size: [width, height],
            margin,
            light,
            veiled: scene.veiled & (super::class::PADS | super::class::TRACKS | super::class::VIAS),
            high_contrast: scene.high_contrast,
            active_layer: scene.active_layer,
            hidden: scene.hidden.clone(),
            selected_len: scene.selected.len(),
            highlighted_len: scene.highlighted.len(),
            batch,
        });
    }
    let cache = slot.as_ref().unwrap();
    let z = t.scale / cache.transform.scale;
    let delta = std::array::from_fn(|i| t.offset[i] - cache.transform.offset[i] * z);
    let d = screen(delta);
    let zf = z as f32;
    for (path, color) in &cache.batch.paths {
        w.paint_path_zoomed(path, d, zf, rgba(*color));
    }
    span.arg("calls", cache.batch.paths.len());
    cache.batch.vertices()
}

/// Pixels for a millimetre. Below it nothing on a typical board is wide enough to carry readable net text.
const LABELLED: f64 = 5.0;

/// Draw zoom-adaptive KiCad net name labels on pads, tracks, and vias in 2 color-batched passes
/// (backdrops first, foreground second) so hundreds of labels collapse into ~2 GPU draw calls.
fn draw_net_labels(batch: &mut Batch, scene: &Scene, t: Transform, [x, y, width, height]: Rect, light: bool) {
    let s = t.scale;
    if s < LABELLED {
        return;
    }
    let (r, b) = (x + width, y + height);
    let has_sel = !scene.selected.is_empty();
    let has_hl = !scene.highlighted.is_empty();
    let hc = scene.high_contrast;
    let active_layer = scene.active_layer;
    // Collect visible labels first so backdrops draw in one contiguous pass and foregrounds in the next.
    let mut backdrops: Vec<(u32, XY, &str, f64, f64, f64)> = Vec::new();
    let mut foregrounds: Vec<(u32, XY, &str, f64, f64, f64)> = Vec::new();
    let (from, to) = (t.inverse([x, y]), t.inverse([r, b]));
    for label in scene.labels_in([from[0].min(to[0]), from[1].min(to[1]), from[0].max(to[0]), from[1].max(to[1])]) {
        if scene.hides_label(&label) {
            continue;
        }
        // Fast size + viewport cull before selection/highlight HashSet lookups.
        let (text, text_w) = (&*label.name.text, label.name.width);
        match label.kind {
            super::labels::NetLabelKind::Pad => {
                let w_px = label.size[0] * s;
                let h_px = label.size[1] * s;
                let max_dim = w_px.max(h_px);
                if max_dim < 18.0 || w_px.min(h_px) < 9.0 {
                    continue;
                }
                let p = t.project(label.pos);
                if p[0] + max_dim < x || p[0] - max_dim > r || p[1] + max_dim < y || p[1] - max_dim > b {
                    continue;
                }
                let (long, short, extra_rot) = if h_px > w_px * 1.15 {
                    (h_px, w_px, 90.0)
                } else {
                    (w_px, h_px, 0.0)
                };
                let th = (short * 0.56).min((long * 0.82) / text_w).clamp(0.0, 14.0);
                if th < 5.2 {
                    continue;
                }
                let standing_out = (has_sel && scene.selected.contains(&label.item_id))
                    || (has_hl && scene.highlighted.contains(&label.item_id));
                let inactive = !standing_out
                    && label.layer >= 0
                    && active_layer.is_some_and(|active| label.layer != active);
                if inactive && hc == super::HighContrastMode::Hidden {
                    continue;
                }
                let mut ang = label.angle + extra_rot;
                if t.flipped {
                    ang = -ang;
                }
                let ang = upright_angle(ang);
                let alpha = if inactive && hc == super::HighContrastMode::Dimmed {
                    0x55
                } else {
                    0xe6
                };
                let dark_ink = standing_out || light;
                let col = if dark_ink { 0x10121600 | alpha } else { 0xffffff00 | alpha };
                if !dark_ink && label.layer < 0 {
                    backdrops.push((0x08090b00 | (alpha / 2), [p[0] + 0.75, p[1] + 0.75], text, text_w, th, ang));
                }
                foregrounds.push((col, p, text, text_w, th, ang));
            }
            super::labels::NetLabelKind::Track => {
                let w_px = label.size[1] * s;
                let len_px = label.size[0] * s;
                if w_px < 9.0 || len_px < 32.0 {
                    continue;
                }
                let th = (w_px * 0.65).clamp(5.5, 13.0);
                let label_px = text_w * th;
                // Trim endpoint margins so short pad-to-via stubs don't collide with pad/via net labels.
                let usable_len = (len_px - w_px * 1.4).max(0.0);
                if label_px > usable_len * 0.85 {
                    continue;
                }
                let p = t.project(label.pos);
                let half_len = len_px * 0.5;
                if p[0] + half_len < x || p[0] - half_len > r || p[1] + half_len < y || p[1] - half_len > b {
                    continue;
                }
                let standing_out = (has_sel && scene.selected.contains(&label.item_id))
                    || (has_hl && scene.highlighted.contains(&label.item_id));
                let inactive = !standing_out
                    && label.layer >= 0
                    && active_layer.is_some_and(|active| label.layer != active);
                if inactive && hc == super::HighContrastMode::Hidden {
                    continue;
                }
                let mut ang = label.angle;
                if t.flipped {
                    ang = 180.0 - ang;
                }
                let ang = upright_angle(ang);
                let alpha = if inactive && hc == super::HighContrastMode::Dimmed {
                    0x44
                } else {
                    0xcc
                };
                let col = if standing_out || light { 0x10121600 | alpha } else { 0xffffff00 | alpha };
                let step = (label_px * 2.2).max(180.0);
                if len_px <= step * 1.35 {
                    if p[0] >= x - label_px && p[0] <= r + label_px && p[1] >= y - label_px && p[1] <= b + label_px {
                        foregrounds.push((col, p, text, text_w, th, ang));
                    }
                } else {
                    let (sa, ca) = (-ang).to_radians().sin_cos();
                    let span = (len_px - label_px) * 0.5;
                    let count = ((span * 2.0) / step).floor() as i32;
                    let start = -0.5 * (count as f64) * step;
                    for k in 0..=count {
                        let d = start + (k as f64) * step;
                        let q = [p[0] + ca * d, p[1] + sa * d];
                        if q[0] >= x - label_px && q[0] <= r + label_px && q[1] >= y - label_px && q[1] <= b + label_px {
                            foregrounds.push((col, q, text, text_w, th, ang));
                        }
                    }
                }
            }
            super::labels::NetLabelKind::Via => {
                let d_px = label.size[0] * s;
                if d_px < 20.0 {
                    continue;
                }
                let p = t.project(label.pos);
                if p[0] + d_px < x || p[0] - d_px > r || p[1] + d_px < y || p[1] - d_px > b {
                    continue;
                }
                let th = (d_px * 0.40).min((d_px * 0.80) / text_w).clamp(0.0, 12.0);
                if th < 5.2 {
                    continue;
                }
                let col = if light { 0x101216e6 } else { 0xfffffff0 };
                if !light {
                    backdrops.push((0x08090b99, [p[0] + 0.75, p[1] + 0.75], text, text_w, th, 0.0));
                }
                foregrounds.push((col, p, text, text_w, th, 0.0));
            }
        }
    }
    // Sort by color so each pass emits a minimal number of GPU paths (~2 total).
    backdrops.sort_unstable_by_key(|e| e.0);
    foregrounds.sort_unstable_by_key(|e| e.0);
    for (col, p, text, text_w, th, ang) in backdrops {
        batch.thin_text(col, p, text, text_w, th, ang);
    }
    for (col, p, text, text_w, th, ang) in foregrounds {
        batch.thin_text(col, p, text, text_w, th, ang);
    }
}

fn item_sketched(scene: &Scene, item: &super::Item) -> bool {
    if scene.sketch == 0 || item.layer < 0 {
        return false;
    }
    let Some(cls) = item_class(scene, item) else { return false };
    use super::{class, sketch};
    if cls & class::TRACKS != 0 {
        scene.sketch & sketch::TRACKS != 0
    } else if cls & class::VIAS != 0 {
        scene.sketch & sketch::VIAS != 0
    } else if cls & class::PADS != 0 {
        scene.sketch & sketch::PADS != 0
    } else if cls & (class::TEXT | class::REFERENCES | class::VALUES) != 0 {
        scene.sketch & sketch::TEXT != 0
    } else if cls & class::ZONES != 0 {
        false
    } else if matches!(item.shape, Shape::Strokes(..)) {
        scene.sketch & sketch::TEXT != 0
    } else {
        scene.sketch & sketch::GRAPHICS != 0
    }
}

fn geometry<'a>(batch: &mut Batch, scene: &Scene, t: Transform, frame: Rect, lit: bool, items: impl Iterator<Item = (&'a super::Item, Rect)>) {
    shapes(batch, scene, t, frame, (lit, false), items);
}
/// The colour that an item has in the picture with nothing selected or dimmed, whether it is a hole, and whether it is one or
/// the copper around one.
fn own_color(scene: &Scene, item: &super::Item) -> (u32, bool, bool) {
    let is_hole = item.layer == kicad_blood_sys::KB_LAYER_HOLE as i32 || matches!(item.color >> 8, 0x10161e | 0x0a0e14);
    let is_via_copper = !is_hole && item_class(scene, item).is_some_and(|c| c & super::class::VIAS != 0);
    let is_th_pad = !is_hole && item.color == super::TH_PAD_COLOR;
    let mut base = if is_hole {
        item.color
    } else if is_via_copper && let Some(vc) = scene.via_color {
        vc
    } else if is_th_pad && let Some(pc) = scene.th_pad_color {
        pc
    } else if let Some(&override_c) = scene.colors.get(&item.layer) {
        let item_a = item.color & 0xff;
        let is_zone_fill = item_a < 0xff && item_class(scene, item).is_some_and(|c| c & super::class::ZONES != 0);
        if is_zone_fill { (override_c & 0xffffff00) | item_a } else { override_c }
    } else if is_th_pad {
        (item.color & 0xffffff00) | 0xff
    } else {
        item.color
    };
    if scene.net_color_mode == super::NetColorMode::All && scene.copper_layers.contains(&item.layer) {
        let net = item_net(scene, item);
        if net != 0
            && let Some(&nc) = scene.net_colors.get(&net)
        {
            base = (nc & 0xffffff00) | (base & 0xff);
        }
    }
    (base, is_hole, is_hole || is_via_copper || is_th_pad)
}
/// Whether an item is an area whose colour the person chose, which stays on light paper. Only preserve user-chosen fill
/// colours when opted in (schematics & symbols); boards, footprints, footprint previews, Gerber layers,
/// highlights/selection, and synthetic editor handles/previews (`i32::MAX`) darken via paper_ink/paper_layer.
fn keeps_fill(scene: &Scene, item: &super::Item) -> bool {
    scene.keep_fills && item.layer != i32::MAX && item.layer != kicad_blood_sys::KB_LAYER_JUNCTION as i32 && match &item.shape {
        Shape::Rect(..) => !item_sketched(scene, item),
        Shape::Circle(_, _, w) => *w <= 0. && !item_sketched(scene, item),
        Shape::Polygon(_, w) => {
            *w == 0.
                && !super::is_ink_fill(*w)
                && !item_sketched(scene, item)
                && (!item_class(scene, item).is_some_and(|c| c & super::class::ZONES != 0)
                    || matches!(
                        scene.zone_display,
                        super::ZoneDisplayMode::Filled | super::ZoneDisplayMode::Triangulated
                    ))
        }
        _ => false,
    }
}

/// `lit` shapes stand out, `chosen` ones are selected.
fn shapes<'a>(
    batch: &mut Batch,
    scene: &Scene,
    t: Transform,
    [x, y, r, b]: Rect,
    (lit, chosen): (bool, bool),
    items: impl Iterator<Item = (&'a super::Item, Rect)>,
) {
    let s = t.scale;
    let width = |w: f64| (w * s).max(0.85);
    let bulk_sel = scene.selected.len() > 64;
    let (any_hidden, any_chosen, any_lit) = (!scene.hidden.is_empty(), !scene.selected.is_empty(), !scene.highlighted.is_empty());
    for (item, [l, u, h, v]) in items {
        if any_hidden && scene.hidden.contains(&item.layer) {
            continue;
        }
        let [x0, y0] = t.project([l, u]);
        let [x1, y1] = t.project([h, v]);
        let (x0, x1) = (x0.min(x1), x0.max(x1));
        if x0 > r + 1. || x1 < x - 1. || y0 > b + 1. || y1 < y - 1. {
            continue;
        }
        // Each looked up once, and only when who asks does not know.
        let chosen = chosen || any_chosen && scene.selected.contains(&item.id);
        let lit = lit || !chosen && any_lit && scene.highlighted.contains(&item.id);
        let standing_out = lit || chosen;
        let inactive = !standing_out
            && item.layer >= 0
            && scene.active_layer.is_some_and(|active| item.layer != active);
        if inactive && scene.high_contrast == super::HighContrastMode::Hidden {
            continue;
        }
        let color = if item.layer == super::PAD_NUMBER_LAYER && standing_out {
            0x10161eff
        } else if item.layer == super::PAD_HOLE_LAYER && chosen {
            CHOSEN_HOLE
        } else if item.layer == super::PAD_HOLE_LAYER && lit {
            LIT_HOLE
        } else if chosen {
            0xffe26aff
        } else if lit {
            // Pours lie over each other, and what is on them has to stay readable.
            let alpha = scene.colors.get(&item.layer).copied().unwrap_or(item.color) & 0xff;
            0x48fff300 | if matches!(item.shape, Shape::Polygon(..)) && alpha < 0xff { alpha / 8 } else { alpha }
        } else if item.color == super::pictures::FRAME {
            continue;
        } else {
            let (mut base, is_hole, apart) = own_color(scene, item);
            if inactive && !apart && scene.high_contrast == super::HighContrastMode::Dimmed {
                // KiCad default m_hiContrastFactor = 0.2 (80% dimmed); never brighten above input alpha.
                let a = base & 0xff;
                let dimmed = (a / 5).max(0x18.min(a));
                base = (base & 0xffffff00) | dimmed;
            }
            if !is_hole && let Some(&mult) = scene.layer_alpha.get(&item.layer) {
                let scaled = ((base & 0xff) * u32::from(mult) + 127) / 255;
                base = (base & 0xffffff00) | scaled;
            }
            base
        };
        let sketched = item_sketched(scene, item);
        let preserve_fill = !standing_out && keeps_fill(scene, item);
        batch.preserve_fill = preserve_fill;
        let color = if matches!(batch.capture, Some(CaptureSurface::Rgba(_))) {
            if preserve_fill {
                paper_fill(color)
            } else {
                paper_ink(color)
            }
        } else {
            color
        };
        match &item.shape {
            Shape::Line(a, b, w) => {
                let p0 = t.project(*a);
                let p1 = t.project(*b);
                // Sub-pixel non-copper micro-segments (e.g. 0.001 mm User.9 CAD tessellations)
                // contribute zero legible detail and burn millions of MSAA triangles; zooming in restores them.
                if batch.capture.is_none()
                    && !sketched
                    && (!standing_out || bulk_sel)
                    && *w * s < 1.0
                    && item.layer >= 0
                    && !scene.copper_layers.is_empty()
                    && !scene.copper_layers.contains(&item.layer)
                {
                    let len2 = (p1[0] - p0[0]).powi(2) + (p1[1] - p0[1]).powi(2);
                    if len2 < 0.35 * 0.35 && (*w < 0.05 || len2 > 1e-12) {
                        continue;
                    }
                }
                if sketched {
                    batch.stroke_outline(color, p0, p1, width(*w));
                } else {
                    batch.stroke(color, p0, p1, width(*w));
                }
            }
            Shape::Circle(p, r, w) => {
                if *w <= 0. && !sketched {
                    batch.disk(color, t.project(*p), r * s)
                } else if *w <= 0. {
                    batch.arc(color, t.project(*p), r * s, 0., 360., 1.2)
                } else if sketched {
                    batch.arc_outline(color, t.project(*p), r * s, 0., 360., width(*w))
                } else {
                    batch.arc(color, t.project(*p), r * s, 0., 360., width(*w))
                }
            }
            Shape::Arc(p, r, a, d, w) => {
                let (a, d) = if t.flipped { (180. - *a, -*d) } else { (*a, *d) };
                if sketched {
                    batch.arc_outline(color, t.project(*p), r * s, a, d, width(*w));
                } else {
                    batch.arc(color, t.project(*p), r * s, a, d, width(*w));
                }
            }
            Shape::Rect(p, size, angle, r) => {
                let angle = if t.flipped { -*angle } else { *angle };
                if sketched {
                    batch.pad_outline(color, t.project(*p), size.map(|a| a * s), angle, r * s)
                } else {
                    batch.pad(color, t.project(*p), size.map(|a| a * s), angle, r * s)
                }
            }
            Shape::Text(p, text, h, a) => {
                let a = if t.flipped { -*a } else { *a };
                batch.text(color, t.project(*p), text, h * s, a)
            }
            // Letters too small to read are left out.
            Shape::Strokes(_, _, h, _) if h * s < 1.5 => {}
            Shape::Strokes(lines, w, ..) => {
                let pen = if sketched { 1.0 } else { width(*w) };
                for line in lines.iter() {
                    batch.strokes(color, line.iter().map(|&p| t.project(p)), pen);
                }
            }
            Shape::Polygon(v, w) => {
                if v.len() < 2 {
                    continue;
                }
                if *w > 0. || sketched {
                    let pen = if *w > 0. { width(*w) } else { 1.2 };
                    batch.strokes(color, v.last().into_iter().chain(v.iter()).map(|&p| t.project(p)), pen);
                } else if item_class(scene, item).is_some_and(|c| c & super::class::ZONES != 0) {
                    match scene.zone_display {
                        super::ZoneDisplayMode::Filled if v.len() > POUR && batch.capture.is_none() => {
                            batch.pour(color, &pour(v), t);
                        }
                        super::ZoneDisplayMode::Filled => {
                            let pts: Vec<_> = v.iter().map(|&p| t.project(p)).collect();
                            batch.area(color, &pts);
                        }
                        super::ZoneDisplayMode::Outlines => {}
                        super::ZoneDisplayMode::Fractured => {
                            batch.strokes(color, v.last().into_iter().chain(v.iter()).map(|&p| t.project(p)), 1.2);
                        }
                        super::ZoneDisplayMode::Triangulated => {
                            let pts: Vec<_> = v.iter().map(|&p| t.project(p)).collect();
                            draw_triangulated(batch, color, &pts);
                        }
                    }
                } else {
                    let pts: Vec<_> = v.iter().map(|&p| t.project(p)).collect();
                    batch.area(color, &pts);
                }
            }
        }
    }
    batch.preserve_fill = false;
}

#[test]
fn light_layers_retain_alpha_and_contrast() {
    for layer in ["F.Cu", "B.Cu", "F.SilkS", "Edge.Cuts", "Wires", "Labels", "Symbols", "Sheets"] {
        let color = crate::theme::layer_color_u32(layer) << 8 | 0x52;
        let [r, g, b, a] = paper_ink(color).to_be_bytes();
        assert_eq!(a, 0x52);
        let luma = 54 * r as u32 + 183 * g as u32 + 19 * b as u32;
        assert!(luma < 108 * 256, "{layer}");
    }
    assert_eq!(paper_ink(0x10161eff), 0xfafbfbff);
    assert_eq!(paper_layer(0xc83434ff), 0xc83434ff);
    assert_eq!(paper_layer(0xc8343452), 0xc834341b);
    // On-screen Light canvas preserves user-chosen fills while darkening text/strokes,
    // even when raw colour is identical and batches finish out of order through Parts::finish.
    let fill_item = super::Item {
        id: 1,
        layer: 0,
        color: 0xffff96ff,
        shape: Shape::Rect([10., 5.], [10., 6.], 0., 0.),
    };
    let line_item = super::Item {
        id: 2,
        layer: 0,
        color: 0xffff96ff,
        shape: Shape::Line([2., 5.], [18., 5.], 0.5),
    };
    let junc_item = super::Item {
        id: 3,
        layer: kicad_blood_sys::KB_LAYER_JUNCTION as i32,
        color: 0x22c55eff,
        shape: Shape::Circle([10., 5.], 1.0, 0.),
    };
    let mut scene = Scene::new(vec![fill_item, line_item, junc_item]);
    scene.keep_fills = true;
    let t = Transform { offset: [0., 0.], scale: 10., flipped: false };
    let frame = [0., 0., 200., 100.];
    let mut batch = Batch::default();
    geometry(&mut batch, &scene, t, frame, false, scene.items.iter().zip(scene.boxes.iter().copied()));
    batch.flush();
    assert_eq!(batch.paths.len(), 3);
    assert_eq!(batch.fills, vec![true, false, false]);
    assert_eq!(light_paint_color(batch.paths[0].1, batch.fills[0], true), 0xffff96ff);
    assert_eq!(light_paint_color(batch.paths[1].1, batch.fills[1], true), 0x69693dff);
    assert_eq!(light_paint_color(batch.paths[2].1, batch.fills[2], true), paper_layer(0x22c55eff));

    // Out-of-order merge via Parts::finish keeps identical-raw-color fill and stroke separate.
    let mut b0 = Batch::default();
    geometry(&mut b0, &scene, t, frame, false, scene.items[..1].iter().zip(scene.boxes[..1].iter().copied()));
    b0.flush();
    let mut b1 = Batch::default();
    geometry(&mut b1, &scene, t, frame, false, scene.items[1..2].iter().zip(scene.boxes[1..2].iter().copied()));
    b1.flush();
    let mut parts = Parts { remaining: 2, batches: Vec::new() };
    assert!(parts.finish(1, b1).is_none());
    let merged = parts.finish(0, b0).expect("merged batch");
    assert_eq!(merged.paths.len(), 2);
    assert_eq!(merged.fills, vec![true, false]);
    assert_eq!(light_paint_color(merged.paths[0].1, merged.fills[0], true), 0xffff96ff);
    assert_eq!(light_paint_color(merged.paths[1].1, merged.fills[1], true), 0x69693dff);

    // Outline-font glyph (INK_FILL) and yellow textbox fill (0.0) on the SAME item ID stay separate.
    let mut textbox_scene = Scene::new(vec![
        super::Item {
            id: 7,
            layer: 0,
            color: 0xffff96ff,
            shape: Shape::Polygon(
                std::sync::Arc::from([[0., 0.], [20., 0.], [20., 10.], [0., 10.]]),
                0.,
            ),
        },
        super::Item {
            id: 7,
            layer: 0,
            color: 0x94a3b8ff,
            shape: Shape::Polygon(
                std::sync::Arc::from([[2., 2.], [8., 2.], [8., 8.], [2., 8.]]),
                super::INK_FILL,
            ),
        },
    ]);
    textbox_scene.keep_fills = true;
    let mut tb = Batch::default();
    geometry(&mut tb, &textbox_scene, t, frame, false, textbox_scene.items.iter().zip(textbox_scene.boxes.iter().copied()));
    tb.flush();
    assert_eq!(tb.paths.len(), 2);
    assert_eq!(tb.fills, vec![true, false]);
    assert_eq!(light_paint_color(tb.paths[0].1, tb.fills[0], true), 0xffff96ff);
    assert_eq!(light_paint_color(tb.paths[1].1, tb.fills[1], true), paper_layer(0x94a3b8ff));

    // Default Scene::new (`keep_fills == false`, used by boards, footprints, footprint previews,
    // and Gerber viewer) darkens mask/fab/silk fills via paper_layer even with empty copper_layers.
    let fp_scene = Scene::new(vec![
        super::Item {
            id: 8,
            layer: 36, // B.Mask
            color: 0x02ffeeff,
            shape: Shape::Rect([10., 5.], [6., 6.], 0., 0.),
        },
        super::Item {
            id: 9,
            layer: 49, // F.Fab
            color: 0xafafafff,
            shape: Shape::Rect([20., 5.], [6., 6.], 0., 0.),
        },
    ]);
    assert!(!fp_scene.keep_fills);
    let mut bb = Batch::default();
    geometry(&mut bb, &fp_scene, t, frame, false, fp_scene.items.iter().zip(fp_scene.boxes.iter().copied()));
    bb.flush();
    assert_eq!(bb.fills, vec![false, false]);
    assert_eq!(light_paint_color(bb.paths[0].1, bb.fills[0], true), paper_layer(0x02ffeeff));
    assert_eq!(light_paint_color(bb.paths[1].1, bb.fills[1], true), paper_layer(0xafafafff));

    // Signed-zero INK_FILL (-0.0) compares distinct from +0.0 on Item so refresh_from invalidates
    // the cached revision key, while remaining == 0.0 for geometric consumers.
    let pts: std::sync::Arc<[XY]> = std::sync::Arc::from([[0., 0.], [20., 0.], [20., 10.], [0., 10.]]);
    let fill_item = super::Item { id: 9, layer: 0, color: 0xffff96ff, shape: Shape::Polygon(pts.clone(), 0.0) };
    let ink_item = super::Item { id: 9, layer: 0, color: 0xffff96ff, shape: Shape::Polygon(pts, super::INK_FILL) };
    assert_ne!(fill_item, ink_item);
    let mut s1 = Scene::new(vec![fill_item]);
    let rev_before = std::sync::Arc::as_ptr(&s1.revisions[0].key);
    s1.refresh_from(Scene::new(vec![ink_item]));
    let rev_after = std::sync::Arc::as_ptr(&s1.revisions[0].key);
    assert_ne!(rev_before, rev_after);
    assert!(matches!(s1.items[0].shape, Shape::Polygon(_, w) if super::is_ink_fill(w) && w == 0.0));

    // Review::visible() and Scene::apply_delta() both preserve keep_fills.
    let mut rev_scene = Scene::new(vec![]);
    rev_scene.keep_fills = true;
    let review = super::Review::default();
    assert!(review.visible(&rev_scene).keep_fills);
    rev_scene.apply_delta(
        &[],
        vec![super::Item { id: 10, layer: 0, color: 0xffff96ff, shape: Shape::Rect([5., 5.], [4., 4.], 0., 0.) }],
    );
    assert!(rev_scene.keep_fills);

    // Held/pasted overlay on Light canvas keeps yellow note box (0xffff96b0) while darkening
    // adjacent outline-font glyphs (INK_FILL), drag handles (i32::MAX, 0xffe14dff), and
    // highlighted filled shapes (0x48fff3ff).
    let mut ov_scene = Scene::new(vec![super::Item {
        id: 12,
        layer: 0,
        color: 0xffff96ff,
        shape: Shape::Rect([15., 5.], [4., 4.], 0., 0.),
    }]);
    ov_scene.keep_fills = true;
    ov_scene.highlighted.insert(12);
    ov_scene.overlay = vec![
        super::Item {
            id: 11,
            layer: 0,
            color: 0xffff96b0,
            shape: Shape::Polygon(
                std::sync::Arc::from([[0., 0.], [20., 0.], [20., 10.], [0., 10.]]),
                0.0,
            ),
        },
        super::Item {
            id: 11,
            layer: 0,
            color: 0x94a3b8b0,
            shape: Shape::Polygon(
                std::sync::Arc::from([[2., 2.], [8., 2.], [8., 8.], [2., 8.]]),
                super::INK_FILL,
            ),
        },
        super::Item {
            id: 0,
            layer: i32::MAX,
            color: 0xffe14dff,
            shape: Shape::Circle([10., 5.], 1.0, 0.0),
        },
    ];
    let mut ov_batch = Batch::default();
    overlays(&mut ov_batch, &ov_scene, t, frame, false, true);
    // Path 0: highlighted item 12 (0x48fff3ff -> darkened via paper_ink).
    // Path 1: held yellow note box (0xffff96b0 -> preserved).
    // Path 2: outline-font glyph (0x94a3b8b0 -> darkened via paper_ink).
    // Path 3: dragged handle on i32::MAX (0xffe14dff -> darkened via paper_ink).
    assert_eq!(ov_batch.paths.len(), 4);
    assert_eq!(ov_batch.paths[0].1, paper_ink(0x48fff3ff));
    assert_eq!(ov_batch.paths[1].1, 0xffff96b0);
    assert_eq!(ov_batch.paths[2].1, paper_ink(0x94a3b8b0));
    assert_eq!(ov_batch.paths[3].1, paper_ink(0xffe14dff));
}

#[test]
fn highlighted_pad_keeps_a_contrasting_number() {
    use super::Item;
    let mut scene = Scene::new(vec![
        Item {
            id: 1,
            layer: 0,
            color: 0xff0000ff,
            shape: Shape::Rect([0., 0.], [2., 2.], 0., 0.),
        },
        Item {
            id: 1,
            layer: super::PAD_HOLE_LAYER,
            color: super::PAD_HOLE,
            shape: Shape::Circle([0., 0.], 0.5, 0.),
        },
        Item {
            id: 1,
            layer: super::PAD_NUMBER_LAYER,
            color: 0xffffffff,
            shape: Shape::Text([0., 0.], "1".into(), 1., 0.),
        },
    ]);
    let luma = |c: u32| {
        let [r, g, b, _] = c.to_be_bytes().map(|v| (v as f64 / 255.).powf(2.2));
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let contrast = |a: u32, b: u32| (luma(a) / luma(b)).max(luma(b) / luma(a));
    // Neither lit nor selected, the number is white in both themes.
    assert!(contrast(super::PAD_HOLE, 0xffffffff) > 4.5 && contrast(paper_ink(super::PAD_HOLE), 0xffffffff) > 4.5);
    for (light, selected, fill, hole, ink) in [
        (false, false, 0x48fff3ff, LIT_HOLE, 0x10161eff),
        (true, false, paper_ink(0x48fff3ff), 0x0d3b38ff, 0xffffffff),
        (false, true, 0xffe26aff, CHOSEN_HOLE, 0x10161eff),
        (true, true, 0xad4c00ff, 0x6b2c00ff, 0xffffffff),
    ] {
        scene.highlighted.insert(1);
        if selected {
            scene.selected.insert(1);
        }
        let mut batch = Batch::default();
        overlays(
            &mut batch,
            &scene,
            Transform {
                offset: [20., 20.],
                scale: 10.,
                flipped: false,
            },
            [0., 0., 40., 40.],
            false,
            light,
        );
        batch.flush();
        assert_eq!(
            batch.paths.iter().map(|(_, c)| *c).collect::<Vec<_>>(),
            [fill, hole, ink]
        );
        assert!(contrast(hole, ink) > 4.5 && contrast(fill, hole) > 1.8, "{light} {selected}: {} {}", contrast(hole, ink), contrast(fill, hole));
    }
}

#[test]
fn probe_paints_only_the_named_pad_and_yields_to_selection() {
    let pad = (1 << 51) | (1 << 49) | 1;
    let item = |x| super::Item {
        id: 7,
        layer: 0,
        color: 0xff0000ff,
        shape: Shape::Rect([x, 0.], [x + 1., 1.], 0., 0.),
    };
    let mut scene = Scene::new(vec![item(0.), item(2.)]);
    scene.pieces = [(0, pad), (1, pad + 1)].into();
    let colors = |scene: &Scene| {
        let mut batch = Batch::default();
        let t = Transform { offset: [2., 2.], scale: 10., flipped: false };
        overlays(&mut batch, scene, t, [0., 0., 40., 40.], false, false);
        batch.flush();
        batch.paths.iter().map(|(_, c)| *c).collect::<Vec<_>>()
    };
    scene.set_probe(&[pad], &[]);
    assert_eq!(colors(&scene), [0x48fff3ff]);
    scene.selected.insert(pad);
    assert_eq!(colors(&scene), [0xffe26aff]);
    scene.set_probe(&[pad + 1], &[]);
    assert_eq!(colors(&scene), [0x48fff3ff, 0xffe26aff]);
    scene.set_probe(&[], &[]);
    assert_eq!(colors(&scene), [0xffe26aff]);
}

#[test]
fn geometry_culls_and_batches_while_preserving_layer_order() {
    use super::Item;
    let item = |id, layer, color, shape| Item {
        id,
        layer,
        color,
        shape,
    };
    let mut scene = Scene::new(vec![
        item(1, 0, 1, Shape::Line([0., 1.], [4., 1.], 0.2)),
        item(2, 0, 1, Shape::Arc([0., 1.], 1., 0., 90., 0.1)),
        item(3, 1, 2, Shape::Rect([0., 0.], [1., 2.], 30., 0.1)),
        item(4, 2, 3, Shape::Circle([0., 0.], 1., 0.)),
        item(5, 3, 4, Shape::Text([200., 0.], "OFF".into(), 1., 0.)),
        item(
            6,
            4,
            5,
            Shape::Polygon([[0., 0.], [2., 0.], [1., 2.]].into(), 0.),
        ),
    ]);
    scene.hidden.insert(2);
    scene.selected.insert(3);
    scene.colors.insert(0, 42);
    let mut batch = Batch::default();
    geometry(
        &mut batch,
        &scene,
        Transform {
            offset: [0., 0.],
            scale: 10.,
            flipped: false,
        },
        [-10., -10., 50., 50.],
        false,
        scene.items.iter().zip(scene.boxes.iter().copied()),
    );
    batch.flush();
    assert_eq!(
        batch.paths.iter().map(|(_, c)| *c).collect::<Vec<_>>(),
        vec![42, 0xffe26aff, 5]
    );
}

/// Encode an offscreen software snapshot of the document and live overlays.
/// Intended for a background IPC worker. Uses the current display list and
/// camera (logical pixels/mm), excluding UI chrome, grid and pointer. This
/// is independent of GPU presentation and does not measure frame latency.
pub fn capture_png(
    scene: &Scene,
    camera: (XY, f64),
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    capture_png_with_surface(scene, camera, width, height, false)
}

/// Encode an offscreen software snapshot onto a transparent RGBA surface (`[0, 0, 0, 0]` background),
/// matching KiCad's clipboard schematic export (`SetBackgroundColor(COLOR4D::CLEAR)`).
pub fn capture_png_transparent(
    scene: &Scene,
    camera: (XY, f64),
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    capture_png_with_surface(scene, camera, width, height, true)
}

fn capture_png_with_surface(
    scene: &Scene,
    camera: (XY, f64),
    width: u32,
    height: u32,
    transparent: bool,
) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let ([cx, cy], scale) = camera;
    if width == 0
        || height == 0
        || width > 16384
        || height > 16384
        || u64::from(width) * u64::from(height) > 32 * 1024 * 1024
    {
        return Err("Invalid capture dimensions (maximum 16384 per side and 32 megapixels)".into());
    }
    if !super::view::valid_camera([cx, cy], scale) {
        return Err("Invalid capture camera".into());
    }
    let surface = if transparent {
        CaptureSurface::Rgba(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([0, 0, 0, 0]),
        ))
    } else {
        CaptureSurface::Rgb(image::RgbImage::from_pixel(
            width,
            height,
            image::Rgb([16, 22, 30]),
        ))
    };
    let frame = [0., 0., width as f64, height as f64];
    let t = Transform {
        offset: [frame[2] * 0.5 - cx * scale, frame[3] * 0.5 - cy * scale],
        scale,
        flipped: false,
    };
    let mut batch = Batch {
        capture: Some(surface),
        ..Batch::default()
    };
    let mut base = scene.clone();
    base.selected.clear();
    base.highlighted.clear();
    base.lit_nets.clear();
    base.probe = None;
    geometry(&mut batch, &base, t, frame, false, scene.worksheet.iter().map(|i| (i, i.bounds())));
    if let Some(surface) = &mut batch.capture {
        match surface {
            CaptureSurface::Rgb(img) => {
                for picture in scene.prints() { picture.raster(img, t); }
            }
            CaptureSurface::Rgba(img) => {
                for picture in scene.prints() { picture.raster_rgba(img, t); }
            }
        }
    }
    geometry(
        &mut batch,
        &base,
        t,
        frame,
        false,
        scene.items.iter().zip(scene.boxes.iter().copied()),
    );
    if let Some(review) = &scene.review {
        batch.rect(review.veil(0x10161e), frame);
        let shown = review.visible(scene);
        geometry(&mut batch, &shown, t, frame, false, shown.items.iter().zip(shown.boxes.iter().copied()));
    }
    overlays(&mut batch, scene, t, frame, true, false);
    let mut data = Vec::new();
    match batch.capture.as_ref().unwrap() {
        CaptureSurface::Rgb(img) => image::codecs::png::PngEncoder::new(&mut data)
            .write_image(img.as_raw(), width, height, image::ExtendedColorType::Rgb8)
            .map_err(|e| e.to_string())?,
        CaptureSurface::Rgba(img) => image::codecs::png::PngEncoder::new(&mut data)
            .write_image(img.as_raw(), width, height, image::ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())?,
    }
    Ok(data)
}

/// Pixel-centre even/odd scan conversion. Clip the loop limits before
/// iterating so zooming into a large copper pour stays bounded by the image.
fn raster_polygon(surface: &mut CaptureSurface, pts: &[XY], color: u32) {
    let [red, green, blue, alpha] = color.to_be_bytes();
    if alpha == 0 || pts.len() < 3 {
        return;
    }
    let alpha_u = alpha as u32;
    let (mut low, mut high) = (surface.height(), 0);
    let index = |x: f64| (x - 0.5).ceil() as u32;
    for &[_x, y] in pts {
        low = low.min(index(y));
        high = high.max(index(y));
    }
    let mut hits = Vec::with_capacity(4);
    for row in low..high.min(surface.height()) {
        let line = row as f64 + 0.5;
        hits.clear();
        let mut prev = pts[pts.len() - 1];
        for &q in pts {
            if (prev[1] > line) != (q[1] > line) {
                hits.push(index(
                    prev[0] + (q[0] - prev[0]) * (line - prev[1]) / (q[1] - prev[1]),
                ));
            }
            prev = q;
        }
        hits.sort_unstable();
        let w = surface.width();
        match surface {
            CaptureSurface::Rgb(img) => {
                for pair in hits.chunks_exact(2) {
                    for col in pair[0]..pair[1].min(w) {
                        let pixel = img.get_pixel_mut(col, row);
                        for (d, s) in pixel.0.iter_mut().zip([red, green, blue]) {
                            *d = ((alpha_u * s as u32 + (255 - alpha_u) * (*d as u32) + 127) / 255) as u8;
                        }
                    }
                }
            }
            CaptureSurface::Rgba(img) => {
                for pair in hits.chunks_exact(2) {
                    for col in pair[0]..pair[1].min(w) {
                        let pixel = img.get_pixel_mut(col, row);
                        if alpha == 255 || pixel.0[3] == 0 {
                            pixel.0 = [red, green, blue, alpha];
                        } else {
                            let da_u = u32::from(pixel.0[3]);
                            let inv_sa = 255 - alpha_u;
                            let out_a_num = alpha_u * 255 + da_u * inv_sa;
                            for (d, s) in pixel.0[..3].iter_mut().zip([red, green, blue]) {
                                let num = u32::from(s) * alpha_u * 255 + u32::from(*d) * da_u * inv_sa;
                                *d = ((num + out_a_num / 2) / out_a_num).min(255) as u8;
                            }
                            pixel.0[3] = ((out_a_num + 127) / 255).min(255) as u8;
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn snapshot_tracks_camera_visibility_highlights_and_markers() {
    let mut scene = Scene::new(vec![super::Item {
        id: 5,
        layer: 3,
        color: 0xff00ffff,
        shape: Shape::Rect([15., 4.], [4., 4.], 0., 0.),
    }]);
    let capture = |scene: &Scene| {
        image::load_from_memory(&capture_png(scene, ([15., 4.], 10.), 80, 60).unwrap())
            .unwrap()
            .to_rgb8()
    };
    assert_eq!(capture(&scene).get_pixel(40, 30).0, [255, 0, 255]);
    scene.highlighted.insert(5);
    assert_eq!(capture(&scene).get_pixel(40, 30).0, [72, 255, 243]);
    scene.hidden.insert(3);
    assert_eq!(capture(&scene).get_pixel(40, 30).0, [16, 22, 30]);
    scene.markers.push(super::Marker {
        at: [15., 4.],
        color: 0xff0000ff,
    });
    assert_eq!(capture(&scene).get_pixel(40, 30).0, [255, 0, 0]);
    // Host review markers render independently of DRC/ERC markers and `class::MARKERS`.
    scene.veiled |= super::class::MARKERS;
    assert_eq!(capture(&scene).get_pixel(40, 30).0, [16, 22, 30]);
    scene.host_markers.push(super::Marker {
        at: [15., 4.],
        color: 0xed459eff,
    });
    assert_eq!(capture(&scene).get_pixel(40, 30).0, [0xed, 0x45, 0x9e]);
    assert!(capture_png(&scene, ([0., 0.], 1.), u32::MAX, u32::MAX).is_err());
}

#[test]
fn a_picture_shows_strokes_thinner_than_its_pixels() {
    // Wherever each lies between two pixels.
    for i in 0..10 {
        let x = 3. + i as f64 * 0.01;
        let shapes = [Shape::Line([x, 1.], [x, 5.], 0.01), Shape::Line([1., x], [5., x], 0.01), Shape::Arc([3., 3.], x - 2., 0., 360., 0.01)];
        for (n, shape) in shapes.into_iter().enumerate() {
            let scene = Scene::new(vec![super::Item { id: 1, layer: 0, color: 0xff00ffff, shape }]);
            let shot = image::load_from_memory(&capture_png(&scene, ([3., 3.], 10.), 60, 60).unwrap()).unwrap().to_rgb8();
            let lit = |x, y| shot.get_pixel(x, y).0 == [255, 0, 255];
            let hits = if n == 1 { (0..60).filter(|&y| lit(20, y)).count() } else { (0..60).filter(|&x| lit(x, 30)).count() };
            assert_eq!(hits, if n == 2 { 2 } else { 1 }, "{n} at {x}");
        }
    }
}

#[test]
fn chunking_retains_order_and_observes_cancellation() {
    let scene = Scene::new(
        (0..CHUNK * 2 + 1)
            .map(|i| super::Item {
                id: i as u64,
                layer: 0,
                color: (i / CHUNK) as u32,
                shape: Shape::Line([0., 0.], [1., 1.], 0.1),
            })
            .collect(),
    );
    let t = Transform {
        scale: 1.,
        offset: [0., 0.],
        flipped: false,
    };
    let mut seen = Vec::new();
    tessellate(&scene, t, clip([100.; 2], MARGIN), None, vec![], |batch, last| {
        seen.push((batch.paths[0].1, last));
        true
    });
    assert_eq!(seen, [(0, false), (1, false), (2, true)]);
    let mut n = 0;
    tessellate(&scene, t, clip([100.; 2], MARGIN), None, vec![], |_, _| {
        n += 1;
        false
    });
    assert_eq!(n, 1);
}

#[test]
fn split_pours_merge_in_source_order_even_when_workers_finish_in_reverse() {
    let mut parts = Parts {
        remaining: 3,
        ..Default::default()
    };
    let batch = |color| {
        let mut batch = Batch::default();
        batch.rect(color, [0., 0., 1., 1.]);
        batch.flush();
        batch
    };
    assert!(parts.finish(900, batch(3)).is_none());
    assert!(parts.finish(20, batch(2)).is_none());
    let ready = parts.finish(0, batch(1)).unwrap();
    assert_eq!(
        ready.paths.iter().map(|p| p.1).collect::<Vec<_>>(),
        [1, 2, 3]
    );
}

#[test]
fn prepared_mesh_survives_handoff_and_revalidates_on_resize_or_style_change() {
    let mut scene = Scene::new(
        (0..CHUNK * 2 + 1)
            .map(|i| super::Item {
                id: i as u64,
                layer: 1,
                color: 0xffffffff,
                shape: Shape::Line([0., 0.], [10., 5.], 0.01),
            })
            .collect(),
    );
    let frame = [44., 32., 1208., 894.];
    let prepared =
        std::thread::scope(|scope| scope.spawn(|| prepare(&scene, frame)).join().unwrap());
    assert_eq!(prepared.cache.mesh.chunks.len(), 3);
    assert!(
        prepared
            .cache
            .mesh
            .chunks
            .iter()
            .all(|batch| !batch.paths.is_empty())
    );
    let first = prepared.cache.mesh.chunks[0].clone();
    let mut view = Viewport::default();
    view.adopt(prepared);
    ensure_mesh(None, &view, &view.cache, &scene, frame);
    let reused = || {
        Arc::ptr_eq(
            &first,
            &view.cache.borrow().as_ref().unwrap().mesh.chunks[0],
        )
    };
    assert!(reused());
    let smaller = [44., 32., 500., 350.];
    view.measure(smaller);
    ensure_mesh(None, &view, &view.cache, &scene, smaller);
    assert!(!reused());
    scene.hidden.insert(1);
    ensure_mesh(None, &view, &view.cache, &scene, smaller);
    assert!(
        view.cache
            .borrow()
            .as_ref()
            .unwrap()
            .mesh
            .chunks
            .iter()
            .all(|batch| batch.paths.is_empty())
    );
}

/// A picture of `scene`, and the cache after a zoom step from it: the next one is whole and none of it sent.
#[cfg(all(test, target_os = "linux"))]
fn zoomed(scene: &Scene) -> (Arc<Batch>, Cache) {
    let frame = [44., 32., 1208., 894.];
    let mut view = Viewport::default();
    view.adopt(prepare(scene, frame));
    let last = view.cache.borrow().as_ref().unwrap().mesh.blocks[0].drawn.clone();
    view.zoom(gpui::point(gpui::px(300.), gpui::px(300.)), 1.5);
    ensure_mesh(None, &view, &view.cache, scene, frame);
    let cache = view.cache.take().unwrap();
    assert!(cache.stream.is_none() && cache.unsent.len() == 3);
    (last, cache)
}

#[cfg(all(test, target_os = "linux"))]
fn dots() -> Scene {
    let dot = |i: usize| super::Item { id: i as u64, layer: 1, color: 0xffffffff, shape: Shape::Line([0., 0.], [10., 5.], 0.01) };
    Scene::new((0..CHUNK * BLOCK * 2 + 1).map(dot).collect())
}

#[test]
#[cfg(target_os = "linux")]
fn the_last_picture_stays_until_the_next_is_on_the_gpu() {
    let (last, mut cache) = zoomed(&dots());
    assert!(Arc::ptr_eq(&last, &cache.previous.as_ref().unwrap().blocks[0].drawn));
    let mut sent = vec![];
    while cache.previous.is_some() {
        let turn = cache.next();
        assert!(turn.len() == 1 || turn.iter().map(|b| b.vertices()).sum::<usize>() <= AHEAD);
        sent.extend(turn);
        cache.receive();
    }
    // What fits in one frame goes with the first that shows it.
    let left = cache.mesh.blocks.iter().map(|b| &b.drawn).filter(|c| !sent.iter().any(|s| Arc::ptr_eq(s, c)));
    assert!(!sent.is_empty() && left.map(|c| c.vertices()).sum::<usize>() <= AT_ONCE);
    assert!(cache.unsent.is_empty() && cache.settling == 0);
    // One that was never finished does not take its place.
    let (_, mut cache) = zoomed(&dots());
    cache.failed = true;
    cache.unsent.clear();
    cache.receive();
    assert!(cache.previous.is_some());
}

#[test]
#[cfg(target_os = "linux")]
fn a_change_goes_on_from_the_last_picture_that_was_ready() {
    let scene = dots();
    for (sent, failed, stays) in [(false, false, true), (true, false, false), (false, true, true), (true, true, true)] {
        let (last, mut cache) = zoomed(&scene);
        cache.failed = failed;
        if sent {
            cache.unsent.clear();
        }
        let shown = cache.retire(&scene).unwrap();
        assert_eq!(Arc::ptr_eq(&last, &shown.blocks[0].drawn), stays, "sent {sent}, failed {failed}");
    }
    // The first picture has none before it.
    let cache = prepare(&scene, [44., 32., 1208., 894.]).cache;
    assert!(cache.previous.is_none() && !cache.unsent.is_empty() && cache.retire(&scene).is_some());
}

#[test]
fn the_last_picture_stays_while_visibility_changes() {
    let mut scene = Scene::new(vec![super::Item {
        id: 1,
        layer: 1,
        color: 0xffffffff,
        shape: Shape::Line([0., 0.], [10., 5.], 0.01),
    }]);
    let frame = [44., 32., 1208., 894.];
    let mut view = Viewport::default();
    view.adopt(prepare(&scene, frame));
    let first = view.cache.borrow().as_ref().unwrap().mesh.chunks[0].clone();
    // The grid, markers and ratsnest are drawn over the picture, which stays as it is.
    scene.veiled = super::class::OVER;
    ensure_mesh(None, &view, &view.cache, &scene, frame);
    let cache = view.cache.take().unwrap();
    assert!(Arc::ptr_eq(&first, &cache.mesh.chunks[0]));
    // Anything else is drawn anew, behind the old picture.
    scene.veiled |= super::class::TRACKS;
    scene.hidden.insert(1);
    assert!(!cache.same_source(&scene));
    assert!(Arc::ptr_eq(&first, &cache.retire(&scene).unwrap().chunks[0]));
    // Another document never shows through.
    let cache = prepare(&scene, frame).cache;
    assert!(cache.retire(&Scene::new(scene.items().to_vec())).is_none());
}

#[test]
#[cfg(target_os = "linux")]
fn a_file_read_again_is_drawn_where_the_view_looks() {
    let mut last = Viewport::default();
    last.measure([44., 32., 1208., 894.]);
    last.fit(dots().bounds());
    last.zoom(gpui::point(gpui::px(300.), gpui::px(300.)), 1.5);
    let (frame, camera) = (last.frame().unwrap(), last.camera());
    // With a layer off, as it was.
    let mut again = dots();
    again.hidden.insert(7);
    let mut view = Viewport::default();
    view.adopt(Prepared::at(&again, frame, Some(camera)));
    assert_eq!((view.frame(), view.camera(), view.fitted()), (last.frame(), last.camera(), None));
    let first = view.cache.borrow().as_ref().unwrap().mesh.chunks[0].clone();
    ensure_mesh(None, &view, &view.cache, &again, frame);
    let cache = view.cache.take().unwrap();
    assert!(cache.stream.is_none() && cache.previous.is_none() && Arc::ptr_eq(&first, &cache.mesh.chunks[0]));
    assert!(Viewport::default().frame().is_none());
}

#[test]
fn cached_zoom_matches_new_projection() {
    let mesh = Mesh {
        transform: Transform {
            scale: 5.,
            offset: [6., 3.],
            flipped: false,
        },
        size: [800., 600.],
        margin: MARGIN,
        chunks: Vec::new(),
        blocks: Vec::new(),
        tiles: None,
    };
    let t = Transform {
        scale: 12.,
        offset: [-8., 66.],
        flipped: false,
    };
    let (zoom, delta) = mesh.placement(t);
    let p = [-10., 3.];
    let a = mesh.transform.project(p);
    for i in 0..2 {
        assert!((a[i] * zoom + delta[i] - t.project(p)[i]).abs() < 1e-10);
    }
}

#[test]
fn inserted_and_removed_tracks_reuse_shifted_meshes() {
    use super::{Item, Shape};
    use std::sync::Arc;
    let item = |id| Item {
        id,
        layer: 0,
        color: 0xcc5566ff,
        shape: Shape::Line([0., 0.], [2., 1.], 0.01),
    };
    let mut scene = Scene::new((0..5 * CHUNK as u64).map(item).collect());
    scene.selected.extend([10, 11]);
    scene.highlighted.insert(12);
    scene.hidden.insert(13);
    scene.overlay.push(item(9000));
    let transform = Transform {
        scale: 4.,
        offset: [5., 5.],
        flipped: false,
    };
    let size = [100., 100.];
    let mut chunks = Vec::new();
    tessellate(&scene, transform, clip(size, MARGIN), None, vec![], |batch, _| {
        chunks.push(batch);
        true
    });
    let cache = Cache {
        scene: scene.clone(),
        mesh: Mesh {
            transform,
            size,
            margin: MARGIN,
            chunks,
            blocks: Vec::new(),
        tiles: None,
        },
        previous: None,
        stream: None,
        unsent: vec![],
        settling: 0,
        failed: false,
    };
    let mut next = scene.items().to_vec();
    next.remove(10);
    next.insert(CHUNK * 3 + 20, item(6000));
    scene.refresh_from(Scene::new(next.clone()));
    assert_eq!(scene.items(), next);
    assert_eq!(scene.selected, [11].into_iter().collect());
    assert!(scene.highlighted.contains(&12) && scene.hidden.contains(&13));
    assert_eq!(scene.overlay, [item(9000)]);
    let reused = cache.reuse(&scene);
    let reused_count: usize = scene
        .revisions
        .iter()
        .zip(&reused)
        .filter(|(_, m)| m.is_some())
        .map(|(r, _)| r.range.len())
        .sum();
    assert_eq!(reused_count, 3 * CHUNK);
    let mut new = Vec::new();
    tessellate(&scene, transform, clip(size, MARGIN), None, reused, |batch, _| {
        new.push(batch);
        true
    });
    for i in [1, 2, 4] {
        assert!(new.iter().any(|m| Arc::ptr_eq(m, &cache.mesh.chunks[i])));
    }
    let revisions = scene.revisions.clone();
    scene.refresh_from(Scene::new(next));
    assert!(Arc::ptr_eq(&scene.revisions, &revisions));
    scene.apply_delta(&[20], vec![item(7000)]);
    assert_eq!(scene.items().last().unwrap().id, 7000);
    assert_eq!(
        scene
            .revisions
            .iter()
            .flat_map(|r| r.range.clone())
            .collect::<Vec<_>>(),
        (0..5 * CHUNK).collect::<Vec<_>>()
    );
}

#[test]
fn a_lit_net_leaves_the_other_pads_of_its_footprint() {
    let pad = |x: f64| super::Item { id: 7, layer: 0, color: 0xc83434ff, shape: Shape::Rect([x, 5.], [2., 2.], 0., 0.) };
    let mut scene = Scene::new(vec![pad(2.), pad(6.)]);
    scene.nets = [super::net_key("VBUS"), super::net_key("GND")].into();
    scene.lit_nets.insert(super::net_key("GND"));
    let at = |scene: &Scene| {
        let shot = image::load_from_memory(&capture_png(scene, ([4., 5.], 10.), 80, 40).unwrap()).unwrap().to_rgb8();
        [20, 60].map(|x| shot.get_pixel(x, 20).0)
    };
    assert_eq!(at(&scene), [[200, 52, 52], [72, 255, 243]]);
    scene.lit_nets.clear();
    assert_eq!(at(&scene), [[200, 52, 52]; 2]);
}

#[test]
fn a_picture_with_the_whole_scene_serves_any_pan() {
    let line = |id, a, b| super::Item { id, layer: 1, color: 0xffffffff, shape: Shape::Line(a, b, 0.01) };
    let mut scene = Scene::new(vec![line(1, [0., 0.], [10., 5.])]);
    let frame = [44., 32., 800., 600.];
    let mesh = Mesh { transform: Transform { scale: 20., offset: [10., 10.], flipped: false }, size: [800., 600.], margin: MARGIN, tiles: None, chunks: Vec::new(), blocks: Vec::new() };
    let at = |scale, x| Transform { scale, offset: [x, 42.], flipped: false };
    assert!(mesh.covers(at(20., 54.), frame, &scene));
    assert!(mesh.covers(at(20., -5000.), frame, &scene), "nothing was left out that the pan could bring in");
    assert!(!mesh.covers(at(21., 54.), frame, &scene), "another scale needs its own curves");
    // What lies past the margin was left out, so a far pan needs a new picture and a short one does not.
    scene.apply_delta(&[], vec![line(2, [100., 0.], [101., 0.])]);
    assert!(mesh.covers(at(20., 0.), frame, &scene));
    assert!(!mesh.covers(at(20., -900.), frame, &scene));
    assert!(!mesh.covers(Transform { scale: 20., offset: [54., 42.], flipped: true }, frame, &scene));
}

#[test]
fn high_contrast_dims_hides_and_flipped_shapes_survive_culling() {
    use super::{HighContrastMode, Item};
    assert_eq!(HighContrastMode::Normal.toggle(), HighContrastMode::Dimmed);
    assert_eq!(HighContrastMode::Dimmed.toggle(), HighContrastMode::Normal);
    assert_eq!(HighContrastMode::Hidden.toggle(), HighContrastMode::Normal);
    assert_eq!(HighContrastMode::Normal.cycle(), HighContrastMode::Dimmed);
    assert_eq!(HighContrastMode::Dimmed.cycle(), HighContrastMode::Hidden);
    assert_eq!(HighContrastMode::Hidden.cycle(), HighContrastMode::Normal);

    let mut scene = Scene::new(vec![
        Item { id: 1, layer: 0, color: 0xc83434ff, shape: Shape::Line([0., 0.], [4., 0.], 0.25) },
        Item { id: 2, layer: 2, color: 0x3464c8ff, shape: Shape::Line([0., 2.], [4., 2.], 0.25) },
    ]);
    scene.active_layer = Some(0);
    let collect_colors = |scene: &Scene, flipped: bool| {
        let mut batch = Batch::default();
        let t = Transform { scale: 10., offset: [50., 50.], flipped };
        let frame = [0., 0., 100., 100.];
        geometry(&mut batch, scene, t, frame, false, scene.items.iter().enumerate().map(|(i, item)| (item, scene.boxes[i])));
        batch.flush();
        batch.paths.into_iter().map(|(_, c)| c).collect::<Vec<_>>()
    };
    assert_eq!(collect_colors(&scene, false), vec![0xc83434ff, 0x3464c8ff]);
    assert_eq!(collect_colors(&scene, true), vec![0xc83434ff, 0x3464c8ff]);
    scene.high_contrast = HighContrastMode::Dimmed;
    assert_eq!(collect_colors(&scene, false), vec![0xc83434ff, 0x3464c833]);
    assert!(scene.shows(0) && scene.shows(1));
    scene.high_contrast = HighContrastMode::Hidden;
    assert_eq!(collect_colors(&scene, false), vec![0xc83434ff]);
    assert!(scene.shows(0) && !scene.shows(1));
}

#[test]
fn sketch_modes_and_layer_alpha_stepping() {
    use super::{Item, class, sketch};
    let mut scene = Scene::new(vec![
        Item { id: 1, layer: 0, color: 0xc83434ff, shape: Shape::Line([0., 0.], [4., 0.], 1.0) },
        Item { id: 2, layer: 0, color: 0xc83434ff, shape: Shape::Circle([2., 2.], 0.8, 0.) },
        Item { id: 3, layer: 0, color: 0xc83434ff, shape: Shape::Rect([5., 2.], [2., 1.], 0., 0.) },
    ]);
    scene.classes = std::sync::Arc::from([class::TRACKS, class::VIAS, class::PADS]);
    assert!(!item_sketched(&scene, &scene.items[0]));
    scene.sketch = sketch::TRACKS;
    assert!(item_sketched(&scene, &scene.items[0]) && !item_sketched(&scene, &scene.items[1]));
    scene.sketch = sketch::VIAS | sketch::PADS;
    assert!(!item_sketched(&scene, &scene.items[0]) && item_sketched(&scene, &scene.items[1]) && item_sketched(&scene, &scene.items[2]));
    // Layer alpha multiplier clamps to [51, 255] (~20%..100%) in 13-unit (~5%) steps
    // and scales per-item alpha (e.g. a 0x52 filled zone) without clobbering scene.colors.
    let zone = Scene::new(vec![Item {
        id: 1,
        layer: 0,
        color: 0xc8343452,
        shape: Shape::Line([0., 0.], [4., 0.], 0.25),
    }]);
    let mut zone = zone;
    let painted_alpha = |s: &Scene| {
        let mut batch = Batch::default();
        let t = Transform { scale: 10., offset: [50., 50.], flipped: false };
        geometry(&mut batch, s, t, [0., 0., 100., 100.], false, s.items.iter().enumerate().map(|(i, it)| (it, s.boxes[i])));
        batch.flush();
        batch.paths[0].1 & 0xff
    };
    assert_eq!(painted_alpha(&zone), 0x52);
    // Pressing '}' at max leaves the layer untouched.
    assert_eq!(zone.step_layer_alpha(0, 0xc83434ff, true), 255);
    assert!(zone.layer_alpha.is_empty() && zone.colors.is_empty());
    assert_eq!(painted_alpha(&zone), 0x52);
    // Pressing '{' scales 0x52 (82) down to 78, never up to 242; '}' restores exact 0x52.
    assert_eq!(zone.step_layer_alpha(0, 0xc83434ff, false), 242);
    assert_eq!(painted_alpha(&zone), 78);
    assert_eq!(zone.step_layer_alpha(0, 0xc83434ff, true), 255);
    assert!(zone.layer_alpha.is_empty());
    assert_eq!(painted_alpha(&zone), 0x52);
    for _ in 0..30 {
        zone.step_layer_alpha(0, 0xc83434ff, false);
    }
    assert_eq!(zone.layer_alpha.get(&0).copied(), Some(51));
    assert_eq!(zone.step_layer_alpha(0, 0xc83434ff, true), 64);
    // Regression control: in Dimmed mode, inactive alpha must never exceed active alpha
    // for any multiplier in [51, 255], including 0x52 fills at 51..=73.
    zone.high_contrast = super::HighContrastMode::Dimmed;
    for mult in 51u8..=255 {
        zone.layer_alpha.insert(0, mult);
        zone.active_layer = Some(0);
        let active_a = painted_alpha(&zone);
        zone.active_layer = Some(2);
        let inactive_a = painted_alpha(&zone);
        assert!(inactive_a <= active_a, "mult={mult}: inactive {inactive_a} > active {active_a}");
    }
}

#[test]
fn ratsnest_mode_cycle_and_local_ratsnest_filter() {
    use super::{AirwireMeta, HighContrastMode, Item, RatsnestMode, class};
    let mut scene = Scene::new(vec![
        // Surrounding visible Edge.Cuts outline (layer 44) must never keep hidden-copper airwires visible.
        Item { id: 99, layer: 44, color: 0xffffffff, shape: Shape::Rect([25., 10.], [60., 30.], 0., 0.) },
    ]);
    scene.airwires = std::sync::Arc::from([[[10., 10.], [30., 10.]], [[40., 10.], [50., 10.]]]);
    scene.airwire_meta = std::sync::Arc::from([
        AirwireMeta { layers: [1 << 0, 1 << 2], owners: [1, 2], pads: [1001, 2001], net: 0 }, // R1.1 (F.Cu) <-> U2.1 (B.Cu)
        AirwireMeta { layers: [1 << 0, 1 << 0], owners: [1, 4], pads: [1002, 4001], net: 0 }, // R1.2 (F.Cu) <-> U4.1 (F.Cu)
    ]);
    let t = Transform { scale: 1., offset: [0., 0.], flipped: false };
    let count_wires = |s: &Scene| {
        let mut batch = Batch::default();
        overlays(&mut batch, s, t, [0., 0., 100., 50.], false, false);
        batch.flush();
        batch.paths.iter().filter(|(_, c)| *c == 0xe6fbffd8).count()
    };
    assert_eq!(count_wires(&scene), 1); // Both airwires batched into 1 same-color path.
    // Hide only layer 2 in Visible mode: (10,10)->(30,10) drops out while (40,10)->(50,10) stays.
    scene.ratsnest_mode = RatsnestMode::Visible;
    scene.hidden.insert(2);
    assert_eq!(count_wires(&scene), 1);
    // Hide layer 0 too: both drop out even with visible Edge.Cuts rectangle surrounding them.
    scene.hidden.insert(0);
    assert_eq!(count_wires(&scene), 0);
    // HighContrast::Hidden with active_layer=0 and no manually hidden layers filters out layer-2 wire.
    scene.hidden.clear();
    scene.high_contrast = HighContrastMode::Hidden;
    scene.active_layer = Some(0);
    // Remove the F.Cu<->F.Cu wire to check F.Cu<->B.Cu alone drops out under HighContrast::Hidden.
    scene.airwires = std::sync::Arc::from([[[10., 10.], [30., 10.]]]);
    scene.airwire_meta = std::sync::Arc::from([AirwireMeta { layers: [1 << 0, 1 << 2], owners: [1, 2], pads: [1001, 2001], net: 0 }]);
    assert_eq!(count_wires(&scene), 0);
    // Local ratsnest: on global All, toggling pad R1.1 (1001) hides ONLY R1.1's edge while keeping R1.2 (1002).
    scene.high_contrast = HighContrastMode::Normal;
    scene.ratsnest_mode = RatsnestMode::All;
    scene.airwires = std::sync::Arc::from([[[10., 10.], [30., 10.]], [[40., 10.], [50., 10.]]]);
    scene.airwire_meta = std::sync::Arc::from([
        AirwireMeta { layers: [1 << 0, 1 << 2], owners: [1, 2], pads: [1001, 2001], net: 0 },
        AirwireMeta { layers: [1 << 0, 1 << 0], owners: [1, 4], pads: [1002, 4001], net: 0 },
    ]);
    scene.local_ratsnest_ids.insert(1001);
    assert_eq!(count_wires(&scene), 1); // R1.2 still shown!
    scene.local_ratsnest_ids.insert(1002);
    assert_eq!(count_wires(&scene), 0); // Both hidden!
    // Toggling footprint body R1 expands to its pads [1001, 1002], then toggling R1.1 (1001) leaves R1.2 visible alone.
    scene.veiled |= class::RATSNEST;
    scene.local_ratsnest_ids.clear();
    assert_eq!(count_wires(&scene), 0);
    scene.local_ratsnest_ids.insert(1001);
    scene.local_ratsnest_ids.insert(1002);
    assert_eq!(count_wires(&scene), 1); // Both R1.1 and R1.2 shown.
    scene.local_ratsnest_ids.remove(&1001);
    assert_eq!(count_wires(&scene), 1); // R1.2 stays visible alone!
    scene.local_ratsnest_ids.remove(&1002);
    assert_eq!(count_wires(&scene), 0); // Both off again.
    // Visibility gate applies after XOR: toggling pad 1001 with B.Cu hidden in Visible
    // must NOT draw the hidden F.Cu->B.Cu edge whether global ratsnest is on or off.
    scene.ratsnest_mode = RatsnestMode::Visible;
    scene.hidden.insert(2);
    scene.veiled &= !class::RATSNEST;
    scene.local_ratsnest_ids.clear();
    scene.local_ratsnest_ids.insert(1001);
    assert_eq!(count_wires(&scene), 1); // Only R1.2 (F.Cu<->F.Cu) draws, not hidden R1.1.
    scene.veiled |= class::RATSNEST;
    assert_eq!(count_wires(&scene), 0); // Global off + pad 1001 toggled still hidden by Visible gate.
}

#[test]
fn curved_ratsnest_matches_kicad_cubic_culling_and_flip() {
    let t = Transform { scale: 1., offset: [0., 0.], flipped: false };
    let (p0, pc, p3) = curved_airwire_control([0., -5.], [100., -5.], t);
    assert_eq!(pc, [50., 5.]);
    let q25 = cubic_point(p0, pc, pc, p3, 0.25);
    let q50 = cubic_point(p0, pc, pc, p3, 0.5);
    assert!((q25[0] - 29.6875).abs() < 1e-9);
    assert!((q50[0] - 50.).abs() < 1e-9 && (q50[1] - 2.5).abs() < 1e-9);
    // Viewport y >= 0 must NOT cull the curved airwire even though both endpoints are at y = -5.
    let mut scene = Scene::default();
    scene.airwires = std::sync::Arc::from([[[0., -5.], [100., -5.]]]);
    scene.curved_ratsnest = true;
    let mut batch = Batch::default();
    overlays(&mut batch, &scene, t, [0., 0., 100., 50.], false, false);
    batch.flush();
    assert!(!batch.paths.is_empty(), "curved airwire bowing into y >= 0 must not be culled");
    // Flipped transform mirrors the board-space control point consistently with the board.
    let tf = Transform { scale: 1., offset: [100., 0.], flipped: true };
    let (_, pc_flip, _) = curved_airwire_control([0., -5.], [100., -5.], tf);
    assert_eq!(pc_flip, [50., 5.]);
}

#[test]
fn areas_of_one_colour_share_a_path_and_lose_nothing() {
    let square = |x: f64| [[x, 0.], [x + 10., 0.], [x + 10., 10.], [x, 10.]];
    // A frame round a hole, its outline cut open once as pours are saved.
    let holed = [[0., 0.], [30., 0.], [30., 30.], [0., 30.], [0., 0.], [10., 10.], [10., 20.], [20., 20.], [20., 10.], [10., 10.]];
    let size = |shapes: &[(u32, &[XY])]| {
        let mut batch = Batch::default();
        for (color, points) in shapes {
            batch.area(*color, points);
        }
        batch.flush();
        batch.paths.iter().map(|(path, color)| (*color, path.vertex_count())).collect::<Vec<_>>()
    };
    let (a, b) = (square(0.), square(5.));
    // They overlap, and still each keeps its triangles.
    assert_eq!(size(&[(1, &a), (1, &b)]), [(1, 12)]);
    let one = size(&[(1, &holed)])[0].1;
    assert_eq!(size(&[(1, &holed), (1, &a), (1, &holed)]), [(1, 2 * one + 6)]);
    // Another colour between them keeps its place.
    assert_eq!(size(&[(1, &a), (2, &b), (1, &a)]), [(1, 6), (2, 6), (1, 6)]);
    // Bounds take in what was added, or it would be clipped.
    let mut batch = Batch::default();
    batch.rect(1, [0., 0., 1., 1.]);
    batch.area(1, &square(50.));
    batch.flush();
    let mut whole = Batch::default();
    whole.area(1, &[[0., 0.], [60., 0.], [60., 10.], [0., 10.]]);
    whole.flush();
    assert_eq!(batch.paths[0].0.bounds(), whole.paths[0].0.bounds());
    // A full path takes no more.
    let mut batch = Batch::default();
    for _ in 0..FULL / 6 + 2 {
        batch.area(1, &a);
    }
    batch.flush();
    assert_eq!(batch.paths.len(), 2);
}

#[test]
fn dots_and_round_ends_keep_their_size() {
    // Twice the area of each corner's triangle, all turning the same way or the outline is not convex.
    let area = |v: &[XY]| {
        let turn = |a: XY, b: XY, c: XY| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        assert!((0..v.len()).all(|i| turn(v[i], v[(i + 1) % v.len()], v[(i + 2) % v.len()]) > -1e-9));
        v[1..].windows(2).map(|w| turn(v[0], w[0], w[1])).sum::<f64>() * 0.5
    };
    for r in [0.2, 0.4339, 0.434, 0.439, 1.0999, 1.1, 1.9999] {
        let dot = disk([50., 50.], r);
        assert!((area(&dot) / (PI * r * r) - 1.).abs() < 1e-3 && dot.len() <= 8, "{r}");
        assert!(dot.iter().all(|p| (p[0] - 50.).hypot(p[1] - 50.) < r + 0.11));
    }
    for (r, len) in [(0.8, 0.1), (1.4, 9.), (1.6, 4.), (10., 7.), (200., 1000.)] {
        for (s, c) in [0.3, 1.9, 3.1, 5.5_f64].map(f64::sin_cos) {
            let whole = len * 2. * r + PI * r * r;
            let got = area(&capsule([50., 50.], [50. + len * c, 50. + len * s], r));
            assert!(got <= whole && whole - got < (PI * r * r * 0.1).min(PI * 2. * r * 0.25), "{r} {len}: {got} of {whole}");
        }
    }
    // A single point is a dot, thin or not. Turns too small to see go, the ends stay.
    let drawn = |points: Vec<XY>, width| {
        let mut batch = Batch::default();
        batch.strokes(1, points.into_iter(), width);
        batch.flush();
        batch.vertices()
    };
    assert_eq!((drawn(vec![[5., 5.]], 1.), drawn(vec![[5., 5.]], 3.), drawn(vec![], 2.)), (12, 18, 0));
    assert_eq!(drawn(vec![[0., 0.], [0.05, 0.], [3., 0.]], 1.), 6);
    assert_eq!(drawn(vec![[0., 0.], [3., 0.], [1., 0.]], 1.), 12, "a line back over itself");
    assert_eq!(drawn(vec![[0., 0.], [3., 0.], [3., 3.], [0., 0.]], 1.), 18);
    // Half a circle of 60 points stays round.
    let few = drawn((0..60).map(|i| (PI * i as f64 / 59.).sin_cos()).map(|(s, c)| [4. * c, 4. * s]).collect(), 1.) / 6;
    assert!((6..=10).contains(&few), "{few}");
}

#[test]
#[ignore = "real Blood library and KB_TEST_BOARD: prints what a picture's vertices are for"]
fn where_the_vertices_go() {
    let path = std::path::PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap());
    let scene = crate::engine::Document::open(&path).unwrap().scene().unwrap();
    let [l, u, r, d] = scene.bounds.unwrap();
    let size = [716., 660.];
    let fit = (size[0] / (r - l)).min(size[1] / (d - u)) * 0.9;
    std::thread::scope(|threads| {
        for zoom in [1., 1.25, 2., 3., 5., 7.45] {
            let scene = &scene;
            threads.spawn(move || {
                let scale = fit * zoom;
                let t = Transform { scale, offset: [size[0] * 0.5 - (l + r) * 0.5 * scale, size[1] * 0.5 - (u + d) * 0.5 * scale], flipped: false };
                let mut all = std::collections::BTreeMap::<String, (usize, usize)>::new();
                for (i, item) in scene.items.iter().enumerate() {
                    let mut batch = Batch::default();
                    let frame = [-MARGIN, -MARGIN, size[0] + MARGIN, size[1] + MARGIN];
                    geometry(&mut batch, scene, t, frame, false, std::iter::once((item, scene.boxes[i])));
                    batch.flush();
                    let wide = |w: f64| if w * scale > 1.5 { "wide" } else { "thin" };
                    let kind = match &item.shape {
                        Shape::Line(_, _, w) => format!("line {}", wide(*w)),
                        Shape::Circle(_, r, w) if *w <= 0. => format!("disk {}", if r * scale < 1.5 { "small" } else { "large" }),
                        Shape::Circle(..) => "ring".into(),
                        Shape::Arc(..) => "arc".into(),
                        Shape::Rect(_, _, _, r) => format!("pad {}", if *r > 0. { "round" } else { "square" }),
                        Shape::Text(..) => "text".into(),
                        Shape::Strokes(_, w, ..) => format!("letters {}", wide(*w)),
                        Shape::Polygon(_, w) if *w > 0. => format!("outline {}", wide(*w)),
                        Shape::Polygon(..) => "area".into(),
                    };
                    let n = batch.vertices();
                    if n > 0 {
                        let sum = all.entry(kind).or_default();
                        *sum = (sum.0 + 1, sum.1 + n);
                    }
                }
                let total: usize = all.values().map(|v| v.1).sum();
                eprintln!("zoom {zoom}: {total} vertices {all:?}");
            });
        }
    });
}

#[test]
#[ignore = "real Blood library and KB_TEST_BOARD: full CPU pipeline timing breakdown"]
fn profile_board_pipeline() {
    let path = std::path::PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap());
    let t0 = std::time::Instant::now();
    let mut doc = crate::engine::Document::open(&path).unwrap();
    let t_open = t0.elapsed();
    let t1 = std::time::Instant::now();
    let scene = doc.scene().unwrap();
    let t_scene = t1.elapsed();
    let t2 = std::time::Instant::now();
    let unrouted = doc.unrouted().unwrap();
    let t_unrouted = t2.elapsed();

    let frame = [0., 0., 1400., 900.];
    let t3 = std::time::Instant::now();
    let prepared = prepare(&scene, frame);
    let t_prep = t3.elapsed();
    let chunks = prepared.cache.mesh.chunks.len();
    let raw_paths: usize = prepared.cache.mesh.chunks.iter().map(|c| c.paths.len()).sum();
    let Seen { paths: draw_paths, vertices: total_verts } = prepared.cache.mesh.whole();
    let max_path_verts = prepared.cache.mesh.blocks.iter().flat_map(|b| &b.drawn.paths).map(|(p, _)| p.vertex_count()).max().unwrap_or(0);
    let non_empty_chunks = prepared.cache.mesh.chunks.iter().filter(|c| !c.paths.is_empty()).count();
    eprintln!(
        "LOAD: open={:.1}ms scene={:.1}ms unrouted={:.1}ms ({} airwires) prepare={:.1}ms",
        t_open.as_secs_f64() * 1000.0,
        t_scene.as_secs_f64() * 1000.0,
        t_unrouted.as_secs_f64() * 1000.0,
        unrouted.len(),
        t_prep.as_secs_f64() * 1000.0,
    );
    eprintln!(
        "SCENE: items={} revisions={} nets={} worksheet={} | MESH(1x): chunks={chunks} (nonempty={non_empty_chunks}) raw_paths={raw_paths} draw_paths={draw_paths} verts={total_verts} max_path={max_path_verts}",
        scene.items.len(),
        scene.revisions.len(),
        scene.net_names.len(),
        scene.worksheet.len(),
    );

    // Item breakdown by layer & shape
    let mut by_layer = std::collections::BTreeMap::<i32, usize>::new();
    let mut by_shape = std::collections::BTreeMap::<&'static str, usize>::new();
    for item in scene.items.iter() {
        *by_layer.entry(item.layer).or_default() += 1;
        let k = match &item.shape {
            Shape::Line(..) => "Line",
            Shape::Circle(..) => "Circle",
            Shape::Polygon(_, w) if *w > 0. => "PolyStroke",
            Shape::Polygon(..) => "PolyFill",
            Shape::Text(..) => "Text",
            Shape::Strokes(..) => "Strokes",
            Shape::Rect(..) => "Rect",
            Shape::Arc(..) => "Arc",
        };
        *by_shape.entry(k).or_default() += 1;
    }
    eprintln!("SHAPES: {by_shape:?}");
    eprintln!("LAYERS(top): {:?}", by_layer);

    let [l, u, r, d] = scene.bounds.unwrap();
    let fit = (frame[2] / (r - l)).min(frame[3] / (d - u)) * 0.9;
    let cx = (l + r) * 0.5;
    let cy = (u + d) * 0.5;

    for zoom in [1.0, 2.0, 5.0, 15.0, 40.0] {
        let scale = fit * zoom;
        let t = Transform { scale, offset: [frame[2] * 0.5 - cx * scale, frame[3] * 0.5 - cy * scale], flipped: false };
        let mut view = Viewport::default();
        view.measure(frame);
        view.set_camera([cx, cy], scale);

        let tg = std::time::Instant::now();
        let mut gb = Batch::default();
        gb.grid(&view, frame, false, scene.grid_colors);
        gb.flush();
        let d_grid = tg.elapsed();

        let tl = std::time::Instant::now();
        let mut lb = Batch::default();
        draw_net_labels(&mut lb, &scene, t, frame, false);
        lb.flush();
        let d_labels = tl.elapsed();

        let to = std::time::Instant::now();
        let mut ob = Batch::default();
        overlays(&mut ob, &scene, t, frame, false, false);
        ob.flush();
        let d_over = to.elapsed();

        let tm = std::time::Instant::now();
        let p_zoom = Prepared::at(&scene, frame, Some(([cx, cy], scale)));
        let d_mesh = tm.elapsed();
        let Seen { paths: zp, vertices: zv } = p_zoom.cache.mesh.whole();
        let (mut sp, mut sv) = (0, 0);
        for (path, ..) in p_zoom.cache.mesh.shown(t, frame) {
            (sp, sv) = (sp + 1, sv + path.vertex_count());
        }

        eprintln!(
            "ZOOM {zoom:>4.1}x (scale={scale:>6.2}px/mm): rebuild={:>6.1}ms ({zp:>5}p, {zv:>7}v, in sight {sp:>4}p, {sv:>7}v) | grid={:>5.2}ms ({}v) | labels={:>5.2}ms ({}p, {}v) | over={:>5.2}ms ({}p, {}v)",
            d_mesh.as_secs_f64() * 1000.0,
            d_grid.as_secs_f64() * 1000.0,
            gb.vertices(),
            d_labels.as_secs_f64() * 1000.0,
            lb.paths.len(),
            lb.vertices(),
            d_over.as_secs_f64() * 1000.0,
            ob.paths.len(),
            ob.vertices(),
        );
    }
}

#[test]
fn a_directive_label_stays_in_sight_while_it_is_selected() {
    use super::{Item, class};
    let mut scene = Scene::new(vec![Item { id: 1, layer: 0, color: 0xc83434ff, shape: Shape::Circle([10., 10.], 1., 0.) }]);
    scene.classes = [class::DIRECTIVES].into();
    scene.veiled = class::DIRECTIVES;
    let drawn = |s: &Scene| {
        let mut batch = Batch::default();
        overlays(&mut batch, s, Transform { scale: 1., offset: [0., 0.], flipped: false }, [0., 0., 50., 50.], false, false);
        batch.flush();
        batch.paths.len()
    };
    scene.highlighted.insert(1);
    assert_eq!(drawn(&scene), 0);
    scene.selected.insert(1);
    assert!(drawn(&scene) > 0 && !scene.shows(0));
    // Another kind that is off is not drawn, selected or not.
    scene.classes = [class::TEXT].into();
    scene.veiled = class::TEXT;
    assert_eq!(drawn(&scene), 0);
    scene.selected.clear();
    scene.unseen = [Item { id: 0, layer: 0, color: 0x737378ff, shape: Shape::Circle([10., 10.], 1., 0.) }].into();
    assert!(drawn(&scene) > 0);
}

#[test]
fn net_color_mode_cycles_and_overrides_copper_and_ratsnest() {
    use super::{AirwireMeta, Item, NetColorMode, net_key};
    assert_eq!(NetColorMode::default(), NetColorMode::Ratsnest);
    assert_eq!(NetColorMode::All.cycle(), NetColorMode::Ratsnest);
    assert_eq!(NetColorMode::Ratsnest.cycle(), NetColorMode::Off);
    assert_eq!(NetColorMode::Off.cycle(), NetColorMode::All);

    let gnd = net_key("GND");
    let mut scene = Scene::new(vec![
        Item { id: 1, layer: 0, color: 0xc83434ff, shape: Shape::Line([0., 0.], [10., 0.], 0.5) },  // F.Cu (0)
        Item { id: 2, layer: 32, color: 0x3488c8ff, shape: Shape::Line([0., 2.], [10., 2.], 0.5) }, // In15.Cu (32)
        Item { id: 3, layer: 62, color: 0x8834c8ff, shape: Shape::Line([0., 4.], [10., 4.], 0.5) }, // In30.Cu (62)
        Item { id: 4, layer: 1, color: 0x888888ff, shape: Shape::Rect([5., 0.], [1., 1.], 0., 0.) }, // F.Mask (1, non-copper)
    ]);
    scene.nets = [gnd, gnd, gnd, gnd].into();
    scene.copper_layers = [0, 32, 62].into_iter().collect();
    scene.net_colors.insert(gnd, 0x22cc44ff);
    scene.airwires = std::sync::Arc::from([[[0., 0.], [10., 0.]]]);
    scene.airwire_meta = std::sync::Arc::from([AirwireMeta { layers: [1, 1], owners: [1, 2], pads: [101, 201], net: gnd }]);
    let t = Transform { scale: 1., offset: [0., 0.], flipped: false };

    let item_color = |s: &Scene, idx: usize| {
        let mut b = Batch::default();
        let it = &s.items[idx];
        geometry(&mut b, s, t, [-5., -5., 20., 20.], false, std::iter::once((it, it.bounds())));
        b.flush();
        b.paths[0].1
    };
    let wire_color = |s: &Scene| {
        let mut b = Batch::default();
        overlays(&mut b, s, t, [-5., -5., 20., 20.], false, false);
        b.flush();
        b.paths[0].1
    };

    // Default Ratsnest: copper keeps layer color, airwire uses net color (with 0xd8 alpha).
    assert_eq!(item_color(&scene, 0), 0xc83434ff);
    assert_eq!(item_color(&scene, 1), 0x3488c8ff);
    assert_eq!(item_color(&scene, 2), 0x8834c8ff);
    assert_eq!(item_color(&scene, 3), 0x888888ff);
    assert_eq!(wire_color(&scene), 0x22cc44d8);
    // All: F.Cu (0), In15.Cu (32), and In30.Cu (62) take net color, while F.Mask (1) stays at its layer color.
    scene.net_color_mode = NetColorMode::All;
    assert_eq!(item_color(&scene, 0), 0x22cc44ff);
    assert_eq!(item_color(&scene, 1), 0x22cc44ff);
    assert_eq!(item_color(&scene, 2), 0x22cc44ff);
    assert_eq!(item_color(&scene, 3), 0x888888ff);
    assert_eq!(wire_color(&scene), 0x22cc44d8);
    // Off: both copper and airwire use default colors.
    scene.net_color_mode = NetColorMode::Off;
    assert_eq!(item_color(&scene, 0), 0xc83434ff);
    assert_eq!(item_color(&scene, 1), 0x3488c8ff);
    assert_eq!(item_color(&scene, 2), 0x8834c8ff);
    assert_eq!(item_color(&scene, 3), 0x888888ff);
    assert_eq!(wire_color(&scene), 0xe6fbffd8);
}

#[test]
fn upright_angle_and_net_labels_draw_when_zoomed_in() {
    use super::{Item, class};
    assert!((upright_angle(0.0) - 0.0).abs() < 1e-6);
    assert!((upright_angle(45.0) - 45.0).abs() < 1e-6);
    assert!((upright_angle(90.0) - 90.0).abs() < 1e-6);
    assert!((upright_angle(180.0) - 0.0).abs() < 1e-6);
    assert!((upright_angle(135.0) - (-45.0)).abs() < 1e-6);
    assert!((upright_angle(270.0) - 90.0).abs() < 1e-6);
    assert!((upright_angle(-90.0) - 90.0).abs() < 1e-6);
    assert!((upright_angle(-45.0) - (-45.0)).abs() < 1e-6);

    let item = |id, shape| Item { id, layer: 0, color: 0xff, shape };
    let scene = super::labels::named(vec![
        (item(1, Shape::Rect([10.0, 10.0], [1.6, 0.8], 0., 0.)), class::PADS, "GND"),
        (item(2, Shape::Line([17.0, 10.0], [23.0, 10.0], 0.5)), class::TRACKS, "+48V"),
        (item(3, Shape::Circle([30.0, 10.0], 0.4, 0.)), class::VIAS, "GND"),
    ]);
    let count = |scale: f64| {
        let mut b = Batch::default();
        draw_net_labels(&mut b, &scene, Transform { scale, offset: [0.0, 0.0], flipped: false }, [0.0, 0.0, 2000.0, 1000.0], false);
        b.flush();
        b.vertices()
    };
    assert_eq!(count(4.0), 0, "zoomed out should skip tiny net labels");
    assert!(count(35.0) > 0, "zoomed in should draw pad, track, and via net labels");
}

#[test]
fn zone_display_modes_draw_filled_outline_fractured_and_triangulated() {
    use super::{Item, ZoneDisplayMode, class};
    // Concave L-shaped polygon (6 vertices -> 4 triangles).
    let l_shape: std::sync::Arc<[XY]> = [[0., 0.], [20., 0.], [20., 5.], [5., 5.], [5., 20.], [0., 20.]].into();
    assert_eq!(triangulate_polygon(&l_shape).len(), 4);
    let mut scene = Scene::new(vec![
        Item { id: 1, layer: 0, color: 0xc8343452, shape: Shape::Polygon(l_shape, 0.) },
    ]);
    scene.classes = [class::ZONES].into();
    let t = Transform { scale: 1., offset: [0., 0.], flipped: false };
    let draw_count = |s: &Scene| {
        let mut b = Batch::default();
        geometry(&mut b, s, t, [-5., -5., 30., 30.], false, s.items.iter().map(|i| (i, i.bounds())));
        b.flush();
        b.vertices()
    };
    scene.zone_display = ZoneDisplayMode::Filled;
    assert!(draw_count(&scene) > 0);
    scene.zone_display = ZoneDisplayMode::Outlines;
    assert_eq!(draw_count(&scene), 0);
    scene.zone_display = ZoneDisplayMode::Fractured;
    let frac = draw_count(&scene);
    assert!(frac > 0);
    scene.zone_display = ZoneDisplayMode::Triangulated;
    let tri = draw_count(&scene);
    assert!(tri > frac, "triangulation wireframe ({tri} verts) should include internal diagonals beyond fracture outline ({frac} verts)");
}

#[test]
fn toggle_bounding_boxes_draws_visible_item_boxes_only() {
    use super::{Item, class};
    // Footprint id=1 has 3 primitives (2 pads + silk), track id=2 is standalone non-footprint.
    let mut scene = Scene::new(vec![
        Item { id: 1, layer: 0, color: 0xc83434ff, shape: Shape::Rect([10., 10.], [2., 2.], 0., 0.) },
        Item { id: 1, layer: 0, color: 0xc83434ff, shape: Shape::Rect([14., 10.], [2., 2.], 0., 0.) },
        Item { id: 1, layer: 5, color: 0xffffffff, shape: Shape::Line([9., 8.], [15., 8.], 0.15) },
        Item { id: 2, layer: 2, color: 0x3488c8ff, shape: Shape::Line([20., 10.], [26., 10.], 0.25) },
    ]);
    scene.classes = [class::FRONT | class::PADS, class::FRONT | class::PADS, class::FRONT, class::TRACKS].into();
    let t = Transform { scale: 1., offset: [0., 0.], flipped: false };
    let colors_drawn = |s: &Scene| {
        let mut b = Batch::default();
        overlays(&mut b, s, t, [0., 0., 50., 50.], false, false);
        b.flush();
        b.paths.iter().map(|(_, c)| *c).collect::<Vec<_>>()
    };
    assert!(colors_drawn(&scene).is_empty());
    scene.draw_bounding_boxes = true;
    let both = colors_drawn(&scene);
    // Exactly 1 magenta enclosing box for the 3-primitive footprint + 1 grey box for the track.
    assert!(both.contains(&0xff40ffff), "footprint must draw magenta bbox: {both:x?}");
    assert!(both.contains(&0xb0b0b0cc), "track must draw grey bbox: {both:x?}");
    assert_eq!(both.iter().filter(|&&c| c == 0xff40ffff).count(), 1);
    // Hiding layer 2 removes the track box while keeping the footprint box.
    scene.hidden.insert(2);
    let one = colors_drawn(&scene);
    assert!(one.contains(&0xff40ffff) && !one.contains(&0xb0b0b0cc));
    // Selecting footprint id=1 turns its enclosing box red.
    scene.selected.insert(1);
    let sel = colors_drawn(&scene);
    assert!(sel.contains(&0xff3030ff) && !sel.contains(&0xff40ffff));
    // Per-pad piece bounding boxes: selecting only pad1 draws red for pad1,
    // grey for pad2, while keeping the magenta parent footprint union.
    let pad1 = (1u64 << 51) | (1u64 << 49) | 101;
    let pad2 = (1u64 << 51) | (1u64 << 49) | 102;
    assert!(crate::engine::is_pad(pad1) && crate::engine::is_pad(pad2));
    scene.pieces = [(0, pad1), (1, pad2)].into();
    scene.selected.clear();
    scene.selected.insert(pad1);
    let pad_sel = colors_drawn(&scene);
    assert!(pad_sel.contains(&0xff40ffff), "parent footprint union stays magenta: {pad_sel:x?}");
    assert!(pad_sel.contains(&0xff3030ff), "selected pad1 draws red box: {pad_sel:x?}");
    assert!(pad_sel.contains(&0xb0b0b0cc), "unselected pad2 draws grey box: {pad_sel:x?}");
}

#[test]
fn assembled_mesh_and_zoom_octave_reduce_draw_calls() {
    use super::{Item, class};
    let scene = Scene::new(vec![Item { id: 1, layer: 0, color: 0xc4302eff, shape: Shape::Line([0., 0.], [400., 0.5], 0.1) }]);
    let chunks: Vec<Batch> = (0..70)
        .map(|i| {
            let mut b = Batch::default();
            b.line(0xc4302eff, [f64::from(i) * 2.0, 0.0], [f64::from(i) * 2.0 + 1.0, 2.0], 1.0);
            b.flush();
            b
        })
        .collect();
    let drawn = assemble(&chunks, 1);
    assert_eq!((drawn.paths.len(), drawn.vertices()), (1, 70 * 6), "70 consecutive same-color chunks must make 1 GPU draw call");
    let mesh = Mesh {
        transform: Transform { scale: 10.0, offset: [0.0, 0.0], flipped: false },
        size: [800.0, 600.0],
        margin: f64::INFINITY,
        tiles: None,
        chunks: vec![],
        blocks: vec![Block { chunks: 0..0, drawn: Arc::new(drawn) }],
    };
    let frame = [0.0, 0.0, 800.0, 600.0];
    assert!(mesh.covers_zoomed(Transform { scale: 10.0 * 1.5, offset: [-5000.0, 3000.0], flipped: false }, frame, &scene));
    assert!(mesh.covers_zoomed(Transform { scale: 10.0 * 0.6, offset: [9000.0, -4000.0], flipped: false }, frame, &scene));
    assert!(!mesh.covers_zoomed(Transform { scale: 10.0 * 2.2, offset: [0.0, 0.0], flipped: false }, frame, &scene));
    assert!(!mesh.covers_zoomed(Transform { scale: 10.0, offset: [0.0, 0.0], flipped: true }, frame, &scene));

    let via = |i: u64| Item { id: i + 1, layer: 0, color: 0xff, shape: Shape::Circle([i as f64 * 2.0, 10.0], 0.4, 0.) };
    let label_scene = super::labels::named((0..40).map(|i| (via(i), class::VIAS, "GND")).collect());
    let mut lb = Batch::default();
    draw_net_labels(&mut lb, &label_scene, Transform { scale: 50.0, offset: [0.0, 0.0], flipped: false }, [0.0, 0.0, 5000.0, 1000.0], false);
    lb.flush();
    assert_eq!(lb.paths.len(), 2, "40 via net labels (backdrop + foreground) should emit 2 GPU paths, got {}", lb.paths.len());
}

/// Two hundred tracks each with a pad, a zone with the line around it and its copper, and copper without a line.
#[cfg(test)]
fn carried_board(count: u64) -> Scene {
    use super::{Item, class};
    let pour = |x: f64| Shape::Polygon((0..400).map(|k| [x + 20. * (k as f64 / 400. * std::f64::consts::TAU).cos(), 20. * (k as f64 / 400. * std::f64::consts::TAU).sin()]).collect(), 0.);
    let mut items: Vec<Item> = (0..count).map(|k| Item { id: k + 10, layer: 0, color: 0xc83434ff, shape: Shape::Line([k as f64, 0.], [k as f64, 9.], 0.5) }).collect();
    items.push(Item { id: 1, layer: 0, color: 0xc8343452, shape: pour(0.) });
    items.push(Item { id: 1, layer: 0, color: 0xc83434ff, shape: Shape::Line([-20., -20.], [20., -20.], 0.1) });
    items.push(Item { id: 2, layer: 0, color: 0x11223352, shape: pour(50.) });
    let mut scene = Scene::new(items);
    scene.classes = (0..count).map(|_| class::TRACKS).chain([class::ZONES; 3]).collect();
    scene.selected = scene.items.iter().map(|i| i.id).collect();
    scene
}
/// What is drawn where it stands and what is where it goes, in vertices.
#[cfg(test)]
fn drawn(view: &Viewport, scene: &Scene, frame: Rect) -> (usize, usize) {
    assert!(ensure_selection_cache(view, scene, view.transform(), frame, false));
    let slot = view.selection.borrow();
    let cache = slot.as_ref().unwrap();
    let goes = cache.in_hand(bulk_carry(scene)).filter(|_| scene.carry.is_some()).map(|p| p.0.vertex_count()).sum();
    (if shows_standing(scene) { cache.sel_batch.vertices() } else { 0 }, goes)
}
/// Tells one batch from another, as each has its own.
#[cfg(test)]
fn kept(view: &Viewport) -> *const (Path<Pixels>, u32) {
    view.selection.borrow().as_ref().unwrap().sel_batch.paths.as_ptr()
}
#[test]
fn a_bulk_that_is_carried_is_drawn_once_and_without_its_copper_pours() {
    use super::GpuCarryTransform;
    let (view, frame) = (Viewport::default(), [0., 0., 800., 600.]);
    view.measure(frame);
    let mut scene = carried_board(400);
    let colors = |bulk| view.selection.borrow().as_ref().unwrap().in_hand(bulk).map(|p| p.1).collect::<Vec<_>>();
    let (chosen, none) = drawn(&view, &scene, frame);
    assert!(chosen > 0 && none == 0);
    let first = kept(&view);
    // Where it stands all of it is yellow.
    assert!(view.selection.borrow().as_ref().unwrap().sel_batch.paths.iter().all(|p| p.1 == 0xffe26aff));
    // Picked up, moved on and turned where it was taken hold of, it is drawn with what the GPU has: nothing is made.
    let held_at = view.transform().inverse([500., 200.]);
    for (x, angle_deg) in [(3., 0.), (4., 0.), (4., 90.), (4., 180.), (5., -90.), (5., 33.)] {
        scene.carry = Some(GpuCarryTransform { delta: [x, 4.], angle_deg, pivot_world: held_at });
        let (origin, goes) = drawn(&view, &scene, frame);
        assert!(origin == 0 && goes > 0 && goes < chosen, "{origin} {goes} {chosen}");
        assert_eq!(kept(&view), first);
    }
    // In their own colours. The zone goes by its line, the copper that has none is drawn.
    assert_eq!(colors(true), [0xc83434ff, 0xc83434ff, 0x112233ff]);
    assert_eq!(colors(false), [0xc83434ff, 0xc83434ff, 0xc83434ff, 0x112233ff]);
    let pour = |scene: &Scene| {
        let slot = view.selection.borrow();
        let all = &slot.as_ref().unwrap().sel_batch;
        assert_eq!(all.owns.iter().filter(|o| o.is_some_and(|o| o.is_zone_fill)).count(), 1);
        all.paths.iter().zip(&all.owns).filter(|(_, o)| bulk_carry(scene) && o.is_some_and(|o| o.is_zone_fill)).map(|(p, _)| p.0.vertex_count()).sum::<usize>()
    };
    assert!(pour(&scene) > 0);
    assert_eq!(drawn(&view, &scene, frame).1, chosen - pour(&scene));
    // What is lit stays so while something else is carried.
    scene.highlighted.insert(10);
    assert!(drawn(&view, &scene, frame).0 > 0);
    scene.highlighted.clear();
    // Put down, it is as it was.
    scene.carry = None;
    assert_eq!(drawn(&view, &scene, frame), (chosen, 0));
    assert_eq!(standing(&scene).len(), 403);
    // A few are shown in both places, whole.
    let mut few = carried_board(20);
    few.carry = Some(GpuCarryTransform::shift([3., 4.]));
    let (origin, goes) = drawn(&view, &few, frame);
    assert!(origin > 0 && goes == origin);
}
#[test]
fn what_is_carried_has_the_colours_of_the_board_and_what_is_only_lit_stays() {
    use super::GpuCarryTransform;
    let (view, frame) = (Viewport::default(), [0., 0., 800., 600.]);
    view.measure(frame);
    let mut scene = carried_board(20);
    scene.selected = [10, 11].into_iter().collect();
    scene.highlighted = [12].into_iter().collect();
    scene.carry = Some(GpuCarryTransform::shift([3., 4.]));
    let colors = |scene: &Scene, light| {
        ensure_selection_cache(&view, scene, view.transform(), frame, light);
        view.selection.borrow().as_ref().unwrap().in_hand(false).map(|p| (p.1, p.0.vertex_count())).collect::<Vec<_>>()
    };
    let both = colors(&scene, false);
    assert_eq!((both.len(), both[0].0), (1, 0xc83434ff));
    let (stands, goes) = drawn(&view, &scene, frame);
    assert_eq!(stands * 2, goes * 3);
    // A theme says otherwise, and paper has its ink.
    scene.colors.insert(0, 0xffcc80ff);
    assert_eq!(colors(&scene, false)[0].0, 0xffcc80ff);
    assert_eq!(colors(&scene, true)[0].0, 0x8d4500ff);
}
/// Each point of a path goes where the board has it once it is put down, on either side and at any zoom.
#[test]
fn the_gpu_turns_what_is_carried_as_the_board_does() {
    use super::GpuCarryTransform;
    let scene = carried_board(20);
    for flipped in [false, true] {
        let made = Transform { scale: 11., offset: [-300., 95.], flipped };
        let cache = SelectionCache { transform: made, ..selection_of(&scene, made) };
        for angle_deg in [0., 90., 180., 270., -90., 45., 12.5] {
            let carry = GpuCarryTransform { delta: [3.25, -7.5], angle_deg, pivot_world: [41.3, 17.9] };
            for t in [made, Transform { scale: 17., offset: [120., -40.], flipped }] {
                let going = Going::new(&carry, t);
                let put = cache.put(t, Some(&going));
                for p in [[41.3, 17.9], [0., 0.], [100.5, -20.25], [-3., 88.]] {
                    let want = t.project(carry.point(p));
                    let v = made.project(p);
                    // As in `Window::paint_path_transformed`.
                    let (d, [c, s]) = ([v[0] - put.pivot[0], v[1] - put.pivot[1]], put.turn);
                    let got = [(d[0] * c - d[1] * s + put.pivot[0]) * put.zoom + put.offset[0], (d[0] * s + d[1] * c + put.pivot[1]) * put.zoom + put.offset[1]];
                    // A millionth of a millimetre.
                    assert!((0..2).all(|i| (got[i] - want[i]).abs() < 1e-6 * t.scale), "{carry:?} {t:?} {p:?}: {got:?} {want:?}");
                    // The renderer has it in `f32`.
                    let (v, q, c, s) = (v.map(|v| v as f32), put.pivot.map(|v| v as f32), c as f32, s as f32);
                    let d = [v[0] - q[0], v[1] - q[1]];
                    let near = [(d[0] * c - d[1] * s + q[0]) * put.zoom as f32 + put.offset[0] as f32, (d[0] * s + d[1] * c + q[1]) * put.zoom as f32 + put.offset[1] as f32];
                    assert!((0..2).all(|i| (f64::from(near[i]) - want[i]).abs() < 0.01), "{carry:?} {p:?}: {near:?} {want:?}");
                    // And `back` finds it again.
                    let [l, u, w, h] = going.back([want[0] - 1., want[1] - 1., 2., 2.]);
                    let stood = t.project(p);
                    assert!(l < stood[0] && stood[0] < l + w && u < stood[1] && stood[1] < u + h);
                }
            }
        }
    }
}
#[cfg(test)]
fn selection_of(scene: &Scene, t: Transform) -> SelectionCache {
    let (view, frame) = (Viewport::default(), [0., 0., 800., 600.]);
    ensure_selection_cache(&view, scene, t, frame, false);
    view.selection.take().unwrap()
}
#[test]
fn what_is_carried_into_view_from_far_away_is_there() {
    use super::GpuCarryTransform;
    let (view, frame) = (Viewport::default(), [0., 0., 800., 600.]);
    let mut scene = carried_board(400);
    // So near that only a part of the board is made.
    let t = Transform { scale: 60., offset: [0., 0.], flipped: false };
    let show = |scene: &Scene| ensure_selection_cache(&view, scene, t, frame, false);
    show(&scene);
    let near = kept(&view);
    scene.carry = Some(GpuCarryTransform { delta: [0.; 2], angle_deg: 90., pivot_world: [6., 5.] });
    show(&scene);
    assert_eq!(kept(&view), near);
    // The far end of the row.
    scene.carry = Some(GpuCarryTransform::shift([-390., 0.]));
    show(&scene);
    assert!(kept(&view) != near);
    let slot = view.selection.borrow();
    let cache = slot.as_ref().unwrap();
    let going = Going::new(scene.carry.as_ref().unwrap(), t);
    let rest = cache.put(t, None);
    assert!(cache.in_hand(true).any(|p| in_sight(p.0, sight(going.back(frame), rest.zoom, rest.offset))));
}
/// A frame does not wait for a selection that takes long. The last one is seen until the next is there.
#[test]
fn a_selection_is_drawn_while_frames_go_on() {
    use super::GpuCarryTransform;
    let (view, frame, none) = (Viewport::default(), [0., 0., 800., 600.], std::time::Duration::ZERO);
    view.measure(frame);
    let look = |scene: &Scene| ensure_selection_within(none, &view, scene, view.transform(), frame, false);
    let shown = || view.selection.borrow().as_ref().map(|c| c.selected.len());
    // Takes the place of a drawing that is not done, until `send` is used.
    let stall = |scene: &Scene| {
        let (send, drawn) = std::sync::mpsc::channel();
        *view.selecting.borrow_mut() = Some(Drawing { of: selection_of(scene, view.transform()), drawn });
        send
    };
    let all = carried_board(300);
    let mut few = all.clone();
    few.selected = [10, 11].into_iter().collect();
    let mut one = all.clone();
    one.selected = [12].into_iter().collect();

    let first = stall(&few);
    assert_eq!(look(&few), (false, true));
    // Another one is wanted by now. None is begun beside the first, which is shown when it is done.
    assert_eq!(look(&all), (false, true));
    first.send(Batch::default()).unwrap();
    look(&all);
    assert!(shown().is_some());
    *view.selecting.borrow_mut() = None;
    assert!(ensure_selection_cache(&view, &few, view.transform(), frame, false));
    let next = stall(&all);
    assert_eq!((look(&all), shown()), ((true, true), Some(2)));
    // It is not taken for something else that is picked up.
    let mut carried = one.clone();
    carried.carry = Some(GpuCarryTransform::shift([3., 4.]));
    assert_eq!((look(&carried), shown()), ((false, true), None));
    // Done, it needs no more frames.
    next.send(Batch::default()).unwrap();
    assert_eq!((look(&all), shown()), ((true, false), Some(all.selected.len())));
    assert!(view.selecting.borrow().is_none());
    // One that failed is not begun again and again.
    drop(stall(&one));
    assert_eq!((look(&one), look(&one)), ((true, false), (true, false)));
    // Nothing selected is seen at once.
    let _late = stall(&all);
    one.selected = Default::default();
    assert_eq!((look(&one), shown()), ((false, false), None));
    assert!(view.selecting.borrow().is_none());
}
#[test]
fn the_selection_is_drawn_again_only_when_it_is_another() {
    let (view, frame) = (Viewport::default(), [0., 0., 800., 600.]);
    view.measure(frame);
    let mut scene = carried_board(300);
    let built = |scene: &Scene| {
        ensure_selection_cache(&view, scene, view.transform(), frame, false);
        kept(&view)
    };
    let first = built(&scene);
    assert_eq!(built(&scene.clone()), first);
    // The same ids in a new set.
    scene.selected = scene.selected.iter().copied().collect();
    assert_eq!(built(&scene), first);
    assert_eq!(view.selection.borrow().as_ref().unwrap().selected.rev(), scene.selected.rev());
    let all = drawn(&view, &scene, frame).0;
    scene.selected.remove(&10);
    built(&scene);
    assert!(drawn(&view, &scene, frame).0 < all);
}

/// Layers over each other, each all over the board: one of one colour, one where two take turns, and a few long tracks.
#[cfg(test)]
fn wide_board(times: u64) -> Scene {
    use super::Item;
    let at = |i: u64| [(i * 7919 % 2000) as f64 * 0.1, (i * 104_729 % 1500) as f64 * 0.1];
    let mut items = vec![];
    for (layer, count, colors) in [(0, 20_000, [0xc83434ff, 0xc83434ff]), (2, 9000, [0x4d7fc4a0, 0x4d7fc4a0]), (31, 1000, [0xc2c200ff, 0x1a1a1aff])] {
        for i in 0..count * times {
            let [x, y] = at(i + layer as u64);
            items.push(Item { id: items.len() as u64 + 1, layer, color: colors[(i / 500 % 2) as usize], shape: Shape::Line([x, y], [x + 0.6, y + 0.3], 0.02) });
        }
        items.push(Item { id: items.len() as u64 + 1, layer, color: colors[0], shape: Shape::Line([0., 20. + f64::from(layer)], [200., 90.], 0.2) });
    }
    Scene::new(items)
}
/// What is drawn on top of what: each colour with how much of it there is, as long as nothing of another comes between.
#[cfg(test)]
fn steps<'a>(all: impl Iterator<Item = (&'a Path<Pixels>, u32)>) -> Vec<(u32, usize)> {
    let mut out: Vec<(u32, usize)> = vec![];
    for (path, color) in all {
        match out.last_mut() {
            Some(last) if last.0 == color => last.1 += path.vertex_count(),
            _ => out.push((color, path.vertex_count())),
        }
    }
    out
}

#[test]
fn cells_hold_every_shape_and_leave_the_order_of_colours() {
    let scene = wide_board(1);
    let frame = [0., 0., 1000., 750.];
    let mesh = prepare(&scene, frame).cache.mesh;
    assert!(mesh.tiles.is_some() && mesh.chunks.len() > BLOCK && mesh.blocks.len() == mesh.chunks.len().div_ceil(BLOCK));
    // The same one shape after the other.
    let mut plain = Batch::default();
    geometry(&mut plain, &scene, mesh.transform, [-1e9, -1e9, 1e9, 1e9], false, scene.items.iter().zip(scene.boxes.iter().copied()));
    plain.flush();
    let want = steps(plain.paths.iter().map(|p| (&p.0, p.1)));
    let drawn = || mesh.blocks.iter().flat_map(|b| &b.drawn.paths);
    assert_eq!(want.len(), 2 + 2 + 1);
    assert_eq!(steps(drawn().map(|p| (&p.0, p.1))), want);
    // Every shape is inside what one of the paths of its colour says it takes up, or it could be left out in sight.
    for (i, item) in scene.items.iter().enumerate() {
        let [l, u, r, d] = scene.boxes[i];
        let ([l, u], [r, d]) = (mesh.transform.project([l, u]), mesh.transform.project([r, d]));
        assert!(drawn().any(|(path, color)| {
            let b = path_box(path);
            *color == item.color && b[0] <= l && b[1] <= u && b[2] >= r && b[3] >= d
        }), "{item:?}");
    }
    // A small picture is drawn as it is.
    assert!(prepare(&dots_of(100), frame).cache.mesh.tiles.is_none());
}
#[cfg(test)]
fn dots_of(count: u64) -> Scene {
    Scene::new((0..count).map(|i| super::Item { id: i + 1, layer: 0, color: 0xffffffff, shape: Shape::Line([i as f64, 0.], [i as f64 + 1., 5.], 0.1) }).collect())
}

#[test]
fn only_what_is_in_sight_is_drawn() {
    let scene = wide_board(5);
    let frame = [40., 30., 1000., 750.];
    for flipped in [false, true] {
        let mut view = Viewport::default();
        view.flipped = flipped;
        view.measure(frame);
        view.fit(scene.bounds());
        let seen = |mesh: &Mesh, t: Transform| mesh.shown(t, frame).fold(Seen::default(), |s, p| Seen { paths: s.paths + 1, vertices: s.vertices + p.0.vertex_count() });
        ensure_mesh(None, &view, &view.cache, &scene, frame);
        let board = view.cache.borrow().as_ref().unwrap().mesh.whole();
        // All of the board is.
        assert_eq!(seen(&view.cache.borrow().as_ref().unwrap().mesh, view.transform()), board);
        // Ten times as near: a hundredth of it, and the cells around that.
        let scale = view.transform().scale * 10.;
        for at in [[20., 15.], [100., 75.], [180., 45.]] {
            view.set_camera(at, scale);
            ensure_mesh(None, &view, &view.cache, &scene, frame);
            let slot = view.cache.borrow();
            let (mesh, t) = (&slot.as_ref().unwrap().mesh, view.transform());
            let close = seen(mesh, t);
            assert!(close.vertices > 0 && close.vertices * 6 < board.vertices, "{close:?} of {board:?}");
            // That is not only since less was made: there is more around the frame, for the next pan.
            assert!(close.vertices * 3 < mesh.vertices() * 2, "{close:?} of {:?}", mesh.whole());
            // Nothing that reaches into the frame is missing, where the picture was made and at some way from there.
            for t in [t, Transform { scale: t.scale * 1.5, ..t }, Transform { offset: [t.offset[0] + 300., t.offset[1] - 200.], ..t }] {
                let (zoom, delta) = mesh.placement(t);
                let shown: Vec<*const Path<Pixels>> = mesh.shown(t, frame).map(|p| p.0 as *const _).collect();
                for (path, _) in mesh.blocks.iter().flat_map(|b| &b.drawn.paths).filter(|p| !shown.contains(&(&p.0 as *const _))) {
                    let b = path_box(path);
                    let [l, u, r, d] = [b[0] * zoom + delta[0], b[1] * zoom + delta[1], b[2] * zoom + delta[0], b[3] * zoom + delta[1]];
                    assert!(l > frame[0] + frame[2] || r < frame[0] || u > frame[1] + frame[3] || d < frame[1]);
                }
            }
        }
    }
}

#[test]
fn an_edit_leaves_the_vertices_of_other_blocks_where_they_are() {
    let frame = [0., 0., 1000., 750.];
    let mut scene = wide_board(1);
    let mut view = Viewport::default();
    view.adopt(prepare(&scene, frame));
    let drawn = |view: &Viewport| view.cache.borrow().as_ref().unwrap().mesh.blocks.iter().map(|b| b.drawn.clone()).collect::<Vec<_>>();
    let was = drawn(&view);
    assert!(was.len() == 2);
    // One that is moved, in the first block.
    let mut items = scene.items().to_vec();
    items[5].shape = Shape::Line([50., 50.], [51., 51.], 0.2);
    scene.refresh_from(Scene::new(items.clone()));
    ensure_mesh(None, &view, &view.cache, &scene, frame);
    let now = drawn(&view);
    assert!(now.len() == 2 && !Arc::ptr_eq(&was[0], &now[0]) && Arc::ptr_eq(&was[1], &now[1]));
    // More of them at the end, time and again.
    for i in 0..3 * CHUNK as u64 {
        if i % 300 == 0 {
            scene.refresh_from(Scene::new(items.clone()));
            ensure_mesh(None, &view, &view.cache, &scene, frame);
            let cache = view.cache.borrow();
            let mesh = &cache.as_ref().unwrap().mesh;
            // All of the chunks are in one block each, and in order.
            assert!(mesh.blocks.iter().flat_map(|b| b.chunks.clone()).eq(0..mesh.chunks.len()) && mesh.blocks.len() <= 4);
            assert!(Arc::ptr_eq(&now[0], &mesh.blocks[0].drawn));
            let fresh = prepare(&scene, frame).cache.mesh;
            assert_eq!(mesh.vertices(), fresh.vertices());
        }
        items.push(super::Item { id: 100_000 + i, ..items[i as usize].clone() });
    }
}

#[test]
fn a_few_chosen_shapes_are_found_as_a_look_at_all_finds_them() {
    let mut scene = wide_board(1);
    let count = scene.items.len();
    assert!(count > super::LARGE);
    scene.classes = (0..count).map(|i| if i % 3 == 0 { super::class::TRACKS } else { super::class::VIAS }).collect();
    scene.nets = (0..count).map(|i| i as u64 % 7).collect();
    // Two of them are pieces of an item that is not chosen.
    scene.pieces = [(11, 1 << 51 | 5), (20_000, 1 << 51 | 6)].into();
    let all = |scene: &Scene| -> Vec<(usize, bool, bool)> {
        let (held, lit) = (scene.held(&scene.selected), scene.held(&scene.highlighted));
        scene.items.iter().enumerate().filter_map(|(i, item)| {
            let (chosen, lit) = (held.has(i, item), scene.stands_out_held(i, item, &lit));
            (chosen && !scene.veils_chosen(i) || lit && !scene.veils(i)).then_some((i, lit, chosen))
        }).collect()
    };
    for (chosen, lit, nets, veiled) in [(30, 0, 0, 0), (30, 40, 0, 0), (30, 40, 1, 0), (25_000, 40, 0, 0), (900, 900, 0, super::class::TRACKS), (25_000, 9, 1, super::class::VIAS)] {
        scene.selected = (0..chosen).map(|i| i * 13 % count as u64 + 1).chain([1 << 51 | 5]).collect();
        scene.highlighted = (0..lit).map(|i| i * 17 % count as u64 + 1).chain((lit > 0).then_some(1 << 51 | 6)).collect();
        scene.lit_nets = (0..nets).map(|i| i + 3).collect();
        scene.veiled = veiled;
        let found = standing(&scene);
        assert!(!found.is_empty());
        assert_eq!(found, all(&scene));
    }
}

#[test]
fn a_pour_goes_in_cells_triangle_by_triangle() {
    let scene = wide_board(1);
    let t = Transform { scale: 10., offset: [0.; 2], flipped: false };
    // A comb with many teeth, over the whole board.
    let pts: Vec<XY> = (0..400).map(|i| [f64::from(i) * 5., if i % 2 == 0 { 100. } else { 1400. }]).chain([[2000., 40.], [0., 40.]]).collect();
    let made = |tiles| {
        let mut b = Batch::tiled(tiles);
        b.area(0xc8343452, &pts);
        b.flush();
        b
    };
    let (whole, far) = (made(None), [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY]);
    let cells = made(Tiles::over(&scene, t, far, true));
    assert!(whole.paths.len() == 1 && cells.paths.len() > 4, "{}", cells.paths.len());
    assert_eq!(cells.vertices(), whole.vertices());
    let around = cells.paths.iter().map(|p| path_box(&p.0)).reduce(super::union).unwrap();
    assert_eq!(around, path_box(&whole.paths[0].0));
    // Near by, what no view of it reaches is left out.
    let near = made(Tiles::over(&scene, t, [0., 0., 500., 1500.], true));
    assert!(near.vertices() > 0 && near.vertices() * 3 < whole.vertices(), "{} of {}", near.vertices(), whole.vertices());
}

#[test]
fn a_pour_is_taken_apart_once_and_covers_what_it_did() {
    // A comb, which has a concave corner at every tooth, with more points than 16 bits can count.
    let comb = |teeth: usize| -> Arc<[XY]> {
        let side = (0..teeth).flat_map(|i| { let x = 20. + i as f64 * 0.01; [[x, 10.], [x + 0.005, 10.], [x + 0.005, 30.], [x + 0.01, 30.]] });
        side.chain([[20. + teeth as f64 * 0.01, 50.], [20., 50.]]).collect()
    };
    let size = |p: &Pour| p.triangles.iter().map(|[a, b, c]| f64::from((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2e6).sum::<f64>();
    for teeth in [200, 20_000] {
        let points = comb(teeth);
        let first = pour(&points);
        let want = teeth as f64 * (0.01 * 20. + 0.005 * 20.);
        assert!((size(&first) / want - 1.).abs() < 1e-3, "{} of {want} mm2", size(&first));
        assert!(Arc::ptr_eq(&first, &pour(&points)));
        // Other points are another pour, though they look the same.
        assert!(!Arc::ptr_eq(&first, &pour(&comb(teeth))));
    }
    // It lies where what is taken apart on the screen does.
    let points = comb(200);
    for flipped in [false, true] {
        let t = Transform { offset: [if flipped { 900. } else { -100. }, -50.], scale: 20., flipped };
        let clip = [0., 0., 1000., 1000.];
        let tiles = Tiles::over(&Scene::new(vec![]), t, clip, true);
        let around = |batch: &mut Batch| -> Rect {
            batch.flush();
            let all = batch.paths.iter().map(|(p, _)| p.bounds()).reduce(|a, b| a.union(&b)).unwrap();
            [all.left(), all.top(), all.right(), all.bottom()].map(f64::from)
        };
        let Some(tiles) = tiles else { continue };
        let (mut kept, mut drawn) = (Batch::tiled(Some(tiles)), Batch::tiled(Some(tiles)));
        kept.pour(0xffe26aff, &pour(&points), t);
        drawn.area(0xffe26aff, &points.iter().map(|&p| t.project(p)).collect::<Vec<_>>());
        let (a, b) = (around(&mut kept), around(&mut drawn));
        assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.1), "{a:?} {b:?}");
    }
}

#[test]
fn a_pour_that_was_moved_has_the_triangles_it_had() {
    let comb = |teeth: usize, [dx, dy]: XY| -> Arc<[XY]> {
        let side = (0..teeth).flat_map(|i| { let x = 20. + i as f64 * 0.01; [[x, 10.], [x + 0.005, 10.], [x + 0.005, 31.], [x + 0.01, 31.]] });
        side.chain([[20. + teeth as f64 * 0.01, 50.], [20., 50.]]).map(|[x, y]| [x + dx, y + dy]).collect()
    };
    let points = comb(301, [0.; 2]);
    let first = pour(&points);
    // The scene that had it is gone when the board is drawn where it went.
    drop(points);
    // Moved by what no f64 has exactly, and there and back, which leaves the points off by some 1e-12.
    let back: Arc<[XY]> = comb(301, [1234.1, -0.7]).iter().map(|[x, y]| [x - 1234.1 + 1e-12, y + 0.7 - 1e-12]).collect();
    for (moved, about) in [(comb(301, [17.3, -4.1]), [37.3, 5.9]), (back, [20., 10.])] {
        let now = pour(&moved);
        assert!(Arc::ptr_eq(&first.triangles, &now.triangles));
        assert!(now.about.iter().zip(about).all(|(a, b)| (a - b).abs() < 1e-9), "{:?}", now.about);
        assert!(Arc::ptr_eq(&now, &pour(&moved)));
    }
    // One with a corner elsewhere is another, by however little.
    let mut other = comb(301, [0.; 2]).to_vec();
    other[7][1] += 1e-6;
    assert!(!Arc::ptr_eq(&first.triangles, &pour(&other.into()).triangles));
}

#[test]
fn pours_kept_for_later_make_way_for_others() {
    let square = |side: f64| -> Arc<[XY]> { Arc::from([[0., 0.], [side, 0.], [side, side], [0., side]]) };
    let mut all = Pours::default();
    let most = 10;
    let keep = |all: &mut Pours, points: &Arc<[XY]>| {
        let (outline, rest) = from_first(points);
        all.keep(points, outline, rest, &Arc::new(pour_of(points)), most);
        outline
    };
    // Two triangles each, so five fit.
    let on_screen = square(1.);
    let shown = keep(&mut all, &on_screen);
    let gone: Vec<Outline> = (2..6).map(|i| keep(&mut all, &square(f64::from(i)))).collect();
    assert_eq!(all.outlines.len(), 5);
    // The one used longest ago goes, but not one that is still drawn.
    assert!(all.like(gone[0]).is_some());
    let next = keep(&mut all, &square(9.));
    let kept = |all: &Pours| [shown, gone[0], gone[1], gone[2], gone[3], next].map(|o| all.outlines.contains_key(&o));
    assert_eq!(kept(&all), [true, true, false, true, true, true]);
    // When all are drawn, one more is not kept, and the others stay.
    let drawn: Vec<_> = (20..24).map(|i| square(f64::from(i))).collect();
    drawn.iter().for_each(|p| _ = keep(&mut all, p));
    assert_eq!(kept(&all), [true, false, false, false, false, false]);
    let late = square(30.);
    let outline = keep(&mut all, &late);
    assert!(!all.outlines.contains_key(&outline) && all.outlines.len() == 5);
    assert!(all.get(Arc::as_ptr(&late) as *const XY as usize).is_none() && all.get(Arc::as_ptr(&on_screen) as *const XY as usize).is_some());
    assert!(all.outlines.values().map(|p| p.triangles.len()).sum::<usize>() <= most);
}

#[test]
fn a_board_that_was_moved_is_drawn_with_what_there_is() {
    let (view, frame) = (Viewport::default(), [0., 0., 800., 600.]);
    view.measure(frame);
    let moved = |scene: &Scene, [dx, dy]: XY| {
        let go = |p: &XY| [p[0] + dx, p[1] + dy];
        let items = scene.items.iter().map(|i| super::Item { shape: match &i.shape {
            Shape::Line(a, b, w) => Shape::Line(go(a), go(b), *w),
            Shape::Polygon(v, w) => Shape::Polygon(v.iter().map(go).collect(), *w),
            other => other.clone(),
        }, ..i.clone() }).collect();
        let mut next = Scene::new(items);
        next.classes = scene.classes.clone();
        next
    };
    let mut scene = carried_board(300);
    let t = view.transform();
    let show = |scene: &Scene| {
        ensure_mesh(None, &view, &view.cache, scene, frame);
        assert!(ensure_selection_cache(&view, scene, t.moved(scene.shift), frame, false));
        let slot = view.cache.borrow();
        let mesh = &slot.as_ref().unwrap().mesh;
        (mesh.chunks.iter().map(Arc::as_ptr).collect::<Vec<_>>(), mesh.transform.project([3. + scene.travel[0], 4. + scene.travel[1]]), kept(&view))
    };
    let (chunks, seat, selected) = show(&scene);
    let key = scene.labels;
    let now = |scene: &Scene| show(scene);
    // Dropped twice before the document has it.
    let gone = [12.5, -3.25];
    scene.shift = gone;
    assert_eq!(now(&scene), (chunks.clone(), seat, selected));
    let bounds = scene.content_bounds().unwrap();
    let ready = scene.ready(moved(&scene, gone), Some(gone));
    assert!(ready.moved());
    scene.shift = [0.; 2];
    assert!(scene.land(ready));
    assert!(scene.content_bounds().unwrap().iter().zip(bounds).all(|(a, b)| (a - b).abs() < 1e-9));
    assert_eq!((now(&scene), scene.labels), ((chunks.clone(), seat, selected), key));
    // What was drawn is at the same place of the picture, whose view is now as far back.
    let drawn = view.cache.borrow().as_ref().unwrap().mesh.transform;
    assert!(drawn.project([3. + gone[0], 4. + gone[1]]).iter().zip(seat).all(|(a, b)| (a - b).abs() < 1e-9));
    // And once more, from there.
    let ready = scene.ready(moved(&scene, [1., 1.]), Some([1., 1.]));
    assert!(scene.land(ready));
    assert_eq!((now(&scene).0, scene.labels), (chunks.clone(), key));
    // One that did not come along is drawn again, and the board is not taken for one that only moved.
    let mut next = moved(&scene, [2., 0.]);
    let mut items = next.items.to_vec();
    items[0].shape = Shape::Line([0., 0.], [0., 9.], 0.5);
    let classes = next.classes.clone();
    next = Scene::new(items);
    next.classes = classes;
    let ready = scene.ready(next.clone(), Some([2., 0.]));
    assert!(!ready.moved());
    assert!(!scene.land(ready));
    assert!(scene.items() == next.items());
    assert!(now(&scene).0 != chunks);
}

/// The lines and areas of `ids` this much further on.
#[cfg(test)]
fn moved_part(scene: &Scene, ids: std::ops::Range<u64>, [dx, dy]: XY) -> Scene {
    let go = |p: &XY| [p[0] + dx, p[1] + dy];
    let items = scene.items.iter().map(|i| super::Item { shape: match &i.shape {
        _ if !ids.contains(&i.id) => i.shape.clone(),
        Shape::Line(a, b, w) => Shape::Line(go(a), go(b), *w),
        Shape::Polygon(v, w) => Shape::Polygon(v.iter().map(go).collect(), *w),
        other => other.clone(),
    }, ..i.clone() }).collect();
    let mut next = Scene::new(items);
    next.classes = scene.classes.clone();
    next
}
#[test]
fn a_part_that_was_moved_stays_selected_with_what_was_drawn() {
    let (view, frame) = (Viewport::default(), [0., 0., 800., 600.]);
    view.measure(frame);
    let t = view.transform();
    let show = |scene: &Scene| {
        ensure_mesh(None, &view, &view.cache, scene, frame);
        assert!(ensure_selection_cache(&view, scene, t, frame, false));
        kept(&view)
    };
    // Where the first track that is selected is drawn.
    let seat = |by: XY| view.selection.borrow().as_ref().unwrap().transform.project([10. + by[0], 4. + by[1]]);
    let close = |a: XY, b: XY| assert!((a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6, "{a:?} {b:?}");
    let mut scene = carried_board(300);
    scene.selected = (20..300).collect();
    let (first, stood) = (show(&scene), seat([0.; 2]));
    let mut gone = [0.; 2];
    for by in [[12.5, -3.25], [1., 2.]] {
        scene.drop_at((20..300).collect(), by);
        assert_eq!(show(&scene), first);
        let ready = scene.ready_part(moved_part(&scene, 20..300, by), scene.dropped.as_ref().unwrap().ids.clone(), by);
        scene.put_back();
        assert!(!scene.land(ready), "not all of it moved");
        gone = [gone[0] + by[0], gone[1] + by[1]];
        assert_eq!(show(&scene), first, "drawn again after {by:?}");
        assert_eq!(show(&scene), first);
        close(seat(gone), stood);
    }
    // All of it after that, and the part once more.
    let ready = scene.ready(moved_part(&scene, 0..1000, [3., 0.]), Some([3., 0.]));
    assert!(scene.land(ready));
    assert_eq!(show(&scene), first);
    close(seat([gone[0] + 3., gone[1]]), stood);
    let part = |scene: &mut Scene, next: Scene, ids: std::ops::Range<u64>, by: XY| {
        let ready = scene.ready_part(next, ids.collect(), by);
        assert!(!scene.land(ready));
    };
    // Only some of what moved are selected.
    let next = moved_part(&scene, 15..310, [1., 1.]);
    part(&mut scene, next, 15..310, [1., 1.]);
    assert_eq!(show(&scene), first);
    // Changed again before it was drawn: what was last drawn is two steps behind.
    let next = moved_part(&scene, 15..310, [1., 1.]);
    part(&mut scene, next, 15..310, [1., 1.]);
    scene.refresh_from(moved_part(&scene, 20..40, [1., 1.]));
    let first = {
        let now = show(&scene);
        assert!(now != first);
        now
    };
    // Some that are did not move, something else stands out, or one of them came out otherwise.
    let next = moved_part(&scene, 30..310, [1., 1.]);
    part(&mut scene, next, 30..310, [1., 1.]);
    let second = show(&scene);
    assert!(second != first);
    scene.highlighted.insert(12);
    let third = show(&scene);
    let next = moved_part(&scene, 20..300, [1., 1.]);
    part(&mut scene, next, 20..300, [1., 1.]);
    let fourth = show(&scene);
    assert!(fourth != third);
    scene.highlighted.clear();
    let fifth = show(&scene);
    let mut next = moved_part(&scene, 20..300, [1., 1.]);
    let mut items = next.items.to_vec();
    items[40].color ^= 0x0000ff00;
    let classes = next.classes.clone();
    next = Scene::new(items);
    next.classes = classes;
    part(&mut scene, next, 20..300, [1., 1.]);
    assert!(show(&scene) != fifth);
}
#[test]
fn what_was_dropped_and_let_go_is_drawn_with_what_there_is() {
    use super::GpuCarryTransform;
    let (view, frame) = (Viewport::default(), [0., 0., 800., 600.]);
    view.measure(frame);
    let t = view.transform();
    let mut scene = carried_board(300);
    scene.selected = (10..310).collect();
    let show = |scene: &Scene| { assert!(ensure_selection_cache(&view, scene, t, frame, false)); kept(&view) };
    let first = show(&scene);
    scene.drop_at((10..310).collect(), [5., 0.]);
    assert_eq!(show(&scene), first);
    // Taken up again and turned: that goes by where it is seen.
    let carry = GpuCarryTransform { delta: [1., -2.], angle_deg: 90., pivot_world: [9., 4.] };
    scene.carry = Some(carry);
    let goes = scene.goes().unwrap();
    for p in [[3., 7.], [-4., 0.5]] {
        let (a, b) = (goes.point(p), carry.point([p[0] + 5., p[1]]));
        assert!((a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9, "{a:?} {b:?}");
    }
    assert_eq!(show(&scene), first);
    scene.carry = None;
    scene.drop_at((10..310).collect(), [1., 1.]);
    assert_eq!(scene.dropped.as_ref().unwrap().by, [6., 1.]);
    // Nothing is selected any more, and it is still there.
    scene.selected.clear();
    assert_eq!(show(&scene), first);
    scene.put_back();
    assert!(!ensure_selection_cache(&view, &scene, t, frame, false));
}
#[test]
fn a_board_moves_as_a_whole_without_what_is_hidden() {
    let mut items = carried_board(300).items.to_vec();
    items[0].layer = 7;
    let scene = |hidden: bool| {
        let mut scene = Scene::new(items.clone());
        scene.hidden.extend(hidden.then_some(7));
        scene
    };
    let next = moved_part(&moved_part(&scene(false), 11..1000, [2., 0.]), 1..3, [2., 0.]);
    assert!(!scene(false).ready(next.clone(), Some([2., 0.])).moved(), "it is seen where it was");
    let mut shown = scene(true);
    let ready = shown.ready(next.clone(), Some([2., 0.]));
    assert!(ready.moved());
    assert!(shown.land(ready));
    // Somebody looks at it before the move is taken in.
    let mut shown = scene(true);
    let ready = shown.ready(next.clone(), Some([2., 0.]));
    shown.hidden.clear();
    assert!(!shown.land(ready));
    assert!(shown.items() == next.items());
}

#[test]
fn what_was_made_ready_for_another_scene_is_not_taken_for_this_one() {
    let mut scene = carried_board(20);
    let next = carried_board(21);
    let ready = scene.ready(next.clone(), None);
    let mut other = carried_board(20);
    other.items = next.items.clone();
    // Changed since.
    scene.refresh_from(carried_board(22));
    assert!(!scene.land(ready));
    assert!(scene.items() == next.items());
    assert_eq!(scene.revisions.last().unwrap().range.end, next.items.len());
}

/// A picture as the graphics card would have it: what was drawn into it, and where.
#[cfg(test)]
type Picture = std::rc::Rc<(Vec<(Corners, gpui::Hsla)>, f64, XY)>;
#[cfg(test)]
type Corners = std::rc::Rc<(Rect, Vec<[XY; 3]>)>;
/// The triangles of a path, which only tells them in words.
#[cfg(test)]
fn triangles(path: &Path<Pixels>) -> Corners {
    let words = format!("{path:?}");
    let vertices: Vec<XY> = words.split("xy_position: ").skip(1).map(|at| {
        let number = |key: &str| {
            let rest = &at[at.find(key).unwrap() + key.len()..];
            rest[..rest.find(|c: char| !c.is_ascii_digit() && !"+-.e".contains(c)).unwrap()].parse::<f64>().unwrap()
        };
        [number("x: "), number("y: ")]
    }).collect();
    assert_eq!(vertices.len(), path.vertex_count());
    std::rc::Rc::new((path_box(path), vertices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()))
}
/// What is seen at a point of paths that are painted over each other.
#[cfg(test)]
fn ink_at(paths: &[(Corners, gpui::Hsla)], p: XY) -> [f32; 4] {
    let mut out = [0f32; 4];
    for (path, ink) in paths.iter().map(|(path, ink)| (&**path, *ink)) {
        let ([l, u, r, d], path) = path;
        if p[0] < *l || p[0] > *r || p[1] < *u || p[1] > *d {
            continue;
        }
        let ink = gpui::Rgba::from(ink);
        for t in path {
            if (0..2).any(|i| p[i] < t[0][i].min(t[1][i]).min(t[2][i]) || p[i] > t[0][i].max(t[1][i]).max(t[2][i])) {
                continue;
            }
            let side = |a: XY, b: XY| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
            let all = [side(t[0], t[1]), side(t[1], t[2]), side(t[2], t[0])];
            if all.iter().all(|s| *s > 0.) || all.iter().all(|s| *s < 0.) {
                out = std::array::from_fn(|i| [ink.r, ink.g, ink.b, 1.][i] * ink.a + out[i] * (1. - ink.a));
            }
        }
    }
    out
}
/// Shows a scene as a window does, by pictures where those pay, and sees to it that it looks as the paths do.
#[cfg(test)]
struct Easel {
    view: Viewport,
    board: Board<Picture>,
    chosen: Raster<Picture>,
    of: *const (Path<Pixels>, u32),
    frame: Rect,
    pixels: f64,
    now: std::time::Instant,
    random: u64,
    known: std::collections::HashMap<*const Path<Pixels>, Corners>,
    /// Frames by paths and by pictures, and pictures made.
    frames: [usize; 2],
    made: usize,
    /// The zoom that the paths were last made for. Until what is shown is as good as it gets it may have lines as thin as another has them.
    drawn: (f64, bool),
    /// So that no other path gets the address of one in `known`.
    held: Vec<Arc<Batch>>,
}
#[cfg(test)]
impl Easel {
    fn new(scene: &Scene, flipped: bool, pixels: f64) -> Self {
        let frame = [20., 10., 420., 300.];
        let mut view = Viewport::default();
        view.flipped = flipped;
        view.measure(frame);
        view.fit(scene.bounds());
        Self { view, board: Board::default(), chosen: Raster::default(), of: std::ptr::null(), frame, pixels, now: std::time::Instant::now(), random: 1, known: Default::default(), frames: [0; 2], made: 0, drawn: (0., false), held: vec![] }
    }
    /// Shows `shapes` both ways and compares them. How many pictures were made and whether more would be better, or None when there can be none.
    fn compare(&mut self, shapes: &Shapes, raster: &mut Raster<Picture>, kind: u64) -> Option<(usize, bool)> {
        let of = |known: &mut std::collections::HashMap<_, _>, path: &Path<Pixels>| -> Corners { known.entry(std::ptr::from_ref(path)).or_insert_with(|| triangles(path)).clone() };
        let Some(ask) = shapes.ask(kind, self.frame, self.pixels, true) else {
            assert!(shapes.put.turn != [1., 0.]);
            self.frames[0] += 1;
            return None;
        };
        let known = &mut self.known;
        let shown = raster.show(&ask, &shapes.boxes(), self.now, &mut |which, scale, offset| {
            Some(std::rc::Rc::new((which.iter().map(|&i| (of(known, shapes.paths[i].0), shapes.paths[i].1)).collect(), scale, offset)))
        });
        self.made += shown.built;
        let Some(quads) = shown.quads else {
            self.frames[0] += 1;
            return Some((shown.built, shown.again));
        };
        self.frames[1] += 1;
        let passing = (self.drawn.0 != ask.paths.scale || self.drawn.1) && shown.again;
        self.drawn = (ask.paths.scale, passing);
        let paths: Vec<_> = shapes.paths.iter().map(|(path, ink)| (of(known, path), *ink)).collect();
        let [l, u, r, d] = ask.frame;
        for _ in 0..if passing { 0 } else { 40 } {
            let mut pick = |from: f64, to: f64| {
                self.random = self.random.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                from + (to - from) * (self.random >> 40) as f64 / f64::from(1 << 24)
            };
            let p = [pick(l, r), pick(u, d)];
            let itself = |p: XY| ink_at(&paths, ask.paths.project(ask.view.inverse(p)));
            let under: Vec<_> = quads.iter().filter(|q| q.to[0] <= p[0] && p[0] < q.to[2] && q.to[1] <= p[1] && p[1] < q.to[3]).collect();
            assert!(under.len() <= 1, "two pictures over each other");
            let pictured = under.first().map_or([0.; 4], |q| {
                let (paths, scale, offset) = &*q.tile;
                let at = std::array::from_fn(|i| ((q.uv[i] + (q.uv[i + 2] - q.uv[i]) * (p[i] - q.to[i]) / (q.to[i + 2] - q.to[i])) * raster_tiles::SIDE - offset[i]) / scale);
                ink_at(paths, at)
            });
            // Just on an edge either side is right.
            let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
            let e = 2e-3;
            assert!([[0., 0.], [e, e], [-e, e], [e, -e], [-e, -e]].iter().any(|[x, y]| near(itself([p[0] + x, p[1] + y]), pictured)), "at {p:?} there is {:?} and not {pictured:?}", itself(p));
        }
        Some((shown.built, shown.again))
    }
    /// One frame of the document, as `compare` has it.
    fn document(&mut self, scene: &Scene, light: bool) -> Option<(usize, bool)> {
        self.now += std::time::Duration::from_millis(8);
        let (view, frame) = (self.view.clone(), self.frame);
        ensure_mesh(None, &view, &view.cache, scene, frame);
        let slot = view.cache.borrow();
        let cache = slot.as_ref().unwrap();
        self.held.extend(cache.mesh.blocks.iter().map(|b| b.drawn.clone()));
        let mut board = std::mem::take(&mut self.board);
        board.bring(scene, (0x10161e, light));
        board.take_in(cache.whole().unwrap(), scene, &cache.mesh);
        board.raster.begin(None);
        let shown = self.compare(&cache.mesh.shapes(view.transform().moved(scene.shift), 0x10161e, light), &mut board.raster, 0);
        self.board = board;
        shown
    }
    /// Frames of it until it is as good as it gets, at most this many.
    fn settle(&mut self, scene: &Scene, light: bool) -> usize {
        let before = self.made;
        let mut last = None;
        for i in 0..200 {
            last = self.document(scene, light);
            if i > 0 && last.is_none_or(|(_, again)| !again) {
                break;
            }
        }
        assert!(last.is_none_or(|(_, again)| !again), "it never comes to rest");
        self.made - before
    }
    /// One frame of what stands out.
    fn chosen(&mut self, scene: &Scene) {
        self.now += std::time::Duration::from_millis(8);
        let t = self.view.transform().moved(scene.shift);
        if !ensure_selection_cache(&self.view, scene, t, self.frame, false) {
            return;
        }
        let view = self.view.clone();
        let slot = view.selection.borrow();
        let cache = slot.as_ref().unwrap();
        if std::mem::replace(&mut self.of, cache.sel_batch.paths.as_ptr()) != self.of {
            self.chosen = Raster::default();
            self.known.clear();
        }
        let mut raster = std::mem::take(&mut self.chosen);
        raster.begin(None);
        for (_, shapes) in cache.shapes(scene, t) {
            self.compare(&shapes, &mut raster, shapes.name());
        }
        self.chosen = raster;
    }
}
/// Documents of every sort: a few large pours, a great many small things, dense text, and a sheet on paper. Each has about as much to draw
/// as `count` tracks and pads have.
#[cfg(test)]
fn generated(count: u64) -> Vec<(&'static str, Scene, bool)> {
    use super::{Item, class};
    let side = (count as f64).sqrt().ceil().max(4.);
    let at = |i: u64| [(i % side as u64) as f64 * 2., (i / side as u64) as f64 * 1.4];
    let ink = [0xc83434ff, 0x4d7fc4c0, 0xc2c200ff, 0x34a853a0];
    let item = |i: u64, layer: i32, shape: Shape| Item { id: i + 1, layer, color: ink[layer as usize % 4], shape };
    // As many points as there would be shapes, in five areas that lie over each other.
    let wave = |k: u64| -> Shape {
        let n = (count * 2).max(40);
        let corner = |i: u64| {
            let a = i as f64 / n as f64 * TAU;
            let r = side * (0.7 + 0.25 * (a * (n / 8) as f64).sin() * 0.3 + 0.02 * k as f64);
            [side + r * a.cos() + k as f64 * 3., side * 0.7 + r * 0.7 * a.sin()]
        };
        Shape::Polygon((0..n).map(corner).collect(), 0.)
    };
    let mut pours = Scene::new((0..5).map(|k| Item { color: ink[k as usize % 4] & 0xffffff00 | 0x80, ..item(k, k as i32 % 3, wave(k)) }).collect());
    pours.classes = [class::ZONES; 5].into();
    let small = Scene::new((0..count).map(|i| {
        let [x, y] = at(i * 7919 % count);
        item(i, (i / 300 % 3) as i32, match i % 4 {
            0 => Shape::Line([x, y], [x + 1.6, y + 0.9], 0.2),
            1 => Shape::Circle([x, y], 0.5, 0.),
            2 => Shape::Rect([x, y], [1.1, 0.6], (i % 7) as f64 * 15., 0.1),
            _ => Shape::Arc([x, y], 0.8, 10., 200., 0.15),
        })
    }).collect());
    let text = Scene::new((0..count / 16 + 2).map(|i| item(i, (i / 200 % 2) as i32, Shape::Text(at(i * 31 % count), format!("R{i} 4k7"), 0.9, (i % 4) as f64 * 90.))).collect());
    let mut sheet = Scene::new((0..count / 12 + 1).flat_map(|i| {
        let [x, y] = at(i * 12);
        let wire = Shape::Line([x, y], [x + 5., y], 0.15);
        [(0, Shape::Rect([x, y], [3., 1.], 0., 0.)), (1, wire), (2, Shape::Text([x, y], format!("U{i}"), 0.7, 0.))].map(|(k, shape)| item(i * 3 + k, k as i32, shape))
    }).collect());
    sheet.keep_fills = true;
    vec![("large pours", pours, false), ("small items", small, false), ("text", text, false), ("sheet", sheet, true)]
}

/// Whatever is done to a document, and from wherever it is looked at, it looks the same by pictures as it does without.
#[test]
fn pictures_look_like_what_they_are_of_after_any_change() {
    use super::Item;
    let mut by_pictures = 0;
    // (from 4000 on a mesh has cells)
    for count in [60, 600, 4200] {
        for (name, scene, light) in generated(count) {
            for (flipped, pixels) in [(false, 2.), (true, 1.)].into_iter().take(if count > 1000 { 1 } else { 2 }) {
                let mut scene = scene.clone();
                let mut easel = Easel::new(&scene, flipped, pixels);
                easel.settle(&scene, light);
                let first = scene.clone();
                let some = scene.items.len() / 2;
                // What an edit may do with the list of shapes.
                type Edit = fn(&mut Vec<Item>, usize);
                let edits: [(&str, Edit); 6] = [
                    ("add", |items, i| { let at = items[i].bounds(); items.push(Item { id: 1 << 40, layer: 2, color: 0xffffffc0, shape: Shape::Circle([at[0], at[1]], 1.5, 0.) }) }),
                    ("delete", |items, i| drop(items.remove(i))),
                    ("rotate", |items, i| { let [l, u, r, d] = items[i].bounds(); let (x, y) = ((l + r) * 0.5, (u + d) * 0.5); items[i].shape = Shape::Line([x, u], [x, d.max(y + 2.)], 0.3) }),
                    ("property", |items, i| items[i].color = 0xff00ffb0),
                    ("part", |items, i| for item in &mut items[i..] { if let Shape::Line(a, b, _) = &mut item.shape { a[0] += 0.7; b[0] += 0.7; } }),
                    ("insert", |items, i| items.insert(i / 2, Item { id: 1 << 41, layer: 1, color: 0x00ffffff, shape: Shape::Line([0., 0.], [9., 6.], 0.4) })),
                ];
                for (edit, change) in edits.into_iter().step_by(if count > 1000 { 3 } else { 1 }) {
                    let before = scene.clone();
                    for undo in [false, true] {
                        let mut items = before.items.to_vec();
                        if !undo {
                            change(&mut items, some);
                        }
                        let mut next = Scene::new(items);
                        next.classes = if before.classes.len() == next.items.len() { before.classes.clone() } else { Arc::from([]) };
                        scene.refresh_from(next);
                        for _ in 0..2 {
                            easel.document(&scene, light);
                        }
                        assert!(easel.settle(&scene, light) < 200, "{name} {edit}");
                    }
                }
                // How it is shown.
                for look in [|s: &mut Scene| _ = s.hidden.insert(1), |s: &mut Scene| s.hidden.clear(), |s: &mut Scene| s.sketch ^= 1, |s: &mut Scene| s.colors = [(0, 0x12ff34ff)].into()] {
                    look(&mut scene);
                    easel.settle(&scene, light);
                }
                easel.settle(&scene, !light);
                // All of it somewhere else, before the document knows and after.
                let by = [1.3, -0.45];
                scene.shift = by;
                easel.settle(&scene, light);
                easel.view.zoom(screen([200., 150.]), 1.7);
                easel.settle(&scene, light);
                easel.view.zoom(screen([100., 90.]), 0.4);
                easel.settle(&scene, light);
                scene = first;
                easel.settle(&scene, light);
                by_pictures += easel.frames[1];
            }
        }
    }
    assert!(by_pictures > 200, "{by_pictures} frames");
}
/// So does what is selected, lit, carried, turned and dropped, of any document.
#[test]
fn what_stands_out_looks_the_same_by_pictures() {
    use super::GpuCarryTransform;
    let mut frames = [0; 2];
    for count in [60, 600, 4200] {
        for (_, scene, _) in generated(count) {
            for flipped in [false, true] {
                let ids: Vec<u64> = scene.items.iter().map(|i| i.id).collect();
                for share in [20, 2, 1].into_iter().skip(if count > 1000 { 2 } else { 0 }) {
                    let mut scene = scene.clone();
                    let mut easel = Easel::new(&scene, flipped, 2.);
                    let chosen: IdSet = ids.iter().copied().filter(|i| i % share == 0).collect();
                    scene.selected = chosen.clone().into();
                    scene.highlighted = ids.iter().copied().filter(|i| i % 11 == 3).collect();
                    (0..3).for_each(|_| easel.chosen(&scene));
                    let middle = easel.view.transform().inverse([220., 160.]);
                    for (k, angle_deg) in [0., 0., 0., 90., 33., 0., 0.].into_iter().enumerate() {
                        scene.carry = Some(GpuCarryTransform { delta: [k as f64 * 0.37, 1.], angle_deg, pivot_world: middle });
                        easel.chosen(&scene);
                    }
                    scene.carry = None;
                    scene.drop_at(chosen, [2.3, 1.]);
                    (0..3).for_each(|_| easel.chosen(&scene));
                    scene.selected.clear();
                    (0..3).for_each(|_| easel.chosen(&scene));
                    frames = [frames[0] + easel.frames[0], frames[1] + easel.frames[1]];
                }
            }
        }
    }
    assert!(frames[0] > 100 && frames[1] > 100, "{frames:?}");
}
/// Any change leaves the pictures of what is elsewhere, and a move of everything leaves them all.
#[test]
fn a_change_makes_only_the_pictures_it_shows_in() {
    // Much in little room, and far apart: each corner of it is in runs of its own.
    let corners = [[0., 0.], [300., 0.], [0., 200.], [300., 200.]];
    let items: Vec<super::Item> = (0..40_000u64).map(|i| {
        let ([x, y], k) = (corners[(i / 10_000) as usize], i % 10_000);
        let at = [x + (k % 100) as f64 * 0.4, y + (k / 100) as f64 * 0.3];
        super::Item { id: i + 1, layer: (i / 10_000) as i32, color: 0xc83434ff, shape: Shape::Line(at, [at[0] + 0.3, at[1] + 0.2], 0.05) }
    }).collect();
    let mut scene = Scene::new(items.clone());
    let (mut view, frame) = (Viewport::default(), [0., 0., 1500., 1000.]);
    view.measure(frame);
    view.fit(scene.bounds());
    let (mut board, mut now) = (Board::<()>::default(), std::time::Instant::now());
    let mut show = |scene: &Scene| -> usize {
        ensure_mesh(None, &view, &view.cache, scene, frame);
        let slot = view.cache.borrow();
        let cache = slot.as_ref().unwrap();
        board.bring(scene, (0, false));
        board.take_in(cache.whole().unwrap(), scene, &cache.mesh);
        let shapes = cache.mesh.shapes(view.transform().moved(scene.shift), 0, false);
        let mut made = 0;
        for _ in 0..200 {
            now += std::time::Duration::from_millis(8);
            board.raster.begin(None);
            let shown = board.raster.show(&shapes.ask(0, frame, 2., true).unwrap(), &shapes.boxes(), now, &mut |_, _, _| Some(()));
            made += shown.built;
            if !shown.again {
                break;
            }
        }
        made
    };
    let all = show(&scene);
    assert!(all >= 8 && show(&scene) == 0);
    let line = |x: f64, y: f64| Shape::Line([x, y], [x + 0.3, y + 0.3], 0.05);
    let edits: [(&str, Box<dyn Fn(&mut Vec<super::Item>)>); 5] = [
        ("delete", Box::new(|i| drop(i.remove(25_000)))),
        ("add", Box::new(|i| i.push(super::Item { id: 1 << 40, layer: 3, color: 0xffffffff, shape: line(310., 210.) }))),
        ("rotate", Box::new(|i| i[7].shape = line(1., 0.1))),
        ("property", Box::new(|i| i[39_000].color = 0x00ff00ff)),
        ("insert", Box::new(|i| i.insert(10_050, super::Item { id: 1 << 41, layer: 1, color: 0xffffffff, shape: line(305., 5.) }))),
    ];
    for (name, edit) in &edits {
        for undo in [false, true] {
            let mut next = items.clone();
            if !undo {
                edit(&mut next);
            }
            scene.refresh_from(Scene::new(next));
            let some = show(&scene);
            assert!(some > 0 && some * 2 <= all, "{name}, undone {undo}: {some} of {all}");
        }
    }
    // One layer is in one corner.
    for hide in [true, false] {
        if hide { scene.hidden.insert(2); } else { scene.hidden.clear(); }
        let some = show(&scene);
        assert!(some * 2 <= all, "{some} of {all}");
    }
    // No region changed, and the plane moved: by whole pixels here, so that what there is stays sharp.
    let by = [20. / view.transform().scale, -10. / view.transform().scale];
    scene.shift = by;
    assert!(show(&scene) * 2 <= all);
    let ready = scene.ready(moved_part(&scene, 0..u64::MAX, by), Some(by));
    scene.shift = [0.; 2];
    assert!(scene.land(ready));
    assert_eq!(show(&scene), 0);
}
/// What frames cost in vertices, by pictures and without, for documents of several sorts and sizes, and how long a selection of all of it takes
/// to make: `cargo test --lib -- --ignored --nocapture what_frames_cost`. With `KB_TEST_BOARD` also those of that board.
#[test]
#[ignore = "prints a table"]
fn what_frames_cost() {
    let mut all: Vec<(String, Scene)> = [300, 3000, 30_000, 100_000].into_iter().flat_map(|n| generated(n).into_iter().map(move |(name, scene, _)| (format!("{name} {n}"), scene))).collect();
    if let Some(path) = std::env::var_os("KB_TEST_BOARD") {
        all.push(("KB_TEST_BOARD".into(), crate::engine::Document::open(std::path::Path::new(&path)).unwrap().scene().unwrap()));
    }
    println!("{:<22}{:>10}{:>10}{:>10}{:>10}{:>10}{:>10}{:>12}{:>12}", "", "in sight", "frames", "still", "pan", "zoom", "most", "found ms", "made ms");
    for (name, mut scene) in all {
        let (view, frame) = (Viewport::default(), [0., 0., 1500., 950.]);
        let mut view = view;
        view.measure(frame);
        view.fit(scene.bounds());
        ensure_mesh(None, &view, &view.cache, &scene, frame);
        let slot = view.cache.borrow();
        let mesh = &slot.as_ref().unwrap().mesh;
        let (mut raster, mut now) = (Raster::<()>::default(), std::time::Instant::now());
        // (the same mesh all along, as a window has it within an octave)
        let mut settled = false;
        let mut cost = |t: Transform, settled: &mut bool| {
            let shapes = mesh.shapes(t, 0, false);
            now += std::time::Duration::from_millis(8);
            raster.begin(None);
            let (boxes, mut made) = (shapes.boxes(), 0);
            let shown = raster.show(&shapes.ask(0, frame, 2., true).unwrap(), &boxes, now, &mut |which, _, _| { made += which.iter().map(|&i| boxes[i].1).sum::<usize>(); Some(()) });
            *settled = !shown.again;
            made + shown.quads.map_or_else(|| shapes.in_sight(frame).map(|p| p.0.vertex_count()).sum(), |q| q.len() * 6)
        };
        let t = view.transform();
        let in_sight = mesh.shapes(t, 0, false).in_sight(frame).map(|p| p.0.vertex_count()).sum::<usize>();
        let (mut first, mut frames) = (0, 0);
        while !settled && frames < 400 {
            first = first.max(cost(t, &mut settled));
            frames += 1;
        }
        let still = cost(t, &mut settled);
        let pan: Vec<usize> = (1..40).map(|i| cost(Transform { offset: [t.offset[0] - f64::from(i) * 6.5, t.offset[1]], ..t }, &mut settled)).collect();
        let zoom: Vec<usize> = (1..40).map(|i| {
            let z = 1.015f64.powi(i);
            cost(Transform { scale: t.scale * z, offset: std::array::from_fn(|i| frame[i + 2] * 0.5 + (t.offset[i] - frame[i + 2] * 0.5) * z), ..t }, &mut settled)
        }).collect();
        let mean = |v: &[usize]| v.iter().sum::<usize>() / v.len();
        scene.selected = scene.items.iter().map(|i| i.id).collect();
        let mut times = [vec![], vec![]];
        for _ in 0..9 {
            let began = std::time::Instant::now();
            let standing = standing(&scene);
            times[0].push(began.elapsed().as_secs_f64() * 1e3);
            let began = std::time::Instant::now();
            _ = build_parallel_overlay_batch(&scene, mesh.transform, EVERYWHERE, &standing, false);
            times[1].push(began.elapsed().as_secs_f64() * 1e3);
        }
        times.iter_mut().for_each(|t| t.sort_by(f64::total_cmp));
        println!("{name:<22}{in_sight:>10}{frames:>10}{still:>10}{:>10}{:>10}{:>10}{:>12.2}{:>12.2}", mean(&pan), mean(&zoom), pan.iter().chain(&zoom).max().unwrap().max(&first), times[0][4], times[1][4]);
    }
}
