//! Backplane (PATCH.md): the textures of a window's tiles (`Window::rasterize_tile`), and the pass that draws each.

use super::blade_renderer::{BladePipelines, PathDraw, create_msaa_texture_if_needed, create_path_intermediate_texture};
use crate::{
    RetainedTileId,
    retained_tile::{TileJob, TileQueue},
};
use blade_graphics as gpu;
use collections::FxHashMap;
use std::sync::Arc;

type Target = (gpu::Texture, gpu::TextureView);

#[derive(Default)]
pub(super) struct BladeTiles {
    pub(super) queue: Arc<TileQueue>,
    textures: FxHashMap<RetainedTileId, Target>,
    /// What the tiles are drawn into before their samples are resolved, as large as the last one.
    msaa: Option<(gpu::Extent, Target)>,
    /// The path pipelines for tiles without `msaa`, flat and not. Made when one is asked for.
    plain: Option<[gpu::RenderPipeline; 2]>,
    /// What the frame before may still be drawing from, and the frames until it cannot.
    graveyard: Vec<(Target, u8)>,
}

impl BladeTiles {
    /// Once a frame, before anything is drawn: destroys what the GPU is done with.
    pub(super) fn retire(&mut self, gpu: &gpu::Context, retired: Vec<RetainedTileId>) {
        self.graveyard.retain_mut(|(target, frames)| {
            *frames -= 1;
            if *frames == 0 {
                destroy(gpu, *target);
            }
            *frames > 0
        });
        // (the renderer waits for a frame at the end of the next one's drawing)
        let gone = retired.iter().filter_map(|id| self.textures.remove(id));
        self.graveyard.extend(gone.map(|target| (target, 2)));
    }

    pub(super) fn view(&self, id: RetainedTileId) -> Option<gpu::TextureView> {
        Some(self.textures.get(&id)?.1)
    }

    /// Draws a tile, whose paths are the frame's from `first` on.
    pub(super) fn rasterize(
        &mut self,
        gpu: &gpu::Context,
        encoder: &mut gpu::CommandEncoder,
        pipelines: &BladePipelines,
        draw: &mut PathDraw,
        job: &TileJob,
        first: usize,
    ) {
        let (width, height) = (job.size_px.width.0 as u32, job.size_px.height.0 as u32);
        let size = gpu::Extent { width, height, depth: 1 };
        let (texture, view) = create_path_intermediate_texture(gpu, pipelines.format, width, height);
        encoder.init_texture(texture);
        if let Some(old) = self.textures.insert(job.id, (texture, view)) {
            self.graveyard.push((old, 2));
        }

        let samples = if job.msaa { pipelines.path_sample_count } else { 1 };
        let (drawn_into, finish_op) = if samples > 1 {
            if self.msaa.as_ref().is_none_or(|(had, _)| *had != size) {
                self.graveyard.extend(self.msaa.take().map(|(_, target)| (target, 2)));
                self.msaa = create_msaa_texture_if_needed(gpu, pipelines.format, width, height, samples).map(|target| (size, target));
            }
            let Some((_, (msaa, msaa_view))) = self.msaa else {
                return;
            };
            encoder.init_texture(msaa);
            (msaa_view, gpu::FinishOp::ResolveTo(view))
        } else {
            (view, gpu::FinishOp::Store)
        };
        if samples != pipelines.path_sample_count && self.plain.is_none() {
            self.plain = Some(pipelines.plain_paths(gpu));
        }
        let [flat, rasterization] = match &self.plain {
            Some([flat, rasterization]) if samples != pipelines.path_sample_count => [flat, rasterization],
            _ => [&pipelines.path_flat, &pipelines.path_rasterization],
        };
        let mut pass = encoder.render(
            "rasterize tile",
            gpu::RenderTargetSet {
                colors: &[gpu::RenderTarget {
                    view: drawn_into,
                    init_op: gpu::InitOp::Clear(gpu::TextureColor::TransparentBlack),
                    finish_op,
                }],
                depth_stencil: None,
            },
        );
        draw.paths(gpu, &mut pass, [flat, rasterization], &job.paths, first, [width as f32, height as f32]);
    }

    /// The window's format may be another one now. Nothing is being drawn.
    pub(super) fn format_changed(&mut self, gpu: &gpu::Context) {
        for mut pipeline in self.plain.take().into_iter().flatten() {
            gpu.destroy_render_pipeline(&mut pipeline);
        }
        if let Some((_, target)) = self.msaa.take() {
            destroy(gpu, target);
        }
    }

    pub(super) fn destroy(&mut self, gpu: &gpu::Context) {
        self.format_changed(gpu);
        for target in self.textures.drain().map(|(_, target)| target).chain(self.graveyard.drain(..).map(|(target, _)| target)) {
            destroy(gpu, target);
        }
    }

    #[cfg(test)]
    pub(super) fn held(&self) -> (usize, usize) {
        (self.textures.len(), self.graveyard.len())
    }
}

fn destroy(gpu: &gpu::Context, (texture, view): Target) {
    gpu.destroy_texture_view(view);
    gpu.destroy_texture(texture);
}
