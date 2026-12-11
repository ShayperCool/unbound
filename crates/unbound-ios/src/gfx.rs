//! Cross-platform iOS multi-pass render submission queue, binary `.utex` (ASTC/RGBA) & `.umesh`
//! decoders, packed GPU pipeline state bits, and precompiled shader loader shared between
//! `Unbound.IosHost` (NativeAOT) and `IosMetalRenderer` (`wgpu` Metal).
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const UTEX_MAGIC: &[u8; 4] = b"UTEX";
pub const UTEX_VERSION: u32 = 1;
pub const UTEX_FMT_RGBA8_SRGB: u32 = 0;
pub const UTEX_FMT_RGBA8_UNORM: u32 = 1;
pub const UTEX_FMT_ASTC_4X4_SRGB: u32 = 2;
pub const UTEX_FMT_ASTC_4X4_UNORM: u32 = 3;
pub const UTEX_FMT_ASTC_6X6_SRGB: u32 = 4;
pub const UTEX_FMT_ASTC_6X6_UNORM: u32 = 5;
pub const UTEX_FMT_ASTC_8X8_SRGB: u32 = 6;
pub const UTEX_FMT_ASTC_8X8_UNORM: u32 = 7;

pub const UMESH_MAGIC: &[u8; 4] = b"UMSH";
pub const UMESH_VERSION_V1: u32 = 1;
pub const UMESH_VERSION: u32 = 2;

pub const CLEAR_NONE: u32 = 0;
pub const CLEAR_DEPTH_ONLY: u32 = 1;
pub const CLEAR_COLOR_AND_DEPTH: u32 = 2;

pub const DRAW_MODE_LIT_3D: u32 = 0;
pub const DRAW_MODE_UNLIT_2D: u32 = 1;
pub const DRAW_MODE_TMP_SDF: u32 = 2;
pub const DRAW_MODE_ALPHA_FONT: u32 = 3;
pub const DRAW_MODE_PREMUL_2D: u32 = 4;
pub const DRAW_MODE_PACKED_UI: u32 = 5;
pub const DRAW_MODE_SKYBOX_PROCEDURAL: u32 = 6;
pub const DRAW_MODE_SKYBOX_6SIDED: u32 = 7;
pub const DRAW_MODE_SKYBOX_PANORAMIC: u32 = 8;

/// Packed 64-bit GPU render pipeline + stencil state bit layout shared with `Unbound.IosHost`.
pub mod draw_state {
    pub const BLEND_ALPHA: u64 = 0;
    pub const BLEND_OPAQUE: u64 = 1;
    pub const BLEND_PREMUL: u64 = 2;
    pub const BLEND_ADDITIVE: u64 = 3;
    pub const BLEND_PREMUL_ADDITIVE: u64 = 4;
    pub const BLEND_MULTIPLY: u64 = 5;
    pub const BLEND_SCREEN: u64 = 6;
    pub const BLEND_MASK: u64 = 0x7;

    pub const DEPTH_WRITE: u64 = 1 << 3;
    pub const DEPTH_COMP_SHIFT: u32 = 4;
    pub const COLOR_WRITE_OFF: u64 = 1 << 8;
    pub const STENCIL_COMP_SHIFT: u32 = 9;
    pub const STENCIL_OP_SHIFT: u32 = 13;
    pub const STENCIL_REF_SHIFT: u32 = 17;
    pub const STENCIL_READ_SHIFT: u32 = 25;
    pub const STENCIL_WRITE_SHIFT: u32 = 33;
    pub const HAS_STENCIL_MASKS: u64 = 1 << 41;
    pub const DOUBLE_SIDED: u64 = 1 << 42;
    pub const FRONT_FACE_CCW: u64 = 1 << 43;
    pub const LIT_3D_PIPELINE: u64 = 1 << 44;
    pub const CAST_SHADOWS: u64 = 1 << 45;
    pub const RECEIVE_SHADOWS: u64 = 1 << 46;

    const STENCIL_REF_MASK: u64 = 0xFF << STENCIL_REF_SHIFT;
    const NON_PIPELINE_MASK: u64 = STENCIL_REF_MASK | CAST_SHADOWS | RECEIVE_SHADOWS;

    #[inline]
    pub const fn pipeline_key(flags: u64) -> u64 {
        flags & !NON_PIPELINE_MASK
    }

    #[inline]
    pub const fn stencil_ref(flags: u64) -> u32 {
        ((flags >> STENCIL_REF_SHIFT) & 0xFF) as u32
    }

    #[inline]
    pub const fn has_stencil(flags: u64) -> bool {
        let comp = (flags >> STENCIL_COMP_SHIFT) & 0xF;
        let op = (flags >> STENCIL_OP_SHIFT) & 0xF;
        (comp != 0 && comp != 8) || op != 0
    }
}

/// Interleaved 48-byte vertex matching `Unbound.IosHost` and `.umesh`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IosVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

/// Active directional, point, or spot light matching WGSL `LightData`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IosLightData {
    /// `xyz` = position (point/spot) or direction toward light (directional); `w` = 0 dir, 1 point, 2 spot.
    pub pos_type: [f32; 4],
    /// `xyz` = forward direction (spot/dir), `w` = range.
    pub dir_range: [f32; 4],
    /// `rgb` = linear color * intensity, `w` = cos(spot_half_angle).
    pub color_intensity: [f32; 4],
}

/// Active local point or spot light matching WGSL `LocalLight` (48 bytes, std140).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IosLocalLight {
    /// `xyz` = world position, `w` = range.
    pub pos_range: [f32; 4],
    /// `rgb` = linear color * intensity, `w` = 0 point / 1 spot.
    pub color_type: [f32; 4],
    /// `xyz` = spot forward direction, `w` = cos(outer half angle).
    pub spot_dir_outer: [f32; 4],
}

/// Per-camera-pass 3D PBR lighting, ambient, fog, and directional shadow parameters matching
/// WGSL `SceneLighting` (416 bytes, std140).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IosSceneLighting {
    pub camera_pos: [f32; 4],
    /// `rgb` = linear sky/flat ambient, `w` = mode (0 Flat, 1 Trilight, 2 Skybox/Hemisphere).
    pub ambient_sky: [f32; 4],
    pub ambient_equator: [f32; 4],
    pub ambient_ground: [f32; 4],
    /// `xyz` = direction toward directional light, `w` = enabled (0/1).
    pub dir_light_dir: [f32; 4],
    /// `rgb` = linear directional color * intensity, `w` = shadow strength (0..1).
    pub dir_light_color: [f32; 4],
    /// `rgb` = linear fog color, `w` = fog mode (0 Off, 1 Linear, 2 Exp, 3 Exp2).
    pub fog_color: [f32; 4],
    /// `x` = fog start, `y` = fog end, `z` = fog density, `w` = local light count (0..4).
    pub fog_params: [f32; 4],
    /// Directional shadow orthographic view-projection matrix (column-major, clip Z in `[0, 1]`).
    pub shadow_vp: [f32; 16],
    /// `x` = depth bias, `y` = normal bias, `z` = inv shadow map size, `w` = shadows enabled (0/1).
    pub shadow_params: [f32; 4],
    pub local_lights: [IosLocalLight; 4],
    pub local_spot_inner: [f32; 4],
}

impl Default for IosSceneLighting {
    fn default() -> Self {
        Self {
            camera_pos: [0.0, 0.0, -10.0, 1.0],
            ambient_sky: [0.212, 0.227, 0.259, 0.0],
            ambient_equator: [0.114, 0.125, 0.133, 0.0],
            ambient_ground: [0.047, 0.043, 0.035, 0.0],
            dir_light_dir: [0.0, 1.0, 0.0, 0.0],
            dir_light_color: [0.0, 0.0, 0.0, 0.0],
            fog_color: [0.5, 0.5, 0.5, 0.0],
            fog_params: [0.0, 300.0, 0.01, 0.0],
            shadow_vp: [
                1.0, 0.0, 0.0, 0.0, //
                0.0, 1.0, 0.0, 0.0, //
                0.0, 0.0, 1.0, 0.0, //
                0.0, 0.0, 0.0, 1.0,
            ],
            shadow_params: [0.002, 0.02, 1.0 / 2048.0, 0.0],
            local_lights: [IosLocalLight::default(); 4],
            local_spot_inner: [0.0; 4],
        }
    }
}

/// Single renderable 3D mesh, 2D sprite, particle, trail, line, Spine, or uGUI draw item.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IosDrawItem {
    pub model: [f32; 16],
    /// Linear RGBA tint (`a` = alpha).
    pub base_color: [f32; 4],
    /// Mode 0 (Lit3D): linear emission RGB + `w` = emission_enabled (0/1).
    /// Mode 2 (TmpSdf): linear outline RGBA.
    pub outline_or_emission: [f32; 4],
    /// `xy` = tiling, `zw` = offset.
    pub uv_st: [f32; 4],
    /// `x` = draw mode (0..5), `y/z/w` = mode-specific parameters.
    /// Mode 0 (Lit3D): `y` = metallic, `z` = smoothness, `w` = normal_scale.
    pub params: [f32; 4],
    /// Screen-space clip rect `[x_min, y_min, x_max, y_max]` in Unity bottom-left pixels.
    pub clip_rect: [f32; 4],
    /// Mode 0 (Lit3D): `x` = receive_shadows (0/1), `y` = has_bump_map (0/1),
    /// `z` = alpha_cutoff, `w` = blinn_phong_hint (0/1).
    pub pbr_extra: [f32; 4],
    pub mesh_id: u32,
    pub texture_id: u32,
    pub bump_texture_id: u32,
    pub _pad: u32,
    /// Packed `draw_state` bits (blend mode, depth write/compare, color mask, stencil, culling, lit3d/shadows).
    pub state_flags: u64,
}

impl Default for IosDrawItem {
    fn default() -> Self {
        Self {
            model: [
                1.0, 0.0, 0.0, 0.0, //
                0.0, 1.0, 0.0, 0.0, //
                0.0, 0.0, 1.0, 0.0, //
                0.0, 0.0, 0.0, 1.0,
            ],
            base_color: [1.0, 1.0, 1.0, 1.0],
            outline_or_emission: [0.0, 0.0, 0.0, 0.0],
            uv_st: [1.0, 1.0, 0.0, 0.0],
            params: [DRAW_MODE_LIT_3D as f32, 0.0, 0.5, 1.0],
            clip_rect: [-1e9, -1e9, 1e9, 1e9],
            pbr_extra: [1.0, 0.0, 0.0, 0.0],
            mesh_id: 0,
            texture_id: 0,
            bump_texture_id: 0,
            _pad: 0,
            state_flags: draw_state::BLEND_OPAQUE
                | draw_state::DEPTH_WRITE
                | (4 << draw_state::DEPTH_COMP_SHIFT)
                | draw_state::LIT_3D_PIPELINE,
        }
    }
}

#[derive(Debug, Clone)]
pub struct IosRenderPass {
    /// Non-zero texture ID of an offscreen `RenderTexture` target; `0` renders to the Metal surface.
    pub target_texture_id: u32,
    pub target_width: u32,
    pub target_height: u32,
    pub clear_flags: u32,
    pub clear_color: [f32; 4],
    pub view_proj: [f32; 16],
    pub camera_pos: [f32; 4],
    pub lighting: IosSceneLighting,
    pub is_overlay: bool,
    pub draws: Vec<IosDrawItem>,
}

impl Default for IosRenderPass {
    fn default() -> Self {
        Self {
            target_texture_id: 0,
            target_width: 0,
            target_height: 0,
            clear_flags: CLEAR_COLOR_AND_DEPTH,
            clear_color: [0.192, 0.302, 0.475, 1.0],
            view_proj: [
                1.0, 0.0, 0.0, 0.0, //
                0.0, 1.0, 0.0, 0.0, //
                0.0, 0.0, 1.0, 0.0, //
                0.0, 0.0, 0.0, 1.0,
            ],
            camera_pos: [0.0, 0.0, -10.0, 1.0],
            lighting: IosSceneLighting::default(),
            is_overlay: false,
            draws: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingRenderTargetEnsure {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub wrap_mode: u32,
    pub filter_mode: u32,
}

#[derive(Debug, Clone)]
pub struct PendingMeshUpload {
    pub id: u32,
    pub vertices: Vec<IosVertex>,
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct PendingTextureUpload {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub wrap_mode: u32,
    pub filter_mode: u32,
    pub mips: Vec<(u32, u32, Vec<u8>)>,
}

#[derive(Debug, Clone)]
pub struct SubmittedFrame {
    pub lights: [IosLightData; 8],
    pub light_count: u32,
    pub ambient_color: [f32; 4],
    pub passes: Vec<IosRenderPass>,
}

impl Default for SubmittedFrame {
    fn default() -> Self {
        Self {
            lights: [IosLightData::default(); 8],
            light_count: 0,
            ambient_color: [0.22, 0.25, 0.30, 1.0],
            passes: Vec::new(),
        }
    }
}

#[derive(Default)]
struct GfxBridgeState {
    data_dir: PathBuf,
    pending_meshes: Vec<PendingMeshUpload>,
    pending_textures: Vec<PendingTextureUpload>,
    pending_render_targets: Vec<PendingRenderTargetEnsure>,
    pending_texture_releases: Vec<u32>,
    building: SubmittedFrame,
    committed: SubmittedFrame,
    frame_revision: u64,
}

static GFX: OnceLock<Mutex<GfxBridgeState>> = OnceLock::new();

fn gfx() -> &'static Mutex<GfxBridgeState> {
    GFX.get_or_init(|| Mutex::new(GfxBridgeState::default()))
}

/// Records the bundle `Data` directory path during `unbound_ios_init`.
pub fn set_bundle_data_dir(dir: PathBuf) {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    g.data_dir = dir;
}

/// Returns the recorded bundle `Data` directory path.
pub fn bundle_data_dir() -> PathBuf {
    gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .data_dir
        .clone()
}

/// Queues a dynamic mesh upload from managed C# code.
pub fn queue_mesh_upload(id: u32, vertices: &[IosVertex], indices: &[u32]) {
    if id == 0 || vertices.is_empty() || indices.is_empty() {
        return;
    }
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    g.pending_meshes.push(PendingMeshUpload {
        id,
        vertices: vertices.to_vec(),
        indices: indices.to_vec(),
    });
}

/// Loads a host-packed `.umesh` directly from `Data/unbound/<rel_path>` and queues it for GPU upload.
pub fn queue_packed_mesh(id: u32, rel_path: &str) -> Result<()> {
    let base = bundle_data_dir();
    let full = resolve_unbound_path(&base, rel_path);
    let bytes = std::fs::read(&full)?;
    let (vertices, indices) = parse_umesh(&bytes)?;
    queue_mesh_upload(id, &vertices, &indices);
    Ok(())
}

/// Queues an uncompressed RGBA8 texture upload from managed C# code.
pub fn queue_texture_rgba(
    id: u32,
    width: u32,
    height: u32,
    srgb: bool,
    wrap_mode: u32,
    filter_mode: u32,
    pixels: &[u8],
) {
    let expected = width.max(1) as usize * height.max(1) as usize * 4;
    if id == 0 || pixels.len() < expected {
        return;
    }
    let fmt = if srgb {
        UTEX_FMT_RGBA8_SRGB
    } else {
        UTEX_FMT_RGBA8_UNORM
    };
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    g.pending_textures.push(PendingTextureUpload {
        id,
        width: width.max(1),
        height: height.max(1),
        format: fmt,
        wrap_mode,
        filter_mode,
        mips: vec![(width.max(1), height.max(1), pixels[..expected].to_vec())],
    });
}

/// Loads a host-packed `.utex` (ASTC or RGBA8 with mips) directly from `Data/unbound/<rel_path>`
/// without copying compressed blocks through the C# managed heap.
pub fn queue_packed_texture(id: u32, rel_path: &str) -> Result<(u32, u32, u32)> {
    let base = bundle_data_dir();
    let full = resolve_unbound_path(&base, rel_path);
    let bytes = std::fs::read(&full)?;
    let decoded = parse_utex(&bytes)?;
    let dims = (decoded.width, decoded.height, decoded.format);
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    g.pending_textures.push(PendingTextureUpload {
        id,
        width: decoded.width,
        height: decoded.height,
        format: decoded.format,
        wrap_mode: decoded.wrap_mode,
        filter_mode: decoded.filter_mode,
        mips: decoded.mips,
    });
    Ok(dims)
}

/// Begins building a new multi-pass frame with shared lights and ambient color.
pub fn begin_frame(lights: &[IosLightData], ambient: [f32; 4]) {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let count = lights.len().min(8);
    g.building.light_count = count as u32;
    for (i, l) in lights.iter().take(count).enumerate() {
        g.building.lights[i] = *l;
    }
    g.building.ambient_color = ambient;
    g.building.passes.clear();
}

/// Queues creation or resize of an offscreen Metal `RenderTexture` target.
pub fn queue_ensure_render_target(
    id: u32,
    width: u32,
    height: u32,
    wrap_mode: u32,
    filter_mode: u32,
) {
    if id == 0 {
        return;
    }
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    g.pending_render_targets.push(PendingRenderTargetEnsure {
        id,
        width: width.max(1),
        height: height.max(1),
        wrap_mode,
        filter_mode,
    });
}

/// Queues release of a GPU texture or offscreen `RenderTexture` by ID.
pub fn queue_texture_release(id: u32) {
    if id == 0 {
        return;
    }
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    g.pending_texture_releases.push(id);
}

/// Begins a new camera/overlay render pass inside the frame currently being built targeting the screen.
pub fn begin_pass(
    clear_flags: u32,
    clear_color: [f32; 4],
    view_proj: [f32; 16],
    camera_pos: [f32; 4],
) {
    begin_pass_target(0, 0, 0, clear_flags, clear_color, view_proj, camera_pos);
}

/// Begins a new render pass targeting either the screen (`target_texture_id == 0`) or an offscreen
/// `RenderTexture` (`target_texture_id != 0`).
pub fn begin_pass_target(
    target_texture_id: u32,
    target_width: u32,
    target_height: u32,
    clear_flags: u32,
    clear_color: [f32; 4],
    view_proj: [f32; 16],
    camera_pos: [f32; 4],
) {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    g.building.passes.push(IosRenderPass {
        target_texture_id,
        target_width,
        target_height,
        clear_flags,
        clear_color,
        view_proj,
        camera_pos,
        lighting: IosSceneLighting {
            camera_pos,
            ..IosSceneLighting::default()
        },
        is_overlay: false,
        draws: Vec::new(),
    });
}

/// Configures 3D PBR lighting, ambient, fog, and directional shadow parameters for the active pass.
pub fn set_pass_lighting(lighting: IosSceneLighting) {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(pass) = g.building.passes.last_mut() {
        pass.lighting = lighting;
        pass.is_overlay = false;
    }
}

/// Marks the active pass as a ScreenSpaceOverlay UI pass (excluded from 3D shadow passes).
pub fn mark_pass_overlay() {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(pass) = g.building.passes.last_mut() {
        pass.is_overlay = true;
        pass.lighting.shadow_params[3] = 0.0;
    }
}

/// Appends draw items to the most recently started pass in the building frame.
pub fn submit_pass_draws(draws: &[IosDrawItem]) {
    if draws.is_empty() {
        return;
    }
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(pass) = g.building.passes.last_mut() {
        pass.draws.extend_from_slice(draws);
    }
}

/// Commits the built multi-pass frame for rendering on the next Metal present.
pub fn finish_frame() {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let GfxBridgeState {
        building,
        committed,
        frame_revision,
        ..
    } = &mut *g;
    std::mem::swap(building, committed);
    *frame_revision = frame_revision.wrapping_add(1);
}

/// Drains pending GPU uploads, render target updates/releases, and copies the latest committed
/// frame into caller-owned storage.
pub fn drain_for_render(
    out_meshes: &mut Vec<PendingMeshUpload>,
    out_textures: &mut Vec<PendingTextureUpload>,
    out_render_targets: &mut Vec<PendingRenderTargetEnsure>,
    out_texture_releases: &mut Vec<u32>,
    out_frame: &mut SubmittedFrame,
) {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    out_meshes.clear();
    out_meshes.append(&mut g.pending_meshes);
    out_textures.clear();
    out_textures.append(&mut g.pending_textures);
    out_render_targets.clear();
    out_render_targets.append(&mut g.pending_render_targets);
    out_texture_releases.clear();
    out_texture_releases.append(&mut g.pending_texture_releases);

    out_frame.lights = g.committed.lights;
    out_frame.light_count = g.committed.light_count;
    out_frame.ambient_color = g.committed.ambient_color;
    // Reuse pass Vecs across frames to avoid per-frame allocations.
    let target_passes = g.committed.passes.len();
    if out_frame.passes.len() < target_passes {
        out_frame
            .passes
            .resize_with(target_passes, IosRenderPass::default);
    } else {
        out_frame.passes.truncate(target_passes);
    }
    for (dst, src) in out_frame.passes.iter_mut().zip(g.committed.passes.iter()) {
        dst.target_texture_id = src.target_texture_id;
        dst.target_width = src.target_width;
        dst.target_height = src.target_height;
        dst.clear_flags = src.clear_flags;
        dst.clear_color = src.clear_color;
        dst.view_proj = src.view_proj;
        dst.camera_pos = src.camera_pos;
        dst.lighting = src.lighting;
        dst.is_overlay = src.is_overlay;
        dst.draws.clear();
        dst.draws.extend_from_slice(&src.draws);
    }
}

/// Decodes a binary `.utex` payload produced by `unbound build ios`.
pub struct DecodedUtex {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub wrap_mode: u32,
    pub filter_mode: u32,
    pub mips: Vec<(u32, u32, Vec<u8>)>,
}

pub fn parse_utex(bytes: &[u8]) -> Result<DecodedUtex> {
    if bytes.len() < 32 || &bytes[0..4] != UTEX_MAGIC {
        bail!("invalid .utex magic header");
    }
    let version = read_u32(bytes, 4);
    if version != UTEX_VERSION {
        bail!("unsupported .utex version {version}");
    }
    let width = read_u32(bytes, 8).max(1);
    let height = read_u32(bytes, 12).max(1);
    let format = read_u32(bytes, 16);
    let wrap_mode = read_u32(bytes, 20);
    let filter_mode = read_u32(bytes, 24);
    let mip_count = read_u32(bytes, 28) as usize;
    if mip_count == 0 || mip_count > 16 {
        bail!("invalid .utex mip count {mip_count}");
    }
    let mut offset = 32usize;
    let mut mips = Vec::with_capacity(mip_count);
    for _ in 0..mip_count {
        if offset + 12 > bytes.len() {
            bail!("truncated .utex mip header");
        }
        let mw = read_u32(bytes, offset).max(1);
        let mh = read_u32(bytes, offset + 4).max(1);
        let len = read_u32(bytes, offset + 8) as usize;
        offset += 12;
        if offset + len > bytes.len() {
            bail!("truncated .utex mip payload");
        }
        mips.push((mw, mh, bytes[offset..offset + len].to_vec()));
        offset += len;
    }
    Ok(DecodedUtex {
        width,
        height,
        format,
        wrap_mode,
        filter_mode,
        mips,
    })
}

/// Per-vertex 4-bone skinning influence matching `UnityEngine.BoneWeight`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IosBoneWeight {
    pub weights: [f32; 4],
    pub bones: [i32; 4],
}

/// Full decoded `.umesh` payload (v1 or v2) including submeshes, bone weights, and bindposes.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedUmesh {
    pub vertices: Vec<IosVertex>,
    pub submeshes: Vec<Vec<u32>>,
    pub bone_weights: Vec<IosBoneWeight>,
    pub bindposes: Vec<[f32; 16]>,
}

/// Decodes a binary `.umesh` (v1 or v2) payload produced by `unbound build ios`, preserving
/// normals, submeshes, bone weights, and bindposes.
pub fn parse_umesh_full(bytes: &[u8]) -> Result<DecodedUmesh> {
    if bytes.len() < 16 || &bytes[0..4] != UMESH_MAGIC {
        bail!("invalid .umesh magic header");
    }
    let version = read_u32(bytes, 4);
    match version {
        UMESH_VERSION_V1 => {
            let vcount = read_u32(bytes, 8) as usize;
            let icount = read_u32(bytes, 12) as usize;
            let expected = 16usize
                .saturating_add(vcount.saturating_mul(48))
                .saturating_add(icount.saturating_mul(4));
            if bytes.len() < expected {
                bail!("truncated .umesh v1 payload");
            }
            let (vertices, mut off) = read_umesh_vertices(bytes, 16, vcount);
            let mut indices = Vec::with_capacity(icount);
            for _ in 0..icount {
                indices.push(read_u32(bytes, off));
                off += 4;
            }
            Ok(DecodedUmesh {
                vertices,
                submeshes: vec![indices],
                bone_weights: Vec::new(),
                bindposes: Vec::new(),
            })
        }
        UMESH_VERSION => {
            if bytes.len() < 24 {
                bail!("truncated .umesh v2 header");
            }
            let vcount = read_u32(bytes, 8) as usize;
            let submesh_count = read_u32(bytes, 12) as usize;
            let bw_count = read_u32(bytes, 16) as usize;
            let bp_count = read_u32(bytes, 20) as usize;
            let verts_end = 24usize.saturating_add(vcount.saturating_mul(48));
            if bytes.len() < verts_end {
                bail!("truncated .umesh v2 vertex payload");
            }
            let (vertices, mut off) = read_umesh_vertices(bytes, 24, vcount);
            let mut submeshes = Vec::with_capacity(submesh_count);
            for _ in 0..submesh_count {
                if off + 4 > bytes.len() {
                    bail!("truncated .umesh v2 submesh header");
                }
                let icount = read_u32(bytes, off) as usize;
                off += 4;
                let sub_end = off.saturating_add(icount.saturating_mul(4));
                if bytes.len() < sub_end {
                    bail!("truncated .umesh v2 submesh indices");
                }
                let mut indices = Vec::with_capacity(icount);
                for _ in 0..icount {
                    indices.push(read_u32(bytes, off));
                    off += 4;
                }
                submeshes.push(indices);
            }
            let skin_end = off
                .saturating_add(bw_count.saturating_mul(32))
                .saturating_add(bp_count.saturating_mul(64));
            if bytes.len() < skin_end {
                bail!("truncated .umesh v2 skinning payload");
            }
            let mut bone_weights = Vec::with_capacity(bw_count);
            for _ in 0..bw_count {
                bone_weights.push(IosBoneWeight {
                    weights: [
                        read_f32(bytes, off),
                        read_f32(bytes, off + 4),
                        read_f32(bytes, off + 8),
                        read_f32(bytes, off + 12),
                    ],
                    bones: [
                        read_i32(bytes, off + 16),
                        read_i32(bytes, off + 20),
                        read_i32(bytes, off + 24),
                        read_i32(bytes, off + 28),
                    ],
                });
                off += 32;
            }
            let mut bindposes = Vec::with_capacity(bp_count);
            for _ in 0..bp_count {
                let mut m = [0.0f32; 16];
                for slot in &mut m {
                    *slot = read_f32(bytes, off);
                    off += 4;
                }
                bindposes.push(m);
            }
            Ok(DecodedUmesh {
                vertices,
                submeshes,
                bone_weights,
                bindposes,
            })
        }
        other => bail!("unsupported .umesh version {other}"),
    }
}

fn read_umesh_vertices(bytes: &[u8], mut off: usize, vcount: usize) -> (Vec<IosVertex>, usize) {
    let mut vertices = Vec::with_capacity(vcount);
    for _ in 0..vcount {
        vertices.push(IosVertex {
            position: [
                read_f32(bytes, off),
                read_f32(bytes, off + 4),
                read_f32(bytes, off + 8),
            ],
            normal: [
                read_f32(bytes, off + 12),
                read_f32(bytes, off + 16),
                read_f32(bytes, off + 20),
            ],
            uv: [read_f32(bytes, off + 24), read_f32(bytes, off + 28)],
            color: [
                read_f32(bytes, off + 32),
                read_f32(bytes, off + 36),
                read_f32(bytes, off + 40),
                read_f32(bytes, off + 44),
            ],
        });
        off += 48;
    }
    (vertices, off)
}

/// Decodes a binary `.umesh` payload produced by `unbound build ios` into flat GPU buffers.
pub fn parse_umesh(bytes: &[u8]) -> Result<(Vec<IosVertex>, Vec<u32>)> {
    let full = parse_umesh_full(bytes)?;
    let total_indices: usize = full.submeshes.iter().map(Vec::len).sum();
    let mut indices = Vec::with_capacity(total_indices);
    for sub in full.submeshes {
        indices.extend_from_slice(&sub);
    }
    Ok((full.vertices, indices))
}

/// Version header line embedded at the top of `mobile_uber.wgsl` so stale packed shaders fall back
/// cleanly to the runtime's matching WGSL source.
pub const MOBILE_UBER_WGSL_HEADER: &str = "// UNBOUND_MOBILE_UBER_WGSL_V5";

/// Loads the host-precompiled WGSL shader from `Data/unbound/shaders/` (falling back to the
/// built-in shader string if a standalone bundle does not include a shader pack or uses an older
/// uniform layout).
pub fn load_mobile_uber_wgsl(data_dir: &Path) -> (String, bool) {
    let packed = data_dir.join("unbound/shaders/mobile_uber.wgsl");
    if let Ok(src) = std::fs::read_to_string(&packed)
        && src.starts_with(MOBILE_UBER_WGSL_HEADER)
    {
        return (src, true);
    }
    (FALLBACK_MOBILE_UBER_WGSL.to_string(), false)
}

fn resolve_unbound_path(data_dir: &Path, rel_path: &str) -> PathBuf {
    let clean = rel_path.trim_start_matches('/');
    let under_unbound = data_dir.join("unbound").join(clean);
    if under_unbound.is_file() {
        under_unbound
    } else {
        data_dir.join(clean)
    }
}

fn read_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn read_i32(bytes: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn read_f32(bytes: &[u8], off: usize) -> f32 {
    f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

/// Computes the finite local-space axis-aligned bounding box of a mesh's vertices.
/// Returns `None` if no vertex has finite coordinates.
pub fn compute_mesh_bounds(vertices: &[IosVertex]) -> Option<([f32; 3], [f32; 3])> {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for v in vertices {
        let [x, y, z] = v.position;
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            continue;
        }
        any = true;
        if x < min[0] {
            min[0] = x;
        }
        if y < min[1] {
            min[1] = y;
        }
        if z < min[2] {
            min[2] = z;
        }
        if x > max[0] {
            max[0] = x;
        }
        if y > max[1] {
            max[1] = y;
        }
        if z > max[2] {
            max[2] = z;
        }
    }
    any.then_some((min, max))
}

/// Extracts the six inward-pointing clip-space frustum planes (`[nx, ny, nz, d]`) from a
/// column-major `view_proj` matrix using wgpu's `[0, 1]` Z clip range (Gribb-Hartmann).
/// Returns `None` if the matrix contains non-finite entries.
pub fn frustum_planes_from_view_proj(m: &[f32; 16]) -> Option<[[f32; 4]; 6]> {
    if !m.iter().all(|v| v.is_finite()) {
        return None;
    }
    let row = |r: usize| [m[r], m[4 + r], m[8 + r], m[12 + r]];
    let r0 = row(0);
    let r1 = row(1);
    let r2 = row(2);
    let r3 = row(3);
    let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
    let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
    Some([
        add(r3, r0), // Left:   x >= -w
        sub(r3, r0), // Right:  x <=  w
        add(r3, r1), // Bottom: y >= -w
        sub(r3, r1), // Top:    y <=  w
        r2,          // Near:   z >=  0 (wgpu [0, 1] depth)
        sub(r3, r2), // Far:    z <=  w
    ])
}

/// Tests whether a local-space AABB transformed by a column-major `model` matrix intersects (or
/// touches) the six inward-pointing frustum planes. Non-finite transforms conservatively return
/// `true` so unusual content is never falsely culled.
#[inline]
pub fn aabb_intersects_frustum(
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
    model: &[f32; 16],
    planes: &[[f32; 4]; 6],
) -> bool {
    if !model.iter().all(|v| v.is_finite()) {
        return true;
    }
    let lc = [
        0.5 * (bounds_min[0] + bounds_max[0]),
        0.5 * (bounds_min[1] + bounds_max[1]),
        0.5 * (bounds_min[2] + bounds_max[2]),
    ];
    let le = [
        0.5 * (bounds_max[0] - bounds_min[0]),
        0.5 * (bounds_max[1] - bounds_min[1]),
        0.5 * (bounds_max[2] - bounds_min[2]),
    ];
    // Transform local center to world space (column-major 4x4).
    let wc = [
        model[0] * lc[0] + model[4] * lc[1] + model[8] * lc[2] + model[12],
        model[1] * lc[0] + model[5] * lc[1] + model[9] * lc[2] + model[13],
        model[2] * lc[0] + model[6] * lc[1] + model[10] * lc[2] + model[14],
    ];
    // Conservative world-space AABB extents from abs(3x3 basis) * local extents.
    let we = [
        model[0].abs() * le[0] + model[4].abs() * le[1] + model[8].abs() * le[2],
        model[1].abs() * le[0] + model[5].abs() * le[1] + model[9].abs() * le[2],
        model[2].abs() * le[0] + model[6].abs() * le[1] + model[10].abs() * le[2],
    ];
    for p in planes {
        let dist = p[0] * wc[0] + p[1] * wc[1] + p[2] * wc[2] + p[3];
        let radius = p[0].abs() * we[0] + p[1].abs() * we[1] + p[2].abs() * we[2];
        if dist + radius < 0.0 {
            return false;
        }
    }
    true
}

/// Unified multi-mode mobile WGSL shader shared with `crates/unbound/src/build_ios_assets.rs`.
pub const FALLBACK_MOBILE_UBER_WGSL: &str = include_str!("mobile_uber.wgsl");

/// Dedicated 3D PBR + Blinn-Phong + PCF shadow Metal WGSL shader.
pub const FALLBACK_MOBILE_LIT3D_WGSL: &str = include_str!("mobile_lit3d.wgsl");

/// Dedicated 2048² directional shadow-caster Metal WGSL shader.
pub const FALLBACK_MOBILE_SHADOW_WGSL: &str = include_str!("mobile_shadow.wgsl");

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn draw_item_abi_and_state_flags() {
        assert_eq!(size_of::<IosLocalLight>(), 48);
        assert_eq!(size_of::<IosSceneLighting>(), 416);
        assert_eq!(offset_of!(IosSceneLighting, shadow_vp), 128);
        assert_eq!(offset_of!(IosSceneLighting, shadow_params), 192);
        assert_eq!(offset_of!(IosSceneLighting, local_lights), 208);
        assert_eq!(offset_of!(IosSceneLighting, local_spot_inner), 400);

        assert_eq!(offset_of!(IosDrawItem, model), 0);
        assert_eq!(offset_of!(IosDrawItem, base_color), 64);
        assert_eq!(offset_of!(IosDrawItem, outline_or_emission), 80);
        assert_eq!(offset_of!(IosDrawItem, uv_st), 96);
        assert_eq!(offset_of!(IosDrawItem, params), 112);
        assert_eq!(offset_of!(IosDrawItem, clip_rect), 128);
        assert_eq!(offset_of!(IosDrawItem, pbr_extra), 144);
        assert_eq!(offset_of!(IosDrawItem, mesh_id), 160);
        assert_eq!(offset_of!(IosDrawItem, texture_id), 164);
        assert_eq!(offset_of!(IosDrawItem, bump_texture_id), 168);
        assert_eq!(offset_of!(IosDrawItem, state_flags), 176);
        assert_eq!(size_of::<IosDrawItem>(), 184);

        let flags = draw_state::BLEND_PREMUL
            | (3u64 << draw_state::STENCIL_COMP_SHIFT)
            | (2u64 << draw_state::STENCIL_OP_SHIFT)
            | (42u64 << draw_state::STENCIL_REF_SHIFT);
        assert!(draw_state::has_stencil(flags));
        assert_eq!(draw_state::stencil_ref(flags), 42);
        let flags_diff_ref = (flags & !(0xFFu64 << draw_state::STENCIL_REF_SHIFT))
            | (7u64 << draw_state::STENCIL_REF_SHIFT);
        assert_eq!(
            draw_state::pipeline_key(flags),
            draw_state::pipeline_key(flags_diff_ref)
        );

        let lit_base =
            draw_state::BLEND_OPAQUE | draw_state::DEPTH_WRITE | draw_state::LIT_3D_PIPELINE;
        assert_eq!(
            draw_state::pipeline_key(lit_base),
            draw_state::pipeline_key(
                lit_base | draw_state::CAST_SHADOWS | draw_state::RECEIVE_SHADOWS
            )
        );
        assert_ne!(
            draw_state::pipeline_key(lit_base),
            draw_state::pipeline_key(draw_state::BLEND_OPAQUE | draw_state::DEPTH_WRITE)
        );
    }

    #[test]
    fn utex_and_umesh_decoders_roundtrip() {
        let mut utex = Vec::new();
        utex.extend_from_slice(UTEX_MAGIC);
        utex.extend_from_slice(&UTEX_VERSION.to_le_bytes());
        utex.extend_from_slice(&8u32.to_le_bytes());
        utex.extend_from_slice(&8u32.to_le_bytes());
        utex.extend_from_slice(&UTEX_FMT_ASTC_4X4_SRGB.to_le_bytes());
        utex.extend_from_slice(&0u32.to_le_bytes());
        utex.extend_from_slice(&1u32.to_le_bytes());
        utex.extend_from_slice(&1u32.to_le_bytes());
        utex.extend_from_slice(&8u32.to_le_bytes());
        utex.extend_from_slice(&8u32.to_le_bytes());
        utex.extend_from_slice(&64u32.to_le_bytes());
        utex.extend_from_slice(&[0xAB; 64]);

        let parsed = parse_utex(&utex).unwrap();
        assert_eq!(parsed.width, 8);
        assert_eq!(parsed.height, 8);
        assert_eq!(parsed.format, UTEX_FMT_ASTC_4X4_SRGB);
        assert_eq!(parsed.mips.len(), 1);
        assert_eq!(parsed.mips[0].2.len(), 64);

        // v1 backward compatibility
        let mut umesh_v1 = Vec::new();
        umesh_v1.extend_from_slice(UMESH_MAGIC);
        umesh_v1.extend_from_slice(&UMESH_VERSION_V1.to_le_bytes());
        umesh_v1.extend_from_slice(&1u32.to_le_bytes());
        umesh_v1.extend_from_slice(&3u32.to_le_bytes());
        for f in [
            1.0f32, 2.0, 3.0, 0.0, 1.0, 0.0, 0.5, 0.25, 1.0, 0.5, 0.25, 1.0,
        ] {
            umesh_v1.extend_from_slice(&f.to_le_bytes());
        }
        for i in [0u32, 0, 0] {
            umesh_v1.extend_from_slice(&i.to_le_bytes());
        }
        let (verts, idxs) = parse_umesh(&umesh_v1).unwrap();
        assert_eq!(verts.len(), 1);
        assert_eq!(verts[0].position, [1.0, 2.0, 3.0]);
        assert_eq!(verts[0].normal, [0.0, 1.0, 0.0]);
        assert_eq!(verts[0].uv, [0.5, 0.25]);
        assert_eq!(idxs, vec![0, 0, 0]);

        // v2 with multiple submeshes, bone weights, and bindposes
        let mut umesh_v2 = Vec::new();
        umesh_v2.extend_from_slice(UMESH_MAGIC);
        umesh_v2.extend_from_slice(&UMESH_VERSION.to_le_bytes());
        umesh_v2.extend_from_slice(&2u32.to_le_bytes()); // vcount
        umesh_v2.extend_from_slice(&2u32.to_le_bytes()); // submesh_count
        umesh_v2.extend_from_slice(&2u32.to_le_bytes()); // bone_weight_count
        umesh_v2.extend_from_slice(&1u32.to_le_bytes()); // bindpose_count
        for f in [
            0.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, // v0
            1.0, 2.0, 3.0, 0.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, // v1
        ] {
            umesh_v2.extend_from_slice(&f.to_le_bytes());
        }
        // submesh 0: 3 indices; submesh 1: 3 indices
        for u in [3u32, 0, 1, 0, 3, 1, 0, 1] {
            umesh_v2.extend_from_slice(&u.to_le_bytes());
        }
        // 2 bone weights
        for (ws, bs) in [
            ([0.75f32, 0.25, 0.0, 0.0], [0i32, 1, 0, 0]),
            ([1.0f32, 0.0, 0.0, 0.0], [1i32, 0, 0, 0]),
        ] {
            for w in ws {
                umesh_v2.extend_from_slice(&w.to_le_bytes());
            }
            for b in bs {
                umesh_v2.extend_from_slice(&b.to_le_bytes());
            }
        }
        // 1 identity bindpose
        let id_mat = [
            1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        for f in id_mat {
            umesh_v2.extend_from_slice(&f.to_le_bytes());
        }
        let full = parse_umesh_full(&umesh_v2).unwrap();
        assert_eq!(full.vertices.len(), 2);
        assert_eq!(full.vertices[1].normal, [0.0, 1.0, 0.0]);
        assert_eq!(full.submeshes, vec![vec![0, 1, 0], vec![1, 0, 1]]);
        assert_eq!(full.bone_weights.len(), 2);
        assert_eq!(full.bone_weights[0].weights, [0.75, 0.25, 0.0, 0.0]);
        assert_eq!(full.bone_weights[0].bones, [0, 1, 0, 0]);
        assert_eq!(full.bindposes, vec![id_mat]);
    }

    #[test]
    fn ios_render_target_pass_release_and_skybox_shader_parity() {
        let mut meshes = Vec::new();
        let mut textures = Vec::new();
        let mut render_targets = Vec::new();
        let mut releases = Vec::new();
        let mut frame = SubmittedFrame::default();
        // Drain any state from prior tests.
        drain_for_render(
            &mut meshes,
            &mut textures,
            &mut render_targets,
            &mut releases,
            &mut frame,
        );

        let identity = [
            1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        begin_frame(&[], [0.2, 0.2, 0.2, 1.0]);
        queue_ensure_render_target(42, 512, 256, 1, 1);
        begin_pass_target(
            42,
            512,
            256,
            1,
            [0.1, 0.2, 0.3, 1.0],
            identity,
            [0.0, 1.0, -5.0, 1.0],
        );
        // Control: display pass uses target_texture_id == 0.
        begin_pass(1, [0.0, 0.0, 0.0, 1.0], identity, [0.0, 1.0, -5.0, 1.0]);
        finish_frame();
        queue_texture_release(42);

        drain_for_render(
            &mut meshes,
            &mut textures,
            &mut render_targets,
            &mut releases,
            &mut frame,
        );
        assert_eq!(render_targets.len(), 1);
        assert_eq!(render_targets[0].id, 42);
        assert_eq!(render_targets[0].width, 512);
        assert_eq!(render_targets[0].height, 256);
        assert_eq!(releases, vec![42]);
        assert_eq!(frame.passes.len(), 2);
        assert_eq!(frame.passes[0].target_texture_id, 42);
        assert_eq!(frame.passes[0].target_width, 512);
        assert_eq!(frame.passes[0].target_height, 256);
        assert_eq!(frame.passes[1].target_texture_id, 0);

        // Embedded shader header must match runtime constant and support skybox modes + hue-preserving HDR clamp.
        assert!(FALLBACK_MOBILE_UBER_WGSL.starts_with(MOBILE_UBER_WGSL_HEADER));
        assert!(FALLBACK_MOBILE_UBER_WGSL.contains("mode == 6"));
        assert!(FALLBACK_MOBILE_UBER_WGSL.contains("mode == 7"));
        assert!(FALLBACK_MOBILE_UBER_WGSL.contains("mode == 8"));
        assert!(
            FALLBACK_MOBILE_UBER_WGSL.contains("let py = u_frame.screen_params.y - in.clip_pos.y;")
        );
        assert!(FALLBACK_MOBILE_UBER_WGSL.contains("select(hdr, hdr / peak, peak > 1.0)"));
    }

    #[test]
    fn rect_mask_2d_clip_y_matches_both_onscreen_and_y_flipped_offscreen_passes() {
        // Verify that for any NDC y (whether produced by a normal on-screen view_proj or a
        // Y-flipped offscreen RenderTexture view_proj), the managed ProjectClipCorner formula
        // sy = (y_ndc * 0.5 + 0.5) * h equals the fragment shader's py = h - frag_y where
        // wgpu/Metal/Vulkan computes frag_y = (1 - y_ndc) * 0.5 * h.
        let h = 1080.0f32;
        for &y_world_ndc in &[-0.85f32, -0.25, 0.0, 0.35, 0.9] {
            for &y_flip in &[1.0f32, -1.0f32] {
                let y_ndc = y_world_ndc * y_flip;
                let projected_sy = (y_ndc * 0.5 + 0.5) * h;
                let frag_clip_y = (1.0 - y_ndc) * 0.5 * h;
                let shader_py = h - frag_clip_y;
                assert!(
                    (shader_py - projected_sy).abs() < 1e-4,
                    "mismatch for y_world_ndc={y_world_ndc}, y_flip={y_flip}: projected_sy={projected_sy}, shader_py={shader_py}"
                );
            }
        }
    }

    #[test]
    fn frustum_culling_accepts_visible_and_rejects_outside_and_behind_camera() {
        // Unity-style perspective projection looking down -Z (camera at origin, fov 90, aspect 1, near 0.1, far 100).
        let near = 0.1f32;
        let far = 100.0f32;
        let vp = [
            1.0,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            0.0,
            0.0,
            0.0,
            -far / (far - near),
            -1.0,
            0.0,
            0.0,
            -(far * near) / (far - near),
            0.0,
        ];
        let planes = frustum_planes_from_view_proj(&vp).expect("finite vp");
        let translate = |tx: f32, ty: f32, tz: f32| {
            [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, tx, ty, tz, 1.0,
            ]
        };
        let min = [-0.5, -0.5, -0.5];
        let max = [0.5, 0.5, 0.5];

        // Inside frustum in front of camera (-Z).
        assert!(aabb_intersects_frustum(
            min,
            max,
            &translate(0.0, 0.0, -5.0),
            &planes
        ));
        // Behind camera (+Z).
        assert!(!aabb_intersects_frustum(
            min,
            max,
            &translate(0.0, 0.0, 5.0),
            &planes
        ));
        // Beyond far plane.
        assert!(!aabb_intersects_frustum(
            min,
            max,
            &translate(0.0, 0.0, -150.0),
            &planes
        ));
        // Far to the right of frustum at z = -5 (frustum half-width = 5).
        assert!(!aabb_intersects_frustum(
            min,
            max,
            &translate(10.0, 0.0, -5.0),
            &planes
        ));
        // Straddling frustum edge at x = 5.2 (radius 0.5 reaches 4.7 <= 5.0) must stay visible.
        assert!(aabb_intersects_frustum(
            min,
            max,
            &translate(5.2, 0.0, -5.0),
            &planes
        ));

        // Control: flipped-Y offscreen RenderTexture projection keeps the same visibility.
        let mut vp_flip = vp;
        vp_flip[5] = -vp_flip[5];
        let planes_flip = frustum_planes_from_view_proj(&vp_flip).expect("finite flipped vp");
        assert!(aabb_intersects_frustum(
            min,
            max,
            &translate(0.0, 0.0, -5.0),
            &planes_flip
        ));
        assert!(!aabb_intersects_frustum(
            min,
            max,
            &translate(0.0, 10.0, -5.0),
            &planes_flip
        ));

        // Non-finite vertex coordinates are skipped when computing bounds.
        let verts = [
            IosVertex {
                position: [f32::NAN, 0.0, 0.0],
                ..Default::default()
            },
            IosVertex {
                position: [-1.0, 2.0, -3.0],
                ..Default::default()
            },
            IosVertex {
                position: [4.0, -5.0, 6.0],
                ..Default::default()
            },
        ];
        assert_eq!(
            compute_mesh_bounds(&verts),
            Some(([-1.0, -5.0, -3.0], [4.0, 2.0, 6.0]))
        );
    }
}
