use naga::{
    Block, Expression, Handle, LocalVariable, Module, Range, Span, Statement, Type, TypeInner,
};
use std::collections::{HashMap, HashSet};

/// Spills `body`-produced statement results (`AtomicResult`, `CallResult`,
/// `WorkGroupUniformLoadResult`, `Subgroup*Result`, `RayQueryProceedResult`) and baked
/// loads (`Load`, `ImageLoad`, `ImageSample`) that are referenced inside a loop's `continuing`
/// block or `break_if` condition into function-local variables.
///
/// In Naga's WGSL / SPIR-V IR, `Statement::Loop` executes `body` before `continuing`, so a
/// `continuing` block may legally read a value produced in `body` (for example an
/// `atomicCompareExchangeWeak` result from an `InterlockedCompareExchange` CAS loop). Naga's
/// GLSL backend emits `continuing` *above* `body` inside `if (!loop_init) { <continuing> }`, so
/// values named in `body` have not yet been inserted into `writer.named_expressions` when
/// `continuing` is emitted — causing an `unreachable!()` panic in `naga::back::glsl::Writer`
/// (or referencing an undeclared GLSL variable).
///
/// Spilling boundary values to function-local variables right after they are produced in `body`,
/// reloading them at the start of `continuing`, and cloning affected `continuing`-emitted
/// expressions in topological arena order preserves exact WGSL/SPIR-V/MSL/GLSL semantics and
/// satisfies Naga's `operand < expr` expression-arena invariant.
pub(crate) fn spill_loop_continuing_results(module: &mut Module) {
    let predeclared: HashSet<Handle<Type>> = module
        .special_types
        .predeclared_types
        .values()
        .copied()
        .collect();

    let fn_handles: Vec<Handle<naga::Function>> = module.functions.iter().map(|(h, _)| h).collect();
    for fh in fn_handles {
        if function_needs_pass(&module.functions[fh]) {
            let mut func = module.functions[fh].clone();
            spill_in_function(
                &mut func,
                &mut module.types,
                &module.special_types,
                &module.global_variables,
                &module.constants,
                &module.overrides,
                &module.functions,
                &predeclared,
            );
            module.functions[fh] = func;
        }
    }
    for ep in &mut module.entry_points {
        if function_needs_pass(&ep.function) {
            spill_in_function(
                &mut ep.function,
                &mut module.types,
                &module.special_types,
                &module.global_variables,
                &module.constants,
                &module.overrides,
                &module.functions,
                &predeclared,
            );
        }
    }
}

/// Expressions that Naga's GLSL backend names in `writer.named_expressions` when emitted in a loop
/// `body` (or panics on if referenced before their producing statement is written).
fn is_body_anchor_expr(expr: &Expression) -> bool {
    matches!(
        expr,
        Expression::CallResult(_)
            | Expression::AtomicResult { .. }
            | Expression::WorkGroupUniformLoadResult { .. }
            | Expression::SubgroupBallotResult
            | Expression::SubgroupOperationResult { .. }
            | Expression::RayQueryProceedResult
            | Expression::Load { .. }
            | Expression::ImageLoad { .. }
            | Expression::ImageSample { .. }
    )
}

fn function_needs_pass(function: &naga::Function) -> bool {
    if !block_has_continuing_loop(&function.body) {
        return false;
    }
    function
        .expressions
        .iter()
        .any(|(_, e)| is_body_anchor_expr(e))
}

fn block_has_continuing_loop(block: &Block) -> bool {
    for stmt in block.iter() {
        match stmt {
            Statement::Loop {
                body,
                continuing,
                break_if,
            } => {
                if !continuing.is_empty() || break_if.is_some() {
                    return true;
                }
                if block_has_continuing_loop(body) {
                    return true;
                }
            }
            Statement::Block(b) => {
                if block_has_continuing_loop(b) {
                    return true;
                }
            }
            Statement::If { accept, reject, .. } => {
                if block_has_continuing_loop(accept) || block_has_continuing_loop(reject) {
                    return true;
                }
            }
            Statement::Switch { cases, .. } => {
                if cases.iter().any(|c| block_has_continuing_loop(&c.body)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn is_spillable_type(
    ty_handle: Option<Handle<Type>>,
    ty_inner: &TypeInner,
    predeclared: &HashSet<Handle<Type>>,
) -> bool {
    if let Some(th) = ty_handle
        && predeclared.contains(&th)
    {
        return false;
    }
    !matches!(
        ty_inner,
        TypeInner::Pointer { .. }
            | TypeInner::ValuePointer { .. }
            | TypeInner::Image { .. }
            | TypeInner::Sampler { .. }
            | TypeInner::BindingArray { .. }
            | TypeInner::Atomic(_)
            | TypeInner::AccelerationStructure { .. }
            | TypeInner::RayQuery { .. }
    )
}

#[allow(clippy::too_many_arguments)]
fn spill_in_function(
    function: &mut naga::Function,
    types: &mut naga::UniqueArena<Type>,
    special_types: &naga::SpecialTypes,
    global_variables: &naga::Arena<naga::GlobalVariable>,
    constants: &naga::Arena<naga::Constant>,
    overrides: &naga::Arena<naga::Override>,
    functions: &naga::Arena<naga::Function>,
    predeclared: &HashSet<Handle<Type>>,
) {
    let mut typifier = naga::front::Typifier::new();
    let ctx = naga::proc::ResolveContext {
        constants,
        overrides,
        types,
        special_types,
        global_vars: global_variables,
        local_vars: &function.local_variables,
        functions,
        arguments: &function.arguments,
    };
    if let Some((last, _)) = function.expressions.iter().next_back()
        && typifier.grow(last, &function.expressions, &ctx).is_err()
    {
        return;
    }

    let mut expr_types: HashMap<Handle<Expression>, (Option<Handle<Type>>, TypeInner)> =
        HashMap::with_capacity(function.expressions.len());
    for (h, _) in function.expressions.iter() {
        let res = &typifier[h];
        expr_types.insert(h, (res.handle(), res.inner_with(types).clone()));
    }

    let mut spill_counter = 0usize;
    let mut body = std::mem::take(&mut function.body);
    process_block(
        &mut body,
        function,
        types,
        &mut expr_types,
        predeclared,
        &mut spill_counter,
    );
    function.body = body;
}

fn process_block(
    block: &mut Block,
    function: &mut naga::Function,
    types: &mut naga::UniqueArena<Type>,
    expr_types: &mut HashMap<Handle<Expression>, (Option<Handle<Type>>, TypeInner)>,
    predeclared: &HashSet<Handle<Type>>,
    spill_counter: &mut usize,
) {
    for stmt in block.iter_mut() {
        match stmt {
            Statement::Block(b) => {
                process_block(b, function, types, expr_types, predeclared, spill_counter);
            }
            Statement::If { accept, reject, .. } => {
                process_block(
                    accept,
                    function,
                    types,
                    expr_types,
                    predeclared,
                    spill_counter,
                );
                process_block(
                    reject,
                    function,
                    types,
                    expr_types,
                    predeclared,
                    spill_counter,
                );
            }
            Statement::Switch { cases, .. } => {
                for case in cases.iter_mut() {
                    process_block(
                        &mut case.body,
                        function,
                        types,
                        expr_types,
                        predeclared,
                        spill_counter,
                    );
                }
            }
            Statement::Loop {
                body,
                continuing,
                break_if,
            } => {
                // Process inner loops first so nested loops are clean before enclosing ones.
                process_block(
                    body,
                    function,
                    types,
                    expr_types,
                    predeclared,
                    spill_counter,
                );
                process_block(
                    continuing,
                    function,
                    types,
                    expr_types,
                    predeclared,
                    spill_counter,
                );

                if continuing.is_empty() && break_if.is_none() {
                    continue;
                }
                spill_loop(
                    body,
                    continuing,
                    break_if,
                    function,
                    types,
                    expr_types,
                    predeclared,
                    spill_counter,
                );
            }
            _ => {}
        }
    }
}

/// Action to insert immediately after a `body` statement that produces/emits a spilled handle.
enum BodySpillAction {
    /// Store an already-emitted handle `value` directly into `local_ptr`.
    StoreDirect {
        local_ptr: Handle<Expression>,
        value: Handle<Expression>,
    },
    /// Extract field `index` of a predeclared struct handle `base` via newly-appended `extract_h`
    /// (emitting `extract_h`) and store `extract_h` into `local_ptr`.
    ExtractAndStore {
        local_ptr: Handle<Expression>,
        extract_h: Handle<Expression>,
    },
}

#[allow(clippy::too_many_arguments)]
fn spill_loop(
    body: &mut Block,
    continuing: &mut Block,
    break_if: &mut Option<Handle<Expression>>,
    function: &mut naga::Function,
    types: &mut naga::UniqueArena<Type>,
    expr_types: &mut HashMap<Handle<Expression>, (Option<Handle<Type>>, TypeInner)>,
    predeclared: &HashSet<Handle<Type>>,
    spill_counter: &mut usize,
) {
    let mut body_anchors = HashSet::new();
    let mut body_defined = HashSet::new();
    collect_defined_in_block(
        body,
        &function.expressions,
        &mut body_anchors,
        &mut body_defined,
    );
    if body_anchors.is_empty() {
        return;
    }

    let mut memo_dep: HashMap<Handle<Expression>, bool> = HashMap::new();

    let mut cont_emitted = HashSet::new();
    let mut cont_roots = Vec::new();
    collect_continuing_refs(continuing, &mut cont_emitted, &mut cont_roots);
    if let Some(cond) = *break_if {
        cont_roots.push(cond);
    }

    // Find boundary handles:
    // - `to_spill`: constructible value handles defined in `body` that depend on `body_anchors`.
    // - `predeclared_accesses`: `AccessIndex { base, index }` emitted in `continuing` whose `base`
    //   is an unspellable predeclared struct (e.g. `__atomic_compare_exchange_result`) defined in
    //   `body` -> we extract the constructible field in `body` right after `base` is produced!
    // - `ptrs_to_clone`: pointer handles defined in `body` that depend on `body_anchors` (in
    //   post-order so cloning into `continuing` preserves topological order).
    let mut to_spill: Vec<Handle<Expression>> = Vec::new();
    let mut to_spill_set: HashSet<Handle<Expression>> = HashSet::new();
    let mut predeclared_accesses: Vec<(Handle<Expression>, Handle<Expression>, u32)> = Vec::new();
    let mut predeclared_seen: HashSet<Handle<Expression>> = HashSet::new();
    let mut ptrs_to_clone: Vec<Handle<Expression>> = Vec::new();
    let mut ptrs_seen: HashSet<Handle<Expression>> = HashSet::new();
    let mut visited: HashSet<Handle<Expression>> = HashSet::new();

    for root in cont_roots {
        find_boundary_spills(
            root,
            &function.expressions,
            &body_anchors,
            &body_defined,
            expr_types,
            predeclared,
            &mut memo_dep,
            &mut visited,
            &mut to_spill,
            &mut to_spill_set,
            &mut predeclared_accesses,
            &mut predeclared_seen,
            &mut ptrs_to_clone,
            &mut ptrs_seen,
        );
    }

    if to_spill.is_empty() && predeclared_accesses.is_empty() {
        return;
    }

    let mut body_actions: HashMap<Handle<Expression>, Vec<BodySpillAction>> = HashMap::new();
    let mut replace_map: HashMap<Handle<Expression>, Handle<Expression>> = HashMap::new();
    let mut reload_handles: Vec<Handle<Expression>> = Vec::new();

    let alloc_spill_local =
        |function: &mut naga::Function,
         types: &mut naga::UniqueArena<Type>,
         ty_handle_opt: Option<Handle<Type>>,
         ty_inner: &TypeInner,
         expr_types: &mut HashMap<Handle<Expression>, (Option<Handle<Type>>, TypeInner)>,
         spill_counter: &mut usize|
         -> (Handle<Expression>, Handle<Expression>) {
            let ty = match ty_handle_opt {
                Some(th) => th,
                None => types.insert(
                    Type {
                        name: None,
                        inner: ty_inner.clone(),
                    },
                    Span::UNDEFINED,
                ),
            };
            let local_name = format!("_loop_carry_{}", *spill_counter);
            *spill_counter += 1;
            let local = function.local_variables.append(
                LocalVariable {
                    name: Some(local_name),
                    ty,
                    init: None,
                },
                Span::UNDEFINED,
            );
            let local_ptr = function
                .expressions
                .append(Expression::LocalVariable(local), Span::UNDEFINED);
            expr_types.insert(
                local_ptr,
                (
                    None,
                    TypeInner::Pointer {
                        base: ty,
                        space: naga::AddressSpace::Function,
                    },
                ),
            );
            let reload = function
                .expressions
                .append(Expression::Load { pointer: local_ptr }, Span::UNDEFINED);
            expr_types.insert(reload, (Some(ty), ty_inner.clone()));
            (local_ptr, reload)
        };

    // 1. Direct spills of constructible `body`-defined values.
    for &h in &to_spill {
        let Some((ty_handle_opt, ty_inner)) = expr_types.get(&h).cloned() else {
            continue;
        };
        let (local_ptr, reload) = alloc_spill_local(
            function,
            types,
            ty_handle_opt,
            &ty_inner,
            expr_types,
            spill_counter,
        );
        body_actions
            .entry(h)
            .or_default()
            .push(BodySpillAction::StoreDirect {
                local_ptr,
                value: h,
            });
        replace_map.insert(h, reload);
        reload_handles.push(reload);
    }

    // 2. Field-extraction spills for `AccessIndex { base, index }` in `continuing` reading an
    //    unspellable predeclared struct produced in `body`.
    // Deduplicate by `(base, index)` so repeated accesses share one spill local.
    let mut predeclared_field_reloads: HashMap<(Handle<Expression>, u32), Handle<Expression>> =
        HashMap::new();
    for (access_h, base, index) in predeclared_accesses {
        if let Some(&existing_reload) = predeclared_field_reloads.get(&(base, index)) {
            replace_map.insert(access_h, existing_reload);
            continue;
        }
        let Some((ty_handle_opt, ty_inner)) = expr_types.get(&access_h).cloned() else {
            continue;
        };
        if !is_spillable_type(ty_handle_opt, &ty_inner, predeclared) {
            continue;
        }
        let extract_h = function
            .expressions
            .append(Expression::AccessIndex { base, index }, Span::UNDEFINED);
        expr_types.insert(extract_h, (ty_handle_opt, ty_inner.clone()));
        let (local_ptr, reload) = alloc_spill_local(
            function,
            types,
            ty_handle_opt,
            &ty_inner,
            expr_types,
            spill_counter,
        );
        body_actions
            .entry(base)
            .or_default()
            .push(BodySpillAction::ExtractAndStore {
                local_ptr,
                extract_h,
            });
        predeclared_field_reloads.insert((base, index), reload);
        replace_map.insert(access_h, reload);
        reload_handles.push(reload);
    }

    if body_actions.is_empty() {
        return;
    }

    // 3. Clone pointer expressions bridging `body` -> `continuing` (already in post-order).
    let mut cloned_ptrs: Vec<Handle<Expression>> = Vec::new();
    for ptr_h in ptrs_to_clone {
        let mut expr = function.expressions[ptr_h].clone();
        remap_expr_handles(&mut expr, &replace_map);
        let new_h = function.expressions.append(expr, Span::UNDEFINED);
        if let Some(ty) = expr_types.get(&ptr_h).cloned() {
            expr_types.insert(new_h, ty);
        }
        replace_map.insert(ptr_h, new_h);
        cloned_ptrs.push(new_h);
    }

    // 4. Insert `Store` (and `Emit`+`Store` for extracted predeclared fields) in `body`.
    insert_stores_in_block(body, &body_actions);

    // 5. Clone any `continuing`-emitted expressions that transitively depend on `replace_map`
    //    into fresh handles appended AFTER `reload_handles` & `cloned_ptrs`, preserving Naga's
    //    strict `operand < expr` topological arena invariant, and update `Statement::Emit`
    //    ranges and statements inside `continuing` and `break_if`.
    let mut sorted_cont: Vec<Handle<Expression>> = cont_emitted.into_iter().collect();
    sorted_cont.sort_by_key(|h| h.index());
    let mut cloned_cont: HashMap<Handle<Expression>, Handle<Expression>> = HashMap::new();
    for eh in sorted_cont {
        if replace_map.contains_key(&eh) {
            // Already replaced (e.g. a `predeclared_accesses` handle mapped to its reload).
            continue;
        }
        let mut needs_clone = false;
        for_each_expr_child(&function.expressions[eh], |c| {
            if replace_map.contains_key(&c) {
                needs_clone = true;
            }
        });
        if needs_clone {
            let mut cloned = function.expressions[eh].clone();
            remap_expr_handles(&mut cloned, &replace_map);
            let new_h = function.expressions.append(cloned, Span::UNDEFINED);
            if let Some(ty) = expr_types.get(&eh).cloned() {
                expr_types.insert(new_h, ty);
            }
            replace_map.insert(eh, new_h);
            cloned_cont.insert(eh, new_h);
        }
    }

    // Rewrite `Statement::Emit` ranges and statement operand handles inside `continuing`.
    rewrite_continuing_block(continuing, &replace_map, &cloned_cont, &predeclared_seen);
    if let Some(cond) = break_if.as_mut()
        && let Some(&rep) = replace_map.get(cond)
    {
        *cond = rep;
    }

    // Prepend `Emit` for the reloaded values (and any cloned pointer expressions) at the start
    // of `continuing`.
    let mut prefix: Vec<(Statement, Span)> = Vec::new();
    for h in reload_handles.into_iter().chain(cloned_ptrs) {
        prefix.push((
            Statement::Emit(Range::new_from_bounds(h, h)),
            Span::UNDEFINED,
        ));
    }
    let old_cont = std::mem::take(continuing);
    for (stmt, span) in prefix {
        continuing.push(stmt, span);
    }
    for (stmt, span) in old_cont.span_into_iter() {
        continuing.push(stmt, span);
    }
}

fn collect_defined_in_block(
    block: &Block,
    exprs: &naga::Arena<Expression>,
    anchors: &mut HashSet<Handle<Expression>>,
    defined: &mut HashSet<Handle<Expression>>,
) {
    for stmt in block.iter() {
        match stmt {
            Statement::Emit(range) => {
                for h in range.clone() {
                    defined.insert(h);
                    if is_body_anchor_expr(&exprs[h]) {
                        anchors.insert(h);
                    }
                }
            }
            Statement::Call {
                result: Some(r), ..
            }
            | Statement::Atomic {
                result: Some(r), ..
            }
            | Statement::WorkGroupUniformLoad { result: r, .. }
            | Statement::SubgroupBallot { result: r, .. }
            | Statement::SubgroupCollectiveOperation { result: r, .. }
            | Statement::SubgroupGather { result: r, .. } => {
                anchors.insert(*r);
                defined.insert(*r);
            }
            Statement::RayQuery {
                fun: naga::RayQueryFunction::Proceed { result: r },
                ..
            } => {
                anchors.insert(*r);
                defined.insert(*r);
            }
            Statement::Block(b) => collect_defined_in_block(b, exprs, anchors, defined),
            Statement::If { accept, reject, .. } => {
                collect_defined_in_block(accept, exprs, anchors, defined);
                collect_defined_in_block(reject, exprs, anchors, defined);
            }
            Statement::Switch { cases, .. } => {
                for c in cases {
                    collect_defined_in_block(&c.body, exprs, anchors, defined);
                }
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                collect_defined_in_block(body, exprs, anchors, defined);
                collect_defined_in_block(continuing, exprs, anchors, defined);
            }
            _ => {}
        }
    }
}

fn collect_continuing_refs(
    block: &Block,
    emitted: &mut HashSet<Handle<Expression>>,
    roots: &mut Vec<Handle<Expression>>,
) {
    for stmt in block.iter() {
        match stmt {
            Statement::Emit(range) => {
                for h in range.clone() {
                    emitted.insert(h);
                    roots.push(h);
                }
            }
            Statement::Block(b) => collect_continuing_refs(b, emitted, roots),
            Statement::If {
                condition,
                accept,
                reject,
            } => {
                roots.push(*condition);
                collect_continuing_refs(accept, emitted, roots);
                collect_continuing_refs(reject, emitted, roots);
            }
            Statement::Switch { selector, cases } => {
                roots.push(*selector);
                for c in cases {
                    collect_continuing_refs(&c.body, emitted, roots);
                }
            }
            Statement::Loop {
                body,
                continuing,
                break_if,
            } => {
                collect_continuing_refs(body, emitted, roots);
                collect_continuing_refs(continuing, emitted, roots);
                if let Some(cond) = *break_if {
                    roots.push(cond);
                }
            }
            Statement::Store { pointer, value } => {
                roots.push(*pointer);
                roots.push(*value);
            }
            Statement::Return { value: Some(v) } => roots.push(*v),
            Statement::ImageStore {
                image,
                coordinate,
                array_index,
                value,
            } => {
                roots.push(*image);
                roots.push(*coordinate);
                if let Some(ai) = *array_index {
                    roots.push(ai);
                }
                roots.push(*value);
            }
            Statement::ImageAtomic {
                image,
                coordinate,
                array_index,
                value,
                ..
            } => {
                roots.push(*image);
                roots.push(*coordinate);
                if let Some(ai) = *array_index {
                    roots.push(ai);
                }
                roots.push(*value);
            }
            Statement::Atomic {
                pointer,
                fun,
                value,
                ..
            } => {
                roots.push(*pointer);
                if let naga::AtomicFunction::Exchange { compare: Some(c) } = *fun {
                    roots.push(c);
                }
                roots.push(*value);
            }
            Statement::WorkGroupUniformLoad { pointer, .. } => roots.push(*pointer),
            Statement::Call { arguments, .. } => roots.extend(arguments.iter().copied()),
            Statement::SubgroupBallot {
                predicate: Some(p), ..
            } => roots.push(*p),
            Statement::SubgroupCollectiveOperation { argument, .. } => roots.push(*argument),
            Statement::SubgroupGather { mode, argument, .. } => {
                roots.push(*argument);
                match *mode {
                    naga::GatherMode::Broadcast(i)
                    | naga::GatherMode::Shuffle(i)
                    | naga::GatherMode::ShuffleDown(i)
                    | naga::GatherMode::ShuffleUp(i)
                    | naga::GatherMode::ShuffleXor(i)
                    | naga::GatherMode::QuadBroadcast(i) => roots.push(i),
                    _ => {}
                }
            }
            Statement::RayQuery { query, fun } => {
                roots.push(*query);
                if let naga::RayQueryFunction::Initialize {
                    acceleration_structure,
                    descriptor,
                } = *fun
                {
                    roots.push(acceleration_structure);
                    roots.push(descriptor);
                }
            }
            _ => {}
        }
    }
}

fn depends_on_body_anchor(
    h: Handle<Expression>,
    exprs: &naga::Arena<Expression>,
    body_anchors: &HashSet<Handle<Expression>>,
    memo: &mut HashMap<Handle<Expression>, bool>,
) -> bool {
    if let Some(&cached) = memo.get(&h) {
        return cached;
    }
    if body_anchors.contains(&h) {
        memo.insert(h, true);
        return true;
    }
    let mut dep = false;
    for_each_expr_child(&exprs[h], |child| {
        if !dep && depends_on_body_anchor(child, exprs, body_anchors, memo) {
            dep = true;
        }
    });
    memo.insert(h, dep);
    dep
}

#[allow(clippy::too_many_arguments)]
fn find_boundary_spills(
    h: Handle<Expression>,
    exprs: &naga::Arena<Expression>,
    body_anchors: &HashSet<Handle<Expression>>,
    body_defined: &HashSet<Handle<Expression>>,
    expr_types: &HashMap<Handle<Expression>, (Option<Handle<Type>>, TypeInner)>,
    predeclared: &HashSet<Handle<Type>>,
    memo_dep: &mut HashMap<Handle<Expression>, bool>,
    visited: &mut HashSet<Handle<Expression>>,
    to_spill: &mut Vec<Handle<Expression>>,
    to_spill_set: &mut HashSet<Handle<Expression>>,
    predeclared_accesses: &mut Vec<(Handle<Expression>, Handle<Expression>, u32)>,
    predeclared_seen: &mut HashSet<Handle<Expression>>,
    ptrs_to_clone: &mut Vec<Handle<Expression>>,
    ptrs_seen: &mut HashSet<Handle<Expression>>,
) {
    if !visited.insert(h) {
        return;
    }
    if !depends_on_body_anchor(h, exprs, body_anchors, memo_dep) {
        return;
    }

    // Special case: `AccessIndex { base, index }` in `continuing` directly reading a field of a
    // predeclared struct (e.g. `__atomic_compare_exchange_result`) produced in `body`. Extract
    // and spill that constructible field right after `base` in `body` so we never declare a local
    // of an unspellable predeclared WGSL struct type.
    if !body_defined.contains(&h)
        && let Expression::AccessIndex { base, index } = exprs[h]
        && body_defined.contains(&base)
        && let Some((Some(base_ty), _)) = expr_types.get(&base)
        && predeclared.contains(base_ty)
    {
        if predeclared_seen.insert(h) {
            predeclared_accesses.push((h, base, index));
        }
        return;
    }

    if body_defined.contains(&h) {
        let spillable = expr_types
            .get(&h)
            .is_some_and(|(th, inner)| is_spillable_type(*th, inner, predeclared));
        if spillable {
            if to_spill_set.insert(h) {
                to_spill.push(h);
            }
            return;
        }
        let is_ptr = expr_types.get(&h).is_some_and(|(_, inner)| {
            matches!(
                inner,
                TypeInner::Pointer { .. } | TypeInner::ValuePointer { .. }
            )
        });
        for_each_expr_child(&exprs[h], |child| {
            find_boundary_spills(
                child,
                exprs,
                body_anchors,
                body_defined,
                expr_types,
                predeclared,
                memo_dep,
                visited,
                to_spill,
                to_spill_set,
                predeclared_accesses,
                predeclared_seen,
                ptrs_to_clone,
                ptrs_seen,
            );
        });
        if is_ptr && ptrs_seen.insert(h) {
            ptrs_to_clone.push(h);
        }
        return;
    }

    for_each_expr_child(&exprs[h], |child| {
        find_boundary_spills(
            child,
            exprs,
            body_anchors,
            body_defined,
            expr_types,
            predeclared,
            memo_dep,
            visited,
            to_spill,
            to_spill_set,
            predeclared_accesses,
            predeclared_seen,
            ptrs_to_clone,
            ptrs_seen,
        );
    });
}

fn insert_stores_in_block(
    block: &mut Block,
    actions: &HashMap<Handle<Expression>, Vec<BodySpillAction>>,
) {
    let old = std::mem::take(block);
    for (mut stmt, span) in old.span_into_iter() {
        let mut produced: Vec<Handle<Expression>> = Vec::new();
        match &mut stmt {
            Statement::Emit(range) => {
                for h in range.clone() {
                    if actions.contains_key(&h) {
                        produced.push(h);
                    }
                }
            }
            Statement::Call {
                result: Some(r), ..
            }
            | Statement::Atomic {
                result: Some(r), ..
            }
            | Statement::WorkGroupUniformLoad { result: r, .. }
            | Statement::SubgroupBallot { result: r, .. }
            | Statement::SubgroupCollectiveOperation { result: r, .. }
            | Statement::SubgroupGather { result: r, .. } => {
                if actions.contains_key(r) {
                    produced.push(*r);
                }
            }
            Statement::RayQuery {
                fun: naga::RayQueryFunction::Proceed { result: r },
                ..
            } => {
                if actions.contains_key(r) {
                    produced.push(*r);
                }
            }
            Statement::Block(b) => insert_stores_in_block(b, actions),
            Statement::If { accept, reject, .. } => {
                insert_stores_in_block(accept, actions);
                insert_stores_in_block(reject, actions);
            }
            Statement::Switch { cases, .. } => {
                for c in cases.iter_mut() {
                    insert_stores_in_block(&mut c.body, actions);
                }
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                insert_stores_in_block(body, actions);
                insert_stores_in_block(continuing, actions);
            }
            _ => {}
        }
        block.push(stmt, span);
        for h in produced {
            if let Some(list) = actions.get(&h) {
                for action in list {
                    match *action {
                        BodySpillAction::StoreDirect { local_ptr, value } => {
                            block.push(
                                Statement::Store {
                                    pointer: local_ptr,
                                    value,
                                },
                                Span::UNDEFINED,
                            );
                        }
                        BodySpillAction::ExtractAndStore {
                            local_ptr,
                            extract_h,
                        } => {
                            block.push(
                                Statement::Emit(Range::new_from_bounds(extract_h, extract_h)),
                                Span::UNDEFINED,
                            );
                            block.push(
                                Statement::Store {
                                    pointer: local_ptr,
                                    value: extract_h,
                                },
                                Span::UNDEFINED,
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Rewrites `Statement::Emit` ranges and statement expression operands inside `continuing` so
/// replaced/cloned handles are emitted in place of their originals while untouched handles keep
/// their original `Emit`s.
fn rewrite_continuing_block(
    block: &mut Block,
    replace_map: &HashMap<Handle<Expression>, Handle<Expression>>,
    cloned_cont: &HashMap<Handle<Expression>, Handle<Expression>>,
    replaced_predeclared: &HashSet<Handle<Expression>>,
) {
    let sub = |h: &mut Handle<Expression>| {
        if let Some(&rep) = replace_map.get(h) {
            *h = rep;
        }
    };
    let old = std::mem::take(block);
    for (mut stmt, span) in old.span_into_iter() {
        match &mut stmt {
            Statement::Emit(range) => {
                let any_changed = range
                    .clone()
                    .any(|h| cloned_cont.contains_key(&h) || replaced_predeclared.contains(&h));
                if !any_changed {
                    block.push(stmt, span);
                    continue;
                }
                // Split `range` into contiguous runs of kept vs cloned handles (dropping
                // `replaced_predeclared` handles, which are already reloaded at loop-continuing
                // entry).
                let mut cur_run: Option<(Handle<Expression>, Handle<Expression>)> = None;
                let flush = |run: &mut Option<(Handle<Expression>, Handle<Expression>)>,
                             out: &mut Block| {
                    if let Some((first, last)) = run.take() {
                        out.push(Statement::Emit(Range::new_from_bounds(first, last)), span);
                    }
                };
                for h in range.clone() {
                    if replaced_predeclared.contains(&h) {
                        flush(&mut cur_run, block);
                        continue;
                    }
                    let emit_h = cloned_cont.get(&h).copied().unwrap_or(h);
                    match cur_run {
                        Some((_, ref mut last)) if emit_h.index() == last.index() + 1 => {
                            *last = emit_h;
                        }
                        _ => {
                            flush(&mut cur_run, block);
                            cur_run = Some((emit_h, emit_h));
                        }
                    }
                }
                flush(&mut cur_run, block);
                continue;
            }
            Statement::Block(b) => {
                rewrite_continuing_block(b, replace_map, cloned_cont, replaced_predeclared);
            }
            Statement::If {
                condition,
                accept,
                reject,
            } => {
                sub(condition);
                rewrite_continuing_block(accept, replace_map, cloned_cont, replaced_predeclared);
                rewrite_continuing_block(reject, replace_map, cloned_cont, replaced_predeclared);
            }
            Statement::Switch { selector, cases } => {
                sub(selector);
                for c in cases.iter_mut() {
                    rewrite_continuing_block(
                        &mut c.body,
                        replace_map,
                        cloned_cont,
                        replaced_predeclared,
                    );
                }
            }
            Statement::Loop {
                body,
                continuing,
                break_if,
            } => {
                rewrite_continuing_block(body, replace_map, cloned_cont, replaced_predeclared);
                rewrite_continuing_block(
                    continuing,
                    replace_map,
                    cloned_cont,
                    replaced_predeclared,
                );
                if let Some(cond) = break_if.as_mut() {
                    sub(cond);
                }
            }
            Statement::Store { pointer, value } => {
                sub(pointer);
                sub(value);
            }
            Statement::Return { value: Some(v) } => sub(v),
            Statement::ImageStore {
                image,
                coordinate,
                array_index,
                value,
            } => {
                sub(image);
                sub(coordinate);
                if let Some(ai) = array_index.as_mut() {
                    sub(ai);
                }
                sub(value);
            }
            Statement::ImageAtomic {
                image,
                coordinate,
                array_index,
                value,
                ..
            } => {
                sub(image);
                sub(coordinate);
                if let Some(ai) = array_index.as_mut() {
                    sub(ai);
                }
                sub(value);
            }
            Statement::Atomic {
                pointer,
                fun,
                value,
                ..
            } => {
                sub(pointer);
                if let naga::AtomicFunction::Exchange { compare: Some(c) } = fun {
                    sub(c);
                }
                sub(value);
            }
            Statement::WorkGroupUniformLoad { pointer, .. } => sub(pointer),
            Statement::Call { arguments, .. } => {
                for arg in arguments.iter_mut() {
                    sub(arg);
                }
            }
            Statement::SubgroupBallot {
                predicate: Some(p), ..
            } => sub(p),
            Statement::SubgroupCollectiveOperation { argument, .. } => sub(argument),
            Statement::SubgroupGather { mode, argument, .. } => {
                sub(argument);
                match mode {
                    naga::GatherMode::Broadcast(i)
                    | naga::GatherMode::Shuffle(i)
                    | naga::GatherMode::ShuffleDown(i)
                    | naga::GatherMode::ShuffleUp(i)
                    | naga::GatherMode::ShuffleXor(i)
                    | naga::GatherMode::QuadBroadcast(i) => sub(i),
                    _ => {}
                }
            }
            Statement::RayQuery { query, fun } => {
                sub(query);
                if let naga::RayQueryFunction::Initialize {
                    acceleration_structure,
                    descriptor,
                } = fun
                {
                    sub(acceleration_structure);
                    sub(descriptor);
                }
            }
            _ => {}
        }
        block.push(stmt, span);
    }
}

fn for_each_expr_child(expr: &Expression, mut f: impl FnMut(Handle<Expression>)) {
    match expr {
        Expression::Access { base, index } => {
            f(*base);
            f(*index);
        }
        Expression::AccessIndex { base, .. }
        | Expression::Splat { value: base, .. }
        | Expression::Swizzle { vector: base, .. }
        | Expression::Load { pointer: base }
        | Expression::Unary { expr: base, .. }
        | Expression::As { expr: base, .. }
        | Expression::Derivative { expr: base, .. }
        | Expression::ArrayLength(base) => f(*base),
        Expression::Compose { components, .. } => {
            for &c in components {
                f(c);
            }
        }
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
        Expression::Relational { argument, .. } => f(*argument),
        Expression::Math {
            arg,
            arg1,
            arg2,
            arg3,
            ..
        } => {
            f(*arg);
            if let Some(a) = *arg1 {
                f(a);
            }
            if let Some(a) = *arg2 {
                f(a);
            }
            if let Some(a) = *arg3 {
                f(a);
            }
        }
        Expression::ImageSample {
            image,
            sampler,
            coordinate,
            array_index,
            offset,
            level,
            depth_ref,
            ..
        } => {
            f(*image);
            f(*sampler);
            f(*coordinate);
            if let Some(a) = *array_index {
                f(a);
            }
            if let Some(a) = *offset {
                f(a);
            }
            match *level {
                naga::SampleLevel::Exact(a) | naga::SampleLevel::Bias(a) => f(a),
                naga::SampleLevel::Gradient { x, y } => {
                    f(x);
                    f(y);
                }
                _ => {}
            }
            if let Some(a) = *depth_ref {
                f(a);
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
            if let Some(a) = *array_index {
                f(a);
            }
            if let Some(a) = *sample {
                f(a);
            }
            if let Some(a) = *level {
                f(a);
            }
        }
        Expression::ImageQuery { image, query } => {
            f(*image);
            if let naga::ImageQuery::Size { level: Some(l) } = *query {
                f(l);
            }
        }
        Expression::RayQueryGetIntersection { query, .. }
        | Expression::RayQueryVertexPositions { query, .. } => f(*query),
        _ => {}
    }
}

fn remap_expr_handles(
    expr: &mut Expression,
    map: &HashMap<Handle<Expression>, Handle<Expression>>,
) {
    let sub = |h: &mut Handle<Expression>| {
        if let Some(&rep) = map.get(h) {
            *h = rep;
        }
    };
    match expr {
        Expression::Access { base, index } => {
            sub(base);
            sub(index);
        }
        Expression::AccessIndex { base, .. }
        | Expression::Splat { value: base, .. }
        | Expression::Swizzle { vector: base, .. }
        | Expression::Load { pointer: base }
        | Expression::Unary { expr: base, .. }
        | Expression::As { expr: base, .. }
        | Expression::Derivative { expr: base, .. }
        | Expression::ArrayLength(base) => sub(base),
        Expression::Compose { components, .. } => {
            for c in components.iter_mut() {
                sub(c);
            }
        }
        Expression::Binary { left, right, .. } => {
            sub(left);
            sub(right);
        }
        Expression::Select {
            condition,
            accept,
            reject,
        } => {
            sub(condition);
            sub(accept);
            sub(reject);
        }
        Expression::Relational { argument, .. } => sub(argument),
        Expression::Math {
            arg,
            arg1,
            arg2,
            arg3,
            ..
        } => {
            sub(arg);
            if let Some(a) = arg1.as_mut() {
                sub(a);
            }
            if let Some(a) = arg2.as_mut() {
                sub(a);
            }
            if let Some(a) = arg3.as_mut() {
                sub(a);
            }
        }
        Expression::ImageSample {
            image,
            sampler,
            coordinate,
            array_index,
            offset,
            level,
            depth_ref,
            ..
        } => {
            sub(image);
            sub(sampler);
            sub(coordinate);
            if let Some(a) = array_index.as_mut() {
                sub(a);
            }
            if let Some(a) = offset.as_mut() {
                sub(a);
            }
            match level {
                naga::SampleLevel::Exact(a) | naga::SampleLevel::Bias(a) => sub(a),
                naga::SampleLevel::Gradient { x, y } => {
                    sub(x);
                    sub(y);
                }
                _ => {}
            }
            if let Some(a) = depth_ref.as_mut() {
                sub(a);
            }
        }
        Expression::ImageLoad {
            image,
            coordinate,
            array_index,
            sample,
            level,
        } => {
            sub(image);
            sub(coordinate);
            if let Some(a) = array_index.as_mut() {
                sub(a);
            }
            if let Some(a) = sample.as_mut() {
                sub(a);
            }
            if let Some(a) = level.as_mut() {
                sub(a);
            }
        }
        Expression::ImageQuery { image, query } => {
            sub(image);
            if let naga::ImageQuery::Size { level: Some(l) } = query {
                sub(l);
            }
        }
        Expression::RayQueryGetIntersection { query, .. }
        | Expression::RayQueryVertexPositions { query, .. } => sub(query),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip_wgsl_and_gles310(wgsl_in: &str, entry: &str) -> (String, String) {
        let mut module = naga::front::wgsl::parse_str(wgsl_in)
            .unwrap_or_else(|e| panic!("input wgsl parse failed: {}", e.emit_to_string(wgsl_in)));
        spill_loop_continuing_results(&mut module);
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("naga validate after spill failed: {}", e.emit_to_string("")));

        let wgsl_out =
            naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
                .expect("wgsl write failed");

        // Re-parse emitted WGSL to ensure zero unspellable predeclared types or syntax errors.
        let reparsed = naga::front::wgsl::parse_str(&wgsl_out).unwrap_or_else(|e| {
            panic!(
                "re-parsing emitted wgsl failed: {}\nWGSL:\n{wgsl_out}",
                e.emit_to_string(&wgsl_out)
            )
        });
        let reparsed_info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&reparsed)
        .unwrap_or_else(|e| panic!("re-parsed wgsl invalid: {}", e.emit_to_string(&wgsl_out)));

        let options = naga::back::glsl::Options {
            version: naga::back::glsl::Version::Embedded {
                version: 310,
                is_webgl: false,
            },
            writer_flags: naga::back::glsl::WriterFlags::empty(),
            ..Default::default()
        };
        let pipeline_options = naga::back::glsl::PipelineOptions {
            shader_stage: naga::ShaderStage::Compute,
            entry_point: entry.to_string(),
            multiview: None,
        };
        let policies = naga::proc::BoundsCheckPolicies {
            index: naga::proc::BoundsCheckPolicy::Unchecked,
            buffer: naga::proc::BoundsCheckPolicy::Unchecked,
            image_load: naga::proc::BoundsCheckPolicy::Unchecked,
            binding_array: naga::proc::BoundsCheckPolicy::Unchecked,
        };
        let mut glsl = String::new();
        let mut writer = naga::back::glsl::Writer::new(
            &mut glsl,
            &reparsed,
            &reparsed_info,
            &options,
            &pipeline_options,
            policies,
        )
        .expect("glsl writer new failed");
        writer.write().expect("glsl write failed");
        (wgsl_out, glsl)
    }

    #[test]
    fn continuing_emitted_expr_and_direct_predeclared_atomic_result_validate_and_emit_gles() {
        // Exercises BOTH:
        // - Direct `AtomicResult { comparison: true }` (`res`) accessed in `continuing` (must NOT
        //   declare a `var` of unspellable `__atomic_compare_exchange_result`),
        // - Arithmetic / bitcast expressions emitted inside `continuing` referencing `res.old_value`
        //   (must preserve topological arena order `operand < expr`),
        // - `break if` referencing `res.exchanged`,
        // - `modf` in the same function (requires `module.special_types` during typification).
        let wgsl = r#"
@group(0) @binding(0) var<storage, read_write> buf: array<atomic<u32>>;
@group(0) @binding(1) var<storage, read_write> out_val: array<f32>;

@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let m = modf(f32(id.x) + 0.5);
    var expected: u32 = 0u;
    var desired: u32 = bitcast<u32>(m.fract);
    loop {
        let res = atomicCompareExchangeWeak(&buf[id.x], expected, desired);
        continuing {
            expected = res.old_value;
            let next_f = bitcast<f32>(res.old_value) + m.fract;
            desired = bitcast<u32>(next_f);
            break if res.exchanged;
        }
    }
    out_val[id.x] = bitcast<f32>(expected);
}
"#;
        let (wgsl_out, glsl) = roundtrip_wgsl_and_gles310(wgsl, "main");
        assert!(wgsl_out.contains("_loop_carry_"), "{wgsl_out}");
        assert!(
            !wgsl_out.contains("__atomic_compare_exchange_result"),
            "must not spell predeclared atomic result type in WGSL:\n{wgsl_out}"
        );
        assert!(glsl.contains("atomicCompSwap"), "{glsl}");
    }

    #[test]
    fn nested_loops_and_if_continue_with_call_result_validate_and_emit_gles() {
        let wgsl = r#"
@group(0) @binding(0) var<storage, read_write> data: array<u32>;

fn step_fn(x: u32) -> u32 {
    return x + 1u;
}

@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    var acc: u32 = 0u;
    var outer: u32 = 0u;
    loop {
        let o_step = step_fn(outer);
        var inner: u32 = 0u;
        loop {
            let i_step = step_fn(inner);
            if (i_step == 2u) {
                continue;
            }
            acc = acc + i_step;
            continuing {
                inner = i_step + 1u;
                break if inner >= 4u;
            }
        }
        continuing {
            outer = o_step;
            break if outer >= 2u;
        }
    }
    data[id.x] = acc;
}
"#;
        let (wgsl_out, glsl) = roundtrip_wgsl_and_gles310(wgsl, "main");
        assert!(wgsl_out.contains("_loop_carry_"), "{wgsl_out}");
        assert!(glsl.contains("#version 310 es"), "{glsl}");
    }

    #[test]
    fn pointer_bridging_body_to_continuing_clones_cleanly() {
        let wgsl = r#"
@group(0) @binding(0) var<storage, read_write> arr: array<u32>;

fn next_idx(x: u32) -> u32 {
    return x + 1u;
}

@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    var i: u32 = 0u;
    loop {
        let idx = next_idx(i);
        let p = &arr[idx];
        *p = *p + 1u;
        continuing {
            *p = *p + 2u;
            i = idx;
            break if i >= 3u;
        }
    }
}
"#;
        let (wgsl_out, glsl) = roundtrip_wgsl_and_gles310(wgsl, "main");
        assert!(wgsl_out.contains("_loop_carry_"), "{wgsl_out}");
        assert!(glsl.contains("#version 310 es"), "{glsl}");
    }
}
