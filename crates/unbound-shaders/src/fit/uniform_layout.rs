use naga::{AddressSpace, Expression, Handle, Module, TypeInner};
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

/// Collects the names of uniform struct members actually read by any stage in `modules`.
///
/// Walks only functions reachable from entry points and expressions reachable from non-`Emit`
/// statements, avoiding cloning and compacting each module. Any uniform global referenced outside
/// a direct `AccessIndex` (such as a whole-block load, dynamic `Access`, or passing the block
/// pointer to a call) conservatively marks all of its struct's members as read.
pub(super) fn read_uniform_names(modules: &[&Module]) -> HashSet<String> {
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
