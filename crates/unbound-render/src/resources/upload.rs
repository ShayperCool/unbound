use super::compression::{block_format, is_etc_format, resolve_block_packet_for_device};
use super::formats::{
    FormatFallback, format_supports_storage_binding, integer_format, norm_format_caps,
    report_fallback, screen_ordered, texture_storage,
};
use super::sampler::{SamplerKey, TEX2D_ARRAY, depth_format_with_caps, depth_texture_usage};
use super::texels::{f32_to_f16, metal_packed_format, norm_texels};
use super::texture::{
    GpuTexture, NativeDepthResolve, create_sampled_view, gpu_mip_count, is_depth_only, view_usage,
};
use crate::protocol::{owned, texture_format};

/// Whether this device's native HAL backend can allocate non-block-multiple ETC2/EAC textures
/// with exact logical dimensions (`vkCreateImage`, `glTexStorage2D`/`glCompressedTexSubImage2D`,
/// or `MTLTextureDescriptor`), bypassing WebGPU's `wgpu_core` block-multiple validation check so
/// NPOT ETC2 sprites keep compressed VRAM storage and exact native `Repeat`/`ClampToEdge` wrapping.
fn supports_non_multiple_etc2(device: &wgpu::Device) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
    if unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }.is_some() {
        return true;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if unsafe { device.as_hal::<wgpu::hal::api::Gles>() }.is_some() {
        return true;
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    if unsafe { device.as_hal::<wgpu::hal::api::Metal>() }.is_some() {
        return true;
    }
    let _ = device;
    false
}

/// Validates that a 2D/array/cubemap non-block-multiple ETC2/EAC descriptor satisfies
/// `device.limits()` and mip-chain bounds before bypassing `wgpu_core` creation checks.
fn fits_non_multiple_etc2_limits(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    layers: u32,
    mip_count: u32,
) -> bool {
    let limits = device.limits();
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: layers,
    };
    let max_mips = size.max_mips(wgpu::TextureDimension::D2);
    width >= 1
        && height >= 1
        && layers >= 1
        && width <= limits.max_texture_dimension_2d
        && height <= limits.max_texture_dimension_2d
        && layers <= limits.max_texture_array_layers
        && mip_count >= 1
        && mip_count <= max_mips
}

/// Allocates a native non-block-multiple ETC2/EAC texture directly through `wgpu-hal` and wraps it
/// in an ordinary `wgpu::Texture` owned by `device`. Preserves exact logical `(width, height)`,
/// mip chain, `view_formats`, and native hardware `Repeat`/`ClampToEdge` wrap semantics.
fn create_native_non_multiple_compressed_texture(
    device: &wgpu::Device,
    desc: &wgpu::TextureDescriptor<'_>,
) -> Option<wgpu::Texture> {
    use wgpu::hal::Device as _;
    if desc.dimension != wgpu::TextureDimension::D2
        || desc.sample_count != 1
        || !fits_non_multiple_etc2_limits(
            device,
            desc.size.width,
            desc.size.height,
            desc.size.depth_or_array_layers,
            desc.mip_level_count,
        )
    {
        return None;
    }
    let mut hal_usage = wgpu::TextureUses::empty();
    hal_usage.set(
        wgpu::TextureUses::COPY_SRC,
        desc.usage.contains(wgpu::TextureUsages::COPY_SRC),
    );
    hal_usage.set(
        wgpu::TextureUses::COPY_DST,
        desc.usage.contains(wgpu::TextureUsages::COPY_DST),
    );
    hal_usage.set(
        wgpu::TextureUses::RESOURCE,
        desc.usage.contains(wgpu::TextureUsages::TEXTURE_BINDING),
    );
    let view_formats: Vec<wgpu::TextureFormat> = desc
        .view_formats
        .iter()
        .copied()
        .filter(|&f| f != desc.format)
        .collect();
    let hal_desc = wgpu::hal::TextureDescriptor {
        label: desc.label,
        size: desc.size,
        mip_level_count: desc.mip_level_count,
        sample_count: desc.sample_count,
        dimension: desc.dimension,
        format: desc.format,
        usage: hal_usage,
        memory_flags: wgpu::hal::MemoryFlags::empty(),
        view_formats,
    };

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "windows"))]
    if let Some(hal_dev) = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() } {
        if let Ok(hal_tex) = unsafe { hal_dev.create_texture(&hal_desc) } {
            return Some(unsafe {
                device.create_texture_from_hal::<wgpu::hal::api::Vulkan>(
                    hal_tex,
                    desc,
                    wgpu::TextureUses::UNINITIALIZED,
                )
            });
        }
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(hal_dev) = unsafe { device.as_hal::<wgpu::hal::api::Gles>() } {
        if let Ok(hal_tex) = unsafe { hal_dev.create_texture(&hal_desc) } {
            return Some(unsafe {
                device.create_texture_from_hal::<wgpu::hal::api::Gles>(
                    hal_tex,
                    desc,
                    wgpu::TextureUses::UNINITIALIZED,
                )
            });
        }
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    if let Some(hal_dev) = unsafe { device.as_hal::<wgpu::hal::api::Metal>() } {
        if let Ok(hal_tex) = unsafe { hal_dev.create_texture(&hal_desc) } {
            return Some(unsafe {
                device.create_texture_from_hal::<wgpu::hal::api::Metal>(
                    hal_tex,
                    desc,
                    wgpu::TextureUses::UNINITIALIZED,
                )
            });
        }
    }
    None
}

/// Multisample color storage is sampled only when bindTextureMS exposes the samples.
/// GL retains texture storage because native plugins access its texture name.
pub(super) fn multisample_color_usage(
    _device: &wgpu::Device,
    _bind_ms: bool,
) -> wgpu::TextureUsages {
    // SAFETY: only the backend identity is inspected while the device is alive.
    #[cfg(target_os = "linux")]
    if !_bind_ms && unsafe { _device.as_hal::<wgpu::hal::api::Vulkan>() }.is_some() {
        return wgpu::TextureUsages::RENDER_ATTACHMENT;
    }
    // Copied whole (a framebuffer fetch's copy of a multisampled target, its samples kept).
    wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST
}

pub fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    existing: Option<GpuTexture>,
    t: &owned::Texture,
    generation: u64,
) -> GpuTexture {
    let caps = norm_format_caps();
    upload_texture_with_options_inner(
        device,
        queue,
        existing,
        t,
        generation,
        false,
        caps.view_formats,
        false,
        true,
        &mut |desc| device.create_texture(desc),
    )
}

/// [`upload_texture`] whose texture and depth texture come from `allocate` (one whose memory
/// native plugins share, `executor::plugins`). Multisampled colors and depth copies are the
/// device's own.
pub fn upload_texture_with(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    existing: Option<GpuTexture>,
    t: &owned::Texture,
    generation: u64,
    allocate: &mut dyn FnMut(&wgpu::TextureDescriptor) -> wgpu::Texture,
) -> GpuTexture {
    upload_texture_with_packed(device, queue, existing, t, generation, false, allocate)
}

/// [`upload_texture_with`] with optional native 16-bit packed Metal target storage
/// (`DeviceConventions::native_metal_packed`).
pub fn upload_texture_with_packed(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    existing: Option<GpuTexture>,
    t: &owned::Texture,
    generation: u64,
    native_metal_packed: bool,
    allocate: &mut dyn FnMut(&wgpu::TextureDescriptor) -> wgpu::Texture,
) -> GpuTexture {
    let caps = norm_format_caps();
    upload_texture_with_options_inner(
        device,
        queue,
        existing,
        t,
        generation,
        native_metal_packed,
        caps.view_formats,
        false,
        false,
        allocate,
    )
}

/// Full texture upload entry point supporting both alternate sRGB texture views
/// (`view_formats == true`) and primary sRGB texture formats on downlevel adapters such as
/// OpenGL ES 3 (`view_formats == false`, `linear_color_space == true`).
#[allow(clippy::too_many_arguments)]
pub fn upload_texture_with_options(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    existing: Option<GpuTexture>,
    t: &owned::Texture,
    generation: u64,
    native_metal_packed: bool,
    view_formats_supported: bool,
    linear_color_space: bool,
    allocate: &mut dyn FnMut(&wgpu::TextureDescriptor) -> wgpu::Texture,
) -> GpuTexture {
    upload_texture_with_options_inner(
        device,
        queue,
        existing,
        t,
        generation,
        native_metal_packed,
        view_formats_supported,
        linear_color_space,
        true,
        allocate,
    )
}

#[allow(clippy::too_many_arguments)]
fn upload_texture_with_options_inner(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    existing: Option<GpuTexture>,
    t: &owned::Texture,
    generation: u64,
    native_metal_packed: bool,
    view_formats_supported: bool,
    linear_color_space: bool,
    use_hal_non_multiple_etc: bool,
    allocate: &mut dyn FnMut(&wgpu::TextureDescriptor) -> wgpu::Texture,
) -> GpuTexture {
    let _tex_scope =
        (!t.data.is_empty() || existing.is_none()).then(crate::stage_profile::scope_texture);
    // A packet without pixels only changes the sampler state: a block-compressed import (whose
    // managed side knows it by its pixels' format) keeps its format and blocks.
    let keep_compressed;
    let resolved;
    let t = match &existing {
        Some(e)
            if t.data.is_empty()
                && texture_format::block_compressed(e.format)
                && !texture_format::block_compressed(t.format) =>
        {
            keep_compressed = owned::Texture {
                format: e.format,
                ..t.clone()
            };
            &keep_compressed
        }
        _ if block_format(t.format).is_some() && !t.render_target => {
            let raw_w = t.width.max(1) as u32;
            let raw_h = t.height.max(1) as u32;
            let raw_layers = t.layers.max(1) as u32;
            let raw_mips = gpu_mip_count(raw_w, raw_h, raw_layers, t.dimension == 3, t.mip_count);
            let allow_non_multiple_etc = t.dimension != 3
                && supports_non_multiple_etc2(device)
                && fits_non_multiple_etc2_limits(device, raw_w, raw_h, raw_layers, raw_mips);
            resolved =
                resolve_block_packet_for_device(t, device.features(), allow_non_multiple_etc);
            resolved.as_ref().unwrap_or(t)
        }
        _ => t,
    };
    let width = t.width.max(1) as u32;
    let height = t.height.max(1) as u32;
    let render_target = t.render_target;
    let layers = t.layers.max(1) as u32;
    // A Texture3D: its layers are depth slices (mips shrink them too).
    let volume = t.dimension == 3;
    let mip_count = gpu_mip_count(width, height, layers, volume, t.mip_count);
    let caps = norm_format_caps();
    let samples = if render_target && !volume {
        caps.resolve_msaa_samples(t.samples)
    } else {
        1
    };
    // Integer targets cannot be resolved: they are drawn with one sample.
    let samples = if samples > 1 && integer_format(t.format).is_some() {
        report_fallback(
            t.format,
            &FormatFallback::Unsupported(format!(
                "integer targets cannot be resolved, so its {samples} samples are drawn as one"
            )),
        );
        1
    } else {
        samples
    };
    let cube = t.dimension == 4 && layers == 6 && width == height;
    // A CubemapArray: six faces per cube, sampled as a cube array.
    let cube_array = t.dimension == 6 && layers >= 6 && layers % 6 == 0 && width == height;
    // Float textures retain their component count and precision. Packed
    // 11/11/10 float targets (URP's HDR camera and bloom format) keep their own precision,
    // which shows in the rounding of every pass, where the device can draw into them (not
    // as storage textures).
    // Imported textures may come block-compressed (see `texture_storage`).
    let compressed = block_format(t.format).filter(|_| !render_target);
    let storage = texture_storage(t, samples, &caps);
    if let Some(fallback) = &storage.fallback {
        report_fallback(t.format, fallback);
    }
    let native_packed = if native_metal_packed && render_target && !t.random_write && t.packed != 0
    {
        metal_packed_format(t.packed)
    } else {
        wgpu::MetalPackedFormat::None
    };
    let screen_order_for_storage = t.screen_order
        && (!t.random_write
            || device
                .features()
                .contains(wgpu::Features::BGRA8UNORM_STORAGE));
    let (format, bytes_per_pixel) = if native_packed != wgpu::MetalPackedFormat::None {
        (wgpu::TextureFormat::Rg8Unorm, 2)
    } else {
        (
            screen_ordered(storage.format, screen_order_for_storage),
            storage.bytes_per_pixel,
        )
    };
    let depth_only = is_depth_only(t, render_target, samples, layers, volume);
    let effective_random_write = if t.random_write && !depth_only {
        if format_supports_storage_binding(format, device.features(), &caps) {
            true
        } else {
            report_fallback(
                t.format,
                &FormatFallback::Unsupported(format!(
                    "texture format {format:?} does not support writable storage (enableRandomWrite disabled)"
                )),
            );
            false
        }
    } else {
        t.random_write
    };
    let color = (t.format == 0 || texture_format::block_color(t.format))
        && native_packed == wgpu::MetalPackedFormat::None;
    let srgb_format = match compressed {
        Some(format) => format.add_srgb_suffix(),
        None if format == wgpu::TextureFormat::Bgra8Unorm => wgpu::TextureFormat::Bgra8UnormSrgb,
        None => wgpu::TextureFormat::Rgba8UnormSrgb,
    };
    let sampler_key = SamplerKey {
        filter: t.filter_mode,
        wrap_u: t.wrap_u,
        wrap_v: t.wrap_v,
        wrap_w: t.wrap_w,
        aniso: t.aniso_level,
        compare: 0,
        lod_bias_bits: 0,
        base_level_only: false,
    };
    let allow_srgb_view = color && !depth_only && view_formats_supported;
    let primary_srgb = color
        && !depth_only
        && !view_formats_supported
        && linear_color_space
        && !effective_random_write;
    let reuse = existing.filter(|e| {
        e.width == width
            && e.height == height
            && e.mip_count == mip_count
            && e.format == t.format
            && e.layers == layers
            && e.volume == volume
            && e.array == (t.dimension == TEX2D_ARRAY)
            && e.samples == samples
            && e.bind_ms == t.bind_ms
            && e.render_target == render_target
            && e.random_write == effective_random_write
            && e.screen_order == screen_order_for_storage
            && e.packed == t.packed
            && e.native_packed == native_packed
            && e.texture.format().is_srgb() == primary_srgb
            && e.depth_format()
                == (t.depth_bits != 0).then(|| depth_format_with_caps(device, t.depth_bits, &caps))
    });
    let mut preserve_bind_groups = false;
    let mut gpu = match reuse {
        Some(mut e) => {
            // In-place pixel updates (e.g. `Texture2D.Apply()`) write into the existing
            // `wgpu::Texture` without creating new views or changing sampler/format metadata.
            // Preserving `bind_groups` and `generation` avoids invalidating material bind groups
            // that already point at this texture's views.
            let same_bindings = e.sampler_key == sampler_key
                && e.depth_compare == t.depth_compare
                && e.logical == t.logical
                && e.blue_first == t.blue_first
                && !depth_only
                && !e.render_target;
            e.sampler_key = sampler_key;
            e.depth_compare = t.depth_compare;
            e.logical = t.logical;
            e.blue_first = t.blue_first;
            if same_bindings {
                preserve_bind_groups = true;
            } else {
                e.bind_groups = [None, None];
            }
            e
        }
        None => {
            // A single-sample depth-only render target (Shadowmap / Depth) draws through its depth
            // attachment alone; keep a 1x1 placeholder for `texture` instead of a full-size color
            // image, and create `depth_copy` lazily only when a shader reads it outside a depth slot.
            // Copies may read any texture (Graphics.CopyTexture).
            let mut usage = wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC;
            if (render_target && !depth_only) || t.format == texture_format::RGB16_SNORM {
                usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
            }
            if effective_random_write && !depth_only {
                usage |= wgpu::TextureUsages::STORAGE_BINDING;
            }
            let srgb_formats = [srgb_format];
            let view_formats: &[wgpu::TextureFormat] =
                if allow_srgb_view { &srgb_formats } else { &[] };
            let physical_format = if depth_only {
                wgpu::TextureFormat::Rgba8Unorm
            } else if primary_srgb {
                srgb_format
            } else {
                format
            };
            let color_desc = wgpu::TextureDescriptor {
                label: Some(if depth_only {
                    "unbound depth-only placeholder"
                } else {
                    "unbound texture"
                }),
                size: wgpu::Extent3d {
                    width: if depth_only { 1 } else { width },
                    height: if depth_only { 1 } else { height },
                    depth_or_array_layers: if depth_only { 1 } else { layers },
                },
                mip_level_count: if depth_only { 1 } else { mip_count },
                sample_count: 1,
                dimension: if volume && !depth_only {
                    wgpu::TextureDimension::D3
                } else {
                    wgpu::TextureDimension::D2
                },
                format: physical_format,
                usage,
                view_formats,
            };
            let needs_hal_non_multiple_etc = use_hal_non_multiple_etc
                && !depth_only
                && !render_target
                && !volume
                && compressed.is_some_and(|fmt| {
                    let (bw, bh) = fmt.block_dimensions();
                    is_etc_format(fmt) && (width % bw != 0 || height % bh != 0)
                });
            let texture = if !depth_only && native_packed != wgpu::MetalPackedFormat::None {
                device
                    .create_texture_metal_packed(&color_desc, native_packed)
                    .unwrap_or_else(|| allocate(&color_desc))
            } else if needs_hal_non_multiple_etc {
                create_native_non_multiple_compressed_texture(device, &color_desc)
                    .unwrap_or_else(|| allocate(&color_desc))
            } else {
                allocate(&color_desc)
            };
            // A borrowed allocation can have a different physical channel order.
            let srgb_format = texture.format().add_srgb_suffix();
            let view_dimension = if depth_only {
                None
            } else if cube {
                Some(wgpu::TextureViewDimension::Cube)
            } else if cube_array {
                Some(wgpu::TextureViewDimension::CubeArray)
            } else {
                None
            };
            let view = create_sampled_view(
                &texture,
                wgpu::TextureViewDescriptor {
                    dimension: view_dimension,
                    ..Default::default()
                },
                !depth_only && t.format == texture_format::ALPHA8,
            );
            let srgb_view = allow_srgb_view.then(|| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(srgb_format),
                    dimension: view_dimension,
                    usage: view_usage(&texture, Some(srgb_format)),
                    ..Default::default()
                })
            });
            let storage_views = if effective_random_write && !depth_only {
                (0..mip_count)
                    .map(|mip| {
                        texture.create_view(&wgpu::TextureViewDescriptor {
                            format: Some(format.remove_srgb_suffix()),
                            usage: Some(wgpu::TextureUsages::STORAGE_BINDING),
                            base_mip_level: mip,
                            mip_level_count: Some(1),
                            ..Default::default()
                        })
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let volume_targets = if volume && render_target && !depth_only {
                (0..mip_count)
                    .map(|mip| {
                        let descriptor = wgpu::TextureViewDescriptor {
                            dimension: Some(wgpu::TextureViewDimension::D3),
                            base_mip_level: mip,
                            mip_level_count: Some(1),
                            ..Default::default()
                        };
                        let raw = texture.create_view(&descriptor);
                        let srgb = allow_srgb_view.then(|| {
                            texture.create_view(&wgpu::TextureViewDescriptor {
                                format: Some(srgb_format),
                                usage: view_usage(&texture, Some(srgb_format)),
                                ..descriptor
                            })
                        });
                        (raw, srgb)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let depth_texture = (render_target && t.depth_bits != 0).then(|| {
                allocate(&wgpu::TextureDescriptor {
                    label: Some("unbound render texture depth"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: if volume { 1 } else { layers },
                    },
                    mip_level_count: if samples == 1 { mip_count } else { 1 },
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: depth_format_with_caps(device, t.depth_bits, &caps),
                    // Single-sample depth targets support whole-subresource depth copies
                    // (`Graphics.CopyTexture` / `CommandBuffer.CopyTexture`, tests/projects/depthrt);
                    // multisampled ones are read by the depth copy only.
                    usage: depth_texture_usage(samples),
                    view_formats: &[],
                })
            });
            // A layered target (cube, array) is drawn into a layer at a time: this is the first's.
            let depth = depth_texture.as_ref().map(|t| {
                t.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    mip_level_count: Some(1),
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            });
            let msaa = (samples > 1).then(|| {
                let msaa_desc = wgpu::TextureDescriptor {
                    label: Some("unbound render texture msaa"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format: physical_format,
                    // Vulkan needs sampled usage only when shaders access the samples.
                    // Keep GL storage as a texture for native plugin interop.
                    usage: multisample_color_usage(device, t.bind_ms),
                    view_formats,
                };
                let texture = if native_packed != wgpu::MetalPackedFormat::None {
                    device
                        .create_texture_metal_packed(&msaa_desc, native_packed)
                        .unwrap_or_else(|| device.create_texture(&msaa_desc))
                } else {
                    device.create_texture(&msaa_desc)
                };
                let raw = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let srgb = allow_srgb_view.then(|| {
                    texture.create_view(&wgpu::TextureViewDescriptor {
                        format: Some(texture.format().add_srgb_suffix()),
                        ..Default::default()
                    })
                });
                (raw, srgb)
            });
            // The physical padding channel is opaque even before the first draw. Initialize
            // once at allocation; subsequent draws mask alpha and clears keep it opaque.
            if t.format == texture_format::RGB16_SNORM {
                let mut encoder = device.create_command_encoder(&Default::default());
                for mip in 0..mip_count {
                    let slices = if volume {
                        (layers >> mip).max(1)
                    } else {
                        layers
                    };
                    for layer in 0..slices {
                        let view = texture.create_view(&wgpu::TextureViewDescriptor {
                            dimension: Some(if volume {
                                wgpu::TextureViewDimension::D3
                            } else {
                                wgpu::TextureViewDimension::D2
                            }),
                            base_mip_level: mip,
                            mip_level_count: Some(1),
                            base_array_layer: if volume { 0 } else { layer },
                            array_layer_count: if volume { None } else { Some(1) },
                            ..Default::default()
                        });
                        let msaa_view = msaa
                            .as_ref()
                            .filter(|_| mip == 0 && layer == 0)
                            .map(|m| &m.0);
                        let attachment = wgpu::RenderPassColorAttachment {
                            view: msaa_view.unwrap_or(&view),
                            depth_slice: volume.then_some(layer),
                            resolve_target: msaa_view.map(|_| &view),
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        };
                        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            color_attachments: &[Some(attachment)],
                            ..Default::default()
                        }));
                    }
                }
                queue.submit([encoder.finish()]);
            }
            // A multisampled depth buffer cannot be sampled as a texture.
            let depth_sample_dim = if cube {
                Some(wgpu::TextureViewDimension::Cube)
            } else if cube_array {
                Some(wgpu::TextureViewDimension::CubeArray)
            } else {
                None
            };
            let depth_sample = depth_texture.as_ref().filter(|_| samples == 1).map(|t| {
                t.create_view(&wgpu::TextureViewDescriptor {
                    aspect: wgpu::TextureAspect::DepthOnly,
                    dimension: depth_sample_dim,
                    ..Default::default()
                })
            });
            let depth_msaa = depth_texture.as_ref().filter(|_| samples > 1).map(|t| {
                t.create_view(&wgpu::TextureViewDescriptor {
                    aspect: wgpu::TextureAspect::DepthOnly,
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    mip_level_count: Some(1),
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            });
            // Created lazily by the executor (`fill_depth_copy` / `depth_element_view`) only when a
            // draw or dispatch samples the depth outside a depth/comparison slot.
            let depth_copy = None;
            let native_depth = (t.retain_resolve && !t.bind_ms && samples > 1 && layers == 1)
                .then(|| depth_texture.as_ref())
                .flatten()
                .map(|depth| {
                    let texture = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("unbound published native depth"),
                        size: depth.size(),
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: depth.format(),
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING
                            | wgpu::TextureUsages::COPY_SRC
                            | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    NativeDepthResolve {
                        view: texture.create_view(&Default::default()),
                        sample: texture.create_view(&wgpu::TextureViewDescriptor {
                            aspect: wgpu::TextureAspect::DepthOnly,
                            ..Default::default()
                        }),
                        group: None,
                    }
                });
            GpuTexture {
                texture,
                view,
                srgb_view,
                sampler_key,
                depth,
                depth_sample,
                depth_copy,
                depth_copy_dirty: false,
                depth_msaa,
                depth_only,
                depth_texture,
                msaa,
                samples,
                bind_ms: t.bind_ms,
                depth_compare: t.depth_compare,
                native_depth,
                layers,
                cube,
                cube_array,
                array: t.dimension == TEX2D_ARRAY,
                volume,
                volume_targets,
                color_target_views: Default::default(),
                depth_target_views: Default::default(),
                storage_views,
                width,
                height,
                logical: t.logical,
                screen_order: screen_order_for_storage,
                blue_first: t.blue_first,
                packed: t.packed,
                native_packed,
                format: t.format,
                mip_count,
                mip_base: 0,
                render_target,
                random_write: effective_random_write,
                auto_generate_mips: t.auto_generate_mips,
                defer_mips: t.defer_mips,
                alpha_only: t.format == 3,
                generation,
                bind_groups: [None, None],
            }
        }
    };
    if !preserve_bind_groups {
        gpu.generation = generation;
    }
    gpu.auto_generate_mips = t.auto_generate_mips;
    gpu.defer_mips = t.defer_mips;

    if let (false, Some(block)) = (t.data.is_empty(), compressed) {
        // Whole format-specific blocks, including padded small mip levels; a cubemap's faces
        // (an array's slices) one after another, each its chain of levels; a volume's levels
        // each with its depth slices.
        let (block_width, block_height) = block.block_dimensions();
        let block_bytes = block.block_copy_size(None).unwrap_or(16);
        let mut offset = 0usize;
        let images = if volume { 1 } else { layers };
        'faces: for layer in 0..images {
            for level in 0..mip_count {
                let bw = (width >> level).max(1).div_ceil(block_width);
                let bh = (height >> level).max(1).div_ceil(block_height);
                let depth = if volume { (layers >> level).max(1) } else { 1 };
                let len = (bw * bh * block_bytes * depth) as usize;
                if offset + len > t.data.len() {
                    tracing::warn!(
                        "compressed texture data is shorter than its {mip_count} mip levels"
                    );
                    break 'faces;
                }
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &gpu.texture,
                        mip_level: level,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &t.data[offset..offset + len],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bw * block_bytes),
                        rows_per_image: Some(bh),
                    },
                    wgpu::Extent3d {
                        width: bw * block_width,
                        height: bh * block_height,
                        depth_or_array_layers: depth,
                    },
                );
                offset += len;
            }
        }
    } else if !t.data.is_empty() {
        let source_bpp = match t.format {
            c if texture_format::float_data(c) => 16,
            c => texture_format::byte_texel(c),
        };
        let mut offset = 0usize;
        // A 3D texture's data is level by level, each level all its slices.
        let images = if volume { 1 } else { layers };
        'layers: for layer in 0..images {
            for level in 0..mip_count {
                let w = (width >> level).max(1);
                let h = (height >> level).max(1);
                let d = if volume { (layers >> level).max(1) } else { 1 };
                let len = (w * h * d) as usize * source_bpp;
                if offset + len > t.data.len() {
                    tracing::warn!(
                        "texture data is shorter than its {mip_count} mip levels ({} bytes)",
                        t.data.len()
                    );
                    break 'layers;
                }
                let src = &t.data[offset..offset + len];
                offset += len;
                let converted;
                let bytes: &[u8] = match t.format {
                    // Alpha8 keeps 1-byte R8Unorm storage (sampled as (0, 0, 0, a) via view
                    // swizzle); expand to RGBA8 only when falling back without R8/swizzle support.
                    texture_format::ALPHA8 if format == wgpu::TextureFormat::Rgba8Unorm => {
                        converted = src.iter().flat_map(|&a| [0, 0, 0, a]).collect::<Vec<u8>>();
                        &converted
                    }
                    // Kept as RGBA8 where the device has no R8/RG8 storage for this use.
                    texture_format::R8_UNORM | texture_format::RG8_UNORM
                        if format == wgpu::TextureFormat::Rgba8Unorm =>
                    {
                        let n = texture_format::byte_texel(t.format);
                        converted = src
                            .chunks_exact(n)
                            .flat_map(|p| [p[0], if n == 2 { p[1] } else { 0 }, 0, 255])
                            .collect::<Vec<u8>>();
                        &converted
                    }
                    // Normalized integers from floats, in the format the texture is stored in.
                    texture_format::RG16_UNORM..=texture_format::R16_UNORM
                    | texture_format::R8_SNORM..=texture_format::RGBA8_SNORM
                    | texture_format::R16_SNORM..=texture_format::RGB16_SNORM => {
                        let mut normalized = norm_texels(format, src);
                        if t.format == texture_format::RGB16_SNORM {
                            for p in normalized.chunks_exact_mut(8) {
                                p[6..8].copy_from_slice(&32767i16.to_le_bytes());
                            }
                        }
                        converted = normalized;
                        &converted
                    }
                    2 | 6 | 9..=12 => {
                        let channels = match format {
                            wgpu::TextureFormat::R16Float | wgpu::TextureFormat::R32Float => 1,
                            wgpu::TextureFormat::Rg16Float | wgpu::TextureFormat::Rg32Float => 2,
                            _ => 4,
                        };
                        let half = matches!(
                            format,
                            wgpu::TextureFormat::R16Float
                                | wgpu::TextureFormat::Rg16Float
                                | wgpu::TextureFormat::Rgba16Float
                        );
                        let mut data = Vec::with_capacity(
                            src.len() / 16 * channels * if half { 2 } else { 4 },
                        );
                        for pixel in src.chunks_exact(16) {
                            for c in pixel[..channels * 4].chunks_exact(4) {
                                if half {
                                    data.extend_from_slice(
                                        &f32_to_f16(f32::from_le_bytes(c.try_into().unwrap()))
                                            .to_le_bytes(),
                                    );
                                } else {
                                    data.extend_from_slice(c);
                                }
                            }
                        }
                        converted = data;
                        &converted
                    }
                    _ => src,
                };
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &gpu.texture,
                        mip_level: level,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: if volume { 0 } else { layer },
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytes,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(w * bytes_per_pixel),
                        rows_per_image: Some(h),
                    },
                    wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: d,
                    },
                );
            }
        }
    }
    gpu
}
