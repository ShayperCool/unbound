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
pub const UMESH_VERSION: u32 = 1;

pub const CLEAR_NONE: u32 = 0;
pub const CLEAR_DEPTH_ONLY: u32 = 1;
pub const CLEAR_COLOR_AND_DEPTH: u32 = 2;

pub const DRAW_MODE_LIT_3D: u32 = 0;
pub const DRAW_MODE_UNLIT_2D: u32 = 1;
pub const DRAW_MODE_TMP_SDF: u32 = 2;
pub const DRAW_MODE_ALPHA_FONT: u32 = 3;
pub const DRAW_MODE_PREMUL_2D: u32 = 4;
pub const DRAW_MODE_PACKED_UI: u32 = 5;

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

    const STENCIL_REF_MASK: u64 = 0xFF << STENCIL_REF_SHIFT;

    #[inline]
    pub const fn pipeline_key(flags: u64) -> u64 {
        flags & !STENCIL_REF_MASK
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

/// Single renderable 3D mesh, 2D sprite, particle, trail, line, Spine, or uGUI draw item.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IosDrawItem {
    pub model: [f32; 16],
    /// Linear RGBA tint (`a` = alpha).
    pub base_color: [f32; 4],
    /// Mode 0 (Lit3D): linear emission RGB + metallic W.
    /// Mode 2 (TmpSdf): linear outline RGBA.
    pub outline_or_emission: [f32; 4],
    /// `xy` = tiling, `zw` = offset.
    pub uv_st: [f32; 4],
    /// `x` = draw mode (0..5), `y/z/w` = mode-specific parameters.
    pub params: [f32; 4],
    /// Screen-space clip rect `[x_min, y_min, x_max, y_max]` in Unity bottom-left pixels.
    pub clip_rect: [f32; 4],
    pub mesh_id: u32,
    pub texture_id: u32,
    /// Packed `draw_state` bits (blend mode, depth write/compare, color mask, stencil, culling).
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
            params: [DRAW_MODE_LIT_3D as f32, 0.5, 0.0, 0.0],
            clip_rect: [-1e9, -1e9, 1e9, 1e9],
            mesh_id: 0,
            texture_id: 0,
            state_flags: draw_state::BLEND_OPAQUE
                | draw_state::DEPTH_WRITE
                | (4 << draw_state::DEPTH_COMP_SHIFT),
        }
    }
}

#[derive(Debug, Clone)]
pub struct IosRenderPass {
    pub clear_flags: u32,
    pub clear_color: [f32; 4],
    pub view_proj: [f32; 16],
    pub camera_pos: [f32; 4],
    pub draws: Vec<IosDrawItem>,
}

impl Default for IosRenderPass {
    fn default() -> Self {
        Self {
            clear_flags: CLEAR_COLOR_AND_DEPTH,
            clear_color: [0.192, 0.302, 0.475, 1.0],
            view_proj: [
                1.0, 0.0, 0.0, 0.0, //
                0.0, 1.0, 0.0, 0.0, //
                0.0, 0.0, 1.0, 0.0, //
                0.0, 0.0, 0.0, 1.0,
            ],
            camera_pos: [0.0, 0.0, -10.0, 1.0],
            draws: Vec::new(),
        }
    }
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

/// Begins a new camera/overlay render pass inside the frame currently being built.
pub fn begin_pass(
    clear_flags: u32,
    clear_color: [f32; 4],
    view_proj: [f32; 16],
    camera_pos: [f32; 4],
) {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    g.building.passes.push(IosRenderPass {
        clear_flags,
        clear_color,
        view_proj,
        camera_pos,
        draws: Vec::new(),
    });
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

/// Drains pending GPU uploads and copies the latest committed frame into caller-owned storage.
pub fn drain_for_render(
    out_meshes: &mut Vec<PendingMeshUpload>,
    out_textures: &mut Vec<PendingTextureUpload>,
    out_frame: &mut SubmittedFrame,
) {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    out_meshes.clear();
    out_meshes.append(&mut g.pending_meshes);
    out_textures.clear();
    out_textures.append(&mut g.pending_textures);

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
        dst.clear_flags = src.clear_flags;
        dst.clear_color = src.clear_color;
        dst.view_proj = src.view_proj;
        dst.camera_pos = src.camera_pos;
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

/// Decodes a binary `.umesh` payload produced by `unbound build ios`.
pub fn parse_umesh(bytes: &[u8]) -> Result<(Vec<IosVertex>, Vec<u32>)> {
    if bytes.len() < 16 || &bytes[0..4] != UMESH_MAGIC {
        bail!("invalid .umesh magic header");
    }
    let version = read_u32(bytes, 4);
    if version != UMESH_VERSION {
        bail!("unsupported .umesh version {version}");
    }
    let vcount = read_u32(bytes, 8) as usize;
    let icount = read_u32(bytes, 12) as usize;
    let expected = 16usize
        .saturating_add(vcount.saturating_mul(48))
        .saturating_add(icount.saturating_mul(4));
    if bytes.len() < expected {
        bail!("truncated .umesh payload");
    }
    let mut vertices = Vec::with_capacity(vcount);
    let mut off = 16usize;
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
    let mut indices = Vec::with_capacity(icount);
    for _ in 0..icount {
        indices.push(read_u32(bytes, off));
        off += 4;
    }
    Ok((vertices, indices))
}

/// Loads the host-precompiled WGSL shader from `Data/unbound/shaders/` (falling back to the
/// built-in shader string if a standalone bundle does not include a shader pack or uses an older
/// uniform layout).
pub fn load_mobile_uber_wgsl(data_dir: &Path) -> (String, bool) {
    let packed = data_dir.join("unbound/shaders/mobile_uber.wgsl");
    if let Ok(src) = std::fs::read_to_string(&packed)
        && src.contains("clip_rect: vec4<f32>")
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

fn read_f32(bytes: &[u8], off: usize) -> f32 {
    f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

/// Unified multi-mode mobile WGSL shader matching `IOS_MOBILE_UBER_WGSL` in `build_ios_assets.rs`.
pub const FALLBACK_MOBILE_UBER_WGSL: &str = r#"
struct LightData {
    pos_type: vec4<f32>,
    dir_range: vec4<f32>,
    color_intensity: vec4<f32>,
};
struct FrameUniforms {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    ambient_color: vec4<f32>,
    screen_params: vec4<f32>,
    lights: array<LightData, 8>,
};
struct DrawUniforms {
    model: mat4x4<f32>,
    base_color: vec4<f32>,
    outline_or_emission: vec4<f32>,
    uv_st: vec4<f32>,
    // x = mode (0=Lit3D, 1=Unlit2D, 2=TmpSdf, 3=AlphaFont, 4=Premul2D, 5=PackedUi)
    // mode 0 (Lit3D): y = smoothness, z = alpha_cutoff
    // mode 1 (Unlit2D): z = alpha_cutoff, w > 0.5 disables alpha discard (Blend Off opaque)
    // mode 2 (TmpSdf): y = sdf_dilate, z = sdf_outline_width, w = sdf_softness
    // mode 4 (Premul2D): y > 0.5 premultiplies straight-alpha texture sample in shader
    // mode 5 (PackedUi): y = shiny_location, z = shiny_width, w = shiny_brightness
    params: vec4<f32>,
    // [x_min, y_min, x_max, y_max] in Unity bottom-left screen pixels
    clip_rect: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u_frame: FrameUniforms;
@group(1) @binding(0) var<uniform> u_draw: DrawUniforms;
@group(2) @binding(0) var t_albedo: texture_2d<f32>;
@group(2) @binding(1) var s_albedo: sampler;
struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};
struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

fn unpack_vec2_4096(val: f32) -> vec2<f32> {
    let step = 4096.0;
    let prec = 4095.0;
    let q = floor(val / step);
    let x = (val - q * step) / prec;
    let q2 = floor(q / step);
    let y = (q - q2 * step) / prec;
    return vec2<f32>(x, y);
}

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    let world4 = u_draw.model * vec4<f32>(in.position, 1.0);
    out.clip_pos = u_frame.view_proj * world4;
    out.world_pos = world4.xyz;
    let mode = i32(u_draw.params.x + 0.5);
    if (mode == 5) {
        out.uv = unpack_vec2_4096(in.uv.x) * u_draw.uv_st.xy + u_draw.uv_st.zw;
        let extra = unpack_vec2_4096(in.uv.y);
        out.world_normal = vec3<f32>(extra.x, extra.y, 1.0);
    } else {
        let n3 = mat3x3<f32>(u_draw.model[0].xyz, u_draw.model[1].xyz, u_draw.model[2].xyz) * in.normal;
        let nlen = length(n3);
        out.world_normal = select(vec3<f32>(0.0, 1.0, 0.0), n3 / nlen, nlen > 1e-5);
        out.uv = in.uv * u_draw.uv_st.xy + u_draw.uv_st.zw;
    }
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let px = in.clip_pos.x;
    let py = u_frame.screen_params.y - in.clip_pos.y;
    if (px < u_draw.clip_rect.x || px > u_draw.clip_rect.z || py < u_draw.clip_rect.y || py > u_draw.clip_rect.w) {
        discard;
    }

    let texel = textureSample(t_albedo, s_albedo, in.uv);
    let tint = u_draw.base_color * in.color;
    let mode = i32(u_draw.params.x + 0.5);

    if (mode == 2) {
        let dist = texel.a;
        let edge = clamp(0.5 - u_draw.params.y * 0.5, 0.05, 0.95);
        let fw = max(fwidth(dist), 0.002);
        let soft = max(fw, u_draw.params.w * 0.5);
        let outline_w = max(u_draw.params.z, 0.0) * 0.5;
        let face_alpha = smoothstep(edge - soft, edge + soft, dist);
        if (outline_w > 0.001) {
            let out_edge = edge - outline_w;
            let total_alpha = smoothstep(out_edge - soft, out_edge + soft, dist);
            let rgb = mix(u_draw.outline_or_emission.rgb, tint.rgb, face_alpha);
            let a = total_alpha * tint.a;
            if (a < 0.003) { discard; }
            return vec4<f32>(rgb, a);
        }
        let a = face_alpha * tint.a;
        if (a < 0.003) { discard; }
        return vec4<f32>(tint.rgb, a);
    }

    if (mode == 3) {
        let a = texel.a * tint.a;
        if (a < 0.003) { discard; }
        return vec4<f32>(tint.rgb, a);
    }

    if (mode == 4) {
        var out_col: vec4<f32>;
        if (u_draw.params.y > 0.5) {
            let c = texel * tint;
            out_col = vec4<f32>(c.rgb * c.a, c.a);
        } else {
            let c = texel * tint;
            out_col = vec4<f32>(c.rgb * u_draw.base_color.a, c.a);
        }
        let energy = max(out_col.a, max(out_col.r, max(out_col.g, out_col.b)));
        if (energy < 0.002) { discard; }
        return out_col;
    }

    if (mode == 5) {
        var out_col = texel * tint;
        if (out_col.a < 0.002) { discard; }
        let width = max(u_draw.params.z, 0.001);
        let brightness = u_draw.params.w;
        if (brightness > 0.001) {
            let loc = u_draw.params.y;
            let normalized_pos = in.world_normal.x;
            let band = 1.0 - saturate(abs(normalized_pos - loc) / width);
            let shine = smoothstep(0.0, 1.0, band) * brightness * 0.35;
            out_col = vec4<f32>(out_col.rgb + vec3<f32>(shine), out_col.a);
        }
        return out_col;
    }

    let albedo = texel * tint;
    if (u_draw.params.z > 0.0 && albedo.a < u_draw.params.z) { discard; }

    if (mode == 1) {
        if (u_draw.params.w < 0.5 && albedo.a < 0.002) { discard; }
        return vec4<f32>(albedo.rgb + u_draw.outline_or_emission.rgb, albedo.a);
    }

    let N = normalize(in.world_normal);
    let V = normalize(u_frame.camera_pos.xyz - in.world_pos);
    let metallic = clamp(u_draw.outline_or_emission.w, 0.0, 1.0);
    let smoothness = clamp(u_draw.params.y, 0.05, 0.99);
    let spec_power = mix(8.0, 128.0, smoothness * smoothness);
    let spec_color = mix(vec3<f32>(0.04, 0.04, 0.04), albedo.rgb, metallic);
    let diff_albedo = albedo.rgb * (1.0 - metallic * 0.85);
    let hemi = N.y * 0.5 + 0.5;
    var lit = diff_albedo * mix(u_frame.ambient_color.rgb * 0.45, u_frame.ambient_color.rgb * 1.15, hemi);
    let light_count = min(u32(u_frame.screen_params.z + 0.5), 8u);
    for (var i: u32 = 0u; i < light_count; i = i + 1u) {
        let light = u_frame.lights[i];
        var L: vec3<f32>;
        var atten: f32 = 1.0;
        if (light.pos_type.w < 0.5) {
            L = normalize(light.pos_type.xyz);
        } else {
            let to_light = light.pos_type.xyz - in.world_pos;
            let dist = length(to_light);
            L = to_light / max(dist, 1e-4);
            let ratio = clamp(dist / max(light.dir_range.w, 0.01), 0.0, 1.0);
            let sf = 1.0 - ratio * ratio;
            atten = (sf * sf) / (1.0 + dist * dist * 0.08);
            if (light.pos_type.w > 1.5) {
                let spot_cos = dot(-L, normalize(light.dir_range.xyz));
                let outer = light.color_intensity.w;
                let inner = min(outer + 0.12, 1.0);
                atten = atten * clamp((spot_cos - outer) / max(inner - outer, 1e-3), 0.0, 1.0);
            }
        }
        let ndl = max(dot(N, L), 0.0);
        if (ndl > 0.0) {
            let H = normalize(L + V);
            let spec = pow(max(dot(N, H), 0.0), spec_power) * mix(0.25, 1.2, smoothness);
            lit = lit + (diff_albedo * ndl + spec_color * spec) * light.color_intensity.rgb * atten;
        }
    }
    return vec4<f32>(lit + u_draw.outline_or_emission.rgb, albedo.a);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn draw_item_abi_and_state_flags() {
        assert_eq!(offset_of!(IosDrawItem, model), 0);
        assert_eq!(offset_of!(IosDrawItem, base_color), 64);
        assert_eq!(offset_of!(IosDrawItem, outline_or_emission), 80);
        assert_eq!(offset_of!(IosDrawItem, uv_st), 96);
        assert_eq!(offset_of!(IosDrawItem, params), 112);
        assert_eq!(offset_of!(IosDrawItem, clip_rect), 128);
        assert_eq!(offset_of!(IosDrawItem, mesh_id), 144);
        assert_eq!(offset_of!(IosDrawItem, texture_id), 148);
        assert_eq!(offset_of!(IosDrawItem, state_flags), 152);
        assert_eq!(size_of::<IosDrawItem>(), 160);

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

        let mut umesh = Vec::new();
        umesh.extend_from_slice(UMESH_MAGIC);
        umesh.extend_from_slice(&UMESH_VERSION.to_le_bytes());
        umesh.extend_from_slice(&1u32.to_le_bytes());
        umesh.extend_from_slice(&3u32.to_le_bytes());
        for f in [
            1.0f32, 2.0, 3.0, 0.0, 1.0, 0.0, 0.5, 0.25, 1.0, 0.5, 0.25, 1.0,
        ] {
            umesh.extend_from_slice(&f.to_le_bytes());
        }
        for i in [0u32, 0, 0] {
            umesh.extend_from_slice(&i.to_le_bytes());
        }
        let (verts, idxs) = parse_umesh(&umesh).unwrap();
        assert_eq!(verts.len(), 1);
        assert_eq!(verts[0].position, [1.0, 2.0, 3.0]);
        assert_eq!(verts[0].uv, [0.5, 0.25]);
        assert_eq!(idxs, vec![0, 0, 0]);
    }
}
