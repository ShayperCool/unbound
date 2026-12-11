//! Android `wgpu` surface, device, and unified 2D/UI/TMP/Sprite/Spine/3D renderer supporting
//! Vulkan (preferred) and OpenGL ES 3 fallback.
#![cfg(target_os = "android")]

use crate::asset_pack::AndroidPackManifest;
use crate::managed_host::{
    AndroidGpuIdentity, CLEAR_COLOR_AND_DEPTH, CLEAR_DEPTH_ONLY, CLEAR_NONE, MeshUpload,
    RenderPassCmd, RenderTargetSpec, SceneLightingUniform, TextureUpload, TextureUploadData,
    VERTEX_FLOATS, draw_state, scene_state,
};
use crate::plugins;
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::sync::Arc;
use unbound_plugin_api::{RENDERER_OPENGLES30, RENDERER_VULKAN};
use winit::window::Window;

const DEPTH_STENCIL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
const SHADOW_COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Use the same depth-stencil format as the main pass so GLES3 FBO rebinding replaces both
/// `GL_DEPTH_ATTACHMENT` and `GL_STENCIL_ATTACHMENT` atomically (`GL_FRAMEBUFFER_COMPLETE`).
const SHADOW_DEPTH_FORMAT: wgpu::TextureFormat = DEPTH_STENCIL_FORMAT;
/// Alignment for dynamic uniform buffer slices (guaranteed valid for all Vulkan & GLES3 devices).
const UNIFORM_STRIDE: usize = 256;
const UNIFORM_BYTES: u64 = 224;
const LIGHTING_STRIDE: usize = 512;
const LIGHTING_BYTES: u64 = std::mem::size_of::<SceneLightingUniform>() as u64;
const VERTEX_STRIDE_BYTES: u64 = (VERTEX_FLOATS * std::mem::size_of::<f32>()) as u64;

const SHADER_WGSL: &str = r#"
struct DrawUniforms {
    mvp: mat4x4<f32>,
    model: mat4x4<f32>,
    color: vec4<f32>,
    outline_color: vec4<f32>,
    // x = mode (0=Lit3D, 1=Unlit2D, 2=TmpSdf, 3=AlphaFont, 4=Premul2D, 5=PackedUi,
    //           6=SkyboxProcedural, 7=Skybox6Sided, 8=SkyboxPanoramic)
    // mode 2 (TmpSdf): y = sdf_dilate, z = sdf_outline_width, w = sdf_softness
    // mode 1 (Unlit2D): w > 0.5 disables alpha discard (for Blend Off opaque shaders)
    // mode 4 (Premul2D): y > 0.5 premultiplies straight-alpha texture sample in shader
    // mode 5 (PackedUi): y = shiny_location, z = shiny_width, w = shiny_brightness
    // mode 6 (SkyboxProcedural): y = sun_disk_mode, z = sun_convergence, w = sun_intensity
    // mode 7/8 (Skybox6Sided/Panoramic): y = exposure
    params: vec4<f32>,
    // [x_min, y_min, x_max, y_max] in Unity bottom-left screen pixels
    clip_rect: vec4<f32>,
    // x = screen_width, y = screen_height, z = surface_is_srgb (0 or 1), w = unused
    screen_info: vec4<f32>,
    // Reserved for 3D PBR pipeline (keeps identical 224-byte layout in shared dynamic uniform ring).
    pbr_extra: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: DrawUniforms;

@group(1) @binding(0)
var tex_albedo: texture_2d<f32>;
@group(1) @binding(1)
var samp_albedo: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) vcolor: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

fn srgb_to_linear_channel(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn maybe_linear(rgb: vec3<f32>, is_srgb: f32) -> vec3<f32> {
    if (is_srgb > 0.5) {
        return vec3<f32>(
            srgb_to_linear_channel(max(rgb.r, 0.0)),
            srgb_to_linear_channel(max(rgb.g, 0.0)),
            srgb_to_linear_channel(max(rgb.b, 0.0)),
        );
    }
    return rgb;
}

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
fn vs_main(v: VsIn) -> VsOut {
    var out: VsOut;
    let mode = i32(u.params.x + 0.5);
    let clip = u.mvp * vec4<f32>(v.pos, 1.0);
    if (mode >= 6 && mode <= 8) {
        // Push skybox to the far depth plane (z/w ~= 1.0) so it renders behind all opaque geometry.
        out.clip_pos = vec4<f32>(clip.xy, clip.w * 0.999999, clip.w);
        out.world_normal = v.pos;
        out.uv = v.uv;
    } else {
        out.clip_pos = clip;
        if (mode == 5) {
            // Unpack 4096-packed (u, v) from uv.x and normalized effect coord from uv.y.
            out.uv = unpack_vec2_4096(v.uv.x);
            let packed_extra = unpack_vec2_4096(v.uv.y);
            out.world_normal = vec3<f32>(packed_extra.x, packed_extra.y, 1.0);
        } else {
            out.world_normal = (u.model * vec4<f32>(v.normal, 0.0)).xyz;
            out.uv = v.uv;
        }
    }
    let tint_rgb = maybe_linear(v.vcolor.rgb * u.color.rgb, u.screen_info.z);
    out.color = vec4<f32>(tint_rgb, v.vcolor.a * u.color.a);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // RectMask2D screen-space clip check: convert top-left frag coord to Unity bottom-left.
    // ProjectClipCorner projects using the pass viewProj (including any offscreen Y-flip) into
    // sy = (y_ndc * 0.5 + 0.5) * h, which equals screen_h - in.clip_pos.y for both on-screen
    // and offscreen RenderTexture passes.
    let px = in.clip_pos.x;
    let py = u.screen_info.y - in.clip_pos.y;
    if (px < u.clip_rect.x || px > u.clip_rect.z || py < u.clip_rect.y || py > u.clip_rect.w) {
        discard;
    }

    let sample = textureSample(tex_albedo, samp_albedo, in.uv);
    let mode = i32(u.params.x + 0.5);

    if (mode == 6) {
        // Procedural Skybox: u.color.rgb = _SkyTint (gamma), u.color.a = _Exposure,
        // u.outline_color.rgb = _GroundColor (gamma), u.outline_color.a = _AtmosphereThickness,
        // u.pbr_extra = [sun_dir.xyz, sun_size], u.params.yzw = [sun_disk_mode, sun_conv, sun_intensity].
        let dir = normalize(in.world_normal);
        let sky_tint = maybe_linear(u.color.rgb, u.screen_info.z);
        let ground_col = maybe_linear(u.outline_color.rgb, u.screen_info.z);
        let exposure = max(u.color.a, 0.0);
        let atm = clamp(u.outline_color.a, 0.0, 5.0);
        let up = clamp(dir.y, 0.0, 1.0);
        let horizon_pow = mix(3.6, 1.25, clamp(atm * 0.35, 0.0, 1.0));
        let horizon = pow(1.0 - up, horizon_pow);
        let zenith = sky_tint * mix(0.28, 0.95, clamp(atm * 0.6, 0.0, 1.0));
        let haze = mix(sky_tint * 1.25, vec3<f32>(0.78, 0.84, 0.92) * (0.45 + sky_tint), clamp(atm * 0.45, 0.0, 1.0));
        var sky = mix(zenith, haze, horizon);
        let sky_blend = smoothstep(-0.06, 0.02, dir.y);
        var col = mix(ground_col, sky, sky_blend);
        if (u.params.y > 0.5 && u.params.w > 0.001 && dir.y > -0.05) {
            let sun_len = length(u.pbr_extra.xyz);
            let sun_dir = select(vec3<f32>(0.0, 0.6, -0.8), u.pbr_extra.xyz / sun_len, sun_len > 1e-4);
            let cos_theta = dot(dir, sun_dir);
            let sun_size = clamp(u.pbr_extra.w, 0.004, 0.4);
            let mie = pow(max(cos_theta, 0.0), 12.0) * 0.25 * clamp(atm, 0.2, 2.5);
            let disk_edge = 1.0 - sun_size * sun_size * 0.85;
            let disk_t = clamp((cos_theta - (disk_edge - sun_size * 0.35)) / max(sun_size * 0.35, 1e-4), 0.0, 1.0);
            let disk = pow(disk_t, max(u.params.z, 1.0));
            let sun_col = vec3<f32>(1.0, 0.96, 0.88) * u.params.w;
            col = col + sun_col * (mie + disk * 4.0) * sky_blend;
        }
        return vec4<f32>(col * exposure, 1.0);
    }

    if (mode == 7) {
        // 6-Sided Skybox face: _Tint * 2.0 * _Exposure.
        let out_rgb = sample.rgb * in.color.rgb * (2.0 * max(u.params.y, 0.0));
        return vec4<f32>(out_rgb, 1.0);
    }

    if (mode == 8) {
        // Panoramic / equirectangular Cubemap Skybox.
        let d = normalize(in.world_normal);
        let pu = atan2(d.x, d.z) * 0.15915494 + 0.5;
        let pv = asin(clamp(d.y, -1.0, 1.0)) * 0.31830989 + 0.5;
        let pano = textureSampleLevel(tex_albedo, samp_albedo, vec2<f32>(pu, pv), 0.0);
        let out_rgb = pano.rgb * in.color.rgb * (2.0 * max(u.params.y, 0.0));
        return vec4<f32>(out_rgb, 1.0);
    }

    if (mode == 2) {
        // TextMeshPro SDF text rendering (atlas stored in alpha channel).
        let dist = sample.a;
        let edge = 0.5 - u.params.y * 0.5;
        let fw = max(fwidth(dist), 0.002);
        let soft = max(fw, u.params.w * 0.5);
        let outline_w = max(u.params.z, 0.0) * 0.5;
        let face_alpha = smoothstep(edge - soft, edge + soft, dist);
        if (outline_w > 0.001) {
            let out_edge = edge - outline_w;
            let total_alpha = smoothstep(out_edge - soft, out_edge + soft, dist);
            let out_rgb = maybe_linear(u.outline_color.rgb, u.screen_info.z);
            let rgb = mix(out_rgb, in.color.rgb, face_alpha);
            let a = total_alpha * in.color.a;
            if (a < 0.003) {
                discard;
            }
            return vec4<f32>(rgb, a);
        }
        let a = face_alpha * in.color.a;
        if (a < 0.003) {
            discard;
        }
        return vec4<f32>(in.color.rgb, a);
    }

    if (mode == 3) {
        // Legacy bitmap / Alpha8 font atlas.
        let a = sample.a * in.color.a;
        if (a < 0.003) {
            discard;
        }
        return vec4<f32>(in.color.rgb, a);
    }

    if (mode == 4) {
        // Premultiplied alpha (Spine / PMA sprites / PMA additive / straight-alpha Blend One One).
        var out_col: vec4<f32>;
        if (u.params.y > 0.5) {
            // Straight-alpha texture (e.g. Sprites/Default, UI/Additive): premultiply RGB by combined alpha.
            let c = sample * in.color;
            out_col = vec4<f32>(c.rgb * c.a, c.a);
        } else {
            // Already-premultiplied texture (e.g. Spine PMA): scale RGB by uniform tint/CanvasGroup alpha too.
            let c = sample * in.color;
            out_col = vec4<f32>(c.rgb * u.color.a, c.a);
        }
        let energy = max(out_col.a, max(out_col.r, max(out_col.g, out_col.b)));
        if (energy < 0.002) {
            discard;
        }
        return out_col;
    }

    if (mode == 5) {
        // Packed-UV UI shader (unpacked UV + optional glossy highlight sweep).
        var out_col = sample * in.color;
        if (out_col.a < 0.002) {
            discard;
        }
        let width = max(u.params.z, 0.001);
        let brightness = u.params.w;
        if (brightness > 0.001) {
            let loc = u.params.y;
            let normalized_pos = in.world_normal.x;
            let band = 1.0 - saturate(abs(normalized_pos - loc) / width);
            let shine = smoothstep(0.0, 1.0, band) * brightness * 0.35;
            out_col = vec4<f32>(out_col.rgb + vec3<f32>(shine), out_col.a);
        }
        return out_col;
    }

    if (mode == 1) {
        // Unlit 2D / uGUI / Sprite / Particle / Trail / Line.
        let out_col = sample * in.color;
        if (u.params.w < 0.5 && out_col.a < 0.002) {
            discard;
        }
        return out_col;
    }

    // Mode 0 fallback if invoked through unlit pipeline.
    let n_len = length(in.world_normal);
    let n = select(vec3<f32>(0.0, 1.0, 0.0), in.world_normal / n_len, n_len > 0.0001);
    let light_dir = normalize(vec3<f32>(0.45, 0.80, 0.55));
    let ndotl = max(dot(n, light_dir), 0.0);
    let fill = max(dot(n, vec3<f32>(-0.4, -0.3, -0.6)), 0.0) * 0.20;
    let lit = sample.rgb * in.color.rgb * (0.28 + 0.72 * ndotl + fill);
    return vec4<f32>(lit, sample.a * in.color.a);
}
"#;

const SHADOW_SHADER_WGSL: &str = r#"
struct DrawUniforms {
    mvp: mat4x4<f32>,
    model: mat4x4<f32>,
    color: vec4<f32>,
    outline_color: vec4<f32>,
    params: vec4<f32>,
    clip_rect: vec4<f32>,
    screen_info: vec4<f32>,
    pbr_extra: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: DrawUniforms;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) vcolor: vec4<f32>,
};

@vertex
fn vs_shadow(v: VsIn) -> @builtin(position) vec4<f32> {
    return u.mvp * vec4<f32>(v.pos, 1.0);
}

@fragment
fn fs_shadow(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    // Clamp strictly below 1.0 so fract(1.0 * d) never wraps to 0.0 (nearest depth).
    let d = clamp(pos.z, 0.0, 1.0 - 1.0 / 65536.0);
    let enc = fract(vec3<f32>(1.0, 255.0, 65025.0) * d);
    let packed = enc - vec3<f32>(enc.y, enc.z, 0.0) * (1.0 / 255.0);
    return vec4<f32>(packed, 1.0);
}
"#;

const LIT3D_SHADER_WGSL: &str = r#"
const PI: f32 = 3.14159265359;

struct DrawUniforms {
    mvp: mat4x4<f32>,
    model: mat4x4<f32>,
    color: vec4<f32>,
    // rgb = linear/sRGB emission color, w > 0.5 enables emission
    emission: vec4<f32>,
    // x = mode (0), y = metallic (0..1), z = smoothness (0..1), w = normal_scale
    params: vec4<f32>,
    clip_rect: vec4<f32>,
    // x = screen_width, y = screen_height, z = surface_is_srgb (0 or 1), w = unused
    screen_info: vec4<f32>,
    // x = receive_shadows (0/1), y = has_bump_map (0/1), z = alpha_cutoff, w = blinn_phong_hint (0/1)
    pbr_extra: vec4<f32>,
};

struct LocalLight {
    pos_range: vec4<f32>,
    color_type: vec4<f32>,
    spot_dir_outer: vec4<f32>,
};

struct SceneLighting {
    camera_pos: vec4<f32>,
    ambient_sky: vec4<f32>,
    ambient_equator: vec4<f32>,
    ambient_ground: vec4<f32>,
    dir_light_dir: vec4<f32>,
    dir_light_color: vec4<f32>,
    fog_color: vec4<f32>,
    fog_params: vec4<f32>,
    shadow_vp: mat4x4<f32>,
    shadow_params: vec4<f32>,
    local_lights: array<LocalLight, 4>,
    local_spot_inner: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: DrawUniforms;

@group(1) @binding(0)
var tex_albedo: texture_2d<f32>;
@group(1) @binding(1)
var samp_albedo: sampler;

@group(2) @binding(0)
var<uniform> scene: SceneLighting;
@group(2) @binding(1)
var shadow_map: texture_2d<f32>;
@group(2) @binding(2)
var shadow_sampler: sampler;

@group(3) @binding(0)
var tex_bump: texture_2d<f32>;
@group(3) @binding(1)
var samp_bump: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) vcolor: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

fn srgb_to_linear_ch(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_ch(max(rgb.r, 0.0)),
        srgb_to_linear_ch(max(rgb.g, 0.0)),
        srgb_to_linear_ch(max(rgb.b, 0.0)),
    );
}

fn linear_to_srgb_ch(c: f32) -> f32 {
    let x = max(c, 0.0);
    if (x <= 0.0031308) {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn linear_to_srgb(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linear_to_srgb_ch(rgb.r),
        linear_to_srgb_ch(rgb.g),
        linear_to_srgb_ch(rgb.b),
    );
}

@vertex
fn vs_lit3d(v: VsIn) -> VsOut {
    var out: VsOut;
    let world_p = u.model * vec4<f32>(v.pos, 1.0);
    out.clip_pos = u.mvp * vec4<f32>(v.pos, 1.0);
    out.world_pos = world_p.xyz;
    // Exact 3x3 cofactor matrix so non-uniform and mirrored scales preserve surface normals.
    let c0 = u.model[0].xyz;
    let c1 = u.model[1].xyz;
    let c2 = u.model[2].xyz;
    let n0 = cross(c1, c2);
    let n1 = cross(c2, c0);
    let n2 = cross(c0, c1);
    let det = dot(c0, n0);
    let adj_n = n0 * v.normal.x + n1 * v.normal.y + n2 * v.normal.z;
    let oriented_n = select(adj_n, -adj_n, det < 0.0);
    let adj_len2 = dot(oriented_n, oriented_n);
    if (adj_len2 > 1e-20) {
        // Normalize in vertex stage so small-scale meshes (e.g. 0.01 FBX cm->m) never underflow in fs_lit3d.
        out.world_normal = oriented_n * inverseSqrt(adj_len2);
    } else {
        let lin_n = (u.model * vec4<f32>(v.normal, 0.0)).xyz;
        let lin_len2 = dot(lin_n, lin_n);
        out.world_normal = select(vec3<f32>(0.0, 1.0, 0.0), lin_n * inverseSqrt(lin_len2), lin_len2 > 1e-20);
    }
    out.uv = v.uv;
    // Always work in linear lighting space; tint color arrives in gamma/sRGB from Unity Color.
    let tint_lin = srgb_to_linear(v.vcolor.rgb * u.color.rgb);
    out.color = vec4<f32>(tint_lin, v.vcolor.a * u.color.a);
    return out;
}

fn perturb_normal_with_derivs(
    n: vec3<f32>,
    dp1: vec3<f32>,
    dp2: vec3<f32>,
    duv1: vec2<f32>,
    duv2: vec2<f32>,
    bump_sample: vec4<f32>,
    scale: f32,
) -> vec3<f32> {
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    let max_len = max(dot(t, t), dot(b, b));
    if (max_len < 1e-10) {
        return n;
    }
    let inv_max = inverseSqrt(max_len);
    let t_dir = t * inv_max;
    let b_dir = b * inv_max;
    let ts_xy = (bump_sample.xy * 2.0 - vec2<f32>(1.0)) * scale;
    let ts_z = sqrt(max(1.0 - dot(ts_xy, ts_xy), 0.001));
    return normalize(t_dir * ts_xy.x + b_dir * ts_xy.y + n * ts_z);
}

fn eval_brdf(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
    f0: vec3<f32>,
    blinn_hint: f32,
) -> vec3<f32> {
    let ndotl = max(dot(n, l), 0.0);
    if (ndotl <= 0.0) {
        return vec3<f32>(0.0);
    }
    let h_vec = v + l;
    let h_len = length(h_vec);
    let h = select(n, h_vec / h_len, h_len > 0.0001);
    let ndotv = max(dot(n, v), 0.001);
    let ndoth = max(dot(n, h), 0.0);
    let vdoth = max(dot(v, h), 0.0);

    if (blinn_hint > 0.5) {
        let shininess = mix(4.0, 128.0, 1.0 - roughness);
        let spec_s = pow(ndoth, shininess) * (1.0 - roughness) * 0.5;
        return (albedo * (1.0 / PI) + vec3<f32>(spec_s)) * ndotl * PI;
    }

    // Cook-Torrance GGX PBR BRDF.
    let a = roughness * roughness;
    let a2 = a * a;
    let denom_d = ndoth * ndoth * (a2 - 1.0) + 1.0;
    let d_ggx = a2 / max(PI * denom_d * denom_d, 1e-6);

    let k = (roughness + 1.0);
    let k_dir = (k * k) * 0.125;
    let gv = ndotv / (ndotv * (1.0 - k_dir) + k_dir);
    let gl = ndotl / (ndotl * (1.0 - k_dir) + k_dir);
    let g_smith = gv * gl;

    let f_schlick = f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - vdoth, 0.0, 1.0), 5.0);
    let spec = (d_ggx * g_smith * f_schlick) / max(4.0 * ndotv * ndotl, 0.001);
    let kd = (vec3<f32>(1.0) - f_schlick) * (1.0 - metallic);
    let diff = kd * albedo * (1.0 / PI);
    return (diff + spec) * ndotl * PI;
}

fn unpack_shadow_depth(rgba: vec4<f32>) -> f32 {
    return dot(rgba.rgb, vec3<f32>(1.0, 1.0 / 255.0, 1.0 / 65025.0));
}

fn sample_directional_shadow(world_pos: vec3<f32>, world_normal: vec3<f32>, ndotl: f32) -> f32 {
    if (scene.shadow_params.w < 0.5 || u.pbr_extra.x < 0.5 || scene.dir_light_color.w <= 0.001) {
        return 1.0;
    }
    let normal_offset = world_normal * scene.shadow_params.y * (1.0 - ndotl * 0.5);
    let sc = scene.shadow_vp * vec4<f32>(world_pos + normal_offset, 1.0);
    if (abs(sc.w) < 1e-6) {
        return 1.0;
    }
    let ndc = sc.xyz / sc.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let depth = ndc.z;
    if (uv.x <= 0.002 || uv.x >= 0.998 || uv.y <= 0.002 || uv.y >= 0.998 || depth <= 0.0 || depth >= 1.0) {
        return 1.0;
    }
    let bias = max(scene.shadow_params.x * (1.0 - ndotl), scene.shadow_params.x * 0.25);
    let ref_z = clamp(depth - bias, 0.0, 1.0);
    let texel = scene.shadow_params.z;
    var vis = 0.0;
    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            let off = vec2<f32>(f32(dx), f32(dy)) * texel;
            let stored_z = unpack_shadow_depth(textureSampleLevel(shadow_map, shadow_sampler, uv + off, 0.0));
            vis = vis + select(0.0, 1.0, ref_z <= stored_z);
        }
    }
    let pcf = vis * (1.0 / 9.0);
    return mix(1.0, pcf, clamp(scene.dir_light_color.w, 0.0, 1.0));
}

fn eval_ambient(n: vec3<f32>) -> vec3<f32> {
    let mode = i32(scene.ambient_sky.w + 0.5);
    if (mode == 0) {
        return scene.ambient_sky.rgb;
    }
    if (mode == 1) {
        // Trilight: sky (+Y), equator (0), ground (-Y).
        let up = clamp(n.y, 0.0, 1.0);
        let dn = clamp(-n.y, 0.0, 1.0);
        let eq = max(1.0 - up - dn, 0.0);
        return scene.ambient_sky.rgb * up + scene.ambient_equator.rgb * eq + scene.ambient_ground.rgb * dn;
    }
    // Skybox / Hemisphere gradient.
    return mix(scene.ambient_ground.rgb, scene.ambient_sky.rgb, n.y * 0.5 + 0.5);
}

@fragment
fn fs_lit3d(in: VsOut) -> @location(0) vec4<f32> {
    // Sample textures and screen-space derivatives in uniform control flow before any alpha discard.
    let sample_raw = textureSample(tex_albedo, samp_albedo, in.uv);
    let bump_sample = textureSample(tex_bump, samp_bump, in.uv);
    let dp1 = dpdx(in.world_pos);
    let dp2 = dpdy(in.world_pos);
    let duv1 = dpdx(in.uv);
    let duv2 = dpdy(in.uv);

    // If the swapchain is non-sRGB, albedo textures were uploaded as Unorm; linearize them here.
    let tex_rgb = select(srgb_to_linear(sample_raw.rgb), sample_raw.rgb, u.screen_info.z > 0.5);
    let albedo = tex_rgb * in.color.rgb;
    let alpha = sample_raw.a * in.color.a;
    if (u.pbr_extra.z > 0.0 && alpha < u.pbr_extra.z) {
        discard;
    }

    let n_len = length(in.world_normal);
    var n = select(vec3<f32>(0.0, 1.0, 0.0), in.world_normal / n_len, n_len > 0.0001);
    let geom_n = n;
    if (u.pbr_extra.y > 0.5 && abs(u.params.w) > 0.0001) {
        n = perturb_normal_with_derivs(n, dp1, dp2, duv1, duv2, bump_sample, u.params.w);
    }

    let to_cam = scene.camera_pos.xyz - in.world_pos;
    let cam_dist = length(to_cam);
    let v = select(vec3<f32>(0.0, 0.0, 1.0), to_cam / cam_dist, cam_dist > 0.0001);

    let metallic = clamp(u.params.y, 0.0, 1.0);
    let smoothness = clamp(u.params.z, 0.0, 1.0);
    let roughness = clamp(1.0 - smoothness, 0.045, 1.0);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let blinn_hint = u.pbr_extra.w;

    // 1. Ambient diffuse + subtle hemisphere indirect specular for metallic/smooth surfaces.
    let amb_diff = eval_ambient(n) * albedo * (1.0 - metallic * 0.85);
    let refl = reflect(-v, n);
    let ndotv = max(dot(n, v), 0.0);
    let f_env = f0 + (max(vec3<f32>(smoothness), f0) - f0) * pow(clamp(1.0 - ndotv, 0.0, 1.0), 5.0);
    let env_color = mix(scene.ambient_ground.rgb, scene.ambient_sky.rgb * 1.45 + vec3<f32>(0.08), refl.y * 0.5 + 0.5);
    let amb_spec = f_env * env_color * (0.25 + 0.75 * smoothness);
    var lo = amb_diff + amb_spec;

    // 2. Primary directional light + PCF shadows.
    if (scene.dir_light_dir.w > 0.5) {
        let l_dir = normalize(scene.dir_light_dir.xyz);
        let ndotl_geom = max(dot(geom_n, l_dir), 0.0);
        let shadow = sample_directional_shadow(in.world_pos, geom_n, ndotl_geom);
        let brdf = eval_brdf(n, v, l_dir, albedo, metallic, roughness, f0, blinn_hint);
        lo = lo + brdf * scene.dir_light_color.rgb * shadow;
    }

    // 3. Up to 4 point/spot local lights.
    let local_count = min(i32(scene.fog_params.w + 0.5), 4);
    for (var i: i32 = 0; i < 4; i = i + 1) {
        if (i >= local_count) {
            break;
        }
        let ll = scene.local_lights[i];
        let range = ll.pos_range.w;
        if (range <= 0.001) {
            continue;
        }
        let to_l = ll.pos_range.xyz - in.world_pos;
        let dist = length(to_l);
        if (dist >= range) {
            continue;
        }
        let l = select(vec3<f32>(0.0, 1.0, 0.0), to_l / dist, dist > 0.0001);
        let ratio = dist / range;
        let r2 = ratio * ratio;
        let win = max(1.0 - r2 * r2, 0.0);
        var att = (win * win) / (dist * dist + 1.0);
        if (ll.color_type.w > 0.5) {
            // Spot light cone attenuation.
            let cos_theta = dot(-l, normalize(ll.spot_dir_outer.xyz));
            let cos_outer = ll.spot_dir_outer.w;
            let cos_inner = max(scene.local_spot_inner[i], cos_outer + 0.001);
            att = att * smoothstep(cos_outer, cos_inner, cos_theta);
        }
        if (att > 0.0001) {
            let brdf = eval_brdf(n, v, l, albedo, metallic, roughness, f0, blinn_hint);
            lo = lo + brdf * ll.color_type.rgb * att;
        }
    }

    // 4. Emission.
    if (u.emission.w > 0.5) {
        lo = lo + u.emission.rgb;
    }

    // 4.5. Preserve exact SDR [0, 1] linear colors (matching Unity without a Tonemapping
    // volume) while scaling HDR highlights > 1.0 hue-accurately before fog so distant fog
    // blends seamlessly into the un-tonemapped skybox.
    let clamped_lo = max(lo, vec3<f32>(0.0));
    let peak = max(clamped_lo.r, max(clamped_lo.g, clamped_lo.b));
    lo = select(clamped_lo, clamped_lo / peak, peak > 1.0);

    // 5. Distance fog (Unity RenderSettings.fog).
    let fog_mode = i32(scene.fog_color.w + 0.5);
    if (fog_mode > 0) {
        var fog_factor = 1.0;
        if (fog_mode == 1) {
            let denom = max(scene.fog_params.y - scene.fog_params.x, 0.001);
            fog_factor = clamp((scene.fog_params.y - cam_dist) / denom, 0.0, 1.0);
        } else if (fog_mode == 2) {
            fog_factor = clamp(exp(-scene.fog_params.z * cam_dist), 0.0, 1.0);
        } else {
            let fd = scene.fog_params.z * cam_dist;
            fog_factor = clamp(exp(-(fd * fd)), 0.0, 1.0);
        }
        lo = mix(scene.fog_color.rgb, lo, fog_factor);
    }

    let tm = clamp(lo, vec3<f32>(0.0), vec3<f32>(1.0));
    let out_rgb = select(linear_to_srgb(tm), tm, u.screen_info.z > 0.5);
    return vec4<f32>(out_rgb, alpha);
}
"#;

/// Runs a `wgpu` future to completion on the current thread without pulling in an async runtime.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::pin::pin;
    use std::task::{Context as TaskContext, Poll, Wake, Waker};
    use std::thread::{self, Thread};

    struct ThreadWaker(Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = TaskContext::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::park(),
        }
    }
}

struct GpuMesh {
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_count: u32,
}

struct GpuTexture {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

struct GpuRenderTarget {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    filter_mode: i32,
    wrap_u: i32,
    wrap_v: i32,
    cleared_once: bool,
    _color_texture: wgpu::Texture,
    color_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    _depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
}

pub struct AndroidRenderer {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    surface: Option<wgpu::Surface<'static>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    clear_color: wgpu::Color,
    backend: wgpu::Backend,
    gpu_identity: AndroidGpuIdentity,
    supports_etc2: bool,
    supports_astc: bool,
    depth_view: wgpu::TextureView,
    shader: wgpu::ShaderModule,
    lit3d_shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    lit3d_pipeline_layout: wgpu::PipelineLayout,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_map_size: u32,
    _shadow_color_texture: wgpu::Texture,
    shadow_color_view: wgpu::TextureView,
    _shadow_depth_texture: wgpu::Texture,
    shadow_depth_view: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,
    lighting_layout: wgpu::BindGroupLayout,
    lighting_buf: wgpu::Buffer,
    lighting_bind_group: wgpu::BindGroup,
    lighting_capacity: usize,
    lighting_staging: Vec<u8>,
    pipelines: HashMap<u64, wgpu::RenderPipeline>,
    uniform_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    uniform_capacity: usize,
    uniform_staging: Vec<u8>,
    dynamic_vb: wgpu::Buffer,
    dynamic_vb_capacity_bytes: usize,
    dynamic_ib: wgpu::Buffer,
    dynamic_ib_capacity_bytes: usize,
    default_white_tex: GpuTexture,
    default_flat_normal_tex: GpuTexture,
    sampler_linear_clamp: wgpu::Sampler,
    sampler_linear_repeat: wgpu::Sampler,
    sampler_point_clamp: wgpu::Sampler,
    sampler_point_repeat: wgpu::Sampler,
    gpu_meshes: HashMap<u64, GpuMesh>,
    gpu_textures: HashMap<u64, GpuTexture>,
    gpu_render_targets: HashMap<u64, GpuRenderTarget>,
    // Per-frame reused scratch vectors (zero per-frame heap churn).
    frame_mesh_uploads: Vec<MeshUpload>,
    frame_tex_uploads: Vec<TextureUpload>,
    frame_rt_ensures: Vec<RenderTargetSpec>,
    frame_tex_releases: Vec<u64>,
    frame_passes: Vec<RenderPassCmd>,
    frame_dyn_verts: Vec<f32>,
    frame_dyn_indices: Vec<u32>,
}

impl AndroidRenderer {
    pub fn new(window: Arc<Window>, manifest: &AndroidPackManifest) -> Result<Self> {
        let ordered = preferred_backend_order(&manifest.graphics_apis);
        let mut last_err = None;
        // Prefer hardware-accelerated adapters (e.g. Vulkan on real phones, hardware GLES3 on
        // emulators whose Vulkan ICD is CPU SwiftShader) before falling back to CPU software adapters.
        for allow_cpu in [false, true] {
            for &backend in &ordered {
                match Self::try_init_backend(window.clone(), manifest, backend, allow_cpu) {
                    Ok(renderer) => return Ok(renderer),
                    Err(err) => {
                        let msg = format!("{err:#}");
                        if !allow_cpu && msg.contains("skipping CPU software adapter") {
                            crate::android_log_info(&format!(
                                "Unbound: Android backend {backend:?}: {msg}"
                            ));
                        } else {
                            crate::android_log_warn(&format!(
                                "Unbound: Android backend {backend:?} unavailable: {msg}"
                            ));
                        }
                        last_err = Some(err);
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no Android GPU backend succeeded")))
    }

    fn try_init_backend(
        window: Arc<Window>,
        manifest: &AndroidPackManifest,
        backend_flag: wgpu::Backends,
        allow_cpu: bool,
    ) -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: backend_flag,
            flags: wgpu::InstanceFlags::empty(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
            backend_options: wgpu::BackendOptions::default(),
        });

        let surface = instance
            .create_surface(window.clone())
            .context("creating Android wgpu surface")?;

        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .context("requesting Android GPU adapter")?;

        let caps = surface.get_capabilities(&adapter);
        if caps.formats.is_empty() || caps.alpha_modes.is_empty() {
            anyhow::bail!("surface reported no supported formats/alpha modes");
        }

        let info = adapter.get_info();
        if !allow_cpu && info.device_type == wgpu::DeviceType::Cpu {
            anyhow::bail!(
                "skipping CPU software adapter '{}' while checking for hardware GPU",
                info.name
            );
        }
        crate::android_log_info(&format!(
            "Unbound: GPU adapter '{}' ({:?}, {:?}, driver='{}')",
            info.name, info.backend, info.device_type, info.driver
        ));

        let device_type = match info.backend {
            wgpu::Backend::Vulkan => "Vulkan",
            _ => "OpenGLES3",
        };
        let vendor = if !info.driver.is_empty() {
            info.driver.clone()
        } else {
            vendor_name_from_id(info.vendor).to_string()
        };
        let version = match info.backend {
            wgpu::Backend::Vulkan => {
                if info.driver_info.is_empty() {
                    "Vulkan 1.1".to_string()
                } else {
                    format!("Vulkan ({})", info.driver_info)
                }
            }
            _ => {
                if info.driver_info.is_empty() {
                    "OpenGL ES 3.0".to_string()
                } else {
                    format!("OpenGL ES 3.0 ({})", info.driver_info)
                }
            }
        };
        let gpu_identity = AndroidGpuIdentity {
            device_type,
            name: info.name.clone(),
            vendor,
            version,
            vendor_id: info.vendor as i32,
            device_id: info.device as i32,
        };

        let desired_compression =
            wgpu::Features::TEXTURE_COMPRESSION_ETC2 | wgpu::Features::TEXTURE_COMPRESSION_ASTC;
        let enabled_features = adapter.features() & desired_compression;
        let supports_etc2 = enabled_features.contains(wgpu::Features::TEXTURE_COMPRESSION_ETC2);
        let supports_astc = enabled_features.contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC);
        crate::android_log_info(&format!(
            "Unbound: GPU compressed textures: etc2={supports_etc2}, astc={supports_astc}"
        ));

        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("unbound-android-device"),
            required_features: enabled_features,
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
        }))
        .context("creating Android wgpu device")?;

        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or_else(|| caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);

        let depth_view = create_depth_view(&device, width, height);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("unbound-android-unified-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_WGSL.into()),
        });
        let lit3d_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("unbound-android-lit3d-shader"),
            source: wgpu::ShaderSource::Wgsl(LIT3D_SHADER_WGSL.into()),
        });
        let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("unbound-android-shadow-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADOW_SHADER_WGSL.into()),
        });

        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("unbound-android-uniform-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(UNIFORM_BYTES),
                },
                count: None,
            }],
        });

        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("unbound-android-texture-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let lighting_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("unbound-android-lighting-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(LIGHTING_BYTES),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("unbound-android-pipeline-layout"),
            bind_group_layouts: &[Some(&uniform_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let lit3d_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("unbound-android-lit3d-pipeline-layout"),
                bind_group_layouts: &[
                    Some(&uniform_layout),
                    Some(&texture_layout),
                    Some(&lighting_layout),
                    Some(&texture_layout),
                ],
                immediate_size: 0,
            });
        let shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("unbound-android-shadow-pipeline-layout"),
                bind_group_layouts: &[Some(&uniform_layout)],
                immediate_size: 0,
            });
        let shadow_pipeline =
            create_shadow_pipeline(&device, &shadow_pipeline_layout, &shadow_shader);

        let desired_shadow_size = if info.device_type == wgpu::DeviceType::Cpu {
            1024u32
        } else {
            2048u32
        };
        let shadow_map_size = desired_shadow_size
            .min(adapter.limits().max_texture_dimension_2d)
            .max(512);
        let shadow_extent = wgpu::Extent3d {
            width: shadow_map_size,
            height: shadow_map_size,
            depth_or_array_layers: 1,
        };
        let shadow_color_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound-android-shadow-color"),
            size: shadow_extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_color_view =
            shadow_color_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound-android-shadow-depth"),
            size: shadow_extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let shadow_depth_view =
            shadow_depth_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_sampler = create_sampler(
            &device,
            wgpu::FilterMode::Nearest,
            wgpu::AddressMode::ClampToEdge,
            wgpu::AddressMode::ClampToEdge,
        );

        let initial_lighting_cap = 8usize;
        let (lighting_buf, lighting_bind_group) = create_lighting_ring(
            &device,
            &lighting_layout,
            &shadow_color_view,
            &shadow_sampler,
            initial_lighting_cap,
        );

        let pipelines = HashMap::with_capacity(16);

        let sampler_linear_clamp = create_sampler(
            &device,
            wgpu::FilterMode::Linear,
            wgpu::AddressMode::ClampToEdge,
            wgpu::AddressMode::ClampToEdge,
        );
        let sampler_linear_repeat = create_sampler(
            &device,
            wgpu::FilterMode::Linear,
            wgpu::AddressMode::Repeat,
            wgpu::AddressMode::Repeat,
        );
        let sampler_point_clamp = create_sampler(
            &device,
            wgpu::FilterMode::Nearest,
            wgpu::AddressMode::ClampToEdge,
            wgpu::AddressMode::ClampToEdge,
        );
        let sampler_point_repeat = create_sampler(
            &device,
            wgpu::FilterMode::Nearest,
            wgpu::AddressMode::Repeat,
            wgpu::AddressMode::Repeat,
        );

        let default_white_tex = create_gpu_texture(
            &device,
            &queue,
            &texture_layout,
            &sampler_linear_clamp,
            1,
            1,
            wgpu::TextureFormat::Rgba8Unorm,
            &[255, 255, 255, 255],
        );
        let default_flat_normal_tex = create_gpu_texture(
            &device,
            &queue,
            &texture_layout,
            &sampler_linear_clamp,
            1,
            1,
            wgpu::TextureFormat::Rgba8Unorm,
            &[128, 128, 255, 255],
        );

        let initial_cap = 128usize;
        let (uniform_buf, uniform_bind_group) =
            create_uniform_ring(&device, &uniform_layout, initial_cap);

        let dynamic_vb_capacity_bytes = 64 * 1024;
        let dynamic_vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("unbound-android-dyn-vb"),
            size: dynamic_vb_capacity_bytes as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let dynamic_ib_capacity_bytes = 32 * 1024;
        let dynamic_ib = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("unbound-android-dyn-ib"),
            size: dynamic_ib_capacity_bytes as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let renderer_id = match info.backend {
            wgpu::Backend::Vulkan => RENDERER_VULKAN,
            _ => RENDERER_OPENGLES30,
        };
        plugins::init_graphics_interface(renderer_id);

        if info.backend == wgpu::Backend::Vulkan {
            expose_vulkan_handles(&device, &queue);
        }

        let [r, g, b, a] = manifest.clear_color;
        Ok(Self {
            instance,
            adapter,
            surface: Some(surface),
            device,
            queue,
            config,
            clear_color: wgpu::Color {
                r: f64::from(r),
                g: f64::from(g),
                b: f64::from(b),
                a: f64::from(a),
            },
            backend: info.backend,
            gpu_identity,
            supports_etc2,
            supports_astc,
            depth_view,
            shader,
            lit3d_shader,
            pipeline_layout,
            lit3d_pipeline_layout,
            shadow_pipeline,
            shadow_map_size,
            _shadow_color_texture: shadow_color_texture,
            shadow_color_view,
            _shadow_depth_texture: shadow_depth_texture,
            shadow_depth_view,
            shadow_sampler,
            lighting_layout,
            lighting_buf,
            lighting_bind_group,
            lighting_capacity: initial_lighting_cap,
            lighting_staging: vec![0u8; initial_lighting_cap * LIGHTING_STRIDE],
            pipelines,
            uniform_layout,
            texture_layout,
            uniform_buf,
            uniform_bind_group,
            uniform_capacity: initial_cap,
            uniform_staging: vec![0u8; initial_cap * UNIFORM_STRIDE],
            dynamic_vb,
            dynamic_vb_capacity_bytes,
            dynamic_ib,
            dynamic_ib_capacity_bytes,
            default_white_tex,
            default_flat_normal_tex,
            sampler_linear_clamp,
            sampler_linear_repeat,
            sampler_point_clamp,
            sampler_point_repeat,
            gpu_meshes: HashMap::new(),
            gpu_textures: HashMap::new(),
            gpu_render_targets: HashMap::new(),
            frame_mesh_uploads: Vec::new(),
            frame_tex_uploads: Vec::new(),
            frame_rt_ensures: Vec::new(),
            frame_tex_releases: Vec::new(),
            frame_passes: Vec::new(),
            frame_dyn_verts: Vec::new(),
            frame_dyn_indices: Vec::new(),
        })
    }

    pub fn suspend_surface(&mut self) {
        if self.surface.is_some() {
            plugins::notify_before_reset();
            self.surface = None;
        }
    }

    pub fn recreate_surface(&mut self, window: Arc<Window>) -> Result<()> {
        let surface = self
            .instance
            .create_surface(window.clone())
            .context("recreating Android wgpu surface after resume")?;
        let size = window.inner_size();
        self.config.width = size.width.max(1);
        self.config.height = size.height.max(1);
        let prev_fmt = self.config.format;
        let caps = surface.get_capabilities(&self.adapter);
        if !caps.formats.is_empty() && !caps.formats.contains(&self.config.format) {
            self.config.format = caps
                .formats
                .iter()
                .copied()
                .find(|f| f.is_srgb())
                .unwrap_or(caps.formats[0]);
        }
        if self.config.format != prev_fmt {
            self.pipelines.clear();
            self.gpu_render_targets.clear();
        }
        if !caps.alpha_modes.is_empty() && !caps.alpha_modes.contains(&self.config.alpha_mode) {
            self.config.alpha_mode = caps.alpha_modes[0];
        }
        surface.configure(&self.device, &self.config);
        self.depth_view = create_depth_view(&self.device, self.config.width, self.config.height);
        self.surface = Some(surface);
        plugins::notify_after_reset();
        Ok(())
    }

    pub fn backend(&self) -> wgpu::Backend {
        self.backend
    }

    pub fn gpu_identity(&self) -> &AndroidGpuIdentity {
        &self.gpu_identity
    }

    pub fn surface_size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        if let Some(surface) = &self.surface {
            surface.configure(&self.device, &self.config);
        }
        self.depth_view = create_depth_view(&self.device, width, height);
    }

    pub fn render_frame(&mut self) -> Result<()> {
        let Some(surface) = &self.surface else {
            return Ok(());
        };
        let output = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Timeout => {
                return Ok(());
            }
            other => anyhow::bail!("failed to acquire Android surface texture: {other:?}"),
        };

        self.frame_mesh_uploads.clear();
        self.frame_tex_uploads.clear();
        self.frame_rt_ensures.clear();
        self.frame_tex_releases.clear();
        self.frame_passes.clear();
        self.frame_dyn_verts.clear();
        self.frame_dyn_indices.clear();
        let mut has_frame = false;

        if let Ok(mut state) = scene_state().lock() {
            has_frame = state.has_frame;
            self.frame_mesh_uploads
                .append(&mut state.pending_mesh_uploads);
            self.frame_tex_uploads
                .append(&mut state.pending_texture_uploads);
            self.frame_rt_ensures
                .append(&mut state.pending_render_targets);
            self.frame_tex_releases
                .append(&mut state.pending_texture_releases);
            std::mem::swap(&mut self.frame_passes, &mut state.passes);
            std::mem::swap(&mut self.frame_dyn_verts, &mut state.dynamic_vertices);
            std::mem::swap(&mut self.frame_dyn_indices, &mut state.dynamic_indices);
            state.passes.clear();
            state.dynamic_vertices.clear();
            state.dynamic_indices.clear();
        }

        // Release deleted textures and offscreen render targets.
        for handle in self.frame_tex_releases.drain(..) {
            self.gpu_textures.remove(&handle);
            self.gpu_render_targets.remove(&handle);
        }

        // Ensure offscreen GPU RenderTargets (allocated/resized only on descriptor change).
        let max_tex_dim = self.device.limits().max_texture_dimension_2d.max(64);
        for spec in self.frame_rt_ensures.drain(..) {
            let w = spec.width.clamp(1, max_tex_dim);
            let h = spec.height.clamp(1, max_tex_dim);
            let needs_alloc = match self.gpu_render_targets.get(&spec.handle) {
                Some(rt) => {
                    rt.width != w
                        || rt.height != h
                        || rt.format != self.config.format
                        || rt.filter_mode != spec.filter_mode
                        || rt.wrap_u != spec.wrap_u
                        || rt.wrap_v != spec.wrap_v
                }
                None => true,
            };
            if needs_alloc {
                let is_point = spec.filter_mode == 0;
                let is_repeat = spec.wrap_u == 0 || spec.wrap_v == 0;
                let sampler = match (is_point, is_repeat) {
                    (true, true) => &self.sampler_point_repeat,
                    (true, false) => &self.sampler_point_clamp,
                    (false, true) => &self.sampler_linear_repeat,
                    (false, false) => &self.sampler_linear_clamp,
                };
                let rt = create_gpu_render_target(
                    &self.device,
                    &self.texture_layout,
                    sampler,
                    w,
                    h,
                    self.config.format,
                    spec.filter_mode,
                    spec.wrap_u,
                    spec.wrap_v,
                );
                self.gpu_textures.remove(&spec.handle);
                self.gpu_render_targets.insert(spec.handle, rt);
            }
        }
        // Also ensure any offscreen target referenced directly by a pass exists.
        for pass in &self.frame_passes {
            if pass.target_texture_id == 0 {
                continue;
            }
            let w = pass.target_width.clamp(1, max_tex_dim);
            let h = pass.target_height.clamp(1, max_tex_dim);
            let needs_alloc = match self.gpu_render_targets.get(&pass.target_texture_id) {
                Some(rt) => rt.width != w || rt.height != h || rt.format != self.config.format,
                None => true,
            };
            if needs_alloc {
                let (filter_mode, wrap_u, wrap_v) = self
                    .gpu_render_targets
                    .get(&pass.target_texture_id)
                    .map(|rt| (rt.filter_mode, rt.wrap_u, rt.wrap_v))
                    .unwrap_or((1, 1, 1));
                let is_point = filter_mode == 0;
                let is_repeat = wrap_u == 0 || wrap_v == 0;
                let sampler = match (is_point, is_repeat) {
                    (true, true) => &self.sampler_point_repeat,
                    (true, false) => &self.sampler_point_clamp,
                    (false, true) => &self.sampler_linear_repeat,
                    (false, false) => &self.sampler_linear_clamp,
                };
                let rt = create_gpu_render_target(
                    &self.device,
                    &self.texture_layout,
                    sampler,
                    w,
                    h,
                    self.config.format,
                    filter_mode,
                    wrap_u,
                    wrap_v,
                );
                self.gpu_textures.remove(&pass.target_texture_id);
                self.gpu_render_targets.insert(pass.target_texture_id, rt);
            }
        }

        // Upload pending textures (native GPU ETC2/ASTC when supported, RGBA8 fallback otherwise).
        let surface_is_srgb = self.config.format.is_srgb();
        for upload in self.frame_tex_uploads.drain(..) {
            if upload.width == 0 || upload.height == 0 {
                continue;
            }
            let use_srgb = upload.srgb && surface_is_srgb;
            let is_point = upload.filter_mode == 0;
            let is_repeat = upload.wrap_u == 0 || upload.wrap_v == 0;
            let sampler = match (is_point, is_repeat) {
                (true, true) => &self.sampler_point_repeat,
                (true, false) => &self.sampler_point_clamp,
                (false, true) => &self.sampler_linear_repeat,
                (false, false) => &self.sampler_linear_clamp,
            };
            let tex = match upload.data {
                TextureUploadData::Rgba8(ref rgba) => {
                    let expected = (upload.width as usize)
                        .saturating_mul(upload.height as usize)
                        .saturating_mul(4);
                    if rgba.len() < expected {
                        continue;
                    }
                    let format = if use_srgb {
                        wgpu::TextureFormat::Rgba8UnormSrgb
                    } else {
                        wgpu::TextureFormat::Rgba8Unorm
                    };
                    create_gpu_texture(
                        &self.device,
                        &self.queue,
                        &self.texture_layout,
                        sampler,
                        upload.width,
                        upload.height,
                        format,
                        &rgba[..expected],
                    )
                }
                TextureUploadData::Compressed { format, ref blocks } => {
                    use unbound_bundle::utex::UtexFormat;
                    let aligned = upload.width % 4 == 0 && upload.height % 4 == 0;
                    let gpu_supported = aligned
                        && match format {
                            UtexFormat::Etc2Rgb8 | UtexFormat::Etc2Rgba8 => self.supports_etc2,
                            UtexFormat::Astc4x4 => self.supports_astc,
                        };
                    if gpu_supported
                        && blocks.len() == format.expected_byte_len(upload.width, upload.height)
                    {
                        let wgpu_fmt = match (format, use_srgb) {
                            (UtexFormat::Etc2Rgb8, true) => wgpu::TextureFormat::Etc2Rgb8UnormSrgb,
                            (UtexFormat::Etc2Rgb8, false) => wgpu::TextureFormat::Etc2Rgb8Unorm,
                            (UtexFormat::Etc2Rgba8, true) => {
                                wgpu::TextureFormat::Etc2Rgba8UnormSrgb
                            }
                            (UtexFormat::Etc2Rgba8, false) => wgpu::TextureFormat::Etc2Rgba8Unorm,
                            (UtexFormat::Astc4x4, true) => wgpu::TextureFormat::Astc {
                                block: wgpu::AstcBlock::B4x4,
                                channel: wgpu::AstcChannel::UnormSrgb,
                            },
                            (UtexFormat::Astc4x4, false) => wgpu::TextureFormat::Astc {
                                block: wgpu::AstcBlock::B4x4,
                                channel: wgpu::AstcChannel::Unorm,
                            },
                        };
                        create_gpu_texture_compressed(
                            &self.device,
                            &self.queue,
                            &self.texture_layout,
                            sampler,
                            upload.width,
                            upload.height,
                            wgpu_fmt,
                            format.bytes_per_block(),
                            blocks,
                        )
                    } else if let Ok(rgba) = unbound_bundle::utex::decode_to_rgba8(
                        format,
                        upload.width,
                        upload.height,
                        blocks,
                    ) {
                        let fallback_fmt = if use_srgb {
                            wgpu::TextureFormat::Rgba8UnormSrgb
                        } else {
                            wgpu::TextureFormat::Rgba8Unorm
                        };
                        create_gpu_texture(
                            &self.device,
                            &self.queue,
                            &self.texture_layout,
                            sampler,
                            upload.width,
                            upload.height,
                            fallback_fmt,
                            &rgba,
                        )
                    } else {
                        continue;
                    }
                }
            };
            self.gpu_textures.insert(upload.handle, tex);
        }

        // Upload cached 3D meshes.
        for upload in self.frame_mesh_uploads.drain(..) {
            let v_bytes = floats_as_bytes(&upload.vertices);
            let i_bytes = u32s_as_bytes(&upload.indices);
            let vertex_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("unbound-android-mesh-vb"),
                size: v_bytes.len().max(VERTEX_STRIDE_BYTES as usize) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&vertex_buf, 0, v_bytes);
            let index_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("unbound-android-mesh-ib"),
                size: i_bytes.len().max(4) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&index_buf, 0, i_bytes);
            self.gpu_meshes.insert(
                upload.mesh_id,
                GpuMesh {
                    vertex_buf,
                    index_buf,
                    index_count: upload.indices.len() as u32,
                },
            );
        }

        // Upload per-frame dynamic UI/2D/TMP/Sprite geometry in one contiguous write.
        if !self.frame_dyn_verts.is_empty() && !self.frame_dyn_indices.is_empty() {
            let v_bytes = floats_as_bytes(&self.frame_dyn_verts);
            if v_bytes.len() > self.dynamic_vb_capacity_bytes {
                let new_cap = v_bytes.len().next_power_of_two();
                self.dynamic_vb = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("unbound-android-dyn-vb"),
                    size: new_cap as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.dynamic_vb_capacity_bytes = new_cap;
            }
            self.queue.write_buffer(&self.dynamic_vb, 0, v_bytes);

            let i_bytes = u32s_as_bytes(&self.frame_dyn_indices);
            if i_bytes.len() > self.dynamic_ib_capacity_bytes {
                let new_cap = i_bytes.len().next_power_of_two();
                self.dynamic_ib = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("unbound-android-dyn-ib"),
                    size: new_cap as u64,
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.dynamic_ib_capacity_bytes = new_cap;
            }
            self.queue.write_buffer(&self.dynamic_ib, 0, i_bytes);
        }

        // Count total main draws + shadow draws across all passes and pack uniform rings in one write.
        let total_main_draws: usize = self.frame_passes.iter().map(|p| p.draws.len()).sum();
        let total_shadow_draws: usize = self
            .frame_passes
            .iter()
            .filter(|p| !p.is_overlay && p.lighting.shadow_params[3] > 0.5)
            .map(|p| {
                p.draws
                    .iter()
                    .filter(|d| draw_state::casts_shadows(d.state_flags))
                    .count()
            })
            .sum();
        let total_uniform_slots = total_main_draws + total_shadow_draws;
        if total_uniform_slots > self.uniform_capacity {
            let new_cap = total_uniform_slots.next_power_of_two();
            let (buf, bg) = create_uniform_ring(&self.device, &self.uniform_layout, new_cap);
            self.uniform_buf = buf;
            self.uniform_bind_group = bg;
            self.uniform_capacity = new_cap;
            self.uniform_staging.resize(new_cap * UNIFORM_STRIDE, 0);
        }

        let pass_count = self.frame_passes.len();
        if pass_count > self.lighting_capacity {
            let new_cap = pass_count.next_power_of_two();
            let (buf, bg) = create_lighting_ring(
                &self.device,
                &self.lighting_layout,
                &self.shadow_color_view,
                &self.shadow_sampler,
                new_cap,
            );
            self.lighting_buf = buf;
            self.lighting_bind_group = bg;
            self.lighting_capacity = new_cap;
            self.lighting_staging.resize(new_cap * LIGHTING_STRIDE, 0);
        }
        if pass_count > 0 {
            let inv_shadow = 1.0 / (self.shadow_map_size as f32);
            for (idx, pass) in self.frame_passes.iter().enumerate() {
                let mut lighting = pass.lighting;
                lighting.shadow_params[2] = inv_shadow;
                let base = idx * LIGHTING_STRIDE;
                let bytes = unsafe {
                    std::slice::from_raw_parts(
                        std::ptr::from_ref(&lighting).cast::<u8>(),
                        LIGHTING_BYTES as usize,
                    )
                };
                self.lighting_staging[base..base + LIGHTING_BYTES as usize].copy_from_slice(bytes);
            }
            self.queue.write_buffer(
                &self.lighting_buf,
                0,
                &self.lighting_staging[..pass_count * LIGHTING_STRIDE],
            );
        }

        if total_uniform_slots > 0 {
            let mut slot = 0usize;
            for pass in &self.frame_passes {
                let is_offscreen = pass.target_texture_id != 0;
                let (pass_w, pass_h) = if is_offscreen {
                    self.gpu_render_targets
                        .get(&pass.target_texture_id)
                        .map(|rt| (rt.width, rt.height))
                        .unwrap_or((pass.target_width.max(1), pass.target_height.max(1)))
                } else {
                    (self.config.width, self.config.height)
                };
                let screen_info = [
                    pass_w as f32,
                    pass_h as f32,
                    if surface_is_srgb { 1.0 } else { 0.0 },
                    if is_offscreen { 1.0 } else { 0.0 },
                ];
                for draw in &pass.draws {
                    let mvp = mul_mat4_col_major(&pass.view_proj, &draw.model);
                    let base = slot * UNIFORM_STRIDE;
                    self.uniform_staging[base..base + 64].copy_from_slice(floats_as_bytes(&mvp));
                    self.uniform_staging[base + 64..base + 128]
                        .copy_from_slice(floats_as_bytes(&draw.model));
                    self.uniform_staging[base + 128..base + 144]
                        .copy_from_slice(floats_as_bytes(&draw.color));
                    self.uniform_staging[base + 144..base + 160]
                        .copy_from_slice(floats_as_bytes(&draw.outline_color));
                    self.uniform_staging[base + 160..base + 176]
                        .copy_from_slice(floats_as_bytes(&draw.params));
                    self.uniform_staging[base + 176..base + 192]
                        .copy_from_slice(floats_as_bytes(&draw.clip_rect));
                    self.uniform_staging[base + 192..base + 208]
                        .copy_from_slice(floats_as_bytes(&screen_info));
                    self.uniform_staging[base + 208..base + 224]
                        .copy_from_slice(floats_as_bytes(&draw.pbr_extra));
                    slot += 1;
                }
            }
            for pass in &self.frame_passes {
                if pass.is_overlay || !(pass.lighting.shadow_params[3] > 0.5) {
                    continue;
                }
                for draw in &pass.draws {
                    if !draw_state::casts_shadows(draw.state_flags) {
                        continue;
                    }
                    let smvp = mul_mat4_col_major(&pass.lighting.shadow_vp, &draw.model);
                    let base = slot * UNIFORM_STRIDE;
                    self.uniform_staging[base..base + 64].copy_from_slice(floats_as_bytes(&smvp));
                    slot += 1;
                }
            }
            self.queue.write_buffer(
                &self.uniform_buf,
                0,
                &self.uniform_staging[..total_uniform_slots * UNIFORM_STRIDE],
            );
        }

        // Ensure all required render pipelines exist in the cache before borrowing self in passes.
        for pass_cmd in &self.frame_passes {
            let flip_winding = pass_cmd.target_texture_id != 0;
            for draw in &pass_cmd.draws {
                let mut flags = draw.state_flags;
                if draw_state::cull_mode(flags) != draw_state::CULL_NONE
                    && (flip_winding ^ model_has_negative_det(&draw.model))
                {
                    flags ^= draw_state::FRONT_FACE_CCW;
                }
                let key = draw_state::pipeline_key(flags);
                self.pipelines.entry(key).or_insert_with(|| {
                    let is_lit = draw_state::is_lit_3d(key);
                    create_pipeline_for_state(
                        &self.device,
                        if is_lit {
                            &self.lit3d_pipeline_layout
                        } else {
                            &self.pipeline_layout
                        },
                        if is_lit {
                            &self.lit3d_shader
                        } else {
                            &self.shader
                        },
                        self.config.format,
                        key,
                    )
                });
            }
        }

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("unbound-android-frame"),
            });

        if !has_frame || self.frame_passes.is_empty() {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound-android-default-clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Store,
                    }),
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
        } else {
            let mut slot = 0usize;
            let mut shadow_slot = total_main_draws;
            let mut screen_pass_seen = false;
            for (pass_idx, pass_cmd) in self.frame_passes.iter().enumerate() {
                // Optional directional shadow map pass before main camera color pass.
                if !pass_cmd.is_overlay && pass_cmd.lighting.shadow_params[3] > 0.5 {
                    let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("unbound-android-shadow-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &self.shadow_color_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.shadow_depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Discard,
                            }),
                            stencil_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(0),
                                store: wgpu::StoreOp::Discard,
                            }),
                        }),
                        occlusion_query_set: None,
                        timestamp_writes: None,
                        multiview_mask: None,
                    });
                    spass.set_pipeline(&self.shadow_pipeline);
                    let mut s_dyn_bound = false;
                    for draw in &pass_cmd.draws {
                        if !draw_state::casts_shadows(draw.state_flags) {
                            continue;
                        }
                        let offset = (shadow_slot * UNIFORM_STRIDE) as u32;
                        spass.set_bind_group(0, &self.uniform_bind_group, &[offset]);
                        if draw.mesh_id != 0 {
                            if let Some(gpu_mesh) = self.gpu_meshes.get(&draw.mesh_id) {
                                spass.set_vertex_buffer(0, gpu_mesh.vertex_buf.slice(..));
                                spass.set_index_buffer(
                                    gpu_mesh.index_buf.slice(..),
                                    wgpu::IndexFormat::Uint32,
                                );
                                s_dyn_bound = false;
                                spass.draw_indexed(0..gpu_mesh.index_count, 0, 0..1);
                            }
                        } else if draw.dynamic_index_count > 0 {
                            if !s_dyn_bound {
                                spass.set_vertex_buffer(0, self.dynamic_vb.slice(..));
                                spass.set_index_buffer(
                                    self.dynamic_ib.slice(..),
                                    wgpu::IndexFormat::Uint32,
                                );
                                s_dyn_bound = true;
                            }
                            let start = draw.dynamic_index_start;
                            let end = start.saturating_add(draw.dynamic_index_count);
                            spass.draw_indexed(start..end, 0, 0..1);
                        }
                        shadow_slot += 1;
                    }
                }

                let is_offscreen = pass_cmd.target_texture_id != 0;
                let force_first_clear = if is_offscreen {
                    if let Some(rt) = self.gpu_render_targets.get_mut(&pass_cmd.target_texture_id) {
                        let first = !rt.cleared_once;
                        rt.cleared_once = true;
                        first
                    } else {
                        slot += pass_cmd.draws.len();
                        continue;
                    }
                } else {
                    let first = !screen_pass_seen;
                    screen_pass_seen = true;
                    first
                };

                let clear_col = wgpu::Color {
                    r: maybe_srgb_to_linear(pass_cmd.clear_color[0], surface_is_srgb),
                    g: maybe_srgb_to_linear(pass_cmd.clear_color[1], surface_is_srgb),
                    b: maybe_srgb_to_linear(pass_cmd.clear_color[2], surface_is_srgb),
                    a: f64::from(pass_cmd.clear_color[3]),
                };
                let color_load =
                    if force_first_clear || pass_cmd.clear_flags == CLEAR_COLOR_AND_DEPTH {
                        wgpu::LoadOp::Clear(clear_col)
                    } else {
                        wgpu::LoadOp::Load
                    };
                let depth_load = if force_first_clear
                    || pass_cmd.clear_flags == CLEAR_COLOR_AND_DEPTH
                    || pass_cmd.clear_flags == CLEAR_DEPTH_ONLY
                {
                    wgpu::LoadOp::Clear(1.0)
                } else {
                    wgpu::LoadOp::Load
                };
                let stencil_load = if force_first_clear
                    || pass_cmd.clear_flags != CLEAR_NONE
                    || pass_cmd.is_overlay
                {
                    wgpu::LoadOp::Clear(0)
                } else {
                    wgpu::LoadOp::Load
                };

                let (color_target_view, depth_target_view) = if is_offscreen {
                    let rt = &self.gpu_render_targets[&pass_cmd.target_texture_id];
                    (&rt.color_view, &rt.depth_view)
                } else {
                    (&view, &self.depth_view)
                };

                let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(if is_offscreen {
                        "unbound-android-rt-pass"
                    } else if pass_cmd.is_overlay {
                        "unbound-android-overlay-ui-pass"
                    } else {
                        "unbound-android-camera-pass"
                    }),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: color_target_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: color_load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth_target_view,
                        depth_ops: Some(wgpu::Operations {
                            load: depth_load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: Some(wgpu::Operations {
                            load: stencil_load,
                            store: wgpu::StoreOp::Store,
                        }),
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: None,
                    multiview_mask: None,
                });

                let lighting_offset = (pass_idx * LIGHTING_STRIDE) as u32;
                let mut active_pipe_key: Option<u64> = None;
                let mut active_stencil_ref: Option<u32> = None;
                let mut lighting_bound = false;
                let mut dyn_bound = false;
                for draw in &pass_cmd.draws {
                    let mut flags = draw.state_flags;
                    if draw_state::cull_mode(flags) != draw_state::CULL_NONE
                        && (is_offscreen ^ model_has_negative_det(&draw.model))
                    {
                        flags ^= draw_state::FRONT_FACE_CCW;
                    }
                    let key = draw_state::pipeline_key(flags);
                    let is_lit = draw_state::is_lit_3d(key);
                    if active_pipe_key != Some(key) {
                        if let Some(pipe) = self.pipelines.get(&key) {
                            rpass.set_pipeline(pipe);
                            active_pipe_key = Some(key);
                            if !is_lit {
                                lighting_bound = false;
                            }
                        }
                    }
                    if draw_state::has_stencil(draw.state_flags) {
                        let sref = draw_state::stencil_ref(draw.state_flags);
                        if active_stencil_ref != Some(sref) {
                            rpass.set_stencil_reference(sref);
                            active_stencil_ref = Some(sref);
                        }
                    }

                    // Guard against simultaneous render-target write + sample feedback loops.
                    let tex_bg = if draw.texture_id != 0
                        && (!is_offscreen || draw.texture_id != pass_cmd.target_texture_id)
                    {
                        self.gpu_textures
                            .get(&draw.texture_id)
                            .map(|t| &t.bind_group)
                            .or_else(|| {
                                self.gpu_render_targets
                                    .get(&draw.texture_id)
                                    .map(|rt| &rt.bind_group)
                            })
                            .unwrap_or(&self.default_white_tex.bind_group)
                    } else {
                        &self.default_white_tex.bind_group
                    };

                    let offset = (slot * UNIFORM_STRIDE) as u32;
                    rpass.set_bind_group(0, &self.uniform_bind_group, &[offset]);
                    rpass.set_bind_group(1, tex_bg, &[]);
                    if is_lit {
                        if !lighting_bound {
                            rpass.set_bind_group(2, &self.lighting_bind_group, &[lighting_offset]);
                            lighting_bound = true;
                        }
                        let bump_bg = if draw.bump_texture_id != 0
                            && (!is_offscreen || draw.bump_texture_id != pass_cmd.target_texture_id)
                        {
                            self.gpu_textures
                                .get(&draw.bump_texture_id)
                                .map(|t| &t.bind_group)
                                .unwrap_or(&self.default_flat_normal_tex.bind_group)
                        } else {
                            &self.default_flat_normal_tex.bind_group
                        };
                        rpass.set_bind_group(3, bump_bg, &[]);
                    }

                    if draw.mesh_id != 0 {
                        if let Some(gpu_mesh) = self.gpu_meshes.get(&draw.mesh_id) {
                            rpass.set_vertex_buffer(0, gpu_mesh.vertex_buf.slice(..));
                            rpass.set_index_buffer(
                                gpu_mesh.index_buf.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            dyn_bound = false;
                            rpass.draw_indexed(0..gpu_mesh.index_count, 0, 0..1);
                        }
                    } else if draw.dynamic_index_count > 0 {
                        if !dyn_bound {
                            rpass.set_vertex_buffer(0, self.dynamic_vb.slice(..));
                            rpass.set_index_buffer(
                                self.dynamic_ib.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            dyn_bound = true;
                        }
                        let start = draw.dynamic_index_start;
                        let end = start.saturating_add(draw.dynamic_index_count);
                        rpass.draw_indexed(start..end, 0, 0..1);
                    }
                    slot += 1;
                }
            }
            if !screen_pass_seen {
                let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("unbound-android-default-clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(self.clear_color),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0),
                            store: wgpu::StoreOp::Store,
                        }),
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: None,
                    multiview_mask: None,
                });
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(output);
        Ok(())
    }
}

fn unity_compare_to_wgpu(code: u64, default: wgpu::CompareFunction) -> wgpu::CompareFunction {
    match code {
        1 => wgpu::CompareFunction::Never,
        2 => wgpu::CompareFunction::Less,
        3 => wgpu::CompareFunction::Equal,
        4 => wgpu::CompareFunction::LessEqual,
        5 => wgpu::CompareFunction::Greater,
        6 => wgpu::CompareFunction::NotEqual,
        7 => wgpu::CompareFunction::GreaterEqual,
        8 => wgpu::CompareFunction::Always,
        _ => default,
    }
}

fn unity_stencil_op_to_wgpu(code: u64) -> wgpu::StencilOperation {
    match code {
        1 => wgpu::StencilOperation::Zero,
        2 => wgpu::StencilOperation::Replace,
        3 => wgpu::StencilOperation::IncrementClamp,
        4 => wgpu::StencilOperation::DecrementClamp,
        5 => wgpu::StencilOperation::Invert,
        6 => wgpu::StencilOperation::IncrementWrap,
        7 => wgpu::StencilOperation::DecrementWrap,
        _ => wgpu::StencilOperation::Keep,
    }
}

fn blend_state_from_mode(mode: u64) -> Option<wgpu::BlendState> {
    match mode {
        draw_state::BLEND_OPAQUE => None,
        draw_state::BLEND_PREMUL => Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        draw_state::BLEND_ADDITIVE => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        }),
        draw_state::BLEND_PREMUL_ADDITIVE => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        }),
        draw_state::BLEND_MULTIPLY => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        }),
        draw_state::BLEND_SCREEN => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::OneMinusDst,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        }),
        _ => Some(wgpu::BlendState::ALPHA_BLENDING),
    }
}

fn create_pipeline_for_state(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    key: u64,
) -> wgpu::RenderPipeline {
    let blend_mode = key & draw_state::BLEND_MASK;
    let depth_write = (key & draw_state::DEPTH_WRITE) != 0;
    let depth_compare = unity_compare_to_wgpu(
        (key >> draw_state::DEPTH_COMP_SHIFT) & 0xF,
        wgpu::CompareFunction::LessEqual,
    );
    let color_write_off = (key & draw_state::COLOR_WRITE_OFF) != 0;
    let stencil_comp = unity_compare_to_wgpu(
        (key >> draw_state::STENCIL_COMP_SHIFT) & 0xF,
        wgpu::CompareFunction::Always,
    );
    let stencil_pass_op = unity_stencil_op_to_wgpu((key >> draw_state::STENCIL_OP_SHIFT) & 0xF);
    let (read_mask, write_mask) = if (key & draw_state::HAS_STENCIL_MASKS) != 0 {
        (
            ((key >> draw_state::STENCIL_READ_SHIFT) & 0xFF) as u32,
            ((key >> draw_state::STENCIL_WRITE_SHIFT) & 0xFF) as u32,
        )
    } else {
        (0xFF, 0xFF)
    };
    let stencil_face = wgpu::StencilFaceState {
        compare: stencil_comp,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op: stencil_pass_op,
    };
    let stencil = if draw_state::has_stencil(key) {
        wgpu::StencilState {
            front: stencil_face,
            back: stencil_face,
            read_mask,
            write_mask,
        }
    } else {
        wgpu::StencilState::default()
    };

    let vertex_attrs = [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 12,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 24,
            shader_location: 2,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 32,
            shader_location: 3,
        },
    ];
    let is_lit = draw_state::is_lit_3d(key);
    let cull_mode = match draw_state::cull_mode(key) {
        draw_state::CULL_BACK => Some(wgpu::Face::Back),
        draw_state::CULL_FRONT => Some(wgpu::Face::Front),
        _ => None,
    };
    let front_face = if (key & draw_state::FRONT_FACE_CCW) != 0 {
        wgpu::FrontFace::Ccw
    } else {
        wgpu::FrontFace::Cw
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(if is_lit {
            "unbound-android-lit3d-pipeline"
        } else {
            "unbound-android-pipeline"
        }),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(if is_lit { "vs_lit3d" } else { "vs_main" }),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: VERTEX_STRIDE_BYTES,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attrs,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face,
            cull_mode,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_STENCIL_FORMAT,
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(depth_compare),
            stencil,
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(if is_lit { "fs_lit3d" } else { "fs_main" }),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: if color_write_off {
                    None
                } else {
                    blend_state_from_mode(blend_mode)
                },
                write_mask: if color_write_off {
                    wgpu::ColorWrites::empty()
                } else {
                    wgpu::ColorWrites::ALL
                },
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_shadow_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    let vertex_attrs = [
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x3,
            offset: 12,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 24,
            shader_location: 2,
        },
        wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 32,
            shader_location: 3,
        },
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("unbound-android-shadow-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_shadow"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: VERTEX_STRIDE_BYTES,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &vertex_attrs,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Cw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: SHADOW_DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 2.0,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_shadow"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: SHADOW_COLOR_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_lighting_ring(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    shadow_view: &wgpu::TextureView,
    shadow_sampler: &wgpu::Sampler,
    capacity: usize,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound-android-scene-lighting"),
        size: (capacity.max(1) * LIGHTING_STRIDE) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound-android-scene-lighting-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buf,
                    offset: 0,
                    size: wgpu::BufferSize::new(LIGHTING_BYTES),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(shadow_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(shadow_sampler),
            },
        ],
    });
    (buf, bg)
}

fn maybe_srgb_to_linear(c: f32, is_srgb_surface: bool) -> f64 {
    let x = c.clamp(0.0, 1.0);
    if !is_srgb_surface {
        return f64::from(x);
    }
    if x <= 0.04045 {
        f64::from(x / 12.92)
    } else {
        f64::from(((x + 0.055) / 1.055).powf(2.4))
    }
}

fn create_sampler(
    device: &wgpu::Device,
    filter: wgpu::FilterMode,
    wrap_u: wgpu::AddressMode,
    wrap_v: wgpu::AddressMode,
) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("unbound-android-sampler"),
        address_mode_u: wrap_u,
        address_mode_v: wrap_v,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: filter,
        min_filter: filter,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    })
}

#[allow(clippy::too_many_arguments)]
fn create_gpu_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    rgba: &[u8],
) -> GpuTexture {
    let size = wgpu::Extent3d {
        width: width.max(1),
        height: height.max(1),
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound-android-tex"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width.max(1) * 4),
            rows_per_image: Some(height.max(1)),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound-android-tex-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    GpuTexture {
        _texture: texture,
        bind_group,
    }
}

#[allow(clippy::too_many_arguments)]
fn create_gpu_texture_compressed(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    bytes_per_block: u32,
    blocks: &[u8],
) -> GpuTexture {
    let size = wgpu::Extent3d {
        width: width.max(4),
        height: height.max(4),
        depth_or_array_layers: 1,
    };
    let blocks_x = size.width / 4;
    let blocks_y = size.height / 4;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound-android-tex-compressed"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        blocks,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(blocks_x * bytes_per_block),
            rows_per_image: Some(blocks_y),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound-android-tex-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    GpuTexture {
        _texture: texture,
        bind_group,
    }
}

fn vendor_name_from_id(vendor_id: u32) -> &'static str {
    match vendor_id {
        0x5143 => "Qualcomm",
        0x13B5 => "ARM",
        0x1010 => "Imagination Technologies",
        0x10DE => "NVIDIA",
        0x1002 => "AMD",
        0x8086 => "Intel",
        0x106B => "Apple",
        0x1AE0 => "Google",
        _ => "Unknown",
    }
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound-android-depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_STENCIL_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

#[allow(clippy::too_many_arguments)]
fn create_gpu_render_target(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    filter_mode: i32,
    wrap_u: i32,
    wrap_v: i32,
) -> GpuRenderTarget {
    let extent = wgpu::Extent3d {
        width: width.max(1),
        height: height.max(1),
        depth_or_array_layers: 1,
    };
    let color_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound-android-rt-color"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let color_view = color_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound-android-rt-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&color_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    let depth_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound-android-rt-depth"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_STENCIL_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());
    GpuRenderTarget {
        width: extent.width,
        height: extent.height,
        format,
        filter_mode,
        wrap_u,
        wrap_v,
        cleared_once: false,
        _color_texture: color_texture,
        color_view,
        bind_group,
        _depth_texture: depth_texture,
        depth_view,
    }
}

fn model_has_negative_det(m: &[f32; 16]) -> bool {
    let det = m[0] * (m[5] * m[10] - m[6] * m[9]) - m[4] * (m[1] * m[10] - m[2] * m[9])
        + m[8] * (m[1] * m[6] - m[2] * m[5]);
    det < 0.0
}

fn create_uniform_ring(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    capacity: usize,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound-android-draw-uniforms"),
        size: (capacity.max(1) * UNIFORM_STRIDE) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("unbound-android-draw-uniforms-bg"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buf,
                offset: 0,
                size: wgpu::BufferSize::new(UNIFORM_BYTES),
            }),
        }],
    });
    (buf, bg)
}

fn mul_mat4_col_major(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = a[row] * b[col * 4]
                + a[4 + row] * b[col * 4 + 1]
                + a[8 + row] * b[col * 4 + 2]
                + a[12 + row] * b[col * 4 + 3];
        }
    }
    out
}

fn floats_as_bytes(slice: &[f32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), std::mem::size_of_val(slice)) }
}

fn u32s_as_bytes(slice: &[u32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), std::mem::size_of_val(slice)) }
}

fn preferred_backend_order(apis: &[String]) -> Vec<wgpu::Backends> {
    let mut order = Vec::new();
    for api in apis {
        let flag = match api.as_str() {
            "Vulkan" => Some(wgpu::Backends::VULKAN),
            "OpenGLES3" | "OpenGLES" => Some(wgpu::Backends::GL),
            _ => None,
        };
        if let Some(f) = flag
            && !order.contains(&f)
        {
            order.push(f);
        }
    }
    if order.is_empty() {
        vec![wgpu::Backends::VULKAN, wgpu::Backends::GL]
    } else {
        order
    }
}

fn expose_vulkan_handles(device: &wgpu::Device, queue: &wgpu::Queue) {
    use ash::vk;
    use plugins::vulkan::UnityVulkanInstance;
    use wgpu::hal::api::Vulkan;

    let Some(hal) = (unsafe { device.as_hal::<Vulkan>() }) else {
        return;
    };
    let Some(queue_hal) = (unsafe { queue.as_hal::<Vulkan>() }) else {
        return;
    };
    let raw_device = hal.raw_device().clone();
    let family = hal.queue_family_index();
    let pipeline_cache =
        unsafe { raw_device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None) }
            .unwrap_or_default();
    let command_pool = unsafe {
        raw_device.create_command_pool(
            &vk::CommandPoolCreateInfo::default()
                .queue_family_index(family)
                .flags(vk::CommandPoolCreateFlags::TRANSIENT),
            None,
        )
    }
    .unwrap_or_default();

    let shared = hal.shared_instance();
    let handles = UnityVulkanInstance {
        pipeline_cache,
        instance: shared.raw_instance().handle(),
        physical_device: hal.raw_physical_device(),
        device: raw_device.handle(),
        graphics_queue: queue_hal.as_raw(),
        get_instance_proc_addr: Some(shared.entry().static_fn().get_instance_proc_addr),
        queue_family_index: family,
        reserved: [0; 8],
    };
    plugins::vulkan::attach_device(raw_device, command_pool, pipeline_cache);
    plugins::vulkan::provide(handles);
}

impl Drop for AndroidRenderer {
    fn drop(&mut self) {
        if self.backend == wgpu::Backend::Vulkan {
            plugins::vulkan::detach_device();
        }
    }
}

/// Registers a `wgpu::Texture` with the Android `IUnityGraphicsVulkan` bridge so native render
/// plugins can inspect and barrier its underlying `VkImage` via `AccessTexture` / `AccessTextureByID`.
pub fn register_vulkan_texture(
    texture_id: u32,
    texture: &wgpu::Texture,
    native_ptr: *mut std::ffi::c_void,
) {
    use ash::vk;
    use wgpu::hal::api::Vulkan;

    let Some(hal) = (unsafe { texture.as_hal::<Vulkan>() }) else {
        return;
    };
    let size = texture.size();
    let format = match texture.format() {
        wgpu::TextureFormat::Rgba8UnormSrgb => vk::Format::R8G8B8A8_SRGB,
        wgpu::TextureFormat::Rgba8Unorm => vk::Format::R8G8B8A8_UNORM,
        wgpu::TextureFormat::Bgra8UnormSrgb => vk::Format::B8G8R8A8_SRGB,
        wgpu::TextureFormat::Bgra8Unorm => vk::Format::B8G8R8A8_UNORM,
        wgpu::TextureFormat::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
        wgpu::TextureFormat::Depth24Plus | wgpu::TextureFormat::Depth32Float => {
            vk::Format::D32_SFLOAT
        }
        wgpu::TextureFormat::Depth24PlusStencil8 => vk::Format::D24_UNORM_S8_UINT,
        _ => vk::Format::R8G8B8A8_UNORM,
    };
    let aspect = match texture.format() {
        wgpu::TextureFormat::Depth24Plus | wgpu::TextureFormat::Depth32Float => {
            vk::ImageAspectFlags::DEPTH
        }
        wgpu::TextureFormat::Depth24PlusStencil8 => {
            vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL
        }
        _ => vk::ImageAspectFlags::COLOR,
    };
    let image_type = match texture.dimension() {
        wgpu::TextureDimension::D1 => vk::ImageType::TYPE_1D,
        wgpu::TextureDimension::D2 => vk::ImageType::TYPE_2D,
        wgpu::TextureDimension::D3 => vk::ImageType::TYPE_3D,
    };
    let samples = vk::SampleCountFlags::from_raw(texture.sample_count().max(1));
    let raw_image = unsafe { hal.raw_handle() };
    plugins::register_native_texture_ptr(texture_id as u64, native_ptr);
    plugins::vulkan::register_texture(
        native_ptr as usize,
        texture_id,
        plugins::vulkan::RegisteredVulkanImage {
            image: raw_image,
            resting_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            aspect,
            usage: vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::COLOR_ATTACHMENT,
            format,
            extent: vk::Extent3D {
                width: size.width,
                height: size.height,
                depth: if texture.dimension() == wgpu::TextureDimension::D3 {
                    size.depth_or_array_layers
                } else {
                    1
                },
            },
            image_type,
            samples,
            layers: if texture.dimension() == wgpu::TextureDimension::D3 {
                1
            } else {
                size.depth_or_array_layers as i32
            },
            mip_count: texture.mip_level_count() as i32,
        },
    );
}
