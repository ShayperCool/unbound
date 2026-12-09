//! Android `wgpu` surface & device host supporting Vulkan (preferred) and OpenGL ES 3 fallback.
#![cfg(target_os = "android")]

use crate::asset_pack::AndroidPackManifest;
use crate::plugins;
use anyhow::{Context, Result};
use std::sync::Arc;
use unbound_plugin_api::{RENDERER_OPENGLES30, RENDERER_VULKAN};
use winit::window::Window;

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

pub struct AndroidRenderer {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    surface: Option<wgpu::Surface<'static>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    clear_color: wgpu::Color,
    backend: wgpu::Backend,
}

impl AndroidRenderer {
    pub fn new(window: Arc<Window>, manifest: &AndroidPackManifest) -> Result<Self> {
        let backends = preferred_backends(&manifest.graphics_apis);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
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
        .context("requesting Android GPU adapter (Vulkan/GLES)")?;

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
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);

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
        self.surface = Some(surface);
        plugins::notify_after_reset();
        Ok(())
    }

    pub fn backend(&self) -> wgpu::Backend {
        self.backend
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

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("unbound-android-frame"),
            });
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound-android-main-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
        }
        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(output);
        Ok(())
    }
}

fn preferred_backends(apis: &[String]) -> wgpu::Backends {
    let mut backends = wgpu::Backends::empty();
    for api in apis {
        match api.as_str() {
            "Vulkan" => backends |= wgpu::Backends::VULKAN,
            "OpenGLES3" | "OpenGLES" => backends |= wgpu::Backends::GL,
            _ => {}
        }
    }
    if backends.is_empty() {
        wgpu::Backends::VULKAN | wgpu::Backends::GL
    } else {
        backends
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
