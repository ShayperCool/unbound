//! Particle sort order computation (`ParticleSystemSortMode`).

use super::math::{dot3, mat_mul_point3x4, particle_age01};
use super::types::*;
use crate::particles::{FLAG_ORPHAN_TRAIL, NativeParticle, vec3_sqr_mag, vec3_sub};

// ---------------------------------------------------------------------------
// Sorting (`Order`)
// ---------------------------------------------------------------------------

#[inline(always)]
fn float_to_sort_key(f: f32) -> u32 {
    let raw = f.to_bits();
    let abs_raw = raw & 0x7FFF_FFFF;
    let is_nan = abs_raw > 0x7F80_0000;
    let bits = if abs_raw == 0 { 0u32 } else { raw };
    let sign_mask = ((bits as i32) >> 31) as u32;
    let key = bits ^ (sign_mask | 0x8000_0000);
    if is_nan { 0 } else { key }
}

const RADIX_THRESHOLD: usize = 64;

#[inline]
fn radix_pass_11(src: &[u64], dst: &mut [u64], shift: u32, hist: &mut [u32; 2048]) {
    assert_eq!(src.len(), dst.len());
    hist.fill(0);
    for &packed in src {
        let bucket = ((packed >> shift) & 0x7FF) as usize;
        // SAFETY: `bucket < 2048`.
        unsafe { *hist.get_unchecked_mut(bucket) += 1 };
    }
    let mut sum = 0u32;
    for slot in hist.iter_mut() {
        let c = *slot;
        *slot = sum;
        sum += c;
    }
    let dst_ptr = dst.as_mut_ptr();
    for &packed in src {
        let bucket = ((packed >> shift) & 0x7FF) as usize;
        unsafe {
            let pos = hist.get_unchecked_mut(bucket);
            *dst_ptr.add(*pos as usize) = packed;
            *pos += 1;
        }
    }
}

#[inline]
fn radix_pass_10(src: &[u64], dst: &mut [u64], shift: u32, hist: &mut [u32; 1024]) {
    assert_eq!(src.len(), dst.len());
    hist.fill(0);
    for &packed in src {
        let bucket = ((packed >> shift) & 0x3FF) as usize;
        // SAFETY: `bucket < 1024`.
        unsafe { *hist.get_unchecked_mut(bucket) += 1 };
    }
    let mut sum = 0u32;
    for slot in hist.iter_mut() {
        let c = *slot;
        *slot = sum;
        sum += c;
    }
    let dst_ptr = dst.as_mut_ptr();
    for &packed in src {
        let bucket = ((packed >> shift) & 0x3FF) as usize;
        unsafe {
            let pos = hist.get_unchecked_mut(bucket);
            *dst_ptr.add(*pos as usize) = packed;
            *pos += 1;
        }
    }
}

#[inline(always)]
fn emit_order_from_packed(sorted: &[u64], out_order: &mut Vec<i32>) {
    let n = sorted.len();
    out_order.clear();
    out_order.reserve(n);
    unsafe {
        let dst = out_order.as_mut_ptr();
        for (idx, &packed) in sorted.iter().enumerate() {
            *dst.add(idx) = (packed & 0xFFFF_FFFF) as i32;
        }
        out_order.set_len(n);
    }
}

pub(crate) fn compute_sort_order(
    particles: &[NativeParticle],
    sort_mode: u8,
    to_world: &[f32; 16],
    view: &NativeParticleView,
    out_order: &mut Vec<i32>,
    sort_keys: &mut Vec<u64>,
    sort_scratch: &mut Vec<u64>,
) -> usize {
    out_order.clear();
    if sort_mode == SORT_MODE_NONE {
        out_order.reserve(particles.len());
        for (i, p) in particles.iter().enumerate() {
            if (p.flags & FLAG_ORPHAN_TRAIL) == 0 {
                out_order.push(i as i32);
            }
        }
        return out_order.len();
    }

    sort_keys.clear();
    sort_keys.reserve(particles.len());
    let ortho = view.orthographic != 0;
    let mut key_or = 0u32;
    let mut key_and = u32::MAX;

    macro_rules! push_key {
        ($i:expr, $key:expr) => {{
            let sk = float_to_sort_key($key);
            key_or |= sk;
            key_and &= sk;
            sort_keys.push(((sk as u64) << 32) | ($i as u32 as u64));
        }};
    }

    // Hoist `sort_mode` and `ortho` dispatch outside the per-particle loop.
    match sort_mode {
        SORT_MODE_DISTANCE if !ortho => {
            let vp = view.position;
            for (i, p) in particles.iter().enumerate() {
                if (p.flags & FLAG_ORPHAN_TRAIL) != 0 {
                    continue;
                }
                let w = mat_mul_point3x4(to_world, p.position);
                let d = vec3_sub(w, vp);
                push_key!(i, -vec3_sqr_mag(d));
            }
        }
        SORT_MODE_DISTANCE_REVERSE if !ortho => {
            let vp = view.position;
            for (i, p) in particles.iter().enumerate() {
                if (p.flags & FLAG_ORPHAN_TRAIL) != 0 {
                    continue;
                }
                let w = mat_mul_point3x4(to_world, p.position);
                let d = vec3_sub(w, vp);
                push_key!(i, -(-vec3_sqr_mag(d)));
            }
        }
        SORT_MODE_DISTANCE | SORT_MODE_DEPTH => {
            let vp = view.position;
            let vf = view.forward;
            for (i, p) in particles.iter().enumerate() {
                if (p.flags & FLAG_ORPHAN_TRAIL) != 0 {
                    continue;
                }
                let w = mat_mul_point3x4(to_world, p.position);
                let d = vec3_sub(w, vp);
                push_key!(i, -dot3(d, vf));
            }
        }
        SORT_MODE_DISTANCE_REVERSE | SORT_MODE_DEPTH_REVERSE => {
            let vp = view.position;
            let vf = view.forward;
            for (i, p) in particles.iter().enumerate() {
                if (p.flags & FLAG_ORPHAN_TRAIL) != 0 {
                    continue;
                }
                let w = mat_mul_point3x4(to_world, p.position);
                let d = vec3_sub(w, vp);
                push_key!(i, -(-dot3(d, vf)));
            }
        }
        SORT_MODE_OLDEST_IN_FRONT => {
            for (i, p) in particles.iter().enumerate() {
                if (p.flags & FLAG_ORPHAN_TRAIL) != 0 {
                    continue;
                }
                push_key!(i, particle_age01(p));
            }
        }
        SORT_MODE_YOUNGEST_IN_FRONT => {
            for (i, p) in particles.iter().enumerate() {
                if (p.flags & FLAG_ORPHAN_TRAIL) != 0 {
                    continue;
                }
                push_key!(i, -particle_age01(p));
            }
        }
        _ => {
            for (i, p) in particles.iter().enumerate() {
                if (p.flags & FLAG_ORPHAN_TRAIL) != 0 {
                    continue;
                }
                push_key!(i, i as f32);
            }
        }
    }

    let n = sort_keys.len();
    if n <= 1 || key_or == key_and {
        emit_order_from_packed(sort_keys, out_order);
        return n;
    }

    if n < RADIX_THRESHOLD {
        sort_keys.sort_unstable();
        emit_order_from_packed(sort_keys, out_order);
        return n;
    }

    // Stable 3-pass (11-11-10-bit) LSD radix sort on ONLY the upper 32-bit float key.
    // Because entries are pushed in strictly ascending particle index `i` (lower 32 bits),
    // stability guarantees identical tie-breaking to sorting the full `u64`.
    let diff = key_or ^ key_and;
    if sort_scratch.len() < n {
        sort_scratch.resize(n, 0);
    }
    let mut in_scratch = false;
    let mut hist11 = [0u32; 2048];
    if (diff & 0x7FF) != 0 {
        radix_pass_11(sort_keys, &mut sort_scratch[..n], 32, &mut hist11);
        in_scratch = true;
    }
    if ((diff >> 11) & 0x7FF) != 0 {
        if in_scratch {
            radix_pass_11(&sort_scratch[..n], sort_keys, 43, &mut hist11);
            in_scratch = false;
        } else {
            radix_pass_11(sort_keys, &mut sort_scratch[..n], 43, &mut hist11);
            in_scratch = true;
        }
    }
    if (diff >> 22) != 0 {
        let mut hist10 = [0u32; 1024];
        if in_scratch {
            radix_pass_10(&sort_scratch[..n], sort_keys, 54, &mut hist10);
            in_scratch = false;
        } else {
            radix_pass_10(sort_keys, &mut sort_scratch[..n], 54, &mut hist10);
            in_scratch = true;
        }
    }

    let final_slice = if in_scratch {
        &sort_scratch[..n]
    } else {
        sort_keys.as_slice()
    };
    emit_order_from_packed(final_slice, out_order);
    n
}
