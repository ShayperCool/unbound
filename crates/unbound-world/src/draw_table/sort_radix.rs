use super::types::NativeSortKey;

// ---------------------------------------------------------------------------
// Zero-allocation radix + MSD draw-key sorter
// ---------------------------------------------------------------------------

/// Small-slice cutoff below which direct insertion/introsort avoids radix histogram setup.
pub(super) const RADIX_SMALL_THRESHOLD: usize = 32;

/// MSD sub-bucket cutoff below which stable insertion sort on remaining fields finishes in L1.
pub(super) const MSD_INSERTION_CUTOFF: usize = 32;

/// Open-addressed hash table capacity for order-preserving `variant_key` rank compression
/// (load factor <= 0.5 for up to `VARIANT_RANK_MAX_DISTINCT` unique shader variants per pass).
pub(super) const VARIANT_RANK_TABLE_SIZE: usize = 512;
pub(super) const VARIANT_RANK_MAX_DISTINCT: usize = 256;

/// Maps signed `i32` to unsigned `u32` preserving ascending order.
#[inline(always)]
pub(super) fn i32_to_u32_asc(v: i32) -> u32 {
    (v as u32) ^ 0x8000_0000
}

/// Maps signed `i64` to unsigned `u64` preserving ascending order.
#[inline(always)]
pub(super) fn i64_to_u64_asc(v: i64) -> u64 {
    (v as u64) ^ 0x8000_0000_0000_0000
}

/// Maps `f32` to `u32` whose unsigned ordering matches `cmp_f32_csharp(a, b)` bit-for-bit:
/// all NaNs map to `0` (`< -inf`), and `-0.0` normalizes to `+0.0` (`0x8000_0000`).
#[inline(always)]
pub(super) fn f32_to_u32_asc(v: f32) -> u32 {
    if v.is_nan() {
        return 0;
    }
    let mut bits = v.to_bits();
    if bits == 0x8000_0000 {
        bits = 0;
    }
    let mask = ((bits as i32) >> 31) as u32 | 0x8000_0000;
    bits ^ mask
}

/// Maps `f32` to `u32` whose unsigned ordering matches `cmp_f32_csharp(b, a)` (descending).
#[inline(always)]
pub(super) fn f32_to_u32_desc(v: f32) -> u32 {
    !f32_to_u32_asc(v)
}

#[derive(Clone, Copy, Default)]
pub(super) struct Key32Idx {
    pub(super) key: u32,
    pub(super) idx: u32,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Key64Idx {
    pub(super) key: u64,
    pub(super) idx: u32,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Key128Idx {
    pub(super) lo: u64,
    pub(super) hi: u64,
    pub(super) idx: u32,
}

#[derive(Clone, Copy)]
pub(super) enum MsdField {
    HighKey,
    LayerOrder,
    Priority,
    QueueDist,
    QueueOnly,
    QuantizedDist,
    ShaderId,
    VariantKey,
    StateMat,
    Mesh,
    SubmeshOrStart,
}

#[derive(Clone, Copy)]
pub(super) struct MsdTask {
    pub(super) start: u32,
    pub(super) end: u32,
    pub(super) field: u8,
    pub(super) max_byte: u8,
    pub(super) from_b: bool,
}

/// Reusable scratch buffers for zero-allocation steady-state draw-key radix sorting.
#[derive(Default)]
pub(crate) struct SortScratch {
    pub(super) idx_a: Vec<u32>,
    pub(super) idx_b: Vec<u32>,
    pub(super) trans_idx: Vec<u32>,
    pub(super) word_scratch: Vec<u64>,
    pub(super) key32_a: Vec<Key32Idx>,
    pub(super) key32_b: Vec<Key32Idx>,
    pub(super) key64_a: Vec<Key64Idx>,
    pub(super) key64_b: Vec<Key64Idx>,
    pub(super) key128_a: Vec<Key128Idx>,
    pub(super) key128_b: Vec<Key128Idx>,
    pub(super) msd_stack: Vec<MsdTask>,
    pub(super) keys_out: Vec<NativeSortKey>,
}

impl SortScratch {
    pub(crate) fn clear(&mut self) {
        self.idx_a.clear();
        self.idx_a.shrink_to_fit();
        self.idx_b.clear();
        self.idx_b.shrink_to_fit();
        self.trans_idx.clear();
        self.trans_idx.shrink_to_fit();
        self.word_scratch.clear();
        self.word_scratch.shrink_to_fit();
        self.key32_a.clear();
        self.key32_a.shrink_to_fit();
        self.key32_b.clear();
        self.key32_b.shrink_to_fit();
        self.key64_a.clear();
        self.key64_a.shrink_to_fit();
        self.key64_b.clear();
        self.key64_b.shrink_to_fit();
        self.key128_a.clear();
        self.key128_a.shrink_to_fit();
        self.key128_b.clear();
        self.key128_b.shrink_to_fit();
        self.msd_stack.clear();
        self.msd_stack.shrink_to_fit();
        self.keys_out.clear();
        self.keys_out.shrink_to_fit();
    }
}

#[inline(always)]
pub(super) fn prefix_sum_in_place(hist: &mut [u32]) {
    let mut sum = 0u32;
    for h in hist.iter_mut() {
        let c = *h;
        *h = sum;
        sum += c;
    }
}

/// Fused-histogram 11-11-10 LSD radix sort over `scratch.key32_a[..n]`.
/// Returns `true` if the sorted result resides in `scratch.key32_b`, else `scratch.key32_a`.
pub(super) fn radix_sort_key32(
    scratch: &mut SortScratch,
    n: usize,
    mut h0: [u32; 2048],
    mut h1: [u32; 2048],
    mut h2: [u32; 1024],
) -> bool {
    let first = scratch.key32_a[0].key;
    let n32 = n as u32;
    let do0 = h0[(first & 0x7FF) as usize] != n32;
    let do1 = h1[((first >> 11) & 0x7FF) as usize] != n32;
    let do2 = h2[(first >> 22) as usize] != n32;
    if !(do0 || do1 || do2) {
        return false;
    }
    scratch.key32_b.resize(n, Key32Idx::default());
    let mut in_b = false;

    if do0 {
        prefix_sum_in_place(&mut h0);
        let src = &scratch.key32_a[..n];
        let dst = &mut scratch.key32_b[..n];
        for &item in src {
            let b = (item.key & 0x7FF) as usize;
            let pos = h0[b] as usize;
            h0[b] = (pos + 1) as u32;
            dst[pos] = item;
        }
        in_b = true;
    }
    if do1 {
        prefix_sum_in_place(&mut h1);
        let (src, dst) = if in_b {
            (&scratch.key32_b[..n], &mut scratch.key32_a[..n])
        } else {
            (&scratch.key32_a[..n], &mut scratch.key32_b[..n])
        };
        for &item in src {
            let b = ((item.key >> 11) & 0x7FF) as usize;
            let pos = h1[b] as usize;
            h1[b] = (pos + 1) as u32;
            dst[pos] = item;
        }
        in_b = !in_b;
    }
    if do2 {
        prefix_sum_in_place(&mut h2);
        let (src, dst) = if in_b {
            (&scratch.key32_b[..n], &mut scratch.key32_a[..n])
        } else {
            (&scratch.key32_a[..n], &mut scratch.key32_b[..n])
        };
        for &item in src {
            let b = (item.key >> 22) as usize;
            let pos = h2[b] as usize;
            h2[b] = (pos + 1) as u32;
            dst[pos] = item;
        }
        in_b = !in_b;
    }
    in_b
}

/// Fused-histogram 128-bit 8-bit LSD radix sort over `scratch.key128_a[..n]`, skipping constant bytes.
/// Returns `true` if the sorted result resides in `scratch.key128_b`, else `scratch.key128_a`.
pub(super) fn radix_sort_key128(
    scratch: &mut SortScratch,
    n: usize,
    mut h_lo: [[u32; 256]; 8],
    mut h_hi: [[u32; 256]; 8],
) -> bool {
    let first = scratch.key128_a[0];
    let n32 = n as u32;
    let mut any = false;
    let mut do_lo = [false; 8];
    let mut do_hi = [false; 8];
    for b in 0..8usize {
        let s = b * 8;
        do_lo[b] = h_lo[b][((first.lo >> s) & 0xFF) as usize] != n32;
        do_hi[b] = h_hi[b][((first.hi >> s) & 0xFF) as usize] != n32;
        any |= do_lo[b] || do_hi[b];
    }
    if !any {
        return false;
    }
    scratch.key128_b.resize(n, Key128Idx::default());
    let mut in_b = false;

    for byte in 0..8usize {
        if !do_lo[byte] {
            continue;
        }
        let shift = byte * 8;
        let hist = &mut h_lo[byte];
        prefix_sum_in_place(hist);
        let (src, dst) = if in_b {
            (&scratch.key128_b[..n], &mut scratch.key128_a[..n])
        } else {
            (&scratch.key128_a[..n], &mut scratch.key128_b[..n])
        };
        for &item in src {
            let b = ((item.lo >> shift) & 0xFF) as usize;
            let pos = hist[b] as usize;
            hist[b] = (pos + 1) as u32;
            dst[pos] = item;
        }
        in_b = !in_b;
    }
    for byte in 0..8usize {
        if !do_hi[byte] {
            continue;
        }
        let shift = byte * 8;
        let hist = &mut h_hi[byte];
        prefix_sum_in_place(hist);
        let (src, dst) = if in_b {
            (&scratch.key128_b[..n], &mut scratch.key128_a[..n])
        } else {
            (&scratch.key128_a[..n], &mut scratch.key128_b[..n])
        };
        for &item in src {
            let b = ((item.hi >> shift) & 0xFF) as usize;
            let pos = hist[b] as usize;
            hist[b] = (pos + 1) as u32;
            dst[pos] = item;
        }
        in_b = !in_b;
    }
    in_b
}

/// Fills `scratch.key32_a` via `key_fn`, builds fused 11-11-10 histograms in one pass, and
/// radix-sorts. Returns `true` if the sorted result resides in `scratch.key32_b`, else `key32_a`.
#[inline]
pub(super) fn build_and_radix_sort_key32<F: FnMut(u32) -> u32>(
    indices: &[u32],
    scratch: &mut SortScratch,
    mut key_fn: F,
) -> bool {
    let n = indices.len();
    scratch.key32_a.clear();
    scratch.key32_a.reserve(n);
    let mut h0 = [0u32; 2048];
    let mut h1 = [0u32; 2048];
    let mut h2 = [0u32; 1024];
    for &idx in indices {
        let k = key_fn(idx);
        h0[(k & 0x7FF) as usize] += 1;
        h1[((k >> 11) & 0x7FF) as usize] += 1;
        h2[(k >> 22) as usize] += 1;
        scratch.key32_a.push(Key32Idx { key: k, idx });
    }
    radix_sort_key32(scratch, n, h0, h1, h2)
}

/// Scatter helper shared by fused and unfused 11-11-11-11-10-10 LSD radix passes.
#[inline(always)]
fn scatter_key64_11bit_passes(
    scratch: &mut SortScratch,
    n: usize,
    hists: &mut [&mut [u32]],
) -> bool {
    const SHIFTS: [u32; 6] = [0, 11, 22, 33, 44, 54];
    const MASKS: [u64; 6] = [0x7FF, 0x7FF, 0x7FF, 0x7FF, 0x3FF, 0x3FF];

    let first = scratch.key64_a[0].key;
    let n32 = n as u32;
    let passes = hists.len();
    let mut do_pass = [false; 6];
    let mut any = false;
    for p in 0..passes {
        let d = ((first >> SHIFTS[p]) & MASKS[p]) as usize;
        do_pass[p] = hists[p][d] != n32;
        any |= do_pass[p];
    }
    if !any {
        return false;
    }

    scratch.key64_b.resize(n, Key64Idx::default());
    let mut in_b = false;
    for p in 0..passes {
        if !do_pass[p] {
            continue;
        }
        let hist = &mut *hists[p];
        prefix_sum_in_place(hist);
        let shift = SHIFTS[p];
        let mask = MASKS[p];
        let (src, dst) = if in_b {
            (&scratch.key64_b[..n], &mut scratch.key64_a[..n])
        } else {
            (&scratch.key64_a[..n], &mut scratch.key64_b[..n])
        };
        for &item in src {
            let b = ((item.key >> shift) & mask) as usize;
            let pos = hist[b] as usize;
            hist[b] = (pos + 1) as u32;
            dst[pos] = item;
        }
        in_b = !in_b;
    }
    in_b
}

/// Bit-trimmed 64-bit LSD radix sort over `scratch.key64_a[..n]` using 11-11-11-11-10-10
/// passes (skipping unused high passes above `max_bits` and constant digits).
fn radix_sort_key64_11bit(scratch: &mut SortScratch, n: usize, max_bits: u32) -> bool {
    // Allocate and zero only the stack histograms needed for the active pass count.
    if max_bits <= 22 {
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        for item in &scratch.key64_a[..n] {
            let k = item.key;
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
        }
        scatter_key64_11bit_passes(scratch, n, &mut [&mut h0, &mut h1])
    } else if max_bits <= 33 {
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        let mut h2 = [0u32; 2048];
        for item in &scratch.key64_a[..n] {
            let k = item.key;
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
            h2[((k >> 22) & 0x7FF) as usize] += 1;
        }
        scatter_key64_11bit_passes(scratch, n, &mut [&mut h0, &mut h1, &mut h2])
    } else if max_bits <= 44 {
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        let mut h2 = [0u32; 2048];
        let mut h3 = [0u32; 2048];
        for item in &scratch.key64_a[..n] {
            let k = item.key;
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
            h2[((k >> 22) & 0x7FF) as usize] += 1;
            h3[((k >> 33) & 0x7FF) as usize] += 1;
        }
        scatter_key64_11bit_passes(scratch, n, &mut [&mut h0, &mut h1, &mut h2, &mut h3])
    } else if max_bits <= 54 {
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        let mut h2 = [0u32; 2048];
        let mut h3 = [0u32; 2048];
        let mut h4 = [0u32; 1024];
        for item in &scratch.key64_a[..n] {
            let k = item.key;
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
            h2[((k >> 22) & 0x7FF) as usize] += 1;
            h3[((k >> 33) & 0x7FF) as usize] += 1;
            h4[((k >> 44) & 0x3FF) as usize] += 1;
        }
        scatter_key64_11bit_passes(
            scratch,
            n,
            &mut [&mut h0, &mut h1, &mut h2, &mut h3, &mut h4],
        )
    } else {
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        let mut h2 = [0u32; 2048];
        let mut h3 = [0u32; 2048];
        let mut h4 = [0u32; 1024];
        let mut h5 = [0u32; 1024];
        for item in &scratch.key64_a[..n] {
            let k = item.key;
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
            h2[((k >> 22) & 0x7FF) as usize] += 1;
            h3[((k >> 33) & 0x7FF) as usize] += 1;
            h4[((k >> 44) & 0x3FF) as usize] += 1;
            h5[(k >> 54) as usize] += 1;
        }
        scatter_key64_11bit_passes(
            scratch,
            n,
            &mut [&mut h0, &mut h1, &mut h2, &mut h3, &mut h4, &mut h5],
        )
    }
}

/// Compact 8-bit LSD radix sort for medium slices (`n < 512`) where 1 KiB histograms beat 8 KiB.
fn radix_sort_key64_8bit(scratch: &mut SortScratch, n: usize, max_bits: u32) -> bool {
    let bytes = max_bits.div_ceil(8).clamp(1, 8) as usize;
    let mut h = [[0u32; 256]; 8];
    for item in &scratch.key64_a[..n] {
        let k = item.key;
        for b in 0..bytes {
            h[b][((k >> (b * 8)) & 0xFF) as usize] += 1;
        }
    }
    let first = scratch.key64_a[0].key;
    let n32 = n as u32;
    let mut do_b = [false; 8];
    let mut any = false;
    for b in 0..bytes {
        do_b[b] = h[b][((first >> (b * 8)) & 0xFF) as usize] != n32;
        any |= do_b[b];
    }
    if !any {
        return false;
    }
    scratch.key64_b.resize(n, Key64Idx::default());
    let mut in_b = false;
    for b in 0..bytes {
        if !do_b[b] {
            continue;
        }
        let shift = b * 8;
        let hist = &mut h[b];
        prefix_sum_in_place(hist);
        let (src, dst) = if in_b {
            (&scratch.key64_b[..n], &mut scratch.key64_a[..n])
        } else {
            (&scratch.key64_a[..n], &mut scratch.key64_b[..n])
        };
        for &item in src {
            let bucket = ((item.key >> shift) & 0xFF) as usize;
            let pos = hist[bucket] as usize;
            hist[bucket] = (pos + 1) as u32;
            dst[pos] = item;
        }
        in_b = !in_b;
    }
    in_b
}

/// Fills `scratch.key64_a` via `key_fn` and radix-sorts only the active `max_bits` bits.
/// Returns `true` if sorted output resides in `scratch.key64_b`, else `key64_a`.
#[inline]
pub(super) fn build_and_radix_sort_key64_bits<F: FnMut(u32) -> u64>(
    indices: &[u32],
    scratch: &mut SortScratch,
    max_bits: u32,
    mut key_fn: F,
) -> bool {
    let n = indices.len();
    scratch.key64_a.clear();
    scratch.key64_a.reserve(n);
    if n < 512 {
        for &idx in indices {
            scratch.key64_a.push(Key64Idx {
                key: key_fn(idx),
                idx,
            });
        }
        return radix_sort_key64_8bit(scratch, n, max_bits);
    }
    if max_bits <= 22 {
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        for &idx in indices {
            let k = key_fn(idx);
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
            scratch.key64_a.push(Key64Idx { key: k, idx });
        }
        return scatter_key64_11bit_passes(scratch, n, &mut [&mut h0, &mut h1]);
    }
    if max_bits <= 33 {
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        let mut h2 = [0u32; 2048];
        for &idx in indices {
            let k = key_fn(idx);
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
            h2[((k >> 22) & 0x7FF) as usize] += 1;
            scratch.key64_a.push(Key64Idx { key: k, idx });
        }
        return scatter_key64_11bit_passes(scratch, n, &mut [&mut h0, &mut h1, &mut h2]);
    }
    if max_bits <= 44 {
        // Fused single-pass 4x11-bit histogram + key generation (common URP opaque case).
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        let mut h2 = [0u32; 2048];
        let mut h3 = [0u32; 2048];
        for &idx in indices {
            let k = key_fn(idx);
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
            h2[((k >> 22) & 0x7FF) as usize] += 1;
            h3[((k >> 33) & 0x7FF) as usize] += 1;
            scratch.key64_a.push(Key64Idx { key: k, idx });
        }
        return radix_sort_key64_4x11(scratch, n, h0, h1, h2, h3);
    }
    for &idx in indices {
        scratch.key64_a.push(Key64Idx {
            key: key_fn(idx),
            idx,
        });
    }
    radix_sort_key64_11bit(scratch, n, max_bits)
}

fn radix_sort_key64_4x11(
    scratch: &mut SortScratch,
    n: usize,
    mut h0: [u32; 2048],
    mut h1: [u32; 2048],
    mut h2: [u32; 2048],
    mut h3: [u32; 2048],
) -> bool {
    let first = scratch.key64_a[0].key;
    let n32 = n as u32;
    let do0 = h0[(first & 0x7FF) as usize] != n32;
    let do1 = h1[((first >> 11) & 0x7FF) as usize] != n32;
    let do2 = h2[((first >> 22) & 0x7FF) as usize] != n32;
    let do3 = h3[((first >> 33) & 0x7FF) as usize] != n32;
    if !(do0 || do1 || do2 || do3) {
        return false;
    }
    scratch.key64_b.resize(n, Key64Idx::default());
    let mut in_b = false;
    let hists: [&mut [u32; 2048]; 4] = [&mut h0, &mut h1, &mut h2, &mut h3];
    let dos = [do0, do1, do2, do3];
    let shifts = [0u32, 11, 22, 33];
    for p in 0..4usize {
        if !dos[p] {
            continue;
        }
        let hist = &mut hists[p][..];
        prefix_sum_in_place(hist);
        let shift = shifts[p];
        let (src, dst) = if in_b {
            (&scratch.key64_b[..n], &mut scratch.key64_a[..n])
        } else {
            (&scratch.key64_a[..n], &mut scratch.key64_b[..n])
        };
        for &item in src {
            let b = ((item.key >> shift) & 0x7FF) as usize;
            let pos = hist[b] as usize;
            hist[b] = (pos + 1) as u32;
            dst[pos] = item;
        }
        in_b = !in_b;
    }
    in_b
}

/// Fills `scratch.key64_a` via `key_fn`, builds fused 11-11-10 + 4x8-bit histograms in one pass,
/// and radix-sorts. Returns `true` if sorted output resides in `scratch.key64_b`, else `key64_a`.
#[inline]
pub(super) fn build_and_radix_sort_key64<F: FnMut(u32) -> u64>(
    indices: &[u32],
    scratch: &mut SortScratch,
    key_fn: F,
) -> bool {
    build_and_radix_sort_key64_bits(indices, scratch, 64, key_fn)
}

/// Fills `scratch.key128_a` via `key_fn`, builds fused 16x8-bit histograms in one pass, and
/// radix-sorts. Returns `true` if sorted output resides in `scratch.key128_b`, else `key128_a`.
#[inline]
pub(super) fn build_and_radix_sort_key128<F: FnMut(u32) -> (u64, u64)>(
    indices: &[u32],
    scratch: &mut SortScratch,
    mut key_fn: F,
) -> bool {
    let n = indices.len();
    scratch.key128_a.clear();
    scratch.key128_a.reserve(n);
    let mut h_lo = [[0u32; 256]; 8];
    let mut h_hi = [[0u32; 256]; 8];
    for &idx in indices {
        let (lo, hi) = key_fn(idx);
        for b in 0..8usize {
            let s = b * 8;
            h_lo[b][((lo >> s) & 0xFF) as usize] += 1;
            h_hi[b][((hi >> s) & 0xFF) as usize] += 1;
        }
        scratch.key128_a.push(Key128Idx { lo, hi, idx });
    }
    radix_sort_key128(scratch, n, h_lo, h_hi)
}

/// Fills `scratch.key32_a` directly from `0..n`, builds fused 11-11-10 histograms in one pass,
/// and radix-sorts. Returns `true` if the sorted result resides in `scratch.key32_b`, else `key32_a`.
#[inline]
pub(super) fn build_and_radix_sort_key32_direct<F: FnMut(usize) -> u32>(
    n: usize,
    scratch: &mut SortScratch,
    mut key_fn: F,
) -> bool {
    scratch.key32_a.clear();
    scratch.key32_a.reserve(n);
    let mut h0 = [0u32; 2048];
    let mut h1 = [0u32; 2048];
    let mut h2 = [0u32; 1024];
    for i in 0..n {
        let k = key_fn(i);
        h0[(k & 0x7FF) as usize] += 1;
        h1[((k >> 11) & 0x7FF) as usize] += 1;
        h2[(k >> 22) as usize] += 1;
        scratch.key32_a.push(Key32Idx {
            key: k,
            idx: i as u32,
        });
    }
    radix_sort_key32(scratch, n, h0, h1, h2)
}

/// Fills `scratch.key64_a` directly from `0..n` and radix-sorts only the active `max_bits` bits.
/// Returns `true` if sorted output resides in `scratch.key64_b`, else `key64_a`.
#[inline]
pub(super) fn build_and_radix_sort_key64_direct_bits<F: FnMut(usize) -> u64>(
    n: usize,
    scratch: &mut SortScratch,
    max_bits: u32,
    mut key_fn: F,
) -> bool {
    scratch.key64_a.clear();
    scratch.key64_a.reserve(n);
    if n < 512 {
        for i in 0..n {
            scratch.key64_a.push(Key64Idx {
                key: key_fn(i),
                idx: i as u32,
            });
        }
        return radix_sort_key64_8bit(scratch, n, max_bits);
    }
    if max_bits <= 22 {
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        for i in 0..n {
            let k = key_fn(i);
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
            scratch.key64_a.push(Key64Idx {
                key: k,
                idx: i as u32,
            });
        }
        return scatter_key64_11bit_passes(scratch, n, &mut [&mut h0, &mut h1]);
    }
    if max_bits <= 33 {
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        let mut h2 = [0u32; 2048];
        for i in 0..n {
            let k = key_fn(i);
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
            h2[((k >> 22) & 0x7FF) as usize] += 1;
            scratch.key64_a.push(Key64Idx {
                key: k,
                idx: i as u32,
            });
        }
        return scatter_key64_11bit_passes(scratch, n, &mut [&mut h0, &mut h1, &mut h2]);
    }
    if max_bits <= 44 {
        let mut h0 = [0u32; 2048];
        let mut h1 = [0u32; 2048];
        let mut h2 = [0u32; 2048];
        let mut h3 = [0u32; 2048];
        for i in 0..n {
            let k = key_fn(i);
            h0[(k & 0x7FF) as usize] += 1;
            h1[((k >> 11) & 0x7FF) as usize] += 1;
            h2[((k >> 22) & 0x7FF) as usize] += 1;
            h3[((k >> 33) & 0x7FF) as usize] += 1;
            scratch.key64_a.push(Key64Idx {
                key: k,
                idx: i as u32,
            });
        }
        return radix_sort_key64_4x11(scratch, n, h0, h1, h2, h3);
    }
    for i in 0..n {
        scratch.key64_a.push(Key64Idx {
            key: key_fn(i),
            idx: i as u32,
        });
    }
    radix_sort_key64_11bit(scratch, n, max_bits)
}

/// Fills `scratch.key64_a` directly from `0..n`, builds fused histograms in one pass, and
/// radix-sorts. Returns `true` if sorted output resides in `scratch.key64_b`, else `key64_a`.
#[inline]
pub(super) fn build_and_radix_sort_key64_direct<F: FnMut(usize) -> u64>(
    n: usize,
    scratch: &mut SortScratch,
    key_fn: F,
) -> bool {
    build_and_radix_sort_key64_direct_bits(n, scratch, 64, key_fn)
}

/// Fills `scratch.key128_a` directly from `0..n`, builds fused 16x8-bit histograms in one pass,
/// and radix-sorts. Returns `true` if sorted output resides in `scratch.key128_b`, else `key128_a`.
#[inline]
pub(super) fn build_and_radix_sort_key128_direct<F: FnMut(usize) -> (u64, u64)>(
    n: usize,
    scratch: &mut SortScratch,
    mut key_fn: F,
) -> bool {
    scratch.key128_a.clear();
    scratch.key128_a.reserve(n);
    let mut h_lo = [[0u32; 256]; 8];
    let mut h_hi = [[0u32; 256]; 8];
    for i in 0..n {
        let (lo, hi) = key_fn(i);
        for b in 0..8usize {
            let s = b * 8;
            h_lo[b][((lo >> s) & 0xFF) as usize] += 1;
            h_hi[b][((hi >> s) & 0xFF) as usize] += 1;
        }
        scratch.key128_a.push(Key128Idx {
            lo,
            hi,
            idx: i as u32,
        });
    }
    radix_sort_key128(scratch, n, h_lo, h_hi)
}

#[inline]
pub(super) fn append_key32_to_out(
    keys: &[NativeSortKey],
    scratch: &mut SortScratch,
    n: usize,
    in_b: bool,
) {
    let res = if in_b {
        &scratch.key32_b[..n]
    } else {
        &scratch.key32_a[..n]
    };
    scratch.keys_out.reserve(n);
    let base = scratch.keys_out.len();
    // SAFETY: `keys_out.reserve(n)` guarantees `n` writable slots starting at `base`.
    unsafe {
        let mut dst = scratch.keys_out.as_mut_ptr().add(base);
        for item in res {
            dst.write(keys[item.idx as usize]);
            dst = dst.add(1);
        }
        scratch.keys_out.set_len(base + n);
    }
}

#[inline]
pub(super) fn append_key64_to_out(
    keys: &[NativeSortKey],
    scratch: &mut SortScratch,
    n: usize,
    in_b: bool,
) {
    let res = if in_b {
        &scratch.key64_b[..n]
    } else {
        &scratch.key64_a[..n]
    };
    scratch.keys_out.reserve(n);
    let base = scratch.keys_out.len();
    // SAFETY: `keys_out.reserve(n)` guarantees `n` writable slots starting at `base`.
    unsafe {
        let mut dst = scratch.keys_out.as_mut_ptr().add(base);
        for item in res {
            dst.write(keys[item.idx as usize]);
            dst = dst.add(1);
        }
        scratch.keys_out.set_len(base + n);
    }
}

#[inline]
pub(super) fn append_key128_to_out(
    keys: &[NativeSortKey],
    scratch: &mut SortScratch,
    n: usize,
    in_b: bool,
) {
    let res = if in_b {
        &scratch.key128_b[..n]
    } else {
        &scratch.key128_a[..n]
    };
    scratch.keys_out.reserve(n);
    let base = scratch.keys_out.len();
    // SAFETY: `keys_out.reserve(n)` guarantees `n` writable slots starting at `base`.
    unsafe {
        let mut dst = scratch.keys_out.as_mut_ptr().add(base);
        for item in res {
            dst.write(keys[item.idx as usize]);
            dst = dst.add(1);
        }
        scratch.keys_out.set_len(base + n);
    }
}
