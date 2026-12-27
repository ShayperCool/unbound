use super::*;

struct TempShaderDir(std::path::PathBuf);

impl Drop for TempShaderDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tile_opt_renderer(
    tag: &str,
) -> Option<(
    UnityRenderer,
    TempShaderDir,
    std::sync::MutexGuard<'static, ()>,
)> {
    let gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let adapter = crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound-tile-opt-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(
        tmp_dir.join("TileOpaque.shader"),
        r#"
Shader "Tests/TileOpaque" {
Properties { _Color ("Color", Color) = (1,1,1,1) }
SubShader {
    Pass {
        ZWrite On
        ZTest LEqual
        Cull Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4 _Color;
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) { v2f o; o.pos = float4(v.vertex.xyz, 1.0); return o; }
        float4 frag(v2f i) : SV_Target { return _Color; }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("TileOverlayReadOnly.shader"),
        r#"
Shader "Tests/TileOverlayReadOnly" {
Properties { _Color ("Color", Color) = (1,1,1,1) }
SubShader {
    Pass {
        ZWrite Off
        ZTest LEqual
        Cull Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4 _Color;
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) { v2f o; o.pos = float4(v.vertex.xyz, 1.0); return o; }
        float4 frag(v2f i) : SV_Target { return _Color; }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("TileBlitColor.shader"),
        r#"
Shader "Tests/TileBlitColor" {
Properties { _MainTex ("MainTex", 2D) = "white" {} }
SubShader {
    Pass {
        ZWrite Off
        ZTest Always
        Cull Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        Texture2D _MainTex;
        SamplerState sampler_MainTex;
        struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
        struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
        v2f vert(appdata v) { v2f o; o.pos = float4(v.vertex.xyz, 1.0); o.uv = v.uv; return o; }
        float4 frag(v2f i) : SV_Target { return _MainTex.Sample(sampler_MainTex, i.uv); }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("TileSampleDepth.shader"),
        r#"
Shader "Tests/TileSampleDepth" {
Properties { _DepthTex ("DepthTex", 2D) = "black" {} }
SubShader {
    Pass {
        ZWrite Off
        ZTest Always
        Cull Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        Texture2D _DepthTex;
        SamplerState sampler_DepthTex;
        struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
        struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
        v2f vert(appdata v) { v2f o; o.pos = float4(v.vertex.xyz, 1.0); o.uv = v.uv; return o; }
        float4 frag(v2f i) : SV_Target {
            float d = _DepthTex.Sample(sampler_DepthTex, i.uv).r;
            return float4(d, d, d, 1.0);
        }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("TileStencilEq7.shader"),
        r#"
Shader "Tests/TileStencilEq7" {
Properties { _Color ("Color", Color) = (1,1,1,1) }
SubShader {
    Pass {
        ZWrite On
        ZTest LEqual
        Cull Off
        Stencil {
            Ref 7
            Comp Equal
            Pass Keep
        }
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4 _Color;
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) { v2f o; o.pos = float4(v.vertex.xyz, 1.0); return o; }
        float4 frag(v2f i) : SV_Target { return _Color; }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    let device_kind = match adapter.get_info().backend {
        wgpu::Backend::Metal => unbound_compat::GraphicsDevice::Metal,
        wgpu::Backend::Gl => unbound_compat::GraphicsDevice::OpenGLCore,
        _ => unbound_compat::GraphicsDevice::Vulkan,
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: device_kind,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(device_kind);
    let renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );
    Some((renderer, TempShaderDir(tmp_dir), gpu_lock))
}

fn quad_mesh(x0: f32, x1: f32, y0: f32, y1: f32, z: f32) -> owned::Mesh {
    use crate::protocol::{Vector3, Vector4};
    owned::Mesh {
        positions: vec![
            Vector3 { x: x0, y: y0, z },
            Vector3 { x: x1, y: y0, z },
            Vector3 { x: x1, y: y1, z },
            Vector3 { x: x0, y: y1, z },
        ],
        uv: [
            vec![
                Vector4 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 0.0,
                },
                Vector4 {
                    x: 1.0,
                    y: 0.0,
                    z: 0.0,
                    w: 0.0,
                },
                Vector4 {
                    x: 1.0,
                    y: 1.0,
                    z: 0.0,
                    w: 0.0,
                },
                Vector4 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.0,
                    w: 0.0,
                },
            ],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    }
}

fn begin_frame_cmd(w: i32, h: i32) -> Command {
    Command::BeginFrame {
        screen_width: w,
        screen_height: h,
        color_space: 0,
        fixed_game_view: false,
    }
}

fn end_frame_batch() -> CommandBatch {
    let mut b = CommandBatch::new();
    b.push(Command::EndFrame);
    b
}

fn color_material(shader: &str, rgba: [f32; 4]) -> owned::Material {
    owned::Material {
        shader: shader.to_string(),
        properties: vec![(
            PropName::intern("_Color"),
            owned::PropertyValue::Vector(rgba),
        )],
        ..Default::default()
    }
}

fn tex_material(shader: &str, prop: &str, tex_handle: u64) -> owned::Material {
    owned::Material {
        shader: shader.to_string(),
        properties: vec![(
            PropName::intern(prop),
            owned::PropertyValue::Texture {
                handle: tex_handle,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        )],
        ..Default::default()
    }
}

fn make_rt(w: i32, h: i32, depth_bits: i32, samples: u32, bind_ms: bool) -> owned::Texture {
    owned::Texture {
        width: w,
        height: h,
        layers: 1,
        mip_count: 1,
        dimension: 2,
        format: 0,
        render_target: true,
        depth_bits,
        samples,
        bind_ms,
        ..Default::default()
    }
}

fn make_depth_only_rt(w: i32, h: i32) -> owned::Texture {
    owned::Texture {
        width: w,
        height: h,
        layers: 1,
        mip_count: 1,
        dimension: 2,
        format: 5,
        render_target: true,
        depth_bits: 16,
        samples: 1,
        ..Default::default()
    }
}

fn draw_cmd(mesh: u64, material: u64) -> Command {
    Command::Draw(commands::Draw {
        mesh,
        submesh: 0,
        material,
        pass: commands::FORWARD_PASSES,
        model: IDENTITY,
        color: [1.0, 1.0, 1.0, 1.0],
        tint: commands::DrawTint::None,
        main_texture: 0,
        clip: None,
        flip_winding: false,
        raw_winding: false,
        properties: commands::ArenaRange::EMPTY,
    })
}

fn set_target_cmd(color: u64, depth: u64) -> Command {
    Command::SetTarget {
        color,
        depth,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    }
}

fn read_rt_pixel(renderer: &mut UnityRenderer, handle: u64, x: u32, y: u32) -> [u8; 4] {
    let bytes = renderer
        .read_texture(
            handle,
            0,
            0,
            [x as i32, y as i32, 1, 1],
            TextureReadOptions::default(),
        )
        .expect("read_texture");
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

fn read_screen_pixel(renderer: &mut UnityRenderer, x: u32, y: u32) -> [u8; 4] {
    let bytes = renderer
        .read_pixels(0, [x as i32, y as i32, 1, 1], false)
        .expect("read_pixels");
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

/// Converts a logical depth `z_01` (where `0.0` is near, `1.0` is far) into clip-space z
/// suitable for `vert(v) { o.pos = float4(v.vertex.xyz, 1.0); }` under the active device's
/// depth convention.
fn clip_z(renderer: &UnityRenderer, z_01: f32) -> f32 {
    let d = renderer.gpu.conventions.depth(z_01);
    if renderer.gpu.conventions.clip_depth_zero_to_one {
        d
    } else {
        d * 2.0 - 1.0
    }
}

#[test]
fn tile_opt_depth_discard_readonly_and_preservation_controls_pixel_exact() {
    let Some((mut renderer, _dir, _gpu_lock)) = tile_opt_renderer("depth") else {
        return;
    };
    let z_near = clip_z(&renderer, 0.2);
    let z_mid = clip_z(&renderer, 0.5);
    let z_far = clip_z(&renderer, 0.8);

    let mesh_full_near = 101;
    let mesh_full_mid = 102;
    let mesh_full_far = 103;
    let mesh_left_near = 104;
    renderer.apply(Upload::UploadMesh(
        mesh_full_near,
        quad_mesh(-1.0, 1.0, -1.0, 1.0, z_near),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_full_mid,
        quad_mesh(-1.0, 1.0, -1.0, 1.0, z_mid),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_full_far,
        quad_mesh(-1.0, 1.0, -1.0, 1.0, z_far),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_left_near,
        quad_mesh(-1.0, 0.0, -1.0, 1.0, z_near),
    ));

    let mat_red = 201;
    let mat_green = 202;
    let mat_blue = 203;
    let mat_overlay_green = 204;
    renderer.apply(Upload::UpdateMaterial(
        mat_red,
        color_material("Tests/TileOpaque", [1.0, 0.0, 0.0, 1.0]),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_green,
        color_material("Tests/TileOpaque", [0.0, 1.0, 0.0, 1.0]),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_blue,
        color_material("Tests/TileOpaque", [0.0, 0.0, 1.0, 1.0]),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_overlay_green,
        color_material("Tests/TileOverlayReadOnly", [0.0, 1.0, 0.0, 1.0]),
    ));

    // Warm up Frame 1 so the screen ring has a valid previous frame (so Frame 2's color-only blit
    // to screen does not need initial screen depth clear and can bind depth read-only).
    let mut b0 = CommandBatch::new();
    b0.push(begin_frame_cmd(16, 16));
    b0.push(set_target_cmd(0, 0));
    b0.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b0.push(Command::EndFrame);
    renderer.execute(b0);

    // --- 1A: Mid-frame released temp RT gets DepthPolicy::Discard & single queue.submit() ---
    let rt_temp = 301;
    let mat_blit_temp = 205;
    renderer.apply(Upload::UploadTexture(
        rt_temp,
        make_rt(16, 16, 24, 1, false),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_blit_temp,
        tex_material("Tests/TileBlitColor", "_MainTex", rt_temp),
    ));
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let submits_before = renderer.gpu.submit_count;

    let mut b1 = CommandBatch::new();
    b1.push(begin_frame_cmd(16, 16));
    b1.push(set_target_cmd(rt_temp, 0));
    b1.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    // Near red drawn first, then far green; depth test must keep red.
    b1.push(draw_cmd(mesh_full_near, mat_red));
    b1.push(draw_cmd(mesh_full_far, mat_green));
    // Blit temp RT to Screen.
    b1.push(set_target_cmd(0, 0));
    b1.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b1.push(draw_cmd(mesh_full_mid, mat_blit_temp));
    renderer.execute(b1);

    // Release temporary RT mid-frame (must NOT split queue.submit()).
    renderer.apply(Upload::ReleaseTexture(rt_temp));
    renderer.execute(end_frame_batch());

    assert_eq!(
        renderer.gpu.submit_count - submits_before,
        1,
        "releasing an unbound temporary RT mid-frame must not split queue.submit()"
    );
    assert!(
        renderer.gpu.tile_opt_stats.depth_store_discards >= 1,
        "released temporary RT pass should discard depth: {:?}",
        renderer.gpu.tile_opt_stats
    );
    assert!(
        renderer.gpu.tile_opt_stats.depth_read_only_passes >= 1,
        "ZWrite-Off color-only blit to screen should bind depth read-only: {:?}",
        renderer.gpu.tile_opt_stats
    );
    assert_eq!(
        read_screen_pixel(&mut renderer, 8, 8),
        [255, 0, 0, 255],
        "blitted screen pixel must reflect depth-tested near red quad"
    );

    // --- 1B: Intra-batch overwrite (Pass 2 clears same depth) discards Pass 1 depth ---
    let rt_persist = 302;
    renderer.apply(Upload::UploadTexture(
        rt_persist,
        make_rt(16, 16, 24, 1, false),
    ));
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b2 = CommandBatch::new();
    b2.push(begin_frame_cmd(16, 16));
    b2.push(set_target_cmd(rt_persist, 0));
    b2.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b2.push(draw_cmd(mesh_full_near, mat_red));
    // Full clear on same target starts Pass 2 with hardware LoadOp::Clear -> Pass 1 discards depth.
    b2.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b2.push(draw_cmd(mesh_full_far, mat_blue));
    b2.push(Command::EndFrame);
    renderer.execute(b2);
    assert!(
        renderer.gpu.tile_opt_stats.depth_store_discards >= 1,
        "Pass 1 whose depth is cleared by Pass 2 in the same batch should discard depth: {:?}",
        renderer.gpu.tile_opt_stats
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_persist, 8, 8),
        [0, 0, 255, 255]
    );

    // --- Control 1C: Sampling depth element (`_CameraDepthTexture` / DepthCopy) preserves depth ---
    let rt_depth_src = 303;
    let rt_depth_out = 304;
    let mat_sample_depth = 206;
    renderer.apply(Upload::UploadTexture(
        rt_depth_src,
        make_rt(16, 16, 24, 1, false),
    ));
    renderer.apply(Upload::UploadTexture(
        rt_depth_out,
        make_rt(16, 16, 0, 1, false),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_sample_depth,
        tex_material(
            "Tests/TileSampleDepth",
            "_DepthTex",
            rt_depth_src | handle::DEPTH_ELEMENT,
        ),
    ));
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b3 = CommandBatch::new();
    b3.push(begin_frame_cmd(16, 16));
    b3.push(set_target_cmd(rt_depth_src, 0));
    b3.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b3.push(draw_cmd(mesh_full_near, mat_red));
    // Sample rt_depth_src's depth into rt_depth_out, then immediately overwrite rt_depth_src's depth!
    b3.push(set_target_cmd(rt_depth_out, commands::NO_TEXTURE));
    b3.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b3.push(draw_cmd(mesh_full_mid, mat_sample_depth));
    b3.push(set_target_cmd(rt_depth_src, 0));
    b3.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b3.push(Command::EndFrame);
    renderer.execute(b3);

    let depth_px = read_rt_pixel(&mut renderer, rt_depth_out, 8, 8);
    let expected_depth_byte = (renderer.gpu.conventions.depth(0.2) * 255.0).round() as i32;
    assert!(
        (i32::from(depth_px[0]) - expected_depth_byte).abs() <= 2,
        "depth-sampled pixel must preserve z=0.2 ({expected_depth_byte}), got {depth_px:?}"
    );
    assert!(
        renderer.gpu.tile_opt_stats.depth_store_keeps >= 1,
        "depth pass read by DepthCopy before overwrite must keep StoreOp::Store"
    );

    // --- Control 1D: Read-only depth pass (ZWrite Off, LoadOp::Load) depth-tests accurately ---
    let rt_ro = 305;
    let rt_breaker = 306;
    renderer.apply(Upload::UploadTexture(rt_ro, make_rt(16, 16, 24, 1, false)));
    renderer.apply(Upload::UploadTexture(
        rt_breaker,
        make_rt(8, 8, 0, 1, false),
    ));
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b4 = CommandBatch::new();
    b4.push(begin_frame_cmd(16, 16));
    // Pass 1: draw near red quad on left half of rt_ro.
    b4.push(set_target_cmd(rt_ro, 0));
    b4.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b4.push(draw_cmd(mesh_left_near, mat_red));
    // Break pass with another target.
    b4.push(set_target_cmd(rt_breaker, commands::NO_TEXTURE));
    b4.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    // Pass 2: return to rt_ro with LoadOp::Load and ZWrite-Off green quad at mid depth.
    b4.push(set_target_cmd(rt_ro, 0));
    b4.push(draw_cmd(mesh_full_mid, mat_overlay_green));
    b4.push(Command::EndFrame);
    renderer.execute(b4);

    assert!(
        renderer.gpu.tile_opt_stats.depth_read_only_passes >= 1,
        "ZWrite-Off LoadOp::Load pass should use DepthPolicy::ReadOnly: {:?}",
        renderer.gpu.tile_opt_stats
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_ro, 4, 8),
        [255, 0, 0, 255],
        "read-only depth pass must keep near red quad on left half via depth test"
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_ro, 12, 8),
        [0, 255, 0, 255],
        "read-only depth pass must draw green quad on unobstructed right half"
    );

    // --- Control 1E: Cross-frame CameraClearFlags.Nothing on ScreenTarget preserves depth ---
    let mut f1 = CommandBatch::new();
    f1.push(begin_frame_cmd(16, 16));
    f1.push(set_target_cmd(0, 0));
    f1.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    f1.push(draw_cmd(mesh_left_near, mat_red));
    f1.push(Command::EndFrame);
    renderer.execute(f1);

    // Frame 2: CameraClearFlags.Nothing on Screen -> must see Frame 1's depth on left half!
    let mut f2 = CommandBatch::new();
    f2.push(begin_frame_cmd(16, 16));
    f2.push(set_target_cmd(0, 0));
    f2.push(draw_cmd(mesh_full_mid, mat_green));
    f2.push(Command::EndFrame);
    renderer.execute(f2);

    assert_eq!(
        read_screen_pixel(&mut renderer, 4, 8),
        [255, 0, 0, 255],
        "Frame 2 CameraClearFlags.Nothing must preserve Frame 1 screen depth on left half"
    );
    assert_eq!(
        read_screen_pixel(&mut renderer, 12, 8),
        [0, 255, 0, 255],
        "Frame 2 CameraClearFlags.Nothing must draw green on unobstructed right half"
    );
}

#[test]
fn tile_opt_msaa_store_discard_seed_and_controls_pixel_exact() {
    let Some((mut renderer, _dir, _gpu_lock)) = tile_opt_renderer("msaa") else {
        return;
    };
    let z_near = clip_z(&renderer, 0.2);
    let z_mid = clip_z(&renderer, 0.5);
    let mesh_left = 111;
    let mesh_right = 112;
    let mesh_full = 113;
    renderer.apply(Upload::UploadMesh(
        mesh_left,
        quad_mesh(-1.0, 0.0, -1.0, 1.0, z_near),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_right,
        quad_mesh(0.0, 1.0, -1.0, 1.0, z_near),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_full,
        quad_mesh(-1.0, 1.0, -1.0, 1.0, z_mid),
    ));

    let mat_red = 211;
    let mat_green = 212;
    renderer.apply(Upload::UpdateMaterial(
        mat_red,
        color_material("Tests/TileOpaque", [1.0, 0.0, 0.0, 1.0]),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_green,
        color_material("Tests/TileOpaque", [0.0, 1.0, 0.0, 1.0]),
    ));

    // --- 2A: Persistent 4x MSAA RT discards MSAA samples at EndFrame while resolving ---
    let rt_msaa = 311;
    renderer.apply(Upload::UploadTexture(
        rt_msaa,
        make_rt(16, 16, 24, 4, false),
    ));
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b1 = CommandBatch::new();
    b1.push(begin_frame_cmd(16, 16));
    b1.push(set_target_cmd(rt_msaa, 0));
    b1.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 1.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b1.push(draw_cmd(mesh_left, mat_red));
    b1.push(Command::EndFrame);
    renderer.execute(b1);

    assert_eq!(
        renderer.gpu.tile_opt_stats.msaa_store_discards, 1,
        "4x MSAA resolve pass at EndFrame must use StoreOp::Discard"
    );
    assert_eq!(renderer.gpu.tile_opt_stats.msaa_store_keeps, 0);
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_msaa, 4, 8),
        [255, 0, 0, 255]
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_msaa, 12, 8),
        [0, 0, 255, 255]
    );

    // --- 2B: Cross-frame LoadOp::Load on discarded MSAA RT seeds cleanly from resolved image ---
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b2 = CommandBatch::new();
    b2.push(begin_frame_cmd(16, 16));
    b2.push(set_target_cmd(rt_msaa, 0));
    b2.push(draw_cmd(mesh_right, mat_green));
    b2.push(Command::EndFrame);
    renderer.execute(b2);

    assert_eq!(
        renderer.gpu.tile_opt_stats.msaa_seed_passes, 1,
        "cross-frame LoadOp::Load on previously discarded MSAA RT must run msaa_seed_pass"
    );
    assert_eq!(renderer.gpu.tile_opt_stats.msaa_store_discards, 1);
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_msaa, 4, 8),
        [255, 0, 0, 255],
        "left half seeded from Frame 1's resolved image must remain red"
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_msaa, 12, 8),
        [0, 255, 0, 255],
        "right half drawn on Frame 2 must be green"
    );

    // --- Control 2C: Intra-frame 2-pass MSAA with LoadOp::Load preserves Pass 1 MSAA store ---
    let rt_other = 312;
    renderer.apply(Upload::UploadTexture(rt_other, make_rt(8, 8, 0, 1, false)));
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b3 = CommandBatch::new();
    b3.push(begin_frame_cmd(16, 16));
    b3.push(set_target_cmd(rt_msaa, 0));
    b3.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b3.push(draw_cmd(mesh_left, mat_red));
    // Switch away to force a second pass on rt_msaa.
    b3.push(set_target_cmd(rt_other, commands::NO_TEXTURE));
    b3.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b3.push(set_target_cmd(rt_msaa, 0));
    b3.push(draw_cmd(mesh_right, mat_green));
    b3.push(Command::EndFrame);
    renderer.execute(b3);

    assert_eq!(
        renderer.gpu.tile_opt_stats.msaa_store_keeps, 1,
        "Pass 1 of intra-frame 2-pass MSAA must keep StoreOp::Store for Pass 2 LoadOp::Load"
    );
    assert_eq!(
        renderer.gpu.tile_opt_stats.msaa_store_discards, 1,
        "Pass 2 of intra-frame 2-pass MSAA should discard MSAA at EndFrame"
    );
    assert_eq!(renderer.gpu.tile_opt_stats.msaa_seed_passes, 0);
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_msaa, 4, 8),
        [255, 0, 0, 255]
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_msaa, 12, 8),
        [0, 255, 0, 255]
    );

    // --- Control 2D: bind_ms == true MSAA RT must preserve StoreOp::Store ---
    let rt_bind_ms = 313;
    renderer.apply(Upload::UploadTexture(
        rt_bind_ms,
        make_rt(16, 16, 24, 4, true),
    ));
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b4 = CommandBatch::new();
    b4.push(begin_frame_cmd(16, 16));
    b4.push(set_target_cmd(rt_bind_ms, 0));
    b4.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [1.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b4.push(draw_cmd(mesh_full, mat_red));
    b4.push(Command::EndFrame);
    renderer.execute(b4);

    assert_eq!(
        renderer.gpu.tile_opt_stats.msaa_store_discards, 0,
        "bind_ms MSAA RT must never discard MSAA samples"
    );
    assert_eq!(renderer.gpu.tile_opt_stats.msaa_store_keeps, 1);

    // --- 2E: Mid-frame released 4x MSAA RT discards both MSAA color & depth in 1 submit ---
    let rt_temp_msaa = 314;
    let mat_blit = 213;
    renderer.apply(Upload::UploadTexture(
        rt_temp_msaa,
        make_rt(16, 16, 24, 4, false),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_blit,
        tex_material("Tests/TileBlitColor", "_MainTex", rt_temp_msaa),
    ));
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let submits_before = renderer.gpu.submit_count;
    let mut b5 = CommandBatch::new();
    b5.push(begin_frame_cmd(16, 16));
    b5.push(set_target_cmd(rt_temp_msaa, 0));
    b5.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b5.push(draw_cmd(mesh_full, mat_red));
    b5.push(set_target_cmd(0, 0));
    b5.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b5.push(draw_cmd(mesh_full, mat_blit));
    renderer.execute(b5);
    renderer.apply(Upload::ReleaseTexture(rt_temp_msaa));
    renderer.execute(end_frame_batch());

    assert_eq!(renderer.gpu.submit_count - submits_before, 1);
    assert_eq!(renderer.gpu.tile_opt_stats.msaa_store_discards, 1);
    assert_eq!(renderer.gpu.tile_opt_stats.depth_store_discards, 1);
    assert_eq!(read_screen_pixel(&mut renderer, 8, 8), [255, 0, 0, 255]);
}

#[test]
fn tile_opt_same_target_coalescing_camera_depth_clear_and_msaa_clear_fold_pixel_exact() {
    let Some((mut renderer, _dir, _gpu_lock)) = tile_opt_renderer("coalesce") else {
        return;
    };
    let z_near = clip_z(&renderer, 0.2);
    let z_mid = clip_z(&renderer, 0.5);
    let mesh_left = 121;
    let mesh_center = 122;
    renderer.apply(Upload::UploadMesh(
        mesh_left,
        quad_mesh(-1.0, 0.2, -1.0, 1.0, z_near),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_center,
        quad_mesh(-0.2, 0.6, -1.0, 1.0, z_mid),
    ));
    let mat_red = 221;
    let mat_green = 222;
    renderer.apply(Upload::UpdateMaterial(
        mat_red,
        color_material("Tests/TileOpaque", [1.0, 0.0, 0.0, 1.0]),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_green,
        color_material("Tests/TileOpaque", [0.0, 1.0, 0.0, 1.0]),
    ));

    // --- 3A + 3B: Redundant SetTarget(same) + CameraClearFlags.Depth stay in ONE RenderPass ---
    let rt = 321;
    renderer.apply(Upload::UploadTexture(rt, make_rt(20, 20, 24, 1, false)));
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let submits_before = renderer.gpu.submit_count;

    let mut b = CommandBatch::new();
    b.push(begin_frame_cmd(20, 20));
    // Camera 1: opaque draw on left+center at z=0.2, then redundant SetTarget(same) sub-passes.
    b.push(set_target_cmd(rt, 0));
    b.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 1.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b.push(draw_cmd(mesh_left, mat_red));
    b.push(set_target_cmd(rt, 0));
    b.push(draw_cmd(mesh_left, mat_red));
    // Camera 2: CameraClearFlags.Depth on same target -> clears depth in-pass, draws green at z=0.5
    // overlapping center (must appear in front of Camera 1's z=0.2 red quad while preserving left red!).
    b.push(set_target_cmd(rt, 0));
    b.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 7,
    });
    b.push(draw_cmd(mesh_center, mat_green));
    b.push(Command::EndFrame);
    renderer.execute(b);

    assert_eq!(renderer.gpu.submit_count - submits_before, 1);
    assert_eq!(
        renderer.gpu.tile_opt_stats.coalesced_same_target_sets, 2,
        "redundant SetTarget(same) calls must coalesce without splitting passes"
    );
    // Count only non-screen pass (EndFrame adds 1 screen pass because screen was untouched).
    assert_eq!(
        renderer.frame.frame_stats.render_passes, 2,
        "Camera 1 + sub-pass + Camera 2 Depth clear on rt must execute in 1 single render pass (plus 1 untouched screen pass)"
    );
    // Left-only (x=2, NDC -0.8): Camera 1 red preserved on-chip!
    assert_eq!(read_rt_pixel(&mut renderer, rt, 2, 10), [255, 0, 0, 255]);
    // Overlap center (x=10, NDC 0.0): Camera 2 green won because depth was cleared!
    assert_eq!(read_rt_pixel(&mut renderer, rt, 10, 10), [0, 255, 0, 255]);
    // Right-only (x=18, NDC 0.8): Camera 1 blue background preserved!
    assert_eq!(read_rt_pixel(&mut renderer, rt, 18, 10), [0, 0, 255, 255]);

    // --- 3C: Empty MSAA clear pass folds into matching MSAA draw pass ---
    let rt_msaa = 322;
    renderer.apply(Upload::UploadTexture(
        rt_msaa,
        make_rt(16, 16, 24, 4, false),
    ));
    let t_msaa = Arc::new(renderer.resolve_target(rt_msaa, 0, 0, 0).unwrap());
    let mut clear_p = renderer.new_pass(t_msaa.clone());
    clear_p.color_load = wgpu::LoadOp::Clear(wgpu::Color::RED);
    clear_p.depth_clear = Some((1.0, 0));
    let draw_p = renderer.new_pass(t_msaa);
    let mut ops = vec![Op::Pass(clear_p), Op::Pass(draw_p)];
    let folded = UnityRenderer::coalesce_empty_clear_passes(&mut ops);
    assert_eq!(
        folded, 1,
        "empty MSAA clear pass must fold into matching MSAA pass"
    );
    assert_eq!(ops.len(), 1);
    let Op::Pass(merged) = &ops[0] else {
        panic!("expected Op::Pass");
    };
    assert_eq!(merged.color_load, wgpu::LoadOp::Clear(wgpu::Color::RED));
    assert_eq!(merged.depth_clear, Some((1.0, 0)));
}

#[test]
fn tile_opt_skip_repeated_empty_shadow_cascades_and_noop_passes() {
    let Some((mut renderer, _dir, _gpu_lock)) = tile_opt_renderer("shadow") else {
        return;
    };
    let z_near = clip_z(&renderer, 0.3);
    let mesh_caster = 131;
    renderer.apply(Upload::UploadMesh(
        mesh_caster,
        quad_mesh(-1.0, 1.0, -1.0, 1.0, z_near),
    ));
    let mat_caster = 231;
    renderer.apply(Upload::UpdateMaterial(
        mat_caster,
        color_material("Tests/TileOpaque", [1.0, 1.0, 1.0, 1.0]),
    ));

    let shadow_0 = 331;
    let shadow_1 = 332;
    let rt_read = 333;
    let mat_sample_s0 = 232;
    renderer.apply(Upload::UploadTexture(shadow_0, make_depth_only_rt(16, 16)));
    renderer.apply(Upload::UploadTexture(shadow_1, make_depth_only_rt(16, 16)));
    renderer.apply(Upload::UploadTexture(rt_read, make_rt(16, 16, 0, 1, false)));
    renderer.apply(Upload::UpdateMaterial(
        mat_sample_s0,
        tex_material(
            "Tests/TileSampleDepth",
            "_DepthTex",
            shadow_0 | handle::DEPTH_ELEMENT,
        ),
    ));

    // Frame 1: shadow_0 empty clear (runs once), shadow_1 has 1 caster, screen has a 0x0 viewport
    // no-op pass (dropped).
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut f1 = CommandBatch::new();
    f1.push(begin_frame_cmd(16, 16));
    f1.push(set_target_cmd(shadow_0, 0));
    f1.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    f1.push(set_target_cmd(shadow_1, 0));
    f1.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    f1.push(draw_cmd(mesh_caster, mat_caster));
    // Draw and clear with a zero-area viewport on rt_read: zero-area draw is skipped before
    // opening a pass, and zero-area in-pass clear creates a no-op pass dropped by `is_noop_empty_pass`.
    f1.push(set_target_cmd(rt_read, commands::NO_TEXTURE));
    f1.push(Command::Viewport([0.0, 0.0, 0.0, 0.0]));
    f1.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [1.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    f1.push(draw_cmd(mesh_caster, mat_caster));
    f1.push(Command::EndFrame);
    renderer.execute(f1);

    assert_eq!(renderer.gpu.tile_opt_stats.skipped_empty_shadow_passes, 0);
    assert!(
        renderer.gpu.tile_opt_stats.dropped_noop_passes >= 1,
        "pass containing only zero-area viewport draws should be dropped as no-op"
    );
    assert_eq!(renderer.frame.frame_stats.shadow_passes, 2);

    // Frame 2: both shadow cascades empty. shadow_0 is already clean -> skipped; shadow_1 was
    // dirtied on Frame 1 -> cleared once.
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut f2 = CommandBatch::new();
    f2.push(begin_frame_cmd(16, 16));
    f2.push(set_target_cmd(shadow_0, 0));
    f2.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    f2.push(set_target_cmd(shadow_1, 0));
    f2.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    f2.push(Command::EndFrame);
    renderer.execute(f2);

    assert_eq!(renderer.gpu.tile_opt_stats.skipped_empty_shadow_passes, 1);
    assert_eq!(renderer.frame.frame_stats.shadow_passes, 1);

    // Frame 3: both shadow cascades still empty -> BOTH skipped (0 shadow passes opened!).
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut f3 = CommandBatch::new();
    f3.push(begin_frame_cmd(16, 16));
    f3.push(set_target_cmd(shadow_0, 0));
    f3.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    f3.push(set_target_cmd(shadow_1, 0));
    f3.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    f3.push(Command::EndFrame);
    renderer.execute(f3);

    assert_eq!(renderer.gpu.tile_opt_stats.skipped_empty_shadow_passes, 2);
    assert_eq!(renderer.frame.frame_stats.shadow_passes, 0);

    // Frame 4: caster draws into shadow_0 at z=0.3 -> invalidates shadow_0 clean state.
    let mut f4 = CommandBatch::new();
    f4.push(begin_frame_cmd(16, 16));
    f4.push(set_target_cmd(shadow_0, 0));
    f4.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    f4.push(draw_cmd(mesh_caster, mat_caster));
    f4.push(Command::EndFrame);
    renderer.execute(f4);

    // Frame 5: shadow_0 cleared with 0 casters -> MUST NOT skip (must restore far plane!),
    // verified by sampling shadow_0 depth into rt_read.
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut f5 = CommandBatch::new();
    f5.push(begin_frame_cmd(16, 16));
    f5.push(set_target_cmd(shadow_0, 0));
    f5.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    f5.push(set_target_cmd(rt_read, commands::NO_TEXTURE));
    f5.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    f5.push(draw_cmd(mesh_caster, mat_sample_s0));
    f5.push(Command::EndFrame);
    renderer.execute(f5);

    assert_eq!(
        renderer.gpu.tile_opt_stats.skipped_empty_shadow_passes, 0,
        "shadow_0 dirtied by Frame 4 caster must re-clear on Frame 5"
    );
    let px = read_rt_pixel(&mut renderer, rt_read, 8, 8);
    let expected_far = (renderer.gpu.conventions.depth(1.0) * 255.0).round() as i32;
    assert!(
        (i32::from(px[0]) - expected_far).abs() <= 2,
        "re-cleared shadow_0 must read far plane ({expected_far}), got {px:?}"
    );
}

#[test]
fn tile_opt_pass_state_cache_dedup_and_struct_size_guards() {
    // Structural zero-alloc and cache-footprint guards.
    assert!(
        size_of::<PlannedDraw>() <= 184,
        "PlannedDraw grew to {} bytes (limit 184B)",
        size_of::<PlannedDraw>()
    );
    assert!(
        size_of::<PassItem>() <= 184,
        "PassItem grew to {} bytes (limit 184B)",
        size_of::<PassItem>()
    );

    let Some((mut renderer, _dir, _gpu_lock)) = tile_opt_renderer("statecache") else {
        return;
    };
    let z = clip_z(&renderer, 0.5);
    let mesh = 141;
    let mat = 241;
    let rt = 341;
    renderer.apply(Upload::UploadMesh(mesh, quad_mesh(-1.0, 1.0, -1.0, 1.0, z)));
    renderer.apply(Upload::UpdateMaterial(
        mat,
        color_material("Tests/TileOpaque", [0.25, 0.5, 0.75, 1.0]),
    ));
    renderer.apply(Upload::UploadTexture(rt, make_rt(16, 16, 24, 1, false)));

    // Warm up SRP cache on Frame 1.
    let mut warm = CommandBatch::new();
    warm.push(begin_frame_cmd(16, 16));
    warm.push(set_target_cmd(rt, 0));
    warm.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    warm.push(draw_cmd(mesh, mat));
    warm.push(Command::EndFrame);
    renderer.execute(warm);

    // Measure 20 identical consecutive draws in one render pass.
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b = CommandBatch::new();
    b.push(begin_frame_cmd(16, 16));
    b.push(set_target_cmd(rt, 0));
    b.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    for _ in 0..20 {
        b.push(draw_cmd(mesh, mat));
    }
    b.push(Command::EndFrame);
    renderer.execute(b);

    let s = renderer.gpu.tile_opt_stats;
    assert_eq!(
        s.state_pipeline_sets, 1,
        "20 identical draws should bind pipeline once: {s:?}"
    );
    assert_eq!(
        s.state_pipeline_skips, 19,
        "19 redundant pipeline binds skipped: {s:?}"
    );
    assert_eq!(s.state_ib_sets, 1, "index buffer bound once: {s:?}");
    assert_eq!(
        s.state_ib_skips, 19,
        "19 redundant index buffer binds skipped: {s:?}"
    );
    assert!(
        s.state_vb_skips >= 19,
        "vertex buffers deduplicated across 19 draws: {s:?}"
    );
    assert_eq!(
        s.state_viewport_sets, 0,
        "pre-seeded WebGPU initial viewport [0,0,W,H] requires 0 set_viewport calls: {s:?}"
    );
    assert_eq!(s.state_viewport_skips, 20);
    assert_eq!(
        s.state_scissor_sets, 0,
        "pre-seeded WebGPU initial scissor [0,0,W,H] requires 0 set_scissor_rect calls: {s:?}"
    );
    assert_eq!(s.state_scissor_skips, 20);
    assert_eq!(
        s.state_stencil_sets, 0,
        "pre-seeded WebGPU initial stencil 0 requires 0 set_stencil_reference calls: {s:?}"
    );
    assert_eq!(s.state_stencil_skips, 20);
    assert!(
        s.state_bg_skips >= 19,
        "bind groups deduplicated across 19 draws: {s:?}"
    );

    // Control: alternating between two different shader programs (`TileOpaque` and
    // `TileOverlayReadOnly`) inside one render pass must re-bind compatible groups cleanly.
    let mat_alt = 242;
    renderer.apply(Upload::UpdateMaterial(
        mat_alt,
        color_material("Tests/TileOverlayReadOnly", [0.0, 1.0, 0.0, 1.0]),
    ));
    let mut b_alt = CommandBatch::new();
    b_alt.push(begin_frame_cmd(16, 16));
    b_alt.push(set_target_cmd(rt, 0));
    b_alt.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b_alt.push(draw_cmd(mesh, mat));
    b_alt.push(draw_cmd(mesh, mat_alt));
    b_alt.push(draw_cmd(mesh, mat));
    b_alt.push(draw_cmd(mesh, mat_alt));
    b_alt.push(Command::EndFrame);
    renderer.execute(b_alt);
    assert_eq!(read_rt_pixel(&mut renderer, rt, 8, 8), [0, 255, 0, 255]);
}

#[test]
fn msaa_discarded_survives_inplace_upload_texture_reuse() {
    let Some((mut renderer, _dir, _gpu)) = tile_opt_renderer("msaa-inplace-reuse") else {
        return;
    };
    let rt = 260;
    let mesh_left = 261;
    let mesh_right = 262;
    let mat_red = 263;
    let mat_blue = 264;

    let mut rt_desc = make_rt(16, 16, 24, 4, false);
    renderer.apply(Upload::UploadTexture(rt, rt_desc.clone()));
    renderer.apply(Upload::UploadMesh(
        mesh_left,
        quad_mesh(-1.0, 0.0, -1.0, 1.0, 0.5),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_right,
        quad_mesh(0.0, 1.0, -1.0, 1.0, 0.5),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_red,
        color_material("Tests/TileOpaque", [1.0, 0.0, 0.0, 1.0]),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_blue,
        color_material("Tests/TileOpaque", [0.0, 0.0, 1.0, 1.0]),
    ));

    // Frame 1: draw red on left half into MSAA RT -> EndFrame discards MSAA tile and records
    // `discarded_msaa`.
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut f1 = CommandBatch::new();
    f1.push(begin_frame_cmd(16, 16));
    f1.push(set_target_cmd(rt, 0));
    f1.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    f1.push(draw_cmd(mesh_left, mat_red));
    f1.push(Command::EndFrame);
    renderer.execute(f1);
    assert_eq!(renderer.gpu.tile_opt_stats.msaa_store_discards, 1);
    assert_eq!(renderer.targets.discarded_msaa.len(), 1);

    // Between frames: in-place UploadTexture update (e.g. wrap/filter metadata update) reuses the
    // exact same `GpuTexture::msaa` allocation; `discarded_msaa` MUST remain set!
    rt_desc.wrap_u = 0; // Repeat (metadata change only, reuses GPU storage)
    renderer.apply(Upload::UploadTexture(rt, rt_desc));
    assert_eq!(
        renderer.targets.discarded_msaa.len(),
        1,
        "in-place UploadTexture reuse must preserve discarded_msaa flag"
    );

    // Frame 2: LoadOp::Load overlay draw on right half MUST seed the MSAA buffer from Frame 1's
    // resolved image so left half stays red and right half becomes blue.
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut f2 = CommandBatch::new();
    f2.push(begin_frame_cmd(16, 16));
    f2.push(set_target_cmd(rt, 0));
    f2.push(draw_cmd(mesh_right, mat_blue));
    f2.push(Command::EndFrame);
    renderer.execute(f2);
    assert_eq!(
        renderer.gpu.tile_opt_stats.msaa_seed_passes, 1,
        "LoadOp::Load after in-place UploadTexture reuse must seed discarded MSAA"
    );
    assert_eq!(read_rt_pixel(&mut renderer, rt, 4, 8), [255, 0, 0, 255]);
    assert_eq!(read_rt_pixel(&mut renderer, rt, 12, 8), [0, 0, 255, 255]);
}

#[test]
fn coalesce_empty_clear_preserves_uncleared_auto_mips_and_msaa_resolve() {
    let Some((mut renderer, _dir, _gpu)) = tile_opt_renderer("coalesce-side-effects") else {
        return;
    };
    let rt_a = 270;
    let rt_b = 271;
    let rt_msaa = 272;

    let mut desc_a = make_rt(16, 16, 24, 1, false);
    desc_a.mip_count = 5;
    desc_a.auto_generate_mips = true;
    renderer.apply(Upload::UploadTexture(rt_a, desc_a));
    renderer.apply(Upload::UploadTexture(rt_b, make_rt(16, 16, 24, 1, false)));
    renderer.apply(Upload::UploadTexture(
        rt_msaa,
        make_rt(16, 16, 24, 4, false),
    ));

    let t_a = Arc::new(renderer.resolve_target(rt_a, rt_a, 0, 0).unwrap());
    let t_b_with_a_depth = Arc::new(renderer.resolve_target(rt_b, rt_a, 0, 0).unwrap());
    let t_msaa_with_a_depth = Arc::new(renderer.resolve_target(rt_msaa, rt_a, 0, 0).unwrap());
    assert!(t_a.auto_mips);
    assert!(t_msaa_with_a_depth.resolve.is_some());

    // Case 1: Empty depth-only clear on `t_a` (`auto_mips = true`, `color_load = Load`) followed
    // by a pass on `t_b` sharing `t_a`'s depth must NOT fold/drop `t_a`'s mipgen pass, and an
    // earlier color clear of `t_a` must not leapfrog past it.
    let mut clear_a_color = renderer.new_pass(t_a.clone());
    clear_a_color.color_load = wgpu::LoadOp::Clear(wgpu::Color::RED);
    let mut clear_depth_on_auto_mips = renderer.new_pass(t_a.clone());
    clear_depth_on_auto_mips.depth_clear = Some((1.0, 0));
    let draw_b = renderer.new_pass(t_b_with_a_depth.clone());
    let mut ops = vec![
        Op::Pass(clear_a_color),
        Op::Pass(clear_depth_on_auto_mips),
        Op::Pass(draw_b),
    ];
    let folded = UnityRenderer::coalesce_empty_clear_passes(&mut ops);
    assert_eq!(folded, 0, "auto_mips empty pass must not be folded/dropped");
    assert_eq!(ops.len(), 3);

    // Case 2: Empty depth-only clear on MSAA target (`resolve.is_some()`, `color_load = Load`)
    // followed by a pass on `t_b` sharing depth must NOT drop the MSAA resolve pass.
    let mut clear_depth_on_msaa = renderer.new_pass(t_msaa_with_a_depth.clone());
    clear_depth_on_msaa.depth_clear = Some((1.0, 0));
    let draw_b2 = renderer.new_pass(t_b_with_a_depth);
    let mut ops_msaa = vec![Op::Pass(clear_depth_on_msaa), Op::Pass(draw_b2)];
    let folded_msaa = UnityRenderer::coalesce_empty_clear_passes(&mut ops_msaa);
    assert_eq!(
        folded_msaa, 0,
        "uncleared MSAA resolve pass must not be folded/dropped"
    );
    assert_eq!(ops_msaa.len(), 2);
}

#[test]
fn in_pass_partial_depth_clear_preserves_color_and_restores_scissor_state() {
    let Some((mut renderer, _dir, _gpu)) = tile_opt_renderer("inpass-depth-clear") else {
        return;
    };
    let rt = 280;
    let mesh_near = 281;
    let mesh_far_right = 282;
    let mat_red = 283;
    let mat_green = 284;
    let mat_blue_stencil7 = 285;

    renderer.apply(Upload::UploadTexture(rt, make_rt(16, 16, 24, 1, false)));
    let z_near = clip_z(&renderer, 0.2);
    let z_far = clip_z(&renderer, 0.8);
    // Near quad covers the full RT at logical depth 0.2.
    renderer.apply(Upload::UploadMesh(
        mesh_near,
        quad_mesh(-1.0, 1.0, -1.0, 1.0, z_near),
    ));
    // Far quad covers only the right half at logical depth 0.8 (passes ZTest LEqual AND
    // Stencil Eq 7 ONLY if the in-pass clear reset both depth and stencil across the full
    // viewport outside the earlier left-half scissor rect).
    renderer.apply(Upload::UploadMesh(
        mesh_far_right,
        quad_mesh(0.0, 1.0, -1.0, 1.0, z_far),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_red,
        color_material("Tests/TileOpaque", [1.0, 0.0, 0.0, 1.0]),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_green,
        color_material("Tests/TileOpaque", [0.0, 1.0, 0.0, 1.0]),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_blue_stencil7,
        color_material("Tests/TileStencilEq7", [0.0, 0.0, 1.0, 1.0]),
    ));

    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b = CommandBatch::new();
    b.push(begin_frame_cmd(16, 16));
    b.push(set_target_cmd(rt, 0));
    b.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH | commands::clear::STENCIL,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    // Draw near red quad across the full RT (z = 0.2).
    b.push(draw_cmd(mesh_near, mat_red));
    // Restrict viewport/scissor to left half [0..8, 0..16] and draw green.
    b.push(Command::Viewport([0.0, 0.0, 8.0, 16.0]));
    b.push(draw_cmd(mesh_near, mat_green));
    // Restore full viewport, issue redundant SetTarget(same) + partial DEPTH|STENCIL clear
    // (CameraClearFlags.Depth) in the SAME render pass with stencil = 7.
    b.push(set_target_cmd(rt, 0));
    b.push(Command::Viewport([0.0, 0.0, 16.0, 16.0]));
    b.push(Command::Clear {
        flags: commands::clear::DEPTH | commands::clear::STENCIL,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 7,
    });
    // Draw far blue quad (z = 0.8) with `Stencil { Ref 7 Comp Equal }` on the right half.
    b.push(draw_cmd(mesh_far_right, mat_blue_stencil7));
    b.push(Command::EndFrame);
    renderer.execute(b);

    assert!(
        renderer.gpu.tile_opt_stats.coalesced_same_target_sets >= 1,
        "redundant SetTarget before partial depth clear should coalesce into the open pass"
    );
    // Left half preserved green from before the partial depth clear; right half received blue
    // (proving both depth and stencil=7 were cleared across the full viewport).
    assert_eq!(read_rt_pixel(&mut renderer, rt, 4, 8), [0, 255, 0, 255]);
    assert_eq!(read_rt_pixel(&mut renderer, rt, 12, 8), [0, 0, 255, 255]);
}

#[test]
fn reverse_policy_analysis_handles_depth_blit_mrt_msaa_and_clears_scratch() {
    use super::encode::{DepthPolicy, PassAttachmentPolicy};

    let Some((mut renderer, _dir, _gpu)) = tile_opt_renderer("reverse-policy") else {
        return;
    };
    let rt_d16_a = 290;
    let rt_d16_b = 291;
    let rt_msaa = 292;
    let mut d16 = make_rt(16, 16, 16, 1, false);
    d16.depth_bits = 16;
    renderer.apply(Upload::UploadTexture(rt_d16_a, d16.clone()));
    renderer.apply(Upload::UploadTexture(rt_d16_b, d16));
    renderer.apply(Upload::UploadTexture(
        rt_msaa,
        make_rt(16, 16, 24, 4, false),
    ));

    let t_a = Arc::new(renderer.resolve_target(rt_d16_a, rt_d16_a, 0, 0).unwrap());
    let t_b = Arc::new(renderer.resolve_target(rt_d16_b, rt_d16_b, 0, 0).unwrap());
    let t_msaa = Arc::new(renderer.resolve_target(rt_msaa, rt_msaa, 0, 0).unwrap());
    let depth_a = t_a.depth.clone().unwrap();
    let depth_b = t_b.depth.clone().unwrap();
    let depth_fmt = t_a.depth_format.unwrap();

    // Case 1: DepthBlit self-copy (`source == destination`) must prevent Discard on pass 0,
    // while a non-stencil DepthBlit from a different source (`depth_b -> depth_a`) allows Discard.
    let mut p0 = renderer.new_pass(t_a.clone());
    p0.writes_depth = true;
    let self_blit = Op::DepthBlit(DepthBlit {
        #[cfg(target_os = "linux")]
        native: None,
        #[cfg(target_os = "linux")]
        native_after: None,
        resolve_sample: 0,
        group: None,
        source: depth_a.clone(),
        source_samples: 1,
        destination: depth_a.clone(),
        format: depth_fmt,
        samples: 1,
        flip: false,
    });
    let mut p2 = renderer.new_pass(t_a.clone());
    p2.writes_depth = true;
    let overwrite_blit = Op::DepthBlit(DepthBlit {
        #[cfg(target_os = "linux")]
        native: None,
        #[cfg(target_os = "linux")]
        native_after: None,
        resolve_sample: 0,
        group: None,
        source: depth_b,
        source_samples: 1,
        destination: depth_a,
        format: depth_fmt,
        samples: 1,
        flip: false,
    });
    let ops = vec![Op::Pass(p0), self_blit, Op::Pass(p2), overwrite_blit];
    let mut policies = vec![PassAttachmentPolicy::default(); ops.len()];
    let empty = HashSet::default();
    UnityRenderer::analyze_attachment_policies(
        &ops,
        false,
        &empty,
        &empty,
        &empty,
        &mut renderer.batch.policy_depth_next,
        &mut renderer.batch.policy_msaa_next,
        &mut policies,
    );
    assert_eq!(
        policies[0].depth,
        DepthPolicy::Store,
        "self DepthBlit reads source before overwriting destination"
    );
    if !depth_fmt.has_stencil_aspect() {
        assert_eq!(
            policies[2].depth,
            DepthPolicy::Discard,
            "non-stencil DepthBlit from another source overwrites destination depth"
        );
    }
    assert!(
        renderer.batch.policy_depth_next.is_empty(),
        "depth scratch map must release GPU handles on return"
    );
    assert!(
        renderer.batch.policy_msaa_next.is_empty(),
        "MSAA scratch map must release GPU handles on return"
    );

    // Case 2: MRT pass referencing the same MSAA texture in slot 0 (Clear) and extra slot 0 (Load)
    // must treat that texture as read (blocking MSAA Discard on the preceding pass).
    let mut mrt_target = (*t_msaa).clone();
    mrt_target.extra.push(ExtraColor {
        color: t_msaa.color.clone().unwrap(),
        depth_slice: t_msaa.depth_slice,
        resolve: t_msaa.resolve.clone(),
        format: t_msaa.format.unwrap(),
        alpha_one: false,
        texture: t_msaa.texture.clone(),
        auto_mips: false,
        defer_mips: None,
        packed: 0,
        native_packed: wgpu::MetalPackedFormat::None,
        color_bind_ms: false,
        color_plugin_shared: false,
    });
    let mut msaa_p0 = renderer.new_pass(t_msaa.clone());
    msaa_p0.color_load = wgpu::LoadOp::Clear(wgpu::Color::RED);
    let mut msaa_p1_mixed = renderer.new_pass(Arc::new(mrt_target));
    msaa_p1_mixed.color_load = wgpu::LoadOp::Clear(wgpu::Color::GREEN);
    msaa_p1_mixed.extra_color_loads = ExtraColorLoads::fill(wgpu::LoadOp::Load, 1);
    let mut msaa_p2_clear = renderer.new_pass(t_msaa);
    msaa_p2_clear.color_load = wgpu::LoadOp::Clear(wgpu::Color::BLUE);

    let ops_msaa = vec![
        Op::Pass(msaa_p0),
        Op::Pass(msaa_p1_mixed),
        Op::Pass(msaa_p2_clear),
    ];
    let mut policies_msaa = vec![PassAttachmentPolicy::default(); ops_msaa.len()];
    UnityRenderer::analyze_attachment_policies(
        &ops_msaa,
        false,
        &empty,
        &empty,
        &empty,
        &mut renderer.batch.policy_depth_next,
        &mut renderer.batch.policy_msaa_next,
        &mut policies_msaa,
    );
    assert_eq!(
        policies_msaa[0].msaa_discard_mask & 1,
        0,
        "mixed Clear+Load on same MSAA texture in later MRT pass must prevent Discard"
    );
    assert_ne!(
        policies_msaa[1].msaa_discard_mask & 1,
        0,
        "subsequent clean Clear on same MSAA view allows Discard"
    );
    assert!(renderer.batch.policy_msaa_next.is_empty());
}

#[test]
fn pass_state_cache_dynamic_offsets_pass_boundary_and_clear_transitions_pixel_exact() {
    let Some((mut renderer, _dir, _gpu_lock)) = tile_opt_renderer("statecache-controls") else {
        return;
    };
    let z = clip_z(&renderer, 0.5);
    let mesh_left = 401;
    let mesh_right = 402;
    let mat_shared = 411;
    let rt_a = 421;
    let rt_b = 422;
    let rt_c = 423;

    renderer.apply(Upload::UploadMesh(
        mesh_left,
        quad_mesh(-1.0, 0.0, -1.0, 1.0, z),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_right,
        quad_mesh(0.0, 1.0, -1.0, 1.0, z),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_shared,
        color_material("Tests/TileOpaque", [1.0, 1.0, 1.0, 1.0]),
    ));
    renderer.apply(Upload::UploadTexture(rt_a, make_rt(16, 16, 24, 1, false)));
    renderer.apply(Upload::UploadTexture(rt_b, make_rt(16, 16, 24, 1, false)));
    renderer.apply(Upload::UploadTexture(rt_c, make_rt(16, 16, 24, 1, false)));

    // --- Control A: Same BindGroup 0 with DIFFERING dynamic offsets must NOT be elided ---
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b_dyn = CommandBatch::new();
    b_dyn.push(begin_frame_cmd(16, 16));
    b_dyn.push(set_target_cmd(rt_a, 0));
    b_dyn.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    let red_props = b_dyn.push_properties([(
        PropName::intern("_Color"),
        owned::PropertyValue::Vector([1.0, 0.0, 0.0, 1.0]),
    )]);
    let green_props = b_dyn.push_properties([(
        PropName::intern("_Color"),
        owned::PropertyValue::Vector([0.0, 1.0, 0.0, 1.0]),
    )]);
    b_dyn.push(Command::Draw(commands::Draw {
        properties: red_props,
        ..match draw_cmd(mesh_left, mat_shared) {
            Command::Draw(d) => d,
            _ => unreachable!(),
        }
    }));
    b_dyn.push(Command::Draw(commands::Draw {
        properties: green_props,
        ..match draw_cmd(mesh_right, mat_shared) {
            Command::Draw(d) => d,
            _ => unreachable!(),
        }
    }));
    b_dyn.push(Command::EndFrame);
    renderer.execute(b_dyn);

    let s_dyn = renderer.gpu.tile_opt_stats;
    assert_eq!(s_dyn.state_pipeline_sets, 1);
    assert_eq!(s_dyn.state_pipeline_skips, 1);
    assert!(
        s_dyn.state_bg_sets >= 2,
        "differing dynamic offsets on the same BindGroup must emit set_bind_group for each draw: {s_dyn:?}"
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_a, 4, 8),
        [255, 0, 0, 255],
        "left draw must reflect first dynamic offset (red)"
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_a, 12, 8),
        [0, 255, 0, 255],
        "right draw must reflect second dynamic offset (green)"
    );

    // --- Control B: New RenderPass boundary MUST reset tracked state cache ---
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b_passes = CommandBatch::new();
    b_passes.push(begin_frame_cmd(16, 16));
    b_passes.push(set_target_cmd(rt_a, 0));
    b_passes.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b_passes.push(draw_cmd(mesh_left, mat_shared));
    b_passes.push(set_target_cmd(rt_b, 0));
    b_passes.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b_passes.push(draw_cmd(mesh_left, mat_shared));
    b_passes.push(Command::EndFrame);
    renderer.execute(b_passes);

    let s_passes = renderer.gpu.tile_opt_stats;
    assert_eq!(
        s_passes.state_pipeline_sets, 2,
        "new RenderPass must reset pipeline cache: {s_passes:?}"
    );
    assert_eq!(
        s_passes.state_ib_sets, 2,
        "new RenderPass must reset index buffer cache: {s_passes:?}"
    );
    assert!(
        s_passes.state_vb_sets >= 2,
        "new RenderPass must reset vertex buffer cache: {s_passes:?}"
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_a, 4, 8),
        [255, 255, 255, 255]
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_b, 4, 8),
        [255, 255, 255, 255]
    );

    // --- Control C: In-pass PassItem::Clear dedup, differing offsets, and Clear <-> Draw ---
    renderer.gpu.tile_opt_stats = TileOptStats::default();
    let mut b_clear = CommandBatch::new();
    b_clear.push(begin_frame_cmd(16, 16));
    b_clear.push(set_target_cmd(rt_c, 0));
    b_clear.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    // Draw initial red quad on left half.
    let red_c = b_clear.push_properties([(
        PropName::intern("_Color"),
        owned::PropertyValue::Vector([1.0, 0.0, 0.0, 1.0]),
    )]);
    b_clear.push(Command::Draw(commands::Draw {
        properties: red_c,
        ..match draw_cmd(mesh_left, mat_shared) {
            Command::Draw(d) => d,
            _ => unreachable!(),
        }
    }));
    // Issue two consecutive identical partial-viewport clears on left half [0..8, 0..16] (yellow),
    // then a third partial clear on left half with a DIFFERENT color (blue -> different dynamic offset).
    b_clear.push(Command::Viewport([0.0, 0.0, 8.0, 16.0]));
    b_clear.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [1.0, 1.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b_clear.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [1.0, 1.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b_clear.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [0.0, 0.0, 1.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    // Restore full viewport and draw green quad on right half (Clear -> Draw transition must
    // rebind draw pipeline and draw bind group 0 cleanly!).
    b_clear.push(Command::Viewport([0.0, 0.0, 16.0, 16.0]));
    let green_c = b_clear.push_properties([(
        PropName::intern("_Color"),
        owned::PropertyValue::Vector([0.0, 1.0, 0.0, 1.0]),
    )]);
    b_clear.push(Command::Draw(commands::Draw {
        properties: green_c,
        ..match draw_cmd(mesh_right, mat_shared) {
            Command::Draw(d) => d,
            _ => unreachable!(),
        }
    }));
    b_clear.push(Command::EndFrame);
    renderer.execute(b_clear);

    let s_clear = renderer.gpu.tile_opt_stats;
    assert!(
        s_clear.state_pipeline_skips >= 2,
        "consecutive PassItem::Clear items must skip redundant clear set_pipeline calls: {s_clear:?}"
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_c, 4, 8),
        [0, 0, 255, 255],
        "left half must reflect third clear's differing dynamic offset (blue)"
    );
    assert_eq!(
        read_rt_pixel(&mut renderer, rt_c, 12, 8),
        [0, 255, 0, 255],
        "right half must reflect Clear -> Draw pipeline & bind group rebind (green)"
    );
}
