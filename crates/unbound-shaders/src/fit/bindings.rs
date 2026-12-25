use super::uniform_layout::{BlockLayout, block_name};
use crate::{BufferSlot, InlineSampler, Scalar, StorageTextureSlot, TextureDim, Uniform};
use anyhow::{Result, anyhow, bail};
use naga::{
    AddressSpace, Expression, Handle, Module, ResourceBinding, Span, StructMember, Type, TypeInner,
    VectorSize,
};
use std::collections::{HashMap, HashSet};

pub(super) const MAIN_TEXTURE: &str = "_MainTex";

/// A texture variable's dimension.
pub(crate) fn texture_dim(
    name: &str,
    dim: naga::ImageDimension,
    arrayed: bool,
) -> Result<TextureDim> {
    use naga::ImageDimension as D;
    Ok(match (dim, arrayed) {
        (D::D2, false) => TextureDim::D2,
        (D::D2, true) => TextureDim::D2Array,
        (D::Cube, false) => TextureDim::Cube,
        (D::Cube, true) => TextureDim::CubeArray,
        (D::D3, false) => TextureDim::D3,
        _ => bail!("texture `{name}` ({dim:?}, arrayed: {arrayed}) is not supported"),
    })
}

/// A texture or sampler variable's texture property: `_MainTex.t` / `_MainTex.s` (a
/// `sampler2D`), `_MainTex` / `sampler_MainTex` (separate objects).
pub(crate) fn texture_property(name: &str, sampler: bool) -> Option<String> {
    if let Some(p) = name.strip_suffix(".t").or_else(|| name.strip_suffix(".s")) {
        return Some(p.to_string());
    }
    if sampler {
        return name
            .strip_prefix("sampler")
            .filter(|p| !p.is_empty())
            .map(str::to_string);
    }
    Some(name.to_string())
}

/// The samplers a module samples through: the sampler variables its entry points reach. The
/// SPIR-V reader gives every function an expression of every global, and a sample redirected to
/// another sampler ([`crate::samplers::own_samplers`]) leaves its old sampler's load behind, so
/// what the functions merely mention is more: the module's compacted copy keeps what they use.
pub(super) fn sampled_through(module: &Module) -> HashSet<String> {
    let mut used = module.clone();
    naga::compact::compact(&mut used, naga::compact::KeepUnused::No);
    used.global_variables
        .iter()
        .filter(|(_, g)| matches!(used.types[g.ty].inner, TypeInner::Sampler { .. }))
        .filter_map(|(_, g)| g.name.clone())
        .collect()
}

/// The global variables a module's functions read.
fn referenced(module: &Module) -> HashSet<Handle<naga::GlobalVariable>> {
    module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|e| &e.function))
        .flat_map(|f| f.expressions.iter())
        .filter_map(|(_, e)| match e {
            Expression::GlobalVariable(g) => Some(*g),
            _ => None,
        })
        .collect()
}

/// Where a program samples through the samplers it names, each sampler `stages` use is one of a
/// texture they use, or an inline state: the Vulkan Editor (both stages together) and the
/// Metal one (each stage alone) refuse a program with any other, in these words
/// (tests/projects/samplerstates `Shapes`, where the program declares the sampler's texture
/// and does not use it, and `Used*`, where it uses it); a wrongly spelt inline state is refused
/// where `rule` says so (Vulkan).
pub(super) fn named_samplers_resolve(
    stages: &[&Module],
    rule: unbound_graphics::NamedSamplers,
) -> Result<()> {
    let used: Vec<(&Module, HashSet<Handle<naga::GlobalVariable>>)> =
        stages.iter().map(|m| (*m, referenced(m))).collect();
    let variables = |sampler: bool| {
        used.iter().flat_map(move |(module, used)| {
            module
                .global_variables
                .iter()
                .filter(move |(h, g)| {
                    used.contains(h)
                        && g.space == AddressSpace::Handle
                        && sampler == matches!(module.types[g.ty].inner, TypeInner::Sampler { .. })
                })
                .filter_map(|(_, g)| g.name.as_deref())
        })
    };
    let textures: HashSet<String> = variables(false)
        .filter_map(|name| texture_property(crate::samplers::variable_texture(name), false))
        .collect();
    for name in variables(true) {
        if texture_property(name, true).is_some_and(|p| textures.contains(&p)) {
            continue;
        }
        // The Editor names a sampler in lower case, and one that does not start with
        // `sampler` with that word before it.
        let lower = name.to_ascii_lowercase();
        let named = match lower.starts_with("sampler") {
            true => lower,
            false => format!("sampler{lower}"),
        };
        match InlineSampler::parse(&named) {
            Ok(Some(_)) => {}
            Ok(None) => bail!(
                "Unrecognized sampler '{named}' - does not match any texture and is not a recognized inline name (should contain filter and wrap modes)"
            ),
            Err(wrong) if rule.refuses_misspelt_inline => bail!("{wrong}"),
            Err(_) => {}
        }
    }
    Ok(())
}

/// Whether a module has a texture (image) variable for a property.
pub(super) fn textures_named(module: &Module, property: &str) -> bool {
    module.global_variables.iter().any(|(_, g)| {
        matches!(module.types[g.ty].inner, TypeInner::Image { .. })
            && g.name
                .as_deref()
                .and_then(|n| texture_property(n, false))
                .as_deref()
                == Some(property)
    })
}

/// A texture slot of a program: its texture property (or inline sampler's name), and whether
/// it is the property's comparing one. A texture a program samples with and without
/// comparisons is a slot of each kind, as glslang declares it a variable of each: the depth
/// texture with the sampler its comparisons go through, and the texture as its other samples
/// read it with their sampler.
pub(super) type SlotKey = (String, bool);

/// Whether a texture or sampler variable of this type is of its property's comparing slot: a
/// depth texture (one sampled with comparisons), a comparison sampler.
pub(super) fn compares(ty: &TypeInner) -> bool {
    matches!(
        ty,
        TypeInner::Image {
            class: naga::ImageClass::Depth { .. },
            ..
        } | TypeInner::Sampler { comparison: true }
    )
}

/// A texture or sampler variable's slot: its texture property, or (a sampler named like no
/// texture's, such as `my_point_clamp_sampler`) its own name when it spells an inline state.
pub(super) fn slot_property(name: &str, sampler: bool) -> Option<String> {
    match texture_property(name, sampler) {
        Some(p) => Some(p),
        // A wrongly spelt state is a slot too: only the devices that read the name refuse it
        // ([`named_samplers_resolve`]).
        None if sampler && InlineSampler::parse(name) != Ok(None) => Some(name.to_string()),
        None => None,
    }
}

/// Refuses a program that reads a texture it also compares with `Load`: glslang reads it from
/// the depth texture, which OpenGL's shading language cannot (the other devices read it).
pub(crate) fn loads_no_compared_texture(module: &Module) -> Result<()> {
    let functions = module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|e| &e.function));
    for f in functions {
        for (_, e) in f.expressions.iter() {
            let Expression::ImageLoad { image, .. } = e else {
                continue;
            };
            let Expression::GlobalVariable(g) = f.expressions[*image] else {
                continue;
            };
            let g = &module.global_variables[g];
            if compares(&module.types[g.ty].inner) {
                bail!(
                    "texture `{}` is compared and read with Load, which OpenGL's shading language cannot",
                    g.name.as_deref().unwrap_or("?")
                );
            }
        }
    }
    Ok(())
}

/// The name of the merged variable of uniform binding `k` ([`merge_blocks`]).
fn binding_variable(k: usize) -> String {
    match k {
        0 => "UnboundUniforms".to_string(),
        k => format!("UnboundUniforms{k}"),
    }
}

/// Puts a module's uniform blocks into one per uniform binding at the layout's offsets (relative
/// to the binding's start): the first block's variable of each binding becomes the merged one
/// ([`binding_variable`]), member accesses of the others are redirected to it, and unused
/// variables are dropped.
pub(super) fn merge_blocks(module: &mut Module, layout: &BlockLayout) -> Result<()> {
    let blocks: Vec<Handle<naga::GlobalVariable>> = module
        .global_variables
        .iter()
        .filter(|(_, g)| {
            g.space == AddressSpace::Uniform
                && matches!(module.types[g.ty].inner, TypeInner::Struct { .. })
        })
        .map(|(h, _)| h)
        .collect();
    // One block in the whole program stays as it is; else every block moves to its offset (also
    // a stage's only block, so both stages agree).
    if blocks.is_empty() || layout.bases.len() < 2 {
        return Ok(());
    }
    // A gap before a block (one the other stage has) is a padding member: WGSL cannot place a
    // member after an unexplained gap.
    let vec4 = module.types.insert(
        Type {
            name: None,
            inner: TypeInner::Vector {
                size: VectorSize::Quad,
                scalar: naga::Scalar::F32,
            },
        },
        Span::UNDEFINED,
    );
    // Each block's merged variable and the index of its first member there.
    let mut moved: HashMap<Handle<naga::GlobalVariable>, (Handle<naga::GlobalVariable>, u32)> =
        HashMap::new();
    for (k, binding) in layout.bindings.iter().enumerate() {
        let mut order: Vec<(u32, Handle<naga::GlobalVariable>)> = blocks
            .iter()
            .filter_map(|h| {
                let name = block_name(module, &module.global_variables[*h]);
                if layout.binding(&name) != Some(k) {
                    return None;
                }
                let (_, base) = layout.bases.iter().find(|(n, _)| *n == name)?;
                Some((base - binding.offset, *h))
            })
            .collect();
        if order.is_empty() {
            continue;
        }
        order.sort_by_key(|(base, _)| *base);
        let mut members = Vec::new();
        let mut end = 0u32;
        let merged = order[0].1;
        for (base, h) in &order {
            let TypeInner::Struct {
                members: block_members,
                span,
            } = module.types[module.global_variables[*h].ty].inner.clone()
            else {
                continue;
            };
            let pad_start = end.div_ceil(16) * 16;
            if *base > pad_start {
                let count = (base - pad_start) / 16;
                let array = module.types.insert(
                    Type {
                        name: None,
                        inner: TypeInner::Array {
                            base: vec4,
                            size: naga::ArraySize::Constant(
                                std::num::NonZeroU32::new(count).unwrap(),
                            ),
                            stride: 16,
                        },
                    },
                    Span::UNDEFINED,
                );
                members.push(StructMember {
                    name: Some(format!("unbound_pad{}", members.len())),
                    ty: array,
                    binding: None,
                    offset: pad_start,
                });
            }
            end = base + span;
            moved.insert(*h, (merged, members.len() as u32));
            for m in block_members {
                members.push(StructMember {
                    name: m.name.clone(),
                    ty: m.ty,
                    binding: None,
                    offset: base + m.offset,
                });
            }
        }
        let name = binding_variable(k);
        let merged_ty = module.types.insert(
            Type {
                name: Some(name.clone()),
                inner: TypeInner::Struct {
                    members,
                    span: binding.size,
                },
            },
            Span::UNDEFINED,
        );
        module.global_variables[merged].ty = merged_ty;
        module.global_variables[merged].name = Some(name);
    }
    let redirect = |exprs: &mut naga::Arena<Expression>| -> Result<()> {
        // Member accesses: their index moves by the block's first member.
        let handles: Vec<Handle<Expression>> = exprs.iter().map(|(h, _)| h).collect();
        let mut bumps = Vec::new();
        for &e in &handles {
            if let Expression::AccessIndex { base, index } = exprs[e] {
                if let Expression::GlobalVariable(g) = exprs[base] {
                    if let Some((_, first)) = moved.get(&g) {
                        bumps.push((e, index + first));
                    }
                }
            }
        }
        for (e, index) in bumps {
            if let Expression::AccessIndex { index: i, .. } = &mut exprs[e] {
                *i = index;
            }
        }
        for &e in &handles {
            if let Expression::GlobalVariable(g) = &mut exprs[e] {
                if let Some((merged, _)) = moved.get(g) {
                    *g = *merged;
                }
            }
        }
        Ok(())
    };
    for (_, f) in module.functions.iter_mut() {
        redirect(&mut f.expressions)?;
    }
    for ep in module.entry_points.iter_mut() {
        redirect(&mut ep.function.expressions)?;
    }
    naga::compact::compact(module, naga::compact::KeepUnused::No);
    Ok(())
}

/// Fills the gaps between a uniform block's members with padding members: the WGSL writer gives
/// no offsets, so a member placed after a gap (a cbuffer array starts on a 16-byte register, after
/// a `float` that ends at 68) would be read back at its natural offset. Member accesses of the
/// block move to the members' new indices.
pub(super) fn pad_member_gaps(module: &mut Module) -> Result<()> {
    let blocks: Vec<Handle<naga::GlobalVariable>> = module
        .global_variables
        .iter()
        .filter(|(_, g)| {
            g.space == AddressSpace::Uniform
                && matches!(module.types[g.ty].inner, TypeInner::Struct { .. })
        })
        .map(|(h, _)| h)
        .collect();
    let f32_ty = module.types.insert(
        Type {
            name: None,
            inner: TypeInner::Scalar(naga::Scalar::F32),
        },
        Span::UNDEFINED,
    );
    let vec4 = module.types.insert(
        Type {
            name: None,
            inner: TypeInner::Vector {
                size: VectorSize::Quad,
                scalar: naga::Scalar::F32,
            },
        },
        Span::UNDEFINED,
    );
    let mut layouter = naga::proc::Layouter::default();
    layouter
        .update(module.to_ctx())
        .map_err(|e| anyhow!("laying out the uniform block: {e}"))?;
    let mut renumbered: HashMap<Handle<naga::GlobalVariable>, Vec<u32>> = HashMap::new();
    for h in blocks {
        let ty = module.global_variables[h].ty;
        let TypeInner::Struct { members, span } = module.types[ty].inner.clone() else {
            continue;
        };
        let mut out: Vec<StructMember> = Vec::new();
        let mut indices = Vec::new();
        let mut end = 0u32;
        for m in members {
            let layout = layouter[m.ty];
            let natural = layout.alignment.round_up(end);
            if m.offset < natural {
                bail!(
                    "uniform `{}` at offset {} overlaps the member before it (ends at {})",
                    m.name.as_deref().unwrap_or("?"),
                    m.offset,
                    end
                );
            }
            let mut at = end;
            while at < m.offset {
                let left = m.offset - at;
                let (ty, size) = if at % 16 == 0 && left >= 16 {
                    let count = left / 16;
                    let array = module.types.insert(
                        Type {
                            name: None,
                            inner: TypeInner::Array {
                                base: vec4,
                                size: naga::ArraySize::Constant(
                                    std::num::NonZeroU32::new(count).unwrap(),
                                ),
                                stride: 16,
                            },
                        },
                        Span::UNDEFINED,
                    );
                    (array, count * 16)
                } else {
                    (f32_ty, 4)
                };
                out.push(StructMember {
                    name: Some(format!("unbound_pad{}", out.len())),
                    ty,
                    binding: None,
                    offset: at,
                });
                at += size;
            }
            indices.push(out.len() as u32);
            end = m.offset + layout.size;
            out.push(m);
        }
        if out.len() == indices.len() {
            continue;
        }
        module.types.replace(
            ty,
            Type {
                name: module.types[ty].name.clone(),
                inner: TypeInner::Struct { members: out, span },
            },
        );
        renumbered.insert(h, indices);
    }
    if renumbered.is_empty() {
        return Ok(());
    }
    let renumber = |exprs: &mut naga::Arena<Expression>| {
        let handles: Vec<Handle<Expression>> = exprs.iter().map(|(h, _)| h).collect();
        let mut moves = Vec::new();
        for &e in &handles {
            if let Expression::AccessIndex { base, index } = exprs[e]
                && let Expression::GlobalVariable(g) = exprs[base]
                && let Some(indices) = renumbered.get(&g)
            {
                moves.push((e, indices[index as usize]));
            }
        }
        for (e, index) in moves {
            if let Expression::AccessIndex { index: i, .. } = &mut exprs[e] {
                *i = index;
            }
        }
    };
    for (_, f) in module.functions.iter_mut() {
        renumber(&mut f.expressions);
    }
    for ep in module.entry_points.iter_mut() {
        renumber(&mut ep.function.expressions);
    }
    Ok(())
}

/// The uniform block's type handle and size.
pub(super) fn uniform_block(module: &Module) -> Option<(Handle<Type>, u32)> {
    module
        .global_variables
        .iter()
        .find(|(_, g)| {
            g.space == AddressSpace::Uniform
                && g.binding
                    == Some(ResourceBinding {
                        group: 0,
                        binding: 0,
                    })
        })
        .and_then(|(_, g)| match &module.types[g.ty].inner {
            TypeInner::Struct { span, .. } => Some((g.ty, *span)),
            _ => None,
        })
}

/// The struct types of a module's group-0 uniform blocks, by binding.
#[cfg(any(debug_assertions, test))]
pub(super) fn uniform_blocks(module: &Module) -> impl Iterator<Item = Handle<Type>> + '_ {
    let mut blocks: Vec<(u32, Handle<Type>)> = module
        .global_variables
        .iter()
        .filter_map(
            |(_, g)| match (g.space, g.binding, &module.types[g.ty].inner) {
                (
                    AddressSpace::Uniform,
                    Some(ResourceBinding { group: 0, binding }),
                    TypeInner::Struct { .. },
                ) if binding != 1 => Some((binding, g.ty)),
                _ => None,
            },
        )
        .collect();
    blocks.sort_by_key(|(binding, _)| *binding);
    blocks.into_iter().map(|(_, ty)| ty)
}

/// Binds the uniform blocks and textures to the renderer's slots; returns the blocks' members, at
/// their offsets in the draw's uniform data.
pub(super) fn rebind(
    module: &mut Module,
    layout: &BlockLayout,
    textures: &[SlotKey],
    further: &[String],
    buffers: &[BufferSlot],
    storage_textures: &[StorageTextureSlot],
) -> Result<Vec<Uniform>> {
    // Each uniform block variable and where its binding starts in the uniform data.
    let mut blocks = Vec::new();
    let handles: Vec<_> = module.global_variables.iter().map(|(h, _)| h).collect();
    for h in handles {
        let g = &module.global_variables[h];
        match g.space {
            AddressSpace::Uniform => {
                // A program's only block keeps its own name; merged ones are named by binding.
                let name = block_name(module, g);
                let k = match layout.bases.len() {
                    0 | 1 => 0,
                    _ => (0..layout.bindings.len())
                        .find(|&k| binding_variable(k) == name)
                        .ok_or_else(|| anyhow!("uniform block `{name}` is in no binding"))?,
                };
                blocks.push((h, layout.bindings.get(k).map_or(0, |b| b.offset)));
                module.global_variables[h].binding = Some(ResourceBinding {
                    group: 0,
                    binding: super::uniform_binding_slot(k),
                });
            }
            AddressSpace::Handle => {
                let name = g.name.clone().unwrap_or_default();
                if matches!(
                    module.types[g.ty].inner,
                    TypeInner::Image {
                        class: naga::ImageClass::Storage { .. },
                        ..
                    }
                ) {
                    let j = storage_textures
                        .iter()
                        .position(|t| t.name == name)
                        .ok_or_else(|| anyhow!("storage texture `{name}`"))?;
                    module.global_variables[h].binding = Some(ResourceBinding {
                        group: 3,
                        binding: (buffers.len() + j) as u32,
                    });
                    continue;
                }
                let sampler = match &module.types[g.ty].inner {
                    TypeInner::Sampler { .. } => true,
                    TypeInner::Image {
                        class: naga::ImageClass::Sampled { .. } | naga::ImageClass::Depth { .. },
                        ..
                    } => false,
                    other => {
                        bail!(
                            "texture `{name}` ({other:?}) is not supported: only sampled textures are"
                        )
                    }
                };
                let key: SlotKey = (
                    slot_property(&name, sampler).unwrap_or_default(),
                    compares(&module.types[g.ty].inner),
                );
                let binding = if let Some(j) = further.iter().position(|v| *v == name) {
                    // A further variable of a texture, after the slots.
                    ResourceBinding {
                        group: 1,
                        binding: (2 * textures.len() + j) as u32,
                    }
                } else if key.0 == MAIN_TEXTURE && !textures.contains(&key) {
                    ResourceBinding {
                        group: 2,
                        binding: sampler as u32,
                    }
                } else {
                    let k = textures
                        .iter()
                        .position(|t| *t == key)
                        .ok_or_else(|| anyhow!("texture `{}`", key.0))?
                        as u32;
                    ResourceBinding {
                        group: 1,
                        binding: 2 * k + sampler as u32,
                    }
                };
                module.global_variables[h].binding = Some(binding);
            }
            AddressSpace::Storage { .. } => {
                let name = block_name(module, g);
                let k = buffers
                    .iter()
                    .position(|b| b.name == name)
                    .ok_or_else(|| anyhow!("buffer `{name}`"))?;
                // A buffer both stages share is read-only in each when either only reads it.
                if buffers[k].read_only
                    && let AddressSpace::Storage { access } = &mut module.global_variables[h].space
                {
                    *access = naga::StorageAccess::LOAD;
                }
                module.global_variables[h].binding = Some(ResourceBinding {
                    group: 3,
                    binding: k as u32,
                });
            }
            _ => {}
        }
    }
    let mut uniforms = Vec::new();
    for (block, base) in blocks {
        let g = &module.global_variables[block];
        let ty = g.ty;
        let TypeInner::Struct { members, .. } = &module.types[ty].inner else {
            bail!("the uniform block is not a struct");
        };
        for m in members {
            let Some(name) = m.name.clone() else { continue };
            if name.starts_with("unbound_pad") {
                continue;
            }
            let abs_offset = base + m.offset;
            let in_instancing_block =
                layout
                    .bases
                    .iter()
                    .zip(layout.spans.iter())
                    .any(|((bname, bstart), &bspan)| {
                        bname.starts_with("UnityInstancing_")
                            && abs_offset >= *bstart
                            && abs_offset < *bstart + bspan
                    });
            if in_instancing_block
                && expand_instancing_struct_array(module, m.ty, abs_offset, &mut uniforms)
            {
                continue;
            }
            if let Some(u) = uniform(module, &name, m.ty, abs_offset) {
                uniforms.push(u);
            }
        }
    }
    Ok(uniforms)
}

fn expand_instancing_struct_array(
    module: &Module,
    ty: Handle<Type>,
    offset: u32,
    out: &mut Vec<Uniform>,
) -> bool {
    let TypeInner::Array {
        base: element,
        size: naga::ArraySize::Constant(count),
        stride,
    } = &module.types[ty].inner
    else {
        return false;
    };
    let TypeInner::Struct { members, .. } = &module.types[*element].inner else {
        return false;
    };
    let mut expanded = false;
    for field in members {
        let Some(fname) = &field.name else { continue };
        if fname.starts_with("unbound_pad") {
            continue;
        }
        if let Some(mut u) = uniform(module, fname, field.ty, offset + field.offset)
            && u.count == 1
        {
            u.count = count.get();
            u.stride = *stride;
            out.push(u);
            expanded = true;
        } else {
            // Preserve unsupported struct-array members (nested arrays/structs) as a 0x0 sentinel
            // so `GpuInstancingLayout` detects them and falls back to per-instance replay rather
            // than silently dropping the field.
            out.push(Uniform {
                name: fname.clone(),
                offset: offset + field.offset,
                scalar: Scalar::Float,
                rows: 0,
                columns: 0,
                count: count.get(),
                stride: *stride,
                unread: false,
            });
            expanded = true;
        }
    }
    expanded
}

pub(crate) fn uniform(
    module: &Module,
    name: &str,
    ty: Handle<Type>,
    offset: u32,
) -> Option<Uniform> {
    let scalar = |s: naga::Scalar| match s.kind {
        naga::ScalarKind::Float => Some(Scalar::Float),
        naga::ScalarKind::Sint => Some(Scalar::Int),
        naga::ScalarKind::Uint | naga::ScalarKind::Bool => Some(Scalar::Uint),
        _ => None,
    };
    let base = |inner: &TypeInner| -> Option<(Scalar, u32, u32)> {
        match *inner {
            TypeInner::Scalar(s) => Some((scalar(s)?, 1, 1)),
            TypeInner::Vector { size, scalar: s } => Some((scalar(s)?, size as u32, 1)),
            TypeInner::Matrix {
                columns,
                rows,
                scalar: s,
            } => Some((scalar(s)?, rows as u32, columns as u32)),
            _ => None,
        }
    };
    let name = name.to_string();
    match &module.types[ty].inner {
        TypeInner::Array {
            base: element,
            size: naga::ArraySize::Constant(count),
            stride,
        } => {
            // A padded element: its first member (see `pad_array_elements`).
            let element = match &module.types[*element].inner {
                TypeInner::Struct { members, .. } => members.first()?.ty,
                _ => *element,
            };
            let (scalar, rows, columns) = base(&module.types[element].inner)?;
            Some(Uniform {
                name,
                offset,
                scalar,
                rows,
                columns,
                count: count.get(),
                stride: *stride,
                unread: false,
            })
        }
        inner => {
            let (scalar, rows, columns) = base(inner)?;
            Some(Uniform {
                name,
                offset,
                scalar,
                rows,
                columns,
                count: 1,
                stride: 0,
                unread: false,
            })
        }
    }
}
