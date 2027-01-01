use super::bindings::{BINDING_IDLE_FRAMES, BindingCache, ReuseSlots};
use super::formats::{
    specialize_precompiled_kernel_formats, storage_format_name, wgpu_storage_format,
    wgsl_storage_format_keyword,
};
use super::pipeline::lookup_precompiled_compute_kernel;
use super::types::{KernelKey, KernelLookup, validate_buffer_size};
use crate::executor::UnityRenderer;
use crate::protocol::{PropName, commands::buffer, owned::PropertyValue};
use rustc_hash::FxHashMap;
use std::sync::Arc;
use unbound_shaders::{
    TextureDim,
    compute::{CompiledKernel, ResourceKind},
};

#[test]
fn dispatch_slots_reuse_resources_when_order_rotates() {
    let mut pools: FxHashMap<usize, ReuseSlots<usize>> = FxHashMap::default();
    let mut allocations = 0;
    for frame in 1..=256 {
        for position in 0..256 {
            let resource = (position + frame as usize) % 256;
            let slot = pools
                .entry(resource)
                .or_default()
                .claim(frame, frame, true, || {
                    allocations += 1;
                    resource
                });
            assert_eq!(*slot, resource);
        }
    }
    assert_eq!(allocations, 256);
    assert_eq!(
        pools.values().map(|pool| pool.slots.len()).sum::<usize>(),
        256
    );
}

#[test]
fn dispatch_slots_preserve_submission_contents_and_retire_idle_slots() {
    let mut pool = ReuseSlots::default();
    for index in 0..4 {
        assert_eq!(*pool.claim(1, 1, true, || index), index);
    }
    assert_eq!(*pool.claim(2, 2, true, || 99), 0);
    assert_eq!(*pool.claim(2, 2, false, || 99), 0);
    assert!(pool.retire(2));
    assert_eq!(pool.slots.len(), 1);
    assert!(!pool.retire(3));
}

#[test]
fn dispatch_slots_bound_rotating_repetition_history() {
    let mut pools: FxHashMap<usize, ReuseSlots<()>> = FxHashMap::default();
    for frame in 1u64..=256 {
        let resource = frame as usize % 64;
        for _ in 0..64 {
            pools
                .entry(resource)
                .or_default()
                .claim(frame, frame, true, || ());
        }
        let cutoff = frame.saturating_sub(BINDING_IDLE_FRAMES - 1);
        pools.retain(|_, pool| pool.retire(cutoff));
        assert!(
            pools.values().map(|pool| pool.slots.len()).sum::<usize>()
                <= BINDING_IDLE_FRAMES as usize * 64
        );
    }
}

#[test]
fn kernel_lookup_uses_names_and_formats_independently_of_property_order() {
    let mut cache = hashbrown::HashMap::new();
    cache.insert(
        KernelKey {
            file: "volume.compute".into(),
            kernel: "Fill".into(),
            keywords: vec!["QUALITY".into()],
            formats: vec![("Target".into(), "R32Float".into())],
        },
        17,
    );
    let keywords = vec![crate::protocol::PropName::from("QUALITY")];
    let first = vec![
        (
            crate::protocol::PropName::from("Bias"),
            PropertyValue::Float(1.0),
        ),
        (
            crate::protocol::PropName::from("Target"),
            PropertyValue::Image { handle: 3, mip: 0 },
        ),
    ];
    let second = vec![
        (
            crate::protocol::PropName::from("Target"),
            PropertyValue::Image { handle: 9, mip: 1 },
        ),
        (
            crate::protocol::PropName::from("Bias"),
            PropertyValue::Float(2.0),
        ),
    ];
    for (properties, index) in [(&first, 1), (&second, 0)] {
        let formats = [(index, "R32Float")];
        let lookup = KernelLookup {
            file: "volume.compute",
            kernel: "Fill",
            keywords: &keywords,
            formats: &formats,
            properties,
        };
        assert_eq!(cache.get(&lookup), Some(&17));
        let changed = [(index, "Rgba32Float")];
        assert_eq!(
            cache.get(&KernelLookup {
                formats: &changed,
                ..lookup
            }),
            None
        );
    }
}

/// A kernel's RW texture of a normalized 16-bit format binds in that format, not RGBA8, so the
/// bind group matches the texture the renderer stores.
#[test]
fn normalized_16_bit_storage_formats_round_trip() {
    use wgpu::TextureFormat as F;
    for (format, name) in [
        (F::R16Unorm, "R16Unorm"),
        (F::Rg16Unorm, "Rg16Unorm"),
        (F::Rgba16Unorm, "Rgba16Unorm"),
        (F::R16Snorm, "R16Snorm"),
        (F::Rg16Snorm, "Rg16Snorm"),
        (F::Rgba16Snorm, "Rgba16Snorm"),
        (F::Rgb10a2Uint, "Rgb10a2Uint"),
    ] {
        assert_eq!(storage_format_name(format), Some(name));
        assert_eq!(wgpu_storage_format(name), format);
    }
    // Every named format binds as itself.
    for format in [
        F::R8Unorm,
        F::Rg8Unorm,
        F::R16Float,
        F::R32Float,
        F::R32Uint,
        F::R32Sint,
        F::Rg16Float,
        F::Rg32Float,
        F::Rgba8Unorm,
        F::Rgba16Float,
        F::Rgba32Float,
        F::Rgb10a2Unorm,
        F::Rg11b10Ufloat,
    ] {
        let name = storage_format_name(format).unwrap();
        assert_eq!(wgpu_storage_format(name), format, "{name}");
        assert!(wgsl_storage_format_keyword(name).is_some(), "{name}");
    }
}

#[test]
fn specialize_precompiled_kernel_rewrites_matching_storage_binding_only() {
    let base = Arc::new(CompiledKernel {
        wgsl: "@group(0) @binding(12)\nvar _Other: texture_storage_2d<rgba32float, write>;\n@group(0) @binding(13)\nvar _Out: texture_storage_2d<rgba32float, write>;\n".into(),
        entry: "main".into(),
        workgroup_size: [8, 8, 1],
        blocks: Vec::new(),
        resources: vec![
            unbound_shaders::compute::KernelResource {
                name: "_Other".into(),
                binding: 12,
                kind: ResourceKind::StorageTexture {
                    dim: TextureDim::D2,
                    format: "Rgba32Float".into(),
                    write_only: true,
                },
            },
            unbound_shaders::compute::KernelResource {
                name: "_Out".into(),
                binding: 13,
                kind: ResourceKind::StorageTexture {
                    dim: TextureDim::D2,
                    format: "Rgba32Float".into(),
                    write_only: true,
                },
            },
        ],
        keywords: Vec::new(),
    });
    let specialized =
        specialize_precompiled_kernel_formats(base, &[("_Out".into(), "Rgb10a2Unorm".into())]);
    assert!(
        specialized
            .wgsl
            .contains("var _Other: texture_storage_2d<rgba32float, write>;")
    );
    assert!(
        specialized
            .wgsl
            .contains("var _Out: texture_storage_2d<rgb10a2unorm, write>;")
    );
    match &specialized.resources[1].kind {
        ResourceKind::StorageTexture { format, .. } => assert_eq!(format, "Rgb10a2Unorm"),
        other => panic!("unexpected resource kind: {other:?}"),
    }
}

#[test]
fn lookup_precompiled_compute_kernel_resolves_randomized_ios_container_paths() {
    use unbound_shaders::bundle::{
        PrecompiledComputeKernel, PrecompiledShaderBundle, PrecompiledShaderIndex,
    };

    let make_kernel = |file: &str, kernel: &str| PrecompiledComputeKernel {
        file: file.into(),
        kernel: kernel.into(),
        keywords: Vec::new(),
        compiled: CompiledKernel {
            wgsl: format!("// {file}::{kernel}"),
            entry: kernel.into(),
            workgroup_size: [8, 8, 1],
            blocks: Vec::new(),
            resources: Vec::new(),
            keywords: Vec::new(),
        },
    };

    let hash_raw = "0123456789abcdef0123456789abcdef";
    let hash_unbound = "fedcba9876543210fedcba9876543210";
    let hash_mapped = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let bundle = PrecompiledShaderIndex::from_bundle(PrecompiledShaderBundle {
        device: "Metal".into(),
        unity_version: "6000.0.71f1".into(),
        shaders: Vec::new(),
        variants: Vec::new(),
        compute_kernels: vec![
            make_kernel(&format!("raw/{hash_raw}.bin"), "MainUploadScatterInstances"),
            make_kernel(
                &format!("unbound/raw/{hash_unbound}.bin"),
                "ScatterUpdateProbesMain",
            ),
            make_kernel(
                "Packages/com.unity.render-pipelines.universal/Shaders/PostProcessing/OccluderDepthDownscale.compute",
                "OccluderDepthDownscale",
            ),
        ],
    });

    // Randomized iOS Simulator and device container UUIDs must both resolve `raw/<hash>.bin`
    // and `unbound/raw/<hash>.bin` bundle keys.
    let sim_path = format!(
        "/Users/dev/Library/Developer/CoreSimulator/Devices/11111111-2222-3333-4444-555555555555/data/Containers/Bundle/Application/AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE/App.app/Data/unbound/raw/{hash_raw}.bin"
    );
    let device_path = format!(
        "/private/var/containers/Bundle/Application/99999999-8888-7777-6666-555555555555/App.app/Data/unbound/raw/{hash_raw}.bin"
    );
    let sim_hit =
        lookup_precompiled_compute_kernel(&bundle, &sim_path, "MainUploadScatterInstances", &[])
            .expect("simulator container path should resolve raw/<hash>.bin");
    assert_eq!(sim_hit.entry, "MainUploadScatterInstances");
    let dev_hit =
        lookup_precompiled_compute_kernel(&bundle, &device_path, "MainUploadScatterInstances", &[])
            .expect("device container path should resolve raw/<hash>.bin");
    assert_eq!(dev_hit.entry, "MainUploadScatterInstances");

    let unbound_prefixed_path = format!(
        "/var/containers/Bundle/Application/12345678-0000-0000-0000-000000000000/App.app/Data/unbound/raw/{hash_unbound}.bin"
    );
    let hit2 = lookup_precompiled_compute_kernel(
        &bundle,
        &unbound_prefixed_path,
        "ScatterUpdateProbesMain",
        &[],
    )
    .expect("container path should resolve unbound/raw/<hash>.bin");
    assert_eq!(hit2.entry, "ScatterUpdateProbesMain");

    // Packed iOS `Data/unbound/raw/<guid>.bin` mapped through sibling `resources.json` resolves
    // kernels indexed by their Unity asset path (`Packages/.../*.compute`).
    let temp_root =
        std::env::temp_dir().join(format!("unbound-render-ios-compute-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_root);
    let unbound_dir = temp_root.join("App.app/Data/unbound");
    std::fs::create_dir_all(unbound_dir.join("raw")).unwrap();
    std::fs::write(
        unbound_dir.join("resources.json"),
        serde_json::json!({
            "assets": {
                hash_mapped: {
                    "path": "Packages/com.unity.render-pipelines.universal/Shaders/PostProcessing/OccluderDepthDownscale.compute",
                    "raw_path": format!("raw/{hash_mapped}.bin"),
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let mapped_raw = unbound_dir.join(format!("raw/{hash_mapped}.bin"));
    let mapped_hit = lookup_precompiled_compute_kernel(
        &bundle,
        &mapped_raw.to_string_lossy(),
        "OccluderDepthDownscale",
        &[],
    )
    .expect("packed raw compute path should resolve via sibling resources.json");
    assert_eq!(mapped_hit.entry, "OccluderDepthDownscale");
    let _ = std::fs::remove_dir_all(&temp_root);

    // Negative control: unknown raw hash or wrong kernel name returns None.
    assert!(
        lookup_precompiled_compute_kernel(
            &bundle,
            "/var/containers/Bundle/Application/UUID/App.app/Data/unbound/raw/deadbeef.bin",
            "MainUploadScatterInstances",
            &[],
        )
        .is_none()
    );
    assert!(
        lookup_precompiled_compute_kernel(&bundle, &sim_path, "NonExistentKernel", &[],).is_none()
    );
}

#[test]
fn validate_buffer_size_guards_against_overflow_and_device_limit() {
    assert_eq!(validate_buffer_size(0, 256), Some(4));
    assert_eq!(validate_buffer_size(1, 256), Some(4));
    assert_eq!(validate_buffer_size(5, 256), Some(8));
    assert_eq!(validate_buffer_size(256, 256), Some(256));
    assert_eq!(validate_buffer_size(257, 256), None);
    assert_eq!(validate_buffer_size(u64::MAX, u64::MAX), None);
    assert_eq!(validate_buffer_size(u64::MAX - 2, u64::MAX), None);
}

fn make_test_renderer() -> Option<(UnityRenderer, std::sync::MutexGuard<'static, ()>)> {
    let guard = crate::gpu_test_lock();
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
    let resolver = crate::materials::Resolver::new(crate::shaderlab::ShaderIndex::scan(&[]));
    let compiled = crate::compiled::CompiledPrograms::new(None);
    let presented = Arc::new(std::sync::Mutex::new(None));
    let conventions =
        crate::executor::DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    Some((
        UnityRenderer::new(
            adapter,
            device,
            queue,
            resolver,
            compiled,
            presented,
            conventions,
            true,
            None,
        ),
        guard,
    ))
}

#[test]
fn create_buffer_exceeding_max_buffer_size_skips_cleanly_without_panicking() {
    let Some((mut renderer, _gpu_lock)) = make_test_renderer() else {
        return;
    };
    let max_size = renderer.gpu.device.limits().max_buffer_size;

    // Oversized buffer request (including u64::MAX) must NOT panic inside the render thread.
    renderer.create_buffer(7001, max_size.saturating_add(4), buffer::STRUCTURED);
    assert!(
        !renderer.resources.buffers.contains_key(&7001),
        "oversized buffer must be skipped cleanly"
    );
    renderer.create_buffer(7002, u64::MAX, buffer::CONSTANT);
    assert!(
        !renderer.resources.buffers.contains_key(&7002),
        "overflowing buffer size must be skipped cleanly"
    );

    // Control: normal buffer still creates cleanly.
    renderer.create_buffer(7003, 64, buffer::CONSTANT);
    assert!(renderer.resources.buffers.contains_key(&7003));
    assert_eq!(renderer.resources.buffers[&7003].size, 64);
}

#[test]
fn depth_copy_group_caches_by_layout_and_view_and_evicts_on_release() {
    let Some((renderer, _gpu_lock)) = make_test_renderer() else {
        return;
    };
    let device = &renderer.gpu.device;
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("depth copy test layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    });
    let desc = wgpu::TextureDescriptor {
        label: Some("depth copy test tex"),
        size: wgpu::Extent3d {
            width: 8,
            height: 8,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    };
    let tex = device.create_texture(&desc);
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());

    let mut cache = BindingCache::default();
    cache.frame(1);
    let bg1 = cache.depth_copy_group(device, &layout, &view);
    assert_eq!(cache.depth_copy_groups.len(), 1);
    cache.frame(2);
    let bg2 = cache.depth_copy_group(device, &layout, &view);
    assert_eq!(bg1, bg2, "repeated depth copy must reuse cached BindGroup");
    assert_eq!(cache.depth_copy_groups.len(), 1);

    // A bulk eviction uses storage identity, retaining unrelated cached groups.
    let changed = [device.create_texture(&desc), device.create_texture(&desc)];
    for texture in &changed {
        cache.depth_copy_group(device, &layout, &texture.create_view(&Default::default()));
    }
    assert_eq!(cache.depth_copy_groups.len(), 3);
    cache.release_textures(changed.iter());
    assert_eq!(cache.depth_copy_groups.len(), 1);
    assert_eq!(cache.depth_copy_group(device, &layout, &view), bg1);

    // Releasing the backing texture must evict its cached depth copy bind group.
    cache.release_texture(&tex);
    assert!(cache.depth_copy_groups.is_empty());

    // Idle retirement after BINDING_IDLE_FRAMES also bounds retained groups.
    let _bg3 = cache.depth_copy_group(device, &layout, &view);
    assert_eq!(cache.depth_copy_groups.len(), 1);
    cache.frame(2 + BINDING_IDLE_FRAMES);
    assert!(cache.depth_copy_groups.is_empty());
}

#[test]
fn copy_buffer_to_constant_uses_cpu_fast_path_and_lazy_gpu_sync() {
    let Some((mut renderer, _gpu_lock)) = make_test_renderer() else {
        return;
    };

    // Create two CONSTANT buffers (101, 102) and one GPU-only STRUCTURED buffer (103).
    renderer.create_buffer(101, 16, buffer::CONSTANT);
    renderer.create_buffer(102, 16, buffer::CONSTANT);
    renderer.create_buffer(103, 16, buffer::STRUCTURED);

    let mut passes = Vec::new();
    let mut open = false;
    let cpu_bytes = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
    let gpu_bytes = [42u8; 16];
    renderer.write_buffer_staged(101, 0, &cpu_bytes, &mut passes, &mut open);
    renderer.write_buffer_staged(103, 0, &gpu_bytes, &mut passes, &mut open);

    // 1. CopyBuffer from CPU-shadowed 101 -> 102: zero dirty mark, shadow updated immediately!
    let mut batch = crate::commands::CommandBatch::default();
    batch.push(crate::commands::Command::CopyBuffer {
        source: 101,
        source_offset: 0,
        destination: 102,
        destination_offset: 0,
        size: 16,
    });
    renderer.execute(batch);
    assert!(
        !renderer.shaders.compute_bindings.has_dirty_shadow_buffers(),
        "CPU-shadowed CopyBuffer must not mark dirty or require GPU readback"
    );
    assert_eq!(
        renderer.resources.buffers[&102].shadow.as_deref(),
        Some(&cpu_bytes[..])
    );

    // 2. CopyBuffer from GPU-only 103 -> 102: marks 102 dirty lazily without eager readback.
    let mut batch = crate::commands::CommandBatch::default();
    batch.push(crate::commands::Command::CopyBuffer {
        source: 103,
        source_offset: 0,
        destination: 102,
        destination_offset: 0,
        size: 16,
    });
    renderer.execute(batch);
    assert!(
        renderer.shaders.compute_bindings.is_shadow_dirty(102),
        "GPU-only CopyBuffer must defer synchronization until draw"
    );

    // Unrelated draw that does NOT bind 102 must NOT flush or clear 102's dirty state.
    renderer.sync_dirty_shadow_buffers_for_draw(0, &[], &mut passes, &mut open);
    assert!(
        renderer.shaders.compute_bindings.is_shadow_dirty(102),
        "unrelated draw must not trigger readback for unbound dirty buffer"
    );

    // Draw that DOES bind 102 lazily syncs the shadow to the GPU bytes and clears dirty state.
    let prop = PropName::intern("_TestCB");
    renderer.sync_dirty_shadow_buffers_for_draw(
        0,
        &[(prop, PropertyValue::Buffer(102))],
        &mut passes,
        &mut open,
    );
    assert!(!renderer.shaders.compute_bindings.has_dirty_shadow_buffers());
    assert_eq!(
        renderer.resources.buffers[&102].shadow.as_deref(),
        Some(&gpu_bytes[..])
    );
}
