use super::*;
use crate::ios_incremental::hash_dir_contents;
use walkdir::WalkDir;

#[test]
fn package_contents_and_hash() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-package-{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("project");
    fs::create_dir_all(root.join("Packages"))?;
    fs::create_dir_all(root.join("ProjectSettings"))?;
    fs::write(
        root.join("Packages/manifest.json"),
        r#"{"dependencies":{}}"#,
    )?;
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )?;
    fs::write(
        root.join("ProjectSettings/TimeManager.asset"),
        "%YAML 1.1\n--- !u!5 &1\nTimeManager:\n  m_TimeScale: 0.75\n",
    )?;

    for (id, name, data) in [
        (1, "Resources/Z.txt", "payload\n"),
        (2, "Resources/A.compute", "#pragma kernel Test\n"),
        (
            3,
            "Shaders/Flat.shader",
            r#"Shader "Example/Flat" { SubShader { Pass {} } }"#,
        ),
        (4, "Editor/Skip.txt", "editor"),
        (5, "StreamingAssets/Skip.txt", "streaming"),
        (6, "Resources/Font.ttf", "font bytes"),
        (7, "Resources/Clip.wav", "audio bytes"),
    ] {
        let path = root.join("Assets").join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, data)?;
        fs::write(
            path.with_added_extension("meta"),
            format!("fileFormatVersion: 2\nguid: {id:032x}\n"),
        )?;
    }
    let project = Project::open_with_options(
        &root,
        &unbound_project::OpenOptions {
            read_only: true,
            ..Default::default()
        },
    )?;
    let out = dir.join("pack");
    let (summary, index) = pack_ios_assets_incremental(&project, &out, &[], &[], None, true)?;
    assert_eq!(summary.resource_count, 4);
    assert_eq!(
        index
            .resources
            .iter()
            .map(|r| r.resource_path.as_str())
            .collect::<Vec<_>>(),
        ["A", "Clip", "Font", "Z"]
    );
    assert_eq!(index.assets.len(), 5);
    assert_eq!(index.shader_names, ["Example/Flat"]);
    assert_eq!(index.project_settings.time_scale, 0.75);
    let paths = WalkDir::new(&out)
        .into_iter()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.path().strip_prefix(&out).unwrap().to_owned())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        paths,
        BTreeSet::from([
            PathBuf::from("ProjectSettings/TimeManager.asset"),
            PathBuf::from("assets/index.json"),
            PathBuf::from(format!("audio/{:032x}.wav", 7)),
            PathBuf::from(format!("fonts/{:032x}.ttf", 6)),
            PathBuf::from(format!("raw/{:032x}.bin", 1)),
            PathBuf::from(format!("raw/{:032x}.bin", 2)),
            PathBuf::from("resources.json"),
        ])
    );
    let hash = hash_dir_contents(&out, false)?;
    // Captured before extracting the packaging plan. This includes every relative
    // path and byte, including both JSON indices and the staged settings.
    assert_eq!(
        hash,
        "5fa29310fa7740d8a8a85e0fc0814e1efabeb406c6511afc8780297243b59fce"
    );

    // The host can defer resources.json until after shader reconciliation.
    let deferred = dir.join("deferred");
    let (_, pending) = pack_ios_assets_incremental(&project, &deferred, &[], &[], None, false)?;
    assert!(!deferred.join("resources.json").exists());
    fs::write(
        deferred.join("resources.json"),
        serde_json::to_string_pretty(&pending)?,
    )?;
    assert_eq!(hash_dir_contents(&deferred, false)?, hash);
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn model_waves_deduplicate_dependencies() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-waves-{}",
        crate::incremental::unique_tmp_suffix()
    ));
    fs::create_dir_all(dir.join("Assets"))?;
    fs::create_dir_all(dir.join("Packages/com.example.models/Runtime"))?;
    fs::create_dir_all(dir.join("ProjectSettings"))?;
    fs::write(
        dir.join("Packages/manifest.json"),
        r#"{"dependencies":{"com.example.models":"file:com.example.models"}}"#,
    )?;
    fs::write(
        dir.join("Packages/com.example.models/package.json"),
        r#"{"name":"com.example.models","version":"1.0.0"}"#,
    )?;
    fs::write(
        dir.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )?;
    let late = "abcdef00000000000000000000000003";
    for (name, guid) in [
        ("Assets/Z.obj", "abcdef00000000000000000000000001"),
        ("Assets/A.obj", "abcdef00000000000000000000000002"),
        ("Packages/com.example.models/Runtime/Late.obj", late),
    ] {
        let path = dir.join(name);
        fs::write(&path, "v 0 0 0\n")?;
        fs::write(
            path.with_added_extension("meta"),
            format!("fileFormatVersion: 2\nguid: {guid}\n"),
        )?;
    }
    let project = Project::open_with_options(
        &dir,
        &unbound_project::OpenOptions {
            read_only: true,
            ..Default::default()
        },
    )?;
    let mut plan = PackagingPlan::discover(&project, &project.asset_db(), &[], &[])?;
    let first = plan.next_model_wave(&project)?;
    assert_eq!(
        first
            .iter()
            .map(|job| job.rel_str.as_str())
            .collect::<Vec<_>>(),
        ["Assets/A.obj", "Assets/Z.obj"]
    );
    // A model can reference a previously unseen package asset, itself, or a duplicate.
    plan.enqueue_dependencies(&[late.to_uppercase(), first[0].guid.clone(), late.into()]);
    let second = plan.next_model_wave(&project)?;
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].guid, late);
    assert!(plan.reachable_guids.contains(late));
    plan.enqueue_dependencies(&[late.into()]);
    assert!(plan.next_model_wave(&project)?.is_empty());
    fs::remove_dir_all(dir)?;
    Ok(())
}
