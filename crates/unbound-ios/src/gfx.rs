//! Cross-platform iOS render submission queue, binary `.utex` (ASTC/RGBA) & `.umesh` decoders,
//! and precompiled shader pack loader shared between `Unbound.IosHost` (NativeAOT) and
//! `IosMetalRenderer` (`wgpu` Metal).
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

pub const SHADER_KIND_LIT_3D: u32 = 0;
pub const SHADER_KIND_UNLIT_3D: u32 = 1;
pub const SHADER_KIND_SPRITE_TRANSPARENT: u32 = 2;
pub const SHADER_KIND_UI_OVERLAY: u32 = 3;

pub const DRAW_FLAG_DOUBLE_SIDED: u32 = 1 << 0;
pub const DRAW_FLAG_TMP_SDF: u32 = 1 << 1;
pub const DRAW_FLAG_BLEND_PREMULTIPLIED: u32 = 1 << 2;
pub const DRAW_FLAG_BLEND_ADDITIVE: u32 = 1 << 3;
pub const DRAW_FLAG_CLIP_RECT: u32 = 1 << 4;

/// Interleaved 48-byte vertex matching `Unbound.IosHost` and `.umesh`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IosVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

/// Active camera parameters passed from managed code once per frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IosCameraData {
    pub view_proj: [f32; 16],
    pub camera_pos: [f32; 4],
    pub clear_color: [f32; 4],
    pub clear_flags: i32,
    pub _pad: [i32; 3],
}

impl Default for IosCameraData {
    fn default() -> Self {
        Self {
            view_proj: [
                1.0, 0.0, 0.0, 0.0, //
                0.0, 1.0, 0.0, 0.0, //
                0.0, 0.0, 1.0, 0.0, //
                0.0, 0.0, 0.0, 1.0,
            ],
            camera_pos: [0.0, 0.0, -10.0, 1.0],
            clear_color: [0.192, 0.302, 0.475, 1.0],
            clear_flags: 1,
            _pad: [0; 3],
        }
    }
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

/// Single renderable 3D mesh, 2D sprite, or UI quad draw item.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IosDrawItem {
    pub model: [f32; 16],
    pub base_color: [f32; 4],
    /// `rgb` = emission, `w` = metallic.
    pub emission_metallic: [f32; 4],
    /// `xy` = tiling, `zw` = offset.
    pub uv_st: [f32; 4],
    pub mesh_id: u32,
    pub texture_id: u32,
    pub shader_kind: u32,
    pub flags: u32,
    pub smoothness: f32,
    pub alpha_cutoff: f32,
    pub sorting_order: i32,
    pub _pad: u32,
    /// Optional screen-space scissor rect (`x, y, width, height` in Unity bottom-left pixels)
    /// applied when `DRAW_FLAG_CLIP_RECT` is set.
    pub clip_rect: [f32; 4],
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
            emission_metallic: [0.0, 0.0, 0.0, 0.0],
            uv_st: [1.0, 1.0, 0.0, 0.0],
            mesh_id: 0,
            texture_id: 0,
            shader_kind: SHADER_KIND_LIT_3D,
            flags: 0,
            smoothness: 0.5,
            alpha_cutoff: 0.0,
            sorting_order: 0,
            _pad: 0,
            clip_rect: [0.0, 0.0, 0.0, 0.0],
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
    pub has_camera: bool,
    pub camera: IosCameraData,
    pub lights: [IosLightData; 8],
    pub light_count: u32,
    pub ambient_color: [f32; 4],
    pub draws: Vec<IosDrawItem>,
}

impl Default for SubmittedFrame {
    fn default() -> Self {
        Self {
            has_camera: false,
            camera: IosCameraData::default(),
            lights: [IosLightData::default(); 8],
            light_count: 0,
            ambient_color: [0.22, 0.25, 0.30, 1.0],
            draws: Vec::new(),
        }
    }
}

#[derive(Default)]
struct GfxBridgeState {
    data_dir: PathBuf,
    pending_meshes: Vec<PendingMeshUpload>,
    pending_textures: Vec<PendingTextureUpload>,
    frame: SubmittedFrame,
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

/// Records the active frame's camera, lights, ambient color, and draw list without allocating
/// once the internal draw buffer has warmed up.
pub fn submit_frame(
    camera: Option<IosCameraData>,
    lights: &[IosLightData],
    ambient: [f32; 4],
    draws: &[IosDrawItem],
) {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(cam) = camera {
        g.frame.has_camera = true;
        g.frame.camera = cam;
    }
    let count = lights.len().min(8);
    g.frame.light_count = count as u32;
    for (i, l) in lights.iter().take(count).enumerate() {
        g.frame.lights[i] = *l;
    }
    g.frame.ambient_color = ambient;
    g.frame.draws.clear();
    g.frame.draws.extend_from_slice(draws);
    g.frame_revision = g.frame_revision.wrapping_add(1);
}

/// Drains pending GPU uploads and copies the latest submitted frame into caller-owned storage.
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

    out_frame.has_camera = g.frame.has_camera;
    out_frame.camera = g.frame.camera;
    out_frame.lights = g.frame.lights;
    out_frame.light_count = g.frame.light_count;
    out_frame.ambient_color = g.frame.ambient_color;
    out_frame.draws.clear();
    out_frame.draws.extend_from_slice(&g.frame.draws);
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
/// built-in shader string if a standalone bundle does not include a shader pack).
pub fn load_mobile_uber_wgsl(data_dir: &Path) -> (String, bool) {
    let packed = data_dir.join("unbound/shaders/mobile_uber.wgsl");
    if let Ok(src) = std::fs::read_to_string(&packed)
        && !src.trim().is_empty()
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

/// Compact built-in fallback shader matching `IOS_MOBILE_UBER_WGSL` in `build_ios_assets.rs`.
const FALLBACK_MOBILE_UBER_WGSL: &str = r#"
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
    emission_metallic: vec4<f32>,
    uv_st: vec4<f32>,
    params: vec4<f32>,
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
@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    let world4 = u_draw.model * vec4<f32>(in.position, 1.0);
    if (u_draw.params.y > 2.5) {
        let nx = (world4.x / max(u_frame.screen_params.x, 1.0)) * 2.0 - world4.w;
        let ny = (world4.y / max(u_frame.screen_params.y, 1.0)) * 2.0 - world4.w;
        out.clip_pos = vec4<f32>(nx, ny, 0.0, world4.w);
    } else {
        out.clip_pos = u_frame.view_proj * world4;
    }
    out.world_pos = world4.xyz;
    let n3 = mat3x3<f32>(u_draw.model[0].xyz, u_draw.model[1].xyz, u_draw.model[2].xyz) * in.normal;
    let nlen = length(n3);
    out.world_normal = select(vec3<f32>(0.0, 1.0, 0.0), n3 / nlen, nlen > 1e-5);
    out.uv = in.uv * u_draw.uv_st.xy + u_draw.uv_st.zw;
    out.color = in.color;
    return out;
}
@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(t_albedo, s_albedo, in.uv);
    if (u_draw.params.w > 0.5) {
        let sd = texel.a;
        let threshold = clamp(u_draw.params.x, 0.05, 0.95);
        let width = max(fwidth(sd), 0.025) + max(u_draw.params.z, 0.0);
        let mask = smoothstep(threshold - width, threshold + width, sd);
        let sdf_color = u_draw.base_color * in.color;
        let final_a = sdf_color.a * mask;
        if (final_a < 0.004) { discard; }
        return vec4<f32>(sdf_color.rgb + u_draw.emission_metallic.rgb, final_a);
    }
    let albedo = texel * u_draw.base_color * in.color;
    if (u_draw.params.z > 0.0 && albedo.a < u_draw.params.z) { discard; }
    if (u_draw.params.y > 0.5) {
        return vec4<f32>(albedo.rgb + u_draw.emission_metallic.rgb, albedo.a);
    }
    let N = normalize(in.world_normal);
    let V = normalize(u_frame.camera_pos.xyz - in.world_pos);
    let metallic = clamp(u_draw.emission_metallic.w, 0.0, 1.0);
    let smoothness = clamp(u_draw.params.x, 0.05, 0.99);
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
        }
        let ndl = max(dot(N, L), 0.0);
        if (ndl > 0.0) {
            let H = normalize(L + V);
            let spec = pow(max(dot(N, H), 0.0), spec_power) * mix(0.25, 1.2, smoothness);
            lit = lit + (diff_albedo * ndl + spec_color * spec) * light.color_intensity.rgb * atten;
        }
    }
    return vec4<f32>(lit + u_draw.emission_metallic.rgb, albedo.a);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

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
