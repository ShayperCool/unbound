//! Headless GPU pixel-readback regression test verifying vertical orientation of packed `.utex`
//! cubemaps (uncompressed RGBA8 via `pack_utex_for_gpu` / `pack_utex_into_gpu`, plus ETC2 and ASTC
//! block-compressed `.utex`) when sampled through `textureSample(texture_cube<f32>, ...)` on a
//! real `wgpu` device.

#![cfg(feature = "desktop")]

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use std::path::Path;

use unbound_assets::texture::{
    TextureFormat, TextureSettings, TextureShape, compress_astc_rgba, compress_etc2_rgb8,
    flip_rows, import_texture,
};
use unbound_bundle::utex::{self, UtexDimension, UtexFormat};
use unbound_mobile_runtime::assets::{
    pack_utex_for_gpu, pack_utex_into_gpu, utex_to_protocol_format,
};
use unbound_render::protocol::owned;
use unbound_render::resources::upload_texture;

fn block_on<F: Future>(fut: F) -> F::Output {
    fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    fn noop(_: *const ()) {}
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        match Pin::as_mut(&mut fut).poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn create_headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        flags: wgpu::InstanceFlags::empty(),
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        display: None,
        backend_options: wgpu::BackendOptions::default(),
    });
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .ok()?;
    let features = adapter.features()
        & (wgpu::Features::TEXTURE_COMPRESSION_ETC2 | wgpu::Features::TEXTURE_COMPRESSION_ASTC);
    block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("cubemap_orientation_readback"),
        required_features: features,
        required_limits: adapter.limits(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        trace: wgpu::Trace::Off,
    }))
    .ok()
}

/// Builds a 2:1 LatLong PNG (`64x32`) with vertically asymmetric hemispheres and distinct poles:
/// - Upper hemisphere (`v` top band, `y in 0..8`, `+Y` pole): bright yellow `[240, 240, 20]`
/// - Upper mid-band (`y in 8..16`, `+Y` side slopes): bright red `[240, 20, 20]`
/// - Lower mid-band (`y in 16..24`, `-Y` side slopes): bright blue `[20, 20, 240]`
/// - Lower hemisphere (`y in 24..32`, `-Y` pole): bright cyan `[20, 240, 240]`
fn encode_asymmetric_latlong_png() -> Vec<u8> {
    let mut img = image::RgbaImage::new(64, 32);
    for y in 0..32 {
        let color = if y < 8 {
            [240, 240, 20, 255]
        } else if y < 16 {
            [240, 20, 20, 255]
        } else if y < 24 {
            [20, 20, 240, 255]
        } else {
            [20, 240, 240, 255]
        };
        for x in 0..64 {
            img.put_pixel(x, y, image::Rgba(color));
        }
    }
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}

/// Samples a `GpuTexture` cubemap at 10 probe directions on the GPU and returns 10 RGBA8 pixels:
/// `0..4`: upper mid-slope on `+X, -X, +Z, -Z` (`y = +0.45`) -> expected red `[240, 20, 20]`
/// `4..8`: lower mid-slope on `+X, -X, +Z, -Z` (`y = -0.45`) -> expected blue `[20, 20, 240]`
/// `8`: `+Y` pole `(0, 1, 0)` -> expected yellow `[240, 240, 20]`
/// `9`: `-Y` pole `(0, -1, 0)` -> expected cyan `[20, 240, 240]`
fn sample_cubemap_directions_on_gpu(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    cube_view: &wgpu::TextureView,
) -> [[u8; 4]; 10] {
    // 64x1 target satisfies wgpu's 256-byte bytes_per_row alignment cleanly (64 * 4 = 256).
    const TARGET_W: u32 = 64;
    const TARGET_H: u32 = 1;

    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("cubemap_probe_target"),
        size: wgpu::Extent3d {
            width: TARGET_W,
            height: TARGET_H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());

    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("cubemap_probe_sampler"),
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    });

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("cubemap_probe_shader"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
@group(0) @binding(0) var cube_tex: texture_cube<f32>;
@group(0) @binding(1) var cube_samp: sampler;

@vertex
fn vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    let x = f32((idx << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(idx & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn probe_dir(slot: u32) -> vec3<f32> {
    switch slot {
        case 0u: { return normalize(vec3<f32>( 1.0,  0.45,  0.0)); }
        case 1u: { return normalize(vec3<f32>(-1.0,  0.45,  0.0)); }
        case 2u: { return normalize(vec3<f32>( 0.0,  0.45,  1.0)); }
        case 3u: { return normalize(vec3<f32>( 0.0,  0.45, -1.0)); }
        case 4u: { return normalize(vec3<f32>( 1.0, -0.45,  0.0)); }
        case 5u: { return normalize(vec3<f32>(-1.0, -0.45,  0.0)); }
        case 6u: { return normalize(vec3<f32>( 0.0, -0.45,  1.0)); }
        case 7u: { return normalize(vec3<f32>( 0.0, -0.45, -1.0)); }
        case 8u: { return vec3<f32>(0.0,  1.0, 0.0); }
        default: { return vec3<f32>(0.0, -1.0, 0.0); }
    }
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let slot = min(u32(pos.x), 9u);
    let dir = probe_dir(slot);
    return textureSampleLevel(cube_tex, cube_samp, dir, 0.0);
}
"#
            .into(),
        ),
    });

    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("cubemap_probe_bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::Cube,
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
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("cubemap_probe_bg"),
        layout: &bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(cube_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("cubemap_probe_pl"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cubemap_probe_pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });

    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("cubemap_probe_readback"),
        size: u64::from(TARGET_W * 4 * TARGET_H),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("cubemap_probe_encoder"),
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cubemap_probe_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(TARGET_W * 4),
                rows_per_image: Some(TARGET_H),
            },
        },
        wgpu::Extent3d {
            width: TARGET_W,
            height: TARGET_H,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().unwrap().expect("map cubemap probe readback");
    let mapped = slice.get_mapped_range().expect("mapped cubemap readback");
    let mut out = [[0u8; 4]; 10];
    for (i, slot) in out.iter_mut().enumerate() {
        slot.copy_from_slice(&mapped[i * 4..i * 4 + 4]);
    }
    drop(mapped);
    readback.unmap();
    out
}

fn assert_probe_matches(label: &str, pixels: &[[u8; 4]; 10], tol: i32) {
    let expected: [[u8; 3]; 10] = [
        [240, 20, 20],  // +X upper slope
        [240, 20, 20],  // -X upper slope
        [240, 20, 20],  // +Z upper slope
        [240, 20, 20],  // -Z upper slope
        [20, 20, 240],  // +X lower slope
        [20, 20, 240],  // -X lower slope
        [20, 20, 240],  // +Z lower slope
        [20, 20, 240],  // -Z lower slope
        [240, 240, 20], // +Y pole
        [20, 240, 240], // -Y pole
    ];
    for (i, (got, exp)) in pixels.iter().zip(expected.iter()).enumerate() {
        let dr = (i32::from(got[0]) - i32::from(exp[0])).abs();
        let dg = (i32::from(got[1]) - i32::from(exp[1])).abs();
        let db = (i32::from(got[2]) - i32::from(exp[2])).abs();
        assert!(
            dr <= tol && dg <= tol && db <= tol,
            "{label}: probe slot {i} got {got:?}, expected {exp:?} (tol={tol})"
        );
    }
}

#[test]
fn packed_utex_cubemap_gpu_readback_matches_hemisphere_orientation_across_formats() {
    let Some((device, queue)) = create_headless_device() else {
        eprintln!("skipping cubemap GPU readback test: no wgpu adapter available");
        return;
    };

    let png = encode_asymmetric_latlong_png();
    let settings = TextureSettings {
        shape: TextureShape::Cube,
        cubemap_layout: 6, // Auto (LatLong 2:1)
        mipmaps: true,
        srgb: true,
        ..Default::default()
    };
    let imported = import_texture(Path::new("env.png"), &png, &Default::default(), settings)
        .expect("import LatLong cubemap");
    assert_eq!(imported.format, TextureFormat::Rgba8);
    assert_eq!(imported.layers, 6);
    let w = imported.width;
    let h = imported.height;
    let mip_count = (imported.mips.len() / 6) as u16;

    // 1) Uncompressed RGBA8 `.utex` (stored bottom-up as produced by `import_cubemap`),
    //    uploaded through both `pack_utex_for_gpu` (iOS path) and `pack_utex_into_gpu` (Android path).
    let raw_subs: Vec<(u32, u32, Vec<u8>)> = imported
        .mips
        .iter()
        .map(|m| (m.width, m.height, m.data.clone()))
        .collect();
    let raw_utex_bytes = utex::encode_layered(
        UtexFormat::Rgba8,
        true,
        UtexDimension::Cube,
        w,
        h,
        6,
        mip_count,
        1,
        1,
        1,
        0,
        &raw_subs,
    )
    .unwrap();
    let raw_utex = utex::decode(&raw_utex_bytes).unwrap();
    let (dim_for, layers_for, mips_for, bytes_for) = pack_utex_for_gpu(&raw_utex);
    let (dim_into, layers_into, mips_into, bytes_into) = pack_utex_into_gpu(raw_utex);
    assert_eq!(
        (dim_for, layers_for, mips_for, &bytes_for),
        (dim_into, layers_into, mips_into, &bytes_into)
    );

    let upload_and_sample = |label: &str, fmt: UtexFormat, bytes: Vec<u8>| {
        let tex = owned::Texture {
            width: w as i32,
            height: h as i32,
            format: utex_to_protocol_format(fmt, true),
            filter_mode: 0,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            aniso_level: 1,
            mip_count: i32::from(mip_count),
            layers: 6,
            dimension: 4,
            data: bytes,
            render_target: false,
            random_write: false,
            auto_generate_mips: false,
            defer_mips: false,
            retain_resolve: false,
            bind_ms: false,
            depth_compare: None,
            samples: 1,
            depth_bits: 0,
            logical: None,
            screen_order: false,
            blue_first: false,
            packed: 0,
        };
        let gpu = upload_texture(&device, &queue, None, &tex, 1);
        assert!(gpu.cube, "{label}: uploaded texture must be a cubemap");
        sample_cubemap_directions_on_gpu(&device, &queue, &gpu.view)
    };

    let raw_pixels = upload_and_sample(
        "uncompressed_utex_pack_into_gpu",
        UtexFormat::Rgba8,
        bytes_into,
    );
    assert_probe_matches("uncompressed_utex_pack_into_gpu", &raw_pixels, 2);

    // 2) Block-compressed ETC2 `.utex` (faces oriented top-down before compression, as Android packs).
    let etc2_subs: Vec<(u32, u32, Vec<u8>)> = imported
        .mips
        .iter()
        .map(|m| {
            let mut top_down = m.data.clone();
            if m.height > 1 {
                let row = top_down.len() / m.height as usize;
                flip_rows(&mut top_down, row);
            }
            let blocks = compress_etc2_rgb8(&top_down, m.width, m.height);
            (m.width, m.height, blocks)
        })
        .collect();
    let etc2_utex_bytes = utex::encode_layered(
        UtexFormat::Etc2Rgb8,
        true,
        UtexDimension::Cube,
        w,
        h,
        6,
        mip_count,
        1,
        1,
        1,
        0,
        &etc2_subs,
    )
    .unwrap();
    let etc2_utex = utex::decode(&etc2_utex_bytes).unwrap();
    let (_, _, _, etc2_gpu) = pack_utex_into_gpu(etc2_utex);
    let etc2_pixels = upload_and_sample("etc2_utex_pack_into_gpu", UtexFormat::Etc2Rgb8, etc2_gpu);
    assert_probe_matches("etc2_utex_pack_into_gpu", &etc2_pixels, 12);

    // 3) Block-compressed ASTC 4x4 `.utex` (faces oriented top-down before compression, as Android/iOS pack).
    let astc_subs: Vec<(u32, u32, Vec<u8>)> = imported
        .mips
        .iter()
        .map(|m| {
            let mut top_down = m.data.clone();
            if m.height > 1 {
                let row = top_down.len() / m.height as usize;
                flip_rows(&mut top_down, row);
            }
            let blocks = compress_astc_rgba(&top_down, m.width, m.height, 4, 50).unwrap();
            (m.width, m.height, blocks)
        })
        .collect();
    let astc_utex_bytes = utex::encode_layered(
        UtexFormat::Astc4x4,
        true,
        UtexDimension::Cube,
        w,
        h,
        6,
        mip_count,
        1,
        1,
        1,
        0,
        &astc_subs,
    )
    .unwrap();
    let astc_utex = utex::decode(&astc_utex_bytes).unwrap();
    let (_, _, _, astc_gpu) = pack_utex_for_gpu(&astc_utex);
    let astc_pixels = upload_and_sample("astc_utex_pack_for_gpu", UtexFormat::Astc4x4, astc_gpu);
    assert_probe_matches("astc_utex_pack_for_gpu", &astc_pixels, 12);

    // 4) Top-down AssetBundle Cubemap (class 89) payload uploaded directly to GPU (matching
    //    `content_build::encode_bundle_texture_payload` -> `Cubemap.ReadSerialized` ->
    //    `UploadStorage`), plus a control verifying that unflipped bottom-up faces fail.
    let mut bundle_top_down_bytes = Vec::new();
    let mut bundle_bottom_up_bytes = Vec::new();
    for m in &imported.mips {
        bundle_bottom_up_bytes.extend_from_slice(&m.data);
        let start = bundle_top_down_bytes.len();
        bundle_top_down_bytes.extend_from_slice(&m.data);
        if m.height > 1 {
            let row = m.data.len() / m.height as usize;
            flip_rows(&mut bundle_top_down_bytes[start..], row);
        }
    }
    let bundle_top_down_pixels = upload_and_sample(
        "assetbundle_top_down_cubemap_rgba8",
        UtexFormat::Rgba8,
        bundle_top_down_bytes,
    );
    assert_probe_matches(
        "assetbundle_top_down_cubemap_rgba8",
        &bundle_top_down_pixels,
        2,
    );
    let bundle_bottom_up_pixels = upload_and_sample(
        "assetbundle_bottom_up_control",
        UtexFormat::Rgba8,
        bundle_bottom_up_bytes,
    );
    // Negative control: unflipped bottom-up faces invert the upper/lower hemispheres on side faces.
    assert!(
        bundle_bottom_up_pixels[0][2] > 180 && bundle_bottom_up_pixels[0][0] < 80,
        "unflipped bottom-up control must invert upper hemisphere to blue, got {:?}",
        bundle_bottom_up_pixels[0]
    );
}
