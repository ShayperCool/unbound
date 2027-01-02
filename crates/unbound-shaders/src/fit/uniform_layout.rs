use anyhow::{Result, anyhow};
use naga::{AddressSpace, Expression, Handle, Module, ResourceBinding, Span, Type, TypeInner};
use std::collections::{HashMap, HashSet};

/// The program's uniform blocks (cbuffers) by name: each one's offset in the draw's uniform
/// data (each 16-byte aligned), in the order the vertex then the fragment program declare them,
/// except that blocks given standalone bindings follow the others ([`binding_layout`]), and the
/// uniform bindings they are packed into.
pub(super) struct BlockLayout {
    pub(super) bases: Vec<(String, u32)>,
    /// Each block's size, by `bases` index.
    pub(super) spans: Vec<u32>,
    /// Each block's binding, by `bases` index.
    pub(super) binding_of: Vec<usize>,
    pub(super) bindings: Vec<crate::UniformBinding>,
    pub(super) size: u32,
}

impl BlockLayout {
    /// The binding a uniform block variable (named after its cbuffer) is packed into.
    pub(super) fn binding(&self, block: &str) -> Option<usize> {
        let k = self.bases.iter().position(|(n, _)| n == block)?;
        Some(self.binding_of[k])
    }
}

pub(super) fn block_name(module: &Module, g: &naga::GlobalVariable) -> String {
    // glslang's cbuffer variables are anonymous; their struct type has the cbuffer's name.
    g.name
        .clone()
        .filter(|n| !n.is_empty())
        .or_else(|| module.types[g.ty].name.clone())
        .unwrap_or_default()
}

fn collect_block_roots(
    block: &naga::Block,
    roots: &mut Vec<Handle<Expression>>,
    calls: &mut Vec<Handle<naga::Function>>,
    hit_ray_pipeline: &mut bool,
) {
    for stmt in block.iter() {
        match stmt {
            naga::Statement::Block(b) => {
                collect_block_roots(b, roots, calls, hit_ray_pipeline);
            }
            naga::Statement::If {
                condition,
                accept,
                reject,
            } => {
                roots.push(*condition);
                collect_block_roots(accept, roots, calls, hit_ray_pipeline);
                collect_block_roots(reject, roots, calls, hit_ray_pipeline);
            }
            naga::Statement::Switch { selector, cases } => {
                roots.push(*selector);
                for c in cases {
                    collect_block_roots(&c.body, roots, calls, hit_ray_pipeline);
                }
            }
            naga::Statement::Loop {
                body,
                continuing,
                break_if,
            } => {
                collect_block_roots(body, roots, calls, hit_ray_pipeline);
                collect_block_roots(continuing, roots, calls, hit_ray_pipeline);
                if let Some(b) = break_if {
                    roots.push(*b);
                }
            }
            naga::Statement::Return { value } => {
                if let Some(v) = value {
                    roots.push(*v);
                }
            }
            naga::Statement::Store { pointer, value } => {
                roots.push(*pointer);
                roots.push(*value);
            }
            naga::Statement::ImageStore {
                image,
                coordinate,
                array_index,
                value,
            } => {
                roots.push(*image);
                roots.push(*coordinate);
                if let Some(a) = array_index {
                    roots.push(*a);
                }
                roots.push(*value);
            }
            naga::Statement::Call {
                function,
                arguments,
                ..
            } => {
                calls.push(*function);
                roots.extend_from_slice(arguments);
            }
            naga::Statement::Atomic {
                pointer,
                value,
                fun,
                ..
            } => {
                roots.push(*pointer);
                roots.push(*value);
                if let naga::AtomicFunction::Exchange { compare: Some(cmp) } = fun {
                    roots.push(*cmp);
                }
            }
            naga::Statement::WorkGroupUniformLoad { pointer, .. } => roots.push(*pointer),
            naga::Statement::RayQuery { query, fun } => {
                roots.push(*query);
                if let naga::RayQueryFunction::Initialize {
                    acceleration_structure,
                    descriptor,
                } = fun
                {
                    roots.push(*acceleration_structure);
                    roots.push(*descriptor);
                }
            }
            naga::Statement::SubgroupBallot { predicate, .. } => {
                if let Some(p) = predicate {
                    roots.push(*p);
                }
            }
            naga::Statement::SubgroupCollectiveOperation { argument, .. } => {
                roots.push(*argument);
            }
            naga::Statement::SubgroupGather { argument, mode, .. } => {
                roots.push(*argument);
                match mode {
                    naga::GatherMode::BroadcastFirst => {}
                    naga::GatherMode::Broadcast(i)
                    | naga::GatherMode::Shuffle(i)
                    | naga::GatherMode::ShuffleDown(i)
                    | naga::GatherMode::ShuffleUp(i)
                    | naga::GatherMode::ShuffleXor(i)
                    | naga::GatherMode::QuadBroadcast(i) => roots.push(*i),
                    naga::GatherMode::QuadSwap(_) => {}
                }
            }
            naga::Statement::ImageAtomic {
                image,
                coordinate,
                array_index,
                value,
                fun,
            } => {
                roots.push(*image);
                roots.push(*coordinate);
                if let Some(a) = array_index {
                    roots.push(*a);
                }
                roots.push(*value);
                if let naga::AtomicFunction::Exchange { compare: Some(cmp) } = fun {
                    roots.push(*cmp);
                }
            }
            naga::Statement::RayPipelineFunction(_) => {
                *hit_ray_pipeline = true;
            }
            naga::Statement::CooperativeStore { target, data } => {
                roots.push(*target);
                roots.push(data.pointer);
                roots.push(data.stride);
            }
            naga::Statement::Emit(_)
            | naga::Statement::Break
            | naga::Statement::Continue
            | naga::Statement::Kill
            | naga::Statement::ControlBarrier(_)
            | naga::Statement::MemoryBarrier(_) => {}
        }
    }
}

fn visit_non_field_access_children(expr: &Expression, mut f: impl FnMut(Handle<Expression>)) {
    match expr {
        Expression::Access { base, index } => {
            f(*base);
            f(*index);
        }
        Expression::AccessIndex { base, .. } => f(*base),
        Expression::Splat { value, .. } => f(*value),
        Expression::Swizzle { vector, .. } => f(*vector),
        Expression::Compose { components, .. } => {
            for &c in components {
                f(c);
            }
        }
        Expression::Load { pointer } => f(*pointer),
        Expression::ImageSample {
            image,
            sampler,
            coordinate,
            array_index,
            level,
            depth_ref,
            ..
        } => {
            f(*image);
            f(*sampler);
            f(*coordinate);
            if let Some(a) = array_index {
                f(*a);
            }
            match level {
                naga::SampleLevel::Auto | naga::SampleLevel::Zero => {}
                naga::SampleLevel::Exact(e) | naga::SampleLevel::Bias(e) => f(*e),
                naga::SampleLevel::Gradient { x, y } => {
                    f(*x);
                    f(*y);
                }
            }
            if let Some(d) = depth_ref {
                f(*d);
            }
        }
        Expression::ImageLoad {
            image,
            coordinate,
            array_index,
            sample,
            level,
        } => {
            f(*image);
            f(*coordinate);
            if let Some(a) = array_index {
                f(*a);
            }
            if let Some(s) = sample {
                f(*s);
            }
            if let Some(l) = level {
                f(*l);
            }
        }
        Expression::ImageQuery { image, query } => {
            f(*image);
            if let naga::ImageQuery::Size { level: Some(l) } = query {
                f(*l);
            }
        }
        Expression::Unary { expr, .. } => f(*expr),
        Expression::Binary { left, right, .. } => {
            f(*left);
            f(*right);
        }
        Expression::Select {
            condition,
            accept,
            reject,
        } => {
            f(*condition);
            f(*accept);
            f(*reject);
        }
        Expression::Derivative { expr, .. } => f(*expr),
        Expression::Relational { argument, .. } => f(*argument),
        Expression::Math {
            arg,
            arg1,
            arg2,
            arg3,
            ..
        } => {
            f(*arg);
            if let Some(a) = arg1 {
                f(*a);
            }
            if let Some(a) = arg2 {
                f(*a);
            }
            if let Some(a) = arg3 {
                f(*a);
            }
        }
        Expression::As { expr, .. } => f(*expr),
        Expression::ArrayLength(e) => f(*e),
        Expression::RayQueryGetIntersection { query, .. }
        | Expression::RayQueryVertexPositions { query, .. } => f(*query),
        Expression::CooperativeLoad { data, .. } => {
            f(data.pointer);
            f(data.stride);
        }
        Expression::CooperativeMultiplyAdd { a, b, c } => {
            f(*a);
            f(*b);
            f(*c);
        }
        Expression::RayQueryProceedResult
        | Expression::Literal(_)
        | Expression::Constant(_)
        | Expression::Override(_)
        | Expression::ZeroValue(_)
        | Expression::FunctionArgument(_)
        | Expression::GlobalVariable(_)
        | Expression::LocalVariable(_)
        | Expression::CallResult(_)
        | Expression::AtomicResult { .. }
        | Expression::WorkGroupUniformLoadResult { .. }
        | Expression::SubgroupOperationResult { .. }
        | Expression::SubgroupBallotResult => {}
    }
}

/// Collects the names of uniform struct members actually read by any stage in `modules`.
///
/// Walks only functions reachable from entry points and expressions reachable from non-`Emit`
/// statements, avoiding cloning and compacting each module. Any uniform global referenced outside
/// a direct `AccessIndex` (such as a whole-block load, dynamic `Access`, or passing the block
/// pointer to a call) conservatively marks all of its struct's members as read.
pub(super) fn read_uniform_names(modules: &[&Module]) -> HashSet<String> {
    let mut read_names: HashSet<String> = HashSet::new();
    for &module in modules {
        let mut member_reads: HashMap<Handle<naga::GlobalVariable>, HashSet<u32>> = HashMap::new();
        let mut all_read: HashSet<Handle<naga::GlobalVariable>> = HashSet::new();
        let mut worklist: Vec<Handle<Expression>> = Vec::new();
        let mut expr_seen: Vec<bool> = Vec::new();

        let mut scan_func = |func: &naga::Function, out_calls: &mut Vec<Handle<naga::Function>>| {
            worklist.clear();
            for (_, local) in func.local_variables.iter() {
                if let Some(init) = local.init {
                    worklist.push(init);
                }
            }
            let mut hit_ray = false;
            collect_block_roots(&func.body, &mut worklist, out_calls, &mut hit_ray);
            if hit_ray {
                for (_, expr) in func.expressions.iter() {
                    if let Expression::GlobalVariable(g) = *expr
                        && module.global_variables[g].space == AddressSpace::Uniform
                    {
                        all_read.insert(g);
                    }
                }
            }
            let has_uniform_global = func.expressions.iter().any(|(_, expr)| {
                matches!(
                    *expr,
                    Expression::GlobalVariable(g)
                        if module.global_variables[g].space == AddressSpace::Uniform
                )
            });
            if !has_uniform_global {
                return;
            }
            expr_seen.clear();
            expr_seen.resize(func.expressions.len(), false);
            while let Some(eh) = worklist.pop() {
                let idx = eh.index();
                if expr_seen[idx] {
                    continue;
                }
                expr_seen[idx] = true;
                match &func.expressions[eh] {
                    Expression::GlobalVariable(g)
                        if module.global_variables[*g].space == AddressSpace::Uniform =>
                    {
                        all_read.insert(*g);
                    }
                    Expression::AccessIndex { base, index } => {
                        if let Expression::GlobalVariable(g) = func.expressions[*base]
                            && module.global_variables[g].space == AddressSpace::Uniform
                        {
                            member_reads.entry(g).or_default().insert(*index);
                        } else if !expr_seen[base.index()] {
                            worklist.push(*base);
                        }
                    }
                    other => {
                        visit_non_field_access_children(other, |child| {
                            if !expr_seen[child.index()] {
                                worklist.push(child);
                            }
                        });
                    }
                }
            }
        };

        let mut pending_calls: Vec<Handle<naga::Function>> = Vec::new();
        let mut visited_funcs = vec![false; module.functions.len()];
        for ep in &module.entry_points {
            scan_func(&ep.function, &mut pending_calls);
        }
        let mut cursor = 0usize;
        while cursor < pending_calls.len() {
            let fh = pending_calls[cursor];
            cursor += 1;
            if visited_funcs[fh.index()] {
                continue;
            }
            visited_funcs[fh.index()] = true;
            scan_func(&module.functions[fh], &mut pending_calls);
        }

        let insert_member = |module: &Module,
                             is_instancing_block: bool,
                             m: &naga::StructMember,
                             read_names: &mut HashSet<String>| {
            if let Some(name) = &m.name {
                read_names.insert(name.clone());
            }
            if is_instancing_block
                && let TypeInner::Array { base, .. } = &module.types[m.ty].inner
                && let TypeInner::Struct {
                    members: fields, ..
                } = &module.types[*base].inner
            {
                for f in fields {
                    if let Some(fname) = &f.name
                        && !fname.starts_with("unbound_pad")
                    {
                        read_names.insert(fname.clone());
                    }
                }
            }
        };
        for (g_handle, g) in module.global_variables.iter() {
            if g.space != AddressSpace::Uniform {
                continue;
            }
            let TypeInner::Struct { members, .. } = &module.types[g.ty].inner else {
                continue;
            };
            let is_instancing_block = block_name(module, g).starts_with("UnityInstancing_");
            if all_read.contains(&g_handle) {
                for m in members {
                    insert_member(module, is_instancing_block, m, &mut read_names);
                }
            } else if let Some(indices) = member_reads.get(&g_handle) {
                for &idx in indices {
                    if let Some(m) = members.get(idx as usize) {
                        insert_member(module, is_instancing_block, m, &mut read_names);
                    }
                }
            }
        }
    }
    read_names
}

/// Scans all expressions and statements in a compacted module to find, for each uniform block
/// global, which struct member indices are referenced via direct `AccessIndex(GlobalVariable(g), i)`
/// and which globals escape outside direct `AccessIndex` (whole-block loads, dynamic indexing,
/// call arguments, or ray-pipeline statements).
fn scan_all_uniform_member_refs(
    module: &Module,
) -> (
    HashMap<Handle<naga::GlobalVariable>, HashSet<u32>>,
    HashSet<Handle<naga::GlobalVariable>>,
) {
    let mut member_reads: HashMap<Handle<naga::GlobalVariable>, HashSet<u32>> = HashMap::new();
    let mut all_read: HashSet<Handle<naga::GlobalVariable>> = HashSet::new();
    let mut roots: Vec<Handle<Expression>> = Vec::new();
    let mut calls: Vec<Handle<naga::Function>> = Vec::new();
    let mut global_of_expr: Vec<Option<Handle<naga::GlobalVariable>>> = Vec::new();

    let mut scan_func = |func: &naga::Function| {
        let mut has_uniform = false;
        global_of_expr.clear();
        global_of_expr.resize(func.expressions.len(), None);
        for (eh, expr) in func.expressions.iter() {
            if let Expression::GlobalVariable(g) = *expr
                && module.global_variables[g].space == AddressSpace::Uniform
            {
                global_of_expr[eh.index()] = Some(g);
                has_uniform = true;
            }
        }
        if !has_uniform {
            return;
        }
        for (_, expr) in func.expressions.iter() {
            match expr {
                Expression::AccessIndex { base, index } => {
                    if let Some(g) = global_of_expr[base.index()] {
                        member_reads.entry(g).or_default().insert(*index);
                    }
                }
                other => {
                    visit_non_field_access_children(other, |child| {
                        if let Some(g) = global_of_expr[child.index()] {
                            all_read.insert(g);
                        }
                    });
                }
            }
        }
        roots.clear();
        calls.clear();
        for (_, local) in func.local_variables.iter() {
            if let Some(init) = local.init {
                roots.push(init);
            }
        }
        let mut hit_ray = false;
        collect_block_roots(&func.body, &mut roots, &mut calls, &mut hit_ray);
        if hit_ray {
            for g in global_of_expr.iter().flatten() {
                all_read.insert(*g);
            }
        }
        for &r in &roots {
            if let Some(g) = global_of_expr[r.index()] {
                all_read.insert(g);
            }
        }
    };

    for (_, func) in module.functions.iter() {
        scan_func(func);
    }
    for ep in &module.entry_points {
        scan_func(&ep.function);
    }
    (member_reads, all_read)
}

/// Drops unread members from a single stage's group-0 uniform blocks (excluding the renderer's
/// per-draw uniform at binding 1) AFTER cross-stage uniform reflection (`rebind`) and buffer
/// sizing (`uniform_size` / `uniform_bindings`) have already been finalized.
///
/// Trailing unread members are truncated completely, while interior gaps between kept members are
/// collapsed into minimal `vec4<f32>` / `array<vec4<f32>, N>` + `f32` padding members so every
/// read member remains at its exact original byte offset and the struct span never grows. This
/// eliminates massive unused UBO struct declarations from per-stage WGSL and GLSL ES shaders.
pub(super) fn prune_unread_uniform_members(module: &mut Module) -> Result<()> {
    super::order_types(module);
    naga::compact::compact(module, naga::compact::KeepUnused::No);
    let (member_reads, all_read) = scan_all_uniform_member_refs(module);

    let blocks: Vec<Handle<naga::GlobalVariable>> = module
        .global_variables
        .iter()
        .filter(|(h, g)| {
            g.space == AddressSpace::Uniform
                && !all_read.contains(h)
                && g.binding
                    != Some(ResourceBinding {
                        group: 0,
                        binding: 1,
                    })
                && matches!(module.types[g.ty].inner, TypeInner::Struct { .. })
        })
        .map(|(h, _)| h)
        .collect();
    if blocks.is_empty() {
        return Ok(());
    }

    let mut layouter = naga::proc::Layouter::default();
    layouter
        .update(module.to_ctx())
        .map_err(|e| anyhow!("laying out uniform block for pruning: {e}"))?;

    let mut f32_ty: Option<Handle<Type>> = None;
    let mut vec4_ty: Option<Handle<Type>> = None;
    let mut remapped: HashMap<Handle<naga::GlobalVariable>, Vec<Option<u32>>> = HashMap::new();

    for g_handle in blocks {
        let Some(used) = member_reads.get(&g_handle) else {
            continue;
        };
        if used.is_empty() {
            continue;
        }
        let old_ty = module.global_variables[g_handle].ty;
        let TypeInner::Struct { members, span } = module.types[old_ty].inner.clone() else {
            continue;
        };
        let kept_indices: Vec<usize> = (0..members.len())
            .filter(|i| used.contains(&(*i as u32)))
            .collect();
        if kept_indices.is_empty() || kept_indices.len() == members.len() {
            continue;
        }

        let last_member = &members[*kept_indices.last().unwrap()];
        let last_end = last_member.offset + layouter[last_member.ty].size;
        let max_kept_align = kept_indices
            .iter()
            .map(|&i| layouter[members[i].ty].alignment)
            .max()
            .unwrap_or(naga::proc::Alignment::ONE);
        let can_use_vec4_pad = naga::proc::Alignment::SIXTEEN.round_up(last_end) <= span;

        let mut out: Vec<naga::StructMember> = Vec::with_capacity(kept_indices.len() + 4);
        let mut old_to_new: Vec<Option<u32>> = vec![None; members.len()];
        let mut end = 0u32;
        let mut prev_was_struct = false;
        let mut struct_align = max_kept_align;
        let mut pad_failed = false;

        for &orig_idx in &kept_indices {
            let m = &members[orig_idx];
            let m_layout = layouter[m.ty];
            if m.offset < end {
                pad_failed = true;
                break;
            }
            let mut at = end;
            // In WGSL uniform address space and GLSL std140, the member following a nested struct
            // must start at or after `roundUp(16, SizeOf(S))`. Never insert `f32` pads inside that
            // mandatory tail; require the next member (or first pad) at `rounded` to be 16-byte
            // aligned so WGSL (which emits no `@align` attributes) places it at the exact offset.
            if prev_was_struct && at % 16 != 0 {
                let rounded = naga::proc::Alignment::SIXTEEN.round_up(at);
                if m.offset < rounded {
                    pad_failed = true;
                    break;
                }
                if rounded < m.offset {
                    if !can_use_vec4_pad || m.offset - rounded < 16 {
                        pad_failed = true;
                        break;
                    }
                } else if m_layout.alignment < naga::proc::Alignment::SIXTEEN {
                    pad_failed = true;
                    break;
                }
                at = rounded;
            }
            while at < m.offset {
                let left = m.offset - at;
                if at % 4 != 0 || left < 4 || left % 4 != 0 {
                    pad_failed = true;
                    break;
                }
                let (pad_ty, pad_size) = if can_use_vec4_pad && at % 16 == 0 && left >= 16 {
                    struct_align = struct_align.max(naga::proc::Alignment::SIXTEEN);
                    let v4 = *vec4_ty.get_or_insert_with(|| {
                        module.types.insert(
                            Type {
                                name: None,
                                inner: TypeInner::Vector {
                                    size: naga::VectorSize::Quad,
                                    scalar: naga::Scalar::F32,
                                },
                            },
                            Span::UNDEFINED,
                        )
                    });
                    let count = left / 16;
                    if count == 1 {
                        (v4, 16)
                    } else {
                        let arr_ty = module.types.insert(
                            Type {
                                name: None,
                                inner: TypeInner::Array {
                                    base: v4,
                                    size: naga::ArraySize::Constant(
                                        std::num::NonZeroU32::new(count).unwrap(),
                                    ),
                                    stride: 16,
                                },
                            },
                            Span::UNDEFINED,
                        );
                        (arr_ty, count * 16)
                    }
                } else {
                    struct_align = struct_align.max(naga::proc::Alignment::FOUR);
                    let f32_h = *f32_ty.get_or_insert_with(|| {
                        module.types.insert(
                            Type {
                                name: None,
                                inner: TypeInner::Scalar(naga::Scalar::F32),
                            },
                            Span::UNDEFINED,
                        )
                    });
                    (f32_h, 4)
                };
                out.push(naga::StructMember {
                    name: Some(format!("unbound_pad{}", out.len())),
                    ty: pad_ty,
                    binding: None,
                    offset: at,
                });
                at += pad_size;
            }
            if pad_failed {
                break;
            }
            old_to_new[orig_idx] = Some(out.len() as u32);
            end = m.offset + m_layout.size;
            prev_was_struct = matches!(module.types[m.ty].inner, TypeInner::Struct { .. });
            out.push(m.clone());
        }

        let new_span = struct_align.round_up(end);
        if pad_failed || new_span > span || (out.len() >= members.len() && new_span >= span) {
            continue;
        }

        let new_ty = module.types.insert(
            Type {
                name: module.types[old_ty].name.clone(),
                inner: TypeInner::Struct {
                    members: out,
                    span: new_span,
                },
            },
            Span::UNDEFINED,
        );
        module.global_variables[g_handle].ty = new_ty;
        remapped.insert(g_handle, old_to_new);
    }

    if remapped.is_empty() {
        return Ok(());
    }

    let renumber = |exprs: &mut naga::Arena<Expression>| {
        let handles: Vec<Handle<Expression>> = exprs.iter().map(|(h, _)| h).collect();
        let mut moves = Vec::new();
        for &e in &handles {
            if let Expression::AccessIndex { base, index } = exprs[e]
                && let Expression::GlobalVariable(g) = exprs[base]
                && let Some(map) = remapped.get(&g)
                && let Some(new_idx) = map.get(index as usize).copied().flatten()
            {
                moves.push((e, new_idx));
            }
        }
        for (e, new_idx) in moves {
            if let Expression::AccessIndex { index, .. } = &mut exprs[e] {
                *index = new_idx;
            }
        }
    };
    for (_, f) in module.functions.iter_mut() {
        renumber(&mut f.expressions);
    }
    for ep in module.entry_points.iter_mut() {
        renumber(&mut ep.function.expressions);
    }
    super::order_types(module);
    naga::compact::compact(module, naga::compact::KeepUnused::No);
    Ok(())
}

/// Replaces 16-byte-strided scalar wrapper-struct uniform arrays (created by
/// [`super::pad_array_elements`] to satisfy std140/WGSL 16-byte array stride, e.g.
/// `struct { float; float; float; float; }[300]`) with `array<vec4<T>, N>` AFTER uniform
/// reflection (`rebind`) has already recorded the original scalar element type.
///
/// Replacing 4-member wrapper structs with `vec4<T>` keeps identical byte offsets and stride while
/// eliminating hundreds/thousands of synthetic scalar struct fields that cause catastrophic
/// compile-time blowups in GLES/Metal shader translators. Because `AccessIndex(elem_ptr, 0)` on
/// `Pointer<Uniform, vec4<T>>` already yields `Pointer<Uniform, T>`, qualifying arrays need zero
/// expression rewrites.
pub(super) fn unwrap_padded_uniform_arrays(module: &mut Module) {
    let (_, all_read) = scan_all_uniform_member_refs(module);

    // Candidate `(uniform_global, member_idx) -> (scalar, count)`.
    let mut candidates: HashMap<
        (Handle<naga::GlobalVariable>, u32),
        (naga::Scalar, std::num::NonZeroU32),
    > = HashMap::new();
    for (g_handle, g) in module.global_variables.iter() {
        if g.space != AddressSpace::Uniform
            || all_read.contains(&g_handle)
            || g.binding
                == Some(ResourceBinding {
                    group: 0,
                    binding: 1,
                })
        {
            continue;
        }
        let TypeInner::Struct { members, span } = &module.types[g.ty].inner else {
            continue;
        };
        // Replacing `array<Wrap, N>` (alignment 4) with `array<vec4<T>, N>` (alignment 16) raises
        // the enclosing struct's alignment to 16. Skip blocks whose span is not 16-byte aligned so
        // we never fail `Disalignment::StructSpan` or grow `span` past `compiled.uniform_size`.
        if span % 16 != 0 {
            continue;
        }
        for (idx, m) in members.iter().enumerate() {
            if m.offset % 16 != 0 {
                continue;
            }
            let TypeInner::Array {
                base: elem_ty,
                size: naga::ArraySize::Constant(count),
                stride: 16,
            } = module.types[m.ty].inner
            else {
                continue;
            };
            let TypeInner::Struct {
                members: elem_members,
                span: 16,
            } = &module.types[elem_ty].inner
            else {
                continue;
            };
            let Some(first) = elem_members.first() else {
                continue;
            };
            if first.offset != 0 {
                continue;
            }
            if let TypeInner::Scalar(scalar) = module.types[first.ty].inner
                && scalar.width == 4
                && matches!(
                    scalar.kind,
                    naga::ScalarKind::Float | naga::ScalarKind::Sint | naga::ScalarKind::Uint
                )
            {
                candidates.insert((g_handle, idx as u32), (scalar, count));
            }
        }
    }
    if candidates.is_empty() {
        return;
    }

    // Disqualify any candidate whose array pointer, element pointer, or field-0 pointer escapes
    // outside `arr_ptr -> Access/AccessIndex -> AccessIndex(0) -> Load` (or is named in
    // `named_expressions`, which would emit illegal WGSL `let x = (&u.arr[i].x);`).
    let mut disqualified: HashSet<(Handle<naga::GlobalVariable>, u32)> = HashSet::new();
    let mut roots: Vec<Handle<Expression>> = Vec::new();
    let mut calls: Vec<Handle<naga::Function>> = Vec::new();

    let mut verify_func = |func: &naga::Function| {
        let len = func.expressions.len();
        let mut arr_ptr: Vec<Option<(Handle<naga::GlobalVariable>, u32)>> = vec![None; len];
        let mut elem_ptr: Vec<Option<(Handle<naga::GlobalVariable>, u32)>> = vec![None; len];
        let mut field_ptr: Vec<Option<(Handle<naga::GlobalVariable>, u32)>> = vec![None; len];
        let mut any_cand = false;

        for (eh, expr) in func.expressions.iter() {
            match *expr {
                Expression::AccessIndex { base, index } => {
                    if let Expression::GlobalVariable(g) = func.expressions[base]
                        && candidates.contains_key(&(g, index))
                    {
                        arr_ptr[eh.index()] = Some((g, index));
                        any_cand = true;
                    } else if let Some(cand) = arr_ptr[base.index()] {
                        elem_ptr[eh.index()] = Some(cand);
                    } else if let Some(cand) = elem_ptr[base.index()] {
                        if index == 0 {
                            field_ptr[eh.index()] = Some(cand);
                        } else {
                            disqualified.insert(cand);
                        }
                    }
                }
                Expression::Access { base, .. } => {
                    if let Some(cand) = arr_ptr[base.index()] {
                        elem_ptr[eh.index()] = Some(cand);
                    }
                }
                _ => {}
            }
        }
        if !any_cand {
            return;
        }

        let tracked = |h: Handle<Expression>| {
            arr_ptr[h.index()]
                .or(elem_ptr[h.index()])
                .or(field_ptr[h.index()])
        };
        for &named_h in func.named_expressions.keys() {
            if let Some(cand) = tracked(named_h) {
                disqualified.insert(cand);
            }
        }

        for (_, expr) in func.expressions.iter() {
            match expr {
                Expression::Access { base, index } => {
                    if let Some(cand) = elem_ptr[base.index()].or(field_ptr[base.index()]) {
                        disqualified.insert(cand);
                    }
                    if let Some(cand) = tracked(*index) {
                        disqualified.insert(cand);
                    }
                }
                Expression::AccessIndex { base, index } => {
                    if let Some(cand) = elem_ptr[base.index()]
                        && *index != 0
                    {
                        disqualified.insert(cand);
                    }
                    if let Some(cand) = field_ptr[base.index()] {
                        disqualified.insert(cand);
                    }
                }
                Expression::Load { pointer } => {
                    if let Some(cand) = arr_ptr[pointer.index()].or(elem_ptr[pointer.index()]) {
                        disqualified.insert(cand);
                    }
                }
                other => {
                    visit_non_field_access_children(other, |child| {
                        if let Some(cand) = tracked(child) {
                            disqualified.insert(cand);
                        }
                    });
                }
            }
        }

        roots.clear();
        calls.clear();
        for (_, local) in func.local_variables.iter() {
            if let Some(init) = local.init {
                roots.push(init);
            }
        }
        let mut hit_ray = false;
        collect_block_roots(&func.body, &mut roots, &mut calls, &mut hit_ray);
        if hit_ray {
            for &cand in candidates.keys() {
                disqualified.insert(cand);
            }
        }
        for &r in &roots {
            if let Some(cand) = tracked(r) {
                disqualified.insert(cand);
            }
        }
    };

    for (_, func) in module.functions.iter() {
        verify_func(func);
    }
    for ep in &module.entry_points {
        verify_func(&ep.function);
    }

    candidates.retain(|k, _| !disqualified.contains(k));
    if candidates.is_empty() {
        return;
    }

    // Group qualifying members by uniform global and update struct types in deterministic
    // global-variable arena and member-index order.
    let mut by_global: HashMap<
        Handle<naga::GlobalVariable>,
        Vec<(u32, naga::Scalar, std::num::NonZeroU32)>,
    > = HashMap::new();
    for ((g, idx), (scalar, count)) in candidates {
        by_global.entry(g).or_default().push((idx, scalar, count));
    }

    let globals_in_order: Vec<Handle<naga::GlobalVariable>> = module
        .global_variables
        .iter()
        .map(|(h, _)| h)
        .filter(|h| by_global.contains_key(h))
        .collect();
    for g_handle in globals_in_order {
        let mut updates = by_global.remove(&g_handle).unwrap();
        updates.sort_unstable_by_key(|&(idx, _, _)| idx);
        let old_ty = module.global_variables[g_handle].ty;
        let TypeInner::Struct { mut members, span } = module.types[old_ty].inner.clone() else {
            continue;
        };
        for (idx, scalar, count) in updates {
            let vec4_ty = module.types.insert(
                Type {
                    name: None,
                    inner: TypeInner::Vector {
                        size: naga::VectorSize::Quad,
                        scalar,
                    },
                },
                Span::UNDEFINED,
            );
            let arr_ty = module.types.insert(
                Type {
                    name: None,
                    inner: TypeInner::Array {
                        base: vec4_ty,
                        size: naga::ArraySize::Constant(count),
                        stride: 16,
                    },
                },
                Span::UNDEFINED,
            );
            members[idx as usize].ty = arr_ty;
        }
        let new_ty = module.types.insert(
            Type {
                name: module.types[old_ty].name.clone(),
                inner: TypeInner::Struct { members, span },
            },
            Span::UNDEFINED,
        );
        module.global_variables[g_handle].ty = new_ty;
    }

    super::order_types(module);
    naga::compact::compact(module, naga::compact::KeepUnused::No);
}

/// Whether a cbuffer holds per-draw or per-material uniforms (as opposed to pass-wide/global
/// state) and should be packed separately from shared global cbuffers when within budget.
pub(super) fn is_per_draw_block(
    name: &str,
    members: &[naga::StructMember],
    read_uniforms: Option<&HashSet<String>>,
) -> bool {
    let name = crate::scopes::canonical_cbuffer_name(name);
    name == "UnityPerDraw"
        || name == "UnityPerMaterial"
        || name == "PerInstance"
        || name == "UnityDrawCallInfo"
        || name.starts_with("UnityInstancing_")
        || name == "UnityInstancingDOTS_InstanceVisibility"
        || name == "unity_DOTSInstanceData"
        || name.starts_with("UnityDOTSInstancing_")
        || members.iter().any(|m| {
            let Some(member_name) = m.name.as_deref() else {
                return false;
            };
            if read_uniforms.is_some_and(|used| !used.contains(member_name)) {
                return false;
            }
            matches!(
                member_name,
                "unity_ObjectToWorld"
                    | "unity_WorldToObject"
                    | "glstate_matrix_modelview0"
                    | "glstate_matrix_transpose_modelview0"
                    | "glstate_matrix_invtrans_modelview0"
                    | "unity_WorldTransformParams"
                    | "unity_LODFade"
                    | "unity_LightData"
                    | "unity_ProbesOcclusion"
                    | "unity_RenderingLayer"
                    | "_GizmoBatchColor"
                    | "unity_SpriteColor"
                    | "_TextureSampleAdd"
            )
        })
}

pub(super) fn block_layout(
    modules: &[&Module],
    read_uniforms: Option<&HashSet<String>>,
) -> BlockLayout {
    let mut blocks: Vec<(String, u32, bool)> = Vec::new();
    for module in modules {
        for (_, g) in module.global_variables.iter() {
            if g.space != AddressSpace::Uniform {
                continue;
            }
            let TypeInner::Struct { members, span } = &module.types[g.ty].inner else {
                continue;
            };
            let name = block_name(module, g);
            let per_draw = is_per_draw_block(&name, members, read_uniforms);
            if let Some(existing) = blocks.iter_mut().find(|(n, _, _)| *n == name) {
                existing.2 |= per_draw;
            } else {
                blocks.push((name, *span, per_draw));
            }
        }
    }
    binding_layout(blocks)
}

/// Minimum size of a cbuffer given its own uniform binding when the split fits the binding budget:
/// large cbuffers (such as Forward+ tile/z-bin tables bound via `SetGlobalConstantBuffer`) then
/// avoid being merged with per-draw uniforms and can be shared across draws without copying.
const STANDALONE_CBUFFER_BYTES: u32 = 16384;

/// Whether a cbuffer should occupy its own uniform binding when within [`MAX_SPLIT_BINDINGS`]:
/// large constant buffers (`>= STANDALONE_CBUFFER_BYTES`) and the per-draw DOTS visibility array
/// (`UnityInstancingDOTS_InstanceVisibility`, 4 KB on Unity 6000.0) so DOTS draws can allocate
/// only their active visibility prefix while caching `UnityPerDraw`/`UnityPerMaterial`/metadata.
fn is_standalone_block(name: &str, span: u32) -> bool {
    span >= STANDALONE_CBUFFER_BYTES
        || crate::scopes::canonical_cbuffer_name(name) == "UnityInstancingDOTS_InstanceVisibility"
}

/// Minimum combined size of shared (non-per-draw) cbuffers before separating them from per-draw
/// cbuffers into their own uniform binding so the renderer can cache and reuse them across draws.
const SHARED_SPLIT_MIN_BYTES: u32 = 1024;

/// Maximum uniform bindings created by splitting per-draw, shared, and large standalone cbuffers.
/// Leaves room for the renderer's per-draw uniform within WebGPU's default 8 dynamic uniform
/// buffers per layout.
pub(super) const MAX_SPLIT_BINDINGS: usize = 6;

/// Packs a program's cbuffers (name, size, and whether they hold per-draw/per-material state, in
/// declaration order) into uniform bindings, each at most [`crate::UNIFORM_BINDING_BYTES`] long:
/// Unity binds every cbuffer as a uniform buffer of its own, which a device limits to that size
/// (URP's Forward+ cbuffers together take more, its tile buffer alone that much), and to a handful
/// per stage, which a program's cbuffers can outnumber. Large cbuffers
/// ([`STANDALONE_CBUFFER_BYTES`] or more) get their own aligned binding, and non-per-draw cbuffers
/// totaling at least [`SHARED_SPLIT_MIN_BYTES`] are separated from per-draw cbuffers into their own
/// binding(s) when the split stays within [`MAX_SPLIT_BINDINGS`], so both bound constant buffers
/// and pass-wide globals can be shared across draws without repacking or copying them per draw. A
/// cbuffer otherwise starts the next binding when it does not fit the current one's rest; every
/// binding after the first starts [`crate::UNIFORM_BINDING_ALIGN`]-aligned. A program whose
/// cbuffers fit one binding without large standalone blocks or large shared globals keeps the
/// layout of a single block: each cbuffer 16-byte aligned after the one before. A cbuffer over the
/// size is a binding of its own, which the renderer refuses by name on a device that does not take
/// it.
pub(super) fn binding_layout(blocks: Vec<(String, u32, bool)>) -> BlockLayout {
    fn pack_sequential(
        items: &[(String, u32)],
        bases: &mut Vec<(String, u32)>,
        spans: &mut Vec<u32>,
        binding_of: &mut Vec<usize>,
        bindings: &mut Vec<crate::UniformBinding>,
        size: &mut u32,
    ) {
        let first_binding = bindings.len();
        for (name, span) in items {
            let span = *span;
            let next = size.div_ceil(16) * 16;
            let has_current = bindings.len() > first_binding;
            let base = match bindings.last_mut() {
                Some(b)
                    if has_current && next + span - b.offset <= crate::UNIFORM_BINDING_BYTES =>
                {
                    next
                }
                _ => {
                    let base =
                        size.div_ceil(crate::UNIFORM_BINDING_ALIGN) * crate::UNIFORM_BINDING_ALIGN;
                    bindings.push(crate::UniformBinding {
                        offset: base,
                        size: 0,
                    });
                    base
                }
            };
            let binding = bindings.last_mut().unwrap();
            binding.size = (base + span - binding.offset).div_ceil(16) * 16;
            binding_of.push(bindings.len() - 1);
            bases.push((name.clone(), base));
            spans.push(span);
            *size = base + span;
        }
    }

    fn sequential_binding_count(items: &[(String, u32)]) -> usize {
        let mut count = 0usize;
        let mut binding_start = 0u32;
        let mut size = 0u32;
        for (_, span) in items {
            let next = size.div_ceil(16) * 16;
            let base = if count > 0 && next + *span - binding_start <= crate::UNIFORM_BINDING_BYTES
            {
                next
            } else {
                count += 1;
                let base =
                    size.div_ceil(crate::UNIFORM_BINDING_ALIGN) * crate::UNIFORM_BINDING_ALIGN;
                binding_start = base;
                base
            };
            size = base + *span;
        }
        count
    }

    let mut bases = Vec::with_capacity(blocks.len());
    let mut spans = Vec::with_capacity(blocks.len());
    let mut binding_of = Vec::with_capacity(blocks.len());
    let mut bindings: Vec<crate::UniformBinding> = Vec::new();
    let mut size = 0u32;

    let mut per_draw = Vec::new();
    let mut shared = Vec::new();
    let mut large = Vec::new();
    for (name, span, is_draw) in &blocks {
        if is_standalone_block(name, *span) {
            large.push((name.clone(), *span));
        } else if *is_draw {
            per_draw.push((name.clone(), *span));
        } else {
            shared.push((name.clone(), *span));
        }
    }

    let shared_total: u32 = shared.iter().map(|(_, s)| *s).sum();
    let per_draw_bins = sequential_binding_count(&per_draw);
    let shared_bins = sequential_binding_count(&shared);
    let split_per_draw = !per_draw.is_empty()
        && !shared.is_empty()
        && shared_total >= SHARED_SPLIT_MIN_BYTES
        && per_draw_bins + shared_bins + large.len() <= MAX_SPLIT_BINDINGS;

    let pack_large = |large: Vec<(String, u32)>,
                      bases: &mut Vec<(String, u32)>,
                      spans: &mut Vec<u32>,
                      binding_of: &mut Vec<usize>,
                      bindings: &mut Vec<crate::UniformBinding>,
                      size: &mut u32| {
        for (name, span) in large {
            let base = size.div_ceil(crate::UNIFORM_BINDING_ALIGN) * crate::UNIFORM_BINDING_ALIGN;
            bindings.push(crate::UniformBinding {
                offset: base,
                size: span.div_ceil(16) * 16,
            });
            binding_of.push(bindings.len() - 1);
            bases.push((name, base));
            spans.push(span);
            *size = base + span;
        }
    };

    if split_per_draw {
        pack_sequential(
            &per_draw,
            &mut bases,
            &mut spans,
            &mut binding_of,
            &mut bindings,
            &mut size,
        );
        pack_sequential(
            &shared,
            &mut bases,
            &mut spans,
            &mut binding_of,
            &mut bindings,
            &mut size,
        );
        pack_large(
            large,
            &mut bases,
            &mut spans,
            &mut binding_of,
            &mut bindings,
            &mut size,
        );
    } else {
        let small: Vec<(String, u32)> = blocks
            .iter()
            .filter(|(n, span, _)| !is_standalone_block(n, *span))
            .map(|(n, s, _)| (n.clone(), *s))
            .collect();
        let small_bins = sequential_binding_count(&small);
        if blocks.len() >= 2 && !large.is_empty() && small_bins + large.len() <= MAX_SPLIT_BINDINGS
        {
            pack_sequential(
                &small,
                &mut bases,
                &mut spans,
                &mut binding_of,
                &mut bindings,
                &mut size,
            );
            pack_large(
                large,
                &mut bases,
                &mut spans,
                &mut binding_of,
                &mut bindings,
                &mut size,
            );
        } else {
            let mut dots_vis = Vec::new();
            let mut rest = Vec::new();
            for (n, s, _) in &blocks {
                if crate::scopes::canonical_cbuffer_name(n)
                    == "UnityInstancingDOTS_InstanceVisibility"
                {
                    dots_vis.push((n.clone(), *s));
                } else {
                    rest.push((n.clone(), *s));
                }
            }
            let rest_bins = sequential_binding_count(&rest);
            if !dots_vis.is_empty()
                && !rest.is_empty()
                && rest_bins + dots_vis.len() <= MAX_SPLIT_BINDINGS
            {
                pack_sequential(
                    &rest,
                    &mut bases,
                    &mut spans,
                    &mut binding_of,
                    &mut bindings,
                    &mut size,
                );
                pack_large(
                    dots_vis,
                    &mut bases,
                    &mut spans,
                    &mut binding_of,
                    &mut bindings,
                    &mut size,
                );
            } else {
                let flat: Vec<(String, u32)> = blocks.into_iter().map(|(n, s, _)| (n, s)).collect();
                pack_sequential(
                    &flat,
                    &mut bases,
                    &mut spans,
                    &mut binding_of,
                    &mut bindings,
                    &mut size,
                );
            }
        }
    }

    BlockLayout {
        bases,
        spans,
        binding_of,
        bindings,
        size: size.div_ceil(16) * 16,
    }
}
