use anyhow::{Context, Result};
use std::{path::PathBuf, sync::Arc};

use crate::{backend::GpuBackend, overlay, render};

/// Starts the graphics device: makes its GPU device, which the window's renderer then takes;
/// false when its backend has no GPU that can draw it.
pub fn start_device(device: unbound_compat::GraphicsDevice) -> bool {
    render::device::start(device)
}

/// [`start_device`], distinguishing a device explicitly forced on the command line (such as
/// `--force-vulkan`, which skips Windows' automatic DX12 fallback).
pub fn start_device_with_forced(device: unbound_compat::GraphicsDevice, forced: bool) -> bool {
    render::device::start_with_forced(device, forced)
}

/// Starts a headless/offscreen graphics device, allowing automatic Vulkan / CPU software adapter
/// fallback when no hardware GPU or X11 display is available (or when `--software-gpu` is set).
pub fn start_headless_device_with_forced(
    device: unbound_compat::GraphicsDevice,
    forced: bool,
) -> bool {
    render::device::start_headless_with_forced(device, forced)
}

/// Configures explicit CPU software adapter fallback (`--software-gpu`).
pub fn set_software_gpu(enabled: bool) {
    render::device::set_software_gpu(enabled);
}

/// Returns whether explicit CPU software adapter rendering is enabled.
pub fn software_gpu() -> bool {
    render::device::software_gpu()
}

/// Offers the graphics device's own plugin interfaces (`IUnityGraphicsVulkan` on Vulkan,
/// `IUnityGraphicsMetal` on Metal), before any plugin loads; their device handles are filled
/// once the renderer is up. On OpenGL Core the Vulkan interfaces are answered too, as the Editor
/// answers them, and refuse every call.
pub fn provide_plugin_interfaces(device: unbound_compat::GraphicsDevice) {
    #[cfg(target_os = "macos")]
    if device == unbound_compat::GraphicsDevice::Metal {
        render::executor::provide_metal_plugin_interfaces();
    }
    #[cfg(target_os = "linux")]
    match device {
        unbound_compat::GraphicsDevice::Vulkan => {
            render::executor::provide_vulkan_plugin_interfaces()
        }
        unbound_compat::GraphicsDevice::OpenGLCore => {
            render::executor::provide_vulkan_plugin_interfaces_elsewhere()
        }
        unbound_compat::GraphicsDevice::Metal => {}
    }
    let _ = device;
}

static ALLOW_DESKTOP_MOBILE_TEXTURE_BYPASS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(super) fn parse_env_flag_truthy(value: &str) -> Option<bool> {
    let trimmed = value.trim();
    if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("yes")
    {
        Some(true)
    } else if trimmed == "0"
        || trimmed.eq_ignore_ascii_case("false")
        || trimmed.eq_ignore_ascii_case("no")
    {
        Some(false)
    } else {
        None
    }
}

pub(super) fn env_flag_truthy(name: &str) -> Option<bool> {
    let value = std::env::var(name).ok()?;
    parse_env_flag_truthy(&value)
}

/// Configures whether desktop Editor/Play rendering skips CPU software encoding of mobile block
/// formats (ASTC, ETC1/ETC2/EAC, ETC Crunch) that the host GPU does not sample natively.
///
/// `UNBOUND_FAST_MOBILE_TEXTURES=0` or `UNBOUND_EXACT_MOBILE_COMPRESSION=1` force exact software
/// compression; `UNBOUND_FAST_MOBILE_TEXTURES=1` forces bypass on even when disabled by default.
pub fn configure_desktop_mobile_texture_bypass(default_enabled: bool) {
    let forced_exact = env_flag_truthy("UNBOUND_FAST_MOBILE_TEXTURES") == Some(false)
        || env_flag_truthy("UNBOUND_EXACT_MOBILE_COMPRESSION") == Some(true);
    let forced_fast = env_flag_truthy("UNBOUND_FAST_MOBILE_TEXTURES") == Some(true);
    let enabled = !forced_exact && (forced_fast || default_enabled);
    ALLOW_DESKTOP_MOBILE_TEXTURE_BYPASS.store(enabled, std::sync::atomic::Ordering::Relaxed);
    if !enabled {
        unbound_assets::texture::set_desktop_mobile_compression_bypass(
            unbound_assets::texture::MobileCompressionBypass::NONE,
        );
        return;
    }
    let initial = if forced_fast {
        unbound_assets::texture::MobileCompressionBypass::ALL
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        unbound_assets::texture::MobileCompressionBypass {
            skip_astc: false,
            skip_astc_hdr: true,
            skip_etc: false,
        }
    } else {
        unbound_assets::texture::MobileCompressionBypass::ALL
    };
    unbound_assets::texture::set_desktop_mobile_compression_bypass(initial);
}

pub(super) fn publish_gpu_mobile_texture_bypass(features: wgpu::Features) {
    if !ALLOW_DESKTOP_MOBILE_TEXTURE_BYPASS.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let forced_fast = env_flag_truthy("UNBOUND_FAST_MOBILE_TEXTURES") == Some(true);
    let bypass = if forced_fast {
        unbound_assets::texture::MobileCompressionBypass::ALL
    } else {
        unbound_assets::texture::MobileCompressionBypass {
            skip_astc: !features.contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC),
            skip_astc_hdr: !features.contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC_HDR),
            skip_etc: !features.contains(wgpu::Features::TEXTURE_COMPRESSION_ETC2),
        }
    };
    unbound_assets::texture::set_desktop_mobile_compression_bypass(bypass);
}

/// Owns the GPU device, backend handle, and capture handles for a headless renderer (no `winit`
/// window), flushing persistent Metal PSO / Vulkan pipeline caches on shutdown and drop.
pub struct HeadlessRenderer {
    pub(super) backend: Arc<GpuBackend>,
    pub(super) resources: render::device::RenderResources,
    pub(super) captures: render::WindowCaptures,
    #[cfg(target_os = "macos")]
    pub(super) summary_logged: bool,
}

impl HeadlessRenderer {
    /// Returns `"software"` when backed by a CPU software adapter (e.g. Lavapipe/WARP) and `"gpu"`
    /// for hardware-accelerated adapters.
    pub fn backend_kind(&self) -> &'static str {
        if self.resources.adapter_info.device_type == wgpu::DeviceType::Cpu {
            "software"
        } else {
            "gpu"
        }
    }

    /// Returns the human-readable wgpu adapter name.
    pub fn adapter_name(&self) -> &str {
        &self.resources.adapter_info.name
    }

    /// Captures the latest rendered offscreen frame as a lossless PNG file at `path`.
    pub fn capture_png(&self, width: u32, height: u32, path: &std::path::Path) -> Result<()> {
        render::capture_latest_png(&self.resources, &self.captures, (width, height), path)
    }

    /// Runs one headless offscreen GPU pass of `overlay` (driving UI state/bridge requests and
    /// GPU texture blits without creating a native OS window).
    pub fn step_overlay_frame(
        &self,
        overlay: &mut dyn overlay::EditorOverlay,
        width: u32,
        height: u32,
    ) -> Result<()> {
        render::render_headless_overlay(
            &self.resources,
            &self.captures,
            overlay,
            (width, height),
            None,
        )
    }

    /// Renders `overlay` offscreen on the GPU and writes the full Editor UI frame to `path`.
    pub fn capture_overlay_png(
        &self,
        overlay: &mut dyn overlay::EditorOverlay,
        width: u32,
        height: u32,
        path: &std::path::Path,
    ) -> Result<()> {
        render::render_headless_overlay(
            &self.resources,
            &self.captures,
            overlay,
            (width, height),
            Some(path),
        )
    }

    /// Drains any queued render-thread work and flushes persistent Metal PSO binary archives and
    /// Vulkan pipeline caches to disk. Safe to call multiple times (logs the Metal summary once).
    pub fn flush_caches(&mut self) {
        self.backend.flush();
        #[cfg(target_os = "macos")]
        if self.summary_logged {
            render::metal_pso_cache::flush_device_quiet(&self.resources.device);
        } else {
            self.summary_logged = true;
            render::metal_pso_cache::flush_device(&self.resources.device);
        }
        if let Some(cache) = self.resources.pipeline_cache.as_ref() {
            cache.flush_shutdown();
        }
    }
}

impl Drop for HeadlessRenderer {
    fn drop(&mut self) {
        self.flush_caches();
    }
}

/// Installs the GPU renderer onto `backend` without creating a `winit` window.
pub fn init_headless_renderer(
    backend: &Arc<GpuBackend>,
    shader_roots: &[PathBuf],
    shader_compiler: Option<unbound_shaders::Settings>,
    metal_packed_measured: bool,
) -> Result<HeadlessRenderer> {
    init_headless_renderer_with_precompiled(
        backend,
        shader_roots,
        shader_compiler,
        None,
        metal_packed_measured,
    )
}

/// Like [`init_headless_renderer`], attaching an optional host-precompiled `shaders.ushader` index.
pub fn init_headless_renderer_with_precompiled(
    backend: &Arc<GpuBackend>,
    shader_roots: &[PathBuf],
    shader_compiler: Option<unbound_shaders::Settings>,
    precompiled: Option<Arc<unbound_shaders::bundle::PrecompiledShaderIndex>>,
    metal_packed_measured: bool,
) -> Result<HeadlessRenderer> {
    init_headless_renderer_internal(
        backend,
        shader_roots,
        shader_compiler,
        precompiled,
        metal_packed_measured,
        false,
    )
}

/// Lazily initializes an offscreen [`HeadlessRenderer`] (used by `RenderMode::OnDemand`), starting
/// the headless graphics device on demand (hardware GPU first, falling back to CPU software
/// adapter when unavailable or when `--software-gpu` is enabled) and draining any queued uploads
/// in `backend` into the newly created renderer.
pub fn init_headless_renderer_lazy(
    backend: &Arc<GpuBackend>,
    shader_roots: &[PathBuf],
    shader_compiler: Option<unbound_shaders::Settings>,
    metal_packed_measured: bool,
    forced_device: bool,
) -> Result<HeadlessRenderer> {
    init_headless_renderer_internal(
        backend,
        shader_roots,
        shader_compiler,
        None,
        metal_packed_measured,
        forced_device,
    )
}

fn init_headless_renderer_internal(
    backend: &Arc<GpuBackend>,
    shader_roots: &[PathBuf],
    shader_compiler: Option<unbound_shaders::Settings>,
    precompiled: Option<Arc<unbound_shaders::bundle::PrecompiledShaderIndex>>,
    metal_packed_measured: bool,
    forced_device: bool,
) -> Result<HeadlessRenderer> {
    let resources = render::device::try_take_started_headless(
        unbound_runtime::graphics_device::get(),
        forced_device,
    )
    .context("no graphics device available for headless rendering")?;
    publish_gpu_mobile_texture_bypass(resources.device.features());
    backend.set_gpu_upload_flusher(
        resources.device.clone(),
        resources.queue.clone(),
        resources.adapter_info.backend,
    );
    backend.set_deterministic_readback_poll(true);
    unbound_render::async_shader_config::set_session_allows_async(false);
    let captures = render::install_renderer_with_precompiled(
        &resources,
        backend,
        shader_roots,
        shader_compiler,
        precompiled,
        metal_packed_measured,
    );
    Ok(HeadlessRenderer {
        backend: Arc::clone(backend),
        resources,
        captures,
        #[cfg(target_os = "macos")]
        summary_logged: false,
    })
}
