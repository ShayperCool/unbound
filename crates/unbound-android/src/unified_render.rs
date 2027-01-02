//! Unified Android rendering runtime backed by `unbound-render` (`GpuBackend` + `UnityRenderer` +
//! `SurfacePresenter`) and host-precompiled `shaders.ushader` bundles on Vulkan / OpenGL ES 3.

#[cfg(target_os = "android")]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

static GPU_SHADER_CAPS: AtomicU32 = AtomicU32::new(0);

use crate::managed_host::AndroidGpuIdentity;
use anyhow::Result;
use std::ffi::c_void;
use unbound_render::{
    ffi as render_ffi,
    protocol::{ExternalTextureInfo, MaterialPacket, MeshPacket, TexturePacket, owned},
};
use unbound_shaders::bundle::{PrecompiledShaderBundle, PrecompiledShaderIndex};

#[cfg(target_os = "android")]
use crate::asset_pack::AndroidPackManifest;
#[cfg(target_os = "android")]
use crate::plugins;
#[cfg(target_os = "android")]
use unbound_render::{
    backend::{GpuBackend, RenderThreadPresenter},
    device::RenderResources,
    executor::{Presented, UnityRenderer},
    protocol::{RenderBackend, commands::CommandBatch},
    surface::{PresentMode, SurfacePresenter},
};
#[cfg(target_os = "android")]
use winit::platform::android::activity::AndroidApp;
#[cfg(target_os = "android")]
use winit::window::Window;

#[derive(Default)]
struct PrecompiledHolder {
    shader_names: Vec<String>,
    precompiled: Option<Arc<PrecompiledShaderIndex>>,
    resolver: Option<unbound_shaders::materials::Resolver>,
    render_pipeline: String,
}

static PRECOMPILED: OnceLock<Mutex<PrecompiledHolder>> = OnceLock::new();
static GPU_IDENTITY: OnceLock<Mutex<Option<AndroidGpuIdentity>>> = OnceLock::new();

fn precompiled_state() -> &'static Mutex<PrecompiledHolder> {
    PRECOMPILED.get_or_init(|| Mutex::new(PrecompiledHolder::default()))
}

fn gpu_identity_slot() -> &'static Mutex<Option<AndroidGpuIdentity>> {
    GPU_IDENTITY.get_or_init(|| Mutex::new(None))
}

/// Updates the cached Android GPU adapter identity returned by the `gpu-info` RPC.
pub fn set_gpu_identity(identity: Option<AndroidGpuIdentity>) {
    *gpu_identity_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = identity;
}

/// Maps well-known PCI / mobile GPU vendor IDs to human-readable vendor names for `SystemInfo`.
pub fn gpu_vendor_name(vendor_id: u32) -> String {
    match vendor_id {
        0x5143 => "Qualcomm".to_string(),
        0x13B5 => "ARM".to_string(),
        0x1010 => "Imagination Technologies".to_string(),
        0x10DE => "NVIDIA".to_string(),
        0x1002 => "AMD".to_string(),
        0x8086 => "Intel".to_string(),
        0x144D => "Samsung".to_string(),
        0x1AE0 => "Google".to_string(),
        _ => format!("0x{vendor_id:04x}"),
    }
}

/// Parses `UNBOUND_ANDROID_DIRECT_RENDER` (`1`/`true`/`yes` forces single-threaded direct
/// rendering on `android_main` as a debug escape hatch; default `false` runs rendering and
/// swapchain presentation on the dedicated `"Unbound Render"` thread).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn android_direct_render_env(val: Option<&str>) -> bool {
    matches!(
        val.map(str::trim),
        Some("1") | Some("true") | Some("TRUE") | Some("yes") | Some("YES")
    )
}

#[cfg(target_os = "android")]
fn android_direct_render_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        android_direct_render_env(
            std::env::var("UNBOUND_ANDROID_DIRECT_RENDER")
                .ok()
                .as_deref(),
        )
    })
}

/// Lock-free atomic presentation counters written on `"Unbound Render"` and polled on
/// `android_main` for `frame_perf` / first-frame telemetry without touching EGL/GLES.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Default)]
pub(crate) struct PresentTelemetry {
    total_frames: AtomicU64,
    /// Packed `(window_frames_u16 << 48) | window_present_us_u48` so `take_window()` snapshots
    /// frame count and accumulated present time atomically with zero cross-field skew.
    window_packed: AtomicU64,
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
impl PresentTelemetry {
    const WINDOW_US_BITS: u32 = 48;
    const WINDOW_US_MASK: u64 = (1u64 << Self::WINDOW_US_BITS) - 1;

    pub(crate) fn record_present(&self, present_us: u64) -> u64 {
        let mut cur = self.window_packed.load(Ordering::Relaxed);
        loop {
            let frames = (cur >> Self::WINDOW_US_BITS).saturating_add(1).min(0xFFFF);
            let us = (cur & Self::WINDOW_US_MASK)
                .saturating_add(present_us)
                .min(Self::WINDOW_US_MASK);
            let next = (frames << Self::WINDOW_US_BITS) | us;
            match self.window_packed.compare_exchange_weak(
                cur,
                next,
                Ordering::Release,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
        self.total_frames.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(crate) fn take_window(&self) -> (u64, u64) {
        let packed = self.window_packed.swap(0, Ordering::AcqRel);
        (
            packed >> Self::WINDOW_US_BITS,
            packed & Self::WINDOW_US_MASK,
        )
    }

    #[cfg(test)]
    pub(crate) fn total_frames(&self) -> u64 {
        self.total_frames.load(Ordering::Acquire)
    }
}

/// Wait-free packed `(width, height)` mirror updated on `android_main` and `"Unbound Render"`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) struct AtomicSurfaceSize(AtomicU64);

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
impl AtomicSurfaceSize {
    pub(crate) fn new(w: u32, h: u32) -> Self {
        Self(AtomicU64::new(Self::pack(w.max(1), h.max(1))))
    }

    #[inline]
    fn pack(w: u32, h: u32) -> u64 {
        ((u64::from(w)) << 32) | u64::from(h)
    }

    #[inline]
    pub(crate) fn store(&self, w: u32, h: u32) {
        self.0
            .store(Self::pack(w.max(1), h.max(1)), Ordering::Release);
    }

    #[inline]
    pub(crate) fn load(&self) -> (u32, u32) {
        let packed = self.0.load(Ordering::Acquire);
        ((packed >> 32) as u32, packed as u32)
    }
}

#[cfg(target_os = "android")]
struct GlobalAndroidRender {
    backend: Arc<GpuBackend>,
    latest: Arc<Mutex<Option<Presented>>>,
}

#[cfg(target_os = "android")]
impl Default for GlobalAndroidRender {
    fn default() -> Self {
        let backend = Arc::new(GpuBackend::new());
        if android_direct_render_enabled() {
            backend.enable_direct_mode();
        }
        Self {
            backend,
            latest: Arc::new(Mutex::new(None)),
        }
    }
}

#[cfg(target_os = "android")]
static GLOBAL_RENDER: OnceLock<Mutex<GlobalAndroidRender>> = OnceLock::new();

#[cfg(target_os = "android")]
fn global_render() -> &'static Mutex<GlobalAndroidRender> {
    GLOBAL_RENDER.get_or_init(|| Mutex::new(GlobalAndroidRender::default()))
}

#[cfg(target_os = "android")]
fn backend_arc() -> Arc<GpuBackend> {
    global_render()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .backend
        .clone()
}

#[cfg(target_os = "android")]
fn latest_arc() -> Arc<Mutex<Option<Presented>>> {
    global_render()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .latest
        .clone()
}

/// Maps a packed `shaders.ushader` bundle's Unity release string to ShaderLab selection rules
/// through `unbound-compat`'s measured-family table (`None` for unmeasured releases).
fn selection_rules_for_unity_version(
    unity_version: &str,
) -> Option<unbound_shaders::shaderlab::SelectionRules> {
    let version = unity_version.parse::<unbound_compat::UnityVersion>().ok()?;
    match version.measured_family()? {
        unbound_compat::MeasuredFamily::Unity6000_0 => {
            Some(unbound_shaders::shaderlab::SelectionRules::Unity6000_0)
        }
    }
}

/// Opens a `shaders.ushader` v4 file lazily on disk so only the compact metadata TOC stays
/// resident in RAM (`resident_variant_count() == 0`) while individual ~256 KiB compressed variant
/// chunks are read and decompressed on demand.
pub fn install_precompiled_bundle_file(
    path: &std::path::Path,
    unity_version: &str,
) -> Result<(usize, usize)> {
    let rules = selection_rules_for_unity_version(unity_version);
    let (index, shader_index) = PrecompiledShaderIndex::open_file(path, rules)?;
    let shader_names = shader_index.names();
    let shader_count = shader_names.len();
    let variant_count = index.variant_count();
    let index = Arc::new(index);
    #[cfg(target_os = "android")]
    let backend_resolver = unbound_shaders::materials::Resolver::new(shader_index.clone_metadata());
    let mut host_resolver = unbound_shaders::materials::Resolver::new(shader_index);
    {
        let mut holder = precompiled_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        host_resolver.set_pipeline(&holder.render_pipeline);
        holder.shader_names = shader_names;
        holder.precompiled = Some(index);
        holder.resolver = Some(host_resolver);
    }
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        backend.set_resolver(backend_resolver);
    }
    Ok((shader_count, variant_count))
}

/// Returns the number of decoded `Compiled` shader variants permanently retained in RAM by the
/// active precompiled shader index (`0` when opened lazily via [`install_precompiled_bundle_file`]).
pub fn precompiled_resident_variant_count() -> usize {
    precompiled_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .precompiled
        .as_ref()
        .map_or(0, |idx| idx.resident_variant_count())
}

#[cfg(test)]
pub(crate) fn precompiled_index() -> Option<Arc<PrecompiledShaderIndex>> {
    precompiled_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .precompiled
        .clone()
}

/// Decodes `shaders.ushader` bytes into the precompiled shader index and seeds `GpuBackend`'s
/// `Resolver` so `Shader.Find` / `shader-passes` work immediately.
pub fn install_precompiled_bundle_bytes(bytes: &[u8]) -> Result<(usize, usize)> {
    let bundle = PrecompiledShaderBundle::decode(bytes)?;
    let shader_count = bundle.shaders.len();
    let variant_count = bundle.variants.len();
    let shader_names = bundle.shader_names_with_aliases();
    let shader_index =
        bundle.build_shader_index(selection_rules_for_unity_version(&bundle.unity_version));
    #[cfg(target_os = "android")]
    let backend_resolver = unbound_shaders::materials::Resolver::new(shader_index.clone_metadata());
    let mut host_resolver = unbound_shaders::materials::Resolver::new(shader_index);
    let index = Arc::new(PrecompiledShaderIndex::from_bundle(bundle));
    {
        let mut holder = precompiled_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        host_resolver.set_pipeline(&holder.render_pipeline);
        holder.shader_names = shader_names;
        holder.precompiled = Some(index);
        holder.resolver = Some(host_resolver);
    }
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        backend.set_resolver(backend_resolver);
    }
    Ok((shader_count, variant_count))
}

#[cfg(target_os = "android")]
pub(crate) fn precompiled_shaders_loaded() -> bool {
    precompiled_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .precompiled
        .is_some()
}

#[cfg(target_os = "android")]
pub(crate) fn spawn_precompiled_shader_load(
    android_app: AndroidApp,
    build_id: String,
    unity_version: String,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        load_precompiled_shaders_from_apk(&android_app, &build_id, &unity_version);
    })
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LazyShaderBundleOutcome {
    Opened {
        shaders: usize,
        variants: usize,
        reused: bool,
    },
    Vanished,
    Fallback,
}

/// Coordinates cached on-disk extraction and lazy opening of `shaders.ushader` under `data_dir`.
///
/// If a stamped file on disk fails lazy open (for example due to on-disk corruption or a local
/// rebuild reusing `build_id` and byte length), `.shaders_stamp` and `shaders.ushader` are removed
/// and one fresh extraction + lazy open is attempted before signaling fallback, ensuring a corrupt
/// cache never permanently pins future launches on eager in-memory decode.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn open_or_extract_lazy_shader_bundle<E, O, W>(
    data_dir: &std::path::Path,
    build_id: &str,
    asset_len: u64,
    mut extract: E,
    mut open: O,
    mut warn: W,
) -> LazyShaderBundleOutcome
where
    E: FnMut(&std::path::Path) -> Result<bool>,
    O: FnMut(&std::path::Path) -> Result<(usize, usize)>,
    W: FnMut(&str),
{
    let dst = data_dir.join("shaders.ushader");
    let stamp_path = data_dir.join(".shaders_stamp");
    let expected_stamp = format!("v1:{build_id}:{asset_len}");
    let reused = !build_id.is_empty()
        && std::fs::read_to_string(&stamp_path)
            .ok()
            .is_some_and(|s| s == expected_stamp)
        && std::fs::metadata(&dst)
            .ok()
            .is_some_and(|m| m.is_file() && m.len() == asset_len);

    if reused {
        match open(&dst) {
            Ok((shaders, variants)) => {
                return LazyShaderBundleOutcome::Opened {
                    shaders,
                    variants,
                    reused: true,
                };
            }
            Err(err) => {
                warn(&format!(
                    "Unbound: lazy open of cached {} failed ({err:#}); invalidating stamp and re-extracting",
                    dst.display()
                ));
                let _ = std::fs::remove_file(&stamp_path);
                let _ = std::fs::remove_file(&dst);
            }
        }
    }

    match extract(&dst) {
        Ok(true) => {
            if !build_id.is_empty() {
                let _ = std::fs::write(&stamp_path, &expected_stamp);
            }
        }
        Ok(false) => {
            warn("Unbound: assets/unbound/shaders.ushader vanished during extraction");
            return LazyShaderBundleOutcome::Vanished;
        }
        Err(err) => {
            warn(&format!(
                "Unbound: streaming extraction of shaders.ushader failed ({err:#}); falling back to in-memory decode"
            ));
            let _ = std::fs::remove_file(&stamp_path);
            let _ = std::fs::remove_file(&dst);
            return LazyShaderBundleOutcome::Fallback;
        }
    }

    match open(&dst) {
        Ok((shaders, variants)) => LazyShaderBundleOutcome::Opened {
            shaders,
            variants,
            reused: false,
        },
        Err(err) => {
            warn(&format!(
                "Unbound: lazy open of {} failed ({err:#}); invalidating cache and falling back to in-memory decode",
                dst.display()
            ));
            let _ = std::fs::remove_file(&stamp_path);
            let _ = std::fs::remove_file(&dst);
            LazyShaderBundleOutcome::Fallback
        }
    }
}

#[cfg(target_os = "android")]
fn load_precompiled_shaders_from_apk(
    android_app: &AndroidApp,
    build_id: &str,
    unity_version: &str,
) {
    use std::ffi::CString;
    let Ok(cname) = CString::new("unbound/shaders.ushader") else {
        return;
    };
    let Some(mut asset) = android_app.asset_manager().open(&cname) else {
        crate::android_log_warn("Unbound: assets/unbound/shaders.ushader not found in APK");
        return;
    };
    let asset_len = asset.length() as u64;
    let t0 = std::time::Instant::now();

    // Prefer streaming `shaders.ushader` to `<internal_data_path>/unbound/shaders.ushader` once
    // per build and opening it lazily via `PrecompiledShaderIndex::open_file`. This avoids both
    // the 10-38 MB APK whole-file buffer (`asset.buffer()`) and 30-120+ MB of eagerly decompressed
    // shader variants permanently pinned in RAM.
    if let Some(base_dir) = android_app.internal_data_path() {
        // Drop the probe handle before reuse/extraction so we never hold an extra AAsset open.
        drop(asset);
        let data_dir = base_dir.join("unbound");
        match open_or_extract_lazy_shader_bundle(
            &data_dir,
            build_id,
            asset_len,
            |dst| {
                crate::asset_pack::extract_android_asset_to_file(
                    android_app,
                    "unbound/shaders.ushader",
                    dst,
                )
            },
            |dst| install_precompiled_bundle_file(dst, unity_version),
            crate::android_log_warn,
        ) {
            LazyShaderBundleOutcome::Opened {
                shaders,
                variants,
                reused,
            } => {
                crate::android_log_info(&format!(
                    "Unbound: opened lazy precompiled shader bundle (shaders={shaders}, variants={variants}, resident_variants={}, bytes={asset_len}, reused={reused}) in {}ms",
                    precompiled_resident_variant_count(),
                    t0.elapsed().as_millis(),
                ));
                return;
            }
            LazyShaderBundleOutcome::Vanished => return,
            LazyShaderBundleOutcome::Fallback => {}
        }
        // Re-open AAsset for in-memory fallback when extraction or lazy open failed.
        let Some(mut fallback_asset) = android_app.asset_manager().open(&cname) else {
            return;
        };
        match fallback_asset.buffer() {
            Ok(bytes) => match install_precompiled_bundle_bytes(bytes) {
                Ok((shaders, variants)) => {
                    crate::android_log_info(&format!(
                        "Unbound: loaded in-memory precompiled shader bundle fallback (shaders={shaders}, variants={variants}, bytes={}) in {}ms",
                        bytes.len(),
                        t0.elapsed().as_millis(),
                    ));
                }
                Err(err) => {
                    crate::android_log_error(&format!(
                        "Unbound: failed decoding shaders.ushader: {err:#}"
                    ));
                }
            },
            Err(err) => {
                crate::android_log_error(&format!(
                    "Unbound: failed reading shaders.ushader from APK: {err}"
                ));
            }
        }
        return;
    }

    match asset.buffer() {
        Ok(bytes) => match install_precompiled_bundle_bytes(bytes) {
            Ok((shaders, variants)) => {
                crate::android_log_info(&format!(
                    "Unbound: loaded precompiled shader bundle (shaders={shaders}, variants={variants}, bytes={}) in {}ms",
                    bytes.len(),
                    t0.elapsed().as_millis(),
                ));
            }
            Err(err) => {
                crate::android_log_error(&format!(
                    "Unbound: failed decoding shaders.ushader: {err:#}"
                ));
            }
        },
        Err(err) => {
            crate::android_log_error(&format!(
                "Unbound: failed reading shaders.ushader from APK: {err}"
            ));
        }
    }
}

/// Records the active `Shader.globalRenderPipeline` tag from submitted render commands so
/// host-side `shader-passes` queries match the renderer without blocking on the render thread.
pub(crate) fn set_render_pipeline_tag(tag: &str) {
    let mut holder = precompiled_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if holder.render_pipeline != tag {
        holder.render_pipeline.clear();
        holder.render_pipeline.push_str(tag);
        if let Some(resolver) = holder.resolver.as_mut() {
            resolver.set_pipeline(tag);
        }
    }
}

/// Lists all shader names present in the loaded `shaders.ushader` bundle.
pub fn precompiled_shader_names() -> Vec<String> {
    precompiled_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .shader_names
        .clone()
}

/// Looks up a shader GUID from the loaded `shaders.ushader` bundle.
pub fn precompiled_shader_guid(name: &str) -> Option<String> {
    precompiled_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .precompiled
        .as_ref()
        .and_then(|idx| idx.shader_guid(name))
        .map(str::to_string)
}

/// Uploads an imported texture directly into `GpuBackend` (called by `unbound_android_import_texture`).
pub fn upload_imported_texture(handle: u64, texture: owned::Texture) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        backend.upload_texture(handle, texture);
    }
    #[cfg(not(target_os = "android"))]
    let _ = (handle, texture);
}

/// Uploads a model mesh directly into `GpuBackend` (called by Android's `upload-model-mesh` RPC
/// to bypass C# JSON parsing and managed vertex/index array allocations for non-readable meshes).
pub fn upload_imported_mesh(handle: u64, mesh: owned::Mesh) {
    #[cfg(target_os = "android")]
    {
        if let Ok(mut sprite_cache) = unbound_world::sprite_batch::global_cache().write() {
            sprite_cache.remove_mesh(handle);
        }
        let backend = backend_arc();
        backend.upload_mesh(handle, mesh);
    }
    #[cfg(not(target_os = "android"))]
    let _ = (handle, mesh);
}

/// Dispatches rendering RPCs (`shader-passes`, `shader-list`, `shader-declarations`,
/// `compute-declarations`, `compute-kernel-threads`, `gpu-info`, `shader-warmup`,
/// `graphics-fence`, `texture-sampling-properties`, `texture-mipmap-limit`, `texture-sampler-state`).
pub fn handle_render_call(method: &str, request: &str) -> Option<Result<String>> {
    if method == "stage-profile-counters" {
        if request == "sync" {
            unbound_graphics::stage_profile::sync_burst_watermark();
        }
        let mut s = unbound_graphics::stage_profile::format_rpc_counters();
        let uc = crate::managed_host::current_udoc_pack_counters();
        use std::fmt::Write as _;
        let _ = write!(
            s,
            " udoc_reads={} udoc_hits={} udoc_misses={} udoc_uncached={} udoc_decompress_us={} udoc_bytes={}",
            uc.reads,
            uc.cache_hits,
            uc.cache_misses,
            uc.uncached_range_reads,
            uc.decompress_us,
            uc.bytes_decompressed,
        );
        return Some(Ok(s));
    }
    if method == "shader-list" {
        let names = precompiled_shader_names();
        return Some(Ok(serde_json::json!(names).to_string()));
    }
    if method == "gpu-info" {
        let info = gpu_identity_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let payload = match info {
            Some(g) => serde_json::json!({
                "available": true,
                "name": g.name,
                "vendor": g.vendor,
                "version": g.version,
                "vendorId": g.vendor_id,
                "deviceId": g.device_id,
                "memoryMb": g.memory_mb,
            }),
            None => serde_json::json!({ "available": false }),
        };
        return Some(Ok(payload.to_string()));
    }
    if matches!(
        method,
        "shader-declarations" | "compute-declarations" | "compute-kernel-threads"
    ) {
        let precompiled = precompiled_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .precompiled
            .clone();
        if let Some(res) = render_ffi::handle_precompiled_declarations_call(
            precompiled.as_deref(),
            method,
            request,
        ) {
            return Some(res);
        }
    }
    if method == "shader-passes" {
        let mut holder = precompiled_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(resolver) = holder.resolver.as_mut() {
            return Some(Ok(resolver.describe(request)));
        }
    }
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        if let Some(res) = render_ffi::handle_render_call(&backend, method, request) {
            return Some(res);
        }
    }
    None
}

/// Host-testable Android swapchain presentation policy derived from `QualitySettings.vSyncCount`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AndroidPresentPolicy {
    AutoVsync,
    AutoNoVsync,
}

#[cfg(target_os = "android")]
impl AndroidPresentPolicy {
    fn to_surface_mode(self) -> PresentMode {
        match self {
            Self::AutoVsync => PresentMode::AutoVsync,
            Self::AutoNoVsync => PresentMode::AutoNoVsync,
        }
    }
}

/// Maps `QualitySettings.vSyncCount` (`0..=4`) to the Android surface presentation policy:
/// `0` selects `AutoNoVsync` (`Immediate` -> `Mailbox` -> `Fifo` fallback in `SurfacePresenter`),
/// and any positive count selects `AutoVsync`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn android_present_policy_for_vsync_count(vsync_count: i32) -> AndroidPresentPolicy {
    if vsync_count <= 0 {
        AndroidPresentPolicy::AutoNoVsync
    } else {
        AndroidPresentPolicy::AutoVsync
    }
}

#[cfg(target_os = "android")]
struct AndroidRenderInitResult {
    resources: RenderResources,
    presenter: SurfacePresenter,
    renderer: UnityRenderer,
    backend_kind: wgpu::Backend,
    gpu_identity: AndroidGpuIdentity,
    surface_size: (u32, u32),
}

/// Initializes the Android GPU device, surface presenter, and `UnityRenderer` (called exclusively
/// inside `"Unbound Render"` in threaded mode, or on `android_main` when
/// `UNBOUND_ANDROID_DIRECT_RENDER=1` is set).
#[cfg(target_os = "android")]
#[allow(clippy::too_many_arguments)]
fn init_android_render_stack(
    window: Arc<Window>,
    physical_size: (u32, u32),
    cache_dir: Option<std::path::PathBuf>,
    backend_order: Vec<MobileBackend>,
    allow_software_vulkan: bool,
    surface_options: unbound_render::device::MobileSurfaceOptions,
    color_space: i32,
    android_app: AndroidApp,
    build_id: String,
    unity_version: String,
    shader_load: Option<std::thread::JoinHandle<()>>,
    backend: Arc<GpuBackend>,
    latest: Arc<Mutex<Option<Presented>>>,
    mode_label: &'static str,
) -> Result<AndroidRenderInitResult> {
    let gpu_span = unbound_graphics::stage_profile::StageSpan::begin();
    let (resources, surface) = select_mobile_backend(
        &backend_order,
        allow_software_vulkan,
        |mb| {
            let win = window.clone();
            let (resources, surface) =
                unbound_render::device::initialize_mobile_surface_renderer_with_options(
                    mb.to_wgpu(),
                    |instance| instance.create_surface(win).map_err(anyhow::Error::from),
                    cache_dir.as_deref(),
                    surface_options,
                )?;
            let meta = SelectedAdapterMeta {
                device_type: AdapterDeviceKind::from(resources.adapter_info.device_type),
                name: resources.adapter_info.name.clone(),
            };
            Ok(((resources, surface), meta))
        },
        |is_warn, msg| {
            if is_warn {
                crate::android_log_warn(msg);
            } else {
                crate::android_log_info(msg);
            }
        },
    )?;

    let backend_kind = resources.adapter_info.backend;
    let (renderer_id, device_type_name) = match backend_kind {
        wgpu::Backend::Vulkan => (unbound_plugin_api::RENDERER_VULKAN, "Vulkan"),
        _ => (unbound_plugin_api::RENDERER_OPENGLES30, "OpenGLES3"),
    };
    // Android's host-precompiled `shaders.ushader` bundle is compiled with Vulkan conventions
    // (reversed-Z and top-down wgpu NDC, which wgpu's GL backend translates automatically),
    // so both Vulkan and GLES3 runtime paths must use `GraphicsDevice::Vulkan` conventions.
    // Shadow comparison strictness in `unbound_render` is gated on `adapter_info.backend ==
    // wgpu::Backend::Vulkan`, so GLES3 retains inclusive `GL_GEQUAL` shadow comparison.
    unbound_graphics::set_current_device(unbound_graphics::GraphicsDevice::Vulkan);
    plugins::init_graphics_interface(renderer_id);
    if backend_kind == wgpu::Backend::Vulkan {
        expose_vulkan_handles(&resources.device, &resources.queue);
    }

    let initial_present_mode =
        android_present_policy_for_vsync_count(unbound_mobile_runtime::rpc::vsync_count())
            .to_surface_mode();
    let prefer_srgb = color_space == 1;
    let presenter = SurfacePresenter::new_with_color_space(
        &resources,
        surface,
        physical_size,
        initial_present_mode,
        prefer_srgb,
    )?;
    let surface_size = presenter.surface_size();
    gpu_span.finish("gpu_device_init");

    if let Some(handle) = shader_load
        && handle.join().is_err()
    {
        crate::android_log_warn(
            "Unbound: background shader bundle loader panicked; retrying on render thread",
        );
        load_precompiled_shaders_from_apk(&android_app, &build_id, &unity_version);
    }

    // Every newly created `wgpu::Device` (initial launch, resume fallback, or Activity
    // recreation in the same process) clears `latest` so `present_frame` never binds a
    // `TextureView` created on a previous device.
    *latest.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let precompiled = precompiled_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .precompiled
        .clone();
    backend.set_gpu_upload_flusher(
        resources.device.clone(),
        resources.queue.clone(),
        backend_kind,
    );
    let (renderer, mut caps) = unbound_render::create_unity_renderer_with_color_space(
        &resources,
        &backend,
        &[],
        None,
        precompiled,
        latest,
        None,
        false,
        color_space,
    );
    // When the adapter cannot render to signed-normalized GBuffer normal targets
    // (`Rgba8Snorm`), cap `max_color_targets` to 4 so URP uses Forward rendering
    // instead of corrupting signed normals in a 5-MRT Deferred GBuffer.
    let snorm_renderable = resources
        .adapter
        .get_texture_format_features(wgpu::TextureFormat::Rgba8Snorm)
        .allowed_usages
        .contains(wgpu::TextureUsages::RENDER_ATTACHMENT);
    if !snorm_renderable {
        caps.max_color_targets = caps.max_color_targets.min(4);
    }
    GPU_SHADER_CAPS.store(caps.encode_shader_caps(), Ordering::Relaxed);
    crate::android_log_info(&format!(
        "Unbound: installed unified Android renderer (mode={mode_label}, backend={backend_kind:?}, max_color_targets={}, limits_bytes_per_sample={}, snorm_renderable={}, msaa_mask=0x{:x})",
        caps.max_color_targets,
        resources
            .device
            .limits()
            .max_color_attachment_bytes_per_sample,
        snorm_renderable,
        caps.msaa_sample_mask,
    ));

    let info = &resources.adapter_info;
    let memory_mb = query_android_gpu_memory_mb(&resources.device);
    let gpu_identity = AndroidGpuIdentity {
        device_type: device_type_name,
        name: info.name.clone(),
        vendor: gpu_vendor_name(info.vendor),
        version: if info.driver_info.is_empty() {
            format!("{:?}", info.backend)
        } else {
            info.driver_info.clone()
        },
        vendor_id: info.vendor as i32,
        device_id: info.device as i32,
        memory_mb,
    };
    set_gpu_identity(Some(gpu_identity.clone()));

    Ok(AndroidRenderInitResult {
        resources,
        presenter,
        renderer,
        backend_kind,
        gpu_identity,
        surface_size,
    })
}

/// Parses `UNBOUND_DIRECT_SWAPCHAIN` (`"0"` / `"false"` disables direct-to-swapchain rendering
/// for A/B testing; enabled by default).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn parse_direct_swapchain_env(value: Option<&str>) -> bool {
    match value.map(str::trim) {
        Some(v) if v == "0" || v.eq_ignore_ascii_case("false") => false,
        _ => true,
    }
}

#[cfg(target_os = "android")]
fn android_direct_swapchain_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        parse_direct_swapchain_env(std::env::var("UNBOUND_DIRECT_SWAPCHAIN").ok().as_deref())
    })
}

/// Swapchain presenter + GPU device resources owned exclusively on `"Unbound Render"`.
///
/// Keeping `SurfacePresenter` on the exact same thread as `UnityRenderer` enforces EGL's
/// single-thread `EGLContext` affinity (create, draw, blit, swap, suspend, recreate, and destroy
/// all run on `"Unbound Render"`).
/// Session-capped diagnostic log gate for direct-to-swapchain activation and fallback reasons.
///
/// Logs at most one active line and at most two distinct fallback reasons per session (initial
/// boot fallback reason + first distinct steady-state fallback reason if it changes), preventing
/// per-frame log spam on alternating frames while still exposing steady-state blockers when boot
/// frames hit a transient guard (e.g. `multi_or_zero_end_frames` or `size_mismatch`).
#[cfg(any(target_os = "android", test))]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct DirectSwapchainLogGate {
    logged_direct_active: bool,
    logged_fallback_reasons: [Option<&'static str>; 2],
}

#[cfg(any(target_os = "android", test))]
impl DirectSwapchainLogGate {
    #[inline]
    fn should_log_active(&mut self) -> bool {
        if self.logged_direct_active {
            false
        } else {
            self.logged_direct_active = true;
            true
        }
    }

    #[inline]
    fn should_log_fallback(&mut self, reason: &'static str) -> bool {
        for slot in &mut self.logged_fallback_reasons {
            match slot {
                Some(existing) if *existing == reason => return false,
                None => {
                    *slot = Some(reason);
                    return true;
                }
                _ => {}
            }
        }
        false
    }
}

#[cfg(target_os = "android")]
struct AndroidRenderThreadPresenter {
    presenter: Option<SurfacePresenter>,
    resources: RenderResources,
    latest: Arc<Mutex<Option<Presented>>>,
    telemetry: Arc<PresentTelemetry>,
    screen_readback_requested: Arc<AtomicBool>,
    direct_swapchain_enabled: bool,
    direct_log_gate: DirectSwapchainLogGate,
}

#[cfg(target_os = "android")]
impl AndroidRenderThreadPresenter {
    fn sync_present_mode(&mut self) {
        if let Some(sp) = self.presenter.as_mut() {
            let desired =
                android_present_policy_for_vsync_count(unbound_mobile_runtime::rpc::vsync_count())
                    .to_surface_mode();
            sp.set_present_mode(desired);
        }
    }

    fn record_presented_frame(&self, pres_us: u64) {
        let count = self.telemetry.record_present(pres_us);
        if count == 1 {
            unbound_graphics::stage_profile::emit_first_frame_present(pres_us as f64 / 1000.0);
        }
    }

    fn present_latest(&mut self) {
        let Some(sp) = self.presenter.as_mut() else {
            return;
        };
        if !sp.has_surface() {
            return;
        }
        let desired =
            android_present_policy_for_vsync_count(unbound_mobile_runtime::rpc::vsync_count())
                .to_surface_mode();
        sp.set_present_mode(desired);
        let frame = self
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let t0 = std::time::Instant::now();
        if sp.present_frame_direct(frame.as_ref()) {
            let pres_us = t0.elapsed().as_micros() as u64;
            self.record_presented_frame(pres_us);
        }
    }
}

#[cfg(target_os = "android")]
impl RenderThreadPresenter<UnityRenderer> for AndroidRenderThreadPresenter {
    fn on_before_execute(
        &mut self,
        renderer: &mut UnityRenderer,
        commands: &CommandBatch,
        end_frames: usize,
    ) {
        if !self.direct_swapchain_enabled || self.screen_readback_requested.load(Ordering::Acquire)
        {
            renderer.set_direct_swapchain_target(None);
            return;
        }
        self.sync_present_mode();
        let Some(sp) = self.presenter.as_mut() else {
            renderer.set_direct_swapchain_target(None);
            return;
        };
        if !sp.has_surface() {
            renderer.set_direct_swapchain_target(None);
            return;
        }
        match renderer.plan_direct_swapchain(commands, end_frames) {
            Ok(plan) => match sp.begin_direct_frame(plan, true, true) {
                Ok(target) => {
                    renderer.set_direct_swapchain_target(Some(target));
                    if self.direct_log_gate.should_log_active() {
                        crate::android_log_info(&format!(
                            "Unbound: direct-to-swapchain active ({}x{}, format={:?}, color_space={})",
                            plan.size.0, plan.size.1, plan.expected_format, plan.color_space
                        ));
                    }
                    return;
                }
                Err(reject) => {
                    renderer.set_direct_swapchain_target(None);
                    if self.direct_log_gate.should_log_fallback(reject.reason) {
                        crate::android_log_info(&format!(
                            "Unbound: direct-to-swapchain using offscreen present fallback (stage=surface, reason={}, surface_size={}x{}, screen_size={}x{}, surface_format={:?}, expected_format={:?})",
                            reject.reason,
                            reject.surface_size.0,
                            reject.surface_size.1,
                            reject.screen_size.0,
                            reject.screen_size.1,
                            reject.surface_format,
                            reject.expected_format
                        ));
                    }
                    return;
                }
            },
            Err(reason) => {
                renderer.set_direct_swapchain_target(None);
                if self.direct_log_gate.should_log_fallback(reason) {
                    let (screen_size, color_space) =
                        renderer.batch_screen_spec_or_current(commands);
                    let surface_size = sp.surface_size();
                    let surface_format = sp.surface_format();
                    let expected_format = renderer.expected_screen_view_format(color_space);
                    crate::android_log_info(&format!(
                        "Unbound: direct-to-swapchain using offscreen present fallback (stage=plan, reason={}, surface_size={}x{}, screen_size={}x{}, surface_format={:?}, expected_format={:?})",
                        reason,
                        surface_size.0,
                        surface_size.1,
                        screen_size.0,
                        screen_size.1,
                        surface_format,
                        expected_format
                    ));
                }
            }
        }
    }

    fn on_end_frame(&mut self, renderer: &mut UnityRenderer, _end_frames: usize) {
        if let Some(sp) = self.presenter.as_mut()
            && sp.has_active_direct_frame()
        {
            let t0 = std::time::Instant::now();
            if sp.present_direct_frame(renderer.frame_number()) {
                let pres_us = t0.elapsed().as_micros() as u64;
                self.record_presented_frame(pres_us);
            }
            return;
        }
        self.present_latest();
    }

    fn on_before_renderer_drop(&mut self) {
        // Release the previous frame's `wgpu::TextureView` (`Presented.color`) AND destroy
        // `EGLSurface` / `VkSurfaceKHR` (and its `Arc<Window>`) on `"Unbound Render"` strictly
        // BEFORE `UnityRenderer` and `RenderResources` drop so the old `wgpu::Device` /
        // `EGLContext` is never kept alive past thread exit.
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.presenter = None;
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

#[cfg(target_os = "android")]
impl Drop for AndroidRenderThreadPresenter {
    fn drop(&mut self) {
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.presenter = None;
        if self.resources.adapter_info.backend == wgpu::Backend::Vulkan {
            plugins::vulkan::detach_device();
        }
    }
}

#[cfg(target_os = "android")]
enum AndroidRenderMode {
    /// Dedicated `"Unbound Render"` thread owns `UnityRenderer`, `SurfacePresenter`, and
    /// `RenderResources` (default on Android GLES and Vulkan).
    Threaded {
        backend: Arc<GpuBackend>,
        telemetry: Arc<PresentTelemetry>,
        surface_size: Arc<AtomicSurfaceSize>,
    },
    /// Legacy single-threaded `android_main` escape hatch (`UNBOUND_ANDROID_DIRECT_RENDER=1`).
    Direct {
        backend: Arc<GpuBackend>,
        presenter: Option<SurfacePresenter>,
        resources: RenderResources,
        latest: Arc<Mutex<Option<Presented>>>,
        telemetry: Arc<PresentTelemetry>,
    },
}

/// Unified Android surface + `unbound-render` host driven by `UnboundAndroidApp`.
#[cfg(target_os = "android")]
pub struct AndroidUnifiedRenderer {
    mode: AndroidRenderMode,
    backend_kind: wgpu::Backend,
    gpu_identity: AndroidGpuIdentity,
}

#[cfg(target_os = "android")]
impl AndroidUnifiedRenderer {
    pub fn new(
        window: Arc<Window>,
        android_app: &AndroidApp,
        manifest: &AndroidPackManifest,
        prefetched_shaders: Option<std::thread::JoinHandle<()>>,
    ) -> Result<Self> {
        // Start opening `shaders.ushader` on a background thread if not already prefetched in
        // `android_main` so streaming extraction and TOC indexing overlap with Vulkan/GLES3
        // device and surface initialization.
        let shader_load = prefetched_shaders.or_else(|| {
            (!precompiled_shaders_loaded()).then(|| {
                spawn_precompiled_shader_load(
                    android_app.clone(),
                    manifest.build_id.clone(),
                    manifest.unity_version.clone(),
                )
            })
        });

        // Query physical window dimensions on `android_main` before handing `Arc<Window>` to
        // `"Unbound Render"`, so the render thread never calls back into winit/JNI queries.
        let size = window.inner_size();
        let physical_size = (size.width.max(1), size.height.max(1));
        let cache_dir = android_app.internal_data_path();
        let backend_order = effective_backend_order(&manifest.graphics_apis);
        let allow_software_vulkan = unbound_render::device::software_gpu();
        let surface_options = unbound_render::device::MobileSurfaceOptions {
            use_32_bit_display_buffer: manifest.use_32_bit_display_buffer,
        };
        let color_space = manifest.color_space;
        let build_id = manifest.build_id.clone();
        let unity_version = manifest.unity_version.clone();
        let app_clone = android_app.clone();
        let backend = backend_arc();
        let latest = latest_arc();

        if android_direct_render_enabled() {
            backend.enable_direct_mode();
            let init = init_android_render_stack(
                window,
                physical_size,
                cache_dir,
                backend_order,
                allow_software_vulkan,
                surface_options,
                color_space,
                app_clone,
                build_id,
                unity_version,
                shader_load,
                Arc::clone(&backend),
                Arc::clone(&latest),
                "direct",
            )?;
            backend.install(init.renderer);
            return Ok(Self {
                mode: AndroidRenderMode::Direct {
                    backend,
                    presenter: Some(init.presenter),
                    resources: init.resources,
                    latest,
                    telemetry: Arc::new(PresentTelemetry::default()),
                },
                backend_kind: init.backend_kind,
                gpu_identity: init.gpu_identity,
            });
        }

        let telemetry = Arc::new(PresentTelemetry::default());
        let rt_telemetry = Arc::clone(&telemetry);
        let rt_backend = Arc::clone(&backend);
        let rt_latest = Arc::clone(&latest);
        let rt_screen_readback = backend.screen_readback_requested();
        let direct_swapchain_enabled = android_direct_swapchain_enabled();
        let (backend_kind, gpu_identity, surface_size_vals) =
            backend.install_on_render_thread(move || {
                let init = init_android_render_stack(
                    window,
                    physical_size,
                    cache_dir,
                    backend_order,
                    allow_software_vulkan,
                    surface_options,
                    color_space,
                    app_clone,
                    build_id,
                    unity_version,
                    shader_load,
                    rt_backend,
                    Arc::clone(&rt_latest),
                    "threaded",
                )?;
                let rt_presenter = AndroidRenderThreadPresenter {
                    presenter: Some(init.presenter),
                    resources: init.resources,
                    latest: rt_latest,
                    telemetry: rt_telemetry,
                    screen_readback_requested: rt_screen_readback,
                    direct_swapchain_enabled,
                    direct_log_gate: DirectSwapchainLogGate::default(),
                };
                Ok::<_, anyhow::Error>((
                    init.renderer,
                    Box::new(rt_presenter) as Box<dyn RenderThreadPresenter<UnityRenderer>>,
                    (init.backend_kind, init.gpu_identity, init.surface_size),
                ))
            })?;

        let surface_size = Arc::new(AtomicSurfaceSize::new(
            surface_size_vals.0,
            surface_size_vals.1,
        ));
        Ok(Self {
            mode: AndroidRenderMode::Threaded {
                backend,
                telemetry,
                surface_size,
            },
            backend_kind,
            gpu_identity,
        })
    }

    pub fn backend(&self) -> wgpu::Backend {
        self.backend_kind
    }

    pub fn gpu_identity(&self) -> &AndroidGpuIdentity {
        &self.gpu_identity
    }

    pub fn surface_size(&self) -> (u32, u32) {
        match &self.mode {
            AndroidRenderMode::Threaded { surface_size, .. } => surface_size.load(),
            AndroidRenderMode::Direct { presenter, .. } => presenter
                .as_ref()
                .map_or((1, 1), SurfacePresenter::surface_size),
        }
    }

    pub fn flush(&self) {
        match &self.mode {
            AndroidRenderMode::Threaded { backend, .. }
            | AndroidRenderMode::Direct { backend, .. } => backend.flush(),
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        match &mut self.mode {
            AndroidRenderMode::Threaded {
                backend,
                surface_size,
                ..
            } => {
                surface_size.store(w, h);
                backend.post_with_presenter(move |_renderer, presenter| {
                    if let Some(p) = presenter.and_then(|p| {
                        p.as_any_mut()
                            .downcast_mut::<AndroidRenderThreadPresenter>()
                    }) && let Some(sp) = p.presenter.as_mut()
                    {
                        sp.resize(w, h);
                    }
                });
            }
            AndroidRenderMode::Direct { presenter, .. } => {
                if let Some(sp) = presenter.as_mut() {
                    sp.resize(w, h);
                }
            }
        }
    }

    /// Synchronous barrier that drains any in-flight frame, notifies plugins of surface loss,
    /// and destroys `EGLSurface` / `VkSurfaceKHR` on `"Unbound Render"` before `suspended()`
    /// drops `self.window`.
    pub fn suspend_surface(&mut self) {
        match &mut self.mode {
            AndroidRenderMode::Threaded { backend, .. } => {
                let _ = backend.call_with_presenter(|renderer, presenter| {
                    renderer.set_direct_swapchain_target(None);
                    renderer.flush_deferred();
                    plugins::notify_before_reset();
                    if let Some(p) = presenter.and_then(|p| {
                        p.as_any_mut()
                            .downcast_mut::<AndroidRenderThreadPresenter>()
                    }) && let Some(sp) = p.presenter.as_mut()
                    {
                        sp.suspend_surface();
                    }
                });
            }
            AndroidRenderMode::Direct { presenter, .. } => {
                plugins::notify_before_reset();
                if let Some(sp) = presenter.as_mut() {
                    sp.suspend_surface();
                }
            }
        }
    }

    /// Synchronous barrier that creates a fresh `wgpu::Surface` and reconfigures
    /// `SurfacePresenter` on `"Unbound Render"`, then notifies plugins of reset completion.
    pub fn recreate_surface(&mut self, window: Arc<Window>) -> Result<()> {
        let size = window.inner_size();
        let physical_size = (size.width.max(1), size.height.max(1));
        match &mut self.mode {
            AndroidRenderMode::Threaded {
                backend,
                surface_size,
                ..
            } => {
                let result = backend.call_with_presenter(move |_renderer, presenter| {
                    let p = presenter
                        .and_then(|p| {
                            p.as_any_mut()
                                .downcast_mut::<AndroidRenderThreadPresenter>()
                        })
                        .ok_or_else(|| {
                            anyhow::anyhow!("Android render-thread presenter is not installed")
                        })?;
                    let sp = p
                        .presenter
                        .as_mut()
                        .ok_or_else(|| anyhow::anyhow!("SurfacePresenter already torn down"))?;
                    // Drop any still-live surface before attaching a new one to `ANativeWindow`
                    // so consecutive `resumed()` callbacks without an intervening `suspended()`
                    // never fail with `EGL_BAD_ALLOC`.
                    sp.suspend_surface();
                    let surface = p.resources.instance.create_surface(window)?;
                    p.sync_present_mode();
                    let sp = p
                        .presenter
                        .as_mut()
                        .ok_or_else(|| anyhow::anyhow!("SurfacePresenter already torn down"))?;
                    sp.recreate_surface(surface, physical_size)?;
                    let new_size = sp.surface_size();
                    plugins::notify_after_reset();
                    Ok::<(u32, u32), anyhow::Error>(new_size)
                });
                match result {
                    Some(Ok((w, h))) => {
                        surface_size.store(w, h);
                        Ok(())
                    }
                    Some(Err(err)) => Err(err),
                    None => Err(anyhow::anyhow!("Android render thread stopped")),
                }
            }
            AndroidRenderMode::Direct {
                presenter,
                resources,
                ..
            } => {
                let sp = presenter
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("SurfacePresenter already torn down"))?;
                sp.suspend_surface();
                let surface = resources.instance.create_surface(window)?;
                let desired = android_present_policy_for_vsync_count(
                    unbound_mobile_runtime::rpc::vsync_count(),
                )
                .to_surface_mode();
                sp.set_present_mode(desired);
                sp.recreate_surface(surface, physical_size)?;
                plugins::notify_after_reset();
                Ok(())
            }
        }
    }

    /// Returns `(presented_frames_delta, present_us_delta)` for `frame_perf` telemetry.
    ///
    /// In threaded mode (default), `"Unbound Render"` presents each frame immediately after
    /// `Command::EndFrame` execution, so this is a wait-free atomic telemetry check on
    /// `android_main` (with zero EGL calls). In direct mode (`UNBOUND_ANDROID_DIRECT_RENDER=1`),
    /// presents synchronously on `android_main`.
    pub fn render_frame(&mut self, managed_active: bool) -> Result<(u64, u64)> {
        match &mut self.mode {
            AndroidRenderMode::Threaded {
                backend, telemetry, ..
            } => {
                if !managed_active {
                    // Without a managed tick to overlap, wait synchronously on the present so
                    // `RenderQueue` cannot accumulate unbounded requests on slow swapchains.
                    let _ = backend.call_with_presenter(|_renderer, presenter| {
                        if let Some(p) = presenter.and_then(|p| {
                            p.as_any_mut()
                                .downcast_mut::<AndroidRenderThreadPresenter>()
                        }) {
                            p.present_latest();
                        }
                    });
                }
                Ok(telemetry.take_window())
            }
            AndroidRenderMode::Direct {
                presenter,
                latest,
                telemetry,
                ..
            } => {
                let Some(sp) = presenter.as_mut() else {
                    return Ok((0, 0));
                };
                let desired = android_present_policy_for_vsync_count(
                    unbound_mobile_runtime::rpc::vsync_count(),
                )
                .to_surface_mode();
                sp.set_present_mode(desired);
                let frame = latest.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let t0 = std::time::Instant::now();
                if sp.present_frame_direct(frame.as_ref()) {
                    let pres_us = t0.elapsed().as_micros() as u64;
                    let count = telemetry.record_present(pres_us);
                    if count == 1 {
                        unbound_graphics::stage_profile::emit_first_frame_present(
                            pres_us as f64 / 1000.0,
                        );
                    }
                    Ok(telemetry.take_window())
                } else {
                    Ok((0, 0))
                }
            }
        }
    }
}

#[cfg(target_os = "android")]
impl Drop for AndroidUnifiedRenderer {
    fn drop(&mut self) {
        match &mut self.mode {
            AndroidRenderMode::Threaded { backend, .. } => {
                // Drains FIFO, drops `SurfacePresenter` (destroying `EGLSurface`) BEFORE
                // dropping `UnityRenderer` / `RenderResources`, and joins `"Unbound Render"`
                // cleanly before `UnboundAndroidApp` drops `self.window`.
                backend.shutdown_render_thread();
            }
            AndroidRenderMode::Direct {
                presenter,
                latest,
                resources,
                ..
            } => {
                *latest.lock().unwrap_or_else(|e| e.into_inner()) = None;
                *presenter = None;
                if resources.adapter_info.backend == wgpu::Backend::Vulkan {
                    plugins::vulkan::detach_device();
                }
            }
        }
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MobileBackend {
    Vulkan,
    Gl,
}

#[cfg(target_os = "android")]
impl MobileBackend {
    fn to_wgpu(self) -> wgpu::Backends {
        match self {
            Self::Vulkan => wgpu::Backends::VULKAN,
            Self::Gl => wgpu::Backends::GL,
        }
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdapterDeviceKind {
    Cpu,
    IntegratedGpu,
    DiscreteGpu,
    VirtualGpu,
    Other,
}

#[cfg(target_os = "android")]
impl From<wgpu::DeviceType> for AdapterDeviceKind {
    fn from(dt: wgpu::DeviceType) -> Self {
        match dt {
            wgpu::DeviceType::Cpu => Self::Cpu,
            wgpu::DeviceType::IntegratedGpu => Self::IntegratedGpu,
            wgpu::DeviceType::DiscreteGpu => Self::DiscreteGpu,
            wgpu::DeviceType::VirtualGpu => Self::VirtualGpu,
            wgpu::DeviceType::Other => Self::Other,
        }
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn select_backend_order(apis: &[String]) -> Vec<MobileBackend> {
    let mut order = Vec::new();
    for api in apis {
        let b = match api.to_ascii_lowercase().as_str() {
            "vulkan" => Some(MobileBackend::Vulkan),
            "opengles3" | "gles3" | "gles" | "opengl" => Some(MobileBackend::Gl),
            _ => None,
        };
        if let Some(b) = b
            && !order.contains(&b)
        {
            order.push(b);
        }
    }
    if order.is_empty() {
        vec![MobileBackend::Vulkan, MobileBackend::Gl]
    } else {
        order
    }
}

/// Computes the Android backend attempt order from the manifest's `graphics_apis`:
/// promotes Vulkan ahead of OpenGL ES when both are enabled (for native reversed-Z, MSAA,
/// and direct SPIR-V without GLES translation overhead), while preserving single-API configs.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn effective_backend_order(apis: &[String]) -> Vec<MobileBackend> {
    let mut backend_order = select_backend_order(apis);
    if backend_order.contains(&MobileBackend::Vulkan)
        && backend_order.first() != Some(&MobileBackend::Vulkan)
    {
        backend_order.retain(|b| *b != MobileBackend::Vulkan);
        backend_order.insert(0, MobileBackend::Vulkan);
    }
    backend_order
}

/// Returns `true` when `device_type` or `adapter_name` identifies a CPU software rasterizer
/// (such as SwiftShader or Mesa llvmpipe).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn is_software_adapter(device_type: AdapterDeviceKind, adapter_name: &str) -> bool {
    if device_type == AdapterDeviceKind::Cpu {
        return true;
    }
    let lower = adapter_name.to_ascii_lowercase();
    lower.contains("swiftshader") || lower.contains("llvmpipe")
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Debug, Clone)]
struct SelectedAdapterMeta {
    device_type: AdapterDeviceKind,
    name: String,
}

/// Attempts mobile GPU backends in `backend_order`, skipping a CPU software Vulkan adapter
/// when `Gl` (GLES3) is also available in `backend_order` and software Vulkan was not explicitly
/// requested.
///
/// Any rejected software device/surface is dropped before attempting the next backend so
/// Android's `ANativeWindow` is never bound to Vulkan and EGL simultaneously. Falls back to
/// the CPU software Vulkan adapter only if `Gl` also fails or is itself software-only.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn select_mobile_backend<T, F, L>(
    backend_order: &[MobileBackend],
    allow_software_vulkan: bool,
    mut try_create: F,
    mut log: L,
) -> Result<T>
where
    F: FnMut(MobileBackend) -> Result<(T, SelectedAdapterMeta)>,
    L: FnMut(bool, &str),
{
    let mut deferred_software_vulkan = false;
    let mut last_err: Option<anyhow::Error> = None;

    for (idx, &backend) in backend_order.iter().enumerate() {
        let has_later_gl = !allow_software_vulkan
            && backend == MobileBackend::Vulkan
            && backend_order[idx + 1..].contains(&MobileBackend::Gl);
        match try_create(backend) {
            Ok((candidate, meta)) => {
                let is_sw = is_software_adapter(meta.device_type, &meta.name);
                if has_later_gl && is_sw {
                    log(
                        true,
                        &format!(
                            "Unbound: skipping CPU software Vulkan adapter '{}' ({:?}); trying hardware OpenGLES3 first",
                            meta.name, meta.device_type
                        ),
                    );
                    // Drop Vulkan surface/device before trying EGL on the same ANativeWindow.
                    drop(candidate);
                    deferred_software_vulkan = true;
                    continue;
                }
                if backend == MobileBackend::Gl && is_sw && deferred_software_vulkan {
                    log(
                        true,
                        &format!(
                            "Unbound: OpenGLES3 adapter '{}' ({:?}) is also software-only; falling back to Vulkan",
                            meta.name, meta.device_type
                        ),
                    );
                    drop(candidate);
                    match try_create(MobileBackend::Vulkan) {
                        Ok((vk_fallback, vk_meta)) => {
                            log(
                                true,
                                &format!(
                                    "Unbound: using last-resort software Vulkan adapter '{}' ({:?})",
                                    vk_meta.name, vk_meta.device_type
                                ),
                            );
                            return Ok(vk_fallback);
                        }
                        Err(vk_err) => {
                            log(
                                true,
                                &format!(
                                    "Unbound: software Vulkan fallback failed ({vk_err:#}); retrying software OpenGLES3"
                                ),
                            );
                            return try_create(MobileBackend::Gl).map(|(gl, _)| gl);
                        }
                    }
                }
                if backend == MobileBackend::Gl && deferred_software_vulkan {
                    log(
                        false,
                        &format!(
                            "Unbound: selected hardware OpenGLES3 adapter '{}' ({:?}) over CPU software Vulkan",
                            meta.name, meta.device_type
                        ),
                    );
                }
                return Ok(candidate);
            }
            Err(err) => {
                log(
                    true,
                    &format!("Unbound: mobile backend {backend:?} unavailable: {err:#}"),
                );
                last_err = Some(err);
            }
        }
    }

    if deferred_software_vulkan {
        log(
            true,
            "Unbound: OpenGLES3 unavailable after skipping CPU software Vulkan; falling back to Vulkan",
        );
        match try_create(MobileBackend::Vulkan) {
            Ok((vk_fallback, vk_meta)) => {
                log(
                    true,
                    &format!(
                        "Unbound: using last-resort software Vulkan adapter '{}' ({:?})",
                        vk_meta.name, vk_meta.device_type
                    ),
                );
                return Ok(vk_fallback);
            }
            Err(vk_err) => {
                last_err = Some(vk_err);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no compatible Android GPU backend")))
}

#[cfg(target_os = "android")]
fn query_android_gpu_memory_mb(device: &wgpu::Device) -> u32 {
    use ash::vk;
    use wgpu::hal::api::Vulkan;

    let Some(hal) = (unsafe { device.as_hal::<Vulkan>() }) else {
        return 1024;
    };
    let props = unsafe {
        hal.shared_instance()
            .raw_instance()
            .get_physical_device_memory_properties(hal.raw_physical_device())
    };
    let mut device_local_bytes = 0u64;
    for i in 0..(props.memory_heap_count as usize).min(props.memory_heaps.len()) {
        let heap = props.memory_heaps[i];
        if heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL) {
            device_local_bytes = device_local_bytes.saturating_add(heap.size);
        }
    }
    if device_local_bytes > 0 {
        (device_local_bytes / (1024 * 1024)).clamp(256, i32::MAX as u64) as u32
    } else {
        1024
    }
}

#[cfg(target_os = "android")]
fn expose_vulkan_handles(device: &wgpu::Device, queue: &wgpu::Queue) {
    use ash::vk;
    use plugins::vulkan::UnityVulkanInstance;
    use wgpu::hal::api::Vulkan;

    let Some(hal) = (unsafe { device.as_hal::<Vulkan>() }) else {
        return;
    };
    let Some(queue_hal) = (unsafe { queue.as_hal::<Vulkan>() }) else {
        return;
    };
    let raw_device = hal.raw_device().clone();
    let family = hal.queue_family_index();
    let pipeline_cache =
        unsafe { raw_device.create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None) }
            .unwrap_or_default();
    let command_pool = unsafe {
        raw_device.create_command_pool(
            &vk::CommandPoolCreateInfo::default()
                .queue_family_index(family)
                .flags(vk::CommandPoolCreateFlags::TRANSIENT),
            None,
        )
    }
    .unwrap_or_default();

    let shared = hal.shared_instance();
    let handles = UnityVulkanInstance {
        pipeline_cache,
        instance: shared.raw_instance().handle(),
        physical_device: hal.raw_physical_device(),
        device: raw_device.handle(),
        graphics_queue: queue_hal.as_raw(),
        get_instance_proc_addr: Some(shared.entry().static_fn().get_instance_proc_addr),
        queue_family_index: family,
        reserved: [0; 8],
    };
    plugins::vulkan::attach_device(raw_device, command_pool, pipeline_cache);
    plugins::vulkan::provide(handles);
}

// =========================================================================
// C ABI exports wired directly into Unbound.AndroidHost's NativeApi table
// =========================================================================

/// Direct Rust-to-Rust draw-table command sink registered with `unbound_world::draw_table`.
#[cfg(target_os = "android")]
pub(crate) extern "C" fn submit_direct_world_stream(bytes: *const u8, len: usize) -> u32 {
    if bytes.is_null() || len == 0 {
        return 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len) };
    let backend = backend_arc();
    render_ffi::submit_direct_world_stream(backend.as_ref(), slice)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_submit_commands(bytes: *const u8, length: i64) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        if let Some(tag) =
            unsafe { render_ffi::submit_commands_with_pipeline(&backend, bytes, length) }
        {
            set_render_pipeline_tag(&tag);
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = (bytes, length);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_submit_commands_ex(
    bytes: *const u8,
    length: i64,
    end_frames: i32,
    flags: u32,
) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        if let Some(tag) = unsafe {
            render_ffi::submit_commands_ex_with_pipeline(&backend, bytes, length, end_frames, flags)
        } {
            set_render_pipeline_tag(&tag);
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = (bytes, length, end_frames, flags);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_upload_mesh(handle: u64, mesh: *const MeshPacket) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        unsafe { render_ffi::upload_mesh(&backend, handle, mesh) };
    }
    #[cfg(not(target_os = "android"))]
    let _ = (handle, mesh);
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_release_mesh(handle: u64) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::release_mesh(&backend, handle);
    }
    #[cfg(not(target_os = "android"))]
    let _ = handle;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_upload_texture(
    handle: u64,
    texture: *const TexturePacket,
) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        unsafe { render_ffi::upload_texture(&backend, handle, texture) };
    }
    #[cfg(not(target_os = "android"))]
    let _ = (handle, texture);
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_release_texture(handle: u64) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::release_texture(&backend, handle);
    }
    #[cfg(not(target_os = "android"))]
    let _ = handle;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_update_material(
    handle: u64,
    material: *const MaterialPacket,
) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        unsafe { render_ffi::update_material(&backend, handle, material) };
    }
    #[cfg(not(target_os = "android"))]
    let _ = (handle, material);
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_release_material(handle: u64) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::release_material(&backend, handle);
    }
    #[cfg(not(target_os = "android"))]
    let _ = handle;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_read_pixels(
    texture: u64,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    float: i32,
    out: *mut crate::managed_host::NativeBuffer,
) -> i32 {
    if out.is_null() {
        return 0;
    }
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        if let Some(bytes) =
            render_ffi::read_pixels(&backend, texture, x, y, width, height, float != 0)
        {
            unsafe { *out = crate::managed_host::NativeBuffer::from_vec(bytes) };
            return 1;
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = (texture, x, y, width, height, float);
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_read_texture(
    texture: u64,
    mip: i32,
    layer: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    flags: i32,
    out: *mut crate::managed_host::NativeBuffer,
) -> i32 {
    if out.is_null() {
        return 0;
    }
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        if let Some(bytes) =
            render_ffi::read_texture(&backend, texture, mip, layer, x, y, width, height, flags)
        {
            unsafe { *out = crate::managed_host::NativeBuffer::from_vec(bytes) };
            return 1;
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = (texture, mip, layer, x, y, width, height, flags);
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_read_buffer(
    buffer: u64,
    offset: i64,
    size: i64,
    out: *mut crate::managed_host::NativeBuffer,
) -> i32 {
    if out.is_null() {
        return 0;
    }
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        if let Some(bytes) = render_ffi::read_buffer(&backend, buffer, offset, size) {
            unsafe { *out = crate::managed_host::NativeBuffer::from_vec(bytes) };
            return 1;
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = (buffer, offset, size);
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_gpu_shader_caps() -> u32 {
    GPU_SHADER_CAPS.load(Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_native_texture(texture: u64, depth: i32) -> u64 {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::native_texture(&backend, texture, depth != 0)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (texture, depth);
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_external_texture(
    texture: u64,
    native: u64,
    info: *const ExternalTextureInfo,
    out: *mut crate::managed_host::NativeBuffer,
) -> i32 {
    if !out.is_null() {
        unsafe { *out = crate::managed_host::NativeBuffer::empty() };
    }
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        match unsafe { render_ffi::external_texture(&backend, texture, native, info) } {
            Ok(()) => 0,
            Err(err) => {
                if !out.is_null() {
                    unsafe { *out = crate::managed_host::NativeBuffer::from_vec(err.into_bytes()) };
                }
                1
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (texture, native, info);
        if !out.is_null() {
            unsafe {
                *out = crate::managed_host::NativeBuffer::from_vec(
                    b"external textures are only supported on Android Vulkan/GLES".to_vec(),
                );
            }
        }
        1
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_read_buffer_async(buffer: u64, offset: i64, size: i64) -> u64 {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::read_buffer_async(&backend, buffer, offset, size)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (buffer, offset, size);
        0
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn unbound_android_read_texture_async(
    texture: u64,
    mip: i32,
    layer: i32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    flags: i32,
) -> u64 {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::read_texture_async(&backend, texture, mip, layer, x, y, width, height, flags)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (texture, mip, layer, x, y, width, height, flags);
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_poll_async_readbacks() {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::poll_async_readbacks(&backend);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_try_take_async_readback(
    id: u64,
    out: *mut crate::managed_host::NativeBuffer,
) -> i32 {
    if id == 0 || out.is_null() {
        return -1;
    }
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        match render_ffi::try_take_async_readback(&backend, id) {
            unbound_render::protocol::AsyncReadbackPoll::Pending => 0,
            unbound_render::protocol::AsyncReadbackPoll::Ready(bytes) => {
                unsafe { *out = crate::managed_host::NativeBuffer::from_vec(bytes) };
                1
            }
            unbound_render::protocol::AsyncReadbackPoll::Error => -1,
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = id;
        -1
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_wait_async_readback(
    id: u64,
    out: *mut crate::managed_host::NativeBuffer,
) -> i32 {
    if id == 0 || out.is_null() {
        return 0;
    }
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        if let Some(bytes) = render_ffi::wait_async_readback(&backend, id) {
            unsafe { *out = crate::managed_host::NativeBuffer::from_vec(bytes) };
            return 1;
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = id;
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_cancel_async_readback(id: u64) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::cancel_async_readback(&backend, id);
    }
    #[cfg(not(target_os = "android"))]
    let _ = id;
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_gpu_submitted_frame_id() -> u64 {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::gpu_submitted_frame_id(&backend)
    }
    #[cfg(not(target_os = "android"))]
    {
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_gpu_frame_time_ns(gpu_frame_id: u64) -> u64 {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::gpu_frame_time_ns(&backend, gpu_frame_id)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = gpu_frame_id;
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_graphics_fence_completed() -> u64 {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::graphics_fence_completed(&backend)
    }
    #[cfg(not(target_os = "android"))]
    {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_build_and_upload_particle_meshes_batch(
    request: *const c_void,
) -> u32 {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        unsafe { render_ffi::build_and_upload_particle_meshes_batch(&backend, request) }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = request;
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_build_and_upload_sprite_batch(
    items_ptr: *const c_void,
    item_count: u32,
    out_chunks_ptr: *mut c_void,
    max_chunks: u32,
) -> u32 {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        unsafe {
            render_ffi::build_and_upload_sprite_batch(
                &backend,
                items_ptr,
                item_count,
                out_chunks_ptr,
                max_chunks,
            )
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (items_ptr, item_count, out_chunks_ptr, max_chunks);
        0
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_sprite_batch_end_frame(release_all: i32) {
    #[cfg(target_os = "android")]
    {
        let backend = backend_arc();
        render_ffi::sprite_batch_end_frame(&backend, release_all != 0);
    }
    #[cfg(not(target_os = "android"))]
    let _ = release_all;
}

#[cfg(test)]
mod selection_rules_tests {
    use super::{
        AdapterDeviceKind, AndroidPresentPolicy, AtomicSurfaceSize, LazyShaderBundleOutcome,
        MobileBackend, PresentTelemetry, SelectedAdapterMeta, android_direct_render_env,
        android_present_policy_for_vsync_count, effective_backend_order, is_software_adapter,
        open_or_extract_lazy_shader_bundle, select_mobile_backend,
        selection_rules_for_unity_version,
    };
    use std::cell::Cell;
    use std::rc::Rc;
    use unbound_shaders::shaderlab::SelectionRules;

    /// Tracks active surface handles to assert at most one surface is live on ANativeWindow
    /// during backend probing and fallback.
    struct TrackedSurface {
        backend: MobileBackend,
        active: Rc<Cell<usize>>,
    }

    impl TrackedSurface {
        fn new(backend: MobileBackend, active: Rc<Cell<usize>>) -> Self {
            let live = active.get() + 1;
            assert_eq!(
                live, 1,
                "attempted to connect a second surface while previous surface was still alive"
            );
            active.set(live);
            Self { backend, active }
        }
    }

    impl Drop for TrackedSurface {
        fn drop(&mut self) {
            self.active.set(self.active.get().saturating_sub(1));
        }
    }

    #[test]
    fn selection_rules_follow_measured_family() {
        assert_eq!(
            selection_rules_for_unity_version("6000.0.71f1"),
            Some(SelectionRules::Unity6000_0)
        );
        assert_eq!(
            selection_rules_for_unity_version("6000.0.5f1"),
            Some(SelectionRules::Unity6000_0)
        );
        assert_eq!(selection_rules_for_unity_version("6000.3.0f1"), None);
        assert_eq!(selection_rules_for_unity_version(""), None);
    }

    #[test]
    fn hardware_vulkan_chosen_over_gl() {
        let order = effective_backend_order(&["OpenGLES3".into(), "Vulkan".into()]);
        assert_eq!(order, vec![MobileBackend::Vulkan, MobileBackend::Gl]);

        let active = Rc::new(Cell::new(0));
        let mut tried = Vec::new();
        let chosen = select_mobile_backend(
            &order,
            false,
            |backend| {
                tried.push(backend);
                match backend {
                    MobileBackend::Vulkan => Ok((
                        TrackedSurface::new(backend, active.clone()),
                        SelectedAdapterMeta {
                            device_type: AdapterDeviceKind::IntegratedGpu,
                            name: "Adreno (TM) 740".into(),
                        },
                    )),
                    _ => panic!("GL must not be probed when hardware Vulkan succeeds"),
                }
            },
            |_, _| {},
        )
        .expect("hardware Vulkan must succeed");
        assert_eq!(chosen.backend, MobileBackend::Vulkan);
        assert_eq!(tried, vec![MobileBackend::Vulkan]);
    }

    #[test]
    fn cpu_swiftshader_vulkan_skipped_for_hardware_gles3() {
        let order = effective_backend_order(&["OpenGLES3".into(), "Vulkan".into()]);
        let active = Rc::new(Cell::new(0));
        let mut tried = Vec::new();
        let mut logs = Vec::new();
        let chosen = select_mobile_backend(
            &order,
            false,
            |backend| {
                tried.push(backend);
                match backend {
                    MobileBackend::Vulkan => Ok((
                        TrackedSurface::new(backend, active.clone()),
                        SelectedAdapterMeta {
                            device_type: AdapterDeviceKind::Cpu,
                            name: "SwiftShader Device (LLVM 10.0.0)".into(),
                        },
                    )),
                    MobileBackend::Gl => Ok((
                        TrackedSurface::new(backend, active.clone()),
                        SelectedAdapterMeta {
                            device_type: AdapterDeviceKind::Other,
                            name: "Android Emulator OpenGL ES Translator (Apple M2 Pro)".into(),
                        },
                    )),
                }
            },
            |_, msg| logs.push(msg.to_string()),
        )
        .expect("hardware GLES3 must be chosen");
        assert_eq!(chosen.backend, MobileBackend::Gl);
        assert_eq!(tried, vec![MobileBackend::Vulkan, MobileBackend::Gl]);
        assert!(
            logs.iter()
                .any(|m| m.contains("skipping CPU software Vulkan adapter")),
            "expected clear skip log, got: {logs:?}"
        );
        assert!(
            logs.iter()
                .any(|m| m.contains("selected hardware OpenGLES3 adapter")),
            "expected hardware GLES3 selection log, got: {logs:?}"
        );
    }

    #[test]
    fn swiftshader_or_llvmpipe_name_detected_even_when_device_type_is_other() {
        assert!(is_software_adapter(
            AdapterDeviceKind::Cpu,
            "Generic Rasterizer"
        ));
        assert!(is_software_adapter(
            AdapterDeviceKind::Other,
            "SwiftShader Device (LLVM 10.0.0)"
        ));
        assert!(is_software_adapter(
            AdapterDeviceKind::IntegratedGpu,
            "llvmpipe (LLVM 17.0.6, 256 bits)"
        ));
        assert!(!is_software_adapter(
            AdapterDeviceKind::Other,
            "Android Emulator OpenGL ES Translator"
        ));
        assert!(!is_software_adapter(
            AdapterDeviceKind::IntegratedGpu,
            "Mali-G715"
        ));
    }

    #[test]
    fn cpu_vulkan_used_as_last_resort_when_gles3_fails_or_is_software() {
        let order = effective_backend_order(&[]);
        assert_eq!(order, vec![MobileBackend::Vulkan, MobileBackend::Gl]);

        // Case 1: GLES3 fails to initialize -> falls back to CPU Vulkan.
        let active = Rc::new(Cell::new(0));
        let mut tried = Vec::new();
        let chosen = select_mobile_backend(
            &order,
            false,
            |backend| {
                tried.push(backend);
                match backend {
                    MobileBackend::Vulkan => Ok((
                        TrackedSurface::new(backend, active.clone()),
                        SelectedAdapterMeta {
                            device_type: AdapterDeviceKind::Cpu,
                            name: "SwiftShader Device (LLVM 10.0.0)".into(),
                        },
                    )),
                    MobileBackend::Gl => Err(anyhow::anyhow!("EGL unavailable")),
                }
            },
            |_, _| {},
        )
        .expect("CPU Vulkan fallback must succeed when GLES3 fails");
        assert_eq!(chosen.backend, MobileBackend::Vulkan);
        assert_eq!(
            tried,
            vec![
                MobileBackend::Vulkan,
                MobileBackend::Gl,
                MobileBackend::Vulkan,
            ]
        );
        drop(chosen);

        // Case 2: GLES3 is also software-only -> falls back to CPU Vulkan.
        let mut tried_sw = Vec::new();
        let chosen_sw = select_mobile_backend(
            &order,
            false,
            |backend| {
                tried_sw.push(backend);
                match backend {
                    MobileBackend::Vulkan => Ok((
                        TrackedSurface::new(backend, active.clone()),
                        SelectedAdapterMeta {
                            device_type: AdapterDeviceKind::Cpu,
                            name: "SwiftShader Device (LLVM 10.0.0)".into(),
                        },
                    )),
                    MobileBackend::Gl => Ok((
                        TrackedSurface::new(backend, active.clone()),
                        SelectedAdapterMeta {
                            device_type: AdapterDeviceKind::Cpu,
                            name: "llvmpipe (LLVM 17.0.6)".into(),
                        },
                    )),
                }
            },
            |_, _| {},
        )
        .expect("CPU Vulkan fallback must succeed when GLES3 is also software-only");
        assert_eq!(chosen_sw.backend, MobileBackend::Vulkan);
        assert_eq!(
            tried_sw,
            vec![
                MobileBackend::Vulkan,
                MobileBackend::Gl,
                MobileBackend::Vulkan,
            ]
        );
    }

    #[test]
    fn explicit_vulkan_only_or_software_gpu_honors_vulkan() {
        let vk_only = effective_backend_order(&["Vulkan".into()]);
        assert_eq!(vk_only, vec![MobileBackend::Vulkan]);

        let active = Rc::new(Cell::new(0));
        let mut tried = Vec::new();
        let chosen = select_mobile_backend(
            &vk_only,
            false,
            |backend| {
                tried.push(backend);
                Ok((
                    TrackedSurface::new(backend, active.clone()),
                    SelectedAdapterMeta {
                        device_type: AdapterDeviceKind::Cpu,
                        name: "SwiftShader Device (LLVM 10.0.0)".into(),
                    },
                ))
            },
            |_, _| {},
        )
        .expect("explicit Vulkan-only config must honor CPU Vulkan");
        assert_eq!(chosen.backend, MobileBackend::Vulkan);
        assert_eq!(tried, vec![MobileBackend::Vulkan]);
        drop(chosen);

        // Explicit allow_software_vulkan (`UNBOUND_SOFTWARE_GPU=1`) keeps CPU Vulkan even when GL is listed.
        let both = effective_backend_order(&["Vulkan".into(), "OpenGLES3".into()]);
        let mut tried_explicit = Vec::new();
        let chosen_explicit = select_mobile_backend(
            &both,
            true,
            |backend| {
                tried_explicit.push(backend);
                Ok((
                    TrackedSurface::new(backend, active.clone()),
                    SelectedAdapterMeta {
                        device_type: AdapterDeviceKind::Cpu,
                        name: "SwiftShader Device (LLVM 10.0.0)".into(),
                    },
                ))
            },
            |_, _| {},
        )
        .expect("explicit software GPU must honor CPU Vulkan");
        assert_eq!(chosen_explicit.backend, MobileBackend::Vulkan);
        assert_eq!(tried_explicit, vec![MobileBackend::Vulkan]);
        drop(chosen_explicit);

        // Control: when GL precedes Vulkan and fails, software Vulkan is accepted directly without
        // a redundant drop-and-recreate cycle.
        let gl_first = [MobileBackend::Gl, MobileBackend::Vulkan];
        let mut tried_gl_first = Vec::new();
        let chosen_gl_first = select_mobile_backend(
            &gl_first,
            false,
            |backend| {
                tried_gl_first.push(backend);
                match backend {
                    MobileBackend::Gl => Err(anyhow::anyhow!("EGL unavailable")),
                    MobileBackend::Vulkan => Ok((
                        TrackedSurface::new(backend, active.clone()),
                        SelectedAdapterMeta {
                            device_type: AdapterDeviceKind::Cpu,
                            name: "SwiftShader Device (LLVM 10.0.0)".into(),
                        },
                    )),
                }
            },
            |_, _| {},
        )
        .expect("Vulkan after failed GL must succeed without redundant retry");
        assert_eq!(chosen_gl_first.backend, MobileBackend::Vulkan);
        assert_eq!(
            tried_gl_first,
            vec![MobileBackend::Gl, MobileBackend::Vulkan]
        );
    }

    #[test]
    fn lazy_shader_bundle_cache_recovers_from_corrupt_stamped_file_and_invalidates_on_failure() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_lazy_stamp_recovery_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let good_payload = b"GOOD_SHADER_BUNDLE_BYTES";
        let asset_len = good_payload.len() as u64;
        let dst = tmp.join("shaders.ushader");
        let stamp = tmp.join(".shaders_stamp");

        let mut extracts = 0usize;
        let first = open_or_extract_lazy_shader_bundle(
            &tmp,
            "build-7",
            asset_len,
            |path| {
                extracts += 1;
                std::fs::write(path, good_payload)?;
                Ok(true)
            },
            |path| {
                let bytes = std::fs::read(path)?;
                anyhow::ensure!(bytes == good_payload, "corrupt shader bundle");
                Ok((3, 12))
            },
            |_| {},
        );
        assert_eq!(
            first,
            LazyShaderBundleOutcome::Opened {
                shaders: 3,
                variants: 12,
                reused: false,
            }
        );
        assert_eq!(extracts, 1);
        assert!(stamp.is_file());

        // Second launch with intact stamped file reuses without re-extracting.
        let second = open_or_extract_lazy_shader_bundle(
            &tmp,
            "build-7",
            asset_len,
            |_| {
                extracts += 1;
                Ok(true)
            },
            |path| {
                let bytes = std::fs::read(path)?;
                anyhow::ensure!(bytes == good_payload, "corrupt shader bundle");
                Ok((3, 12))
            },
            |_| {},
        );
        assert_eq!(
            second,
            LazyShaderBundleOutcome::Opened {
                shaders: 3,
                variants: 12,
                reused: true,
            }
        );
        assert_eq!(extracts, 1);

        // Corrupt the cached file in-place keeping the exact same length so stamp + len still match.
        let corrupt_payload = vec![0xFFu8; good_payload.len()];
        std::fs::write(&dst, &corrupt_payload).unwrap();
        let recovered = open_or_extract_lazy_shader_bundle(
            &tmp,
            "build-7",
            asset_len,
            |path| {
                extracts += 1;
                std::fs::write(path, good_payload)?;
                Ok(true)
            },
            |path| {
                let bytes = std::fs::read(path)?;
                anyhow::ensure!(bytes == good_payload, "corrupt shader bundle");
                Ok((3, 12))
            },
            |_| {},
        );
        assert_eq!(
            recovered,
            LazyShaderBundleOutcome::Opened {
                shaders: 3,
                variants: 12,
                reused: false,
            }
        );
        assert_eq!(extracts, 2, "corrupt cached file must trigger re-extract");
        assert!(stamp.is_file());

        // Control: when both cached and freshly extracted bundles fail open, stamp & file are removed
        // so subsequent launches are not permanently stuck on a broken cached file.
        std::fs::write(&dst, &corrupt_payload).unwrap();
        let failed = open_or_extract_lazy_shader_bundle(
            &tmp,
            "build-7",
            asset_len,
            |path| {
                extracts += 1;
                std::fs::write(path, &corrupt_payload)?;
                Ok(true)
            },
            |_| anyhow::bail!("unparseable bundle"),
            |_| {},
        );
        assert_eq!(failed, LazyShaderBundleOutcome::Fallback);
        assert_eq!(extracts, 3);
        assert!(
            !stamp.exists(),
            "failed lazy open must remove .shaders_stamp"
        );
        assert!(!dst.exists(), "failed lazy open must remove corrupt bundle");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn present_policy_tracks_vsync_count_and_runtime_toggles() {
        assert_eq!(
            android_present_policy_for_vsync_count(0),
            AndroidPresentPolicy::AutoNoVsync
        );
        assert_eq!(
            android_present_policy_for_vsync_count(-1),
            AndroidPresentPolicy::AutoNoVsync
        );
        for count in [1, 2, 3, 4] {
            assert_eq!(
                android_present_policy_for_vsync_count(count),
                AndroidPresentPolicy::AutoVsync
            );
        }

        let _pacing_guard = crate::managed_host::PACING_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::managed_host::unbound_android_set_presentation_pacing(0, 120);
        assert_eq!(
            android_present_policy_for_vsync_count(unbound_mobile_runtime::rpc::vsync_count()),
            AndroidPresentPolicy::AutoNoVsync
        );
        crate::managed_host::unbound_android_set_presentation_pacing(1, 60);
        assert_eq!(
            android_present_policy_for_vsync_count(unbound_mobile_runtime::rpc::vsync_count()),
            AndroidPresentPolicy::AutoVsync
        );
        crate::managed_host::unbound_android_set_presentation_pacing(0, 240);
        assert_eq!(
            android_present_policy_for_vsync_count(unbound_mobile_runtime::rpc::vsync_count()),
            AndroidPresentPolicy::AutoNoVsync
        );
        crate::managed_host::unbound_android_set_presentation_pacing(1, -1);
    }

    #[test]
    fn host_shader_passes_and_compute_kernel_threads_answer_without_gpu_backend() {
        use unbound_shaders::bundle::{
            PackedShaderEntry, PrecompiledComputeKernel, PrecompiledShaderBundle,
        };
        use unbound_shaders::compute::CompiledKernel;

        let src = r#"Shader "Test/HostShaderPasses" {
            SubShader {
                Tags { "RenderPipeline"="UniversalPipeline" "RenderType"="Opaque" }
                Pass {
                    Name "URPForward"
                    Tags { "LightMode"="UniversalForward" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    // __UNBOUND_PRECOMPILED__:urp_pass
                    ENDHLSL
                }
            }
            SubShader {
                Tags { "RenderType"="Opaque" }
                Pass {
                    Name "BuiltinForward"
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    // __UNBOUND_PRECOMPILED__:builtin_pass
                    ENDHLSL
                }
            }
        }"#;

        let bundle = PrecompiledShaderBundle {
            device: "test".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![PackedShaderEntry {
                name: "Test/HostShaderPasses".into(),
                guid: None,
                virtual_path: "precompiled/HostShaderPasses.shader".into(),
                stripped_shaderlab: src.into(),
            }],
            variants: Vec::new(),
            compute_kernels: vec![PrecompiledComputeKernel {
                file: "Assets/Test.compute".into(),
                kernel: "CSMain".into(),
                keywords: Vec::new(),
                compiled: CompiledKernel {
                    wgsl: String::new(),
                    entry: "CSMain".into(),
                    workgroup_size: [8, 4, 2],
                    blocks: Vec::new(),
                    resources: Vec::new(),
                    keywords: Vec::new(),
                },
            }],
        };

        let encoded = bundle.encode().expect("encode test bundle");
        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_host_passes_{}.ushader",
            std::process::id()
        ));
        std::fs::write(&tmp, &encoded).unwrap();

        super::set_render_pipeline_tag("");
        let (shaders, variants) =
            super::install_precompiled_bundle_file(&tmp, "6000.0.71f1").unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(shaders, 1);
        assert_eq!(variants, 0);

        // Built-in pipeline ("") selects the second SubShader ("BuiltinForward" / "ForwardBase").
        let builtin_json = super::handle_render_call("shader-passes", "Test/HostShaderPasses")
            .expect("shader-passes must be handled on host")
            .expect("shader-passes ok");
        let builtin: serde_json::Value = serde_json::from_str(&builtin_json).unwrap();
        assert_eq!(builtin["found"], true);
        assert_eq!(builtin["passes"][0]["name"], "BuiltinForward");
        assert_eq!(builtin["passes"][0]["tags"]["LightMode"], "ForwardBase");

        // Control: switching RenderPipeline tag to "UniversalPipeline" selects "UrpForward".
        super::set_render_pipeline_tag("UniversalPipeline");
        let urp_json = super::handle_render_call("shader-passes", "Test/HostShaderPasses")
            .expect("shader-passes must be handled on host")
            .expect("shader-passes ok");
        let urp: serde_json::Value = serde_json::from_str(&urp_json).unwrap();
        assert_eq!(urp["found"], true);
        assert_eq!(urp["passes"][0]["name"], "URPForward");
        assert_eq!(urp["passes"][0]["tags"]["LightMode"], "UniversalForward");

        // Control: resetting pipeline tag returns to "BuiltinForward".
        super::set_render_pipeline_tag("");
        let back_json = super::handle_render_call("shader-passes", "Test/HostShaderPasses")
            .unwrap()
            .unwrap();
        let back: serde_json::Value = serde_json::from_str(&back_json).unwrap();
        assert_eq!(back["passes"][0]["name"], "BuiltinForward");
        assert_eq!(back["passes"][0]["tags"]["LightMode"], "ForwardBase");

        // Unknown shader reports found=false cleanly without touching GpuBackend.
        let missing_json = super::handle_render_call("shader-passes", "Test/DoesNotExist")
            .unwrap()
            .unwrap();
        let missing: serde_json::Value = serde_json::from_str(&missing_json).unwrap();
        assert_eq!(missing["found"], false);

        // compute-kernel-threads answers directly from PrecompiledShaderIndex without GpuBackend.
        let kt_json = super::handle_render_call(
            "compute-kernel-threads",
            r#"{"file":"Assets/Test.compute","kernel":"CSMain","keywords":[]}"#,
        )
        .expect("compute-kernel-threads must be handled on host")
        .expect("compute-kernel-threads ok");
        let kt: serde_json::Value = serde_json::from_str(&kt_json).unwrap();
        assert_eq!(kt["x"], 8);
        assert_eq!(kt["y"], 4);
        assert_eq!(kt["z"], 2);

        // Packed mobile raw compute path (<dir>/unbound/raw/<hash>.bin) resolves via sibling
        // resources.json off the render thread as well.
        let raw_root = std::env::temp_dir().join(format!(
            "unbound_android_packed_compute_{}",
            std::process::id()
        ));
        let unbound_dir = raw_root.join("unbound");
        std::fs::create_dir_all(unbound_dir.join("raw")).unwrap();
        std::fs::write(
            unbound_dir.join("resources.json"),
            r#"{"assets":{"guid1":{"path":"Assets/Test.compute","raw_path":"raw/deadbeef.bin"}}}"#,
        )
        .unwrap();
        let raw_file = unbound_dir.join("raw/deadbeef.bin");
        let packed_req = serde_json::json!({
            "file": raw_file.to_string_lossy(),
            "kernel": "CSMain",
            "keywords": [],
        })
        .to_string();
        let packed_json = super::handle_render_call("compute-kernel-threads", &packed_req)
            .expect("packed raw compute-kernel-threads must be handled on host")
            .expect("packed raw compute-kernel-threads ok");
        let _ = std::fs::remove_dir_all(&raw_root);
        let packed: serde_json::Value = serde_json::from_str(&packed_json).unwrap();
        assert_eq!(packed["x"], 8);
        assert_eq!(packed["y"], 4);
        assert_eq!(packed["z"], 2);
    }

    #[test]
    fn android_direct_render_env_defaults_to_threaded_and_honors_escape_hatch() {
        // Default (unset or falsy): dedicated "Unbound Render" thread is enabled.
        assert!(!android_direct_render_env(None));
        assert!(!android_direct_render_env(Some("")));
        assert!(!android_direct_render_env(Some("0")));
        assert!(!android_direct_render_env(Some("false")));
        // Explicit escape hatch enables legacy direct mode on android_main.
        assert!(android_direct_render_env(Some("1")));
        assert!(android_direct_render_env(Some(" 1 ")));
        assert!(android_direct_render_env(Some("true")));
        assert!(android_direct_render_env(Some("TRUE")));
        assert!(android_direct_render_env(Some("yes")));
        assert!(android_direct_render_env(Some("YES")));
    }

    #[test]
    fn present_telemetry_and_atomic_surface_size_track_render_thread_state() {
        let telemetry = PresentTelemetry::default();
        assert_eq!(telemetry.total_frames(), 0);
        assert_eq!(telemetry.take_window(), (0, 0));

        assert_eq!(telemetry.record_present(1_200), 1);
        assert_eq!(telemetry.record_present(800), 2);
        assert_eq!(telemetry.total_frames(), 2);
        assert_eq!(telemetry.take_window(), (2, 2_000));
        // Second drain is empty while total stays intact.
        assert_eq!(telemetry.take_window(), (0, 0));
        assert_eq!(telemetry.total_frames(), 2);

        let size = AtomicSurfaceSize::new(0, 0);
        assert_eq!(size.load(), (1, 1));
        size.store(1080, 2400);
        assert_eq!(size.load(), (1080, 2400));
        size.store(2400, 1080);
        assert_eq!(size.load(), (2400, 1080));
    }

    #[test]
    fn parse_direct_swapchain_env_defaults_enabled_and_honors_disable() {
        assert!(super::parse_direct_swapchain_env(None));
        assert!(super::parse_direct_swapchain_env(Some("")));
        assert!(super::parse_direct_swapchain_env(Some("1")));
        assert!(super::parse_direct_swapchain_env(Some("true")));
        assert!(!super::parse_direct_swapchain_env(Some("0")));
        assert!(!super::parse_direct_swapchain_env(Some(" 0 ")));
        assert!(!super::parse_direct_swapchain_env(Some("false")));
        assert!(!super::parse_direct_swapchain_env(Some("FALSE")));
    }

    #[test]
    fn direct_swapchain_log_gate_logs_boot_and_steady_state_once_without_spam() {
        let mut gate = super::DirectSwapchainLogGate::default();
        // Active line logs strictly once per session.
        assert!(gate.should_log_active());
        assert!(!gate.should_log_active());

        // Boot fallback reason logs once and deduplicates repeats.
        assert!(gate.should_log_fallback("multi_or_zero_end_frames"));
        assert!(!gate.should_log_fallback("multi_or_zero_end_frames"));

        // Distinct steady-state fallback reason logs once too, then deduplicates repeats.
        assert!(gate.should_log_fallback("no_fullscreen_overwrite"));
        assert!(!gate.should_log_fallback("no_fullscreen_overwrite"));
        assert!(!gate.should_log_fallback("multi_or_zero_end_frames"));

        // Session cap prevents unbounded log spam if reasons keep rotating.
        assert!(!gate.should_log_fallback("size_mismatch"));
    }
}
