use super::types::{
    FADE_GAP_EPSILON, FADE_GAP_LIMIT, LIGHT_TYPE_DIRECTIONAL, MAX_PER_OBJECT_LIGHTS,
    NativeSlotLighting, RENDER_MODE_FORCE_PIXEL, RENDER_MODE_FORCE_VERTEX,
    SLOT_LIGHT_BAKED_STATIC_ST, SLOT_LIGHT_HAS_LIGHTMAP, SLOT_LIGHT_HAS_OCCLUSION,
    SLOT_LIGHT_HAS_REFLECTION, SLOT_LIGHT_HAS_SH, SLOT_LIGHT_ZERO_SH,
};
use crate::light_indexing::{self, LightCandidate, NativeObjectIndexRange, NativePreparedLight};
use crate::render_world::{RENDERER_FLAG_LIGHTMAPPED, RendererTable};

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
    /// Non-zero when `color` is gamma-encoded (`QualitySettings.activeColorSpace == Gamma`).
    /// Vertex and ForwardAdd pixel passes consume `color` directly, while SH accumulation
    /// (`compute_builtin_spherical_sh`) converts it to linear space.
    pub color_is_gamma: u8,
    pub _pad0: u8,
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
pub(super) struct ResolvedObjectLights {
    pub(super) offset: f32,
    pub(super) count: f32,
    pub(super) main_lit: f32,
    pub(super) indices: [f32; MAX_PER_OBJECT_LIGHTS],
}

impl ResolvedObjectLights {
    #[inline]
    pub(super) fn same_bits(&self, other: &Self) -> bool {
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
        self.lights.shrink_to_fit();
        self.culling_indices.clear();
        self.culling_indices.shrink_to_fit();
        self.culling_in_lightmap.clear();
        self.culling_in_lightmap.shrink_to_fit();
        self.slot_ranges.clear();
        self.slot_ranges.shrink_to_fit();
        self.candidates.clear();
        self.candidates.shrink_to_fit();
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
    pub(super) fn resolve_for_slot(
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
    pub(super) pixel_indices: Vec<usize>,
    pub(super) vertex_indices: Vec<usize>,
    pub(super) spherical_indices: Vec<(usize, f32)>,
}

impl BuiltinLightStore {
    pub fn clear(&mut self) {
        self.pixel_light_count = 4;
        self.screen_shadows = false;
        self.ambient_sh = [[0.0; 4]; 7];
        self.lights.clear();
        self.lights.shrink_to_fit();
        self.candidates.clear();
        self.candidates.shrink_to_fit();
        self.pixel_indices.clear();
        self.pixel_indices.shrink_to_fit();
        self.vertex_indices.clear();
        self.vertex_indices.shrink_to_fit();
        self.spherical_indices.clear();
        self.spherical_indices.shrink_to_fit();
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
    pub(super) fn classify_for_slot(
        &mut self,
        renderers: &RendererTable,
        slot: usize,
    ) -> (f32, f32) {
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

#[inline]
pub(super) fn lighting_compatible_for_batch(
    head: Option<&NativeSlotLighting>,
    next: Option<&NativeSlotLighting>,
    need_lightmaps: bool,
    need_probes: bool,
    need_reflections: bool,
    static_batch: bool,
) -> bool {
    let head_wind = head.map_or(0, |a| a.wind_profile_id);
    let next_wind = next.map_or(0, |b| b.wind_profile_id);
    if head_wind != next_wind {
        return false;
    }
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
pub(super) fn compute_builtin_spherical_sh(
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
        // where `c` is in linear space (SH coefficients are always linear; shaders apply
        // `LinearToGammaSpace` under `UNITY_COLORSPACE_GAMMA`) and `scale = intensity * 2f = 1f`.
        let base_col = if bl.color_is_gamma != 0 {
            [
                crate::particle_mesh::color::gamma_to_linear_space(bl.color[0]),
                crate::particle_mesh::color::gamma_to_linear_space(bl.color[1]),
                crate::particle_mesh::color::gamma_to_linear_space(bl.color[2]),
            ]
        } else {
            [bl.color[0], bl.color[1], bl.color[2]]
        };
        let scale = share * atten;
        let col = [
            base_col[0] * scale * DIR_IRRADIANCE_SCALE,
            base_col[1] * scale * DIR_IRRADIANCE_SCALE,
            base_col[2] * scale * DIR_IRRADIANCE_SCALE,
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
