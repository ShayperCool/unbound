use crate::spirv::{self, decoration, op as spv_op, storage_class};
use anyhow::{Result, anyhow, bail};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

fn is_atomic_op(op: u32) -> bool {
    (spv_op::ATOMIC_LOAD..=spv_op::ATOMIC_XOR).contains(&op)
}

fn atomic_pointer_operand(inst: &[u32]) -> Option<u32> {
    let op = spirv::opcode(inst[0]);
    if op == spv_op::ATOMIC_STORE {
        inst.get(1).copied()
    } else if is_atomic_op(op) {
        inst.get(3).copied()
    } else {
        None
    }
}

/// Lowers `Workgroup` and `StorageBuffer`/`Uniform` (`BufferBlock`) variables whose integer
/// vector elements or fields (`uint2`/`uint3`/`uint4`/`int2`/`int3`/`int4`) are targeted by
/// `OpAtomic*` instructions (`InterlockedAdd`, `InterlockedMax`, etc.) from `OpTypeVector` into
/// fixed-size `OpTypeArray` of 32-bit integer scalars.
///
/// Naga's SPIR-V frontend lowers every `OpAccessChain` into a vector as `Expression::Access`, and
/// `record_atomic_access` panics on `Expression::Access` over non-array types (as happens in
/// PostProcessing's `Waveform.compute::KWaveformGather` when atomically incrementing components
/// of a `RWStructuredBuffer<uint4>` or `groupshared uint4[]`). Rewriting only the atomically
/// accessed global variables' vector leaf types to `array<u32/i32, N>` (with `ArrayStride 4` in
/// buffer storage classes) preserves identical memory layout while letting Naga upgrade the leaf
/// scalars to `atomic<u32>`/`atomic<i32>`. Any whole-vector or whole-struct `OpLoad`/`OpStore` on
/// a rewritten variable is decomposed into scalar component loads/stores so WGSL emits valid
/// `atomicLoad`/`atomicStore` calls. Non-atomic variables sharing the same original types remain
/// untouched.
pub(super) fn lower_atomic_vectors(words: &[u32]) -> Result<Vec<u32>> {
    let list: Vec<&[u32]> = spirv::iter_instructions(words)?
        .map(|r| r.map(spirv::Inst::slice))
        .collect::<Result<_>>()?;

    let mut first_int32_ty: Option<u32> = None;
    let mut int32_scalars: HashSet<u32> = HashSet::new();
    // vector_id -> (scalar_id, count)
    let mut int_vectors: HashMap<u32, (u32, u32)> = HashMap::new();
    // arr_id -> (elem_ty, len_id)
    let mut arrays: HashMap<u32, (u32, u32)> = HashMap::new();
    // rarr_id -> elem_ty
    let mut runtime_arrays: HashMap<u32, u32> = HashMap::new();
    // struct_id -> member_types
    let mut structs: HashMap<u32, Vec<u32>> = HashMap::new();
    // ptr_id -> (storage_class, pointee_ty)
    let mut pointers: HashMap<u32, (u32, u32)> = HashMap::new();
    // (storage_class, pointee_ty) -> existing ptr_id
    let mut ptr_by_key: HashMap<(u32, u32), u32> = HashMap::new();
    // const_id -> u32 value (32-bit int constants)
    let mut int_constants: HashMap<u32, u32> = HashMap::new();
    // var_id -> (ptr_ty, storage_class)
    let mut global_vars: HashMap<u32, (u32, u32)> = HashMap::new();
    // access_chain_id -> (res_ptr_ty, base_id, indices)
    let mut access_chains: HashMap<u32, (u32, u32, Vec<u32>)> = HashMap::new();
    // copy_object_id -> src_id
    let mut copy_objects: HashMap<u32, u32> = HashMap::new();
    let mut atomic_ptrs: Vec<u32> = Vec::new();
    // Decorations and names on types we may clone.
    let mut type_decorations: HashMap<u32, Vec<&[u32]>> = HashMap::new();
    let mut member_decorations: HashMap<u32, Vec<&[u32]>> = HashMap::new();
    let mut type_names: HashMap<u32, Vec<&[u32]>> = HashMap::new();
    let mut member_names: HashMap<u32, Vec<&[u32]>> = HashMap::new();

    for &i in &list {
        let op = spirv::opcode(i[0]);
        match op {
            spv_op::NAME if i.len() >= 3 => {
                type_names.entry(i[1]).or_default().push(i);
            }
            spv_op::MEMBER_NAME if i.len() >= 4 => {
                member_names.entry(i[1]).or_default().push(i);
            }
            spv_op::DECORATE if i.len() >= 3 => {
                type_decorations.entry(i[1]).or_default().push(i);
            }
            spv_op::MEMBER_DECORATE if i.len() >= 4 => {
                member_decorations.entry(i[1]).or_default().push(i);
            }
            spv_op::TYPE_INT if i.len() == 4 && i[2] == 32 => {
                if first_int32_ty.is_none() {
                    first_int32_ty = Some(i[1]);
                }
                int32_scalars.insert(i[1]);
            }
            spv_op::TYPE_VECTOR if i.len() == 4 && (2..=4).contains(&i[3]) => {
                if int32_scalars.contains(&i[2]) {
                    int_vectors.insert(i[1], (i[2], i[3]));
                }
            }
            spv_op::TYPE_ARRAY if i.len() == 4 => {
                arrays.insert(i[1], (i[2], i[3]));
            }
            spv_op::TYPE_RUNTIME_ARRAY if i.len() == 3 => {
                runtime_arrays.insert(i[1], i[2]);
            }
            spv_op::TYPE_STRUCT if i.len() >= 2 => {
                structs.insert(i[1], i[2..].to_vec());
            }
            spv_op::TYPE_POINTER if i.len() == 4 => {
                pointers.insert(i[1], (i[2], i[3]));
                ptr_by_key.entry((i[2], i[3])).or_insert(i[1]);
            }
            spv_op::CONSTANT if i.len() == 4 && int32_scalars.contains(&i[1]) => {
                int_constants.insert(i[2], i[3]);
            }
            spv_op::VARIABLE if i.len() >= 4 => {
                let sc = i[3];
                if matches!(
                    sc,
                    storage_class::WORKGROUP
                        | storage_class::STORAGE_BUFFER
                        | storage_class::UNIFORM
                ) {
                    global_vars.insert(i[2], (i[1], sc));
                }
            }
            spv_op::ACCESS_CHAIN | spv_op::IN_BOUNDS_ACCESS_CHAIN if i.len() >= 4 => {
                access_chains.insert(i[2], (i[1], i[3], i[4..].to_vec()));
            }
            spv_op::COPY_OBJECT if i.len() == 4 => {
                copy_objects.insert(i[2], i[3]);
            }
            _ => {
                if let Some(ptr) = atomic_pointer_operand(i) {
                    atomic_ptrs.push(ptr);
                }
            }
        }
    }

    if atomic_ptrs.is_empty() || int_vectors.is_empty() {
        return Ok(words.to_vec());
    }

    // Trace each atomic pointer back to its root global variable and collect every
    // (var_id, struct_field) along paths that step through an integer vector.
    let mut affected_vars: BTreeSet<u32> = BTreeSet::new();
    // (needs_array_stride, struct_id) -> set of member indices that contain atomic vectors
    let mut affected_struct_fields: HashMap<(bool, u32), BTreeSet<usize>> = HashMap::new();

    for ptr in atomic_ptrs {
        // Unwind nested AccessChains / CopyObjects back to a global OpVariable.
        let mut cur = ptr;
        let mut rev_indices: Vec<Vec<u32>> = Vec::new();
        let mut guard = 0usize;
        let root_var = loop {
            guard += 1;
            if guard > 128 {
                break None;
            }
            if global_vars.contains_key(&cur) {
                break Some(cur);
            }
            if let Some(&src) = copy_objects.get(&cur) {
                cur = src;
                continue;
            }
            if let Some((_, base, idxs)) = access_chains.get(&cur) {
                rev_indices.push(idxs.clone());
                cur = *base;
                continue;
            }
            break None;
        };
        let Some(var_id) = root_var else {
            continue;
        };
        let (var_ptr_ty, sc) = global_vars[&var_id];
        let Some(&(_, mut ty)) = pointers.get(&var_ptr_ty) else {
            continue;
        };
        let needs_stride = sc != storage_class::WORKGROUP;
        let mut path_structs: Vec<(u32, usize)> = Vec::new();
        let mut hits_int_vec = false;
        for idxs in rev_indices.into_iter().rev() {
            for idx in idxs {
                if int_vectors.contains_key(&ty) {
                    hits_int_vec = true;
                    ty = int_vectors[&ty].0;
                } else if let Some(&(elem, _)) = arrays.get(&ty) {
                    ty = elem;
                } else if let Some(&elem) = runtime_arrays.get(&ty) {
                    ty = elem;
                } else if let Some(members) = structs.get(&ty) {
                    let Some(&field_idx) = int_constants.get(&idx) else {
                        hits_int_vec = false;
                        break;
                    };
                    let field_idx = field_idx as usize;
                    let Some(&member_ty) = members.get(field_idx) else {
                        hits_int_vec = false;
                        break;
                    };
                    path_structs.push((ty, field_idx));
                    ty = member_ty;
                } else {
                    break;
                }
            }
        }
        if hits_int_vec {
            affected_vars.insert(var_id);
            for (st_id, field_idx) in path_structs {
                affected_struct_fields
                    .entry((needs_stride, st_id))
                    .or_default()
                    .insert(field_idx);
            }
        }
    }

    if affected_vars.is_empty() {
        return Ok(words.to_vec());
    }

    let const_int_ty = first_int32_ty
        .ok_or_else(|| anyhow!("SPIR-V atomic vector lowering missing 32-bit int type"))?;
    let mut bound = words[spirv::BOUND_WORD];
    let mut fresh = || -> u32 {
        let id = bound;
        bound += 1;
        id
    };

    // Reserve fresh small integer constants emitted immediately after `const_int_ty` (before any
    // `OpTypeVector`/`OpTypeArray`) so cloned array lengths and decomposed indices never forward-ref.
    let mut new_consts: BTreeMap<u32, u32> = BTreeMap::new();

    // Plan cloned types for each affected variable's type tree.
    // (orig_ty, needs_stride) -> cloned_ty
    let mut cloned_types: HashMap<(u32, bool), u32> = HashMap::new();
    // Track how each cloned type is constructed so we emit it right after its original type.
    #[derive(Clone)]
    enum ClonedTypeDef {
        /// Replacement for an `OpTypeVector` -> `OpTypeArray %scalar %const_len`
        VecAsArray {
            new_id: u32,
            scalar_id: u32,
            len_const_id: u32,
        },
        /// Cloned `OpTypeArray %new_elem %orig_len`
        Array {
            new_id: u32,
            new_elem: u32,
            len_id: u32,
        },
        /// Cloned `OpTypeRuntimeArray %new_elem`
        RuntimeArray { new_id: u32, new_elem: u32 },
        /// Cloned `OpTypeStruct` with some rewritten members
        Struct { new_id: u32, members: Vec<u32> },
    }
    // orig_ty -> list of cloned type definitions to emit right after orig_ty
    let mut cloned_after_orig: HashMap<u32, Vec<ClonedTypeDef>> = HashMap::new();
    // Reverse info: new_ty -> orig_ty (for copying decorations/names)
    let mut cloned_origin: Vec<(u32, u32, bool)> = Vec::new(); // (new_id, orig_id, is_vec_array)

    #[allow(clippy::too_many_arguments)]
    fn plan_type(
        orig_ty: u32,
        needs_stride: bool,
        int_vectors: &HashMap<u32, (u32, u32)>,
        arrays: &HashMap<u32, (u32, u32)>,
        runtime_arrays: &HashMap<u32, u32>,
        structs: &HashMap<u32, Vec<u32>>,
        affected_struct_fields: &HashMap<(bool, u32), BTreeSet<usize>>,
        int_constants: &HashMap<u32, u32>,
        new_consts: &mut BTreeMap<u32, u32>,
        cloned_types: &mut HashMap<(u32, bool), u32>,
        cloned_after_orig: &mut HashMap<u32, Vec<ClonedTypeDef>>,
        cloned_origin: &mut Vec<(u32, u32, bool)>,
        fresh: &mut dyn FnMut() -> u32,
    ) -> Option<u32> {
        if let Some(&existing) = cloned_types.get(&(orig_ty, needs_stride)) {
            return Some(existing);
        }
        if let Some(&(scalar_id, count)) = int_vectors.get(&orig_ty) {
            let mut get_c = |v: u32| -> u32 { *new_consts.entry(v).or_insert_with(&mut *fresh) };
            // Reserve component indices 0..count AND array length `count`.
            for k in 0..count {
                get_c(k);
            }
            let len_const_id = get_c(count);
            let new_id = fresh();
            cloned_types.insert((orig_ty, needs_stride), new_id);
            cloned_after_orig
                .entry(orig_ty)
                .or_default()
                .push(ClonedTypeDef::VecAsArray {
                    new_id,
                    scalar_id,
                    len_const_id,
                });
            cloned_origin.push((new_id, orig_ty, true));
            return Some(new_id);
        }
        if let Some(&(elem, len_id)) = arrays.get(&orig_ty) {
            let new_elem = plan_type(
                elem,
                needs_stride,
                int_vectors,
                arrays,
                runtime_arrays,
                structs,
                affected_struct_fields,
                int_constants,
                new_consts,
                cloned_types,
                cloned_after_orig,
                cloned_origin,
                fresh,
            )?;
            // If this fixed array is small and ever loaded/stored wholesale, reserve indices if constant.
            if let Some(&arr_len) = int_constants.get(&len_id)
                && arr_len <= 16
            {
                for k in 0..arr_len {
                    new_consts.entry(k).or_insert_with(&mut *fresh);
                }
            }
            let new_id = fresh();
            cloned_types.insert((orig_ty, needs_stride), new_id);
            cloned_after_orig
                .entry(orig_ty)
                .or_default()
                .push(ClonedTypeDef::Array {
                    new_id,
                    new_elem,
                    len_id,
                });
            cloned_origin.push((new_id, orig_ty, false));
            return Some(new_id);
        }
        if let Some(&elem) = runtime_arrays.get(&orig_ty) {
            let new_elem = plan_type(
                elem,
                needs_stride,
                int_vectors,
                arrays,
                runtime_arrays,
                structs,
                affected_struct_fields,
                int_constants,
                new_consts,
                cloned_types,
                cloned_after_orig,
                cloned_origin,
                fresh,
            )?;
            let new_id = fresh();
            cloned_types.insert((orig_ty, needs_stride), new_id);
            cloned_after_orig
                .entry(orig_ty)
                .or_default()
                .push(ClonedTypeDef::RuntimeArray { new_id, new_elem });
            cloned_origin.push((new_id, orig_ty, false));
            return Some(new_id);
        }
        if let Some(members) = structs.get(&orig_ty) {
            let fields = affected_struct_fields.get(&(needs_stride, orig_ty))?;
            let mut new_members = members.clone();
            let mut any_changed = false;
            for &idx in fields {
                if let Some(&m_ty) = members.get(idx)
                    && let Some(new_m) = plan_type(
                        m_ty,
                        needs_stride,
                        int_vectors,
                        arrays,
                        runtime_arrays,
                        structs,
                        affected_struct_fields,
                        int_constants,
                        new_consts,
                        cloned_types,
                        cloned_after_orig,
                        cloned_origin,
                        fresh,
                    )
                {
                    new_members[idx] = new_m;
                    any_changed = true;
                }
            }
            if !any_changed {
                return None;
            }
            for k in 0..members.len() as u32 {
                new_consts.entry(k).or_insert_with(&mut *fresh);
            }
            let new_id = fresh();
            cloned_types.insert((orig_ty, needs_stride), new_id);
            cloned_after_orig
                .entry(orig_ty)
                .or_default()
                .push(ClonedTypeDef::Struct {
                    new_id,
                    members: new_members,
                });
            cloned_origin.push((new_id, orig_ty, false));
            return Some(new_id);
        }
        None
    }

    // var_id -> (orig_pointee_ty, new_pointee_ty, storage_class)
    let mut rewritten_vars: HashMap<u32, (u32, u32, u32)> = HashMap::new();
    for &var_id in &affected_vars {
        let (var_ptr_ty, sc) = global_vars[&var_id];
        let orig_ty = pointers[&var_ptr_ty].1;
        let needs_stride = sc != storage_class::WORKGROUP;
        if let Some(new_ty) = plan_type(
            orig_ty,
            needs_stride,
            &int_vectors,
            &arrays,
            &runtime_arrays,
            &structs,
            &affected_struct_fields,
            &int_constants,
            &mut new_consts,
            &mut cloned_types,
            &mut cloned_after_orig,
            &mut cloned_origin,
            &mut fresh,
        ) {
            rewritten_vars.insert(var_id, (orig_ty, new_ty, sc));
        }
    }

    if rewritten_vars.is_empty() {
        return Ok(words.to_vec());
    }

    // Reserve pointer types for every (storage_class, pointee_ty) we may need, emitting each
    // newly created pointer type right after its pointee type is defined.
    let mut new_ptrs_after_pointee: HashMap<u32, Vec<(u32, u32, u32)>> = HashMap::new(); // anchor_orig_or_new_ty -> [(ptr_id, sc, pointee_ty)]
    let mut all_ptr_by_key: HashMap<(u32, u32), u32> = ptr_by_key.clone();

    // Helper: reserve a pointer type `(sc, pointee_ty)` anchored after `anchor_orig_ty`
    // (the original type instruction after which `pointee_ty` is guaranteed to exist).
    let ensure_ptr = |sc: u32,
                      pointee_ty: u32,
                      anchor_orig_ty: u32,
                      all_ptr_by_key: &mut HashMap<(u32, u32), u32>,
                      new_ptrs_after_pointee: &mut HashMap<u32, Vec<(u32, u32, u32)>>,
                      fresh: &mut dyn FnMut() -> u32|
     -> u32 {
        if let Some(&existing) = all_ptr_by_key.get(&(sc, pointee_ty)) {
            return existing;
        }
        let pid = fresh();
        all_ptr_by_key.insert((sc, pointee_ty), pid);
        new_ptrs_after_pointee
            .entry(anchor_orig_ty)
            .or_default()
            .push((pid, sc, pointee_ty));
        pid
    };

    // Recursively reserve pointers for every reachable sub-type of every rewritten variable
    // (so AccessChain results and decomposed Load/Store component pointers always have a pointer
    // type ready).
    #[allow(clippy::too_many_arguments)]
    fn reserve_sub_ptrs(
        orig_ty: u32,
        sc: u32,
        int_vectors: &HashMap<u32, (u32, u32)>,
        arrays: &HashMap<u32, (u32, u32)>,
        runtime_arrays: &HashMap<u32, u32>,
        structs: &HashMap<u32, Vec<u32>>,
        affected_struct_fields: &HashMap<(bool, u32), BTreeSet<usize>>,
        cloned_types: &HashMap<(u32, bool), u32>,
        all_ptr_by_key: &mut HashMap<(u32, u32), u32>,
        new_ptrs_after_pointee: &mut HashMap<u32, Vec<(u32, u32, u32)>>,
        visited: &mut HashSet<(u32, u32)>,
        fresh: &mut dyn FnMut() -> u32,
    ) {
        if !visited.insert((orig_ty, sc)) {
            return;
        }
        let needs_stride = sc != storage_class::WORKGROUP;
        let pointee = cloned_types
            .get(&(orig_ty, needs_stride))
            .copied()
            .unwrap_or(orig_ty);
        if !all_ptr_by_key.contains_key(&(sc, pointee)) {
            let pid = fresh();
            all_ptr_by_key.insert((sc, pointee), pid);
            new_ptrs_after_pointee
                .entry(orig_ty)
                .or_default()
                .push((pid, sc, pointee));
        }
        if let Some(&(scalar_id, _)) = int_vectors.get(&orig_ty) {
            if !all_ptr_by_key.contains_key(&(sc, scalar_id)) {
                let pid = fresh();
                all_ptr_by_key.insert((sc, scalar_id), pid);
                new_ptrs_after_pointee
                    .entry(scalar_id)
                    .or_default()
                    .push((pid, sc, scalar_id));
            }
        } else if let Some(&(elem, _)) = arrays.get(&orig_ty) {
            reserve_sub_ptrs(
                elem,
                sc,
                int_vectors,
                arrays,
                runtime_arrays,
                structs,
                affected_struct_fields,
                cloned_types,
                all_ptr_by_key,
                new_ptrs_after_pointee,
                visited,
                fresh,
            );
        } else if let Some(&elem) = runtime_arrays.get(&orig_ty) {
            reserve_sub_ptrs(
                elem,
                sc,
                int_vectors,
                arrays,
                runtime_arrays,
                structs,
                affected_struct_fields,
                cloned_types,
                all_ptr_by_key,
                new_ptrs_after_pointee,
                visited,
                fresh,
            );
        } else if let Some(members) = structs.get(&orig_ty) {
            let affected = affected_struct_fields.get(&(needs_stride, orig_ty));
            for (idx, &m) in members.iter().enumerate() {
                let field_rewritten = affected.is_some_and(|s| s.contains(&idx))
                    && cloned_types.contains_key(&(m, needs_stride));
                if field_rewritten {
                    reserve_sub_ptrs(
                        m,
                        sc,
                        int_vectors,
                        arrays,
                        runtime_arrays,
                        structs,
                        affected_struct_fields,
                        cloned_types,
                        all_ptr_by_key,
                        new_ptrs_after_pointee,
                        visited,
                        fresh,
                    );
                } else if !all_ptr_by_key.contains_key(&(sc, m)) {
                    // Unaffected sibling field keeps its original type even if another field
                    // shares the same integer vector type and was cloned; reserve its pointer
                    // for whole-struct decomposed loads/stores.
                    let pid = fresh();
                    all_ptr_by_key.insert((sc, m), pid);
                    new_ptrs_after_pointee
                        .entry(m)
                        .or_default()
                        .push((pid, sc, m));
                }
            }
        }
    }

    let mut visited_ptrs: HashSet<(u32, u32)> = HashSet::new();
    let mut sorted_var_ids: Vec<u32> = rewritten_vars.keys().copied().collect();
    sorted_var_ids.sort_unstable();
    for var_id in sorted_var_ids {
        let (orig_ty, new_ty, sc) = rewritten_vars[&var_id];
        ensure_ptr(
            sc,
            new_ty,
            orig_ty,
            &mut all_ptr_by_key,
            &mut new_ptrs_after_pointee,
            &mut fresh,
        );
        reserve_sub_ptrs(
            orig_ty,
            sc,
            &int_vectors,
            &arrays,
            &runtime_arrays,
            &structs,
            &affected_struct_fields,
            &cloned_types,
            &mut all_ptr_by_key,
            &mut new_ptrs_after_pointee,
            &mut visited_ptrs,
            &mut fresh,
        );
    }

    let const_id_for = |val: u32| -> Result<u32> {
        new_consts
            .get(&val)
            .copied()
            .ok_or_else(|| anyhow!("missing constant {val} during atomic vector lowering"))
    };

    /// Translate optional SPIR-V Memory Operands on a whole-vector/composite `OpLoad`/`OpStore`
    /// into valid operands for each decomposed scalar/member access, clamping `Aligned` to `<= 4`.
    fn scalar_memory_operands(raw: &[u32], is_store: bool) -> Result<Vec<u32>> {
        if raw.is_empty() {
            return Ok(Vec::new());
        }
        let mask = raw[0];
        const VOLATILE: u32 = 0x01;
        const ALIGNED: u32 = 0x02;
        const NONTEMPORAL: u32 = 0x04;
        const MAKE_POINTER_AVAILABLE: u32 = 0x08;
        const MAKE_POINTER_VISIBLE: u32 = 0x10;
        const NON_PRIVATE_POINTER: u32 = 0x20;
        const SUPPORTED: u32 = VOLATILE
            | ALIGNED
            | NONTEMPORAL
            | MAKE_POINTER_AVAILABLE
            | MAKE_POINTER_VISIBLE
            | NON_PRIVATE_POINTER;
        if mask & !SUPPORTED != 0 {
            bail!(
                "unsupported SPIR-V memory operand mask 0x{mask:x} on decomposed {}",
                if is_store { "OpStore" } else { "OpLoad" }
            );
        }
        let mut out = Vec::with_capacity(raw.len());
        out.push(mask);
        let mut idx = 1usize;
        if mask & ALIGNED != 0 {
            let Some(&align) = raw.get(idx) else {
                bail!("malformed SPIR-V Aligned memory operand");
            };
            out.push(align.min(4));
            idx += 1;
        }
        if mask & MAKE_POINTER_AVAILABLE != 0 {
            let Some(&scope) = raw.get(idx) else {
                bail!("malformed SPIR-V MakePointerAvailable memory operand");
            };
            out.push(scope);
            idx += 1;
        }
        if mask & MAKE_POINTER_VISIBLE != 0 {
            let Some(&scope) = raw.get(idx) else {
                bail!("malformed SPIR-V MakePointerVisible memory operand");
            };
            out.push(scope);
            idx += 1;
        }
        if idx != raw.len() {
            bail!("unexpected trailing SPIR-V memory operand words");
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_decomposed_load(
        out: &mut Vec<u32>,
        ptr_id: u32,
        orig_ty: u32,
        sc: u32,
        result_id: u32,
        mem_ops: &[u32],
        int_vectors: &HashMap<u32, (u32, u32)>,
        arrays: &HashMap<u32, (u32, u32)>,
        structs: &HashMap<u32, Vec<u32>>,
        affected_struct_fields: &HashMap<(bool, u32), BTreeSet<usize>>,
        int_constants: &HashMap<u32, u32>,
        cloned_types: &HashMap<(u32, bool), u32>,
        all_ptr_by_key: &HashMap<(u32, u32), u32>,
        const_id_for: &dyn Fn(u32) -> Result<u32>,
        fresh: &mut dyn FnMut() -> u32,
    ) -> Result<()> {
        let needs_stride = sc != storage_class::WORKGROUP;
        if let Some(&(scalar_id, count)) = int_vectors.get(&orig_ty)
            && cloned_types.contains_key(&(orig_ty, needs_stride))
        {
            let scalar_ptr_ty = all_ptr_by_key[&(sc, scalar_id)];
            let mut comps = Vec::with_capacity(count as usize);
            for k in 0..count {
                let c_k = const_id_for(k)?;
                let p_k = fresh();
                out.extend([
                    spirv::encode_header(5, spv_op::ACCESS_CHAIN),
                    scalar_ptr_ty,
                    p_k,
                    ptr_id,
                    c_k,
                ]);
                let v_k = fresh();
                out.extend([
                    spirv::encode_header(4 + mem_ops.len(), spv_op::LOAD),
                    scalar_id,
                    v_k,
                    p_k,
                ]);
                out.extend_from_slice(mem_ops);
                comps.push(v_k);
            }
            out.extend([
                spirv::encode_header(3 + comps.len(), spv_op::COMPOSITE_CONSTRUCT),
                orig_ty,
                result_id,
            ]);
            out.extend(comps);
            return Ok(());
        }
        if let Some(members) = structs.get(&orig_ty)
            && cloned_types.contains_key(&(orig_ty, needs_stride))
        {
            let affected = affected_struct_fields.get(&(needs_stride, orig_ty));
            let mut vals = Vec::with_capacity(members.len());
            for (idx, &m_ty) in members.iter().enumerate() {
                let field_rewritten = affected.is_some_and(|s| s.contains(&idx))
                    && cloned_types.contains_key(&(m_ty, needs_stride));
                let c_idx = const_id_for(idx as u32)?;
                let m_pointee = if field_rewritten {
                    cloned_types[&(m_ty, needs_stride)]
                } else {
                    m_ty
                };
                let m_ptr_ty = all_ptr_by_key[&(sc, m_pointee)];
                let p_m = fresh();
                out.extend([
                    spirv::encode_header(5, spv_op::ACCESS_CHAIN),
                    m_ptr_ty,
                    p_m,
                    ptr_id,
                    c_idx,
                ]);
                let v_m = fresh();
                if field_rewritten {
                    emit_decomposed_load(
                        out,
                        p_m,
                        m_ty,
                        sc,
                        v_m,
                        mem_ops,
                        int_vectors,
                        arrays,
                        structs,
                        affected_struct_fields,
                        int_constants,
                        cloned_types,
                        all_ptr_by_key,
                        const_id_for,
                        fresh,
                    )?;
                } else {
                    out.extend([
                        spirv::encode_header(4 + mem_ops.len(), spv_op::LOAD),
                        m_ty,
                        v_m,
                        p_m,
                    ]);
                    out.extend_from_slice(mem_ops);
                }
                vals.push(v_m);
            }
            out.extend([
                spirv::encode_header(3 + vals.len(), spv_op::COMPOSITE_CONSTRUCT),
                orig_ty,
                result_id,
            ]);
            out.extend(vals);
            return Ok(());
        }
        if let Some(&(elem_ty, len_id)) = arrays.get(&orig_ty)
            && cloned_types.contains_key(&(orig_ty, needs_stride))
        {
            let Some(&arr_len) = int_constants.get(&len_id) else {
                bail!("whole-array load of non-constant-length atomic vector array is unsupported");
            };
            if arr_len > 16 {
                bail!(
                    "whole-array load of large atomic vector array (len {arr_len}) is unsupported"
                );
            }
            let e_pointee = cloned_types
                .get(&(elem_ty, needs_stride))
                .copied()
                .unwrap_or(elem_ty);
            let e_ptr_ty = all_ptr_by_key[&(sc, e_pointee)];
            let mut vals = Vec::with_capacity(arr_len as usize);
            for k in 0..arr_len {
                let c_k = const_id_for(k)?;
                let p_k = fresh();
                out.extend([
                    spirv::encode_header(5, spv_op::ACCESS_CHAIN),
                    e_ptr_ty,
                    p_k,
                    ptr_id,
                    c_k,
                ]);
                let v_k = fresh();
                emit_decomposed_load(
                    out,
                    p_k,
                    elem_ty,
                    sc,
                    v_k,
                    mem_ops,
                    int_vectors,
                    arrays,
                    structs,
                    affected_struct_fields,
                    int_constants,
                    cloned_types,
                    all_ptr_by_key,
                    const_id_for,
                    fresh,
                )?;
                vals.push(v_k);
            }
            out.extend([
                spirv::encode_header(3 + vals.len(), spv_op::COMPOSITE_CONSTRUCT),
                orig_ty,
                result_id,
            ]);
            out.extend(vals);
            return Ok(());
        }
        out.extend([
            spirv::encode_header(4 + mem_ops.len(), spv_op::LOAD),
            orig_ty,
            result_id,
            ptr_id,
        ]);
        out.extend_from_slice(mem_ops);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_decomposed_store(
        out: &mut Vec<u32>,
        ptr_id: u32,
        orig_ty: u32,
        sc: u32,
        val_id: u32,
        mem_ops: &[u32],
        int_vectors: &HashMap<u32, (u32, u32)>,
        arrays: &HashMap<u32, (u32, u32)>,
        structs: &HashMap<u32, Vec<u32>>,
        affected_struct_fields: &HashMap<(bool, u32), BTreeSet<usize>>,
        int_constants: &HashMap<u32, u32>,
        cloned_types: &HashMap<(u32, bool), u32>,
        all_ptr_by_key: &HashMap<(u32, u32), u32>,
        const_id_for: &dyn Fn(u32) -> Result<u32>,
        fresh: &mut dyn FnMut() -> u32,
    ) -> Result<()> {
        let needs_stride = sc != storage_class::WORKGROUP;
        if let Some(&(scalar_id, count)) = int_vectors.get(&orig_ty)
            && cloned_types.contains_key(&(orig_ty, needs_stride))
        {
            let scalar_ptr_ty = all_ptr_by_key[&(sc, scalar_id)];
            for k in 0..count {
                let comp = fresh();
                out.extend([
                    spirv::encode_header(5, spv_op::COMPOSITE_EXTRACT),
                    scalar_id,
                    comp,
                    val_id,
                    k,
                ]);
                let c_k = const_id_for(k)?;
                let p_k = fresh();
                out.extend([
                    spirv::encode_header(5, spv_op::ACCESS_CHAIN),
                    scalar_ptr_ty,
                    p_k,
                    ptr_id,
                    c_k,
                ]);
                out.extend([
                    spirv::encode_header(3 + mem_ops.len(), spv_op::STORE),
                    p_k,
                    comp,
                ]);
                out.extend_from_slice(mem_ops);
            }
            return Ok(());
        }
        if let Some(members) = structs.get(&orig_ty)
            && cloned_types.contains_key(&(orig_ty, needs_stride))
        {
            let affected = affected_struct_fields.get(&(needs_stride, orig_ty));
            for (idx, &m_ty) in members.iter().enumerate() {
                let field_rewritten = affected.is_some_and(|s| s.contains(&idx))
                    && cloned_types.contains_key(&(m_ty, needs_stride));
                let m_val = fresh();
                out.extend([
                    spirv::encode_header(5, spv_op::COMPOSITE_EXTRACT),
                    m_ty,
                    m_val,
                    val_id,
                    idx as u32,
                ]);
                let c_idx = const_id_for(idx as u32)?;
                let m_pointee = if field_rewritten {
                    cloned_types[&(m_ty, needs_stride)]
                } else {
                    m_ty
                };
                let m_ptr_ty = all_ptr_by_key[&(sc, m_pointee)];
                let p_m = fresh();
                out.extend([
                    spirv::encode_header(5, spv_op::ACCESS_CHAIN),
                    m_ptr_ty,
                    p_m,
                    ptr_id,
                    c_idx,
                ]);
                if field_rewritten {
                    emit_decomposed_store(
                        out,
                        p_m,
                        m_ty,
                        sc,
                        m_val,
                        mem_ops,
                        int_vectors,
                        arrays,
                        structs,
                        affected_struct_fields,
                        int_constants,
                        cloned_types,
                        all_ptr_by_key,
                        const_id_for,
                        fresh,
                    )?;
                } else {
                    out.extend([
                        spirv::encode_header(3 + mem_ops.len(), spv_op::STORE),
                        p_m,
                        m_val,
                    ]);
                    out.extend_from_slice(mem_ops);
                }
            }
            return Ok(());
        }
        if let Some(&(elem_ty, len_id)) = arrays.get(&orig_ty)
            && cloned_types.contains_key(&(orig_ty, needs_stride))
        {
            let Some(&arr_len) = int_constants.get(&len_id) else {
                bail!(
                    "whole-array store of non-constant-length atomic vector array is unsupported"
                );
            };
            if arr_len > 16 {
                bail!(
                    "whole-array store of large atomic vector array (len {arr_len}) is unsupported"
                );
            }
            let e_pointee = cloned_types
                .get(&(elem_ty, needs_stride))
                .copied()
                .unwrap_or(elem_ty);
            let e_ptr_ty = all_ptr_by_key[&(sc, e_pointee)];
            for k in 0..arr_len {
                let elem_val = fresh();
                out.extend([
                    spirv::encode_header(5, spv_op::COMPOSITE_EXTRACT),
                    elem_ty,
                    elem_val,
                    val_id,
                    k,
                ]);
                let c_k = const_id_for(k)?;
                let p_k = fresh();
                out.extend([
                    spirv::encode_header(5, spv_op::ACCESS_CHAIN),
                    e_ptr_ty,
                    p_k,
                    ptr_id,
                    c_k,
                ]);
                emit_decomposed_store(
                    out,
                    p_k,
                    elem_ty,
                    sc,
                    elem_val,
                    mem_ops,
                    int_vectors,
                    arrays,
                    structs,
                    affected_struct_fields,
                    int_constants,
                    cloned_types,
                    all_ptr_by_key,
                    const_id_for,
                    fresh,
                )?;
            }
            return Ok(());
        }
        out.extend([
            spirv::encode_header(3 + mem_ops.len(), spv_op::STORE),
            ptr_id,
            val_id,
        ]);
        out.extend_from_slice(mem_ops);
        Ok(())
    }

    // Emit rewritten SPIR-V stream while preserving strict SPIR-V section ordering.
    let mut out = Vec::with_capacity(words.len() + 128);
    out.extend_from_slice(&words[..spirv::HEADER_WORDS]);

    let mut emitted_names = false;
    let mut emitted_decorations = false;
    let mut emitted_consts = false;
    let mut in_function = false;
    // Active pointer values pointing into a rewritten type: ptr_val_id -> (orig_pointee_ty, sc)
    let mut active_rewritten_ptrs: HashMap<u32, (u32, u32)> = HashMap::new();
    for (&var_id, &(orig_ty, _, sc)) in &rewritten_vars {
        active_rewritten_ptrs.insert(var_id, (orig_ty, sc));
    }

    let emit_cloned_names = |out: &mut Vec<u32>| {
        for &(new_id, orig_id, is_vec_array) in &cloned_origin {
            if is_vec_array {
                continue;
            }
            if let Some(names) = type_names.get(&orig_id) {
                for &n in names {
                    out.push(n[0]);
                    out.push(new_id);
                    out.extend_from_slice(&n[2..]);
                }
            }
            if let Some(mnames) = member_names.get(&orig_id) {
                for &mn in mnames {
                    out.push(mn[0]);
                    out.push(new_id);
                    out.extend_from_slice(&mn[2..]);
                }
            }
        }
    };

    let emit_cloned_decorations = |out: &mut Vec<u32>| {
        for &(new_id, orig_id, is_vec_array) in &cloned_origin {
            if is_vec_array {
                // Check whether this VecAsArray needs ArrayStride 4.
                let needs_stride = cloned_types.get(&(orig_id, true)) == Some(&new_id);
                if needs_stride {
                    out.extend([
                        spirv::encode_header(4, spv_op::DECORATE),
                        new_id,
                        decoration::ARRAY_STRIDE,
                        4,
                    ]);
                }
                continue;
            }
            if let Some(decs) = type_decorations.get(&orig_id) {
                for &d in decs {
                    out.push(d[0]);
                    out.push(new_id);
                    out.extend_from_slice(&d[2..]);
                }
            }
            if let Some(mdecs) = member_decorations.get(&orig_id) {
                for &md in mdecs {
                    out.push(md[0]);
                    out.push(new_id);
                    out.extend_from_slice(&md[2..]);
                }
            }
        }
    };

    for &i in &list {
        let op = spirv::opcode(i[0]);

        // Emit cloned OpName / OpMemberName at the end of the debug-names subsection
        // (before OpModuleProcessed, any annotation instruction, or the first type).
        if !emitted_names
            && (matches!(
                op,
                spv_op::MODULE_PROCESSED
                    | spv_op::DECORATE
                    | spv_op::MEMBER_DECORATE
                    | spv_op::DECORATION_GROUP
                    | spv_op::GROUP_DECORATE
                    | spv_op::GROUP_MEMBER_DECORATE
                    | spv_op::DECORATE_ID
                    | spv_op::DECORATE_STRING
                    | spv_op::MEMBER_DECORATE_STRING
            ) || (spv_op::TYPE_VOID..=spv_op::TYPE_FORWARD_POINTER).contains(&op))
        {
            emitted_names = true;
            emit_cloned_names(&mut out);
        }

        // Emit cloned OpDecorate / OpMemberDecorate at the start of the annotations section
        // (or right before the first type if the module had no annotations).
        if !emitted_decorations
            && (matches!(
                op,
                spv_op::DECORATE
                    | spv_op::MEMBER_DECORATE
                    | spv_op::DECORATION_GROUP
                    | spv_op::GROUP_DECORATE
                    | spv_op::GROUP_MEMBER_DECORATE
                    | spv_op::DECORATE_ID
                    | spv_op::DECORATE_STRING
                    | spv_op::MEMBER_DECORATE_STRING
            ) || (spv_op::TYPE_VOID..=spv_op::TYPE_FORWARD_POINTER).contains(&op))
        {
            emitted_decorations = true;
            emit_cloned_decorations(&mut out);
        }

        match op {
            spv_op::TYPE_INT if i.len() == 4 && i[1] == const_int_ty => {
                out.extend_from_slice(i);
                if !emitted_consts {
                    emitted_consts = true;
                    for (&val, &cid) in &new_consts {
                        out.extend([
                            spirv::encode_header(4, spv_op::CONSTANT),
                            const_int_ty,
                            cid,
                            val,
                        ]);
                    }
                }
                if let Some(ptrs) = new_ptrs_after_pointee.get(&i[1]) {
                    for &(pid, sc, pointee) in ptrs {
                        out.extend([
                            spirv::encode_header(4, spv_op::TYPE_POINTER),
                            pid,
                            sc,
                            pointee,
                        ]);
                    }
                }
            }
            spv_op::TYPE_INT
            | spv_op::TYPE_FLOAT
            | spv_op::TYPE_BOOL
            | spv_op::TYPE_VECTOR
            | spv_op::TYPE_MATRIX
            | spv_op::TYPE_ARRAY
            | spv_op::TYPE_RUNTIME_ARRAY
            | spv_op::TYPE_STRUCT => {
                out.extend_from_slice(i);
                let orig_ty = i[1];
                if let Some(defs) = cloned_after_orig.get(&orig_ty) {
                    for def in defs {
                        match def {
                            ClonedTypeDef::VecAsArray {
                                new_id,
                                scalar_id,
                                len_const_id,
                                ..
                            } => {
                                out.extend([
                                    spirv::encode_header(4, spv_op::TYPE_ARRAY),
                                    *new_id,
                                    *scalar_id,
                                    *len_const_id,
                                ]);
                            }
                            ClonedTypeDef::Array {
                                new_id,
                                new_elem,
                                len_id,
                            } => {
                                out.extend([
                                    spirv::encode_header(4, spv_op::TYPE_ARRAY),
                                    *new_id,
                                    *new_elem,
                                    *len_id,
                                ]);
                            }
                            ClonedTypeDef::RuntimeArray { new_id, new_elem } => {
                                out.extend([
                                    spirv::encode_header(3, spv_op::TYPE_RUNTIME_ARRAY),
                                    *new_id,
                                    *new_elem,
                                ]);
                            }
                            ClonedTypeDef::Struct { new_id, members } => {
                                out.push(spirv::encode_header(
                                    2 + members.len(),
                                    spv_op::TYPE_STRUCT,
                                ));
                                out.push(*new_id);
                                out.extend_from_slice(members);
                            }
                        }
                    }
                }
                if let Some(ptrs) = new_ptrs_after_pointee.get(&orig_ty) {
                    for &(pid, sc, pointee) in ptrs {
                        out.extend([
                            spirv::encode_header(4, spv_op::TYPE_POINTER),
                            pid,
                            sc,
                            pointee,
                        ]);
                    }
                }
            }
            spv_op::VARIABLE if i.len() >= 4 && rewritten_vars.contains_key(&i[2]) => {
                let (_, new_ty, sc) = rewritten_vars[&i[2]];
                let new_ptr_ty = all_ptr_by_key[&(sc, new_ty)];
                out.push(i[0]);
                out.push(new_ptr_ty);
                out.extend_from_slice(&i[2..]);
            }
            spv_op::FUNCTION => {
                in_function = true;
                out.extend_from_slice(i);
            }
            spv_op::FUNCTION_END => {
                in_function = false;
                out.extend_from_slice(i);
            }
            spv_op::ACCESS_CHAIN | spv_op::IN_BOUNDS_ACCESS_CHAIN
                if i.len() >= 4 && active_rewritten_ptrs.contains_key(&i[3]) =>
            {
                let (mut cur_orig_ty, sc) = active_rewritten_ptrs[&i[3]];
                let needs_stride = sc != storage_class::WORKGROUP;
                let mut valid = true;
                for &idx in &i[4..] {
                    if let Some(&(scalar_id, _)) = int_vectors.get(&cur_orig_ty) {
                        cur_orig_ty = scalar_id;
                    } else if let Some(&(elem, _)) = arrays.get(&cur_orig_ty) {
                        cur_orig_ty = elem;
                    } else if let Some(&elem) = runtime_arrays.get(&cur_orig_ty) {
                        cur_orig_ty = elem;
                    } else if let Some(members) = structs.get(&cur_orig_ty) {
                        if let Some(&field_idx) = int_constants.get(&idx)
                            && let Some(&m_ty) = members.get(field_idx as usize)
                            && affected_struct_fields
                                .get(&(needs_stride, cur_orig_ty))
                                .is_some_and(|s| s.contains(&(field_idx as usize)))
                        {
                            cur_orig_ty = m_ty;
                        } else {
                            valid = false;
                            break;
                        }
                    } else {
                        valid = false;
                        break;
                    }
                }
                if valid && let Some(&new_pointee) = cloned_types.get(&(cur_orig_ty, needs_stride))
                {
                    let new_ptr_ty = all_ptr_by_key[&(sc, new_pointee)];
                    active_rewritten_ptrs.insert(i[2], (cur_orig_ty, sc));
                    out.push(i[0]);
                    out.push(new_ptr_ty);
                    out.extend_from_slice(&i[2..]);
                } else {
                    // Pointer now targets an unchanged leaf (e.g. scalar uint/int or untouched
                    // sibling struct field); original result pointer type is already exact.
                    out.extend_from_slice(i);
                }
            }
            spv_op::COPY_OBJECT if i.len() == 4 && active_rewritten_ptrs.contains_key(&i[3]) => {
                let (orig_ty, sc) = active_rewritten_ptrs[&i[3]];
                let needs_stride = sc != storage_class::WORKGROUP;
                if let Some(&new_pointee) = cloned_types.get(&(orig_ty, needs_stride)) {
                    let new_ptr_ty = all_ptr_by_key[&(sc, new_pointee)];
                    active_rewritten_ptrs.insert(i[2], (orig_ty, sc));
                    out.push(i[0]);
                    out.push(new_ptr_ty);
                    out.extend_from_slice(&i[2..]);
                } else {
                    out.extend_from_slice(i);
                }
            }
            spv_op::LOAD if i.len() >= 4 && active_rewritten_ptrs.contains_key(&i[3]) => {
                let (orig_ty, sc) = active_rewritten_ptrs[&i[3]];
                let mem_ops = scalar_memory_operands(&i[4..], false)?;
                emit_decomposed_load(
                    &mut out,
                    i[3],
                    orig_ty,
                    sc,
                    i[2],
                    &mem_ops,
                    &int_vectors,
                    &arrays,
                    &structs,
                    &affected_struct_fields,
                    &int_constants,
                    &cloned_types,
                    &all_ptr_by_key,
                    &const_id_for,
                    &mut fresh,
                )?;
            }
            spv_op::STORE if i.len() >= 3 && active_rewritten_ptrs.contains_key(&i[1]) => {
                let (orig_ty, sc) = active_rewritten_ptrs[&i[1]];
                let mem_ops = scalar_memory_operands(&i[3..], true)?;
                emit_decomposed_store(
                    &mut out,
                    i[1],
                    orig_ty,
                    sc,
                    i[2],
                    &mem_ops,
                    &int_vectors,
                    &arrays,
                    &structs,
                    &affected_struct_fields,
                    &int_constants,
                    &cloned_types,
                    &all_ptr_by_key,
                    &const_id_for,
                    &mut fresh,
                )?;
            }
            spv_op::COPY_MEMORY | spv_op::COPY_MEMORY_SIZED
                if i.len() >= 3
                    && (active_rewritten_ptrs.contains_key(&i[1])
                        || active_rewritten_ptrs.contains_key(&i[2])) =>
            {
                bail!(
                    "OpCopyMemory on an atomically accessed integer vector variable is unsupported"
                );
            }
            spv_op::FUNCTION_CALL
                if i.len() >= 4
                    && i[4..]
                        .iter()
                        .any(|arg| active_rewritten_ptrs.contains_key(arg)) =>
            {
                bail!(
                    "passing an atomically accessed integer vector pointer to a function is unsupported"
                );
            }
            _ => {
                if in_function && consumes_rewritten_ptr(op, i, &active_rewritten_ptrs) {
                    bail!(
                        "unsupported SPIR-V opcode {op} consuming an atomically accessed integer vector pointer"
                    );
                }
                out.extend_from_slice(i);
            }
        }
    }

    out[spirv::BOUND_WORD] = bound;
    Ok(out)
}

/// Returns `true` if a function-body instruction not explicitly rewritten above consumes an
/// active rewritten pointer in one of its ID operand positions (avoiding literal-word false
/// positives on instructions such as `OpExtInst` or `OpCompositeExtract`).
fn consumes_rewritten_ptr(
    op: u32,
    i: &[u32],
    active_rewritten_ptrs: &HashMap<u32, (u32, u32)>,
) -> bool {
    const PTR_ACCESS_CHAIN: u32 = 67;
    const IN_BOUNDS_PTR_ACCESS_CHAIN: u32 = 70;
    const CONVERT_PTR_TO_U: u32 = 117;
    const PTR_CAST_TO_GENERIC: u32 = 121;
    const GENERIC_CAST_TO_PTR: u32 = 122;
    const GENERIC_CAST_TO_PTR_EXPLICIT: u32 = 123;
    const PTR_EQUAL: u32 = 401;
    const PTR_NOT_EQUAL: u32 = 402;
    const PTR_DIFF: u32 = 403;
    const ATOMIC_FMIN_EXT: u32 = 5614;
    const ATOMIC_FMAX_EXT: u32 = 5615;
    const ATOMIC_FADD_EXT: u32 = 6035;

    let has = |id: &u32| active_rewritten_ptrs.contains_key(id);
    match op {
        spv_op::PHI => i.get(3..).is_some_and(|ops| ops.iter().step_by(2).any(has)),
        spv_op::SELECT => i.get(4..).is_some_and(|ops| ops.iter().any(has)),
        PTR_ACCESS_CHAIN
        | IN_BOUNDS_PTR_ACCESS_CHAIN
        | CONVERT_PTR_TO_U
        | PTR_CAST_TO_GENERIC
        | GENERIC_CAST_TO_PTR
        | GENERIC_CAST_TO_PTR_EXPLICIT
        | spv_op::BITCAST
        | spv_op::ATOMIC_LOAD
        | 229..=spv_op::ATOMIC_XOR
        | ATOMIC_FMIN_EXT
        | ATOMIC_FMAX_EXT
        | ATOMIC_FADD_EXT => i.get(3).is_some_and(has),
        spv_op::ATOMIC_STORE
        | spv_op::RETURN_VALUE
        | spv_op::LIFETIME_START
        | spv_op::LIFETIME_STOP => i.get(1).is_some_and(has),
        spv_op::STORE => i.get(2).is_some_and(has),
        PTR_EQUAL | PTR_NOT_EQUAL | PTR_DIFF | spv_op::COMPOSITE_CONSTRUCT => {
            i.get(3..).is_some_and(|ops| ops.iter().any(has))
        }
        spv_op::COMPOSITE_INSERT => i.get(3).is_some_and(has) || i.get(4).is_some_and(has),
        spv_op::EXT_INST => i.get(5..).is_some_and(|ops| ops.iter().any(has)),
        _ => false,
    }
}
