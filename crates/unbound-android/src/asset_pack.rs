//! Runtime reader for packed project data inside APK `assets/unbound/`.
use serde::{Deserialize, Serialize};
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
    pub package_name: String,
    pub version_name: String,
    pub version_code: i32,
    pub unity_version: String,
    /// Preferred graphics APIs (`"Vulkan"`, `"OpenGLES3"`).
    pub graphics_apis: Vec<String>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedPreloadedAsset {
    pub guid: String,
    pub file_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PackedAssetEntry {
    pub guid: String,
    pub unity_path: String,
    pub pack_path: String,
    pub kind: String,
    /// Optional pre-parsed `TextureImporter` metadata & sprites for `"texture"` assets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<PackedTextureMeta>,
}

/// Compact `TextureImporter` settings packed into `manifest.json` so Android does not need to
/// extract `.meta` files at runtime to load textures and sliced sprites.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PackedTextureMeta {
    pub srgb: bool,
    pub filter_mode: i32,
    pub wrap_u: i32,
    pub wrap_v: i32,
    pub wrap_w: i32,
    pub aniso_level: i32,
    pub readable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sprites: Vec<PackedSpriteMeta>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedSceneEntry {
    pub build_index: usize,
    pub unity_path: String,
    pub pack_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedAssemblyEntry {
    pub name: String,
    pub pack_path: String,
    #[serde(default)]
    pub plugin_guid: Option<String>,
    #[serde(default)]
    pub scripts: Vec<PackedScriptEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedScriptEntry {
    pub file_name: String,
    #[serde(default)]
    pub class_name: Option<String>,
    pub guid: String,
    #[serde(default)]
    pub namespace: Option<String>,
}

impl Default for AndroidPackManifest {
    fn default() -> Self {
        Self {
            format_version: 2,
            build_id: String::new(),
            product_name: "UnboundPlayer".to_string(),
            company_name: "DefaultCompany".to_string(),
            package_name: "com.unbound.player".to_string(),
            version_name: "1.0".to_string(),
            version_code: 1,
            unity_version: "6000.0.71f1".to_string(),
            graphics_apis: vec!["Vulkan".to_string(), "OpenGLES3".to_string()],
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
                }],
            }],
            native_plugins: vec!["libcustom.so".into()],
            preloaded_assets: vec![PackedPreloadedAsset {
                guid: "11111111222222223333333344444444".into(),
                file_id: 11400000,
            }],
            ..AndroidPackManifest::default()
        };
        let json = serde_json::to_vec(&manifest).unwrap();
        let parsed = AndroidPackManifest::from_json_bytes(&json).unwrap();
        assert_eq!(parsed, manifest);
    }
}
