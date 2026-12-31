//! Unit tests for compressed texture mip decoding, PVRTC/ASTC/EAC decoding, cubemap/texture
//! inlining, sprite YAML normalization, shader slimming, and hex encoding helpers.

use std::collections::HashMap;
use std::sync::Mutex;

use unbound_yaml::{Map, Value};

use super::Bundle;
use super::archive::{Archive, ArchiveStorage};
use super::documents::{
    TextureInlineMode, hex, inline_cubemap, inline_sprite, inline_texture,
    inline_texture_with_mode, scalar_i64, slim_shader, unhex,
};
use super::texture::{
    decode_eac_norm_rgba_f32, decode_pvrtc_to_rgba8, decode_texture_mips, pvrtc_mip_chain_len,
};

fn chain() -> Vec<u8> {
    // BC1 endpoints in RGB565, every selector zero. The 8x4 top level has two blocks;
    // all three smaller levels have one complete block, even below 4x4.
    [0xf800u16, 0xf800, 0x07e0, 0x001f, 0xffff]
        .into_iter()
        .flat_map(|color| [color as u8, (color >> 8) as u8, 0, 0, 0, 0, 0, 0])
        .collect()
}

#[test]
fn every_compressed_mip_is_decoded_in_order() {
    let decoded = decode_texture_mips(10, &chain(), 8, 4, 4).unwrap().unwrap();
    let expected: Vec<u8> = [
        ([255, 0, 0, 255], 32),
        ([0, 255, 0, 255], 8),
        ([0, 0, 255, 255], 2),
        ([255, 255, 255, 255], 1),
    ]
    .into_iter()
    .flat_map(|(color, count)| std::iter::repeat_n(color, count).flatten())
    .collect();
    assert_eq!(decoded, expected);
    let incomplete = chain();
    let error = decode_texture_mips(10, &incomplete[..39], 8, 4, 4).unwrap_err();
    assert!(error.to_string().contains("mip 3"));
    assert!(decode_texture_mips(10, &incomplete, 8, 4, 5).is_err());
    assert!(decode_texture_mips(10, &incomplete, 0, 4, 3).is_err());
}

#[test]
fn inlining_keeps_the_mip_count_and_original_format() {
    let mut body = Value::Map(Map::from(vec![
        ("m_Width".into(), Value::Scalar("8".into())),
        ("m_Height".into(), Value::Scalar("4".into())),
        ("m_TextureFormat".into(), Value::Scalar("10".into())),
        ("m_MipCount".into(), Value::Scalar("4".into())),
        ("image data".into(), Value::Scalar(hex(&chain()))),
    ]));
    inline_texture(
        &Bundle {
            unity_version: "6000.0.71f1".into(),
            files: Vec::new(),
        },
        &mut body,
    )
    .unwrap();
    let Value::Map(map) = body else {
        panic!("texture map")
    };
    assert_eq!(scalar_i64(&map, "m_MipCount"), Some(4));
    assert_eq!(scalar_i64(&map, "m_SourceMipCount"), Some(4));
    assert_eq!(scalar_i64(&map, "m_SourceTextureFormat"), Some(10));
    assert_eq!(scalar_i64(&map, "m_TextureFormat"), Some(4));
    assert_eq!(
        map.get("m_SourceTextureData"),
        Some(&Value::Scalar(hex(&chain())))
    );
    let Some(Value::Scalar(data)) = map.get("image data") else {
        panic!("texture data")
    };
    assert_eq!(data.len(), 172 * 2);
    assert!(data.ends_with("ffffffff"));
}

#[test]
fn compact_inlining_keeps_compressed_blocks_without_rgba_expansion() {
    let raw = chain();
    let mut padded = raw.clone();
    padded.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
    let mut body = Value::Map(Map::from(vec![
        ("m_Width".into(), Value::Scalar("8".into())),
        ("m_Height".into(), Value::Scalar("4".into())),
        ("m_TextureFormat".into(), Value::Scalar("10".into())),
        ("m_MipCount".into(), Value::Scalar("4".into())),
        ("image data".into(), Value::Scalar(hex(&padded))),
    ]));
    inline_texture_with_mode(
        &Bundle {
            unity_version: "6000.0.71f1".into(),
            files: Vec::new(),
        },
        &mut body,
        TextureInlineMode::Compact,
    )
    .unwrap();
    let Value::Map(map) = body else {
        panic!("texture map")
    };
    assert_eq!(scalar_i64(&map, "m_TextureFormat"), Some(10));
    assert_eq!(scalar_i64(&map, "m_MipCount"), Some(4));
    assert!(map.get("m_SourceTextureFormat").is_none());
    assert!(map.get("m_SourceTextureData").is_none());
    assert_eq!(map.get("image data"), Some(&Value::Scalar(hex(&raw))));

    // Truncated mip chain still fails loudly in compact mode.
    let mut truncated = Value::Map(Map::from(vec![
        ("m_Width".into(), Value::Scalar("8".into())),
        ("m_Height".into(), Value::Scalar("4".into())),
        ("m_TextureFormat".into(), Value::Scalar("10".into())),
        ("m_MipCount".into(), Value::Scalar("4".into())),
        ("image data".into(), Value::Scalar(hex(&raw[..39]))),
    ]));
    let err = inline_texture_with_mode(
        &Bundle {
            unity_version: "6000.0.71f1".into(),
            files: Vec::new(),
        },
        &mut truncated,
        TextureInlineMode::Compact,
    )
    .unwrap_err();
    assert!(err.to_string().contains("mip 3"));

    // Positive control: Editor compact mode keeps plain block-compressed textures compact too
    // while preserving `m_SourceTextureData` on decoded non-readable PVRTC textures.
    let mut editor_dxt = Value::Map(Map::from(vec![
        ("m_Width".into(), Value::Scalar("8".into())),
        ("m_Height".into(), Value::Scalar("4".into())),
        ("m_TextureFormat".into(), Value::Scalar("10".into())),
        ("m_MipCount".into(), Value::Scalar("4".into())),
        ("m_IsReadable".into(), Value::Scalar("0".into())),
        ("image data".into(), Value::Scalar(hex(&raw))),
    ]));
    inline_texture_with_mode(
        &Bundle {
            unity_version: "6000.0.71f1".into(),
            files: Vec::new(),
        },
        &mut editor_dxt,
        TextureInlineMode::CompactKeepDecodedSource,
    )
    .unwrap();
    let Value::Map(editor_dxt_map) = editor_dxt else {
        panic!("texture map")
    };
    assert_eq!(scalar_i64(&editor_dxt_map, "m_TextureFormat"), Some(10));
    assert!(editor_dxt_map.get("m_SourceTextureData").is_none());
    assert_eq!(
        editor_dxt_map.get("image data"),
        Some(&Value::Scalar(hex(&raw)))
    );

    let pvrtc_bytes = vec![0x5Au8; 32 * 2];
    let mut editor_pvrtc = Value::Map(Map::from(vec![
        ("m_Width".into(), Value::Scalar("8".into())),
        ("m_Height".into(), Value::Scalar("8".into())),
        ("m_TextureFormat".into(), Value::Scalar("32".into())),
        ("m_MipCount".into(), Value::Scalar("2".into())),
        ("m_IsReadable".into(), Value::Scalar("0".into())),
        ("image data".into(), Value::Scalar(hex(&pvrtc_bytes))),
    ]));
    inline_texture_with_mode(
        &Bundle {
            unity_version: "6000.0.71f1".into(),
            files: Vec::new(),
        },
        &mut editor_pvrtc,
        TextureInlineMode::CompactKeepDecodedSource,
    )
    .unwrap();
    let Value::Map(editor_pvrtc_map) = editor_pvrtc else {
        panic!("texture map")
    };
    assert_eq!(scalar_i64(&editor_pvrtc_map, "m_TextureFormat"), Some(4));
    assert_eq!(
        scalar_i64(&editor_pvrtc_map, "m_SourceTextureFormat"),
        Some(32)
    );
    assert_eq!(
        editor_pvrtc_map.get("m_SourceTextureData"),
        Some(&Value::Scalar(hex(&pvrtc_bytes)))
    );
}

#[test]
fn compact_inlining_decodes_pvrtc_mips_and_preserves_source_format() {
    // 8x8 PVRTC_RGB4 (32) with 4 mips: 8x8 (32B), 4x4 (32B), 2x2 (32B), 1x1 (32B) = 128 bytes.
    let pvrtc_bytes = vec![0u8; 32 * 4];
    let mut body = Value::Map(Map::from(vec![
        ("m_Width".into(), Value::Scalar("8".into())),
        ("m_Height".into(), Value::Scalar("8".into())),
        ("m_TextureFormat".into(), Value::Scalar("32".into())),
        ("m_MipCount".into(), Value::Scalar("4".into())),
        ("m_IsReadable".into(), Value::Scalar("0".into())),
        ("image data".into(), Value::Scalar(hex(&pvrtc_bytes))),
    ]));
    inline_texture_with_mode(
        &Bundle {
            unity_version: "6000.0.71f1".into(),
            files: Vec::new(),
        },
        &mut body,
        TextureInlineMode::Compact,
    )
    .unwrap();
    let Value::Map(map) = body else {
        panic!("texture map")
    };
    assert_eq!(scalar_i64(&map, "m_TextureFormat"), Some(4));
    assert_eq!(scalar_i64(&map, "m_SourceTextureFormat"), Some(32));
    assert_eq!(scalar_i64(&map, "m_MipCount"), Some(4));
    assert!(map.get("m_SourceTextureData").is_none());
    let Some(Value::Scalar(data_hex)) = map.get("image data") else {
        panic!("decoded hex")
    };
    let rgba = unhex(data_hex);
    // 8*8 + 4*4 + 2*2 + 1*1 = 85 pixels = 340 bytes; RGB4 forces alpha = 255.
    assert_eq!(rgba.len(), 85 * 4);
    assert!(rgba.chunks_exact(4).all(|px| px[3] == 255));
}

#[test]
fn pvrtc_rejects_npot_dimensions_and_overflow_mip_counts() {
    // 13x8 is NPOT (13 > min_w 8 and !13.is_power_of_two()) -> must return None.
    assert!(decode_pvrtc_to_rgba8(32, &[0u8; 256], 13, 8).is_none());
    // Excessive mip count (>= 64) must return an error instead of shifting/panicking.
    assert!(pvrtc_mip_chain_len(32, 8, 8, 100).is_err());
}

#[test]
fn inline_cubemap_decodes_multi_mip_pvrtc_and_errors_on_truncation() {
    // 8x8 PVRTC_RGB4 (32) with 2 mips: 8x8 (32B) + 4x4 (32B) = 64B/face, 6 faces = 384B.
    let six_faces = vec![0u8; 64 * 6];
    let mut body = Value::Map(Map::from(vec![
        ("m_Width".into(), Value::Scalar("8".into())),
        ("m_Height".into(), Value::Scalar("8".into())),
        ("m_TextureFormat".into(), Value::Scalar("32".into())),
        ("m_MipCount".into(), Value::Scalar("2".into())),
        ("m_ImageCount".into(), Value::Scalar("6".into())),
        ("image data".into(), Value::Scalar(hex(&six_faces))),
    ]));
    inline_cubemap(
        &Bundle {
            unity_version: "6000.0.71f1".into(),
            files: Vec::new(),
        },
        &mut body,
    )
    .unwrap();
    let Value::Map(map) = body else {
        panic!("cubemap map")
    };
    assert_eq!(scalar_i64(&map, "m_TextureFormat"), Some(4));
    let Some(Value::Scalar(data_hex)) = map.get("image data") else {
        panic!("decoded cubemap hex")
    };
    let rgba = unhex(data_hex);
    // 6 faces * (8*8 + 4*4) pixels * 4 bytes = 1920 bytes.
    assert_eq!(rgba.len(), 6 * (64 + 16) * 4);

    // Truncated cubemap must fail loudly rather than leaving compressed bytes untouched.
    let mut truncated = Value::Map(Map::from(vec![
        ("m_Width".into(), Value::Scalar("8".into())),
        ("m_Height".into(), Value::Scalar("8".into())),
        ("m_TextureFormat".into(), Value::Scalar("32".into())),
        ("m_MipCount".into(), Value::Scalar("2".into())),
        ("m_ImageCount".into(), Value::Scalar("6".into())),
        ("image data".into(), Value::Scalar(hex(&vec![0u8; 64 * 5]))),
    ]));
    assert!(
        inline_cubemap(
            &Bundle {
                unity_version: "6000.0.71f1".into(),
                files: Vec::new(),
            },
            &mut truncated,
        )
        .is_err()
    );
}

#[test]
fn inline_cubemap_decodes_six_compressed_astc_faces_to_rgba32() {
    // 4x4 ASTC 6x6 (format 50) void-extent block encoding constant RGBA=(0xFF, 0x80, 0x40, 0xFF).
    let astc_void: [u8; 16] = [
        0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x80, 0x80, 0x40, 0x40, 0xFF,
        0xFF,
    ];
    let mut six_faces = Vec::with_capacity(16 * 6);
    for _ in 0..6 {
        six_faces.extend_from_slice(&astc_void);
    }
    let mut body = Value::Map(Map::from(vec![
        ("m_Width".into(), Value::Scalar("4".into())),
        ("m_Height".into(), Value::Scalar("4".into())),
        ("m_TextureFormat".into(), Value::Scalar("50".into())),
        ("m_MipCount".into(), Value::Scalar("1".into())),
        ("m_ImageCount".into(), Value::Scalar("6".into())),
        ("image data".into(), Value::Scalar(hex(&six_faces))),
    ]));
    inline_cubemap(
        &Bundle {
            unity_version: "6000.0.71f1".into(),
            files: Vec::new(),
        },
        &mut body,
    )
    .unwrap();
    let Value::Map(map) = body else {
        panic!("cubemap map")
    };
    assert_eq!(scalar_i64(&map, "m_TextureFormat"), Some(4));
    let Some(Value::Scalar(data_hex)) = map.get("image data") else {
        panic!("decoded cubemap hex")
    };
    let rgba = unhex(data_hex);
    assert_eq!(rgba.len(), 6 * 4 * 4 * 4);
    assert_eq!(&rgba[0..4], &[0xFF, 0x80, 0x40, 0xFF]);
}

#[test]
fn hex_and_unhex_round_trip_all_byte_values() {
    let all: Vec<u8> = (0..=255u8).collect();
    let encoded = hex(&all);
    assert_eq!(encoded.len(), 512);
    assert_eq!(unhex(&encoded), all);
    assert_eq!(unhex(&encoded.to_ascii_uppercase()), all);
    assert!(hex(&[]).is_empty());
    assert!(unhex("").is_empty());
}

#[test]
fn inline_sprite_normalizes_binary_sprite_layout() {
    let mut rect = Map::default();
    rect.0.push(("x".into(), Value::Scalar("0".into())));
    rect.0.push(("width".into(), Value::Scalar("64".into())));

    let mut color = Map::default();
    color
        .0
        .push(("rgba".into(), Value::Scalar("4294967295".into())));
    let mut bone = Map::default();
    bone.0.push(("color".into(), Value::Map(color)));

    let mut trect = Map::default();
    trect.0.push(("x".into(), Value::Scalar("0".into())));
    let mut sub = Map::default();
    sub.0.push(("indexCount".into(), Value::Scalar("6".into())));
    let mut vd = Map::default();
    vd.0.push(("m_VertexCount".into(), Value::Scalar("4".into())));
    vd.0.push(("m_DataSize".into(), Value::Scalar("001122334455".into())));

    let mut rd = Map::default();
    rd.0.push(("textureRect".into(), Value::Map(trect)));
    rd.0.push(("m_SubMeshes".into(), Value::Seq(vec![Value::Map(sub)])));
    rd.0.push(("m_VertexData".into(), Value::Map(vd)));

    let mut body = Map::default();
    body.0
        .push(("m_IsPolygon".into(), Value::Scalar("false".into())));
    body.0.push(("m_Rect".into(), Value::Map(rect)));
    body.0
        .push(("m_Bones".into(), Value::Seq(vec![Value::Map(bone)])));
    body.0.push(("m_RD".into(), Value::Map(rd)));
    let mut val = Value::Map(body);

    inline_sprite(&mut val);

    let Value::Map(m) = &val else {
        panic!("expected map")
    };
    assert_eq!(m.get("m_IsPolygon"), Some(&Value::Scalar("0".into())));
    let Value::Map(r) = m.get("m_Rect").unwrap() else {
        panic!()
    };
    assert_eq!(r.get("serializedVersion"), Some(&Value::Scalar("2".into())));
    let Value::Seq(bones) = m.get("m_Bones").unwrap() else {
        panic!()
    };
    let Value::Map(b0) = &bones[0] else { panic!() };
    let Value::Map(c0) = b0.get("color").unwrap() else {
        panic!()
    };
    assert_eq!(
        c0.get("serializedVersion"),
        Some(&Value::Scalar("2".into()))
    );
    let Value::Map(rd_m) = m.get("m_RD").unwrap() else {
        panic!()
    };
    assert_eq!(
        rd_m.get("serializedVersion"),
        Some(&Value::Scalar("3".into()))
    );
    let Value::Map(tr) = rd_m.get("textureRect").unwrap() else {
        panic!()
    };
    assert_eq!(
        tr.get("serializedVersion"),
        Some(&Value::Scalar("2".into()))
    );
    let Value::Seq(subs) = rd_m.get("m_SubMeshes").unwrap() else {
        panic!()
    };
    let Value::Map(s0) = &subs[0] else { panic!() };
    assert_eq!(
        s0.get("serializedVersion"),
        Some(&Value::Scalar("2".into()))
    );
    let Value::Map(vd_m) = rd_m.get("m_VertexData").unwrap() else {
        panic!()
    };
    assert_eq!(
        vd_m.get("serializedVersion"),
        Some(&Value::Scalar("3".into()))
    );
    assert_eq!(vd_m.get("m_DataSize"), Some(&Value::Scalar("6".into())));
    assert_eq!(
        vd_m.get("_typelessdata"),
        Some(&Value::Scalar("001122334455".into()))
    );

    // Idempotent when called twice.
    inline_sprite(&mut val);
    let Value::Map(m2) = &val else { panic!() };
    let Value::Map(rd2) = m2.get("m_RD").unwrap() else {
        panic!()
    };
    let Value::Map(vd2) = rd2.get("m_VertexData").unwrap() else {
        panic!()
    };
    assert_eq!(vd2.get("m_DataSize"), Some(&Value::Scalar("6".into())));
    assert_eq!(
        vd2.get("_typelessdata"),
        Some(&Value::Scalar("001122334455".into()))
    );

    let mut true_body = Map::default();
    true_body
        .0
        .push(("m_IsPolygon".into(), Value::Scalar("true".into())));
    let mut v2_rd = Map::default();
    v2_rd
        .0
        .push(("m_SourceSkin".into(), Value::Seq(Vec::new())));
    true_body.0.push(("m_RD".into(), Value::Map(v2_rd)));
    let mut true_val = Value::Map(true_body);
    inline_sprite(&mut true_val);
    let Value::Map(tm) = &true_val else { panic!() };
    assert_eq!(tm.get("m_IsPolygon"), Some(&Value::Scalar("1".into())));
    let Value::Map(trd) = tm.get("m_RD").unwrap() else {
        panic!()
    };
    assert_eq!(
        trd.get("serializedVersion"),
        Some(&Value::Scalar("2".into()))
    );
}

#[test]
fn slim_shader_reads_parsed_form_and_falls_back_to_top_level_name() {
    let mut standard = Value::Map(Map::from(vec![
        ("m_Name".into(), Value::Scalar("StemFallback".into())),
        (
            "m_ParsedForm".into(),
            Value::Map(Map::from(vec![(
                "m_Name".into(),
                Value::Scalar("TextMeshPro/Mobile/Distance Field".into()),
            )])),
        ),
    ]));
    slim_shader(&mut standard);
    assert_eq!(
        standard.get("m_Name").and_then(Value::as_str),
        Some("TextMeshPro/Mobile/Distance Field")
    );

    let mut top_level_only = Value::Map(Map::from(vec![
        (
            "m_Name".into(),
            Value::Scalar("TextMeshPro/Distance Field".into()),
        ),
        (
            "m_Script".into(),
            Value::Scalar("Shader \"ignored\" {}".into()),
        ),
    ]));
    slim_shader(&mut top_level_only);
    assert_eq!(
        top_level_only.get("m_Name").and_then(Value::as_str),
        Some("TextMeshPro/Distance Field")
    );
    assert!(top_level_only.get("m_Script").is_none());

    let mut empty_parsed = Value::Map(Map::from(vec![
        ("m_Name".into(), Value::Scalar("Custom/Fallback".into())),
        (
            "m_ParsedForm".into(),
            Value::Map(Map::from(vec![(
                "m_Name".into(),
                Value::Scalar(String::new()),
            )])),
        ),
    ]));
    slim_shader(&mut empty_parsed);
    assert_eq!(
        empty_parsed.get("m_Name").and_then(Value::as_str),
        Some("Custom/Fallback")
    );

    let mut missing = Value::Map(Map::default());
    slim_shader(&mut missing);
    assert_eq!(missing.get("m_Name").and_then(Value::as_str), Some(""));
}

#[test]
fn compact_mode_keeps_non_readable_blocks_compact_and_decodes_readable_blocks() {
    let make_etc2_tex = |readable: i64| {
        // 4x4 ETC2_RGB4 (format 45) = 8 bytes (one compressed block)
        Value::Map(Map::from(vec![
            ("m_Name".into(), Value::Scalar("Compressed".into())),
            ("m_Width".into(), Value::Scalar("4".into())),
            ("m_Height".into(), Value::Scalar("4".into())),
            ("m_MipCount".into(), Value::Scalar("1".into())),
            ("m_TextureFormat".into(), Value::Scalar("45".into())),
            ("m_IsReadable".into(), Value::Scalar(readable.to_string())),
            (
                "image data".into(),
                Value::Scalar("0000000000000000".into()),
            ),
        ]))
    };
    let empty = Archive {
        unity_version: String::new(),
        nodes: Vec::new(),
        storage: ArchiveStorage::Eager(Vec::new()),
        serialized_indices: Mutex::new(HashMap::new()),
    };

    let mut non_readable = make_etc2_tex(0);
    inline_texture_with_mode(&empty, &mut non_readable, TextureInlineMode::Compact).unwrap();
    assert_eq!(
        non_readable.get("m_TextureFormat").and_then(Value::as_str),
        Some("45"),
        "non-readable compressed texture should stay compact"
    );
    assert_eq!(
        non_readable
            .get("image data")
            .and_then(Value::as_str)
            .map(str::len),
        Some(16),
        "8 compressed bytes = 16 hex chars"
    );

    let mut readable = make_etc2_tex(1);
    inline_texture_with_mode(&empty, &mut readable, TextureInlineMode::Compact).unwrap();
    assert_eq!(
        readable.get("m_TextureFormat").and_then(Value::as_str),
        Some("4"),
        "readable compressed texture must decode to RGBA32 so CPU GetPixel/GetPixels work"
    );
    assert_eq!(
        readable
            .get("image data")
            .and_then(Value::as_str)
            .map(str::len),
        Some(4 * 4 * 4 * 2),
    );
}

#[test]
fn decode_eac_norm_rgba_f32_handles_eac_r_rg_measured_control_npot_and_errors() {
    let to_f32s = |bytes: Vec<u8>| -> Vec<f32> {
        assert_eq!(bytes.len() % 4, 0);
        bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    };
    // EAC_R block: base=136 (0x88), multiplier=0 (effective 1), table=2, index=0 (modifier=-2)
    // -> raw = 136*8 + 4 - 2 = 1090, where measured ((1090*65567+1024)/2048 = 34896) differs
    // from unmeasured ((1090*65535+1023)/2047 = 34897) by 1 LSB.
    let r_block = [0x88u8, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    let measured = to_f32s(decode_eac_norm_rgba_f32(41, &r_block, 3, 2, true).unwrap());
    let unmeasured = to_f32s(decode_eac_norm_rgba_f32(41, &r_block, 3, 2, false).unwrap());
    assert_eq!(measured.len(), 3 * 2 * 4);
    assert_eq!(unmeasured.len(), 3 * 2 * 4);
    // R channel is decoded; G=0, B=0, A=1 for EAC_R.
    assert_eq!(measured[0], 34896.0 / 65535.0);
    assert_eq!(unmeasured[0], 34897.0 / 65535.0);
    assert_eq!(measured[1], 0.0);
    assert_eq!(measured[2], 0.0);
    assert_eq!(measured[3], 1.0);
    // Compat control: measured and unmeasured formulas produce distinct values at raw=1090.
    assert_ne!(measured[0], unmeasured[0]);

    // EAC_RG (43) decodes both R and G channels with B=0, A=1.
    let mut rg_block = [0u8; 16];
    rg_block[0] = 0x80;
    rg_block[1] = 0x10;
    rg_block[8] = 0x40;
    rg_block[9] = 0x10;
    let rg = to_f32s(decode_eac_norm_rgba_f32(43, &rg_block, 4, 4, true).unwrap());
    assert_eq!(rg.len(), 4 * 4 * 4);
    assert!(rg[0] > rg[1] && rg[1] > 0.0);
    assert_eq!(rg[2], 0.0);
    assert_eq!(rg[3], 1.0);

    // Short buffers and unsupported formats fail explicitly.
    assert!(decode_eac_norm_rgba_f32(41, &r_block[..4], 4, 4, true).is_none());
    assert!(decode_eac_norm_rgba_f32(43, &r_block, 4, 4, true).is_none());
    assert!(decode_eac_norm_rgba_f32(45, &rg_block, 4, 4, true).is_none());
}

#[test]
fn compact_inlining_transcodes_crunch_textures_directly_to_native_gpu_blocks() {
    // Synthetic 8x4 2-mip Crunch archives (mip 0: red [255,0,0,255], mip 1: green [0,255,0,128]).
    const CASES: &[(i32, i32, usize, &str)] = &[
        (
            28,
            10,
            24, // 2 blocks (16B) + 1 block (8B)
            "4878004e507900000092ec7000080004020100000000000000000000010000000000004e000018000200006600000c000100000000000000000000000000000000001e000072000000900000009100826100000000000425920081304000000000000acd9a660042608000000000001840000156608000000000001c900053000000000000008000cc000000000000020040",
        ),
        (
            29,
            12,
            48, // 2 blocks (32B) + 1 block (16B)
            "4878004e893d000000bfeccd00080004020102000000000000000000010000000000004e000018000200006600000c000100007200000c000200007e00000b00010032000089000000bb000000bd00826100000000000425920081304000000000000acd9a660042608000000000001840000206608000000000001f430000066000000000000010000156608000000000001c900053000000000000008000cc00000000000002000a60000000000000100019800000000000004020004000",
        ),
        (
            64,
            34,
            24,
            "4878004ed97a000000877efc0008000402010a000000000000000000010000000000004e00000d000200005b00000c000100000000000000000000000000000000001e0000670000008500000086008261000000000004299262c0001a640000000000001a0000001a640000000000001900029800000000000004000660000000000000101050",
        ),
        (
            65,
            47,
            48,
            "4878004e9173000000b54f740008000402010c000000000000000000010000000000004e00000d000200005b00000c000100006700000d000200007400000c00010031000080000000b1000000b3008261000000000004299262c0001a640000000000001a000002062080000000000522d63600009660800000000000199000001a640000000000001900029800000000000004000660000000000000100053000000000000008000cc0000000000000224004400",
        ),
    ];

    let empty = Bundle {
        unity_version: "6000.0.71f1".into(),
        files: Vec::new(),
    };

    for &(crunch_fmt, expected_block_fmt, expected_block_bytes, archive_hex) in CASES {
        // Standalone Compact mode: transcodes to native blocks and omits m_SourceTextureData.
        let mut compact = Value::Map(Map::from(vec![
            ("m_Width".into(), Value::Scalar("8".into())),
            ("m_Height".into(), Value::Scalar("4".into())),
            (
                "m_TextureFormat".into(),
                Value::Scalar(crunch_fmt.to_string()),
            ),
            ("m_MipCount".into(), Value::Scalar("2".into())),
            ("m_IsReadable".into(), Value::Scalar("0".into())),
            ("image data".into(), Value::Scalar(archive_hex.into())),
        ]));
        inline_texture_with_mode(&empty, &mut compact, TextureInlineMode::Compact).unwrap();
        let Value::Map(map) = compact else {
            panic!("texture map")
        };
        assert_eq!(
            scalar_i64(&map, "m_TextureFormat"),
            Some(expected_block_fmt as i64)
        );
        assert_eq!(
            scalar_i64(&map, "m_SourceTextureFormat"),
            Some(crunch_fmt as i64)
        );
        assert_eq!(scalar_i64(&map, "m_SourceMipCount"), Some(2));
        assert_eq!(scalar_i64(&map, "m_MipCount"), Some(2));
        assert!(map.get("m_SourceTextureData").is_none());
        let blocks = unhex(map.get("image data").and_then(Value::as_str).unwrap());
        assert_eq!(blocks.len(), expected_block_bytes);

        // Verify decoded pixels from unpacked blocks: mip 0 is red, mip 1 is green.
        let decoded = decode_texture_mips(expected_block_fmt, &blocks, 8, 4, 2)
            .unwrap()
            .unwrap();
        assert_eq!(decoded.len(), (8 * 4 + 4 * 2) * 4);
        assert!(decoded[0] > 240 && decoded[1] < 16 && decoded[2] < 16 && decoded[3] == 255);
        let mip1_start = 8 * 4 * 4;
        assert!(
            decoded[mip1_start] < 16
                && decoded[mip1_start + 1] > 240
                && decoded[mip1_start + 2] < 16
        );
        if matches!(crunch_fmt, 29 | 65) {
            assert!((decoded[mip1_start + 3] as i32 - 128).abs() <= 4);
        }

        // Editor CompactKeepDecodedSource mode: keeps m_SourceTextureData alongside unpacked blocks.
        let mut editor = Value::Map(Map::from(vec![
            ("m_Width".into(), Value::Scalar("8".into())),
            ("m_Height".into(), Value::Scalar("4".into())),
            (
                "m_TextureFormat".into(),
                Value::Scalar(crunch_fmt.to_string()),
            ),
            ("m_MipCount".into(), Value::Scalar("2".into())),
            ("m_IsReadable".into(), Value::Scalar("0".into())),
            ("image data".into(), Value::Scalar(archive_hex.into())),
        ]));
        inline_texture_with_mode(
            &empty,
            &mut editor,
            TextureInlineMode::CompactKeepDecodedSource,
        )
        .unwrap();
        let Value::Map(ed_map) = editor else {
            panic!("editor map")
        };
        assert_eq!(
            scalar_i64(&ed_map, "m_TextureFormat"),
            Some(expected_block_fmt as i64)
        );
        assert_eq!(
            ed_map.get("m_SourceTextureData").and_then(Value::as_str),
            Some(archive_hex)
        );

        // Readable Crunch texture in Compact mode must still decode to RGBA32 for CPU pixel APIs.
        let mut readable = Value::Map(Map::from(vec![
            ("m_Width".into(), Value::Scalar("8".into())),
            ("m_Height".into(), Value::Scalar("4".into())),
            (
                "m_TextureFormat".into(),
                Value::Scalar(crunch_fmt.to_string()),
            ),
            ("m_MipCount".into(), Value::Scalar("2".into())),
            ("m_IsReadable".into(), Value::Scalar("1".into())),
            ("image data".into(), Value::Scalar(archive_hex.into())),
        ]));
        inline_texture_with_mode(&empty, &mut readable, TextureInlineMode::Compact).unwrap();
        let Value::Map(rd_map) = readable else {
            panic!("readable map")
        };
        assert_eq!(scalar_i64(&rd_map, "m_TextureFormat"), Some(4));
        assert_eq!(
            scalar_i64(&rd_map, "m_SourceTextureFormat"),
            Some(crunch_fmt as i64)
        );
    }

    // Malformed header with high level count and bad signature must return None cleanly without panicking.
    let mut bad = vec![0u8; 74];
    bad[16] = 255;
    assert!(crate::crunch_unpack::unpack_crunch_blocks(65, &bad, 8, 4, 2).is_none());
    // Valid magic but out-of-bounds level table must also return None without panicking.
    bad[0] = 0x48;
    bad[1] = 0x78;
    assert!(crate::crunch_unpack::unpack_crunch_blocks(65, &bad, 8, 4, 2).is_none());
    // Non-crunch format must return None immediately.
    assert!(crate::crunch_unpack::unpack_crunch_blocks(4, &bad, 8, 4, 2).is_none());

    // Malformed offsets (tables_ofs, palette ofs, level_ofs past EOF), every byte-truncation
    // prefix, and corrupted bitstream bytes must fail cleanly without panicking on both Unity
    // and legacy Crunch decode paths.
    for &(crunch_fmt, _, _, archive_hex) in CASES {
        let valid = unhex(archive_hex);

        // Every truncation prefix (0..len) must return None cleanly.
        for cut in 0..valid.len() {
            let res =
                crate::crunch_unpack::unpack_crunch_blocks(crunch_fmt, &valid[..cut], 8, 4, 2);
            assert!(res.is_none(), "truncated prefix {cut} for fmt {crunch_fmt}");
        }

        // Out-of-bounds offsets for color_endpoints (33..36), color_selectors (41..44),
        // alpha_endpoints (49..52), alpha_selectors (57..60), tables_ofs (67..70),
        // and level_ofs[0] (70..74) must be rejected without panicking.
        for ofs_pos in [33usize, 41, 49, 57, 67] {
            let mut mutated = valid.clone();
            mutated[ofs_pos] = 0xFF;
            mutated[ofs_pos + 1] = 0xFF;
            mutated[ofs_pos + 2] = 0xFF;
            assert!(
                crate::crunch_unpack::unpack_crunch_blocks(crunch_fmt, &mutated, 8, 4, 2).is_none(),
                "oob 24-bit offset at {ofs_pos} for fmt {crunch_fmt}"
            );
        }
        {
            let mut mutated = valid.clone();
            mutated[70..74].copy_from_slice(&0x00FF_FFFFu32.to_be_bytes());
            assert!(
                crate::crunch_unpack::unpack_crunch_blocks(crunch_fmt, &mutated, 8, 4, 2).is_none(),
                "oob level_ofs[0] for fmt {crunch_fmt}"
            );
        }

        // Single-byte corruptions across the payload (tables, palettes, level bitstreams) must
        // never panic (either cleanly reject or decode without OOB/overflow).
        for pos in 70..valid.len() {
            let mut mutated = valid.clone();
            mutated[pos] ^= 0xFF;
            let _ = crate::crunch_unpack::unpack_crunch_blocks(crunch_fmt, &mut mutated, 8, 4, 2);
        }
    }
}
