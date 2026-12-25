use super::*;

#[test]
fn float32_render_targets_downgrade_only_when_unfilterable_and_not_random_write() {
    let caps_no_f32 = super::NormFormatCaps {
        float32_filterable: false,
        view_formats: false,
        ..super::NormFormatCaps::NONE
    };
    let caps_f32 = super::NormFormatCaps {
        float32_filterable: true,
        view_formats: true,
        ..super::NormFormatCaps::NONE
    };
    let rt = |format, random_write| crate::protocol::owned::Texture {
        format,
        render_target: true,
        random_write,
        ..Default::default()
    };

    assert_eq!(
        super::texture_storage(&rt(6, false), 1, &caps_no_f32).format,
        wgpu::TextureFormat::R16Float
    );
    assert_eq!(
        super::texture_storage(&rt(10, false), 1, &caps_no_f32).format,
        wgpu::TextureFormat::Rg16Float
    );
    assert_eq!(
        super::texture_storage(&rt(9, false), 1, &caps_no_f32).format,
        wgpu::TextureFormat::Rgba16Float
    );
    // random_write storage textures keep their exact 32-bit float layout.
    assert_eq!(
        super::texture_storage(&rt(9, true), 1, &caps_no_f32).format,
        wgpu::TextureFormat::Rgba32Float
    );
    // Adapters supporting FLOAT32_FILTERABLE keep 32-bit float render targets.
    assert_eq!(
        super::texture_storage(&rt(6, false), 1, &caps_f32).format,
        wgpu::TextureFormat::R32Float
    );
    assert_eq!(
        super::texture_storage(&rt(9, false), 1, &caps_f32).format,
        wgpu::TextureFormat::Rgba32Float
    );
    // Sampled non-render-target float32 textures (e.g. UI Toolkit shader-info textures) also
    // downgrade to filterable 16-bit float when FLOAT32_FILTERABLE is unavailable.
    let sampled_rgba32f = crate::protocol::owned::Texture {
        format: 9,
        render_target: false,
        random_write: false,
        ..Default::default()
    };
    assert_eq!(
        super::texture_storage(&sampled_rgba32f, 1, &caps_no_f32).format,
        wgpu::TextureFormat::Rgba16Float
    );
    // R16Float / Rg16Float storage textures upgrade when the device lacks 16-bit float storage.
    assert_eq!(
        super::texture_storage(&rt(11, true), 1, &caps_no_f32).format,
        wgpu::TextureFormat::R32Float
    );
    assert_eq!(
        super::texture_storage(&rt(12, true), 1, &caps_no_f32).format,
        wgpu::TextureFormat::Rgba16Float
    );
}

#[test]
fn resolve_msaa_samples_clamps_to_supported_device_counts() {
    let ios_sim = NormFormatCaps {
        msaa_sample_mask: 1 | 4,
        ..NormFormatCaps::NONE
    };
    assert_eq!(ios_sim.resolve_msaa_samples(1), 1);
    assert_eq!(ios_sim.resolve_msaa_samples(2), 1);
    assert_eq!(ios_sim.resolve_msaa_samples(3), 4);
    assert_eq!(ios_sim.resolve_msaa_samples(4), 4);
    assert_eq!(ios_sim.resolve_msaa_samples(8), 4);

    let no_msaa = NormFormatCaps {
        msaa_sample_mask: 1,
        ..NormFormatCaps::NONE
    };
    assert_eq!(no_msaa.resolve_msaa_samples(2), 1);
    assert_eq!(no_msaa.resolve_msaa_samples(4), 1);
    assert_eq!(no_msaa.resolve_msaa_samples(8), 1);

    let up_to_4 = NormFormatCaps {
        msaa_sample_mask: 1 | 2 | 4,
        ..NormFormatCaps::NONE
    };
    assert_eq!(up_to_4.resolve_msaa_samples(2), 2);
    assert_eq!(up_to_4.resolve_msaa_samples(4), 4);
    assert_eq!(up_to_4.resolve_msaa_samples(8), 4);

    assert_eq!(NormFormatCaps::NONE.resolve_msaa_samples(2), 2);
    assert_eq!(NormFormatCaps::NONE.resolve_msaa_samples(8), 8);
}

#[test]
fn screen_ordered_textures_are_stored_blue_first() {
    use wgpu::TextureFormat as F;
    assert_eq!(screen_ordered(F::Rgba8Unorm, true), F::Bgra8Unorm);
    assert_eq!(screen_ordered(F::Rgba8Unorm, false), F::Rgba8Unorm);
    assert_eq!(screen_ordered(F::Rgba16Float, true), F::Rgba16Float);
    let mut stand_in = packet(0, true, false);
    stand_in.screen_order = true;
    let storage = texture_storage(&stand_in, 1, &norm_format_caps());
    assert_eq!(
        screen_ordered(storage.format, stand_in.screen_order),
        F::Bgra8Unorm
    );
}

#[test]
fn norm_codes_keep_their_precision() {
    use wgpu::TextureFormat as F;
    let caps = full_caps();
    for rt in [false, true] {
        for (code, format, bytes) in [
            (13, F::Rg16Unorm, 4),
            (14, F::Rgba16Unorm, 8),
            (15, F::Rgb10a2Unorm, 4),
            (16, F::R16Unorm, 2),
            (35, F::R8Snorm, 1),
            (36, F::Rg8Snorm, 2),
            (37, F::Rgba8Snorm, 4),
        ] {
            assert_eq!(
                stored(code, rt, false, if rt { 4 } else { 1 }, &caps),
                TextureStorage {
                    format,
                    bytes_per_pixel: bytes,
                    fallback: None
                },
                "code {code}, render target {rt}"
            );
        }
    }
    // The codes before them are stored as they were.
    for (code, format) in [
        (0, F::Rgba8Unorm),
        (1, F::Rgba8Unorm),
        (2, F::Rgba16Float),
        (4, F::Rg11b10Ufloat),
        (6, F::R32Float),
        (9, F::Rgba32Float),
        (10, F::Rg32Float),
        (11, F::R16Float),
        (12, F::Rg16Float),
    ] {
        let s = stored(code, true, false, 1, &caps);
        assert_eq!((s.format, s.fallback), (format, None), "code {code}");
    }
    // Packed 11/11/10 floats where the device draws into them, by the format's features;
    // else, and for a texture kernels write, half floats.
    let unpacked = NormFormatCaps {
        packed_float_target: false,
        ..caps
    };
    assert_eq!(stored(4, true, false, 1, &unpacked).format, F::Rgba16Float);
    assert_eq!(stored(4, true, true, 1, &caps).format, F::Rgba16Float);
}

/// One- and two-channel 8-bit uploads keep their channels.
#[test]
fn one_and_two_channel_codes_keep_their_channels() {
    for (code, format, bytes) in [
        (texture_format::R8_UNORM, wgpu::TextureFormat::R8Unorm, 1),
        (texture_format::RG8_UNORM, wgpu::TextureFormat::Rg8Unorm, 2),
    ] {
        let s = stored(code, false, false, 1, &full_caps());
        assert_eq!((s.format, s.bytes_per_pixel), (format, bytes));
        assert!(s.fallback.is_none());
        assert_eq!(texture_format::byte_texel(code), bytes as usize);
        // Render textures of the format share it (copies between them and textures).
        assert_eq!(stored(code, true, false, 4, &full_caps()).format, format);
        let none = NormFormatCaps {
            r8: None,
            rg8: None,
            ..full_caps()
        };
        let s = stored(code, false, false, 1, &none);
        assert_eq!(
            (s.format, s.bytes_per_pixel),
            (wgpu::TextureFormat::Rgba8Unorm, 4)
        );
        assert!(matches!(s.fallback, Some(FormatFallback::Unsupported(_))));
    }
}

#[test]
fn alpha8_uses_single_channel_r8_when_swizzle_and_r8_supported() {
    let caps = full_caps();
    let s = stored(texture_format::ALPHA8, false, false, 1, &caps);
    assert_eq!(
        (s.format, s.bytes_per_pixel),
        (wgpu::TextureFormat::R8Unorm, 1)
    );
    assert!(s.fallback.is_none());

    let no_swizzle = NormFormatCaps {
        alpha_swizzle: false,
        ..caps
    };
    let fallback_swizzle = stored(texture_format::ALPHA8, false, false, 1, &no_swizzle);
    assert_eq!(
        (fallback_swizzle.format, fallback_swizzle.bytes_per_pixel),
        (wgpu::TextureFormat::Rgba8Unorm, 4)
    );

    let no_r8 = NormFormatCaps { r8: None, ..caps };
    let fallback_r8 = stored(texture_format::ALPHA8, false, false, 1, &no_r8);
    assert_eq!(
        (fallback_r8.format, fallback_r8.bytes_per_pixel),
        (wgpu::TextureFormat::Rgba8Unorm, 4)
    );
    assert!(matches!(
        fallback_r8.fallback,
        Some(FormatFallback::Unsupported(_))
    ));
}

#[test]
fn unknown_codes_are_rejected() {
    for code in [-1, texture_format::RGB16_SNORM + 1, 99, i32::MAX] {
        let s = stored(code, true, false, 1, &full_caps());
        assert_eq!(s.format, wgpu::TextureFormat::Rgba8Unorm);
        assert!(
            matches!(s.fallback, Some(FormatFallback::Unknown(_))),
            "code {code}: {:?}",
            s.fallback
        );
    }
    assert!(norm_format(12, &full_caps(), true, false, 1).is_err());
}

#[test]
fn packed_unsigned_targets_kernels_cannot_write_are_kept_wide() {
    let code = texture_format::RGB10A2_UINT;
    let caps = NormFormatCaps {
        packed_integer_storage: false,
        ..full_caps()
    };
    // A target kernels write, on a device that cannot let them (Metal): four unsigned
    // 32-bit channels, warned, where it panicked before.
    let wide = stored(code, true, true, 1, &caps);
    assert_eq!(wide.format, wgpu::TextureFormat::Rgba32Uint);
    assert_eq!(wide.bytes_per_pixel, 16);
    assert!(
        matches!(&wide.fallback, Some(FormatFallback::Unsupported(why)) if why.contains("Rgb10a2Uint")),
        "{:?}",
        wide.fallback
    );
    // Without random writes, or where kernels may write it, the format itself.
    for (rw, caps) in [(false, caps), (true, full_caps())] {
        let own = stored(code, true, rw, 1, &caps);
        assert_eq!(
            (own.format, own.bytes_per_pixel),
            (wgpu::TextureFormat::Rgb10a2Uint, 4)
        );
        assert!(own.fallback.is_none());
    }
}

#[test]
fn norm16_without_the_device_feature_falls_back_to_rgba8() {
    let caps = NormFormatCaps {
        r16: None,
        rg16: None,
        rgba16: None,
        rgb10a2: full(),
        r8snorm: full(),
        rg8snorm: full(),
        rgba8snorm: full(),
        r8: full(),
        rg8: full(),
        integer_storage: 0,
        packed_float_target: false,
        ..NormFormatCaps::NONE
    };
    for code in [13, 14, 16] {
        let s = stored(code, true, false, 1, &caps);
        assert_eq!(s.format, wgpu::TextureFormat::Rgba8Unorm, "code {code}");
        assert_eq!(s.bytes_per_pixel, 4);
        assert!(
            matches!(&s.fallback, Some(FormatFallback::Unsupported(why)) if why.contains("TEXTURE_FORMAT_16BIT_NORM")),
            "code {code}: {:?}",
            s.fallback
        );
    }
    assert_eq!(
        stored(15, true, false, 1, &caps).format,
        wgpu::TextureFormat::Rgb10a2Unorm
    );
    // Before the renderer reads the device, every one of them falls back.
    for code in [13, 14, 15, 16, 35, 36, 37] {
        assert!(
            stored(code, false, false, 1, &NormFormatCaps::NONE)
                .fallback
                .is_some()
        );
    }
}

/// WebGPU's guaranteed features (no adapter-specific ones) do not let 16-bit normalized
/// formats be drawn into: plain textures fall back too, so copies between them and render
/// textures of the format keep working.
#[test]
fn norm_formats_follow_the_devices_format_features() {
    use wgpu::{Features, TextureFormat as F};
    let guaranteed = |f: F, features: Features| Some(f.guaranteed_format_features(features));
    let caps = NormFormatCaps {
        r16: guaranteed(F::R16Unorm, Features::TEXTURE_FORMAT_16BIT_NORM),
        rg16: guaranteed(F::Rg16Unorm, Features::TEXTURE_FORMAT_16BIT_NORM),
        rgba16: guaranteed(F::Rgba16Unorm, Features::TEXTURE_FORMAT_16BIT_NORM),
        rgb10a2: guaranteed(F::Rgb10a2Unorm, Features::empty()),
        r8snorm: guaranteed(F::R8Snorm, Features::empty()),
        rg8snorm: guaranteed(F::Rg8Snorm, Features::empty()),
        rgba8snorm: guaranteed(F::Rgba8Snorm, Features::empty()),
        r8: full(),
        rg8: full(),
        integer_storage: 0,
        packed_float_target: false,
        ..NormFormatCaps::NONE
    };
    for code in [13, 14, 16] {
        for rt in [false, true] {
            assert_eq!(stored(code, rt, false, 1, &caps).format, F::Rgba8Unorm);
        }
    }
    // 10-10-10-2 is drawn into, blended and resolved at 4 samples everywhere, but not at 2
    // or as storage unless the adapter says so.
    assert_eq!(stored(15, true, false, 4, &caps).format, F::Rgb10a2Unorm);
    assert_eq!(stored(15, true, false, 2, &caps).format, F::Rgba8Unorm);
    assert_eq!(stored(15, true, true, 1, &caps).format, F::Rgba8Unorm);
}

/// Kernels write every one of the formats where the device lets them read and write it.
#[test]
fn kernels_write_the_formats_the_device_stores_for_them() {
    use wgpu::TextureFormat as F;
    let caps = full_caps();
    for (code, format, bytes) in [
        (13, F::Rg16Unorm, 4),
        (14, F::Rgba16Unorm, 8),
        (15, F::Rgb10a2Unorm, 4),
        (16, F::R16Unorm, 2),
    ] {
        assert_eq!(
            stored(code, true, true, 1, &caps),
            TextureStorage {
                format,
                bytes_per_pixel: bytes,
                fallback: None
            },
            "code {code}"
        );
    }
}

/// Where the device cannot let kernels read and write a format (no storage binding, or
/// read-only/write-only access only), its RW render textures fall back, loudly; the same
/// format without kernel writes is kept.
#[test]
fn kernel_writes_follow_the_devices_storage_features() {
    use wgpu::{TextureFormatFeatureFlags as Flags, TextureUsages as U};
    let without = |usages: U, flags: Flags| {
        Some(wgpu::TextureFormatFeatures {
            allowed_usages: U::all() - usages,
            flags: Flags::all() - flags,
        })
    };
    for features in [
        without(U::STORAGE_BINDING, Flags::empty()),
        without(U::empty(), Flags::STORAGE_READ_WRITE),
        without(U::empty(), Flags::STORAGE_WRITE_ONLY),
    ] {
        let caps = NormFormatCaps {
            r16: features,
            rg16: features,
            rgba16: features,
            rgb10a2: features,
            r8snorm: features,
            rg8snorm: features,
            rgba8snorm: features,
            r8: full(),
            rg8: full(),
            integer_storage: 0,
            packed_float_target: false,
            ..NormFormatCaps::NONE
        };
        for code in [13, 14, 15, 16] {
            let s = stored(code, true, true, 1, &caps);
            assert_eq!(s.format, wgpu::TextureFormat::Rgba8Unorm, "code {code}");
            assert!(
                matches!(&s.fallback, Some(FormatFallback::Unsupported(why)) if why.contains("kernels read and write")),
                "code {code}: {:?}",
                s.fallback
            );
            assert_eq!(stored(code, true, false, 1, &caps).fallback, None);
        }
    }
    // Without TEXTURE_FORMAT_16BIT_NORM, kernels cannot write the 16-bit formats either.
    let caps = NormFormatCaps {
        r16: None,
        rg16: None,
        rgba16: None,
        rgb10a2: full(),
        r8snorm: full(),
        rg8snorm: full(),
        rgba8snorm: full(),
        r8: full(),
        rg8: full(),
        integer_storage: 0,
        packed_float_target: false,
        ..NormFormatCaps::NONE
    };
    for code in [13, 14, 16] {
        assert!(
            matches!(&stored(code, true, true, 1, &caps).fallback, Some(FormatFallback::Unsupported(why)) if why.contains("TEXTURE_FORMAT_16BIT_NORM")),
            "code {code}"
        );
    }
    // WebGPU's guaranteed features give the 16-bit formats read-only/write-only storage but
    // no drawing into them: they fall back, kernel writes or not.
    let guaranteed = |f: wgpu::TextureFormat| {
        Some(f.guaranteed_format_features(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM))
    };
    let caps = NormFormatCaps {
        r16: guaranteed(wgpu::TextureFormat::R16Unorm),
        rg16: guaranteed(wgpu::TextureFormat::Rg16Unorm),
        rgba16: guaranteed(wgpu::TextureFormat::Rgba16Unorm),
        rgb10a2: full(),
        r8snorm: full(),
        rg8snorm: full(),
        rgba8snorm: full(),
        r8: full(),
        rg8: full(),
        integer_storage: 0,
        packed_float_target: false,
        ..NormFormatCaps::NONE
    };
    for code in [13, 14, 16] {
        assert_eq!(
            stored(code, true, true, 1, &caps).format,
            wgpu::TextureFormat::Rgba8Unorm
        );
    }
}

#[test]
fn integer_codes_are_stored_in_their_own_format() {
    use wgpu::TextureFormat as F;
    for (channels, bits, signed, format) in [
        (1, 8, false, F::R8Uint),
        (1, 8, true, F::R8Sint),
        (1, 32, true, F::R32Sint),
        (2, 16, true, F::Rg16Sint),
        (4, 16, false, F::Rgba16Uint),
        (4, 32, false, F::Rgba32Uint),
        (4, 32, true, F::Rgba32Sint),
    ] {
        let code = texture_format::integer(channels, bits, signed);
        assert_eq!(integer_format(code), Some(format));
        assert_eq!(integer_code(format), Some(code));
        assert!(is_integer(format));
        let s = stored(code, true, true, 1, &full_caps());
        assert_eq!((s.format, s.fallback), (format, None), "code {code}");
        assert_eq!(s.bytes_per_pixel, format.block_copy_size(None).unwrap());
    }
    assert_eq!(
        texture_format::integer(4, 32, true),
        texture_format::INTEGER_LAST
    );
    assert!(!is_integer(F::Rgba8Unorm) && integer_code(F::Rgba8Unorm).is_none());
    // Kernels write a format the device cannot store into as four 32-bit channels.
    let code = texture_format::integer(1, 8, true);
    let s = stored(code, true, true, 1, &NormFormatCaps::NONE);
    assert_eq!(s.format, F::Rgba32Sint);
    assert!(matches!(s.fallback, Some(FormatFallback::Unsupported(_))));
    assert_eq!(
        stored(code, true, false, 1, &NormFormatCaps::NONE).format,
        F::R8Sint
    );
}

#[test]
fn storage_binding_compatibility_guard_and_rgb16_snorm_random_write_fallback() {
    use wgpu::TextureFormat as F;
    let empty_caps = NormFormatCaps::default();
    // Guaranteed storage formats are always allowed.
    assert!(format_supports_storage_binding(
        F::Rgba8Unorm,
        wgpu::Features::empty(),
        &empty_caps
    ));
    assert!(format_supports_storage_binding(
        F::Rgba16Float,
        wgpu::Features::empty(),
        &empty_caps
    ));
    // Formats without STORAGE_BINDING support (e.g. sRGB, compressed, BGRA8 without feature,
    // RG11B10, R16Float without adapter cap) must report false so upload_texture never panics.
    assert!(!format_supports_storage_binding(
        F::Rgba8UnormSrgb,
        wgpu::Features::empty(),
        &empty_caps
    ));
    assert!(!format_supports_storage_binding(
        F::Bgra8Unorm,
        wgpu::Features::empty(),
        &empty_caps
    ));
    assert!(format_supports_storage_binding(
        F::Bgra8Unorm,
        wgpu::Features::BGRA8UNORM_STORAGE,
        &empty_caps
    ));
    assert!(!format_supports_storage_binding(
        F::Rg11b10Ufloat,
        wgpu::Features::empty(),
        &empty_caps
    ));
    assert!(!format_supports_storage_binding(
        F::Bc7RgbaUnorm,
        wgpu::Features::empty(),
        &empty_caps
    ));
    assert!(!format_supports_storage_binding(
        F::R16Float,
        wgpu::Features::empty(),
        &empty_caps
    ));

    // RGB16_SNORM with random_write must degrade cleanly via fallback instead of asserting.
    let p = packet(texture_format::RGB16_SNORM, true, true);
    let storage = texture_storage(&p, 1, &empty_caps);
    assert_eq!(storage.format, F::Rgba8Unorm);
    assert!(storage.fallback.is_some());

    // End-to-end GPU allocation must not panic for RGB16_SNORM + random_write or bgra + random_write.
    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    if let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        && let Ok((device, queue)) =
            crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    {
        let gpu_tex = upload_texture(&device, &queue, None, &p, 1);
        assert_eq!(gpu_tex.texture.format(), F::Rgba8Unorm);
        assert!(gpu_tex.random_write);

        // A render target with random_write and screen_order=true when BGRA8UNORM_STORAGE is
        // absent must stay on Rgba8Unorm (with screen_order=false) instead of panicking.
        let mut bgra_rw = packet(0, true, true);
        bgra_rw.screen_order = true;
        let gpu_bgra = upload_texture(&device, &queue, None, &bgra_rw, 2);
        assert!(gpu_bgra.random_write);
        assert_eq!(
            gpu_bgra.screen_order,
            gpu_bgra.texture.format() == F::Bgra8Unorm
        );
    }
}
