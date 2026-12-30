use super::lighting::{BuiltinLightStore, NativeBuiltinLight, ResolvedObjectLights};
use super::types::{
    DEFAULT_TEX_ST, ENTRY_FLAG_HAS_MODEL, GFX_DRAW_FLAG_CLIP, GFX_DRAW_FLAG_FLIP_WINDING,
    GFX_DRAW_FLAG_REUSE_PROPERTIES, GFX_OP_DRAW, GFX_OP_DRAW_INDEX_RANGE, GFX_OP_DRAW_INDEX_RANGES,
    GFX_OP_INSTANCED_BATCH, GFX_OP_KEYWORD, GFX_OP_STATE_OVERRIDE, GFX_PROP_ARRAY_KIND,
    GFX_PROP_MATRIX_KIND, GFX_PROP_TEXTURE_KIND, GFX_PROP_VECTOR_KIND, IDENTITY_MATRIX,
    INSTANCED_BATCH_HAS_LIGHTMAP_ST, LIGHT_TYPE_DIRECTIONAL, NativeDrawEntry, NativeDrawStringIds,
    NativeSlotLighting, NativeSortKey, NativeStateOverride, NativeWindProp, SLOT_LIGHT_DIRECTIONAL,
    SLOT_LIGHT_HAS_LIGHTMAP, SLOT_LIGHT_HAS_OCCLUSION, SLOT_LIGHT_HAS_REFLECTION,
    SLOT_LIGHT_HAS_SH, SLOT_LIGHT_HAS_SHADOWMASK, SLOT_LIGHT_ZERO_SH, ZERO_SH_C, ZERO_VEC4,
};

// ---------------------------------------------------------------------------
// Low-level math & binary `GfxStream` encoders
// ---------------------------------------------------------------------------

#[inline]
pub(crate) fn quantize_opaque_distance(d: f32) -> i32 {
    if d.is_nan() {
        i32::MIN
    } else if d <= 0.0 {
        0
    } else {
        (d.to_bits() as i32) >> 25
    }
}

#[inline]
pub(super) fn determinant3(m: &[f32; 16]) -> f32 {
    m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2])
        + m[8] * (m[1] * m[6] - m[5] * m[2])
}

#[inline]
pub(super) fn mix_srp_set_pass_key(variant_key: u64, winding_flip: bool, draw_mode: u32) -> u64 {
    if variant_key == 0 {
        return 0;
    }
    let mix = ((draw_mode << 1) | u32::from(winding_flip)) as u64;
    let h = (variant_key ^ mix).wrapping_mul(1_099_511_628_211);
    if h == 0 { 1 } else { h }
}

#[inline]
pub(super) fn encode_keyword(buf: &mut Vec<u8>, str_id: u32, enabled: bool) {
    if str_id == 0 {
        return;
    }
    let mut raw = [0u8; 6];
    raw[0] = GFX_OP_KEYWORD;
    raw[1..5].copy_from_slice(&str_id.to_le_bytes());
    raw[5] = u8::from(enabled);
    buf.extend_from_slice(&raw);
}

#[inline]
pub(super) fn emit_keyword_diff(
    buf: &mut Vec<u8>,
    kw_ids: &[u32; 9],
    current: &mut u32,
    target: u32,
) {
    let mut diff = *current ^ target;
    if diff == 0 {
        return;
    }
    while diff != 0 {
        let bit = diff.trailing_zeros() as usize;
        diff &= diff - 1;
        if bit < kw_ids.len() {
            let id = kw_ids[bit];
            if id != 0 {
                encode_keyword(buf, id, (target & (1u32 << bit)) != 0);
            }
        }
    }
    *current = target;
}

#[inline]
pub(super) fn encode_state_override(buf: &mut Vec<u8>, block: Option<&NativeStateOverride>) {
    let Some(b) = block.filter(|b| b.mask != 0) else {
        buf.extend_from_slice(&[GFX_OP_STATE_OVERRIDE, 0]);
        return;
    };
    buf.reserve(37);
    buf.push(GFX_OP_STATE_OVERRIDE);
    buf.push(1);
    buf.extend_from_slice(&b.mask.to_le_bytes());
    buf.extend_from_slice(&b.blend);
    buf.push(b.cull);
    buf.extend_from_slice(&b.offset_units.to_le_bytes());
    buf.extend_from_slice(&b.offset_factor.to_le_bytes());
    buf.push(b.conservative);
    buf.push(b.zwrite);
    buf.push(b.ztest);
    buf.push(b.stencil_enabled);
    buf.push(b.stencil_ref);
    buf.push(b.stencil_read_mask);
    buf.push(b.stencil_write_mask);
    buf.extend_from_slice(&b.stencil);
}

#[inline]
pub(super) fn emit_tagged_state_diff(
    buf: &mut Vec<u8>,
    tagged_blocks: &[NativeStateOverride],
    current: &mut u32,
    target: u32,
    seg_prev_srp: &mut u64,
) {
    let norm = if target > 0 {
        tagged_blocks
            .get((target as usize) - 1)
            .filter(|b| b.mask != 0)
            .map_or(0, |_| target)
    } else {
        0
    };
    if *current == norm {
        return;
    }
    *current = norm;
    let block = if norm > 0 {
        Some(&tagged_blocks[(norm as usize) - 1])
    } else {
        None
    };
    encode_state_override(buf, block);
    *seg_prev_srp = 0;
}

#[inline]
pub(super) fn encode_draw_index_range(
    buf: &mut Vec<u8>,
    first_index: u32,
    index_count: u32,
    base_vertex: i32,
) {
    buf.reserve(13);
    buf.push(GFX_OP_DRAW_INDEX_RANGE);
    buf.extend_from_slice(&first_index.to_le_bytes());
    buf.extend_from_slice(&index_count.to_le_bytes());
    buf.extend_from_slice(&base_vertex.to_le_bytes());
}

#[inline]
pub(super) fn encode_draw_index_ranges(buf: &mut Vec<u8>, ranges: &[(u32, u32)]) {
    if ranges.len() == 1 {
        encode_draw_index_range(buf, ranges[0].0, ranges[0].1, 0);
        return;
    }
    buf.reserve(5 + ranges.len() * 8);
    buf.push(GFX_OP_DRAW_INDEX_RANGES);
    buf.extend_from_slice(&(ranges.len() as u32).to_le_bytes());
    for &(first, count) in ranges {
        buf.extend_from_slice(&first.to_le_bytes());
        buf.extend_from_slice(&count.to_le_bytes());
    }
}

#[inline]
pub(super) fn encode_instanced_batch_models(
    buf: &mut Vec<u8>,
    entries: &[NativeDrawEntry],
    keys: &[NativeSortKey],
    lightmap_sts: &[[f32; 4]],
) {
    let count = keys.len() as u32;
    let has_lm_st = lightmap_sts.len() == keys.len() && !lightmap_sts.is_empty();
    let flags = if has_lm_st {
        INSTANCED_BATCH_HAS_LIGHTMAP_ST
    } else {
        0u8
    };
    let total = 6 + keys.len() * 64 + if has_lm_st { keys.len() * 16 } else { 0 };
    buf.reserve(total);

    #[cfg(target_endian = "little")]
    {
        let old_len = buf.len();
        // SAFETY: `buf.reserve(total)` guarantees `total` writable bytes starting at `old_len`.
        // On little-endian hosts, `u32` and `[f32; N]` have identical wire representation.
        unsafe {
            let mut p = buf.as_mut_ptr().add(old_len);
            *p = GFX_OP_INSTANCED_BATCH;
            p = p.add(1);
            std::ptr::write_unaligned(p.cast::<u32>(), count);
            p = p.add(4);
            *p = flags;
            p = p.add(1);
            for k in keys {
                let e = &entries[k.index as usize];
                let m = if (e.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                    &e.model
                } else {
                    &IDENTITY_MATRIX
                };
                std::ptr::copy_nonoverlapping(m.as_ptr().cast::<u8>(), p, 64);
                p = p.add(64);
            }
            if has_lm_st {
                std::ptr::copy_nonoverlapping(
                    lightmap_sts.as_ptr().cast::<u8>(),
                    p,
                    lightmap_sts.len() * 16,
                );
            }
            buf.set_len(old_len + total);
        }
    }

    #[cfg(not(target_endian = "little"))]
    {
        buf.push(GFX_OP_INSTANCED_BATCH);
        buf.extend_from_slice(&count.to_le_bytes());
        buf.push(flags);
        for k in keys {
            let e = &entries[k.index as usize];
            let m = if (e.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                &e.model
            } else {
                &IDENTITY_MATRIX
            };
            for &f in m {
                buf.extend_from_slice(&f.to_le_bytes());
            }
        }
        if has_lm_st {
            for st in lightmap_sts {
                for &f in st {
                    buf.extend_from_slice(&f.to_le_bytes());
                }
            }
        }
    }
}

#[inline]
pub(super) fn push_prop_vec4(buf: &mut Vec<u8>, str_id: u32, v: &[f32; 4]) {
    if str_id == 0 {
        return;
    }
    #[cfg(target_endian = "little")]
    {
        buf.reserve(21);
        let old_len = buf.len();
        // SAFETY: `buf.reserve(21)` guarantees 21 writable bytes at `old_len`.
        unsafe {
            let p = buf.as_mut_ptr().add(old_len);
            std::ptr::write_unaligned(p.cast::<u32>(), str_id);
            *p.add(4) = GFX_PROP_VECTOR_KIND;
            std::ptr::copy_nonoverlapping(v.as_ptr().cast::<u8>(), p.add(5), 16);
            buf.set_len(old_len + 21);
        }
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut raw = [0u8; 21];
        raw[0..4].copy_from_slice(&str_id.to_le_bytes());
        raw[4] = GFX_PROP_VECTOR_KIND;
        raw[5..9].copy_from_slice(&v[0].to_le_bytes());
        raw[9..13].copy_from_slice(&v[1].to_le_bytes());
        raw[13..17].copy_from_slice(&v[2].to_le_bytes());
        raw[17..21].copy_from_slice(&v[3].to_le_bytes());
        buf.extend_from_slice(&raw);
    }
}

#[inline]
pub(super) fn push_prop_tex(buf: &mut Vec<u8>, str_id: u32, handle: u64) {
    if str_id == 0 {
        return;
    }
    #[cfg(target_endian = "little")]
    {
        buf.reserve(29);
        let old_len = buf.len();
        // SAFETY: `buf.reserve(29)` guarantees 29 writable bytes at `old_len`.
        unsafe {
            let p = buf.as_mut_ptr().add(old_len);
            std::ptr::write_unaligned(p.cast::<u32>(), str_id);
            *p.add(4) = GFX_PROP_TEXTURE_KIND;
            std::ptr::write_unaligned(p.add(5).cast::<u64>(), handle);
            std::ptr::copy_nonoverlapping(DEFAULT_TEX_ST.as_ptr().cast::<u8>(), p.add(13), 16);
            buf.set_len(old_len + 29);
        }
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut raw = [0u8; 29];
        raw[0..4].copy_from_slice(&str_id.to_le_bytes());
        raw[4] = GFX_PROP_TEXTURE_KIND;
        raw[5..13].copy_from_slice(&handle.to_le_bytes());
        raw[13..17].copy_from_slice(&DEFAULT_TEX_ST[0].to_le_bytes());
        raw[17..21].copy_from_slice(&DEFAULT_TEX_ST[1].to_le_bytes());
        raw[21..25].copy_from_slice(&DEFAULT_TEX_ST[2].to_le_bytes());
        raw[25..29].copy_from_slice(&DEFAULT_TEX_ST[3].to_le_bytes());
        buf.extend_from_slice(&raw);
    }
}

#[inline]
pub(super) fn push_prop_matrix(buf: &mut Vec<u8>, str_id: u32, m: &[f32; 16]) {
    if str_id == 0 {
        return;
    }
    #[cfg(target_endian = "little")]
    {
        buf.reserve(69);
        let old_len = buf.len();
        // SAFETY: `buf.reserve(69)` guarantees 69 writable bytes at `old_len`.
        unsafe {
            let p = buf.as_mut_ptr().add(old_len);
            std::ptr::write_unaligned(p.cast::<u32>(), str_id);
            *p.add(4) = GFX_PROP_MATRIX_KIND;
            std::ptr::copy_nonoverlapping(m.as_ptr().cast::<u8>(), p.add(5), 64);
            buf.set_len(old_len + 69);
        }
    }
    #[cfg(not(target_endian = "little"))]
    {
        buf.reserve(69);
        buf.extend_from_slice(&str_id.to_le_bytes());
        buf.push(GFX_PROP_MATRIX_KIND);
        for &f in m {
            buf.extend_from_slice(&f.to_le_bytes());
        }
    }
}

#[inline]
pub(super) fn push_prop_vec4_array(buf: &mut Vec<u8>, str_id: u32, floats: &[f32]) {
    if str_id == 0 {
        return;
    }
    let byte_len = floats.len() * 4;
    buf.reserve(13 + byte_len);
    #[cfg(target_endian = "little")]
    {
        let old_len = buf.len();
        // SAFETY: `buf.reserve(13 + byte_len)` guarantees sufficient writable bytes at `old_len`.
        unsafe {
            let p = buf.as_mut_ptr().add(old_len);
            std::ptr::write_unaligned(p.cast::<u32>(), str_id);
            *p.add(4) = GFX_PROP_ARRAY_KIND;
            std::ptr::write_unaligned(p.add(5).cast::<u32>(), 4u32);
            std::ptr::write_unaligned(p.add(9).cast::<u32>(), floats.len() as u32);
            if byte_len > 0 {
                std::ptr::copy_nonoverlapping(floats.as_ptr().cast::<u8>(), p.add(13), byte_len);
            }
            buf.set_len(old_len + 13 + byte_len);
        }
    }
    #[cfg(not(target_endian = "little"))]
    {
        buf.extend_from_slice(&str_id.to_le_bytes());
        buf.push(GFX_PROP_ARRAY_KIND);
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(&(floats.len() as u32).to_le_bytes());
        for &f in floats {
            buf.extend_from_slice(&f.to_le_bytes());
        }
    }
}

#[inline]
pub(super) fn write_draw_header(
    buf: &mut Vec<u8>,
    mesh: u64,
    submesh: i32,
    material: u64,
    pass: i32,
    model: &[f32; 16],
    clip: Option<[f32; 4]>,
    flip_winding: bool,
) -> usize {
    let flip_flag = if flip_winding {
        GFX_DRAW_FLAG_FLIP_WINDING
    } else {
        0
    };
    #[cfg(target_endian = "little")]
    {
        const ONE_VEC4: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
        buf.reserve(134);
        let old_len = buf.len();
        // SAFETY: `buf.reserve(134)` guarantees 134 writable bytes at `old_len`.
        unsafe {
            let p = buf.as_mut_ptr().add(old_len);
            *p = GFX_OP_DRAW;
            std::ptr::write_unaligned(p.add(1).cast::<u64>(), mesh);
            std::ptr::write_unaligned(p.add(9).cast::<i32>(), submesh);
            std::ptr::write_unaligned(p.add(13).cast::<u64>(), material);
            std::ptr::write_unaligned(p.add(21).cast::<i32>(), pass);
            std::ptr::copy_nonoverlapping(model.as_ptr().cast::<u8>(), p.add(25), 64);
            std::ptr::copy_nonoverlapping(ONE_VEC4.as_ptr().cast::<u8>(), p.add(89), 16);
            if let Some(c) = clip {
                std::ptr::write_unaligned(p.add(105).cast::<u64>(), 0u64);
                *p.add(113) = GFX_DRAW_FLAG_CLIP | flip_flag;
                std::ptr::copy_nonoverlapping(c.as_ptr().cast::<u8>(), p.add(114), 16);
                std::ptr::write_unaligned(p.add(130).cast::<u32>(), 0u32);
            } else {
                // mainTexture(8) + flags(1) + clip(16) + prop_count(4) = 29 zero bytes
                std::ptr::write_bytes(p.add(105), 0, 29);
                if flip_flag != 0 {
                    *p.add(113) = flip_flag;
                }
            }
            buf.set_len(old_len + 134);
        }
        old_len + 130
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut raw = [0u8; 134];
        raw[0] = GFX_OP_DRAW;
        raw[1..9].copy_from_slice(&mesh.to_le_bytes());
        raw[9..13].copy_from_slice(&submesh.to_le_bytes());
        raw[13..21].copy_from_slice(&material.to_le_bytes());
        raw[21..25].copy_from_slice(&pass.to_le_bytes());
        for (i, &f) in model.iter().enumerate() {
            let off = 25 + i * 4;
            raw[off..off + 4].copy_from_slice(&f.to_le_bytes());
        }
        let one = 1.0f32.to_le_bytes();
        raw[89..93].copy_from_slice(&one);
        raw[93..97].copy_from_slice(&one);
        raw[97..101].copy_from_slice(&one);
        raw[101..105].copy_from_slice(&one);
        // mainTexture = 0 (105..113), flags (113), clip (114..130), prop_count = 0 (130..134)
        if let Some(c) = clip {
            raw[113] = GFX_DRAW_FLAG_CLIP | flip_flag;
            raw[114..118].copy_from_slice(&c[0].to_le_bytes());
            raw[118..122].copy_from_slice(&c[1].to_le_bytes());
            raw[122..126].copy_from_slice(&c[2].to_le_bytes());
            raw[126..130].copy_from_slice(&c[3].to_le_bytes());
        } else {
            raw[113] = flip_flag;
        }
        let prop_count_pos = buf.len() + 130;
        buf.extend_from_slice(&raw);
        prop_count_pos
    }
}

/// Fast-path `op::DRAW` encoder when zero per-draw shader properties apply.
#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn encode_draw_no_props(
    buf: &mut Vec<u8>,
    mesh: u64,
    submesh: i32,
    material: u64,
    pass: i32,
    model: &[f32; 16],
    clip: Option<[f32; 4]>,
    flip_winding: bool,
    prev_props: &mut Option<(usize, usize)>,
) {
    let _ = write_draw_header(
        buf,
        mesh,
        submesh,
        material,
        pass,
        model,
        clip,
        flip_winding,
    );
    *prev_props = None;
}

/// Fast-path `op::DRAW` encoder when the previous draw already emitted identical non-empty
/// properties (`prev_props.is_some()`), writing the 130-byte header with
/// `GFX_DRAW_FLAG_REUSE_PROPERTIES` directly and skipping property encoding + comparison.
#[inline]
#[allow(clippy::too_many_arguments)]
pub(super) fn encode_draw_reuse_props(
    buf: &mut Vec<u8>,
    mesh: u64,
    submesh: i32,
    material: u64,
    pass: i32,
    model: &[f32; 16],
    clip: Option<[f32; 4]>,
    flip_winding: bool,
) {
    let flip_flag = if flip_winding {
        GFX_DRAW_FLAG_FLIP_WINDING
    } else {
        0
    };
    #[cfg(target_endian = "little")]
    {
        const ONE_VEC4: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
        buf.reserve(130);
        let old_len = buf.len();
        // SAFETY: `buf.reserve(130)` guarantees 130 writable bytes at `old_len`.
        unsafe {
            let p = buf.as_mut_ptr().add(old_len);
            *p = GFX_OP_DRAW;
            std::ptr::write_unaligned(p.add(1).cast::<u64>(), mesh);
            std::ptr::write_unaligned(p.add(9).cast::<i32>(), submesh);
            std::ptr::write_unaligned(p.add(13).cast::<u64>(), material);
            std::ptr::write_unaligned(p.add(21).cast::<i32>(), pass);
            std::ptr::copy_nonoverlapping(model.as_ptr().cast::<u8>(), p.add(25), 64);
            std::ptr::copy_nonoverlapping(ONE_VEC4.as_ptr().cast::<u8>(), p.add(89), 16);
            std::ptr::write_unaligned(p.add(105).cast::<u64>(), 0u64);
            if let Some(c) = clip {
                *p.add(113) = GFX_DRAW_FLAG_CLIP | GFX_DRAW_FLAG_REUSE_PROPERTIES | flip_flag;
                std::ptr::copy_nonoverlapping(c.as_ptr().cast::<u8>(), p.add(114), 16);
            } else {
                *p.add(113) = GFX_DRAW_FLAG_REUSE_PROPERTIES | flip_flag;
                std::ptr::write_bytes(p.add(114), 0, 16);
            }
            buf.set_len(old_len + 130);
        }
    }
    #[cfg(not(target_endian = "little"))]
    {
        let mut raw = [0u8; 130];
        raw[0] = GFX_OP_DRAW;
        raw[1..9].copy_from_slice(&mesh.to_le_bytes());
        raw[9..13].copy_from_slice(&submesh.to_le_bytes());
        raw[13..21].copy_from_slice(&material.to_le_bytes());
        raw[21..25].copy_from_slice(&pass.to_le_bytes());
        for (i, &f) in model.iter().enumerate() {
            let off = 25 + i * 4;
            raw[off..off + 4].copy_from_slice(&f.to_le_bytes());
        }
        let one = 1.0f32.to_le_bytes();
        raw[89..93].copy_from_slice(&one);
        raw[93..97].copy_from_slice(&one);
        raw[97..101].copy_from_slice(&one);
        raw[101..105].copy_from_slice(&one);
        if let Some(c) = clip {
            raw[113] = GFX_DRAW_FLAG_CLIP | GFX_DRAW_FLAG_REUSE_PROPERTIES | flip_flag;
            raw[114..118].copy_from_slice(&c[0].to_le_bytes());
            raw[118..122].copy_from_slice(&c[1].to_le_bytes());
            raw[122..126].copy_from_slice(&c[2].to_le_bytes());
            raw[126..130].copy_from_slice(&c[3].to_le_bytes());
        } else {
            raw[113] = GFX_DRAW_FLAG_REUSE_PROPERTIES | flip_flag;
        }
        buf.extend_from_slice(&raw);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn encode_draw_ex(
    buf: &mut Vec<u8>,
    mesh: u64,
    submesh: i32,
    material: u64,
    pass: i32,
    model: &[f32; 16],
    ids: &NativeDrawStringIds,
    rendering_layer_mask: u32,
    default_rlm: u32,
    rlm_str_id: u32,
    obj_lights: Option<&ResolvedObjectLights>,
    slot_lighting: Option<&NativeSlotLighting>,
    need_lightmaps: bool,
    need_probes: bool,
    need_reflections: bool,
    flip_winding: bool,
    builtin_vertex_lights: Option<(&BuiltinLightStore, f32, f32)>,
    builtin_sh: Option<&[[f32; 4]; 7]>,
    wind_props: &[NativeWindProp],
    clip: Option<[f32; 4]>,
    prev_props: &mut Option<(usize, usize)>,
) {
    let prop_count_pos = write_draw_header(
        buf,
        mesh,
        submesh,
        material,
        pass,
        model,
        clip,
        flip_winding,
    );
    let mut prop_count = 0u32;

    if rendering_layer_mask != default_rlm && rlm_str_id != 0 {
        let rlm_f = f32::from_bits(rendering_layer_mask);
        push_prop_vec4(buf, rlm_str_id, &[rlm_f, 0.0, 0.0, 0.0]);
        prop_count += 1;
    }

    if let Some(ol) = obj_lights {
        if ids.light_data != 0 {
            push_prop_vec4(
                buf,
                ids.light_data,
                &[ol.offset, ol.count, ol.main_lit, 0.0],
            );
            prop_count += 1;
        }
        if ids.light_indices != 0 {
            push_prop_vec4_array(buf, ids.light_indices, &ol.indices);
            prop_count += 1;
        }
    }

    if let Some(sl) = slot_lighting {
        let has_lm = need_lightmaps && (sl.flags & SLOT_LIGHT_HAS_LIGHTMAP) != 0;
        if has_lm {
            if ids.lightmap_st != 0 {
                push_prop_vec4(buf, ids.lightmap_st, &sl.lightmap_st);
                prop_count += 1;
            }
            if ids.lightmap != 0 && sl.lightmap_color != 0 {
                push_prop_tex(buf, ids.lightmap, sl.lightmap_color);
                prop_count += 1;
            }
            if ids.lightmap_hdr != 0 {
                push_prop_vec4(buf, ids.lightmap_hdr, &sl.lightmap_hdr);
                prop_count += 1;
            }
            if (sl.flags & SLOT_LIGHT_DIRECTIONAL) != 0
                && sl.lightmap_dir != 0
                && ids.lightmap_ind != 0
            {
                push_prop_tex(buf, ids.lightmap_ind, sl.lightmap_dir);
                prop_count += 1;
            }
            if (sl.flags & SLOT_LIGHT_HAS_SHADOWMASK) != 0
                && sl.shadow_mask != 0
                && ids.shadow_mask != 0
            {
                push_prop_tex(buf, ids.shadow_mask, sl.shadow_mask);
                prop_count += 1;
            }
            if (sl.flags & SLOT_LIGHT_ZERO_SH) != 0 {
                for k in 0..6 {
                    if ids.sh[k] != 0 {
                        push_prop_vec4(buf, ids.sh[k], &ZERO_VEC4);
                        prop_count += 1;
                    }
                }
                if ids.sh[6] != 0 {
                    push_prop_vec4(buf, ids.sh[6], &ZERO_SH_C);
                    prop_count += 1;
                }
            }
        } else if need_probes {
            if builtin_sh.is_none() && (sl.flags & SLOT_LIGHT_HAS_SH) != 0 {
                for k in 0..7 {
                    if ids.sh[k] != 0 {
                        push_prop_vec4(buf, ids.sh[k], &sl.sh[k]);
                        prop_count += 1;
                    }
                }
            }
            if (sl.flags & SLOT_LIGHT_HAS_OCCLUSION) != 0 && ids.probes_occlusion != 0 {
                push_prop_vec4(buf, ids.probes_occlusion, &sl.probes_occlusion);
                prop_count += 1;
            }
        }

        if need_reflections && (sl.flags & SLOT_LIGHT_HAS_REFLECTION) != 0 {
            if ids.spec_cube0 != 0 && sl.spec_cube0 != 0 {
                push_prop_tex(buf, ids.spec_cube0, sl.spec_cube0);
                prop_count += 1;
            }
            if ids.spec_hdr0 != 0 {
                push_prop_vec4(buf, ids.spec_hdr0, &sl.spec_hdr0);
                prop_count += 1;
            }
            if ids.spec_min0 != 0 {
                push_prop_vec4(buf, ids.spec_min0, &sl.spec_min0);
                prop_count += 1;
            }
            if ids.spec_max0 != 0 {
                push_prop_vec4(buf, ids.spec_max0, &sl.spec_max0);
                prop_count += 1;
            }
            if ids.spec_pos0 != 0 {
                push_prop_vec4(buf, ids.spec_pos0, &sl.spec_pos0);
                prop_count += 1;
            }
            if ids.spec_cube1 != 0 && sl.spec_cube1 != 0 {
                push_prop_tex(buf, ids.spec_cube1, sl.spec_cube1);
                prop_count += 1;
            }
            if ids.spec_hdr1 != 0 {
                push_prop_vec4(buf, ids.spec_hdr1, &sl.spec_hdr1);
                prop_count += 1;
            }
            if ids.spec_min1 != 0 {
                push_prop_vec4(buf, ids.spec_min1, &sl.spec_min1);
                prop_count += 1;
            }
            if ids.spec_max1 != 0 {
                push_prop_vec4(buf, ids.spec_max1, &sl.spec_max1);
                prop_count += 1;
            }
            if ids.spec_pos1 != 0 {
                push_prop_vec4(buf, ids.spec_pos1, &sl.spec_pos1);
                prop_count += 1;
            }
        }
    }

    // Built-in ForwardBase vertex lights (`unity_4LightPosX0..unity_LightColor`).
    if let Some((store, pixel_fade, vertex_fade)) = builtin_vertex_lights {
        let mut vx = [0.0f32; 4];
        let mut vy = [0.0f32; 4];
        let mut vz = [0.0f32; 4];
        let mut atten = [0.0f32; 4];
        let mut colors = [0.0f32; 32]; // 8 Vector4s matching `ForwardLights.VertexLightProperties`
        let count = store.vertex_indices.len().min(4);
        for vi in 0..count {
            let bl = &store.lights[store.vertex_indices[vi]];
            vx[vi] = bl.prepared.position[0];
            vy[vi] = bl.prepared.position[1];
            vz[vi] = bl.prepared.position[2];
            let r2 = (bl.range * bl.range).max(1e-8);
            atten[vi] = 25.0 / r2;
            let scale = if vi == 0 && pixel_fade != 1.0 {
                1.0 - pixel_fade
            } else if vi + 1 == count {
                vertex_fade
            } else {
                1.0
            };
            colors[vi * 4] = bl.color[0] * scale;
            colors[vi * 4 + 1] = bl.color[1] * scale;
            colors[vi * 4 + 2] = bl.color[2] * scale;
            colors[vi * 4 + 3] = bl.color[3] * scale;
        }
        if ids.four_light_pos_x0 != 0 {
            push_prop_vec4(buf, ids.four_light_pos_x0, &vx);
            prop_count += 1;
        }
        if ids.four_light_pos_y0 != 0 {
            push_prop_vec4(buf, ids.four_light_pos_y0, &vy);
            prop_count += 1;
        }
        if ids.four_light_pos_z0 != 0 {
            push_prop_vec4(buf, ids.four_light_pos_z0, &vz);
            prop_count += 1;
        }
        if ids.four_light_atten0 != 0 {
            push_prop_vec4(buf, ids.four_light_atten0, &atten);
            prop_count += 1;
        }
        if ids.unity_light_color != 0 {
            push_prop_vec4_array(buf, ids.unity_light_color, &colors);
            prop_count += 1;
        }
    }

    if let Some(sh) = builtin_sh {
        for k in 0..7 {
            if ids.sh[k] != 0 {
                push_prop_vec4(buf, ids.sh[k], &sh[k]);
                prop_count += 1;
            }
        }
    }

    for wp in wind_props {
        if wp.str_id != 0 {
            push_prop_vec4(buf, wp.str_id, &wp.value);
            prop_count += 1;
        }
    }

    buf[prop_count_pos..prop_count_pos + 4].copy_from_slice(&prop_count.to_le_bytes());
    if prop_count > 0 {
        let cur_len = buf.len() - prop_count_pos;
        if let Some((prev_start, prev_len)) = *prev_props
            && prev_len == cur_len
            && buf[prev_start..prev_start + prev_len]
                == buf[prop_count_pos..prop_count_pos + cur_len]
        {
            // `flags` sits 17 bytes before `prop_count` (`raw[113]` vs `raw[130]`).
            buf[prop_count_pos - 17] |= GFX_DRAW_FLAG_REUSE_PROPERTIES;
            buf.truncate(prop_count_pos);
        } else {
            *prev_props = Some((prop_count_pos, cur_len));
        }
    } else {
        *prev_props = None;
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn encode_builtin_forward_add_draw(
    buf: &mut Vec<u8>,
    mesh: u64,
    submesh: i32,
    material: u64,
    add_pass: i32,
    model: &[f32; 16],
    bl: &NativeBuiltinLight,
    scale: f32,
    ids: &NativeDrawStringIds,
    wind_props: &[NativeWindProp],
    clip: Option<[f32; 4]>,
    flip_winding: bool,
) {
    let prop_count_pos = write_draw_header(
        buf,
        mesh,
        submesh,
        material,
        add_pass,
        model,
        clip,
        flip_winding,
    );
    let mut prop_count = 0u32;

    if ids.light_color0 != 0 {
        push_prop_vec4(
            buf,
            ids.light_color0,
            &[
                bl.color[0] * scale,
                bl.color[1] * scale,
                bl.color[2] * scale,
                bl.color[3] * scale,
            ],
        );
        prop_count += 1;
    }
    if ids.occlusion_mask_selector != 0 {
        push_prop_vec4(buf, ids.occlusion_mask_selector, &bl.occlusion_selector);
        prop_count += 1;
    }
    if ids.world_space_light_pos0 != 0 {
        let lp = if bl.prepared.light_type == LIGHT_TYPE_DIRECTIONAL {
            [-bl.forward[0], -bl.forward[1], -bl.forward[2], 0.0]
        } else {
            [
                bl.prepared.position[0],
                bl.prepared.position[1],
                bl.prepared.position[2],
                1.0,
            ]
        };
        push_prop_vec4(buf, ids.world_space_light_pos0, &lp);
        prop_count += 1;
    }
    if ids.world_to_light != 0 {
        push_prop_matrix(buf, ids.world_to_light, &bl.world_to_light);
        prop_count += 1;
    }
    if ids.light_texture0 != 0 && bl.tex0 != 0 {
        push_prop_tex(buf, ids.light_texture0, bl.tex0);
        prop_count += 1;
    }
    if ids.light_texture_b0 != 0 && bl.tex_b0 != 0 {
        push_prop_tex(buf, ids.light_texture_b0, bl.tex_b0);
        prop_count += 1;
    }

    for wp in wind_props {
        if wp.str_id != 0 {
            push_prop_vec4(buf, wp.str_id, &wp.value);
            prop_count += 1;
        }
    }

    buf[prop_count_pos..prop_count_pos + 4].copy_from_slice(&prop_count.to_le_bytes());
}
