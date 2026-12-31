use super::pipeline::build_kernel_gpu;
use super::wgsl::analyze_non_filtering_bindings;
use std::sync::Arc;
use unbound_shaders::{
    TextureDim,
    compute::{CompiledKernel, ResourceKind},
};

#[test]
fn non_filtering_bindings_analysis_and_r32float_gather_gpu_roundtrip() {
    // 1. Control: a sampler shared between textureGather and textureSampleLevel must remain
    // Filtering, keeping both textures filterable so wgpu never rejects the pipeline layout.
    let shared_wgsl = r#"
@group(0) @binding(0) var _Depth: texture_2d<f32>;
@group(0) @binding(1) var _Color: texture_2d<f32>;
@group(0) @binding(2) var s_linear_clamp: sampler;
@group(0) @binding(3) var _LoadOnly: texture_2d<f32>;
@compute @workgroup_size(1, 1, 1)
fn main() {
let g = textureGather(0, _Depth, s_linear_clamp, vec2<f32>(0.5, 0.5));
let c = textureSampleLevel(_Color, s_linear_clamp, vec2<f32>(0.5, 0.5), 0.0);
let l = textureLoad(_LoadOnly, vec2<i32>(0, 0), 0);
_ = g + c + l;
}
"#;
    let shared_compiled = CompiledKernel {
        wgsl: shared_wgsl.into(),
        entry: "main".into(),
        workgroup_size: [1, 1, 1],
        blocks: Vec::new(),
        resources: vec![
            unbound_shaders::compute::KernelResource {
                name: "_Depth".into(),
                binding: 0,
                kind: ResourceKind::Texture {
                    dim: TextureDim::D2,
                    sample: "float".into(),
                    multisampled: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "_Color".into(),
                binding: 1,
                kind: ResourceKind::Texture {
                    dim: TextureDim::D2,
                    sample: "float".into(),
                    multisampled: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "s_linear_clamp".into(),
                binding: 2,
                kind: ResourceKind::Sampler {
                    texture: None,
                    comparison: false,
                    unfiltered: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "_LoadOnly".into(),
                binding: 3,
                kind: ResourceKind::Texture {
                    dim: TextureDim::D2,
                    sample: "float".into(),
                    multisampled: false,
                },
            },
        ],
        keywords: Vec::new(),
    };
    let (filt, non_filt_samp) = analyze_non_filtering_bindings(&shared_compiled);
    assert_eq!(
        filt,
        vec![true, true, false, false],
        "_LoadOnly is non-filterable while _Depth/_Color stay filterable due to shared linear sampler"
    );
    assert_eq!(non_filt_samp, vec![false, false, false, false]);

    // 1b. Inline point sampler (`sampler_PointClamp` with `texture: Some("PointClamp")` as
    // reflected by `unbound-shaders`) lowers `textureSampleLevel` to non-filterable, while a
    // negative control with a matching `_PointClamp` texture resource keeps both filtering.
    let inline_point_wgsl = r#"
@group(0) @binding(0) var _Src: texture_2d<f32>;
@group(0) @binding(1) var sampler_PointClamp: sampler;
@group(0) @binding(2) var _Mixed: texture_2d<f32>;
@group(0) @binding(3) var sampler_LinearClamp: sampler;
@compute @workgroup_size(1, 1, 1)
fn main() {
let a = textureSampleLevel(_Src, sampler_PointClamp, vec2<f32>(0.5, 0.5), 0.0);
let b = textureSampleLevel(_Mixed, sampler_PointClamp, vec2<f32>(0.5, 0.5), 0.0);
let c = textureSampleLevel(_Mixed, sampler_LinearClamp, vec2<f32>(0.5, 0.5), 0.0);
_ = a + b + c;
}
"#;
    let inline_point_compiled = CompiledKernel {
        wgsl: inline_point_wgsl.into(),
        entry: "main".into(),
        workgroup_size: [1, 1, 1],
        blocks: Vec::new(),
        resources: vec![
            unbound_shaders::compute::KernelResource {
                name: "_Src".into(),
                binding: 0,
                kind: ResourceKind::Texture {
                    dim: TextureDim::D2,
                    sample: "float".into(),
                    multisampled: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "sampler_PointClamp".into(),
                binding: 1,
                kind: ResourceKind::Sampler {
                    texture: Some("PointClamp".into()),
                    comparison: false,
                    unfiltered: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "_Mixed".into(),
                binding: 2,
                kind: ResourceKind::Texture {
                    dim: TextureDim::D2,
                    sample: "float".into(),
                    multisampled: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "sampler_LinearClamp".into(),
                binding: 3,
                kind: ResourceKind::Sampler {
                    texture: Some("LinearClamp".into()),
                    comparison: false,
                    unfiltered: false,
                },
            },
        ],
        keywords: Vec::new(),
    };
    let (pt_filt, pt_non_filt_samp) = analyze_non_filtering_bindings(&inline_point_compiled);
    assert_eq!(
        pt_filt,
        vec![false, false, true, false],
        "_Src sampled only with inline sampler_PointClamp lowers to non-filterable; _Mixed stays filterable"
    );
    assert_eq!(pt_non_filt_samp, vec![false, true, false, false]);

    // Negative control: if a texture named `_PointClamp` exists in the kernel, `sampler_PointClamp`
    // pairs with that texture's runtime sampler state and must NOT be treated as inline point.
    let paired_point_wgsl = r#"
@group(0) @binding(0) var _PointClamp: texture_2d<f32>;
@group(0) @binding(1) var sampler_PointClamp: sampler;
@compute @workgroup_size(1, 1, 1)
fn main() {
let a = textureSampleLevel(_PointClamp, sampler_PointClamp, vec2<f32>(0.5, 0.5), 0.0);
_ = a;
}
"#;
    let paired_point_compiled = CompiledKernel {
        wgsl: paired_point_wgsl.into(),
        entry: "main".into(),
        workgroup_size: [1, 1, 1],
        blocks: Vec::new(),
        resources: vec![
            unbound_shaders::compute::KernelResource {
                name: "_PointClamp".into(),
                binding: 0,
                kind: ResourceKind::Texture {
                    dim: TextureDim::D2,
                    sample: "float".into(),
                    multisampled: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "sampler_PointClamp".into(),
                binding: 1,
                kind: ResourceKind::Sampler {
                    texture: Some("PointClamp".into()),
                    comparison: false,
                    unfiltered: false,
                },
            },
        ],
        keywords: Vec::new(),
    };
    let (paired_filt, paired_non_filt_samp) =
        analyze_non_filtering_bindings(&paired_point_compiled);
    assert_eq!(paired_filt, vec![true, false]);
    assert_eq!(paired_non_filt_samp, vec![false, false]);

    // 2. Real GPU test on a device WITHOUT FLOAT32_FILTERABLE: gather + load R32Float.
    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
    else {
        return;
    };
    // Deliberately request NO FLOAT32_FILTERABLE to replicate iOS Simulator / baseline Metal.
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("non-filterable r32f gather test"),
            required_features: wgpu::Features::empty(),
            required_limits: adapter.limits(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        }))
    else {
        return;
    };
    assert!(
        !device
            .features()
            .contains(wgpu::Features::FLOAT32_FILTERABLE)
    );

    let wgsl = r#"
@group(0) @binding(0) var _SrcDepth: texture_2d<f32>;
@group(0) @binding(1) var _DepthPyramid: texture_2d<f32>;
@group(0) @binding(2) var s_linear_clamp_sampler: sampler;
@group(0) @binding(3) var<storage, read_write> _Out: array<f32, 5>;

@compute @workgroup_size(1, 1, 1)
fn GatherTest() {
let g = textureGather(0, _DepthPyramid, s_linear_clamp_sampler, vec2<f32>(0.5, 0.5));
let l = textureLoad(_SrcDepth, vec2<i32>(1, 0), 0).x;
_Out[0] = g.x;
_Out[1] = g.y;
_Out[2] = g.z;
_Out[3] = g.w;
_Out[4] = l;
}
"#;
    let compiled = Arc::new(CompiledKernel {
        wgsl: wgsl.into(),
        entry: "GatherTest".into(),
        workgroup_size: [1, 1, 1],
        blocks: Vec::new(),
        resources: vec![
            unbound_shaders::compute::KernelResource {
                name: "_SrcDepth".into(),
                binding: 0,
                kind: ResourceKind::Texture {
                    dim: TextureDim::D2,
                    sample: "float".into(),
                    multisampled: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "_DepthPyramid".into(),
                binding: 1,
                kind: ResourceKind::Texture {
                    dim: TextureDim::D2,
                    sample: "float".into(),
                    multisampled: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "s_linear_clamp_sampler".into(),
                binding: 2,
                kind: ResourceKind::Sampler {
                    texture: None,
                    comparison: false,
                    unfiltered: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "_Out".into(),
                binding: 3,
                kind: ResourceKind::Buffer { read_only: false },
            },
        ],
        keywords: Vec::new(),
    });

    let gpu = build_kernel_gpu(
        &device,
        crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
        None,
        "OcclusionTest.compute",
        "GatherTest",
        compiled,
    )
    .expect("gather-only + load-only R32Float kernel must build without FLOAT32_FILTERABLE");
    assert_eq!(gpu.filterable_textures, vec![false, false, false, false]);
    assert_eq!(gpu.non_filtering_samplers, vec![false, false, true, false]);

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("r32f gather source"),
        size: wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    // Row 0: [0.25, 0.50], Row 1: [0.75, 1.00]
    let mut row_bytes = vec![0u8; 256 * 2];
    row_bytes[0..8].copy_from_slice(bytemuck::cast_slice(&[0.25f32, 0.50f32]));
    row_bytes[256..264].copy_from_slice(bytemuck::cast_slice(&[0.75f32, 1.00f32]));
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &row_bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(256),
            rows_per_image: Some(2),
        },
        wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("non-filtering gather sampler"),
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    });
    let out_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("gather out"),
        size: 20,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("gather readback"),
        size: 20,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("r32f gather bg"),
        layout: &gpu.layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: out_buf.as_entire_binding(),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&gpu.pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&out_buf, 0, &readback, 0, 20);
    queue.submit(Some(encoder.finish()));

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().unwrap().unwrap();
    let validation_err = crate::device::block_on(scope.pop());
    assert!(
        validation_err.is_none(),
        "unexpected wgpu validation error: {validation_err:?}"
    );
    let data = slice.get_mapped_range().unwrap();
    let floats: &[f32] = bytemuck::cast_slice(&data);
    let mut gathered = [floats[0], floats[1], floats[2], floats[3]];
    gathered.sort_by(|a, b| a.total_cmp(b));
    assert_eq!(gathered, [0.25, 0.50, 0.75, 1.00]);
    assert_eq!(floats[4], 0.50, "textureLoad at (1, 0)");
    drop(data);
    readback.unmap();
}
