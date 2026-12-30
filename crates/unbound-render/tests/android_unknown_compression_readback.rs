//! Headless GPU pixel-readback regression test verifying that an Android project with
//! `m_BuildTargetDefaultTextureCompressionFormat` set to `TextureCompressionFormat.Unknown`
//! (`m_Formats: 00000000`) selects automatic ASTC rather than falling back to ETC2, preserving
//! high-contrast 2x2 palette swatch colors when uploaded and sampled on a real `wgpu` device.

#![cfg(feature = "desktop")]

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use unbound_assets::Importer;
use unbound_assets::texture::{
    BlockFormat, COMPRESSION_UNKNOWN, ForceExactMobileCompressionGuard, ProjectCompression,
    TextureImporter, compress_etc2_rgb8,
};
use unbound_bundle::utex::{self, UtexDimension, UtexFormat};
use unbound_mobile_runtime::assets::{pack_utex_into_gpu, utex_to_protocol_format};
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
        label: Some("android_unknown_compression_readback"),
        required_features: features,
        required_limits: adapter.limits(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        trace: wgpu::Trace::Off,
    }))
    .ok()
}

/// Renders `tex_view` (64x64) 1:1 into an RGBA8Unorm render target with nearest sampling and
/// reads back all 64x64 RGBA8 pixels from the GPU.
fn render_texture_readback_64x64(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex_view: &wgpu::TextureView,
) -> Vec<u8> {
    const DIM: u32 = 64;
    // 64 * 4 = 256 bytes per row satisfies wgpu's 256-byte copy alignment exactly.
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("palette_readback_target"),
        size: wgpu::Extent3d {
            width: DIM,
            height: DIM,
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
        label: Some("palette_readback_sampler"),
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    });

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("palette_readback_shader"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;

@vertex
fn vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    let x = f32((idx << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(idx & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = pos.xy / vec2<f32>(64.0, 64.0);
    return textureSampleLevel(src_tex, src_samp, uv, 0.0);
}
"#
            .into(),
        ),
    });

    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("palette_readback_bgl"),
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
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("palette_readback_bg"),
        layout: &bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(tex_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("palette_readback_pl"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("palette_readback_pipeline"),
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
        label: Some("palette_readback_buf"),
        size: u64::from(DIM * 4 * DIM),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("palette_readback_encoder"),
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("palette_readback_pass"),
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
                bytes_per_row: Some(DIM * 4),
                rows_per_image: Some(DIM),
            },
        },
        wgpu::Extent3d {
            width: DIM,
            height: DIM,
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
    rx.recv().unwrap().expect("map palette readback");
    let mapped = slice.get_mapped_range().expect("mapped palette readback");
    let out = mapped.to_vec();
    drop(mapped);
    readback.unmap();
    out
}

#[test]
fn android_unknown_default_compression_gpu_readback_preserves_palette_swatches() {
    let Some((device, queue)) = create_headless_device() else {
        eprintln!("skipping GPU readback test: no wgpu adapter available");
        return;
    };

    let dir = std::env::temp_dir().join(format!(
        "unbound_android_unknown_gpu_readback_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
    std::fs::write(
        dir.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("ProjectSettings/ProjectSettings.asset"),
        "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetDefaultTextureCompressionFormat:\n  - serializedVersion: 3\n    m_BuildTarget: Android\n    m_Formats: 00000000\n",
    )
    .unwrap();

    let project = ProjectCompression::read(&dir);
    assert_eq!(project.default_format("Android"), Some(COMPRESSION_UNKNOWN));
    assert!(project.is_android_astc_default("Android"));

    // High-contrast 2x2 palette atlas matching adjacent contrasting swatches inside 4x4 blocks:
    // (0,0) saturated royal blue, (1,0) pure white, (0,1) warm bronze, (1,1) bright cyan-blue.
    let swatch_blue = [42u8, 130, 238, 255];
    let swatch_white = [255u8, 255, 255, 255];
    let swatch_bronze = [159u8, 118, 42, 255];
    let swatch_cyan_blue = [56u8, 135, 234, 255];
    let mut img = image::RgbaImage::new(64, 64);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba(match ((x / 2) % 2, (y / 2) % 2) {
            (0, 0) => swatch_blue,
            (1, 0) => swatch_white,
            (0, 1) => swatch_bronze,
            _ => swatch_cyan_blue,
        });
    }
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img.clone())
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();

    let _guard = ForceExactMobileCompressionGuard::enter();
    let importer = TextureImporter {
        build_target: "Android".into(),
        gamma: true,
        project,
        ..TextureImporter::default()
    };
    let imported = importer
        .import(
            Path::new("Assets/Palette.png"),
            &png_bytes,
            &Default::default(),
        )
        .unwrap();
    let blocks = imported
        .blocks
        .as_ref()
        .expect("Unknown Android default must produce ASTC blocks");
    assert_eq!(blocks.format, BlockFormat::Astc6x6);

    // Pack imported ASTC blocks into `.utex` (linear upload so readback values compare 1:1 to byte
    // RGB values without sRGB gamma expansion) and render on the real GPU.
    let astc_utex_bytes = utex::encode_layered(
        UtexFormat::Astc6x6,
        false,
        UtexDimension::Tex2D,
        64,
        64,
        1,
        1,
        1,
        1,
        1,
        0,
        &[(64, 64, blocks.mips[0].to_vec())],
    )
    .unwrap();
    let astc_utex = utex::decode(&astc_utex_bytes).unwrap();
    let (_, _, _, astc_gpu_bytes) = pack_utex_into_gpu(astc_utex);

    let upload_and_readback = |fmt: UtexFormat, data: Vec<u8>| {
        let tex = owned::Texture {
            width: 64,
            height: 64,
            format: utex_to_protocol_format(fmt, false),
            filter_mode: 0,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            aniso_level: 1,
            mip_count: 1,
            layers: 1,
            dimension: 2,
            data,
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
        render_texture_readback_64x64(&device, &queue, &gpu.view)
    };

    // Note: TextureImporter stores rows bottom-up, so source row `sy` is at GPU texture row `63 - sy`.
    let astc_pixels = upload_and_readback(UtexFormat::Astc6x6, astc_gpu_bytes);
    let mut astc_sum_err = 0u64;
    let mut astc_max_swatch_err = 0i32;
    for y in 0..64usize {
        let sy = 63 - y;
        for x in 0..64usize {
            let expected = match ((x / 2) % 2, (sy / 2) % 2) {
                (0, 0) => swatch_blue,
                (1, 0) => swatch_white,
                (0, 1) => swatch_bronze,
                _ => swatch_cyan_blue,
            };
            let got = &astc_pixels[(y * 64 + x) * 4..][..4];
            for c in 0..3 {
                let err = (i32::from(got[c]) - i32::from(expected[c])).abs();
                astc_sum_err += err as u64;
                astc_max_swatch_err = astc_max_swatch_err.max(err);
            }
        }
    }
    let astc_mae = astc_sum_err as f64 / (64.0 * 64.0 * 3.0);

    // Control: the buggy ETC2 fallback on the exact same 2x2 palette texture bleeds severely.
    let etc2_blocks = compress_etc2_rgb8(img.as_raw(), 64, 64);
    let etc2_utex_bytes = utex::encode_layered(
        UtexFormat::Etc2Rgb8,
        false,
        UtexDimension::Tex2D,
        64,
        64,
        1,
        1,
        1,
        1,
        1,
        0,
        &[(64, 64, etc2_blocks)],
    )
    .unwrap();
    let etc2_utex = utex::decode(&etc2_utex_bytes).unwrap();
    let (_, _, _, etc2_gpu_bytes) = pack_utex_into_gpu(etc2_utex);
    let etc2_pixels = upload_and_readback(UtexFormat::Etc2Rgb8, etc2_gpu_bytes);
    let mut etc2_max_swatch_err = 0i32;
    for y in 0..64usize {
        for x in 0..64usize {
            let expected = match ((x / 2) % 2, (y / 2) % 2) {
                (0, 0) => swatch_blue,
                (1, 0) => swatch_white,
                (0, 1) => swatch_bronze,
                _ => swatch_cyan_blue,
            };
            let got = &etc2_pixels[(y * 64 + x) * 4..][..4];
            for c in 0..3 {
                let err = (i32::from(got[c]) - i32::from(expected[c])).abs();
                etc2_max_swatch_err = etc2_max_swatch_err.max(err);
            }
        }
    }

    assert!(
        etc2_max_swatch_err >= 40,
        "control must exhibit ETC2 cross-swatch bleed (got max_err={etc2_max_swatch_err})"
    );
    assert!(
        astc_mae <= 8.0 && astc_max_swatch_err < etc2_max_swatch_err / 2,
        "ASTC 6x6 GPU readback must preserve 2x2 palette fidelity far better than ETC2: \
         astc_mae={astc_mae:.2}, astc_max={astc_max_swatch_err}, etc2_max={etc2_max_swatch_err}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
