//! Realistic multi-scene shared-prefab + multi-thousand-asset benchmark and permanent
//! compression-ratio + lossless-round-trip regression test for `UYB3` + `UDP1` `.udocpack`.

use std::time::Instant;

use unbound_bundle::udocpack::{ChunkCodec, UdocPackBuilder, UdocPackConfig, UdocPackReader};
use unbound_scene::{
    decode_documents, encode_documents, encode_documents_v2, strip_standalone_editor_fields,
};
use unbound_yaml::{Document, Map, Value};

fn map(entries: Vec<(&str, Value)>) -> Value {
    Value::Map(Map::from(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect::<Vec<_>>(),
    ))
}

fn s(v: &str) -> Value {
    Value::Scalar(v.to_string())
}

fn null_ref() -> Value {
    map(vec![("fileID", s("0"))])
}

fn ext_ref(file_id: i64, guid: &str, ty: i32) -> Value {
    map(vec![
        ("fileID", s(&file_id.to_string())),
        ("guid", s(guid)),
        ("type", s(&ty.to_string())),
    ])
}

fn vec3(x: f32, y: f32, z: f32) -> Value {
    map(vec![
        ("x", s(&x.to_string())),
        ("y", s(&y.to_string())),
        ("z", s(&z.to_string())),
    ])
}

fn quat(x: f32, y: f32, z: f32, w: f32) -> Value {
    map(vec![
        ("x", s(&x.to_string())),
        ("y", s(&y.to_string())),
        ("z", s(&z.to_string())),
        ("w", s(&w.to_string())),
    ])
}

fn deflate6_len(bytes: &[u8]) -> usize {
    let encoded = unbound_bundle::udoc::encode_compact(bytes).unwrap();
    if encoded.starts_with(unbound_bundle::udoc::UDOC_DEFLATE_MAGIC)
        || encoded.starts_with(unbound_bundle::udoc::UDOC_LZ4_MAGIC)
    {
        encoded.len() - 8
    } else {
        encoded.len()
    }
}

/// Builds a realistic flattened scene with 15 shared prefab instances (carrying editor-only
/// `PrefabInstance.m_Modification` records + standard `GameObject`/`Transform`/`MeshFilter`/
/// `MeshRenderer`/`BoxCollider`/`MonoBehaviour` components) plus scene-unique objects.
fn build_synthetic_scene(scene_idx: usize) -> Vec<Document> {
    let mut docs = Vec::with_capacity(200);
    let mut next_id = 100_000i64 + (scene_idx as i64) * 1000;

    for inst in 0..15usize {
        let prefab_kind = inst % 5;
        let prefab_guid = format!("a1b2c3d4e5f60718293a4b5c6d7e{prefab_kind:04x}");
        let mesh_guid = format!("11223344556677889900aabbccdd{prefab_kind:04x}");
        let mat_guid = format!("99887766554433221100ffeeddcc{prefab_kind:04x}");
        let script_guid = format!("deadbeefcafebabe0123456789ab{prefab_kind:04x}");

        let pi_id = next_id;
        next_id += 1;

        // Already-applied PrefabInstance doc with realistic m_Modification overrides.
        let mut mods = Vec::with_capacity(12);
        for m in 0..12 {
            mods.push(map(vec![
                ("target", ext_ref(400000 + m as i64, &prefab_guid, 3)),
                (
                    "propertyPath",
                    s(&format!("m_LocalPosition.{}", ["x", "y", "z"][m % 3])),
                ),
                (
                    "value",
                    s(&format!(
                        "{:.3}",
                        (scene_idx as f32) * 1.5 + (inst as f32) * 0.25 + (m as f32) * 0.1
                    )),
                ),
                ("objectReference", null_ref()),
            ]));
        }
        docs.push(Document {
            class_id: 1001,
            file_id: pi_id,
            stripped: false,
            type_name: "PrefabInstance".into(),
            body: map(vec![
                ("m_ObjectHideFlags", s("0")),
                ("serializedVersion", s("2")),
                (
                    "m_Modification",
                    map(vec![
                        ("serializedVersion", s("3")),
                        ("m_TransformParent", null_ref()),
                        ("m_Modifications", Value::Seq(mods)),
                        ("m_RemovedComponents", Value::Seq(vec![])),
                        ("m_RemovedGameObjects", Value::Seq(vec![])),
                        ("m_AddedGameObjects", Value::Seq(vec![])),
                        ("m_AddedComponents", Value::Seq(vec![])),
                    ]),
                ),
                ("m_SourcePrefab", ext_ref(100100000, &prefab_guid, 3)),
            ]),
        });

        // 2 child objects per prefab instance: each has GameObject + Transform + MeshFilter +
        // MeshRenderer + BoxCollider + MonoBehaviour (12 docs per instance).
        for child in 0..2usize {
            let go_id = next_id;
            let tr_id = next_id + 1;
            let mf_id = next_id + 2;
            let mr_id = next_id + 3;
            let col_id = next_id + 4;
            let mb_id = next_id + 5;
            next_id += 6;

            let pi_ref = map(vec![("fileID", s(&pi_id.to_string()))]);
            let src_ref = ext_ref(1000 + (child as i64) * 10, &prefab_guid, 3);
            let go_ref = map(vec![("fileID", s(&go_id.to_string()))]);

            docs.push(Document {
                class_id: 1,
                file_id: go_id,
                stripped: false,
                type_name: "GameObject".into(),
                body: map(vec![
                    ("m_ObjectHideFlags", s("0")),
                    ("m_CorrespondingSourceObject", src_ref.clone()),
                    ("m_PrefabInstance", pi_ref.clone()),
                    ("m_PrefabAsset", null_ref()),
                    ("serializedVersion", s("6")),
                    (
                        "m_Component",
                        Value::Seq(vec![
                            map(vec![(
                                "component",
                                map(vec![("fileID", s(&tr_id.to_string()))]),
                            )]),
                            map(vec![(
                                "component",
                                map(vec![("fileID", s(&mf_id.to_string()))]),
                            )]),
                            map(vec![(
                                "component",
                                map(vec![("fileID", s(&mr_id.to_string()))]),
                            )]),
                            map(vec![(
                                "component",
                                map(vec![("fileID", s(&col_id.to_string()))]),
                            )]),
                            map(vec![(
                                "component",
                                map(vec![("fileID", s(&mb_id.to_string()))]),
                            )]),
                        ]),
                    ),
                    ("m_Layer", s("0")),
                    ("m_Name", s(&format!("Prefab_{prefab_kind}_Part_{child}"))),
                    ("m_TagString", s("Untagged")),
                    ("m_Icon", null_ref()),
                    ("m_NavMeshLayer", s("0")),
                    ("m_StaticEditorFlags", s("0")),
                    ("m_IsActive", s("1")),
                ]),
            });

            let px = (inst as f32) * 2.5 + (child as f32) * 0.5;
            let py = (scene_idx as f32) * 0.125;
            let pz = (prefab_kind as f32) * -1.25;
            docs.push(Document {
                class_id: 4,
                file_id: tr_id,
                stripped: false,
                type_name: "Transform".into(),
                body: map(vec![
                    ("m_ObjectHideFlags", s("0")),
                    ("m_CorrespondingSourceObject", src_ref.clone()),
                    ("m_PrefabInstance", pi_ref.clone()),
                    ("m_PrefabAsset", null_ref()),
                    ("m_GameObject", go_ref.clone()),
                    ("serializedVersion", s("2")),
                    ("m_LocalRotation", quat(0.0, 0.0, 0.0, 1.0)),
                    ("m_LocalPosition", vec3(px, py, pz)),
                    ("m_LocalScale", vec3(1.0, 1.0, 1.0)),
                    ("m_ConstrainProportionsScale", s("0")),
                    ("m_Children", Value::Seq(vec![])),
                    ("m_Father", null_ref()),
                    ("m_LocalEulerAnglesHint", vec3(0.0, 0.0, 0.0)),
                ]),
            });

            docs.push(Document {
                class_id: 33,
                file_id: mf_id,
                stripped: false,
                type_name: "MeshFilter".into(),
                body: map(vec![
                    ("m_ObjectHideFlags", s("0")),
                    ("m_CorrespondingSourceObject", src_ref.clone()),
                    ("m_PrefabInstance", pi_ref.clone()),
                    ("m_PrefabAsset", null_ref()),
                    ("m_GameObject", go_ref.clone()),
                    ("m_Mesh", ext_ref(4300000, &mesh_guid, 3)),
                ]),
            });

            docs.push(Document {
                class_id: 23,
                file_id: mr_id,
                stripped: false,
                type_name: "MeshRenderer".into(),
                body: map(vec![
                    ("m_ObjectHideFlags", s("0")),
                    ("m_CorrespondingSourceObject", src_ref.clone()),
                    ("m_PrefabInstance", pi_ref.clone()),
                    ("m_PrefabAsset", null_ref()),
                    ("m_GameObject", go_ref.clone()),
                    ("m_Enabled", s("1")),
                    ("m_CastShadows", s("1")),
                    ("m_ReceiveShadows", s("1")),
                    ("m_DynamicOccludee", s("1")),
                    ("m_StaticShadowCaster", s("0")),
                    ("m_MotionVectors", s("1")),
                    ("m_LightProbeUsage", s("1")),
                    ("m_ReflectionProbeUsage", s("1")),
                    ("m_RayTracingMode", s("2")),
                    ("m_RayTraceProcedural", s("0")),
                    ("m_RenderingLayerMask", s("1")),
                    ("m_RendererPriority", s("0")),
                    (
                        "m_Materials",
                        Value::Seq(vec![ext_ref(2100000, &mat_guid, 2)]),
                    ),
                    ("m_SelectedEditorRenderState", s("3")),
                    ("m_MinimumChartSize", s("4")),
                    ("m_AutoUVMaxDistance", s("0.5")),
                    ("m_AutoUVMaxAngle", s("89")),
                    ("m_LightmapParameters", null_ref()),
                    ("m_SortingLayerID", s("0")),
                    ("m_SortingLayer", s("0")),
                    ("m_SortingOrder", s("0")),
                    ("m_AdditionalVertexStreams", null_ref()),
                ]),
            });

            docs.push(Document {
                class_id: 65,
                file_id: col_id,
                stripped: false,
                type_name: "BoxCollider".into(),
                body: map(vec![
                    ("m_ObjectHideFlags", s("0")),
                    ("m_CorrespondingSourceObject", src_ref.clone()),
                    ("m_PrefabInstance", pi_ref.clone()),
                    ("m_PrefabAsset", null_ref()),
                    ("m_GameObject", go_ref.clone()),
                    ("m_Material", null_ref()),
                    (
                        "m_IncludeLayers",
                        map(vec![("serializedVersion", s("2")), ("m_Bits", s("0"))]),
                    ),
                    (
                        "m_ExcludeLayers",
                        map(vec![("serializedVersion", s("2")), ("m_Bits", s("0"))]),
                    ),
                    ("m_LayerOverridePriority", s("0")),
                    ("m_IsTrigger", s("0")),
                    ("m_ProvidesContacts", s("0")),
                    ("m_Enabled", s("1")),
                    ("serializedVersion", s("3")),
                    ("m_Size", vec3(1.0, 1.0, 1.0)),
                    ("m_Center", vec3(0.0, 0.0, 0.0)),
                ]),
            });

            docs.push(Document {
                class_id: 114,
                file_id: mb_id,
                stripped: false,
                type_name: "MonoBehaviour".into(),
                body: map(vec![
                    ("m_ObjectHideFlags", s("0")),
                    ("m_CorrespondingSourceObject", src_ref),
                    ("m_PrefabInstance", pi_ref),
                    ("m_PrefabAsset", null_ref()),
                    ("m_GameObject", go_ref),
                    ("m_Enabled", s("1")),
                    ("m_EditorHideFlags", s("0")),
                    ("m_Script", ext_ref(11500000, &script_guid, 3)),
                    ("m_Name", s("")),
                    (
                        "m_EditorClassIdentifier",
                        s("Assembly-CSharp::Gameplay.PropController"),
                    ),
                    ("health", s("100")),
                    ("speed", s("3.5")),
                    ("damage", s("12.25")),
                    ("spawnOffset", vec3(0.0, 0.5, 0.0)),
                    ("levelTag", s(&format!("Stage_{scene_idx:02}"))),
                ]),
            });
        }
    }

    docs
}

/// Builds a realistic YAML asset (Material, ScriptableObject config, or AnimationClip with curves).
fn build_synthetic_asset(idx: usize) -> (String, Vec<Document>) {
    match idx % 3 {
        0 => {
            let guid = format!("5566778899aabbccddeeff001122{:04x}", idx % 64);
            let doc = Document {
                class_id: 21,
                file_id: 2100000,
                stripped: false,
                type_name: "Material".into(),
                body: map(vec![
                    ("serializedVersion", s("8")),
                    ("m_ObjectHideFlags", s("0")),
                    ("m_CorrespondingSourceObject", null_ref()),
                    ("m_PrefabInstance", null_ref()),
                    ("m_PrefabAsset", null_ref()),
                    ("m_Name", s(&format!("Mat_{idx:04}"))),
                    ("m_Shader", ext_ref(4800000, &guid, 3)),
                    (
                        "m_ValidKeywords",
                        Value::Seq(vec![s("_EMISSION"), s("_NORMALMAP")]),
                    ),
                    ("m_InvalidKeywords", Value::Seq(vec![])),
                    ("m_LightmapFlags", s("4")),
                    ("m_EnableInstancingVariants", s("1")),
                    ("m_DoubleSidedGI", s("0")),
                    ("m_CustomRenderQueue", s("-1")),
                    (
                        "m_SavedProperties",
                        map(vec![
                            ("serializedVersion", s("3")),
                            (
                                "m_Floats",
                                Value::Seq(vec![
                                    map(vec![("_Cutoff", s("0.5"))]),
                                    map(vec![("_Glossiness", s("0.5"))]),
                                    map(vec![("_Metallic", s("0.0"))]),
                                    map(vec![("_BumpScale", s("1"))]),
                                ]),
                            ),
                            (
                                "m_Colors",
                                Value::Seq(vec![map(vec![(
                                    "_Color",
                                    map(vec![
                                        (
                                            "r",
                                            s(&format!("{:.3}", ((idx % 10) as f32) * 0.1 + 0.05)),
                                        ),
                                        ("g", s("0.75")),
                                        ("b", s("0.5")),
                                        ("a", s("1")),
                                    ]),
                                )])]),
                            ),
                        ]),
                    ),
                ]),
            };
            (format!("assets/materials/Mat_{idx:04}.mat.udoc"), vec![doc])
        }
        1 => {
            let script_guid = "fedcba98765432100123456789abcdef";
            let doc = Document {
                class_id: 114,
                file_id: 11400000,
                stripped: false,
                type_name: "MonoBehaviour".into(),
                body: map(vec![
                    ("m_ObjectHideFlags", s("0")),
                    ("m_CorrespondingSourceObject", null_ref()),
                    ("m_PrefabInstance", null_ref()),
                    ("m_PrefabAsset", null_ref()),
                    ("m_GameObject", null_ref()),
                    ("m_Enabled", s("1")),
                    ("m_EditorHideFlags", s("0")),
                    ("m_Script", ext_ref(11500000, script_guid, 3)),
                    ("m_Name", s(&format!("ItemConfig_{idx:04}"))),
                    (
                        "m_EditorClassIdentifier",
                        s("Assembly-CSharp::Data.ItemConfig"),
                    ),
                    ("itemId", s(&idx.to_string())),
                    ("cost", s(&((idx % 50) * 100).to_string())),
                    (
                        "weight",
                        s(&format!("{:.2}", 0.5 + (idx % 20) as f32 * 0.25)),
                    ),
                    ("rarity", s(&(idx % 5).to_string())),
                    (
                        "iconRef",
                        ext_ref(
                            21300000,
                            &format!("aa00bb11cc22dd33ee44ff556677{:04x}", idx % 32),
                            3,
                        ),
                    ),
                ]),
            };
            (
                format!("assets/configs/ItemConfig_{idx:04}.asset.udoc"),
                vec![doc],
            )
        }
        _ => {
            let mut keyframes = Vec::with_capacity(16);
            for k in 0..16 {
                let t = (k as f32) * 0.0625;
                let v = ((k as f32 + (idx % 7) as f32) * 0.125).sin();
                keyframes.push(map(vec![
                    ("serializedVersion", s("3")),
                    ("time", s(&format!("{t:.4}"))),
                    ("value", s(&format!("{v:.4}"))),
                    ("inSlope", s("0")),
                    ("outSlope", s("0")),
                    ("tangentMode", s("0")),
                    ("weightedMode", s("0")),
                    ("inWeight", s("0.33333334")),
                    ("outWeight", s("0.33333334")),
                ]));
            }
            let doc = Document {
                class_id: 74,
                file_id: 7400000,
                stripped: false,
                type_name: "AnimationClip".into(),
                body: map(vec![
                    ("m_ObjectHideFlags", s("0")),
                    ("m_CorrespondingSourceObject", null_ref()),
                    ("m_PrefabInstance", null_ref()),
                    ("m_PrefabAsset", null_ref()),
                    ("m_Name", s(&format!("Clip_{idx:04}"))),
                    ("serializedVersion", s("7")),
                    ("m_Legacy", s("0")),
                    ("m_Compressed", s("0")),
                    ("m_UseHighQualityCurve", s("1")),
                    ("m_SampleRate", s("60")),
                    (
                        "m_FloatCurves",
                        Value::Seq(vec![map(vec![
                            ("serializedVersion", s("2")),
                            (
                                "curve",
                                map(vec![
                                    ("serializedVersion", s("2")),
                                    ("m_Curve", Value::Seq(keyframes)),
                                    ("m_PreInfinity", s("2")),
                                    ("m_PostInfinity", s("2")),
                                    ("m_RotationOrder", s("4")),
                                ]),
                            ),
                            ("attribute", s("m_Color.a")),
                            ("path", s("Root/Visual")),
                            ("classID", s("212")),
                            ("script", null_ref()),
                        ])]),
                    ),
                ]),
            };
            (format!("assets/anims/Clip_{idx:04}.anim.udoc"), vec![doc])
        }
    }
}

#[test]
fn udoc_compaction_benchmark_50_scenes_and_2000_assets() {
    let mut scenes: Vec<(String, Vec<Document>)> = Vec::with_capacity(50);
    for i in 0..50 {
        scenes.push((
            format!("scenes/Level_{i:02}.unity.udoc"),
            build_synthetic_scene(i),
        ));
    }
    let mut assets: Vec<(String, Vec<Document>)> = Vec::with_capacity(2000);
    for i in 0..2000 {
        assets.push(build_synthetic_asset(i));
    }

    let mut uyb2_raw_total = 0usize;
    let mut uyb2_zip_total = 0usize;
    let mut uyb3_raw_total = 0usize;
    let mut uyb3_zip_total = 0usize;
    let mut uyb3_strip_raw_total = 0usize;
    let mut uyb3_strip_zip_total = 0usize;

    let mut stripped_entries: Vec<(String, Vec<u8>, Vec<Document>)> =
        Vec::with_capacity(scenes.len() + assets.len());

    for (path, docs) in scenes.into_iter().chain(assets.into_iter()) {
        let v2 = encode_documents_v2(&docs);
        uyb2_raw_total += v2.len();
        uyb2_zip_total += deflate6_len(&v2);

        let v3 = encode_documents(&docs);
        uyb3_raw_total += v3.len();
        uyb3_zip_total += deflate6_len(&v3);

        // Verify 100% lossless round-trip of unstripped UYB3 on a sample + first/last items.
        if stripped_entries.len() < 8 || stripped_entries.len() % 250 == 0 {
            assert_eq!(decode_documents(&v3).unwrap(), docs);
        }

        let mut stripped_docs = docs;
        strip_standalone_editor_fields(&mut stripped_docs);
        let v3_strip = encode_documents(&stripped_docs);
        uyb3_strip_raw_total += v3_strip.len();
        uyb3_strip_zip_total += deflate6_len(&v3_strip);

        stripped_entries.push((path, v3_strip, stripped_docs));
    }

    // Benchmark UDP1 Deflate vs UDP1 LZMA1 (and measure both pack size + read/decode latency).
    let deflate_cfg = UdocPackConfig {
        asset_chunk_target_bytes: 512 * 1024,
        scene_chunk_target_bytes: 1024 * 1024,
        asset_codec: ChunkCodec::Deflate,
        scene_codec: ChunkCodec::Deflate,
        ..Default::default()
    };
    let mut def_builder = UdocPackBuilder::new(deflate_cfg);
    for (p, bytes, _) in &stripped_entries {
        def_builder.add_entry(p.clone(), bytes.clone()).unwrap();
    }
    let t_def_build = Instant::now();
    let (def_archive, def_stats) = def_builder.finish_bytes().unwrap();
    let def_build_ms = t_def_build.elapsed().as_secs_f64() * 1000.0;

    let default_cfg = UdocPackConfig::default();
    let mut default_builder = UdocPackBuilder::new(default_cfg);
    for (p, bytes, _) in &stripped_entries {
        default_builder.add_entry(p.clone(), bytes.clone()).unwrap();
    }
    let t_default_build = Instant::now();
    let (default_archive, default_stats) = default_builder.finish_bytes().unwrap();
    let default_build_ms = t_default_build.elapsed().as_secs_f64() * 1000.0;

    // Measure cold random scene + asset decode latency on UDP1 Deflate and default UDP1.
    let def_reader = UdocPackReader::from_bytes(def_archive.clone()).unwrap();
    let t_def_scene = Instant::now();
    let s0_def = def_reader
        .read_entry("scenes/Level_00.unity.udoc")
        .unwrap()
        .unwrap();
    let def_scene_ms = t_def_scene.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(decode_documents(&s0_def).unwrap(), stripped_entries[0].2);

    let default_reader = UdocPackReader::from_bytes(default_archive.clone()).unwrap();
    let t_default_scene = Instant::now();
    let s0_default = default_reader
        .read_entry("scenes/Level_00.unity.udoc")
        .unwrap()
        .unwrap();
    let default_scene_ms = t_default_scene.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(
        decode_documents(&s0_default).unwrap(),
        stripped_entries[0].2
    );

    // Verify 100% lossless extraction of EVERY entry from the default UDP1 archive.
    let t_all = Instant::now();
    for (p, raw, _) in &stripped_entries {
        let got = default_reader.read_entry(p).unwrap().unwrap();
        assert_eq!(&got, raw, "mismatch for {p}");
    }
    let all_read_ms = t_all.elapsed().as_secs_f64() * 1000.0;

    let raw_reduction_pct = (1.0 - (uyb3_strip_raw_total as f64 / uyb2_raw_total as f64)) * 100.0;
    let raw_lossless_pct = (1.0 - (uyb3_raw_total as f64 / uyb2_raw_total as f64)) * 100.0;
    let def_comp_pct = (1.0 - (def_archive.len() as f64 / uyb2_zip_total as f64)) * 100.0;
    let default_comp_pct = (1.0 - (default_archive.len() as f64 / uyb2_zip_total as f64)) * 100.0;

    eprintln!(
        "\n=== UDOC Compaction Benchmark (50 scenes + 2,000 YAML assets) ===\n\
         UYB2 raw:               {:>10} B\n\
         UYB3 lossless raw:      {:>10} B  ({raw_lossless_pct:.1}% reduction)\n\
         UYB3 + strip raw:       {:>10} B  ({raw_reduction_pct:.1}% reduction)\n\
         UYB2 per-file ZIP:      {:>10} B\n\
         UYB3 per-file ZIP:      {:>10} B\n\
         UYB3+strip per-file ZIP:{:>10} B\n\
         UDP1(Deflate) archive:  {:>10} B  ({def_comp_pct:.1}% vs UYB2 ZIP, chunks={}, build={def_build_ms:.1}ms, 1st scene={def_scene_ms:.2}ms)\n\
         UDP1(default={:?}):     {:>10} B  ({default_comp_pct:.1}% vs UYB2 ZIP, chunks={}, build={default_build_ms:.1}ms, 1st scene={default_scene_ms:.2}ms, all 2050 read={all_read_ms:.1}ms)\n",
        uyb2_raw_total,
        uyb3_raw_total,
        uyb3_strip_raw_total,
        uyb2_zip_total,
        uyb3_zip_total,
        uyb3_strip_zip_total,
        def_archive.len(),
        def_stats.chunk_count,
        default_cfg.scene_codec,
        default_archive.len(),
        default_stats.chunk_count,
    );

    // Permanent regression assertions: >= 55% raw reduction and >= 65% compressed APK reduction.
    assert!(
        raw_reduction_pct >= 55.0,
        "expected >=55% raw size reduction, got {raw_reduction_pct:.1}%"
    );
    assert!(
        default_comp_pct >= 65.0,
        "expected >=65% compressed archive reduction vs UYB2 per-file ZIP, got {default_comp_pct:.1}%"
    );
}

#[test]
fn mobile_zstd_udocpack_strips_replay_layers_and_beats_lz4_ratio() {
    // Regression guard:
    // 1. Standalone stripping removes `m_UnboundModificationLayers.base` and `.replay` while
    //    preserving `.fields` (and drops the whole key when only `base`/`replay` existed).
    // 2. `UdocPackConfig::mobile()` uses ZSTD with multi-scene chunking so repeated prefabs across
    //    scenes compress substantially tighter than small-chunk LZ4-HC while round-tripping
    //    losslessly.
    let mut entries: Vec<(String, Vec<u8>, Vec<Document>)> = Vec::with_capacity(20);
    for scene_idx in 0..20usize {
        let mut docs = build_synthetic_scene(scene_idx);
        let mut seen_mb = 0usize;
        for doc in &mut docs {
            if doc.class_id != 114 {
                continue;
            }
            if let Value::Map(ref mut m) = doc.body {
                let layers = if seen_mb % 2 == 0 {
                    // Only editor replay/base data -> entire m_UnboundModificationLayers must be dropped.
                    map(vec![
                        ("base", map(vec![("health", s("50"))])),
                        (
                            "replay",
                            Value::Seq(vec![map(vec![
                                ("propertyPath", s("health")),
                                ("value", s("100")),
                            ])]),
                        ),
                    ])
                } else {
                    // Replay/base plus fields -> base & replay dropped, fields preserved.
                    map(vec![
                        ("base", map(vec![("health", s("50"))])),
                        (
                            "replay",
                            Value::Seq(vec![map(vec![
                                ("propertyPath", s("speed")),
                                ("value", s("3.5")),
                            ])]),
                        ),
                        ("fields", map(vec![("health", s("1"))])),
                    ])
                };
                m.0.push(("m_UnboundModificationLayers".into(), layers));
                seen_mb += 1;
            }
        }

        strip_standalone_editor_fields(&mut docs);

        // Assert stripping invariant on every MonoBehaviour in the scene.
        let mut checked_mb = 0usize;
        for doc in &docs {
            if doc.class_id != 114 {
                continue;
            }
            let layers = doc.body.get("m_UnboundModificationLayers");
            if checked_mb % 2 == 0 {
                assert!(
                    layers.is_none(),
                    "empty m_UnboundModificationLayers after base/replay strip must be removed"
                );
            } else {
                let layers = layers.expect("m_UnboundModificationLayers.fields must be preserved");
                assert!(layers.get("base").is_none(), "base layer must be stripped");
                assert!(
                    layers.get("replay").is_none(),
                    "replay layer must be stripped"
                );
                assert_eq!(
                    layers
                        .get("fields")
                        .and_then(|f| f.get("health"))
                        .and_then(Value::as_str),
                    Some("1")
                );
            }
            checked_mb += 1;
        }
        assert!(checked_mb >= 10);

        let encoded = encode_documents(&docs);
        entries.push((
            format!("scenes/Level_{scene_idx:02}.unity.udoc"),
            encoded,
            docs,
        ));
    }

    let mobile_cfg = UdocPackConfig::mobile();
    assert_eq!(mobile_cfg.asset_codec, ChunkCodec::Zstd);
    assert_eq!(mobile_cfg.scene_codec, ChunkCodec::Zstd);
    let mut mobile_builder = UdocPackBuilder::new(mobile_cfg);
    for (p, bytes, _) in &entries {
        mobile_builder.add_entry(p.clone(), bytes.clone()).unwrap();
    }
    let (mobile_archive, mobile_stats) = mobile_builder.finish_bytes().unwrap();

    // Control: small-chunk LZ4-HC (the regressed mobile config).
    let lz4_cfg = UdocPackConfig {
        asset_chunk_target_bytes: 256 * 1024,
        scene_chunk_target_bytes: 512 * 1024,
        asset_codec: ChunkCodec::Lz4,
        scene_codec: ChunkCodec::Lz4,
        ..Default::default()
    };
    let mut lz4_builder = UdocPackBuilder::new(lz4_cfg);
    for (p, bytes, _) in &entries {
        lz4_builder.add_entry(p.clone(), bytes.clone()).unwrap();
    }
    let (lz4_archive, _) = lz4_builder.finish_bytes().unwrap();

    assert!(
        mobile_archive.len() * 2 < lz4_archive.len(),
        "mobile ZSTD udocpack ({} B, {} chunks) must be <50% of small-chunk LZ4 ({} B)",
        mobile_archive.len(),
        mobile_stats.chunk_count,
        lz4_archive.len(),
    );

    let reader = UdocPackReader::from_bytes(mobile_archive).unwrap();
    for (p, raw, expected_docs) in &entries {
        let got = reader.read_entry(p).unwrap().unwrap();
        assert_eq!(&got, raw);
        assert_eq!(&decode_documents(&got).unwrap(), expected_docs);
    }
}
