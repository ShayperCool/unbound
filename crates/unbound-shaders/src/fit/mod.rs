//! A compiled program's SPIR-V fitted to the renderer's interface (see [`crate::Compiled`]):
//! vertex inputs moved to the renderer's locations by HLSL semantic, resources rebound by name,
//! the vertex color multiplied by the per-draw color, and the device's clip space turned into the
//! renderer's (wgpu's: y up, depth from 0 to w). OpenGL Core's is turned (naga negates y, so
//! targets are stored bottom-up; depth is remapped here from [-w, w] to [0, w]); Vulkan's is the
//! renderer's already (Unity's projection puts render textures' rows bottom-up itself).
mod bindings;
mod const_locals;
mod loop_continuing;
mod parse;
mod spirv_atomics;
mod spirv_preprocess;
mod spirv_storage;
mod stages;
mod uniform_layout;
mod vector_select;
mod wgsl;

pub(crate) use bindings::{loads_no_compared_texture, texture_dim, texture_property, uniform};
pub(crate) use const_locals::promote_readonly_const_locals;
pub(crate) use loop_continuing::spill_loop_continuing_results;
pub(crate) use parse::{ClipSpace, parse};
pub(crate) use spirv_preprocess::{
    Scanned, Stage, align_uniform_members, pad_array_elements, scan, strip_relaxed_precision,
    unify_int_signedness,
};
pub use stages::FIRST_EXTRA_LOCATION;
pub(crate) use stages::without_depth_output;
pub(crate) use vector_select::lower_nonfloat_vector_selects;
pub(crate) use wgsl::{order_types, wgsl_entry};

use crate::{
    BufferSlot, Compiled, InlineSampler, SampleKind, StorageTextureSlot, TextureDim, TextureSlot,
};
use anyhow::{Context, Result, anyhow, bail};
use bindings::{
    MAIN_TEXTURE, SlotKey, compares, merge_blocks, named_samplers_resolve, pad_member_gaps, rebind,
    sampled_through, slot_property, textures_named, uniform_block,
};
#[cfg(test)]
use naga::Expression;
use naga::{AddressSpace, Binding, Module, Span, Type, TypeInner};
#[cfg(test)]
use parse::{image_coordinate_vectors, run_spv_parser_guarded};
use spirv_preprocess::{fragment_position_w, front_facing};
use stages::{fit_vertex, flat_integer_varyings, fragment_targets, pad_fragment_outputs};
use std::collections::{BTreeMap, BTreeSet, HashMap};
#[cfg(test)]
use uniform_layout::{BlockLayout, MAX_SPLIT_BINDINGS, binding_layout, is_per_draw_block};
use uniform_layout::{
    block_layout, block_name, prune_unread_uniform_members, read_uniform_names,
    unwrap_padded_uniform_arrays,
};
#[cfg(test)]
use wgsl::{extract_wgsl_entry_name, to_wgsl, to_wgsl_checked};
use wgsl::{name_deep_expressions, to_wgsl_with_entry};

/// The group-0 binding of uniform binding `k`: binding 1 is the renderer's per-draw uniform.
pub(crate) fn uniform_binding_slot(k: usize) -> u32 {
    if k == 0 { 0 } else { k as u32 + 1 }
}

/// `uav_registers`: the UAV registers the fragment source declares, by buffer name;
/// `named_samplers`: how the device checks the samplers a program names, None where it samples
/// a texture through the texture's own sampler state (`GraphicsDevice::named_samplers`,
/// `samples_through_texture_state`); `opengl_shading_language`: the program
/// is drawn as OpenGL shading language (`Settings::opengl_shading_language`).
pub(crate) fn fit(
    vertex: &[u32],
    fragment: &[u32],
    uav_registers: &HashMap<String, u32>,
    uav_texture_formats: &[(u32, String)],
    clip: ClipSpace,
    named_samplers: Option<unbound_graphics::NamedSamplers>,
    opengl_shading_language: bool,
) -> Result<Compiled> {
    let own = |stage: &[u32]| match named_samplers {
        None => crate::samplers::own_samplers(stage),
        Some(_) => Ok(stage.to_vec()),
    };
    let (vertex, fragment) = if named_samplers.is_none() {
        let (v, f) = rayon::join(|| own(vertex), || own(fragment));
        (v?, f?)
    } else {
        (own(vertex)?, own(fragment)?)
    };
    // Drawn as OpenGL shading language, a texture the program still samples through several
    // samplers has a variable for each, the same in both stages (OpenGL's combined units).
    // Other backends bind textures and samplers apart: a texture is one binding whatever
    // samplers it is sampled through.
    let primary = match opengl_shading_language {
        true => {
            let mut pairs = crate::samplers::sampled_pairs(&vertex)?;
            pairs.extend(crate::samplers::sampled_pairs(&fragment)?);
            crate::samplers::primary_samplers(&pairs)
        }
        false => HashMap::new(),
    };
    let (v_parsed, f_parsed) = rayon::join(
        || -> Result<(Scanned, Module)> {
            let v = unify_int_signedness(&pad_array_elements(&align_uniform_members(
                &strip_relaxed_precision(&crate::samplers::one_sampler_per_texture(
                    &vertex, &primary,
                )?),
            )?)?)?;
            let vertex_scan = scan(&v, Stage::Vertex)?;
            let module = parse(&vertex_scan.words, clip).context("vertex program")?;
            Ok((vertex_scan, module))
        },
        || -> Result<Module> {
            let f = front_facing(&unify_int_signedness(&pad_array_elements(
                &align_uniform_members(&strip_relaxed_precision(
                    &crate::samplers::one_sampler_per_texture(&fragment, &primary)?,
                ))?,
            )?)?)?;
            let mut fragment_scan = scan(&f, Stage::Fragment)?;
            fragment_scan.words = fragment_position_w(&fragment_scan.words)?;
            parse(&fragment_scan.words, clip).context("fragment program")
        },
    );
    let (vertex_scan, mut vertex) = v_parsed?;
    let mut fragment = f_parsed?;
    pad_fragment_outputs(&mut fragment);
    if opengl_shading_language {
        loads_no_compared_texture(&vertex)?;
        loads_no_compared_texture(&fragment)?;
    }
    flat_integer_varyings(&mut vertex, naga::ShaderStage::Vertex);
    flat_integer_varyings(&mut fragment, naga::ShaderStage::Fragment);

    // Textures of both stages, bound alike: a slot for each property and kind ([`SlotKey`]).
    let mut names: BTreeSet<SlotKey> = BTreeSet::new();
    let mut dims: HashMap<SlotKey, TextureDim> = HashMap::new();
    let mut slots: HashMap<SlotKey, TextureSlot> = HashMap::new();
    // The further variables of textures sampled through several samplers: name and slot.
    let mut further: BTreeMap<String, SlotKey> = BTreeMap::new();
    for module in [&vertex, &fragment] {
        let used = sampled_through(module);
        for (_, g) in module.global_variables.iter() {
            if g.space != AddressSpace::Handle {
                continue;
            }
            if matches!(
                module.types[g.ty].inner,
                TypeInner::Image {
                    class: naga::ImageClass::Storage { .. },
                    ..
                }
            ) {
                continue;
            }
            let variable = g.name.clone().unwrap_or_default();
            let sampler = matches!(module.types[g.ty].inner, TypeInner::Sampler { .. });
            // A further variable of a texture is its texture's slot again.
            let name = match sampler {
                true => variable.as_str(),
                false => crate::samplers::variable_texture(&variable),
            };
            let property = slot_property(name, sampler).ok_or_else(|| {
                anyhow!("sampler `{name}` is neither a texture's nor an inline sampler state")
            })?;
            let key: SlotKey = (property, compares(&module.types[g.ty].inner));
            if !sampler && name != variable {
                further.insert(variable.clone(), key.clone());
            }
            let slot = slots.entry(key.clone()).or_default();
            slot.comparison = key.1;
            match module.types[g.ty].inner {
                TypeInner::Image {
                    dim,
                    arrayed,
                    class,
                } => {
                    let dimension = texture_dim(name, dim, arrayed)?;
                    let multisampled = matches!(
                        class,
                        naga::ImageClass::Sampled { multi: true, .. }
                            | naga::ImageClass::Depth { multi: true }
                    );
                    if multisampled && dimension != TextureDim::D2 {
                        bail!("multisampled texture `{name}` must be two-dimensional");
                    }
                    if dims.contains_key(&key) && slot.multisampled != multisampled {
                        bail!("texture `{name}` has different sample counts across stages");
                    }
                    slot.multisampled = multisampled;
                    dims.insert(key.clone(), dimension);
                    let sample = match class {
                        naga::ImageClass::Depth { .. } => SampleKind::Depth,
                        naga::ImageClass::Sampled {
                            kind: naga::ScalarKind::Sint,
                            ..
                        } => SampleKind::Sint,
                        naga::ImageClass::Sampled {
                            kind: naga::ScalarKind::Uint,
                            ..
                        } => SampleKind::Uint,
                        _ => SampleKind::Float,
                    };
                    // Both stages declare a texture alike.
                    if slot.sample == SampleKind::Float {
                        slot.sample = sample;
                    } else if sample != SampleKind::Float && sample != slot.sample {
                        bail!("texture `{}` is declared with different texel types", key.0);
                    }
                }
                TypeInner::Sampler { .. } => {
                    // A sampler the program declares and never samples through binds nothing.
                    slot.sampler |= used.contains(&variable);
                    // The device that refuses no wrongly spelt name reads it leniently.
                    let read = |n: &str| match named_samplers {
                        Some(rule) if !rule.refuses_misspelt_inline => {
                            InlineSampler::read_leniently(n)
                        }
                        _ => InlineSampler::from_name(n),
                    };
                    if key.0 == name {
                        slot.inline = read(name);
                    } else if !textures_named(module, &key.0) {
                        slot.inline = read(&key.0);
                    }
                }
                _ => {}
            }
            names.insert(key);
        }
    }
    match named_samplers {
        Some(rule) if rule.per_stage => {
            named_samplers_resolve(&[&vertex], rule)?;
            named_samplers_resolve(&[&fragment], rule)?;
        }
        Some(rule) => named_samplers_resolve(&[&vertex, &fragment], rule)?,
        None => {}
    }
    // A main texture that is compared too or has further variables is a slot of the
    // program's, like a typed one; so is one the program never samples through its own sampler
    // (only through another sampler, or only loaded): the renderer's main group would bind a
    // sampler nothing uses, which counts against the device's samplers of a stage.
    let main = (MAIN_TEXTURE.to_string(), false);
    let main_texture = dims.get(&main).copied().unwrap_or(TextureDim::D2) == TextureDim::D2
        && slots.get(&main).is_some_and(|slot| {
            slot.sample == SampleKind::Float && !slot.multisampled && slot.sampler
        })
        && !names.contains(&(MAIN_TEXTURE.to_string(), true))
        && !further.values().any(|key| key.0 == MAIN_TEXTURE)
        && names.remove(&main);
    let keys: Vec<SlotKey> = names.into_iter().collect();
    let slot_of = |key: &SlotKey| {
        keys.iter()
            .position(|k| k == key)
            .map(|k| k as u32)
            .ok_or_else(|| anyhow!("texture `{}`", key.0))
    };
    let texture_aliases = further
        .values()
        .map(slot_of)
        .collect::<Result<Vec<u32>>>()?;
    let further: Vec<String> = further.into_keys().collect();

    // Structured (and byte address) buffers of both stages, bound alike: read-only unless the
    // fragment program writes one (a vertex program cannot).
    let mut buffers: Vec<BufferSlot> = Vec::new();
    for (stage, module) in [("vertex", &vertex), ("fragment", &fragment)] {
        for (_, g) in module.global_variables.iter() {
            let AddressSpace::Storage { access } = g.space else {
                continue;
            };
            let name = block_name(module, g);
            let read_only = !access.contains(naga::StorageAccess::STORE);
            if !read_only && stage == "vertex" {
                bail!(
                    "buffer `{name}` is written by the vertex program, which wgpu does not allow"
                );
            }
            let register = (!read_only)
                .then(|| uav_registers.get(&name).copied())
                .flatten();
            match buffers.iter_mut().find(|b| b.name == name) {
                Some(b) => {
                    b.read_only &= read_only;
                    b.register = b.register.or(register);
                }
                None => buffers.push(BufferSlot {
                    name,
                    read_only,
                    register,
                }),
            }
        }
    }
    // Collect explicit fragment `RWTexture*` registers before auto-assigning unnumbered buffers
    // so an unnumbered buffer never collides with an explicit `RWTexture* : register(uN)`.
    let explicit_storage_texture_registers: std::collections::HashSet<u32> = fragment
        .global_variables
        .iter()
        .filter_map(|(_, g)| {
            if g.space == AddressSpace::Handle
                && matches!(
                    fragment.types[g.ty].inner,
                    TypeInner::Image {
                        class: naga::ImageClass::Storage { .. },
                        ..
                    }
                )
            {
                let name = g.name.as_deref().unwrap_or_default();
                uav_registers.get(name).copied()
            } else {
                None
            }
        })
        .collect();
    // A written buffer without a register takes the next free one after the render targets,
    // as FXC assigns it (measured: with one target, Unity binds the random write target at 1).
    let mut next = fragment_targets(&fragment);
    for k in 0..buffers.len() {
        // A hidden counter (`<name>@count`) is part of its buffer's UAV, with no register.
        if buffers[k].read_only
            || buffers[k].register.is_some()
            || buffers[k].name.ends_with("@count")
        {
            continue;
        }
        while buffers.iter().any(|b| b.register == Some(next))
            || explicit_storage_texture_registers.contains(&next)
        {
            next += 1;
        }
        buffers[k].register = Some(next);
    }
    for b in buffers.iter().filter(|b| !b.read_only) {
        if vertex.global_variables.iter().any(|(_, g)| {
            matches!(g.space, AddressSpace::Storage { .. }) && block_name(&vertex, g) == b.name
        }) {
            bail!(
                "buffer `{}` is written by the fragment program and read by the vertex program, which wgpu does not allow",
                b.name
            );
        }
    }

    // Storage textures (`RWTexture*`) of the fragment program (bound in group 3 after `buffers`).
    for (_, g) in vertex.global_variables.iter() {
        if g.space == AddressSpace::Handle
            && matches!(
                vertex.types[g.ty].inner,
                TypeInner::Image {
                    class: naga::ImageClass::Storage { .. },
                    ..
                }
            )
        {
            let name = g.name.clone().unwrap_or_default();
            bail!(
                "storage texture `{name}` is used by the vertex program, which wgpu does not allow"
            );
        }
    }
    let loaded_frag = crate::compute::loaded_images(&fragment);
    let mut storage_textures: Vec<StorageTextureSlot> = Vec::new();
    let frag_handles: Vec<_> = fragment.global_variables.iter().map(|(h, _)| h).collect();
    for h in frag_handles {
        let g = &fragment.global_variables[h];
        if g.space != AddressSpace::Handle {
            continue;
        }
        let TypeInner::Image {
            dim,
            arrayed,
            class: naga::ImageClass::Storage { format, .. },
        } = fragment.types[g.ty].inner
        else {
            continue;
        };
        let name = g.name.clone().unwrap_or_default();
        let tex_dim = texture_dim(&name, dim, arrayed)?;
        let register = match uav_registers.get(&name).copied() {
            Some(r) => r,
            None => {
                while buffers.iter().any(|b| b.register == Some(next))
                    || explicit_storage_texture_registers.contains(&next)
                    || storage_textures.iter().any(|t| t.register == next)
                {
                    next += 1;
                }
                let r = next;
                next += 1;
                r
            }
        };
        let new_format = uav_texture_formats
            .iter()
            .find(|(r, _)| *r == register)
            .and_then(|(_, f)| crate::compute::storage_format(f))
            .unwrap_or(format);
        let write_only = !loaded_frag.contains(&h);
        let access = if write_only {
            naga::StorageAccess::STORE
        } else {
            naga::StorageAccess::LOAD | naga::StorageAccess::STORE
        };
        let ty = fragment.types.insert(
            Type {
                name: None,
                inner: TypeInner::Image {
                    dim,
                    arrayed,
                    class: naga::ImageClass::Storage {
                        format: new_format,
                        access,
                    },
                },
            },
            Span::UNDEFINED,
        );
        fragment.global_variables[h].ty = ty;
        storage_textures.push(StorageTextureSlot {
            name,
            dim: tex_dim,
            format: format!("{new_format:?}"),
            write_only,
            register,
        });
    }
    if !storage_textures.is_empty() {
        crate::compute::reject_storage_texture_params(&fragment)?;
    }
    let texture_dims: Vec<TextureDim> = keys
        .iter()
        .map(|t| dims.get(t).copied().unwrap_or(TextureDim::D2))
        .collect();
    let texture_slots: Vec<TextureSlot> = keys
        .iter()
        .map(|t| slots.get(t).copied().unwrap_or_default())
        .collect();

    // The program's cbuffers packed into uniform bindings, laid out alike in both stages.
    let read_uniforms = read_uniform_names(&[&vertex, &fragment]);
    let layout = block_layout(&[&vertex, &fragment], Some(&read_uniforms));
    merge_blocks(&mut vertex, &layout)?;
    merge_blocks(&mut fragment, &layout)?;
    pad_member_gaps(&mut vertex)?;
    pad_member_gaps(&mut fragment)?;

    let vertex_uniforms = rebind(&mut vertex, &layout, &keys, &further, &buffers, &[])?;
    let fragment_uniforms = rebind(
        &mut fragment,
        &layout,
        &keys,
        &further,
        &buffers,
        &storage_textures,
    )?;
    let textures: Vec<String> = keys.into_iter().map(|(property, _)| property).collect();

    let mut uniforms = vertex_uniforms.clone();
    for u in &fragment_uniforms {
        match uniforms.iter().find(|v| v.name == u.name) {
            Some(v) if v.offset != u.offset => {
                bail!(
                    "uniform `{}` is at offset {} in the vertex program and {} in the fragment program",
                    u.name,
                    v.offset,
                    u.offset
                )
            }
            Some(_) => {}
            None => uniforms.push(u.clone()),
        }
    }
    for u in &mut uniforms {
        u.unread = !read_uniforms.contains(&u.name);
    }
    let uniform_size = [&vertex, &fragment]
        .iter()
        .filter_map(|m| uniform_block(m).map(|(_, span)| span))
        .max()
        .unwrap_or(0)
        .max(if layout.bases.len() > 1 {
            layout.size
        } else {
            0
        });
    // A program's only block is its binding, as large as either stage declares it.
    let uniform_bindings = match layout.bases.len() {
        0 => Vec::new(),
        1 => vec![crate::UniformBinding {
            offset: 0,
            size: uniform_size,
        }],
        _ => layout.bindings.clone(),
    };

    let (v_out, f_out) = rayon::join(
        || -> Result<(String, String, bool, bool)> {
            unwrap_padded_uniform_arrays(&mut vertex);
            prune_unread_uniform_members(&mut vertex)?;
            fit_vertex(&mut vertex, &vertex_scan.input_semantics, clip)?;
            let extra_vertex_inputs = vertex.entry_points.iter().any(|e| {
                e.function.arguments.iter().any(|a| {
                    matches!(a.binding, Some(Binding::Location { location, .. }) if location >= FIRST_EXTRA_LOCATION)
                })
            });
            let vertex_inputs = vertex.entry_points.iter().any(|e| {
                e.function
                    .arguments
                    .iter()
                    .any(|a| matches!(a.binding, Some(Binding::Location { .. })))
            });
            promote_readonly_const_locals(&mut vertex);
            lower_nonfloat_vector_selects(&mut vertex);
            spill_loop_continuing_results(&mut vertex);
            name_deep_expressions(&mut vertex);
            order_types(&mut vertex);
            let (wgsl, entry) =
                to_wgsl_with_entry(&vertex, naga::ShaderStage::Vertex).context("vertex program")?;
            Ok((wgsl, entry, extra_vertex_inputs, vertex_inputs))
        },
        || -> Result<(String, String)> {
            unwrap_padded_uniform_arrays(&mut fragment);
            prune_unread_uniform_members(&mut fragment)?;
            promote_readonly_const_locals(&mut fragment);
            lower_nonfloat_vector_selects(&mut fragment);
            spill_loop_continuing_results(&mut fragment);
            name_deep_expressions(&mut fragment);
            order_types(&mut fragment);
            to_wgsl_with_entry(&fragment, naga::ShaderStage::Fragment).context("fragment program")
        },
    );
    let (vertex_wgsl, vertex_entry, extra_vertex_inputs, vertex_inputs) = v_out?;
    let (fragment_wgsl, fragment_entry) = f_out?;
    let fragment_without_depth = if fragment_wgsl.contains("frag_depth") {
        without_depth_output(&fragment_wgsl).ok().flatten()
    } else {
        None
    };
    Ok(Compiled {
        vertex: vertex_wgsl,
        fragment: fragment_wgsl,
        vertex_entry,
        fragment_entry,
        uniforms,
        instanced_properties: Vec::new(),
        mesh_instance_stride: Some(0),
        mesh_instance_uniform_scaling: false,
        mesh_instance_max_count: None,
        uniform_size,
        uniform_bindings,
        textures,
        texture_dims,
        main_texture,
        keywords: Vec::new(),
        texture_slots,
        texture_aliases,
        buffers,
        storage_textures,
        blocks: layout
            .bases
            .iter()
            .zip(&layout.spans)
            .map(|((name, offset), size)| crate::BlockRange {
                name: name.clone(),
                offset: *offset,
                size: *size,
            })
            .collect(),
        extra_vertex_inputs,
        vertex_inputs,
        framebuffer_fetch: 0,
        native_stages: None,
        native_fragment_outputs: 0,
        native_fragment_output_kinds: Vec::new(),
        fragment_without_depth,
        gles_pretranslated: None,
    })
}

#[cfg(test)]
#[path = "../fit_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests.rs"]
mod wgsl_entry_tests;
