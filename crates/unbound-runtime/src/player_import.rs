//! Isolated import phase for `unbound run --player`: runs Editor `ScriptedImporter`s in a
//! short-lived child process (`unbound __import-player-scripted-assets`) so raw `.shadergraph`,
//! `.psb`, `.aseprite`, `.svg`, `.inputactions`, and custom `ScriptedImporter` assets populate
//! `ScriptedImporterCache` and `GeneratedShaders` while the Player runtime process stays 100% free
//! of `UNITY_EDITOR` and Editor assemblies.
use crate::{config::GameOptions, graphics_device, native_api, state};
use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque},
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};
use unbound_compat::{CompileMode, GraphicsDevice};
use unbound_host::ManagedRuntime;
use unbound_project::{
    AssetDb, CodeOptimization, Project, assemblies::ScannedScript, plugins::Plugin,
};
use unbound_yaml::Guid;

/// Content-addressed manifest format version. Bump whenever the manifest schema or key changes.
pub const MANIFEST_FORMAT_VERSION: u32 = 1;

/// SICO binary cache header magic and versions (must match
/// `ScriptedImporterArtifactCache.FileMagic`, `ScriptedImporterArtifactCache.FormatVersion`, and
/// `ScriptedArtifactReader.PayloadVersion`).
pub const EXPECTED_SICO_MAGIC: u32 = 0x4341_4953; // "SIAC"
pub const EXPECTED_SICO_FORMAT_VERSION: i32 = 4;
pub const EXPECTED_SICO_PAYLOAD_VERSION: i32 = 5;

const BUILTIN_SCRIPT_GUID: &str = "0000000000000000e000000000000000";

static MANIFEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static PLAYER_IMPORT_NATIVE_API: OnceLock<native_api::NativeApi> = OnceLock::new();
static TMP_MANIFEST_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Process-wide lock serializing isolated `--player` manifest reads/writes (especially concurrent
/// on-demand imports).
pub fn manifest_lock() -> &'static Mutex<()> {
    MANIFEST_LOCK.get_or_init(|| Mutex::new(()))
}

/// Known Unity / UPM extensions handled by Editor `ScriptedImporter`s even when `.meta` is legacy
/// `DefaultImporter` or missing.
const KNOWN_SCRIPTED_EXTENSIONS: &[&str] = &[
    "shadergraph",
    "shadersubgraph",
    "psb",
    "psd",
    "aseprite",
    "ase",
    "svg",
    "inputactions",
    "vfx",
];

/// Standard Unity native extensions that do not trigger the heuristic Editor-script scan when
/// checking whether a project might contain custom `ScriptedImporter` assets with missing metas.
const STANDARD_NATIVE_EXTENSIONS: &[&str] = &[
    "cs",
    "meta",
    "unity",
    "prefab",
    "mat",
    "asset",
    "controller",
    "overridecontroller",
    "anim",
    "playable",
    "signal",
    "mask",
    "mixer",
    "lighting",
    "terrainlayer",
    "physicmaterial",
    "physicsmaterial",
    "physicsmaterial2d",
    "guiskin",
    "fontsettings",
    "rendertexture",
    "cubemap",
    "flare",
    "spriteatlas",
    "spriteatlasv2",
    "shader",
    "compute",
    "cginc",
    "hlsl",
    "glslinc",
    "raytrace",
    "png",
    "jpg",
    "jpeg",
    "tga",
    "bmp",
    "gif",
    "tif",
    "tiff",
    "exr",
    "hdr",
    "dds",
    "ktx",
    "webp",
    "fbx",
    "obj",
    "dae",
    "3ds",
    "dxf",
    "blend",
    "glb",
    "gltf",
    "wav",
    "ogg",
    "mp3",
    "aif",
    "aiff",
    "flac",
    "mp4",
    "mov",
    "webm",
    "avi",
    "ttf",
    "otf",
    "txt",
    "json",
    "xml",
    "yaml",
    "yml",
    "csv",
    "md",
    "bytes",
    "html",
    "htm",
    "js",
    "css",
    "asmdef",
    "asmref",
    "rsp",
    "dll",
    "so",
    "dylib",
    "a",
    "lib",
    "bundle",
    "framework",
    "xcframework",
    "jar",
    "aar",
    "uxml",
    "uss",
    "tss",
    "st",
    "spm",
];

/// Text/YAML/JSON extensions scanned for 32-hex GUID references during reachability traversal.
const GUID_SCAN_EXTENSIONS: &[&str] = &[
    "unity",
    "prefab",
    "mat",
    "asset",
    "controller",
    "overridecontroller",
    "anim",
    "playable",
    "signal",
    "mixer",
    "lighting",
    "terrainlayer",
    "guiskin",
    "fontsettings",
    "rendertexture",
    "spriteatlas",
    "spriteatlasv2",
    "shadergraph",
    "shadersubgraph",
    "vfx",
    "inputactions",
    "uxml",
    "uss",
    "tss",
    "json",
    "yaml",
    "yml",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFileDep {
    pub path: String,
    pub exists: bool,
    pub include_meta: bool,
    #[serde(default)]
    pub file_hash: String,
    #[serde(default)]
    pub meta_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedFileStamp {
    pub path: String,
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreimportedAssetEntry {
    pub guid: String,
    pub path: String,
    pub file: String,
    #[serde(default)]
    pub cache_path: String,
    #[serde(default)]
    pub fallback_yaml_path: String,
    #[serde(default)]
    pub main_file_id: i64,
    #[serde(default)]
    pub artifact_hash: String,
    #[serde(default)]
    pub source_hash: String,
    #[serde(default)]
    pub meta_hash: String,
    #[serde(default)]
    pub has_custom_deps: bool,
    /// True when the asset's dependencies cannot be strictly validated on disk (e.g. custom deps,
    /// YAML fallback without recorded deps, unresolved/missing GUID deps, or a dependency that
    /// vanished before stamping), forcing a re-import instead of reusing a warm manifest.
    #[serde(default)]
    pub uncacheable: bool,
    #[serde(default)]
    pub deps: Vec<ManifestFileDep>,
    /// Asset GUIDs recorded as non-existent during import; if any of these GUIDs subsequently
    /// appears in `AssetDb`, the manifest invalidates immediately.
    #[serde(default)]
    pub missing_guids: Vec<String>,
    #[serde(default)]
    pub generated_files: Vec<GeneratedFileStamp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerImportManifest {
    pub format_version: u32,
    /// True only for full startup import passes; partial on-demand manifests set this to `false`
    /// so they can never satisfy startup `validate_manifest` checks.
    #[serde(default)]
    pub is_complete: bool,
    #[serde(default)]
    pub sico_format_version: i32,
    #[serde(default)]
    pub sico_payload_version: i32,
    pub env_key: String,
    pub reachable_hash: String,
    #[serde(default)]
    pub scripted_extensions_payload: String,
    #[serde(default)]
    pub assets: BTreeMap<String, PreimportedAssetEntry>,
}

/// Runtime context stored on `RuntimeState` during `unbound run --player` so any scripted asset
/// discovered dynamically at runtime can invoke the isolated import helper on demand.
#[derive(Debug, Clone)]
pub struct OnDemandImportContext {
    pub project_root: PathBuf,
    pub unbound_dir: PathBuf,
    pub unity_data: PathBuf,
    pub target: String,
    pub graphics_device: GraphicsDevice,
    pub code_optimization: CodeOptimization,
    pub manifest_path: PathBuf,
}

pub fn manifest_dir(project: &Project) -> PathBuf {
    project
        .unbound_dir()
        .join("PlayerScriptedImports")
        .join(format!("v{MANIFEST_FORMAT_VERSION}"))
}

pub fn manifest_path(project: &Project, target: &str) -> PathBuf {
    let clean: String = target
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    manifest_dir(project).join(format!("manifest_{clean}.json"))
}

pub fn yaml_fallback_dir(project: &Project) -> PathBuf {
    manifest_dir(project).join("yaml")
}

fn is_non_runtime_folder(unity_path: &str) -> bool {
    unity_path.split('/').any(|seg| {
        seg.eq_ignore_ascii_case("Editor")
            || seg.eq_ignore_ascii_case("Tests")
            || seg.eq_ignore_ascii_case("Samples~")
    })
}

fn is_resources_asset(unity_path: &str) -> bool {
    !is_non_runtime_folder(unity_path)
        && unity_path
            .split('/')
            .any(|seg| seg.eq_ignore_ascii_case("Resources"))
}

fn is_known_scripted_extension(ext: &str) -> bool {
    KNOWN_SCRIPTED_EXTENSIONS
        .iter()
        .any(|k| k.eq_ignore_ascii_case(ext))
}

fn is_standard_native_extension(ext: &str) -> bool {
    STANDARD_NATIVE_EXTENSIONS
        .iter()
        .any(|k| k.eq_ignore_ascii_case(ext))
}

/// Fast check: returns `true` when the project may contain assets imported by project/package
/// Editor `ScriptedImporter`s, or `false` when no import phase is needed (0 overhead).
pub fn needs_import_phase(
    project: &Project,
    target: &str,
    db: &AssetDb,
    plugins: &[Plugin],
    scanned_scripts: &[ScannedScript],
) -> bool {
    let mut has_unknown_custom_ext = false;
    for asset in db.iter() {
        if asset.is_folder || is_non_runtime_folder(&asset.path) {
            continue;
        }
        if let Some((ref guid, _)) = asset.info.scripted_importer
            && !guid.eq_ignore_ascii_case(BUILTIN_SCRIPT_GUID)
        {
            return true;
        }
        if let Some(ext) = asset.file.extension().and_then(|e| e.to_str()) {
            if is_known_scripted_extension(ext) {
                return true;
            }
            if !has_unknown_custom_ext
                && matches!(asset.importer.as_deref(), None | Some("DefaultImporter"))
                && !is_standard_native_extension(ext)
            {
                has_unknown_custom_ext = true;
            }
        }
    }
    if !has_unknown_custom_ext {
        return false;
    }
    // Precompiled Editor plugin DLLs may declare custom `[ScriptedImporter]` attributes.
    if plugins
        .iter()
        .any(|p| !p.analyzer && p.compatible_with("Editor"))
    {
        return true;
    }
    // Scan all Editor-play-mode assemblies (including runtime assemblies that may contain
    // `#if UNITY_EDITOR` `[ScriptedImporter]` classes) when an unrecognized extension exists.
    let editor_graph = match project.script_graph_with_plugins_and_scan(
        CompileMode::EditorPlayMode,
        target,
        plugins,
        Some(db),
        Some(scanned_scripts),
    ) {
        Ok(g) => g,
        Err(_) => return true,
    };
    editor_graph.assemblies.iter().any(|a| {
        a.sources.par_iter().any(|src| {
            fs::read_to_string(&src.file)
                .map(|text| text.contains("ScriptedImporter"))
                .unwrap_or(false)
        })
    })
}

/// Collects asset GUIDs reachable from startup/build scenes, `Resources/` folders, and
/// `ProjectSettings` assets (plus `.shadersubgraph` files), scanning YAML/JSON/meta references.
pub fn collect_reachable_guids(
    project: &Project,
    db: &AssetDb,
    startup_scene: Option<&str>,
) -> BTreeSet<String> {
    let mut visited_guids: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<PathBuf> = VecDeque::new();
    let mut queued_files: HashSet<PathBuf> = HashSet::new();

    let enqueue_file = |file: PathBuf, q: &mut VecDeque<PathBuf>, seen: &mut HashSet<PathBuf>| {
        if file.is_file() && seen.insert(file.clone()) {
            q.push_back(file);
        }
    };

    if let Some(scene) = startup_scene
        && !scene.is_empty()
    {
        if let Some(asset) = db.by_path(scene) {
            visited_guids.insert(asset.guid.to_string().to_ascii_lowercase());
            enqueue_file(asset.file.clone(), &mut queue, &mut queued_files);
        } else {
            enqueue_file(project.root.join(scene), &mut queue, &mut queued_files);
        }
    }

    for scene in &project.settings.build_scenes {
        if !scene.enabled {
            continue;
        }
        if let Some(asset) = db.by_guid(scene.guid).or_else(|| db.by_path(&scene.path)) {
            visited_guids.insert(asset.guid.to_string().to_ascii_lowercase());
            enqueue_file(asset.file.clone(), &mut queue, &mut queued_files);
        }
    }

    for (guid, _) in &project.settings.preloaded_assets {
        if let Some(asset) = db.by_guid(*guid) {
            visited_guids.insert(asset.guid.to_string().to_ascii_lowercase());
            enqueue_file(asset.file.clone(), &mut queue, &mut queued_files);
        }
    }

    for ps in [
        "ProjectSettings/GraphicsSettings.asset",
        "ProjectSettings/QualitySettings.asset",
        "ProjectSettings/ProjectSettings.asset",
        "ProjectSettings/TagManager.asset",
        "ProjectSettings/DynamicsManager.asset",
        "ProjectSettings/AudioManager.asset",
    ] {
        enqueue_file(project.root.join(ps), &mut queue, &mut queued_files);
    }

    for asset in db.iter() {
        if asset.is_folder {
            continue;
        }
        if is_resources_asset(&asset.path) {
            visited_guids.insert(asset.guid.to_string().to_ascii_lowercase());
            enqueue_file(asset.file.clone(), &mut queue, &mut queued_files);
        } else if !is_non_runtime_folder(&asset.path)
            && asset
                .file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("shadersubgraph"))
        {
            visited_guids.insert(asset.guid.to_string().to_ascii_lowercase());
            enqueue_file(asset.file.clone(), &mut queue, &mut queued_files);
        }
    }

    let mut found_refs = Vec::new();
    while let Some(file) = queue.pop_front() {
        found_refs.clear();
        let should_scan_body = file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| {
                GUID_SCAN_EXTENSIONS
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(ext))
            });
        if should_scan_body && let Ok(bytes) = fs::read(&file) {
            extract_hex_guids(&bytes, &mut found_refs);
        }
        let mut meta_os = file.as_os_str().to_os_string();
        meta_os.push(".meta");
        let meta_path = PathBuf::from(meta_os);
        if let Ok(meta_bytes) = fs::read(&meta_path) {
            extract_hex_guids(&meta_bytes, &mut found_refs);
        }

        for hex in &found_refs {
            if let Some(guid) = Guid::parse(hex)
                && let Some(asset) = db.by_guid(guid)
            {
                if asset.is_folder {
                    continue;
                }
                let lower = asset.guid.to_string().to_ascii_lowercase();
                if visited_guids.insert(lower) {
                    enqueue_file(asset.file.clone(), &mut queue, &mut queued_files);
                }
            }
        }
    }

    visited_guids
}

/// Fast scanner for 32-hex GUID literals appearing after `guid` / `Guid` keys in Unity YAML,
/// `.meta`, and `.shadergraph` JSON files (including escaped JSON `\"guid\":\"...\"`).
fn extract_hex_guids(bytes: &[u8], out: &mut Vec<String>) {
    let n = bytes.len();
    let mut i = 0;
    while i + 36 <= n {
        // Match ASCII "guid" case-insensitively.
        if (bytes[i] == b'g' || bytes[i] == b'G')
            && (bytes[i + 1] == b'u' || bytes[i + 1] == b'U')
            && (bytes[i + 2] == b'i' || bytes[i + 2] == b'I')
            && (bytes[i + 3] == b'd' || bytes[i + 3] == b'D')
        {
            let mut j = i + 4;
            // Skip optional suffix like "Serialized", quotes, backslashes, colon, whitespace.
            let limit = (j + 24).min(n);
            while j < limit && !bytes[j].is_ascii_hexdigit() {
                j += 1;
            }
            // If we stopped on a suffix letter like 'e'/'d' inside "Serialized", advance past ':'.
            if j < limit && bytes[j..limit].contains(&b':') {
                while j < limit && bytes[j] != b':' {
                    j += 1;
                }
                if j < limit && bytes[j] == b':' {
                    j += 1;
                }
                while j < limit
                    && (bytes[j] == b' '
                        || bytes[j] == b'\t'
                        || bytes[j] == b'"'
                        || bytes[j] == b'\''
                        || bytes[j] == b'\\')
                {
                    j += 1;
                }
            }
            if j + 32 <= n
                && bytes[j..j + 32].iter().all(|b| b.is_ascii_hexdigit())
                && (j + 32 == n || !bytes[j + 32].is_ascii_hexdigit())
            {
                if let Ok(s) = std::str::from_utf8(&bytes[j..j + 32]) {
                    out.push(s.to_ascii_lowercase());
                }
                i = j + 32;
                continue;
            }
        }
        i += 1;
    }
}

fn hash_file_blake3(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(blake3::hash(&bytes).to_hex().to_string())
}

fn hash_reachable_guids(guids: &BTreeSet<String>) -> String {
    let mut hasher = blake3::Hasher::new();
    for g in guids {
        hasher.update(g.as_bytes());
        hasher.update(b"\n");
    }
    hasher.finalize().to_hex().to_string()
}

/// Computes a strict content-addressed BLAKE3 key covering format version, Unity version, target
/// group, graphics device, code optimization, color space, scripting defines, package policy and
/// resolved package roots, render pipeline settings, and every Editor script/plugin input.
pub fn compute_env_key(
    project: &Project,
    target: &str,
    device: GraphicsDevice,
    code_optimization: CodeOptimization,
    db: &AssetDb,
    plugins: &[Plugin],
    scanned_scripts: &[ScannedScript],
) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(format!("v={MANIFEST_FORMAT_VERSION}\n").as_bytes());
    hasher.update(
        format!(
            "sico_fmt={EXPECTED_SICO_FORMAT_VERSION}\nsico_payload={EXPECTED_SICO_PAYLOAD_VERSION}\n"
        )
        .as_bytes(),
    );
    hasher.update(format!("unity={}\n", project.version).as_bytes());
    hasher.update(format!("target={target}\n").as_bytes());
    hasher.update(format!("device={}\n", device.name()).as_bytes());
    hasher.update(format!("opt={}\n", code_optimization.name()).as_bytes());
    hasher.update(format!("provider={}\n", project.package_policy.provider.as_str()).as_bytes());

    let mut defines = project.settings.defines_for(target).to_vec();
    defines.sort();
    for d in &defines {
        hasher.update(b"def=");
        hasher.update(d.as_bytes());
        hasher.update(b"\n");
    }

    for ps in [
        "ProjectSettings/GraphicsSettings.asset",
        "ProjectSettings/QualitySettings.asset",
        "ProjectSettings/ProjectSettings.asset",
    ] {
        let p = project.root.join(ps);
        hasher.update(ps.as_bytes());
        hasher.update(b"=");
        if let Some(h) = hash_file_blake3(&p) {
            hasher.update(h.as_bytes());
        } else {
            hasher.update(b"<missing>");
        }
        hasher.update(b"\n");
    }

    // Hash active RenderPipeline asset files referenced by GraphicsSettings / QualitySettings.
    let mut rp_guids = BTreeSet::new();
    for ps in [
        "ProjectSettings/GraphicsSettings.asset",
        "ProjectSettings/QualitySettings.asset",
    ] {
        if let Ok(bytes) = fs::read(project.root.join(ps)) {
            let mut refs = Vec::new();
            extract_hex_guids(&bytes, &mut refs);
            for r in refs {
                rp_guids.insert(r);
            }
        }
    }
    for g in &rp_guids {
        if let Some(guid) = Guid::parse(g)
            && let Some(asset) = db.by_guid(guid)
        {
            hasher.update(b"rp=");
            hasher.update(g.as_bytes());
            hasher.update(b"|");
            if let Some(h) = hash_file_blake3(&asset.file) {
                hasher.update(h.as_bytes());
            }
            hasher.update(b"|");
            let mut meta_os = asset.file.as_os_str().to_os_string();
            meta_os.push(".meta");
            if let Some(h) = hash_file_blake3(Path::new(&meta_os)) {
                hasher.update(h.as_bytes());
            }
            hasher.update(b"\n");
        }
    }

    let mut packages: Vec<(&str, &str, String)> = project
        .packages
        .iter()
        .map(|p| {
            (
                p.name.as_str(),
                p.version.as_str(),
                p.root.to_string_lossy().into_owned(),
            )
        })
        .collect();
    packages.sort();
    for (name, ver, root) in &packages {
        hasher.update(format!("pkg={name}@{ver}|{root}\n").as_bytes());
    }

    // Hash all inputs to the Editor script graph (scripts, asmdefs, response files, plugins).
    let graph = project.script_graph_with_plugins_and_scan(
        CompileMode::EditorPlayMode,
        target,
        plugins,
        Some(db),
        Some(scanned_scripts),
    )?;
    let mut files_to_hash: BTreeSet<PathBuf> = BTreeSet::new();
    let mut asm_headers: Vec<String> = Vec::with_capacity(graph.assemblies.len());
    for asm in &graph.assemblies {
        let mut defs = asm.defines.clone();
        defs.sort();
        asm_headers.push(format!(
            "asm={}|ed={}|unsafe={}|defs={}|refs={}",
            asm.name,
            asm.editor_only,
            asm.allow_unsafe,
            defs.join(";"),
            asm.references.join(";")
        ));
        if let Some(ref asmdef) = asm.asmdef {
            files_to_hash.insert(asmdef.clone());
        }
        if let Some(ref rsp) = asm.response_file {
            files_to_hash.insert(rsp.path.clone());
        }
        for src in &asm.sources {
            files_to_hash.insert(src.file.clone());
        }
        for plugin in &asm.plugins {
            files_to_hash.insert(plugin.clone());
        }
    }
    // Include standalone Editor-compatible plugin DLLs even when no script assembly references them.
    for plugin in plugins {
        if !plugin.analyzer && plugin.compatible_with("Editor") {
            files_to_hash.insert(plugin.file.clone());
        }
    }
    asm_headers.sort();
    for line in &asm_headers {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }

    let ordered_files: Vec<PathBuf> = files_to_hash.into_iter().collect();
    let file_hashes: Vec<(&PathBuf, Option<String>)> = ordered_files
        .par_iter()
        .map(|p| (p, hash_file_blake3(p)))
        .collect();
    for (path, digest) in file_hashes {
        hasher.update(b"file=");
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update(b"=");
        match digest {
            Some(h) => {
                hasher.update(h.as_bytes());
            }
            None => {
                hasher.update(b"<missing>");
            }
        }
        hasher.update(b"\n");
    }

    Ok(hasher.finalize().to_hex().to_string())
}

pub fn load_manifest(path: &Path) -> Option<PlayerImportManifest> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn save_manifest(path: &Path, manifest: &PlayerImportManifest) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = TMP_MANIFEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
    let body = serde_json::to_string_pretty(manifest)?;
    fs::write(&tmp, body)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn validate_sico_header(path: &Path) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut hdr = [0u8; 8];
    if f.read_exact(&mut hdr).is_err() {
        return false;
    }
    let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let format_ver = i32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    magic == EXPECTED_SICO_MAGIC && format_ver == EXPECTED_SICO_FORMAT_VERSION
}

fn validate_manifest_against(
    manifest: &PlayerImportManifest,
    expected_env_key: &str,
    expected_reachable_hash: &str,
    db: Option<&AssetDb>,
) -> bool {
    if manifest.format_version != MANIFEST_FORMAT_VERSION
        || !manifest.is_complete
        || manifest.reachable_hash.is_empty()
        || manifest.sico_format_version != EXPECTED_SICO_FORMAT_VERSION
        || manifest.sico_payload_version != EXPECTED_SICO_PAYLOAD_VERSION
        || manifest.reachable_hash != expected_reachable_hash
        || manifest.env_key != expected_env_key
    {
        return false;
    }
    for entry in manifest.assets.values() {
        if entry.has_custom_deps || entry.uncacheable || !validate_entry(entry, db) {
            return false;
        }
    }
    true
}

/// Validates an existing manifest on disk against the current content-addressed environment key,
/// reachable GUID set, SICO codec versions, and every entry's source/meta/artifact/dependency hashes.
#[allow(clippy::too_many_arguments)]
pub fn validate_manifest(
    project: &Project,
    target: &str,
    device: GraphicsDevice,
    code_optimization: CodeOptimization,
    startup_scene: Option<&str>,
    db: &AssetDb,
    plugins: &[Plugin],
    scanned_scripts: &[ScannedScript],
) -> Result<Option<PlayerImportManifest>> {
    let path = manifest_path(project, target);
    let Some(manifest) = load_manifest(&path) else {
        return Ok(None);
    };
    if manifest.format_version != MANIFEST_FORMAT_VERSION
        || !manifest.is_complete
        || manifest.reachable_hash.is_empty()
        || manifest.sico_format_version != EXPECTED_SICO_FORMAT_VERSION
        || manifest.sico_payload_version != EXPECTED_SICO_PAYLOAD_VERSION
    {
        return Ok(None);
    }
    let reachable = collect_reachable_guids(project, db, startup_scene);
    let reachable_hash = hash_reachable_guids(&reachable);
    if manifest.reachable_hash != reachable_hash {
        return Ok(None);
    }
    let env_key = compute_env_key(
        project,
        target,
        device,
        code_optimization,
        db,
        plugins,
        scanned_scripts,
    )?;
    if !validate_manifest_against(&manifest, &env_key, &reachable_hash, Some(db)) {
        return Ok(None);
    }
    Ok(Some(manifest))
}

fn validate_entry(entry: &PreimportedAssetEntry, db: Option<&AssetDb>) -> bool {
    if entry.has_custom_deps || entry.uncacheable {
        return false;
    }
    let src = Path::new(&entry.file);
    let Some(src_hash) = hash_file_blake3(src) else {
        return false;
    };
    if src_hash != entry.source_hash {
        return false;
    }
    let mut meta_os = src.as_os_str().to_os_string();
    meta_os.push(".meta");
    let meta_hash = hash_file_blake3(Path::new(&meta_os)).unwrap_or_default();
    if meta_hash != entry.meta_hash {
        return false;
    }

    let artifact_path = if !entry.cache_path.is_empty() {
        let p = Path::new(&entry.cache_path);
        if !validate_sico_header(p) {
            return false;
        }
        p
    } else if !entry.fallback_yaml_path.is_empty() {
        Path::new(&entry.fallback_yaml_path)
    } else {
        return false;
    };
    let Some(art_hash) = hash_file_blake3(artifact_path) else {
        return false;
    };
    if art_hash != entry.artifact_hash {
        return false;
    }

    for dep in &entry.deps {
        let p = Path::new(&dep.path);
        let exists = p.is_file();
        if exists != dep.exists {
            return false;
        }
        if exists {
            let Some(fh) = hash_file_blake3(p) else {
                return false;
            };
            if fh != dep.file_hash {
                return false;
            }
            if dep.include_meta {
                let mut m_os = p.as_os_str().to_os_string();
                m_os.push(".meta");
                let mh = hash_file_blake3(Path::new(&m_os)).unwrap_or_default();
                if mh != dep.meta_hash {
                    return false;
                }
            }
        }
    }

    for missing_guid in &entry.missing_guids {
        let Some(guid) = Guid::parse(missing_guid) else {
            return false;
        };
        let Some(db) = db else {
            return false;
        };
        if db.by_guid(guid).is_some() {
            return false;
        }
    }

    for gen_file in &entry.generated_files {
        let Some(gh) = hash_file_blake3(Path::new(&gen_file.path)) else {
            return false;
        };
        if gh != gen_file.hash {
            return false;
        }
    }

    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManagedImportFileDep {
    path: String,
    exists: bool,
    include_meta: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManagedImportAssetResult {
    guid: String,
    path: String,
    file: String,
    #[serde(default)]
    cache_path: String,
    #[serde(default)]
    fallback_yaml_path: String,
    #[serde(default)]
    main_file_id: i64,
    #[serde(default)]
    has_custom_deps: bool,
    #[serde(default)]
    uncacheable: bool,
    #[serde(default)]
    file_deps: Vec<ManagedImportFileDep>,
    #[serde(default)]
    missing_guids: Vec<String>,
    #[serde(default)]
    generated_files: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManagedImportResponse {
    #[serde(default)]
    scripted_extensions_payload: String,
    #[serde(default)]
    sico_format_version: i32,
    #[serde(default)]
    sico_payload_version: i32,
    #[serde(default)]
    assets: Vec<ManagedImportAssetResult>,
}

/// Executes the Editor `ScriptedImporter` import phase inside the isolated helper process
/// (`unbound __import-player-scripted-assets`) and writes the content-addressed manifest.
pub fn run_import_phase(
    project: &Project,
    options: &GameOptions,
    explicit_guids: &[String],
    manifest_override: Option<&Path>,
) -> Result<PlayerImportManifest> {
    let started = Instant::now();
    let mut ro_project = project.clone();
    ro_project.open_options.read_only = true;
    crate::game::apply_define_overrides(&mut ro_project.settings);

    let (plugins, db, scripts) = crate::prepare_plugins_and_scan(&ro_project);
    let runtime = ManagedRuntime::start()?;
    let runtime_state = state::initialize_with_db_and_watcher(&ro_project, db, None)?;

    let normal_maps_xyz = ro_project
        .settings
        .shader_defines(&options.target, graphics_device::get())
        .contains(&"UNITY_NO_DXT5nm");
    state::set_build_target(
        &options.target,
        normal_maps_xyz,
        ro_project.settings.lighting_encodings(&options.target),
    );
    state::configure_shader_declarations(&ro_project, &options.target);

    let db_guard = runtime_state.db();
    let mut editor_options = options.clone();
    editor_options.mode = CompileMode::EditorPlayMode;
    editor_options.edit_mode = true;
    editor_options.interactive_edit_mode = false;
    let game_config = crate::config::prepare_with_scan(
        &ro_project,
        &runtime,
        &editor_options,
        &plugins,
        Some(&db_guard),
        Some(&scripts),
    )?;

    let reachable = collect_reachable_guids(&ro_project, &db_guard, options.scene.as_deref());
    let reachable_hash = hash_reachable_guids(&reachable);
    let env_key = compute_env_key(
        &ro_project,
        &options.target,
        graphics_device::get(),
        options.code_optimization,
        &db_guard,
        &plugins,
        &scripts,
    )?;
    drop(db_guard);

    let api = PLAYER_IMPORT_NATIVE_API.get_or_init(native_api::api);
    type InitNativeFn = unsafe extern "C" fn(*const native_api::NativeApi) -> i32;
    let init_fn: InitNativeFn = unsafe {
        runtime.function(
            "Unbound.Host.BuildCallbacksHost, Unbound.Host",
            "InitializeNative",
        )?
    };
    let rc = unsafe { init_fn(api as *const native_api::NativeApi) };
    if rc != 0 {
        bail!("BuildCallbacksHost.InitializeNative failed with code {rc}");
    }

    let candidate_guids: Vec<String> = if explicit_guids.is_empty() {
        reachable.iter().cloned().collect()
    } else {
        Vec::new()
    };
    let fallback_dir = yaml_fallback_dir(&ro_project);
    let response: ManagedImportResponse = runtime.call(
        "import-player-scripted-assets",
        &json!({
            "gameConfig": game_config,
            "candidateGuids": candidate_guids,
            "explicitGuids": explicit_guids,
            "yamlFallbackDir": fallback_dir,
        }),
    )?;

    let out_path = manifest_override
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_path(&ro_project, &options.target));

    let mut manifest = if !explicit_guids.is_empty() {
        if let Some(existing) = load_manifest(&out_path)
            && existing.format_version == MANIFEST_FORMAT_VERSION
            && existing.is_complete
            && existing.env_key == env_key
            && existing.sico_format_version == response.sico_format_version
            && existing.sico_payload_version == response.sico_payload_version
        {
            existing
        } else {
            // Partial on-demand manifest: mark incomplete with empty reachable_hash so startup
            // `validate_manifest` never mistakes this single-asset write for a complete startup run.
            PlayerImportManifest {
                format_version: MANIFEST_FORMAT_VERSION,
                is_complete: false,
                sico_format_version: response.sico_format_version,
                sico_payload_version: response.sico_payload_version,
                env_key,
                reachable_hash: String::new(),
                scripted_extensions_payload: response.scripted_extensions_payload.clone(),
                assets: BTreeMap::new(),
            }
        }
    } else {
        PlayerImportManifest {
            format_version: MANIFEST_FORMAT_VERSION,
            is_complete: true,
            sico_format_version: response.sico_format_version,
            sico_payload_version: response.sico_payload_version,
            env_key,
            reachable_hash,
            scripted_extensions_payload: response.scripted_extensions_payload.clone(),
            assets: BTreeMap::new(),
        }
    };
    if !response.scripted_extensions_payload.is_empty() {
        manifest.scripted_extensions_payload = response.scripted_extensions_payload;
    }

    for item in response.assets {
        let src_path = Path::new(&item.file);
        let source_hash = hash_file_blake3(src_path).unwrap_or_default();
        let mut meta_os = src_path.as_os_str().to_os_string();
        meta_os.push(".meta");
        let meta_hash = hash_file_blake3(Path::new(&meta_os)).unwrap_or_default();
        let artifact_path = if !item.cache_path.is_empty() {
            Path::new(&item.cache_path)
        } else {
            Path::new(&item.fallback_yaml_path)
        };
        let artifact_hash = hash_file_blake3(artifact_path).unwrap_or_default();
        let mut uncacheable = item.uncacheable
            || item.has_custom_deps
            || source_hash.is_empty()
            || artifact_hash.is_empty();
        if !item.cache_path.is_empty() && !validate_sico_header(Path::new(&item.cache_path)) {
            uncacheable = true;
        }

        let mut deps = Vec::with_capacity(item.file_deps.len());
        for d in item.file_deps {
            let p = Path::new(&d.path);
            let exists = p.is_file();
            // Fail closed if a dependency that existed during import vanished before stamping.
            if d.exists && !exists {
                uncacheable = true;
            }
            let file_hash = if exists {
                match hash_file_blake3(p) {
                    Some(h) => h,
                    None => {
                        uncacheable = true;
                        String::new()
                    }
                }
            } else {
                String::new()
            };
            let meta_hash = if exists && d.include_meta {
                let mut m_os = p.as_os_str().to_os_string();
                m_os.push(".meta");
                hash_file_blake3(Path::new(&m_os)).unwrap_or_default()
            } else {
                String::new()
            };
            deps.push(ManifestFileDep {
                path: d.path,
                exists: d.exists && exists,
                include_meta: d.include_meta,
                file_hash,
                meta_hash,
            });
        }

        let mut generated_files = Vec::with_capacity(item.generated_files.len());
        for gpath in item.generated_files {
            if let Some(gh) = hash_file_blake3(Path::new(&gpath)) {
                generated_files.push(GeneratedFileStamp {
                    path: gpath,
                    hash: gh,
                });
            } else {
                uncacheable = true;
            }
        }

        let mut missing_guids = Vec::with_capacity(item.missing_guids.len());
        for mg in item.missing_guids {
            if let Some(parsed) = Guid::parse(&mg) {
                missing_guids.push(parsed.to_string().to_ascii_lowercase());
            } else {
                uncacheable = true;
            }
        }

        let guid_lower = item.guid.to_ascii_lowercase();
        manifest.assets.insert(
            guid_lower.clone(),
            PreimportedAssetEntry {
                guid: guid_lower,
                path: item.path,
                file: item.file,
                cache_path: item.cache_path,
                fallback_yaml_path: item.fallback_yaml_path,
                main_file_id: item.main_file_id,
                artifact_hash,
                source_hash,
                meta_hash,
                has_custom_deps: item.has_custom_deps,
                uncacheable,
                deps,
                missing_guids,
                generated_files,
            },
        );
    }

    save_manifest(&out_path, &manifest)?;
    tracing::info!(
        "player scripted import phase prepared {} asset(s) in {:.2?}",
        manifest.assets.len(),
        started.elapsed()
    );
    Ok(manifest)
}

/// Ensures pre-imported scripted artifacts are up to date for `unbound run --player`, reusing
/// the caller's already-scanned plugins, `AssetDb`, and scripts (zero duplicate project scan).
/// Spawns the isolated child process (`unbound __import-player-scripted-assets`) only when
/// candidate scripted assets exist and the content-addressed manifest is missing or stale.
pub fn ensure_player_imports_with_scan(
    project: &Project,
    options: &GameOptions,
    plugins: &[Plugin],
    db: &AssetDb,
    scripts: &[ScannedScript],
) -> Result<Option<PlayerImportManifest>> {
    if options.mode != CompileMode::Player {
        return Ok(None);
    }
    let out_path = manifest_path(project, &options.target);
    if !needs_import_phase(project, &options.target, db, plugins, scripts) {
        let _ = fs::remove_file(&out_path);
        return Ok(None);
    }
    let device = graphics_device::get();
    if let Some(valid) = validate_manifest(
        project,
        &options.target,
        device,
        options.code_optimization,
        options.scene.as_deref(),
        db,
        plugins,
        scripts,
    )? {
        tracing::info!(
            "reusing {} validated pre-imported scripted asset(s) for --player",
            valid.assets.len()
        );
        return Ok(Some(valid));
    }

    let _guard = manifest_lock().lock().unwrap_or_else(|e| e.into_inner());
    spawn_import_subprocess(
        &project.root,
        Some(&project.unbound_dir()),
        Some(&project.install.data),
        &options.target,
        device,
        options.code_optimization,
        options.scene.as_deref(),
        &[],
        &out_path,
    )?;
    let manifest = load_manifest(&out_path)
        .with_context(|| format!("missing player import manifest at {}", out_path.display()))?;
    Ok(Some(manifest))
}

/// Spawns `unbound __import-player-scripted-assets` as an isolated child process so Editor
/// assemblies never load into the Player process's CoreCLR or `AppDomain`.
#[allow(clippy::too_many_arguments)]
pub fn spawn_import_subprocess(
    project_root: &Path,
    unbound_dir: Option<&Path>,
    unity_data: Option<&Path>,
    target: &str,
    device: GraphicsDevice,
    code_optimization: CodeOptimization,
    scene: Option<&str>,
    explicit_guids: &[String],
    manifest_out: &Path,
) -> Result<()> {
    let exe = std::env::current_exe().context("locating unbound executable for import phase")?;
    let mut cmd = Command::new(&exe);
    cmd.arg("__import-player-scripted-assets")
        .arg("--project")
        .arg(project_root)
        .arg("--target")
        .arg(target)
        .arg("--graphics-device")
        .arg(device.name())
        .arg("--code-optimization")
        .arg(code_optimization.name())
        .arg("--manifest")
        .arg(manifest_out);
    if let Some(dir) = unbound_dir {
        cmd.env("UNBOUND_PROJECT_DATA", dir);
    }
    if let Some(unity) = unity_data {
        cmd.env("UNBOUND_UNITY", unity);
    }
    if let Some(scene) = scene
        && !scene.is_empty()
    {
        cmd.arg("--scene").arg(scene);
    }
    for guid in explicit_guids {
        cmd.arg("--guid").arg(guid);
    }
    // Capture child stdout/stderr so stray Console.WriteLine from Editor [InitializeOnLoad]
    // scripts never pollutes the parent player's stdout while preserving diagnostics on stderr.
    let output = cmd
        .output()
        .with_context(|| format!("spawning {} for player scripted import", exe.display()))?;
    if !output.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        bail!(
            "isolated player scripted-importer phase exited with status {}{}",
            output.status,
            if stdout.trim().is_empty() {
                String::new()
            } else {
                format!("\nstdout:\n{stdout}")
            }
        );
    }
    Ok(())
}

/// Converts manifest entries into the `GameConfig.preimportedScriptedAssets` JSON array.
pub fn preimported_assets_json(manifest: &PlayerImportManifest) -> Vec<Json> {
    manifest
        .assets
        .values()
        .map(|entry| {
            json!({
                "guid": entry.guid,
                "path": entry.path,
                "cachePath": entry.cache_path,
                "fallbackYamlPath": entry.fallback_yaml_path,
                "mainFileId": entry.main_file_id,
            })
        })
        .collect()
}

pub fn parse_graphics_device(name: &str) -> GraphicsDevice {
    match name.to_ascii_lowercase().as_str() {
        "vulkan" => GraphicsDevice::Vulkan,
        "metal" => GraphicsDevice::Metal,
        _ => GraphicsDevice::OpenGLCore,
    }
}

pub fn parse_code_optimization(name: &str) -> CodeOptimization {
    if name.eq_ignore_ascii_case("debug") {
        CodeOptimization::Debug
    } else {
        CodeOptimization::Release
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_hex_guids_parses_yaml_json_and_escaped_json() {
        let sample = br#"
        m_Shader: {fileID: 4800000, guid: 625f186215c104763be7675aa2d941aa, type: 3}
        "m_SerializedSubGraph": "{\"subGraph\":{\"guid\":\"0123456789abcdef0123456789ABCDEF\"}}"
        "m_GuidSerialized": "fedcba9876543210fedcba9876543210"
        "#;
        let mut out = Vec::new();
        extract_hex_guids(sample, &mut out);
        assert_eq!(
            out,
            vec![
                "625f186215c104763be7675aa2d941aa".to_string(),
                "0123456789abcdef0123456789abcdef".to_string(),
                "fedcba9876543210fedcba9876543210".to_string(),
            ]
        );
    }

    fn make_valid_sico_bytes(extra: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(8 + extra.len());
        bytes.extend_from_slice(&EXPECTED_SICO_MAGIC.to_le_bytes());
        bytes.extend_from_slice(&EXPECTED_SICO_FORMAT_VERSION.to_le_bytes());
        bytes.extend_from_slice(extra);
        bytes
    }

    #[test]
    fn validate_entry_detects_source_meta_artifact_sico_header_and_dep_edits() {
        let dir =
            std::env::temp_dir().join(format!("unbound-player-import-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let src = dir.join("Test.custom");
        let meta = dir.join("Test.custom.meta");
        let art = dir.join("cache.bin");
        let dep = dir.join("Dep.txt");
        let dep_meta = dir.join("Dep.txt.meta");
        let gen_shader = dir.join("out.shader");

        let meta_v1 = "fileFormatVersion: 2\nguid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n";
        let art_v1 = make_valid_sico_bytes(b"artifact-bytes");
        fs::write(&src, "v1").unwrap();
        fs::write(&meta, meta_v1).unwrap();
        fs::write(&art, &art_v1).unwrap();
        fs::write(&dep, "dep-v1").unwrap();
        fs::write(&dep_meta, "guid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n").unwrap();
        fs::write(&gen_shader, "Shader \"Test\" {}").unwrap();

        let entry = PreimportedAssetEntry {
            guid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            path: "Assets/Test.custom".into(),
            file: src.to_string_lossy().into_owned(),
            cache_path: art.to_string_lossy().into_owned(),
            fallback_yaml_path: String::new(),
            main_file_id: 100,
            artifact_hash: hash_file_blake3(&art).unwrap(),
            source_hash: hash_file_blake3(&src).unwrap(),
            meta_hash: hash_file_blake3(&meta).unwrap(),
            has_custom_deps: false,
            uncacheable: false,
            deps: vec![ManifestFileDep {
                path: dep.to_string_lossy().into_owned(),
                exists: true,
                include_meta: true,
                file_hash: hash_file_blake3(&dep).unwrap(),
                meta_hash: hash_file_blake3(&dep_meta).unwrap(),
            }],
            missing_guids: Vec::new(),
            generated_files: vec![GeneratedFileStamp {
                path: gen_shader.to_string_lossy().into_owned(),
                hash: hash_file_blake3(&gen_shader).unwrap(),
            }],
        };

        assert!(validate_entry(&entry, None));

        // Source edit invalidates.
        fs::write(&src, "v2").unwrap();
        assert!(!validate_entry(&entry, None));
        fs::write(&src, "v1").unwrap();
        assert!(validate_entry(&entry, None));

        // .meta edit invalidates.
        fs::write(&meta, format!("{meta_v1}userData: edited\n")).unwrap();
        assert!(!validate_entry(&entry, None));
        fs::write(&meta, meta_v1).unwrap();
        assert!(validate_entry(&entry, None));

        // Artifact edit invalidates.
        fs::write(&art, make_valid_sico_bytes(b"artifact-tampered")).unwrap();
        assert!(!validate_entry(&entry, None));
        // Wrong SICO format version invalidates even if hash matched.
        let mut bad_sico = entry.clone();
        let mut wrong_ver_bytes = Vec::new();
        wrong_ver_bytes.extend_from_slice(&EXPECTED_SICO_MAGIC.to_le_bytes());
        wrong_ver_bytes.extend_from_slice(&(EXPECTED_SICO_FORMAT_VERSION + 1).to_le_bytes());
        fs::write(&art, &wrong_ver_bytes).unwrap();
        bad_sico.artifact_hash = hash_file_blake3(&art).unwrap();
        assert!(!validate_entry(&bad_sico, None));
        fs::write(&art, &art_v1).unwrap();
        assert!(validate_entry(&entry, None));

        // Uncacheable flag fails closed.
        let mut uncacheable = entry.clone();
        uncacheable.uncacheable = true;
        assert!(!validate_entry(&uncacheable, None));

        // Missing GUID dep fails closed when no AssetDb is provided, passes when absent from
        // AssetDb, and invalidates once an asset with that GUID appears in AssetDb.
        let mut with_missing_guid = entry.clone();
        with_missing_guid
            .missing_guids
            .push("deadbeefdeadbeefdeadbeefdeadbeef".into());
        assert!(!validate_entry(&with_missing_guid, None));
        let mut db = AssetDb::default();
        assert!(validate_entry(&with_missing_guid, Some(&db)));
        db.insert(unbound_project::assetdb::Asset {
            guid: Guid::parse("deadbeefdeadbeefdeadbeefdeadbeef").unwrap(),
            path: "Assets/CreatedLater.txt".into(),
            file: dir.join("CreatedLater.txt"),
            is_folder: false,
            labels: Vec::new(),
            importer: None,
            bundle: Default::default(),
            execution_order: 0,
            info: Default::default(),
        });
        assert!(!validate_entry(&with_missing_guid, Some(&db)));

        // Dependency edit invalidates.
        fs::write(&dep, "dep-v2").unwrap();
        assert!(!validate_entry(&entry, None));
        fs::write(&dep, "dep-v1").unwrap();
        assert!(validate_entry(&entry, None));

        // Missing generated shader invalidates.
        fs::remove_file(&gen_shader).unwrap();
        assert!(!validate_entry(&entry, None));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_or_mismatched_sico_manifest_fails_startup_validation() {
        let complete = PlayerImportManifest {
            format_version: MANIFEST_FORMAT_VERSION,
            is_complete: true,
            sico_format_version: EXPECTED_SICO_FORMAT_VERSION,
            sico_payload_version: EXPECTED_SICO_PAYLOAD_VERSION,
            env_key: "env-1".into(),
            reachable_hash: "reach-1".into(),
            scripted_extensions_payload: String::new(),
            assets: BTreeMap::new(),
        };
        assert!(validate_manifest_against(
            &complete, "env-1", "reach-1", None
        ));

        // Partial on-demand manifest must NEVER satisfy startup validation.
        let mut partial = complete.clone();
        partial.is_complete = false;
        assert!(!validate_manifest_against(
            &partial, "env-1", "reach-1", None
        ));

        // Empty reachable_hash must fail.
        let mut empty_reach = complete.clone();
        empty_reach.reachable_hash.clear();
        assert!(!validate_manifest_against(&empty_reach, "env-1", "", None));

        // SICO version mismatch must fail.
        let mut stale_sico = complete.clone();
        stale_sico.sico_payload_version = EXPECTED_SICO_PAYLOAD_VERSION - 1;
        assert!(!validate_manifest_against(
            &stale_sico,
            "env-1",
            "reach-1",
            None
        ));
    }
}
