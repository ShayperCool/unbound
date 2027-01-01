//! Unit tests for UnityFS archive CRC-32 verification, compression/writing round-trips,
//! cache-form rewriting, LZMA decoding, and selective serialized-file document loading.

use anyhow::Result;

use super::archive::{Archive, ArchiveStorage};
use super::cache::{CACHE_REWRITTEN_FLAGS_LZ4, cache_form, cache_form_file};
#[cfg(feature = "lz4-hc")]
use super::cache::{CACHE_REWRITTEN_FLAGS_LZ4HC, CacheCompression, cache_form_with};
use super::compression::decompress_into;
use super::layout::CrcMismatch;
use super::{Bundle, BundleFile, NODE_SERIALIZED};

/// A UnityFS format 8 archive: uncompressed block and directory information after the header
/// (flags 0x240, as the Editor's bundles here), then `blocks` (uncompressed bytes, compression
/// 0 none or 2 LZ4) whose content holds `nodes` (offset, size, path). Also each block's start.
pub(super) fn archive(
    blocks: &[(&[u8], u32)],
    nodes: &[(usize, usize, &str)],
) -> (Vec<u8>, Vec<usize>) {
    let packed: Vec<Vec<u8>> = blocks
        .iter()
        .map(|(bytes, compression)| match compression {
            0 => bytes.to_vec(),
            2 => lz4_flex::block::compress(bytes),
            other => panic!("compression {other}"),
        })
        .collect();
    let mut info = vec![0u8; 16];
    info.extend((blocks.len() as u32).to_be_bytes());
    for ((bytes, compression), stored) in blocks.iter().zip(&packed) {
        info.extend((bytes.len() as u32).to_be_bytes());
        info.extend((stored.len() as u32).to_be_bytes());
        info.extend((*compression as u16).to_be_bytes());
    }
    info.extend((nodes.len() as u32).to_be_bytes());
    for (offset, size, path) in nodes {
        info.extend((*offset as i64).to_be_bytes());
        info.extend((*size as i64).to_be_bytes());
        info.extend(NODE_SERIALIZED.to_be_bytes());
        info.extend(path.as_bytes());
        info.push(0);
    }
    let mut out = b"UnityFS\0".to_vec();
    out.extend(8u32.to_be_bytes());
    out.extend(b"5.x.x\06000.0.71f1\0");
    let size_at = out.len();
    out.extend(0i64.to_be_bytes());
    out.extend((info.len() as u32).to_be_bytes());
    out.extend((info.len() as u32).to_be_bytes());
    out.extend(0x240u32.to_be_bytes());
    out.resize(out.len().div_ceil(16) * 16, 0);
    out.extend(&info);
    out.resize(out.len().div_ceil(16) * 16, 0);
    let mut starts = Vec::new();
    for stored in &packed {
        starts.push(out.len());
        out.extend(stored);
    }
    let total = out.len() as i64;
    out[size_at..size_at + 8].copy_from_slice(&total.to_be_bytes());
    (out, starts)
}

pub(super) fn pattern(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| seed.wrapping_add((i % 7) as u8)).collect()
}

/// Three blocks (LZ4, none, LZ4) holding two files with ten unowned bytes between them.
fn three_blocks() -> (Vec<u8>, Vec<usize>, Vec<u8>) {
    let (a, b, c) = (pattern(1, 40), pattern(60, 24), pattern(120, 50));
    let content = [a.as_slice(), b.as_slice(), c.as_slice()].concat();
    let (data, starts) = archive(
        &[(a.as_slice(), 2), (b.as_slice(), 0), (c.as_slice(), 2)],
        &[(0, 30, "CAB-a"), (40, 74, "CAB-a.resS")],
    );
    (data, starts, content)
}

fn same_files(a: &Bundle, b: &Bundle) {
    let files = |x: &Bundle| -> Vec<(String, u32, Vec<u8>)> {
        x.files
            .iter()
            .map(|f| (f.path.clone(), f.flags, f.data.clone()))
            .collect()
    };
    assert_eq!(files(a), files(b));
}

fn mismatch(result: Result<Bundle>) -> String {
    let error = format!("{:#}", result.err().expect("a CRC mismatch"));
    assert!(error.contains("CRC mismatch"), "{error}");
    error
}

#[test]
fn the_checksum_is_ieee_crc32_and_streams_across_blocks() {
    // CRC-32/ISO-HDLC's published check values, independent of any bundle.
    assert_eq!(crc32fast::hash(b"123456789"), 0xcbf4_3926);
    assert_eq!(
        crc32fast::hash(b"The quick brown fox jumps over the lazy dog"),
        0x414f_a339
    );
    assert_eq!(crc32fast::hash(b""), 0);
    let mut split = crc32fast::Hasher::new();
    split.update(b"1234");
    split.update(b"");
    split.update(b"56789");
    assert_eq!(split.finalize(), 0xcbf4_3926);
}

/// The Editor's bundles of `tests/projects/assetbundles` and the `CRC:` of their `.manifest`
/// files, uncompressed, LZ4 (the scene's in six blocks) and LZMA.
#[test]
fn editor_bundles_match_their_manifest_crc_in_every_compression() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/assetbundles/Reference/bundles");
    let mut things = Vec::new();
    for compression in ["none", "lz4", "lzma"] {
        for name in ["things", "scene"] {
            let path = root.join(compression).join(name);
            let data = std::fs::read(&path).unwrap();
            let manifest = std::fs::read_to_string(path.with_extension("manifest")).unwrap();
            let crc: u32 = manifest
                .lines()
                .find_map(|l| l.strip_prefix("CRC: "))
                .expect("a CRC line")
                .trim()
                .parse()
                .unwrap();
            assert_ne!(crc, 0);
            let checked = Bundle::parse_with_crc(&data, crc)
                .unwrap_or_else(|e| panic!("{compression}/{name}: {e:#}"));
            same_files(&checked, &Bundle::parse(&data).unwrap());
            let error = mismatch(Bundle::parse_with_crc(&data, crc ^ 1));
            assert!(error.contains(&crc.to_string()), "{error}");
            if name == "things" {
                things.push(crc);
            }
        }
    }
    // The same content, whatever its compression.
    assert_eq!(things, [things[0]; 3]);
}

#[test]
fn the_checksum_covers_every_block_and_the_bytes_between_files() {
    let (data, starts, content) = three_blocks();
    let crc = crc32fast::hash(&content);
    let checked = Bundle::parse_with_crc(&data, crc).unwrap();
    same_files(&checked, &Bundle::parse(&data).unwrap());
    assert_eq!(checked.files[0].data, content[..30]);
    assert_eq!(checked.files[1].data, content[40..]);
    // Not the files alone, one block, the stored (compressed) bytes or the whole archive.
    let files = [&content[..30], &content[40..]].concat();
    for wrong in [
        crc32fast::hash(&files),
        crc32fast::hash(&content[64..]),
        crc32fast::hash(&data[starts[0]..]),
        crc32fast::hash(&data),
    ] {
        assert_ne!(wrong, crc);
        mismatch(Bundle::parse_with_crc(&data, wrong));
    }
}

#[test]
fn a_zero_crc_skips_the_check_and_damaged_archives_fail() {
    let (data, starts, content) = three_blocks();
    let crc = crc32fast::hash(&content);
    // A changed byte of the uncompressed block: only a check notices.
    let mut changed = data.clone();
    changed[starts[1] + 5] ^= 0x55;
    let unchecked = Bundle::parse_with_crc(&changed, 0).unwrap();
    assert_ne!(unchecked.files[1].data, content[40..]);
    mismatch(Bundle::parse_with_crc(&changed, crc));
    // A damaged LZ4 block either does not decompress or does not match.
    let mut damaged = data.clone();
    damaged[starts[2] + 1] ^= 0xff;
    assert!(Bundle::parse_with_crc(&damaged, crc).is_err());
    // Truncated archives fail with and without a check.
    for end in [data.len() - 1, starts[1], 20] {
        assert!(Bundle::parse_with_crc(&data[..end], crc).is_err(), "{end}");
        assert!(Bundle::parse_with_crc(&data[..end], 0).is_err(), "{end}");
    }
    // Other archive kinds stay unsupported.
    let error = Bundle::parse_with_crc(b"UnityWeb\0\0\0\0\x03", crc).unwrap_err();
    assert!(format!("{error:#}").contains("not a UnityFS AssetBundle"));
}

#[test]
fn written_bundles_round_trip_with_crc() {
    let cases = [
        Bundle {
            unity_version: "6000.0.71f1".into(),
            files: Vec::new(),
        },
        Bundle {
            unity_version: "6000.0.71f1".into(),
            files: vec![
                BundleFile {
                    path: "4d/4d00.caw".into(),
                    flags: 0,
                    data: b"small".to_vec(),
                },
                BundleFile {
                    path: "4d/4d00.rsc.ref".into(),
                    flags: 0,
                    data: (0..300_000usize).map(|i| ((i * 7) % 251) as u8).collect(),
                },
                BundleFile {
                    path: "4d/4d00.iws.ref".into(),
                    flags: 4,
                    data: vec![0xAB; 200_000],
                },
            ],
        },
    ];
    for bundle in cases {
        let bytes = bundle.write();
        let content: Vec<u8> = bundle
            .files
            .iter()
            .flat_map(|f| f.data.iter().copied())
            .collect();
        let crc = crc32fast::hash(&content);
        let parsed = Bundle::parse_with_crc(&bytes, crc).unwrap();
        assert_eq!(parsed.unity_version, bundle.unity_version);
        same_files(&parsed, &bundle);
    }
}

#[test]
fn cache_form_lz4_flex_uses_lz4_info_flags_and_preserves_content() {
    let body: Vec<u8> = (0..150_000usize).map(|i| ((i * 13) % 251) as u8).collect();
    let (raw_bundle, _) = archive(&[(&body, 0)], &[(0, body.len(), "CAB-a")]);
    let kept = cache_form(&raw_bundle, false).unwrap();
    assert!(!kept.rewritten);
    assert_eq!(kept.data, raw_bundle);
    assert_eq!(kept.required_space, raw_bundle.len() as u64);

    let compressed = cache_form(&raw_bundle, true).unwrap();
    assert!(compressed.rewritten);
    let flags = u32::from_be_bytes(compressed.data[46..50].try_into().unwrap());
    assert_eq!(flags, CACHE_REWRITTEN_FLAGS_LZ4);
    let parsed = Bundle::parse(&compressed.data).unwrap();
    assert_eq!(parsed.files.len(), 1);
    assert_eq!(parsed.files[0].data, body);

    let uncompressed = cache_form(&compressed.data, false).unwrap();
    assert!(uncompressed.rewritten);
    let flags = u32::from_be_bytes(uncompressed.data[46..50].try_into().unwrap());
    assert_eq!(flags, CACHE_REWRITTEN_FLAGS_LZ4);
    let parsed = Bundle::parse(&uncompressed.data).unwrap();
    assert_eq!(parsed.files[0].data, body);
}

#[test]
fn cache_form_file_copies_compatible_archives_and_rewrites_incompatible_ones() {
    let body: Vec<u8> = (0..150_000usize)
        .map(|i| ((i * 19 + 7) % 251) as u8)
        .collect();
    let (raw_bundle, _) = archive(&[(&body, 0)], &[(0, body.len(), "CAB-a")]);
    let lz4_bundle = cache_form(&raw_bundle, true).unwrap().data;

    let tmp = std::env::temp_dir().join(format!(
        "unbound-cache-form-file-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // Already LZ4 with compress=true -> direct disk copy (rewritten=false, byte-identical).
    let lz4_src = tmp.join("already_lz4.bundle");
    let lz4_dst = tmp.join("nested/kept_lz4.bundle");
    std::fs::write(&lz4_src, &lz4_bundle).unwrap();
    let kept = cache_form_file(&lz4_src, &lz4_dst, true).unwrap();
    assert!(!kept.rewritten);
    assert_eq!(kept.required_space, lz4_bundle.len() as u64);
    assert_eq!(std::fs::read(&lz4_dst).unwrap(), lz4_bundle);

    // Uncompressed with compress=true -> rewritten to LZ4.
    let raw_src = tmp.join("raw.bundle");
    let rw_dst = tmp.join("rewritten.bundle");
    std::fs::write(&raw_src, &raw_bundle).unwrap();
    let rewritten = cache_form_file(&raw_src, &rw_dst, true).unwrap();
    assert!(rewritten.rewritten);
    let parsed = Bundle::parse(&std::fs::read(&rw_dst).unwrap()).unwrap();
    assert_eq!(parsed.files[0].data, body);

    // Invalid archive fails cleanly without writing dest.
    let bad_src = tmp.join("bad.bundle");
    let bad_dst = tmp.join("bad_out.bundle");
    std::fs::write(&bad_src, b"not-a-unityfs-bundle").unwrap();
    assert!(cache_form_file(&bad_src, &bad_dst, true).is_err());
    assert!(!bad_dst.exists());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(feature = "lz4-hc")]
#[test]
fn cache_form_reference_lz4hc_uses_lz4hc_info_flags_and_preserves_content() {
    let body: Vec<u8> = (0..150_000usize).map(|i| ((i * 13) % 251) as u8).collect();
    let (raw_bundle, _) = archive(&[(&body, 0)], &[(0, body.len(), "CAB-a")]);
    let compressed = cache_form_with(&raw_bundle, true, CacheCompression::ReferenceLz4Hc).unwrap();
    assert!(compressed.rewritten);
    let flags = u32::from_be_bytes(compressed.data[46..50].try_into().unwrap());
    assert_eq!(flags, CACHE_REWRITTEN_FLAGS_LZ4HC);
    let parsed = Bundle::parse(&compressed.data).unwrap();
    assert_eq!(parsed.files.len(), 1);
    assert_eq!(parsed.files[0].data, body);
}

#[test]
fn lzma_truncated_blocks_fail_cleanly_and_editor_lzma_archive_opens() {
    let _lock = super::tests_storage::CACHE_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut dst = [0u8; 16];
    assert!(decompress_into(&[0u8; 4], 1, &mut dst).is_err());
    assert!(decompress_into(&[0x5d, 0, 0, 0x10, 0, 0, 1, 2], 1, &mut dst).is_err());

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/assetbundles/Reference/bundles/lzma");
    for name in ["things", "scene"] {
        let path = root.join(name);
        let manifest = std::fs::read_to_string(path.with_extension("manifest")).unwrap();
        let crc: u32 = manifest
            .lines()
            .find_map(|l| l.strip_prefix("CRC: "))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let arch = Archive::open_file(&path, 0, crc).unwrap();
        let bundle = Bundle::parse_with_crc(&std::fs::read(&path).unwrap(), crc).unwrap();
        assert_eq!(arch.nodes.len(), bundle.files.len());
        for f in &bundle.files {
            assert_eq!(
                arch.file_bytes(&f.path).unwrap().as_ref(),
                f.data.as_slice()
            );
        }
    }
}

#[test]
fn header_documents_and_documents_for_ids_decode_only_requested_objects() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/assetbundles/Reference/bundles");
    for kind in ["lz4", "lzma"] {
        let path = base.join(kind).join("things");
        let arch = Archive::open_file(&path, 0, 0).unwrap();
        let serialized = arch
            .nodes
            .iter()
            .find(|n| n.flags & NODE_SERIALIZED != 0)
            .expect("serialized node");
        let full = arch.documents(&serialized.path).unwrap();
        assert!(full.len() > 2, "expected multiple objects in {kind}/things");

        // header_documents decodes strictly AssetBundle (142) and MonoScript (115) objects.
        let headers = arch.header_documents(&serialized.path).unwrap();
        assert!(!headers.is_empty());
        assert!(
            headers
                .iter()
                .all(|d| d.class_id == 142 || d.class_id == 115)
        );
        let expected_header_ids: Vec<i64> = full
            .iter()
            .filter(|d| d.class_id == 142 || d.class_id == 115)
            .map(|d| d.file_id)
            .collect();
        let actual_header_ids: Vec<i64> = headers.iter().map(|d| d.file_id).collect();
        assert_eq!(actual_header_ids, expected_header_ids);

        // Empty id list returns empty vec without error.
        assert!(
            arch.documents_for_ids(&serialized.path, &[])
                .unwrap()
                .is_empty()
        );

        // Single non-header id and multi-id subset decode exact matching documents.
        let non_header: Vec<i64> = full
            .iter()
            .filter(|d| d.class_id != 142 && d.class_id != 115)
            .take(2)
            .map(|d| d.file_id)
            .collect();
        assert!(!non_header.is_empty());
        let single = arch
            .documents_for_ids(&serialized.path, &non_header[..1])
            .unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].file_id, non_header[0]);

        let subset = arch
            .documents_for_ids(&serialized.path, &non_header)
            .unwrap();
        let subset_ids: Vec<i64> = subset.iter().map(|d| d.file_id).collect();
        assert_eq!(subset_ids, non_header);
        for doc in &subset {
            let full_doc = full.iter().find(|d| d.file_id == doc.file_id).unwrap();
            assert_eq!(doc.class_id, full_doc.class_id);
            assert_eq!(doc.type_name, full_doc.type_name);
        }
    }
}

#[test]
fn documents_for_closure_follows_local_refs_and_respects_skip_and_crc() {
    let _lock = super::tests_storage::CACHE_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/assetbundles/Reference/bundles");
    for kind in ["lz4", "lzma"] {
        let path = base.join(kind).join("things");
        let arch = Archive::open_file(&path, 0, 0).unwrap();
        let serialized = arch
            .nodes
            .iter()
            .find(|n| n.flags & NODE_SERIALIZED != 0)
            .expect("serialized node");
        let full = arch.documents(&serialized.path).unwrap();
        let go = full
            .iter()
            .find(|d| d.class_id == 1)
            .expect("GameObject in things bundle");
        let closure = arch
            .documents_for_closure(&serialized.path, &[go.file_id], &[])
            .unwrap();
        // A GameObject's transitive closure includes itself and at least its Transform (class 4)
        // while excluding bundle header objects (142/115) and unrelated assets in the file.
        assert!(closure.iter().any(|d| d.file_id == go.file_id));
        assert!(
            closure.iter().any(|d| d.class_id == 4),
            "expected Transform in GameObject closure for {kind}/things"
        );
        assert!(
            closure
                .iter()
                .all(|d| d.class_id != 142 && d.class_id != 115),
            "closure must exclude AssetBundle/MonoScript header objects"
        );
        assert!(
            closure.len() < full.len(),
            "closure ({}) should decode fewer objects than full file ({}) for {kind}/things",
            closure.len(),
            full.len()
        );

        // Passing a dependency in `skip` prevents re-decoding it while still returning `go`.
        let transform_id = closure.iter().find(|d| d.class_id == 4).unwrap().file_id;
        let skipped = arch
            .documents_for_closure(&serialized.path, &[go.file_id], &[transform_id])
            .unwrap();
        assert!(skipped.iter().any(|d| d.file_id == go.file_id));
        assert!(!skipped.iter().any(|d| d.file_id == transform_id));

        // Empty seeds returns empty without error.
        assert!(
            arch.documents_for_closure(&serialized.path, &[], &[])
                .unwrap()
                .is_empty()
        );
    }

    // Control: chunked LZ4 archive (>4 MiB, exercising both rayon parallel Hasher::combine and
    // multi-batch streaming CRC verification) validates cleanly via open_bytes, open_slice, and
    // open_file, and rejects a mismatched CRC cleanly.
    let mut payload = vec![0u8; 4 * 1024 * 1024 + 512 * 1024];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = ((i * 29 + 11) & 0xff) as u8;
    }
    let bundle = Bundle {
        unity_version: "6000.0.71f1".into(),
        files: vec![BundleFile {
            path: "CAB-crc-ctrl".into(),
            flags: 0,
            data: payload,
        }],
    };
    let (bytes, crc) = bundle.write_with_compression(2, false).unwrap();
    assert_ne!(crc, 0);
    let ok = Archive::open_bytes(bytes.clone(), crc).unwrap();
    assert!(matches!(ok.storage, ArchiveStorage::Chunked(_)));
    let ok_slice = Archive::open_slice(&bytes, crc).unwrap();
    assert!(matches!(ok_slice.storage, ArchiveStorage::Chunked(_)));
    let tmp_dir =
        std::env::temp_dir().join(format!("unbound-crc-multi-batch-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let tmp_path = tmp_dir.join("multi.bundle");
    std::fs::write(&tmp_path, &bytes).unwrap();
    let ok_file = Archive::open_file(&tmp_path, 0, crc).unwrap();
    #[cfg(unix)]
    assert!(matches!(ok_file.storage, ArchiveStorage::Chunked(_)));
    let err_file = Archive::open_file(&tmp_path, 0, crc ^ 1)
        .err()
        .expect("bad file CRC must fail");
    assert!(err_file.downcast_ref::<CrcMismatch>().is_some());
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let err = Archive::open_bytes(bytes, crc ^ 1)
        .err()
        .expect("bad CRC must fail");
    assert!(err.downcast_ref::<CrcMismatch>().is_some());
}

#[test]
fn write_with_compression_round_trips_all_modes_crc_and_version_stripping() {
    let payload_a: Vec<u8> = (0..180_000).map(|i| ((i * 31 + 7) % 251) as u8).collect();
    let payload_b = b"stream-resource-payload-1234567890".to_vec();
    let bundle = Bundle {
        unity_version: "6000.0.71f1".to_string(),
        files: vec![
            BundleFile {
                path: "CAB-test0001".to_string(),
                flags: NODE_SERIALIZED,
                data: payload_a.clone(),
            },
            BundleFile {
                path: "CAB-test0001.resS".to_string(),
                flags: 0,
                data: payload_b.clone(),
            },
        ],
    };

    let mut expected_crc = None;
    for compression in [0u32, 1, 2, 3] {
        let (bytes, crc) = bundle
            .write_with_compression(compression, false)
            .unwrap_or_else(|e| panic!("compression {compression} failed: {e}"));
        if let Some(prev) = expected_crc {
            assert_eq!(crc, prev, "CRC must be identical across compression modes");
        } else {
            expected_crc = Some(crc);
        }

        let parsed = Bundle::parse_with_crc(&bytes, crc)
            .unwrap_or_else(|e| panic!("parse_with_crc compression {compression}: {e}"));
        assert_eq!(parsed.unity_version, "6000.0.71f1");
        assert_eq!(parsed.files.len(), 2);
        assert_eq!(parsed.files[0].path, "CAB-test0001");
        assert_eq!(parsed.files[0].flags, NODE_SERIALIZED);
        assert_eq!(parsed.files[0].data, payload_a);
        assert_eq!(parsed.files[1].path, "CAB-test0001.resS");
        assert_eq!(parsed.files[1].data, payload_b);

        // Wrong CRC must be rejected.
        assert!(Bundle::parse_with_crc(&bytes, crc ^ 1).is_err());

        // Archive::open_slice must also read every file cleanly.
        let arch = Archive::open_slice(&bytes, crc)
            .unwrap_or_else(|e| panic!("Archive::open_slice compression {compression}: {e}"));
        assert_eq!(
            arch.file_bytes("CAB-test0001").unwrap().as_ref(),
            payload_a.as_slice()
        );
        assert_eq!(
            arch.file_bytes("CAB-test0001.resS").unwrap().as_ref(),
            payload_b.as_slice()
        );
    }

    // strip_unity_version writes 0.0.0 in the UnityFS header.
    let (stripped, crc) = bundle.write_with_compression(2, true).unwrap();
    let parsed = Bundle::parse_with_crc(&stripped, crc).unwrap();
    assert_eq!(parsed.unity_version, "0.0.0");
}

/// An editor-made LZMA bundle (one block for the whole content) goes the eager way: the block
/// cannot be looked up by offset, so its content has to be materialized next to the input.
#[test]
fn an_editor_lzma_bundle_is_read_in_one_go() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/assetbundles/Reference/bundles/lzma/things");
    let arch = Archive::open_bytes(std::fs::read(&path).unwrap(), 0).unwrap();
    assert!(matches!(arch.storage, ArchiveStorage::Eager(_)));
    assert!(!arch.nodes.is_empty());
}

#[test]
fn lzma_bundle_achieves_real_lz77_compression_and_decodes_in_both_backends() {
    // Repetitive serialized-object-like payload: LZ77 match finding shrinks this far below LZ4HC.
    let mut payload = Vec::with_capacity(512 * 1024);
    for i in 0..4096u32 {
        payload.extend_from_slice(
            b"ParticleSystem\0m_ObjectHideFlags\0m_LengthInSec\0m_Looping\x001.5\x000.33333334\x00",
        );
        payload.extend_from_slice(&i.to_le_bytes());
        payload
            .extend_from_slice(b"m_StartLifetime\0m_StartSpeed\0m_StartSize\0m_GravityModifier\0");
    }
    let bundle = Bundle {
        unity_version: "6000.0.71f1".to_string(),
        files: vec![BundleFile {
            path: "CAB-lzma-bench".to_string(),
            flags: NODE_SERIALIZED,
            data: payload.clone(),
        }],
    };
    let (lzma_bytes, lzma_crc) = bundle.write_with_compression(1, false).unwrap();
    let (lz4hc_bytes, lz4hc_crc) = bundle.write_with_compression(3, false).unwrap();
    assert_eq!(lzma_crc, lz4hc_crc);

    #[cfg(feature = "native-lzma")]
    {
        assert!(
            lzma_bytes.len() < lz4hc_bytes.len(),
            "LZMA ({}) should beat LZ4HC ({}) on repetitive CAB payload",
            lzma_bytes.len(),
            lz4hc_bytes.len()
        );
        assert!(
            lzma_bytes.len() * 10 < payload.len(),
            "LZMA ({}) should achieve >10x ratio on repetitive CAB payload ({})",
            lzma_bytes.len(),
            payload.len()
        );
    }

    // Round-trip through active Bundle::parse_with_crc (liblzma when native-lzma is enabled).
    let parsed = Bundle::parse_with_crc(&lzma_bytes, lzma_crc).unwrap();
    assert_eq!(parsed.files.len(), 1);
    assert_eq!(parsed.files[0].data, payload);

    // Also verify the raw UnityFS LZMA1 block decodes cleanly via pure-Rust `lzma-rs` (used on
    // mobile runtimes built without `native-lzma`).
    let layout = crate::bundle::Layout::read(&lzma_bytes).unwrap();
    assert_eq!(layout.blocks.len(), 1);
    assert_eq!(layout.blocks[0].flags & 0x3f, 1);
    let block_data =
        &lzma_bytes[layout.data_start..layout.data_start + layout.blocks[0].stored as usize];
    let mut pure_rust_out = Vec::with_capacity(payload.len());
    let options = lzma_rs::decompress::Options {
        unpacked_size: lzma_rs::decompress::UnpackedSize::UseProvided(Some(
            layout.blocks[0].size as u64,
        )),
        ..Default::default()
    };
    lzma_rs::lzma_decompress_with_options(
        &mut std::io::Cursor::new(block_data),
        &mut pure_rust_out,
        &options,
    )
    .expect("pure-Rust lzma-rs decoder must decode UnityFS LZMA1 block produced by liblzma");
    assert_eq!(pure_rust_out, payload);
}

#[test]
fn speculative_worker_decode_does_not_consume_bundle_objects() {
    use super::{OpenBundle, parse_documents_key};
    let _lock = super::tests_storage::CACHE_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/assetbundles/Reference/bundles/lz4/things");
    let archive = Archive::open_file(&path, 0, 0).unwrap();
    let file = archive
        .nodes
        .iter()
        .find(|n| n.flags & NODE_SERIALIZED != 0)
        .unwrap()
        .path
        .clone();
    let texture = archive
        .documents(&file)
        .unwrap()
        .into_iter()
        .find(|d| d.class_id == 28)
        .unwrap();
    let bundle = OpenBundle::new(Archive::open_file(&path, 0, 0).unwrap());
    let read = |mode: &str| {
        let key = format!("bundle:{mode}:1/{file}#{}", texture.file_id);
        let (_, target, request) = parse_documents_key(&key).unwrap();
        bundle.documents_for_request(target, request, true).unwrap()
    };
    let caller = std::thread::current().id();
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                assert_ne!(caller, std::thread::current().id());
                let prepared = read("prepare");
                assert!(prepared.iter().any(|d| d.file_id == texture.file_id));
                // Simulate cancellation by dropping the prepared texture and stream data.
            })
            .join()
            .unwrap();
    });
    assert!(read("closure").iter().any(|d| d.file_id == texture.file_id));
    assert!(read("closure").is_empty());

    // A speculative read followed by main-thread acceptance also skips shared
    // dependencies, without re-sending the whole loaded set with each new root.
    let docs = archive.documents(&file).unwrap();
    let go = docs.iter().find(|d| d.class_id == 1).unwrap().file_id;
    let request = |mode: &str, id: i64| {
        let key = format!("bundle:{mode}:1/{file}#{id}");
        let (_, target, request) = parse_documents_key(&key).unwrap();
        bundle.documents_for_request(target, request, true).unwrap()
    };
    let closure = request("prepare", go);
    let dep = closure.iter().find(|d| d.class_id == 4).unwrap().file_id;
    assert!(request("accept", dep).is_empty());
    let next = request("prepare", go);
    assert!(next.iter().any(|d| d.file_id == go));
    assert!(!next.iter().any(|d| d.file_id == dep));
}
