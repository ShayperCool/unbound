//! Host-side WGSL -> GLSL ES pre-translation and reflection metadata for `shaders.ushader`
//! bundles targeting OpenGL ES 3.x (Android) so runtime shader module & pipeline creation skips
//! Naga WGSL parsing, validation, and GLSL generation on the main GL thread.

use serde::{Deserialize, Serialize};

/// Magic single-line header prefix prepended to passthrough GLSL payloads handed to
/// `wgpu::Device::create_shader_module_passthrough` so `wgpu-hal::gles` can recover the exact
/// binding/sampler/varying reflection without re-running Naga.
pub const GLES_PRETRANSLATED_PREFIX: &str = "// __UNBOUND_GLES_PRETRANSLATED_V1__:";

/// Register tag matching `wgpu_hal::gles::BindingRegister`.
pub const GLES_REGISTER_UNIFORM_BUFFER: u8 = 0;
pub const GLES_REGISTER_STORAGE_BUFFER: u8 = 1;
pub const GLES_REGISTER_TEXTURE: u8 = 2;
pub const GLES_REGISTER_IMAGE: u8 = 3;

/// Bitmask of `naga::back::glsl::WriterFlags` baked into pre-translated GLSL ES output.
pub const GLES_WRITER_FLAG_ADJUST_COORDINATE_SPACE: u32 = 1 << 0;
pub const GLES_WRITER_FLAG_FORCE_POINT_SIZE: u32 = 1 << 1;
pub const GLES_WRITER_FLAG_TEXTURE_SHADOW_LOD: u32 = 1 << 2;
pub const GLES_WRITER_FLAG_DRAW_PARAMETERS: u32 = 1 << 3;

/// One uniform block / storage block / combined texture-sampler binding emitted by Naga GLSL.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GlesBindingRef {
    pub name: String,
    /// One of `GLES_REGISTER_*`.
    pub register: u8,
    pub slot: u8,
}

/// One vertex attribute or fragment output varying binding emitted by Naga GLSL.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GlesVaryingRef {
    pub location: u32,
    pub name: String,
}

/// One pre-translated GLSL ES shader stage plus the reflection metadata `wgpu-hal::gles` needs
/// to link and bind the program without invoking Naga.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GlesPretranslatedStage {
    /// GLSL ES source starting with `#version <glsl_version> es`.
    pub glsl: String,
    /// GLSL ES version number (e.g. `300` or `310`).
    pub glsl_version: u16,
    /// Bitmask of `GLES_WRITER_FLAG_*` used to generate `glsl`.
    pub writer_flags: u32,
    /// Whether `glsl` lacks explicit `layout(binding = N)` qualifiers and therefore requires
    /// `glUniformBlockBinding` / `glUniform1i` remapping even on GLES 3.1+ contexts.
    pub needs_binding_remap: bool,
    /// Uniform / texture / image GLSL symbol -> `(register, linear_slot)`.
    pub name_bindings: Vec<GlesBindingRef>,
    /// Combined texture-sampler slot pairs `(texture_linear_slot, sampler_linear_slot)`.
    pub sampler_pairs: Vec<(u8, u8)>,
    /// Vertex attribute or fragment output `(location, glsl_name)` bindings.
    pub varyings: Vec<GlesVaryingRef>,
    /// Number of `gl_ClipDistance` outputs (vertex stage only).
    pub clip_distance_count: u32,
}

/// Pre-translated GLSL ES stages for a compiled graphics program.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GlesPretranslatedProgram {
    pub vertex: GlesPretranslatedStage,
    pub fragment: GlesPretranslatedStage,
    #[serde(default)]
    pub fragment_without_depth: Option<GlesPretranslatedStage>,
}

#[cfg(feature = "compile")]
fn is_safe_glsl_ident(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Encodes `stage` into the single-line header + GLSL payload consumed by
/// `wgpu-hal::gles::Device::create_shader_module` for `ShaderInput::Glsl`.
pub fn encode_passthrough_glsl(stage: &GlesPretranslatedStage) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(stage.glsl.len() + 256);
    let _ = write!(
        out,
        "{}{};{};{};{};",
        GLES_PRETRANSLATED_PREFIX,
        stage.glsl_version,
        stage.writer_flags,
        u8::from(stage.needs_binding_remap),
        stage.clip_distance_count,
    );
    for (idx, b) in stage.name_bindings.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{}:{}:{}", b.register, b.slot, b.name);
    }
    out.push(';');
    for (idx, &(tex, sam)) in stage.sampler_pairs.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{tex}:{sam}");
    }
    out.push(';');
    for (idx, v) in stage.varyings.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{}:{}", v.location, v.name);
    }
    out.push('\n');
    out.push_str(&stage.glsl);
    out
}

/// Pre-translates `compiled`'s WGSL vertex, fragment, and optional depth-stripped fragment stages
/// into GLSL ES 3.00 (or 3.10 when storage buffers/images are present) with exact `wgpu-hal::gles`
/// binding reflection. Returns `None` for native SPIR-V passes or shaders that cannot be safely
/// pre-translated without device-specific caps (falling back seamlessly to runtime Naga).
#[cfg(feature = "compile")]
pub fn pretranslate_compiled_gles(compiled: &crate::Compiled) -> Option<GlesPretranslatedProgram> {
    if compiled.native_stages.is_some()
        || compiled.vertex.is_empty()
        || compiled.fragment.is_empty()
    {
        return None;
    }

    // Conservatively skip shaders whose depth cubemap / 2D-array shadow sampling may depend on
    // runtime `GL_EXT_texture_shadow_lod` availability.
    let uses_shadow_lod_ext = |wgsl: &str| {
        wgsl.contains("textureSampleCompareLevel")
            && (wgsl.contains("texture_depth_cube") || wgsl.contains("texture_depth_2d_array"))
    };
    if uses_shadow_lod_ext(&compiled.vertex)
        || uses_shadow_lod_ext(&compiled.fragment)
        || compiled
            .fragment_without_depth
            .as_ref()
            .is_some_and(|(src, _)| uses_shadow_lod_ext(src))
    {
        return None;
    }

    let binding_map = build_gles_binding_map(compiled);
    let has_storage = !compiled.buffers.is_empty() || !compiled.storage_textures.is_empty();
    let glsl_version: u16 = if has_storage { 310 } else { 300 };

    let vertex = translate_stage(
        &compiled.vertex,
        naga::ShaderStage::Vertex,
        &compiled.vertex_entry,
        glsl_version,
        &binding_map,
    )?;
    let fragment = translate_stage(
        &compiled.fragment,
        naga::ShaderStage::Fragment,
        &compiled.fragment_entry,
        glsl_version,
        &binding_map,
    )?;
    let fragment_without_depth = match &compiled.fragment_without_depth {
        Some((nd_src, nd_entry)) if !nd_src.is_empty() => Some(translate_stage(
            nd_src,
            naga::ShaderStage::Fragment,
            nd_entry,
            glsl_version,
            &binding_map,
        )?),
        _ => None,
    };

    Some(GlesPretranslatedProgram {
        vertex,
        fragment,
        fragment_without_depth,
    })
}

/// Builds the exact `naga::back::glsl::BindingMap` produced by `unbound-render`'s
/// `build_program_gpu` + `wgpu_hal::gles::Device::create_pipeline_layout`.
#[cfg(feature = "compile")]
fn build_gles_binding_map(compiled: &crate::Compiled) -> naga::back::glsl::BindingMap {
    let mut binding_map = naga::back::glsl::BindingMap::default();
    let mut num_samplers = 0u8;
    let mut num_textures = 0u8;
    let mut num_images = 0u8;
    let mut num_uniform_buffers = 0u8;
    let mut num_storage_buffers = 0u8;

    // Group 0: uniform bindings `0..2 + further` (binding 0 = cbuffer 0, binding 1 = per-draw,
    // bindings 2.. = further cbuffers).
    let further = compiled.uniform_bindings.len().saturating_sub(1);
    for binding in 0..(2 + further as u32) {
        binding_map.insert(
            naga::ResourceBinding { group: 0, binding },
            num_uniform_buffers,
        );
        num_uniform_buffers = num_uniform_buffers.saturating_add(1);
    }

    // Group 1: program textures (`2*k`), optional samplers (`2*k + 1`), and texture aliases
    // (`2*slots + j`).
    let slots = compiled.textures.len() as u32;
    for k in 0..slots {
        binding_map.insert(
            naga::ResourceBinding {
                group: 1,
                binding: 2 * k,
            },
            num_textures,
        );
        num_textures = num_textures.saturating_add(1);
        let slot = compiled
            .texture_slots
            .get(k as usize)
            .copied()
            .unwrap_or_default();
        if slot.sampler {
            binding_map.insert(
                naga::ResourceBinding {
                    group: 1,
                    binding: 2 * k + 1,
                },
                num_samplers,
            );
            num_samplers = num_samplers.saturating_add(1);
        }
    }
    for j in 0..compiled.texture_aliases.len() as u32 {
        binding_map.insert(
            naga::ResourceBinding {
                group: 1,
                binding: 2 * slots + j,
            },
            num_textures,
        );
        num_textures = num_textures.saturating_add(1);
    }

    // Group 2: optional `_MainTex` (binding 0 = texture, binding 1 = sampler).
    if compiled.main_texture {
        binding_map.insert(
            naga::ResourceBinding {
                group: 2,
                binding: 0,
            },
            num_textures,
        );
        num_textures = num_textures.saturating_add(1);
        binding_map.insert(
            naga::ResourceBinding {
                group: 2,
                binding: 1,
            },
            num_samplers,
        );
        num_samplers = num_samplers.saturating_add(1);
    }

    // Group 3: optional storage buffers (`0..buffers.len()`) and storage textures
    // (`buffers.len()..`).
    if !compiled.buffers.is_empty() || !compiled.storage_textures.is_empty() {
        for k in 0..compiled.buffers.len() as u32 {
            binding_map.insert(
                naga::ResourceBinding {
                    group: 3,
                    binding: k,
                },
                num_storage_buffers,
            );
            num_storage_buffers = num_storage_buffers.saturating_add(1);
        }
        let base = compiled.buffers.len() as u32;
        for j in 0..compiled.storage_textures.len() as u32 {
            binding_map.insert(
                naga::ResourceBinding {
                    group: 3,
                    binding: base + j,
                },
                num_images,
            );
            num_images = num_images.saturating_add(1);
        }
    }

    let _ = (
        num_samplers,
        num_textures,
        num_images,
        num_uniform_buffers,
        num_storage_buffers,
    );
    binding_map
}

#[cfg(feature = "compile")]
fn translate_stage(
    wgsl: &str,
    naga_stage: naga::ShaderStage,
    entry_point: &str,
    glsl_version: u16,
    binding_map: &naga::back::glsl::BindingMap,
) -> Option<GlesPretranslatedStage> {
    use naga::back::glsl;
    use naga::proc::{BoundsCheckPolicies, BoundsCheckPolicy};

    let module = naga::front::wgsl::parse_str(wgsl).ok()?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    let info = validator.validate(&module).ok()?;
    let entry_point_index = module
        .entry_points
        .iter()
        .position(|ep| ep.stage == naga_stage && ep.name == entry_point)?;

    // Reject modules containing pipeline override constants (handled at runtime via Naga).
    if !module.overrides.is_empty() {
        return None;
    }

    let writer_flags_naga =
        glsl::WriterFlags::ADJUST_COORDINATE_SPACE | glsl::WriterFlags::FORCE_POINT_SIZE;
    let writer_flags_bits =
        GLES_WRITER_FLAG_ADJUST_COORDINATE_SPACE | GLES_WRITER_FLAG_FORCE_POINT_SIZE;
    let options = glsl::Options {
        version: glsl::Version::Embedded {
            version: glsl_version,
            is_webgl: false,
        },
        writer_flags: writer_flags_naga,
        binding_map: binding_map.clone(),
        zero_initialize_workgroup_memory: true,
    };
    let pipeline_options = glsl::PipelineOptions {
        shader_stage: naga_stage,
        entry_point: entry_point.to_owned(),
        multiview: None,
    };
    let policies = BoundsCheckPolicies {
        index: BoundsCheckPolicy::Unchecked,
        buffer: BoundsCheckPolicy::Unchecked,
        image_load: BoundsCheckPolicy::Unchecked,
        binding_array: BoundsCheckPolicy::Unchecked,
    };

    let mut glsl = String::new();
    let mut writer = glsl::Writer::new(
        &mut glsl,
        &module,
        &info,
        &options,
        &pipeline_options,
        policies,
    )
    .ok()?;
    let reflection = writer.write().ok()?;

    // Immediates are not used by Unity shaders; fall back to runtime Naga if ever encountered.
    if !reflection.immediates_items.is_empty() {
        return None;
    }

    let ep_info = info.get_entry_point(entry_point_index);
    let mut name_bindings = Vec::new();
    for (handle, var) in module.global_variables.iter() {
        if ep_info[handle].is_empty() {
            continue;
        }
        let register = match var.space {
            naga::AddressSpace::Uniform => GLES_REGISTER_UNIFORM_BUFFER,
            naga::AddressSpace::Storage { .. } => GLES_REGISTER_STORAGE_BUFFER,
            _ => continue,
        };
        let br = var.binding.as_ref()?;
        let &slot = binding_map.get(br)?;
        let Some(name) = reflection.uniforms.get(&handle) else {
            continue;
        };
        if !is_safe_glsl_ident(name) {
            return None;
        }
        name_bindings.push(GlesBindingRef {
            name: name.clone(),
            register,
            slot,
        });
    }

    let mut sampler_pairs = Vec::new();
    for (name, mapping) in reflection.texture_mapping {
        if !is_safe_glsl_ident(&name) {
            return None;
        }
        let var = &module.global_variables[mapping.texture];
        let register = match module.types[var.ty].inner {
            naga::TypeInner::Image {
                class: naga::ImageClass::Storage { .. },
                ..
            } => GLES_REGISTER_IMAGE,
            _ => GLES_REGISTER_TEXTURE,
        };
        let tex_br = var.binding.as_ref()?;
        let &tex_slot = binding_map.get(tex_br)?;
        name_bindings.push(GlesBindingRef {
            name,
            register,
            slot: tex_slot,
        });
        if let Some(sampler_handle) = mapping.sampler {
            let sam_br = module.global_variables[sampler_handle].binding.as_ref()?;
            let &sam_slot = binding_map.get(sam_br)?;
            sampler_pairs.push((tex_slot, sam_slot));
        }
    }

    let mut varyings = Vec::new();
    for (name, location) in reflection.varying {
        if location.index != 0 || !is_safe_glsl_ident(&name) {
            return None;
        }
        varyings.push(GlesVaryingRef {
            location: location.location,
            name,
        });
    }

    name_bindings.sort();
    sampler_pairs.sort_unstable();
    sampler_pairs.dedup();
    varyings.sort();

    let clip_distance_count = if naga_stage == naga::ShaderStage::Vertex {
        reflection.clip_distance_count
    } else {
        0
    };

    Some(GlesPretranslatedStage {
        glsl,
        glsl_version,
        writer_flags: writer_flags_bits,
        needs_binding_remap: glsl_version < 310,
        name_bindings,
        sampler_pairs,
        varyings,
        clip_distance_count,
    })
}
