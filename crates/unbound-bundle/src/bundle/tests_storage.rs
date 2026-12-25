//! Unit tests for chunked/eager archive storage selection, lazy block-boundary reading, global
//! decoded-block cache eviction, and header info-size bounds.

use std::fs::File;
use std::sync::Arc;

use super::archive::{Archive, ArchiveStorage};
use super::chunked::{GLOBAL_CHUNK_CACHE_MAX_BYTES, GlobalBlockCache};
use super::layout::{Block, CrcMismatch, Layout, MAX_BUNDLE_INFO_BYTES};
use super::tests_archive::{archive, pattern};

#[test]
fn archive_lazy_chunked_file_and_memory_match_eager_across_block_boundaries() {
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
