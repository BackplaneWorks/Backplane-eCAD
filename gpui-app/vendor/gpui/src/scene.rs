// todo("windows"): remove
#![cfg_attr(windows, allow(dead_code))]

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    AtlasTextureId, AtlasTile, Background, Bounds, ContentMask, Corners, Edges, Hsla, Pixels,
    Point, Radians, ScaledPixels, Size, bounds_tree::BoundsTree, point,
};
use std::{
    fmt::Debug,
    iter::Peekable,
    ops::{Add, Range, Sub},
    slice,
};

#[allow(non_camel_case_types, unused)]
pub(crate) type PathVertex_ScaledPixels = PathVertex<ScaledPixels>;

pub(crate) type DrawOrder = u32;

#[derive(Default)]
pub(crate) struct Scene {
    pub(crate) paint_operations: Vec<PaintOperation>,
    primitive_bounds: BoundsTree<ScaledPixels>,
    layer_stack: Vec<DrawOrder>,
    /// Backplane (PATCH.md): where the path of each id is in `paths` once the scene is finished.
    path_places: Vec<u32>,
    /// Backplane (PATCH.md): paths up to here were replayed with the orders they had, and a new one shares none of them.
    paths_replayed: usize,
    pub(crate) shadows: Vec<Shadow>,
    pub(crate) quads: Vec<Quad>,
    pub(crate) paths: Vec<Path<ScaledPixels>>,
    /// Backplane (PATCH.md): vertices of paths that are not drawn yet but will be, to be on the GPU by then.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) ahead: Vec<std::sync::Arc<Vec<PathVertex<Pixels>>>>,
    pub(crate) underlines: Vec<Underline>,
    pub(crate) monochrome_sprites: Vec<MonochromeSprite>,
    pub(crate) polychrome_sprites: Vec<PolychromeSprite>,
    pub(crate) surfaces: Vec<PaintSurface>,
    /// Backplane (PATCH.md): tiles painted (`Window::paint_retained_tile`).
    pub(crate) retained_tiles: Vec<PaintTile>,
    /// Backplane (PATCH.md): vertices of all of `paths`, counted when the scene is finished.
    pub(crate) path_vertices: usize,
    /// Backplane (PATCH.md): rectangles made transparent again (`Window::paint_clear`), Metal only.
    #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
    pub(crate) clears: Vec<Quad>,
}

impl Scene {
    pub fn clear(&mut self) {
        self.paint_operations.clear();
        self.primitive_bounds.clear();
        self.layer_stack.clear();
        self.path_places.clear();
        self.paths_replayed = 0;
        self.paths.clear();
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        self.ahead.clear();
        self.shadows.clear();
        self.quads.clear();
        self.underlines.clear();
        self.monochrome_sprites.clear();
        self.polychrome_sprites.clear();
        self.surfaces.clear();
        self.retained_tiles.clear();
        self.path_vertices = 0;
        #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
        self.clears.clear();
    }

    pub fn len(&self) -> usize {
        self.paint_operations.len()
    }

    pub fn push_layer(&mut self, bounds: Bounds<ScaledPixels>) {
        let order = self.primitive_bounds.insert(bounds);
        self.layer_stack.push(order);
        self.paint_operations
            .push(PaintOperation::StartLayer(bounds));
    }

    pub fn pop_layer(&mut self) {
        self.layer_stack.pop();
        self.paint_operations.push(PaintOperation::EndLayer);
    }

    pub fn insert_primitive(&mut self, primitive: impl Into<Primitive>) {
        let primitive = primitive.into();
        let clipped_bounds = primitive
            .bounds()
            .intersect(&primitive.content_mask().bounds);

        if clipped_bounds.is_empty() {
            return;
        }

        let order = self
            .layer_stack
            .last()
            .copied()
            .unwrap_or_else(|| self.primitive_bounds.insert(clipped_bounds));
        self.push_primitive(primitive, order);
    }

    fn push_primitive(&mut self, mut primitive: Primitive, order: DrawOrder) {
        match &mut primitive {
            Primitive::Shadow(shadow) => {
                shadow.order = order;
                self.shadows.push(shadow.clone());
            }
            Primitive::Quad(quad) => {
                quad.order = order;
                self.quads.push(quad.clone());
            }
            Primitive::Path(path) => {
                path.order = order;
                path.id = PathId(self.paths.len());
                self.paths.push(path.clone());
            }
            Primitive::Underline(underline) => {
                underline.order = order;
                self.underlines.push(underline.clone());
            }
            Primitive::MonochromeSprite(sprite) => {
                sprite.order = order;
                self.monochrome_sprites.push(sprite.clone());
            }
            Primitive::PolychromeSprite(sprite) => {
                sprite.order = order;
                self.polychrome_sprites.push(sprite.clone());
            }
            Primitive::Surface(surface) => {
                surface.order = order;
                self.surfaces.push(surface.clone());
            }
            Primitive::RetainedTile(tile) => {
                tile.order = order;
                self.retained_tiles.push(tile.clone());
            }
            #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
            Primitive::Clear(quad) => {
                quad.order = order;
                self.clears.push(quad.clone());
            }
        }
        self.paint_operations
            .push(PaintOperation::Primitive(primitive));
    }

    /// Backplane (PATCH.md): a path into the scene, kept once. `insert_primitive` keeps every primitive twice (in its
    /// list and in `paint_operations`, for `replay`), which for a path is a second copy of all its vertices each frame;
    /// a path's operation holds its id instead and `replay` finds it in the scene it replays from.
    pub fn insert_path(&mut self, mut path: Path<ScaledPixels>) {
        let clipped_bounds = path.bounds.intersect(&path.content_mask.bounds);
        if clipped_bounds.is_empty() {
            return;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            path.order = self
                .layer_stack
                .last()
                .copied()
                .unwrap_or_else(|| self.primitive_bounds.insert(clipped_bounds));
        }
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            // A contiguous run of paths can share one bounds-tree entry
            // covering the clip. No other primitive intervenes, and the
            // stable sort in finish() preserves their painter order.
            path.shared_order = false;
            path.order = if let Some(&layer) = self.layer_stack.last() {
                layer
            } else if let Some(previous) = self.paths.last().filter(|previous| {
                matches!(self.paint_operations.last(), Some(PaintOperation::Path(_)))
                    && self.paths.len() > self.paths_replayed
                    && previous.content_mask.bounds == path.content_mask.bounds
            }) {
                path.shared_order = true;
                if previous.shared_order {
                    previous.order
                } else {
                    self.primitive_bounds.insert(path.content_mask.bounds)
                }
            } else {
                self.primitive_bounds.insert(clipped_bounds)
            };
        }
        path.id = PathId(self.paths.len());
        self.paint_operations.push(PaintOperation::Path(path.id));
        self.paths.push(path);
    }

    pub fn replay(&mut self, range: Range<usize>, prev_scene: &Scene) {
        let operations = &prev_scene.paint_operations[range];
        // (in a layer all have the layer's order)
        if self.layer_stack.is_empty() {
            return self.replay_ordered(operations, prev_scene);
        }
        for operation in operations {
            match operation {
                PaintOperation::Primitive(primitive) => self.insert_primitive(primitive.clone()),
                PaintOperation::Path(id) => {
                    if let Some(path) = prev_scene.path(*id) {
                        self.insert_path(path.clone())
                    }
                }
                PaintOperation::StartLayer(bounds) => self.push_layer(*bounds),
                PaintOperation::EndLayer => self.pop_layer(),
            }
        }
    }

    /// Backplane (PATCH.md): a path of this finished scene. Its paths are sorted by order, so an id is no index.
    fn path(&self, id: PathId) -> Option<&Path<ScaledPixels>> {
        self.paths.get(*self.path_places.get(id.0)? as usize)
    }

    /// Backplane (PATCH.md): a view drawn again as it was. Its primitives are in the right order among themselves already,
    /// so they all go up by the same number, above what they cover here, and the tree takes their whole area once. Each
    /// was looked up in the tree again on every frame, in a window where only a canvas changed most of all there is.
    fn replay_ordered(&mut self, operations: &[PaintOperation], prev_scene: &Scene) {
        let mut area: Option<Bounds<ScaledPixels>> = None;
        let mut cover = |bounds: Bounds<ScaledPixels>| {
            area = Some(area.as_ref().map_or(bounds, |area| area.union(&bounds)));
        };
        let (mut lowest, mut highest) = (DrawOrder::MAX, 0);
        for operation in operations {
            let order = match operation {
                PaintOperation::Primitive(primitive) => {
                    cover(primitive.bounds().intersect(&primitive.content_mask().bounds));
                    primitive.order()
                }
                PaintOperation::Path(id) => {
                    let Some(path) = prev_scene.path(*id) else { continue };
                    cover(path.clipped_bounds());
                    path.order
                }
                PaintOperation::StartLayer(bounds) => {
                    cover(*bounds);
                    continue;
                }
                PaintOperation::EndLayer => continue,
            };
            lowest = lowest.min(order);
            highest = highest.max(order);
        }
        let Some(area) = area.filter(|_| lowest <= highest) else {
            return;
        };
        let below = self.primitive_bounds.insert_run(area, highest - lowest + 1);
        for operation in operations {
            match operation {
                PaintOperation::Primitive(primitive) => {
                    let order = primitive.order() - lowest + below + 1;
                    self.push_primitive(primitive.clone(), order);
                }
                PaintOperation::Path(id) => {
                    let Some(path) = prev_scene.path(*id) else { continue };
                    let mut path = path.clone();
                    path.order = path.order - lowest + below + 1;
                    path.id = PathId(self.paths.len());
                    self.paint_operations.push(PaintOperation::Path(path.id));
                    self.paths.push(path);
                }
                PaintOperation::StartLayer(bounds) => {
                    self.paint_operations.push(PaintOperation::StartLayer(*bounds));
                }
                PaintOperation::EndLayer => self.paint_operations.push(PaintOperation::EndLayer),
            }
        }
        self.paths_replayed = self.paths.len();
    }

    pub fn finish(&mut self) {
        self.shadows.sort_by_key(|shadow| shadow.order);
        self.quads.sort_by_key(|quad| quad.order);
        self.paths.sort_by_key(|path| path.order);
        self.path_places.resize(self.paths.len(), 0);
        for (place, path) in self.paths.iter().enumerate() {
            self.path_places[path.id.0] = place as u32;
        }
        self.underlines.sort_by_key(|underline| underline.order);
        self.monochrome_sprites
            .sort_by_key(|sprite| (sprite.order, sprite.tile.tile_id));
        self.polychrome_sprites
            .sort_by_key(|sprite| (sprite.order, sprite.tile.tile_id));
        self.surfaces.sort_by_key(|surface| surface.order);
        self.retained_tiles.sort_by_key(|tile| tile.order);
        self.path_vertices = self.paths.iter().map(|path| path.vertices.len()).sum();
        #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
        self.clears.sort_by_key(|quad| quad.order);
    }

    #[cfg_attr(
        all(
            any(target_os = "linux", target_os = "freebsd"),
            not(any(feature = "x11", feature = "wayland"))
        ),
        allow(dead_code)
    )]
    pub(crate) fn batches(&self) -> impl Iterator<Item = PrimitiveBatch<'_>> {
        BatchIterator {
            shadows: &self.shadows,
            shadows_start: 0,
            shadows_iter: self.shadows.iter().peekable(),
            quads: &self.quads,
            quads_start: 0,
            quads_iter: self.quads.iter().peekable(),
            paths: &self.paths,
            paths_start: 0,
            paths_iter: self.paths.iter().peekable(),
            underlines: &self.underlines,
            underlines_start: 0,
            underlines_iter: self.underlines.iter().peekable(),
            monochrome_sprites: &self.monochrome_sprites,
            monochrome_sprites_start: 0,
            monochrome_sprites_iter: self.monochrome_sprites.iter().peekable(),
            polychrome_sprites: &self.polychrome_sprites,
            polychrome_sprites_start: 0,
            polychrome_sprites_iter: self.polychrome_sprites.iter().peekable(),
            surfaces: &self.surfaces,
            surfaces_start: 0,
            surfaces_iter: self.surfaces.iter().peekable(),
            tiles: &self.retained_tiles,
            tiles_start: 0,
            tiles_iter: self.retained_tiles.iter().peekable(),
            #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
            clears: &self.clears,
            #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
            clears_start: 0,
            #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
            clears_iter: self.clears.iter().peekable(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Default)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
pub(crate) enum PrimitiveKind {
    Shadow,
    #[default]
    Quad,
    /// (before the paths: in one layer, what is drawn live goes over what is kept)
    RetainedTile,
    Path,
    Underline,
    MonochromeSprite,
    PolychromeSprite,
    Surface,
    #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
    Clear,
}

pub(crate) enum PaintOperation {
    Primitive(Primitive),
    /// Backplane (PATCH.md): a path, by its id in `Scene::paths`: its vertices are kept once, not here as well.
    Path(PathId),
    StartLayer(Bounds<ScaledPixels>),
    EndLayer,
}

#[derive(Clone)]
pub(crate) enum Primitive {
    Shadow(Shadow),
    Quad(Quad),
    Path(Path<ScaledPixels>),
    Underline(Underline),
    MonochromeSprite(MonochromeSprite),
    PolychromeSprite(PolychromeSprite),
    Surface(PaintSurface),
    /// Backplane (PATCH.md): a picture kept on the GPU.
    RetainedTile(PaintTile),
    /// Backplane (PATCH.md): only its bounds and content mask count.
    #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
    Clear(Quad),
}

impl Primitive {
    pub fn bounds(&self) -> &Bounds<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.bounds,
            Primitive::Quad(quad) => &quad.bounds,
            Primitive::Path(path) => &path.bounds,
            Primitive::Underline(underline) => &underline.bounds,
            Primitive::MonochromeSprite(sprite) => &sprite.bounds,
            Primitive::PolychromeSprite(sprite) => &sprite.bounds,
            Primitive::Surface(surface) => &surface.bounds,
            Primitive::RetainedTile(tile) => &tile.bounds,
            #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
            Primitive::Clear(quad) => &quad.bounds,
        }
    }

    fn order(&self) -> DrawOrder {
        match self {
            Primitive::Shadow(shadow) => shadow.order,
            Primitive::Quad(quad) => quad.order,
            Primitive::Path(path) => path.order,
            Primitive::Underline(underline) => underline.order,
            Primitive::MonochromeSprite(sprite) => sprite.order,
            Primitive::PolychromeSprite(sprite) => sprite.order,
            Primitive::Surface(surface) => surface.order,
            Primitive::RetainedTile(tile) => tile.order,
            #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
            Primitive::Clear(quad) => quad.order,
        }
    }

    pub fn content_mask(&self) -> &ContentMask<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.content_mask,
            Primitive::Quad(quad) => &quad.content_mask,
            Primitive::Path(path) => &path.content_mask,
            Primitive::Underline(underline) => &underline.content_mask,
            Primitive::MonochromeSprite(sprite) => &sprite.content_mask,
            Primitive::PolychromeSprite(sprite) => &sprite.content_mask,
            Primitive::Surface(surface) => &surface.content_mask,
            Primitive::RetainedTile(tile) => &tile.content_mask,
            #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
            Primitive::Clear(quad) => &quad.content_mask,
        }
    }
}

#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
struct BatchIterator<'a> {
    shadows: &'a [Shadow],
    shadows_start: usize,
    shadows_iter: Peekable<slice::Iter<'a, Shadow>>,
    quads: &'a [Quad],
    quads_start: usize,
    quads_iter: Peekable<slice::Iter<'a, Quad>>,
    paths: &'a [Path<ScaledPixels>],
    paths_start: usize,
    paths_iter: Peekable<slice::Iter<'a, Path<ScaledPixels>>>,
    underlines: &'a [Underline],
    underlines_start: usize,
    underlines_iter: Peekable<slice::Iter<'a, Underline>>,
    monochrome_sprites: &'a [MonochromeSprite],
    monochrome_sprites_start: usize,
    monochrome_sprites_iter: Peekable<slice::Iter<'a, MonochromeSprite>>,
    polychrome_sprites: &'a [PolychromeSprite],
    polychrome_sprites_start: usize,
    polychrome_sprites_iter: Peekable<slice::Iter<'a, PolychromeSprite>>,
    surfaces: &'a [PaintSurface],
    surfaces_start: usize,
    surfaces_iter: Peekable<slice::Iter<'a, PaintSurface>>,
    tiles: &'a [PaintTile],
    tiles_start: usize,
    tiles_iter: Peekable<slice::Iter<'a, PaintTile>>,
    #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
    clears: &'a [Quad],
    #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
    clears_start: usize,
    #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
    clears_iter: Peekable<slice::Iter<'a, Quad>>,
}

impl<'a> Iterator for BatchIterator<'a> {
    type Item = PrimitiveBatch<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut orders_and_kinds = [
            (
                self.shadows_iter.peek().map(|s| s.order),
                PrimitiveKind::Shadow,
            ),
            (self.quads_iter.peek().map(|q| q.order), PrimitiveKind::Quad),
            (self.paths_iter.peek().map(|q| q.order), PrimitiveKind::Path),
            (
                self.underlines_iter.peek().map(|u| u.order),
                PrimitiveKind::Underline,
            ),
            (
                self.monochrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::MonochromeSprite,
            ),
            (
                self.polychrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::PolychromeSprite,
            ),
            (
                self.surfaces_iter.peek().map(|s| s.order),
                PrimitiveKind::Surface,
            ),
            (
                self.tiles_iter.peek().map(|t| t.order),
                PrimitiveKind::RetainedTile,
            ),
            #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
            (
                self.clears_iter.peek().map(|q| q.order),
                PrimitiveKind::Clear,
            ),
        ];
        orders_and_kinds.sort_by_key(|(order, kind)| (order.unwrap_or(u32::MAX), *kind));

        let first = orders_and_kinds[0];
        let second = orders_and_kinds[1];
        let (batch_kind, max_order_and_kind) = if first.0.is_some() {
            (first.1, (second.0.unwrap_or(u32::MAX), second.1))
        } else {
            return None;
        };

        match batch_kind {
            PrimitiveKind::Shadow => {
                let shadows_start = self.shadows_start;
                let mut shadows_end = shadows_start + 1;
                self.shadows_iter.next();
                while self
                    .shadows_iter
                    .next_if(|shadow| (shadow.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    shadows_end += 1;
                }
                self.shadows_start = shadows_end;
                Some(PrimitiveBatch::Shadows(
                    &self.shadows[shadows_start..shadows_end],
                ))
            }
            PrimitiveKind::Quad => {
                let quads_start = self.quads_start;
                let mut quads_end = quads_start + 1;
                self.quads_iter.next();
                while self
                    .quads_iter
                    .next_if(|quad| (quad.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    quads_end += 1;
                }
                self.quads_start = quads_end;
                Some(PrimitiveBatch::Quads(&self.quads[quads_start..quads_end]))
            }
            PrimitiveKind::Path => {
                let paths_start = self.paths_start;
                let mut paths_end = paths_start + 1;
                self.paths_iter.next();
                while self
                    .paths_iter
                    .next_if(|path| (path.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    paths_end += 1;
                }
                self.paths_start = paths_end;
                Some(PrimitiveBatch::Paths(&self.paths[paths_start..paths_end]))
            }
            PrimitiveKind::Underline => {
                let underlines_start = self.underlines_start;
                let mut underlines_end = underlines_start + 1;
                self.underlines_iter.next();
                while self
                    .underlines_iter
                    .next_if(|underline| (underline.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    underlines_end += 1;
                }
                self.underlines_start = underlines_end;
                Some(PrimitiveBatch::Underlines(
                    &self.underlines[underlines_start..underlines_end],
                ))
            }
            PrimitiveKind::MonochromeSprite => {
                let texture_id = self.monochrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.monochrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.monochrome_sprites_iter.next();
                while self
                    .monochrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.monochrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::MonochromeSprites {
                    texture_id,
                    sprites: &self.monochrome_sprites[sprites_start..sprites_end],
                })
            }
            PrimitiveKind::PolychromeSprite => {
                let texture_id = self.polychrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.polychrome_sprites_start;
                let mut sprites_end = self.polychrome_sprites_start + 1;
                self.polychrome_sprites_iter.next();
                while self
                    .polychrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.polychrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::PolychromeSprites {
                    texture_id,
                    sprites: &self.polychrome_sprites[sprites_start..sprites_end],
                })
            }
            PrimitiveKind::Surface => {
                let surfaces_start = self.surfaces_start;
                let mut surfaces_end = surfaces_start + 1;
                self.surfaces_iter.next();
                while self
                    .surfaces_iter
                    .next_if(|surface| (surface.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    surfaces_end += 1;
                }
                self.surfaces_start = surfaces_end;
                Some(PrimitiveBatch::Surfaces(
                    &self.surfaces[surfaces_start..surfaces_end],
                ))
            }
            PrimitiveKind::RetainedTile => {
                let tiles_start = self.tiles_start;
                let mut tiles_end = tiles_start + 1;
                self.tiles_iter.next();
                while self
                    .tiles_iter
                    .next_if(|tile| (tile.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    tiles_end += 1;
                }
                self.tiles_start = tiles_end;
                Some(PrimitiveBatch::RetainedTiles(
                    &self.tiles[tiles_start..tiles_end],
                ))
            }
            #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
            PrimitiveKind::Clear => {
                let clears_start = self.clears_start;
                let mut clears_end = clears_start + 1;
                self.clears_iter.next();
                while self
                    .clears_iter
                    .next_if(|quad| (quad.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    clears_end += 1;
                }
                self.clears_start = clears_end;
                Some(PrimitiveBatch::Clears(
                    &self.clears[clears_start..clears_end],
                ))
            }
        }
    }
}

#[derive(Debug)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
pub(crate) enum PrimitiveBatch<'a> {
    Shadows(&'a [Shadow]),
    Quads(&'a [Quad]),
    Paths(&'a [Path<ScaledPixels>]),
    Underlines(&'a [Underline]),
    MonochromeSprites {
        texture_id: AtlasTextureId,
        sprites: &'a [MonochromeSprite],
    },
    PolychromeSprites {
        texture_id: AtlasTextureId,
        sprites: &'a [PolychromeSprite],
    },
    Surfaces(&'a [PaintSurface]),
    /// Backplane (PATCH.md): each has a texture of its own.
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    RetainedTiles(&'a [PaintTile]),
    /// Backplane (PATCH.md): made transparent, at this place in the order.
    #[cfg(all(target_os = "macos", not(feature = "macos-blade")))]
    Clears(&'a [Quad]),
}

#[derive(Default, Debug, Clone)]
#[repr(C)]
pub(crate) struct Quad {
    pub order: DrawOrder,
    pub border_style: BorderStyle,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub background: Background,
    pub border_color: Hsla,
    pub corner_radii: Corners<ScaledPixels>,
    pub border_widths: Edges<ScaledPixels>,
}

impl From<Quad> for Primitive {
    fn from(quad: Quad) -> Self {
        Primitive::Quad(quad)
    }
}

#[derive(Debug, Clone)]
#[repr(C)]
pub(crate) struct Underline {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub thickness: ScaledPixels,
    pub wavy: u32,
}

impl From<Underline> for Primitive {
    fn from(underline: Underline) -> Self {
        Primitive::Underline(underline)
    }
}

#[derive(Debug, Clone)]
#[repr(C)]
pub(crate) struct Shadow {
    pub order: DrawOrder,
    pub blur_radius: ScaledPixels,
    pub bounds: Bounds<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
}

impl From<Shadow> for Primitive {
    fn from(shadow: Shadow) -> Self {
        Primitive::Shadow(shadow)
    }
}

/// The style of a border.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[repr(C)]
pub enum BorderStyle {
    /// A solid border.
    #[default]
    Solid = 0,
    /// A dashed border.
    Dashed = 1,
}

/// A data type representing a 2 dimensional transformation that can be applied to an element.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct TransformationMatrix {
    /// 2x2 matrix containing rotation and scale,
    /// stored row-major
    pub rotation_scale: [[f32; 2]; 2],
    /// translation vector
    pub translation: [f32; 2],
}

impl Eq for TransformationMatrix {}

impl TransformationMatrix {
    /// The unit matrix, has no effect.
    pub fn unit() -> Self {
        Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [0.0, 0.0],
        }
    }

    /// Move the origin by a given point
    pub fn translate(mut self, point: Point<ScaledPixels>) -> Self {
        self.compose(Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [point.x.0, point.y.0],
        })
    }

    /// Clockwise rotation in radians around the origin
    pub fn rotate(self, angle: Radians) -> Self {
        self.compose(Self {
            rotation_scale: [
                [angle.0.cos(), -angle.0.sin()],
                [angle.0.sin(), angle.0.cos()],
            ],
            translation: [0.0, 0.0],
        })
    }

    /// Scale around the origin
    pub fn scale(self, size: Size<f32>) -> Self {
        self.compose(Self {
            rotation_scale: [[size.width, 0.0], [0.0, size.height]],
            translation: [0.0, 0.0],
        })
    }

    /// Perform matrix multiplication with another transformation
    /// to produce a new transformation that is the result of
    /// applying both transformations: first, `other`, then `self`.
    #[inline]
    pub fn compose(self, other: TransformationMatrix) -> TransformationMatrix {
        if other == Self::unit() {
            return self;
        }
        // Perform matrix multiplication
        TransformationMatrix {
            rotation_scale: [
                [
                    self.rotation_scale[0][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][0],
                    self.rotation_scale[0][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][1],
                ],
                [
                    self.rotation_scale[1][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][0],
                    self.rotation_scale[1][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][1],
                ],
            ],
            translation: [
                self.translation[0]
                    + self.rotation_scale[0][0] * other.translation[0]
                    + self.rotation_scale[0][1] * other.translation[1],
                self.translation[1]
                    + self.rotation_scale[1][0] * other.translation[0]
                    + self.rotation_scale[1][1] * other.translation[1],
            ],
        }
    }

    /// Apply transformation to a point, mainly useful for debugging
    pub fn apply(&self, point: Point<Pixels>) -> Point<Pixels> {
        let input = [point.x.0, point.y.0];
        let mut output = self.translation;
        for (i, output_cell) in output.iter_mut().enumerate() {
            for (k, input_cell) in input.iter().enumerate() {
                *output_cell += self.rotation_scale[i][k] * *input_cell;
            }
        }
        Point::new(output[0].into(), output[1].into())
    }
}

impl Default for TransformationMatrix {
    fn default() -> Self {
        Self::unit()
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
pub(crate) struct MonochromeSprite {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub tile: AtlasTile,
    pub transformation: TransformationMatrix,
}

impl From<MonochromeSprite> for Primitive {
    fn from(sprite: MonochromeSprite) -> Self {
        Primitive::MonochromeSprite(sprite)
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
pub(crate) struct PolychromeSprite {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub grayscale: bool,
    pub opacity: f32,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub tile: AtlasTile,
}

impl From<PolychromeSprite> for Primitive {
    fn from(sprite: PolychromeSprite) -> Self {
        Primitive::PolychromeSprite(sprite)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PaintSurface {
    pub order: DrawOrder,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    #[cfg(target_os = "macos")]
    pub image_buffer: core_video::pixel_buffer::CVPixelBuffer,
}

impl From<PaintSurface> for Primitive {
    fn from(surface: PaintSurface) -> Self {
        Primitive::Surface(surface)
    }
}

/// Backplane (PATCH.md): a tile where it is painted. It holds the tile, so what a scene shows stays on the GPU.
#[derive(Clone, Debug)]
pub(crate) struct PaintTile {
    pub order: DrawOrder,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    /// The part of the picture that fills `bounds`, where 0 to 1 is all of it.
    pub uv_bounds: Bounds<f32>,
    pub opacity: f32,
    pub tile: crate::RetainedTile,
}

impl From<PaintTile> for Primitive {
    fn from(tile: PaintTile) -> Self {
        Primitive::RetainedTile(tile)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PathId(pub(crate) usize);

/// Backplane (PATCH.md): where the vertex shader puts a path's logical vertices, and how much of its colour shows.
/// A vertex `v` lands at `(rotate(v - pivot) + pivot + offset) * scale`, in device pixels, where
/// `rotate(d) = (d.x * cos - d.y * sin, d.x * sin + d.y * cos)` and `rotation` is `[cos, sin]`.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PathProjection {
    pub(crate) offset: Point<Pixels>,
    pub(crate) scale: f32,
    /// Always `[1, 0]` on Windows, whose vertices are turned before they are sent (`Path::scale_transformed`).
    pub(crate) rotation: [f32; 2],
    /// Zero for a path that is not turned, so its vertices keep every bit.
    pub(crate) pivot: Point<Pixels>,
    /// Always 1 on Windows, where it is in the path's colour.
    pub(crate) alpha_scale: f32,
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
impl PathProjection {
    fn moved(offset: Point<Pixels>, scale: f32) -> Self {
        Self { offset, scale, rotation: [1., 0.], pivot: Point::default(), alpha_scale: 1. }
    }
}

/// Backplane (PATCH.md): `at` turned about `pivot` by `[cos, sin]`, as the path shaders do it.
fn turned(at: Point<Pixels>, [cos, sin]: [f32; 2], pivot: Point<Pixels>) -> Point<Pixels> {
    let d = at - pivot;
    point(d.x * cos - d.y * sin, d.x * sin + d.y * cos) + pivot
}

/// A line made up of a series of vertices and control points.
#[derive(Clone, Debug)]
pub struct Path<P: Clone + Debug + Default + PartialEq> {
    pub(crate) id: PathId,
    pub(crate) order: DrawOrder,
    pub(crate) bounds: Bounds<P>,
    pub(crate) content_mask: ContentMask<P>,
    // The renderer applies this projection in the vertex shader. The scaled path has physical bounds, but shares logical vertices.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) vertices: std::sync::Arc<Vec<PathVertex<Pixels>>>,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) projection: PathProjection,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    pub(crate) shared_order: bool,
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    pub(crate) vertices: Vec<PathVertex<P>>,
    pub(crate) color: Background,
    /// Backplane (PATCH.md): has a triangle whose edge the shader works out (`curve_to`), not only filled ones.
    pub(crate) curved: bool,
    start: Point<P>,
    current: Point<P>,
    contour_count: usize,
}

impl Path<Pixels> {
    /// Create a new path with the given starting point.
    pub fn new(start: Point<Pixels>) -> Self {
        Self {
            id: PathId(0),
            order: DrawOrder::default(),
            vertices: Default::default(),
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            shared_order: false,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            projection: PathProjection::moved(Point::default(), 1.),
            start,
            current: start,
            bounds: Bounds {
                origin: start,
                size: Default::default(),
            },
            content_mask: Default::default(),
            color: Default::default(),
            curved: false,
            contour_count: 0,
        }
    }

    /// Scale this path by the given factor.
    pub fn scale(&self, factor: f32) -> Path<ScaledPixels> {
        Path {
            id: self.id,
            order: self.order,
            bounds: self.bounds.scale(factor),
            content_mask: self.content_mask.scale(factor),
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            vertices: self.vertices.clone(),
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            shared_order: false,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            projection: PathProjection::moved(Point::default(), factor),
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            vertices: self
                .vertices
                .iter()
                .map(|vertex| vertex.scale(factor))
                .collect(),
            start: self.start.map(|start| start.scale(factor)),
            current: self.current.scale(factor),
            contour_count: self.contour_count,
            color: self.color,
            curved: self.curved,
        }
    }

    /// Backplane (PATCH.md): this path moved by `offset` and then scaled, in one copy: a path kept between frames
    /// is drawn again where a moved camera puts it (`Window::paint_path_at`).
    pub(crate) fn scale_moved(&self, offset: Point<Pixels>, factor: f32) -> Path<ScaledPixels> {
        Path {
            id: self.id,
            order: self.order,
            bounds: Bounds {
                origin: self.bounds.origin + offset,
                size: self.bounds.size,
            }
            .scale(factor),
            content_mask: self.content_mask.scale(factor),
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            vertices: self.vertices.clone(),
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            shared_order: false,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            projection: PathProjection::moved(offset, factor),
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            vertices: self
                .vertices
                .iter()
                .map(|vertex| PathVertex {
                    xy_position: (vertex.xy_position + offset).scale(factor),
                    st_position: vertex.st_position,
                    content_mask: vertex.content_mask.scale(factor),
                })
                .collect(),
            start: (self.start + offset).scale(factor),
            current: (self.current + offset).scale(factor),
            contour_count: self.contour_count,
            color: self.color,
            curved: self.curved,
        }
    }

    /// Backplane (PATCH.md): `scale_moved` of this path turned about `pivot` by `rotation`, `[cos, sin]`. Linux and macOS
    /// share the vertices and turn them in the shader. Elsewhere this makes turned vertices, so each call costs a copy.
    pub(crate) fn scale_transformed(
        &self,
        offset: Point<Pixels>,
        factor: f32,
        rotation: [f32; 2],
        pivot: Point<Pixels>,
    ) -> Path<ScaledPixels> {
        if rotation == [1., 0.] {
            return self.scale_moved(offset, factor);
        }
        let turn = |at| turned(at, rotation, pivot);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let mut path = self.scale_moved(offset, factor);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            path.projection.rotation = rotation;
            path.projection.pivot = pivot;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let mut path = {
            let mut path = self.clone();
            #[cfg(target_os = "windows")]
            let vertices = std::sync::Arc::make_mut(&mut path.vertices);
            #[cfg(not(target_os = "windows"))]
            let vertices = &mut path.vertices;
            for vertex in vertices {
                vertex.xy_position = turn(vertex.xy_position);
            }
            path.scale_moved(offset, factor)
        };
        // the box of the turned box: it holds the path at any angle
        let corners = [
            self.bounds.origin,
            self.bounds.top_right(),
            self.bounds.bottom_left(),
            self.bounds.bottom_right(),
        ]
        .map(turn);
        let low = corners.iter().fold(corners[0], |low, at| low.min(at));
        let high = corners.iter().fold(corners[0], |high, at| high.max(at));
        path.bounds = Bounds::from_corners(low + offset, high + offset).scale(factor);
        path.start = (turn(self.start) + offset).scale(factor);
        path.current = (turn(self.current) + offset).scale(factor);
        path
    }

    /// Move the start, current point to the given point.
    pub fn move_to(&mut self, to: Point<Pixels>) {
        self.contour_count += 1;
        self.start = to;
        self.current = to;
    }

    /// Draw a straight line from the current point to the given point.
    pub fn line_to(&mut self, to: Point<Pixels>) {
        self.contour_count += 1;
        if self.contour_count > 1 {
            self.push_triangle(
                (self.start, self.current, to),
                (point(0., 1.), point(0., 1.), point(0., 1.)),
            );
        }
        self.current = to;
    }

    /// Draw a curve from the current point to the given point, using the given control point.
    pub fn curve_to(&mut self, to: Point<Pixels>, ctrl: Point<Pixels>) {
        self.contour_count += 1;
        if self.contour_count > 1 {
            self.push_triangle(
                (self.start, self.current, to),
                (point(0., 1.), point(0., 1.), point(0., 1.)),
            );
        }

        self.push_triangle(
            (self.current, ctrl, to),
            (point(0., 0.), point(0.5, 0.), point(1., 1.)),
        );
        self.current = to;
    }

    /// Backplane (PATCH.md): the triangles of `other` behind this path's own.
    pub fn append(&mut self, other: &Path<Pixels>) {
        if other.vertices.is_empty() {
            return;
        }
        self.bounds = self.bounds.union(&other.bounds);
        self.curved |= other.curved;
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let vertices = std::sync::Arc::make_mut(&mut self.vertices);
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let vertices = &mut self.vertices;
        vertices.extend(other.vertices.iter().cloned());
    }

    /// Backplane (PATCH.md): widens the box this path is clipped to. A pixel whose centre is outside is dropped, so the
    /// tight box cuts the soft edge off a shape that ends between two pixel centres.
    pub fn outset(&mut self, by: Pixels) {
        self.bounds = self.bounds.dilate(by);
    }

    /// The vertices of this path, three to a triangle.
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    /// What this path takes up.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    /// Push a triangle to the Path.
    pub fn push_triangle(
        &mut self,
        xy: (Point<Pixels>, Point<Pixels>, Point<Pixels>),
        st: (Point<f32>, Point<f32>, Point<f32>),
    ) {
        self.curved |= st.0 != st.1 || st.1 != st.2;
        self.bounds = self
            .bounds
            .union(&Bounds {
                origin: xy.0,
                size: Default::default(),
            })
            .union(&Bounds {
                origin: xy.1,
                size: Default::default(),
            })
            .union(&Bounds {
                origin: xy.2,
                size: Default::default(),
            });

        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let vertices = std::sync::Arc::make_mut(&mut self.vertices);
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        let vertices = &mut self.vertices;
        vertices.push(PathVertex {
            xy_position: xy.0,
            st_position: st.0,
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            content_mask: Default::default(),
        });
        vertices.push(PathVertex {
            xy_position: xy.1,
            st_position: st.1,
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            content_mask: Default::default(),
        });
        vertices.push(PathVertex {
            xy_position: xy.2,
            st_position: st.2,
            #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
            content_mask: Default::default(),
        });
    }
}

impl<T> Path<T>
where
    T: Clone + Debug + Default + PartialEq + PartialOrd + Add<T, Output = T> + Sub<Output = T>,
{
    #[allow(unused)]
    pub(crate) fn clipped_bounds(&self) -> Bounds<T> {
        self.bounds.intersect(&self.content_mask.bounds)
    }

    /// Backplane (PATCH.md): whether `flat_color` has one.
    #[allow(unused)]
    pub(crate) fn is_flat(&self) -> bool {
        !self.curved && self.color.is_solid()
    }

    /// Backplane (PATCH.md): the one colour that every fragment of this path has, its alpha multiplied in. None for a
    /// gradient, a pattern or a curved edge: those take the shader that works each fragment out.
    #[allow(unused)]
    pub(crate) fn flat_color(&self) -> Option<[f32; 4]> {
        (!self.curved).then(|| self.color.premultiplied_solid()).flatten()
    }
}

impl From<Path<ScaledPixels>> for Primitive {
    fn from(path: Path<ScaledPixels>) -> Self {
        Primitive::Path(path)
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
pub(crate) struct PathVertex<P: Clone + Debug + Default + PartialEq> {
    pub(crate) xy_position: Point<P>,
    pub(crate) st_position: Point<f32>,
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    pub(crate) content_mask: ContentMask<P>,
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
impl PathVertex<Pixels> {
    pub fn scale(&self, factor: f32) -> PathVertex<ScaledPixels> {
        PathVertex {
            xy_position: self.xy_position.scale(factor),
            st_position: self.st_position,
            content_mask: self.content_mask.scale(factor),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{px, size};
    use rand::{Rng, SeedableRng, rngs::StdRng};

    fn area(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(y)),
            size: size(ScaledPixels(width), ScaledPixels(height)),
        }
    }
    fn any(rng: &mut StdRng) -> Bounds<ScaledPixels> {
        area(
            rng.random_range(0.0..300.),
            rng.random_range(0.0..300.),
            rng.random_range(1.0..90.),
            rng.random_range(1.0..90.),
        )
    }
    fn window() -> ContentMask<ScaledPixels> {
        ContentMask { bounds: area(0., 0., 400., 400.) }
    }
    fn path(bounds: Bounds<ScaledPixels>) -> Path<ScaledPixels> {
        let at = |p: Point<ScaledPixels>| p.map(|v| px(v.0));
        let mut path = Path::new(at(bounds.origin));
        path.line_to(at(bounds.origin));
        path.line_to(at(bounds.bottom_right()));
        let mut path = path.scale(1.);
        path.content_mask = window();
        path
    }
    fn paint(scene: &mut Scene, rng: &mut StdRng, count: usize) {
        for _ in 0..count {
            let bounds = any(rng);
            match rng.random_range(0..8) {
                0 => {
                    scene.push_layer(bounds);
                    for _ in 0..3 {
                        scene.insert_primitive(Quad { bounds, content_mask: window(), ..Default::default() });
                    }
                    scene.pop_layer();
                }
                1 | 2 => scene.insert_path(path(bounds)),
                _ => scene.insert_primitive(Quad { bounds, content_mask: window(), ..Default::default() }),
            }
        }
    }

    /// Each picture painted, in the order it was: where it is, its order, and which layer or run of paths it shares that with.
    fn painted(scene: &Scene) -> Vec<(Bounds<ScaledPixels>, DrawOrder, usize, bool)> {
        let (mut all, mut layer, mut inside) = (Vec::new(), 0, false);
        for operation in &scene.paint_operations {
            match operation {
                PaintOperation::Primitive(p) => {
                    all.push((p.bounds().intersect(&p.content_mask().bounds), p.order(), if inside { layer } else { 0 }, false))
                }
                PaintOperation::Path(id) => {
                    let path = scene.path(*id).unwrap();
                    assert_eq!(path.id, *id);
                    all.push((path.clipped_bounds(), path.order, 0, true));
                }
                PaintOperation::StartLayer(_) => (layer, inside) = (layer + 1, true),
                PaintOperation::EndLayer => inside = false,
            }
        }
        all
    }
    fn check(scene: &Scene) {
        let all = painted(scene);
        for (i, (over, order, layer, path)) in all.iter().enumerate() {
            for (under, below, other, was_path) in &all[..i] {
                if under.intersects(over) && !(*layer > 0 && layer == other) {
                    // (paths one after the other under one clip may share an order: the sort keeps them as they came)
                    assert!(below < order || (*path && *was_path && below == order), "{under:?} at {below} is under {over:?} at {order}");
                }
            }
        }
    }

    #[test]
    fn a_path_has_one_colour_unless_it_is_curved_or_no_solid() {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let mut flat = Path::new(at(0., 0.));
        flat.line_to(at(0., 10.));
        flat.line_to(at(10., 10.));
        flat.color = crate::hsla(0., 1., 0.5, 0.5).into();
        assert_eq!(flat.scale(2.).flat_color(), Some([0.5, 0., 0., 0.5]));
        let mut curved = Path::new(at(0., 0.));
        curved.curve_to(at(10., 10.), at(0., 10.));
        curved.color = flat.color;
        assert_eq!(curved.scale_moved(at(1., 1.), 2.).flat_color(), None);
        flat.append(&curved);
        assert_eq!(flat.flat_color(), None);
        let mut striped = Path::new(at(0., 0.));
        striped.color = crate::pattern_slash(crate::red(), 1., 1.);
        assert_eq!(striped.flat_color(), None);
    }

    /// Where the shaders put each vertex of `path`, worked out as they do it.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn placed(path: &Path<ScaledPixels>) -> Vec<Point<f32>> {
        let PathProjection { offset, scale, rotation: [cos, sin], pivot, .. } = path.projection;
        let place = |v: Point<Pixels>| {
            let d = v - pivot;
            let r = point(d.x * cos - d.y * sin, d.x * sin + d.y * cos);
            (r + pivot + offset).map(|p| p.0 * scale)
        };
        path.vertices.iter().map(|v| place(v.xy_position)).collect()
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn a_path_that_is_not_turned_is_placed_as_a_moved_one_bit_for_bit() {
        let mut rng = StdRng::seed_from_u64(7);
        for _ in 0..200 {
            let mut at = || point(px(rng.random_range(-9e4..9e4)), px(rng.random_range(-9e4..9e4)));
            let mut path = Path::new(at());
            path.line_to(at());
            path.line_to(at());
            let (offset, pivot) = (at(), at());
            let (moved, same) = (path.scale_moved(offset, 1.7), path.scale_transformed(offset, 1.7, [1., 0.], pivot));
            assert_eq!(moved.projection, same.projection);
            assert_eq!(moved.bounds, same.bounds);
            let plain: Vec<_> = path.vertices.iter().map(|v| (v.xy_position + offset).map(|p| p.0 * 1.7)).collect();
            assert_eq!(placed(&same), plain);
        }
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    fn a_path_turns_about_its_pivot_before_it_is_moved_and_scaled() {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let mut path = Path::new(at(10., 20.));
        path.line_to(at(30., 20.));
        path.line_to(at(30., 25.));
        // a quarter turn, clockwise on the screen: (x, y) -> (10 - (y - 20), 20 + (x - 10)), then + (1, 2), then * 2
        let turned = path.scale_transformed(at(1., 2.), 2., [0., 1.], at(10., 20.));
        assert_eq!(placed(&turned), [point(22., 44.), point(22., 84.), point(12., 84.)]);
        assert_eq!(turned.bounds, area(12., 44., 10., 40.));
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        assert!(std::sync::Arc::ptr_eq(&path.vertices, &turned.vertices), "the vertices on the GPU are the same");

        for step in 0..64 {
            let (sin, cos) = (step as f32 * 0.1).sin_cos();
            let turned = path.scale_transformed(at(3., -4.), 1.5, [cos, sin], at(-50., 70.));
            let holds = turned.bounds.dilate(ScaledPixels(0.01));
            for p in placed(&turned) {
                assert!(holds.contains(&p.map(ScaledPixels)), "{p:?} is outside {holds:?}");
            }
        }
    }

    fn tile(bounds: Bounds<ScaledPixels>) -> PaintTile {
        let queue = std::sync::Arc::new(crate::retained_tile::TileQueue::default());
        let side = crate::DevicePixels(64);
        PaintTile {
            order: 0,
            bounds,
            content_mask: window(),
            uv_bounds: Bounds { origin: point(0., 0.), size: size(1., 1.) },
            opacity: 1.,
            tile: queue.rasterize(size(side, side), &[], 1., Point::default(), true).unwrap(),
        }
    }
    fn kinds(scene: &Scene) -> Vec<(&'static str, usize)> {
        scene
            .batches()
            .map(|batch| match batch {
                PrimitiveBatch::Quads(quads) => ("quads", quads.len()),
                PrimitiveBatch::Paths(paths) => ("paths", paths.len()),
                PrimitiveBatch::RetainedTiles(tiles) => ("tiles", tiles.len()),
                _ => ("other", 0),
            })
            .collect()
    }

    #[test]
    fn tiles_are_painted_between_what_is_under_and_over_them() {
        let all = area(0., 0., 200., 100.);
        let quad = || Quad { bounds: all, content_mask: window(), ..Default::default() };
        let mut scene = Scene::default();
        scene.insert_primitive(quad());
        scene.insert_primitive(tile(area(0., 0., 100., 100.)));
        scene.insert_primitive(tile(area(100., 0., 100., 100.)));
        scene.insert_path(path(all));
        scene.insert_primitive(tile(all)); // another layer, over the path
        scene.insert_primitive(tile(area(900., 0., 50., 50.))); // outside the window
        scene.insert_primitive(quad());
        scene.finish();
        let painted = [("quads", 1), ("tiles", 2), ("paths", 1), ("tiles", 1), ("quads", 1)];
        assert_eq!(kinds(&scene), painted);
        assert_eq!(scene.path_vertices, scene.paths[0].vertices.len());

        // a cached view painted again shows the same tiles, and holds them once the first scene is gone
        let ids: Vec<_> = scene.retained_tiles.iter().map(|tile| tile.tile.id()).collect();
        let mut next = Scene::default();
        next.replay(0..scene.len(), &scene);
        next.finish();
        scene.clear();
        assert!(scene.retained_tiles.is_empty());
        assert_eq!(kinds(&next), painted);
        assert_eq!(next.retained_tiles.iter().map(|tile| tile.tile.id()).collect::<Vec<_>>(), ids);
    }

    #[test]
    fn in_one_layer_tiles_go_over_quads_and_under_paths() {
        let all = area(0., 0., 100., 100.);
        let mut scene = Scene::default();
        scene.push_layer(all);
        scene.insert_path(path(all));
        scene.insert_primitive(tile(all));
        scene.insert_primitive(Quad { bounds: all, content_mask: window(), ..Default::default() });
        scene.pop_layer();
        scene.finish();
        assert_eq!(kinds(&scene), [("quads", 1), ("tiles", 1), ("paths", 1)]);
    }

    #[test]
    fn what_is_replayed_stays_over_what_it_covers_and_under_what_covers_it() {
        for seed in 0..300 {
            let mut rng = StdRng::seed_from_u64(seed);
            let mut last = Scene::default();
            let mut parts = Vec::new();
            for _ in 0..4 {
                let from = last.len();
                paint(&mut last, &mut rng, 12);
                parts.push(from..last.len());
            }
            last.finish();
            check(&last);
            // some parts again, others anew, for a few frames
            for _ in 0..4 {
                let mut next = Scene::default();
                let mut places = Vec::new();
                for part in &parts {
                    let from = next.len();
                    if rng.random_range(0..3) > 0 {
                        next.replay(part.clone(), &last);
                    } else {
                        let count = rng.random_range(0..12);
                        paint(&mut next, &mut rng, count);
                    }
                    places.push(from..next.len());
                }
                next.finish();
                check(&next);
                (last, parts) = (next, places);
            }
        }
    }

    #[test]
    fn a_window_replayed_part_by_part_keeps_its_orders() {
        let quad = |bounds| Quad { bounds, content_mask: window(), ..Default::default() };
        let mut first = Scene::default();
        first.insert_primitive(quad(area(0., 0., 400., 400.)));
        let mut parts = vec![0..1];
        for x in [0., 200.] {
            let from = first.len();
            first.insert_primitive(quad(area(x, 0., 200., 400.)));
            for row in 0..10 {
                first.insert_primitive(quad(area(x + 5., row as f32 * 40., 190., 38.)));
                first.insert_path(path(area(x + 10., row as f32 * 40. + 5., 20., 20.)));
            }
            parts.push(from..first.len());
        }
        first.finish();
        let mut last = Scene::default();
        for part in parts {
            last.replay(part, &first);
        }
        last.finish();
        let orders = |scene: &Scene| painted(scene).iter().map(|p| p.1).collect::<Vec<_>>();
        assert_eq!(orders(&first), orders(&last));
        assert_eq!(orders(&last).iter().max(), Some(&4));
    }
}
