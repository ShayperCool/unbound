//! The renderer. The managed engine's rendering commands execute on the GPU as they are submitted
//! (`executor`, on the render thread through `GpuBackend`); [`Presenter`] shows the latest
//! complete frame on the `wgpu::Surface` owned by the `winit` window.
pub mod compiled;
pub mod device;
pub mod dots;
pub mod executor;
#[cfg(all(test, target_os = "linux"))]
mod gl_backend_tests;
pub mod gl_interop;
#[cfg(test)]
mod layout_gpu_tests;
#[cfg(test)]
mod metal_cb_tests;
#[cfg(target_os = "macos")]
pub mod metal_pso_cache;
pub mod pipelines;
pub mod resources;
pub mod vulkan_pipeline_cache;

use crate::backend::GpuBackend;
use anyhow::Context;
use executor::{Presented, UnityRenderer};
use pipelines::Pipelines;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[cfg(test)]
pub(crate) fn gpu_test_lock() -> std::sync::MutexGuard<'static, ()> {
    // Serialize real GPU device creation and teardown across unit test threads so NVIDIA's
    // Vulkan and OpenGL/EGL drivers are never initialized concurrently in the same process.
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Vertical sync presentation policy for the window surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentMode {
    AutoVsync,
    AutoNoVsync,
}

enum CaptureTarget {
    Png {
        path: PathBuf,
        written: Box<dyn FnOnce() + Send>,
    },
    Rgba {
        done: Box<dyn FnOnce(Option<(u32, u32, Vec<u8>)>) + Send>,
    },
}

/// A capture of the window's image ([`WindowCaptures`]).
struct WindowCapture {
    /// The frame captured: the latest complete one when it was asked for (none before the
    /// first: the window then shows black).
    frame: Option<Presented>,
    target: CaptureTarget,
}

/// Captures of the window's image asked for by the frame driver: each is the latest complete frame
/// when it is asked for, as the window shows it (its size and image format, the fixed Game
/// view's rectangle), drawn apart from the window. A window macOS reports covered gets no image
/// of its own to read (no surface texture is acquired while it is occluded), so a capture of the
/// window's own image would be black there.
#[derive(Clone)]
pub struct WindowCaptures {
    backend: Arc<GpuBackend>,
    pending: Arc<Mutex<Vec<WindowCapture>>>,
    /// The latest complete frame (the executor's `Presented`).
    latest: Arc<Mutex<Option<Presented>>>,
}

impl WindowCaptures {
    fn new(backend: Arc<GpuBackend>) -> Self {
        Self {
            backend,
            pending: Arc::new(Mutex::new(Vec::new())),
            latest: Arc::new(Mutex::new(None)),
        }
    }

    /// Asks for the image of the latest complete frame as a PNG file at `path`; `written` is
    /// called once it is written or has failed. Flushes the render thread first so the captured
    /// frame matches the exact frame just submitted by the game thread.
    pub fn request(&self, path: PathBuf, written: impl FnOnce() + Send + 'static) {
        self.backend.flush();
        let frame = self.latest.lock().unwrap().clone();
        self.pending.lock().unwrap().push(WindowCapture {
            frame,
            target: CaptureTarget::Png {
                path,
                written: Box::new(written),
            },
        });
    }

    /// Asks for the image of the latest complete frame as top-row-first opaque RGBA8 bytes (for
    /// remote streaming). Does not stall the game thread with a backend flush.
    pub fn request_rgba(&self, done: impl FnOnce(Option<(u32, u32, Vec<u8>)>) + Send + 'static) {
        let frame = self.latest.lock().unwrap().clone();
        self.pending.lock().unwrap().push(WindowCapture {
            frame,
            target: CaptureTarget::Rgba {
                done: Box::new(done),
            },
        });
    }
}

/// Installs [`UnityRenderer`] on `backend` using `resources`, publishing GPU capabilities and
/// returning the shared latest-frame handle and [`WindowCaptures`] queue for [`Presenter`].
pub fn install_renderer(
    resources: &device::RenderResources,
    backend: &Arc<GpuBackend>,
    shader_roots: &[PathBuf],
    shader_compiler: Option<unbound_shaders::Settings>,
    metal_packed_measured: bool,
) -> WindowCaptures {
    let captures = WindowCaptures::new(backend.clone());
    let resolver = backend.take_resolver(shader_roots);
    unbound_runtime::state::set_gpu_bc7(
        resources
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
    );
    unbound_runtime::state::set_gpu_shader_caps(
        resources.device.supports_native_geometry_shaders(),
        resources.device.supports_native_tessellation_shaders(),
        resources
            .device
            .features()
            .contains(wgpu::Features::CONSERVATIVE_RASTERIZATION),
    );
    resources::set_norm_format_caps(resources::NormFormatCaps::query_with_swizzle(
        &resources.adapter,
        resources.device.features(),
        resources.device.supports_texture_view_swizzle(),
    ));
    let gfx_device = unbound_runtime::graphics_device::get();
    let conventions = device::DeviceConventions::of(gfx_device).with_metal_measured(
        gfx_device,
        metal_packed_measured,
        resources.device.supports_metal_packed_formats(),
    );
    let rendering_measured = backend.rendering_measured();
    backend.install(UnityRenderer::new(
        resources.adapter.clone(),
        resources.device.clone(),
        resources.queue.clone(),
        resolver,
        compiled::CompiledPrograms::new(shader_compiler)
            .with_pipeline_cache(resources.pipeline_cache.clone()),
        captures.latest.clone(),
        conventions,
        rendering_measured,
        resources.pipeline_cache.clone(),
    ));
    captures
}

/// Reusable GPU resources for one in-flight window capture (`--remote`, `--screenshot`,
/// `--snapshot`). Owned exclusively by one capture from submission until the capture worker
/// unmaps the staging buffer and returns it to `Presenter::capture_pool`.
struct CaptureResources {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    row_bytes: u32,
    texture: wgpu::Texture,
    texture_view: wgpu::TextureView,
    buffer: wgpu::Buffer,
    params: wgpu::Buffer,
}

struct CaptureJob {
    result: Result<(), wgpu::BufferAsyncError>,
    resources: CaptureResources,
    target: CaptureTarget,
    pool: Arc<Mutex<Vec<CaptureResources>>>,
}

/// Maximum number of idle [`CaptureResources`] retained for reuse across frames.
const MAX_POOLED_CAPTURES: usize = 2;

/// Shows the latest complete frame on the window's `wgpu::Surface` and fulfills offscreen window
/// captures.
pub struct Presenter {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    view_format: wgpu::TextureFormat,
    present_mode: PresentMode,
    surface_dirty: bool,
    /// On Wayland, windows must present at least once before they are shown.
    needs_initial_present: bool,
    captures: WindowCaptures,
    capture_scratch: Vec<WindowCapture>,
    capture_pool: Arc<Mutex<Vec<CaptureResources>>>,
    capture_worker: Option<std::sync::mpsc::Sender<CaptureJob>>,
    pipeline_cache: Option<Arc<vulkan_pipeline_cache::VulkanPipelineCache>>,
    pipelines: Pipelines,
    sampler: wgpu::Sampler,
    /// Per output kind (non-sRGB, sRGB): the present mode parameters.
    params: [Option<wgpu::Buffer>; 2],
    /// Last uploaded `present_mode` bits per output kind so steady-state frames skip `write_buffer`.
    params_bits: [Option<[u32; 4]>; 2],
    /// Cached present bind groups indexed by screen ring slot so steady-state frames skip allocation.
    present_groups: [Option<(wgpu::TextureView, wgpu::Buffer, wgpu::BindGroup)>; 3],
}

impl Drop for Presenter {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        metal_pso_cache::flush_device(&self.device);
        if let Some(cache) = self.pipeline_cache.as_ref() {
            cache.flush_shutdown();
        }
    }
}

impl Presenter {
    pub fn new(
        window: Arc<winit::window::Window>,
        resources: &device::RenderResources,
        captures: WindowCaptures,
        physical_size: (u32, u32),
    ) -> anyhow::Result<Self> {
        let surface = resources
            .instance
            .create_surface(window)
            .context("creating wgpu window surface")?;
        let caps = surface.get_capabilities(&resources.adapter);
        let format = select_surface_format(&caps.formats)?;
        let view_format = format.add_srgb_suffix();
        let present_mode = PresentMode::AutoVsync;
        let wgpu_present_mode = resolve_present_mode(present_mode, &caps.present_modes);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: physical_size.0.max(1),
            height: physical_size.1.max(1),
            present_mode: wgpu_present_mode,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: if view_format != format {
                vec![view_format]
            } else {
                Vec::new()
            },
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&resources.device, &config);
        let sampler = resources.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("unbound present"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pipelines = Pipelines::new(&resources.device, resources.pipeline_cache.clone());
        Ok(Self {
            adapter: resources.adapter.clone(),
            device: resources.device.clone(),
            queue: resources.queue.clone(),
            surface,
            config,
            view_format,
            present_mode,
            surface_dirty: false,
            needs_initial_present: true,
            captures,
            capture_scratch: Vec::new(),
            capture_pool: Arc::new(Mutex::new(Vec::new())),
            capture_worker: None,
            pipeline_cache: resources.pipeline_cache.clone(),
            pipelines,
            sampler,
            params: [None, None],
            params_bits: [None, None],
            present_groups: [None, None, None],
        })
    }

    fn acquire_capture_resources(
        &self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> CaptureResources {
        if let Ok(mut pool) = self.capture_pool.lock() {
            pool.retain(|res| res.width == width && res.height == height && res.format == format);
            if let Some(res) = pool.pop() {
                return res;
            }
        }
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound window capture"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let row_bytes = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("unbound window capture"),
            size: u64::from(row_bytes) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params = present_params(&self.device);
        CaptureResources {
            width,
            height,
            format,
            row_bytes,
            texture,
            texture_view,
            buffer,
            params,
        }
    }

    fn capture_worker(&mut self) -> std::sync::mpsc::Sender<CaptureJob> {
        self.capture_worker
            .get_or_insert_with(|| {
                let (tx, rx) = std::sync::mpsc::channel::<CaptureJob>();
                std::thread::Builder::new()
                    .name("unbound-capture".into())
                    .spawn(move || {
                        while let Ok(job) = rx.recv() {
                            process_capture_job(job);
                        }
                    })
                    .expect("failed to spawn unbound-capture worker thread");
                tx
            })
            .clone()
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        if self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            self.surface_dirty = true;
        }
    }

    pub fn set_present_mode(&mut self, mode: PresentMode) {
        if self.present_mode == mode {
            return;
        }
        self.present_mode = mode;
        let caps = self.surface.get_capabilities(&self.adapter);
        self.config.present_mode = resolve_present_mode(mode, &caps.present_modes);
        self.surface_dirty = true;
    }

    /// Processes pending window captures, presents the latest complete frame when the window is
    /// not minimized, and polls the GPU device so async readback callbacks fire.
    pub fn present(&mut self, window: &winit::window::Window, minimized: bool) {
        if !minimized && self.surface_dirty {
            self.surface.configure(&self.device, &self.config);
            self.surface_dirty = false;
        }
        self.capture_window();
        if !minimized {
            let frame = self.captures.latest.lock().unwrap().clone();
            if frame.is_some() || self.needs_initial_present {
                self.present_surface(window, frame.as_ref());
            }
        }
        let _ = self.device.poll(wgpu::PollType::Poll);
    }

    /// Processes any queued captures and polls the GPU device without presenting a new frame.
    pub fn poll_captures(&mut self) {
        self.capture_window();
        let _ = self.device.poll(wgpu::PollType::Poll);
    }

    fn acquire_surface_texture(&mut self) -> Option<wgpu::SurfaceTexture> {
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Some(frame),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                match self.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(frame)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Some(frame),
                    other => {
                        tracing::warn!(
                            "couldn't acquire swap chain texture after reconfiguring: {other:?}"
                        );
                        None
                    }
                }
            }
            wgpu::CurrentSurfaceTexture::Occluded => None,
            wgpu::CurrentSurfaceTexture::Timeout => {
                tracing::trace!("timed out acquiring swap chain texture");
                None
            }
            other => {
                tracing::error!("couldn't acquire swap chain texture: {other:?}");
                None
            }
        }
    }

    fn present_surface(&mut self, window: &winit::window::Window, frame: Option<&Presented>) {
        let Some(surface_texture) = self.acquire_surface_texture() else {
            return;
        };
        let view_format = surface_texture.texture.format().add_srgb_suffix();
        self.view_format = view_format;
        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor {
                format: Some(view_format),
                ..Default::default()
            });
        let size = surface_texture.texture.size();
        let blit = frame.map(|frame| {
            let pipeline = self.pipelines.blit(&self.device, view_format);
            let srgb = view_format.is_srgb();
            let srgb_idx = usize::from(srgb);
            let params = self.params[srgb_idx]
                .get_or_insert_with(|| present_params(&self.device))
                .clone();
            let mode = present_mode(frame, srgb);
            let bits = mode.map(f32::to_bits);
            if self.params_bits[srgb_idx] != Some(bits) {
                self.queue
                    .write_buffer(&params, 0, bytemuck::cast_slice(&mode));
                self.params_bits[srgb_idx] = Some(bits);
            }
            let slot_idx = frame.slot % self.present_groups.len();
            let bind_group = match &self.present_groups[slot_idx] {
                Some((cached_view, cached_params, bg))
                    if *cached_view == frame.color && *cached_params == params =>
                {
                    bg.clone()
                }
                _ => {
                    let bg = present_bind_group(self, frame, &params);
                    self.present_groups[slot_idx] =
                        Some((frame.color.clone(), params.clone(), bg.clone()));
                    bg
                }
            };
            (pipeline, bind_group, frame.size, frame.fixed_game_view)
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("unbound present"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound present"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some((pipeline, bind_group, screen, fixed_game_view)) = &blit {
                draw_present(
                    &mut pass,
                    (pipeline, bind_group),
                    (size.width, size.height),
                    *screen,
                    *fixed_game_view,
                );
            }
        }
        self.queue.submit([encoder.finish()]);
        window.pre_present_notify();
        self.queue.present(surface_texture);
        self.needs_initial_present = false;
    }

    /// Draws the window captures asked for since the last render ([`WindowCaptures`]): each one's
    /// frame, as on the window, into a texture of the window's size and image format, read back
    /// off the main thread. One asked for before any frame was complete is the window's image
    /// then: black.
    fn capture_window(&mut self) {
        let mut pending = std::mem::take(&mut self.capture_scratch);
        pending.clear();
        {
            let mut guard = self.captures.pending.lock().unwrap();
            if !guard.is_empty() {
                std::mem::swap(&mut pending, &mut *guard);
            }
        }
        if !pending.is_empty() {
            let size = (self.config.width, self.config.height);
            let format = self.view_format;
            for capture in pending.drain(..) {
                let frame = capture.frame.clone();
                capture_frame(self, frame.as_ref(), size, format, capture);
            }
        }
        self.capture_scratch = pending;
    }
}

fn select_surface_format(formats: &[wgpu::TextureFormat]) -> anyhow::Result<wgpu::TextureFormat> {
    let first = *formats
        .first()
        .context("window surface reports no supported texture formats")?;
    for &format in formats {
        if format == wgpu::TextureFormat::Rgba8UnormSrgb
            || format == wgpu::TextureFormat::Bgra8UnormSrgb
        {
            return Ok(format);
        }
    }
    Ok(first)
}

fn resolve_present_mode(
    requested: PresentMode,
    supported: &[wgpu::PresentMode],
) -> wgpu::PresentMode {
    let fallbacks: &[wgpu::PresentMode] = match requested {
        PresentMode::AutoVsync => &[wgpu::PresentMode::FifoRelaxed, wgpu::PresentMode::Fifo],
        PresentMode::AutoNoVsync => &[
            wgpu::PresentMode::Immediate,
            wgpu::PresentMode::Mailbox,
            wgpu::PresentMode::Fifo,
        ],
    };
    fallbacks
        .iter()
        .copied()
        .find(|mode| supported.contains(mode))
        .or_else(|| supported.first().copied())
        .unwrap_or(wgpu::PresentMode::Fifo)
}

/// The present blit's parameters buffer.
fn present_params(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound present params"),
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The present blit's parameters for a frame on an sRGB output or not: gamma frames hold gamma
/// values, which the blit linearizes for an sRGB output.
fn present_mode(frame: &Presented, srgb: bool) -> [f32; 4] {
    [
        if frame.color_space == 0 { 1.0 } else { 0.0 },
        if srgb { 1.0 } else { 0.0 },
        if frame.top_down { 1.0 } else { 0.0 },
        0.0,
    ]
}

/// The present blit's bind group for a frame and parameters buffer.
fn present_bind_group(
    presenter: &Presenter,
    frame: &Presented,
    params: &wgpu::Buffer,
) -> wgpu::BindGroup {
    presenter
        .device
        .create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("unbound present"),
            layout: &presenter.pipelines.blit_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&frame.color),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&presenter.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        })
}

/// Draws the presented frame into a pass on an output of `output` pixels: the whole output, or
/// the fixed Game view's rectangle of it.
fn draw_present(
    pass: &mut wgpu::RenderPass,
    (pipeline, bind_group): (&wgpu::RenderPipeline, &wgpu::BindGroup),
    output: (u32, u32),
    screen: (u32, u32),
    fixed_game_view: bool,
) {
    let rect = presentation_rect(output, screen, fixed_game_view);
    let width = output.0 as f32;
    let height = output.1 as f32;
    let x = rect[0].round_ties_even().clamp(0.0, width);
    let y = rect[1].round_ties_even().clamp(0.0, height);
    let w = rect[2].min(width - x);
    let h = rect[3].min(height - y);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    pass.set_viewport(x, y, w, h, 0.0, 1.0);
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

/// Draws one capture of `frame` as the window shows it on an output of `size` and `format`
/// (black without a frame), reusing pooled GPU resources and a dedicated capture worker thread.
fn capture_frame(
    presenter: &mut Presenter,
    frame: Option<&Presented>,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    capture: WindowCapture,
) {
    let (width, height) = (size.0.max(1), size.1.max(1));
    let resources = presenter.acquire_capture_resources(width, height, format);
    let extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let blit = frame.map(|frame| {
        presenter.queue.write_buffer(
            &resources.params,
            0,
            bytemuck::cast_slice(&present_mode(frame, format.is_srgb())),
        );
        let pipeline = presenter.pipelines.blit(&presenter.device, format);
        (
            pipeline,
            present_bind_group(presenter, frame, &resources.params),
            frame,
        )
    });
    let mut encoder = presenter
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("unbound window capture"),
        });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("unbound window capture"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &resources.texture_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some((pipeline, bind_group, frame)) = &blit {
            draw_present(
                &mut pass,
                (pipeline, bind_group),
                (width, height),
                frame.size,
                frame.fixed_game_view,
            );
        }
    }
    encoder.copy_texture_to_buffer(
        resources.texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &resources.buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(resources.row_bytes),
                rows_per_image: Some(height),
            },
        },
        extent,
    );
    presenter.queue.submit([encoder.finish()]);
    let buffer = resources.buffer.clone();
    let worker = presenter.capture_worker();
    let pool = presenter.capture_pool.clone();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            // Encoding a PNG or pushing a remote frame runs on the dedicated capture worker thread
            // rather than the thread polling the GPU device.
            if let Err(send_err) = worker.send(CaptureJob {
                result,
                resources,
                target: capture.target,
                pool,
            }) {
                complete_capture(
                    send_err.0.target,
                    0,
                    0,
                    Err(anyhow::anyhow!("capture worker exited")),
                );
            }
        });
}

fn process_capture_job(job: CaptureJob) {
    let CaptureJob {
        result,
        resources,
        target,
        pool,
    } = job;
    let (width, height, row_bytes, format) = (
        resources.width,
        resources.height,
        resources.row_bytes,
        resources.format,
    );
    let image = match result {
        Ok(()) => {
            let decoded = {
                let slice = resources.buffer.slice(..);
                match slice.get_mapped_range() {
                    Ok(data) => rgba_rows(&data, width, height, row_bytes, format),
                    Err(e) => Err(anyhow::anyhow!("{e}")),
                }
            };
            resources.buffer.unmap();
            if let Ok(mut pool) = pool.lock()
                && pool.len() < MAX_POOLED_CAPTURES
            {
                pool.push(resources);
            }
            decoded
        }
        Err(e) => Err(anyhow::Error::from(e)),
    };
    complete_capture(target, width, height, image);
}

fn complete_capture(
    target: CaptureTarget,
    width: u32,
    height: u32,
    image: anyhow::Result<image::RgbaImage>,
) {
    match target {
        CaptureTarget::Png { path, written } => {
            match image.and_then(|img| write_png(&img, &path)) {
                Ok(()) => tracing::info!("screenshot written to {}", path.display()),
                Err(e) => tracing::error!("writing the screenshot {}: {e:#}", path.display()),
            }
            written();
        }
        CaptureTarget::Rgba { done } => match image {
            Ok(img) => done(Some((width, height, img.into_raw()))),
            Err(e) => {
                tracing::warn!("remote: the window's image cannot be streamed: {e:#}");
                done(None);
            }
        },
    }
}

/// A window image read back (rows `row_bytes` apart, RGBA or BGRA, 8 bits) as an RGBA image.
fn rgba_rows(
    data: &[u8],
    width: u32,
    height: u32,
    row_bytes: u32,
    format: wgpu::TextureFormat,
) -> anyhow::Result<image::RgbaImage> {
    use wgpu::TextureFormat as F;
    let bgra = match format {
        F::Bgra8Unorm | F::Bgra8UnormSrgb => true,
        F::Rgba8Unorm | F::Rgba8UnormSrgb => false,
        other => anyhow::bail!("unsupported window image format {other:?}"),
    };
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for row in data.chunks(row_bytes as usize).take(height as usize) {
        for px in row[..(width * 4) as usize].as_chunks::<4>().0 {
            let [r, g, b] = if bgra {
                [px[2], px[1], px[0]]
            } else {
                [px[0], px[1], px[2]]
            };
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| anyhow::anyhow!("the window image's size does not match its data"))
}

fn write_png(image: &image::RgbaImage, path: &std::path::Path) -> anyhow::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    image.save_with_format(path, image::ImageFormat::Png)?;
    Ok(())
}

/// Presentation follows host resizes even when rendering retains an older screen frame.
/// The fixed-view rule matches Screen.PresentationRect, in physical pixels on both sides.
fn presentation_rect(output: (u32, u32), screen: (u32, u32), fixed: bool) -> [f32; 4] {
    let (width, height) = (output.0 as f32, output.1 as f32);
    if !fixed {
        return [0.0, 0.0, width, height];
    }
    let (sw, sh) = (screen.0.max(1) as f32, screen.1.max(1) as f32);
    let scale = (width / sw).min(height / sh);
    let scale = if scale > 1.0 { scale.floor() } else { scale };
    let (w, h) = (sw * scale, sh * scale);
    [(width - w) * 0.5, (height - h) * 0.5, w, h]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A read-back window image is its rows without their padding, BGRA or RGBA as RGBA, opaque;
    /// another format is refused.
    #[test]
    fn window_images_read_back_as_opaque_rgba_rows() {
        // Two rows of two pixels, each row padded to eight bytes beyond its pixels.
        let rows: Vec<u8> = [
            [1, 2, 3, 4, 5, 6, 7, 8],
            [9, 9, 9, 9, 9, 9, 9, 9],
            [11, 12, 13, 14, 15, 16, 17, 18],
            [9, 9, 9, 9, 9, 9, 9, 9],
        ]
        .concat();
        let bgra = rgba_rows(&rows, 2, 2, 16, wgpu::TextureFormat::Bgra8UnormSrgb).unwrap();
        assert_eq!(
            bgra.into_raw(),
            [3, 2, 1, 255, 7, 6, 5, 255, 13, 12, 11, 255, 17, 16, 15, 255]
        );
        let rgba = rgba_rows(&rows, 2, 2, 16, wgpu::TextureFormat::Rgba8Unorm).unwrap();
        assert_eq!(
            rgba.into_raw(),
            [1, 2, 3, 255, 5, 6, 7, 255, 11, 12, 13, 255, 15, 16, 17, 255]
        );
        assert!(rgba_rows(&rows, 2, 2, 16, wgpu::TextureFormat::Rgba16Float).is_err());
    }
}
