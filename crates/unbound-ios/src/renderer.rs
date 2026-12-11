//! iOS `wgpu` Metal surface & multi-pass 3D/2D/UI/VFX scene renderer attached directly to
//! `CAMetalLayer`.
//!
//! Supports `Depth24PlusStencil8` (Metal `Depth32Float_Stencil8`), dynamic pipeline caching across
//! all Unity blend modes, depth masks (`ColorMask 0`), full 8-bit stencil masking, ASTC/RGBA
//! textures with mipmaps, lit 3D meshes, 2D sprites, Spine PMA, TMP SDF + inline sprites,
//! particles/trails/lines, packed-UV UI effects, and live `IUnityGraphicsMetal*` callbacks.
#![cfg(target_os = "ios")]

use crate::gfx::{
    self, CLEAR_COLOR_AND_DEPTH, CLEAR_DEPTH_ONLY, IosLightData, IosSceneLighting, IosVertex,
    PendingMeshUpload, PendingRenderTargetEnsure, PendingTextureUpload, SubmittedFrame,
    UTEX_FMT_ASTC_4X4_SRGB,
    UTEX_FMT_ASTC_4X4_UNORM, UTEX_FMT_ASTC_6X6_SRGB, UTEX_FMT_ASTC_6X6_UNORM,
    UTEX_FMT_ASTC_8X8_SRGB, UTEX_FMT_ASTC_8X8_UNORM, UTEX_FMT_RGBA8_SRGB, UTEX_FMT_RGBA8_UNORM,
    draw_state,
};
use crate::manifest::IosPackManifest;
use crate::{metal_plugin, plugins};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;

const DEPTH_STENCIL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
const SHADOW_COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SHADOW_DEPTH_FORMAT: wgpu::TextureFormat = DEPTH_STENCIL_FORMAT;
const INITIAL_PASS_CAPACITY: usize = 8;
const INITIAL_DRAW_CAPACITY: usize = 128;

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
struct PassLitUniforms {
    view_proj: [f32; 16],
    screen_info: [f32; 4],
    scene: IosSceneLighting,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DrawUniforms {
    model: [f32; 16],
    base_color: [f32; 4],
    outline_or_emission: [f32; 4],
    uv_st: [f32; 4],
    params: [f32; 4],
    clip_rect: [f32; 4],
    pbr_extra: [f32; 4],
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
    bounds: Option<([f32; 3], [f32; 3])>,
}

struct GpuTexture {
    _texture: wgpu::Texture,
    _view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

struct GpuRenderTarget {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    wrap_mode: u32,
    filter_mode: u32,
    cleared_once: bool,
    _color_texture: wgpu::Texture,
    color_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    _depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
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
    shader: wgpu::ShaderModule,
    lit3d_shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    lit3d_pipeline_layout: wgpu::PipelineLayout,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_map_size: u32,
    _shadow_color_texture: wgpu::Texture,
    shadow_color_view: wgpu::TextureView,
    _shadow_depth_texture: wgpu::Texture,
    shadow_depth_view: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,
    pipelines: HashMap<u64, wgpu::RenderPipeline>,
    frame_bind_group_layout: wgpu::BindGroupLayout,
    frame_stride: usize,
    frame_capacity: usize,
    frame_buffer: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    frame_staging: Vec<u8>,
    lit3d_pass_bind_group_layout: wgpu::BindGroupLayout,
    shadow_pass_bind_group_layout: wgpu::BindGroupLayout,
    pass_lit_stride: usize,
    pass_lit_capacity: usize,
    pass_lit_buffer: wgpu::Buffer,
    lit3d_pass_bind_group: wgpu::BindGroup,
    shadow_pass_bind_group: wgpu::BindGroup,
    pass_lit_staging: Vec<u8>,
    draw_bind_group_layout: wgpu::BindGroupLayout,
    draw_stride: usize,
    draw_capacity: usize,
    draw_buffer: wgpu::Buffer,
    draw_bind_group: wgpu::BindGroup,
    draw_staging: Vec<u8>,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    samplers: [wgpu::Sampler; 4],
    white_texture: GpuTexture,
    flat_normal_texture: GpuTexture,
    meshes: HashMap<u32, GpuMesh>,
    textures: HashMap<u32, GpuTexture>,
    render_targets: HashMap<u32, GpuRenderTarget>,
    pending_meshes: Vec<PendingMeshUpload>,
    pending_textures: Vec<PendingTextureUpload>,
    pending_render_targets: Vec<PendingRenderTargetEnsure>,
    pending_texture_releases: Vec<u32>,
    submitted_frame: SubmittedFrame,
    pass_has_casters: Vec<bool>,
    visible_draw_indices: Vec<usize>,
    visible_pass_ranges: Vec<(usize, usize)>,
    frame_index: u64,
    logged_first_draw: bool,
}

// SAFETY: `IosMetalRenderer` is accessed exclusively under the global engine mutex on the iOS main
// thread / `CADisplayLink` callback.
unsafe impl Send for IosMetalRenderer {}

impl IosMetalRenderer {
    /// Creates a Metal `wgpu` surface and dynamic pipeline-cached renderer from a `CAMetalLayer*`
    /// owned by `UnityAppController`'s view.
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

        let alpha_mode = caps
            .alpha_modes
            .iter()
            .copied()
            .find(|m| *m == wgpu::CompositeAlphaMode::Opaque)
            .unwrap_or_else(|| caps.alpha_modes[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode,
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

        let (depth_texture, depth_view) =
            create_depth_stencil_target(&device, config.width, config.height);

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
        let lit3d_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("unbound-ios-mobile-lit3d"),
            source: wgpu::ShaderSource::Wgsl(gfx::FALLBACK_MOBILE_LIT3D_WGSL.into()),
        });
        let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("unbound-ios-mobile-shadow"),
            source: wgpu::ShaderSource::Wgsl(gfx::FALLBACK_MOBILE_SHADOW_WGSL.into()),
        });

        let min_align = device.limits().min_uniform_buffer_offset_alignment.max(256) as usize;

        // Bind group 0: Per-pass dynamic FrameUniforms
        let frame_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("unbound-ios-frame-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(size_of::<FrameUniforms>() as u64),
                    },
                    count: None,
                }],
            });
        let frame_stride = size_of::<FrameUniforms>().next_multiple_of(min_align);
        let frame_capacity = INITIAL_PASS_CAPACITY;
        let (frame_buffer, frame_bind_group) = create_dynamic_uniform_buffer(
            &device,
            &frame_bind_group_layout,
            size_of::<FrameUniforms>(),
            frame_stride,
            frame_capacity,
            "unbound-ios-frame",
        );

        // Bind group 1: Per-draw dynamic DrawUniforms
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
        let draw_stride = size_of::<DrawUniforms>().next_multiple_of(min_align);
        let draw_capacity = INITIAL_DRAW_CAPACITY;
        let (draw_buffer, draw_bind_group) = create_dynamic_uniform_buffer(
            &device,
            &draw_bind_group_layout,
            size_of::<DrawUniforms>(),
            draw_stride,
            draw_capacity,
            "unbound-ios-draw",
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
            &samplers[3],
            1,
            1,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            &[255, 255, 255, 255],
            "unbound-ios-white",
        );
        let flat_normal_texture = create_rgba_texture(
            &device,
            &queue,
            &texture_bind_group_layout,
            &samplers[3],
            1,
            1,
            wgpu::TextureFormat::Rgba8Unorm,
            &[128, 128, 255, 255],
            "unbound-ios-flat-normal",
        );

        // 2048x2048 directional shadow map (Rgba8Unorm 24-bit depth packing + Depth24PlusStencil8).
        let shadow_map_size = 2048u32
            .min(adapter.limits().max_texture_dimension_2d)
            .max(512);
        let shadow_extent = wgpu::Extent3d {
            width: shadow_map_size,
            height: shadow_map_size,
            depth_or_array_layers: 1,
        };
        let shadow_color_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound-ios-shadow-color"),
            size: shadow_extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_color_view =
            shadow_color_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound-ios-shadow-depth"),
            size: shadow_extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let shadow_depth_view =
            shadow_depth_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_sampler = create_sampler(
            &device,
            wgpu::AddressMode::ClampToEdge,
            wgpu::FilterMode::Nearest,
        );

        // Bind group 0 for Lit3D: dynamic PassLitUniforms + shadow map + shadow sampler.
        let lit3d_pass_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("unbound-ios-lit3d-pass-bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: true,
                            min_binding_size: wgpu::BufferSize::new(
                                size_of::<PassLitUniforms>() as u64
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: false },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                        count: None,
                    },
                ],
            });
        // Bind group 0 for shadow caster pass: dynamic PassLitUniforms only (no shadow_map read conflict).
        let shadow_pass_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("unbound-ios-shadow-pass-bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            size_of::<PassLitUniforms>() as u64,
                        ),
                    },
                    count: None,
                }],
            });
        let pass_lit_stride = size_of::<PassLitUniforms>().next_multiple_of(min_align);
        let pass_lit_capacity = INITIAL_PASS_CAPACITY;
        let (pass_lit_buffer, lit3d_pass_bind_group, shadow_pass_bind_group) = create_pass_lit_ring(
            &device,
            &lit3d_pass_bind_group_layout,
            &shadow_pass_bind_group_layout,
            &shadow_color_view,
            &shadow_sampler,
            pass_lit_stride,
            pass_lit_capacity,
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
        let lit3d_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("unbound-ios-lit3d-pipeline-layout"),
                bind_group_layouts: &[
                    Some(&lit3d_pass_bind_group_layout),
                    Some(&draw_bind_group_layout),
                    Some(&texture_bind_group_layout),
                    Some(&texture_bind_group_layout),
                ],
                immediate_size: 0,
            });
        let shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("unbound-ios-shadow-pipeline-layout"),
                bind_group_layouts: &[
                    Some(&shadow_pass_bind_group_layout),
                    Some(&draw_bind_group_layout),
                    Some(&texture_bind_group_layout),
                ],
                immediate_size: 0,
            });
        let shadow_pipeline =
            create_shadow_pipeline(&device, &shadow_pipeline_layout, &shadow_shader);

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
                r: srgb_to_linear(f64::from(r)),
                g: srgb_to_linear(f64::from(g)),
                b: srgb_to_linear(f64::from(b)),
                a: f64::from(a),
            },
            depth_texture,
            depth_view,
            shader,
            lit3d_shader,
            pipeline_layout,
            lit3d_pipeline_layout,
            shadow_pipeline,
            shadow_map_size,
            _shadow_color_texture: shadow_color_texture,
            shadow_color_view,
            _shadow_depth_texture: shadow_depth_texture,
            shadow_depth_view,
            shadow_sampler,
            pipelines: HashMap::with_capacity(24),
            frame_bind_group_layout,
            frame_stride,
            frame_capacity,
            frame_buffer,
            frame_bind_group,
            frame_staging: vec![0u8; frame_stride * frame_capacity],
            lit3d_pass_bind_group_layout,
            shadow_pass_bind_group_layout,
            pass_lit_stride,
            pass_lit_capacity,
            pass_lit_buffer,
            lit3d_pass_bind_group,
            shadow_pass_bind_group,
            pass_lit_staging: vec![0u8; pass_lit_stride * pass_lit_capacity],
            draw_bind_group_layout,
            draw_stride,
            draw_capacity,
            draw_buffer,
            draw_bind_group,
            draw_staging: vec![0u8; draw_stride * draw_capacity],
            texture_bind_group_layout,
            samplers,
            white_texture,
            flat_normal_texture,
            meshes: HashMap::new(),
            textures: HashMap::new(),
            render_targets: HashMap::new(),
            pending_meshes: Vec::new(),
            pending_textures: Vec::new(),
            pending_render_targets: Vec::new(),
            pending_texture_releases: Vec::new(),
            submitted_frame: SubmittedFrame::default(),
            pass_has_casters: Vec::new(),
            visible_draw_indices: Vec::with_capacity(INITIAL_DRAW_CAPACITY),
            visible_pass_ranges: Vec::with_capacity(INITIAL_PASS_CAPACITY),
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
        let (dt, dv) = create_depth_stencil_target(&self.device, width, height);
        self.depth_texture = dt;
        self.depth_view = dv;
    }

    fn process_pending_uploads(&mut self) {
        for mesh in self.pending_meshes.drain(..) {
            if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                continue;
            }
            let bounds = gfx::compute_mesh_bounds(&mesh.vertices);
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
                existing.bounds = bounds;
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
                    bounds,
                },
            );
        }

        for release_id in self.pending_texture_releases.drain(..) {
            self.textures.remove(&release_id);
            self.render_targets.remove(&release_id);
        }

        let max_dim = self.device.limits().max_texture_dimension_2d.max(64);
        let pending_rts = std::mem::take(&mut self.pending_render_targets);
        for spec in pending_rts {
            self.ensure_render_target(
                spec.id,
                spec.width.clamp(1, max_dim),
                spec.height.clamp(1, max_dim),
                spec.wrap_mode,
                spec.filter_mode,
            );
        }

        let pending_textures = std::mem::take(&mut self.pending_textures);
        for tex in pending_textures {
            let Some(gpu_tex) = self.upload_texture(&tex) else {
                continue;
            };
            self.render_targets.remove(&tex.id);
            self.textures.insert(tex.id, gpu_tex);
        }
    }

    fn ensure_render_target(
        &mut self,
        id: u32,
        width: u32,
        height: u32,
        wrap_mode: u32,
        filter_mode: u32,
    ) {
        let needs_alloc = match self.render_targets.get(&id) {
            Some(rt) => {
                rt.width != width
                    || rt.height != height
                    || rt.format != self.config.format
                    || rt.wrap_mode != wrap_mode
                    || rt.filter_mode != filter_mode
            }
            None => true,
        };
        if !needs_alloc {
            return;
        }
        let sampler_idx = ((wrap_mode.min(1) * 2) + u32::from(filter_mode > 0)) as usize;
        let rt = create_gpu_render_target(
            &self.device,
            &self.texture_bind_group_layout,
            &self.samplers[sampler_idx],
            width,
            height,
            self.config.format,
            wrap_mode,
            filter_mode,
        );
        self.textures.remove(&id);
        self.render_targets.insert(id, rt);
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

    fn ensure_frame_capacity(&mut self, needed: usize) {
        if needed <= self.frame_capacity {
            return;
        }
        let new_cap = needed.next_power_of_two().max(INITIAL_PASS_CAPACITY);
        let (buf, bg) = create_dynamic_uniform_buffer(
            &self.device,
            &self.frame_bind_group_layout,
            size_of::<FrameUniforms>(),
            self.frame_stride,
            new_cap,
            "unbound-ios-frame",
        );
        self.frame_buffer = buf;
        self.frame_bind_group = bg;
        self.frame_capacity = new_cap;
        self.frame_staging.resize(self.frame_stride * new_cap, 0);
    }

    fn ensure_pass_lit_capacity(&mut self, needed: usize) {
        if needed <= self.pass_lit_capacity {
            return;
        }
        let new_cap = needed.next_power_of_two().max(INITIAL_PASS_CAPACITY);
        let (buf, lit_bg, sh_bg) = create_pass_lit_ring(
            &self.device,
            &self.lit3d_pass_bind_group_layout,
            &self.shadow_pass_bind_group_layout,
            &self.shadow_color_view,
            &self.shadow_sampler,
            self.pass_lit_stride,
            new_cap,
        );
        self.pass_lit_buffer = buf;
        self.lit3d_pass_bind_group = lit_bg;
        self.shadow_pass_bind_group = sh_bg;
        self.pass_lit_capacity = new_cap;
        self.pass_lit_staging
            .resize(self.pass_lit_stride * new_cap, 0);
    }

    fn ensure_draw_capacity(&mut self, needed: usize) {
        if needed <= self.draw_capacity {
            return;
        }
        let new_cap = needed.next_power_of_two().max(INITIAL_DRAW_CAPACITY);
        let (buf, bg) = create_dynamic_uniform_buffer(
            &self.device,
            &self.draw_bind_group_layout,
            size_of::<DrawUniforms>(),
            self.draw_stride,
            new_cap,
            "unbound-ios-draw",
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
            &mut self.pending_render_targets,
            &mut self.pending_texture_releases,
            &mut self.submitted_frame,
        );
        self.process_pending_uploads();

        let max_dim = self.device.limits().max_texture_dimension_2d.max(64);
        for pi in 0..self.submitted_frame.passes.len() {
            let (tid, tw, th) = {
                let p = &self.submitted_frame.passes[pi];
                (p.target_texture_id, p.target_width, p.target_height)
            };
            if tid != 0 {
                let (wrap_mode, filter_mode) = self
                    .render_targets
                    .get(&tid)
                    .map(|rt| (rt.wrap_mode, rt.filter_mode))
                    .unwrap_or((1, 1));
                self.ensure_render_target(
                    tid,
                    tw.clamp(1, max_dim),
                    th.clamp(1, max_dim),
                    wrap_mode,
                    filter_mode,
                );
            }
        }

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

        let pass_count = self.submitted_frame.passes.len();
        let total_submitted_draws: usize = self
            .submitted_frame
            .passes
            .iter()
            .map(|p| p.draws.len())
            .sum();

        // Filter missing/empty meshes and out-of-frustum 3D draws in Rust before uniform packing
        // and pipeline/command encoding (reuses scratch Vecs with zero per-frame allocations).
        self.visible_draw_indices.clear();
        self.visible_pass_ranges.clear();
        for pass_cmd in &self.submitted_frame.passes {
            let start = self.visible_draw_indices.len();
            let planes = gfx::frustum_planes_from_view_proj(&pass_cmd.view_proj);
            for (di, d) in pass_cmd.draws.iter().enumerate() {
                let Some(mesh) = self.meshes.get(&d.mesh_id) else {
                    continue;
                };
                if mesh.index_count == 0 {
                    continue;
                }
                let mode = (d.params[0] + 0.5) as i32;
                if mode < 6
                    && let (Some((bmin, bmax)), Some(frustum)) = (mesh.bounds, planes.as_ref())
                    && !gfx::aabb_intersects_frustum(bmin, bmax, &d.model, frustum)
                {
                    continue;
                }
                self.visible_draw_indices.push(di);
            }
            let end = self.visible_draw_indices.len();
            self.visible_pass_ranges.push((start, end));
        }
        let total_draws = self.visible_draw_indices.len();

        if pass_count > 0 {
            self.ensure_frame_capacity(pass_count);
            self.ensure_pass_lit_capacity(pass_count);
            let frame_size = size_of::<FrameUniforms>();
            let pass_lit_size = size_of::<PassLitUniforms>();
            let surface_is_srgb = if self.config.format.is_srgb() {
                1.0f32
            } else {
                0.0f32
            };
            let inv_shadow_size = 1.0f32 / (self.shadow_map_size as f32);
            self.pass_has_casters.clear();
            for (pi, pass_cmd) in self.submitted_frame.passes.iter().enumerate() {
                let is_offscreen = pass_cmd.target_texture_id != 0;
                let (pass_w, pass_h) = if is_offscreen {
                    self.render_targets
                        .get(&pass_cmd.target_texture_id)
                        .map(|rt| (rt.width, rt.height))
                        .unwrap_or((pass_cmd.target_width.max(1), pass_cmd.target_height.max(1)))
                } else {
                    (self.config.width, self.config.height)
                };
                let frame_ubo = FrameUniforms {
                    view_proj: pass_cmd.view_proj,
                    camera_pos: pass_cmd.camera_pos,
                    ambient_color: self.submitted_frame.ambient_color,
                    screen_params: [
                        pass_w as f32,
                        pass_h as f32,
                        self.submitted_frame.light_count as f32,
                        if is_offscreen { 1.0 } else { 0.0 },
                    ],
                    lights: self.submitted_frame.lights,
                };
                let start = pi * self.frame_stride;
                self.frame_staging[start..start + frame_size]
                    .copy_from_slice(pod_bytes(&frame_ubo));

                let (r_start, r_end) = self.visible_pass_ranges[pi];
                let mut scene = pass_cmd.lighting;
                let has_casters = !pass_cmd.is_overlay
                    && scene.shadow_params[3] > 0.5
                    && self.visible_draw_indices[r_start..r_end].iter().any(|&di| {
                        let d = &pass_cmd.draws[di];
                        (d.state_flags & draw_state::CAST_SHADOWS) != 0
                            && self.meshes.contains_key(&d.mesh_id)
                    });
                self.pass_has_casters.push(has_casters);
                if !has_casters {
                    scene.shadow_params[3] = 0.0;
                }
                scene.shadow_params[2] = inv_shadow_size;
                let pass_lit_ubo = PassLitUniforms {
                    view_proj: pass_cmd.view_proj,
                    screen_info: [
                        self.config.width as f32,
                        self.config.height as f32,
                        surface_is_srgb,
                        (self.frame_index as f32) / 60.0,
                    ],
                    scene,
                };
                let lit_start = pi * self.pass_lit_stride;
                self.pass_lit_staging[lit_start..lit_start + pass_lit_size]
                    .copy_from_slice(pod_bytes(&pass_lit_ubo));
            }
            self.queue.write_buffer(
                &self.frame_buffer,
                0,
                &self.frame_staging[..pass_count * self.frame_stride],
            );
            self.queue.write_buffer(
                &self.pass_lit_buffer,
                0,
                &self.pass_lit_staging[..pass_count * self.pass_lit_stride],
            );
        }

        if total_draws > 0 {
            self.ensure_draw_capacity(total_draws);
            let draw_size = size_of::<DrawUniforms>();
            let mut slot = 0usize;
            for (pi, pass_cmd) in self.submitted_frame.passes.iter().enumerate() {
                let (r_start, r_end) = self.visible_pass_ranges[pi];
                let flip_winding = pass_cmd.target_texture_id != 0;
                for &di in &self.visible_draw_indices[r_start..r_end] {
                    let d = &pass_cmd.draws[di];
                    let ubo = DrawUniforms {
                        model: d.model,
                        base_color: d.base_color,
                        outline_or_emission: d.outline_or_emission,
                        uv_st: d.uv_st,
                        params: d.params,
                        clip_rect: d.clip_rect,
                        pbr_extra: d.pbr_extra,
                    };
                    let start = slot * self.draw_stride;
                    self.draw_staging[start..start + draw_size].copy_from_slice(pod_bytes(&ubo));
                    slot += 1;

                    let mut flags = d.state_flags;
                    if (flags & draw_state::DOUBLE_SIDED) == 0
                        && (flip_winding ^ model_has_negative_det(&d.model))
                    {
                        flags ^= draw_state::FRONT_FACE_CCW;
                    }
                    let key = draw_state::pipeline_key(flags);
                    self.pipelines.entry(key).or_insert_with(|| {
                        let is_lit = (key & draw_state::LIT_3D_PIPELINE) != 0;
                        let layout = if is_lit {
                            &self.lit3d_pipeline_layout
                        } else {
                            &self.pipeline_layout
                        };
                        let shader = if is_lit {
                            &self.lit3d_shader
                        } else {
                            &self.shader
                        };
                        create_pipeline_for_state(
                            &self.device,
                            layout,
                            shader,
                            self.config.format,
                            key,
                        )
                    });
                }
            }
            self.queue.write_buffer(
                &self.draw_buffer,
                0,
                &self.draw_staging[..total_draws * self.draw_stride],
            );
        }

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("unbound-ios-frame"),
            });

        if pass_count == 0 {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound-ios-fallback-clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.fallback_clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Store,
                    }),
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
        } else {
            let mut slot = 0usize;
            let mut screen_pass_seen = false;
            for (pi, pass_cmd) in self.submitted_frame.passes.iter().enumerate() {
                let (r_start, r_end) = self.visible_pass_ranges[pi];
                let pass_draw_count = r_end - r_start;
                let is_offscreen = pass_cmd.target_texture_id != 0;
                let force_first_clear = if is_offscreen {
                    if let Some(rt) = self.render_targets.get_mut(&pass_cmd.target_texture_id) {
                        let first = !rt.cleared_once;
                        rt.cleared_once = true;
                        first
                    } else {
                        slot += pass_draw_count;
                        continue;
                    }
                } else {
                    let first = !screen_pass_seen;
                    screen_pass_seen = true;
                    first
                };

                let pass_slot_start = slot;
                let pass_lit_offset = (pi * self.pass_lit_stride) as u32;

                // Directional 2048x2048 shadow caster pass before this 3D camera pass (skipped for
                // 2D/UI/overlay passes or scenes without uploaded shadow casters).
                if self.pass_has_casters.get(pi).copied().unwrap_or(false) {
                    let mut sh_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("unbound-ios-shadow-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &self.shadow_color_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color {
                                    r: 1.0,
                                    g: 1.0,
                                    b: 1.0,
                                    a: 1.0,
                                }),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.shadow_depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        occlusion_query_set: None,
                        timestamp_writes: None,
                        multiview_mask: None,
                    });
                    sh_pass.set_pipeline(&self.shadow_pipeline);
                    sh_pass.set_bind_group(0, &self.shadow_pass_bind_group, &[pass_lit_offset]);
                    for (vi, &di) in self.visible_draw_indices[r_start..r_end].iter().enumerate() {
                        let d = &pass_cmd.draws[di];
                        if (d.state_flags & draw_state::CAST_SHADOWS) == 0 {
                            continue;
                        }
                        let Some(mesh) = self.meshes.get(&d.mesh_id) else {
                            continue;
                        };
                        let tex_bg = self
                            .textures
                            .get(&d.texture_id)
                            .map(|t| &t.bind_group)
                            .unwrap_or(&self.white_texture.bind_group);
                        let dyn_offset = ((pass_slot_start + vi) * self.draw_stride) as u32;
                        sh_pass.set_bind_group(1, &self.draw_bind_group, &[dyn_offset]);
                        sh_pass.set_bind_group(2, tex_bg, &[]);
                        sh_pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                        sh_pass.set_index_buffer(
                            mesh.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        sh_pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                    }
                }

                let clear_color = {
                    let [r, g, b, a] = pass_cmd.clear_color;
                    wgpu::Color {
                        r: srgb_to_linear(f64::from(r)),
                        g: srgb_to_linear(f64::from(g)),
                        b: srgb_to_linear(f64::from(b)),
                        a: if is_offscreen { f64::from(a) } else { 1.0 },
                    }
                };
                let color_load =
                    if pass_cmd.clear_flags == CLEAR_COLOR_AND_DEPTH || force_first_clear {
                        wgpu::LoadOp::Clear(clear_color)
                    } else {
                        wgpu::LoadOp::Load
                    };
                let clear_ds = force_first_clear
                    || pass_cmd.clear_flags == CLEAR_COLOR_AND_DEPTH
                    || pass_cmd.clear_flags == CLEAR_DEPTH_ONLY;
                let depth_load = if clear_ds {
                    wgpu::LoadOp::Clear(1.0)
                } else {
                    wgpu::LoadOp::Load
                };
                let stencil_load = if clear_ds {
                    wgpu::LoadOp::Clear(0)
                } else {
                    wgpu::LoadOp::Load
                };

                let (color_view, depth_view) = if is_offscreen {
                    let rt = &self.render_targets[&pass_cmd.target_texture_id];
                    (&rt.color_view, &rt.depth_view)
                } else {
                    (&view, &self.depth_view)
                };

                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(if is_offscreen {
                        "unbound-ios-rt-pass"
                    } else {
                        "unbound-ios-pass"
                    }),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: color_load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: depth_load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: Some(wgpu::Operations {
                            load: stencil_load,
                            store: wgpu::StoreOp::Store,
                        }),
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: None,
                    multiview_mask: None,
                });

                if pass_draw_count > 0 {
                    let frame_offset = (pi * self.frame_stride) as u32;
                    let mut last_key = u64::MAX;
                    let mut last_is_lit: Option<bool> = None;
                    let mut last_stencil_ref = u32::MAX;
                    let mut last_mesh_id = u32::MAX;
                    let mut last_tex_id = u32::MAX;

                    for &di in &self.visible_draw_indices[r_start..r_end] {
                        let d = &pass_cmd.draws[di];
                        let draw_slot = slot;
                        slot += 1;
                        let Some(mesh) = self.meshes.get(&d.mesh_id) else {
                            continue;
                        };
                        let mut flags = d.state_flags;
                        if (flags & draw_state::DOUBLE_SIDED) == 0
                            && (is_offscreen ^ model_has_negative_det(&d.model))
                        {
                            flags ^= draw_state::FRONT_FACE_CCW;
                        }
                        let key = draw_state::pipeline_key(flags);
                        let is_lit = (key & draw_state::LIT_3D_PIPELINE) != 0;
                        if key != last_key {
                            if let Some(pipeline) = self.pipelines.get(&key) {
                                pass.set_pipeline(pipeline);
                                last_key = key;
                            } else {
                                continue;
                            }
                        }
                        if last_is_lit != Some(is_lit) {
                            if is_lit {
                                pass.set_bind_group(
                                    0,
                                    &self.lit3d_pass_bind_group,
                                    &[pass_lit_offset],
                                );
                            } else {
                                pass.set_bind_group(0, &self.frame_bind_group, &[frame_offset]);
                            }
                            last_is_lit = Some(is_lit);
                            last_tex_id = u32::MAX;
                        }
                        if draw_state::has_stencil(flags) {
                            let sref = draw_state::stencil_ref(flags);
                            if sref != last_stencil_ref {
                                pass.set_stencil_reference(sref);
                                last_stencil_ref = sref;
                            }
                        }
                        // Guard against render-target read+write feedback loops within the same pass.
                        let eff_tex_id = if d.texture_id != 0
                            && (!is_offscreen || d.texture_id != pass_cmd.target_texture_id)
                        {
                            d.texture_id
                        } else {
                            0
                        };
                        if eff_tex_id != last_tex_id {
                            let tex_bg = if eff_tex_id != 0 {
                                self.textures
                                    .get(&eff_tex_id)
                                    .map(|t| &t.bind_group)
                                    .or_else(|| {
                                        self.render_targets
                                            .get(&eff_tex_id)
                                            .map(|rt| &rt.bind_group)
                                    })
                                    .unwrap_or(&self.white_texture.bind_group)
                            } else {
                                &self.white_texture.bind_group
                            };
                            pass.set_bind_group(2, tex_bg, &[]);
                            last_tex_id = eff_tex_id;
                        }
                        if d.mesh_id != last_mesh_id {
                            pass.set_vertex_buffer(0, mesh.vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                mesh.index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            last_mesh_id = d.mesh_id;
                        }
                        let dyn_offset = (draw_slot * self.draw_stride) as u32;
                        pass.set_bind_group(1, &self.draw_bind_group, &[dyn_offset]);
                        if is_lit {
                            let bump_bg = self
                                .textures
                                .get(&d.bump_texture_id)
                                .map(|t| &t.bind_group)
                                .unwrap_or(&self.flat_normal_texture.bind_group);
                            pass.set_bind_group(3, bump_bg, &[]);
                        }
                        pass.draw_indexed(0..mesh.index_count, 0, 0..1);
                    }
                }
            }
            if !screen_pass_seen {
                let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("unbound-ios-fallback-clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(self.fallback_clear_color),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0),
                            store: wgpu::StoreOp::Store,
                        }),
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: None,
                    multiview_mask: None,
                });
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));

        // Execute queued native rendering plugin callbacks with live Metal handles over the frame.
        metal_plugin::with_frame_scope(&output.texture, || {
            plugins::execute_queued_render_events();
        });

        self.queue.present(output);
        self.frame_index += 1;
        if !self.logged_first_draw && total_submitted_draws > 0 {
            self.logged_first_draw = true;
            let mut mode_counts = [0usize; 9];
            let mut mesh_counts: HashMap<u32, usize> = HashMap::new();
            for p in &self.submitted_frame.passes {
                for d in &p.draws {
                    let m = ((d.params[0] + 0.5) as usize).min(8);
                    mode_counts[m] += 1;
                    *mesh_counts.entry(d.mesh_id).or_insert(0) += 1;
                }
            }
            let (top_mesh, top_count) = mesh_counts
                .iter()
                .max_by_key(|(_, c)| *c)
                .map(|(k, v)| (*k, *v))
                .unwrap_or((0, 0));
            crate::ios_log_info(&format!(
                "Rendered multi-pass Metal scene (frame #{}): passes={} submitted={} drawn={} culled={} pipelines={} meshes={} textures={} lights={} top_mesh={}x{} modes={:?}",
                self.frame_index,
                pass_count,
                total_submitted_draws,
                total_draws,
                total_submitted_draws.saturating_sub(total_draws),
                self.pipelines.len(),
                self.meshes.len(),
                self.textures.len(),
                self.submitted_frame.light_count,
                top_mesh,
                top_count,
                mode_counts,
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

fn unity_compare_to_wgpu(code: u64, default: wgpu::CompareFunction) -> wgpu::CompareFunction {
    match code {
        1 => wgpu::CompareFunction::Never,
        2 => wgpu::CompareFunction::Less,
        3 => wgpu::CompareFunction::Equal,
        4 => wgpu::CompareFunction::LessEqual,
        5 => wgpu::CompareFunction::Greater,
        6 => wgpu::CompareFunction::NotEqual,
        7 => wgpu::CompareFunction::GreaterEqual,
        8 => wgpu::CompareFunction::Always,
        _ => default,
    }
}

fn unity_stencil_op_to_wgpu(code: u64) -> wgpu::StencilOperation {
    match code {
        1 => wgpu::StencilOperation::Zero,
        2 => wgpu::StencilOperation::Replace,
        3 => wgpu::StencilOperation::IncrementClamp,
        4 => wgpu::StencilOperation::DecrementClamp,
        5 => wgpu::StencilOperation::Invert,
        6 => wgpu::StencilOperation::IncrementWrap,
        7 => wgpu::StencilOperation::DecrementWrap,
        _ => wgpu::StencilOperation::Keep,
    }
}

fn blend_state_from_mode(mode: u64) -> Option<wgpu::BlendState> {
    match mode {
        draw_state::BLEND_OPAQUE => None,
        draw_state::BLEND_PREMUL => Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        draw_state::BLEND_ADDITIVE => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        }),
        draw_state::BLEND_PREMUL_ADDITIVE => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        }),
        draw_state::BLEND_MULTIPLY => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        }),
        draw_state::BLEND_SCREEN => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::OneMinusDst,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        }),
        _ => Some(wgpu::BlendState::ALPHA_BLENDING),
    }
}

fn create_pipeline_for_state(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    color_format: wgpu::TextureFormat,
    key: u64,
) -> wgpu::RenderPipeline {
    let blend_mode = key & draw_state::BLEND_MASK;
    let depth_write = (key & draw_state::DEPTH_WRITE) != 0;
    let depth_compare = unity_compare_to_wgpu(
        (key >> draw_state::DEPTH_COMP_SHIFT) & 0xF,
        wgpu::CompareFunction::LessEqual,
    );
    let color_write_off = (key & draw_state::COLOR_WRITE_OFF) != 0;
    let double_sided = (key & draw_state::DOUBLE_SIDED) != 0;
    let front_face = if (key & draw_state::FRONT_FACE_CCW) != 0 {
        wgpu::FrontFace::Ccw
    } else {
        wgpu::FrontFace::Cw
    };
    let cull_mode = if double_sided {
        None
    } else {
        Some(wgpu::Face::Back)
    };
    let stencil_comp = unity_compare_to_wgpu(
        (key >> draw_state::STENCIL_COMP_SHIFT) & 0xF,
        wgpu::CompareFunction::Always,
    );
    let stencil_pass_op = unity_stencil_op_to_wgpu((key >> draw_state::STENCIL_OP_SHIFT) & 0xF);
    let (read_mask, write_mask) = if (key & draw_state::HAS_STENCIL_MASKS) != 0 {
        (
            ((key >> draw_state::STENCIL_READ_SHIFT) & 0xFF) as u32,
            ((key >> draw_state::STENCIL_WRITE_SHIFT) & 0xFF) as u32,
        )
    } else {
        (0xFF, 0xFF)
    };
    let stencil_face = wgpu::StencilFaceState {
        compare: stencil_comp,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op: stencil_pass_op,
    };
    let stencil = if draw_state::has_stencil(key) {
        wgpu::StencilState {
            front: stencil_face,
            back: stencil_face,
            read_mask,
            write_mask,
        }
    } else {
        wgpu::StencilState::default()
    };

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
    let is_lit = (key & draw_state::LIT_3D_PIPELINE) != 0;
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(if is_lit {
            "unbound-ios-lit3d-pipeline"
        } else {
            "unbound-ios-cached-pipeline"
        }),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(if is_lit { "vs_lit3d" } else { "vs_main" }),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<IosVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attrs,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(if is_lit { "fs_lit3d" } else { "fs_main" }),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: blend_state_from_mode(blend_mode),
                write_mask: if color_write_off {
                    wgpu::ColorWrites::empty()
                } else {
                    wgpu::ColorWrites::ALL
                },
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            // Unity's meshes wind clockwise as seen from outside the front face; mirrored
            // transforms (negative determinant) flip front-face winding to counter-clockwise.
            front_face,
            cull_mode,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_STENCIL_FORMAT,
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(depth_compare),
            stencil,
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn create_shadow_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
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
        label: Some("unbound-ios-shadow-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_shadow"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<IosVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attrs,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_shadow"),
            targets: &[Some(wgpu::ColorTargetState {
                format: SHADOW_COLOR_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Cw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: SHADOW_DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 2.0,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn create_pass_lit_ring(
    device: &wgpu::Device,
    lit3d_layout: &wgpu::BindGroupLayout,
    shadow_layout: &wgpu::BindGroupLayout,
    shadow_view: &wgpu::TextureView,
    shadow_sampler: &wgpu::Sampler,
    stride: usize,
    capacity: usize,
) -> (wgpu::Buffer, wgpu::BindGroup, wgpu::BindGroup) {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound-ios-pass-lit"),
        size: (stride * capacity.max(1)) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let binding = wgpu::BufferBinding {
        buffer: &buffer,
        offset: 0,
        size: wgpu::BufferSize::new(size_of::<PassLitUniforms>() as u64),
    };
    let lit_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound-ios-lit3d-pass-bg"),
        layout: lit3d_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(binding.clone()),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(shadow_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(shadow_sampler),
            },
        ],
    });
    let shadow_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound-ios-shadow-pass-bg"),
        layout: shadow_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(binding),
        }],
    });
    (buffer, lit_bg, shadow_bg)
}

fn create_depth_stencil_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound-ios-depth-stencil"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_STENCIL_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

#[allow(clippy::too_many_arguments)]
fn create_gpu_render_target(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    wrap_mode: u32,
    filter_mode: u32,
) -> GpuRenderTarget {
    let extent = wgpu::Extent3d {
        width: width.max(1),
        height: height.max(1),
        depth_or_array_layers: 1,
    };
    let color_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound-ios-rt-color"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let color_view = color_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound-ios-rt-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&color_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    let (depth_texture, depth_view) =
        create_depth_stencil_target(device, extent.width, extent.height);
    GpuRenderTarget {
        width: extent.width,
        height: extent.height,
        format,
        wrap_mode,
        filter_mode,
        cleared_once: false,
        _color_texture: color_texture,
        color_view,
        bind_group,
        _depth_texture: depth_texture,
        depth_view,
    }
}

fn create_dynamic_uniform_buffer(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    element_size: usize,
    stride: usize,
    capacity: usize,
    label: &str,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (stride * capacity) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buffer,
                offset: 0,
                size: wgpu::BufferSize::new(element_size as u64),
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
