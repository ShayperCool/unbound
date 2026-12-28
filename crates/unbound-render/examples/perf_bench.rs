//! Tier 2 release-mode timing, allocation, and memory benchmark binary.
//!
//! Emits a single structured JSON object to stdout for consumption by `tools/perf/run_perf_suite.py`.
//!
//! Run with:
//! `cargo run --release --locked -p unbound-render --example perf_bench`

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::path::PathBuf;
use std::ptr;
use std::time::Instant;

use serde::Serialize;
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
use unbound_render::shaderlab::ShaderLab;
use unbound_shaders::{Program, Settings, ShaderCompiler};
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

#[derive(Clone, Copy, Debug, Default)]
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

    let result = f();
    let stats = AllocStats {
        alloc_count: ALLOC_COUNT.with(|c| c.get()),
        alloc_bytes: ALLOC_BYTES.with(|b| b.get()),
        live_bytes: LIVE_BYTES.with(|l| l.get()),
        peak_live_bytes: PEAK_LIVE_BYTES.with(|p| p.get()),
    };

    TRACKING.with(|t| t.set(prev));
    ALLOC_COUNT.with(|c| c.set(prev_count.saturating_add(stats.alloc_count)));
    ALLOC_BYTES.with(|b| b.set(prev_bytes.saturating_add(stats.alloc_bytes)));
    LIVE_BYTES.with(|l| l.set(prev_live.saturating_add(stats.live_bytes)));
    PEAK_LIVE_BYTES.with(|p| p.set(prev_peak.max(prev_live.saturating_add(stats.peak_live_bytes))));
    (result, stats)
}

#[derive(Serialize)]
struct TimingMetric {
    p50: f64,
    p95: f64,
    alloc_count: usize,
    alloc_bytes: usize,
}

#[derive(Serialize)]
struct TextureMetric {
    p50: f64,
    p95: f64,
    alloc_count: usize,
    alloc_bytes: usize,
    compressed_bytes: usize,
    vram_bytes_1024: usize,
    rgba8_vram_bytes_1024: usize,
    native_block_upload: bool,
}

#[derive(Serialize)]
struct UdocPackMetric {
    p50: f64,
    p95: f64,
    alloc_count: usize,
    alloc_bytes: usize,
    compressed_bytes: u64,
    uncompressed_bytes: u64,
    peak_live_bytes: usize,
}

#[derive(Serialize)]
struct ShaderMetric {
    p50: f64,
    p95: f64,
    alloc_count: usize,
    alloc_bytes: usize,
    wgsl_bytes: usize,
}

#[derive(Serialize)]
struct BenchOutput {
    schema_version: u32,
    draw_batch_parse_1k_us: TimingMetric,
    draw_batch_parse_5k_us: TimingMetric,
    draw_prep_and_sort_1k_us: TimingMetric,
    draw_prep_and_sort_5k_us: TimingMetric,
    transform_hierarchy_1k_us: TimingMetric,
    transform_hierarchy_4k_us: TimingMetric,
    culling_frustum_4k_us: TimingMetric,
    utex_astc6x6_encode_256_ms: TextureMetric,
    utex_etc2_encode_256_ms: TextureMetric,
    udoc_pack_and_read_1k_ms: UdocPackMetric,
    shader_parse_and_lower_ms: ShaderMetric,
    peak_rss_mb: f64,
}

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

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn percentiles(mut samples: Vec<f64>) -> (f64, f64) {
    assert!(!samples.is_empty());
    samples.sort_by(|a, b| a.total_cmp(b));
    let n = samples.len();
    let p50 = if n % 2 == 1 {
        samples[n / 2]
    } else {
        0.5 * (samples[n / 2 - 1] + samples[n / 2])
    };
    let idx95 = (((n as f64) * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(n - 1);
    let p95 = samples[idx95];
    (round3(p50), round3(p95))
}

fn sample_us(samples: usize, mut f: impl FnMut()) -> (f64, f64) {
    let mut vals = Vec::with_capacity(samples);
    for _ in 0..samples {
        let t0 = Instant::now();
        f();
        vals.push(t0.elapsed().as_secs_f64() * 1e6);
    }
    percentiles(vals)
}

fn sample_ms(samples: usize, mut f: impl FnMut()) -> (f64, f64) {
    let mut vals = Vec::with_capacity(samples);
    for _ in 0..samples {
        let t0 = Instant::now();
        f();
        vals.push(t0.elapsed().as_secs_f64() * 1e3);
    }
    percentiles(vals)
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

fn bench_draw_batch_parse(stream: &[u8], samples: usize) -> TimingMetric {
    for _ in 0..5 {
        let b = commands::parse(stream).expect("parse warmup");
        black_box(b.commands().len());
    }
    let (_, alloc) = measure_allocs(|| {
        let b = commands::parse(stream).expect("parse alloc check");
        black_box(b.commands().len());
    });
    let (p50, p95) = sample_us(samples, || {
        let b = commands::parse(black_box(stream)).expect("parse sample");
        black_box(b.commands().len());
    });
    TimingMetric {
        p50,
        p95,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
    }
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

fn bench_draw_prep_and_sort(count: usize, samples: usize) -> TimingMetric {
    let (mut rw, slots, params) = setup_draw_table_world(count);
    for _ in 0..5 {
        black_box(unsafe { draw_table::collect_and_emit_visible(&mut rw, 0, &slots, &params) });
    }
    let (_, alloc) = measure_allocs(|| {
        black_box(unsafe { draw_table::collect_and_emit_visible(&mut rw, 0, &slots, &params) });
    });
    let (p50, p95) = sample_us(samples, || {
        black_box(unsafe { draw_table::collect_and_emit_visible(&mut rw, 0, &slots, &params) });
    });
    TimingMetric {
        p50,
        p95,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
    }
}

fn build_hierarchies(total_nodes: usize) -> Vec<*mut TransformHierarchyHeader> {
    let mut rng = Rng(0x78A1_5F08_0000_0001 ^ total_nodes as u64);
    let per_tree = 100usize;
    let tree_count = total_nodes / per_tree;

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

fn bench_transform_hierarchy(
    headers: &[*mut TransformHierarchyHeader],
    samples: usize,
) -> TimingMetric {
    let mut sign = 1.0f32;
    let mut step = || unsafe {
        sign = -sign;
        let delta = 0.01 * sign;
        for &h in headers {
            (*(*h).local_pos)[0] += delta;
            hierarchy::mark_subtree_dirty(&mut *h, 0, true);
            hierarchy::propagate_hierarchy(&mut *h, true);
        }
    };
    for _ in 0..5 {
        step();
    }
    let (_, alloc) = measure_allocs(&mut step);
    let (p50, p95) = sample_us(samples, &mut step);
    TimingMetric {
        p50,
        p95,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
    }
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

fn bench_culling_frustum_4k(
    headers_4k: &[*mut TransformHierarchyHeader],
    samples: usize,
) -> TimingMetric {
    let mut rng = Rng(0xC011_1E57_1234_5678);
    let count = 4_000usize;
    let mut rw = RenderWorld::default();
    for i in 0..count {
        let h = headers_4k[i / 100];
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
            [0.0; 3],
            ext,
            wp,
            ext,
        );
    }

    let base_params = SrpCullParams {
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
    let mut vis = vec![0u32; count];
    let mut new = vec![0u32; count];
    let mut gpu = vec![0u32; count];
    let mut probe = vec![0u32; count];

    for f in 1..=5 {
        let mut p = base_params;
        p.frame_count = f;
        culling::cull_camera_srp(&mut rw, &p, &mut vis, &mut new, &mut gpu, &mut probe);
    }

    let (_, alloc) = measure_allocs(|| {
        let mut p = base_params;
        p.frame_count = 10;
        black_box(culling::cull_camera_srp(
            &mut rw, &p, &mut vis, &mut new, &mut gpu, &mut probe,
        ));
    });

    let mut frame = 20;
    let (p50, p95) = sample_us(samples, || {
        frame += 1;
        let mut p = base_params;
        p.frame_count = frame;
        black_box(culling::cull_camera_srp(
            &mut rw, &p, &mut vis, &mut new, &mut gpu, &mut probe,
        ));
    });
    TimingMetric {
        p50,
        p95,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
    }
}

fn bench_utex_encode(
    block_fmt: BlockFormat,
    utex_fmt: UtexFormat,
    feature: wgpu::Features,
    samples: usize,
) -> TextureMetric {
    let w = 256u32;
    let h = 256u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            rgba[idx] = ((x.wrapping_mul(3) ^ y) & 0xff) as u8;
            rgba[idx + 1] = ((y.wrapping_mul(5) + x) & 0xff) as u8;
            rgba[idx + 2] = ((x.wrapping_add(y).wrapping_mul(7)) & 0xff) as u8;
            rgba[idx + 3] = 255;
        }
    }

    // Warmup
    let warmup_blocks = compress_level(block_fmt, &rgba, w, h);
    let _ = utex::encode(utex_fmt, true, w, h, &warmup_blocks).expect("utex encode warmup");

    let (compressed_bytes, alloc) = measure_allocs(|| {
        let blocks = compress_level(block_fmt, &rgba, w, h);
        let container = utex::encode(utex_fmt, true, w, h, &blocks).expect("utex encode");
        let len = container.len();
        black_box(container);
        len
    });

    let (p50, p95) = sample_ms(samples, || {
        let blocks = compress_level(block_fmt, black_box(&rgba), w, h);
        let container = utex::encode(utex_fmt, true, w, h, &blocks).expect("utex encode");
        black_box(container.len());
    });

    let gpu_code = utex_fmt.to_gpu_packet_format(true);
    let wgpu_fmt = block_format(gpu_code).expect("wgpu block format");
    let (bw, bh) = wgpu_fmt.block_dimensions();
    let bpb = wgpu_fmt.block_copy_size(None).expect("block copy size") as usize;
    let vram_bytes_1024 = (1024u32.div_ceil(bw) as usize) * (1024u32.div_ceil(bh) as usize) * bpb;
    let rgba8_vram_bytes_1024 = 1024usize * 1024usize * 4;
    let native_block_upload = can_upload_blocks(gpu_code, 1024, 1024, feature);

    TextureMetric {
        p50,
        p95,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
        compressed_bytes,
        vram_bytes_1024,
        rgba8_vram_bytes_1024,
        native_block_upload,
    }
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

fn bench_udoc_pack_and_read_1k(samples: usize) -> UdocPackMetric {
    let entry_count = 1_000usize;
    let entry_len = 1_536usize;
    let entries: Vec<(String, Vec<u8>)> = (0..entry_count)
        .map(|i| {
            (
                format!("assets/prefabs/group_{:02}/item_{i:04}.prefab.udoc", i % 16),
                make_synthetic_uyb3(i, entry_len),
            )
        })
        .collect();

    let run_once = || {
        let mut cfg = UdocPackConfig::default();
        cfg.asset_codec = ChunkCodec::Lz4;
        cfg.scene_codec = ChunkCodec::Lz4;
        cfg.asset_chunk_target_bytes = 64 * 1024;
        let mut builder = UdocPackBuilder::new(cfg);
        for (path, payload) in &entries {
            builder.add_entry(path, payload.clone()).unwrap();
        }
        let (archive, stats) = builder.finish_bytes().unwrap();
        let reader = UdocPackReader::from_bytes(archive).unwrap();
        reader.set_cache_limits(4, 256 * 1024);
        let mut checksum = 0usize;
        for (path, _) in entries.iter().step_by(5) {
            let doc = reader.read_entry(path).unwrap().unwrap();
            checksum = checksum.wrapping_add(doc.len());
        }
        black_box(checksum);
        stats
    };

    // Warmup
    let _ = run_once();

    let (stats, alloc) = measure_allocs(run_once);
    let (p50, p95) = sample_ms(samples, || {
        black_box(run_once().total_archive_bytes);
    });

    UdocPackMetric {
        p50,
        p95,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
        compressed_bytes: stats.total_archive_bytes,
        uncompressed_bytes: stats.total_uncompressed_bytes,
        peak_live_bytes: alloc.peak_live_bytes,
    }
}

const REPRESENTATIVE_SHADER: &str = r#"
Shader "Unbound/Bench/ForwardLit"
{
    Properties
    {
        _BaseColor ("Base Color", Color) = (1, 1, 1, 1)
        _BaseMap ("Albedo", 2D) = "white" {}
        _Metallic ("Metallic", Range(0, 1)) = 0.2
        _Smoothness ("Smoothness", Range(0, 1)) = 0.65
    }
    SubShader
    {
        Tags { "RenderType"="Opaque" "Queue"="Geometry" }
        Pass
        {
            Name "ForwardLit"
            Tags { "LightMode"="UniversalForward" }
            Cull Back
            ZWrite On
            ZTest LEqual
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ _FOG_LINEAR

            cbuffer UnityPerMaterial
            {
                float4 _BaseColor;
                float _Metallic;
                float _Smoothness;
            };

            cbuffer UnityPerDraw
            {
                float4x4 unity_ObjectToWorld;
                float4x4 unity_MatrixVP;
                float4 _WorldSpaceCameraPos;
                float4 _MainLightPosition;
                float4 _MainLightColor;
            };

            Texture2D _BaseMap;
            SamplerState sampler_BaseMap;

            struct Attributes
            {
                float4 positionOS : POSITION;
                float3 normalOS   : NORMAL;
                float2 uv         : TEXCOORD0;
            };

            struct Varyings
            {
                float4 positionCS : SV_POSITION;
                float3 worldPos   : TEXCOORD0;
                float3 normalWS   : TEXCOORD1;
                float2 uv         : TEXCOORD2;
            };

            Varyings vert(Attributes IN)
            {
                Varyings OUT;
                float4 wp = mul(unity_ObjectToWorld, float4(IN.positionOS.xyz, 1.0));
                OUT.worldPos = wp.xyz;
                OUT.positionCS = mul(unity_MatrixVP, wp);
                OUT.normalWS = normalize(mul((float3x3)unity_ObjectToWorld, IN.normalOS));
                OUT.uv = IN.uv;
                return OUT;
            }

            float4 frag(Varyings IN) : SV_Target
            {
                float4 tex = _BaseMap.Sample(sampler_BaseMap, IN.uv) * _BaseColor;
                float3 N = normalize(IN.normalWS);
                float3 L = normalize(_MainLightPosition.xyz);
                float3 V = normalize(_WorldSpaceCameraPos.xyz - IN.worldPos);
                float3 H = normalize(L + V);
                float ndotl = saturate(dot(N, L));
                float ndoth = saturate(dot(N, H));
                float specPow = exp2(10.0 * _Smoothness + 1.0);
                float spec = pow(ndoth, specPow) * lerp(0.04, 1.0, _Metallic);
                float3 lit = tex.rgb * (_MainLightColor.rgb * ndotl + float3(0.18, 0.2, 0.24)) + spec * _MainLightColor.rgb;
                return float4(lit, tex.a);
            }
            ENDHLSL
        }
    }
}
"#;

fn bench_shader_parse_and_lower(samples: usize) -> ShaderMetric {
    let mut compiler = ShaderCompiler::new(Settings::default()).expect("start shader compiler");

    let mut run_once = || {
        compiler.clear_caches();
        let parsed = ShaderLab::parse(REPRESENTATIVE_SHADER).expect("parse ShaderLab");
        let pass = &parsed.subshaders[0].passes[0];
        let src = pass
            .program
            .as_ref()
            .expect("expected HLSL code pass")
            .code
            .clone();
        let prog = Program {
            file: PathBuf::from("ForwardLit.shader"),
            source: src,
            cg: false,
            light_mode: Some("UniversalForward".to_string()),
        };
        let compiled = compiler
            .compile(&prog, &[], true)
            .expect("compile representative shader to WGSL");
        compiled.vertex.len() + compiled.fragment.len()
    };

    // Warmup
    let _ = run_once();

    let (wgsl_bytes, alloc) = measure_allocs(&mut run_once);
    let (p50, p95) = sample_ms(samples, || {
        black_box(run_once());
    });

    ShaderMetric {
        p50,
        p95,
        alloc_count: alloc.alloc_count,
        alloc_bytes: alloc.alloc_bytes,
        wgsl_bytes,
    }
}

fn peak_rss_mb() -> f64 {
    #[cfg(unix)]
    {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        if rc != 0 {
            return 0.0;
        }
        #[cfg(target_os = "macos")]
        let mb = (usage.ru_maxrss as f64) / (1024.0 * 1024.0);
        #[cfg(not(target_os = "macos"))]
        let mb = (usage.ru_maxrss as f64) / 1024.0;
        round3(mb)
    }
    #[cfg(not(unix))]
    {
        0.0
    }
}

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    let fast_samples = if quick { 11 } else { 25 };
    let heavy_samples = if quick { 3 } else { 7 };

    let stream_1k = build_draw_stream(1_000);
    let stream_5k = build_draw_stream(5_000);
    let draw_batch_parse_1k_us = bench_draw_batch_parse(&stream_1k, fast_samples);
    let draw_batch_parse_5k_us = bench_draw_batch_parse(&stream_5k, fast_samples);

    let draw_prep_and_sort_1k_us = bench_draw_prep_and_sort(1_000, fast_samples);
    let draw_prep_and_sort_5k_us = bench_draw_prep_and_sort(5_000, fast_samples);

    let headers_1k = build_hierarchies(1_000);
    let headers_4k = build_hierarchies(4_000);
    let transform_hierarchy_1k_us = bench_transform_hierarchy(&headers_1k, fast_samples);
    let transform_hierarchy_4k_us = bench_transform_hierarchy(&headers_4k, fast_samples);
    let culling_frustum_4k_us = bench_culling_frustum_4k(&headers_4k, fast_samples);

    for h in headers_1k.into_iter().chain(headers_4k) {
        unsafe { hierarchy::destroy_header(h) };
    }

    let utex_astc6x6_encode_256_ms = bench_utex_encode(
        BlockFormat::Astc6x6,
        UtexFormat::Astc6x6,
        wgpu::Features::TEXTURE_COMPRESSION_ASTC,
        heavy_samples,
    );
    let utex_etc2_encode_256_ms = bench_utex_encode(
        BlockFormat::Etc2Rgba8,
        UtexFormat::Etc2Rgba8,
        wgpu::Features::TEXTURE_COMPRESSION_ETC2,
        heavy_samples,
    );

    let udoc_pack_and_read_1k_ms = bench_udoc_pack_and_read_1k(heavy_samples);
    let shader_parse_and_lower_ms = bench_shader_parse_and_lower(heavy_samples);

    let output = BenchOutput {
        schema_version: 1,
        draw_batch_parse_1k_us,
        draw_batch_parse_5k_us,
        draw_prep_and_sort_1k_us,
        draw_prep_and_sort_5k_us,
        transform_hierarchy_1k_us,
        transform_hierarchy_4k_us,
        culling_frustum_4k_us,
        utex_astc6x6_encode_256_ms,
        utex_etc2_encode_256_ms,
        udoc_pack_and_read_1k_ms,
        shader_parse_and_lower_ms,
        peak_rss_mb: peak_rss_mb(),
    };

    println!(
        "{}",
        serde_json::to_string_pretty(&output).expect("serialize benchmark JSON")
    );
}
