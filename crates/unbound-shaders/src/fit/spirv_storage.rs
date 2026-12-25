use crate::spirv;
use anyhow::{Result, anyhow, bail};
use std::collections::HashMap;

/// Fits SPIR-V storage buffers whose element type is a `vec3` or a struct with HLSL tight
/// packing (a `float3` occupies 12 bytes, not WGSL's 16-byte aligned `vec3`, and HLSL aligns
/// `StructuredBuffer` structs to 4 bytes rather than std430's 8/16-byte vector alignment).
/// Whenever a runtime-array element type's layout differs from WGSL std430, represent every
/// vector and nested struct inside it as 4-byte-aligned scalar twin structs, updating runtime
/// array strides and reconstructing/decomposing values on loads and stores while leaving local
/// struct/vector types, arithmetic, non-rewritten buffers and constant component accesses intact.
pub(super) fn pack_storage_vectors(words: &[u32]) -> Result<Vec<u32>> {
    #[derive(Clone)]
    struct PackedStruct {
        id: u32,
        /// `(orig_member_ty, packed_member_ty, byte_offset, member_changed)`.
        members: Vec<(u32, u32, u32, bool)>,
        size: u32,
    }

    let list: Vec<&[u32]> = spirv::iter_instructions(words)?
        .map(|r| r.map(spirv::Inst::slice))
        .collect::<Result<_>>()?;
    let mut scalar32 = std::collections::HashSet::new();
    // vector_id -> (scalar_id, component_count)
    let mut vectors: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut runtime_arrays: HashMap<u32, u32> = HashMap::new();
    let mut pointers: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut structs: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut block_structs = std::collections::HashSet::new();
    let mut member_offsets: HashMap<(u32, u32), u32> = HashMap::new();
    let mut array_strides: HashMap<u32, u32> = HashMap::new();
    let mut values: HashMap<u32, u32> = HashMap::new();
    let mut constants: HashMap<u32, u32> = HashMap::new();
    for i in &list {
        match i[0] & 0xffff {
            21 | 22 if i[2] == 32 => {
                scalar32.insert(i[1]);
            }
            23 if (2..=4).contains(&i[3]) && scalar32.contains(&i[2]) => {
                vectors.insert(i[1], (i[2], i[3]));
            }
            29 => {
                runtime_arrays.insert(i[1], i[2]);
            }
            32 => {
                pointers.insert(i[1], (i[2], i[3]));
            }
            30 => {
                structs.insert(i[1], i[2..].to_vec());
            }
            43 if i.len() == 4 => {
                constants.insert(i[2], i[3]);
            }
            55 | 59 | 65 | 66 => {
                values.insert(i[2], i[1]);
            }
            71 if i.len() >= 3 && (i[2] == 2 || i[2] == 3) => {
                block_structs.insert(i[1]);
            }
            71 if i.len() == 4 && i[2] == 6 => {
                array_strides.insert(i[1], i[3]);
            }
            72 if i.len() == 5 && i[3] == 35 => {
                member_offsets.insert((i[1], i[2]), i[4]);
            }
            _ => {}
        }
    }

    let mut bound = words[3];
    let next_id = |b: &mut u32| {
        let id = *b;
        *b += 1;
        id
    };

    // Packed scalar-struct twin for a vector type (e.g. vec3<f32> -> struct { f32, f32, f32 }).
    let mut packed_vecs: HashMap<u32, u32> = HashMap::new();
    // Packed twin struct for a storage-buffer struct type.
    let mut packed_structs: HashMap<u32, PackedStruct> = HashMap::new();
    // Runtime arrays whose element type is rewritten: array_id -> (packed_elem_ty, packed_stride).
    let mut rewritten_arrays: HashMap<u32, (u32, u32)> = HashMap::new();

    /// Returns `(tight_byte_size, wgsl_align, needs_packing)` if `ty` can be packed tightly to
    /// 4-byte scalar alignment (32-bit scalars, 2..=4 vectors of them, and non-block structs of
    /// them). `needs_packing` is true whenever WGSL std430 layout differs from HLSL tight layout
    /// (any member offset mismatches tight packing or WGSL alignment, or a struct's tight size is
    /// not a multiple of its WGSL alignment).
    fn analyze_member(
        ty: u32,
        scalar32: &std::collections::HashSet<u32>,
        vectors: &HashMap<u32, (u32, u32)>,
        structs: &HashMap<u32, Vec<u32>>,
        block_structs: &std::collections::HashSet<u32>,
        member_offsets: &HashMap<(u32, u32), u32>,
    ) -> Option<(u32, u32, bool)> {
        if scalar32.contains(&ty) {
            return Some((4, 4, false));
        }
        if let Some(&(_, count)) = vectors.get(&ty) {
            let align = if count == 2 { 8 } else { 16 };
            return Some((count * 4, align, false));
        }
        if !block_structs.contains(&ty)
            && let Some(fields) = structs.get(&ty)
        {
            let mut cur = 0u32;
            let mut max_align = 4u32;
            let mut needs = false;
            for (idx, &field_ty) in fields.iter().enumerate() {
                let (sz, align, child_needs) = analyze_member(
                    field_ty,
                    scalar32,
                    vectors,
                    structs,
                    block_structs,
                    member_offsets,
                )?;
                if member_offsets.get(&(ty, idx as u32)).copied() != Some(cur)
                    || !cur.is_multiple_of(align)
                {
                    needs = true;
                }
                needs |= child_needs;
                max_align = max_align.max(align);
                cur += sz;
            }
            if !cur.is_multiple_of(max_align) {
                needs = true;
            }
            return Some((cur, max_align, needs));
        }
        None
    }

    /// Unconditionally packs every `vec2`/`vec3`/`vec4` (and any nested struct containing one or
    /// having non-tight SPIR-V member offsets) inside a rewritten storage struct into 4-byte
    /// scalar-aligned twin structs, so WGSL alignment is always 4 and every vector member of a
    /// rewritten struct has consistent packedness.
    #[allow(clippy::too_many_arguments)]
    fn plan_packed(
        ty: u32,
        scalar32: &std::collections::HashSet<u32>,
        vectors: &HashMap<u32, (u32, u32)>,
        structs: &HashMap<u32, Vec<u32>>,
        block_structs: &std::collections::HashSet<u32>,
        member_offsets: &HashMap<(u32, u32), u32>,
        packed_vecs: &mut HashMap<u32, u32>,
        packed_structs: &mut HashMap<u32, PackedStruct>,
        fresh: &mut impl FnMut() -> u32,
    ) -> Option<(u32, u32, bool)> {
        if scalar32.contains(&ty) {
            return Some((ty, 4, false));
        }
        if let Some(&(_, count)) = vectors.get(&ty) {
            let p = *packed_vecs.entry(ty).or_insert_with(fresh);
            return Some((p, count * 4, true));
        }
        if !block_structs.contains(&ty)
            && let Some(fields) = structs.get(&ty)
        {
            if let Some(ps) = packed_structs.get(&ty) {
                return Some((ps.id, ps.size, true));
            }
            let mut cur = 0u32;
            let mut planned = Vec::with_capacity(fields.len());
            let mut any_changed = false;
            for (idx, &field_ty) in fields.iter().enumerate() {
                let (pt, sz, ch) = plan_packed(
                    field_ty,
                    scalar32,
                    vectors,
                    structs,
                    block_structs,
                    member_offsets,
                    packed_vecs,
                    packed_structs,
                    fresh,
                )?;
                if member_offsets.get(&(ty, idx as u32)).copied() != Some(cur) {
                    any_changed = true;
                }
                planned.push((field_ty, pt, cur, ch));
                any_changed |= ch;
                cur += sz;
            }
            if !any_changed {
                return Some((ty, cur, false));
            }
            let id = fresh();
            packed_structs.insert(
                ty,
                PackedStruct {
                    id,
                    members: planned,
                    size: cur,
                },
            );
            return Some((id, cur, true));
        }
        None
    }

    let mut array_ids: Vec<u32> = runtime_arrays.keys().copied().collect();
    array_ids.sort_unstable();
    for array_id in array_ids {
        let elem_ty = runtime_arrays[&array_id];
        if let Some(&(_, 3)) = vectors.get(&elem_ty) {
            let p = *packed_vecs
                .entry(elem_ty)
                .or_insert_with(|| next_id(&mut bound));
            rewritten_arrays.insert(array_id, (p, 12));
        } else if !block_structs.contains(&elem_ty)
            && structs.contains_key(&elem_ty)
            && let Some((tight_size, _, struct_needs)) = analyze_member(
                elem_ty,
                &scalar32,
                &vectors,
                &structs,
                &block_structs,
                &member_offsets,
            )
            && tight_size > 0
            && (struct_needs || array_strides.get(&array_id).copied() != Some(tight_size))
        {
            let mut fresh = || next_id(&mut bound);
            let (packed_elem_ty, size, _) = plan_packed(
                elem_ty,
                &scalar32,
                &vectors,
                &structs,
                &block_structs,
                &member_offsets,
                &mut packed_vecs,
                &mut packed_structs,
                &mut fresh,
            )
            .expect("analyze_member already verified packability");
            rewritten_arrays.insert(array_id, (packed_elem_ty, size));
        }
    }

    if rewritten_arrays.is_empty() {
        return Ok(words.to_vec());
    }

    let mut fresh = || next_id(&mut bound);

    // Unified map: orig_ty -> packed_ty (either packed vector or packed struct).
    let packed_of = |ty: u32| -> Option<u32> {
        packed_vecs
            .get(&ty)
            .copied()
            .or_else(|| packed_structs.get(&ty).map(|s| s.id))
    };

    let mut packed_pointers: HashMap<u32, u32> = HashMap::new();
    for (&id, &(storage, ty)) in &pointers {
        if (storage == 2 || storage == 12) && packed_of(ty).is_some() {
            packed_pointers.insert(id, fresh());
        }
    }

    fn emit_unpack(
        out: &mut Vec<u32>,
        fresh: &mut impl FnMut() -> u32,
        packed_val: u32,
        orig_ty: u32,
        result_id: u32,
        vectors: &HashMap<u32, (u32, u32)>,
        packed_vecs: &HashMap<u32, u32>,
        packed_structs: &HashMap<u32, PackedStruct>,
    ) {
        if packed_vecs.contains_key(&orig_ty) {
            let (scalar, count) = vectors[&orig_ty];
            let mut components = Vec::with_capacity(count as usize);
            for index in 0..count {
                let c = fresh();
                components.push(c);
                out.extend([(5 << 16) | 81, scalar, c, packed_val, index]);
            }
            out.extend([(((3 + count) << 16) | 80), orig_ty, result_id]);
            out.extend(components);
        } else if let Some(ps) = packed_structs.get(&orig_ty) {
            let mut members_out = Vec::with_capacity(ps.members.len());
            for (idx, &(orig_m, packed_m, _, changed)) in ps.members.iter().enumerate() {
                let raw = fresh();
                out.extend([(5 << 16) | 81, packed_m, raw, packed_val, idx as u32]);
                if changed {
                    let unpacked = fresh();
                    emit_unpack(
                        out,
                        fresh,
                        raw,
                        orig_m,
                        unpacked,
                        vectors,
                        packed_vecs,
                        packed_structs,
                    );
                    members_out.push(unpacked);
                } else {
                    members_out.push(raw);
                }
            }
            out.extend([
                (((3 + members_out.len() as u32) << 16) | 80),
                orig_ty,
                result_id,
            ]);
            out.extend(members_out);
        }
    }

    fn emit_pack(
        out: &mut Vec<u32>,
        fresh: &mut impl FnMut() -> u32,
        orig_val: u32,
        orig_ty: u32,
        vectors: &HashMap<u32, (u32, u32)>,
        packed_vecs: &HashMap<u32, u32>,
        packed_structs: &HashMap<u32, PackedStruct>,
    ) -> u32 {
        if let Some(&pv_ty) = packed_vecs.get(&orig_ty) {
            let (scalar, count) = vectors[&orig_ty];
            let mut components = Vec::with_capacity(count as usize);
            for index in 0..count {
                let c = fresh();
                components.push(c);
                out.extend([(5 << 16) | 81, scalar, c, orig_val, index]);
            }
            let value = fresh();
            out.extend([(((3 + count) << 16) | 80), pv_ty, value]);
            out.extend(components);
            value
        } else if let Some(ps) = packed_structs.get(&orig_ty) {
            let mut members_out = Vec::with_capacity(ps.members.len());
            for (idx, &(orig_m, _, _, changed)) in ps.members.iter().enumerate() {
                let raw = fresh();
                out.extend([(5 << 16) | 81, orig_m, raw, orig_val, idx as u32]);
                if changed {
                    let packed = emit_pack(
                        out,
                        fresh,
                        raw,
                        orig_m,
                        vectors,
                        packed_vecs,
                        packed_structs,
                    );
                    members_out.push(packed);
                } else {
                    members_out.push(raw);
                }
            }
            let value = fresh();
            out.extend([(((3 + members_out.len() as u32) << 16) | 80), ps.id, value]);
            out.extend(members_out);
            value
        } else {
            orig_val
        }
    }

    let mut packed_values: HashMap<u32, u32> = HashMap::new();
    let mut out = words[..5].to_vec();
    let mut decorated = false;
    for i in list {
        let op = i[0] & 0xffff;
        if !decorated && (op == 71 || op == 72) {
            decorated = true;
            for (&orig_vec, &pv_ty) in &packed_vecs {
                let count = vectors[&orig_vec].1;
                for m in 0..count {
                    out.extend([(5 << 16) | 72, pv_ty, m, 35, m * 4]);
                }
            }
            for ps in packed_structs.values() {
                for (m, &(_, _, off, _)) in ps.members.iter().enumerate() {
                    out.extend([(5 << 16) | 72, ps.id, m as u32, 35, off]);
                }
            }
        }
        match op {
            71 if i.len() == 4 && i[2] == 6 && rewritten_arrays.contains_key(&i[1]) => {
                out.extend([i[0], i[1], i[2], rewritten_arrays[&i[1]].1]);
            }
            23 if packed_vecs.contains_key(&i[1]) => {
                out.extend(i);
                let (scalar, count) = vectors[&i[1]];
                out.extend([(((2 + count) << 16) | 30), packed_vecs[&i[1]]]);
                for _ in 0..count {
                    out.push(scalar);
                }
            }
            30 if packed_structs.contains_key(&i[1]) => {
                out.extend(i);
                let ps = &packed_structs[&i[1]];
                out.extend([(((2 + ps.members.len() as u32) << 16) | 30), ps.id]);
                for &(_, packed_m, _, _) in &ps.members {
                    out.push(packed_m);
                }
            }
            29 if rewritten_arrays.contains_key(&i[1]) => {
                out.extend([i[0], i[1], rewritten_arrays[&i[1]].0]);
            }
            32 if packed_pointers.contains_key(&i[1]) => {
                out.extend(i);
                let pt = packed_of(i[3]).unwrap();
                out.extend([i[0], packed_pointers[&i[1]], i[2], pt]);
            }
            65 | 66 => {
                let mut ty = values.get(&i[3]).and_then(|p| pointers.get(p)).map(|p| p.1);
                let mut in_array = false;
                if let Some(&orig_ty) = packed_values.get(&i[3]) {
                    in_array = true;
                    ty = Some(orig_ty);
                }
                for index in &i[4..] {
                    if let Some(t) = ty {
                        if rewritten_arrays.contains_key(&t) {
                            in_array = true;
                            ty = Some(runtime_arrays[&t]);
                        } else if let Some(m) = structs.get(&t) {
                            ty = constants
                                .get(index)
                                .and_then(|x| m.get(*x as usize))
                                .copied();
                        } else if let Some(&(scalar, _)) = vectors.get(&t) {
                            if in_array
                                && packed_vecs.contains_key(&t)
                                && !constants.contains_key(index)
                            {
                                bail!(
                                    "dynamic component pointers into packed StructuredBuffer vectors are unsupported"
                                );
                            }
                            ty = Some(scalar);
                        } else {
                            ty = None;
                        }
                    }
                }
                if in_array && ty.is_some_and(|t| packed_of(t).is_some()) {
                    let pointer = packed_pointers
                        .get(&i[1])
                        .ok_or_else(|| anyhow!("unsupported packed storage pointer"))?;
                    packed_values.insert(i[2], ty.unwrap());
                    out.extend([i[0], *pointer]);
                    out.extend(&i[2..]);
                } else {
                    out.extend(i);
                }
            }
            61 if packed_values.contains_key(&i[3]) => {
                let orig_ty = packed_values[&i[3]];
                let packed_ty = packed_of(orig_ty).unwrap();
                let loaded = fresh();
                out.extend([i[0], packed_ty, loaded]);
                out.extend(&i[3..]);
                emit_unpack(
                    &mut out,
                    &mut fresh,
                    loaded,
                    orig_ty,
                    i[2],
                    &vectors,
                    &packed_vecs,
                    &packed_structs,
                );
            }
            62 if packed_values.contains_key(&i[1]) => {
                let orig_ty = packed_values[&i[1]];
                let packed_val = emit_pack(
                    &mut out,
                    &mut fresh,
                    i[2],
                    orig_ty,
                    &vectors,
                    &packed_vecs,
                    &packed_structs,
                );
                out.extend([i[0], i[1], packed_val]);
                out.extend(&i[3..]);
            }
            63 if packed_values.contains_key(&i[1]) || packed_values.contains_key(&i[2]) => {
                bail!("OpCopyMemory on packed StructuredBuffer element is unsupported");
            }
            57 if i[4..].iter().any(|arg| packed_values.contains_key(arg)) => {
                bail!(
                    "passing a packed StructuredBuffer element pointer to a function is unsupported"
                );
            }
            _ => out.extend(i),
        }
    }
    out[3] = bound;
    Ok(out)
}
