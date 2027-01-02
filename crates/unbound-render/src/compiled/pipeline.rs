//! Shader module/bind-group layout construction, render pipeline assembly, and async compilation.

use super::*;

pub(super) fn layout_entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty,
        count: None,
    }
}

pub(super) fn program_output_kinds(program: &Compiled, wgsl: &str) -> [Option<OutputKind>; 8] {
    if program.native_stages.is_some() {
        let mut kinds = [None; 8];
        for &(loc, scalar) in &program.native_fragment_output_kinds {
            if (loc as usize) < kinds.len() {
                kinds[loc as usize] = Some(match scalar {
                    Scalar::Int => OutputKind::Sint,
                    Scalar::Uint => OutputKind::Uint,
                    Scalar::Float => OutputKind::Float,
                });
            }
        }
        return kinds;
    }
    crate::pipelines::fragment_output_kinds(wgsl)
}

impl FragmentWgslMeta {
    pub(super) fn from_program(program: &Compiled) -> Self {
        let wgsl = program.fragment.as_str();
        Self {
            writes_depth: program.native_stages.is_none() && crate::pipelines::writes_depth(wgsl),
            output_kinds: program_output_kinds(program, wgsl),
            outputs: if program.native_stages.is_some() {
                program.native_fragment_outputs
            } else {
                crate::pipelines::fragment_outputs(wgsl)
            },
            can_omit_for_depth_only: program.native_stages.is_none()
                && crate::pipelines::can_omit_fragment_for_depth_only(wgsl),
            has_discard: program.native_stages.is_some() || wgsl_has_discard(wgsl),
        }
    }

    pub(super) fn from_wgsl(wgsl: &str) -> Self {
        Self {
            writes_depth: crate::pipelines::writes_depth(wgsl),
            output_kinds: crate::pipelines::fragment_output_kinds(wgsl),
            outputs: crate::pipelines::fragment_outputs(wgsl),
            can_omit_for_depth_only: crate::pipelines::can_omit_fragment_for_depth_only(wgsl),
            has_discard: wgsl_has_discard(wgsl),
        }
    }
}

/// Returns true when compiled WGSL contains a `discard` statement token (word-bounded so
/// identifiers like `discard_alpha` do not falsely trigger).
fn wgsl_has_discard(wgsl: &str) -> bool {
    let bytes = wgsl.as_bytes();
    let needle = b"discard";
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let prev_ok = i == 0 || !is_ident_byte(bytes[i - 1]);
            let next_ok =
                i + needle.len() == bytes.len() || !is_ident_byte(bytes[i + needle.len()]);
            if prev_ok && next_ok {
                return true;
            }
            i += needle.len();
        } else {
            i += 1;
        }
    }
    false
}

#[inline]
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Computes a 192-bit content fingerprint of a resolved [`Compiled`] shader program before
/// [`strip_compiled_wgsl`] clears its WGSL source strings. Two variants that resolve to the exact
/// same compiled shader program (regardless of requested keywords, `linear` flag, UAV request list,
/// or source shader alias) produce the same fingerprint and share one [`ProgramGpu`], one set of
/// `wgpu::ShaderModule`s, and one `wgpu::RenderPipeline` cache.
pub(crate) fn compiled_content_hash(program: &Compiled) -> [u64; 3] {
    use std::hash::{Hash, Hasher};

    fn hash_into<H: Hasher>(program: &Compiled, h: &mut H, seed: u64) {
        seed.hash(h);
        program.vertex.hash(h);
        program.fragment.hash(h);
        program.vertex_entry.hash(h);
        program.fragment_entry.hash(h);
        program.uniform_size.hash(h);
        program.uniform_bindings.len().hash(h);
        for b in &program.uniform_bindings {
            b.offset.hash(h);
            b.size.hash(h);
        }
        program.uniforms.len().hash(h);
        for u in &program.uniforms {
            u.name.hash(h);
            u.offset.hash(h);
            (u.scalar as u8).hash(h);
            u.rows.hash(h);
            u.columns.hash(h);
            u.count.hash(h);
            u.stride.hash(h);
            u.unread.hash(h);
        }
        program.instanced_properties.hash(h);
        program.mesh_instance_stride.hash(h);
        program.mesh_instance_uniform_scaling.hash(h);
        program.mesh_instance_max_count.hash(h);
        program.textures.hash(h);
        program.texture_dims.len().hash(h);
        for &d in &program.texture_dims {
            (d as u8).hash(h);
        }
        program.texture_slots.len().hash(h);
        for s in &program.texture_slots {
            (s.sample as u8).hash(h);
            s.multisampled.hash(h);
            s.comparison.hash(h);
            s.sampler.hash(h);
            s.inline.map(|i| (i.filter, i.wrap, i.aniso)).hash(h);
        }
        program.texture_aliases.hash(h);
        program.blocks.len().hash(h);
        for b in &program.blocks {
            b.name.hash(h);
            b.offset.hash(h);
            b.size.hash(h);
        }
        program.buffers.len().hash(h);
        for b in &program.buffers {
            b.name.hash(h);
            b.read_only.hash(h);
            b.register.hash(h);
        }
        program.storage_textures.len().hash(h);
        for st in &program.storage_textures {
            st.name.hash(h);
            (st.dim as u8).hash(h);
            st.format.hash(h);
            st.write_only.hash(h);
            st.register.hash(h);
        }
        program.main_texture.hash(h);
        program.extra_vertex_inputs.hash(h);
        program.vertex_inputs.hash(h);
        program.framebuffer_fetch.hash(h);
        program
            .keywords
            .iter()
            .any(|k| k == "INSTANCING_ON")
            .hash(h);
        program.fragment_without_depth.hash(h);
        program.native_fragment_outputs.hash(h);
        program.native_fragment_output_kinds.len().hash(h);
        for &(loc, sc) in &program.native_fragment_output_kinds {
            loc.hash(h);
            (sc as u8).hash(h);
        }
        if let Some(ns) = &program.native_stages {
            1u8.hash(h);
            let hash_stage = |s: &unbound_shaders::stages::NativeSpirv, h: &mut H| {
                s.entry_point.hash(h);
                s.words.hash(h);
                s.gl_binding_remaps.hash(h);
            };
            hash_stage(&ns.vertex, h);
            if let Some(s) = &ns.hull {
                1u8.hash(h);
                hash_stage(s, h);
            } else {
                0u8.hash(h);
            }
            if let Some(s) = &ns.domain {
                1u8.hash(h);
                hash_stage(s, h);
            } else {
                0u8.hash(h);
            }
            if let Some(s) = &ns.geometry {
                1u8.hash(h);
                hash_stage(s, h);
            } else {
                0u8.hash(h);
            }
            hash_stage(&ns.fragment, h);
            ns.patch_control_points.hash(h);
            ns.gl_sampler_pairs.hash(h);
        } else {
            0u8.hash(h);
        }
    }

    let mut h0 = std::collections::hash_map::DefaultHasher::new();
    hash_into(program, &mut h0, 0x554E_424F_554E_4431);
    let mut h1 = rustc_hash::FxHasher::default();
    hash_into(program, &mut h1, 0x9E37_79B9_7F4A_7C15);
    let lengths = ((program.vertex.len() as u64) << 32) ^ (program.fragment.len() as u64);
    [h0.finish(), h1.finish(), lengths]
}

/// Drops bulky WGSL source strings from an unshared `Arc<Compiled>` (such as variants lazily
/// decoded from a file-backed `shaders.ushader` bundle) once `wgpu::ShaderModule`s and
/// [`FragmentWgslMeta`] have been built. Preserves `fragment` only on runtime-compile builds
/// when a depth-writing shader lacks a precompiled `fragment_without_depth` fallback.
pub(super) fn strip_compiled_wgsl(
    program: Arc<Compiled>,
    fragment_meta: FragmentWgslMeta,
) -> Arc<Compiled> {
    let keep_fragment_for_runtime_depth_strip = cfg!(feature = "runtime-shader-compile")
        && fragment_meta.writes_depth
        && program.fragment_without_depth.is_none();
    match Arc::try_unwrap(program) {
        Ok(mut owned) => {
            owned.vertex = String::new();
            if !keep_fragment_for_runtime_depth_strip {
                owned.fragment = String::new();
            }
            if !fragment_meta.writes_depth {
                owned.fragment_without_depth = None;
                owned.gles_pretranslated = None;
            } else if let Some(ref mut gles) = owned.gles_pretranslated {
                if gles.fragment_without_depth.is_some() {
                    gles.vertex.glsl = String::new();
                    gles.fragment.glsl = String::new();
                } else {
                    owned.gles_pretranslated = None;
                }
            }
            Arc::new(owned)
        }
        Err(shared) => shared,
    }
}

/// Process-wide counts of shader stages built through pre-translated GLSL ES passthrough vs.
/// runtime WGSL module creation, used by warmup diagnostics and regression tests.
static GLES_PASSTHROUGH_STAGE_HITS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static WGSL_STAGE_FALLBACKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Returns cumulative `(gles_passthrough_stages, wgsl_stages)` built by [`build_program_gpu`].
pub(crate) fn gles_passthrough_stage_counts() -> (u64, u64) {
    use std::sync::atomic::Ordering;
    (
        GLES_PASSTHROUGH_STAGE_HITS.load(Ordering::Relaxed),
        WGSL_STAGE_FALLBACKS.load(Ordering::Relaxed),
    )
}

/// Maximum texture slot count supported by `wgpu-hal::gles` (`MAX_TEXTURE_SLOTS`).
const GLES_MAX_TEXTURE_SLOTS: u8 = 32;

fn is_valid_gles_passthrough_ident(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Pure compatibility & reflection validation gate for pre-translated GLSL ES passthrough stages.
///
/// Mirrors `wgpu-hal::gles`'s `parse_pretranslated_glsl` header checks and `pretranslate_writer_flags`
/// caps so any version mismatch, writer-flag mismatch, non-ES desktop GL driver, or malformed
/// reflection metadata cleanly returns `false` and falls back to WGSL without crashing or
/// producing unbound/black shaders.
pub(crate) fn is_pretranslated_gles_stage_compatible(
    is_es: bool,
    hal_glsl_version: u16,
    hal_writer_flags: u32,
    entry_point: &str,
    stage: &unbound_shaders::gles_pretranslate::GlesPretranslatedStage,
) -> bool {
    if !is_es || entry_point.is_empty() || stage.glsl.is_empty() {
        return false;
    }
    if stage.glsl_version < 300 || stage.glsl_version > hal_glsl_version {
        return false;
    }
    if stage.glsl_version < 310 && !stage.needs_binding_remap {
        return false;
    }
    if !stage.glsl.trim_start().starts_with("#version") {
        return false;
    }
    let ignore_shadow_lod =
        !unbound_shaders::gles_pretranslate::GLES_WRITER_FLAG_TEXTURE_SHADOW_LOD;
    if (hal_writer_flags & ignore_shadow_lod) != (stage.writer_flags & ignore_shadow_lod) {
        return false;
    }
    if stage.name_bindings.iter().any(|b| {
        b.register > unbound_shaders::gles_pretranslate::GLES_REGISTER_IMAGE
            || !is_valid_gles_passthrough_ident(&b.name)
    }) {
        return false;
    }
    if stage
        .sampler_pairs
        .iter()
        .any(|&(tex, _sam)| tex >= GLES_MAX_TEXTURE_SLOTS)
    {
        return false;
    }
    if stage
        .varyings
        .iter()
        .any(|v| !is_valid_gles_passthrough_ident(&v.name))
    {
        return false;
    }
    true
}

/// Attempts to build a GLES `wgpu::ShaderModule` directly from a pre-translated GLSL ES stage
/// stored in `shaders.ushader`, bypassing Naga WGSL parsing, validation, and GLSL codegen.
/// Returns `None` on non-GLES backends or when device caps do not match the baked stage.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn try_create_pretranslated_gles_module(
    device: &wgpu::Device,
    label: &str,
    entry_point: &str,
    stage: &unbound_shaders::gles_pretranslate::GlesPretranslatedStage,
) -> Option<wgpu::ShaderModule> {
    if !device
        .features()
        .contains(wgpu::Features::PASSTHROUGH_SHADERS)
    {
        return None;
    }
    let compatible = unsafe {
        device.as_hal::<wgpu::hal::api::Gles>().is_some_and(|hal| {
            is_pretranslated_gles_stage_compatible(
                hal.is_es(),
                hal.glsl_version(),
                hal.pretranslate_writer_flags(),
                entry_point,
                stage,
            )
        })
    };
    if !compatible {
        return None;
    }
    let encoded = unbound_shaders::gles_pretranslate::encode_passthrough_glsl(stage);
    let _pso_scope = crate::stage_profile::scope_pso();
    GLES_PASSTHROUGH_STAGE_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // SAFETY: `encoded` was generated by `unbound_shaders::gles_pretranslate` and verified by
    // `is_pretranslated_gles_stage_compatible` with exact binding/sampler/varying reflection
    // matching `build_program_gpu`'s pipeline layout.
    Some(unsafe {
        device.create_shader_module_passthrough(wgpu::ShaderModuleDescriptorPassthrough {
            label: Some(label),
            entry_points: std::borrow::Cow::Owned(vec![wgpu::PassthroughShaderEntryPoint {
                name: std::borrow::Cow::Borrowed(entry_point),
                workgroup_size: (0, 0, 0),
            }]),
            glsl: Some(std::borrow::Cow::Owned(encoded)),
            ..Default::default()
        })
    })
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn try_create_pretranslated_gles_module(
    _device: &wgpu::Device,
    _label: &str,
    _entry_point: &str,
    _stage: &unbound_shaders::gles_pretranslate::GlesPretranslatedStage,
) -> Option<wgpu::ShaderModule> {
    None
}

pub(super) fn dynamic_uniform() -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Uniform,
        has_dynamic_offset: true,
        min_binding_size: None,
    }
}

/// Builds a [`ProgramGpu`] (bind group layouts, pipeline layout, WGSL/native shader modules, and
/// uniform/instancing metadata) from a compiled shader variant. Shared by synchronous compilation
/// and background async shader worker threads.
pub(crate) fn build_program_gpu(
    device: &wgpu::Device,
    storage_caps: crate::resources::StorageTextureCaps,
    shader: &str,
    program: Arc<Compiled>,
    linear: bool,
    main_texture_layout: &wgpu::BindGroupLayout,
    native_placeholder: &mut Option<wgpu::ShaderModule>,
) -> Result<ProgramGpu, String> {
    let limits = device.limits();
    if let Some(why) = uniform_bindings_refused(&program, &limits)
        .or_else(|| texture_bindings_refused(&program, &limits))
    {
        return Err(why);
    }
    for st in &program.storage_textures {
        let format = crate::executor::compute::wgpu_storage_format(&st.format);
        let supported = if st.write_only {
            storage_caps.supports_write_only(format)
        } else {
            storage_caps.supports_read_write(format)
        };
        if !supported {
            return Err(format!(
                "storage texture `{}` ({format:?}, {}) is not supported on this device",
                st.name,
                if st.write_only {
                    "write-only"
                } else {
                    "read-write"
                },
            ));
        }
    }
    tracing::info!(
        "shader `{shader}`: compiled its program ({}{})",
        if program.keywords.is_empty() {
            "no keywords".to_string()
        } else {
            program.keywords.join(" ")
        },
        if linear { ", linear" } else { "" }
    );
    let runtime_checks = shader_runtime_checks();
    let module = |label: &str, wgsl: &str| {
        let _pso_scope = crate::stage_profile::scope_pso();
        WGSL_STAGE_FALLBACKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // SAFETY: Shaders are compiled from trusted project HLSL/ShaderLab sources by
        // `unbound-shaders`; see `shader_runtime_checks()` for per-backend bounds semantics.
        unsafe {
            device.create_shader_module_trusted(
                wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(wgsl.into()),
                },
                runtime_checks,
            )
        }
    };
    let further = program.uniform_bindings.len().saturating_sub(1);
    let uniform_entries: Vec<_> = (0..2 + further as u32)
        .map(|binding| layout_entry(binding, dynamic_uniform()))
        .collect();
    let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("unbound program uniforms"),
        entries: &uniform_entries,
    });
    let mut texture_entries = Vec::new();
    let mut slot_textures = Vec::with_capacity(program.textures.len());
    for k in 0..program.textures.len() as u32 {
        let dim = program
            .texture_dims
            .get(k as usize)
            .copied()
            .unwrap_or(TextureDim::D2);
        let slot = program
            .texture_slots
            .get(k as usize)
            .copied()
            .unwrap_or_default();
        let texture = layout_entry(
            2 * k,
            wgpu::BindingType::Texture {
                sample_type: if slot.multisampled
                    && slot.sample == unbound_shaders::SampleKind::Float
                {
                    wgpu::TextureSampleType::Float { filterable: false }
                } else {
                    sample_type(slot.sample)
                },
                view_dimension: view_dimension(dim),
                multisampled: slot.multisampled,
            },
        );
        texture_entries.push(texture);
        slot_textures.push(texture);
        if !slot.sampler {
            continue;
        }
        texture_entries.push(layout_entry(
            2 * k + 1,
            wgpu::BindingType::Sampler(if slot.comparison {
                wgpu::SamplerBindingType::Comparison
            } else if slot.integer() || slot.multisampled {
                wgpu::SamplerBindingType::NonFiltering
            } else {
                wgpu::SamplerBindingType::Filtering
            }),
        ));
    }
    let slots = program.textures.len() as u32;
    for (j, &slot) in program.texture_aliases.iter().enumerate() {
        texture_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 2 * slots + j as u32,
            ..slot_textures[slot as usize]
        });
    }
    let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("unbound program textures"),
        entries: &texture_entries,
    });
    let buffer_layout =
        (!program.buffers.is_empty() || !program.storage_textures.is_empty()).then(|| {
            let mut entries: Vec<_> = program
                .buffers
                .iter()
                .enumerate()
                .map(|(k, b)| wgpu::BindGroupLayoutEntry {
                    binding: k as u32,
                    visibility: if b.read_only {
                        wgpu::ShaderStages::VERTEX_FRAGMENT
                    } else {
                        wgpu::ShaderStages::FRAGMENT
                    },
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage {
                            read_only: b.read_only,
                        },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                })
                .collect();
            let base = program.buffers.len() as u32;
            for (j, st) in program.storage_textures.iter().enumerate() {
                entries.push(wgpu::BindGroupLayoutEntry {
                    binding: base + j as u32,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::StorageTexture {
                        access: if st.write_only {
                            wgpu::StorageTextureAccess::WriteOnly
                        } else {
                            wgpu::StorageTextureAccess::ReadWrite
                        },
                        format: crate::executor::compute::wgpu_storage_format(&st.format),
                        view_dimension: view_dimension(st.dim),
                    },
                    count: None,
                });
            }
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("unbound program buffers"),
                entries: &entries,
            })
        });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("unbound program"),
        bind_group_layouts: &[
            Some(&uniform_layout),
            Some(&texture_layout),
            program.main_texture.then_some(main_texture_layout),
            buffer_layout.as_ref(),
        ],
        immediate_size: 0,
    });
    let plan: Vec<Source> = program
        .uniforms
        .iter()
        .map(|u| Source::of(&u.name))
        .collect();
    let bindings = ProgramBindings::of(&program, &plan);
    let (vertex, fragment, native_stages) = if let Some(ns) = &program.native_stages {
        let placeholder = native_placeholder
            .get_or_insert_with(|| {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("unbound native stages placeholder"),
                    source: wgpu::ShaderSource::Wgsl(
                        "@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }\n\
                         @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.0); }\n"
                            .into(),
                    ),
                })
            })
            .clone();
        let to_stage = |s: &unbound_shaders::stages::NativeSpirv| wgpu::NativeSpirvStage {
            words: s.words.clone(),
            entry_point: s.entry_point.clone(),
            gl_binding_remaps: s.gl_binding_remaps.clone(),
        };
        let native = wgpu::NativeGraphicsStages {
            vertex: to_stage(&ns.vertex),
            hull: ns.hull.as_ref().map(to_stage),
            domain: ns.domain.as_ref().map(to_stage),
            geometry: ns.geometry.as_ref().map(to_stage),
            fragment: Some(to_stage(&ns.fragment)),
            patch_control_points: ns.patch_control_points,
            gl_sampler_pairs: ns.gl_sampler_pairs.clone(),
        };
        (placeholder.clone(), placeholder, Some(native))
    } else {
        let vs_label = format!("{shader} (vertex)");
        let fs_label = format!("{shader} (fragment)");
        let gles_pre = program.gles_pretranslated.as_ref();
        let vs_mod = gles_pre
            .and_then(|g| {
                try_create_pretranslated_gles_module(
                    device,
                    &vs_label,
                    &program.vertex_entry,
                    &g.vertex,
                )
            })
            .unwrap_or_else(|| module(&vs_label, &program.vertex));
        let fs_mod = gles_pre
            .and_then(|g| {
                try_create_pretranslated_gles_module(
                    device,
                    &fs_label,
                    &program.fragment_entry,
                    &g.fragment,
                )
            })
            .unwrap_or_else(|| module(&fs_label, &program.fragment));
        (vs_mod, fs_mod, None)
    };
    let content_hash = compiled_content_hash(&program);
    let vertex_stream_mask = crate::pipelines::vertex_stream_mask(
        &program.vertex,
        program.vertex_inputs,
        program.extra_vertex_inputs,
    );
    let fragment_meta = FragmentWgslMeta::from_program(&program);
    let has_instancing_keyword = program.keywords.iter().any(|k| k == "INSTANCING_ON");
    let buffer_names = program
        .buffers
        .iter()
        .map(|b| PropName::intern(&b.name))
        .collect();
    let vertex_inputs = program.vertex_inputs;
    let sprite_color = program.uniforms.iter().any(|u| u.name == SPRITE_COLOR);
    let dots = crate::dots::DotsLayout::of(&program);
    let gpu_instancing = GpuInstancingLayout::of(&program);
    let program = strip_compiled_wgsl(program, fragment_meta);
    Ok(ProgramGpu {
        shader: shader.into(),
        aliased_shaders: Vec::new(),
        content_hash,
        plan,
        bindings,
        buffer_names,
        vertex_inputs,
        vertex_stream_mask,
        sprite_color,
        dots,
        gpu_instancing,
        has_instancing_keyword,
        vertex,
        fragment,
        fragment_meta,
        native_stages,
        depthless: None,
        program,
        uniform_layout,
        uniform_group: None,
        texture_layout,
        buffer_layout,
        layout,
        pipelines: HashMap::default(),
        last_pipelines: [None, None],
    })
}

/// Cloned immutable inputs for building a `wgpu::RenderPipeline` off the render thread.
pub(crate) struct PsoBuildInputs {
    pub(crate) shader: String,
    pub(crate) layout: wgpu::PipelineLayout,
    pub(crate) vertex: wgpu::ShaderModule,
    pub(crate) fragment: wgpu::ShaderModule,
    pub(crate) fragment_meta: FragmentWgslMeta,
    pub(crate) program: Arc<Compiled>,
    pub(crate) vertex_stream_mask: u8,
    pub(crate) native_stages: Option<wgpu::NativeGraphicsStages>,
    pub(crate) depthless: Option<Result<Depthless, String>>,
}

/// Builds a `wgpu::RenderPipeline` for a compiled program and `PipelineKey`, optionally creating
/// a depth-stripped fragment module when drawing into a target without a depth buffer. Shared by
/// synchronous pipeline creation and background async shader workers.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_render_pipeline_for_program(
    device: &wgpu::Device,
    shader: &str,
    layout: &wgpu::PipelineLayout,
    vertex: &wgpu::ShaderModule,
    fragment_module: &wgpu::ShaderModule,
    fragment_meta: FragmentWgslMeta,
    program: &Compiled,
    vertex_stream_mask: u8,
    native_stages: Option<&wgpu::NativeGraphicsStages>,
    existing_depthless: Option<&Result<Depthless, String>>,
    key: PipelineKey,
    pipeline_cache: Option<&crate::vulkan_pipeline_cache::VulkanPipelineCache>,
) -> Result<
    (wgpu::RenderPipeline, Option<Result<Depthless, String>>),
    (String, Option<Result<Depthless, String>>),
> {
    if let Some(native) = native_stages {
        let kinds = fragment_meta.output_kinds;
        if let Some((location, kind, format)) =
            crate::pipelines::output_mismatch(key.format, &key.extra, kinds)
        {
            return Err((
                format!(
                    "its output {location} ({kind:?}) cannot be written into a {format:?} target"
                ),
                None,
            ));
        }
        let pipeline = match create_pipeline_native_stages(
            device,
            layout,
            (vertex, "vs"),
            (fragment_module, "fs"),
            key,
            vertex_stream_mask,
            program.native_fragment_outputs,
            native,
            pipeline_cache,
        ) {
            Ok(Some(p)) => p,
            Ok(None) => {
                return Err((
                    "the active graphics backend does not support native geometry/tessellation pipelines"
                        .to_string(),
                    None,
                ));
            }
            Err(err) => {
                tracing::error!(
                    "shader `{shader}` native multi-stage render pipeline creation failed: {err}"
                );
                return Err((err, None));
            }
        };
        return Ok((pipeline, None));
    }
    let mut new_depthless: Option<Result<Depthless, String>> = None;
    if key.depth.is_none() && existing_depthless.is_none() && fragment_meta.writes_depth {
        let device_type = unbound_graphics::current_device();
        new_depthless = Some(if device_type.draws_depth_output_without_depth_buffer() {
            let stripped = if let Some((wgsl, entry)) = &program.fragment_without_depth {
                Ok((wgsl.clone(), entry.clone()))
            } else {
                #[cfg(feature = "runtime-shader-compile")]
                {
                    unbound_shaders::without_depth_output(&program.fragment)
                        .map_err(|e| format!("its depth output cannot be left out: {e:#}"))
                        .and_then(|found| found.ok_or_else(|| "it has no depth output".to_string()))
                }
                #[cfg(not(feature = "runtime-shader-compile"))]
                {
                    Err("depth-stripped fragment variant was not precompiled".to_string())
                }
            };
            stripped.map(|(wgsl, entry)| {
                let meta = FragmentWgslMeta::from_wgsl(&wgsl);
                let label = format!("{shader} (fragment, no depth)");
                let module = program
                    .gles_pretranslated
                    .as_ref()
                    .and_then(|g| g.fragment_without_depth.as_ref())
                    .and_then(|stage| {
                        try_create_pretranslated_gles_module(device, &label, &entry, stage)
                    })
                    .unwrap_or_else(|| {
                        WGSL_STAGE_FALLBACKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        // SAFETY: `wgsl` is derived from the program's trusted compiled fragment
                        // shader; see `shader_runtime_checks()` for per-backend bounds semantics.
                        let _pso_scope = crate::stage_profile::scope_pso();
                        unsafe {
                            device.create_shader_module_trusted(
                                wgpu::ShaderModuleDescriptor {
                                    label: Some(&label),
                                    source: wgpu::ShaderSource::Wgsl(wgsl.as_str().into()),
                                },
                                shader_runtime_checks(),
                            )
                        }
                    });
                Depthless {
                    module,
                    entry,
                    meta,
                }
            })
        } else {
            Err(format!(
                "it writes depth into a target without a depth buffer, for which the {device_type} device makes no pipeline"
            ))
        });
    }
    let active_depthless = existing_depthless.or(new_depthless.as_ref());
    let (fragment, entry, active_meta) = match (active_depthless, key.depth) {
        (Some(depthless), None) => match depthless {
            Ok(d) => (&d.module, d.entry.as_str(), d.meta),
            Err(why) => return Err((why.clone(), new_depthless)),
        },
        _ => (
            fragment_module,
            program.fragment_entry.as_str(),
            fragment_meta,
        ),
    };
    if let Some((location, kind, format)) =
        crate::pipelines::output_mismatch(key.format, &key.extra, active_meta.output_kinds)
    {
        return Err((
            format!("its output {location} ({kind:?}) cannot be written into a {format:?} target"),
            new_depthless,
        ));
    }
    let pipeline = match create_pipeline(
        device,
        layout,
        (vertex, &program.vertex_entry),
        (fragment, entry),
        key,
        vertex_stream_mask,
        active_meta.outputs,
        active_meta.can_omit_for_depth_only,
        pipeline_cache,
    ) {
        Ok(p) => p,
        Err(err) => {
            tracing::error!(
                "shader `{shader}` render pipeline creation failed (vs=`{}`, fs=`{entry}`): {err}",
                program.vertex_entry,
            );
            return Err((err, new_depthless));
        }
    };
    Ok((pipeline, new_depthless))
}

/// Whether a program compiled for the shader `compiled` counts for the shader a diagnostic
/// query names: every shader for an empty query, else that shader, by the name it was compiled
/// under or, for a project file known by its content key, by the name the file declares (which
/// is what a script's `Shader.name` gives).
pub(super) fn counted_for(compiled: &str, queried: &str) -> bool {
    queried.is_empty()
        || compiled == queried
        || crate::shaderlab::generated_base(compiled) == Some(queried)
}

impl CompiledPrograms {
    /// Records `shader` as an alias on an existing deduplicated [`ProgramGpu`] so diagnostic
    /// queries (`prepared_counts`) remain exact when distinct shader names share compiled output.
    fn record_shader_alias(&mut self, id: u32, shader: &str) {
        if let Some(gpu) = self.programs.get_mut(id as usize)
            && !counted_for(&gpu.shader, shader)
            && !gpu.aliased_shaders.iter().any(|a| counted_for(a, shader))
        {
            gpu.aliased_shaders.push(shader.to_string());
        }
    }

    /// Lazily extracts and caches the set of all bundled keywords for `shader` from
    /// `PrecompiledShaderIndex::shader_declarations_json`. Returns `None` when the bundle does
    /// not carry parsed ShaderLab declarations for `shader` (in which case raw keywords are
    /// passed through untouched and deduplication still runs via `resolved_program_cache`).
    fn precompiled_known_keywords(&mut self, shader: &str) -> Option<&HashSet<String>> {
        if !self.precompiled_shader_keywords.contains_key(shader) {
            let parsed = self.precompiled.as_ref().and_then(|bundle| {
                let mut json_str = bundle.shader_declarations_json(shader);
                let mut val: serde_json::Value = serde_json::from_str(&json_str).ok()?;
                if val.get("found").and_then(serde_json::Value::as_bool) != Some(true) {
                    let base = crate::shaderlab::generated_base(shader)?;
                    json_str = bundle.shader_declarations_json(base);
                    val = serde_json::from_str(&json_str).ok()?;
                }
                if val.get("found").and_then(serde_json::Value::as_bool) != Some(true)
                    || val
                        .get("subshaders_known")
                        .and_then(serde_json::Value::as_bool)
                        != Some(true)
                {
                    return None;
                }
                let mut kws = HashSet::default();
                if let Some(arr) = val.get("keywords").and_then(serde_json::Value::as_array) {
                    for entry in arr {
                        if let Some(name) = entry.get("name").and_then(serde_json::Value::as_str)
                            && !name.is_empty()
                        {
                            kws.insert(name.to_string());
                        }
                    }
                }
                if let Some(subs) = val.get("subshaders").and_then(serde_json::Value::as_array) {
                    for sub in subs {
                        if let Some(passes) =
                            sub.get("passes").and_then(serde_json::Value::as_array)
                        {
                            for pass in passes {
                                if let Some(sets) = pass
                                    .get("keyword_sets")
                                    .and_then(serde_json::Value::as_array)
                                {
                                    for set in sets {
                                        if let Some(items) = set.as_array() {
                                            for item in items {
                                                if let Some(kw) = item.as_str()
                                                    && !kw.is_empty()
                                                    && kw != "_"
                                                {
                                                    kws.insert(kw.to_string());
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Some(kws)
            });
            self.precompiled_shader_keywords
                .insert(shader.to_string(), parsed);
        }
        self.precompiled_shader_keywords
            .get(shader)
            .and_then(Option::as_ref)
    }

    /// Prunes requested keywords down to those declared in the precompiled shader bundle for
    /// `shader` (while preserving instancing-mode keywords), returning `Some(pruned)` only when
    /// at least one keyword was removed.
    pub(crate) fn prune_precompiled_keywords(
        &mut self,
        shader: &str,
        keywords: &[String],
    ) -> Option<Vec<String>> {
        if self.precompiled.is_none() || keywords.is_empty() {
            return None;
        }
        let known = self.precompiled_known_keywords(shader)?;
        let mut pruned: Option<Vec<String>> = None;
        for (idx, kw) in keywords.iter().enumerate() {
            let keep = known.contains(kw.as_str())
                || kw == "INSTANCING_ON"
                || kw == "PROCEDURAL_INSTANCING_ON";
            if !keep {
                if pruned.is_none() {
                    let mut v = Vec::with_capacity(keywords.len().saturating_sub(1));
                    v.extend(keywords[..idx].iter().cloned());
                    pruned = Some(v);
                }
            } else if let Some(v) = pruned.as_mut() {
                v.push(kw.clone());
            }
        }
        pruned
    }

    /// Aliases a raw requested [`crate::async_shader::VariantKey`] to an already-installed
    /// program `id` (used when precompiled keyword pruning matches an existing cached variant).
    pub(crate) fn alias_pruned_variant(
        &mut self,
        raw_key: crate::async_shader::VariantKey,
        id: u32,
    ) {
        self.variant_cache.insert(raw_key, id);
        self.dedup_stats.pruned_cache_hits += 1;
    }

    /// The variant of a pass's program a material with `keywords` draws with (compiled on first
    /// use), or `None` when it does not compile (the reason is logged once).
    pub fn variant(
        &mut self,
        device: &wgpu::Device,
        shader: &str,
        source: &Program,
        keywords: &[String],
        linear: bool,
        main_texture_layout: &wgpu::BindGroupLayout,
    ) -> Option<u32> {
        self.variant_with_uav_formats(
            device,
            shader,
            source,
            keywords,
            linear,
            main_texture_layout,
            &[],
        )
    }

    /// Like [`variant`], specializing fragment `RWTexture*` storage textures bound to UAV
    /// registers (`register(uN)`) to the bound render texture formats.
    pub fn variant_with_uav_formats(
        &mut self,
        device: &wgpu::Device,
        shader: &str,
        source: &Program,
        keywords: &[String],
        linear: bool,
        main_texture_layout: &wgpu::BindGroupLayout,
        uav_texture_formats: &[(u32, String)],
    ) -> Option<u32> {
        let program_hash = source.content_hash();
        let mut kw_stack = [""; 16];
        let mut kw_heap: Vec<&str> = Vec::new();
        let kw_refs: &[&str] = if keywords.len() <= kw_stack.len() {
            for (slot, kw) in kw_stack.iter_mut().zip(keywords) {
                *slot = kw.as_str();
            }
            let slice = &mut kw_stack[..keywords.len()];
            slice.sort_unstable();
            let mut write = 0usize;
            for read in 0..slice.len() {
                if write == 0 || slice[read] != slice[write - 1] {
                    slice[write] = slice[read];
                    write += 1;
                }
            }
            &kw_stack[..write]
        } else {
            kw_heap.extend(keywords.iter().map(String::as_str));
            kw_heap.sort_unstable();
            kw_heap.dedup();
            kw_heap.as_slice()
        };
        let mut uav_heap: Vec<(u32, &str)> = Vec::new();
        let uav_refs: &[(u32, &str)] = if uav_texture_formats.is_empty() {
            &[]
        } else {
            uav_heap.extend(uav_texture_formats.iter().map(|(r, f)| (*r, f.as_str())));
            uav_heap.sort_unstable();
            uav_heap.as_slice()
        };

        // Zero-allocation fast lookup against the raw requested variant key.
        {
            let lookup = crate::async_shader::VariantKeyLookup {
                program_hash,
                keywords: kw_refs,
                linear,
                uav_formats: uav_refs,
            };
            if let Some(&id) = self.variant_cache.get(&lookup) {
                return Some(id);
            }
            if self.failed.contains(&lookup) {
                return None;
            }
        }

        // For precompiled shader bundles, prune keywords that do not appear in any bundled
        // variant of this shader (while always preserving instancing-mode keywords so
        // `pick_best_variant`'s instancing mismatch rules remain identical). When multiple
        // materials request different unbundled keyword sets that resolve to the same fallback
        // variant, this hits `variant_cache` in O(1) without re-calling `bundle.lookup_graphics`,
        // without re-decompressing shader chunks, and without emitting repeated fallback warnings.
        let mut pruned_kw_owned: Option<Vec<String>> = None;
        if self.precompiled.is_some()
            && !kw_refs.is_empty()
            && let Some(known) = self.precompiled_known_keywords(shader)
        {
            let mut pruned_stack = [""; 16];
            let mut pruned_heap: Vec<&str> = Vec::new();
            let pruned_refs: &[&str] = if kw_refs.len() <= pruned_stack.len() {
                let mut len = 0usize;
                for &kw in kw_refs {
                    if known.contains(kw)
                        || kw == "INSTANCING_ON"
                        || kw == "PROCEDURAL_INSTANCING_ON"
                    {
                        pruned_stack[len] = kw;
                        len += 1;
                    }
                }
                &pruned_stack[..len]
            } else {
                pruned_heap.reserve(kw_refs.len());
                for &kw in kw_refs {
                    if known.contains(kw)
                        || kw == "INSTANCING_ON"
                        || kw == "PROCEDURAL_INSTANCING_ON"
                    {
                        pruned_heap.push(kw);
                    }
                }
                pruned_heap.as_slice()
            };
            if pruned_refs.len() != kw_refs.len() {
                let pruned_lookup = crate::async_shader::VariantKeyLookup {
                    program_hash,
                    keywords: pruned_refs,
                    linear,
                    uav_formats: uav_refs,
                };
                if let Some(&id) = self.variant_cache.get(&pruned_lookup) {
                    let variant_key = crate::async_shader::VariantKey::from_hash(
                        program_hash,
                        keywords,
                        linear,
                        uav_texture_formats,
                    );
                    self.variant_cache.insert(variant_key, id);
                    self.dedup_stats.pruned_cache_hits += 1;
                    return Some(id);
                }
                pruned_kw_owned = Some(pruned_refs.iter().map(|&s| s.to_owned()).collect());
            }
        }

        let variant_key = crate::async_shader::VariantKey::from_hash(
            program_hash,
            keywords,
            linear,
            uav_texture_formats,
        );
        let pruned_key = pruned_kw_owned.as_deref().map(|pkw| {
            crate::async_shader::VariantKey::from_hash(
                program_hash,
                pkw,
                linear,
                uav_texture_formats,
            )
        });

        let (program, from_bundle) = if let Some(bundle) = self.precompiled.as_ref() {
            let lookup_kws = pruned_kw_owned.as_deref().unwrap_or(keywords);
            self.dedup_stats.bundle_lookups += 1;
            match bundle.lookup_graphics(
                shader,
                source,
                lookup_kws,
                linear,
                &variant_key.uav_formats,
            ) {
                Some(p) => (p, true),
                None => {
                    #[cfg(feature = "runtime-shader-compile")]
                    {
                        let compiler = self.compiler.as_mut()?;
                        match compiler.compile_with_uav_formats(
                            source,
                            keywords,
                            linear,
                            &variant_key.uav_formats,
                        ) {
                            Ok(p) => (p, false),
                            Err(e) => {
                                tracing::warn!(
                                    "shader `{shader}` (keywords: {}): a pass does not compile for Unbound, so it draws with the error shader: {e:#}",
                                    if keywords.is_empty() {
                                        "none".to_string()
                                    } else {
                                        keywords.join(" ")
                                    }
                                );
                                self.failed.insert(variant_key);
                                return None;
                            }
                        }
                    }
                    #[cfg(not(feature = "runtime-shader-compile"))]
                    {
                        tracing::warn!(
                            "shader `{shader}` (keywords: {}): no precompiled variant in bundle, so it draws with the error shader",
                            if keywords.is_empty() {
                                "none".to_string()
                            } else {
                                keywords.join(" ")
                            }
                        );
                        self.failed.insert(variant_key);
                        return None;
                    }
                }
            }
        } else {
            #[cfg(feature = "runtime-shader-compile")]
            {
                let compiler = self.compiler.as_mut()?;
                match compiler.compile_with_uav_formats(
                    source,
                    keywords,
                    linear,
                    &variant_key.uav_formats,
                ) {
                    Ok(p) => (p, false),
                    Err(e) => {
                        tracing::warn!(
                            "shader `{shader}` (keywords: {}): a pass does not compile for Unbound, so it draws with the error shader: {e:#}",
                            if keywords.is_empty() {
                                "none".to_string()
                            } else {
                                keywords.join(" ")
                            }
                        );
                        self.failed.insert(variant_key);
                        return None;
                    }
                }
            }
            #[cfg(not(feature = "runtime-shader-compile"))]
            {
                return None;
            }
        };
        let ptr_key = Arc::as_ptr(&program) as usize;
        if let Some(&id) = self.ids.get(&ptr_key) {
            self.record_shader_alias(id, shader);
            if from_bundle && let Some(pk) = pruned_key {
                self.variant_cache.insert(pk, id);
            }
            self.variant_cache.insert(variant_key, id);
            return Some(id);
        }
        let canonical_key = crate::async_shader::VariantKey::from_hash(
            variant_key.program_hash,
            &program.keywords,
            linear,
            &variant_key.uav_formats,
        );
        if let Some(&id) = self.canonical_variants.get(&canonical_key) {
            // Do not insert `ptr_key` into `self.ids` here: `program` is dropped on return (not
            // stored in `self.programs`), so caching its address would leave a dangling pointer
            // key that can alias a newly loaded lazy shader variant at the reused heap address.
            self.record_shader_alias(id, shader);
            if from_bundle && let Some(pk) = pruned_key {
                self.variant_cache.insert(pk, id);
            }
            self.variant_cache.insert(variant_key, id);
            return Some(id);
        }
        // Content-addressed deduplication across distinct requested keywords, `linear` flags,
        // UAV sets, and fallback passes that resolve to the exact same compiled shader program.
        let content_hash = compiled_content_hash(&program);
        if let Some(&id) = self.resolved_program_cache.get(&content_hash) {
            self.dedup_stats.content_dedup_hits += 1;
            self.record_shader_alias(id, shader);
            if from_bundle && let Some(pk) = pruned_key {
                self.variant_cache.insert(pk, id);
            }
            self.canonical_variants.insert(canonical_key, id);
            self.variant_cache.insert(variant_key, id);
            return Some(id);
        }
        let gpu = match build_program_gpu(
            device,
            self.storage_caps,
            shader,
            program,
            linear,
            main_texture_layout,
            &mut self.native_placeholder,
        ) {
            Ok(gpu) => gpu,
            Err(why) => {
                tracing::warn!(
                    "shader `{shader}` (keywords: {}): a pass cannot be bound on this device, so it draws with the error shader: {why}",
                    if keywords.is_empty() {
                        "none".to_string()
                    } else {
                        keywords.join(" ")
                    }
                );
                self.failed.insert(variant_key);
                return None;
            }
        };
        self.dedup_stats.program_builds += 1;
        let id = self.install_program_gpu(true, Some(variant_key), Some(canonical_key), gpu);
        if from_bundle && let Some(pk) = pruned_key {
            self.variant_cache.insert(pk, id);
        }
        Some(id)
    }

    /// Non-blocking variant lookup when asynchronous shader compilation is enabled.
    ///
    /// Returns [`VariantLookup::Ready`] on cache hit, [`VariantLookup::Failed`] if compilation
    /// previously failed, or enqueues a deduplicated background compile job (including optional
    /// initial [`PipelineKey`] PSO creation on Vulkan/Metal/DX12) and returns
    /// [`VariantLookup::Pending`]. When async compilation is disabled, falls back to synchronous
    /// [`Self::variant_with_uav_formats`].
    #[allow(clippy::too_many_arguments)]
    pub fn variant_async(
        &mut self,
        device: &wgpu::Device,
        shader: &str,
        source: &Program,
        keywords: &[String],
        linear: bool,
        main_texture_layout: &wgpu::BindGroupLayout,
        uav_texture_formats: &[(u32, String)],
        initial_pipeline_key: Option<PipelineKey>,
    ) -> crate::async_shader::VariantLookup {
        self.variant_async_hashed(
            device,
            shader,
            source,
            source.content_hash(),
            keywords,
            linear,
            main_texture_layout,
            uav_texture_formats,
            initial_pipeline_key,
        )
    }

    /// Like [`Self::variant_async`], using a precomputed `program_hash` so repeated pending draws
    /// never clone or re-hash multi-kilobyte HLSL source text on the render thread.
    #[allow(clippy::too_many_arguments)]
    pub fn variant_async_hashed(
        &mut self,
        device: &wgpu::Device,
        shader: &str,
        source: &Program,
        program_hash: [u8; 16],
        keywords: &[String],
        linear: bool,
        main_texture_layout: &wgpu::BindGroupLayout,
        uav_texture_formats: &[(u32, String)],
        initial_pipeline_key: Option<PipelineKey>,
    ) -> crate::async_shader::VariantLookup {
        #[cfg(feature = "runtime-shader-compile")]
        use crate::async_shader::VariantJob;
        use crate::async_shader::{VariantKey, VariantLookup};
        if !self.async_pool.is_enabled() || self.precompiled.is_some() {
            return match self.variant_with_uav_formats(
                device,
                shader,
                source,
                keywords,
                linear,
                main_texture_layout,
                uav_texture_formats,
            ) {
                Some(id) => VariantLookup::Ready(id),
                None => VariantLookup::Failed,
            };
        }
        let variant_key =
            VariantKey::from_hash(program_hash, keywords, linear, uav_texture_formats);
        if let Some(&id) = self.variant_cache.get(&variant_key) {
            return VariantLookup::Ready(id);
        }
        if self.failed.contains(&variant_key) {
            return VariantLookup::Failed;
        }
        if self.async_pool.is_variant_in_flight(&variant_key) {
            return VariantLookup::Pending;
        }
        #[cfg(not(feature = "runtime-shader-compile"))]
        {
            let _ = initial_pipeline_key;
            return VariantLookup::Failed;
        }
        #[cfg(feature = "runtime-shader-compile")]
        {
            if self.compiler.is_none() {
                return VariantLookup::Failed;
            }
            let create_gpu_on_worker = self.worker_gpu_create_allowed;
            self.async_pool.enqueue_variant(VariantJob {
                key: variant_key,
                source: source.clone(),
                shader: shader.to_string(),
                device: device.clone(),
                main_texture_layout: main_texture_layout.clone(),
                initial_pipeline_key: create_gpu_on_worker
                    .then_some(initial_pipeline_key)
                    .flatten(),
                pipeline_cache: self.pipeline_cache.clone(),
                create_gpu_on_worker,
                storage_caps: self.storage_caps,
            });
            VariantLookup::Pending
        }
    }

    /// Returns whether asynchronous shader compilation is currently active on this renderer.
    #[inline]
    pub fn async_compilation_enabled(&self) -> bool {
        self.async_pool.is_enabled() && self.precompiled.is_none()
    }

    /// Returns whether any background shader or pipeline compilations are currently in flight.
    #[inline]
    pub fn has_in_flight_async(&self) -> bool {
        self.async_pool.has_in_flight()
    }

    /// Number of background shader/pipeline jobs currently in flight on this renderer.
    #[inline]
    pub fn in_flight_async_count(&self) -> u32 {
        self.async_pool.in_flight_count()
    }

    /// Sets an isolated per-instance async compilation toggle (used by unit tests).
    pub fn set_async_enabled_override(
        &mut self,
        toggle: Option<Arc<std::sync::atomic::AtomicBool>>,
    ) {
        self.async_pool.set_enabled_override(toggle);
    }

    #[cfg(test)]
    pub(crate) fn set_async_test_delay_ms(&self, ms: u64) {
        self.async_pool.set_test_delay_ms(ms);
    }

    /// Drains all completed background shader variant and graphics pipeline jobs non-blockingly,
    /// installing them into the ready maps for immediate use on the current frame.
    pub fn drain_async_completions(&mut self) -> usize {
        if !self.async_pool.has_in_flight() {
            return 0;
        }
        let mut completed = Vec::new();
        let count = self.async_pool.drain(|res| completed.push(res));
        for res in completed {
            match res {
                #[cfg(feature = "runtime-shader-compile")]
                crate::async_shader::AsyncResult::VariantGpuReady { key, gpu } => {
                    self.merge_or_install_program_gpu(key, *gpu);
                }
                #[cfg(feature = "runtime-shader-compile")]
                crate::async_shader::AsyncResult::VariantCompiled {
                    key,
                    shader,
                    program,
                    device,
                    main_texture_layout,
                } => {
                    if self.variant_cache.contains_key(&key) {
                        continue;
                    }
                    let canonical_key = crate::async_shader::VariantKey::from_hash(
                        key.program_hash,
                        &program.keywords,
                        key.linear,
                        &key.uav_formats,
                    );
                    if let Some(&existing_id) = self.canonical_variants.get(&canonical_key) {
                        self.variant_cache.insert(key, existing_id);
                        continue;
                    }
                    let ptr_key = Arc::as_ptr(&program) as usize;
                    if let Some(&id) = self.ids.get(&ptr_key) {
                        self.record_shader_alias(id, &shader);
                        self.variant_cache.insert(key, id);
                        self.canonical_variants.insert(canonical_key, id);
                        continue;
                    }
                    let content_hash = compiled_content_hash(&program);
                    if let Some(&id) = self.resolved_program_cache.get(&content_hash) {
                        self.dedup_stats.content_dedup_hits += 1;
                        self.record_shader_alias(id, &shader);
                        self.variant_cache.insert(key, id);
                        self.canonical_variants.insert(canonical_key, id);
                        continue;
                    }
                    match build_program_gpu(
                        &device,
                        self.storage_caps,
                        &shader,
                        program,
                        key.linear,
                        &main_texture_layout,
                        &mut self.native_placeholder,
                    ) {
                        Ok(gpu) => {
                            self.dedup_stats.program_builds += 1;
                            self.install_program_gpu(true, Some(key), Some(canonical_key), gpu);
                        }
                        Err(why) => {
                            tracing::warn!(
                                "shader `{shader}` (keywords: {}): a pass cannot be bound on this device, so it draws with the error shader: {why}",
                                if key.keywords.is_empty() {
                                    "none".to_string()
                                } else {
                                    key.keywords.join(" ")
                                }
                            );
                            self.failed.insert(key);
                        }
                    }
                }
                #[cfg(feature = "runtime-shader-compile")]
                crate::async_shader::AsyncResult::VariantFailed {
                    key,
                    shader,
                    reason,
                } => {
                    if !self.failed.contains(&key) {
                        tracing::warn!(
                            "shader `{shader}` (keywords: {}): a pass does not compile for Unbound, so it draws with the error shader: {reason}",
                            if key.keywords.is_empty() {
                                "none".to_string()
                            } else {
                                key.keywords.join(" ")
                            }
                        );
                        self.failed.insert(key);
                    }
                }
                crate::async_shader::AsyncResult::PipelineReady {
                    id,
                    key,
                    pipeline,
                    depthless,
                } => {
                    if let Some(gpu) = self.programs.get_mut(id as usize) {
                        let key = gpu.canonicalize_pipeline_key(key);
                        if let Some(d) = depthless {
                            gpu.depthless = Some(d);
                        }
                        gpu.pipelines.entry(key).or_insert_with(|| pipeline.clone());
                        gpu.last_pipelines[1] = gpu.last_pipelines[0].take();
                        gpu.last_pipelines[0] = Some((key, pipeline));
                    }
                }
                crate::async_shader::AsyncResult::PipelineFailed {
                    id,
                    key,
                    reason,
                    depthless,
                } => {
                    let canonical = self
                        .programs
                        .get(id as usize)
                        .map_or(key, |gpu| gpu.canonicalize_pipeline_key(key));
                    if let Some(gpu) = self.programs.get_mut(id as usize)
                        && let Some(d) = depthless
                    {
                        gpu.depthless = Some(d);
                    }
                    self.failed_pipelines.insert((id, canonical), reason);
                }
                crate::async_shader::AsyncResult::Cancelled => {}
            }
        }
        count
    }

    /// Cloned immutable GPU handles needed to build a `wgpu::RenderPipeline` for an already
    /// compiled `ProgramGpu` on a worker thread.
    pub(crate) fn clone_pso_inputs(&self, id: u32) -> Option<PsoBuildInputs> {
        let gpu = self.programs.get(id as usize)?;
        Some(PsoBuildInputs {
            shader: gpu.shader.clone(),
            layout: gpu.layout.clone(),
            vertex: gpu.vertex.clone(),
            fragment: gpu.fragment.clone(),
            fragment_meta: gpu.fragment_meta,
            program: Arc::clone(&gpu.program),
            vertex_stream_mask: gpu.vertex_stream_mask,
            native_stages: gpu.native_stages.clone(),
            depthless: gpu.depthless.clone(),
        })
    }

    /// Merges a prebuilt [`ProgramGpu`] (and any prebuilt render pipelines) into the variant and
    /// canonical caches, deduplicating against existing entries. Returns the installed program ID.
    pub(crate) fn merge_or_install_program_gpu(
        &mut self,
        key: crate::async_shader::VariantKey,
        gpu: ProgramGpu,
    ) -> u32 {
        if let Some(&existing_id) = self.variant_cache.get(&key) {
            if let Some(existing_gpu) = self.programs.get_mut(existing_id as usize) {
                if existing_gpu.depthless.is_none() && gpu.depthless.is_some() {
                    existing_gpu.depthless = gpu.depthless;
                }
                for (pk, pipeline) in gpu.pipelines {
                    let cpk = existing_gpu.canonicalize_pipeline_key(pk);
                    existing_gpu.pipelines.entry(cpk).or_insert(pipeline);
                }
            }
            return existing_id;
        }
        let canonical_key = crate::async_shader::VariantKey::from_hash(
            key.program_hash,
            &gpu.program.keywords,
            key.linear,
            &key.uav_formats,
        );
        if let Some(&existing_id) = self
            .canonical_variants
            .get(&canonical_key)
            .or_else(|| self.resolved_program_cache.get(&gpu.content_hash))
        {
            self.dedup_stats.content_dedup_hits += 1;
            self.record_shader_alias(existing_id, &gpu.shader);
            self.variant_cache.insert(key, existing_id);
            self.canonical_variants.insert(canonical_key, existing_id);
            if let Some(existing_gpu) = self.programs.get_mut(existing_id as usize) {
                if existing_gpu.depthless.is_none() && gpu.depthless.is_some() {
                    existing_gpu.depthless = gpu.depthless;
                }
                for (pk, pipeline) in gpu.pipelines {
                    let cpk = existing_gpu.canonicalize_pipeline_key(pk);
                    existing_gpu.pipelines.entry(cpk).or_insert(pipeline);
                }
            }
            return existing_id;
        }
        self.dedup_stats.program_builds += 1;
        self.install_program_gpu(true, Some(key), Some(canonical_key), gpu)
    }

    /// Computes the 192-bit content fingerprint of `program` so batch warmup can deduplicate
    /// content-identical variants across shaders before constructing `wgpu::ShaderModule`s.
    pub(crate) fn content_hash(program: &Compiled) -> [u64; 3] {
        compiled_content_hash(program)
    }

    /// Returns cumulative `(gles_passthrough_stages, wgsl_stages)` built by [`build_program_gpu`].
    pub(crate) fn gles_passthrough_stage_counts() -> (u64, u64) {
        gles_passthrough_stage_counts()
    }

    /// Looks up an already-installed GPU program matching `content_hash`, allowing batch warmup
    /// to alias content-identical variants before constructing duplicate `wgpu::ShaderModule`s.
    pub(crate) fn lookup_content_hash(&self, content_hash: &[u64; 3]) -> Option<u32> {
        self.resolved_program_cache.get(content_hash).copied()
    }

    /// Aliases a variant plan (and any pruned/extra keys) onto an already-installed `ProgramGpu`
    /// discovered via content deduplication, recording shader name aliases for diagnostic counts.
    pub(crate) fn alias_dedup_variant(
        &mut self,
        key: crate::async_shader::VariantKey,
        pruned_key: Option<crate::async_shader::VariantKey>,
        extra_aliases: Vec<crate::async_shader::VariantKey>,
        from_bundle: bool,
        shader: &str,
        id: u32,
    ) {
        if from_bundle {
            self.dedup_stats.bundle_lookups += 1;
        }
        self.dedup_stats.content_dedup_hits += 1;
        self.record_shader_alias(id, shader);
        self.variant_cache.insert(key, id);
        if from_bundle {
            if let Some(pk) = pruned_key {
                self.variant_cache.insert(pk, id);
            }
            for alias in extra_aliases {
                self.variant_cache.insert(alias, id);
            }
        }
    }

    /// Installs a variant compilation outcome produced by scoped parallel batch pre-compilation.
    /// Returns `Some(program_id)` when a `ProgramGpu` was installed or merged.
    pub(crate) fn install_precompiled_variant(
        &mut self,
        key: crate::async_shader::VariantKey,
        pruned_key: Option<crate::async_shader::VariantKey>,
        extra_aliases: Vec<crate::async_shader::VariantKey>,
        from_bundle: bool,
        shader: &str,
        result: Result<(ProgramGpu, Vec<(PipelineKey, String)>), String>,
    ) -> Option<u32> {
        if from_bundle {
            self.dedup_stats.bundle_lookups += 1;
        }
        match result {
            Ok((gpu, failed_psos)) => {
                let id = self.merge_or_install_program_gpu(key, gpu);
                if from_bundle {
                    if let Some(pk) = pruned_key {
                        self.variant_cache.insert(pk, id);
                    }
                    for alias in extra_aliases {
                        self.variant_cache.insert(alias, id);
                    }
                }
                for (pk, reason) in failed_psos {
                    self.failed_pipelines.entry((id, pk)).or_insert(reason);
                }
                Some(id)
            }
            Err(reason) => {
                if !self.failed.contains(&key) {
                    tracing::warn!(
                        "shader `{shader}` (keywords: {}): a pass does not compile for Unbound, so it draws with the error shader: {reason}",
                        if key.keywords.is_empty() {
                            "none".to_string()
                        } else {
                            key.keywords.join(" ")
                        }
                    );
                    self.failed.insert(key);
                }
                if from_bundle {
                    for alias in extra_aliases {
                        self.failed.insert(alias);
                    }
                }
                None
            }
        }
    }

    /// Returns a [`wgpu::GlesProgramPrecompile`] descriptor for an installed graphics program
    /// (excluding native SPIR-V stages) so GLES batch precompilation can compile & link it ahead
    /// of the first draw.
    pub(crate) fn gles_precompile_descriptor(
        &self,
        id: u32,
    ) -> Option<wgpu::GlesProgramPrecompile<'_>> {
        let gpu = self.programs.get(id as usize)?;
        if gpu.native_stages.is_some() {
            return None;
        }
        Some(wgpu::GlesProgramPrecompile {
            layout: &gpu.layout,
            vertex: &gpu.vertex,
            vertex_entry: &gpu.program.vertex_entry,
            fragment: Some(&gpu.fragment),
            fragment_entry: Some(&gpu.program.fragment_entry),
            label: Some(&gpu.shader),
        })
    }

    /// Installs a render pipeline built by scoped parallel batch pre-compilation for an already
    /// compiled `ProgramGpu`.
    pub(crate) fn install_precompiled_pipeline(
        &mut self,
        id: u32,
        key: PipelineKey,
        result: Result<
            (wgpu::RenderPipeline, Option<Result<Depthless, String>>),
            (String, Option<Result<Depthless, String>>),
        >,
    ) {
        let Some(gpu) = self.programs.get_mut(id as usize) else {
            return;
        };
        let key = gpu.canonicalize_pipeline_key(key);
        match result {
            Ok((pipeline, depthless)) => {
                if gpu.depthless.is_none()
                    && let Some(d) = depthless
                {
                    gpu.depthless = Some(d);
                }
                gpu.pipelines.entry(key).or_insert(pipeline);
            }
            Err((reason, depthless)) => {
                if gpu.depthless.is_none()
                    && let Some(d) = depthless
                {
                    gpu.depthless = Some(d);
                }
                self.failed_pipelines.entry((id, key)).or_insert(reason);
            }
        }
    }

    pub(super) fn install_program_gpu(
        &mut self,
        record_ptr: bool,
        variant_key: Option<crate::async_shader::VariantKey>,
        canonical_key: Option<crate::async_shader::VariantKey>,
        gpu: ProgramGpu,
    ) -> u32 {
        let id = self.programs.len() as u32;
        let ptr_key = record_ptr.then(|| Arc::as_ptr(&gpu.program) as usize);
        let content_hash = record_ptr.then_some(gpu.content_hash);
        self.programs.push(gpu);
        self.used_mask.push(false);
        if let Some(ptr) = ptr_key {
            self.ids.insert(ptr, id);
        }
        if let Some(ch) = content_hash {
            self.resolved_program_cache.entry(ch).or_insert(id);
        }
        if let Some(vk) = variant_key {
            self.variant_cache.insert(vk, id);
        }
        if let Some(ck) = canonical_key {
            self.canonical_variants.insert(ck, id);
        }
        id
    }

    /// Returns (lazily creating once) the built-in solid cyan (`#00FFFF`) placeholder program ID
    /// used while real shader variants or graphics pipelines compile asynchronously.
    pub fn cyan_placeholder(
        &mut self,
        device: &wgpu::Device,
        main_texture_layout: &wgpu::BindGroupLayout,
        clip_depth_zero_to_one: bool,
    ) -> u32 {
        if let Some((cached_z01, id)) = self.cyan_placeholder
            && cached_z01 == clip_depth_zero_to_one
        {
            return id;
        }
        let program = Arc::new(crate::async_shader::cyan_placeholder_compiled(
            clip_depth_zero_to_one,
        ));
        let gpu = build_program_gpu(
            device,
            self.storage_caps,
            crate::async_shader::CYAN_PLACEHOLDER_SHADER_NAME,
            program,
            false,
            main_texture_layout,
            &mut self.native_placeholder,
        )
        .expect("built-in cyan async placeholder shader must always build");
        let id = self.install_program_gpu(false, None, None, gpu);
        self.cyan_placeholder = Some((clip_depth_zero_to_one, id));
        id
    }

    #[cfg(test)]
    pub fn register_compiled_for_test(&mut self, device: &wgpu::Device, program: Compiled) -> u32 {
        let program = Arc::new(program);
        let entry = |binding: u32, size: u64| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: std::num::NonZeroU64::new(size.max(16)),
            },
            count: None,
        };
        let mut uniform_entries = Vec::new();
        uniform_entries.push(entry(
            0,
            program
                .uniform_bindings
                .first()
                .map_or(program.uniform_size.max(16) as u64, |b| b.size as u64),
        ));
        uniform_entries.push(entry(1, 16));
        for (i, b) in program.uniform_bindings.iter().enumerate().skip(1) {
            uniform_entries.push(entry(i as u32 + 1, b.size as u64));
        }
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("test uniforms"),
            entries: &uniform_entries,
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("test textures"),
            entries: &[],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("test layout"),
            bind_group_layouts: &[Some(&uniform_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let plan: Vec<Source> = program
            .uniforms
            .iter()
            .map(|u| Source::of(&u.name))
            .collect();
        let bindings = ProgramBindings::of(&program, &plan);
        let shader_src = "@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); } @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }";
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("test module"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });
        let content_hash = compiled_content_hash(&program);
        let fragment_meta = FragmentWgslMeta::from_program(&program);
        let has_instancing_keyword = program.keywords.iter().any(|k| k == "INSTANCING_ON");
        let gpu = ProgramGpu {
            shader: "Test/Dummy".into(),
            aliased_shaders: Vec::new(),
            content_hash,
            plan,
            bindings,
            buffer_names: Vec::new(),
            vertex_inputs: false,
            vertex_stream_mask: 0,
            sprite_color: false,
            dots: crate::dots::DotsLayout::of(&program),
            gpu_instancing: GpuInstancingLayout::of(&program),
            has_instancing_keyword,
            vertex: module.clone(),
            fragment: module,
            fragment_meta,
            native_stages: None,
            depthless: None,
            program,
            uniform_layout,
            uniform_group: None,
            texture_layout,
            buffer_layout: None,
            layout,
            pipelines: HashMap::default(),
            last_pipelines: [None, None],
        };
        let id = self.programs.len() as u32;
        self.programs.push(gpu);
        self.used_mask.push(false);
        id
    }

    pub fn pipeline(
        &mut self,
        device: &wgpu::Device,
        id: u32,
        key: PipelineKey,
    ) -> Result<wgpu::RenderPipeline, String> {
        let gpu = &mut self.programs[id as usize];
        let key = gpu.canonicalize_pipeline_key(key);
        if let Some((cached_key, p)) = &gpu.last_pipelines[0]
            && *cached_key == key
        {
            return Ok(p.clone());
        }
        if let Some((cached_key, p)) = &gpu.last_pipelines[1]
            && *cached_key == key
        {
            let p = p.clone();
            gpu.last_pipelines.swap(0, 1);
            return Ok(p);
        }
        if let Some(p) = gpu.pipelines.get(&key) {
            let p = p.clone();
            gpu.last_pipelines[1] = gpu.last_pipelines[0].take();
            gpu.last_pipelines[0] = Some((key, p.clone()));
            return Ok(p);
        }
        if let Some(reason) = self.failed_pipelines.get(&(id, key)) {
            return Err(reason.clone());
        }
        self.dedup_stats.pipeline_builds += 1;
        match build_render_pipeline_for_program(
            device,
            &gpu.shader,
            &gpu.layout,
            &gpu.vertex,
            &gpu.fragment,
            gpu.fragment_meta,
            &gpu.program,
            gpu.vertex_stream_mask,
            gpu.native_stages.as_ref(),
            gpu.depthless.as_ref(),
            key,
            self.pipeline_cache.as_deref(),
        ) {
            Ok((pipeline, depthless)) => {
                if let Some(d) = depthless {
                    gpu.depthless = Some(d);
                }
                gpu.pipelines.insert(key, pipeline.clone());
                gpu.last_pipelines[1] = gpu.last_pipelines[0].take();
                gpu.last_pipelines[0] = Some((key, pipeline.clone()));
                Ok(pipeline)
            }
            Err((reason, depthless)) => {
                if let Some(d) = depthless {
                    gpu.depthless = Some(d);
                }
                self.failed_pipelines.insert((id, key), reason.clone());
                Err(reason)
            }
        }
    }

    /// Non-blocking pipeline lookup when asynchronous compilation is enabled.
    ///
    /// Hits the zero-allocation MRU / HashMap cache on steady-state draws; on a miss on backends
    /// supporting thread-safe pipeline creation (Vulkan/Metal/DX12), enqueues a deduplicated
    /// background pipeline creation job and returns [`PipelineLookup::Pending`].
    pub fn pipeline_async(
        &mut self,
        device: &wgpu::Device,
        id: u32,
        key: PipelineKey,
    ) -> crate::async_shader::PipelineLookup {
        use crate::async_shader::{PipelineJob, PipelineLookup};
        let gpu = &mut self.programs[id as usize];
        let key = gpu.canonicalize_pipeline_key(key);
        if let Some((cached_key, p)) = &gpu.last_pipelines[0]
            && *cached_key == key
        {
            return PipelineLookup::Ready(p.clone());
        }
        if let Some((cached_key, p)) = &gpu.last_pipelines[1]
            && *cached_key == key
        {
            let p = p.clone();
            gpu.last_pipelines.swap(0, 1);
            return PipelineLookup::Ready(p);
        }
        if let Some(p) = gpu.pipelines.get(&key) {
            let p = p.clone();
            gpu.last_pipelines[1] = gpu.last_pipelines[0].take();
            gpu.last_pipelines[0] = Some((key, p.clone()));
            return PipelineLookup::Ready(p);
        }
        if let Some(reason) = self.failed_pipelines.get(&(id, key)) {
            return PipelineLookup::Failed(reason.clone());
        }
        if !self.async_pool.is_enabled() || !self.worker_gpu_create_allowed {
            return match self.pipeline(device, id, key) {
                Ok(p) => PipelineLookup::Ready(p),
                Err(why) => PipelineLookup::Failed(why),
            };
        }
        if self.async_pool.is_pipeline_in_flight(id, &key) {
            return PipelineLookup::Pending;
        }
        let gpu = &self.programs[id as usize];
        self.async_pool.enqueue_pipeline(PipelineJob {
            id,
            key,
            shader: gpu.shader.clone(),
            device: device.clone(),
            layout: gpu.layout.clone(),
            vertex: gpu.vertex.clone(),
            fragment: gpu.fragment.clone(),
            fragment_meta: gpu.fragment_meta,
            program: Arc::clone(&gpu.program),
            vertex_stream_mask: gpu.vertex_stream_mask,
            native_stages: gpu.native_stages.clone(),
            existing_depthless: gpu.depthless.clone(),
            pipeline_cache: self.pipeline_cache.clone(),
        });
        PipelineLookup::Pending
    }
}

#[cfg(test)]
mod strip_wgsl_tests {
    use super::*;

    fn sample_compiled(
        vertex_pad: usize,
        fragment_pad: usize,
        writes_depth: bool,
        with_depthless: bool,
    ) -> Compiled {
        let mut vertex = format!(
            "@vertex fn vs() -> @builtin(position) vec4<f32> {{ return vec4<f32>(0.0); }}\n// {}\n",
            "v".repeat(vertex_pad)
        );
        let mut fragment = if writes_depth {
            format!(
                "struct Out {{ @location(0) c: vec4<f32>, @builtin(frag_depth) d: f32 }}\n\
                 @fragment fn fs() -> Out {{ return Out(vec4<f32>(1.0), 0.5); }}\n// {}\n",
                "f".repeat(fragment_pad)
            )
        } else {
            format!(
                "@fragment fn fs() -> @location(0) vec4<f32> {{ return vec4<f32>(1.0); }}\n// {}\n",
                "f".repeat(fragment_pad)
            )
        };
        vertex.shrink_to_fit();
        fragment.shrink_to_fit();
        Compiled {
            vertex,
            fragment,
            vertex_entry: "vs".into(),
            fragment_entry: "fs".into(),
            uniforms: Vec::new(),
            instanced_properties: Vec::new(),
            mesh_instance_stride: None,
            mesh_instance_uniform_scaling: false,
            mesh_instance_max_count: None,
            uniform_size: 0,
            uniform_bindings: Vec::new(),
            textures: Vec::new(),
            texture_dims: Vec::new(),
            main_texture: false,
            keywords: Vec::new(),
            texture_slots: Vec::new(),
            texture_aliases: Vec::new(),
            blocks: Vec::new(),
            buffers: Vec::new(),
            storage_textures: Vec::new(),
            extra_vertex_inputs: false,
            vertex_inputs: false,
            framebuffer_fetch: 0,
            native_stages: None,
            native_fragment_outputs: 0,
            native_fragment_output_kinds: Vec::new(),
            fragment_without_depth: with_depthless.then(|| {
                (
                    "@fragment fn fs_nd() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }"
                        .into(),
                    "fs_nd".into(),
                )
            }),
            gles_pretranslated: None,
        }
    }

    #[test]
    fn strip_compiled_wgsl_releases_wgsl_strings_and_preserves_metadata() {
        // Non-depth-writing lazy variant (unshared Arc): both vertex & fragment WGSL are freed.
        let orig = Arc::new(sample_compiled(64 * 1024, 96 * 1024, false, true));
        let before_bytes = orig.vertex.capacity() + orig.fragment.capacity();
        assert!(before_bytes >= 160 * 1024);
        let meta = FragmentWgslMeta::from_program(&orig);
        assert!(!meta.writes_depth);
        assert_eq!(meta.outputs, 1);

        let stripped = strip_compiled_wgsl(orig, meta);
        let after_bytes = stripped.vertex.capacity() + stripped.fragment.capacity();
        assert_eq!(after_bytes, 0, "expected 100% of WGSL strings released");
        assert!(stripped.fragment_without_depth.is_none());
        assert_eq!(stripped.vertex_entry, "vs");
        assert_eq!(stripped.fragment_entry, "fs");

        // Depth-writing variant WITH precompiled fragment_without_depth: vertex & fragment freed,
        // fragment_without_depth preserved for lazy depthless target PSO creation.
        let depth_precompiled = Arc::new(sample_compiled(32 * 1024, 48 * 1024, true, true));
        let depth_meta = FragmentWgslMeta::from_program(&depth_precompiled);
        assert!(depth_meta.writes_depth);
        let stripped_depth = strip_compiled_wgsl(depth_precompiled, depth_meta);
        assert_eq!(stripped_depth.vertex.capacity(), 0);
        assert_eq!(stripped_depth.fragment.capacity(), 0);
        assert!(stripped_depth.fragment_without_depth.is_some());

        // Control: depth-writing variant WITHOUT precompiled fragment_without_depth preserves
        // fragment WGSL on runtime-shader-compile builds (and drops it on mobile precompiled builds).
        let depth_runtime = Arc::new(sample_compiled(32 * 1024, 48 * 1024, true, false));
        let rt_meta = FragmentWgslMeta::from_program(&depth_runtime);
        let stripped_rt = strip_compiled_wgsl(depth_runtime, rt_meta);
        assert_eq!(stripped_rt.vertex.capacity(), 0);
        if cfg!(feature = "runtime-shader-compile") {
            assert!(!stripped_rt.fragment.is_empty());
        } else {
            assert_eq!(stripped_rt.fragment.capacity(), 0);
        }
    }

    #[test]
    fn install_precompiled_variant_only_aliases_extra_keys_when_from_bundle() {
        let mut programs = CompiledPrograms::new(None);
        let key_a = crate::async_shader::VariantKey {
            program_hash: [1; 16],
            keywords: vec!["KW_A".into()],
            linear: false,
            uav_formats: Vec::new(),
        };
        let key_b = crate::async_shader::VariantKey {
            program_hash: [1; 16],
            keywords: vec!["KW_B".into()],
            linear: false,
            uav_formats: Vec::new(),
        };
        let pruned = crate::async_shader::VariantKey {
            program_hash: [1; 16],
            keywords: Vec::new(),
            linear: false,
            uav_formats: Vec::new(),
        };

        // Control 1: `from_bundle == false` (runtime-compile fallback on raw keywords) must NOT
        // mark `extra_aliases` as failed.
        programs.install_precompiled_variant(
            key_a.clone(),
            Some(pruned.clone()),
            vec![key_b.clone()],
            false,
            "Test/AliasGuard",
            Err("runtime compile failed for KW_A".into()),
        );
        assert!(programs.failed.contains(&key_a));
        assert!(
            !programs.failed.contains(&key_b),
            "extra_aliases must not be marked failed when from_bundle == false"
        );

        // Control 2: `from_bundle == true` (both raw keys mapped to the same pruned bundle entry)
        // MUST alias `extra_aliases` so redundant lookups are avoided.
        let key_c = crate::async_shader::VariantKey {
            program_hash: [2; 16],
            keywords: vec!["KW_C".into()],
            linear: false,
            uav_formats: Vec::new(),
        };
        let key_d = crate::async_shader::VariantKey {
            program_hash: [2; 16],
            keywords: vec!["KW_D".into()],
            linear: false,
            uav_formats: Vec::new(),
        };
        programs.install_precompiled_variant(
            key_c.clone(),
            Some(pruned),
            vec![key_d.clone()],
            true,
            "Test/AliasGuard",
            Err("bundle entry invalid".into()),
        );
        assert!(programs.failed.contains(&key_c));
        assert!(
            programs.failed.contains(&key_d),
            "extra_aliases must be marked failed when from_bundle == true"
        );
    }

    #[test]
    fn gles_passthrough_compatibility_accepts_matching_es_and_rejects_mismatches() {
        use unbound_shaders::gles_pretranslate::{
            GLES_REGISTER_TEXTURE, GLES_REGISTER_UNIFORM_BUFFER,
            GLES_WRITER_FLAG_ADJUST_COORDINATE_SPACE, GLES_WRITER_FLAG_DRAW_PARAMETERS,
            GLES_WRITER_FLAG_FORCE_POINT_SIZE, GLES_WRITER_FLAG_TEXTURE_SHADOW_LOD, GlesBindingRef,
            GlesPretranslatedStage, GlesVaryingRef,
        };

        let base_flags =
            GLES_WRITER_FLAG_ADJUST_COORDINATE_SPACE | GLES_WRITER_FLAG_FORCE_POINT_SIZE;
        let valid_es300 = GlesPretranslatedStage {
            glsl: "#version 300 es\nprecision highp float;\nvoid main() {}\n".into(),
            glsl_version: 300,
            writer_flags: base_flags,
            needs_binding_remap: true,
            name_bindings: vec![
                GlesBindingRef {
                    name: "u_cb0".into(),
                    register: GLES_REGISTER_UNIFORM_BUFFER,
                    slot: 0,
                },
                GlesBindingRef {
                    name: "u_tex0".into(),
                    register: GLES_REGISTER_TEXTURE,
                    slot: 0,
                },
            ],
            sampler_pairs: vec![(0, 0)],
            varyings: vec![GlesVaryingRef {
                location: 0,
                name: "v_pos".into(),
            }],
            clip_distance_count: 0,
        };

        // Matching ES 3.00 and upward-compatible ES 3.10/3.20 drivers (with or without shadow lod).
        assert!(is_pretranslated_gles_stage_compatible(
            true,
            300,
            base_flags,
            "vs",
            &valid_es300
        ));
        assert!(is_pretranslated_gles_stage_compatible(
            true,
            310,
            base_flags | GLES_WRITER_FLAG_TEXTURE_SHADOW_LOD,
            "vs",
            &valid_es300
        ));

        // ES 3.10 stage works on ES 3.10/3.20 without remap, but falls back on ES 3.00.
        let valid_es310 = GlesPretranslatedStage {
            glsl: "#version 310 es\nvoid main() {}\n".into(),
            glsl_version: 310,
            needs_binding_remap: false,
            ..valid_es300.clone()
        };
        assert!(is_pretranslated_gles_stage_compatible(
            true,
            310,
            base_flags,
            "fs",
            &valid_es310
        ));
        assert!(
            !is_pretranslated_gles_stage_compatible(true, 300, base_flags, "fs", &valid_es310),
            "ES 3.10 stage must fall back to WGSL on ES 3.00 driver"
        );

        // Non-ES desktop GL, mismatched writer flags, missing remap on ES 3.00, empty GLSL,
        // missing #version header, or malformed reflection must all fall back to WGSL.
        assert!(!is_pretranslated_gles_stage_compatible(
            false,
            450,
            base_flags,
            "vs",
            &valid_es300
        ));
        assert!(!is_pretranslated_gles_stage_compatible(
            true,
            310,
            base_flags | GLES_WRITER_FLAG_DRAW_PARAMETERS,
            "vs",
            &valid_es300
        ));
        assert!(!is_pretranslated_gles_stage_compatible(
            true,
            300,
            GLES_WRITER_FLAG_ADJUST_COORDINATE_SPACE,
            "vs",
            &valid_es300
        ));
        assert!(!is_pretranslated_gles_stage_compatible(
            true,
            300,
            base_flags,
            "",
            &valid_es300
        ));
        assert!(!is_pretranslated_gles_stage_compatible(
            true,
            300,
            base_flags,
            "vs",
            &GlesPretranslatedStage {
                needs_binding_remap: false,
                ..valid_es300.clone()
            }
        ));
        assert!(!is_pretranslated_gles_stage_compatible(
            true,
            300,
            base_flags,
            "vs",
            &GlesPretranslatedStage {
                glsl: "void main() {}".into(),
                ..valid_es300.clone()
            }
        ));
        assert!(!is_pretranslated_gles_stage_compatible(
            true,
            300,
            base_flags,
            "vs",
            &GlesPretranslatedStage {
                name_bindings: vec![GlesBindingRef {
                    name: "bad;name".into(),
                    register: GLES_REGISTER_UNIFORM_BUFFER,
                    slot: 0,
                }],
                ..valid_es300.clone()
            }
        ));
        assert!(!is_pretranslated_gles_stage_compatible(
            true,
            300,
            base_flags,
            "vs",
            &GlesPretranslatedStage {
                sampler_pairs: vec![(GLES_MAX_TEXTURE_SLOTS, 0)],
                ..valid_es300
            }
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gles_pretranslated_passthrough_selects_passthrough_when_enabled_and_falls_back_on_mismatch()
    {
        let _gpu_lock = crate::gpu_test_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::GL,
            flags: wgpu::InstanceFlags::empty(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
            backend_options: wgpu::BackendOptions {
                gl: wgpu::GlBackendOptions {
                    gles_minor_version: wgpu::Gles3MinorVersion::Automatic,
                    fence_behavior: wgpu::GlFenceBehavior::Normal,
                    debug_fns: wgpu::GlDebugFns::Auto,
                },
                ..Default::default()
            },
        });
        let Ok(adapter) =
            crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            }))
        else {
            eprintln!("skipping GLES passthrough GPU test: no GL/EGL adapter available");
            return;
        };

        let features = crate::device::safe_mobile_features(adapter.features());
        assert!(
            features.contains(wgpu::Features::PASSTHROUGH_SHADERS),
            "safe_mobile_features must preserve PASSTHROUGH_SHADERS on GL/GLES adapters"
        );
        let Ok((device, _queue)) =
            crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("gles-passthrough-test"),
                required_features: features,
                required_limits: adapter.limits(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            }))
        else {
            return;
        };

        let mut compiled = sample_compiled(0, 0, false, false);
        compiled.gles_pretranslated =
            unbound_shaders::gles_pretranslate::pretranslate_compiled_gles(&compiled);
        let gles = compiled
            .gles_pretranslated
            .as_ref()
            .expect("pretranslate_compiled_gles must succeed on simple WGSL");
        let is_es = unsafe {
            device
                .as_hal::<wgpu::hal::api::Gles>()
                .is_some_and(|h| h.is_es())
        };

        let (pt_before, _) = gles_passthrough_stage_counts();
        let vs_attempt =
            try_create_pretranslated_gles_module(&device, "test-vs", "vs", &gles.vertex);
        let (pt_after, _) = gles_passthrough_stage_counts();
        if is_es {
            assert!(
                vs_attempt.is_some(),
                "GLES adapter with safe_mobile_features must select pre-translated GLSL ES passthrough"
            );
            assert_eq!(pt_after, pt_before + 1);
        } else {
            assert!(
                vs_attempt.is_none(),
                "Desktop non-ES GL adapter must cleanly fall back to WGSL"
            );
            assert_eq!(pt_after, pt_before);
        }

        // Control: mismatched writer flags must always fall back to WGSL (even on ES).
        let mut bad_stage = gles.vertex.clone();
        bad_stage.writer_flags ^=
            unbound_shaders::gles_pretranslate::GLES_WRITER_FLAG_DRAW_PARAMETERS;
        assert!(
            try_create_pretranslated_gles_module(&device, "test-bad-vs", "vs", &bad_stage)
                .is_none(),
            "writer-flag mismatch must fall back to WGSL"
        );
    }
}
