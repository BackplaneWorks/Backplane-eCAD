// Doing `if let` gives you nice scoping with passes/encoders
#![allow(irrefutable_let_patterns)]

#[cfg(target_os = "linux")]
use super::kept_vertices::KeptVertices;
use super::{BladeAtlas, BladeContext, retained_tiles::BladeTiles};
use crate::{
    Background, Bounds, DevicePixels, GpuSpecs, MonochromeSprite, PaintTile, Path, Point, PolychromeSprite,
    PrimitiveBatch, Quad, ScaledPixels, Scene, Shadow, Size, Underline,
};
use blade_graphics as gpu;
use blade_util::{BufferBelt, BufferBeltDescriptor};
use bytemuck::{Pod, Zeroable};
#[cfg(target_os = "macos")]
use media::core_video::CVMetalTextureCache;
use std::sync::Arc;

const MAX_FRAME_TIME_MS: u32 = 10000;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlobalParams {
    viewport_size: [f32; 2],
    premultiplied_alpha: u32,
    pad: u32,
}

//Note: we can't use `Bounds` directly here because
// it doesn't implement Pod + Zeroable
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PodBounds {
    origin: [f32; 2],
    size: [f32; 2],
}

impl From<Bounds<ScaledPixels>> for PodBounds {
    fn from(bounds: Bounds<ScaledPixels>) -> Self {
        Self {
            origin: [bounds.origin.x.0, bounds.origin.y.0],
            size: [bounds.size.width.0, bounds.size.height.0],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SurfaceParams {
    bounds: PodBounds,
    content_mask: PodBounds,
}

#[derive(blade_macros::ShaderData)]
struct ShaderQuadsData {
    globals: GlobalParams,
    b_quads: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderShadowsData {
    globals: GlobalParams,
    b_shadows: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderPathRasterizationData {
    globals: GlobalParams,
    b_path_vertices: gpu::BufferPiece,
    b_path_data: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderPathsData {
    globals: GlobalParams,
    t_sprite: gpu::TextureView,
    s_sprite: gpu::Sampler,
    b_path_sprites: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderUnderlinesData {
    globals: GlobalParams,
    b_underlines: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderMonoSpritesData {
    globals: GlobalParams,
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    t_sprite: gpu::TextureView,
    s_sprite: gpu::Sampler,
    b_mono_sprites: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderPolySpritesData {
    globals: GlobalParams,
    t_sprite: gpu::TextureView,
    s_sprite: gpu::Sampler,
    b_poly_sprites: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderSurfacesData {
    globals: GlobalParams,
    surface_locals: SurfaceParams,
    t_y: gpu::TextureView,
    t_cb_cr: gpu::TextureView,
    s_surface: gpu::Sampler,
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[repr(C)]
struct PathSprite {
    bounds: Bounds<ScaledPixels>,
}

#[derive(blade_macros::ShaderData)]
struct ShaderTileData {
    globals: GlobalParams,
    t_sprite: gpu::TextureView,
    s_sprite: gpu::Sampler,
    b_tile_sprites: gpu::BufferPiece,
}

/// Backplane (PATCH.md): a retained tile where it is painted.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
struct TileSprite {
    bounds: Bounds<ScaledPixels>,
    content_mask: Bounds<ScaledPixels>,
    uv_bounds: Bounds<f32>,
    opacity: f32,
    /// (the shader's struct is a whole number of `vec2`s long)
    pad: u32,
}

impl TileSprite {
    fn new(tile: &PaintTile) -> Self {
        Self {
            bounds: tile.bounds,
            content_mask: tile.content_mask.bounds,
            uv_bounds: tile.uv_bounds,
            opacity: tile.opacity,
            pad: 0,
        }
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
pub(super) struct PathRasterizationVertex {
    xy_position: Point<f32>,
    st_position: Point<f32>,
}

/// Backplane (PATCH.md): what every vertex of a path shares, held once a path and named by the draw's instance.
/// The vertex shader places a vertex at `(rotate(position - pivot) + pivot + offset) * scale` (`PathProjection`).
#[derive(Clone, Debug)]
#[repr(C)]
pub(super) struct PathRasterizationPath {
    color: Background,
    bounds: Bounds<ScaledPixels>,
    offset: [f32; 2],
    scale: [f32; 2],
    /// What each fragment is, for a path drawn by `fs_path_flat`.
    flat_color: [f32; 4],
    /// Cosine and sine.
    rotation: [f32; 2],
    pivot: [f32; 2],
    /// Every fragment is multiplied by it.
    alpha_scale: f32,
    /// (the shader's struct is a whole number of `vec2`s long)
    pad: u32,
}

impl PathRasterizationPath {
    fn new(path: &Path<ScaledPixels>) -> Self {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let (offset, scale, rotation, pivot, alpha_scale) = {
            let place = &path.projection;
            let pair = |p: Point<crate::Pixels>| [p.x.0, p.y.0];
            (pair(place.offset), place.scale, place.rotation, pair(place.pivot), place.alpha_scale)
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let (offset, scale, rotation, pivot, alpha_scale) = ([0.; 2], 1., [1., 0.], [0.; 2], 1.);
        Self {
            color: path.color,
            bounds: path.clipped_bounds(),
            offset,
            scale: [scale; 2],
            flat_color: path.flat_color().unwrap_or_default(),
            rotation,
            pivot,
            alpha_scale,
            pad: 0,
        }
    }
}

pub(super) struct BladePipelines {
    /// What they draw into, and the samples a pixel of the two that draw paths.
    pub(super) format: gpu::TextureFormat,
    pub(super) path_sample_count: u32,
    quads: gpu::RenderPipeline,
    shadows: gpu::RenderPipeline,
    pub(super) path_rasterization: gpu::RenderPipeline,
    /// Backplane (PATCH.md): for paths of one colour (`Path::flat_color`).
    pub(super) path_flat: gpu::RenderPipeline,
    paths: gpu::RenderPipeline,
    underlines: gpu::RenderPipeline,
    mono_sprites: gpu::RenderPipeline,
    poly_sprites: gpu::RenderPipeline,
    surfaces: gpu::RenderPipeline,
    retained_tiles: gpu::RenderPipeline,
}

/// The pipeline that draws paths into a texture of `format`.
fn path_pipeline(
    gpu: &gpu::Context,
    shader: &gpu::Shader,
    format: gpu::TextureFormat,
    sample_count: u32,
    name: &str,
    [vertex, fragment]: [&str; 2],
) -> gpu::RenderPipeline {
    use gpu::ShaderData as _;
    gpu.create_render_pipeline(gpu::RenderPipelineDesc {
        name,
        data_layouts: &[&ShaderPathRasterizationData::layout()],
        vertex: shader.at(vertex),
        vertex_fetches: &[],
        primitive: gpu::PrimitiveState {
            topology: gpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        fragment: Some(shader.at(fragment)),
        // The original implementation was using ADDITIVE blende mode,
        // I don't know why
        // color_targets: &[gpu::ColorTargetState {
        //     format: PATH_TEXTURE_FORMAT,
        //     blend: Some(gpu::BlendState::ADDITIVE),
        //     write_mask: gpu::ColorWrites::default(),
        // }],
        color_targets: &[gpu::ColorTargetState {
            format,
            blend: Some(gpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: gpu::ColorWrites::default(),
        }],
        multisample_state: gpu::MultisampleState {
            sample_count,
            ..Default::default()
        },
    })
}
const PATH_FLAT: [&str; 2] = ["vs_path_flat", "fs_path_flat"];
const PATH_RASTERIZATION: [&str; 2] = ["vs_path_rasterization", "fs_path_rasterization"];

impl BladePipelines {
    /// Backplane (PATCH.md): the flat paths' pipeline and the others', with one sample a pixel.
    pub(super) fn plain_paths(&self, gpu: &gpu::Context) -> [gpu::RenderPipeline; 2] {
        let shader = gpu.create_shader(gpu::ShaderDesc {
            source: include_str!("shaders.wgsl"),
        });
        [("path_flat_plain", PATH_FLAT), ("path_rasterization_plain", PATH_RASTERIZATION)]
            .map(|(name, entries)| path_pipeline(gpu, &shader, self.format, 1, name, entries))
    }

    fn new(gpu: &gpu::Context, surface_info: gpu::SurfaceInfo, path_sample_count: u32) -> Self {
        use gpu::ShaderData as _;

        log::info!(
            "Initializing Blade pipelines for surface {:?}",
            surface_info
        );
        let shader = gpu.create_shader(gpu::ShaderDesc {
            source: include_str!("shaders.wgsl"),
        });
        shader.check_struct_size::<GlobalParams>();
        shader.check_struct_size::<SurfaceParams>();
        shader.check_struct_size::<Quad>();
        shader.check_struct_size::<Shadow>();
        shader.check_struct_size::<PathRasterizationVertex>();
        shader.check_struct_size::<PathRasterizationPath>();
        shader.check_struct_size::<PathSprite>();
        shader.check_struct_size::<TileSprite>();
        shader.check_struct_size::<Underline>();
        shader.check_struct_size::<MonochromeSprite>();
        shader.check_struct_size::<PolychromeSprite>();

        // See https://apoorvaj.io/alpha-compositing-opengl-blending-and-premultiplied-alpha/
        let blend_mode = match surface_info.alpha {
            gpu::AlphaMode::Ignored => gpu::BlendState::ALPHA_BLENDING,
            gpu::AlphaMode::PreMultiplied => gpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            gpu::AlphaMode::PostMultiplied => gpu::BlendState::ALPHA_BLENDING,
        };
        let color_targets = &[gpu::ColorTargetState {
            format: surface_info.format,
            blend: Some(blend_mode),
            write_mask: gpu::ColorWrites::default(),
        }];

        // Compile independent pipelines on the Vulkan driver concurrently.
        // Descriptors borrow the local shader and layouts, so join every
        // worker before leaving this scope. Keep non-Linux backends serial.
        let quads = || {
            gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "quads",
                data_layouts: &[&ShaderQuadsData::layout()],
                vertex: shader.at("vs_quad"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_quad")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            })
        };
        let shadows = || {
            gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "shadows",
                data_layouts: &[&ShaderShadowsData::layout()],
                vertex: shader.at("vs_shadow"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_shadow")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            })
        };
        let (format, samples) = (surface_info.format, path_sample_count);
        let path_rasterization =
            || path_pipeline(gpu, &shader, format, samples, "path_rasterization", PATH_RASTERIZATION);
        let path_flat = || path_pipeline(gpu, &shader, format, samples, "path_flat", PATH_FLAT);
        let paths = || {
            gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "paths",
                data_layouts: &[&ShaderPathsData::layout()],
                vertex: shader.at("vs_path"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_path")),
                color_targets: &[gpu::ColorTargetState {
                    format: surface_info.format,
                    blend: Some(gpu::BlendState {
                        color: gpu::BlendComponent::OVER,
                        alpha: gpu::BlendComponent::ADDITIVE,
                    }),
                    write_mask: gpu::ColorWrites::default(),
                }],
                multisample_state: gpu::MultisampleState::default(),
            })
        };
        let underlines = || {
            gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "underlines",
                data_layouts: &[&ShaderUnderlinesData::layout()],
                vertex: shader.at("vs_underline"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_underline")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            })
        };
        let mono_sprites = || {
            gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "mono-sprites",
                data_layouts: &[&ShaderMonoSpritesData::layout()],
                vertex: shader.at("vs_mono_sprite"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_mono_sprite")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            })
        };
        let poly_sprites = || {
            gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "poly-sprites",
                data_layouts: &[&ShaderPolySpritesData::layout()],
                vertex: shader.at("vs_poly_sprite"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_poly_sprite")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            })
        };
        let surfaces = || {
            gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "surfaces",
                data_layouts: &[&ShaderSurfacesData::layout()],
                vertex: shader.at("vs_surface"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_surface")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            })
        };

        let retained_tiles = || {
            gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "retained_tiles",
                data_layouts: &[&ShaderTileData::layout()],
                vertex: shader.at("vs_tile"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_tile")),
                color_targets: &[gpu::ColorTargetState {
                    format: surface_info.format,
                    blend: Some(gpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: gpu::ColorWrites::default(),
                }],
                multisample_state: gpu::MultisampleState::default(),
            })
        };

        #[cfg(target_os = "linux")]
        if std::thread::available_parallelism().is_ok_and(|n| n.get() >= 4) {
            return std::thread::scope(|scope| {
                let a = scope.spawn(|| (quads(), shadows()));
                let b = scope.spawn(|| (path_rasterization(), path_flat(), paths()));
                let c = scope.spawn(|| (mono_sprites(), poly_sprites(), retained_tiles()));
                let (underlines, surfaces) = (underlines(), surfaces());
                let (quads, shadows) = a.join().unwrap();
                let (path_rasterization, path_flat, paths) = b.join().unwrap();
                let (mono_sprites, poly_sprites, retained_tiles) = c.join().unwrap();
                Self {
                    format,
                    path_sample_count,
                    quads,
                    shadows,
                    path_rasterization,
                    path_flat,
                    paths,
                    underlines,
                    mono_sprites,
                    poly_sprites,
                    surfaces,
                    retained_tiles,
                }
            });
        }
        Self {
            format,
            path_sample_count,
            quads: quads(),
            shadows: shadows(),
            path_rasterization: path_rasterization(),
            path_flat: path_flat(),
            paths: paths(),
            underlines: underlines(),
            mono_sprites: mono_sprites(),
            poly_sprites: poly_sprites(),
            surfaces: surfaces(),
            retained_tiles: retained_tiles(),
        }
    }

    fn destroy(&mut self, gpu: &gpu::Context) {
        gpu.destroy_render_pipeline(&mut self.quads);
        gpu.destroy_render_pipeline(&mut self.shadows);
        gpu.destroy_render_pipeline(&mut self.path_rasterization);
        gpu.destroy_render_pipeline(&mut self.path_flat);
        gpu.destroy_render_pipeline(&mut self.paths);
        gpu.destroy_render_pipeline(&mut self.underlines);
        gpu.destroy_render_pipeline(&mut self.mono_sprites);
        gpu.destroy_render_pipeline(&mut self.poly_sprites);
        gpu.destroy_render_pipeline(&mut self.surfaces);
        gpu.destroy_render_pipeline(&mut self.retained_tiles);
    }
}

pub struct BladeSurfaceConfig {
    pub size: gpu::Extent,
    pub transparent: bool,
}

//Note: we could see some of these fields moved into `BladeContext`
// so that they are shared between windows. E.g. `pipelines`.
// But that is complicated by the fact that pipelines depend on
// the format and alpha mode.
pub struct BladeRenderer {
    gpu: Arc<gpu::Context>,
    surface: gpu::Surface,
    surface_config: gpu::SurfaceConfig,
    command_encoder: gpu::CommandEncoder,
    last_sync_point: Option<gpu::SyncPoint>,
    pipelines: BladePipelines,
    instance_belt: BufferBelt,
    /// Backplane (PATCH.md): the paths' vertices as the shader takes them, kept between frames.
    path_vertices: Vec<PathRasterizationVertex>,
    path_data: Vec<PathRasterizationPath>,
    #[cfg(target_os = "linux")]
    kept_vertices: KeptVertices,
    /// Backplane (PATCH.md): pictures of paths that stay on the GPU (`Window::rasterize_tile`).
    tiles: BladeTiles,
    atlas: Arc<BladeAtlas>,
    atlas_sampler: gpu::Sampler,
    #[cfg(target_os = "macos")]
    core_video_texture_cache: CVMetalTextureCache,
    path_intermediate_texture: gpu::Texture,
    path_intermediate_texture_view: gpu::TextureView,
    path_intermediate_msaa_texture: Option<gpu::Texture>,
    path_intermediate_msaa_texture_view: Option<gpu::TextureView>,
    rendering_parameters: RenderingParameters,
    /// Backplane (PATCH.md): a picture was not presented, not yet asked for by `take_lost_picture`.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    lost_picture: bool,
    /// Backplane (PATCH.md): the swapchain is out of date: it takes no picture until it is made anew.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    out_of_date: bool,
}

/// Backplane (PATCH.md): what draws a run of paths into a pass, for the window and for a tile.
pub(super) struct PathDraw<'a> {
    pub(super) belt: &'a mut BufferBelt,
    pub(super) vertices: &'a mut Vec<PathRasterizationVertex>,
    pub(super) data: &'a mut Vec<PathRasterizationPath>,
    #[cfg(target_os = "linux")]
    pub(super) kept: &'a KeptVertices,
}

impl PathDraw<'_> {
    /// `first`: the place of `paths` among those that `KeptVertices::prepare` was given.
    pub(super) fn paths(
        &mut self,
        gpu: &gpu::Context,
        pass: &mut gpu::RenderCommandEncoder,
        [flat, rasterization]: [&gpu::RenderPipeline; 2],
        paths: &[Path<ScaledPixels>],
        first: usize,
        viewport_size: [f32; 2],
    ) {
        if paths.is_empty() {
            return;
        }
        let globals = GlobalParams {
            viewport_size,
            premultiplied_alpha: 0,
            pad: 0,
        };

        // Backplane (PATCH.md): vertices that the last frame drew too are on the GPU already (`KeptVertices`) and
        // only their path's place is sent. The others go into one buffer that is kept between frames and sized
        // once a batch. Each path is drawn by itself, in order, its index the instance.
        #[cfg(target_os = "linux")]
        let kept = |i: usize| self.kept.place(first + i);
        #[cfg(not(target_os = "linux"))]
        let kept = |_: usize| {
            let _ = first;
            None::<(usize, u32)>
        };
        let count: usize = paths
            .iter()
            .enumerate()
            .filter(|(i, _)| kept(*i).is_none())
            .map(|(_, path)| path.vertices.len())
            .sum();
        let vertices = &mut *self.vertices;
        vertices.clear();
        vertices.reserve(count);
        let data = &mut *self.data;
        data.clear();
        data.reserve(paths.len());
        for (i, path) in paths.iter().enumerate() {
            data.push(PathRasterizationPath::new(path));
            if kept(i).is_none() {
                vertices.extend(path.vertices.iter().map(|v| PathRasterizationVertex {
                    xy_position: v.xy_position.map(|p| p.0),
                    st_position: v.st_position,
                }));
            }
        }
        let fresh = (!vertices.is_empty())
            .then(|| unsafe { self.belt.alloc_typed(vertices, gpu) });
        let b_path_data = unsafe { self.belt.alloc_typed(data, gpu) };
        let mut next = 0;
        let mut i = 0;
        for run in paths.chunk_by(|a, b| a.is_flat() == b.is_flat()) {
            let mut encoder = pass.with(if run[0].is_flat() {
                flat
            } else {
                rasterization
            });
            // (the page bound now; the fresh vertices are no page)
            let mut bound: Option<Option<usize>> = None;
            for path in run {
                let at = i;
                i += 1;
                let count = path.vertices.len() as u32;
                if count == 0 {
                    continue;
                }
                let (page, start) = match kept(at) {
                    Some((page, start)) => (Some(page), start),
                    None => {
                        next += count;
                        (None, next - count)
                    }
                };
                if bound != Some(page) {
                    #[cfg(target_os = "linux")]
                    let buffer = page.map_or(fresh, |page| self.kept.page(page));
                    #[cfg(not(target_os = "linux"))]
                    let buffer = fresh;
                    let Some(b_path_vertices) = buffer else {
                        continue;
                    };
                    encoder.bind(
                        0,
                        &ShaderPathRasterizationData {
                            globals,
                            b_path_vertices,
                            b_path_data,
                        },
                    );
                    bound = Some(page);
                }
                encoder.draw(start, count, at as u32, 1);
            }
        }
        // (a buffer far larger than this batch needed is of a plot no longer on show: it goes back)
        if vertices.capacity() > 4 * count.max(1 << 16) {
            vertices.clear();
            vertices.shrink_to(count);
        }
    }
}

impl BladeRenderer {
    pub fn new<I: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle>(
        context: &BladeContext,
        window: &I,
        config: BladeSurfaceConfig,
    ) -> anyhow::Result<Self> {
        // Opt-in stage durations for the standalone startup benchmark.
        let mut stamp = std::env::var_os("KB_PROFILE_GPU").map(|_| std::time::Instant::now());
        let mut stage = |name: &str| {
            if let Some(start) = stamp.as_mut() {
                let ms = start.elapsed().as_secs_f64() * 1000.0;
                eprintln!(r#"{{"timing":"{name}","ms":{ms:.3}}}"#);
                *start = std::time::Instant::now();
            }
        };
        let surface_config = gpu::SurfaceConfig {
            size: config.size,
            usage: gpu::TextureUsage::TARGET,
            display_sync: gpu::DisplaySync::Recent,
            color_space: gpu::ColorSpace::Srgb,
            allow_exclusive_full_screen: false,
            transparent: config.transparent,
        };
        let surface = context
            .gpu
            .create_surface_configured(window, surface_config)
            .map_err(|err| anyhow::anyhow!("Failed to create surface: {err:?}"))?;

        stage("blade_surface");
        let command_encoder = context.gpu.create_command_encoder(gpu::CommandEncoderDesc {
            name: "main",
            buffer_count: 2,
        });
        let rendering_parameters = RenderingParameters::from_env(context);
        let pipelines = BladePipelines::new(
            &context.gpu,
            surface.info(),
            rendering_parameters.path_sample_count,
        );
        stage("blade_pipelines");
        let instance_belt = BufferBelt::new(BufferBeltDescriptor {
            memory: gpu::Memory::Shared,
            min_chunk_size: 0x1000,
            alignment: 0x40, // Vulkan `minStorageBufferOffsetAlignment` on Intel Xe
        });
        let atlas = Arc::new(BladeAtlas::new(&context.gpu));
        let atlas_sampler = context.gpu.create_sampler(gpu::SamplerDesc {
            name: "path rasterization sampler",
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });

        let (path_intermediate_texture, path_intermediate_texture_view) =
            create_path_intermediate_texture(
                &context.gpu,
                surface.info().format,
                config.size.width,
                config.size.height,
            );
        let (path_intermediate_msaa_texture, path_intermediate_msaa_texture_view) =
            create_msaa_texture_if_needed(
                &context.gpu,
                surface.info().format,
                config.size.width,
                config.size.height,
                rendering_parameters.path_sample_count,
            )
            .unzip();

        #[cfg(target_os = "macos")]
        let core_video_texture_cache = unsafe {
            CVMetalTextureCache::new(
                objc2::rc::Retained::as_ptr(&context.gpu.metal_device()) as *mut _
            )
            .unwrap()
        };

        Ok(Self {
            gpu: Arc::clone(&context.gpu),
            surface,
            surface_config,
            command_encoder,
            last_sync_point: None,
            pipelines,
            instance_belt,
            path_vertices: Vec::new(),
            path_data: Vec::new(),
            #[cfg(target_os = "linux")]
            kept_vertices: KeptVertices::default(),
            tiles: BladeTiles::default(),
            atlas,
            atlas_sampler,
            #[cfg(target_os = "macos")]
            core_video_texture_cache,
            path_intermediate_texture,
            path_intermediate_texture_view,
            path_intermediate_msaa_texture,
            path_intermediate_msaa_texture_view,
            rendering_parameters,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            lost_picture: false,
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            out_of_date: false,
        })
    }

    pub fn wait_for_gpu(&mut self) {
        if let Some(last_sp) = self.last_sync_point.take()
            && !self.gpu.wait_for(&last_sp, MAX_FRAME_TIME_MS)
        {
            log::error!("GPU hung");
            #[cfg(target_os = "linux")]
            if self.gpu.device_information().driver_name == "radv" {
                log::error!(
                    "there's a known bug with amdgpu/radv, try setting ZED_PATH_SAMPLE_COUNT=0 as a workaround"
                );
                log::error!(
                    "if that helps you're running into https://github.com/zed-industries/zed/issues/26143"
                );
            }
            log::error!(
                "your device information is: {:?}",
                self.gpu.device_information()
            );
            while !self.gpu.wait_for(&last_sp, MAX_FRAME_TIME_MS) {}
        }
    }

    pub fn update_drawable_size(&mut self, size: Size<DevicePixels>) {
        self.update_drawable_size_impl(size, false);
    }

    /// Like `update_drawable_size` but skips the check that the size has changed. This is useful in
    /// cases like restoring a window from minimization where the size is the same but the
    /// renderer's swap chain needs to be recreated.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn update_drawable_size_even_if_unchanged(&mut self, size: Size<DevicePixels>) {
        self.update_drawable_size_impl(size, true);
    }

    fn update_drawable_size_impl(&mut self, size: Size<DevicePixels>, always_resize: bool) {
        let gpu_size = gpu::Extent {
            width: size.width.0 as u32,
            height: size.height.0 as u32,
            depth: 1,
        };

        if always_resize || gpu_size != self.surface_config.size {
            self.wait_for_gpu();
            self.surface_config.size = gpu_size;
            self.gpu
                .reconfigure_surface(&mut self.surface, self.surface_config);
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            {
                self.out_of_date = false;
            }
            self.gpu.destroy_texture(self.path_intermediate_texture);
            self.gpu
                .destroy_texture_view(self.path_intermediate_texture_view);
            if let Some(msaa_texture) = self.path_intermediate_msaa_texture {
                self.gpu.destroy_texture(msaa_texture);
            }
            if let Some(msaa_view) = self.path_intermediate_msaa_texture_view {
                self.gpu.destroy_texture_view(msaa_view);
            }
            let (path_intermediate_texture, path_intermediate_texture_view) =
                create_path_intermediate_texture(
                    &self.gpu,
                    self.surface.info().format,
                    gpu_size.width,
                    gpu_size.height,
                );
            self.path_intermediate_texture = path_intermediate_texture;
            self.path_intermediate_texture_view = path_intermediate_texture_view;
            let (path_intermediate_msaa_texture, path_intermediate_msaa_texture_view) =
                create_msaa_texture_if_needed(
                    &self.gpu,
                    self.surface.info().format,
                    gpu_size.width,
                    gpu_size.height,
                    self.rendering_parameters.path_sample_count,
                )
                .unzip();
            self.path_intermediate_msaa_texture = path_intermediate_msaa_texture;
            self.path_intermediate_msaa_texture_view = path_intermediate_msaa_texture_view;
        }
    }

    pub fn update_transparency(&mut self, transparent: bool) {
        if transparent != self.surface_config.transparent {
            self.wait_for_gpu();
            self.surface_config.transparent = transparent;
            self.gpu
                .reconfigure_surface(&mut self.surface, self.surface_config);
            self.pipelines.destroy(&self.gpu);
            self.tiles.format_changed(&self.gpu);
            self.pipelines = BladePipelines::new(
                &self.gpu,
                self.surface.info(),
                self.rendering_parameters.path_sample_count,
            );
        }
    }

    #[cfg_attr(
        any(target_os = "macos", feature = "wayland", target_os = "windows"),
        allow(dead_code)
    )]
    pub fn viewport_size(&self) -> gpu::Extent {
        self.surface_config.size
    }

    pub fn sprite_atlas(&self) -> &Arc<BladeAtlas> {
        &self.atlas
    }

    /// Backplane (PATCH.md): where this renderer takes tiles from.
    pub fn tile_queue(&self) -> Arc<crate::retained_tile::TileQueue> {
        self.tiles.queue.clone()
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn gpu_specs(&self) -> GpuSpecs {
        let info = self.gpu.device_information();

        GpuSpecs {
            is_software_emulated: info.is_software_emulated,
            device_name: info.device_name.clone(),
            driver_name: info.driver_name.clone(),
            driver_info: info.driver_info.clone(),
        }
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn draws_in_software(&self) -> bool {
        self.gpu.device_information().is_software_emulated
    }

    #[cfg(target_os = "macos")]
    pub fn layer(&self) -> metal::MetalLayer {
        unsafe { foreign_types::ForeignType::from_ptr(self.layer_ptr()) }
    }

    #[cfg(target_os = "macos")]
    pub fn layer_ptr(&self) -> *mut metal::CAMetalLayer {
        objc2::rc::Retained::as_ptr(&self.surface.metal_layer()) as *mut _
    }

    #[profiling::function]
    fn draw_paths_to_intermediate(
        &mut self,
        paths: &[Path<ScaledPixels>],
        first: usize,
        width: f32,
        height: f32,
    ) {
        self.command_encoder
            .init_texture(self.path_intermediate_texture);
        if let Some(msaa_texture) = self.path_intermediate_msaa_texture {
            self.command_encoder.init_texture(msaa_texture);
        }

        let target = if let Some(msaa_view) = self.path_intermediate_msaa_texture_view {
            gpu::RenderTarget {
                view: msaa_view,
                init_op: gpu::InitOp::Clear(gpu::TextureColor::TransparentBlack),
                finish_op: gpu::FinishOp::ResolveTo(self.path_intermediate_texture_view),
            }
        } else {
            gpu::RenderTarget {
                view: self.path_intermediate_texture_view,
                init_op: gpu::InitOp::Clear(gpu::TextureColor::TransparentBlack),
                finish_op: gpu::FinishOp::Store,
            }
        };
        if let mut pass = self.command_encoder.render(
            "rasterize paths",
            gpu::RenderTargetSet {
                colors: &[target],
                depth_stencil: None,
            },
        ) {
            let mut draw = PathDraw {
                belt: &mut self.instance_belt,
                vertices: &mut self.path_vertices,
                data: &mut self.path_data,
                #[cfg(target_os = "linux")]
                kept: &self.kept_vertices,
            };
            let pipelines = [&self.pipelines.path_flat, &self.pipelines.path_rasterization];
            draw.paths(&self.gpu, &mut pass, pipelines, paths, first, [width, height]);
        }
    }

    pub fn destroy(&mut self) {
        self.wait_for_gpu();
        self.atlas.destroy();
        self.gpu.destroy_sampler(self.atlas_sampler);
        self.instance_belt.destroy(&self.gpu);
        #[cfg(target_os = "linux")]
        self.kept_vertices.destroy(&self.gpu);
        self.tiles.destroy(&self.gpu);
        self.gpu.destroy_command_encoder(&mut self.command_encoder);
        self.pipelines.destroy(&self.gpu);
        self.gpu.destroy_surface(&mut self.surface);
        self.gpu.destroy_texture(self.path_intermediate_texture);
        self.gpu
            .destroy_texture_view(self.path_intermediate_texture_view);
        if let Some(msaa_texture) = self.path_intermediate_msaa_texture {
            self.gpu.destroy_texture(msaa_texture);
        }
        if let Some(msaa_view) = self.path_intermediate_msaa_texture_view {
            self.gpu.destroy_texture_view(msaa_view);
        }
    }

    /// Backplane (PATCH.md): whether a picture given to `draw` since the last call was not presented.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn take_lost_picture(&mut self) -> bool {
        std::mem::take(&mut self.lost_picture)
    }

    /// Backplane (PATCH.md): whether no picture can be presented before `update_drawable_size_even_if_unchanged`.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn is_out_of_date(&self) -> bool {
        self.out_of_date
    }

    /// Backplane patch (PATCH.md): what a frame does for the atlas, and nothing drawn or presented (a window nobody can see). The textures'
    /// uploads must not wait for the next presented frame: a texture may be gone by then, and their staging memory would grow.
    pub fn draw_unseen(&mut self) {
        self.command_encoder.start();
        self.atlas.before_frame(&mut self.command_encoder);
        // (tiles asked for wait for a frame that is seen)
        self.tiles.retire(&self.gpu, self.tiles.queue.take_retired());
        let sync_point = self.gpu.submit(&mut self.command_encoder);
        self.atlas.after_frame(&sync_point);
        self.wait_for_gpu();
        self.last_sync_point = Some(sync_point);
    }

    pub fn draw(&mut self, scene: &Scene) {
        self.command_encoder.start();
        self.atlas.before_frame(&mut self.command_encoder);
        let (retired, jobs) = self.tiles.queue.take();
        self.tiles.retire(&self.gpu, retired);
        #[cfg(target_os = "linux")]
        self.kept_vertices.prepare(
            &self.gpu,
            &mut self.command_encoder,
            jobs.iter().flat_map(|job| &job.paths).chain(&scene.paths),
            &scene.ahead,
        );
        // the place of the next batch's first path: the tiles' come first, then the scene's
        let mut first = 0;
        for job in &jobs {
            let mut draw = PathDraw {
                belt: &mut self.instance_belt,
                vertices: &mut self.path_vertices,
                data: &mut self.path_data,
                #[cfg(target_os = "linux")]
                kept: &self.kept_vertices,
            };
            self.tiles
                .rasterize(&self.gpu, &mut self.command_encoder, &self.pipelines, &mut draw, job, first);
            first += job.paths.len();
        }

        let frame = {
            profiling::scope!("acquire frame");
            let waited = crate::gpu_timing::begin();
            let frame = self.surface.acquire_frame();
            crate::gpu_timing::ended(
                crate::GpuStep::DrawableWait.of(crate::gpu_timing::is_repeat()),
                waited,
            );
            frame
        };
        self.command_encoder.init_texture(frame.texture());

        let globals = GlobalParams {
            viewport_size: [
                self.surface_config.size.width as f32,
                self.surface_config.size.height as f32,
            ],
            premultiplied_alpha: match self.surface.info().alpha {
                gpu::AlphaMode::Ignored | gpu::AlphaMode::PostMultiplied => 0,
                gpu::AlphaMode::PreMultiplied => 1,
            },
            pad: 0,
        };

        let mut pass = self.command_encoder.render(
            "main",
            gpu::RenderTargetSet {
                colors: &[gpu::RenderTarget {
                    view: frame.texture_view(),
                    init_op: gpu::InitOp::Clear(gpu::TextureColor::TransparentBlack),
                    finish_op: gpu::FinishOp::Store,
                }],
                depth_stencil: None,
            },
        );

        profiling::scope!("render pass");
        for batch in scene.batches() {
            match batch {
                PrimitiveBatch::Quads(quads) => {
                    let instance_buf = unsafe { self.instance_belt.alloc_typed(quads, &self.gpu) };
                    let mut encoder = pass.with(&self.pipelines.quads);
                    encoder.bind(
                        0,
                        &ShaderQuadsData {
                            globals,
                            b_quads: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, quads.len() as u32);
                }
                PrimitiveBatch::Shadows(shadows) => {
                    let instance_buf =
                        unsafe { self.instance_belt.alloc_typed(shadows, &self.gpu) };
                    let mut encoder = pass.with(&self.pipelines.shadows);
                    encoder.bind(
                        0,
                        &ShaderShadowsData {
                            globals,
                            b_shadows: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, shadows.len() as u32);
                }
                PrimitiveBatch::Paths(paths) => {
                    let Some(first_path) = paths.first() else {
                        continue;
                    };
                    drop(pass);
                    self.draw_paths_to_intermediate(
                        paths,
                        first,
                        self.surface_config.size.width as f32,
                        self.surface_config.size.height as f32,
                    );
                    first += paths.len();
                    pass = self.command_encoder.render(
                        "main",
                        gpu::RenderTargetSet {
                            colors: &[gpu::RenderTarget {
                                view: frame.texture_view(),
                                init_op: gpu::InitOp::Load,
                                finish_op: gpu::FinishOp::Store,
                            }],
                            depth_stencil: None,
                        },
                    );
                    let mut encoder = pass.with(&self.pipelines.paths);
                    // When copying paths from the intermediate texture to the drawable,
                    // each pixel must only be copied once, in case of transparent paths.
                    //
                    // A shared clip run can overlap even at a single order.
                    // Resolve its union once to preserve transparent fills.
                    let disjoint = paths.last().unwrap().order == first_path.order;
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    let disjoint = disjoint && !paths.iter().any(|path| path.shared_order);
                    let sprites = if disjoint {
                        paths
                            .iter()
                            .map(|path| PathSprite {
                                bounds: path.clipped_bounds(),
                            })
                            .collect()
                    } else {
                        let mut bounds = first_path.clipped_bounds();
                        for path in paths.iter().skip(1) {
                            bounds = bounds.union(&path.clipped_bounds());
                        }
                        vec![PathSprite { bounds }]
                    };
                    let instance_buf =
                        unsafe { self.instance_belt.alloc_typed(&sprites, &self.gpu) };
                    encoder.bind(
                        0,
                        &ShaderPathsData {
                            globals,
                            t_sprite: self.path_intermediate_texture_view,
                            s_sprite: self.atlas_sampler,
                            b_path_sprites: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, sprites.len() as u32);
                }
                PrimitiveBatch::Underlines(underlines) => {
                    let instance_buf =
                        unsafe { self.instance_belt.alloc_typed(underlines, &self.gpu) };
                    let mut encoder = pass.with(&self.pipelines.underlines);
                    encoder.bind(
                        0,
                        &ShaderUnderlinesData {
                            globals,
                            b_underlines: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, underlines.len() as u32);
                }
                PrimitiveBatch::MonochromeSprites {
                    texture_id,
                    sprites,
                } => {
                    let tex_info = self.atlas.get_texture_info(texture_id);
                    let instance_buf =
                        unsafe { self.instance_belt.alloc_typed(sprites, &self.gpu) };
                    let mut encoder = pass.with(&self.pipelines.mono_sprites);
                    encoder.bind(
                        0,
                        &ShaderMonoSpritesData {
                            globals,
                            gamma_ratios: self.rendering_parameters.gamma_ratios,
                            grayscale_enhanced_contrast: self
                                .rendering_parameters
                                .grayscale_enhanced_contrast,
                            t_sprite: tex_info.raw_view,
                            s_sprite: self.atlas_sampler,
                            b_mono_sprites: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, sprites.len() as u32);
                }
                PrimitiveBatch::PolychromeSprites {
                    texture_id,
                    sprites,
                } => {
                    let tex_info = self.atlas.get_texture_info(texture_id);
                    let instance_buf =
                        unsafe { self.instance_belt.alloc_typed(sprites, &self.gpu) };
                    let mut encoder = pass.with(&self.pipelines.poly_sprites);
                    encoder.bind(
                        0,
                        &ShaderPolySpritesData {
                            globals,
                            t_sprite: tex_info.raw_view,
                            s_sprite: self.atlas_sampler,
                            b_poly_sprites: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, sprites.len() as u32);
                }
                PrimitiveBatch::RetainedTiles(tiles) => {
                    let mut encoder = pass.with(&self.pipelines.retained_tiles);
                    for tile in tiles {
                        let Some(t_sprite) = self.tiles.view(tile.tile.id()) else {
                            continue;
                        };
                        let sprite = [TileSprite::new(tile)];
                        let b_tile_sprites =
                            unsafe { self.instance_belt.alloc_typed(&sprite, &self.gpu) };
                        encoder.bind(
                            0,
                            &ShaderTileData {
                                globals,
                                t_sprite,
                                s_sprite: self.atlas_sampler,
                                b_tile_sprites,
                            },
                        );
                        encoder.draw(0, 4, 0, 1);
                    }
                }
                PrimitiveBatch::Surfaces(surfaces) => {
                    let mut _encoder = pass.with(&self.pipelines.surfaces);

                    for surface in surfaces {
                        #[cfg(not(target_os = "macos"))]
                        {
                            let _ = surface;
                            continue;
                        };

                        #[cfg(target_os = "macos")]
                        {
                            let (t_y, t_cb_cr) = unsafe {
                                use core_foundation::base::TCFType as _;
                                use std::ptr;

                                assert_eq!(
                                        surface.image_buffer.get_pixel_format(),
                                        core_video::pixel_buffer::kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
                                    );

                                let y_texture = self
                                    .core_video_texture_cache
                                    .create_texture_from_image(
                                        surface.image_buffer.as_concrete_TypeRef(),
                                        ptr::null(),
                                        metal::MTLPixelFormat::R8Unorm,
                                        surface.image_buffer.get_width_of_plane(0),
                                        surface.image_buffer.get_height_of_plane(0),
                                        0,
                                    )
                                    .unwrap();
                                let cb_cr_texture = self
                                    .core_video_texture_cache
                                    .create_texture_from_image(
                                        surface.image_buffer.as_concrete_TypeRef(),
                                        ptr::null(),
                                        metal::MTLPixelFormat::RG8Unorm,
                                        surface.image_buffer.get_width_of_plane(1),
                                        surface.image_buffer.get_height_of_plane(1),
                                        1,
                                    )
                                    .unwrap();
                                (
                                    gpu::TextureView::from_metal_texture(
                                        &objc2::rc::Retained::retain(
                                            foreign_types::ForeignTypeRef::as_ptr(
                                                y_texture.as_texture_ref(),
                                            )
                                                as *mut objc2::runtime::ProtocolObject<
                                                    dyn objc2_metal::MTLTexture,
                                                >,
                                        )
                                        .unwrap(),
                                        gpu::TexelAspects::COLOR,
                                    ),
                                    gpu::TextureView::from_metal_texture(
                                        &objc2::rc::Retained::retain(
                                            foreign_types::ForeignTypeRef::as_ptr(
                                                cb_cr_texture.as_texture_ref(),
                                            )
                                                as *mut objc2::runtime::ProtocolObject<
                                                    dyn objc2_metal::MTLTexture,
                                                >,
                                        )
                                        .unwrap(),
                                        gpu::TexelAspects::COLOR,
                                    ),
                                )
                            };

                            _encoder.bind(
                                0,
                                &ShaderSurfacesData {
                                    globals,
                                    surface_locals: SurfaceParams {
                                        bounds: surface.bounds.into(),
                                        content_mask: surface.content_mask.bounds.into(),
                                    },
                                    t_y,
                                    t_cb_cr,
                                    s_surface: self.atlas_sampler,
                                },
                            );

                            _encoder.draw(0, 4, 0, 1);
                        }
                    }
                }
            }
        }
        drop(pass);

        self.command_encoder.present(frame);
        let sync_point = self.gpu.submit(&mut self.command_encoder);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if self.surface.take_out_of_date() | self.command_encoder.take_present_out_of_date() {
            self.lost_picture = true;
            self.out_of_date = true;
        }

        profiling::scope!("finish");
        self.instance_belt.flush(&sync_point);
        self.atlas.after_frame(&sync_point);

        self.wait_for_gpu();
        self.last_sync_point = Some(sync_point);
    }
}

pub(super) fn create_path_intermediate_texture(
    gpu: &gpu::Context,
    format: gpu::TextureFormat,
    width: u32,
    height: u32,
) -> (gpu::Texture, gpu::TextureView) {
    let texture = gpu.create_texture(gpu::TextureDesc {
        name: "path intermediate",
        format,
        size: gpu::Extent {
            width,
            height,
            depth: 1,
        },
        array_layer_count: 1,
        mip_level_count: 1,
        sample_count: 1,
        dimension: gpu::TextureDimension::D2,
        usage: gpu::TextureUsage::COPY | gpu::TextureUsage::RESOURCE | gpu::TextureUsage::TARGET,
        external: None,
    });
    let texture_view = gpu.create_texture_view(
        texture,
        gpu::TextureViewDesc {
            name: "path intermediate view",
            format,
            dimension: gpu::ViewDimension::D2,
            subresources: &Default::default(),
        },
    );
    (texture, texture_view)
}

pub(super) fn create_msaa_texture_if_needed(
    gpu: &gpu::Context,
    format: gpu::TextureFormat,
    width: u32,
    height: u32,
    sample_count: u32,
) -> Option<(gpu::Texture, gpu::TextureView)> {
    if sample_count <= 1 {
        return None;
    }
    let texture_msaa = gpu.create_texture(gpu::TextureDesc {
        name: "path intermediate msaa",
        format,
        size: gpu::Extent {
            width,
            height,
            depth: 1,
        },
        array_layer_count: 1,
        mip_level_count: 1,
        sample_count,
        dimension: gpu::TextureDimension::D2,
        usage: gpu::TextureUsage::TARGET,
        external: None,
    });
    let texture_view_msaa = gpu.create_texture_view(
        texture_msaa,
        gpu::TextureViewDesc {
            name: "path intermediate msaa view",
            format,
            dimension: gpu::ViewDimension::D2,
            subresources: &Default::default(),
        },
    );

    Some((texture_msaa, texture_view_msaa))
}

/// A set of parameters that can be set using a corresponding environment variable.
struct RenderingParameters {
    // Env var: ZED_PATH_SAMPLE_COUNT
    // workaround for https://github.com/zed-industries/zed/issues/26143
    path_sample_count: u32,

    // Env var: ZED_FONTS_GAMMA
    // Allowed range [1.0, 2.2], other values are clipped
    // Default: 1.8
    gamma_ratios: [f32; 4],
    // Env var: ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST
    // Allowed range: [0.0, ..), other values are clipped
    // Default: 1.0
    grayscale_enhanced_contrast: f32,
}

impl RenderingParameters {
    fn from_env(context: &BladeContext) -> Self {
        use std::env;

        let path_sample_count = env::var("ZED_PATH_SAMPLE_COUNT")
            .ok()
            .and_then(|v| v.parse().ok())
            .or_else(|| {
                [4, 2, 1]
                    .into_iter()
                    .find(|&n| (context.gpu.capabilities().sample_count_mask & n) != 0)
            })
            .unwrap_or(1);
        let gamma = env::var("ZED_FONTS_GAMMA")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.8_f32)
            .clamp(1.0, 2.2);
        let gamma_ratios = Self::get_gamma_ratios(gamma);
        let grayscale_enhanced_contrast = env::var("ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.0_f32)
            .max(0.0);

        Self {
            path_sample_count,
            gamma_ratios,
            grayscale_enhanced_contrast,
        }
    }

    // Gamma ratios for brightening/darkening edges for better contrast
    // https://github.com/microsoft/terminal/blob/1283c0f5b99a2961673249fa77c6b986efb5086c/src/renderer/atlas/dwrite.cpp#L50
    fn get_gamma_ratios(gamma: f32) -> [f32; 4] {
        const GAMMA_INCORRECT_TARGET_RATIOS: [[f32; 4]; 13] = [
            [0.0000 / 4.0, 0.0000 / 4.0, 0.0000 / 4.0, 0.0000 / 4.0], // gamma = 1.0
            [0.0166 / 4.0, -0.0807 / 4.0, 0.2227 / 4.0, -0.0751 / 4.0], // gamma = 1.1
            [0.0350 / 4.0, -0.1760 / 4.0, 0.4325 / 4.0, -0.1370 / 4.0], // gamma = 1.2
            [0.0543 / 4.0, -0.2821 / 4.0, 0.6302 / 4.0, -0.1876 / 4.0], // gamma = 1.3
            [0.0739 / 4.0, -0.3963 / 4.0, 0.8167 / 4.0, -0.2287 / 4.0], // gamma = 1.4
            [0.0933 / 4.0, -0.5161 / 4.0, 0.9926 / 4.0, -0.2616 / 4.0], // gamma = 1.5
            [0.1121 / 4.0, -0.6395 / 4.0, 1.1588 / 4.0, -0.2877 / 4.0], // gamma = 1.6
            [0.1300 / 4.0, -0.7649 / 4.0, 1.3159 / 4.0, -0.3080 / 4.0], // gamma = 1.7
            [0.1469 / 4.0, -0.8911 / 4.0, 1.4644 / 4.0, -0.3234 / 4.0], // gamma = 1.8
            [0.1627 / 4.0, -1.0170 / 4.0, 1.6051 / 4.0, -0.3347 / 4.0], // gamma = 1.9
            [0.1773 / 4.0, -1.1420 / 4.0, 1.7385 / 4.0, -0.3426 / 4.0], // gamma = 2.0
            [0.1908 / 4.0, -1.2652 / 4.0, 1.8650 / 4.0, -0.3476 / 4.0], // gamma = 2.1
            [0.2031 / 4.0, -1.3864 / 4.0, 1.9851 / 4.0, -0.3501 / 4.0], // gamma = 2.2
        ];

        const NORM13: f32 = ((0x10000 as f64) / (255.0 * 255.0) * 4.0) as f32;
        const NORM24: f32 = ((0x100 as f64) / (255.0) * 4.0) as f32;

        let index = ((gamma * 10.0).round() as usize).clamp(10, 22) - 10;
        let ratios = GAMMA_INCORRECT_TARGET_RATIOS[index];

        [
            ratios[0] * NORM13,
            ratios[1] * NORM24,
            ratios[2] * NORM13,
            ratios[3] * NORM24,
        ]
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::{Pixels, linear_color_stop, linear_gradient, point, px, rgba};

    const SIDE: u32 = 128;

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    /// The paths drawn by the real shaders into a picture of its own: blue, green, red and alpha of each pixel.
    fn drawn(gpu: &gpu::Context, pipelines: &BladePipelines, paths: &[Path<ScaledPixels>]) -> Vec<u8> {
        let size = gpu::Extent { width: SIDE, height: SIDE, depth: 1 };
        let (texture, view) =
            create_path_intermediate_texture(gpu, gpu::TextureFormat::Bgra8Unorm, SIDE, SIDE);
        let bytes = (SIDE * SIDE * 4) as usize;
        let picture = gpu.create_buffer(gpu::BufferDesc {
            name: "picture",
            size: bytes as u64,
            memory: gpu::Memory::Shared,
        });
        let mut belt = BufferBelt::new(BufferBeltDescriptor {
            memory: gpu::Memory::Shared,
            min_chunk_size: 0x1000,
            alignment: 0x40,
        });
        let mut commands = gpu.create_command_encoder(gpu::CommandEncoderDesc {
            name: "paths",
            buffer_count: 1,
        });
        commands.start();
        commands.init_texture(texture);
        if let mut pass = commands.render(
            "paths",
            gpu::RenderTargetSet {
                colors: &[gpu::RenderTarget {
                    view,
                    init_op: gpu::InitOp::Clear(gpu::TextureColor::TransparentBlack),
                    finish_op: gpu::FinishOp::Store,
                }],
                depth_stencil: None,
            },
        ) {
            for path in paths {
                let vertices: Vec<_> = path
                    .vertices
                    .iter()
                    .map(|v| PathRasterizationVertex {
                        xy_position: v.xy_position.map(|p| p.0),
                        st_position: v.st_position,
                    })
                    .collect();
                let data = [PathRasterizationPath::new(path)];
                let mut encoder = pass.with(if path.is_flat() {
                    &pipelines.path_flat
                } else {
                    &pipelines.path_rasterization
                });
                encoder.bind(
                    0,
                    &ShaderPathRasterizationData {
                        globals: GlobalParams {
                            viewport_size: [SIDE as f32; 2],
                            premultiplied_alpha: 0,
                            pad: 0,
                        },
                        b_path_vertices: unsafe { belt.alloc_typed(&vertices, gpu) },
                        b_path_data: unsafe { belt.alloc_typed(&data, gpu) },
                    },
                );
                encoder.draw(0, vertices.len() as u32, 0, 1);
            }
        }
        if let mut transfer = commands.transfer("read back") {
            transfer.copy_texture_to_buffer(texture.into(), picture.into(), SIDE * 4, size);
        }
        let done = gpu.submit(&mut commands);
        assert!(gpu.wait_for(&done, MAX_FRAME_TIME_MS));
        let pixels = unsafe { std::slice::from_raw_parts(picture.data(), bytes) }.to_vec();
        belt.destroy(gpu);
        gpu.destroy_command_encoder(&mut commands);
        gpu.destroy_buffer(picture);
        gpu.destroy_texture_view(view);
        gpu.destroy_texture(texture);
        pixels
    }

    /// The path with its vertices turned here, which the shader then only moves and scales.
    fn turned_here(path: &Path<Pixels>, [cos, sin]: [f32; 2], pivot: Point<Pixels>) -> Path<Pixels> {
        let mut path = path.clone();
        for v in Arc::make_mut(&mut path.vertices) {
            let d = v.xy_position - pivot;
            v.xy_position = point(d.x * cos - d.y * sin, d.x * sin + d.y * cos) + pivot;
        }
        path
    }

    #[test]
    fn a_path_is_turned_and_faded_on_the_gpu() {
        let Ok(gpu) = (unsafe { gpu::Context::init(gpu::ContextDesc::default()) }) else {
            eprintln!("skipped: no Vulkan device, real or software");
            return;
        };
        eprintln!("drawn on {}", gpu.device_information().device_name);
        let info = gpu::SurfaceInfo {
            format: gpu::TextureFormat::Bgra8Unorm,
            alpha: gpu::AlphaMode::Ignored,
        };
        let mut pipelines = BladePipelines::new(&gpu, info, 1);

        let mut flat = Path::new(at(10., 10.));
        flat.line_to(at(40., 12.));
        flat.line_to(at(33., 27.));
        flat.line_to(at(12., 22.));
        flat.color = rgba(0xff8040c0).into();
        let mut curved = Path::new(at(8., 20.));
        curved.curve_to(at(44., 22.), at(25., 2.));
        curved.color = flat.color;
        // one colour at both ends: a gradient follows the path's box, which is another one once it is turned
        let mut gradient = flat.clone();
        let stop = |at| linear_color_stop(rgba(0x40ff80e0), at);
        gradient.color = linear_gradient(90., stop(0.), stop(1.));

        let (offset, scale, pivot) = (at(4., 6.), 2., at(25., 20.));
        for (name, path) in [("flat", flat), ("curved", curved), ("gradient", gradient)] {
            assert_eq!(path.scale(1.).is_flat(), name == "flat");
            let draw = |mut path: Path<ScaledPixels>, alpha: f32| {
                path.content_mask.bounds = Bounds {
                    origin: Default::default(),
                    size: crate::size(ScaledPixels(SIDE as f32), ScaledPixels(SIDE as f32)),
                };
                path.projection.alpha_scale = alpha;
                drawn(&gpu, &pipelines, &[path])
            };
            let plain = draw(path.scale_moved(offset, scale), 1.);
            assert!(plain.chunks(4).filter(|p| p[3] > 0).count() > 500, "{name} is drawn");
            assert!(draw(path.scale_transformed(offset, scale, [1., 0.], pivot), 1.) == plain, "{name}");

            for degrees in [30f32, 90., 200.] {
                let (sin, cos) = degrees.to_radians().sin_cos();
                let turned = path.scale_transformed(offset, scale, [cos, sin], pivot);
                let on_gpu = draw(turned.clone(), 1.);
                assert!(on_gpu != plain, "{name} turns");
                // the same box, as it is what both are clipped to
                let mut here = turned_here(&path, [cos, sin], pivot).scale_moved(offset, scale);
                here.bounds = turned.bounds;
                let here = draw(here, 1.);
                // (a pixel whose centre is on an edge may go either way)
                let off = on_gpu
                    .chunks(4)
                    .zip(here.chunks(4))
                    .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2))
                    .count();
                assert!(off <= 4, "{name} at {degrees}: {off} pixels are not as they were turned here");

                let faded = draw(turned, 0.25);
                for (full, faded) in on_gpu.iter().zip(&faded) {
                    let wanted = *full as f32 * 0.25;
                    assert!((*faded as f32 - wanted).abs() <= 1., "{name}: {full} faded to {faded}");
                }
            }
        }
        pipelines.destroy(&gpu);
    }

    /// A frame of the renderer's with nothing but `painted`: it draws the tiles that wait, then the picture.
    fn frame(gpu: &gpu::Context, pipelines: &BladePipelines, tiles: &mut BladeTiles, painted: &[PaintTile]) -> Vec<u8> {
        let size = gpu::Extent { width: SIDE, height: SIDE, depth: 1 };
        let (texture, view) = create_path_intermediate_texture(gpu, pipelines.format, SIDE, SIDE);
        let bytes = (SIDE * SIDE * 4) as usize;
        let picture = gpu.create_buffer(gpu::BufferDesc { name: "picture", size: bytes as u64, memory: gpu::Memory::Shared });
        let mut belt = BufferBelt::new(BufferBeltDescriptor { memory: gpu::Memory::Shared, min_chunk_size: 0x1000, alignment: 0x40 });
        let sampler = gpu.create_sampler(gpu::SamplerDesc {
            name: "tiles",
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });
        let mut commands = gpu.create_command_encoder(gpu::CommandEncoderDesc { name: "tiles", buffer_count: 1 });
        commands.start();
        let (retired, jobs) = tiles.queue.take();
        tiles.retire(gpu, retired);
        let mut kept = KeptVertices::default();
        kept.prepare(gpu, &mut commands, jobs.iter().flat_map(|job| &job.paths), &[]);
        let (mut vertices, mut data, mut first) = (Vec::new(), Vec::new(), 0);
        for job in &jobs {
            let mut draw = PathDraw { belt: &mut belt, vertices: &mut vertices, data: &mut data, kept: &kept };
            tiles.rasterize(gpu, &mut commands, pipelines, &mut draw, job, first);
            first += job.paths.len();
        }
        commands.init_texture(texture);
        if let mut pass = commands.render(
            "main",
            gpu::RenderTargetSet {
                colors: &[gpu::RenderTarget {
                    view,
                    init_op: gpu::InitOp::Clear(gpu::TextureColor::TransparentBlack),
                    finish_op: gpu::FinishOp::Store,
                }],
                depth_stencil: None,
            },
        ) {
            let mut encoder = pass.with(&pipelines.retained_tiles);
            for tile in painted {
                encoder.bind(
                    0,
                    &ShaderTileData {
                        globals: GlobalParams { viewport_size: [SIDE as f32; 2], premultiplied_alpha: 0, pad: 0 },
                        t_sprite: tiles.view(tile.tile.id()).expect("the tile was drawn"),
                        s_sprite: sampler,
                        b_tile_sprites: unsafe { belt.alloc_typed(&[TileSprite::new(tile)], gpu) },
                    },
                );
                encoder.draw(0, 4, 0, 1);
            }
        }
        if let mut transfer = commands.transfer("read back") {
            transfer.copy_texture_to_buffer(texture.into(), picture.into(), SIDE * 4, size);
        }
        let done = gpu.submit(&mut commands);
        assert!(gpu.wait_for(&done, MAX_FRAME_TIME_MS));
        let pixels = unsafe { std::slice::from_raw_parts(picture.data(), bytes) }.to_vec();
        belt.destroy(gpu);
        kept.destroy(gpu);
        gpu.destroy_sampler(sampler);
        gpu.destroy_command_encoder(&mut commands);
        gpu.destroy_buffer(picture);
        gpu.destroy_texture_view(view);
        gpu.destroy_texture(texture);
        pixels
    }

    #[test]
    fn a_tile_is_what_its_paths_are_and_goes_when_it_is_dropped() {
        let Ok(gpu) = (unsafe { gpu::Context::init(gpu::ContextDesc::default()) }) else {
            eprintln!("skipped: no Vulkan device, real or software");
            return;
        };
        let info = gpu::SurfaceInfo { format: gpu::TextureFormat::Bgra8Unorm, alpha: gpu::AlphaMode::PreMultiplied };
        let (mut pipelines, mut single) = (BladePipelines::new(&gpu, info, 4), BladePipelines::new(&gpu, info, 1));
        let mut tiles = BladeTiles::default();

        // two that cover each other in part, one of them with a curved edge, both transparent
        let mut flat = Path::new(at(10., 10.));
        flat.line_to(at(40., 12.));
        flat.line_to(at(33., 27.));
        flat.line_to(at(12., 22.));
        let mut curved = Path::new(at(8., 20.));
        curved.curve_to(at(44., 22.), at(25., 2.));
        let colors: [crate::Hsla; 2] = [rgba(0xff8040c0).into(), rgba(0x2040ff80).into()];
        let paths = [(&flat, colors[0]), (&curved, colors[1])];
        let (scale, offset) = (2., at(8., 12.));
        let area = |x: f32, y: f32, w: f32, h: f32| Bounds {
            origin: crate::point(ScaledPixels(x), ScaledPixels(y)),
            size: crate::size(ScaledPixels(w), ScaledPixels(h)),
        };
        let side = SIDE as f32;
        let whole = area(0., 0., side, side);
        let uv = |x: f32, y: f32, w: f32, h: f32| Bounds { origin: crate::point(x, y), size: crate::size(w, h) };
        let px_size = crate::size(DevicePixels(SIDE as i32), DevicePixels(SIDE as i32));
        let paint = |tile: &crate::RetainedTile, bounds, mask, uv_bounds, opacity| PaintTile {
            order: 0,
            bounds,
            content_mask: crate::ContentMask { bounds: mask },
            uv_bounds,
            opacity,
            tile: tile.clone(),
        };
        let direct = drawn(
            &gpu,
            &single,
            &paths.map(|(path, color)| {
                let mut path = path.scale_moved(at(offset.x.0 / scale, offset.y.0 / scale), scale);
                path.content_mask.bounds = whole;
                path.color = color.into();
                path
            }),
        );
        assert!(direct.chunks(4).filter(|p| p[3] > 0).count() > 500);

        let plain = tiles.queue.rasterize(px_size, &paths, scale, offset, false).unwrap();
        let smooth = tiles.queue.rasterize(px_size, &paths, scale, offset, true).unwrap();
        let all = uv(0., 0., 1., 1.);
        // drawn and painted in one frame, by the window's 4 samples and without
        let same = frame(&gpu, &pipelines, &mut tiles, &[paint(&plain, whole, whole, all, 1.)]);
        assert!(same == direct, "pixel for pixel");
        // painted again from the texture alone
        let smoothed = frame(&gpu, &pipelines, &mut tiles, &[paint(&smooth, whole, whole, all, 1.)]);
        let differ = |a: &[u8], b: &[u8]| a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2)).count();
        let edges = differ(&smoothed, &direct);
        assert!((20..800).contains(&edges), "only the edges are smoothed: {edges}");

        let half = frame(&gpu, &pipelines, &mut tiles, &[paint(&plain, whole, whole, all, 0.5)]);
        assert!(half.iter().zip(&direct).all(|(half, full)| (*half as f32 - *full as f32 * 0.5).abs() <= 1.));

        // the right half of it in the left half of the picture, cut at row 50
        let cut = area(0., 0., side, 50.);
        let moved = frame(&gpu, &pipelines, &mut tiles, &[paint(&plain, area(0., 0., side / 2., side), cut, uv(0.5, 0., 0.5, 1.), 1.)]);
        let pixel = |from: &[u8], x: usize, y: usize| { let i = (y * SIDE as usize + x) * 4; from[i..i + 4].to_vec() };
        for (x, y) in (0..SIDE as usize).flat_map(|x| (0..SIDE as usize).map(move |y| (x, y))) {
            let wanted = if x < 64 && y < 50 { pixel(&direct, x + 64, y) } else { vec![0; 4] };
            assert_eq!(pixel(&moved, x, y), wanted, "{x} {y}");
        }

        assert_eq!(tiles.held(), (2, 0));
        drop((plain, smooth));
        frame(&gpu, &pipelines, &mut tiles, &[]);
        assert_eq!(tiles.held(), (0, 2), "the frame before may still be drawing");
        frame(&gpu, &pipelines, &mut tiles, &[]);
        frame(&gpu, &pipelines, &mut tiles, &[]);
        assert_eq!(tiles.held(), (0, 0));
        tiles.destroy(&gpu);
        pipelines.destroy(&gpu);
        single.destroy(&gpu);
    }
}
