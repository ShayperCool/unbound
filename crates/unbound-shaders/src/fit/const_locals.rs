use naga::{Expression, Handle, Literal, Module, Statement, Type, TypeInner};
use std::collections::{HashMap, HashSet};

fn literal_bits_eq(a: Literal, b: Literal) -> bool {
    match (a, b) {
        (Literal::F64(x), Literal::F64(y)) => x.to_bits() == y.to_bits(),
        (Literal::F32(x), Literal::F32(y)) => x.to_bits() == y.to_bits(),
        (Literal::F16(x), Literal::F16(y)) => x.to_bits() == y.to_bits(),
        (Literal::U32(x), Literal::U32(y)) => x == y,
        (Literal::I32(x), Literal::I32(y)) => x == y,
        (Literal::U64(x), Literal::U64(y)) => x == y,
        (Literal::I64(x), Literal::I64(y)) => x == y,
        (Literal::Bool(x), Literal::Bool(y)) => x == y,
        (Literal::AbstractInt(x), Literal::AbstractInt(y)) => x == y,
        (Literal::AbstractFloat(x), Literal::AbstractFloat(y)) => x.to_bits() == y.to_bits(),
        _ => false,
    }
}

fn const_expr_eq(
    constants: &naga::Arena<naga::Constant>,
    global_expressions: &naga::Arena<Expression>,
    a: Handle<Expression>,
    b: Handle<Expression>,
) -> bool {
    if a == b {
        return true;
    }
    match (&global_expressions[a], &global_expressions[b]) {
        (Expression::Literal(la), Expression::Literal(lb)) => literal_bits_eq(*la, *lb),
        (Expression::ZeroValue(ta), Expression::ZeroValue(tb)) => ta == tb,
        (Expression::Constant(ca), Expression::Constant(cb)) => {
            same_constant(constants, global_expressions, *ca, *cb)
        }
        (
            Expression::Splat {
                size: sa,
                value: va,
            },
            Expression::Splat {
                size: sb,
                value: vb,
            },
        ) => sa == sb && const_expr_eq(constants, global_expressions, *va, *vb),
        (
            Expression::Compose {
                ty: ta,
                components: ca,
            },
            Expression::Compose {
                ty: tb,
                components: cb,
            },
        ) => {
            ta == tb
                && ca.len() == cb.len()
                && ca
                    .iter()
                    .zip(cb)
                    .all(|(&x, &y)| const_expr_eq(constants, global_expressions, x, y))
        }
        _ => false,
    }
}

fn same_constant(
    constants: &naga::Arena<naga::Constant>,
    global_expressions: &naga::Arena<Expression>,
    a: Handle<naga::Constant>,
    b: Handle<naga::Constant>,
) -> bool {
    a == b
        || (constants[a].ty == constants[b].ty
            && const_expr_eq(
                constants,
                global_expressions,
                constants[a].init,
                constants[b].init,
            ))
}

/// Promotes read-only constant-array local variables into deduplicated named module constants.
///
/// Unoptimized HLSL-to-SPIR-V emits a separate function-scope `OpVariable` and `OpStore` of the
/// entire `OpConstantComposite` for every inlined lookup of a `static const` array (for example
/// URP's `DebugMipmapStreaming.hlsl` 30x32 legend table in `FinalPost (DEBUG_DISPLAY)` or unrolled
/// multi-tap post-processing kernels). Leaving those copies as local `var`s causes Metal's MSL
/// backend to allocate dozens of multi-kilobyte `thread` stack arrays and inflates GLSL ES with
/// repeated full-array initializers. Named module `const` arrays lower to read-only constants with
/// zero stack footprint and a single initializer.
pub(crate) fn promote_readonly_const_locals(module: &mut Module) {
    let mut const_by_key: HashMap<(Handle<Type>, Handle<Expression>), Handle<naga::Constant>> =
        HashMap::new();
    let mut named_by_ty: HashMap<Handle<Type>, Vec<Handle<naga::Constant>>> = HashMap::new();
    let mut existing_names: HashSet<String> = HashSet::new();
    for (handle, constant) in module.constants.iter() {
        if let Some(name) = &constant.name {
            existing_names.insert(name.clone());
            const_by_key
                .entry((constant.ty, constant.init))
                .or_insert(handle);
            named_by_ty.entry(constant.ty).or_default().push(handle);
        }
    }
    let mut next_const_id: usize = 0;

    let mut promote_fn = |function: &mut naga::Function,
                          types: &naga::UniqueArena<Type>,
                          constants: &mut naga::Arena<naga::Constant>,
                          global_expressions: &naga::Arena<Expression>| {
        // Step 1: Identify candidate constant-sized array local variables.
        let mut eligible: HashSet<Handle<naga::LocalVariable>> = HashSet::new();
        for (lv_handle, lv) in function.local_variables.iter() {
            if matches!(
                types[lv.ty].inner,
                TypeInner::Array {
                    size: naga::ArraySize::Constant(_),
                    ..
                }
            ) {
                eligible.insert(lv_handle);
            }
        }
        if eligible.is_empty() {
            return;
        }

        // Step 2: Trace pointer roots through Access/AccessIndex chains and disqualify any local
        // whose pointer escapes into anything other than Access/AccessIndex/Load.
        let expr_len = function.expressions.len();
        let mut ptr_root: Vec<Option<Handle<naga::LocalVariable>>> = vec![None; expr_len];
        for (handle, expr) in function.expressions.iter() {
            let root = match *expr {
                Expression::LocalVariable(lv) if eligible.contains(&lv) => Some(lv),
                Expression::Access { base, .. } | Expression::AccessIndex { base, .. } => {
                    ptr_root[base.index()]
                }
                _ => None,
            };
            ptr_root[handle.index()] = root;
        }

        let mut disqualified: HashSet<Handle<naga::LocalVariable>> = HashSet::new();
        let mut check_non_ptr_operand = |h: Handle<Expression>| {
            if let Some(lv) = ptr_root[h.index()] {
                disqualified.insert(lv);
            }
        };
        for (_, expr) in function.expressions.iter() {
            match *expr {
                Expression::LocalVariable(_) => {}
                Expression::Access { base: _, index } => check_non_ptr_operand(index),
                Expression::AccessIndex { .. } => {}
                Expression::Load { .. } => {}
                Expression::Compose { ref components, .. } => {
                    for &c in components {
                        check_non_ptr_operand(c);
                    }
                }
                Expression::Splat { value, .. } => check_non_ptr_operand(value),
                Expression::Swizzle { vector, .. } => check_non_ptr_operand(vector),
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
                    check_non_ptr_operand(image);
                    check_non_ptr_operand(sampler);
                    check_non_ptr_operand(coordinate);
                    if let Some(a) = array_index {
                        check_non_ptr_operand(a);
                    }
                    if let Some(o) = offset {
                        check_non_ptr_operand(o);
                    }
                    match level {
                        naga::SampleLevel::Exact(e) | naga::SampleLevel::Bias(e) => {
                            check_non_ptr_operand(e);
                        }
                        naga::SampleLevel::Gradient { x, y } => {
                            check_non_ptr_operand(x);
                            check_non_ptr_operand(y);
                        }
                        naga::SampleLevel::Auto | naga::SampleLevel::Zero => {}
                    }
                    if let Some(d) = depth_ref {
                        check_non_ptr_operand(d);
                    }
                }
                Expression::ImageLoad {
                    image,
                    coordinate,
                    array_index,
                    sample,
                    level,
                } => {
                    check_non_ptr_operand(image);
                    check_non_ptr_operand(coordinate);
                    if let Some(a) = array_index {
                        check_non_ptr_operand(a);
                    }
                    if let Some(s) = sample {
                        check_non_ptr_operand(s);
                    }
                    if let Some(l) = level {
                        check_non_ptr_operand(l);
                    }
                }
                Expression::ImageQuery { image, query } => {
                    check_non_ptr_operand(image);
                    if let naga::ImageQuery::Size { level: Some(l) } = query {
                        check_non_ptr_operand(l);
                    }
                }
                Expression::Unary { expr, .. }
                | Expression::As { expr, .. }
                | Expression::Derivative { expr, .. }
                | Expression::Relational { argument: expr, .. }
                | Expression::ArrayLength(expr) => check_non_ptr_operand(expr),
                Expression::Binary { left, right, .. } => {
                    check_non_ptr_operand(left);
                    check_non_ptr_operand(right);
                }
                Expression::Select {
                    condition,
                    accept,
                    reject,
                } => {
                    check_non_ptr_operand(condition);
                    check_non_ptr_operand(accept);
                    check_non_ptr_operand(reject);
                }
                Expression::Math {
                    arg,
                    arg1,
                    arg2,
                    arg3,
                    ..
                } => {
                    check_non_ptr_operand(arg);
                    if let Some(a) = arg1 {
                        check_non_ptr_operand(a);
                    }
                    if let Some(a) = arg2 {
                        check_non_ptr_operand(a);
                    }
                    if let Some(a) = arg3 {
                        check_non_ptr_operand(a);
                    }
                }
                Expression::AtomicResult { .. }
                | Expression::WorkGroupUniformLoadResult { .. }
                | Expression::CallResult(_)
                | Expression::SubgroupOperationResult { .. }
                | Expression::SubgroupBallotResult
                | Expression::RayQueryProceedResult
                | Expression::RayQueryGetIntersection { .. }
                | Expression::RayQueryVertexPositions { .. }
                | Expression::CooperativeLoad { .. }
                | Expression::CooperativeMultiplyAdd { .. }
                | Expression::Literal(_)
                | Expression::Constant(_)
                | Expression::Override(_)
                | Expression::ZeroValue(_)
                | Expression::FunctionArgument(_)
                | Expression::GlobalVariable(_) => {}
            }
        }

        // Step 3: Walk structured statements to find each candidate's whole-variable constant
        // store(s) (or `init`) — allowing repeated stores of the exact same constant value, as
        // emitted by unrolled HLSL loops indexing a `static const` array — and record every
        // read-site AST ancestor stack.
        #[derive(Clone, Copy)]
        struct StoreInfo {
            block_id: usize,
            stmt_idx: usize,
            const_handle: Handle<naga::Constant>,
        }
        struct ScanState {
            next_block_id: usize,
            stores: HashMap<Handle<naga::LocalVariable>, Vec<StoreInfo>>,
            reads: HashMap<Handle<naga::LocalVariable>, Vec<Vec<(usize, usize)>>>,
            disqualified: HashSet<Handle<naga::LocalVariable>>,
        }
        let mut scan = ScanState {
            next_block_id: 0,
            stores: HashMap::new(),
            reads: HashMap::new(),
            disqualified,
        };
        let mut init_consts: HashMap<Handle<naga::LocalVariable>, Handle<naga::Constant>> =
            HashMap::new();
        for &lv_handle in &eligible {
            if let Some(init_expr) = function.local_variables[lv_handle].init {
                if let Expression::Constant(c) = function.expressions[init_expr]
                    && constants[c].ty == function.local_variables[lv_handle].ty
                {
                    init_consts.insert(lv_handle, c);
                } else {
                    scan.disqualified.insert(lv_handle);
                }
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn scan_block(
            block: &naga::Block,
            ancestors: &mut Vec<(usize, usize)>,
            function: &naga::Function,
            constants: &naga::Arena<naga::Constant>,
            global_expressions: &naga::Arena<Expression>,
            ptr_root: &[Option<Handle<naga::LocalVariable>>],
            init_consts: &HashMap<Handle<naga::LocalVariable>, Handle<naga::Constant>>,
            scan: &mut ScanState,
        ) {
            let block_id = scan.next_block_id;
            scan.next_block_id += 1;
            let disqualify_if_ptr = |h: Handle<Expression>, scan: &mut ScanState| {
                if let Some(lv) = ptr_root[h.index()] {
                    scan.disqualified.insert(lv);
                }
            };
            for (stmt_idx, stmt) in block.iter().enumerate() {
                ancestors.push((block_id, stmt_idx));
                match stmt {
                    Statement::Emit(range) => {
                        for expr_h in range.clone() {
                            let target_lv = match function.expressions[expr_h] {
                                Expression::Load { pointer } => ptr_root[pointer.index()],
                                Expression::Access { .. } | Expression::AccessIndex { .. } => {
                                    ptr_root[expr_h.index()]
                                }
                                _ => None,
                            };
                            if let Some(lv) = target_lv {
                                scan.reads.entry(lv).or_default().push(ancestors.clone());
                            }
                        }
                    }
                    Statement::Block(b) => {
                        scan_block(
                            b,
                            ancestors,
                            function,
                            constants,
                            global_expressions,
                            ptr_root,
                            init_consts,
                            scan,
                        );
                    }
                    Statement::If {
                        condition,
                        accept,
                        reject,
                    } => {
                        disqualify_if_ptr(*condition, scan);
                        scan_block(
                            accept,
                            ancestors,
                            function,
                            constants,
                            global_expressions,
                            ptr_root,
                            init_consts,
                            scan,
                        );
                        scan_block(
                            reject,
                            ancestors,
                            function,
                            constants,
                            global_expressions,
                            ptr_root,
                            init_consts,
                            scan,
                        );
                    }
                    Statement::Switch { selector, cases } => {
                        disqualify_if_ptr(*selector, scan);
                        for case in cases {
                            scan_block(
                                &case.body,
                                ancestors,
                                function,
                                constants,
                                global_expressions,
                                ptr_root,
                                init_consts,
                                scan,
                            );
                        }
                    }
                    Statement::Loop {
                        body,
                        continuing,
                        break_if,
                    } => {
                        scan_block(
                            body,
                            ancestors,
                            function,
                            constants,
                            global_expressions,
                            ptr_root,
                            init_consts,
                            scan,
                        );
                        scan_block(
                            continuing,
                            ancestors,
                            function,
                            constants,
                            global_expressions,
                            ptr_root,
                            init_consts,
                            scan,
                        );
                        if let Some(b) = break_if {
                            disqualify_if_ptr(*b, scan);
                        }
                    }
                    Statement::Store { pointer, value } => {
                        disqualify_if_ptr(*value, scan);
                        if let Some(lv) = ptr_root[pointer.index()] {
                            let whole_var = matches!(function.expressions[*pointer], Expression::LocalVariable(v) if v == lv);
                            let const_val = match function.expressions[*value] {
                                Expression::Constant(c)
                                    if constants[c].ty == function.local_variables[lv].ty =>
                                {
                                    Some(c)
                                }
                                _ => None,
                            };
                            if !whole_var {
                                scan.disqualified.insert(lv);
                            } else if let Some(const_handle) = const_val {
                                let existing = init_consts.get(&lv).copied().or_else(|| {
                                    scan.stores
                                        .get(&lv)
                                        .and_then(|v| v.first().map(|s| s.const_handle))
                                });
                                if existing.is_some_and(|prev| {
                                    !same_constant(
                                        constants,
                                        global_expressions,
                                        prev,
                                        const_handle,
                                    )
                                }) {
                                    scan.disqualified.insert(lv);
                                } else {
                                    scan.stores.entry(lv).or_default().push(StoreInfo {
                                        block_id,
                                        stmt_idx,
                                        const_handle,
                                    });
                                }
                            } else {
                                scan.disqualified.insert(lv);
                            }
                        }
                    }
                    Statement::Call { arguments, .. } => {
                        for &arg in arguments {
                            disqualify_if_ptr(arg, scan);
                        }
                    }
                    Statement::Atomic {
                        pointer,
                        value,
                        fun,
                        ..
                    } => {
                        disqualify_if_ptr(*pointer, scan);
                        disqualify_if_ptr(*value, scan);
                        if let naga::AtomicFunction::Exchange { compare: Some(cmp) } = fun {
                            disqualify_if_ptr(*cmp, scan);
                        }
                    }
                    Statement::WorkGroupUniformLoad { pointer, .. } => {
                        disqualify_if_ptr(*pointer, scan);
                    }
                    Statement::ImageStore {
                        image,
                        coordinate,
                        array_index,
                        value,
                    } => {
                        disqualify_if_ptr(*image, scan);
                        disqualify_if_ptr(*coordinate, scan);
                        if let Some(a) = array_index {
                            disqualify_if_ptr(*a, scan);
                        }
                        disqualify_if_ptr(*value, scan);
                    }
                    Statement::ImageAtomic {
                        image,
                        coordinate,
                        array_index,
                        value,
                        ..
                    } => {
                        disqualify_if_ptr(*image, scan);
                        disqualify_if_ptr(*coordinate, scan);
                        if let Some(a) = array_index {
                            disqualify_if_ptr(*a, scan);
                        }
                        disqualify_if_ptr(*value, scan);
                    }
                    Statement::Return { value: Some(v) } => disqualify_if_ptr(*v, scan),
                    Statement::RayQuery { query, .. } => disqualify_if_ptr(*query, scan),
                    Statement::SubgroupBallot {
                        predicate: Some(p), ..
                    } => disqualify_if_ptr(*p, scan),
                    Statement::SubgroupCollectiveOperation { argument, .. } => {
                        disqualify_if_ptr(*argument, scan);
                    }
                    Statement::SubgroupGather { argument, .. } => {
                        disqualify_if_ptr(*argument, scan);
                    }
                    Statement::CooperativeStore { target, .. } => {
                        disqualify_if_ptr(*target, scan);
                    }
                    Statement::Return { value: None }
                    | Statement::Break
                    | Statement::Continue
                    | Statement::Kill
                    | Statement::ControlBarrier(_)
                    | Statement::MemoryBarrier(_)
                    | Statement::SubgroupBallot {
                        predicate: None, ..
                    }
                    | Statement::RayPipelineFunction(_) => {}
                }
                ancestors.pop();
            }
        }

        let mut ancestors = Vec::new();
        scan_block(
            &function.body,
            &mut ancestors,
            function,
            constants,
            global_expressions,
            &ptr_root,
            &init_consts,
            &mut scan,
        );

        // Step 4: Verify dominance and assign deduplicated named module constants in
        // deterministic local-variable arena order.
        let mut promoted: HashMap<Handle<naga::LocalVariable>, Handle<naga::Constant>> =
            HashMap::new();
        for (lv, _) in function.local_variables.iter() {
            if !eligible.contains(&lv) || scan.disqualified.contains(&lv) {
                continue;
            }
            let const_handle = if let Some(&c) = init_consts.get(&lv) {
                c
            } else if let Some(store_list) = scan.stores.get(&lv)
                && !store_list.is_empty()
            {
                let dominated = scan.reads.get(&lv).is_none_or(|stacks| {
                    stacks.iter().all(|stack| {
                        store_list.iter().any(|store| {
                            stack
                                .iter()
                                .any(|&(b, idx)| b == store.block_id && idx > store.stmt_idx)
                        })
                    })
                });
                if !dominated {
                    continue;
                }
                store_list[0].const_handle
            } else {
                continue;
            };
            let key = (constants[const_handle].ty, constants[const_handle].init);
            let named = if let Some(&existing) = const_by_key.get(&key) {
                existing
            } else if let Some(&existing) =
                named_by_ty
                    .get(&constants[const_handle].ty)
                    .and_then(|list| {
                        list.iter().find(|&&c| {
                            same_constant(constants, global_expressions, c, const_handle)
                        })
                    })
            {
                const_by_key.insert(key, existing);
                existing
            } else {
                if constants[const_handle].name.is_none() {
                    loop {
                        let candidate = format!("unbound_const_{next_const_id}_");
                        next_const_id += 1;
                        if existing_names.insert(candidate.clone()) {
                            constants[const_handle].name = Some(candidate);
                            break;
                        }
                    }
                }
                const_by_key.insert(key, const_handle);
                named_by_ty
                    .entry(constants[const_handle].ty)
                    .or_default()
                    .push(const_handle);
                const_handle
            };
            promoted.insert(lv, named);
        }
        if promoted.is_empty() {
            return;
        }

        // Step 5: Replace `LocalVariable(lv)` with `Constant(named)` and bypass `Load`s rooted at
        // promoted locals.
        let mut load_replace: HashMap<Handle<Expression>, Handle<Expression>> = HashMap::new();
        let mut promoted_lv_exprs: HashSet<Handle<Expression>> = HashSet::new();
        for (handle, expr) in function.expressions.iter() {
            match *expr {
                Expression::LocalVariable(lv) if promoted.contains_key(&lv) => {
                    promoted_lv_exprs.insert(handle);
                }
                Expression::Load { pointer }
                    if ptr_root[pointer.index()].is_some_and(|lv| promoted.contains_key(&lv)) =>
                {
                    load_replace.insert(handle, pointer);
                }
                _ => {}
            }
        }
        let resolve = |mut h: Handle<Expression>| -> Handle<Expression> {
            while let Some(&next) = load_replace.get(&h) {
                h = next;
            }
            h
        };

        for &h in &promoted_lv_exprs {
            if let Expression::LocalVariable(lv) = function.expressions[h] {
                let named = promoted[&lv];
                function.expressions[h] = Expression::Constant(named);
            }
        }
        for &h in load_replace.keys() {
            function.expressions[h] = Expression::Literal(Literal::Bool(false));
            function.named_expressions.shift_remove(&h);
        }

        // Substitute replaced `Load` handles across all expressions.
        let remap = |h: &mut Handle<Expression>| {
            *h = resolve(*h);
        };
        for (_, expr) in function.expressions.iter_mut() {
            match expr {
                Expression::Compose { components, .. } => {
                    for c in components {
                        remap(c);
                    }
                }
                Expression::Access { base, index } => {
                    remap(base);
                    remap(index);
                }
                Expression::AccessIndex { base, .. } => remap(base),
                Expression::Splat { value, .. } => remap(value),
                Expression::Swizzle { vector, .. } => remap(vector),
                Expression::Load { pointer } => remap(pointer),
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
                    remap(image);
                    remap(sampler);
                    remap(coordinate);
                    if let Some(a) = array_index {
                        remap(a);
                    }
                    if let Some(o) = offset {
                        remap(o);
                    }
                    match level {
                        naga::SampleLevel::Exact(e) | naga::SampleLevel::Bias(e) => remap(e),
                        naga::SampleLevel::Gradient { x, y } => {
                            remap(x);
                            remap(y);
                        }
                        naga::SampleLevel::Auto | naga::SampleLevel::Zero => {}
                    }
                    if let Some(d) = depth_ref {
                        remap(d);
                    }
                }
                Expression::ImageLoad {
                    image,
                    coordinate,
                    array_index,
                    sample,
                    level,
                } => {
                    remap(image);
                    remap(coordinate);
                    if let Some(a) = array_index {
                        remap(a);
                    }
                    if let Some(s) = sample {
                        remap(s);
                    }
                    if let Some(l) = level {
                        remap(l);
                    }
                }
                Expression::ImageQuery { image, query } => {
                    remap(image);
                    if let naga::ImageQuery::Size { level: Some(l) } = query {
                        remap(l);
                    }
                }
                Expression::Unary { expr, .. }
                | Expression::As { expr, .. }
                | Expression::Derivative { expr, .. }
                | Expression::Relational { argument: expr, .. }
                | Expression::ArrayLength(expr) => remap(expr),
                Expression::Binary { left, right, .. } => {
                    remap(left);
                    remap(right);
                }
                Expression::Select {
                    condition,
                    accept,
                    reject,
                } => {
                    remap(condition);
                    remap(accept);
                    remap(reject);
                }
                Expression::Math {
                    arg,
                    arg1,
                    arg2,
                    arg3,
                    ..
                } => {
                    remap(arg);
                    if let Some(a) = arg1 {
                        remap(a);
                    }
                    if let Some(a) = arg2 {
                        remap(a);
                    }
                    if let Some(a) = arg3 {
                        remap(a);
                    }
                }
                Expression::RayQueryGetIntersection { query, .. }
                | Expression::RayQueryVertexPositions { query, .. } => remap(query),
                Expression::CooperativeLoad { data, .. } => {
                    remap(&mut data.pointer);
                    remap(&mut data.stride);
                }
                Expression::CooperativeMultiplyAdd { a, b, c } => {
                    remap(a);
                    remap(b);
                    remap(c);
                }
                Expression::Literal(_)
                | Expression::Constant(_)
                | Expression::Override(_)
                | Expression::ZeroValue(_)
                | Expression::FunctionArgument(_)
                | Expression::GlobalVariable(_)
                | Expression::LocalVariable(_)
                | Expression::CallResult(_)
                | Expression::AtomicResult { .. }
                | Expression::WorkGroupUniformLoadResult { .. }
                | Expression::SubgroupBallotResult
                | Expression::SubgroupOperationResult { .. }
                | Expression::RayQueryProceedResult => {}
            }
        }

        // Step 6: Strip promoted `Store`s, exclude replaced `Load` handles from `Emit` ranges,
        // and substitute replaced `Load` handles in all statements.
        fn rewrite_block(
            block: &mut naga::Block,
            promoted_lv_exprs: &HashSet<Handle<Expression>>,
            load_replace: &HashMap<Handle<Expression>, Handle<Expression>>,
        ) {
            let resolve = |mut h: Handle<Expression>| -> Handle<Expression> {
                while let Some(&next) = load_replace.get(&h) {
                    h = next;
                }
                h
            };
            let old = std::mem::take(block);
            for (mut stmt, span) in old.span_into_iter() {
                match &mut stmt {
                    Statement::Store { pointer, value } => {
                        if promoted_lv_exprs.contains(pointer) {
                            continue;
                        }
                        *pointer = resolve(*pointer);
                        *value = resolve(*value);
                        block.push(stmt, span);
                    }
                    Statement::Emit(range) => {
                        let mut run_start: Option<Handle<Expression>> = None;
                        let mut run_end: Option<Handle<Expression>> = None;
                        for h in range.clone() {
                            if load_replace.contains_key(&h) {
                                if let (Some(s), Some(e)) = (run_start.take(), run_end.take()) {
                                    block.push(
                                        Statement::Emit(naga::Range::new_from_bounds(s, e)),
                                        span,
                                    );
                                }
                            } else {
                                if run_start.is_none() {
                                    run_start = Some(h);
                                }
                                run_end = Some(h);
                            }
                        }
                        if let (Some(s), Some(e)) = (run_start, run_end) {
                            block.push(Statement::Emit(naga::Range::new_from_bounds(s, e)), span);
                        }
                    }
                    Statement::Block(b) => {
                        rewrite_block(b, promoted_lv_exprs, load_replace);
                        block.push(stmt, span);
                    }
                    Statement::If {
                        condition,
                        accept,
                        reject,
                    } => {
                        *condition = resolve(*condition);
                        rewrite_block(accept, promoted_lv_exprs, load_replace);
                        rewrite_block(reject, promoted_lv_exprs, load_replace);
                        block.push(stmt, span);
                    }
                    Statement::Switch { selector, cases } => {
                        *selector = resolve(*selector);
                        for case in cases {
                            rewrite_block(&mut case.body, promoted_lv_exprs, load_replace);
                        }
                        block.push(stmt, span);
                    }
                    Statement::Loop {
                        body,
                        continuing,
                        break_if,
                    } => {
                        rewrite_block(body, promoted_lv_exprs, load_replace);
                        rewrite_block(continuing, promoted_lv_exprs, load_replace);
                        if let Some(b) = break_if {
                            *b = resolve(*b);
                        }
                        block.push(stmt, span);
                    }
                    Statement::Return { value } => {
                        if let Some(v) = value {
                            *v = resolve(*v);
                        }
                        block.push(stmt, span);
                    }
                    Statement::Call { arguments, .. } => {
                        for a in arguments {
                            *a = resolve(*a);
                        }
                        block.push(stmt, span);
                    }
                    Statement::ImageStore {
                        image,
                        coordinate,
                        array_index,
                        value,
                    } => {
                        *image = resolve(*image);
                        *coordinate = resolve(*coordinate);
                        if let Some(a) = array_index {
                            *a = resolve(*a);
                        }
                        *value = resolve(*value);
                        block.push(stmt, span);
                    }
                    Statement::Atomic {
                        pointer,
                        value,
                        fun,
                        ..
                    } => {
                        *pointer = resolve(*pointer);
                        *value = resolve(*value);
                        if let naga::AtomicFunction::Exchange { compare: Some(cmp) } = fun {
                            *cmp = resolve(*cmp);
                        }
                        block.push(stmt, span);
                    }
                    Statement::ImageAtomic {
                        image,
                        coordinate,
                        array_index,
                        value,
                        ..
                    } => {
                        *image = resolve(*image);
                        *coordinate = resolve(*coordinate);
                        if let Some(a) = array_index {
                            *a = resolve(*a);
                        }
                        *value = resolve(*value);
                        block.push(stmt, span);
                    }
                    Statement::WorkGroupUniformLoad { pointer, .. } => {
                        *pointer = resolve(*pointer);
                        block.push(stmt, span);
                    }
                    Statement::SubgroupBallot { predicate, .. } => {
                        if let Some(p) = predicate {
                            *p = resolve(*p);
                        }
                        block.push(stmt, span);
                    }
                    Statement::SubgroupCollectiveOperation { argument, .. } => {
                        *argument = resolve(*argument);
                        block.push(stmt, span);
                    }
                    Statement::SubgroupGather { argument, mode, .. } => {
                        *argument = resolve(*argument);
                        match mode {
                            naga::GatherMode::BroadcastFirst => {}
                            naga::GatherMode::Broadcast(idx)
                            | naga::GatherMode::Shuffle(idx)
                            | naga::GatherMode::ShuffleDown(idx)
                            | naga::GatherMode::ShuffleUp(idx)
                            | naga::GatherMode::ShuffleXor(idx)
                            | naga::GatherMode::QuadBroadcast(idx) => *idx = resolve(*idx),
                            naga::GatherMode::QuadSwap(_) => {}
                        }
                        block.push(stmt, span);
                    }
                    Statement::RayQuery { query, fun } => {
                        *query = resolve(*query);
                        if let naga::RayQueryFunction::Initialize {
                            acceleration_structure,
                            descriptor,
                        } = fun
                        {
                            *acceleration_structure = resolve(*acceleration_structure);
                            *descriptor = resolve(*descriptor);
                        }
                        block.push(stmt, span);
                    }
                    Statement::CooperativeStore { target, data } => {
                        *target = resolve(*target);
                        data.pointer = resolve(data.pointer);
                        data.stride = resolve(data.stride);
                        block.push(stmt, span);
                    }
                    Statement::Break
                    | Statement::Continue
                    | Statement::Kill
                    | Statement::ControlBarrier(_)
                    | Statement::MemoryBarrier(_)
                    | Statement::RayPipelineFunction(_) => {
                        block.push(stmt, span);
                    }
                }
            }
        }

        rewrite_block(&mut function.body, &promoted_lv_exprs, &load_replace);

        // Step 7: Rebuild `local_variables` without the promoted locals and remap remaining handles.
        let old_locals = std::mem::take(&mut function.local_variables);
        let mut lv_remap: HashMap<Handle<naga::LocalVariable>, Handle<naga::LocalVariable>> =
            HashMap::new();
        for (old_h, lv) in old_locals.iter() {
            if !promoted.contains_key(&old_h) {
                let new_h = function
                    .local_variables
                    .append(lv.clone(), old_locals.get_span(old_h));
                lv_remap.insert(old_h, new_h);
            }
        }
        for (_, expr) in function.expressions.iter_mut() {
            if let Expression::LocalVariable(lv) = expr {
                *lv = lv_remap[lv];
            }
        }
    };

    for (_, function) in module.functions.iter_mut() {
        promote_fn(
            function,
            &module.types,
            &mut module.constants,
            &module.global_expressions,
        );
    }
    for entry in &mut module.entry_points {
        promote_fn(
            &mut entry.function,
            &module.types,
            &mut module.constants,
            &module.global_expressions,
        );
    }
}
