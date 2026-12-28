//! Shared deterministic counting allocator and synthetic fixtures for Tier 1 (`perf_gates`) and
//! Tier 2 (`perf_bench`) performance suites.
//!
//! Included via `#[path = ...]` so each dedicated binary installs its own `#[global_allocator]`
//! without affecting normal engine builds or unit tests.

#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr;

use unbound_bundle::udoc;
use unbound_render::commands::{
    ArenaRange, Command, CommandBatch, Draw, DrawTint, FORWARD_PASSES, NO_TEXTURE, Writer, camera,
    clear,
};
use unbound_render::protocol::{PropName, owned::PropertyValue};
use unbound_world::culling::NativePlane;
use unbound_world::draw_table::{
    DRAW_SLOT_NATIVE, ENTRY_FLAG_AUTO_INSTANCING, ENTRY_FLAG_HAS_MODEL, NativeDrawEntry,
    NativeSlotLighting, NativeVisibleEmitParams, PER_OBJECT_LIGHT_PROBE, SLOT_LIGHT_HAS_SH,
    SORT_CRITERIA_OPTIMIZE_STATE_CHANGES, SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK,
    SORT_CRITERIA_RENDER_QUEUE, SORT_CRITERIA_SORTING_LAYER,
};
use unbound_world::hierarchy::{self, TransformHierarchyHeader};
use unbound_world::math;
use unbound_world::render_world::{
    RENDERER_FLAG_ACTIVE, RENDERER_FLAG_TRUSTS_BOUNDS, RENDERER_FLAG_TRUSTS_SHADOW_BOUNDS,
    RenderWorld, SHADOW_CASTING_ON,
};

pub struct CountingAllocator;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocStats {
    pub alloc_count: usize,
    pub alloc_bytes: usize,
    pub live_bytes: usize,
    pub peak_live_bytes: usize,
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

pub fn measure_allocs<R>(f: impl FnOnce() -> R) -> (R, AllocStats) {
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
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 32) as u32 as f32) * (1.0 / (u32::MAX as f32))
    }

    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

pub fn identity_mat() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ]
}

pub fn build_draw_stream(draw_count: usize) -> Vec<u8> {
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

pub fn setup_draw_table_world(count: usize) -> (RenderWorld, Vec<u32>, NativeVisibleEmitParams) {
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

pub fn make_synthetic_uyb3(doc_id: usize, payload_len: usize) -> Vec<u8> {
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

pub fn make_box_planes(cx: f32, cy: f32, cz: f32, hx: f32, hy: f32, hz: f32) -> [NativePlane; 10] {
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

pub fn build_hierarchies(total_nodes: usize) -> Vec<*mut TransformHierarchyHeader> {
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

pub fn populate_cull_world(headers: &[*mut TransformHierarchyHeader], count: usize) -> RenderWorld {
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

pub fn destroy_hierarchies(headers: impl IntoIterator<Item = *mut TransformHierarchyHeader>) {
    for h in headers {
        unsafe { hierarchy::destroy_header(h) };
    }
}
