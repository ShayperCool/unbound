use crate::culling::NativePlane;
use crate::hierarchy::TransformHierarchyHeader;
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
pub const ENTRY_FLAG_HAS_GRAB_PASS: u32 = 1 << 6;
/// Bone-skinned pass draw: model matrix is the root bone's unscaled rigid TRS (position +
/// rotation, scale = 1) while `mirrored` still tracks `SkinRoot.localToWorldMatrix` determinant < 0.
pub const ENTRY_FLAG_UNSCALED_MODEL: u32 = 1 << 7;

/// `NativeSortKey::sort_flags` bit: draw's shader declares a `GrabPass`.
pub const SORT_KEY_FLAG_GRAB_PASS: u16 = 1 << 0;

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
pub const SORT_MODE_BUILTIN_NO_DISTANCE_SORT: u32 = 1 << 17;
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

pub(super) const GFX_OP_KEYWORD: u8 = 8;
pub(super) const GFX_OP_DRAW: u8 = 9;
pub(super) const GFX_OP_STATE_OVERRIDE: u8 = 18;
pub(super) const GFX_OP_INSTANCED_BATCH: u8 = 45;
pub(super) const GFX_OP_DRAW_INDEX_RANGE: u8 = 46;
pub(super) const GFX_OP_DRAW_INDEX_RANGES: u8 = 52;
/// `op::DRAW` flag bit matching `unbound_render::commands::Draw.clip.is_some()`.
pub(super) const GFX_DRAW_FLAG_CLIP: u8 = 1;
/// `op::DRAW` flag bit matching `unbound_render::commands::Draw.flip_winding`.
pub(super) const GFX_DRAW_FLAG_FLIP_WINDING: u8 = 4;
/// `op::DRAW` flag bit matching `unbound_render::commands::DRAW_FLAG_REUSE_PROPERTIES`.
pub(super) const GFX_DRAW_FLAG_REUSE_PROPERTIES: u8 = 32;
pub(super) const GFX_PROP_VECTOR_KIND: u8 = 1;
pub(super) const GFX_PROP_TEXTURE_KIND: u8 = 2;
pub(super) const GFX_PROP_MATRIX_KIND: u8 = 4;
pub(super) const GFX_PROP_ARRAY_KIND: u8 = 6;
pub(super) const GFX_FORWARD_PASSES: i32 = -1;
pub(super) const GFX_TAGGED_PASSES: i32 = -3;
pub(super) const INSTANCED_BATCH_HAS_LIGHTMAP_ST: u8 = 1;
pub(super) const MAX_GPU_INSTANCES_PER_BATCH: usize = 64;
pub(super) const MAX_PER_OBJECT_LIGHTS: usize = 8;
pub(super) const BUILTIN_SLOT_MASK: u32 = 0x7FFF_FFFF;
pub(super) const LIGHT_TYPE_DIRECTIONAL: i32 = 1;
pub(super) const RENDER_MODE_FORCE_PIXEL: i32 = 1;
pub(super) const RENDER_MODE_FORCE_VERTEX: i32 = 2;
pub(super) const FADE_GAP_LIMIT: f32 = 1000.0;
pub(super) const FADE_GAP_EPSILON: f32 = 0.001;

pub(super) const IDENTITY_MATRIX: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, // col 0
    0.0, 1.0, 0.0, 0.0, // col 1
    0.0, 0.0, 1.0, 0.0, // col 2
    0.0, 0.0, 0.0, 1.0, // col 3
];

pub(super) const DEFAULT_TEX_ST: [f32; 4] = [1.0, 1.0, 0.0, 0.0];
pub(super) const ZERO_VEC4: [f32; 4] = [0.0, 0.0, 0.0, 0.0];
pub(super) const ZERO_SH_C: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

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
    /// Optional 1-based index into `RenderWorld::wind_profiles` (`0` = no SpeedTree wind).
    pub wind_profile_id: u32,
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
    pub(super) fn same_reflection(&self, other: &Self) -> bool {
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
    pub(super) fn same_sh_and_occlusion(&self, other: &Self) -> bool {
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

/// One `(GfxStream string ID, float4)` wind shader property inside [`NativeWindProfileStore`].
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NativeWindProp {
    pub str_id: u32,
    pub value: [f32; 4],
}

/// Slice range inside [`NativeWindProfileStore::props`] for one wind profile ID.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NativeWindProfileRange {
    pub offset: u32,
    pub len: u32,
}

/// Per-frame table of shared SpeedTree wind uniform sets synced once per frame from managed
/// `SpeedTreeWindSystem` so eligible wind trees stay on the zero-C#-replay native `DrawTable` path.
#[derive(Default)]
pub struct NativeWindProfileStore {
    pub ranges: Vec<NativeWindProfileRange>,
    pub props: Vec<NativeWindProp>,
}

impl NativeWindProfileStore {
    pub fn clear(&mut self) {
        self.ranges.clear();
        self.ranges.shrink_to_fit();
        self.props.clear();
        self.props.shrink_to_fit();
    }

    pub fn set(&mut self, ranges: &[NativeWindProfileRange], props: &[NativeWindProp]) {
        self.ranges.clear();
        self.ranges.extend_from_slice(ranges);
        self.props.clear();
        self.props.extend_from_slice(props);
    }

    #[inline]
    pub fn props_for(&self, profile_id: u32) -> &[NativeWindProp] {
        if profile_id == 0 {
            return &[];
        }
        let Some(range) = self.ranges.get(profile_id as usize) else {
            return &[];
        };
        let start = range.offset as usize;
        let end = start.saturating_add(range.len as usize);
        if end <= self.props.len() {
            &self.props[start..end]
        } else {
            &[]
        }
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
/// Wire-compatible per-tag `RenderStateBlock` override stored per `DrawTable` and emitted as
/// `Command::StateOverride` when consecutive native draws switch tagged state blocks.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NativeStateOverride {
    pub mask: u32,
    pub offset_units: i32,
    pub offset_factor: f32,
    pub blend: [u8; 7],
    pub cull: u8,
    pub conservative: u8,
    pub zwrite: u8,
    pub ztest: u8,
    pub stencil_enabled: u8,
    pub stencil_ref: u8,
    pub stencil_read_mask: u8,
    pub stencil_write_mask: u8,
    pub _pad0: u8,
    pub stencil: [u8; 8],
}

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
    /// 1-based index into `DrawTable::tagged_blocks` (`0` = no tagged state override).
    pub tagged_block_idx: u32,
    /// Signed Unity `Material.GetInstanceID()` used as transparent sort tie-breaker before sequence.
    pub material_instance_id: i32,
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
    pub sort_flags: u16,
    pub material_instance_id: i32,
    pub _pad0: u32,
}

impl NativeSortKey {
    /// Fast opaque state-optimized key comparison (used when `!back_to_front && optimize_state
    /// && !use_priority && !any_groups`).
    #[inline(always)]
    pub(super) fn cmp_opaque_state(&self, other: &Self) -> Ordering {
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
#[derive(Clone, Copy, Debug)]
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
    /// When non-zero, stamps `scissor` (`[x, y, width, height]`) and `GFX_DRAW_FLAG_CLIP` on every emitted draw.
    pub has_scissor: u8,
    /// When non-zero, keeps `ShadowCastingMode::ShadowsOnly` renderers (used by Built-in `DrawCasters`).
    pub include_shadows_only: u8,
    /// Optional number of inward-facing split culling planes (`0..=10`) pointed to by `cull_planes`.
    pub cull_plane_count: u8,
    pub _pad0: [u8; 3],
    pub scissor: [f32; 4],
    /// Optional pointer to `cull_plane_count` `NativePlane`s for per-split caster culling.
    pub cull_planes: *const NativePlane,
}

impl Default for NativeVisibleEmitParams {
    fn default() -> Self {
        Self {
            sequence_start: 0,
            stamp: 0,
            layer_mask: 0,
            rendering_layer_mask: 0,
            range_low: 0,
            range_high: 0,
            sorting_criteria: 0,
            per_object_data: 0,
            global_keyword_bits: 0,
            default_rendering_layer_mask: 0,
            rendering_layer_str_id: 0,
            cam_pos: [0.0; 3],
            cam_axis: [0.0; 3],
            sorting_layer_min: 0,
            sorting_layer_max: 0,
            all_sorting_layers: 0,
            exclude_motion_object: 0,
            use_queue: 0,
            use_front_to_back: 0,
            optimize_state: 0,
            allow_auto_instancing: 0,
            srp_batcher_set_pass: 0,
            can_direct_emit: 0,
            distance_axis_mode: 0,
            transform_measured: 0,
            bounds_measured: 0,
            pass_mode: 0,
            direct_submit: 0,
            strip_slot_bits: 0,
            has_scissor: 0,
            include_shadows_only: 0,
            cull_plane_count: 0,
            _pad0: [0; 3],
            scissor: [0.0; 4],
            cull_planes: ptr::null(),
        }
    }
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
    /// When non-zero, stamps `scissor` (`[x, y, width, height]`) and `GFX_DRAW_FLAG_CLIP` on every emitted draw.
    pub has_scissor: u8,
    pub _pad0: [u8; 2],
    pub scissor: [f32; 4],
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
