//! Backplane (PATCH.md): pictures of paths that stay on the GPU between frames, and are painted again as one textured quad each.
//!
//! `Window::rasterize_tile` queues the drawing and gives the handle at once. The renderer draws what is queued at the start of its next
//! frame, on the same command buffer, so the frame that asked for a tile can already paint it. The queue is the window's and not the
//! scene's: a scene that is replaced before it is presented, or whose picture was lost, must not take its tiles' drawing with it.

use crate::{DevicePixels, Hsla, Path, Pixels, Point, ScaledPixels, Size};
use parking_lot::Mutex;
use std::sync::{
    Arc, Weak,
    atomic::{AtomicU64, Ordering::Relaxed},
};

/// Names a tile, for the whole run of the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RetainedTileId(u64);

/// A picture on the GPU of one window, premultiplied and with 8 bits a channel, made by `Window::rasterize_tile` and painted by
/// `Window::paint_retained_tile`. A clone is the same picture. The GPU's memory is given back in the next frame after the last clone is
/// dropped, which may happen on any thread.
#[derive(Clone)]
pub struct RetainedTile(Arc<Tile>);

struct Tile {
    id: RetainedTileId,
    size_px: Size<DevicePixels>,
    queue: Arc<TileQueue>,
}

impl RetainedTile {
    /// The longest side a tile can have: what every graphics card takes.
    pub const MAX_SIDE: i32 = 4096;

    /// The tile's name.
    pub fn id(&self) -> RetainedTileId {
        self.0.id
    }
    /// How large the picture is, in its own pixels.
    pub fn size_px(&self) -> Size<DevicePixels> {
        self.0.size_px
    }
    /// What the picture takes up on the GPU.
    pub fn byte_size(&self) -> usize {
        self.0.size_px.width.0 as usize * self.0.size_px.height.0 as usize * 4
    }
    /// Whether the tile is on the GPU that `queue` is of.
    pub(crate) fn is_of(&self, queue: &Arc<TileQueue>) -> bool {
        Arc::ptr_eq(&self.0.queue, queue)
    }
}

impl std::fmt::Debug for RetainedTile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetainedTile").field("id", &self.0.id).field("size_px", &self.0.size_px).finish()
    }
}

impl Drop for Tile {
    fn drop(&mut self) {
        self.queue.jobs.lock().retain(|job| job.id != self.id);
        self.queue.retired.lock().push(self.id);
    }
}

/// A tile to draw: its paths, placed in its own pixels.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub(crate) struct TileJob {
    pub(crate) id: RetainedTileId,
    pub(crate) size_px: Size<DevicePixels>,
    pub(crate) msaa: bool,
    pub(crate) paths: Vec<Path<ScaledPixels>>,
    tile: Weak<Tile>,
    /// How often it failed.
    failed: u8,
}

/// What a window and its renderer tell each other about tiles.
#[derive(Default)]
pub(crate) struct TileQueue {
    jobs: Mutex<Vec<TileJob>>,
    retired: Mutex<Vec<RetainedTileId>>,
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
impl TileQueue {
    /// Queues a tile. None for a size that no tile can have.
    pub(crate) fn rasterize(
        self: &Arc<Self>,
        size_px: Size<DevicePixels>,
        paths: &[(&Path<Pixels>, Hsla)],
        scale: f32,
        offset: Point<Pixels>,
        msaa: bool,
    ) -> Option<RetainedTile> {
        let side = 1..=RetainedTile::MAX_SIDE;
        if !side.contains(&size_px.width.0)
            || !side.contains(&size_px.height.0)
            || !scale.is_finite()
            || scale <= 0.
            || !offset.x.0.is_finite()
            || !offset.y.0.is_finite()
        {
            return None;
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = RetainedTileId(NEXT.fetch_add(1, Relaxed));
        let whole = crate::Bounds {
            origin: Point::default(),
            size: size_px.map(|side| ScaledPixels(side.0 as f32)),
        };
        let paths = paths
            .iter()
            .filter_map(|(path, color)| {
                let mut path = path.scale_moved(offset.map(|v| v * scale.recip()), scale);
                path.content_mask.bounds = whole;
                path.color = (*color).into();
                (!path.clipped_bounds().is_empty()).then_some(path)
            })
            .collect();
        let tile = Arc::new(Tile { id, size_px, queue: self.clone() });
        self.jobs.lock().push(TileJob { id, size_px, msaa, paths, tile: Arc::downgrade(&tile), failed: 0 });
        Some(RetainedTile(tile))
    }

    /// Once a frame: the tiles nobody has any more, whose textures go, and then what there is to draw.
    /// (In this order: a tile dropped in between is not drawn, and one dropped later is among the next frame's.)
    pub(crate) fn take(&self) -> (Vec<RetainedTileId>, Vec<TileJob>) {
        let retired = self.take_retired();
        let mut jobs = std::mem::take(&mut *self.jobs.lock());
        jobs.retain(TileJob::is_wanted);
        (retired, jobs)
    }

    pub(crate) fn take_retired(&self) -> Vec<RetainedTileId> {
        std::mem::take(&mut *self.retired.lock())
    }

    /// Jobs that did not reach the GPU: the next frame draws them, before any newer ones.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn again(&self, mut old: Vec<TileJob>) {
        let mut jobs = self.jobs.lock();
        // (asked under the lock: a tile dropped from here on finds its job in the queue)
        old.retain(TileJob::is_wanted);
        old.append(&mut jobs);
        *jobs = old;
    }

    /// Jobs that the GPU failed at. They are drawn again, but one that fails again and again is given up, and its tile paints nothing:
    /// otherwise every frame would fail with it.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn failed(&self, mut jobs: Vec<TileJob>) {
        jobs.retain_mut(|job| {
            job.failed += 1;
            if job.failed == TileJob::TRIES {
                log::error!("the graphics card cannot draw a tile of {:?} with {} paths", job.size_px, job.paths.len());
                self.retired.lock().push(job.id);
            }
            job.failed < TileJob::TRIES
        });
        self.again(jobs);
    }
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
impl TileJob {
    const TRIES: u8 = 3;

    fn is_wanted(&self) -> bool {
        self.tile.strong_count() > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{point, px, red, size};

    fn sized(width: i32, height: i32) -> Size<DevicePixels> {
        size(DevicePixels(width), DevicePixels(height))
    }
    fn path() -> Path<Pixels> {
        let mut path = Path::new(point(px(10.), px(10.)));
        path.line_to(point(px(20.), px(10.)));
        path.line_to(point(px(20.), px(20.)));
        path
    }
    fn tile(queue: &Arc<TileQueue>, path: &Path<Pixels>) -> RetainedTile {
        queue.rasterize(sized(64, 32), &[(path, red())], 2., point(px(-20.), px(-10.)), true).unwrap()
    }

    #[test]
    fn a_tile_is_drawn_once_and_retired_when_its_last_handle_goes() {
        let (queue, path) = (Arc::new(TileQueue::default()), path());
        let first = tile(&queue, &path);
        assert_eq!((first.size_px(), first.byte_size()), (sized(64, 32), 64 * 32 * 4));
        let (retired, jobs) = queue.take();
        assert!(retired.is_empty() && jobs.len() == 1 && jobs[0].id == first.id());
        assert!(queue.take().1.is_empty(), "drawn once");

        let clone = first.clone();
        let id = first.id();
        drop(first);
        assert!(queue.take().0.is_empty(), "a clone keeps it");
        std::thread::spawn(move || drop(clone)).join().unwrap();
        assert_eq!(queue.take().0, [id]);
        assert!(queue.take().0.is_empty());
        assert_ne!(tile(&queue, &path).id(), id);
    }

    #[test]
    fn a_tile_dropped_before_it_is_drawn_is_not_drawn() {
        let (queue, path) = (Arc::new(TileQueue::default()), path());
        drop(tile(&queue, &path));
        let kept = tile(&queue, &path);
        let (_, jobs) = queue.take();
        assert_eq!(jobs.iter().map(|job| job.id).collect::<Vec<_>>(), [kept.id()]);
        assert_eq!(Arc::strong_count(&path.vertices), 2, "the other's job let go of the path");
    }

    #[test]
    fn a_failed_tile_is_drawn_again_before_newer_ones_unless_it_was_dropped() {
        let (queue, path) = (Arc::new(TileQueue::default()), path());
        let (kept, gone) = (tile(&queue, &path), tile(&queue, &path));
        let (_, failed) = queue.take();
        drop(gone);
        let newer = tile(&queue, &path);
        queue.again(failed);
        let (retired, jobs) = queue.take();
        assert_eq!(jobs.iter().map(|job| job.id).collect::<Vec<_>>(), [kept.id(), newer.id()]);
        assert_eq!(retired.len(), 1);
    }

    #[test]
    fn a_tile_that_always_fails_is_given_up_and_paints_nothing() {
        let (queue, path) = (Arc::new(TileQueue::default()), path());
        let bad = tile(&queue, &path);
        for _ in 0..TileJob::TRIES {
            let (retired, jobs) = queue.take();
            assert!(retired.is_empty() && jobs.len() == 1);
            queue.again(jobs); // (no drawable: that is no failure of the tile's)
            queue.failed(queue.take().1);
        }
        let (retired, jobs) = queue.take();
        assert!(retired == [bad.id()] && jobs.is_empty());
    }

    #[test]
    fn paths_are_placed_in_the_tiles_own_pixels_and_those_outside_are_left_out() {
        let (queue, path) = (Arc::new(TileQueue::default()), path());
        let _tile = tile(&queue, &path);
        let job = &queue.take().1[0];
        // v * 2 + (-20, -10)
        assert_eq!(job.paths[0].bounds.origin, point(ScaledPixels(0.), ScaledPixels(10.)));
        assert_eq!(job.paths[0].bounds.bottom_right(), point(ScaledPixels(20.), ScaledPixels(30.)));
        assert!(Arc::ptr_eq(&job.paths[0].vertices, &path.vertices), "no vertex is copied");

        let _blank = queue.rasterize(sized(64, 64), &[(&path, red())], 1., point(px(500.), px(0.)), true).unwrap();
        assert!(queue.take().1[0].paths.is_empty());
    }

    #[test]
    fn a_size_or_place_that_cannot_be_drawn_gives_no_tile() {
        let queue = Arc::new(TileQueue::default());
        let ask = |w, h, scale, x| queue.rasterize(sized(w, h), &[], scale, point(px(x), px(0.)), false).is_some();
        assert!(ask(1, RetainedTile::MAX_SIDE, 1., 0.));
        assert!(!ask(0, 5, 1., 0.) && !ask(5, -1, 1., 0.) && !ask(RetainedTile::MAX_SIDE + 1, 5, 1., 0.));
        assert!(!ask(5, 5, 0., 0.) && !ask(5, 5, f32::NAN, 0.) && !ask(5, 5, 1., f32::INFINITY));
    }
}
