use super::parse::ClipSpace;
use super::wgsl::to_wgsl_with_entry;
use anyhow::{Result, anyhow, bail};
use naga::{
    AddressSpace, BinaryOperator, Binding, Expression, Handle, Literal, Module, ResourceBinding,
    Span, Statement, StructMember, Type, TypeInner, VectorSize,
};
use std::collections::HashMap;

/// The first vertex location of the extra channels (`TEXCOORD4..7`), which come from a second
/// vertex buffer.
pub const FIRST_EXTRA_LOCATION: u32 = 8;

/// The renderer's vertex location for an HLSL input semantic.
fn vertex_slot(semantic: &str) -> Option<u32> {
    let s = semantic.trim_end_matches('0');
    Some(match s {
        "POSITION" | "SV_POSITION" => 0,
        "NORMAL" => 1,
        "TANGENT" => 2,
        "COLOR" => 3,
        "TEXCOORD" => 4,
        "TEXCOORD1" => 5,
        "TEXCOORD2" => 6,
        "TEXCOORD3" => 7,
        "TEXCOORD4" => 8,
        "TEXCOORD5" => 9,
        "TEXCOORD6" => 10,
        "TEXCOORD7" => 11,
        _ => return None,
    })
}

/// Vertex inputs at the renderer's locations, the per-draw color applied, OpenGL's depth
/// remapped.
pub(super) fn fit_vertex(
    module: &mut Module,
    semantics: &HashMap<u32, String>,
    clip: ClipSpace,
) -> Result<()> {
    let span = Span::UNDEFINED;
    let vec4 = module.types.insert(
        Type {
            name: None,
            inner: TypeInner::Vector {
                size: VectorSize::Quad,
                scalar: naga::Scalar::F32,
            },
        },
        span,
    );
    let mat4 = module.types.insert(
        Type {
            name: None,
            inner: TypeInner::Matrix {
                columns: VectorSize::Quad,
                rows: VectorSize::Quad,
                scalar: naga::Scalar::F32,
            },
        },
        span,
    );
    // The renderer's per-draw uniform, up to its color (see `Draw` in unity.wgsl).
    let member = |name: &str, ty, offset| StructMember {
        name: Some(name.into()),
        ty,
        binding: None,
        offset,
    };
    let draw_ty = module.types.insert(
        Type {
            name: Some("UnboundDraw".into()),
            inner: TypeInner::Struct {
                members: vec![
                    member("model", mat4, 0),
                    member("view", mat4, 64),
                    member("proj", mat4, 128),
                    member("color", vec4, 192),
                ],
                span: 208,
            },
        },
        span,
    );
    let draw = module.global_variables.append(
        naga::GlobalVariable {
            name: Some("unbound_draw".into()),
            space: AddressSpace::Uniform,
            binding: Some(ResourceBinding {
                group: 0,
                binding: 1,
            }),
            ty: draw_ty,
            init: None,
            memory_decorations: Default::default(),
        },
        span,
    );

    let [entry] = module.entry_points.as_mut_slice() else {
        bail!(
            "the vertex program has {} entry points",
            module.entry_points.len()
        );
    };
    let function = &mut entry.function;
    let mut color_argument = None;
    let mut used = HashMap::new();
    for (index, argument) in function.arguments.iter_mut().enumerate() {
        let Some(Binding::Location { location, .. }) = &mut argument.binding else {
            continue;
        };
        let semantic = semantics
            .get(location)
            .ok_or_else(|| anyhow!("vertex input at location {location} has no semantic"))?;
        let slot = vertex_slot(semantic)
            .ok_or_else(|| anyhow!("vertex input semantic {semantic} is not supported"))?;
        if let Some(other) = used.insert(slot, semantic.clone()) {
            bail!("vertex inputs {other} and {semantic} read the same data");
        }
        *location = slot;
        if slot == 3 {
            color_argument = Some((index as u32, argument.ty));
        }
    }

    // The color input times the draw's color, where the entry point stores it for the program.
    if let Some((index, ty)) = color_argument {
        let size = match module.types[ty].inner {
            TypeInner::Vector { size, .. } => size,
            _ => bail!("the COLOR input is not a vector"),
        };
        let argument = function
            .expressions
            .iter()
            .find(|(_, e)| matches!(e, Expression::FunctionArgument(i) if *i == index))
            .map(|(h, _)| h);
        if let Some(argument) = argument {
            let position = function
                .body
                .iter()
                .position(|s| matches!(s, Statement::Store { value, .. } if *value == argument));
            if let Some(position) = position {
                let e = &mut function.expressions;
                let global = e.append(Expression::GlobalVariable(draw), span);
                let access = e.append(
                    Expression::AccessIndex {
                        base: global,
                        index: 3,
                    },
                    span,
                );
                let load = e.append(Expression::Load { pointer: access }, span);
                let color = if size == VectorSize::Quad {
                    load
                } else {
                    use naga::SwizzleComponent::*;
                    e.append(
                        Expression::Swizzle {
                            size,
                            vector: load,
                            pattern: [X, Y, Z, W],
                        },
                        span,
                    )
                };
                let product = e.append(
                    Expression::Binary {
                        op: BinaryOperator::Multiply,
                        left: argument,
                        right: color,
                    },
                    span,
                );
                let emit = Statement::Emit(naga::Range::new_from_bounds(access, product));
                let Statement::Store { pointer, .. } = function.body[position].clone() else {
                    unreachable!()
                };
                function.body.splice(
                    position..position + 1,
                    naga::Block::from_vec(vec![
                        emit,
                        Statement::Store {
                            pointer,
                            value: product,
                        },
                    ]),
                );
            }
        }
    }

    if clip == ClipSpace::Renderer {
        return Ok(());
    }
    // Depth from OpenGL's [-w, w] to [0, w], right after naga's y flip (`p.y = -p.y`).
    let flip = function.body.iter().position(|s| {
        let Statement::Store { value, .. } = s else {
            return false;
        };
        matches!(
            function.expressions[*value],
            Expression::Unary {
                op: naga::UnaryOperator::Negate,
                ..
            }
        )
    });
    let Some(flip) = flip else {
        bail!("the vertex program writes no SV_POSITION");
    };
    let Statement::Store { pointer, .. } = function.body[flip].clone() else {
        unreachable!()
    };
    let Expression::AccessIndex {
        base: position,
        index: 1,
    } = function.expressions[pointer]
    else {
        bail!("unexpected SV_POSITION store");
    };
    let e = &mut function.expressions;
    let half = e.append(Expression::Literal(Literal::F32(0.5)), span);
    let z = e.append(
        Expression::AccessIndex {
            base: position,
            index: 2,
        },
        span,
    );
    let w = e.append(
        Expression::AccessIndex {
            base: position,
            index: 3,
        },
        span,
    );
    let z_value = e.append(Expression::Load { pointer: z }, span);
    let w_value = e.append(Expression::Load { pointer: w }, span);
    let z_half = e.append(
        Expression::Binary {
            op: BinaryOperator::Multiply,
            left: z_value,
            right: half,
        },
        span,
    );
    let w_half = e.append(
        Expression::Binary {
            op: BinaryOperator::Multiply,
            left: w_value,
            right: half,
        },
        span,
    );
    let sum = e.append(
        Expression::Binary {
            op: BinaryOperator::Add,
            left: z_half,
            right: w_half,
        },
        span,
    );
    function.body.splice(
        flip + 1..flip + 1,
        naga::Block::from_vec(vec![
            Statement::Emit(naga::Range::new_from_bounds(z, sum)),
            Statement::Store {
                pointer: z,
                value: sum,
            },
        ]),
    );
    Ok(())
}

/// Integer varyings (vertex outputs and fragment inputs at locations) interpolate flat, as HLSL
/// defines them (`uint primitiveID : TEXCOORD2;` in Unity's UnityCustomRenderTexture.cginc);
/// glslang leaves them unqualified and naga requires the qualifier. A program that had such a
/// varying failed validation before, so no program that compiled changes.
pub(super) fn flat_integer_varyings(module: &mut Module, stage: naga::ShaderStage) {
    let integer = |types: &naga::UniqueArena<Type>, ty: Handle<Type>| match types[ty].inner {
        TypeInner::Scalar(s) | TypeInner::Vector { scalar: s, .. } => {
            matches!(s.kind, naga::ScalarKind::Sint | naga::ScalarKind::Uint)
        }
        _ => false,
    };
    let flatten = |binding: &mut Option<Binding>| {
        if let Some(Binding::Location {
            interpolation,
            sampling,
            ..
        }) = binding
            && *interpolation != Some(naga::Interpolation::Flat)
        {
            *interpolation = Some(naga::Interpolation::Flat);
            *sampling = None;
        }
    };
    let mut structs = Vec::new();
    for e in 0..module.entry_points.len() {
        if module.entry_points[e].stage != stage {
            continue;
        }
        let function = &module.entry_points[e].function;
        // The varyings: a vertex program's result, a fragment program's arguments.
        let count = match stage {
            naga::ShaderStage::Vertex => usize::from(function.result.is_some()),
            naga::ShaderStage::Fragment => function.arguments.len(),
            _ => 0,
        };
        for i in 0..count {
            let function = &mut module.entry_points[e].function;
            let (ty, binding) = match stage {
                naga::ShaderStage::Vertex => {
                    let result = function.result.as_mut().unwrap();
                    (result.ty, &mut result.binding)
                }
                _ => {
                    let argument = &mut function.arguments[i];
                    (argument.ty, &mut argument.binding)
                }
            };
            match module.types[ty].inner {
                TypeInner::Struct { .. } => {
                    if !structs.contains(&ty) {
                        structs.push(ty);
                    }
                }
                _ if integer(&module.types, ty) => flatten(binding),
                _ => {}
            }
        }
    }
    for ty in structs {
        let TypeInner::Struct { members, span } = &module.types[ty].inner else {
            continue;
        };
        let (mut members, span) = (members.clone(), *span);
        let mut changed = false;
        for m in members.iter_mut() {
            if integer(&module.types, m.ty) {
                let before = m.binding.clone();
                flatten(&mut m.binding);
                changed |= before != m.binding;
            }
        }
        if changed {
            module.types.replace(
                ty,
                Type {
                    name: module.types[ty].name.clone(),
                    inner: TypeInner::Struct { members, span },
                },
            );
        }
    }
}

/// How many render targets the fragment program writes (its outputs at locations).
pub(super) fn fragment_targets(module: &Module) -> u32 {
    let location = |b: &Option<Binding>| matches!(b, Some(Binding::Location { .. }));
    module
        .entry_points
        .iter()
        .filter(|e| e.stage == naga::ShaderStage::Fragment)
        .filter_map(|e| e.function.result.as_ref())
        .map(|r| match &module.types[r.ty].inner {
            TypeInner::Struct { members, .. } => {
                members.iter().filter(|m| location(&m.binding)).count() as u32
            }
            _ => u32::from(location(&r.binding)),
        })
        .max()
        .unwrap_or(0)
}

/// What a fragment entry's wrapper does with one output of the program.
#[derive(Clone, Copy, PartialEq)]
enum Rewrap {
    Keep,
    /// A scalar or a short vector (its scalar and width): four components, the missing ones 0.
    Pad(naga::Scalar, u32),
    Drop,
}

/// Replaces each fragment entry by one that calls the program's (kept as an ordinary function
/// named `<entry><suffix>`) and returns its outputs as `plan` says for each (its binding and
/// type). An entry whose outputs are all kept stays as it is.
fn rewrap_fragment_outputs(
    module: &mut Module,
    suffix: &str,
    plan: impl Fn(&Module, &Option<Binding>, Handle<Type>) -> Rewrap,
) {
    for e in 0..module.entry_points.len() {
        if module.entry_points[e].stage != naga::ShaderStage::Fragment {
            continue;
        }
        let Some(result) = module.entry_points[e].function.result.clone() else {
            continue;
        };
        let members: Option<Vec<StructMember>> = match &module.types[result.ty].inner {
            TypeInner::Struct { members, .. } => Some(members.clone()),
            _ => None,
        };
        let plans: Vec<Rewrap> = match &members {
            Some(ms) => ms.iter().map(|m| plan(module, &m.binding, m.ty)).collect(),
            None => vec![plan(module, &result.binding, result.ty)],
        };
        if plans.iter().all(|p| *p == Rewrap::Keep) {
            continue;
        }
        let vec4 = |module: &mut Module, scalar: naga::Scalar| {
            module.types.insert(
                Type {
                    name: None,
                    inner: TypeInner::Vector {
                        size: VectorSize::Quad,
                        scalar,
                    },
                },
                Span::UNDEFINED,
            )
        };
        // The original body as an ordinary function.
        let mut inner = module.entry_points[e].function.clone();
        for a in inner.arguments.iter_mut() {
            a.binding = None;
        }
        if let Some(r) = inner.result.as_mut() {
            r.binding = None;
        }
        inner.name = Some(format!("{}{suffix}", module.entry_points[e].name));
        let arguments = module.entry_points[e].function.arguments.clone();
        let inner = module.functions.append(inner, Span::UNDEFINED);
        // The result with its outputs as planned: none when all are dropped.
        let new_result = match &members {
            Some(ms) => {
                let mut kept = Vec::new();
                for (m, plan) in ms.iter().zip(&plans) {
                    let ty = match plan {
                        Rewrap::Drop => continue,
                        Rewrap::Pad(scalar, _) => vec4(module, *scalar),
                        Rewrap::Keep => m.ty,
                    };
                    kept.push(StructMember {
                        name: m.name.clone(),
                        ty,
                        binding: m.binding.clone(),
                        offset: 16 * kept.len() as u32,
                    });
                }
                let span = 16 * kept.len() as u32;
                (!kept.is_empty()).then(|| naga::FunctionResult {
                    ty: module.types.insert(
                        Type {
                            name: Some("UnboundFragmentOutput".into()),
                            inner: TypeInner::Struct {
                                members: kept,
                                span,
                            },
                        },
                        Span::UNDEFINED,
                    ),
                    binding: None,
                })
            }
            None => match plans[0] {
                Rewrap::Drop => None,
                Rewrap::Pad(scalar, _) => Some(naga::FunctionResult {
                    ty: vec4(module, scalar),
                    binding: result.binding.clone(),
                }),
                Rewrap::Keep => Some(result.clone()),
            },
        };
        let mut f = naga::Function {
            name: Some(module.entry_points[e].name.clone()),
            arguments,
            result: new_result.clone(),
            ..Default::default()
        };
        let args: Vec<Handle<Expression>> = (0..f.arguments.len() as u32)
            .map(|i| {
                f.expressions
                    .append(Expression::FunctionArgument(i), Span::UNDEFINED)
            })
            .collect();
        let zeros: Vec<Option<Handle<Expression>>> = plans
            .iter()
            .map(|p| match p {
                Rewrap::Pad(scalar, _) => {
                    let literal = match scalar.kind {
                        naga::ScalarKind::Sint => Literal::I32(0),
                        naga::ScalarKind::Uint => Literal::U32(0),
                        _ => Literal::F32(0.0),
                    };
                    Some(
                        f.expressions
                            .append(Expression::Literal(literal), Span::UNDEFINED),
                    )
                }
                _ => None,
            })
            .collect();
        let call = f
            .expressions
            .append(Expression::CallResult(inner), Span::UNDEFINED);
        f.body.push(
            Statement::Call {
                function: inner,
                arguments: args,
                result: Some(call),
            },
            Span::UNDEFINED,
        );
        let start = f.expressions.len();
        let mut parts = Vec::new();
        for (i, p) in plans.iter().enumerate() {
            if *p == Rewrap::Drop {
                continue;
            }
            let value = if members.is_some() {
                f.expressions.append(
                    Expression::AccessIndex {
                        base: call,
                        index: i as u32,
                    },
                    Span::UNDEFINED,
                )
            } else {
                call
            };
            let value = match (p, zeros[i]) {
                (Rewrap::Pad(scalar, n), Some(z)) => {
                    let mut components = vec![value];
                    components.extend(std::iter::repeat_n(z, (4 - n) as usize));
                    let ty = vec4(module, *scalar);
                    f.expressions
                        .append(Expression::Compose { ty, components }, Span::UNDEFINED)
                }
                _ => value,
            };
            parts.push(value);
        }
        let value = new_result.map(|r| match members.is_some() {
            true => f.expressions.append(
                Expression::Compose {
                    ty: r.ty,
                    components: parts,
                },
                Span::UNDEFINED,
            ),
            false => parts[0],
        });
        let end = f.expressions.len();
        if end > start {
            f.body.push(
                Statement::Emit(f.expressions.range_from(start)),
                Span::UNDEFINED,
            );
        }
        f.body.push(Statement::Return { value }, Span::UNDEFINED);
        module.entry_points[e].function = f;
    }
}

/// Color outputs of fewer than four components are widened with zeros (Unity writes them into
/// any target, the missing channels undefined; wgpu wants the target's four).
pub(super) fn pad_fragment_outputs(module: &mut Module) {
    rewrap_fragment_outputs(module, "_unpadded", |module, binding, ty| {
        let short = match module.types[ty].inner {
            TypeInner::Scalar(s) => Some((s, 1)),
            TypeInner::Vector { size, scalar } if (size as u32) < 4 => Some((scalar, size as u32)),
            _ => None,
        };
        match (binding, short) {
            (Some(Binding::Location { .. }), Some((scalar, width))) => Rewrap::Pad(scalar, width),
            _ => Rewrap::Keep,
        }
    });
}

/// A fitted fragment program (its WGSL) without its depth output, and its entry point: None
/// for a program that writes no depth.
pub(crate) fn without_depth_output(wgsl: &str) -> Result<Option<(String, String)>> {
    let mut module = naga::front::wgsl::parse_str(wgsl)
        .map_err(|e| anyhow!("reading the WGSL: {}", e.emit_to_string(wgsl)))?;
    let depth = |binding: &Option<Binding>| {
        matches!(binding, Some(Binding::BuiltIn(naga::BuiltIn::FragDepth)))
    };
    let writes = module.entry_points.iter().any(|e| {
        e.stage == naga::ShaderStage::Fragment
            && e.function
                .result
                .as_ref()
                .is_some_and(|r| match &module.types[r.ty].inner {
                    TypeInner::Struct { members, .. } => members.iter().any(|m| depth(&m.binding)),
                    _ => depth(&r.binding),
                })
    });
    if !writes {
        return Ok(None);
    }
    rewrap_fragment_outputs(&mut module, "_with_depth", |_, binding, _| {
        match depth(binding) {
            true => Rewrap::Drop,
            false => Rewrap::Keep,
        }
    });
    super::lower_nonfloat_vector_selects(&mut module);
    super::order_types(&mut module);
    let (wgsl, entry) = to_wgsl_with_entry(&module, naga::ShaderStage::Fragment)?;
    Ok(Some((wgsl, entry)))
}
