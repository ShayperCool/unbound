//! Permanent end-to-end regression test for `unbound doctor` resolving `unbound-compat.json`
//! script GUID aliases (such as URP's hidden `AssetVersion` MonoBehaviour embedded inside `.mat`
//! files). Before the fix, `FieldCoverageHost.Prepare` scanned only `.cs.meta` GUIDs from disk,
//! causing every material with an aliased `com.unity.*` script GUID to report
//! `classId: 114, NotSupportedException: script type is missing or its assembly failed to compile`.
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

#[test]
fn doctor_resolves_compat_alias_guids_in_embedded_material_monobehaviour() {
    if !has_unity_install() {
        eprintln!("skipping doctor_compat_alias test: Unity 6000.0.71f1 install not found");
        return;
    }

    let tmp = TempProject(std::env::temp_dir().join(format!(
        "unbound-doctor-compat-alias-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    )));
    let _ = fs::remove_dir_all(&tmp.0);
    let project_root = tmp.0.join("project");
    let pkg_store = tmp.0.join("unbound-packages");
    let pkg_root = pkg_store.join("com.unbound.sample@1.0.0");

    let asmdef_guid = "aaaa1111aaaa1111aaaa1111aaaa1111";
    let primary_script_guid = "bbbb2222bbbb2222bbbb2222bbbb2222";
    let unity_alias_guid = "d0353a89b1f911e48b9e16bdc9f2e058";
    let missing_script_guid = "deadbeefdeadbeefdeadbeefdeadbeef";
    let mat_ok_guid = "cccc3333cccc3333cccc3333cccc3333";
    let mat_missing_guid = "dddd4444dddd4444dddd4444dddd4444";

    // Clean-room `com.unbound.sample` replacing `com.unity.sample` with a compat GUID alias.
    write_file(
        &pkg_root.join("package.json"),
        "{\n  \"name\": \"com.unbound.sample\",\n  \"version\": \"1.0.0\"\n}\n",
    );
    write_file(
        &pkg_root.join("unbound-compat.json"),
        &format!(
            "{{\n  \"schemaVersion\": 1,\n  \"replaces\": \"com.unity.sample\",\n  \"compatVersion\": \"1.0.0\",\n  \"supportedVersions\": \">=1.0.0 <2.0.0\",\n  \"virtualPathAlias\": true,\n  \"guidMap\": {{\n    \"{unity_alias_guid}\": \"Editor/AssetVersion.cs\"\n  }}\n}}\n"
        ),
    );
    write_file(
        &pkg_root.join("Editor/Sample.Editor.asmdef"),
        "{\n  \"name\": \"Sample.Editor\",\n  \"includePlatforms\": [\n    \"Editor\"\n  ]\n}\n",
    );
    write_file(
        &pkg_root.join("Editor/Sample.Editor.asmdef.meta"),
        &format!("fileFormatVersion: 2\nguid: {asmdef_guid}\nAssemblyDefinitionImporter:\n"),
    );
    write_file(
        &pkg_root.join("Editor/AssetVersion.cs"),
        r#"using UnityEngine;

namespace Sample.Rendering.Editor
{
    internal sealed class AssetVersion : ScriptableObject
    {
        public int version;
    }
}
"#,
    );
    write_file(
        &pkg_root.join("Editor/AssetVersion.cs.meta"),
        &format!("fileFormatVersion: 2\nguid: {primary_script_guid}\nMonoImporter:\n"),
    );

    // Minimal project referencing `com.unity.sample` + two `.mat` files:
    // 1. `ValidAliased.mat`: embedded `AssetVersion` MonoBehaviour using the `com.unity.sample`
    //    alias GUID (must resolve with 0 incomplete entries).
    // 2. `MissingControl.mat`: embedded MonoBehaviour using an unmapped GUID (control proving
    //    `unbound doctor` still reports genuinely missing scripts as incomplete).
    write_file(
        &project_root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    );
    write_file(
        &project_root.join("Packages/manifest.json"),
        "{\n  \"dependencies\": {\n    \"com.unity.sample\": \"1.0.0\"\n  }\n}\n",
    );
    write_file(
        &project_root.join("Assets/Materials/ValidAliased.mat"),
        &format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &-5053571868404196523\nMonoBehaviour:\n  m_ObjectHideFlags: 11\n  m_CorrespondingSourceObject: {{fileID: 0}}\n  m_PrefabInstance: {{fileID: 0}}\n  m_PrefabAsset: {{fileID: 0}}\n  m_GameObject: {{fileID: 0}}\n  m_Enabled: 1\n  m_EditorHideFlags: 0\n  m_Script: {{fileID: 11500000, guid: {unity_alias_guid}, type: 3}}\n  m_Name: \n  m_EditorClassIdentifier: \n  version: 8\n--- !u!21 &2100000\nMaterial:\n  serializedVersion: 8\n  m_ObjectHideFlags: 0\n  m_Name: ValidAliased\n  m_Shader: {{fileID: 4800000, guid: 0000000000000000f000000000000000, type: 0}}\n"
        ),
    );
    write_file(
        &project_root.join("Assets/Materials/ValidAliased.mat.meta"),
        &format!("fileFormatVersion: 2\nguid: {mat_ok_guid}\nNativeFormatImporter:\n"),
    );
    write_file(
        &project_root.join("Assets/Materials/MissingControl.mat"),
        &format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &-1548881065561616543\nMonoBehaviour:\n  m_ObjectHideFlags: 11\n  m_GameObject: {{fileID: 0}}\n  m_Enabled: 1\n  m_Script: {{fileID: 11500000, guid: {missing_script_guid}, type: 3}}\n  m_Name: \n  version: 8\n--- !u!21 &2100000\nMaterial:\n  serializedVersion: 8\n  m_ObjectHideFlags: 0\n  m_Name: MissingControl\n  m_Shader: {{fileID: 4800000, guid: 0000000000000000f000000000000000, type: 0}}\n"
        ),
    );
    write_file(
        &project_root.join("Assets/Materials/MissingControl.mat.meta"),
        &format!("fileFormatVersion: 2\nguid: {mat_missing_guid}\nNativeFormatImporter:\n"),
    );

    let out = Command::new(env!("CARGO_BIN_EXE_unbound"))
        .args([
            "doctor",
            "--json",
            "-p",
            project_root.to_str().unwrap(),
            "--package-provider",
            "unbound",
            "--unbound-packages",
            pkg_store.to_str().unwrap(),
        ])
        .output()
        .expect("run unbound doctor");
    assert!(
        out.status.success(),
        "unbound doctor failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let report: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("parse doctor JSON output");
    let failed = report["messageAnalysisFailedAssemblies"]
        .as_array()
        .expect("messageAnalysisFailedAssemblies array");
    assert!(
        failed.is_empty(),
        "expected no failed assemblies, got: {failed:?}"
    );

    let incomplete = report["serializedFields"]["incomplete"]
        .as_array()
        .expect("serializedFields.incomplete array");
    assert!(
        !incomplete
            .iter()
            .any(|e| e["asset"] == "Assets/Materials/ValidAliased.mat"),
        "material with compat-aliased AssetVersion MonoBehaviour must NOT be reported incomplete, got: {incomplete:?}"
    );
    assert!(
        incomplete.iter().any(|e| {
            e["asset"] == "Assets/Materials/MissingControl.mat" && e["classId"] == 114
        }),
        "control material with unmapped script GUID must still be reported incomplete, got: {incomplete:?}"
    );
}
