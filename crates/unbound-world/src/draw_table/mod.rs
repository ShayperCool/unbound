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

mod collect;
mod emit;
mod encode;
mod lighting;
mod sort_compare;
mod sort_dispatch;
mod sort_msd;
mod sort_radix;
mod table;
mod types;

#[cfg(test)]
mod tests;

pub use collect::{collect_and_emit_visible, cull_and_emit_shadow_split, sort_and_emit_mixed};
pub use lighting::{BuiltinLightStore, NativeBuiltinLight, PerObjectLightStore};
pub use sort_dispatch::sort_keys_in_place;
pub use table::DrawTable;
pub use types::{
    DRAW_SLOT_FALLBACK, DRAW_SLOT_NATIVE, DRAW_SLOT_SKIP, DRAW_SLOT_UNCACHED, DirectStreamSink,
    DrawSlotMeta, ENTRY_FLAG_AUTO_INSTANCING, ENTRY_FLAG_HAS_GRAB_PASS, ENTRY_FLAG_HAS_MODEL,
    ENTRY_FLAG_IS_LIT, ENTRY_FLAG_IS_STATIC_BATCHED, ENTRY_FLAG_RECEIVES_SHADOWS,
    ENTRY_FLAG_ROOTLESS_STATIC, ENTRY_FLAG_UNSCALED_MODEL, KW_BIT_DIR_LIGHTMAP_COMBINED,
    KW_BIT_DYNAMIC_LIGHTMAP_ON, KW_BIT_LIGHTMAP_ON, KW_BIT_LIGHTMAP_SHADOW_MIXING,
    KW_BIT_LOD_FADE_CROSSFADE, KW_BIT_SHADOWS_SCREEN, KW_BIT_SHADOWS_SHADOWMASK,
    KW_BIT_UI_CLIP_RECT, KW_BIT_VERTEXLIGHT_ON, MAX_DRAW_TABLES, NativeDrawEntry,
    NativeDrawStringIds, NativeEmitSegment, NativeShadowEmitParams, NativeShadowEmitResult,
    NativeSlotLighting, NativeSortKey, NativeStateOverride, NativeVisibleEmitParams,
    NativeWindProfileRange, NativeWindProfileStore, NativeWindProp, PASS_MODE_BUILTIN_FORWARD,
    PASS_MODE_EXPLICIT, PASS_MODE_SRP_TAGGED, PER_OBJECT_LIGHT_DATA, PER_OBJECT_LIGHT_INDICES,
    PER_OBJECT_LIGHT_PROBE, PER_OBJECT_LIGHT_PROBE_PROXY_VOLUME, PER_OBJECT_LIGHTMAPS,
    PER_OBJECT_MOTION_VECTORS, PER_OBJECT_OCCLUSION_PROBE, PER_OBJECT_REFLECTION_PROBE_DATA,
    PER_OBJECT_REFLECTION_PROBES, PER_OBJECT_SHADOW_MASK, SLOT_LIGHT_BAKED_STATIC_ST,
    SLOT_LIGHT_DIRECTIONAL, SLOT_LIGHT_HAS_LIGHTMAP, SLOT_LIGHT_HAS_OCCLUSION,
    SLOT_LIGHT_HAS_REFLECTION, SLOT_LIGHT_HAS_SH, SLOT_LIGHT_HAS_SHADOWMASK,
    SLOT_LIGHT_USES_PROBE_BLENDING, SLOT_LIGHT_ZERO_SH, SORT_CRITERIA_BACK_TO_FRONT,
    SORT_CRITERIA_CANVAS_ORDER, SORT_CRITERIA_NONE, SORT_CRITERIA_OPTIMIZE_STATE_CHANGES,
    SORT_CRITERIA_QUANTIZED_FRONT_TO_BACK, SORT_CRITERIA_RENDER_QUEUE,
    SORT_CRITERIA_RENDERER_PRIORITY, SORT_CRITERIA_SORTING_LAYER, SORT_FLAG_SKIP_SORT,
    SORT_KEY_FLAG_GRAB_PASS, SORT_MODE_BUILTIN_CAMERA, SORT_MODE_BUILTIN_NO_DISTANCE_SORT,
    has_direct_stream_sink, set_direct_stream_sink,
};

pub(crate) use sort_radix::SortScratch;
