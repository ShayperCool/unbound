// UNBOUND_MOBILE_UBER_WGSL_V3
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
    let py = select(u_frame.screen_params.y - in.clip_pos.y, in.clip_pos.y, u_frame.screen_params.w > 0.5);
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
