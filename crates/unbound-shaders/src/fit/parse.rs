use super::spirv_atomics::lower_atomic_vectors;
use super::spirv_storage::pack_storage_vectors;
use crate::spirv::{self, dim, op as spv_op, storage_class};
use anyhow::{Context, Result, anyhow};
use naga::{BinaryOperator, Expression, Handle, Literal, Module, Statement, TypeInner};
use std::collections::{HashMap, HashSet};

/// Declares the integer `vec2`s that naga's SPIR-V reader looks up for the texel coordinate of a
/// 2D array image when it splits the array layer off an integer coordinate (`Load`, `RW` reads
/// and writes): it declares only the float one itself and panics when a program builds that
/// coordinate from scalars, so that no integer `vec2` of the coordinate's sign exists
/// (`_Array.Load(int4(x, 0, (int)_Layer, 0))`). Other arrayed images split a scalar off (1D) or
/// take float coordinates only (cube). A module without 2D arrays is returned as it is; in one
/// with them, the new types can renumber naga's names of the unnamed types after them.
pub(super) fn image_coordinate_vectors(words: &[u32]) -> Result<Vec<u32>> {
    let mut array_2d = false;
    let mut integers = Vec::new();
    let mut vectors = std::collections::HashSet::new();
    for inst in spirv::iter_instructions(words)? {
        let inst = inst?;
        let i = inst.slice();
        let count = inst.len();
        match inst.op() {
            spv_op::TYPE_INT if count == 4 && i[2] == 32 => integers.push(i[1]),
            spv_op::TYPE_VECTOR if count == 4 && i[3] == 2 => {
                vectors.insert(i[2]);
            }
            spv_op::TYPE_IMAGE if count >= 9 && i[3] == dim::DIM_2D && i[5] != 0 => array_2d = true,
            _ => {}
        }
    }
    integers.retain(|int| !vectors.contains(int));
    if !array_2d || integers.is_empty() {
        return Ok(words.to_vec());
    }
    let mut out = spirv::ModuleBuilder::from_header(words, 4 * integers.len())?;
    for inst in spirv::iter_instructions(words)? {
        let inst = inst?;
        let i = inst.slice();
        out.push_raw(i);
        if inst.op() == spv_op::TYPE_INT && integers.contains(&i[1]) {
            let id = out.fresh_id();
            out.push_op(spv_op::TYPE_VECTOR, &[id, i[1], 2]);
        }
    }
    Ok(out.finish())
}

/// Strips redundant `OpSwitch` target pairs whose branch target equals the switch's `default`
/// label (e.g. HLSL `default: case 0:`). Naga 30.0.1's SPIR-V frontend assigns each explicit case
/// a fresh body and skips mapping its label when `default_id` already claimed it, leaving the
/// case empty so it falls through into the following case instead of executing `default`.
/// Removing `(literal, default_label)` pairs is semantically identical in SPIR-V and avoids the
/// miscompilation.
fn strip_redundant_switch_default_cases(words: &[u32]) -> Result<Vec<u32>> {
    let mut int64_types = std::collections::HashSet::new();
    let mut val_int64 = std::collections::HashSet::new();
    let mut any_redundant = false;
    for parsed in spirv::iter_instructions(words)? {
        let parsed = parsed?;
        let inst = parsed.slice();
        let count = parsed.len();
        let op = parsed.op();
        if op == spv_op::TYPE_INT && count >= 3 && inst[2] == 64 {
            int64_types.insert(inst[1]);
        } else if !matches!(op, 5 | 6 | 19..=40 | 71 | 72 | 332 | 5632 | 5633)
            && count >= 3
            && int64_types.contains(&inst[1])
        {
            val_int64.insert(inst[2]);
        } else if op == spv_op::SWITCH
            && count >= 5
            && !val_int64.contains(&inst[1])
            && (count - 3).is_multiple_of(2)
        {
            let default_label = inst[2];
            if inst[3..].chunks_exact(2).any(|p| p[1] == default_label) {
                any_redundant = true;
            }
        }
    }
    if !any_redundant {
        return Ok(words.to_vec());
    }
    let mut out = spirv::ModuleBuilder::from_header(words, 0)?;
    for parsed in spirv::iter_instructions(words)? {
        let parsed = parsed?;
        let inst = parsed.slice();
        let count = parsed.len();
        if parsed.op() == spv_op::SWITCH
            && count >= 5
            && !val_int64.contains(&inst[1])
            && (count - 3).is_multiple_of(2)
        {
            let default_label = inst[2];
            let words_out = out.words_mut();
            let header_at = words_out.len();
            words_out.push(0);
            words_out.push(inst[1]);
            words_out.push(default_label);
            for pair in inst[3..].chunks_exact(2) {
                if pair[1] != default_label {
                    words_out.push(pair[0]);
                    words_out.push(pair[1]);
                }
            }
            let new_count = words_out.len() - header_at;
            words_out[header_at] = spirv::encode_header(new_count, spv_op::SWITCH);
        } else {
            out.push_raw(inst);
        }
    }
    Ok(out.finish())
}

/// How the device's clip space becomes the renderer's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipSpace {
    /// OpenGL's: y negated (targets stored bottom-up) and depth remapped from [-w, w].
    OpenGl,
    /// The renderer's own (y up, depth from 0 to w): Vulkan's as Unity's projection uses it.
    Renderer,
}

impl ClipSpace {
    pub(crate) fn of(conventions: unbound_graphics::Conventions) -> Self {
        if conventions.clip_depth_zero_to_one {
            ClipSpace::Renderer
        } else {
            ClipSpace::OpenGl
        }
    }
}

/// Float constants that are not a number (`asfloat(~0u)`: the Visual Effect Graph's vertex
/// programs put one in the clip position of a particle they do not draw), which glslang folds
/// into constants and WGSL cannot hold, are made where they are used instead: each function
/// that uses one keeps its bits in a variable and casts what it loads from it. The uses known
/// to take a value are replaced (stores, constructions, selections, merges of branches,
/// arithmetic, calls, returns). The constant itself stays declared: read into a module, one
/// that nothing uses any more is dropped with the module's other unused constants
/// ([`parse`]), and one still used another way is reported by the validator.
///
/// A float zero that divides (`x / 0.0`: the Visual Effect Graph writes a volume factor over
/// a thickness that a graph's constants make zero) is made the same way where it divides:
/// glslang keeps such a quotient of constants as it is written, and WGSL refuses one it can
/// evaluate to no number. Only a scalar divisor is; a vector of zeros stays as it is.
fn runtime_nans(words: &[u32]) -> Result<Vec<u32>> {
    /// The place of OpFDiv's divisor among its words.
    const FDIV_DIVISOR: usize = 4;
    let list = spirv::instructions(words)?;
    let op = |at: usize| spirv::opcode(words[at]);
    let mut floats = HashSet::new();
    let (mut uint, mut pointer) = (None, None);
    // The constants: id → (its float type, its bits). A NaN is made at run time wherever it
    // is a value, a zero where it divides.
    let mut made_constants: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut zeros: HashSet<u32> = HashSet::new();
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        match op(at) {
            spv_op::TYPE_FLOAT if inst[2] == 32 => {
                floats.insert(inst[1]);
            }
            spv_op::TYPE_INT if inst[2] == 32 && inst[3] == 0 => uint = Some(inst[1]),
            spv_op::TYPE_POINTER if inst[2] == storage_class::FUNCTION && Some(inst[3]) == uint => {
                pointer = Some(inst[1])
            }
            spv_op::CONSTANT if count == 4 && floats.contains(&inst[1]) => {
                if f32::from_bits(inst[3]).is_nan() {
                    made_constants.insert(inst[2], (inst[1], inst[3]));
                } else if f32::from_bits(inst[3]) == 0.0 {
                    made_constants.insert(inst[2], (inst[1], inst[3]));
                    zeros.insert(inst[2]);
                }
            }
            _ => {}
        }
    }
    if made_constants.is_empty() {
        return Ok(words.to_vec());
    }
    // The operands of an instruction that are values (never literals), by its opcode: the
    // first, one past the last, and the step from one to the next.
    let values = |code: u32, count: usize| -> std::iter::StepBy<std::ops::Range<usize>> {
        let (operands, step) = match code {
            // OpStore's object, OpReturnValue's value, OpCompositeInsert's object.
            spv_op::STORE => (2..3, 1),
            spv_op::RETURN_VALUE => (1..2, 1),
            spv_op::COMPOSITE_INSERT => (3..4, 1),
            // OpCompositeConstruct's constituents, OpFunctionCall's arguments, OpExtInst's.
            spv_op::COMPOSITE_CONSTRUCT => (3..count, 1),
            spv_op::FUNCTION_CALL => (4..count, 1),
            spv_op::EXT_INST => (5..count, 1),
            // OpSelect's two objects; negation, arithmetic and comparisons of floats.
            spv_op::SELECT => (4..6, 1),
            126 | 127 => (3..4, 1),
            129 | 131 | 133 | spv_op::F_DIV | 141 | 142 | 143 | 180..=191 => (3..5, 1),
            // OpPhi's values, each followed by the block it comes from.
            spv_op::PHI => (3..count, 2),
            _ => (0..0, 1),
        };
        operands.step_by(step)
    };
    // Whether the constant, as that operand of an instruction, is made at run time.
    let at_run_time = |code: u32, operand: usize, id: u32| -> bool {
        made_constants.contains_key(&id)
            && (!zeros.contains(&id) || (code == spv_op::F_DIV && operand == FDIV_DIVISOR))
    };
    // Each function's instructions, and the constants its body uses as values (in the order
    // first used).
    let mut functions: Vec<(usize, usize, Vec<u32>)> = Vec::new();
    let mut k = 0;
    while k < list.len() {
        if op(list[k].0) != spv_op::FUNCTION {
            k += 1;
            continue;
        }
        let end = (k..list.len())
            .find(|&e| op(list[e].0) == spv_op::FUNCTION_END)
            .context("a function without its end")?;
        let mut used = Vec::new();
        for &(at, count) in &list[k..end] {
            for operand in values(op(at), count) {
                let id = words[at + operand];
                if at_run_time(op(at), operand, id) && !used.contains(&id) {
                    used.push(id);
                }
            }
        }
        functions.push((k, end, used));
        k = end + 1;
    }
    if functions.iter().all(|(_, _, used)| used.is_empty()) {
        return Ok(words.to_vec());
    }
    let mut out = spirv::ModuleBuilder::from_header(words, 32)?;
    let first = functions[0].0;
    for &(at, count) in &list[..first] {
        out.push_raw(&words[at..at + count]);
    }
    // Before the first function (types and constants end there): the types the variables
    // need, where the module has none, and each used constant's bits.
    let uint_type = uint.unwrap_or_else(|| {
        let id = out.fresh_id();
        out.push_op(spv_op::TYPE_INT, &[id, 32, 0]);
        id
    });
    let pointer_type = pointer.unwrap_or_else(|| {
        let id = out.fresh_id();
        out.push_op(
            spv_op::TYPE_POINTER,
            &[id, storage_class::FUNCTION, uint_type],
        );
        id
    });
    let mut declared: HashMap<u32, u32> = HashMap::new();
    for (_, _, used) in &functions {
        for &id in used {
            declared.entry(id).or_insert_with(|| {
                let bits = out.fresh_id();
                out.push_op(spv_op::CONSTANT, &[uint_type, bits, made_constants[&id].1]);
                bits
            });
        }
    }
    for &(k, end, ref used) in &functions {
        if used.is_empty() {
            for &(at, count) in &list[k..=end] {
                out.push_raw(&words[at..at + count]);
            }
            continue;
        }
        let label = (k..end)
            .find(|&e| op(list[e].0) == spv_op::LABEL)
            .context("a function without a block")?;
        // A block's variables come first: ours after the label, the casts after the last
        // one. The first block dominates every use, a merge of branches included.
        let body = (label + 1..end)
            .find(|&e| op(list[e].0) != spv_op::VARIABLE)
            .unwrap_or(end);
        let variables: Vec<u32> = used.iter().map(|_| out.fresh_id()).collect();
        let mut made: HashMap<u32, u32> = HashMap::new();
        for (e, &(at, count)) in list.iter().enumerate().take(end + 1).skip(k) {
            if e == body {
                for (&id, &variable) in used.iter().zip(&variables) {
                    let (loaded, value) = (out.fresh_id(), out.fresh_id());
                    out.push_op(spv_op::LOAD, &[uint_type, loaded, variable]);
                    out.push_op(spv_op::BITCAST, &[made_constants[&id].0, value, loaded]);
                    made.insert(id, value);
                }
            }
            let start = out.len();
            out.push_raw(&words[at..at + count]);
            for operand in values(op(at), count) {
                let id = out.words_mut()[start + operand];
                if let Some(&value) = made.get(&id).filter(|_| at_run_time(op(at), operand, id)) {
                    out.words_mut()[start + operand] = value;
                }
            }
            if e == label {
                for (&id, &variable) in used.iter().zip(&variables) {
                    out.push_op(
                        spv_op::VARIABLE,
                        &[
                            pointer_type,
                            variable,
                            storage_class::FUNCTION,
                            declared[&id],
                        ],
                    );
                }
            }
        }
    }
    // What follows the last function (nothing, in a module glslang writes).
    let last = functions[functions.len() - 1].1;
    for &(at, count) in &list[last + 1..] {
        out.push_raw(&words[at..at + count]);
    }
    Ok(out.finish())
}

/// Widens 2- and 3-channel SPIR-V `OpImageWrite` texel values (`vec2`, `vec3`) to 4-channel
/// vectors by replicating channel `x` (`v.xyxx`, `v.xyzx`), matching Unity 6000.0.71f1's measured
/// behavior on both OpenGL Core and Vulkan in both fragment and compute programs
/// (`tests/projects/uavtextures`). Scalar `OpImageWrite` values are already splatted to `v.xxxx`
/// by naga's SPIR-V frontend, whereas naga's `parse_image_write` otherwise replicates the last
/// component (`v.xyyy` / `v.xyzz`) for `vec2` and `vec3`.
fn widen_image_writes(words: &[u32]) -> Result<Vec<u32>> {
    // vec2/vec3 type_id -> (scalar_id, count)
    let mut vec23: HashMap<u32, (u32, u32)> = HashMap::new();
    // scalar_id -> existing vec4 type_id
    let mut vec4_for: HashMap<u32, u32> = HashMap::new();
    // value_id -> vec2/vec3 type_id
    let mut val_vec23: HashMap<u32, u32> = HashMap::new();
    let mut any_write = false;
    for parsed in spirv::iter_instructions(words)? {
        let parsed = parsed?;
        let i = parsed.slice();
        let op = parsed.op();
        if op == spv_op::TYPE_VECTOR && i.len() == 4 {
            match i[3] {
                2 | 3 => {
                    vec23.insert(i[1], (i[2], i[3]));
                }
                4 => {
                    vec4_for.insert(i[2], i[1]);
                }
                _ => {}
            }
            continue;
        }
        if op == spv_op::IMAGE_WRITE && i.len() >= 4 {
            if val_vec23.contains_key(&i[3]) {
                any_write = true;
            }
            continue;
        }
        if !matches!(op, 5 | 6 | 19..=40 | 71 | 72 | 332 | 5632 | 5633)
            && i.len() >= 3
            && vec23.contains_key(&i[1])
        {
            val_vec23.insert(i[2], i[1]);
        }
    }
    if !any_write {
        return Ok(words.to_vec());
    }
    let mut out = spirv::ModuleBuilder::from_header(words, 32)?;
    // Ensure a vec4 type exists for every scalar kind used by a widened OpImageWrite.
    let mut new_vec4: HashMap<u32, u32> = HashMap::new();
    for parsed in spirv::iter_instructions(words)? {
        let parsed = parsed?;
        let i = parsed.slice();
        if parsed.op() == spv_op::IMAGE_WRITE
            && i.len() >= 4
            && let Some(&vty) = val_vec23.get(&i[3])
        {
            let scalar = vec23[&vty].0;
            if !vec4_for.contains_key(&scalar) && !new_vec4.contains_key(&scalar) {
                let id = out.fresh_id();
                vec4_for.insert(scalar, id);
                new_vec4.insert(scalar, id);
            }
        }
    }
    for parsed in spirv::iter_instructions(words)? {
        let parsed = parsed?;
        let i = parsed.slice();
        let op = parsed.op();
        if (op == spv_op::TYPE_INT || op == spv_op::TYPE_FLOAT)
            && i.len() >= 3
            && let Some(&v4) = new_vec4.get(&i[1])
        {
            out.push_raw(i);
            out.push_op(spv_op::TYPE_VECTOR, &[v4, i[1], 4]);
            continue;
        }
        if op == spv_op::IMAGE_WRITE
            && i.len() >= 4
            && let Some(&vty) = val_vec23.get(&i[3])
        {
            let (scalar, count) = vec23[&vty];
            let v4 = vec4_for[&scalar];
            let widened = out.fresh_id();
            let third = if count == 3 { 2 } else { 0 };
            // OpVectorShuffle (79): vec4(v.x, v.y, v.x, v.x) or vec4(v.x, v.y, v.z, v.x)
            out.push_op(
                spv_op::VECTOR_SHUFFLE,
                &[v4, widened, i[3], i[3], 0, 1, third, 0],
            );
            out.push_patched(i, 3, widened);
            continue;
        }
        out.push_raw(i);
    }
    Ok(out.finish())
}

pub(super) fn run_spv_parser_guarded<F>(f: F) -> Result<Module>
where
    F: FnOnce() -> std::result::Result<Module, naga::front::spv::Error> + std::panic::UnwindSafe,
{
    std::panic::catch_unwind(f)
        .map_err(|payload| {
            let msg = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("unknown panic");
            anyhow!("reading SPIR-V: naga parser panicked: {msg}")
        })?
        .map_err(|e| anyhow!("reading SPIR-V: {e:?}"))
}

/// Rewrites `GLSL.std.450 SmoothStep(edge0, edge1, x)` to HLSL's explicit Hermite formula:
/// `t = clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0); result = t * t * (3.0 - 2.0 * t)`.
///
/// HLSL/Cg `smoothstep(min, max, x)` is well-defined for inverted edges (`edge0 > edge1`,
/// e.g. Toony Colors Pro specular `smoothstep(size + smooth, size - smooth, 1 - ndh)`), whereas
/// WGSL/MSL/GLSL `smoothstep` declares `edge0 >= edge1` undefined behavior and Apple Metal's
/// `metal::smoothstep` evaluates inverted edges to garbage/zero. Lowering in SPIR-V covers
/// graphics and compute shaders uniformly without needing naga IR emit-range surgery.
fn lower_hlsl_smoothstep(words: &[u32]) -> Result<Vec<u32>> {
    const GLSL_STD_450_FCLAMP: u32 = 43;
    const GLSL_STD_450_SMOOTHSTEP: u32 = 49;

    let mut glsl_ext_id: Option<u32> = None;
    let mut float_types: HashMap<u32, u32> = HashMap::new(); // type_id -> bit width
    let mut vec_types: HashMap<u32, (u32, u32)> = HashMap::new(); // type_id -> (elem_type_id, count)
    let mut used_types: HashSet<u32> = HashSet::new();

    for parsed in spirv::iter_instructions(words)? {
        let parsed = parsed?;
        let i = parsed.slice();
        match parsed.op() {
            spv_op::EXT_INST_IMPORT if i.len() >= 3 => {
                if spirv::decode_string(&i[2..]) == "GLSL.std.450" {
                    glsl_ext_id = Some(i[1]);
                }
            }
            spv_op::TYPE_FLOAT if i.len() >= 3 => {
                float_types.insert(i[1], i[2]);
            }
            spv_op::TYPE_VECTOR if i.len() >= 4 => {
                vec_types.insert(i[1], (i[2], i[3]));
            }
            spv_op::EXT_INST
                if i.len() >= 8 && glsl_ext_id == Some(i[3]) && i[4] == GLSL_STD_450_SMOOTHSTEP =>
            {
                let ty = i[1];
                let width = float_types.get(&ty).copied().or_else(|| {
                    vec_types
                        .get(&ty)
                        .and_then(|(s, _)| float_types.get(s).copied())
                });
                if width == Some(32) {
                    used_types.insert(ty);
                }
            }
            _ => {}
        }
    }

    let Some(ext_id) = glsl_ext_id else {
        return Ok(words.to_vec());
    };
    if used_types.is_empty() {
        return Ok(words.to_vec());
    }

    let mut out = spirv::ModuleBuilder::from_header(words, 64)?;
    // Determine which f32 scalar type IDs need scalar constants (0, 1, 2, 3) and which vector
    // types need composite constants.
    let mut scalar_consts: HashMap<u32, [u32; 4]> = HashMap::new();
    let mut type_consts: HashMap<u32, [u32; 4]> = HashMap::new();
    let mut sorted_types: Vec<u32> = used_types.into_iter().collect();
    sorted_types.sort_unstable();
    for ty in sorted_types {
        if let Some(&(scalar_ty, _)) = vec_types.get(&ty) {
            let _ = *scalar_consts.entry(scalar_ty).or_insert_with(|| {
                [
                    out.fresh_id(),
                    out.fresh_id(),
                    out.fresh_id(),
                    out.fresh_id(),
                ]
            });
            type_consts.insert(
                ty,
                [
                    out.fresh_id(),
                    out.fresh_id(),
                    out.fresh_id(),
                    out.fresh_id(),
                ],
            );
        } else {
            let ids = *scalar_consts.entry(ty).or_insert_with(|| {
                [
                    out.fresh_id(),
                    out.fresh_id(),
                    out.fresh_id(),
                    out.fresh_id(),
                ]
            });
            type_consts.insert(ty, ids);
        }
    }

    // Emit constants right after the defining OpTypeFloat / OpTypeVector so every constant is
    // declared in the global types-and-constants section before any function body.
    let mut emitted_scalars: HashSet<u32> = HashSet::new();
    for parsed in spirv::iter_instructions(words)? {
        let parsed = parsed?;
        let i = parsed.slice();
        let op = parsed.op();
        if op == spv_op::TYPE_FLOAT
            && i.len() >= 3
            && let Some(&[c0, c1, c2, c3]) = scalar_consts.get(&i[1])
            && emitted_scalars.insert(i[1])
        {
            out.push_raw(i);
            let ty = i[1];
            out.push_op(spv_op::CONSTANT, &[ty, c0, 0.0f32.to_bits()]);
            out.push_op(spv_op::CONSTANT, &[ty, c1, 1.0f32.to_bits()]);
            out.push_op(spv_op::CONSTANT, &[ty, c2, 2.0f32.to_bits()]);
            out.push_op(spv_op::CONSTANT, &[ty, c3, 3.0f32.to_bits()]);
            continue;
        }
        if op == spv_op::TYPE_VECTOR
            && i.len() >= 4
            && let Some(&[v0, v1, v2, v3]) = type_consts.get(&i[1])
            && let Some(&(scalar_ty, count)) = vec_types.get(&i[1])
            && let Some(&[s0, s1, s2, s3]) = scalar_consts.get(&scalar_ty)
        {
            out.push_raw(i);
            let ty = i[1];
            let count = count as usize;
            let mut ops = Vec::with_capacity(2 + count);
            for (vid, sid) in [(v0, s0), (v1, s1), (v2, s2), (v3, s3)] {
                ops.clear();
                ops.push(ty);
                ops.push(vid);
                ops.extend(std::iter::repeat_n(sid, count));
                out.push_op(spv_op::CONSTANT_COMPOSITE, &ops);
            }
            continue;
        }
        if op == spv_op::EXT_INST
            && i.len() >= 8
            && i[3] == ext_id
            && i[4] == GLSL_STD_450_SMOOTHSTEP
            && let Some(&[c0, c1, c2, c3]) = type_consts.get(&i[1])
        {
            let ty = i[1];
            let res = i[2];
            let edge0 = i[5];
            let edge1 = i[6];
            let x = i[7];
            let num = out.fresh_id();
            let den = out.fresh_id();
            let raw_t = out.fresh_id();
            let t = out.fresh_id();
            let t2 = out.fresh_id();
            let two_t = out.fresh_id();
            let three_minus_2t = out.fresh_id();
            // num = x - edge0; den = edge1 - edge0; raw_t = num / den
            out.push_op(spv_op::F_SUB, &[ty, num, x, edge0]);
            out.push_op(spv_op::F_SUB, &[ty, den, edge1, edge0]);
            out.push_op(spv_op::F_DIV, &[ty, raw_t, num, den]);
            // t = clamp(raw_t, 0.0, 1.0)
            out.push_op(
                spv_op::EXT_INST,
                &[ty, t, ext_id, GLSL_STD_450_FCLAMP, raw_t, c0, c1],
            );
            // res = (t * t) * (3.0 - 2.0 * t)
            out.push_op(spv_op::F_MUL, &[ty, t2, t, t]);
            out.push_op(spv_op::F_MUL, &[ty, two_t, c2, t]);
            out.push_op(spv_op::F_SUB, &[ty, three_minus_2t, c3, two_t]);
            out.push_op(spv_op::F_MUL, &[ty, res, t2, three_minus_2t]);
            continue;
        }
        out.push_raw(i);
    }
    Ok(out.finish())
}

/// Guards `GLSL.std.450 Pow(x, y)` against non-positive bases (`x <= 0.0`):
/// `x > 0.0 ? pow(x > 0.0 ? x : 1.0, y) : (y == 0.0 ? 1.0 : 0.0)`.
///
/// SPIR-V `GLSL.std.450 Pow`, WGSL `pow`, GLSL `pow`, and MSL `pow` declare `x < 0` and
/// `(x == 0 && y <= 0)` undefined (commonly producing `NaN`), whereas shaders written for
/// Unity frequently evaluate expressions such as `pow(dot(N, V), _RimPower)` without clamping
/// grazing or back-facing dot products. Lowering in SPIR-V keeps the exact `Pow(x, y)` result
/// for all `x > 0` while returning `0.0` (or `1.0` when `y == 0.0`) for `x <= 0` without ever
/// passing a non-positive base to `Pow`.
fn lower_hlsl_pow(words: &[u32]) -> Result<Vec<u32>> {
    const GLSL_STD_450_POW: u32 = 26;

    let mut glsl_ext_id: Option<u32> = None;
    let mut existing_bool_ty: Option<u32> = None;
    let mut float_types: HashMap<u32, u32> = HashMap::new(); // type_id -> bit width
    let mut vec_types: HashMap<u32, (u32, u32)> = HashMap::new(); // type_id -> (elem_type_id, count)
    let mut existing_bvec_types: HashMap<u32, u32> = HashMap::new(); // count -> bvec type_id
    let mut used_types: HashSet<u32> = HashSet::new();

    for parsed in spirv::iter_instructions(words)? {
        let parsed = parsed?;
        let i = parsed.slice();
        match parsed.op() {
            spv_op::EXT_INST_IMPORT if i.len() >= 3 => {
                if spirv::decode_string(&i[2..]) == "GLSL.std.450" {
                    glsl_ext_id = Some(i[1]);
                }
            }
            spv_op::TYPE_BOOL if i.len() >= 2 => {
                existing_bool_ty = Some(i[1]);
            }
            spv_op::TYPE_FLOAT if i.len() >= 3 => {
                float_types.insert(i[1], i[2]);
            }
            spv_op::TYPE_VECTOR if i.len() >= 4 => {
                vec_types.insert(i[1], (i[2], i[3]));
                if existing_bool_ty == Some(i[2]) {
                    existing_bvec_types.insert(i[3], i[1]);
                }
            }
            spv_op::EXT_INST
                if i.len() >= 7 && glsl_ext_id == Some(i[3]) && i[4] == GLSL_STD_450_POW =>
            {
                let ty = i[1];
                let width = float_types.get(&ty).copied().or_else(|| {
                    vec_types
                        .get(&ty)
                        .and_then(|(s, _)| float_types.get(s).copied())
                });
                if width == Some(32) {
                    used_types.insert(ty);
                }
            }
            _ => {}
        }
    }

    let Some(ext_id) = glsl_ext_id else {
        return Ok(words.to_vec());
    };
    if used_types.is_empty() {
        return Ok(words.to_vec());
    }

    let mut out = spirv::ModuleBuilder::from_header(words, 64)?;
    let (bool_ty, emit_bool_ty) = match existing_bool_ty {
        Some(id) => (id, false),
        None => (out.fresh_id(), true),
    };

    let mut scalar_consts: HashMap<u32, [u32; 2]> = HashMap::new();
    let mut type_consts: HashMap<u32, [u32; 2]> = HashMap::new();
    let mut cond_types: HashMap<u32, u32> = HashMap::new();
    let mut missing_bvecs: Vec<(u32, u32)> = Vec::new(); // (count, bvec_id)
    let mut bvec_by_count: HashMap<u32, u32> = existing_bvec_types;

    let mut sorted_types: Vec<u32> = used_types.into_iter().collect();
    sorted_types.sort_unstable();
    for ty in sorted_types {
        if let Some(&(scalar_ty, count)) = vec_types.get(&ty) {
            let _ = *scalar_consts
                .entry(scalar_ty)
                .or_insert_with(|| [out.fresh_id(), out.fresh_id()]);
            type_consts.insert(ty, [out.fresh_id(), out.fresh_id()]);
            let bvec_id = *bvec_by_count.entry(count).or_insert_with(|| {
                let id = out.fresh_id();
                missing_bvecs.push((count, id));
                id
            });
            cond_types.insert(ty, bvec_id);
        } else {
            let ids = *scalar_consts
                .entry(ty)
                .or_insert_with(|| [out.fresh_id(), out.fresh_id()]);
            type_consts.insert(ty, ids);
            cond_types.insert(ty, bool_ty);
        }
    }

    let mut emitted_bool_section = false;
    let mut emitted_scalars: HashSet<u32> = HashSet::new();
    for parsed in spirv::iter_instructions(words)? {
        let parsed = parsed?;
        let i = parsed.slice();
        let op = parsed.op();
        if !emit_bool_ty
            && !emitted_bool_section
            && op == spv_op::TYPE_BOOL
            && i.len() >= 2
            && i[1] == bool_ty
        {
            out.push_raw(i);
            for &(count, bvec_id) in &missing_bvecs {
                out.push_op(spv_op::TYPE_VECTOR, &[bvec_id, bool_ty, count]);
            }
            emitted_bool_section = true;
            continue;
        }
        if emit_bool_ty && !emitted_bool_section && op == spv_op::TYPE_FLOAT {
            out.push_op(spv_op::TYPE_BOOL, &[bool_ty]);
            for &(count, bvec_id) in &missing_bvecs {
                out.push_op(spv_op::TYPE_VECTOR, &[bvec_id, bool_ty, count]);
            }
            emitted_bool_section = true;
        }
        if op == spv_op::TYPE_FLOAT
            && i.len() >= 3
            && let Some(&[c0, c1]) = scalar_consts.get(&i[1])
            && emitted_scalars.insert(i[1])
        {
            out.push_raw(i);
            let ty = i[1];
            out.push_op(spv_op::CONSTANT, &[ty, c0, 0.0f32.to_bits()]);
            out.push_op(spv_op::CONSTANT, &[ty, c1, 1.0f32.to_bits()]);
            continue;
        }
        if op == spv_op::TYPE_VECTOR
            && i.len() >= 4
            && let Some(&[v0, v1]) = type_consts.get(&i[1])
            && let Some(&(scalar_ty, count)) = vec_types.get(&i[1])
            && let Some(&[s0, s1]) = scalar_consts.get(&scalar_ty)
        {
            out.push_raw(i);
            let ty = i[1];
            let count = count as usize;
            let mut ops = Vec::with_capacity(2 + count);
            for (vid, sid) in [(v0, s0), (v1, s1)] {
                ops.clear();
                ops.push(ty);
                ops.push(vid);
                ops.extend(std::iter::repeat_n(sid, count));
                out.push_op(spv_op::CONSTANT_COMPOSITE, &ops);
            }
            continue;
        }
        if op == spv_op::EXT_INST
            && i.len() >= 7
            && i[3] == ext_id
            && i[4] == GLSL_STD_450_POW
            && let Some(&[c0, c1]) = type_consts.get(&i[1])
            && let Some(&cond_ty) = cond_types.get(&i[1])
        {
            let ty = i[1];
            let res = i[2];
            let x = i[5];
            let y = i[6];
            let pos = out.fresh_id();
            let safe_x = out.fresh_id();
            let p = out.fresh_id();
            let y_zero = out.fresh_id();
            let fallback = out.fresh_id();
            out.push_op(spv_op::F_ORD_GREATER_THAN, &[cond_ty, pos, x, c0]);
            out.push_op(spv_op::SELECT, &[ty, safe_x, pos, x, c1]);
            out.push_op(
                spv_op::EXT_INST,
                &[ty, p, ext_id, GLSL_STD_450_POW, safe_x, y],
            );
            out.push_op(spv_op::F_ORD_EQUAL, &[cond_ty, y_zero, y, c0]);
            out.push_op(spv_op::SELECT, &[ty, fallback, y_zero, c1, c0]);
            out.push_op(spv_op::SELECT, &[ty, res, pos, p, fallback]);
            continue;
        }
        out.push_raw(i);
    }
    Ok(out.finish())
}

pub(crate) fn parse(words: &[u32], clip: ClipSpace) -> Result<Module> {
    let switched = strip_redundant_switch_default_cases(words)?;
    let smoothed = lower_hlsl_smoothstep(&switched)?;
    let powered = lower_hlsl_pow(&smoothed)?;
    let widened = widen_image_writes(&powered)?;
    let atomic_lowered = lower_atomic_vectors(&widened)?;
    let fitted = image_coordinate_vectors(&pack_storage_vectors(&atomic_lowered)?)?;
    let words = runtime_nans(&fitted)?;
    let made_nans = words.len() != fitted.len();
    let bytes = spirv::words_to_le_bytes(&words);
    let options = naga::front::spv::Options {
        adjust_coordinate_space: clip == ClipSpace::OpenGl,
        strict_capabilities: false,
        block_ctx_dump_prefix: None,
    };
    let mut module = run_spv_parser_guarded(std::panic::AssertUnwindSafe(|| {
        naga::front::spv::parse_u8_slice(&bytes, &options)
    }))?;
    finite_float_literals(&mut module);
    vector_logical_operators(&mut module);
    for function in module_functions(&mut module) {
        cases_that_leave(&mut function.body);
    }
    if made_nans {
        // The constants whose uses were made at run time are left without one: unused, they
        // go (declared, each would still be a literal of the module). Functions, variables
        // and named types stay as they were read.
        naga::compact::compact(&mut module, naga::compact::KeepUnused::Yes);
    }
    Ok(module)
}

/// Infinite float constants (`asfloat(0x7F800000)`, core's `FLT_INF`, STP's sign tests
/// `saturate(x * INF)`), which glslang folds into literals and WGSL cannot hold, become the
/// largest finite float of their sign: the same in comparisons with finite values and in
/// saturated products (`0 * INF` is NaN, which saturates to 0, as `0 * FLT_MAX` is); `isinf` of
/// them differs. NaN literals are made at run time before this ([`runtime_nans`]); one that is
/// still read stays (the validator reports it).
fn finite_float_literals(module: &mut Module) {
    fn finite(e: &mut Expression) {
        match e {
            Expression::Literal(Literal::F32(v)) if v.is_infinite() => {
                *v = f32::MAX.copysign(*v);
            }
            Expression::Literal(Literal::F64(v)) if v.is_infinite() => {
                *v = f64::MAX.copysign(*v);
            }
            _ => {}
        }
    }
    for (_, e) in module.global_expressions.iter_mut() {
        finite(e);
    }
    for (_, f) in module.functions.iter_mut() {
        for (_, e) in f.expressions.iter_mut() {
            finite(e);
        }
    }
    for entry in &mut module.entry_points {
        for (_, e) in entry.function.expressions.iter_mut() {
            finite(e);
        }
    }
}

/// The module's functions, its entry points' included.
fn functions(module: &Module) -> impl Iterator<Item = &naga::Function> {
    module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|e| &e.function))
}

/// [`functions`], to change.
fn module_functions(module: &mut Module) -> impl Iterator<Item = &mut naga::Function> {
    module
        .functions
        .iter_mut()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter_mut().map(|e| &mut e.function))
}

/// `||` and `&&` of bool vectors (HLSL's `any(offset == 0 || offset == size - 1)`, URP's
/// debug display), which glslang writes as SPIR-V's component-wise logical operators and naga
/// allows only on single bools, become `|` and `&`: the same values, since HLSL evaluates both
/// operands of a vector operator anyway.
fn vector_logical_operators(module: &mut Module) {
    let types = &module.types;
    let mut found: Vec<(bool, usize, Handle<Expression>)> = Vec::new();
    for (index, function) in functions(module).enumerate() {
        let context = naga::proc::ResolveContext::with_locals(
            module,
            &function.local_variables,
            &function.arguments,
        );
        // Resolved in order, as naga's typifier does, except that a vector logical operator
        // (which the typifier refuses) has its operands' type.
        let mut resolved: Vec<naga::proc::TypeResolution> = Vec::new();
        for (handle, expression) in function.expressions.iter() {
            let resolution = match *expression {
                Expression::Binary {
                    op: op @ (BinaryOperator::LogicalOr | BinaryOperator::LogicalAnd),
                    left,
                    ..
                } if resolved.get(left.index()).is_some_and(|r| {
                    matches!(
                        r.inner_with(types),
                        TypeInner::Vector { scalar, .. } if scalar.kind == naga::ScalarKind::Bool
                    )
                }) =>
                {
                    found.push((op == BinaryOperator::LogicalOr, index, handle));
                    resolved[left.index()].clone()
                }
                _ => match context.resolve(expression, |h| {
                    resolved
                        .get(h.index())
                        // An expression read before it is made: not typed, so left alone.
                        .ok_or(naga::proc::ResolveError::InvalidAccess {
                            expr: h,
                            indexed: false,
                        })
                }) {
                    Ok(resolution) => resolution,
                    // A program naga cannot type is left as it is (validation says why).
                    Err(_) => break,
                },
            };
            resolved.push(resolution);
        }
    }
    let mut functions: Vec<&mut naga::Function> = module_functions(module).collect();
    for (or, index, handle) in found {
        if let Expression::Binary { op, .. } = &mut functions[index].expressions[handle] {
            *op = match or {
                true => BinaryOperator::InclusiveOr,
                false => BinaryOperator::And,
            };
        }
    }
}

/// Switch cases marked to fall through whose code leaves the switch on every path (naga's
/// SPIR-V reader marks so a case that ends in an `if` whose branches both leave, as glslang
/// writes HLSL's `case A: case B: { if (..) return x; else return y; }` in an inlined
/// function, URP's full-screen debug views): they never reach the next case, and WGSL has no
/// way to write a case with code that falls through.
fn cases_that_leave(block: &mut naga::Block) {
    for statement in block.iter_mut() {
        match statement {
            Statement::Block(inner) => cases_that_leave(inner),
            Statement::If { accept, reject, .. } => {
                cases_that_leave(accept);
                cases_that_leave(reject);
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                cases_that_leave(body);
                cases_that_leave(continuing);
            }
            Statement::Switch { cases, .. } => {
                for case in cases.iter_mut() {
                    cases_that_leave(&mut case.body);
                    if case.fall_through && leaves(&case.body) {
                        case.fall_through = false;
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether a block's code, run to its end, leaves the switch or loop around it (or the
/// function) on every path. A nested loop or switch counts as not leaving: a `break` there
/// leaves only it.
fn leaves(block: &naga::Block) -> bool {
    match block.last() {
        Some(
            Statement::Return { .. } | Statement::Kill | Statement::Break | Statement::Continue,
        ) => true,
        Some(Statement::Block(inner)) => leaves(inner),
        Some(Statement::If { accept, reject, .. }) => leaves(accept) && leaves(reject),
        _ => false,
    }
}
