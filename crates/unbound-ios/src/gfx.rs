//! iOS multi-pass render submission queue backed by shared `unbound_mobile_runtime` render state,
//! lighting, culling, skybox geometry, and `.utex`/`.umesh` binary decoders.

use anyhow::Result;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub use unbound_mobile_runtime::assets::{
    DecodedUmesh, DecodedUtex, MobileBoneWeight as IosBoneWeight, UMESH_MAGIC, UMESH_VERSION,
    UMESH_VERSION_V1, UTEX_FMT_ASTC_4X4_SRGB, UTEX_FMT_ASTC_4X4_UNORM, UTEX_FMT_ASTC_6X6_SRGB,
    UTEX_FMT_ASTC_6X6_UNORM, UTEX_FMT_ASTC_8X8_SRGB, UTEX_FMT_ASTC_8X8_UNORM, UTEX_FMT_RGBA8_SRGB,
    UTEX_FMT_RGBA8_UNORM, UTEX_MAGIC, UTEX_VERSION, parse_umesh, parse_umesh_full, parse_utex,
    resolve_unbound_path,
};
pub use unbound_mobile_runtime::culling::{
    aabb_intersects_frustum, compute_mesh_bounds, frustum_planes_from_view_proj,
};
pub use unbound_mobile_runtime::lighting::{
    LocalLightUniform as IosLocalLight, MobileLightData as IosLightData,
    SceneLightingUniform as IosSceneLighting,
};
pub use unbound_mobile_runtime::render_state::{
    CLEAR_COLOR_AND_DEPTH, CLEAR_DEPTH_ONLY, CLEAR_NONE, DRAW_MODE_ALPHA_FONT, DRAW_MODE_LIT_3D,
    DRAW_MODE_PACKED_UI, DRAW_MODE_PREMUL_2D, DRAW_MODE_SKYBOX_6SIDED, DRAW_MODE_SKYBOX_PANORAMIC,
    DRAW_MODE_SKYBOX_PROCEDURAL, DRAW_MODE_TMP_SDF, DRAW_MODE_UNLIT_2D, FALLBACK_MOBILE_LIT3D_WGSL,
    FALLBACK_MOBILE_SHADOW_WGSL, FALLBACK_MOBILE_UBER_WGSL, MOBILE_UBER_WGSL_HEADER,
    MobileVertex as IosVertex, draw_state, load_mobile_uber_wgsl,
};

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
    /// `x` = draw mode (0..8), `y/z/w` = mode-specific parameters.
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
                | draw_state::LIT_3D_PIPELINE
                | (draw_state::CULL_BACK << draw_state::CULL_MODE_SHIFT),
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

pub fn set_bundle_data_dir(dir: PathBuf) {
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    g.data_dir = dir;
}

pub fn bundle_data_dir() -> PathBuf {
    gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .data_dir
        .clone()
}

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

/// Queues the shared inward-facing unit skybox cube (full 6-face mesh + per-face meshes) built
/// natively by `unbound_mobile_runtime::skybox`.
pub fn queue_skybox_meshes(full_cube_id: u32, face_mesh_base_id: u32) {
    let verts = unbound_mobile_runtime::skybox::build_skybox_cube_vertices();
    let indices = unbound_mobile_runtime::skybox::build_skybox_cube_indices();
    if full_cube_id != 0 {
        queue_mesh_upload(full_cube_id, &verts, &indices);
    }
    if face_mesh_base_id != 0 {
        let face_indices = unbound_mobile_runtime::skybox::SKYBOX_FACE_INDICES;
        for face in 0..6u32 {
            let start = (face as usize) * 4;
            queue_mesh_upload(
                face_mesh_base_id + face,
                &verts[start..start + 4],
                &face_indices,
            );
        }
    }
}

pub fn queue_packed_mesh(id: u32, rel_path: &str) -> Result<()> {
    let base = bundle_data_dir();
    let full = resolve_unbound_path(&base, rel_path);
    let bytes = std::fs::read(&full)?;
    let (vertices, indices) = parse_umesh(&bytes)?;
    queue_mesh_upload(id, &vertices, &indices);
    Ok(())
}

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

pub fn queue_texture_release(id: u32) {
    if id == 0 {
        return;
    }
    let mut g = gfx()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    g.pending_texture_releases.push(id);
}

pub fn begin_pass(
    clear_flags: u32,
    clear_color: [f32; 4],
    view_proj: [f32; 16],
    camera_pos: [f32; 4],
) {
    begin_pass_target(0, 0, 0, clear_flags, clear_color, view_proj, camera_pos);
}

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

        let mut umesh_v2 = Vec::new();
        umesh_v2.extend_from_slice(UMESH_MAGIC);
        umesh_v2.extend_from_slice(&UMESH_VERSION.to_le_bytes());
        umesh_v2.extend_from_slice(&2u32.to_le_bytes());
        umesh_v2.extend_from_slice(&2u32.to_le_bytes());
        umesh_v2.extend_from_slice(&2u32.to_le_bytes());
        umesh_v2.extend_from_slice(&1u32.to_le_bytes());
        for f in [
            0.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, // v0
            1.0, 2.0, 3.0, 0.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, // v1
        ] {
            umesh_v2.extend_from_slice(&f.to_le_bytes());
        }
        for u in [3u32, 0, 1, 0, 3, 1, 0, 1] {
            umesh_v2.extend_from_slice(&u.to_le_bytes());
        }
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
            CLEAR_COLOR_AND_DEPTH,
            [0.1, 0.2, 0.3, 1.0],
            identity,
            [0.0, 1.0, -5.0, 1.0],
        );
        begin_pass(
            CLEAR_COLOR_AND_DEPTH,
            [0.0, 0.0, 0.0, 1.0],
            identity,
            [0.0, 1.0, -5.0, 1.0],
        );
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
        assert_eq!(releases, vec![42]);
        assert_eq!(frame.passes.len(), 2);
        assert_eq!(frame.passes[0].target_texture_id, 42);
        assert_eq!(frame.passes[1].target_texture_id, 0);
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

        assert!(aabb_intersects_frustum(
            min,
            max,
            &translate(0.0, 0.0, -5.0),
            &planes
        ));
        assert!(!aabb_intersects_frustum(
            min,
            max,
            &translate(0.0, 0.0, 5.0),
            &planes
        ));
        assert!(!aabb_intersects_frustum(
            min,
            max,
            &translate(0.0, 0.0, -150.0),
            &planes
        ));
        assert!(!aabb_intersects_frustum(
            min,
            max,
            &translate(10.0, 0.0, -5.0),
            &planes
        ));
        assert!(aabb_intersects_frustum(
            min,
            max,
            &translate(5.2, 0.0, -5.0),
            &planes
        ));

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
