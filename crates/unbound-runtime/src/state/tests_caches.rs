use super::tests::*;
use super::*;

#[test]
fn meta_summary_and_yaml_main_id_cache_invalidate_and_skip_binary_assets() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-meta-summary-cache-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();

    let mat = assets.join("Test.mat");
    let mat_meta = assets.join("Test.mat.meta");
    std::fs::write(
        &mat,
        "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: Test\n",
    )
    .unwrap();
    std::fs::write(
        &mat_meta,
        "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nNativeFormatImporter:\n  mainObjectFileID: 2100000\n",
    )
    .unwrap();

    // Real minimal Unity binary SerializedFile (v22 header with one object):
    let bin = assets.join("Terrain.asset");
    let make_bin = |name: &str| {
        use unbound_assets::serialized_writer::{
            File, FileObject, RawNode, RawType, write, write_value,
        };
        use unbound_yaml::{Map, Value};
        let strings = b"TextAsset\0Base\0string\0m_Name\0Array\0int\0size\0char\0data\0".to_vec();
        let ty = RawType {
            class_id: 49,
            stripped: 0,
            script_index: -1,
            script_hash: None,
            hash: [0; 16],
            strings,
            dependencies: Vec::new(),
            nodes: vec![
                RawNode {
                    version: 1,
                    level: 0,
                    type_flags: 0,
                    type_offset: 0,
                    name_offset: 10,
                    byte_size: -1,
                    index: 0,
                    meta_flag: 0,
                    ref_hash: 0,
                },
                RawNode {
                    version: 1,
                    level: 1,
                    type_flags: 0,
                    type_offset: 15,
                    name_offset: 22,
                    byte_size: -1,
                    index: 1,
                    meta_flag: 0,
                    ref_hash: 0,
                },
                RawNode {
                    version: 1,
                    level: 2,
                    type_flags: 1,
                    type_offset: 29,
                    name_offset: 29,
                    byte_size: -1,
                    index: 2,
                    meta_flag: 0x4000,
                    ref_hash: 0,
                },
                RawNode {
                    version: 1,
                    level: 3,
                    type_flags: 0,
                    type_offset: 35,
                    name_offset: 39,
                    byte_size: 4,
                    index: 3,
                    meta_flag: 0,
                    ref_hash: 0,
                },
                RawNode {
                    version: 1,
                    level: 3,
                    type_flags: 0,
                    type_offset: 44,
                    name_offset: 49,
                    byte_size: 1,
                    index: 4,
                    meta_flag: 0,
                    ref_hash: 0,
                },
            ],
        };
        let mut m = Map::default();
        m.0.push(("m_Name".into(), Value::Scalar(name.into())));
        let data = write_value(&ty, &Value::Map(m)).unwrap();
        write(&File {
            unity_version: "6000.0.71f1".into(),
            platform: 24,
            types: vec![ty],
            objects: vec![FileObject {
                path_id: 11400000,
                type_index: 0,
                data,
            }],
            data_order: vec![0],
            externals: Vec::new(),
        })
    };
    let bin_bytes_v1 = make_bin("Alpha");
    std::fs::write(&bin, &bin_bytes_v1).unwrap();
    std::fs::write(
        assets.join("Terrain.asset.meta"),
        "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\nNativeFormatImporter:\n  mainObjectFileID: 0\n",
    )
    .unwrap();

    let state = test_runtime_state(&dir, false);
    assert_eq!(
        super::meta_summary(&state, &mat).main_object_file_id,
        Some(2100000)
    );
    assert_eq!(super::yaml_fallback_main_file_id(&state, &mat), 2100000);
    assert_eq!(super::yaml_fallback_main_file_id(&state, &bin), 0);

    // Editing .meta invalidates cached summary after size change / update_db.
    std::fs::write(
        &mat_meta,
        "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nNativeFormatImporter:\n  mainObjectFileID: 11400000\n",
    )
    .unwrap();
    assert_eq!(
        super::meta_summary(&state, &mat).main_object_file_id,
        Some(11400000)
    );

    // Same-size update cleared by update_db.
    std::fs::write(
        &mat_meta,
        "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nNativeFormatImporter:\n  mainObjectFileID: 11400001\n",
    )
    .unwrap();
    state.update_db(false, |_| {});
    assert_eq!(
        super::meta_summary(&state, &mat).main_object_file_id,
        Some(11400001)
    );

    assert!(super::is_binary_asset_file(&bin).unwrap());
    assert!(!super::is_binary_asset_file(&mat).unwrap());

    // Binary asset YBinary encoding caches cleanly and invalidates on file change.
    let expected_v1 = unbound_scene::encode_documents(
        &unbound_assets::serialized::documents(&bin_bytes_v1).unwrap(),
    );
    let (first, outcome1) = state
        .imports
        .get_or_import_traced(&super::BinaryAssetDocsImporter, &bin, Path::new(""))
        .unwrap();
    assert_eq!(outcome1, unbound_assets::Outcome::Imported);
    assert_eq!(first.0, expected_v1);
    let (second, outcome2) = state
        .imports
        .get_or_import_traced(&super::BinaryAssetDocsImporter, &bin, Path::new(""))
        .unwrap();
    assert_eq!(outcome2, unbound_assets::Outcome::Hit);
    assert_eq!(second.0, expected_v1);

    let bin_bytes_v2 = make_bin("BetaLonger");
    std::fs::write(&bin, &bin_bytes_v2).unwrap();
    let expected_v2 = unbound_scene::encode_documents(
        &unbound_assets::serialized::documents(&bin_bytes_v2).unwrap(),
    );
    let third = super::load_binary_asset_documents(&state.imports, &bin).unwrap();
    assert_eq!(third, expected_v2);
    assert_ne!(third, expected_v1);

    // A valid SerializedFile whose object payload is truncated surfaces its real binary error
    // (not NotBinarySerializedFile), while a header-only false positive returns
    // NotBinarySerializedFile so load_documents can fall back to the YAML loader.
    let mut corrupt_obj = make_bin("Corrupt");
    // Truncate the last byte of object data while keeping the header/object table valid:
    // build a valid SerializedFile with a 1-byte truncated object payload.
    let truncated_payload_bin = {
        use unbound_assets::serialized_writer::{File, FileObject, RawNode, RawType, write};
        let strings = b"TextAsset\0Base\0string\0m_Name\0Array\0int\0size\0char\0data\0".to_vec();
        let ty = RawType {
            class_id: 49,
            stripped: 0,
            script_index: -1,
            script_hash: None,
            hash: [0; 16],
            strings,
            dependencies: Vec::new(),
            nodes: vec![
                RawNode {
                    version: 1,
                    level: 0,
                    type_flags: 0,
                    type_offset: 0,
                    name_offset: 10,
                    byte_size: -1,
                    index: 0,
                    meta_flag: 0,
                    ref_hash: 0,
                },
                RawNode {
                    version: 1,
                    level: 1,
                    type_flags: 0,
                    type_offset: 15,
                    name_offset: 22,
                    byte_size: -1,
                    index: 1,
                    meta_flag: 0x4000,
                    ref_hash: 0,
                },
            ],
        };
        write(&File {
            unity_version: "6000.0.71f1".into(),
            platform: 24,
            types: vec![ty],
            objects: vec![FileObject {
                path_id: 11400000,
                type_index: 0,
                data: vec![0xFF, 0x00, 0x00, 0x00],
            }],
            data_order: vec![0],
            externals: Vec::new(),
        })
    };
    let corrupt_path = assets.join("Corrupt.asset");
    std::fs::write(&corrupt_path, &truncated_payload_bin).unwrap();
    let corrupt_err = super::load_binary_asset_documents(&state.imports, &corrupt_path)
        .expect_err("truncated object payload must error");
    assert!(
        !corrupt_err.is::<super::NotBinarySerializedFile>(),
        "genuine binary deserialization error must propagate: {corrupt_err:#}"
    );

    // False positive header (valid v22 size/version/offset prefix, garbage after byte 48):
    // returns NotBinarySerializedFile so load_documents falls back cleanly.
    corrupt_obj.truncate(64);
    let false_pos_len = corrupt_obj.len() as u64;
    corrupt_obj[24..32].copy_from_slice(&false_pos_len.to_be_bytes());
    corrupt_obj[32..40].copy_from_slice(&64u64.to_be_bytes());
    corrupt_obj[48..64].fill(0xAA);
    let false_pos_path = assets.join("FalsePos.asset");
    std::fs::write(&false_pos_path, &corrupt_obj).unwrap();
    assert!(super::is_binary_asset_file(&false_pos_path).unwrap());
    let false_pos_err = super::load_binary_asset_documents(&state.imports, &false_pos_path)
        .expect_err("header-only false positive must return NotBinarySerializedFile");
    assert!(
        false_pos_err.is::<super::NotBinarySerializedFile>(),
        "expected NotBinarySerializedFile, got: {false_pos_err:#}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn model_cache_evicts_lru_over_budget_and_after_mesh_uploads() {
    let g1 = Guid::parse("10000000000000000000000000000001").unwrap();
    let g2 = Guid::parse("10000000000000000000000000000002").unwrap();
    let g3 = Guid::parse("10000000000000000000000000000003").unwrap();
    let m1 = dummy_model("m1", 2, 1000);
    let m2 = dummy_model("m2", 1, 1000);
    let m3 = dummy_model("m3", 1, 1000);
    let m1_size = super::estimate_model_bytes(&m1);
    let one_size = super::estimate_model_bytes(&m2);
    assert!(
        one_size >= 12_000,
        "estimated bytes should include vertex storage"
    );

    // Budget fits m1 + one single-mesh model, but not all three.
    let budget = m1_size + one_size + 1024;
    let mut cache = super::ModelCache::new(budget);
    cache.insert(g1, m1.clone());
    cache.insert(g2, m2.clone());
    // Touch g1 so g2 becomes LRU.
    assert!(cache.get(g1).is_some());
    cache.insert(g3, m3.clone());
    assert!(cache.get(g2).is_none(), "LRU entry g2 must be evicted");
    assert!(cache.get(g1).is_some(), "MRU entry g1 must remain");
    assert!(cache.get(g3).is_some(), "newly inserted g3 must remain");
    assert!(cache.stats().1 <= budget);

    // Out-of-bounds mesh indices must not trigger premature eviction.
    assert!(!cache.mark_mesh_uploaded(g1, 99));
    assert!(cache.get(g1).is_some());

    // Uploading mesh 0 of 2 keeps g1; uploading mesh 1 evicts g1 immediately.
    assert!(!cache.mark_mesh_uploaded(g1, 0));
    assert!(cache.get(g1).is_some());
    assert!(cache.mark_mesh_uploaded(g1, 1));
    assert!(
        cache.get(g1).is_none(),
        "model must evict once all meshes upload"
    );

    // Warning deduplication survives eviction and clears only on explicit invalidation.
    assert!(cache.mark_warned(g3));
    assert!(!cache.mark_warned(g3));
    cache.invalidate(g3);
    assert!(cache.get(g3).is_none());
    assert!(cache.mark_warned(g3));
    assert!(cache.is_empty());

    // Idle sweep evicts remaining models after idle threshold.
    cache.insert(g2, m2);
    assert_eq!(cache.stats().0, 1);
    assert_eq!(cache.trim_if_idle(std::time::Duration::from_secs(60)), 0);
    assert!(cache.trim_if_idle(std::time::Duration::ZERO) > 0);
    assert!(cache.is_empty());
    assert_eq!(cache.stats(), (0, 0));
}

#[test]
fn audio_meta_cache_round_trips_and_invalidates_bad_version() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-audio-meta-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let info = crate::audio::protocol::AudioClipInfo {
        frames: 48_000,
        channels: 2,
        frequency: 48_000,
        load_type: 1,
        preload: 0,
        load_in_background: 1,
        ambisonic: 0,
        compression_format: 1,
        is_tracker: 0,
    };
    {
        let mut cache = super::AudioMetaCache::load(&dir);
        assert!(cache.get("k1").is_none());
        cache.insert("k1".to_string(), info);
        cache.save().unwrap();
    }
    {
        let cache = super::AudioMetaCache::load(&dir);
        assert_eq!(cache.get("k1"), Some(info));
        assert!(cache.get("missing").is_none());
    }
    // Corrupt file gracefully falls back to empty cache.
    std::fs::write(dir.join(super::AUDIO_META_CACHE_FILE), b"not-postcard").unwrap();
    let fallback = super::AudioMetaCache::load(&dir);
    assert!(fallback.get("k1").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn yaml_docs_cache_hits_and_invalidates_on_scene_prefab_and_postprocessors() {
    let _pp_guard = crate::imported_prefabs::lock_postprocessing_for_tests();
    let dir = std::env::temp_dir().join(format!(
        "unbound-yaml-docs-cache-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();

    let prefab_guid_str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let prefab_guid = Guid::parse(prefab_guid_str).unwrap();
    let prefab_path = assets.join("Prop.prefab");
    let scene_path = assets.join("Main.unity");

    let write_prefab = |label: &str| {
        std::fs::write(
            &prefab_path,
            format!(
                "%YAML 1.1\n--- !u!1 &100\nGameObject:\n  m_Component:\n  - component: {{fileID: 101}}\n  m_Name: Prop\n  m_TagString: {label}\n--- !u!4 &101\nTransform:\n  m_GameObject: {{fileID: 100}}\n  m_Children: []\n  m_Father: {{fileID: 0}}\n"
            ),
        )
        .unwrap();
    };
    write_prefab("OriginalProp");
    std::fs::write(
        assets.join("Prop.prefab.meta"),
        format!("fileFormatVersion: 2\nguid: {prefab_guid_str}\n"),
    )
    .unwrap();
    std::fs::write(
        &scene_path,
        format!(
            "%YAML 1.1\n--- !u!1001 &50\nPrefabInstance:\n  m_Modification:\n    m_TransformParent: {{fileID: 0}}\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {prefab_guid_str}, type: 3}}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        assets.join("Main.unity.meta"),
        "fileFormatVersion: 2\nguid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n",
    )
    .unwrap();

    let mut state = test_runtime_state(&dir, false);
    let prefab_for_loc = prefab_path.clone();
    state.loader = DocumentLoader::new(Box::new(move |g| {
        if g == prefab_guid {
            Some(prefab_for_loc.clone())
        } else {
            None
        }
    }));

    // Model-only postprocessors must NOT block plain .prefab YAML docs caching.
    crate::imported_prefabs::set_postprocessing(true, false);
    let first = super::load_yaml_documents_cached(&state, &scene_path).unwrap();
    assert!(first.starts_with(unbound_scene::BINARY_MAGIC));
    assert!(
        first
            .windows(b"OriginalProp".len())
            .any(|w| w == b"OriginalProp"),
        "flattened scene should include prefab content"
    );
    // Second call serves from on-disk yaml-docs cache even after clearing in-memory PrefabCache.
    state.loader.invalidate(None);
    let cached = super::load_yaml_documents_cached(&state, &scene_path).unwrap();
    assert_eq!(cached, first);
    assert!(!state.loader.is_prefab_cached(prefab_guid));

    // Modifying the transitive prefab invalidates the cached scene entry (different length -> new stamp).
    write_prefab("UpdatedPropWithLongerName");
    state.loader.invalidate(None);
    let updated = super::load_yaml_documents_cached(&state, &scene_path).unwrap();
    assert_ne!(updated, first);
    assert!(
        updated
            .windows(b"UpdatedPropWithLongerName".len())
            .any(|w| w == b"UpdatedPropWithLongerName")
    );

    // Enabling prefab postprocessors bypasses the plain-prefab cache and re-expands.
    crate::imported_prefabs::set_postprocessing(false, true);
    state.loader.invalidate(None);
    let _ = super::load_yaml_documents_cached(&state, &scene_path).unwrap();
    assert!(state.loader.is_prefab_cached(prefab_guid));

    crate::imported_prefabs::set_postprocessing(false, false);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mutex_and_rwlock_recover_after_poison() {
    let m = Arc::new(Mutex::new(10u32));
    let m_clone = Arc::clone(&m);
    let _ = std::thread::spawn(move || {
        let mut guard = m_clone.lock_or_recover();
        *guard = 42;
        panic!("poison mutex");
    })
    .join();
    assert!(m.is_poisoned());
    assert_eq!(*m.lock_or_recover(), 42);
    *m.lock_or_recover() = 99;
    assert_eq!(*m.lock_or_recover(), 99);

    let rw = Arc::new(RwLock::new(String::from("before")));
    let rw_clone = Arc::clone(&rw);
    let _ = std::thread::spawn(move || {
        let mut guard = rw_clone.write_or_recover();
        *guard = String::from("poisoned");
        panic!("poison rwlock");
    })
    .join();
    assert!(rw.is_poisoned());
    assert_eq!(&*rw.read_or_recover(), "poisoned");
    *rw.write_or_recover() = String::from("recovered");
    assert_eq!(&*rw.read_or_recover(), "recovered");
}

#[test]
fn yaml_docs_cache_key_invalidates_on_version_and_source_identity() {
    let scene = Path::new("Assets/Main.unity");
    let prefab_a = Path::new("Assets/Hero.prefab");
    let prefab_b = Path::new("Assets/Enemy.prefab");
    let hash_a = *blake3::hash(b"yaml-a").as_bytes();
    let hash_b = *blake3::hash(b"yaml-b").as_bytes();

    let base = super::yaml_docs_cache_key(scene, &hash_a);
    assert_eq!(
        base,
        super::yaml_docs_cache_key_with_version_and_identity(
            scene,
            &hash_a,
            super::YAML_DOCS_FORMAT_VERSION,
            unbound_source_identity::YAML_SCENE,
        )
    );
    assert_ne!(
        base,
        super::yaml_docs_cache_key_with_version_and_identity(
            scene,
            &hash_a,
            super::YAML_DOCS_FORMAT_VERSION + 1,
            unbound_source_identity::YAML_SCENE,
        )
    );
    assert_ne!(
        base,
        super::yaml_docs_cache_key_with_version_and_identity(
            scene,
            &hash_a,
            super::YAML_DOCS_FORMAT_VERSION,
            "different-yaml-scene-identity",
        )
    );
    assert_ne!(base, super::yaml_docs_cache_key(scene, &hash_b));
    assert_ne!(
        super::yaml_docs_cache_key(prefab_a, &hash_a),
        super::yaml_docs_cache_key(prefab_b, &hash_a)
    );
}

#[test]
fn yaml_docs_session_cache_validates_nonce_postprocess_key_and_db_fingerprint() {
    let _pp_guard = crate::imported_prefabs::lock_postprocessing_for_tests();
    let dir = std::env::temp_dir().join(format!(
        "unbound-yaml-session-cache-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();
    let scene_file = assets.join("Test.unity");
    std::fs::write(&scene_file, "%YAML 1.1\n").unwrap();

    #[cfg(unix)]
    {
        let link_dir = dir.join("ViewAssets");
        std::os::unix::fs::symlink(&assets, &link_dir).unwrap();
        let linked_scene = link_dir.join("Test.unity");
        assert_eq!(
            super::yaml_docs_session_cache_key(&scene_file),
            super::yaml_docs_session_cache_key(&linked_scene)
        );
    }

    let state = test_runtime_state(&dir, false);
    let fp_before = state.db_fingerprint();
    let root_hash = *blake3::hash(b"scene-v1").as_bytes();
    let valid_meta = super::CachedYamlMeta {
        root_hash,
        deps: Vec::new(),
        model_options_key: None,
        db_fingerprint: Some(fp_before),
        session_nonce: Some(state.session_nonce),
        session_epoch: Some(state.session_yaml_epoch.load(Ordering::Acquire)),
        postprocess_key: Some(crate::imported_prefabs::postprocessing_key()),
    };
    assert!(super::cached_yaml_meta_valid(
        &state,
        &valid_meta,
        &root_hash
    ));

    let wrong_nonce = super::CachedYamlMeta {
        session_nonce: Some(state.session_nonce.wrapping_add(1)),
        ..valid_meta.clone()
    };
    assert!(!super::cached_yaml_meta_valid(
        &state,
        &wrong_nonce,
        &root_hash
    ));

    let wrong_pp = super::CachedYamlMeta {
        postprocess_key: Some("stale:pp:hash".to_string()),
        ..valid_meta.clone()
    };
    assert!(!super::cached_yaml_meta_valid(
        &state, &wrong_pp, &root_hash
    ));

    // Bumping session_yaml_epoch invalidates session-scoped metadata.
    state.session_yaml_epoch.fetch_add(1, Ordering::AcqRel);
    assert!(!super::cached_yaml_meta_valid(
        &state,
        &valid_meta,
        &root_hash
    ));
    let refreshed_epoch = super::CachedYamlMeta {
        session_epoch: Some(state.session_yaml_epoch.load(Ordering::Acquire)),
        ..valid_meta.clone()
    };
    assert!(super::cached_yaml_meta_valid(
        &state,
        &refreshed_epoch,
        &root_hash
    ));

    // Mutating AssetDb invalidates the cached db_fingerprint.
    let added_mat = assets.join("New.mat");
    std::fs::write(&added_mat, "%YAML 1.1\n").unwrap();
    state.update_db(false, |db| {
        db.insert(unbound_project::assetdb::Asset {
            guid: Guid(0x1234_5678),
            path: "Assets/New.mat".into(),
            file: added_mat.clone(),
            is_folder: false,
            labels: Vec::new(),
            importer: None,
            bundle: Default::default(),
            execution_order: 0,
            info: Default::default(),
        });
    });
    assert_ne!(fp_before, state.db_fingerprint());
    assert!(!super::cached_yaml_meta_valid(
        &state,
        &refreshed_epoch,
        &root_hash
    ));

    // Model dep with .obj/.mtl, .mask, and set_settings override invalidation.
    let obj_file = assets.join("Crate.obj");
    let mtl_file = assets.join("Crate.mtl");
    let obj_meta = assets.join("Crate.obj.meta");
    let mask_file = assets.join("Upper.mask");
    std::fs::write(&mtl_file, "newmtl Mat\nKd 1 0 0\n").unwrap();
    std::fs::write(
        &obj_file,
        "mtllib Crate.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl Mat\nf 1 2 3\n",
    )
    .unwrap();
    std::fs::write(
        &obj_meta,
        "fileFormatVersion: 2\nguid: 0000000000000000000000000000aaaa\n",
    )
    .unwrap();
    std::fs::write(&mask_file, "%YAML 1.1\n--- !u!319 &31900000\nAvatarMask:\n").unwrap();
    let obj_guid = Guid(0xaaaa);
    let mask_guid = Guid(0xbbbb);
    state.update_db(false, |db| {
        db.insert(unbound_project::assetdb::Asset {
            guid: obj_guid,
            path: "Assets/Crate.obj".into(),
            file: obj_file.clone(),
            is_folder: false,
            labels: Vec::new(),
            importer: None,
            bundle: Default::default(),
            execution_order: 0,
            info: Default::default(),
        });
        db.insert(unbound_project::assetdb::Asset {
            guid: mask_guid,
            path: "Assets/Upper.mask".into(),
            file: mask_file.clone(),
            is_folder: false,
            labels: Vec::new(),
            importer: None,
            bundle: Default::default(),
            execution_order: 0,
            info: Default::default(),
        });
    });
    let entry_key = state
        .imports
        .entry_key(&state.model_importer, &obj_file, &obj_meta)
        .unwrap();
    let mask_hash = state.imports.content_hash_of(&mask_file).ok();
    let model_meta = super::CachedYamlMeta {
        root_hash,
        deps: vec![super::CachedYamlDep::Model {
            guid: obj_guid.0,
            path: obj_file.clone(),
            entry_key: entry_key.clone(),
            mask_deps: vec![super::CachedMaskDep {
                guid: mask_guid.0,
                path: Some(mask_file.clone()),
                hash: mask_hash,
            }],
        }],
        model_options_key: None,
        db_fingerprint: Some(state.db_fingerprint()),
        session_nonce: None,
        session_epoch: None,
        postprocess_key: None,
    };
    assert!(super::cached_yaml_meta_valid(
        &state,
        &model_meta,
        &root_hash
    ));

    // Editing the .mtl dependency invalidates CachedYamlDep::Model.
    std::fs::write(&mtl_file, "newmtl Mat\nKd 0 1 0\n# changed\n").unwrap();
    assert!(!super::cached_yaml_meta_valid(
        &state,
        &model_meta,
        &root_hash
    ));
    let refreshed_entry_key = state
        .imports
        .entry_key(&state.model_importer, &obj_file, &obj_meta)
        .unwrap();
    assert_ne!(entry_key, refreshed_entry_key);

    // Editing a referenced AvatarMask file invalidates mask_deps.
    let model_meta_after_mtl = super::CachedYamlMeta {
        deps: vec![super::CachedYamlDep::Model {
            guid: obj_guid.0,
            path: obj_file.clone(),
            entry_key: refreshed_entry_key,
            mask_deps: vec![super::CachedMaskDep {
                guid: mask_guid.0,
                path: Some(mask_file.clone()),
                hash: mask_hash,
            }],
        }],
        ..model_meta.clone()
    };
    assert!(super::cached_yaml_meta_valid(
        &state,
        &model_meta_after_mtl,
        &root_hash
    ));
    std::fs::write(
        &mask_file,
        "%YAML 1.1\n--- !u!319 &31900000\nAvatarMask:\n  m_Name: Changed\n",
    )
    .unwrap();
    assert!(!super::cached_yaml_meta_valid(
        &state,
        &model_meta_after_mtl,
        &root_hash
    ));

    // Installing an in-memory set_settings override invalidates persistent Model cache
    // and routes build_cacheable_yaml_deps to session-scoped storage.
    let updated_mask_hash = state.imports.content_hash_of(&mask_file).ok();
    let model_meta_clean = super::CachedYamlMeta {
        deps: vec![super::CachedYamlDep::Model {
            guid: obj_guid.0,
            path: obj_file.clone(),
            entry_key: state
                .imports
                .entry_key(&state.model_importer, &obj_file, &obj_meta)
                .unwrap(),
            mask_deps: vec![super::CachedMaskDep {
                guid: mask_guid.0,
                path: Some(mask_file.clone()),
                hash: updated_mask_hash,
            }],
        }],
        ..model_meta_after_mtl
    };
    assert!(super::cached_yaml_meta_valid(
        &state,
        &model_meta_clean,
        &root_hash
    ));
    state
        .imports
        .set_settings(&obj_meta, unbound_yaml::Value::Map(Default::default()))
        .unwrap();
    assert!(!super::cached_yaml_meta_valid(
        &state,
        &model_meta_clean,
        &root_hash
    ));
    let (override_deps, _, needs_session) =
        super::build_cacheable_yaml_deps(&state, &[obj_guid]).unwrap();
    assert!(needs_session);
    assert!(matches!(
        override_deps.as_slice(),
        [super::CachedYamlDep::SessionFile { .. }]
    ));
    state.imports.clear_settings(&obj_meta);
    assert!(super::cached_yaml_meta_valid(
        &state,
        &model_meta_clean,
        &root_hash
    ));

    // yaml-docs-stamp and yaml-docs-stamp-valid round-trip and invalidate on scene disk edit.
    let scene_root_hash = state.imports.content_hash_of(&scene_file).unwrap();
    let scene_key = super::yaml_docs_cache_key(&scene_file, &scene_root_hash);
    super::write_cached_yaml_docs(
        &state,
        &scene_file,
        &scene_key,
        scene_root_hash,
        &[],
        unbound_scene::BINARY_MAGIC,
    );
    let stamp_reply: serde_json::Value = serde_json::from_str(
        &super::yaml_docs_stamp(
            &state,
            &json!({ "path": scene_file.to_string_lossy() }).to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    let token = stamp_reply["token"].as_str().unwrap().to_string();
    let valid_reply: serde_json::Value = serde_json::from_str(
        &super::yaml_docs_stamp_valid(
            &state,
            &json!({ "path": scene_file.to_string_lossy(), "token": token }).to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(valid_reply["valid"], json!(true));
    std::fs::write(&scene_file, "%YAML 1.1\n# modified scene\n").unwrap();
    let invalid_reply: serde_json::Value = serde_json::from_str(
        &super::yaml_docs_stamp_valid(
            &state,
            &json!({ "path": scene_file.to_string_lossy(), "token": token }).to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(invalid_reply["valid"], json!(false));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn small_prefab_variant_is_cached_and_models_prefetch_to_disk() {
    let _pp_guard = crate::imported_prefabs::lock_postprocessing_for_tests();
    let dir =
        std::env::temp_dir().join(format!("unbound-prefab-model-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();

    let base_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let variant_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let obj_a_guid = "cccccccccccccccccccccccccccccccc";
    let obj_b_guid = "dddddddddddddddddddddddddddddddd";
    let root_guid = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

    let base_file = assets.join("Base.prefab");
    std::fs::write(
        &base_file,
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: BaseObj\n  m_Component:\n  - component: {fileID: 200}\n--- !u!4 &200\nTransform:\n  m_GameObject: {fileID: 100}\n",
    )
    .unwrap();
    std::fs::write(
        assets.join("Base.prefab.meta"),
        format!("fileFormatVersion: 2\nguid: {base_guid}\n"),
    )
    .unwrap();

    let variant_file = assets.join("Variant.prefab");
    std::fs::write(
        &variant_file,
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1001 &100100000\nPrefabInstance:\n  m_Modification:\n    m_Modifications:\n    - target: {{fileID: 100, guid: {base_guid}, type: 3}}\n      propertyPath: m_Name\n      value: VariantObj\n      objectReference: {{fileID: 0}}\n  m_SourcePrefab: {{fileID: 100100000, guid: {base_guid}, type: 3}}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        assets.join("Variant.prefab.meta"),
        format!("fileFormatVersion: 2\nguid: {variant_guid}\n"),
    )
    .unwrap();

    let small_anim = assets.join("Tiny.anim");
    std::fs::write(
        &small_anim,
        "%YAML 1.1\n--- !u!74 &7400000\nAnimationClip:\n  m_Name: Tiny\n",
    )
    .unwrap();
    assert!(!super::may_cache_yaml_file(&small_anim));
    assert!(super::may_cache_yaml_file(&variant_file));

    let obj_src = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
    let obj_a = assets.join("MeshA.obj");
    let obj_b = assets.join("MeshB.obj");
    std::fs::write(&obj_a, obj_src).unwrap();
    std::fs::write(&obj_b, obj_src).unwrap();
    std::fs::write(
        assets.join("MeshA.obj.meta"),
        format!("fileFormatVersion: 2\nguid: {obj_a_guid}\nModelImporter:\n  globalScale: 1\n"),
    )
    .unwrap();
    std::fs::write(
        assets.join("MeshB.obj.meta"),
        format!("fileFormatVersion: 2\nguid: {obj_b_guid}\nModelImporter:\n  globalScale: 1\n"),
    )
    .unwrap();

    let root_asset = assets.join("Catalog.asset");
    std::fs::write(
        &root_asset,
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Catalog\n  a: {{fileID: 400000, guid: {obj_a_guid}, type: 3}}\n  b: {{fileID: 400000, guid: {obj_b_guid}, type: 3}}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        assets.join("Catalog.asset.meta"),
        format!("fileFormatVersion: 2\nguid: {root_guid}\n"),
    )
    .unwrap();

    let db = Arc::new(AssetDb::scan(&[unbound_project::assetdb::Root {
        dir: &assets,
        virtual_path: "Assets".into(),
    }]));
    let db_for_locator = db.clone();
    let locator: Locator =
        Box::new(move |guid| db_for_locator.by_guid(guid).map(|a| a.file.clone()));
    let state = RuntimeState {
        project_root: dir.clone(),
        unity_data: dir.clone(),
        asset_roots: vec![(assets.clone(), "Assets".into())],
        scan_roots: vec![assets.clone()],
        editable_roots: vec![assets.clone()],
        read_only: false,
        new_meta_measured: false,
        guid_only_cubes: Default::default(),
        scripted_extensions: RwLock::new(None),
        player_import_ctx: RwLock::new(None),
        release: "6000.0.71f1".into(),
        unity_version: unbound_compat::UnityVersion::new(6000, 0, 71),
        lightmap_encoding_quality: std::collections::BTreeMap::new(),
        hdr_cubemap_encoding_quality: std::collections::BTreeMap::new(),
        startup_new_metas: Mutex::new(Vec::new()),
        font_colr_native_hinting: false,
        new_meta: unbound_assets::new_meta::MetaContext::default(),
        remembered_guids: seed_remembered_guids(&db),
        db: RwLock::new(db),
        db_fingerprint: RwLock::new(None),
        session_nonce: super::next_session_nonce(),
        session_yaml_epoch: AtomicU64::new(0),
        loader: DocumentLoader::new(locator),
        resources: RwLock::new(HashMap::new()),
        texture_mip_biases: Default::default(),
        backend: RwLock::new(Arc::new(NullBackend)),
        imports: AssetCache::new(dir.join("Imports")),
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
        asset_watcher: None,
        has_symlinks: AtomicBool::new(false),
        builtin_shader_roots: Vec::new(),
        builtin_shaders: RwLock::new(None),
        audio_importer: RwLock::new(AudioImporter::default()),
        audio_meta: Mutex::new(AudioMetaCache::load(&dir.join("Imports"))),
        loaded_audio_guids: Mutex::new(HashSet::new()),
        bundle_audio_sources: Mutex::new(HashMap::new()),
        scene_prefetch: Mutex::new(crate::scene_prefetch::ScenePrefetchCache::default()),
        yaml_guid_cache: crate::scene_prefetch::YamlGuidCache::default(),
        loaded_atlas_blobs: RwLock::new(HashSet::new()),
        models: Mutex::new(ModelCache::new(MODEL_CACHE_MAX_BYTES)),
        models_non_empty: AtomicBool::new(false),
        audio: crate::audio::Engine::new(crate::audio::ProjectAudioSettings::default(), false),
        play_mode_atlases: None,
        build_mode_atlases: None,
        sprite_packer_mode: 0,
        build_atlas_index: RwLock::new(None),
        atlas_index: RwLock::new(None),
        atlas_pack_lock: Mutex::new(()),
        atlases: RwLock::new(None),
        traced_texels: Mutex::new(None),
        shader_declarations: RwLock::new(None),
        render_pipeline: RwLock::new(String::new()),
        standalone_pack: None,
    };

    // Small prefab variant (<16 KiB) with a base prefab dependency must be cached on disk.
    let bytes = super::load_yaml_documents_cached(&state, &variant_file).unwrap();
    assert!(bytes.starts_with(unbound_scene::BINARY_MAGIC));
    let root_hash = state.imports.content_hash_of(&variant_file).unwrap();
    assert!(
        super::read_valid_cached_yaml_meta(&state, &variant_file, &root_hash).is_some(),
        "small prefab variant with dependencies should be cached in yaml-docs"
    );
    // Modifying the base prefab must invalidate the cached variant entry.
    std::fs::write(
        &base_file,
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: UpdatedBase\n  m_Component:\n  - component: {fileID: 200}\n--- !u!4 &200\nTransform:\n  m_GameObject: {fileID: 100}\n",
    )
    .unwrap();
    assert!(
        super::read_valid_cached_yaml_meta(&state, &variant_file, &root_hash).is_none(),
        "editing base prefab must invalidate cached variant"
    );

    // Prefetching a root asset referencing >=2 models warms both models into the disk cache.
    let key_a = state
        .imports
        .entry_key(
            &state.model_importer,
            &obj_a,
            &assets.join("MeshA.obj.meta"),
        )
        .unwrap();
    let key_b = state
        .imports
        .entry_key(
            &state.model_importer,
            &obj_b,
            &assets.join("MeshB.obj.meta"),
        )
        .unwrap();
    let model_kind = <unbound_assets::ModelImporter as unbound_assets::Importer>::KIND;
    assert!(!state.imports.has_blob(model_kind, &key_a));
    assert!(!state.imports.has_blob(model_kind, &key_b));
    // A single async request must prepare even one model before it signals readiness.
    // The opportunistic, non-waiting prefetch still skips this small batch.
    let one = [obj_a_guid.to_string()];
    assert!(super::collect_prefetch_assets(&state, &one, false).is_none());
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| super::prefetch_assets_by_guids(&state, &one).unwrap());
        assert_ne!(worker.thread().id(), std::thread::current().id());
        let generation = worker.join().unwrap();
        assert_ne!(generation, 0);
        state.scene_prefetch.lock_or_recover().clear(generation);
    });
    assert!(state.imports.has_blob(model_kind, &key_a));
    assert!(!state.imports.has_blob(model_kind, &key_b));
    let generation = super::prefetch_assets_by_guids(&state, &[root_guid.to_string()]).unwrap();
    assert!(generation > 0);
    assert!(state.imports.has_blob(model_kind, &key_a));
    assert!(state.imports.has_blob(model_kind, &key_b));
    assert!(state.yaml_guid_cache.len() >= 1);

    // Once both models are in the session cache, prefetch skips work cleanly and returns 0.
    {
        let m_a = state
            .imports
            .get_or_import(
                &state.model_importer,
                &obj_a,
                &assets.join("MeshA.obj.meta"),
            )
            .unwrap();
        let m_b = state
            .imports
            .get_or_import(
                &state.model_importer,
                &obj_b,
                &assets.join("MeshB.obj.meta"),
            )
            .unwrap();
        let mut models = state.models.lock_or_recover();
        models.insert(Guid::parse(obj_a_guid).unwrap(), m_a);
        models.insert(Guid::parse(obj_b_guid).unwrap(), m_b);
    }
    assert_eq!(
        super::prefetch_assets_by_guids(&state, &[root_guid.to_string()]).unwrap(),
        0
    );

    // Non-blocking atlas packing returns immediately when atlas_pack_lock is already held
    // (regression guard preventing prefetch pool threads from stalling or deadlocking).
    {
        let _held = state.atlas_pack_lock.lock_or_recover();
        super::ensure_play_mode_atlases_inner(&state, &[Guid::parse(root_guid).unwrap()], false);
    }

    // Prefetched YAML documents with un-preprocessed .prefab deps defer off-main loads and
    // notify OnPreprocessAsset on main-thread consumption.
    {
        use std::sync::atomic::AtomicUsize;
        static PREPROCESS_CALLS: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn stub_preprocess(
            _key: *const u8,
            _len: i32,
            _sink: *mut std::ffi::c_void,
        ) -> i32 {
            PREPROCESS_CALLS.fetch_add(1, Ordering::SeqCst);
            0
        }
        PREPROCESS_CALLS.store(0, Ordering::SeqCst);
        crate::imported_prefabs::set_source(Some(stub_preprocess));
        crate::imported_prefabs::set_postprocessing_full(false, false, true, None);
        let base_guid_parsed = Guid::parse(base_guid).unwrap();
        let base_hash = state.imports.content_hash_of(&base_file).unwrap();
        let base_meta_hash = state
            .imports
            .effective_meta_hash(&assets.join("Base.prefab.meta"));
        let variant_hash = state.imports.content_hash_of(&variant_file).unwrap();
        let (gen_id, _) = state
            .scene_prefetch
            .lock_or_recover()
            .begin_generation_with_token();
        let dep = crate::scene_prefetch::PrefetchedDocDep::File {
            guid: base_guid_parsed,
            path: base_file.clone(),
            hash: base_hash,
            meta_hash: base_meta_hash,
            was_scripted: false,
        };
        state.scene_prefetch.lock_or_recover().insert_documents(
            gen_id,
            variant_file.clone(),
            variant_hash,
            crate::scene_prefetch::PrefetchedDocs {
                bytes: unbound_scene::BINARY_MAGIC.to_vec(),
                deps: vec![dep.clone()],
            },
        );
        // Off-main must not return the prefetched bytes before OnPreprocessAsset runs.
        assert!(
            super::load_yaml_documents_cached_inner(&state, &variant_file, true)
                .unwrap()
                .is_none()
        );
        assert_eq!(PREPROCESS_CALLS.load(Ordering::SeqCst), 0);

        // Re-insert into prefetch cache and consume on main thread: OnPreprocessAsset fires once.
        state.scene_prefetch.lock_or_recover().insert_documents(
            gen_id,
            variant_file.clone(),
            variant_hash,
            crate::scene_prefetch::PrefetchedDocs {
                bytes: unbound_scene::BINARY_MAGIC.to_vec(),
                deps: vec![dep],
            },
        );
        let got = super::load_yaml_documents_cached_inner(&state, &variant_file, false)
            .unwrap()
            .expect("main thread consumes prefetched YAML");
        assert_eq!(got, unbound_scene::BINARY_MAGIC);
        assert_eq!(PREPROCESS_CALLS.load(Ordering::SeqCst), 1);
        assert!(crate::imported_prefabs::is_prefab_preprocessed(
            base_guid_parsed
        ));

        state
            .scene_prefetch
            .lock_or_recover()
            .finish_generation(gen_id);
        crate::imported_prefabs::set_source(None);
        crate::imported_prefabs::set_postprocessing(false, false);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn release_texture_evicts_textures_map_and_handles_rebind_and_stale_handles() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-release-texture-evict-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(dir.join("Assets")).unwrap();
    let state = test_runtime_state(&dir, false);

    let g1 = Guid::parse("10000000000000000000000000000001").unwrap();
    let g2 = Guid::parse("20000000000000000000000000000002").unwrap();

    // 1. Registering two textures populates both forward and reverse indices; releasing one
    //    evicts only that entry without disturbing the other.
    state.register_texture_sprites(101, g1, "TexA".into(), Vec::new(), false);
    state.register_texture_sprites(102, g2, "TexB".into(), Vec::new(), true);
    assert_eq!(state.textures.read_or_recover().len(), 2);
    assert_eq!(state.texture_handles.read_or_recover().len(), 2);

    // Releasing an unknown handle is a safe no-op.
    state.release_texture_entry(999);
    assert_eq!(state.textures.read_or_recover().len(), 2);
    assert_eq!(state.texture_handles.read_or_recover().len(), 2);

    // Releasing handle 101 evicts g1 cleanly; double-release is an idempotent no-op.
    state.release_texture_entry(101);
    assert!(!state.textures.read_or_recover().contains_key(&g1));
    assert!(!state.texture_handles.read_or_recover().contains_key(&101));
    assert!(state.textures.read_or_recover().contains_key(&g2));
    state.release_texture_entry(101);
    assert!(state.textures.read_or_recover().contains_key(&g2));

    // 2. Re-registering the same GUID with a new handle (texture reload) drops the old handle
    //    from the reverse index so releasing the stale old handle does NOT evict the new entry.
    state.register_texture_sprites(103, g2, "TexB_v2".into(), Vec::new(), false);
    assert!(!state.texture_handles.read_or_recover().contains_key(&102));
    assert_eq!(state.texture_handles.read_or_recover().get(&103), Some(&g2));
    state.release_texture_entry(102);
    assert_eq!(
        state
            .textures
            .read_or_recover()
            .get(&g2)
            .map(|t| (t.name.as_str(), t.handle)),
        Some(("TexB_v2", 103))
    );

    // 3. Rebinding a generated texture's handle transfers ownership cleanly, including no-ops
    //    (same handle or missing GUID) and evicting a distinct GUID previously owning the handle.
    state.rebind_texture_handle(104, g2);
    assert!(!state.texture_handles.read_or_recover().contains_key(&103));
    assert_eq!(state.texture_handles.read_or_recover().get(&104), Some(&g2));
    state.release_texture_entry(103);
    assert!(state.textures.read_or_recover().contains_key(&g2));
    state.rebind_texture_handle(104, g2);
    state.rebind_texture_handle(
        999,
        Guid::parse("30000000000000000000000000000003").unwrap(),
    );
    assert_eq!(state.texture_handles.read_or_recover().get(&104), Some(&g2));
    assert!(!state.texture_handles.read_or_recover().contains_key(&999));

    let g3 = Guid::parse("30000000000000000000000000000003").unwrap();
    state.register_texture_sprites(105, g3, "TexC".into(), Vec::new(), false);
    state.rebind_texture_handle(105, g2);
    assert!(!state.textures.read_or_recover().contains_key(&g3));
    assert!(!state.texture_handles.read_or_recover().contains_key(&104));
    assert_eq!(state.texture_handles.read_or_recover().get(&105), Some(&g2));
    assert_eq!(
        state.textures.read_or_recover().get(&g2).map(|t| t.handle),
        Some(105)
    );
    state.rebind_texture_handle(104, g2);

    // 4. Reusing handle 104 for a different GUID cleans up the previous GUID owned by 104.
    state.register_texture_sprites(104, g1, "TexA_reused".into(), Vec::new(), false);
    assert!(!state.textures.read_or_recover().contains_key(&g2));
    assert_eq!(state.textures.read_or_recover().len(), 1);
    assert_eq!(state.texture_handles.read_or_recover().len(), 1);

    // 5. Removing by GUID (generated texture release) cleans up both forward and reverse maps.
    state.remove_texture_by_guid(g1);
    assert!(state.textures.read_or_recover().is_empty());
    assert!(state.texture_handles.read_or_recover().is_empty());
    state.release_texture_entry(104);
    assert!(state.textures.read_or_recover().is_empty());

    // 6. Repeated load/release cycles keep both maps bounded at 0 after cleanup.
    for i in 1u64..=64 {
        let g = Guid(u128::from(i));
        state.register_texture_sprites(1000 + i, g, format!("Tex{i}"), Vec::new(), false);
        state.release_texture_entry(1000 + i);
    }
    assert!(state.textures.read_or_recover().is_empty());
    assert!(state.texture_handles.read_or_recover().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bundle_audio_clips_hydrate_lazily_and_survive_bundle_close() {
    use unbound_assets::bundle::{Archive, Bundle, OpenBundle};
    use unbound_yaml::Value;

    let bundle_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/bundleaudio/Reference/bundles/audio");
    let raw = std::fs::read(&bundle_path).expect("read bundleaudio fixture");
    let opened: serde_json::Value =
        serde_json::from_str(&crate::bundles::open(&raw, 0).expect("open audio bundle")).unwrap();
    let bundle_id = opened["id"].as_u64().unwrap();
    let serialized_file = opened["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["serialized"].as_bool() == Some(true))
        .expect("serialized file in audio bundle")["path"]
        .as_str()
        .unwrap()
        .to_string();

    // Inspect AudioClip (class_id 83) entries directly from the archive to extract bundle audio keys.
    let parsed = OpenBundle::new(Archive::from_bundle(Bundle::parse(&raw).unwrap()));
    let docs = parsed.archive.documents(&serialized_file).unwrap();
    let mut keys: Vec<(String, String)> = Vec::new();
    for doc in &docs {
        if doc.class_id != 83 {
            continue;
        }
        let Value::Map(map) = &doc.body else { continue };
        let name = map
            .get("m_Name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let Some(Value::Map(res)) = map.get("m_Resource") else {
            continue;
        };
        let Some(source) = res.get("m_Source").and_then(Value::as_str) else {
            continue;
        };
        let stream = source.rsplit('/').next().unwrap_or(source);
        let offset = res
            .get("m_Offset")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let size = res
            .get("m_Size")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let subsound = map
            .get("m_SubsoundIndex")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        if !stream.is_empty() && size > 0 {
            keys.push((
                name,
                format!("bundle:{bundle_id}/{stream}:{offset}:{size}:{subsound}"),
            ));
        }
    }
    assert!(
        !keys.is_empty(),
        "expected AudioClip entries in bundleaudio fixture"
    );

    let dir = std::env::temp_dir().join(format!(
        "unbound-bundle-audio-lazy-{}-{}",
        std::process::id(),
        super::next_session_nonce()
    ));
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();
    let db = Arc::new(AssetDb::scan(&[unbound_project::assetdb::Root {
        dir: &assets,
        virtual_path: "Assets".into(),
    }]));
    let db_for_locator = db.clone();
    let locator: Locator =
        Box::new(move |guid| db_for_locator.by_guid(guid).map(|a| a.file.clone()));
    let state = RuntimeState {
        project_root: dir.clone(),
        unity_data: dir.clone(),
        asset_roots: vec![(assets.clone(), "Assets".into())],
        scan_roots: vec![assets.clone()],
        editable_roots: vec![assets.clone()],
        read_only: false,
        new_meta_measured: false,
        guid_only_cubes: Default::default(),
        scripted_extensions: RwLock::new(None),
        player_import_ctx: RwLock::new(None),
        release: "6000.0.71f1".into(),
        unity_version: unbound_compat::UnityVersion::new(6000, 0, 71),
        lightmap_encoding_quality: std::collections::BTreeMap::new(),
        hdr_cubemap_encoding_quality: std::collections::BTreeMap::new(),
        startup_new_metas: Mutex::new(Vec::new()),
        font_colr_native_hinting: false,
        new_meta: unbound_assets::new_meta::MetaContext::default(),
        remembered_guids: seed_remembered_guids(&db),
        db: RwLock::new(db),
        db_fingerprint: RwLock::new(None),
        session_nonce: super::next_session_nonce(),
        session_yaml_epoch: AtomicU64::new(0),
        loader: DocumentLoader::new(locator),
        resources: RwLock::new(HashMap::new()),
        texture_mip_biases: Default::default(),
        backend: RwLock::new(Arc::new(NullBackend)),
        imports: AssetCache::new(dir.join("Imports")),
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
        asset_watcher: None,
        has_symlinks: AtomicBool::new(false),
        builtin_shader_roots: Vec::new(),
        builtin_shaders: RwLock::new(None),
        audio_importer: RwLock::new(AudioImporter::default()),
        audio_meta: Mutex::new(AudioMetaCache::load(&dir.join("Imports"))),
        loaded_audio_guids: Mutex::new(HashSet::new()),
        bundle_audio_sources: Mutex::new(HashMap::new()),
        scene_prefetch: Mutex::new(crate::scene_prefetch::ScenePrefetchCache::default()),
        yaml_guid_cache: crate::scene_prefetch::YamlGuidCache::default(),
        loaded_atlas_blobs: RwLock::new(HashSet::new()),
        models: Mutex::new(ModelCache::new(MODEL_CACHE_MAX_BYTES)),
        models_non_empty: AtomicBool::new(false),
        audio: crate::audio::Engine::new(crate::audio::ProjectAudioSettings::default(), false),
        play_mode_atlases: None,
        build_mode_atlases: None,
        sprite_packer_mode: 0,
        build_atlas_index: RwLock::new(None),
        atlas_index: RwLock::new(None),
        atlas_pack_lock: Mutex::new(()),
        atlases: RwLock::new(None),
        traced_texels: Mutex::new(None),
        shader_declarations: RwLock::new(None),
        render_pipeline: RwLock::new(String::new()),
        standalone_pack: None,
    };

    // Capture expected decoded samples while the bundle is open, then import lazily.
    // Unsupported clips (e.g. <32 kHz FMOD Vorbis) must still fail loudly at import time.
    let mut expected = Vec::new();
    let mut unsupported_count = 0usize;
    let mut total_compressed_bytes = 0usize;
    let mut total_eager_pcm_bytes = 0usize;
    for (idx, (name, key)) in keys.iter().enumerate() {
        let handle = 700_000 + idx as u64;
        match crate::bundles::audio(key) {
            Err(_) => {
                assert!(
                    super::media::import_bundle_audio_into(&state, handle, key).is_err(),
                    "unsupported bundle clip {name} must still fail loudly at import time"
                );
                assert!(
                    !state
                        .bundle_audio_sources
                        .lock_or_recover()
                        .contains_key(&handle),
                    "failed import for {name} must not retain FSB5 bytes"
                );
                unsupported_count += 1;
                continue;
            }
            Ok(decoded) => {
                total_eager_pcm_bytes += decoded.samples.len() * std::mem::size_of::<f32>();
                let info = super::media::import_bundle_audio_into(&state, handle, key)
                    .unwrap_or_else(|e| panic!("lazy import for {name}: {e:#}"));
                let expected_frames = decoded.samples.len() / decoded.channels.max(1);
                assert_eq!(info.frames as usize, expected_frames, "frames for {name}");
                assert_eq!(
                    info.channels as usize, decoded.channels,
                    "channels for {name}"
                );
                assert_eq!(info.frequency as u32, decoded.rate, "rate for {name}");
                total_compressed_bytes += state
                    .bundle_audio_sources
                    .lock_or_recover()
                    .get(&handle)
                    .map_or(0, |(b, _)| b.len());
                expected.push((handle, name.clone(), key.clone(), decoded));
            }
        }
    }
    assert!(
        !expected.is_empty(),
        "expected supported clips in bundleaudio"
    );
    assert!(
        unsupported_count > 0,
        "expected unsupported <32 kHz Vorbis control in bundleaudio"
    );

    // 1. Regression assertion: unplayed AssetBundle clips retain 0 decoded PCM bytes, and their
    //    retained compact FSB5 slices are strictly smaller than eager decoded PCM.
    assert_eq!(
        state.audio.clip_memory().1,
        0,
        "unplayed AssetBundle clips must hold 0 PCM bytes"
    );
    assert!(
        total_compressed_bytes < total_eager_pcm_bytes,
        "compact FSB5 retention ({total_compressed_bytes} B) should be smaller than eager PCM ({total_eager_pcm_bytes} B)"
    );

    // Prepare twice (an overlapping forced getter), cancel one and close the archive.
    // A brand new handle can now import only if the worker actually read the stream.
    let key = &expected[0].2;
    std::thread::scope(|scope| {
        scope
            .spawn(|| super::media::prepare_bundle_audio(key))
            .join()
            .unwrap();
    });
    super::media::prepare_bundle_audio(key);
    super::media::release_bundle_audio(key);
    crate::bundles::close(bundle_id);
    let info = super::media::import_bundle_audio_into(&state, 800_000, key).unwrap();
    assert_eq!(info.frequency as u32, expected[0].3.rate);
    assert_eq!(state.audio.clip_memory().1, 0);
    state.release_bundle_audio_source(800_000);
    state.audio.release_clip(800_000);
    super::media::release_bundle_audio(key);
    assert!(super::media::import_bundle_audio_into(&state, 800_001, key).is_err());

    // 3. Positive control: every clip still hydrates identically after AssetBundle.Unload(false),
    //    frees PCM back to 0 on UnloadAudioData, re-hydrates cleanly, and survives AudioSettings.Reset.
    for (handle, name, key, decoded) in &expected {
        assert!(
            super::media::load_bundle_audio_into(&state, *handle).unwrap(),
            "hydrate after Unload(false) for {name}"
        );
        assert!(
            state.audio.clip_memory().1 > 0,
            "hydrated clip {name} should occupy PCM bytes"
        );
        let probe_len = decoded.samples.len().min(64);
        let mut actual = vec![0.0f32; probe_len];
        assert!(state.audio.clip_data(*handle, 0, &mut actual, false));
        assert_eq!(
            &actual[..],
            &decoded.samples[..probe_len],
            "hydrated samples mismatch for {name}"
        );

        let (unloaded, freed) = state.audio.unload_clip_samples(*handle);
        drop(freed);
        assert!(unloaded, "UnloadAudioData must free PCM for {name}");
        assert_eq!(
            state.audio.clip_memory().1,
            0,
            "PCM bytes must return to 0 after UnloadAudioData for {name}"
        );

        // Re-hydrate after UnloadAudioData -> identical samples.
        assert!(super::media::load_bundle_audio_into(&state, *handle).unwrap());
        let mut rehydrated = vec![0.0f32; probe_len];
        assert!(state.audio.clip_data(*handle, 0, &mut rehydrated, false));
        assert_eq!(rehydrated, actual);

        // Simulate AudioSettings.Reset reloading an unloaded bundle's clip handle.
        let reset_info = super::media::import_bundle_audio_into(&state, *handle, key)
            .unwrap_or_else(|e| panic!("reset reload for {name}: {e:#}"));
        assert_eq!(reset_info.channels as usize, decoded.channels);
        assert_eq!(state.audio.clip_memory().1, 0);

        // Releasing the clip frees both mixer entry and retained FSB5 source.
        state.release_bundle_audio_source(*handle);
        state.audio.release_clip(*handle);
    }
    assert!(state.bundle_audio_sources.lock_or_recover().is_empty());
    assert_eq!(state.audio.clip_memory(), (0, 0));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scene_prefetch_plan_is_non_blocking_and_execution_respects_cancellation() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_scene_prefetch_async_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();

    let obj_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let scene_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let obj_file = assets.join("Prop.obj");
    std::fs::write(&obj_file, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
    std::fs::write(
        assets.join("Prop.obj.meta"),
        format!(
            "fileFormatVersion: 2\nguid: {obj_guid}\nModelImporter:\n  serializedVersion: 22200\n"
        ),
    )
    .unwrap();
    let scene_file = assets.join("Level.unity");
    std::fs::write(
        &scene_file,
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Root\n--- !u!33 &2\nMeshFilter:\n  m_Mesh: {{fileID: 4300000, guid: {obj_guid}, type: 3}}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        assets.join("Level.unity.meta"),
        format!("fileFormatVersion: 2\nguid: {scene_guid}\nDefaultImporter:\n"),
    )
    .unwrap();

    let state = test_runtime_state(&dir, false);
    let model_key = state
        .imports
        .entry_key(
            &state.model_importer,
            &obj_file,
            &assets.join("Prop.obj.meta"),
        )
        .unwrap();
    let model_kind = <unbound_assets::ModelImporter as unbound_assets::Importer>::KIND;

    // 1. Planning returns preload GUIDs immediately without blocking on disk import or atlas_pack_lock.
    {
        let _held_atlas = state.atlas_pack_lock.lock_or_recover();
        let plan = super::plan_scene_prefetch(&state, "Assets/Level.unity").expect("scene plan");
        assert!(
            plan.preload_guids.iter().any(|g| g == obj_guid),
            "preload_guids must include referenced model"
        );
        assert!(
            !state.imports.has_blob(model_kind, &model_key),
            "planning must not synchronously import assets"
        );

        // 2. Cancelled generation before execution skips all disk imports and finishes cleanly.
        let (cancelled_gen, cancel) = state
            .scene_prefetch
            .lock_or_recover()
            .begin_generation_with_token();
        state.scene_prefetch.lock_or_recover().clear(cancelled_gen);
        assert!(cancel.is_cancelled());
        super::execute_scene_prefetch_plan(&state, cancelled_gen, &cancel, plan, true);
        assert!(
            !state.imports.has_blob(model_kind, &model_key),
            "cancelled scene prefetch must skip disk imports"
        );
    }

    // 3. Uncancelled execution warms both the model cache and scene document prefetch cache.
    let plan2 = super::plan_scene_prefetch(&state, "Assets/Level.unity").expect("scene plan 2");
    let (gen2, cancel2) = state
        .scene_prefetch
        .lock_or_recover()
        .begin_generation_with_token();
    super::execute_scene_prefetch_plan(&state, gen2, &cancel2, plan2, false);
    assert!(
        state.imports.has_blob(model_kind, &model_key),
        "uncancelled scene prefetch must warm referenced model"
    );

    // 4. Meta/bundle/raw keys skip cleanly without creating a generation.
    assert!(super::plan_scene_prefetch(&state, "bundle:1:scene").is_none());
    assert!(super::plan_scene_prefetch(&state, "meta:foo").is_none());
    assert!(super::plan_scene_prefetch(&state, "raw:bar").is_none());

    let _ = std::fs::remove_dir_all(&dir);
}
