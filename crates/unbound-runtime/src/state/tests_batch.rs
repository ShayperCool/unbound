use super::tests::*;
use super::*;

/// The Read/Write Enabled setting where the committed 6000.0.71f1 probe metas write it (under
/// `animations:`) and under `meshes:` for older/synthetic metas. A versioned meta omitting
/// `isReadable` defaults to off, while an empty or unversioned meta without `serializedVersion`
/// defaults to on (matches Unity 6000.0.71f1, `tests/projects/metayamlresilience`).
#[test]
fn model_mesh_answers_carry_the_read_write_setting() {
    let on = "ModelImporter:\n  serializedVersion: 22200\n  animations:\n    isReadable: 1\n  meshes:\n    globalScale: 1\n";
    let off = "ModelImporter:\n  serializedVersion: 22200\n  animations:\n    isReadable: 0\n  meshes:\n    globalScale: 1\n";
    let meshes_on = "ModelImporter:\n  meshes:\n    globalScale: 1\n    isReadable: 1\n";
    let unset = "ModelImporter:\n  serializedVersion: 22200\n  meshes:\n    globalScale: 1\n";
    let cases = [
        (on, true),
        (off, false),
        (meshes_on, true),
        (unset, false),
        ("", true),
    ];
    for (meta, readable) in cases {
        let model = imported_triangle(meta);
        assert_eq!(model.settings.is_readable, readable, "{meta:?}");
        let answer = model_mesh_json(&model, 0).unwrap();
        assert_eq!(answer["readable"], json!(readable), "{meta:?}");
    }
}

/// The flag is the only addition: the geometry is the same bytes whatever the setting.
#[test]
fn model_mesh_answers_keep_the_geometry_unchanged() {
    let on = imported_triangle("ModelImporter:\n  animations:\n    isReadable: 1\n");
    let off = imported_triangle("ModelImporter:\n  animations:\n    isReadable: 0\n");
    let mut with_flag = model_mesh_json(&off, 0).unwrap();
    let flag = with_flag.as_object_mut().unwrap().remove("readable");
    assert_eq!(flag, Some(json!(false)));
    assert_eq!(with_flag, crate::models::mesh_json(&off.meshes[0]));
    let mut readable = model_mesh_json(&on, 0).unwrap();
    readable.as_object_mut().unwrap().remove("readable");
    assert_eq!(readable, with_flag);
    assert!(model_mesh_json(&off, 1).is_err());
}

/// The requests of LoadFromFile (with an offset) and LoadFromMemory / LoadFromStream (their
/// bytes): a missing or zero `crc` loads without a check, the right one loads, another fails.
#[test]
fn bundle_open_checks_a_nonzero_crc_on_the_file_and_memory_routes() {
    let (data, crc) = editor_bundle();
    let file = std::env::temp_dir().join(format!("unbound-bundle-crc-{}", std::process::id()));
    let mut prefixed = vec![0xa5u8; 37];
    prefixed.extend(&data);
    std::fs::write(&file, &prefixed).unwrap();
    let path = file.to_str().unwrap().to_string();
    let memory = base64(&data);

    close_opened(open_bundle(
        &json!({ "path": path, "offset": 37 }).to_string(),
    ));
    close_opened(open_bundle(&json!({ "data": memory }).to_string()));
    for good in [0, crc] {
        close_opened(open_bundle(
            &json!({ "path": path, "offset": 37, "crc": good }).to_string(),
        ));
        close_opened(open_bundle(
            &json!({ "data": memory, "crc": good }).to_string(),
        ));
    }
    for wrong in [crc ^ 1, u32::MAX] {
        crc_mismatch(open_bundle(
            &json!({ "path": path, "offset": 37, "crc": wrong }).to_string(),
        ));
        crc_mismatch(open_bundle(
            &json!({ "data": memory, "crc": wrong }).to_string(),
        ));
    }
    // The archive starts at the offset; truncated bytes fail with or without a check.
    assert!(open_bundle(&json!({ "path": path, "offset": 0, "crc": crc }).to_string()).is_err());
    let truncated = base64(&data[..data.len() - 1]);
    assert!(open_bundle(&json!({ "data": truncated, "crc": crc }).to_string()).is_err());
    assert!(open_bundle(&json!({ "data": truncated }).to_string()).is_err());
    std::fs::remove_file(&file).ok();
}

#[test]
fn unavailable_builtin_shader_sources_are_reported_with_their_cause() {
    let roots = vec![PathBuf::from("/cache/DefaultResources")];
    let generated = PathBuf::from("/cache/generated-shaders");
    let expected = vec![PathBuf::from("/cache/DefaultResources"), generated.clone()];
    assert_eq!(
        builtin_shader_roots(Ok(roots.clone()), || Ok(generated.clone())),
        expected
    );
    assert_eq!(
        builtin_shader_roots(Ok(roots.clone()), || Err(anyhow::anyhow!("no generated"))),
        roots
    );
    let offline =
        anyhow::anyhow!("UNBOUND_OFFLINE forbids downloading; set UNBOUND_BUILTIN_SHADERS")
            .context("finding built-in shaders");
    let message = builtin_shaders_unavailable(&offline);
    assert!(message.contains("built-in shader sources are not available"));
    assert!(message.contains("finding built-in shaders: UNBOUND_OFFLINE forbids downloading"));
    assert!(message.contains("UNBOUND_BUILTIN_SHADERS"));
    assert!(builtin_shader_roots(Err(offline), || Ok(generated)).is_empty());
}

#[test]
fn read_asset_script_ref_streams_yaml_and_rejects_binary() {
    let dir =
        std::env::temp_dir().join(format!("unbound-read-asset-script-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let yaml = dir.join("scriptable.asset");
    let mut content = String::from(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Test\n  m_Script: {fileID: 11500000, guid: a1b2c3d4e5f60718293a4b5c6d7e8f90, type: 3}\n",
    );
    // Trailing invalid bytes after m_Script are never reached by the streaming scan.
    content.push_str(&"x".repeat(64 * 1024));
    std::fs::write(&yaml, content.as_bytes()).unwrap();
    assert_eq!(
        super::read_asset_script_ref(&yaml),
        Some(("a1b2c3d4e5f60718293a4b5c6d7e8f90".into(), 11500000))
    );

    // Precompiled plugin DLL positive and negative MD4 fileIDs.
    let plugin_pos = dir.join("plugin_pos.asset");
    std::fs::write(
        &plugin_pos,
        "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Script: {fileID: 19283746, guid: 1234567890abcdef1234567890abcdef, type: 3}\n",
    )
    .unwrap();
    assert_eq!(
        super::read_asset_script_ref(&plugin_pos),
        Some(("1234567890abcdef1234567890abcdef".into(), 19283746))
    );

    let plugin_neg = dir.join("plugin_neg.asset");
    std::fs::write(
        &plugin_neg,
        "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Script: {fileID: -987654321,\n    guid: 1234567890abcdef1234567890abcdef, type: 3}\n",
    )
    .unwrap();
    assert_eq!(
        super::read_asset_script_ref(&plugin_neg),
        Some(("1234567890abcdef1234567890abcdef".into(), -987654321))
    );

    let block = dir.join("plugin_block.asset");
    std::fs::write(
        &block,
        "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Script: # block comment\n    fileID: -1902389345 # md4\n    guid: 'fedcba9876543210fedcba9876543210' # dll\n  m_Name: Block\n",
    )
    .unwrap();
    assert_eq!(
        super::read_asset_script_ref(&block),
        Some(("fedcba9876543210fedcba9876543210".into(), -1902389345))
    );

    // Quoted flow GUID, nested m_Script ignored, and stripped/non-MonoBehaviour docs skipped.
    let nested_multi = dir.join("nested_multi.asset");
    std::fs::write(
        &nested_multi,
        "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: SubMat\n--- !u!114 &99 stripped\nMonoBehaviour:\n  m_Script: {fileID: 11500000, guid: 11111111111111111111111111111111, type: 3}\n--- !u!114 &11400000\nMonoBehaviour:\n  nested:\n    m_Script: {fileID: 11500000, guid: ffffffffffffffffffffffffffffffff, type: 3}\n  m_Script: {fileID: 19283746, guid: \"1234567890abcdef1234567890abcdef\", type: 3} # inline\n  m_Name: nested_multi\n",
    )
    .unwrap();
    assert_eq!(
        super::read_asset_script_ref(&nested_multi),
        Some(("1234567890abcdef1234567890abcdef".into(), 19283746))
    );

    let no_guid = dir.join("no_guid.asset");
    std::fs::write(
        &no_guid,
        "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Script: {fileID: 0}\n",
    )
    .unwrap();
    assert_eq!(super::read_asset_script_ref(&no_guid), None);

    // Binary asset without newlines must bail out on the initial buffer check.
    let binary_no_nl = dir.join("binary.asset");
    let mut bin = vec![0x00u8; 32 * 1024];
    bin[0..4].copy_from_slice(b"BIN\0");
    std::fs::write(&binary_no_nl, &bin).unwrap();
    assert_eq!(super::read_asset_script_ref(&binary_no_nl), None);

    // Invalid UTF-8 binary file without NUL bytes also returns None.
    let bad_utf8 = dir.join("bad_utf8.asset");
    std::fs::write(&bad_utf8, [0xFFu8, 0xFE, 0xFD, b'\n']).unwrap();
    assert_eq!(super::read_asset_script_ref(&bad_utf8), None);

    assert_eq!(
        super::read_asset_script_ref(&dir.join("missing.asset")),
        None
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bundle_open_binary_checks_crc_and_reports_mismatch() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/assetbundles/Reference/bundles/lz4/things");
    let manifest = std::fs::read_to_string(path.with_extension("manifest")).unwrap();
    let crc: u32 = manifest
        .lines()
        .find_map(|l| l.strip_prefix("CRC: "))
        .expect("a CRC line")
        .trim()
        .parse()
        .unwrap();
    let bytes = std::fs::read(&path).unwrap();

    // Matching CRC opens cleanly via binary dispatch.
    let (reply, out_blob) =
        super::dispatch_binary("bundle-open", &format!("{{\"crc\":{crc}}}"), &bytes).unwrap();
    assert!(out_blob.is_empty());
    let info: serde_json::Value = serde_json::from_str(&reply).unwrap();
    let id = info["id"].as_u64().expect("bundle id");
    assert!(!info["files"].as_array().unwrap().is_empty());
    crate::bundles::close(id);

    // Zero CRC skips check and opens cleanly.
    let (reply0, _) = super::dispatch_binary("bundle-open", "{\"crc\":0}", &bytes).unwrap();
    let id0 = serde_json::from_str::<serde_json::Value>(&reply0).unwrap()["id"]
        .as_u64()
        .unwrap();
    crate::bundles::close(id0);

    // Wrong CRC without reportCrc fails with CRC mismatch error.
    let err = super::dispatch_binary("bundle-open", &format!("{{\"crc\":{}}}", crc ^ 1), &bytes)
        .unwrap_err();
    assert!(format!("{err:#}").contains("CRC mismatch"));

    // Wrong CRC with reportCrc returns JSON crcMismatch without registering.
    let (mm_reply, _) = super::dispatch_binary(
        "bundle-open",
        &format!("{{\"crc\":{},\"reportCrc\":true}}", crc ^ 1),
        &bytes,
    )
    .unwrap();
    let mm: serde_json::Value = serde_json::from_str(&mm_reply).unwrap();
    assert_eq!(
        mm["crcMismatch"]["expected"].as_u64(),
        Some(u64::from(crc ^ 1))
    );
    assert_eq!(mm["crcMismatch"]["actual"].as_u64(), Some(u64::from(crc)));
}

#[test]
fn asset_info_and_texture_source_fast_paths_hit_and_invalidate_cleanly() {
    let dir = std::env::temp_dir().join(format!("unbound-o084-state-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();

    let mat = assets.join("Test \"Quoted\".mat");
    let mat_meta = assets.join("Test \"Quoted\".mat.meta");
    std::fs::write(
        &mat,
        "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: M\n",
    )
    .unwrap();
    let g_mat = "11111111111111111111111111111112";
    std::fs::write(
        &mat_meta,
        format!("fileFormatVersion: 2\nguid: {g_mat}\nNativeFormatImporter:\n  mainObjectFileID: 2100000\n"),
    )
    .unwrap();

    // Build a tiny 4x4 uncompressed TGA texture.
    let write_tga = |path: &Path, w: u16, h: u16, alpha: u8| {
        let mut bytes = Vec::with_capacity(18 + w as usize * h as usize * 4);
        bytes.extend_from_slice(&[
            0,
            0,
            2,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            (w & 0xff) as u8,
            (w >> 8) as u8,
            (h & 0xff) as u8,
            (h >> 8) as u8,
            32,
            8,
        ]);
        for _ in 0..(w as usize * h as usize) {
            bytes.extend_from_slice(&[0, 128, 255, alpha]);
        }
        std::fs::write(path, bytes).unwrap();
    };
    let tex = assets.join("Icon.tga");
    let tex_meta = assets.join("Icon.tga.meta");
    let g_tex = "22222222222222222222222222222223";
    write_tga(&tex, 4, 8, 255);
    std::fs::write(
        &tex_meta,
        format!("fileFormatVersion: 2\nguid: {g_tex}\nTextureImporter:\n  maxTextureSize: 2048\n  nPOTScale: 0\n  textureCompression: 0\n"),
    )
    .unwrap();

    let state = test_runtime_state(&dir, false);

    // 1. asset-info by GUID & escaped path via Cow<'_, str>.
    let info_by_guid: serde_json::Value = serde_json::from_str(
        &super::asset_info_json(&state, &format!("{{\"guid\":\"{g_mat}\"}}")).unwrap(),
    )
    .unwrap();
    assert_eq!(info_by_guid["guid"].as_str(), Some(g_mat));
    assert_eq!(info_by_guid["kind"].as_str(), Some("yaml"));
    assert_eq!(info_by_guid["mainFileId"].as_i64(), Some(2100000));

    let escaped_req = serde_json::json!({ "path": "Assets/Test \"Quoted\".mat" }).to_string();
    let info_by_path: serde_json::Value =
        serde_json::from_str(&super::asset_info_json(&state, &escaped_req).unwrap()).unwrap();
    assert_eq!(info_by_path["guid"].as_str(), Some(g_mat));

    let err = super::asset_info_json(&state, "{\"guid\":\"99999999999999999999999999999999\"}")
        .unwrap_err();
    assert!(format!("{err:#}").contains("no asset"));

    // 2. texture-source populates stamped per-GUID fast cache and serves warm hits.
    let tex_req = format!("{{\"guid\":\"{g_tex}\"}}");
    let src1: serde_json::Value =
        serde_json::from_str(&super::texture_source_json(&state, &tex_req).unwrap()).unwrap();
    assert_eq!(src1["width"].as_u64(), Some(4));
    assert_eq!(src1["height"].as_u64(), Some(8));
    assert_eq!(src1["alpha"].as_bool(), Some(false));
    assert!(
        state
            .texture_source_by_guid
            .read_or_recover()
            .contains_key(&Guid::parse(g_tex).unwrap())
    );

    let src1_warm: serde_json::Value =
        serde_json::from_str(&super::texture_source_json(&state, &tex_req).unwrap()).unwrap();
    assert_eq!(src1, src1_warm);

    // 3. Control: editing source texture size/alpha invalidates stamped cache automatically.
    write_tga(&tex, 16, 12, 128);
    let src2: serde_json::Value =
        serde_json::from_str(&super::texture_source_json(&state, &tex_req).unwrap()).unwrap();
    assert_eq!(src2["width"].as_u64(), Some(16));
    assert_eq!(src2["height"].as_u64(), Some(12));
    assert_eq!(src2["alpha"].as_bool(), Some(true));

    // 4. Control: in-memory import-settings / clear-import-settings overrides invalidate
    // texture_source_by_guid even when the .meta file on disk is untouched.
    let override_req = format!(
        "{{\"guid\":\"{g_tex}\",\"importer\":\"TextureImporter\",\"settings\":{{\"maxTextureSize\":8,\"nPOTScale\":0,\"textureCompression\":0}}}}"
    );
    let _ = super::set_import_settings(&state, &override_req).unwrap();
    assert!(
        !state
            .texture_source_by_guid
            .read_or_recover()
            .contains_key(&Guid::parse(g_tex).unwrap())
    );
    let src_override: serde_json::Value =
        serde_json::from_str(&super::texture_source_json(&state, &tex_req).unwrap()).unwrap();
    assert_eq!(src_override["width"].as_u64(), Some(16));
    assert_eq!(src_override["height"].as_u64(), Some(12));
    assert_eq!(src_override["importedWidth"].as_u64(), Some(8));
    assert_eq!(src_override["importedHeight"].as_u64(), Some(6));

    let _ = super::clear_import_settings(&state, &tex_req).unwrap();
    let src_cleared: serde_json::Value =
        serde_json::from_str(&super::texture_source_json(&state, &tex_req).unwrap()).unwrap();
    assert_eq!(src_cleared["importedWidth"].as_u64(), Some(16));
    assert_eq!(src_cleared["importedHeight"].as_u64(), Some(12));

    // 5. Control: update_db clears texture_source_by_guid and bumping texture_importer_rev
    // invalidates cached entries.
    assert!(!state.texture_source_by_guid.read_or_recover().is_empty());
    state.update_db(false, |_| {});
    assert!(state.texture_source_by_guid.read_or_recover().is_empty());

    let _ = super::texture_source_json(&state, &tex_req).unwrap();
    assert!(!state.texture_source_by_guid.read_or_recover().is_empty());
    state.texture_importer_rev.fetch_add(1, Ordering::AcqRel);
    let src3: serde_json::Value =
        serde_json::from_str(&super::texture_source_json(&state, &tex_req).unwrap()).unwrap();
    assert_eq!(src3["width"].as_u64(), Some(16));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn texture_meta_definitely_no_sprite_id_skips_safe_cases_and_keeps_candidates() {
    let default_tex = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 0\n  spriteMode: 1\n  spriteSheet:\n    spriteID: \n";
    assert!(super::texture_meta_definitely_no_sprite_id(default_tex));

    let multi_sprite = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 2\n  spriteSheet:\n    spriteID: \n";
    assert!(super::texture_meta_definitely_no_sprite_id(multi_sprite));

    let single_with_id = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spriteSheet:\n    spriteID: 5e97eb03825dee720800000000000000\n";
    assert!(super::texture_meta_definitely_no_sprite_id(single_with_id));

    let single_empty_id = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spriteSheet:\n    spriteID: \n";
    assert!(!super::texture_meta_definitely_no_sprite_id(
        single_empty_id
    ));

    let single_quoted_empty = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spriteSheet:\n    spriteID: \"\"\n";
    assert!(!super::texture_meta_definitely_no_sprite_id(
        single_quoted_empty
    ));

    let single_null_id = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spriteSheet:\n    spriteID: null\n";
    assert!(!super::texture_meta_definitely_no_sprite_id(single_null_id));

    let single_no_sheet = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n";
    assert!(!super::texture_meta_definitely_no_sprite_id(
        single_no_sheet
    ));

    let with_override = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 0\nimporterOverride:\n  nativeImporterType: 2089858483\n";
    assert!(!super::texture_meta_definitely_no_sprite_id(with_override));

    let with_conflict = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\n<<<<<<< HEAD\nTextureImporter:\n  textureType: 0\n";
    assert!(!super::texture_meta_definitely_no_sprite_id(with_conflict));

    let missing_guid = "fileFormatVersion: 2\nTextureImporter:\n  textureType: 0\n";
    assert!(!super::texture_meta_definitely_no_sprite_id(missing_guid));

    let dup_sprite_id = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spriteSheet:\n    spriteID: 5e97eb03825dee720800000000000000\n    spriteID: \n";
    assert!(!super::texture_meta_definitely_no_sprite_id(dup_sprite_id));

    let dup_texture_type = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 0\n  textureType: 8\n";
    assert!(!super::texture_meta_definitely_no_sprite_id(
        dup_texture_type
    ));

    let multiline_quote = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  userData: \"line1\n  textureType: 0\"\n";
    assert!(!super::texture_meta_definitely_no_sprite_id(
        multiline_quote
    ));

    let trailing_malformed = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 0\nmalformed_no_colon\n";
    assert!(!super::texture_meta_definitely_no_sprite_id(
        trailing_malformed
    ));
}

#[test]
fn is_absolute_filesystem_path_recognizes_posix_and_windows_paths() {
    // Positive cases: POSIX, Windows drive backslash/forward-slash, UNC, and verbatim paths.
    assert!(super::is_absolute_filesystem_path("/tmp/a.unity"));
    assert!(super::is_absolute_filesystem_path(
        r"C:\pdata\ProjectView\Assets\Scenes\Main.unity"
    ));
    assert!(super::is_absolute_filesystem_path("D:/proj/a.asset"));
    assert!(super::is_absolute_filesystem_path(
        r"z:\ProjectSettings\DynamicsManager.asset"
    ));
    assert!(super::is_absolute_filesystem_path(
        r"\\server\share\a.unity"
    ));
    assert!(super::is_absolute_filesystem_path(r"\\?\C:\a.unity"));

    // Negative controls: Unity project-relative paths, prefixed keys, GUIDs, drive-relative.
    assert!(!super::is_absolute_filesystem_path(
        "Assets/Scenes/Main.unity"
    ));
    assert!(!super::is_absolute_filesystem_path(
        r"Assets\Scenes\Main.unity"
    ));
    assert!(!super::is_absolute_filesystem_path(
        "ProjectSettings/DynamicsManager.asset"
    ));
    assert!(!super::is_absolute_filesystem_path("meta:abc"));
    assert!(!super::is_absolute_filesystem_path(
        "0123456789abcdef0123456789abcdef"
    ));
    assert!(!super::is_absolute_filesystem_path(r"C:relative\a.unity"));
    assert!(!super::is_absolute_filesystem_path("C:"));
    assert!(!super::is_absolute_filesystem_path(r"\\"));
    assert!(!super::is_absolute_filesystem_path(""));
}

#[test]
fn resolve_document_key_accepts_windows_absolute_and_backslash_relative_paths() {
    let mut db = AssetDb::default();
    let guid = Guid(0x1111_2222_3333_4444_5555_6666_7777_8888);
    db.insert(unbound_project::assetdb::Asset {
        guid,
        path: "Assets/Scenes/Main.unity".into(),
        file: PathBuf::from("/proj/Assets/Scenes/Main.unity"),
        is_folder: false,
        labels: Vec::new(),
        importer: None,
        bundle: Default::default(),
        execution_order: 0,
        info: Default::default(),
    });

    let win_abs = r"C:\pdata\ProjectView\ProjectSettings\DynamicsManager.asset";
    let (path, found_guid) = super::resolve_document_key(&db, win_abs).unwrap();
    assert_eq!(path, PathBuf::from(win_abs));
    assert_eq!(found_guid, None);

    let (rel_path, rel_guid) =
        super::resolve_document_key(&db, r"Assets\Scenes\Main.unity").unwrap();
    assert_eq!(rel_path, PathBuf::from("/proj/Assets/Scenes/Main.unity"));
    assert_eq!(rel_guid, Some(guid));

    let (guid_path, guid_val) = super::resolve_document_key(&db, &guid.to_string()).unwrap();
    assert_eq!(guid_path, PathBuf::from("/proj/Assets/Scenes/Main.unity"));
    assert_eq!(guid_val, Some(guid));
}

#[test]
fn project_imports_stat_binary_hashes_caches_and_shortcuts_unchanged() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-project-imports-stat-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let sub = dir.join("Sub");
    std::fs::create_dir_all(&sub).unwrap();
    let small = dir.join("small.txt");
    let large = dir.join("large.bin");
    let missing = dir.join("missing.txt");
    std::fs::write(&small, b"hello blake3").unwrap();
    let large_bytes = vec![0x5Au8; 300 * 1024];
    std::fs::write(&large, &large_bytes).unwrap();
    let cache = unbound_assets::AssetCache::new(dir.join("Cache"));

    let encode = |entries: &[(&str, bool, i64, i64)]| -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for &(p, has, sz, ticks) in entries {
            buf.extend_from_slice(&(p.len() as u32).to_le_bytes());
            buf.extend_from_slice(p.as_bytes());
            buf.push(u8::from(has));
            buf.extend_from_slice(&sz.to_le_bytes());
            buf.extend_from_slice(&ticks.to_le_bytes());
        }
        buf
    };

    let small_s = small.to_string_lossy().into_owned();
    let large_s = large.to_string_lossy().into_owned();
    let sub_s = sub.to_string_lossy().into_owned();
    let missing_s = missing.to_string_lossy().into_owned();
    let req = encode(&[
        (&small_s, false, -1, 0),
        (&large_s, false, -1, 0),
        (&sub_s, false, -1, 0),
        (&missing_s, false, -1, 0),
        ("", false, -1, 0),
    ]);
    let resp = super::project_imports_stat_binary_with_cache(&req, Some(&cache)).unwrap();
    assert_eq!(resp.len(), 5 * 49);

    let parse = |idx: usize| -> (u8, i64, i64, [u8; 32]) {
        let s = &resp[idx * 49..(idx + 1) * 49];
        (
            s[0],
            i64::from_le_bytes(s[1..9].try_into().unwrap()),
            i64::from_le_bytes(s[9..17].try_into().unwrap()),
            s[17..49].try_into().unwrap(),
        )
    };
    let (st0, sz0, t0, h0) = parse(0);
    assert_eq!(st0, 3);
    assert_eq!(sz0, 12);
    assert_eq!(h0, *blake3::hash(b"hello blake3").as_bytes());
    let (st1, sz1, _t1, h1) = parse(1);
    assert_eq!(st1, 3);
    assert_eq!(sz1, large_bytes.len() as i64);
    assert_eq!(h1, *blake3::hash(&large_bytes).as_bytes());
    assert_eq!(parse(2).0, 1); // Folder
    assert_eq!(parse(3).0, 0); // Missing
    assert_eq!(parse(4).0, 0); // Empty path

    // Cache was warmed with the BLAKE3 hash of `small`.
    let small_meta = std::fs::metadata(&small).unwrap();
    assert_eq!(
        cache.cached_hash(
            &small,
            unbound_assets::FileMetadataStamp::from_metadata(&small_meta)
        ),
        Some(h0)
    );

    // Second call with matching (size, ticks) returns Unchanged (2).
    let req2 = encode(&[(&small_s, true, sz0, t0)]);
    let resp2 = super::project_imports_stat_binary_with_cache(&req2, Some(&cache)).unwrap();
    assert_eq!(resp2[0], 2);

    // Modified content produces a new BLAKE3 hash even if known flag is set.
    std::fs::write(&small, b"changed content!").unwrap();
    let req3 = encode(&[(&small_s, true, sz0, t0)]);
    let resp3 = super::project_imports_stat_binary_with_cache(&req3, Some(&cache)).unwrap();
    assert_eq!(resp3[0], 3);
    assert_eq!(
        &resp3[17..49],
        blake3::hash(b"changed content!").as_bytes().as_slice()
    );

    // First-open deferred hashing (FLAG_ALLOW_DEFERRED_LARGE = 2):
    // files > 64 KiB not yet in AssetCache return STATUS_DEFERRED (5), while <= 64 KiB
    // files still hash immediately, and subsequent warm opens with matching (size, ticks)
    // return STATUS_UNCHANGED (2).
    let uncached_large = dir.join("uncached_large.bin");
    let uncached_bytes = vec![0xA5u8; 128 * 1024];
    std::fs::write(&uncached_large, &uncached_bytes).unwrap();
    let uncached_s = uncached_large.to_string_lossy().into_owned();
    let encode_flags = |entries: &[(&str, u8, i64, i64)]| -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for &(p, flags, sz, ticks) in entries {
            buf.extend_from_slice(&(p.len() as u32).to_le_bytes());
            buf.extend_from_slice(p.as_bytes());
            buf.push(flags);
            buf.extend_from_slice(&sz.to_le_bytes());
            buf.extend_from_slice(&ticks.to_le_bytes());
        }
        buf
    };
    let req_defer = encode_flags(&[(&small_s, 2, -1, 0), (&uncached_s, 2, -1, 0)]);
    let resp_defer =
        super::project_imports_stat_binary_with_cache(&req_defer, Some(&cache)).unwrap();
    assert_eq!(resp_defer[0], 3); // small file still hashed
    let defer_rec = &resp_defer[49..98];
    assert_eq!(defer_rec[0], 5); // STATUS_DEFERRED for > 64 KiB uncached file
    let defer_sz = i64::from_le_bytes(defer_rec[1..9].try_into().unwrap());
    let defer_ticks = i64::from_le_bytes(defer_rec[9..17].try_into().unwrap());
    assert_eq!(defer_sz, uncached_bytes.len() as i64);

    // Warm open with known deferred stamp returns STATUS_UNCHANGED (2).
    let req_warm = encode_flags(&[(&uncached_s, 1, defer_sz, defer_ticks)]);
    let resp_warm = super::project_imports_stat_binary_with_cache(&req_warm, Some(&cache)).unwrap();
    assert_eq!(resp_warm[0], 2);

    // Modifying the deferred file triggers real BLAKE3 hashing on next scan.
    let mut modified_bytes = uncached_bytes.clone();
    modified_bytes[0] ^= 0xFF;
    modified_bytes.push(1);
    std::fs::write(&uncached_large, &modified_bytes).unwrap();
    let req_mod = encode_flags(&[(&uncached_s, 1, defer_sz, defer_ticks)]);
    let resp_mod = super::project_imports_stat_binary_with_cache(&req_mod, Some(&cache)).unwrap();
    assert_eq!(resp_mod[0], 3);
    assert_eq!(
        &resp_mod[17..49],
        blake3::hash(&modified_bytes).as_bytes().as_slice()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn project_imports_stat_evicts_notfound_entry_from_asset_cache() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-project-imports-stat-evict-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let cache_dir = dir.join("Cache");
    let file = dir.join("Paint.mtl");
    let first = b"newmtl Paint\nKd 1 0 0\nTr 0.2\n";
    let second = b"newmtl Paint\nmap_Kd Tint.png\n";
    assert_eq!(first.len(), 29);
    assert_eq!(second.len(), 29);
    let hash1 = *blake3::hash(first).as_bytes();
    let hash2 = *blake3::hash(second).as_bytes();

    std::fs::write(&file, first).unwrap();
    let mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
    let file_s = file.to_string_lossy().into_owned();
    let cache = unbound_assets::AssetCache::new(&cache_dir);

    let encode_one = |path: &str| -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&(path.len() as u32).to_le_bytes());
        buf.extend_from_slice(path.as_bytes());
        buf.push(0u8);
        buf.extend_from_slice(&(-1i64).to_le_bytes());
        buf.extend_from_slice(&0i64.to_le_bytes());
        buf
    };

    // Warm cache via batch stat and persist to index.bin.
    let resp1 =
        super::project_imports_stat_binary_with_cache(&encode_one(&file_s), Some(&cache)).unwrap();
    assert_eq!(resp1[0], 3);
    assert_eq!(&resp1[17..49], hash1.as_slice());
    cache.save().unwrap();

    // Remove file and stat -> STATUS_MISSING (0) evicts the cached stamp.
    std::fs::remove_file(&file).unwrap();
    let resp2 =
        super::project_imports_stat_binary_with_cache(&encode_one(&file_s), Some(&cache)).unwrap();
    assert_eq!(resp2[0], 0);
    cache.save().unwrap();

    // Recreate with different 29-byte content and the exact same mtime.
    std::fs::write(&file, second).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(mtime)
        .unwrap();

    // Both in-memory and reopened cache must report hash2 (never stale hash1).
    let resp3 =
        super::project_imports_stat_binary_with_cache(&encode_one(&file_s), Some(&cache)).unwrap();
    assert_eq!(resp3[0], 3);
    assert_eq!(&resp3[17..49], hash2.as_slice());
    cache.save().unwrap();

    let reopened = unbound_assets::AssetCache::new(&cache_dir);
    let resp4 =
        super::project_imports_stat_binary_with_cache(&encode_one(&file_s), Some(&reopened))
            .unwrap();
    assert_eq!(resp4[0], 3);
    assert_eq!(&resp4[17..49], hash2.as_slice());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn asset_main_types_batch_encodes_textures_yaml_and_scripts() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-asset-main-type-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mat_file = dir.join("Hero.mat");
    std::fs::write(
        &mat_file,
        "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: Hero\n",
    )
    .unwrap();
    let so_file = dir.join("Cfg.asset");
    let script_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    std::fs::write(
        &so_file,
        format!("%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Script: {{fileID: 11500000, guid: {script_guid}, type: 3}}\n"),
    )
    .unwrap();
    let empty_file = dir.join("Empty.asset");
    std::fs::write(&empty_file, "").unwrap();

    let g_mat = Guid(0x1111_1111_1111_1111_1111_1111_1111_1111);
    let g_so = Guid(0x2222_2222_2222_2222_2222_2222_2222_2222);
    let g_empty = Guid(0x3333_3333_3333_3333_3333_3333_3333_3333);

    let make_asset = |guid: Guid, path: &str, file: PathBuf| unbound_project::assetdb::Asset {
        guid,
        path: path.into(),
        file,
        is_folder: false,
        labels: Vec::new(),
        importer: None,
        bundle: Default::default(),
        execution_order: 0,
        info: Default::default(),
    };

    let targets = vec![
        (
            "yaml",
            make_asset(g_mat, "Assets/Hero.mat", mat_file.clone()),
        ),
        (
            "yaml",
            make_asset(g_so, "Assets/Cfg.asset", so_file.clone()),
        ),
        (
            "yaml",
            make_asset(g_empty, "Assets/Empty.asset", empty_file.clone()),
        ),
    ];
    let mut cache = super::MainTypeCache::default();
    let blob = super::encode_main_types_batch_with_cache(&mut cache, &targets);
    assert_eq!(u32::from_le_bytes(blob[0..4].try_into().unwrap()), 3);
    let mut pos = 4usize;

    // Entry 0: Material (class 21)
    assert_eq!(&blob[pos..pos + 32], g_mat.to_string().as_bytes());
    pos += 32;
    assert_eq!(blob[pos], 6);
    pos += 1;
    assert_eq!(
        i32::from_le_bytes(blob[pos..pos + 4].try_into().unwrap()),
        21
    );
    pos += 4;
    assert_eq!(blob[pos], 0);
    pos += 1 + 8;

    // Entry 1: ScriptableObject (class 114 + script guid + fileID 11500000)
    assert_eq!(&blob[pos..pos + 32], g_so.to_string().as_bytes());
    pos += 32;
    assert_eq!(blob[pos], 6);
    pos += 1;
    assert_eq!(
        i32::from_le_bytes(blob[pos..pos + 4].try_into().unwrap()),
        114
    );
    pos += 4;
    let sg_len = blob[pos] as usize;
    pos += 1;
    assert_eq!(&blob[pos..pos + sg_len], script_guid.as_bytes());
    pos += sg_len;
    assert_eq!(
        i64::from_le_bytes(blob[pos..pos + 8].try_into().unwrap()),
        11500000
    );
    pos += 8;

    // Entry 2: Empty YAML -> Default (tag 1)
    assert_eq!(&blob[pos..pos + 32], g_empty.to_string().as_bytes());
    pos += 32;
    assert_eq!(blob[pos], 1);
    pos += 1;
    assert_eq!(pos, blob.len());

    // Persistent binary cache round-trip and version rejection.
    let encoded = cache.encode();
    let decoded = super::MainTypeCache::decode(&encoded).expect("valid cache decodes");
    assert_eq!(decoded.entries.len(), 3);
    let mut wrong_version = encoded.clone();
    wrong_version[8..12].copy_from_slice(&999u32.to_le_bytes());
    assert!(super::MainTypeCache::decode(&wrong_version).is_none());

    // Mode 1: script-only batch using the warmed cache.
    let sblob = super::encode_asset_scripts_batch_with_cache(
        &mut cache,
        &[make_asset(g_so, "Assets/Cfg.asset", so_file)],
    );
    assert_eq!(u32::from_le_bytes(sblob[0..4].try_into().unwrap()), 1);
    assert_eq!(&sblob[4..36], g_so.to_string().as_bytes());
    assert_eq!(sblob[36], 7);
    assert_eq!(sblob[37], 32);
    assert_eq!(&sblob[38..70], script_guid.as_bytes());
    assert_eq!(
        i64::from_le_bytes(sblob[70..78].try_into().unwrap()),
        11500000
    );

    // Renaming a multi-doc YAML asset preserves GUID, size, and mtime, yet must invalidate
    // MainTypeCache because file stem selection changes which document is main.
    let multi_a = dir.join("DocA.asset");
    let multi_b = dir.join("DocB.asset");
    std::fs::write(
        &multi_a,
        "%YAML 1.1\n--- !u!114 &11400001\nMonoBehaviour:\n  m_Name: DocA\n  m_Script: {fileID: 11500000, guid: 11111111111111111111111111111111, type: 3}\n--- !u!114 &11400002\nMonoBehaviour:\n  m_Name: DocB\n  m_Script: {fileID: 11500000, guid: 22222222222222222222222222222222, type: 3}\n",
    )
    .unwrap();
    let g_multi = Guid(0x4444_4444_4444_4444_4444_4444_4444_4444);
    let blob_a = super::encode_main_types_batch_with_cache(
        &mut cache,
        &[(
            "yaml",
            make_asset(g_multi, "Assets/DocA.asset", multi_a.clone()),
        )],
    );
    assert_eq!(&blob_a[42..74], b"11111111111111111111111111111111");
    std::fs::rename(&multi_a, &multi_b).unwrap();
    let blob_b = super::encode_main_types_batch_with_cache(
        &mut cache,
        &[("yaml", make_asset(g_multi, "Assets/DocB.asset", multi_b))],
    );
    assert_eq!(&blob_b[42..74], b"22222222222222222222222222222222");

    let _ = std::fs::remove_dir_all(&dir);
}
