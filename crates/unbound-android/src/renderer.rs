//! Android `wgpu` surface, device, and 3D scene renderer supporting Vulkan (preferred) and
//! OpenGL ES 3 fallback.
#![cfg(target_os = "android")]

use crate::asset_pack::AndroidPackManifest;
use crate::managed_host::{MeshDraw, MeshUpload, scene_state};
use crate::plugins;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::sync::Arc;
use unbound_plugin_api::{RENDERER_OPENGLES30, RENDERER_VULKAN};
use winit::window::Window;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;
/// Alignment for dynamic uniform buffer slices (guaranteed valid for all Vulkan & GLES3 devices).
const UNIFORM_STRIDE: usize = 256;

const SHADER_WGSL: &str = r#"
struct DrawUniforms {
    mvp: mat4x4<f32>,
    model: mat4x4<f32>,
    color: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: DrawUniforms;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
};

@vertex
fn vs_main(v: VsIn) -> VsOut {
    var out: VsOut;
    out.clip_pos = u.mvp * vec4<f32>(v.pos, 1.0);
    out.world_normal = (u.model * vec4<f32>(v.normal, 0.0)).xyz;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let n = normalize(in.world_normal);
    let light_dir = normalize(vec3<f32>(0.45, 0.80, 0.55));
    let ndotl = max(dot(n, light_dir), 0.0);
    let fill = max(dot(n, vec3<f32>(-0.4, -0.3, -0.6)), 0.0) * 0.20;
    let lit = u.color.rgb * (0.28 + 0.72 * ndotl + fill);
    return vec4<f32>(lit, u.color.a);
}
"#;

/// Runs a `wgpu` future to completion on the current thread without pulling in an async runtime.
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

struct GpuMesh {
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_count: u32,
}

pub struct AndroidRenderer {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    surface: Option<wgpu::Surface<'static>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    clear_color: wgpu::Color,
    backend: wgpu::Backend,
    depth_view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    uniform_layout: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    uniform_capacity: usize,
    uniform_staging: Vec<u8>,
    gpu_meshes: HashMap<u64, GpuMesh>,
    frame_uploads: Vec<MeshUpload>,
    frame_draws: Vec<MeshDraw>,
}

impl AndroidRenderer {
    pub fn new(window: Arc<Window>, manifest: &AndroidPackManifest) -> Result<Self> {
        // On Android, an ANativeWindow can only be bound to one graphics API (Vulkan OR EGL)
        // at a time. Creating a multi-backend wgpu::Instance would attach both VkSurfaceKHR and
        // EGLSurface to the same ANativeWindow, causing the second backend's surface to fail with
        // Invalid surface. Probe each preferred backend with its own dedicated Instance instead.
        let ordered = preferred_backend_order(&manifest.graphics_apis);
        let mut last_err = None;
        for backend in ordered {
            match Self::try_init_backend(window.clone(), manifest, backend) {
                Ok(renderer) => return Ok(renderer),
                Err(err) => {
                    crate::android_log_warn(&format!(
                        "Unbound: Android backend {backend:?} unavailable: {err:#}"
                    ));
                    last_err = Some(err);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no Android GPU backend succeeded")))
    }

    fn try_init_backend(
        window: Arc<Window>,
        manifest: &AndroidPackManifest,
        backend_flag: wgpu::Backends,
    ) -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: backend_flag,
            flags: wgpu::InstanceFlags::empty(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
            backend_options: wgpu::BackendOptions::default(),
        });

        let surface = instance
            .create_surface(window.clone())
            .context("creating Android wgpu surface")?;

        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .context("requesting Android GPU adapter")?;

        let caps = surface.get_capabilities(&adapter);
        if caps.formats.is_empty() || caps.alpha_modes.is_empty() {
            anyhow::bail!("surface reported no supported formats/alpha modes");
        }

        let info = adapter.get_info();
        crate::android_log_info(&format!(
            "Unbound: GPU adapter '{}' ({:?}, {:?})",
            info.name, info.backend, info.device_type
        ));

        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("unbound-android-device"),
            required_features: wgpu::Features::empty(),
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
        }))
        .context("creating Android wgpu device")?;

        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or_else(|| caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);

        let depth_view = create_depth_view(&device, width, height);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("unbound-android-lit-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_WGSL.into()),
        });

        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("unbound-android-uniform-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(144),
                },
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("unbound-android-pipeline-layout"),
            bind_group_layouts: &[Some(&uniform_layout)],
            immediate_size: 0,
        });

        let vertex_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("unbound-android-3d-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 24,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex_attrs,
                })],
            },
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
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let initial_cap = 32usize;
        let (uniform_buf, uniform_bind_group) =
            create_uniform_ring(&device, &uniform_layout, initial_cap);

        let renderer_id = match info.backend {
            wgpu::Backend::Vulkan => RENDERER_VULKAN,
            _ => RENDERER_OPENGLES30,
        };
        plugins::init_graphics_interface(renderer_id);

        if info.backend == wgpu::Backend::Vulkan {
            expose_vulkan_handles(&device, &queue);
        }

        let [r, g, b, a] = manifest.clear_color;
        Ok(Self {
            instance,
            adapter,
            surface: Some(surface),
            device,
            queue,
            config,
            clear_color: wgpu::Color {
                r: f64::from(r),
                g: f64::from(g),
                b: f64::from(b),
                a: f64::from(a),
            },
            backend: info.backend,
            depth_view,
            pipeline,
            uniform_layout,
            uniform_buf,
            uniform_bind_group,
            uniform_capacity: initial_cap,
            uniform_staging: vec![0u8; initial_cap * UNIFORM_STRIDE],
            gpu_meshes: HashMap::new(),
            frame_uploads: Vec::new(),
            frame_draws: Vec::new(),
        })
    }

    /// Drops the active `ANativeWindow`-backed `wgpu::Surface` on `onPause` / surface loss
    /// while preserving `wgpu::Device`, `Queue`, and native plugin `VkDevice` handles.
    pub fn suspend_surface(&mut self) {
        if self.surface.is_some() {
            plugins::notify_before_reset();
            self.surface = None;
        }
    }

    /// Recreates the `wgpu::Surface` after `onResume` (e.g. returning from a full-screen ad or
    /// billing Activity) on the existing `wgpu::Instance` and `Device`.
    pub fn recreate_surface(&mut self, window: Arc<Window>) -> Result<()> {
        let surface = self
            .instance
            .create_surface(window.clone())
            .context("recreating Android wgpu surface after resume")?;
        let size = window.inner_size();
        self.config.width = size.width.max(1);
        self.config.height = size.height.max(1);
        let caps = surface.get_capabilities(&self.adapter);
        if !caps.formats.is_empty() && !caps.formats.contains(&self.config.format) {
            self.config.format = caps
                .formats
                .iter()
                .copied()
                .find(|f| f.is_srgb())
                .unwrap_or(caps.formats[0]);
        }
        if !caps.alpha_modes.is_empty() && !caps.alpha_modes.contains(&self.config.alpha_mode) {
            self.config.alpha_mode = caps.alpha_modes[0];
        }
        surface.configure(&self.device, &self.config);
        self.depth_view = create_depth_view(&self.device, self.config.width, self.config.height);
        self.surface = Some(surface);
        plugins::notify_after_reset();
        Ok(())
    }

    pub fn backend(&self) -> wgpu::Backend {
        self.backend
    }

    pub fn graphics_device_name(&self) -> &'static str {
        match self.backend {
            wgpu::Backend::Vulkan => "Vulkan",
            _ => "OpenGLES3",
        }
    }

    pub fn surface_size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        if let Some(surface) = &self.surface {
            surface.configure(&self.device, &self.config);
        }
        self.depth_view = create_depth_view(&self.device, width, height);
    }

    pub fn render_frame(&mut self) -> Result<()> {
        let Some(surface) = &self.surface else {
            return Ok(());
        };
        let output = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Timeout => {
                return Ok(());
            }
            other => anyhow::bail!("failed to acquire Android surface texture: {other:?}"),
        };

        // Snapshot pending mesh uploads and frame draws from the managed scene bridge.
        let mut clear = self.clear_color;
        let mut view_proj = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        self.frame_uploads.clear();
        self.frame_draws.clear();
        if let Ok(mut state) = scene_state().lock() {
            if state.has_camera {
                clear = wgpu::Color {
                    r: f64::from(state.clear_color[0]),
                    g: f64::from(state.clear_color[1]),
                    b: f64::from(state.clear_color[2]),
                    a: f64::from(state.clear_color[3]),
                };
                view_proj = state.view_proj;
            }
            self.frame_uploads.append(&mut state.pending_uploads);
            self.frame_draws.extend_from_slice(&state.draws);
        }

        // Upload any newly created or modified Unity meshes into cached GPU buffers.
        for upload in self.frame_uploads.drain(..) {
            let v_bytes = floats_as_bytes(&upload.vertices);
            let i_bytes = u32s_as_bytes(&upload.indices);
            let vertex_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("unbound-android-mesh-vb"),
                size: v_bytes.len().max(24) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&vertex_buf, 0, v_bytes);
            let index_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("unbound-android-mesh-ib"),
                size: i_bytes.len().max(4) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&index_buf, 0, i_bytes);
            self.gpu_meshes.insert(
                upload.mesh_id,
                GpuMesh {
                    vertex_buf,
                    index_buf,
                    index_count: upload.indices.len() as u32,
                },
            );
        }

        // Grow reusable uniform buffer only if needed.
        if self.frame_draws.len() > self.uniform_capacity {
            let new_cap = self.frame_draws.len().next_power_of_two();
            let (buf, bg) = create_uniform_ring(&self.device, &self.uniform_layout, new_cap);
            self.uniform_buf = buf;
            self.uniform_bind_group = bg;
            self.uniform_capacity = new_cap;
            self.uniform_staging.resize(new_cap * UNIFORM_STRIDE, 0);
        }

        // Pack all draw uniforms into one contiguous queue write.
        if !self.frame_draws.is_empty() {
            let total_bytes = self.frame_draws.len() * UNIFORM_STRIDE;
            for (idx, draw) in self.frame_draws.iter().enumerate() {
                let mvp = mul_mat4_col_major(&view_proj, &draw.model);
                let base = idx * UNIFORM_STRIDE;
                self.uniform_staging[base..base + 64].copy_from_slice(floats_as_bytes(&mvp));
                self.uniform_staging[base + 64..base + 128]
                    .copy_from_slice(floats_as_bytes(&draw.model));
                self.uniform_staging[base + 128..base + 144]
                    .copy_from_slice(floats_as_bytes(&draw.color));
            }
            self.queue
                .write_buffer(&self.uniform_buf, 0, &self.uniform_staging[..total_bytes]);
        }

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("unbound-android-frame"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound-android-main-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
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
            if !self.frame_draws.is_empty() {
                pass.set_pipeline(&self.pipeline);
                for (idx, draw) in self.frame_draws.iter().enumerate() {
                    let Some(gpu_mesh) = self.gpu_meshes.get(&draw.mesh_id) else {
                        continue;
                    };
                    let offset = (idx * UNIFORM_STRIDE) as u32;
                    pass.set_bind_group(0, &self.uniform_bind_group, &[offset]);
                    pass.set_vertex_buffer(0, gpu_mesh.vertex_buf.slice(..));
                    pass.set_index_buffer(gpu_mesh.index_buf.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..gpu_mesh.index_count, 0, 0..1);
                }
            }
        }
        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(output);
        Ok(())
    }
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound-android-depth"),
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
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn create_uniform_ring(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    capacity: usize,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound-android-draw-uniforms"),
        size: (capacity.max(1) * UNIFORM_STRIDE) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound-android-draw-uniforms-bg"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buf,
                offset: 0,
                size: wgpu::BufferSize::new(144),
            }),
        }],
    });
    (buf, bg)
}

fn mul_mat4_col_major(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = a[row] * b[col * 4]
                + a[4 + row] * b[col * 4 + 1]
                + a[8 + row] * b[col * 4 + 2]
                + a[12 + row] * b[col * 4 + 3];
        }
    }
    out
}

fn floats_as_bytes(slice: &[f32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), std::mem::size_of_val(slice)) }
}

fn u32s_as_bytes(slice: &[u32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), std::mem::size_of_val(slice)) }
}

fn preferred_backend_order(apis: &[String]) -> Vec<wgpu::Backends> {
    let mut order = Vec::new();
    for api in apis {
        let flag = match api.as_str() {
            "Vulkan" => Some(wgpu::Backends::VULKAN),
            "OpenGLES3" | "OpenGLES" => Some(wgpu::Backends::GL),
            _ => None,
        };
        if let Some(f) = flag
            && !order.contains(&f)
        {
            order.push(f);
        }
    }
    if order.is_empty() {
        vec![wgpu::Backends::VULKAN, wgpu::Backends::GL]
    } else {
        order
    }
}

fn expose_vulkan_handles(device: &wgpu::Device, queue: &wgpu::Queue) {
    use ash::vk;
    use plugins::vulkan::UnityVulkanInstance;
    use wgpu::hal::api::Vulkan;

    let Some(hal) = (unsafe { device.as_hal::<Vulkan>() }) else {
        return;
    };
    let Some(queue_hal) = (unsafe { queue.as_hal::<Vulkan>() }) else {
        return;
    };
    let raw_device = hal.raw_device().clone();
    let family = hal.queue_family_index();
    let pipeline_cache =
        unsafe { raw_device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None) }
            .unwrap_or_default();
    let command_pool = unsafe {
        raw_device.create_command_pool(
            &vk::CommandPoolCreateInfo::default()
                .queue_family_index(family)
                .flags(vk::CommandPoolCreateFlags::TRANSIENT),
            None,
        )
    }
    .unwrap_or_default();

    let shared = hal.shared_instance();
    let handles = UnityVulkanInstance {
        pipeline_cache,
        instance: shared.raw_instance().handle(),
        physical_device: hal.raw_physical_device(),
        device: raw_device.handle(),
        graphics_queue: queue_hal.as_raw(),
        get_instance_proc_addr: Some(shared.entry().static_fn().get_instance_proc_addr),
        queue_family_index: family,
        reserved: [0; 8],
    };
    plugins::vulkan::attach_device(raw_device, command_pool, pipeline_cache);
    plugins::vulkan::provide(handles);
}

impl Drop for AndroidRenderer {
    fn drop(&mut self) {
        if self.backend == wgpu::Backend::Vulkan {
            plugins::vulkan::detach_device();
        }
    }
}

/// Registers a `wgpu::Texture` with the Android `IUnityGraphicsVulkan` bridge so native render
/// plugins can inspect and barrier its underlying `VkImage` via `AccessTexture` / `AccessTextureByID`.
pub fn register_vulkan_texture(
    texture_id: u32,
    texture: &wgpu::Texture,
    native_ptr: *mut std::ffi::c_void,
) {
    use ash::vk;
    use wgpu::hal::api::Vulkan;

    let Some(hal) = (unsafe { texture.as_hal::<Vulkan>() }) else {
        return;
    };
    let size = texture.size();
    let format = match texture.format() {
        wgpu::TextureFormat::Rgba8UnormSrgb => vk::Format::R8G8B8A8_SRGB,
        wgpu::TextureFormat::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
        wgpu::TextureFormat::Bgra8UnormSrgb => vk::Format::B8G8R8A8_SRGB,
        wgpu::TextureFormat::Bgra8Unorm => vk::Format::B8G8R8A8_UNORM,
        wgpu::TextureFormat::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
        wgpu::TextureFormat::Depth24Plus | wgpu::TextureFormat::Depth32Float => {
            vk::Format::D32_SFLOAT
        }
        wgpu::TextureFormat::Depth24PlusStencil8 => vk::Format::D24_UNORM_S8_UINT,
        _ => vk::Format::R8G8B8A8_UNORM,
    };
    let aspect = match texture.format() {
        wgpu::TextureFormat::Depth24Plus | wgpu::TextureFormat::Depth32Float => {
            vk::ImageAspectFlags::DEPTH
        }
        wgpu::TextureFormat::Depth24PlusStencil8 => {
            vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL
        }
        _ => vk::ImageAspectFlags::COLOR,
    };
    let image_type = match texture.dimension() {
        wgpu::TextureDimension::D1 => vk::ImageType::TYPE_1D,
        wgpu::TextureDimension::D2 => vk::ImageType::TYPE_2D,
        wgpu::TextureDimension::D3 => vk::ImageType::TYPE_3D,
    };
    let samples = vk::SampleCountFlags::from_raw(texture.sample_count().max(1));
    let raw_image = unsafe { hal.raw_handle() };
    plugins::register_native_texture_ptr(texture_id as u64, native_ptr);
    plugins::vulkan::register_texture(
        native_ptr as usize,
        texture_id,
        plugins::vulkan::RegisteredVulkanImage {
            image: raw_image,
            resting_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            aspect,
            usage: vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::COLOR_ATTACHMENT,
            format,
            extent: vk::Extent3D {
                width: size.width,
                height: size.height,
                depth: if texture.dimension() == wgpu::TextureDimension::D3 {
                    size.depth_or_array_layers
                } else {
                    1
                },
            },
            image_type,
            samples,
            layers: if texture.dimension() == wgpu::TextureDimension::D3 {
                1
            } else {
                size.depth_or_array_layers as i32
            },
            mip_count: texture.mip_level_count() as i32,
        },
    );
}
