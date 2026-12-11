// UNBOUND_MOBILE_SHADOW_WGSL_V1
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
    screen_info: vec4<f32>,
    scene: SceneLighting,
};

struct DrawUniforms {
    model: mat4x4<f32>,
    base_color: vec4<f32>,
    outline_or_emission: vec4<f32>,
    uv_st: vec4<f32>,
    params: vec4<f32>,
    clip_rect: vec4<f32>,
    pbr_extra: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u_pass: PassLitUniforms;
@group(1) @binding(0) var<uniform> u_draw: DrawUniforms;
@group(2) @binding(0) var t_albedo: texture_2d<f32>;
@group(2) @binding(1) var s_albedo: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

struct ShadowOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color_a: f32,
};

@vertex
fn vs_shadow(in: VertexIn) -> ShadowOut {
    var out: ShadowOut;
    let world4 = u_draw.model * vec4<f32>(in.position, 1.0);
    out.clip_pos = u_pass.scene.shadow_vp * world4;
    out.uv = in.uv * u_draw.uv_st.xy + u_draw.uv_st.zw;
    out.color_a = in.color.a;
    return out;
}

@fragment
fn fs_shadow(in: ShadowOut) -> @location(0) vec4<f32> {
    let alpha = textureSample(t_albedo, s_albedo, in.uv).a * u_draw.base_color.a * in.color_a;
    if (u_draw.pbr_extra.z > 0.0 && alpha < u_draw.pbr_extra.z) {
        discard;
    }
    // Clamp strictly below 1.0 so fract(1.0 * d) never wraps to 0.0 (nearest depth).
    let d = clamp(in.clip_pos.z, 0.0, 1.0 - 1.0 / 65536.0);
    let enc = fract(vec3<f32>(1.0, 255.0, 65025.0) * d);
    let packed = enc - vec3<f32>(enc.y, enc.z, 0.0) * (1.0 / 255.0);
    return vec4<f32>(packed, 1.0);
}
