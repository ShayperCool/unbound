use crate::spirv::{self, builtin, decoration, op as spv_op, storage_class};
use anyhow::{Result, bail};
use std::collections::{BTreeSet, HashMap};

/// What glslang's SPIR-V says that naga drops: HLSL semantics of the stage's inputs, by location.
pub(crate) struct Scanned {
    pub(crate) words: Vec<u32>,
    pub(super) input_semantics: HashMap<u32, String>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Stage {
    Vertex,
    Fragment,
    Compute,
}

/// Where a fragment output with an HLSL semantic goes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum FragmentOutput {
    /// The color target of an index (`SV_Target2`, `COLOR2`).
    Color(u32),
    /// The depth (`DEPTH`, which Unity's HLSLSupport.cginc spells `SV_Depth` as).
    Depth,
}

/// The output a fragment program's output semantic (in upper case) names, by the DX9 names as
/// by the `SV_` ones: glslang numbers the DX9 ones (`COLOR1`, `DEPTH`) as it meets them, after
/// the `SV_Target`s.
fn fragment_output(semantic: &str) -> Option<FragmentOutput> {
    if matches!(semantic, "DEPTH" | "DEPTH0") {
        return Some(FragmentOutput::Depth);
    }
    let index = semantic
        .strip_prefix("SV_TARGET")
        .or_else(|| semantic.strip_prefix("COLOR"))?;
    match index {
        "" => Some(FragmentOutput::Color(0)),
        _ => index.parse().ok().map(FragmentOutput::Color),
    }
}

/// Reads the semantics (SPV_GOOGLE_hlsl_functionality1) and strips them for naga. The DX9
/// position semantic (`POSITION` on a vertex output or fragment input, which Unity accepts for
/// `SV_POSITION`) becomes the position built-in, as glslang only does for `SV_POSITION`, and a
/// fragment program's outputs go where their semantics say ([`fragment_output`]).
pub(crate) fn scan(words: &[u32], stage: Stage) -> Result<Scanned> {
    // First the facts: semantics, locations, interface variables.
    let mut semantics: HashMap<u32, String> = HashMap::new();
    let mut locations: HashMap<u32, u32> = HashMap::new();
    let mut inputs: Vec<u32> = Vec::new();
    let mut outputs: Vec<u32> = Vec::new();
    for inst in spirv::iter_instructions(words)? {
        let inst = inst?;
        let w = inst.slice();
        match inst.op() {
            spv_op::DECORATE_STRING => {
                if let Some((id, sem)) = inst.as_hlsl_semantic() {
                    semantics.insert(id, sem);
                }
            }
            spv_op::DECORATE => {
                if let Some((id, decoration::LOCATION, lits)) = inst.as_decorate()
                    && !lits.is_empty()
                {
                    locations.insert(id, lits[0]);
                }
            }
            spv_op::VARIABLE if w.len() >= 4 && w[3] == storage_class::INPUT => inputs.push(w[2]),
            spv_op::VARIABLE if w.len() >= 4 && w[3] == storage_class::OUTPUT => outputs.push(w[2]),
            _ => {}
        }
    }
    let dx9_position = |id: &u32| {
        semantics
            .get(id)
            .is_some_and(|s| s == "POSITION" || s == "POSITION0")
    };
    let positions: Vec<u32> = match stage {
        Stage::Vertex => outputs
            .iter()
            .filter(|id| dx9_position(id))
            .copied()
            .collect(),
        Stage::Fragment => inputs
            .iter()
            .filter(|id| dx9_position(id))
            .copied()
            .collect(),
        Stage::Compute => Vec::new(),
    };
    // BuiltIn Position (0) on a vertex output, FragCoord (15) on a fragment input.
    let pos_builtin = if stage == Stage::Vertex {
        builtin::POSITION
    } else {
        builtin::FRAG_COORD
    };
    let fragment_outputs: HashMap<u32, FragmentOutput> = match stage {
        Stage::Fragment => outputs
            .iter()
            .filter_map(|id| Some((*id, fragment_output(semantics.get(id)?)?)))
            .collect(),
        _ => HashMap::new(),
    };
    let mut kept = spirv::ModuleBuilder::from_header(words, 0)?;
    for inst in spirv::iter_instructions(words)? {
        let inst = inst?;
        let w = inst.slice();
        match inst.op() {
            // OpExtension: the Google HLSL extensions naga does not know.
            spv_op::EXTENSION
                if inst
                    .as_extension()
                    .is_some_and(|ext| ext.starts_with("SPV_GOOGLE")) => {}
            // OpDecorateString / OpMemberDecorateString (UserSemantic, UserTypeGOOGLE).
            spv_op::DECORATE_STRING | spv_op::MEMBER_DECORATE_STRING => {}
            // OpDecorate Location of a DX9 position: OpDecorate BuiltIn instead.
            spv_op::DECORATE
                if w.len() >= 4 && w[2] == decoration::LOCATION && positions.contains(&w[1]) =>
            {
                kept.push_decorate(w[1], decoration::BUILTIN, &[pos_builtin]);
            }
            // OpDecorate Location of a fragment output: its semantic's target, or OpDecorate
            // BuiltIn FragDepth.
            spv_op::DECORATE
                if w.len() >= 4
                    && w[2] == decoration::LOCATION
                    && fragment_outputs.contains_key(&w[1]) =>
            {
                match fragment_outputs[&w[1]] {
                    FragmentOutput::Color(index) => {
                        kept.push_decorate(w[1], decoration::LOCATION, &[index]);
                    }
                    FragmentOutput::Depth => {
                        kept.push_decorate(w[1], decoration::BUILTIN, &[builtin::FRAG_DEPTH]);
                    }
                }
            }
            _ => kept.push_raw(w),
        }
    }
    let input_semantics = inputs
        .iter()
        .filter(|id| !positions.contains(id))
        .filter_map(|id| Some((*locations.get(id)?, semantics.get(id)?.clone())))
        .collect();
    Ok(Scanned {
        words: kept.finish(),
        input_semantics,
    })
}

/// SPIR-V without `RelaxedPrecision` decorations (glslang's for `min16float` and `half`): naga
/// does not know them and warns for each; everything runs at full precision anyway. Also without
/// `OpDecorateId`, which naga cannot read: glslang links a buffer to its counter block with one
/// (`HlslCounterBufferGOOGLE`), a reflection hint; the renderer finds the counter by its name.
pub(crate) fn strip_relaxed_precision(words: &[u32]) -> Vec<u32> {
    if words.len() < spirv::HEADER_WORDS {
        return words.to_vec();
    }
    let mut out = Vec::with_capacity(words.len());
    out.extend_from_slice(&words[..spirv::HEADER_WORDS]);
    let mut i = spirv::HEADER_WORDS;
    while i < words.len() {
        let count = spirv::word_count(words[i]).max(1);
        let end = (i + count).min(words.len());
        let inst = &words[i..end];
        let relaxed = match spirv::opcode(inst[0]) {
            spv_op::DECORATE => inst.len() == 3 && inst[2] == decoration::RELAXED_PRECISION,
            spv_op::MEMBER_DECORATE => inst.len() == 4 && inst[3] == decoration::RELAXED_PRECISION,
            spv_op::DECORATE_ID => true,
            _ => false,
        };
        if !relaxed {
            out.extend_from_slice(inst);
        }
        i = end;
    }
    out
}

/// Integer operations whose operands differ in signedness from the result (or, comparing, from
/// each other) get a bitcast first. SPIR-V allows them (glslang shifts a `uint` into an `int`
/// for byte address buffer loads); naga types the result as the operand and rejects the mix.
pub(crate) fn unify_int_signedness(words: &[u32]) -> Result<Vec<u32>> {
    // Integer types: id → (signed, components, scalar id).
    let mut ints: HashMap<u32, (bool, u32, u32)> = HashMap::new();
    for inst in spirv::iter_instructions(words)? {
        let inst = inst?;
        let w = inst.slice();
        match inst.op() {
            spv_op::TYPE_INT => {
                ints.insert(w[1], (w[3] == 1, 1, w[1]));
            }
            spv_op::TYPE_VECTOR => {
                if let Some(&(signed, _, scalar)) = ints.get(&w[2]) {
                    ints.insert(w[1], (signed, w[3], scalar));
                }
            }
            _ => {}
        }
    }
    // The integer type of every value: an instruction whose first operand is an integer type
    // has that result type (ids are unique, so no other operand can be one).
    let mut types: HashMap<u32, u32> = HashMap::new();
    for inst in spirv::iter_instructions(words)? {
        let inst = inst?;
        let code = inst.op();
        let w = inst.slice();
        let is_type_or_annotation = (19..=39).contains(&code) || matches!(code, 1..=8 | 71 | 72);
        if w.len() >= 3 && !is_type_or_annotation && ints.contains_key(&w[1]) {
            types.insert(w[2], w[1]);
        }
    }
    let arithmetic = [128, 130, 132, 134, 135, 137, 138, 139, 197, 198, 199];
    let comparison = 170..=179;
    let mut out = spirv::ModuleBuilder::from_header(words, 0)?;
    let mut changed = false;
    for inst in spirv::iter_instructions(words)? {
        let inst = inst?;
        let code = inst.op();
        let w = inst.slice();
        let shift = (194..=196).contains(&code);
        if w.len() == 5 && (arithmetic.contains(&code) || comparison.contains(&code) || shift) {
            let mut patched = [w[0], w[1], w[2], w[3], w[4]];
            // The type both operands must have: the result's, or (comparing) the first's.
            let want = if arithmetic.contains(&code) || shift {
                patched[1]
            } else {
                types.get(&patched[3]).copied().unwrap_or(0)
            };
            if let Some(&(signed, components, _)) = ints.get(&want) {
                // A shift's amount may be of either signedness; what it shifts is the result's.
                let operands: &[usize] = if shift { &[3] } else { &[3, 4] };
                for &k in operands {
                    let Some(&(s, c, _)) = types.get(&patched[k]).and_then(|t| ints.get(t)) else {
                        continue;
                    };
                    if s != signed && c == components {
                        let id = out.fresh_id();
                        out.push_op(spv_op::BITCAST, &[want, id, patched[k]]);
                        patched[k] = id;
                        changed = true;
                    }
                }
            }
            out.push_raw(&patched);
        } else {
            out.push_raw(w);
        }
    }
    if !changed {
        return Ok(words.to_vec());
    }
    Ok(out.finish())
}

/// Members of uniform blocks moved to the offsets WGSL's uniform layout requires: glslang packs a
/// cbuffer's `float _R[300]` right after a `float` (offset 68), and a `float3` there too, where WGSL
/// needs arrays, structs, matrices and 3- and 4-vectors 16-aligned (2-vectors 8-aligned) and an
/// array to take all its `count * stride` bytes. Every later member moves by as much; the
/// offsets the renderer fills come from this SPIR-V, so it writes them where the program reads.
pub(crate) fn align_uniform_members(words: &[u32]) -> Result<Vec<u32>> {
    let list = spirv::instructions(words)?;
    let op = |at: usize| spirv::opcode(words[at]);
    #[derive(Clone)]
    enum Ty {
        Scalar,
        Vector(u32),
        Matrix { column: u32, columns: u32 },
        Array { length: u32 },
        Struct(Vec<u32>),
    }
    let mut types: HashMap<u32, Ty> = HashMap::new();
    let mut constants: HashMap<u32, u32> = HashMap::new();
    let mut strides: HashMap<u32, u32> = HashMap::new();
    let mut blocks: BTreeSet<u32> = BTreeSet::new();
    let mut pointers: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut uniform_structs: BTreeSet<u32> = BTreeSet::new();
    // (struct, member) → offset.
    let mut offsets: HashMap<(u32, u32), u32> = HashMap::new();
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        match op(at) {
            20..=22 => {
                types.insert(inst[1], Ty::Scalar);
            }
            23 => {
                types.insert(inst[1], Ty::Vector(inst[3]));
            }
            24 => {
                let column = match types.get(&inst[2]) {
                    Some(Ty::Vector(n)) => *n,
                    _ => 4,
                };
                types.insert(
                    inst[1],
                    Ty::Matrix {
                        column,
                        columns: inst[3],
                    },
                );
            }
            28 => {
                types.insert(inst[1], Ty::Array { length: 0 });
                // The length constant is read once all constants are known.
            }
            30 => {
                types.insert(inst[1], Ty::Struct(inst[2..].to_vec()));
            }
            43 if count == 4 => {
                constants.insert(inst[2], inst[3]);
            }
            32 => {
                pointers.insert(inst[1], (inst[2], inst[3]));
            }
            59 => {
                if let Some(&(class, pointee)) = pointers.get(&inst[1])
                    && inst[3] == 2
                    && class == 2
                {
                    uniform_structs.insert(pointee);
                }
            }
            71 if count >= 3 && inst[2] == 2 => {
                blocks.insert(inst[1]);
            }
            71 if count == 4 && inst[2] == 6 => {
                strides.insert(inst[1], inst[3]);
            }
            72 if count == 5 && inst[3] == 35 => {
                offsets.insert((inst[1], inst[2]), inst[4]);
            }
            _ => {}
        }
    }
    for &(at, count) in &list {
        if op(at) == 28 && count == 4 {
            let length = constants.get(&words[at + 3]).copied().unwrap_or(1);
            types.insert(words[at + 1], Ty::Array { length });
        }
    }
    // WGSL's uniform alignment and size of a type.
    fn layout(
        id: u32,
        types: &HashMap<u32, Ty>,
        strides: &HashMap<u32, u32>,
        offsets: &HashMap<(u32, u32), u32>,
    ) -> (u32, u32) {
        match types.get(&id) {
            Some(Ty::Vector(2)) => (8, 8),
            Some(Ty::Vector(n)) => (16, 4 * n),
            Some(Ty::Matrix { column, columns }) => {
                let a = if *column == 2 { 8 } else { 16 };
                (a, a * columns)
            }
            Some(Ty::Array { length }) => (16, length * strides.get(&id).copied().unwrap_or(16)),
            Some(Ty::Struct(members)) => {
                let end = members
                    .iter()
                    .enumerate()
                    .map(|(m, &t)| {
                        offsets.get(&(id, m as u32)).copied().unwrap_or(0)
                            + layout(t, types, strides, offsets).1
                    })
                    .max()
                    .unwrap_or(0);
                (16, end.div_ceil(16) * 16)
            }
            _ => (4, 4),
        }
    }
    let mut moved: HashMap<(u32, u32), u32> = HashMap::new();
    for &block in blocks.intersection(&uniform_structs) {
        let Some(Ty::Struct(members)) = types.get(&block) else {
            continue;
        };
        let mut order: Vec<(u32, u32)> = (0..members.len() as u32)
            .filter_map(|m| offsets.get(&(block, m)).map(|&o| (o, m)))
            .collect();
        order.sort();
        let (mut shift, mut end) = (0u32, 0u32);
        for (offset, m) in order {
            let (align, size) = layout(members[m as usize], &types, &strides, &offsets);
            let new = (offset + shift).max(end).div_ceil(align) * align;
            shift = new - offset;
            end = new + size;
            if new != offset {
                moved.insert((block, m), new);
            }
        }
    }
    if moved.is_empty() {
        return Ok(words.to_vec());
    }
    let mut out = words.to_vec();
    for &(at, count) in &list {
        if op(at) == 72
            && count == 5
            && out[at + 3] == 35
            && let Some(&new) = moved.get(&(out[at + 1], out[at + 2]))
        {
            out[at + 4] = new;
        }
    }
    Ok(out)
}

/// Arrays whose elements are smaller than their stride (`float _W[4]` in a cbuffer: 16 bytes per
/// float), which WGSL cannot write (its array stride is the element's size), get elements of a
/// struct padded to the stride, `{ float x; float pad...; }`; every access chain through such an
/// array steps into the struct's first member, so the program reads what it did.
pub(crate) fn pad_array_elements(words: &[u32]) -> Result<Vec<u32>> {
    let list = spirv::instructions(words)?;
    let op = |at: usize| spirv::opcode(words[at]);
    // Scalar and vector types (id → (byte size, component type, component count)).
    let mut sizes: HashMap<u32, (u32, u32, u32)> = HashMap::new();
    let mut strides: HashMap<u32, u32> = HashMap::new();
    let mut int_constants: HashMap<u32, u32> = HashMap::new();
    let mut int32: Option<u32> = None;
    let mut float32: Option<u32> = None;
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        match op(at) {
            21 if inst[2] == 32 => {
                sizes.insert(inst[1], (4, inst[1], 1));
                if inst[3] == 1 || int32.is_none() {
                    int32 = Some(inst[1]);
                }
            }
            22 if inst[2] == 32 => {
                sizes.insert(inst[1], (4, inst[1], 1));
                float32 = Some(inst[1]);
            }
            23 => {
                if let Some(&(size, _, _)) = sizes.get(&inst[2]) {
                    sizes.insert(inst[1], (size * inst[3], inst[2], inst[3]));
                }
            }
            43 if count == 4 => {
                int_constants.insert(inst[2], inst[3]);
            }
            71 if count == 4 && inst[2] == 6 => {
                strides.insert(inst[1], inst[3]);
            }
            _ => {}
        }
    }
    // The arrays to pad: (array id, element id, element size, stride).
    let mut padded: HashMap<u32, (u32, u32, u32)> = HashMap::new();
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        if op(at) == 28
            && let (Some(&stride), Some(&(size, _, _))) =
                (strides.get(&inst[1]), sizes.get(&inst[2]))
            && size < stride
            && stride % 4 == 0
            && stride <= 64
        {
            padded.insert(inst[1], (inst[2], size, stride));
        }
    }
    if padded.is_empty() {
        return Ok(words.to_vec());
    }
    let mut bound = words[3];
    let mut fresh = || {
        bound += 1;
        bound - 1
    };
    let int_type = match int32 {
        Some(t) => t,
        None => bail!("an array needs padding but the program has no 32-bit integer type"),
    };
    let zero = int_constants
        .iter()
        .find(|(_, v)| **v == 0)
        .map(|(id, _)| *id)
        .filter(|id| {
            // The constant must be of that integer type.
            list.iter().any(|&(at, count)| {
                op(at) == 43 && count == 4 && words[at + 2] == *id && words[at + 1] == int_type
            })
        });
    let (zero, zero_inst) = match zero {
        Some(z) => (z, None),
        None => {
            let z = fresh();
            (z, Some([(4 << 16) | 43, int_type, z, 0]))
        }
    };
    let pad_type = float32.unwrap_or(int_type);
    // Wrapper structs: the element, then 4-byte padding members up to the stride.
    let mut wrappers: HashMap<u32, (u32, Vec<u32>)> = HashMap::new();
    for (&array, &(element, size, stride)) in &padded {
        let wrapper = fresh();
        let mut inst = vec![0, wrapper, element];
        inst.extend(std::iter::repeat_n(
            pad_type,
            ((stride - size) / 4) as usize,
        ));
        inst[0] = ((inst.len() as u32) << 16) | 30;
        wrappers.insert(array, (wrapper, inst));
    }
    // Pointer and variable types, to follow access chains.
    let mut pointee: HashMap<u32, u32> = HashMap::new();
    let mut value_type: HashMap<u32, u32> = HashMap::new();
    let mut members: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut elements: HashMap<u32, u32> = HashMap::new();
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        match op(at) {
            32 => {
                pointee.insert(inst[1], inst[3]);
            }
            59 | 65 | 66 => {
                value_type.insert(inst[2], inst[1]);
            }
            30 => {
                members.insert(inst[1], inst[2..].to_vec());
            }
            28 | 29 => {
                elements.insert(inst[1], inst[2]);
            }
            23 => {
                elements.insert(inst[1], inst[2]);
            }
            _ => {}
        }
    }
    let mut out = spirv::ModuleBuilder::from_header(words, 0)?;
    out.set_bound(bound);
    let mut decorated = false;
    let mut zero_emitted = zero_inst.is_none();
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        match op(at) {
            // Member offsets of the wrappers, with the other decorations.
            spv_op::DECORATE | spv_op::MEMBER_DECORATE if !decorated => {
                decorated = true;
                for (&array, &(wrapper, _)) in &wrappers {
                    let (_, size, stride) = padded[&array];
                    let pads = (stride - size) / 4;
                    for m in 0..=pads {
                        let offset = if m == 0 { 0 } else { size + 4 * (m - 1) };
                        out.push_member_decorate(wrapper, m, decoration::OFFSET, &[offset]);
                    }
                }
                out.push_raw(inst);
            }
            // The new zero constant right after its type.
            spv_op::TYPE_INT if inst[1] == int_type && !zero_emitted => {
                out.push_raw(inst);
                out.push_raw(&zero_inst.unwrap());
                zero_emitted = true;
            }
            spv_op::TYPE_ARRAY if wrappers.contains_key(&inst[1]) => {
                let (wrapper, wrapper_inst) = &wrappers[&inst[1]];
                out.push_raw(wrapper_inst);
                out.push_raw(&[inst[0], inst[1], *wrapper, inst[3]]);
            }
            spv_op::ACCESS_CHAIN | spv_op::IN_BOUNDS_ACCESS_CHAIN => {
                // Follow the chain from the base's type; after an index into a padded array,
                // step into the wrapper's element.
                let mut ty = value_type
                    .get(&inst[3])
                    .and_then(|p| pointee.get(p))
                    .copied();
                let mut chain = Vec::new();
                let mut changed = false;
                for &index in &inst[4..] {
                    chain.push(index);
                    let Some(t) = ty else { continue };
                    if padded.contains_key(&t) {
                        chain.push(zero);
                        changed = true;
                        ty = Some(padded[&t].0);
                    } else if let Some(m) = members.get(&t) {
                        ty = int_constants
                            .get(&index)
                            .and_then(|i| m.get(*i as usize))
                            .copied();
                    } else {
                        ty = elements.get(&t).copied();
                    }
                }
                if changed {
                    out.words_mut()
                        .push(spirv::encode_header(4 + chain.len(), op(at)));
                    out.push_raw(&inst[1..4]);
                    out.push_raw(&chain);
                } else {
                    out.push_raw(inst);
                }
            }
            _ => out.push_raw(inst),
        }
    }
    Ok(out.finish())
}

/// A fragment input with the `VFACE` semantic (a float: 1 on front faces, -1 on back ones), which
/// glslang leaves an ordinary input, becomes the front-facing built-in: the variable is a bool
/// `FrontFacing` and every load of it selects 1 or -1.
pub(super) fn front_facing(words: &[u32]) -> Result<Vec<u32>> {
    let list = spirv::instructions(words)?;
    let op = |at: usize| spirv::opcode(words[at]);
    let mut vface = Vec::new();
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        if op(at) == spv_op::DECORATE_STRING
            && count >= 4
            && inst[2] == decoration::HLSL_SEMANTIC
            && spirv::decode_string(&inst[3..]).eq_ignore_ascii_case("VFACE")
        {
            vface.push(inst[1]);
        }
    }
    // Input variables only, with their pointer and float types.
    let mut pointer_of: HashMap<u32, u32> = HashMap::new();
    let mut pointee: HashMap<u32, u32> = HashMap::new();
    let mut bool_type = None;
    let mut bool_pointer = None;
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        match op(at) {
            20 => bool_type = Some(inst[1]),
            32 => {
                pointee.insert(inst[1], inst[3]);
                if inst[2] == 1 && Some(inst[3]) == bool_type {
                    bool_pointer = Some(inst[1]);
                }
            }
            59 if inst[3] == 1 => {
                pointer_of.insert(inst[2], inst[1]);
            }
            _ => {}
        }
    }
    vface.retain(|v| pointer_of.contains_key(v));
    if vface.is_empty() {
        return Ok(words.to_vec());
    }
    let mut bound = words[3];
    let mut fresh = || {
        bound += 1;
        bound - 1
    };
    let new_bool = bool_type.is_none();
    let bool_type = bool_type.unwrap_or_else(&mut fresh);
    let new_pointer = bool_pointer.is_none();
    let bool_pointer = bool_pointer.unwrap_or_else(&mut fresh);
    // Per float type: the 1 and -1 constants.
    let mut constants: HashMap<u32, (u32, u32)> = HashMap::new();
    for v in &vface {
        let float = pointee[&pointer_of[v]];
        constants.entry(float).or_insert_with(|| (fresh(), fresh()));
    }
    let mut out = words[..5].to_vec();
    let mut defined = false;
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        match op(at) {
            // The variable's Location becomes BuiltIn FrontFacing (17).
            spv_op::DECORATE
                if count >= 4 && inst[2] == decoration::LOCATION && vface.contains(&inst[1]) =>
            {
                out.extend_from_slice(&[
                    spirv::encode_header(4, spv_op::DECORATE),
                    inst[1],
                    decoration::BUILTIN,
                    builtin::FRONT_FACING,
                ]);
            }
            59 if vface.contains(&inst[2]) => {
                if !defined {
                    defined = true;
                    if new_bool {
                        out.extend_from_slice(&[(2 << 16) | 20, bool_type]);
                    }
                    if new_pointer {
                        out.extend_from_slice(&[(4 << 16) | 32, bool_pointer, 1, bool_type]);
                    }
                    for (float, (one, minus_one)) in &constants {
                        out.extend_from_slice(&[(4 << 16) | 43, *float, *one, 1.0f32.to_bits()]);
                        out.extend_from_slice(&[
                            (4 << 16) | 43,
                            *float,
                            *minus_one,
                            (-1.0f32).to_bits(),
                        ]);
                    }
                }
                out.extend_from_slice(&[inst[0], bool_pointer, inst[2], inst[3]]);
            }
            // A load: the bool, then 1 or -1.
            61 if vface.contains(&inst[3]) => {
                let float = inst[1];
                let (one, minus_one) = constants[&pointee[&pointer_of[&inst[3]]]];
                let flag = fresh();
                out.extend_from_slice(&[(4 << 16) | 61, bool_type, flag, inst[3]]);
                out.extend_from_slice(&[(6 << 16) | 169, float, inst[2], flag, one, minus_one]);
            }
            _ => out.extend_from_slice(inst),
        }
    }
    out[3] = bound;
    Ok(out)
}

/// A fragment program's position input as HLSL has it: its `w` is the clip-space w of the
/// fragment (Direct3D's `SV_Position.w`, which the Visual Effect Graph's soft particles take as
/// the fragment's eye depth), where SPIR-V's `FragCoord.w` (and so WGSL's position) is its
/// reciprocal. glslang leaves the reciprocal (its option for Direct3D's `w` is not reachable
/// through shaderc), so every load of the position built-in, and every load of its fourth
/// component through an access chain, divides one by `w` (tests/projects/vfx `draw-soft*`).
pub(super) fn fragment_position_w(words: &[u32]) -> Result<Vec<u32>> {
    let list = spirv::instructions(words)?;
    let op = |at: usize| spirv::opcode(words[at]);
    let mut positions = Vec::new();
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        // OpDecorate <id> BuiltIn FragCoord.
        if op(at) == 71 && count >= 4 && inst[2] == 11 && inst[3] == 15 {
            positions.push(inst[1]);
        }
    }
    if positions.is_empty() {
        return Ok(words.to_vec());
    }
    let mut pointee: HashMap<u32, u32> = HashMap::new();
    let mut component_of: HashMap<u32, u32> = HashMap::new();
    let mut integers: HashMap<u32, u32> = HashMap::new();
    let mut int_types = Vec::new();
    let mut variable_type: HashMap<u32, u32> = HashMap::new();
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        match op(at) {
            21 => int_types.push(inst[1]),
            23 => {
                component_of.insert(inst[1], inst[2]);
            }
            32 => {
                pointee.insert(inst[1], inst[3]);
            }
            43 if count == 4 && int_types.contains(&inst[1]) => {
                integers.insert(inst[2], inst[3]);
            }
            59 => {
                variable_type.insert(inst[2], inst[1]);
            }
            _ => {}
        }
    }
    positions.retain(|v| variable_type.contains_key(v));
    // The float type of each position variable's components.
    let float_of = |variable: &u32| -> Option<u32> {
        component_of
            .get(pointee.get(variable_type.get(variable)?)?)
            .copied()
    };
    let mut bound = words[3];
    let mut fresh = || {
        bound += 1;
        bound - 1
    };
    let mut ones: HashMap<u32, u32> = HashMap::new();
    for v in &positions {
        if let Some(float) = float_of(v) {
            ones.entry(float).or_insert_with(&mut fresh);
        }
    }
    // Access chains to the fourth component.
    let mut fourth: Vec<u32> = Vec::new();
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        if op(at) == 65
            && count == 5
            && positions.contains(&inst[3])
            && integers.get(&inst[4]) == Some(&3)
        {
            fourth.push(inst[2]);
        }
    }
    let mut out = words[..5].to_vec();
    let mut defined = false;
    for &(at, count) in &list {
        let inst = &words[at..at + count];
        match op(at) {
            // The constants one, before the first position variable.
            59 if positions.contains(&inst[2]) && !defined => {
                defined = true;
                for (float, one) in &ones {
                    out.extend_from_slice(&[(4 << 16) | 43, *float, *one, 1.0f32.to_bits()]);
                }
                out.extend_from_slice(inst);
            }
            // The whole position: loaded, its w divided into one and put back.
            61 if positions.contains(&inst[3]) => {
                let Some(float) = float_of(&inst[3]) else {
                    out.extend_from_slice(inst);
                    continue;
                };
                let (loaded, w, reciprocal) = (fresh(), fresh(), fresh());
                out.extend_from_slice(&[(count as u32) << 16 | 61, inst[1], loaded]);
                out.extend_from_slice(&inst[3..]);
                out.extend_from_slice(&[(5 << 16) | 81, float, w, loaded, 3]);
                out.extend_from_slice(&[(5 << 16) | 136, float, reciprocal, ones[&float], w]);
                out.extend_from_slice(&[(6 << 16) | 82, inst[1], inst[2], reciprocal, loaded, 3]);
            }
            // Its w alone.
            61 if fourth.contains(&inst[3]) => {
                let loaded = fresh();
                out.extend_from_slice(&[(count as u32) << 16 | 61, inst[1], loaded]);
                out.extend_from_slice(&inst[3..]);
                let one = *ones.get(&inst[1]).unwrap_or(&0);
                if one == 0 {
                    bail!(
                        "the fragment position's w is loaded as another type than its components"
                    );
                }
                out.extend_from_slice(&[(5 << 16) | 136, inst[1], inst[2], one, loaded]);
            }
            _ => out.extend_from_slice(inst),
        }
    }
    out[3] = bound;
    Ok(out)
}
