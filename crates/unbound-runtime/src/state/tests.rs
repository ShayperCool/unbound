use super::*;

/// A bundle clip's key carries whether it is ambisonic (AudioClip's m_Ambisonic) to the
/// mixer; the bundle reader gets the key without the mark.
#[test]
fn bundle_audio_keys_carry_the_ambisonic_flag() {
    let plain = "bundle:7/CAB-x.resource:128:4096:0";
    assert_eq!(super::split_bundle_audio_key(plain), (plain, false));
    assert_eq!(
        super::split_bundle_audio_key(&format!("{plain}{}", super::BUNDLE_AMBISONIC_SUFFIX)),
        (plain, true)
    );
}

/// An importer override is set for a precompiled importer too (tests/projects/importselfload:
/// the Editor imports with the override its `.meta` sets).
#[test]
fn an_override_of_a_precompiled_importer_is_set() {
    let dir = std::env::temp_dir().join(format!("unbound-dll-override-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Art.png");
    std::fs::write(
        dir.join("Art.png.meta"),
        "fileFormatVersion: 2\nguid: 1\nimporterOverride:\n  nativeImporterType: 2089858483\nScriptedImporter:\n  script: {fileID: -1234567, guid: 0123456789abcdef0123456789abcdef, type: 3}\n",
    )
    .unwrap();
    let asset = unbound_project::assetdb::Asset {
        guid: Guid::parse("00000000000000000000000000000001").unwrap(),
        path: "Assets/Art.png".into(),
        file: file.clone(),
        is_folder: false,
        labels: vec![],
        importer: Some("ScriptedImporter".into()),
        bundle: Default::default(),
        execution_order: 0,
        info: Default::default(),
    };
    // Unbound does not run a precompiled importer as a scripted import of its own, yet the
    // override is set.
    assert!(unbound_assets::meta::scripted_importer_of(&file).is_none());
    assert!(super::importer_override_set(&asset));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A GUID-only `.meta` written again gets the section the Editor writes (the reference's
/// `labelled.*` files after their GUID and labels); the texture, audio and unknown kinds none.
#[test]
fn guid_only_metas_get_the_editors_section_where_measured() {
    let snapshots = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/scenesave/Reference/unity-6000.0.71f1/label-metas/snapshots");
    let context = unbound_assets::new_meta::MetaContext::default();
    for name in [
        "Notes.txt",
        "Data.json",
        "MatEdit.mat",
        "Thing.prefab",
        "Level.unity",
        "Folder",
        "Unlit.shader",
        "Style.uss",
        "Bouncy.physicMaterial",
        "Move.anim",
        "Basic.controller",
        "DataSaved.asset",
    ] {
        let file = std::path::Path::new("Assets/Labels").join(name);
        let kind =
            super::label_meta_importer(&file, name == "Folder").unwrap_or_else(|| panic!("{name}"));
        let written =
            std::fs::read_to_string(snapshots.join(format!("labelled.{name}.meta"))).unwrap();
        let expected: String = written
            .lines()
            .skip(2)
            .filter(|line| *line != "labels:" && !line.starts_with("- "))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(
            super::meta_section(kind, &file, &context),
            expected,
            "{name}"
        );
    }
    // A texture and a sound write their oldest settings (new_meta's
    // guid_only_sections_match_the_editor compares them with these snapshots).
    use unbound_assets::new_meta::NewImporter;
    for (name, kind) in [
        ("Tex.png", NewImporter::Texture),
        ("Beep.wav", NewImporter::Audio),
    ] {
        assert_eq!(
            super::label_meta_importer(std::path::Path::new(name), false),
            Some(kind),
            "{name}"
        );
    }
    for name in ["Other.xyz", "Model.fbx"] {
        assert!(
            super::label_meta_importer(std::path::Path::new(name), false).is_none(),
            "{name}"
        );
    }
}

/// A GUID-only texture's importer settings and written section are the oldest (a cube map's)
/// only where its import takes them: a 16x16 image, not a 153x100 one (whose cube map layout is
/// not measured), nor a streaming asset (DefaultImporter).
#[test]
fn guid_only_texture_sections_follow_the_import() {
    let dir = std::env::temp_dir().join(format!("unbound-guid-only-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let context = unbound_assets::new_meta::MetaContext {
        platforms: vec![],
        mode_2d: false,
    };
    let png = |name: &str, width, height| {
        let file = dir.join(name);
        let rgba = [1u8, 2, 3, 255].repeat((width * height) as usize);
        std::fs::write(
            &file,
            unbound_assets::png_writer::write(width, height, &rgba),
        )
        .unwrap();
        let bytes = std::fs::read(&file).unwrap();
        let cube = unbound_assets::texture::guid_only_cube_measured(&file, &bytes);
        (file, cube)
    };
    let (square, square_cube) = png("Square.png", 16, 16);
    let body =
        super::guid_only_body_of(&square, "TextureImporter", &context, || square_cube).unwrap();
    assert_eq!(body.get("textureShape").and_then(|v| v.as_str()), Some("2"));
    let section =
        super::label_section_of(&square, false, "TextureImporter", &context, || square_cube)
            .unwrap();
    assert!(section.starts_with("TextureImporter:\n") && section.contains("\n  textureShape: 2\n"));
    let (between, between_cube) = png("Between.png", 153, 100);
    assert!(
        super::guid_only_body_of(&between, "TextureImporter", &context, || between_cube).is_none()
    );
    assert_eq!(
        super::label_section_of(&between, false, "TextureImporter", &context, || {
            between_cube
        }),
        None
    );
    assert!(
        super::guid_only_body_of(&square, "DefaultImporter", &context, || square_cube).is_none()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The extension picks a file's ScriptedImporter, whatever its `.meta` names
/// (tests/projects/importerpick): the extension's, an override for it the `.meta` names, the
/// Editor's own the `.meta` names, none for a project's of another extension; before the
/// project's importers are known, the `.meta`'s.
#[test]
fn the_extension_picks_the_scripted_importer() {
    let foo = ("aaaa".to_string(), 11500000);
    let bar = ("bbbb".to_string(), 11500000);
    let tree = (unbound_assets::meta::BUILTIN_SCRIPT_GUID.to_string(), 12405);
    let gone = ("cccc".to_string(), 11500000);
    let registry = super::ScriptedExtensions {
        defaults: [
            ("foo".to_string(), foo.clone()),
            ("bar".to_string(), bar.clone()),
        ]
        .into(),
        keep_meta: ["dllext".to_string()].into(),
        rejected: ["both".to_string()].into(),
        loaded: ["aaaa".to_string(), "bbbb".to_string()].into(),
        ..Default::default()
    };
    let pick = |named: Option<&(String, i64)>, ext, overridden| {
        super::effective_of(Some(&registry), named.cloned(), ext, overridden)
    };
    assert_eq!(pick(Some(&bar), "foo", false), Some(foo.clone()));
    assert_eq!(pick(None, "FOO", false), Some(foo.clone()));
    assert_eq!(pick(Some(&foo), "qux", false), None);
    assert_eq!(pick(Some(&foo), "txt", false), None);
    // An extension two importers declare: its files get the native importer or the
    // DefaultImporter (Unity's RegisterScriptedImporters rejects both), whichever script the
    // `.meta` names, loaded or not; an override still keeps it.
    assert_eq!(pick(Some(&foo), "both", false), None);
    assert_eq!(pick(Some(&gone), "both", false), None);
    assert_eq!(pick(Some(&tree), "both", false), None);
    assert_eq!(pick(Some(&foo), "both", true), Some(foo.clone()));
    // A native extension a loaded importer declares is in no list: the native importer.
    assert_eq!(pick(Some(&foo), "json", false), None);
    // A plug-in's importer's (or a native) extension: the `.meta` decides.
    assert_eq!(pick(Some(&foo), "dllext", false), Some(foo.clone()));
    assert_eq!(pick(None, "dllext", false), None);
    // A project script that is no loaded ScriptedImporter keeps the `.meta`'s importer.
    assert_eq!(pick(Some(&gone), "qux", false), Some(gone.clone()));
    assert_eq!(pick(Some(&gone), "foo", false), Some(foo.clone()));
    // An importer override keeps the named importer (importselfload).
    assert_eq!(pick(Some(&bar), "foo", true), Some(bar.clone()));
    assert_eq!(pick(Some(&foo), "qux", true), Some(foo.clone()));
    assert_eq!(pick(Some(&tree), "st9", false), Some(tree.clone()));
    assert_eq!(
        super::effective_of(None, Some(foo.clone()), "qux", false),
        Some(foo.clone())
    );
}

/// An override's type hash names a loaded importer (any case); an unknown hash or none names
/// none (the `.meta`'s sections then decide).
#[test]
fn an_override_hash_names_a_loaded_importer() {
    let registry = super::ScriptedExtensions {
        overrides: [(
            "104ddd7902d5b6bcff8d6316c3d1f5bc".to_string(),
            (
                ("aaaa".to_string(), 11500000),
                ["aaaa".to_string(), "cccc".to_string()].into(),
            ),
        )]
        .into(),
        ..Default::default()
    };
    let over = Some(("aaaa".to_string(), 11500000));
    let hash = || Some("104DDD7902D5B6BCFF8D6316C3D1F5BC".to_string());
    assert_eq!(super::override_of(&registry, hash(), None), over);
    // The `.meta` names another script file of the class: kept; one of another class: the
    // class's own.
    let other_file = ("CCCC".to_string(), 11500000);
    assert_eq!(
        super::override_of(&registry, hash(), Some(&other_file)),
        Some(("cccc".to_string(), 11500000))
    );
    let other_class = ("dddd".to_string(), 11500000);
    assert_eq!(
        super::override_of(&registry, hash(), Some(&other_class)),
        over
    );
    assert_eq!(
        super::override_of(
            &registry,
            Some("7f3acfa06d31e57fb7a5b8b20dd8aa20".to_string()),
            None
        ),
        None
    );
    assert_eq!(super::override_of(&registry, None, Some(&other_file)), None);
}

/// The registry the editor domain's ScriptedImporters give: a native importer's extension is
/// the native importer's whoever declares it (answered apart, in no list, so a loaded importer
/// the `.meta` names does not import it), a plug-in importer's extension leaves the `.meta` to
/// decide unless it is native, a rejected one is no importer's.
#[test]
fn a_native_extension_stays_the_native_importers() {
    let foo = ("AAAA".to_string(), 11500000);
    let (registry, native) = super::scripted_registry(
        [
            ("json".to_string(), foo.clone()),
            (".Foo".to_string(), foo.clone()),
            ("dds".to_string(), foo.clone()),
        ],
        &["json".to_string(), "dllext".to_string()],
        &["both".to_string()],
        &["AAAA".to_string()],
    );
    assert_eq!(native, ["dds", "json"]);
    assert_eq!(registry.keep_meta, ["dllext".to_string()].into());
    assert_eq!(
        registry.defaults,
        [("foo".to_string(), ("aaaa".to_string(), 11500000))].into()
    );
    let pick =
        |ext, overridden| super::effective_of(Some(&registry), Some(foo.clone()), ext, overridden);
    assert_eq!(pick("json", false), None);
    assert_eq!(pick("dds", false), None);
    assert_eq!(pick("json", true), Some(("aaaa".to_string(), 11500000)));
    assert_eq!(pick("both", false), None);
    assert_eq!(pick("foo", false), Some(("aaaa".to_string(), 11500000)));
}

/// A new file's importer once the project's ScriptedImporters are known (tests/projects/
/// importerpick open/New.*): the declaring project importer, the DefaultImporter for an
/// extension nobody declares; none for a plug-in's, a rejected, an Editor's own importer's
/// extension (also beside a project's) and a file without an extension.
#[test]
fn a_new_file_takes_its_extensions_importer_once_the_projects_are_known() {
    use unbound_assets::new_meta::NewImporter;
    let foo = ("fe7149dab52c402586c2710ef982d2dd".to_string(), 11500000);
    let (registry, _) = super::scripted_registry(
        [
            ("foo".to_string(), foo.clone()),
            ("index".to_string(), foo.clone()),
        ],
        &["dllext".to_string()],
        &["both".to_string()],
        &[foo.0.clone()],
    );
    let of = |ext| super::new_importer_of(ext, &registry);
    assert_eq!(
        of("foo"),
        Some(NewImporter::ProjectScripted {
            script: unbound_yaml::Guid::parse(&foo.0).unwrap(),
            file_id: 11500000
        })
    );
    assert_eq!(of("qux"), Some(NewImporter::Default));
    for none in [
        "dllext",
        "both",
        "index",
        "device",
        "graphicsstate",
        "~aindex0a",
        "",
        "spm",
        "mp4",
    ] {
        assert_eq!(of(none), None, "{none}");
    }
    // Only the search index entries' own sixteen extensions are the Editor's.
    assert_eq!(of("~aindex10"), Some(NewImporter::Default));
}

/// The importer an extension has natively is named from one table: the measured importers of
/// existing assets, else of new `.meta` files.
#[test]
fn the_native_importer_is_named_from_one_table() {
    assert_eq!(
        super::native_importer("Assets/a.png"),
        Some("TextureImporter")
    );
    assert_eq!(
        super::native_importer("Assets/a.hlsl"),
        Some("ShaderIncludeImporter")
    );
    assert_eq!(
        super::native_importer("Assets/a.flac"),
        Some("AudioImporter")
    );
    assert_eq!(
        super::native_importer("Assets/a.uss"),
        Some("ScriptedImporter")
    );
    assert_eq!(
        super::native_importer("Assets/a.unity"),
        Some("DefaultImporter")
    );
    assert_eq!(super::native_importer("Assets/a.qux"), None);
    assert!(super::has_native_importer("txt") && super::has_native_importer("cginc"));
    // The Manual's supported types beyond Unbound's lists; not `.svg` (a package's importer).
    for ext in ["dds", "MP4", "max", "skp", "unity", "rsp"] {
        assert!(super::has_native_importer(ext), "{ext}");
    }
    for ext in [
        "foo",
        "svg",
        "sbsar",
        "st9",
        "psb",
        "shadergraph",
        "inputactions",
        "modulecompilationtrigger",
    ] {
        assert!(!super::has_native_importer(ext), "{ext}");
    }
    assert_eq!(
        unbound_assets::new_meta::builtin_uitk_importer("uss"),
        Some(12385)
    );
    assert_eq!(
        unbound_assets::new_meta::builtin_uitk_importer("TSS"),
        Some(12388)
    );
    assert_eq!(
        unbound_assets::new_meta::builtin_uitk_importer("uxml"),
        Some(13804)
    );
    assert_eq!(unbound_assets::new_meta::builtin_uitk_importer("txt"), None);

    let mut guid_only = unbound_yaml::parse_value("fileFormatVersion: 2\nguid: 1\n").unwrap();
    super::with_effective_importer(
        &mut guid_only,
        Some((unbound_assets::meta::BUILTIN_SCRIPT_GUID.into(), 12385)),
        super::DropBuiltin::None,
    );
    let uss_script = guid_only
        .get("ScriptedImporter")
        .unwrap()
        .get("script")
        .unwrap();
    assert_eq!(uss_script.get("fileID").unwrap().as_str(), Some("12385"));
    assert_eq!(uss_script.get("type").unwrap().as_str(), Some("0"));

    // Rejected built-in UI Toolkit extension drops its ScriptedImporter section when effective is None.
    let mut rejected_uss = guid_only.clone();
    super::with_effective_importer(&mut rejected_uss, None, super::DropBuiltin::UiToolkit);
    assert!(rejected_uss.get("ScriptedImporter").is_none());

    // Non-rejected built-in ScriptedImporter (e.g. SpeedTree9Importer 12405) is preserved under UiToolkit drop.
    let mut st9 = unbound_yaml::parse_value(
        "fileFormatVersion: 2\nguid: 1\nScriptedImporter:\n  script: {fileID: 12405, guid: 0000000000000000e000000000000000, type: 0}\n",
    )
    .unwrap();
    super::with_effective_importer(&mut st9, None, super::DropBuiltin::UiToolkit);
    assert!(st9.get("ScriptedImporter").is_some());

    // Path-aware helper used by load_importer_settings:
    let (registry, _) = super::scripted_registry(
        vec![("foo".into(), ("aaaa".into(), 11500000))],
        &[],
        &[],
        &["aaaa".into()],
    );
    let (rejected_registry, _) = super::scripted_registry(
        vec![("foo".into(), ("aaaa".into(), 11500000))],
        &[],
        &["uss".into()],
        &["aaaa".into()],
    );

    // (a) Stale StyleSheetImporter .meta under Assets/StreamingAssets/Moved.uss is dropped
    //     even when .uss is NOT rejected.
    let mut moved_uss = guid_only.clone();
    super::apply_effective_importer_meta(
        &mut moved_uss,
        "Assets/StreamingAssets/Moved.uss",
        "uss",
        None,
        None,
        false,
        Some(&registry),
        true,
    );
    assert!(moved_uss.get("ScriptedImporter").is_none());

    // (b) Stale SpeedTree9Importer .meta under Assets/StreamingAssets/Tree.st9 is dropped.
    let mut moved_st9 = st9.clone();
    super::apply_effective_importer_meta(
        &mut moved_st9,
        "Assets/StreamingAssets/Tree.st9",
        "st9",
        Some((unbound_assets::meta::BUILTIN_SCRIPT_GUID.into(), 12405)),
        None,
        false,
        Some(&registry),
        true,
    );
    assert!(moved_st9.get("ScriptedImporter").is_none());

    // (c) DefaultImporter .meta with userData/assetBundleName under Assets/StreamingAssets/Data.foo
    //     is preserved even when a project ScriptedImporter declares .foo.
    let mut streaming_foo = unbound_yaml::parse_value(
        "fileFormatVersion: 2\nguid: 1\nDefaultImporter:\n  userData: keep-me\n  assetBundleName: streaming-pack\n",
    )
    .unwrap();
    super::apply_effective_importer_meta(
        &mut streaming_foo,
        "Assets/StreamingAssets/Data.foo",
        "foo",
        None,
        None,
        false,
        Some(&registry),
        true,
    );
    assert!(streaming_foo.get("ScriptedImporter").is_none());
    let default_section = streaming_foo.get("DefaultImporter").unwrap();
    assert_eq!(
        default_section.get("userData").and_then(|v| v.as_str()),
        Some("keep-me")
    );
    assert_eq!(
        default_section
            .get("assetBundleName")
            .and_then(|v| v.as_str()),
        Some("streaming-pack")
    );

    // (d) Control: nested Assets/Data/StreamingAssets/Data.foo is NOT special -> gets FooImporter.
    let mut nested_foo = streaming_foo.clone();
    super::apply_effective_importer_meta(
        &mut nested_foo,
        "Assets/Data/StreamingAssets/Data.foo",
        "foo",
        None,
        None,
        false,
        Some(&registry),
        true,
    );
    assert!(nested_foo.get("DefaultImporter").is_none());
    assert_eq!(
        nested_foo
            .get("ScriptedImporter")
            .and_then(|s| s.get("script"))
            .and_then(|s| s.get("guid"))
            .and_then(|g| g.as_str()),
        Some("aaaa")
    );

    // (e) Rejected built-in .uss outside special folders drops its stale StyleSheetImporter section.
    let mut rejected_normal_uss = guid_only.clone();
    super::apply_effective_importer_meta(
        &mut rejected_normal_uss,
        "Assets/Data/Style.uss",
        "uss",
        None,
        None,
        false,
        Some(&rejected_registry),
        true,
    );
    assert!(rejected_normal_uss.get("ScriptedImporter").is_none());
}

/// The importer settings read for a file are its importer's: a section naming another
/// ScriptedImporter replaced by the right one's at its defaults (its script alone), the
/// file's own kept, a project ScriptedImporter's left out where none imports the file.
#[test]
fn the_settings_read_are_the_effective_importers() {
    let meta = |text: &str| unbound_yaml::parse_value(text).unwrap();
    let other = "fileFormatVersion: 2\nguid: 1\nScriptedImporter:\n  script: {fileID: 11500000, guid: bbbb, type: 3}\n  setting: 7\n";
    let mut read = meta(other);
    super::with_effective_importer(
        &mut read,
        Some(("aaaa".into(), 11500000)),
        super::DropBuiltin::None,
    );
    let section = read.get("ScriptedImporter").unwrap();
    assert_eq!(
        section
            .get("script")
            .and_then(|s| s.get("guid"))
            .and_then(|g| g.as_str()),
        Some("aaaa")
    );
    assert!(section.get("setting").is_none());
    let mut own = meta(other);
    super::with_effective_importer(
        &mut own,
        Some(("BBBB".into(), 11500000)),
        super::DropBuiltin::None,
    );
    assert_eq!(
        own.get("ScriptedImporter")
            .and_then(|s| s.get("setting"))
            .and_then(|v| v.as_str()),
        Some("7")
    );
    let mut native = meta("fileFormatVersion: 2\nguid: 1\nDefaultImporter:\n  userData: \n");
    super::with_effective_importer(
        &mut native,
        Some(("aaaa".into(), 11500000)),
        super::DropBuiltin::None,
    );
    assert!(native.get("DefaultImporter").is_none() && native.get("ScriptedImporter").is_some());
    let mut none = meta(other);
    super::with_effective_importer(&mut none, None, super::DropBuiltin::None);
    assert!(none.get("ScriptedImporter").is_none());
    let builtin = "fileFormatVersion: 2\nguid: 1\nScriptedImporter:\n  script: {fileID: 12405, guid: 0000000000000000e000000000000000, type: 0}\n";
    let mut tree = meta(builtin);
    super::with_effective_importer(&mut tree, None, super::DropBuiltin::None);
    assert!(tree.get("ScriptedImporter").is_some());

    // A compat-aliased ScriptedImporter (e.g., Unity package importer GUID aliased to
    // its Unbound clean-room replacement) preserves internalIDToNameTable and settings.
    let aliased_meta = "fileFormatVersion: 2\nguid: 1\nScriptedImporter:\n  internalIDToNameTable:\n  - first:\n      114: 5082991133974614888\n    second: zoom-action\n  script: {fileID: 11500000, guid: 8404be70184654265930450def6a9037, type: 3}\n  generateWrapperCode: 1\n";
    let mut aliased = meta(aliased_meta);
    super::with_effective_importer_canonical(
        &mut aliased,
        Some(("26ba064f2e0866488965ccb4ff12b80f".into(), 11500000)),
        super::DropBuiltin::None,
        |g| {
            if g.eq_ignore_ascii_case("8404be70184654265930450def6a9037") {
                "26ba064f2e0866488965ccb4ff12b80f".into()
            } else {
                g.to_ascii_lowercase()
            }
        },
    );
    let aliased_section = aliased.get("ScriptedImporter").unwrap();
    assert!(
        aliased_section.get("internalIDToNameTable").is_some(),
        "compat-aliased ScriptedImporter must preserve internalIDToNameTable"
    );
    assert_eq!(
        aliased_section
            .get("generateWrapperCode")
            .and_then(|v| v.as_str()),
        Some("1")
    );
}

#[test]
fn etc_block_codes_keep_colour_and_data_distinct() {
    use unbound_assets::texture::BlockFormat as B;
    for format in [B::Etc1, B::Etc2Rgb, B::Etc2Rgba8] {
        let colour = if format == B::Etc2Rgba8 {
            super::texture_format::ETC_RGBA_COLOR
        } else {
            super::texture_format::ETC_RGB_COLOR
        };
        assert_eq!(super::block_code(format, true), colour);
        assert_eq!(super::block_code(format, false), colour + 1);
    }
    assert_eq!(
        super::block_code(B::Bc1, true),
        super::texture_format::BC1_COLOR
    );
}

#[test]
fn decode_eac_norm_rgba_f32_expands_channels_to_unorm16_floats() {
    use unbound_assets::texture::BlockFormat as B;
    let red = [128u8, 13, 255, 255, 255, 255, 255, 255];
    let green = [64u8, 48, 0, 0, 0, 0, 0, 0];
    let pair: Vec<u8> = red.into_iter().chain(green).collect();
    let r_bytes = super::decode_eac_norm_rgba_f32(B::EacR, &red, 4, 4, true);
    assert_eq!(r_bytes.len(), 4 * 4 * 16);
    let px = |buf: &[u8], i: usize| -> [f32; 4] {
        std::array::from_fn(|c| {
            f32::from_le_bytes(buf[i * 16 + c * 4..i * 16 + c * 4 + 4].try_into().unwrap())
        })
    };
    assert_eq!(px(&r_bytes, 0), [33200.0 / 65535.0, 0.0, 0.0, 1.0]);
    let rg_bytes = super::decode_eac_norm_rgba_f32(B::EacRg, &pair, 4, 4, true);
    assert_eq!(
        px(&rg_bytes, 0),
        [33200.0 / 65535.0, 14215.0 / 65535.0, 0.0, 1.0]
    );
    let unmeasured = super::decode_eac_norm_rgba_f32(B::EacR, &red, 4, 4, false);
    let raw_unmeasured = unbound_assets::texture::etc::decode_eac_gpu(B::EacR, &red, 4, 4, false);
    let expected_u =
        f32::from(u16::from_le_bytes([raw_unmeasured[0], raw_unmeasured[1]])) / 65535.0;
    assert_eq!(px(&unmeasured, 0), [expected_u, 0.0, 0.0, 1.0]);
}

/// Alpha channel imports go up alpha-only, red and red-green ones in one and two channels
/// unless sampled through an sRGB view, where they keep four; other textures are untouched.
#[test]
fn one_channel_imports_sample_their_channel() {
    use texture_format::{ALPHA8, LINEAR_RGBA8, R8_UNORM, RG8_UNORM, SRGB_RGBA8};
    use unbound_assets::texture::GpuChannel;
    use unbound_assets::texture::unity_format::{R8, RG16, RGB24};
    let texels = vec![10, 20, 30, 40, 50, 60, 70, 80];
    let up = |channel, reported, format, srgb| {
        single_channel_texels(channel, reported, format, srgb, texels.clone())
    };
    let (red, red_green) = (Some(GpuChannel::Red), Some(GpuChannel::RedGreen));
    assert_eq!(
        up(Some(GpuChannel::Alpha), None, LINEAR_RGBA8, false),
        (ALPHA8, vec![40, 80])
    );
    assert_eq!(
        up(red, Some(R8), LINEAR_RGBA8, false),
        (R8_UNORM, vec![10, 50])
    );
    // An sRGB texture in a gamma project samples its bytes as they are.
    assert_eq!(
        up(red, Some(R8), SRGB_RGBA8, false),
        (R8_UNORM, vec![10, 50])
    );
    assert_eq!(
        up(red, Some(R8), SRGB_RGBA8, true),
        (SRGB_RGBA8, vec![10, 0, 0, 255, 50, 0, 0, 255])
    );
    // Red kept by a texture reporting another format (scripts upload it as that) stays RGBA.
    assert_eq!(
        up(red, None, LINEAR_RGBA8, false),
        (LINEAR_RGBA8, vec![10, 0, 0, 255, 50, 0, 0, 255])
    );
    assert_eq!(
        up(red_green, Some(RG16), LINEAR_RGBA8, false),
        (RG8_UNORM, vec![10, 20, 50, 60])
    );
    assert_eq!(
        up(red_green, Some(RG16), SRGB_RGBA8, true),
        (SRGB_RGBA8, vec![10, 20, 255, 255, 50, 60, 255, 255])
    );
    assert_eq!(
        up(Some(GpuChannel::Opaque), Some(RGB24), SRGB_RGBA8, true),
        (SRGB_RGBA8, vec![10, 20, 30, 255, 50, 60, 70, 255])
    );
    assert_eq!(
        up(None, None, SRGB_RGBA8, true),
        (SRGB_RGBA8, texels.clone())
    );
}

#[test]
fn shader_names_are_read_after_a_byte_order_mark() {
    assert_eq!(
        declared_shader_name("\u{feff}Shader \"Gadsme/VisibilityShader\"\n{"),
        Some("Gadsme/VisibilityShader")
    );
    assert_eq!(
        declared_shader_name("// comment\n  Shader \"A/B\" {"),
        Some("A/B")
    );
    assert_eq!(
        declared_shader_name("/* block */ shader \"Lower/Case\" {"),
        Some("Lower/Case")
    );
    assert_eq!(
        declared_shader_name("\u{feff}SHADER \"Upper/Case\" {"),
        Some("Upper/Case")
    );
    assert_eq!(declared_shader_name("ShaderFoo \"NotAShader\" {}"), None);
    assert_eq!(declared_shader_name("Pass {}"), None);
}

#[test]
fn bare_metas_get_the_importer_of_their_extension() {
    assert_eq!(
        default_importer("Assets/Firebase/Editor/X_manifest.txt"),
        "TextScriptImporter"
    );
    assert_eq!(
        default_importer("Packages/com.x/package.json"),
        "PackageManifestImporter"
    );
    assert_eq!(
        default_importer("Packages/com.x/README.md"),
        "TextScriptImporter"
    );
    assert_eq!(default_importer("Assets/Art/Hero.PNG"), "TextureImporter");
    assert_eq!(default_importer("Assets/Folder"), "DefaultImporter");
    assert_eq!(
        default_importer("Assets/StreamingAssets/note.txt"),
        "DefaultImporter"
    );
    assert_eq!(
        default_importer("Assets/StreamingAssets/SubDir/img.png"),
        "DefaultImporter"
    );
    assert_eq!(
        default_importer("Assets/WebGLTemplates/Custom/index.html"),
        "DefaultImporter"
    );
    assert_eq!(
        default_importer("Assets/WebPlayerTemplates/Legacy/readme.txt"),
        "DefaultImporter"
    );
    assert_eq!(
        default_importer("Assets/Data/StreamingAssets/nested_not_root.txt"),
        "TextScriptImporter"
    );
}

#[test]
fn speedtree7_and_8_trees_load_through_the_speedtree_importer() {
    assert_eq!(asset_kind("Assets/Trees/Oak.st"), "speedtree");
    assert_eq!(asset_kind("Assets/Trees/Oak.ST"), "speedtree");
    assert_eq!(asset_kind("Assets/Trees/Oak.spm"), "speedtree");
    assert_eq!(asset_kind("Assets/Trees/Oak.SPM"), "speedtree");
    assert_eq!(
        importer_of_path("Assets/Trees/Oak.st"),
        Some("SpeedTreeImporter")
    );
    assert_eq!(
        importer_of_path("Assets/Trees/Oak.spm"),
        Some("SpeedTreeImporter")
    );
    // SpeedTree 9 trees stay ScriptedImporter assets.
    assert_eq!(asset_kind("Assets/Trees/Oak.st9"), "unknown");
}

#[test]
fn asset_kind_respects_special_default_folders_and_extensionless_files() {
    assert_eq!(asset_kind("Assets/Data/Blob.xyz"), "unknown");
    assert_eq!(asset_kind("Assets/Data/csc.rsp"), "unknown");
    assert_eq!(asset_kind("Assets/Data/NoExtension"), "unknown");
    assert_eq!(asset_kind("Assets/Data/txt"), "unknown");
    assert_eq!(asset_kind("Assets/Folder.WithDot/NoExtension"), "unknown");
    assert_eq!(asset_kind("Assets/StreamingAssets/note.txt"), "unknown");
    assert_eq!(asset_kind("Assets/StreamingAssets/img.png"), "unknown");
    assert_eq!(
        asset_kind("Assets/StreamingAssets/SubDir/nested.txt"),
        "unknown"
    );
    assert_eq!(
        asset_kind("Assets/WebGLTemplates/Custom/index.html"),
        "unknown"
    );
    assert_eq!(
        asset_kind("Assets/WebPlayerTemplates/Legacy/readme.txt"),
        "unknown"
    );
    assert_eq!(
        asset_kind("Assets/Data/StreamingAssets/nested_not_root.txt"),
        "text"
    );
    assert_eq!(asset_kind("Assets/Data/Plain.txt"), "text");
    assert_eq!(asset_kind("Assets/Sprites/Single.png"), "texture");
    assert_eq!(asset_kind("Assets/Scenes/Probe.unity"), "scene");
    assert_eq!(asset_kind("Assets/Data/ProbeSame.dll"), "plugin");
    // The special roots match in any case.
    assert_eq!(
        asset_kind("Assets/webplayertemplates/Legacy/readme.txt"),
        "unknown"
    );
    assert_eq!(asset_kind("Assets/streamingassets/raw.so"), "unknown");
}

#[test]
fn a_meta_names_the_importer_only_of_an_extension_the_list_does_not_know() {
    let asset = |path: &str, importer: Option<&str>| unbound_project::assetdb::Asset {
        guid: Guid(1),
        path: path.to_string(),
        file: PathBuf::from(path),
        is_folder: false,
        labels: Vec::new(),
        importer: importer.map(str::to_string),
        bundle: Default::default(),
        execution_order: 0,
        info: Default::default(),
    };
    // A native-format kind the list does not know (a package's preset library).
    let colors = asset(
        "Assets/Editor/Swatches.colors",
        Some("NativeFormatImporter"),
    );
    assert_eq!(asset_importer(&colors), "NativeFormatImporter");
    assert_eq!(listed_kind(&colors), "yaml");
    // A .meta from before the extension got its own importer does not change it.
    let prefab = asset("Assets/Old.prefab", Some("NativeFormatImporter"));
    assert_eq!(asset_importer(&prefab), "PrefabImporter");
    assert_eq!(listed_kind(&prefab), "prefab");
    let dll = asset("Assets/Plugins/Lib.dll", Some("DefaultImporter"));
    assert_eq!(asset_importer(&dll), "PluginImporter");
    assert_eq!(listed_kind(&dll), "plugin");
    // Without a .meta importer: the extension list, else the DefaultImporter.
    assert_eq!(
        asset_importer(&asset("Assets/A.anim", None)),
        "NativeFormatImporter"
    );
    assert_eq!(
        asset_importer(&asset("Assets/A.xyz", None)),
        "DefaultImporter"
    );
    assert_eq!(listed_kind(&asset("Assets/A.xyz", None)), "unknown");
    assert_eq!(
        listed_kind(&asset("Assets/UI/A.uxml", Some("ScriptedImporter"))),
        "uxml"
    );
}

#[test]
fn kinds_follow_the_importer_of_the_extension() {
    // Every plug-in kind loads as a plug-in, every native-format kind as YAML.
    for path in [
        "Assets/P/libnative.so",
        "Assets/P/libmac.dylib",
        "Assets/P/library.aar",
        "Assets/P/bridge.jslib",
        "Assets/P/Source.cpp",
        "Assets/P/Header.h",
        "Assets/P/Native.kt",
        "Assets/P/Native.swift",
        "Assets/P/native.DLL",
    ] {
        assert_eq!(default_importer(path), "PluginImporter", "{path}");
        assert_eq!(asset_kind(path), "plugin", "{path}");
    }
    for path in [
        "Assets/N/Mixer.mixer",
        "Assets/N/Sky.cubemap",
        "Assets/N/Glow.flare",
        "Assets/N/Settings.lighting",
        "Assets/N/Atlas.spriteatlas",
        "Assets/N/Target.renderTexture",
        "Assets/N/Data.asset",
    ] {
        assert_eq!(default_importer(path), "NativeFormatImporter", "{path}");
        assert_eq!(asset_kind(path), "yaml", "{path}");
    }
    // A prefab and a V2 atlas have importers of their own; the atlas still loads as YAML.
    assert_eq!(default_importer("Assets/N/Thing.prefab"), "PrefabImporter");
    assert_eq!(asset_kind("Assets/N/Thing.prefab"), "prefab");
    assert_eq!(
        default_importer("Assets/N/A.spriteatlasv2"),
        "SpriteAtlasImporter"
    );
    assert_eq!(asset_kind("Assets/N/A.spriteatlasv2"), "yaml");
    // Kinds the importer table does not list keep their own loaders.
    assert_eq!(asset_kind("Assets/S/Lib.hlsl"), "shader");
    assert_eq!(asset_kind("Assets/U/Doc.uxml"), "uxml");
    assert_eq!(asset_kind("Assets/F/Font.ttc"), "font");
    assert_eq!(asset_kind("Assets/Scenes/Main.unity"), "scene");
}

#[test]
fn resources_keys_strip_folders_and_extensions() {
    assert_eq!(resources_keys("Assets/Resources/UI/Icon.png"), ["ui/icon"]);
    assert_eq!(
        resources_keys("Assets/A/Resources/B/Resources/c.prefab"),
        ["b/resources/c", "c"]
    );
    assert!(resources_keys("Assets/Textures/a.png").is_empty());
}

/// The DefaultImporter's DefaultAssets, named or taking over from a ScriptedImporter that
/// does not import the file, are left out of Resources; the kinds Unbound loads, and unknown
/// kinds of other importers, stay (tests/projects/resourcesnames b, c, h, i).
#[test]
fn only_the_default_importers_default_assets_are_left_out() {
    assert!(loads_as_default_asset("unknown", "DefaultImporter"));
    assert!(loads_as_default_asset("unknown", "ScriptedImporter"));
    assert!(!loads_as_default_asset("scripted", "DefaultImporter"));
    assert!(!loads_as_default_asset("text", "TextScriptImporter"));
    assert!(!loads_as_default_asset("scene", "DefaultImporter"));
    assert!(!loads_as_default_asset("video", "DefaultImporter"));
    assert!(!loads_as_default_asset("unknown", "IHVImageFormatImporter"));
    assert!(!loads_as_default_asset("unknown", "VideoClipImporter"));
}

/// Resources' order: names without extension, letter case aside, then extensions
/// (tests/projects/resourcesnames order.loadAll, a.loadAll).
#[test]
fn resources_order_is_by_name_then_extension() {
    let mut paths = vec![
        "Assets/Resources/order/Enemy (1).txt",
        "Assets/Resources/order/c/d.txt",
        "Assets/Resources/order/B.txt",
        "Assets/Resources/order/Enemy.txt",
        "Assets/Resources/order/c.txt",
        "Assets/Resources/order/a.txt",
        "Assets/Resources/pair/a.txt",
        "Assets/Resources/pair/a.png",
    ];
    paths.sort_by(|a, b| resources_order(a).cmp(&resources_order(b)));
    assert_eq!(
        paths,
        [
            "Assets/Resources/order/a.txt",
            "Assets/Resources/order/B.txt",
            "Assets/Resources/order/c.txt",
            "Assets/Resources/order/c/d.txt",
            "Assets/Resources/order/Enemy.txt",
            "Assets/Resources/order/Enemy (1).txt",
            "Assets/Resources/pair/a.png",
            "Assets/Resources/pair/a.txt",
        ]
    );
}

/// One triangle, as the importer gets it from a file.
const TRIANGLE_OBJ: &str = "o Tri\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";

pub(super) fn imported_triangle(meta: &str) -> unbound_assets::ImportedModel {
    let meta = if meta.is_empty() {
        unbound_yaml::Value::Null
    } else {
        unbound_yaml::parse_value(meta).unwrap()
    };
    let source = std::path::Path::new("Tri.obj");
    let mtl = unbound_assets::ModelImporter::default().mtl;
    unbound_assets::model::import_model(source, TRIANGLE_OBJ.as_bytes(), &meta, mtl).unwrap()
}

/// The Editor's LZ4 manifest bundle of `tests/projects/assetbundles` and its `.manifest` CRC.
pub(super) fn editor_bundle() -> (Vec<u8>, u32) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/assetbundles/Reference/bundles/lz4/lz4");
    let manifest = std::fs::read_to_string(path.with_extension("manifest")).unwrap();
    let crc = manifest
        .lines()
        .find_map(|l| l.strip_prefix("CRC: "))
        .expect("a CRC line")
        .trim()
        .parse()
        .unwrap();
    (std::fs::read(path).unwrap(), crc)
}

pub(super) fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Opened: the bundle closes again.
pub(super) fn close_opened(response: Result<String>) {
    let response = response.unwrap_or_else(|e| panic!("{e:#}"));
    let info: serde_json::Value = serde_json::from_str(&response).unwrap();
    crate::bundles::close(info["id"].as_u64().expect("an id"));
}

pub(super) fn crc_mismatch(response: Result<String>) {
    let error = format!("{:#}", response.expect_err("a CRC mismatch"));
    assert!(error.contains("CRC mismatch"), "{error}");
}

pub(crate) fn test_runtime_state(root: &Path, read_only: bool) -> RuntimeState {
    let assets = root.join("Assets");
    let db = Arc::new(AssetDb::scan(&[unbound_project::assetdb::Root {
        dir: &assets,
        virtual_path: "Assets".to_string(),
    }]));
    let resources = resources_of(&db);
    let scan_roots = vec![assets.clone()];
    let has_symlinks = db.has_symlinks();
    let asset_watcher = if read_only || has_symlinks {
        None
    } else {
        crate::asset_watch::AssetRefreshWatcher::new(
            &scan_roots,
            &unbound_project::unbound_dir(root),
        )
    };
    RuntimeState {
        project_root: root.to_path_buf(),
        unity_data: root.to_path_buf(),
        asset_roots: vec![(assets.clone(), "Assets".to_string())],
        scan_roots,
        editable_roots: if read_only { Vec::new() } else { vec![assets] },
        read_only,
        new_meta_measured: true,
        guid_only_cubes: Default::default(),
        scripted_extensions: RwLock::new(None),
        player_import_ctx: RwLock::new(None),
        release: "6000.0.71f1".to_string(),
        unity_version: unbound_compat::UnityVersion::new(6000, 0, 71),
        lightmap_encoding_quality: std::collections::BTreeMap::new(),
        hdr_cubemap_encoding_quality: std::collections::BTreeMap::new(),
        startup_new_metas: Default::default(),
        font_colr_native_hinting: true,
        new_meta: unbound_assets::new_meta::MetaContext::default(),
        remembered_guids: seed_remembered_guids(&db),
        db: RwLock::new(db),
        db_fingerprint: RwLock::new(None),
        session_nonce: next_session_nonce(),
        session_yaml_epoch: AtomicU64::new(0),
        loader: DocumentLoader::new(Box::new(|_| None)),
        resources: RwLock::new(resources),
        texture_mip_biases: Default::default(),
        backend: RwLock::new(Arc::new(NullBackend)),
        imports: AssetCache::for_project(root),
        texture_importer: RwLock::new(TextureImporter::default()),
        model_importer: unbound_assets::ModelImporter::default(),
        textures: RwLock::new(HashMap::new()),
        texture_handles: RwLock::new(HashMap::new()),
        texture_sources: RwLock::new(HashMap::new()),
        texture_source_by_guid: RwLock::new(HashMap::new()),
        texture_importer_rev: AtomicU64::new(0),
        meta_summaries: RwLock::new(HashMap::new()),
        main_type_cache: RwLock::new(None),
        yaml_main_ids: RwLock::new(HashMap::new()),
        generated: RwLock::new(HashMap::new()),
        shaders: RwLock::new(None),
        startup_time: std::time::SystemTime::now(),
        shader_file_cache: RwLock::new(None),
        pending_managed_shader_refresh: AtomicBool::new(false),
        asset_watcher,
        has_symlinks: AtomicBool::new(has_symlinks),
        builtin_shader_roots: Vec::new(),
        builtin_shaders: RwLock::new(None),
        audio_importer: RwLock::new(AudioImporter::default()),
        audio_meta: Mutex::new(AudioMetaCache::load(
            &unbound_project::unbound_dir(root).join("Imports"),
        )),
        loaded_audio_guids: Mutex::new(HashSet::new()),
        bundle_audio_sources: Mutex::new(HashMap::new()),
        scene_prefetch: Mutex::new(crate::scene_prefetch::ScenePrefetchCache::default()),
        yaml_guid_cache: crate::scene_prefetch::YamlGuidCache::default(),
        loaded_atlas_blobs: RwLock::new(HashSet::new()),
        models: Mutex::new(ModelCache::new(MODEL_CACHE_MAX_BYTES)),
        models_non_empty: AtomicBool::new(false),
        audio: crate::audio::Engine::new(crate::audio::ProjectAudioSettings::default(), true),
        play_mode_atlases: None,
        build_mode_atlases: None,
        sprite_packer_mode: 0,
        build_atlas_index: RwLock::new(None),
        atlas_index: RwLock::new(None),
        atlas_pack_lock: Mutex::new(()),
        atlases: RwLock::new(None),
        traced_texels: std::sync::Mutex::new(None),
        shader_declarations: RwLock::new(None),
        render_pipeline: RwLock::new(String::new()),
        standalone_pack: None,
    }
}

pub(super) fn dummy_model(
    name: &str,
    mesh_count: usize,
    verts_per_mesh: usize,
) -> Arc<unbound_assets::ImportedModel> {
    let meshes = (0..mesh_count)
        .map(|i| unbound_assets::model::ModelMesh {
            name: format!("{name}_{i}"),
            file_id: unbound_assets::model::FileId {
                id: 43_000_000 + i as i64,
                source: unbound_assets::meta::FileIdSource::Fixed,
            },
            positions: vec![[1.0, 2.0, 3.0]; verts_per_mesh],
            normals: Vec::new(),
            tangents: Vec::new(),
            uvs: Vec::new(),
            colors: Vec::new(),
            submeshes: vec![vec![0, 1, 2]],
            bone_weights: Vec::new(),
            bind_poses: Vec::new(),
            bounds_min: [0.0; 3],
            bounds_max: [1.0; 3],
            blend_shapes: Vec::new(),
        })
        .collect();
    Arc::new(unbound_assets::ImportedModel {
        name: name.to_string(),
        nodes: Vec::new(),
        file_order: Vec::new(),
        meshes,
        materials: Vec::new(),
        clips: Vec::new(),
        animator: None,
        avatar: None,
        human_description: None,
        lod_group: None,
        scale: 1.0,
        settings: unbound_assets::model::ModelSettings::read(&unbound_yaml::Value::Null),
        warnings: Vec::new(),
        user_properties: Vec::new(),
        animated_user_properties: Vec::new(),
        takes: Vec::new(),
        root_node_name: None,
        file_id_table: Default::default(),
        read_error: None,
    })
}
