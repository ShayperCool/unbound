//! Unified mobile asset discovery and dependency traversal backed by `Project::asset_db()`.
//!
//! Replaces separate `WalkDir` asset scans in the Android and iOS builders with a single index
//! and transitive GUID reachability walk over enabled build scenes, `Resources/`, `StreamingAssets/`,
//! `ProjectSettings/`, and `PlayerSettings.preloadedAssets`.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(not(target_os = "macos"))]
use rayon::prelude::*;
use unbound_project::{AssetDb, Project};
use unbound_yaml::Guid;
use walkdir::WalkDir;

/// Options controlling how `discover_mobile_assets` seeds and filters transitive asset traversal.
#[derive(Debug, Clone, Copy)]
pub struct AssetDiscoveryOptions {
    /// Exclude built-in Unity packages (`PackageSource::BuiltIn`) from the indexed asset set.
    pub exclude_builtin_packages: bool,
    /// Exclude `Samples/` folders (in addition to `Editor/`, `Tests/`, `Test/`).
    pub exclude_samples: bool,
    /// Seed all `.shader` / `.shadergraph` files into the reachable set (Android packs raw shaders).
    pub seed_shaders: bool,
    /// Seed all `Assets/StreamingAssets/` files into the reachable set.
    pub seed_streaming_assets: bool,
    /// Seed `ProjectSettings/*.asset` files when walking transitive references.
    pub seed_project_settings: bool,
}

/// Result of indexing `Project::asset_db()` and walking reachable runtime assets.
#[derive(Debug, Default)]
pub struct DiscoveredAssets {
    /// Lowercase 32-hex GUID -> absolute file path on disk.
    pub guid_to_path: BTreeMap<Guid, PathBuf>,
    /// Absolute file path -> GUID.
    pub path_to_guid: BTreeMap<PathBuf, Guid>,
    /// Absolute file path -> sorted `unbound-compat.json` alias GUIDs pointing to that file.
    pub path_to_alias_guids: BTreeMap<PathBuf, Vec<Guid>>,
    /// Absolute file path -> Unity virtual path (`Assets/...` or `Packages/<name>/...`).
    pub path_to_unity: BTreeMap<PathBuf, String>,
    /// Enabled build scenes (or fallback `.unity` scenes under `Assets/` when none are configured),
    /// ordered deterministically.
    pub scenes: Vec<(String, PathBuf)>,
    /// Whether `EditorBuildSettings.asset` had at least one enabled scene on disk.
    pub has_enabled_scenes: bool,
    /// All non-Editor `.shader` and `.shadergraph` files discovered across `Assets/` and packages.
    pub shader_files: Vec<PathBuf>,
    /// Reachable asset files (`Some(...)` when build scenes exist, `None` when falling back to all
    /// non-Editor assets in `Assets/`).
    pub reachable_files: Option<BTreeSet<PathBuf>>,
    /// All reachable asset paths (always populated: either the transitive closure or all indexed
    /// `Assets/` files when no build scenes are enabled).
    pub all_reachable_files: Vec<PathBuf>,
    /// Lowercase GUIDs encountered during transitive discovery (including referenced scripts).
    pub reachable_guids: BTreeSet<String>,
}

/// Returns true if the path lies inside Unity's documented editor-only special folders:
/// `Editor` at any folder depth, or `Editor Default Resources` / `Gizmos` directly at the `Assets/`
/// root (case-insensitive).
pub fn has_editor_segment(unity_path: &str) -> bool {
    let mut first: Option<&str> = None;
    let mut second: Option<&str> = None;
    let mut count = 0usize;
    for seg in unity_path.split(['/', '\\']).filter(|s| !s.is_empty()) {
        if seg.eq_ignore_ascii_case("Editor") {
            return true;
        }
        match count {
            0 => first = Some(seg),
            1 => second = Some(seg),
            _ => {}
        }
        count += 1;
    }
    let root_dir = match first {
        Some(f) if f.eq_ignore_ascii_case("Assets") => (count >= 3).then_some(second).flatten(),
        Some(f) if f.eq_ignore_ascii_case("Packages") => None,
        Some(f) => (count >= 2).then_some(f),
        None => None,
    };
    root_dir.is_some_and(|seg| {
        seg.eq_ignore_ascii_case("Editor Default Resources") || seg.eq_ignore_ascii_case("Gizmos")
    })
}

/// Returns true if any path segment matches `Tests`, `Test`, `Samples~`, `Documentation~`, or any
/// Unity hidden folder whose directory name ends with `~`.
pub fn has_test_segment(unity_path: &str, exclude_samples: bool) -> bool {
    let mut segments = unity_path.split(['/', '\\']).peekable();
    while let Some(seg) = segments.next() {
        let is_dir = segments.peek().is_some();
        if seg.eq_ignore_ascii_case("Tests")
            || seg.eq_ignore_ascii_case("Test")
            || seg.eq_ignore_ascii_case("Samples~")
            || seg.eq_ignore_ascii_case("Documentation~")
            || (exclude_samples && seg.eq_ignore_ascii_case("Samples"))
            || (is_dir && seg.ends_with('~'))
        {
            return true;
        }
    }
    false
}

#[inline]
fn ends_with_ignore_ascii_case(s: &str, suffix: &str) -> bool {
    let Some(start) = s.len().checked_sub(suffix.len()) else {
        return false;
    };
    s.is_char_boundary(start) && s[start..].eq_ignore_ascii_case(suffix)
}

#[inline]
fn lower_ascii_ext<'a>(path: &Path, buf: &'a mut [u8; 24]) -> Option<&'a str> {
    let bytes = path.extension()?.to_str()?.as_bytes();
    if bytes.len() > buf.len() {
        return None;
    }
    for (dst, &src) in buf.iter_mut().zip(bytes) {
        *dst = src.to_ascii_lowercase();
    }
    std::str::from_utf8(&buf[..bytes.len()]).ok()
}

/// Returns true if any directory (non-final) path segment is a native Apple/macOS bundle
/// directory (`.dSYM`, `.bundle`, `.framework`, `.xcframework`, `.app`) whose internal
/// `Contents/Resources/` layout must not be confused with a Unity `Resources/` folder or packed as
/// runtime assets. Regular files ending in `.bundle` (Unity AssetBundles / Addressables bundles)
/// are not matched.
pub fn has_native_bundle_segment(unity_path: &str) -> bool {
    let mut segments = unity_path.split(['/', '\\']).peekable();
    while let Some(seg) = segments.next() {
        if segments.peek().is_none() {
            break;
        }
        if ends_with_ignore_ascii_case(seg, ".dsym")
            || ends_with_ignore_ascii_case(seg, ".bundle")
            || ends_with_ignore_ascii_case(seg, ".framework")
            || ends_with_ignore_ascii_case(seg, ".xcframework")
            || ends_with_ignore_ascii_case(seg, ".app")
        {
            return true;
        }
    }
    false
}

/// Returns true if any path segment matches `Resources` (case-insensitive) outside native plugin
/// bundles.
pub fn has_resources_segment(unity_path: &str) -> bool {
    if has_native_bundle_segment(unity_path) {
        return false;
    }
    unity_path
        .split(['/', '\\'])
        .any(|seg| seg.eq_ignore_ascii_case("Resources"))
}

/// Returns true if `unity_path` is inside `Assets/StreamingAssets/`.
pub fn is_streaming_assets_unity_path(unity_path: &str) -> bool {
    unity_path
        .split(['/', '\\'])
        .any(|seg| seg.eq_ignore_ascii_case("StreamingAssets"))
}

/// Returns true for OS metadata files that should never be packed as player assets.
pub fn is_os_junk_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case(".DS_Store") || name.eq_ignore_ascii_case("Thumbs.db")
        })
}

#[inline]
fn is_excluded_runtime_ext(ext_lower: Option<&str>) -> bool {
    matches!(
        ext_lower,
        Some(
            "cs" | "asmdef"
                | "asmref"
                | "rsp"
                | "meta"
                | "so"
                | "aar"
                | "jar"
                | "java"
                | "kt"
                | "dll"
                | "pdb"
                | "mdb"
                | "dylib"
                | "a"
                | "lib"
                | "m"
                | "mm"
                | "h"
                | "hpp"
                | "c"
                | "cpp"
                | "cc"
                | "swift"
                | "modulemap"
                | "unitypackage"
        )
    )
}

/// Returns true for compile-time, editor-archive, or native/managed plugin files that are not
/// packed as runtime Unity assets (managed plugins are packaged separately in `game/*.dll`;
/// native plugins are merged via platform plugin staging). Callers should skip this check for
/// `StreamingAssets/` files, where only `.meta` and OS junk files are excluded.
pub fn is_excluded_runtime_asset(path: &Path) -> bool {
    if is_os_junk_file(path) {
        return true;
    }
    let mut buf = [0u8; 24];
    is_excluded_runtime_ext(lower_ascii_ext(path, &mut buf))
}

const HEX_NIBBLE_LUT: [u8; 256] = {
    let mut table = [0xFFu8; 256];
    let mut d = 0u8;
    while d < 10 {
        table[(b'0' + d) as usize] = d;
        d += 1;
    }
    let mut h = 0u8;
    while h < 6 {
        table[(b'a' + h) as usize] = 10 + h;
        table[(b'A' + h) as usize] = 10 + h;
        h += 1;
    }
    table
};

/// TMP_FontAsset keeps a source font reference under UNITY_EDITOR even for static atlases.
/// Match the exact field owning this flow map, including when Unity wraps before `guid:`.
/// A runtime `m_SourceFontFile` or any other reference to the same GUID still counts.
fn is_editor_only_reference(bytes: &[u8], guid_pos: usize) -> bool {
    let Some(open) = crate::pack::ref_scan::flow_map_start(bytes, guid_pos) else {
        return false;
    };
    let Some(before_key) = bytes[..open]
        .trim_ascii_end()
        .strip_suffix(b"m_SourceFontFile_EditorRef:")
    else {
        return false;
    };
    before_key
        .iter()
        .rev()
        .take_while(|&&b| b != b'\n')
        .all(u8::is_ascii_whitespace)
}

/// Scans `bytes` for Unity YAML (`guid: <32-hex>`) and UI Toolkit URL (`guid=<32-hex>`)
/// references and appends parsed GUIDs.
pub fn scan_guid_references(bytes: &[u8], out: &mut Vec<Guid>) {
    let len = bytes.len();
    let mut i = 0usize;
    while i + 5 < len {
        // 4-byte Boyer-Moore-Horspool step on `"guid"` (all 4 bytes are distinct).
        match bytes[i + 3] {
            b'd' => {
                if bytes[i] == b'g'
                    && bytes[i + 1] == b'u'
                    && bytes[i + 2] == b'i'
                    && matches!(bytes[i + 4], b':' | b'=')
                {
                    let mut j = i + 5;
                    while j < len && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j + 32 <= len {
                        let mut val = 0u128;
                        let mut k = 0usize;
                        let mut ok = true;
                        while k < 32 {
                            let nib = HEX_NIBBLE_LUT[bytes[j + k] as usize];
                            if nib == 0xFF {
                                ok = false;
                                break;
                            }
                            val = (val << 4) | (nib as u128);
                            k += 1;
                        }
                        if ok {
                            if j + 32 == len || HEX_NIBBLE_LUT[bytes[j + 32] as usize] == 0xFF {
                                if bytes[i + 4] == b'=' || !is_editor_only_reference(bytes, i) {
                                    out.push(Guid(val));
                                }
                                i = j + 32;
                            } else {
                                // Reject 33+ hex runs just like exact 32-hex scanning.
                                let mut end = j + 33;
                                while end < len && HEX_NIBBLE_LUT[bytes[end] as usize] != 0xFF {
                                    end += 1;
                                }
                                i = end;
                            }
                        } else {
                            i = j + k;
                        }
                    } else {
                        break;
                    }
                } else {
                    i += 4;
                }
            }
            b'i' => i += 1,
            b'u' => i += 2,
            b'g' => i += 3,
            _ => i += 4,
        }
    }
}

fn should_scan_body_for_guids(path: &Path) -> bool {
    let mut buf = [0u8; 24];
    matches!(
        lower_ascii_ext(path, &mut buf),
        Some(
            "unity"
                | "prefab"
                | "mat"
                | "asset"
                | "controller"
                | "overridecontroller"
                | "anim"
                | "spriteatlas"
                | "spriteatlasv2"
                | "physicmaterial"
                | "physicsmaterial"
                | "physicsmaterial2d"
                | "mixer"
                | "lighting"
                | "rendertexture"
                | "flare"
                | "guiskin"
                | "fontsettings"
                | "cubemap"
                | "mask"
                | "brush"
                | "terrainlayer"
                | "playable"
                | "signal"
                | "shadervariants"
                | "giparams"
                | "shadergraph"
                | "shadersubgraph"
                | "vfx"
                | "uxml"
                | "uss"
                | "tss"
                | "inputactions"
                | "json"
        )
    )
}

fn read_file_into(path: &Path, buf: &mut Vec<u8>) -> bool {
    use std::io::Read;
    buf.clear();
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    if let Ok(meta) = file.metadata() {
        let len = meta.len() as usize;
        if buf.capacity() < len {
            buf.reserve(len - buf.len());
        }
    }
    file.read_to_end(buf).is_ok()
}

/// Returns `true` when an asset's `.meta` file may contain external asset GUID references
/// (such as `ModelImporter.externalObjects`, `TextureImporter.secondarySpriteTextures`,
/// `ScriptedImporter.m_Script`, `ShaderImporter.defaultTextures`, or `TrueTypeFontImporter`
/// fallbacks). Importers whose `.meta` schema never references external asset GUIDs
/// (`NativeFormatImporter`, `PrefabImporter`, `AudioImporter` without overrides) skip redundant
/// `.meta` reads during BFS because all their dependencies live in the asset body itself.
#[inline]
fn meta_may_have_external_guids(asset: &unbound_project::assetdb::Asset) -> bool {
    if asset.info.has_external_objects
        || asset.info.has_importer_override
        || asset.info.scripted_importer.is_some()
    {
        return true;
    }
    !matches!(
        asset.importer.as_deref(),
        Some("NativeFormatImporter" | "PrefabImporter" | "AudioImporter")
    )
}

fn collect_external_guids_from_value(val: &unbound_yaml::Value, out: &mut Vec<Guid>) {
    match val {
        unbound_yaml::Value::Map(map) => {
            for (k, v) in &map.0 {
                if k == "guid"
                    && let Some(s) = v.as_str()
                    && let Some(g) = Guid::parse(s)
                    && !g.is_zero()
                {
                    out.push(g);
                } else {
                    collect_external_guids_from_value(v, out);
                }
            }
        }
        unbound_yaml::Value::Seq(items) => {
            for item in items {
                collect_external_guids_from_value(item, out);
            }
        }
        unbound_yaml::Value::Scalar(s) if s.len() >= 37 => {
            scan_guid_references(s.as_bytes(), out);
        }
        _ => {}
    }
}

fn scan_controller_reachable_guids(
    bytes: &[u8],
    self_guid: Option<Guid>,
    found_guids: &mut Vec<Guid>,
) -> bool {
    let Ok(raw_text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let text = raw_text.strip_prefix('\u{feff}').unwrap_or(raw_text);
    let Ok(mut docs) = unbound_yaml::parse_documents(text) else {
        return false;
    };
    if docs.is_empty() {
        return false;
    }
    let self_guid_str = self_guid.map(|g| g.to_string());
    unbound_scene::prune_orphaned_controller_documents_with_guid(
        &mut docs,
        self_guid_str.as_deref(),
    );
    for doc in &docs {
        collect_external_guids_from_value(&doc.body, found_guids);
    }
    true
}

fn scan_asset_file_guids(
    path: &Path,
    self_guid: Option<Guid>,
    needs_meta_scan: bool,
    meta_buf: &mut OsString,
    read_buf: &mut Vec<u8>,
    found_guids: &mut Vec<Guid>,
) {
    if needs_meta_scan {
        // Scan companion `.meta` for external object remaps (`ModelImporter.externalObjects`,
        // `ScriptedImporter.m_Script`, `TextureImporter.secondarySpriteTextures`, etc.).
        meta_buf.clear();
        meta_buf.push(path.as_os_str());
        meta_buf.push(".meta");
        if read_file_into(Path::new(meta_buf.as_os_str()), read_buf) {
            scan_guid_references(read_buf, found_guids);
        }
    }
    if should_scan_body_for_guids(path) && read_file_into(path, read_buf) {
        let is_binary =
            unbound_bundle::serialized::looks_like_binary_header(read_buf, read_buf.len() as u64);
        let is_controller = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("controller"));
        // For YAML `.controller` files, prune orphaned/unreachable BlendTrees and AnimatorStates
        // before scanning GUIDs so dead sub-assets do not pull unused clips into packed builds.
        if is_controller
            && !is_binary
            && scan_controller_reachable_guids(read_buf, self_guid, found_guids)
        {
            return;
        }
        scan_guid_references(read_buf, found_guids);
        // Binary Unity SerializedFile assets (e.g. `LightingData.asset`) store external asset
        // GUIDs in their binary externals table rather than YAML `guid:` text; walk them so
        // baked lightmaps, reflection probe cubemaps, and external LightProbes are discovered
        // and packed for standalone/mobile builds.
        if is_binary && let Ok(sf) = unbound_bundle::serialized::SerializedFile::parse(read_buf) {
            for ext in &sf.externals {
                if let Some(guid) = Guid::parse(&ext.guid_hex())
                    && !guid.is_zero()
                {
                    found_guids.push(guid);
                }
            }
        }
    }
}

/// Normalizes caller-supplied scene override paths into `(unity_path, absolute_path)` pairs.
pub fn resolve_override_scenes(
    project: &Project,
    override_scenes: &[String],
) -> Vec<(String, PathBuf)> {
    override_scenes
        .iter()
        .map(|s| {
            let normalized = s.replace('\\', "/");
            let p = PathBuf::from(&normalized);
            let full = if p.is_absolute() {
                p
            } else {
                project.root.join(&normalized)
            };
            (normalized, full)
        })
        .collect()
}

/// Indexes `asset_db` and computes the transitive set of runtime assets reachable from the
/// project's scenes, `Resources/`, `StreamingAssets/`, `ProjectSettings/`, and `preloadedAssets`.
pub fn discover_mobile_assets(
    project: &Project,
    asset_db: &AssetDb,
    opts: AssetDiscoveryOptions,
) -> DiscoveredAssets {
    discover_mobile_assets_with_scenes(project, asset_db, opts, None)
}

/// As [`discover_mobile_assets`], optionally overriding the seed scenes (e.g. for `--scene` /
/// MCP `scenes` overrides) instead of using `EditorBuildSettings.asset`.
pub fn discover_mobile_assets_with_scenes(
    project: &Project,
    asset_db: &AssetDb,
    opts: AssetDiscoveryOptions,
    override_scenes: Option<&[(String, PathBuf)]>,
) -> DiscoveredAssets {
    let mut out = DiscoveredAssets::default();

    let builtin_pkg_names: HashSet<&str> = if opts.exclude_builtin_packages {
        project
            .packages
            .iter()
            .filter(|p| p.source == unbound_project::packages::PackageSource::BuiltIn)
            .map(|p| p.name.as_str())
            .collect()
    } else {
        HashSet::new()
    };
    let is_excluded_builtin_pkg = |unity_path: &str| -> bool {
        !builtin_pkg_names.is_empty()
            && unity_path
                .strip_prefix("Packages/")
                .and_then(|rest| rest.split_once('/').map(|(pkg, _)| pkg))
                .is_some_and(|pkg| builtin_pkg_names.contains(pkg))
    };

    let mut fallback_scenes: Vec<(String, PathBuf)> = Vec::new();
    let mut seeds: Vec<PathBuf> = Vec::new();
    let mut all_assets_files: Vec<PathBuf> = Vec::new();
    let mut shader_set: BTreeSet<PathBuf> = BTreeSet::new();
    let mut ext_buf = [0u8; 24];

    // Pass 1: zero-allocation path/extension pre-filter before issuing any filesystem `stat()`
    // syscalls, then verify file existence in parallel for medium/large projects.
    struct Candidate<T> {
        asset: T,
        is_editor: bool,
        is_shader: bool,
        is_unity: bool,
        in_streaming_assets: bool,
        excluded_asset: bool,
    }
    let mut candidates = Vec::new();

    for asset in asset_db.iter() {
        if asset.is_folder {
            continue;
        }
        let unity_path: Cow<'_, str> = if asset.path.contains('\\') {
            Cow::Owned(asset.path.replace('\\', "/"))
        } else {
            Cow::Borrowed(asset.path.as_str())
        };
        if has_test_segment(&unity_path, opts.exclude_samples)
            || has_native_bundle_segment(&unity_path)
        {
            continue;
        }

        let ext = lower_ascii_ext(&asset.file, &mut ext_buf);
        let excluded_builtin = is_excluded_builtin_pkg(&unity_path);
        let in_root_streaming_assets = !excluded_builtin
            && unity_path.starts_with("Assets/")
            && unity_path["Assets/".len()..]
                .split(['/', '\\'])
                .next()
                .is_some_and(|seg| seg.eq_ignore_ascii_case("StreamingAssets"));
        let is_editor = !in_root_streaming_assets && has_editor_segment(&unity_path);

        if is_editor {
            // Editor-only shaders/compute/raytracing assets (e.g. baking shaders referenced by
            // render-pipeline global settings) and scripts stay out of player builds, and
            // unreferenced `Editor/` / `Editor/Resources/` files are never auto-seeded. Non-shader
            // data assets under `Editor/` (such as built-in 2D default sprites under
            // `Packages/com.unity.2d.sprite/Editor/ObjectMenuCreation/DefaultAssets/`) are still
            // indexed by GUID so explicit scene/prefab references include them in the build.
            if matches!(
                ext,
                Some(
                    "shader"
                        | "shadergraph"
                        | "shadersubgraph"
                        | "compute"
                        | "urtshader"
                        | "raytrace"
                )
            ) || is_os_junk_file(&asset.file)
                || is_excluded_runtime_ext(ext)
                || excluded_builtin
            {
                continue;
            }
            candidates.push(Candidate {
                asset,
                is_editor: true,
                is_shader: false,
                is_unity: false,
                in_streaming_assets: false,
                excluded_asset: false,
            });
            continue;
        }

        let is_shader = matches!(ext, Some("shader" | "shadergraph"));
        let in_streaming_assets = in_root_streaming_assets
            || (!excluded_builtin && is_streaming_assets_unity_path(&unity_path));
        let excluded_asset = excluded_builtin
            || if in_streaming_assets {
                ext == Some("meta") || is_os_junk_file(&asset.file)
            } else {
                // Scripts are tracked by GUID in `reachable_guids` without being packed as runtime assets.
                is_os_junk_file(&asset.file) || is_excluded_runtime_ext(ext)
            };
        if excluded_asset && !is_shader {
            continue;
        }

        candidates.push(Candidate {
            asset,
            is_editor: false,
            is_shader,
            is_unity: ext == Some("unity"),
            in_streaming_assets,
            excluded_asset,
        });
    }

    // On macOS APFS, fanning many threads onto `stat()`/`open()` inside the same directory
    // contends on the VFS vnode lock and slows small-file scans; keep `stat()` sequential on
    // macOS and parallelize on other platforms (e.g. Linux ext4/tmpfs) where VFS scales linearly.
    #[cfg(target_os = "macos")]
    let exists_mask: Vec<bool> = candidates.iter().map(|c| c.asset.file.is_file()).collect();
    #[cfg(not(target_os = "macos"))]
    let exists_mask: Vec<bool> = if candidates.len() <= 64 {
        candidates.iter().map(|c| c.asset.file.is_file()).collect()
    } else {
        candidates
            .par_iter()
            .map(|c| c.asset.file.is_file())
            .collect()
    };

    let mut path_meta_info: HashMap<PathBuf, (Guid, bool)> =
        HashMap::with_capacity(candidates.len());

    for (cand, exists) in candidates.into_iter().zip(exists_mask) {
        if !exists {
            continue;
        }
        let asset = cand.asset;
        if cand.is_editor {
            let unity_owned = if asset.path.contains('\\') {
                asset.path.replace('\\', "/")
            } else {
                asset.path.clone()
            };
            path_meta_info.insert(
                asset.file.clone(),
                (asset.guid, meta_may_have_external_guids(asset)),
            );
            out.guid_to_path.insert(asset.guid, asset.file.clone());
            out.path_to_guid.insert(asset.file.clone(), asset.guid);
            out.path_to_unity.insert(asset.file.clone(), unity_owned);
            continue;
        }

        if cand.is_shader {
            shader_set.insert(asset.file.clone());
        }
        if cand.excluded_asset {
            continue;
        }

        let unity_owned = if asset.path.contains('\\') {
            asset.path.replace('\\', "/")
        } else {
            asset.path.clone()
        };
        if unity_owned.starts_with("Assets/") {
            all_assets_files.push(asset.file.clone());
            if cand.is_unity {
                fallback_scenes.push((unity_owned.clone(), asset.file.clone()));
            }
        }

        if has_resources_segment(&unity_owned)
            || (opts.seed_streaming_assets && cand.in_streaming_assets)
            || (opts.seed_shaders && cand.is_shader)
        {
            seeds.push(asset.file.clone());
        }

        path_meta_info.insert(
            asset.file.clone(),
            (asset.guid, meta_may_have_external_guids(asset)),
        );
        out.guid_to_path.insert(asset.guid, asset.file.clone());
        out.path_to_guid.insert(asset.file.clone(), asset.guid);
        out.path_to_unity.insert(asset.file.clone(), unity_owned);
    }

    // Include `unbound-compat.json` GUID aliases for every discovered runtime asset so reachability
    // walking and packed mobile asset indices resolve original Unity GUIDs transparently.
    for (alias_guid, target_asset) in asset_db.guid_aliases() {
        if out.path_to_guid.contains_key(&target_asset.file) {
            out.guid_to_path
                .entry(alias_guid)
                .or_insert_with(|| target_asset.file.clone());
            let list = out
                .path_to_alias_guids
                .entry(target_asset.file.clone())
                .or_default();
            if !list.contains(&alias_guid) {
                list.push(alias_guid);
            }
        }
    }
    for list in out.path_to_alias_guids.values_mut() {
        list.sort_by_key(|g| g.0);
    }

    // StreamingAssets files do not always have `.meta` files (e.g. raw data files or test fixtures);
    // include any non-`.meta` files under `Assets/StreamingAssets/` not already in `AssetDb`.
    if opts.seed_streaming_assets {
        let sa_dir = project.root.join("Assets/StreamingAssets");
        if sa_dir.is_dir() {
            for entry in WalkDir::new(&sa_dir).into_iter().filter_map(|e| e.ok()) {
                if !entry.file_type().is_file() {
                    continue;
                }
                let p = entry.path();
                if p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("meta"))
                    || is_os_junk_file(p)
                {
                    continue;
                }
                if out.path_to_unity.contains_key(p) {
                    continue;
                }
                if let Ok(rel) = p.strip_prefix(&project.root) {
                    let unity_path = rel.to_string_lossy().replace('\\', "/");
                    if has_native_bundle_segment(&unity_path) {
                        continue;
                    }
                    let owned = p.to_path_buf();
                    out.path_to_unity.insert(owned.clone(), unity_path);
                    seeds.push(owned);
                }
            }
        }
    }

    // Enabled build scenes: explicit caller override first, else `EditorBuildSettings.asset`.
    let has_scene_override = override_scenes.is_some_and(|s| !s.is_empty());
    let enabled_scenes: Vec<(String, PathBuf)> = if let Some(overrides) = override_scenes
        && !overrides.is_empty()
    {
        overrides.to_vec()
    } else {
        project
            .settings
            .build_scenes
            .iter()
            .filter(|s| s.enabled && !s.path.is_empty())
            .filter_map(|s| {
                let p = project.root.join(&s.path);
                p.is_file().then(|| (s.path.replace('\\', "/"), p))
            })
            .collect()
    };

    out.has_enabled_scenes = !enabled_scenes.is_empty();
    if out.has_enabled_scenes {
        for (_, p) in &enabled_scenes {
            seeds.push(p.clone());
        }
        out.scenes = enabled_scenes;
    } else {
        fallback_scenes.sort_by(|a, b| a.0.cmp(&b.0));
        // If Assets/ contains `.unity` scenes without `.meta` files (synthetic test fixtures),
        // fall back to scanning for `.unity` files directly.
        if fallback_scenes.is_empty() {
            let assets_dir = project.root.join("Assets");
            if assets_dir.is_dir() {
                for entry in WalkDir::new(&assets_dir).into_iter().filter_map(|e| e.ok()) {
                    if entry.file_type().is_file()
                        && entry
                            .path()
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("unity"))
                        && let Ok(rel) = entry.path().strip_prefix(&project.root)
                    {
                        let unity_path = rel.to_string_lossy().replace('\\', "/");
                        if !has_editor_segment(&unity_path)
                            && !has_test_segment(&unity_path, opts.exclude_samples)
                        {
                            fallback_scenes.push((unity_path, entry.path().to_path_buf()));
                        }
                    }
                }
                fallback_scenes.sort_by(|a, b| a.0.cmp(&b.0));
            }
        }
        for (_, p) in &fallback_scenes {
            seeds.push(p.clone());
        }
        out.scenes = fallback_scenes;
    }

    if opts.seed_project_settings {
        let ps_dir = project.root.join("ProjectSettings");
        if ps_dir.is_dir() {
            for entry in fs::read_dir(&ps_dir).into_iter().flatten().flatten() {
                let p = entry.path();
                if has_scene_override
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case("EditorBuildSettings.asset"))
                {
                    continue;
                }
                if p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
                {
                    seeds.push(p);
                }
            }
        }
    }

    // Build fast HashMap mirrors for O(1) BFS lookups, deduplicating GUIDs as `u128` (`Guid`)
    // instead of allocating two heap `String`s on every GUID occurrence.
    let guid_lookup: HashMap<Guid, &PathBuf> =
        out.guid_to_path.iter().map(|(&g, p)| (g, p)).collect();
    let mut reachable_guid_set: HashSet<Guid> = HashSet::with_capacity(seeds.len() * 2);
    let mut frontier: Vec<PathBuf> = Vec::with_capacity(seeds.len());
    let mut visited: HashSet<PathBuf> = HashSet::with_capacity(seeds.len() * 2);

    for p in seeds {
        if visited.insert(p.clone()) {
            frontier.push(p);
        }
    }
    for (guid, _) in &project.settings.preloaded_assets {
        reachable_guid_set.insert(*guid);
        if let Some(&target) = guid_lookup.get(guid)
            && visited.insert(target.clone())
        {
            frontier.push(target.clone());
        }
    }

    // Wave-based BFS over file I/O + GUID scanning with reusable buffers. Sequential on macOS
    // (avoids APFS directory/vnode lock contention on small files) and parallel via `rayon` on
    // non-macOS hosts for waves > 8. Output is materialized into `BTreeSet`s for exact determinism.
    let mut next_frontier: Vec<PathBuf> = Vec::new();
    let mut seq_guids: Vec<Guid> = Vec::new();
    let mut seq_meta_buf = OsString::with_capacity(256);
    let mut seq_read_buf: Vec<u8> = Vec::with_capacity(64 * 1024);
    while !frontier.is_empty() {
        for p in &frontier {
            if let Some(&(guid, _)) = path_meta_info.get(p) {
                reachable_guid_set.insert(guid);
            }
        }

        #[cfg(not(target_os = "macos"))]
        if frontier.len() > 8 {
            let meta_lookup = &path_meta_info;
            let wave_guids: Vec<Vec<Guid>> = frontier
                .par_iter()
                .map_init(
                    || (OsString::with_capacity(256), Vec::with_capacity(64 * 1024)),
                    |(meta_buf, read_buf), p| {
                        let mut local = Vec::new();
                        let (self_guid, needs_meta_scan) = meta_lookup
                            .get(p)
                            .map_or((None, false), |&(g, m)| (Some(g), m));
                        scan_asset_file_guids(
                            p,
                            self_guid,
                            needs_meta_scan,
                            meta_buf,
                            read_buf,
                            &mut local,
                        );
                        local
                    },
                )
                .collect();
            for list in wave_guids {
                for g in list {
                    if reachable_guid_set.insert(g)
                        && let Some(&target) = guid_lookup.get(&g)
                        && visited.insert(target.clone())
                    {
                        next_frontier.push(target.clone());
                    }
                }
            }
            frontier.clear();
            std::mem::swap(&mut frontier, &mut next_frontier);
            continue;
        }

        for p in &frontier {
            seq_guids.clear();
            let (self_guid, needs_meta_scan) = path_meta_info
                .get(p)
                .map_or((None, false), |&(g, m)| (Some(g), m));
            scan_asset_file_guids(
                p,
                self_guid,
                needs_meta_scan,
                &mut seq_meta_buf,
                &mut seq_read_buf,
                &mut seq_guids,
            );
            for &g in &seq_guids {
                if reachable_guid_set.insert(g)
                    && let Some(&target) = guid_lookup.get(&g)
                    && visited.insert(target.clone())
                {
                    next_frontier.push(target.clone());
                }
            }
        }

        frontier.clear();
        std::mem::swap(&mut frontier, &mut next_frontier);
    }

    out.reachable_guids = reachable_guid_set
        .into_iter()
        .map(|g| g.to_string())
        .collect();

    let visited_btree: BTreeSet<PathBuf> = visited.into_iter().collect();
    out.shader_files = shader_set.into_iter().collect();
    if out.has_enabled_scenes {
        out.all_reachable_files = visited_btree.iter().cloned().collect();
        out.reachable_files = Some(visited_btree);
    } else {
        all_assets_files.extend(visited_btree);
        all_assets_files.sort();
        all_assets_files.dedup();
        out.all_reachable_files = all_assets_files;
        out.reachable_files = None;
    }

    out
}

/// Computes a deterministic workspace-relative key (always using `/`) for native C/C++ source
/// fingerprinting so files with identical basenames in different subdirectories never collide,
/// and checkouts at different absolute paths share one cache entry even when `mbedtls_root` lives
/// outside `workspace_root`.
pub fn relative_source_hash_key(workspace_root: &Path, mbedtls_root: &Path, path: &Path) -> String {
    if let Ok(rel) = path.strip_prefix(mbedtls_root) {
        format!("mbedtls/{}", rel.to_string_lossy().replace('\\', "/"))
    } else if let Ok(rel) = path.strip_prefix(workspace_root) {
        rel.to_string_lossy().replace('\\', "/")
    } else {
        path.to_string_lossy().replace('\\', "/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_source_hash_key_distinguishes_same_basename_in_different_dirs() {
        let root = Path::new("/workspace/unbound");
        let mbedtls = Path::new("/cache/mbedtls-3.6");
        let a = Path::new("/workspace/unbound/native/physx/source/common/src/Utils.cpp");
        let b = Path::new("/workspace/unbound/native/nvcloth/src/Utils.cpp");
        let m = Path::new("/cache/mbedtls-3.6/include/ssl.h");
        let ka = relative_source_hash_key(root, mbedtls, a);
        let kb = relative_source_hash_key(root, mbedtls, b);
        let km = relative_source_hash_key(root, mbedtls, m);
        assert_eq!(ka, "native/physx/source/common/src/Utils.cpp");
        assert_eq!(kb, "native/nvcloth/src/Utils.cpp");
        assert_eq!(km, "mbedtls/include/ssl.h");
        assert_ne!(ka, kb);
    }

    #[test]
    fn scan_guid_references_extracts_32_hex_guids() {
        let yaml = b"m_Material: {fileID: 2100000, guid: AABBCCDD11223344556677889900aabb, type: 2}\n\
                     m_Script: {fileID: 11500000, guid:   0123456789abcdef0123456789abcdef, type: 3}\n\
                     url(\"project://database/Assets/UI.png?fileID=2800000&amp;guid=fedcba9876543210fedcba9876543210&amp;type=3\")\n\
                     short: {guid: 1234}\n";
        let mut out = Vec::new();
        scan_guid_references(yaml, &mut out);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].to_string(), "aabbccdd11223344556677889900aabb");
        assert_eq!(out[1].to_string(), "0123456789abcdef0123456789abcdef");
        assert_eq!(out[2].to_string(), "fedcba9876543210fedcba9876543210");
    }

    #[test]
    fn static_tmp_font_skips_editor_source_in_single_line_and_wrapped_references() {
        let font = "0123456789abcdef0123456789abcdef";
        for (before_guid, after_guid) in [(" ", " "), (" ", "\n    "), ("\r\n    ", " ")] {
            let yaml = format!(
                "MonoBehaviour:
  m_SourceFontFileGUID: {font}
  m_SourceFontFile_EditorRef: {{fileID: 12800000,{before_guid}guid: {font},{after_guid}type: 3}}
  m_SourceFontFile: {{fileID: 0}}
  m_AtlasPopulationMode: 0
  m_Material: {{fileID: 2100000, guid: 00000000000000000000000000000001, type: 2}}"
            );
            let mut out = Vec::new();
            scan_guid_references(yaml.as_bytes(), &mut out);
            assert_eq!(out, [Guid(1)], "{yaml}");
        }
    }

    #[test]
    fn dynamic_tmp_font_follows_runtime_source_independently_of_editor_reference() {
        for editor_guid in [Guid(1), Guid(3)] {
            let yaml = format!(
                "MonoBehaviour:
  m_SourceFontFile_EditorRef: {{fileID: 12800000, guid: {editor_guid},
    type: 3}}
  m_SourceFontFile: {{fileID: 12800000, guid: 00000000000000000000000000000001, type: 3}}
  m_AtlasPopulationMode: 1
  custom_m_SourceFontFile_EditorRef: {{fileID: 12800000, guid: 00000000000000000000000000000002, type: 3}}"
            );
            let mut out = Vec::new();
            scan_guid_references(yaml.as_bytes(), &mut out);
            assert_eq!(out, [Guid(1), Guid(2)], "{yaml}");
        }
    }

    #[test]
    fn should_scan_body_includes_fontsettings_cubemap_and_mask() {
        for ext in ["fontsettings", "cubemap", "mask", "FONTSETTINGS", "Cubemap"] {
            let p = Path::new("Assets/Test").with_extension(ext);
            assert!(
                should_scan_body_for_guids(&p),
                "expected {ext} to be scanned for transitive YAML GUID references"
            );
        }
    }

    #[test]
    fn transitive_discovery_follows_fontsettings_and_cubemap_references() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_asset_discovery_font_cubemap_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings = dir.join("ProjectSettings");
        let packages = dir.join("Packages");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&packages).unwrap();
        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        let scene_guid = "10000000000000000000000000000001";
        let font_guid = "20000000000000000000000000000002";
        let font_tex_guid = "30000000000000000000000000000003";
        let cubemap_guid = "40000000000000000000000000000004";
        let face_tex_guid = "50000000000000000000000000000005";

        let write_asset = |rel: &str, guid: &str, body: &[u8]| {
            let p = assets.join(rel);
            fs::write(&p, body).unwrap();
            fs::write(
                PathBuf::from(format!("{}.meta", p.display())),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            )
            .unwrap();
        };

        write_asset(
            "Main.unity",
            scene_guid,
            format!(
                "m_Font: {{fileID: 12800000, guid: {font_guid}, type: 2}}\n\
                 m_Cubemap: {{fileID: 8900000, guid: {cubemap_guid}, type: 2}}\n"
            )
            .as_bytes(),
        );
        write_asset(
            "Custom.fontsettings",
            font_guid,
            format!("m_Texture: {{fileID: 2800000, guid: {font_tex_guid}, type: 3}}\n").as_bytes(),
        );
        write_asset("FontAtlas.png", font_tex_guid, b"png");
        write_asset(
            "Sky.cubemap",
            cubemap_guid,
            format!("m_SourceTextures: [{{fileID: 2800000, guid: {face_tex_guid}, type: 3}}]\n")
                .as_bytes(),
        );
        write_asset("SkyFace.png", face_tex_guid, b"png");
        write_asset(
            "Unreferenced.png",
            "60000000000000000000000000000006",
            b"png",
        );
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            settings.join("EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Main.unity\n    guid: {scene_guid}\n"
            ),
        )
        .unwrap();

        let project = Project::open(&dir).unwrap();
        let asset_db = project.asset_db();
        let discovered = discover_mobile_assets(
            &project,
            &asset_db,
            AssetDiscoveryOptions {
                exclude_builtin_packages: true,
                exclude_samples: true,
                seed_shaders: false,
                seed_streaming_assets: false,
                seed_project_settings: false,
            },
        );
        let reachable = discovered.reachable_files.as_ref().unwrap();
        let assets_canon = project.root.join("Assets");
        assert!(
            reachable.contains(&assets_canon.join("FontAtlas.png")),
            "expected FontAtlas.png referenced from .fontsettings to be reachable (got {reachable:?})"
        );
        assert!(
            reachable.contains(&assets_canon.join("SkyFace.png")),
            "expected SkyFace.png referenced from .cubemap to be reachable (got {reachable:?})"
        );
        assert!(
            !reachable.contains(&assets_canon.join("Unreferenced.png")),
            "control: unreferenced texture must not be marked reachable"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn controller_discovery_includes_reachable_blendtree_and_override_clips_and_excludes_orphans() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_asset_discovery_controller_orphans_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings = dir.join("ProjectSettings");
        let packages = dir.join("Packages");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&packages).unwrap();
        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        let scene_guid = "11000000000000000000000000000001";
        let controller_guid = "22000000000000000000000000000002";
        let override_guid = "33000000000000000000000000000003";
        let reachable_fbx_guid = "44000000000000000000000000000004";
        let override_fbx_guid = "55000000000000000000000000000005";
        let orphan_fbx_guid = "66000000000000000000000000000006";
        let selfref_fbx_guid = "77000000000000000000000000000007";
        let smb_scalar_asset_guid = "88000000000000000000000000000008";

        let write_asset = |rel: &str, guid: &str, body: &[u8]| {
            let p = assets.join(rel);
            fs::write(&p, body).unwrap();
            fs::write(
                PathBuf::from(format!("{}.meta", p.display())),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            )
            .unwrap();
        };

        write_asset(
            "Main.unity",
            scene_guid,
            format!("m_Controller: {{fileID: 22100000, guid: {override_guid}, type: 2}}\n")
                .as_bytes(),
        );
        write_asset(
            "Variant.overrideController",
            override_guid,
            format!(
                concat!(
                    "%YAML 1.1\n",
                    "%TAG !u! tag:unity3d.com,2011:\n",
                    "--- !u!221 &22100000\n",
                    "AnimatorOverrideController:\n",
                    "  m_Controller: {{fileID: 9100000, guid: {controller_guid}, type: 2}}\n",
                    "  m_Clips:\n",
                    "  - m_OriginalClip: {{fileID: 7400000, guid: 99000000000000000000000000000009, type: 3}}\n",
                    "    m_OverrideClip: {{fileID: 7400002, guid: {override_fbx_guid}, type: 3}}\n",
                ),
                controller_guid = controller_guid,
                override_fbx_guid = override_fbx_guid,
            )
            .as_bytes(),
        );
        write_asset(
            "Hero.controller",
            controller_guid,
            format!(
                concat!(
                    "\u{feff}%YAML 1.1\n",
                    "%TAG !u! tag:unity3d.com,2011:\n",
                    "--- !u!91 &9100000\n",
                    "AnimatorController:\n",
                    "  m_Name: Hero\n",
                    "  m_AnimatorLayers:\n",
                    "  - m_Name: Base Layer\n",
                    "    m_StateMachine: {{fileID: 100}}\n",
                    "--- !u!1107 &100\n",
                    "AnimatorStateMachine:\n",
                    "  m_ChildStates:\n",
                    "  - m_State: {{fileID: 101}}\n",
                    "--- !u!1102 &101\n",
                    "AnimatorState:\n",
                    "  m_Name: Move\n",
                    "  m_Motion: {{fileID: 200}}\n",
                    "  m_StateMachineBehaviours:\n",
                    "  - {{fileID: 400}}\n",
                    "--- !u!206 &200\n",
                    "BlendTree:\n",
                    "  m_Name: OuterBT\n",
                    "  m_Childs:\n",
                    "  - m_Motion: {{fileID: 201}}\n",
                    "  - m_Motion: {{fileID: 202, guid: {controller_guid}, type: 2}}\n",
                    "--- !u!206 &201\n",
                    "BlendTree:\n",
                    "  m_Name: InnerBT\n",
                    "  m_Childs:\n",
                    "  - m_Motion: {{fileID: 7400000, guid: {reachable_fbx_guid}, type: 3}}\n",
                    "--- !u!206 &202\n",
                    "BlendTree:\n",
                    "  m_Name: SelfGuidBT\n",
                    "  m_Childs:\n",
                    "  - m_Motion: {{fileID: 7400000, guid: {selfref_fbx_guid}, type: 3}}\n",
                    "--- !u!114 &400\n",
                    "MonoBehaviour:\n",
                    "  m_CustomNote: \"url(project://database/Assets/Extra.asset?guid={smb_scalar_asset_guid})\"\n",
                    "--- !u!206 &999\n",
                    "BlendTree:\n",
                    "  m_Name: OrphanBT\n",
                    "  m_Childs:\n",
                    "  - m_Motion: {{fileID: 7400000, guid: {orphan_fbx_guid}, type: 3}}\n",
                ),
                controller_guid = controller_guid,
                reachable_fbx_guid = reachable_fbx_guid,
                selfref_fbx_guid = selfref_fbx_guid,
                smb_scalar_asset_guid = smb_scalar_asset_guid,
                orphan_fbx_guid = orphan_fbx_guid,
            )
            .as_bytes(),
        );
        write_asset("HeroClips.fbx", reachable_fbx_guid, b"fbx-reachable");
        write_asset("OverrideClips.fbx", override_fbx_guid, b"fbx-override");
        write_asset("SelfRefClips.fbx", selfref_fbx_guid, b"fbx-selfref");
        write_asset("Extra.asset", smb_scalar_asset_guid, b"extra");
        write_asset("OrphanClips.fbx", orphan_fbx_guid, b"fbx-orphan");
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            settings.join("EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Main.unity\n    guid: {scene_guid}\n"
            ),
        )
        .unwrap();

        let project = Project::open(&dir).unwrap();
        let asset_db = project.asset_db();
        let discovered = discover_mobile_assets(
            &project,
            &asset_db,
            AssetDiscoveryOptions {
                exclude_builtin_packages: true,
                exclude_samples: true,
                seed_shaders: false,
                seed_streaming_assets: false,
                seed_project_settings: false,
            },
        );
        let reachable = discovered.reachable_files.as_ref().unwrap();
        let assets_canon = project.root.join("Assets");
        assert!(
            reachable.contains(&assets_canon.join("HeroClips.fbx")),
            "reachable nested BlendTree FBX clip must be discovered"
        );
        assert!(
            reachable.contains(&assets_canon.join("OverrideClips.fbx")),
            "AnimatorOverrideController override FBX clip must be discovered"
        );
        assert!(
            reachable.contains(&assets_canon.join("SelfRefClips.fbx")),
            "self-GUID BlendTree FBX clip must be preserved and discovered"
        );
        assert!(
            reachable.contains(&assets_canon.join("Extra.asset")),
            "scalar-embedded guid= inside reachable StateMachineBehaviour must be discovered"
        );
        assert!(
            !reachable.contains(&assets_canon.join("OrphanClips.fbx")),
            "orphaned BlendTree FBX clip must not be pulled into packed builds"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_override_scenes_and_reachable_large_audio_assets() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_asset_discovery_audio_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings = dir.join("ProjectSettings");
        let packages = dir.join("Packages");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&packages).unwrap();
        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        let scene_guid = "a0000000000000000000000000000001";
        let audio_guid = "b0000000000000000000000000000002";
        let unused_audio_guid = "c0000000000000000000000000000003";

        let write_asset = |rel: &str, guid: &str, body: &[u8]| {
            let p = assets.join(rel);
            fs::write(&p, body).unwrap();
            fs::write(
                PathBuf::from(format!("{}.meta", p.display())),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            )
            .unwrap();
        };

        write_asset(
            "Level.unity",
            scene_guid,
            format!("m_audioClip: {{fileID: 8300000, guid: {audio_guid}, type: 3}}\n").as_bytes(),
        );
        // Exceeds the 512 KiB fallback cap to confirm reachability-pruned builds include large audio.
        let large_wav = vec![0u8; 600 * 1024];
        write_asset("Theme.wav", audio_guid, &large_wav);
        write_asset("Unused.wav", unused_audio_guid, &large_wav);
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            settings.join("EditorBuildSettings.asset"),
            "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes: []\n",
        )
        .unwrap();

        let project = Project::open(&dir).unwrap();
        let asset_db = project.asset_db();
        let overrides = resolve_override_scenes(&project, &["Assets\\Level.unity".to_string()]);
        assert_eq!(overrides.len(), 1);
        assert_eq!(overrides[0].0, "Assets/Level.unity");
        assert_eq!(overrides[0].1, project.root.join("Assets/Level.unity"));

        let discovered = discover_mobile_assets_with_scenes(
            &project,
            &asset_db,
            AssetDiscoveryOptions {
                exclude_builtin_packages: true,
                exclude_samples: true,
                seed_shaders: true,
                seed_streaming_assets: true,
                seed_project_settings: true,
            },
            Some(&overrides),
        );
        let assets_canon = project.root.join("Assets");
        assert!(
            discovered
                .all_reachable_files
                .contains(&assets_canon.join("Theme.wav")),
            "reachable large audio clip must be discovered for mobile packing"
        );
        assert!(
            !discovered
                .all_reachable_files
                .contains(&assets_canon.join("Unused.wav")),
            "control: unreferenced audio clip must not be marked reachable"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_bundle_contents_resources_are_excluded_from_runtime_assets() {
        assert!(has_native_bundle_segment(
            "Assets/Plugins/Mac/Audio.bundle.dSYM/Contents/Resources/DWARF/Audio"
        ));
        assert!(has_native_bundle_segment(
            "Assets/Plugins/iOS/Sdk.xcframework/ios-arm64/Sdk.framework/Resources/Info.plist"
        ));
        assert!(!has_resources_segment(
            "Assets/Plugins/Mac/Audio.bundle.dSYM/Contents/Resources/DWARF/Audio"
        ));
        assert!(!has_resources_segment(
            "Assets/Plugins/Mac/Plugin.bundle/Contents/Resources/icon.png"
        ));
        // Unity AssetBundle / Addressables `.bundle` regular files must remain included.
        assert!(!has_native_bundle_segment(
            "Assets/StreamingAssets/levels.bundle"
        ));
        assert!(!has_native_bundle_segment(
            "Assets/StreamingAssets/aa/Android/group_all.bundle"
        ));
        assert!(!is_excluded_runtime_asset(Path::new(
            "Assets/StreamingAssets/levels.bundle"
        )));
        // Absolute host paths containing `.app`/`.bundle` parent directories outside project.root
        // must not cause `is_excluded_runtime_asset` to drop project assets.
        assert!(!is_excluded_runtime_asset(Path::new(
            "/tmp/my.app/project/Assets/Game/Resources/Hud.prefab"
        )));
        // Control: ordinary Unity Resources folder remains included.
        assert!(!has_native_bundle_segment(
            "Assets/Game/Resources/Hud.prefab"
        ));
        assert!(has_resources_segment("Assets/Game/Resources/Hud.prefab"));
        assert!(!is_excluded_runtime_asset(Path::new(
            "Assets/Game/Resources/Hud.prefab"
        )));
    }

    #[test]
    fn binary_lighting_data_external_guids_are_discovered() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-build-discovery-lighting-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let packages = dir.join("Packages");
        let settings = dir.join("ProjectSettings");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&packages).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        let lighting_src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/baked/Assets/Scenes/Baked/LightingData.asset");
        let lighting_bytes = fs::read(&lighting_src).unwrap();

        let scene_guid = "a1000000000000000000000000000001";
        let lighting_guid = "b1000000000000000000000000000002";
        // External lightmap & reflection cubemap GUIDs stored in baked's binary LightingData.asset.
        let lightmap_guid = "96a7994b4d6074e308ed29be6a522349";
        let sky_refl_guid = "44b272d6c5192f376997a44ae02d8475";
        let unused_tex_guid = "c1000000000000000000000000000003";

        let write_asset = |rel: &str, guid: &str, body: &[u8]| {
            let p = assets.join(rel);
            fs::write(&p, body).unwrap();
            fs::write(
                PathBuf::from(format!("{}.meta", p.display())),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            )
            .unwrap();
        };

        write_asset(
            "Baked.unity",
            scene_guid,
            format!("m_LightingDataAsset: {{fileID: 112000000, guid: {lighting_guid}, type: 2}}\n")
                .as_bytes(),
        );
        write_asset("LightingData.asset", lighting_guid, &lighting_bytes);
        write_asset("Lightmap-0_comp_light.exr", lightmap_guid, b"exr-stub");
        write_asset("ReflectionProbe-0.exr", sky_refl_guid, b"refl-stub");
        write_asset("Unreferenced.exr", unused_tex_guid, b"unused");
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            settings.join("EditorBuildSettings.asset"),
            "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Baked.unity\n    guid: a1000000000000000000000000000001\n",
        )
        .unwrap();

        let project = Project::open(&dir).unwrap();
        let asset_db = project.asset_db();
        let discovered = discover_mobile_assets(
            &project,
            &asset_db,
            AssetDiscoveryOptions {
                exclude_builtin_packages: true,
                exclude_samples: true,
                seed_shaders: true,
                seed_streaming_assets: true,
                seed_project_settings: true,
            },
        );
        let assets_canon = project.root.join("Assets");
        assert!(
            discovered
                .all_reachable_files
                .contains(&assets_canon.join("LightingData.asset")),
            "binary LightingData.asset must be reachable"
        );
        assert!(
            discovered
                .all_reachable_files
                .contains(&assets_canon.join("Lightmap-0_comp_light.exr")),
            "lightmap referenced by binary LightingData.asset externals must be reachable"
        );
        assert!(
            discovered
                .all_reachable_files
                .contains(&assets_canon.join("ReflectionProbe-0.exr")),
            "reflection cubemap referenced by binary LightingData.asset externals must be reachable"
        );
        assert!(
            !discovered
                .all_reachable_files
                .contains(&assets_canon.join("Unreferenced.exr")),
            "control: unreferenced EXR must stay unreachable"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovery_reaches_and_aliases_unbound_package_assets_referenced_by_unity_guid() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-disc-compat-alias-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let pkg_root = dir.join("unbound-store/com.unbound.sample");
        fs::create_dir_all(assets.join("Scenes")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::create_dir_all(pkg_root.join("Materials")).unwrap();

        let unity_mat_guid = "44444444444444444444444444444444";
        let clean_mat_guid = "cccccccccccccccccccccccccccccccc";
        fs::write(
            pkg_root.join("package.json"),
            r#"{"name":"com.unbound.sample","version":"2.0.0"}"#,
        )
        .unwrap();
        fs::write(
            pkg_root.join("Materials/CleanMat.mat"),
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: CleanMat\n",
        )
        .unwrap();
        fs::write(
            pkg_root.join("Materials/CleanMat.mat.meta"),
            format!("fileFormatVersion: 2\nguid: {clean_mat_guid}\nNativeFormatImporter:\n"),
        )
        .unwrap();

        // Scene references the material via the original Unity GUID (not the clean-room GUID).
        fs::write(
            assets.join("Scenes/Main.unity"),
            format!(
                "%YAML 1.1\n--- !u!23 &1\nMeshRenderer:\n  m_Materials:\n  - {{fileID: 2100000, guid: {unity_mat_guid}, type: 2}}\n"
            ),
        )
        .unwrap();
        fs::write(
            assets.join("Scenes/Main.unity.meta"),
            "fileFormatVersion: 2\nguid: 55555555555555555555555555555555\nDefaultImporter:\n",
        )
        .unwrap();

        let mut guid_map = BTreeMap::new();
        guid_map.insert(
            unity_mat_guid.to_string(),
            "Materials/CleanMat.mat".to_string(),
        );
        let version = unbound_compat::UnityVersion::new(6000, 0, 71);
        let project = Project {
            root: dir.clone(),
            assets,
            packages_root: dir.clone(),
            library_redirect: None,
            open_options: unbound_project::OpenOptions::default(),
            version,
            profile: unbound_compat::Profile::for_version(version).unwrap(),
            install: unbound_project::UnityInstall {
                data: dir.join("UnityEditor/Data"),
                version,
            },
            settings: unbound_project::Settings::default(),
            packages: vec![unbound_project::Package {
                name: "com.unbound.sample".into(),
                version: "2.0.0".into(),
                source: unbound_project::PackageSource::Unbound,
                root: pkg_root.clone(),
                testable: false,
                replaces: Some("com.unity.sample".into()),
                replaced_requested_version: Some("2.0.0".into()),
                compat_version: Some("2.0.0".into()),
                compat: Some(unbound_project::UnboundCompat {
                    schema_version: 1,
                    replaces: "com.unity.sample".into(),
                    compat_version: "2.0.0".into(),
                    supported_versions: ">=2.0.0 <3.0.0".into(),
                    virtual_path_alias: true,
                    asmdef_guid_map: BTreeMap::new(),
                    guid_map,
                }),
            }],
            missing_packages: Vec::new(),
            inexact_packages: Vec::new(),
            package_policy: unbound_project::PackagePolicy::default(),
            unreplaced_unity_packages: Vec::new(),
            package_version_upgrades: Vec::new(),
            replaced_package_aliases: BTreeMap::new(),
            package_feature_lock: Default::default(),
        };

        let db = project.asset_db();
        let discovered = discover_mobile_assets(
            &project,
            &db,
            AssetDiscoveryOptions {
                exclude_builtin_packages: true,
                exclude_samples: true,
                seed_shaders: true,
                seed_streaming_assets: true,
                seed_project_settings: true,
            },
        );
        let mat_file = pkg_root.join("Materials/CleanMat.mat");
        let unity_guid_parsed = Guid::parse(unity_mat_guid).unwrap();
        assert_eq!(
            discovered.guid_to_path.get(&unity_guid_parsed),
            Some(&mat_file)
        );
        assert!(
            discovered.all_reachable_files.contains(&mat_file),
            "material in com.unbound.sample referenced by Unity guidMap GUID must be reachable"
        );
        assert_eq!(
            discovered.path_to_alias_guids.get(&mat_file),
            Some(&vec![unity_guid_parsed])
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discover_includes_referenced_editor_data_assets_but_excludes_unreferenced_and_editor_shaders()
     {
        let dir = std::env::temp_dir().join(format!(
            "unbound_asset_discovery_editor_ref_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings = dir.join("ProjectSettings");
        fs::create_dir_all(assets.join("Scenes")).unwrap();
        fs::create_dir_all(assets.join("Editor/DefaultAssets")).unwrap();
        fs::create_dir_all(assets.join("Editor/Baking")).unwrap();
        fs::create_dir_all(assets.join("Editor/Resources")).unwrap();
        fs::create_dir_all(&settings).unwrap();

        let guid_scene = "a0000000000000000000000000000001";
        let guid_editor_sprite = "a0000000000000000000000000000002";
        let guid_editor_shader = "a0000000000000000000000000000003";
        let guid_editor_unreferenced = "a0000000000000000000000000000004";

        let write_asset = |path: &Path, body: &str, guid: &str| {
            fs::write(path, body).unwrap();
            fs::write(
                PathBuf::from(format!("{}.meta", path.display())),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            )
            .unwrap();
        };

        let scene_path = assets.join("Scenes/Main.unity");
        let editor_sprite_path = assets.join("Editor/DefaultAssets/Square.png");
        let editor_shader_path = assets.join("Editor/Baking/Voxelize.shader");
        let editor_unreferenced_path = assets.join("Editor/Resources/UnreferencedIcon.png");

        write_asset(
            &scene_path,
            &format!(
                "%YAML 1.1\n--- !u!212 &1\nSpriteRenderer:\n  m_Sprite: {{fileID: 1, guid: {guid_editor_sprite}, type: 3}}\n  m_Shader: {{fileID: 4800000, guid: {guid_editor_shader}, type: 3}}\n"
            ),
            guid_scene,
        );
        write_asset(&editor_sprite_path, "png-bytes", guid_editor_sprite);
        write_asset(
            &editor_shader_path,
            "Shader \"Hidden/Editor/Voxelize\" {}",
            guid_editor_shader,
        );
        write_asset(
            &editor_unreferenced_path,
            "icon-bytes",
            guid_editor_unreferenced,
        );
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            settings.join("EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {guid_scene}\n"
            ),
        )
        .unwrap();

        let version = unbound_compat::UnityVersion::new(6000, 0, 71);
        let project = Project {
            root: dir.clone(),
            assets,
            packages_root: dir.clone(),
            library_redirect: None,
            open_options: unbound_project::OpenOptions::default(),
            version,
            profile: unbound_compat::Profile::for_version(version).unwrap(),
            install: unbound_project::UnityInstall {
                data: dir.join("UnityEditor/Data"),
                version,
            },
            settings: unbound_project::Settings::default(),
            packages: Vec::new(),
            missing_packages: Vec::new(),
            inexact_packages: Vec::new(),
            package_policy: unbound_project::PackagePolicy::default(),
            unreplaced_unity_packages: Vec::new(),
            package_version_upgrades: Vec::new(),
            replaced_package_aliases: BTreeMap::new(),
            package_feature_lock: Default::default(),
        };

        let db = project.asset_db();
        let discovered = discover_mobile_assets(
            &project,
            &db,
            AssetDiscoveryOptions {
                exclude_builtin_packages: false,
                exclude_samples: true,
                seed_shaders: true,
                seed_streaming_assets: true,
                seed_project_settings: true,
            },
        );
        assert!(
            discovered.all_reachable_files.contains(&editor_sprite_path),
            "scene-referenced non-shader asset under Editor/ (e.g. default 2D Square sprite) must be reachable"
        );
        assert!(
            !discovered.all_reachable_files.contains(&editor_shader_path),
            "Editor/ shader assets must not be pulled into player builds"
        );
        assert!(
            !discovered.shader_files.contains(&editor_shader_path),
            "Editor/ shaders must not be auto-seeded for precompilation"
        );
        assert!(
            !discovered
                .all_reachable_files
                .contains(&editor_unreferenced_path),
            "unreferenced Editor/Resources/ assets must never be auto-seeded"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn editor_special_folders_hidden_tilde_and_plugin_binaries_excluded_while_streaming_preserved()
    {
        assert!(has_editor_segment(
            "Assets/Editor Default Resources/Skin.guiskin"
        ));
        assert!(has_editor_segment("Assets/Gizmos/LightIcon.png"));
        assert!(has_editor_segment("Gizmos/LightIcon.png"));
        assert!(has_editor_segment("Editor Default Resources/Skin.guiskin"));
        assert!(!has_editor_segment("Assets/Resources/Hud.png"));
        assert!(!has_editor_segment("Assets/Editorials/Banner.png"));
        // Controls: `Gizmos` and `Editor Default Resources` are only editor-only at `Assets/` root.
        assert!(!has_editor_segment("Assets/Resources/Gizmos/Gear.prefab"));
        assert!(!has_editor_segment("Assets/Shaders/Gizmos/Outline.shader"));
        assert!(!has_editor_segment("Packages/com.foo/Gizmos/Icon.png"));
        assert!(!has_editor_segment(
            "Assets/Sub/Editor Default Resources/RuntimeAsset.asset"
        ));

        assert!(has_test_segment("Assets/Plugins/Extras~/Demo.png", false));
        assert!(has_test_segment(
            "Packages/com.foo/Documentation~/img.png",
            false
        ));
        assert!(!has_test_segment("Assets/Data/backup~", false));
        assert!(!has_test_segment("Assets/Scenes/Main.unity", true));

        for excluded in [
            "Assets/Plugins/Helper.dll",
            "Assets/Plugins/Helper.pdb",
            "Assets/Plugins/macOS/libfoo.dylib",
            "Assets/Plugins/iOS/libfoo.a",
            "Assets/Plugins/iOS/Bridge.mm",
            "Assets/Plugins/iOS/Bridge.h",
            "Assets/Plugins/Native/core.cpp",
            "Assets/Packages/Backup.unitypackage",
            "Assets/.DS_Store",
            "Assets/Textures/Thumbs.db",
        ] {
            assert!(
                is_excluded_runtime_asset(Path::new(excluded)),
                "expected {excluded} to be excluded from runtime assets"
            );
        }
        for kept in [
            "Assets/Models/Hero.obj",
            "Assets/Textures/Albedo.png",
            "Assets/Resources/Config.json",
            "Assets/Data/Table.asset",
            "Assets/Materials/Lit.mat",
            "Assets/StreamingAssets/levels.bundle",
        ] {
            assert!(
                !is_excluded_runtime_asset(Path::new(kept)),
                "control: {kept} must remain a valid runtime asset"
            );
        }

        let dir = std::env::temp_dir().join(format!(
            "unbound_asset_discovery_other_prune_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings = dir.join("ProjectSettings");
        fs::create_dir_all(assets.join("Scenes")).unwrap();
        fs::create_dir_all(assets.join("Editor Default Resources/Resources")).unwrap();
        fs::create_dir_all(assets.join("Gizmos/Resources")).unwrap();
        fs::create_dir_all(assets.join("Extras~/Resources")).unwrap();
        fs::create_dir_all(assets.join("Plugins/iOS/Resources")).unwrap();
        fs::create_dir_all(assets.join("Resources")).unwrap();
        fs::create_dir_all(assets.join("StreamingAssets")).unwrap();
        fs::create_dir_all(assets.join("Models")).unwrap();
        fs::create_dir_all(&settings).unwrap();

        let write_asset = |rel: &str, body: &str, guid: &str| {
            let p = assets.join(rel);
            fs::write(&p, body).unwrap();
            fs::write(
                PathBuf::from(format!("{}.meta", p.display())),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            )
            .unwrap();
            p
        };

        let scene_guid = "b0000000000000000000000000000001";
        let obj_guid = "b0000000000000000000000000000002";
        let _scene = write_asset(
            "Scenes/Main.unity",
            &format!(
                "%YAML 1.1\n--- !u!33 &1\nMeshFilter:\n  m_Mesh: {{fileID: 1, guid: {obj_guid}, type: 3}}\n"
            ),
            scene_guid,
        );
        let model_obj = write_asset("Models/Prop.obj", "v 0 0 0\n", obj_guid);
        let edr_file = write_asset(
            "Editor Default Resources/Resources/Theme.png",
            "png",
            "b0000000000000000000000000000003",
        );
        let gizmo_file = write_asset(
            "Gizmos/Resources/Icon.png",
            "png",
            "b0000000000000000000000000000004",
        );
        let tilde_file = write_asset(
            "Extras~/Resources/Hidden.png",
            "png",
            "b0000000000000000000000000000005",
        );
        let plugin_mm = write_asset(
            "Plugins/iOS/Resources/Bridge.mm",
            "int x;",
            "b0000000000000000000000000000006",
        );
        let plugin_dll = write_asset(
            "Resources/Plugin.dll",
            "mz",
            "b0000000000000000000000000000007",
        );
        let ds_store = assets.join("Resources/.DS_Store");
        fs::write(&ds_store, b"junk").unwrap();
        let res_json = write_asset(
            "Resources/Config.json",
            "{}",
            "b0000000000000000000000000000008",
        );
        let sa_dll = assets.join("StreamingAssets/raw.dll");
        fs::write(&sa_dll, b"raw-bytes").unwrap();
        let sa_ds = assets.join("StreamingAssets/.DS_Store");
        fs::write(&sa_ds, b"junk").unwrap();

        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            settings.join("EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {scene_guid}\n"
            ),
        )
        .unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::write(dir.join("Packages/manifest.json"), "{}\n").unwrap();

        let project = Project::open_with_options(
            &dir,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let db = project.asset_db();
        let discovered = discover_mobile_assets(
            &project,
            &db,
            AssetDiscoveryOptions {
                exclude_builtin_packages: true,
                exclude_samples: true,
                seed_shaders: true,
                seed_streaming_assets: true,
                seed_project_settings: true,
            },
        );
        let files = &discovered.all_reachable_files;
        let assets_canon = project.root.join("Assets");
        let _ = (
            edr_file, gizmo_file, tilde_file, plugin_mm, plugin_dll, ds_store, sa_ds, model_obj,
            res_json, sa_dll,
        );
        assert!(
            !files.contains(&assets_canon.join("Editor Default Resources/Resources/Theme.png")),
            "Editor Default Resources must be excluded"
        );
        assert!(
            !files.contains(&assets_canon.join("Gizmos/Resources/Icon.png")),
            "Gizmos must be excluded"
        );
        assert!(
            !files.contains(&assets_canon.join("Extras~/Resources/Hidden.png")),
            "hidden *~ folder must be excluded"
        );
        assert!(
            !files.contains(&assets_canon.join("Plugins/iOS/Resources/Bridge.mm")),
            "native .mm plugin source must be excluded"
        );
        assert!(
            !files.contains(&assets_canon.join("Resources/Plugin.dll")),
            "managed .dll in Resources must be excluded"
        );
        assert!(
            !files.contains(&assets_canon.join("Resources/.DS_Store")),
            ".DS_Store must be excluded"
        );
        assert!(
            !files.contains(&assets_canon.join("StreamingAssets/.DS_Store")),
            ".DS_Store inside StreamingAssets must be excluded"
        );
        assert!(
            files.contains(&assets_canon.join("Models/Prop.obj")),
            "control: reachable .obj model must be kept"
        );
        assert!(
            files.contains(&assets_canon.join("Resources/Config.json")),
            "control: Resources/Config.json must be kept"
        );
        assert!(
            files.contains(&assets_canon.join("StreamingAssets/raw.dll")),
            "control: raw payload inside StreamingAssets must be preserved"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_guid_references_edge_cases_and_33_hex_rejection() {
        let input = b"\
            too_short: {guid: 0123456789abcdef0123456789abcde}\n\
            too_long: {guid: 0123456789abcdef0123456789abcdef0}\n\
            nested: guid: guid: 11111111111111111111111111111111\n\
            tabs_nl: guid:\t\n  AABBCCDDEEFF00112233445566778899\n\
            uxml: url(\"x?guid=22222222222222222222222222222222&type=3\")\n\
            eof_exact: guid: 33333333333333333333333333333333";
        let mut out = Vec::new();
        scan_guid_references(input, &mut out);
        let hexes: Vec<String> = out.iter().map(ToString::to_string).collect();
        assert_eq!(
            hexes,
            vec![
                "11111111111111111111111111111111",
                "aabbccddeeff00112233445566778899",
                "22222222222222222222222222222222",
                "33333333333333333333333333333333",
            ]
        );

        // Short tail after `guid:` must not panic or match.
        let mut short_out = Vec::new();
        scan_guid_references(b"guid: abcdef", &mut short_out);
        assert!(short_out.is_empty());
    }

    #[test]
    fn discovery_handles_cycles_importer_meta_remaps_and_determinism() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_asset_discovery_cycles_meta_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings = dir.join("ProjectSettings");
        let packages = dir.join("Packages");
        for sub in [
            "Scenes",
            "Prefabs",
            "Models",
            "Materials",
            "Textures",
            "Audio",
            "StreamingAssets",
            "Samples~/Demo",
            "Documentation~/Images",
            "Editor/Tools",
        ] {
            fs::create_dir_all(assets.join(sub)).unwrap();
        }
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&packages).unwrap();
        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        let g_scene = "11000000000000000000000000000001";
        let g_prefab_a = "11000000000000000000000000000002";
        let g_prefab_b = "11000000000000000000000000000003";
        let g_model = "11000000000000000000000000000004";
        let g_remap_mat = "11000000000000000000000000000005";
        let g_sprite_tex = "11000000000000000000000000000006";
        let g_secondary_tex = "11000000000000000000000000000007";
        let g_audio = "11000000000000000000000000000008";
        let g_unused_tex = "11000000000000000000000000000009";
        let g_sample_tex = "1100000000000000000000000000000a";
        let g_doc_tex = "1100000000000000000000000000000b";

        let write_with_meta = |rel: &str, body: &[u8], meta: &str| {
            let p = assets.join(rel);
            fs::write(&p, body).unwrap();
            fs::write(PathBuf::from(format!("{}.meta", p.display())), meta).unwrap();
        };

        // Scene -> PrefabA <-> PrefabB (cycle) -> Model (ModelImporter .meta remaps Material ->
        // Texture with TextureImporter secondarySpriteTextures -> SecondaryTex) + AudioClip.
        write_with_meta(
            "Scenes/Main.unity",
            format!("m_Prefab: {{guid: {g_prefab_a}}}\nm_Audio: {{guid: {g_audio}}}\n").as_bytes(),
            &format!("fileFormatVersion: 2\nguid: {g_scene}\nDefaultImporter:\n"),
        );
        write_with_meta(
            "Prefabs/A.prefab",
            format!("m_Other: {{guid: {g_prefab_b}}}\nm_Model: {{guid: {g_model}}}\n").as_bytes(),
            &format!("fileFormatVersion: 2\nguid: {g_prefab_a}\nPrefabImporter:\n"),
        );
        write_with_meta(
            "Prefabs/B.prefab",
            format!("m_Back: {{guid: {g_prefab_a}}}\n").as_bytes(),
            &format!("fileFormatVersion: 2\nguid: {g_prefab_b}\nPrefabImporter:\n"),
        );
        write_with_meta(
            "Models/Hero.obj",
            b"v 0 0 0\n",
            &format!(
                "fileFormatVersion: 2\nguid: {g_model}\nModelImporter:\n  externalObjects:\n  - first: {{type: Material}}\n    second: {{fileID: 2100000, guid: {g_remap_mat}, type: 2}}\n"
            ),
        );
        write_with_meta(
            "Materials/Remapped.mat",
            format!("m_Texture: {{fileID: 2800000, guid: {g_sprite_tex}, type: 3}}\n").as_bytes(),
            &format!("fileFormatVersion: 2\nguid: {g_remap_mat}\nNativeFormatImporter:\n"),
        );
        write_with_meta(
            "Textures/Sprite.png",
            b"png",
            &format!(
                "fileFormatVersion: 2\nguid: {g_sprite_tex}\nTextureImporter:\n  secondarySpriteTextures:\n  - texture: {{fileID: 2800000, guid: {g_secondary_tex}, type: 3}}\n"
            ),
        );
        write_with_meta(
            "Textures/SpriteNormal.png",
            b"png",
            &format!("fileFormatVersion: 2\nguid: {g_secondary_tex}\nTextureImporter:\n"),
        );
        write_with_meta(
            "Audio/Click.wav",
            b"wav",
            &format!("fileFormatVersion: 2\nguid: {g_audio}\nAudioImporter:\n"),
        );
        write_with_meta(
            "Textures/Unused.png",
            b"png",
            &format!("fileFormatVersion: 2\nguid: {g_unused_tex}\nTextureImporter:\n"),
        );
        write_with_meta(
            "Samples~/Demo/Sample.png",
            b"png",
            &format!("fileFormatVersion: 2\nguid: {g_sample_tex}\nTextureImporter:\n"),
        );
        write_with_meta(
            "Documentation~/Images/Doc.png",
            b"png",
            &format!("fileFormatVersion: 2\nguid: {g_doc_tex}\nTextureImporter:\n"),
        );
        // .meta-less StreamingAssets payload AND .meta-bearing StreamingAssets/Editor/ payload
        // must both be discovered and seeded verbatim.
        fs::write(assets.join("StreamingAssets/manifest.bin"), b"raw").unwrap();
        fs::create_dir_all(assets.join("StreamingAssets/Editor")).unwrap();
        write_with_meta(
            "StreamingAssets/Editor/data.json",
            b"{\"ok\":true}",
            "fileFormatVersion: 2\nguid: 1100000000000000000000000000000c\nDefaultImporter:\n",
        );
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            settings.join("EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {g_scene}\n"
            ),
        )
        .unwrap();

        let project = Project::open_with_options(
            &dir,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let db = project.asset_db();
        let opts = AssetDiscoveryOptions {
            exclude_builtin_packages: true,
            exclude_samples: true,
            seed_shaders: true,
            seed_streaming_assets: true,
            seed_project_settings: true,
        };

        let first = discover_mobile_assets(&project, &db, opts);
        let assets_canon = project.root.join("Assets");
        for must_have in [
            "Scenes/Main.unity",
            "Prefabs/A.prefab",
            "Prefabs/B.prefab",
            "Models/Hero.obj",
            "Materials/Remapped.mat",
            "Textures/Sprite.png",
            "Textures/SpriteNormal.png",
            "Audio/Click.wav",
            "StreamingAssets/manifest.bin",
            "StreamingAssets/Editor/data.json",
        ] {
            assert!(
                first
                    .all_reachable_files
                    .contains(&assets_canon.join(must_have)),
                "expected {must_have} to be reachable"
            );
        }
        for must_exclude in [
            "Textures/Unused.png",
            "Samples~/Demo/Sample.png",
            "Documentation~/Images/Doc.png",
        ] {
            assert!(
                !first
                    .all_reachable_files
                    .contains(&assets_canon.join(must_exclude)),
                "expected {must_exclude} to remain unreachable/excluded"
            );
        }

        // Determinism check across repeated runs.
        for _ in 0..3 {
            let next = discover_mobile_assets(&project, &db, opts);
            assert_eq!(first.all_reachable_files, next.all_reachable_files);
            assert_eq!(first.reachable_guids, next.reachable_guids);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prefab_and_native_format_importer_external_objects_remaps_are_discovered() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_asset_discovery_prefab_ext_remap_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings = dir.join("ProjectSettings");
        let packages = dir.join("Packages");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&packages).unwrap();
        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        let g_scene = "22000000000000000000000000000001";
        let g_prefab = "22000000000000000000000000000002";
        let g_remap_mat = "22000000000000000000000000000003";
        let g_remap_tex = "22000000000000000000000000000004";
        let g_unused_tex = "22000000000000000000000000000005";

        let write_with_meta = |rel: &str, body: &[u8], meta: &str| {
            let p = assets.join(rel);
            fs::write(&p, body).unwrap();
            fs::write(PathBuf::from(format!("{}.meta", p.display())), meta).unwrap();
        };

        write_with_meta(
            "Main.unity",
            format!("m_Prefab: {{guid: {g_prefab}}}\n").as_bytes(),
            &format!("fileFormatVersion: 2\nguid: {g_scene}\nDefaultImporter:\n"),
        );
        // PrefabImporter with non-empty externalObjects remap (e.g. AssetImporter.AddRemap)
        // referencing a Material whose NativeFormatImporter .meta also carries an externalObjects
        // remap to a Texture.
        write_with_meta(
            "Unit.prefab",
            b"%YAML 1.1\n--- !u!1 &1\nGameObject: {}\n",
            &format!(
                "fileFormatVersion: 2\nguid: {g_prefab}\nPrefabImporter:\n  externalObjects:\n  - first: {{type: Material}}\n    second: {{fileID: 2100000, guid: {g_remap_mat}, type: 2}}\n"
            ),
        );
        write_with_meta(
            "Remapped.mat",
            b"%YAML 1.1\n--- !u!21 &2100000\nMaterial: {}\n",
            &format!(
                "fileFormatVersion: 2\nguid: {g_remap_mat}\nNativeFormatImporter:\n  externalObjects:\n  - first: {{type: Texture2D}}\n    second: {{fileID: 2800000, guid: {g_remap_tex}, type: 3}}\n"
            ),
        );
        write_with_meta(
            "RemappedTex.png",
            b"png",
            &format!(
                "fileFormatVersion: 2\nguid: {g_remap_tex}\nTextureImporter:\n  externalObjects: {{}}\n"
            ),
        );
        write_with_meta(
            "Unused.png",
            b"png",
            &format!(
                "fileFormatVersion: 2\nguid: {g_unused_tex}\nTextureImporter:\n  externalObjects: {{}}\n"
            ),
        );
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            settings.join("EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Main.unity\n    guid: {g_scene}\n"
            ),
        )
        .unwrap();

        let project = Project::open_with_options(
            &dir,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let db = project.asset_db();
        let discovered = discover_mobile_assets(
            &project,
            &db,
            AssetDiscoveryOptions {
                exclude_builtin_packages: true,
                exclude_samples: true,
                seed_shaders: true,
                seed_streaming_assets: true,
                seed_project_settings: true,
            },
        );
        let assets_canon = project.root.join("Assets");
        assert!(
            discovered
                .all_reachable_files
                .contains(&assets_canon.join("Remapped.mat")),
            "PrefabImporter externalObjects remap target must be discovered"
        );
        assert!(
            discovered
                .all_reachable_files
                .contains(&assets_canon.join("RemappedTex.png")),
            "NativeFormatImporter externalObjects remap target must be discovered"
        );
        assert!(
            !discovered
                .all_reachable_files
                .contains(&assets_canon.join("Unused.png")),
            "control: unreferenced texture must remain pruned"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
