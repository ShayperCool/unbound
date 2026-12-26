use naga::{Expression, Handle, Module, Statement, Type, TypeInner};
use std::collections::HashMap;

/// Lowers vector-condition `Expression::Select` on non-float vectors (`i32`, `u32`, `bool`)
/// into component-wise scalar `Select` + vector `Compose`.
///
/// Naga's GLSL backend translates vector-condition `Select` into `mix(reject, accept, cond)`.
/// In GLSL ES 3.00 (and desktop GLSL < 4.50 without `GL_EXT_shader_integer_mix`), `mix` only
/// provides floating-point overloads (`genType`), so `mix(ivecN, ivecN, bvecN)`,
/// `mix(uvecN, uvecN, bvecN)`, and `mix(bvecN, bvecN, bvecN)` fail shader compilation at
/// pipeline creation time. Component-wise scalar `select(r.x, a.x, c.x)` lowers to
/// `ivecN((c.x ? a.x : r.x), ...)` in GLSL, which is valid across GLSL ES 3.00, all desktop
/// GLSL versions, Vulkan SPIR-V, Metal MSL, and WGSL with exact bit-for-bit integer/bool
/// semantics.
pub(crate) fn lower_nonfloat_vector_selects(module: &mut Module) {
    #[derive(Clone, Copy)]
    enum Target {
        Function(Handle<naga::Function>),
        EntryPoint(usize),
    }

    let mut work: Vec<(
        Target,
        HashMap<Handle<Expression>, (naga::VectorSize, naga::Scalar)>,
    )> = Vec::new();
    let mut needed_types: Vec<(naga::VectorSize, naga::Scalar)> = Vec::new();

    for (fh, function) in module.functions.iter() {
        let targets = find_nonfloat_vector_selects(module, function);
        if !targets.is_empty() {
            for &spec in targets.values() {
                if !needed_types.contains(&spec) {
                    needed_types.push(spec);
                }
            }
            work.push((Target::Function(fh), targets));
        }
    }
    for (idx, ep) in module.entry_points.iter().enumerate() {
        let targets = find_nonfloat_vector_selects(module, &ep.function);
        if !targets.is_empty() {
            for &spec in targets.values() {
                if !needed_types.contains(&spec) {
                    needed_types.push(spec);
                }
            }
            work.push((Target::EntryPoint(idx), targets));
        }
    }

    if work.is_empty() {
        return;
    }

    let mut vec_types: HashMap<(naga::VectorSize, naga::Scalar), Handle<Type>> =
        HashMap::with_capacity(needed_types.len());
    for (size, scalar) in needed_types {
        let ty = module.types.insert(
            Type {
                name: None,
                inner: TypeInner::Vector { size, scalar },
            },
            naga::Span::UNDEFINED,
        );
        vec_types.insert((size, scalar), ty);
    }

    for (target, targets) in work {
        let function = match target {
            Target::Function(fh) => &mut module.functions[fh],
            Target::EntryPoint(idx) => &mut module.entry_points[idx].function,
        };
        lower_function(function, &targets, &vec_types);
    }
}

fn find_nonfloat_vector_selects(
    module: &Module,
    function: &naga::Function,
) -> HashMap<Handle<Expression>, (naga::VectorSize, naga::Scalar)> {
    let mut select_handles = Vec::new();
    for (h, expr) in function.expressions.iter() {
        if matches!(expr, Expression::Select { .. }) {
            select_handles.push(h);
        }
    }
    if select_handles.is_empty() {
        return HashMap::new();
    }

    let mut typifier = naga::front::Typifier::new();
    let ctx = naga::proc::ResolveContext::with_locals(
        module,
        &function.local_variables,
        &function.arguments,
    );
    if let Some((last, _)) = function.expressions.iter().next_back()
        && typifier.grow(last, &function.expressions, &ctx).is_err()
    {
        return HashMap::new();
    }

    let mut out = HashMap::new();
    for h in select_handles {
        let Expression::Select {
            condition, accept, ..
        } = function.expressions[h]
        else {
            continue;
        };
        let TypeInner::Vector {
            size: cond_size, ..
        } = *typifier.get(condition, &module.types)
        else {
            continue;
        };
        let TypeInner::Vector { size, scalar } = *typifier.get(accept, &module.types) else {
            continue;
        };
        if size == cond_size && scalar.kind != naga::ScalarKind::Float {
            out.insert(h, (size, scalar));
        }
    }
    out
}

fn lower_function(
    function: &mut naga::Function,
    targets: &HashMap<Handle<Expression>, (naga::VectorSize, naga::Scalar)>,
    vec_types: &HashMap<(naga::VectorSize, naga::Scalar), Handle<Type>>,
) {
    let old_exprs = std::mem::take(&mut function.expressions);
    let old_len = old_exprs.len();
    let mut new_exprs = naga::Arena::new();
    let mut first_new: Vec<Handle<Expression>> = Vec::with_capacity(old_len);
    let mut last_new: Vec<Handle<Expression>> = Vec::with_capacity(old_len);

    for (old_h, old_expr) in old_exprs.iter() {
        let span = old_exprs.get_span(old_h);
        if let Some(&(size, scalar)) = targets.get(&old_h) {
            let Expression::Select {
                condition,
                accept,
                reject,
            } = *old_expr
            else {
                unreachable!()
            };
            let c = last_new[condition.index()];
            let a = last_new[accept.index()];
            let r = last_new[reject.index()];
            if let Expression::Splat { value, .. } = new_exprs[c] {
                let scalar_sel = new_exprs.append(
                    Expression::Select {
                        condition: value,
                        accept: a,
                        reject: r,
                    },
                    span,
                );
                first_new.push(scalar_sel);
                last_new.push(scalar_sel);
            } else {
                let count = size as u32;
                let mut components = Vec::with_capacity(count as usize);
                let mut first_h = None;
                for idx in 0..count {
                    let ci = new_exprs.append(
                        Expression::AccessIndex {
                            base: c,
                            index: idx,
                        },
                        span,
                    );
                    if first_h.is_none() {
                        first_h = Some(ci);
                    }
                    let ai = new_exprs.append(
                        Expression::AccessIndex {
                            base: a,
                            index: idx,
                        },
                        span,
                    );
                    let ri = new_exprs.append(
                        Expression::AccessIndex {
                            base: r,
                            index: idx,
                        },
                        span,
                    );
                    let si = new_exprs.append(
                        Expression::Select {
                            condition: ci,
                            accept: ai,
                            reject: ri,
                        },
                        span,
                    );
                    components.push(si);
                }
                let composed = new_exprs.append(
                    Expression::Compose {
                        ty: vec_types[&(size, scalar)],
                        components,
                    },
                    span,
                );
                first_new.push(first_h.expect("vector has at least 2 components"));
                last_new.push(composed);
            }
        } else {
            let mut expr = old_expr.clone();
            remap_expression(&mut expr, &last_new);
            let new_h = new_exprs.append(expr, span);
            first_new.push(new_h);
            last_new.push(new_h);
        }
    }

    function.expressions = new_exprs;

    for (_, local) in function.local_variables.iter_mut() {
        if let Some(init) = &mut local.init {
            remap_handle(init, &last_new);
        }
    }

    let old_named = std::mem::take(&mut function.named_expressions);
    for (old_h, name) in old_named {
        function
            .named_expressions
            .insert(last_new[old_h.index()], name);
    }

    remap_block(&mut function.body, &first_new, &last_new);
}

fn remap_handle(h: &mut Handle<Expression>, map: &[Handle<Expression>]) {
    *h = map[h.index()];
}

fn remap_expression(expr: &mut Expression, map: &[Handle<Expression>]) {
    match expr {
        Expression::Compose { components, .. } => {
            for c in components {
                remap_handle(c, map);
            }
        }
        Expression::Access { base, index } => {
            remap_handle(base, map);
            remap_handle(index, map);
        }
        Expression::AccessIndex { base, .. } => remap_handle(base, map),
        Expression::Splat { value, .. } => remap_handle(value, map),
        Expression::Swizzle { vector, .. } => remap_handle(vector, map),
        Expression::Load { pointer } => remap_handle(pointer, map),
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
            remap_handle(image, map);
            remap_handle(sampler, map);
            remap_handle(coordinate, map);
            if let Some(a) = array_index {
                remap_handle(a, map);
            }
            if let Some(o) = offset {
                remap_handle(o, map);
            }
            match level {
                naga::SampleLevel::Exact(e) | naga::SampleLevel::Bias(e) => remap_handle(e, map),
                naga::SampleLevel::Gradient { x, y } => {
                    remap_handle(x, map);
                    remap_handle(y, map);
                }
                naga::SampleLevel::Auto | naga::SampleLevel::Zero => {}
            }
            if let Some(d) = depth_ref {
                remap_handle(d, map);
            }
        }
        Expression::ImageLoad {
            image,
            coordinate,
            array_index,
            sample,
            level,
        } => {
            remap_handle(image, map);
            remap_handle(coordinate, map);
            if let Some(a) = array_index {
                remap_handle(a, map);
            }
            if let Some(s) = sample {
                remap_handle(s, map);
            }
            if let Some(l) = level {
                remap_handle(l, map);
            }
        }
        Expression::ImageQuery { image, query } => {
            remap_handle(image, map);
            if let naga::ImageQuery::Size { level: Some(l) } = query {
                remap_handle(l, map);
            }
        }
        Expression::Unary { expr, .. }
        | Expression::As { expr, .. }
        | Expression::Derivative { expr, .. }
        | Expression::Relational { argument: expr, .. }
        | Expression::ArrayLength(expr) => remap_handle(expr, map),
        Expression::Binary { left, right, .. } => {
            remap_handle(left, map);
            remap_handle(right, map);
        }
        Expression::Select {
            condition,
            accept,
            reject,
        } => {
            remap_handle(condition, map);
            remap_handle(accept, map);
            remap_handle(reject, map);
        }
        Expression::Math {
            arg,
            arg1,
            arg2,
            arg3,
            ..
        } => {
            remap_handle(arg, map);
            if let Some(a) = arg1 {
                remap_handle(a, map);
            }
            if let Some(a) = arg2 {
                remap_handle(a, map);
            }
            if let Some(a) = arg3 {
                remap_handle(a, map);
            }
        }
        Expression::RayQueryGetIntersection { query, .. }
        | Expression::RayQueryVertexPositions { query, .. } => remap_handle(query, map),
        Expression::CooperativeLoad { data, .. } => {
            remap_handle(&mut data.pointer, map);
            remap_handle(&mut data.stride, map);
        }
        Expression::CooperativeMultiplyAdd { a, b, c } => {
            remap_handle(a, map);
            remap_handle(b, map);
            remap_handle(c, map);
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

fn remap_block(
    block: &mut naga::Block,
    first_new: &[Handle<Expression>],
    last_new: &[Handle<Expression>],
) {
    for stmt in block.iter_mut() {
        match stmt {
            Statement::Emit(range) => {
                if let Some((first_old, last_old)) = range.first_and_last() {
                    *range = naga::Range::new_from_bounds(
                        first_new[first_old.index()],
                        last_new[last_old.index()],
                    );
                }
            }
            Statement::Block(b) => remap_block(b, first_new, last_new),
            Statement::If {
                condition,
                accept,
                reject,
            } => {
                remap_handle(condition, last_new);
                remap_block(accept, first_new, last_new);
                remap_block(reject, first_new, last_new);
            }
            Statement::Switch { selector, cases } => {
                remap_handle(selector, last_new);
                for case in cases {
                    remap_block(&mut case.body, first_new, last_new);
                }
            }
            Statement::Loop {
                body,
                continuing,
                break_if,
            } => {
                remap_block(body, first_new, last_new);
                remap_block(continuing, first_new, last_new);
                if let Some(b) = break_if {
                    remap_handle(b, last_new);
                }
            }
            Statement::Return { value } => {
                if let Some(v) = value {
                    remap_handle(v, last_new);
                }
            }
            Statement::Store { pointer, value } => {
                remap_handle(pointer, last_new);
                remap_handle(value, last_new);
            }
            Statement::ImageStore {
                image,
                coordinate,
                array_index,
                value,
            } => {
                remap_handle(image, last_new);
                remap_handle(coordinate, last_new);
                if let Some(a) = array_index {
                    remap_handle(a, last_new);
                }
                remap_handle(value, last_new);
            }
            Statement::Atomic {
                pointer,
                fun,
                value,
                result,
            } => {
                remap_handle(pointer, last_new);
                if let naga::AtomicFunction::Exchange { compare: Some(cmp) } = fun {
                    remap_handle(cmp, last_new);
                }
                remap_handle(value, last_new);
                if let Some(r) = result {
                    remap_handle(r, last_new);
                }
            }
            Statement::ImageAtomic {
                image,
                coordinate,
                array_index,
                fun,
                value,
            } => {
                remap_handle(image, last_new);
                remap_handle(coordinate, last_new);
                if let Some(a) = array_index {
                    remap_handle(a, last_new);
                }
                if let naga::AtomicFunction::Exchange { compare: Some(cmp) } = fun {
                    remap_handle(cmp, last_new);
                }
                remap_handle(value, last_new);
            }
            Statement::WorkGroupUniformLoad { pointer, result } => {
                remap_handle(pointer, last_new);
                remap_handle(result, last_new);
            }
            Statement::Call {
                function: _,
                arguments,
                result,
            } => {
                for a in arguments {
                    remap_handle(a, last_new);
                }
                if let Some(r) = result {
                    remap_handle(r, last_new);
                }
            }
            Statement::RayQuery { query, fun } => {
                remap_handle(query, last_new);
                match fun {
                    naga::RayQueryFunction::Initialize {
                        acceleration_structure,
                        descriptor,
                    } => {
                        remap_handle(acceleration_structure, last_new);
                        remap_handle(descriptor, last_new);
                    }
                    naga::RayQueryFunction::Proceed { result } => {
                        remap_handle(result, last_new);
                    }
                    naga::RayQueryFunction::GenerateIntersection { hit_t } => {
                        remap_handle(hit_t, last_new);
                    }
                    naga::RayQueryFunction::ConfirmIntersection
                    | naga::RayQueryFunction::Terminate => {}
                }
            }
            Statement::RayPipelineFunction(fun) => match fun {
                naga::RayPipelineFunction::TraceRay {
                    acceleration_structure,
                    descriptor,
                    payload,
                } => {
                    remap_handle(acceleration_structure, last_new);
                    remap_handle(descriptor, last_new);
                    remap_handle(payload, last_new);
                }
            },
            Statement::SubgroupBallot { result, predicate } => {
                remap_handle(result, last_new);
                if let Some(p) = predicate {
                    remap_handle(p, last_new);
                }
            }
            Statement::SubgroupGather {
                mode,
                argument,
                result,
            } => {
                match mode {
                    naga::GatherMode::BroadcastFirst | naga::GatherMode::QuadSwap(_) => {}
                    naga::GatherMode::Broadcast(idx)
                    | naga::GatherMode::Shuffle(idx)
                    | naga::GatherMode::ShuffleDown(idx)
                    | naga::GatherMode::ShuffleUp(idx)
                    | naga::GatherMode::ShuffleXor(idx)
                    | naga::GatherMode::QuadBroadcast(idx) => remap_handle(idx, last_new),
                }
                remap_handle(argument, last_new);
                remap_handle(result, last_new);
            }
            Statement::SubgroupCollectiveOperation {
                op: _,
                collective_op: _,
                argument,
                result,
            } => {
                remap_handle(argument, last_new);
                remap_handle(result, last_new);
            }
            Statement::CooperativeStore { target, data } => {
                remap_handle(target, last_new);
                remap_handle(&mut data.pointer, last_new);
                remap_handle(&mut data.stride, last_new);
            }
            Statement::Break
            | Statement::Continue
            | Statement::Kill
            | Statement::ControlBarrier(_)
            | Statement::MemoryBarrier(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate_and_wgsl(module: &Module) -> String {
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(module)
        .expect("module must validate after lowering");
        naga::back::wgsl::write_string(module, &info, naga::back::wgsl::WriterFlags::empty())
            .expect("WGSL emission must succeed")
    }

    #[test]
    fn lowers_select_before_call_result_and_preserves_handle_remapping() {
        // Verifies that shifting expression handles when lowering a non-float vector `Select`
        // properly remaps subsequent `Statement::Call { result: Some(...) }`, `Statement::Emit`,
        // and `named_expressions`.
        let wgsl = r#"
fn helper(v: vec4<i32>) -> vec4<i32> {
    return v + vec4<i32>(2, 2, 2, 2);
}

@fragment
fn fs(@location(0) x: vec4<f32>) -> @location(0) vec4<f32> {
    let cond = x > vec4<f32>(0.5, 0.5, 0.5, 0.5);
    let picked = select(vec4<i32>(0, 0, 0, 0), vec4<i32>(1, 1, 1, 1), cond);
    let called = helper(picked);
    return vec4<f32>(called);
}
"#;
        let mut module = naga::front::wgsl::parse_str(wgsl).unwrap();
        lower_nonfloat_vector_selects(&mut module);
        let out = validate_and_wgsl(&module);
        assert!(
            out.contains("select("),
            "expected scalar select calls in lowered WGSL:\n{out}"
        );
        // Re-parse and verify no vector-condition non-float Select remains.
        let reparsed = naga::front::wgsl::parse_str(&out).unwrap();
        for ep in &reparsed.entry_points {
            assert!(
                find_nonfloat_vector_selects(&reparsed, &ep.function).is_empty(),
                "unexpected remaining non-float vector select:\n{out}"
            );
        }
    }

    #[test]
    fn leaves_float_vector_select_untouched() {
        let wgsl = r#"
@fragment
fn fs(@location(0) x: vec4<f32>) -> @location(0) vec4<f32> {
    let cond = x > vec4<f32>(0.5);
    return select(vec4<f32>(0.0), vec4<f32>(1.0), cond);
}
"#;
        let mut module = naga::front::wgsl::parse_str(wgsl).unwrap();
        let before_count = module.entry_points[0].function.expressions.len();
        lower_nonfloat_vector_selects(&mut module);
        assert_eq!(
            module.entry_points[0].function.expressions.len(),
            before_count,
            "float vector select should take the fast path without modifying the arena"
        );
        validate_and_wgsl(&module);
    }

    #[test]
    fn remaps_local_variable_init_after_lowered_select() {
        // Verifies that `LocalVariable::init` handles placed after a lowered non-float vector
        // `Select` in `function.expressions` are remapped to the new expression arena.
        let wgsl = r#"
@fragment
fn fs(@location(0) x: vec4<f32>) -> @location(0) vec4<f32> {
    let cond = x > vec4<f32>(0.5, 0.5, 0.5, 0.5);
    let picked = select(vec4<i32>(0, 0, 0, 0), vec4<i32>(1, 1, 1, 1), cond);
    var bias: i32 = 42;
    return vec4<f32>(picked + vec4<i32>(bias));
}
"#;
        let mut module = naga::front::wgsl::parse_str(wgsl).unwrap();
        // Ensure the test actually exercises a non-None `local.init` positioned after a lowered
        // `Select` in `function.expressions`.
        let select_pos = find_nonfloat_vector_selects(&module, &module.entry_points[0].function)
            .keys()
            .next()
            .expect("fixture must contain a non-float vector select")
            .index();
        let has_init_after_select = module.entry_points[0]
            .function
            .local_variables
            .iter()
            .any(|(_, lv)| lv.init.is_some_and(|h| h.index() > select_pos));
        assert!(
            has_init_after_select,
            "fixture must place LocalVariable::init after the lowered Select"
        );

        lower_nonfloat_vector_selects(&mut module);
        let out = validate_and_wgsl(&module);
        assert!(
            out.contains("42"),
            "initialized local variable value must be preserved after handle remapping:\n{out}"
        );
    }

    #[test]
    fn collapses_splat_condition_without_component_expansion() {
        // Verifies that `Expression::Splat { value, .. }` conditions on non-float vector selects
        // collapse directly to a single scalar-condition `Select` without expanding into
        // per-component `AccessIndex` + `Compose`.
        let wgsl = r#"
@fragment
fn fs(@location(0) flag: f32) -> @location(0) vec4<f32> {
    let cond = vec4<bool>(flag > 0.5);
    let picked = select(vec4<i32>(1, 2, 3, 4), vec4<i32>(5, 6, 7, 8), cond);
    return vec4<f32>(picked);
}
"#;
        let mut module = naga::front::wgsl::parse_str(wgsl).unwrap();
        let before_count = module.entry_points[0].function.expressions.len();
        lower_nonfloat_vector_selects(&mut module);
        assert_eq!(
            module.entry_points[0].function.expressions.len(),
            before_count,
            "splat-condition collapse should replace the Select in place without adding expressions"
        );
        let out = validate_and_wgsl(&module);
        let reparsed = naga::front::wgsl::parse_str(&out).unwrap();
        for ep in &reparsed.entry_points {
            assert!(
                find_nonfloat_vector_selects(&reparsed, &ep.function).is_empty(),
                "collapsed select must have scalar condition:\n{out}"
            );
        }
    }
}
