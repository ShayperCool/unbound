use super::*;

#[test]
fn half_floats() {
    assert_eq!(f32_to_f16(0.0), 0);
    assert_eq!(f32_to_f16(1.0), 0x3c00);
    assert_eq!(f32_to_f16(-2.0), 0xc000);
    assert_eq!(f32_to_f16(0.5), 0x3800);
    assert_eq!(f32_to_f16(65504.0), 0x7bff);
    assert_eq!(f32_to_f16(1e9), 0x7c00);
    // Rounding up past the mantissa's last step carries into the exponent (a baked lightmap
    // texel just below 0.5 read 0.25, tests/projects/urp lightmap_shadowmask).
    let below = |v: f32| f32::from_bits(v.to_bits() - 1);
    assert_eq!(f32_to_f16(below(0.5)), 0x3800);
    assert_eq!(f32_to_f16(below(2.0)), 0x4000);
    assert_eq!(f32_to_f16(-below(1.0)), 0xbc00);
    assert_eq!(f32_to_f16(65520.0), 0x7c00);
    assert_eq!(f32_to_f16(below(6.1035156e-5)), 0x0400);
    for bits in (0u16..0x7c00).step_by(7) {
        assert_eq!(f32_to_f16(f16_to_f32(bits)), bits, "{bits:#x}");
    }
}

/// A screen camera's stand-in is stored blue first as the screen is; other storages, and
/// textures not so marked, keep theirs.
/// The measured packed levels (tests/projects/samplerstates Packed.*): draws keep the top
/// bits of the 8-bit value, a Vulkan clear rounds.
#[test]
fn packed_levels_widen_by_repeating_their_bits() {
    assert_eq!(widen_bits(8, 5), 66);
    assert_eq!(widen_bits(31, 6), 125);
    assert_eq!(widen_bits(12, 6), 48);
    assert_eq!(widen_bits(6, 5), 49);
    assert_eq!(widen_bits(1, 1), 255);
    assert_eq!(widen_bits(0, 1), 0);
    assert_eq!(widen_bits(15, 4), 255);
    let clear = packed_clear([0.25, 0.5, 0.3, 0.7], PACKED_565_BITS, false);
    assert_eq!(
        clear.map(|v| (v * 255.0).round() as u32),
        [66, 130, 74, 255]
    );
    let clear = packed_clear([0.25, 0.5, 0.3, 0.7], PACKED_5551_BITS, false);
    assert_eq!(
        clear.map(|v| (v * 255.0).round() as u32),
        [66, 132, 74, 255]
    );
}

/// Where the device's writes round (Metal), each channel is the nearest of its levels, read
/// as `level / (2^bits - 1)` (tests/projects/samplerstates `metal.jsonl` Packed.*: 0.25, 0.5,
/// 0.3, 0.7 cleared read 8/31, 16/31, 9/31, 1 in a 1-5-5-5 target, 4/15, 8/15, 5/15, 11/15 in a
/// 4-4-4-4 one); the 8-bit store keeps the nearest byte. 4-bit levels are exact bytes (255 is
/// 17 * 15), 5- and 6-bit ones are not, and rounding differs from repeating the bits.
#[test]
fn rounded_levels_keep_the_nearest_byte() {
    for bits in [1, 4, 5, 6] {
        let levels = (1u32 << bits) - 1;
        for level in 0..=levels {
            let exact = level as f64 * 255.0 / levels as f64;
            assert!(
                (level_byte(level, bits) as f64 - exact).abs() <= 0.5,
                "{level}/{levels}"
            );
        }
    }
    for level in 0..=15 {
        assert_eq!(level_byte(level, 4), level * 17);
        assert_eq!(level_byte(level, 4), widen_bits(level, 4));
    }
    assert_eq!(level_byte(3, 5), 25);
    assert_eq!(widen_bits(3, 5), 24);
    assert_eq!(level_byte(11, 6), 45);
    let clear = packed_clear([0.25, 0.5, 0.3, 0.7], PACKED_5551_BITS, true);
    assert_eq!(
        clear.map(|v| (v * 255.0).round() as u32),
        [66, 132, 74, 255]
    );
    let clear = packed_clear([0.25, 0.5, 0.3, 0.7], PACKED_4444_BITS, true);
    assert_eq!(
        clear.map(|v| (v * 255.0).round() as u32),
        [68, 136, 85, 187]
    );
    assert_eq!(packed_bits(owned::PACKED_4444), Some(PACKED_4444_BITS));
    assert_eq!(packed_bits(0), None);
}

#[test]
fn snorm_texels_keep_their_sign() {
    use wgpu::TextureFormat as F;
    let floats = |v: [f32; 4]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
    // Clamped to [-1, 1], nearest of 255 steps; NaN stores 0.
    let data = floats([-1.5, -0.5, 0.25, f32::NAN]);
    assert_eq!(norm_texels(F::Rgba8Snorm, &data), [0x81, 0xc0, 0x20, 0]);
    assert_eq!(norm_texels(F::Rg8Snorm, &data), [0x81, 0xc0]);
    assert_eq!(norm_texels(F::R8Snorm, &data), [0x81]);
    // Read back: -128 reads -1 as -127 does; one-channel formats read (r, 0, 0, 1).
    assert_eq!(
        norm_texel_to_f32(F::Rgba8Snorm, &[0x80, 0x81, 0x7f, 0], false),
        Some([-1.0, -1.0, 1.0, 0.0])
    );
    assert_eq!(
        norm_texel_to_f32(F::R8Snorm, &[0xc0], false),
        Some([-64.0 / 127.0, 0.0, 0.0, 1.0])
    );
    assert_eq!(norm_texel_to_f32(F::Rg8Snorm, &[0x7f], false), None);
}

#[test]
fn unorm16_float_readback_rounds_the_reciprocal_before_multiplying() {
    use wgpu::TextureFormat as F;
    let pixel = [0u16, 1028, 32768, u16::MAX].map(u16::to_le_bytes).concat();
    let rgba = norm_texel_to_f32(F::Rgba16Unorm, &pixel, true).unwrap();
    assert_eq!(
        rgba.map(f32::to_bits),
        [0, 0x3c808080, 0x3f000080, 0x3f800000]
    );
    let legacy = norm_texel_to_f32(F::Rgba16Unorm, &pixel, false).unwrap();
    assert_eq!(legacy[1].to_bits(), 0x3c808081);
}

#[test]
fn norm_texels_round_to_the_nearest_step() {
    use wgpu::TextureFormat as F;
    let data = floats(&[[0.0, 0.5, 1.0, 1.0], [-1.0, 2.0, f32::NAN, 0.25]]);
    let u16s = |bytes: Vec<u8>| -> Vec<u16> {
        bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect()
    };
    assert_eq!(
        u16s(norm_texels(F::Rgba16Unorm, &data)),
        [0, 32768, 65535, 65535, 0, 65535, 0, 16384]
    );
    assert_eq!(u16s(norm_texels(F::Rg16Unorm, &data)), [0, 32768, 0, 65535]);
    assert_eq!(u16s(norm_texels(F::R16Unorm, &data)), [0, 0]);
    let packed: Vec<u32> = norm_texels(F::Rgb10a2Unorm, &data)
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    assert_eq!(
        packed,
        [512 << 10 | 1023 << 20 | 3 << 30, 1023 << 10 | 1 << 30]
    );
    // The RGBA8 fallback: the precision these formats had before.
    assert_eq!(
        norm_texels(F::Rgba8Unorm, &data),
        [0, 128, 255, 255, 0, 255, 0, 64]
    );
}

#[test]
fn raw_color_readback_preserves_alpha_and_channel_order() {
    use wgpu::TextureFormat as F;
    for format in [F::Rgba8Unorm, F::Rgba8UnormSrgb] {
        assert_eq!(
            rgba8_texel_to_rgba(format, &[7, 31, 199, 223]),
            Some([7, 31, 199, 223])
        );
    }
    for format in [F::Bgra8Unorm, F::Bgra8UnormSrgb] {
        assert_eq!(
            rgba8_texel_to_rgba(format, &[7, 31, 199, 223]),
            Some([199, 31, 7, 223])
        );
        assert_eq!(rgba8_texel_to_rgba(format, &[1, 2, 3]), None);
    }
    assert_eq!(rgba8_texel_to_rgba(F::R8Unorm, &[1, 2, 3, 4]), None);
}

#[test]
fn norm_texels_read_back_as_floats() {
    use wgpu::TextureFormat as F;
    let read = |format: F, texel: &[[f32; 4]]| {
        norm_texel_to_f32(format, &norm_texels(format, &floats(texel)), false).unwrap()
    };
    assert_eq!(
        read(F::Rg16Unorm, &[[1.0, 0.0, 0.7, 0.2]]),
        [1.0, 0.0, 0.0, 1.0]
    );
    assert_eq!(
        read(F::R16Unorm, &[[0.5, 0.7, 0.7, 0.2]]),
        [32768.0 / 65535.0, 0.0, 0.0, 1.0]
    );
    assert_eq!(
        read(F::Rgba16Unorm, &[[1.0, 0.0, 1.0, 0.0]]),
        [1.0, 0.0, 1.0, 0.0]
    );
    // A 16-bit step, finer than 8 bits can hold.
    let v = read(F::Rgba16Unorm, &[[1.0 / 65535.0; 4]])[0];
    assert_eq!(v, 1.0 / 65535.0);
    assert_eq!(
        read(F::Rgb10a2Unorm, &[[1.0, 0.0, 1.0, 1.0]]),
        [1.0, 0.0, 1.0, 1.0]
    );
    assert_eq!(
        read(F::Rgb10a2Unorm, &[[0.0, 0.0, 0.0, 2.0 / 3.0]])[3],
        2.0 / 3.0
    );
    assert_eq!(norm_texel_to_f32(F::Rgba8Unorm, &[0; 4], false), None);
    assert_eq!(norm_texel_to_f32(F::Rgba16Unorm, &[0; 4], false), None);
}

#[test]
fn signed_16_storage_preserves_endpoints_and_nonfinite_inputs() {
    use wgpu::TextureFormat as F;
    for (code, format, channels) in [
        (74, F::R16Snorm, 1),
        (75, F::Rg16Snorm, 2),
        (76, F::Rgba16Snorm, 4),
        (77, F::Rgba16Snorm, 4),
    ] {
        let s = stored(code, true, false, 1, &full_caps());
        assert_eq!(
            (s.format, s.bytes_per_pixel, s.fallback),
            (format, channels * 2, None)
        );
    }
    assert!(norm_format(77, &full_caps(), true, true, 1).is_err());
    let data = floats(&[
        [-1.25, -1.0, f32::NAN, 1.25],
        [f32::NEG_INFINITY, -0.25, f32::INFINITY, 0.0],
    ]);
    let bytes = norm_texels(F::Rgba16Snorm, &data);
    let words: Vec<i16> = bytes
        .chunks_exact(2)
        .map(|v| i16::from_le_bytes(v.try_into().unwrap()))
        .collect();
    assert_eq!(words, [-32767, -32767, 0, 32767, -32767, -8192, 32767, 0]);
    assert_eq!(
        norm_texel_to_f32(F::R16Snorm, &(-32768i16).to_le_bytes(), false),
        Some([-1.0, 0.0, 0.0, 1.0])
    );
    assert_eq!(norm_texel_to_f32(F::Rg16Snorm, &[0], false), None);
}

#[test]
fn packed_unsigned_keeps_unequal_component_widths() {
    use wgpu::TextureFormat as F;
    assert_eq!(integer_format(73), Some(F::Rgb10a2Uint));
    assert_eq!(integer_code(F::Rgb10a2Uint), Some(73));
    assert_eq!(integer_format(35), None);
    assert_eq!(
        stored(73, true, true, 1, &full_caps()).format,
        F::Rgb10a2Uint
    );
    let c = integer_clear(
        F::Rgb10a2Uint,
        wgpu::Color {
            r: 1.0,
            g: -1.0,
            b: 0.0,
            a: 1.0,
        },
    );
    assert_eq!([c.r, c.g, c.b, c.a], [1023.0, 1023.0, 0.0, 3.0]);
    let c = integer_clear(
        F::Rgb10a2Uint,
        wgpu::Color {
            r: f32::from_bits(42) as f64,
            g: 0.0,
            b: 0.0,
            a: f32::from_bits(2) as f64,
        },
    );
    assert_eq!([c.r, c.a], [42.0, 2.0]);
}

#[test]
fn integer_clears_store_the_floats_bits_clamped() {
    use wgpu::TextureFormat as F;
    let color = wgpu::Color {
        r: 3.0,
        g: -2.0,
        b: 1000.5,
        a: 0.5,
    };
    let c = integer_clear(F::R32Sint, color);
    assert_eq!(
        (c.r, c.g),
        (0x4040_0000 as f64, (0xc000_0000u32 as i32) as f64)
    );
    assert_eq!(integer_clear(F::R8Sint, color).r, 127.0);
    assert_eq!(integer_clear(F::Rg16Sint, color).g, -32768.0);
    let c = integer_clear(F::Rgba32Uint, color);
    assert_eq!((c.g, c.b), (0xc000_0000u32 as f64, 0x447a_2000 as f64));
    assert_eq!(integer_clear(F::Rgba8Uint, color).a, 255.0);
    assert_eq!(integer_clear(F::Rgba8Unorm, color), color);
    let half = [0.25, 0.5, 2.0, -1.0];
    assert_eq!(unorm8_clear(F::Rgba8Unorm, half), half);
    let c = unorm8_clear_color(
        F::R8Unorm,
        wgpu::Color {
            r: 0.5,
            g: 0.25,
            b: 0.0,
            a: 1.0,
        },
    );
    assert_eq!((c.r * 255.0).round(), 127.0);
    assert_eq!((c.g * 255.0).round(), 64.0);
    assert_eq!(
        unorm8_clear(F::Rg8Unorm, half),
        [64.0 / 255.0, 127.0 / 255.0, 1.0, 0.0]
    );
}

#[test]
fn metal_packed_texels_unpack_and_integer_clears_truncate() {
    use wgpu::MetalPackedFormat as P;
    use wgpu::TextureFormat as F;

    assert_eq!(metal_packed_format(owned::PACKED_565), P::B5g6r5Unorm);
    assert_eq!(metal_packed_format(owned::PACKED_5551), P::A1bgr5Unorm);
    assert_eq!(metal_packed_format(owned::PACKED_4444), P::Abgr4Unorm);
    assert_eq!(metal_packed_format(0), P::None);

    // B5G6R5: R[15:11]=8, G[10:5]=32, B[4:0]=9 -> 0x4409 (little-endian [0x09, 0x44]).
    let rgb565 = unpack_metal_packed_texel(P::B5g6r5Unorm, &[0x09, 0x44]);
    assert_eq!(rgb565, [8.0 / 31.0, 32.0 / 63.0, 9.0 / 31.0, 1.0]);

    // A1BGR5: R[15:11]=8, G[10:6]=16, B[5:1]=9, A[0]=1 -> (8<<11)|(16<<6)|(9<<1)|1 = 0x4413.
    let argb1555 = unpack_metal_packed_texel(P::A1bgr5Unorm, &0x4413u16.to_le_bytes());
    assert_eq!(argb1555, [8.0 / 31.0, 16.0 / 31.0, 9.0 / 31.0, 1.0]);

    // ABGR4: R[15:12]=4, G[11:8]=8, B[7:4]=5, A[3:0]=11 -> 0x485B (little-endian [0x5B, 0x48]).
    let argb4444 = unpack_metal_packed_texel(P::Abgr4Unorm, &[0x5B, 0x48]);
    assert_eq!(argb4444, [4.0 / 15.0, 8.0 / 15.0, 5.0 / 15.0, 11.0 / 15.0]);

    // Metal integer clear truncates floats and clamps to channel bit width.
    let color = wgpu::Color {
        r: 3.0,
        g: -2.9,
        b: 1000.5,
        a: 0.5,
    };
    let r8 = integer_clear_with_mode(F::Rgba8Sint, color, true);
    assert_eq!((r8.r, r8.g, r8.b, r8.a), (3.0, -2.0, 127.0, 0.0));
    let r16 = integer_clear_with_mode(F::Rgba16Sint, color, true);
    assert_eq!((r16.r, r16.g, r16.b, r16.a), (3.0, -2.0, 1000.0, 0.0));
    let r32 = integer_clear_with_mode(F::Rgba32Sint, color, true);
    assert_eq!((r32.r, r32.g, r32.b, r32.a), (3.0, -2.0, 1000.0, 0.0));
    let u8c = integer_clear_with_mode(F::Rgba8Uint, color, true);
    assert_eq!((u8c.r, u8c.g, u8c.b, u8c.a), (3.0, 0.0, 255.0, 0.0));
}

#[cfg(target_os = "macos")]
#[test]
fn metal_packed_wgpu_validation_rejects_mismatched_copies_resolves_and_pipelines() {
    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Some(adapter) = crate::device::block_on(instance.enumerate_adapters(wgpu::Backends::METAL))
        .into_iter()
        .next()
    else {
        eprintln!("skipped: no Metal adapter");
        return;
    };
    let (device, queue) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .unwrap();

    let desc = |sample_count| wgpu::TextureDescriptor {
        label: Some("packed validation test"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rg8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    };
    let plain = device.create_texture(&desc(1));
    let p565_a = device
        .create_texture_metal_packed(&desc(1), wgpu::MetalPackedFormat::B5g6r5Unorm)
        .expect("B5g6r5Unorm supported on Apple Silicon Metal");
    let p565_b = device
        .create_texture_metal_packed(&desc(1), wgpu::MetalPackedFormat::B5g6r5Unorm)
        .unwrap();
    let p4444 = device
        .create_texture_metal_packed(&desc(1), wgpu::MetalPackedFormat::Abgr4Unorm)
        .unwrap();
    let p565_ms = device
        .create_texture_metal_packed(&desc(4), wgpu::MetalPackedFormat::B5g6r5Unorm)
        .unwrap();

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("packed validation shader"),
        source: wgpu::ShaderSource::Wgsl(
            "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { \
             return vec4<f32>(0.0, 0.0, 0.0, 1.0); } \
             @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }"
                .into(),
        ),
    });
    let make_pipeline = |packed: wgpu::MetalPackedFormat, count: u32| {
        let targets = [Some(wgpu::ColorTargetState {
            format: wgpu::TextureFormat::Rg8Unorm,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let pdesc = wgpu::RenderPipelineDescriptor {
            label: Some("packed validation pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        };
        if packed == wgpu::MetalPackedFormat::None {
            device.create_render_pipeline(&pdesc)
        } else {
            device
                .create_render_pipeline_metal_packed(&pdesc, &[packed])
                .unwrap()
        }
    };
    let pipe_plain = make_pipeline(wgpu::MetalPackedFormat::None, 1);
    let pipe_565 = make_pipeline(wgpu::MetalPackedFormat::B5g6r5Unorm, 1);
    let pipe_565_ms = make_pipeline(wgpu::MetalPackedFormat::B5g6r5Unorm, 4);

    // 1. Mismatched copy_texture_to_texture (packed vs plain, packed vs other packed) fails validation.
    for (src, dst) in [(&p565_a, &plain), (&p565_a, &p4444)] {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_texture(src.as_image_copy(), dst.as_image_copy(), src.size());
        let _ = enc.finish();
        assert!(
            crate::device::block_on(scope.pop()).is_some(),
            "expected validation error for mismatched packed copy"
        );
    }

    // 2. Mismatched MSAA resolve (packed MSAA -> plain 1x) fails validation.
    {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let ms_view = p565_ms.create_view(&Default::default());
        let plain_view = plain.create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let _rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &ms_view,
                    depth_slice: None,
                    resolve_target: Some(&plain_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        let _ = enc.finish();
        assert!(
            crate::device::block_on(scope.pop()).is_some(),
            "expected validation error for mismatched packed MSAA resolve"
        );
    }

    // 3. Mismatched pipeline (plain pipeline on packed attachment) fails validation.
    {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let view = p565_a.create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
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
            rp.set_pipeline(&pipe_plain);
            rp.draw(0..3, 0..1);
        }
        let _ = enc.finish();
        assert!(
            crate::device::block_on(scope.pop()).is_some(),
            "expected validation error for mismatched packed pipeline"
        );
    }

    // 4. Matching packed pipeline, matching MSAA resolve, and matching copy succeed cleanly.
    {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let view_a = p565_a.create_view(&Default::default());
        let view_ms = p565_ms.create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_a,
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
            rp.set_pipeline(&pipe_565);
            rp.draw(0..3, 0..1);
        }
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_ms,
                    depth_slice: None,
                    resolve_target: Some(&view_a),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(&pipe_565_ms);
            rp.draw(0..3, 0..1);
        }
        enc.copy_texture_to_texture(
            p565_a.as_image_copy(),
            p565_b.as_image_copy(),
            p565_a.size(),
        );
        queue.submit([enc.finish()]);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        assert!(
            crate::device::block_on(scope.pop()).is_none(),
            "expected valid matching packed draw, MSAA resolve, and copy to succeed"
        );
    }
}
