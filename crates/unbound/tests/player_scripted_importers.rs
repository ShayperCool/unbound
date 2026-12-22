//! Permanent end-to-end regression test for `unbound run --player` with Editor `ScriptedImporter`s:
//! verifies that a raw asset imported by a custom Editor-only `ScriptedImporter` (producing a
//! `Shader` + Editor-only metadata sub-asset) imports cleanly in `--player` mode, reuses its
//! validated manifest cache on warm runs, invalidates on source edits, AND keeps `UNITY_EDITOR`
//! and all Editor assemblies completely out of the Player runtime domain.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct TempProject(PathBuf);

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn has_unity_install() -> bool {
    let version = unbound_compat::UnityVersion::new(6000, 0, 71);
    unbound_project::install::UnityInstall::find_existing(version, version)
        .ok()
        .flatten()
        .is_some()
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn write_minimal_scripted_importer_project(root: &Path, shader_version: &str) {
    let importer_guid = "11112222333344445555666677778888";
    let asset_guid = "aaaa1111bbbb2222cccc3333dddd4444";
    let mat_guid = "bbbb1111cccc2222dddd3333eeee4444";
    let verifier_guid = "cccc1111dddd2222eeee3333ffff4444";
    let scene_guid = "dddd1111eeee2222ffff333300004444";
    let asmdef_guid = "eeee1111ffff22220000333311114444";

    write_file(
        &root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    );
    write_file(
        &root.join("ProjectSettings/EditorBuildSettings.asset"),
        &format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1045 &1\nEditorBuildSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {scene_guid}\n  m_configObjects: {{}}\n"
        ),
    );
    write_file(
        &root.join("Packages/manifest.json"),
        "{\n  \"dependencies\": {}\n}\n",
    );

    // Editor-only assembly containing a custom ScriptedImporter and an Editor-only metadata
    // ScriptableObject sub-asset (mirroring Unity.ShaderGraph.Editor's ShaderGraphImporter).
    write_file(
        &root.join("Assets/Editor/CustomImporters.Editor.asmdef"),
        "{\n  \"name\": \"CustomImporters.Editor\",\n  \"includePlatforms\": [\n    \"Editor\"\n  ]\n}\n",
    );
    write_file(
        &root.join("Assets/Editor/CustomImporters.Editor.asmdef.meta"),
        &format!("fileFormatVersion: 2\nguid: {asmdef_guid}\nAssemblyDefinitionImporter:\n"),
    );
    write_file(
        &root.join("Assets/Editor/TestMyShaderImporter.cs"),
        r#"using System.IO;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEngine;

public sealed class TestMyShaderMetadata : ScriptableObject
{
    public string EditorNote = "editor-only-subasset";
}

[ScriptedImporter(1, "myshader")]
public sealed class TestMyShaderImporter : ScriptedImporter
{
    public override void OnImportAsset(AssetImportContext ctx)
    {
        string shaderName = File.ReadAllText(ctx.assetPath).Trim();
        string source = "Shader \"" + shaderName + "\" { Properties { _Color (\"Color\", Color) = (0.25,0.5,0.75,1) } SubShader { Pass {} } }";
        Shader shader = ShaderUtil.CreateShaderAsset(ctx, source, false);
        ctx.AddObjectToAsset("MainAsset", shader);
        ctx.SetMainObject(shader);

        var meta = ScriptableObject.CreateInstance<TestMyShaderMetadata>();
        meta.name = "EditorMeta";
        ctx.AddObjectToAsset("EditorMeta", meta);
    }
}
"#,
    );
    write_file(
        &root.join("Assets/Editor/TestMyShaderImporter.cs.meta"),
        &format!("fileFormatVersion: 2\nguid: {importer_guid}\nMonoImporter:\n"),
    );

    // Raw asset imported by TestMyShaderImporter + Material referencing the imported Shader.
    write_file(
        &root.join("Assets/Custom/TestTint.myshader"),
        &format!("Custom/PlayerScriptedShader{shader_version}\n"),
    );
    write_file(
        &root.join("Assets/Custom/TestTint.myshader.meta"),
        &format!(
            "fileFormatVersion: 2\nguid: {asset_guid}\nScriptedImporter:\n  internalIDToNameTable:\n  - first:\n      48: 4800000\n    second: MainAsset\n  externalObjects: {{}}\n  serializedVersion: 2\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n  script: {{fileID: 11500000, guid: {importer_guid}, type: 3}}\n"
        ),
    );
    write_file(
        &root.join("Assets/Custom/TestMat.mat"),
        &format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  serializedVersion: 8\n  m_ObjectHideFlags: 0\n  m_Name: TestMat\n  m_Shader: {{fileID: 4800000, guid: {asset_guid}, type: 3}}\n  m_SavedProperties:\n    serializedVersion: 3\n    m_TexEnvs: []\n    m_Ints: []\n    m_Floats: []\n    m_Colors: []\n"
        ),
    );
    write_file(
        &root.join("Assets/Custom/TestMat.mat.meta"),
        &format!(
            "fileFormatVersion: 2\nguid: {mat_guid}\nNativeFormatImporter:\n  mainObjectFileID: 2100000\n"
        ),
    );

    // Runtime MonoBehaviour verifying both the imported Shader and strict Player runtime isolation.
    write_file(
        &root.join("Assets/Scripts/PlayerImporterVerifier.cs"),
        r#"using System;
using UnityEngine;

public sealed class PlayerImporterVerifier : MonoBehaviour
{
    public Material TargetMaterial;

    void Start()
    {
#if UNITY_EDITOR
        bool hasUnityEditorDefine = true;
#else
        bool hasUnityEditorDefine = false;
#endif
        bool editorAssemblyLoaded = false;
        foreach (var asm in AppDomain.CurrentDomain.GetAssemblies())
        {
            string name = asm.GetName().Name ?? "";
            if (name == "CustomImporters.Editor" || name == "Assembly-CSharp-Editor")
                editorAssemblyLoaded = true;
        }
        bool shaderOk = TargetMaterial != null && TargetMaterial.shader != null;
        string shaderName = shaderOk ? TargetMaterial.shader.name : "<null>";
        Debug.Log("PLAYER_IMPORTER_CHECK unity_editor=" + hasUnityEditorDefine
            + " editor_asm=" + editorAssemblyLoaded
            + " shader_ok=" + shaderOk
            + " shader_name=" + shaderName);
    }
}
"#,
    );
    write_file(
        &root.join("Assets/Scripts/PlayerImporterVerifier.cs.meta"),
        &format!("fileFormatVersion: 2\nguid: {verifier_guid}\nMonoImporter:\n"),
    );

    // Minimal scene referencing the verifier and TargetMaterial.
    write_file(
        &root.join("Assets/Scenes/Main.unity"),
        &format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_ObjectHideFlags: 0\n  m_Component:\n  - component: {{fileID: 101}}\n  - component: {{fileID: 102}}\n  m_Layer: 0\n  m_Name: Verifier\n  m_TagString: Untagged\n  m_IsActive: 1\n--- !u!4 &101\nTransform:\n  m_ObjectHideFlags: 0\n  m_GameObject: {{fileID: 100}}\n  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n  m_LocalPosition: {{x: 0, y: 0, z: 0}}\n  m_LocalScale: {{x: 1, y: 1, z: 1}}\n  m_Children: []\n  m_Father: {{fileID: 0}}\n--- !u!114 &102\nMonoBehaviour:\n  m_ObjectHideFlags: 0\n  m_GameObject: {{fileID: 100}}\n  m_Enabled: 1\n  m_Script: {{fileID: 11500000, guid: {verifier_guid}, type: 3}}\n  TargetMaterial: {{fileID: 2100000, guid: {mat_guid}, type: 2}}\n"
        ),
    );
    write_file(
        &root.join("Assets/Scenes/Main.unity.meta"),
        &format!("fileFormatVersion: 2\nguid: {scene_guid}\nDefaultImporter:\n"),
    );
}

fn run_player_headless(project: &Path) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_unbound"))
        .args(["run", "--player", "--headless", "5", "-p"])
        .arg(project)
        .env("UNBOUND_LOG", "info")
        .env("UNBOUND_OFFLINE", "1")
        .output()
        .unwrap();
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "unbound run --player failed:\n{combined}"
    );
    combined
}

#[test]
fn player_run_imports_editor_scripted_importer_assets_without_loading_editor_assemblies() {
    if !has_unity_install() {
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "unbound-player-scripted-e2e-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let _guard = TempProject(root.clone());
    write_minimal_scripted_importer_project(&root, "V1");

    // 1. Cold run: isolated import phase runs Editor ScriptedImporter; player runtime loads
    //    the imported Shader with UNITY_EDITOR=false and zero Editor assemblies loaded.
    let cold_log = run_player_headless(&root);
    assert!(
        !cold_log.contains("is not a loaded importer class"),
        "unexpected skipped ScriptedImporter warning on cold run:\n{cold_log}"
    );
    assert!(
        cold_log.contains(
            "PLAYER_IMPORTER_CHECK unity_editor=False editor_asm=False shader_ok=True shader_name=Custom/PlayerScriptedShaderV1"
        ),
        "cold run did not verify scripted asset + player isolation:\n{cold_log}"
    );

    // 2. Warm run: content-addressed manifest hits cleanly without re-running Editor import.
    let warm_log = run_player_headless(&root);
    assert!(
        warm_log.contains("reusing 1 validated pre-imported scripted asset(s) for --player"),
        "warm run did not reuse validated pre-imported manifest:\n{warm_log}"
    );
    assert!(
        warm_log.contains(
            "PLAYER_IMPORTER_CHECK unity_editor=False editor_asm=False shader_ok=True shader_name=Custom/PlayerScriptedShaderV1"
        ),
        "warm run did not verify scripted asset + player isolation:\n{warm_log}"
    );

    // 3. Source edit: editing the scripted asset invalidates the manifest and re-imports V2.
    write_file(
        &root.join("Assets/Custom/TestTint.myshader"),
        "Custom/PlayerScriptedShaderV2\n",
    );
    let edited_log = run_player_headless(&root);
    assert!(
        !edited_log.contains("reusing 1 validated pre-imported scripted asset(s) for --player"),
        "source edit should have invalidated the pre-imported manifest:\n{edited_log}"
    );
    assert!(
        edited_log.contains(
            "PLAYER_IMPORTER_CHECK unity_editor=False editor_asm=False shader_ok=True shader_name=Custom/PlayerScriptedShaderV2"
        ),
        "edited run did not pick up re-imported V2 shader:\n{edited_log}"
    );

    // 4. On-demand import path: remove the asset entry from the complete manifest so startup
    //    warm-hits with 0 pre-imported entries, forcing runtime TryImportOnDemandForPlayer ->
    //    player-import-scripted-asset -> isolated child process (--guid).
    let manifest_path =
        root.join("Library/Unbound/PlayerScriptedImports/v1/manifest_Standalone.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    manifest["assets"] = serde_json::json!({});
    fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let on_demand_log = run_player_headless(&root);
    assert!(
        on_demand_log.contains("reusing 0 validated pre-imported scripted asset(s) for --player"),
        "expected startup warm-hit with 0 entries to exercise on-demand import:\n{on_demand_log}"
    );
    assert!(
        on_demand_log.contains(
            "PLAYER_IMPORTER_CHECK unity_editor=False editor_asm=False shader_ok=True shader_name=Custom/PlayerScriptedShaderV2"
        ),
        "on-demand import did not restore V2 shader while keeping player isolation:\n{on_demand_log}"
    );

    // 5. Partial on-demand manifest (isComplete: false) must NEVER satisfy startup validation.
    let mut partial: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    partial["isComplete"] = serde_json::json!(false);
    fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&partial).unwrap(),
    )
    .unwrap();
    let after_partial_log = run_player_headless(&root);
    assert!(
        !after_partial_log.contains("reusing "),
        "incomplete manifest should have been rejected at startup:\n{after_partial_log}"
    );
    assert!(
        after_partial_log.contains(
            "PLAYER_IMPORTER_CHECK unity_editor=False editor_asm=False shader_ok=True shader_name=Custom/PlayerScriptedShaderV2"
        ),
        "startup re-import after incomplete manifest failed:\n{after_partial_log}"
    );
}
