//! Executes the rendering command stream (render_commands) on the GPU, on the thread that submits
//! it: each submission is planned (targets, passes, pipelines, uniforms, bind groups), encoded and
//! queued at once, so later commands, `read_pixels` and the next frame see its results in order.
//! The screen is a ring of offscreen targets; a completed frame's target is handed to the window
//! (`Presented`), which the render world shows.
pub(super) mod compute;
mod mesh_buffers;
#[cfg(target_os = "macos")]
pub(crate) mod metal_timing;
#[path = "mipmaps.rs"]
mod mipmaps;
mod msaa;
mod plugins;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod plugins_metal;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use plugins_metal::{
    commit_outside as commit_metal_plugin_outside, provide_metal_plugin_interfaces,
    set_render_buffer_texture_resolver,
};
#[cfg(target_os = "linux")]
mod plugins_vulkan;
#[cfg(target_os = "linux")]
pub use plugins_vulkan::provide_interfaces as provide_vulkan_plugin_interfaces;
#[cfg(target_os = "linux")]
pub use plugins_vulkan::provide_interfaces_elsewhere as provide_vulkan_plugin_interfaces_elsewhere;
mod bindings;
mod copy_blit;
mod draw;
mod encode;
mod execute;
mod precompile;
pub(crate) mod readback;
pub(super) mod staging;
mod targets;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod tests_gpu;
#[cfg(test)]
mod tests_perf;
#[cfg(test)]
mod tests_tile_opt;
mod uploads;
pub(crate) mod vulkan_timing;
mod warmup;

use bindings::*;
use copy_blit::*;
pub(crate) use draw::strip_index;
use draw::*;
use targets::*;
use uploads::*;

use super::{
    compiled,
    device::{DeviceConventions, mirror_compare},
    pipelines::{ClearKey, DEPTH_FORMAT, DRAW_SLOT, PipelineKey, Pipelines},
    resources::{self, GpuMesh, GpuTexture, SamplerKey},
};

use crate::materials::{ResolvedMaterial, Resolver};
use crate::protocol::{
    PropName, TextureReadOptions,
    commands::{self, Command, CommandBatch},
    handle, owned, texture_format,
};
use bytemuck::{Pod, Zeroable};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::{
    collections::VecDeque,
    ops::Range,
    sync::{Arc, Mutex},
    time::Instant,
};
use unbound_shaders::SampleKind;

/// Resource changes, applied in order with the commands.
#[derive(Debug)]
pub enum Upload {
    UploadMesh(u64, owned::Mesh),
    UploadMeshPrepacked(u64, owned::PrepackedMesh),
    UploadMeshPrepackedBatch(Vec<(u64, owned::PrepackedMesh)>),
    UploadMeshDeformed {
        handle: u64,
        positions: Vec<crate::protocol::Vector3>,
        normals: Vec<crate::protocol::Vector3>,
        tangents: Vec<crate::protocol::Vector4>,
    },
    UploadMeshDeformedNative {
        handle: u64,
        snapshot: Arc<unbound_world::skinning::DeformedOutputSnapshot>,
    },
    ReleaseMesh(u64),
    UploadTexture(u64, owned::Texture),
    TextureMipBias(u64, f32),
    TextureSampler(u64, [i32; 5]),
    /// The most top mips the mipmap limit may drop from a texture, or (true) the mips it dropped
    /// for good (`texture-mipmap-limit`).
    TextureMipLimit(u64, u32, bool),
    ReleaseTexture(u64),
    UpdateMaterial(u64, owned::Material),
    ReleaseMaterial(u64),
}

/// The global buffer or texture that holds the random write target at a UAV register (its number
/// follows; the managed `Graphics.SetRandomWriteTarget` sets it).
const RANDOM_WRITE_TARGET: &str = "<RandomWriteTarget>";

/// Static property names for UAV registers `0..8`, avoiding per-draw `format!` allocations.
const RANDOM_WRITE_TARGET_NAMES: [&str; 8] = [
    "<RandomWriteTarget>0",
    "<RandomWriteTarget>1",
    "<RandomWriteTarget>2",
    "<RandomWriteTarget>3",
    "<RandomWriteTarget>4",
    "<RandomWriteTarget>5",
    "<RandomWriteTarget>6",
    "<RandomWriteTarget>7",
];

fn random_write_target_register(name: &str) -> Option<usize> {
    let r: usize = name.strip_prefix(RANDOM_WRITE_TARGET)?.parse().ok()?;
    (r < RANDOM_WRITE_TARGET_NAMES.len()).then_some(r)
}

/// Target color-space parameters required for direct-to-swapchain rendering of a command batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectSwapchainPlan {
    pub size: (u32, u32),
    pub color_space: i32,
    pub expected_format: wgpu::TextureFormat,
}

/// Acquired swapchain color target bound transiently for one direct-to-swapchain frame.
pub struct DirectSwapchainTarget {
    pub view: wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub size: (u32, u32),
}

/// Shared depth/stencil buffer backing the screen target across both offscreen and
/// direct-to-swapchain frames so direct frames never allocate unused 4x offscreen color targets.
pub(super) struct ScreenDepth {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) depth: wgpu::TextureView,
    pub(super) depth_texture: wgpu::Texture,
    pub(super) depth_sample: wgpu::TextureView,
}

/// The latest complete frame, for the window.
#[derive(Clone)]
pub struct Presented {
    pub color: wgpu::TextureView,
    pub color_space: i32,
    pub size: (u32, u32),
    pub fixed_game_view: bool,
    /// The screen's rows are stored top-down (see `DeviceConventions::top_down`).
    pub top_down: bool,
    /// Changes with every frame (bind groups compare it).
    pub frame: u64,
    /// True when the frame was rendered by the Editor Scene View camera; false for Game View.
    pub is_scene_view: bool,
    /// Per-frame native renderer counters collected during command encoding.
    pub stats: crate::RenderStats,
    /// Which target of the ring it is.
    pub slot: usize,
}

/// GPU texture published directly from `UnityRenderer` into the Editor's Inspector Bottom Preview
/// Pane with zero CPU pixel readback.
#[derive(Clone)]
pub struct PublishedPreviewTexture {
    pub handle: u64,
    pub texture: wgpu::Texture,
    pub width: u32,
    pub height: u32,
    pub mip_count: u32,
    /// True when row 0 is at the top of the texture (bottom-up Unity textures set `false`).
    pub top_down: bool,
    /// True when sampling `texture` directly returns already-gamma-encoded values (no `linear_to_gamma`
    /// needed for an `Rgba8Unorm` egui preview target).
    pub gamma_source: bool,
    /// True when this texture is an `Alpha8` texture (stored in 1-byte `R8Unorm` GPU memory).
    pub alpha_only: bool,
    pub is_render_target: bool,
    pub generation: u64,
}

/// Where draws go.
#[derive(Clone)]
struct Target {
    /// First color attachment (none for a depth-only render target).
    color: Option<wgpu::TextureView>,
    depth_slice: Option<u32>,
    /// A multisampled target's resolve: the texture's own view.
    resolve: Option<wgpu::TextureView>,
    samples: u32,
    depth: Option<wgpu::TextureView>,
    /// The depth buffer's format (with `depth`).
    depth_format: Option<wgpu::TextureFormat>,
    /// First color attachment's format (none for a depth-only render target).
    format: Option<wgpu::TextureFormat>,
    alpha_one: bool,
    width: u32,
    height: u32,
    /// Bound `(layer, mip)` subresource of the primary target (used by `same_target` even for
    /// depth-only targets without a color texture).
    subresource: (u32, u32),
    /// The screen of this frame (first use clears it).
    screen: bool,
    /// Stored as the screen is (the screen, or the render texture standing for it): drawn with
    /// the projection unflipped, its rows top-down where the device stores the screen so.
    screen_like: bool,
    /// Further colors (multiple render targets), at the outputs after the first.
    extra: Vec<ExtraColor>,
    /// The single-sample texture (and layer) holding what is drawn, which copies read.
    texture: Option<(wgpu::Texture, u32, u32)>,
    auto_mips: bool,
    defer_mips: Option<(wgpu::TextureFormat, wgpu::MetalPackedFormat)>,
    /// The channel bits its texture keeps of what is drawn (`owned::PACKED_*`; 0: none, the
    /// screen's case).
    packed: u8,
    /// Native Metal 16-bit packed pixel format when active on the primary color attachment.
    native_packed: wgpu::MetalPackedFormat,
    /// True when the primary color target's MSAA texture may be bound directly (`bind_ms`).
    color_bind_ms: bool,
    /// True when the primary color target is shared with a native plugin.
    color_plugin_shared: bool,
    /// True when the depth target's MSAA texture may be bound directly (`bind_ms`).
    depth_bind_ms: bool,
    /// True when the depth target is shared with a native plugin.
    depth_plugin_shared: bool,
    /// Precomputed pipeline-key attachment metadata (computed once per `SetTarget`).
    cached_extra_formats: [Option<wgpu::TextureFormat>; 7],
    cached_packed_formats: [wgpu::MetalPackedFormat; 8],
    any_alpha_one: bool,
    alpha_one_mask: u8,
    /// Interned ID for `format_key()` in `RenderTargetState::target_format_ids` (0 = uninterned).
    format_id: u32,
}

/// A further color of a target.
#[derive(Clone)]
struct ExtraColor {
    color: wgpu::TextureView,
    depth_slice: Option<u32>,
    resolve: Option<wgpu::TextureView>,
    format: wgpu::TextureFormat,
    alpha_one: bool,
    texture: Option<(wgpu::Texture, u32, u32)>,
    auto_mips: bool,
    defer_mips: Option<(wgpu::TextureFormat, wgpu::MetalPackedFormat)>,
    packed: u8,
    native_packed: wgpu::MetalPackedFormat,
    color_bind_ms: bool,
    color_plugin_shared: bool,
}

impl Target {
    fn refresh_cached_formats(&mut self) {
        let mut formats = [None; 7];
        for (slot, e) in formats.iter_mut().zip(&self.extra) {
            *slot = Some(e.format);
        }
        let mut packed = [wgpu::MetalPackedFormat::None; 8];
        packed[0] = self.native_packed;
        for (slot, e) in packed[1..].iter_mut().zip(&self.extra) {
            *slot = e.native_packed;
        }
        self.cached_extra_formats = formats;
        self.cached_packed_formats = packed;
        let mut alpha_one_mask = u8::from(self.alpha_one);
        for (i, e) in self.extra.iter().enumerate() {
            if e.alpha_one && i + 1 < 8 {
                alpha_one_mask |= 1u8 << (i + 1);
            }
        }
        self.alpha_one_mask = alpha_one_mask;
        self.any_alpha_one = alpha_one_mask != 0;
    }

    #[inline]
    fn format_key(&self) -> TargetFormatKey {
        TargetFormatKey {
            format: self.format,
            depth: self.depth_format,
            samples: self.samples,
            extra: self.cached_extra_formats,
            packed: self.cached_packed_formats,
            alpha_one_mask: self.alpha_one_mask,
        }
    }

    /// The further colors' formats, as pipeline keys carry them.
    #[inline]
    fn extra_formats(&self) -> [Option<wgpu::TextureFormat>; 7] {
        self.cached_extra_formats
    }

    /// Native Metal 16-bit packed pixel formats for color slots `0..8`.
    #[inline]
    pub(super) fn packed_formats(&self) -> [wgpu::MetalPackedFormat; 8] {
        self.cached_packed_formats
    }

    fn has_native_packed(&self) -> bool {
        self.native_packed != wgpu::MetalPackedFormat::None
            || self
                .extra
                .iter()
                .any(|e| e.native_packed != wgpu::MetalPackedFormat::None)
    }
}

/// Coalesced non-contiguous static-batched index ranges attached to one [`PlannedDraw`].
#[derive(Debug, Clone, Copy)]
struct MultiDrawBatch {
    /// Byte offset inside `BatchState::multi_draw_indirect_buf` (`range_count` × 20-byte entries).
    indirect_byte_offset: u64,
    /// Fallback `(first_index, index_count)` slice inside `BatchState::multi_draw_ranges`.
    range_start: u32,
    range_count: u32,
    /// Total index count summed across all ranges (for exact `RenderStats::triangles` reporting).
    total_indices: u64,
}

#[derive(Default)]
struct PlannedDrawRare {
    /// External index buffer overriding `mesh.index` (`Command::DrawIndices`).
    override_index: Option<(wgpu::Buffer, wgpu::IndexFormat)>,
    /// Counts read on the GPU: the arguments buffer, its offset, whether indexed.
    indirect: Option<(wgpu::Buffer, u64, bool)>,
    /// Coalesced non-contiguous static-batched index ranges drawn from `multi_draw_indirect_buf`.
    multi_draw: Option<MultiDrawBatch>,
    /// A BatchRendererGroup draw's instance data window, copied into its uniform block before
    /// the draw (uniform buffer mode, [`super::dots::window`]).
    window: Option<WindowCopy>,
    /// Optional Frame Debugger metadata; `None` whenever Frame Debugger is disabled (zero allocs).
    debug_meta: Option<crate::frame_debugger::FrameDebugDrawMeta>,
}

/// Bit flags packed into [`PlannedDraw::draw_flags`] (zero struct-size overhead).
pub(super) const DRAW_FLAG_WRITES_BUFFERS: u8 = 1 << 0;
pub(super) const DRAW_FLAG_WRITES_DEPTH: u8 = 1 << 1;
pub(super) const DRAW_FLAG_WRITES_STENCIL: u8 = 1 << 2;
pub(super) const DRAW_FLAG_BLENDED: u8 = 1 << 3;
pub(super) const DRAW_FLAG_ORDER_SENSITIVE_ZTEST: u8 = 1 << 4;

struct PlannedDraw {
    bindings: DrawBindings,
    /// Shared immutable GPU vertex/index buffers and section offsets for the mesh version.
    mesh: Arc<resources::GpuMeshBuffers>,
    /// Rare per-draw fields (indirect args, multi-draw, DOTS window, override indices, frame debug)
    /// boxed out-of-line so ordinary draws stay compact in L1/L2 cache.
    rare: Option<Box<PlannedDrawRare>>,
    /// The compiled program: its id and the frame-buffer offsets of its uniform bindings.
    program: (u32, compiled::DrawOffsets),
    viewport: [f32; 4],
    scissor: [u32; 4],
    range: Range<u32>,
    base_vertex: i32,
    /// The vertex the vertex buffers are bound from, in place of a positive base vertex where
    /// `SV_VertexID` leaves the base vertex out (`DeviceConventions::vertex_id_from_draw_start`).
    first_bound_vertex: u32,
    offset: u32,
    stencil_ref: u32,
    /// Instances drawn (SV_InstanceID 0..n).
    instances: u32,
    first_instance: u32,
    /// 8-bit `VERTEX_STREAM_*` mask of streams declared by `pipeline`.
    vertex_stream_mask: u8,
    /// Packed `DRAW_FLAG_*` bits (writable storage buffers, depth write, stencil write).
    draw_flags: u8,
}

impl PlannedDraw {
    #[inline]
    fn writes_buffers(&self) -> bool {
        self.draw_flags & DRAW_FLAG_WRITES_BUFFERS != 0
    }

    #[inline]
    fn writes_depth(&self) -> bool {
        self.draw_flags & DRAW_FLAG_WRITES_DEPTH != 0
    }

    #[inline]
    fn writes_stencil(&self) -> bool {
        self.draw_flags & DRAW_FLAG_WRITES_STENCIL != 0
    }

    #[inline]
    fn rare_mut(&mut self) -> &mut PlannedDrawRare {
        self.rare
            .get_or_insert_with(|| Box::new(PlannedDrawRare::default()))
    }

    #[inline]
    fn has_indirect(&self) -> bool {
        self.rare.as_ref().is_some_and(|r| r.indirect.is_some())
    }

    #[inline]
    fn take_window(&mut self) -> Option<WindowCopy> {
        self.rare.as_mut().and_then(|r| r.window.take())
    }

    #[inline]
    fn set_indirect(&mut self, indirect: Option<(wgpu::Buffer, u64, bool)>) {
        if let Some(ind) = indirect {
            self.rare_mut().indirect = Some(ind);
        } else if let Some(r) = self.rare.as_mut() {
            r.indirect = None;
        }
    }

    #[inline]
    fn set_multi_draw(&mut self, md: MultiDrawBatch) {
        self.rare_mut().multi_draw = Some(md);
    }

    #[inline]
    fn set_override_index(&mut self, index: wgpu::Buffer, format: wgpu::IndexFormat) {
        self.rare_mut().override_index = Some((index, format));
    }
}

/// What a draw plans, in its passes' order.
enum Planned {
    Draw(PlannedDraw),
    /// A `GrabPass`: the target copied into the texture, which the passes after it read.
    Grab(Copy),
    /// A texture's values converted for the pass after it (integer bits), after any grab
    /// before that pass.
    Convert(DepthCopy),
}

enum PassItem {
    /// A clear drawn over the viewport: pipeline, uniform offset, viewport, stencil reference.
    Clear(wgpu::RenderPipeline, u32, [f32; 4], u32),
    Draw(PlannedDraw),
}

/// The work of a submission, in order.
enum Op {
    Pass(Pass),
    Copy(Copy),
    DepthCopy(DepthCopy),
    DepthBlit(DepthBlit),
    Desaturate(DesaturateOp),
    SelectionOutline(SelectionOutlineOp),
    Dispatch(compute::DispatchOp),
    BufferCopy(compute::BufferCopyOp),
    /// A coalesced CPU-to-GPU buffer write copied from the submission's staging buffer in order.
    StageCopy(StageCopy),
    /// An indirect draw's arguments copied into the pooled arguments buffer before the draw,
    /// where nothing earlier in the open pass could have written them.
    IndirectArgs(ArgsCopy),
    /// A draw's instance data window, where it could not be hoisted before the draw's pass.
    Window(WindowCopy),
    Mips(
        wgpu::Texture,
        wgpu::TextureFormat,
        wgpu::MetalPackedFormat,
        u32,
    ),
    /// An asynchronous GPU buffer or texture readback copy encoded in strict command order.
    AsyncReadback(Option<readback::PendingReadback>),
}

/// Zero-allocation inline storage for per-MRT load ops (`target.extra.len() <= 7`).
#[derive(Clone, Copy, Debug)]
pub(super) struct ExtraColorLoads {
    loads: [wgpu::LoadOp<wgpu::Color>; 7],
    len: u8,
}

impl ExtraColorLoads {
    #[inline]
    pub(super) const fn new() -> Self {
        Self {
            loads: [wgpu::LoadOp::Load; 7],
            len: 0,
        }
    }

    #[inline]
    pub(super) fn fill(op: wgpu::LoadOp<wgpu::Color>, len: usize) -> Self {
        debug_assert!(len <= 7);
        let n = len.min(7);
        Self {
            loads: [op; 7],
            len: n as u8,
        }
    }
}

impl std::ops::Deref for ExtraColorLoads {
    type Target = [wgpu::LoadOp<wgpu::Color>];

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.loads[..self.len as usize]
    }
}

impl std::ops::DerefMut for ExtraColorLoads {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.loads[..self.len as usize]
    }
}

/// A render pass being built: consecutive commands on one target.
struct Pass {
    native_depth: Option<DepthBlit>,
    target: Arc<Target>,
    /// The previous frame's screen, copied into the frame's screen before the pass when it loads
    /// its color (the frame's first use of the screen).
    seed: Option<wgpu::Texture>,
    color_load: wgpu::LoadOp<wgpu::Color>,
    /// Per-attachment load ops for `target.extra` when a preceding clear-only pass was folded
    /// into one or more MRT attachments; empty means every extra attachment shares `color_load`.
    extra_color_loads: ExtraColorLoads,
    /// Depth and stencil clear values; `None` loads them.
    depth_clear: Option<(f32, u32)>,
    items: Vec<PassItem>,
    /// Indirect arguments copied before the pass begins (see [`ArgsCopy`]).
    args: Vec<ArgsCopy>,
    /// Instance data windows copied before the pass begins (see [`WindowCopy`]).
    windows: Vec<WindowCopy>,
    /// A draw in the pass binds a buffer it can write: later indirect arguments may depend on
    /// it, so they are copied after the pass instead.
    writes_buffers: bool,
    /// At least one draw or in-pass clear in this pass has `depth_write_enabled == true`.
    writes_depth: bool,
    /// At least one draw or in-pass clear in this pass writes the stencil buffer.
    writes_stencil: bool,
    /// Whether MSAA write tracking has already been marked for this pass's target.
    msaa_marked: bool,
    /// Whether the current target's depth attachment has already been marked dirty for this pass.
    depth_marked: bool,
}

/// The state commands set for those after them.
struct State {
    target: Option<Arc<Target>>,
    viewport: [f32; 4],
    /// Cached `(target_w, target_h, clamped_viewport, clamped_scissor)` for `viewport`.
    cached_viewport: Option<(u32, u32, [f32; 4], [u32; 4])>,
    view: [f32; 16],
    projection: [f32; 16],
    /// Cached `(flipped, gpu_projection)` for `projection` so consecutive draws skip recomputing
    /// `conventions.gpu_projection`.
    cached_gpu_projection: Option<(bool, [f32; 16])>,
    /// The matrices and optional explicit `[near, far]` clip planes of the last camera setup
    /// ([`commands::camera::PROPERTIES`]), for the camera built-ins; none yet: the current ones.
    camera: Option<([f32; 16], [f32; 16], Option<[f32; 2]>)>,
    overlay: bool,
    /// Front and back culling swap (`commands::camera::INVERT_CULLING`).
    invert_culling: bool,
    /// Triangles draw as lines (`commands::camera::WIREFRAME`).
    wireframe: bool,
    /// Triangles draw as points (`commands::camera::POINT_MODE`).
    point_mode: bool,
    /// Pre-packed `pack_state_flags(overlay, invert_culling, wireframe, point_mode)`.
    state_flags: u8,
    /// sRGB targets bound from now on store colors unconverted (`NO_SRGB_WRITE`).
    no_srgb_write: bool,
    /// The OpenGL Core window framebuffer can be sRGB even in a Gamma project.
    gamma_framebuffer_srgb: bool,
    /// The global depth bias: units, slope factor (`CommandBuffer.SetGlobalDepthBias`).
    depth_bias: [f32; 2],
    gizmo_draw: bool,
    /// A renderer list's render state overrides (`RenderStateBlock`).
    state_override: Option<commands::StateOverride>,
    /// Precomputed `state_override_hash(state_override.as_ref())`.
    state_override_hash: u64,
    /// How the next draw runs (`DrawSetup`): instances, arguments buffer, offset, indexed.
    draw_setup: Option<(u32, u64, u32, bool)>,
    instance_multiplier: u32,
    /// The next draw is this instance of a mesh-instancing call (`MeshInstance`).
    mesh_instance: Option<MeshInstanceSlot>,
    /// The next draw is a BatchRendererGroup draw command's (`DotsDraw`).
    dots: Option<commands::DotsDraw>,
    /// Copied visible instance indices for `dots` so a `DotsDraw` followed by `Draw` in a later
    /// `CommandBatch` keeps its slice alive without per-draw allocation.
    dots_visible: Vec<u32>,
    /// The next draw's indices from a buffer (`DrawIndices`): buffer, index size, first, count.
    draw_indices: Option<(u64, u8, u32, u32)>,
    /// How the next draw reads its indices (`DrawShape`).
    draw_shape: Option<DrawShape>,
    /// The next draw is a hardware GPU instanced batch (`InstancedBatch`).
    instanced_batch: Option<commands::InstancedBatch>,
    /// Reusable float buffer for `instanced_batch` (keeps slice alive across batch boundaries).
    instanced_floats: Vec<f32>,
    /// Explicit index range `(first_index, index_count, base_vertex)` for the next draw (`DrawIndexRange`).
    draw_index_range: Option<(u32, u32, i32)>,
    /// Non-contiguous static-batched `(first_index, index_count)` pairs for the next draw (`DrawIndexRanges`).
    draw_index_ranges: Vec<u32>,
}

/// A draw's place in a mesh-instancing call replayed as one draw per instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MeshInstanceSlot {
    /// Its logical instance ID, and the element of the draw's arrays its scalar uniforms take.
    index: u32,
    /// The call's instance count.
    count: u32,
    /// The instances an instance multiplier adds past the call's count, IDs `index` to
    /// `index + added - 1`, drawn as one draw without instance data
    /// ([`UnityRenderer::multiplied_instances`]); 0: one of the call's own instances.
    added: u32,
    /// The added instances' winding: the call's last instance's (their matrix is zero).
    mirrored: bool,
}

/// How a draw's instances get their data, which selects its variant: none of their own, a
/// replayed mesh-instancing call's arrays, or a BatchRendererGroup draw's DOTS instancing data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum InstancingMode {
    None,
    MeshReplay,
    Dots,
    GpuBatch,
}

/// The keyword a BatchRendererGroup draw compiles its material's variant with.
const DOTS_INSTANCING_KEYWORD: &str = "DOTS_INSTANCING_ON";
/// The keyword of the instancing variant (GPU instancing, mesh-instance replays).
const INSTANCING_KEYWORD: &str = "INSTANCING_ON";
/// The renderer constant a sprite shape's color reaches programs without `unity_SpriteColor` by.
const RENDERER_COLOR: &str = "_RendererColor";
/// The draw property (and byte address buffer) of a BatchRendererGroup batch's instance data.
const DOTS_INSTANCE_DATA: &str = "unity_DOTSInstanceData";

/// Pre-interned frequently checked shader property names.
struct KnownProps {
    main_tex: PropName,
    renderer_color: PropName,
    dots_instance_data: PropName,
    blit_scale_bias_rt: PropName,
    random_write_targets: [PropName; 8],
}

impl KnownProps {
    fn new() -> Self {
        Self {
            main_tex: main_tex_prop(),
            renderer_color: PropName::intern(RENDERER_COLOR),
            dots_instance_data: PropName::intern(DOTS_INSTANCE_DATA),
            blit_scale_bias_rt: PropName::intern("_BlitScaleBiasRt"),
            random_write_targets: RANDOM_WRITE_TARGET_NAMES.map(PropName::intern),
        }
    }
}

/// A dynamically scaled render texture's full-size allocation, kept while it is scaled, with what
/// the renderer holds beside it: its pending automatic mips and its retained resolve.
struct FullResolution {
    gpu: GpuTexture,
    mips: Option<(wgpu::TextureFormat, wgpu::MetalPackedFormat)>,
    resolve: Option<msaa::ResolveHistory>,
}

#[cfg(test)]
#[derive(Default, Clone, Copy, Debug)]
pub(super) struct TileOptStats {
    pub(super) depth_store_discards: u64,
    pub(super) depth_read_only_passes: u64,
    pub(super) depth_store_keeps: u64,
    pub(super) msaa_store_discards: u64,
    pub(super) msaa_store_keeps: u64,
    pub(super) msaa_seed_passes: u64,
    pub(super) skipped_empty_shadow_passes: u64,
    pub(super) dropped_noop_passes: u64,
    pub(super) folded_clear_passes: u64,
    pub(super) coalesced_same_target_sets: u64,
    pub(super) state_pipeline_sets: u64,
    pub(super) state_pipeline_skips: u64,
    pub(super) state_bg_sets: u64,
    pub(super) state_bg_skips: u64,
    pub(super) state_vb_sets: u64,
    pub(super) state_vb_skips: u64,
    pub(super) state_ib_sets: u64,
    pub(super) state_ib_skips: u64,
    pub(super) state_viewport_sets: u64,
    pub(super) state_viewport_skips: u64,
    pub(super) state_scissor_sets: u64,
    pub(super) state_scissor_skips: u64,
    pub(super) state_stencil_sets: u64,
    pub(super) state_stencil_skips: u64,
}

struct GpuContext {
    /// Native plugins' shared textures and callbacks (`plugins`).
    ///
    /// Drop order: `plugins`, `vulkan_plugins`, `metal_plugins`, `metal_timing`,
    /// `metal_fence_queue`, and `vulkan_timing` MUST be declared before `device` and `queue` so
    /// raw backend handles (e.g. `VulkanPlugins`'s non-owning `ash::Device`) finish teardown while
    /// the underlying GPU device is still alive.
    plugins: plugins::PluginState,
    /// The Vulkan device's plugin interface (None: plugins see OpenGL Core's, `plugins`).
    #[cfg(target_os = "linux")]
    vulkan_plugins: Option<plugins_vulkan::VulkanPlugins>,
    /// The Metal device's plugin interface (`plugins_metal`).
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    metal_plugins: Option<plugins_metal::MetalPlugins>,
    /// Metal hardware GPU frame timing (`metal_timing`).
    #[cfg(target_os = "macos")]
    metal_timing: Option<metal_timing::MetalFrameTiming>,
    /// Metal command-queue handle for GPU graphics fence completion signaling.
    #[cfg(target_os = "macos")]
    metal_fence_queue: Option<metal_timing::MetalFenceSignaler>,
    /// Non-blocking Vulkan `TIMESTAMP_QUERY` GPU frame timing (`vulkan_timing`).
    vulkan_timing: Option<vulkan_timing::VulkanFrameTiming>,
    /// The Editor's Metal encoder over the current target exists: something was drawn into it
    /// since it was set, or a plugin's encoder was left begun, and no plugin ended it since
    /// (`plugins_metal`).
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    plugin_target_drawn: bool,
    /// Where a Metal plugin's next encoder goes: the current target until a plugin ends the
    /// encoder, then the screen until another target is set or drawn into (`plugins_metal`).
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    plugin_redirect: plugins_metal::Redirect,
    /// The last frame (counted from 1) whose GPU work is done: plugins' `safeFrameNumber`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    frames_completed: Arc<std::sync::atomic::AtomicU64>,
    /// The current target's pass was drawing at a plugin event, or a plugin event ran inside it
    /// (until another command): where a Vulkan plugin event that does not care runs.
    plugin_pass_open: bool,
    /// The graphics device's projection, depth and target orientation (resolved at startup).
    conventions: DeviceConventions,
    /// Whether a comparison binding may read a depth texture's stored depth where the texture's
    /// own state does not compare ([`resources::stored_depth_reads`]).
    stored_depth_reads: bool,
    /// Whether comparing where texture state disables comparison should emit an unmeasured-device
    /// fallback warning ([`resources::warns_stored_depth_fallback`]).
    warn_stored_depth_fallback: bool,
    /// True when the active backend is desktop OpenGL/EGL (enables scoped EGL context pinning).
    is_gles: bool,
    /// True when the adapter supports `wgpu::DownlevelFlags::INDIRECT_EXECUTION` (draw/dispatch
    /// indirect buffers; false on downlevel adapters such as Apple2 iOS Simulator Metal).
    indirect_execution: bool,
    indirect_first_instance: bool,
    /// True when the adapter supports `wgpu::DownlevelFlags::VIEW_FORMATS` (alternate sRGB views).
    view_formats_supported: bool,
    /// Per-format storage texture `WriteOnly` / `ReadWrite` capabilities queried from `(adapter, device)`.
    storage_caps: crate::resources::StorageTextureCaps,
    /// Unity 6000.0 measured Vulkan (`wgpu::Backend::Vulkan`) comparison samplers use strict
    /// `Greater` rather than `GreaterEqual`; measured Metal (tests/projects/lighting
    /// `shadow_compare_eq`), OpenGL Core, GL/GLES3 running with Vulkan reversed-Z conventions,
    /// and unmeasured release families keep `mirror_compare`.
    vulkan_strict_shadow_compare: bool,
    fence_issued: u64,
    fence_completed: Arc<std::sync::atomic::AtomicU64>,
    /// Total `submit_timed` queue submissions issued by this renderer.
    submit_count: u64,
    #[cfg(test)]
    tile_opt_stats: TileOptStats,
    /// The adapter the device was opened on (its formats as the backend stores them).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline_cache: Option<Arc<crate::vulkan_pipeline_cache::VulkanPipelineCache>>,
}

struct ResourceTables {
    meshes: HashMap<u64, GpuMesh>,
    mesh_buffers: HashMap<(u64, u8), mesh_buffers::Binding>,
    mesh_buffer_meshes: rustc_hash::FxHashSet<u64>,
    /// Reusable scratch buffer for packing mesh vertices into SoA sections without per-upload allocs.
    mesh_build_scratch: Vec<u8>,
    /// Bounded pool of detached dynamic mesh buffers recycled after `encode_frame` submits,
    /// avoiding mid-frame GPU flushes when a mesh handle is re-uploaded in the same frame.
    mesh_buffer_pool: Vec<(wgpu::BufferUsages, wgpu::Buffer)>,
    mesh_buffer_pool_bytes: u64,
    /// Zeros standing in for channels 4..7 of meshes without them.
    zero_extra: Option<wgpu::Buffer>,
    /// Zeros standing in for absent UV0..3 streams read by a pipeline.
    zero_uv: Option<wgpu::Buffer>,
    /// White `[1, 1, 1, 1]` standing in for absent vertex colors read by a pipeline.
    white_color: Option<wgpu::Buffer>,
    /// Default `([0, 0, -1], [1, 0, 0, 1])` standing in for absent normal/tangent streams.
    default_nt: Option<wgpu::Buffer>,
    textures: HashMap<u64, GpuTexture>,
    /// The full-size allocations of dynamically scaled render textures while they are scaled,
    /// taken again back at full size: the Manual (6000.0, Dynamic resolution) says render
    /// targets are not reallocated, a scaled one using a portion of the full-resolution one;
    /// measured: a full-size image is whole again (tests/projects/nativegfx `dynres.content.*`).
    /// Scaled images are textures of their own here.
    full_resolution: HashMap<u64, FullResolution>,
    texture_mip_biases: HashMap<u64, f32>,
    /// Per texture, the most top mips the quality level's mipmap limit may drop, or (true) the
    /// mips a texture without a CPU copy dropped for good (absent: none).
    texture_mip_limits: HashMap<u64, (u32, bool)>,
    /// Reused across quality changes. Only handles whose sampled views changed.
    changed_mip_views: HashSet<u64>,
    /// `QualitySettings.globalTextureMipmapLimit` ([`Command::MipmapLimit`]).
    mipmap_limit: u32,
    defaults: HashMap<&'static str, GpuTexture>,
    /// Primary-sRGB default textures used in Linear color space on adapters without
    /// `DownlevelFlags::VIEW_FORMATS` (e.g. OpenGL ES 3). `None` when `VIEW_FORMATS` is supported.
    defaults_srgb: Option<HashMap<&'static str, GpuTexture>>,
    /// Color textures uploaded before the first `ColorSpace`/`BeginFrame` on adapters without
    /// `DownlevelFlags::VIEW_FORMATS`, retained only until `color_space_known` becomes true so a
    /// late transition to Linear color space can re-upload them in primary sRGB format.
    early_srgb_uploads: HashMap<u64, owned::Texture>,
    /// Metadata packets (empty pixel payload) for color `RenderTexture`s on adapters without
    /// `DownlevelFlags::VIEW_FORMATS` so color-space transitions recreate them in matching format.
    rt_srgb_packets: HashMap<u64, owned::Texture>,
    /// Default textures of other dimensions (cube, 3D, array): views by (dimension, default).
    dim_defaults: HashMap<(unbound_shaders::TextureDim, String), wgpu::TextureView>,
    /// Far-plane depth textures (2D, cube) that unbound depth slots read.
    depth_default: [Option<wgpu::TextureView>; 2],
    /// Integer-texel slots' defaults (zeros): signed, unsigned.
    integer_defaults: [Option<wgpu::TextureView>; 2],
    /// [`Self::integer_array_default`]'s gray, bits and array view, by (signed, Linear color
    /// space).
    integer_array_defaults:
        HashMap<(bool, bool), (wgpu::TextureView, wgpu::TextureView, wgpu::TextureView)>,
    samplers: HashMap<SamplerKey, wgpu::Sampler>,
    materials: HashMap<u64, GpuMaterial>,
    /// Shared map of observed per-material vertex stream masks (`VERTEX_STREAM_*`), updated only
    /// when a material's shader variant is first compiled or changes so main-thread particle mesh
    /// packing can omit unused `NormalTangent` streams on unlit materials without locking per draw.
    material_stream_masks: Arc<std::sync::RwLock<HashMap<u64, u8>>>,
    buffers: HashMap<u64, compute::GpuBuffer>,
    /// Bound for a buffer a draw reads that nothing set: zeros.
    empty_storage: Option<wgpu::Buffer>,
    /// QualitySettings.anisotropicFiltering: mode (0 off, 1 per texture, 2 forced), forced
    /// minimum, maximum level.
    anisotropy: [i32; 3],
    generation: u64,
    readback: readback::Staging,
    readback_hub: Arc<readback::AsyncReadbackHub>,
}

struct ShaderAndBindingCache {
    resolver: Resolver,
    pipelines: Pipelines,
    compiled: compiled::CompiledPrograms,
    /// The error shader's program, compiled on first need.
    error_program: Option<unbound_shaders::Program>,
    mipmaps: mipmaps::Mipmaps,
    kernels: compute::KernelCache,
    compute_bindings: compute::BindingCache,
    /// The pass writing a counter at a byte offset that is not a multiple of 4.
    unaligned_count: Option<(wgpu::ComputePipeline, wgpu::BindGroupLayout)>,
    framebuffer_resolve_layout: Option<wgpu::BindGroupLayout>,
    framebuffer_resolve_pipelines: HashMap<
        (
            wgpu::TextureFormat,
            wgpu::MetalPackedFormat,
            FramebufferTransfer,
        ),
        wgpu::RenderPipeline,
    >,
    framebuffer_resolve_groups: Vec<(wgpu::TextureView, bool, wgpu::BindGroup, u64)>,
    /// The pipelines (and their layouts) that copy a depth buffer into a float color texture:
    /// single-sample and multisampled.
    depth_copy_pipelines: [Option<(wgpu::RenderPipeline, wgpu::BindGroupLayout)>;
        CopyKind::COUNT * COPY_SAMPLE_CLASSES * 2],
    /// Raw 16-bit packed word reinterpretation pipelines, by `(source_packed, destination_packed,
    /// target_format, target_native_packed)`.
    packed_bits_pipelines: HashMap<
        (u8, u8, wgpu::TextureFormat, wgpu::MetalPackedFormat),
        (wgpu::RenderPipeline, wgpu::BindGroupLayout),
    >,
    /// The `CopyDepth` pipelines, by (source multisampled, destination samples, per sample,
    /// format, resolve sample, rows mirrored).
    depth_blit_pipelines: HashMap<
        (bool, u32, bool, wgpu::TextureFormat, u32, bool),
        (wgpu::RenderPipeline, wgpu::BindGroupLayout),
    >,
    /// Fullscreen color-desaturation pipelines for Editor Prefab Stage In-Context GreyedOut mode.
    desaturate_pipelines:
        HashMap<wgpu::TextureFormat, (wgpu::RenderPipeline, wgpu::BindGroupLayout)>,
    /// Cached single-sample scratch texture for in-place `DesaturateTarget` passes:
    /// `(width, height, tex_fmt, dst_fmt, scratch_id, texture, view)`.
    desaturate_scratch: Option<(
        u32,
        u32,
        wgpu::TextureFormat,
        wgpu::TextureFormat,
        u64,
        wgpu::Texture,
        wgpu::TextureView,
    )>,
    /// Monotonic id for `desaturate_scratch` so cached bind groups invalidate on resize/format change.
    desaturate_scratch_gen: u64,
    /// Dynamic-offset uniform buffer carrying `[saturation, brightness, 0, 0, tint.rgba]` slots
    /// for `DesaturateTarget`: `(buffer, stride_bytes, capacity_slots)`.
    desaturate_uniform: Option<(wgpu::Buffer, u32, u32)>,
    /// Cached bind group for `DesaturateTarget` keyed by `(scratch_id, format, uniform_capacity)`.
    desaturate_bind_group: Option<(u64, wgpu::TextureFormat, u32, wgpu::BindGroup)>,
    /// Screen-space selection outline composite pipelines keyed by `(dst_format, sample_count)`.
    selection_outline_pipelines:
        HashMap<(wgpu::TextureFormat, u32), (wgpu::RenderPipeline, wgpu::BindGroupLayout)>,
    /// Dynamic-offset uniform buffer carrying 64-byte `SelectionOutlineParams` slots:
    /// `(buffer, stride_bytes, capacity_slots)`.
    selection_outline_uniform: Option<(wgpu::Buffer, u32, u32)>,
    /// Cached bind group for `SelectionOutline` keyed by `(mask_handle, mask_gen, format, samples, uniform_cap)`.
    selection_outline_bind_group:
        Option<(u64, u64, wgpu::TextureFormat, u32, u32, wgpu::BindGroup)>,
    /// Lazy bind-group layout and pipelines used to seed a previously discarded persistent MSAA
    /// color texture from its resolved single-sample image if a future frame loads it with
    /// `LoadOp::Load` (`CameraClearFlags.Nothing` on a persistent MSAA RT).
    msaa_seed_layout: Option<wgpu::BindGroupLayout>,
    msaa_seed_pipelines: HashMap<(wgpu::TextureFormat, u32), wgpu::RenderPipeline>,
    /// Depth textures that have been bound for direct shader sampling (via `depth_sample`,
    /// `stencil_views`, or compute depth slots) and therefore cannot be assumed unread across
    /// subsequent shader passes unless overwritten by a clear.
    depth_textures_sampled: HashSet<wgpu::Texture>,
    /// Integer copies of float textures that integer slots read, by texture and signedness.
    bit_views: HashMap<(u64, bool), (u32, u32, wgpu::TextureView)>,
    /// Cached stencil-aspect texture views (`RenderTextureSubElement.Stencil`), keyed by handle
    /// and validated against texture generation.
    stencil_views: HashMap<u64, (u64, wgpu::TextureView)>,
    /// Main-texture bind groups of render targets' depth elements, by texture and color space,
    /// with the texture's generation they were made at (apart from its color's).
    depth_main_groups: HashMap<(u64, usize), (u64, wgpu::BindGroup)>,
    /// Cached program texture bind groups (group 1), keyed by program, color space, and resolved
    /// slot handles/generations/defaults; evicted on texture/sampler/anisotropy changes and
    /// retired after idle frames.
    program_texture_groups: hashbrown::HashMap<TextureGroupKey, (u64, wgpu::BindGroup)>,
    /// Cached program storage-buffer bind groups (group 3), keyed by program and resolved buffer
    /// handles; value is `(last_frame, missing_warned, bind_group)`. Evicted on buffer
    /// release/recreation and retired after idle frames.
    program_buffer_groups: hashbrown::HashMap<BufferGroupKey, (u64, bool, wgpu::BindGroup)>,
    /// Per-program fast storage-buffer bind group cache for read-only programs without overrides.
    fast_buffer_bgs: rustc_hash::FxHashMap<u32, FastBufferBindGroup>,
    /// Monotonic epoch bumped on any texture/sampler/anisotropy/eviction change invalidating
    /// material fast-path texture bind groups.
    texture_group_epoch: u64,
    /// Monotonic epoch bumped whenever any buffer is released or recreated.
    buffer_group_epoch: u64,
}

struct RenderTargetState {
    /// The screen's ring of targets and the one this frame draws into.
    screens: [Option<ScreenTarget>; 4],
    /// Shared screen depth buffer reused by both `screens` and `direct_swapchain`.
    screen_depth: Option<ScreenDepth>,
    /// True after a brand-new `screen_depth` texture is allocated (startup or resize) until a
    /// screen pass clears it to the far plane.
    screen_depth_needs_clear: bool,
    /// Transient swapchain target bound for a single eligible frame when rendering directly to
    /// the swapchain without an intermediate offscreen `ScreenTarget::texture`.
    direct_swapchain: Option<DirectSwapchainTarget>,
    /// True when the most recently completed screen frame rendered directly to the swapchain.
    last_screen_was_direct_swapchain: bool,
    /// Set once any screen (`texture == 0`) readback is requested, forcing subsequent frames onto
    /// the offscreen `ScreenTarget::texture` ring so `ReadPixels`/`ScreenCapture` stays exact.
    screen_readback_seen: bool,
    /// Ensures the one-shot warning when a readback races an already-direct frame logs at most once.
    direct_swapchain_readback_warned: bool,
    /// Set if any shader drawn onto the screen ever used framebuffer fetch (`Metal`).
    framebuffer_fetch_seen: bool,
    screen_slot: usize,
    prev_screen_slot: Option<usize>,
    last_scene_slot: Option<usize>,
    last_game_slot: Option<usize>,
    screen_size: (u32, u32),
    /// The screen has been drawn into this frame.
    screen_touched: bool,
    /// True between `Command::BeginFrame` and `Command::EndFrame`; false during standalone
    /// offscreen batches (such as one-shot `CaptureScreenshotPng`, `Camera.Render`, or probe
    /// bakes) that are frequently followed immediately by `ReadPixels`.
    in_screen_frame: bool,
    /// The current unflushed pending batch contains a pass targeting the screen.
    screen_in_pending_batch: bool,
    /// The render texture standing for the screen while a screen camera draws (0: none).
    screen_stand_in: u64,
    /// The current target's color and depth handles (`SetTarget`).
    target_handles: (u64, u64),
    /// Extra MRT color handles currently bound alongside `target_handles`.
    target_extra_handles: Vec<u64>,
    /// Monotonic counter bumped whenever the active render target changes (`drawn_into` check).
    target_generation: u64,
    /// Interned IDs for [`TargetFormatKey`] so hot draw keys compare/hash a `u32` instead of 52 B.
    target_format_ids: HashMap<TargetFormatKey, u32>,
    /// Snapshot of state under which `self.state.target` was last resolved so redundant
    /// `SetTarget` commands to the same target skip re-resolution and `camera_revision` churn.
    target_resolved_generation: u64,
    target_resolved_color_space: i32,
    target_resolved_no_srgb_write: bool,
    target_resolved_gamma_framebuffer_srgb: bool,
    target_resolved_screen_slot: usize,
    target_resolved_screen_size: (u32, u32),
    target_resolved_stand_in: u64,
    /// `(batch_id, target_generation)` already marked by [`Self::mark_active_target_textures`].
    active_target_marked: (u64, u64),
    pending_mips: HashMap<wgpu::Texture, (wgpu::TextureFormat, wgpu::MetalPackedFormat)>,
    /// Packed targets drawn into since their texels were last packed (`mark_packed`): by
    /// texture, mip and layer, their size and kind.
    pending_packed: HashMap<(wgpu::Texture, u32, u32), (wgpu::Extent3d, CopyKind)>,
    resolve_history: HashMap<wgpu::Texture, msaa::ResolveHistory>,
    resolve_targets: msaa::ResolveTargets,
    /// Depth-only views (e.g. shadow map cascades/faces) known to be uniformly cleared to
    /// `(depth_bits, stencil)` with no subsequent draws, so repeated empty clears skip opening a
    /// GPU render pass.
    clean_depth_only_clear: HashMap<wgpu::TextureView, (u32, u32)>,
    /// Persistent MSAA sample textures whose last pass discarded MSAA samples after resolving to
    /// their single-sample texture; if a later frame binds one with `LoadOp::Load`, it is seeded
    /// from its resolved view before the pass.
    discarded_msaa: HashSet<wgpu::Texture>,
    framebuffer_dirty: bool,
    /// The render target with a depth copy being drawn into (a depth-only one, or one whose depth
    /// element draws sample), tracked so plugins can flush its depth copy when needed.
    depth_target: Option<u64>,
    /// [`Self::repack_texture`]'s textures and views, oldest first, with last-used frame.
    repack_textures: Vec<(RepackTexture, u64)>,
    /// The copy each such texture is sampled through, by handle, with last-used frame.
    feedback_copies: HashMap<u64, (wgpu::Texture, wgpu::MetalPackedFormat, u64)>,
    /// `GrabPass` textures by name and storage, and the named ones grabbed in this camera's
    /// render.
    grabs: GrabSlots,
    /// Last frame each grab texture handle was touched (for idle VRAM eviction).
    grab_last_frame: HashMap<u64, u64>,
    grabbed: HashSet<String>,
    color_space: i32,
    /// True once `color_space` has been explicitly initialized or received via `ColorSpace` /
    /// `BeginFrame`.
    color_space_known: bool,
    /// Pipeline-level default `unity_RenderingLayer.x` bitmask (`0` Built-in RP, `1` SRP).
    default_rendering_layer: u32,
}

/// Nearest subsequent use of a depth texture in the current submission batch during reverse
/// attachment-policy analysis.
enum DepthNextUse {
    Read,
    Overwrite {
        op_idx: usize,
        view: wgpu::TextureView,
    },
}

/// Nearest subsequent use of a multisampled color texture in the current submission batch during
/// reverse attachment-policy analysis.
enum MsaaNextUse {
    Read(usize),
    Clear {
        op_idx: usize,
        view: wgpu::TextureView,
        depth_slice: Option<u32>,
    },
}

struct DrawBatchAndStagingState {
    /// Unsubmitted GPU operations accumulated across mid-frame `execute` and resource `apply`
    /// calls until `Command::EndFrame` or a genuine synchronization/hazard boundary. Also keeps
    /// consecutive draws into native Metal 16-bit packed targets in one render pass encoder
    /// (`tests/projects/samplerstates`).
    deferred_passes: Vec<Op>,
    /// Recycled `Vec<Op>` backing each submission to avoid per-frame reallocation.
    passes_scratch: Vec<Op>,
    /// FIFO pool of cleared `Pass::items` vectors reused across frames so pass `i` keeps its capacity.
    pass_item_pool: VecDeque<Vec<PassItem>>,
    deferred_open: bool,
    /// Coalesced CPU-to-GPU buffer upload bytes uploaded once per `encode()` and copied into
    /// destination buffers via `Op::StageCopy` for in-batch buffer-write hazards.
    staging_uploads: Vec<u8>,
    /// Coalesced pre-pass CPU-to-GPU buffer upload bytes (non-hazard buffer/counter writes and
    /// compute shader uniform blocks) copied at the top of `encode()`'s `CommandEncoder`.
    pre_stage_uploads: Vec<u8>,
    /// Pre-pass copies referencing [`Self::pre_stage_uploads`].
    pre_stage_copies: Vec<StageCopy>,
    /// Directly mapped staging chunks for zero-double-copy mesh uploads.
    pre_stage_direct_chunks: Vec<DirectPreStageChunk>,
    /// Pre-pass copies referencing [`Self::pre_stage_direct_chunks`].
    pre_stage_direct_copies: Vec<DirectPreStageCopy>,
    /// Pre-pass GPU-to-GPU static vertex section copies for detached partial mesh deforms,
    /// encoded immediately after [`Self::pre_stage_direct_copies`].
    pre_stage_mesh_copies: Vec<MeshSectionCopy>,
    /// Previous mesh buffers detached mid-frame so earlier planned draws keep reading their
    /// original geometry without forcing a mid-frame submission; returned to `mesh_buffer_pool`
    /// in [`UnityRenderer::reset_pending_batch`].
    retired_mesh_buffers: Vec<(wgpu::BufferUsages, wgpu::Buffer)>,
    /// Buffers already targeted by [`Self::pre_stage_direct_copies`] in the current batch,
    /// allowing `stage_direct_write` to skip O(N) overlap scans on distinct mesh uploads.
    pre_stage_direct_targets: rustc_hash::FxHashSet<wgpu::Buffer>,
    /// Total bytes written across [`Self::pre_stage_direct_chunks`] in the current batch.
    pre_stage_direct_bytes: usize,
    /// Buffer handles written by pending [`Self::pre_stage_copies`] so oversized direct writes
    /// flush ahead of them to preserve exact command-stream order.
    pre_stage_buffer_handles: rustc_hash::FxHashSet<u64>,
    /// Reusable `MAP_WRITE | COPY_SRC` staging ring backing all per-submission uploads.
    staging_ring: staging::StagingRing,
    /// Last frame where staging upload scratch exceeded [`STAGING_HIGH_WATER_BYTES`].
    staging_high_water_frame: u64,
    /// Deferred GLES resource uploads buffered until the next GLES-pinned burst or flush so
    /// per-object `apply()` calls do not each pay an `eglMakeCurrent` bind/unbind round-trip.
    pending_gles_uploads: Vec<Upload>,
    /// Approximate byte size of queued `pending_gles_uploads` to bound memory during bulk loads.
    pending_gles_upload_bytes: usize,
    /// Mesh handles referenced by unsubmitted ops in `deferred_passes`.
    pending_mesh_handles: rustc_hash::FxHashSet<u64>,
    /// Mesh handles whose current GPU index buffer is still shared with an earlier unsubmitted
    /// draw (after detaching vertex buffers via `indices_unchanged` or deformed uploads) and
    /// must not be overwritten in place before the next submit.
    shared_index_handles: rustc_hash::FxHashSet<u64>,
    last_pending_mesh: u64,
    /// Texture handles referenced by unsubmitted ops in `deferred_passes`.
    pending_texture_handles: rustc_hash::FxHashSet<u64>,
    /// Underlying GPU texture storages referenced by deferred `Op::Mips` / `Op::Copy` /
    /// `auto_mips` passes (covers cross-batch `pending_mips` and MSAA resolve drains).
    pending_texture_storage: rustc_hash::FxHashSet<wgpu::Texture>,
    /// Depth textures whose owning render target was released mid-batch (no later frame can read
    /// them, so passes writing them in the current batch can use `StoreOp::Discard` if unread).
    released_depth_textures: rustc_hash::FxHashSet<wgpu::Texture>,
    /// MSAA sample textures whose owning render target was released mid-batch (can use
    /// `StoreOp::Discard` if no later op in this batch reads/loads them).
    released_msaa_textures: rustc_hash::FxHashSet<wgpu::Texture>,
    /// Reusable scratch maps for O(P * A) reverse-pass attachment-policy analysis (cleared before
    /// and after every call so no `wgpu::Texture` / `TextureView` handles are retained).
    policy_depth_next: rustc_hash::FxHashMap<wgpu::Texture, DepthNextUse>,
    policy_msaa_next: rustc_hash::FxHashMap<wgpu::Texture, MsaaNextUse>,
    /// Buffer handles referenced by unsubmitted ops in `deferred_passes`.
    pending_buffer_handles: rustc_hash::FxHashSet<u64>,
    last_pending_buffer: u64,
    /// 1-entry MRU cache for validated indirect arguments buffers (`handle, byte_size, buffer`),
    /// invalidated on `CreateBuffer`, `ReleaseBuffer`, and `reset_pending_batch`.
    last_indirect_args: Option<(u64, u64, wgpu::Buffer)>,
    /// Depth copies the dispatch being planned needs updated before it.
    dispatch_fills: Vec<u64>,
    /// Copies the pass being planned needs before it (integer copies of its textures).
    pre_draw: Vec<DepthCopy>,
    /// Copies of the textures the draw being planned samples while it draws into them
    /// ([`Self::feedback_view`]), made before it.
    pre_copies: Vec<Copy>,
    /// Render targets whose depth element the draw being planned samples, and whether their depth
    /// copy must be brought up to date before it (made just now, or the current target's).
    depth_reads: HashMap<u64, bool>,
    /// Reusable scratch buffers for zero-allocation bind group cache lookups and draw planning.
    texture_slot_scratch: Vec<TextureSlotKey>,
    texture_override_scratch: Vec<usize>,
    buffer_slot_scratch: Vec<BufferSlotKey>,
    planned_scratch: Vec<Planned>,
    /// Reusable per-draw scratch buffer of `(pass_index, source)` (0=forward, 1=all, 2=explicit_all).
    pass_indices_scratch: Vec<(usize, u8)>,
    /// Reusable keyword scratch buffer for cold shader variant lookups in `plan_draw`.
    variant_keywords_scratch: Vec<String>,
    /// Reusable simulated keyword list for zero-allocation batch pre-compilation scanning.
    precompile_keywords: Vec<PropName>,
    /// Reusable override scratch buffer for GPU instanced fallback replay with per-instance props.
    instanced_fallback_overrides: Vec<(PropName, owned::PropertyValue)>,
    /// Per-batch 1-entry fast cache of `scan_draw_properties` keyed by `draw.properties` arena
    /// range `(start, len)`, invalidated at the start of each `execute()` call.
    last_prop_summary: Option<((u32, u32), DrawPropertySummary)>,
    /// Per-batch map of `scan_draw_properties` keyed by `draw.properties` arena range `(start, len)`
    /// so interleaved draws reusing immutable property sets (`DRAW_FLAG_REUSE_PROP_SET`) avoid
    /// rescanning their property slices.
    prop_summaries: HashMap<(u32, u32), DrawPropertySummary>,
    /// Monotonic counter bumped on each `reset_pending_batch` for once-per-batch texture marking.
    batch_id: u64,
    draw_buffer: Option<wgpu::Buffer>,
    /// Monotonic generation incremented whenever `draw_buffer` is allocated or resized.
    draw_buffer_gen: u64,
    indirect_args: IndirectArgsPool,
    draw_bind_group: Option<wgpu::BindGroup>,
    uniforms: Vec<DrawUniform>,
    /// Cached offset of the white `[1.0; 4]` per-draw color uniform slot for the current batch.
    white_draw_uniform: Option<u32>,
    /// Deduplicated non-white per-draw color uniform slots for compiled draws in the current batch.
    draw_color_uniforms: rustc_hash::FxHashMap<[u32; 4], u32>,
    /// Fallback CPU `(first_index, index_count)` ranges for coalesced static-batch multi-draws.
    multi_draw_ranges: Vec<(u32, u32)>,
    /// Tightly packed 5-`u32` `DrawIndexedIndirectArgs` entries for coalesced static-batch multi-draws.
    multi_draw_indirect_args: Vec<u32>,
    /// Pooled GPU `INDIRECT | COPY_DST` buffer holding `multi_draw_indirect_args` for the current submit.
    multi_draw_indirect_buf: Option<wgpu::Buffer>,
}

struct ShaderGlobalState {
    /// Pre-interned frequently checked property names.
    known_props: KnownProps,
    /// Global shader properties and keywords (`Shader.SetGlobal*`, `Shader.EnableKeyword`).
    globals: Arc<Vec<(PropName, owned::PropertyValue)>>,
    /// Where each global property is (rebuilt when the list grows or shrinks).
    globals_index: owned::NameIndex,
    /// Monotonic revision incremented whenever `globals` changes.
    globals_revision: u64,
    /// `globals_revision` at which `globals_index` was last refreshed.
    globals_index_revision: u64,
    /// Monotonic revision incremented only when a global `PropertyValue::Texture` changes.
    global_textures_revision: u64,
    /// Global `PropertyValue::Buffer` entries mirrored from `globals` for O(1) constant/storage
    /// buffer lookups without scanning all globals.
    global_buffers: rustc_hash::FxHashMap<PropName, u64>,
    /// Pre-interned `(<name>@offset, <name>@size)` property names for bound constant buffers,
    /// populated on bind so per-draw range lookups stay allocation-free.
    cbuffer_range_names: rustc_hash::FxHashMap<PropName, (PropName, PropName)>,
    /// Monotonic revision incremented only when a global `PropertyValue::Buffer` changes.
    global_buffers_revision: u64,
    /// Number of live `GpuBuffer`s with CPU shadow storage (`buffer::CONSTANT`).
    shadow_buffer_count: usize,
    /// Monotonic revision incremented whenever any shadow constant buffer is created, written, or released.
    shadow_buffers_revision: u64,
    /// True when at least one buffer currently bound in `global_buffers` has CPU shadow storage.
    has_global_shadow_buffer: bool,
    /// Active random-write render texture handles bound at UAV registers `0..8` (0 when unbound
    /// or holding a buffer), mirrored from `globals` to keep per-draw checks allocation-free.
    uav_textures: [u64; 8],
    keywords: Vec<PropName>,
    /// Reusable scratch buffer for sorting active global keywords before cache lookup.
    keyword_scratch: Vec<PropName>,
    /// An id of the global keyword set (equal sets, equal ids): what variants are cached by.
    keyword_set: u32,
    keyword_sets: rustc_hash::FxHashMap<Vec<PropName>, u32>,
    /// The `LightMode` tags of tagged-pass draws (renderer lists) and their interned set id.
    pass_tags: Vec<PropName>,
    pass_tags_id: u32,
    pass_tags_sets: rustc_hash::FxHashMap<Vec<PropName>, u32>,
    /// Monotonic revision bumped whenever camera matrices, target size/flip, or frame time changes.
    camera_revision: u64,
    /// Bit pattern of the last frame time observed by `execute()` for `camera_revision`.
    last_camera_time_bits: u32,
}

#[derive(Default)]
struct RenderPerfAccum {
    frames: u32,
    exec_us: u64,
    precompile_us: u64,
    encode_us: u64,
    submit_us: u64,
    poll_us: u64,
    upload_us: u64,
    gles_drain_us: u64,
    srp_hits: u64,
    srp_misses: u64,
    cmds: u64,
    draws: u64,
    setpass: u64,
    passes: u64,
    shadow_passes: u64,
    shadow_draws: u64,
    flushes: u64,
    deforms: u64,
    mesh_uploads: u64,
    mesh_prepacked_in_place: u64,
    mesh_prepacked_detached: u64,
    mesh_prepacked_grow: u64,
    mesh_upload_slow: u64,
    mesh_upload_bytes: u64,
    tex_uploads: u64,
    mat_updates: u64,
    bg_creates: u64,
    #[cfg(test)]
    texture_eviction_material_visits: usize,
}

struct FramePresentationAndTelemetry {
    frame_number: u64,
    presented: Arc<Mutex<Option<Presented>>>,
    presented_scene: Option<Arc<Mutex<Option<Presented>>>>,
    presented_game: Option<Arc<Mutex<Option<Presented>>>>,
    published_preview: Option<Arc<Mutex<Option<PublishedPreviewTexture>>>>,
    published_thumbnails: Option<Arc<Mutex<Vec<PublishedPreviewTexture>>>>,
    preview_generation: u64,
    fixed_game_view: bool,
    frame_is_scene_view: bool,
    frame_stats: crate::RenderStats,
    frame_started: Instant,
    frame_debug_active: bool,
    frame_debug_draw_cursor: u32,
    frame_debug_executed_draws: u32,
    frame_debug_passes: Vec<crate::frame_debugger::FrameDebugPassInfo>,
    frame_debug_events: Vec<crate::frame_debugger::FrameDebugDrawEvent>,
    started: Instant,
    warned: rustc_hash::FxHashSet<WarnKey>,
    /// Whether the instances an instance multiplier adds to mesh instancing were warned of
    /// (`multiplied_instances`), and those it does not add past a native batch.
    multiplied_instances_warned: bool,
    multiplied_past_batch_warned: bool,
    traced_frames: u64,
    perf: RenderPerfAccum,
}

pub struct UnityRenderer {
    gpu: GpuContext,
    resources: ResourceTables,
    shaders: ShaderAndBindingCache,
    targets: RenderTargetState,
    batch: DrawBatchAndStagingState,
    shader_state: ShaderGlobalState,
    frame: FramePresentationAndTelemetry,
    state: State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum WarnKind {
    ExternalIndices,
    Feedback,
    IntAsFloat,
    DrawCount,
    DrawUavTex,
    DrawBuf,
    DepthElementSlot,
    StoredDepthCompare,
    MultisampledSlot,
    IntegerSlot,
    IntSign,
    FeedbackDim,
    DepthElementMissing,
    DepthElementNone,
    DepthElementLayers,
    CopyDepth,
    StandInMixed,
    RtMissing,
    RtSub,
    RtDepthOnly,
    RtNoAttachment,
    PackedFormat,
    Mips,
    StandInExtra,
    MrtSize,
    DrawNoTarget,
    ArgsMissing,
    ArgsRange,
    IndirectUnsupported,
    MeshInstanceLayout,
    MeshInstanceCapacity,
    MeshMissing,
    SubmeshRange,
    MaterialMissing,
    ShaderPassError,
    ShaderPassMissing,
    DotsUnsupported,
    OutputsFormat,
    FetchLacks,
    FetchSlot,
    FramebufferResolve,
    CopyMissing,
    CopyDepthOnly,
    CopyPacked,
    CopyRgb16,
    CopyFormat,
    CopySlice,
    CopyBlocks,
    ReadDepthOnly,
    NoCounter,
    UnknownBuffer,
    CopyBufMissing,
    CopyBufSelf,
    CopyBufRange,
    CopyCountRange,
    BufAlign,
    KernelConstant,
    KernelCount,
    KernelBuf,
    KernelMultisampled,
    KernelDepthArray,
    KernelDepth,
    KernelInt,
    KernelIntDim,
    KernelUnfilterableTexture,
    KernelTex,
    KernelUav,
    KernelUavDim,
    KernelArgs,
    PluginShare,
    PluginNull,
    PluginContext,
    PluginScreen,
    PluginTargetNone,
    PluginTarget,
    PluginUpdateFormat,
    PluginUpdateBpp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum WarnKey {
    Tag(WarnKind),
    One(WarnKind, u64),
    Two(WarnKind, u64, u64),
    Three(WarnKind, u64, u64, u64),
    Six(WarnKind, u64, u64, u64, u64, u64, u64),
    Format(WarnKind, wgpu::TextureFormat),
    Named(WarnKind, u64, PropName),
    NamedPair(WarnKind, u64, PropName, u64),
    NamedTwo(WarnKind, PropName, PropName),
    NamedTwoHandle(WarnKind, PropName, PropName, u64),
    NamedIdx(WarnKind, PropName, u64, u64),
    NamedFormat(WarnKind, PropName, u64, Option<wgpu::TextureFormat>),
}

impl WarnKey {
    pub(super) fn kind(&self) -> WarnKind {
        match *self {
            Self::Tag(k)
            | Self::One(k, _)
            | Self::Two(k, _, _)
            | Self::Three(k, _, _, _)
            | Self::Six(k, _, _, _, _, _, _)
            | Self::Format(k, _)
            | Self::Named(k, _, _)
            | Self::NamedPair(k, _, _, _)
            | Self::NamedTwo(k, _, _)
            | Self::NamedTwoHandle(k, _, _, _)
            | Self::NamedIdx(k, _, _, _)
            | Self::NamedFormat(k, _, _, _) => k,
        }
    }
}

impl Drop for UnityRenderer {
    fn drop(&mut self) {
        for dc in self.batch.pre_stage_direct_chunks.drain(..) {
            self.batch.staging_ring.return_mapped_unused(dc.chunk);
        }
        self.batch.pre_stage_direct_copies.clear();
        self.batch.pre_stage_mesh_copies.clear();
        self.batch.retired_mesh_buffers.clear();
        self.resources.mesh_buffer_pool.clear();
        self.resources.mesh_buffer_pool_bytes = 0;
        self.batch.pre_stage_direct_targets.clear();
        self.batch.pre_stage_direct_bytes = 0;
        self.batch.staging_ring.clear();
        self.resources.readback_hub.clear();
        #[cfg(all(feature = "desktop", target_os = "macos"))]
        crate::metal_pso_cache::flush_device(&self.gpu.device);
        crate::gles_program_cache::flush_device(&self.gpu.device);
        if let Some(cache) = self.gpu.pipeline_cache.as_ref() {
            cache.flush_and_log();
        }
    }
}

/// The texture whose depth buffer a target binds (`SetTarget`'s color and depth handles, as
/// `resolve_target` attaches them): none for [`commands::NO_TEXTURE`] or the screen, the color's
/// own for 0 or the color itself, else the depth handle's.
fn depth_owner(color: u64, depth: u64) -> Option<u64> {
    match depth {
        commands::NO_TEXTURE => None,
        0 => (color != 0).then_some(color),
        d => Some(d),
    }
}

fn last_pass(ops: &mut [Op]) -> &mut Pass {
    match ops.last_mut() {
        Some(Op::Pass(pass)) => pass,
        _ => unreachable!("a pass is open"),
    }
}

const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// A viewport (x, y, w, h; bottom-up rows) cut to a target: wgpu's must lie inside it.
fn clamp_viewport(v: [f32; 4], w: u32, h: u32) -> [f32; 4] {
    let x0 = v[0].clamp(0.0, w as f32);
    let y0 = v[1].clamp(0.0, h as f32);
    let x1 = (v[0] + v[2]).clamp(0.0, w as f32);
    let y1 = (v[1] + v[3]).clamp(0.0, h as f32);
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

/// A pixel rect (x, y, w, h; bottom-up rows) clamped to a target.
fn clamp_rect(r: [f32; 4], w: u32, h: u32) -> [u32; 4] {
    let x0 = r[0].max(0.0).min(w as f32);
    let y0 = r[1].max(0.0).min(h as f32);
    let x1 = (r[0] + r[2]).max(0.0).min(w as f32);
    let y1 = (r[1] + r[3]).max(0.0).min(h as f32);
    let (x0, y0) = (x0.round() as u32, y0.round() as u32);
    let (x1, y1) = (x1.round() as u32, y1.round() as u32);
    [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
}

fn intersect(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
}

/// `UNBOUND_TRACE` includes `render`: the renderer reports what it skips.
/// `UNBOUND_TRACE_UNIFORMS`: the shaders (by a part of the name) whose draws log their uniforms.
fn trace_uniforms() -> Option<&'static str> {
    static FILTER: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    FILTER
        .get_or_init(|| std::env::var("UNBOUND_TRACE_UNIFORMS").ok())
        .as_deref()
}

pub fn trace_render() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("UNBOUND_TRACE")
            .map(|v| v == "all" || v.split(',').any(|c| c == "render" || c == "render-detail"))
            .unwrap_or(false)
    })
}

/// A texture's anisotropic level under QualitySettings.anisotropicFiltering (`[mode, forced
/// minimum, maximum]`, mode 0 off, 1 per texture, 2 forced on): forced on, every texture filters
/// at least at the forced minimum, except one whose anisoLevel is 0, which opts out (the 6000.0
/// Texture.anisoLevel contract; the Cookie importer writes 0: tests/projects/urp
/// cookie_directional); never above the maximum.
fn effective_aniso([mode, forced_min, global_max]: [i32; 3], level: i32) -> i32 {
    match mode {
        0 => 1,
        2 if level == 0 => 1,
        2 => level.max(forced_min).min(global_max),
        _ => level.min(global_max),
    }
}
