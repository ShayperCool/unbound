//! Native SoA 3D draw table (`DrawTable`) and direct binary `GfxStream` shadow/3D/Built-in RP
//! batch emitter with direct Rust-to-Rust submission.
//!
//! Mirrors eligible `MeshRenderer` / `SkinnedMeshRenderer` draw descriptors per `RendererTable`
//! slot inside `RenderWorld`, refreshes moving world matrices straight from
//! `TransformHierarchyHeader::local_to_world` with zero managed calls, evaluates `SortingGroup`
//! hierarchies, sorts draw keys under full Unity `SortingCriteria` (`BackToFront`,
//! `QuantizedFrontToBack`, `OptimizeStateChanges`, `SortingLayer`, `RenderQueue`,
//! `RendererPriority`, `CanvasOrder`, `TransparencySortMode`, and Built-in camera order), computes
//! `PerObjectData` (per-object light indices/data, lightmaps, light probes, reflection probes)
//! and Built-in `ForwardBase`/`ForwardAdd` lights natively, coalesces contiguous static-batched
//! submeshes (`DrawIndexRange`) and auto-GPU-instanced runs (`InstancedBatch`), and hands
//! pre-encoded `GfxStream` binary command bytes straight to `unbound-runtime` via a registered
//! direct stream sink (zero managed byte-array round-trip).

use crate::culling::{self, ShadowSplitCullParams};
use crate::hierarchy::{
    self, HIERARCHY_FLAG_HAS_RECT, HIERARCHY_FLAG_HAS_RENDER_LINK, HIERARCHY_FLAG_RELEASED,
    NODE_FLAG_ALIVE, NODE_FLAG_WORLD_DIRTY, TransformHierarchyHeader,
};
use crate::light_indexing::{
    self, LightCandidate, NativeObjectIndexRange, NativePreparedLight, cmp_f32_csharp,
};
use crate::render_world::{
    NativeSortLevel, RENDERER_FLAG_ALIVE, RENDERER_FLAG_BOUNDS_DIRTY, RENDERER_FLAG_LIGHTMAPPED,
    RENDERER_FLAG_MOTION_OBJECT, RenderWorld, RendererTable, SHADOW_CASTING_SHADOWS_ONLY,
};
use std::cmp::Ordering;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering as AtomicOrdering};

pub const MAX_DRAW_TABLES: usize = 12;

pub const DRAW_SLOT_UNCACHED: u8 = 0;
pub const DRAW_SLOT_SKIP: u8 = 1;
pub const DRAW_SLOT_NATIVE: u8 = 2;
pub const DRAW_SLOT_FALLBACK: u8 = 3;

pub const ENTRY_FLAG_HAS_MODEL: u32 = 1 << 0;
pub const ENTRY_FLAG_IS_STATIC_BATCHED: u32 = 1 << 1;
pub const ENTRY_FLAG_ROOTLESS_STATIC: u32 = 1 << 2;
pub const ENTRY_FLAG_AUTO_INSTANCING: u32 = 1 << 3;
pub const ENTRY_FLAG_RECEIVES_SHADOWS: u32 = 1 << 4;
pub const ENTRY_FLAG_IS_LIT: u32 = 1 << 5;

// Unity `SortingCriteria` bitflags + Built-in camera sort mode.
pub const SORT_CRITERIA_NONE: u32 = 0;
pub const SORT_CRITERIA_SORTING_LAYER: u32 = 1;
pub const SORT_CRITERIA_RENDER_QUEUE: u32 = 2;
pub const SORT_CRITERIA_BACK_TO_FRONT: u32 = 4;
pub const SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK: u32 = 8;
pub const SORT_CRITERIA_OPTIMIZE_STATE_CHANGES: u32 = 16;
pub const SORT_CRITERIA_CANVAS_ORDER: u32 = 32;
pub const SORT_CRITERIA_RENDERER_PRIORITY: u32 = 64;
pub const SORT_MODE_BUILTIN_CAMERA: u32 = 1 << 16;
/// Skips re-sorting `dt.sort_keys` when re-encoding after a mid-replay stream epoch change.
pub const SORT_FLAG_SKIP_SORT: u32 = 1 << 30;

// Pass emission modes.
pub const PASS_MODE_SRP_TAGGED: u8 = 0;
pub const PASS_MODE_BUILTIN_FORWARD: u8 = 1;
pub const PASS_MODE_EXPLICIT: u8 = 2;

// Unity `PerObjectData` bitflags.
pub const PER_OBJECT_LIGHT_PROBE: u32 = 1 << 0;
pub const PER_OBJECT_REFLECTION_PROBES: u32 = 1 << 1;
pub const PER_OBJECT_LIGHT_PROBE_PROXY_VOLUME: u32 = 1 << 2;
pub const PER_OBJECT_LIGHTMAPS: u32 = 1 << 3;
pub const PER_OBJECT_LIGHT_DATA: u32 = 1 << 4;
pub const PER_OBJECT_MOTION_VECTORS: u32 = 1 << 5;
pub const PER_OBJECT_LIGHT_INDICES: u32 = 1 << 6;
pub const PER_OBJECT_REFLECTION_PROBE_DATA: u32 = 1 << 7;
pub const PER_OBJECT_OCCLUSION_PROBE: u32 = 1 << 8;
pub const PER_OBJECT_SHADOW_MASK: u32 = 1 << 10;

// Per-slot lighting flags (`NativeSlotLighting::flags`).
pub const SLOT_LIGHT_HAS_LIGHTMAP: u32 = 1 << 0;
pub const SLOT_LIGHT_BAKED_STATIC_ST: u32 = 1 << 1;
pub const SLOT_LIGHT_DIRECTIONAL: u32 = 1 << 2;
pub const SLOT_LIGHT_HAS_SHADOWMASK: u32 = 1 << 3;
pub const SLOT_LIGHT_ZERO_SH: u32 = 1 << 4;
pub const SLOT_LIGHT_HAS_SH: u32 = 1 << 5;
pub const SLOT_LIGHT_HAS_OCCLUSION: u32 = 1 << 6;
pub const SLOT_LIGHT_HAS_REFLECTION: u32 = 1 << 7;
pub const SLOT_LIGHT_USES_PROBE_BLENDING: u32 = 1 << 8;

// Draw-scoped keyword bit indices (0..=8 matching `NativeDrawStringIds::kw_ids`).
pub const KW_BIT_DYNAMIC_LIGHTMAP_ON: u32 = 1 << 0;
pub const KW_BIT_LIGHTMAP_ON: u32 = 1 << 1;
pub const KW_BIT_DIR_LIGHTMAP_COMBINED: u32 = 1 << 2;
pub const KW_BIT_SHADOWS_SHADOWMASK: u32 = 1 << 3;
pub const KW_BIT_LIGHTMAP_SHADOW_MIXING: u32 = 1 << 4;
pub const KW_BIT_LOD_FADE_CROSSFADE: u32 = 1 << 5;
pub const KW_BIT_UI_CLIP_RECT: u32 = 1 << 6;
pub const KW_BIT_SHADOWS_SCREEN: u32 = 1 << 7;
pub const KW_BIT_VERTEXLIGHT_ON: u32 = 1 << 8;

const GFX_OP_KEYWORD: u8 = 8;
const GFX_OP_DRAW: u8 = 9;
const GFX_OP_INSTANCED_BATCH: u8 = 45;
const GFX_OP_DRAW_INDEX_RANGE: u8 = 46;
const GFX_PROP_VECTOR_KIND: u8 = 1;
const GFX_PROP_TEXTURE_KIND: u8 = 2;
const GFX_PROP_MATRIX_KIND: u8 = 4;
const GFX_PROP_ARRAY_KIND: u8 = 6;
const GFX_FORWARD_PASSES: i32 = -1;
const GFX_TAGGED_PASSES: i32 = -3;
const INSTANCED_BATCH_HAS_LIGHTMAP_ST: u8 = 1;
const MAX_GPU_INSTANCES_PER_BATCH: usize = 64;
const MAX_PER_OBJECT_LIGHTS: usize = 8;
const BUILTIN_SLOT_MASK: u32 = 0x7FFF_FFFF;
const LIGHT_TYPE_DIRECTIONAL: i32 = 1;
const RENDER_MODE_FORCE_PIXEL: i32 = 1;
const RENDER_MODE_FORCE_VERTEX: i32 = 2;
const FADE_GAP_LIMIT: f32 = 1000.0;
const FADE_GAP_EPSILON: f32 = 0.001;

const IDENTITY_MATRIX: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, // col 0
    0.0, 1.0, 0.0, 0.0, // col 1
    0.0, 0.0, 1.0, 0.0, // col 2
    0.0, 0.0, 0.0, 1.0, // col 3
];

const DEFAULT_TEX_ST: [f32; 4] = [1.0, 1.0, 0.0, 0.0];
const ZERO_VEC4: [f32; 4] = [0.0, 0.0, 0.0, 0.0];
const ZERO_SH_C: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

// ---------------------------------------------------------------------------
// Direct Rust-to-Rust stream submission sink (decoupled from `unbound-runtime`)
// ---------------------------------------------------------------------------

/// Direct Rust-to-Rust `GfxStream` command submission callback registered by `unbound-runtime`.
///
/// Receives pre-encoded `GfxStream` draw commands referencing only persistent `SESSION_STRINGS`
/// IDs (zero `DEFINE_STRING`, `RenderPipeline`, `Plugin`, or `EndFrame` opcodes).
/// Returns `1` if accepted, `0` otherwise.
pub type DirectStreamSink = extern "C" fn(bytes: *const u8, len: usize) -> u32;

static DIRECT_STREAM_SINK: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

/// Registers (or clears when `None`) the direct Rust-to-Rust `GfxStream` submission sink.
pub fn set_direct_stream_sink(sink: Option<DirectStreamSink>) {
    let ptr = match sink {
        Some(f) => f as *mut (),
        None => ptr::null_mut(),
    };
    DIRECT_STREAM_SINK.store(ptr, AtomicOrdering::Release);
}

/// Returns `true` when a direct Rust-to-Rust `GfxStream` submission sink is registered.
#[inline]
pub fn has_direct_stream_sink() -> bool {
    !DIRECT_STREAM_SINK.load(AtomicOrdering::Acquire).is_null()
}

/// Submits pre-encoded `GfxStream` bytes directly to the registered runtime sink.
#[inline]
pub(crate) fn try_submit_direct_stream(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let raw = DIRECT_STREAM_SINK.load(AtomicOrdering::Acquire);
    if raw.is_null() {
        return false;
    }
    // SAFETY: `raw` was stored by `set_direct_stream_sink` from a valid `DirectStreamSink`.
    let sink: DirectStreamSink = unsafe { std::mem::transmute(raw) };
    sink(bytes.as_ptr(), bytes.len()) != 0
}

// ---------------------------------------------------------------------------
// FFI structs (`#[repr(C)]`, 8-byte aligned, zero implicit padding)
// ---------------------------------------------------------------------------

/// Interned persistent `GfxStream` string IDs for all properties & keywords emitted by `DrawTable`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeDrawStringIds {
    pub rendering_layer: u32,
    pub light_data: u32,
    pub light_indices: u32,
    pub lightmap: u32,
    pub lightmap_ind: u32,
    pub shadow_mask: u32,
    pub lightmap_st: u32,
    pub lightmap_hdr: u32,
    pub sh: [u32; 7],
    pub probes_occlusion: u32,
    pub spec_cube0: u32,
    pub spec_cube1: u32,
    pub spec_hdr0: u32,
    pub spec_hdr1: u32,
    pub spec_min0: u32,
    pub spec_min1: u32,
    pub spec_max0: u32,
    pub spec_max1: u32,
    pub spec_pos0: u32,
    pub spec_pos1: u32,
    /// Keyword string IDs indexed by `KW_BIT_*` bit position (`0..=8`).
    pub kw_ids: [u32; 9],
    // Built-in ForwardAdd & VertexLight property & keyword IDs.
    pub world_space_light_pos0: u32,
    pub light_color0: u32,
    pub world_to_light: u32,
    pub light_texture0: u32,
    pub light_texture_b0: u32,
    pub occlusion_mask_selector: u32,
    pub four_light_pos_x0: u32,
    pub four_light_pos_y0: u32,
    pub four_light_pos_z0: u32,
    pub four_light_atten0: u32,
    pub unity_light_color: u32,
    /// Built-in ForwardAdd light keywords: `[POINT, SPOT, DIRECTIONAL, POINT_COOKIE, DIRECTIONAL_COOKIE]`.
    pub kw_add_light: [u32; 5],
}

/// Per-slot baked lightmap / light probe / reflection probe lighting sidecar stored in `DrawTable`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeSlotLighting {
    pub lightmap_color: u64,
    pub lightmap_dir: u64,
    pub shadow_mask: u64,
    pub spec_cube0: u64,
    pub spec_cube1: u64,
    pub flags: u32,
    pub lightmap_index: i32,
    pub keyword_bits: u32,
    pub _pad0: u32,
    pub lightmap_st: [f32; 4],
    pub lightmap_hdr: [f32; 4],
    pub sh: [[f32; 4]; 7],
    pub probes_occlusion: [f32; 4],
    pub spec_hdr0: [f32; 4],
    pub spec_min0: [f32; 4],
    pub spec_max0: [f32; 4],
    pub spec_pos0: [f32; 4],
    pub spec_hdr1: [f32; 4],
    pub spec_min1: [f32; 4],
    pub spec_max1: [f32; 4],
    pub spec_pos1: [f32; 4],
}

impl NativeSlotLighting {
    #[inline]
    fn same_vec4(a: &[f32; 4], b: &[f32; 4]) -> bool {
        a[0].to_bits() == b[0].to_bits()
            && a[1].to_bits() == b[1].to_bits()
            && a[2].to_bits() == b[2].to_bits()
            && a[3].to_bits() == b[3].to_bits()
    }

    #[inline]
    fn same_reflection(&self, other: &Self) -> bool {
        let ha = (self.flags & SLOT_LIGHT_HAS_REFLECTION) != 0;
        let hb = (other.flags & SLOT_LIGHT_HAS_REFLECTION) != 0;
        if !ha && !hb {
            return true;
        }
        if ha != hb {
            return false;
        }
        self.spec_cube0 == other.spec_cube0
            && self.spec_cube1 == other.spec_cube1
            && Self::same_vec4(&self.spec_hdr0, &other.spec_hdr0)
            && Self::same_vec4(&self.spec_min0, &other.spec_min0)
            && Self::same_vec4(&self.spec_max0, &other.spec_max0)
            && Self::same_vec4(&self.spec_pos0, &other.spec_pos0)
            && Self::same_vec4(&self.spec_hdr1, &other.spec_hdr1)
            && Self::same_vec4(&self.spec_min1, &other.spec_min1)
            && Self::same_vec4(&self.spec_max1, &other.spec_max1)
            && Self::same_vec4(&self.spec_pos1, &other.spec_pos1)
    }

    #[inline]
    fn same_sh_and_occlusion(&self, other: &Self) -> bool {
        let sa = (self.flags & (SLOT_LIGHT_HAS_SH | SLOT_LIGHT_ZERO_SH)) != 0;
        let sb = (other.flags & (SLOT_LIGHT_HAS_SH | SLOT_LIGHT_ZERO_SH)) != 0;
        if sa != sb {
            return false;
        }
        if sa {
            let za = (self.flags & SLOT_LIGHT_ZERO_SH) != 0;
            let zb = (other.flags & SLOT_LIGHT_ZERO_SH) != 0;
            if za != zb {
                return false;
            }
            if !za {
                for k in 0..7 {
                    if !Self::same_vec4(&self.sh[k], &other.sh[k]) {
                        return false;
                    }
                }
            }
        }
        let oa = (self.flags & SLOT_LIGHT_HAS_OCCLUSION) != 0;
        let ob = (other.flags & SLOT_LIGHT_HAS_OCCLUSION) != 0;
        if oa != ob {
            return false;
        }
        if oa && !Self::same_vec4(&self.probes_occlusion, &other.probes_occlusion) {
            return false;
        }
        true
    }
}

/// Built-in forward additional light descriptor synced once per camera.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeBuiltinLight {
    pub tex0: u64,
    pub tex_b0: u64,
    pub prepared: NativePreparedLight,
    pub world_to_light: [f32; 16],
    pub color: [f32; 4],
    pub occlusion_selector: [f32; 4],
    pub forward: [f32; 3],
    pub range: f32,
    pub render_mode: i32,
    pub kw_kind: u8,
    pub is_main: u8,
    pub _pad0: [u8; 2],
}

/// Per-camera SRP per-object light store reused across passes with zero allocations.
#[derive(Default)]
pub struct PerObjectLightStore {
    pub enabled: bool,
    pub lightmaps_enabled: bool,
    pub has_subtractive_light: bool,
    pub main_light_in_lightmap: bool,
    pub main_light_culling_mask: i32,
    pub lights: Vec<NativePreparedLight>,
    pub culling_indices: Vec<i32>,
    pub culling_in_lightmap: Vec<u8>,
    pub slot_ranges: Vec<NativeObjectIndexRange>,
    candidates: Vec<LightCandidate>,
}

/// Resolved per-object light payload for a single renderer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ResolvedObjectLights {
    offset: f32,
    count: f32,
    main_lit: f32,
    indices: [f32; MAX_PER_OBJECT_LIGHTS],
}

impl ResolvedObjectLights {
    #[inline]
    fn same_bits(&self, other: &Self) -> bool {
        self.offset.to_bits() == other.offset.to_bits()
            && self.count.to_bits() == other.count.to_bits()
            && self.main_lit.to_bits() == other.main_lit.to_bits()
            && self
                .indices
                .iter()
                .zip(other.indices.iter())
                .all(|(a, b)| a.to_bits() == b.to_bits())
    }
}

impl PerObjectLightStore {
    pub fn clear(&mut self) {
        self.enabled = false;
        self.lightmaps_enabled = false;
        self.has_subtractive_light = false;
        self.main_light_in_lightmap = false;
        self.main_light_culling_mask = 0;
        self.lights.clear();
        self.culling_indices.clear();
        self.culling_in_lightmap.clear();
        self.slot_ranges.clear();
        self.candidates.clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        enabled: bool,
        lightmaps_enabled: bool,
        has_subtractive_light: bool,
        main_light_culling_mask: i32,
        main_light_in_lightmap: bool,
        lights: &[NativePreparedLight],
        culling_indices: &[i32],
        culling_in_lightmap: &[u8],
        slot_ranges: &[NativeObjectIndexRange],
    ) {
        self.enabled = enabled;
        self.lightmaps_enabled = lightmaps_enabled;
        self.has_subtractive_light = has_subtractive_light;
        self.main_light_culling_mask = main_light_culling_mask;
        self.main_light_in_lightmap = main_light_in_lightmap;
        self.lights.clear();
        self.lights.extend_from_slice(lights);
        self.culling_indices.clear();
        self.culling_indices.extend_from_slice(culling_indices);
        self.culling_in_lightmap.clear();
        self.culling_in_lightmap
            .extend_from_slice(culling_in_lightmap);
        self.slot_ranges.clear();
        self.slot_ranges.extend_from_slice(slot_ranges);
    }

    #[inline]
    fn resolve_for_slot(
        &mut self,
        renderers: &RendererTable,
        slot: usize,
        lightmaps_flag: bool,
    ) -> ResolvedObjectLights {
        let mut out = ResolvedObjectLights::default();
        if slot >= renderers.flags.len() {
            return out;
        }
        let layer = renderers.layers[slot] as i32;
        let layer_bit = 1i32 << (layer & 31);
        let lightmapped =
            lightmaps_flag && (renderers.flags[slot] & RENDERER_FLAG_LIGHTMAPPED) != 0;
        let main_lit = if self.main_light_culling_mask != 0
            && (self.main_light_culling_mask & layer_bit) != 0
            && !(lightmapped && self.main_light_in_lightmap)
        {
            1.0
        } else {
            0.0
        };
        out.main_lit = main_lit;

        // Fast path: precomputed per-slot culling index slice (matches `CullingResults` offsets).
        if slot < self.slot_ranges.len() {
            let rg = self.slot_ranges[slot];
            let offset = rg.offset as usize;
            let count = rg.count as usize;
            out.offset = rg.offset as f32;
            if count == 0 || offset >= self.culling_indices.len() {
                out.count = 0.0;
                return out;
            }
            let avail = (self.culling_indices.len() - offset).min(count);
            if lightmapped
                && self.has_subtractive_light
                && offset + avail <= self.culling_in_lightmap.len()
            {
                let mut kept = 0usize;
                for k in 0..avail {
                    if self.culling_in_lightmap[offset + k] != 0 {
                        continue;
                    }
                    if kept < MAX_PER_OBJECT_LIGHTS {
                        out.indices[kept] = self.culling_indices[offset + k] as f32;
                    }
                    kept += 1;
                }
                out.count = kept as f32;
            } else {
                let copy = avail.min(MAX_PER_OBJECT_LIGHTS);
                for k in 0..copy {
                    out.indices[k] = self.culling_indices[offset + k] as f32;
                }
                out.count = avail as f32;
            }
            return out;
        }

        // Direct native evaluation using `light_indexing` (zero allocations).
        if self.lights.is_empty() {
            return out;
        }
        let c = [
            renderers.world_cx[slot],
            renderers.world_cy[slot],
            renderers.world_cz[slot],
        ];
        let e = [
            renderers.world_ex[slot],
            renderers.world_ey[slot],
            renderers.world_ez[slot],
        ];
        self.candidates.clear();
        for (l_idx, light) in self.lights.iter().enumerate() {
            if (light.culling_mask & layer_bit) == 0 {
                continue;
            }
            if lightmapped && light.in_lightmap != 0 {
                continue;
            }
            if !light_indexing::reaches_prepared(light, c, e) {
                continue;
            }
            let imp = light_indexing::importance_prepared(light, c);
            self.candidates.push(LightCandidate {
                mapped_index: light.mapped_index,
                in_lightmap: if light.in_lightmap != 0 { 1 } else { 0 },
                importance: imp,
                order: l_idx as u32,
            });
        }
        light_indexing::sort_candidates(&mut self.candidates);
        let total = self.candidates.len();
        let copy = total.min(MAX_PER_OBJECT_LIGHTS);
        for k in 0..copy {
            out.indices[k] = self.candidates[k].mapped_index as f32;
        }
        out.count = total as f32;
        out
    }
}

/// Built-in forward camera light store reused across passes with zero allocations.
#[derive(Default)]
pub struct BuiltinLightStore {
    pub pixel_light_count: i32,
    pub screen_shadows: bool,
    pub ambient_sh: [[f32; 4]; 7],
    pub lights: Vec<NativeBuiltinLight>,
    candidates: Vec<LightCandidate>,
    pixel_indices: Vec<usize>,
    vertex_indices: Vec<usize>,
    spherical_indices: Vec<(usize, f32)>,
}

impl BuiltinLightStore {
    pub fn clear(&mut self) {
        self.pixel_light_count = 4;
        self.screen_shadows = false;
        self.ambient_sh = [[0.0; 4]; 7];
        self.lights.clear();
        self.candidates.clear();
        self.pixel_indices.clear();
        self.vertex_indices.clear();
        self.spherical_indices.clear();
    }

    pub fn set(
        &mut self,
        pixel_light_count: i32,
        screen_shadows: bool,
        ambient_sh: [[f32; 4]; 7],
        lights: &[NativeBuiltinLight],
    ) {
        self.pixel_light_count = pixel_light_count.max(0);
        self.screen_shadows = screen_shadows;
        self.ambient_sh = ambient_sh;
        self.lights.clear();
        self.lights.extend_from_slice(lights);
    }

    #[inline]
    fn fade(&self, k: usize) -> Option<f32> {
        if k == 0 || k + 1 >= self.candidates.len() {
            return None;
        }
        let prev = self.candidates[k - 1].importance;
        let next = self.candidates[k + 1].importance;
        let gap = prev - next;
        if !(gap < FADE_GAP_LIMIT) {
            return None;
        }
        let f = (self.candidates[k].importance - next) / (gap + FADE_GAP_EPSILON);
        if !f.is_finite() {
            return None;
        }
        Some(f.clamp(0.0, 1.0))
    }

    /// Classifies Built-in forward additional lights into pixel, vertex (<= 4), and SH buckets
    /// matching `ForwardLights.Classify` bit-for-bit. Returns `(pixel_fade, vertex_fade)`.
    fn classify_for_slot(&mut self, renderers: &RendererTable, slot: usize) -> (f32, f32) {
        self.pixel_indices.clear();
        self.vertex_indices.clear();
        self.spherical_indices.clear();
        if self.lights.is_empty() || slot >= renderers.flags.len() {
            return (1.0, 1.0);
        }
        let layer_bit = 1i32 << (renderers.layers[slot] & 31);
        let c = [
            renderers.world_cx[slot],
            renderers.world_cy[slot],
            renderers.world_cz[slot],
        ];
        let e = [
            renderers.world_ex[slot],
            renderers.world_ey[slot],
            renderers.world_ez[slot],
        ];
        self.candidates.clear();
        for (idx, bl) in self.lights.iter().enumerate() {
            if (bl.prepared.culling_mask & layer_bit) == 0 {
                continue;
            }
            if !light_indexing::reaches_prepared(&bl.prepared, c, e) {
                continue;
            }
            let imp = light_indexing::importance_prepared(&bl.prepared, c);
            self.candidates.push(LightCandidate {
                mapped_index: idx as i32,
                in_lightmap: 0,
                importance: imp,
                order: idx as u32,
            });
        }
        light_indexing::sort_candidates(&mut self.candidates);
        let limit = self.pixel_light_count as usize;
        let mut filling: Option<usize> = None;
        for k in 0..self.candidates.len() {
            let l_idx = self.candidates[k].mapped_index as usize;
            let bl = &self.lights[l_idx];
            if bl.is_main != 0 {
                continue;
            }
            if bl.render_mode == RENDER_MODE_FORCE_PIXEL
                || (bl.render_mode != RENDER_MODE_FORCE_VERTEX && self.pixel_indices.len() < limit)
            {
                self.pixel_indices.push(l_idx);
                if bl.render_mode != RENDER_MODE_FORCE_PIXEL && self.pixel_indices.len() == limit {
                    filling = Some(k);
                }
            } else if bl.prepared.light_type != LIGHT_TYPE_DIRECTIONAL
                && self.vertex_indices.len() < 4
            {
                self.vertex_indices.push(l_idx);
            } else {
                self.spherical_indices.push((l_idx, 1.0));
            }
        }
        let mut last_vertex = (self.vertex_indices.len() + self.pixel_indices.len()) as isize - 1;
        let mut pixel_fade = 1.0f32;
        if let Some(fill_k) = filling
            && fill_k > 0
            && let Some(fade) = self.fade(fill_k)
        {
            pixel_fade = fade;
            let l_idx = self.candidates[fill_k].mapped_index as usize;
            if self.lights[l_idx].prepared.light_type == LIGHT_TYPE_DIRECTIONAL {
                self.spherical_indices.push((l_idx, 1.0 - fade));
            } else {
                if self.vertex_indices.len() >= 4 {
                    self.vertex_indices.remove(3);
                    last_vertex -= 1;
                }
                self.vertex_indices.insert(0, l_idx);
            }
        }
        let mut vertex_fade = 1.0f32;
        if last_vertex > 2
            && let Some(vf) = self.fade(last_vertex as usize)
        {
            vertex_fade = vf;
        }
        (pixel_fade, vertex_fade)
    }
}

/// Per-renderer-slot cached draw descriptor metadata parallel to `RendererTable`.
#[derive(Clone, Copy)]
pub struct DrawSlotMeta {
    pub stamp: u32,
    pub kind: u8,
    pub entry_count: u16,
    pub first_entry: u32,
    pub lighting_index: i32,
    pub model_header: *mut TransformHierarchyHeader,
    pub model_slot: u32,
    pub model_version: i32,
}

impl Default for DrawSlotMeta {
    fn default() -> Self {
        Self {
            stamp: 0,
            kind: DRAW_SLOT_UNCACHED,
            entry_count: 0,
            first_entry: 0,
            lighting_index: -1,
            model_header: ptr::null_mut(),
            model_slot: 0,
            model_version: 0,
        }
    }
}

/// One resolved submesh draw descriptor stored in `DrawTable::entries`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeDrawEntry {
    pub mesh_handle: u64,
    pub material_handle: u64,
    pub variant_key: u64,
    pub high_key: u64,
    pub state_mat: u64,
    pub triangles: i64,
    pub vertices: i64,
    pub queue_key: u32,
    pub shader_id_key: u32,
    pub submesh_or_index_start: u32,
    pub submesh: i32,
    pub sb_index_start: u32,
    pub sb_index_count: u32,
    pub static_batch_root_id: i32,
    pub rendering_layer_mask: u32,
    pub queue: i32,
    pub pass_count: i32,
    pub flags: u32,
    pub material_slot: u32,
    pub renderer_slot: u32,
    pub explicit_pass: i32,
    pub forward_add_pass: i32,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    pub renderer_priority: i32,
    pub model: [f32; 16],
}

/// Unified sort key supporting all Unity `SortingCriteria` (`CommonOpaque`, `CommonTransparent`,
/// `BackToFront`, `QuantizedFrontToBack`, `OptimizeStateChanges`, `SortingLayer`, `RenderQueue`,
/// `RendererPriority`, `CanvasOrder`), `SortingGroup` hierarchies, and Built-in camera ordering.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeSortKey {
    pub high_key: u64,
    pub queue_dist: u64,
    pub variant_key: u64,
    pub state_mat: u64,
    pub mesh: u64,
    pub sequence: i64,
    pub shader_id: u32,
    pub submesh_or_index_start: u32,
    /// `>= 0`: index into `DrawTable::entries`; `< 0`: `~fallback_item_index`.
    pub index: i32,
    pub renderer_priority: i32,
    pub distance: f32,
    pub group_level_start: u32,
    pub queue: i32,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    pub group_level_count: u16,
    pub _pad0: u16,
}

impl NativeSortKey {
    /// Fast opaque state-optimized key comparison (used when `!back_to_front && optimize_state
    /// && !use_priority && !any_groups`).
    #[inline(always)]
    fn cmp_opaque_state(&self, other: &Self) -> Ordering {
        self.high_key
            .cmp(&other.high_key)
            .then_with(|| self.queue_dist.cmp(&other.queue_dist))
            .then_with(|| self.shader_id.cmp(&other.shader_id))
            .then_with(|| self.variant_key.cmp(&other.variant_key))
            .then_with(|| self.state_mat.cmp(&other.state_mat))
            .then_with(|| self.mesh.cmp(&other.mesh))
            .then_with(|| {
                self.submesh_or_index_start
                    .cmp(&other.submesh_or_index_start)
            })
            .then_with(|| self.sequence.cmp(&other.sequence))
    }
}

/// Parameters controlling native non-shadow visible 3D/Built-in draw collection, sorting, batching,
/// and direct binary `GfxStream` emission.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeVisibleEmitParams {
    pub sequence_start: i64,
    pub stamp: u32,
    pub layer_mask: u32,
    pub rendering_layer_mask: u32,
    pub range_low: i32,
    pub range_high: i32,
    pub sorting_criteria: u32,
    pub per_object_data: u32,
    pub global_keyword_bits: u32,
    pub default_rendering_layer_mask: u32,
    pub rendering_layer_str_id: u32,
    pub cam_pos: [f32; 3],
    pub cam_axis: [f32; 3],
    pub sorting_layer_min: i16,
    pub sorting_layer_max: i16,
    pub all_sorting_layers: u8,
    pub exclude_motion_object: u8,
    pub use_queue: u8,
    pub use_front_to_back: u8,
    pub optimize_state: u8,
    pub allow_auto_instancing: u8,
    pub srp_batcher_set_pass: u8,
    pub can_direct_emit: u8,
    /// `0` = Perspective (`sqrMagnitude`), `1` = Orthographic or CustomAxis (`dot(p - pos, axis)`).
    pub distance_axis_mode: u8,
    pub transform_measured: u8,
    pub bounds_measured: u8,
    pub pass_mode: u8,
    pub direct_submit: u8,
    /// When non-zero, masks incoming `visible_slots` with `0x7FFF_FFFF` (for `cull_camera_builtin`).
    pub strip_slot_bits: u8,
    pub _pad0: [u8; 6],
}

/// Parameters controlling native shadow/mixed key collection, sorting, batching, and binary emission.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeShadowEmitParams {
    pub sequence_start: i64,
    pub stamp: u32,
    pub range_low: i32,
    pub range_high: i32,
    pub sorting_criteria: u32,
    pub per_object_data: u32,
    pub global_keyword_bits: u32,
    pub default_rendering_layer_mask: u32,
    /// Interned `GfxStream` string ID for `"unity_RenderingLayer"` (0 if not interned yet).
    pub rendering_layer_str_id: u32,
    pub use_queue: u8,
    pub optimize_state: u8,
    pub allow_auto_instancing: u8,
    pub srp_batcher_set_pass: u8,
    pub can_direct_emit: u8,
    pub pass_mode: u8,
    pub direct_submit: u8,
    pub all_sorting_layers: u8,
    pub sorting_layer_min: i16,
    pub sorting_layer_max: i16,
    pub is_shadows: u8,
    pub _pad0: [u8; 3],
}

/// One output segment of a sorted draw list: either a contiguous slice of pre-encoded `GfxStream`
/// bytes for native draws (`fallback_index < 0`) with exact `RenderStats` summary, or a single
/// managed fallback draw item index (`fallback_index >= 0`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeEmitSegment {
    pub byte_offset: u32,
    pub byte_len: u32,
    pub fallback_index: i32,
    pub draw_commands: u32,
    pub draws: i64,
    pub internal_set_passes: i64,
    pub triangles: i64,
    pub vertices: i64,
    pub first_material: u64,
    pub first_pass_count: i32,
    pub last_pass_count: i32,
    pub first_srp_key: u64,
    pub last_material: u64,
    pub last_srp_key: u64,
}

/// Result returned to managed callers from native cull/collect/sort/emit calls.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct NativeShadowEmitResult {
    pub next_sequence: i64,
    pub stream_bytes_ptr: *const u8,
    pub segments_ptr: *const NativeEmitSegment,
    pub used_materials_ptr: *const u64,
    pub used_meshes_ptr: *const u64,
    pub used_mat_slots_ptr: *const u32,
    pub vis_ptr: *const u32,
    pub newly_visible_ptr: *const u32,
    pub uncached_ptr: *const u32,
    pub fallback_ptr: *const u32,
    pub vis_count: u32,
    pub newly_visible_count: u32,
    pub uncached_count: u32,
    pub fallback_count: u32,
    pub native_key_count: u32,
    pub emitted_direct: u32,
    pub submitted_direct: u32,
    pub needs_rlm_string_id: u32,
    pub stream_bytes_len: u32,
    pub segment_count: u32,
    pub used_materials_count: u32,
    pub used_meshes_count: u32,
    pub used_mat_slots_count: u32,
    pub _pad0: u32,
}

impl Default for NativeShadowEmitResult {
    fn default() -> Self {
        Self {
            next_sequence: 0,
            stream_bytes_ptr: ptr::null(),
            segments_ptr: ptr::null(),
            used_materials_ptr: ptr::null(),
            used_meshes_ptr: ptr::null(),
            used_mat_slots_ptr: ptr::null(),
            vis_ptr: ptr::null(),
            newly_visible_ptr: ptr::null(),
            uncached_ptr: ptr::null(),
            fallback_ptr: ptr::null(),
            vis_count: 0,
            newly_visible_count: 0,
            uncached_count: 0,
            fallback_count: 0,
            native_key_count: 0,
            emitted_direct: 0,
            submitted_direct: 0,
            needs_rlm_string_id: 0,
            stream_bytes_len: 0,
            segment_count: 0,
            used_materials_count: 0,
            used_meshes_count: 0,
            used_mat_slots_count: 0,
            _pad0: 0,
        }
    }
}

// ---------------------------------------------------------------------------
// Unified Rust sorter (replaces duplicated C# IntroSort / Key structs)
// ---------------------------------------------------------------------------

/// Transparent order matching `FrameBuilder.CompareTransparent`:
/// `SortingGroup` hierarchy outermost-first -> `SortingLayer` -> `SortingOrder` ->
/// (`Queue` when neither side is grouped at this level) -> `Distance` descending ->
/// (`Group.Id` when both sides are grouped) / `Sequence` ascending.
#[inline]
pub(crate) fn compare_transparent(
    a: &NativeSortKey,
    b: &NativeSortKey,
    group_levels: &[NativeSortLevel],
) -> Ordering {
    let depth_a = a.group_level_count as usize;
    let depth_b = b.group_level_count as usize;
    let base_a = a.group_level_start as usize;
    let base_b = b.group_level_start as usize;
    let mut level = 0usize;
    loop {
        let group_a = level < depth_a && base_a + level < group_levels.len();
        let group_b = level < depth_b && base_b + level < group_levels.len();
        if group_a && group_b {
            let la = &group_levels[base_a + level];
            let lb = &group_levels[base_b + level];
            if la.id == lb.id {
                level += 1;
                continue;
            }
            let c = la.sorting_layer.cmp(&lb.sorting_layer);
            if c != Ordering::Equal {
                return c;
            }
            let c = la.sorting_order.cmp(&lb.sorting_order);
            if c != Ordering::Equal {
                return c;
            }
            let c = cmp_f32_csharp(lb.distance, la.distance);
            if c != Ordering::Equal {
                return c;
            }
            return la.id.cmp(&lb.id);
        }
        let layer_a = if group_a {
            group_levels[base_a + level].sorting_layer
        } else {
            a.sorting_layer
        };
        let layer_b = if group_b {
            group_levels[base_b + level].sorting_layer
        } else {
            b.sorting_layer
        };
        let c = layer_a.cmp(&layer_b);
        if c != Ordering::Equal {
            return c;
        }
        let order_a = if group_a {
            group_levels[base_a + level].sorting_order
        } else {
            a.sorting_order
        };
        let order_b = if group_b {
            group_levels[base_b + level].sorting_order
        } else {
            b.sorting_order
        };
        let c = order_a.cmp(&order_b);
        if c != Ordering::Equal {
            return c;
        }
        if !group_a && !group_b {
            let c = a.queue.cmp(&b.queue);
            if c != Ordering::Equal {
                return c;
            }
        }
        let dist_a = if group_a {
            group_levels[base_a + level].distance
        } else {
            a.distance
        };
        let dist_b = if group_b {
            group_levels[base_b + level].distance
        } else {
            b.distance
        };
        let c = cmp_f32_csharp(dist_b, dist_a);
        if c != Ordering::Equal {
            return c;
        }
        return a.sequence.cmp(&b.sequence);
    }
}

/// Full Unity `SortingCriteria` comparator matching `FrameBuilder.CompareForList` bit-for-bit.
#[inline]
pub(crate) fn compare_for_list(
    a: &NativeSortKey,
    b: &NativeSortKey,
    criteria: u32,
    group_levels: &[NativeSortLevel],
) -> Ordering {
    let layer = (criteria & SORT_CRITERIA_SORTING_LAYER) != 0;
    let queue = (criteria & SORT_CRITERIA_RENDER_QUEUE) != 0;
    let back_to_front = (criteria & SORT_CRITERIA_BACK_TO_FRONT) != 0;
    let priority = (criteria & SORT_CRITERIA_RENDERER_PRIORITY) != 0;
    if back_to_front && layer && queue && !priority {
        return compare_transparent(a, b, group_levels);
    }
    if layer {
        let c = a.sorting_layer.cmp(&b.sorting_layer);
        if c != Ordering::Equal {
            return c;
        }
        let c = a.sorting_order.cmp(&b.sorting_order);
        if c != Ordering::Equal {
            return c;
        }
    }
    if priority {
        let c = a.renderer_priority.cmp(&b.renderer_priority);
        if c != Ordering::Equal {
            return c;
        }
    }
    if queue {
        let c = a.queue.cmp(&b.queue);
        if c != Ordering::Equal {
            return c;
        }
    }
    if back_to_front {
        let c = cmp_f32_csharp(b.distance, a.distance);
        if c != Ordering::Equal {
            return c;
        }
    } else if (criteria & SORT_CRITERIA_OPTIMIZE_STATE_CHANGES) != 0 {
        if (criteria & SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK) != 0 {
            let c = (a.queue_dist as u32).cmp(&(b.queue_dist as u32));
            if c != Ordering::Equal {
                return c;
            }
        }
        let c = a
            .shader_id
            .cmp(&b.shader_id)
            .then_with(|| a.variant_key.cmp(&b.variant_key))
            .then_with(|| a.state_mat.cmp(&b.state_mat))
            .then_with(|| a.mesh.cmp(&b.mesh))
            .then_with(|| a.submesh_or_index_start.cmp(&b.submesh_or_index_start));
        if c != Ordering::Equal {
            return c;
        }
    } else if (criteria & SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK) != 0 {
        let c = cmp_f32_csharp(a.distance, b.distance);
        if c != Ordering::Equal {
            return c;
        }
    }
    a.sequence.cmp(&b.sequence)
}

/// Built-in camera comparator matching `FrameBuilder.SortForCamera`:
/// opaque (`queue <= 2500`) before transparent (`queue > 2500`);
/// opaque by `queue asc -> distance asc -> sequence asc`;
/// transparent by `compare_transparent`.
#[inline]
pub(crate) fn compare_builtin_camera(
    a: &NativeSortKey,
    b: &NativeSortKey,
    group_levels: &[NativeSortLevel],
) -> Ordering {
    let a_trans = a.queue > 2500;
    let b_trans = b.queue > 2500;
    if a_trans != b_trans {
        return if a_trans {
            Ordering::Greater
        } else {
            Ordering::Less
        };
    }
    if !a_trans {
        let c = a.queue.cmp(&b.queue);
        if c != Ordering::Equal {
            return c;
        }
        let c = cmp_f32_csharp(a.distance, b.distance);
        if c != Ordering::Equal {
            return c;
        }
        return a.sequence.cmp(&b.sequence);
    }
    compare_transparent(a, b, group_levels)
}

/// Deterministic zero-allocation introsort matching .NET's `Array.Sort` (`IntrospectiveSort`)
/// tie-breaking and staying strictly in-bounds even on non-transitive comparators.
fn introsort_by<T: Copy, F: Fn(&T, &T) -> Ordering>(slice: &mut [T], cmp: &F) {
    let n = slice.len();
    if n <= 1 {
        return;
    }
    let depth_limit = 2 * ((usize::BITS - n.leading_zeros()) as usize);
    introsort_core(slice, cmp, depth_limit);
}

fn introsort_core<T: Copy, F: Fn(&T, &T) -> Ordering>(
    mut slice: &mut [T],
    cmp: &F,
    mut depth_limit: usize,
) {
    while slice.len() > 16 {
        if depth_limit == 0 {
            heapsort_by(slice, cmp);
            return;
        }
        depth_limit -= 1;
        let p = partition_by(slice, cmp);
        let right_len = slice.len() - p - 1;
        if p < right_len {
            let (left, rest) = slice.split_at_mut(p);
            introsort_core(left, cmp, depth_limit);
            slice = &mut rest[1..];
        } else {
            let (left, rest) = slice.split_at_mut(p);
            introsort_core(&mut rest[1..], cmp, depth_limit);
            slice = left;
        }
    }
    insertion_sort_by(slice, cmp);
}

fn partition_by<T: Copy, F: Fn(&T, &T) -> Ordering>(slice: &mut [T], cmp: &F) -> usize {
    let hi = slice.len() - 1;
    let mid = hi >> 1;
    if cmp(&slice[mid], &slice[0]) == Ordering::Less {
        slice.swap(0, mid);
    }
    if cmp(&slice[hi], &slice[0]) == Ordering::Less {
        slice.swap(0, hi);
    }
    if cmp(&slice[hi], &slice[mid]) == Ordering::Less {
        slice.swap(mid, hi);
    }
    let pivot = slice[mid];
    let mut right = hi - 1;
    slice.swap(mid, right);
    let mut left = 0usize;
    while left < right {
        while {
            left += 1;
            left < hi - 1 && cmp(&slice[left], &pivot) == Ordering::Less
        } {}
        while {
            right -= 1;
            right > 0 && cmp(&pivot, &slice[right]) == Ordering::Less
        } {}
        if left >= right {
            break;
        }
        slice.swap(left, right);
    }
    if left != hi - 1 {
        slice.swap(left, hi - 1);
    }
    left
}

fn insertion_sort_by<T: Copy, F: Fn(&T, &T) -> Ordering>(slice: &mut [T], cmp: &F) {
    for i in 1..slice.len() {
        let t = slice[i];
        let mut j = i;
        while j > 0 && cmp(&t, &slice[j - 1]) == Ordering::Less {
            slice[j] = slice[j - 1];
            j -= 1;
        }
        slice[j] = t;
    }
}

fn heapsort_by<T: Copy, F: Fn(&T, &T) -> Ordering>(slice: &mut [T], cmp: &F) {
    let n = slice.len();
    for i in (0..(n >> 1)).rev() {
        down_heap_by(slice, cmp, i, n);
    }
    for i in (1..n).rev() {
        slice.swap(0, i);
        down_heap_by(slice, cmp, 0, i);
    }
}

fn down_heap_by<T: Copy, F: Fn(&T, &T) -> Ordering>(
    slice: &mut [T],
    cmp: &F,
    mut i: usize,
    n: usize,
) {
    let d = slice[i];
    let half = n >> 1;
    while i < half {
        let mut child = (i << 1) + 1;
        if child + 1 < n && cmp(&slice[child], &slice[child + 1]) == Ordering::Less {
            child += 1;
        }
        if cmp(&d, &slice[child]) != Ordering::Less {
            break;
        }
        slice[i] = slice[child];
        i = child;
    }
    slice[i] = d;
}

/// Sorts `keys` in place under `criteria` (any Unity `SortingCriteria` bitmask or
/// `SORT_MODE_BUILTIN_CAMERA`) using `group_levels` for `SortingGroup` hierarchies.
pub fn sort_keys_in_place(
    keys: &mut [NativeSortKey],
    group_levels: &[NativeSortLevel],
    criteria: u32,
) {
    if keys.len() <= 1 || criteria == SORT_CRITERIA_NONE {
        return;
    }
    if (criteria & SORT_MODE_BUILTIN_CAMERA) != 0 {
        introsort_by(keys, &|a, b| compare_builtin_camera(a, b, group_levels));
        return;
    }
    let layer = (criteria & SORT_CRITERIA_SORTING_LAYER) != 0;
    let queue = (criteria & SORT_CRITERIA_RENDER_QUEUE) != 0;
    let back_to_front = (criteria & SORT_CRITERIA_BACK_TO_FRONT) != 0;
    let priority = (criteria & SORT_CRITERIA_RENDERER_PRIORITY) != 0;
    let optimize_state = !back_to_front && (criteria & SORT_CRITERIA_OPTIMIZE_STATE_CHANGES) != 0;

    if optimize_state && !priority {
        introsort_by(keys, &NativeSortKey::cmp_opaque_state);
        return;
    }
    if back_to_front && layer && queue && !priority {
        introsort_by(keys, &|a, b| compare_transparent(a, b, group_levels));
        return;
    }
    introsort_by(keys, &|a, b| compare_for_list(a, b, criteria, group_levels));
}

// ---------------------------------------------------------------------------
// DrawTable storage & emission
// ---------------------------------------------------------------------------

/// Native SoA draw table and reusable scratch buffers owned by [`RenderWorld`].
#[derive(Default)]
pub struct DrawTable {
    pub stamp: u32,
    pub slots: Vec<DrawSlotMeta>,
    pub entries: Vec<NativeDrawEntry>,
    pub slot_lighting: Vec<NativeSlotLighting>,
    pub vis_scratch: Vec<u32>,
    pub new_vis_scratch: Vec<u32>,
    pub uncached_scratch: Vec<u32>,
    pub fallback_scratch: Vec<u32>,
    pub sort_keys: Vec<NativeSortKey>,
    pub fallback_group_levels: Vec<NativeSortLevel>,
    pub stream_bytes: Vec<u8>,
    pub segments: Vec<NativeEmitSegment>,
    pub used_materials: Vec<u64>,
    pub used_meshes: Vec<u64>,
    pub used_mat_slots: Vec<u32>,
    used_mat_slot_marks: Vec<u32>,
    used_mat_slot_gen: u32,
    /// Scratch buffer for lightmap STs when emitting lightmapped auto-instanced batches.
    instanced_lm_st_scratch: Vec<[f32; 4]>,
}

// SAFETY: `DrawTable` lives inside `RenderWorld` behind its global `Mutex` and is only accessed
// on the main thread (or synchronized test threads).
unsafe impl Send for DrawTable {}

impl DrawTable {
    /// Resets cached entries for a new structural stamp without freeing backing capacities.
    pub fn reset(&mut self, stamp: u32) {
        self.stamp = stamp;
        self.entries.clear();
        self.slot_lighting.clear();
        if stamp == 0 {
            self.slots.clear();
        }
    }

    /// Invalidates a single renderer slot (called on `RendererTable::remove`).
    #[inline]
    pub fn invalidate_slot(&mut self, slot: usize) {
        if let Some(meta) = self.slots.get_mut(slot) {
            meta.stamp = 0;
            meta.kind = DRAW_SLOT_UNCACHED;
            meta.entry_count = 0;
            meta.lighting_index = -1;
            meta.model_header = ptr::null_mut();
        }
    }

    /// Scrubs references to a transform hierarchy header that is about to be destroyed.
    pub fn scrub_transform_header(&mut self, header: *mut TransformHierarchyHeader) {
        for meta in &mut self.slots {
            if meta.model_header == header {
                meta.stamp = 0;
                meta.kind = DRAW_SLOT_UNCACHED;
                meta.entry_count = 0;
                meta.lighting_index = -1;
                meta.model_header = ptr::null_mut();
            }
        }
    }

    /// Clears all cached slots and entries (called on `RendererTable::compact` / `reset_all`).
    pub fn clear_all(&mut self) {
        self.stamp = 0;
        self.slots.clear();
        self.entries.clear();
        self.slot_lighting.clear();
        self.sort_keys.clear();
        self.fallback_group_levels.clear();
        self.stream_bytes.clear();
        self.segments.clear();
        self.used_materials.clear();
        self.used_meshes.clear();
        self.used_mat_slots.clear();
    }

    /// Updates the GPU material handle across all cached entries referencing `material_slot`
    /// without invalidating the table.
    pub fn update_material_handle(&mut self, material_slot: u32, new_handle: u64) {
        for entry in &mut self.entries {
            if entry.material_slot == material_slot {
                entry.material_handle = new_handle;
            }
        }
    }

    /// Submits one native segment's pre-encoded `GfxStream` bytes directly to `unbound-runtime`
    /// via the registered direct stream sink (zero managed copy).
    pub fn submit_segment(&self, seg_idx: usize) -> bool {
        let Some(seg) = self.segments.get(seg_idx) else {
            return false;
        };
        if seg.fallback_index >= 0 {
            return false;
        }
        let start = seg.byte_offset as usize;
        let end = start.saturating_add(seg.byte_len as usize);
        if end > self.stream_bytes.len() {
            return false;
        }
        try_submit_direct_stream(&self.stream_bytes[start..end])
    }

    /// Stores one renderer slot's cached state, optional draw entries, and optional lighting
    /// sidecar, and optionally appends in-range entries to the active `sort_keys` scratch buffer.
    #[allow(clippy::too_many_arguments)]
    pub fn set_slot(
        &mut self,
        slot: u32,
        stamp: u32,
        kind: u8,
        model_header: *mut TransformHierarchyHeader,
        model_slot: u32,
        model_version: i32,
        entries: &[NativeDrawEntry],
        lighting: Option<&NativeSlotLighting>,
        append_keys: bool,
        range_low: i32,
        range_high: i32,
        use_queue: bool,
        dist_bucket_key: u32,
        exact_distance: f32,
        group_level_start: u32,
        group_level_count: u16,
        sequence: &mut i64,
    ) {
        if !model_header.is_null() {
            // SAFETY: `model_header` is live while registered by the caller; setting this bit
            // ensures `TransformWorld::destroy_hierarchy` scrubs `DrawTable` before freeing it.
            unsafe {
                (*model_header).flags |= HIERARCHY_FLAG_HAS_RENDER_LINK;
            }
        }
        let s = slot as usize;
        if s >= self.slots.len() {
            self.slots.resize(s + 1, DrawSlotMeta::default());
        }
        let first_entry = self.entries.len() as u32;
        let lighting_index = if kind == DRAW_SLOT_NATIVE
            && let Some(l) = lighting
            && l.flags != 0
        {
            let idx = self.slot_lighting.len() as i32;
            self.slot_lighting.push(*l);
            idx
        } else {
            -1
        };
        if kind == DRAW_SLOT_NATIVE && !entries.is_empty() {
            self.entries.extend_from_slice(entries);
            if append_keys {
                for (offset, e) in entries.iter().enumerate() {
                    if e.queue >= range_low && e.queue <= range_high {
                        let seq = *sequence;
                        *sequence += 1;
                        let qk = if use_queue { e.queue_key } else { 0x8000_0000 };
                        self.sort_keys.push(NativeSortKey {
                            high_key: e.high_key,
                            queue_dist: ((qk as u64) << 32) | (dist_bucket_key as u64),
                            variant_key: e.variant_key,
                            state_mat: e.state_mat,
                            mesh: e.mesh_handle,
                            sequence: seq,
                            shader_id: e.shader_id_key,
                            submesh_or_index_start: e.submesh_or_index_start,
                            index: (first_entry as i32) + (offset as i32),
                            renderer_priority: e.renderer_priority,
                            distance: exact_distance,
                            group_level_start,
                            queue: e.queue,
                            sorting_layer: e.sorting_layer,
                            sorting_order: e.sorting_order,
                            group_level_count,
                            _pad0: 0,
                        });
                    }
                }
            }
        }
        self.slots[s] = DrawSlotMeta {
            stamp,
            kind,
            entry_count: if kind == DRAW_SLOT_NATIVE {
                entries.len().min(u16::MAX as usize) as u16
            } else {
                0
            },
            first_entry,
            lighting_index,
            model_header,
            model_slot,
            model_version,
        };
    }

    #[inline]
    fn begin_used_mat_slot_tracking(&mut self) {
        self.used_mat_slots.clear();
        self.used_mat_slot_gen = self.used_mat_slot_gen.wrapping_add(1);
        if self.used_mat_slot_gen == 0 {
            self.used_mat_slot_marks.fill(0);
            self.used_mat_slot_gen = 1;
        }
    }

    #[inline]
    fn mark_used_mat_slot(&mut self, mat_slot: u32) {
        let idx = mat_slot as usize;
        if idx >= self.used_mat_slot_marks.len() {
            self.used_mat_slot_marks.resize(idx + 1, 0);
        }
        if self.used_mat_slot_marks[idx] != self.used_mat_slot_gen {
            self.used_mat_slot_marks[idx] = self.used_mat_slot_gen;
            self.used_mat_slots.push(mat_slot);
        }
    }

    #[inline]
    fn slot_lighting_for_entry(&self, entry: &NativeDrawEntry) -> Option<&NativeSlotLighting> {
        let s = entry.renderer_slot as usize;
        let meta = self.slots.get(s)?;
        if meta.lighting_index < 0 {
            None
        } else {
            self.slot_lighting.get(meta.lighting_index as usize)
        }
    }

    /// Refreshes a slot's cached world matrix directly from `TransformWorld` when its transform
    /// version has changed. Returns `false` if the hierarchy/node was released or destroyed.
    #[inline]
    unsafe fn refresh_slot_transform(&mut self, slot: usize, transform_measured: bool) -> bool {
        let meta = self.slots[slot];
        if meta.model_header.is_null() {
            return true;
        }
        // SAFETY: `model_header` points to a pinned `TransformHierarchyHeader` kept alive while
        // the renderer's transform exists; released headers keep `HIERARCHY_FLAG_RELEASED` set.
        unsafe {
            let header = &mut *meta.model_header;
            if (header.flags & (HIERARCHY_FLAG_RELEASED | HIERARCHY_FLAG_HAS_RECT)) != 0
                || meta.model_slot >= header.count
            {
                return false;
            }
            let tslot = meta.model_slot as usize;
            let nflags = *header.node_flags.add(tslot);
            if (nflags & NODE_FLAG_ALIVE) == 0 {
                return false;
            }
            if (nflags & NODE_FLAG_WORLD_DIRTY) != 0 {
                hierarchy::ensure_world(header, meta.model_slot, transform_measured);
            }
            let ver = *header.versions.add(tslot);
            if ver != meta.model_version {
                // Moving renderers that blend light probes or reflection probes must re-populate
                // their cached `NativeSlotLighting` at the new world position.
                if meta.lighting_index >= 0
                    && self
                        .slot_lighting
                        .get(meta.lighting_index as usize)
                        .is_some_and(|sl| (sl.flags & SLOT_LIGHT_USES_PROBE_BLENDING) != 0)
                {
                    return false;
                }
                let model = *header.local_to_world.add(tslot);
                let mirrored = determinant3(&model) < 0.0;
                self.slots[slot].model_version = ver;
                let start = meta.first_entry as usize;
                let end = start + meta.entry_count as usize;
                for entry in &mut self.entries[start..end] {
                    entry.model = model;
                    let key_mirrored =
                        if entry.sb_index_count > 0 && (entry.flags & ENTRY_FLAG_HAS_MODEL) == 0 {
                            false
                        } else {
                            mirrored
                        };
                    entry.state_mat =
                        (entry.state_mat & !(1u64 << 32)) | ((key_mirrored as u64) << 32);
                }
            }
        }
        true
    }
}

/// Emits sorted segments for `table_id` using `RenderWorld`'s renderer/light/sorting-group/string
/// tables, optionally submitting directly to `unbound-runtime` via the direct stream sink.
#[allow(clippy::too_many_arguments)]
fn emit_sorted_segments(
    rw: &mut RenderWorld,
    table_id: usize,
    params: &NativeShadowEmitParams,
    next_sequence: i64,
    out: &mut NativeShadowEmitResult,
) {
    let string_ids = rw.draw_string_ids;
    let per_object = params.per_object_data;
    let pass_mode = params.pass_mode;
    let is_builtin_forward = pass_mode == PASS_MODE_BUILTIN_FORWARD;
    let is_explicit_pass = pass_mode == PASS_MODE_EXPLICIT;

    let need_per_obj_lights = !is_builtin_forward
        && !is_explicit_pass
        && (per_object & (PER_OBJECT_LIGHT_DATA | PER_OBJECT_LIGHT_INDICES)) != 0;
    let need_lightmaps = (per_object & PER_OBJECT_LIGHTMAPS) != 0;
    let need_probes = (per_object & (PER_OBJECT_LIGHT_PROBE | PER_OBJECT_OCCLUSION_PROBE)) != 0;
    let need_reflections =
        (per_object & (PER_OBJECT_REFLECTION_PROBES | PER_OBJECT_REFLECTION_PROBE_DATA)) != 0;

    let dt = &mut rw.draw_tables[table_id];
    dt.stream_bytes.clear();
    dt.segments.clear();
    dt.used_materials.clear();
    dt.used_meshes.clear();
    dt.begin_used_mat_slot_tracking();

    let key_count = dt.sort_keys.len();
    if key_count == 0 {
        out.next_sequence = next_sequence;
        return;
    }

    let skip_sort = (params.sorting_criteria & SORT_FLAG_SKIP_SORT) != 0;
    let raw_criteria = params.sorting_criteria & !SORT_FLAG_SKIP_SORT;
    // Build effective sorting criteria (backwards-compatible when `sorting_criteria == 0`
    // and legacy `optimize_state != 0` was set).
    let criteria = if raw_criteria != 0 {
        raw_criteria
    } else if params.optimize_state != 0 {
        let mut c = SORT_CRITERIA_OPTIMIZE_STATE_CHANGES | SORT_CRITERIA_SORTING_LAYER;
        if params.use_queue != 0 {
            c |= SORT_CRITERIA_RENDER_QUEUE;
        }
        c
    } else {
        SORT_CRITERIA_NONE
    };

    if !skip_sort && key_count > 1 {
        if criteria == SORT_CRITERIA_NONE {
            // Preserve original collection order when native and fallback draws were collected separately.
            dt.sort_keys.sort_unstable_by_key(|k| k.sequence);
        } else {
            let levels = if !dt.fallback_group_levels.is_empty() {
                dt.fallback_group_levels.as_slice()
            } else {
                rw.sorting_groups.levels.as_slice()
            };
            sort_keys_in_place(&mut dt.sort_keys, levels, criteria);
        }
    }

    let allow_auto_inst = params.allow_auto_instancing != 0 && !is_builtin_forward;
    let allow_static_coalesce = !is_builtin_forward;
    let srp_set_pass = params.srp_batcher_set_pass != 0;
    let default_rlm = params.default_rendering_layer_mask;
    let rlm_str_id = if params.rendering_layer_str_id != 0 {
        params.rendering_layer_str_id
    } else {
        string_ids.rendering_layer
    };

    // Check if `"unity_RenderingLayer"` string ID is still un-interned while any entry needs it.
    if rlm_str_id == 0 && !is_builtin_forward {
        for k in &dt.sort_keys {
            if k.index >= 0 {
                let e = &dt.entries[k.index as usize];
                if e.rendering_layer_mask != default_rlm {
                    out.needs_rlm_string_id = 1;
                    out.next_sequence = next_sequence;
                    return;
                }
            }
        }
    }

    let global_kw_bits = params.global_keyword_bits;
    let mut current_kw_bits = global_kw_bits;
    let mut last_used_mat = 0u64;
    let mut last_used_mesh = 0u64;
    let mut seg_open = false;
    let mut seg = NativeEmitSegment::default();
    let mut seg_prev_mat = 0u64;
    let mut seg_prev_pass = i32::MIN;
    let mut seg_prev_srp = 0u64;

    // Cache last resolved per-object lights for multi-submesh renderers.
    let mut cached_light_slot = u32::MAX;
    let mut cached_light_val = ResolvedObjectLights::default();

    let mut i = 0usize;
    while i < key_count {
        let key = rw.draw_tables[table_id].sort_keys[i];
        if key.index < 0 {
            if seg_open {
                // Restore global keywords before handing control to a fallback draw.
                emit_keyword_diff(
                    &mut rw.draw_tables[table_id].stream_bytes,
                    &string_ids.kw_ids,
                    &mut current_kw_bits,
                    global_kw_bits,
                );
                seg.byte_len =
                    (rw.draw_tables[table_id].stream_bytes.len() as u32) - seg.byte_offset;
                rw.draw_tables[table_id].segments.push(seg);
                seg_open = false;
            }
            rw.draw_tables[table_id].segments.push(NativeEmitSegment {
                fallback_index: !key.index,
                ..Default::default()
            });
            i += 1;
            continue;
        }

        if !seg_open {
            seg_open = true;
            current_kw_bits = global_kw_bits;
            seg = NativeEmitSegment {
                byte_offset: rw.draw_tables[table_id].stream_bytes.len() as u32,
                byte_len: 0,
                fallback_index: -1,
                draw_commands: 0,
                draws: 0,
                internal_set_passes: 0,
                triangles: 0,
                vertices: 0,
                first_material: 0,
                first_pass_count: 0,
                last_pass_count: 0,
                first_srp_key: 0,
                last_material: 0,
                last_srp_key: 0,
            };
        }

        let head = rw.draw_tables[table_id].entries[key.index as usize];
        let head_mat = head.material_handle;
        let head_mesh = head.mesh_handle;
        let head_rlm = head.rendering_layer_mask;
        let head_mirrored = ((key.state_mat >> 32) & 1) != 0;
        let head_lighting = rw.draw_tables[table_id]
            .slot_lighting_for_entry(&head)
            .copied();

        let head_obj_lights = if need_per_obj_lights {
            if head.renderer_slot == cached_light_slot {
                cached_light_val
            } else {
                let resolved = rw.per_object_lights.resolve_for_slot(
                    &rw.renderers,
                    head.renderer_slot as usize,
                    need_lightmaps,
                );
                cached_light_slot = head.renderer_slot;
                cached_light_val = resolved;
                resolved
            }
        } else {
            ResolvedObjectLights::default()
        };

        // Compute draw-scoped keyword bits for this draw.
        let mut target_kw_bits = global_kw_bits;
        if let Some(ref sl) = head_lighting {
            if need_lightmaps && (sl.flags & SLOT_LIGHT_HAS_LIGHTMAP) != 0 {
                target_kw_bits |= sl.keyword_bits;
            }
        }
        if is_builtin_forward
            && rw.builtin_lights.screen_shadows
            && (head.flags & ENTRY_FLAG_IS_LIT) != 0
            && (head.flags & ENTRY_FLAG_RECEIVES_SHADOWS) != 0
        {
            target_kw_bits |= KW_BIT_SHADOWS_SCREEN;
        }

        let head_lightmapped = need_lightmaps
            && head_lighting
                .as_ref()
                .is_some_and(|sl| (sl.flags & SLOT_LIGHT_HAS_LIGHTMAP) != 0);
        let head_lm_idx = if head_lightmapped {
            head_lighting.as_ref().map_or(-1, |sl| sl.lightmap_index)
        } else {
            -1
        };
        let head_baked_static_st = head_lighting
            .as_ref()
            .is_some_and(|sl| (sl.flags & SLOT_LIGHT_BAKED_STATIC_ST) != 0);

        let mut draw_mode = 0u32;
        let mut total_tris = head.triangles;
        let mut total_verts = head.vertices;
        let mut batch_len = 1usize;

        let draw_pass = if is_explicit_pass {
            head.explicit_pass
        } else if is_builtin_forward {
            GFX_FORWARD_PASSES
        } else {
            GFX_TAGGED_PASSES
        };

        // -----------------------------------------------------------------
        // Built-in ForwardBase + ForwardAdd path
        // -----------------------------------------------------------------
        if is_builtin_forward {
            let is_lit = (head.flags & ENTRY_FLAG_IS_LIT) != 0;
            let (pixel_fade, vertex_fade) = if is_lit && !rw.builtin_lights.lights.is_empty() {
                rw.builtin_lights
                    .classify_for_slot(&rw.renderers, head.renderer_slot as usize)
            } else {
                rw.builtin_lights.pixel_indices.clear();
                rw.builtin_lights.vertex_indices.clear();
                rw.builtin_lights.spherical_indices.clear();
                (1.0, 1.0)
            };
            let has_vertex = !rw.builtin_lights.vertex_indices.is_empty();
            if has_vertex {
                target_kw_bits |= KW_BIT_VERTEXLIGHT_ON;
            }
            let has_spherical = !rw.builtin_lights.spherical_indices.is_empty();

            let dt = &mut rw.draw_tables[table_id];
            emit_keyword_diff(
                &mut dt.stream_bytes,
                &string_ids.kw_ids,
                &mut current_kw_bits,
                target_kw_bits,
            );
            let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                &head.model
            } else {
                &IDENTITY_MATRIX
            };
            let builtin_sh = if has_spherical {
                Some(compute_builtin_spherical_sh(
                    &rw.builtin_lights,
                    &rw.renderers,
                    head.renderer_slot as usize,
                ))
            } else {
                None
            };
            encode_draw_ex(
                &mut dt.stream_bytes,
                head_mesh,
                head.submesh,
                head_mat,
                draw_pass,
                model,
                &string_ids,
                0, // Built-in RP does not attach per-renderer unity_RenderingLayer
                0,
                0,
                None,
                head_lighting.as_ref(),
                need_lightmaps,
                need_probes,
                need_reflections,
                false,
                if has_vertex {
                    Some((&rw.builtin_lights, pixel_fade, vertex_fade))
                } else {
                    None
                },
                builtin_sh.as_ref(),
            );
            record_draw_stats(
                &mut seg,
                &mut seg_prev_mat,
                &mut seg_prev_pass,
                &mut seg_prev_srp,
                head_mat,
                head.pass_count,
                total_tris,
                total_verts,
                0,
            );

            // Emit ForwardAdd draws for each pixel light reaching this object.
            if is_lit && head.forward_add_pass >= 0 && !rw.builtin_lights.pixel_indices.is_empty() {
                // Restore base-pass draw keywords before ForwardAdd passes.
                emit_keyword_diff(
                    &mut dt.stream_bytes,
                    &string_ids.kw_ids,
                    &mut current_kw_bits,
                    global_kw_bits,
                );
                let pixel_count = rw.builtin_lights.pixel_indices.len();
                for p in 0..pixel_count {
                    let bl_idx = rw.builtin_lights.pixel_indices[p];
                    let bl = &rw.builtin_lights.lights[bl_idx];
                    let scale = if p + 1 == pixel_count {
                        pixel_fade
                    } else {
                        1.0
                    };
                    let kw_id = string_ids
                        .kw_add_light
                        .get(bl.kw_kind as usize)
                        .copied()
                        .unwrap_or(0);
                    let already_global = ((global_kw_bits >> (16 + bl.kw_kind as u32)) & 1) != 0;
                    if kw_id != 0 && !already_global {
                        encode_keyword(&mut dt.stream_bytes, kw_id, true);
                    }
                    encode_builtin_forward_add_draw(
                        &mut dt.stream_bytes,
                        head_mesh,
                        head.submesh,
                        head_mat,
                        head.forward_add_pass,
                        model,
                        bl,
                        scale,
                        &string_ids,
                    );
                    if kw_id != 0 && !already_global {
                        encode_keyword(&mut dt.stream_bytes, kw_id, false);
                    }
                    // Each ForwardAdd light pass uses a distinct pass/light state (matches `RenderStats.NextDrawLight`).
                    seg_prev_pass = i32::MIN + 1;
                    record_draw_stats(
                        &mut seg,
                        &mut seg_prev_mat,
                        &mut seg_prev_pass,
                        &mut seg_prev_srp,
                        head_mat,
                        1,
                        head.triangles,
                        head.vertices,
                        0,
                    );
                    // Force the next ForwardBase draw on the same material to count a SetPass change.
                    seg_prev_pass = i32::MIN + 1;
                }
            }

            if head_mat != last_used_mat {
                dt.used_materials.push(head_mat);
                last_used_mat = head_mat;
            }
            if head_mesh != last_used_mesh {
                dt.used_meshes.push(head_mesh);
                last_used_mesh = head_mesh;
            }
            if head.pass_count > 0 {
                dt.mark_used_mat_slot(head.material_slot);
            }
            i += 1;
            continue;
        }

        // -----------------------------------------------------------------
        // Path 1: Coalesce consecutive contiguous static-batched draws.
        // -----------------------------------------------------------------
        let can_static_head = allow_static_coalesce
            && head.sb_index_count > 0
            && i + 1 < key_count
            && (!head_lightmapped || head_baked_static_st);
        if can_static_head {
            let mut batch_count = head.sb_index_count;
            let batch_start = head.sb_index_start;
            for j in (i + 1)..key_count {
                let nk = rw.draw_tables[table_id].sort_keys[j];
                if nk.index < 0 {
                    break;
                }
                let next = rw.draw_tables[table_id].entries[nk.index as usize];
                if next.material_handle != head_mat
                    || next.mesh_handle != head_mesh
                    || next.sb_index_count == 0
                    || next.sb_index_start != batch_start + batch_count
                    || next.rendering_layer_mask != head_rlm
                    || next.static_batch_root_id != head.static_batch_root_id
                    || (is_explicit_pass && next.explicit_pass != head.explicit_pass)
                {
                    break;
                }
                let next_lighting = rw.draw_tables[table_id]
                    .slot_lighting_for_entry(&next)
                    .copied();
                if !lighting_compatible_for_batch(
                    head_lighting.as_ref(),
                    next_lighting.as_ref(),
                    need_lightmaps,
                    need_probes,
                    need_reflections,
                    true,
                ) {
                    break;
                }
                if need_per_obj_lights {
                    let next_lights = if next.renderer_slot == cached_light_slot {
                        cached_light_val
                    } else {
                        let r = rw.per_object_lights.resolve_for_slot(
                            &rw.renderers,
                            next.renderer_slot as usize,
                            need_lightmaps,
                        );
                        cached_light_slot = next.renderer_slot;
                        cached_light_val = r;
                        r
                    };
                    if !head_obj_lights.same_bits(&next_lights) {
                        break;
                    }
                }
                batch_count += next.sb_index_count;
                total_tris += next.triangles;
                total_verts += next.vertices;
                batch_len += 1;
            }
            if batch_len >= 2 {
                let dt = &mut rw.draw_tables[table_id];
                emit_keyword_diff(
                    &mut dt.stream_bytes,
                    &string_ids.kw_ids,
                    &mut current_kw_bits,
                    target_kw_bits,
                );
                encode_draw_index_range(&mut dt.stream_bytes, batch_start, batch_count, 0);
                let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                    &head.model
                } else {
                    &IDENTITY_MATRIX
                };
                encode_draw_ex(
                    &mut dt.stream_bytes,
                    head_mesh,
                    head.submesh,
                    head_mat,
                    draw_pass,
                    model,
                    &string_ids,
                    head_rlm,
                    default_rlm,
                    rlm_str_id,
                    if need_per_obj_lights {
                        Some(&head_obj_lights)
                    } else {
                        None
                    },
                    head_lighting.as_ref(),
                    need_lightmaps,
                    need_probes,
                    need_reflections,
                    false,
                    None,
                    None,
                );
            }
        }

        // -----------------------------------------------------------------
        // Path 2: Auto-instance consecutive compatible non-static-batched MeshRenderers.
        // -----------------------------------------------------------------
        if batch_len == 1
            && allow_auto_inst
            && (head.flags & ENTRY_FLAG_IS_STATIC_BATCHED) == 0
            && head.sb_index_count == 0
            && (head.flags & ENTRY_FLAG_AUTO_INSTANCING) != 0
            && i + 1 < key_count
        {
            let max_end = key_count.min(i + MAX_GPU_INSTANCES_PER_BATCH);
            if head_lightmapped {
                rw.draw_tables[table_id].instanced_lm_st_scratch.clear();
                let st = head_lighting
                    .as_ref()
                    .map_or(DEFAULT_TEX_ST, |sl| sl.lightmap_st);
                rw.draw_tables[table_id].instanced_lm_st_scratch.push(st);
            }
            for j in (i + 1)..max_end {
                let nk = rw.draw_tables[table_id].sort_keys[j];
                if nk.index < 0 {
                    break;
                }
                let next = rw.draw_tables[table_id].entries[nk.index as usize];
                if next.material_handle != head_mat
                    || next.mesh_handle != head_mesh
                    || next.submesh != head.submesh
                    || (next.flags & ENTRY_FLAG_IS_STATIC_BATCHED) != 0
                    || next.sb_index_count != 0
                    || (((nk.state_mat >> 32) & 1) != 0) != head_mirrored
                    || next.rendering_layer_mask != head_rlm
                    || (is_explicit_pass && next.explicit_pass != head.explicit_pass)
                {
                    break;
                }
                let next_lighting = rw.draw_tables[table_id]
                    .slot_lighting_for_entry(&next)
                    .copied();
                if !lighting_compatible_for_batch(
                    head_lighting.as_ref(),
                    next_lighting.as_ref(),
                    need_lightmaps,
                    need_probes,
                    need_reflections,
                    false,
                ) {
                    break;
                }
                if need_per_obj_lights {
                    let next_lights = if next.renderer_slot == cached_light_slot {
                        cached_light_val
                    } else {
                        let r = rw.per_object_lights.resolve_for_slot(
                            &rw.renderers,
                            next.renderer_slot as usize,
                            need_lightmaps,
                        );
                        cached_light_slot = next.renderer_slot;
                        cached_light_val = r;
                        r
                    };
                    if !head_obj_lights.same_bits(&next_lights) {
                        break;
                    }
                }
                if head_lightmapped {
                    let st = next_lighting
                        .as_ref()
                        .map_or(DEFAULT_TEX_ST, |sl| sl.lightmap_st);
                    rw.draw_tables[table_id].instanced_lm_st_scratch.push(st);
                }
                total_tris += next.triangles;
                total_verts += next.vertices;
                batch_len += 1;
            }
            if batch_len >= 2 {
                draw_mode = 1;
                let dt = &mut rw.draw_tables[table_id];
                emit_keyword_diff(
                    &mut dt.stream_bytes,
                    &string_ids.kw_ids,
                    &mut current_kw_bits,
                    target_kw_bits,
                );
                let lm_sts = if head_lightmapped && head_lm_idx >= 0 {
                    dt.instanced_lm_st_scratch.as_slice()
                } else {
                    &[]
                };
                encode_instanced_batch_models(
                    &mut dt.stream_bytes,
                    &dt.entries,
                    &dt.sort_keys[i..i + batch_len],
                    lm_sts,
                );
                let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                    &head.model
                } else {
                    &IDENTITY_MATRIX
                };
                encode_draw_ex(
                    &mut dt.stream_bytes,
                    head_mesh,
                    head.submesh,
                    head_mat,
                    draw_pass,
                    model,
                    &string_ids,
                    head_rlm,
                    default_rlm,
                    rlm_str_id,
                    if need_per_obj_lights {
                        Some(&head_obj_lights)
                    } else {
                        None
                    },
                    head_lighting.as_ref(),
                    need_lightmaps,
                    need_probes,
                    need_reflections,
                    false,
                    None,
                    None,
                );
            }
        }

        // -----------------------------------------------------------------
        // Path 3: Single draw.
        // -----------------------------------------------------------------
        if batch_len == 1 {
            let dt = &mut rw.draw_tables[table_id];
            emit_keyword_diff(
                &mut dt.stream_bytes,
                &string_ids.kw_ids,
                &mut current_kw_bits,
                target_kw_bits,
            );
            let model = if (head.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
                &head.model
            } else {
                &IDENTITY_MATRIX
            };
            encode_draw_ex(
                &mut dt.stream_bytes,
                head_mesh,
                head.submesh,
                head_mat,
                draw_pass,
                model,
                &string_ids,
                head_rlm,
                default_rlm,
                rlm_str_id,
                if need_per_obj_lights {
                    Some(&head_obj_lights)
                } else {
                    None
                },
                head_lighting.as_ref(),
                need_lightmaps,
                need_probes,
                need_reflections,
                false,
                None,
                None,
            );
        }

        let dt = &mut rw.draw_tables[table_id];
        // Deduplicate emitted handles for `GfxStream` pending sets and profiler tracking.
        if head_mat != last_used_mat {
            dt.used_materials.push(head_mat);
            last_used_mat = head_mat;
        }
        if head_mesh != last_used_mesh {
            dt.used_meshes.push(head_mesh);
            last_used_mesh = head_mesh;
        }
        if head.pass_count > 0 {
            dt.mark_used_mat_slot(head.material_slot);
        }

        // Exact RenderStats tracking matching `RenderStats.DrawFast`.
        let srp_key = if srp_set_pass {
            mix_srp_set_pass_key(key.variant_key, head_mirrored, draw_mode)
        } else {
            0
        };
        record_draw_stats(
            &mut seg,
            &mut seg_prev_mat,
            &mut seg_prev_pass,
            &mut seg_prev_srp,
            head_mat,
            head.pass_count,
            total_tris,
            total_verts,
            srp_key,
        );

        i += batch_len;
    }

    let dt = &mut rw.draw_tables[table_id];
    if seg_open {
        emit_keyword_diff(
            &mut dt.stream_bytes,
            &string_ids.kw_ids,
            &mut current_kw_bits,
            global_kw_bits,
        );
        seg.byte_len = (dt.stream_bytes.len() as u32) - seg.byte_offset;
        dt.segments.push(seg);
    }

    // Direct Rust-to-Rust submission when requested, pure-native, and a direct sink is registered!
    let mut submitted_direct = 0u32;
    if params.direct_submit != 0
        && dt.segments.len() == 1
        && dt.segments[0].fallback_index < 0
        && !dt.stream_bytes.is_empty()
        && try_submit_direct_stream(&dt.stream_bytes)
    {
        submitted_direct = 1;
    }

    out.emitted_direct = 1;
    out.submitted_direct = submitted_direct;
    out.stream_bytes_len = dt.stream_bytes.len() as u32;
    out.stream_bytes_ptr = dt.stream_bytes.as_ptr();
    out.segment_count = dt.segments.len() as u32;
    out.segments_ptr = dt.segments.as_ptr();
    out.used_materials_count = dt.used_materials.len() as u32;
    out.used_materials_ptr = dt.used_materials.as_ptr();
    out.used_meshes_count = dt.used_meshes.len() as u32;
    out.used_meshes_ptr = dt.used_meshes.as_ptr();
    out.used_mat_slots_count = dt.used_mat_slots.len() as u32;
    out.used_mat_slots_ptr = dt.used_mat_slots.as_ptr();
    out.next_sequence = next_sequence;
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn record_draw_stats(
    seg: &mut NativeEmitSegment,
    seg_prev_mat: &mut u64,
    seg_prev_pass: &mut i32,
    seg_prev_srp: &mut u64,
    head_mat: u64,
    passes: i32,
    total_tris: i64,
    total_verts: i64,
    srp_key: u64,
) {
    seg.draw_commands += 1;
    if passes > 0 {
        let p64 = passes as i64;
        if total_tris > 0 {
            seg.triangles += total_tris * p64;
        }
        if total_verts > 0 {
            seg.vertices += total_verts * p64;
        }
        seg.draws += p64;
        if seg.first_pass_count == 0 {
            seg.first_material = head_mat;
            seg.first_pass_count = passes;
            seg.first_srp_key = srp_key;
            if passes > 1 {
                *seg_prev_mat = head_mat;
                *seg_prev_pass = i32::MIN + 1; // SeveralPasses
                *seg_prev_srp = 0;
            } else {
                *seg_prev_mat = head_mat;
                *seg_prev_pass = GFX_TAGGED_PASSES;
                *seg_prev_srp = srp_key;
            }
        } else if passes > 1 {
            seg.internal_set_passes += p64;
            *seg_prev_mat = head_mat;
            *seg_prev_pass = i32::MIN + 1;
            *seg_prev_srp = 0;
        } else {
            let same_mat = head_mat == *seg_prev_mat
                && GFX_TAGGED_PASSES == *seg_prev_pass
                && (srp_key == 0 || srp_key == *seg_prev_srp);
            let same_srp =
                srp_key != 0 && srp_key == *seg_prev_srp && GFX_TAGGED_PASSES == *seg_prev_pass;
            if same_mat {
                // no SetPass change
            } else if same_srp {
                *seg_prev_mat = head_mat;
            } else {
                seg.internal_set_passes += 1;
                *seg_prev_mat = head_mat;
                *seg_prev_pass = GFX_TAGGED_PASSES;
                *seg_prev_srp = srp_key;
            }
        }
        seg.last_material = *seg_prev_mat;
        seg.last_pass_count = if *seg_prev_pass == i32::MIN + 1 { 2 } else { 1 };
        seg.last_srp_key = *seg_prev_srp;
    }
}

#[inline]
fn lighting_compatible_for_batch(
    head: Option<&NativeSlotLighting>,
    next: Option<&NativeSlotLighting>,
    need_lightmaps: bool,
    need_probes: bool,
    need_reflections: bool,
    static_batch: bool,
) -> bool {
    match (head, next) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            if need_lightmaps {
                let la = (a.flags & SLOT_LIGHT_HAS_LIGHTMAP) != 0;
                let lb = (b.flags & SLOT_LIGHT_HAS_LIGHTMAP) != 0;
                if la != lb {
                    return false;
                }
                if la {
                    if a.lightmap_index != b.lightmap_index
                        || a.keyword_bits != b.keyword_bits
                        || a.lightmap_color != b.lightmap_color
                        || a.lightmap_dir != b.lightmap_dir
                        || a.shadow_mask != b.shadow_mask
                    {
                        return false;
                    }
                    if static_batch && (b.flags & SLOT_LIGHT_BAKED_STATIC_ST) == 0 {
                        return false;
                    }
                }
            }
            if need_probes && !a.same_sh_and_occlusion(b) {
                return false;
            }
            if need_reflections && !a.same_reflection(b) {
                return false;
            }
            true
        }
        (Some(a), None) | (None, Some(a)) => {
            if need_lightmaps && (a.flags & SLOT_LIGHT_HAS_LIGHTMAP) != 0 {
                return false;
            }
            if need_probes
                && (a.flags & (SLOT_LIGHT_HAS_SH | SLOT_LIGHT_ZERO_SH | SLOT_LIGHT_HAS_OCCLUSION))
                    != 0
            {
                return false;
            }
            if need_reflections && (a.flags & SLOT_LIGHT_HAS_REFLECTION) != 0 {
                return false;
            }
            true
        }
    }
}

/// Computes `RenderSettings.ambientProbe` + spherical lights SH constants for Built-in ForwardBase,
/// matching `ForwardLights.WithSphericalLights` + `SphericalHarmonicsL2.AddDirectionalLight` +
/// `SphericalHarmonicsL2.ShaderConstants` bit-for-bit.
fn compute_builtin_spherical_sh(
    store: &BuiltinLightStore,
    renderers: &RendererTable,
    slot: usize,
) -> [[f32; 4]; 7] {
    const SH_C0: f32 = 0.282094806432724;
    const SH_C1: f32 = 0.48860251903533936;
    const SH_C2: f32 = 1.0925484895706177;
    const SH_C2Z: f32 = 0.946174681186676;
    const SH_C2Z_OFFSET: f32 = -0.3333333432674408;
    const SH_C2XY: f32 = 0.5462742447853088;
    // pi * 16 / 17 in single precision (matches `SphericalHarmonicsL2.DirectionalIrradianceScale`).
    const DIR_IRRADIANCE_SCALE: f32 = 2.9567930698394775;
    const NORM: [f32; 9] = [
        0.2820947766304016,
        -0.3257349729537964,
        0.3257349729537964,
        -0.3257349729537964,
        0.27313709259033203,
        -0.27313709259033203,
        0.07884789258241653,
        -0.27313709259033203,
        0.13656854629516602,
    ];

    let mut sh = store.ambient_sh;
    let center = [
        renderers.world_cx[slot],
        renderers.world_cy[slot],
        renderers.world_cz[slot],
    ];
    let mut coeffs = [[0.0f32; 9]; 3];
    for &(l_idx, share) in &store.spherical_indices {
        let bl = &store.lights[l_idx];
        let (dir, atten) = if bl.prepared.light_type == LIGHT_TYPE_DIRECTIONAL {
            ([-bl.forward[0], -bl.forward[1], -bl.forward[2]], 1.0f32)
        } else {
            let dx = bl.prepared.position[0] - center[0];
            let dy = bl.prepared.position[1] - center[1];
            let dz = bl.prepared.position[2] - center[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            let len = d2.sqrt();
            let dir = if d2 > 1e-12 {
                [dx / len, dy / len, dz / len]
            } else {
                [0.0, 1.0, 0.0]
            };
            let d = len / bl.range.max(1e-4);
            let a = 1.0 / (1.0 + 25.0 * d * d);
            (dir, a)
        };
        // `ForwardLights.WithSphericalLights` calls `AddDirectionalLight(dir, c * atten, 0.5f)`,
        // where `scale = intensity * 2f = 1f`.
        let scale = share * atten;
        let col = [
            bl.color[0] * scale * DIR_IRRADIANCE_SCALE,
            bl.color[1] * scale * DIR_IRRADIANCE_SCALE,
            bl.color[2] * scale * DIR_IRRADIANCE_SCALE,
        ];
        let (x, y, z) = (dir[0], dir[1], dir[2]);
        let basis = [
            SH_C0,
            -y * SH_C1,
            z * SH_C1,
            -x * SH_C1,
            (x * y) * SH_C2,
            -(y * z) * SH_C2,
            (z * z + SH_C2Z_OFFSET) * SH_C2Z,
            -(x * z) * SH_C2,
            (x * x - y * y) * SH_C2XY,
        ];
        for ch in 0..3 {
            let c = col[ch];
            for b in 0..9 {
                coeffs[ch][b] += c * (basis[b] * NORM[b]);
            }
        }
    }
    // Fold accumulated L0/L1/L2 coefficients into Unity's `ShaderConstants` layout (`SHA`, `SHB`, `SHC`).
    for ch in 0..3 {
        sh[ch][0] += coeffs[ch][3];
        sh[ch][1] += coeffs[ch][1];
        sh[ch][2] += coeffs[ch][2];
        sh[ch][3] += coeffs[ch][0] - coeffs[ch][6];
        sh[3 + ch][0] += coeffs[ch][4];
        sh[3 + ch][1] += coeffs[ch][5];
        sh[3 + ch][2] += 3.0 * coeffs[ch][6];
        sh[3 + ch][3] += coeffs[ch][7];
        sh[6][ch] += coeffs[ch][8];
    }
    sh
}

/// Culls one shadow split, refreshes cached `TransformWorld` matrices, collects native sort keys,
/// and when pure-native immediately sorts, coalesces, and encodes (or direct-submits) binary
/// `GfxStream` commands.
pub unsafe fn cull_and_emit_shadow_split(
    rw: &mut RenderWorld,
    table_id: u32,
    cull_params: &ShadowSplitCullParams,
    emit_params: &NativeShadowEmitParams,
) -> NativeShadowEmitResult {
    let mut out = NativeShadowEmitResult {
        next_sequence: emit_params.sequence_start,
        ..Default::default()
    };

    let t_idx = (table_id as usize).min(MAX_DRAW_TABLES - 1);
    if t_idx >= rw.draw_tables.len() {
        rw.draw_tables.resize_with(t_idx + 1, DrawTable::default);
    }

    let live_cap = rw.renderers.flags.len().max(1);
    let (mut vis, mut new_vis) = {
        let dt = &mut rw.draw_tables[t_idx];
        (
            std::mem::take(&mut dt.vis_scratch),
            std::mem::take(&mut dt.new_vis_scratch),
        )
    };
    if vis.len() < live_cap {
        vis.resize(live_cap, 0);
    }
    if new_vis.len() < live_cap {
        new_vis.resize(live_cap, 0);
    }

    let counts = culling::cull_shadow_split(rw, cull_params, &mut vis, &mut new_vis);

    let vis_count = counts.visible_count as usize;
    let new_count = counts.newly_visible_count as usize;
    {
        let dt = &mut rw.draw_tables[t_idx];
        dt.vis_scratch = vis;
        dt.new_vis_scratch = new_vis;

        out.vis_count = vis_count as u32;
        out.newly_visible_count = new_count as u32;
        out.vis_ptr = dt.vis_scratch.as_ptr();
        out.newly_visible_ptr = dt.new_vis_scratch.as_ptr();

        dt.uncached_scratch.clear();
        dt.fallback_scratch.clear();
        dt.sort_keys.clear();
        dt.fallback_group_levels.clear();
    }

    // When any renderer became newly visible, caller must deliver `OnBecameVisible` callbacks
    // before reading transforms/materials (callbacks may mutate transforms or trigger nested renders).
    if new_count > 0 || vis_count == 0 {
        return out;
    }

    let stamp = emit_params.stamp;
    let range_low = emit_params.range_low;
    let range_high = emit_params.range_high;
    let use_queue = emit_params.use_queue != 0;
    let all_sort_layers = emit_params.all_sorting_layers != 0;
    let sort_layer_min = emit_params.sorting_layer_min as i32;
    let sort_layer_max = emit_params.sorting_layer_max as i32;
    let transform_measured = cull_params.transform_measured != 0;
    let seq_base = emit_params.sequence_start;
    const SLOT_SEQ_STRIDE: i64 = 1 << 16;
    const ZERO_DIST_KEY: u32 = 0x8000_0000;

    if !all_sort_layers && !rw.sorting_groups.is_empty() {
        rw.sorting_groups
            .prepare_for_camera([0.0; 3], [0.0, 0.0, 1.0], 0, transform_measured);
    }

    {
        let renderers = &rw.renderers;
        let sorting_groups = &rw.sorting_groups;
        let dt = &mut rw.draw_tables[t_idx];

        for idx in 0..vis_count {
            let slot = dt.vis_scratch[idx] as usize;
            if !all_sort_layers && slot < renderers.sorting_layer_values.len() {
                let own_layer = renderers.sorting_layer_values[slot] as i32;
                let gslot = renderers
                    .sorting_group_slots
                    .get(slot)
                    .copied()
                    .unwrap_or(-1);
                let eff_layer = sorting_groups.outermost_layer_value(gslot, own_layer);
                if eff_layer < sort_layer_min || eff_layer > sort_layer_max {
                    continue;
                }
            }
            if slot >= dt.slots.len() || dt.slots[slot].stamp != stamp {
                dt.uncached_scratch.push(slot as u32);
                continue;
            }
            match dt.slots[slot].kind {
                DRAW_SLOT_NATIVE => {
                    // SAFETY: `refresh_slot_transform` validates header released/count/alive flags.
                    if !unsafe { dt.refresh_slot_transform(slot, transform_measured) } {
                        dt.uncached_scratch.push(slot as u32);
                        continue;
                    }
                    let meta = dt.slots[slot];
                    let start = meta.first_entry as usize;
                    let end = start + meta.entry_count as usize;
                    let slot_seq = seq_base + (idx as i64) * SLOT_SEQ_STRIDE;
                    let mut entry_seq = 0i64;
                    for di in start..end {
                        let e = &dt.entries[di];
                        if e.queue >= range_low && e.queue <= range_high {
                            let seq = slot_seq + entry_seq;
                            entry_seq += 1;
                            let qk = if use_queue { e.queue_key } else { 0x8000_0000 };
                            dt.sort_keys.push(NativeSortKey {
                                high_key: e.high_key,
                                queue_dist: ((qk as u64) << 32) | (ZERO_DIST_KEY as u64),
                                variant_key: e.variant_key,
                                state_mat: e.state_mat,
                                mesh: e.mesh_handle,
                                sequence: seq,
                                shader_id: e.shader_id_key,
                                submesh_or_index_start: e.submesh_or_index_start,
                                index: di as i32,
                                renderer_priority: e.renderer_priority,
                                distance: 0.0,
                                group_level_start: 0,
                                queue: e.queue,
                                sorting_layer: e.sorting_layer,
                                sorting_order: e.sorting_order,
                                group_level_count: 0,
                                _pad0: 0,
                            });
                        }
                    }
                }
                DRAW_SLOT_SKIP => {}
                DRAW_SLOT_FALLBACK => {
                    dt.fallback_scratch.push(slot as u32);
                }
                _ => {
                    dt.uncached_scratch.push(slot as u32);
                }
            }
        }

        out.uncached_count = dt.uncached_scratch.len() as u32;
        out.uncached_ptr = dt.uncached_scratch.as_ptr();
        out.fallback_count = dt.fallback_scratch.len() as u32;
        out.fallback_ptr = dt.fallback_scratch.as_ptr();
        out.native_key_count = dt.sort_keys.len() as u32;
        out.next_sequence = seq_base + (vis_count as i64) * SLOT_SEQ_STRIDE;
    }

    if emit_params.can_direct_emit != 0
        && rw.draw_tables[t_idx].uncached_scratch.is_empty()
        && rw.draw_tables[t_idx].fallback_scratch.is_empty()
    {
        let next_seq = out.next_sequence;
        emit_sorted_segments(rw, t_idx, emit_params, next_seq, &mut out);
    }

    out
}

/// Filters camera-visible `RenderWorld` slots for a non-shadow 3D or Built-in RP pass, refreshes
/// moving `TransformWorld` matrices, evaluates `SortingGroup` hierarchies, computes exact and
/// quantized distances under `TransparencySortMode`, collects native sort keys, and when
/// pure-native immediately sorts, coalesces, and encodes (or direct-submits) binary `GfxStream`
/// commands.
pub unsafe fn collect_and_emit_visible(
    rw: &mut RenderWorld,
    table_id: u32,
    visible_slots: &[u32],
    params: &NativeVisibleEmitParams,
) -> NativeShadowEmitResult {
    let mut out = NativeShadowEmitResult {
        next_sequence: params.sequence_start,
        ..Default::default()
    };

    let t_idx = (table_id as usize).min(MAX_DRAW_TABLES - 1);
    if t_idx >= rw.draw_tables.len() {
        rw.draw_tables.resize_with(t_idx + 1, DrawTable::default);
    }

    let transform_measured = params.transform_measured != 0;
    let bounds_measured = params.bounds_measured != 0;
    let axis_mode = params.distance_axis_mode;
    let cam_pos = params.cam_pos;
    let cam_axis = params.cam_axis;

    // Prepare active `SortingGroup` world positions, distances, and outermost-first chains once.
    if !rw.sorting_groups.is_empty() {
        rw.sorting_groups
            .prepare_for_camera(cam_pos, cam_axis, axis_mode, transform_measured);
    }

    let stamp = params.stamp;
    let layer_mask = params.layer_mask;
    let rlm_mask = params.rendering_layer_mask;
    let exclude_motion = params.exclude_motion_object != 0;
    let range_low = params.range_low;
    let range_high = params.range_high;
    let criteria = params.sorting_criteria;
    let use_queue = params.use_queue != 0;
    let use_ftb = params.use_front_to_back != 0;
    let use_btf = (criteria & SORT_CRITERIA_BACK_TO_FRONT) != 0;
    let is_builtin_sort = (criteria & SORT_MODE_BUILTIN_CAMERA) != 0;
    let need_distance = use_ftb || use_btf || is_builtin_sort;
    let all_sort_layers = params.all_sorting_layers != 0;
    let sort_layer_min = params.sorting_layer_min as i32;
    let sort_layer_max = params.sorting_layer_max as i32;
    let strip_bits = params.strip_slot_bits != 0;
    let seq_base = params.sequence_start;
    const SLOT_SEQ_STRIDE: i64 = 1 << 16;
    const ZERO_DIST_KEY: u32 = 0x8000_0000;

    {
        let renderers = &mut rw.renderers;
        let sorting_groups = &rw.sorting_groups;
        let dt = &mut rw.draw_tables[t_idx];
        dt.uncached_scratch.clear();
        dt.fallback_scratch.clear();
        dt.sort_keys.clear();
        dt.fallback_group_levels.clear();

        let r_len = renderers.flags.len();
        let has_groups = !sorting_groups.is_empty();

        for (vis_idx, &raw) in visible_slots.iter().enumerate() {
            let raw_slot = if strip_bits {
                raw & BUILTIN_SLOT_MASK
            } else {
                raw
            };
            let slot = raw_slot as usize;
            if slot >= r_len {
                continue;
            }
            let flags = renderers.flags[slot];
            if (flags & RENDERER_FLAG_ALIVE) == 0 {
                continue;
            }
            if renderers.shadow_modes[slot] == SHADOW_CASTING_SHADOWS_ONLY {
                continue;
            }
            let layer = renderers.layers[slot];
            if (layer_mask & (1u32 << (layer & 31))) == 0 {
                continue;
            }
            if (rlm_mask & renderers.rendering_layer_masks[slot]) == 0 {
                continue;
            }
            if exclude_motion && (flags & RENDERER_FLAG_MOTION_OBJECT) != 0 {
                continue;
            }
            let gslot = if has_groups {
                renderers
                    .sorting_group_slots
                    .get(slot)
                    .copied()
                    .unwrap_or(-1)
            } else {
                -1
            };
            if !all_sort_layers {
                let own_layer = renderers.sorting_layer_values[slot] as i32;
                let eff_layer = sorting_groups.outermost_layer_value(gslot, own_layer);
                if eff_layer < sort_layer_min || eff_layer > sort_layer_max {
                    continue;
                }
            }
            if slot >= dt.slots.len() || dt.slots[slot].stamp != stamp {
                dt.uncached_scratch.push(raw_slot);
                continue;
            }
            match dt.slots[slot].kind {
                DRAW_SLOT_NATIVE => {
                    // SAFETY: `refresh_slot_transform` validates header released/count/alive flags.
                    if !unsafe { dt.refresh_slot_transform(slot, transform_measured) } {
                        dt.uncached_scratch.push(raw_slot);
                        continue;
                    }
                    let (exact_dist, dist_key) = if need_distance {
                        let center = if (renderers.flags[slot] & RENDERER_FLAG_BOUNDS_DIRTY) != 0 {
                            renderers
                                .get_world_bounds(raw_slot, transform_measured, bounds_measured)
                                .map_or(
                                    [
                                        renderers.world_cx[slot],
                                        renderers.world_cy[slot],
                                        renderers.world_cz[slot],
                                    ],
                                    |(c, _)| c,
                                )
                        } else {
                            [
                                renderers.world_cx[slot],
                                renderers.world_cy[slot],
                                renderers.world_cz[slot],
                            ]
                        };
                        let dx = center[0] - cam_pos[0];
                        let dy = center[1] - cam_pos[1];
                        let dz = center[2] - cam_pos[2];
                        let dist = if axis_mode != 0 {
                            dx * cam_axis[0] + dy * cam_axis[1] + dz * cam_axis[2]
                        } else {
                            dx * dx + dy * dy + dz * dz
                        };
                        let dk = if use_ftb {
                            (quantize_opaque_distance(dist) as u32) ^ 0x8000_0000
                        } else {
                            ZERO_DIST_KEY
                        };
                        (dist, dk)
                    } else {
                        (0.0, ZERO_DIST_KEY)
                    };
                    let (gl_start, gl_count) = if has_groups && gslot >= 0 {
                        sorting_groups.level_range(gslot)
                    } else {
                        (0, 0)
                    };
                    let meta = dt.slots[slot];
                    let start = meta.first_entry as usize;
                    let end = start + meta.entry_count as usize;
                    let slot_seq = seq_base + (vis_idx as i64) * SLOT_SEQ_STRIDE;
                    let mut entry_seq = 0i64;
                    for di in start..end {
                        let e = &dt.entries[di];
                        if e.queue >= range_low && e.queue <= range_high {
                            let seq = slot_seq + entry_seq;
                            entry_seq += 1;
                            let qk = if use_queue { e.queue_key } else { 0x8000_0000 };
                            dt.sort_keys.push(NativeSortKey {
                                high_key: e.high_key,
                                queue_dist: ((qk as u64) << 32) | (dist_key as u64),
                                variant_key: e.variant_key,
                                state_mat: e.state_mat,
                                mesh: e.mesh_handle,
                                sequence: seq,
                                shader_id: e.shader_id_key,
                                submesh_or_index_start: e.submesh_or_index_start,
                                index: di as i32,
                                renderer_priority: e.renderer_priority,
                                distance: exact_dist,
                                group_level_start: gl_start,
                                queue: e.queue,
                                sorting_layer: e.sorting_layer,
                                sorting_order: e.sorting_order,
                                group_level_count: gl_count,
                                _pad0: 0,
                            });
                        }
                    }
                }
                DRAW_SLOT_SKIP => {}
                DRAW_SLOT_FALLBACK => {
                    dt.fallback_scratch.push(raw_slot);
                }
                _ => {
                    dt.uncached_scratch.push(raw_slot);
                }
            }
        }

        out.vis_count = visible_slots.len() as u32;
        out.uncached_count = dt.uncached_scratch.len() as u32;
        out.uncached_ptr = dt.uncached_scratch.as_ptr();
        out.fallback_count = dt.fallback_scratch.len() as u32;
        out.fallback_ptr = dt.fallback_scratch.as_ptr();
        out.native_key_count = dt.sort_keys.len() as u32;
        out.next_sequence = seq_base + (visible_slots.len() as i64) * SLOT_SEQ_STRIDE;
    }

    if params.can_direct_emit != 0
        && rw.draw_tables[t_idx].uncached_scratch.is_empty()
        && rw.draw_tables[t_idx].fallback_scratch.is_empty()
    {
        let next_seq = out.next_sequence;
        let emit_params = NativeShadowEmitParams {
            sequence_start: next_seq,
            stamp: params.stamp,
            range_low: params.range_low,
            range_high: params.range_high,
            sorting_criteria: params.sorting_criteria,
            per_object_data: params.per_object_data,
            global_keyword_bits: params.global_keyword_bits,
            default_rendering_layer_mask: params.default_rendering_layer_mask,
            rendering_layer_str_id: params.rendering_layer_str_id,
            use_queue: params.use_queue,
            optimize_state: params.optimize_state,
            allow_auto_instancing: params.allow_auto_instancing,
            srp_batcher_set_pass: params.srp_batcher_set_pass,
            can_direct_emit: params.can_direct_emit,
            pass_mode: params.pass_mode,
            direct_submit: params.direct_submit,
            all_sorting_layers: params.all_sorting_layers,
            sorting_layer_min: params.sorting_layer_min,
            sorting_layer_max: params.sorting_layer_max,
            is_shadows: 0,
            _pad0: [0; 3],
        };
        emit_sorted_segments(rw, t_idx, &emit_params, next_seq, &mut out);
    }

    out
}

/// Appends optional managed fallback sort keys (and optional fallback `NativeSortLevel`s) to the
/// active native `sort_keys`, sorts the combined draw list natively, and emits pre-encoded
/// `GfxStream` segments interleaved with fallback indices.
pub fn sort_and_emit_mixed(
    rw: &mut RenderWorld,
    table_id: u32,
    emit_params: &NativeShadowEmitParams,
    fallback_keys: &[NativeSortKey],
    fallback_group_levels: &[NativeSortLevel],
) -> NativeShadowEmitResult {
    let t_idx = (table_id as usize).min(MAX_DRAW_TABLES - 1);
    if t_idx >= rw.draw_tables.len() {
        rw.draw_tables.resize_with(t_idx + 1, DrawTable::default);
    }
    let key_count = {
        let base_levels = &rw.sorting_groups.levels;
        let dt = &mut rw.draw_tables[t_idx];
        if !fallback_group_levels.is_empty() {
            dt.fallback_group_levels.clear();
            dt.fallback_group_levels.extend_from_slice(base_levels);
            let fb_offset = dt.fallback_group_levels.len() as u32;
            dt.fallback_group_levels
                .extend_from_slice(fallback_group_levels);
            for k in fallback_keys {
                let mut adjusted = *k;
                if adjusted.group_level_count > 0 {
                    adjusted.group_level_start = adjusted.group_level_start.wrapping_add(fb_offset);
                }
                dt.sort_keys.push(adjusted);
            }
        } else if !fallback_keys.is_empty() {
            dt.sort_keys.extend_from_slice(fallback_keys);
        }
        dt.sort_keys.len() as u32
    };
    let mut out = NativeShadowEmitResult {
        native_key_count: key_count,
        next_sequence: emit_params.sequence_start,
        ..Default::default()
    };
    emit_sorted_segments(rw, t_idx, emit_params, emit_params.sequence_start, &mut out);
    out
}

// ---------------------------------------------------------------------------
// Low-level math & binary `GfxStream` encoders
// ---------------------------------------------------------------------------

#[inline]
pub(crate) fn quantize_opaque_distance(d: f32) -> i32 {
    if d.is_nan() {
        i32::MIN
    } else if d <= 0.0 {
        0
    } else {
        (d.to_bits() as i32) >> 25
    }
}

#[inline]
fn determinant3(m: &[f32; 16]) -> f32 {
    m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2])
        + m[8] * (m[1] * m[6] - m[5] * m[2])
}

#[inline]
fn mix_srp_set_pass_key(variant_key: u64, winding_flip: bool, draw_mode: u32) -> u64 {
    if variant_key == 0 {
        return 0;
    }
    let mix = ((draw_mode << 1) | u32::from(winding_flip)) as u64;
    let h = (variant_key ^ mix).wrapping_mul(1_099_511_628_211);
    if h == 0 { 1 } else { h }
}

#[inline]
fn encode_keyword(buf: &mut Vec<u8>, str_id: u32, enabled: bool) {
    if str_id == 0 {
        return;
    }
    let mut raw = [0u8; 6];
    raw[0] = GFX_OP_KEYWORD;
    raw[1..5].copy_from_slice(&str_id.to_le_bytes());
    raw[5] = u8::from(enabled);
    buf.extend_from_slice(&raw);
}

#[inline]
fn emit_keyword_diff(buf: &mut Vec<u8>, kw_ids: &[u32; 9], current: &mut u32, target: u32) {
    let mut diff = *current ^ target;
    if diff == 0 {
        return;
    }
    while diff != 0 {
        let bit = diff.trailing_zeros() as usize;
        diff &= diff - 1;
        if bit < kw_ids.len() {
            let id = kw_ids[bit];
            if id != 0 {
                encode_keyword(buf, id, (target & (1u32 << bit)) != 0);
            }
        }
    }
    *current = target;
}

#[inline]
fn encode_draw_index_range(
    buf: &mut Vec<u8>,
    first_index: u32,
    index_count: u32,
    base_vertex: i32,
) {
    buf.reserve(13);
    buf.push(GFX_OP_DRAW_INDEX_RANGE);
    buf.extend_from_slice(&first_index.to_le_bytes());
    buf.extend_from_slice(&index_count.to_le_bytes());
    buf.extend_from_slice(&base_vertex.to_le_bytes());
}

#[inline]
fn encode_instanced_batch_models(
    buf: &mut Vec<u8>,
    entries: &[NativeDrawEntry],
    keys: &[NativeSortKey],
    lightmap_sts: &[[f32; 4]],
) {
    let count = keys.len() as u32;
    let has_lm_st = lightmap_sts.len() == keys.len() && !lightmap_sts.is_empty();
    let flags = if has_lm_st {
        INSTANCED_BATCH_HAS_LIGHTMAP_ST
    } else {
        0u8
    };
    buf.reserve(6 + keys.len() * 64 + if has_lm_st { keys.len() * 16 } else { 0 });
    buf.push(GFX_OP_INSTANCED_BATCH);
    buf.extend_from_slice(&count.to_le_bytes());
    buf.push(flags);
    for k in keys {
        let e = &entries[k.index as usize];
        let m = if (e.flags & ENTRY_FLAG_HAS_MODEL) != 0 {
            &e.model
        } else {
            &IDENTITY_MATRIX
        };
        for &f in m {
            buf.extend_from_slice(&f.to_le_bytes());
        }
    }
    if has_lm_st {
        for st in lightmap_sts {
            for &f in st {
                buf.extend_from_slice(&f.to_le_bytes());
            }
        }
    }
}

#[inline]
fn push_prop_vec4(buf: &mut Vec<u8>, str_id: u32, v: &[f32; 4]) {
    if str_id == 0 {
        return;
    }
    let mut raw = [0u8; 21];
    raw[0..4].copy_from_slice(&str_id.to_le_bytes());
    raw[4] = GFX_PROP_VECTOR_KIND;
    raw[5..9].copy_from_slice(&v[0].to_le_bytes());
    raw[9..13].copy_from_slice(&v[1].to_le_bytes());
    raw[13..17].copy_from_slice(&v[2].to_le_bytes());
    raw[17..21].copy_from_slice(&v[3].to_le_bytes());
    buf.extend_from_slice(&raw);
}

#[inline]
fn push_prop_tex(buf: &mut Vec<u8>, str_id: u32, handle: u64) {
    if str_id == 0 {
        return;
    }
    let mut raw = [0u8; 29];
    raw[0..4].copy_from_slice(&str_id.to_le_bytes());
    raw[4] = GFX_PROP_TEXTURE_KIND;
    raw[5..13].copy_from_slice(&handle.to_le_bytes());
    raw[13..17].copy_from_slice(&DEFAULT_TEX_ST[0].to_le_bytes());
    raw[17..21].copy_from_slice(&DEFAULT_TEX_ST[1].to_le_bytes());
    raw[21..25].copy_from_slice(&DEFAULT_TEX_ST[2].to_le_bytes());
    raw[25..29].copy_from_slice(&DEFAULT_TEX_ST[3].to_le_bytes());
    buf.extend_from_slice(&raw);
}

#[inline]
fn push_prop_matrix(buf: &mut Vec<u8>, str_id: u32, m: &[f32; 16]) {
    if str_id == 0 {
        return;
    }
    buf.reserve(69);
    buf.extend_from_slice(&str_id.to_le_bytes());
    buf.push(GFX_PROP_MATRIX_KIND);
    for &f in m {
        buf.extend_from_slice(&f.to_le_bytes());
    }
}

#[inline]
fn push_prop_vec4_array(buf: &mut Vec<u8>, str_id: u32, floats: &[f32]) {
    if str_id == 0 {
        return;
    }
    buf.reserve(13 + floats.len() * 4);
    buf.extend_from_slice(&str_id.to_le_bytes());
    buf.push(GFX_PROP_ARRAY_KIND);
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(&(floats.len() as u32).to_le_bytes());
    for &f in floats {
        buf.extend_from_slice(&f.to_le_bytes());
    }
}

#[inline]
fn write_draw_header(
    buf: &mut Vec<u8>,
    mesh: u64,
    submesh: i32,
    material: u64,
    pass: i32,
    model: &[f32; 16],
) -> usize {
    let mut raw = [0u8; 134];
    raw[0] = GFX_OP_DRAW;
    raw[1..9].copy_from_slice(&mesh.to_le_bytes());
    raw[9..13].copy_from_slice(&submesh.to_le_bytes());
    raw[13..21].copy_from_slice(&material.to_le_bytes());
    raw[21..25].copy_from_slice(&pass.to_le_bytes());
    for (i, &f) in model.iter().enumerate() {
        let off = 25 + i * 4;
        raw[off..off + 4].copy_from_slice(&f.to_le_bytes());
    }
    let one = 1.0f32.to_le_bytes();
    raw[89..93].copy_from_slice(&one);
    raw[93..97].copy_from_slice(&one);
    raw[97..101].copy_from_slice(&one);
    raw[101..105].copy_from_slice(&one);
    // mainTexture = 0 (105..113), flags = 0 (113), clip = 0 (114..130), prop_count = 0 (130..134)
    let prop_count_pos = buf.len() + 130;
    buf.extend_from_slice(&raw);
    prop_count_pos
}

#[allow(clippy::too_many_arguments)]
fn encode_draw_ex(
    buf: &mut Vec<u8>,
    mesh: u64,
    submesh: i32,
    material: u64,
    pass: i32,
    model: &[f32; 16],
    ids: &NativeDrawStringIds,
    rendering_layer_mask: u32,
    default_rlm: u32,
    rlm_str_id: u32,
    obj_lights: Option<&ResolvedObjectLights>,
    slot_lighting: Option<&NativeSlotLighting>,
    need_lightmaps: bool,
    need_probes: bool,
    need_reflections: bool,
    _unused: bool,
    builtin_vertex_lights: Option<(&BuiltinLightStore, f32, f32)>,
    builtin_sh: Option<&[[f32; 4]; 7]>,
) {
    let prop_count_pos = write_draw_header(buf, mesh, submesh, material, pass, model);
    let mut prop_count = 0u32;

    if rendering_layer_mask != default_rlm && rlm_str_id != 0 {
        let rlm_f = f32::from_bits(rendering_layer_mask);
        push_prop_vec4(buf, rlm_str_id, &[rlm_f, 0.0, 0.0, 0.0]);
        prop_count += 1;
    }

    if let Some(ol) = obj_lights {
        if ids.light_data != 0 {
            push_prop_vec4(
                buf,
                ids.light_data,
                &[ol.offset, ol.count, ol.main_lit, 0.0],
            );
            prop_count += 1;
        }
        if ids.light_indices != 0 {
            push_prop_vec4_array(buf, ids.light_indices, &ol.indices);
            prop_count += 1;
        }
    }

    if let Some(sl) = slot_lighting {
        let has_lm = need_lightmaps && (sl.flags & SLOT_LIGHT_HAS_LIGHTMAP) != 0;
        if has_lm {
            if ids.lightmap_st != 0 {
                push_prop_vec4(buf, ids.lightmap_st, &sl.lightmap_st);
                prop_count += 1;
            }
            if ids.lightmap != 0 && sl.lightmap_color != 0 {
                push_prop_tex(buf, ids.lightmap, sl.lightmap_color);
                prop_count += 1;
            }
            if ids.lightmap_hdr != 0 {
                push_prop_vec4(buf, ids.lightmap_hdr, &sl.lightmap_hdr);
                prop_count += 1;
            }
            if (sl.flags & SLOT_LIGHT_DIRECTIONAL) != 0
                && sl.lightmap_dir != 0
                && ids.lightmap_ind != 0
            {
                push_prop_tex(buf, ids.lightmap_ind, sl.lightmap_dir);
                prop_count += 1;
            }
            if (sl.flags & SLOT_LIGHT_HAS_SHADOWMASK) != 0
                && sl.shadow_mask != 0
                && ids.shadow_mask != 0
            {
                push_prop_tex(buf, ids.shadow_mask, sl.shadow_mask);
                prop_count += 1;
            }
            if (sl.flags & SLOT_LIGHT_ZERO_SH) != 0 {
                for k in 0..6 {
                    if ids.sh[k] != 0 {
                        push_prop_vec4(buf, ids.sh[k], &ZERO_VEC4);
                        prop_count += 1;
                    }
                }
                if ids.sh[6] != 0 {
                    push_prop_vec4(buf, ids.sh[6], &ZERO_SH_C);
                    prop_count += 1;
                }
            }
        } else if need_probes {
            if builtin_sh.is_none() && (sl.flags & SLOT_LIGHT_HAS_SH) != 0 {
                for k in 0..7 {
                    if ids.sh[k] != 0 {
                        push_prop_vec4(buf, ids.sh[k], &sl.sh[k]);
                        prop_count += 1;
                    }
                }
            }
            if (sl.flags & SLOT_LIGHT_HAS_OCCLUSION) != 0 && ids.probes_occlusion != 0 {
                push_prop_vec4(buf, ids.probes_occlusion, &sl.probes_occlusion);
                prop_count += 1;
            }
        }

        if need_reflections && (sl.flags & SLOT_LIGHT_HAS_REFLECTION) != 0 {
            if ids.spec_cube0 != 0 && sl.spec_cube0 != 0 {
                push_prop_tex(buf, ids.spec_cube0, sl.spec_cube0);
                prop_count += 1;
            }
            if ids.spec_hdr0 != 0 {
                push_prop_vec4(buf, ids.spec_hdr0, &sl.spec_hdr0);
                prop_count += 1;
            }
            if ids.spec_min0 != 0 {
                push_prop_vec4(buf, ids.spec_min0, &sl.spec_min0);
                prop_count += 1;
            }
            if ids.spec_max0 != 0 {
                push_prop_vec4(buf, ids.spec_max0, &sl.spec_max0);
                prop_count += 1;
            }
            if ids.spec_pos0 != 0 {
                push_prop_vec4(buf, ids.spec_pos0, &sl.spec_pos0);
                prop_count += 1;
            }
            if ids.spec_cube1 != 0 && sl.spec_cube1 != 0 {
                push_prop_tex(buf, ids.spec_cube1, sl.spec_cube1);
                prop_count += 1;
            }
            if ids.spec_hdr1 != 0 {
                push_prop_vec4(buf, ids.spec_hdr1, &sl.spec_hdr1);
                prop_count += 1;
            }
            if ids.spec_min1 != 0 {
                push_prop_vec4(buf, ids.spec_min1, &sl.spec_min1);
                prop_count += 1;
            }
            if ids.spec_max1 != 0 {
                push_prop_vec4(buf, ids.spec_max1, &sl.spec_max1);
                prop_count += 1;
            }
            if ids.spec_pos1 != 0 {
                push_prop_vec4(buf, ids.spec_pos1, &sl.spec_pos1);
                prop_count += 1;
            }
        }
    }

    // Built-in ForwardBase vertex lights (`unity_4LightPosX0..unity_LightColor`).
    if let Some((store, pixel_fade, vertex_fade)) = builtin_vertex_lights {
        let mut vx = [0.0f32; 4];
        let mut vy = [0.0f32; 4];
        let mut vz = [0.0f32; 4];
        let mut atten = [0.0f32; 4];
        let mut colors = [0.0f32; 32]; // 8 Vector4s matching `ForwardLights.VertexLightProperties`
        let count = store.vertex_indices.len().min(4);
        for vi in 0..count {
            let bl = &store.lights[store.vertex_indices[vi]];
            vx[vi] = bl.prepared.position[0];
            vy[vi] = bl.prepared.position[1];
            vz[vi] = bl.prepared.position[2];
            let r2 = (bl.range * bl.range).max(1e-8);
            atten[vi] = 25.0 / r2;
            let scale = if vi == 0 && pixel_fade != 1.0 {
                1.0 - pixel_fade
            } else if vi + 1 == count {
                vertex_fade
            } else {
                1.0
            };
            colors[vi * 4] = bl.color[0] * scale;
            colors[vi * 4 + 1] = bl.color[1] * scale;
            colors[vi * 4 + 2] = bl.color[2] * scale;
            colors[vi * 4 + 3] = bl.color[3] * scale;
        }
        if ids.four_light_pos_x0 != 0 {
            push_prop_vec4(buf, ids.four_light_pos_x0, &vx);
            prop_count += 1;
        }
        if ids.four_light_pos_y0 != 0 {
            push_prop_vec4(buf, ids.four_light_pos_y0, &vy);
            prop_count += 1;
        }
        if ids.four_light_pos_z0 != 0 {
            push_prop_vec4(buf, ids.four_light_pos_z0, &vz);
            prop_count += 1;
        }
        if ids.four_light_atten0 != 0 {
            push_prop_vec4(buf, ids.four_light_atten0, &atten);
            prop_count += 1;
        }
        if ids.unity_light_color != 0 {
            push_prop_vec4_array(buf, ids.unity_light_color, &colors);
            prop_count += 1;
        }
    }

    if let Some(sh) = builtin_sh {
        for k in 0..7 {
            if ids.sh[k] != 0 {
                push_prop_vec4(buf, ids.sh[k], &sh[k]);
                prop_count += 1;
            }
        }
    }

    buf[prop_count_pos..prop_count_pos + 4].copy_from_slice(&prop_count.to_le_bytes());
}

#[allow(clippy::too_many_arguments)]
fn encode_builtin_forward_add_draw(
    buf: &mut Vec<u8>,
    mesh: u64,
    submesh: i32,
    material: u64,
    add_pass: i32,
    model: &[f32; 16],
    bl: &NativeBuiltinLight,
    scale: f32,
    ids: &NativeDrawStringIds,
) {
    let prop_count_pos = write_draw_header(buf, mesh, submesh, material, add_pass, model);
    let mut prop_count = 0u32;

    if ids.light_color0 != 0 {
        push_prop_vec4(
            buf,
            ids.light_color0,
            &[
                bl.color[0] * scale,
                bl.color[1] * scale,
                bl.color[2] * scale,
                bl.color[3] * scale,
            ],
        );
        prop_count += 1;
    }
    if ids.occlusion_mask_selector != 0 {
        push_prop_vec4(buf, ids.occlusion_mask_selector, &bl.occlusion_selector);
        prop_count += 1;
    }
    if ids.world_space_light_pos0 != 0 {
        let lp = if bl.prepared.light_type == LIGHT_TYPE_DIRECTIONAL {
            [-bl.forward[0], -bl.forward[1], -bl.forward[2], 0.0]
        } else {
            [
                bl.prepared.position[0],
                bl.prepared.position[1],
                bl.prepared.position[2],
                1.0,
            ]
        };
        push_prop_vec4(buf, ids.world_space_light_pos0, &lp);
        prop_count += 1;
    }
    if ids.world_to_light != 0 {
        push_prop_matrix(buf, ids.world_to_light, &bl.world_to_light);
        prop_count += 1;
    }
    if ids.light_texture0 != 0 && bl.tex0 != 0 {
        push_prop_tex(buf, ids.light_texture0, bl.tex0);
        prop_count += 1;
    }
    if ids.light_texture_b0 != 0 && bl.tex_b0 != 0 {
        push_prop_tex(buf, ids.light_texture_b0, bl.tex_b0);
        prop_count += 1;
    }

    buf[prop_count_pos..prop_count_pos + 4].copy_from_slice(&prop_count.to_le_bytes());
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hierarchy::{self, NODE_FLAG_WORLD_DIRTY};
    use crate::render_world::NativeSortingGroupDesc;
    use std::sync::Mutex;

    fn make_entry(
        mesh: u64,
        submesh: i32,
        mat: u64,
        mat_id: u32,
        variant: u64,
        sb_start: u32,
        sb_count: u32,
        flags: u32,
        rlm: u32,
    ) -> NativeDrawEntry {
        NativeDrawEntry {
            mesh_handle: mesh,
            material_handle: mat,
            variant_key: variant,
            high_key: 0,
            state_mat: (mat_id ^ 0x8000_0000) as u64,
            triangles: 12,
            vertices: 24,
            queue_key: 2000u32 ^ 0x8000_0000,
            shader_id_key: 1u32 ^ 0x8000_0000,
            submesh_or_index_start: if sb_count > 0 {
                sb_start
            } else {
                submesh as u32
            },
            submesh,
            sb_index_start: sb_start,
            sb_index_count: sb_count,
            static_batch_root_id: 0,
            rendering_layer_mask: rlm,
            queue: 2000,
            pass_count: 1,
            flags,
            material_slot: 0,
            renderer_slot: 0,
            explicit_pass: -3,
            forward_add_pass: -1,
            sorting_layer: 0,
            sorting_order: 0,
            renderer_priority: 0,
            model: IDENTITY_MATRIX,
        }
    }

    fn make_string_ids() -> NativeDrawStringIds {
        NativeDrawStringIds {
            rendering_layer: 1,
            light_data: 2,
            light_indices: 3,
            lightmap: 4,
            lightmap_ind: 5,
            shadow_mask: 6,
            lightmap_st: 7,
            lightmap_hdr: 8,
            sh: [9, 10, 11, 12, 13, 14, 15],
            probes_occlusion: 16,
            spec_cube0: 17,
            spec_cube1: 18,
            spec_hdr0: 19,
            spec_hdr1: 20,
            spec_min0: 21,
            spec_min1: 22,
            spec_max0: 23,
            spec_max1: 24,
            spec_pos0: 25,
            spec_pos1: 26,
            kw_ids: [27, 28, 29, 30, 31, 32, 33, 34, 35],
            world_space_light_pos0: 36,
            light_color0: 37,
            world_to_light: 38,
            light_texture0: 39,
            light_texture_b0: 40,
            occlusion_mask_selector: 41,
            four_light_pos_x0: 42,
            four_light_pos_y0: 43,
            four_light_pos_z0: 44,
            four_light_atten0: 45,
            unity_light_color: 46,
            kw_add_light: [47, 48, 49, 50, 51],
        }
    }

    #[test]
    fn static_batch_coalescing_and_controls() {
        let mut rw = RenderWorld::default();
        rw.draw_table_mut(0).reset(1);
        let mut seq = 1i64;
        let e0 = make_entry(100, 0, 200, 1, 77, 0, 36, ENTRY_FLAG_IS_STATIC_BATCHED, 1);
        let e1 = make_entry(100, 1, 200, 1, 77, 36, 36, ENTRY_FLAG_IS_STATIC_BATCHED, 1);
        let e2 = make_entry(100, 2, 200, 1, 77, 100, 36, ENTRY_FLAG_IS_STATIC_BATCHED, 1);
        for (slot, mut entry) in [e0, e1, e2].into_iter().enumerate() {
            entry.renderer_slot = slot as u32;
            rw.draw_table_mut(0).set_slot(
                slot as u32,
                1,
                DRAW_SLOT_NATIVE,
                ptr::null_mut(),
                0,
                0,
                &[entry],
                None,
                true,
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

        let params = NativeShadowEmitParams {
            stamp: 1,
            range_low: 0,
            range_high: 5000,
            use_queue: 1,
            optimize_state: 1,
            allow_auto_instancing: 1,
            srp_batcher_set_pass: 1,
            can_direct_emit: 1,
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 5,
            sequence_start: seq,
            ..Default::default()
        };
        let res = sort_and_emit_mixed(&mut rw, 0, &params, &[], &[]);
        assert_eq!(res.emitted_direct, 1);
        assert_eq!(res.segment_count, 1);
        let dt = rw.draw_table_mut(0);
        let seg = dt.segments[0];
        assert_eq!(seg.draw_commands, 2);
        assert_eq!(seg.draws, 2);
        assert_eq!(seg.internal_set_passes, 0);
        assert_eq!(seg.triangles, 36);
        assert_eq!(seg.vertices, 72);
        assert_eq!(res.stream_bytes_len, 13 + 134 + 134);
        assert_eq!(dt.stream_bytes[0], GFX_OP_DRAW_INDEX_RANGE);
        let coalesced_count = u32::from_le_bytes(dt.stream_bytes[5..9].try_into().unwrap());
        assert_eq!(coalesced_count, 72);
    }

    #[test]
    fn auto_instancing_coalesces_matching_and_splits_on_mirrored_or_rlm() {
        let mut rw = RenderWorld::default();
        rw.draw_table_mut(0).reset(1);
        let mut seq = 1i64;
        let flags = ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_AUTO_INSTANCING;
        let e0 = make_entry(10, 0, 20, 1, 99, 0, 0, flags, 1);
        let e1 = make_entry(10, 0, 20, 1, 99, 0, 0, flags, 1);
        let e2 = make_entry(10, 0, 20, 1, 99, 0, 0, flags, 4);
        for (slot, mut entry) in [e0, e1, e2].into_iter().enumerate() {
            entry.renderer_slot = slot as u32;
            rw.draw_table_mut(0).set_slot(
                slot as u32,
                1,
                DRAW_SLOT_NATIVE,
                ptr::null_mut(),
                0,
                0,
                &[entry],
                None,
                true,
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

        let params = NativeShadowEmitParams {
            stamp: 1,
            range_low: 0,
            range_high: 5000,
            use_queue: 1,
            optimize_state: 1,
            allow_auto_instancing: 1,
            srp_batcher_set_pass: 1,
            can_direct_emit: 1,
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 7,
            sequence_start: seq,
            ..Default::default()
        };
        let res = sort_and_emit_mixed(&mut rw, 0, &params, &[], &[]);
        assert_eq!(res.segment_count, 1);
        let dt = rw.draw_table_mut(0);
        let seg = dt.segments[0];
        assert_eq!(seg.draw_commands, 2);
        assert_eq!(seg.triangles, 36);
        assert_eq!(dt.stream_bytes[0], GFX_OP_INSTANCED_BATCH);
        let inst_count = u32::from_le_bytes(dt.stream_bytes[1..5].try_into().unwrap());
        assert_eq!(inst_count, 2);
        assert_eq!(res.stream_bytes_len, 6 + 128 + 134 + 155);
    }

    #[test]
    fn refresh_slot_transform_updates_matrix_and_mirrored_bit_in_place() {
        let header = hierarchy::create_root(false, 1, 4);
        unsafe {
            hierarchy::ensure_world(&mut *header, 0, true);
            let initial_ver = *(*header).versions.add(0);
            let mut dt = DrawTable::default();
            dt.reset(1);
            let mut seq = 1i64;
            let mut entry = make_entry(1, 0, 2, 1, 5, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
            entry.state_mat |= 5u64 << 34;
            dt.set_slot(
                0,
                1,
                DRAW_SLOT_NATIVE,
                header,
                0,
                initial_ver,
                &[entry],
                None,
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
            assert_ne!((*header).flags & HIERARCHY_FLAG_HAS_RENDER_LINK, 0);

            *(*header).local_pos.add(0) = [3.0, 4.0, 5.0];
            *(*header).local_scale.add(0) = [-1.0, 1.0, 1.0];
            *(*header).versions.add(0) = initial_ver + 1;
            *(*header).node_flags.add(0) |= NODE_FLAG_WORLD_DIRTY;
            (*header).flags |= crate::hierarchy::HIERARCHY_FLAG_DIRTY;

            assert!(dt.refresh_slot_transform(0, true));
            let updated = &dt.entries[0];
            assert_eq!(updated.model[12], 3.0);
            assert_eq!(updated.model[13], 4.0);
            assert_eq!(updated.model[14], 5.0);
            assert_eq!(updated.model[0], -1.0);
            assert_eq!((updated.state_mat >> 32) & 1, 1);
            assert_eq!((updated.state_mat >> 34) & 0xFFFF, 5);

            dt.scrub_transform_header(header);
            assert_eq!(dt.slots[0].kind, DRAW_SLOT_UNCACHED);
            assert!(dt.slots[0].model_header.is_null());

            hierarchy::destroy_header(header);
        }
    }

    #[test]
    fn mixed_native_and_fallback_interleaves_segments_in_exact_sort_order() {
        let mut rw = RenderWorld::default();
        rw.draw_table_mut(0).reset(1);
        let mut seq = 1i64;
        let mut e_low = make_entry(10, 0, 20, 1, 10, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        e_low.queue = 2000;
        e_low.queue_key = 2000u32 ^ 0x8000_0000;
        e_low.renderer_slot = 1;
        let mut e_high = make_entry(11, 0, 21, 2, 11, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        e_high.queue = 2450;
        e_high.queue_key = 2450u32 ^ 0x8000_0000;
        e_high.renderer_slot = 0;

        rw.draw_table_mut(0).set_slot(
            0,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e_high],
            None,
            true,
            0,
            5000,
            true,
            0x8000_0000,
            0.0,
            0,
            0,
            &mut seq,
        );
        rw.draw_table_mut(0).set_slot(
            1,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e_low],
            None,
            true,
            0,
            5000,
            true,
            0x8000_0000,
            0.0,
            0,
            0,
            &mut seq,
        );

        let fb_mid = NativeSortKey {
            high_key: 0,
            queue_dist: ((2200u32 ^ 0x8000_0000) as u64) << 32 | 0x8000_0000,
            variant_key: 0,
            state_mat: 0,
            mesh: 0,
            sequence: seq,
            shader_id: 1u32 ^ 0x8000_0000,
            submesh_or_index_start: 0,
            index: !0,
            queue: 2200,
            ..Default::default()
        };
        let params = NativeShadowEmitParams {
            stamp: 1,
            range_low: 0,
            range_high: 5000,
            use_queue: 1,
            optimize_state: 1,
            allow_auto_instancing: 1,
            srp_batcher_set_pass: 1,
            can_direct_emit: 0,
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 1,
            sequence_start: seq + 1,
            ..Default::default()
        };
        let res = sort_and_emit_mixed(&mut rw, 0, &params, &[fb_mid], &[]);
        assert_eq!(res.segment_count, 3);
        let dt = rw.draw_table_mut(0);
        assert_eq!(dt.segments[0].fallback_index, -1);
        assert_eq!(dt.segments[0].first_material, 20);
        assert_eq!(dt.segments[1].fallback_index, 0);
        assert_eq!(dt.segments[2].fallback_index, -1);
        assert_eq!(dt.segments[2].first_material, 21);
    }

    #[test]
    fn back_to_front_vs_front_to_back_and_transparency_sort_modes() {
        let mut rw = RenderWorld::default();
        let add_at = |rw: &mut RenderWorld, pos: [f32; 3]| -> u32 {
            rw.renderers.add(
                RENDERER_FLAG_ALIVE,
                0,
                1,
                1,
                0,
                -1,
                0,
                1,
                ptr::null_mut(),
                0,
                [0.0; 3],
                [1.0; 3],
                pos,
                [1.0; 3],
            )
        };
        // A: (10, 0, 2) -> Perspective sqrDist = 104, Ortho(+Z) = 2, Custom(+X) = 10
        let s_a = add_at(&mut rw, [10.0, 0.0, 2.0]);
        // B: (0, 0, 8)  -> Perspective sqrDist = 64,  Ortho(+Z) = 8, Custom(+X) = 0
        let s_b = add_at(&mut rw, [0.0, 0.0, 8.0]);
        // C: (5, 0, 5)  -> Perspective sqrDist = 50,  Ortho(+Z) = 5, Custom(+X) = 5
        let s_c = add_at(&mut rw, [5.0, 0.0, 5.0]);

        let table_id = 1u32;
        rw.draw_table_mut(table_id).reset(1);
        let mut seq = 1i64;
        for (slot, mat) in [(s_a, 100u64), (s_b, 200), (s_c, 300)] {
            let mut e = make_entry(
                slot as u64 + 1,
                0,
                mat,
                slot + 1,
                1,
                0,
                0,
                ENTRY_FLAG_HAS_MODEL,
                1,
            );
            e.renderer_slot = slot;
            e.queue = 3000;
            e.queue_key = 3000u32 ^ 0x8000_0000;
            rw.draw_table_mut(table_id).set_slot(
                slot,
                1,
                DRAW_SLOT_NATIVE,
                ptr::null_mut(),
                0,
                0,
                &[e],
                None,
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

        let vis = [s_a, s_b, s_c];
        let common_transparent = SORT_CRITERIA_SORTING_LAYER
            | SORT_CRITERIA_RENDER_QUEUE
            | SORT_CRITERIA_BACK_TO_FRONT
            | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES;

        // 1. Perspective BackToFront: A(104) -> B(64) -> C(50)
        let mut p = NativeVisibleEmitParams {
            stamp: 1,
            layer_mask: 1,
            rendering_layer_mask: 1,
            range_low: 0,
            range_high: 5000,
            sorting_criteria: common_transparent,
            use_queue: 1,
            can_direct_emit: 1,
            all_sorting_layers: 1,
            distance_axis_mode: 0, // Perspective
            cam_pos: [0.0, 0.0, 0.0],
            cam_axis: [0.0, 0.0, 1.0],
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 1,
            sequence_start: 1,
            ..Default::default()
        };
        let res = unsafe { collect_and_emit_visible(&mut rw, table_id, &vis, &p) };
        assert_eq!(res.emitted_direct, 1);
        let seg = rw.draw_table_mut(table_id).segments[0];
        assert_eq!((seg.first_material, seg.last_material), (100, 300));

        // 2. Orthographic (+Z) BackToFront: B(8) -> C(5) -> A(2)
        p.distance_axis_mode = 1;
        p.cam_axis = [0.0, 0.0, 1.0];
        let _ = unsafe { collect_and_emit_visible(&mut rw, table_id, &vis, &p) };
        let seg = rw.draw_table_mut(table_id).segments[0];
        assert_eq!((seg.first_material, seg.last_material), (200, 100));

        // 3. CustomAxis (+X) BackToFront: A(10) -> C(5) -> B(0)
        p.cam_axis = [1.0, 0.0, 0.0];
        let _ = unsafe { collect_and_emit_visible(&mut rw, table_id, &vis, &p) };
        let seg = rw.draw_table_mut(table_id).segments[0];
        assert_eq!((seg.first_material, seg.last_material), (100, 200));

        // 4. FrontToBack (QuantizedFrontToBack without OptimizeStateChanges) along +Z: A(2) -> C(5) -> B(8)
        p.cam_axis = [0.0, 0.0, 1.0];
        p.sorting_criteria = SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK;
        p.use_front_to_back = 1;
        let _ = unsafe { collect_and_emit_visible(&mut rw, table_id, &vis, &p) };
        let seg = rw.draw_table_mut(table_id).segments[0];
        assert_eq!((seg.first_material, seg.last_material), (100, 200));
    }

    #[test]
    fn sorting_group_nested_sort_at_root_disabled_and_layer_filtering() {
        let mut rw = RenderWorld::default();
        // Group 0: outer (layer 1, order 10, pos z=5)
        // Group 1: inner child of 0 (layer 0, order 1, pos z=2)
        // Group 2: inner child of 0 WITH sort_at_root=1 (layer 0, order -5, pos z=2) -> breaks out of Group 0!
        // Group 3: disabled child of 0 (must be skipped, inheriting Group 0!)
        rw.sorting_groups.sync(&[
            NativeSortingGroupDesc {
                instance_id: 100,
                sorting_layer_value: 1,
                sorting_order: 10,
                parent_group_slot: -1,
                fallback_pos: [0.0, 0.0, 5.0],
                sort_at_root: 0,
                enabled: 1,
                ..Default::default()
            },
            NativeSortingGroupDesc {
                instance_id: 101,
                sorting_layer_value: 0,
                sorting_order: 1,
                parent_group_slot: 0,
                fallback_pos: [0.0, 0.0, 2.0],
                sort_at_root: 0,
                enabled: 1,
                ..Default::default()
            },
            NativeSortingGroupDesc {
                instance_id: 102,
                sorting_layer_value: 0,
                sorting_order: -5,
                parent_group_slot: 0,
                fallback_pos: [0.0, 0.0, 2.0],
                sort_at_root: 1,
                enabled: 1,
                ..Default::default()
            },
            NativeSortingGroupDesc {
                instance_id: 103,
                sorting_layer_value: 5,
                sorting_order: 99,
                parent_group_slot: 0,
                fallback_pos: [0.0, 0.0, 1.0],
                sort_at_root: 0,
                enabled: 0,
                ..Default::default()
            },
        ]);

        rw.draw_table_mut(2).reset(1);
        let mut add_r = |sorting_order: i32, group_slot: i32, mat: u64| -> u32 {
            let s = rw.renderers.add(
                RENDERER_FLAG_ALIVE,
                0,
                1,
                1,
                0,
                -1,
                0,
                1,
                ptr::null_mut(),
                0,
                [0.0; 3],
                [1.0; 3],
                [0.0, 0.0, 1.0],
                [1.0; 3],
            );
            rw.renderers.set_sorting(s, sorting_order, 0, group_slot);
            let mut e = make_entry(
                s as u64 + 1,
                0,
                mat,
                s + 1,
                1,
                0,
                0,
                ENTRY_FLAG_HAS_MODEL,
                1,
            );
            e.renderer_slot = s;
            e.queue = 3000;
            e.queue_key = 3000u32 ^ 0x8000_0000;
            e.sorting_order = sorting_order;
            let mut seq = 1i64;
            rw.draw_table_mut(2).set_slot(
                s,
                1,
                DRAW_SLOT_NATIVE,
                ptr::null_mut(),
                0,
                0,
                &[e],
                None,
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
            s
        };
        // s_in_inner: inside Group 0 -> Group 1 (effective outer layer 1, order 10)
        let s_in_inner = add_r(-100, 1, 1000);
        // s_root_break: inside Group 2 (sortAtRoot=1 -> effective layer 0, order -5) -> MUST sort BEFORE ungrouped (layer 0, order 0)!
        let s_root_break = add_r(500, 2, 2000);
        // s_ungrouped: layer 0, order 0 -> sorts after s_root_break, before Group 0!
        let s_ungrouped = add_r(0, -1, 3000);
        // s_disabled_child: inside disabled Group 3 -> inherits Group 0 (layer 1, order 10);
        // inside Group 0 it compares directly against Group 1 (layer 0, order 1) with its own order 50 -> sorts AFTER s_in_inner!
        let s_disabled_child = add_r(50, 3, 4000);

        let vis = [s_in_inner, s_root_break, s_ungrouped, s_disabled_child];
        let p = NativeVisibleEmitParams {
            stamp: 1,
            layer_mask: 1,
            rendering_layer_mask: 1,
            range_low: 0,
            range_high: 5000,
            sorting_criteria: SORT_CRITERIA_SORTING_LAYER
                | SORT_CRITERIA_RENDER_QUEUE
                | SORT_CRITERIA_BACK_TO_FRONT,
            use_queue: 1,
            can_direct_emit: 1,
            all_sorting_layers: 1,
            cam_pos: [0.0; 3],
            cam_axis: [0.0, 0.0, 1.0],
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 1,
            sequence_start: 1,
            ..Default::default()
        };
        let res = unsafe { collect_and_emit_visible(&mut rw, 2, &vis, &p) };
        assert_eq!(res.emitted_direct, 1);
        let dt = rw.draw_table_mut(2);
        let mats: Vec<u64> = dt
            .sort_keys
            .iter()
            .map(|k| dt.entries[k.index as usize].material_handle)
            .collect();
        // Exact order: s_root_break (2000) -> s_ungrouped (3000) -> s_in_inner (1000) -> s_disabled_child (4000)
        assert_eq!(mats, vec![2000, 3000, 1000, 4000]);

        // Layer filtering: only sorting layer 1 -> keeps Group 0 members (s_in_inner, s_disabled_child) and excludes s_root_break (layer 0) & s_ungrouped (layer 0)!
        let mut p_filtered = p;
        p_filtered.all_sorting_layers = 0;
        p_filtered.sorting_layer_min = 1;
        p_filtered.sorting_layer_max = 1;
        let _ = unsafe { collect_and_emit_visible(&mut rw, 2, &vis, &p_filtered) };
        let dt = rw.draw_table_mut(2);
        let filtered_mats: Vec<u64> = dt
            .sort_keys
            .iter()
            .map(|k| dt.entries[k.index as usize].material_handle)
            .collect();
        assert_eq!(filtered_mats, vec![1000, 4000]);
    }

    #[test]
    fn non_transitive_transparent_sort_stays_safe_and_complete() {
        let levels = [NativeSortLevel {
            id: 300,
            sorting_layer: 0,
            sorting_order: 0,
            distance: 5.0,
        }];
        let mut keys = Vec::with_capacity(20);
        for i in 0..20 {
            let mut k = NativeSortKey {
                index: i,
                ..Default::default()
            };
            if i == 0 {
                k.queue = 3000;
                k.distance = 5.0;
                k.sequence = 0;
            } else if i == 9 {
                k.queue = 2500;
                k.distance = 5.0;
                k.sequence = 0;
                k.group_level_start = 0;
                k.group_level_count = 1;
            } else if i == 19 {
                k.queue = 2000;
                k.distance = 5.0;
                k.sequence = 1;
            } else {
                k.queue = 3000;
                k.distance = 1.0;
                k.sequence = (i + 10) as i64;
            }
            keys.push(k);
        }
        sort_keys_in_place(
            &mut keys,
            &levels,
            SORT_CRITERIA_SORTING_LAYER | SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_BACK_TO_FRONT,
        );
        let mut idxs: Vec<i32> = keys.iter().map(|k| k.index).collect();
        idxs.sort_unstable();
        assert_eq!(idxs, (0..20).collect::<Vec<i32>>());
    }

    #[test]
    fn per_object_data_emits_lights_lightmaps_probes_and_reflections() {
        let mut rw = RenderWorld::default();
        rw.draw_string_ids = make_string_ids();
        let s0 = rw.renderers.add(
            RENDERER_FLAG_ALIVE | RENDERER_FLAG_LIGHTMAPPED,
            0,
            1,
            1,
            0,
            -1,
            0,
            1,
            ptr::null_mut(),
            0,
            [0.0; 3],
            [1.0; 3],
            [0.0, 0.0, 2.0],
            [1.0; 3],
        );
        let s1 = rw.renderers.add(
            RENDERER_FLAG_ALIVE,
            0,
            1,
            1,
            0,
            -1,
            0,
            1,
            ptr::null_mut(),
            0,
            [0.0; 3],
            [1.0; 3],
            [0.0, 0.0, 50.0], // outside point light range!
            [1.0; 3],
        );

        let point_light = NativePreparedLight {
            mapped_index: 3,
            light_type: 2, // Point
            culling_mask: !0,
            in_lightmap: 0,
            position: [0.0, 0.0, 2.0],
            range_sq: 25.0,
            falloff_factor: 1.0,
            brightness: 2.0,
            ..Default::default()
        };
        rw.per_object_lights
            .set(true, true, false, !0, false, &[point_light], &[], &[], &[]);

        rw.draw_table_mut(3).reset(1);
        let mut seq = 1i64;
        let mut e0 = make_entry(10, 0, 20, 1, 1, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        e0.renderer_slot = s0;
        let lm_lighting = NativeSlotLighting {
            flags: SLOT_LIGHT_HAS_LIGHTMAP | SLOT_LIGHT_ZERO_SH | SLOT_LIGHT_HAS_REFLECTION,
            lightmap_index: 0,
            keyword_bits: KW_BIT_LIGHTMAP_ON,
            lightmap_color: 901,
            lightmap_st: [0.5, 0.5, 0.25, 0.25],
            lightmap_hdr: [1.0, 1.0, 0.0, 0.0],
            spec_cube0: 902,
            spec_cube1: 903,
            ..Default::default()
        };
        rw.draw_table_mut(3).set_slot(
            s0,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e0],
            Some(&lm_lighting),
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

        let mut e1 = make_entry(11, 0, 21, 2, 2, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        e1.renderer_slot = s1;
        let sh_lighting = NativeSlotLighting {
            flags: SLOT_LIGHT_HAS_SH | SLOT_LIGHT_HAS_OCCLUSION,
            lightmap_index: -1,
            sh: [[0.1, 0.2, 0.3, 0.4]; 7],
            probes_occlusion: [1.0, 0.5, 1.0, 1.0],
            ..Default::default()
        };
        rw.draw_table_mut(3).set_slot(
            s1,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e1],
            Some(&sh_lighting),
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

        let p = NativeVisibleEmitParams {
            stamp: 1,
            layer_mask: 1,
            rendering_layer_mask: 1,
            range_low: 0,
            range_high: 5000,
            sorting_criteria: SORT_CRITERIA_RENDER_QUEUE | SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
            per_object_data: PER_OBJECT_LIGHT_DATA
                | PER_OBJECT_LIGHT_INDICES
                | PER_OBJECT_LIGHTMAPS
                | PER_OBJECT_LIGHT_PROBE
                | PER_OBJECT_OCCLUSION_PROBE
                | PER_OBJECT_REFLECTION_PROBES,
            use_queue: 1,
            optimize_state: 1,
            can_direct_emit: 1,
            all_sorting_layers: 1,
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 1,
            sequence_start: 1,
            ..Default::default()
        };
        let res = unsafe { collect_and_emit_visible(&mut rw, 3, &[s0, s1], &p) };
        assert_eq!(res.emitted_direct, 1);
        let dt = rw.draw_table_mut(3);
        assert_eq!(dt.segments[0].draw_commands, 2);
        // Must have toggled LIGHTMAP_ON (kw_ids[1] = 28) ON before s0 and OFF before s1!
        let bytes = &dt.stream_bytes;
        let kw_on = [GFX_OP_KEYWORD, 28, 0, 0, 0, 1];
        let kw_off = [GFX_OP_KEYWORD, 28, 0, 0, 0, 0];
        assert!(bytes.windows(6).any(|w| w == kw_on));
        assert!(bytes.windows(6).any(|w| w == kw_off));
    }

    #[test]
    fn builtin_rp_forward_base_add_and_shadow_caster_passes() {
        let mut rw = RenderWorld::default();
        rw.draw_string_ids = make_string_ids();
        let s0 = rw.renderers.add(
            RENDERER_FLAG_ALIVE,
            0,
            1,
            1,
            0,
            -1,
            0,
            1,
            ptr::null_mut(),
            0,
            [0.0; 3],
            [1.0; 3],
            [0.0, 0.0, 2.0],
            [1.0; 3],
        );
        let point = NativeBuiltinLight {
            tex0: 777,
            tex_b0: 0,
            prepared: NativePreparedLight {
                mapped_index: 0,
                light_type: 2, // Point
                culling_mask: !0,
                position: [0.0, 0.0, 2.0],
                range_sq: 100.0,
                falloff_factor: 0.25,
                brightness: 2.0,
                ..Default::default()
            },
            world_to_light: IDENTITY_MATRIX,
            color: [1.0, 0.5, 0.25, 1.0],
            occlusion_selector: [1.0, 0.0, 0.0, 0.0],
            range: 10.0,
            render_mode: RENDER_MODE_FORCE_PIXEL,
            kw_kind: 0, // POINT
            is_main: 0,
            ..Default::default()
        };
        rw.builtin_lights.set(4, true, [[0.0; 4]; 7], &[point]);

        rw.draw_table_mut(4).reset(1);
        let mut seq = 1i64;
        let mut e = make_entry(
            10,
            0,
            20,
            1,
            1,
            0,
            0,
            ENTRY_FLAG_HAS_MODEL | ENTRY_FLAG_IS_LIT | ENTRY_FLAG_RECEIVES_SHADOWS,
            1,
        );
        e.renderer_slot = s0;
        e.explicit_pass = 2; // e.g., ShadowCaster pass index 2
        e.forward_add_pass = 1;
        rw.draw_table_mut(4).set_slot(
            s0,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e],
            None,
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

        // 1. Built-in ForwardBase + ForwardAdd: must emit 2 draws (ForwardBase=-1 + ForwardAdd=1)
        // with SHADOWS_SCREEN (kw_ids[7]=34) on ForwardBase and POINT (kw_add_light[0]=47) on ForwardAdd!
        let p_fwd = NativeVisibleEmitParams {
            stamp: 1,
            layer_mask: 1,
            rendering_layer_mask: 1,
            range_low: 0,
            range_high: 2500,
            sorting_criteria: SORT_MODE_BUILTIN_CAMERA,
            pass_mode: PASS_MODE_BUILTIN_FORWARD,
            use_queue: 1,
            can_direct_emit: 1,
            all_sorting_layers: 1,
            sequence_start: 1,
            ..Default::default()
        };
        let res = unsafe { collect_and_emit_visible(&mut rw, 4, &[s0], &p_fwd) };
        assert_eq!(res.emitted_direct, 1);
        let dt = rw.draw_table_mut(4);
        assert_eq!(dt.segments[0].draw_commands, 2);
        assert_eq!(dt.segments[0].draws, 2);
        let shadows_on = [GFX_OP_KEYWORD, 34, 0, 0, 0, 1];
        let point_on = [GFX_OP_KEYWORD, 47, 0, 0, 0, 1];
        let point_off = [GFX_OP_KEYWORD, 47, 0, 0, 0, 0];
        assert!(dt.stream_bytes.windows(6).any(|w| w == shadows_on));
        assert!(dt.stream_bytes.windows(6).any(|w| w == point_on));
        assert!(dt.stream_bytes.windows(6).any(|w| w == point_off));

        // 2. Built-in Explicit pass (ShadowCaster / Deferred / DepthNormals): emits 1 draw with explicit_pass=2!
        let p_exp = NativeVisibleEmitParams {
            pass_mode: PASS_MODE_EXPLICIT,
            ..p_fwd
        };
        let res2 = unsafe { collect_and_emit_visible(&mut rw, 4, &[s0], &p_exp) };
        assert_eq!(res2.emitted_direct, 1);
        let dt = rw.draw_table_mut(4);
        assert_eq!(dt.segments[0].draw_commands, 1);
        assert_eq!(dt.stream_bytes[0], GFX_OP_DRAW);
        let pass_written = i32::from_le_bytes(dt.stream_bytes[21..25].try_into().unwrap());
        assert_eq!(pass_written, 2);
    }

    static TEST_SINK_LOG: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
    static TEST_SINK_LOCK: Mutex<()> = Mutex::new(());

    extern "C" fn mock_direct_sink(bytes: *const u8, len: usize) -> u32 {
        let slice = unsafe { std::slice::from_raw_parts(bytes, len) };
        TEST_SINK_LOG.lock().unwrap().push(slice.to_vec());
        1
    }

    #[test]
    fn direct_rust_to_rust_sink_submits_without_copy_and_preserves_order() {
        let _guard = TEST_SINK_LOCK.lock().unwrap();
        TEST_SINK_LOG.lock().unwrap().clear();
        set_direct_stream_sink(Some(mock_direct_sink));
        assert!(has_direct_stream_sink());

        let mut rw = RenderWorld::default();
        rw.draw_table_mut(5).reset(1);
        let mut seq = 1i64;
        let e = make_entry(10, 0, 20, 1, 1, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
        rw.draw_table_mut(5).set_slot(
            0,
            1,
            DRAW_SLOT_NATIVE,
            ptr::null_mut(),
            0,
            0,
            &[e],
            None,
            true,
            0,
            5000,
            true,
            0x8000_0000,
            0.0,
            0,
            0,
            &mut seq,
        );
        let params = NativeShadowEmitParams {
            stamp: 1,
            range_low: 0,
            range_high: 5000,
            use_queue: 1,
            optimize_state: 1,
            can_direct_emit: 1,
            direct_submit: 1,
            default_rendering_layer_mask: 1,
            rendering_layer_str_id: 1,
            sequence_start: seq,
            ..Default::default()
        };
        let res = sort_and_emit_mixed(&mut rw, 5, &params, &[], &[]);
        assert_eq!(res.emitted_direct, 1);
        assert_eq!(res.submitted_direct, 1);

        // Also test explicit `submit_segment(0)` for mixed-list segment submission.
        assert!(rw.draw_table_mut(5).submit_segment(0));

        let captured = TEST_SINK_LOG.lock().unwrap().clone();
        set_direct_stream_sink(None);
        assert!(!has_direct_stream_sink());

        assert_eq!(captured.len(), 2);
        assert_eq!(captured[0], rw.draw_table_mut(5).stream_bytes);
        assert_eq!(captured[1], rw.draw_table_mut(5).stream_bytes);
    }

    #[test]
    fn draw_table_ffi_struct_layouts() {
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<NativeDrawEntry>(), 192);
        assert_eq!(offset_of!(NativeDrawEntry, state_mat), 32);
        assert_eq!(offset_of!(NativeDrawEntry, triangles), 40);
        assert_eq!(offset_of!(NativeDrawEntry, queue_key), 56);
        assert_eq!(offset_of!(NativeDrawEntry, renderer_slot), 104);
        assert_eq!(offset_of!(NativeDrawEntry, model), 128);

        assert_eq!(size_of::<NativeSortKey>(), 88);
        assert_eq!(offset_of!(NativeSortKey, queue_dist), 8);
        assert_eq!(offset_of!(NativeSortKey, sequence), 40);
        assert_eq!(offset_of!(NativeSortKey, shader_id), 48);
        assert_eq!(offset_of!(NativeSortKey, index), 56);
        assert_eq!(offset_of!(NativeSortKey, distance), 64);
        assert_eq!(offset_of!(NativeSortKey, group_level_count), 84);

        assert_eq!(size_of::<NativeShadowEmitParams>(), 56);
        assert_eq!(offset_of!(NativeShadowEmitParams, stamp), 8);
        assert_eq!(offset_of!(NativeShadowEmitParams, sorting_criteria), 20);
        assert_eq!(offset_of!(NativeShadowEmitParams, direct_submit), 46);

        assert_eq!(size_of::<NativeVisibleEmitParams>(), 96);
        assert_eq!(offset_of!(NativeVisibleEmitParams, stamp), 8);
        assert_eq!(offset_of!(NativeVisibleEmitParams, sorting_criteria), 28);
        assert_eq!(offset_of!(NativeVisibleEmitParams, cam_pos), 48);
        assert_eq!(offset_of!(NativeVisibleEmitParams, cam_axis), 60);
        assert_eq!(offset_of!(NativeVisibleEmitParams, distance_axis_mode), 84);
        assert_eq!(offset_of!(NativeVisibleEmitParams, direct_submit), 88);

        assert_eq!(size_of::<NativeEmitSegment>(), 88);
        assert_eq!(offset_of!(NativeEmitSegment, first_material), 48);
        assert_eq!(offset_of!(NativeEmitSegment, first_srp_key), 64);

        assert_eq!(size_of::<NativeShadowEmitResult>(), 136);
        assert_eq!(offset_of!(NativeShadowEmitResult, stream_bytes_ptr), 8);
        assert_eq!(offset_of!(NativeShadowEmitResult, vis_count), 80);
        assert_eq!(offset_of!(NativeShadowEmitResult, submitted_direct), 104);

        assert_eq!(size_of::<NativeSlotLighting>(), 344);
        assert_eq!(offset_of!(NativeSlotLighting, flags), 40);
        assert_eq!(offset_of!(NativeSlotLighting, lightmap_st), 56);
        assert_eq!(offset_of!(NativeSlotLighting, sh), 88);

        assert_eq!(size_of::<NativeDrawStringIds>(), 204);
        assert_eq!(size_of::<NativeBuiltinLight>(), 352);
        assert_eq!(size_of::<NativeSortingGroupDesc>(), 48);
        assert_eq!(size_of::<NativeSortLevel>(), 16);
    }

    #[test]
    fn refresh_rejects_rect_hierarchy_and_compaction_scrubs_cached_slots() {
        let header = crate::world::create_root(false, 100, 4);
        unsafe {
            let child = crate::hierarchy::append_node(
                &mut *header,
                0,
                [1.0, 2.0, 3.0],
                [0.0, 0.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
                1,
                1,
                0,
                101,
            );
            assert_eq!(child, 1);
            crate::hierarchy::ensure_world(&mut *header, 1, true);

            let mut dt = DrawTable::default();
            let entry = make_entry(10, 20, 2000, 1, 0, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
            let mut seq = 0i64;
            dt.set_slot(
                0,
                1,
                DRAW_SLOT_NATIVE,
                header,
                1,
                1,
                &[entry],
                None,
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
            assert_eq!(dt.slots[0].kind, DRAW_SLOT_NATIVE);
            assert!(dt.refresh_slot_transform(0, true));

            (*header).flags |= HIERARCHY_FLAG_HAS_RECT;
            assert!(!dt.refresh_slot_transform(0, true));
            (*header).flags &= !HIERARCHY_FLAG_HAS_RECT;
            assert!(dt.refresh_slot_transform(0, true));

            dt.scrub_transform_header(header);
            assert_eq!(dt.slots[0].kind, DRAW_SLOT_UNCACHED);
            assert!(dt.slots[0].model_header.is_null());

            crate::world::destroy_hierarchy(header);
        }
    }

    #[test]
    fn builtin_spherical_sh_matches_unity_irradiance_and_probe_blending_invalidates_on_move() {
        // 1. Verify directional spherical harmonic light matches Unity's `SphericalHarmonicsL2`
        // (16/17 irradiance normalization + L2 zonal `(z^2 - 1/3)` offset).
        let mut rw = RenderWorld::default();
        let slot = rw.renderers.add(
            0,
            0,
            1,
            1,
            0,
            -1,
            0,
            0,
            ptr::null_mut(),
            0,
            [0.0; 3],
            [0.5; 3],
            [0.0; 3],
            [0.5; 3],
        );
        let dir_light = NativeBuiltinLight {
            tex0: 0,
            tex_b0: 0,
            prepared: crate::light_indexing::NativePreparedLight {
                light_type: LIGHT_TYPE_DIRECTIONAL,
                culling_mask: -1,
                ..Default::default()
            },
            world_to_light: IDENTITY_MATRIX,
            color: [1.0, 0.5, 0.25, 1.0],
            occlusion_selector: [0.0; 4],
            // Light forward = (0, 0, -1) => direction to light = (0, 0, +1).
            forward: [0.0, 0.0, -1.0],
            range: 10.0,
            render_mode: 0,
            kw_kind: 2,
            is_main: 0,
            _pad0: [0; 2],
        };
        let mut store = BuiltinLightStore::default();
        store.set(0, false, [[0.0; 4]; 7], &[dir_light]);
        store.spherical_indices.push((0, 1.0));
        let sh = compute_builtin_spherical_sh(&store, &rw.renderers, slot as usize);
        // For dir = (0, 0, 1), col = (1, 0.5, 0.25), intensity = 0.5 (scale = 1.0):
        // c0 = 2.956793 * 0.2820948 * 0.28209478 = 0.23529412 (= 4/17)
        // c2 = 2.956793 * 0.48860252 * 0.32573497 = 0.47058824 (= 8/17)
        // c6 = 2.956793 * (2/3 * 0.9461747) * 0.07884789 = 0.14705883 (= 5/34)
        // SHAr = (0, 0, c2, c0 - c6), SHBr = (0, 0, 3*c6, 0), SHC = (0, 0, 0, 0)
        assert!(
            (sh[0][2] - (8.0 / 17.0)).abs() < 1e-5,
            "SHAr.z={}",
            sh[0][2]
        );
        assert!(
            (sh[0][3] - ((4.0 / 17.0) - (5.0 / 34.0))).abs() < 1e-5,
            "SHAr.w={}",
            sh[0][3]
        );
        assert!(
            (sh[3][2] - (15.0 / 34.0)).abs() < 1e-5,
            "SHBr.z={}",
            sh[3][2]
        );
        // Control at z = 0 (dir = (1, 0, 0)): SHAr.w MUST be positive (~0.30882353), NOT negative!
        store.lights[0].forward = [-1.0, 0.0, 0.0];
        let sh_x = compute_builtin_spherical_sh(&store, &rw.renderers, slot as usize);
        assert!(
            (sh_x[0][3] - (21.0 / 68.0)).abs() < 1e-5,
            "SHAr.w(x)={}",
            sh_x[0][3]
        );
        assert!(
            (sh_x[3][2] - (-15.0 / 68.0)).abs() < 1e-5,
            "SHBr.z(x)={}",
            sh_x[3][2]
        );

        // 2. Verify `SLOT_LIGHT_USES_PROBE_BLENDING` invalidates cached slot on transform move.
        unsafe {
            let header = crate::world::create_root(false, 200, 4);
            let child = crate::hierarchy::append_node(
                &mut *header,
                0,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
                1,
                1,
                0,
                201,
            ) as u32;
            crate::hierarchy::ensure_world(&mut *header, child, true);
            let ver0 = *(*header).versions.add(child as usize);

            let mut dt = DrawTable::default();
            let entry = make_entry(10, 20, 2000, 1, 0, 0, 0, ENTRY_FLAG_HAS_MODEL, 1);
            let mut seq = 0i64;
            let probe_light = NativeSlotLighting {
                flags: SLOT_LIGHT_USES_PROBE_BLENDING | SLOT_LIGHT_HAS_SH,
                ..Default::default()
            };
            // Slot 0: uses probe blending; Slot 1 (control): static/no probe blending.
            dt.set_slot(
                0,
                1,
                DRAW_SLOT_NATIVE,
                header,
                child,
                ver0,
                &[entry],
                Some(&probe_light),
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
            dt.set_slot(
                1,
                1,
                DRAW_SLOT_NATIVE,
                header,
                child,
                ver0,
                &[entry],
                None,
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
            // Stationary: both stay cached.
            assert!(dt.refresh_slot_transform(0, true));
            assert!(dt.refresh_slot_transform(1, true));

            // Move node -> version increments: probe-blended slot invalidates (false), control updates in-place (true).
            *(*header).local_pos.add(child as usize) = [5.0, 0.0, 0.0];
            crate::hierarchy::mark_subtree_dirty(&mut *header, child, true);
            assert!(!dt.refresh_slot_transform(0, true));
            assert!(dt.refresh_slot_transform(1, true));
            crate::world::destroy_hierarchy(header);
        }

        // 3. Verify `SortingGroupTable::sync` clears stale `level_ranges` on shrink.
        let mut sgt = crate::render_world::SortingGroupTable::default();
        let g = crate::render_world::NativeSortingGroupDesc {
            instance_id: 1,
            sorting_layer_value: 2,
            sorting_order: 3,
            parent_group_slot: -1,
            enabled: 1,
            ..Default::default()
        };
        sgt.sync(&[g, g]);
        sgt.prepare_for_camera([0.0; 3], [0.0, 0.0, 1.0], 0, true);
        assert_eq!(sgt.level_range(0), (0, 1));
        sgt.sync(&[g]);
        assert_eq!(sgt.level_range(0), (0, 0));
    }
}
