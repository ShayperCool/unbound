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
        self.idx_b.clear();
        self.trans_idx.clear();
        self.word_scratch.clear();
        self.key32_a.clear();
        self.key32_b.clear();
        self.key64_a.clear();
        self.key64_b.clear();
        self.key128_a.clear();
        self.key128_b.clear();
        self.msd_stack.clear();
        self.keys_out.clear();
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

/// Fused-histogram 64-bit LSD radix sort over `scratch.key64_a[..n]`:
/// 11-11-10 passes on the low 32 bits (ideal for 32-bit float distances / sequence offsets)
/// followed by 4x 8-bit passes on the high 32 bits, skipping every constant digit.
/// Returns `true` if the sorted result resides in `scratch.key64_b`, else `scratch.key64_a`.
pub(super) fn radix_sort_key64(
    scratch: &mut SortScratch,
    n: usize,
    mut h0: [u32; 2048],
    mut h1: [u32; 2048],
    mut h2: [u32; 1024],
    mut hi: [[u32; 256]; 4],
) -> bool {
    let first = scratch.key64_a[0].key;
    let n32 = n as u32;
    let do0 = h0[(first & 0x7FF) as usize] != n32;
    let do1 = h1[((first >> 11) & 0x7FF) as usize] != n32;
    let do2 = h2[((first >> 22) & 0x3FF) as usize] != n32;
    let do_hi = [
        hi[0][((first >> 32) & 0xFF) as usize] != n32,
        hi[1][((first >> 40) & 0xFF) as usize] != n32,
        hi[2][((first >> 48) & 0xFF) as usize] != n32,
        hi[3][((first >> 56) & 0xFF) as usize] != n32,
    ];
    if !(do0 || do1 || do2 || do_hi[0] || do_hi[1] || do_hi[2] || do_hi[3]) {
        return false;
    }
    scratch.key64_b.resize(n, Key64Idx::default());
    let mut in_b = false;

    if do0 {
        prefix_sum_in_place(&mut h0);
        let src = &scratch.key64_a[..n];
        let dst = &mut scratch.key64_b[..n];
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
            (&scratch.key64_b[..n], &mut scratch.key64_a[..n])
        } else {
            (&scratch.key64_a[..n], &mut scratch.key64_b[..n])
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
            (&scratch.key64_b[..n], &mut scratch.key64_a[..n])
        } else {
            (&scratch.key64_a[..n], &mut scratch.key64_b[..n])
        };
        for &item in src {
            let b = ((item.key >> 22) & 0x3FF) as usize;
            let pos = h2[b] as usize;
            h2[b] = (pos + 1) as u32;
            dst[pos] = item;
        }
        in_b = !in_b;
    }
    for byte in 0..4usize {
        if !do_hi[byte] {
            continue;
        }
        let shift = 32 + (byte * 8);
        let hist = &mut hi[byte];
        prefix_sum_in_place(hist);
        let (src, dst) = if in_b {
            (&scratch.key64_b[..n], &mut scratch.key64_a[..n])
        } else {
            (&scratch.key64_a[..n], &mut scratch.key64_b[..n])
        };
        for &item in src {
            let b = ((item.key >> shift) & 0xFF) as usize;
            let pos = hist[b] as usize;
            hist[b] = (pos + 1) as u32;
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

/// Fills `scratch.key64_a` via `key_fn`, builds fused 11-11-10 + 4x8-bit histograms in one pass,
/// and radix-sorts. Returns `true` if sorted output resides in `scratch.key64_b`, else `key64_a`.
#[inline]
pub(super) fn build_and_radix_sort_key64<F: FnMut(u32) -> u64>(
    indices: &[u32],
    scratch: &mut SortScratch,
    mut key_fn: F,
) -> bool {
    let n = indices.len();
    scratch.key64_a.clear();
    scratch.key64_a.reserve(n);
    let mut h0 = [0u32; 2048];
    let mut h1 = [0u32; 2048];
    let mut h2 = [0u32; 1024];
    let mut hi = [[0u32; 256]; 4];
    for &idx in indices {
        let k = key_fn(idx);
        h0[(k & 0x7FF) as usize] += 1;
        h1[((k >> 11) & 0x7FF) as usize] += 1;
        h2[((k >> 22) & 0x3FF) as usize] += 1;
        hi[0][((k >> 32) & 0xFF) as usize] += 1;
        hi[1][((k >> 40) & 0xFF) as usize] += 1;
        hi[2][((k >> 48) & 0xFF) as usize] += 1;
        hi[3][((k >> 56) & 0xFF) as usize] += 1;
        scratch.key64_a.push(Key64Idx { key: k, idx });
    }
    radix_sort_key64(scratch, n, h0, h1, h2, hi)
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

/// Fills `scratch.key64_a` directly from `0..n`, builds fused 11-11-10 + 4x8-bit histograms in
/// one pass, and radix-sorts. Returns `true` if sorted output resides in `scratch.key64_b`, else `key64_a`.
#[inline]
pub(super) fn build_and_radix_sort_key64_direct<F: FnMut(usize) -> u64>(
    n: usize,
    scratch: &mut SortScratch,
    mut key_fn: F,
) -> bool {
    scratch.key64_a.clear();
    scratch.key64_a.reserve(n);
    let mut h0 = [0u32; 2048];
    let mut h1 = [0u32; 2048];
    let mut h2 = [0u32; 1024];
    let mut hi = [[0u32; 256]; 4];
    for i in 0..n {
        let k = key_fn(i);
        h0[(k & 0x7FF) as usize] += 1;
        h1[((k >> 11) & 0x7FF) as usize] += 1;
        h2[((k >> 22) & 0x3FF) as usize] += 1;
        hi[0][((k >> 32) & 0xFF) as usize] += 1;
        hi[1][((k >> 40) & 0xFF) as usize] += 1;
        hi[2][((k >> 48) & 0xFF) as usize] += 1;
        hi[3][((k >> 56) & 0xFF) as usize] += 1;
        scratch.key64_a.push(Key64Idx {
            key: k,
            idx: i as u32,
        });
    }
    radix_sort_key64(scratch, n, h0, h1, h2, hi)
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
    for item in res {
        scratch.keys_out.push(keys[item.idx as usize]);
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
    for item in res {
        scratch.keys_out.push(keys[item.idx as usize]);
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
    for item in res {
        scratch.keys_out.push(keys[item.idx as usize]);
    }
}
