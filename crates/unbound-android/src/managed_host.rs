//! Embedded .NET 10 CoreCLR (`libcoreclr.so`, `linux-bionic-arm64`) host inside `libunbound.so`,
//! plus the C-ABI runtime callbacks (`unbound_android_*`) bridging managed `UnityEngine` and
//! `Unbound.AndroidHost` to Android `logcat`, `unbound-scene`/`unbound-yaml`, `unbound-jobs`,
//! `unbound-world`, and `wgpu` rendering.
use crate::asset_pack::AndroidPackManifest;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// Matches `Unbound.Runtime.NativeBuffer` layout.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeBuffer {
    pub data: *mut u8,
    pub length: i64,
}

impl NativeBuffer {
    pub fn from_vec(mut v: Vec<u8>) -> Self {
        v.shrink_to_fit();
        let len = v.len() as i64;
        let ptr = v.as_mut_ptr();
        std::mem::forget(v);
        Self {
            data: ptr,
            length: len,
        }
    }

    pub fn empty() -> Self {
        Self {
            data: std::ptr::null_mut(),
            length: 0,
        }
    }
}

/// A mesh upload submitted from managed `UnityEngine.Mesh` (interleaved `[px,py,pz,nx,ny,nz]`).
#[derive(Debug, Clone)]
pub struct MeshUpload {
    pub mesh_id: u64,
    pub vertices: Vec<f32>,
    pub indices: Vec<u32>,
}

/// A single 3D draw instance submitted for the current frame.
#[derive(Debug, Clone, Copy)]
pub struct MeshDraw {
    pub mesh_id: u64,
    pub model: [f32; 16],
    pub color: [f32; 4],
}

/// Scene render state populated by `Unbound.AndroidHost` during `Tick` and consumed by `AndroidRenderer`.
#[derive(Debug, Clone)]
pub struct FrameSceneState {
    pub has_camera: bool,
    pub clear_color: [f32; 4],
    pub view_proj: [f32; 16],
    pub pending_uploads: Vec<MeshUpload>,
    pub draws: Vec<MeshDraw>,
}

impl Default for FrameSceneState {
    fn default() -> Self {
        Self {
            has_camera: false,
            clear_color: [0.19215687, 0.3019608, 0.4745098, 1.0],
            view_proj: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
            pending_uploads: Vec::new(),
            draws: Vec::new(),
        }
    }
}

static SCENE_STATE: OnceLock<Mutex<FrameSceneState>> = OnceLock::new();

pub fn scene_state() -> &'static Mutex<FrameSceneState> {
    SCENE_STATE.get_or_init(|| Mutex::new(FrameSceneState::default()))
}

/// Lookup table from Unity project paths (e.g. `Assets/Scenes/Main.unity`) to extracted local files,
/// plus asset GUID/path/Resources indices for `asset-info` and `resources-find`.
#[derive(Clone)]
struct IndexedAsset {
    guid: String,
    unity_path: String,
    local_file: PathBuf,
    kind: String,
    main_file_id: i64,
}

#[derive(Default)]
struct ExtractedAssetTable {
    data_dir: PathBuf,
    unity_to_local: HashMap<String, PathBuf>,
    by_guid: HashMap<String, IndexedAsset>,
    by_path: HashMap<String, IndexedAsset>,
    resources_by_key: HashMap<String, Vec<IndexedAsset>>,
}

static EXTRACTED_ASSETS: OnceLock<Mutex<ExtractedAssetTable>> = OnceLock::new();

fn extracted_assets() -> &'static Mutex<ExtractedAssetTable> {
    EXTRACTED_ASSETS.get_or_init(|| Mutex::new(ExtractedAssetTable::default()))
}

fn resources_key_from_unity_path(unity_path: &str) -> Option<String> {
    let lower = unity_path.replace('\\', "/");
    let marker = "/Resources/";
    let idx = lower.rfind(marker)?;
    let rel = &lower[idx + marker.len()..];
    if rel.is_empty() {
        return None;
    }
    let without_ext = match rel.rsplit_once('.') {
        Some((stem, ext)) if !ext.contains('/') => stem,
        _ => rel,
    };
    Some(without_ext.to_ascii_lowercase())
}

fn yaml_first_file_id(local_file: &std::path::Path) -> i64 {
    let Ok(text) = std::fs::read_to_string(local_file) else {
        return 0;
    };
    for line in text.lines() {
        if let Some(idx) = line.find('&')
            && line.starts_with("--- !u!")
        {
            let rest = &line[idx + 1..];
            let digits: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            if let Ok(id) = digits.parse::<i64>() {
                return id;
            }
        }
    }
    0
}

pub fn register_extracted_assets(data_dir: PathBuf, manifest: &AndroidPackManifest) {
    if let Ok(mut table) = extracted_assets().lock() {
        table.data_dir = data_dir.clone();
        table.unity_to_local.clear();
        table.by_guid.clear();
        table.by_path.clear();
        table.resources_by_key.clear();
        for scene in &manifest.scenes {
            let local = data_dir.join(&scene.pack_path);
            table
                .unity_to_local
                .insert(scene.unity_path.clone(), local.clone());
            table.unity_to_local.insert(scene.pack_path.clone(), local);
        }
        for asset in &manifest.assets {
            let local = data_dir.join(asset);
            table.unity_to_local.insert(asset.clone(), local.clone());
            if let Some(stripped) = asset.strip_prefix("assets/") {
                table.unity_to_local.insert(stripped.to_string(), local);
            }
        }
        for entry in &manifest.asset_index {
            let local = data_dir.join(&entry.pack_path);
            let main_file_id = if entry.kind == "yaml" {
                yaml_first_file_id(&local)
            } else {
                0
            };
            let indexed = IndexedAsset {
                guid: entry.guid.to_ascii_lowercase(),
                unity_path: entry.unity_path.clone(),
                local_file: local,
                kind: entry.kind.clone(),
                main_file_id,
            };
            if let Some(key) = resources_key_from_unity_path(&entry.unity_path) {
                table
                    .resources_by_key
                    .entry(key)
                    .or_default()
                    .push(indexed.clone());
            }
            table.by_guid.insert(indexed.guid.clone(), indexed.clone());
            table
                .by_path
                .insert(indexed.unity_path.to_ascii_lowercase(), indexed);
        }
    }
}

fn resolve_local_document_path(req_path: &str) -> Option<PathBuf> {
    let trimmed = req_path.strip_prefix("raw:").unwrap_or(req_path);
    let normalized = trimmed.replace('\\', "/");
    if let Ok(table) = extracted_assets().lock() {
        let lower = normalized.to_ascii_lowercase();
        if let Some(indexed) = table.by_guid.get(&lower)
            && indexed.local_file.is_file()
        {
            return Some(indexed.local_file.clone());
        }
        if let Some(indexed) = table.by_path.get(&lower)
            && indexed.local_file.is_file()
        {
            return Some(indexed.local_file.clone());
        }
        if let Some(p) = table.unity_to_local.get(&normalized)
            && p.is_file()
        {
            return Some(p.clone());
        }
        let direct = table.data_dir.join(&normalized);
        if direct.is_file() {
            return Some(direct);
        }
        let under_assets = table.data_dir.join("assets").join(&normalized);
        if under_assets.is_file() {
            return Some(under_assets);
        }
    }
    let as_path = PathBuf::from(&normalized);
    as_path.is_file().then_some(as_path)
}

// -----------------------------------------------------------------------------
// C-ABI runtime callbacks exported from libunbound.so for Unbound.AndroidHost
// -----------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_log(level: i32, text: *const u8, length: i32) {
    if text.is_null() || length <= 0 {
        return;
    }
    let slice = unsafe { std::slice::from_raw_parts(text, length as usize) };
    let msg = String::from_utf8_lossy(slice);
    match level {
        0 | 1 | 4 => crate::android_log_error(&format!("[Unity] {msg}")),
        2 => crate::android_log_warn(&format!("[Unity] {msg}")),
        _ => crate::android_log_info(&format!("[Unity] {msg}")),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_free_buffer(buf: NativeBuffer) {
    if !buf.data.is_null() && buf.length > 0 {
        let len = buf.length as usize;
        unsafe { drop(Vec::from_raw_parts(buf.data, len, len)) };
    }
}

/// Handles `Unbound.Runtime.Native.Call(method, request)` for the standalone Android player.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_call(
    method: *const u8,
    method_len: i32,
    request: *const u8,
    request_len: i32,
    out_buf: *mut NativeBuffer,
) -> i32 {
    if out_buf.is_null() {
        return 1;
    }
    let name = if !method.is_null() && method_len > 0 {
        let s = unsafe { std::slice::from_raw_parts(method, method_len as usize) };
        String::from_utf8_lossy(s)
    } else {
        std::borrow::Cow::Borrowed("")
    };
    let req_str = if !request.is_null() && request_len > 0 {
        let s = unsafe { std::slice::from_raw_parts(request, request_len as usize) };
        String::from_utf8_lossy(s)
    } else {
        std::borrow::Cow::Borrowed("{}")
    };
    match name.as_ref() {
        "asset-info" => {
            let req_json: serde_json::Value =
                serde_json::from_str(&req_str).unwrap_or(serde_json::Value::Null);
            let guid = req_json
                .get("guid")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase());
            let path = req_json
                .get("path")
                .and_then(|v| v.as_str())
                .map(|s| s.replace('\\', "/").to_ascii_lowercase());
            let found = extracted_assets().lock().ok().and_then(|t| {
                if let Some(g) = guid.as_deref() {
                    t.by_guid.get(g).cloned()
                } else if let Some(p) = path.as_deref() {
                    t.by_path.get(p).cloned()
                } else {
                    None
                }
            });
            if let Some(a) = found {
                let reply = serde_json::json!({
                    "guid": a.guid,
                    "path": a.unity_path,
                    "file": a.local_file.to_string_lossy(),
                    "kind": a.kind,
                    "mainFileId": a.main_file_id,
                    "importer": serde_json::Value::Null,
                    "importerFileId": 0,
                    "listedKind": a.kind,
                    "importerOverride": false,
                    "managed": false,
                })
                .to_string();
                unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                0
            } else {
                let err = format!(
                    "no asset {}",
                    guid.as_deref().or(path.as_deref()).unwrap_or("")
                );
                unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                1
            }
        }
        "resources-find" => {
            let req_json: serde_json::Value =
                serde_json::from_str(&req_str).unwrap_or(serde_json::Value::Null);
            let key = req_json
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .replace('\\', "/")
                .trim_matches('/')
                .to_ascii_lowercase();
            let folder = req_json
                .get("folder")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut list: Vec<serde_json::Value> = Vec::new();
            if let Ok(table) = extracted_assets().lock() {
                if folder {
                    let prefix = if key.is_empty() {
                        String::new()
                    } else {
                        format!("{key}/")
                    };
                    for (k, entries) in &table.resources_by_key {
                        if k.starts_with(&prefix) || *k == key {
                            for e in entries {
                                list.push(serde_json::json!({
                                    "guid": e.guid,
                                    "path": e.unity_path,
                                }));
                            }
                        }
                    }
                } else if let Some(entries) = table.resources_by_key.get(&key) {
                    for e in entries {
                        list.push(serde_json::json!({
                            "guid": e.guid,
                            "path": e.unity_path,
                        }));
                    }
                }
            }
            let reply = serde_json::Value::Array(list).to_string();
            unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
            0
        }
        "asset-list"
        | "audio-mic-devices"
        | "audio-spatializer-names"
        | "audio-mixer-effect-names" => {
            unsafe { *out_buf = NativeBuffer::from_vec(b"[]".to_vec()) };
            0
        }
        "audio-spatializer-name" => {
            unsafe { *out_buf = NativeBuffer::from_vec(b"\"\"".to_vec()) };
            0
        }
        "audio-renderer-start" | "audio-renderer-stop" => {
            unsafe { *out_buf = NativeBuffer::from_vec(b"false".to_vec()) };
            0
        }
        "audio-renderer-count" => {
            unsafe { *out_buf = NativeBuffer::from_vec(b"0".to_vec()) };
            0
        }
        _ => {
            unsafe { *out_buf = NativeBuffer::from_vec(b"{}".to_vec()) };
            0
        }
    }
}

/// Loads a Unity YAML document (`.unity`, `.prefab`, `.mat`, `.asset`) from extracted APK assets
/// and returns its binary node encoding via `unbound_scene::encode_documents`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_load_documents(
    path: *const u8,
    length: i32,
    out_buf: *mut NativeBuffer,
) -> i32 {
    if out_buf.is_null() {
        return 1;
    }
    unsafe { *out_buf = NativeBuffer::empty() };
    if path.is_null() || length <= 0 {
        return 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(path, length as usize) };
    let req = String::from_utf8_lossy(slice);
    let Some(local) = resolve_local_document_path(&req) else {
        let err = format!("Android asset not found: {req}");
        unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
        return 1;
    };
    let text = match std::fs::read_to_string(&local) {
        Ok(t) => t,
        Err(e) => {
            let err = format!("failed reading {}: {e}", local.display());
            unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
            return 1;
        }
    };
    let docs = match unbound_yaml::parse_documents(&text) {
        Ok(d) => d,
        Err(e) => {
            let err = format!("failed parsing YAML {}: {e}", local.display());
            unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
            return 1;
        }
    };
    let encoded = unbound_scene::encode_documents(&docs);
    unsafe { *out_buf = NativeBuffer::from_vec(encoded) };
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_jobs_api() -> *const c_void {
    std::ptr::from_ref(unbound_jobs::ffi::api()).cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_world_api() -> *const c_void {
    std::ptr::from_ref(unbound_world::ffi::api()).cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_begin_frame_scene(
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    view_proj_16: *const f32,
) {
    let Ok(mut state) = scene_state().lock() else {
        return;
    };
    state.has_camera = true;
    state.clear_color = [r, g, b, a];
    if !view_proj_16.is_null() {
        let slice = unsafe { std::slice::from_raw_parts(view_proj_16, 16) };
        state.view_proj.copy_from_slice(slice);
    }
    state.draws.clear();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_submit_mesh_draw(
    mesh_id: u64,
    vertices: *const f32,
    vertex_count: u32,
    indices: *const u32,
    index_count: u32,
    model_16: *const f32,
    color_4: *const f32,
) {
    let Ok(mut state) = scene_state().lock() else {
        return;
    };
    if !vertices.is_null() && vertex_count > 0 && !indices.is_null() && index_count > 0 {
        let v_slice = unsafe { std::slice::from_raw_parts(vertices, (vertex_count as usize) * 6) };
        let i_slice = unsafe { std::slice::from_raw_parts(indices, index_count as usize) };
        state.pending_uploads.push(MeshUpload {
            mesh_id,
            vertices: v_slice.to_vec(),
            indices: i_slice.to_vec(),
        });
    }
    let mut model = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    if !model_16.is_null() {
        let m_slice = unsafe { std::slice::from_raw_parts(model_16, 16) };
        model.copy_from_slice(m_slice);
    }
    let mut color = [1.0, 1.0, 1.0, 1.0];
    if !color_4.is_null() {
        let c_slice = unsafe { std::slice::from_raw_parts(color_4, 4) };
        color.copy_from_slice(c_slice);
    }
    state.draws.push(MeshDraw {
        mesh_id,
        model,
        color,
    });
}

// -----------------------------------------------------------------------------
// Android CoreCLR (libcoreclr.so) host implementation
// -----------------------------------------------------------------------------

#[cfg(target_os = "android")]
mod android_coreclr {
    use super::*;
    use crate::asset_pack::read_android_asset;
    use anyhow::{Context, Result, bail};
    use libloading::Library;
    use serde::Serialize;
    use std::ffi::{CStr, CString, c_char, c_int, c_uint};
    use std::fs;
    use std::path::Path;
    use winit::platform::android::activity::AndroidApp;

    type CoreClrInitializeFn = unsafe extern "C" fn(
        exe_path: *const c_char,
        app_domain_friendly_name: *const c_char,
        property_count: c_int,
        property_keys: *const *const c_char,
        property_values: *const *const c_char,
        host_handle: *mut *mut c_void,
        domain_id: *mut c_uint,
    ) -> c_int;

    type CoreClrExecuteAssemblyFn = unsafe extern "C" fn(
        host_handle: *mut c_void,
        domain_id: c_uint,
        argc: c_int,
        argv: *const *const c_char,
        managed_assembly_path: *const c_char,
        exit_code: *mut c_uint,
    ) -> c_int;

    type CoreClrShutdownFn =
        unsafe extern "C" fn(host_handle: *mut c_void, domain_id: c_uint) -> c_int;

    type ManagedInitFn = unsafe extern "C" fn(*const u8, i32) -> i32;
    type ManagedTickFn = unsafe extern "C" fn(f32, i32, i32) -> i32;
    type ManagedDeliverMessageFn =
        unsafe extern "C" fn(*const c_char, *const c_char, *const c_char);
    type ManagedShutdownFn = unsafe extern "C" fn();

    #[derive(Clone, Copy)]
    struct RegisteredHostCallbacks {
        init: ManagedInitFn,
        tick: ManagedTickFn,
        deliver_message: ManagedDeliverMessageFn,
        shutdown: ManagedShutdownFn,
    }

    static REGISTERED_CALLBACKS: OnceLock<Mutex<Option<RegisteredHostCallbacks>>> = OnceLock::new();

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_android_register_host_callbacks(
        init: ManagedInitFn,
        tick: ManagedTickFn,
        deliver_message: ManagedDeliverMessageFn,
        shutdown: ManagedShutdownFn,
    ) {
        let cell = REGISTERED_CALLBACKS.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = cell.lock() {
            *guard = Some(RegisteredHostCallbacks {
                init,
                tick,
                deliver_message,
                shutdown,
            });
        }
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct BootConfigJson<'a> {
        data_dir: String,
        managed_dir: String,
        facade_dir: String,
        product_name: &'a str,
        company_name: &'a str,
        package_name: &'a str,
        version_name: &'a str,
        unity_version: &'a str,
        graphics_device: &'a str,
        first_scene: String,
        screen_width: i32,
        screen_height: i32,
        build_scenes: Vec<BootSceneJson<'a>>,
        assemblies: Vec<BootAssemblyJson<'a>>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct BootSceneJson<'a> {
        path: &'a str,
        pack_path: &'a str,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct BootAssemblyJson<'a> {
        name: &'a str,
        dll: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        plugin_guid: Option<&'a str>,
        scripts: Vec<BootScriptJson<'a>>,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct BootScriptJson<'a> {
        file_name: &'a str,
        class_name: Option<&'a str>,
        guid: &'a str,
        namespace: Option<&'a str>,
    }

    /// Disables Rust's small 8 KiB alternate signal stack so CoreCLR/Mono's SIGSEGV handler can
    /// install its own stack and convert null dereferences into `NullReferenceException`.
    fn prepare_thread() {
        unsafe {
            let disable = libc::stack_t {
                ss_sp: std::ptr::null_mut(),
                ss_flags: libc::SS_DISABLE,
                ss_size: libc::MINSIGSTKSZ,
            };
            libc::sigaltstack(&disable, std::ptr::null_mut());
        }
    }

    fn detect_native_lib_dir() -> Option<PathBuf> {
        unsafe {
            let mut info: libc::Dl_info = std::mem::zeroed();
            let sym = crate::managed_host::unbound_android_jobs_api as *const c_void;
            if libc::dladdr(sym, &mut info) != 0 && !info.dli_fname.is_null() {
                let path = CStr::from_ptr(info.dli_fname).to_string_lossy();
                return Path::new(path.as_ref()).parent().map(Path::to_path_buf);
            }
        }
        None
    }

    fn extract_apk_payload(app: &AndroidApp, manifest: &AndroidPackManifest) -> Result<PathBuf> {
        let base = app
            .internal_data_path()
            .context("AndroidApp::internal_data_path() returned None")?;
        let data_dir = base.join("unbound");
        fs::create_dir_all(&data_dir)?;

        let stamp_path = data_dir.join(".build_stamp");
        let expected_stamp = format!(
            "{}:{}:{}:{}",
            manifest.build_id,
            manifest.managed_assemblies.len(),
            manifest.managed_facades.len(),
            manifest.game_assemblies.len()
        );
        let already_extracted = !manifest.build_id.is_empty()
            && fs::read_to_string(&stamp_path)
                .ok()
                .is_some_and(|s| s == expected_stamp);

        if !already_extracted {
            // Clear stale runtime DLLs/scenes on upgrade before extracting fresh ones.
            for sub in ["managed", "facades", "game", "scenes"] {
                let d = data_dir.join(sub);
                if d.exists() {
                    let _ = fs::remove_dir_all(&d);
                }
            }

            let mut files: Vec<&str> = Vec::new();
            for p in &manifest.managed_assemblies {
                files.push(p.as_str());
            }
            for p in &manifest.managed_facades {
                files.push(p.as_str());
            }
            for a in &manifest.game_assemblies {
                files.push(a.pack_path.as_str());
            }
            for s in &manifest.scenes {
                files.push(s.pack_path.as_str());
            }
            for a in &manifest.assets {
                files.push(a.as_str());
            }

            let mut extracted_count = 0usize;
            for rel in files {
                let asset_key = format!("unbound/{rel}");
                let Some(bytes) = read_android_asset(app, &asset_key) else {
                    crate::android_log_warn(&format!(
                        "Unbound: APK asset missing during extraction: {asset_key}"
                    ));
                    continue;
                };
                let dst = data_dir.join(rel);
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&dst, &bytes)?;
                extracted_count += 1;
            }

            fs::write(&stamp_path, &expected_stamp)?;
            crate::android_log_info(&format!(
                "Unbound: extracted {extracted_count} payload files to {}",
                data_dir.display()
            ));
        }

        register_extracted_assets(data_dir.clone(), manifest);
        Ok(data_dir)
    }

    pub struct AndroidManagedHost {
        _lib: Library,
        host_handle: *mut c_void,
        domain_id: c_uint,
        shutdown_coreclr: Option<CoreClrShutdownFn>,
        tick_fn: ManagedTickFn,
        deliver_message_fn: ManagedDeliverMessageFn,
        shutdown_fn: ManagedShutdownFn,
    }

    impl AndroidManagedHost {
        pub fn start(
            app: &AndroidApp,
            manifest: &AndroidPackManifest,
            graphics_device: &str,
            screen_width: u32,
            screen_height: u32,
        ) -> Result<Self> {
            prepare_thread();
            let data_dir = extract_apk_payload(app, manifest)?;
            let managed_dir = data_dir.join("managed");
            let facade_dir = data_dir.join("facades");

            let corelib = managed_dir.join("System.Private.CoreLib.dll");
            if !corelib.is_file() {
                bail!(
                    "managed runtime payload missing System.Private.CoreLib.dll in {}",
                    managed_dir.display()
                );
            }

            // Build TRUSTED_PLATFORM_ASSEMBLIES from extracted runtime/BCL/UnityEngine/AndroidHost DLLs.
            let mut tpa_paths: Vec<String> = Vec::new();
            tpa_paths.push(corelib.to_string_lossy().into_owned());
            let mut other_dlls: Vec<PathBuf> = fs::read_dir(&managed_dir)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_file()
                        && p.extension().and_then(|e| e.to_str()) == Some("dll")
                        && p.file_name().and_then(|n| n.to_str())
                            != Some("System.Private.CoreLib.dll")
                })
                .collect();
            other_dlls.sort();
            for p in other_dlls {
                tpa_paths.push(p.to_string_lossy().into_owned());
            }
            let tpa_str = tpa_paths.join(":");

            let native_dir = detect_native_lib_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let native_search = if native_dir.is_empty() {
                "/system/lib64:/vendor/lib64".to_string()
            } else {
                format!("{native_dir}:/system/lib64:/vendor/lib64")
            };

            let coreclr_path = if !native_dir.is_empty()
                && Path::new(&native_dir).join("libcoreclr.so").is_file()
            {
                Path::new(&native_dir)
                    .join("libcoreclr.so")
                    .to_string_lossy()
                    .into_owned()
            } else {
                "libcoreclr.so".to_string()
            };

            crate::android_log_info(&format!(
                "Unbound: loading CoreCLR runtime from {coreclr_path} (TPA={} DLLs, native_dir={native_dir})",
                tpa_paths.len()
            ));

            // SAFETY: Loading libcoreclr.so packaged alongside libunbound.so in the APK's native lib dir.
            let lib = unsafe { Library::new(&coreclr_path) }
                .with_context(|| format!("dlopen({coreclr_path}) failed"))?;

            let init_coreclr: CoreClrInitializeFn = unsafe { *lib.get(b"coreclr_initialize\0")? };
            let execute_assembly: CoreClrExecuteAssemblyFn =
                unsafe { *lib.get(b"coreclr_execute_assembly\0")? };
            let shutdown_coreclr: Option<CoreClrShutdownFn> = unsafe {
                lib.get::<CoreClrShutdownFn>(b"coreclr_shutdown\0")
                    .ok()
                    .map(|s| *s)
            };

            let exe_path = CString::new(
                managed_dir
                    .join("Unbound.AndroidHost.dll")
                    .to_string_lossy()
                    .as_ref(),
            )?;
            let domain_name = CString::new("UnboundAndroid")?;
            let managed_dir_str = managed_dir.to_string_lossy().into_owned();

            let keys_c = [
                CString::new("TRUSTED_PLATFORM_ASSEMBLIES")?,
                CString::new("APP_PATHS")?,
                CString::new("APP_NI_PATHS")?,
                CString::new("NATIVE_DLL_SEARCH_DIRECTORIES")?,
                CString::new("System.Globalization.Invariant")?,
            ];
            let vals_c = [
                CString::new(tpa_str)?,
                CString::new(managed_dir_str.as_str())?,
                CString::new(managed_dir_str.as_str())?,
                CString::new(native_search)?,
                CString::new("true")?,
            ];
            let key_ptrs: Vec<*const c_char> = keys_c.iter().map(|s| s.as_ptr()).collect();
            let val_ptrs: Vec<*const c_char> = vals_c.iter().map(|s| s.as_ptr()).collect();

            let mut host_handle: *mut c_void = std::ptr::null_mut();
            let mut domain_id: c_uint = 0;
            let hr = unsafe {
                init_coreclr(
                    exe_path.as_ptr(),
                    domain_name.as_ptr(),
                    key_ptrs.len() as c_int,
                    key_ptrs.as_ptr(),
                    val_ptrs.as_ptr(),
                    &mut host_handle,
                    &mut domain_id,
                )
            };
            if hr != 0 {
                bail!("coreclr_initialize failed with HRESULT 0x{hr:08x}");
            }
            crate::android_log_info(&format!(
                "Unbound: CoreCLR initialized (domain_id={domain_id})"
            ));

            let mut exit_code: c_uint = 0;
            let exec_hr = unsafe {
                execute_assembly(
                    host_handle,
                    domain_id,
                    0,
                    std::ptr::null(),
                    exe_path.as_ptr(),
                    &mut exit_code,
                )
            };
            if exec_hr != 0 || exit_code != 0 {
                bail!(
                    "coreclr_execute_assembly(Unbound.AndroidHost.dll) failed: hr=0x{exec_hr:08x}, exit={exit_code}"
                );
            }

            let callbacks = REGISTERED_CALLBACKS
                .get()
                .and_then(|m| m.lock().ok())
                .and_then(|g| *g)
                .context("Unbound.AndroidHost.Main did not register host callbacks")?;
            let init_fn = callbacks.init;
            let tick_fn = callbacks.tick;
            let deliver_message_fn = callbacks.deliver_message;
            let shutdown_fn = callbacks.shutdown;

            let first_scene = manifest
                .scenes
                .first()
                .map(|s| s.unity_path.clone())
                .unwrap_or_default();

            let cfg = BootConfigJson {
                data_dir: data_dir.to_string_lossy().into_owned(),
                managed_dir: managed_dir.to_string_lossy().into_owned(),
                facade_dir: facade_dir.to_string_lossy().into_owned(),
                product_name: &manifest.product_name,
                company_name: &manifest.company_name,
                package_name: &manifest.package_name,
                version_name: &manifest.version_name,
                unity_version: &manifest.unity_version,
                graphics_device,
                first_scene,
                screen_width: screen_width.max(1) as i32,
                screen_height: screen_height.max(1) as i32,
                build_scenes: manifest
                    .scenes
                    .iter()
                    .map(|s| BootSceneJson {
                        path: &s.unity_path,
                        pack_path: &s.pack_path,
                    })
                    .collect(),
                assemblies: manifest
                    .game_assemblies
                    .iter()
                    .map(|a| BootAssemblyJson {
                        name: &a.name,
                        dll: data_dir.join(&a.pack_path).to_string_lossy().into_owned(),
                        plugin_guid: a.plugin_guid.as_deref(),
                        scripts: a
                            .scripts
                            .iter()
                            .map(|sc| BootScriptJson {
                                file_name: &sc.file_name,
                                class_name: sc.class_name.as_deref(),
                                guid: &sc.guid,
                                namespace: sc.namespace.as_deref(),
                            })
                            .collect(),
                    })
                    .collect(),
            };
            let cfg_bytes = serde_json::to_vec(&cfg)?;
            let status = unsafe { init_fn(cfg_bytes.as_ptr(), cfg_bytes.len() as i32) };
            if status != 0 {
                bail!("Unbound.AndroidHost.AndroidEntry.Initialize returned status {status}");
            }

            Ok(Self {
                _lib: lib,
                host_handle,
                domain_id,
                shutdown_coreclr,
                tick_fn,
                deliver_message_fn,
                shutdown_fn,
            })
        }

        pub fn tick(&self, delta_time: f32, width: u32, height: u32) -> bool {
            prepare_thread();
            unsafe { (self.tick_fn)(delta_time, width.max(1) as i32, height.max(1) as i32) != 0 }
        }

        pub fn deliver_message(&self, game_object: &str, method: &str, message: &str) {
            prepare_thread();
            if let (Ok(go), Ok(m), Ok(msg)) = (
                CString::new(game_object),
                CString::new(method),
                CString::new(message),
            ) {
                unsafe { (self.deliver_message_fn)(go.as_ptr(), m.as_ptr(), msg.as_ptr()) };
            }
        }

        pub fn shutdown(&mut self) {
            prepare_thread();
            unsafe { (self.shutdown_fn)() };
            if let Some(sh) = self.shutdown_coreclr.take()
                && !self.host_handle.is_null()
            {
                unsafe { sh(self.host_handle, self.domain_id) };
                self.host_handle = std::ptr::null_mut();
            }
        }
    }
}

#[cfg(target_os = "android")]
pub use android_coreclr::AndroidManagedHost;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_submission_records_camera_and_draws() {
        let vp = [2.0f32; 16];
        let model = [3.0f32; 16];
        let color = [0.2, 0.4, 0.6, 1.0];
        let verts = [0.0f32; 18];
        let indices = [0u32, 1, 2];
        unsafe {
            unbound_android_begin_frame_scene(0.1, 0.2, 0.3, 1.0, vp.as_ptr());
            unbound_android_submit_mesh_draw(
                7,
                verts.as_ptr(),
                3,
                indices.as_ptr(),
                3,
                model.as_ptr(),
                color.as_ptr(),
            );
        }
        let state = scene_state().lock().unwrap();
        assert!(state.has_camera);
        assert_eq!(state.clear_color, [0.1, 0.2, 0.3, 1.0]);
        assert_eq!(state.draws.len(), 1);
        assert_eq!(state.draws[0].mesh_id, 7);
        assert_eq!(state.draws[0].color, color);
        assert!(!state.pending_uploads.is_empty());
    }
}
