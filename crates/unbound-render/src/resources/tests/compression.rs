use super::*;

#[test]
fn imported_etc_selects_device_storage_and_keeps_the_retained_fallback() {
    for colour in [true, false] {
        let bc7 = [0x40u8].into_iter().chain([0; 15]).collect::<Vec<_>>();
        let mut data = vec![0; 8];
        data.extend_from_slice(&bc7);
        let packet = owned::Texture {
            format: texture_format::ETC_BC7_FIRST + i32::from(!colour),
            width: 4,
            height: 4,
            mip_count: 1,
            data,
            ..Default::default()
        };
        let native = resolve_block_packet(
            &packet,
            wgpu::Features::TEXTURE_COMPRESSION_ETC2 | wgpu::Features::TEXTURE_COMPRESSION_BC,
        )
        .unwrap();
        assert_eq!(
            native.format,
            if colour {
                texture_format::ETC_RGB_COLOR
            } else {
                texture_format::ETC_RGB_DATA
            }
        );
        assert_eq!(native.data, [0; 8]);
        let fallback =
            resolve_block_packet(&packet, wgpu::Features::TEXTURE_COMPRESSION_BC).unwrap();
        assert_eq!(
            fallback.format,
            if colour {
                texture_format::BC7_COLOR
            } else {
                texture_format::BC7_DATA
            }
        );
        assert_eq!(fallback.data, bc7);
        let decoded = resolve_block_packet(&packet, wgpu::Features::empty()).unwrap();
        assert_eq!(decoded.data, [2, 2, 2, 255].repeat(16));
        let odd = owned::Texture {
            width: 3,
            height: 2,
            ..packet
        };
        assert_eq!(
            resolve_block_packet(
                &odd,
                wgpu::Features::TEXTURE_COMPRESSION_ETC2 | wgpu::Features::TEXTURE_COMPRESSION_BC
            )
            .unwrap()
            .data,
            [2, 2, 2, 255].repeat(6)
        );
    }
}

#[test]
fn etc_packet_fallback_decodes_valid_blocks_at_logical_dimensions() {
    for code in texture_format::ETC_RGB_COLOR..=texture_format::ETC_LAST {
        let alpha = texture_format::etc_unity(code) == Some(47);
        let mut block = vec![0; if alpha { 16 } else { 8 }];
        if alpha {
            block[0] = 64;
        }
        let packet = owned::Texture {
            format: code,
            width: 3,
            height: 2,
            mip_count: 1,
            data: block,
            ..Default::default()
        };
        let decoded = decode_blocks(&packet);
        assert_eq!(
            decoded.format,
            if texture_format::block_color(code) {
                texture_format::SRGB_RGBA8
            } else {
                texture_format::LINEAR_RGBA8
            }
        );
        assert_eq!(
            decoded.data,
            [2, 2, 2, if alpha { 64 } else { 255 }].repeat(6)
        );
    }
}

#[test]
fn etc_upload_requires_etc2_and_retains_its_actual_block_size() {
    for code in texture_format::ETC_RGB_COLOR..=texture_format::ETC_LAST {
        let format = block_format(code).unwrap();
        assert_eq!(format.block_dimensions(), (4, 4));
        assert_eq!(
            format.block_copy_size(None),
            Some(if texture_format::etc_unity(code) == Some(45) {
                8
            } else {
                16
            })
        );
        assert!(can_upload_blocks(
            code,
            20,
            12,
            wgpu::Features::TEXTURE_COMPRESSION_ETC2
        ));
        assert!(!can_upload_blocks(
            code,
            20,
            12,
            wgpu::Features::TEXTURE_COMPRESSION_BC
        ));
        assert!(!can_upload_blocks(
            code,
            7,
            5,
            wgpu::Features::TEXTURE_COMPRESSION_ETC2
        ));
        let physical = copy_extent(format, true, [0, 0], [0, 0], [3, 1]).unwrap();
        assert_eq!((physical.width, physical.height), (4, 4));
    }
}

#[test]
fn astc_upload_checks_the_actual_footprint_and_channel_feature() {
    use wgpu::Features as F;
    for code in texture_format::ASTC_COLOR_FIRST..=texture_format::ASTC_LAST {
        let format = block_format(code).unwrap();
        let (bw, bh) = format.block_dimensions();
        let feature = if code >= texture_format::ASTC_HDR_FIRST {
            F::TEXTURE_COMPRESSION_ASTC_HDR
        } else {
            F::TEXTURE_COMPRESSION_ASTC
        };
        assert!(can_upload_blocks(
            code,
            bw as i32 * 3,
            bh as i32 * 2,
            feature
        ));
        // ASTC natively uploads non-block-multiple dimensions (POT 64x64/1024x1024 with 5x5, 6x6,
        // 10x10, 12x12 footprints and mipless NPOT sprites) when the device supports ASTC.
        assert!(can_upload_blocks(
            code,
            bw as i32 * 3 + 1,
            bh as i32 * 2,
            feature
        ));
        assert!(can_upload_blocks(code, 1024, 1024, feature));
        assert!(can_upload_blocks(code, 64, 64, feature));
        assert!(!can_upload_blocks(
            code,
            bw as i32 * 3,
            bh as i32 * 2,
            F::TEXTURE_COMPRESSION_BC
        ));
        assert!(!can_upload_blocks(code, 1024, 1024, F::empty()));
        assert!(!can_upload_blocks(code, 0, bh as i32, feature));
        assert!(!can_upload_blocks(code, bw as i32, 0, feature));
    }
}

#[test]
fn compressed_copy_extents_distinguish_whole_mips_from_regions() {
    for code in texture_format::ASTC_COLOR_FIRST..=texture_format::ASTC_LAST {
        let format = block_format(code).unwrap();
        let (bw, bh) = format.block_dimensions();
        let small = copy_extent(format, true, [0, 0], [0, 0], [3, 2]).unwrap();
        assert_eq!((small.width, small.height), (bw, bh));
        assert!(copy_extent(format, false, [0, 0], [0, 0], [3, 2]).is_none());
        let region = copy_extent(format, false, [bw, bh], [0, 0], [bw * 2, bh]).unwrap();
        assert_eq!((region.width, region.height), (bw * 2, bh));
        assert!(copy_extent(format, false, [bw - 1, bh], [0, 0], [bw, bh]).is_none());
        assert!(copy_extent(format, false, [0, 0], [1, 0], [bw, bh]).is_none());
    }
    let bc = copy_extent(
        wgpu::TextureFormat::Bc1RgbaUnorm,
        true,
        [0, 0],
        [0, 0],
        [1, 1],
    )
    .unwrap();
    assert_eq!((bc.width, bc.height), (4, 4));
    let rgba = copy_extent(
        wgpu::TextureFormat::Rgba8Unorm,
        false,
        [1, 2],
        [3, 4],
        [3, 2],
    )
    .unwrap();
    assert_eq!((rgba.width, rgba.height), (3, 2));
}

#[test]
fn astc_hdr_fallback_preserves_partial_extent_and_radiance() {
    // texturecompression write.astchdr.loaded: one constant HDR block.
    let t = owned::Texture {
        width: 3,
        height: 2,
        format: texture_format::ASTC_HDR_FIRST + 2,
        mip_count: 1,
        data: vec![
            0xfc, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x3e, 0x80, 0x40, 0x00, 0x43,
            0x00, 0x38,
        ],
        ..owned::Texture::default()
    };
    let decoded = decode_blocks(&t);
    assert_eq!(
        (decoded.width, decoded.height, decoded.format),
        (3, 2, texture_format::RGBA_HALF)
    );
    let pixels: Vec<f32> = decoded
        .data
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    assert_eq!(pixels, [1.5, 2.25, 3.5, 0.5].repeat(6));
}

#[test]
fn mobile_decode_blocks_preserves_bc6h_and_astc_hdr_and_rejects_malformed() {
    // 1) ASTC_HDR void-extent block (radiance > 1.0) decodes to RGBA_HALF (4×f32/texel).
    let astc_hdr = owned::Texture {
        width: 3,
        height: 2,
        format: texture_format::ASTC_HDR_FIRST + 2, // ASTC_HDR_6x6
        mip_count: 1,
        data: vec![
            0xfc, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x3e, 0x80, 0x40, 0x00, 0x43,
            0x00, 0x38,
        ],
        ..owned::Texture::default()
    };
    let dec_astc = decode_blocks_mobile(&astc_hdr).expect("ASTC_HDR decode");
    assert_eq!(dec_astc.format, texture_format::RGBA_HALF);
    let astc_px: Vec<f32> = dec_astc
        .data
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    assert_eq!(astc_px, [1.5, 2.25, 3.5, 0.5].repeat(6));

    // 2) BC6H unsigned HDR block (Mode 11 = 0b00011, 1-subset 10-bit endpoints) encoding
    //    ~(4.0, 2.0, 0.5) must decode to RGBA_HALF preserving HDR values > 1.0 (not misrouted to BC7!).
    let bc6h_bits: u128 = 0x03u128
        | (561u128 << 5)   // R0 ≈ 4.0
        | (528u128 << 15)  // G0 ≈ 2.0
        | (462u128 << 25)  // B0 ≈ 0.5
        | (561u128 << 35)  // R1 ≈ 4.0
        | (528u128 << 45)  // G1 ≈ 2.0
        | (462u128 << 55); // B1 ≈ 0.5
    let bc6h_blocks = bc6h_bits.to_le_bytes().to_vec();
    let bc6h_tex = owned::Texture {
        width: 4,
        height: 4,
        format: texture_format::BC6H,
        mip_count: 1,
        data: bc6h_blocks.clone(),
        ..owned::Texture::default()
    };
    let dec_bc6h = decode_blocks_mobile(&bc6h_tex).expect("BC6H decode");
    assert_eq!(dec_bc6h.format, texture_format::RGBA_HALF);
    let r = f32::from_le_bytes(dec_bc6h.data[0..4].try_into().unwrap());
    let g = f32::from_le_bytes(dec_bc6h.data[4..8].try_into().unwrap());
    let b = f32::from_le_bytes(dec_bc6h.data[8..12].try_into().unwrap());
    let a = f32::from_le_bytes(dec_bc6h.data[12..16].try_into().unwrap());
    assert!(
        (r - 4.0).abs() < 0.15 && (g - 2.0).abs() < 0.1 && (b - 0.5).abs() < 0.05,
        "BC6H HDR decode mismatch: ({r}, {g}, {b}, {a})"
    );
    assert_eq!(a, 1.0);

    // Signed BC6H control via shared unbound-bundle decoder (must decode negative/signed endpoints).
    let signed_bc6h_bits: u128 = 0x03u128
        | (0x380u128 << 5)  // negative signed 10-bit R0
        | (0x100u128 << 15) // positive signed 10-bit G0
        | (0x080u128 << 25) // positive signed 10-bit B0
        | (0x380u128 << 35)
        | (0x100u128 << 45)
        | (0x080u128 << 55);
    let signed_f32 = unbound_bundle::bundle::decode_bc6h_to_rgba_f32(
        &signed_bc6h_bits.to_le_bytes(),
        4,
        4,
        true,
    )
    .expect("signed BC6H decode");
    let sr = f32::from_le_bytes(signed_f32[0..4].try_into().unwrap());
    assert!(sr < 0.0, "signed BC6H red={sr} should be negative");

    #[cfg(feature = "desktop")]
    {
        // Compare pure-Rust ASTC HDR decoder against astcenc decompression across 4x4, 6x6,
        // 8x8, 10x10, and 12x12 footprints on rich multi-partition HDR+alpha gradients.
        let cases = [
            (
                unbound_assets::texture::BlockFormat::AstcHdr4x4,
                texture_format::ASTC_HDR_FIRST,
                8u32,
                8u32,
            ),
            (
                unbound_assets::texture::BlockFormat::AstcHdr6x6,
                texture_format::ASTC_HDR_FIRST + 2,
                12u32,
                12u32,
            ),
            (
                unbound_assets::texture::BlockFormat::AstcHdr8x8,
                texture_format::ASTC_HDR_FIRST + 3,
                16u32,
                16u32,
            ),
            (
                unbound_assets::texture::BlockFormat::AstcHdr10x10,
                texture_format::ASTC_HDR_FIRST + 4,
                10u32,
                10u32,
            ),
            (
                unbound_assets::texture::BlockFormat::AstcHdr12x12,
                texture_format::ASTC_HDR_FIRST + 5,
                12u32,
                12u32,
            ),
        ];
        for (bf, proto_fmt, w, h) in cases {
            let mut src_hdr = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    let u = x as f32 / (w - 1).max(1) as f32;
                    let v = y as f32 / (h - 1).max(1) as f32;
                    // Two-quadrant high-contrast HDR + varying alpha exercises multi-partition,
                    // dual-plane, and trit/quint BISE modes in astcenc.
                    let (r, g, b, a) = if (x + y) % 5 < 2 {
                        (0.25 + u * 6.0, 2.5 * v, 0.1 + 0.8 * u * v, 0.25 + 0.75 * v)
                    } else {
                        (
                            4.5 * (1.0 - u),
                            0.2 + 3.0 * u,
                            1.8 * (1.0 - v),
                            1.0 - 0.5 * u,
                        )
                    };
                    src_hdr.extend_from_slice(&[r, g, b, a]);
                }
            }
            let src_bytes: Vec<u8> = src_hdr.iter().flat_map(|f| f.to_le_bytes()).collect();
            let astc_blocks = unbound_assets::texture::compress_level(bf, &src_bytes, w, h);
            let tex = owned::Texture {
                width: w as i32,
                height: h as i32,
                format: proto_fmt,
                mip_count: 1,
                data: astc_blocks,
                ..owned::Texture::default()
            };
            let mobile = decode_blocks_mobile(&tex)
                .unwrap_or_else(|e| panic!("mobile decode failed for {bf:?}: {e:#}"));
            let desktop = decode_blocks(&tex);
            assert_eq!(mobile.format, texture_format::RGBA_HALF);
            assert_eq!(mobile.data.len(), desktop.data.len());
            for (i, (mb, db)) in mobile
                .data
                .chunks_exact(4)
                .zip(desktop.data.chunks_exact(4))
                .enumerate()
            {
                let mv = f32::from_le_bytes(mb.try_into().unwrap());
                let dv = f32::from_le_bytes(db.try_into().unwrap());
                let tol = 1e-2f32.max(dv.abs() * 1e-2);
                assert!(
                    (mv - dv).abs() <= tol,
                    "ASTC HDR {bf:?} mismatch at channel {i}: mobile={mv} vs astcenc={dv}"
                );
            }
        }
    }

    // 3) BC7 LDR block (mode 6 constant color) decodes to SRGB_RGBA8 cleanly.
    let bc7_block: Vec<u8> = vec![
        0x40, 0xFE, 0xFF, 0x80, 0x40, 0x20, 0x10, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00,
    ];
    let bc7_tex = owned::Texture {
        width: 4,
        height: 4,
        format: texture_format::BC7_COLOR,
        mip_count: 1,
        data: bc7_block,
        ..owned::Texture::default()
    };
    let dec_bc7 = decode_blocks_mobile(&bc7_tex).expect("BC7 decode");
    assert_eq!(dec_bc7.format, texture_format::SRGB_RGBA8);
    assert_eq!(dec_bc7.data.len(), 4 * 4 * 4);

    // 4) Malformed/truncated blocks and unknown format codes must fail loudly (never silent black).
    let truncated_bc6h = owned::Texture {
        width: 4,
        height: 4,
        format: texture_format::BC6H,
        mip_count: 1,
        data: vec![0u8; 4],
        ..owned::Texture::default()
    };
    assert!(decode_blocks_mobile(&truncated_bc6h).is_err());

    let bad_astc_hdr = owned::Texture {
        width: 4,
        height: 4,
        format: texture_format::ASTC_HDR_FIRST,
        mip_count: 1,
        data: vec![0u8; 16], // reserved R=0 block mode
        ..owned::Texture::default()
    };
    assert!(decode_blocks_mobile(&bad_astc_hdr).is_err());

    let unknown_fmt = owned::Texture {
        width: 4,
        height: 4,
        format: 999,
        mip_count: 1,
        data: vec![0u8; 16],
        ..owned::Texture::default()
    };
    assert!(decode_blocks_mobile(&unknown_fmt).is_err());
}

/// Block-compressed imports keep their format (render targets never are), and a device
/// without BC formats gets what the blocks decode to.
#[test]
fn block_codes_are_stored_compressed_or_decoded() {
    use wgpu::TextureFormat as F;
    for (code, format) in [
        (texture_format::BC1_COLOR, F::Bc1RgbaUnorm),
        (texture_format::BC3_DATA, F::Bc3RgbaUnorm),
        (texture_format::BC4, F::Bc4RUnorm),
        (texture_format::BC5, F::Bc5RgUnorm),
        (texture_format::BC6H, F::Bc6hRgbUfloat),
        (texture_format::BC7_COLOR, F::Bc7RgbaUnorm),
    ] {
        let s = stored(code, false, false, 1, &full_caps());
        assert_eq!((s.format, s.fallback), (format, None), "code {code}");
    }
    // One BC1 block: c0 = white, c1 = black, every texel index 1 (c1), as a 2x2 level.
    let t = owned::Texture {
        width: 2,
        height: 2,
        format: texture_format::BC1_COLOR,
        mip_count: 1,
        data: vec![0xff, 0xff, 0, 0, 0x55, 0x55, 0x55, 0x55],
        ..owned::Texture::default()
    };
    let decoded = decode_blocks(&t);
    assert_eq!(decoded.format, texture_format::SRGB_RGBA8);
    assert_eq!(decoded.data, [0, 0, 0, 255].repeat(4));
    let bc4 = decode_blocks(&owned::Texture {
        format: texture_format::BC4,
        ..t
    });
    assert_eq!(bc4.format, texture_format::LINEAR_RGBA8);
}

/// A compressed cubemap's faces decode one after another, each its chain of levels; a
/// volume's packet is one image.
#[test]
fn compressed_cube_faces_decode_in_turn() {
    // One BC1 block per face: c0 = white, c1 = black; even faces index c0, odd ones c1.
    let white = [0xff, 0xff, 0, 0, 0, 0, 0, 0];
    let black = [0xff, 0xff, 0, 0, 0x55, 0x55, 0x55, 0x55];
    let data: Vec<u8> = (0..6)
        .flat_map(|face| if face % 2 == 0 { white } else { black })
        .collect();
    let t = owned::Texture {
        width: 4,
        height: 4,
        format: texture_format::BC1_COLOR,
        mip_count: 1,
        layers: 6,
        dimension: 4,
        data,
        ..owned::Texture::default()
    };
    assert_eq!(packet_images(&t), 6);
    let decoded = decode_blocks(&t);
    assert_eq!(decoded.data.len(), 6 * 16 * 4);
    for face in 0..6 {
        let texel = &decoded.data[face * 64..face * 64 + 4];
        let expected = if face % 2 == 0 {
            [255, 255, 255, 255]
        } else {
            [0, 0, 0, 255]
        };
        assert_eq!(texel, expected, "face {face}");
    }
    assert_eq!(packet_images(&owned::Texture { dimension: 3, ..t }), 1);
}

/// A compressed volume's levels each decode all their depth slices (two 4x4 slices then one
/// 2x2 slice here), and its blocks stay compressed only where the device has their 3D form.
#[test]
fn compressed_volumes_decode_every_depth_slice() {
    let white = [0xff, 0xff, 0, 0, 0, 0, 0, 0];
    let black = [0xff, 0xff, 0, 0, 0x55, 0x55, 0x55, 0x55];
    let data: Vec<u8> = [white, black, white].concat();
    let t = owned::Texture {
        width: 4,
        height: 4,
        format: texture_format::BC1_COLOR,
        mip_count: 2,
        layers: 2,
        dimension: 3,
        data,
        ..owned::Texture::default()
    };
    let decoded = decode_blocks(&t);
    assert_eq!(decoded.data.len(), (16 + 16 + 4) * 4);
    assert_eq!(&decoded.data[0..4], [255, 255, 255, 255]);
    assert_eq!(&decoded.data[64..68], [0, 0, 0, 255]);
    assert_eq!(&decoded.data[128..132], [255, 255, 255, 255]);
    use wgpu::Features as F;
    let bc = F::TEXTURE_COMPRESSION_BC;
    assert!(resolve_block_packet(&t, bc | F::TEXTURE_COMPRESSION_BC_SLICED_3D).is_none());
    let fallback = resolve_block_packet(&t, bc).unwrap();
    assert_eq!(fallback.format, texture_format::SRGB_RGBA8);
    // A 2D texture needs no 3D form; an array neither.
    for dimension in [2, 5] {
        assert!(
            resolve_block_packet(
                &owned::Texture {
                    dimension,
                    ..t.clone()
                },
                bc
            )
            .is_none()
        );
    }
    assert!(!volume_blocks(texture_format::ETC_RGB_DATA, F::all()));
}

/// Non-block-aligned (NPOT) ETC2 packets must NEVER attempt native compressed
/// `wgpu::Device::create_texture` upload (`can_upload_blocks == false`), and both
/// `resolve_block_packet` and `decode_blocks_mobile` must decode them cleanly to exact logical
/// `(width, height)` RGBA8 regardless of GPU features.
///
/// Non-block-multiple ASTC packets (including POT `1024x1024` with `6x6`/`5x5`/`10x10`/`12x12`
/// footprints and mipless NPOT sprites like `750x1334`) upload natively when the device supports
/// `TEXTURE_COMPRESSION_ASTC` (`can_upload_blocks == true`, `resolve_block_packet == None`) and
/// decode cleanly to exact logical `(width, height)` RGBA8 when ASTC is unavailable.
#[test]
fn npot_mobile_etc2_and_astc_packets_bypass_native_upload_and_decode_safely() {
    use wgpu::Features as F;
    let all_mobile_features = F::TEXTURE_COMPRESSION_ETC2 | F::TEXTURE_COMPRESSION_ASTC;

    // 1. NPOT ETC2 must never pass `can_upload_blocks`, even when ETC2 is advertised.
    for (code, bw, bh, bpb, expected_rgba_fmt, w, h) in [
        (
            texture_format::ETC_RGB_COLOR,
            4u32,
            4u32,
            8usize,
            texture_format::SRGB_RGBA8,
            137u32,
            94u32,
        ),
        (
            texture_format::ETC_RGBA_COLOR,
            4,
            4,
            16,
            texture_format::SRGB_RGBA8,
            301,
            151,
        ),
        (
            texture_format::ETC_RGB_DATA,
            4,
            4,
            8,
            texture_format::LINEAR_RGBA8,
            1337,
            1789,
        ),
    ] {
        assert!(
            !can_upload_blocks(code, w as i32, h as i32, all_mobile_features),
            "NPOT ETC2 {w}x{h} format code {code} must never pass can_upload_blocks"
        );

        let block_bytes = w.div_ceil(bw) as usize * h.div_ceil(bh) as usize * bpb;
        let pkt = owned::Texture {
            width: w as i32,
            height: h as i32,
            format: code,
            mip_count: 1,
            layers: 1,
            dimension: 2,
            data: vec![0u8; block_bytes],
            ..owned::Texture::default()
        };

        let resolved = resolve_block_packet(&pkt, all_mobile_features)
            .expect("NPOT ETC2 packet must be decoded by resolve_block_packet");
        assert_eq!(resolved.format, expected_rgba_fmt);
        assert_eq!((resolved.width, resolved.height), (w as i32, h as i32));
        assert_eq!(resolved.data.len(), (w as usize) * (h as usize) * 4);

        let mobile = decode_blocks_mobile(&pkt)
            .unwrap_or_else(|e| panic!("decode_blocks_mobile failed for code {code} {w}x{h}: {e}"));
        assert_eq!(mobile.format, expected_rgba_fmt);
        assert_eq!((mobile.width, mobile.height), (w as i32, h as i32));
        assert_eq!(mobile.data.len(), (w as usize) * (h as usize) * 4);
    }

    // 2. Non-block-multiple ASTC (both POT 1024x1024 and NPOT sprites) uploads natively when
    //    TEXTURE_COMPRESSION_ASTC is present and decodes cleanly to exact logical dimensions
    //    when ASTC is absent.
    for (code, bw, bh, expected_rgba_fmt, w, h) in [
        (
            texture_format::ASTC_COLOR_FIRST, // 4x4
            4u32,
            4u32,
            texture_format::SRGB_RGBA8,
            137u32,
            94u32,
        ),
        (
            texture_format::ASTC_COLOR_FIRST + 2, // 6x6
            6,
            6,
            texture_format::SRGB_RGBA8,
            1024,
            1024,
        ),
        (
            texture_format::ASTC_COLOR_FIRST + 2, // 6x6
            6,
            6,
            texture_format::SRGB_RGBA8,
            750,
            1334,
        ),
        (
            texture_format::ASTC_COLOR_FIRST + 3, // 8x8
            8,
            8,
            texture_format::SRGB_RGBA8,
            137,
            94,
        ),
    ] {
        assert!(
            can_upload_blocks(code, w as i32, h as i32, all_mobile_features),
            "ASTC {w}x{h} format code {code} must upload natively when ASTC is supported"
        );
        assert!(
            !can_upload_blocks(code, w as i32, h as i32, F::TEXTURE_COMPRESSION_ETC2),
            "ASTC {w}x{h} format code {code} must fall back to software decode without ASTC"
        );

        let block_bytes = w.div_ceil(bw) as usize * h.div_ceil(bh) as usize * 16;
        let pkt = owned::Texture {
            width: w as i32,
            height: h as i32,
            format: code,
            mip_count: 1,
            layers: 1,
            dimension: 2,
            data: vec![0u8; block_bytes],
            ..owned::Texture::default()
        };

        assert!(
            resolve_block_packet(&pkt, all_mobile_features).is_none(),
            "ASTC {w}x{h} must stay native when TEXTURE_COMPRESSION_ASTC is supported"
        );
        let fallback = resolve_block_packet(&pkt, F::TEXTURE_COMPRESSION_ETC2)
            .expect("ASTC packet must software-decode when TEXTURE_COMPRESSION_ASTC is absent");
        assert_eq!(fallback.format, expected_rgba_fmt);
        assert_eq!((fallback.width, fallback.height), (w as i32, h as i32));
        assert_eq!(fallback.data.len(), (w as usize) * (h as usize) * 4);

        let mobile = decode_blocks_mobile(&pkt)
            .unwrap_or_else(|e| panic!("decode_blocks_mobile failed for code {code} {w}x{h}: {e}"));
        assert_eq!(mobile.format, expected_rgba_fmt);
        assert_eq!((mobile.width, mobile.height), (w as i32, h as i32));
        assert_eq!(mobile.data.len(), (w as usize) * (h as usize) * 4);
    }

    // Control: GPU-block-aligned thin strips (e.g. 4x256, 8x128) MUST pass `can_upload_blocks`.
    assert!(can_upload_blocks(
        texture_format::ETC_RGB_COLOR,
        4,
        256,
        all_mobile_features
    ));
    assert!(can_upload_blocks(
        texture_format::ETC_RGBA_COLOR,
        8,
        128,
        all_mobile_features
    ));
}

#[test]
fn astc_all_six_footprints_hardware_and_software_fallback_decode_cleanly() {
    let astc_ldr = wgpu::Features::TEXTURE_COMPRESSION_ASTC;
    let astc_hdr = wgpu::Features::TEXTURE_COMPRESSION_ASTC_HDR;
    let footprints: &[(usize, u32)] = &[(0, 4), (1, 5), (2, 6), (3, 8), (4, 10), (5, 12)];

    let build_rgba = |w: u32, h: u32| -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                out.extend_from_slice(&[
                    ((x * 220) / w.max(1) + 20) as u8,
                    ((y * 220) / h.max(1) + 20) as u8,
                    (((x + y) * 180) / (w + h).max(1) + 30) as u8,
                    (((x * 2 + y) * 180) / (w * 2 + h).max(1) + 50).min(255) as u8,
                ]);
            }
        }
        out
    };

    for &(idx, side) in footprints {
        for &(code, expected_rgba_fmt) in &[
            (
                texture_format::ASTC_COLOR_FIRST + idx as i32,
                texture_format::SRGB_RGBA8,
            ),
            (
                texture_format::ASTC_DATA_FIRST + idx as i32,
                texture_format::LINEAR_RGBA8,
            ),
        ] {
            // 1. Block-aligned dimensions: hardware ASTC upload when device supports ASTC,
            //    safe software decode fallback when device lacks ASTC (e.g. x86_64 emulator).
            let (aw, ah) = (side * 4, side * 4);
            let aligned_src = build_rgba(aw, ah);
            let aligned_blocks =
                unbound_assets::texture::compress_astc_rgba(&aligned_src, aw, ah, side, 50)
                    .expect("encode aligned ASTC blocks");
            let aligned_pkt = owned::Texture {
                width: aw as i32,
                height: ah as i32,
                format: code,
                mip_count: 1,
                layers: 1,
                dimension: 2,
                data: aligned_blocks,
                ..owned::Texture::default()
            };
            assert!(can_upload_blocks(code, aw as i32, ah as i32, astc_ldr));
            assert!(
                resolve_block_packet(&aligned_pkt, astc_ldr).is_none(),
                "aligned ASTC {side}x{side} packet must upload natively when GPU supports ASTC"
            );
            assert!(!can_upload_blocks(
                code,
                aw as i32,
                ah as i32,
                wgpu::Features::empty()
            ));
            let sw_resolved = resolve_block_packet(&aligned_pkt, wgpu::Features::empty())
                .expect("ASTC packet must software-decode when GPU lacks TEXTURE_COMPRESSION_ASTC");
            assert_eq!(sw_resolved.format, expected_rgba_fmt);
            assert_eq!(sw_resolved.data.len(), aligned_src.len());

            // Verify mobile software fallback decoder (`decode_blocks_mobile`) matches source closely.
            let sw_mobile = decode_blocks_mobile(&aligned_pkt).unwrap_or_else(|e| {
                panic!("decode_blocks_mobile failed for ASTC {side}x{side}: {e}")
            });
            assert_eq!(sw_mobile.format, expected_rgba_fmt);
            assert_eq!(sw_mobile.data.len(), aligned_src.len());
            let mae: f64 = aligned_src
                .iter()
                .zip(sw_mobile.data.iter())
                .map(|(&a, &b)| (f64::from(a) - f64::from(b)).abs())
                .sum::<f64>()
                / aligned_src.len() as f64;
            assert!(
                mae <= 14.0,
                "ASTC {side}x{side} aligned software decode MAE too high: {mae:.2}"
            );

            // 2. POT 64x64 (not divisible by 5, 6, 10, 12) and NPOT 37x29: MUST upload natively
            //    to GPU VRAM when TEXTURE_COMPRESSION_ASTC is supported (`can_upload_blocks == true`,
            //    `resolve_block_packet == None`), and decode cleanly on software fallback paths
            //    when ASTC is absent.
            for &(w, h) in &[(64u32, 64u32), (37, 29)] {
                let src = build_rgba(w, h);
                let blocks = unbound_assets::texture::compress_astc_rgba(&src, w, h, side, 50)
                    .expect("encode ASTC blocks");
                let pkt = owned::Texture {
                    width: w as i32,
                    height: h as i32,
                    format: code,
                    mip_count: 1,
                    layers: 1,
                    dimension: 2,
                    data: blocks,
                    ..owned::Texture::default()
                };
                assert!(
                    can_upload_blocks(code, w as i32, h as i32, astc_ldr),
                    "ASTC {side}x{side} {w}x{h} must upload natively when GPU supports ASTC"
                );
                assert!(
                    resolve_block_packet(&pkt, astc_ldr).is_none(),
                    "ASTC {side}x{side} {w}x{h} must not software-decode when GPU supports ASTC"
                );
                assert!(!can_upload_blocks(
                    code,
                    w as i32,
                    h as i32,
                    wgpu::Features::empty()
                ));
                let dec = resolve_block_packet(&pkt, wgpu::Features::empty())
                    .expect("ASTC must software-decode cleanly when GPU lacks ASTC");
                assert_eq!(dec.format, expected_rgba_fmt);
                assert_eq!((dec.width, dec.height), (w as i32, h as i32));
                assert_eq!(dec.data.len(), src.len());
                let mob = decode_blocks_mobile(&pkt)
                    .unwrap_or_else(|e| panic!("mobile decode ASTC {side}x{side} {w}x{h}: {e}"));
                assert_eq!(mob.format, expected_rgba_fmt);
                assert_eq!((mob.width, mob.height), (w as i32, h as i32));
                assert_eq!(mob.data.len(), src.len());
                let mae: f64 = src
                    .iter()
                    .zip(mob.data.iter())
                    .map(|(&a, &b)| (f64::from(a) - f64::from(b)).abs())
                    .sum::<f64>()
                    / src.len() as f64;
                assert!(
                    mae <= 14.0,
                    "ASTC {side}x{side} {w}x{h} mobile decode MAE too high: {mae:.2}"
                );
            }
        }

        // 3. HDR ASTC native upload (including POT 64x64 non-multiple footprints) + software
        //    fallback preserving unclamped radiance > 1.0 in RGBA_HALF.
        let hdr_code = texture_format::ASTC_HDR_FIRST + idx as i32;
        for &(hw, hh) in &[(side * 2, side * 2), (64u32, 64u32)] {
            let mut hdr_f32 = Vec::with_capacity((hw * hh * 16) as usize);
            for _ in 0..(hw * hh) {
                for ch in [2.5f32, 0.75, 4.0, 1.0] {
                    hdr_f32.extend_from_slice(&ch.to_le_bytes());
                }
            }
            let hdr_blocks =
                unbound_assets::texture::compress_astc_hdr_rgba_f32(&hdr_f32, hw, hh, side, 50)
                    .expect("encode HDR ASTC blocks");
            let hdr_pkt = owned::Texture {
                width: hw as i32,
                height: hh as i32,
                format: hdr_code,
                mip_count: 1,
                layers: 1,
                dimension: 2,
                data: hdr_blocks,
                ..owned::Texture::default()
            };
            assert!(can_upload_blocks(hdr_code, hw as i32, hh as i32, astc_hdr));
            assert!(resolve_block_packet(&hdr_pkt, astc_hdr).is_none());
            assert!(!can_upload_blocks(hdr_code, hw as i32, hh as i32, astc_ldr));
            let hdr_mob = decode_blocks_mobile(&hdr_pkt)
                .unwrap_or_else(|e| panic!("mobile decode HDR ASTC {side}x{side} {hw}x{hh}: {e}"));
            assert_eq!(hdr_mob.format, texture_format::RGBA_HALF);
            assert_eq!(hdr_mob.data.len(), hdr_f32.len());
            let r0 = f32::from_le_bytes(hdr_mob.data[0..4].try_into().unwrap());
            let b0 = f32::from_le_bytes(hdr_mob.data[8..12].try_into().unwrap());
            assert!(
                (r0 - 2.5).abs() < 0.2 && (b0 - 4.0).abs() < 0.3,
                "HDR ASTC {side}x{side} {hw}x{hh} fallback must preserve radiance > 1.0, got r={r0}, b={b0}"
            );
        }
    }
}
