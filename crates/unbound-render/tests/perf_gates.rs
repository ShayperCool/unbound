//! Deterministic Tier 1 CI performance, allocation, VRAM, and algorithmic complexity gates.
//!
//! Runs in a dedicated integration-test binary with its own `#[global_allocator]` counting wrapper
//! so normal builds and other tests pay zero allocator overhead. Tests serialize internally via
//! `SERIAL` so multi-threaded `cargo test --workspace` never races Rayon saturation against
//! scaling-ratio checks.
//!
//! Run with:
//! `cargo test --release --locked -p unbound-render --test perf_gates`

#![cfg(feature = "desktop")]

#[path = "common/perf_fixtures.rs"]
mod perf_fixtures;

use std::hint::black_box;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use perf_fixtures::{
    build_draw_stream, build_hierarchies, destroy_hierarchies, make_box_planes,
    make_synthetic_uyb3, measure_allocs, populate_cull_world, setup_draw_table_world,
};
use unbound_assets::texture::{BlockFormat, compress_level};
use unbound_bundle::udoc;
use unbound_bundle::udocpack::{ChunkCodec, UdocPackBuilder, UdocPackConfig, UdocPackReader};
use unbound_bundle::utex::{self, UtexFormat};
use unbound_render::commands::{self, Command};
use unbound_render::resources::{block_format, can_upload_blocks};
use unbound_world::culling::{self, SrpCullParams};
use unbound_world::draw_table;
use unbound_world::hierarchy::{self, TransformHierarchyHeader};
use unbound_world::render_world::NativeLodParams;

static SERIAL: Mutex<()> = Mutex::new(());

fn min_duration(iters: usize, mut f: impl FnMut()) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..iters {
        let t0 = Instant::now();
        f();
        let dt = t0.elapsed();
        if dt < best {
            best = dt;
        }
    }
    best
}

#[test]
fn gate_draw_stream_parse_steady_state_zero_alloc_and_linear_scaling() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let stream_1k = build_draw_stream(1_000);
    let stream_4k = build_draw_stream(4_000);
    let stream_5k = build_draw_stream(5_000);

    // Warm up the thread-local CommandBatch pool up to 5,000 draws so steady-state parsing
    // reuses pooled arenas with zero heap allocations.
    for _ in 0..3 {
        let b = commands::parse(&stream_5k).expect("parse 5k warmup");
        assert!(b.commands().len() >= 5_000);
        drop(b);
    }

    let (batch_1k, alloc_1k) = measure_allocs(|| commands::parse(&stream_1k).expect("parse 1k"));
    let draws_1k = batch_1k
        .commands()
        .iter()
        .filter(|c| matches!(c, Command::Draw(_)))
        .count();
    assert_eq!(draws_1k, 1_000);
    drop(batch_1k);
    assert_eq!(
        alloc_1k.alloc_count, 0,
        "steady-state commands::parse(1k) must perform 0 heap allocs, got {alloc_1k:?}"
    );
    assert_eq!(
        alloc_1k.alloc_bytes, 0,
        "steady-state commands::parse(1k) must allocate 0 bytes, got {alloc_1k:?}"
    );

    let (batch_5k, alloc_5k) = measure_allocs(|| commands::parse(&stream_5k).expect("parse 5k"));
    let draws_5k = batch_5k
        .commands()
        .iter()
        .filter(|c| matches!(c, Command::Draw(_)))
        .count();
    assert_eq!(draws_5k, 5_000);
    drop(batch_5k);
    assert_eq!(
        alloc_5k.alloc_count, 0,
        "steady-state commands::parse(5k) must perform 0 heap allocs, got {alloc_5k:?}"
    );
    assert_eq!(
        alloc_5k.alloc_bytes, 0,
        "steady-state commands::parse(5k) must allocate 0 bytes, got {alloc_5k:?}"
    );

    // Algorithmic O(N) vs O(N^2) check: 4x draw count must scale linearly, never quadratically (~16x).
    let stream_ratio = stream_4k.len() as f64 / stream_1k.len() as f64;
    assert!(
        stream_ratio < 4.5,
        "encoded command stream size grew super-linearly: 4k/1k ratio = {stream_ratio:.2}"
    );
    let t1 = min_duration(15, || {
        let b = commands::parse(black_box(&stream_1k)).unwrap();
        black_box(b.commands().len());
    });
    let t4 = min_duration(15, || {
        let b = commands::parse(black_box(&stream_4k)).unwrap();
        black_box(b.commands().len());
    });
    let time_ratio = t4.as_secs_f64() / t1.as_secs_f64().max(1e-9);
    assert!(
        time_ratio < 10.0,
        "commands::parse 1k->4k scaling looks quadratic: t1={t1:?}, t4={t4:?}, ratio={time_ratio:.2}"
    );
}

#[test]
fn gate_draw_table_sort_and_emit_zero_alloc_and_linear_scaling() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (mut rw_1k, slots_1k, params_1k) = setup_draw_table_world(1_000);
    let (mut rw_4k, slots_4k, params_4k) = setup_draw_table_world(4_000);
    let (mut rw_5k, slots_5k, params_5k) = setup_draw_table_world(5_000);

    for _ in 0..5 {
        unsafe {
            draw_table::collect_and_emit_visible(&mut rw_1k, 0, &slots_1k, &params_1k);
            draw_table::collect_and_emit_visible(&mut rw_4k, 0, &slots_4k, &params_4k);
            draw_table::collect_and_emit_visible(&mut rw_5k, 0, &slots_5k, &params_5k);
        }
    }

    let (res_1k, alloc_1k) = measure_allocs(|| unsafe {
        draw_table::collect_and_emit_visible(&mut rw_1k, 0, &slots_1k, &params_1k)
    });
    assert!(res_1k.stream_bytes_len > 0);
    assert_eq!(
        alloc_1k.alloc_count, 0,
        "steady-state draw_table emit (1k) must perform 0 heap allocs, got {alloc_1k:?}"
    );
    assert_eq!(
        alloc_1k.alloc_bytes, 0,
        "steady-state draw_table emit (1k) must allocate 0 bytes, got {alloc_1k:?}"
    );

    let (res_5k, alloc_5k) = measure_allocs(|| unsafe {
        draw_table::collect_and_emit_visible(&mut rw_5k, 0, &slots_5k, &params_5k)
    });
    assert!(res_5k.stream_bytes_len > res_1k.stream_bytes_len);
    assert_eq!(
        alloc_5k.alloc_count, 0,
        "steady-state draw_table emit (5k) must perform 0 heap allocs, got {alloc_5k:?}"
    );
    assert_eq!(
        alloc_5k.alloc_bytes, 0,
        "steady-state draw_table emit (5k) must allocate 0 bytes, got {alloc_5k:?}"
    );

    // Check emitted stream scales linearly and runtime scales sub-quadratically (1k -> 4k).
    let res_4k =
        unsafe { draw_table::collect_and_emit_visible(&mut rw_4k, 0, &slots_4k, &params_4k) };
    let bytes_ratio = res_4k.stream_bytes_len as f64 / res_1k.stream_bytes_len as f64;
    assert!(
        bytes_ratio < 4.5,
        "draw_table emitted bytes grew super-linearly: 4k/1k ratio = {bytes_ratio:.2}"
    );

    let t1 = min_duration(15, || {
        black_box(unsafe {
            draw_table::collect_and_emit_visible(&mut rw_1k, 0, &slots_1k, &params_1k)
        });
    });
    let t4 = min_duration(15, || {
        black_box(unsafe {
            draw_table::collect_and_emit_visible(&mut rw_4k, 0, &slots_4k, &params_4k)
        });
    });
    let time_ratio = t4.as_secs_f64() / t1.as_secs_f64().max(1e-9);
    assert!(
        time_ratio < 10.0,
        "draw_table sort/emit 1k->4k scaling looks quadratic: t1={t1:?}, t4={t4:?}, ratio={time_ratio:.2}"
    );
}

#[test]
fn gate_native_astc_and_etc2_block_upload_vram_footprint() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    use wgpu::Features as F;

    // Verify POT ASTC footprints (including non-multiple-of-POT 5x5, 6x6, 10x10, 12x12) and ETC2
    // upload natively as GPU blocks rather than falling back to uncompressed RGBA8 (8.96x bloat
    // for ASTC 6x6 at 1024x1024).
    let astc_cases = [
        (UtexFormat::Astc4x4, 4u32, 3.5_f64),
        (UtexFormat::Astc5x5, 5u32, 5.5_f64),
        (UtexFormat::Astc6x6, 6u32, 8.5_f64),
        (UtexFormat::Astc8x8, 8u32, 15.0_f64),
        (UtexFormat::Astc10x10, 10u32, 23.0_f64),
        (UtexFormat::Astc12x12, 12u32, 32.0_f64),
    ];

    for (utex_fmt, expected_block_dim, min_savings_ratio) in astc_cases {
        let gpu_code = utex_fmt.to_gpu_packet_format(true);
        let wgpu_fmt = block_format(gpu_code).expect("ASTC wgpu TextureFormat");
        let (bw, bh) = wgpu_fmt.block_dimensions();
        assert_eq!((bw, bh), (expected_block_dim, expected_block_dim));
        let bpb = wgpu_fmt
            .block_copy_size(None)
            .expect("ASTC block byte size");
        assert_eq!(bpb, 16);

        for size in [256u32, 1024u32] {
            assert!(
                can_upload_blocks(
                    gpu_code,
                    size as i32,
                    size as i32,
                    F::TEXTURE_COMPRESSION_ASTC
                ),
                "POT {size}x{size} {utex_fmt:?} must take native block-upload path when ASTC is supported"
            );
            assert!(
                !can_upload_blocks(gpu_code, size as i32, size as i32, F::empty()),
                "{utex_fmt:?} must not claim native upload without ASTC feature"
            );

            let compressed_vram = (size.div_ceil(bw) as usize)
                .checked_mul(size.div_ceil(bh) as usize)
                .unwrap()
                .checked_mul(bpb as usize)
                .unwrap();
            let rgba8_fallback_vram = (size as usize) * (size as usize) * 4;
            let savings = rgba8_fallback_vram as f64 / compressed_vram as f64;
            assert!(
                savings >= min_savings_ratio,
                "{utex_fmt:?} at {size}x{size}: expected >= {min_savings_ratio:.1}x VRAM savings vs RGBA8, got {savings:.2}x ({compressed_vram} vs {rgba8_fallback_vram})"
            );
        }
    }

    // Verify ETC2 RGB8 (8 B/block = 8x smaller than RGBA8) and RGBA8 (16 B/block = 4x smaller).
    for (utex_fmt, expected_bpb, min_savings_ratio) in [
        (UtexFormat::Etc2Rgb8, 8u32, 7.9_f64),
        (UtexFormat::Etc2Rgba8, 16u32, 3.9_f64),
    ] {
        let gpu_code = utex_fmt.to_gpu_packet_format(true);
        let wgpu_fmt = block_format(gpu_code).expect("ETC2 wgpu TextureFormat");
        assert_eq!(wgpu_fmt.block_dimensions(), (4, 4));
        assert_eq!(wgpu_fmt.block_copy_size(None), Some(expected_bpb));
        assert!(can_upload_blocks(
            gpu_code,
            1024,
            1024,
            F::TEXTURE_COMPRESSION_ETC2
        ));
        let compressed_vram = (1024usize / 4) * (1024usize / 4) * (expected_bpb as usize);
        let rgba8_vram = 1024usize * 1024usize * 4;
        assert!(rgba8_vram as f64 / compressed_vram as f64 >= min_savings_ratio);
    }

    // End-to-end encode + .utex container round-trip check: ASTC 6x6 and ETC2 RGBA8 preserve
    // native compressed block footprint without inflating to RGBA8.
    let w = 64u32;
    let h = 64u32;
    let rgba: Vec<u8> = (0..(w * h * 4) as usize)
        .map(|i| ((i * 37 + 13) & 0xff) as u8)
        .collect();
    let astc6_blocks = compress_level(BlockFormat::Astc6x6, &rgba, w, h);
    let expected_astc6_bytes = (w.div_ceil(6) * h.div_ceil(6) * 16) as usize;
    assert_eq!(astc6_blocks.len(), expected_astc6_bytes);
    assert!(
        astc6_blocks.len() * 8 < rgba.len(),
        "ASTC 6x6 blocks must be >8x smaller than RGBA8"
    );

    let etc2_blocks = compress_level(BlockFormat::Etc2Rgba8, &rgba, w, h);
    let expected_etc2_bytes = (w.div_ceil(4) * h.div_ceil(4) * 16) as usize;
    assert_eq!(etc2_blocks.len(), expected_etc2_bytes);

    let utex_bytes = utex::encode(UtexFormat::Astc6x6, true, w, h, &astc6_blocks).unwrap();
    // Warm up and verify bounded allocations + peak live bytes on .utex decode.
    let _ = utex::decode(&utex_bytes).unwrap();
    let (decoded, alloc) = measure_allocs(|| utex::decode(&utex_bytes).unwrap());
    assert_eq!(decoded.format, UtexFormat::Astc6x6);
    assert_eq!(decoded.blocks().len(), expected_astc6_bytes);
    assert!(
        alloc.alloc_count <= 4,
        "utex::decode should make <= 4 allocations, got {alloc:?}"
    );
    assert!(
        alloc.peak_live_bytes <= utex_bytes.len() * 3 + 4096,
        "utex::decode peak live bytes exceeded bound: {alloc:?} for {}B container",
        utex_bytes.len()
    );
}

#[test]
fn gate_udoc_and_udocpack_hot_path_alloc_and_memory_bounds() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let raw_sample = make_synthetic_uyb3(0, 2048);

    // Zero-copy raw UYB3 decode_cow must perform 0 allocations.
    let (borrowed, cow_alloc) = measure_allocs(|| udoc::decode_cow(&raw_sample).unwrap());
    assert_eq!(borrowed.len(), raw_sample.len());
    drop(borrowed);
    assert_eq!(
        cow_alloc.alloc_count, 0,
        "udoc::decode_cow on raw UYB3 must perform 0 allocs, got {cow_alloc:?}"
    );

    // Build a 1,000-entry UDP1 archive and verify compression + bounded cache & lookup allocs.
    let mut cfg = UdocPackConfig::default();
    cfg.asset_codec = ChunkCodec::Lz4;
    cfg.scene_codec = ChunkCodec::Lz4;
    cfg.asset_chunk_target_bytes = 64 * 1024;
    let mut builder = UdocPackBuilder::new(cfg);

    let entry_count = 1_000usize;
    let entry_len = 1_536usize;
    let mut keys = Vec::with_capacity(entry_count);
    for i in 0..entry_count {
        let key = format!("assets/prefabs/group_{:02}/item_{i:04}.prefab.udoc", i % 16);
        let raw = make_synthetic_uyb3(i, entry_len);
        builder.add_entry(&key, raw).unwrap();
        keys.push(key);
    }
    let (archive, stats) = builder.finish_bytes().unwrap();
    assert_eq!(stats.entry_count, entry_count);
    assert!(
        stats.total_archive_bytes < stats.total_uncompressed_bytes / 4,
        "UDP1 LZ4 pack failed to compress repetitive .udoc entries: {} vs {}",
        stats.total_archive_bytes,
        stats.total_uncompressed_bytes
    );

    let reader = UdocPackReader::from_bytes(archive).unwrap();
    let max_cache_bytes = 256 * 1024;
    reader.set_cache_limits(4, max_cache_bytes);

    // Warm one chunk into LRU cache, then verify cached entry lookup is bounded to <= 2 allocs
    // (the returned entry Vec) and never re-decompresses the chunk.
    let hot_key = &keys[0];
    let _ = reader.read_entry(hot_key).unwrap().unwrap();
    let (entry_bytes, lookup_alloc) =
        measure_allocs(|| reader.read_entry(hot_key).unwrap().unwrap());
    assert_eq!(entry_bytes.len(), entry_len);
    drop(entry_bytes);
    assert!(
        lookup_alloc.alloc_count <= 2,
        "cached UdocPackReader::read_entry should allocate <= 2 times, got {lookup_alloc:?}"
    );
    assert!(
        lookup_alloc.peak_live_bytes <= entry_len * 2 + 1024,
        "cached UdocPackReader::read_entry peak live bytes exceeded bound: {lookup_alloc:?}"
    );

    // Scanning all 1,000 entries must keep the reader's LRU cache strictly within its byte cap.
    for key in &keys {
        let data = reader.read_entry(key).unwrap().unwrap();
        assert_eq!(data.len(), entry_len);
    }
    assert!(
        reader.cached_bytes() <= max_cache_bytes,
        "UdocPackReader LRU cache exceeded byte cap: {} > {max_cache_bytes}",
        reader.cached_bytes()
    );
}

#[test]
fn gate_transform_hierarchy_and_culling_zero_alloc_and_linear_scaling() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let headers_1k = build_hierarchies(1_000);
    let headers_4k = build_hierarchies(4_000);

    // 1) Transform hierarchy dirty propagation: 0 steady-state allocs + linear scaling 1k -> 4k.
    let step_hierarchy = |headers: &[*mut TransformHierarchyHeader], delta: f32| unsafe {
        for &h in headers {
            (*(*h).local_pos)[0] += delta;
            hierarchy::mark_subtree_dirty(&mut *h, 0, true);
            hierarchy::propagate_hierarchy(&mut *h, true);
        }
    };

    step_hierarchy(&headers_1k, 0.1);
    step_hierarchy(&headers_4k, 0.1);

    let (_, alloc_h1) = measure_allocs(|| step_hierarchy(&headers_1k, -0.1));
    let (_, alloc_h4) = measure_allocs(|| step_hierarchy(&headers_4k, -0.1));
    assert_eq!(
        alloc_h1.alloc_count, 0,
        "transform hierarchy propagation (1k) must perform 0 heap allocs, got {alloc_h1:?}"
    );
    assert_eq!(
        alloc_h4.alloc_count, 0,
        "transform hierarchy propagation (4k) must perform 0 heap allocs, got {alloc_h4:?}"
    );

    let mut sign = 1.0f32;
    let th1 = min_duration(25, || {
        sign = -sign;
        step_hierarchy(&headers_1k, 0.01 * sign);
    });
    let th4 = min_duration(25, || {
        sign = -sign;
        step_hierarchy(&headers_4k, 0.01 * sign);
    });
    let h_ratio = th4.as_secs_f64() / th1.as_secs_f64().max(1e-9);
    assert!(
        h_ratio < 10.0,
        "transform hierarchy 1k->4k scaling looks quadratic: t1={th1:?}, t4={th4:?}, ratio={h_ratio:.2}"
    );

    // 2) Frustum culling (cull_camera_srp): 0 steady-state allocs + linear/sublinear scaling 1k -> 4k.
    let mut rw_1k = populate_cull_world(&headers_1k, 1_000);
    let mut rw_4k = populate_cull_world(&headers_4k, 4_000);
    let srp_params = SrpCullParams {
        culling_mask: u32::MAX,
        plane_count: 6,
        planes: make_box_planes(0.0, 5.0, 0.0, 38.0, 20.0, 38.0),
        lod: NativeLodParams::default(),
        frame_count: 1,
        mark_visible: 1,
        transform_measured: 1,
        bounds_measured: 1,
        force_brute_force: 0,
        scene_culling_mask: u64::MAX,
    };

    let mut vis_1k = vec![0u32; 1_000];
    let mut new_1k = vec![0u32; 1_000];
    let mut gpu_1k = vec![0u32; 1_000];
    let mut probe_1k = vec![0u32; 1_000];

    let mut vis_4k = vec![0u32; 4_000];
    let mut new_4k = vec![0u32; 4_000];
    let mut gpu_4k = vec![0u32; 4_000];
    let mut probe_4k = vec![0u32; 4_000];

    for f in 1..=5 {
        let mut p = srp_params;
        p.frame_count = f;
        culling::cull_camera_srp(
            &mut rw_1k,
            &p,
            &mut vis_1k,
            &mut new_1k,
            &mut gpu_1k,
            &mut probe_1k,
        );
        culling::cull_camera_srp(
            &mut rw_4k,
            &p,
            &mut vis_4k,
            &mut new_4k,
            &mut gpu_4k,
            &mut probe_4k,
        );
    }

    let (c1, alloc_c1) = measure_allocs(|| {
        let mut p = srp_params;
        p.frame_count = 10;
        culling::cull_camera_srp(
            &mut rw_1k,
            &p,
            &mut vis_1k,
            &mut new_1k,
            &mut gpu_1k,
            &mut probe_1k,
        )
    });
    assert!(c1.visible_count > 0);
    assert_eq!(
        alloc_c1.alloc_count, 0,
        "steady-state frustum culling (1k) must perform 0 heap allocs, got {alloc_c1:?}"
    );

    let (c4, alloc_c4) = measure_allocs(|| {
        let mut p = srp_params;
        p.frame_count = 10;
        culling::cull_camera_srp(
            &mut rw_4k,
            &p,
            &mut vis_4k,
            &mut new_4k,
            &mut gpu_4k,
            &mut probe_4k,
        )
    });
    assert!(c4.visible_count > c1.visible_count);
    assert_eq!(
        alloc_c4.alloc_count, 0,
        "steady-state frustum culling (4k) must perform 0 heap allocs, got {alloc_c4:?}"
    );

    let mut frame = 20;
    let tc1 = min_duration(25, || {
        frame += 1;
        let mut p = srp_params;
        p.frame_count = frame;
        black_box(culling::cull_camera_srp(
            &mut rw_1k,
            &p,
            &mut vis_1k,
            &mut new_1k,
            &mut gpu_1k,
            &mut probe_1k,
        ));
    });
    let tc4 = min_duration(25, || {
        frame += 1;
        let mut p = srp_params;
        p.frame_count = frame;
        black_box(culling::cull_camera_srp(
            &mut rw_4k,
            &p,
            &mut vis_4k,
            &mut new_4k,
            &mut gpu_4k,
            &mut probe_4k,
        ));
    });
    let c_ratio = tc4.as_secs_f64() / tc1.as_secs_f64().max(1e-9);
    assert!(
        c_ratio < 10.0,
        "frustum culling 1k->4k scaling looks quadratic: t1={tc1:?}, t4={tc4:?}, ratio={c_ratio:.2}"
    );

    destroy_hierarchies(headers_1k.into_iter().chain(headers_4k));
}
