use super::*;

/// Only single-sample, single-layer depth-format targets draw through their depth alone:
/// shadow cubemaps, arrays, volumes and multisampled depth targets keep a color image of their
/// size, which their views, bindings and resolves need.
#[test]
fn only_plain_depth_targets_drop_their_color_image() {
    let t = |format, depth_bits| crate::protocol::owned::Texture {
        format,
        depth_bits,
        ..Default::default()
    };
    let depth = t(5, 24);
    assert!(super::is_depth_only(&depth, true, 1, 1, false));
    assert!(
        !super::is_depth_only(&depth, false, 1, 1, false),
        "not a render target"
    );
    assert!(
        !super::is_depth_only(&depth, true, 4, 1, false),
        "multisampled"
    );
    assert!(
        !super::is_depth_only(&depth, true, 1, 6, false),
        "a cubemap"
    );
    assert!(!super::is_depth_only(&depth, true, 1, 4, false), "an array");
    assert!(!super::is_depth_only(&depth, true, 1, 1, true), "a volume");
    assert!(
        !super::is_depth_only(&t(5, 0), true, 1, 1, false),
        "no depth bits"
    );
    assert!(
        !super::is_depth_only(&t(4, 24), true, 1, 1, false),
        "a color format"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn vulkan_multisample_color_has_only_requested_shader_access() {
    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Some(adapter) =
        crate::device::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN))
            .into_iter()
            .next()
    else {
        eprintln!("skipped: no Vulkan adapter");
        return;
    };
    let (device, _) = crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: adapter.features()
            & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    for bound in [false, true] {
        for format in [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Rgba16Float,
        ] {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 7,
                    height: 3,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 4,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: multisample_color_usage(&device, bound),
                view_formats: &[],
            });
            let raw = unsafe { texture.as_hal::<wgpu::hal::api::Vulkan>() }.unwrap();
            assert_eq!(
                raw.raw_usage().contains(ash::vk::ImageUsageFlags::SAMPLED),
                bound
            );
            assert!(
                raw.raw_usage()
                    .contains(ash::vk::ImageUsageFlags::COLOR_ATTACHMENT)
            );
            assert_eq!(
                texture
                    .usage()
                    .contains(wgpu::TextureUsages::TEXTURE_BINDING),
                bound
            );
        }
    }
}

#[test]
fn volumes_deeper_than_wide_keep_every_level() {
    // tests/projects/texturearrays: a 4x4x16 Texture3D has 5 levels; a 4x4 array of 16
    // slices has 3.
    assert_eq!(gpu_mip_count(4, 4, 16, true, 5), 5);
    assert_eq!(gpu_mip_count(4, 4, 16, false, 5), 3);
    assert_eq!(gpu_mip_count(16, 8, 12, true, 5), 5);
    assert_eq!(gpu_mip_count(64, 64, 2, true, 99), 7);
    assert_eq!(gpu_mip_count(8, 8, 1, false, 0), 1);
}

#[test]
fn stored_depth_reads_only_where_the_sampler_opt_in_is_accepted() {
    let info = |vendor, backend| wgpu::AdapterInfo {
        name: String::new(),
        vendor,
        device: 0,
        device_type: wgpu::DeviceType::DiscreteGpu,
        device_pci_bus_id: String::new(),
        driver: String::new(),
        driver_info: String::new(),
        backend,
        subgroup_min_size: 0,
        subgroup_max_size: 0,
        transient_saves_memory: None,
        limit_bucket: None,
    };
    // NVIDIA OpenGL and Vulkan (measured); not Metal (compares as the macOS Editor does),
    // nor other vendors' drivers.
    let nv_gl = info(NVIDIA_VENDOR_ID, wgpu::Backend::Gl);
    let nv_vk = info(NVIDIA_VENDOR_ID, wgpu::Backend::Vulkan);
    let metal = info(0x106b, wgpu::Backend::Metal);
    let amd_vk = info(0x1002, wgpu::Backend::Vulkan);
    assert!(stored_depth_reads(&nv_gl));
    assert!(stored_depth_reads(&nv_vk));
    assert!(!stored_depth_reads(&metal));
    assert!(!stored_depth_reads(&amd_vk));
    // Only unmeasured non-Metal devices without stored-depth reads warn on fallback.
    assert!(!warns_stored_depth_fallback(&nv_gl));
    assert!(!warns_stored_depth_fallback(&nv_vk));
    assert!(!warns_stored_depth_fallback(&metal));
    assert!(warns_stored_depth_fallback(&amd_vk));
    // Where the device cannot read stored depth, a texture that turns comparison off still
    // compares (mode 4) instead of asking for the native state.
    assert_eq!(depth_comparison_mode(Some(false), false, false), 4);
    assert_eq!(
        depth_comparison_mode(Some(false), false, true),
        STORED_DEPTH
    );
}

#[test]
fn vulkan_shadow_sampler_uses_strict_greater_when_measured() {
    // OpenGL Core (non-reversed Z): LessEqual.
    assert_eq!(
        sampler_compare_function(4, false, false),
        Some(wgpu::CompareFunction::LessEqual)
    );
    // Unity 6000.0 Vulkan (reversed Z): strict Greater.
    assert_eq!(
        sampler_compare_function(4, true, true),
        Some(wgpu::CompareFunction::Greater)
    );
    // Unity 6000.0 Metal (reversed Z) and unmeasured release families: GreaterEqual.
    assert_eq!(
        sampler_compare_function(4, true, false),
        Some(wgpu::CompareFunction::GreaterEqual)
    );
    assert_eq!(sampler_compare_function(0, true, true), None);
    assert_eq!(
        sampler_compare_function(STORED_DEPTH, true, true),
        Some(wgpu::CompareFunction::LessEqual)
    );
}

#[test]
fn uses_vulkan_strict_shadow_compare_requires_vulkan_backend() {
    use unbound_graphics::GraphicsDevice;

    // Android GLES3 runs wgpu's GL backend with Vulkan reversed-Z shader/clip conventions:
    // comparison samplers must stay inclusive (`GreaterEqual` / `GL_GEQUAL`), never `GL_GREATER`.
    let gles_strict =
        uses_vulkan_strict_shadow_compare(true, GraphicsDevice::Vulkan, wgpu::Backend::Gl);
    assert!(!gles_strict);
    assert_eq!(
        sampler_compare_function(4, true, gles_strict),
        Some(wgpu::CompareFunction::GreaterEqual)
    );

    // Controls: measured Vulkan on a real Vulkan backend keeps strict `Greater`; unmeasured
    // release families, OpenGL Core, and Metal keep `mirror_compare`.
    let vk_strict =
        uses_vulkan_strict_shadow_compare(true, GraphicsDevice::Vulkan, wgpu::Backend::Vulkan);
    assert!(vk_strict);
    assert_eq!(
        sampler_compare_function(4, true, vk_strict),
        Some(wgpu::CompareFunction::Greater)
    );
    assert!(!uses_vulkan_strict_shadow_compare(
        false,
        GraphicsDevice::Vulkan,
        wgpu::Backend::Vulkan
    ));
    assert!(!uses_vulkan_strict_shadow_compare(
        true,
        GraphicsDevice::OpenGLCore,
        wgpu::Backend::Gl
    ));
    assert!(!uses_vulkan_strict_shadow_compare(
        true,
        GraphicsDevice::Metal,
        wgpu::Backend::Metal
    ));
    assert!(!uses_vulkan_strict_shadow_compare(
        true,
        GraphicsDevice::Vulkan,
        wgpu::Backend::Dx12
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn metal_sampler_permits_anisotropic_nearest_mip_without_lod_bias() {
    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Some(adapter) = crate::device::block_on(instance.enumerate_adapters(wgpu::Backends::METAL))
        .into_iter()
        .next()
    else {
        return;
    };
    let (device, _queue) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("metal sampler nearest-mip test"),
            required_features: wgpu::Features::empty(),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("Metal device");

    assert!(device.native_sampler_anisotropic_nearest_mip());
    assert_eq!(device.native_sampler_lod_bias_limit(), None);

    // Bilinear (filter=1, nearest mip) with forced anisotropy (aniso=9) succeeds cleanly.
    let guard = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let key = SamplerKey {
        filter: 1,
        wrap_u: 0,
        wrap_v: 0,
        wrap_w: 0,
        compare: 0,
        aniso: 9,
        base_level_only: false,
        lod_bias_bits: 0,
    };
    let _sampler = create_sampler(&device, key, true, false);
    assert!(
        crate::device::block_on(guard.pop()).is_none(),
        "Metal should allow Nearest mipmap filter with anisotropy_clamp > 1 at zero LOD bias"
    );

    // Nonzero LOD bias on Metal must still fail validation.
    let guard = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let desc = wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        anisotropy_clamp: 9,
        ..Default::default()
    };
    let _biased = device.create_sampler_with_texture_comparison(&desc, 1.0, [false; 3], false);
    assert!(
        crate::device::block_on(guard.pop()).is_some(),
        "Metal must still reject nonzero sampler LOD bias"
    );
}

#[test]
fn nh_roughness_lut_matches_brdf3_table_shape_and_bounds() {
    let tex = nh_roughness_lut();
    assert_eq!((tex.width, tex.height), (256, 64));
    assert_eq!(tex.format, texture_format::SRGB_RGBA8);
    assert_eq!((tex.filter_mode, tex.wrap_u, tex.wrap_v), (1, 1, 1));
    assert_eq!(tex.data.len(), 256 * 64 * 4);
    let at = |x: usize, y: usize| tex.data[(y * 256 + x) * 4];
    // Zero highlight at R.L == 0.
    assert_eq!(at(0, 63), 0);
    assert_eq!(at(0, 10), 0);
    // Zero roughness right edge is attenuated to avoid a sharp spike at roughness == 0.
    assert_eq!(at(255, 0), 0);
    // High roughness (Smoothness == 0) has a small non-zero specular value, not 0.5/1.0.
    assert_eq!(at(255, 63), 4);
    // Smooth surfaces peak higher than fully rough surfaces at R.L == 1.
    assert!(at(255, 10) > at(255, 63));
}

#[test]
fn depth_format_falls_back_to_24bit_fixed_when_float_depth_clip_broken() {
    use crate::protocol::{DEPTH24_BITS, DEPTH32_STENCIL_BITS};
    use wgpu::TextureFormat as F;

    let normal = NormFormatCaps::NONE;
    assert_eq!(depth_format_for_bits(true, 16, &normal), F::Depth16Unorm);
    assert_eq!(
        depth_format_for_bits(true, DEPTH24_BITS, &normal),
        F::Depth24Plus
    );
    assert_eq!(
        depth_format_for_bits(true, 24, &normal),
        F::Depth24PlusStencil8
    );
    assert_eq!(depth_format_for_bits(true, 32, &normal), F::Depth32Float);
    assert_eq!(
        depth_format_for_bits(true, DEPTH32_STENCIL_BITS, &normal),
        F::Depth32FloatStencil8
    );
    assert_eq!(
        depth_format_for_bits(false, DEPTH32_STENCIL_BITS, &normal),
        F::Depth24PlusStencil8
    );

    // When only Depth32Float breaks frustum Z-clipping, only depth-only 32-bit downgrades.
    let avoid_32f = NormFormatCaps {
        avoid_depth32f: true,
        ..NormFormatCaps::NONE
    };
    assert_eq!(depth_format_for_bits(true, 32, &avoid_32f), F::Depth24Plus);
    assert_eq!(
        depth_format_for_bits(true, DEPTH32_STENCIL_BITS, &avoid_32f),
        F::Depth32FloatStencil8
    );

    // When only Depth32FloatStencil8 breaks frustum Z-clipping, only 32F+S8 downgrades.
    let avoid_32fs8 = NormFormatCaps {
        avoid_depth32f_stencil8: true,
        ..NormFormatCaps::NONE
    };
    assert_eq!(
        depth_format_for_bits(true, 32, &avoid_32fs8),
        F::Depth32Float
    );
    assert_eq!(
        depth_format_for_bits(true, DEPTH32_STENCIL_BITS, &avoid_32fs8),
        F::Depth24PlusStencil8
    );

    // When both float depth formats break Z-clipping, both downgrade to 24-bit fixed-point
    // while keeping depth-only vs depth+stencil separation intact.
    let avoid_both = NormFormatCaps {
        avoid_depth32f: true,
        avoid_depth32f_stencil8: true,
        ..NormFormatCaps::NONE
    };
    assert_eq!(
        depth_format_for_bits(true, 16, &avoid_both),
        F::Depth16Unorm
    );
    assert_eq!(
        depth_format_for_bits(true, DEPTH24_BITS, &avoid_both),
        F::Depth24Plus
    );
    assert_eq!(
        depth_format_for_bits(true, 24, &avoid_both),
        F::Depth24PlusStencil8
    );
    assert_eq!(depth_format_for_bits(true, 32, &avoid_both), F::Depth24Plus);
    assert_eq!(
        depth_format_for_bits(true, DEPTH32_STENCIL_BITS, &avoid_both),
        F::Depth24PlusStencil8
    );
}

#[test]
fn evaluate_float_depth_clip_readback_handles_clip_leak_and_inconclusive() {
    // Positive control drew, both out-of-frustum quads clipped.
    assert_eq!(evaluate_float_depth_clip_readback(255, 0, 0), Some(true));
    // Below-zero (z < 0, reversed-Z far plane) leaked through unclipped.
    assert_eq!(evaluate_float_depth_clip_readback(255, 255, 0), Some(false));
    // Above-one (z > 1, standard far / reversed-Z near plane) leaked through unclipped.
    assert_eq!(evaluate_float_depth_clip_readback(255, 0, 255), Some(false));
    // Both out-of-frustum quads leaked through unclipped.
    assert_eq!(
        evaluate_float_depth_clip_readback(255, 255, 255),
        Some(false)
    );
    // Positive control failed to draw -> inconclusive (None), callers must not falsely downgrade.
    assert_eq!(evaluate_float_depth_clip_readback(0, 0, 0), None);
    assert_eq!(evaluate_float_depth_clip_readback(0, 255, 255), None);
}
