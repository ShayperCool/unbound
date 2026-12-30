use crate::protocol::{PropName, owned::PropertyValue};
use rustc_hash::FxHashMap;
use std::sync::Arc;
use unbound_shaders::{
    TextureDim, Uniform,
    compute::{CompiledKernel, ResourceKind},
};

/// naga's name of a texture format a kernel writes (its RW textures are compiled in it).
pub(crate) fn storage_format_name(format: wgpu::TextureFormat) -> Option<&'static str> {
    use wgpu::TextureFormat as F;
    Some(match format.remove_srgb_suffix() {
        F::R8Unorm => "R8Unorm",
        F::Rg8Unorm => "Rg8Unorm",
        F::R16Unorm => "R16Unorm",
        F::R16Float => "R16Float",
        F::R32Float => "R32Float",
        F::R32Uint => "R32Uint",
        F::R32Sint => "R32Sint",
        F::Rg16Unorm => "Rg16Unorm",
        F::Rg16Float => "Rg16Float",
        F::Rg32Float => "Rg32Float",
        F::Rgba8Unorm => "Rgba8Unorm",
        F::R8Snorm => "R8Snorm",
        F::Rg8Snorm => "Rg8Snorm",
        F::Rgba8Snorm => "Rgba8Snorm",
        F::R16Snorm => "R16Snorm",
        F::Rg16Snorm => "Rg16Snorm",
        F::Rgba16Snorm => "Rgba16Snorm",
        F::Rgb10a2Uint => "Rgb10a2Uint",
        F::Rgba16Unorm => "Rgba16Unorm",
        F::Rgba16Float => "Rgba16Float",
        F::Rgba32Float => "Rgba32Float",
        F::Rgb10a2Unorm => "Rgb10a2Unorm",
        F::Rg11b10Ufloat => "Rg11b10Ufloat",
        F::Rgba32Uint => "Rgba32Uint",
        F::Rgba32Sint => "Rgba32Sint",
        F::R8Uint => "R8Uint",
        F::R8Sint => "R8Sint",
        F::R16Uint => "R16Uint",
        F::R16Sint => "R16Sint",
        F::Rg8Uint => "Rg8Uint",
        F::Rg8Sint => "Rg8Sint",
        F::Rg16Uint => "Rg16Uint",
        F::Rg16Sint => "Rg16Sint",
        F::Rg32Uint => "Rg32Uint",
        F::Rg32Sint => "Rg32Sint",
        F::Rgba8Uint => "Rgba8Uint",
        F::Rgba8Sint => "Rgba8Sint",
        F::Rgba16Uint => "Rgba16Uint",
        F::Rgba16Sint => "Rgba16Sint",
        _ => return None,
    })
}

pub(crate) fn wgsl_storage_format_keyword(name: &str) -> Option<&'static str> {
    Some(match name {
        "R8Unorm" => "r8unorm",
        "Rg8Unorm" => "rg8unorm",
        "R16Unorm" => "r16unorm",
        "R16Float" => "r16float",
        "R32Float" => "r32float",
        "R32Uint" => "r32uint",
        "R32Sint" => "r32sint",
        "Rg16Unorm" => "rg16unorm",
        "Rg16Float" => "rg16float",
        "Rg32Float" => "rg32float",
        "Rgba8Unorm" => "rgba8unorm",
        "R8Snorm" => "r8snorm",
        "Rg8Snorm" => "rg8snorm",
        "Rgba8Snorm" => "rgba8snorm",
        "R16Snorm" => "r16snorm",
        "Rg16Snorm" => "rg16snorm",
        "Rgba16Snorm" => "rgba16snorm",
        "Rgb10a2Uint" => "rgb10a2uint",
        "Rgba16Unorm" => "rgba16unorm",
        "Rgba16Float" => "rgba16float",
        "Rgba32Float" => "rgba32float",
        "Rgb10a2Unorm" => "rgb10a2unorm",
        "Rg11b10Ufloat" => "rg11b10ufloat",
        "Rgba32Uint" => "rgba32uint",
        "Rgba32Sint" => "rgba32sint",
        "R8Uint" => "r8uint",
        "R8Sint" => "r8sint",
        "R16Uint" => "r16uint",
        "R16Sint" => "r16sint",
        "Rg8Uint" => "rg8uint",
        "Rg8Sint" => "rg8sint",
        "Rg16Uint" => "rg16uint",
        "Rg16Sint" => "rg16sint",
        "Rg32Uint" => "rg32uint",
        "Rg32Sint" => "rg32sint",
        "Rgba8Uint" => "rgba8uint",
        "Rgba8Sint" => "rgba8sint",
        "Rgba16Uint" => "rgba16uint",
        "Rgba16Sint" => "rgba16sint",
        _ => return None,
    })
}

/// Specializes storage texture formats in a precompiled WGSL compute kernel to match the actual
/// bound `RenderTexture` formats on this dispatch without requiring a runtime HLSL recompile.
pub(in crate::executor) fn specialize_precompiled_kernel_formats(
    kernel: Arc<CompiledKernel>,
    formats: &[(String, String)],
) -> Arc<CompiledKernel> {
    if formats.is_empty() {
        return kernel;
    }
    let needs_change = kernel.resources.iter().any(|r| {
        matches!(&r.kind, ResourceKind::StorageTexture { format, .. }
            if formats.iter().any(|(n, f)| n == &r.name && f != format))
    });
    if !needs_change {
        return kernel;
    }

    let mut cloned = (*kernel).clone();
    for r in &mut cloned.resources {
        let ResourceKind::StorageTexture { format, .. } = &mut r.kind else {
            continue;
        };
        let Some((_, target_fmt)) = formats.iter().find(|(n, _)| n == &r.name) else {
            continue;
        };
        if target_fmt == format {
            continue;
        }
        let (Some(old_kw), Some(new_kw)) = (
            wgsl_storage_format_keyword(format),
            wgsl_storage_format_keyword(target_fmt),
        ) else {
            continue;
        };
        let binding_tag = format!("@binding({})", r.binding);
        let Some(tag_pos) = cloned.wgsl.find(&binding_tag) else {
            continue;
        };
        let rest = &cloned.wgsl[tag_pos..];
        let Some(semi_rel) = rest.find(';') else {
            continue;
        };
        let decl = &rest[..semi_rel];
        let Some(ts_rel) = decl.find("texture_storage_") else {
            continue;
        };
        let old_token = format!("<{old_kw},");
        let new_token = format!("<{new_kw},");
        if let Some(tok_rel) = decl[ts_rel..].find(&old_token) {
            let abs_start = tag_pos + ts_rel + tok_rel;
            let abs_end = abs_start + old_token.len();
            cloned.wgsl.replace_range(abs_start..abs_end, &new_token);
            *format = target_fmt.clone();
        }
    }
    Arc::new(cloned)
}

pub(crate) fn wgpu_storage_format(name: &str) -> wgpu::TextureFormat {
    use wgpu::TextureFormat as F;
    match name {
        "R8Unorm" => F::R8Unorm,
        "Rg8Unorm" => F::Rg8Unorm,
        "R16Unorm" => F::R16Unorm,
        "R16Float" => F::R16Float,
        "R32Float" => F::R32Float,
        "R32Uint" => F::R32Uint,
        "R32Sint" => F::R32Sint,
        "Rg16Unorm" => F::Rg16Unorm,
        "Rg16Float" => F::Rg16Float,
        "Rg32Float" => F::Rg32Float,
        "R8Snorm" => F::R8Snorm,
        "Rg8Snorm" => F::Rg8Snorm,
        "Rgba8Snorm" => F::Rgba8Snorm,
        "R16Snorm" => F::R16Snorm,
        "Rg16Snorm" => F::Rg16Snorm,
        "Rgba16Snorm" => F::Rgba16Snorm,
        "Rgb10a2Uint" => F::Rgb10a2Uint,
        "Rgba16Unorm" => F::Rgba16Unorm,
        "Rgba16Float" => F::Rgba16Float,
        "Rgba32Float" => F::Rgba32Float,
        "Rgba32Uint" => F::Rgba32Uint,
        "Rgba32Sint" => F::Rgba32Sint,
        "Rgb10a2Unorm" => F::Rgb10a2Unorm,
        "Rg11b10Ufloat" => F::Rg11b10Ufloat,
        "R8Uint" => F::R8Uint,
        "R8Sint" => F::R8Sint,
        "R16Uint" => F::R16Uint,
        "R16Sint" => F::R16Sint,
        "Rg8Uint" => F::Rg8Uint,
        "Rg8Sint" => F::Rg8Sint,
        "Rg16Uint" => F::Rg16Uint,
        "Rg16Sint" => F::Rg16Sint,
        "Rg32Uint" => F::Rg32Uint,
        "Rg32Sint" => F::Rg32Sint,
        "Rgba8Uint" => F::Rgba8Uint,
        "Rgba8Sint" => F::Rgba8Sint,
        "Rgba16Uint" => F::Rgba16Uint,
        "Rgba16Sint" => F::Rgba16Sint,
        _ => F::Rgba8Unorm,
    }
}

pub(super) fn view_dimension(dim: TextureDim) -> wgpu::TextureViewDimension {
    crate::compiled::view_dimension(dim)
}

/// Writes a uniform's value (floats as Unity stores them: matrices column-major) at its offset,
/// converted to its scalar type; arrays element by element at their stride.
pub(super) fn write_uniform(u: &Uniform, value: &PropertyValue, out: &mut [u8]) {
    let mut put = |at: usize, v: f32, exact: Option<i32>| {
        if at + 4 > out.len() {
            return;
        }
        let bytes = match u.scalar {
            unbound_shaders::Scalar::Float => v.to_le_bytes(),
            unbound_shaders::Scalar::Int => exact.unwrap_or(v as i32).to_le_bytes(),
            unbound_shaders::Scalar::Uint => {
                (exact.map_or(v as i64, i64::from) as u32).to_le_bytes()
            }
        };
        out[at..at + 4].copy_from_slice(&bytes);
    };
    let (rows, columns) = (u.rows.max(1) as usize, u.columns.max(1) as usize);
    let element = |data: &[f32], base: usize, put: &mut dyn FnMut(usize, f32, Option<i32>)| {
        if columns > 1 {
            for c in 0..columns {
                for r in 0..rows {
                    if let Some(v) = data.get(c * 4 + r) {
                        put(base + c * 16 + r * 4, *v, None);
                    }
                }
            }
        } else {
            for r in 0..rows {
                if let Some(v) = data.get(r) {
                    put(base + r * 4, *v, None);
                }
            }
        }
    };
    let offset = u.offset as usize;
    match value {
        PropertyValue::Int(i) => put(offset, *i as f32, Some(*i)),
        PropertyValue::Float(f) => put(offset, *f, None),
        PropertyValue::Vector(v) => element(v, offset, &mut put),
        PropertyValue::Matrix(m) => element(m, offset, &mut put),
        // SetFloats/SetInts: consecutive values from the uniform's offset, as Unity copies them
        // into the constant buffer (array elements are 16 bytes apart there).
        PropertyValue::Array {
            components: 0,
            data,
        } => {
            for (i, v) in data.iter().enumerate() {
                put(offset + i * 4, *v, None);
            }
        }
        PropertyValue::Array { components, data } => {
            let n = (*components).max(1) as usize;
            let count = (u.count.max(1) as usize).min(data.len() / n);
            let stride = if u.count > 1 { u.stride as usize } else { 0 };
            for i in 0..count {
                element(&data[i * n..(i + 1) * n], offset + i * stride, &mut put);
            }
        }
        _ => {}
    }
}

/// Collects sorted `(property_index, storage_format_name)` pairs for every RW texture bound on a
/// compute dispatch so `KernelLookup` and `KernelKey` specialize kernels identically.
pub(in crate::executor) fn collect_dispatch_formats(
    textures: &FxHashMap<u64, crate::resources::GpuTexture>,
    properties: &[(PropName, PropertyValue)],
    out: &mut Vec<(usize, &'static str)>,
) {
    out.clear();
    for (index, (_, value)) in properties.iter().enumerate() {
        if let PropertyValue::Image { handle, .. } = value
            && let Some(t) = textures.get(handle)
            && let Some(f) = storage_format_name(t.texture.format())
        {
            out.push((index, f));
        }
    }
    if out.len() > 1 {
        out.sort_unstable_by(|(a, af), (b, bf)| {
            (properties[*a].0.as_str(), af).cmp(&(properties[*b].0.as_str(), bf))
        });
    }
}

pub(super) fn storage_read_sample_type(
    format: wgpu::TextureFormat,
) -> Option<(wgpu::TextureSampleType, &'static str)> {
    match format.sample_type(None, Some(wgpu::Features::empty()))? {
        wgpu::TextureSampleType::Float { .. } => {
            Some((wgpu::TextureSampleType::Float { filterable: false }, "f32"))
        }
        wgpu::TextureSampleType::Sint => Some((wgpu::TextureSampleType::Sint, "i32")),
        wgpu::TextureSampleType::Uint => Some((wgpu::TextureSampleType::Uint, "u32")),
        wgpu::TextureSampleType::Depth => None,
    }
}

pub(super) fn texture_dimension(texture: &crate::resources::GpuTexture) -> TextureDim {
    if texture.volume {
        TextureDim::D3
    } else if texture.cube_array {
        TextureDim::CubeArray
    } else if texture.cube {
        TextureDim::Cube
    } else if texture.layers > 1 {
        TextureDim::D2Array
    } else {
        TextureDim::D2
    }
}
