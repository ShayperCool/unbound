use super::bindings::BindingCache;
use super::dispatch::encode_batch;
use super::pipeline::build_kernel_gpu;
use super::types::{DispatchOp, RwReadCopyOp};
use super::wgsl::emulate_unsupported_rw_storage_textures;
use std::sync::Arc;
use unbound_shaders::{
    TextureDim,
    compute::{CompiledKernel, ResourceKind},
};
use wgpu::util::DeviceExt;

fn validate_wgsl(source: &str) {
    let module = naga::front::wgsl::parse_str(source)
        .unwrap_or_else(|e| panic!("WGSL parse failed:\n{source}\nerror: {e}"));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("WGSL validation failed:\n{source}\nerror: {e:#}"));
}

#[test]
fn emulate_rw_r32float_splits_binding_and_validates_with_naga() {
    // Matches Naga-emitted WGSL (`<r32float,read_write>` without spaces, helper function
    // referencing global `_DstDepth`, nested parens and comments).
    let wgsl = r#"
// Comment mentioning _DstDepth and @binding(0)
/* Nested /* comment _DstDepth */ */
@group(0) @binding(0)
var _DstDepth: texture_storage_2d<r32float,read_write>;

fn load_depth(coord: vec2<i32>) -> f32 {
let p = textureLoad(_DstDepth, (coord + vec2<i32>(1, 0)));
return p.x;
}

@compute @workgroup_size(8, 8, 1)
fn OccluderDepthDownscale(@builtin(global_invocation_id) id: vec3<u32>) {
let dim = textureDimensions(_DstDepth);
let c = vec2<i32>(i32(id.x), i32(id.y));
let a = load_depth(c);
let b = textureLoad(_DstDepth, vec2<i32>(c.x, c.y + 1),).x;
if (u32(c.x) < dim.x) {
    textureStore(_DstDepth, c + vec2<i32>(4, 0), vec4<f32>(min(a, b), 0.0, 0.0, 0.0));
}
}
"#;
    let kernel = Arc::new(CompiledKernel {
        wgsl: wgsl.into(),
        entry: "OccluderDepthDownscale".into(),
        workgroup_size: [8, 8, 1],
        blocks: Vec::new(),
        resources: vec![unbound_shaders::compute::KernelResource {
            name: "_DstDepth".into(),
            binding: 0,
            kind: ResourceKind::StorageTexture {
                dim: TextureDim::D2,
                format: "R32Float".into(),
                write_only: false,
            },
        }],
        keywords: Vec::new(),
    });

    // Control: when ReadWrite is supported, kernel is untouched and no emulation is recorded.
    let (native, native_em) = emulate_unsupported_rw_storage_textures(
        "OccluderDepthDownscale",
        kernel.clone(),
        crate::resources::StorageTextureCaps::ALL,
    )
    .expect("native ReadWrite should succeed");
    assert!(native_em.is_empty());
    assert_eq!(native.wgsl, wgsl);

    // Emulated path (TierNone: WriteOnly supported, ReadWrite unsupported).
    let (rewritten, emulated) = emulate_unsupported_rw_storage_textures(
        "OccluderDepthDownscale",
        kernel,
        crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
    )
    .expect("R32Float ReadWrite emulation should succeed");
    assert_eq!(emulated.len(), 1);
    assert_eq!(emulated[0].resource_index, 0);
    assert_eq!(emulated[0].write_binding, 0);
    assert_eq!(emulated[0].read_binding, 1);
    assert_eq!(emulated[0].format, wgpu::TextureFormat::R32Float);
    assert_eq!(emulated[0].dim, TextureDim::D2);
    match &rewritten.resources[0].kind {
        ResourceKind::StorageTexture { write_only, .. } => assert!(*write_only),
        other => panic!("unexpected kind: {other:?}"),
    }
    assert!(
        rewritten
            .wgsl
            .contains("texture_storage_2d<r32float,write>")
    );
    assert!(rewritten.wgsl.contains("@binding(1)"));
    assert!(rewritten.wgsl.contains("texture_2d<f32>"));
    assert!(!rewritten.wgsl.contains("read_write"));
    validate_wgsl(&rewritten.wgsl);
}

#[test]
fn emulate_rw_downgrades_write_only_when_no_loads_and_handles_array_3d_and_int() {
    // 1. Unused-load read_write downgrades cleanly to write without allocating a read binding.
    let write_only_wgsl = r#"
@binding(2) @group(0)
var _Out: texture_storage_2d<r32float, read_write>;
@compute @workgroup_size(1, 1, 1)
fn main() {
let dims = textureDimensions(_Out);
textureStore(_Out, vec2<i32>(0, 0), vec4<f32>(f32(dims.x), 0.0, 0.0, 1.0));
}
"#;
    let wo_kernel = Arc::new(CompiledKernel {
        wgsl: write_only_wgsl.into(),
        entry: "main".into(),
        workgroup_size: [1, 1, 1],
        blocks: Vec::new(),
        resources: vec![unbound_shaders::compute::KernelResource {
            name: "_Out".into(),
            binding: 2,
            kind: ResourceKind::StorageTexture {
                dim: TextureDim::D2,
                format: "R32Float".into(),
                write_only: false,
            },
        }],
        keywords: Vec::new(),
    });
    let (downgraded, em) = emulate_unsupported_rw_storage_textures(
        "main",
        wo_kernel,
        crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
    )
    .expect("unused-load read_write should downgrade to write");
    assert!(em.is_empty(), "no synthetic read binding needed");
    assert!(
        downgraded
            .wgsl
            .contains("texture_storage_2d<r32float, write>")
    );
    validate_wgsl(&downgraded.wgsl);

    // 2. 2DArray R32Uint + 3D R32Sint in one shader with existing block binding 3.
    let multi_wgsl = r#"
@group(0) @binding(0) var _Arr: texture_storage_2d_array<r32uint, read_write>;
@group(0) @binding(1) var _Vol: texture_storage_3d<r32sint, read_write>;
struct Params { offset: u32 }
@group(0) @binding(3) var<uniform> params: Params;
@compute @workgroup_size(1, 1, 1)
fn main() {
let u = textureLoad(_Arr, vec2<i32>(0, 0), 1);
let s = textureLoad(_Vol, vec3<i32>(0, 0, 0));
let layers = textureNumLayers(_Arr);
textureStore(_Arr, vec2<i32>(0, 0), 1, u + vec4<u32>(params.offset + layers));
textureStore(_Vol, vec3<i32>(0, 0, 0), s + vec4<i32>(1));
}
"#;
    let multi_kernel = Arc::new(CompiledKernel {
        wgsl: multi_wgsl.into(),
        entry: "main".into(),
        workgroup_size: [1, 1, 1],
        blocks: vec![unbound_shaders::compute::UniformBlock {
            name: "Params".into(),
            binding: 3,
            size: 16,
            uniforms: Vec::new(),
        }],
        resources: vec![
            unbound_shaders::compute::KernelResource {
                name: "_Arr".into(),
                binding: 0,
                kind: ResourceKind::StorageTexture {
                    dim: TextureDim::D2Array,
                    format: "R32Uint".into(),
                    write_only: false,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "_Vol".into(),
                binding: 1,
                kind: ResourceKind::StorageTexture {
                    dim: TextureDim::D3,
                    format: "R32Sint".into(),
                    write_only: false,
                },
            },
        ],
        keywords: Vec::new(),
    });
    let (multi_out, multi_em) = emulate_unsupported_rw_storage_textures(
        "main",
        multi_kernel,
        crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
    )
    .expect("multi-resource emulation should succeed");
    assert_eq!(multi_em.len(), 2);
    assert_eq!(multi_em[0].read_binding, 4);
    assert_eq!(multi_em[1].read_binding, 5);
    assert!(multi_out.wgsl.contains("texture_2d_array<u32>"));
    assert!(multi_out.wgsl.contains("texture_3d<i32>"));
    validate_wgsl(&multi_out.wgsl);
}

#[test]
fn emulate_rw_rejects_unsupported_write_format_and_helper_param_reference() {
    let helper_wgsl = r#"
@group(0) @binding(0) var _Tex: texture_storage_2d<r32float, read_write>;
fn helper(t: texture_storage_2d<r32float, read_write>) -> f32 {
return textureLoad(t, vec2<i32>(0, 0)).x;
}
@compute @workgroup_size(1, 1, 1)
fn main() {
let v = helper(_Tex);
textureStore(_Tex, vec2<i32>(0, 0), vec4<f32>(v, 0.0, 0.0, 1.0));
}
"#;
    let kernel = Arc::new(CompiledKernel {
        wgsl: helper_wgsl.into(),
        entry: "main".into(),
        workgroup_size: [1, 1, 1],
        blocks: Vec::new(),
        resources: vec![unbound_shaders::compute::KernelResource {
            name: "_Tex".into(),
            binding: 0,
            kind: ResourceKind::StorageTexture {
                dim: TextureDim::D2,
                format: "R32Float".into(),
                write_only: false,
            },
        }],
        keywords: Vec::new(),
    });
    let err = emulate_unsupported_rw_storage_textures(
        "main",
        kernel.clone(),
        crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
    )
    .expect_err("passing storage texture to user function must fail cleanly");
    assert!(err.contains("helper"), "unexpected error: {err}");

    let err_wo = emulate_unsupported_rw_storage_textures(
        "main",
        kernel,
        crate::resources::StorageTextureCaps::NONE,
    )
    .expect_err("format lacking write-only support must fail cleanly");
    assert!(
        err_wo.contains("does not support storage write access"),
        "unexpected error: {err_wo}"
    );
}

#[test]
fn storage_texture_caps_and_r32float_rw_emulation_gpu_roundtrip() {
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
    let features = adapter.features() & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("rw storage emulation test"),
            required_features: features,
            required_limits: adapter.limits(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        }))
    else {
        return;
    };

    // 1. StorageTextureCaps::query must match wgpu's R32Float WriteOnly capability.
    let queried = crate::resources::StorageTextureCaps::query(&adapter, &device);
    assert!(
        queried.supports_write_only(wgpu::TextureFormat::R32Float),
        "adapter must report WriteOnly storage support for R32Float"
    );
    assert!(
        !queried.supports_write_only(wgpu::TextureFormat::Rgba8UnormSrgb),
        "sRGB format must never report storage support"
    );

    // 2. Build a multi-pass R32Float depth-pyramid-like kernel under simulated TierNone
    // (WriteOnly supported, ReadWrite unsupported) and verify bit-exact GPU execution across
    // two back-to-back dispatches in one `encode_batch`!
    // Layout: 8x1 R32Float texture:
    //   Input texels [0..4] = [0.25, 0.75, 0.50, 0.125]
    //   Pass 1 (step=0): reads [0,1] -> writes min=0.25 to [4]; reads [2,3] -> writes min=0.125 to [5]
    //   Pass 2 (step=1): reads [4,5] -> writes min=0.125 to [6]
    let wgsl = r#"
@group(0) @binding(0) var _DstDepth: texture_storage_2d<r32float,read_write>;
struct Params { src_x: u32, dst_x: u32, count: u32, _pad: u32 }
@group(0) @binding(1) var<uniform> params: Params;

@compute @workgroup_size(4, 1, 1)
fn Downscale(@builtin(global_invocation_id) id: vec3<u32>) {
if (id.x >= params.count) {
    return;
}
let sx = i32(params.src_x + id.x * 2u);
let a = textureLoad(_DstDepth, vec2<i32>(sx, 0)).x;
let b = textureLoad(_DstDepth, vec2<i32>(sx + 1, 0)).x;
textureStore(_DstDepth, vec2<i32>(i32(params.dst_x + id.x), 0), vec4<f32>(min(a, b), 0.0, 0.0, 1.0));
}
"#;
    let compiled = Arc::new(CompiledKernel {
        wgsl: wgsl.into(),
        entry: "Downscale".into(),
        workgroup_size: [4, 1, 1],
        blocks: vec![unbound_shaders::compute::UniformBlock {
            name: "Params".into(),
            binding: 1,
            size: 16,
            uniforms: Vec::new(),
        }],
        resources: vec![unbound_shaders::compute::KernelResource {
            name: "_DstDepth".into(),
            binding: 0,
            kind: ResourceKind::StorageTexture {
                dim: TextureDim::D2,
                format: "R32Float".into(),
                write_only: false,
            },
        }],
        keywords: Vec::new(),
    });

    let gpu = build_kernel_gpu(
        &device,
        crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
        None,
        "DepthPyramid.compute",
        "Downscale",
        compiled.clone(),
    )
    .expect("emulated R32Float ReadWrite kernel must build cleanly under TierNone caps");
    assert_eq!(gpu.emulated_rw.len(), 1);
    assert_eq!(gpu.emulated_rw[0].read_binding, 2);

    // Negative control: build_kernel_gpu returns Err cleanly (no wgpu panic) when WriteOnly is absent.
    let err = build_kernel_gpu(
        &device,
        crate::resources::StorageTextureCaps::NONE,
        None,
        "DepthPyramid.compute",
        "Downscale",
        compiled,
    )
    .err()
    .expect("missing WriteOnly support must return Err cleanly");
    assert!(err.contains("does not support storage write access"));

    // Upload initial R32Float data and run two chained emulated dispatches in one `encode_batch`.
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("r32f rw test target"),
        size: wgpu::Extent3d {
            width: 8,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let initial: [f32; 8] = [0.25, 0.75, 0.50, 0.125, 9.0, 9.0, 9.0, 9.0];
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&initial),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(32),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 8,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let storage_view = tex.create_view(&wgpu::TextureViewDescriptor {
        format: Some(wgpu::TextureFormat::R32Float),
        usage: Some(wgpu::TextureUsages::STORAGE_BINDING),
        base_mip_level: 0,
        mip_level_count: Some(1),
        ..Default::default()
    });

    let mut cache = BindingCache::default();
    let (scratch_tex, scratch_view) = cache.acquire_rw_scratch(
        &device,
        &tex,
        0,
        8,
        1,
        1,
        wgpu::TextureFormat::R32Float,
        TextureDim::D2,
    );
    // Second acquire for the same key must reuse the exact same scratch texture (zero allocs).
    let (scratch_tex_2, _) = cache.acquire_rw_scratch(
        &device,
        &tex,
        0,
        8,
        1,
        1,
        wgpu::TextureFormat::R32Float,
        TextureDim::D2,
    );
    assert_eq!(scratch_tex, scratch_tex_2);

    let make_dispatch = |src_x: u32, dst_x: u32, count: u32| {
        let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("params"),
            contents: bytemuck::cast_slice(&[src_x, dst_x, count, 0u32]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("emulated rw bg"),
            layout: &gpu.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&storage_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&scratch_view),
                },
            ],
        });
        DispatchOp {
            pipeline: gpu.pipeline.clone(),
            bind_group: bg,
            groups: [1, 1, 1],
            indirect: None,
            pre_copies: vec![RwReadCopyOp {
                source: tex.clone(),
                source_mip: 0,
                destination: scratch_tex.clone(),
                extent: wgpu::Extent3d {
                    width: 8,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            }],
        }
    };

    let ops = [make_dispatch(0, 4, 2), make_dispatch(4, 6, 1)];
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("r32f readback"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("r32f rw test"),
    });
    encode_batch(&mut encoder, ops.iter(), None);
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d {
            width: 8,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));
    let slice = readback.slice(..32);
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
    assert_eq!(floats[4], 0.25, "pass 1 min(0.25, 0.75)");
    assert_eq!(floats[5], 0.125, "pass 1 min(0.50, 0.125)");
    assert_eq!(
        floats[6], 0.125,
        "pass 2 chained min(pass1[4], pass1[5]) must see updated pass 1 results"
    );
    drop(data);
    readback.unmap();

    // Release texture evicts the cached scratch texture cleanly.
    cache.release_texture(&tex);
    assert!(cache.rw_scratch.is_empty());
}

#[test]
fn build_program_gpu_rejects_unsupported_rw_storage_texture_without_panic() {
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
    let Ok((device, _queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let main_tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("main tex"),
        entries: &[],
    });
    let program = unbound_shaders::Compiled {
        vertex: "@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }".into(),
        fragment: "@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }".into(),
        vertex_entry: "vs".into(),
        fragment_entry: "fs".into(),
        uniforms: Vec::new(),
        instanced_properties: Vec::new(),
        mesh_instance_stride: None,
        mesh_instance_uniform_scaling: false,
        mesh_instance_max_count: None,
        uniform_size: 0,
        uniform_bindings: Vec::new(),
        textures: Vec::new(),
        texture_dims: Vec::new(),
        main_texture: false,
        keywords: Vec::new(),
        texture_slots: Vec::new(),
        texture_aliases: Vec::new(),
        blocks: Vec::new(),
        buffers: Vec::new(),
        storage_textures: vec![unbound_shaders::StorageTextureSlot {
            name: "_RwTex".into(),
            dim: TextureDim::D2,
            format: "R32Float".into(),
            write_only: false,
            register: 0,
        }],
        extra_vertex_inputs: false,
        vertex_inputs: false,
        framebuffer_fetch: 0,
        native_stages: None,
        native_fragment_outputs: 1,
        native_fragment_output_kinds: Vec::new(),
        fragment_without_depth: None,
        gles_pretranslated: None,
    };
    let mut placeholder = None;
    let err = crate::compiled::build_program_gpu(
        &device,
        crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
        "Test/RwFrag",
        Arc::new(program),
        true,
        &main_tex_layout,
        &mut placeholder,
    )
    .err()
    .expect("fragment shader requiring unsupported ReadWrite storage texture must fail cleanly");
    assert!(err.contains("_RwTex"), "unexpected error: {err}");
    assert!(err.contains("read-write"), "unexpected error: {err}");
}
