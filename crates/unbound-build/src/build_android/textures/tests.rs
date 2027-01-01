use super::*;

#[test]
fn texture_plan_is_deterministic_and_invalidates_only_the_changed_texture() {
    let root = std::env::temp_dir().join(format!(
        "unbound-texture-plan-{}",
        crate::incremental::unique_tmp_suffix()
    ));
    fs::create_dir_all(&root).unwrap();
    let names = ["left.png", "middle.png", "right.png"];
    for name in names {
        fs::write(root.join(name), name.as_bytes()).unwrap();
    }
    let plan = || {
        names
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let candidate = TexCandidate {
                    index,
                    old_pack_path: format!("assets/{name}"),
                    source_path: root.join(name),
                    ext_lower: "png".into(),
                    srgb: None,
                    is_cubemap: false,
                    ext_requires_host_decode: false,
                    force_uncompressed: false,
                };
                let entry = plan_texture(
                    candidate,
                    AndroidTextureCompression::Etc2,
                    Default::default(),
                    false,
                    false,
                    false,
                )
                .unwrap();
                (entry.job.index, entry.job.old_pack_path, entry.hash_hex)
            })
            .collect::<Vec<_>>()
    };
    let before = plan();
    assert_eq!(before, plan());
    fs::write(root.join("middle.png"), b"edited.png").unwrap();
    let after = plan();
    assert_eq!(after, plan());
    assert_eq!(before[0], after[0]);
    assert_eq!(before[2], after[2]);
    assert_eq!(after[1].0, 1);
    assert_eq!(after[1].1, "assets/middle.png");
    assert_ne!(before[1].2, after[1].2);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn texture_meta_uncompressed_reads_real_unity_platform_settings() {
    let dir = std::env::temp_dir().join(format!("unbound_android_tex_meta_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let p_default_uncompressed = dir.join("a.png");
    fs::write(
        format!("{}.meta", p_default_uncompressed.display()),
        "fileFormatVersion: 2\nguid: 00000000000000000000000000000001\nTextureImporter:\n  serializedVersion: 12\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: DefaultTexturePlatform\n    textureCompression: 0\n",
    )
    .unwrap();
    assert!(texture_meta_compression_flags(&p_default_uncompressed).0);

    let p_android_rgba32 = dir.join("b.png");
    fs::write(
        format!("{}.meta", p_android_rgba32.display()),
        "fileFormatVersion: 2\nguid: 00000000000000000000000000000002\nTextureImporter:\n  serializedVersion: 12\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: DefaultTexturePlatform\n    textureCompression: 1\n  - serializedVersion: 3\n    buildTarget: Android\n    overridden: 1\n    textureFormat: 4\n    textureCompression: 1\n",
    )
    .unwrap();
    assert!(texture_meta_compression_flags(&p_android_rgba32).0);

    let p_android_compressed = dir.join("c.png");
    fs::write(
        format!("{}.meta", p_android_compressed.display()),
        "fileFormatVersion: 2\nguid: 00000000000000000000000000000003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n  - serializedVersion: 3\n    buildTarget: Android\n    overridden: 1\n    maxTextureSize: 512\n    textureFormat: 47\n    textureCompression: 1\n",
    )
    .unwrap();
    let (uncompressed, _dilate, max_size) = texture_meta_compression_flags(&p_android_compressed);
    assert!(!uncompressed);
    assert_eq!(max_size, Some(512));

    // Sprite textures also honor Android `maxTextureSize` downscaling (matching
    // `ANDROID_TEXTURE_META_POLICY.scale_sprites_to_imported_dims = true`).
    let p_android_sprite = dir.join("sprite.png");
    fs::write(
        format!("{}.meta", p_android_sprite.display()),
        "fileFormatVersion: 2\nguid: 00000000000000000000000000000004\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  alphaIsTransparency: 1\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: Android\n    overridden: 1\n    maxTextureSize: 512\n    textureCompression: 1\n",
    )
    .unwrap();
    let (sprite_uncompressed, sprite_dilate, sprite_max_size) =
        texture_meta_compression_flags(&p_android_sprite);
    assert!(!sprite_uncompressed);
    assert!(sprite_dilate);
    assert_eq!(sprite_max_size, Some(512));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compress_android_textures_handles_headerless_tga_and_downscales_non_sprite() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_android_tga_compress_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let assets = dir.join("Assets");
    let settings = dir.join("ProjectSettings");
    let packages = dir.join("Packages");
    fs::create_dir_all(&assets).unwrap();
    fs::create_dir_all(&settings).unwrap();
    fs::create_dir_all(&packages).unwrap();
    fs::write(
        settings.join("ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

    // Build an uncompressed 64x64 32-bit BGRA TGA (headerless, no magic bytes) with a
    // solid bright-red left half and transparent-black right half.
    let (w, h) = (64u16, 64u16);
    let mut tga = vec![0u8; 18 + (w as usize) * (h as usize) * 4];
    tga[2] = 2; // uncompressed true-color
    tga[12..14].copy_from_slice(&w.to_le_bytes());
    tga[14..16].copy_from_slice(&h.to_le_bytes());
    tga[16] = 32; // 32 bpp BGRA
    tga[17] = 0x28; // top-left origin, 8 alpha bits
    for y in 0..h as usize {
        for x in 0..w as usize {
            let off = 18 + (y * w as usize + x) * 4;
            if x < 32 {
                tga[off] = 0; // B
                tga[off + 1] = 0; // G
                tga[off + 2] = 255; // R
                tga[off + 3] = 255; // A
            }
        }
    }
    let tga_path = assets.join("Hero.tga");
    fs::write(&tga_path, &tga).unwrap();
    fs::write(
        format!("{}.meta", tga_path.display()),
        "fileFormatVersion: 2\nguid: 00000000000000000000000000000009\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  alphaIsTransparency: 1\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: Android\n    overridden: 1\n    maxTextureSize: 32\n    textureCompression: 1\n",
    )
    .unwrap();

    let project = Project::open(&dir).unwrap();
    let unbound_assets = dir.join("stage/assets/unbound");
    let staged_tga = unbound_assets.join("assets/Assets/Hero.tga");
    fs::create_dir_all(staged_tga.parent().unwrap()).unwrap();
    fs::copy(&tga_path, &staged_tga).unwrap();

    let mut packed_assets = vec!["assets/Assets/Hero.tga".to_string()];
    let mut asset_index = vec![PackedAssetEntry {
        guid: "00000000000000000000000000000009".to_string(),
        unity_path: "Assets/Hero.tga".to_string(),
        pack_path: "assets/Assets/Hero.tga".to_string(),
        kind: "texture".to_string(),
        main_file_id: 0,
        main_name: None,
        shader_name: None,
        texture: None,
        audio: None,
    }];

    compress_android_textures(
        &project,
        &unbound_assets,
        &mut packed_assets,
        &mut asset_index,
        AndroidTextureCompression::Astc4x4,
    )
    .unwrap();

    assert_eq!(asset_index[0].pack_path, "assets/Assets/Hero.tga.utex");
    assert_eq!(packed_assets, vec!["assets/Assets/Hero.tga.utex"]);
    let utex_bytes = fs::read(unbound_assets.join("assets/Assets/Hero.tga.utex")).unwrap();
    let parsed = unbound_bundle::utex::decode(&utex_bytes).unwrap();
    assert_eq!((parsed.width, parsed.height), (32, 32));
    assert_eq!(parsed.format, unbound_bundle::utex::UtexFormat::Astc4x4);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compress_android_textures_decodes_psd_and_exr_including_small_and_uncompressed() {
    fn build_rgba_psd(w: u32, h: u32, rgba_top_down: &[u8]) -> Vec<u8> {
        let mut psd = Vec::new();
        psd.extend_from_slice(b"8BPS");
        psd.extend_from_slice(&1u16.to_be_bytes()); // version 1
        psd.extend_from_slice(&[0u8; 6]); // reserved
        psd.extend_from_slice(&4u16.to_be_bytes()); // 4 channels (RGBA)
        psd.extend_from_slice(&h.to_be_bytes());
        psd.extend_from_slice(&w.to_be_bytes());
        psd.extend_from_slice(&8u16.to_be_bytes()); // 8-bit depth
        psd.extend_from_slice(&3u16.to_be_bytes()); // RGB mode
        psd.extend_from_slice(&0u32.to_be_bytes()); // color mode data len
        psd.extend_from_slice(&0u32.to_be_bytes()); // image resources len
        psd.extend_from_slice(&0u32.to_be_bytes()); // layer/mask info len
        psd.extend_from_slice(&0u16.to_be_bytes()); // raw (uncompressed) image data
        for ch in 0..4 {
            for px in rgba_top_down.chunks_exact(4) {
                psd.push(px[ch]);
            }
        }
        psd
    }

    let dir = std::env::temp_dir().join(format!(
        "unbound_android_psd_exr_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let assets = dir.join("Assets");
    let settings = dir.join("ProjectSettings");
    let packages = dir.join("Packages");
    fs::create_dir_all(&assets).unwrap();
    fs::create_dir_all(&settings).unwrap();
    fs::create_dir_all(&packages).unwrap();
    fs::write(
        settings.join("ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    // Linear color space (m_ActiveColorSpace: 1) preserves unclamped linear HDR EXR radiance.
    fs::write(
        settings.join("ProjectSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ActiveColorSpace: 1\n",
    )
    .unwrap();
    fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

    // 1) 32x32 RGBA PSD (eligible for ETC2 block compression).
    let mut big_pixels = vec![0u8; 32 * 32 * 4];
    for px in big_pixels.chunks_exact_mut(4) {
        px.copy_from_slice(&[30, 144, 255, 180]);
    }
    let big_psd = assets.join("Gradient.psd");
    fs::write(&big_psd, build_rgba_psd(32, 32, &big_pixels)).unwrap();
    fs::write(
        format!("{}.meta", big_psd.display()),
        "fileFormatVersion: 2\nguid: 00000000000000000000000000000011\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  alphaIsTransparency: 1\n",
    )
    .unwrap();

    // 2) 16x4 ramp PSD (height < 16 -> must still be decoded to UtexFormat::Rgba8).
    let mut ramp_pixels = vec![0u8; 16 * 4 * 4];
    for px in ramp_pixels.chunks_exact_mut(4) {
        px.copy_from_slice(&[200, 100, 50, 255]);
    }
    let ramp_psd = assets.join("Ramp.psd");
    fs::write(&ramp_psd, build_rgba_psd(16, 4, &ramp_pixels)).unwrap();
    fs::write(
        format!("{}.meta", ramp_psd.display()),
        "fileFormatVersion: 2\nguid: 00000000000000000000000000000012\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n",
    )
    .unwrap();

    // 3) 16x16 opaque HDR EXR (must preserve HDR radiance > 1.0 as UtexFormat::Rgba16F).
    let exr_pixels: Vec<f32> = [3.5f32, 0.25, 2.25, 1.0].repeat(16 * 16);
    let exr_bytes = unbound_assets::image_io::encode_rgba_f32(16, 16, &exr_pixels, false).unwrap();
    let exr_path = assets.join("Probe.exr");
    fs::write(&exr_path, &exr_bytes).unwrap();
    fs::write(
        format!("{}.meta", exr_path.display()),
        "fileFormatVersion: 2\nguid: 00000000000000000000000000000013\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n",
    )
    .unwrap();

    let project = Project::open(&dir).unwrap();
    let unbound_assets = dir.join("stage/assets/unbound");
    for name in ["Gradient.psd", "Ramp.psd", "Probe.exr"] {
        let dst = unbound_assets.join("assets/Assets").join(name);
        fs::create_dir_all(dst.parent().unwrap()).unwrap();
        fs::copy(assets.join(name), &dst).unwrap();
    }

    let mut packed_assets = vec![
        "assets/Assets/Gradient.psd".to_string(),
        "assets/Assets/Ramp.psd".to_string(),
        "assets/Assets/Probe.exr".to_string(),
    ];
    let mut asset_index = vec![
        PackedAssetEntry {
            guid: "00000000000000000000000000000011".to_string(),
            unity_path: "Assets/Gradient.psd".to_string(),
            pack_path: "assets/Assets/Gradient.psd".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        },
        PackedAssetEntry {
            guid: "00000000000000000000000000000012".to_string(),
            unity_path: "Assets/Ramp.psd".to_string(),
            pack_path: "assets/Assets/Ramp.psd".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        },
        PackedAssetEntry {
            guid: "00000000000000000000000000000013".to_string(),
            unity_path: "Assets/Probe.exr".to_string(),
            pack_path: "assets/Assets/Probe.exr".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        },
    ];

    compress_android_textures(
        &project,
        &unbound_assets,
        &mut packed_assets,
        &mut asset_index,
        AndroidTextureCompression::Etc2,
    )
    .unwrap();

    assert_eq!(asset_index[0].pack_path, "assets/Assets/Gradient.psd.utex");
    assert_eq!(asset_index[1].pack_path, "assets/Assets/Ramp.psd.utex");
    assert_eq!(asset_index[2].pack_path, "assets/Assets/Probe.exr.utex");

    let g = unbound_bundle::utex::decode(
        &fs::read(unbound_assets.join("assets/Assets/Gradient.psd.utex")).unwrap(),
    )
    .unwrap();
    assert_eq!((g.width, g.height), (32, 32));
    assert_eq!(g.format, unbound_bundle::utex::UtexFormat::Etc2Rgba8);

    let r = unbound_bundle::utex::decode(
        &fs::read(unbound_assets.join("assets/Assets/Ramp.psd.utex")).unwrap(),
    )
    .unwrap();
    assert_eq!((r.width, r.height), (16, 4));
    assert_eq!(r.format, unbound_bundle::utex::UtexFormat::Rgba8);
    assert_eq!(&r.blocks()[0..4], &[200, 100, 50, 255]);

    let e = unbound_bundle::utex::decode(
        &fs::read(unbound_assets.join("assets/Assets/Probe.exr.utex")).unwrap(),
    )
    .unwrap();
    assert_eq!((e.width, e.height), (16, 16));
    assert_eq!(e.format, unbound_bundle::utex::UtexFormat::Rgba16F);
    assert!(!e.srgb);
    let e_hdr =
        unbound_bundle::utex::decode_to_rgba32f(e.format, e.width, e.height, e.blocks()).unwrap();
    let er = f32::from_le_bytes(e_hdr[0..4].try_into().unwrap());
    let eb = f32::from_le_bytes(e_hdr[8..12].try_into().unwrap());
    assert!((er - 3.5).abs() < 1e-2, "EXR HDR red={er} should stay ~3.5");
    assert!(
        (eb - 2.25).abs() < 1e-2,
        "EXR HDR blue={eb} should stay ~2.25"
    );

    // Control: AndroidTextureCompression::None still host-decodes PSD (including misnamed
    // .png with 8BPS magic) and EXR (preserving unclamped HDR Rgba16F).
    let misnamed_psd = assets.join("Misnamed.png");
    fs::write(&misnamed_psd, build_rgba_psd(16, 4, &ramp_pixels)).unwrap();
    let exr_alpha_pixels: Vec<f32> = [2.5f32, 0.25, 4.75, 0.5].repeat(8 * 8);
    let exr_alpha_bytes =
        unbound_assets::image_io::encode_rgba_f32(8, 8, &exr_alpha_pixels, false).unwrap();
    let exr_srgb = assets.join("ProbeSrgb.exr");
    let exr_linear = assets.join("ProbeLinear.exr");
    fs::write(&exr_srgb, &exr_alpha_bytes).unwrap();
    fs::write(&exr_linear, &exr_alpha_bytes).unwrap();

    let stage_none = dir.join("stage-none/assets/unbound");
    for (src, name) in [
        (&big_psd, "Gradient.psd"),
        (&misnamed_psd, "Misnamed.png"),
        (&exr_srgb, "ProbeSrgb.exr"),
        (&exr_linear, "ProbeLinear.exr"),
    ] {
        let dst = stage_none.join("assets/Assets").join(name);
        fs::create_dir_all(dst.parent().unwrap()).unwrap();
        fs::copy(src, &dst).unwrap();
    }
    let mut packed_none = vec![
        "assets/Assets/Gradient.psd".to_string(),
        "assets/Assets/Misnamed.png".to_string(),
        "assets/Assets/ProbeSrgb.exr".to_string(),
        "assets/Assets/ProbeLinear.exr".to_string(),
    ];
    let mut index_none = vec![
        PackedAssetEntry {
            guid: "00000000000000000000000000000011".to_string(),
            unity_path: "Assets/Gradient.psd".to_string(),
            pack_path: "assets/Assets/Gradient.psd".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        },
        PackedAssetEntry {
            guid: "00000000000000000000000000000014".to_string(),
            unity_path: "Assets/Misnamed.png".to_string(),
            pack_path: "assets/Assets/Misnamed.png".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        },
        PackedAssetEntry {
            guid: "00000000000000000000000000000015".to_string(),
            unity_path: "Assets/ProbeSrgb.exr".to_string(),
            pack_path: "assets/Assets/ProbeSrgb.exr".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: Some(PackedTextureMeta {
                srgb: true,
                filter_mode: 1,
                wrap_u: 0,
                wrap_v: 0,
                wrap_w: 0,
                aniso_level: 1,
                readable: false,
                alpha_is_transparency: false,
                is_cubemap: false,
                mipmaps: false,
                usage_mode: 0,
                ignore_mipmap_limit: false,
                sprites: Vec::new(),
                secondary_textures: Vec::new(),
            }),
            audio: None,
        },
        PackedAssetEntry {
            guid: "00000000000000000000000000000016".to_string(),
            unity_path: "Assets/ProbeLinear.exr".to_string(),
            pack_path: "assets/Assets/ProbeLinear.exr".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: Some(PackedTextureMeta {
                srgb: false,
                filter_mode: 1,
                wrap_u: 0,
                wrap_v: 0,
                wrap_w: 0,
                aniso_level: 1,
                readable: false,
                alpha_is_transparency: false,
                is_cubemap: false,
                mipmaps: false,
                usage_mode: 0,
                ignore_mipmap_limit: false,
                sprites: Vec::new(),
                secondary_textures: Vec::new(),
            }),
            audio: None,
        },
    ];
    compress_android_textures(
        &project,
        &stage_none,
        &mut packed_none,
        &mut index_none,
        AndroidTextureCompression::None,
    )
    .unwrap();
    assert_eq!(index_none[0].pack_path, "assets/Assets/Gradient.psd.utex");
    let g_none = unbound_bundle::utex::decode(
        &fs::read(stage_none.join("assets/Assets/Gradient.psd.utex")).unwrap(),
    )
    .unwrap();
    assert_eq!(g_none.format, unbound_bundle::utex::UtexFormat::Rgba8);

    assert_eq!(index_none[1].pack_path, "assets/Assets/Misnamed.png.utex");
    let m_none = unbound_bundle::utex::decode(
        &fs::read(stage_none.join("assets/Assets/Misnamed.png.utex")).unwrap(),
    )
    .unwrap();
    assert_eq!(m_none.format, unbound_bundle::utex::UtexFormat::Rgba8);
    assert_eq!(&m_none.blocks()[0..4], &[200, 100, 50, 255]);

    // HDR EXR preserves unclamped float16 radiance (> 1.0) and stays linear (srgb == false).
    assert_eq!(index_none[2].pack_path, "assets/Assets/ProbeSrgb.exr.utex");
    let s_none = unbound_bundle::utex::decode(
        &fs::read(stage_none.join("assets/Assets/ProbeSrgb.exr.utex")).unwrap(),
    )
    .unwrap();
    assert!(!s_none.srgb);
    assert_eq!(s_none.format, unbound_bundle::utex::UtexFormat::Rgba16F);
    let s_hdr = unbound_bundle::utex::decode_to_rgba32f(
        s_none.format,
        s_none.width,
        s_none.height,
        s_none.blocks(),
    )
    .unwrap();
    assert!((f32::from_le_bytes(s_hdr[0..4].try_into().unwrap()) - 2.5).abs() < 1e-2);
    assert!((f32::from_le_bytes(s_hdr[8..12].try_into().unwrap()) - 4.75).abs() < 1e-2);

    assert_eq!(
        index_none[3].pack_path,
        "assets/Assets/ProbeLinear.exr.utex"
    );
    let l_none = unbound_bundle::utex::decode(
        &fs::read(stage_none.join("assets/Assets/ProbeLinear.exr.utex")).unwrap(),
    )
    .unwrap();
    assert!(!l_none.srgb);
    assert_eq!(l_none.format, unbound_bundle::utex::UtexFormat::Rgba16F);
    let l_hdr = unbound_bundle::utex::decode_to_rgba32f(
        l_none.format,
        l_none.width,
        l_none.height,
        l_none.blocks(),
    )
    .unwrap();
    assert!((f32::from_le_bytes(l_hdr[0..4].try_into().unwrap()) - 2.5).abs() < 1e-2);
    assert!((f32::from_le_bytes(l_hdr[12..16].try_into().unwrap()) - 0.5).abs() < 1e-2);

    // Control: switching ProjectSettings.asset to Gamma color space (m_ActiveColorSpace: 0)
    // must invalidate the android-tex-cache entry and gamma-encode 2D HDR EXR radiance
    // (matching Unity 6000.0's TextureImporter and desktop .utex baking).
    fs::write(
        settings.join("ProjectSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ActiveColorSpace: 0\n",
    )
    .unwrap();
    let project_gamma = Project::open(&dir).unwrap();
    let stage_gamma = dir.join("stage-gamma/assets/unbound");
    let dst_gamma = stage_gamma.join("assets/Assets/Probe.exr");
    fs::create_dir_all(dst_gamma.parent().unwrap()).unwrap();
    fs::copy(&exr_path, &dst_gamma).unwrap();
    let mut packed_gamma = vec!["assets/Assets/Probe.exr".to_string()];
    let mut index_gamma = vec![PackedAssetEntry {
        guid: "00000000000000000000000000000013".to_string(),
        unity_path: "Assets/Probe.exr".to_string(),
        pack_path: "assets/Assets/Probe.exr".to_string(),
        kind: "texture".to_string(),
        main_file_id: 0,
        main_name: None,
        shader_name: None,
        texture: None,
        audio: None,
    }];
    compress_android_textures(
        &project_gamma,
        &stage_gamma,
        &mut packed_gamma,
        &mut index_gamma,
        AndroidTextureCompression::Etc2,
    )
    .unwrap();
    let g_exr = unbound_bundle::utex::decode(
        &fs::read(stage_gamma.join("assets/Assets/Probe.exr.utex")).unwrap(),
    )
    .unwrap();
    assert_eq!(g_exr.format, unbound_bundle::utex::UtexFormat::Rgba16F);
    let g_hdr = unbound_bundle::utex::decode_to_rgba32f(
        g_exr.format,
        g_exr.width,
        g_exr.height,
        g_exr.blocks(),
    )
    .unwrap();
    let gr = f32::from_le_bytes(g_hdr[0..4].try_into().unwrap());
    assert!(
        (gr - 1.768).abs() < 0.05,
        "Gamma-space Android EXR red should be gamma-encoded (~1.77), got {gr}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compress_android_textures_encodes_exr_lightmaps_matching_target_lighting_encoding() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_android_lightmap_enc_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let assets = dir.join("Assets");
    let settings_dir = dir.join("ProjectSettings");
    let packages = dir.join("Packages");
    fs::create_dir_all(&assets).unwrap();
    fs::create_dir_all(&settings_dir).unwrap();
    fs::create_dir_all(&packages).unwrap();
    fs::write(
        settings_dir.join("ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

    // Linear radiance (1.0, 0.25, 0.0, 1.0) in a 16x16 Lightmap EXR (textureType: 6).
    let exr_pixels: Vec<f32> = [1.0f32, 0.25, 0.0, 1.0].repeat(16 * 16);
    let exr_bytes = unbound_assets::image_io::encode_rgba_f32(16, 16, &exr_pixels, false).unwrap();
    let lm_path = assets.join("Lightmap-0_comp_light.exr");
    fs::write(&lm_path, &exr_bytes).unwrap();
    fs::write(
        format!("{}.meta", lm_path.display()),
        "fileFormatVersion: 2\nguid: 00000000000000000000000000000021\nTextureImporter:\n  serializedVersion: 12\n  textureType: 6\n  mipmaps:\n    sRGBTexture: 1\n",
    )
    .unwrap();

    // 1) Default Unity 6000.0 Android lightmap encoding quality is Low -> DoubleLDR
    //    (matching UNITY_LIGHTMAP_DLDR_ENCODING shader define).
    fs::write(
        settings_dir.join("ProjectSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Test\n",
    )
    .unwrap();
    let project_dldr = Project::open(&dir).unwrap();
    let lighting_dldr = project_dldr.settings.lighting_encodings("Android");
    assert_eq!(
        lighting_dldr.lightmap,
        unbound_compat::HdrEncoding::DoubleLdr
    );
    let meta_dldr = parse_packed_texture_meta(&lm_path, lighting_dldr).unwrap();
    assert_eq!(
        meta_dldr.usage_mode,
        unbound_assets::texture::usage_mode::LIGHTMAP_DOUBLE_LDR
    );
    assert!(meta_dldr.srgb);

    let stage_dldr = dir.join("stage_dldr");
    let dst_dldr = stage_dldr.join("assets/Assets/Lightmap-0_comp_light.exr");
    fs::create_dir_all(dst_dldr.parent().unwrap()).unwrap();
    fs::copy(&lm_path, &dst_dldr).unwrap();
    let mut packed_dldr = vec!["assets/Assets/Lightmap-0_comp_light.exr".to_string()];
    let mut index_dldr = vec![PackedAssetEntry {
        guid: "00000000000000000000000000000021".to_string(),
        unity_path: "Assets/Lightmap-0_comp_light.exr".to_string(),
        pack_path: "assets/Assets/Lightmap-0_comp_light.exr".to_string(),
        kind: "texture".to_string(),
        main_file_id: 0,
        main_name: None,
        shader_name: None,
        texture: Some(meta_dldr),
        audio: None,
    }];
    compress_android_textures(
        &project_dldr,
        &stage_dldr,
        &mut packed_dldr,
        &mut index_dldr,
        AndroidTextureCompression::None,
    )
    .unwrap();
    let decoded_dldr = unbound_bundle::utex::decode(
        &fs::read(stage_dldr.join("assets/Assets/Lightmap-0_comp_light.exr.utex")).unwrap(),
    )
    .unwrap();
    assert_eq!(decoded_dldr.format, unbound_bundle::utex::UtexFormat::Rgba8);
    assert!(decoded_dldr.srgb);
    // DoubleLDR encodes linear 1.0 -> sRGB 1.0 -> *0.5 -> ~128, 0.25 -> sRGB ~0.535 -> *0.5 -> ~68.
    let px = &decoded_dldr.blocks()[0..4];
    assert!(
        (120..=135).contains(&px[0]) && (60..=76).contains(&px[1]) && px[2] <= 2,
        "expected DoubleLDR encoded texel, got {px:?}"
    );

    // 2) Control: High quality (m_EncodingQuality: 2) selects Native HDR -> UtexFormat::Rgba16F,
    //    usage_mode == 0, srgb == false, and invalidates the previous DoubleLDR cache entry.
    fs::write(
        settings_dir.join("ProjectSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Test\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - serializedVersion: 2\n    m_BuildTarget: Android\n    m_EncodingQuality: 2\n",
    )
    .unwrap();
    let project_hdr = Project::open(&dir).unwrap();
    let lighting_hdr = project_hdr.settings.lighting_encodings("Android");
    assert_eq!(lighting_hdr.lightmap, unbound_compat::HdrEncoding::Native);
    let meta_hdr = parse_packed_texture_meta(&lm_path, lighting_hdr).unwrap();
    assert_eq!(meta_hdr.usage_mode, 0);

    let stage_hdr = dir.join("stage_hdr");
    let dst_hdr = stage_hdr.join("assets/Assets/Lightmap-0_comp_light.exr");
    fs::create_dir_all(dst_hdr.parent().unwrap()).unwrap();
    fs::copy(&lm_path, &dst_hdr).unwrap();
    let mut packed_hdr = vec!["assets/Assets/Lightmap-0_comp_light.exr".to_string()];
    let mut index_hdr = vec![PackedAssetEntry {
        guid: "00000000000000000000000000000021".to_string(),
        unity_path: "Assets/Lightmap-0_comp_light.exr".to_string(),
        pack_path: "assets/Assets/Lightmap-0_comp_light.exr".to_string(),
        kind: "texture".to_string(),
        main_file_id: 0,
        main_name: None,
        shader_name: None,
        texture: Some(meta_hdr),
        audio: None,
    }];
    compress_android_textures(
        &project_hdr,
        &stage_hdr,
        &mut packed_hdr,
        &mut index_hdr,
        AndroidTextureCompression::Etc2,
    )
    .unwrap();
    let decoded_hdr = unbound_bundle::utex::decode(
        &fs::read(stage_hdr.join("assets/Assets/Lightmap-0_comp_light.exr.utex")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        decoded_hdr.format,
        unbound_bundle::utex::UtexFormat::Rgba16F
    );
    assert!(!decoded_hdr.srgb);

    // 3) Control: Normal quality (m_EncodingQuality: 1) selects RGBM -> UtexFormat::Rgba8,
    //    usage_mode == LIGHTMAP_RGBM, srgb == true.
    fs::write(
        settings_dir.join("ProjectSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Test\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - serializedVersion: 2\n    m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
    )
    .unwrap();
    let project_rgbm = Project::open(&dir).unwrap();
    let lighting_rgbm = project_rgbm.settings.lighting_encodings("Android");
    assert_eq!(lighting_rgbm.lightmap, unbound_compat::HdrEncoding::Rgbm);
    let meta_rgbm = parse_packed_texture_meta(&lm_path, lighting_rgbm).unwrap();
    assert_eq!(
        meta_rgbm.usage_mode,
        unbound_assets::texture::usage_mode::LIGHTMAP_RGBM
    );
    assert!(meta_rgbm.srgb);

    let stage_rgbm = dir.join("stage_rgbm");
    let dst_rgbm = stage_rgbm.join("assets/Assets/Lightmap-0_comp_light.exr");
    fs::create_dir_all(dst_rgbm.parent().unwrap()).unwrap();
    fs::copy(&lm_path, &dst_rgbm).unwrap();
    let mut packed_rgbm = vec!["assets/Assets/Lightmap-0_comp_light.exr".to_string()];
    let mut index_rgbm = vec![PackedAssetEntry {
        guid: "00000000000000000000000000000021".to_string(),
        unity_path: "Assets/Lightmap-0_comp_light.exr".to_string(),
        pack_path: "assets/Assets/Lightmap-0_comp_light.exr".to_string(),
        kind: "texture".to_string(),
        main_file_id: 0,
        main_name: None,
        shader_name: None,
        texture: Some(meta_rgbm),
        audio: None,
    }];
    compress_android_textures(
        &project_rgbm,
        &stage_rgbm,
        &mut packed_rgbm,
        &mut index_rgbm,
        AndroidTextureCompression::None,
    )
    .unwrap();
    let decoded_rgbm = unbound_bundle::utex::decode(
        &fs::read(stage_rgbm.join("assets/Assets/Lightmap-0_comp_light.exr.utex")).unwrap(),
    )
    .unwrap();
    assert_eq!(decoded_rgbm.format, unbound_bundle::utex::UtexFormat::Rgba8);
    assert!(decoded_rgbm.srgb);
    // RGBM encodes non-zero multiplier in alpha (< 255 for linear max 1.0).
    let rgbm_px = &decoded_rgbm.blocks()[0..4];
    assert!(
        rgbm_px[0] > 0 && rgbm_px[3] > 0 && rgbm_px[3] < 255,
        "expected RGBM encoded texel, got {rgbm_px:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compress_android_textures_incremental_caches_utex_and_negative_skips_and_invalidates() {
    let root = std::env::temp_dir().join(format!(
        "unbound_android_tex_inc_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectSettings.asset"),
        "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
    )
    .unwrap();
    fs::write(
        root.join("Packages/manifest.json"),
        r#"{"dependencies":{}}"#,
    )
    .unwrap();

    // 32x32 compressible PNG + 10x10 non-4x4 skipped PNG.
    let make_png = |path: &Path, w: u32, h: u32, color: [u8; 4]| {
        let mut img = image::RgbaImage::new(w, h);
        for p in img.pixels_mut() {
            *p = image::Rgba(color);
        }
        img.save(path).unwrap();
    };
    let big_png = root.join("Assets/Big.png");
    let small_png = root.join("Assets/Small.png");
    make_png(&big_png, 32, 32, [200, 100, 50, 255]);
    make_png(&small_png, 10, 10, [50, 100, 200, 255]);
    fs::write(
        root.join("Assets/Big.png.meta"),
        "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nTextureImporter:\n  serializedVersion: 12\n  sRGBTexture: 1\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Small.png.meta"),
        "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\nTextureImporter:\n  serializedVersion: 12\n  sRGBTexture: 1\n",
    )
    .unwrap();

    let project = Project::open_with_options(
        &root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();

    let run_tex = |mode: AndroidTextureCompression, srgb: bool| -> BTreeMap<String, PathBuf> {
        let mut packed_assets = vec![
            "assets/Assets/Big.png".to_string(),
            "assets/Assets/Small.png".to_string(),
        ];
        let mut asset_index = vec![
            PackedAssetEntry {
                guid: "11111111111111111111111111111111".into(),
                unity_path: "Assets/Big.png".into(),
                pack_path: "assets/Assets/Big.png".into(),
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: Some(PackedTextureMeta {
                    srgb,
                    filter_mode: 1,
                    wrap_u: 0,
                    wrap_v: 0,
                    wrap_w: 0,
                    aniso_level: 1,
                    readable: false,
                    alpha_is_transparency: false,
                    is_cubemap: false,
                    mipmaps: false,
                    usage_mode: 0,
                    ignore_mipmap_limit: false,
                    sprites: Vec::new(),
                    secondary_textures: Vec::new(),
                }),
                audio: None,
            },
            PackedAssetEntry {
                guid: "22222222222222222222222222222222".into(),
                unity_path: "Assets/Small.png".into(),
                pack_path: "assets/Assets/Small.png".into(),
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: Some(PackedTextureMeta {
                    srgb: true,
                    filter_mode: 1,
                    wrap_u: 0,
                    wrap_v: 0,
                    wrap_w: 0,
                    aniso_level: 1,
                    readable: false,
                    alpha_is_transparency: false,
                    is_cubemap: false,
                    mipmaps: false,
                    usage_mode: 0,
                    ignore_mipmap_limit: false,
                    sprites: Vec::new(),
                    secondary_textures: Vec::new(),
                }),
                audio: None,
            },
        ];
        let mut sources = BTreeMap::new();
        sources.insert("assets/Assets/Big.png".into(), big_png.clone());
        sources.insert("assets/Assets/Small.png".into(), small_png.clone());
        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            mode,
        )
        .unwrap();
        sources
    };

    let s1 = run_tex(AndroidTextureCompression::Etc2, true);
    let utex_1 = s1["assets/Assets/Big.png.utex"].clone();
    assert!(utex_1.is_file());
    // Small.png stays raw PNG, and its negative .skip marker is cached.
    assert_eq!(s1["assets/Assets/Small.png"], small_png);
    let cache_dir = project.unbound_dir().join("android-tex-cache");
    let skip_files: Vec<PathBuf> = fs::read_dir(&cache_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("skip"))
        .collect();
    assert_eq!(skip_files.len(), 1);
    let utex_mtime_1 = android_incremental::mtime_nanos(&fs::metadata(&utex_1).unwrap());
    let skip_mtime_1 = android_incremental::mtime_nanos(&fs::metadata(&skip_files[0]).unwrap());

    // Repeat run hits both .utex and .skip cache without rewriting either file.
    let s2 = run_tex(AndroidTextureCompression::Etc2, true);
    assert_eq!(s2["assets/Assets/Big.png.utex"], utex_1);
    assert_eq!(
        android_incremental::mtime_nanos(&fs::metadata(&utex_1).unwrap()),
        utex_mtime_1
    );
    assert_eq!(
        android_incremental::mtime_nanos(&fs::metadata(&skip_files[0]).unwrap()),
        skip_mtime_1
    );

    // Changing compression mode or sRGB meta invalidates to a distinct cache file.
    let s3 = run_tex(AndroidTextureCompression::Astc4x4, true);
    assert_ne!(s3["assets/Assets/Big.png.utex"], utex_1);
    let s4 = run_tex(AndroidTextureCompression::Etc2, false);
    assert_ne!(s4["assets/Assets/Big.png.utex"], utex_1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn compress_android_textures_orients_cubemap_faces_top_down_and_preserves_controls() {
    use unbound_bundle::utex::{UtexDimension, UtexFormat};
    let root = std::env::temp_dir().join(format!(
        "unbound_android_cubemap_orient_test_{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectSettings.asset"),
        "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
    )
    .unwrap();
    fs::write(
        root.join("Packages/manifest.json"),
        r#"{"dependencies":{}}"#,
    )
    .unwrap();

    // 2:1 LatLong PNG (64x32 -> 16x16 cubemap faces): upper hemisphere red, lower hemisphere blue.
    let mut latlong = image::RgbaImage::new(64, 32);
    for y in 0..32 {
        let c = if y < 16 {
            image::Rgba([240, 20, 20, 255])
        } else {
            image::Rgba([20, 20, 240, 255])
        };
        for x in 0..64 {
            latlong.put_pixel(x, y, c);
        }
    }
    let cube_comp = root.join("Assets/EnvComp.png");
    let cube_raw = root.join("Assets/EnvRaw.png");
    latlong.save(&cube_comp).unwrap();
    latlong.save(&cube_raw).unwrap();

    // 2:1 LatLong HDR EXR (32x16 -> 8x8 cubemap faces) with explicit ASTC_HDR_4x4 override.
    // `encode_rgba_f32(..., true)` writes top-down rows directly to OpenEXR:
    // upper hemisphere (y=0..8) = [4.0, 0.25, 0.25, 1.0], lower hemisphere = [0.25, 0.25, 4.0, 1.0].
    let mut exr_px = Vec::with_capacity(32 * 16 * 4);
    for y in 0..16 {
        let c = if y < 8 {
            [4.0f32, 0.25, 0.25, 1.0]
        } else {
            [0.25f32, 0.25, 4.0, 1.0]
        };
        for _x in 0..32 {
            exr_px.extend_from_slice(&c);
        }
    }
    let exr_bytes = unbound_assets::image_io::encode_rgba_f32(32, 16, &exr_px, true).unwrap();
    let cube_hdr = root.join("Assets/EnvHdr.exr");
    fs::write(&cube_hdr, &exr_bytes).unwrap();

    // 2D control (16x16 PNG: top half red, bottom half blue).
    let mut ctrl = image::RgbaImage::new(16, 16);
    for y in 0..16 {
        let c = if y < 8 {
            image::Rgba([240, 20, 20, 255])
        } else {
            image::Rgba([20, 20, 240, 255])
        };
        for x in 0..16 {
            ctrl.put_pixel(x, y, c);
        }
    }
    let ctrl_2d = root.join("Assets/Ctrl2D.png");
    ctrl.save(&ctrl_2d).unwrap();

    fs::write(
        root.join("Assets/EnvComp.png.meta"),
        "fileFormatVersion: 2\nguid: 30000000000000000000000000000001\nTextureImporter:\n  serializedVersion: 12\n  textureShape: 2\n  generateCubemap: 6\n  enableMipMap: 1\n  sRGBTexture: 1\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/EnvRaw.png.meta"),
        "fileFormatVersion: 2\nguid: 30000000000000000000000000000002\nTextureImporter:\n  serializedVersion: 12\n  textureShape: 2\n  generateCubemap: 6\n  enableMipMap: 1\n  isReadable: 1\n  sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    textureCompression: 0\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/EnvHdr.exr.meta"),
        "fileFormatVersion: 2\nguid: 30000000000000000000000000000003\nTextureImporter:\n  serializedVersion: 12\n  textureShape: 2\n  generateCubemap: 6\n  enableMipMap: 1\n  sRGBTexture: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    textureFormat: 66\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Ctrl2D.png.meta"),
        "fileFormatVersion: 2\nguid: 30000000000000000000000000000004\nTextureImporter:\n  serializedVersion: 12\n  textureShape: 1\n  enableMipMap: 0\n  sRGBTexture: 1\n",
    )
    .unwrap();

    let project = Project::open_with_options(
        &root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();

    let make_entry =
        |guid: &str, name: &str, srgb: bool, readable: bool, is_cubemap: bool, mipmaps: bool| {
            PackedAssetEntry {
                guid: guid.into(),
                unity_path: format!("Assets/{name}"),
                pack_path: format!("assets/Assets/{name}"),
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: Some(PackedTextureMeta {
                    srgb,
                    filter_mode: 1,
                    wrap_u: 1,
                    wrap_v: 1,
                    wrap_w: 1,
                    aniso_level: 1,
                    readable,
                    alpha_is_transparency: false,
                    is_cubemap,
                    mipmaps,
                    usage_mode: 0,
                    ignore_mipmap_limit: false,
                    sprites: Vec::new(),
                    secondary_textures: Vec::new(),
                }),
                audio: None,
            }
        };

    for (mode, expected_fmt) in [
        (AndroidTextureCompression::Etc2, UtexFormat::Etc2Rgb8),
        (AndroidTextureCompression::Astc4x4, UtexFormat::Astc4x4),
    ] {
        let mut packed_assets = vec![
            "assets/Assets/EnvComp.png".to_string(),
            "assets/Assets/EnvRaw.png".to_string(),
            "assets/Assets/EnvHdr.exr".to_string(),
            "assets/Assets/Ctrl2D.png".to_string(),
        ];
        let mut asset_index = vec![
            make_entry(
                "30000000000000000000000000000001",
                "EnvComp.png",
                true,
                false,
                true,
                true,
            ),
            make_entry(
                "30000000000000000000000000000002",
                "EnvRaw.png",
                true,
                true,
                true,
                true,
            ),
            make_entry(
                "30000000000000000000000000000003",
                "EnvHdr.exr",
                false,
                false,
                true,
                true,
            ),
            make_entry(
                "30000000000000000000000000000004",
                "Ctrl2D.png",
                true,
                false,
                false,
                false,
            ),
        ];
        let mut sources = BTreeMap::new();
        sources.insert("assets/Assets/EnvComp.png".into(), cube_comp.clone());
        sources.insert("assets/Assets/EnvRaw.png".into(), cube_raw.clone());
        sources.insert("assets/Assets/EnvHdr.exr".into(), cube_hdr.clone());
        sources.insert("assets/Assets/Ctrl2D.png".into(), ctrl_2d.clone());

        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            mode,
        )
        .unwrap();

        // 1) Compressed LDR cubemap (ETC2 / ASTC): top-down on every side face across mips.
        let comp_utex = unbound_bundle::utex::decode(
            &fs::read(&sources["assets/Assets/EnvComp.png.utex"]).unwrap(),
        )
        .unwrap();
        assert_eq!(comp_utex.dimension, UtexDimension::Cube);
        assert_eq!(comp_utex.format, expected_fmt);
        for face in [0u32, 1, 4, 5] {
            for mip in [0u16, 1] {
                let sub = comp_utex.subresource(face, mip).unwrap();
                let rgba = unbound_bundle::utex::decode_to_rgba8(
                    comp_utex.format,
                    sub.width,
                    sub.height,
                    &sub.data,
                )
                .unwrap();
                let w = sub.width as usize;
                let h = sub.height as usize;
                let top = &rgba[(w / 2) * 4..(w / 2) * 4 + 4];
                let bot_off = ((h - 1) * w + (w / 2)) * 4;
                let bot = &rgba[bot_off..bot_off + 4];
                assert!(
                    top[0] > 180 && top[2] < 80,
                    "{mode:?} face {face} mip {mip} top row must be red upper hemisphere, got {top:?}"
                );
                assert!(
                    bot[2] > 180 && bot[0] < 80,
                    "{mode:?} face {face} mip {mip} bottom row must be blue lower hemisphere, got {bot:?}"
                );
            }
        }

        // 2) Compressed ASTC_HDR cubemap: top-down on side faces (row 0 high-red, last row high-blue).
        let hdr_utex = unbound_bundle::utex::decode(
            &fs::read(&sources["assets/Assets/EnvHdr.exr.utex"]).unwrap(),
        )
        .unwrap();
        assert_eq!(hdr_utex.dimension, UtexDimension::Cube);
        assert_eq!(hdr_utex.format, UtexFormat::AstcHdr4x4);
        for face in [0u32, 1, 4, 5] {
            let sub = hdr_utex.subresource(face, 0).unwrap();
            let f32_bytes = unbound_bundle::utex::decode_to_rgba32f(
                hdr_utex.format,
                sub.width,
                sub.height,
                &sub.data,
            )
            .unwrap();
            let w = sub.width as usize;
            let h = sub.height as usize;
            let top_off = (w / 2) * 16;
            let bot_off = ((h - 1) * w + (w / 2)) * 16;
            let top_r = f32::from_le_bytes(f32_bytes[top_off..top_off + 4].try_into().unwrap());
            let top_b =
                f32::from_le_bytes(f32_bytes[top_off + 8..top_off + 12].try_into().unwrap());
            let bot_r = f32::from_le_bytes(f32_bytes[bot_off..bot_off + 4].try_into().unwrap());
            let bot_b =
                f32::from_le_bytes(f32_bytes[bot_off + 8..bot_off + 12].try_into().unwrap());
            assert!(
                top_r > 1.5 && top_b < 0.75 && top_r > top_b * 2.0,
                "{mode:?} HDR face {face} top row must be upper-hemisphere red radiance, got r={top_r} b={top_b}"
            );
            assert!(
                bot_b > 1.5 && bot_r < 0.75 && bot_b > bot_r * 2.0,
                "{mode:?} HDR face {face} bottom row must be lower-hemisphere blue radiance, got r={bot_r} b={bot_b}"
            );
        }

        // 3) Uncompressed readable cubemap: `.utex` stays bottom-up for CPU GetPixels
        //    (row 0 = blue, last row = red); mobile runtime flips it on GPU upload.
        let raw_utex = unbound_bundle::utex::decode(
            &fs::read(&sources["assets/Assets/EnvRaw.png.utex"]).unwrap(),
        )
        .unwrap();
        assert_eq!(raw_utex.dimension, UtexDimension::Cube);
        assert_eq!(raw_utex.format, UtexFormat::Rgba8);
        let raw_f0 = raw_utex.subresource(0, 0).unwrap();
        let rw = raw_f0.width as usize;
        let rh = raw_f0.height as usize;
        let r0 = &raw_f0.data[(rw / 2) * 4..(rw / 2) * 4 + 4];
        let rl_off = ((rh - 1) * rw + (rw / 2)) * 4;
        let rl = &raw_f0.data[rl_off..rl_off + 4];
        assert!(
            r0[2] > 180 && r0[0] < 80,
            "{mode:?} uncompressed cubemap `.utex` row 0 must stay bottom-up blue, got {r0:?}"
        );
        assert!(
            rl[0] > 180 && rl[2] < 80,
            "{mode:?} uncompressed cubemap `.utex` last row must stay bottom-up red, got {rl:?}"
        );

        // 4) Control: 2D compressed texture stays bottom-up (row 0 = blue, last row = red).
        let c2d_utex = unbound_bundle::utex::decode(
            &fs::read(&sources["assets/Assets/Ctrl2D.png.utex"]).unwrap(),
        )
        .unwrap();
        assert_eq!(c2d_utex.dimension, UtexDimension::Tex2D);
        assert_eq!(c2d_utex.format, expected_fmt);
        let sub2d = c2d_utex.subresource(0, 0).unwrap();
        let rgba2d = unbound_bundle::utex::decode_to_rgba8(
            c2d_utex.format,
            sub2d.width,
            sub2d.height,
            &sub2d.data,
        )
        .unwrap();
        let w2 = sub2d.width as usize;
        let h2 = sub2d.height as usize;
        let t0 = &rgba2d[(w2 / 2) * 4..(w2 / 2) * 4 + 4];
        let tl_off = ((h2 - 1) * w2 + (w2 / 2)) * 4;
        let tl = &rgba2d[tl_off..tl_off + 4];
        assert!(
            t0[2] > 180 && t0[0] < 80,
            "{mode:?} 2D control row 0 must remain bottom-up blue, got {t0:?}"
        );
        assert!(
            tl[0] > 180 && tl[2] < 80,
            "{mode:?} 2D control last row must remain bottom-up red, got {tl:?}"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn compress_android_textures_downscales_sprites_to_utex_and_non_4x4_png() {
    let root = std::env::temp_dir().join(format!(
        "unbound_android_sprite_downscale_test_{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectSettings.asset"),
        "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
    )
    .unwrap();
    fs::write(
        root.join("Packages/manifest.json"),
        r#"{"dependencies":{}}"#,
    )
    .unwrap();

    let make_two_tone_png = |path: &Path, w: u32, h: u32, top: [u8; 4], bottom: [u8; 4]| {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            let c = if y < h / 2 { top } else { bottom };
            for x in 0..w {
                img.put_pixel(x, y, image::Rgba(c));
            }
        }
        img.save(path).unwrap();
    };
    let make_two_tone_jpg = |path: &Path, w: u32, h: u32, top: [u8; 3], bottom: [u8; 3]| {
        let mut img = image::RgbImage::new(w, h);
        for y in 0..h {
            let c = if y < h / 2 { top } else { bottom };
            for x in 0..w {
                img.put_pixel(x, y, image::Rgb(c));
            }
        }
        img.save(path).unwrap();
    };
    // 1. 128x128 Sprite with DefaultTexturePlatform maxTextureSize=64 (Android overridden=0)
    //    -> downscales to 64x64 (4x4 aligned) -> ETC2 .utex!
    let pot_sprite = root.join("Assets/Icon.png");
    make_two_tone_png(
        &pot_sprite,
        128,
        128,
        [220, 40, 80, 200],
        [40, 80, 220, 200],
    );
    fs::write(
        root.join("Assets/Icon.png.meta"),
        "fileFormatVersion: 2\nguid: 33333333333333333333333333333333\nTextureImporter:\n  textureType: 8\n  alphaIsTransparency: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 64\n    textureCompression: 1\n    overridden: 0\n  - buildTarget: Android\n    maxTextureSize: 2048\n    textureCompression: 1\n    overridden: 0\n",
    )
    .unwrap();

    // 2. 100x256 non-4x4-ratio alpha Sprite with Android maxTextureSize=64 & textureCompression=1
    //    -> fit_max_size(100, 256, 64) = 25x64 (25 % 4 != 0) -> NPOT ETC2 RGBA8 `.utex`
    //    preserving exact 25x64 logical dimensions and bottom-up row orientation!
    let non4_sprite = root.join("Assets/TallBanner.png");
    make_two_tone_png(
        &non4_sprite,
        100,
        256,
        [240, 20, 30, 180],
        [20, 40, 240, 180],
    );
    fs::write(
        root.join("Assets/TallBanner.png.meta"),
        "fileFormatVersion: 2\nguid: 44444444444444444444444444444444\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  alphaIsTransparency: 1\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: Android\n    maxTextureSize: 64\n    textureCompression: 1\n    overridden: 1\n",
    )
    .unwrap();

    // 2b. 100x256 uncompressed non-4x4 alpha Sprite with Android maxTextureSize=64
    //     -> downscaled to 25x64 cached RGBA8 `.resized.png` preserving top=red, bottom=blue!
    let uncomp_non4_alpha = root.join("Assets/CrispAlphaBanner.png");
    make_two_tone_png(
        &uncomp_non4_alpha,
        100,
        256,
        [240, 20, 30, 180],
        [20, 40, 240, 180],
    );
    fs::write(
        root.join("Assets/CrispAlphaBanner.png.meta"),
        "fileFormatVersion: 2\nguid: 44444444444444444444444444444445\nTextureImporter:\n  textureType: 8\n  alphaIsTransparency: 1\n  platformSettings:\n  - buildTarget: Android\n    maxTextureSize: 64\n    textureCompression: 0\n    overridden: 1\n",
    )
    .unwrap();

    // 3. 128x128 uncompressed opaque Sprite with Android maxTextureSize=32
    //    -> downscaled to 32x32 cached RGB8 .resized.png preserving top=green, bottom=yellow!
    let uncomp_sprite = root.join("Assets/CrispUi.png");
    make_two_tone_png(
        &uncomp_sprite,
        128,
        128,
        [20, 230, 30, 255],
        [240, 230, 20, 255],
    );
    fs::write(
        root.join("Assets/CrispUi.png.meta"),
        "fileFormatVersion: 2\nguid: 55555555555555555555555555555555\nTextureImporter:\n  textureType: 8\n  platformSettings:\n  - buildTarget: Android\n    maxTextureSize: 32\n    textureCompression: 0\n    overridden: 1\n",
    )
    .unwrap();

    // 4. 100x256 opaque JPEG with Android maxTextureSize=64
    //    -> downscaled to 25x64 cached .resized.jpg preserving top=red, bottom=cyan!
    let non4_jpg = root.join("Assets/SkyCard.jpg");
    make_two_tone_jpg(&non4_jpg, 100, 256, [240, 20, 20], [20, 230, 230]);
    fs::write(
        root.join("Assets/SkyCard.jpg.meta"),
        "fileFormatVersion: 2\nguid: 66666666666666666666666666666666\nTextureImporter:\n  textureType: 8\n  platformSettings:\n  - buildTarget: Android\n    maxTextureSize: 64\n    textureCompression: 1\n    overridden: 1\n",
    )
    .unwrap();

    let project = Project::open_with_options(
        &root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();

    let make_entry = |guid: &str, upath: &str, ppath: &str| PackedAssetEntry {
        guid: guid.into(),
        unity_path: upath.into(),
        pack_path: ppath.into(),
        kind: "texture".into(),
        main_file_id: 0,
        main_name: None,
        shader_name: None,
        texture: Some(PackedTextureMeta {
            srgb: true,
            filter_mode: 1,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            aniso_level: 1,
            readable: false,
            alpha_is_transparency: true,
            is_cubemap: false,
            mipmaps: false,
            usage_mode: 0,
            ignore_mipmap_limit: false,
            sprites: Vec::new(),
            secondary_textures: Vec::new(),
        }),
        audio: None,
    };

    let mut packed_assets = vec![
        "assets/Assets/Icon.png".to_string(),
        "assets/Assets/TallBanner.png".to_string(),
        "assets/Assets/CrispUi.png".to_string(),
        "assets/Assets/SkyCard.jpg".to_string(),
        "assets/Assets/CrispAlphaBanner.png".to_string(),
    ];
    let mut asset_index = vec![
        make_entry(
            "33333333333333333333333333333333",
            "Assets/Icon.png",
            "assets/Assets/Icon.png",
        ),
        make_entry(
            "44444444444444444444444444444444",
            "Assets/TallBanner.png",
            "assets/Assets/TallBanner.png",
        ),
        make_entry(
            "55555555555555555555555555555555",
            "Assets/CrispUi.png",
            "assets/Assets/CrispUi.png",
        ),
        make_entry(
            "66666666666666666666666666666666",
            "Assets/SkyCard.jpg",
            "assets/Assets/SkyCard.jpg",
        ),
        make_entry(
            "44444444444444444444444444444445",
            "Assets/CrispAlphaBanner.png",
            "assets/Assets/CrispAlphaBanner.png",
        ),
    ];
    let mut sources = BTreeMap::new();
    sources.insert("assets/Assets/Icon.png".into(), pot_sprite.clone());
    sources.insert("assets/Assets/TallBanner.png".into(), non4_sprite.clone());
    sources.insert("assets/Assets/CrispUi.png".into(), uncomp_sprite.clone());
    sources.insert("assets/Assets/SkyCard.jpg".into(), non4_jpg.clone());
    sources.insert(
        "assets/Assets/CrispAlphaBanner.png".into(),
        uncomp_non4_alpha.clone(),
    );

    compress_android_textures_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut sources,
        AndroidTextureCompression::Etc2,
    )
    .unwrap();

    // 1. Icon.png -> 64x64 ETC2 .utex
    assert_eq!(asset_index[0].pack_path, "assets/Assets/Icon.png.utex");
    let utex_bytes = fs::read(&sources["assets/Assets/Icon.png.utex"]).unwrap();
    let parsed = unbound_bundle::utex::decode(&utex_bytes).unwrap();
    assert_eq!((parsed.width, parsed.height), (64, 64));

    // 2. TallBanner.png (compressed NPOT alpha sprite) -> 25x64 NPOT ETC2 RGBA8 .utex
    //    preserving exact logical dimensions and bottom-up Unity orientation (row 59=red, row 4=blue).
    assert_eq!(
        asset_index[1].pack_path,
        "assets/Assets/TallBanner.png.utex"
    );
    let banner_utex_bytes = fs::read(&sources["assets/Assets/TallBanner.png.utex"]).unwrap();
    let banner_parsed = unbound_bundle::utex::decode(&banner_utex_bytes).unwrap();
    assert_eq!((banner_parsed.width, banner_parsed.height), (25, 64));
    assert_eq!(
        banner_parsed.format,
        unbound_bundle::utex::UtexFormat::Etc2Rgba8
    );
    let banner_rgba = unbound_bundle::utex::decode_to_rgba8(
        banner_parsed.format,
        banner_parsed.width,
        banner_parsed.height,
        banner_parsed.blocks(),
    )
    .unwrap();
    let banner_top = &banner_rgba[(59 * 25 + 12) * 4..][..4];
    let banner_bot = &banner_rgba[(4 * 25 + 12) * 4..][..4];
    assert!(
        banner_top[0] > 200 && banner_top[2] < 60 && banner_top[3] > 150,
        "TallBanner.utex top pixel (bottom-up row 59) should be red: {banner_top:?}"
    );
    assert!(
        banner_bot[2] > 200 && banner_bot[0] < 60 && banner_bot[3] > 150,
        "TallBanner.utex bottom pixel (bottom-up row 4) should be blue: {banner_bot:?}"
    );

    // 2b. CrispAlphaBanner.png (uncompressed NPOT alpha) -> 25x64 cached PNG with preserved top-down orientation
    assert_eq!(
        asset_index[4].pack_path,
        "assets/Assets/CrispAlphaBanner.png"
    );
    let alpha_banner_file = &sources["assets/Assets/CrispAlphaBanner.png"];
    assert_ne!(alpha_banner_file, &uncomp_non4_alpha);
    let alpha_banner_img = image::open(alpha_banner_file).unwrap().to_rgba8();
    assert_eq!(
        (alpha_banner_img.width(), alpha_banner_img.height()),
        (25, 64)
    );
    let alpha_top = alpha_banner_img.get_pixel(12, 4).0;
    let alpha_bot = alpha_banner_img.get_pixel(12, 59).0;
    assert!(
        alpha_top[0] > 200 && alpha_top[2] < 60 && alpha_top[3] > 150,
        "CrispAlphaBanner top pixel should be red (not inverted): {alpha_top:?}"
    );
    assert!(
        alpha_bot[2] > 200 && alpha_bot[0] < 60 && alpha_bot[3] > 150,
        "CrispAlphaBanner bottom pixel should be blue (not inverted): {alpha_bot:?}"
    );

    // 3. CrispUi.png (opaque uncompressed) -> 32x32 cached RGB8 PNG preserving orientation
    assert_eq!(asset_index[2].pack_path, "assets/Assets/CrispUi.png");
    let crisp_file = &sources["assets/Assets/CrispUi.png"];
    assert_ne!(crisp_file, &uncomp_sprite);
    let crisp_img = image::open(crisp_file).unwrap().to_rgb8();
    assert_eq!((crisp_img.width(), crisp_img.height()), (32, 32));
    let crisp_top = crisp_img.get_pixel(16, 4).0;
    let crisp_bot = crisp_img.get_pixel(16, 27).0;
    assert!(
        crisp_top[1] > 200 && crisp_top[0] < 60,
        "CrispUi top pixel should be green (not inverted): {crisp_top:?}"
    );
    assert!(
        crisp_bot[0] > 200 && crisp_bot[1] > 200 && crisp_bot[2] < 60,
        "CrispUi bottom pixel should be yellow (not inverted): {crisp_bot:?}"
    );

    // 4. SkyCard.jpg (opaque JPEG) -> 25x64 cached JPEG preserving top-down orientation
    assert_eq!(asset_index[3].pack_path, "assets/Assets/SkyCard.jpg");
    let jpg_file = &sources["assets/Assets/SkyCard.jpg"];
    assert_ne!(jpg_file, &non4_jpg);
    let jpg_img = image::open(jpg_file).unwrap().to_rgb8();
    assert_eq!((jpg_img.width(), jpg_img.height()), (25, 64));
    let jpg_top = jpg_img.get_pixel(12, 4).0;
    let jpg_bot = jpg_img.get_pixel(12, 59).0;
    assert!(
        jpg_top[0] > 200 && jpg_top[1] < 60 && jpg_top[2] < 60,
        "SkyCard JPEG top pixel should be red (not inverted): {jpg_top:?}"
    );
    assert!(
        jpg_bot[1] > 190 && jpg_bot[2] > 190 && jpg_bot[0] < 60,
        "SkyCard JPEG bottom pixel should be cyan (not inverted): {jpg_bot:?}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn android_tex_cache_key_includes_identity_version_gamma_and_length_framing() {
    let base = android_tex_cache_key(
        17,
        3,
        unbound_assets::TextureImporter::VERSION,
        "id-a",
        "etc2",
        "png",
        &[1, 0, 0, 0, 1, 1, 0, 0],
        1024,
        "src-hash",
        b"meta",
    );
    let diff_gamma = android_tex_cache_key(
        17,
        3,
        unbound_assets::TextureImporter::VERSION,
        "id-a",
        "etc2",
        "png",
        &[1, 0, 0, 0, 0, 1, 0, 0],
        1024,
        "src-hash",
        b"meta",
    );
    let diff_importer = android_tex_cache_key(
        17,
        3,
        unbound_assets::TextureImporter::VERSION + 1,
        "id-a",
        "etc2",
        "png",
        &[1, 0, 0, 0, 1, 1, 0, 0],
        1024,
        "src-hash",
        b"meta",
    );
    let diff_identity = android_tex_cache_key(
        17,
        3,
        unbound_assets::TextureImporter::VERSION,
        "id-b",
        "etc2",
        "png",
        &[1, 0, 0, 0, 1, 1, 0, 0],
        1024,
        "src-hash",
        b"meta",
    );
    // Length-framing prevents concatenation boundary ambiguity ("ab"+"c" vs "a"+"bc").
    let split_a = android_tex_cache_key(17, 3, 1, "id", "ab", "c", &[0], 0, "h", b"");
    let split_b = android_tex_cache_key(17, 3, 1, "id", "a", "bc", &[0], 0, "h", b"");

    assert_ne!(base, diff_gamma, "gamma color space must affect cache key");
    assert_ne!(
        base, diff_importer,
        "TextureImporter::VERSION must affect cache key"
    );
    assert_ne!(base, diff_identity, "source identity must affect cache key");
    assert_ne!(
        split_a, split_b,
        "length-framed cache keys must not collide across field boundaries"
    );
}

#[test]
fn compress_android_textures_bakes_normal_maps_npot_and_oversized_uncompressed_to_utex() {
    let root = std::env::temp_dir().join(format!(
        "unbound_android_normal_utex_test_{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets/StreamingAssets")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectSettings.asset"),
        "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
    )
    .unwrap();
    fs::write(
        root.join("Packages/manifest.json"),
        r#"{"dependencies":{}}"#,
    )
    .unwrap();

    let write_png = |path: &Path, w: u32, h: u32, mut f: Box<dyn FnMut(u32, u32) -> [u8; 4]>| {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put_pixel(x, y, image::Rgba(f(x, y)));
            }
        }
        img.save(path).unwrap();
    };

    // 1) NPOT 70x70 NormalMap PNG with non-255 alpha (alpha=128):
    //    must scale to 64x64 (default nPOTScale: ToNearest), bake to 4 bpp Etc2Rgb8 (opaque),
    //    linear (srgb == false), with UTZ1 LZ4 envelope.
    let npot_norm = root.join("Assets/Brick_Normal.png");
    write_png(&npot_norm, 70, 70, Box::new(|_, _| [128, 128, 255, 128]));
    fs::write(
        root.join("Assets/Brick_Normal.png.meta"),
        "fileFormatVersion: 2\nguid: 10101010101010101010101010101001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    // 2) Height-to-normal (`convertToNormalMap: 1`, `flipGreenChannel: 1`) 64x64 PNG:
    //    must route through import_texture (normal_maps_xyz = true) and emit Etc2Rgb8 linear.
    let height_norm = root.join("Assets/Bump_Normal.png");
    write_png(
        &height_norm,
        64,
        64,
        Box::new(|x, y| {
            let v = (((x * 4) + (y * 2)) % 256) as u8;
            [v, v, v, 255]
        }),
    );
    fs::write(
        root.join("Assets/Bump_Normal.png.meta"),
        "fileFormatVersion: 2\nguid: 10101010101010101010101010101002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  bumpmap:\n    convertToNormalMap: 1\n    heightScale: 0.25\n    normalMapFilter: 0\n    flipGreenChannel: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    // 3) Uncompressed (`textureCompression: 0`) 64x64 NormalMap PNG:
    //    must NOT escape as raw .png; must bake to lossless UTZ1 Rgba8 .utex (linear).
    let uncomp_norm = root.join("Assets/Baked_Normal.png");
    write_png(&uncomp_norm, 64, 64, Box::new(|_, _| [140, 120, 250, 100]));
    fs::write(
        root.join("Assets/Baked_Normal.png.meta"),
        "fileFormatVersion: 2\nguid: 10101010101010101010101010101003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: 0\n",
    )
    .unwrap();

    // 4a) Large uncompressed 512x512 `isReadable: 1` + `textureCompression: 0` TGA (>= 1 MiB source):
    //     must stay lossless Rgba8 (for CPU GetPixels32) inside .utex, shrinking raw TGA.
    let readable_tga = root.join("Assets/ReadableBig.tga");
    {
        let mut tga = Vec::with_capacity(18 + 512 * 512 * 4);
        tga.extend_from_slice(&[0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 2, 32, 8]);
        for _ in 0..(512 * 512) {
            tga.extend_from_slice(&[99, 66, 33, 200]); // BGRA -> RGBA [33, 66, 99, 200]
        }
        fs::write(&readable_tga, &tga).unwrap();
        assert!(fs::metadata(&readable_tga).unwrap().len() >= 1024 * 1024);
    }
    fs::write(
        root.join("Assets/ReadableBig.tga.meta"),
        "fileFormatVersion: 2\nguid: 10101010101010101010101010101004\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 0\n",
    )
    .unwrap();

    // 4b) Control: realistic detailed 512x512 `isReadable: 1` + `textureCompression: 0` PNG
    //     (< 1 MiB source) where PNG filtering + deflate is smaller than uncompressed Rgba8
    //     .utex must remain compact PNG instead of bloating APK size.
    let readable_noisy_png = root.join("Assets/ReadableNoisy.png");
    write_png(
        &readable_noisy_png,
        512,
        512,
        Box::new(|x, y| {
            let h =
                (x.wrapping_mul(2654435761) ^ y.wrapping_mul(2246822519)).wrapping_mul(0x9e3779b1);
            [
                (((x / 2) + (h & 0x0f)) & 0xff) as u8,
                (((y / 2) + ((h >> 8) & 0x0f)) & 0xff) as u8,
                ((((x + y) / 4) + ((h >> 16) & 0x0f)) & 0xff) as u8,
                255,
            ]
        }),
    );
    assert!(
        fs::metadata(&readable_noisy_png).unwrap().len() < 1024 * 1024,
        "noisy 512x512 control PNG must be below the 1 MiB budget"
    );
    fs::write(
        root.join("Assets/ReadableNoisy.png.meta"),
        "fileFormatVersion: 2\nguid: 10101010101010101010101010101007\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 0\n",
    )
    .unwrap();

    // 5) 64x64 texture with `alphaUsage: 0` (`AlphaSource::None`) and stray alpha=50:
    //    must be treated as opaque -> 4 bpp Etc2Rgb8 (2x smaller VRAM than Etc2Rgba8).
    let alpha_none = root.join("Assets/OpaqueAlbedo.png");
    write_png(&alpha_none, 64, 64, Box::new(|_, _| [200, 150, 100, 50]));
    fs::write(
        root.join("Assets/OpaqueAlbedo.png.meta"),
        "fileFormatVersion: 2\nguid: 10101010101010101010101010101005\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  alphaUsage: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    // 6) Control: 512x512 PNG inside StreamingAssets/ must stay untouched raw PNG.
    let sa_png = root.join("Assets/StreamingAssets/RawNormal.png");
    write_png(&sa_png, 512, 512, Box::new(|_, _| [128, 128, 255, 255]));

    // 7) RGBM Lightmap (`textureType: 6`, `alphaUsage: 0`) under Android Normal quality:
    //    must preserve the RGBM multiplier alpha channel in Etc2Rgba8 (never strip to Etc2Rgb8!).
    let lightmap_png = root.join("Assets/Scene_Lightmap.png");
    write_png(&lightmap_png, 64, 64, Box::new(|_, _| [128, 128, 128, 255]));
    fs::write(
        root.join("Assets/Scene_Lightmap.png.meta"),
        "fileFormatVersion: 2\nguid: 10101010101010101010101010101008\nTextureImporter:\n  serializedVersion: 12\n  textureType: 6\n  alphaUsage: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    // 8) Shadowmask (`textureType: 11`, `alphaUsage: 0`) with 4th occlusion channel = 100:
    //    must preserve alpha channel in Etc2Rgba8 (never strip to Etc2Rgb8!).
    let shadowmask_png = root.join("Assets/Scene_Shadowmask.png");
    write_png(
        &shadowmask_png,
        64,
        64,
        Box::new(|_, _| [200, 150, 100, 100]),
    );
    fs::write(
        root.join("Assets/Scene_Shadowmask.png.meta"),
        "fileFormatVersion: 2\nguid: 10101010101010101010101010101009\nTextureImporter:\n  serializedVersion: 12\n  textureType: 11\n  alphaUsage: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    // 9) DirectionalLightmap (`textureType: 12`, `alphaUsage: 0`) with directionality = 110:
    //    must preserve directionality alpha channel in Etc2Rgba8 (never strip to Etc2Rgb8!).
    let dir_lightmap_png = root.join("Assets/Scene_DirLightmap.png");
    write_png(
        &dir_lightmap_png,
        64,
        64,
        Box::new(|_, _| [128, 128, 255, 110]),
    );
    fs::write(
        root.join("Assets/Scene_DirLightmap.png.meta"),
        "fileFormatVersion: 2\nguid: 1010101010101010101010101010100a\nTextureImporter:\n  serializedVersion: 12\n  textureType: 12\n  alphaUsage: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    let project = Project::open_with_options(
        &root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    let lighting = project.settings.lighting_encodings("Android");

    let items = [
        (
            "10101010101010101010101010101001",
            "Assets/Brick_Normal.png",
            &npot_norm,
        ),
        (
            "10101010101010101010101010101002",
            "Assets/Bump_Normal.png",
            &height_norm,
        ),
        (
            "10101010101010101010101010101003",
            "Assets/Baked_Normal.png",
            &uncomp_norm,
        ),
        (
            "10101010101010101010101010101004",
            "Assets/ReadableBig.tga",
            &readable_tga,
        ),
        (
            "10101010101010101010101010101005",
            "Assets/OpaqueAlbedo.png",
            &alpha_none,
        ),
        (
            "10101010101010101010101010101006",
            "Assets/StreamingAssets/RawNormal.png",
            &sa_png,
        ),
        (
            "10101010101010101010101010101007",
            "Assets/ReadableNoisy.png",
            &readable_noisy_png,
        ),
        (
            "10101010101010101010101010101008",
            "Assets/Scene_Lightmap.png",
            &lightmap_png,
        ),
        (
            "10101010101010101010101010101009",
            "Assets/Scene_Shadowmask.png",
            &shadowmask_png,
        ),
        (
            "1010101010101010101010101010100a",
            "Assets/Scene_DirLightmap.png",
            &dir_lightmap_png,
        ),
    ];

    let mut packed_assets = Vec::new();
    let mut asset_index = Vec::new();
    let mut sources = BTreeMap::new();
    for (guid, upath, src) in items {
        let ppath = format!("assets/{upath}");
        packed_assets.push(ppath.clone());
        sources.insert(ppath.clone(), src.clone());
        asset_index.push(PackedAssetEntry {
            guid: guid.into(),
            unity_path: upath.into(),
            pack_path: ppath,
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: parse_packed_texture_meta(src, lighting),
            audio: None,
        });
    }

    compress_android_textures_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut sources,
        AndroidTextureCompression::Etc2,
    )
    .unwrap();

    // 1) NPOT normal map -> 64x64 linear Etc2Rgb8 raw .utex (compressed once by APK DEFLATE).
    assert_eq!(
        asset_index[0].pack_path,
        "assets/Assets/Brick_Normal.png.utex"
    );
    let b0 = fs::read(&sources["assets/Assets/Brick_Normal.png.utex"]).unwrap();
    assert_eq!(&b0[..4], unbound_bundle::utex::UTEX_MAGIC);
    let d0 = unbound_bundle::utex::decode(&b0).unwrap();
    assert_eq!((d0.width, d0.height), (64, 64));
    assert_eq!(d0.format, unbound_bundle::utex::UtexFormat::Etc2Rgb8);
    assert!(!d0.srgb);

    // 2) Height-to-normal + flipGreenChannel -> 64x64 linear Etc2Rgb8 .utex with Z-up blue channel.
    assert_eq!(
        asset_index[1].pack_path,
        "assets/Assets/Bump_Normal.png.utex"
    );
    let b1 = fs::read(&sources["assets/Assets/Bump_Normal.png.utex"]).unwrap();
    let d1 = unbound_bundle::utex::decode(&b1).unwrap();
    assert_eq!((d1.width, d1.height), (64, 64));
    assert_eq!(d1.format, unbound_bundle::utex::UtexFormat::Etc2Rgb8);
    assert!(!d1.srgb);
    let rgba1 =
        unbound_bundle::utex::decode_to_rgba8(d1.format, d1.width, d1.height, d1.blocks()).unwrap();
    // Tangent-space normals always have dominant positive Z (blue > 180) unlike grayscale ramp.
    let sample_px = &rgba1[(16 * 64 + 16) * 4..][..4];
    assert!(
        sample_px[2] > 180,
        "expected converted tangent-space normal with high Z/blue channel, got {sample_px:?}"
    );

    // 3) Uncompressed normal map -> lossless raw Rgba8 .utex (never raw .png!).
    assert_eq!(
        asset_index[2].pack_path,
        "assets/Assets/Baked_Normal.png.utex"
    );
    let b2 = fs::read(&sources["assets/Assets/Baked_Normal.png.utex"]).unwrap();
    assert_eq!(&b2[..4], unbound_bundle::utex::UTEX_MAGIC);
    assert!(deflate_size_for_apk(&b2) < 64 * 64 * 4);
    let d2 = unbound_bundle::utex::decode(&b2).unwrap();
    assert_eq!((d2.width, d2.height), (64, 64));
    assert_eq!(d2.format, unbound_bundle::utex::UtexFormat::Rgba8);
    assert!(!d2.srgb);
    assert_eq!(&d2.blocks()[0..4], &[140, 120, 250, 255]);

    // 4a) Large uncompressed isReadable TGA (>= 1 MiB) -> lossless raw Rgba8 .utex with exact pixels.
    assert_eq!(
        asset_index[3].pack_path,
        "assets/Assets/ReadableBig.tga.utex"
    );
    let b3 = fs::read(&sources["assets/Assets/ReadableBig.tga.utex"]).unwrap();
    assert_eq!(&b3[..4], unbound_bundle::utex::UTEX_MAGIC);
    assert!(
        deflate_size_for_apk(&b3) < 512 * 512 * 4 / 10,
        "APK DEFLATE should shrink uniform 512x512 RGBA8 dramatically"
    );
    let d3 = unbound_bundle::utex::decode(&b3).unwrap();
    assert_eq!((d3.width, d3.height), (512, 512));
    assert_eq!(d3.format, unbound_bundle::utex::UtexFormat::Rgba8);
    assert_eq!(&d3.blocks()[0..4], &[33, 66, 99, 200]);

    // 5) AlphaSource::None with stray alpha -> 4 bpp Etc2Rgb8.
    assert_eq!(
        asset_index[4].pack_path,
        "assets/Assets/OpaqueAlbedo.png.utex"
    );
    let b4 = fs::read(&sources["assets/Assets/OpaqueAlbedo.png.utex"]).unwrap();
    let d4 = unbound_bundle::utex::decode(&b4).unwrap();
    assert_eq!(d4.format, unbound_bundle::utex::UtexFormat::Etc2Rgb8);

    // 6) Control: StreamingAssets/ stays untouched raw .png.
    assert_eq!(
        asset_index[5].pack_path,
        "assets/Assets/StreamingAssets/RawNormal.png"
    );
    assert_eq!(
        sources["assets/Assets/StreamingAssets/RawNormal.png"],
        sa_png
    );

    // 4b) Control: noisy 512x512 isReadable PNG stays compact lossless PNG (< 512 KiB budget,
    //     never bloats into UTZ1) and decodes bit-identically pixel-for-pixel.
    assert_eq!(asset_index[6].pack_path, "assets/Assets/ReadableNoisy.png");
    let staged_noisy_bytes = fs::read(&sources["assets/Assets/ReadableNoisy.png"]).unwrap();
    let orig_noisy_bytes = fs::read(&readable_noisy_png).unwrap();
    assert!(
        staged_noisy_bytes.len() < 512 * 1024,
        "staged ReadableNoisy.png must stay strictly under the 512 KiB budget (got {} B)",
        staged_noisy_bytes.len()
    );
    assert!(staged_noisy_bytes.len() <= orig_noisy_bytes.len());
    assert_eq!(
        image::load_from_memory(&staged_noisy_bytes)
            .unwrap()
            .to_rgba8()
            .as_raw(),
        image::load_from_memory(&orig_noisy_bytes)
            .unwrap()
            .to_rgba8()
            .as_raw(),
        "losslessly optimized ReadableNoisy.png must decode bit-identical RGBA8"
    );

    // 7) RGBM Lightmap with alphaUsage: 0 -> Etc2Rgba8 preserving RGBM multiplier alpha (< 255).
    assert_eq!(
        asset_index[7].pack_path,
        "assets/Assets/Scene_Lightmap.png.utex"
    );
    let b7 = fs::read(&sources["assets/Assets/Scene_Lightmap.png.utex"]).unwrap();
    let d7 = unbound_bundle::utex::decode(&b7).unwrap();
    assert_eq!(d7.format, unbound_bundle::utex::UtexFormat::Etc2Rgba8);
    let rgba7 =
        unbound_bundle::utex::decode_to_rgba8(d7.format, d7.width, d7.height, d7.blocks()).unwrap();
    assert!(
        rgba7[3] < 200,
        "RGBM lightmap multiplier alpha must not be clobbered to 255, got {}",
        rgba7[3]
    );

    // 8) Shadowmask with alphaUsage: 0 -> Etc2Rgba8 preserving 4th occlusion channel (~100).
    assert_eq!(
        asset_index[8].pack_path,
        "assets/Assets/Scene_Shadowmask.png.utex"
    );
    let b8 = fs::read(&sources["assets/Assets/Scene_Shadowmask.png.utex"]).unwrap();
    let d8 = unbound_bundle::utex::decode(&b8).unwrap();
    assert_eq!(d8.format, unbound_bundle::utex::UtexFormat::Etc2Rgba8);
    let rgba8 =
        unbound_bundle::utex::decode_to_rgba8(d8.format, d8.width, d8.height, d8.blocks()).unwrap();
    assert!(
        (rgba8[3] as i32 - 100).abs() <= 8,
        "Shadowmask 4th channel alpha must be preserved (~100), got {}",
        rgba8[3]
    );

    // 9) DirectionalLightmap with alphaUsage: 0 -> Etc2Rgba8 preserving directionality alpha (~110).
    assert_eq!(
        asset_index[9].pack_path,
        "assets/Assets/Scene_DirLightmap.png.utex"
    );
    let b9 = fs::read(&sources["assets/Assets/Scene_DirLightmap.png.utex"]).unwrap();
    let d9 = unbound_bundle::utex::decode(&b9).unwrap();
    assert_eq!(d9.format, unbound_bundle::utex::UtexFormat::Etc2Rgba8);
    let rgba9 =
        unbound_bundle::utex::decode_to_rgba8(d9.format, d9.width, d9.height, d9.blocks()).unwrap();
    assert!(
        (rgba9[3] as i32 - 110).abs() <= 8,
        "DirectionalLightmap directionality alpha must be preserved (~110), got {}",
        rgba9[3]
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn compress_android_textures_astc_modes_and_block_alignment_guard() {
    use unbound_assets::texture::TextureType;
    use unbound_bundle::utex::UtexFormat;

    assert_eq!(
        AndroidTextureCompression::parse("auto").unwrap(),
        AndroidTextureCompression::Auto
    );
    assert_eq!(
        AndroidTextureCompression::parse("etc2").unwrap(),
        AndroidTextureCompression::Etc2
    );
    assert_eq!(
        AndroidTextureCompression::parse("astc").unwrap(),
        AndroidTextureCompression::AstcAuto
    );
    assert_eq!(
        AndroidTextureCompression::parse("astc4x4").unwrap(),
        AndroidTextureCompression::Astc4x4
    );
    assert_eq!(
        AndroidTextureCompression::parse("astc5x5").unwrap(),
        AndroidTextureCompression::Astc5x5
    );
    assert_eq!(
        AndroidTextureCompression::parse("astc6x6").unwrap(),
        AndroidTextureCompression::Astc6x6
    );
    assert_eq!(
        AndroidTextureCompression::parse("astc8x8").unwrap(),
        AndroidTextureCompression::Astc8x8
    );
    assert_eq!(
        AndroidTextureCompression::parse("astc10x10").unwrap(),
        AndroidTextureCompression::Astc10x10
    );
    assert_eq!(
        AndroidTextureCompression::parse("astc12x12").unwrap(),
        AndroidTextureCompression::Astc12x12
    );
    assert_eq!(
        AndroidTextureCompression::parse("none").unwrap(),
        AndroidTextureCompression::None
    );

    // Unity 6000.0.71f1 parity: POT dimensions (64x64, 1024x1024, etc.) keep their exact
    // ASTC 6x6 footprint — never upgraded to 4x4 (2.25x bloat) and never downgraded to 8x8!
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::Astc6x6,
            64,
            64,
            true,
            None,
            1,
            TextureType::Default
        ),
        Some(UtexFormat::Astc6x6)
    );
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::Astc6x6,
            48,
            48,
            true,
            None,
            1,
            TextureType::Default
        ),
        Some(UtexFormat::Astc6x6)
    );
    // AstcAuto matches Unity 6000.0.71f1 AndroidASTC: Normal (1) -> Astc6x6 (for Default,
    // NormalMap, Sprite, Gui, SingleChannel), High (2) -> Astc4x4, Low (3) -> Astc8x8.
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::AstcAuto,
            64,
            64,
            false,
            None,
            1,
            TextureType::Default
        ),
        Some(UtexFormat::Astc6x6)
    );
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::AstcAuto,
            64,
            64,
            true,
            None,
            1,
            TextureType::NormalMap
        ),
        Some(UtexFormat::Astc6x6)
    );
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::AstcAuto,
            64,
            64,
            false,
            None,
            2, // High quality
            TextureType::Default
        ),
        Some(UtexFormat::Astc4x4)
    );
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::AstcAuto,
            64,
            64,
            false,
            None,
            3, // Low quality
            TextureType::Default
        ),
        Some(UtexFormat::Astc8x8)
    );
    // Unsupported explicit Android overrides (e.g. ETC2_RGBA8 (47) on a NormalMap, EAC_R (41),
    // EAC_RG (43)) must return None (lossless uncompressed) rather than falling through to
    // automatic Astc6x6 / Etc2Rgb8.
    for (explicit_code, tex_type) in [
        (47i64, TextureType::NormalMap),
        (41, TextureType::SingleChannel),
        (43, TextureType::Default),
    ] {
        for mode in [
            AndroidTextureCompression::AstcAuto,
            AndroidTextureCompression::Etc2,
        ] {
            assert_eq!(
                select_android_block_format(mode, 64, 64, true, Some(explicit_code), 1, tex_type),
                None,
                "unsupported explicit format {explicit_code} on {tex_type:?} under {mode:?} must stay uncompressed"
            );
        }
    }

    // End-to-end AstcAuto encode of a 64x64 albedo (downscaled from 128x128 via Android maxTextureSize)
    // plus a legacy ASTC_RGBA_4x4 (textureFormat: 54) transparent sprite preserving alpha.
    let root = std::env::temp_dir().join(format!(
        "unbound_android_astc_auto_test_{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

    let tex_path = root.join("Assets/Terrain.png");
    let mut img = image::RgbaImage::new(128, 128);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba([(x * 2) as u8, (y * 2) as u8, 120, 255]);
    }
    img.save(&tex_path).unwrap();
    fs::write(
        root.join("Assets/Terrain.png.meta"),
        "fileFormatVersion: 2\nguid: 20202020202020202020202020202001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 64\n    textureCompression: 1\n",
    )
    .unwrap();

    let legacy_astc_path = root.join("Assets/LegacyAstcRgba.png");
    let mut legacy_img = image::RgbaImage::new(64, 64);
    for (x, _y, p) in legacy_img.enumerate_pixels_mut() {
        *p = if x < 32 {
            image::Rgba([220, 60, 30, 90])
        } else {
            image::Rgba([0, 0, 0, 0])
        };
    }
    legacy_img.save(&legacy_astc_path).unwrap();
    fs::write(
        root.join("Assets/LegacyAstcRgba.png.meta"),
        "fileFormatVersion: 2\nguid: 20202020202020202020202020202002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  alphaUsage: 0\n  alphaIsTransparency: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 54\n    textureCompression: 1\n",
    )
    .unwrap();
    assert!(
        AndroidTextureMeta::read(&legacy_astc_path).dilate,
        "legacy ASTC_RGBA_4x4 (54) with alphaIsTransparency: 1 must enable dilation"
    );

    let project = Project::open_with_options(
        &root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut packed_assets = vec![
        "assets/Assets/Terrain.png".to_string(),
        "assets/Assets/LegacyAstcRgba.png".to_string(),
    ];
    let mut asset_index = vec![
        PackedAssetEntry {
            guid: "20202020202020202020202020202001".into(),
            unity_path: "Assets/Terrain.png".into(),
            pack_path: "assets/Assets/Terrain.png".into(),
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        },
        PackedAssetEntry {
            guid: "20202020202020202020202020202002".into(),
            unity_path: "Assets/LegacyAstcRgba.png".into(),
            pack_path: "assets/Assets/LegacyAstcRgba.png".into(),
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        },
    ];
    let mut sources = BTreeMap::new();
    sources.insert("assets/Assets/Terrain.png".into(), tex_path.clone());
    sources.insert(
        "assets/Assets/LegacyAstcRgba.png".into(),
        legacy_astc_path.clone(),
    );

    compress_android_textures_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut sources,
        AndroidTextureCompression::AstcAuto,
    )
    .unwrap();

    assert_eq!(asset_index[0].pack_path, "assets/Assets/Terrain.png.utex");
    let decoded = unbound_bundle::utex::decode(
        &fs::read(&sources["assets/Assets/Terrain.png.utex"]).unwrap(),
    )
    .unwrap();
    assert_eq!((decoded.width, decoded.height), (64, 64));
    assert_eq!(decoded.format, UtexFormat::Astc6x6);
    assert_eq!(
        decoded.blocks().len(),
        64usize.div_ceil(6) * 64usize.div_ceil(6) * 16
    );

    // Legacy ASTC_RGBA_4x4 (textureFormat: 54) must keep Astc4x4 and preserve alpha (~90).
    assert_eq!(
        asset_index[1].pack_path,
        "assets/Assets/LegacyAstcRgba.png.utex"
    );
    let legacy_dec = unbound_bundle::utex::decode(
        &fs::read(&sources["assets/Assets/LegacyAstcRgba.png.utex"]).unwrap(),
    )
    .unwrap();
    assert_eq!(legacy_dec.format, UtexFormat::Astc4x4);
    let legacy_rgba = unbound_bundle::utex::decode_to_rgba8(
        legacy_dec.format,
        legacy_dec.width,
        legacy_dec.height,
        legacy_dec.blocks(),
    )
    .unwrap();
    assert!(
        (legacy_rgba[3] as i32 - 90).abs() <= 12,
        "legacy ASTC_RGBA_4x4 (54) alpha must not be clobbered to 255, got {}",
        legacy_rgba[3]
    );
    // Transparent neighbor pixel just across x == 32 boundary must receive dilated red RGB.
    let dilated_px = &legacy_rgba[(16 * 64 + 32) * 4..][..4];
    assert!(
        dilated_px[3] <= 12 && dilated_px[0] > 160,
        "legacy ASTC_RGBA_4x4 (54) transparent neighbor must dilate red RGB while staying alpha ~0, got {dilated_px:?}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn android_astc_unity_6000_parity_matrix_psnr_and_size() {
    use unbound_assets::texture::{
        COMPRESSION_ASTC, COMPRESSION_ETC, COMPRESSION_ETC2, COMPRESSION_UNKNOWN,
        ProjectCompression, TextureType,
    };
    use unbound_bundle::utex::UtexFormat;

    // 1. Project-level `AndroidTextureCompression::Auto` resolution against
    //    `ProjectSettings/ProjectSettings.asset` `m_BuildTargetDefaultTextureCompressionFormat`.
    let proj_astc = ProjectCompression {
        default_formats: vec![("Android".into(), COMPRESSION_ASTC)],
        ..ProjectCompression::default()
    };
    let proj_unknown = ProjectCompression {
        default_formats: vec![("Android".into(), COMPRESSION_UNKNOWN)],
        ..ProjectCompression::default()
    };
    let proj_etc2 = ProjectCompression {
        default_formats: vec![("Android".into(), COMPRESSION_ETC2)],
        ..ProjectCompression::default()
    };
    let proj_etc = ProjectCompression {
        default_formats: vec![("Android".into(), COMPRESSION_ETC)],
        ..ProjectCompression::default()
    };
    let proj_unset = ProjectCompression::default();
    assert_eq!(
        AndroidTextureCompression::Auto.resolve_for_project(&proj_astc),
        AndroidTextureCompression::AstcAuto
    );
    assert_eq!(
        AndroidTextureCompression::Auto.resolve_for_project(&proj_unknown),
        AndroidTextureCompression::AstcAuto
    );
    assert_eq!(
        AndroidTextureCompression::Auto.resolve_for_project(&proj_etc2),
        AndroidTextureCompression::Etc2
    );
    assert_eq!(
        AndroidTextureCompression::Auto.resolve_for_project(&proj_etc),
        AndroidTextureCompression::Etc2
    );
    assert_eq!(
        AndroidTextureCompression::Auto.resolve_for_project(&proj_unset),
        AndroidTextureCompression::Etc2
    );
    // Explicit CLI modes override project settings verbatim.
    assert_eq!(
        AndroidTextureCompression::AstcAuto.resolve_for_project(&proj_etc),
        AndroidTextureCompression::AstcAuto
    );
    assert_eq!(
        AndroidTextureCompression::Etc2.resolve_for_project(&proj_astc),
        AndroidTextureCompression::Etc2
    );
    assert_eq!(
        AndroidTextureCompression::Etc2.resolve_for_project(&proj_unknown),
        AndroidTextureCompression::Etc2
    );

    // 2. Complete Unity 6000.0.71f1 format selection matrix on POT (1024x1024) and NPOT
    //    (301x151): explicit ASTC 4x4..12x12 + legacy ASTC_RGBA_* + ETC2 + Uncompressed,
    //    plus Automatic tiers (Uncompressed=0, Normal=1, High=2, Low=3) across texture types.
    for &(unity_code, expected) in &[
        (48i64, UtexFormat::Astc4x4),
        (54, UtexFormat::Astc4x4),
        (49, UtexFormat::Astc5x5),
        (55, UtexFormat::Astc5x5),
        (50, UtexFormat::Astc6x6),
        (56, UtexFormat::Astc6x6),
        (51, UtexFormat::Astc8x8),
        (57, UtexFormat::Astc8x8),
        (52, UtexFormat::Astc10x10),
        (58, UtexFormat::Astc10x10),
        (53, UtexFormat::Astc12x12),
        (59, UtexFormat::Astc12x12),
        (34, UtexFormat::Etc2Rgb8),
        (45, UtexFormat::Etc2Rgb8),
        (47, UtexFormat::Etc2Rgba8),
    ] {
        for mode in [
            AndroidTextureCompression::Etc2,
            AndroidTextureCompression::AstcAuto,
        ] {
            assert_eq!(
                select_android_block_format(
                    mode,
                    1024,
                    1024,
                    false,
                    Some(unity_code),
                    1,
                    TextureType::Default
                ),
                Some(expected),
                "POT 1024x1024 explicit code {unity_code} under {mode:?} must map exactly to {expected:?}"
            );
            assert_eq!(
                select_android_npot_block_format(
                    mode,
                    301,
                    151,
                    false,
                    Some(unity_code),
                    1,
                    TextureType::Sprite
                ),
                Some(expected),
                "NPOT 301x151 explicit code {unity_code} under {mode:?} must map exactly to {expected:?}"
            );
        }
    }
    for &(hdr_code, expected) in &[
        (66i64, UtexFormat::AstcHdr4x4),
        (67, UtexFormat::AstcHdr5x5),
        (68, UtexFormat::AstcHdr6x6),
        (69, UtexFormat::AstcHdr8x8),
        (70, UtexFormat::AstcHdr10x10),
        (71, UtexFormat::AstcHdr12x12),
    ] {
        assert_eq!(
            explicit_android_hdr_block_format(Some(hdr_code)),
            Some(expected)
        );
    }

    // Automatic AstcAuto tiers (matching Unity 6000.0.71f1 AndroidASTC):
    //   0 (Uncompressed) -> None
    //   1 (Normal)       -> Astc6x6 (Default, NormalMap, Sprite, Gui, SingleChannel)
    //   2 (High)         -> Astc4x4
    //   3 (Low)          -> Astc8x8
    for tex_type in [
        TextureType::Default,
        TextureType::NormalMap,
        TextureType::Sprite,
        TextureType::Gui,
        TextureType::SingleChannel,
    ] {
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::AstcAuto,
                512,
                512,
                false,
                None,
                0,
                tex_type
            ),
            None
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::AstcAuto,
                512,
                512,
                false,
                None,
                1,
                tex_type
            ),
            Some(UtexFormat::Astc6x6)
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::AstcAuto,
                512,
                512,
                false,
                None,
                2,
                tex_type
            ),
            Some(UtexFormat::Astc4x4)
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::AstcAuto,
                512,
                512,
                false,
                None,
                3,
                tex_type
            ),
            Some(UtexFormat::Astc8x8)
        );
    }

    // 3. End-to-end project compression under `AndroidTextureCompression::Auto` when
    //    `ProjectSettings/ProjectSettings.asset` selects ASTC (`03000000`).
    let root = std::env::temp_dir().join(format!(
        "unbound_android_astc_unity6_parity_{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetDefaultTextureCompressionFormat:\n  - serializedVersion: 3\n    m_BuildTarget: Android\n    m_Formats: 03000000\n",
    )
    .unwrap();
    fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

    let make_grad_png = |path: &Path, w: u32, h: u32, with_alpha: bool| {
        let mut img = image::RgbaImage::new(w, h);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let r = ((x * 255) / w.max(1)) as u8;
            let g = ((y * 255) / h.max(1)) as u8;
            let b = (((x + y) * 127) / (w + h).max(1)) as u8;
            let a = if with_alpha {
                (((x * 2 + y) * 200) / (w * 2 + h).max(1) + 40).min(255) as u8
            } else {
                255
            };
            *p = image::Rgba([r, g, b, a]);
        }
        img.save(path).unwrap();
    };

    let cases: &[(&str, &str, u32, u32, bool, &str, bool)] = &[
        (
            "30303030303030303030303030303001",
            "Assets/AlbedoNormal.png",
            128,
            128,
            true,
            "textureType: 0\n  mipmaps:\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
            true,
        ),
        (
            "30303030303030303030303030303002",
            "Assets/AlbedoHigh.png",
            128,
            128,
            true,
            "textureType: 0\n  mipmaps:\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 2\n",
            true,
        ),
        (
            "30303030303030303030303030303003",
            "Assets/AlbedoLow.png",
            128,
            128,
            true,
            "textureType: 0\n  mipmaps:\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 3\n",
            true,
        ),
        (
            "30303030303030303030303030303004",
            "Assets/NormalNormal.png",
            128,
            128,
            false,
            "textureType: 1\n  mipmaps:\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
            false,
        ),
        (
            "30303030303030303030303030303005",
            "Assets/ExplicitAstc5x5.png",
            128,
            128,
            true,
            "textureType: 0\n  mipmaps:\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 49\n    textureCompression: 1\n",
            true,
        ),
        (
            "30303030303030303030303030303006",
            "Assets/ExplicitAstc10x10.png",
            128,
            128,
            false,
            "textureType: 0\n  mipmaps:\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 52\n    textureCompression: 1\n",
            false,
        ),
        (
            "30303030303030303030303030303007",
            "Assets/ExplicitAstc12x12.png",
            128,
            128,
            false,
            "textureType: 0\n  mipmaps:\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 53\n    textureCompression: 1\n",
            false,
        ),
        (
            "30303030303030303030303030303008",
            "Assets/UncompressedData.png",
            128,
            128,
            true,
            "textureType: 0\n  mipmaps:\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: 0\n",
            false,
        ),
    ];

    let mut packed_assets = Vec::new();
    let mut asset_index = Vec::new();
    let mut sources = BTreeMap::new();
    for &(guid, upath, w, h, alpha, body, _) in cases {
        let p = root.join(upath);
        make_grad_png(&p, w, h, alpha);
        fs::write(
            format!("{}.meta", p.display()),
            format!("fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  {body}"),
        )
        .unwrap();
        let ppath = format!("assets/{upath}");
        packed_assets.push(ppath.clone());
        sources.insert(ppath.clone(), p);
        asset_index.push(PackedAssetEntry {
            guid: guid.into(),
            unity_path: upath.into(),
            pack_path: ppath,
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        });
    }

    let project = Project::open_with_options(
        &root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    compress_android_textures_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut sources,
        AndroidTextureCompression::Auto,
    )
    .unwrap();

    let expected_formats: &[(usize, Option<UtexFormat>, bool)] = &[
        (0, Some(UtexFormat::Astc6x6), true),
        (1, Some(UtexFormat::Astc4x4), true),
        (2, Some(UtexFormat::Astc8x8), true),
        (3, Some(UtexFormat::Astc6x6), false),
        (4, Some(UtexFormat::Astc5x5), true),
        (5, Some(UtexFormat::Astc10x10), false),
        (6, Some(UtexFormat::Astc12x12), false),
        (7, None, false), // Uncompressed must NEVER be block-compressed to ASTC!
    ];
    for &(idx, exp_fmt, exp_srgb) in expected_formats {
        let entry = &asset_index[idx];
        if let Some(fmt) = exp_fmt {
            assert!(
                entry.pack_path.ends_with(".utex"),
                "case {idx} ({}) must produce .utex",
                entry.unity_path
            );
            let dec = unbound_bundle::utex::decode(&fs::read(&sources[&entry.pack_path]).unwrap())
                .unwrap();
            assert_eq!(
                dec.format, fmt,
                "case {idx} ({}) format mismatch",
                entry.unity_path
            );
            assert_eq!(
                dec.srgb, exp_srgb,
                "case {idx} ({}) sRGB mismatch",
                entry.unity_path
            );
        } else if entry.pack_path.ends_with(".utex") {
            let dec = unbound_bundle::utex::decode(&fs::read(&sources[&entry.pack_path]).unwrap())
                .unwrap();
            assert_eq!(
                dec.format,
                UtexFormat::Rgba8,
                "uncompressed case {idx} must stay lossless Rgba8, never block-compressed"
            );
        }
    }

    // 4. Round-trip encode -> .utex -> decode pixel-accuracy (PSNR / MAE) across all 6 ASTC
    //    footprints on both POT (128x128) and NPOT (93x71) alpha-gradient images, plus
    //    ASTC 6x6 vs ETC2 RGBA8 size comparison (~55% smaller at 3.56 bpp vs 8 bpp).
    let build_rgba_gradient = |w: u32, h: u32| -> Vec<u8> {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = ((x * 235) / w.max(1) + 10) as u8;
                let g = ((y * 235) / h.max(1) + 10) as u8;
                let b = ((((x + y) * 180) / (w + h).max(1)) + 30) as u8;
                let a = (((x * 160) / w.max(1)) + ((y * 80) / h.max(1)) + 15).min(255) as u8;
                rgba.extend_from_slice(&[r, g, b, a]);
            }
        }
        rgba
    };
    let psnr_and_mae = |orig: &[u8], dec: &[u8]| -> (f64, f64) {
        assert_eq!(orig.len(), dec.len());
        let mut mse = 0.0f64;
        let mut abs_sum = 0.0f64;
        for (&a, &b) in orig.iter().zip(dec.iter()) {
            let d = f64::from(a) - f64::from(b);
            mse += d * d;
            abs_sum += d.abs();
        }
        let n = orig.len() as f64;
        mse /= n;
        let mae = abs_sum / n;
        let psnr = if mse <= 1e-12 {
            99.0
        } else {
            10.0 * (255.0f64 * 255.0 / mse).log10()
        };
        (psnr, mae)
    };

    for &(w, h) in &[(128u32, 128u32), (93, 71)] {
        let rgba = build_rgba_gradient(w, h);
        for &(fmt, min_psnr, max_mae) in &[
            (UtexFormat::Astc4x4, 38.0, 3.0),
            (UtexFormat::Astc5x5, 36.0, 4.0),
            (UtexFormat::Astc6x6, 34.0, 5.0),
            (UtexFormat::Astc8x8, 30.0, 7.0),
            (UtexFormat::Astc10x10, 27.0, 10.0),
            (UtexFormat::Astc12x12, 24.0, 12.0),
        ] {
            let blocks = compress_android_block_slice(fmt, &rgba, w, h, 50)
                .unwrap_or_else(|| panic!("encode {fmt:?} {w}x{h} failed"));
            let utex_raw = unbound_bundle::utex::encode(fmt, true, w, h, &blocks).unwrap();
            let utex_dec = unbound_bundle::utex::decode(&utex_raw).unwrap();
            assert_eq!(utex_dec.format, fmt);
            assert_eq!((utex_dec.width, utex_dec.height), (w, h));
            let decoded = unbound_bundle::utex::decode_to_rgba8(
                utex_dec.format,
                utex_dec.width,
                utex_dec.height,
                utex_dec.blocks(),
            )
            .unwrap();
            let (psnr, mae) = psnr_and_mae(&rgba, &decoded);
            assert!(
                psnr >= min_psnr && mae <= max_mae,
                "{fmt:?} {w}x{h} quality regression: PSNR={psnr:.2} dB (min {min_psnr}), MAE={mae:.2} (max {max_mae})"
            );
        }
    }

    // Size comparison: 256x256 RGBA ASTC 6x6 (~3.56 bpp) vs ETC2 RGBA8 (8 bpp).
    let rgba_256 = build_rgba_gradient(256, 256);
    let astc6_blocks =
        compress_android_block_slice(UtexFormat::Astc6x6, &rgba_256, 256, 256, 50).unwrap();
    let etc2_blocks =
        compress_android_block_slice(UtexFormat::Etc2Rgba8, &rgba_256, 256, 256, 50).unwrap();
    // Raw GPU block payload: 43*43*16 = 29,584 B vs 64*64*16 = 65,536 B (~54.9% smaller).
    assert_eq!(astc6_blocks.len(), 43 * 43 * 16);
    assert_eq!(etc2_blocks.len(), 64 * 64 * 16);
    let reduction_pct = (1.0 - (astc6_blocks.len() as f64 / etc2_blocks.len() as f64)) * 100.0;
    assert!(
        (53.0..=57.0).contains(&reduction_pct),
        "ASTC 6x6 block payload must be ~55% smaller than ETC2 RGBA8, got {reduction_pct:.2}%"
    );
    let astc6_dec =
        unbound_bundle::utex::decode_to_rgba8(UtexFormat::Astc6x6, 256, 256, &astc6_blocks)
            .unwrap();
    let (astc6_psnr, astc6_mae) = psnr_and_mae(&rgba_256, &astc6_dec);
    assert!(
        astc6_psnr >= 35.0 && astc6_mae <= 4.0,
        "256x256 ASTC 6x6 quality must stay high: PSNR={astc6_psnr:.2} dB, MAE={astc6_mae:.2}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn android_unknown_default_compression_packs_astc_utex_without_palette_bleed() {
    use unbound_bundle::utex::UtexFormat;

    let root = std::env::temp_dir().join(format!(
        "unbound_android_unknown_astc_{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetDefaultTextureCompressionFormat:\n  - serializedVersion: 3\n    m_BuildTarget: Android\n    m_Formats: 00000000\n",
    )
    .unwrap();
    fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

    // High-contrast 2x2 palette atlas: blue next to pure white and bronze next to bright blue.
    let swatch_blue = [42u8, 130, 238, 255];
    let swatch_white = [255u8, 255, 255, 255];
    let swatch_bronze = [159u8, 118, 42, 255];
    let swatch_cyan_blue = [56u8, 135, 234, 255];
    let mut palette_img = image::RgbaImage::new(64, 64);
    for (x, y, p) in palette_img.enumerate_pixels_mut() {
        *p = image::Rgba(match ((x / 2) % 2, (y / 2) % 2) {
            (0, 0) => swatch_blue,
            (1, 0) => swatch_white,
            (0, 1) => swatch_bronze,
            _ => swatch_cyan_blue,
        });
    }
    // Vertical 6px-wide tan band next to lime green (crunchedCompression: 1 must be ignored under ASTC).
    let swatch_tan = [232u8, 174, 112, 255];
    let swatch_lime = [159u8, 186, 54, 255];
    let mut stripe_img = image::RgbaImage::new(64, 64);
    for (x, _y, p) in stripe_img.enumerate_pixels_mut() {
        *p = image::Rgba(if (x / 6) % 2 == 0 {
            swatch_tan
        } else {
            swatch_lime
        });
    }

    let hq_path = root.join("Assets/PaletteHQ.png");
    let cr_path = root.join("Assets/PaletteCrunched.png");
    palette_img.save(&hq_path).unwrap();
    stripe_img.save(&cr_path).unwrap();

    let hq_guid = "40404040404040404040404040404001";
    let cr_guid = "40404040404040404040404040404002";
    fs::write(
        root.join("Assets/PaletteHQ.png.meta"),
        format!(
            "fileFormatVersion: 2\nguid: {hq_guid}\nTextureImporter:\n  textureType: 0\n  mipmaps:\n    enableMipMap: 0\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 2\n"
        ),
    )
    .unwrap();
    fs::write(
        root.join("Assets/PaletteCrunched.png.meta"),
        format!(
            "fileFormatVersion: 2\nguid: {cr_guid}\nTextureImporter:\n  textureType: 0\n  mipmaps:\n    enableMipMap: 0\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n    crunchedCompression: 1\n"
        ),
    )
    .unwrap();

    let mut packed_assets = Vec::new();
    let mut sources = BTreeMap::new();
    let mut asset_index = Vec::new();
    for (guid, unity_path, disk_path) in [
        (hq_guid, "Assets/PaletteHQ.png", &hq_path),
        (cr_guid, "Assets/PaletteCrunched.png", &cr_path),
    ] {
        let pack_path = format!("assets/{unity_path}");
        packed_assets.push(pack_path.clone());
        sources.insert(pack_path.clone(), disk_path.clone());
        asset_index.push(PackedAssetEntry {
            guid: guid.into(),
            unity_path: unity_path.into(),
            pack_path,
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        });
    }

    let project = Project::open_with_options(
        &root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    compress_android_textures_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut sources,
        AndroidTextureCompression::Auto,
    )
    .unwrap();

    // Both textures must compress to ASTC (4x4 for HQ, 6x6 for Normal+Crunch), never ETC2.
    let hq_dec =
        unbound_bundle::utex::decode(&fs::read(&sources[&asset_index[0].pack_path]).unwrap())
            .unwrap();
    let cr_dec =
        unbound_bundle::utex::decode(&fs::read(&sources[&asset_index[1].pack_path]).unwrap())
            .unwrap();
    assert_eq!(hq_dec.format, UtexFormat::Astc4x4);
    assert_eq!(cr_dec.format, UtexFormat::Astc6x6);

    // Decode ASTC 4x4 payload and confirm localized swatch fidelity on the 2x2 palette.
    // 2D `.utex` payloads store rows bottom-up (Unity convention), so source row `sy = 63 - y`.
    let hq_rgba = unbound_bundle::utex::decode_to_rgba8(
        hq_dec.format,
        hq_dec.width,
        hq_dec.height,
        hq_dec.blocks(),
    )
    .unwrap();
    let mut max_blue_err = 0i32;
    let mut max_bronze_err = 0i32;
    for y in 0..64usize {
        let sy = 63 - y;
        for x in 0..64usize {
            let px = &hq_rgba[(y * 64 + x) * 4..][..4];
            match ((x / 2) % 2, (sy / 2) % 2) {
                (0, 0) => {
                    for c in 0..3 {
                        max_blue_err =
                            max_blue_err.max((px[c] as i32 - swatch_blue[c] as i32).abs());
                    }
                }
                (0, 1) => {
                    for c in 0..3 {
                        max_bronze_err =
                            max_bronze_err.max((px[c] as i32 - swatch_bronze[c] as i32).abs());
                    }
                }
                _ => {}
            }
        }
    }
    assert!(
        max_blue_err <= 20 && max_bronze_err <= 20,
        "ASTC 4x4 .utex must preserve 2x2 swatches without ETC2 bleed: blue_err={max_blue_err}, bronze_err={max_bronze_err}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn android_astc_review_controls_single_channel_hdr_npot_and_cache() {
    use unbound_assets::texture::TextureType;
    use unbound_bundle::utex::UtexFormat;

    // 1. Unit selector controls:
    //    - Fixed CLI ASTC modes must honor `textureCompression: 0` (Uncompressed) and
    //      `TextureType::Cookie` when no explicit `.meta` override is authored.
    //    - Automatic ETC2 must keep `SingleChannel` and `Cookie` uncompressed (None).
    //    - Automatic ASTC must keep `Cookie` uncompressed (None).
    for cli_mode in [
        AndroidTextureCompression::Astc4x4,
        AndroidTextureCompression::Astc5x5,
        AndroidTextureCompression::Astc6x6,
        AndroidTextureCompression::Astc8x8,
        AndroidTextureCompression::Astc10x10,
        AndroidTextureCompression::Astc12x12,
    ] {
        assert_eq!(
            select_android_block_format(cli_mode, 64, 64, true, None, 0, TextureType::Default),
            None,
            "fixed CLI {cli_mode:?} must honor textureCompression: 0"
        );
        assert_eq!(
            select_android_block_format(cli_mode, 64, 64, false, None, 1, TextureType::Cookie),
            None,
            "fixed CLI {cli_mode:?} must keep TextureType::Cookie uncompressed"
        );
    }
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::Etc2,
            64,
            64,
            true,
            None,
            1,
            TextureType::SingleChannel
        ),
        None,
        "automatic ETC2 must keep SingleChannel lossless uncompressed"
    );
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::Etc2,
            64,
            64,
            false,
            None,
            1,
            TextureType::Cookie
        ),
        None,
        "automatic ETC2 must keep Cookie uncompressed"
    );
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::AstcAuto,
            64,
            64,
            false,
            None,
            1,
            TextureType::Cookie
        ),
        None,
        "automatic ASTC must keep Cookie uncompressed"
    );

    // 2. End-to-end project setup on Unity 6000.0.71f1 with ASTC default (`03000000`).
    let root = std::env::temp_dir().join(format!(
        "unbound_android_astc_review_controls_{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    let write_project_settings = |formats_hex: &str| {
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ActiveColorSpace: 1\n  m_BuildTargetDefaultTextureCompressionFormat:\n  - serializedVersion: 3\n    m_BuildTarget: Android\n    m_Formats: {formats_hex}\n"
            ),
        )
        .unwrap();
    };
    write_project_settings("03000000"); // ASTC
    fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

    let write_png = |rel: &str, w: u32, h: u32, px: [u8; 4]| {
        let p = root.join(rel);
        let mut img = image::RgbaImage::new(w, h);
        for (x, y, out) in img.enumerate_pixels_mut() {
            // Add slight spatial variation so PNG stays larger than block compression where applicable.
            let dx = ((x * 3 + y * 5) % 17) as u8;
            *out = image::Rgba([
                px[0].saturating_sub(dx),
                px[1].saturating_sub(dx / 2),
                px[2].saturating_sub(dx / 3),
                px[3],
            ]);
        }
        img.save(&p).unwrap();
        p
    };
    let write_flat_png = |rel: &str, w: u32, h: u32, px: [u8; 4]| {
        let p = root.join(rel);
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(px));
        img.save(&p).unwrap();
        p
    };
    let write_exr = |rel: &str, w: u32, h: u32, px: [f32; 4]| {
        let p = root.join(rel);
        let pixels: Vec<f32> = px.repeat((w * h) as usize);
        let bytes = unbound_assets::image_io::encode_rgba_f32(w, h, &pixels, false).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    };

    let mut fixture_specs: Vec<(&str, &str, PathBuf, String)> = Vec::new();
    let mut add = |guid: &'static str, rel: &'static str, p: PathBuf, meta: String| {
        fs::write(format!("{}.meta", p.display()), &meta).unwrap();
        fixture_specs.push((guid, rel, p, meta));
    };

    // (0..=5) Explicit ASTC_HDR_4x4..12x12 (codes 66..=71) EXR round-trip.
    let hdr_cases: &[(i64, &str, &str, UtexFormat)] = &[
        (
            66,
            "40404040404040404040404040404001",
            "Assets/Hdr4x4.exr",
            UtexFormat::AstcHdr4x4,
        ),
        (
            67,
            "40404040404040404040404040404002",
            "Assets/Hdr5x5.exr",
            UtexFormat::AstcHdr5x5,
        ),
        (
            68,
            "40404040404040404040404040404003",
            "Assets/Hdr6x6.exr",
            UtexFormat::AstcHdr6x6,
        ),
        (
            69,
            "40404040404040404040404040404004",
            "Assets/Hdr8x8.exr",
            UtexFormat::AstcHdr8x8,
        ),
        (
            70,
            "40404040404040404040404040404005",
            "Assets/Hdr10x10.exr",
            UtexFormat::AstcHdr10x10,
        ),
        (
            71,
            "40404040404040404040404040404006",
            "Assets/Hdr12x12.exr",
            UtexFormat::AstcHdr12x12,
        ),
    ];
    for &(code, guid, rel, _) in hdr_cases {
        let p = write_exr(rel, 32, 32, [3.25, 0.5, 5.5, 1.0]);
        add(
            guid,
            rel,
            p,
            format!(
                "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: {code}\n    textureCompression: 1\n"
            ),
        );
    }

    // (6) Disabled Android override (`overridden: 0`, textureFormat: 53) must fall back to
    //     DefaultTexturePlatform (`textureCompression: 2` -> Astc4x4).
    let p = write_png("Assets/DisabledOverride.png", 64, 64, [200, 140, 80, 255]);
    add(
        "40404040404040404040404040404007",
        "Assets/DisabledOverride.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404007\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 2\n  - buildTarget: Android\n    overridden: 0\n    maxTextureSize: 2048\n    textureFormat: 53\n    textureCompression: 3\n"
            .into(),
    );

    // (7) `isReadable: 1` with `textureCompression: 1` compresses under `Auto` (matching Unity,
    //     which keeps compressed blocks for CPU-readable textures and decodes on readback).
    let p = write_flat_png("Assets/ReadableTex.png", 64, 64, [180, 120, 60, 255]);
    add(
        "40404040404040404040404040404008",
        "Assets/ReadableTex.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404008\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (8) SingleChannel Red (`singleChannelComponent: 1` -> RRR1 under ASTC, Rgba8 under ETC2).
    let p = write_flat_png("Assets/SingleRed.png", 64, 64, [210, 40, 20, 90]);
    add(
        "40404040404040404040404040404009",
        "Assets/SingleRed.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404009\nTextureImporter:\n  serializedVersion: 12\n  textureType: 10\n  singleChannelComponent: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (9) SingleChannel Alpha (`singleChannelComponent: 0` -> 000A under ASTC, Rgba8 under ETC2).
    let p = write_flat_png("Assets/SingleAlpha.png", 64, 64, [200, 150, 100, 175]);
    add(
        "40404040404040404040404040404010",
        "Assets/SingleAlpha.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404010\nTextureImporter:\n  serializedVersion: 12\n  textureType: 10\n  singleChannelComponent: 0\n  alphaUsage: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (10) Mipmapped NPOT LDR (`enableMipMap: 1`, `nPOTScale: 0`, 93x71) -> stays uncompressed!
    let p = write_png("Assets/NpotMipLdr.png", 93, 71, [220, 130, 90, 255]);
    add(
        "40404040404040404040404040404011",
        "Assets/NpotMipLdr.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404011\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (11) Mipless NPOT LDR (`enableMipMap: 0`, `nPOTScale: 0`, 93x71) -> compresses to Astc6x6!
    let p = write_png("Assets/NpotNoMipLdr.png", 93, 71, [220, 130, 90, 255]);
    add(
        "40404040404040404040404040404012",
        "Assets/NpotNoMipLdr.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404012\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (12) Mipmapped NPOT HDR EXR (`enableMipMap: 1`, `nPOTScale: 0`, 37x29, textureFormat: 68)
    //      -> stays Rgba16F (uncompressed)!
    let p = write_exr("Assets/NpotMipHdr.exr", 37, 29, [2.75, 1.25, 0.5, 1.0]);
    add(
        "40404040404040404040404040404013",
        "Assets/NpotMipHdr.exr",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404013\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 68\n    textureCompression: 1\n"
            .into(),
    );

    // (13) Mipless NPOT HDR EXR (`enableMipMap: 0`, `nPOTScale: 0`, 37x29, textureFormat: 68)
    //      -> compresses to AstcHdr6x6!
    let p = write_exr("Assets/NpotNoMipHdr.exr", 37, 29, [2.75, 1.25, 0.5, 1.0]);
    add(
        "40404040404040404040404040404014",
        "Assets/NpotNoMipHdr.exr",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404014\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 68\n    textureCompression: 1\n"
            .into(),
    );

    // (14) Unsupported explicit Android override (`textureFormat: 41` EAC_R) -> stays lossless!
    let p = write_png("Assets/ExplicitEacR.png", 64, 64, [200, 100, 50, 255]);
    add(
        "40404040404040404040404040404015",
        "Assets/ExplicitEacR.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404015\nTextureImporter:\n  serializedVersion: 12\n  textureType: 10\n  singleChannelComponent: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 41\n    textureCompression: 1\n"
            .into(),
    );

    // (15) TextureType::Cookie (`textureType: 4`) -> stays lossless uncompressed!
    let p = write_png("Assets/SpotCookie.png", 64, 64, [255, 255, 255, 180]);
    add(
        "40404040404040404040404040404016",
        "Assets/SpotCookie.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404016\nTextureImporter:\n  serializedVersion: 12\n  textureType: 4\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (16) Unversioned legacy `.meta` (no `serializedVersion` under TextureImporter) on
    //      measured 6000.0.71f1 must stay uncompressed via `read_measured(..., true)`.
    let p = write_png("Assets/LegacyUnversioned.png", 64, 64, [170, 120, 90, 255]);
    add(
        "40404040404040404040404040404017",
        "Assets/LegacyUnversioned.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404017\nTextureImporter:\n  textureType: 0\n"
            .into(),
    );

    // (17) Plain default albedo for ProjectSettings.asset cache invalidation check.
    let p = write_png("Assets/CacheSwitchAlbedo.png", 64, 64, [160, 190, 210, 255]);
    add(
        "40404040404040404040404040404018",
        "Assets/CacheSwitchAlbedo.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404018\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (18) Control: `isReadable: 1` with explicit `textureCompression: 0` stays uncompressed.
    let p = write_flat_png(
        "Assets/ReadableUncompressed.png",
        64,
        64,
        [180, 120, 60, 255],
    );
    add(
        "40404040404040404040404040404019",
        "Assets/ReadableUncompressed.png",
        p,
        "fileFormatVersion: 2\nguid: 40404040404040404040404040404019\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 0\n"
            .into(),
    );

    let run_pass = || {
        let mut packed_assets = Vec::new();
        let mut asset_index = Vec::new();
        let mut sources = BTreeMap::new();
        for (guid, rel, p, _) in &fixture_specs {
            let ppath = format!("assets/{rel}");
            packed_assets.push(ppath.clone());
            sources.insert(ppath.clone(), p.clone());
            asset_index.push(PackedAssetEntry {
                guid: (*guid).into(),
                unity_path: (*rel).into(),
                pack_path: ppath,
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            });
        }
        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            AndroidTextureCompression::Auto,
        )
        .unwrap();
        (asset_index, sources)
    };

    // Pass A: ProjectSettings selects ASTC (`03000000`).
    let (idx_astc, src_astc) = run_pass();
    let read_utex = |idx: &[PackedAssetEntry], src: &BTreeMap<String, PathBuf>, i: usize| {
        let entry = &idx[i];
        assert!(
            entry.pack_path.ends_with(".utex"),
            "case {i} ({}) expected .utex, got {}",
            entry.unity_path,
            entry.pack_path
        );
        unbound_bundle::utex::decode(&fs::read(&src[&entry.pack_path]).unwrap()).unwrap()
    };
    let assert_uncompressed =
        |idx: &[PackedAssetEntry], src: &BTreeMap<String, PathBuf>, i: usize| {
            let entry = &idx[i];
            if entry.pack_path.ends_with(".utex") {
                let dec = unbound_bundle::utex::decode(&fs::read(&src[&entry.pack_path]).unwrap())
                    .unwrap();
                assert_eq!(
                    dec.format,
                    UtexFormat::Rgba8,
                    "case {i} ({}) must stay lossless Rgba8, got {:?}",
                    entry.unity_path,
                    dec.format
                );
            }
        };

    // Verify all 6 HDR ASTC footprints preserve unclamped radiance > 1.0.
    for (i, &(_, _, _, exp_fmt)) in hdr_cases.iter().enumerate() {
        let dec = read_utex(&idx_astc, &src_astc, i);
        assert_eq!(dec.format, exp_fmt);
        assert!(!dec.srgb);
        let f32_bytes = unbound_bundle::utex::decode_to_rgba32f(
            dec.format,
            dec.width,
            dec.height,
            dec.blocks(),
        )
        .unwrap();
        let r = f32::from_le_bytes(f32_bytes[0..4].try_into().unwrap());
        let b = f32::from_le_bytes(f32_bytes[8..12].try_into().unwrap());
        assert!(
            (r - 3.25).abs() < 0.25 && (b - 5.5).abs() < 0.35,
            "{exp_fmt:?} HDR radiance mismatch: r={r}, b={b}"
        );
    }

    // Disabled Android override -> falls back to DefaultTexturePlatform High (Astc4x4).
    assert_eq!(
        read_utex(&idx_astc, &src_astc, 6).format,
        UtexFormat::Astc4x4
    );
    // isReadable: 1 + textureCompression: 1 compresses to Astc6x6 and decodes accurately.
    let readable_astc = read_utex(&idx_astc, &src_astc, 7);
    assert_eq!(readable_astc.format, UtexFormat::Astc6x6);
    let readable_astc_px = unbound_bundle::utex::decode_to_rgba8(
        readable_astc.format,
        readable_astc.width,
        readable_astc.height,
        readable_astc.blocks(),
    )
    .unwrap();
    assert!(
        (i32::from(readable_astc_px[0]) - 180).abs() <= 8
            && (i32::from(readable_astc_px[1]) - 120).abs() <= 8
            && (i32::from(readable_astc_px[2]) - 60).abs() <= 8
            && readable_astc_px[3] >= 250,
        "compressed isReadable ASTC texture must decode cleanly, got {:?}",
        &readable_astc_px[0..4]
    );

    // SingleChannel Red under ASTC -> Astc6x6 with RRR1 swizzle!
    let sc_red = read_utex(&idx_astc, &src_astc, 8);
    assert_eq!(sc_red.format, UtexFormat::Astc6x6);
    let sc_red_px = unbound_bundle::utex::decode_to_rgba8(
        sc_red.format,
        sc_red.width,
        sc_red.height,
        sc_red.blocks(),
    )
    .unwrap();
    assert!(
        (i32::from(sc_red_px[0]) - 210).abs() <= 4
            && (i32::from(sc_red_px[1]) - 210).abs() <= 4
            && (i32::from(sc_red_px[2]) - 210).abs() <= 4
            && sc_red_px[3] >= 250,
        "SingleChannel Red ASTC must encode RRR1 swizzle, got {:?}",
        &sc_red_px[0..4]
    );

    // SingleChannel Alpha under ASTC -> Astc6x6 with 000A swizzle!
    let sc_alpha = read_utex(&idx_astc, &src_astc, 9);
    assert_eq!(sc_alpha.format, UtexFormat::Astc6x6);
    let sc_alpha_px = unbound_bundle::utex::decode_to_rgba8(
        sc_alpha.format,
        sc_alpha.width,
        sc_alpha.height,
        sc_alpha.blocks(),
    )
    .unwrap();
    assert!(
        sc_alpha_px[0] <= 4
            && sc_alpha_px[1] <= 4
            && sc_alpha_px[2] <= 4
            && (i32::from(sc_alpha_px[3]) - 175).abs() <= 4,
        "SingleChannel Alpha ASTC must encode 000A swizzle, got {:?}",
        &sc_alpha_px[0..4]
    );

    // Mipmapped NPOT LDR -> uncompressed; Mipless NPOT LDR -> Astc6x6.
    assert_uncompressed(&idx_astc, &src_astc, 10);
    assert_eq!(
        read_utex(&idx_astc, &src_astc, 11).format,
        UtexFormat::Astc6x6
    );

    // Mipmapped NPOT HDR -> Rgba16F; Mipless NPOT HDR -> AstcHdr6x6.
    assert_eq!(
        read_utex(&idx_astc, &src_astc, 12).format,
        UtexFormat::Rgba16F
    );
    assert_eq!(
        read_utex(&idx_astc, &src_astc, 13).format,
        UtexFormat::AstcHdr6x6
    );

    // Unsupported explicit EAC_R (41), Cookie, and unversioned legacy .meta -> uncompressed!
    let eac_r_astc = read_utex(&idx_astc, &src_astc, 14);
    assert_eq!(eac_r_astc.format, UtexFormat::Rgba8);
    assert!(
        eac_r_astc
            .blocks()
            .chunks_exact(4)
            .all(|px| (184..=200).contains(&px[0]) && px[1] == 0 && px[2] == 0 && px[3] == 255),
        "ExplicitEacR (ASTC pass) must emit [R, 0, 0, 255] Rgba8 pixels, got {:?}",
        &eac_r_astc.blocks()[0..4]
    );
    assert_uncompressed(&idx_astc, &src_astc, 15);
    assert_uncompressed(&idx_astc, &src_astc, 16);
    assert_eq!(
        read_utex(&idx_astc, &src_astc, 17).format,
        UtexFormat::Astc6x6
    );
    assert_uncompressed(&idx_astc, &src_astc, 18);

    // Pass B: Switch `ProjectSettings/ProjectSettings.asset` to ETC2 (`02000000`) in-place
    //         and re-run against the SAME incremental cache dir!
    write_project_settings("02000000"); // ETC2
    let (idx_etc2, src_etc2) = run_pass();
    // Cache must invalidate cleanly: default albedo switches from Astc6x6 to Etc2Rgb8!
    assert_eq!(
        read_utex(&idx_etc2, &src_etc2, 17).format,
        UtexFormat::Etc2Rgb8,
        "ProjectSettings.asset switch 03000000 -> 02000000 must invalidate android-tex-cache"
    );
    // isReadable: 1 + textureCompression: 1 compresses to Etc2Rgb8 under ETC2 project too.
    let readable_etc2 = read_utex(&idx_etc2, &src_etc2, 7);
    assert_eq!(readable_etc2.format, UtexFormat::Etc2Rgb8);
    let readable_etc2_px = unbound_bundle::utex::decode_to_rgba8(
        readable_etc2.format,
        readable_etc2.width,
        readable_etc2.height,
        readable_etc2.blocks(),
    )
    .unwrap();
    assert!(
        (i32::from(readable_etc2_px[0]) - 180).abs() <= 8
            && (i32::from(readable_etc2_px[1]) - 120).abs() <= 8
            && (i32::from(readable_etc2_px[2]) - 60).abs() <= 8
            && readable_etc2_px[3] >= 250,
        "compressed isReadable ETC2 texture must decode cleanly, got {:?}",
        &readable_etc2_px[0..4]
    );
    // SingleChannel Red & Alpha must stay lossless uncompressed Rgba8 under ETC2 (never ETC2)
    // with Unity's single-channel swizzle applied (`[R, 0, 0, 255]` and `[0, 0, 0, A]`).
    let sc_red_etc2 = read_utex(&idx_etc2, &src_etc2, 8);
    assert_eq!(sc_red_etc2.format, UtexFormat::Rgba8);
    assert!(
        sc_red_etc2
            .blocks()
            .chunks_exact(4)
            .all(|px| px == [210, 0, 0, 255]),
        "SingleChannel Red (ETC2 fallback) must emit [210, 0, 0, 255], got {:?}",
        &sc_red_etc2.blocks()[0..4]
    );
    let sc_alpha_etc2 = read_utex(&idx_etc2, &src_etc2, 9);
    assert_eq!(sc_alpha_etc2.format, UtexFormat::Rgba8);
    assert!(
        sc_alpha_etc2
            .blocks()
            .chunks_exact(4)
            .all(|px| px == [0, 0, 0, 175]),
        "SingleChannel Alpha (ETC2 fallback) must emit [0, 0, 0, 175], got {:?}",
        &sc_alpha_etc2.blocks()[0..4]
    );
    // Cookie, unsupported EAC_R, mipmapped NPOT, and legacy unversioned stay uncompressed.
    assert_uncompressed(&idx_etc2, &src_etc2, 10);
    let eac_r_etc2 = read_utex(&idx_etc2, &src_etc2, 14);
    assert_eq!(eac_r_etc2.format, UtexFormat::Rgba8);
    assert!(
        eac_r_etc2
            .blocks()
            .chunks_exact(4)
            .all(|px| (184..=200).contains(&px[0]) && px[1] == 0 && px[2] == 0 && px[3] == 255),
        "ExplicitEacR (ETC2 pass) must emit [R, 0, 0, 255] Rgba8 pixels, got {:?}",
        &eac_r_etc2.blocks()[0..4]
    );
    assert_uncompressed(&idx_etc2, &src_etc2, 15);
    assert_uncompressed(&idx_etc2, &src_etc2, 16);
    assert_uncompressed(&idx_etc2, &src_etc2, 18);

    // Pass C: Switch back to ASTC (`03000000`) -> cache restores Astc6x6 cleanly!
    write_project_settings("03000000");
    let (idx_back, src_back) = run_pass();
    assert_eq!(
        read_utex(&idx_back, &src_back, 17).format,
        UtexFormat::Astc6x6
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn compress_android_textures_strips_bloated_png_metadata_and_preserves_streaming_assets() {
    let root = std::env::temp_dir().join(format!(
        "unbound_android_png_strip_test_{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets/StreamingAssets")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectSettings.asset"),
        "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
    )
    .unwrap();
    fs::write(
        root.join("Packages/manifest.json"),
        r#"{"dependencies":{}}"#,
    )
    .unwrap();

    let make_bloated_png = |w: u32, h: u32, xmp_len: usize| -> Vec<u8> {
        use image::codecs::png::PngEncoder;
        use image::{ColorType, ImageEncoder};

        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[
                    ((x * 7 + y * 5) & 0xff) as u8,
                    ((255u32.saturating_sub(y * 3)) & 0xff) as u8,
                    ((40 + x * 3 + y * 2) & 0xff) as u8,
                    200,
                ]);
            }
        }
        let mut clean = Vec::new();
        PngEncoder::new(&mut clean)
            .write_image(&rgba, w, h, ColorType::Rgba8.into())
            .unwrap();

        // Inject an `iTXt` XMP chunk immediately after `IHDR`.
        let ihdr_len = u32::from_be_bytes(clean[8..12].try_into().unwrap()) as usize;
        let ihdr_end = 8 + 8 + ihdr_len + 4;
        let mut xmp = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        xmp.resize(xmp_len, b'A');
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in b"iTXt".iter().chain(xmp.iter()) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if (crc & 1) != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        crc = !crc;

        let mut out = Vec::with_capacity(clean.len() + 12 + xmp.len());
        out.extend_from_slice(&clean[..ihdr_end]);
        out.extend_from_slice(&(xmp.len() as u32).to_be_bytes());
        out.extend_from_slice(b"iTXt");
        out.extend_from_slice(&xmp);
        out.extend_from_slice(&crc.to_be_bytes());
        out.extend_from_slice(&clean[ihdr_end..]);
        out
    };

    // 1) Non-block-compressible 1x37 UI gradient strip with 1.1 MB XMP metadata.
    let strip_bytes = make_bloated_png(1, 37, 1_135_000);
    assert!(strip_bytes.len() > 1_100_000);
    let strip_path = root.join("Assets/GradientStrip.png");
    fs::write(&strip_path, &strip_bytes).unwrap();
    fs::write(
        root.join("Assets/GradientStrip.png.meta"),
        "fileFormatVersion: 2\nguid: 41414141414141414141414141414101\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  sRGBTexture: 1\n",
    )
    .unwrap();

    // 2) 64x64 uncompressed (`textureCompression: 0`) isReadable PNG with 1.1 MB XMP metadata:
    //    stripping brings it well below the 256 KiB large-raw threshold so it stays a tiny
    //    clean PNG instead of inflating.
    let readable_bytes = make_bloated_png(64, 64, 1_135_000);
    let readable_path = root.join("Assets/ReadableIcon.png");
    fs::write(&readable_path, &readable_bytes).unwrap();
    fs::write(
        root.join("Assets/ReadableIcon.png.meta"),
        "fileFormatVersion: 2\nguid: 41414141414141414141414141414102\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    textureCompression: 0\n",
    )
    .unwrap();

    // 3) Control: StreamingAssets PNG with 1.1 MB XMP metadata MUST NOT be stripped.
    let sa_path = root.join("Assets/StreamingAssets/RawStrip.png");
    fs::write(&sa_path, &strip_bytes).unwrap();

    // 4) Unindexed (meta-less) PNG outside StreamingAssets MUST also be stripped.
    let unindexed_path = root.join("Assets/UnindexedStrip.png");
    fs::write(&unindexed_path, &strip_bytes).unwrap();

    // 5) Malformed/truncated PNG MUST stay untouched without error or panic.
    let malformed_path = root.join("Assets/Truncated.png");
    fs::write(&malformed_path, &strip_bytes[..strip_bytes.len() - 20]).unwrap();
    fs::write(
        root.join("Assets/Truncated.png.meta"),
        "fileFormatVersion: 2\nguid: 41414141414141414141414141414105\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  sRGBTexture: 1\n",
    )
    .unwrap();

    let project = Project::open_with_options(
        &root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();

    let make_tex_entry = |guid: &str, unity_path: &str, readable: bool| PackedAssetEntry {
        guid: guid.into(),
        unity_path: unity_path.into(),
        pack_path: format!("assets/{unity_path}"),
        kind: "texture".into(),
        main_file_id: 0,
        main_name: None,
        shader_name: None,
        texture: Some(PackedTextureMeta {
            srgb: true,
            filter_mode: 1,
            wrap_u: 0,
            wrap_v: 0,
            wrap_w: 0,
            aniso_level: 1,
            readable,
            alpha_is_transparency: false,
            is_cubemap: false,
            mipmaps: false,
            usage_mode: 0,
            ignore_mipmap_limit: false,
            sprites: Vec::new(),
            secondary_textures: Vec::new(),
        }),
        audio: None,
    };

    let run_once = || -> (Vec<PackedAssetEntry>, BTreeMap<String, PathBuf>) {
        let mut packed_assets = vec![
            "assets/Assets/GradientStrip.png".to_string(),
            "assets/Assets/ReadableIcon.png".to_string(),
            "assets/Assets/StreamingAssets/RawStrip.png".to_string(),
            "assets/Assets/UnindexedStrip.png".to_string(),
            "assets/Assets/Truncated.png".to_string(),
        ];
        let mut asset_index = vec![
            make_tex_entry(
                "41414141414141414141414141414101",
                "Assets/GradientStrip.png",
                false,
            ),
            make_tex_entry(
                "41414141414141414141414141414102",
                "Assets/ReadableIcon.png",
                true,
            ),
            make_tex_entry(
                "41414141414141414141414141414103",
                "Assets/StreamingAssets/RawStrip.png",
                false,
            ),
            make_tex_entry(
                "41414141414141414141414141414105",
                "Assets/Truncated.png",
                false,
            ),
        ];
        let mut sources = BTreeMap::new();
        sources.insert("assets/Assets/GradientStrip.png".into(), strip_path.clone());
        sources.insert(
            "assets/Assets/ReadableIcon.png".into(),
            readable_path.clone(),
        );
        sources.insert(
            "assets/Assets/StreamingAssets/RawStrip.png".into(),
            sa_path.clone(),
        );
        sources.insert(
            "assets/Assets/UnindexedStrip.png".into(),
            unindexed_path.clone(),
        );
        sources.insert("assets/Assets/Truncated.png".into(), malformed_path.clone());

        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            AndroidTextureCompression::Etc2,
        )
        .unwrap();
        (asset_index, sources)
    };

    let (index_1, sources_1) = run_once();

    // 1) 1x37 GradientStrip.png stays .png, shrinks from >1.1 MB to < 1 KB, and decodes bit-exact.
    assert_eq!(index_1[0].pack_path, "assets/Assets/GradientStrip.png");
    let stripped_1_path = &sources_1["assets/Assets/GradientStrip.png"];
    assert_ne!(stripped_1_path, &strip_path);
    let stripped_1_bytes = fs::read(stripped_1_path).unwrap();
    assert!(
        stripped_1_bytes.len() < 1024,
        "stripped 1x37 gradient must be < 1 KB, got {} bytes",
        stripped_1_bytes.len()
    );
    assert_eq!(
        strip_bytes.len() - stripped_1_bytes.len(),
        12 + 1_135_000,
        "must strip exactly the 1,135,000-byte iTXt chunk + 12-byte framing"
    );
    assert_eq!(
        image::load_from_memory(&strip_bytes)
            .unwrap()
            .to_rgba8()
            .as_raw(),
        image::load_from_memory(&stripped_1_bytes)
            .unwrap()
            .to_rgba8()
            .as_raw()
    );

    // 2) 64x64 isReadable PNG stays .png and strips the full 1.1 MB XMP chunk (bit-exact).
    assert_eq!(index_1[1].pack_path, "assets/Assets/ReadableIcon.png");
    let stripped_2_bytes = fs::read(&sources_1["assets/Assets/ReadableIcon.png"]).unwrap();
    assert!(
        stripped_2_bytes.len() < 16 * 1024,
        "stripped 64x64 isReadable PNG must be < 16 KB, got {} bytes",
        stripped_2_bytes.len()
    );
    assert_eq!(
        readable_bytes.len() - stripped_2_bytes.len(),
        12 + 1_135_000,
        "must strip exactly the 1,135,000-byte iTXt chunk + 12-byte framing"
    );
    assert_eq!(
        image::load_from_memory(&readable_bytes)
            .unwrap()
            .to_rgba8()
            .as_raw(),
        image::load_from_memory(&stripped_2_bytes)
            .unwrap()
            .to_rgba8()
            .as_raw()
    );

    // 3) Control: StreamingAssets PNG stays completely untouched.
    assert_eq!(
        sources_1["assets/Assets/StreamingAssets/RawStrip.png"],
        sa_path
    );
    assert_eq!(fs::read(&sa_path).unwrap().len(), strip_bytes.len());

    // 4) Unindexed PNG outside StreamingAssets was stripped too.
    let stripped_unindexed = fs::read(&sources_1["assets/Assets/UnindexedStrip.png"]).unwrap();
    assert!(stripped_unindexed.len() < 1024);
    assert_eq!(stripped_unindexed, stripped_1_bytes);

    // 5) Malformed/truncated PNG stayed untouched.
    assert_eq!(sources_1["assets/Assets/Truncated.png"], malformed_path);

    // Repeat run hits cached stripped PNG without rewriting it.
    let mtime_1 = android_incremental::mtime_nanos(&fs::metadata(stripped_1_path).unwrap());
    let (_index_2, sources_2) = run_once();
    assert_eq!(
        &sources_2["assets/Assets/GradientStrip.png"],
        stripped_1_path
    );
    assert_eq!(
        android_incremental::mtime_nanos(&fs::metadata(stripped_1_path).unwrap()),
        mtime_1
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn compress_android_textures_npot_sprites_splash_and_explicit_overrides() {
    use unbound_assets::texture::TextureType;
    use unbound_bundle::utex::UtexFormat;

    // Unit-check selector contracts for aligned thin strips, explicit Android `.meta`
    // overrides, and NPOT compression formats.
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::Etc2,
            4,
            256,
            true,
            None,
            1,
            TextureType::Sprite
        ),
        Some(UtexFormat::Etc2Rgb8),
        "4x256 GPU-aligned thin strip (area 1024 >= 256) must select native Etc2Rgb8"
    );
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::Etc2,
            8,
            8,
            true,
            None,
            1,
            TextureType::Sprite
        ),
        None,
        "tiny 8x8 icon (area 64 < 256) must stay outside block compression"
    );
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::Etc2,
            64,
            64,
            false,
            Some(51), // explicit Android ASTC_8x8
            1,
            TextureType::Sprite
        ),
        Some(UtexFormat::Astc8x8),
        "explicit Android ASTC_8x8 override must be honored in Etc2 mode when 8-aligned"
    );
    assert_eq!(
        select_android_block_format(
            AndroidTextureCompression::Etc2,
            1337,
            1789,
            true,
            None,
            1,
            TextureType::Sprite
        ),
        None,
        "select_android_block_format must remain strictly GPU-block-aligned"
    );
    assert_eq!(
        select_android_npot_block_format(
            AndroidTextureCompression::Etc2,
            1337,
            1789,
            true,
            None,
            1,
            TextureType::Sprite
        ),
        Some(UtexFormat::Etc2Rgb8)
    );
    assert_eq!(
        select_android_npot_block_format(
            AndroidTextureCompression::Etc2,
            301,
            151,
            false,
            None,
            1,
            TextureType::Sprite
        ),
        Some(UtexFormat::Etc2Rgba8)
    );
    assert_eq!(
        select_android_npot_block_format(
            AndroidTextureCompression::Etc2,
            301,
            151,
            false,
            Some(50), // explicit Android ASTC_6x6
            1,
            TextureType::Sprite
        ),
        Some(UtexFormat::Astc6x6)
    );
    assert_eq!(
        select_android_npot_block_format(
            AndroidTextureCompression::AstcAuto,
            301,
            151,
            false,
            None,
            1,
            TextureType::Sprite
        ),
        Some(UtexFormat::Astc6x6)
    );
    assert_eq!(
        select_android_npot_block_format(
            AndroidTextureCompression::AstcAuto,
            301,
            151,
            false,
            None,
            3, // Low quality
            TextureType::Sprite
        ),
        Some(UtexFormat::Astc8x8)
    );
    // Explicit CLI ASTC modes override `.meta` `explicit_format`, matching
    // `select_android_block_format` precedence.
    assert_eq!(
        select_android_npot_block_format(
            AndroidTextureCompression::Astc4x4,
            301,
            151,
            true,
            Some(45), // ETC2_RGB4 in .meta
            1,
            TextureType::Sprite
        ),
        Some(UtexFormat::Astc4x4)
    );
    assert_eq!(
        select_android_npot_block_format(
            AndroidTextureCompression::Astc6x6,
            301,
            151,
            true,
            Some(45),
            1,
            TextureType::Sprite
        ),
        Some(UtexFormat::Astc6x6)
    );
    assert_eq!(
        select_android_npot_block_format(
            AndroidTextureCompression::Astc8x8,
            301,
            151,
            true,
            Some(45),
            1,
            TextureType::Sprite
        ),
        Some(UtexFormat::Astc8x8)
    );
    // Zero-dimension guard on `compress_android_block_slice`.
    assert!(compress_android_block_slice(UtexFormat::Etc2Rgb8, &[], 0, 16, 50).is_none());
    assert!(compress_android_block_slice(UtexFormat::Etc2Rgb8, &[], 16, 0, 50).is_none());

    let root = std::env::temp_dir().join(format!(
        "unbound_android_npot_sprite_test_{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets/UI")).unwrap();
    fs::create_dir_all(root.join("Assets/StreamingAssets")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectSettings.asset"),
        "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
    )
    .unwrap();
    fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

    fn write_png(path: &Path, w: u32, h: u32, mut f: impl FnMut(u32, u32) -> [u8; 4]) {
        let mut img = image::RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put_pixel(x, y, image::Rgba(f(x, y)));
            }
        }
        img.save(path).unwrap();
    }
    let hash_px = |x: u32, y: u32, alpha: u8| -> [u8; 4] {
        let mut h = x
            .wrapping_mul(0x9e37_79b1)
            .wrapping_add(y.wrapping_mul(0x85eb_ca77));
        h ^= h >> 15;
        h = h.wrapping_mul(0x2c1b_3c6d);
        h ^= h >> 12;
        [
            ((x.wrapping_mul(3) + (h & 0x3f)) & 0xff) as u8,
            ((y.wrapping_mul(5) + ((h >> 8) & 0x3f)) & 0xff) as u8,
            (((x ^ y) + ((h >> 16) & 0x3f)) & 0xff) as u8,
            alpha,
        ]
    };

    // 1) Oversized (> 512 KiB) NPOT SplashScreen Sprite (`755x1013`, textureType=8,
    //    nPOTScale=0, textureCompression=1, isReadable=0) -> Etc2Rgb8 `.utex`, strictly smaller
    //    than BOTH raw PNG and lossless UTZ1(Rgba8)!
    let splash_path = root.join("Assets/UI/SplashScreen.png");
    write_png(&splash_path, 755, 1013, |x, y| hash_px(x, y, 255));
    let splash_png_len = fs::metadata(&splash_path).unwrap().len() as usize;
    assert!(
        splash_png_len > 512 * 1024,
        "SplashScreen fixture must exceed 512 KiB, got {splash_png_len} B"
    );
    fs::write(
        root.join("Assets/UI/SplashScreen.png.meta"),
        "fileFormatVersion: 2\nguid: 71000000000000000000000000000001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 100\n  nPOTScale: 0\n  isReadable: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    // 2) Detailed NPOT alpha UI Sprite (`301x151`, 9-slice border [12, 14, 16, 18], red left
    //    column and pure blue right column) -> Etc2Rgba8 `.utex`, strictly smaller than PNG,
    //    preserving exact dimensions, Sprite rect/PPU/border, and zero opposite-edge wrap bleed!
    let ui_panel_path = root.join("Assets/UI/DetailPanel.png");
    write_png(&ui_panel_path, 301, 151, |x, y| {
        if x < 4 {
            [250, 10, 10, 220]
        } else if x == 300 {
            [10, 10, 250, 200]
        } else {
            let a = if (x + y) % 7 == 0 { 160 } else { 245 };
            hash_px(x, y, a)
        }
    });
    let ui_panel_png_len = fs::metadata(&ui_panel_path).unwrap().len() as usize;
    fs::write(
        root.join("Assets/UI/DetailPanel.png.meta"),
        "fileFormatVersion: 2\nguid: 71000000000000000000000000000002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 100\n  spriteBorder: {x: 12, y: 14, z: 16, w: 18}\n  nPOTScale: 0\n  alphaIsTransparency: 1\n  isReadable: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    // 3) NPOT Sprite with explicit Android `ASTC_6x6` (50) override -> honors Astc6x6 even
    //    under default `AndroidTextureCompression::Etc2` mode!
    let astc_override_path = root.join("Assets/UI/OverrideAstc6x6.png");
    write_png(&astc_override_path, 251, 181, |x, y| hash_px(x, y, 210));
    let astc_png_len = fs::metadata(&astc_override_path).unwrap().len() as usize;
    fs::write(
        root.join("Assets/UI/OverrideAstc6x6.png.meta"),
        "fileFormatVersion: 2\nguid: 71000000000000000000000000000003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 50\n    textureCompression: 1\n",
    )
    .unwrap();

    // 4) GPU-aligned thin strip (`4x256`) -> native GPU Etc2Rgb8 `.utex`.
    let strip_path = root.join("Assets/UI/ThinBar.png");
    write_png(&strip_path, 4, 256, |x, y| {
        [(y & 0xff) as u8, (x * 60) as u8, 200, 255]
    });
    fs::write(
        root.join("Assets/UI/ThinBar.png.meta"),
        "fileFormatVersion: 2\nguid: 71000000000000000000000000000004\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  nPOTScale: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    // 5) Control: well-compressed smooth-gradient NPOT Sprite (`63x63`, Paeth + Best PNG < 1 KB)
    //    where PNG strictly beats `UTZ1(Etc2Rgba8)` must stay compact PNG (never bloats APK).
    let compact_grad_path = root.join("Assets/UI/CompactGradientBadge.png");
    {
        use image::codecs::png::{CompressionType, FilterType, PngEncoder};
        use image::{ColorType, ImageEncoder};
        let mut raw = Vec::with_capacity(63 * 63 * 4);
        for y in 0..63u32 {
            for x in 0..63u32 {
                raw.extend_from_slice(&[
                    (x * 4) as u8,
                    (y * 4) as u8,
                    ((x + y) * 2) as u8,
                    (128 + x * 2) as u8,
                ]);
            }
        }
        let mut png_bytes = Vec::new();
        PngEncoder::new_with_quality(&mut png_bytes, CompressionType::Best, FilterType::Paeth)
            .write_image(&raw, 63, 63, ColorType::Rgba8.into())
            .unwrap();
        assert!(
            png_bytes.len() < 1024,
            "Paeth+Best smooth gradient control PNG must be < 1 KB, got {} B",
            png_bytes.len()
        );
        fs::write(&compact_grad_path, &png_bytes).unwrap();
    }
    fs::write(
        root.join("Assets/UI/CompactGradientBadge.png.meta"),
        "fileFormatVersion: 2\nguid: 71000000000000000000000000000005\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  nPOTScale: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
    )
    .unwrap();

    // 6) Oversized (> 512 KiB) truly uncompressed (`textureCompression: 0`) RGBA8 Preview PNG:
    //    must NEVER ship as >= 512 KiB raw PNG outside StreamingAssets!
    let preview_uncomp_path = root.join("Assets/UI/PreviewWindow.png");
    write_png(&preview_uncomp_path, 620, 410, |x, y| {
        let mut px = hash_px(
            x,
            y,
            ((x.wrapping_mul(17) ^ y.wrapping_mul(31)) & 0xff) as u8,
        );
        px[0] ^= ((x * 13) & 0xff) as u8;
        px[1] ^= ((y * 29) & 0xff) as u8;
        px[2] ^= (((x + y) * 7) & 0xff) as u8;
        px
    });
    let preview_png_len = fs::metadata(&preview_uncomp_path).unwrap().len() as usize;
    assert!(
        preview_png_len > 512 * 1024,
        "PreviewWindow uncompressed fixture must exceed 512 KiB, got {preview_png_len} B"
    );
    fs::write(
        root.join("Assets/UI/PreviewWindow.png.meta"),
        "fileFormatVersion: 2\nguid: 71000000000000000000000000000006\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  nPOTScale: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: 0\n",
    )
    .unwrap();

    // 7) Control: oversized PNG inside StreamingAssets stays completely untouched.
    let sa_splash_path = root.join("Assets/StreamingAssets/RawSplash.png");
    fs::copy(&splash_path, &sa_splash_path).unwrap();

    // 8) Oversized (>= 512 KiB) uncompressed opaque PNG WITHOUT vs WITH an `iCCP` chunk:
    //    Fast-encoded RGBA8 PNG of an opaque image shrinks cleanly < 512 KiB when re-encoded
    //    as optimal RGB8 PNG (item 8a), whereas the identical PNG carrying an `iCCP` profile
    //    must NOT be losslessly re-encoded (item 8b falls back to lossless `Rgba8` `.utex`
    //    instead of silently dropping the ICC profile).
    let opaque_reencode_path = root.join("Assets/UI/UncompOpaqueClean.png");
    let opaque_iccp_path = root.join("Assets/UI/UncompOpaqueIccp.png");
    {
        use image::codecs::png::{CompressionType, FilterType, PngEncoder};
        use image::{ColorType, ImageEncoder};
        let (ow, oh) = (560u32, 340u32);
        let mut raw = Vec::with_capacity((ow * oh * 4) as usize);
        for y in 0..oh {
            for x in 0..ow {
                let px = hash_px(x, y, 255);
                raw.extend_from_slice(&[px[0] & 0xFC, px[1] & 0xFC, px[2] & 0xFC, 255]);
            }
        }
        let mut fast_png = Vec::new();
        PngEncoder::new_with_quality(&mut fast_png, CompressionType::Fast, FilterType::NoFilter)
            .write_image(&raw, ow, oh, ColorType::Rgba8.into())
            .unwrap();
        assert!(
            fast_png.len() > 512 * 1024,
            "Fast-encoded opaque uncompressed fixture must exceed 512 KiB, got {} B",
            fast_png.len()
        );
        fs::write(&opaque_reencode_path, &fast_png).unwrap();

        // Inject a valid `iCCP` chunk right after `IHDR` (offset 8 + 25 = 33).
        let iccp_data = b"TestICC\0\0\x78\x9c\x03\x00\x00\x00\x00\x01";
        let mut iccp_chunk = Vec::with_capacity(12 + iccp_data.len());
        iccp_chunk.extend_from_slice(&(iccp_data.len() as u32).to_be_bytes());
        iccp_chunk.extend_from_slice(b"iCCP");
        iccp_chunk.extend_from_slice(iccp_data);
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in &iccp_chunk[4..] {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if (crc & 1) != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        iccp_chunk.extend_from_slice(&(!crc).to_be_bytes());
        let mut with_iccp = Vec::with_capacity(fast_png.len() + iccp_chunk.len());
        with_iccp.extend_from_slice(&fast_png[..33]);
        with_iccp.extend_from_slice(&iccp_chunk);
        with_iccp.extend_from_slice(&fast_png[33..]);
        assert!(crate::png_strip::has_color_profile_or_apng_chunk(
            &with_iccp
        ));
        fs::write(&opaque_iccp_path, &with_iccp).unwrap();
    }
    let uncomp_meta = |guid: &str| {
        format!(
            "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  nPOTScale: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: 0\n"
        )
    };
    fs::write(
        root.join("Assets/UI/UncompOpaqueClean.png.meta"),
        uncomp_meta("71000000000000000000000000000008"),
    )
    .unwrap();
    fs::write(
        root.join("Assets/UI/UncompOpaqueIccp.png.meta"),
        uncomp_meta("71000000000000000000000000000009"),
    )
    .unwrap();

    let project = Project::open_with_options(
        &root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    let lighting = project.settings.lighting_encodings("Android");

    let fixtures = [
        (
            "71000000000000000000000000000001",
            "Assets/UI/SplashScreen.png",
            &splash_path,
        ),
        (
            "71000000000000000000000000000002",
            "Assets/UI/DetailPanel.png",
            &ui_panel_path,
        ),
        (
            "71000000000000000000000000000003",
            "Assets/UI/OverrideAstc6x6.png",
            &astc_override_path,
        ),
        (
            "71000000000000000000000000000004",
            "Assets/UI/ThinBar.png",
            &strip_path,
        ),
        (
            "71000000000000000000000000000005",
            "Assets/UI/CompactGradientBadge.png",
            &compact_grad_path,
        ),
        (
            "71000000000000000000000000000006",
            "Assets/UI/PreviewWindow.png",
            &preview_uncomp_path,
        ),
        (
            "71000000000000000000000000000007",
            "Assets/StreamingAssets/RawSplash.png",
            &sa_splash_path,
        ),
        (
            "71000000000000000000000000000008",
            "Assets/UI/UncompOpaqueClean.png",
            &opaque_reencode_path,
        ),
        (
            "71000000000000000000000000000009",
            "Assets/UI/UncompOpaqueIccp.png",
            &opaque_iccp_path,
        ),
    ];
    let mut packed_assets = Vec::new();
    let mut asset_index = Vec::new();
    let mut sources = BTreeMap::new();
    for (guid, upath, src) in fixtures {
        let ppath = format!("assets/{upath}");
        packed_assets.push(ppath.clone());
        sources.insert(ppath.clone(), src.clone());
        asset_index.push(PackedAssetEntry {
            guid: guid.into(),
            unity_path: upath.into(),
            pack_path: ppath,
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: parse_packed_texture_meta(src, lighting),
            audio: None,
        });
    }

    compress_android_textures_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut sources,
        AndroidTextureCompression::Etc2,
    )
    .unwrap();

    // 1) SplashScreen -> NPOT Etc2Rgb8 `.utex` at exact 755x1013, dramatically smaller than PNG.
    assert_eq!(
        asset_index[0].pack_path,
        "assets/Assets/UI/SplashScreen.png.utex"
    );
    let splash_utex = fs::read(&sources["assets/Assets/UI/SplashScreen.png.utex"]).unwrap();
    let splash_dec = unbound_bundle::utex::decode(&splash_utex).unwrap();
    assert_eq!((splash_dec.width, splash_dec.height), (755, 1013));
    assert_eq!(splash_dec.format, UtexFormat::Etc2Rgb8);
    let splash_deflated = deflate_size_for_apk(&splash_utex);
    assert!(
        splash_deflated * 100 < splash_png_len * 45,
        "NPOT Etc2Rgb8 SplashScreen must shrink PNG by >55% in APK ({splash_deflated} vs {splash_png_len})"
    );
    // Verify Sprite metadata matches exact logical dimensions (no UV/PPU drift).
    let splash_sprite = &asset_index[0].texture.as_ref().unwrap().sprites[0];
    assert_eq!(splash_sprite.rect, [0.0, 0.0, 755.0, 1013.0]);
    assert!((splash_sprite.pixels_per_unit - 100.0).abs() < 1e-3);

    // 2) DetailPanel -> NPOT Etc2Rgba8 `.utex` at exact 301x151, preserving 9-slice border,
    //    shrinking PNG, and clamping rightmost edge to pure blue (zero red wrap bleed).
    assert_eq!(
        asset_index[1].pack_path,
        "assets/Assets/UI/DetailPanel.png.utex"
    );
    let panel_utex = fs::read(&sources["assets/Assets/UI/DetailPanel.png.utex"]).unwrap();
    let panel_dec = unbound_bundle::utex::decode(&panel_utex).unwrap();
    assert_eq!((panel_dec.width, panel_dec.height), (301, 151));
    assert_eq!(panel_dec.format, UtexFormat::Etc2Rgba8);
    let panel_deflated = deflate_size_for_apk(&panel_utex);
    assert!(
        panel_deflated < ui_panel_png_len,
        "NPOT Etc2Rgba8 DetailPanel must shrink PNG in APK ({panel_deflated} vs {ui_panel_png_len})"
    );
    let panel_rgba = unbound_bundle::utex::decode_to_rgba8(
        panel_dec.format,
        panel_dec.width,
        panel_dec.height,
        panel_dec.blocks(),
    )
    .unwrap();
    let right_edge_px = &panel_rgba[(75 * 301 + 300) * 4..][..4];
    assert!(
        right_edge_px[0] < 20
            && right_edge_px[2] > 230
            && (right_edge_px[3] as i32 - 200).abs() <= 10,
        "NPOT DetailPanel right edge must stay pure blue (no opposite-edge red bleed): {right_edge_px:?}"
    );
    let panel_sprite = &asset_index[1].texture.as_ref().unwrap().sprites[0];
    assert_eq!(panel_sprite.rect, [0.0, 0.0, 301.0, 151.0]);
    assert_eq!(panel_sprite.border, [12.0, 14.0, 16.0, 18.0]);
    assert!((panel_sprite.pixels_per_unit - 100.0).abs() < 1e-3);

    // 3) OverrideAstc6x6 -> NPOT Astc6x6 `.utex`, honoring explicit Android `.meta` override.
    assert_eq!(
        asset_index[2].pack_path,
        "assets/Assets/UI/OverrideAstc6x6.png.utex"
    );
    let astc_utex = fs::read(&sources["assets/Assets/UI/OverrideAstc6x6.png.utex"]).unwrap();
    let astc_dec = unbound_bundle::utex::decode(&astc_utex).unwrap();
    assert_eq!((astc_dec.width, astc_dec.height), (251, 181));
    assert_eq!(astc_dec.format, UtexFormat::Astc6x6);
    let astc_deflated = deflate_size_for_apk(&astc_utex);
    assert!(
        astc_deflated * 100 < astc_png_len * 35,
        "NPOT Astc6x6 override must shrink PNG by >65% in APK ({astc_deflated} vs {astc_png_len})"
    );

    // 4) ThinBar (4x256) -> GPU-aligned Etc2Rgb8 `.utex`.
    assert_eq!(
        asset_index[3].pack_path,
        "assets/Assets/UI/ThinBar.png.utex"
    );
    let strip_dec = unbound_bundle::utex::decode(
        &fs::read(&sources["assets/Assets/UI/ThinBar.png.utex"]).unwrap(),
    )
    .unwrap();
    assert_eq!((strip_dec.width, strip_dec.height), (4, 256));
    assert_eq!(strip_dec.format, UtexFormat::Etc2Rgb8);

    // 5) CompactGradientBadge (63x63 smooth gradient where PNG < `.utex`) stays compact PNG (never bloats APK).
    assert_eq!(
        asset_index[4].pack_path,
        "assets/Assets/UI/CompactGradientBadge.png"
    );

    // 6) Oversized uncompressed PreviewWindow (> 512 KiB) -> lossless Rgba8 `.utex` (never >512 KiB raw PNG).
    assert_eq!(
        asset_index[5].pack_path,
        "assets/Assets/UI/PreviewWindow.png.utex"
    );
    let preview_dec = unbound_bundle::utex::decode(
        &fs::read(&sources["assets/Assets/UI/PreviewWindow.png.utex"]).unwrap(),
    )
    .unwrap();
    assert_eq!((preview_dec.width, preview_dec.height), (620, 410));
    assert_eq!(preview_dec.format, UtexFormat::Rgba8);

    // 7) Control: StreamingAssets raw PNG untouched.
    assert_eq!(
        sources["assets/Assets/StreamingAssets/RawSplash.png"],
        sa_splash_path
    );

    // 8a) Oversized opaque uncompressed PNG without ICC profile re-encodes losslessly < 512 KiB.
    assert_eq!(
        asset_index[7].pack_path,
        "assets/Assets/UI/UncompOpaqueClean.png"
    );
    let clean_opt = fs::read(&sources["assets/Assets/UI/UncompOpaqueClean.png"]).unwrap();
    assert!(
        clean_opt.len() < 512 * 1024,
        "clean opaque uncompressed PNG must re-encode strictly < 512 KiB, got {} B",
        clean_opt.len()
    );
    let clean_before = image::open(&opaque_reencode_path).unwrap().to_rgba8();
    let clean_after = image::load_from_memory(&clean_opt).unwrap().to_rgba8();
    assert_eq!(clean_before.as_raw(), clean_after.as_raw());

    // 8b) Identical PNG carrying an `iCCP` chunk must NOT be losslessly re-encoded (falls back
    //     to lossless Rgba8 `.utex` rather than silently stripping the ICC profile).
    assert_eq!(
        asset_index[8].pack_path,
        "assets/Assets/UI/UncompOpaqueIccp.png.utex"
    );
    let iccp_dec = unbound_bundle::utex::decode(
        &fs::read(&sources["assets/Assets/UI/UncompOpaqueIccp.png.utex"]).unwrap(),
    )
    .unwrap();
    assert_eq!((iccp_dec.width, iccp_dec.height), (560, 340));
    assert_eq!(iccp_dec.format, UtexFormat::Rgba8);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn android_2d_textures_emit_full_mip_chains_for_etc2_astc_rgba8_and_respect_controls() {
    use unbound_bundle::utex::{UTEX_FORMAT_VERSION, UtexDimension, UtexFormat};

    let root = std::env::temp_dir().join(format!(
        "unbound_android_2d_mipmaps_{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets/Textures")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

    let write_project_settings = |android_fmt_hex: &str| {
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: MipmapParity\n  m_BuildTargetDefaultTextureCompressionFormat:\n  - serializedVersion: 3\n    m_BuildTarget: Android\n    m_Formats: {android_fmt_hex}\n"
            ),
        )
        .unwrap();
    };

    let write_rgba_png =
        |rel: &str, w: u32, h: u32, mut pixel_fn: Box<dyn FnMut(u32, u32) -> [u8; 4]>| {
            let mut img = image::RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    img.put_pixel(x, y, image::Rgba(pixel_fn(x, y)));
                }
            }
            let path = root.join(rel);
            img.save(&path).unwrap();
            path
        };

    let mut fixtures: Vec<(&str, &str, PathBuf, String)> = Vec::new();
    let mut add = |guid: &'static str, rel: &'static str, path: PathBuf, meta: String| {
        fs::write(format!("{}.meta", path.display()), &meta).unwrap();
        fixtures.push((guid, rel, path, meta));
    };

    // (0) Rectangular POT 64x32 opaque albedo with enableMipMap: 1 -> 7 mips (64x32..1x1).
    let p = write_rgba_png(
        "Assets/Textures/TerrainSplat.png",
        64,
        32,
        Box::new(|x, y| {
            if ((x / 4) + (y / 4)) % 2 == 0 {
                [220, 180, 90, 255]
            } else {
                [60, 110, 40, 255]
            }
        }),
    );
    add(
        "50505050505050505050505050505001",
        "Assets/Textures/TerrainSplat.png",
        p,
        "fileFormatVersion: 2\nguid: 50505050505050505050505050505001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (1) Alpha 32x32 texture with enableMipMap: 1 -> 6 mips (32x32..1x1) under ETC2 RGBA8 / ASTC.
    let p = write_rgba_png(
        "Assets/Textures/FoliageAlpha.png",
        32,
        32,
        Box::new(|x, y| {
            let a = if (x + y) % 2 == 0 { 255 } else { 96 };
            [40, 180, 70, a]
        }),
    );
    add(
        "50505050505050505050505050505002",
        "Assets/Textures/FoliageAlpha.png",
        p,
        "fileFormatVersion: 2\nguid: 50505050505050505050505050505002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  alphaIsTransparency: 1\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (2) Uncompressed baked normal map (64x64, enableMipMap: 1, textureCompression: 0) -> Rgba8 .utex with 7 mips.
    let p = write_rgba_png(
        "Assets/Textures/TerrainNormalRaw.png",
        64,
        64,
        Box::new(|x, y| [((x * 4) & 255) as u8, ((y * 4) & 255) as u8, 255, 255]),
    );
    add(
        "50505050505050505050505050505003",
        "Assets/Textures/TerrainNormalRaw.png",
        p,
        "fileFormatVersion: 2\nguid: 50505050505050505050505050505003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 0\n"
            .into(),
    );

    // (3) Importer-routed 2D normal map with `bumpmap.flipGreenChannel: 1` (32x32,
    //     enableMipMap: 1) -> must enter `encode_via_importer`, invert green (~215), and emit
    //     the full 6-level mip chain.
    let p = write_rgba_png(
        "Assets/Textures/FlipGreenNormal.png",
        32,
        32,
        Box::new(|_, _| [128, 40, 255, 255]),
    );
    add(
        "50505050505050505050505050505004",
        "Assets/Textures/FlipGreenNormal.png",
        p,
        "fileFormatVersion: 2\nguid: 50505050505050505050505050505004\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  bumpmap:\n    flipGreenChannel: 1\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (4) sRGB checkerboard (16x16, uncompressed normal-like baked / oversized or ETC2 -> check linear-light mip 1 ~188).
    let p = write_rgba_png(
        "Assets/Textures/CheckerSrgb.png",
        16,
        16,
        Box::new(|x, y| {
            let c = if (x + y) % 2 == 0 { 0 } else { 255 };
            [c, c, c, 255]
        }),
    );
    add(
        "50505050505050505050505050505005",
        "Assets/Textures/CheckerSrgb.png",
        p,
        "fileFormatVersion: 2\nguid: 50505050505050505050505050505005\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (5) Linear checkerboard (16x16, sRGBTexture: 0) -> mip 1 ~128.
    let p = write_rgba_png(
        "Assets/Textures/CheckerLinear.png",
        16,
        16,
        Box::new(|x, y| {
            let c = if (x + y) % 2 == 0 { 0 } else { 255 };
            [c, c, c, 255]
        }),
    );
    add(
        "50505050505050505050505050505006",
        "Assets/Textures/CheckerLinear.png",
        p,
        "fileFormatVersion: 2\nguid: 50505050505050505050505050505006\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (6) Control: UI Sprite with enableMipMap: 0 (64x64) -> MUST remain mip_count == 1.
    let p = write_rgba_png(
        "Assets/Textures/UiSprite.png",
        64,
        64,
        Box::new(|x, y| [((x * 3) & 255) as u8, ((y * 5) & 255) as u8, 200, 255]),
    );
    add(
        "50505050505050505050505050505007",
        "Assets/Textures/UiSprite.png",
        p,
        "fileFormatVersion: 2\nguid: 50505050505050505050505050505007\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  spriteMode: 1\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (7) Mipmapped NPOT baked normal (48x30, nPOTScale: 0, enableMipMap: 1,
    //     textureCompression: 1) -> `android_npot_mipmap_blocks_compression` keeps it
    //     uncompressed `Rgba8` `.utex` with the full 6-level NPOT mip chain (48x30..1x1).
    let p = write_rgba_png(
        "Assets/Textures/NpotMipNormal.png",
        48,
        30,
        Box::new(|x, y| [((x * 5) & 255) as u8, ((y * 7) & 255) as u8, 255, 255]),
    );
    add(
        "50505050505050505050505050505008",
        "Assets/Textures/NpotMipNormal.png",
        p,
        "fileFormatVersion: 2\nguid: 50505050505050505050505050505008\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    // (8) Mipmapped NPOT regular PNG (48x30, nPOTScale: 0, enableMipMap: 1,
    //     textureCompression: 1) -> never block-compressed under ETC2 or ASTC; stays
    //     uncompressed PNG with `mipmaps: true` for runtime mip chain generation.
    let p = write_rgba_png(
        "Assets/Textures/NpotMipColor.png",
        48,
        30,
        Box::new(|x, y| [((x * 4) & 255) as u8, ((y * 8) & 255) as u8, 120, 255]),
    );
    add(
        "50505050505050505050505050505009",
        "Assets/Textures/NpotMipColor.png",
        p,
        "fileFormatVersion: 2\nguid: 50505050505050505050505050505009\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
            .into(),
    );

    let verify_full_chain = |utex: &unbound_bundle::utex::UtexImage, label: &str| {
        assert_eq!(utex.dimension, UtexDimension::Tex2D, "{label}");
        assert_eq!(utex.layer_count, 1, "{label}");
        let expected_mips = (32 - utex.width.max(utex.height).leading_zeros()) as u16;
        assert_eq!(
            utex.mip_count, expected_mips,
            "{label}: expected full mip chain {expected_mips} for {}x{}, got {}",
            utex.width, utex.height, utex.mip_count
        );
        assert_eq!(utex.mips.len(), usize::from(expected_mips), "{label}");
        let (mut ew, mut eh) = (utex.width, utex.height);
        for (lvl, mip) in utex.mips.iter().enumerate() {
            assert_eq!((mip.width, mip.height), (ew, eh), "{label} mip {lvl}");
            assert_eq!(
                mip.data.len(),
                utex.format.expected_byte_len(ew, eh),
                "{label} mip {lvl} ({ew}x{eh}) byte len"
            );
            ew = (ew / 2).max(1);
            eh = (eh / 2).max(1);
        }
    };

    let run_pass = |android_fmt_hex: &str| {
        write_project_settings(android_fmt_hex);
        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let lighting = project.settings.lighting_encodings("Android");
        let mut packed_assets = Vec::new();
        let mut asset_index = Vec::new();
        let mut sources = BTreeMap::new();
        for (guid, rel, path, _) in &fixtures {
            let ppath = format!("assets/{rel}");
            packed_assets.push(ppath.clone());
            sources.insert(ppath.clone(), path.clone());
            asset_index.push(PackedAssetEntry {
                guid: (*guid).into(),
                unity_path: (*rel).into(),
                pack_path: ppath,
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: parse_packed_texture_meta(path, lighting),
                audio: None,
            });
        }
        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            AndroidTextureCompression::Auto,
        )
        .unwrap();
        (asset_index, sources)
    };

    // Pass 1: ETC2 project default (`02000000`).
    let (idx_etc2, src_etc2) = run_pass("02000000");
    assert!(idx_etc2[0].texture.as_ref().unwrap().mipmaps);
    assert!(!idx_etc2[6].texture.as_ref().unwrap().mipmaps);

    let decode_at = |idx: &[PackedAssetEntry], src: &BTreeMap<String, PathBuf>, i: usize| {
        let entry = &idx[i];
        assert!(
            entry.pack_path.ends_with(".utex"),
            "case {i} ({}) expected .utex, got {}",
            entry.unity_path,
            entry.pack_path
        );
        unbound_bundle::utex::decode(&fs::read(&src[&entry.pack_path]).unwrap()).unwrap()
    };

    let etc2_splat = decode_at(&idx_etc2, &src_etc2, 0);
    assert_eq!(etc2_splat.format, UtexFormat::Etc2Rgb8);
    verify_full_chain(&etc2_splat, "ETC2 RGB8 TerrainSplat");

    let etc2_alpha = decode_at(&idx_etc2, &src_etc2, 1);
    assert_eq!(etc2_alpha.format, UtexFormat::Etc2Rgba8);
    verify_full_chain(&etc2_alpha, "ETC2 RGBA8 FoliageAlpha");

    let rgba8_normal = decode_at(&idx_etc2, &src_etc2, 2);
    assert_eq!(rgba8_normal.format, UtexFormat::Rgba8);
    verify_full_chain(&rgba8_normal, "RGBA8 TerrainNormalRaw");

    let flip_normal_etc2 = decode_at(&idx_etc2, &src_etc2, 3);
    assert_eq!(flip_normal_etc2.format, UtexFormat::Etc2Rgb8);
    verify_full_chain(&flip_normal_etc2, "Importer-routed ETC2 FlipGreenNormal");
    for lvl in 0..=1usize {
        let rgba = unbound_bundle::utex::decode_to_rgba8(
            flip_normal_etc2.format,
            flip_normal_etc2.mips[lvl].width,
            flip_normal_etc2.mips[lvl].height,
            &flip_normal_etc2.mips[lvl].data,
        )
        .unwrap();
        assert!(
            rgba[1] >= 180,
            "FlipGreenNormal ETC2 mip {lvl} green channel must be flipped from 40 -> ~215 via encode_via_importer, got {}",
            rgba[1]
        );
    }

    // Verify sRGB vs linear mip 1 downsampling difference (linear-light ~188 vs linear ~128).
    let checker_srgb = decode_at(&idx_etc2, &src_etc2, 4);
    verify_full_chain(&checker_srgb, "ETC2 CheckerSrgb");
    let srgb_mip1 = unbound_bundle::utex::decode_to_rgba8(
        checker_srgb.format,
        checker_srgb.mips[1].width,
        checker_srgb.mips[1].height,
        &checker_srgb.mips[1].data,
    )
    .unwrap();
    let checker_lin = decode_at(&idx_etc2, &src_etc2, 5);
    verify_full_chain(&checker_lin, "ETC2 CheckerLinear");
    let lin_mip1 = unbound_bundle::utex::decode_to_rgba8(
        checker_lin.format,
        checker_lin.mips[1].width,
        checker_lin.mips[1].height,
        &checker_lin.mips[1].data,
    )
    .unwrap();
    assert!(
        (180..=196).contains(&srgb_mip1[0]),
        "sRGB checkerboard mip1 should average in linear light (~188), got {}",
        srgb_mip1[0]
    );
    assert!(
        (120..=136).contains(&lin_mip1[0]),
        "linear checkerboard mip1 should average in linear bytes (~128), got {}",
        lin_mip1[0]
    );

    // Control: UI Sprite with enableMipMap: 0 stays single-mip.
    let ui_sprite_etc2 = decode_at(&idx_etc2, &src_etc2, 6);
    assert_eq!(ui_sprite_etc2.format, UtexFormat::Etc2Rgb8);
    assert_eq!(ui_sprite_etc2.mip_count, 1);
    assert_eq!(ui_sprite_etc2.mips.len(), 1);

    // Mipmapped NPOT (48x30, nPOTScale: 0, enableMipMap: 1) MUST NOT be block-compressed.
    let npot_normal_etc2 = decode_at(&idx_etc2, &src_etc2, 7);
    assert_eq!(npot_normal_etc2.format, UtexFormat::Rgba8);
    verify_full_chain(&npot_normal_etc2, "ETC2-pass NPOT Rgba8 NpotMipNormal");
    assert!(
        !idx_etc2[8].pack_path.ends_with(".utex"),
        "NPOT mipmapped PNG must stay uncompressed under ETC2, got {}",
        idx_etc2[8].pack_path
    );
    assert!(idx_etc2[8].texture.as_ref().unwrap().mipmaps);

    // Pass 2: ASTC project default (`03000000`).
    let (idx_astc, src_astc) = run_pass("03000000");
    let astc_splat = decode_at(&idx_astc, &src_astc, 0);
    assert_eq!(astc_splat.format, UtexFormat::Astc6x6);
    verify_full_chain(&astc_splat, "ASTC 6x6 TerrainSplat");

    let astc_alpha = decode_at(&idx_astc, &src_astc, 1);
    assert_eq!(astc_alpha.format, UtexFormat::Astc6x6);
    verify_full_chain(&astc_alpha, "ASTC 6x6 FoliageAlpha");

    let astc_flip_normal = decode_at(&idx_astc, &src_astc, 3);
    assert_eq!(astc_flip_normal.format, UtexFormat::Astc6x6);
    verify_full_chain(&astc_flip_normal, "Importer-routed ASTC FlipGreenNormal");
    for lvl in 0..=1usize {
        let rgba = unbound_bundle::utex::decode_to_rgba8(
            astc_flip_normal.format,
            astc_flip_normal.mips[lvl].width,
            astc_flip_normal.mips[lvl].height,
            &astc_flip_normal.mips[lvl].data,
        )
        .unwrap();
        assert!(
            rgba[1] >= 180,
            "FlipGreenNormal ASTC mip {lvl} green channel must be flipped from 40 -> ~215 via encode_via_importer, got {}",
            rgba[1]
        );
    }

    let ui_sprite_astc = decode_at(&idx_astc, &src_astc, 6);
    assert_eq!(ui_sprite_astc.format, UtexFormat::Astc6x6);
    assert_eq!(ui_sprite_astc.mip_count, 1);

    let npot_normal_astc = decode_at(&idx_astc, &src_astc, 7);
    assert_eq!(npot_normal_astc.format, UtexFormat::Rgba8);
    verify_full_chain(&npot_normal_astc, "ASTC-pass NPOT Rgba8 NpotMipNormal");
    assert!(
        !idx_astc[8].pack_path.ends_with(".utex"),
        "NPOT mipmapped PNG must stay uncompressed under ASTC, got {}",
        idx_astc[8].pack_path
    );
    assert!(idx_astc[8].texture.as_ref().unwrap().mipmaps);

    // Cache invalidation check: v25 key differs from v26 key so stale single-mip entries
    // cannot be reused.
    let key_v25 = android_tex_cache_key(
        25,
        u32::from(UTEX_FORMAT_VERSION),
        unbound_assets::TextureImporter::VERSION,
        unbound_runtime::shader_declarations::ASSET_IMPORTERS_IDENTITY,
        "etc2",
        "png",
        &[1, 0, 0, 0, 0, 0, 1, 1, 1],
        2048,
        "deadbeef",
        fixtures[0].3.as_bytes(),
    );
    let key_v26 = android_tex_cache_key(
        26,
        u32::from(UTEX_FORMAT_VERSION),
        unbound_assets::TextureImporter::VERSION,
        unbound_runtime::shader_declarations::ASSET_IMPORTERS_IDENTITY,
        "etc2",
        "png",
        &[1, 0, 0, 0, 0, 0, 1, 1, 1],
        2048,
        "deadbeef",
        fixtures[0].3.as_bytes(),
    );
    assert_ne!(
        key_v25, key_v26,
        "cache version bump 25 -> 26 must invalidate prior single-mip .utex entries"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn compress_android_textures_honors_uncompressed_sprite_atlas_and_controls() {
    let root = std::env::temp_dir().join(format!(
        "unbound_android_atlas_uncompressed_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("Assets/Sprites/UI")).unwrap();
    fs::create_dir_all(root.join("Assets/Sprites/Late")).unwrap();
    fs::create_dir_all(root.join("Assets/Sprites/Override")).unwrap();
    fs::create_dir_all(root.join("Assets/Sprites/Other")).unwrap();
    fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    fs::create_dir_all(root.join("Packages")).unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        root.join("ProjectSettings/ProjectSettings.asset"),
        "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
    )
    .unwrap();
    fs::write(
        root.join("Packages/manifest.json"),
        r#"{"dependencies":{}}"#,
    )
    .unwrap();

    let write_folder_meta = |rel: &str, guid: &str| {
        fs::write(
            root.join(format!("{rel}.meta")),
            format!(
                "fileFormatVersion: 2\nguid: {guid}\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
            ),
        )
        .unwrap();
    };
    write_folder_meta("Assets/Sprites", "10000000000000000000000000000001");
    write_folder_meta("Assets/Sprites/UI", "20000000000000000000000000000002");
    write_folder_meta("Assets/Sprites/Late", "30000000000000000000000000000003");
    write_folder_meta(
        "Assets/Sprites/Override",
        "40000000000000000000000000000004",
    );
    write_folder_meta("Assets/Sprites/Other", "50000000000000000000000000000005");

    let make_tex = |rel: &str, guid: &str, texture_type: u32| {
        let mut img = image::RgbaImage::new(64, 64);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = if ((x as i32 - 32).pow(2) + (y as i32 - 32).pow(2)) < 400 {
                image::Rgba([255, 210, 40, 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            };
        }
        img.save(root.join(rel)).unwrap();
        fs::write(
            root.join(format!("{rel}.meta")),
            format!(
                "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  textureType: {texture_type}\n  mipmaps:\n    sRGBTexture: 1\n    enableMipMap: 0\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureFormat: -1\n    textureCompression: 1\n    compressionQuality: 50\n    overridden: 0\n"
            ),
        )
        .unwrap();
    };

    make_tex(
        "Assets/Sprites/UI/icon.png",
        "a1000000000000000000000000000001",
        8,
    );
    make_tex(
        "Assets/Sprites/Late/late.png",
        "a2000000000000000000000000000002",
        8,
    );
    make_tex(
        "Assets/Sprites/Override/over.png",
        "a3000000000000000000000000000003",
        8,
    );
    make_tex(
        "Assets/Sprites/Other/other.png",
        "a4000000000000000000000000000004",
        8,
    );
    make_tex(
        "Assets/Sprites/Other/direct.png",
        "a5000000000000000000000000000005",
        8,
    );
    // Non-Sprite (Default, textureType: 0) texture inside the folder-packed UI directory:
    // SpriteAtlas never packs non-Sprite textures, so it must still compress to ETC2 .utex.
    make_tex(
        "Assets/Sprites/UI/albedo_3d.png",
        "a6000000000000000000000000000006",
        0,
    );
    // Sprite packed via a compressed Master atlas + an uncompressed Variant atlas.
    make_tex(
        "Assets/Sprites/Other/variant_sprite.png",
        "a7000000000000000000000000000007",
        8,
    );

    // V1 Master (compressed) + Variant (uncompressed) pair.
    fs::write(
        root.join("Assets/Sprites/Master_Atlas.spriteatlas"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n  m_Name: Master_Atlas\n  m_EditorData:\n    textureSettings:\n      sRGB: 1\n      textureCompression: 1\n    platformSettings: []\n    bindAsDefault: 1\n    isAtlasV2: 0\n    packables:\n    - {fileID: 2800000, guid: a7000000000000000000000000000007, type: 3}\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Sprites/Master_Atlas.spriteatlas.meta"),
        "fileFormatVersion: 2\nguid: b5000000000000000000000000000005\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Sprites/Variant_Atlas.spriteatlas"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n  m_Name: Variant_Atlas\n  m_IsVariant: 1\n  m_MasterAtlas: {fileID: 4343727234628468602, guid: b5000000000000000000000000000005, type: 2}\n  m_EditorData:\n    textureSettings:\n      sRGB: 1\n      textureCompression: 0\n    platformSettings: []\n    bindAsDefault: 1\n    isAtlasV2: 0\n    packables: []\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Sprites/Variant_Atlas.spriteatlas.meta"),
        "fileFormatVersion: 2\nguid: b6000000000000000000000000000006\n",
    )
    .unwrap();

    // V1 build-included uncompressed atlas packing folder UI + direct texture direct.png.
    fs::write(
        root.join("Assets/Sprites/UI_Atlas.spriteatlas"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n  m_Name: UI_Atlas\n  m_EditorData:\n    textureSettings:\n      sRGB: 1\n      textureCompression: 0\n    platformSettings: []\n    bindAsDefault: 1\n    isAtlasV2: 0\n    packables:\n    - {fileID: 102900000, guid: 20000000000000000000000000000002, type: 3}\n    - {fileID: 2800000, guid: a5000000000000000000000000000005, type: 3}\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Sprites/UI_Atlas.spriteatlas.meta"),
        "fileFormatVersion: 2\nguid: b1000000000000000000000000000001\n",
    )
    .unwrap();

    // Control 1: bindAsDefault: 0 (not included in build) -> Late/late.png still compresses.
    fs::write(
        root.join("Assets/Sprites/Late_Atlas.spriteatlas"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n  m_Name: Late_Atlas\n  m_EditorData:\n    textureSettings:\n      sRGB: 1\n      textureCompression: 0\n    platformSettings: []\n    bindAsDefault: 0\n    isAtlasV2: 0\n    packables:\n    - {fileID: 102900000, guid: 30000000000000000000000000000003, type: 3}\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Sprites/Late_Atlas.spriteatlas.meta"),
        "fileFormatVersion: 2\nguid: b2000000000000000000000000000002\n",
    )
    .unwrap();

    // Control 2: default uncompressed, but explicit Android override enables compression -> compresses.
    fs::write(
        root.join("Assets/Sprites/Override_Atlas.spriteatlas"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n  m_Name: Override_Atlas\n  m_EditorData:\n    textureSettings:\n      sRGB: 1\n      textureCompression: 0\n    platformSettings:\n    - m_BuildTarget: Android\n      m_MaxTextureSize: 2048\n      m_TextureFormat: -1\n      m_TextureCompression: 1\n      m_CompressionQuality: 50\n      m_Overridden: 1\n    bindAsDefault: 1\n    isAtlasV2: 0\n    packables:\n    - {fileID: 102900000, guid: 40000000000000000000000000000004, type: 3}\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Sprites/Override_Atlas.spriteatlas.meta"),
        "fileFormatVersion: 2\nguid: b3000000000000000000000000000003\n",
    )
    .unwrap();

    let run_with_packer_mode = |packer_mode: i64| -> Vec<PackedAssetEntry> {
        fs::write(
            root.join("ProjectSettings/EditorSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!159 &1\nEditorSettings:\n  m_SpritePackerMode: {packer_mode}\n"
            ),
        )
        .unwrap();
        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let items = [
            (
                "a1000000000000000000000000000001",
                "Assets/Sprites/UI/icon.png",
            ),
            (
                "a2000000000000000000000000000002",
                "Assets/Sprites/Late/late.png",
            ),
            (
                "a3000000000000000000000000000003",
                "Assets/Sprites/Override/over.png",
            ),
            (
                "a4000000000000000000000000000004",
                "Assets/Sprites/Other/other.png",
            ),
            (
                "a5000000000000000000000000000005",
                "Assets/Sprites/Other/direct.png",
            ),
            (
                "a6000000000000000000000000000006",
                "Assets/Sprites/UI/albedo_3d.png",
            ),
            (
                "a7000000000000000000000000000007",
                "Assets/Sprites/Other/variant_sprite.png",
            ),
        ];
        let mut packed_assets: Vec<String> =
            items.iter().map(|(_, p)| format!("assets/{p}")).collect();
        let mut asset_index: Vec<PackedAssetEntry> = items
            .iter()
            .map(|(g, p)| PackedAssetEntry {
                guid: (*g).into(),
                unity_path: (*p).into(),
                pack_path: format!("assets/{p}"),
                kind: "texture".into(),
                main_file_id: 2800000,
                main_name: None,
                shader_name: None,
                texture: Some(PackedTextureMeta {
                    srgb: true,
                    filter_mode: 1,
                    wrap_u: 1,
                    wrap_v: 1,
                    wrap_w: 1,
                    aniso_level: 1,
                    readable: false,
                    alpha_is_transparency: true,
                    is_cubemap: false,
                    mipmaps: false,
                    usage_mode: 0,
                    ignore_mipmap_limit: false,
                    sprites: Vec::new(),
                    secondary_textures: Vec::new(),
                }),
                audio: None,
            })
            .collect();
        let mut staged = BTreeMap::new();
        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut staged,
            AndroidTextureCompression::Etc2,
        )
        .unwrap();
        asset_index
    };

    // Mode 3 (BuildTimeOnlyAtlas): UI/icon.png & Other/direct.png stay uncompressed (no .utex);
    // Late/late.png (bindAsDefault=0), Override/over.png (Android override=1), and Other/other.png compress to ETC2 .utex.
    let v1_index = run_with_packer_mode(3);
    assert!(
        !v1_index[0].pack_path.ends_with(".utex"),
        "folder-packed uncompressed UI sprite must not be ETC2-compressed: {}",
        v1_index[0].pack_path
    );
    assert!(
        !v1_index[4].pack_path.ends_with(".utex"),
        "directly packed uncompressed sprite must not be ETC2-compressed: {}",
        v1_index[4].pack_path
    );
    assert!(
        v1_index[1].pack_path.ends_with(".utex"),
        "bindAsDefault: 0 atlas must not disable ETC2 compression"
    );
    assert!(
        v1_index[2].pack_path.ends_with(".utex"),
        "Android platform override with textureCompression: 1 must still compress"
    );
    assert!(
        v1_index[3].pack_path.ends_with(".utex"),
        "unpacked sprite must still compress to ETC2 .utex"
    );
    assert!(
        v1_index[5].pack_path.ends_with(".utex"),
        "non-Sprite (textureType: 0) texture inside folder-packed UI atlas directory must still compress to ETC2 .utex: {}",
        v1_index[5].pack_path
    );
    assert!(
        !v1_index[6].pack_path.ends_with(".utex"),
        "Sprite packed via uncompressed Variant -> Master atlas must stay uncompressed: {}",
        v1_index[6].pack_path
    );

    // Control 3: Mode 0 (Disabled) ignores all atlases -> UI/icon.png compresses to ETC2 .utex.
    let disabled_index = run_with_packer_mode(0);
    assert!(
        disabled_index[0].pack_path.ends_with(".utex"),
        "disabled sprite packer mode must ignore SpriteAtlas uncompressed setting"
    );

    // Control 4: Sprite Atlas V2 (.spriteatlasv2 + .meta) under mode 6 (SpriteAtlasV2Build).
    fs::write(
        root.join("Assets/Sprites/Other_V2.spriteatlasv2"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!612988286 &1\nSpriteAtlasAsset:\n  m_IsVariant: 0\n  m_ImporterData:\n    packables:\n    - {fileID: 2800000, guid: a4000000000000000000000000000004, type: 3}\n",
    )
    .unwrap();
    fs::write(
        root.join("Assets/Sprites/Other_V2.spriteatlasv2.meta"),
        "fileFormatVersion: 2\nguid: b4000000000000000000000000000004\nSpriteAtlasImporter:\n  textureSettings:\n    sRGB: 1\n    textureCompression: 0\n  platformSettings: []\n  bindAsDefault: 1\n",
    )
    .unwrap();
    let v2_index = run_with_packer_mode(6);
    assert!(
        !v2_index[3].pack_path.ends_with(".utex"),
        "V2 build-included uncompressed atlas must keep packed sprite uncompressed: {}",
        v2_index[3].pack_path
    );

    let _ = fs::remove_dir_all(&root);
}
