use super::*;

#[test]
fn unity_link_xml_parses_and_converts_to_nativeaot_trim_descriptor() {
    let dir = std::env::temp_dir().join(format!("unbound-ios-linkxml-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("Assets/Runtime")).unwrap();
    fs::create_dir_all(dir.join("Assets/Editor")).unwrap();
    let pkg_root = dir.join("Library/PackageCache/com.example.di@1.0.0");
    fs::create_dir_all(pkg_root.join("Runtime")).unwrap();

    fs::write(
        dir.join("Assets/link.xml"),
        r#"<linker>
  <!-- Strip comments and normalize Version=... suffixes -->
  <assembly fullname="Example.Runtime, Version=0.0.0.0, Culture=neutral, PublicKeyToken=null">
    <type fullname="Example.Runtime.Bootstrap" preserve="all" />
    <namespace fullname="Example.Runtime.Models" preserve="fields" />
  </assembly>
  <assembly fullname="Example.FullKeep" preserve="all" />
  <assembly fullname="Missing.WinRT.Assembly" preserve="all" />
  <assembly fullname="mscorlib">
    <namespace fullname="System.Globalization" preserve="all" />
  </assembly>
</linker>"#,
    )
    .unwrap();
    fs::write(
        dir.join("Assets/Editor/link.xml"),
        r#"<linker><assembly fullname="Ignored.EditorOnly" preserve="all" /></linker>"#,
    )
    .unwrap();
    fs::write(
        pkg_root.join("Runtime/link.xml"),
        r#"<linker>
  <assembly fullname="example.di">
    <type fullname="Example.DI.Container" preserve="all" />
    <type fullname="Example.DI.Factory*" preserve="methods" />
  </assembly>
</linker>"#,
    )
    .unwrap();

    let pkg = unbound_project::packages::Package {
        name: "com.example.di".into(),
        version: "1.0.0".into(),
        source: unbound_project::packages::PackageSource::Registry,
        root: pkg_root,
        testable: false,
        replaces: None,
        replaced_requested_version: None,
        compat_version: None,
        compat: None,
    };

    let rules = scan_unity_link_xml(&dir, std::slice::from_ref(&pkg)).unwrap();
    assert_eq!(rules.source_files.len(), 2);
    assert!(!rules.assemblies.contains_key("ignored.editoronly"));
    assert!(rules.assemblies["example.fullkeep"].preserve_all);
    assert_eq!(
        rules.assemblies["example.runtime"]
            .types
            .get("Example.Runtime.Models.*")
            .map(String::as_str),
        Some("fields")
    );

    let mut available = BTreeMap::new();
    available.insert("example.runtime".into(), "Example.Runtime".into());
    available.insert("example.fullkeep".into(), "Example.FullKeep".into());
    available.insert("example.di".into(), "Example.DI".into());

    let xml = generate_nativeaot_trim_descriptor(&rules, &available).unwrap();
    assert!(xml.contains(r#"<assembly fullname="Example.DI">"#));
    assert!(xml.contains(r#"<type fullname="Example.DI.Container" preserve="all" />"#));
    assert!(xml.contains(r#"<type fullname="Example.DI.Factory*" preserve="methods" />"#));
    assert!(xml.contains(r#"<assembly fullname="Example.FullKeep">"#));
    assert!(xml.contains(r#"<type fullname="*" preserve="all" />"#));
    assert!(xml.contains(r#"<type fullname="Example.Runtime.Models.*" preserve="fields" />"#));
    assert!(!xml.contains("Missing.WinRT.Assembly"));
    assert!(!xml.contains("mscorlib"));

    let derived = extract_preserve_derived_attribute_names(
        "public sealed class ServiceAttribute : PreserveAttribute {}",
    );
    assert!(derived.contains(&"Service".to_string()));
    assert!(derived.contains(&"ServiceAttribute".to_string()));
    let attrs: BTreeSet<String> = derived.into_iter().collect();
    assert!(source_uses_preserve_attribute(
        "[Service(typeof(IFoo))]\npublic class Foo {}",
        &attrs
    ));
    assert!(!source_uses_preserve_attribute(
        "public class ServiceHelper {}",
        &attrs
    ));
    assert_eq!(
        extract_all_class_bases(
            "public class DerivedKernel : BaseKernel, IDisposable {}",
            ""
        ),
        vec![(
            "DerivedKernel".to_string(),
            "DerivedKernel".to_string(),
            true,
            vec!["BaseKernel".to_string(), "IDisposable".to_string()]
        )]
    );
    assert_eq!(
        extract_all_class_bases("public abstract class BaseKernel<T> : MonoBehaviour {}", ""),
        vec![(
            "BaseKernel".to_string(),
            "BaseKernel".to_string(),
            false,
            vec!["MonoBehaviour".to_string()]
        )]
    );
    let multi = r#"
            namespace Demo.Pool {
                public class PoolOwner : MonoBehaviour {
                    string openBrace = "{";
                    string verbatimBrace = @"{""{";
                    char charBrace = '{';
                    /* block comment with unbalanced { and class Fake : MonoBehaviour */
                    void Check(bool flag, int a, int b) {
                        Subclass x = flag ? a : b;
                    }
                    public class NestedMarker : Component {}
                }
                [RequireComponent(typeof(Collider))] public class AttrComp : MonoBehaviour {}
                public abstract class BasePool<T> : MonoBehaviour where T : class {}
                public class PoolStorage : MonoBehaviour {}
            }
        "#;
    let all_bases = extract_all_class_bases(multi, "Demo.Pool");
    assert!(all_bases.contains(&(
        "Demo.Pool.PoolOwner".to_string(),
        "PoolOwner".to_string(),
        true,
        vec!["MonoBehaviour".to_string()]
    )));
    assert!(all_bases.contains(&(
        "Demo.Pool.PoolStorage".to_string(),
        "PoolStorage".to_string(),
        true,
        vec!["MonoBehaviour".to_string()]
    )));
    assert!(all_bases.contains(&(
        "Demo.Pool.AttrComp".to_string(),
        "AttrComp".to_string(),
        true,
        vec!["MonoBehaviour".to_string()]
    )));
    assert!(all_bases.contains(&(
        "Demo.Pool.PoolOwner/NestedMarker".to_string(),
        "NestedMarker".to_string(),
        true,
        vec!["Component".to_string()]
    )));
    assert!(all_bases.contains(&(
        "Demo.Pool.BasePool".to_string(),
        "BasePool".to_string(),
        false,
        vec!["MonoBehaviour".to_string()]
    )));
    assert!(
        !all_bases
            .iter()
            .any(|(_, simple, _, _)| simple == "x" || simple == "Fake")
    );
    assert_eq!(
        extract_serializable_type_names(
            "[Serializable]\npublic class HelperStep {\n  public int count;\n}\n[System.Serializable]\npublic struct InnerItem {}",
            "Example.Tools"
        ),
        vec![
            "Example.Tools.HelperStep".to_string(),
            "Example.Tools.InnerItem".to_string()
        ]
    );
    assert_eq!(
        extract_serializable_type_names(
            "public class OuterHost {\n  public void Helper<T>() where T : class {}\n  [Serializable]\n  public class NestedA {\n    [Serializable]\n    public class DeepB {\n      public float delay;\n    }\n  }\n}\n[Serializable]\npublic class TopWithChild {\n  [Serializable]\n  public class ChildCfg {}\n}",
            "Example.Net"
        ),
        vec![
            "Example.Net.OuterHost+NestedA".to_string(),
            "Example.Net.OuterHost+NestedA+DeepB".to_string(),
            "Example.Net.TopWithChild".to_string(),
            "Example.Net.TopWithChild+ChildCfg".to_string(),
        ]
    );
    assert_eq!(
        extract_first_namespace(
            "// header\nusing System;\nnamespace Example.Cfg\n{\n  public enum Mode { A }\n}"
        ),
        Some("Example.Cfg".to_string())
    );
    assert_eq!(
        extract_first_namespace("namespace Example.FileScoped;\npublic class Foo {}"),
        Some("Example.FileScoped".to_string())
    );
    assert_eq!(
        extract_serializable_type_names(
            "[CustomTag(42), Serializable, OtherAttr]\npublic partial class CombinedAttrConfig {}\n[AttrA, System.SerializableAttribute, AttrB]\npublic struct CombinedAttrStruct {}",
            "Example.Cfg"
        ),
        vec![
            "Example.Cfg.CombinedAttrConfig".to_string(),
            "Example.Cfg.CombinedAttrStruct".to_string(),
        ]
    );
    assert_eq!(
        extract_serializable_type_names(
            "[Serializable]\npublic class SerializableDictionary<TKey, TValue> : ISerializationCallbackReceiver {}\n[Serializable]\npublic abstract class BasePayload {}\n[Serializable]\npublic static class NotSerializableStatic {}",
            "Example.Collections"
        ),
        vec![
            "Example.Collections.SerializableDictionary`2".to_string(),
            "Example.Collections.BasePayload".to_string(),
        ]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn extract_di_and_json_dto_types_and_declared_concrete_types() {
    let src = r#"
            namespace SampleGame.Config {
                public class OuterService {
                    public class NestedPriceConfig {
                        [JsonProperty("price")] public int Price;
                    }
                    public void Install(DiContainer c) {
                        c.BindInterfacesAndSelfTo<ScoreTracker>().AsSingle();
                        c.Bind<IShopService>().To<ShopServiceImpl>().AsSingle();
                        di.AddService<TelemetryMetricsService>();
                        var cfg = JsonConvert.DeserializeObject<NestedPriceConfig>(json);
                        var save = JsonUtility.FromJson<PlayerSaveData>(raw);
                    }
                }
                [JsonConverter(typeof(CustomEnumConverter))]
                public enum Kind { A, B }
                [JsonObject(NamingStrategyType = typeof(CustomNamingStrategy))]
                public struct BonusEntry { public float Value; }
                public abstract class IgnoredBase {}
            }
        "#;
    let di = extract_di_bound_type_names(src);
    assert!(di.contains(&"ScoreTracker".to_string()));
    assert!(di.contains(&"ShopServiceImpl".to_string()));
    assert!(di.contains(&"TelemetryMetricsService".to_string()));
    assert!(di.contains(&"NestedPriceConfig".to_string()));
    assert!(di.contains(&"PlayerSaveData".to_string()));
    assert!(di.contains(&"CustomEnumConverter".to_string()));
    assert!(di.contains(&"CustomNamingStrategy".to_string()));

    let declared = extract_declared_concrete_types(src, "SampleGame.Config");
    assert!(declared.contains(&(
        "OuterService".to_string(),
        "SampleGame.Config.OuterService".to_string()
    )));
    assert!(declared.contains(&(
        "NestedPriceConfig".to_string(),
        "SampleGame.Config.NestedPriceConfig".to_string()
    )));
    assert!(declared.contains(&(
        "BonusEntry".to_string(),
        "SampleGame.Config.BonusEntry".to_string()
    )));
    assert!(!declared.iter().any(|(s, _)| s == "IgnoredBase"));
}

#[test]
fn link_trim_roots_preserves_newtonsoft_json_converters_when_present() {
    let mut compiled = IosCompiledManaged::default();
    assert!(build_link_trim_roots_xml(&compiled).is_none());

    compiled
        .dll_paths
        .push(PathBuf::from("Newtonsoft.Json.dll"));
    let xml = build_link_trim_roots_xml(&compiled).expect("Newtonsoft.Json trim descriptor");
    assert!(xml.contains("assembly fullname=\"Newtonsoft.Json\""));
    assert!(xml.contains("Newtonsoft.Json.Converters.StringEnumConverter"));
    assert!(xml.contains("Newtonsoft.Json.Serialization.CamelCaseNamingStrategy"));
}

#[test]
fn ios_physx_sources_and_fingerprint_are_deterministic_and_exclude_windows() {
    let root = find_unbound_repo_root().unwrap();
    let sources = gather_ios_physx_sources(&root).unwrap();
    assert!(
        !sources.physx_sources.is_empty(),
        "expected PhysX C++ sources"
    );
    assert!(
        !sources.nvcloth_sources.is_empty(),
        "expected NvCloth C++ sources"
    );
    assert!(
        !sources.mbedtls_sources.is_empty(),
        "expected Mbed TLS C sources"
    );
    assert!(
        !sources.tess_sources.is_empty(),
        "expected libtess2 C sources"
    );
    assert!(
        sources
            .physx_sources
            .iter()
            .all(|p| !p.components().any(|c| c.as_os_str() == "windows")),
        "Windows-only PhysX files must be excluded from iOS builds"
    );
    assert!(sources.physx_shim.is_file());
    assert!(sources.cloth_shim.is_file());
    assert!(sources.tls_shim.is_file());
    assert!(sources.tess_shim.is_file());
    assert!(
        !sources.tess_sources.contains(&sources.tess_shim),
        "native/unbound_tess.c must be compiled as a shim, not with vendored -w"
    );

    let flags = build_ios_native_compile_flags("arm64-apple-ios15.0", "/sdk", &sources);
    for required in [
        "-fno-strict-aliasing",
        "-ffp-contract=off",
        "-fno-exceptions",
        "-fno-rtti",
    ] {
        assert!(
            flags.physx.iter().any(|f| f == required),
            "missing PhysX flag {required}"
        );
        assert!(
            flags.physx_shim.iter().any(|f| f == required),
            "missing PhysX shim flag {required}"
        );
        assert!(
            flags.nvcloth.iter().any(|f| f == required),
            "missing NvCloth flag {required}"
        );
        assert!(
            flags.cloth_shim.iter().any(|f| f == required),
            "missing NvCloth shim flag {required}"
        );
    }
    for required in [
        "-fno-strict-aliasing",
        "-DMBEDTLS_THREADING_C",
        "-DMBEDTLS_THREADING_PTHREAD",
    ] {
        assert!(
            flags.mbedtls.iter().any(|f| f == required),
            "missing MbedTLS flag {required}"
        );
        assert!(
            flags.tls_shim.iter().any(|f| f == required),
            "missing TLS shim flag {required}"
        );
    }
    for vendored in [&flags.physx, &flags.nvcloth, &flags.mbedtls, &flags.tess] {
        assert!(vendored.iter().any(|f| f == "-w"));
    }
    for shim in [
        &flags.physx_shim,
        &flags.cloth_shim,
        &flags.tls_shim,
        &flags.tess_shim,
    ] {
        assert!(
            !shim.iter().any(|f| f == "-w"),
            "own native shims must not suppress warnings with -w"
        );
        assert!(shim.iter().any(|f| f == "-Wall"));
        assert!(shim.iter().any(|f| f == "-Wextra"));
    }

    let fp_dev =
        compute_ios_physx_fingerprint(&root, &sources, IosSdk::Device, "15.0", "clang-17").unwrap();
    let fp_dev2 =
        compute_ios_physx_fingerprint(&root, &sources, IosSdk::Device, "15.0", "clang-17").unwrap();
    let fp_sim =
        compute_ios_physx_fingerprint(&root, &sources, IosSdk::Simulator, "15.0", "clang-17")
            .unwrap();
    let fp_os16 =
        compute_ios_physx_fingerprint(&root, &sources, IosSdk::Device, "16.0", "clang-17").unwrap();
    assert_eq!(fp_dev, fp_dev2);
    assert_ne!(fp_dev, fp_sim);
    assert_ne!(fp_dev, fp_os16);
    assert_eq!(
        ios_clang_target_triple(IosSdk::Device, "15.0"),
        "arm64-apple-ios15.0"
    );
    assert_eq!(
        ios_clang_target_triple(IosSdk::Simulator, "15.0"),
        "arm64-apple-ios15.0-simulator"
    );
}

#[test]
fn eligible_ios_managed_plugin_keeps_graph_referenced_tests_dll() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_ios_plugin_filter_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let test_dir = dir.join("Assets/ThirdParty/Tests");
    let editor_dir = dir.join("Assets/ThirdParty/Editor");
    fs::create_dir_all(&test_dir).unwrap();
    fs::create_dir_all(&editor_dir).unwrap();
    let ref_dll = test_dir.join("SharedDep.dll");
    let unref_dll = test_dir.join("UnusedTestDep.dll");
    let editor_dll = editor_dir.join("EditorHelper.dll");
    fs::write(&ref_dll, b"stub").unwrap();
    fs::write(&unref_dll, b"stub").unwrap();
    fs::write(&editor_dll, b"stub").unwrap();

    let any_meta = unbound_yaml::parse_value(
            "fileFormatVersion: 2\nguid: 00000000000000000000000000000001\nPluginImporter:\n  platformData:\n  - first:\n      Any:\n    second:\n      enabled: 1\n",
        )
        .unwrap();
    let p_ref = unbound_project::plugins::plugin_from_meta(
        &ref_dll,
        "Assets/ThirdParty/Tests/SharedDep.dll".to_string(),
        &any_meta,
    );
    let p_unref = unbound_project::plugins::plugin_from_meta(
        &unref_dll,
        "Assets/ThirdParty/Tests/UnusedTestDep.dll".to_string(),
        &any_meta,
    );
    let p_editor = unbound_project::plugins::plugin_from_meta(
        &editor_dll,
        "Assets/ThirdParty/Editor/EditorHelper.dll".to_string(),
        &any_meta,
    );

    let mut graph_plugins: HashSet<&Path> = HashSet::new();
    graph_plugins.insert(ref_dll.as_path());
    assert!(is_eligible_ios_managed_plugin(&p_ref, &graph_plugins));
    assert!(!is_eligible_ios_managed_plugin(&p_unref, &graph_plugins));
    assert!(!is_eligible_ios_managed_plugin(&p_editor, &graph_plugins));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn builds_odin_serializer_rd_xml_for_closed_generic_formatters() {
    let mut compiled = IosCompiledManaged::default();
    assert!(build_game_odin_serializer_rd_xml(&compiled).is_none());
    compiled.odin_serializer_rd_types.insert(
        "Sirenix.Serialization.DictionaryFormatter`2[[Game.Kind, GameAsm],[Game.Item, GameAsm]]"
            .to_string(),
    );
    compiled
        .odin_serializer_rd_types
        .insert("Sirenix.Serialization.EnumSerializer`1[[Game.Kind, GameAsm]]".to_string());
    compiled.odin_serializer_rd_types.insert(
        "System.Collections.Generic.EnumEqualityComparer`1[[Game.Kind, GameAsm]]".to_string(),
    );
    let xml = build_game_odin_serializer_rd_xml(&compiled).expect("non-empty rd.xml");
    assert!(xml.contains("<Assembly Name=\"Sirenix.Serialization\">"));
    assert!(xml.contains("<Assembly Name=\"System.Private.CoreLib\">"));
    assert!(xml.contains(
            "Name=\"Sirenix.Serialization.DictionaryFormatter`2[[Game.Kind, GameAsm],[Game.Item, GameAsm]]\" Dynamic=\"Required All\""
        ));
    assert!(xml.contains(
            "Name=\"Sirenix.Serialization.EnumSerializer`1[[Game.Kind, GameAsm]]\" Dynamic=\"Required All\""
        ));
    assert!(xml.contains(
            "Name=\"System.Collections.Generic.EnumEqualityComparer`1[[Game.Kind, GameAsm]]\" Dynamic=\"Required All\""
        ));
}

#[test]
fn builds_dynamic_deps_cs_for_closed_generic_reflection_types() {
    let mut compiled = IosCompiledManaged::default();
    assert!(build_game_dynamic_deps_cs(&compiled).is_none());
    compiled.dynamic_dependency_types.insert((
        "Leopotam.Ecs".to_string(),
        "Leopotam.Ecs.RemoveOneFrame`1[[Game.LevelSignal, Assembly-CSharp]]".to_string(),
    ));
    compiled.dynamic_dependency_types.insert((
            "Leopotam.Ecs".to_string(),
            "Leopotam.Ecs.EcsFilter`1+Exclude`1[[Game.LevelSignal, Assembly-CSharp],[Game.Flag, Assembly-CSharp]]"
                .to_string(),
        ));
    let cs = build_game_dynamic_deps_cs(&compiled).expect("non-empty GameDynamicDeps.g.cs");
    assert!(cs.contains("internal static partial class IosScriptRegistry"));
    assert!(cs.contains("static partial void RegisterGenerated() { }"));
    assert!(cs.contains(
            "[DynamicDependency(DynamicallyAccessedMemberTypes.All, \"Leopotam.Ecs.RemoveOneFrame`1[[Game.LevelSignal, Assembly-CSharp]]\", \"Leopotam.Ecs\")]"
        ));
    assert!(cs.contains(
            "[DynamicDependency(DynamicallyAccessedMemberTypes.All, \"Leopotam.Ecs.EcsFilter`1+Exclude`1[[Game.LevelSignal, Assembly-CSharp],[Game.Flag, Assembly-CSharp]]\", \"Leopotam.Ecs\")]"
        ));
    let props = render_ios_game_props(
        "<UnboundIosLibsOutputDir>out</UnboundIosLibsOutputDir>",
        &[],
        &[],
        &[],
        &[],
        &["$(MSBuildThisFileDirectory)GameDynamicDeps.g.cs".to_string()],
    );
    assert!(
        props.contains("<Compile Include=\"$(MSBuildThisFileDirectory)GameDynamicDeps.g.cs\" />")
    );
}

#[test]
fn recognizes_root_assets_and_scripts_asmdefs_as_primary_game_assemblies() {
    let assets = Path::new("/proj/Assets");
    assert!(is_primary_assets_asmdef_path(
        assets,
        Path::new("/proj/Assets/GameMain.asmdef")
    ));
    assert!(is_primary_assets_asmdef_path(
        assets,
        Path::new("/proj/Assets/Scripts/Gameplay/Game.asmdef")
    ));
    // Control: third-party/plugin subfolders are not rooted as primary game assemblies.
    assert!(!is_primary_assets_asmdef_path(
        assets,
        Path::new("/proj/Assets/Plugins/Vendor/Vendor.asmdef")
    ));
    assert!(!is_primary_assets_asmdef_path(
        assets,
        Path::new(
            "/proj/Packages/com.unity.2d.spriteshape/Runtime/Unity.2D.SpriteShape.Runtime.asmdef"
        )
    ));
}

#[test]
fn expandable_link_xml_wildcard_skips_leading_nested_wildcards() {
    assert!(is_expandable_link_xml_wildcard("Example.Foo*"));
    assert!(is_expandable_link_xml_wildcard("Example.Outer/Inner*"));
    assert!(!is_expandable_link_xml_wildcard("*"));
    assert!(!is_expandable_link_xml_wildcard("*/Foo*"));
    assert!(!is_expandable_link_xml_wildcard("*+Foo*"));
    assert!(!is_expandable_link_xml_wildcard("Example.ExactType"));
}

#[test]
fn classifies_json_and_datacontract_dtos_as_preserve_all_and_plain_serializable_as_fields() {
    let mut preserved: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut serializable: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    // Multi-DTO file WITHOUT `[Serializable]` containing `[DataContract]`/`[DataMember]`,
    // `[JsonProperty]`, `[JsonObject]`, `[JsonConstructor]`, a nested DTO, and a static helper.
    let dto_src = r#"
namespace Game.Dto
{
    [DataContract]
    public class OrderDto
    {
        [DataMember] public string Id { get; set; }
    }

    public class ItemDto
    {
        [JsonProperty("sku")] public string Sku { get; set; }

        [JsonObject(MemberSerialization.OptIn)]
        public class NestedEntry
        {
            [JsonConstructor]
            public NestedEntry(int qty) { Qty = qty; }
            [JsonProperty("qty")] public int Qty { get; }
        }
    }

    public static class DtoHelpers
    {
        public static string Normalize(string s) => s;
    }
}
"#;
    classify_source_serialization_trim_roots(
        "Assembly-CSharp",
        "Game.Dto.OrderDto",
        "Game.Dto",
        dto_src,
        &mut preserved,
        &mut serializable,
    );

    // Control: plain `[Serializable]` file without JSON/DataContract attributes stays in
    // `serializable_types` (`preserve="fields"` + `.ctor`), and unannotated siblings are skipped.
    let plain_src = r#"
namespace Game.Data
{
    [Serializable]
    public class SaveBlob
    {
        public int score;

        [Serializable]
        public struct Entry
        {
            public int id;
        }
    }

    public class UnannotatedHelper
    {
        public int temp;
    }
}
"#;
    classify_source_serialization_trim_roots(
        "Assembly-CSharp",
        "Game.Data.SaveBlob",
        "Game.Data",
        plain_src,
        &mut preserved,
        &mut serializable,
    );

    let pset = preserved.get("Assembly-CSharp").expect("preserved set");
    assert!(pset.contains("Game.Dto.OrderDto"));
    assert!(pset.contains("Game.Dto.ItemDto"));
    assert!(pset.contains("Game.Dto.ItemDto/NestedEntry"));
    assert!(!pset.contains("Game.Dto.DtoHelpers"));
    assert!(!pset.contains("Game.Data.SaveBlob"));

    let sset = serializable
        .get("Assembly-CSharp")
        .expect("serializable set");
    assert!(sset.contains("Game.Data.SaveBlob"));
    assert!(sset.contains("Game.Data.SaveBlob/Entry"));
    assert!(!sset.contains("Game.Data.UnannotatedHelper"));
    assert!(!sset.contains("Game.Dto.OrderDto"));

    let compiled = IosCompiledManaged {
        root_types: preserved,
        serializable_types: serializable,
        ..Default::default()
    };
    let xml = build_game_trim_roots_xml(&compiled).expect("non-empty trim xml");
    assert!(xml.contains("<type fullname=\"Game.Dto.OrderDto\" preserve=\"all\" />"));
    assert!(xml.contains("<type fullname=\"Game.Dto.ItemDto\" preserve=\"all\" />"));
    assert!(xml.contains("<type fullname=\"Game.Dto.ItemDto/NestedEntry\" preserve=\"all\" />"));
    assert!(xml.contains(
        "<type fullname=\"Game.Data.SaveBlob\" preserve=\"fields\"><method name=\".ctor\" /></type>"
    ));
    assert!(xml.contains(
            "<type fullname=\"Game.Data.SaveBlob/Entry\" preserve=\"fields\"><method name=\".ctor\" /></type>"
        ));
}

#[test]
fn resolves_di_and_json_deserialized_types_into_preserve_all_roots() {
    let mut all_by_simple: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    all_by_simple.insert(
        "ConfigModel".to_string(),
        vec![
            (
                "Assembly-CSharp".to_string(),
                "Game.A.ConfigModel".to_string(),
            ),
            (
                "Assembly-CSharp".to_string(),
                "Game.B.ConfigModel".to_string(),
            ),
        ],
    );
    all_by_simple.insert(
        "PlayerService".to_string(),
        vec![(
            "Assembly-CSharp".to_string(),
            "Game.PlayerService".to_string(),
        )],
    );

    let caller_src = r#"
public class Bootstrap
{
    void Init(Container c, string raw)
    {
        c.Bind<IService>().To<PlayerService>();
        var cfg = JsonConvert.DeserializeObject<Game.B.ConfigModel>(raw);
    }
}
"#;
    let di_refs: BTreeSet<String> = extract_di_bound_type_names(caller_src)
        .into_iter()
        .collect();
    let mut preserved: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    resolve_di_bound_trim_roots(&di_refs, &all_by_simple, &mut preserved);

    let pset = preserved.get("Assembly-CSharp").expect("preserved set");
    assert!(pset.contains("Game.PlayerService"));
    assert!(pset.contains("Game.B.ConfigModel"));
    // Qualified reference must not pull in the unrelated namespace sibling.
    assert!(!pset.contains("Game.A.ConfigModel"));

    let compiled = IosCompiledManaged {
        root_types: preserved,
        ..Default::default()
    };
    let xml = build_game_trim_roots_xml(&compiled).expect("non-empty trim xml");
    assert!(xml.contains("<type fullname=\"Game.PlayerService\" preserve=\"all\" />"));
    assert!(xml.contains("<type fullname=\"Game.B.ConfigModel\" preserve=\"all\" />"));
}

#[test]
fn ios_host_publish_paths_are_absolutized_for_relative_output_dirs() {
    let cwd = fs::canonicalize(std::env::current_dir().unwrap()).unwrap();
    let abs_root =
        std::env::temp_dir().join(format!("unbound-ios-rel-paths-{}", std::process::id()));
    let _ = fs::remove_dir_all(&abs_root);
    fs::create_dir_all(abs_root.join("ManagedAot")).unwrap();
    let abs_root = fs::canonicalize(&abs_root).unwrap();
    fs::write(abs_root.join("ManagedAot/ios_game.props"), b"<Project />").unwrap();

    // Build a relative path from `cwd` to `abs_root` (staying strictly outside the checkout).
    let mut rel_root = PathBuf::new();
    let cwd_comps: Vec<_> = cwd.components().collect();
    let dst_comps: Vec<_> = abs_root.components().collect();
    let common = cwd_comps
        .iter()
        .zip(dst_comps.iter())
        .take_while(|(a, b)| a == b)
        .count();
    for _ in common..cwd_comps.len() {
        rel_root.push("..");
    }
    for comp in &dst_comps[common..] {
        rel_root.push(comp.as_os_str());
    }
    // Only run relative-path assertion when cwd and temp_dir share a root/drive.
    if !rel_root.is_absolute() {
        let rel_props = rel_root.join("ManagedAot/ios_game.props");
        let rel_libs = rel_root.join("Libraries");
        assert!(!rel_props.is_absolute());
        assert!(!rel_libs.is_absolute());

        let (abs_props, abs_libs, abs_obj, abs_bin) =
            resolve_ios_host_publish_paths(&rel_props, &rel_libs).unwrap();

        assert!(abs_props.is_absolute(), "props path must be absolute");
        assert!(abs_libs.is_absolute(), "libs dir must be absolute");
        assert!(abs_obj.is_absolute(), "obj dir must be absolute");
        assert!(abs_bin.is_absolute(), "bin dir must be absolute");
        assert!(abs_props.starts_with(&abs_root));
        assert!(abs_libs.starts_with(&abs_root));
        assert!(abs_obj.starts_with(&abs_root));
        assert!(abs_bin.starts_with(&abs_root));
    }

    let _ = fs::remove_dir_all(&abs_root);
}

#[test]
fn compute_ios_aot_input_hash_invalidates_on_engine_trim_roots_and_escaped_paths() {
    let root = std::env::temp_dir().join(format!("unbound-ios-aot-hash-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let managed = root.join("managed");
    let host_dir = managed.join("Unbound.IosHost");
    let engine_dir = managed.join("UnityEngine");
    let api_tools_dir = managed.join("Unbound.ApiTools");
    let profiles_dir = root.join("data/profiles");
    let props_dir = root.join("out/A & B");
    fs::create_dir_all(&host_dir).unwrap();
    fs::create_dir_all(&engine_dir).unwrap();
    fs::create_dir_all(engine_dir.join("obj")).unwrap();
    fs::create_dir_all(&api_tools_dir).unwrap();
    fs::create_dir_all(&profiles_dir).unwrap();
    fs::create_dir_all(&props_dir).unwrap();

    let host_csproj = host_dir.join("Unbound.IosHost.csproj");
    fs::write(&host_csproj, "<Project />").unwrap();
    fs::write(engine_dir.join("Engine.cs"), "class E { int v = 1; }").unwrap();
    fs::write(engine_dir.join("obj/noise.txt"), "obj-v1").unwrap();
    fs::write(
        api_tools_dir.join("StubEmitter.cs"),
        "class S { int v = 1; }",
    )
    .unwrap();
    fs::write(
        managed.join("TrimRoots.xml"),
        "<linker><assembly fullname=\"A\"/></linker>",
    )
    .unwrap();
    fs::write(
        managed.join("BinaryFormatterRd.xml"),
        "<Directives><Application/></Directives>",
    )
    .unwrap();
    fs::write(managed.join("Directory.Build.props"), "<Project />").unwrap();
    fs::write(profiles_dir.join("class-ids.jsonl"), "{\"id\":1}\n").unwrap();

    let game_dll = props_dir.join("Game&Core.dll");
    fs::write(&game_dll, b"dll-v1").unwrap();
    let props_path = props_dir.join("ios_game.props");
    fs::write(
            &props_path,
            "<Project><ItemGroup><Reference Include=\"$(MSBuildThisFileDirectory)Game&amp;Core.dll\" /></ItemGroup></Project>",
        )
        .unwrap();

    let h0 =
        compute_ios_aot_input_hash(IosSdk::Device, true, &props_path, &host_csproj, None).unwrap();

    // Editing obj/ build artifacts must NOT churn the AOT input hash.
    fs::write(engine_dir.join("obj/noise.txt"), "obj-v2").unwrap();
    let h_obj =
        compute_ios_aot_input_hash(IosSdk::Device, true, &props_path, &host_csproj, None).unwrap();
    assert_eq!(h0, h_obj, "obj/ build noise must not invalidate AOT hash");

    // Editing XML-escaped DLL path (`Game&Core.dll`) MUST invalidate the hash.
    fs::write(&game_dll, b"dll-v2").unwrap();
    let h_dll =
        compute_ios_aot_input_hash(IosSdk::Device, true, &props_path, &host_csproj, None).unwrap();
    assert_ne!(
        h0, h_dll,
        "editing XML-escaped Reference DLL must invalidate hash"
    );

    // Editing managed/UnityEngine/*.cs MUST invalidate the hash.
    fs::write(engine_dir.join("Engine.cs"), "class E { int v = 2; }").unwrap();
    let h_eng =
        compute_ios_aot_input_hash(IosSdk::Device, true, &props_path, &host_csproj, None).unwrap();
    assert_ne!(
        h_dll, h_eng,
        "editing managed/UnityEngine must invalidate hash"
    );

    // Editing managed/TrimRoots.xml MUST invalidate the hash.
    fs::write(
        managed.join("TrimRoots.xml"),
        "<linker><assembly fullname=\"B\"/></linker>",
    )
    .unwrap();
    let h_trim =
        compute_ios_aot_input_hash(IosSdk::Device, true, &props_path, &host_csproj, None).unwrap();
    assert_ne!(h_eng, h_trim, "editing TrimRoots.xml must invalidate hash");

    // Editing data/profiles/ MUST invalidate the hash.
    fs::write(profiles_dir.join("class-ids.jsonl"), "{\"id\":2}\n").unwrap();
    let h_prof =
        compute_ios_aot_input_hash(IosSdk::Device, true, &props_path, &host_csproj, None).unwrap();
    assert_ne!(h_trim, h_prof, "editing data/profiles must invalidate hash");

    // Editing transitive stub-generator dependency managed/Unbound.ApiTools/ MUST invalidate the hash.
    fs::write(
        api_tools_dir.join("StubEmitter.cs"),
        "class S { int v = 2; }",
    )
    .unwrap();
    let h_api_tools =
        compute_ios_aot_input_hash(IosSdk::Device, true, &props_path, &host_csproj, None).unwrap();
    assert_ne!(
        h_prof, h_api_tools,
        "editing managed/Unbound.ApiTools must invalidate hash"
    );

    let _ = fs::remove_dir_all(&root);
}
