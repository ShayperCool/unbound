use super::aot::*;
use super::pipeline::*;
use super::trim_roots::*;
use super::*;
use crate::ios_incremental::{
    IOS_MANAGED_CACHE_VERSION, blake3_file_hex, copy_file_if_changed, hash_file_into, hash_str,
    ios_cache_root, prune_directory_to_expected, sync_dir_into_expected,
    sync_file_from_cache_if_changed, write_str_if_changed,
};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use unbound_compat::CompileMode;
use unbound_project::{Project, plugins::Plugin};
use walkdir::WalkDir;

pub(super) fn resolve_ios_scenes(
    project: &Project,
    override_scenes: &[String],
) -> (Vec<PathBuf>, [f32; 4]) {
    let mut clear_color = [0.192f32, 0.302, 0.475, 1.0];

    let enabled_scenes: Vec<PathBuf> = if !override_scenes.is_empty() {
        crate::asset_discovery::resolve_override_scenes(project, override_scenes)
            .into_iter()
            .map(|(_, path)| path)
            .filter(|p| p.is_file())
            .collect()
    } else {
        project
            .settings
            .build_scenes
            .iter()
            .filter(|s| s.enabled)
            .map(|s| project.root.join(&s.path))
            .filter(|p| p.is_file())
            .collect()
    };

    let scene_paths = if enabled_scenes.is_empty() {
        find_first_unity_scene(&project.root).into_iter().collect()
    } else {
        enabled_scenes
    };

    for scene_path in &scene_paths {
        if let Ok(text) = fs::read_to_string(scene_path)
            && let Some(c) = extract_camera_clear_color(&text)
        {
            clear_color = c;
            break;
        }
    }
    (scene_paths, clear_color)
}

pub(super) fn stage_additional_streaming_assets_incremental(
    entries: &[crate::build_callbacks::AdditionalStreamingAsset],
    streaming_assets_root: &Path,
    expected_rel_files: &mut BTreeSet<PathBuf>,
) -> Result<usize> {
    let mut staged = 0usize;
    for entry in entries {
        if !entry.source_path.exists() {
            continue;
        }
        let target_base = if entry.target_relative_path.is_empty() {
            streaming_assets_root.to_path_buf()
        } else {
            let normalized = entry.target_relative_path.replace('\\', "/");
            let rel = Path::new(&normalized);
            let mut safe = true;
            for comp in rel.components() {
                if !matches!(
                    comp,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                ) {
                    safe = false;
                    break;
                }
            }
            if !safe {
                continue;
            }
            streaming_assets_root.join(rel)
        };
        if entry.source_path.is_file() {
            let dst = if entry.target_relative_path.is_empty() {
                match entry.source_path.file_name() {
                    Some(name) => target_base.join(name),
                    None => continue,
                }
            } else {
                target_base
            };
            copy_file_if_changed(&entry.source_path, &dst)?;
            if let Ok(rel) = dst.strip_prefix(streaming_assets_root) {
                expected_rel_files.insert(rel.to_path_buf());
            }
            staged += 1;
        } else if entry.source_path.is_dir() {
            let stats = sync_dir_into_expected(
                &entry.source_path,
                &target_base,
                true,
                expected_rel_files,
                streaming_assets_root,
            )?;
            staged += stats.files_written + stats.files_unchanged;
        }
    }
    Ok(staged)
}

/// Finalizes `Data/unbound/scenes/` for the iOS runtime manifest: prefers baked `{idx}.udoc`
/// scenes produced by `pack_ios_assets_incremental`, falls back to copying raw `{idx}.unity`
/// via `copy_file_if_changed`, and prunes any stale `.unity`/`.udoc` files from prior builds.
pub(super) fn finalize_packed_ios_scenes(
    scene_paths: &[PathBuf],
    scenes_out_dir: &Path,
) -> Result<Vec<String>> {
    fs::create_dir_all(scenes_out_dir)?;
    let mut packed_scenes = Vec::with_capacity(scene_paths.len());
    let mut expected_scene_files: BTreeSet<PathBuf> = BTreeSet::new();
    for (idx, scene_path) in scene_paths.iter().enumerate() {
        let udoc_name = format!("{idx}.udoc");
        if scenes_out_dir.join(&udoc_name).is_file() {
            packed_scenes.push(format!("scenes/{udoc_name}"));
            expected_scene_files.insert(PathBuf::from(udoc_name));
        } else {
            let unity_name = format!("{idx}.unity");
            copy_file_if_changed(scene_path, &scenes_out_dir.join(&unity_name))?;
            packed_scenes.push(format!("scenes/{unity_name}"));
            expected_scene_files.insert(PathBuf::from(unity_name));
        }
    }
    prune_directory_to_expected(scenes_out_dir, &expected_scene_files, false)?;
    Ok(packed_scenes)
}

pub(super) fn find_first_unity_scene(project_root: &Path) -> Option<PathBuf> {
    let assets = project_root.join("Assets");
    if !assets.is_dir() {
        return None;
    }
    let mut scenes = Vec::new();
    for entry in WalkDir::new(&assets).into_iter().filter_map(|e| e.ok()) {
        if entry.file_type().is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("unity"))
        {
            scenes.push(entry.path().to_path_buf());
        }
    }
    scenes.sort();
    scenes.into_iter().next()
}

pub(super) fn extract_camera_clear_color(scene_yaml: &str) -> Option<[f32; 4]> {
    let idx = scene_yaml.find("m_BackGroundColor:")?;
    let line = scene_yaml[idx..].lines().next()?;
    let brace_start = line.find('{')?;
    let brace_end = line.find('}')?;
    let inner = &line[brace_start + 1..brace_end];
    let mut r = 0.192f32;
    let mut g = 0.302f32;
    let mut b = 0.475f32;
    let mut a = 1.0f32;
    for part in inner.split(',') {
        let mut kv = part.split(':');
        let key = kv.next()?.trim();
        let val: f32 = kv.next()?.trim().parse().ok()?;
        match key {
            "r" => r = val,
            "g" => g = val,
            "b" => b = val,
            "a" => a = val,
            _ => {}
        }
    }
    Some([r, g, b, a])
}

pub(super) fn prepare_ios_build_callbacks(
    project: &Project,
    args: &IosBuildArgs,
    sdk: IosSdk,
    runtime_slot: &mut crate::execute_method::RuntimeHandle<'_>,
) -> Result<crate::build_callbacks::PreparedBuildCallbacks> {
    if args.no_build_callbacks || (args.skip_scripts && !args.run_build_callbacks) {
        return Ok(crate::build_callbacks::PreparedBuildCallbacks::default());
    }
    match runtime_slot {
        crate::execute_method::RuntimeHandle::Shared(_) => {
            Ok(crate::build_callbacks::PreparedBuildCallbacks {
                preprocess_count: 1,
                post_generate_gradle_count: 0,
                postprocess_count: 1,
                excluded_plugins: Vec::new(),
                editor_domain_loaded: true,
            })
        }
        crate::execute_method::RuntimeHandle::Owned(owned_slot) => {
            crate::build_callbacks::prepare_editor_build_callbacks(
                project,
                "iOS",
                Some(sdk.unity_sdk_version()),
                &[],
                args.run_build_callbacks,
                args.no_build_callbacks,
                args.skip_scripts,
                owned_slot,
            )
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn invoke_ios_build_callbacks(
    runtime: &unbound_host::ManagedRuntime,
    phase: &str,
    sdk: IosSdk,
    output_path: &Path,
    release: bool,
    total_size: u64,
    elapsed_ms: f64,
    succeeded: bool,
) -> Result<Vec<String>> {
    crate::build_callbacks::invoke_build_callbacks(
        runtime,
        phase,
        "iOS",
        Some(sdk.unity_sdk_version()),
        output_path,
        None,
        release,
        false,
        total_size,
        elapsed_ms,
        succeeded,
    )
}

pub(super) fn is_test_or_editor_assembly(name: &str) -> bool {
    let lower = name.trim_end_matches(".dll").to_ascii_lowercase();
    lower == "unityengine.testrunner"
        || lower == "nunit.framework"
        || lower == "unity.performancetesting"
        || lower.starts_with("unityeditor")
        || lower.ends_with(".editor")
        || lower.ends_with(".tests")
        || lower.ends_with(".test")
        || lower.ends_with(".testframework")
}

pub(super) fn collect_referenced_script_guids(
    project_root: &Path,
    scene_paths: &[PathBuf],
) -> BTreeSet<String> {
    let mut guids = BTreeSet::new();
    let mut scan_yaml = |text: &str| {
        let bytes = text.as_bytes();
        let needle = b"guid:";
        let mut i = 0;
        while i + needle.len() < bytes.len() {
            if &bytes[i..i + needle.len()] == needle {
                let mut j = i + needle.len();
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let start = j;
                while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
                    j += 1;
                }
                if j - start == 32
                    && let Ok(s) = std::str::from_utf8(&bytes[start..j])
                {
                    guids.insert(s.to_ascii_lowercase());
                }
                i = j;
            } else {
                i += 1;
            }
        }
    };

    // 1. Scan build scenes directly from their source `.unity` files.
    for scene_path in scene_paths {
        if scene_path.is_file()
            && let Ok(text) = fs::read_to_string(scene_path)
        {
            scan_yaml(&text);
        }
    }

    // 2. Scan prefabs & ScriptableObject `.asset` files in `Resources/` folders (outside `Editor/`).
    let assets_dir = project_root.join("Assets");
    if assets_dir.is_dir() {
        for entry in WalkDir::new(&assets_dir).into_iter().filter_map(|e| e.ok()) {
            if !entry.file_type().is_file() {
                continue;
            }
            let Ok(rel) = entry.path().strip_prefix(project_root) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let segs: Vec<&str> = rel_str.split('/').collect();
            if segs.iter().any(|s| s.eq_ignore_ascii_case("Editor"))
                || !segs.iter().any(|s| s.eq_ignore_ascii_case("Resources"))
            {
                continue;
            }
            if entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| {
                    e.eq_ignore_ascii_case("prefab") || e.eq_ignore_ascii_case("asset")
                })
                && let Ok(text) = fs::read_to_string(entry.path())
            {
                scan_yaml(&text);
            }
        }
    }
    guids
}

/// Returns `true` when a managed precompiled plugin DLL is eligible for staging into an iOS
/// player build. Always excludes analyzers, non-iOS plugins, and `Editor/` paths; keeps
/// iOS-compatible plugins under `Tests/` when a compiled player assembly actually referenced
/// that DLL during compilation (preventing runtime `FileNotFoundException`).
pub(super) fn is_eligible_ios_managed_plugin(
    plugin: &Plugin,
    graph_plugin_paths: &HashSet<&Path>,
) -> bool {
    if plugin.analyzer || !plugin.compatible_with("iOS") || !plugin.file.is_file() {
        return false;
    }
    if plugin
        .path
        .split('/')
        .any(|seg| seg.eq_ignore_ascii_case("Editor"))
    {
        return false;
    }
    if plugin
        .path
        .split('/')
        .any(|seg| seg.eq_ignore_ascii_case("Tests"))
        && !graph_plugin_paths.contains(plugin.file.as_path())
    {
        return false;
    }
    !plugin.file_name().is_empty()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CachedIosManagedMeta {
    pub(super) format_version: u32,
    pub(super) dll_hashes: BTreeMap<String, String>,
    pub(super) compiled: IosCompiledManaged,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compute_ios_managed_cache_key(
    project: &Project,
    graph: &unbound_project::assemblies::Graph,
    request: &unbound_project::compile::CompileRequest,
    selected_plugins: &[&Plugin],
    link_rules: &UnityLinkRules,
    referenced_script_guids: &BTreeSet<String>,
    extra_reachable_guids: &BTreeSet<String>,
    serialize_reference_types: &BTreeSet<(String, String)>,
    is_release: bool,
    extra_scripting_defines: &[String],
) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-ios-managed-v1\0");
    hasher.update(&IOS_MANAGED_CACHE_VERSION.to_le_bytes());
    hash_str(&mut hasher, &project.version.to_string());
    hasher.update(&[u8::from(is_release)]);
    for def in extra_scripting_defines {
        hash_str(&mut hasher, def);
    }
    for pass in crate::il_passes::ALL_MOBILE_IL_PASSES {
        hash_str(&mut hasher, pass);
    }

    // Hash the Unbound managed runtime/compiler/engine DLLs so engine updates invalidate caches.
    if let Ok(managed_dir) = unbound_host::managed_dir()
        && managed_dir.is_dir()
    {
        let mut eng_dlls: Vec<PathBuf> = fs::read_dir(&managed_dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")))
            .collect();
        eng_dlls.sort();
        hasher.update(&(eng_dlls.len() as u64).to_le_bytes());
        for dll in eng_dlls {
            hash_str(
                &mut hasher,
                dll.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            );
            hash_file_into(&mut hasher, &dll)?;
        }
    } else {
        hasher.update(&[0u8]);
    }

    let req_bytes = serde_json::to_vec(request)?;
    hasher.update(&(req_bytes.len() as u64).to_le_bytes());
    hasher.update(&req_bytes);

    // Hash every C# source, its .meta, and every .asmdef in the player script graph.
    let mut asm_indices: Vec<usize> = (0..graph.assemblies.len()).collect();
    asm_indices.sort_by(|&a, &b| graph.assemblies[a].name.cmp(&graph.assemblies[b].name));
    hasher.update(&(asm_indices.len() as u64).to_le_bytes());
    for ai in asm_indices {
        let asm = &graph.assemblies[ai];
        hash_str(&mut hasher, &asm.name);
        hasher.update(&[u8::from(asm.editor_only)]);
        if let Some(asmdef) = &asm.asmdef {
            hash_str(&mut hasher, &asmdef.to_string_lossy());
            hash_file_into(&mut hasher, asmdef)?;
        } else {
            hasher.update(&[0u8]);
        }
        let mut sources: Vec<&PathBuf> = asm.sources.iter().map(|s| &s.file).collect();
        sources.sort();
        hasher.update(&(sources.len() as u64).to_le_bytes());
        for src in sources {
            hash_str(&mut hasher, &src.to_string_lossy());
            hash_file_into(&mut hasher, src)?;
            let meta = PathBuf::from(format!("{}.meta", src.display()));
            hash_file_into(&mut hasher, &meta)?;
        }
    }

    // Hash selected precompiled managed plugins and their .meta files.
    hasher.update(&(selected_plugins.len() as u64).to_le_bytes());
    for plugin in selected_plugins {
        hash_str(&mut hasher, &plugin.path);
        hash_file_into(&mut hasher, &plugin.file)?;
        let meta = PathBuf::from(format!("{}.meta", plugin.file.display()));
        hash_file_into(&mut hasher, &meta)?;
    }

    // Hash all additional compile-time referenced files (analyzers, additional files,
    // assembly-referenced plugins, and aliased references) so in-place edits invalidate caches.
    let mut extra_compile_inputs: BTreeSet<PathBuf> = BTreeSet::new();
    for p in &request.analyzers {
        extra_compile_inputs.insert(p.clone());
    }
    for asm in &request.assemblies {
        for p in &asm.plugins {
            extra_compile_inputs.insert(p.clone());
        }
        for p in &asm.analyzers {
            extra_compile_inputs.insert(p.clone());
        }
        for p in &asm.additional_files {
            extra_compile_inputs.insert(p.clone());
        }
        for ar in &asm.aliased_references {
            extra_compile_inputs.insert(ar.path.clone());
        }
    }
    hasher.update(&(extra_compile_inputs.len() as u64).to_le_bytes());
    for p in &extra_compile_inputs {
        hash_str(&mut hasher, &p.to_string_lossy());
        hash_file_into(&mut hasher, p)?;
    }

    // Hash link.xml source files.
    hasher.update(&(link_rules.source_files.len() as u64).to_le_bytes());
    for lf in &link_rules.source_files {
        hash_str(&mut hasher, &lf.to_string_lossy());
        hash_file_into(&mut hasher, lf)?;
    }

    // Hash compat GUID aliases deterministically.
    let mut aliases: Vec<(String, Vec<String>)> = project
        .compat_guid_aliases_by_file()
        .into_iter()
        .map(|(k, mut v)| {
            v.sort();
            (k.to_string_lossy().into_owned(), v)
        })
        .collect();
    aliases.sort_by(|a, b| a.0.cmp(&b.0));
    hasher.update(&(aliases.len() as u64).to_le_bytes());
    for (p, list) in aliases {
        hash_str(&mut hasher, &p);
        hasher.update(&(list.len() as u64).to_le_bytes());
        for a in list {
            hash_str(&mut hasher, &a);
        }
    }

    // Hash reachable script GUIDs and SerializeReference types (affect NativeAOT trim roots).
    hasher.update(&(referenced_script_guids.len() as u64).to_le_bytes());
    for g in referenced_script_guids {
        hash_str(&mut hasher, g);
    }
    hasher.update(&(extra_reachable_guids.len() as u64).to_le_bytes());
    for g in extra_reachable_guids {
        hash_str(&mut hasher, g);
    }
    hasher.update(&(serialize_reference_types.len() as u64).to_le_bytes());
    for (a, t) in serialize_reference_types {
        hash_str(&mut hasher, a);
        hash_str(&mut hasher, t);
    }

    Ok(hasher.finalize().to_hex().to_string())
}

pub(super) fn try_load_cached_ios_managed(
    cache_dir: &Path,
    out_dir: &Path,
) -> Result<Option<IosCompiledManaged>> {
    let meta_path = cache_dir.join("meta.json");
    let Ok(meta_text) = fs::read_to_string(&meta_path) else {
        return Ok(None);
    };
    let Ok(mut cached): std::result::Result<CachedIosManagedMeta, _> =
        serde_json::from_str(&meta_text)
    else {
        return Ok(None);
    };
    if cached.format_version != IOS_MANAGED_CACHE_VERSION {
        return Ok(None);
    }
    if let Some(ref fdir) = cached.compiled.facade_dir
        && !fdir.is_dir()
    {
        return Ok(None);
    }
    let dlls_cache_dir = cache_dir.join("dlls");
    let mut staged_files: Vec<(String, PathBuf, String)> =
        Vec::with_capacity(cached.compiled.packed_paths.len());
    for packed in &cached.compiled.packed_paths {
        let Some(fname) = packed.strip_prefix("managed/") else {
            return Ok(None);
        };
        let Some(expected_hash) = cached.dll_hashes.get(fname) else {
            return Ok(None);
        };
        let src = dlls_cache_dir.join(fname);
        if !src.is_file() {
            return Ok(None);
        }
        if blake3_file_hex(&src).ok().as_deref() != Some(expected_hash.as_str()) {
            return Ok(None);
        }
        staged_files.push((fname.to_string(), src, expected_hash.clone()));
    }

    fs::create_dir_all(out_dir)?;
    let mut expected_out: BTreeSet<PathBuf> = BTreeSet::new();
    let mut new_dll_paths: Vec<PathBuf> = Vec::with_capacity(staged_files.len());
    for (fname, src, expected_hash) in staged_files {
        let dest = out_dir.join(&fname);
        sync_file_from_cache_if_changed(&src, &dest, &expected_hash)?;
        expected_out.insert(PathBuf::from(fname));
        new_dll_paths.push(dest);
    }
    prune_directory_to_expected(out_dir, &expected_out, false)?;
    cached.compiled.dll_paths = new_dll_paths;
    Ok(Some(cached.compiled))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compile_ios_scripts(
    project: &Project,
    out_dir: &Path,
    scene_paths: &[PathBuf],
    extra_reachable_guids: &BTreeSet<String>,
    serialize_reference_types: &BTreeSet<(String, String)>,
    is_release: bool,
    extra_scripting_defines: &[String],
    clean: bool,
    runtime_slot: &mut crate::execute_method::RuntimeHandle<'_>,
) -> Result<IosCompiledManaged> {
    let plugins = unbound_runtime::prepare_plugins(project);
    let graph = project.script_graph_with_plugins(CompileMode::Player, "iOS", &plugins)?;
    let mut graph_sources = crate::package_gate::collect_graph_source_paths(&graph);
    graph_sources.extend(
        plugins
            .iter()
            .filter(|p| p.compatible_with("iOS"))
            .map(|p| p.file.clone()),
    );
    crate::package_gate::verify_player_outputs(project, &graph_sources)?;
    let editor_only_assemblies: BTreeSet<String> = graph
        .assemblies
        .iter()
        .filter(|a| a.editor_only)
        .map(|a| a.name.to_ascii_lowercase())
        .collect();
    let is_excluded_asm = |name: &str| {
        let simple = name.strip_suffix(".dll").unwrap_or(name);
        is_test_or_editor_assembly(simple)
            || editor_only_assemblies.contains(&simple.to_ascii_lowercase())
    };
    let link_rules = scan_unity_link_xml(&project.root, &project.packages)?;

    let mut request = project.compile_request(
        &graph,
        CompileMode::Player,
        false,
        if is_release {
            unbound_project::CodeOptimization::Release
        } else {
            unbound_project::CodeOptimization::Debug
        },
    );
    // Pin delegate arguments passed to `[DllImport]` / `Marshal.GetFunctionPointerForDelegate`
    // (including inside static constructors) so NativeAOT GC never collects reverse-P/Invoke
    // thunks retained by native iOS SDKs, while preserving the Unity profile's language version.
    request.pin_pinvoke_callbacks = true;
    for asm in &mut request.assemblies {
        if is_release {
            // Unity Release iOS builds do not define `DEVELOPMENT_BUILD` or `DEBUG`.
            asm.defines
                .retain(|d| d != "DEVELOPMENT_BUILD" && d != "DEBUG");
        }
        for define in extra_scripting_defines {
            let trimmed = define.trim();
            if !trimmed.is_empty() && !asm.defines.iter().any(|d| d == trimmed) {
                asm.defines.push(trimmed.to_string());
            }
        }
    }

    let graph_plugin_paths: HashSet<&Path> = graph
        .assemblies
        .iter()
        .filter(|asm| !is_excluded_asm(&asm.name))
        .flat_map(|asm| asm.plugins.iter().map(PathBuf::as_path))
        .collect();
    let eligible_plugins: Vec<&Plugin> = plugins
        .iter()
        .filter(|plugin| {
            if !is_eligible_ios_managed_plugin(plugin, &graph_plugin_paths) {
                return false;
            }
            let file_name = plugin.file_name();
            let simple = file_name.strip_suffix(".dll").unwrap_or(file_name);
            !is_excluded_asm(simple)
        })
        .collect();
    let selected_plugins = unbound_project::assemblies::select_staged_plugins(
        eligible_plugins,
        &graph,
        &project.profile,
    );
    let referenced_script_guids = collect_referenced_script_guids(&project.root, scene_paths);

    // Check content-addressed managed compilation + Cecil IL pass cache before starting CoreCLR.
    let managed_cache_key = compute_ios_managed_cache_key(
        project,
        &graph,
        &request,
        &selected_plugins,
        &link_rules,
        &referenced_script_guids,
        extra_reachable_guids,
        serialize_reference_types,
        is_release,
        extra_scripting_defines,
    )?;
    let managed_cache_root = ios_cache_root(&project.unbound_dir()).join("managed");
    let managed_cache_dir = managed_cache_root.join(&managed_cache_key);
    if !clean && let Some(cached) = try_load_cached_ios_managed(&managed_cache_dir, out_dir)? {
        println!(
            "Reused cached iOS managed assemblies ({} DLL(s))",
            cached.dll_paths.len()
        );
        return Ok(cached);
    }

    let mut result = IosCompiledManaged::default();
    result.link_rules = link_rules;
    if !result.link_rules.source_files.is_empty() {
        println!(
            "Scanned {} Unity link.xml file(s) ({} assembly rule(s)) for NativeAOT trimmer roots",
            result.link_rules.source_files.len(),
            result.link_rules.assemblies.len()
        );
    }

    let mut initializer_types: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut preserved_types: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut serializable_types: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    // Discover custom attributes derived from `UnityEngine.Scripting.PreserveAttribute` so
    // types attributed with them are rooted under NativeAOT just like UnityLinker does.
    let mut preserve_attr_names: BTreeSet<String> = [
        "Preserve".to_string(),
        "PreserveAttribute".to_string(),
        "UnityEngine.Scripting.Preserve".to_string(),
        "UnityEngine.Scripting.PreserveAttribute".to_string(),
        // Common Unity DI attributes (Zenject/Extenject, VContainer, Reflex) that derive from
        // PreserveAttribute in precompiled assemblies and rely on reflection instantiation.
        "Inject".to_string(),
        "InjectAttribute".to_string(),
        "InjectLocal".to_string(),
        "InjectOptional".to_string(),
    ]
    .into_iter()
    .collect();
    let mut source_cache: Vec<(usize, usize, Option<String>)> = Vec::new();
    for (ai, asm) in graph.assemblies.iter().enumerate() {
        for (si, src) in asm.sources.iter().enumerate() {
            let text = unbound_project::script_class::read_source_text(&src.file);
            if let Some(ref t) = text
                && t.contains("PreserveAttribute")
            {
                for derived in extract_preserve_derived_attribute_names(t) {
                    preserve_attr_names.insert(derived);
                }
            }
            source_cache.push((ai, si, text));
        }
    }

    // Build script GUID -> (assembly, namespace, class_name, execution_order) table from sources + .meta.
    let file_aliases = project.compat_guid_aliases_by_file();
    let mut player_class_bases: Vec<(String, String, String, bool, Vec<String>)> = Vec::new();
    let mut all_player_types_by_simple: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut di_bound_type_refs: BTreeSet<String> = BTreeSet::new();
    for (ai, si, source_text) in source_cache {
        let asm = &graph.assemblies[ai];
        let src = &asm.sources[si];
        let stem = src.file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let (namespace, class_name) = source_text
            .as_deref()
            .and_then(|text| unbound_project::script_class::script_class(text, stem))
            .unwrap_or_else(|| {
                let ns = source_text
                    .as_deref()
                    .and_then(extract_first_namespace)
                    .unwrap_or_default();
                (ns, stem.to_string())
            });
        if !class_name.is_empty() {
            let full_name = if namespace.is_empty() {
                class_name.clone()
            } else {
                format!("{namespace}.{class_name}")
            };
            if !is_excluded_asm(&asm.name) {
                all_player_types_by_simple
                    .entry(class_name.clone())
                    .or_default()
                    .push((asm.name.clone(), full_name.clone()));
                if let Some(text) = source_text.as_deref() {
                    for (decl_simple, decl_full) in
                        extract_declared_concrete_types(text, &namespace)
                    {
                        let entry = all_player_types_by_simple
                            .entry(decl_simple.clone())
                            .or_default();
                        let pair = (asm.name.clone(), decl_full);
                        if !entry.contains(&pair) {
                            entry.push(pair);
                        }
                        // Also register as a nested type inside the primary file class so nested
                        // DTOs (e.g. `Outer/InnerConfig`) are preserved when referenced by simple name.
                        if decl_simple != class_name {
                            let nested = (asm.name.clone(), format!("{full_name}/{decl_simple}"));
                            if !entry.contains(&nested) {
                                entry.push(nested);
                            }
                        }
                    }
                    if text.contains("RuntimeInitializeOnLoadMethod") {
                        initializer_types
                            .entry(asm.name.clone())
                            .or_default()
                            .insert(full_name.clone());
                    }
                    if source_uses_preserve_attribute(text, &preserve_attr_names) {
                        preserved_types
                            .entry(asm.name.clone())
                            .or_default()
                            .insert(full_name.clone());
                    }
                    classify_source_serialization_trim_roots(
                        &asm.name,
                        &full_name,
                        &namespace,
                        text,
                        &mut preserved_types,
                        &mut serializable_types,
                    );
                    for di_ref in extract_di_bound_type_names(text) {
                        di_bound_type_refs.insert(di_ref);
                    }
                    for (decl_full, decl_simple, instantiable, bases) in
                        extract_all_class_bases(text, &namespace)
                    {
                        player_class_bases.push((
                            asm.name.clone(),
                            decl_full,
                            decl_simple,
                            instantiable,
                            bases,
                        ));
                    }
                }
            }
            let meta_path = PathBuf::from(format!("{}.meta", src.file.display()));
            if let Ok(meta_text) = fs::read_to_string(&meta_path)
                && let Ok(meta_val) = unbound_yaml::parse_meta_value(&meta_text)
                && let Some(guid) = meta_val
                    .get("guid")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let execution_order = meta_val
                    .get("MonoImporter")
                    .and_then(|m| m.get("executionOrder"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0) as i32;
                let entry = IosScriptEntry {
                    assembly: asm.name.clone(),
                    namespace,
                    class_name,
                    execution_order,
                };
                if let Some(aliases) = file_aliases
                    .get(&src.file)
                    .or_else(|| file_aliases.get(&unbound_project::landing(&src.file)))
                {
                    for alias in aliases {
                        result
                            .script_map
                            .entry(alias.to_ascii_lowercase())
                            .or_insert_with(|| entry.clone());
                    }
                }
                result.script_map.insert(guid.to_ascii_lowercase(), entry);
            }
        }
    }

    resolve_di_bound_trim_roots(
        &di_bound_type_refs,
        &all_player_types_by_simple,
        &mut preserved_types,
    );

    // Preserve compiled player `MonoBehaviour` / `ScriptableObject` / `UIBehaviour` subclasses
    // (including transitive hierarchies like `DerivedKernel : BaseKernel : MonoBehaviour`) so
    // runtime `AddComponent<T>()` and `ScriptableObject.CreateInstance<T>()` work under NativeAOT.
    let mut unity_object_bases: BTreeSet<String> = [
        "MonoBehaviour",
        "ScriptableObject",
        "StateMachineBehaviour",
        "UIBehaviour",
        "Graphic",
        "MaskableGraphic",
        "Selectable",
        "TMP_Text",
        "Component",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    loop {
        let mut changed = false;
        for (asm_name, full_name, simple_name, instantiable, bases) in &player_class_bases {
            if bases.iter().any(|b| {
                unity_object_bases.contains(b)
                    || b.ends_with("MonoBehaviour")
                    || b.ends_with("ScriptableObject")
            }) {
                if *instantiable {
                    preserved_types
                        .entry(asm_name.clone())
                        .or_default()
                        .insert(full_name.clone());
                }
                if unity_object_bases.insert(simple_name.clone()) {
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    // Stage freshly compiled + Cecil-rewritten DLLs into a private temporary cache directory,
    // then atomically publish the cache entry and surgically sync only changed DLLs into `out_dir`
    // so unchanged assemblies preserve their mtimes even on single-script edits.
    static MANAGED_STAGE_COUNTER: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let stage_seq = MANAGED_STAGE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let staging_root =
        managed_cache_root.join(format!(".staging-{}-{stage_seq}", std::process::id()));
    let _ = fs::remove_dir_all(&staging_root);
    let staging_dlls_dir = staging_root.join("dlls");
    fs::create_dir_all(&staging_dlls_dir)?;

    let compile_res: Result<IosCompiledManaged> = (|| {
        let mut compiled_assemblies: Vec<String> = Vec::new();
        if !request.assemblies.is_empty() {
            println!(
                "Compiling {} managed script assemblies for iOS...",
                request.assemblies.len()
            );
            let runtime = runtime_slot.get_or_init()?;
            let facade_dir = unbound_project::cache_root()
                .join("facades")
                .join(project.version.to_string());
            let facades: serde_json::Value = runtime.call(
                "facades",
                &json!({
                    "unityManagedEngineDir": project.install.managed_engine_dir(),
                    "platformModules": project.install.platform_modules(),
                    "outputDir": facade_dir,
                }),
            )?;
            if let Some(dir_str) = facades["outputDir"].as_str() {
                result.facade_dir = Some(PathBuf::from(dir_str));
            }

            let response: unbound_project::compile::CompileResponse =
                runtime.call("compile", &request)?;
            if response.failed > 0 {
                for asm in &response.assemblies {
                    if asm.status == "failed" {
                        for err in &asm.errors {
                            eprintln!("  [{}] {err}", asm.name);
                        }
                    }
                }
                bail!(
                    "{} iOS script assembly(s) failed to compile",
                    response.failed
                );
            }

            for asm in &response.assemblies {
                if let Some(dll) = &asm.dll
                    && dll.is_file()
                {
                    let asm_simple = asm.name.strip_suffix(".dll").unwrap_or(&asm.name);
                    if is_excluded_asm(asm_simple) {
                        continue;
                    }
                    let file_name = format!("{asm_simple}.dll");
                    let dest = staging_dlls_dir.join(&file_name);
                    fs::copy(dll, &dest)?;
                    result.packed_paths.push(format!("managed/{file_name}"));
                    result.dll_paths.push(dest);
                    if !compiled_assemblies.iter().any(|n| n == asm_simple) {
                        compiled_assemblies.push(asm_simple.to_string());
                    }
                }
            }
        }

        // Copy runtime-compatible managed plugin DLLs as NativeAOT `<Reference>`s.
        let mut plugin_dll_paths: Vec<PathBuf> = Vec::new();
        for plugin in selected_plugins {
            let file_name = plugin.file_name();
            let simple = file_name.strip_suffix(".dll").unwrap_or(file_name);
            let dest = staging_dlls_dir.join(file_name);
            if !dest.exists() {
                fs::copy(&plugin.file, &dest)?;
                result.packed_paths.push(format!("managed/{file_name}"));
                result.dll_paths.push(dest.clone());
            }
            plugin_dll_paths.push(dest);
            let meta_path = PathBuf::from(format!("{}.meta", plugin.file.display()));
            if let Ok(meta_text) = fs::read_to_string(&meta_path)
                && let Ok(meta_val) = unbound_yaml::parse_meta_value(&meta_text)
                && let Some(guid) = meta_val
                    .get("guid")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| s.len() == 32)
            {
                result
                    .plugin_dll_guids
                    .insert(guid.to_ascii_lowercase(), simple.to_string());
            }
        }

        // Apply all 11 mobile Cecil IL compatibility passes to staged iOS game and precompiled
        // plugin assemblies before NativeAOT compilation (and emit `Unbound.EngineMath.dll`).
        if !result.dll_paths.is_empty() {
            let runtime = runtime_slot.get_or_init()?;
            if result.facade_dir.is_none()
                && let Ok(facades) = unbound_runtime::config::ensure_facades(project, runtime)
            {
                result.facade_dir = Some(facades.output_dir);
            }
            let mut search_dirs: Vec<PathBuf> = Vec::new();
            if let Some(ref fdir) = result.facade_dir {
                search_dirs.push(fdir.clone());
            }
            search_dirs.push(project.install.managed_engine_dir().to_path_buf());
            let plugin_dll_names: Vec<String> = plugin_dll_paths
                .iter()
                .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(String::from))
                .collect();
            let report = crate::il_passes::rewrite_mobile_assemblies(
                runtime,
                "iOS",
                &staging_dlls_dir,
                result.facade_dir.as_deref(),
                &project.version.to_string(),
                &search_dirs,
                &plugin_dll_names,
            )?;
            if let Some(engine_math_file) = report.engine_math_dll {
                let em_path = staging_dlls_dir.join(&engine_math_file);
                if em_path.is_file() {
                    result
                        .packed_paths
                        .push(format!("managed/{engine_math_file}"));
                    result.dll_paths.push(em_path);
                }
            }
        }

        // Scan precompiled managed plugin DLLs for concrete MonoBehaviour / ScriptableObject /
        // Component subclasses and scan all staged player DLLs for Unity linker preservation
        // attributes (`[Preserve]`, `[RuntimeInitializeOnLoadMethod]`, `[assembly: AlwaysLinkAssembly]`,
        // `[assembly: Preserve]`) so NativeAOT preserves them for runtime reflection & initialization.
        let mut plugin_root_assemblies: BTreeSet<String> = BTreeSet::new();
        let mut plugin_initializer_assemblies: BTreeSet<String> = BTreeSet::new();
        if (!plugin_dll_paths.is_empty() || !result.dll_paths.is_empty())
            && let Ok(runtime) = runtime_slot.get_or_init()
        {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct ScannedPluginType {
                assembly: String,
                full_name: String,
            }
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct ScanPluginTypesResponse {
                #[serde(default)]
                types: Vec<ScannedPluginType>,
                #[serde(default)]
                serializable_types: Vec<ScannedPluginType>,
                #[serde(default)]
                binary_formatter_rd_types: Vec<String>,
                #[serde(default)]
                odin_serializer_rd_types: Vec<String>,
                #[serde(default)]
                dynamic_dependency_types: Vec<ScannedPluginType>,
                #[serde(default)]
                root_assemblies: Vec<String>,
                #[serde(default)]
                initializer_assemblies: Vec<String>,
                #[serde(default)]
                assembly_references: BTreeMap<String, Vec<String>>,
                #[serde(default)]
                expanded_link_xml_types: BTreeMap<String, BTreeMap<String, Vec<String>>>,
            }
            let mut link_xml_wildcards: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (lower_asm, rule) in &result.link_rules.assemblies {
                if rule.preserve_all {
                    continue;
                }
                let pats: Vec<String> = rule
                    .types
                    .keys()
                    .filter(|pat| is_expandable_link_xml_wildcard(pat))
                    .cloned()
                    .collect();
                if !pats.is_empty() {
                    link_xml_wildcards.insert(lower_asm.clone(), pats);
                }
            }
            let req = json!({
                "dllPaths": plugin_dll_paths.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>(),
                "preserveScanDllPaths": result.dll_paths.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>(),
                "linkXmlWildcards": link_xml_wildcards,
            });
            if let Ok(resp) = runtime.call::<_, ScanPluginTypesResponse>("scan-plugin-types", &req)
            {
                for (asm_key, pat_map) in resp.expanded_link_xml_types {
                    if let Some(rule) = result
                        .link_rules
                        .assemblies
                        .get_mut(&asm_key.to_ascii_lowercase())
                    {
                        for (pat, matched_types) in pat_map {
                            if let Some(mode) = rule.types.remove(&pat) {
                                for exact_ty in matched_types {
                                    let merged = merge_preserve_mode(
                                        rule.types.get(&exact_ty).map(String::as_str),
                                        &mode,
                                    );
                                    rule.types.insert(exact_ty, merged);
                                }
                            }
                        }
                    }
                }
                for ty in resp.types {
                    if !ty.assembly.is_empty() && !ty.full_name.is_empty() {
                        result
                            .root_types
                            .entry(ty.assembly)
                            .or_default()
                            .insert(ty.full_name);
                    }
                }
                for ty in resp.serializable_types {
                    if !ty.assembly.is_empty() && !ty.full_name.is_empty() {
                        result
                            .serializable_types
                            .entry(ty.assembly)
                            .or_default()
                            .insert(ty.full_name);
                    }
                }
                for rd_ty in resp.binary_formatter_rd_types {
                    if !rd_ty.is_empty() {
                        result.binary_formatter_rd_types.insert(rd_ty);
                    }
                }
                for rd_ty in resp.odin_serializer_rd_types {
                    if !rd_ty.is_empty() {
                        result.odin_serializer_rd_types.insert(rd_ty);
                    }
                }
                for dep in resp.dynamic_dependency_types {
                    if !dep.assembly.is_empty() && !dep.full_name.is_empty() {
                        result
                            .dynamic_dependency_types
                            .insert((dep.assembly, dep.full_name));
                    }
                }
                for asm in resp.root_assemblies {
                    if !asm.is_empty() {
                        plugin_root_assemblies.insert(asm);
                    }
                }
                for asm in resp.initializer_assemblies {
                    if !asm.is_empty() {
                        plugin_initializer_assemblies.insert(asm);
                    }
                }
                for (asm, refs) in resp.assembly_references {
                    if !asm.is_empty() {
                        result.assembly_references.insert(asm, refs);
                    }
                }
            }
        }

        // Choose NativeAOT trim roots:
        if compiled_assemblies.len() <= 8 {
            result.root_assembly_names = compiled_assemblies.clone();
            result.initializer_assemblies = compiled_assemblies;
        } else {
            let compiled_set: BTreeSet<&str> =
                compiled_assemblies.iter().map(String::as_str).collect();
            let mut init_asms: BTreeSet<String> = BTreeSet::new();
            let assets_root = project.root.join("Assets");
            let mut primary_game_asms: BTreeSet<String> = BTreeSet::new();
            for asm in &graph.assemblies {
                if !compiled_set.contains(asm.name.as_str()) {
                    continue;
                }
                let is_predefined =
                    asm.name == "Assembly-CSharp" || asm.name == "Assembly-CSharp-firstpass";
                let is_primary_assets_asmdef = asm
                    .asmdef
                    .as_ref()
                    .is_some_and(|p| is_primary_assets_asmdef_path(&assets_root, p));
                if is_predefined || is_primary_assets_asmdef {
                    primary_game_asms.insert(asm.name.clone());
                }
            }
            for asm_name in &compiled_assemblies {
                if primary_game_asms.contains(asm_name) {
                    result.root_assembly_names.push(asm_name.clone());
                    init_asms.insert(asm_name.clone());
                }
            }
            let mut referenced_guids = referenced_script_guids;
            referenced_guids.extend(extra_reachable_guids.iter().cloned());
            for guid in &referenced_guids {
                if let Some(entry) = result.script_map.get(guid)
                    && compiled_set.contains(entry.assembly.as_str())
                    && !result.root_assembly_names.contains(&entry.assembly)
                {
                    let full_name = if entry.namespace.is_empty() {
                        entry.class_name.clone()
                    } else {
                        format!("{}.{}", entry.namespace, entry.class_name)
                    };
                    result
                        .root_types
                        .entry(entry.assembly.clone())
                        .or_default()
                        .insert(full_name);
                    init_asms.insert(entry.assembly.clone());
                }
            }
            for ui_asm in ["UnityEngine.UI", "Unity.TextMeshPro"] {
                if compiled_set.contains(ui_asm) {
                    init_asms.insert(ui_asm.to_string());
                }
            }
            let staged_plugin_names: BTreeSet<String> = plugin_dll_paths
                .iter()
                .filter_map(|p| p.file_stem().and_then(|s| s.to_str()).map(String::from))
                .collect();
            for dynamic_runtime_asm in [
                "Unity.Addressables",
                "Unity.ResourceManager",
                "Unity.Localization",
                "Unity.InputSystem",
                "Zenject",
                "Extenject",
                "VContainer",
            ] {
                if compiled_set.contains(dynamic_runtime_asm)
                    || staged_plugin_names.contains(dynamic_runtime_asm)
                {
                    let asm = dynamic_runtime_asm.to_string();
                    if !result.root_assembly_names.contains(&asm) {
                        result.root_assembly_names.push(asm.clone());
                    }
                    init_asms.insert(asm);
                }
            }
            for (sr_asm, sr_full) in serialize_reference_types {
                if compiled_set.contains(sr_asm.as_str())
                    || staged_plugin_names.contains(sr_asm.as_str())
                {
                    if !result.root_assembly_names.contains(sr_asm) {
                        result
                            .root_types
                            .entry(sr_asm.clone())
                            .or_default()
                            .insert(sr_full.clone());
                    }
                    init_asms.insert(sr_asm.clone());
                }
            }
            for (asm_name, types) in initializer_types {
                if compiled_set.contains(asm_name.as_str()) {
                    init_asms.insert(asm_name.clone());
                    if !result.root_assembly_names.contains(&asm_name) {
                        result.root_types.entry(asm_name).or_default().extend(types);
                    }
                }
            }
            for (asm_name, types) in preserved_types {
                if compiled_set.contains(asm_name.as_str())
                    && !result.root_assembly_names.contains(&asm_name)
                {
                    result.root_types.entry(asm_name).or_default().extend(types);
                }
            }
            for (asm_name, types) in serializable_types {
                if compiled_set.contains(asm_name.as_str())
                    && !result.root_assembly_names.contains(&asm_name)
                {
                    result
                        .serializable_types
                        .entry(asm_name)
                        .or_default()
                        .extend(types);
                }
            }
            let mut active_simple_names: BTreeSet<String> = BTreeSet::new();
            for (asm_name, full_name, simple_name, _, _) in &player_class_bases {
                let is_active = primary_game_asms.contains(asm_name)
                    || result
                        .root_types
                        .get(asm_name)
                        .is_some_and(|s| s.contains(full_name))
                    || result
                        .serializable_types
                        .get(asm_name)
                        .is_some_and(|s| s.contains(full_name));
                if is_active {
                    active_simple_names.insert(simple_name.clone());
                }
            }
            loop {
                let mut changed = false;
                for (_, _, simple_name, _, bases) in &player_class_bases {
                    if !active_simple_names.contains(simple_name) {
                        continue;
                    }
                    for base in bases {
                        if let Some(candidates) = all_player_types_by_simple.get(base) {
                            for (base_asm, base_full) in candidates {
                                if compiled_set.contains(base_asm.as_str())
                                    && !result.root_assembly_names.contains(base_asm)
                                    && !result
                                        .root_types
                                        .get(base_asm)
                                        .is_some_and(|s| s.contains(base_full))
                                {
                                    result
                                        .serializable_types
                                        .entry(base_asm.clone())
                                        .or_default()
                                        .insert(base_full.clone());
                                }
                            }
                            if active_simple_names.insert(base.clone()) {
                                changed = true;
                            }
                        }
                    }
                }
                if !changed {
                    break;
                }
            }
            if result.root_assembly_names.is_empty() && result.root_types.is_empty() {
                result.root_assembly_names = compiled_assemblies.clone();
                result.initializer_assemblies = compiled_assemblies;
            } else {
                result.initializer_assemblies = init_asms.into_iter().collect();
            }
        }
        for asm in plugin_root_assemblies {
            if !result.root_assembly_names.contains(&asm) {
                result.root_assembly_names.push(asm);
            }
        }
        for asm in plugin_initializer_assemblies {
            if !result.initializer_assemblies.contains(&asm) {
                result.initializer_assemblies.push(asm);
            }
        }

        // Compute blake3 hashes of every staged DLL, persist cache entry, and surgically sync
        // into `out_dir` (preserving mtimes of unchanged DLLs).
        let mut dll_hashes: BTreeMap<String, String> = BTreeMap::new();
        let mut ordered_fnames: Vec<String> = Vec::with_capacity(result.dll_paths.len());
        for staged_dll in &result.dll_paths {
            let Some(fname) = staged_dll.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            dll_hashes.insert(fname.to_string(), blake3_file_hex(staged_dll)?);
            ordered_fnames.push(fname.to_string());
        }

        let mut cached_compiled = result.clone();
        cached_compiled.dll_paths.clear();
        let cached_meta = CachedIosManagedMeta {
            format_version: IOS_MANAGED_CACHE_VERSION,
            dll_hashes: dll_hashes.clone(),
            compiled: cached_compiled,
        };
        write_str_if_changed(
            &staging_root.join("meta.json"),
            &serde_json::to_string_pretty(&cached_meta)?,
        )?;

        // Sync directly from staging_dlls_dir into out_dir first so out_dir is always populated
        // even if cache publication races or fails on rename.
        fs::create_dir_all(out_dir)?;
        let mut expected_out: BTreeSet<PathBuf> = BTreeSet::new();
        let mut final_dll_paths: Vec<PathBuf> = Vec::with_capacity(ordered_fnames.len());
        for fname in &ordered_fnames {
            let src = staging_dlls_dir.join(fname);
            let dest = out_dir.join(fname);
            if let Some(h) = dll_hashes.get(fname) {
                sync_file_from_cache_if_changed(&src, &dest, h)?;
            } else {
                copy_file_if_changed(&src, &dest)?;
            }
            expected_out.insert(PathBuf::from(fname));
            final_dll_paths.push(dest);
        }
        prune_directory_to_expected(out_dir, &expected_out, false)?;
        result.dll_paths = final_dll_paths;

        // Atomically publish the staged cache entry without clobbering an already-valid
        // concurrent entry for the same content-addressed key.
        if managed_cache_dir.join("meta.json").is_file() {
            let _ = fs::remove_dir_all(&staging_root);
        } else {
            if managed_cache_dir.exists() {
                let _ = fs::remove_dir_all(&managed_cache_dir);
            }
            if fs::rename(&staging_root, &managed_cache_dir).is_err() {
                let _ = fs::remove_dir_all(&staging_root);
            }
        }
        Ok(result)
    })();

    if compile_res.is_err() {
        let _ = fs::remove_dir_all(&staging_root);
    }
    compile_res
}
