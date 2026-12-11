//! Shared mobile GPU render state bit-flags, draw modes, clear modes, interleaved vertex layout,
//! color/matrix math helpers, precompiled uber shader loader, and optional `wgpu` pipeline helpers.

use std::path::Path;

/// Interleaved vertex stride: `[px, py, pz, nx, ny, nz, u, v, r, g, b, a]` = 12 floats (48 bytes).
pub const VERTEX_FLOATS: usize = 12;

/// Interleaved 48-byte vertex shared between `Unbound.MobileHost`, `.umesh`, Android, and iOS.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MobileVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<MobileVertex>() == VERTEX_FLOATS * 4);

/// Draw shader modes shared across Android, iOS, and `Unbound.MobileHost`.
pub const DRAW_MODE_LIT_3D: u32 = 0;
pub const DRAW_MODE_UNLIT_2D: u32 = 1;
pub const DRAW_MODE_TMP_SDF: u32 = 2;
pub const DRAW_MODE_ALPHA_FONT: u32 = 3;
pub const DRAW_MODE_PREMUL_2D: u32 = 4;
pub const DRAW_MODE_PACKED_UI: u32 = 5;
pub const DRAW_MODE_SKYBOX_PROCEDURAL: u32 = 6;
pub const DRAW_MODE_SKYBOX_6SIDED: u32 = 7;
pub const DRAW_MODE_SKYBOX_PANORAMIC: u32 = 8;

/// Unified render pass clear flags shared across Android, iOS, and `Unbound.MobileHost`.
pub const CLEAR_NONE: u32 = 0;
pub const CLEAR_COLOR_AND_DEPTH: u32 = 1;
pub const CLEAR_DEPTH_ONLY: u32 = 2;

/// Unified packed 64-bit GPU pipeline + stencil + culling state bit layout shared between
/// `Unbound.MobileHost`, `unbound-android`, and `unbound-ios`.
pub mod draw_state {
    /// Blend modes in bits 0..3.
    pub const BLEND_MASK: u64 = 0x7;
    pub const BLEND_ALPHA: u64 = 0; // SrcAlpha, OneMinusSrcAlpha
    pub const BLEND_OPAQUE: u64 = 1; // Blend Off
    pub const BLEND_PREMUL: u64 = 2; // One, OneMinusSrcAlpha
    pub const BLEND_ADDITIVE: u64 = 3; // SrcAlpha, One
    pub const BLEND_PREMUL_ADDITIVE: u64 = 4; // One, One
    pub const BLEND_MULTIPLY: u64 = 5; // DstColor, Zero
    pub const BLEND_SCREEN: u64 = 6; // OneMinusDstColor, One

    /// Bit 3: depth write enabled.
    pub const DEPTH_WRITE: u64 = 1 << 3;
    /// Bits 4..8: Unity `CompareFunction` (0 or 8 = Always, 1=Never, 2=Less, 3=Equal, 4=LEqual, 5=Greater, 6=NotEqual, 7=GEqual).
    pub const DEPTH_COMP_SHIFT: u32 = 4;
    /// Bit 8: disable color buffer writes (`ColorMask 0`, e.g. depth-mask or stencil-only UI Mask).
    pub const COLOR_WRITE_OFF: u64 = 1 << 8;
    /// Bits 9..13: Stencil `CompareFunction` (0 or 8 = Always).
    pub const STENCIL_COMP_SHIFT: u32 = 9;
    /// Bits 13..17: Stencil pass `StencilOp` (0=Keep, 1=Zero, 2=Replace, 3=IncrSat, 4=DecrSat, 5=Invert, 6=IncrWrap, 7=DecrWrap).
    pub const STENCIL_OP_SHIFT: u32 = 13;
    /// Bits 17..25: Stencil reference value (0..=255). Excluded from pipeline cache key.
    pub const STENCIL_REF_SHIFT: u32 = 17;
    pub const STENCIL_REF_MASK: u64 = 0xFF << STENCIL_REF_SHIFT;
    /// Bits 25..33: Stencil read mask (0..=255 when `HAS_STENCIL_MASKS` is set, else 0xFF).
    pub const STENCIL_READ_SHIFT: u32 = 25;
    /// Bits 33..41: Stencil write mask (0..=255 when `HAS_STENCIL_MASKS` is set, else 0xFF).
    pub const STENCIL_WRITE_SHIFT: u32 = 33;
    /// Bit 41: when set, read/write masks come from bits 25..41 instead of defaulting to 0xFF.
    pub const HAS_STENCIL_MASKS: u64 = 1 << 41;
    /// Bit 42: use dedicated 3D lit PBR shader pipeline (Android); ignored by unified uber shader.
    pub const LIT_3D_PIPELINE: u64 = 1 << 42;
    /// Bit 43: draw casts shadows into directional shadow map pass (excluded from pipeline key).
    pub const CAST_SHADOWS: u64 = 1 << 43;
    /// Bit 44: draw receives shadows from directional shadow map (excluded from pipeline key).
    pub const RECEIVE_SHADOWS: u64 = 1 << 44;
    /// Bits 45..47: face culling mode (`0 = None` / double-sided, `1 = Back`, `2 = Front`).
    pub const CULL_MODE_SHIFT: u32 = 45;
    pub const CULL_NONE: u64 = 0;
    pub const CULL_BACK: u64 = 1;
    pub const CULL_FRONT: u64 = 2;
    /// Bit 47: front-face winding is counter-clockwise (flipped-Y offscreen `RenderTexture` passes
    /// and negative-determinant mirrored transforms).
    pub const FRONT_FACE_CCW: u64 = 1 << 47;

    /// Returns the pipeline cache key (everything except dynamic `stencil_ref` and shadow pass bits).
    #[inline]
    pub const fn pipeline_key(flags: u64) -> u64 {
        flags & !(STENCIL_REF_MASK | CAST_SHADOWS | RECEIVE_SHADOWS)
    }

    #[inline]
    pub const fn is_lit_3d(flags: u64) -> bool {
        (flags & LIT_3D_PIPELINE) != 0
    }

    #[inline]
    pub const fn casts_shadows(flags: u64) -> bool {
        (flags & CAST_SHADOWS) != 0
    }

    #[inline]
    pub const fn receives_shadows(flags: u64) -> bool {
        (flags & RECEIVE_SHADOWS) != 0
    }

    #[inline]
    pub const fn cull_mode(flags: u64) -> u64 {
        (flags >> CULL_MODE_SHIFT) & 0x3
    }

    #[inline]
    pub const fn is_front_face_ccw(flags: u64) -> bool {
        (flags & FRONT_FACE_CCW) != 0
    }

    #[inline]
    pub const fn stencil_ref(flags: u64) -> u32 {
        ((flags >> STENCIL_REF_SHIFT) & 0xFF) as u32
    }

    #[inline]
    pub const fn has_stencil(flags: u64) -> bool {
        let comp = (flags >> STENCIL_COMP_SHIFT) & 0xF;
        let op = (flags >> STENCIL_OP_SHIFT) & 0xF;
        (comp != 0 && comp != 8) || op != 0
    }
}

/// Version header embedded at the top of `mobile_uber.wgsl` so stale packed shaders fall back
/// cleanly to the runtime's matching WGSL source.
pub const MOBILE_UBER_WGSL_HEADER: &str = "// UNBOUND_MOBILE_UBER_WGSL_V5";

/// Unified multi-mode mobile WGSL shader shared across mobile runtimes and host shader packing.
pub const FALLBACK_MOBILE_UBER_WGSL: &str = include_str!("mobile_uber.wgsl");

/// Dedicated 3D PBR + Blinn-Phong + PCF shadow mobile WGSL shader.
pub const FALLBACK_MOBILE_LIT3D_WGSL: &str = include_str!("mobile_lit3d.wgsl");

/// Dedicated directional shadow-caster mobile WGSL shader.
pub const FALLBACK_MOBILE_SHADOW_WGSL: &str = include_str!("mobile_shadow.wgsl");

/// Loads the host-precompiled WGSL shader from `<data_dir>/unbound/shaders/mobile_uber.wgsl`,
/// falling back to `FALLBACK_MOBILE_UBER_WGSL` if absent or mismatched.
pub fn load_mobile_uber_wgsl(data_dir: &Path) -> (String, bool) {
    let packed = data_dir.join("unbound/shaders/mobile_uber.wgsl");
    if let Ok(src) = std::fs::read_to_string(&packed)
        && src.starts_with(MOBILE_UBER_WGSL_HEADER)
    {
        return (src, true);
    }
    (FALLBACK_MOBILE_UBER_WGSL.to_string(), false)
}

/// Converts a single sRGB channel `[0, 1]` to linear light.
#[inline]
pub fn srgb_to_linear(c: f64) -> f64 {
    let clamped = c.clamp(0.0, 1.0);
    if clamped <= 0.04045 {
        clamped / 12.92
    } else {
        ((clamped + 0.055) / 1.055).powf(2.4)
    }
}

/// Converts a clear-color channel to linear if rendering to an sRGB surface.
#[inline]
pub fn maybe_srgb_to_linear(c: f32, is_srgb_surface: bool) -> f64 {
    let v = (c as f64).clamp(0.0, 1.0);
    if is_srgb_surface {
        srgb_to_linear(v)
    } else {
        v
    }
}

/// Returns `true` when the upper-left 3x3 of a column-major 4x4 matrix has a negative determinant
/// (mirrored transform), which reverses triangle winding.
#[inline]
pub fn model_has_negative_det(m: &[f32; 16]) -> bool {
    let det = m[0] * (m[5] * m[10] - m[6] * m[9]) - m[4] * (m[1] * m[10] - m[2] * m[9])
        + m[8] * (m[1] * m[6] - m[2] * m[5]);
    det < 0.0
}

/// Reinterprets a `#[repr(C)]` plain-old-data value as raw bytes.
#[inline]
pub fn pod_bytes<T>(value: &T) -> &[u8] {
    unsafe {
        std::slice::from_raw_parts((value as *const T).cast::<u8>(), std::mem::size_of::<T>())
    }
}

/// Reinterprets a slice of `#[repr(C)]` plain-old-data values as raw bytes.
#[inline]
pub fn pod_slice_bytes<T>(slice: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), std::mem::size_of_val(slice)) }
}

/// Maps a PCI/GPU vendor ID to a human-readable vendor name.
pub fn vendor_name_from_id(vendor_id: u32) -> &'static str {
    match vendor_id {
        0x10DE => "NVIDIA",
        0x1002 => "AMD",
        0x8086 => "Intel",
        0x13B5 => "ARM",
        0x5143 => "Qualcomm",
        0x1010 => "Imagination Technologies",
        0x1AE0 => "Google",
        0x106B => "Apple",
        _ => "Unknown",
    }
}

/// Shared `wgpu` state translation & helper utilities (enabled on mobile GPU backends).
#[cfg(feature = "wgpu")]
pub mod wgpu_helpers {
    use super::draw_state;

    pub const DEPTH_STENCIL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;

    /// Converts a Unity `CompareFunction` integer code (1..=8) to `wgpu::CompareFunction`.
    pub fn unity_compare_to_wgpu(
        code: u64,
        default: wgpu::CompareFunction,
    ) -> wgpu::CompareFunction {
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

    /// Converts a Unity `StencilOp` integer code (0..=7) to `wgpu::StencilOperation`.
    pub fn unity_stencil_op_to_wgpu(code: u64) -> wgpu::StencilOperation {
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

    /// Translates packed `draw_state::BLEND_*` into an optional `wgpu::BlendState`.
    pub fn blend_state_from_mode(mode: u64) -> Option<wgpu::BlendState> {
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

    /// Translates packed `draw_state::CULL_*` into `Option<wgpu::Face>`.
    pub fn cull_mode_to_wgpu(key: u64) -> Option<wgpu::Face> {
        match draw_state::cull_mode(key) {
            draw_state::CULL_BACK => Some(wgpu::Face::Back),
            draw_state::CULL_FRONT => Some(wgpu::Face::Front),
            _ => None,
        }
    }

    /// Translates packed `draw_state::FRONT_FACE_CCW` into `wgpu::FrontFace`.
    pub fn front_face_from_key(key: u64) -> wgpu::FrontFace {
        if draw_state::is_front_face_ccw(key) {
            wgpu::FrontFace::Ccw
        } else {
            wgpu::FrontFace::Cw
        }
    }

    /// Builds a `wgpu::DepthStencilState` from a packed `draw_state` pipeline key.
    pub fn depth_stencil_state_from_key(
        key: u64,
        format: wgpu::TextureFormat,
    ) -> wgpu::DepthStencilState {
        let depth_write_enabled = (key & draw_state::DEPTH_WRITE) != 0;
        let depth_compare = unity_compare_to_wgpu(
            (key >> draw_state::DEPTH_COMP_SHIFT) & 0xF,
            wgpu::CompareFunction::LessEqual,
        );
        let stencil_comp = unity_compare_to_wgpu(
            (key >> draw_state::STENCIL_COMP_SHIFT) & 0xF,
            wgpu::CompareFunction::Always,
        );
        let stencil_op = unity_stencil_op_to_wgpu((key >> draw_state::STENCIL_OP_SHIFT) & 0xF);
        let (read_mask, write_mask) = if (key & draw_state::HAS_STENCIL_MASKS) != 0 {
            (
                ((key >> draw_state::STENCIL_READ_SHIFT) & 0xFF) as u32,
                ((key >> draw_state::STENCIL_WRITE_SHIFT) & 0xFF) as u32,
            )
        } else {
            (0xFF, 0xFF)
        };
        let face = wgpu::StencilFaceState {
            compare: stencil_comp,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op: stencil_op,
        };
        let stencil = if draw_state::has_stencil(key) {
            wgpu::StencilState {
                front: face,
                back: face,
                read_mask,
                write_mask,
            }
        } else {
            wgpu::StencilState::default()
        };
        wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(depth_write_enabled),
            depth_compare: Some(depth_compare),
            stencil,
            bias: wgpu::DepthBiasState::default(),
        }
    }

    /// Creates a `wgpu::Sampler` from Unity `FilterMode` (0=Point, 1=Bilinear, 2=Trilinear) and
    /// `TextureWrapMode` (0=Repeat, 1=Clamp, 2=Mirror, 3=MirrorOnce).
    pub fn create_sampler(
        device: &wgpu::Device,
        filter_mode: i32,
        wrap_u: i32,
        wrap_v: i32,
    ) -> wgpu::Sampler {
        let map_addr = |w: i32| match w {
            1 => wgpu::AddressMode::ClampToEdge,
            2 | 3 => wgpu::AddressMode::MirrorRepeat,
            _ => wgpu::AddressMode::Repeat,
        };
        let (mag, min, mip) = match filter_mode {
            0 => (
                wgpu::FilterMode::Nearest,
                wgpu::FilterMode::Nearest,
                wgpu::MipmapFilterMode::Nearest,
            ),
            2 => (
                wgpu::FilterMode::Linear,
                wgpu::FilterMode::Linear,
                wgpu::MipmapFilterMode::Linear,
            ),
            _ => (
                wgpu::FilterMode::Linear,
                wgpu::FilterMode::Linear,
                wgpu::MipmapFilterMode::Nearest,
            ),
        };
        device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mobile-sampler"),
            address_mode_u: map_addr(wrap_u),
            address_mode_v: map_addr(wrap_v),
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: mag,
            min_filter: min,
            mipmap_filter: mip,
            ..Default::default()
        })
    }

    /// Creates a `Depth24PlusStencil8` texture + view sized `(width.max(1), height.max(1))`.
    pub fn create_depth_stencil_target(
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mobile-depth-stencil"),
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_key_strips_dynamic_stencil_and_shadow_bits() {
        let flags = draw_state::BLEND_ALPHA
            | draw_state::DEPTH_WRITE
            | (4 << draw_state::DEPTH_COMP_SHIFT)
            | (3 << draw_state::STENCIL_COMP_SHIFT)
            | (2 << draw_state::STENCIL_OP_SHIFT)
            | (7 << draw_state::STENCIL_REF_SHIFT)
            | draw_state::CAST_SHADOWS
            | draw_state::RECEIVE_SHADOWS
            | (draw_state::CULL_BACK << draw_state::CULL_MODE_SHIFT);
        let other = (flags & !draw_state::STENCIL_REF_MASK & !draw_state::CAST_SHADOWS)
            | (42 << draw_state::STENCIL_REF_SHIFT);
        assert_eq!(
            draw_state::pipeline_key(flags),
            draw_state::pipeline_key(other)
        );
        assert_eq!(draw_state::stencil_ref(flags), 7);
        assert_eq!(draw_state::stencil_ref(other), 42);
        assert_eq!(draw_state::cull_mode(flags), draw_state::CULL_BACK);
        assert!(draw_state::has_stencil(flags));
    }

    #[test]
    fn negative_det_detects_mirrored_scale() {
        let id = [
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ];
        assert!(!model_has_negative_det(&id));
        let mut flipped_x = id;
        flipped_x[0] = -1.0;
        assert!(model_has_negative_det(&flipped_x));
        let mut flipped_xy = flipped_x;
        flipped_xy[5] = -1.0;
        assert!(!model_has_negative_det(&flipped_xy));
    }

    #[test]
    fn srgb_to_linear_matches_endpoints_and_midpoint() {
        assert!((srgb_to_linear(0.0) - 0.0).abs() < 1e-9);
        assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-9);
        assert!((srgb_to_linear(0.5) - 0.21404114).abs() < 1e-5);
    }
}
