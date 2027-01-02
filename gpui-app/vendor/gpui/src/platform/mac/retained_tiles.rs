//! Backplane (PATCH.md): the textures of a window's tiles (`Window::rasterize_tile`), and what paths are drawn into before their samples
//! are resolved.
//!
//! Metal keeps the textures a command buffer uses until it has run, so one that is let go of here needs no wait.

use super::metal_renderer::build_path_rasterization_pipeline_state;
use crate::{
    DevicePixels, RetainedTileId, Size,
    retained_tile::TileQueue,
};
use collections::FxHashMap;
use metal::{MTLGPUFamily, MTLPixelFormat, MTLStorageMode, MTLTextureType, MTLTextureUsage};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};

/// A texture that paths end up in, or None for a size there is none of (Metal aborts on it).
pub(super) fn path_texture(device: &metal::DeviceRef, size: Size<DevicePixels>) -> Option<metal::Texture> {
    if size.width.0 <= 0 || size.height.0 <= 0 {
        return None;
    }
    let descriptor = metal::TextureDescriptor::new();
    descriptor.set_width(size.width.0 as u64);
    descriptor.set_height(size.height.0 as u64);
    descriptor.set_pixel_format(MTLPixelFormat::BGRA8Unorm);
    descriptor.set_storage_mode(MTLStorageMode::Private);
    descriptor.set_usage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
    Some(device.new_texture(&descriptor))
}

/// Whether a pass may keep its samples in the GPU's tile memory alone, which takes no memory and no bandwidth. Apple's own GPUs can, until a pass
/// has more triangles than the GPU has room to sort: then it must put the samples aside, has nowhere to, and the whole command buffer fails
/// (`MTLCommandBufferErrorMemoryless`). Where that is, Apple does not say, so it is learned: after a failure, passes as large get memory.
#[derive(Clone)]
pub(super) struct Memoryless(Arc<AtomicUsize>);

impl Memoryless {
    pub(super) fn new(device: &metal::DeviceRef) -> Self {
        // (Apple7 is the M1: no Mac has an older one of Apple's)
        let can = device.supports_family(MTLGPUFamily::Apple7);
        Self(Arc::new(AtomicUsize::new(if can { usize::MAX } else { 0 })))
    }
    pub(super) fn fits(&self, vertices: usize) -> bool {
        vertices < self.0.load(Relaxed)
    }
    /// A command buffer failed whose largest pass without memory had this many vertices.
    pub(super) fn failed(&self, vertices: usize) {
        if self.0.fetch_min(vertices, Relaxed) > vertices {
            log::warn!("passes of {vertices} path vertices and more get memory for their samples from now on");
        }
    }
}

/// What paths are drawn into with several samples a pixel. Each pass clears it, so all passes of one size share one.
#[derive(Default)]
pub(super) struct SampleTarget {
    size: (u64, u64),
    memoryless: Option<metal::Texture>,
    private: Option<metal::Texture>,
}

impl SampleTarget {
    /// The one to resolve into `into` from.
    pub(super) fn texture(
        &mut self,
        device: &metal::DeviceRef,
        into: &metal::TextureRef,
        samples: u32,
        memoryless: bool,
    ) -> &metal::TextureRef {
        let size = (into.width(), into.height());
        if self.size != size {
            *self = Self { size, ..Self::default() };
        }
        let (kept, storage) = if memoryless {
            (&mut self.memoryless, MTLStorageMode::Memoryless)
        } else {
            (&mut self.private, MTLStorageMode::Private)
        };
        kept.get_or_insert_with(|| {
            let descriptor = metal::TextureDescriptor::new();
            descriptor.set_texture_type(MTLTextureType::D2Multisample);
            descriptor.set_width(size.0);
            descriptor.set_height(size.1);
            descriptor.set_pixel_format(MTLPixelFormat::BGRA8Unorm);
            descriptor.set_sample_count(samples as u64);
            descriptor.set_storage_mode(storage);
            // (nothing else is allowed of one without memory, or needed of the other)
            descriptor.set_usage(MTLTextureUsage::RenderTarget);
            device.new_texture(&descriptor)
        })
    }
}

pub(super) struct MetalTiles {
    pub(super) queue: Arc<TileQueue>,
    pub(super) samples: SampleTarget,
    textures: FxHashMap<RetainedTileId, metal::Texture>,
    library: metal::Library,
    /// The path pipelines for tiles without `msaa`, flat and not. Made when one is asked for.
    plain: Option<[metal::RenderPipelineState; 2]>,
}

impl MetalTiles {
    pub(super) fn new(library: metal::Library) -> Self {
        Self {
            queue: Arc::default(),
            samples: SampleTarget::default(),
            textures: FxHashMap::default(),
            library,
            plain: None,
        }
    }

    pub(super) fn retire(&mut self, retired: Vec<RetainedTileId>) {
        for id in retired {
            self.textures.remove(&id);
        }
    }

    pub(super) fn texture(&self, id: RetainedTileId) -> Option<&metal::TextureRef> {
        self.textures.get(&id).map(|texture| &**texture)
    }

    /// The texture that the tile is to be drawn into.
    pub(super) fn target(&mut self, device: &metal::DeviceRef, id: RetainedTileId, size: Size<DevicePixels>) -> Option<metal::Texture> {
        if let Some(texture) = self.textures.get(&id) {
            return Some(texture.clone());
        }
        let texture = path_texture(device, size)?;
        self.textures.insert(id, texture.clone());
        Some(texture)
    }

    /// The pipelines that draw paths with one sample a pixel, flat and not.
    pub(super) fn plain_paths(&mut self, device: &metal::DeviceRef) -> [metal::RenderPipelineState; 2] {
        let library = &self.library;
        self.plain
            .get_or_insert_with(|| {
                [
                    ("flat_paths_plain", "path_flat_vertex", "path_flat_fragment"),
                    ("paths_rasterization_plain", "path_rasterization_vertex", "path_rasterization_fragment"),
                ]
                .map(|(label, vertex, fragment)| {
                    build_path_rasterization_pipeline_state(device, library, label, vertex, fragment, MTLPixelFormat::BGRA8Unorm, 1)
                })
            })
            .clone()
    }
}
