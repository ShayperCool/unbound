use super::*;
use crate::resources::compression::{
    can_upload_blocks_with_policy, mobile_non_hdr_block_decode_count,
    resolve_block_packet_for_device,
};

/// Serializes tests that invoke `decode_blocks_mobile` so counter delta assertions never race.
static DECODE_COUNTER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
        // Non-block-multiple ETC2 uploads natively when ETC2 is supported on Vulkan/GLES/Metal.
        let odd_native = resolve_block_packet(
            &odd,
            wgpu::Features::TEXTURE_COMPRESSION_ETC2 | wgpu::Features::TEXTURE_COMPRESSION_BC,
        )
        .unwrap();
        assert_eq!(
            odd_native.format,
            if colour {
                texture_format::ETC_RGB_COLOR
            } else {
                texture_format::ETC_RGB_DATA
            }
        );
        assert_eq!(odd_native.data, [0; 8]);
        // Control: when non-multiple ETC2 is disabled or ETC2 is absent, odd packets decode safely.
        assert_eq!(
            resolve_block_packet_for_device(
                &odd,
                wgpu::Features::TEXTURE_COMPRESSION_ETC2 | wgpu::Features::TEXTURE_COMPRESSION_BC,
                false,
            )
            .unwrap()
            .data,
            [2, 2, 2, 255].repeat(6)
        );
        assert_eq!(
            resolve_block_packet(&odd, wgpu::Features::TEXTURE_COMPRESSION_BC)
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
        assert!(can_upload_blocks(
            code,
            7,
            5,
            wgpu::Features::TEXTURE_COMPRESSION_ETC2
        ));
        assert!(!can_upload_blocks_with_policy(
            code,
            7,
            5,
            wgpu::Features::TEXTURE_COMPRESSION_ETC2,
            false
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
    let _decode_guard = DECODE_COUNTER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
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

/// Non-block-aligned (NPOT) ETC2 and ASTC packets (including POT `256/512/1024/2048` with
/// `5x5`/`6x6`/`10x10`/`12x12` ASTC footprints and NPOT sprites like `137x91`) upload natively
/// when the device supports their compression feature (`can_upload_blocks == true`,
/// `resolve_block_packet == None`) and decode cleanly to exact logical `(width, height)` RGBA8
/// when the feature is absent or non-multiple ETC2 upload is disallowed.
#[test]
fn npot_mobile_etc2_and_astc_packets_upload_natively_and_decode_safely() {
    let _decode_guard = DECODE_COUNTER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use wgpu::Features as F;
    let all_mobile_features = F::TEXTURE_COMPRESSION_ETC2 | F::TEXTURE_COMPRESSION_ASTC;

    // 1. NPOT ETC2 uploads natively when TEXTURE_COMPRESSION_ETC2 is supported on Vulkan/GLES/Metal,
    //    and falls back to software decode when ETC2 is absent or non-multiple ETC2 is disallowed.
    for (code, bw, bh, bpb, expected_rgba_fmt, w, h) in [
        (
            texture_format::ETC_RGB_COLOR,
            4u32,
            4u32,
            8usize,
            texture_format::SRGB_RGBA8,
            137u32,
            91u32,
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
            can_upload_blocks(code, w as i32, h as i32, all_mobile_features),
            "NPOT ETC2 {w}x{h} format code {code} must upload natively when ETC2 is supported"
        );
        assert!(
            !can_upload_blocks(code, w as i32, h as i32, F::TEXTURE_COMPRESSION_ASTC),
            "NPOT ETC2 {w}x{h} format code {code} must fall back without ETC2"
        );
        assert!(
            !can_upload_blocks_with_policy(code, w as i32, h as i32, all_mobile_features, false),
            "NPOT ETC2 {w}x{h} must fall back when backend forbids non-multiple ETC2"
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

        assert!(
            resolve_block_packet(&pkt, all_mobile_features).is_none(),
            "NPOT ETC2 {w}x{h} must stay native when TEXTURE_COMPRESSION_ETC2 is supported"
        );
        let fallback = resolve_block_packet(&pkt, F::TEXTURE_COMPRESSION_ASTC)
            .expect("NPOT ETC2 packet must decode when ETC2 is absent");
        assert_eq!(fallback.format, expected_rgba_fmt);
        assert_eq!((fallback.width, fallback.height), (w as i32, h as i32));
        assert_eq!(fallback.data.len(), (w as usize) * (h as usize) * 4);

        let disallowed = resolve_block_packet_for_device(&pkt, all_mobile_features, false)
            .expect("NPOT ETC2 packet must decode when backend disallows non-multiple ETC2");
        assert_eq!(disallowed.format, expected_rgba_fmt);
        assert_eq!((disallowed.width, disallowed.height), (w as i32, h as i32));
        assert_eq!(disallowed.data.len(), (w as usize) * (h as usize) * 4);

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
        // Without ASTC but WITH ETC2, LDR ASTC transcodes to hardware ETC2 (4 bpp RGB for
        // opaque blocks or 8 bpp RGBA when any texel has alpha < 255).
        let etc_transcoded = resolve_block_packet(&pkt, F::TEXTURE_COMPRESSION_ETC2)
            .expect("ASTC packet must transcode to ETC2 when ASTC is absent and ETC2 is present");
        let expected_etc_fmt = if texture_format::block_color(code) {
            (
                texture_format::ETC_RGB_COLOR,
                texture_format::ETC_RGBA_COLOR,
            )
        } else {
            (texture_format::ETC_RGB_DATA, texture_format::ETC_RGBA_DATA)
        };
        assert!(
            etc_transcoded.format == expected_etc_fmt.0
                || etc_transcoded.format == expected_etc_fmt.1,
            "ASTC {w}x{h} code {code} with ETC2-only features must transcode to ETC2, got {}",
            etc_transcoded.format
        );
        let etc_bpb = if etc_transcoded.format == expected_etc_fmt.0 {
            8usize
        } else {
            16usize
        };
        assert_eq!(
            (etc_transcoded.width, etc_transcoded.height),
            (w as i32, h as i32)
        );
        assert_eq!(
            etc_transcoded.data.len(),
            w.div_ceil(4) as usize * h.div_ceil(4) as usize * etc_bpb
        );

        // Without ASTC OR ETC2, LDR ASTC falls back to uncompressed RGBA8.
        let fallback = resolve_block_packet(&pkt, F::empty())
            .expect("ASTC packet must software-decode when neither ASTC nor ETC2 is present");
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
    let _decode_guard = DECODE_COUNTER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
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

#[test]
fn decode_blocks_mobile_tracks_non_hdr_expansion_counter() {
    let _decode_guard = DECODE_COUNTER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let before = mobile_non_hdr_block_decode_count();
    let astc_256 = owned::Texture {
        width: 256,
        height: 256,
        format: texture_format::ASTC_COLOR_FIRST + 2, // ASTC_6x6
        mip_count: 1,
        layers: 1,
        dimension: 2,
        data: vec![0u8; 256u32.div_ceil(6) as usize * 256u32.div_ceil(6) as usize * 16],
        ..owned::Texture::default()
    };
    let etc_137 = owned::Texture {
        width: 137,
        height: 91,
        format: texture_format::ETC_RGB_COLOR,
        mip_count: 1,
        layers: 1,
        dimension: 2,
        data: vec![0u8; 137u32.div_ceil(4) as usize * 91u32.div_ceil(4) as usize * 8],
        ..owned::Texture::default()
    };
    let dec_astc = decode_blocks_mobile(&astc_256).expect("ASTC 6x6 256x256 decode");
    assert_eq!(dec_astc.format, texture_format::SRGB_RGBA8);
    let dec_etc = decode_blocks_mobile(&etc_137).expect("ETC2 137x91 decode");
    assert_eq!(dec_etc.format, texture_format::SRGB_RGBA8);
    let after_non_hdr = mobile_non_hdr_block_decode_count();
    assert_eq!(
        after_non_hdr,
        before + 2,
        "decode_blocks_mobile must increment mobile_non_hdr_block_decode_count once per non-HDR texture"
    );

    // Negative control: HDR compressed textures (ASTC_HDR, BC6H) and malformed inputs must NOT
    // increment the non-HDR RGBA8 expansion counter.
    let astc_hdr = owned::Texture {
        width: 3,
        height: 2,
        format: texture_format::ASTC_HDR_FIRST + 2,
        mip_count: 1,
        layers: 1,
        dimension: 2,
        data: vec![
            0xfc, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x3e, 0x80, 0x40, 0x00, 0x43,
            0x00, 0x38,
        ],
        ..owned::Texture::default()
    };
    let dec_hdr = decode_blocks_mobile(&astc_hdr).expect("ASTC_HDR decode");
    assert_eq!(dec_hdr.format, texture_format::RGBA_HALF);

    let bc6h_bits: u128 = 0x03u128
        | (561u128 << 5)
        | (528u128 << 15)
        | (462u128 << 25)
        | (561u128 << 35)
        | (528u128 << 45)
        | (462u128 << 55);
    let bc6h = owned::Texture {
        width: 4,
        height: 4,
        format: texture_format::BC6H,
        mip_count: 1,
        layers: 1,
        dimension: 2,
        data: bc6h_bits.to_le_bytes().to_vec(),
        ..owned::Texture::default()
    };
    let dec_bc6h = decode_blocks_mobile(&bc6h).expect("BC6H decode");
    assert_eq!(dec_bc6h.format, texture_format::RGBA_HALF);

    let malformed = owned::Texture {
        width: 4,
        height: 4,
        format: texture_format::ETC_RGB_COLOR,
        mip_count: 1,
        layers: 1,
        dimension: 2,
        data: vec![0u8; 2], // truncated
        ..owned::Texture::default()
    };
    assert!(decode_blocks_mobile(&malformed).is_err());

    let after_hdr_and_err = mobile_non_hdr_block_decode_count();
    assert_eq!(
        after_hdr_and_err, after_non_hdr,
        "HDR and malformed decodes must not increment mobile_non_hdr_block_decode_count"
    );
}

/// Runs `body` sequentially on each headless GPU backend (`PRIMARY`, `GL`) that exposes an
/// adapter, opening a device with `adapter.features() & wanted_features` and `adapter.limits()`.
///
/// Returns `0` only when no headless GPU adapter is available on the host (e.g. headless CI
/// runners without Vulkan/EGL drivers), so callers can skip cleanly with an informative
/// `eprintln!`. If one or more adapters are discovered but every `request_device` call fails,
/// panics with the errors so broken device creation cannot masquerade as an adapter-less host.
fn for_each_headless_compression_device(
    label: &'static str,
    wanted_features: wgpu::Features,
    mut body: impl FnMut(&wgpu::Adapter, &wgpu::Device, &wgpu::Queue),
) -> usize {
    let mut found_adapters = 0usize;
    let mut tested_adapters = 0usize;
    let mut device_errors = Vec::new();
    for backends in [wgpu::Backends::PRIMARY, wgpu::Backends::GL] {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
        });
        let Ok(adapter) =
            crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            }))
        else {
            continue;
        };
        found_adapters += 1;
        let info = adapter.get_info();
        match crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some(label),
            required_features: adapter.features() & wanted_features,
            required_limits: adapter.limits(),
            ..Default::default()
        })) {
            Ok((device, queue)) => {
                tested_adapters += 1;
                body(&adapter, &device, &queue);
            }
            Err(err) => device_errors.push(format!("{:?} ({}): {err}", info.backend, info.name)),
        }
    }
    if found_adapters > 0 {
        assert!(
            tested_adapters >= 1,
            "{label}: discovered {found_adapters} headless GPU adapter(s) but request_device failed on all of them: {}",
            device_errors.join("; ")
        );
    }
    tested_adapters
}

#[test]
fn upload_texture_with_respects_custom_allocator_for_npot_etc2() {
    let _gpu_lock = crate::gpu_test_lock();
    let tested = for_each_headless_compression_device(
        "custom-allocator-npot-etc2-test",
        wgpu::Features::TEXTURE_COMPRESSION_ETC2,
        |_adapter, device, queue| {
            // First allocate a real NPOT ETC2 texture via upload_texture (native when ETC2 is
            // supported, RGBA8 fallback otherwise), then alias it through upload_texture_with as
            // `CreateExternalTexture` does (`data: empty`, `allocate: |_| existing.clone()`).
            let (w, h) = (137i32, 91i32);
            let initial = owned::Texture {
                width: w,
                height: h,
                format: texture_format::ETC_RGB_DATA,
                mip_count: 1,
                layers: 1,
                dimension: 2,
                data: vec![
                    0u8;
                    (w as u32).div_ceil(4) as usize * (h as u32).div_ceil(4) as usize * 8
                ],
                ..owned::Texture::default()
            };
            let original = crate::resources::upload_texture(device, queue, None, &initial, 1);

            let alias_pkt = owned::Texture {
                width: w,
                height: h,
                format: texture_format::ETC_RGB_DATA,
                mip_count: 1,
                layers: 1,
                dimension: 2,
                data: Vec::new(),
                ..owned::Texture::default()
            };
            let mut allocator_called = false;
            let aliased = crate::resources::upload_texture_with(
                device,
                queue,
                None,
                &alias_pkt,
                2,
                &mut |_| {
                    allocator_called = true;
                    original.texture.clone()
                },
            );
            assert!(
                allocator_called,
                "upload_texture_with must invoke caller-supplied allocate closure for NPOT ETC2"
            );
            assert_eq!(
                aliased.texture, original.texture,
                "upload_texture_with must return the aliased texture rather than allocating a new one"
            );
        },
    );
    if tested == 0 {
        eprintln!(
            "skipping upload_texture_with_respects_custom_allocator_for_npot_etc2: no headless GPU adapter available"
        );
    }
}

#[test]
fn non_block_multiple_astc_and_etc2_upload_and_render_with_repeat_and_clamp() {
    let _gpu_lock = crate::gpu_test_lock();
    let _decode_guard = DECODE_COUNTER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    // Build a high-contrast quadrant + bright edge border pattern so any wrong row stride,
    // padded-block extent leak, or broken Repeat/ClampToEdge wrap causes an immediate tile diff.
    let build_pattern_rgba = |w: u32, h: u32| -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let px = if x + 1 == w || y + 1 == h {
                    [240, 240, 240, 255]
                } else if x < w / 2 && y < h / 2 {
                    [220, 40, 40, 255]
                } else if x >= w / 2 && y < h / 2 {
                    [40, 220, 40, 255]
                } else if x < w / 2 && y >= h / 2 {
                    [40, 60, 220, 255]
                } else {
                    [230, 210, 40, 255]
                };
                out.extend_from_slice(&px);
            }
        }
        out
    };

    // Construct a patterned NPOT ETC2 RGB8 texture (137x91) using constant-color differential
    // ETC2 blocks per 4x4 block (4 colored quadrants + bright edge blocks on right/bottom).
    let build_etc2_rgb_pattern = |w: u32, h: u32| -> Vec<u8> {
        let bx_count = w.div_ceil(4);
        let by_count = h.div_ceil(4);
        let mut blocks = Vec::with_capacity((bx_count * by_count * 8) as usize);
        let make_block = |r5: u8, g5: u8, b5: u8| -> [u8; 8] {
            // Differential mode (diff=1, flip=0), dR=dG=dB=0, table 0, all pixel indices = 0.
            [r5 << 3, g5 << 3, b5 << 3, 0x02, 0, 0, 0, 0]
        };
        for by in 0..by_count {
            for bx in 0..bx_count {
                let blk = if bx + 1 == bx_count || by + 1 == by_count {
                    make_block(30, 30, 30)
                } else if bx < bx_count / 2 && by < by_count / 2 {
                    make_block(28, 4, 4)
                } else if bx >= bx_count / 2 && by < by_count / 2 {
                    make_block(4, 28, 4)
                } else if bx < bx_count / 2 && by >= by_count / 2 {
                    make_block(4, 6, 28)
                } else {
                    make_block(29, 27, 4)
                };
                blocks.extend_from_slice(&blk);
            }
        }
        blocks
    };

    // Prepare the 4 test packets + their decoded ground-truth RGBA images.
    let mut packets: Vec<(&str, owned::Texture, Vec<u8>, wgpu::TextureFormat)> = Vec::new();
    for (name, w, h) in [
        ("ASTC_6x6_256x256", 256u32, 256u32),
        ("ASTC_6x6_512x512", 512, 512),
        ("ASTC_6x6_137x91", 137, 91),
    ] {
        let src = build_pattern_rgba(w, h);
        let blocks = unbound_assets::texture::compress_astc_rgba(&src, w, h, 6, 50)
            .expect("encode ASTC 6x6 blocks");
        let pkt = owned::Texture {
            width: w as i32,
            height: h as i32,
            format: texture_format::ASTC_DATA_FIRST + 2, // ASTC 6x6 linear
            mip_count: 1,
            layers: 1,
            dimension: 2,
            data: blocks,
            ..owned::Texture::default()
        };
        let truth = decode_blocks_mobile(&pkt).expect("decode ASTC ground truth");
        packets.push((
            name,
            pkt,
            truth.data,
            wgpu::TextureFormat::Astc {
                block: wgpu::AstcBlock::B6x6,
                channel: wgpu::AstcChannel::Unorm,
            },
        ));
    }
    {
        let (w, h) = (137u32, 91u32);
        let blocks = build_etc2_rgb_pattern(w, h);
        let pkt = owned::Texture {
            width: w as i32,
            height: h as i32,
            format: texture_format::ETC_RGB_DATA, // ETC2 RGB8 linear
            mip_count: 1,
            layers: 1,
            dimension: 2,
            data: blocks,
            ..owned::Texture::default()
        };
        let truth = decode_blocks_mobile(&pkt).expect("decode ETC2 ground truth");
        packets.push((
            "ETC2_137x91",
            pkt,
            truth.data,
            wgpu::TextureFormat::Etc2Rgb8Unorm,
        ));
    }
    // sRGB + mipmapped NPOT ETC2 (`ETC_RGB_COLOR`, 137x91 with 2 mip levels: 137x91 + 68x45):
    // exercises `view_formats` / `srgb_view` creation and mip-level upload on non-multiple ETC2.
    {
        let (w, h) = (137u32, 91u32);
        let mut blocks = build_etc2_rgb_pattern(w, h);
        blocks.extend_from_slice(&build_etc2_rgb_pattern(w >> 1, h >> 1));
        let pkt = owned::Texture {
            width: w as i32,
            height: h as i32,
            format: texture_format::ETC_RGB_COLOR, // ETC2 RGB8 sRGB color
            mip_count: 2,
            layers: 1,
            dimension: 2,
            data: blocks,
            ..owned::Texture::default()
        };
        let truth = decode_blocks_mobile(&pkt).expect("decode mipmapped sRGB ETC2 ground truth");
        let mip0_bytes = (w * h * 4) as usize;
        packets.push((
            "ETC2_sRGB_mip2_137x91",
            pkt,
            truth.data[..mip0_bytes].to_vec(),
            wgpu::TextureFormat::Etc2Rgb8Unorm,
        ));
    }

    // Probe both PRIMARY (Vulkan/Metal/DX12) and GL (OpenGL/GLES) backends so native compressed
    // hardware paths AND software fallback paths are exercised wherever the host driver supports them.
    let wanted = wgpu::Features::TEXTURE_COMPRESSION_ASTC
        | wgpu::Features::TEXTURE_COMPRESSION_ETC2
        | wgpu::Features::TEXTURE_COMPRESSION_BC;
    let tested_adapters = for_each_headless_compression_device(
        "compression-gpu-test",
        wanted,
        |adapter, device, queue| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("compressed-wrap-readback"),
                source: wgpu::ShaderSource::Wgsl(
                    r#"
                struct Params { uv_min: vec2<f32>, uv_scale: vec2<f32>, lod: f32, _pad: f32 };
                @group(0) @binding(0) var tex: texture_2d<f32>;
                @group(0) @binding(1) var samp: sampler;
                @group(0) @binding(2) var<uniform> params: Params;

                struct VsOut {
                    @builtin(position) pos: vec4<f32>,
                    @location(0) uv: vec2<f32>,
                };

                @vertex
                fn vs(@builtin(vertex_index) vid: u32) -> VsOut {
                    var pos = array<vec2<f32>, 3>(
                        vec2<f32>(-1.0, -1.0),
                        vec2<f32>(3.0, -1.0),
                        vec2<f32>(-1.0, 3.0),
                    );
                    let p = pos[vid];
                    var out: VsOut;
                    out.pos = vec4<f32>(p, 0.0, 1.0);
                    // Map clip-space [-1, 1] -> [0, 1] with y=0 at top row of framebuffer.
                    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
                    return out;
                }

                @fragment
                fn fs(in: VsOut) -> @location(0) vec4<f32> {
                    let uv = params.uv_min + in.uv * params.uv_scale;
                    return textureSampleLevel(tex, samp, uv, params.lod);
                }
                "#
                    .into(),
                ),
            });

            let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("compressed-wrap-bgl"),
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
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("compressed-wrap-pl"),
                bind_group_layouts: &[Some(&bgl)],
                immediate_size: 0,
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("compressed-wrap-pso"),
                layout: Some(&pl),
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
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });

            let rt_size = 64u32;
            let rt = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("compressed-wrap-rt"),
                size: wgpu::Extent3d {
                    width: rt_size,
                    height: rt_size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let rt_view = rt.create_view(&Default::default());
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("compressed-wrap-readback"),
                size: (rt_size * rt_size * 4) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });

            let repeat_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Nearest,
                min_filter: wgpu::FilterMode::Nearest,
                ..Default::default()
            });
            let clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Nearest,
                min_filter: wgpu::FilterMode::Nearest,
                ..Default::default()
            });
            let repeat_params = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("repeat-params"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            // Repeat: sample uv in [0.0, 2.0] across the exact wrap seam at 1.0 (mip 0)!
            let repeat_data: [f32; 8] = [0.0, 0.0, 2.0, 2.0, 0.0, 0.0, 0.0, 0.0];
            queue.write_buffer(&repeat_params, 0, bytemuck::cast_slice(&repeat_data));

            let clamp_params = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("clamp-params"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            // ClampToEdge: sample uv in [-0.25, 1.25] past all 4 edges (mip 0)!
            let clamp_data: [f32; 8] = [-0.25, -0.25, 1.5, 1.5, 0.0, 0.0, 0.0, 0.0];
            queue.write_buffer(&clamp_params, 0, bytemuck::cast_slice(&clamp_data));

            let view_formats_supported = adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::VIEW_FORMATS);

            for (name, pkt, truth, expected_native_fmt) in &packets {
                let gpu = crate::resources::upload_texture_with_options(
                    device,
                    queue,
                    None,
                    pkt,
                    1,
                    false,
                    view_formats_supported,
                    false,
                    &mut |desc| device.create_texture(desc),
                );
                let expected_native = device
                    .features()
                    .contains(expected_native_fmt.required_features());
                let expected_etc_transcode = !expected_native
                    && matches!(expected_native_fmt, wgpu::TextureFormat::Astc { .. })
                    && device
                        .features()
                        .contains(wgpu::Features::TEXTURE_COMPRESSION_ETC2);
                if expected_native {
                    assert_eq!(
                        gpu.texture.format(),
                        *expected_native_fmt,
                        "{name} on {:?} must upload natively as {expected_native_fmt:?} (NOT RGBA8)",
                        adapter.get_info().backend
                    );
                } else if expected_etc_transcode {
                    assert_eq!(
                        gpu.texture.format(),
                        wgpu::TextureFormat::Etc2Rgb8Unorm,
                        "{name} on {:?} without ASTC but with ETC2 must transcode opaque ASTC to Etc2Rgb8Unorm",
                        adapter.get_info().backend
                    );
                } else {
                    assert_eq!(gpu.texture.format(), wgpu::TextureFormat::Rgba8Unorm);
                }
                assert_eq!(
                    (gpu.texture.size().width, gpu.texture.size().height),
                    (pkt.width as u32, pkt.height as u32),
                    "{name} must preserve exact logical texture dimensions"
                );
                assert_eq!(
                    gpu.texture.mip_level_count(),
                    pkt.mip_count as u32,
                    "{name} must preserve mip level count"
                );
                if texture_format::block_color(pkt.format) && view_formats_supported {
                    assert!(
                        gpu.srgb_view.is_some(),
                        "{name} color compressed texture must expose srgb_view when view_formats are supported"
                    );
                }

                for (mode_name, sampler, params_buf, uv_min, uv_scale, is_repeat) in [
                    (
                        "Repeat",
                        &repeat_sampler,
                        &repeat_params,
                        0.0f32,
                        2.0f32,
                        true,
                    ),
                    (
                        "ClampToEdge",
                        &clamp_sampler,
                        &clamp_params,
                        -0.25f32,
                        1.5f32,
                        false,
                    ),
                ] {
                    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("compressed-wrap-bg"),
                        layout: &bgl,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&gpu.view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: params_buf.as_entire_binding(),
                            },
                        ],
                    });
                    let mut encoder = device.create_command_encoder(&Default::default());
                    {
                        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("compressed-wrap-pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &rt_view,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            ..Default::default()
                        });
                        pass.set_pipeline(&pipeline);
                        pass.set_bind_group(0, &bg, &[]);
                        pass.draw(0..3, 0..1);
                    }
                    encoder.copy_texture_to_buffer(
                        wgpu::TexelCopyTextureInfo {
                            texture: &rt,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyBufferInfo {
                            buffer: &readback,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(rt_size * 4),
                                rows_per_image: Some(rt_size),
                            },
                        },
                        wgpu::Extent3d {
                            width: rt_size,
                            height: rt_size,
                            depth_or_array_layers: 1,
                        },
                    );
                    queue.submit([encoder.finish()]);

                    let slice = readback.slice(..);
                    let (tx, rx) = std::sync::mpsc::channel();
                    slice.map_async(wgpu::MapMode::Read, move |r| {
                        let _ = tx.send(r);
                    });
                    let _ = device.poll(wgpu::PollType::wait_indefinitely());
                    rx.recv().unwrap().expect("map readback buffer");
                    let actual = slice.get_mapped_range().expect("mapped readback").to_vec();
                    readback.unmap();

                    // Verify BOTH global MAE and localized 8x8 tile MAE against exact reference sampling.
                    let (tw, th) = (pkt.width as u32, pkt.height as u32);
                    let mut total_abs_err = 0u64;
                    let mut worst_tile_mae = 0.0f64;
                    for tile_y in (0..rt_size).step_by(8) {
                        for tile_x in (0..rt_size).step_by(8) {
                            let mut tile_err = 0u64;
                            for dy in 0..8 {
                                for dx in 0..8 {
                                    let px = tile_x + dx;
                                    let py = tile_y + dy;
                                    let u =
                                        uv_min + ((px as f32 + 0.5) / rt_size as f32) * uv_scale;
                                    let v =
                                        uv_min + ((py as f32 + 0.5) / rt_size as f32) * uv_scale;
                                    let u_wrapped = if is_repeat {
                                        u.rem_euclid(1.0)
                                    } else {
                                        u.clamp(0.0, 1.0 - f32::EPSILON)
                                    };
                                    let v_wrapped = if is_repeat {
                                        v.rem_euclid(1.0)
                                    } else {
                                        v.clamp(0.0, 1.0 - f32::EPSILON)
                                    };
                                    let sx = ((u_wrapped * tw as f32).floor() as u32).min(tw - 1);
                                    let sy = ((v_wrapped * th as f32).floor() as u32).min(th - 1);
                                    // Allow +/-1 texel nearest-neighbor tie tolerance on exact borders.
                                    let mut best_px_err = u32::MAX;
                                    let actual_idx = ((py * rt_size + px) * 4) as usize;
                                    let a = &actual[actual_idx..actual_idx + 4];
                                    for ox in -1i32..=1 {
                                        for oy in -1i32..=1 {
                                            let nx = if is_repeat {
                                                (sx as i32 + ox).rem_euclid(tw as i32) as u32
                                            } else {
                                                (sx as i32 + ox).clamp(0, tw as i32 - 1) as u32
                                            };
                                            let ny = if is_repeat {
                                                (sy as i32 + oy).rem_euclid(th as i32) as u32
                                            } else {
                                                (sy as i32 + oy).clamp(0, th as i32 - 1) as u32
                                            };
                                            let ti = ((ny * tw + nx) * 4) as usize;
                                            let t_px = &truth[ti..ti + 4];
                                            let err: u32 = (0..4)
                                                .map(|c| {
                                                    (a[c] as i32 - t_px[c] as i32).unsigned_abs()
                                                })
                                                .sum();
                                            best_px_err = best_px_err.min(err);
                                        }
                                    }
                                    tile_err += u64::from(best_px_err);
                                }
                            }
                            total_abs_err += tile_err;
                            let tile_mae = tile_err as f64 / (64.0 * 4.0);
                            worst_tile_mae = worst_tile_mae.max(tile_mae);
                        }
                    }
                    let global_mae = total_abs_err as f64 / (f64::from(rt_size * rt_size) * 4.0);
                    assert!(
                        global_mae <= 2.0 && worst_tile_mae <= 4.0,
                        "{name} ({mode_name}, backend={:?}, native={expected_native}) pixel mismatch: global_mae={global_mae:.2}, worst_8x8_tile_mae={worst_tile_mae:.2}",
                        adapter.get_info().backend
                    );
                }
            }
        },
    );
    if tested_adapters == 0 {
        eprintln!(
            "skipping non_block_multiple_astc_and_etc2_upload_and_render_with_repeat_and_clamp GPU upload/readback: no headless GPU adapter available"
        );
    }
}

#[test]
fn astc_to_etc2_transcode_selection_quality_and_controls() {
    use super::super::compression::etc2_fast;
    use wgpu::Features as F;

    // 1. Constant EAC alpha blocks must decode bit-exact for every alpha value 0..=255.
    for a in 0u8..=255 {
        let block = [[128u8, 64, 32, a]; 16];
        let eac = etc2_fast::encode_eac_alpha(&block);
        let rgb = etc2_fast::encode_etc2_rgb(&block);
        let mut combined = [0u8; 16];
        combined[..8].copy_from_slice(&eac);
        combined[8..].copy_from_slice(&rgb);
        let mut bgra = [0u32; 16];
        texture2ddecoder::decode_etc2_rgba8(&combined, 4, 4, &mut bgra)
            .expect("decode constant EAC block");
        for &px in &bgra {
            let decoded_a = (px >> 24) as u8;
            assert_eq!(
                decoded_a, a,
                "constant EAC alpha {a} must decode bit-exact, got {decoded_a}"
            );
        }
    }

    // Build opaque gradient + sharp border NPOT image (137x91) and alpha-gradient image (64x64).
    let build_opaque_rgba = |w: u32, h: u32| -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let px = if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                    [240, 235, 225, 255]
                } else {
                    [
                        ((x * 220) / w.max(1) + 16) as u8,
                        ((y * 220) / h.max(1) + 16) as u8,
                        (((x + y) * 180) / (w + h).max(1) + 24) as u8,
                        255,
                    ]
                };
                out.extend_from_slice(&px);
            }
        }
        out
    };
    let build_alpha_rgba = |w: u32, h: u32| -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                out.extend_from_slice(&[
                    ((x * 230) / w.max(1) + 12) as u8,
                    ((y * 230) / h.max(1) + 12) as u8,
                    (((x * 2 + y) * 160) / (w * 2 + h).max(1) + 40) as u8,
                    (((x + y * 2) * 255) / (w + h * 2).max(1)) as u8,
                ]);
            }
        }
        out
    };

    // 2. Opaque LDR ASTC (color + linear, NPOT 137x91) -> ETC_RGB_COLOR / ETC_RGB_DATA (4 bpp).
    let (ow, oh) = (137u32, 91u32);
    let opaque_src = build_opaque_rgba(ow, oh);
    let opaque_astc = unbound_assets::texture::compress_astc_rgba(&opaque_src, ow, oh, 6, 50)
        .expect("compress opaque ASTC 6x6");
    let mut astc_decoded_bgra = vec![0u32; (ow * oh) as usize];
    texture2ddecoder::decode_astc(
        &opaque_astc,
        ow as usize,
        oh as usize,
        6,
        6,
        &mut astc_decoded_bgra,
    )
    .expect("decode opaque ASTC ground truth");

    for (astc_code, expected_etc_code, expected_rgba_code) in [
        (
            texture_format::ASTC_COLOR_FIRST + 2,
            texture_format::ETC_RGB_COLOR,
            texture_format::SRGB_RGBA8,
        ),
        (
            texture_format::ASTC_DATA_FIRST + 2,
            texture_format::ETC_RGB_DATA,
            texture_format::LINEAR_RGBA8,
        ),
    ] {
        let pkt = owned::Texture {
            width: ow as i32,
            height: oh as i32,
            format: astc_code,
            mip_count: 1,
            layers: 1,
            dimension: 2,
            data: opaque_astc.clone(),
            ..owned::Texture::default()
        };

        // Control: when ASTC IS supported, zero transcode (native ASTC preserved).
        assert!(
            resolve_block_packet(
                &pkt,
                F::TEXTURE_COMPRESSION_ASTC | F::TEXTURE_COMPRESSION_ETC2
            )
            .is_none(),
            "native ASTC must be preserved untouched when TEXTURE_COMPRESSION_ASTC is supported"
        );

        // When ASTC is absent and ETC2 is supported -> hardware ETC2 RGB8 (4 bpp).
        let transcoded = resolve_block_packet(&pkt, F::TEXTURE_COMPRESSION_ETC2)
            .expect("opaque ASTC must transcode to ETC2 RGB8");
        assert_eq!(transcoded.format, expected_etc_code);
        assert_eq!(
            transcoded.data.len(),
            ow.div_ceil(4) as usize * oh.div_ceil(4) as usize * 8
        );

        // Decode ETC2 RGB8 and verify visual accuracy and zero color tint against decoded ASTC.
        let mut etc_bgra = vec![0u32; (ow * oh) as usize];
        texture2ddecoder::decode_etc2_rgb(
            &transcoded.data,
            ow as usize,
            oh as usize,
            &mut etc_bgra,
        )
        .expect("decode transcoded ETC2 RGB8");
        let mut abs_sum = 0u64;
        let mut signed_sum = [0i64; 3];
        for (&ref_px, &got_px) in astc_decoded_bgra.iter().zip(etc_bgra.iter()) {
            let [rb, rg, rr, _] = ref_px.to_le_bytes();
            let [gb, gg, gr, ga] = got_px.to_le_bytes();
            assert_eq!(ga, 255, "ETC2 RGB8 must decode opaque alpha == 255");
            abs_sum += u64::from(rr.abs_diff(gr))
                + u64::from(rg.abs_diff(gg))
                + u64::from(rb.abs_diff(gb));
            signed_sum[0] += i64::from(gr) - i64::from(rr);
            signed_sum[1] += i64::from(gg) - i64::from(rg);
            signed_sum[2] += i64::from(gb) - i64::from(rb);
        }
        let n = f64::from(ow * oh);
        let mae = abs_sum as f64 / (n * 3.0);
        let bias = signed_sum.map(|s| (s as f64 / n).abs());
        assert!(mae <= 3.0, "opaque ASTC->ETC2 RGB8 MAE too high: {mae:.3}");
        assert!(
            bias[0] <= 1.0 && bias[1] <= 1.0 && bias[2] <= 1.0,
            "opaque ASTC->ETC2 RGB8 color tint detected: mean bias = {bias:?}"
        );

        // Control: when allow_non_multiple_etc == false on NPOT 137x91 -> RGBA8 fallback.
        let npot_blocked =
            resolve_block_packet_for_device(&pkt, F::TEXTURE_COMPRESSION_ETC2, false)
                .expect("NPOT ASTC without non-multiple ETC2 policy must fall back to RGBA8");
        assert_eq!(npot_blocked.format, expected_rgba_code);

        // Control: random_write and 3D volume must NOT transcode to ETC2.
        let rw_pkt = owned::Texture {
            random_write: true,
            ..pkt.clone()
        };
        let rw_res = resolve_block_packet(&rw_pkt, F::TEXTURE_COMPRESSION_ETC2)
            .expect("random_write ASTC must decode to RGBA8");
        assert_eq!(rw_res.format, expected_rgba_code);

        let vol_pkt = owned::Texture {
            dimension: 3,
            ..pkt.clone()
        };
        let vol_res = resolve_block_packet(&vol_pkt, F::TEXTURE_COMPRESSION_ETC2)
            .expect("3D ASTC without ASTC_SLICED_3D must decode to RGBA8");
        assert_eq!(vol_res.format, expected_rgba_code);
    }

    // 3. Alpha LDR ASTC with full box-filtered mip chain (64x64 -> 1x1) -> ETC_RGBA_COLOR (8 bpp).
    let (aw, ah, mips) = (64u32, 64u32, 7i32);
    let mut mip_astc_data = Vec::new();
    let mut mip_ref_rgba = Vec::new();
    let mut cur_rgba = build_alpha_rgba(aw, ah);
    let (mut cur_w, mut cur_h) = (aw, ah);
    for level in 0..mips as u32 {
        let mw = (aw >> level).max(1);
        let mh = (ah >> level).max(1);
        if level > 0 {
            let mut next = Vec::with_capacity((mw * mh * 4) as usize);
            for y in 0..mh {
                for x in 0..mw {
                    let mut sum = [0u32; 4];
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let sx = (x * 2 + dx).min(cur_w - 1);
                            let sy = (y * 2 + dy).min(cur_h - 1);
                            let o = ((sy * cur_w + sx) * 4) as usize;
                            for c in 0..4 {
                                sum[c] += u32::from(cur_rgba[o + c]);
                            }
                        }
                    }
                    next.extend_from_slice(&[
                        ((sum[0] + 2) / 4) as u8,
                        ((sum[1] + 2) / 4) as u8,
                        ((sum[2] + 2) / 4) as u8,
                        ((sum[3] + 2) / 4) as u8,
                    ]);
                }
            }
            cur_rgba = next;
            cur_w = mw;
            cur_h = mh;
        }
        let blocks = unbound_assets::texture::compress_astc_rgba(&cur_rgba, mw, mh, 4, 50)
            .expect("compress alpha ASTC 4x4 mip");
        let mut ref_bgra = vec![0u32; (mw * mh) as usize];
        texture2ddecoder::decode_astc(&blocks, mw as usize, mh as usize, 4, 4, &mut ref_bgra)
            .expect("decode alpha ASTC mip");
        mip_astc_data.extend_from_slice(&blocks);
        mip_ref_rgba.push((mw, mh, ref_bgra));
    }
    let alpha_pkt = owned::Texture {
        width: aw as i32,
        height: ah as i32,
        format: texture_format::ASTC_COLOR_FIRST, // ASTC 4x4 sRGB
        mip_count: mips,
        layers: 1,
        dimension: 2,
        data: mip_astc_data,
        ..owned::Texture::default()
    };
    let transcoded_alpha = resolve_block_packet(&alpha_pkt, F::TEXTURE_COMPRESSION_ETC2)
        .expect("alpha ASTC must transcode to ETC2 RGBA8");
    assert_eq!(transcoded_alpha.format, texture_format::ETC_RGBA_COLOR);
    let mut off = 0usize;
    for &(mw, mh, ref ref_bgra) in &mip_ref_rgba {
        let len = mw.div_ceil(4) as usize * mh.div_ceil(4) as usize * 16;
        let slice = &transcoded_alpha.data[off..off + len];
        off += len;
        let mut got_bgra = vec![0u32; (mw * mh) as usize];
        texture2ddecoder::decode_etc2_rgba8(slice, mw as usize, mh as usize, &mut got_bgra)
            .expect("decode transcoded ETC2 RGBA8 mip");
        let mut abs_rgb = 0u64;
        let mut abs_a = 0u64;
        for (&rpx, &gpx) in ref_bgra.iter().zip(got_bgra.iter()) {
            let [rb, rg, rr, ra] = rpx.to_le_bytes();
            let [gb, gg, gr, ga] = gpx.to_le_bytes();
            abs_rgb += u64::from(rr.abs_diff(gr))
                + u64::from(rg.abs_diff(gg))
                + u64::from(rb.abs_diff(gb));
            abs_a += u64::from(ra.abs_diff(ga));
        }
        let n = f64::from(mw * mh);
        let rgb_mae = abs_rgb as f64 / (n * 3.0);
        let a_mae = abs_a as f64 / n;
        // Full-resolution mips (>= 16x16) stay strictly <= 3.0 MAE on both RGB and Alpha;
        // 1x1 tail mip is a solid color + constant EAC alpha (exact alpha, <= 2.0 RGB).
        // 2x2/4x4 sub-block mips pack 4 orthogonal quadrant hues into a single 4x4 ETC2 block.
        let (rgb_limit, a_limit) = if mw == 1 && mh == 1 {
            (2.0, 0.0)
        } else if mw >= 16 && mh >= 16 {
            (3.0, 3.0)
        } else if mw >= 8 && mh >= 8 {
            (4.0, 3.5)
        } else if mw >= 4 && mh >= 4 {
            (15.0, 5.0)
        } else {
            (28.0, 5.0)
        };
        assert!(
            rgb_mae <= rgb_limit && a_mae <= a_limit,
            "alpha ASTC->ETC2 RGBA8 mip {mw}x{mh} error too high: rgb_mae={rgb_mae:.3} (limit {rgb_limit}), a_mae={a_mae:.3} (limit {a_limit})"
        );
    }
    assert_eq!(off, transcoded_alpha.data.len());

    // 4. Control: HDR ASTC must NEVER transcode to ETC2 (stays RGBA_HALF).
    let hdr_pkt = owned::Texture {
        width: 8,
        height: 8,
        format: texture_format::ASTC_HDR_FIRST,
        mip_count: 1,
        layers: 1,
        dimension: 2,
        data: vec![0u8; 2 * 2 * 16],
        ..owned::Texture::default()
    };
    let hdr_fallback = resolve_block_packet(&hdr_pkt, F::TEXTURE_COMPRESSION_ETC2)
        .expect("HDR ASTC without ASTC_HDR must decode to RGBA_HALF");
    assert_eq!(hdr_fallback.format, texture_format::RGBA_HALF);

    // 4b. Controls: malformed/truncated ASTC payloads, oversized mip_count (>= 32), and
    // render_target packets cleanly fall back without panicking; cubemaps where only a later
    // face has alpha < 255 transcode the whole cubemap to ETC2 RGBA8.
    let truncated_pkt = owned::Texture {
        width: 16,
        height: 16,
        format: texture_format::ASTC_COLOR_FIRST,
        mip_count: 1,
        layers: 1,
        dimension: 2,
        data: vec![0u8; 16], // 16x16 ASTC 4x4 needs 16 blocks (256 bytes)
        ..owned::Texture::default()
    };
    let truncated_res = resolve_block_packet(&truncated_pkt, F::TEXTURE_COMPRESSION_ETC2)
        .expect("truncated ASTC must fall back to decode_blocks cleanly");
    assert_eq!(truncated_res.format, texture_format::SRGB_RGBA8);

    let huge_mips_pkt = owned::Texture {
        width: 8,
        height: 8,
        format: texture_format::ASTC_COLOR_FIRST,
        mip_count: 64,
        layers: 1,
        dimension: 2,
        data: vec![0u8; 4 * 16],
        ..owned::Texture::default()
    };
    let huge_mips_res = resolve_block_packet(&huge_mips_pkt, F::TEXTURE_COMPRESSION_ETC2)
        .expect("oversized mip_count ASTC must fall back cleanly without shift overflow");
    assert_eq!(huge_mips_res.format, texture_format::SRGB_RGBA8);

    let rt_pkt = owned::Texture {
        width: 8,
        height: 8,
        format: texture_format::ASTC_COLOR_FIRST,
        mip_count: 1,
        layers: 1,
        dimension: 2,
        render_target: true,
        data: vec![0u8; 4 * 16],
        ..owned::Texture::default()
    };
    let rt_res = resolve_block_packet(&rt_pkt, F::TEXTURE_COMPRESSION_ETC2)
        .expect("render_target ASTC must not transcode to ETC2");
    assert_eq!(rt_res.format, texture_format::SRGB_RGBA8);

    let face_opaque =
        unbound_assets::texture::compress_astc_rgba(&[200, 100, 50, 255].repeat(64), 8, 8, 4, 50)
            .expect("compress opaque cube face");
    let face_alpha =
        unbound_assets::texture::compress_astc_rgba(&[200, 100, 50, 128].repeat(64), 8, 8, 4, 50)
            .expect("compress alpha cube face");
    let mut cube_data = Vec::with_capacity(face_opaque.len() * 6);
    for _ in 0..5 {
        cube_data.extend_from_slice(&face_opaque);
    }
    cube_data.extend_from_slice(&face_alpha);
    let cube_pkt = owned::Texture {
        width: 8,
        height: 8,
        format: texture_format::ASTC_COLOR_FIRST,
        mip_count: 1,
        layers: 6,
        dimension: 4, // Cubemap
        data: cube_data,
        ..owned::Texture::default()
    };
    let cube_res = resolve_block_packet(&cube_pkt, F::TEXTURE_COMPRESSION_ETC2)
        .expect("cubemap ASTC with alpha on face 5 must transcode to ETC2 RGBA8");
    assert_eq!(cube_res.format, texture_format::ETC_RGBA_COLOR);
    assert_eq!(cube_res.data.len(), 6 * 2 * 2 * 16);

    // 5. Large-texture (1024x1024) parallel ETC2 RGB8 + RGBA8 encode accuracy and timing.
    let (lw, lh) = (1024u32, 1024u32);
    let mut large_rgba = Vec::with_capacity((lw * lh * 4) as usize);
    for y in 0..lh {
        for x in 0..lw {
            let edge = x % 64 == 0 || y % 64 == 0;
            let r = if edge {
                235u8
            } else {
                ((x * 200) / lw + 20 + ((x ^ y) & 15)) as u8
            };
            let g = if edge {
                235u8
            } else {
                ((y * 200) / lh + 20 + (((x >> 2) ^ (y >> 2)) & 15)) as u8
            };
            let b = (((x + y) * 160) / (lw + lh) + 32) as u8;
            let a = if (x / 128 + y / 128) % 2 == 0 {
                255u8
            } else {
                (((x % 128) + (y % 128)) * 255 / 254) as u8
            };
            large_rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    let mut rgb_out = vec![0u8; (lw / 4 * lh / 4 * 8) as usize];
    let t_rgb = std::time::Instant::now();
    etc2_fast::encode_level(&large_rgba, lw, lh, false, &mut rgb_out);
    let rgb_ms = t_rgb.elapsed().as_secs_f64() * 1000.0;

    let mut rgba_out = vec![0u8; (lw / 4 * lh / 4 * 16) as usize];
    let t_rgba = std::time::Instant::now();
    etc2_fast::encode_level(&large_rgba, lw, lh, true, &mut rgba_out);
    let rgba_ms = t_rgba.elapsed().as_secs_f64() * 1000.0;

    let mut dec_rgb = vec![0u32; (lw * lh) as usize];
    texture2ddecoder::decode_etc2_rgb(&rgb_out, lw as usize, lh as usize, &mut dec_rgb)
        .expect("decode 1024x1024 ETC2 RGB8");
    let mut dec_rgba = vec![0u32; (lw * lh) as usize];
    texture2ddecoder::decode_etc2_rgba8(&rgba_out, lw as usize, lh as usize, &mut dec_rgba)
        .expect("decode 1024x1024 ETC2 RGBA8");

    let mut rgb_err = 0u64;
    let mut alpha_err = 0u64;
    for (i, (&px_rgb, &px_rgba)) in dec_rgb.iter().zip(dec_rgba.iter()).enumerate() {
        let base = i * 4;
        let [sr, sg, sb, sa] = [
            large_rgba[base],
            large_rgba[base + 1],
            large_rgba[base + 2],
            large_rgba[base + 3],
        ];
        let [db, dg, dr, _] = px_rgb.to_le_bytes();
        let [_, _, _, da] = px_rgba.to_le_bytes();
        rgb_err +=
            u64::from(sr.abs_diff(dr)) + u64::from(sg.abs_diff(dg)) + u64::from(sb.abs_diff(db));
        alpha_err += u64::from(sa.abs_diff(da));
    }
    let n = f64::from(lw * lh);
    let rgb_mae = rgb_err as f64 / (n * 3.0);
    let alpha_mae = alpha_err as f64 / n;
    eprintln!(
        "etc2_fast 1024x1024: rgb8={rgb_ms:.2}ms (mae={rgb_mae:.3}), rgba8={rgba_ms:.2}ms (alpha_mae={alpha_mae:.3})"
    );
    assert!(
        rgb_mae <= 3.0 && alpha_mae <= 2.0,
        "1024x1024 ETC2 quality out of range: rgb_mae={rgb_mae:.3}, alpha_mae={alpha_mae:.3}"
    );
}

#[test]
fn astc_to_etc2_transcode_headless_gpu_readback() {
    let _gpu_lock = crate::gpu_test_lock();
    let _decode_guard = DECODE_COUNTER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    // Prepare opaque NPOT sRGB ASTC 6x6 (137x91) and alpha linear ASTC 4x4 (128x128).
    let (ow, oh) = (137u32, 91u32);
    let mut opaque_src = Vec::with_capacity((ow * oh * 4) as usize);
    for y in 0..oh {
        for x in 0..ow {
            opaque_src.extend_from_slice(&[
                ((x * 220) / ow + 16) as u8,
                ((y * 220) / oh + 16) as u8,
                (((x + y) * 180) / (ow + oh) + 24) as u8,
                255,
            ]);
        }
    }
    let opaque_astc = unbound_assets::texture::compress_astc_rgba(&opaque_src, ow, oh, 6, 50)
        .expect("compress opaque ASTC 6x6");
    let mut opaque_truth_bgra = vec![0u32; (ow * oh) as usize];
    texture2ddecoder::decode_astc(
        &opaque_astc,
        ow as usize,
        oh as usize,
        6,
        6,
        &mut opaque_truth_bgra,
    )
    .expect("decode opaque ASTC truth");
    let opaque_truth: Vec<u8> = opaque_truth_bgra
        .into_iter()
        .flat_map(|px| {
            let [b, g, r, a] = px.to_le_bytes();
            [r, g, b, a]
        })
        .collect();
    let opaque_pkt = owned::Texture {
        width: ow as i32,
        height: oh as i32,
        format: texture_format::ASTC_COLOR_FIRST + 2, // ASTC 6x6 sRGB color
        mip_count: 1,
        layers: 1,
        dimension: 2,
        data: opaque_astc,
        ..owned::Texture::default()
    };

    let (aw, ah) = (128u32, 128u32);
    let mut alpha_src = Vec::with_capacity((aw * ah * 4) as usize);
    for y in 0..ah {
        for x in 0..aw {
            alpha_src.extend_from_slice(&[
                ((x * 220) / aw + 16) as u8,
                ((y * 220) / ah + 16) as u8,
                (((x + y) * 160) / (aw + ah) + 32) as u8,
                (((x * 2 + y) * 255) / (aw * 2 + ah)) as u8,
            ]);
        }
    }
    let alpha_astc = unbound_assets::texture::compress_astc_rgba(&alpha_src, aw, ah, 4, 50)
        .expect("compress alpha ASTC 4x4");
    let mut alpha_truth_bgra = vec![0u32; (aw * ah) as usize];
    texture2ddecoder::decode_astc(
        &alpha_astc,
        aw as usize,
        ah as usize,
        4,
        4,
        &mut alpha_truth_bgra,
    )
    .expect("decode alpha ASTC truth");
    let alpha_truth: Vec<u8> = alpha_truth_bgra
        .into_iter()
        .flat_map(|px| {
            let [b, g, r, a] = px.to_le_bytes();
            [r, g, b, a]
        })
        .collect();
    let alpha_pkt = owned::Texture {
        width: aw as i32,
        height: ah as i32,
        format: texture_format::ASTC_DATA_FIRST, // ASTC 4x4 linear data
        mip_count: 1,
        layers: 1,
        dimension: 2,
        data: alpha_astc,
        ..owned::Texture::default()
    };

    // Deliberately request ONLY TEXTURE_COMPRESSION_ETC2 (omitting TEXTURE_COMPRESSION_ASTC)
    // to exercise the ASTC -> ETC2 hardware transcode path end-to-end on Vulkan and GLES.
    let tested = for_each_headless_compression_device(
        "astc-to-etc2-readback",
        wgpu::Features::TEXTURE_COMPRESSION_ETC2,
        |adapter, device, queue| {
            assert!(
                !device
                    .features()
                    .contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC),
                "test device must omit TEXTURE_COMPRESSION_ASTC to test ETC2 transcode"
            );
            let has_etc2 = device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_ETC2);
            let view_formats_supported = adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::VIEW_FORMATS);

            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("etc2-transcode-sample"),
                source: wgpu::ShaderSource::Wgsl(
                    r#"
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) idx: u32) -> VsOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VsOut;
    out.pos = vec4<f32>(pos[idx], 0.0, 1.0);
    let p = pos[idx];
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(tex, samp, in.uv, 0.0);
}
"#
                    .into(),
                ),
            });
            let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("etc2-transcode-bgl"),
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
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("etc2-transcode-pl"),
                bind_group_layouts: &[Some(&bgl)],
                immediate_size: 0,
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("etc2-transcode-pipe"),
                layout: Some(&pl),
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
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
            let rt_size = 64u32;
            let rt = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("etc2-transcode-rt"),
                size: wgpu::Extent3d {
                    width: rt_size,
                    height: rt_size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let rt_view = rt.create_view(&Default::default());
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("etc2-transcode-readback"),
                size: (rt_size * rt_size * 4) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Nearest,
                min_filter: wgpu::FilterMode::Nearest,
                ..Default::default()
            });

            for (name, pkt, truth, expected_etc_fmt) in [
                (
                    "opaque_astc6x6_npot_to_etc2_rgb8",
                    &opaque_pkt,
                    &opaque_truth,
                    wgpu::TextureFormat::Etc2Rgb8Unorm,
                ),
                (
                    "alpha_astc4x4_to_etc2_rgba8",
                    &alpha_pkt,
                    &alpha_truth,
                    wgpu::TextureFormat::Etc2Rgba8Unorm,
                ),
            ] {
                let gpu = crate::resources::upload_texture_with_options(
                    device,
                    queue,
                    None,
                    pkt,
                    1,
                    false,
                    view_formats_supported,
                    false,
                    &mut |desc| device.create_texture(desc),
                );
                if has_etc2 {
                    assert_eq!(
                        gpu.texture.format(),
                        expected_etc_fmt,
                        "{name} on {:?} must upload as {expected_etc_fmt:?}",
                        adapter.get_info().backend
                    );
                    if texture_format::block_color(pkt.format) && view_formats_supported {
                        assert!(gpu.srgb_view.is_some());
                    }
                } else {
                    assert_eq!(gpu.texture.format(), wgpu::TextureFormat::Rgba8Unorm);
                }

                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("etc2-transcode-bg"),
                    layout: &bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&gpu.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&sampler),
                        },
                    ],
                });
                let mut encoder = device.create_command_encoder(&Default::default());
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("etc2-transcode-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &rt_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    });
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0, &bg, &[]);
                    pass.draw(0..3, 0..1);
                }
                encoder.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo {
                        texture: &rt,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyBufferInfo {
                        buffer: &readback,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(rt_size * 4),
                            rows_per_image: Some(rt_size),
                        },
                    },
                    wgpu::Extent3d {
                        width: rt_size,
                        height: rt_size,
                        depth_or_array_layers: 1,
                    },
                );
                queue.submit([encoder.finish()]);

                let slice = readback.slice(..);
                let (tx, rx) = std::sync::mpsc::channel();
                slice.map_async(wgpu::MapMode::Read, move |r| {
                    let _ = tx.send(r);
                });
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
                rx.recv().unwrap().expect("map readback");
                let actual = slice.get_mapped_range().expect("mapped readback").to_vec();
                readback.unmap();

                let (tw, th) = (pkt.width as u32, pkt.height as u32);
                let mut total_abs = 0u64;
                let mut worst_tile_mae = 0.0f64;
                for ty in (0..rt_size).step_by(8) {
                    for tx_i in (0..rt_size).step_by(8) {
                        let mut tile_err = 0u64;
                        for dy in 0..8 {
                            for dx in 0..8 {
                                let px = tx_i + dx;
                                let py = ty + dy;
                                let u = (px as f32 + 0.5) / rt_size as f32;
                                let v = (py as f32 + 0.5) / rt_size as f32;
                                let sx = ((u * tw as f32).floor() as u32).min(tw - 1);
                                let sy = ((v * th as f32).floor() as u32).min(th - 1);
                                let a_idx = ((py * rt_size + px) * 4) as usize;
                                let a = &actual[a_idx..a_idx + 4];
                                let mut best = u32::MAX;
                                for ox in -1i32..=1 {
                                    for oy in -1i32..=1 {
                                        let nx = (sx as i32 + ox).clamp(0, tw as i32 - 1) as u32;
                                        let ny = (sy as i32 + oy).clamp(0, th as i32 - 1) as u32;
                                        let t_idx = ((ny * tw + nx) * 4) as usize;
                                        let t_px = &truth[t_idx..t_idx + 4];
                                        let err: u32 = (0..4)
                                            .map(|c| (a[c] as i32 - t_px[c] as i32).unsigned_abs())
                                            .sum();
                                        best = best.min(err);
                                    }
                                }
                                tile_err += u64::from(best);
                            }
                        }
                        total_abs += tile_err;
                        worst_tile_mae = worst_tile_mae.max(tile_err as f64 / (64.0 * 4.0));
                    }
                }
                let global_mae = total_abs as f64 / (f64::from(rt_size * rt_size) * 4.0);
                assert!(
                    global_mae <= 3.0 && worst_tile_mae <= 6.0,
                    "{name} on {:?} readback mismatch: global_mae={global_mae:.2}, worst_8x8_tile_mae={worst_tile_mae:.2}",
                    adapter.get_info().backend
                );
            }
        },
    );
    if tested == 0 {
        eprintln!(
            "skipping astc_to_etc2_transcode_headless_gpu_readback: no headless GPU adapter available"
        );
    }
}
