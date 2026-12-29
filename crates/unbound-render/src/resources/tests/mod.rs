pub(in crate::resources) use super::*;
pub(in crate::resources) use crate::protocol::{
    SubMeshPacket, Vector3, Vector4, owned, texture_format,
};

mod compression;
mod formats;
mod mesh;
mod sampler_texture;
mod texels;

/// Every usage and flag: a device that does everything with the format.
pub(self) fn full() -> Option<wgpu::TextureFormatFeatures> {
    Some(wgpu::TextureFormatFeatures {
        allowed_usages: wgpu::TextureUsages::all(),
        flags: wgpu::TextureFormatFeatureFlags::all(),
    })
}

pub(self) fn full_caps() -> NormFormatCaps {
    NormFormatCaps {
        r16: full(),
        rg16: full(),
        rgba16: full(),
        rgb10a2: full(),
        r8snorm: full(),
        rg8snorm: full(),
        rgba8snorm: full(),
        r8: full(),
        rg8: full(),
        integer_storage: (1 << 18) - 1,
        packed_float_target: true,
        r16snorm: full(),
        rg16snorm: full(),
        rgba16snorm: full(),
        packed_integer_storage: true,
        alpha_swizzle: true,
        float32_filterable: true,
        view_formats: true,
        r16f_storage: true,
        rg16f_storage: true,
        msaa_sample_mask: 1 | 2 | 4 | 8,
        avoid_depth32f: false,
        avoid_depth32f_stencil8: false,
    }
}

pub(self) fn packet(format: i32, render_target: bool, random_write: bool) -> owned::Texture {
    owned::Texture {
        width: 4,
        height: 4,
        format,
        mip_count: 1,
        render_target,
        random_write,
        samples: 1,
        layers: 1,
        dimension: 2,
        ..Default::default()
    }
}

pub(self) fn stored(
    code: i32,
    rt: bool,
    rw: bool,
    samples: u32,
    caps: &NormFormatCaps,
) -> TextureStorage {
    texture_storage(&packet(code, rt, rw), samples, caps)
}

pub(self) fn floats(texels: &[[f32; 4]]) -> Vec<u8> {
    texels
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}
