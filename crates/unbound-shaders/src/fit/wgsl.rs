#[cfg(any(debug_assertions, test))]
use super::bindings::uniform_blocks;
#[cfg(any(debug_assertions, test))]
use anyhow::bail;
use anyhow::{Result, anyhow};
use naga::{Expression, Handle, Module, Type, TypeInner};

/// Fast top-level WGSL scan extracting the emitted entry point identifier for `stage` without
/// re-parsing the full WGSL AST. Handles Naga's identifier renames (e.g. `array` -> `array_`),
/// multi-line or stacked attributes (`@early_depth_test(...)`, `@workgroup_size(...)`), and
/// skips comments and `{ ... }` blocks.
pub(super) fn extract_wgsl_entry_name(source: &str, stage: naga::ShaderStage) -> Option<String> {
    let target_attr = match stage {
        naga::ShaderStage::Vertex => "vertex",
        naga::ShaderStage::Fragment => "fragment",
        naga::ShaderStage::Compute => "compute",
        _ => return None,
    };
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut has_stage = false;

    let is_ident_start = |b: u8| b.is_ascii_alphabetic() || b == b'_';
    let is_ident_cont = |b: u8| b.is_ascii_alphanumeric() || b == b'_';

    while i < len {
        let b = bytes[i];
        // Skip line comments `// ... \n`.
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Skip block comments `/* ... */` (WGSL supports nested block comments).
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut comment_depth = 1usize;
            while i < len && comment_depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    comment_depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    comment_depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if b == b'{' {
            brace_depth += 1;
            has_stage = false;
            i += 1;
            continue;
        }
        if b == b'}' {
            brace_depth = brace_depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if brace_depth > 0 {
            i += 1;
            continue;
        }
        if b == b';' {
            has_stage = false;
            i += 1;
            continue;
        }
        if b == b'@' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let attr_start = i;
            while i < len && is_ident_cont(bytes[i]) {
                i += 1;
            }
            if &source[attr_start..i] == target_attr {
                has_stage = true;
            }
            // Skip optional balanced attribute argument list `(...)`.
            let mut j = i;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < len && bytes[j] == b'(' {
                let mut paren_depth = 1usize;
                j += 1;
                while j < len && paren_depth > 0 {
                    match bytes[j] {
                        b'(' => paren_depth += 1,
                        b')' => paren_depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                i = j;
            }
            continue;
        }
        if is_ident_start(b) {
            let ident_start = i;
            i += 1;
            while i < len && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let word = &source[ident_start..i];
            if word == "fn" {
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let name_start = i;
                if i < len && is_ident_start(bytes[i]) {
                    i += 1;
                    while i < len && is_ident_cont(bytes[i]) {
                        i += 1;
                    }
                    if has_stage {
                        return Some(source[name_start..i].to_string());
                    }
                }
                has_stage = false;
            }
            continue;
        }
        i += 1;
    }
    None
}

/// WGSL emission renames identifiers reserved by WGSL, including entry points named `array`.
/// Pipeline metadata must use the emitted name rather than the original HLSL pragma.
pub(crate) fn wgsl_entry(source: &str, stage: naga::ShaderStage) -> Result<String> {
    if let Some(entry) = extract_wgsl_entry_name(source, stage) {
        #[cfg(debug_assertions)]
        {
            let module = naga::front::wgsl::parse_str(source)
                .map_err(|e| anyhow!("reading emitted WGSL: {}", e.emit_to_string(source)))?;
            let parsed = module
                .entry_points
                .iter()
                .find(|e| e.stage == stage)
                .map(|e| e.name.as_str());
            debug_assert_eq!(parsed, Some(entry.as_str()));
        }
        return Ok(entry);
    }
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|e| anyhow!("reading emitted WGSL: {}", e.emit_to_string(source)))?;
    module
        .entry_points
        .iter()
        .find(|e| e.stage == stage)
        .map(|e| e.name.clone())
        .ok_or_else(|| anyhow!("emitted WGSL has no {stage:?} entry point"))
}

/// Expressions nested deeper than WGSL parsers recurse (naga's, in wgpu as well, stops at 200
/// levels: an unrolled 256-step `max` loop is one expression) get a name every so many levels,
/// which the WGSL writer turns into a `let`.
pub(super) fn name_deep_expressions(module: &mut Module) {
    const EVERY: u32 = 16;
    fn name(function: &mut naga::Function) {
        let mut depth: Vec<u32> = Vec::with_capacity(function.expressions.len());
        for (handle, expression) in function.expressions.iter() {
            let mut max_child: Option<u32> = None;
            let mut consider = |c: Handle<Expression>| {
                if c.index() < depth.len() && !function.named_expressions.contains_key(&c) {
                    let cd = depth[c.index()];
                    max_child = Some(max_child.map_or(cd, |m| m.max(cd)));
                }
            };
            match *expression {
                Expression::Binary { left, right, .. } => {
                    consider(left);
                    consider(right);
                }
                Expression::Unary { expr, .. }
                | Expression::As { expr, .. }
                | Expression::Load { pointer: expr }
                | Expression::Splat { value: expr, .. }
                | Expression::Swizzle { vector: expr, .. }
                | Expression::AccessIndex { base: expr, .. }
                | Expression::Derivative { expr, .. }
                | Expression::Relational { argument: expr, .. } => consider(expr),
                Expression::Access { base, index } => {
                    consider(base);
                    consider(index);
                }
                Expression::Select {
                    condition,
                    accept,
                    reject,
                } => {
                    consider(condition);
                    consider(accept);
                    consider(reject);
                }
                Expression::Math {
                    arg,
                    arg1,
                    arg2,
                    arg3,
                    ..
                } => {
                    consider(arg);
                    if let Some(a) = arg1 {
                        consider(a);
                    }
                    if let Some(a) = arg2 {
                        consider(a);
                    }
                    if let Some(a) = arg3 {
                        consider(a);
                    }
                }
                Expression::Compose { ref components, .. } => {
                    for &c in components {
                        consider(c);
                    }
                }
                _ => {}
            }
            let d = max_child.map_or(0, |m| m + 1);
            let is_access = matches!(
                expression,
                Expression::Access { .. } | Expression::AccessIndex { .. }
            );
            if d >= EVERY && !expression.needs_pre_emit() && !is_access {
                function
                    .named_expressions
                    .insert(handle, format!("deep{}", handle.index()));
                depth.push(0);
            } else {
                depth.push(d);
            }
        }
    }
    for (_, function) in module.functions.iter_mut() {
        name(function);
    }
    for entry in &mut module.entry_points {
        name(&mut entry.function);
    }
}

/// Puts the module's types in dependency order when a fitting pass made one refer to a later one
/// (a uniform block padded with an array type inserted after the block): naga requires every type
/// to come after the types it uses. Every type handle in the module is remapped; a module already
/// in order is left as it is.
pub(crate) fn order_types(module: &mut Module) {
    let deps = |inner: &TypeInner| -> Vec<Handle<Type>> {
        match *inner {
            TypeInner::Pointer { base, .. }
            | TypeInner::Array { base, .. }
            | TypeInner::BindingArray { base, .. } => vec![base],
            TypeInner::Struct { ref members, .. } => members.iter().map(|m| m.ty).collect(),
            _ => Vec::new(),
        }
    };
    if module
        .types
        .iter()
        .all(|(h, ty)| deps(&ty.inner).iter().all(|d| d.index() < h.index()))
    {
        return;
    }
    // Depth first, each type after the types it uses, otherwise in the original order.
    let count = module.types.len();
    let mut order = Vec::with_capacity(count);
    let mut state = vec![0u8; count]; // 0 unvisited, 1 on the stack, 2 placed
    fn visit(
        h: Handle<Type>,
        types: &naga::UniqueArena<Type>,
        deps: &dyn Fn(&TypeInner) -> Vec<Handle<Type>>,
        state: &mut [u8],
        order: &mut Vec<Handle<Type>>,
    ) {
        if state[h.index()] != 0 {
            return;
        }
        state[h.index()] = 1;
        for d in deps(&types[h].inner) {
            visit(d, types, deps, state, order);
        }
        state[h.index()] = 2;
        order.push(h);
    }
    let handles: Vec<Handle<Type>> = module.types.iter().map(|(h, _)| h).collect();
    for &h in &handles {
        visit(h, &module.types, &deps, &mut state, &mut order);
    }
    let mut map: Vec<Option<Handle<Type>>> = vec![None; count];
    let mut types = naga::UniqueArena::new();
    for old in order {
        let mut ty = module.types[old].clone();
        let remap = |h: &mut Handle<Type>| *h = map[h.index()].expect("dependency placed first");
        match ty.inner {
            TypeInner::Pointer { ref mut base, .. }
            | TypeInner::Array { ref mut base, .. }
            | TypeInner::BindingArray { ref mut base, .. } => remap(base),
            TypeInner::Struct {
                ref mut members, ..
            } => members.iter_mut().for_each(|m| remap(&mut m.ty)),
            _ => {}
        }
        let span = module.types.get_span(old);
        map[old.index()] = Some(types.insert(ty, span));
    }
    module.types = types;
    let m = |h: &mut Handle<Type>| *h = map[h.index()].unwrap();
    let expressions = |exprs: &mut naga::Arena<Expression>| {
        for (_, e) in exprs.iter_mut() {
            match e {
                Expression::ZeroValue(ty)
                | Expression::Compose { ty, .. }
                | Expression::AtomicResult { ty, .. }
                | Expression::WorkGroupUniformLoadResult { ty }
                | Expression::SubgroupOperationResult { ty } => m(ty),
                _ => {}
            }
        }
    };
    let function = |f: &mut naga::Function| {
        f.arguments.iter_mut().for_each(|a| m(&mut a.ty));
        if let Some(r) = f.result.as_mut() {
            m(&mut r.ty);
        }
        for (_, l) in f.local_variables.iter_mut() {
            m(&mut l.ty);
        }
        expressions(&mut f.expressions);
    };
    for (_, c) in module.constants.iter_mut() {
        m(&mut c.ty);
    }
    for (_, o) in module.overrides.iter_mut() {
        m(&mut o.ty);
    }
    for (_, g) in module.global_variables.iter_mut() {
        m(&mut g.ty);
    }
    expressions(&mut module.global_expressions);
    for (_, f) in module.functions.iter_mut() {
        function(f);
    }
    for e in module.entry_points.iter_mut() {
        function(&mut e.function);
        if let Some(mesh) = e.mesh_info.as_mut() {
            m(&mut mesh.vertex_output_type);
            m(&mut mesh.primitive_output_type);
        }
    }
    let special = &mut module.special_types;
    for h in [
        &mut special.ray_desc,
        &mut special.ray_intersection,
        &mut special.ray_vertex_return,
        &mut special.external_texture_params,
        &mut special.external_texture_transfer_function,
    ]
    .into_iter()
    .flatten()
    {
        m(h);
    }
    for (_, h) in special.predeclared_types.iter_mut() {
        m(h);
    }
    if let Some(docs) = module.doc_comments.as_mut() {
        docs.types = std::mem::take(&mut docs.types)
            .into_iter()
            .map(|(mut h, v)| {
                m(&mut h);
                (h, v)
            })
            .collect();
        docs.struct_members = std::mem::take(&mut docs.struct_members)
            .into_iter()
            .map(|((mut h, i), v)| {
                m(&mut h);
                ((h, i), v)
            })
            .collect();
    }
}

/// What a fitted program may use beyond the validator's defaults: half floats kept in floats
/// (HLSL's `f16tof32` and `f32tof16`, WGSL's `unpack2x16float` and `pack2x16float`), which
/// desktop devices have. The Visual Effect Graph's curve sampling unpacks a curve's scale and
/// start with them, in any program that samples a curve: an output's vertex program too.
fn fitted_capabilities() -> naga::valid::Capabilities {
    naga::valid::Capabilities::default() | naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32
}

/// Validates `module` with Naga and emits WGSL. Always runs the primary Naga validation pass.
fn to_wgsl_validated(module: &Module) -> Result<String> {
    let info =
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), fitted_capabilities())
            .validate(module)
            .map_err(|e| anyhow!("invalid after fitting: {}", e.emit_to_string("")))?;
    naga::back::wgsl::write_string(module, &info, naga::back::wgsl::WriterFlags::empty())
        .map_err(|e| anyhow!("writing WGSL: {e}"))
}

/// WGSL for a fitted module, checked by reading it back: validation, and the uniform block at
/// the offsets the uniforms are filled at.
#[cfg(any(debug_assertions, test))]
pub(super) fn to_wgsl_checked(module: &Module) -> Result<(String, Module)> {
    let wgsl = to_wgsl_validated(module)?;
    let back = naga::front::wgsl::parse_str(&wgsl).map_err(|e| {
        if let Some(dir) = std::env::var_os("UNBOUND_SHADER_DUMP") {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(std::path::Path::new(&dir).join("unread.wgsl"), &wgsl);
        }
        anyhow!("reading the WGSL back: {}", e.emit_to_string(&wgsl))
    })?;
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), fitted_capabilities())
        .validate(&back)
        .map_err(|e| anyhow!("the WGSL does not validate: {}", e.emit_to_string(&wgsl)))?;
    // Members keep their order (the WGSL writer may rename them: `x0` becomes `x0_`).
    for (ours, theirs) in uniform_blocks(module).zip(uniform_blocks(&back)) {
        let (
            TypeInner::Struct { members: ours, .. },
            TypeInner::Struct {
                members: theirs, ..
            },
        ) = (&module.types[ours].inner, &back.types[theirs].inner)
        else {
            unreachable!()
        };
        for (a, b) in ours.iter().zip(theirs) {
            if a.offset != b.offset {
                bail!(
                    "WGSL cannot keep uniform `{}` at offset {} (it puts it at {})",
                    a.name.as_deref().unwrap_or("?"),
                    a.offset,
                    b.offset
                );
            }
        }
    }
    Ok((wgsl, back))
}

#[cfg(test)]
pub(super) fn to_wgsl(module: &Module) -> Result<String> {
    to_wgsl_checked(module).map(|(wgsl, _)| wgsl)
}

pub(super) fn to_wgsl_with_entry(
    module: &Module,
    stage: naga::ShaderStage,
) -> Result<(String, String)> {
    // In debug builds, round-trip parse + re-validate the emitted WGSL and verify uniform offsets.
    // In release builds, keep the primary Naga validation (`to_wgsl_validated`) and avoid the
    // redundant second WGSL parse and re-validation.
    #[cfg(debug_assertions)]
    {
        let (wgsl, back) = to_wgsl_checked(module)?;
        let entry = back
            .entry_points
            .iter()
            .find(|e| e.stage == stage)
            .map(|e| e.name.clone())
            .ok_or_else(|| anyhow!("no {stage:?} entry point in emitted WGSL"))?;
        debug_assert_eq!(extract_wgsl_entry_name(&wgsl, stage), Some(entry.clone()));
        Ok((wgsl, entry))
    }
    #[cfg(not(debug_assertions))]
    {
        let wgsl = to_wgsl_validated(module)?;
        let entry = match extract_wgsl_entry_name(&wgsl, stage) {
            Some(entry) => entry,
            None => wgsl_entry(&wgsl, stage)?,
        };
        Ok((wgsl, entry))
    }
}
