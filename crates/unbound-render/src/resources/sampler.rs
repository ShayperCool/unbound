use super::formats::{NormFormatCaps, norm_format_caps};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SamplerKey {
    pub filter: i32,
    pub wrap_u: i32,
    pub wrap_v: i32,
    /// Along W (a Texture3D's depth); the default samplers repeat there.
    pub wrap_w: i32,
    pub aniso: i32,
    /// A comparison function (Unity's CompareFunction; 0: none), or STORED_DEPTH.
    pub compare: i32,
    /// Native sampler LOD bias, as bits so cache identity includes its exact value.
    pub lod_bias_bits: u32,
    /// A measured external cube sampler reads level zero without restricting image queries.
    pub base_level_only: bool,
}

impl SamplerKey {
    /// The bilinear, clamped state of samplers that are no texture's (Unity's grab textures and
    /// render targets' defaults).
    pub const LINEAR_CLAMP: SamplerKey = SamplerKey {
        filter: 1,
        wrap_u: 1,
        wrap_v: 1,
        wrap_w: 0,
        aniso: 1,
        compare: 0,
        lod_bias_bits: 0,
        base_level_only: false,
    };

    /// The state an inline sampler's name spells: its filter, its wrap mode along each axis
    /// and its anisotropic level.
    pub fn inline(state: unbound_shaders::InlineSampler) -> SamplerKey {
        let [wrap_u, wrap_v, wrap_w] = state.wrap;
        SamplerKey {
            filter: state.filter,
            wrap_u,
            wrap_v,
            wrap_w,
            aniso: state.aniso,
            ..SamplerKey::LINEAR_CLAMP
        }
    }
}

/// Internal sampler mode: a shader declares a comparison while native texture state reads depth.
pub const STORED_DEPTH: i32 = -1;

/// PCI vendor ID of NVIDIA.
pub(super) const NVIDIA_VENDOR_ID: u32 = 0x10de;

/// Whether the device reads stored depth through a declared comparison binding: the native
/// sampler opt-in vendor/wgpu-sampler accepts on NVIDIA OpenGL and Vulkan alone (its
/// `native-depth-state.patch`, whose Core validation this mirrors: change both together), where
/// it was measured. On Metal a comparison binding always compares, matching the Unity 6000.0.71f1
/// macOS Editor (`tests/projects/shadowsampling/Reference/unity-6000.0.71f1/metal.jsonl`); on
/// other unmeasured drivers it also compares instead of making a sampler the device refuses.
pub fn stored_depth_reads(info: &wgpu::AdapterInfo) -> bool {
    info.vendor == NVIDIA_VENDOR_ID
        && matches!(info.backend, wgpu::Backend::Gl | wgpu::Backend::Vulkan)
}

/// Whether comparing through a declared comparison binding when texture state disables comparison
/// is an unmeasured fallback that should warn once. NVIDIA OpenGL Core and Vulkan read stored
/// depth; Metal compares as the Unity 6000.0.71f1 macOS Editor does
/// (`tests/projects/shadowsampling/Reference/unity-6000.0.71f1/metal.jsonl`).
pub fn warns_stored_depth_fallback(info: &wgpu::AdapterInfo) -> bool {
    !stored_depth_reads(info) && info.backend != wgpu::Backend::Metal
}

/// What an unmeasured device without stored-depth reads ([`warns_stored_depth_fallback`]) does
/// instead, warned once.
pub fn stored_depth_warning() -> String {
    "a shader samples a depth texture through a comparison sampler while the texture turns \
     comparison off (RenderTexture.depthCompareMode / shadowSamplingMode): this device compares \
     instead of reading stored depth (stored-depth reads measured only on NVIDIA OpenGL Core and \
     Vulkan; Metal compares as in the macOS Editor)"
        .to_string()
}

/// Texture-owned state controls graphics comparisons; measured OpenGL compute state remains separate.
pub fn depth_comparison_mode(state: Option<bool>, inline: bool, texture_state: bool) -> i32 {
    if state == Some(false) && !inline && texture_state {
        STORED_DEPTH
    } else {
        4
    }
}

/// Whether comparison samplers use Unity 6000.0 Vulkan's strict `Greater` instead of
/// `GreaterEqual`.
///
/// Only true when the release family's rendering rules are measured (`rendering_measured`),
/// the active graphics conventions are `GraphicsDevice::Vulkan`, and the underlying GPU backend
/// is `wgpu::Backend::Vulkan`. When wgpu's GL/GLES3 backend (`wgpu::Backend::Gl`) runs with
/// `GraphicsDevice::Vulkan` reversed-Z shader/clip conventions (Android GLES3), inclusive
/// `GreaterEqual` (`GL_GEQUAL`) is used so cleared far-plane texels (`0.0`) compare lit
/// (`0.0 >= 0.0`), matching OpenGL ES 3.0's inclusive `GL_LEQUAL` comparison.
pub fn uses_vulkan_strict_shadow_compare(
    rendering_measured: bool,
    device: unbound_graphics::GraphicsDevice,
    backend: wgpu::Backend,
) -> bool {
    rendering_measured
        && device == unbound_graphics::GraphicsDevice::Vulkan
        && backend == wgpu::Backend::Vulkan
}

/// Shadow comparison function for a sampler key on the active graphics device.
/// On Unity 6000.0 reversed-Z Vulkan (`wgpu::Backend::Vulkan`), comparison samplers (both
/// graphics and compute) use strict `Greater` rather than `GreaterEqual`, whereas OpenGL Core
/// uses `LessEqual`, Metal reversed-Z uses `GreaterEqual`, and GL/GLES3 running with Vulkan
/// reversed-Z conventions uses `GreaterEqual` (matches the Unity 6000.0.71f1 Editor on Linux
/// OpenGL Core, Linux Vulkan, and macOS arm64 Metal, tests/projects/lighting
/// `shadow_compare_eq`). Unmeasured release families keep `mirror_compare` (`GreaterEqual` when
/// reversed-Z).
pub fn sampler_compare_function(
    compare: i32,
    reversed_z: bool,
    vulkan_strict_greater: bool,
) -> Option<wgpu::CompareFunction> {
    compare_function(if compare == STORED_DEPTH {
        4
    } else if reversed_z {
        if compare == 4 && vulkan_strict_greater {
            5
        } else {
            i32::from(crate::device::mirror_compare(compare as u8))
        }
    } else {
        compare
    })
}

/// A sampler of the key's state. A comparison compares in the device's depth direction: Unity
/// mirrors the (shadow) compare function with a reversed depth buffer.
pub fn create_sampler(
    device: &wgpu::Device,
    key: SamplerKey,
    reversed_z: bool,
    vulkan_strict_greater: bool,
) -> wgpu::Sampler {
    let wrap = |w: i32| match w {
        1 => wgpu::AddressMode::ClampToEdge,
        2 | 3 => wgpu::AddressMode::MirrorRepeat,
        _ => wgpu::AddressMode::Repeat,
    };
    let (mag, mip) = match key.filter {
        0 => (wgpu::FilterMode::Nearest, wgpu::MipmapFilterMode::Nearest),
        1 => (wgpu::FilterMode::Linear, wgpu::MipmapFilterMode::Nearest),
        _ => (wgpu::FilterMode::Linear, wgpu::MipmapFilterMode::Linear),
    };
    let aniso = if key.filter >= 1 {
        key.aniso.clamp(1, 16) as u16
    } else {
        1
    };
    let native_nearest = aniso > 1
        && mip == wgpu::MipmapFilterMode::Nearest
        && device.native_sampler_anisotropic_nearest_mip();
    // Vulkan, desktop OpenGL, and Metal preserve Unity's bilinear nearest-mip choice with
    // anisotropy (matches Unity 6000.0.71f1, tests/projects/samplerbias and terraininstanced).
    // Keep the linear-mip fallback on backends where that native opt-in is unsupported.
    let mip = if aniso > 1 && !native_nearest {
        wgpu::MipmapFilterMode::Linear
    } else {
        mip
    };
    let mut descriptor = wgpu::SamplerDescriptor {
        label: Some("unbound texture sampler"),
        address_mode_u: wrap(key.wrap_u),
        address_mode_v: wrap(key.wrap_v),
        address_mode_w: wrap(key.wrap_w),
        mag_filter: mag,
        min_filter: mag,
        mipmap_filter: mip,
        anisotropy_clamp: aniso,
        compare: sampler_compare_function(key.compare, reversed_z, vulkan_strict_greater),
        ..Default::default()
    };
    if key.base_level_only {
        descriptor.lod_max_clamp = 0.0;
    }
    let bias = f32::from_bits(key.lod_bias_bits);
    let native_mirror_clamp = device.native_sampler_mirror_clamp() == Some(true);
    let mirror_once = [key.wrap_u, key.wrap_v, key.wrap_w].contains(&3);
    if mirror_once && !native_mirror_clamp {
        static WARNED: std::sync::Once = std::sync::Once::new();
        WARNED.call_once(|| {
            tracing::warn!(
                "Unbound: TextureWrapMode.MirrorOnce samples as Mirror: this graphics device offers no mirror-clamp-to-edge addressing"
            )
        });
    }
    let mirror_clamp =
        [key.wrap_u, key.wrap_v, key.wrap_w].map(|mode| mode == 3 && native_mirror_clamp);
    if bias == 0.0
        && !native_nearest
        && !mirror_clamp.contains(&true)
        && key.compare != STORED_DEPTH
    {
        device.create_sampler(&descriptor)
    } else {
        device
            .create_sampler_with_texture_comparison(
                &descriptor,
                bias,
                mirror_clamp,
                key.compare == STORED_DEPTH,
            )
            .expect("the texture's native sampler options require a supported graphics device")
    }
}

/// Unity's CompareFunction (0 disabled) as wgpu's.
pub fn compare_function(f: i32) -> Option<wgpu::CompareFunction> {
    Some(match f {
        1 => wgpu::CompareFunction::Never,
        2 => wgpu::CompareFunction::Less,
        3 => wgpu::CompareFunction::Equal,
        4 => wgpu::CompareFunction::LessEqual,
        5 => wgpu::CompareFunction::Greater,
        6 => wgpu::CompareFunction::NotEqual,
        7 => wgpu::CompareFunction::GreaterEqual,
        8 => wgpu::CompareFunction::Always,
        _ => return None,
    })
}

/// Whether a depth copy a draw samples outside a comparison holds the depth in red, green and
/// blue (alpha 1) rather than in red alone: what sampling a depth texture reads on the run's
/// graphics device (`GraphicsDevice::depth_sample_fills_color`). The copy's own channels give
/// it, since wgpu views have no channel swizzle.
pub fn depth_copy_fills_color() -> bool {
    unbound_graphics::current_device().depth_sample_fills_color()
}

/// Whether a depth copy has the four channels of a [`depth_copy_fills_color`] copy.
pub fn filled_depth_copy(format: wgpu::TextureFormat) -> bool {
    matches!(
        format,
        wgpu::TextureFormat::Rgba32Float
            | wgpu::TextureFormat::Rgba16Float
            | wgpu::TextureFormat::Rgba16Unorm
    )
}

/// The format of a depth-only render target's depth copy: filterable 32-bit floats where the
/// device filters them, else half floats; four channels when `filled`.
pub fn float_depth_copy_format(device: &wgpu::Device, filled: bool) -> wgpu::TextureFormat {
    use wgpu::TextureFormat as F;
    let full = device
        .features()
        .contains(wgpu::Features::FLOAT32_FILTERABLE);
    match (full, filled) {
        (true, false) => F::R32Float,
        (false, false) => F::R16Float,
        (true, true) => F::Rgba32Float,
        (false, true) => F::Rgba16Float,
    }
}

/// The normalized 16-bit format of a D16 depth copy (four channels when `filled`) and what the
/// device can do with it.
pub fn normalized_depth_copy_format(
    filled: bool,
) -> (wgpu::TextureFormat, Option<wgpu::TextureFormatFeatures>) {
    let caps = norm_format_caps();
    if filled {
        (wgpu::TextureFormat::Rgba16Unorm, caps.rgba16)
    } else {
        (wgpu::TextureFormat::R16Unorm, caps.r16)
    }
}

/// A filterable color copy of a depth buffer: normalized 16-bit storage for D16 where supported,
/// otherwise the device's float copy format; four channels when `filled`.
pub fn depth_copy_view(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    depth_format: wgpu::TextureFormat,
    filled: bool,
) -> wgpu::TextureView {
    // Normalized 16-bit filtering retains the depth format's interpolation precision.
    // Measured on Unity 6000.0.71f1 OpenGL Core and Vulkan, NVIDIA: samplerstates D16Filter.*.
    let (normalized_format, normalized_caps) = normalized_depth_copy_format(filled);
    let normalized = depth_format == wgpu::TextureFormat::Depth16Unorm
        && normalized_caps.is_some_and(|caps| {
            caps.allowed_usages.contains(
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            ) && caps
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::FILTERABLE)
        })
        && device
            .features()
            .contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM);
    let format = if normalized {
        normalized_format
    } else {
        float_depth_copy_format(device, filled)
    };
    if depth_format == wgpu::TextureFormat::Depth16Unorm && !normalized {
        tracing::warn!(
            "D16 sampled depth uses a float copy: the device cannot filter a normalized 16-bit render target"
        );
    }
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound render texture depth copy"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// `UnityEngine.Rendering.TextureDimension.Tex2DArray` in the texture packet.
pub const TEX2D_ARRAY: i32 = 5;

/// A texture packet's depth storage. The managed compatibility profile chooses the requested
/// format; packet tags preserve depth-only and stencil storage.
/// Depth texture usage flags: single-sample depth targets allow whole-subresource copies
/// (`Graphics.CopyTexture` / `CommandBuffer.CopyTexture`, tests/projects/depthrt); multisampled
/// ones are read by the depth copy only.
pub(crate) fn depth_texture_usage(samples: u32) -> wgpu::TextureUsages {
    let base = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    if samples == 1 {
        base | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST
    } else {
        base
    }
}

pub fn depth_format(device: &wgpu::Device, bits: i32) -> wgpu::TextureFormat {
    depth_format_with_caps(device, bits, &norm_format_caps())
}

pub fn depth_format_with_caps(
    device: &wgpu::Device,
    bits: i32,
    caps: &NormFormatCaps,
) -> wgpu::TextureFormat {
    depth_format_for_bits(
        device
            .features()
            .contains(wgpu::Features::DEPTH32FLOAT_STENCIL8),
        bits,
        caps,
    )
}

pub(crate) fn depth_format_for_bits(
    has_depth32f_stencil8: bool,
    bits: i32,
    caps: &NormFormatCaps,
) -> wgpu::TextureFormat {
    use crate::protocol::{DEPTH24_BITS, DEPTH32_STENCIL_BITS};
    match bits {
        16 => wgpu::TextureFormat::Depth16Unorm,
        DEPTH24_BITS => wgpu::TextureFormat::Depth24Plus,
        32 if !caps.avoid_depth32f => wgpu::TextureFormat::Depth32Float,
        32 => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                tracing::warn!(
                    "32-bit float depth uses 24-bit fixed-point storage: \
                     Depth32Float disables frustum Z-clipping on this GL driver"
                )
            });
            wgpu::TextureFormat::Depth24Plus
        }
        DEPTH32_STENCIL_BITS if !caps.avoid_depth32f_stencil8 && has_depth32f_stencil8 => {
            wgpu::TextureFormat::Depth32FloatStencil8
        }
        DEPTH32_STENCIL_BITS => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                if caps.avoid_depth32f_stencil8 {
                    tracing::warn!(
                        "32-bit float depth-stencil uses 24-bit fixed-point storage: \
                         Depth32FloatStencil8 disables frustum Z-clipping on this GL driver"
                    );
                } else {
                    tracing::warn!(
                        "32-bit depth with stencil uses 24-bit storage: \
                         this device lacks DEPTH32FLOAT_STENCIL8"
                    );
                }
            });
            wgpu::TextureFormat::Depth24PlusStencil8
        }
        _ => wgpu::TextureFormat::Depth24PlusStencil8,
    }
}
