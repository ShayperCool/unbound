//! Screen swap ring, render target resolution, mip/packed target tracking, and pass creation.

use super::*;

/// The screen: 8-bit color like the Editor's game view (RGBA, or BGRA where the device stores it
/// so: `DeviceConventions::screen_format`), sRGB-encoded in Linear color space (draws encode,
/// samples decode, readbacks and copies see the stored bytes: measured, tests/projects/rtdepth
/// `target.screen.*.final` and `ctl.*`).
pub(super) struct ScreenTarget {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) texture: wgpu::Texture,
    /// The stored bytes (Gamma color space, GL.sRGBWrite off).
    pub(super) color: wgpu::TextureView,
    /// The bytes as sRGB-encoded colors (Linear color space).
    pub(super) srgb: wgpu::TextureView,
    /// Actual format of `srgb` (`format.add_srgb_suffix()` when `VIEW_FORMATS` is supported,
    /// otherwise `format` so render passes and pipelines agree on downlevel adapters).
    pub(super) srgb_format: wgpu::TextureFormat,
    /// The screen's depth: one buffer for every slot of the ring, so it lasts from frame to frame
    /// as the color does.
    pub(super) depth: wgpu::TextureView,
    /// That buffer's texture.
    pub(super) depth_texture: wgpu::Texture,
    /// Its depth, as `CopyDepth` samples it.
    pub(super) depth_sample: wgpu::TextureView,
}

impl ScreenTarget {
    pub(super) fn view(&self, color_space: i32) -> (&wgpu::TextureView, wgpu::TextureFormat) {
        if color_space == 1 {
            (&self.srgb, self.srgb_format)
        } else {
            (&self.color, self.texture.format())
        }
    }
}

impl UnityRenderer {
    /// The screen target of a ring slot, (re)created at the frame's size and color-space storage.
    pub(super) fn ensure_screen(&mut self, slot: usize) -> &ScreenTarget {
        let (width, height) = self.targets.screen_size;
        let base_format = self.gpu.conventions.screen_format();
        let format = if !self.gpu.view_formats_supported && self.targets.color_space == 1 {
            base_format.add_srgb_suffix()
        } else {
            base_format
        };
        let fits = self.targets.screens[slot].as_ref().is_some_and(|s| {
            s.width == width && s.height == height && s.texture.format() == format
        });
        if !fits {
            let size = wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            };
            let srgb_formats = [base_format.add_srgb_suffix()];
            let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("unbound screen"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: if self.gpu.view_formats_supported {
                    &srgb_formats
                } else {
                    &[]
                },
            });
            let color = texture.create_view(&Default::default());
            let (srgb, srgb_format) = if self.gpu.view_formats_supported {
                let srgb_fmt = base_format.add_srgb_suffix();
                (
                    texture.create_view(&wgpu::TextureViewDescriptor {
                        format: Some(srgb_fmt),
                        ..Default::default()
                    }),
                    srgb_fmt,
                )
            } else {
                (color.clone(), format)
            };
            // The other slots' depth when it has this size: the screen keeps its depth.
            let shared = self
                .targets
                .screens
                .iter()
                .flatten()
                .find(|s| s.width == width && s.height == height)
                .map(|s| {
                    (
                        s.depth.clone(),
                        s.depth_sample.clone(),
                        s.depth_texture.clone(),
                    )
                });
            let (depth, depth_sample, depth_texture) = shared.unwrap_or_else(|| {
                let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("unbound screen depth"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: DEPTH_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let sample = texture.create_view(&wgpu::TextureViewDescriptor {
                    aspect: wgpu::TextureAspect::DepthOnly,
                    ..Default::default()
                });
                (texture.create_view(&Default::default()), sample, texture)
            });
            self.targets.screens[slot] = Some(ScreenTarget {
                width,
                height,
                texture,
                color,
                srgb,
                srgb_format,
                depth,
                depth_sample,
                depth_texture,
            });
        }
        self.targets.screens[slot].as_ref().unwrap()
    }

    /// Whether a texture (0: the screen) is stored as the screen is: the screen and the render
    /// texture standing for it.
    pub(super) fn stored_as_screen(&self, texture: u64) -> bool {
        texture == 0 || texture == self.targets.screen_stand_in
    }

    /// Interns `key` into a compact `u32` ID (`1..`) stored on [`Target::format_id`].
    #[inline]
    pub(super) fn intern_target_format(&mut self, key: TargetFormatKey) -> u32 {
        if let Some(&id) = self.targets.target_format_ids.get(&key) {
            return id;
        }
        let next = (self.targets.target_format_ids.len() + 1) as u32;
        self.targets.target_format_ids.insert(key, next);
        next
    }

    /// The screen as a target, its bytes written as `color_space` encodes them.
    pub(super) fn screen_target(&mut self, color_space: i32) -> Arc<Target> {
        let s = self.ensure_screen(self.targets.screen_slot);
        let (color, format) = s.view(color_space);
        let mut target = Target {
            color: Some(color.clone()),
            depth_slice: None,
            resolve: None,
            samples: 1,
            depth: Some(s.depth.clone()),
            depth_format: Some(DEPTH_FORMAT),
            format: Some(format),
            alpha_one: false,
            width: s.width,
            height: s.height,
            subresource: (0, 0),
            screen: true,
            screen_like: true,
            extra: Vec::new(),
            texture: Some((s.texture.clone(), 0, 0)),
            auto_mips: false,
            defer_mips: None,
            packed: 0,
            native_packed: wgpu::MetalPackedFormat::None,
            color_bind_ms: false,
            color_plugin_shared: false,
            depth_bind_ms: false,
            depth_plugin_shared: false,
            cached_extra_formats: [None; 7],
            cached_packed_formats: [wgpu::MetalPackedFormat::None; 8],
            any_alpha_one: false,
            alpha_one_mask: 0,
            format_id: 0,
        };
        target.format_id = self.intern_target_format(target.format_key());
        Arc::new(target)
    }

    /// The target `SetTarget` names: the screen or a render texture.
    pub(super) fn refresh_has_global_shadow_buffer(&mut self) {
        self.shader_state.has_global_shadow_buffer = self.shader_state.shadow_buffer_count > 0
            && self.shader_state.global_buffers.values().any(|h| {
                self.resources
                    .buffers
                    .get(h)
                    .is_some_and(|b| b.shadow.is_some())
            });
    }

    pub(super) fn resolve_target(
        &mut self,
        color: u64,
        depth: u64,
        mip: i32,
        slice: i32,
    ) -> Option<Target> {
        // Stored as the screen is when its color or its depth is the screen's stand-in; a target
        // pairing the stand-in with another texture draws both as the stand-in is stored
        // (unmeasured: the Editor draws a screen camera into the screen itself).
        let stand_in = self.targets.screen_stand_in;
        let screen_like = stand_in != 0 && (color == stand_in || depth == stand_in);
        let other_depth = depth != 0 && depth != commands::NO_TEXTURE && depth != stand_in;
        if screen_like && (color != stand_in || other_depth) {
            self.warn_once(WarnKey::Tag(WarnKind::StandInMixed), || {
                "a target pairs the screen camera's target with another texture: both are drawn as the screen is stored (unmeasured)".into()
            });
        }
        // GL.sRGBWrite off: an sRGB target is bound as the plain format it is stored in.
        let space = if self.state.no_srgb_write {
            0
        } else {
            self.targets.color_space
        };
        let mut target = if color == commands::NO_TEXTURE {
            // A None target: draws and clears go nowhere.
            return None;
        } else if color == 0 {
            let screen_space = if self.state.gamma_framebuffer_srgb {
                1
            } else {
                space
            };
            (*self.screen_target(screen_space)).clone()
        } else {
            let color_plugin_shared = self.is_plugin_shared(color);
            let Some(t) = self
                .resources
                .textures
                .get_mut(&color)
                .filter(|t| t.render_target)
            else {
                self.warn_once(WarnKey::One(WarnKind::RtMissing, color), || {
                    format!("rendering into texture {color}, which is not a render target: skipped")
                });
                return None;
            };
            let layers = if t.volume {
                t.layers.checked_shr(mip.max(0) as u32).unwrap_or(0).max(1)
            } else {
                t.layers
            };
            if mip < 0 || mip as u32 >= t.mip_count || slice < 0 || slice as u32 >= layers {
                self.warn_once(
                    WarnKey::Three(WarnKind::RtSub, color, mip as u64, slice as u64),
                    || {
                    format!("render target {color}: mip {mip} / slice {slice} is out of range; draw skipped")
                });
                return None;
            }
            let mip = mip as u32;
            let layer = slice as u32;
            let depth_view = if let Some(d) = t
                .depth_texture
                .as_ref()
                .filter(|d| mip < d.mip_level_count())
            {
                let view = t
                    .depth_target_views
                    .entry((mip, layer))
                    .or_insert_with(|| {
                        d.create_view(&wgpu::TextureViewDescriptor {
                            dimension: Some(wgpu::TextureViewDimension::D2),
                            base_mip_level: mip,
                            mip_level_count: Some(1),
                            base_array_layer: layer,
                            array_layer_count: Some(1),
                            ..Default::default()
                        })
                    })
                    .clone();
                Some(view)
            } else {
                None
            };
            if t.depth_only && depth_view.is_none() {
                self.warn_once(WarnKey::Two(WarnKind::RtDepthOnly, color, mip as u64), || {
                    format!("render target {color} is depth-only and has no depth at mip {mip}: draw skipped")
                });
                return None;
            }
            if t.depth_only {
                Target {
                    color: None,
                    depth_slice: None,
                    resolve: None,
                    samples: 1,
                    depth_format: t.depth_format(),
                    depth: depth_view,
                    format: None,
                    alpha_one: false,
                    width: (t.width >> mip).max(1),
                    height: (t.height >> mip).max(1),
                    subresource: (layer, mip),
                    screen: false,
                    screen_like,
                    extra: Vec::new(),
                    texture: None,
                    auto_mips: false,
                    defer_mips: None,
                    packed: 0,
                    native_packed: wgpu::MetalPackedFormat::None,
                    color_bind_ms: false,
                    color_plugin_shared: false,
                    depth_bind_ms: t.bind_ms,
                    depth_plugin_shared: color_plugin_shared,
                    cached_extra_formats: [None; 7],
                    cached_packed_formats: [wgpu::MetalPackedFormat::None; 8],
                    any_alpha_one: false,
                    alpha_one_mask: 0,
                    format_id: 0,
                }
            } else {
                let target_fmt = t.target_format(space);
                let view = if t.volume {
                    let (raw, srgb) = &t.volume_targets[mip as usize];
                    if space == 1 {
                        srgb.as_ref().unwrap_or(raw)
                    } else {
                        raw
                    }
                    .clone()
                } else {
                    let tex = &t.texture;
                    t.color_target_views
                        .entry((mip, layer, space))
                        .or_insert_with(|| {
                            tex.create_view(&wgpu::TextureViewDescriptor {
                                format: Some(target_fmt),
                                usage: resources::view_usage(tex, Some(target_fmt)),
                                dimension: Some(wgpu::TextureViewDimension::D2),
                                base_mip_level: mip,
                                mip_level_count: Some(1),
                                base_array_layer: layer,
                                array_layer_count: Some(1),
                                ..Default::default()
                            })
                        })
                        .clone()
                };
                let (color_view, resolve, samples) = match &t.msaa {
                    Some((raw, srgb)) if mip == 0 => {
                        let samples = match (srgb, space) {
                            (Some(srgb), 1) => srgb.clone(),
                            _ => raw.clone(),
                        };
                        (samples, Some(view), t.samples)
                    }
                    _ => (view, None, 1),
                };
                let generate_mips = t.auto_generate_mips
                    && mip == 0
                    && t.mip_count > 1
                    && !resources::is_integer(t.texture.format());
                let has_depth = depth_view.is_some();
                Target {
                    color: Some(color_view),
                    depth_slice: t.volume.then_some(layer),
                    resolve,
                    samples,
                    depth_format: depth_view.as_ref().and(t.depth_format()),
                    depth: depth_view,
                    format: Some(t.target_format(space)),
                    alpha_one: t.format == texture_format::RGB16_SNORM,
                    width: (t.width >> mip).max(1),
                    height: (t.height >> mip).max(1),
                    subresource: (layer, mip),
                    screen: false,
                    screen_like,
                    extra: Vec::new(),
                    texture: Some((t.texture.clone(), layer, mip)),
                    auto_mips: generate_mips && !t.defer_mips,
                    defer_mips: (generate_mips && t.defer_mips)
                        .then_some((t.target_format(self.targets.color_space), t.native_packed)),
                    packed: t.packed,
                    native_packed: t.native_packed,
                    color_bind_ms: t.bind_ms,
                    color_plugin_shared,
                    depth_bind_ms: has_depth && t.bind_ms,
                    depth_plugin_shared: has_depth && color_plugin_shared,
                    cached_extra_formats: [None; 7],
                    cached_packed_formats: {
                        let mut p = [wgpu::MetalPackedFormat::None; 8];
                        p[0] = t.native_packed;
                        p
                    },
                    any_alpha_one: t.format == texture_format::RGB16_SNORM,
                    alpha_one_mask: u8::from(t.format == texture_format::RGB16_SNORM),
                    format_id: 0,
                }
            }
        };
        if depth == commands::NO_TEXTURE {
            target.depth = None;
            target.depth_format = None;
            target.depth_bind_ms = false;
            target.depth_plugin_shared = false;
        } else if depth != 0 && depth != color {
            let depth_plugin_shared = self.is_plugin_shared(depth);
            let separate = self
                .resources
                .textures
                .get(&depth)
                .and_then(|d| Some((d.depth.clone()?, d.depth_format()?, d.bind_ms)));
            target.depth_format = separate.as_ref().map(|(_, format, _)| *format);
            target.depth_bind_ms = separate.as_ref().is_some_and(|(_, _, bind_ms)| *bind_ms);
            target.depth_plugin_shared = separate.is_some() && depth_plugin_shared;
            target.depth = separate.map(|(view, _, _)| view);
        }
        if target.color.is_none() && target.depth.is_none() {
            // A depth-only target paired with no depth (or a texture without one): nothing to
            // draw into (unmeasured).
            self.warn_once(WarnKey::Two(WarnKind::RtNoAttachment, color, depth), || {
                format!("depth-only render target {color} is bound without a depth buffer: draws and clears skipped")
            });
            return None;
        }
        target.format_id = self.intern_target_format(target.format_key());
        Some(target)
    }

    /// Resolves a primary target plus any MRT `extra` attachments into one [`Target`].
    pub(super) fn resolve_target_with_extras(
        &mut self,
        color: u64,
        depth: u64,
        mip: i32,
        slice: i32,
        extra: &[u64],
    ) -> Option<Target> {
        let mut resolved_target = self.resolve_target(color, depth, mip, slice);
        let stand_in = self.targets.screen_stand_in;
        if stand_in != 0 && color != stand_in && extra.contains(&stand_in) {
            self.warn_once(WarnKey::Tag(WarnKind::StandInExtra), || {
                "the screen camera's target is a further color of a target: it is drawn as the first color is stored (unmeasured)".into()
            });
        }
        let size = resolved_target
            .as_ref()
            .map(|t| (t.width, t.height, t.samples));
        if let Some((width, height, samples)) = size.filter(|_| !extra.is_empty()) {
            let limits = self.gpu.device.limits();
            let max_attachments = limits.max_color_attachments as usize;
            let max_bytes = limits.max_color_attachment_bytes_per_sample;
            let mut used_bytes = resolved_target
                .as_ref()
                .and_then(|t| t.format)
                .and_then(|f| f.target_pixel_byte_cost())
                .unwrap_or(0);
            let mut further = Vec::new();
            for e in extra {
                if 1 + further.len() >= max_attachments {
                    self.warn_once(WarnKey::One(WarnKind::MrtSize, *e), || {
                        format!("render target {e} exceeds device max_color_attachments ({max_attachments}): not bound")
                    });
                    break;
                }
                let Some(t) = self.resolve_target(*e, commands::NO_TEXTURE, mip, slice) else {
                    continue;
                };
                if t.width != width || t.height != height || t.samples != samples {
                    self.warn_once(WarnKey::One(WarnKind::MrtSize, *e), || {
                        format!("render target {e} differs in size or samples from the first color: not bound")
                    });
                    continue;
                }
                let (Some(color_view), Some(format)) = (t.color, t.format) else {
                    continue;
                };
                let align = format.target_component_alignment().unwrap_or(1).max(1);
                let cost = format.target_pixel_byte_cost().unwrap_or(0);
                let next_bytes = used_bytes.next_multiple_of(align).saturating_add(cost);
                if next_bytes > max_bytes {
                    self.warn_once(WarnKey::One(WarnKind::MrtSize, *e), || {
                        format!("render target {e} ({format:?}) would use {next_bytes} bytes/sample exceeding device limit {max_bytes}: not bound")
                    });
                    break;
                }
                used_bytes = next_bytes;
                further.push(ExtraColor {
                    color: color_view,
                    depth_slice: t.depth_slice,
                    resolve: t.resolve,
                    format,
                    alpha_one: t.alpha_one,
                    texture: t.texture,
                    auto_mips: t.auto_mips,
                    defer_mips: t.defer_mips,
                    packed: t.packed,
                    native_packed: t.native_packed,
                    color_bind_ms: t.color_bind_ms,
                    color_plugin_shared: t.color_plugin_shared,
                });
            }
            let fmt_key = {
                let target = resolved_target.as_mut().unwrap();
                target.extra = further;
                target.refresh_cached_formats();
                target.format_key()
            };
            resolved_target.as_mut().unwrap().format_id = self.intern_target_format(fmt_key);
        }
        resolved_target
    }

    /// Whether a target command keeps the same framebuffer attachments.
    pub(super) fn same_target(
        &self,
        color: u64,
        depth: u64,
        mip: i32,
        slice: i32,
        extra: &[u64],
    ) -> bool {
        self.targets.target_handles == (color, depth)
            && self.state.target.as_ref().is_some_and(|target| {
                target.subresource == (slice.max(0) as u32, mip.max(0) as u32)
                    && target.extra.len() == extra.len()
                    && target.extra.iter().zip(extra).all(|(bound, handle)| {
                        bound
                            .texture
                            .as_ref()
                            .zip(self.resources.textures.get(handle))
                            .is_some_and(|((texture, _, _), resource)| *texture == resource.texture)
                    })
            })
    }

    /// Pending automatic updates become visible when drawing prepares new attachments,
    /// including a new slice of a volume (renderapi volumeMore.* and volumeAuto.*).
    pub(super) fn process_mips(&mut self, operations: &mut Vec<Op>) {
        for (texture, (format, packed)) in self.targets.pending_mips.drain() {
            self.batch.pending_texture_storage.insert(texture.clone());
            let layers = texture.depth_or_array_layers();
            operations.push(Op::Mips(texture, format, packed, layers));
        }
    }

    pub(super) fn defer_target_mips(&mut self) {
        let Some(target) = self.state.target.as_ref() else {
            return;
        };
        for (format, image) in std::iter::once((target.defer_mips, &target.texture)).chain(
            target
                .extra
                .iter()
                .map(|extra| (extra.defer_mips, &extra.texture)),
        ) {
            if let (Some(format), Some((texture, _, _))) = (format, image) {
                self.targets.pending_mips.insert(texture.clone(), format);
            }
        }
    }

    /// A packed target's level drawn into is packed again before anything reads it: before
    /// other attachments are prepared, a copy, and the end of each submission's work.
    pub(super) fn mark_packed(&mut self, target: &Target) {
        let size = wgpu::Extent3d {
            width: target.width,
            height: target.height,
            depth_or_array_layers: 1,
        };
        let colors = std::iter::once((target.packed, target.native_packed, &target.texture)).chain(
            target
                .extra
                .iter()
                .map(|e| (e.packed, e.native_packed, &e.texture)),
        );
        for (packed, native_packed, image) in colors {
            if native_packed != wgpu::MetalPackedFormat::None {
                continue;
            }
            let kind = match packed {
                owned::PACKED_565 => CopyKind::Packed565,
                owned::PACKED_5551 => CopyKind::Packed5551,
                owned::PACKED_4444 => CopyKind::Packed4444,
                _ => continue,
            };
            let Some((texture, layer, level)) = image else {
                continue;
            };
            if texture.format() != wgpu::TextureFormat::Rgba8Unorm {
                self.warn_once(WarnKey::Format(WarnKind::PackedFormat, texture.format()), || {
                    "a packed render target is not stored as linear RGBA8: its channel bits are not kept".into()
                });
                continue;
            }
            self.targets
                .pending_packed
                .insert((texture.clone(), *level, *layer), (size, kind));
        }
    }

    /// Each pending packed level drawn again in its channels' bits (`PACKED_TEXELS_WGSL`).
    pub(super) fn process_packed(&mut self, operations: &mut Vec<Op>) {
        for ((texture, mip, layer), (size, kind)) in self.targets.pending_packed.drain() {
            let origin = wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            };
            operations.push(Op::Copy(Copy {
                channels: Some(ChannelCopy {
                    source: texture.create_view(&wgpu::TextureViewDescriptor {
                        label: Some("unbound packed texels"),
                        dimension: Some(wgpu::TextureViewDimension::D2),
                        base_mip_level: mip,
                        mip_level_count: Some(1),
                        base_array_layer: layer,
                        array_layer_count: Some(1),
                        ..Default::default()
                    }),
                    size,
                    transfer: ChannelTransfer::Storage(kind),
                }),
                source: texture.clone(),
                source_mip: mip,
                source_origin: origin,
                destination: texture,
                destination_mip: mip,
                destination_origin: origin,
                size,
            }));
        }
    }

    pub(super) fn prepare_framebuffer(&mut self, operations: &mut Vec<Op>) {
        if self.targets.framebuffer_dirty {
            self.process_packed(operations);
            self.process_mips(operations);
            self.defer_target_mips();
            self.targets.framebuffer_dirty = false;
        }
    }

    pub(super) fn new_pass(&mut self, target: Arc<Target>) -> Pass {
        self.mark_packed(&target);
        if target.auto_mips
            && let Some((texture, _, _)) = &target.texture
        {
            self.batch.pending_texture_storage.insert(texture.clone());
        }
        for extra in &target.extra {
            if extra.auto_mips
                && let Some((texture, _, _)) = &extra.texture
            {
                self.batch.pending_texture_storage.insert(texture.clone());
            }
        }
        // Vulkan publishes both aspects after ordinary attachment writes. OpenGL retains its
        // published image until a clear, shader read or explicit self-resolve.
        #[cfg(target_os = "linux")]
        let native_depth = if self.gpu.vulkan_plugins.is_some() {
            let handle = if self.targets.target_handles.1 == 0 {
                self.targets.target_handles.0
            } else {
                self.targets.target_handles.1
            };
            self.native_depth_publication(handle).filter(|r| {
                r.native.is_some()
                    && target
                        .depth
                        .as_ref()
                        .is_some_and(|d| d.texture() == r.source.texture())
            })
        } else {
            None
        };
        #[cfg(not(target_os = "linux"))]
        let native_depth = None;
        let mut pass = Pass {
            native_depth,
            target,
            seed: None,
            color_load: wgpu::LoadOp::Load,
            extra_color_loads: ExtraColorLoads::new(),
            depth_clear: None,
            items: self.batch.pass_item_pool.pop_front().unwrap_or_default(),
            args: Vec::new(),
            windows: Vec::new(),
            writes_buffers: false,
            writes_depth: false,
            writes_stencil: false,
            msaa_marked: false,
            depth_marked: false,
        };
        if pass.target.screen {
            if !self.targets.screen_touched {
                // The frame's screen starts as the previous frame left it, color and depth (the
                // depth buffer is the ring's): the Editor's Game view keeps them, so a first camera
                // that clears only depth, or nothing, draws over the last frame (Manual, Camera:
                // Don't Clear; measured: tests/projects/camerastack *.first.*). The first frame and
                // a new size start transparent black (tests/projects/screenread).
                pass.seed = self.previous_screen();
                if pass.seed.is_none() {
                    pass.color_load = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
                    pass.depth_clear = Some((self.gpu.conventions.depth(1.0), 0));
                }
            }
            self.targets.screen_touched = true;
            self.targets.screen_in_pending_batch = true;
        }
        pass
    }

    /// The previous frame's screen texture, when it has the current screen's size.
    pub(super) fn previous_screen(&self) -> Option<wgpu::Texture> {
        let previous = self.targets.prev_screen_slot.unwrap_or_else(|| {
            (self.targets.screen_slot + self.targets.screens.len() - 1) % self.targets.screens.len()
        });
        let (width, height) = self.targets.screen_size;
        self.targets.screens[previous]
            .as_ref()
            .filter(|s| s.width == width && s.height == height && self.frame.frame_number > 1)
            .map(|s| s.texture.clone())
    }
}
