//! Platform-neutral `wgpu::Surface` presenter shared across Desktop, Android, and iOS.
//!
//! Owns the swapchain `wgpu::Surface` (optional when suspended on mobile), surface configuration,
//! present blit pipeline/bind-group cache, and swapchain loss/resize recovery without depending on
//! `winit` or any platform windowing crate.

use crate::{
    device::RenderResources,
    executor::{DirectSwapchainPlan, DirectSwapchainTarget, Presented},
    pipelines::Pipelines,
    vulkan_pipeline_cache::VulkanPipelineCache,
};
use anyhow::Context;
use std::sync::Arc;

/// Vertical sync presentation policy for a swapchain surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentMode {
    AutoVsync,
    AutoNoVsync,
}

/// Zero-allocation rejection diagnostic returned by [`SurfacePresenter::begin_direct_frame`]
/// when direct-to-swapchain rendering falls back to the offscreen + present path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectFrameReject {
    pub reason: &'static str,
    pub surface_size: (u32, u32),
    pub screen_size: (u32, u32),
    pub surface_format: wgpu::TextureFormat,
    pub expected_format: wgpu::TextureFormat,
}

/// Number of screen target ring slots cached in [`SurfacePresenter::present_groups`].
/// Matches `RenderTargetState::screens` in `executor.rs` so steady-state `present_frame()`
/// never evicts a live slot's bind group.
const PRESENT_GROUP_SLOTS: usize = 4;

/// Platform-neutral `wgpu::Surface` presenter supporting resize, suspend/resume, and zero-alloc
/// steady-state presentation of [`Presented`] frames produced by [`crate::executor::UnityRenderer`].
pub struct SurfacePresenter {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: Option<wgpu::Surface<'static>>,
    config: wgpu::SurfaceConfiguration,
    view_format: wgpu::TextureFormat,
    overlay_format: wgpu::TextureFormat,
    present_mode: PresentMode,
    prefer_srgb: bool,
    /// Tracks whether `present_frame_direct` already checked surface capabilities for a given
    /// `frame_is_srgb` parity so drivers without matching sRGB/non-sRGB formats do not call
    /// `get_capabilities` on every frame.
    srgb_reconfigure_attempted_for: Option<bool>,
    surface_dirty: bool,
    is_gles: bool,
    last_presented_frame: Option<u64>,
    pipeline_cache: Option<Arc<VulkanPipelineCache>>,
    pipelines: Pipelines,
    sampler: wgpu::Sampler,
    /// Per output kind (non-sRGB, sRGB): the present mode parameters uniform buffer.
    params: [Option<wgpu::Buffer>; 2],
    /// Last uploaded `present_mode` bits per output kind so steady-state frames skip `write_buffer`.
    params_bits: [Option<[u32; 4]>; 2],
    /// Cached present bind groups indexed by screen ring slot so steady-state frames skip allocation.
    present_groups:
        [Option<(wgpu::TextureView, wgpu::Buffer, wgpu::BindGroup)>; PRESENT_GROUP_SLOTS],
    /// Acquired swapchain texture currently bound directly by [`crate::executor::UnityRenderer`]
    /// between [`Self::begin_direct_frame`] and [`Self::present_direct_frame`].
    active_direct_surface: Option<wgpu::SurfaceTexture>,
}

impl Drop for SurfacePresenter {
    fn drop(&mut self) {
        self.active_direct_surface = None;
        #[cfg(all(feature = "desktop", target_os = "macos"))]
        crate::metal_pso_cache::flush_device(&self.device);
        crate::gles_program_cache::flush_device(&self.device);
        if let Some(cache) = self.pipeline_cache.as_ref() {
            cache.flush_shutdown();
        }
    }
}

impl SurfacePresenter {
    /// Creates a presenter bound to an already-created `wgpu::Surface<'static>` (from `winit`,
    /// Android `ANativeWindow`, or iOS `CAMetalLayer`), preferring an sRGB swapchain format.
    pub fn new(
        resources: &RenderResources,
        surface: wgpu::Surface<'static>,
        physical_size: (u32, u32),
        present_mode: PresentMode,
    ) -> anyhow::Result<Self> {
        Self::new_with_color_space(resources, surface, physical_size, present_mode, true)
    }

    /// Creates a presenter bound to an already-created `wgpu::Surface<'static>`, selecting an sRGB
    /// swapchain format when `prefer_srgb` is true (Linear projects) or a non-sRGB 8-bit format
    /// when `prefer_srgb` is false (Gamma projects, enabling zero-conversion GLES direct present).
    pub fn new_with_color_space(
        resources: &RenderResources,
        surface: wgpu::Surface<'static>,
        physical_size: (u32, u32),
        present_mode: PresentMode,
        prefer_srgb: bool,
    ) -> anyhow::Result<Self> {
        let (config, view_format, overlay_format) = configure_surface(
            &resources.adapter,
            &resources.device,
            &surface,
            physical_size,
            present_mode,
            prefer_srgb,
        )?;
        let sampler = resources.device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("unbound present"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pipelines = Pipelines::new(&resources.device, resources.pipeline_cache.clone());
        let is_gles = resources.adapter.get_info().backend == wgpu::Backend::Gl;
        Ok(Self {
            adapter: resources.adapter.clone(),
            device: resources.device.clone(),
            queue: resources.queue.clone(),
            surface: Some(surface),
            config,
            view_format,
            overlay_format,
            present_mode,
            prefer_srgb,
            srgb_reconfigure_attempted_for: None,
            surface_dirty: false,
            is_gles,
            last_presented_frame: None,
            pipeline_cache: resources.pipeline_cache.clone(),
            pipelines,
            sampler,
            params: [None, None],
            params_bits: [None, None],
            present_groups: [const { None }; PRESENT_GROUP_SLOTS],
            active_direct_surface: None,
        })
    }

    pub fn has_surface(&self) -> bool {
        self.surface.is_some()
    }

    pub fn surface_size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn view_format(&self) -> wgpu::TextureFormat {
        self.view_format
    }

    pub fn overlay_format(&self) -> wgpu::TextureFormat {
        self.overlay_format
    }

    pub fn present_mode(&self) -> PresentMode {
        self.present_mode
    }

    pub fn set_present_mode(&mut self, mode: PresentMode) {
        if self.present_mode == mode {
            return;
        }
        self.present_mode = mode;
        if let Some(surface) = &self.surface {
            let caps = surface.get_capabilities(&self.adapter);
            let resolved = resolve_present_mode(mode, &caps.present_modes);
            if self.config.present_mode != resolved {
                self.config.present_mode = resolved;
                self.surface_dirty = true;
            }
        }
    }

    /// Updates the configured swapchain dimensions; reconfigured lazily before the next acquire.
    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.config.width != w || self.config.height != h {
            self.config.width = w;
            self.config.height = h;
            self.surface_dirty = true;
        }
    }

    /// Releases the platform swapchain surface (e.g. Android `onPause` / surface destruction)
    /// while preserving the `wgpu::Device`, `wgpu::Queue`, and cached present pipelines.
    pub fn suspend_surface(&mut self) {
        self.active_direct_surface = None;
        self.surface = None;
        self.surface_dirty = false;
        self.srgb_reconfigure_attempted_for = None;
        self.present_groups = [const { None }; PRESENT_GROUP_SLOTS];
    }

    /// Re-attaches a fresh platform surface after [`Self::suspend_surface`] without rebuilding
    /// the GPU device or losing uploaded textures, meshes, or compiled pipelines.
    pub fn recreate_surface(
        &mut self,
        surface: wgpu::Surface<'static>,
        physical_size: (u32, u32),
    ) -> anyhow::Result<()> {
        self.active_direct_surface = None;
        let (config, view_format, overlay_format) = configure_surface(
            &self.adapter,
            &self.device,
            &surface,
            physical_size,
            self.present_mode,
            self.prefer_srgb,
        )?;
        self.surface = Some(surface);
        self.config = config;
        self.view_format = view_format;
        self.overlay_format = overlay_format;
        self.surface_dirty = false;
        self.srgb_reconfigure_attempted_for = None;
        self.present_groups = [const { None }; PRESENT_GROUP_SLOTS];
        Ok(())
    }

    /// One-shot swapchain format match on GLES so Gamma (`Rgba8Unorm`) and Linear
    /// (`Rgba8UnormSrgb`) frames match the EGL surface's sRGB-ness when the driver supports it.
    fn match_gles_srgb_surface_format(&mut self, want_srgb: bool) {
        if !self.is_gles
            || want_srgb == self.config.format.is_srgb()
            || self.srgb_reconfigure_attempted_for == Some(want_srgb)
        {
            return;
        }
        let Some(surface) = &self.surface else {
            return;
        };
        self.srgb_reconfigure_attempted_for = Some(want_srgb);
        let caps = surface.get_capabilities(&self.adapter);
        if let Ok(matching) = select_surface_format_for_color_space(&caps.formats, want_srgb)
            && matching.is_srgb() == want_srgb
        {
            let (view_format, overlay_format) =
                surface_views(matching, self.adapter.get_downlevel_capabilities().flags);
            let view_formats = [view_format, overlay_format]
                .into_iter()
                .filter(|f| *f != matching)
                .collect();
            self.prefer_srgb = want_srgb;
            self.config.format = matching;
            self.config.view_formats = view_formats;
            self.view_format = view_format;
            self.overlay_format = overlay_format;
            self.present_groups = [const { None }; PRESENT_GROUP_SLOTS];
            surface.configure(&self.device, &self.config);
            self.surface_dirty = false;
        }
    }

    /// Returns `true` while a direct-to-swapchain `SurfaceTexture` is acquired for the in-flight
    /// frame execution.
    pub fn has_active_direct_frame(&self) -> bool {
        self.active_direct_surface.is_some()
    }

    /// Discards any acquired direct-to-swapchain `SurfaceTexture` without presenting it (for
    /// aborted batches, resize races, or surface lifecycle transitions).
    pub fn discard_direct_frame(&mut self) {
        self.active_direct_surface = None;
    }

    /// Acquires the swapchain `SurfaceTexture` up front so [`crate::executor::UnityRenderer`] can
    /// render directly into it without allocating/writing an offscreen `ScreenTarget::texture` or
    /// running a full-screen post-render blit pass.
    ///
    /// Returns `Err(DirectFrameReject)` with the exact static rejection reason whenever any
    /// format, size, sRGB, alpha, or acquisition invariant does not hold, allowing the caller to
    /// fall back seamlessly to the offscreen + present blit path.
    pub fn begin_direct_frame(
        &mut self,
        plan: DirectSwapchainPlan,
        is_embedded_gles: bool,
        opaque_alpha: bool,
    ) -> Result<DirectSwapchainTarget, DirectFrameReject> {
        self.active_direct_surface = None;
        let reject = |reason: &'static str,
                      surface_size: (u32, u32),
                      surface_format: wgpu::TextureFormat| DirectFrameReject {
            reason,
            surface_size,
            screen_size: plan.size,
            surface_format,
            expected_format: plan.expected_format,
        };
        if self.surface.is_none() {
            return Err(reject(
                "no_surface",
                (self.config.width, self.config.height),
                self.config.format,
            ));
        }
        if self.surface_dirty {
            if let Some(surface) = &self.surface {
                surface.configure(&self.device, &self.config);
            }
            self.surface_dirty = false;
        }
        let want_srgb = plan.expected_format.is_srgb();
        self.match_gles_srgb_surface_format(want_srgb);

        if let Err(reason) = check_direct_render_to_swapchain(
            (self.config.width, self.config.height),
            plan.size,
            self.config.format,
            &self.config.view_formats,
            plan.expected_format,
            self.is_gles,
            is_embedded_gles,
            opaque_alpha,
        ) {
            return Err(reject(
                reason,
                (self.config.width, self.config.height),
                self.config.format,
            ));
        }

        let Some(surface_texture) = self.acquire_surface_texture() else {
            return Err(reject(
                "acquire_failed",
                (self.config.width, self.config.height),
                self.config.format,
            ));
        };
        let tex_size = surface_texture.texture.size();
        if (tex_size.width, tex_size.height) != plan.size {
            drop(surface_texture);
            return Err(reject(
                "acquired_size_mismatch",
                (tex_size.width, tex_size.height),
                self.config.format,
            ));
        }
        let view = surface_texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor {
                format: Some(plan.expected_format),
                ..Default::default()
            });
        self.active_direct_surface = Some(surface_texture);
        Ok(DirectSwapchainTarget {
            view,
            format: plan.expected_format,
            size: plan.size,
        })
    }

    /// Presents the swapchain `SurfaceTexture` acquired by [`Self::begin_direct_frame`] with zero
    /// intermediate offscreen blit pass. Returns `true` when a frame was presented.
    pub fn present_direct_frame(&mut self, frame_number: u64) -> bool {
        let Some(surface_texture) = self.active_direct_surface.take() else {
            return false;
        };
        self.queue.present(surface_texture);
        self.last_presented_frame = Some(frame_number);
        true
    }

    /// Presents `frame` without requiring a swapchain `wgpu::Texture` callback.
    ///
    /// On EGL/GLES surfaces, when `frame` fills the entire window (`!frame.fixed_game_view`) and
    /// its format is sRGB-compatible with the window surface, this blits `frame.color` directly
    /// onto the default framebuffer and calls `eglSwapBuffers` in a single `eglMakeCurrent` scope,
    /// avoiding the intermediate swapchain renderbuffer, full-screen blit shader pass, and extra
    /// `pbuffer` context switch. Falls back seamlessly to [`Self::present_frame`] otherwise.
    pub fn present_frame_direct(&mut self, frame: Option<&Presented>) -> bool {
        self.active_direct_surface = None;
        if self.surface.is_none() {
            return false;
        }
        if self.surface_dirty {
            if let Some(surface) = &self.surface {
                surface.configure(&self.device, &self.config);
            }
            self.surface_dirty = false;
        }
        if self.is_gles
            && let Some(frame) = frame
            && !frame.fixed_game_view
        {
            // Match the EGL swapchain format's sRGB-ness to the rendered screen target (Gamma =
            // `Rgba8Unorm`, Linear = `Rgba8UnormSrgb`) so GLES 3.0 `glBlitFramebuffer` preserves
            // exact display bytes without triggering `DirectPresentResult::Fallback`.
            let frame_is_srgb = frame.color.texture().format().is_srgb();
            self.match_gles_srgb_surface_format(frame_is_srgb);
            // Skip `present_gles_texture` when the surface cannot match `frame`'s sRGB-ness after
            // the one-shot reconfigure check; calling it would fall back every frame while still
            // invalidating the GLES shadow state cache via `dev.on_present()`.
            if let Some(surface) = &self.surface
                && can_direct_present_gles_srgb(
                    cfg!(target_os = "android"),
                    frame_is_srgb,
                    self.config.format.is_srgb(),
                )
            {
                match self.device.present_gles_texture(
                    surface,
                    frame.color.texture(),
                    frame.size,
                    frame.top_down,
                ) {
                    wgpu::DirectPresentResult::Presented => {
                        self.last_presented_frame = Some(frame.frame);
                        return true;
                    }
                    wgpu::DirectPresentResult::Fallback => {}
                    wgpu::DirectPresentResult::Lost | wgpu::DirectPresentResult::Outdated => {
                        surface.configure(&self.device, &self.config);
                        if self.device.present_gles_texture(
                            surface,
                            frame.color.texture(),
                            frame.size,
                            frame.top_down,
                        ) == wgpu::DirectPresentResult::Presented
                        {
                            self.last_presented_frame = Some(frame.frame);
                            return true;
                        }
                    }
                    wgpu::DirectPresentResult::Occluded => return false,
                    other => {
                        tracing::debug!("direct GLES present fell back to shader blit: {other:?}");
                    }
                }
            }
        }
        self.present_frame(frame, |_| {})
    }

    /// Acquires the next swapchain texture, blits `frame` (or clears black if `None`), invokes
    /// `on_surface_texture` (for platform hooks such as `window.pre_present_notify()` or native
    /// plugin frame scopes), and presents. Returns `true` if a swapchain frame was presented.
    pub fn present_frame(
        &mut self,
        frame: Option<&Presented>,
        on_before_present: impl FnOnce(&wgpu::Texture),
    ) -> bool {
        self.active_direct_surface = None;
        if self.surface.is_none() {
            return false;
        }
        if self.surface_dirty {
            if let Some(surface) = &self.surface {
                surface.configure(&self.device, &self.config);
            }
            self.surface_dirty = false;
        }
        let Some(surface_texture) = self.acquire_surface_texture() else {
            return false;
        };
        let view_format = self.view_format;
        let device = self.device.clone();
        let mut do_submit = || {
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
                let mode = present_mode_uniform(frame, srgb);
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
                        let bg = create_present_bind_group(
                            &self.device,
                            &self.pipelines.blit_layout,
                            &self.sampler,
                            frame,
                            &params,
                        );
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
            let load = present_load_op(frame.is_some(), frame.is_some_and(|f| f.fixed_game_view));
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("unbound present"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load,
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
        };
        if self.is_gles {
            device.with_gles_context_pinned(do_submit);
        } else {
            do_submit();
        }
        on_before_present(&surface_texture.texture);
        self.queue.present(surface_texture);
        self.last_presented_frame = frame.map(|f| f.frame);
        true
    }

    fn acquire_surface_texture(&mut self) -> Option<wgpu::SurfaceTexture> {
        let surface = self.surface.as_ref()?;
        match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => Some(t),
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => {
                self.surface_dirty = true;
                Some(t)
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                surface.configure(&self.device, &self.config);
                match surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(t)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Some(t),
                    other => {
                        tracing::debug!("swap chain recovery skipped frame: {other:?}");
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
}

fn configure_surface(
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    surface: &wgpu::Surface<'static>,
    physical_size: (u32, u32),
    present_mode: PresentMode,
    prefer_srgb: bool,
) -> anyhow::Result<(
    wgpu::SurfaceConfiguration,
    wgpu::TextureFormat,
    wgpu::TextureFormat,
)> {
    let caps = surface.get_capabilities(adapter);
    let format = select_surface_format_for_color_space(&caps.formats, prefer_srgb)?;
    let (view_format, overlay_format) =
        surface_views(format, adapter.get_downlevel_capabilities().flags);
    let view_formats = [view_format, overlay_format]
        .into_iter()
        .filter(|f| *f != format)
        .collect();
    let wgpu_present_mode = resolve_present_mode(present_mode, &caps.present_modes);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: physical_size.0.max(1),
        height: physical_size.1.max(1),
        present_mode: wgpu_present_mode,
        desired_maximum_frame_latency: 2,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats,
        color_space: wgpu::SurfaceColorSpace::Auto,
    };
    surface.configure(device, &config);
    Ok((config, view_format, overlay_format))
}

/// Chooses the render and overlay texture view formats for a surface format.
pub fn surface_views(
    format: wgpu::TextureFormat,
    flags: wgpu::DownlevelFlags,
) -> (wgpu::TextureFormat, wgpu::TextureFormat) {
    if flags.contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS) {
        (format.add_srgb_suffix(), format.remove_srgb_suffix())
    } else {
        (format, format)
    }
}

/// Selects the preferred sRGB 8-bit swapchain format, or the first supported format.
pub fn select_surface_format(
    formats: &[wgpu::TextureFormat],
) -> anyhow::Result<wgpu::TextureFormat> {
    select_surface_format_for_color_space(formats, true)
}

/// Checks whether direct-to-swapchain rendering preserves exact display bytes and orientation
/// for the given swapchain configuration and planned screen target, returning `Ok(())` or a
/// static guard reason (`non_opaque_alpha`, `size_mismatch`, `srgb_mismatch`, `format_mismatch`).
#[allow(clippy::too_many_arguments)]
pub fn check_direct_render_to_swapchain(
    surface_size: (u32, u32),
    screen_size: (u32, u32),
    surface_format: wgpu::TextureFormat,
    surface_view_formats: &[wgpu::TextureFormat],
    expected_format: wgpu::TextureFormat,
    is_gles: bool,
    is_embedded_gles: bool,
    opaque_alpha: bool,
) -> Result<(), &'static str> {
    if !opaque_alpha {
        return Err("non_opaque_alpha");
    }
    if surface_size != screen_size {
        return Err("size_mismatch");
    }
    if is_gles {
        if surface_format != expected_format {
            if surface_format.remove_srgb_suffix() == expected_format.remove_srgb_suffix() {
                return Err("srgb_mismatch");
            }
            return Err("format_mismatch");
        }
        if !can_direct_present_gles_srgb(
            is_embedded_gles,
            expected_format.is_srgb(),
            surface_format.is_srgb(),
        ) {
            return Err("srgb_mismatch");
        }
        Ok(())
    } else if surface_format == expected_format || surface_view_formats.contains(&expected_format) {
        Ok(())
    } else if surface_format.remove_srgb_suffix() == expected_format.remove_srgb_suffix() {
        Err("srgb_mismatch")
    } else {
        Err("format_mismatch")
    }
}

/// Returns whether direct-to-swapchain rendering preserves exact display bytes and orientation
/// for the given swapchain configuration and planned screen target.
///
/// Requires:
/// - Opaque presentation surface (`opaque_alpha == true`) so clear/draw alpha < 1 never makes a
///   composited desktop window translucent.
/// - Exact 1:1 dimensions (`surface_size == screen_size`, no scaling/letterboxing).
/// - On GLES: `surface_format == expected_format` and sRGB parity matching
///   [`can_direct_present_gles_srgb`] so `glBlitFramebuffer` from the swapchain renderbuffer to
///   FBO 0 performs no unwanted sRGB conversion.
/// - On Vulkan/Metal: `surface_format == expected_format` or `expected_format` is listed in the
///   configured `surface_view_formats` (allowing both Gamma non-sRGB and Linear sRGB views over
///   a matching RGBA/BGRA swapchain without R/B channel swaps or double gamma).
#[allow(clippy::too_many_arguments)]
pub fn can_direct_render_to_swapchain(
    surface_size: (u32, u32),
    screen_size: (u32, u32),
    surface_format: wgpu::TextureFormat,
    surface_view_formats: &[wgpu::TextureFormat],
    expected_format: wgpu::TextureFormat,
    is_gles: bool,
    is_embedded_gles: bool,
    opaque_alpha: bool,
) -> bool {
    check_direct_render_to_swapchain(
        surface_size,
        screen_size,
        surface_format,
        surface_view_formats,
        expected_format,
        is_gles,
        is_embedded_gles,
        opaque_alpha,
    )
    .is_ok()
}

/// Returns whether `present_gles_texture` can preserve exact display bytes without falling back
/// given the rendered frame's and configured swapchain surface's sRGB-ness.
///
/// Matches `wgpu_hal::gles::direct_present_srgb_compatible`:
/// - On GLES 3.0 (`is_embedded == true`), `glBlitFramebuffer` has no `GL_FRAMEBUFFER_SRGB`
///   disable toggle and converts whenever source and destination sRGB-ness differ, so an exact
///   match is required.
/// - On Desktop GL (`is_embedded == false`), `GL_FRAMEBUFFER_SRGB` is disabled around the blit,
///   permitting either an exact match or a non-sRGB source into an sRGB surface.
pub fn can_direct_present_gles_srgb(
    is_embedded: bool,
    frame_is_srgb: bool,
    surface_is_srgb: bool,
) -> bool {
    if is_embedded {
        frame_is_srgb == surface_is_srgb
    } else {
        frame_is_srgb == surface_is_srgb || (!frame_is_srgb && surface_is_srgb)
    }
}

/// Selects the preferred 8-bit swapchain format for the requested color space (`prefer_srgb = true`
/// for Linear projects using sRGB swapchains, `prefer_srgb = false` for Gamma projects using
/// non-sRGB swapchains so GLES direct present blits exact Gamma bytes without sRGB conversion).
pub fn select_surface_format_for_color_space(
    formats: &[wgpu::TextureFormat],
    prefer_srgb: bool,
) -> anyhow::Result<wgpu::TextureFormat> {
    let first = *formats
        .first()
        .context("window surface reports no supported texture formats")?;
    for &format in formats {
        let matches = if prefer_srgb {
            format == wgpu::TextureFormat::Rgba8UnormSrgb
                || format == wgpu::TextureFormat::Bgra8UnormSrgb
        } else {
            format == wgpu::TextureFormat::Rgba8Unorm || format == wgpu::TextureFormat::Bgra8Unorm
        };
        if matches {
            return Ok(format);
        }
    }
    Ok(first)
}

/// Resolves a [`PresentMode`] against the modes reported by the platform surface.
pub fn resolve_present_mode(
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

/// Allocates the 16-byte uniform buffer for the present blit shader.
pub fn present_params(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound present params"),
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Selects the swapchain color load operation for the shader present pass: `DontCare` when a
/// full-screen frame overwrites every pixel, or `Clear(BLACK)` when letterboxing or presenting an
/// empty frame.
pub fn present_load_op(has_frame: bool, fixed_game_view: bool) -> wgpu::LoadOp<wgpu::Color> {
    if has_frame && !fixed_game_view {
        wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() })
    } else {
        wgpu::LoadOp::Clear(wgpu::Color::BLACK)
    }
}

/// Computes the 4-float uniform passed to the present blit shader.
pub fn present_mode_uniform(frame: &Presented, srgb: bool) -> [f32; 4] {
    [
        if frame.color_space == 0 { 1.0 } else { 0.0 },
        if srgb { 1.0 } else { 0.0 },
        if frame.top_down { 1.0 } else { 0.0 },
        0.0,
    ]
}

/// Creates a bind group for blitting `frame` using `layout`, `sampler`, and `params`.
pub fn create_present_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    frame: &Presented,
    params: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound present"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&frame.color),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: params.as_entire_binding(),
            },
        ],
    })
}

/// Viewport rectangle `[x, y, width, height]` inside `output` pixels: the whole output, or a
/// centered letterboxed/pillarboxed fixed Game view.
pub fn presentation_rect(
    output: (u32, u32),
    screen: (u32, u32),
    fixed_game_view: bool,
) -> [f32; 4] {
    let ow = output.0.max(1) as f32;
    let oh = output.1.max(1) as f32;
    if !fixed_game_view || screen.0 == 0 || screen.1 == 0 {
        return [0.0, 0.0, ow, oh];
    }
    let sw = screen.0 as f32;
    let sh = screen.1 as f32;
    let scale = (ow / sw).min(oh / sh);
    let w = (sw * scale).min(ow);
    let h = (sh * scale).min(oh);
    [(ow - w) * 0.5, (oh - h) * 0.5, w, h]
}

/// Issues the full-screen triangle present blit pass inside `pass`.
pub fn draw_present(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_format_prefers_srgb_and_falls_back_to_first() {
        assert_eq!(
            select_surface_format(&[
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureFormat::Bgra8UnormSrgb,
            ])
            .unwrap(),
            wgpu::TextureFormat::Bgra8UnormSrgb
        );
        assert_eq!(
            select_surface_format(&[wgpu::TextureFormat::Rgba16Float]).unwrap(),
            wgpu::TextureFormat::Rgba16Float
        );
        assert!(select_surface_format(&[]).is_err());
    }

    #[test]
    fn surface_format_for_color_space_selects_unorm_for_gamma_and_srgb_for_linear() {
        let formats = [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        ];
        // Gamma (`prefer_srgb = false`) selects non-sRGB `Rgba8Unorm`.
        assert_eq!(
            select_surface_format_for_color_space(&formats, false).unwrap(),
            wgpu::TextureFormat::Rgba8Unorm
        );
        // Linear (`prefer_srgb = true`) selects sRGB `Rgba8UnormSrgb`.
        assert_eq!(
            select_surface_format_for_color_space(&formats, true).unwrap(),
            wgpu::TextureFormat::Rgba8UnormSrgb
        );
        // Order-independence control: sRGB listed first still chooses non-sRGB for Gamma.
        let srgb_first = [
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Rgba8Unorm,
        ];
        assert_eq!(
            select_surface_format_for_color_space(&srgb_first, false).unwrap(),
            wgpu::TextureFormat::Rgba8Unorm
        );
    }

    #[test]
    fn present_mode_resolves_for_mobile_and_desktop() {
        assert_eq!(
            resolve_present_mode(PresentMode::AutoVsync, &[wgpu::PresentMode::Fifo]),
            wgpu::PresentMode::Fifo
        );
        assert_eq!(
            resolve_present_mode(
                PresentMode::AutoNoVsync,
                &[
                    wgpu::PresentMode::Fifo,
                    wgpu::PresentMode::Mailbox,
                    wgpu::PresentMode::Immediate,
                ]
            ),
            wgpu::PresentMode::Immediate
        );
        assert_eq!(
            resolve_present_mode(
                PresentMode::AutoNoVsync,
                &[wgpu::PresentMode::Fifo, wgpu::PresentMode::Mailbox]
            ),
            wgpu::PresentMode::Mailbox
        );
        assert_eq!(
            resolve_present_mode(PresentMode::AutoNoVsync, &[wgpu::PresentMode::Fifo]),
            wgpu::PresentMode::Fifo
        );
        assert_eq!(
            resolve_present_mode(PresentMode::AutoNoVsync, &[]),
            wgpu::PresentMode::Fifo
        );
    }

    #[test]
    fn surface_views_respect_downlevel_flag() {
        assert_eq!(
            surface_views(
                wgpu::TextureFormat::Bgra8UnormSrgb,
                wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS
            ),
            (
                wgpu::TextureFormat::Bgra8UnormSrgb,
                wgpu::TextureFormat::Bgra8Unorm
            )
        );
        assert_eq!(
            surface_views(
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::DownlevelFlags::empty()
            ),
            (
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureFormat::Rgba8Unorm
            )
        );
    }

    #[test]
    fn present_load_op_skips_clear_only_on_fullscreen_frame() {
        assert!(matches!(
            present_load_op(true, false),
            wgpu::LoadOp::DontCare(_)
        ));
        // Controls: letterboxed fixed Game view and empty frames must still clear black.
        assert!(matches!(
            present_load_op(true, true),
            wgpu::LoadOp::Clear(_)
        ));
        assert!(matches!(
            present_load_op(false, false),
            wgpu::LoadOp::Clear(_)
        ));
    }

    #[test]
    fn gles_direct_present_srgb_gate_matches_embedded_and_desktop_rules() {
        // GLES 3.0 (embedded/Android): requires exact sRGB parity because there is no
        // `GL_FRAMEBUFFER_SRGB` disable toggle.
        assert!(can_direct_present_gles_srgb(true, false, false));
        assert!(can_direct_present_gles_srgb(true, true, true));
        assert!(!can_direct_present_gles_srgb(true, true, false));
        assert!(!can_direct_present_gles_srgb(true, false, true));

        // Desktop GL control: allows exact match and non-sRGB frame -> sRGB surface,
        // rejects sRGB frame -> non-sRGB surface.
        assert!(can_direct_present_gles_srgb(false, false, false));
        assert!(can_direct_present_gles_srgb(false, true, true));
        assert!(can_direct_present_gles_srgb(false, false, true));
        assert!(!can_direct_present_gles_srgb(false, true, false));
    }

    #[test]
    fn direct_render_to_swapchain_gate_checks_format_srgb_size_and_alpha() {
        use wgpu::TextureFormat;

        // Android GLES Gamma (exact Rgba8Unorm match, 1:1 size, opaque).
        assert!(can_direct_render_to_swapchain(
            (1080, 2400),
            (1080, 2400),
            TextureFormat::Rgba8Unorm,
            &[],
            TextureFormat::Rgba8Unorm,
            true,
            true,
            true,
        ));
        // Android GLES Linear (exact Rgba8UnormSrgb match, 1:1 size, opaque).
        assert!(can_direct_render_to_swapchain(
            (1080, 2400),
            (1080, 2400),
            TextureFormat::Rgba8UnormSrgb,
            &[],
            TextureFormat::Rgba8UnormSrgb,
            true,
            true,
            true,
        ));
        // Android GLES Linear on driver without EGL sRGB surface: MUST fall back.
        assert!(!can_direct_render_to_swapchain(
            (1080, 2400),
            (1080, 2400),
            TextureFormat::Rgba8Unorm,
            &[],
            TextureFormat::Rgba8UnormSrgb,
            true,
            true,
            true,
        ));
        // Android GLES Gamma on sRGB surface: MUST fall back.
        assert!(!can_direct_render_to_swapchain(
            (1080, 2400),
            (1080, 2400),
            TextureFormat::Rgba8UnormSrgb,
            &[],
            TextureFormat::Rgba8Unorm,
            true,
            true,
            true,
        ));
        // Vulkan Gamma & Linear with SURFACE_VIEW_FORMATS: both accepted over matching RGBA.
        assert!(can_direct_render_to_swapchain(
            (1080, 2400),
            (1080, 2400),
            TextureFormat::Rgba8Unorm,
            &[TextureFormat::Rgba8UnormSrgb],
            TextureFormat::Rgba8Unorm,
            false,
            false,
            true,
        ));
        assert!(can_direct_render_to_swapchain(
            (1080, 2400),
            (1080, 2400),
            TextureFormat::Rgba8Unorm,
            &[TextureFormat::Rgba8UnormSrgb],
            TextureFormat::Rgba8UnormSrgb,
            false,
            false,
            true,
        ));
        // Controls: BGRA vs RGBA mismatch, size mismatch, or non-opaque window MUST fall back.
        assert!(!can_direct_render_to_swapchain(
            (1080, 2400),
            (1080, 2400),
            TextureFormat::Bgra8Unorm,
            &[TextureFormat::Bgra8UnormSrgb],
            TextureFormat::Rgba8Unorm,
            false,
            false,
            true,
        ));
        assert!(!can_direct_render_to_swapchain(
            (1080, 2400),
            (540, 1200),
            TextureFormat::Rgba8Unorm,
            &[],
            TextureFormat::Rgba8Unorm,
            true,
            true,
            true,
        ));
        assert!(!can_direct_render_to_swapchain(
            (1080, 2400),
            (1080, 2400),
            TextureFormat::Rgba8Unorm,
            &[],
            TextureFormat::Rgba8Unorm,
            true,
            true,
            false,
        ));

        // Exact static fallback reasons reported by `check_direct_render_to_swapchain`.
        assert_eq!(
            check_direct_render_to_swapchain(
                (1080, 2400),
                (1080, 2400),
                TextureFormat::Rgba8Unorm,
                &[],
                TextureFormat::Rgba8Unorm,
                true,
                true,
                false,
            ),
            Err("non_opaque_alpha")
        );
        assert_eq!(
            check_direct_render_to_swapchain(
                (1080, 2400),
                (540, 1200),
                TextureFormat::Rgba8Unorm,
                &[],
                TextureFormat::Rgba8Unorm,
                true,
                true,
                true,
            ),
            Err("size_mismatch")
        );
        assert_eq!(
            check_direct_render_to_swapchain(
                (1080, 2400),
                (1080, 2400),
                TextureFormat::Rgba8Unorm,
                &[],
                TextureFormat::Rgba8UnormSrgb,
                true,
                true,
                true,
            ),
            Err("srgb_mismatch")
        );
        assert_eq!(
            check_direct_render_to_swapchain(
                (1080, 2400),
                (1080, 2400),
                TextureFormat::Bgra8Unorm,
                &[TextureFormat::Bgra8UnormSrgb],
                TextureFormat::Rgba8Unorm,
                false,
                false,
                true,
            ),
            Err("format_mismatch")
        );
        assert_eq!(
            check_direct_render_to_swapchain(
                (1080, 2400),
                (1080, 2400),
                TextureFormat::Rgba8Unorm,
                &[],
                TextureFormat::Rgba8UnormSrgb,
                false,
                false,
                true,
            ),
            Err("srgb_mismatch")
        );
    }

    #[test]
    fn present_group_cache_matches_executor_screen_ring_slots() {
        // Must have at least 4 slots to match `RenderTargetState::screens` without slot 0/3 eviction.
        assert_eq!(PRESENT_GROUP_SLOTS, 4);
    }

    fn srgb_encode_u8(linear_u8: u8) -> u8 {
        let c = (f32::from(linear_u8) / 255.0).clamp(0.0, 1.0);
        let s = if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (s.clamp(0.0, 1.0) * 255.0).round() as u8
    }

    fn readback_rgba8_8x8(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tex: &wgpu::Texture,
    ) -> Vec<[u8; 4]> {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("present parity readback"),
            size: 256 * 8,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(8),
                },
            },
            wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mut out = Vec::with_capacity(64);
        for y in 0..8 {
            for x in 0..8 {
                let off = y * 256 + x * 4;
                out.push([data[off], data[off + 1], data[off + 2], data[off + 3]]);
            }
        }
        drop(data);
        buf.unmap();
        out
    }

    fn max_tile_2x2_diff(a: &[[u8; 4]], b: &[[u8; 4]]) -> u8 {
        let mut max_diff = 0u8;
        for ty in (0..8).step_by(2) {
            for tx in (0..8).step_by(2) {
                let mut tile_max = 0u8;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let idx = (ty + dy) * 8 + (tx + dx);
                        for ch in 0..4 {
                            tile_max = tile_max.max(a[idx][ch].abs_diff(b[idx][ch]));
                        }
                    }
                }
                max_diff = max_diff.max(tile_max);
            }
        }
        max_diff
    }

    /// Headless GPU pixel-readback parity test: verifies that `blit.wgsl` + `present_mode_uniform`
    /// produce exact display bytes (2x2 tile/block max diff == 0, alpha == 255) for pass-through
    /// paths (`Gamma -> Rgba8Unorm`, `Linear Rgba8UnormSrgb -> Rgba8UnormSrgb`) and agree within
    /// 1 LSB (GPU transcendental `pow()` rounding) for shader Linear->sRGB transfer onto
    /// `Rgba8Unorm` vs hardware sRGB write on `Rgba8UnormSrgb`, across an 8x8 multi-quadrant /
    /// gradient / alpha-edge pattern on GL (when available) or Primary.
    #[test]
    fn present_blit_linear_and_gamma_rgba8unorm_vs_srgb_tile_parity() {
        let _gpu_lock = crate::gpu_test_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::GL | wgpu::Backends::PRIMARY,
            ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
        });
        let mut adapters: Vec<_> =
            crate::device::block_on(instance.enumerate_adapters(wgpu::Backends::GL))
                .into_iter()
                .filter(|a| a.get_info().backend == wgpu::Backend::Gl)
                .take(1)
                .collect();
        if adapters.is_empty() {
            if let Ok(primary) =
                crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    ..Default::default()
                }))
            {
                adapters.push(primary);
            }
        }
        let Some(adapter) = adapters.into_iter().next() else {
            return;
        };
        let Ok((device, queue)) =
            crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("present parity test"),
                ..Default::default()
            }))
        else {
            return;
        };

        let mut pipelines = Pipelines::new(&device, None);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let params = present_params(&device);

        // 8x8 pattern with distinct quadrant hues, mid-tone ramps, and alpha = 0/128/255.
        let mut src_bytes = vec![0u8; 8 * 8 * 4];
        for y in 0..8usize {
            for x in 0..8usize {
                let r = ((x * 31 + y * 13) % 256) as u8;
                let g = ((x * 17 + y * 29 + 40) % 256) as u8;
                let b = ((255 - x * 27 + y * 7) % 256) as u8;
                let a = match (x + y) % 3 {
                    0 => 0,
                    1 => 128,
                    _ => 255,
                };
                let o = (y * 8 + x) * 4;
                src_bytes[o..o + 4].copy_from_slice(&[r, g, b, a]);
            }
        }

        let make_tex = |format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("present parity tex"),
                size: wgpu::Extent3d {
                    width: 8,
                    height: 8,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };

        let render_present = |pipelines: &mut Pipelines,
                              src: &wgpu::Texture,
                              dst_format: wgpu::TextureFormat,
                              color_space: i32|
         -> Vec<[u8; 4]> {
            let dst = make_tex(
                dst_format,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            );
            let frame = Presented {
                color: src.create_view(&Default::default()),
                size: (8, 8),
                fixed_game_view: false,
                color_space,
                top_down: true,
                frame: 1,
                is_scene_view: false,
                stats: Default::default(),
                slot: 0,
            };
            let mode = present_mode_uniform(&frame, dst_format.is_srgb());
            queue.write_buffer(&params, 0, bytemuck::cast_slice(&mode));
            let pipe = pipelines.blit(&device, dst_format);
            let bg = create_present_bind_group(
                &device,
                &pipelines.blit_layout,
                &sampler,
                &frame,
                &params,
            );
            let dst_view = dst.create_view(&Default::default());
            let mut enc = device.create_command_encoder(&Default::default());
            {
                let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("present parity pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &dst_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: present_load_op(true, false),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                draw_present(&mut rp, (&pipe, &bg), (8, 8), (8, 8), false);
            }
            queue.submit([enc.finish()]);
            readback_rgba8_8x8(&device, &queue, &dst)
        };

        // 1. Gamma (`color_space = 0`): source is Rgba8Unorm containing display-encoded values.
        let gamma_src = make_tex(
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            gamma_src.as_image_copy(),
            &src_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(32),
                rows_per_image: Some(8),
            },
            wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
        );
        let gamma_expected: Vec<[u8; 4]> = src_bytes
            .chunks_exact(4)
            .map(|px| [px[0], px[1], px[2], 255])
            .collect();
        let gamma_on_unorm = render_present(
            &mut pipelines,
            &gamma_src,
            wgpu::TextureFormat::Rgba8Unorm,
            0,
        );
        let gamma_on_srgb = render_present(
            &mut pipelines,
            &gamma_src,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            0,
        );
        assert_eq!(
            max_tile_2x2_diff(&gamma_on_unorm, &gamma_expected),
            0,
            "Gamma -> Rgba8Unorm must match exact display bytes with tile max diff == 0"
        );
        assert!(
            max_tile_2x2_diff(&gamma_on_unorm, &gamma_on_srgb) <= 1,
            "Gamma -> Rgba8Unorm vs Rgba8UnormSrgb round-trip must agree within 1 ULP"
        );

        // 2. Linear (`color_space = 1`): source is Rgba8Unorm holding linear values; shader
        //    encodes Linear->sRGB on Rgba8Unorm, hardware encodes on Rgba8UnormSrgb.
        let linear_src = make_tex(
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            linear_src.as_image_copy(),
            &src_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(32),
                rows_per_image: Some(8),
            },
            wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
        );
        let linear_expected: Vec<[u8; 4]> = src_bytes
            .chunks_exact(4)
            .map(|px| {
                [
                    srgb_encode_u8(px[0]),
                    srgb_encode_u8(px[1]),
                    srgb_encode_u8(px[2]),
                    255,
                ]
            })
            .collect();
        let linear_on_unorm = render_present(
            &mut pipelines,
            &linear_src,
            wgpu::TextureFormat::Rgba8Unorm,
            1,
        );
        let linear_on_srgb = render_present(
            &mut pipelines,
            &linear_src,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            1,
        );
        assert!(
            max_tile_2x2_diff(&linear_on_unorm, &linear_expected) <= 1,
            "Linear -> Rgba8Unorm shader sRGB encode must match CPU reference within 1 LSB (GPU pow ULP)"
        );
        assert!(
            max_tile_2x2_diff(&linear_on_unorm, &linear_on_srgb) <= 1,
            "Linear -> Rgba8Unorm vs Rgba8UnormSrgb must agree within 1 LSB"
        );
        assert!(
            linear_on_unorm.iter().all(|px| px[3] == 255)
                && linear_on_srgb.iter().all(|px| px[3] == 255),
            "present blit must force alpha == 255 on every pixel"
        );

        // 3. Linear (`color_space = 1`) from sRGB render target (`Rgba8UnormSrgb`): sampling
        //    decodes sRGB->linear in hardware, then `blit.wgsl` re-encodes on Rgba8Unorm and
        //    hardware re-encodes on Rgba8UnormSrgb, reproducing the original encoded bytes.
        let linear_srgb_src = make_tex(
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            linear_srgb_src.as_image_copy(),
            &src_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(32),
                rows_per_image: Some(8),
            },
            wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
        );
        let linear_srgb_on_unorm = render_present(
            &mut pipelines,
            &linear_srgb_src,
            wgpu::TextureFormat::Rgba8Unorm,
            1,
        );
        let linear_srgb_on_srgb = render_present(
            &mut pipelines,
            &linear_srgb_src,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            1,
        );
        assert!(
            max_tile_2x2_diff(&linear_srgb_on_unorm, &gamma_expected) <= 1,
            "Linear Rgba8UnormSrgb -> Rgba8Unorm must preserve encoded display bytes within 1 LSB"
        );
        assert_eq!(
            max_tile_2x2_diff(&linear_srgb_on_srgb, &gamma_expected),
            0,
            "Linear Rgba8UnormSrgb -> Rgba8UnormSrgb must preserve encoded display bytes with tile max diff == 0"
        );
    }
}
