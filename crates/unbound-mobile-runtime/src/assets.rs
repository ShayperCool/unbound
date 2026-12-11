//! Shared mobile path resolution and RGBA8 image helpers (`flip_rows_rgba8`,
//! `dilate_transparent_edges_rgba8`).
//!
//! Binary `.utex` and `.umesh` container encoding/decoding lives exclusively in
//! `crates/unbound-bundle` (`unbound_bundle::utex` and `unbound_bundle::umesh`).

use std::path::{Path, PathBuf};

/// Resolves a packed relative asset path under `<data_dir>/unbound/<rel_path>` with fallback to
/// `<data_dir>/<rel_path>`.
pub fn resolve_unbound_path(data_dir: &Path, rel_path: &str) -> PathBuf {
    let clean = rel_path.trim_start_matches('/');
    let under_unbound = data_dir.join("unbound").join(clean);
    if under_unbound.is_file() {
        under_unbound
    } else {
        data_dir.join(clean)
    }
}

/// Flips RGBA8 pixel rows vertically in place (converting top-down image rows to Unity bottom-up
/// texture coordinates).
pub fn flip_rows_rgba8(data: &mut [u8], width: usize, height: usize) {
    let row_bytes = width * 4;
    if row_bytes == 0 || height < 2 || data.len() < row_bytes * height {
        return;
    }
    for y in 0..(height / 2) {
        let top = y * row_bytes;
        let bot = (height - 1 - y) * row_bytes;
        let (left, right) = data.split_at_mut(bot);
        left[top..top + row_bytes].swap_with_slice(&mut right[..row_bytes]);
    }
}

/// Dilates opaque RGB colors into adjacent `alpha == 0` pixels (2-pass 8-neighbor bleed) for
/// uncompressed straight-alpha sprites so GPU bilinear filtering does not bleed black halos.
pub fn dilate_transparent_edges_rgba8(rgba: &mut [u8], width: u32, height: u32) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return;
    }
    let mut has_transparent = false;
    let mut has_opaque = false;
    for px in rgba.chunks_exact(4) {
        if px[3] == 0 {
            has_transparent = true;
        } else {
            has_opaque = true;
        }
        if has_transparent && has_opaque {
            break;
        }
    }
    if !has_transparent || !has_opaque {
        return;
    }
    let mut filled = vec![false; w * h];
    for i in 0..(w * h) {
        filled[i] = rgba[i * 4 + 3] != 0;
    }
    let mut next_filled = filled.clone();
    let mut src_rgb = vec![0u8; w * h * 3];
    for _pass in 0..2 {
        for i in 0..(w * h) {
            src_rgb[i * 3] = rgba[i * 4];
            src_rgb[i * 3 + 1] = rgba[i * 4 + 1];
            src_rgb[i * 3 + 2] = rgba[i * 4 + 2];
        }
        let mut changed = false;
        for y in 0..h {
            let y0 = y.saturating_sub(1);
            let y1 = (y + 1).min(h - 1);
            for x in 0..w {
                let idx = y * w + x;
                if filled[idx] {
                    continue;
                }
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(w - 1);
                let (mut sr, mut sg, mut sb, mut count) = (0u32, 0u32, 0u32, 0u32);
                for ny in y0..=y1 {
                    for nx in x0..=x1 {
                        let nidx = ny * w + nx;
                        if filled[nidx] {
                            sr += u32::from(src_rgb[nidx * 3]);
                            sg += u32::from(src_rgb[nidx * 3 + 1]);
                            sb += u32::from(src_rgb[nidx * 3 + 2]);
                            count += 1;
                        }
                    }
                }
                if count > 0 {
                    rgba[idx * 4] = (sr / count) as u8;
                    rgba[idx * 4 + 1] = (sg / count) as u8;
                    rgba[idx * 4 + 2] = (sb / count) as u8;
                    next_filled[idx] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
        filled.copy_from_slice(&next_filled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flip_rows_swaps_top_and_bottom_rows() {
        let mut img = vec![
            1, 2, 3, 4, // row 0
            5, 6, 7, 8, // row 1
        ];
        flip_rows_rgba8(&mut img, 1, 2);
        assert_eq!(img, vec![5, 6, 7, 8, 1, 2, 3, 4]);
    }

    #[test]
    fn dilate_transparent_edges_bleeds_adjacent_opaque_rgb() {
        // 2x1: pixel 0 is opaque red, pixel 1 is transparent black.
        let mut rgba = vec![200, 100, 50, 255, 0, 0, 0, 0];
        dilate_transparent_edges_rgba8(&mut rgba, 2, 1);
        assert_eq!(&rgba[4..8], &[200, 100, 50, 0]);
    }
}
