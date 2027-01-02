//! Backplane (PATCH.md): path vertices that stay on the GPU between frames, as `blade/kept_vertices.rs` does on Linux.
//!
//! Metal retains the buffers a command buffer draws from until it has run, and a place in a page is written once, so
//! neither a wait nor a copy pass is needed here.

use crate::platform::kept_pages::{Fill, PAGE, with_room};
use crate::{Path, PathVertex, Pixels, ScaledPixels};
use collections::FxHashMap;
use metal::MTLResourceOptions;
use std::sync::{Arc, Weak};

type Vertices = Vec<PathVertex<Pixels>>;

const VERTEX: u64 = 16;
/// A frame with fewer keeps none.
const FEW: usize = 20_000;
/// Vertices held at most: 512 MB. What does not fit is sent every frame.
const HELD: u64 = crate::Window::KEPT_VERTICES as u64;
/// Vertices in a buffer made for one frame: 256 MB, unless a single path has more.
const SENT: u64 = 1 << 24;

struct Kept {
    /// Never upgraded to be read, but while it lives nothing else can have the address that names it.
    owner: Weak<Vertices>,
    count: u64,
    at: Option<(usize, u64)>,
    seen: bool,
}

struct Page {
    buffer: metal::Buffer,
    size: u64,
    used: u64,
    live: u64,
}

impl Page {
    fn fill(&self) -> Fill {
        Fill { size: self.size, used: self.used, live: self.live }
    }
}

/// The vertices that only this frame has on the GPU.
pub(super) struct FreshVertices {
    pub(super) buffers: Vec<metal::Buffer>,
    /// The buffer and first vertex of each path of the frame, None for one that is kept.
    pub(super) places: Vec<Option<(usize, u64)>>,
}

#[derive(Default)]
pub(super) struct KeptVertices {
    kept: FxHashMap<usize, Kept>,
    pages: Vec<Option<Page>>,
    /// The last page made.
    last: usize,
    /// Where the vertices of each path of the frame are.
    places: Vec<Option<(usize, u64)>>,
}

impl KeptVertices {
    /// The page and first vertex of the frame's path, when it is kept.
    pub(super) fn place(&self, path: usize) -> Option<(usize, u64)> {
        self.places.get(path).copied().flatten()
    }

    pub(super) fn page(&self, page: usize) -> Option<&metal::BufferRef> {
        Some(&self.pages.get(page)?.as_ref()?.buffer)
    }

    /// Buffers with the vertices of those of `paths` that are not kept, and where each of these has its own. `paths` are
    /// those that `prepare` was given. A buffer ends between two paths, before it is larger than the device allows.
    pub(super) fn fresh<'a>(
        &self,
        device: &metal::Device,
        paths: impl Iterator<Item = &'a Path<ScaledPixels>> + Clone,
    ) -> FreshVertices {
        let most = (device.max_buffer_length() / VERTEX).min(SENT);
        let mut sizes: Vec<u64> = Vec::new();
        let places: Vec<_> = paths
            .clone()
            .enumerate()
            .map(|(i, path)| {
                let count = path.vertices.len() as u64;
                if count == 0 || self.place(i).is_some() {
                    return None;
                }
                if count * VERTEX > device.max_buffer_length() {
                    log::error!("a path of {count} vertices is more than a buffer of this device holds");
                    return None;
                }
                if sizes.last().is_none_or(|size| size + count > most) {
                    sizes.push(0);
                }
                let start = *sizes.last()?;
                *sizes.last_mut()? += count;
                Some((sizes.len() - 1, start))
            })
            .collect();
        let buffers: Vec<_> = sizes
            .iter()
            .map(|size| device.new_buffer(size * VERTEX, MTLResourceOptions::StorageModeShared))
            .collect();
        for (path, place) in paths.clone().zip(&places) {
            if let Some((buffer, start)) = *place {
                write(&buffers[buffer], start, &path.vertices);
            }
        }
        static PROFILE: std::sync::LazyLock<bool> =
            std::sync::LazyLock::new(|| std::env::var_os("KB_PROFILE_GPU").is_some());
        if *PROFILE {
            let kept: u64 = self.pages.iter().flatten().map(|page| page.live).sum();
            let largest = paths.clone().map(|path| path.vertices.len()).max();
            eprintln!(
                "path vertices: {} sent for this frame in {} buffers, {kept} kept, {} paths, largest {largest:?}; a buffer holds {}",
                sizes.iter().sum::<u64>(),
                sizes.len(),
                places.len(),
                device.max_buffer_length() / VERTEX,
            );
        }
        FreshVertices { buffers, places }
    }

    /// Once a frame, before its passes.
    /// `paths`: those of the tiles to draw, then the scene's.
    pub(super) fn prepare<'a>(
        &mut self,
        device: &metal::Device,
        paths: impl Iterator<Item = &'a Path<ScaledPixels>> + Clone,
        ahead: &'a [Arc<Vertices>],
    ) {
        const { assert!(size_of::<PathVertex<Pixels>>() as u64 == VERTEX) };
        self.forget();
        self.places.clear();
        if ahead.is_empty() && paths.clone().map(|path| path.vertices.len()).sum::<usize>() < FEW {
            return;
        }
        for (vertices, drawn) in ahead.iter().map(|v| (v, false)).chain(paths.map(|p| (&p.vertices, true))) {
            let count = vertices.len() as u64;
            let mut at = None;
            if count > 0 {
                let kept = self.kept.entry(Arc::as_ptr(vertices) as usize).or_insert_with(|| Kept {
                    owner: Arc::downgrade(vertices),
                    count,
                    at: None,
                    seen: false,
                });
                // Nobody but the frame's scene holds the vertices of a path made anew each frame.
                let lasting = kept.seen || Arc::strong_count(vertices) > 1;
                kept.seen = true;
                if lasting && kept.at.is_none() {
                    kept.at = room(&mut self.pages, &mut self.last, device, count);
                    if let Some((page, start)) = kept.at
                        && let Some(page) = &self.pages[page]
                    {
                        write(&page.buffer, start, vertices);
                    }
                }
                at = kept.at;
            }
            if drawn {
                self.places.push(at);
            }
        }
    }

    /// Lets go of the vertices whose owners are gone, and of the pages with none left.
    fn forget(&mut self) {
        let pages = &mut self.pages;
        self.kept.retain(|_, kept| {
            if kept.owner.strong_count() > 0 {
                return true;
            }
            if let Some(page) = kept.at.and_then(|(page, _)| pages[page].as_mut()) {
                page.live -= kept.count;
            }
            false
        });
        // A page of nothing but holes goes, and one of mostly holes: what is still drawn of that is written again
        // elsewhere, by this frame.
        let spent: Vec<bool> = pages.iter().map(|page| page.as_ref().is_some_and(|page| page.fill().spent())).collect();
        if spent.contains(&true) {
            self.kept.values_mut().filter(|kept| kept.at.is_some_and(|(page, _)| spent[page])).for_each(|kept| kept.at = None);
        }
        for (slot, _) in pages.iter_mut().zip(&spent).filter(|(_, spent)| **spent) {
            *slot = None;
        }
        while pages.last().is_some_and(Option::is_none) {
            pages.pop();
        }
    }
}

/// Writes `vertices` into a shared buffer from its vertex `at` on.
fn write(buffer: &metal::BufferRef, at: u64, vertices: &Vertices) {
    assert!((at + vertices.len() as u64) * VERTEX <= buffer.length());
    // SAFETY: the place is within the buffer, no frame draws from it yet, and a vertex is four `f32` in a `repr(C)` struct.
    unsafe {
        std::ptr::copy_nonoverlapping(
            vertices.as_ptr() as *const u8,
            (buffer.contents() as *mut u8).add((at * VERTEX) as usize),
            vertices.len() * VERTEX as usize,
        );
    }
}

/// Puts a page where one has gone, or behind the others. Each picture's pages are made before the last one's go, so
/// without this the list would only grow.
fn put(pages: &mut Vec<Option<Page>>, page: Page) -> usize {
    let i = pages.iter().position(Option::is_none).unwrap_or(pages.len());
    if i == pages.len() {
        pages.push(None);
    }
    pages[i] = Some(page);
    i
}

fn room(pages: &mut Vec<Option<Page>>, last: &mut usize, device: &metal::Device, count: u64) -> Option<(usize, u64)> {
    if let Some(i) = with_room(*last, count, pages.iter().map(|page| page.as_ref().map(Page::fill)))
        && let Some(page) = &mut pages[i]
    {
        page.used += count;
        page.live += count;
        return Some((i, page.used - count));
    }
    let size = count.max(PAGE);
    let held: u64 = pages.iter().flatten().map(|page| page.size).sum();
    if held + size > HELD || size * VERTEX > device.max_buffer_length() {
        return None;
    }
    let buffer = device.new_buffer(size * VERTEX, MTLResourceOptions::StorageModeShared);
    *last = put(pages, Page { buffer, size, used: count, live: count });
    Some((*last, 0))
}
