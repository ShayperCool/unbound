// UNBOUND_MOBILE_LIT3D_WGSL_V1
const PI: f32 = 3.14159265359;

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

struct PassLitUniforms {
    view_proj: mat4x4<f32>,
    // x = screen_width, y = screen_height, z = surface_is_srgb (0 or 1), w = time
    screen_info: vec4<f32>,
    scene: SceneLighting,
};

struct DrawUniforms {
    model: mat4x4<f32>,
    base_color: vec4<f32>,
    // rgb = linear emission color, w > 0.5 enables emission
    outline_or_emission: vec4<f32>,
    uv_st: vec4<f32>,
    // x = mode (0), y = metallic (0..1), z = smoothness (0..1), w = normal_scale
    params: vec4<f32>,
    clip_rect: vec4<f32>,
    // x = receive_shadows (0/1), y = has_bump_map (0/1), z = alpha_cutoff, w = blinn_phong_hint (0/1)
    pbr_extra: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u_pass: PassLitUniforms;
@group(0) @binding(1) var shadow_map: texture_2d<f32>;
@group(0) @binding(2) var shadow_sampler: sampler;

@group(1) @binding(0) var<uniform> u_draw: DrawUniforms;

@group(2) @binding(0) var t_albedo: texture_2d<f32>;
@group(2) @binding(1) var s_albedo: sampler;

@group(3) @binding(0) var t_bump: texture_2d<f32>;
@group(3) @binding(1) var s_bump: sampler;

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
fn vs_lit3d(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    let world4 = u_draw.model * vec4<f32>(in.position, 1.0);
    out.clip_pos = u_pass.view_proj * world4;
    out.world_pos = world4.xyz;

    // Exact 3x3 cofactor matrix so non-uniform and mirrored scales preserve surface normals.
    let c0 = u_draw.model[0].xyz;
    let c1 = u_draw.model[1].xyz;
    let c2 = u_draw.model[2].xyz;
    let n0 = cross(c1, c2);
    let n1 = cross(c2, c0);
    let n2 = cross(c0, c1);
    let det = dot(c0, n0);
    let adj_n = n0 * in.normal.x + n1 * in.normal.y + n2 * in.normal.z;
    let oriented_n = select(adj_n, -adj_n, det < 0.0);
    let adj_len2 = dot(oriented_n, oriented_n);
    if (adj_len2 > 1e-20) {
        // Normalize in vertex stage so small-scale meshes (e.g. 0.01 cm->m) never underflow in fs_lit3d.
        out.world_normal = oriented_n * inverseSqrt(adj_len2);
    } else {
        let lin_n = (u_draw.model * vec4<f32>(in.normal, 0.0)).xyz;
        let lin_len2 = dot(lin_n, lin_n);
        out.world_normal = select(vec3<f32>(0.0, 1.0, 0.0), lin_n * inverseSqrt(lin_len2), lin_len2 > 1e-20);
    }

    out.uv = in.uv * u_draw.uv_st.xy + u_draw.uv_st.zw;
    out.color = in.color;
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

    let k = roughness + 1.0;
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
    if (u_pass.scene.shadow_params.w < 0.5 || u_draw.pbr_extra.x < 0.5 || u_pass.scene.dir_light_color.w <= 0.001) {
        return 1.0;
    }
    let normal_offset = world_normal * u_pass.scene.shadow_params.y * (1.0 - ndotl * 0.5);
    let sc = u_pass.scene.shadow_vp * vec4<f32>(world_pos + normal_offset, 1.0);
    if (abs(sc.w) < 1e-6) {
        return 1.0;
    }
    let ndc = sc.xyz / sc.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let depth = ndc.z;
    if (uv.x <= 0.002 || uv.x >= 0.998 || uv.y <= 0.002 || uv.y >= 0.998 || depth <= 0.0 || depth >= 1.0) {
        return 1.0;
    }
    let bias = max(u_pass.scene.shadow_params.x * (1.0 - ndotl), u_pass.scene.shadow_params.x * 0.25);
    let ref_z = clamp(depth - bias, 0.0, 1.0);
    let texel = u_pass.scene.shadow_params.z;
    var vis = 0.0;
    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            let off = vec2<f32>(f32(dx), f32(dy)) * texel;
            let stored_z = unpack_shadow_depth(textureSampleLevel(shadow_map, shadow_sampler, uv + off, 0.0));
            vis = vis + select(0.0, 1.0, ref_z <= stored_z);
        }
    }
    let pcf = vis * (1.0 / 9.0);
    return mix(1.0, pcf, clamp(u_pass.scene.dir_light_color.w, 0.0, 1.0));
}

fn eval_ambient(n: vec3<f32>) -> vec3<f32> {
    let mode = i32(u_pass.scene.ambient_sky.w + 0.5);
    if (mode == 0) {
        return u_pass.scene.ambient_sky.rgb;
    }
    if (mode == 1) {
        let up = clamp(n.y, 0.0, 1.0);
        let dn = clamp(-n.y, 0.0, 1.0);
        let eq = max(1.0 - up - dn, 0.0);
        return u_pass.scene.ambient_sky.rgb * up + u_pass.scene.ambient_equator.rgb * eq + u_pass.scene.ambient_ground.rgb * dn;
    }
    return mix(u_pass.scene.ambient_ground.rgb, u_pass.scene.ambient_sky.rgb, n.y * 0.5 + 0.5);
}

@fragment
fn fs_lit3d(in: VertexOut) -> @location(0) vec4<f32> {
    // Sample textures and screen-space derivatives in uniform control flow before any discard.
    let sample_raw = textureSample(t_albedo, s_albedo, in.uv);
    let bump_sample = textureSample(t_bump, s_bump, in.uv);
    let dp1 = dpdx(in.world_pos);
    let dp2 = dpdy(in.world_pos);
    let duv1 = dpdx(in.uv);
    let duv2 = dpdy(in.uv);

    let px = in.clip_pos.x;
    let py = u_pass.screen_info.y - in.clip_pos.y;
    if (px < u_draw.clip_rect.x || px > u_draw.clip_rect.z || py < u_draw.clip_rect.y || py > u_draw.clip_rect.w) {
        discard;
    }

    // Albedo texture (sRGB GPU format) and base_color/vertex color arrive in linear space.
    let tint = u_draw.base_color * in.color;
    let albedo = sample_raw.rgb * tint.rgb;
    let alpha = sample_raw.a * tint.a;
    if (u_draw.pbr_extra.z > 0.0 && alpha < u_draw.pbr_extra.z) {
        discard;
    }

    let n_len = length(in.world_normal);
    var n = select(vec3<f32>(0.0, 1.0, 0.0), in.world_normal / n_len, n_len > 0.0001);
    let geom_n = n;
    if (u_draw.pbr_extra.y > 0.5 && abs(u_draw.params.w) > 0.0001) {
        n = perturb_normal_with_derivs(n, dp1, dp2, duv1, duv2, bump_sample, u_draw.params.w);
    }

    let to_cam = u_pass.scene.camera_pos.xyz - in.world_pos;
    let cam_dist = length(to_cam);
    let v = select(vec3<f32>(0.0, 0.0, 1.0), to_cam / cam_dist, cam_dist > 0.0001);

    let metallic = clamp(u_draw.params.y, 0.0, 1.0);
    let smoothness = clamp(u_draw.params.z, 0.0, 1.0);
    let roughness = clamp(1.0 - smoothness, 0.045, 1.0);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let blinn_hint = u_draw.pbr_extra.w;

    // 1. Ambient diffuse + hemisphere indirect specular for metallic/smooth surfaces.
    let amb_diff = eval_ambient(n) * albedo * (1.0 - metallic * 0.85);
    let refl = reflect(-v, n);
    let ndotv = max(dot(n, v), 0.0);
    let f_env = f0 + (max(vec3<f32>(smoothness), f0) - f0) * pow(clamp(1.0 - ndotv, 0.0, 1.0), 5.0);
    let env_color = mix(u_pass.scene.ambient_ground.rgb, u_pass.scene.ambient_sky.rgb * 1.45, refl.y * 0.5 + 0.5);
    let amb_spec = select(f_env * env_color * (0.25 + 0.75 * smoothness), vec3<f32>(0.0), blinn_hint > 0.5);
    var lo = amb_diff + amb_spec;

    // 2. Primary directional light + 3x3 PCF shadows.
    if (u_pass.scene.dir_light_dir.w > 0.5) {
        let l_dir = normalize(u_pass.scene.dir_light_dir.xyz);
        let ndotl_geom = max(dot(geom_n, l_dir), 0.0);
        let shadow = sample_directional_shadow(in.world_pos, geom_n, ndotl_geom);
        let brdf = eval_brdf(n, v, l_dir, albedo, metallic, roughness, f0, blinn_hint);
        lo = lo + brdf * u_pass.scene.dir_light_color.rgb * shadow;
    }

    // 3. Up to 4 closest local point/spot lights.
    let local_count = min(i32(u_pass.scene.fog_params.w + 0.5), 4);
    for (var i: i32 = 0; i < 4; i = i + 1) {
        if (i >= local_count) {
            break;
        }
        let ll = u_pass.scene.local_lights[i];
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
            let cos_theta = dot(-l, normalize(ll.spot_dir_outer.xyz));
            let cos_outer = ll.spot_dir_outer.w;
            let cos_inner = max(u_pass.scene.local_spot_inner[i], cos_outer + 0.001);
            att = att * smoothstep(cos_outer, cos_inner, cos_theta);
        }
        if (att > 0.0001) {
            let brdf = eval_brdf(n, v, l, albedo, metallic, roughness, f0, blinn_hint);
            lo = lo + brdf * ll.color_type.rgb * att;
        }
    }

    // 4. Emission (gated on _EMISSION keyword by host).
    if (u_draw.outline_or_emission.w > 0.5) {
        lo = lo + u_draw.outline_or_emission.rgb;
    }

    // 4.5. Preserve exact SDR [0, 1] linear colors (matching Unity without a Tonemapping
    // volume) while scaling HDR highlights > 1.0 hue-accurately before fog.
    let clamped_lo = max(lo, vec3<f32>(0.0));
    let peak = max(clamped_lo.r, max(clamped_lo.g, clamped_lo.b));
    lo = select(clamped_lo, clamped_lo / peak, peak > 1.0);

    // 5. Distance fog (Unity RenderSettings.fog).
    let fog_mode = i32(u_pass.scene.fog_color.w + 0.5);
    if (fog_mode > 0) {
        var fog_factor = 1.0;
        if (fog_mode == 1) {
            let denom = max(u_pass.scene.fog_params.y - u_pass.scene.fog_params.x, 0.001);
            fog_factor = clamp((u_pass.scene.fog_params.y - cam_dist) / denom, 0.0, 1.0);
        } else if (fog_mode == 2) {
            fog_factor = clamp(exp(-u_pass.scene.fog_params.z * cam_dist), 0.0, 1.0);
        } else {
            let fd = u_pass.scene.fog_params.z * cam_dist;
            fog_factor = clamp(exp(-(fd * fd)), 0.0, 1.0);
        }
        lo = mix(u_pass.scene.fog_color.rgb, lo, fog_factor);
    }

    let out_rgb = select(linear_to_srgb(lo), lo, u_pass.screen_info.z > 0.5);
    return vec4<f32>(out_rgb, alpha);
}
