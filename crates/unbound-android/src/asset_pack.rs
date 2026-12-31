//! Runtime reader for packed project data inside APK `assets/unbound/`.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Manifest written by `unbound build android` to `assets/unbound/manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AndroidPackManifest {
    pub format_version: u32,
    /// Unique build stamp so reinstalled APKs refresh extracted runtime payloads cleanly.
    #[serde(default)]
    pub build_id: String,
    pub product_name: String,
    pub company_name: String,
    #[serde(default)]
    pub cloud_project_id: String,
    pub package_name: String,
    pub version_name: String,
    pub version_code: i32,
    pub unity_version: String,
    /// Preferred graphics APIs (`"Vulkan"`, `"OpenGLES3"`).
    pub graphics_apis: Vec<String>,
    /// `PlayerSettings.use32BitDisplayBuffer` (default `true`): selects 32-bit `RGBA8888` vs
    /// 16-bit `RGB565` display buffer on Android OpenGL ES 3.
    #[serde(default = "default_true")]
    pub use_32_bit_display_buffer: bool,
    /// Initial camera clear color `[r, g, b, a]` extracted from the startup scene.
    pub clear_color: [f32; 4],
    /// Packed build scenes relative to `assets/unbound/`.
    pub scenes: Vec<PackedSceneEntry>,
    /// CoreCLR runtime + trimmed BCL + `UnityEngine.CoreModule.dll` + `Unbound.AndroidHost.dll`
    /// paths relative to `assets/unbound/`.
    #[serde(default)]
    pub managed_assemblies: Vec<String>,
    /// Unity module facade DLL paths relative to `assets/unbound/`.
    #[serde(default)]
    pub managed_facades: Vec<String>,
    /// Compiled game & managed-plugin assemblies with script GUID metadata.
    #[serde(default)]
    pub game_assemblies: Vec<PackedAssemblyEntry>,
    /// Native plugin library names (e.g. `libmyplugin.so`) packaged in `lib/<abi>/`.
    pub native_plugins: Vec<String>,
    /// Native plugin library names marked `isPreloaded: 1` in `PluginImporter` `.meta`.
    #[serde(default)]
    pub preloaded_plugins: Vec<String>,
    /// Packed asset paths relative to `assets/unbound/`.
    pub assets: Vec<String>,
    /// Asset metadata index (`guid`, Unity path, pack path, kind) for Android `asset-info` and
    /// `Resources.Load` (`resources-find`).
    #[serde(default)]
    pub asset_index: Vec<PackedAssetEntry>,
    /// `PlayerSettings.preloadedAssets` (`guid`, `file_id`) loaded before the first scene starts.
    #[serde(default)]
    pub preloaded_assets: Vec<PackedPreloadedAsset>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub layers: Vec<String>,
    #[serde(default)]
    pub sorting_layers: Vec<PackedSortingLayer>,
    #[serde(default = "default_fixed_delta_time")]
    pub fixed_delta_time: f32,
    #[serde(default = "default_maximum_delta_time")]
    pub maximum_delta_time: f32,
    #[serde(default = "default_time_scale")]
    pub time_scale: f32,
    #[serde(default)]
    pub color_space: i32,
    #[serde(default)]
    pub transparency_sort_mode: i32,
    #[serde(default = "default_transparency_sort_axis")]
    pub transparency_sort_axis: [f32; 3],
    /// Resolved `TierSettings.hdr` (`useHDR`) for Android `Tier1..Tier3` (defaults to `false` on
    /// Android unless overridden in `GraphicsSettings.asset` `m_TierSettings`).
    #[serde(default)]
    pub tier_use_hdr: [bool; 3],
    /// Built-in platform shader defines resolved for the Android build target (e.g.
    /// `SHADER_API_MOBILE`, `UNITY_NO_DXT5nm`, `UNITY_NO_SCREENSPACE_SHADOWS`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shader_defines: Vec<String>,
    /// Compact ShaderLab pass/queue headers keyed by declared shader name (matching iOS `resources.json`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shader_headers: BTreeMap<String, String>,
    /// True when `runtime_initializers` was pre-baked at build time from ECMA-335 metadata.
    #[serde(default)]
    pub has_runtime_initializer_manifest: bool,
    /// Pre-baked `[RuntimeInitializeOnLoadMethod]` candidates across staged game/plugin DLLs.
    #[serde(default)]
    pub runtime_initializers: Vec<PackedRuntimeInitializer>,
    /// PlayerSettings `activeInputHandler` (0 = InputManager, 1 = InputSystem, 2 = Both).
    #[serde(default)]
    pub active_input_handler: i32,
    /// `PlayerSettings.resolutionScalingMode` (0 = Disabled, 1 = FixedDPI).
    #[serde(default)]
    pub resolution_scaling_mode: i32,
    /// `PlayerSettings.targetPixelDensity` (default `30.0`) used when `resolution_scaling_mode == 1`.
    #[serde(default = "default_target_pixel_density")]
    pub target_pixel_density: f32,
    /// `QualitySettings.resolutionScalingFixedDPIFactor` (default `1.0`) for Android's default tier.
    #[serde(default = "default_one_f32")]
    pub resolution_scaling_fixed_dpi_factor: f32,
}

fn default_true() -> bool {
    true
}
fn default_target_pixel_density() -> f32 {
    30.0
}
fn default_one_f32() -> f32 {
    1.0
}
fn default_fixed_delta_time() -> f32 {
    0.02
}
fn default_maximum_delta_time() -> f32 {
    0.33333334
}
fn default_time_scale() -> f32 {
    1.0
}
fn default_transparency_sort_axis() -> [f32; 3] {
    [0.0, 0.0, 1.0]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedSortingLayer {
    pub name: String,
    pub id: i32,
    #[serde(default)]
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedPreloadedAsset {
    pub guid: String,
    pub file_id: i64,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

pub use unbound_bundle::audio_meta::PackedAudioMeta;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PackedAssetEntry {
    pub guid: String,
    pub unity_path: String,
    pub pack_path: String,
    pub kind: String,
    /// Precomputed main YAML/model/prefab fileID so startup never opens every packed asset to scan headers.
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub main_file_id: i64,
    /// Optional root GameObject `m_Name` for `"prefab"` assets when it differs from the file stem,
    /// allowing deferred prefab root stubs to report exact `GameObject.name` without hydrating.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_name: Option<String>,
    /// Declared `Shader "<name>"` (or `Shader Graphs/<stem>`) for `"shader"` assets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shader_name: Option<String>,
    /// Optional pre-parsed `TextureImporter` metadata & sprites for `"texture"` assets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<PackedTextureMeta>,
    /// Optional build-time `AudioImporter` metadata for `"audio"` assets so runtime imports do not
    /// open or probe audio files on the main thread and honor Unity load/compression settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<PackedAudioMeta>,
}

/// Compact `TextureImporter` settings packed into `manifest.json` so Android does not need to
/// extract `.meta` files at runtime to load textures and sliced sprites.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedSecondaryTexture {
    pub name: String,
    pub guid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PackedTextureMeta {
    pub srgb: bool,
    pub filter_mode: i32,
    pub wrap_u: i32,
    pub wrap_v: i32,
    pub wrap_w: i32,
    pub aniso_level: i32,
    pub readable: bool,
    #[serde(default)]
    pub alpha_is_transparency: bool,
    #[serde(default)]
    pub is_cubemap: bool,
    #[serde(default)]
    pub mipmaps: bool,
    #[serde(default)]
    pub usage_mode: i32,
    #[serde(default)]
    pub ignore_mipmap_limit: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sprites: Vec<PackedSpriteMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secondary_textures: Vec<PackedSecondaryTexture>,
}

/// Compact sprite slice metadata matching `AssetImporters.SpriteJson`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PackedSpriteMeta {
    pub file_id: i64,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sprite_id: String,
    pub rect: [f32; 4],
    pub pivot: [f32; 2],
    pub border: [f32; 4],
    pub pixels_per_unit: f32,
    pub mesh_type: i32,
    #[serde(default)]
    pub polygon: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedSceneEntry {
    pub build_index: usize,
    pub unity_path: String,
    pub pack_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedRuntimeInitializer {
    pub assembly_name: String,
    pub type_full_name: String,
    pub method_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedPluginScript {
    pub file_id: i64,
    pub type_full_name: String,
    #[serde(default)]
    pub is_script_class: bool,
    #[serde(default)]
    pub is_plugin_asset: bool,
    #[serde(default)]
    pub is_nested: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedAssemblyEntry {
    pub name: String,
    pub pack_path: String,
    #[serde(default)]
    pub plugin_guid: Option<String>,
    #[serde(default)]
    pub scripts: Vec<PackedScriptEntry>,
    #[serde(default)]
    pub identity_name: Option<String>,
    #[serde(default)]
    pub identity_version: Option<String>,
    #[serde(default)]
    pub is_reference_assembly: bool,
    #[serde(default)]
    pub has_prebaked_plugin_scripts: bool,
    #[serde(default)]
    pub plugin_scripts: Vec<PackedPluginScript>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedScriptEntry {
    pub file_name: String,
    #[serde(default)]
    pub class_name: Option<String>,
    pub guid: String,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub execution_order: i32,
}

impl Default for AndroidPackManifest {
    fn default() -> Self {
        Self {
            format_version: 5,
            build_id: String::new(),
            product_name: "UnboundPlayer".to_string(),
            company_name: "DefaultCompany".to_string(),
            cloud_project_id: String::new(),
            package_name: "com.unbound.player".to_string(),
            version_name: "1.0".to_string(),
            version_code: 1,
            unity_version: unbound_compat::DEFAULT_RELEASE.to_string(),
            graphics_apis: vec!["Vulkan".to_string(), "OpenGLES3".to_string()],
            use_32_bit_display_buffer: true,
            // Unity's default Camera background color (0.192, 0.302, 0.475, 0.0).
            clear_color: [0.19215687, 0.3019608, 0.4745098, 1.0],
            scenes: Vec::new(),
            managed_assemblies: Vec::new(),
            managed_facades: Vec::new(),
            game_assemblies: Vec::new(),
            native_plugins: Vec::new(),
            preloaded_plugins: Vec::new(),
            assets: Vec::new(),
            asset_index: Vec::new(),
            preloaded_assets: Vec::new(),
            tags: Vec::new(),
            layers: Vec::new(),
            sorting_layers: Vec::new(),
            fixed_delta_time: default_fixed_delta_time(),
            maximum_delta_time: default_maximum_delta_time(),
            time_scale: default_time_scale(),
            color_space: 0,
            transparency_sort_mode: 0,
            transparency_sort_axis: default_transparency_sort_axis(),
            tier_use_hdr: [false; 3],
            shader_defines: Vec::new(),
            shader_headers: BTreeMap::new(),
            has_runtime_initializer_manifest: false,
            runtime_initializers: Vec::new(),
            active_input_handler: 0,
            resolution_scaling_mode: 0,
            target_pixel_density: default_target_pixel_density(),
            resolution_scaling_fixed_dpi_factor: default_one_f32(),
        }
    }
}

impl AndroidPackManifest {
    pub fn from_json_bytes(bytes: &[u8]) -> anyhow::Result<Self> {
        let manifest: Self = serde_json::from_slice(bytes)?;
        Ok(manifest)
    }

    pub fn from_file(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::from_json_bytes(&bytes)
    }

    /// Releases boot-only manifest tables (`asset_index`, `assets`, `scenes`, `game_assemblies`,
    /// `shader_headers`, `runtime_initializers`, etc.) after `AndroidManagedHost::start` has
    /// transferred them into the runtime tables and boot config, while keeping lightweight fields
    /// needed across Activity resumes (`build_id`, `product_name`, `package_name`, `unity_version`,
    /// `graphics_apis`, `use_32_bit_display_buffer`, `native_plugins`, `preloaded_plugins`).
    pub fn trim_after_boot(&mut self) {
        self.scenes = Vec::new();
        self.managed_assemblies = Vec::new();
        self.managed_facades = Vec::new();
        self.game_assemblies = Vec::new();
        self.assets = Vec::new();
        self.asset_index = Vec::new();
        self.preloaded_assets = Vec::new();
        self.tags = Vec::new();
        self.layers = Vec::new();
        self.sorting_layers = Vec::new();
        self.shader_defines = Vec::new();
        self.shader_headers = BTreeMap::new();
        self.runtime_initializers = Vec::new();
    }
}

pub use unbound_bundle::streaming_assets::streaming_assets_apk_root_rel;

/// Returns the ordered list of APK `assets/`-relative keys to try when reading or extracting a
/// manifest `pack_path` via Android's `AAssetManager`.
///
/// Non-colliding `StreamingAssets` entries try Unity's APK root `"<rel>"` first and fall back to
/// `"unbound/<pack_path>"` for backwards compatibility with older APKs. All other paths (including
/// `unbound/`-colliding `StreamingAssets` entries) resolve solely under `"unbound/<pack_path>"`.
pub fn apk_asset_keys_for_pack_path(pack_path: &str) -> Vec<String> {
    let mut keys = Vec::with_capacity(2);
    if let Some(root_rel) = streaming_assets_apk_root_rel(pack_path) {
        keys.push(root_rel);
    }
    keys.push(format!("unbound/{pack_path}"));
    keys
}

/// Reads a file from APK `assets/` using Android's `AAssetManager`.
#[cfg(target_os = "android")]
pub fn read_android_asset(
    app: &winit::platform::android::activity::AndroidApp,
    asset_path: &str,
) -> Option<Vec<u8>> {
    use std::ffi::CString;
    let c_path = CString::new(asset_path).ok()?;
    let mut asset = app.asset_manager().open(&c_path)?;
    asset.buffer().ok().map(|slice| slice.to_vec())
}

/// Reads a manifest `pack_path` from APK `assets/`, trying APK root `"<rel>"` first for
/// non-colliding `StreamingAssets` entries and falling back to `"unbound/{pack_path}"`.
#[cfg(target_os = "android")]
pub fn read_packed_android_asset(
    app: &winit::platform::android::activity::AndroidApp,
    pack_path: &str,
) -> Option<Vec<u8>> {
    if let Some(root_rel) = streaming_assets_apk_root_rel(pack_path)
        && let Some(bytes) = read_android_asset(app, &root_rel)
    {
        return Some(bytes);
    }
    let legacy_key = format!("unbound/{pack_path}");
    read_android_asset(app, &legacy_key)
}

/// Streams a manifest `pack_path` from APK `assets/` to `dst`, trying APK root `"<rel>"` first
/// for non-colliding `StreamingAssets` entries and falling back to `"unbound/{pack_path}"`.
#[cfg(target_os = "android")]
pub fn extract_packed_android_asset_to_file(
    app: &winit::platform::android::activity::AndroidApp,
    pack_path: &str,
    dst: &Path,
) -> anyhow::Result<bool> {
    if let Some(root_rel) = streaming_assets_apk_root_rel(pack_path)
        && extract_android_asset_to_file(app, &root_rel, dst)?
    {
        return Ok(true);
    }
    let legacy_key = format!("unbound/{pack_path}");
    extract_android_asset_to_file(app, &legacy_key, dst)
}

/// Directly extracts a manifest `pack_path` from APK `assets/` to `dst` during initial bulk
/// unpacking, trying APK root `"<rel>"` first for non-colliding `StreamingAssets` entries and
/// falling back to `"unbound/{pack_path}"`.
#[cfg(target_os = "android")]
pub fn extract_packed_android_asset_direct(
    app: &winit::platform::android::activity::AndroidApp,
    pack_path: &str,
    dst: &Path,
) -> anyhow::Result<bool> {
    if let Some(root_rel) = streaming_assets_apk_root_rel(pack_path)
        && extract_android_asset_direct(app, &root_rel, dst)?
    {
        return Ok(true);
    }
    let legacy_key = format!("unbound/{pack_path}");
    extract_android_asset_direct(app, &legacy_key, dst)
}

/// Opens a `Stored` manifest `pack_path` directly from APK `assets/` via
/// `AAsset_openFileDescriptor64`, trying APK root `"<rel>"` first for non-colliding
/// `StreamingAssets` entries and falling back to `"unbound/{pack_path}"`.
/// Returns `Some((file, offset, length))` for zero-copy `pread` access when the APK entry is
/// uncompressed (`Stored`), or `None` if absent or compressed.
#[cfg(target_os = "android")]
pub fn open_packed_android_asset_fd(
    app: &winit::platform::android::activity::AndroidApp,
    pack_path: &str,
) -> Option<(std::fs::File, u64, u64)> {
    use std::ffi::CString;
    let try_open = |asset_path: &str| -> Option<(std::fs::File, u64, u64)> {
        let c_path = CString::new(asset_path).ok()?;
        let asset = app.asset_manager().open(&c_path)?;
        let opened = asset.open_file_descriptor().ok()?;
        let offset = u64::try_from(opened.offset).ok()?;
        let size = u64::try_from(opened.size).ok()?;
        Some((std::fs::File::from(opened.fd), offset, size))
    };
    if let Some(root_rel) = streaming_assets_apk_root_rel(pack_path)
        && let Some(fd_slice) = try_open(&root_rel)
    {
        return Some(fd_slice);
    }
    let legacy_key = format!("unbound/{pack_path}");
    try_open(&legacy_key)
}

/// Returns the uncompressed byte length of a manifest `pack_path` in APK `assets/` without
/// extracting or decompressing its contents, or `None` if absent.
#[cfg(target_os = "android")]
pub fn packed_android_asset_size(
    app: &winit::platform::android::activity::AndroidApp,
    pack_path: &str,
) -> Option<u64> {
    use std::ffi::CString;
    let try_stat = |asset_path: &str| -> Option<u64> {
        let c_path = CString::new(asset_path).ok()?;
        let asset = app.asset_manager().open(&c_path)?;
        u64::try_from(asset.length()).ok()
    };
    if let Some(root_rel) = streaming_assets_apk_root_rel(pack_path)
        && let Some(len) = try_stat(&root_rel)
    {
        return Some(len);
    }
    let legacy_key = format!("unbound/{pack_path}");
    try_stat(&legacy_key)
}

/// Opens a `UDP1` `.udocpack` archive directly from APK `assets/` using `AAsset_openFileDescriptor64`
/// (`pread` over the `Stored` APK entry with zero full-file RAM copy), falling back to an
/// in-memory buffer only if the APK entry was compressed.
#[cfg(target_os = "android")]
pub fn open_android_udoc_pack(
    app: &winit::platform::android::activity::AndroidApp,
    asset_path: &str,
) -> Option<unbound_bundle::udocpack::UdocPackReader> {
    use std::ffi::CString;
    let c_path = CString::new(asset_path).ok()?;
    let mut asset = app.asset_manager().open(&c_path)?;
    if let Ok(opened) = asset.open_file_descriptor() {
        let file = std::fs::File::from(opened.fd);
        match unbound_bundle::udocpack::UdocPackReader::open_file_slice(
            file,
            opened.offset as u64,
            opened.size as u64,
        ) {
            Ok(reader) => return Some(reader),
            Err(err) => {
                crate::android_log_warn(&format!(
                    "Unbound: failed opening {asset_path} via fd slice: {err:#}"
                ));
            }
        }
    }
    let bytes = asset.buffer().ok()?.to_vec();
    match unbound_bundle::udocpack::UdocPackReader::from_bytes(bytes) {
        Ok(reader) => Some(reader),
        Err(err) => {
            crate::android_log_warn(&format!(
                "Unbound: failed opening {asset_path} from buffer: {err:#}"
            ));
            None
        }
    }
}

/// Streams a file from APK `assets/` to `dst` via a temporary sibling file and atomic rename,
/// avoiding large whole-file RAM buffers for multi-megabyte bundles.
#[cfg(target_os = "android")]
pub fn extract_android_asset_to_file(
    app: &winit::platform::android::activity::AndroidApp,
    asset_path: &str,
    dst: &Path,
) -> anyhow::Result<bool> {
    use std::ffi::CString;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

    let Ok(c_path) = CString::new(asset_path) else {
        return Ok(false);
    };
    let Some(mut asset) = app.asset_manager().open(&c_path) else {
        return Ok(false);
    };
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dst.with_file_name(format!(
        ".{}.{}.{}.tmp",
        dst.file_name().and_then(|n| n.to_str()).unwrap_or("asset"),
        std::process::id(),
        seq
    ));
    let copy_res = (|| -> std::io::Result<()> {
        let mut out = std::io::BufWriter::with_capacity(64 * 1024, std::fs::File::create(&tmp)?);
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = std::io::Read::read(&mut asset, &mut buf)?;
            if n == 0 {
                break;
            }
            std::io::Write::write_all(&mut out, &buf[..n])?;
        }
        std::io::Write::flush(&mut out)?;
        Ok(())
    })();
    if let Err(err) = copy_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
    }
    if let Err(err) = std::fs::rename(&tmp, dst) {
        let _ = std::fs::remove_file(&tmp);
        if dst.is_file() {
            return Ok(true);
        }
        return Err(err.into());
    }
    Ok(true)
}

/// Fast direct extraction for initial bulk payload unpacking where `.build_stamp` is written last
/// to provide whole-payload atomicity. Assumes parent directories were pre-created and avoids
/// per-file `.tmp` + `rename` metadata syscalls.
#[cfg(target_os = "android")]
pub fn extract_android_asset_direct(
    app: &winit::platform::android::activity::AndroidApp,
    asset_path: &str,
    dst: &Path,
) -> anyhow::Result<bool> {
    use std::ffi::CString;
    let Ok(c_path) = CString::new(asset_path) else {
        return Ok(false);
    };
    let Some(mut asset) = app.asset_manager().open(&c_path) else {
        return Ok(false);
    };
    let len = asset.length();
    if len <= 4 * 1024 * 1024
        && let Ok(slice) = asset.buffer()
    {
        std::fs::write(dst, slice)?;
        return Ok(true);
    }
    let mut out = std::fs::File::create(dst)?;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = std::io::Read::read(&mut asset, &mut buf)?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut out, &buf[..n])?;
    }
    Ok(true)
}

/// Loads `assets/unbound/manifest.json` from the APK, falling back to defaults if absent.
#[cfg(target_os = "android")]
pub fn load_android_manifest(
    app: &winit::platform::android::activity::AndroidApp,
) -> AndroidPackManifest {
    match read_android_asset(app, "unbound/manifest.json") {
        Some(bytes) => match AndroidPackManifest::from_json_bytes(&bytes) {
            Ok(manifest) => manifest,
            Err(err) => {
                crate::android_log_error(&format!(
                    "Unbound: failed to parse unbound/manifest.json: {err:#}"
                ));
                AndroidPackManifest::default()
            }
        },
        None => {
            crate::android_log_info(
                "Unbound: unbound/manifest.json not found in APK assets; using defaults",
            );
            AndroidPackManifest::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_round_trips_json() {
        let manifest = AndroidPackManifest {
            build_id: "test-123".into(),
            product_name: "DemoGame".into(),
            cloud_project_id: "264da68f-aaaa-bbbb-cccc-ddddeeeeffff".into(),
            package_name: "com.example.demogame".into(),
            scenes: vec![PackedSceneEntry {
                build_index: 0,
                unity_path: "Assets/Scenes/Main.unity".into(),
                pack_path: "scenes/0.unity".into(),
            }],
            game_assemblies: vec![PackedAssemblyEntry {
                name: "Assembly-CSharp".into(),
                pack_path: "game/Assembly-CSharp.dll".into(),
                plugin_guid: None,
                scripts: vec![PackedScriptEntry {
                    file_name: "Spinner.cs".into(),
                    class_name: Some("Spinner".into()),
                    guid: "0123456789abcdef0123456789abcdef".into(),
                    namespace: None,
                    execution_order: -100,
                }],
                identity_name: Some("Assembly-CSharp".into()),
                identity_version: Some("0.0.0.0".into()),
                is_reference_assembly: false,
                has_prebaked_plugin_scripts: false,
                plugin_scripts: Vec::new(),
            }],
            has_runtime_initializer_manifest: true,
            runtime_initializers: vec![PackedRuntimeInitializer {
                assembly_name: "Assembly-CSharp".into(),
                type_full_name: "Spinner".into(),
                method_name: "Init".into(),
            }],
            native_plugins: vec!["libcustom.so".into()],
            preloaded_assets: vec![PackedPreloadedAsset {
                guid: "11111111222222223333333344444444".into(),
                file_id: 11400000,
            }],
            tier_use_hdr: [false, true, false],
            shader_defines: vec![
                "SHADER_API_MOBILE".into(),
                "UNITY_NO_DXT5nm".into(),
                "UNITY_NO_SCREENSPACE_SHADOWS".into(),
            ],
            active_input_handler: 2,
            ..AndroidPackManifest::default()
        };
        let json = serde_json::to_vec(&manifest).unwrap();
        let parsed = AndroidPackManifest::from_json_bytes(&json).unwrap();
        assert_eq!(parsed, manifest);

        // Older manifests without `active_input_handler` or `cloud_project_id` default cleanly.
        let mut raw: serde_json::Value = serde_json::from_slice(&json).unwrap();
        raw.as_object_mut().unwrap().remove("active_input_handler");
        raw.as_object_mut().unwrap().remove("cloud_project_id");
        let legacy =
            AndroidPackManifest::from_json_bytes(&serde_json::to_vec(&raw).unwrap()).unwrap();
        assert_eq!(legacy.active_input_handler, 0);
        assert_eq!(legacy.cloud_project_id, "");
    }

    #[test]
    fn manifest_use_32_bit_display_buffer_defaults_true_and_honors_false_control() {
        let mut defaults_json = serde_json::to_value(AndroidPackManifest::default()).unwrap();
        defaults_json
            .as_object_mut()
            .unwrap()
            .remove("use_32_bit_display_buffer");
        let from_legacy: AndroidPackManifest = serde_json::from_value(defaults_json).unwrap();
        assert!(
            from_legacy.use_32_bit_display_buffer,
            "missing use_32_bit_display_buffer must default to true (Unity 6000.0 default)"
        );

        let disabled = AndroidPackManifest {
            use_32_bit_display_buffer: false,
            ..AndroidPackManifest::default()
        };
        let bytes = serde_json::to_vec(&disabled).unwrap();
        let parsed = AndroidPackManifest::from_json_bytes(&bytes).unwrap();
        assert!(!parsed.use_32_bit_display_buffer);
    }

    #[test]
    fn manifest_fixed_dpi_fields_round_trip_and_default_for_legacy() {
        let mut legacy_json = serde_json::to_value(AndroidPackManifest::default()).unwrap();
        let obj = legacy_json.as_object_mut().unwrap();
        obj.remove("resolution_scaling_mode");
        obj.remove("target_pixel_density");
        obj.remove("resolution_scaling_fixed_dpi_factor");
        let legacy: AndroidPackManifest = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(legacy.resolution_scaling_mode, 0);
        assert_eq!(legacy.target_pixel_density, 30.0);
        assert_eq!(legacy.resolution_scaling_fixed_dpi_factor, 1.0);

        let fixed = AndroidPackManifest {
            resolution_scaling_mode: 1,
            target_pixel_density: 320.0,
            resolution_scaling_fixed_dpi_factor: 0.85,
            ..AndroidPackManifest::default()
        };
        let bytes = serde_json::to_vec(&fixed).unwrap();
        let parsed = AndroidPackManifest::from_json_bytes(&bytes).unwrap();
        assert_eq!(parsed.format_version, 5);
        assert_eq!(parsed.resolution_scaling_mode, 1);
        assert_eq!(parsed.target_pixel_density, 320.0);
        assert_eq!(parsed.resolution_scaling_fixed_dpi_factor, 0.85);
    }

    #[test]
    fn manifest_trim_after_boot_drops_heavy_tables_and_keeps_resume_fields() {
        let mut manifest = AndroidPackManifest {
            build_id: "build-42".into(),
            product_name: "MobileApp".into(),
            package_name: "com.example.mobileapp".into(),
            unity_version: "6000.0.71f1".into(),
            graphics_apis: vec!["Vulkan".into()],
            use_32_bit_display_buffer: false,
            resolution_scaling_mode: 1,
            target_pixel_density: 320.0,
            resolution_scaling_fixed_dpi_factor: 0.9,
            native_plugins: vec!["libplugin.so".into()],
            preloaded_plugins: vec!["libpreload.so".into()],
            scenes: vec![PackedSceneEntry {
                build_index: 0,
                unity_path: "Assets/Main.unity".into(),
                pack_path: "scenes/0.unity".into(),
            }],
            managed_assemblies: vec!["managed/System.Private.CoreLib.dll".into()],
            managed_facades: vec!["facades/UnityEngine.dll".into()],
            assets: (0..256).map(|i| format!("assets/tex_{i}.utex")).collect(),
            asset_index: (0..256)
                .map(|i| PackedAssetEntry {
                    guid: format!("{i:032x}"),
                    unity_path: format!("Assets/Tex_{i}.png"),
                    pack_path: format!("assets/tex_{i}.utex"),
                    kind: "texture".into(),
                    main_file_id: 2800000,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                })
                .collect(),
            shader_headers: BTreeMap::from([(
                "Custom/Lit".into(),
                "Shader \"Custom/Lit\" {}".into(),
            )]),
            ..AndroidPackManifest::default()
        };

        manifest.trim_after_boot();
        assert!(manifest.scenes.is_empty() && manifest.scenes.capacity() == 0);
        assert!(
            manifest.managed_assemblies.is_empty() && manifest.managed_assemblies.capacity() == 0
        );
        assert!(manifest.assets.is_empty() && manifest.assets.capacity() == 0);
        assert!(manifest.asset_index.is_empty() && manifest.asset_index.capacity() == 0);
        assert!(manifest.shader_headers.is_empty());
        // Resume-time metadata preserved intact.
        assert_eq!(manifest.build_id, "build-42");
        assert_eq!(manifest.product_name, "MobileApp");
        assert_eq!(manifest.package_name, "com.example.mobileapp");
        assert_eq!(manifest.unity_version, "6000.0.71f1");
        assert_eq!(manifest.graphics_apis, vec!["Vulkan"]);
        assert!(!manifest.use_32_bit_display_buffer);
        assert_eq!(manifest.resolution_scaling_mode, 1);
        assert_eq!(manifest.target_pixel_density, 320.0);
        assert_eq!(manifest.resolution_scaling_fixed_dpi_factor, 0.9);
        assert_eq!(manifest.native_plugins, vec!["libplugin.so"]);
        assert_eq!(manifest.preloaded_plugins, vec!["libpreload.so"]);
    }

    #[test]
    fn apk_asset_keys_resolve_streaming_assets_at_apk_root_first_with_legacy_fallback() {
        // Non-colliding StreamingAssets try APK root `<rel>` first, then legacy `unbound/<pack_path>`.
        assert_eq!(
            apk_asset_keys_for_pack_path(
                "assets/Assets/StreamingAssets/Audio/GeneratedSoundBanks/Android/Init.bnk"
            ),
            vec![
                "Audio/GeneratedSoundBanks/Android/Init.bnk".to_string(),
                "unbound/assets/Assets/StreamingAssets/Audio/GeneratedSoundBanks/Android/Init.bnk"
                    .to_string(),
            ]
        );
        assert_eq!(
            apk_asset_keys_for_pack_path("assets/Assets/StreamingAssets/aa/settings.json"),
            vec![
                "aa/settings.json".to_string(),
                "unbound/assets/Assets/StreamingAssets/aa/settings.json".to_string(),
            ]
        );
        assert_eq!(
            apk_asset_keys_for_pack_path("assets/Assets/StreamingAssets/data/unbound/file.bin"),
            vec![
                "data/unbound/file.bin".to_string(),
                "unbound/assets/Assets/StreamingAssets/data/unbound/file.bin".to_string(),
            ]
        );

        // Collision-guarded `StreamingAssets/unbound/...` (case-insensitive, dot/slash/backslash/traversal)
        // resolves ONLY under `unbound/`.
        for guarded in [
            "assets/Assets/StreamingAssets/unbound/foo.bin",
            "assets/Assets/StreamingAssets/Unbound/foo.bin",
            "assets/Assets/StreamingAssets/UNBOUND/manifest.json",
            "assets/Assets/StreamingAssets/unbound",
            "assets/Assets/StreamingAssets/unbound\\foo.bin",
            "assets/Assets/StreamingAssets/./unbound/foo.bin",
            "assets/Assets/StreamingAssets////unbound/foo.bin",
            "assets/Assets/StreamingAssets/../unbound/manifest.json",
            "assets/Assets/StreamingAssets/sub/../unbound/manifest.json",
            "assets/Assets/StreamingAssets/.",
        ] {
            assert_eq!(
                apk_asset_keys_for_pack_path(guarded),
                vec![format!("unbound/{guarded}")],
                "expected legacy-only key for {guarded}"
            );
        }

        // Non-StreamingAssets resolve solely under `unbound/<pack_path>`.
        assert_eq!(
            apk_asset_keys_for_pack_path("assets/Assets/Textures/hero.utex"),
            vec!["unbound/assets/Assets/Textures/hero.utex".to_string()]
        );
        assert_eq!(
            apk_asset_keys_for_pack_path("ProjectSettings/TagManager.asset"),
            vec!["unbound/ProjectSettings/TagManager.asset".to_string()]
        );
    }
}
