//! Unit tests for chunked/eager archive storage selection, lazy block-boundary reading, global
//! decoded-block cache eviction, and header info-size bounds.

use std::fs::File;
use std::sync::{Arc, Mutex};

use super::archive::{Archive, ArchiveStorage};
use super::cache::{CacheCompression, cache_form_with};
use super::chunked::{
    GLOBAL_CHUNK_CACHE_MAX_BYTES, GlobalBlockCache, evict_global_block_cache,
    global_block_cache_budget, global_block_cache_bytes, oversized_lzma_decompress_count,
    set_global_block_cache_budget,
};
#[cfg(unix)]
use super::chunked::{
    GlobalLzmaSpillCache, create_unlinked_spill_file, global_lzma_spill_cached_bytes,
};
use super::layout::{Block, CrcMismatch, Layout, MAX_BUNDLE_INFO_BYTES};
use super::tests_archive::{archive, pattern};
use super::{Bundle, BundleFile, NODE_SERIALIZED};

/// Serializes tests that temporarily adjust or inspect the process-wide `GlobalBlockCache`,
/// or read from lazy (`> 256 KiB`) archives that populate it.
pub(super) static CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

struct BudgetGuard {
    previous: usize,
}

impl BudgetGuard {
    fn set(budget: usize) -> Self {
        let previous = global_block_cache_budget();
        evict_global_block_cache();
        set_global_block_cache_budget(budget);
        Self { previous }
    }
}

impl Drop for BudgetGuard {
    fn drop(&mut self) {
        set_global_block_cache_budget(self.previous);
        evict_global_block_cache();
    }
}

#[test]
fn archive_lazy_chunked_file_and_memory_match_eager_across_block_boundaries() {
    let _lock = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // 6 mixed blocks (LZ4, uncompressed, LZ4, 0-size, LZ4, LZ4) > LAZY_ARCHIVE_THRESHOLD.
    let b0 = pattern(11, 128 * 1024);
    let b1 = pattern(29, 128 * 1024);
    let b2 = pattern(47, 128 * 1024);
    let b3: Vec<u8> = Vec::new();
    let b4 = pattern(83, 128 * 1024);
    let b5 = pattern(101, 90_000);
    let content = [
        b0.as_slice(),
        b1.as_slice(),
        b2.as_slice(),
        b3.as_slice(),
        b4.as_slice(),
        b5.as_slice(),
    ]
    .concat();
    let crc = crc32fast::hash(&content);
    let cab_len = 140_000usize; // crosses block 0 -> block 1
    let ress_off = cab_len;
    let ress_len = content.len() - cab_len - 50_000; // crosses blocks 1..=5 (>=4 blocks!)
    let audio_off = ress_off + ress_len;
    let audio_len = 50_000usize;
    let (raw_archive, _) = archive(
        &[(&b0, 2), (&b1, 0), (&b2, 2), (&b3, 0), (&b4, 2), (&b5, 2)],
        &[
            (0, cab_len, "CAB-lazy"),
            (ress_off, ress_len, "CAB-lazy.resS"),
            (audio_off, audio_len, "CAB-lazy.resource"),
        ],
    );

    let dir = std::env::temp_dir().join(format!(
        "unbound-archive-lazy-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let offset = 13u64;
    let mut with_prefix = vec![0xEEu8; offset as usize];
    with_prefix.extend_from_slice(&raw_archive);
    let file_path = dir.join("offset.bundle");
    std::fs::write(&file_path, &with_prefix).unwrap();

    let lazy_file = Archive::open_file(&file_path, offset, 0).unwrap();
    let crc_file = Archive::open_file(&file_path, offset, crc).unwrap();
    let lazy_mem = Archive::open_bytes(raw_archive.clone(), 0).unwrap();
    let crc_mem = Archive::open_bytes(raw_archive.clone(), crc).unwrap();
    #[cfg(unix)]
    {
        assert!(matches!(lazy_file.storage, ArchiveStorage::Chunked(_)));
        assert!(matches!(crc_file.storage, ArchiveStorage::Chunked(_)));
    }
    #[cfg(not(unix))]
    {
        assert!(matches!(lazy_file.storage, ArchiveStorage::Eager(_)));
        assert!(matches!(crc_file.storage, ArchiveStorage::Eager(_)));
    }
    assert!(matches!(lazy_mem.storage, ArchiveStorage::Chunked(_)));
    assert!(matches!(crc_mem.storage, ArchiveStorage::Chunked(_)));

    // Unlinking the backing file on Unix leaves an open lazy Archive completely readable.
    #[cfg(unix)]
    std::fs::remove_file(&file_path).unwrap();

    for arch in [&lazy_file, &crc_file, &lazy_mem, &crc_mem] {
        assert_eq!(
            arch.file_bytes("CAB-lazy").unwrap().as_ref(),
            &content[..cab_len]
        );
        // Large multi-block span (>= 4 blocks) with partial start and partial end.
        assert_eq!(
            arch.file_bytes("CAB-lazy.resS").unwrap().as_ref(),
            &content[ress_off..ress_off + ress_len]
        );
        assert_eq!(
            arch.file_bytes("CAB-lazy.resource").unwrap().as_ref(),
            &content[audio_off..audio_off + audio_len]
        );
        // Small stream reads crossing 1 and 2 block boundaries (repeated to exercise LRU cache).
        for _ in 0..2 {
            assert_eq!(
                arch.stream("archive:/CAB-lazy/CAB-lazy.resS", 100, 2000)
                    .unwrap()
                    .as_ref(),
                &content[ress_off + 100..ress_off + 2100]
            );
            let cross_off = 128 * 1024 - 500;
            assert_eq!(
                arch.stream("CAB-lazy.resS", cross_off, 1000)
                    .unwrap()
                    .as_ref(),
                &content[ress_off + cross_off..ress_off + cross_off + 1000]
            );
        }
    }

    // Wrong CRC fails with CrcMismatch on both LZ4 multi-block and >1 MiB uncompressed paths.
    std::fs::write(&file_path, &with_prefix).unwrap();
    let err = Archive::open_file(&file_path, offset, crc ^ 1)
        .err()
        .expect("mismatch");
    let mm = err.downcast_ref::<CrcMismatch>().unwrap();
    assert_eq!((mm.expected, mm.actual), (crc ^ 1, crc));

    let big_raw = pattern(7, 1_500_000);
    let big_crc = crc32fast::hash(&big_raw);
    let (uncomp_archive, _) = archive(&[(&big_raw, 0)], &[(0, big_raw.len(), "CAB-raw")]);
    let uncomp_path = dir.join("uncomp.bundle");
    std::fs::write(&uncomp_path, &uncomp_archive).unwrap();
    let ok_uncomp = Archive::open_file(&uncomp_path, 0, big_crc).unwrap();
    assert_eq!(
        ok_uncomp.file_bytes("CAB-raw").unwrap().as_ref(),
        big_raw.as_slice()
    );
    let bad_uncomp = Archive::open_file(&uncomp_path, 0, big_crc ^ 1)
        .err()
        .expect("mismatch");
    assert_eq!(
        bad_uncomp.downcast_ref::<CrcMismatch>().unwrap().actual,
        big_crc
    );

    // Truncated archive fails even when crc == 0.
    let trunc_path = dir.join("trunc.bundle");
    std::fs::write(&trunc_path, &raw_archive[..raw_archive.len() - 1]).unwrap();
    assert!(Archive::open_file(&trunc_path, 0, 0).is_err());
    assert!(Archive::open_slice(&raw_archive[..raw_archive.len() - 1], 0).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn global_block_cache_enforces_cap_and_purges_archive() {
    let mut cache = GlobalBlockCache::default();
    let half = GLOBAL_CHUNK_CACHE_MAX_BYTES / 2;
    cache.insert((1, 0), Arc::from(vec![1u8; half]));
    cache.insert((1, 1), Arc::from(vec![2u8; half]));
    assert_eq!(cache.bytes, half * 2);
    // Inserting another half-cap block evicts the oldest entry to stay within the global cap.
    cache.insert((2, 0), Arc::from(vec![3u8; half]));
    assert!(cache.bytes <= GLOBAL_CHUNK_CACHE_MAX_BYTES);
    assert!(cache.get((1, 0)).is_none());
    assert!(cache.get((1, 1)).is_some());
    assert!(cache.get((2, 0)).is_some());

    // Purging archive 1 reclaims its remaining bytes while preserving archive 2.
    cache.purge_archive(1);
    assert!(cache.get((1, 1)).is_none());
    assert!(cache.get((2, 0)).is_some());
    assert_eq!(cache.bytes, half);
}

/// What `open_bytes` keeps for the archive it returns: the caller's buffer with blocks read on
/// demand, or the buffer plus the whole unpacked content. Only LZ4/uncompressed blocks larger
/// than `LAZY_ARCHIVE_THRESHOLD` can be found by offset; nonzero CRC is verified via streaming
/// batches while still keeping the archive chunked.
#[test]
fn only_chunked_lz4_above_threshold_is_seekable() {
    let layout = |compressions: &[u16]| Layout {
        version: 8,
        player: String::new(),
        unity_version: String::new(),
        header_size: 0,
        blocks: compressions
            .iter()
            .map(|&flags| Block {
                size: 128 * 1024,
                stored: 128 * 1024,
                flags,
            })
            .collect(),
        nodes: Vec::new(),
        data_start: 0,
    };
    let above_threshold = 2 * (128 * 1024) + 1;
    assert!(
        layout(&[2, 3]).is_chunk_seekable(above_threshold),
        "LZ4 chunks"
    );
    assert!(
        layout(&[0, 2]).is_chunk_seekable(above_threshold),
        "uncompressed and LZ4 blocks"
    );
    assert!(
        !layout(&[1]).is_chunk_seekable(above_threshold),
        "an LZMA block is one stream, not a table of chunks"
    );
    assert!(
        !layout(&[0, 2]).is_chunk_seekable(128 * 1024),
        "a tiny archive is decoded eagerly"
    );
}

fn craft_unityfs_header(
    compressed_info: u32,
    uncompressed_info: u32,
    flags: u32,
    trailing_bytes: &[u8],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"UnityFS\0");
    out.extend_from_slice(&7u32.to_be_bytes());
    out.extend_from_slice(b"5.x.x\0");
    out.extend_from_slice(b"6000.0.71f1\0");
    out.extend_from_slice(&0i64.to_be_bytes()); // total size
    out.extend_from_slice(&compressed_info.to_be_bytes());
    out.extend_from_slice(&uncompressed_info.to_be_bytes());
    out.extend_from_slice(&flags.to_be_bytes());
    while out.len() % 16 != 0 {
        out.push(0);
    }
    out.extend_from_slice(trailing_bytes);
    out
}

#[test]
fn rejects_oversized_info_header_before_allocating() {
    // 4 GiB uncompressed_info with LZ4 (2) and LZMA (1) must error cleanly instead of OOMing.
    for flags in [0u32, 1u32, 2u32, 3u32, 0x82u32] {
        let crafted = craft_unityfs_header(16, u32::MAX, flags, &[0u8; 32]);
        let err = Layout::read(&crafted).unwrap_err();
        assert!(
            err.to_string().contains("exceeds maximum"),
            "flags={flags:#x}: unexpected error: {err}"
        );
    }

    // Just above the 64 MiB cap must also be rejected.
    let just_over = craft_unityfs_header(16, (MAX_BUNDLE_INFO_BYTES + 1) as u32, 2, &[0u8; 32]);
    assert!(Layout::read(&just_over).is_err());

    // Oversized compressed_info must also be rejected before any buffer allocation.
    let huge_compressed = craft_unityfs_header(u32::MAX, 64, 2, &[0u8; 32]);
    let err = Layout::read(&huge_compressed).unwrap_err();
    assert!(
        err.to_string().contains("exceeds maximum"),
        "unexpected error for huge compressed_info: {err}"
    );

    // Also verify `Layout::read_from_file` rejects before allocating `info_buf`.
    let path = std::env::temp_dir().join(format!(
        "unbound_bundle_oversized_info_{}.bundle",
        std::process::id()
    ));
    let crafted = craft_unityfs_header(16, u32::MAX, 2, &[0u8; 32]);
    std::fs::write(&path, &crafted).expect("write temp bundle");
    let file = File::open(&path).expect("open temp bundle");
    let res = Layout::read_from_file(&file, 0, crafted.len() as u64);
    drop(file);
    let _ = std::fs::remove_file(&path);
    let err = res.unwrap_err();
    assert!(err.to_string().contains("exceeds maximum"));
}

#[test]
fn global_block_cache_is_true_lru_and_honors_dynamic_budget() {
    let mut cache = GlobalBlockCache::default();
    let half = GLOBAL_CHUNK_CACHE_MAX_BYTES / 2;
    cache.insert((1, 0), Arc::from(vec![1u8; half]));
    cache.insert((1, 1), Arc::from(vec![2u8; half]));
    assert_eq!(cache.bytes, half * 2);

    // Touch (1, 0) so it becomes most-recently-used and (1, 1) becomes the LRU victim.
    assert!(cache.get((1, 0)).is_some());
    cache.insert((2, 0), Arc::from(vec![3u8; half]));
    assert!(cache.bytes <= GLOBAL_CHUNK_CACHE_MAX_BYTES);
    assert!(
        cache.get((1, 0)).is_some(),
        "hot block (1, 0) must survive LRU eviction"
    );
    assert!(
        cache.get((1, 1)).is_none(),
        "cold block (1, 1) must be evicted first"
    );
    assert!(cache.get((2, 0)).is_some());

    // Shrinking the budget immediately evicts LRU entries down to the new cap.
    cache.set_max_bytes(half);
    assert_eq!(cache.bytes, half);
    assert!(cache.get((2, 0)).is_some());
    assert!(cache.get((1, 0)).is_none());

    cache.evict_all();
    assert_eq!(cache.bytes, 0);
}

#[test]
fn lazy_lzma_archive_avoids_eager_ram_streams_crc_and_bounds_cache() {
    let _lock = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _budget = BudgetGuard::set(512 * 1024);

    // 3 MiB single-block LZMA bundle (typical Android Addressables bundle, > 512 KiB budget).
    let cab = pattern(17, 192 * 1024);
    let ress = pattern(43, 3 * 1024 * 1024 - cab.len());
    let total_len = cab.len() + ress.len();
    let (raw_archive, crc) = Bundle {
        unity_version: "6000.0.71f1".to_string(),
        files: vec![
            BundleFile {
                path: "CAB-lzma".to_string(),
                flags: NODE_SERIALIZED,
                data: cab.clone(),
            },
            BundleFile {
                path: "CAB-lzma.resS".to_string(),
                flags: 0,
                data: ress.clone(),
            },
        ],
    }
    .write_with_compression(1, false)
    .unwrap();

    let dir = std::env::temp_dir().join(format!(
        "unbound-lazy-lzma-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big_lzma.bundle");
    std::fs::write(&path, &raw_archive).unwrap();

    // Open with nonzero CRC: CRC must stream without retaining the 3 MiB uncompressed payload.
    let arch = Archive::open_file(&path, 0, crc).unwrap();
    #[cfg(unix)]
    {
        assert!(matches!(arch.storage, ArchiveStorage::LazyLzma(_)));
        assert_eq!(arch.backing_bytes(), 0);
    }
    assert_eq!(arch.cached_block_bytes(), 0);
    #[cfg(unix)]
    assert_eq!(arch.resident_bytes(), 0);

    // Prefix, middle, and suffix reads from the oversized LZMA block must stream cleanly with
    // zero full-block cache residency.
    assert_eq!(
        arch.file_bytes("CAB-lzma").unwrap().as_ref(),
        cab.as_slice()
    );
    let mid_off = 1_234_567usize;
    let mid_len = 65_536usize;
    assert_eq!(
        arch.stream("CAB-lzma.resS", mid_off, mid_len)
            .unwrap()
            .as_ref(),
        &ress[mid_off..mid_off + mid_len]
    );
    let tail_len = 8192usize;
    let tail_off = ress.len() - tail_len;
    assert_eq!(
        arch.stream("CAB-lzma.resS", tail_off, tail_len)
            .unwrap()
            .as_ref(),
        &ress[tail_off..]
    );
    assert_eq!(arch.cached_block_bytes(), 0);
    #[cfg(unix)]
    assert_eq!(arch.resident_bytes(), 0);

    // Wrong CRC must still fail cleanly with exact actual CRC.
    let err = Archive::open_file(&path, 0, crc ^ 1)
        .err()
        .expect("mismatch");
    let mm = err.downcast_ref::<CrcMismatch>().unwrap();
    assert_eq!((mm.expected, mm.actual), (crc ^ 1, crc));

    // When the LZMA block fits inside the cache budget, reads populate LRU cache and evict cleanly.
    drop(arch);
    set_global_block_cache_budget(4 * 1024 * 1024);
    let cached_arch = Archive::open_file(&path, 0, 0).unwrap();
    assert_eq!(cached_arch.cached_block_bytes(), 0);
    let extracted = cached_arch
        .stream("CAB-lzma.resS", 4096, 4096)
        .unwrap()
        .into_owned();
    assert_eq!(extracted.as_slice(), &ress[4096..8192]);
    #[cfg(unix)]
    assert_eq!(cached_arch.cached_block_bytes(), total_len);
    // Repeat read hits cache and stays exact.
    assert_eq!(
        cached_arch
            .stream("CAB-lzma.resS", 8192, 4096)
            .unwrap()
            .as_ref(),
        &ress[8192..12288]
    );
    // Explicit cache eviction drops cached blocks to 0 while keeping archive readable.
    cached_arch.evict_caches();
    assert_eq!(cached_arch.cached_block_bytes(), 0);
    assert_eq!(
        cached_arch
            .stream("CAB-lzma.resS", 16384, 2048)
            .unwrap()
            .as_ref(),
        &ress[16384..18432]
    );
    // Dropping the archive (Unload) purges its cached blocks while extracted bytes remain valid.
    drop(cached_arch);
    assert_eq!(global_block_cache_bytes(), 0);
    assert_eq!(extracted.as_slice(), &ress[4096..8192]);

    // Regression control: unaligned partial reads on real committed Unity Editor LZMA bundles
    // whose LZ77 matches straddle the requested slice boundary must succeed cleanly under a tight
    // cache cap (exercising `decompress_lzma_range` directly on Editor LZMA streams).
    set_global_block_cache_budget(64 * 1024);
    for rel in [
        "../../tests/projects/assetbundles/Reference/bundles/lzma/scene",
        "../../tests/projects/assetbundles/Reference/bundles/lzma/things",
    ] {
        let editor_lzma = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
        assert!(
            editor_lzma.exists(),
            "committed Editor LZMA reference bundle missing: {}",
            editor_lzma.display()
        );
        let raw_editor = std::fs::read(&editor_lzma).unwrap();
        let eager = Bundle::parse(&raw_editor).unwrap();
        let lazy = Archive::open_file(&editor_lzma, 0, 0).unwrap();
        for f in &eager.files {
            assert_eq!(
                lazy.file_bytes(&f.path).unwrap().as_ref(),
                f.data.as_slice()
            );
            if f.data.len() > 257 {
                assert_eq!(
                    lazy.stream(&f.path, 13, 199).unwrap().as_ref(),
                    &f.data[13..212]
                );
            }
        }
        assert_eq!(lazy.cached_block_bytes(), 0);
    }

    // Corrupt / truncated LZMA payload must fail cleanly through both streaming CRC and
    // oversized-block `decompress_lzma_range` (never returning partial garbage as Ok).
    let mut corrupt_lzma = raw_archive.clone();
    let mid_idx = corrupt_lzma.len() / 2;
    corrupt_lzma[mid_idx] ^= 0xFF;
    let corrupt_path = dir.join("corrupt_lzma.bundle");
    std::fs::write(&corrupt_path, &corrupt_lzma).unwrap();
    assert!(
        Archive::open_file(&corrupt_path, 0, crc).is_err(),
        "corrupted LZMA archive must fail streaming CRC verification"
    );
    if let Ok(corrupt_arch) = Archive::open_file(&corrupt_path, 0, 0) {
        assert!(
            corrupt_arch.file_bytes("CAB-lzma.resS").is_err(),
            "corrupted oversized LZMA block must fail range streaming"
        );
        assert!(
            corrupt_arch
                .stream("CAB-lzma.resS", ress.len() - 4096, 4096)
                .is_none(),
            "corrupted oversized LZMA stream slice must return None"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn chunked_lz4_file_stays_bounded_under_cache_budget_and_evicts_on_drop() {
    let _lock = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cap = 1024 * 1024; // 1 MiB cap across a 6 MiB bundle (48 x 128 KiB blocks).
    let _budget = BudgetGuard::set(cap);

    const BLOCK_COUNT: usize = 48;
    const BLOCK_SIZE: usize = 128 * 1024;
    let blocks_data: Vec<Vec<u8>> = (0..BLOCK_COUNT)
        .map(|i| pattern((i as u8).wrapping_mul(13).wrapping_add(1), BLOCK_SIZE))
        .collect();
    let mut content = Vec::with_capacity(BLOCK_COUNT * BLOCK_SIZE);
    for b in &blocks_data {
        content.extend_from_slice(b);
    }
    let crc = crc32fast::hash(&content);
    let block_specs: Vec<(&[u8], u32)> = blocks_data.iter().map(|b| (b.as_slice(), 2u32)).collect();
    let (raw_archive, _) = archive(&block_specs, &[(0, content.len(), "CAB-big.resS")]);

    let dir = std::env::temp_dir().join(format!(
        "unbound-bounded-lz4-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("six_mib_lz4.bundle");
    std::fs::write(&path, &raw_archive).unwrap();

    let arch = Archive::open_file(&path, 0, crc).unwrap();
    #[cfg(unix)]
    {
        assert!(matches!(arch.storage, ArchiveStorage::Chunked(_)));
        assert_eq!(arch.backing_bytes(), 0);
    }
    assert_eq!(arch.cached_block_bytes(), 0);

    // Touch every block across the 6 MiB archive; cache residency must stay strictly <= 1 MiB.
    for i in 0..BLOCK_COUNT {
        let off = i * BLOCK_SIZE + 123;
        let slice = arch.stream("CAB-big.resS", off, 512).unwrap();
        assert_eq!(slice.as_ref(), &content[off..off + 512]);
        assert!(
            arch.cached_block_bytes() <= cap,
            "block {i}: cached {} exceeded cap {cap}",
            arch.cached_block_bytes()
        );
    }

    // Multi-batch range read (> 4 MiB batch window) with partial first & last blocks.
    let big_off = 30_000usize;
    let big_len = 5 * 1024 * 1024 + 77_777;
    let big_slice = arch.stream("CAB-big.resS", big_off, big_len).unwrap();
    assert_eq!(big_slice.as_ref(), &content[big_off..big_off + big_len]);
    assert!(arch.cached_block_bytes() <= cap);

    // Explicit eviction and Drop both reclaim 100% of cached block bytes.
    arch.evict_caches();
    assert_eq!(arch.cached_block_bytes(), 0);
    let extracted = arch.stream("CAB-big.resS", 0, 4096).unwrap().into_owned();
    #[cfg(unix)]
    assert_eq!(arch.cached_block_bytes(), BLOCK_SIZE);
    drop(arch);
    assert_eq!(global_block_cache_bytes(), 0);
    assert_eq!(extracted.as_slice(), &content[..4096]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn memory_uncompressed_blocks_do_not_pollute_global_block_cache() {
    let _lock = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _budget = BudgetGuard::set(4 * 1024 * 1024);

    let b0 = pattern(3, 128 * 1024);
    let b1 = pattern(9, 128 * 1024);
    let b2 = pattern(27, 128 * 1024);
    let content = [b0.as_slice(), b1.as_slice(), b2.as_slice()].concat();
    let (raw_archive, _) = archive(
        &[(&b0, 0), (&b1, 0), (&b2, 0)],
        &[(0, content.len(), "CAB-raw.resS")],
    );

    let arch = Archive::open_bytes(raw_archive, 0).unwrap();
    assert!(matches!(arch.storage, ArchiveStorage::Chunked(_)));
    // Cross-block and single-block reads must slice directly from memory without caching copies.
    assert_eq!(
        arch.stream("CAB-raw.resS", 1000, 4096).unwrap().as_ref(),
        &content[1000..5096]
    );
    assert_eq!(
        arch.stream("CAB-raw.resS", 128 * 1024 - 256, 1024)
            .unwrap()
            .as_ref(),
        &content[128 * 1024 - 256..128 * 1024 + 768]
    );
    assert_eq!(
        arch.cached_block_bytes(),
        0,
        "uncompressed in-memory blocks must not be duplicated into GlobalBlockCache"
    );
}

#[test]
fn streaming_cache_form_rewrites_large_lzma_with_exact_content_and_crc() {
    let cab = pattern(5, 64 * 1024);
    let ress = pattern(61, 1_500_000);
    let (raw_lzma, crc) = Bundle {
        unity_version: "6000.0.71f1".to_string(),
        files: vec![
            BundleFile {
                path: "CAB-src".to_string(),
                flags: NODE_SERIALIZED,
                data: cab.clone(),
            },
            BundleFile {
                path: "CAB-src.resS".to_string(),
                flags: 0,
                data: ress.clone(),
            },
        ],
    }
    .write_with_compression(1, false)
    .unwrap();

    for compress in [true, false] {
        let rewritten = cache_form_with(&raw_lzma, compress, CacheCompression::Lz4Flex).unwrap();
        assert!(
            rewritten.rewritten,
            "LZMA bundle must be rewritten to cache form"
        );
        let reopened = Archive::open_bytes(rewritten.data, crc).unwrap();
        assert!(matches!(reopened.storage, ArchiveStorage::Chunked(_)));
        assert_eq!(
            reopened.file_bytes("CAB-src").unwrap().as_ref(),
            cab.as_slice()
        );
        assert_eq!(
            reopened.file_bytes("CAB-src.resS").unwrap().as_ref(),
            ress.as_slice()
        );
    }
}

#[test]
fn archive_open_file_slice_reads_embedded_archive_with_info_at_start_and_end() {
    let _guard = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cab = pattern(19, 96 * 1024);
    let ress = pattern(73, 320 * 1024);
    let (bundle_start, crc) = Bundle {
        unity_version: "6000.0.71f1".to_string(),
        files: vec![
            BundleFile {
                path: "CAB-slice".to_string(),
                flags: NODE_SERIALIZED,
                data: cab.clone(),
            },
            BundleFile {
                path: "CAB-slice.resS".to_string(),
                flags: 0,
                data: ress.clone(),
            },
        ],
    }
    .write_with_compression(2, false)
    .unwrap();

    // Also synthesize an info_at_end (0x80) variant from the same UnityFS bytes to verify
    // `Layout::read_from_file_slice` locates trailing info relative to `offset + archive_len`,
    // NOT `file_len`, when trailing container bytes exist after the slice.
    let mut bundle_end = bundle_start.clone();
    {
        let layout = Layout::read(&bundle_start).unwrap();
        let header_size = layout.header_size;
        let info_len = layout.data_start - header_size;
        // Flags field is the last u32 before header padding.
        let mut at = 0usize;
        for _ in 0..3 {
            while bundle_end[at] != 0 {
                at += 1;
            }
            at += 1;
            if at == 8 {
                at += 4; // version
            }
        }
        at += 8 + 4 + 4; // size + comp_info + uncomp_info
        let flags = u32::from_be_bytes(bundle_end[at..at + 4].try_into().unwrap()) | 0x80;
        bundle_end[at..at + 4].copy_from_slice(&flags.to_be_bytes());
        let info_bytes = bundle_start[header_size..header_size + info_len].to_vec();
        let data_bytes = bundle_start[layout.data_start..].to_vec();
        bundle_end.truncate(header_size);
        bundle_end.extend_from_slice(&data_bytes);
        bundle_end.extend_from_slice(&info_bytes);
    }

    let prefix = b"APK-LEADING-HEADER-BYTES-0123456789";
    let suffix = b"APK-TRAILING-CENTRAL-DIRECTORY-GARBAGE-9876543210";
    for (label, raw) in [
        ("info_at_start", &bundle_start),
        ("info_at_end", &bundle_end),
    ] {
        let path = std::env::temp_dir().join(format!(
            "unbound_bundle_slice_{label}_{}.apk",
            std::process::id()
        ));
        let mut container = Vec::with_capacity(prefix.len() + raw.len() + suffix.len());
        container.extend_from_slice(prefix);
        container.extend_from_slice(raw);
        container.extend_from_slice(suffix);
        std::fs::write(&path, &container).unwrap();

        let file = File::open(&path).unwrap();
        let arch = Archive::open_file_slice(file, prefix.len() as u64, raw.len() as u64, crc)
            .unwrap_or_else(|e| panic!("{label}: open_file_slice failed: {e:#}"));
        #[cfg(unix)]
        assert!(
            matches!(arch.storage, ArchiveStorage::Chunked(_)),
            "{label}: expected lazy Chunked storage for >256 KiB LZ4 slice"
        );
        assert_eq!(
            arch.file_bytes("CAB-slice").unwrap().as_ref(),
            cab.as_slice()
        );
        assert_eq!(
            arch.file_bytes("CAB-slice.resS").unwrap().as_ref(),
            ress.as_slice()
        );

        // Control: bad CRC and out-of-bounds slice length must both be rejected cleanly.
        let file_bad_crc = File::open(&path).unwrap();
        let crc_err =
            Archive::open_file_slice(file_bad_crc, prefix.len() as u64, raw.len() as u64, crc ^ 1)
                .err()
                .expect("mismatched CRC must fail");
        assert!(crc_err.downcast_ref::<CrcMismatch>().is_some());

        let file_oob = File::open(&path).unwrap();
        assert!(
            Archive::open_file_slice(
                file_oob,
                prefix.len() as u64,
                (raw.len() + suffix.len() + 1) as u64,
                0
            )
            .is_err()
        );

        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn oversized_lzma_block_decompresses_once_across_many_sequential_and_random_reads() {
    let _lock = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _budget = BudgetGuard::set(256 * 1024);

    // 2 MiB single-block LZMA archive (> 256 KiB global cache budget -> oversized LZMA block).
    let cab = pattern(23, 128 * 1024);
    let ress = pattern(79, 2 * 1024 * 1024 - cab.len());
    let (raw_archive, crc) = Bundle {
        unity_version: "6000.0.71f1".to_string(),
        files: vec![
            BundleFile {
                path: "CAB-big-lzma".to_string(),
                flags: NODE_SERIALIZED,
                data: cab.clone(),
            },
            BundleFile {
                path: "CAB-big-lzma.resS".to_string(),
                flags: 0,
                data: ress.clone(),
            },
        ],
    }
    .write_with_compression(1, false)
    .unwrap();

    let dir = std::env::temp_dir().join(format!(
        "unbound-oversized-lzma-once-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("oversized_lzma.bundle");
    std::fs::write(&path, &raw_archive).unwrap();

    let arch = Arc::new(Archive::open_file(&path, 0, crc).unwrap());
    let before = oversized_lzma_decompress_count();

    // Mix of forward sequential reads, backward seeks, and random offsets across the 2 MiB block.
    assert_eq!(
        arch.file_bytes("CAB-big-lzma").unwrap().as_ref(),
        cab.as_slice()
    );
    let offsets = [
        1_500_000usize,
        12_345,
        987_654,
        0,
        ress.len() - 4096,
        500_000,
        1024,
        1_234_567,
        65_536,
        1_800_000,
    ];
    for &off in &offsets {
        let len = 4096.min(ress.len() - off);
        assert_eq!(
            arch.stream("CAB-big-lzma.resS", off, len).unwrap().as_ref(),
            &ress[off..off + len]
        );
    }

    // Parallel reads across 4 threads must also share the single spilled file with zero re-decode.
    let ress_shared = Arc::new(ress.clone());
    let mut handles = Vec::new();
    for t in 0..4usize {
        let a = arch.clone();
        let r = ress_shared.clone();
        handles.push(std::thread::spawn(move || {
            for i in 0..8usize {
                let off = ((t * 131_071 + i * 211_111) % (r.len() - 2048)) as usize;
                let got = a.stream("CAB-big-lzma.resS", off, 2048).unwrap();
                assert_eq!(got.as_ref(), &r[off..off + 2048]);
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    #[cfg(unix)]
    {
        let decompresses = oversized_lzma_decompress_count() - before;
        assert_eq!(
            decompresses, 1,
            "oversized LZMA block must decompress once across 43 sequential/random/parallel reads, got {decompresses}"
        );
        assert_eq!(arch.cached_block_bytes(), 0);
        assert_eq!(arch.resident_bytes(), 0);

        // Evicting caches drops the spill file; a subsequent read re-spills once cleanly.
        arch.evict_caches();
        assert_eq!(
            arch.stream("CAB-big-lzma.resS", 32_768, 4096)
                .unwrap()
                .as_ref(),
            &ress[32_768..36_864]
        );
        assert_eq!(oversized_lzma_decompress_count() - before, 2);
    }

    drop(arch);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn global_lzma_spill_cache_evicts_lru_and_purges_on_archive_drop() {
    let _lock = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _budget = BudgetGuard::set(512 * 1024);

    // 1. Direct unit test of GlobalLzmaSpillCache LRU eviction and purge_archive.
    let mut cache = GlobalLzmaSpillCache::new(100);
    let f1 = Arc::new(create_unlinked_spill_file().unwrap());
    let f2 = Arc::new(create_unlinked_spill_file().unwrap());
    let f3 = Arc::new(create_unlinked_spill_file().unwrap());
    cache.insert((1, 0), 60, f1.clone());
    cache.insert((1, 1), 40, f2.clone());
    assert_eq!(cache.cached_bytes(), 100);

    // Touch (1, 0) so (1, 1) becomes the LRU victim when inserting (2, 0) of size 40.
    assert!(cache.get((1, 0)).is_some());
    cache.insert((2, 0), 40, f3.clone());
    assert_eq!(cache.cached_bytes(), 100);
    assert!(
        cache.get((1, 0)).is_some(),
        "hot spill entry must survive LRU eviction"
    );
    assert!(
        cache.get((1, 1)).is_none(),
        "cold spill entry must be evicted first"
    );
    assert!(cache.get((2, 0)).is_some());

    // Entries larger than max_bytes are not retained.
    cache.insert((3, 0), 101, f1.clone());
    assert!(cache.get((3, 0)).is_none());
    assert_eq!(cache.cached_bytes(), 100);

    // purge_archive removes only the targeted archive's spill entries.
    cache.purge_archive(1);
    assert_eq!(cache.cached_bytes(), 40);
    assert!(cache.get((1, 0)).is_none());
    assert!(cache.get((2, 0)).is_some());

    cache.evict_all();
    assert_eq!(cache.cached_bytes(), 0);

    // 2. End-to-end Drop test: dropping a LazyLzma Archive purges its spill entry from the global cache.
    evict_global_block_cache();
    assert_eq!(global_lzma_spill_cached_bytes(), 0);

    let cab = pattern(29, 64 * 1024);
    let ress = pattern(71, 2 * 1024 * 1024 - cab.len());
    let (raw_archive, _) = Bundle {
        unity_version: "6000.0.71f1".to_string(),
        files: vec![
            BundleFile {
                path: "CAB-drop-lzma".to_string(),
                flags: NODE_SERIALIZED,
                data: cab.clone(),
            },
            BundleFile {
                path: "CAB-drop-lzma.resS".to_string(),
                flags: 0,
                data: ress.clone(),
            },
        ],
    }
    .write_with_compression(1, false)
    .unwrap();

    let dir = std::env::temp_dir().join(format!(
        "unbound-lzma-drop-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("drop_lzma.bundle");
    std::fs::write(&path, &raw_archive).unwrap();

    {
        let arch = Archive::open_file(&path, 0, 0).unwrap();
        assert_eq!(
            arch.stream("CAB-drop-lzma.resS", 1024, 4096)
                .unwrap()
                .as_ref(),
            &ress[1024..5120]
        );
        assert!(
            global_lzma_spill_cached_bytes() >= (cab.len() + ress.len()) as u64,
            "oversized LZMA read must populate global spill cache"
        );
    }
    assert_eq!(
        global_lzma_spill_cached_bytes(),
        0,
        "dropping Archive must purge its spill entry from global_lzma_spill_cache"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
