use super::{EditorApp, PlayUiCacheKey};
use crate::{imgui_stream, layout::EditorTab, state::ActiveViewportKind};
use std::time::{Duration, Instant};
use unbound_app::overlay::{
    OverlayRenderContext, OverlayViewportRouting, SecondaryWindowId, ViewportBlitter,
};

pub(super) struct ViewportGpuTarget {
    pub(super) texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
    pub(super) egui_id: egui::TextureId,
    pub(super) size: (u32, u32),
    pub(super) format: wgpu::TextureFormat,
}

/// Maximum age of a cached idle Play Mode egui tessellation before rebuilding toolbar telemetry
/// (20 Hz idle refresh while Game View blits every frame at full uncapped FPS).
pub(super) const PLAY_UI_CACHE_MAX_AGE: Duration = Duration::from_millis(50);

pub(super) struct PlayUiRenderCache {
    pub(super) key: PlayUiCacheKey,
    tris: Vec<egui::ClippedPrimitive>,
    screen_desc: egui_wgpu::ScreenDescriptor,
    pub(super) built_at: Instant,
    pub(super) egui_requested_repaint: bool,
}

/// Pure eligibility check for reusing the cached Play Mode `egui` tessellation on an idle frame
/// while still blitting the live Game View GPU frame every frame.
#[allow(clippy::too_many_arguments)]
pub(crate) fn can_reuse_play_ui_cache(
    is_playing: bool,
    raw_input_has_events: bool,
    dirty: bool,
    egui_requested_repaint: bool,
    has_active_modal_or_overlay: bool,
    has_active_drag: bool,
    profiler_visible: bool,
    key_matches: bool,
    age: Duration,
) -> bool {
    is_playing
        && !raw_input_has_events
        && !dirty
        && !egui_requested_repaint
        && !has_active_modal_or_overlay
        && !has_active_drag
        && !profiler_visible
        && key_matches
        && age < PLAY_UI_CACHE_MAX_AGE
}

/// Pure eligibility check for populating the Play Mode `egui` tessellation cache after a full
/// `ui_frame` + `paint_frame` pass. Rejects transitional frames (input events, state mutations
/// applied after `ctx.run`, active modals/drags/profiler, or frames that freed egui textures).
#[allow(clippy::too_many_arguments)]
pub(crate) fn can_populate_play_ui_cache(
    is_playing: bool,
    had_input_events: bool,
    has_active_modal_or_overlay: bool,
    has_active_drag: bool,
    profiler_visible: bool,
    key_unchanged: bool,
    had_freed_textures: bool,
) -> bool {
    is_playing
        && !had_input_events
        && !has_active_modal_or_overlay
        && !has_active_drag
        && !profiler_visible
        && key_unchanged
        && !had_freed_textures
}

/// Converts a logical `egui::Rect` into:
/// 1. Unclamped physical window-relative pixel rect `[x, y, width, height]` for exact mouse
///    picking and 3D gizmo hit-testing at any Retina `scale_factor` / zoom level (even when
///    the physical viewport exceeds the 4096 px GPU texture clamp).
/// 2. Clamped GPU render target dimensions `(width, height)` in `[64, 4096]`.
pub(crate) fn compute_viewport_routing_rect(
    logical_rect: egui::Rect,
    pixels_per_point: f32,
) -> ([f32; 4], (u32, u32)) {
    let ppp = if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
        pixels_per_point
    } else {
        1.0
    };
    let raw_w = (logical_rect.width() * ppp).max(1.0);
    let raw_h = (logical_rect.height() * ppp).max(1.0);
    let tex_w = raw_w.round().clamp(64.0, 4096.0) as u32;
    let tex_h = raw_h.round().clamp(64.0, 4096.0) as u32;
    (
        [
            logical_rect.min.x * ppp,
            logical_rect.min.y * ppp,
            raw_w,
            raw_h,
        ],
        (tex_w, tex_h),
    )
}

impl EditorApp {
    fn ensure_named_viewport_target<'a>(
        renderer: &mut egui_wgpu::Renderer,
        slot: &'a mut Option<ViewportGpuTarget>,
        label: &'static str,
        device: &wgpu::Device,
        desired_size: (u32, u32),
    ) -> Option<(
        &'a wgpu::TextureView,
        (u32, u32),
        wgpu::TextureFormat,
        egui::TextureId,
    )> {
        let w = desired_size.0.clamp(64, 4096);
        let h = desired_size.1.clamp(64, 4096);
        // Non-sRGB Rgba8Unorm: Presenter's blit shader outputs exact sRGB-encoded pixels when
        // target_format.is_srgb() == false, and egui samples them 1:1 into the Unorm surface.
        let format = wgpu::TextureFormat::Rgba8Unorm;

        let needs_recreate = slot
            .as_ref()
            .is_none_or(|t| t.size != (w, h) || t.format != format);

        if needs_recreate {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            if let Some(existing) = slot.as_mut() {
                renderer.update_egui_texture_from_wgpu_texture(
                    device,
                    &view,
                    wgpu::FilterMode::Linear,
                    existing.egui_id,
                );
                existing.texture = texture;
                existing.view = view;
                existing.size = (w, h);
                existing.format = format;
            } else {
                let egui_id =
                    renderer.register_native_texture(device, &view, wgpu::FilterMode::Linear);
                *slot = Some(ViewportGpuTarget {
                    texture,
                    view,
                    egui_id,
                    size: (w, h),
                    format,
                });
            }
        }

        let target = slot.as_ref()?;
        Some((&target.view, target.size, target.format, target.egui_id))
    }

    pub(super) fn update_shared_gpu_targets(
        &mut self,
        ctx: &OverlayRenderContext<'_>,
        blitter: &mut dyn ViewportBlitter,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        let fallback_ppp = self.effective_pixels_per_point(ctx.window);
        self.update_shared_gpu_targets_inner(
            ctx.device,
            fallback_ppp,
            ctx.target_size,
            ctx.has_scene_frame,
            ctx.scene_frame_size,
            ctx.has_game_frame,
            ctx.game_frame_size,
            blitter,
            encoder,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn update_shared_gpu_targets_inner(
        &mut self,
        device: &wgpu::Device,
        fallback_ppp: f32,
        target_size: (u32, u32),
        has_scene_frame: bool,
        scene_frame_size: (u32, u32),
        has_game_frame: bool,
        game_frame_size: (u32, u32),
        blitter: &mut dyn ViewportBlitter,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        let scene_ppp = if self.scene_viewport_ppp.is_finite() && self.scene_viewport_ppp > 0.0 {
            self.scene_viewport_ppp
        } else {
            fallback_ppp
        };
        let game_ppp = if self.game_viewport_ppp.is_finite() && self.game_viewport_ppp > 0.0 {
            self.game_viewport_ppp
        } else {
            fallback_ppp
        };
        let scene_visible = self.layout.is_tab_visible(&EditorTab::Scene);
        let game_visible = self.layout.is_tab_visible(&EditorTab::Game);
        let scene_desired = self
            .state
            .scene_viewport_rect
            .map(|r| compute_viewport_routing_rect(r, scene_ppp).1)
            .unwrap_or_else(|| {
                if scene_frame_size.0 >= 64 && scene_frame_size.1 >= 64 {
                    scene_frame_size
                } else {
                    (target_size.0.max(64), target_size.1.max(64))
                }
            });
        let game_desired = self
            .state
            .game_viewport_rect
            .map(|r| self.game_viewport_size_px(r, game_ppp))
            .unwrap_or_else(|| {
                if game_frame_size.0 >= 64 && game_frame_size.1 >= 64 {
                    game_frame_size
                } else {
                    (target_size.0.max(64), target_size.1.max(64))
                }
            });

        if let Some(renderer) = self.renderer.as_mut() {
            if has_scene_frame
                && (scene_visible || self.scene_viewport_target.is_none())
                && let Some((vp_view, vp_size, vp_fmt, egui_id)) =
                    Self::ensure_named_viewport_target(
                        renderer,
                        &mut self.scene_viewport_target,
                        "unbound editor scene viewport target",
                        device,
                        scene_desired,
                    )
                && blitter.blit_scene_frame(encoder, vp_view, vp_size, vp_fmt)
            {
                self.state.scene_viewport_texture_id = Some(egui_id);
                self.state.scene_viewport_texture_size = vp_size;
                self.state.viewport_texture_id = Some(egui_id);
                self.state.viewport_texture_size = vp_size;
            }
            if has_game_frame
                && (game_visible || self.game_viewport_target.is_none())
                && let Some((vp_view, vp_size, vp_fmt, egui_id)) =
                    Self::ensure_named_viewport_target(
                        renderer,
                        &mut self.game_viewport_target,
                        "unbound editor game viewport target",
                        device,
                        game_desired,
                    )
                && blitter.blit_game_frame(encoder, vp_view, vp_size, vp_fmt)
            {
                self.state.game_viewport_texture_id = Some(egui_id);
                self.state.game_viewport_texture_size = vp_size;
            }

            // Blit live native GPU Asset Preview directly into persistent egui_wgpu texture
            // (zero CPU readback, zero JSON), only while that asset is actively selected.
            let inspector_visible = self.layout.is_tab_visible(&EditorTab::Inspector);
            let pv_handle = self.state.asset_preview.info.texture_handle;
            let preview_asset_selected = !self.state.asset_preview.asset_path.is_empty()
                && self.state.selected_asset_path.as_deref()
                    == Some(self.state.asset_preview.asset_path.as_str());
            if inspector_visible
                && self.state.asset_preview.expanded
                && preview_asset_selected
                && pv_handle != 0
            {
                let pv_desired = (
                    self.state
                        .asset_preview
                        .last_requested_size
                        .0
                        .clamp(64, 1024),
                    self.state
                        .asset_preview
                        .last_requested_size
                        .1
                        .clamp(64, 1024),
                );
                if let Some((pv_view, pv_size, pv_fmt, egui_id)) =
                    Self::ensure_named_viewport_target(
                        renderer,
                        &mut self.asset_preview_target,
                        "unbound editor asset preview target",
                        device,
                        pv_desired,
                    )
                    && blitter
                        .blit_preview_texture(
                            encoder,
                            pv_view,
                            pv_size,
                            pv_fmt,
                            pv_handle,
                            self.state.asset_preview.channel_mask,
                            self.state.asset_preview.mip_level,
                        )
                        .is_some()
                {
                    self.state.asset_preview.egui_texture_id = Some(egui_id);
                }
            }

            // Blit any newly rendered Project Browser GPU thumbnails into cached egui_wgpu slots.
            self.state.project_frame_counter = self.frame_counter;
            self.state.project_thumbnails.process_pending_blits(
                device,
                renderer,
                encoder,
                blitter,
                self.frame_counter,
            );

            // Blit native GPU textures referenced by visible CustomWindow and CustomInspector
            // streams (zero CPU pixel readback, zero JSON).
            let mut active_tex_reqs: Vec<(imgui_stream::CustomGuiTextureKey, (u32, u32))> =
                Vec::new();
            let mut collect_stream_textures = |commands: &[crate::imgui_stream::GuiCmd]| {
                for cmd in commands {
                    if let Some(tex) = cmd.texture.as_ref()
                        && tex.handle != 0
                    {
                        let key = tex.key();
                        if !active_tex_reqs.iter().any(|(k, _)| *k == key) {
                            let desired = (tex.width.clamp(16, 1024), tex.height.clamp(16, 1024));
                            active_tex_reqs.push((key, desired));
                            if active_tex_reqs.len() >= 128 {
                                break;
                            }
                        }
                    }
                }
            };
            for win in &self.state.custom_windows {
                if !self.layout.is_custom_window_visible(&win.window_id) {
                    continue;
                }
                collect_stream_textures(&win.stream.commands);
            }
            for stream in self.state.inspected_custom_gui.values() {
                if stream.has_custom_editor {
                    collect_stream_textures(&stream.commands);
                }
            }
            if let Some((_, stream)) = self.state.inspected_asset_custom_gui.as_ref()
                && stream.has_custom_editor
            {
                collect_stream_textures(&stream.commands);
            }
            for (key, desired) in &active_tex_reqs {
                let (handle, channel_mask, mip_level) = *key;
                let Some(tex_gen) = blitter.published_texture_generation(handle) else {
                    continue;
                };
                if let Some((target, cached_gen)) = self.custom_gui_textures.get(key)
                    && *cached_gen == tex_gen
                    && target.size == *desired
                {
                    self.state
                        .custom_gui_texture_ids
                        .insert(*key, target.egui_id);
                    continue;
                }
                let mut slot = self.custom_gui_textures.remove(key).map(|(t, _)| t);
                if let Some((view, sz, fmt, egui_id)) = Self::ensure_named_viewport_target(
                    renderer,
                    &mut slot,
                    "unbound editor custom gui texture",
                    device,
                    *desired,
                ) && blitter
                    .blit_published_texture(
                        encoder,
                        view,
                        sz,
                        fmt,
                        handle,
                        channel_mask,
                        u32::from(mip_level),
                    )
                    .is_some()
                {
                    self.state.custom_gui_texture_ids.insert(*key, egui_id);
                    if let Some(slot) = slot {
                        self.custom_gui_textures.insert(*key, (slot, tex_gen));
                    }
                } else if let Some(slot) = slot {
                    renderer.free_texture(&slot.egui_id);
                }
            }
            if self.custom_gui_textures.len() > 192
                || (active_tex_reqs.is_empty() && !self.custom_gui_textures.is_empty())
            {
                let stale_keys: Vec<imgui_stream::CustomGuiTextureKey> = self
                    .custom_gui_textures
                    .keys()
                    .copied()
                    .filter(|k| !active_tex_reqs.iter().any(|(ak, _)| ak == k))
                    .collect();
                for stale in stale_keys {
                    if let Some((target, _)) = self.custom_gui_textures.remove(&stale) {
                        renderer.free_texture(&target.egui_id);
                    }
                    self.state.custom_gui_texture_ids.remove(&stale);
                }
            }
        }
    }

    fn focused_window_wants_kb(&self) -> bool {
        if let Some((&sec_id, _)) = self
            .secondary_os_windows
            .iter()
            .find(|(_, win)| win.focused)
        {
            return self
                .window_wants_kb
                .get(&Some(sec_id))
                .copied()
                .unwrap_or(false);
        }
        if self.main_window_focused {
            return self
                .window_wants_kb
                .get(&None)
                .copied()
                .unwrap_or_else(|| self.ctx.egui_wants_keyboard_input());
        }
        self.window_wants_kb.values().any(|&v| v) || self.ctx.egui_wants_keyboard_input()
    }

    pub(super) fn game_viewport_size_px(&self, rect: egui::Rect, ppp: f32) -> (u32, u32) {
        self.state
            .active_game_fixed_resolution()
            .unwrap_or_else(|| compute_viewport_routing_rect(rect, ppp).1)
    }

    /// Effective swapchain VSync for the Editor window:
    /// - During active (unpaused) Play Mode, honors the Game View `VSync` toggle (default OFF,
    ///   matching Unity 6000.0 Editor so Game View shows uncapped profiling FPS independent of
    ///   `QualitySettings.vSyncCount`).
    /// - During Edit Mode or paused Play Mode, keeps VSync ON so the idle Editor GUI does not
    ///   spin the GPU at uncapped frame rates.
    pub(crate) fn effective_editor_vsync(&self) -> bool {
        if self.state.status.is_playing && !self.state.status.is_paused {
            self.state.game_vsync
        } else {
            true
        }
    }

    pub(crate) fn compute_viewport_routing(
        &self,
        ppp: f32,
        window_size: (u32, u32),
    ) -> OverlayViewportRouting {
        let modal_blocking = self.state.quick_search_open
            || self.state.add_component_open
            || self.state.object_picker.is_some()
            || self.state.document_prompt.is_some()
            || self.state.open_scene_modal_open
            || self.state.save_layout_modal.is_some()
            || self.state.exit_in_flight
            || self.prewarm_modal.should_display();

        let scene_dragging = self.state.active_viewport_kind == ActiveViewportKind::Scene
            && self.state.viewport_pointer_dragging;
        let game_dragging = self.state.active_viewport_kind == ActiveViewportKind::Game
            && self.state.viewport_pointer_dragging;
        let scene_pointer_active =
            scene_dragging || (!game_dragging && self.state.scene_viewport_hovered);
        let game_pointer_active =
            game_dragging || (!scene_dragging && self.state.game_viewport_hovered);

        // During Play Mode (and Paused Play Mode), hovering/dragging or focusing the Scene View
        // (while Game View is neither cursor-locked nor actively interacted with) routes input to
        // Scene View navigation/picking/gizmos without leaking into the running Game.
        let scene_owns_play_input = self.state.status.is_playing
            && !self.state.cursor_locked
            && !modal_blocking
            && self.state.scene_viewport_rect.is_some()
            && (scene_pointer_active
                || (self.state.scene_viewport_focused && !game_pointer_active));

        let scene_ppp = if self.scene_viewport_window.is_some()
            && self.scene_viewport_ppp.is_finite()
            && self.scene_viewport_ppp > 0.0
        {
            self.scene_viewport_ppp
        } else {
            ppp
        };
        let game_ppp = if self.game_viewport_window.is_some()
            && self.game_viewport_ppp.is_finite()
            && self.game_viewport_ppp > 0.0
        {
            self.game_viewport_ppp
        } else {
            ppp
        };

        let (pointer_rect, pointer_ppp, pointer_window) = if self.state.status.is_playing {
            if scene_owns_play_input {
                (
                    self.state.scene_viewport_rect,
                    scene_ppp,
                    self.scene_viewport_window,
                )
            } else if self.state.game_viewport_rect.is_some() {
                (
                    self.state.game_viewport_rect,
                    game_ppp,
                    self.game_viewport_window,
                )
            } else {
                (
                    self.state.scene_viewport_rect,
                    scene_ppp,
                    self.scene_viewport_window,
                )
            }
        } else {
            match self.state.active_viewport_kind {
                ActiveViewportKind::Scene => (
                    self.state.scene_viewport_rect,
                    scene_ppp,
                    self.scene_viewport_window,
                ),
                ActiveViewportKind::Game => (
                    self.state.game_viewport_rect,
                    game_ppp,
                    self.game_viewport_window,
                ),
            }
        };
        // Keep the running Game's screen resolution anchored to the Game viewport when visible so
        // hovering a side-by-side Scene View never resizes the playing game.
        let (size_rect, size_ppp) = if self.state.status.is_playing {
            if self.state.game_viewport_rect.is_some() {
                (self.state.game_viewport_rect, game_ppp)
            } else {
                (self.state.scene_viewport_rect, scene_ppp)
            }
        } else {
            (pointer_rect, pointer_ppp)
        };

        let vp_rect_px = pointer_rect.map(|r| compute_viewport_routing_rect(r, pointer_ppp).0);
        let game_size_is_primary = self.state.status.is_playing
            || self.state.active_viewport_kind == ActiveViewportKind::Game;
        let vp_size_px = if game_size_is_primary && self.state.game_viewport_rect.is_some() {
            let r = self.state.game_viewport_rect.expect("checked above");
            self.game_viewport_size_px(r, game_ppp)
        } else if let Some(r) = size_rect {
            compute_viewport_routing_rect(r, size_ppp).1
        } else {
            (window_size.0.max(64), window_size.1.max(64))
        };

        let pointer_in_vp = if self.state.status.is_playing {
            if scene_owns_play_input {
                scene_pointer_active
            } else {
                self.state.cursor_locked || game_pointer_active
            }
        } else {
            match self.state.active_viewport_kind {
                ActiveViewportKind::Scene => {
                    self.state.scene_viewport_hovered || self.state.viewport_pointer_dragging
                }
                ActiveViewportKind::Game => {
                    self.state.game_viewport_hovered || self.state.viewport_pointer_dragging
                }
            }
        };

        let wants_kb = self.focused_window_wants_kb();
        let pass_kb = !wants_kb
            && !modal_blocking
            && (self.state.status.is_playing
                || self.rmb_held
                || self.state.scene_viewport_hovered
                || self.state.scene_viewport_focused
                || self.state.game_viewport_focused);

        OverlayViewportRouting {
            viewport_rect_px: vp_rect_px,
            viewport_size_px: vp_size_px,
            viewport_window: pointer_window.map(SecondaryWindowId),
            pass_pointer_to_engine: pointer_in_vp && !modal_blocking,
            pass_keyboard_to_engine: pass_kb,
            pass_scroll_to_engine: pointer_in_vp && !modal_blocking,
            scene_view_input: scene_owns_play_input,
            // EditSession stops on the approved exit command. The overlay never exits early.
            quit_requested: false,
            vsync_override: Some(self.effective_editor_vsync()),
        }
    }

    pub(super) fn renderer(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
    ) -> egui_wgpu::Renderer {
        egui_wgpu::Renderer::new(
            device,
            surface_format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                dithering: false,
                predictable_texture_filtering: false,
            },
        )
    }

    pub(super) fn build_play_ui_cache_key(
        &self,
        target_size: (u32, u32),
        ppp: f32,
    ) -> PlayUiCacheKey {
        PlayUiCacheKey {
            target_size,
            ppp_bits: ppp.to_bits(),
            scene_tex_id: self.state.scene_viewport_texture_id,
            scene_tex_size: self.state.scene_viewport_texture_size,
            game_tex_id: self.state.game_viewport_texture_id,
            game_tex_size: self.state.game_viewport_texture_size,
            is_paused: self.state.status.is_paused,
            cursor_locked: self.state.cursor_locked,
            active_viewport_kind: self.state.active_viewport_kind,
            mutation_rev: self.state.last_seen_mutation_rev,
            inspector_rev: self.state.last_seen_inspector_rev,
            asset_rev: self.state.last_seen_asset_rev,
            hierarchy_rev: self.state.last_seen_hierarchy_rev,
            session_generation: self.state.last_seen_generation,
            hierarchy_cache_version: self.state.hierarchy_cache_version,
            assets_cache_version: self.state.assets_cache_version,
            console_last_seq: self.state.console_last_seq,
            console_counts: (
                self.state.console_counts.logs,
                self.state.console_counts.warnings,
                self.state.console_counts.errors,
                self.state.console_counts.exceptions,
            ),
            has_toast: self.state.status_toast.is_some(),
            pkg_upgrade_banner: (
                self.state.package_upgrade_banner.is_visible(),
                self.state.package_upgrade_banner.expanded,
            ),
            show_stats: self.state.game_show_stats,
        }
    }

    pub(super) fn paint_cached_frame(
        &mut self,
        queue: &wgpu::Queue,
        mut encoder: wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
    ) {
        let (Some(renderer), Some(cache)) = (self.renderer.as_mut(), self.play_ui_cache.as_ref())
        else {
            return;
        };
        {
            let clear = self.state.theme.bg;
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound editor egui pass (cached)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(clear.r()) / 255.0,
                            g: f64::from(clear.g()) / 255.0,
                            b: f64::from(clear.b()) / 255.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            renderer.render(&mut pass.forget_lifetime(), &cache.tris, &cache.screen_desc);
        }
        queue.submit([encoder.finish()]);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut encoder: wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        target_size: (u32, u32),
        mut full_output: egui::FullOutput,
        cache_out: Option<(PlayUiCacheKey, Instant, bool)>,
    ) {
        let pixels_per_point = full_output.pixels_per_point;
        let tris = self.ctx.tessellate(full_output.shapes, pixels_per_point);

        let screen_desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [target_size.0.max(1), target_size.1.max(1)],
            pixels_per_point,
        };

        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        for (id, deltas) in &full_output.textures_delta.set {
            for delta in deltas {
                renderer.update_texture(device, queue, *id, delta);
            }
        }
        let extra_cmds = renderer.update_buffers(device, queue, &mut encoder, &tris, &screen_desc);

        {
            let clear = self.state.theme.bg;
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound editor egui pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(clear.r()) / 255.0,
                            g: f64::from(clear.g()) / 255.0,
                            b: f64::from(clear.b()) / 255.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            renderer.render(&mut pass.forget_lifetime(), &tris, &screen_desc);
        }

        let mut submits = extra_cmds;
        submits.push(encoder.finish());
        queue.submit(submits);

        let had_freed_textures = !full_output.textures_delta.free.is_empty();
        for id in &full_output.textures_delta.free {
            renderer.free_texture(id);
        }
        full_output.textures_delta.clear();

        if !had_freed_textures && let Some((key, built_at, egui_requested_repaint)) = cache_out {
            self.play_ui_cache = Some(PlayUiRenderCache {
                key,
                tris,
                screen_desc,
                built_at,
                egui_requested_repaint,
            });
        } else if had_freed_textures {
            self.play_ui_cache = None;
        }
    }
}
