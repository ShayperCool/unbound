//! iOS `wgpu` Metal surface & 3D/2D scene renderer attached directly to `CAMetalLayer`.
//!
//! Supports lit/unlit 3D meshes, ASTC/RGBA textures with mipmaps, directional/point/spot lights,
//! 2D alpha-blended sprites, screen-space UI overlays, and live `IUnityGraphicsMetal*` callbacks.
#![cfg(target_os = "ios")]

use crate::gfx::{
    self, DRAW_FLAG_BLEND_ADDITIVE, DRAW_FLAG_BLEND_PREMULTIPLIED, DRAW_FLAG_CLIP_RECT,
    DRAW_FLAG_DOUBLE_SIDED, DRAW_FLAG_TMP_SDF, IosDrawItem, IosLightData, IosVertex,
    PendingMeshUpload, PendingTextureUpload, SHADER_KIND_SPRITE_TRANSPARENT,
    SHADER_KIND_UI_OVERLAY, SubmittedFrame, UTEX_FMT_ASTC_4X4_SRGB, UTEX_FMT_ASTC_4X4_UNORM,
    UTEX_FMT_ASTC_6X6_SRGB, UTEX_FMT_ASTC_6X6_UNORM, UTEX_FMT_ASTC_8X8_SRGB,
    UTEX_FMT_ASTC_8X8_UNORM, UTEX_FMT_RGBA8_SRGB, UTEX_FMT_RGBA8_UNORM,
};
use crate::manifest::IosPackManifest;
use crate::{metal_plugin, plugins};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const INITIAL_DRAW_CAPACITY: usize = 64;

/// Polls a `wgpu` future to completion without pulling in an async runtime crate.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::pin::pin;
    use std::task::{Context as TaskContext, Poll, Wake, Waker};
    use std::thread::{self, Thread};

    struct ThreadWaker(Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = TaskContext::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::park(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameUniforms {
    view_proj: [f32; 16],
    camera_pos: [f32; 4],
    ambient_color: [f32; 4],
    screen_params: [f32; 4],
    lights: [IosLightData; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DrawUniforms {
    model: [f32; 16],
    base_color: [f32; 4],
    emission_metallic: [f32; 4],
    uv_st: [f32; 4],
    params: [f32; 4],
}

fn pod_bytes<T>(value: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((value as *const T).cast::<u8>(), size_of::<T>()) }
}

fn pod_slice_bytes<T>(slice: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), std::mem::size_of_val(slice)) }
}

struct GpuMesh {
    vertex_buffer: wgpu::Buffer,
    vertex_capacity: u64,
    index_buffer: wgpu::Buffer,
    index_capacity: u64,
    index_count: u32,
}

struct GpuTexture {
    _texture: wgpu::Texture,
    _view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

pub struct IosMetalRenderer {
    _instance: wgpu::Instance,
    _adapter: wgpu::Adapter,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    astc_supported: bool,
    fallback_clear_color: wgpu::Color,
    depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    frame_buffer: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    draw_bind_group_layout: wgpu::BindGroupLayout,
    draw_stride: usize,
    draw_capacity: usize,
    draw_buffer: wgpu::Buffer,
    draw_bind_group: wgpu::BindGroup,
    draw_staging: Vec<u8>,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    samplers: [wgpu::Sampler; 4],
    white_texture: GpuTexture,
    opaque_cull_back: wgpu::RenderPipeline,
    opaque_cull_none: wgpu::RenderPipeline,
    transparent_sprite: wgpu::RenderPipeline,
    transparent_pma: wgpu::RenderPipeline,
    transparent_additive: wgpu::RenderPipeline,
    ui_overlay: wgpu::RenderPipeline,
    ui_overlay_pma: wgpu::RenderPipeline,
    ui_overlay_additive: wgpu::RenderPipeline,
    meshes: HashMap<u32, GpuMesh>,
    textures: HashMap<u32, GpuTexture>,
    pending_meshes: Vec<PendingMeshUpload>,
    pending_textures: Vec<PendingTextureUpload>,
    submitted_frame: SubmittedFrame,
    sorted_indices: Vec<usize>,
    frame_index: u64,
    logged_first_draw: bool,
}

// SAFETY: `IosMetalRenderer` is accessed exclusively under the global engine mutex on the iOS main
// thread / `CADisplayLink` callback.
unsafe impl Send for IosMetalRenderer {}

impl IosMetalRenderer {
    /// Creates a Metal `wgpu` surface and 3D/2D scene pipelines from a `CAMetalLayer*` owned by
    /// `UnityAppController`'s view.
    ///
    /// # Safety
    /// `ca_metal_layer` must be a valid `CAMetalLayer*` that outlives the renderer.
    pub unsafe fn new(
        ca_metal_layer: *mut c_void,
        width: u32,
        height: u32,
        manifest: &IosPackManifest,
    ) -> Result<Self> {
        anyhow::ensure!(!ca_metal_layer.is_null(), "CAMetalLayer pointer is null");

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            flags: wgpu::InstanceFlags::empty(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
            backend_options: wgpu::BackendOptions::default(),
        });

        let surface = unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
                    ca_metal_layer,
                ))
                .context("creating iOS Metal wgpu surface from CAMetalLayer")?
        };

        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .context("requesting iOS Metal GPU adapter")?;

        let info = adapter.get_info();
        let adapter_features = adapter.features();
        let astc_supported = adapter_features.contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC);
        let mut required_features = wgpu::Features::empty();
        if astc_supported {
            required_features |= wgpu::Features::TEXTURE_COMPRESSION_ASTC;
        }
        crate::ios_log_info(&format!(
            "Metal adapter '{}' ({:?}, {:?}, astc={astc_supported})",
            info.name, info.backend, info.device_type
        ));

        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("unbound-ios-metal-device"),
            required_features,
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
        }))
        .context("creating iOS Metal wgpu device")?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or_else(|| caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);

        plugins::init_graphics_interface();
        metal_plugin::provide_metal_plugin_interfaces();
        if metal_plugin::attach_device(&device, &queue) {
            crate::ios_log_info(
                "IUnityGraphicsMetal / V1 / V2 attached to live wgpu-hal MTLDevice & MTLCommandQueue",
            );
        }

        let (depth_texture, depth_view) = create_depth_target(&device, config.width, config.height);

        let data_dir = gfx::bundle_data_dir();
        let (wgsl_src, from_pack) = gfx::load_mobile_uber_wgsl(&data_dir);
        crate::ios_log_info(&format!(
            "Loaded mobile Metal shader (from_shader_pack={from_pack}, bytes={})",
            wgsl_src.len()
        ));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("unbound-ios-mobile-uber"),
            source: wgpu::ShaderSource::Wgsl(wgsl_src.into()),
        });

        // Bind group 0: FrameUniforms
        let frame_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("unbound-ios-frame-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size_of::<FrameUniforms>() as u64),
                    },
                    count: None,
                }],
            });
        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("unbound-ios-frame-ubo"),
            size: size_of::<FrameUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("unbound-ios-frame-bg"),
            layout: &frame_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buffer.as_entire_binding(),
            }],
        });

        // Bind group 1: Dynamic DrawUniforms
        let draw_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("unbound-ios-draw-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(size_of::<DrawUniforms>() as u64),
                    },
                    count: None,
                }],
            });
        let min_align = device.limits().min_uniform_buffer_offset_alignment.max(256) as usize;
        let draw_stride = size_of::<DrawUniforms>().next_multiple_of(min_align);
        let draw_capacity = INITIAL_DRAW_CAPACITY;
        let (draw_buffer, draw_bind_group) = create_draw_uniform_buffer(
            &device,
            &draw_bind_group_layout,
            draw_stride,
            draw_capacity,
        );

        // Bind group 2: Albedo texture + sampler
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("unbound-ios-tex-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let samplers = [
            create_sampler(
                &device,
                wgpu::AddressMode::Repeat,
                wgpu::FilterMode::Nearest,
            ),
            create_sampler(&device, wgpu::AddressMode::Repeat, wgpu::FilterMode::Linear),
            create_sampler(
                &device,
                wgpu::AddressMode::ClampToEdge,
                wgpu::FilterMode::Nearest,
            ),
            create_sampler(
                &device,
                wgpu::AddressMode::ClampToEdge,
                wgpu::FilterMode::Linear,
            ),
        ];

        let white_texture = create_rgba_texture(
            &device,
            &queue,
            &texture_bind_group_layout,
            &samplers[1],
            1,
            1,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            &[255, 255, 255, 255],
            "unbound-ios-white",
        );

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("unbound-ios-pipeline-layout"),
            bind_group_layouts: &[
                Some(&frame_bind_group_layout),
                Some(&draw_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let opaque_cull_back = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            config.format,
            Some(wgpu::Face::Back),
            wgpu::BlendState::REPLACE,
            true,
            wgpu::CompareFunction::LessEqual,
            "unbound-ios-opaque-back",
        );
        let opaque_cull_none = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            config.format,
            None,
            wgpu::BlendState::REPLACE,
            true,
            wgpu::CompareFunction::LessEqual,
            "unbound-ios-opaque-none",
        );
        let transparent_sprite = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            config.format,
            None,
            wgpu::BlendState::ALPHA_BLENDING,
            false,
            wgpu::CompareFunction::LessEqual,
            "unbound-ios-transparent-sprite",
        );
        let transparent_pma = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            config.format,
            None,
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            false,
            wgpu::CompareFunction::LessEqual,
            "unbound-ios-transparent-pma",
        );
        let transparent_additive = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            config.format,
            None,
            additive_blend,
            false,
            wgpu::CompareFunction::LessEqual,
            "unbound-ios-transparent-additive",
        );
        let ui_overlay = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            config.format,
            None,
            wgpu::BlendState::ALPHA_BLENDING,
            false,
            wgpu::CompareFunction::Always,
            "unbound-ios-ui-overlay",
        );
        let ui_overlay_pma = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            config.format,
            None,
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            false,
            wgpu::CompareFunction::Always,
            "unbound-ios-ui-overlay-pma",
        );
        let ui_overlay_additive = create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            config.format,
            None,
            additive_blend,
            false,
            wgpu::CompareFunction::Always,
            "unbound-ios-ui-overlay-additive",
        );

        let [r, g, b, a] = manifest.clear_color;
        Ok(Self {
            _instance: instance,
            _adapter: adapter,
            surface,
            device,
            queue,
            config,
            astc_supported,
            fallback_clear_color: wgpu::Color {
                r: f64::from(r),
                g: f64::from(g),
                b: f64::from(b),
                a: f64::from(a),
            },
            depth_texture,
            depth_view,
            frame_buffer,
            frame_bind_group,
            draw_bind_group_layout,
            draw_stride,
            draw_capacity,
            draw_buffer,
            draw_bind_group,
            draw_staging: vec![0u8; draw_stride * draw_capacity],
            texture_bind_group_layout,
            samplers,
            white_texture,
            opaque_cull_back,
            opaque_cull_none,
            transparent_sprite,
            transparent_pma,
            transparent_additive,
            ui_overlay,
            ui_overlay_pma,
            ui_overlay_additive,
            meshes: HashMap::new(),
            textures: HashMap::new(),
            pending_meshes: Vec::new(),
            pending_textures: Vec::new(),
            submitted_frame: SubmittedFrame::default(),
            sorted_indices: Vec::new(),
            frame_index: 0,
            logged_first_draw: false,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        if self.config.width == width && self.config.height == height {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        let (dt, dv) = create_depth_target(&self.device, width, height);
        self.depth_texture = dt;
        self.depth_view = dv;
    }

    fn process_pending_uploads(&mut self) {
        for mesh in self.pending_meshes.drain(..) {
            if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                continue;
            }
            let vbytes = pod_slice_bytes(&mesh.vertices);
            let ibytes = pod_slice_bytes(&mesh.indices);
            let vlen = vbytes.len() as u64;
            let ilen = ibytes.len() as u64;
            if let Some(existing) = self.meshes.get_mut(&mesh.id)
                && existing.vertex_capacity >= vlen
                && existing.index_capacity >= ilen
            {
                self.queue.write_buffer(&existing.vertex_buffer, 0, vbytes);
                self.queue.write_buffer(&existing.index_buffer, 0, ibytes);
                existing.index_count = mesh.indices.len() as u32;
                continue;
            }
            let vcap = vlen.next_power_of_two().max(256);
            let icap = ilen.next_power_of_two().max(128);
            let vertex_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("unbound-ios-vb"),
                size: vcap,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let index_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("unbound-ios-ib"),
                size: icap,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&vertex_buffer, 0, vbytes);
            self.queue.write_buffer(&index_buffer, 0, ibytes);
            self.meshes.insert(
                mesh.id,
                GpuMesh {
                    vertex_buffer,
                    vertex_capacity: vcap,
                    index_buffer,
                    index_capacity: icap,
                    index_count: mesh.indices.len() as u32,
                },
            );
        }

        let pending_textures = std::mem::take(&mut self.pending_textures);
        for tex in pending_textures {
            let Some(gpu_tex) = self.upload_texture(&tex) else {
                continue;
            };
            self.textures.insert(tex.id, gpu_tex);
        }
    }

    fn upload_texture(&self, tex: &PendingTextureUpload) -> Option<GpuTexture> {
        if tex.mips.is_empty() {
            return None;
        }
        let (wgpu_fmt, block_side) = match tex.format {
            UTEX_FMT_RGBA8_SRGB => (wgpu::TextureFormat::Rgba8UnormSrgb, 1u32),
            UTEX_FMT_RGBA8_UNORM => (wgpu::TextureFormat::Rgba8Unorm, 1u32),
            UTEX_FMT_ASTC_4X4_SRGB if self.astc_supported => (
                wgpu::TextureFormat::Astc {
                    block: wgpu::AstcBlock::B4x4,
                    channel: wgpu::AstcChannel::UnormSrgb,
                },
                4u32,
            ),
            UTEX_FMT_ASTC_4X4_UNORM if self.astc_supported => (
                wgpu::TextureFormat::Astc {
                    block: wgpu::AstcBlock::B4x4,
                    channel: wgpu::AstcChannel::Unorm,
                },
                4u32,
            ),
            UTEX_FMT_ASTC_6X6_SRGB if self.astc_supported => (
                wgpu::TextureFormat::Astc {
                    block: wgpu::AstcBlock::B6x6,
                    channel: wgpu::AstcChannel::UnormSrgb,
                },
                6u32,
            ),
            UTEX_FMT_ASTC_6X6_UNORM if self.astc_supported => (
                wgpu::TextureFormat::Astc {
                    block: wgpu::AstcBlock::B6x6,
                    channel: wgpu::AstcChannel::Unorm,
                },
                6u32,
            ),
            UTEX_FMT_ASTC_8X8_SRGB if self.astc_supported => (
                wgpu::TextureFormat::Astc {
                    block: wgpu::AstcBlock::B8x8,
                    channel: wgpu::AstcChannel::UnormSrgb,
                },
                8u32,
            ),
            UTEX_FMT_ASTC_8X8_UNORM if self.astc_supported => (
                wgpu::TextureFormat::Astc {
                    block: wgpu::AstcBlock::B8x8,
                    channel: wgpu::AstcChannel::Unorm,
                },
                8u32,
            ),
            other => {
                crate::ios_log_error(&format!(
                    "skipping texture id={} format={other} (astc_supported={})",
                    tex.id, self.astc_supported
                ));
                return None;
            }
        };

        let base_w = tex.width.max(1);
        let base_h = tex.height.max(1);
        let aligned_w = if block_side > 1 {
            base_w.div_ceil(block_side) * block_side
        } else {
            base_w
        };
        let aligned_h = if block_side > 1 {
            base_h.div_ceil(block_side) * block_side
        } else {
            base_h
        };

        // Determine how many mip levels satisfy wgpu's physical extent validation for block-compressed
        // formats (when non-block-multiple dimensions are padded to `aligned_w` x `aligned_h`, lower
        // mips can occasionally differ by 1 block from `(aligned >> level)`).
        let max_mips = (32 - aligned_w.max(aligned_h).leading_zeros()) as usize;
        let mut valid_mips: usize = 0;
        for (level, (mw, mh, data)) in tex.mips.iter().take(max_mips).enumerate() {
            let (mw, mh) = ((*mw).max(1), (*mh).max(1));
            let expected_w = (aligned_w >> level).max(1);
            let expected_h = (aligned_h >> level).max(1);
            let (copy_w, copy_h, needed_bytes) = if block_side == 1 {
                if mw != expected_w || mh != expected_h {
                    break;
                }
                (mw, mh, (mw * 4 * mh) as usize)
            } else {
                let bx = mw.div_ceil(block_side);
                let by = mh.div_ceil(block_side);
                let cw = bx * block_side;
                let ch = by * block_side;
                let max_w = expected_w.div_ceil(block_side) * block_side;
                let max_h = expected_h.div_ceil(block_side) * block_side;
                if cw != max_w || ch != max_h {
                    break;
                }
                (cw, ch, (bx * 16 * by) as usize)
            };
            if copy_w == 0 || copy_h == 0 || data.len() < needed_bytes {
                break;
            }
            valid_mips += 1;
        }
        if valid_mips == 0 {
            crate::ios_log_error(&format!(
                "skipping texture id={} ({}x{}, fmt={}): no valid mip payload",
                tex.id, tex.width, tex.height, tex.format
            ));
            return None;
        }

        let gpu_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound-ios-tex"),
            size: wgpu::Extent3d {
                width: aligned_w,
                height: aligned_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: valid_mips as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu_fmt,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        for (level, (mw, mh, data)) in tex.mips.iter().take(valid_mips).enumerate() {
            let (mw, mh) = ((*mw).max(1), (*mh).max(1));
            let (bpr, rpi, copy_w, copy_h) = if block_side == 1 {
                (mw * 4, mh, mw, mh)
            } else {
                let bx = mw.div_ceil(block_side);
                let by = mh.div_ceil(block_side);
                (bx * 16, by, bx * block_side, by * block_side)
            };
            let byte_len = (bpr * rpi) as usize;
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &gpu_tex,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &data[..byte_len],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bpr),
                    rows_per_image: Some(rpi),
                },
                wgpu::Extent3d {
                    width: copy_w,
                    height: copy_h,
                    depth_or_array_layers: 1,
                },
            );
        }

        let view = gpu_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler_idx = ((tex.wrap_mode.min(1) * 2) + u32::from(tex.filter_mode > 0)) as usize;
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("unbound-ios-tex-bg"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.samplers[sampler_idx]),
                },
            ],
        });

        Some(GpuTexture {
            _texture: gpu_tex,
            _view: view,
            bind_group,
        })
    }

    fn ensure_draw_capacity(&mut self, needed: usize) {
        if needed <= self.draw_capacity {
            return;
        }
        let new_cap = needed.next_power_of_two().max(INITIAL_DRAW_CAPACITY);
        let (buf, bg) = create_draw_uniform_buffer(
            &self.device,
            &self.draw_bind_group_layout,
            self.draw_stride,
            new_cap,
        );
        self.draw_buffer = buf;
        self.draw_bind_group = bg;
        self.draw_capacity = new_cap;
        self.draw_staging.resize(self.draw_stride * new_cap, 0);
    }

    pub fn render_frame(&mut self) -> Result<()> {
        gfx::drain_for_render(
            &mut self.pending_meshes,
            &mut self.pending_textures,
            &mut self.submitted_frame,
        );
        self.process_pending_uploads();

        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Timeout => {
                return Ok(());
            }
            other => anyhow::bail!("failed to acquire iOS Metal drawable: {other:?}"),
        };

        let clear_color = if self.submitted_frame.has_camera {
            let [r, g, b, a] = self.submitted_frame.camera.clear_color;
            // Convert Unity sRGB camera background color to linear for sRGB Metal surface target.
            wgpu::Color {
                r: srgb_to_linear(f64::from(r)),
                g: srgb_to_linear(f64::from(g)),
                b: srgb_to_linear(f64::from(b)),
                a: f64::from(a),
            }
        } else {
            self.fallback_clear_color
        };

        let draw_count = self.submitted_frame.draws.len();
        self.sorted_indices.clear();
        if draw_count > 0 {
            self.ensure_draw_capacity(draw_count);
            for i in 0..draw_count {
                self.sorted_indices.push(i);
            }
            let draws = &self.submitted_frame.draws;
            self.sorted_indices.sort_by(|&a, &b| {
                let da = &draws[a];
                let db = &draws[b];
                let bucket = |d: &IosDrawItem| -> u8 {
                    match d.shader_kind {
                        SHADER_KIND_UI_OVERLAY => 2,
                        SHADER_KIND_SPRITE_TRANSPARENT => 1,
                        _ => 0,
                    }
                };
                bucket(da)
                    .cmp(&bucket(db))
                    .then_with(|| da.sorting_order.cmp(&db.sorting_order))
            });

            let frame_ubo = FrameUniforms {
                view_proj: self.submitted_frame.camera.view_proj,
                camera_pos: self.submitted_frame.camera.camera_pos,
                ambient_color: self.submitted_frame.ambient_color,
                screen_params: [
                    self.config.width as f32,
                    self.config.height as f32,
                    self.submitted_frame.light_count as f32,
                    (self.frame_index as f32) / 60.0,
                ],
                lights: self.submitted_frame.lights,
            };
            self.queue
                .write_buffer(&self.frame_buffer, 0, pod_bytes(&frame_ubo));

            let draw_size = size_of::<DrawUniforms>();
            for (slot, &idx) in self.sorted_indices.iter().enumerate() {
                let d = &self.submitted_frame.draws[idx];
                let ubo = DrawUniforms {
                    model: d.model,
                    base_color: d.base_color,
                    emission_metallic: d.emission_metallic,
                    uv_st: d.uv_st,
                    params: [
                        d.smoothness,
                        d.shader_kind as f32,
                        d.alpha_cutoff,
                        if (d.flags & DRAW_FLAG_TMP_SDF) != 0 {
                            1.0
                        } else {
                            0.0
                        },
                    ],
                };
                let start = slot * self.draw_stride;
                self.draw_staging[start..start + draw_size].copy_from_slice(pod_bytes(&ubo));
            }
            let total_bytes = self.sorted_indices.len() * self.draw_stride;
            self.queue
                .write_buffer(&self.draw_buffer, 0, &self.draw_staging[..total_bytes]);
        }

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("unbound-ios-frame"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound-ios-main-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });

            if !self.sorted_indices.is_empty() {
                pass.set_bind_group(0, &self.frame_bind_group, &[]);
                let surf_w = self.config.width.max(1);
                let surf_h = self.config.height.max(1);
                let mut scissor_active = false;
                for (slot, &idx) in self.sorted_indices.iter().enumerate() {
                    let d = &self.submitted_frame.draws[idx];
                    let Some(mesh) = self.meshes.get(&d.mesh_id) else {
                        continue;
                    };
                    if (d.flags & DRAW_FLAG_CLIP_RECT) != 0 {
                        let [rx, ry, rw, rh] = d.clip_rect;
                        let x0 = (rx.floor() as i64).clamp(0, surf_w as i64) as u32;
                        let x1 = ((rx + rw).ceil() as i64).clamp(0, surf_w as i64) as u32;
                        // Flip Unity bottom-left Y into Metal top-left scissor coordinates.
                        let top_y = (surf_h as f32 - (ry + rh)).floor() as i64;
                        let bot_y = (surf_h as f32 - ry).ceil() as i64;
                        let y0 = top_y.clamp(0, surf_h as i64) as u32;
                        let y1 = bot_y.clamp(0, surf_h as i64) as u32;
                        if x1 <= x0 || y1 <= y0 {
                            continue;
                        }
                        pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                        scissor_active = true;
                    } else if scissor_active {
                        pass.set_scissor_rect(0, 0, surf_w, surf_h);
                        scissor_active = false;
                    }
                    let pipeline = match d.shader_kind {
                        SHADER_KIND_UI_OVERLAY => {
                            if (d.flags & DRAW_FLAG_BLEND_ADDITIVE) != 0 {
                                &self.ui_overlay_additive
                            } else if (d.flags & DRAW_FLAG_BLEND_PREMULTIPLIED) != 0 {
                                &self.ui_overlay_pma
                            } else {
                                &self.ui_overlay
                            }
                        }
                        SHADER_KIND_SPRITE_TRANSPARENT => {
                            if (d.flags & DRAW_FLAG_BLEND_ADDITIVE) != 0 {
                                &self.transparent_additive
                            } else if (d.flags & DRAW_FLAG_BLEND_PREMULTIPLIED) != 0 {
                                &self.transparent_pma
                            } else {
                                &self.transparent_sprite
                            }
                        }
                        _ if (d.flags & DRAW_FLAG_DOUBLE_SIDED) != 0
                            || model_has_negative_det(&d.model) =>
                        {
                            &self.opaque_cull_none
                        }
                        _ => &self.opaque_cull_back,
                    };
                    let tex_bg = self
                        .textures
                        .get(&d.texture_id)
                        .map(|t| &t.bind_group)
                        .unwrap_or(&self.white_texture.bind_group);
                    let dyn_offset = (slot * self.draw_stride) as u32;

                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(1, &self.draw_bind_group, &[dyn_offset]);
                    pass.set_bind_group(2, tex_bg, &[]);
                    pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                    pass.set_index_buffer(mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                }
            }
        }
        self.queue.submit(std::iter::once(encoder.finish()));

        // Execute queued native rendering plugin callbacks with live Metal handles over the frame.
        metal_plugin::with_frame_scope(&output.texture, || {
            plugins::execute_queued_render_events();
        });

        self.queue.present(output);
        self.frame_index += 1;
        if !self.logged_first_draw && !self.sorted_indices.is_empty() {
            self.logged_first_draw = true;
            crate::ios_log_info(&format!(
                "Rendered 3D/2D Metal scene (frame #{}): draws={} meshes={} textures={} lights={}",
                self.frame_index,
                self.sorted_indices.len(),
                self.meshes.len(),
                self.textures.len(),
                self.submitted_frame.light_count
            ));
        }
        Ok(())
    }
}

impl Drop for IosMetalRenderer {
    fn drop(&mut self) {
        metal_plugin::detach_device();
    }
}

fn srgb_to_linear(c: f64) -> f64 {
    let clamped = c.clamp(0.0, 1.0);
    if clamped <= 0.04045 {
        clamped / 12.92
    } else {
        ((clamped + 0.055) / 1.055).powf(2.4)
    }
}

fn model_has_negative_det(m: &[f32; 16]) -> bool {
    let det = m[0] * (m[5] * m[10] - m[6] * m[9]) - m[4] * (m[1] * m[10] - m[2] * m[9])
        + m[8] * (m[1] * m[6] - m[2] * m[5]);
    det < 0.0
}

fn create_depth_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound-ios-depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_draw_uniform_buffer(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    stride: usize,
    capacity: usize,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound-ios-draw-ubo"),
        size: (stride * capacity) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound-ios-draw-bg"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buffer,
                offset: 0,
                size: wgpu::BufferSize::new(size_of::<DrawUniforms>() as u64),
            }),
        }],
    });
    (buffer, bind_group)
}

fn create_sampler(
    device: &wgpu::Device,
    address: wgpu::AddressMode,
    filter: wgpu::FilterMode,
) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("unbound-ios-sampler"),
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: filter,
        min_filter: filter,
        mipmap_filter: match filter {
            wgpu::FilterMode::Linear => wgpu::MipmapFilterMode::Linear,
            wgpu::FilterMode::Nearest => wgpu::MipmapFilterMode::Nearest,
        },
        ..Default::default()
    })
}

#[allow(clippy::too_many_arguments)]
fn create_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    rgba: &[u8],
    label: &str,
) -> GpuTexture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    GpuTexture {
        _texture: texture,
        _view: view,
        bind_group,
    }
}

#[allow(clippy::too_many_arguments)]
fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    color_format: wgpu::TextureFormat,
    cull_mode: Option<wgpu::Face>,
    blend_state: wgpu::BlendState,
    depth_write: bool,
    depth_compare: wgpu::CompareFunction,
    label: &str,
) -> wgpu::RenderPipeline {
    let blend = Some(blend_state);
    let vertex_attrs = [
        wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: 12,
            shader_location: 1,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: 24,
            shader_location: 2,
            format: wgpu::VertexFormat::Float32x2,
        },
        wgpu::VertexAttribute {
            offset: 32,
            shader_location: 3,
            format: wgpu::VertexFormat::Float32x4,
        },
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<IosVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attrs,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            // Unity's meshes wind clockwise as seen from outside the front face.
            front_face: wgpu::FrontFace::Cw,
            cull_mode,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(depth_compare),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}
