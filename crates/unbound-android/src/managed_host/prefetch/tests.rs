use super::super::{
    AndroidPackManifest, NativeBuffer, UMESH_LRU_CACHE_MAX_ENTRIES, UMESH_MRU_CACHE_MAX_BYTES,
    UmeshBytesLru, register_extracted_assets, tests::EXTRACTED_ASSETS_TEST_LOCK,
    trim_native_caches, unbound_android_call, unbound_android_free_buffer,
    unbound_android_load_documents,
};
use super::*;

fn scene(owner: &Prefetch) -> u64 {
    owner.begin_scene(owner.request_scene()).unwrap()
}

fn queue_doc(owner: &Prefetch, generation: u64, name: &str) -> bool {
    let mut batch = PrefetchBatch::new(generation);
    batch.push(AndroidPrefetchTask::Doc {
        generation,
        pack_path: name.into(),
        local_file: PathBuf::from(name),
        follow_depth: 1,
    });
    owner.enqueue(batch, HashSet::from([name.into()]), HashSet::new())
}

fn put_texture(owner: &Prefetch, generation: u64, guid: &str, data: Vec<u8>) {
    owner.insert_texture(
        generation,
        guid.into(),
        unbound_render::protocol::owned::Texture {
            data,
            ..Default::default()
        },
        ImportedTextureInfo::default(),
    );
}

#[test]
fn delayed_scene_lookup_cannot_replace_a_new_scene_or_survive_clear() {
    let owner = Prefetch::default();
    let delayed = owner.load_scene_root(|| {
        // A second request resolves and publishes while the first lookup is still in flight.
        owner
            .load_scene_root(|| Some(("scene.udoc".into(), vec![2])))
            .unwrap();
        Some(("scene.udoc".into(), vec![1]))
    });
    assert!(delayed.is_none());
    assert_eq!(owner.take_doc("scene.udoc").unwrap(), [2]);
    let cancelled = owner.load_scene_root(|| {
        owner.clear(0);
        Some(("old.udoc".into(), vec![3]))
    });
    assert!(cancelled.is_none());
    assert!(owner.take_doc("old.udoc").is_none());
}

#[test]
fn late_prefetch_results_are_discarded_after_scene_switch() {
    let owner = Prefetch::default();
    let old = scene(&owner);
    // Pause a worker after dequeue, then finish the same resources for the new scene first.
    assert!(queue_doc(&owner, old, "shared.udoc"));
    let in_flight = owner.state.lock().unwrap().queue.pop_front().unwrap();
    let slow_root = owner.request_scene();
    let current = scene(&owner);
    assert_eq!(owner.begin_scene(slow_root), None);
    assert!(owner.cancelled(old));
    assert!(!owner.cancelled(current));

    owner.insert_doc(current, "shared.udoc".into(), vec![2, 3]);
    put_texture(&owner, current, "shared", vec![4, 5, 6]);
    let late = in_flight.generation();
    owner.insert_doc(late, "shared.udoc".into(), vec![1]);
    put_texture(&owner, late, "shared", vec![1]);
    owner.insert_doc(late, "old.udoc".into(), vec![1]);
    put_texture(&owner, late, "old", vec![1]);
    assert!(!queue_doc(&owner, late, "follow.udoc"));
    {
        let st = owner.state.lock().unwrap();
        assert_eq!(st.scene_generation, current);
        assert!(st.queue.is_empty());
        assert!(st.dispatched_docs.is_empty());
        assert_eq!((st.doc_bytes, st.texture_bytes), (2, 3));
        assert_eq!((st.docs.len(), st.textures.len()), (1, 1));
    }
    assert_eq!(owner.take_doc("shared.udoc").unwrap(), [2, 3]);
    assert_eq!(owner.take_texture("shared").unwrap().0.data, [4, 5, 6]);
    assert_eq!(owner.clear(0), 0);
}

#[test]
fn rapid_scene_switches_enforce_cancellation_and_memory_limits() {
    let owner = Prefetch::default();
    let mut previous = scene(&owner);
    for _ in 0..4 {
        assert!(queue_doc(&owner, previous, "old.udoc"));
        owner.mark_texture_consumed("current");
        let current = scene(&owner);
        assert!(owner.cancelled(previous));
        assert!(!owner.cancelled(current));
        assert!(queue_doc(&owner, current, "current.udoc"));
        // Fill each independent budget exactly, then exceed it by a byte.
        owner.insert_doc(
            current,
            "large".into(),
            vec![0; ANDROID_PREFETCH_DOCS_MAX_BYTES - 1],
        );
        owner.insert_doc(current, "last".into(), vec![1]);
        owner.insert_doc(current, "over".into(), vec![2]);
        put_texture(
            &owner,
            current,
            "current",
            vec![0; ANDROID_PREFETCH_TEXTURE_MAX_BYTES - 1],
        );
        put_texture(&owner, current, "last", vec![3]);
        put_texture(&owner, current, "over", vec![4]);
        assert_eq!(owner.clear(previous), 0);
        {
            let mut st = owner.state.lock().unwrap();
            assert_eq!(st.queue.len(), 1);
            assert_eq!(st.queue[0].generation(), current);
            assert_eq!(st.dispatched_docs.len(), 1);
            assert!(!st.reserve_doc(current, "current.udoc"));
            for index in 1..ANDROID_PREFETCH_MAX_DOCS {
                assert!(st.reserve_doc(current, &format!("{index}.udoc")));
            }
            assert!(!st.reserve_doc(current, "over.udoc"));
            assert_eq!(st.doc_bytes, ANDROID_PREFETCH_DOCS_MAX_BYTES);
            assert_eq!(st.texture_bytes, ANDROID_PREFETCH_TEXTURE_MAX_BYTES);
            assert!(!st.docs.contains_key("over"));
            assert!(!st.textures.contains_key("over"));
        }
        assert_eq!(owner.take_doc("last").unwrap(), [1]);
        assert_eq!(owner.take_texture("last").unwrap().0.data, [3]);
        previous = current;
    }
    let pending = owner.request_scene();
    assert_eq!(
        owner.clear(0),
        ANDROID_PREFETCH_DOCS_MAX_BYTES + ANDROID_PREFETCH_TEXTURE_MAX_BYTES - 2
    );
    assert!(owner.cancelled(previous));
    assert_eq!(owner.begin_scene(pending), None);
    assert_eq!(owner.clear(0), 0);
    let st = owner.state.lock().unwrap();
    assert!(st.queue.is_empty() && st.dispatched_docs.is_empty());
    assert_eq!((st.doc_bytes, st.texture_bytes), (0, 0));
}

#[test]
fn asset_preload_can_overlap_a_scene_without_replacing_newer_results() {
    let owner = Prefetch::default();
    let preload = owner.next_asset_generation();
    let current = scene(&owner);
    assert!(!owner.cancelled(preload));
    owner.insert_doc(preload, "preload".into(), vec![1, 2]);
    owner.insert_doc(current, "shared".into(), vec![3]);
    put_texture(&owner, current, "shared", vec![4]);
    owner.insert_doc(preload, "shared".into(), vec![5]);
    put_texture(&owner, preload, "shared", vec![6]);
    assert_eq!(owner.clear(preload), 2);
    assert!(!owner.cancelled(current));
    assert_eq!(owner.take_doc("shared").unwrap(), [3]);
    assert_eq!(owner.take_texture("shared").unwrap().0.data, [4]);
}

#[test]
fn android_follow_prefetch_orders_docs_textures_audio_and_respects_cancel_and_cap() {
    let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = trim_native_caches();

    let guid_tex_bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1u8];
    let guid_audio_bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2u8];
    let guid_doc_bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3u8];
    let guid_tex = "00000000000000000000000000000001";
    let guid_audio = "00000000000000000000000000000002";
    let guid_doc = "00000000000000000000000000000003";
    let mut manifest = AndroidPackManifest::default();
    manifest
        .asset_index
        .push(crate::asset_pack::PackedAssetEntry {
            guid: guid_tex.to_string(),
            unity_path: "Assets/Tex.png".to_string(),
            pack_path: "assets/Assets/Tex.png.utex".to_string(),
            kind: "texture".to_string(),
            main_file_id: 2800000,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        });
    manifest
        .asset_index
        .push(crate::asset_pack::PackedAssetEntry {
            guid: guid_audio.to_string(),
            unity_path: "Assets/Bgm.ogg".to_string(),
            pack_path: "assets/Assets/Bgm.ogg".to_string(),
            kind: "audio".to_string(),
            main_file_id: 8300000,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        });
    manifest
        .asset_index
        .push(crate::asset_pack::PackedAssetEntry {
            guid: guid_doc.to_string(),
            unity_path: "Assets/Stage.prefab".to_string(),
            pack_path: "assets/Assets/Stage.prefab.udoc".to_string(),
            kind: "yaml".to_string(),
            main_file_id: 100000,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        });
    register_extracted_assets(PathBuf::from("/tmp/unbound-follow-test"), &manifest);

    let generation = prefetch().next_asset_generation();
    let guids = [guid_tex_bytes, guid_audio_bytes, guid_doc_bytes];
    let mut tasks = VecDeque::new();
    prefetch()
        .collect_follow_tasks(generation, &guids, 1)
        .enqueue_into(&mut tasks);
    assert_eq!(tasks.len(), 3);
    assert!(matches!(tasks[0], AndroidPrefetchTask::Doc { .. }));
    assert!(matches!(tasks[1], AndroidPrefetchTask::Texture { .. }));
    assert!(matches!(tasks[2], AndroidPrefetchTask::Audio { .. }));

    // Deduplication control: a second follow pass in the same generation must not re-enqueue
    // already-dispatched docs, textures, or audio assets.
    let duplicate = prefetch().collect_follow_tasks(generation, &guids, 1);
    assert!(
        duplicate.is_empty(),
        "repeated follow pass in same generation must deduplicate doc, texture, and audio tasks"
    );

    // Control: cancelling the generation drops follow tasks and clears dispatched sets.
    prefetch().clear(generation);
    let cancelled = prefetch().collect_follow_tasks(generation, &guids, 1);
    assert!(cancelled.is_empty());
    {
        let st = prefetch().state.lock().unwrap();
        assert!(
            !st.dispatched_docs.contains_key(&generation),
            "cancelled generation must not be re-inserted into dispatched_docs"
        );
        assert!(
            !st.dispatched_assets.contains_key(&generation),
            "cancelled generation must not retain dispatched_assets"
        );
    }

    register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
}

#[test]
fn android_scene_prefetch_warms_udoc_and_textures_handles_offmain_and_clears() {
    let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = std::env::temp_dir().join(format!(
        "unbound_android_scene_prefetch_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("scenes")).unwrap();
    std::fs::create_dir_all(tmp.join("assets/Assets")).unwrap();

    let tex_guid = "11111111111111111111111111111111";
    let mat_guid = "22222222222222222222222222222222";
    let scene_pack = "scenes/Stage.unity.udoc";
    let mat_pack = "assets/Assets/Stage.mat.udoc";
    let tex_pack = "assets/Assets/Stage.png.utex";

    let rgba = [255u8, 64, 32, 255].repeat(4 * 4);
    let utex =
        unbound_bundle::utex::encode(unbound_bundle::utex::UtexFormat::Rgba8, true, 4, 4, &rgba)
            .unwrap();
    std::fs::write(tmp.join(tex_pack), &utex).unwrap();

    let mat_docs = vec![unbound_yaml::Document {
        class_id: 21,
        file_id: 2100000,
        stripped: false,
        type_name: "Material".into(),
        body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![(
            "m_Tex".into(),
            unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                (
                    "fileID".into(),
                    unbound_yaml::Value::Scalar("2800000".into()),
                ),
                ("guid".into(), unbound_yaml::Value::Scalar(tex_guid.into())),
            ])),
        )])),
    }];
    let mat_uyb = unbound_scene::encode_documents(&mat_docs);
    std::fs::write(
        tmp.join(mat_pack),
        unbound_bundle::udoc::encode(&mat_uyb).unwrap(),
    )
    .unwrap();

    let scene_docs = vec![unbound_yaml::Document {
        class_id: 23,
        file_id: 1001,
        stripped: false,
        type_name: "MeshRenderer".into(),
        body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![(
            "m_Mat".into(),
            unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                (
                    "fileID".into(),
                    unbound_yaml::Value::Scalar("2100000".into()),
                ),
                ("guid".into(), unbound_yaml::Value::Scalar(mat_guid.into())),
            ])),
        )])),
    }];
    let scene_uyb = unbound_scene::encode_documents(&scene_docs);
    std::fs::write(
        tmp.join(scene_pack),
        unbound_bundle::udoc::encode(&scene_uyb).unwrap(),
    )
    .unwrap();

    let manifest = AndroidPackManifest {
        scenes: vec![crate::asset_pack::PackedSceneEntry {
            build_index: 0,
            unity_path: "Assets/Scenes/Stage.unity".into(),
            pack_path: scene_pack.into(),
        }],
        asset_index: vec![
            crate::asset_pack::PackedAssetEntry {
                guid: tex_guid.into(),
                unity_path: "Assets/Stage.png".into(),
                pack_path: tex_pack.into(),
                kind: "texture".into(),
                main_file_id: 2800000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            crate::asset_pack::PackedAssetEntry {
                guid: mat_guid.into(),
                unity_path: "Assets/Stage.mat".into(),
                pack_path: mat_pack.into(),
                kind: "material".into(),
                main_file_id: 2100000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
        ],
        ..Default::default()
    };
    register_extracted_assets(tmp.clone(), &manifest);

    // Verify Arc sharing in register_extracted_assets.
    {
        let table = extracted_assets().lock().unwrap_or_else(|e| e.into_inner());
        let by_g = table.by_guid.get(tex_guid).unwrap();
        let by_p = table.by_path.get("assets/stage.png").unwrap();
        assert!(Arc::ptr_eq(by_g, by_p));
    }

    let call_rpc = |method: &str, req: &str| -> (i32, String) {
        let mut buf = NativeBuffer::empty();
        let rc = unsafe {
            unbound_android_call(
                method.as_ptr(),
                method.len() as i32,
                req.as_ptr(),
                req.len() as i32,
                &mut buf,
            )
        };
        let body = if !buf.data.is_null() && buf.length > 0 {
            let s = unsafe { std::slice::from_raw_parts(buf.data, buf.length as usize) };
            String::from_utf8_lossy(s).into_owned()
        } else {
            String::new()
        };
        unsafe { unbound_android_free_buffer(buf) };
        (rc, body)
    };

    // 1. scene-prefetch caches root scene .udoc immediately and asynchronously warms mat .udoc
    //    + transitively referenced Stage.png texture (depth 1 hop).
    let (rc, body) = call_rpc(
        "scene-prefetch",
        r#"{"key":"Assets/Scenes/Stage.unity","packAtlases":true}"#,
    );
    assert_eq!(rc, 0, "scene-prefetch failed: {body}");
    let resp: serde_json::Value = serde_json::from_str(&body).unwrap();
    let gen1 = resp["generation"].as_u64().unwrap();
    assert!(gen1 > 0);
    assert_eq!(resp["guids"], serde_json::json!([mat_guid]));
    assert_eq!(resp["warmPrefabs"], serde_json::json!([]));

    // Wait up to 2s for background worker to decode mat .udoc and follow texture hop.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut tex_prefetched = false;
    while std::time::Instant::now() < deadline {
        if prefetch()
            .state
            .lock()
            .ok()
            .is_some_and(|st| st.textures.contains_key(tex_guid))
        {
            tex_prefetched = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        tex_prefetched,
        "background worker must follow .udoc material hop and prefetch texture"
    );

    // 2. offmain: load_documents consumes the cached scene .udoc cleanly.
    let offmain_key = "offmain:Assets/Scenes/Stage.unity";
    let mut doc_buf = NativeBuffer::empty();
    let doc_rc = unsafe {
        unbound_android_load_documents(offmain_key.as_ptr(), offmain_key.len() as i32, &mut doc_buf)
    };
    assert_eq!(doc_rc, 0);
    let loaded_bytes = if !doc_buf.data.is_null() && doc_buf.length > 0 {
        unsafe { std::slice::from_raw_parts(doc_buf.data, doc_buf.length as usize) }.to_vec()
    } else {
        Vec::new()
    };
    unsafe { unbound_android_free_buffer(doc_buf) };
    assert_eq!(loaded_bytes, scene_uyb);

    // 3. take_prefetched_android_texture consumes texture and decrements byte counter.
    let (gpu_tex, info) = prefetch().take_texture(tex_guid).unwrap();
    assert_eq!(gpu_tex.width, 4);
    assert_eq!(info.height, 4);
    assert_eq!(
        prefetch().state.lock().unwrap().texture_bytes,
        0,
        "taking prefetched texture must decrement byte counter"
    );

    // 4. assets-prefetch warms texture directly and scene-prefetch-clear evicts it.
    let (rc2, body2) = call_rpc(
        "assets-prefetch",
        &format!(r#"{{"guids":["{}"]}}"#, tex_guid.to_ascii_uppercase()),
    );
    assert_eq!(rc2, 0, "assets-prefetch failed: {body2}");
    let gen2 = serde_json::from_str::<serde_json::Value>(&body2).unwrap()["generation"]
        .as_u64()
        .unwrap();
    assert!(gen2 > gen1);

    let deadline2 = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline2 {
        if prefetch()
            .state
            .lock()
            .ok()
            .is_some_and(|st| st.textures.contains_key(tex_guid))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        prefetch()
            .state
            .lock()
            .unwrap()
            .textures
            .contains_key(tex_guid)
    );

    let (rc_clr, clr_body) = call_rpc(
        "scene-prefetch-clear",
        &format!(r#"{{"generation":{gen2}}}"#),
    );
    assert_eq!(rc_clr, 0);
    assert_eq!(clr_body, "true");
    assert!(prefetch().state.lock().unwrap().textures.is_empty());
    assert_eq!(prefetch().state.lock().unwrap().texture_bytes, 0);

    register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn scene_prefetch_walks_multi_hop_prefabs_umesh_prioritizes_docs_and_skips_consumed_textures() {
    let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = trim_native_caches();

    let tmp = std::env::temp_dir().join(format!(
        "unbound-android-prefetch-multihop-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("assets")).unwrap();

    let make_ref_doc = |class_id: i32, file_id: i64, type_name: &str, guid: &str| {
        let docs = vec![unbound_yaml::Document {
            class_id,
            file_id,
            stripped: false,
            type_name: type_name.into(),
            body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![(
                "m_Ref".into(),
                unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                    ("fileID".into(), unbound_yaml::Value::Scalar("1001".into())),
                    ("guid".into(), unbound_yaml::Value::Scalar(guid.into())),
                ])),
            )])),
        }];
        unbound_scene::encode_documents(&docs)
    };

    // 1. Unit check for doc-first queue ordering: newly pushed Doc tasks jump ahead of queued
    //    Texture / UmeshDocs / Audio tasks while preserving batch order.
    let dummy_asset = Arc::new(IndexedAsset {
        guid: "11111111111111111111111111111111".into(),
        unity_path: "Assets/T.png".into(),
        pack_path: "assets/t.png".into(),
        local_file: tmp.join("assets/t.png"),
        kind: "texture".into(),
        main_file_id: 2800000,
        main_name: None,
        texture: None,
        audio: None,
    });
    let mut q = VecDeque::new();
    q.push_back(AndroidPrefetchTask::Texture {
        generation: 1,
        asset: Arc::clone(&dummy_asset),
    });
    let mut batch = PrefetchBatch::new(1);
    batch.push(AndroidPrefetchTask::Doc {
        generation: 1,
        pack_path: "assets/doc_a.udoc".into(),
        local_file: tmp.join("assets/doc_a.udoc"),
        follow_depth: 2,
    });
    batch.push(AndroidPrefetchTask::Doc {
        generation: 1,
        pack_path: "assets/doc_b.udoc".into(),
        local_file: tmp.join("assets/doc_b.udoc"),
        follow_depth: 2,
    });
    batch.push(AndroidPrefetchTask::UmeshDocs {
        generation: 1,
        guid: "model_guid".into(),
        pack_path: "assets/model.umesh".into(),
        local_file: tmp.join("assets/model.umesh"),
        follow_depth: 1,
    });
    batch.enqueue_into(&mut q);
    let order: Vec<&str> = q
        .iter()
        .map(|t| match t {
            AndroidPrefetchTask::Doc { pack_path, .. } => pack_path.as_str(),
            AndroidPrefetchTask::UmeshDocs { pack_path, .. } => pack_path.as_str(),
            AndroidPrefetchTask::UmeshPayload { .. } => "mesh_payload",
            AndroidPrefetchTask::Texture { .. } => "texture",
            AndroidPrefetchTask::Audio { .. } => "audio",
        })
        .collect();
    assert_eq!(
        order,
        vec![
            "assets/doc_a.udoc",
            "assets/doc_b.udoc",
            "texture",
            "assets/model.umesh"
        ],
        "Doc tasks must jump ahead of queued Texture tasks in batch order"
    );

    // 2. Build a 4-hop chain (Scene -> Prefab -> NestedPrefab -> Material -> DeepTexture)
    //    plus a `.umesh` branch (Scene -> Model.umesh -> ModelTex) and a direct ConsumedTex.
    let deep_tex_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let model_tex_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let consumed_tex_guid = "cccccccccccccccccccccccccccccccc";
    let mat_guid = "dddddddddddddddddddddddddddddddd";
    let nested_prefab_guid = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    let root_prefab_guid = "11111111111111111111111111111112";
    let model_guid = "22222222222222222222222222222223";

    let png_img = image::RgbaImage::from_pixel(4, 4, image::Rgba([0x20, 0x80, 0xE0, 0xFF]));
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(png_img)
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    std::fs::write(tmp.join("assets/deep.png"), &png_bytes).unwrap();
    std::fs::write(tmp.join("assets/model.png"), &png_bytes).unwrap();
    std::fs::write(tmp.join("assets/consumed.png"), &png_bytes).unwrap();

    let mat_uyb = make_ref_doc(21, 2100000, "Material", deep_tex_guid);
    std::fs::write(
        tmp.join("assets/mat.udoc"),
        unbound_bundle::udoc::encode(&mat_uyb).unwrap(),
    )
    .unwrap();
    let nested_uyb = make_ref_doc(1, 1001, "GameObject", mat_guid);
    std::fs::write(
        tmp.join("assets/nested.udoc"),
        unbound_bundle::udoc::encode(&nested_uyb).unwrap(),
    )
    .unwrap();
    let root_prefab_uyb = make_ref_doc(1, 1001, "GameObject", nested_prefab_guid);
    std::fs::write(
        tmp.join("assets/root_prefab.udoc"),
        unbound_bundle::udoc::encode(&root_prefab_uyb).unwrap(),
    )
    .unwrap();

    // Build a real `.umesh` container whose docs blob references `model_tex_guid`.
    let model_uyb = make_ref_doc(23, 1001, "MeshRenderer", model_tex_guid);
    let umesh_blob = unbound_bundle::umesh::encode(1001, &model_uyb, &[]).unwrap();
    std::fs::write(tmp.join("assets/car.umesh"), &umesh_blob).unwrap();

    let scene_docs = vec![unbound_yaml::Document {
        class_id: 1001,
        file_id: 1,
        stripped: false,
        type_name: "PrefabInstance".into(),
        body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
            (
                "m_SourcePrefab".into(),
                unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                    ("fileID".into(), unbound_yaml::Value::Scalar("1001".into())),
                    (
                        "guid".into(),
                        unbound_yaml::Value::Scalar(root_prefab_guid.into()),
                    ),
                ])),
            ),
            (
                "m_Model".into(),
                unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                    ("fileID".into(), unbound_yaml::Value::Scalar("1001".into())),
                    (
                        "guid".into(),
                        unbound_yaml::Value::Scalar(model_guid.into()),
                    ),
                ])),
            ),
            (
                "m_DirectTex".into(),
                unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                    (
                        "fileID".into(),
                        unbound_yaml::Value::Scalar("2800000".into()),
                    ),
                    (
                        "guid".into(),
                        unbound_yaml::Value::Scalar(consumed_tex_guid.into()),
                    ),
                ])),
            ),
        ])),
    }];
    let scene_uyb = unbound_scene::encode_documents(&scene_docs);
    std::fs::write(
        tmp.join("assets/level.udoc"),
        unbound_bundle::udoc::encode(&scene_uyb).unwrap(),
    )
    .unwrap();

    let entry =
        |guid: &str, unity: &str, pack: &str, kind: &str| crate::asset_pack::PackedAssetEntry {
            guid: guid.into(),
            unity_path: unity.into(),
            pack_path: pack.into(),
            kind: kind.into(),
            main_file_id: 1001,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        };
    let manifest = AndroidPackManifest {
        scenes: vec![crate::asset_pack::PackedSceneEntry {
            build_index: 0,
            unity_path: "Assets/Scenes/Level.unity".into(),
            pack_path: "assets/level.udoc".into(),
        }],
        asset_index: vec![
            entry(
                deep_tex_guid,
                "Assets/Deep.png",
                "assets/deep.png",
                "texture",
            ),
            entry(
                model_tex_guid,
                "Assets/Model.png",
                "assets/model.png",
                "texture",
            ),
            entry(
                consumed_tex_guid,
                "Assets/Consumed.png",
                "assets/consumed.png",
                "texture",
            ),
            entry(mat_guid, "Assets/Mat.mat", "assets/mat.udoc", "material"),
            entry(
                nested_prefab_guid,
                "Assets/Nested.prefab",
                "assets/nested.udoc",
                "prefab",
            ),
            entry(
                root_prefab_guid,
                "Assets/Root.prefab",
                "assets/root_prefab.udoc",
                "prefab",
            ),
            entry(model_guid, "Assets/Car.fbx", "assets/car.umesh", "model"),
        ],
        ..Default::default()
    };
    register_extracted_assets(tmp.clone(), &manifest);

    let call_rpc = |method: &str, req: &str| -> (i32, String) {
        let mut buf = NativeBuffer::empty();
        let rc = unsafe {
            unbound_android_call(
                method.as_ptr(),
                method.len() as i32,
                req.as_ptr(),
                req.len() as i32,
                &mut buf,
            )
        };
        let body = if !buf.data.is_null() && buf.length > 0 {
            let s = unsafe { std::slice::from_raw_parts(buf.data, buf.length as usize) };
            String::from_utf8_lossy(s).into_owned()
        } else {
            String::new()
        };
        unsafe { unbound_android_free_buffer(buf) };
        (rc, body)
    };

    let (rc, body) = call_rpc(
        "scene-prefetch",
        r#"{"key":"Assets/Scenes/Level.unity","packAtlases":true}"#,
    );
    assert_eq!(rc, 0, "scene-prefetch failed: {body}");
    let gen1 = serde_json::from_str::<serde_json::Value>(&body).unwrap()["generation"]
        .as_u64()
        .unwrap();
    assert!(gen1 > 0);

    // Wait for background workers to walk all 3 hops (Scene -> RootPrefab -> NestedPrefab ->
    // Material -> DeepTexture) AND warm Car.umesh docs + ModelTex.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut ready = false;
    while std::time::Instant::now() < deadline {
        if prefetch().state.lock().ok().is_some_and(|st| {
            st.textures.contains_key(deep_tex_guid)
                && st.textures.contains_key(model_tex_guid)
                && st.docs.contains_key("assets/car.umesh")
        }) {
            ready = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        ready,
        "multi-hop scene-prefetch must warm deep prefab->material->texture AND .umesh docs->texture"
    );

    // Consuming the prefetched `.umesh` via unbound_android_load_documents succeeds cleanly
    // and drains its prefetched doc entry.
    let model_key = "Assets/Car.fbx";
    let mut doc_buf = NativeBuffer::empty();
    let doc_rc = unsafe {
        unbound_android_load_documents(model_key.as_ptr(), model_key.len() as i32, &mut doc_buf)
    };
    assert_eq!(doc_rc, 0);
    let loaded_model_uyb = if !doc_buf.data.is_null() && doc_buf.length > 0 {
        unsafe { std::slice::from_raw_parts(doc_buf.data, doc_buf.length as usize) }.to_vec()
    } else {
        Vec::new()
    };
    unsafe { unbound_android_free_buffer(doc_buf) };
    assert_eq!(loaded_model_uyb, model_uyb);
    assert!(
        !prefetch()
            .state
            .lock()
            .unwrap()
            .docs
            .contains_key("assets/car.umesh"),
        "loading prefetched .umesh docs must consume its cache entry"
    );

    // 3. Anti-collision consumed-texture skip: mark `consumed_tex_guid` as already imported in
    //    the active generation, verify worker insert skips it, then clear generation and verify
    //    a later generation can prefetch it again (e.g. after UnloadUnusedAssets).
    let _ = prefetch().take_texture(consumed_tex_guid);
    let (reused_tex, reused_info) = prefetch().take_texture(deep_tex_guid).unwrap();
    prefetch().mark_texture_consumed(consumed_tex_guid);
    prefetch().insert_texture(gen1, consumed_tex_guid.into(), reused_tex, reused_info);
    assert!(
        !prefetch()
            .state
            .lock()
            .unwrap()
            .textures
            .contains_key(consumed_tex_guid),
        "already-consumed texture in active generation must not be retained in prefetch cache"
    );

    let _ = call_rpc(
        "scene-prefetch-clear",
        &format!(r#"{{"generation":{gen1}}}"#),
    );
    let (rc2, body2) = call_rpc(
        "assets-prefetch",
        &format!(r#"{{"guids":["{consumed_tex_guid}"]}}"#),
    );
    assert_eq!(rc2, 0, "second assets-prefetch failed: {body2}");
    let deadline2 = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut reprefetched = false;
    while std::time::Instant::now() < deadline2 {
        if prefetch()
            .state
            .lock()
            .ok()
            .is_some_and(|st| st.textures.contains_key(consumed_tex_guid))
        {
            reprefetched = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        reprefetched,
        "after clearing prior generation, a subsequent generation must be able to prefetch the texture again"
    );

    // 4. Multi-entry UmeshBytesLru holds multiple small models within the 4 MiB ceiling and
    //    evicts oldest entries cleanly without exceeding the budget.
    let mut lru = UmeshBytesLru::default();
    for i in 0..10usize {
        lru.insert(
            format!("assets/m{i}.umesh"),
            Arc::new(vec![i as u8; 256 * 1024]),
        );
    }
    assert_eq!(lru.entries.len(), UMESH_LRU_CACHE_MAX_ENTRIES);
    assert_eq!(lru.total_bytes, UMESH_LRU_CACHE_MAX_ENTRIES * 256 * 1024);
    assert!(lru.get("assets/m0.umesh").is_none());
    assert!(lru.get("assets/m9.umesh").is_some());
    // Inserting a 3 MiB entry evicts older 256 KiB entries to stay <= 4 MiB.
    lru.insert(
        "assets/big.umesh".into(),
        Arc::new(vec![0xFF; 3 * 1024 * 1024]),
    );
    assert!(lru.total_bytes <= UMESH_MRU_CACHE_MAX_BYTES);
    assert!(lru.get("assets/big.umesh").is_some());
    let before_clear = lru.total_bytes;
    assert!(before_clear > 0);
    assert_eq!(lru.clear(), before_clear);
    assert!(lru.entries.is_empty());
    assert_eq!(lru.total_bytes, 0);

    let _ = trim_native_caches();
    register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn scene_prefetch_walks_six_hop_config_chain_and_enforces_raised_caps() {
    let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = trim_native_caches();

    assert_eq!(ANDROID_PREFETCH_TEXTURE_MAX_BYTES, 128 * 1024 * 1024);
    assert_eq!(ANDROID_PREFETCH_DOCS_MAX_BYTES, 48 * 1024 * 1024);
    assert_eq!(ANDROID_PREFETCH_MESH_MAX_BYTES, 48 * 1024 * 1024);
    assert_eq!(ANDROID_PREFETCH_MAX_DOCS, 2048);
    assert_eq!(ANDROID_PREFETCH_FOLLOW_DEPTH, 6);
    assert_eq!(ANDROID_PREFETCH_MAX_REPORTED_GUIDS, 1024);

    let tmp = std::env::temp_dir().join(format!(
        "unbound-android-prefetch-6hop-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("assets")).unwrap();

    let make_refs_doc = |refs: &[(&str, &str)]| {
        let fields: Vec<(String, unbound_yaml::Value)> = refs
            .iter()
            .map(|(k, guid)| {
                (
                    (*k).to_string(),
                    unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                        ("fileID".into(), unbound_yaml::Value::Scalar("1001".into())),
                        ("guid".into(), unbound_yaml::Value::Scalar((*guid).into())),
                    ])),
                )
            })
            .collect();
        let docs = vec![unbound_yaml::Document {
            class_id: 114,
            file_id: 11400000,
            stripped: false,
            type_name: "MonoBehaviour".into(),
            body: unbound_yaml::Value::Map(unbound_yaml::Map::from(fields)),
        }];
        unbound_bundle::udoc::encode(&unbound_scene::encode_documents(&docs)).unwrap()
    };

    let rgba = [128u8, 200, 64, 255].repeat(4 * 4);
    let utex =
        unbound_bundle::utex::encode(unbound_bundle::utex::UtexFormat::Rgba8, true, 4, 4, &rgba)
            .unwrap();

    // Scene -> D1 (depth 6) -> D2 (5) -> D3 (4) -> D4 (3) -> D5 (2) -> D6 (1) -> D7 (0) -> Tex7 (not reached)
    // D6 (follow_depth=1) collects Tex6 (reached at hop 6!) and D7 (follow_depth=0).
    // D7 has follow_depth=0 so Tex7 (hop 7) must NOT be reached.
    // D1 and D2 both reference SharedTex to verify dedup across hops.
    let doc_guids = [
        "10000000000000000000000000000001",
        "10000000000000000000000000000002",
        "10000000000000000000000000000003",
        "10000000000000000000000000000004",
        "10000000000000000000000000000005",
        "10000000000000000000000000000006",
        "10000000000000000000000000000007",
    ];
    let tex6_guid = "20000000000000000000000000000006";
    let tex7_guid = "20000000000000000000000000000007";
    let shared_tex_guid = "20000000000000000000000000000099";

    std::fs::write(tmp.join("assets/tex6.utex"), &utex).unwrap();
    std::fs::write(tmp.join("assets/tex7.utex"), &utex).unwrap();
    std::fs::write(tmp.join("assets/shared.utex"), &utex).unwrap();

    std::fs::write(
        tmp.join("assets/scene.udoc"),
        make_refs_doc(&[("m_Next", doc_guids[0])]),
    )
    .unwrap();
    std::fs::write(
        tmp.join("assets/d1.udoc"),
        make_refs_doc(&[("m_Next", doc_guids[1]), ("m_Shared", shared_tex_guid)]),
    )
    .unwrap();
    std::fs::write(
        tmp.join("assets/d2.udoc"),
        make_refs_doc(&[("m_Next", doc_guids[2]), ("m_Shared", shared_tex_guid)]),
    )
    .unwrap();
    std::fs::write(
        tmp.join("assets/d3.udoc"),
        make_refs_doc(&[("m_Next", doc_guids[3])]),
    )
    .unwrap();
    std::fs::write(
        tmp.join("assets/d4.udoc"),
        make_refs_doc(&[("m_Next", doc_guids[4])]),
    )
    .unwrap();
    std::fs::write(
        tmp.join("assets/d5.udoc"),
        make_refs_doc(&[("m_Next", doc_guids[5])]),
    )
    .unwrap();
    std::fs::write(
        tmp.join("assets/d6.udoc"),
        make_refs_doc(&[("m_Next", doc_guids[6]), ("m_Tex", tex6_guid)]),
    )
    .unwrap();
    std::fs::write(
        tmp.join("assets/d7.udoc"),
        make_refs_doc(&[("m_Tex", tex7_guid)]),
    )
    .unwrap();

    let entry =
        |guid: &str, unity: &str, pack: &str, kind: &str| crate::asset_pack::PackedAssetEntry {
            guid: guid.into(),
            unity_path: unity.into(),
            pack_path: pack.into(),
            kind: kind.into(),
            main_file_id: 11400000,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        };
    let mut asset_index = vec![
        entry(tex6_guid, "Assets/Tex6.png", "assets/tex6.utex", "texture"),
        entry(tex7_guid, "Assets/Tex7.png", "assets/tex7.utex", "texture"),
        entry(
            shared_tex_guid,
            "Assets/Shared.png",
            "assets/shared.utex",
            "texture",
        ),
    ];
    for (i, guid) in doc_guids.iter().enumerate() {
        let idx = i + 1;
        asset_index.push(entry(
            guid,
            &format!("Assets/D{idx}.asset"),
            &format!("assets/d{idx}.udoc"),
            "yaml",
        ));
    }
    let manifest = AndroidPackManifest {
        scenes: vec![crate::asset_pack::PackedSceneEntry {
            build_index: 0,
            unity_path: "Assets/Scenes/Deep.unity".into(),
            pack_path: "assets/scene.udoc".into(),
        }],
        asset_index,
        ..Default::default()
    };
    register_extracted_assets(tmp.clone(), &manifest);

    let mut buf = NativeBuffer::empty();
    let method = "scene-prefetch";
    let req = r#"{"key":"Assets/Scenes/Deep.unity","packAtlases":true}"#;
    let rc = unsafe {
        unbound_android_call(
            method.as_ptr(),
            method.len() as i32,
            req.as_ptr(),
            req.len() as i32,
            &mut buf,
        )
    };
    assert_eq!(rc, 0);
    unsafe { unbound_android_free_buffer(buf) };

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut reached = false;
    while std::time::Instant::now() < deadline {
        if prefetch().state.lock().ok().is_some_and(|st| {
            st.textures.contains_key(tex6_guid)
                && st.textures.contains_key(shared_tex_guid)
                && st.docs.contains_key("assets/d7.udoc")
        }) {
            reached = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        reached,
        "6-hop deep config chain must warm hop-6 texture, shared texture, and d7 doc"
    );
    // Allow brief drain time then confirm hop-7 texture beyond follow depth was NOT walked.
    std::thread::sleep(std::time::Duration::from_millis(30));
    assert!(
        !prefetch()
            .state
            .lock()
            .unwrap()
            .textures
            .contains_key(tex7_guid),
        "hop-7 texture beyond ANDROID_PREFETCH_FOLLOW_DEPTH must stay bounded"
    );

    let _ = trim_native_caches();
    register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn scene_prefetch_warms_umesh_payloads_and_adopts_native_boot_prefetch() {
    let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = trim_native_caches();

    let tmp = std::env::temp_dir().join(format!(
        "unbound-android-prefetch-umesh-boot-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("assets")).unwrap();

    let mesh_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let preload_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    // Build a valid `.umesh` container with 1 sub-mesh payload (3 vertices, 1 triangle).
    fn b64_encode(input: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        for chunk in input.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
            let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
            let v = (b0 << 16) | (b1 << 8) | b2;
            out.push(T[((v >> 18) & 63) as usize] as char);
            out.push(T[((v >> 12) & 63) as usize] as char);
            out.push(if chunk.len() > 1 {
                T[((v >> 6) & 63) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                T[(v & 63) as usize] as char
            } else {
                '='
            });
        }
        out
    }
    let mut pos_bytes = Vec::new();
    for pos in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        for c in pos {
            pos_bytes.extend_from_slice(&c.to_le_bytes());
        }
    }
    let mut idx_bytes = Vec::new();
    for idx in [0u32, 1, 2] {
        idx_bytes.extend_from_slice(&idx.to_le_bytes());
    }
    let mesh_json = serde_json::json!({
        "positions": b64_encode(&pos_bytes),
        "submeshes": [b64_encode(&idx_bytes)],
    })
    .to_string()
    .into_bytes();

    let model_docs = vec![unbound_yaml::Document {
        class_id: 43,
        file_id: 4300000,
        stripped: false,
        type_name: "Mesh".into(),
        body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![])),
    }];
    let umesh_bytes = unbound_bundle::umesh::encode(
        4300000,
        &unbound_scene::encode_documents(&model_docs),
        &[mesh_json],
    )
    .unwrap();
    std::fs::write(tmp.join("assets/model.umesh"), &umesh_bytes).unwrap();

    let scene_docs = vec![unbound_yaml::Document {
        class_id: 33,
        file_id: 3300000,
        stripped: false,
        type_name: "MeshFilter".into(),
        body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![(
            "m_Mesh".into(),
            unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                (
                    "fileID".into(),
                    unbound_yaml::Value::Scalar("4300000".into()),
                ),
                ("guid".into(), unbound_yaml::Value::Scalar(mesh_guid.into())),
            ])),
        )])),
    }];
    let scene_udoc =
        unbound_bundle::udoc::encode(&unbound_scene::encode_documents(&scene_docs)).unwrap();
    std::fs::write(tmp.join("assets/boot.udoc"), &scene_udoc).unwrap();

    let preload_udoc = unbound_bundle::udoc::encode(&unbound_scene::encode_documents(&[
        unbound_yaml::Document {
            class_id: 114,
            file_id: 11400000,
            stripped: false,
            type_name: "MonoBehaviour".into(),
            body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![])),
        },
    ]))
    .unwrap();
    std::fs::write(tmp.join("assets/preload.udoc"), &preload_udoc).unwrap();

    let entry =
        |guid: &str, unity: &str, pack: &str, kind: &str| crate::asset_pack::PackedAssetEntry {
            guid: guid.into(),
            unity_path: unity.into(),
            pack_path: pack.into(),
            kind: kind.into(),
            main_file_id: 4300000,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        };
    let asset_index = vec![
        entry(
            mesh_guid,
            "Assets/Models/Cube.fbx",
            "assets/model.umesh",
            "model",
        ),
        entry(
            preload_guid,
            "Assets/Preload.asset",
            "assets/preload.udoc",
            "yaml",
        ),
    ];
    let manifest = AndroidPackManifest {
        scenes: vec![crate::asset_pack::PackedSceneEntry {
            build_index: 0,
            unity_path: "Assets/Scenes/Boot.unity".into(),
            pack_path: "assets/boot.udoc".into(),
        }],
        asset_index,
        ..Default::default()
    };
    register_extracted_assets(tmp.clone(), &manifest);

    // 1. Start early native boot prefetch (simulating pre-PrepareDomain native preboot).
    start_native_boot_prefetch(&manifest);

    // Wait until both the model's `.umesh` doc AND parsed `owned::Mesh` payload are warmed.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut warmed = false;
    while std::time::Instant::now() < deadline {
        if prefetch().state.lock().ok().is_some_and(|st| {
            st.docs.contains_key("assets/boot.udoc")
                && st.docs.contains_key("assets/model.umesh")
                && st.meshes.contains_key(&(mesh_guid.to_string(), 0))
                && st.mesh_bytes > 0
        }) {
            warmed = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        warmed,
        "native boot prefetch must warm boot scene doc, .umesh doc, and parsed .umesh payload"
    );

    // 2. Simulate PlayerLoopDriver.Boot issuing `assets-prefetch` for preloaded assets before
    //    `BeginBootScenePrefetch` calls `scene-prefetch`, then clearing the preload generation.
    let preload_gen = start_assets_prefetch_for_guids(&[preload_guid.to_string()]);
    assert!(preload_gen > 0);

    let adopted =
        handle_android_scene_prefetch(r#"{"key":"Assets/Scenes/Boot.unity","packAtlases":true}"#)
            .unwrap();
    let adopted_json: serde_json::Value = serde_json::from_str(&adopted).unwrap();
    let boot_gen = adopted_json["generation"].as_u64().unwrap();
    assert!(
        boot_gen > preload_gen,
        "adopting warm boot scene after intervening assets-prefetch must promote its generation ({boot_gen} > {preload_gen})"
    );

    // Clearing the earlier preload generation must NOT evict the promoted boot scene or its mesh!
    let _ = prefetch().clear(preload_gen);
    assert!(
        prefetch()
            .state
            .lock()
            .unwrap()
            .docs
            .contains_key("assets/boot.udoc"),
        "clearing preload_gen must preserve promoted boot scene doc"
    );
    let taken_mesh = prefetch()
        .take_mesh(mesh_guid, 0)
        .expect("prefetched .umesh payload must survive preload clear and be consumable");
    assert_eq!(taken_mesh.positions.len(), 3);
    assert_eq!(taken_mesh.indices, vec![0, 1, 2]);
    assert_eq!(prefetch().state.lock().unwrap().mesh_bytes, 0);

    // Clearing boot_gen cleans up the remaining boot scene doc.
    let _ = prefetch().clear(boot_gen);
    assert!(
        !prefetch()
            .state
            .lock()
            .unwrap()
            .docs
            .contains_key("assets/boot.udoc")
    );

    let _ = trim_native_caches();
    register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
    let _ = std::fs::remove_dir_all(&tmp);
}
