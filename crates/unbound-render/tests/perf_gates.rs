//! Deterministic Tier 1 CI performance, allocation, VRAM, and algorithmic complexity gates.
//!
//! Runs in a dedicated integration-test binary with its own `#[global_allocator]` counting wrapper
//! so normal builds and other tests pay zero allocator overhead.
//!
//! Run with:
//! `cargo test --release --locked -p unbound-render --test perf_gates -- --test-threads=1`

#![cfg(feature = "desktop")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::ptr;
use std::time::{Duration, Instant};

use unbound_assets::texture::{BlockFormat, compress_level};
use unbound_bundle::udoc;
use unbound_bundle::udocpack::{ChunkCodec, UdocPackBuilder, UdocPackConfig, UdocPackReader};
use unbound_bundle::utex::{self, UtexFormat};
use unbound_render::commands::{
    self, ArenaRange, Command, CommandBatch, Draw, DrawTint, FORWARD_PASSES, NO_TEXTURE, Writer,
    camera, clear,
};
use unbound_render::protocol::{PropName, owned::PropertyValue};
use unbound_render::resources::{block_format, can_upload_blocks};
use unbound_world::culling::{self, NativePlane, SrpCullParams};
use unbound_world::draw_table::{
    self, DRAW_SLOT_NATIVE, ENTRY_FLAG_AUTO_INSTANCING, ENTRY_FLAG_HAS_MODEL, NativeDrawEntry,
    NativeSlotLighting, NativeVisibleEmitParams, PER_OBJECT_LIGHT_PROBE, SLOT_LIGHT_HAS_SH,
    SORT_CRITERIA_OPTIMIZE_STATE_CHANGES, SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
    SORT_CRITERIA_RENDER_QUEUE, SORT_CRITERIA_SORTING_LAYER,
};
use unbound_world::hierarchy::{self, TransformHierarchyHeader};
use unbound_world::math;
use unbound_world::render_world::{
    NativeLodParams, RENDERER_FLAG_ACTIVE, RENDERER_FLAG_TRUSTS_BOUNDS,
    RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS, RenderWorld, SHADOW_CASTING_ON,
};

struct CountingAllocator;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct AllocStats {
    alloc_count: usize,
    alloc_bytes: usize,
    live_bytes: usize,
    peak_live_bytes: usize,
}

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    static ALLOC_BYTES: Cell<usize> = const { Cell::new(0) };
    static LIVE_BYTES: Cell<usize> = const { Cell::new(0) };
    static PEAK_LIVE_BYTES: Cell<usize> = const { Cell::new(0) };
}

#[inline]
fn record_alloc(size: usize) {
    let _ = TRACKING.try_with(|active| {
        if active.get() {
            let _ = ALLOC_COUNT.try_with(|c| c.set(c.get().saturating_add(1)));
            let _ = ALLOC_BYTES.try_with(|b| b.set(b.get().saturating_add(size)));
            let _ = LIVE_BYTES.try_with(|live| {
                let next = live.get().saturating_add(size);
                live.set(next);
                let _ = PEAK_LIVE_BYTES.try_with(|peak| {
                    if next > peak.get() {
                        peak.set(next);
                    }
                });
            });
        }
    });
}

#[inline]
fn record_dealloc(size: usize) {
    let _ = TRACKING.try_with(|active| {
        if active.get() {
            let _ = LIVE_BYTES.try_with(|live| live.set(live.get().saturating_sub(size)));
        }
    });
}

#[inline]
fn record_realloc(old_size: usize, new_size: usize) {
    let _ = TRACKING.try_with(|active| {
        if active.get() {
            let _ = ALLOC_COUNT.try_with(|c| c.set(c.get().saturating_add(1)));
            let _ = ALLOC_BYTES.try_with(|b| b.set(b.get().saturating_add(new_size)));
            let _ = LIVE_BYTES.try_with(|live| {
                let next = live.get().saturating_sub(old_size).saturating_add(new_size);
                live.set(next);
                let _ = PEAK_LIVE_BYTES.try_with(|peak| {
                    if next > peak.get() {
                        peak.set(next);
                    }
                });
            });
        }
    });
}

unsafe impl GlobalAlloc for CountingAllocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_alloc(layout.size());
        unsafe { System.alloc(layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record_alloc(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record_realloc(layout.size(), new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        record_dealloc(layout.size());
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn measure_allocs<R>(f: impl FnOnce() -> R) -> (R, AllocStats) {
    let prev = TRACKING.with(|t| t.replace(true));
    let prev_count = ALLOC_COUNT.with(|c| c.replace(0));
    let prev_bytes = ALLOC_BYTES.with(|b| b.replace(0));
    let prev_live = LIVE_BYTES.with(|l| l.replace(0));
    let prev_peak = PEAK_LIVE_BYTES.with(|p| p.replace(0));

    struct ResetGuard {
        prev: bool,
        prev_count: usize,
        prev_bytes: usize,
        prev_live: usize,
        prev_peak: usize,
        committed: bool,
    }
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            if !self.committed {
                TRACKING.with(|t| t.set(self.prev));
                ALLOC_COUNT.with(|c| c.set(self.prev_count));
                ALLOC_BYTES.with(|b| b.set(self.prev_bytes));
                LIVE_BYTES.with(|l| l.set(self.prev_live));
                PEAK_LIVE_BYTES.with(|p| p.set(self.prev_peak));
            }
        }
    }

    let mut guard = ResetGuard {
        prev,
        prev_count,
        prev_bytes,
        prev_live,
        prev_peak,
        committed: false,
    };

    let result = f();
    let stats = AllocStats {
        alloc_count: ALLOC_COUNT.with(|c| c.get()),
        alloc_bytes: ALLOC_BYTES.with(|b| b.get()),
        live_bytes: LIVE_BYTES.with(|l| l.get()),
        peak_live_bytes: PEAK_LIVE_BYTES.with(|p| p.get()),
    };
    guard.committed = true;
    TRACKING.with(|t| t.set(prev));
    ALLOC_COUNT.with(|c| c.set(prev_count.saturating_add(stats.alloc_count)));
    ALLOC_BYTES.with(|b| b.set(prev_bytes.saturating_add(stats.alloc_bytes)));
    LIVE_BYTES.with(|l| l.set(prev_live.saturating_add(stats.live_bytes)));
    PEAK_LIVE_BYTES.with(|p| p.set(prev_peak.max(prev_live.saturating_add(stats.peak_live_bytes))));
    (result, stats)
}

/// Deterministic LCG so synthetic fixtures never depend on system randomness.
struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 32) as u32 as f32) * (1.0 / (u32::MAX as f32))
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

fn identity_mat() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ]
}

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

fn build_draw_stream(draw_count: usize) -> Vec<u8> {
    let mut batch = CommandBatch::new();
    batch.push(Command::BeginFrame {
        screen_width: 1920,
        screen_height: 1080,
        color_space: 1,
        fixed_game_view: false,
    });
    batch.push(Command::SetTarget {
        color: 0,
        depth: NO_TEXTURE,
        mip: 0,
        slice: 0,
        extra: ArenaRange::EMPTY,
    });
    batch.push(Command::Viewport([0.0, 0.0, 1920.0, 1080.0]));
    batch.push(Command::Clear {
        flags: clear::COLOR | clear::DEPTH,
        color: [0.1, 0.12, 0.15, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    batch.push(Command::Camera {
        view: identity_mat(),
        projection: identity_mat(),
        flags: camera::BEGIN | camera::PROPERTIES,
        clip_planes: Some([0.1, 1000.0]),
    });
    batch.push(Command::SrpBatching(true));

    let base_color = PropName::intern("_BaseColor");
    let metallic = PropName::intern("_Metallic");
    let smoothness = PropName::intern("_Smoothness");

    for i in 0..draw_count {
        let mut model = identity_mat();
        model[12] = (i % 64) as f32 * 1.5;
        model[13] = ((i / 64) % 16) as f32 * 1.25;
        model[14] = (i / 1024) as f32 * 2.0;

        let props = if i % 4 == 0 {
            batch.push_properties([
                (
                    base_color,
                    PropertyValue::Vector([0.8, 0.4 + (i % 10) as f32 * 0.05, 0.2, 1.0]),
                ),
                (metallic, PropertyValue::Float(0.25)),
                (smoothness, PropertyValue::Float(0.65)),
            ])
        } else {
            ArenaRange::EMPTY
        };

        batch.push(Command::Draw(Draw {
            mesh: (i % 64) as u64 + 1,
            submesh: 0,
            material: (i % 32) as u64 + 1,
            pass: FORWARD_PASSES,
            model,
            color: [1.0, 1.0, 1.0, 1.0],
            tint: DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: props,
        }));
    }
    batch.push(Command::EndFrame);

    let mut writer = Writer::default();
    writer.write_batch(&batch);
    writer.bytes
}

#[test]
fn gate_draw_stream_parse_steady_state_zero_alloc_and_linear_scaling() {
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

fn setup_draw_table_world(count: usize) -> (RenderWorld, Vec<u32>, NativeVisibleEmitParams) {
    let mut rng = Rng(0xD8A0_7AB1_E123_4567);
    let mut rw = RenderWorld::default();
    let mut visible_slots = Vec::with_capacity(count);
    rw.draw_string_ids.sh = [10, 11, 12, 13, 14, 15, 16];

    for i in 0..count {
        let x = rng.range(-50.0, 50.0);
        let y = rng.range(-10.0, 20.0);
        let z = rng.range(1.0, 120.0);
        let slot = rw.renderers.add(
            RENDERER_FLAG_ACTIVE | RENDERER_FLAG_TRUSTS_BOUNDS,
            0,
            SHADOW_CASTING_ON,
            1,
            0,
            -1,
            0,
            0,
            ptr::null_mut(),
            0,
            [0.0; 3],
            [1.0; 3],
            [x, y, z],
            [1.0; 3],
        );
        visible_slots.push(slot);

        let mut model = identity_mat();
        model[12] = x;
        model[13] = y;
        model[14] = z;

        let mat_group = (i % 40) as u64 + 1;
        let mesh_id = (i % 80) as u64 + 1;
        let inst_eligible = if i % 2 == 0 {
            ENTRY_FLAG_AUTO_INSTANCING
        } else {
            0
        };
        let entry = NativeDrawEntry {
            mesh_handle: mesh_id,
            material_handle: mat_group,
            variant_key: (i % 8) as u64 + 1,
            high_key: 0x8000_0000_8000_0000,
            state_mat: mat_group ^ 0x8000_0000,
            triangles: 120,
            vertices: 96,
            queue_key: 2000u32 ^ 0x8000_0000,
            shader_id_key: ((i % 4) as u32 + 1) ^ 0x8000_0000,
            submesh_or_index_start: 0,
            submesh: 0,
            sb_index_start: 0,
            sb_index_count: 0,
            static_batch_root_id: -1,
            rendering_layer_mask: 1,
            queue: 2000,
            pass_count: 1,
            flags: ENTRY_FLAG_HAS_MODEL | inst_eligible,
            material_slot: mat_group as u32,
            renderer_slot: slot,
            model,
            sorting_layer: 0,
            sorting_order: 0,
            renderer_priority: 0,
            tagged_block_idx: u32::MAX,
            ..Default::default()
        };
        let mut light = NativeSlotLighting::default();
        light.flags = SLOT_LIGHT_HAS_SH;
        light.sh[0] = [0.2, 0.25, 0.3, 1.0];

        let mut seq = (i + 1) as i64;
        rw.draw_table_mut(0).set_slot(
            slot,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[entry],
            Some(&light),
            false,
            0,
            5000,
            true,
            0x8000_0000,
            0.0,
            0,
            0,
            &mut seq,
        );
    }

    let params = NativeVisibleEmitParams {
        sequence_start: 1,
        stamp: 1,
        layer_mask: u32::MAX,
        rendering_layer_mask: u32::MAX,
        range_low: 0,
        range_high: 5000,
        sorting_criteria: SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK
            | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
        per_object_data: PER_OBJECT_LIGHT_PROBE,
        global_keyword_bits: 0,
        default_rendering_layer_mask: 1,
        rendering_layer_str_id: 1,
        cam_pos: [0.0, 5.0, -10.0],
        cam_axis: [0.0, 0.0, 1.0],
        sorting_layer_min: i16::MIN,
        sorting_layer_max: i16::MAX,
        all_sorting_layers: 1,
        exclude_motion_object: 0,
        use_queue: 1,
        use_front_to_back: 1,
        optimize_state: 1,
        allow_auto_instancing: 1,
        srp_batcher_set_pass: 1,
        can_direct_emit: 1,
        distance_axis_mode: 0,
        transform_measured: 1,
        bounds_measured: 1,
        pass_mode: 0,
        direct_submit: 0,
        strip_slot_bits: 0,
        has_scissor: 0,
        _pad0: [0; 5],
        scissor: [0.0; 4],
    };

    (rw, visible_slots, params)
}

#[test]
fn gate_draw_table_sort_and_emit_zero_alloc_and_linear_scaling() {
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

fn make_synthetic_uyb3(doc_id: usize, payload_len: usize) -> Vec<u8> {
    let mut buf = Vec::with_capacity(payload_len.max(16));
    buf.extend_from_slice(udoc::UDOC_RAW_MAGIC_V3);
    buf.extend_from_slice(&(doc_id as u32).to_le_bytes());
    let pattern = b"Transform:localPosition:localRotation:localScale:MeshRenderer:Material:";
    while buf.len() < payload_len {
        let remaining = payload_len - buf.len();
        let chunk = remaining.min(pattern.len());
        buf.extend_from_slice(&pattern[..chunk]);
    }
    buf
}

#[test]
fn gate_udoc_and_udocpack_hot_path_alloc_and_memory_bounds() {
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

fn make_box_planes(cx: f32, cy: f32, cz: f32, hx: f32, hy: f32, hz: f32) -> [NativePlane; 10] {
    let mut p = [NativePlane::default(); 10];
    p[0] = NativePlane {
        nx: 1.0,
        ny: 0.0,
        nz: 0.0,
        distance: -(cx - hx),
    };
    p[1] = NativePlane {
        nx: -1.0,
        ny: 0.0,
        nz: 0.0,
        distance: cx + hx,
    };
    p[2] = NativePlane {
        nx: 0.0,
        ny: 1.0,
        nz: 0.0,
        distance: -(cy - hy),
    };
    p[3] = NativePlane {
        nx: 0.0,
        ny: -1.0,
        nz: 0.0,
        distance: cy + hy,
    };
    p[4] = NativePlane {
        nx: 0.0,
        ny: 0.0,
        nz: 1.0,
        distance: -(cz - hz),
    };
    p[5] = NativePlane {
        nx: 0.0,
        ny: 0.0,
        nz: -1.0,
        distance: cz + hz,
    };
    p
}

fn build_hierarchies(total_nodes: usize) -> Vec<*mut TransformHierarchyHeader> {
    let mut rng = Rng(0x78A1_5F08_0000_0001 ^ total_nodes as u64);
    let per_tree = 100usize;
    let tree_count = total_nodes / per_tree;
    assert_eq!(tree_count * per_tree, total_nodes);

    (0..tree_count)
        .map(|g| {
            let h = hierarchy::create_root(false, 1000 + g as i32, (per_tree + 4) as u32);
            unsafe {
                *(*h).local_pos = [rng.range(-50.0, 50.0), 0.0, rng.range(-50.0, 50.0)];
                for c in 1..per_tree {
                    let parent = if c < 20 { 0 } else { (c % 19) as i32 };
                    hierarchy::append_node(
                        &mut *h,
                        parent,
                        [
                            rng.range(-40.0, 40.0),
                            rng.range(-10.0, 20.0),
                            rng.range(-40.0, 40.0),
                        ],
                        math::QUAT_IDENTITY,
                        [1.0, 1.0, 1.0],
                        0,
                        0,
                        0,
                        10_000 + (g * per_tree + c) as i32,
                    );
                }
                hierarchy::propagate_hierarchy(&mut *h, true);
            }
            h
        })
        .collect()
}

fn populate_cull_world(headers: &[*mut TransformHierarchyHeader], count: usize) -> RenderWorld {
    let mut rng = Rng(0xC011_1E57_1234_5678 ^ count as u64);
    let mut rw = RenderWorld::default();
    for i in 0..count {
        let h = headers[i / 100];
        let slot = (i % 100) as u32;
        let wp = unsafe { *(*h).world_pos.add(slot as usize) };
        let ext = [
            rng.range(0.5, 3.0),
            rng.range(0.5, 3.0),
            rng.range(0.5, 3.0),
        ];
        rw.renderers.add(
            RENDERER_FLAG_ACTIVE | RENDERER_FLAG_TRUSTS_BOUNDS | RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS,
            (i % 8) as u8,
            SHADOW_CASTING_ON,
            1,
            0,
            -1,
            0,
            0,
            h,
            slot,
            [0.0, 0.0, 0.0],
            ext,
            wp,
            ext,
        );
    }
    rw
}

#[test]
fn gate_transform_hierarchy_and_culling_zero_alloc_and_linear_scaling() {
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

    for h in headers_1k.into_iter().chain(headers_4k) {
        unsafe { hierarchy::destroy_header(h) };
    }
}
