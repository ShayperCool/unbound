//! Particle sort order computation (`ParticleSystemSortMode`).

use super::math::{dot3, mat_mul_point3x4, particle_age01};
use super::types::*;
use crate::particles::{FLAG_ORPHAN_TRAIL, NativeParticle, vec3_sqr_mag, vec3_sub};

// ---------------------------------------------------------------------------
// Sorting (`Order`)
// ---------------------------------------------------------------------------

#[inline(always)]
fn float_to_sort_key(f: f32) -> u32 {
    if f.is_nan() {
        return 0;
    }
    let bits = if f == 0.0 { 0u32 } else { f.to_bits() };
    let mask = if (bits & 0x8000_0000) != 0 {
        0xFFFF_FFFF
    } else {
        0x8000_0000
    };
    bits ^ mask
}

pub(super) fn compute_sort_order(
    particles: &[NativeParticle],
    sort_mode: u8,
    to_world: &[f32; 16],
    view: &NativeParticleView,
    out_order: &mut Vec<i32>,
    sort_keys: &mut Vec<u64>,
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
    for (i, p) in particles.iter().enumerate() {
        if (p.flags & FLAG_ORPHAN_TRAIL) != 0 {
            continue;
        }
        let key = match sort_mode {
            SORT_MODE_DISTANCE | SORT_MODE_DISTANCE_REVERSE => {
                let w = mat_mul_point3x4(to_world, p.position);
                let d = vec3_sub(w, view.position);
                let k = if ortho {
                    -dot3(d, view.forward)
                } else {
                    -vec3_sqr_mag(d)
                };
                if sort_mode == SORT_MODE_DISTANCE_REVERSE {
                    -k
                } else {
                    k
                }
            }
            SORT_MODE_DEPTH | SORT_MODE_DEPTH_REVERSE => {
                let w = mat_mul_point3x4(to_world, p.position);
                let d = vec3_sub(w, view.position);
                let k = -dot3(d, view.forward);
                if sort_mode == SORT_MODE_DEPTH_REVERSE {
                    -k
                } else {
                    k
                }
            }
            SORT_MODE_OLDEST_IN_FRONT => particle_age01(p),
            SORT_MODE_YOUNGEST_IN_FRONT => -particle_age01(p),
            _ => i as f32,
        };
        let packed = ((float_to_sort_key(key) as u64) << 32) | (i as u32 as u64);
        sort_keys.push(packed);
    }

    sort_keys.sort_unstable();

    out_order.reserve(sort_keys.len());
    for &packed in sort_keys.iter() {
        out_order.push((packed & 0xFFFF_FFFF) as i32);
    }
    out_order.len()
}
