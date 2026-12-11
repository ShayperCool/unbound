// UNBOUND_MOBILE_UBER_WGSL_V5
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
    // x = mode (0=Lit3D, 1=Unlit2D, 2=TmpSdf, 3=AlphaFont, 4=Premul2D, 5=PackedUi,
    //           6=SkyboxProcedural, 7=Skybox6Sided, 8=SkyboxPanoramic)
    // mode 0 (Lit3D): y = smoothness, z = alpha_cutoff
    // mode 1 (Unlit2D): z = alpha_cutoff, w > 0.5 disables alpha discard (Blend Off opaque)
    // mode 2 (TmpSdf): y = sdf_dilate, z = sdf_outline_width, w = sdf_softness
    // mode 4 (Premul2D): y > 0.5 premultiplies straight-alpha texture sample in shader
    // mode 5 (PackedUi): y = shiny_location, z = shiny_width, w = shiny_brightness
    // mode 6 (SkyboxProcedural): y = sun_disk_mode, z = sun_convergence, w = sun_intensity;
    //                            base_color = [sky_tint.rgb, exposure],
    //                            outline_or_emission = [ground.rgb, atm_thickness],
    //                            uv_st = [sun_dir.xyz, sun_size]
    // mode 7/8 (Skybox6Sided/Panoramic): y = exposure
    params: vec4<f32>,
    // [x_min, y_min, x_max, y_max] in Unity bottom-left screen pixels
    clip_rect: vec4<f32>,
    // Reserved for Lit3D PBR pipeline (keeps shared DrawUniforms buffer layout identical)
    pbr_extra: vec4<f32>,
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
    let clip = u_frame.view_proj * world4;
    out.world_pos = world4.xyz;
    let mode = i32(u_draw.params.x + 0.5);
    if (mode >= 6 && mode <= 8) {
        out.clip_pos = vec4<f32>(clip.xy, clip.w * 0.999999, clip.w);
        out.world_normal = in.position;
        out.uv = in.uv;
    } else {
        out.clip_pos = clip;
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
    }
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // ProjectClipCorner projects with the pass view_proj (including any offscreen Y-flip) into
    // sy = (y_ndc * 0.5 + 0.5) * h, which equals screen_h - in.clip_pos.y for both on-screen
    // and offscreen RenderTexture passes.
    let px = in.clip_pos.x;
    let py = u_frame.screen_params.y - in.clip_pos.y;
    if (px < u_draw.clip_rect.x || px > u_draw.clip_rect.z || py < u_draw.clip_rect.y || py > u_draw.clip_rect.w) {
        discard;
    }

    let texel = textureSample(t_albedo, s_albedo, in.uv);
    let tint = u_draw.base_color * in.color;
    let mode = i32(u_draw.params.x + 0.5);

    if (mode == 6) {
        let dir = normalize(in.world_normal);
        let sky_tint = u_draw.base_color.rgb;
        let exposure = max(u_draw.base_color.a, 0.0);
        let ground_col = u_draw.outline_or_emission.rgb;
        let atm = clamp(u_draw.outline_or_emission.a, 0.0, 5.0);
        let up = clamp(dir.y, 0.0, 1.0);
        let horizon_pow = mix(3.6, 1.25, clamp(atm * 0.35, 0.0, 1.0));
        let horizon = pow(1.0 - up, horizon_pow);
        let zenith = sky_tint * mix(0.28, 0.95, clamp(atm * 0.6, 0.0, 1.0));
        let haze = mix(sky_tint * 1.25, vec3<f32>(0.78, 0.84, 0.92) * (0.45 + sky_tint), clamp(atm * 0.45, 0.0, 1.0));
        let sky = mix(zenith, haze, horizon);
        let sky_blend = smoothstep(-0.06, 0.02, dir.y);
        var col = mix(ground_col, sky, sky_blend);
        if (u_draw.params.y > 0.5 && u_draw.params.w > 0.001 && dir.y > -0.05) {
            let sun_len = length(u_draw.uv_st.xyz);
            let sun_dir = select(vec3<f32>(0.0, 0.6, -0.8), u_draw.uv_st.xyz / sun_len, sun_len > 1e-4);
            let cos_theta = dot(dir, sun_dir);
            let sun_size = clamp(u_draw.uv_st.w, 0.004, 0.4);
            let mie = pow(max(cos_theta, 0.0), 12.0) * 0.25 * clamp(atm, 0.2, 2.5);
            let disk_edge = 1.0 - sun_size * sun_size * 0.85;
            let disk_t = clamp((cos_theta - (disk_edge - sun_size * 0.35)) / max(sun_size * 0.35, 1e-4), 0.0, 1.0);
            let disk = pow(disk_t, max(u_draw.params.z, 1.0));
            let sun_col = vec3<f32>(1.0, 0.96, 0.88) * u_draw.params.w;
            col = col + sun_col * (mie + disk * 4.0) * sky_blend;
        }
        return vec4<f32>(col * exposure, 1.0);
    }

    if (mode == 7) {
        let out_rgb = texel.rgb * u_draw.base_color.rgb * (2.0 * max(u_draw.params.y, 0.0));
        return vec4<f32>(out_rgb, 1.0);
    }

    if (mode == 8) {
        let d = normalize(in.world_normal);
        let pu = atan2(d.x, d.z) * 0.15915494 + 0.5;
        let pv = asin(clamp(d.y, -1.0, 1.0)) * 0.31830989 + 0.5;
        let pano = textureSampleLevel(t_albedo, s_albedo, vec2<f32>(pu, pv), 0.0);
        let out_rgb = pano.rgb * u_draw.base_color.rgb * (2.0 * max(u_draw.params.y, 0.0));
        return vec4<f32>(out_rgb, 1.0);
    }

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
    let hdr = max(lit + u_draw.outline_or_emission.rgb, vec3<f32>(0.0));
    // Preserve exact SDR [0, 1] colors (matching Unity without a Tonemapping volume) while
    // keeping HDR highlights > 1.0 hue-accurate instead of per-channel clipping.
    let peak = max(hdr.r, max(hdr.g, hdr.b));
    let out_rgb = select(hdr, hdr / peak, peak > 1.0);
    return vec4<f32>(out_rgb, albedo.a);
}
