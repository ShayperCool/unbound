use crate::protocol::owned;

/// The RGB values of a packed 11/11/10 float texel (`Rg11b10Ufloat`).
pub fn rg11b10_to_f32(texel: u32) -> [f32; 3] {
    // Unsigned floats: 5 exponent bits (bias 15) over 6 (red, green) or 5 (blue) mantissa bits.
    fn unpack(bits: u32, mantissa_bits: u32) -> f32 {
        let exp = (bits >> mantissa_bits) as i32;
        let mantissa = (bits & ((1 << mantissa_bits) - 1)) as f32 / (1 << mantissa_bits) as f32;
        match exp {
            0 => mantissa * 2f32.powi(-14),
            31 if mantissa == 0.0 => f32::INFINITY,
            31 => f32::NAN,
            _ => (1.0 + mantissa) * 2f32.powi(exp - 15),
        }
    }
    [
        unpack(texel & 0x7ff, 6),
        unpack((texel >> 11) & 0x7ff, 6),
        unpack(texel >> 22, 5),
    ]
}

/// A half float's value.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let mantissa = (h & 0x3ff) as f32;
    match exp {
        0 => sign * mantissa * 2f32.powi(-24),
        0x1f if mantissa == 0.0 => sign * f32::INFINITY,
        0x1f => f32::NAN,
        _ => sign * (1.0 + mantissa / 1024.0) * 2f32.powi(exp - 15),
    }
}

/// A float as a half float, rounding half up. A mantissa that rounds up past its last step
/// carries into the exponent (0.49999997 is 0.5, the largest finite values round to infinity).
pub(super) fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if mantissa != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 0x1f {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = (mantissa | 0x80_0000) >> (1 - e);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    sign | (((e as u32) << 10) + ((mantissa + 0x1000) >> 13)) as u16
}

/// A clear color for a one- or two-channel 8-bit normalized target: each channel at its nearest
/// step, halves down (0.5 stores 127 and 0.25 stores 64, as the Editor's R8G8_UNorm does,
/// tests/projects/renderapi `volumeReadback.*.RG16`, and as Unbound's RGBA8 targets do; this
/// device's R8 and RG8 clears round halves up). Other formats keep the color.
pub fn unorm8_clear(format: wgpu::TextureFormat, color: [f32; 4]) -> [f32; 4] {
    if !matches!(
        format,
        wgpu::TextureFormat::R8Unorm | wgpu::TextureFormat::Rg8Unorm
    ) {
        return color;
    }
    color.map(|v| (v.clamp(0.0, 1.0) * 255.0 - 0.5).ceil().max(0.0) / 255.0)
}

/// A channel level `level` of `bits` bits widened to 8 by repeating its bits below them (a 5-bit 8
/// is 66, a 6-bit 31 is 125, a 1-bit 1 is 255), as packed targets are read
/// (`PACKED_TEXELS_WGSL` does the same on the GPU).
pub fn widen_bits(level: u32, bits: u32) -> u32 {
    let mut widened = level << (8 - bits);
    let mut filled = bits;
    while filled < 8 {
        widened |= widened >> filled;
        filled *= 2;
    }
    widened & 0xff
}

/// A channel level `level` of `bits` bits as the nearest 8-bit value, `level * 255 / (2^bits - 1)`
/// rounded (a 5-bit 3 is 25 where repeating its bits gives 24): the 8-bit stand-in of a level the
/// device stores at its own bits and reads as exactly `level / (2^bits - 1)`
/// (`DeviceConventions::packed_writes_round`; `PACKED_TEXELS_WGSL` does the same on the GPU).
pub fn level_byte(level: u32, bits: u32) -> u32 {
    let levels = (1u32 << bits) - 1;
    (level * 255 + levels / 2) / levels
}

/// The channel bits of each packed kind (`owned::PACKED_*`): red, green, blue, alpha; 0 no
/// channel, which reads 1.
pub const PACKED_565_BITS: [u32; 4] = [5, 6, 5, 0];
pub const PACKED_5551_BITS: [u32; 4] = [5, 5, 5, 1];
pub const PACKED_4444_BITS: [u32; 4] = [4, 4, 4, 4];

/// The channel bits of a texture's packed kind (`GpuTexture::packed`), none for its own store.
pub fn packed_bits(packed: u8) -> Option<[u32; 4]> {
    match packed {
        owned::PACKED_565 => Some(PACKED_565_BITS),
        owned::PACKED_5551 => Some(PACKED_5551_BITS),
        owned::PACKED_4444 => Some(PACKED_4444_BITS),
        _ => None,
    }
}

/// The native Metal 16-bit packed pixel format of a render target's packed kind (`owned::PACKED_*`).
pub fn metal_packed_format(packed: u8) -> wgpu::MetalPackedFormat {
    match packed {
        owned::PACKED_565 => wgpu::MetalPackedFormat::B5g6r5Unorm,
        owned::PACKED_5551 => wgpu::MetalPackedFormat::A1bgr5Unorm,
        owned::PACKED_4444 => wgpu::MetalPackedFormat::Abgr4Unorm,
        _ => wgpu::MetalPackedFormat::None,
    }
}

/// Unpacks a little-endian 16-bit native Metal packed texel (`B5G6R5Unorm`, `A1BGR5Unorm`, or
/// `ABGR4Unorm`) into normalized RGBA floats `level / (2^bits - 1)` (missing alpha 1).
pub fn unpack_metal_packed_texel(packed: wgpu::MetalPackedFormat, bytes: &[u8]) -> [f32; 4] {
    let w = u16::from_le_bytes([bytes[0], bytes[1]]);
    match packed {
        wgpu::MetalPackedFormat::B5g6r5Unorm => [
            ((w >> 11) & 0x1f) as f32 / 31.0,
            ((w >> 5) & 0x3f) as f32 / 63.0,
            (w & 0x1f) as f32 / 31.0,
            1.0,
        ],
        wgpu::MetalPackedFormat::A1bgr5Unorm => [
            ((w >> 11) & 0x1f) as f32 / 31.0,
            ((w >> 6) & 0x1f) as f32 / 31.0,
            ((w >> 1) & 0x1f) as f32 / 31.0,
            (w & 0x1) as f32,
        ],
        wgpu::MetalPackedFormat::Abgr4Unorm => [
            ((w >> 12) & 0xf) as f32 / 15.0,
            ((w >> 8) & 0xf) as f32 / 15.0,
            ((w >> 4) & 0xf) as f32 / 15.0,
            (w & 0xf) as f32 / 15.0,
        ],
        wgpu::MetalPackedFormat::None => [0.0, 0.0, 0.0, 1.0],
    }
}

/// A clear color of a packed target on a device whose clears round to its channels' `bits`
/// (`DeviceConventions::packed_clears_round`; 0 bits: no channel, which reads 1), as the 8-bit
/// value its store then keeps: the level's bits repeated, or, where the device's writes round
/// (`rounds`), the level of the color at half precision as its nearest 8-bit value
/// ([`level_byte`]): the Metal Editor clears 0.7 to 11 of 15, which 0.7 at single precision
/// (10.4999998 of 15) would not round to (tests/projects/samplerstates `metal.jsonl`
/// Packed.ARGB4444.clear).
pub fn packed_clear(color: [f32; 4], bits: [u32; 4], rounds: bool) -> [f32; 4] {
    std::array::from_fn(|i| {
        let b = bits[i];
        if b == 0 {
            return 1.0;
        }
        let value = color[i].clamp(0.0, 1.0);
        let value = if rounds {
            f16_to_f32(f32_to_f16(value))
        } else {
            value
        };
        let level = (value * ((1u32 << b) - 1) as f32).round() as u32;
        let byte = if rounds {
            level_byte(level, b)
        } else {
            widen_bits(level, b)
        };
        byte as f32 / 255.0
    })
}

/// [`unorm8_clear`] of a pass's clear color (each attachment's own format).
pub fn unorm8_clear_color(format: wgpu::TextureFormat, color: wgpu::Color) -> wgpu::Color {
    if !matches!(
        format,
        wgpu::TextureFormat::R8Unorm | wgpu::TextureFormat::Rg8Unorm
    ) {
        return color;
    }
    let [r, g, b, a] = unorm8_clear(
        format,
        [color.r, color.g, color.b, color.a].map(|v| v as f32),
    )
    .map(f64::from);
    wgpu::Color { r, g, b, a }
}

/// A clear color as an integer target stores it: on OpenGL Core and Vulkan (`truncates_float`
/// false) each channel's float bits as a signed or unsigned integer, clamped to the channel's
/// range (3.0 clears R32_SInt to 0x40400000 and R8_SInt to 127, tests/projects/textureformats
/// `rt.*.clear.load`); on Metal 6000.0 (`truncates_float` true) each channel truncated from its
/// float value and clamped to the channel's range (3.0 clears to 3, -2.0 to -2, 1000.5 to 127 in
/// R8_SInt or 1000 in R16_SInt/R32_SInt). Other formats keep the color.
pub fn integer_clear(format: wgpu::TextureFormat, color: wgpu::Color) -> wgpu::Color {
    integer_clear_with_mode(format, color, false)
}

pub fn integer_clear_with_mode(
    format: wgpu::TextureFormat,
    color: wgpu::Color,
    truncates_float: bool,
) -> wgpu::Color {
    let signed = match format.sample_type(None, None) {
        Some(wgpu::TextureSampleType::Sint) => true,
        Some(wgpu::TextureSampleType::Uint) => false,
        _ => return color,
    };
    let channels = format.components() as u32;
    let bits = format.block_copy_size(None).unwrap_or(4) * 8 / channels.max(1);
    let store = |v: f64, bits: u32| {
        if truncates_float {
            if signed {
                let max = (1i64 << (bits - 1)) - 1;
                let min = -max - 1;
                let n = if v.is_nan() {
                    0
                } else if v >= max as f64 {
                    max
                } else if v <= min as f64 {
                    min
                } else {
                    v.trunc() as i64
                };
                return n.clamp(min, max) as f64;
            } else {
                let max = (1u64 << bits) - 1;
                let n = if v.is_nan() || v <= 0.0 {
                    0
                } else if v >= max as f64 {
                    max
                } else {
                    v.trunc() as u64
                };
                return n.min(max) as f64;
            }
        }
        let raw = (v as f32).to_bits();
        if signed {
            let max = (1i64 << (bits - 1)) - 1;
            (raw as i32 as i64).clamp(-max - 1, max) as f64
        } else {
            (raw as u64).min((1u64 << bits) - 1) as f64
        }
    };
    wgpu::Color {
        r: store(
            color.r,
            if format == wgpu::TextureFormat::Rgb10a2Uint {
                10
            } else {
                bits
            },
        ),
        g: store(
            color.g,
            if format == wgpu::TextureFormat::Rgb10a2Uint {
                10
            } else {
                bits
            },
        ),
        b: store(
            color.b,
            if format == wgpu::TextureFormat::Rgb10a2Uint {
                10
            } else {
                bits
            },
        ),
        a: store(
            color.a,
            if format == wgpu::TextureFormat::Rgb10a2Uint {
                2
            } else {
                bits
            },
        ),
    }
}

/// A float as an unsigned normalized integer of `max` steps: clamped to 0..=1, rounded to the
/// nearest step; NaN is 0.
fn unorm(v: f32, max: u32) -> u32 {
    if v.is_nan() {
        0
    } else {
        (v.clamp(0.0, 1.0) * max as f32).round() as u32
    }
}

/// Signed normalized: `v` clamped to [-1, 1] in steps of 1 / `max` (round to nearest).
fn snorm(v: f32, max: u32) -> i32 {
    if v.is_nan() {
        0
    } else {
        (v.clamp(-1.0, 1.0) * max as f32).round() as i32
    }
}

/// Upload data (four f32 per texel) of a normalized 16-bit, 10-10-10-2 or signed normalized
/// 8-bit code as `format` stores it: its own format, or RGBA8 where it falls back.
pub fn norm_texels(format: wgpu::TextureFormat, data: &[u8]) -> Vec<u8> {
    let texel = format.block_copy_size(None).unwrap_or(4) as usize;
    let mut out = Vec::with_capacity(data.len() / 16 * texel);
    for chunk in data.chunks_exact(16) {
        let c: [f32; 4] = std::array::from_fn(|i| {
            f32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap())
        });
        match format {
            wgpu::TextureFormat::R16Unorm => {
                out.extend_from_slice(&(unorm(c[0], 0xffff) as u16).to_le_bytes());
            }
            wgpu::TextureFormat::Rg16Unorm => {
                for v in &c[..2] {
                    out.extend_from_slice(&(unorm(*v, 0xffff) as u16).to_le_bytes());
                }
            }
            wgpu::TextureFormat::Rgba16Unorm => {
                for v in c {
                    out.extend_from_slice(&(unorm(v, 0xffff) as u16).to_le_bytes());
                }
            }
            // Red in the low bits, alpha in the top two.
            wgpu::TextureFormat::Rgb10a2Unorm => {
                let packed = unorm(c[0], 0x3ff)
                    | unorm(c[1], 0x3ff) << 10
                    | unorm(c[2], 0x3ff) << 20
                    | unorm(c[3], 3) << 30;
                out.extend_from_slice(&packed.to_le_bytes());
            }
            wgpu::TextureFormat::R16Snorm
            | wgpu::TextureFormat::Rg16Snorm
            | wgpu::TextureFormat::Rgba16Snorm => {
                for v in &c[..texel / 2] {
                    out.extend_from_slice(&(snorm(*v, 0x7fff) as i16).to_le_bytes());
                }
            }
            wgpu::TextureFormat::R8Snorm
            | wgpu::TextureFormat::Rg8Snorm
            | wgpu::TextureFormat::Rgba8Snorm => {
                out.extend(c[..texel].iter().map(|v| snorm(*v, 0x7f) as i8 as u8));
            }
            _ => out.extend(c.map(|v| unorm(v, 0xff) as u8)),
        }
    }
    out
}

/// Raw 8-bit four-channel readback in logical RGBA order, preserving encoded sRGB bytes.
pub fn rgba8_texel_to_rgba(format: wgpu::TextureFormat, texel: &[u8]) -> Option<[u8; 4]> {
    let pixel: [u8; 4] = texel.get(..4)?.try_into().ok()?;
    match format {
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => Some(pixel),
        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => {
            Some([pixel[2], pixel[1], pixel[0], pixel[3]])
        }
        _ => None,
    }
}

/// A texel of a normalized 16-bit, 10-10-10-2 or signed normalized 8-bit format as RGBA floats
/// (a one- or two-channel one reads (r, 0, 0, 1) or (r, g, 0, 1), as the float formats do); none
/// for other formats or a short texel.
pub fn norm_texel_to_f32(
    format: wgpu::TextureFormat,
    texel: &[u8],
    unorm16_reciprocal: bool,
) -> Option<[f32; 4]> {
    const UNORM16_MAX: f32 = u16::MAX as f32;
    const UNORM16_RECIPROCAL: f32 = 1.0 / UNORM16_MAX;
    let u16_at = |i: usize| {
        let code = f32::from(u16::from_le_bytes([texel[i * 2], texel[i * 2 + 1]]));
        if unorm16_reciprocal {
            code * UNORM16_RECIPROCAL
        } else {
            code / UNORM16_MAX
        }
    };
    let i16_at = |i: usize| {
        (f32::from(i16::from_le_bytes([texel[i * 2], texel[i * 2 + 1]])) / 32767.0).max(-1.0)
    };
    // -128 and -127 both read -1.
    let i8_at = |i: usize| (f32::from(texel[i] as i8) / 127.0).max(-1.0);
    Some(match format {
        wgpu::TextureFormat::R16Snorm if texel.len() >= 2 => [i16_at(0), 0.0, 0.0, 1.0],
        wgpu::TextureFormat::Rg16Snorm if texel.len() >= 4 => [i16_at(0), i16_at(1), 0.0, 1.0],
        wgpu::TextureFormat::Rgba16Snorm if texel.len() >= 8 => {
            [i16_at(0), i16_at(1), i16_at(2), i16_at(3)]
        }
        wgpu::TextureFormat::R8Snorm if !texel.is_empty() => [i8_at(0), 0.0, 0.0, 1.0],
        wgpu::TextureFormat::Rg8Snorm if texel.len() >= 2 => [i8_at(0), i8_at(1), 0.0, 1.0],
        wgpu::TextureFormat::Rgba8Snorm if texel.len() >= 4 => {
            [i8_at(0), i8_at(1), i8_at(2), i8_at(3)]
        }
        wgpu::TextureFormat::R16Unorm if texel.len() >= 2 => [u16_at(0), 0.0, 0.0, 1.0],
        wgpu::TextureFormat::Rg16Unorm if texel.len() >= 4 => [u16_at(0), u16_at(1), 0.0, 1.0],
        wgpu::TextureFormat::Rgba16Unorm if texel.len() >= 8 => {
            [u16_at(0), u16_at(1), u16_at(2), u16_at(3)]
        }
        wgpu::TextureFormat::Rgb10a2Unorm if texel.len() >= 4 => {
            let p = u32::from_le_bytes(texel[..4].try_into().unwrap());
            let ten = |shift: u32| ((p >> shift) & 0x3ff) as f32 / 1023.0;
            [ten(0), ten(10), ten(20), (p >> 30) as f32 / 3.0]
        }
        _ => return None,
    })
}
