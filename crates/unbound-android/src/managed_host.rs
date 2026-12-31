//! Embedded .NET 10 CoreCLR (`libcoreclr.so`, `linux-bionic-arm64`) host inside `libunbound.so`,
//! plus the C-ABI runtime callbacks (`unbound_android_*`) bridging managed `UnityEngine` and
//! `Unbound.AndroidHost` to Android `logcat`, `unbound-scene`/`unbound-yaml`, `unbound-jobs`,
//! `unbound-world`, texture decoding/upload, touch input, and `wgpu` 2D/UI/3D rendering.
use crate::asset_pack::{AndroidPackManifest, PackedAudioMeta, PackedTextureMeta};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{CString, c_char, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

pub use unbound_mobile_runtime::assets::{dilate_transparent_edges_rgba8, flip_rows_rgba8};
pub use unbound_mobile_runtime::bundles::base64_encode;
pub use unbound_mobile_runtime::input::{
    CutoutRect as AndroidCutoutRect, MAX_ANDROID_CUTOUTS, MobileKeyEvent as AndroidKeyEvent,
    MobileTouchEvent as AndroidTouchEvent, back_button_leaves_app,
    compute_android_safe_area_and_cutouts, effective_target_frame_rate,
    push_key_event as push_android_key_event, push_touch_event as push_android_touch,
    target_frame_rate,
};

/// Matches `Unbound.Runtime.NativeBuffer` layout.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeBuffer {
    pub data: *mut u8,
    pub length: i64,
}

impl NativeBuffer {
    pub const fn empty() -> Self {
        Self {
            data: std::ptr::null_mut(),
            length: 0,
        }
    }

    /// Transfers ownership of a `Box<[u8]>` across the C ABI. Empty slices normalize to
    /// [`Self::empty`] (`(null, 0)`), matching the iOS and Desktop FFI contract.
    pub fn from_boxed_slice(boxed: Box<[u8]>) -> Self {
        if boxed.is_empty() {
            return Self::empty();
        }
        let length = i64::try_from(boxed.len()).expect("NativeBuffer length exceeds i64::MAX");
        let data = Box::into_raw(boxed) as *mut u8;
        Self { data, length }
    }

    /// Converts a `Vec<u8>` into an exact-capacity `Box<[u8]>` owned across the C ABI.
    /// Using `Vec::into_boxed_slice` guarantees exact allocation layout (`cap == len`) on drop,
    /// avoiding UB if `Vec::shrink_to_fit` leaves spare capacity.
    pub fn from_vec(v: Vec<u8>) -> Self {
        if v.is_empty() {
            return Self::empty();
        }
        Self::from_boxed_slice(v.into_boxed_slice())
    }

    /// Reconstructs the owned `Box<[u8]>` allocation if non-empty.
    ///
    /// # Safety
    /// `self` must be empty (`data.is_null() || length <= 0`) or have been returned by
    /// [`Self::from_vec`] / [`Self::from_boxed_slice`] and reclaimed at most once.
    pub unsafe fn into_boxed_slice(self) -> Option<Box<[u8]>> {
        if self.data.is_null() || self.length <= 0 {
            return None;
        }
        let len = usize::try_from(self.length).ok()?;
        let slice = std::ptr::slice_from_raw_parts_mut(self.data, len);
        // SAFETY: Caller guarantees `self` originated from `Box::<[u8]>::into_raw` with exact length.
        Some(unsafe { Box::from_raw(slice) })
    }
}

/// Matches `Unbound.Runtime.ImportedTextureInfo` (`managed/UnityEngine/Graphics/RenderProtocol.cs`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ImportedTextureInfo {
    pub width: i32,
    pub height: i32,
    pub mip_count: i32,
    pub srgb: i32,
    pub filter_mode: i32,
    pub wrap_u: i32,
    pub wrap_v: i32,
    pub aniso_level: i32,
    pub readable: i32,
    pub sprite_count: i32,
    pub format: i32,
    pub dimension: i32,
    pub wrap_w: i32,
    pub texture_format: i32,
    pub usage_mode: i32,
    pub ignore_mipmap_limit: i32,
}

/// GPU adapter identity reported to managed `MachineIdentity` / `SystemInfo`.
#[derive(Debug, Clone)]
pub struct AndroidGpuIdentity {
    pub device_type: &'static str,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub vendor_id: i32,
    pub device_id: i32,
    pub memory_mb: u32,
}

// -----------------------------------------------------------------------------
// Touch input, hardware key events, haptics & lifecycle bridge
// -----------------------------------------------------------------------------

pub type AndroidLifecycleCallback =
    unsafe extern "C" fn(kind: i32, value: i32, payload: *const c_char);

static LIFECYCLE_CALLBACK: Mutex<Option<AndroidLifecycleCallback>> = Mutex::new(None);
#[cfg(test)]
pub(crate) static PACING_TEST_LOCK: Mutex<()> = Mutex::new(());

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_poll_touches(
    out: *mut AndroidTouchEvent,
    max_count: i32,
) -> i32 {
    if out.is_null() || max_count <= 0 {
        return 0;
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(out, max_count as usize) };
    unbound_mobile_runtime::input::poll_touch_events(slice) as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_set_target_frame_rate(fps: i32) {
    unbound_mobile_runtime::input::set_target_frame_rate(fps);
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_set_presentation_pacing(
    vsync_count: i32,
    target_frame_rate: i32,
) {
    unbound_mobile_runtime::rpc::set_vsync_count(vsync_count);
    unbound_mobile_runtime::input::set_target_frame_rate(target_frame_rate);
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_effective_target_frame_rate() -> i32 {
    effective_target_frame_rate()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_poll_key_events(
    out: *mut AndroidKeyEvent,
    max_count: i32,
) -> i32 {
    if out.is_null() || max_count <= 0 {
        return 0;
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(out, max_count as usize) };
    unbound_mobile_runtime::input::poll_key_events(slice) as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_set_back_button_leaves_app(leaves: i32) {
    unbound_mobile_runtime::input::set_back_button_leaves_app(leaves != 0);
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_vibrate() {
    let _ = crate::jni_bridge::vibrate_device(400);
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_internet_reachability() -> i32 {
    crate::jni_bridge::get_internet_reachability()
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_register_lifecycle_callback(
    callback: Option<AndroidLifecycleCallback>,
) {
    if let Ok(mut slot) = LIFECYCLE_CALLBACK.lock() {
        *slot = callback;
    }
}

/// Dispatches an Android Activity lifecycle event (`1=Pause`, `2=Focus`, `3=LowMemory`,
/// `4=DeepLink`, `5=TrimMemory`) into the registered managed `AndroidEntry.OnLifecycle` callback.
pub fn dispatch_lifecycle(kind: i32, value: i32, payload: Option<&str>) {
    let cb = LIFECYCLE_CALLBACK.lock().ok().and_then(|g| *g);
    let Some(callback) = cb else {
        return;
    };
    match payload.and_then(|s| CString::new(s).ok()) {
        Some(cstr) => unsafe { callback(kind, value, cstr.as_ptr()) },
        None => unsafe { callback(kind, value, std::ptr::null()) },
    }
}

// -----------------------------------------------------------------------------
// Display metrics (`Screen.safeArea`, `Screen.cutouts`, `Screen.dpi`, `Screen.orientation`)
// -----------------------------------------------------------------------------

/// Blittable display metrics snapshot matching `Unbound.AndroidHost.AndroidDisplayMetrics`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AndroidDisplayMetrics {
    pub version: u64,
    pub dpi: f32,
    pub safe_x: f32,
    pub safe_y: f32,
    pub safe_width: f32,
    pub safe_height: f32,
    pub orientation: i32,
    pub cutout_count: i32,
    pub cutouts: [AndroidCutoutRect; MAX_ANDROID_CUTOUTS],
}

impl Default for AndroidDisplayMetrics {
    fn default() -> Self {
        Self {
            version: 0,
            dpi: 0.0,
            safe_x: 0.0,
            safe_y: 0.0,
            safe_width: 0.0,
            safe_height: 0.0,
            orientation: 0,
            cutout_count: 0,
            cutouts: [AndroidCutoutRect::default(); MAX_ANDROID_CUTOUTS],
        }
    }
}

/// Computes the Android render resolution under Unity's `ResolutionScalingMode.FixedDPI`
/// (`resolutionScalingMode == 1`).
///
/// Matches Unity 6000.0 Android scaling:
/// `scale = min(1.0, (target_dpi * fixed_dpi_factor) / dpi)`, rounding width and height to the
/// nearest integer pixel (clamped to `>= 1`). When `scaling_mode != 1` or inputs are invalid
/// (`dpi <= 0`, `target_dpi <= 0`, `fixed_dpi_factor <= 0`), returns `(native_w, native_h)`.
pub fn compute_fixed_dpi_resolution(
    native_w: u32,
    native_h: u32,
    dpi: f32,
    scaling_mode: i32,
    target_dpi: f32,
    fixed_dpi_factor: f32,
) -> (u32, u32) {
    if scaling_mode != 1
        || native_w == 0
        || native_h == 0
        || !dpi.is_finite()
        || dpi <= 0.0
        || !target_dpi.is_finite()
        || target_dpi <= 0.0
        || !fixed_dpi_factor.is_finite()
        || fixed_dpi_factor <= 0.0
    {
        return (native_w, native_h);
    }
    let scale = ((target_dpi * fixed_dpi_factor) / dpi).min(1.0);
    if scale >= 1.0 {
        return (native_w, native_h);
    }
    let scaled_w = ((native_w as f32) * scale).round().max(1.0) as u32;
    let scaled_h = ((native_h as f32) * scale).round().max(1.0) as u32;
    (scaled_w, scaled_h)
}

#[allow(clippy::too_many_arguments)]
fn scale_insets_and_cutouts_for_logical_screen(
    physical_w: i32,
    physical_h: i32,
    logical_w: i32,
    logical_h: i32,
    inset_left: i32,
    inset_top: i32,
    inset_right: i32,
    inset_bottom: i32,
    raw_cutouts: &[[i32; 4]],
) -> ([i32; 4], [[i32; 4]; MAX_ANDROID_CUTOUTS], usize) {
    let mut scaled_cutouts = [[0i32; 4]; MAX_ANDROID_CUTOUTS];
    let n = raw_cutouts.len().min(MAX_ANDROID_CUTOUTS);
    if physical_w <= 0
        || physical_h <= 0
        || logical_w <= 0
        || logical_h <= 0
        || (physical_w == logical_w && physical_h == logical_h)
    {
        scaled_cutouts[..n].copy_from_slice(&raw_cutouts[..n]);
        return (
            [inset_left, inset_top, inset_right, inset_bottom],
            scaled_cutouts,
            n,
        );
    }
    let sx = logical_w as f32 / physical_w as f32;
    let sy = logical_h as f32 / physical_h as f32;
    let scale_x = |v: i32| ((v.max(0) as f32) * sx).round() as i32;
    let scale_y = |v: i32| ((v.max(0) as f32) * sy).round() as i32;
    for (dst, src) in scaled_cutouts[..n].iter_mut().zip(&raw_cutouts[..n]) {
        *dst = [
            scale_x(src[0]),
            scale_y(src[1]),
            scale_x(src[2]),
            scale_y(src[3]),
        ];
    }
    (
        [
            scale_x(inset_left),
            scale_y(inset_top),
            scale_x(inset_right),
            scale_y(inset_bottom),
        ],
        scaled_cutouts,
        n,
    )
}

#[derive(Debug, Clone, Copy)]
struct RawAndroidDisplayMetrics {
    version: u64,
    physical_width: i32,
    physical_height: i32,
    screen_width: i32,
    screen_height: i32,
    resolution_scaling_mode: i32,
    target_pixel_density: f32,
    resolution_scaling_fixed_dpi_factor: f32,
    dpi: f32,
    inset_left: i32,
    inset_top: i32,
    inset_right: i32,
    inset_bottom: i32,
    orientation: i32,
    cutout_count: usize,
    raw_cutouts_ltrb: [[i32; 4]; MAX_ANDROID_CUTOUTS],
}

impl Default for RawAndroidDisplayMetrics {
    fn default() -> Self {
        Self {
            version: 1,
            physical_width: 1080,
            physical_height: 1920,
            screen_width: 1080,
            screen_height: 1920,
            resolution_scaling_mode: 0,
            target_pixel_density: 30.0,
            resolution_scaling_fixed_dpi_factor: 1.0,
            dpi: 0.0,
            inset_left: 0,
            inset_top: 0,
            inset_right: 0,
            inset_bottom: 0,
            orientation: 0,
            cutout_count: 0,
            raw_cutouts_ltrb: [[0; 4]; MAX_ANDROID_CUTOUTS],
        }
    }
}

fn recompute_logical_screen_size(slot: &mut RawAndroidDisplayMetrics) -> bool {
    let (lw, lh) = compute_fixed_dpi_resolution(
        slot.physical_width.max(0) as u32,
        slot.physical_height.max(0) as u32,
        slot.dpi,
        slot.resolution_scaling_mode,
        slot.target_pixel_density,
        slot.resolution_scaling_fixed_dpi_factor,
    );
    let next_w = lw as i32;
    let next_h = lh as i32;
    if slot.screen_width != next_w || slot.screen_height != next_h {
        slot.screen_width = next_w;
        slot.screen_height = next_h;
        true
    } else {
        false
    }
}

/// Configures Android `FixedDPI` resolution scaling parameters loaded from `manifest.json`.
pub fn set_android_fixed_dpi_config(
    scaling_mode: i32,
    target_pixel_density: f32,
    fixed_dpi_factor: f32,
) {
    if let Ok(mut slot) = display_metrics_slot().lock() {
        let target = if target_pixel_density.is_finite() && target_pixel_density > 0.0 {
            target_pixel_density
        } else {
            30.0
        };
        let factor = if fixed_dpi_factor.is_finite() && fixed_dpi_factor > 0.0 {
            fixed_dpi_factor
        } else {
            1.0
        };
        slot.resolution_scaling_mode = scaling_mode;
        slot.target_pixel_density = target;
        slot.resolution_scaling_fixed_dpi_factor = factor;
        if recompute_logical_screen_size(&mut slot) {
            let next_version = slot.version.wrapping_add(1).max(1);
            slot.version = next_version;
            DISPLAY_METRICS_VERSION.store(next_version, Ordering::Release);
        }
    }
}

/// Seeds the display DPI from `AConfiguration` (`android_app.config().density()`) before the first
/// JNI layout callback arrives, without overwriting a non-zero DPI already reported by Java.
pub fn seed_android_dpi_if_unset(dpi: f32) {
    if !dpi.is_finite() || dpi <= 0.0 {
        return;
    }
    if let Ok(mut slot) = display_metrics_slot().lock()
        && slot.dpi <= 0.0
    {
        slot.dpi = dpi;
        if recompute_logical_screen_size(&mut slot) {
            let next_version = slot.version.wrapping_add(1).max(1);
            slot.version = next_version;
            DISPLAY_METRICS_VERSION.store(next_version, Ordering::Release);
        }
    }
}

static DISPLAY_METRICS: OnceLock<Mutex<RawAndroidDisplayMetrics>> = OnceLock::new();
static DISPLAY_METRICS_VERSION: AtomicU64 = AtomicU64::new(1);

fn display_metrics_slot() -> &'static Mutex<RawAndroidDisplayMetrics> {
    DISPLAY_METRICS.get_or_init(|| Mutex::new(RawAndroidDisplayMetrics::default()))
}

/// Lock-free version counter bumped whenever `UnityPlayerActivity` reports updated display metrics
/// or the Android surface changes size.
#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_display_metrics_version() -> u64 {
    DISPLAY_METRICS_VERSION.load(Ordering::Acquire)
}

/// Returns the currently recorded Android display/surface pixel size `(width, height)`.
pub fn android_display_size() -> (u32, u32) {
    let Ok(slot) = display_metrics_slot().lock() else {
        return (0, 0);
    };
    (
        slot.screen_width.max(0) as u32,
        slot.screen_height.max(0) as u32,
    )
}

/// Forwards an unhandled touch from the Java overlay sub-window (e.g., an empty gap between two
/// disjoint overlay banners or a non-clickable overlay label) into the Unity touch queue after
/// scaling from Activity view coordinates to the active Android surface size.
pub fn push_android_overlay_passthrough_touch(
    pointer_id: i32,
    phase: i32,
    raw_x: f32,
    raw_y: f32,
    view_width: i32,
    view_height: i32,
) {
    let (sw, sh) = android_display_size();
    let (vw, vh) = (view_width.max(0) as u32, view_height.max(0) as u32);
    let (tx, ty) = if sw > 0 && sh > 0 && vw > 0 && vh > 0 {
        unbound_mobile_runtime::input::scale_view_to_surface_pixels(raw_x, raw_y, vw, vh, sw, sh)
    } else {
        (raw_x, raw_y)
    };
    push_android_touch(pointer_id, phase, tx, ty);
}

/// Records the live physical Android surface pixel dimensions `(width, height)` and updates
/// the logical render resolution (`android_display_size`) according to `FixedDPI` settings.
/// Only bumps `DISPLAY_METRICS_VERSION` when the logical dimensions actually change.
pub fn set_android_display_size(width: i32, height: i32) {
    if width <= 0 || height <= 0 {
        return;
    }
    if let Ok(mut slot) = display_metrics_slot().lock() {
        slot.physical_width = width;
        slot.physical_height = height;
        if recompute_logical_screen_size(&mut slot) {
            let next_version = slot.version.wrapping_add(1).max(1);
            slot.version = next_version;
            DISPLAY_METRICS_VERSION.store(next_version, Ordering::Release);
        }
    }
}

/// Records fresh Android display metrics from `UnityPlayerActivity`.
/// Only bumps `DISPLAY_METRICS_VERSION` when at least one metric changes so repeated identical
/// layout callbacks never trigger redundant `display-info` RPCs.
#[allow(clippy::too_many_arguments)]
pub fn set_android_display_metrics(
    dpi: f32,
    inset_left: i32,
    inset_top: i32,
    inset_right: i32,
    inset_bottom: i32,
    orientation: i32,
    raw_cutouts_ltrb: &[[i32; 4]],
) {
    if let Ok(mut slot) = display_metrics_slot().lock() {
        let mut changed = false;
        if dpi > 0.0 && dpi.is_finite() && slot.dpi.to_bits() != dpi.to_bits() {
            slot.dpi = dpi;
            let _ = recompute_logical_screen_size(&mut slot);
            changed = true;
        }
        let il = inset_left.max(0);
        let it = inset_top.max(0);
        let ir = inset_right.max(0);
        let ib = inset_bottom.max(0);
        if slot.inset_left != il
            || slot.inset_top != it
            || slot.inset_right != ir
            || slot.inset_bottom != ib
        {
            slot.inset_left = il;
            slot.inset_top = it;
            slot.inset_right = ir;
            slot.inset_bottom = ib;
            changed = true;
        }
        if orientation > 0 && slot.orientation != orientation {
            slot.orientation = orientation;
            changed = true;
        }
        let n = raw_cutouts_ltrb.len().min(MAX_ANDROID_CUTOUTS);
        if slot.cutout_count != n || slot.raw_cutouts_ltrb[..n] != raw_cutouts_ltrb[..n] {
            slot.cutout_count = n;
            for (dst, src) in slot.raw_cutouts_ltrb[..n]
                .iter_mut()
                .zip(&raw_cutouts_ltrb[..n])
            {
                *dst = *src;
            }
            changed = true;
        }
        if changed {
            let next_version = slot.version.wrapping_add(1).max(1);
            slot.version = next_version;
            DISPLAY_METRICS_VERSION.store(next_version, Ordering::Release);
        }
    }
}

fn resolve_insets_and_cutouts_for_screen(
    raw: &RawAndroidDisplayMetrics,
    screen_w: i32,
    screen_h: i32,
) -> ([i32; 4], [[i32; 4]; MAX_ANDROID_CUTOUTS], usize) {
    if raw.resolution_scaling_mode == 1 {
        scale_insets_and_cutouts_for_logical_screen(
            raw.physical_width,
            raw.physical_height,
            screen_w,
            screen_h,
            raw.inset_left,
            raw.inset_top,
            raw.inset_right,
            raw.inset_bottom,
            &raw.raw_cutouts_ltrb[..raw.cutout_count],
        )
    } else {
        let mut copy = [[0i32; 4]; MAX_ANDROID_CUTOUTS];
        copy[..raw.cutout_count].copy_from_slice(&raw.raw_cutouts_ltrb[..raw.cutout_count]);
        (
            [
                raw.inset_left,
                raw.inset_top,
                raw.inset_right,
                raw.inset_bottom,
            ],
            copy,
            raw.cutout_count,
        )
    }
}

/// Handles the `display-info` native RPC for `Screen.currentResolution`, `Screen.resolutions`,
/// `Screen.dpi`, and `Screen.mainWindowDisplayInfo` using live Android display metrics.
pub fn handle_display_info(request: &str) -> anyhow::Result<String> {
    let raw = *display_metrics_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let width = raw.screen_width.max(1);
    let height = raw.screen_height.max(1);
    let (insets, scaled_cutouts, scaled_cutout_count) =
        resolve_insets_and_cutouts_for_screen(&raw, width, height);
    let (safe, _, _) = compute_android_safe_area_and_cutouts(
        width,
        height,
        insets[0],
        insets[1],
        insets[2],
        insets[3],
        &scaled_cutouts[..scaled_cutout_count],
    );
    unbound_mobile_runtime::input::build_display_info_json(
        request,
        &unbound_mobile_runtime::input::MobileDisplayInfo {
            version: raw.version,
            name: "Android Display",
            width,
            height,
            dpi: raw.dpi,
            default_dpi: 320.0,
            scale_factor: 0.0,
            safe_area_x: safe[0],
            safe_area_y: safe[1],
            safe_area_width: safe[2],
            safe_area_height: safe[3],
            refresh_numerator: 60,
            refresh_denominator: 1,
        },
    )
}

/// Populates `out` with current Android display metrics converted to Unity bottom-left coordinates
/// for `(screen_w, screen_h)`. Returns `1` if valid metrics were written, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_get_display_metrics(
    screen_w: i32,
    screen_h: i32,
    out: *mut AndroidDisplayMetrics,
) -> i32 {
    if out.is_null() {
        return 0;
    }
    let Ok(slot) = display_metrics_slot().lock() else {
        return 0;
    };
    let raw = *slot;
    drop(slot);
    let (insets, scaled_cutouts, scaled_cutout_count) =
        resolve_insets_and_cutouts_for_screen(&raw, screen_w, screen_h);
    let (safe, cutouts, cutout_count) = compute_android_safe_area_and_cutouts(
        screen_w,
        screen_h,
        insets[0],
        insets[1],
        insets[2],
        insets[3],
        &scaled_cutouts[..scaled_cutout_count],
    );
    let orientation = if raw.orientation > 0 {
        raw.orientation
    } else if screen_w > screen_h {
        3 // LandscapeLeft
    } else {
        1 // Portrait
    };
    unsafe {
        *out = AndroidDisplayMetrics {
            version: raw.version,
            dpi: raw.dpi,
            safe_x: safe[0],
            safe_y: safe[1],
            safe_width: safe[2],
            safe_height: safe[3],
            orientation,
            cutout_count: cutout_count as i32,
            cutouts,
        };
    }
    1
}

// -----------------------------------------------------------------------------
// Extracted asset index & decoded texture pixel cache
// -----------------------------------------------------------------------------

#[derive(Clone)]
struct IndexedAsset {
    guid: String,
    unity_path: String,
    pack_path: String,
    local_file: PathBuf,
    kind: String,
    main_file_id: i64,
    main_name: Option<String>,
    texture: Option<PackedTextureMeta>,
    audio: Option<PackedAudioMeta>,
}

#[cfg(test)]
struct DecodedTexture {
    width: u32,
    height: u32,
    rgba_bottom_up: Vec<u8>,
}

#[derive(Default)]
struct ExtractedAssetTable {
    data_dir: PathBuf,
    unity_to_local: HashMap<String, PathBuf>,
    pack_path_by_local: HashMap<PathBuf, String>,
    by_guid: HashMap<String, Arc<IndexedAsset>>,
    by_path: HashMap<String, Arc<IndexedAsset>>,
    resources_by_key: HashMap<String, Vec<Arc<IndexedAsset>>>,
    /// Cached `(width, height)` of decoded textures so `texture-sprites` resolves full-rect sprites
    /// without retaining raw RGBA8 CPU buffers in native heap after GPU upload.
    texture_dimensions: HashMap<String, (u32, u32)>,
    shaders_by_name: Option<HashMap<String, String>>,
}

/// Bounded handoff budget for prefetched Android GPU textures waiting to be consumed by
/// `unbound_android_import_texture`.
const ANDROID_PREFETCH_TEXTURE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Bounded handoff budget for prefetched decoded `.udoc` (`UYB2`/`UYB3`) payloads waiting to be
/// consumed by `unbound_android_load_documents`.
const ANDROID_PREFETCH_DOCS_MAX_BYTES: usize = 12 * 1024 * 1024;
/// Cap on how many `.udoc` / `.umesh` documents a single `scene-prefetch` / `assets-prefetch`
/// walks and pre-reads to keep memory and latency bounded on large packs.
const ANDROID_PREFETCH_MAX_DOCS: usize = 256;
/// Maximum dependency hop depth walked by Android background prefetch (`Scene -> Prefab ->
/// Nested Prefab / .umesh -> Material -> Texture/Audio`), bounded by `ANDROID_PREFETCH_MAX_DOCS`,
/// `ANDROID_PREFETCH_DOCS_MAX_BYTES`, and `ANDROID_PREFETCH_TEXTURE_MAX_BYTES`.
const ANDROID_PREFETCH_FOLLOW_DEPTH: u8 = 3;
/// Cap on how many leaf-first preload GUIDs `scene-prefetch` reports back to managed preload.
const ANDROID_PREFETCH_MAX_REPORTED_GUIDS: usize = 512;

type AndroidPrefetchedTexture = (
    u64,
    usize,
    unbound_render::protocol::owned::Texture,
    ImportedTextureInfo,
);

/// Routine scene-transition `Resources.UnloadUnusedAssets()` keeps a small warm `.udocpack` LRU
/// cap so shared prefab/material/controller chunks stay hot across scenes instead of thrashing,
/// while genuine memory-pressure callbacks (`LowMemory` / `TrimMemory`) clear the entire LRU.
const ROUTINE_UDOCPACK_WARM_CHUNKS: usize = 4;
const ROUTINE_UDOCPACK_WARM_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
struct AndroidPrefetchState {
    next_generation: u64,
    cleared_through: u64,
    textures: HashMap<String, AndroidPrefetchedTexture>,
    texture_bytes: usize,
    /// Textures already imported on the main thread during an active prefetch generation (`guid ->
    /// active generation`), so background workers skip redundant decodes and avoid retaining
    /// already-loaded textures in `textures`. Cleared on `clear_android_prefetch`.
    consumed_textures: HashMap<String, u64>,
    docs: HashMap<String, (u64, Vec<u8>)>,
    doc_bytes: usize,
    /// Per-generation set of dispatched `.udoc`/`.umesh` paths so transitive prefab/material/model
    /// discovery stays bounded by `ANDROID_PREFETCH_MAX_DOCS`.
    dispatched_docs: HashMap<u64, HashSet<String>>,
}

static ANDROID_PREFETCH: OnceLock<Mutex<AndroidPrefetchState>> = OnceLock::new();
static ANDROID_PREFETCH_CANCEL_GEN: AtomicU64 = AtomicU64::new(0);

fn android_prefetch() -> &'static Mutex<AndroidPrefetchState> {
    ANDROID_PREFETCH.get_or_init(|| Mutex::new(AndroidPrefetchState::default()))
}

enum AndroidPrefetchTask {
    Texture {
        generation: u64,
        asset: Arc<IndexedAsset>,
    },
    Audio {
        generation: u64,
        asset: Arc<IndexedAsset>,
    },
    Doc {
        generation: u64,
        pack_path: String,
        local_file: PathBuf,
        follow_depth: u8,
    },
    UmeshDocs {
        generation: u64,
        pack_path: String,
        local_file: PathBuf,
        follow_depth: u8,
    },
}

struct AndroidPrefetchPool {
    queue: Mutex<VecDeque<AndroidPrefetchTask>>,
    cv: Condvar,
}

static ANDROID_PREFETCH_POOL: OnceLock<Arc<AndroidPrefetchPool>> = OnceLock::new();

fn android_prefetch_pool() -> &'static Arc<AndroidPrefetchPool> {
    ANDROID_PREFETCH_POOL.get_or_init(|| {
        let pool = Arc::new(AndroidPrefetchPool {
            queue: Mutex::new(VecDeque::new()),
            cv: Condvar::new(),
        });
        let worker_count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 4);
        for wi in 0..worker_count {
            let p = Arc::clone(&pool);
            let _ = std::thread::Builder::new()
                .name(format!("unbound-aprefetch-{wi}"))
                .spawn(move || android_prefetch_worker_loop(p));
        }
        pool
    })
}

fn enqueue_android_prefetch_tasks(tasks: Vec<AndroidPrefetchTask>) {
    if tasks.is_empty() {
        return;
    }
    let pool = android_prefetch_pool();
    if let Ok(mut q) = pool.queue.lock() {
        enqueue_android_prefetch_into_queue(&mut q, tasks);
        pool.cv.notify_all();
    }
}

/// Inserts `.udoc` graph-discovery tasks at the front of `q` (preserving their batch order) so
/// lightweight transitive dependency discovery never starves behind slow texture/model decodes,
/// while appending heavier `.umesh`, audio, and texture tasks at the back.
fn enqueue_android_prefetch_into_queue(
    q: &mut VecDeque<AndroidPrefetchTask>,
    tasks: Vec<AndroidPrefetchTask>,
) {
    let mut doc_tasks = Vec::new();
    for task in tasks {
        if matches!(task, AndroidPrefetchTask::Doc { .. }) {
            doc_tasks.push(task);
        } else {
            q.push_back(task);
        }
    }
    for task in doc_tasks.into_iter().rev() {
        q.push_front(task);
    }
}

fn mark_android_texture_consumed(guid: &str) {
    if let Ok(mut st) = android_prefetch().lock() {
        let active_gen = st.next_generation;
        if active_gen > st.cleared_through {
            st.consumed_textures.insert(guid.to_string(), active_gen);
        }
    }
}

fn is_android_texture_consumed(st: &AndroidPrefetchState, generation: u64, guid: &str) -> bool {
    st.consumed_textures
        .get(guid)
        .is_some_and(|&consumed_gen| consumed_gen >= generation)
}

#[inline]
fn is_android_prefetch_cancelled(generation: u64) -> bool {
    ANDROID_PREFETCH_CANCEL_GEN.load(Ordering::Acquire) >= generation
}

fn android_prefetch_worker_loop(pool: Arc<AndroidPrefetchPool>) {
    loop {
        let task = {
            let mut q = pool.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(t) = q.pop_front() {
                    break t;
                }
                q = pool.cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        match task {
            AndroidPrefetchTask::Texture { generation, asset } => {
                if is_android_prefetch_cancelled(generation) {
                    continue;
                }
                if let Ok(st) = android_prefetch().lock() {
                    if st.cleared_through >= generation
                        || st.texture_bytes >= ANDROID_PREFETCH_TEXTURE_MAX_BYTES
                        || st.textures.contains_key(&asset.guid)
                        || is_android_texture_consumed(&st, generation, &asset.guid)
                    {
                        continue;
                    }
                }
                let Some(file_bytes) = read_asset_bytes(&asset.pack_path, &asset.local_file) else {
                    continue;
                };
                if is_android_prefetch_cancelled(generation) {
                    continue;
                }
                let Some((gpu_texture, info)) =
                    prepare_imported_android_texture(&asset, file_bytes)
                else {
                    continue;
                };
                if is_android_prefetch_cancelled(generation) {
                    continue;
                }
                insert_prefetched_android_texture(
                    generation,
                    asset.guid.clone(),
                    gpu_texture,
                    info,
                );
            }
            AndroidPrefetchTask::Audio { generation, asset } => {
                if is_android_prefetch_cancelled(generation) {
                    continue;
                }
                let _ = ensure_extracted_asset(&asset.pack_path, &asset.local_file);
                if is_android_prefetch_cancelled(generation) {
                    continue;
                }
                unbound_mobile_runtime::audio::prefetch_project_clip_by_guid(&asset.guid);
            }
            AndroidPrefetchTask::Doc {
                generation,
                pack_path,
                local_file,
                follow_depth,
            } => {
                if is_android_prefetch_cancelled(generation) {
                    continue;
                }
                let already_cached = android_prefetch()
                    .lock()
                    .ok()
                    .is_some_and(|st| st.docs.contains_key(&pack_path));
                if already_cached {
                    continue;
                }
                let Some(Ok(decoded)) = read_udoc_raw_bytes(&pack_path, &local_file) else {
                    continue;
                };
                if is_android_prefetch_cancelled(generation) {
                    continue;
                }
                if follow_depth > 0
                    && let Ok(guids) = unbound_scene::extract_uyb_guids(&decoded)
                {
                    let follow_tasks = collect_android_follow_tasks(
                        generation,
                        &guids,
                        follow_depth.saturating_sub(1),
                    );
                    enqueue_android_prefetch_tasks(follow_tasks);
                }
                insert_prefetched_android_doc(generation, pack_path, decoded);
            }
            AndroidPrefetchTask::UmeshDocs {
                generation,
                pack_path,
                local_file,
                follow_depth,
            } => {
                if is_android_prefetch_cancelled(generation) {
                    continue;
                }
                let skip = android_prefetch().lock().ok().is_some_and(|st| {
                    st.cleared_through >= generation
                        || st.doc_bytes >= ANDROID_PREFETCH_DOCS_MAX_BYTES
                        || st.docs.contains_key(&pack_path)
                });
                if skip {
                    continue;
                }
                let Ok(decoded) = read_umesh_docs_fast(&pack_path, &local_file) else {
                    continue;
                };
                if is_android_prefetch_cancelled(generation) {
                    continue;
                }
                if follow_depth > 0
                    && let Ok(guids) = unbound_scene::extract_uyb_guids(&decoded)
                {
                    let follow_tasks = collect_android_follow_tasks(
                        generation,
                        &guids,
                        follow_depth.saturating_sub(1),
                    );
                    enqueue_android_prefetch_tasks(follow_tasks);
                }
                insert_prefetched_android_doc(generation, pack_path, decoded);
            }
        }
    }
}

fn collect_android_follow_tasks(
    generation: u64,
    guids: &[[u8; 16]],
    next_follow_depth: u8,
) -> Vec<AndroidPrefetchTask> {
    if guids.is_empty() || is_android_prefetch_cancelled(generation) {
        return Vec::new();
    }
    let mut candidate_hex: Vec<String> = guids
        .iter()
        .map(unbound_scene::format_guid16_lower)
        .collect();
    candidate_hex.sort();
    candidate_hex.dedup();

    let mut doc_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut umesh_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut audio_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut tex_tasks: Vec<AndroidPrefetchTask> = Vec::new();

    let Ok(table) = extracted_assets().lock() else {
        return Vec::new();
    };
    let mut st = android_prefetch().lock().ok();
    if st.as_ref().is_some_and(|s| s.cleared_through >= generation) {
        return Vec::new();
    }
    for hex in candidate_hex {
        let Some(asset) = table.by_guid.get(&hex) else {
            continue;
        };
        if asset.kind.eq_ignore_ascii_case("texture") {
            if st.as_ref().is_some_and(|s| {
                s.textures.contains_key(&asset.guid)
                    || is_android_texture_consumed(s, generation, &asset.guid)
            }) {
                continue;
            }
            tex_tasks.push(AndroidPrefetchTask::Texture {
                generation,
                asset: Arc::clone(asset),
            });
        } else if asset.kind.eq_ignore_ascii_case("audio") {
            audio_tasks.push(AndroidPrefetchTask::Audio {
                generation,
                asset: Arc::clone(asset),
            });
        } else if asset
            .local_file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("udoc"))
        {
            let should_queue = if let Some(s) = st.as_mut() {
                if s.docs.contains_key(&asset.pack_path) {
                    false
                } else {
                    let seen = s.dispatched_docs.entry(generation).or_default();
                    seen.len() < ANDROID_PREFETCH_MAX_DOCS && seen.insert(asset.pack_path.clone())
                }
            } else {
                false
            };
            if should_queue {
                doc_tasks.push(AndroidPrefetchTask::Doc {
                    generation,
                    pack_path: asset.pack_path.clone(),
                    local_file: asset.local_file.clone(),
                    follow_depth: next_follow_depth,
                });
            }
        } else if asset
            .local_file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
        {
            let should_queue = if let Some(s) = st.as_mut() {
                if s.docs.contains_key(&asset.pack_path) {
                    false
                } else {
                    let seen = s.dispatched_docs.entry(generation).or_default();
                    seen.len() < ANDROID_PREFETCH_MAX_DOCS && seen.insert(asset.pack_path.clone())
                }
            } else {
                false
            };
            if should_queue {
                umesh_tasks.push(AndroidPrefetchTask::UmeshDocs {
                    generation,
                    pack_path: asset.pack_path.clone(),
                    local_file: asset.local_file.clone(),
                    follow_depth: next_follow_depth,
                });
            }
        }
    }
    drop(st);
    drop(table);

    // Queue `.udoc` docs first (pushed to queue front so dependency discovery completes before
    // heavy decodes), followed by `.umesh` doc blobs, audio clip prefetch, then textures.
    let mut all = Vec::with_capacity(
        doc_tasks.len() + umesh_tasks.len() + audio_tasks.len() + tex_tasks.len(),
    );
    all.extend(doc_tasks);
    all.extend(umesh_tasks);
    all.extend(audio_tasks);
    all.extend(tex_tasks);
    all
}

fn insert_prefetched_android_texture(
    generation: u64,
    guid: String,
    gpu_texture: unbound_render::protocol::owned::Texture,
    info: ImportedTextureInfo,
) {
    let byte_len = gpu_texture.data.len();
    if byte_len > ANDROID_PREFETCH_TEXTURE_MAX_BYTES {
        return;
    }
    let Ok(mut st) = android_prefetch().lock() else {
        return;
    };
    if st.cleared_through >= generation
        || is_android_texture_consumed(&st, generation, &guid)
        || st.texture_bytes.saturating_add(byte_len) > ANDROID_PREFETCH_TEXTURE_MAX_BYTES
    {
        return;
    }
    if let Some((_, old_len, _, _)) = st
        .textures
        .insert(guid, (generation, byte_len, gpu_texture, info))
    {
        st.texture_bytes = st.texture_bytes.saturating_sub(old_len);
    }
    st.texture_bytes = st.texture_bytes.saturating_add(byte_len);
}

fn take_prefetched_android_texture(
    guid: &str,
) -> Option<(
    unbound_render::protocol::owned::Texture,
    ImportedTextureInfo,
)> {
    let mut st = android_prefetch().lock().ok()?;
    let (_, byte_len, tex, info) = st.textures.remove(guid)?;
    st.texture_bytes = st.texture_bytes.saturating_sub(byte_len);
    Some((tex, info))
}

fn insert_prefetched_android_doc(generation: u64, pack_path: String, decoded: Vec<u8>) {
    let byte_len = decoded.len();
    if byte_len > ANDROID_PREFETCH_DOCS_MAX_BYTES {
        return;
    }
    let Ok(mut st) = android_prefetch().lock() else {
        return;
    };
    if st.cleared_through >= generation
        || st.doc_bytes.saturating_add(byte_len) > ANDROID_PREFETCH_DOCS_MAX_BYTES
    {
        return;
    }
    if let Some((_, old)) = st.docs.insert(pack_path, (generation, decoded)) {
        st.doc_bytes = st.doc_bytes.saturating_sub(old.len());
    }
    st.doc_bytes = st.doc_bytes.saturating_add(byte_len);
}

fn take_prefetched_android_doc(pack_path: &str) -> Option<Vec<u8>> {
    let mut st = android_prefetch().lock().ok()?;
    let (_, decoded) = st.docs.remove(pack_path)?;
    st.doc_bytes = st.doc_bytes.saturating_sub(decoded.len());
    Some(decoded)
}

fn clear_android_prefetch(generation: u64) -> usize {
    let Ok(mut st) = android_prefetch().lock() else {
        return 0;
    };
    let mut freed = 0usize;
    if generation == 0 {
        st.cleared_through = st.next_generation;
        ANDROID_PREFETCH_CANCEL_GEN.store(st.cleared_through, Ordering::Release);
        freed = freed
            .saturating_add(st.texture_bytes)
            .saturating_add(st.doc_bytes);
        st.textures.clear();
        st.textures.shrink_to_fit();
        st.texture_bytes = 0;
        st.consumed_textures.clear();
        st.docs.clear();
        st.docs.shrink_to_fit();
        st.doc_bytes = 0;
        st.dispatched_docs.clear();
        if let Some(pool) = ANDROID_PREFETCH_POOL.get()
            && let Ok(mut q) = pool.queue.lock()
        {
            q.clear();
        }
        return freed;
    }
    if generation > st.cleared_through {
        st.cleared_through = generation;
        ANDROID_PREFETCH_CANCEL_GEN.store(generation, Ordering::Release);
    }
    st.dispatched_docs.retain(|&g, _| g > generation);
    st.consumed_textures.retain(|_, g| *g > generation);
    st.textures.retain(|_, (g, byte_len, _, _)| {
        if *g <= generation {
            freed = freed.saturating_add(*byte_len);
            false
        } else {
            true
        }
    });
    st.texture_bytes = st.textures.values().map(|(_, len, _, _)| *len).sum();
    st.docs.retain(|_, (g, bytes)| {
        if *g <= generation {
            freed = freed.saturating_add(bytes.len());
            false
        } else {
            true
        }
    });
    st.doc_bytes = st.docs.values().map(|(_, bytes)| bytes.len()).sum();
    if let Some(pool) = ANDROID_PREFETCH_POOL.get()
        && let Ok(mut q) = pool.queue.lock()
    {
        q.retain(|task| match task {
            AndroidPrefetchTask::Texture { generation: g, .. }
            | AndroidPrefetchTask::Audio { generation: g, .. }
            | AndroidPrefetchTask::Doc { generation: g, .. }
            | AndroidPrefetchTask::UmeshDocs { generation: g, .. } => *g > generation,
        });
    }
    freed
}

fn next_android_prefetch_generation() -> u64 {
    let mut st = android_prefetch().lock().unwrap_or_else(|e| e.into_inner());
    st.next_generation = st.next_generation.wrapping_add(1).max(1);
    st.next_generation
}

fn handle_android_scene_prefetch(req_str: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Request {
        key: String,
        #[serde(default)]
        #[allow(dead_code)]
        pack_atlases: bool,
    }
    let req: Request = serde_json::from_str(req_str)?;
    let Some((pack_path, local_file)) = resolve_document_candidate(&req.key) else {
        return Ok(r#"{"generation":0,"guids":[],"warmPrefabs":[]}"#.to_string());
    };
    let is_udoc = local_file
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("udoc"));
    if !is_udoc {
        return Ok(r#"{"generation":0,"guids":[],"warmPrefabs":[]}"#.to_string());
    }
    let Some(Ok(root_decoded)) = read_udoc_raw_bytes(&pack_path, &local_file) else {
        return Ok(r#"{"generation":0,"guids":[],"warmPrefabs":[]}"#.to_string());
    };
    let raw_guids = unbound_scene::extract_uyb_guids(&root_decoded).unwrap_or_default();
    let generation = next_android_prefetch_generation();
    insert_prefetched_android_doc(generation, pack_path, root_decoded);

    let mut tex_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut audio_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut doc_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut umesh_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut tex_guids: Vec<String> = Vec::new();
    let mut other_guids: Vec<String> = Vec::new();
    let mut seen_doc_paths: HashSet<String> = HashSet::new();
    if let Ok(table) = extracted_assets().lock() {
        for raw in &raw_guids {
            let hex = unbound_scene::format_guid16_lower(raw);
            let Some(asset) = table.by_guid.get(&hex) else {
                continue;
            };
            if asset.kind.eq_ignore_ascii_case("texture") {
                tex_guids.push(hex);
                tex_tasks.push(AndroidPrefetchTask::Texture {
                    generation,
                    asset: Arc::clone(asset),
                });
            } else if asset.kind.eq_ignore_ascii_case("audio") {
                audio_tasks.push(AndroidPrefetchTask::Audio {
                    generation,
                    asset: Arc::clone(asset),
                });
            } else if asset
                .local_file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("udoc"))
            {
                other_guids.push(hex);
                if seen_doc_paths.len() < ANDROID_PREFETCH_MAX_DOCS
                    && seen_doc_paths.insert(asset.pack_path.clone())
                {
                    doc_tasks.push(AndroidPrefetchTask::Doc {
                        generation,
                        pack_path: asset.pack_path.clone(),
                        local_file: asset.local_file.clone(),
                        follow_depth: ANDROID_PREFETCH_FOLLOW_DEPTH,
                    });
                }
            } else if asset
                .local_file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
            {
                if seen_doc_paths.len() < ANDROID_PREFETCH_MAX_DOCS
                    && seen_doc_paths.insert(asset.pack_path.clone())
                {
                    umesh_tasks.push(AndroidPrefetchTask::UmeshDocs {
                        generation,
                        pack_path: asset.pack_path.clone(),
                        local_file: asset.local_file.clone(),
                        follow_depth: ANDROID_PREFETCH_FOLLOW_DEPTH,
                    });
                }
            }
        }
    }
    if !seen_doc_paths.is_empty()
        && let Ok(mut st) = android_prefetch().lock()
    {
        st.dispatched_docs.insert(generation, seen_doc_paths);
    }

    // Leaf-first ordering: textures first so materials/prefabs find them already loaded.
    let mut reported: Vec<String> = Vec::with_capacity(
        (tex_guids.len() + other_guids.len()).min(ANDROID_PREFETCH_MAX_REPORTED_GUIDS),
    );
    for g in tex_guids.into_iter().chain(other_guids) {
        if reported.len() >= ANDROID_PREFETCH_MAX_REPORTED_GUIDS {
            break;
        }
        reported.push(g);
    }

    // Reverse worker texture order relative to `reported` so background workers decode from the
    // tail while managed `stepPreload` imports from the head, avoiding simultaneous duplicate
    // decode collisions on the first textures.
    tex_tasks.reverse();

    // Queue `.udoc` docs FIRST (pushed to queue front so multi-hop discovery completes first),
    // followed by `.umesh` doc blobs, audio clip prefetch, then heavy texture decodes.
    let mut all_tasks = Vec::with_capacity(
        doc_tasks.len() + umesh_tasks.len() + audio_tasks.len() + tex_tasks.len(),
    );
    all_tasks.extend(doc_tasks);
    all_tasks.extend(umesh_tasks);
    all_tasks.extend(audio_tasks);
    all_tasks.extend(tex_tasks);
    enqueue_android_prefetch_tasks(all_tasks);

    Ok(serde_json::json!({
        "generation": generation,
        "guids": reported,
        "warmPrefabs": Vec::<String>::new(),
    })
    .to_string())
}

fn handle_android_assets_prefetch(req_str: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        guids: Vec<String>,
    }
    let req: Request = serde_json::from_str(req_str)?;
    if req.guids.is_empty() {
        return Ok(r#"{"generation":0}"#.to_string());
    }
    let generation = next_android_prefetch_generation();
    let mut tex_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut audio_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut doc_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut umesh_tasks: Vec<AndroidPrefetchTask> = Vec::new();
    let mut seen: HashSet<String> = HashSet::with_capacity(req.guids.len());
    let mut seen_doc_paths: HashSet<String> = HashSet::new();
    if let Ok(table) = extracted_assets().lock() {
        for guid in &req.guids {
            let lower = guid.to_ascii_lowercase();
            if !seen.insert(lower.clone()) {
                continue;
            }
            let Some(asset) = table.by_guid.get(&lower) else {
                continue;
            };
            if asset.kind.eq_ignore_ascii_case("texture") {
                tex_tasks.push(AndroidPrefetchTask::Texture {
                    generation,
                    asset: Arc::clone(asset),
                });
            } else if asset.kind.eq_ignore_ascii_case("audio") {
                audio_tasks.push(AndroidPrefetchTask::Audio {
                    generation,
                    asset: Arc::clone(asset),
                });
            } else if seen_doc_paths.len() < ANDROID_PREFETCH_MAX_DOCS
                && asset
                    .local_file
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("udoc"))
                && seen_doc_paths.insert(asset.pack_path.clone())
            {
                doc_tasks.push(AndroidPrefetchTask::Doc {
                    generation,
                    pack_path: asset.pack_path.clone(),
                    local_file: asset.local_file.clone(),
                    follow_depth: ANDROID_PREFETCH_FOLLOW_DEPTH,
                });
            } else if seen_doc_paths.len() < ANDROID_PREFETCH_MAX_DOCS
                && asset
                    .local_file
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
                && seen_doc_paths.insert(asset.pack_path.clone())
            {
                umesh_tasks.push(AndroidPrefetchTask::UmeshDocs {
                    generation,
                    pack_path: asset.pack_path.clone(),
                    local_file: asset.local_file.clone(),
                    follow_depth: ANDROID_PREFETCH_FOLLOW_DEPTH,
                });
            }
        }
    }
    if !seen_doc_paths.is_empty()
        && let Ok(mut st) = android_prefetch().lock()
    {
        st.dispatched_docs.insert(generation, seen_doc_paths);
    }
    let mut all_tasks = Vec::with_capacity(
        doc_tasks.len() + umesh_tasks.len() + audio_tasks.len() + tex_tasks.len(),
    );
    all_tasks.extend(doc_tasks);
    all_tasks.extend(umesh_tasks);
    all_tasks.extend(audio_tasks);
    all_tasks.extend(tex_tasks);
    if all_tasks.is_empty() {
        return Ok(r#"{"generation":0}"#.to_string());
    }
    enqueue_android_prefetch_tasks(all_tasks);
    Ok(serde_json::json!({ "generation": generation }).to_string())
}

fn handle_android_scene_prefetch_clear(req_str: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        #[serde(default)]
        generation: u64,
    }
    let req: Request = if req_str.trim().is_empty() {
        Request { generation: 0 }
    } else {
        serde_json::from_str(req_str)?
    };
    let _ = clear_android_prefetch(req.generation);
    Ok("true".to_string())
}

static EXTRACTED_ASSETS: OnceLock<Mutex<ExtractedAssetTable>> = OnceLock::new();

#[cfg(target_os = "android")]
static ANDROID_APP_HANDLE: OnceLock<winit::platform::android::activity::AndroidApp> =
    OnceLock::new();

#[cfg(target_os = "android")]
fn set_android_app_handle(app: &winit::platform::android::activity::AndroidApp) {
    let _ = ANDROID_APP_HANDLE.set(app.clone());
}

/// Reads an asset from disk if already extracted, otherwise directly from APK `assets/`
/// (root `assets/<rel>` first for `StreamingAssets`, else `assets/unbound/{pack_path}`)
/// in memory without copying it onto `/data`.
fn read_asset_bytes(pack_path: &str, local_file: &std::path::Path) -> Option<Vec<u8>> {
    if let Ok(bytes) = std::fs::read(local_file) {
        return Some(bytes);
    }
    #[cfg(target_os = "android")]
    if !pack_path.is_empty()
        && let Some(app) = ANDROID_APP_HANDLE.get()
    {
        return crate::asset_pack::read_packed_android_asset(app, pack_path);
    }
    #[cfg(not(target_os = "android"))]
    let _ = pack_path;
    None
}

/// Bounded total byte budget and entry cap for `.umesh` APK payloads retained in the LRU cache
/// so multi-model scenes avoid re-reading and re-decompressing the same APK entries between
/// document load and mesh upload without exceeding the 4 MiB ceiling.
const UMESH_MRU_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;
const UMESH_LRU_CACHE_MAX_ENTRIES: usize = 8;

#[derive(Default)]
struct UmeshBytesLru {
    entries: VecDeque<(String, std::sync::Arc<Vec<u8>>)>,
    total_bytes: usize,
}

impl UmeshBytesLru {
    fn get(&mut self, pack_path: &str) -> Option<std::sync::Arc<Vec<u8>>> {
        let pos = self.entries.iter().position(|(p, _)| p == pack_path)?;
        let entry = self.entries.remove(pos)?;
        let arc = std::sync::Arc::clone(&entry.1);
        self.entries.push_back(entry);
        Some(arc)
    }

    fn insert(&mut self, pack_path: String, arc: std::sync::Arc<Vec<u8>>) {
        let len = arc.len();
        if len > UMESH_MRU_CACHE_MAX_BYTES {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|(p, _)| p == &pack_path)
            && let Some((_, old)) = self.entries.remove(pos)
        {
            self.total_bytes = self.total_bytes.saturating_sub(old.len());
        }
        while self.entries.len() >= UMESH_LRU_CACHE_MAX_ENTRIES
            || self.total_bytes.saturating_add(len) > UMESH_MRU_CACHE_MAX_BYTES
        {
            let Some((_, evicted)) = self.entries.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(evicted.len());
        }
        self.total_bytes = self.total_bytes.saturating_add(len);
        self.entries.push_back((pack_path, arc));
    }

    fn clear(&mut self) -> usize {
        let freed = self.total_bytes;
        self.entries.clear();
        self.total_bytes = 0;
        freed
    }
}

static LAST_UMESH_BYTES: OnceLock<Mutex<UmeshBytesLru>> = OnceLock::new();

static UDOC_PACK: OnceLock<
    Mutex<Option<std::sync::Arc<unbound_bundle::udocpack::UdocPackReader>>>,
> = OnceLock::new();

fn udoc_pack_slot()
-> &'static Mutex<Option<std::sync::Arc<unbound_bundle::udocpack::UdocPackReader>>> {
    UDOC_PACK.get_or_init(|| Mutex::new(None))
}

fn current_udoc_pack() -> Option<std::sync::Arc<unbound_bundle::udocpack::UdocPackReader>> {
    udoc_pack_slot()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().cloned())
}

fn refresh_udoc_pack(data_dir: &std::path::Path) {
    let local_pack = data_dir.join("docs.udocpack");
    let opened = if local_pack.is_file() {
        unbound_bundle::udocpack::UdocPackReader::open_file(&local_pack).ok()
    } else {
        #[cfg(target_os = "android")]
        {
            ANDROID_APP_HANDLE.get().and_then(|app| {
                crate::asset_pack::open_android_udoc_pack(app, "unbound/docs.udocpack")
            })
        }
        #[cfg(not(target_os = "android"))]
        {
            None
        }
    };
    if let Ok(mut slot) = udoc_pack_slot().lock() {
        *slot = opened.map(std::sync::Arc::new);
    }
}

/// Reads a `.udoc` payload directly from `docs.udocpack` when present, otherwise falling back to
/// a loose `.udoc` file on disk or in APK `assets/unbound/`. Returns raw `UYB3`/`UYB2` bytes.
fn read_udoc_raw_bytes(
    pack_path: &str,
    local_file: &std::path::Path,
) -> Option<anyhow::Result<Vec<u8>>> {
    if !pack_path.is_empty()
        && let Some(pack) = current_udoc_pack()
    {
        match pack.read_entry(pack_path) {
            Ok(Some(raw)) => return Some(Ok(raw)),
            Ok(None) => {}
            Err(err) => return Some(Err(err)),
        }
    }
    read_asset_bytes(pack_path, local_file).map(unbound_bundle::udoc::decode_owned)
}

/// Maximum total byte budget for parsed UYB2 sub-document indexes retained in native RAM.
const SUBDOC_INDEX_CACHE_MAX_ENTRIES: usize = 4;
const SUBDOC_INDEX_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;

static SUBDOC_INDEX_CACHE: OnceLock<Mutex<unbound_scene::Uyb2DocIndexCache>> = OnceLock::new();

fn subdoc_index_cache() -> &'static Mutex<unbound_scene::Uyb2DocIndexCache> {
    SUBDOC_INDEX_CACHE.get_or_init(|| {
        Mutex::new(unbound_scene::Uyb2DocIndexCache::new(
            SUBDOC_INDEX_CACHE_MAX_ENTRIES,
            SUBDOC_INDEX_CACHE_MAX_BYTES,
        ))
    })
}

/// Summary of native RAM caches released by [`trim_native_caches`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct NativeCacheTrimStats {
    pub freed_bytes: usize,
    pub cleared_umesh_bytes: usize,
    pub cleared_sprite_texel_bytes: usize,
    pub cleared_open_bundle_bytes: usize,
    pub cleared_bundle_block_cache_bytes: usize,
    pub cleared_udocpack_bytes: usize,
    pub cleared_prefetch_bytes: usize,
    pub cleared_subdoc_cache: bool,
    pub cleared_editor_resources: bool,
}

pub(crate) fn current_udoc_pack_counters() -> unbound_bundle::udocpack::UdocPackCounters {
    current_udoc_pack()
        .map(|pack| pack.counters())
        .unwrap_or_default()
}

/// Releases transient native decode and document caches (`.umesh` MRU buffer, UYB2/UYB3 sub-document
/// index cache, `.udocpack` chunk LRU cache, traced sprite texel cache, scene/asset prefetch
/// handoff cache, open AssetBundle serialized-file index & decoded-block caches, global UnityFS
/// AssetBundle decoded-block LRU cache, `DocumentLoader` prefab cache, and baked editor resources
/// cache) so Android `LowMemory` and `TrimMemory` callbacks return RAM to the OS promptly.
pub fn trim_native_caches() -> NativeCacheTrimStats {
    trim_native_caches_inner(true)
}

fn trim_native_caches_inner(clear_udocpack_full: bool) -> NativeCacheTrimStats {
    let mut stats = NativeCacheTrimStats::default();
    let cleared_prefetch = clear_android_prefetch(0)
        .saturating_add(unbound_mobile_runtime::audio::clear_prefetched_audio_cache());
    stats.cleared_prefetch_bytes = cleared_prefetch;
    stats.freed_bytes = stats.freed_bytes.saturating_add(cleared_prefetch);
    if let Some(cache) = LAST_UMESH_BYTES.get()
        && let Ok(mut guard) = cache.lock()
    {
        let cleared = guard.clear();
        stats.cleared_umesh_bytes = cleared;
        stats.freed_bytes = stats.freed_bytes.saturating_add(cleared);
    }
    if let Some(cache) = TRACED_SPRITE_TEXELS.get()
        && let Ok(mut guard) = cache.lock()
        && let Some((_, texels)) = guard.take()
    {
        let len = texels.rgba.as_ref().map_or(0, |b| b.len());
        stats.cleared_sprite_texel_bytes = len;
        stats.freed_bytes = stats.freed_bytes.saturating_add(len);
    }
    let cleared_open_bundles = crate::bundles::evict_all_caches();
    let cleared_remaining_blocks = unbound_bundle::bundle::evict_global_block_cache();
    let cleared_bundle_blocks = cleared_open_bundles.saturating_add(cleared_remaining_blocks);
    stats.cleared_open_bundle_bytes = cleared_open_bundles;
    stats.cleared_bundle_block_cache_bytes = cleared_bundle_blocks;
    stats.freed_bytes = stats.freed_bytes.saturating_add(cleared_bundle_blocks);
    if let Some(pack) = current_udoc_pack() {
        let cleared_pack = if clear_udocpack_full {
            pack.clear_cache()
        } else {
            pack.trim_cache_to(ROUTINE_UDOCPACK_WARM_CHUNKS, ROUTINE_UDOCPACK_WARM_BYTES)
        };
        stats.cleared_udocpack_bytes = cleared_pack;
        stats.freed_bytes = stats.freed_bytes.saturating_add(cleared_pack);
    }
    if let Some(cache) = SUBDOC_INDEX_CACHE.get()
        && let Ok(mut guard) = cache.lock()
    {
        guard.clear();
        stats.cleared_subdoc_cache = true;
    }
    if let Some(loader) = DOCUMENT_LOADER.get() {
        loader.invalidate(None);
    }
    stats.cleared_editor_resources = unbound_mobile_runtime::editor_resources::clear_cache();
    purge_native_allocator();
    stats
}

/// Asks the platform allocator to return freed pages promptly to the OS after bulk native cache
/// eviction or memory-pressure cleanup so Android Scudo / Linux glibc RSS/PSS drops immediately
/// instead of retaining freed pages in thread/secondary caches.
pub(crate) fn purge_native_allocator() {
    #[cfg(target_os = "android")]
    {
        // Bionic `<malloc.h>`: `M_PURGE = -101` (supported on Android 9+ / Scudo & jemalloc).
        // `mallopt` was introduced in Android API 26 (`__INTRODUCED_IN(26)`), whereas Unbound
        // links Android builds against API 24, so resolve it dynamically via `dlsym`.
        const M_PURGE: std::ffi::c_int = -101;
        type MalloptFn = unsafe extern "C" fn(std::ffi::c_int, std::ffi::c_int) -> std::ffi::c_int;
        static MALLOPT_FN: OnceLock<Option<MalloptFn>> = OnceLock::new();
        let mallopt_fn = *MALLOPT_FN.get_or_init(|| unsafe {
            let sym = libc::dlsym(libc::RTLD_DEFAULT, c"mallopt".as_ptr());
            if sym.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut std::ffi::c_void, MalloptFn>(sym))
            }
        });
        if let Some(mallopt) = mallopt_fn {
            unsafe {
                let _ = mallopt(M_PURGE, 0);
            }
        }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        unsafe {
            let _ = malloc_trim(0);
        }
    }
}

pub(crate) fn trim_caches_rpc_reply() -> String {
    let stats = trim_native_caches_inner(false);
    let remaining_block_cache_bytes = stats
        .cleared_bundle_block_cache_bytes
        .saturating_sub(stats.cleared_open_bundle_bytes);
    serde_json::json!({
        "freedBytes": stats.freed_bytes,
        "openBundleBytes": stats.cleared_open_bundle_bytes,
        "blockCacheBytes": remaining_block_cache_bytes,
        "udocpackBytes": stats.cleared_udocpack_bytes,
        "umeshBytes": stats.cleared_umesh_bytes,
        "spriteTexelBytes": stats.cleared_sprite_texel_bytes,
        "clearedSubdocCache": stats.cleared_subdoc_cache,
        "clearedEditorResources": stats.cleared_editor_resources,
    })
    .to_string()
}

fn load_android_subdoc_standalone(file_id: i64, target: &str) -> anyhow::Result<Vec<u8>> {
    let cache_key = target.to_ascii_lowercase();
    let cached = subdoc_index_cache()
        .lock()
        .ok()
        .and_then(|mut c| c.get(&cache_key));
    let index = if let Some(idx) = cached {
        idx
    } else {
        let raw_uyb2 = if let Some((pack_path, local_file)) = resolve_document_candidate(target) {
            if local_file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
            {
                read_umesh_docs_fast(&pack_path, &local_file)?
            } else if local_file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("udoc"))
            {
                read_udoc_raw_bytes(&pack_path, &local_file)
                    .ok_or_else(|| anyhow::anyhow!("missing .udoc asset {pack_path}"))??
            } else {
                return Ok(unbound_scene::empty_uyb2());
            }
        } else {
            return Ok(unbound_scene::empty_uyb2());
        };
        let built = std::sync::Arc::new(unbound_scene::Uyb2DocIndex::build(raw_uyb2)?);
        if let Ok(mut cache) = subdoc_index_cache().lock() {
            cache.insert(cache_key, std::sync::Arc::clone(&built));
        }
        built
    };
    Ok(index
        .extract_single_document(
            file_id,
            Some(&unbound_scene::STANDALONE_MODEL_SUBASSET_CLASSES),
        )?
        .unwrap_or_else(unbound_scene::empty_uyb2))
}

fn read_umesh_bytes_cached(
    pack_path: &str,
    local_file: &std::path::Path,
) -> anyhow::Result<std::sync::Arc<Vec<u8>>> {
    let cache = LAST_UMESH_BYTES.get_or_init(|| Mutex::new(UmeshBytesLru::default()));
    if let Ok(mut guard) = cache.lock()
        && let Some(cached_bytes) = guard.get(pack_path)
    {
        return Ok(cached_bytes);
    }
    let bytes = read_asset_bytes(pack_path, local_file)
        .ok_or_else(|| anyhow::anyhow!("missing .umesh asset {pack_path}"))?;
    let arc = std::sync::Arc::new(bytes);
    if arc.len() <= UMESH_MRU_CACHE_MAX_BYTES
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(pack_path.to_string(), std::sync::Arc::clone(&arc));
    }
    Ok(arc)
}

/// Reads a `.umesh` document blob directly from disk (if extracted) or in-memory from the APK
/// without copying the `.umesh` onto `/data`.
fn read_umesh_docs_fast(pack_path: &str, local_file: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    if local_file.is_file() {
        return unbound_bundle::umesh::read_docs_blob_from_file(local_file);
    }
    let bytes = read_umesh_bytes_cached(pack_path, local_file)?;
    unbound_bundle::umesh::read_docs_blob(&bytes)
}

/// Reads an indexed raw mesh payload (`UMB1` binary or legacy JSON) from a `.umesh` directly
/// from disk (if extracted) or in-memory from the APK without copying the `.umesh` onto `/data`.
fn read_umesh_payload_fast(
    pack_path: &str,
    local_file: &std::path::Path,
    index: usize,
) -> anyhow::Result<Vec<u8>> {
    if local_file.is_file() {
        return unbound_bundle::umesh::read_mesh_payload_from_file(local_file, index);
    }
    let bytes = read_umesh_bytes_cached(pack_path, local_file)?;
    unbound_bundle::umesh::read_mesh_payload(&bytes, index)
}

/// Reads an indexed mesh JSON payload from a `.umesh` directly from disk (if extracted) or
/// in-memory from the APK without copying the `.umesh` onto `/data`.
fn read_umesh_json_fast(
    pack_path: &str,
    local_file: &std::path::Path,
    index: usize,
) -> anyhow::Result<Vec<u8>> {
    if local_file.is_file() {
        return unbound_bundle::umesh::read_mesh_json_from_file(local_file, index);
    }
    let bytes = read_umesh_bytes_cached(pack_path, local_file)?;
    unbound_bundle::umesh::read_mesh_json(&bytes, index)
}

/// Reads an indexed binary `UMC1` animation clip payload from a `.umesh` directly from disk (if
/// extracted) or in-memory from the APK without copying the `.umesh` onto `/data`.
fn read_umesh_clip_fast(
    pack_path: &str,
    local_file: &std::path::Path,
    index: usize,
) -> anyhow::Result<Vec<u8>> {
    if local_file.is_file() {
        return unbound_bundle::umesh::read_clip_payload_from_file(local_file, index);
    }
    let bytes = read_umesh_bytes_cached(pack_path, local_file)?;
    unbound_bundle::umesh::read_clip_payload(&bytes, index)
}

/// Converts a `.umesh` mesh payload (`UMB1` binary or legacy JSON) directly into an
/// `unbound_render::protocol::owned::Mesh` via `unbound_render::ffi`.
fn parse_umesh_payload_to_owned_mesh(
    payload: &[u8],
) -> anyhow::Result<unbound_render::protocol::owned::Mesh> {
    unbound_render::ffi::parse_umesh_payload_to_owned_mesh(payload, crate::bundles::decode_base64)
}

/// Ensures `local_file` exists on disk, lazily extracting `pack_path` from the APK (trying root
/// `assets/<rel>` first for `StreamingAssets`, with fallback to `assets/unbound/{pack_path}`) on
/// first access when needed by path-based loaders (`DocumentLoader`, `AssetBundle`, `TextAsset`,
/// FreeType fonts, audio decoding).
fn ensure_extracted_asset(pack_path: &str, local_file: &std::path::Path) -> Option<PathBuf> {
    if local_file.is_file() {
        return Some(local_file.to_path_buf());
    }
    #[cfg(target_os = "android")]
    if !pack_path.is_empty()
        && let Some(app) = ANDROID_APP_HANDLE.get()
    {
        match crate::asset_pack::extract_packed_android_asset_to_file(app, pack_path, local_file) {
            Ok(true) => return Some(local_file.to_path_buf()),
            Ok(false) => {}
            Err(err) => {
                crate::android_log_warn(&format!(
                    "Unbound: lazy extraction of {pack_path} failed: {err:#}"
                ));
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = pack_path;
    None
}

/// Normalizes a managed-supplied bundle/asset path (backslash separators or relative paths) into
/// the absolute local path under `<data_dir>` when possible.
fn resolve_android_local_path(raw: &str, data_dir: Option<&std::path::Path>) -> PathBuf {
    let resolved = crate::bundles::resolve_bundle_path(raw, data_dir);
    if resolved.is_absolute() {
        resolved
    } else if let Some(base) = data_dir {
        base.join(resolved)
    } else {
        resolved
    }
}

/// Resolves the APK manifest `pack_path` corresponding to a `<data_dir>` local path, if any.
fn resolve_pack_path_for_local_path(local_path: &std::path::Path) -> Option<String> {
    extracted_assets().lock().ok().and_then(|t| {
        if let Some(p) = t.pack_path_by_local.get(local_path) {
            return Some(p.clone());
        }
        if !t.data_dir.as_os_str().is_empty()
            && let Ok(rel) = local_path.strip_prefix(&t.data_dir)
        {
            return Some(rel.to_string_lossy().replace('\\', "/"));
        }
        None
    })
}

/// Resolves a local path under `<data_dir>` (e.g. a lazily skipped `.bundle` or scene) and
/// extracts it from the APK if not yet present on disk.
fn ensure_extracted_local_path(local_path: &std::path::Path) -> Option<PathBuf> {
    if local_path.is_file() {
        return Some(local_path.to_path_buf());
    }
    let pack_path = resolve_pack_path_for_local_path(local_path)?;
    ensure_extracted_asset(&pack_path, local_path)
}

/// Queries the existence and byte size of a local path on disk or in the APK without extracting.
fn stat_local_or_apk_asset(local_path: &std::path::Path) -> Option<u64> {
    if let Ok(meta) = std::fs::metadata(local_path)
        && meta.is_file()
    {
        return Some(meta.len());
    }
    #[cfg(target_os = "android")]
    {
        if let Some(pack_path) = resolve_pack_path_for_local_path(local_path)
            && let Some(app) = ANDROID_APP_HANDLE.get()
        {
            return crate::asset_pack::packed_android_asset_size(app, &pack_path);
        }
    }
    None
}

/// Attempts to open a `Stored` APK asset backing `local_path` as a direct file-descriptor slice
/// `(File, offset, length)` without extracting to app-private storage.
#[cfg(target_os = "android")]
fn open_apk_fd_slice_for_local_path(
    local_path: &std::path::Path,
) -> Option<(std::fs::File, u64, u64)> {
    let pack_path = resolve_pack_path_for_local_path(local_path)?;
    let app = ANDROID_APP_HANDLE.get()?;
    crate::asset_pack::open_packed_android_asset_fd(app, &pack_path)
}

/// Returns whether a manifest asset under `assets/unbound/` should be extracted upfront at cold
/// launch (`ProjectSettings/*` and small non-`.bundle` `StreamingAssets/*` files that game C#
/// code or native plugins may read via direct filesystem APIs). All other assets (`.utex`,
/// `.umesh`, `.unity`, `.prefab`, `.mat`, `.asset`, `.wav`, `.bundle`, etc.) are read directly
/// from the APK or lazily extracted on first access.
pub(crate) fn should_extract_asset_upfront(pack_path: &str) -> bool {
    if pack_path.starts_with("ProjectSettings/") {
        return true;
    }
    if pack_path.starts_with("assets/Assets/StreamingAssets/") {
        return !pack_path.to_ascii_lowercase().ends_with(".bundle");
    }
    false
}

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
    let _ = clear_android_prefetch(0);
    if let Some(cache) = TRACED_SPRITE_TEXELS.get() {
        *cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    if let Some(cache) = SUBDOC_INDEX_CACHE.get()
        && let Ok(mut guard) = cache.lock()
    {
        guard.clear();
    }
    refresh_udoc_pack(&data_dir);
    if let Ok(mut table) = extracted_assets().lock() {
        table.data_dir = data_dir.clone();
        table.unity_to_local.clear();
        table.pack_path_by_local.clear();
        table.by_guid.clear();
        table.by_path.clear();
        table.resources_by_key.clear();
        table.texture_dimensions.clear();
        table.shaders_by_name = None;
        let expected_paths =
            manifest.scenes.len() + manifest.assets.len() + manifest.asset_index.len();
        table.pack_path_by_local.reserve(expected_paths);
        table
            .unity_to_local
            .reserve(expected_paths + manifest.scenes.len() + manifest.assets.len());
        table.by_guid.reserve(manifest.asset_index.len());
        table.by_path.reserve(manifest.asset_index.len());
        for scene in &manifest.scenes {
            let local = data_dir.join(&scene.pack_path);
            table
                .pack_path_by_local
                .insert(local.clone(), scene.pack_path.clone());
            table
                .unity_to_local
                .insert(scene.unity_path.clone(), local.clone());
            table.unity_to_local.insert(scene.pack_path.clone(), local);
        }
        for asset in &manifest.assets {
            let local = data_dir.join(asset);
            table
                .pack_path_by_local
                .insert(local.clone(), asset.clone());
            table.unity_to_local.insert(asset.clone(), local.clone());
            if let Some(stripped) = asset.strip_prefix("assets/") {
                table.unity_to_local.insert(stripped.to_string(), local);
            }
        }
        let mut preindexed_shaders: HashMap<String, (String, String)> = HashMap::new();
        let mut has_preindexed_shader_names = false;
        let mut has_missing_shader_name = false;
        for entry in &manifest.asset_index {
            let local = data_dir.join(&entry.pack_path);
            table
                .pack_path_by_local
                .insert(local.clone(), entry.pack_path.clone());
            table
                .unity_to_local
                .insert(entry.unity_path.clone(), local.clone());
            let main_file_id = entry.main_file_id;
            if let Some(declared) = entry.shader_name.as_deref()
                && !declared.is_empty()
            {
                has_preindexed_shader_names = true;
                match preindexed_shaders.get(declared) {
                    Some((path, _)) if path.as_str() <= entry.unity_path.as_str() => {}
                    _ => {
                        preindexed_shaders.insert(
                            declared.to_string(),
                            (entry.unity_path.clone(), entry.guid.to_ascii_lowercase()),
                        );
                    }
                }
            } else if entry.kind == "shader" {
                let lower_path = entry.unity_path.to_ascii_lowercase();
                if lower_path.ends_with(".shader") || lower_path.ends_with(".shadergraph") {
                    has_missing_shader_name = true;
                }
            }
            let indexed = Arc::new(IndexedAsset {
                guid: entry.guid.to_ascii_lowercase(),
                unity_path: entry.unity_path.clone(),
                pack_path: entry.pack_path.clone(),
                local_file: local,
                kind: entry.kind.clone(),
                main_file_id,
                main_name: entry.main_name.clone(),
                texture: entry.texture.clone(),
                audio: entry.audio.clone(),
            });
            let lower_path = indexed.unity_path.to_ascii_lowercase();
            let first_for_path = !table.by_path.contains_key(&lower_path);
            if first_for_path && let Some(key) = resources_key_from_unity_path(&entry.unity_path) {
                table
                    .resources_by_key
                    .entry(key)
                    .or_default()
                    .push(Arc::clone(&indexed));
            }
            table
                .by_guid
                .insert(indexed.guid.clone(), Arc::clone(&indexed));
            if first_for_path {
                table.by_path.insert(lower_path, indexed);
            }
        }
        if has_preindexed_shader_names && !has_missing_shader_name {
            table.shaders_by_name = Some(
                preindexed_shaders
                    .into_iter()
                    .map(|(shader_name, (_, guid))| (shader_name, guid))
                    .collect(),
            );
        }
    }
    document_loader().invalidate(None);
}

static DOCUMENT_LOADER: OnceLock<
    unbound_scene::DocumentLoader<fn(unbound_yaml::Guid) -> Option<PathBuf>>,
> = OnceLock::new();

fn locate_android_asset_by_guid(guid: unbound_yaml::Guid) -> Option<PathBuf> {
    let hex = guid.to_string().to_ascii_lowercase();
    let (pack_path, local_file) = extracted_assets().lock().ok().and_then(|t| {
        t.by_guid
            .get(&hex)
            .map(|e| (e.pack_path.clone(), e.local_file.clone()))
    })?;
    ensure_extracted_asset(&pack_path, &local_file)
}

/// The name a ShaderLab file declares: `Shader "Group/Name"` (after an optional UTF-8 BOM).
/// ShaderLab keywords are ASCII case-insensitive (`shader`, `Shader`, `SHADER`).
fn declared_shader_name(text: &str) -> Option<&str> {
    text.trim_start_matches('\u{feff}').lines().find_map(|l| {
        let trimmed = l.trim_start_matches('\u{feff}').trim();
        if trimmed.len() < 6
            || !trimmed.is_char_boundary(6)
            || !trimmed[..6].eq_ignore_ascii_case("Shader")
        {
            return None;
        }
        let rest = &trimmed[6..];
        if !rest.starts_with(|c: char| c.is_whitespace() || c == '"') {
            return None;
        }
        let start = rest.find('"')?;
        let end = rest[start + 1..].find('"')?;
        let name = rest[start + 1..start + 1 + end].trim();
        (!name.is_empty()).then_some(name)
    })
}

/// Resolves a project shader's GUID by declared ShaderLab name, caching the scan lazily.
/// Matches Unity 6000.0.71f1: when several files declare the same name, the first by asset path wins.
fn find_packed_shader_guid(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let mut table = extracted_assets().lock().ok()?;
    if table.shaders_by_name.is_none() {
        let mut first: HashMap<String, (String, String)> = HashMap::new();
        for asset in table.by_guid.values() {
            if asset.kind != "shader" && !asset.unity_path.to_ascii_lowercase().ends_with(".shader")
            {
                continue;
            }
            let Some(bytes) = read_asset_bytes(&asset.pack_path, &asset.local_file) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            if let Some(declared) = declared_shader_name(&text) {
                match first.get(declared) {
                    Some((path, _)) if path.as_str() <= asset.unity_path.as_str() => {}
                    _ => {
                        first.insert(
                            declared.to_string(),
                            (asset.unity_path.clone(), asset.guid.clone()),
                        );
                    }
                }
            }
        }
        table.shaders_by_name = Some(
            first
                .into_iter()
                .map(|(shader_name, (_, guid))| (shader_name, guid))
                .collect(),
        );
    }
    table.shaders_by_name.as_ref()?.get(name).cloned()
}

fn synthesize_android_umesh(
    _guid: unbound_yaml::Guid,
    file: &std::path::Path,
) -> Option<anyhow::Result<Vec<unbound_yaml::Document>>> {
    if !file
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
    {
        return None;
    }
    Some(
        unbound_bundle::umesh::read_docs_blob_from_file(file)
            .and_then(|blob| unbound_scene::decode_documents(&blob)),
    )
}

fn document_loader()
-> &'static unbound_scene::DocumentLoader<fn(unbound_yaml::Guid) -> Option<PathBuf>> {
    DOCUMENT_LOADER.get_or_init(|| {
        unbound_scene::DocumentLoader::new(
            locate_android_asset_by_guid as fn(unbound_yaml::Guid) -> Option<PathBuf>,
        )
        .with_synthesizer(Box::new(synthesize_android_umesh))
    })
}

static NATIVE_LIB_DIR: OnceLock<PathBuf> = OnceLock::new();

fn is_runtime_or_system_lib(so_name: &str) -> bool {
    matches!(
        so_name,
        "libunbound.so"
            | "libunbound_physx.so"
            | "libcoreclr.so"
            | "libclrjit.so"
            | "libcrypto.so"
            | "libssl.so"
            | "libc.so"
            | "libm.so"
            | "libdl.so"
            | "liblog.so"
            | "libz.so"
            | "libandroid.so"
            | "libEGL.so"
            | "libGLESv2.so"
            | "libGLESv3.so"
            | "libvulkan.so"
            | "libstdc++.so"
            | "libc++_shared.so"
    ) || so_name.starts_with("libSystem.")
}

/// Resolves a managed P/Invoke native library name against packaged `.so` files in the APK's
/// native library directory, loading it through Java's `System.loadLibrary` (so ART runs
/// `JNI_OnLoad` with the app `ClassLoader`) and `UnityPluginLoad` before returning its `dlopen`
/// handle. Returns null for system or runtime libraries so .NET falls back to its default loader.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_resolve_native_library(
    name: *const u8,
    len: i32,
) -> *mut c_void {
    if name.is_null() || len <= 0 {
        return std::ptr::null_mut();
    }
    let slice = unsafe { std::slice::from_raw_parts(name, len as usize) };
    let Ok(raw) = std::str::from_utf8(slice) else {
        return std::ptr::null_mut();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('/') || trimmed.contains('\\') {
        return std::ptr::null_mut();
    }
    let so_name = if trimmed.starts_with("lib") && trimmed.ends_with(".so") {
        trimmed.to_string()
    } else if trimmed.ends_with(".so") {
        format!("lib{trimmed}")
    } else if trimmed.starts_with("lib") {
        format!("{trimmed}.so")
    } else {
        format!("lib{trimmed}.so")
    };
    if is_runtime_or_system_lib(&so_name) {
        return std::ptr::null_mut();
    }
    let Some(dir) = NATIVE_LIB_DIR.get() else {
        return std::ptr::null_mut();
    };
    if !dir.join(&so_name).is_file() {
        return std::ptr::null_mut();
    }
    crate::plugins::ensure_plugin_loaded_handle(&so_name)
}

fn resolve_document_candidate(req_path: &str) -> Option<(String, PathBuf)> {
    let trimmed = req_path.strip_prefix("raw:").unwrap_or(req_path);
    let normalized = trimmed.replace('\\', "/");
    extracted_assets().lock().ok().and_then(|table| {
        let lower = normalized.to_ascii_lowercase();
        if let Some(indexed) = table.by_guid.get(&lower) {
            return Some((indexed.pack_path.clone(), indexed.local_file.clone()));
        }
        if let Some(indexed) = table.by_path.get(&lower) {
            return Some((indexed.pack_path.clone(), indexed.local_file.clone()));
        }
        if let Some(p) = table.unity_to_local.get(&normalized) {
            let pack = table.pack_path_by_local.get(p).cloned().unwrap_or_default();
            return Some((pack, p.clone()));
        }
        let as_local = PathBuf::from(&normalized);
        if let Some(pack) = table.pack_path_by_local.get(&as_local) {
            return Some((pack.clone(), as_local));
        }
        let direct = table.data_dir.join(&normalized);
        if direct.is_file() || table.pack_path_by_local.contains_key(&direct) {
            let pack = table
                .pack_path_by_local
                .get(&direct)
                .cloned()
                .unwrap_or_else(|| normalized.clone());
            return Some((pack, direct));
        }
        let under_assets = table.data_dir.join("assets").join(&normalized);
        if under_assets.is_file() || table.pack_path_by_local.contains_key(&under_assets) {
            let pack = table
                .pack_path_by_local
                .get(&under_assets)
                .cloned()
                .unwrap_or_else(|| format!("assets/{normalized}"));
            return Some((pack, under_assets));
        }
        None
    })
}

fn resolve_local_document_path(req_path: &str) -> Option<PathBuf> {
    if let Some((pack_path, local_file)) = resolve_document_candidate(req_path)
        && let Some(resolved) = ensure_extracted_asset(&pack_path, &local_file)
    {
        return Some(resolved);
    }
    let trimmed = req_path.strip_prefix("raw:").unwrap_or(req_path);
    let normalized = trimmed.replace('\\', "/");
    let as_path = PathBuf::from(&normalized);
    ensure_extracted_local_path(&as_path)
}

fn decode_image_bytes_bottom_up(
    path_hint: Option<&std::path::Path>,
    bytes: &[u8],
) -> Option<(u32, u32, bool, Vec<u8>)> {
    let is_jpeg = bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF;
    let img = image::load_from_memory(bytes)
        .or_else(|e| {
            if let Some(p) = path_hint
                && let Ok(fmt) = image::ImageFormat::from_path(p)
            {
                image::load_from_memory_with_format(bytes, fmt)
            } else {
                Err(e)
            }
        })
        .ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut raw = rgba.into_raw();
    flip_rows_rgba8(&mut raw, w as usize, h as usize);
    Some((w, h, is_jpeg, raw))
}

#[cfg(test)]
fn decode_indexed_texture(guid_lower: &str) -> Option<(IndexedAsset, DecodedTexture)> {
    let indexed = extracted_assets()
        .lock()
        .ok()
        .and_then(|t| t.by_guid.get(guid_lower).cloned())?;
    let file_bytes = read_asset_bytes(&indexed.pack_path, &indexed.local_file)?;
    let (w, h, rgba_bottom_up) = if unbound_bundle::utex::is_utex(&file_bytes) {
        let utex = unbound_bundle::utex::decode(&file_bytes).ok()?;
        drop(file_bytes);
        let rgba = unbound_bundle::utex::decode_to_rgba8(
            utex.format,
            utex.width,
            utex.height,
            utex.blocks(),
        )
        .ok()?;
        (utex.width, utex.height, rgba)
    } else {
        let (w, h, _, rgba) = decode_image_bytes_bottom_up(Some(&indexed.local_file), &file_bytes)?;
        drop(file_bytes);
        (w, h, rgba)
    };
    if let Ok(mut table) = extracted_assets().lock() {
        table
            .texture_dimensions
            .insert(guid_lower.to_string(), (w, h));
    }
    let decoded = DecodedTexture {
        width: w,
        height: h,
        rgba_bottom_up,
    };
    Some(((*indexed).clone(), decoded))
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

/// Frees a [`NativeBuffer`] previously returned by `unbound_android_*` FFI entry points.
///
/// # Safety
/// `buf` must be empty or have been returned by this library and freed at most once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_free_buffer(buf: NativeBuffer) {
    // SAFETY: Caller guarantees `buf` is empty or originated from `NativeBuffer::from_vec`/`from_boxed_slice`.
    let _ = unsafe { buf.into_boxed_slice() };
}

pub(crate) fn resolve_packed_asset_file_by_guid(guid: &str) -> Option<PathBuf> {
    let key = guid.to_ascii_lowercase();
    let (pack_path, local_file) = extracted_assets().lock().ok().and_then(|t| {
        t.by_guid
            .get(&key)
            .map(|e| (e.pack_path.clone(), e.local_file.clone()))
    })?;
    ensure_extracted_asset(&pack_path, &local_file)
}

pub(crate) fn resolve_packed_audio_meta_by_guid(guid: &str) -> Option<PackedAudioMeta> {
    let key = guid.to_ascii_lowercase();
    extracted_assets()
        .lock()
        .ok()
        .and_then(|t| t.by_guid.get(&key).and_then(|e| e.audio.clone()))
}

/// Prepares the GPU upload packet and managed [`ImportedTextureInfo`] for a packed Android
/// texture (`.utex` container or raw PNG/JPG/TGA/BMP/GIF), preserving full `.utex` mip chains and
/// generating sRGB-aware RGBA8 mip chains for non-`.utex` textures whose `.meta` enables mipmaps.
fn prepare_imported_android_texture(
    indexed: &IndexedAsset,
    file_bytes: Vec<u8>,
) -> Option<(
    unbound_render::protocol::owned::Texture,
    ImportedTextureInfo,
)> {
    let meta = indexed.texture.as_ref();
    let filter_mode = meta.map(|m| m.filter_mode).unwrap_or(1);
    let wrap_u = meta.map(|m| m.wrap_u).unwrap_or(1);
    let wrap_v = meta.map(|m| m.wrap_v).unwrap_or(1);
    let wrap_w = meta.map(|m| m.wrap_w).unwrap_or(1);
    let aniso_level = meta.map(|m| m.aniso_level).unwrap_or(1);
    let readable = meta.map(|m| m.readable).unwrap_or(false);
    let sprite_count = meta.map(|m| m.sprites.len() as i32).unwrap_or(0);

    let is_cubemap_meta = meta.map(|m| m.is_cubemap).unwrap_or(false);
    let mipmaps_enabled = meta.map(|m| m.mipmaps).unwrap_or(false);
    let usage_mode = meta.map(|m| m.usage_mode).unwrap_or(0);
    let ignore_mipmap_limit = meta.map(|m| i32::from(m.ignore_mipmap_limit)).unwrap_or(0);
    let (
        width,
        height,
        mip_count,
        layers,
        dimension,
        srgb,
        proto_fmt,
        texture_format,
        eff_wrap_u,
        eff_wrap_v,
        eff_wrap_w,
        eff_filter,
        all_bytes,
    ) = if unbound_bundle::utex::is_utex(&file_bytes) {
        let utex = unbound_bundle::utex::decode(&file_bytes).ok()?;
        drop(file_bytes);
        let srgb = if utex.format.is_hdr() {
            false
        } else {
            meta.map(|m| m.srgb).unwrap_or(utex.srgb)
        };
        let w = utex.width.max(1);
        let h = utex.height.max(1);
        let fmt = utex.format;
        let unity_fmt = fmt.unity_texture_format();
        let proto_fmt = unbound_mobile_runtime::assets::utex_to_protocol_format(fmt, srgb);
        let wu = meta.map(|m| m.wrap_u).unwrap_or(utex.wrap_mode as i32);
        let wv = meta.map(|m| m.wrap_v).unwrap_or(utex.wrap_v as i32);
        let ww = meta.map(|m| m.wrap_w).unwrap_or(utex.wrap_w as i32);
        let flt = meta
            .map(|m| m.filter_mode)
            .unwrap_or(utex.filter_mode as i32);
        let (dim, layers, mut mips, mut bytes) =
            unbound_mobile_runtime::assets::pack_utex_into_gpu(utex);
        if mips == 1
            && mipmaps_enabled
            && fmt == unbound_bundle::utex::UtexFormat::Rgba8
            && dim == 2
            && layers == 1
            && (w > 1 || h > 1)
        {
            (mips, bytes) =
                unbound_mobile_runtime::assets::append_rgba8_mip_chain(bytes, w, h, srgb);
        }
        (
            w, h, mips, layers, dim, srgb, proto_fmt, unity_fmt, wu, wv, ww, flt, bytes,
        )
    } else {
        let (w, h, is_jpeg, mut rgba_bottom_up) =
            decode_image_bytes_bottom_up(Some(&indexed.local_file), &file_bytes)?;
        drop(file_bytes);
        if !is_jpeg && meta.map(|m| m.alpha_is_transparency).unwrap_or(false) {
            dilate_transparent_edges_rgba8(&mut rgba_bottom_up, w, h);
        }
        let srgb = meta.map(|m| m.srgb).unwrap_or(true);
        let (mips, face_bytes) = if mipmaps_enabled && (w > 1 || h > 1) {
            unbound_mobile_runtime::assets::append_rgba8_mip_chain(rgba_bottom_up, w, h, srgb)
        } else {
            (1, rgba_bottom_up)
        };
        let is_cube = is_cubemap_meta && w == h;
        let (dim, layers, data) = if is_cube {
            // Raw decoded pixels and generated mips are bottom-up; GPU cubemap faces are top-down.
            let mut face_top_down = face_bytes;
            let mut offset = 0usize;
            for level in 0..mips {
                let mw = (w >> level).max(1) as usize;
                let mh = (h >> level).max(1) as usize;
                let len = mw * mh * 4;
                if offset + len > face_top_down.len() {
                    break;
                }
                if mh > 1 {
                    unbound_mobile_runtime::assets::flip_rows_by_height(
                        &mut face_top_down[offset..offset + len],
                        mh,
                    );
                }
                offset += len;
            }
            let mut buf = Vec::with_capacity(face_top_down.len().saturating_mul(6));
            for _ in 0..6 {
                buf.extend_from_slice(&face_top_down);
            }
            (4, 6, buf)
        } else {
            (2, 1, face_bytes)
        };
        (
            w,
            h,
            mips,
            layers,
            dim,
            srgb,
            if srgb { 0 } else { 1 },
            4, // TextureFormat.RGBA32
            wrap_u,
            wrap_v,
            wrap_w,
            filter_mode,
            data,
        )
    };

    let texture = unbound_render::protocol::owned::Texture {
        width: width as i32,
        height: height as i32,
        format: proto_fmt,
        filter_mode: eff_filter,
        wrap_u: eff_wrap_u,
        wrap_v: eff_wrap_v,
        wrap_w: eff_wrap_w,
        aniso_level,
        mip_count,
        layers,
        dimension,
        data: all_bytes,
        render_target: false,
        random_write: false,
        auto_generate_mips: false,
        defer_mips: false,
        retain_resolve: false,
        bind_ms: false,
        depth_compare: None,
        samples: 1,
        depth_bits: 0,
        logical: None,
        screen_order: false,
        blue_first: false,
        packed: 0,
    };
    let info = ImportedTextureInfo {
        width: width as i32,
        height: height as i32,
        mip_count,
        srgb: i32::from(srgb),
        filter_mode: eff_filter,
        wrap_u: eff_wrap_u,
        wrap_v: eff_wrap_v,
        aniso_level,
        readable: i32::from(readable),
        sprite_count,
        format: proto_fmt,
        dimension,
        wrap_w: eff_wrap_w,
        texture_format,
        usage_mode,
        ignore_mipmap_limit,
    };
    Some((texture, info))
}

/// Imports a packed texture asset by GUID (uploading host-compressed `.utex` ETC2/ASTC blocks
/// directly to the GPU when present, otherwise decoding PNG/JPG/TGA/BMP/GIF to RGBA8) and fills
/// `out_info` matching `Native.ImportTexture`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_import_texture(
    handle: u64,
    guid: *const u8,
    guid_len: i32,
    out_info: *mut ImportedTextureInfo,
) -> i32 {
    if guid.is_null() || guid_len <= 0 || out_info.is_null() {
        return 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(guid, guid_len as usize) };
    let guid_str = String::from_utf8_lossy(slice).to_ascii_lowercase();
    mark_android_texture_consumed(&guid_str);
    let (gpu_texture, info) = if let Some(prefetched) = take_prefetched_android_texture(&guid_str) {
        prefetched
    } else {
        let Some(indexed) = extracted_assets()
            .lock()
            .ok()
            .and_then(|t| t.by_guid.get(&guid_str).cloned())
        else {
            return 1;
        };
        let Some(file_bytes) = read_asset_bytes(&indexed.pack_path, &indexed.local_file) else {
            return 1;
        };
        let Some(prepared) = prepare_imported_android_texture(&indexed, file_bytes) else {
            return 1;
        };
        prepared
    };

    if let Ok(mut table) = extracted_assets().lock() {
        table.texture_dimensions.insert(
            guid_str,
            (info.width.max(1) as u32, info.height.max(1) as u32),
        );
    }

    crate::unified_render::upload_imported_texture(handle, gpu_texture);

    unsafe {
        *out_info = info;
    }
    0
}

/// Decodes in-memory PNG/JPG/TGA/BMP/GIF bytes for `ImageConversion.LoadImage` into bottom-up RGBA8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_image_decode(
    bytes: *const u8,
    length: i32,
    out_width: *mut i32,
    out_height: *mut i32,
    out_is_jpeg: *mut i32,
    out_buf: *mut NativeBuffer,
) -> i32 {
    if bytes.is_null()
        || length <= 0
        || out_width.is_null()
        || out_height.is_null()
        || out_is_jpeg.is_null()
        || out_buf.is_null()
    {
        return 0;
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, length as usize) };
    let Some((w, h, is_jpeg, raw)) = decode_image_bytes_bottom_up(None, slice) else {
        unsafe { *out_buf = NativeBuffer::empty() };
        return 0;
    };
    unsafe {
        *out_width = w as i32;
        *out_height = h as i32;
        *out_is_jpeg = i32::from(is_jpeg);
        *out_buf = NativeBuffer::from_vec(raw);
    }
    1
}

/// Rasterizes a legacy `UnityEngine.Font` glyph into an 8-bit top-row-first coverage buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_font_glyph(
    font: u64,
    codepoint: u32,
    size: f32,
    style: i32,
    out_info: *mut crate::fonts::GlyphInfo,
    out_buf: *mut NativeBuffer,
) -> i32 {
    if out_info.is_null() || out_buf.is_null() {
        return 0;
    }
    unsafe {
        *out_info = crate::fonts::GlyphInfo::default();
        *out_buf = NativeBuffer::empty();
    }
    let Some((info, cov)) = crate::fonts::render_legacy_glyph(font, codepoint, size, style) else {
        return 0;
    };
    unsafe {
        *out_info = info;
        if !cov.is_empty() {
            *out_buf = NativeBuffer::from_vec(cov);
        }
    }
    1
}

/// Returns the TrueType/OpenType glyph index for `codepoint` in `font` (or 0 if missing).
#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_font_glyph_index(font: u64, codepoint: u32) -> u32 {
    crate::fonts::glyph_index(font, codepoint)
}

/// Rasterizes a TextCore/TMP glyph by glyph index for dynamic font atlases.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_font_render_glyph(
    font: u64,
    glyph: u32,
    pixel_size: i32,
    load_flags: i32,
    render_mode: i32,
    padding: i32,
    out_info: *mut crate::fonts::TextCoreGlyphInfo,
    out_buf: *mut NativeBuffer,
) -> i32 {
    if out_info.is_null() || out_buf.is_null() {
        return 0;
    }
    unsafe {
        *out_info = crate::fonts::TextCoreGlyphInfo::default();
        *out_buf = NativeBuffer::empty();
    }
    let Some((info, pixels)) = crate::fonts::render_textcore_glyph(
        font,
        glyph,
        pixel_size,
        load_flags,
        render_mode,
        padding,
    ) else {
        return 0;
    };
    unsafe {
        *out_info = info;
        if !pixels.is_empty() {
            *out_buf = NativeBuffer::from_vec(pixels);
        }
    }
    1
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
    if let Some(res) = crate::unified_render::handle_render_call(name.as_ref(), &req_str) {
        return match res {
            Ok(reply) => {
                unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                0
            }
            Err(err) => {
                unsafe { *out_buf = NativeBuffer::from_vec(err.to_string().into_bytes()) };
                1
            }
        };
    }
    match name.as_ref() {
        "display-info" => match handle_display_info(&req_str) {
            Ok(reply) => {
                unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                0
            }
            Err(err) => {
                let msg = format!("display-info: {err:#}");
                unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                1
            }
        },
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
                // Lazily materialize files that managed importers open directly via `info.File`
                // (`TextAsset`, `Font`, UI Toolkit, ComputeShader, VideoClip, scripts, unknown),
                // without extracting textures, shaders, audio, or models resolved directly from APK.
                if matches!(
                    a.kind.as_str(),
                    "text"
                        | "font"
                        | "uxml"
                        | "uss"
                        | "tss"
                        | "compute"
                        | "video"
                        | "script"
                        | "unknown"
                ) {
                    let _ = ensure_extracted_asset(&a.pack_path, &a.local_file);
                }
                let main_file_id = if a.main_file_id != 0 {
                    a.main_file_id
                } else if a.kind == "yaml" && a.local_file.is_file() {
                    yaml_first_file_id(&a.local_file)
                } else if a.kind == "model"
                    && a.local_file.extension().and_then(|e| e.to_str()) == Some("umesh")
                    && a.local_file.is_file()
                {
                    unbound_bundle::umesh::read_main_file_id_from_file(&a.local_file).unwrap_or(0)
                } else {
                    0
                };
                let reply = serde_json::json!({
                    "guid": a.guid,
                    "path": a.unity_path,
                    "file": a.local_file.to_string_lossy(),
                    "kind": a.kind,
                    "mainFileId": main_file_id,
                    "mainName": a.main_name,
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
        "shader-find" => {
            let req_json: serde_json::Value =
                serde_json::from_str(&req_str).unwrap_or(serde_json::Value::Null);
            let shader_name = req_json.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let guid = find_packed_shader_guid(shader_name)
                .or_else(|| crate::unified_render::precompiled_shader_guid(shader_name))
                .unwrap_or_default();
            let reply = serde_json::json!(guid).to_string();
            unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
            0
        }
        "texture-sprites" => {
            let req_json: serde_json::Value =
                serde_json::from_str(&req_str).unwrap_or(serde_json::Value::Null);
            let guid = req_json
                .get("guid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let (tex_name, dims, sprites, secondary) = extracted_assets()
                .lock()
                .ok()
                .and_then(|t| {
                    let a = t.by_guid.get(&guid)?;
                    let dims = t
                        .texture_dimensions
                        .get(&guid)
                        .map(|&(w, h)| (w as f32, h as f32));
                    let name = a
                        .local_file
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    let list = a
                        .texture
                        .as_ref()
                        .map(|m| m.sprites.clone())
                        .unwrap_or_default();
                    let secondary = a
                        .texture
                        .as_ref()
                        .map(|m| m.secondary_textures.clone())
                        .unwrap_or_default();
                    Some((name, dims, list, secondary))
                })
                .unwrap_or_default();
            let secondary_json: Vec<serde_json::Value> = secondary
                .iter()
                .map(|t| serde_json::json!({ "name": t.name, "guid": t.guid }))
                .collect();
            let needs_tight_trace = sprites.iter().any(|s| s.mesh_type == 1 || s.polygon);
            let traced_texels = if needs_tight_trace {
                resolve_android_sprite_texels(&guid).ok()
            } else {
                None
            };
            let json_sprites: Vec<serde_json::Value> = sprites
                .iter()
                .map(|s| {
                    let mut rect = s.rect;
                    if let Some((dw, dh)) = dims.or_else(|| {
                        traced_texels
                            .as_ref()
                            .map(|t| (t.width as f32, t.height as f32))
                    }) && sprites.len() == 1
                        && rect[2] <= 1.0
                        && rect[3] <= 1.0
                        && dw > 1.0
                    {
                        rect = [0.0, 0.0, dw, dh];
                    }
                    let mut entry = serde_json::json!({
                        "fileId": s.file_id,
                        "name": s.name,
                        "spriteId": s.sprite_id,
                        "rect": rect,
                        "pivot": s.pivot,
                        "border": s.border,
                        "pixelsPerUnit": s.pixels_per_unit,
                        "meshType": s.mesh_type,
                        "polygon": s.polygon,
                    });
                    if let Some(ref texels) = traced_texels
                        && let Some(geometry) =
                            unbound_assets::sprite_mesh::sprite_geometry_default_packed(
                                texels.width,
                                texels.height,
                                texels.rgba.as_deref(),
                                rect,
                                s.pivot,
                                s.pixels_per_unit,
                                s.mesh_type,
                                s.polygon,
                            )
                        && let Some(obj) = entry.as_object_mut()
                    {
                        if let Some(mesh) = geometry.mesh {
                            obj.insert("mesh".to_string(), serde_json::json!(mesh));
                        }
                        obj.insert(
                            "textureRectBounds".to_string(),
                            serde_json::json!(geometry.texture_rect),
                        );
                    }
                    if !secondary_json.is_empty()
                        && let Some(obj) = entry.as_object_mut()
                    {
                        obj.insert(
                            "secondaryTextures".to_string(),
                            serde_json::Value::Array(secondary_json.clone()),
                        );
                    }
                    entry
                })
                .collect();
            let reply = serde_json::json!({
                "name": tex_name,
                "sprites": json_sprites,
            })
            .to_string();
            unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
            0
        }
        "texture-pixels" => {
            let req_json: serde_json::Value =
                serde_json::from_str(&req_str).unwrap_or(serde_json::Value::Null);
            let guid = req_json
                .get("guid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let mip_idx = req_json.get("mip").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
            let layer_opt = req_json
                .get("layer")
                .and_then(|v| v.as_u64())
                .map(|l| l as u32);
            let resolved: Option<(u32, u32, i32, Vec<u8>)> = (|| {
                let indexed = extracted_assets()
                    .lock()
                    .ok()
                    .and_then(|t| t.by_guid.get(&guid).cloned())?;
                let file_bytes = read_asset_bytes(&indexed.pack_path, &indexed.local_file)?;
                let meta = indexed.texture.as_ref();
                let mipmaps_enabled = meta.map(|m| m.mipmaps).unwrap_or(false);
                if unbound_bundle::utex::is_utex(&file_bytes) {
                    let utex = unbound_bundle::utex::decode(&file_bytes).ok()?;
                    if let Some(sub) = utex.subresource(layer_opt.unwrap_or(0), mip_idx) {
                        if utex.format.is_hdr() {
                            let mut f32s = unbound_bundle::utex::decode_to_rgba32f(
                                utex.format,
                                sub.width,
                                sub.height,
                                &sub.data,
                            )
                            .ok()?;
                            unbound_mobile_runtime::assets::orient_decoded_utex_subresource_cpu_bottom_up(
                                utex.dimension,
                                utex.format,
                                sub.height,
                                &mut f32s,
                            );
                            Some((sub.width, sub.height, 2, f32s))
                        } else {
                            let mut rgba8 = unbound_bundle::utex::decode_to_rgba8(
                                utex.format,
                                sub.width,
                                sub.height,
                                &sub.data,
                            )
                            .ok()?;
                            unbound_mobile_runtime::assets::orient_decoded_utex_subresource_cpu_bottom_up(
                                utex.dimension,
                                utex.format,
                                sub.height,
                                &mut rgba8,
                            );
                            Some((sub.width, sub.height, 0, rgba8))
                        }
                    } else if mip_idx > 0
                        && mipmaps_enabled
                        && utex.mip_count == 1
                        && utex.format == unbound_bundle::utex::UtexFormat::Rgba8
                        && utex.dimension == unbound_bundle::utex::UtexDimension::Tex2D
                        && utex.layer_count == 1
                        && layer_opt.unwrap_or(0) == 0
                    {
                        let base = utex.subresource(0, 0)?;
                        let srgb = meta.map(|m| m.srgb).unwrap_or(utex.srgb);
                        let (mw, mh, mip_rgba) =
                            unbound_mobile_runtime::assets::extract_rgba8_mip_level(
                                &base.data,
                                utex.width.max(1),
                                utex.height.max(1),
                                srgb,
                                mip_idx,
                            )?;
                        Some((mw, mh, 0, mip_rgba))
                    } else {
                        None
                    }
                } else {
                    let (w, h, is_jpeg, mut rgba_bottom_up) =
                        decode_image_bytes_bottom_up(Some(&indexed.local_file), &file_bytes)?;
                    drop(file_bytes);
                    if !is_jpeg && meta.map(|m| m.alpha_is_transparency).unwrap_or(false) {
                        dilate_transparent_edges_rgba8(&mut rgba_bottom_up, w, h);
                    }
                    if let Ok(mut table) = extracted_assets().lock() {
                        table.texture_dimensions.insert(guid.clone(), (w, h));
                    }
                    let srgb = meta.map(|m| m.srgb).unwrap_or(true);
                    if mip_idx > 0 && mipmaps_enabled {
                        let (mw, mh, mip_rgba) =
                            unbound_mobile_runtime::assets::extract_rgba8_mip_level(
                                &rgba_bottom_up,
                                w,
                                h,
                                srgb,
                                mip_idx,
                            )?;
                        Some((mw, mh, 0, mip_rgba))
                    } else if mip_idx == 0 {
                        Some((w, h, 0, rgba_bottom_up))
                    } else {
                        None
                    }
                }
            })();
            if let Some((w, h, fmt, data)) = resolved {
                let reply = serde_json::json!({
                    "width": w,
                    "height": h,
                    "format": fmt,
                    "rgba": base64_encode(&data),
                })
                .to_string();
                unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                0
            } else {
                let err = format!("texture-pixels: asset {guid} not decoded");
                unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                1
            }
        }
        method if method.starts_with("font-") => {
            let resolve_guid = |guid: &str| {
                let lower = guid.to_ascii_lowercase();
                let (pack_path, local_file) = extracted_assets().lock().ok().and_then(|t| {
                    t.by_guid
                        .get(&lower)
                        .map(|e| (e.pack_path.clone(), e.local_file.clone()))
                })?;
                ensure_extracted_asset(&pack_path, &local_file)
            };
            let resolve_path = |path: &str| resolve_local_document_path(path);
            match crate::fonts::handle_font_call(method, &req_str, resolve_guid, resolve_path) {
                Some(Ok(body)) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(body.into_bytes()) };
                    0
                }
                Some(Err(err)) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                    1
                }
                None => {
                    let msg = format!("unsupported font method: {method}");
                    unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        "model-mesh" => {
            let req_json: serde_json::Value =
                serde_json::from_str(&req_str).unwrap_or(serde_json::Value::Null);
            let guid = req_json
                .get("guid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let index = req_json.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let entry = extracted_assets().lock().ok().and_then(|t| {
                t.by_guid
                    .get(&guid)
                    .map(|a| (a.pack_path.clone(), a.local_file.clone()))
            });
            match entry {
                Some((pack, local)) => match read_umesh_json_fast(&pack, &local, index) {
                    Ok(json_bytes) => {
                        unsafe { *out_buf = NativeBuffer::from_vec(json_bytes) };
                        0
                    }
                    Err(err) => {
                        let msg = format!("model-mesh {guid}[{index}]: {err:#}");
                        unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                        1
                    }
                },
                None => {
                    let msg = format!("model-mesh: no asset {guid}");
                    unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        "texture-raw" => {
            let req_json: serde_json::Value =
                serde_json::from_str(&req_str).unwrap_or(serde_json::Value::Null);
            let guid = req_json
                .get("guid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let entry = extracted_assets().lock().ok().and_then(|t| {
                t.by_guid
                    .get(&guid)
                    .map(|a| (a.pack_path.clone(), a.local_file.clone()))
            });
            match entry {
                Some((pack_path, local_file)) => match read_asset_bytes(&pack_path, &local_file)
                    .ok_or_else(|| anyhow::anyhow!("asset not readable"))
                    .and_then(|bytes| unbound_bundle::utex::decode(&bytes))
                {
                    Ok(utex) => {
                        let raw_b64 = if utex.mips.len() <= 1 {
                            base64_encode(utex.blocks())
                        } else {
                            let total: usize = utex.mips.iter().map(|m| m.data.len()).sum();
                            let mut all = Vec::with_capacity(total);
                            for m in &utex.mips {
                                all.extend_from_slice(&m.data);
                            }
                            base64_encode(&all)
                        };
                        let reply = serde_json::json!({
                            "format": utex.format.unity_texture_format(),
                            "raw": raw_b64,
                        })
                        .to_string();
                        unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                        0
                    }
                    Err(err) => {
                        let msg = format!("texture-raw {guid}: {err:#}");
                        unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                        1
                    }
                },
                None => {
                    let msg = format!("texture-raw: no asset {guid}");
                    unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        "texture-decode-blocks" => {
            let measured = MEASURED_RUNTIME_ENCODER.load(Ordering::Relaxed);
            match unbound_mobile_runtime::rpc::decode_blocks_json(&req_str, measured) {
                Ok(reply) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                    0
                }
                Err(err) => {
                    let msg = format!("texture-decode-blocks: {err:#}");
                    unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        "upload-model-mesh" => {
            #[derive(serde::Deserialize)]
            struct UploadModelMeshReq {
                handle: u64,
                guid: String,
                #[serde(default)]
                index: usize,
            }
            match serde_json::from_str::<UploadModelMeshReq>(&req_str)
                .map_err(anyhow::Error::from)
                .and_then(|r| {
                    let guid = r.guid.to_ascii_lowercase();
                    let (pack, local) = extracted_assets()
                        .lock()
                        .ok()
                        .and_then(|t| {
                            t.by_guid
                                .get(&guid)
                                .map(|a| (a.pack_path.clone(), a.local_file.clone()))
                        })
                        .ok_or_else(|| anyhow::anyhow!("upload-model-mesh: no asset {guid}"))?;
                    let payload = read_umesh_payload_fast(&pack, &local, r.index)?;
                    let owned = parse_umesh_payload_to_owned_mesh(&payload)?;
                    drop(payload);
                    crate::unified_render::upload_imported_mesh(r.handle, owned);
                    Ok(())
                }) {
                Ok(()) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(b"{}".to_vec()) };
                    0
                }
                Err(err) => {
                    crate::android_log_warn(&format!(
                        "Unbound: upload-model-mesh fallback ({err:#})"
                    ));
                    unsafe { *out_buf = NativeBuffer::from_vec(b"false".to_vec()) };
                    0
                }
            }
        }
        "model-messages" => {
            unsafe {
                *out_buf = NativeBuffer::from_vec(br#"{"errors":[],"warnings":[]}"#.to_vec())
            };
            0
        }
        "ensure-asset" => {
            let req_json: serde_json::Value =
                serde_json::from_str(&req_str).unwrap_or(serde_json::Value::Null);
            let exists = req_json
                .get("path")
                .and_then(|v| v.as_str())
                .and_then(|p| ensure_extracted_local_path(std::path::Path::new(p)))
                .is_some();
            let reply = if exists { "true" } else { "false" };
            unsafe { *out_buf = NativeBuffer::from_vec(reply.as_bytes().to_vec()) };
            0
        }
        "asset-stat" => {
            let data_dir = extracted_assets()
                .lock()
                .ok()
                .and_then(|t| (!t.data_dir.as_os_str().is_empty()).then(|| t.data_dir.clone()));
            let req_json: serde_json::Value =
                serde_json::from_str(&req_str).unwrap_or(serde_json::Value::Null);
            let size = req_json.get("path").and_then(|v| v.as_str()).and_then(|p| {
                let resolved = resolve_android_local_path(p, data_dir.as_deref());
                stat_local_or_apk_asset(&resolved)
            });
            let reply = match size {
                Some(len) => serde_json::json!({ "exists": true, "size": len }).to_string(),
                None => "{\"exists\":false}".to_string(),
            };
            unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
            0
        }
        "bundle-open" => {
            let data_dir = extracted_assets()
                .lock()
                .ok()
                .and_then(|t| (!t.data_dir.as_os_str().is_empty()).then(|| t.data_dir.clone()));
            if let Ok(req_json) = serde_json::from_str::<serde_json::Value>(&req_str)
                && let Some(p) = req_json.get("path").and_then(|v| v.as_str())
                && !p.is_empty()
            {
                let lookup = resolve_android_local_path(p, data_dir.as_deref());
                if !lookup.is_file() {
                    #[cfg(target_os = "android")]
                    if let Some((file, apk_off, apk_len)) =
                        open_apk_fd_slice_for_local_path(&lookup)
                    {
                        let req_offset =
                            req_json.get("offset").and_then(|v| v.as_u64()).unwrap_or(0);
                        let req_crc = req_json
                            .get("crc")
                            .and_then(|v| v.as_u64())
                            .and_then(|v| u32::try_from(v).ok())
                            .unwrap_or(0);
                        let req_report_crc = req_json
                            .get("reportCrc")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let Some(slice_len) = apk_len.checked_sub(req_offset) else {
                            let msg = "the offset lies past the file's end".to_string();
                            unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                            return 1;
                        };
                        let Some(slice_off) = apk_off.checked_add(req_offset) else {
                            let msg = "archive slice overflows file bounds".to_string();
                            unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                            return 1;
                        };
                        return match crate::bundles::open_file_slice_request(
                            file,
                            slice_off,
                            slice_len,
                            req_crc,
                            req_report_crc,
                        ) {
                            Ok(reply) => {
                                unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                                0
                            }
                            Err(err) => {
                                let msg = format!("{err:#}");
                                unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                                1
                            }
                        };
                    }
                    let _ = ensure_extracted_local_path(&lookup);
                }
            }
            match crate::bundles::open_request(&req_str, data_dir.as_deref()) {
                Ok(reply) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                    0
                }
                Err(err) => {
                    let msg = format!("{err:#}");
                    unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        "bundle-close" => match crate::bundles::close_request(&req_str) {
            Ok(reply) => {
                unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                0
            }
            Err(err) => {
                let msg = format!("{err:#}");
                unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                1
            }
        },
        "bundle-trim-caches" | "trim-native-caches" => {
            let reply = trim_caches_rpc_reply();
            unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
            0
        }
        "scene-prefetch" => match handle_android_scene_prefetch(&req_str) {
            Ok(reply) => {
                unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                0
            }
            Err(err) => {
                let msg = format!("{err:#}");
                unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                1
            }
        },
        "assets-prefetch" => match handle_android_assets_prefetch(&req_str) {
            Ok(reply) => {
                unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                0
            }
            Err(err) => {
                let msg = format!("{err:#}");
                unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                1
            }
        },
        "scene-prefetch-clear" => match handle_android_scene_prefetch_clear(&req_str) {
            Ok(reply) => {
                unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                0
            }
            Err(err) => {
                let msg = format!("{err:#}");
                unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                1
            }
        },
        "bundle-cache-form" => {
            let data_dir = extracted_assets()
                .lock()
                .ok()
                .and_then(|t| (!t.data_dir.as_os_str().is_empty()).then(|| t.data_dir.clone()));
            if let Ok(req_json) = serde_json::from_str::<serde_json::Value>(&req_str)
                && let Some(src) = req_json.get("source").and_then(|v| v.as_str())
                && !src.is_empty()
            {
                let p = resolve_android_local_path(src, data_dir.as_deref());
                if !p.is_file() {
                    let _ = ensure_extracted_local_path(&p);
                }
            }
            match crate::bundles::cache_form_request(&req_str) {
                Ok(reply) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
                    0
                }
                Err(err) => {
                    let msg = format!("{err:#}");
                    unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        audio_method if audio_method.starts_with("audio-") => {
            match crate::audio::handle_audio_call(audio_method, &req_str) {
                Some(Ok(json)) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(json.into_bytes()) };
                    0
                }
                Some(Err(err)) => {
                    let msg = format!("{name}: {err:#}");
                    unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
                None => {
                    crate::android_log_warn(&format!(
                        "Unbound: unsupported Android native RPC method: {name}"
                    ));
                    let msg = format!("unsupported Android native RPC method: {name}");
                    unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        "asset-list" => {
            let entries: Vec<serde_json::Value> = extracted_assets()
                .lock()
                .ok()
                .map(|t| {
                    t.by_guid
                        .values()
                        .map(|a| {
                            serde_json::json!({
                                "guid": a.guid,
                                "path": a.unity_path,
                                "kind": a.kind,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let reply = serde_json::Value::Array(entries).to_string();
            unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
            0
        }
        "memory-stats" => {
            let sprite_textures = extracted_assets()
                .lock()
                .ok()
                .map(|t| {
                    t.by_guid
                        .values()
                        .filter(|a| a.kind.eq_ignore_ascii_case("texture"))
                        .count()
                })
                .unwrap_or(0);
            let (cached_models, cached_model_bytes) = LAST_UMESH_BYTES
                .get()
                .and_then(|m| m.lock().ok())
                .map(|g| (g.entries.len(), g.total_bytes))
                .unwrap_or((0, 0));
            let reply = unbound_mobile_runtime::rpc::memory_stats_json(
                sprite_textures,
                0,
                0,
                cached_models,
                cached_model_bytes,
            );
            unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
            0
        }
        "builtin-shader-source" => {
            unsafe { *out_buf = NativeBuffer::from_vec(b"null".to_vec()) };
            0
        }
        "editor-resource" => {
            let data_dir = extracted_assets()
                .lock()
                .ok()
                .map(|t| t.data_dir.clone())
                .unwrap_or_default();
            match unbound_mobile_runtime::editor_resources::handle_editor_resource(
                &data_dir,
                &req_str,
                "Android",
                read_asset_bytes,
            ) {
                Ok(json) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(json.into_bytes()) };
                    0
                }
                Err(err) => {
                    let msg = format!("editor-resource failed: {err:#}");
                    unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        "sprite-geometry" => match handle_android_sprite_geometry(&req_str) {
            Ok(json) => {
                unsafe { *out_buf = NativeBuffer::from_vec(json.into_bytes()) };
                0
            }
            Err(err) => {
                let msg = format!("sprite-geometry failed: {err:#}");
                unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                1
            }
        },
        "ime-state" => {
            let reply = handle_ime_state();
            unsafe { *out_buf = NativeBuffer::from_vec(reply.into_bytes()) };
            0
        }
        "ime-request" => match handle_ime_request(&req_str) {
            Ok(json) => {
                unsafe { *out_buf = NativeBuffer::from_vec(json.into_bytes()) };
                0
            }
            Err(err) => {
                let msg = format!("ime-request failed: {err:#}");
                unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                1
            }
        },
        "lighting-data" => {
            let resolve = |guid: &str| {
                let hex = guid.to_ascii_lowercase();
                let (pack_path, local_file) = extracted_assets().lock().ok().and_then(|t| {
                    t.by_guid
                        .get(&hex)
                        .map(|e| (e.pack_path.clone(), e.local_file.clone()))
                })?;
                ensure_extracted_asset(&pack_path, &local_file)
            };
            match unbound_mobile_runtime::lighting::lighting_data_request(&req_str, resolve) {
                Ok(json) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(json.into_bytes()) };
                    0
                }
                Err(e) => {
                    let err = format!("lighting-data failed: {e:#}");
                    unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                    1
                }
            }
        }
        other => {
            if let Some(res) =
                unbound_mobile_runtime::rpc::handle_common_mobile_call(other, &req_str)
            {
                match res {
                    Ok(json) => {
                        unsafe { *out_buf = NativeBuffer::from_vec(json.into_bytes()) };
                        0
                    }
                    Err(err) => {
                        let msg = format!("{other}: {err:#}");
                        unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                        1
                    }
                }
            } else {
                let msg = format!("unsupported Android native RPC method: {other}");
                crate::android_log_warn(&msg);
                unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
                1
            }
        }
    }
}

/// Maximum decoded RGBA8 sprite-sheet size retained in the 1-entry `TRACED_SPRITE_TEXELS` MRU
/// cache (4 MiB = 1024×1024 RGBA8). Larger atlases (e.g. 4096×4096 = 64 MiB) are still traced on
/// demand without pinning tens of megabytes permanently in native RAM.
const TRACED_SPRITE_TEXELS_MAX_BYTES: usize = 4 * 1024 * 1024;

static TRACED_SPRITE_TEXELS: OnceLock<
    Mutex<
        Option<(
            String,
            unbound_mobile_runtime::sprite_geometry::DecodedSpriteTexels,
        )>,
    >,
> = OnceLock::new();

fn resolve_android_sprite_texels(
    guid_lower: &str,
) -> anyhow::Result<unbound_mobile_runtime::sprite_geometry::DecodedSpriteTexels> {
    use anyhow::Context as _;
    let cache = TRACED_SPRITE_TEXELS.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_guid, texels)) = guard.as_ref()
            && cached_guid == guid_lower
        {
            return Ok(texels.clone());
        }
    }

    let indexed = extracted_assets()
        .lock()
        .ok()
        .and_then(|t| t.by_guid.get(guid_lower).cloned())
        .with_context(|| format!("sprite-geometry: texture guid `{guid_lower}` not found"))?;
    let file_bytes = read_asset_bytes(&indexed.pack_path, &indexed.local_file)
        .with_context(|| format!("sprite-geometry: failed to read `{}`", indexed.pack_path))?;

    let decoded = if unbound_bundle::utex::is_utex(&file_bytes) {
        let res = unbound_mobile_runtime::sprite_geometry::decode_utex_sprite_texels(&file_bytes)?;
        drop(file_bytes);
        res
    } else {
        let (w, h, _, rgba) = decode_image_bytes_bottom_up(Some(&indexed.local_file), &file_bytes)
            .with_context(|| {
                format!("sprite-geometry: failed to decode `{}`", indexed.pack_path)
            })?;
        drop(file_bytes);
        unbound_mobile_runtime::sprite_geometry::DecodedSpriteTexels {
            width: w,
            height: h,
            rgba: Some(std::sync::Arc::<[u8]>::from(rgba)),
        }
    };

    if let Ok(mut table) = extracted_assets().lock() {
        table
            .texture_dimensions
            .insert(guid_lower.to_string(), (decoded.width, decoded.height));
    }
    let texel_bytes = decoded.rgba.as_ref().map_or(0, |b| b.len());
    if texel_bytes <= TRACED_SPRITE_TEXELS_MAX_BYTES {
        *cache.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((guid_lower.to_string(), decoded.clone()));
    } else {
        *cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    Ok(decoded)
}

fn handle_android_sprite_geometry(request: &str) -> anyhow::Result<String> {
    unbound_mobile_runtime::sprite_geometry::handle_sprite_geometry(
        request,
        resolve_android_sprite_texels,
    )
}

fn handle_ime_state() -> String {
    serde_json::json!({
        "available": false,
        "silent": true,
        "composition": "",
        "cursor": serde_json::Value::Null,
        "selected": false,
    })
    .to_string()
}

fn handle_ime_request(request: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ImeRequest {
        #[allow(dead_code)]
        enabled: bool,
        position: [f32; 2],
    }
    let r: ImeRequest = serde_json::from_str(request)?;
    if !r.position.iter().all(|v| v.is_finite()) {
        anyhow::bail!("ime-request: the position {:?} is not finite", r.position);
    }
    Ok("{}".to_string())
}

/// Resolves the compatibility profile for a packed Unity version string (falling back to the
/// measured `6000.0.71f1` profile if parsing fails).
pub(crate) fn compat_profile_for_version(unity_version: &str) -> Option<unbound_compat::Profile> {
    let version = unity_version
        .parse::<unbound_compat::UnityVersion>()
        .unwrap_or(unbound_compat::UnityVersion::new(6000, 0, 71));
    unbound_compat::Profile::for_version(version)
        .or_else(|_| {
            unbound_compat::Profile::for_version(unbound_compat::UnityVersion::new(6000, 0, 71))
        })
        .ok()
}

/// Returns the compatibility-profile feature names enabled for `unity_version`,
/// matching desktop `Unbound.Host` (`ProjectInfo.Features`) so legacy script GUID
/// remapping (e.g. `ImplicitUguiReferences` for pre-package `UnityEngine.UI.dll`
/// GUIDs) resolves identically on Android.
pub(crate) fn compat_features_for_version(unity_version: &str) -> Vec<&'static str> {
    let Some(profile) = compat_profile_for_version(unity_version) else {
        return Vec::new();
    };
    unbound_compat::Feature::ALL
        .iter()
        .copied()
        .filter(|&feature| profile.has(feature))
        .map(unbound_compat::Feature::name)
        .collect()
}

/// Returns the built-in resource table JSON for `unity_version`.
#[cfg(target_os = "android")]
fn builtin_resources_for_version(unity_version: &str) -> serde_json::Value {
    let Some(profile) = compat_profile_for_version(unity_version) else {
        return serde_json::Value::Object(Default::default());
    };
    let mut table: serde_json::Value =
        serde_json::from_str(profile.builtin_resources()).unwrap_or(serde_json::Value::Null);
    if let Some(map) = table.as_object_mut() {
        map.remove("source");
        map.remove("removed");
    }
    table
}

/// Handles a binary `Native.CallBinary` request (`bundle-open`) on Android without Base64
/// overhead, keeping raw downloaded AssetBundle bytes in a direct slice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_call_binary(
    method: *const u8,
    method_len: i32,
    req: *const u8,
    req_len: i32,
    blob: *const u8,
    blob_len: i64,
    out_json: *mut NativeBuffer,
    out_blob: *mut NativeBuffer,
) -> i32 {
    if out_json.is_null() || out_blob.is_null() {
        return 1;
    }
    unsafe {
        *out_json = NativeBuffer::empty();
        *out_blob = NativeBuffer::empty();
    }
    if method.is_null() || method_len <= 0 {
        return 1;
    }
    let method_str =
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(method, method_len as usize) });
    let req_str = if !req.is_null() && req_len > 0 {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(req, req_len as usize) })
            .into_owned()
    } else {
        String::new()
    };
    let blob_slice: &[u8] = if !blob.is_null() && blob_len > 0 {
        unsafe { std::slice::from_raw_parts(blob, blob_len as usize) }
    } else {
        &[]
    };

    match method_str.as_ref() {
        "model-clip-curves" => {
            #[derive(serde::Deserialize)]
            struct Req {
                guid: String,
                #[serde(default)]
                index: usize,
            }
            let parsed: Req = match serde_json::from_str(&req_str) {
                Ok(r) => r,
                Err(err) => {
                    let msg = format!("model-clip-curves invalid request: {err}");
                    unsafe { *out_json = NativeBuffer::from_vec(msg.into_bytes()) };
                    return 1;
                }
            };
            let guid = parsed.guid.trim().to_ascii_lowercase();
            let entry = extracted_assets().lock().ok().and_then(|t| {
                t.by_guid
                    .get(&guid)
                    .map(|a| (a.pack_path.clone(), a.local_file.clone()))
            });
            match entry {
                Some((pack, local)) => match read_umesh_clip_fast(&pack, &local, parsed.index) {
                    Ok(umc1) => {
                        unsafe {
                            *out_json = NativeBuffer::from_vec(b"{}".to_vec());
                            *out_blob = NativeBuffer::from_vec(umc1);
                        }
                        0
                    }
                    Err(err) => {
                        let msg = format!("model-clip-curves {guid}[{}]: {err:#}", parsed.index);
                        unsafe { *out_json = NativeBuffer::from_vec(msg.into_bytes()) };
                        1
                    }
                },
                None => {
                    let msg = format!("model-clip-curves: no asset {guid}");
                    unsafe { *out_json = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        "bundle-open" => {
            #[derive(serde::Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Req {
                #[serde(default)]
                crc: u32,
                #[serde(default)]
                report_crc: bool,
            }
            let parsed: Req = match serde_json::from_str(&req_str) {
                Ok(r) => r,
                Err(err) => {
                    let msg = format!("bundle-open invalid request: {err}");
                    unsafe { *out_json = NativeBuffer::from_vec(msg.into_bytes()) };
                    return 1;
                }
            };
            let opened = crate::bundles::open_owned(blob_slice.to_vec(), parsed.crc);
            let reply = match opened {
                Ok(ok) => Ok(ok),
                Err(err) if parsed.report_crc => {
                    match err.downcast_ref::<unbound_bundle::bundle::CrcMismatch>() {
                        Some(m) => Ok(serde_json::json!({
                            "crcMismatch": { "expected": m.expected, "actual": m.actual }
                        })
                        .to_string()),
                        None => Err(err),
                    }
                }
                Err(err) => Err(err),
            };
            match reply {
                Ok(json_str) => {
                    unsafe { *out_json = NativeBuffer::from_vec(json_str.into_bytes()) };
                    0
                }
                Err(err) => {
                    let msg = format!("{err:#}");
                    unsafe { *out_json = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        other if other.starts_with("font-") => {
            let resolve_guid = |guid: &str| {
                let lower = guid.to_ascii_lowercase();
                let (pack_path, local_file) = extracted_assets().lock().ok().and_then(|t| {
                    t.by_guid
                        .get(&lower)
                        .map(|e| (e.pack_path.clone(), e.local_file.clone()))
                })?;
                ensure_extracted_asset(&pack_path, &local_file)
            };
            let resolve_path = |path: &str| resolve_local_document_path(path);
            match crate::fonts::handle_font_call_binary(
                other,
                blob_slice,
                resolve_guid,
                resolve_path,
            ) {
                Some(Ok(out_bytes)) => {
                    unsafe {
                        *out_blob = NativeBuffer::from_vec(out_bytes);
                    }
                    0
                }
                Some(Err(err)) => {
                    unsafe { *out_json = NativeBuffer::from_vec(err.into_bytes()) };
                    1
                }
                None => {
                    let msg = format!("unsupported Android binary font call '{other}'");
                    unsafe { *out_json = NativeBuffer::from_vec(msg.into_bytes()) };
                    1
                }
            }
        }
        other => {
            if let Some(res) = unbound_mobile_runtime::rpc::handle_common_mobile_call_binary(
                other, &req_str, blob_slice,
            ) {
                match res {
                    Ok((json_str, out_bytes)) => {
                        unsafe {
                            *out_json = NativeBuffer::from_vec(json_str.into_bytes());
                            *out_blob = NativeBuffer::from_vec(out_bytes);
                        }
                        return 0;
                    }
                    Err(err) => {
                        let msg = format!("{err:#}");
                        unsafe { *out_json = NativeBuffer::from_vec(msg.into_bytes()) };
                        return 1;
                    }
                }
            }
            let msg = format!("unsupported Android binary call '{other}'");
            unsafe { *out_json = NativeBuffer::from_vec(msg.into_bytes()) };
            1
        }
    }
}

/// Tracks whether the active project's compat profile selects the measured runtime EAC16 encoder.
static MEASURED_RUNTIME_ENCODER: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

/// Decodes a Unity block-compressed texture level (BC/ETC2/ASTC/DXT) to RGBA8 — or unsigned EAC
/// (`flags == 0x2`, `eac16`) to normalized RGBA `f32` — via direct binary FFI without JSON overhead.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_texture_decode_blocks(
    format: i32,
    width: u32,
    height: u32,
    flags: u32,
    blocks: *const u8,
    blocks_len: i64,
    out_buf: *mut NativeBuffer,
) -> i32 {
    if out_buf.is_null() {
        return 1;
    }
    unsafe { *out_buf = NativeBuffer::empty() };
    if blocks.is_null() || blocks_len <= 0 || width == 0 || height == 0 {
        let msg = b"invalid block texture decode arguments".to_vec();
        unsafe { *out_buf = NativeBuffer::from_vec(msg) };
        return 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(blocks, blocks_len as usize) };
    let measured = MEASURED_RUNTIME_ENCODER.load(Ordering::Relaxed);
    match unbound_mobile_runtime::rpc::decode_blocks_binary(
        format, width, height, flags, slice, measured,
    ) {
        Ok(rgba) => {
            unsafe { *out_buf = NativeBuffer::from_vec(rgba) };
            0
        }
        Err(err) => {
            let msg = format!("{err:#}");
            unsafe { *out_buf = NativeBuffer::from_vec(msg.into_bytes()) };
            1
        }
    }
}

/// Decodes one texel from a single compressed texture block (`NativeApi.DecodeBlockTexel`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_decode_block_texel(
    format: i32,
    block: *const u8,
    index: u32,
    output: *mut f32,
) -> i32 {
    if block.is_null() || output.is_null() {
        return 0;
    }
    let Some((_, _, block_bytes)) = unbound_mobile_runtime::rpc::unity_block_geometry(format)
    else {
        return 0;
    };
    let slice = unsafe { std::slice::from_raw_parts(block, block_bytes) };
    let Some(pixel) =
        unbound_mobile_runtime::rpc::decode_block_texel(format, slice, index as usize)
    else {
        return 0;
    };
    unsafe { std::slice::from_raw_parts_mut(output, 4) }.copy_from_slice(&pixel);
    1
}

/// Encodes Unity bottom-up RGBA8 or RGBA32F pixels (`0` PNG, `1` JPG, `2` TGA) for `NativeApi.ImageEncode`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_image_encode(
    encoding: i32,
    quality: i32,
    pixels: *const u8,
    width: i32,
    height: i32,
    float: i32,
    out_buf: *mut NativeBuffer,
) -> i32 {
    if out_buf.is_null() {
        return 0;
    }
    unsafe { *out_buf = NativeBuffer::empty() };
    if pixels.is_null() || width <= 0 || height <= 0 {
        return 0;
    }
    let bpp = if float != 0 { 16usize } else { 4usize };
    let Some(byte_len) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(bpp))
    else {
        return 0;
    };
    let slice = unsafe { std::slice::from_raw_parts(pixels, byte_len) };
    let Some(encoded) = unbound_mobile_runtime::rpc::image_encode(
        encoding,
        quality,
        slice,
        width as u32,
        height as u32,
        float != 0,
    ) else {
        return 0;
    };
    unsafe { *out_buf = NativeBuffer::from_vec(encoded) };
    1
}

/// Loads a Unity YAML or host-baked `.udoc` binary document (`.unity`, `.prefab`, `.mat`, `.asset`,
/// `.udoc`, `.umesh`) from APK assets and returns its `UYB2` binary node encoding.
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
    let req_raw = String::from_utf8_lossy(slice);
    let req = req_raw.strip_prefix("offmain:").unwrap_or(&req_raw);
    if let Some((file_id, target)) = unbound_scene::parse_subdoc_key(req) {
        match load_android_subdoc_standalone(file_id, target) {
            Ok(encoded) => {
                unsafe { *out_buf = NativeBuffer::from_vec(encoded) };
                return 0;
            }
            Err(e) => {
                let err = format!("failed loading subdoc {req}: {e:#}");
                unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                return 1;
            }
        }
    }
    if let Some(bundle_key) = req.strip_prefix("bundle:") {
        match crate::bundles::documents(bundle_key) {
            Ok(encoded) => {
                unsafe { *out_buf = NativeBuffer::from_vec(encoded) };
                return 0;
            }
            Err(e) => {
                let err = format!("failed loading bundle documents {req}: {e:#}");
                unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                return 1;
            }
        }
    }
    if let Some(meta_key) = req.strip_prefix("meta:") {
        let meta_guid = meta_key.trim().to_ascii_lowercase();
        let meta_bytes: Option<Vec<u8>> = if meta_guid.is_empty() {
            None
        } else {
            let candidate_paths: Vec<(String, PathBuf)> = extracted_assets()
                .lock()
                .ok()
                .map(|t| {
                    let mut paths = Vec::with_capacity(2);
                    if let Some(a) = t.by_guid.get(&meta_guid) {
                        paths.push((
                            format!("{}.meta", a.pack_path),
                            PathBuf::from(format!("{}.meta", a.local_file.display())),
                        ));
                    }
                    paths.push((
                        format!("meta/{meta_guid}.meta"),
                        t.data_dir.join("meta").join(format!("{meta_guid}.meta")),
                    ));
                    paths
                })
                .unwrap_or_default();
            candidate_paths
                .into_iter()
                .find_map(|(pack_path, local_file)| read_asset_bytes(&pack_path, &local_file))
        };
        if let Some(bytes) = meta_bytes
            && let Ok(text) = std::str::from_utf8(&bytes)
            && let Ok(meta) = unbound_yaml::parse_meta_value(text)
            && let Some((type_name, body)) = meta.as_map().and_then(|m| {
                m.iter()
                    .find(|(k, _)| k.ends_with("Importer"))
                    .map(|(k, v)| (k.to_string(), v.clone()))
            })
        {
            let doc = unbound_yaml::Document {
                class_id: 0,
                file_id: 0,
                stripped: false,
                type_name,
                body,
            };
            let encoded = unbound_scene::encode_documents(&[doc]);
            unsafe { *out_buf = NativeBuffer::from_vec(encoded) };
            return 0;
        }
        unsafe { *out_buf = NativeBuffer::from_vec(unbound_scene::empty_uyb2()) };
        return 0;
    }
    // Fast path: if the resolved asset is a host-baked `.udoc` (`UYB2`/`UYB3` binary) or `.umesh`,
    // read its bytes directly from the prefetch cache, APK, or disk without extracting to `/data`
    // or parsing YAML!
    if let Some((pack_path, local_file)) = resolve_document_candidate(req) {
        if local_file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("udoc"))
        {
            if let Some(prefetched) = take_prefetched_android_doc(&pack_path) {
                unsafe { *out_buf = NativeBuffer::from_vec(prefetched) };
                return 0;
            }
            match read_udoc_raw_bytes(&pack_path, &local_file) {
                Some(Ok(decoded)) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(decoded) };
                    return 0;
                }
                Some(Err(e)) => {
                    let err = format!("invalid .udoc in {}: {e:#}", local_file.display());
                    unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                    return 1;
                }
                None => {
                    let err = format!("failed reading .udoc {}", local_file.display());
                    unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                    return 1;
                }
            }
        }
        if local_file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
        {
            if let Some(prefetched) = take_prefetched_android_doc(&pack_path) {
                unsafe { *out_buf = NativeBuffer::from_vec(prefetched) };
                return 0;
            }
            match read_umesh_docs_fast(&pack_path, &local_file) {
                Ok(decoded) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(decoded) };
                    return 0;
                }
                Err(e) => {
                    let err = format!("failed loading .umesh {}: {e:#}", local_file.display());
                    unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                    return 1;
                }
            }
        }
    }
    let Some(local) = resolve_local_document_path(req) else {
        let err = format!("Android asset not found: {req}");
        unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
        return 1;
    };
    if local
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("udoc"))
    {
        match std::fs::read(&local) {
            Ok(bytes) => match unbound_bundle::udoc::decode_owned(bytes) {
                Ok(decoded) => {
                    unsafe { *out_buf = NativeBuffer::from_vec(decoded) };
                    return 0;
                }
                Err(e) => {
                    let err = format!("invalid .udoc in {}: {e:#}", local.display());
                    unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                    return 1;
                }
            },
            Err(e) => {
                let err = format!("failed reading .udoc {}: {e:#}", local.display());
                unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                return 1;
            }
        }
    }
    if local
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
    {
        match unbound_bundle::umesh::read_docs_blob_from_file(&local) {
            Ok(encoded) => {
                unsafe { *out_buf = NativeBuffer::from_vec(encoded) };
                return 0;
            }
            Err(e) => {
                let err = format!("failed loading .umesh {}: {e:#}", local.display());
                unsafe { *out_buf = NativeBuffer::from_vec(err.into_bytes()) };
                return 1;
            }
        }
    }
    let is_raw = req.starts_with("raw:");
    let docs = if is_raw {
        unbound_scene::read_documents(&local)
    } else {
        document_loader().load(&local)
    };
    let docs = match docs {
        Ok(d) => d,
        Err(e) => {
            let err = format!("failed loading YAML {}: {e:#}", local.display());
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
    #[cfg(target_os = "android")]
    unbound_world::draw_table::set_direct_stream_sink(Some(
        crate::unified_render::submit_direct_world_stream,
    ));
    std::ptr::from_ref(unbound_world::ffi::api()).cast()
}

/// One serialized input axis from `ProjectSettings/InputManager.asset`, matching
/// `Unbound.Host` (`inputAxes`) and `Unbound.AndroidHost.AndroidInputAxisEntry`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BootInputAxisJson {
    pub(crate) name: String,
    pub(crate) negative: String,
    pub(crate) positive: String,
    pub(crate) alt_negative: String,
    pub(crate) alt_positive: String,
    pub(crate) gravity: f32,
    pub(crate) dead: f32,
    pub(crate) sensitivity: f32,
    pub(crate) snap: bool,
    pub(crate) invert: bool,
    #[serde(rename = "type")]
    pub(crate) kind: i32,
    pub(crate) axis: i32,
    pub(crate) joy_num: i32,
}

fn parse_input_axes_yaml(text: &str) -> Vec<BootInputAxisJson> {
    let Ok(docs) = unbound_yaml::parse_documents(text) else {
        return Vec::new();
    };
    let Some(body) = docs.first().map(|d| &d.body) else {
        return Vec::new();
    };
    let mut axes = Vec::new();
    for axis in body
        .get("m_Axes")
        .and_then(unbound_yaml::Value::as_seq)
        .unwrap_or_default()
    {
        let s = |k: &str| {
            axis.get(k)
                .and_then(unbound_yaml::Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let f = |k: &str| {
            axis.get(k)
                .and_then(unbound_yaml::Value::as_f64)
                .unwrap_or(0.0) as f32
        };
        let i = |k: &str| {
            axis.get(k)
                .and_then(unbound_yaml::Value::as_i64)
                .unwrap_or(0) as i32
        };
        let name = s("m_Name");
        if name.is_empty() {
            continue;
        }
        axes.push(BootInputAxisJson {
            name,
            negative: s("negativeButton"),
            positive: s("positiveButton"),
            alt_negative: s("altNegativeButton"),
            alt_positive: s("altPositiveButton"),
            gravity: f("gravity"),
            dead: f("dead"),
            sensitivity: f("sensitivity"),
            snap: i("snap") != 0,
            invert: i("invert") != 0,
            kind: i("type"),
            axis: i("axis"),
            joy_num: i("joyNum"),
        });
    }
    axes
}

/// Loads input axes from `<data_dir>/ProjectSettings/InputManager.asset` (falling back to the
/// release compatibility profile's default `InputManager.asset` when absent or unreadable),
/// matching desktop `unbound-runtime::config::input_axes`.
pub(crate) fn load_input_axes(
    data_dir: &std::path::Path,
    unity_version: &str,
) -> Vec<BootInputAxisJson> {
    let settings_path = data_dir.join("ProjectSettings/InputManager.asset");
    if let Ok(text) = std::fs::read_to_string(&settings_path) {
        let axes = parse_input_axes_yaml(&text);
        if !axes.is_empty() {
            return axes;
        }
    }
    if let Some(profile) = compat_profile_for_version(unity_version) {
        let axes = parse_input_axes_yaml(profile.default_input_manager());
        if !axes.is_empty() {
            return axes;
        }
    }
    Vec::new()
}

/// Ensures `opt` is present in a comma-separated `MONO_DEBUG` option string without duplicating it.
pub(crate) fn merge_mono_debug_option(existing: Option<&str>, opt: &str) -> String {
    let mut parts: Vec<&str> = existing
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if !parts.iter().any(|p| *p == opt) {
        parts.push(opt);
    }
    parts.join(",")
}

/// CoreCLR relies on its POSIX hardware-exception signal handlers (`SIGSEGV`, `SIGBUS`, `SIGFPE`,
/// `SIGILL`) running first to translate faults inside JIT/R2R managed frames into managed
/// exceptions (for example, `NullReferenceException`). Third-party Android native crash SDKs
/// loaded after `coreclr_initialize` (such as Firebase Crashlytics or AppMetrica) call
/// `sigaction(SIGSEGV, ...)` and preempt CoreCLR, turning even caught managed
/// `NullReferenceException`s into fatal native aborts. This guard snapshots CoreCLR's installed
/// `sigaction` dispositions immediately after `coreclr_initialize` and restores them whenever a
/// native SDK overwrites them.
#[cfg(unix)]
#[derive(Clone, Copy)]
struct SavedSignalHandler {
    sig: libc::c_int,
    name: &'static str,
    action: libc::sigaction,
    active: bool,
    last_preemptor: Option<usize>,
}

#[cfg(unix)]
pub(crate) struct CoreClrSignalGuard<const N: usize> {
    entries: [SavedSignalHandler; N],
}

#[cfg(unix)]
const CORECLR_MANAGED_SIGNALS: [(libc::c_int, &'static str); 4] = [
    (libc::SIGSEGV, "SIGSEGV"),
    (libc::SIGBUS, "SIGBUS"),
    (libc::SIGFPE, "SIGFPE"),
    (libc::SIGILL, "SIGILL"),
];

#[cfg(unix)]
impl CoreClrSignalGuard<4> {
    pub(crate) fn capture_default() -> Self {
        Self::capture_for(CORECLR_MANAGED_SIGNALS)
    }
}

#[cfg(unix)]
impl<const N: usize> CoreClrSignalGuard<N> {
    pub(crate) fn capture_for(signals: [(libc::c_int, &'static str); N]) -> Self {
        let mut entries = [SavedSignalHandler {
            sig: 0,
            name: "",
            // SAFETY: `libc::sigaction` is a plain C struct initialized via `libc::sigaction`.
            action: unsafe { std::mem::zeroed() },
            active: false,
            last_preemptor: None,
        }; N];
        for (slot, (sig, name)) in entries.iter_mut().zip(signals) {
            let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
            let ok = unsafe { libc::sigaction(sig, std::ptr::null(), &mut action) == 0 };
            let active =
                ok && action.sa_sigaction != libc::SIG_DFL && action.sa_sigaction != libc::SIG_IGN;
            *slot = SavedSignalHandler {
                sig,
                name,
                action,
                active,
                last_preemptor: None,
            };
        }
        Self { entries }
    }

    pub(crate) fn active_count(&self) -> usize {
        self.entries.iter().filter(|e| e.active).count()
    }

    pub(crate) fn handler_addr(&self, sig: libc::c_int) -> Option<usize> {
        self.entries
            .iter()
            .find(|e| e.active && e.sig == sig)
            .map(|e| e.action.sa_sigaction)
    }

    /// Checks each captured signal disposition and restores CoreCLR's handler if another native
    /// library overwrote it. Invokes `on_restore(sig_name, preemptor_addr, restored_addr)` once
    /// per distinct preemptor address so steady-state frames perform zero allocations and avoid
    /// log spam.
    pub(crate) fn restore_if_preempted(
        &mut self,
        mut on_restore: impl FnMut(&'static str, usize, usize),
    ) -> usize {
        let mut restored = 0usize;
        for entry in &mut self.entries {
            if !entry.active {
                continue;
            }
            let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigaction(entry.sig, std::ptr::null(), &mut current) } != 0 {
                continue;
            }
            if current.sa_sigaction != entry.action.sa_sigaction {
                if unsafe { libc::sigaction(entry.sig, &entry.action, std::ptr::null_mut()) } == 0 {
                    restored += 1;
                    if entry.last_preemptor != Some(current.sa_sigaction) {
                        entry.last_preemptor = Some(current.sa_sigaction);
                        on_restore(entry.name, current.sa_sigaction, entry.action.sa_sigaction);
                    }
                }
            }
        }
        restored
    }
}

#[cfg(target_os = "android")]
static CORECLR_SIGNAL_GUARD: OnceLock<Mutex<CoreClrSignalGuard<4>>> = OnceLock::new();

#[cfg(target_os = "android")]
fn describe_symbol_module(addr: usize) -> String {
    if addr == 0 {
        return "SIG_DFL".to_string();
    }
    unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(addr as *const c_void, &mut info) != 0 && !info.dli_fname.is_null() {
            let full = std::ffi::CStr::from_ptr(info.dli_fname).to_string_lossy();
            let file = full.rsplit('/').next().unwrap_or(&full);
            return file.to_string();
        }
    }
    "unknown".to_string()
}

#[cfg(target_os = "android")]
pub(crate) fn restore_coreclr_signals_if_preempted() {
    let Some(cell) = CORECLR_SIGNAL_GUARD.get() else {
        return;
    };
    if let Ok(mut guard) = cell.lock() {
        guard.restore_if_preempted(|sig_name, preemptor, restored| {
            let preemptor_mod = describe_symbol_module(preemptor);
            let restored_mod = describe_symbol_module(restored);
            crate::android_log_info(&format!(
                "Unbound: restored CoreCLR {sig_name} handler (0x{restored:x} {restored_mod}) preempted by 0x{preemptor:x} ({preemptor_mod})"
            ));
        });
    }
}

// -----------------------------------------------------------------------------
// Android CoreCLR (libcoreclr.so) host implementation
// -----------------------------------------------------------------------------

// -----------------------------------------------------------------------------
// Compact binary wire format for Android boot configs (`UBC1` / `UBS1`)
// -----------------------------------------------------------------------------

pub(crate) const BOOT_CONFIG_MAGIC: &[u8; 4] = b"UBC1";
pub(crate) const BOOT_CONFIG_VERSION: u32 = 9;
pub(crate) const START_PLAYER_MAGIC: &[u8; 4] = b"UBS1";
pub(crate) const START_PLAYER_VERSION: u32 = 1;

/// Core .NET 10 BCL + Unbound host assemblies extracted upfront before `coreclr_initialize`.
/// All other BCL DLLs (~132 assemblies, ~44 MB raw) stay inside the APK on cold boot and are
/// extracted on demand via `unbound_android_ensure_managed_dll` the first time CoreCLR resolves
/// them through `AssemblyLoadContext.Default.Resolving`.
pub(crate) fn is_upfront_managed_dll(pack_path: &str) -> bool {
    let fname = std::path::Path::new(pack_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(pack_path);
    matches!(
        fname,
        "System.Private.CoreLib.dll"
            | "Unbound.AndroidHost.dll"
            | "Unbound.StandaloneHost.dll"
            | "UnityEngine.CoreModule.dll"
            | "mscorlib.dll"
            | "netstandard.dll"
            | "System.Runtime.dll"
            | "System.Runtime.InteropServices.dll"
            | "System.Runtime.Loader.dll"
            | "System.Runtime.Extensions.dll"
            | "System.Runtime.Numerics.dll"
            | "System.Runtime.CompilerServices.Unsafe.dll"
            | "System.Collections.dll"
            | "System.Collections.Concurrent.dll"
            | "System.Collections.NonGeneric.dll"
            | "System.Collections.Specialized.dll"
            | "System.Linq.dll"
            | "System.Memory.dll"
            | "System.Buffers.dll"
            | "System.ObjectModel.dll"
            | "System.Private.Uri.dll"
            | "System.Threading.dll"
            | "System.Threading.Thread.dll"
            | "System.Threading.ThreadPool.dll"
            | "System.Threading.Tasks.dll"
            | "System.IO.dll"
            | "System.IO.FileSystem.dll"
            | "System.IO.FileSystem.Primitives.dll"
            | "System.Text.Encoding.dll"
            | "System.Text.Encoding.Extensions.dll"
            | "System.Text.RegularExpressions.dll"
            | "System.Diagnostics.Debug.dll"
            | "System.Diagnostics.Process.dll"
            | "System.Diagnostics.StackTrace.dll"
            | "System.Diagnostics.Tracing.dll"
            | "System.Console.dll"
            | "System.Numerics.Vectors.dll"
            | "System.ComponentModel.Primitives.dll"
            | "System.Reflection.dll"
            | "System.Reflection.Primitives.dll"
            | "System.Reflection.Extensions.dll"
            | "System.Globalization.dll"
            | "System.Resources.ResourceManager.dll"
    )
}

#[derive(Default)]
struct LazyDllRegistry {
    data_dir: PathBuf,
    managed_by_lower: HashMap<String, String>,
    facades_by_lower: HashMap<String, String>,
}

static LAZY_DLLS: OnceLock<Mutex<LazyDllRegistry>> = OnceLock::new();

fn lazy_dlls() -> &'static Mutex<LazyDllRegistry> {
    LAZY_DLLS.get_or_init(|| Mutex::new(LazyDllRegistry::default()))
}

pub(crate) fn register_lazy_dll_tables(data_dir: PathBuf, manifest: &AndroidPackManifest) {
    let mut reg = lazy_dlls().lock().unwrap_or_else(|e| e.into_inner());
    reg.data_dir = data_dir;
    reg.managed_by_lower.clear();
    reg.facades_by_lower.clear();
    for rel in &manifest.managed_assemblies {
        if let Some(stem) = std::path::Path::new(rel)
            .file_stem()
            .and_then(|s| s.to_str())
        {
            reg.managed_by_lower
                .insert(stem.to_ascii_lowercase(), rel.clone());
        }
    }
    for rel in &manifest.managed_facades {
        if let Some(stem) = std::path::Path::new(rel)
            .file_stem()
            .and_then(|s| s.to_str())
        {
            reg.facades_by_lower
                .insert(stem.to_ascii_lowercase(), rel.clone());
        }
    }
}

/// Ensures a lazily-deferred managed BCL assembly (`<name>.dll`) is extracted onto disk under
/// `<data_dir>/managed/` and returns its full UTF-8 path in `out_buf`. Returns `1` on success,
/// `0` if the assembly is not part of the packed BCL payload.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_ensure_managed_dll(
    name: *const u8,
    name_len: i32,
    out_buf: *mut NativeBuffer,
) -> i32 {
    if out_buf.is_null() {
        return 0;
    }
    unsafe {
        *out_buf = NativeBuffer::empty();
    }
    if name.is_null() || name_len <= 0 {
        return 0;
    }
    let key_lower =
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(name, name_len as usize) })
            .to_ascii_lowercase();
    let key = key_lower.trim_end_matches(".dll");
    let (data_dir, rel) = {
        let reg = lazy_dlls().lock().unwrap_or_else(|e| e.into_inner());
        let Some(rel) = reg.managed_by_lower.get(key).cloned() else {
            return 0;
        };
        (reg.data_dir.clone(), rel)
    };
    let dst = data_dir.join(&rel);
    if !dst.is_file() {
        #[cfg(target_os = "android")]
        {
            let Some(app) = ANDROID_APP_HANDLE.get() else {
                return 0;
            };
            let asset_key = format!("unbound/{rel}");
            match crate::asset_pack::extract_android_asset_to_file(app, &asset_key, &dst) {
                Ok(true) => {}
                Ok(false) => return 0,
                Err(err) => {
                    crate::android_log_warn(&format!(
                        "Unbound: lazy BCL extract failed for {asset_key}: {err:#}"
                    ));
                    return 0;
                }
            }
        }
        #[cfg(not(target_os = "android"))]
        return 0;
    }
    let path_str = dst.to_string_lossy().into_owned();
    unsafe {
        *out_buf = NativeBuffer::from_vec(path_str.into_bytes());
    }
    1
}

/// Reads a Unity module facade DLL (`facades/<name>.dll`) directly from the APK into memory
/// without writing it to `/data`. Returns `1` on success, `0` if not found.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_read_facade_dll(
    name: *const u8,
    name_len: i32,
    out_buf: *mut NativeBuffer,
) -> i32 {
    if out_buf.is_null() {
        return 0;
    }
    unsafe {
        *out_buf = NativeBuffer::empty();
    }
    if name.is_null() || name_len <= 0 {
        return 0;
    }
    let key_lower =
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(name, name_len as usize) })
            .to_ascii_lowercase();
    let key = key_lower.trim_end_matches(".dll");
    let (data_dir, rel) = {
        let reg = lazy_dlls().lock().unwrap_or_else(|e| e.into_inner());
        let Some(rel) = reg.facades_by_lower.get(key).cloned() else {
            return 0;
        };
        (reg.data_dir.clone(), rel)
    };
    let local = data_dir.join(&rel);
    let Some(bytes) = read_asset_bytes(&rel, &local) else {
        return 0;
    };
    unsafe {
        *out_buf = NativeBuffer::from_vec(bytes);
    }
    1
}

struct BootBinWriter {
    buf: Vec<u8>,
}

impl BootBinWriter {
    fn with_capacity(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn write_bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    fn write_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_len(&mut self, len: usize) {
        self.write_u32(u32::try_from(len).expect("boot config sequence exceeds u32::MAX"));
    }

    fn write_str(&mut self, s: &str) {
        self.write_len(s.len());
        self.buf.extend_from_slice(s.as_bytes());
    }

    fn write_opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(v) => {
                self.write_bool(true);
                self.write_str(v);
            }
            None => self.write_bool(false),
        }
    }
}

/// Parses `MemTotal:` from `/proc/meminfo` text and returns total physical RAM in MiB
/// (`floor(MemTotal_kB / 1024)`), matching Unity's `SystemInfo.systemMemorySize`.
pub(crate) fn parse_proc_meminfo_total_mb(content: &str) -> Option<i32> {
    for line in content.lines() {
        let Some(rest) = line.strip_prefix("MemTotal:") else {
            continue;
        };
        let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
        let mb = kb / 1024;
        if mb > 0 {
            return i32::try_from(mb).ok();
        }
        return None;
    }
    None
}

/// Queries total physical RAM in MiB (`floor(bytes / (1024 * 1024))`) once at startup.
/// Prefers `/proc/meminfo` (`MemTotal`) and falls back to `sysconf(_SC_PHYS_PAGES) *
/// sysconf(_SC_PAGE_SIZE)` so restricted SELinux environments still report real device memory.
/// Returns `0` only if neither OS query succeeds.
pub(crate) fn query_system_memory_mb() -> i32 {
    if let Ok(text) = std::fs::read_to_string("/proc/meminfo")
        && let Some(mb) = parse_proc_meminfo_total_mb(&text)
    {
        return mb;
    }
    #[cfg(unix)]
    {
        // SAFETY: POSIX/Bionic `sysconf` queries read-only kernel page count and page size.
        let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGE_SIZE) };
        if pages > 0 && page_size > 0 {
            let bytes = (pages as u128).saturating_mul(page_size as u128);
            let mb = bytes / (1024 * 1024);
            if mb > 0
                && let Ok(v) = i32::try_from(mb)
            {
                return v;
            }
        }
    }
    0
}

/// Resolves the best Android system locale tag from JNI (`java.util.Locale.getDefault()`)
/// with fallback to Android system properties (`persist.sys.locale`, `ro.product.locale`,
/// `persist.sys.language`/`country`, `ro.product.locale.language`/`region`).
pub(crate) fn resolve_android_locale_tag(
    jni_locale: &str,
    persist_sys_locale: &str,
    ro_product_locale: &str,
    persist_sys_language: &str,
    persist_sys_country: &str,
    ro_locale_language: &str,
    ro_locale_region: &str,
) -> String {
    crate::jni_bridge::normalize_android_locale_tag(jni_locale)
        .or_else(|| crate::jni_bridge::normalize_android_locale_tag(persist_sys_locale))
        .or_else(|| crate::jni_bridge::normalize_android_locale_tag(ro_product_locale))
        .or_else(|| {
            crate::jni_bridge::format_locale_parts(persist_sys_language, "", persist_sys_country)
        })
        .or_else(|| {
            crate::jni_bridge::format_locale_parts(ro_locale_language, "", ro_locale_region)
        })
        .unwrap_or_default()
}

/// Parses a Linux/Android cpufreq sysfs kHz value (e.g. `cpuinfo_max_freq` `"2419200\n"`)
/// into whole MHz for `SystemInfo.processorFrequency`, returning `None` for invalid or `< 1 MHz` values.
pub(crate) fn parse_cpufreq_khz_to_mhz(raw: &str) -> Option<i32> {
    let khz = raw.trim().parse::<u64>().ok()?;
    let mhz = khz / 1000;
    if mhz == 0 {
        return None;
    }
    Some(mhz.min(i32::MAX as u64) as i32)
}

/// Parses `/proc/cpuinfo` text and returns the highest positive `cpu MHz` (integer MHz),
/// falling back to `BogoMIPS` when `cpu MHz` is absent (e.g. ARM64 emulators without cpufreq).
pub(crate) fn parse_proc_cpuinfo_freq_mhz(cpuinfo: &str) -> i32 {
    let mut max_cpu_mhz: i32 = 0;
    let mut max_bogomips: i32 = 0;
    for line in cpuinfo.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let is_cpu_mhz = key.eq_ignore_ascii_case("cpu mhz");
        let is_bogomips = !is_cpu_mhz && key.eq_ignore_ascii_case("bogomips");
        if !is_cpu_mhz && !is_bogomips {
            continue;
        }
        let Ok(parsed) = value.trim().parse::<f64>() else {
            continue;
        };
        if !parsed.is_finite() || parsed < 1.0 {
            continue;
        }
        let mhz = parsed.min(i32::MAX as f64) as i32;
        if is_cpu_mhz {
            max_cpu_mhz = max_cpu_mhz.max(mhz);
        } else {
            max_bogomips = max_bogomips.max(mhz);
        }
    }
    if max_cpu_mhz > 0 {
        max_cpu_mhz
    } else {
        max_bogomips
    }
}

fn is_indexed_sysfs_dir(name: &str, prefix: &str) -> bool {
    let Some(suffix) = name.strip_prefix(prefix) else {
        return false;
    };
    !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
}

fn read_cpufreq_dir_mhz(cpufreq_dir: &std::path::Path) -> Option<i32> {
    for file in ["cpuinfo_max_freq", "scaling_max_freq"] {
        if let Ok(text) = std::fs::read_to_string(cpufreq_dir.join(file))
            && let Some(mhz) = parse_cpufreq_khz_to_mhz(&text)
        {
            return Some(mhz);
        }
    }
    None
}

/// Reads the maximum CPU frequency in MHz across all big.LITTLE clusters from `sys_cpu_dir`
/// (`cpu<N>/cpufreq/{cpuinfo_max_freq,scaling_max_freq}` and `cpufreq/policy<N>/...`),
/// falling back to `proc_cpuinfo_path` (`cpu MHz`, then `BogoMIPS`) when sysfs cpufreq is absent.
pub(crate) fn read_cpu_max_frequency_mhz_from_paths(
    sys_cpu_dir: &std::path::Path,
    proc_cpuinfo_path: &std::path::Path,
) -> i32 {
    let mut max_mhz: i32 = 0;
    if let Ok(entries) = std::fs::read_dir(sys_cpu_dir) {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if !is_indexed_sysfs_dir(name, "cpu") {
                continue;
            }
            if let Some(mhz) = read_cpufreq_dir_mhz(&entry.path().join("cpufreq")) {
                max_mhz = max_mhz.max(mhz);
            }
        }
    }
    if let Ok(policies) = std::fs::read_dir(sys_cpu_dir.join("cpufreq")) {
        for entry in policies.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if !is_indexed_sysfs_dir(name, "policy") {
                continue;
            }
            if let Some(mhz) = read_cpufreq_dir_mhz(&entry.path()) {
                max_mhz = max_mhz.max(mhz);
            }
        }
    }
    if max_mhz > 0 {
        return max_mhz;
    }
    if let Ok(cpuinfo) = std::fs::read_to_string(proc_cpuinfo_path) {
        return parse_proc_cpuinfo_freq_mhz(&cpuinfo);
    }
    0
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn read_android_processor_frequency_mhz() -> i32 {
    read_cpu_max_frequency_mhz_from_paths(
        std::path::Path::new("/sys/devices/system/cpu"),
        std::path::Path::new("/proc/cpuinfo"),
    )
}

/// Resolves `Application.persistentDataPath` on Android to match Unity's contract:
/// prefers the app-specific external files directory (`Context.getExternalFilesDir(null)`,
/// e.g. `/storage/emulated/0/Android/data/<pkg>/files`), falls back to the app-specific
/// internal files directory (`Context.getFilesDir()`, e.g. `/data/user/0/<pkg>/files`),
/// and finally `<data_dir>/persistent` if neither Android path is available.
pub(crate) fn resolve_android_persistent_data_dir(
    external_data_path: Option<PathBuf>,
    internal_data_path: Option<PathBuf>,
    data_dir: &std::path::Path,
) -> PathBuf {
    external_data_path
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| internal_data_path.filter(|p| !p.as_os_str().is_empty()))
        .unwrap_or_else(|| data_dir.join("persistent"))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_boot_config_binary(
    data_dir: &std::path::Path,
    persistent_data_dir: &std::path::Path,
    managed_dir: &std::path::Path,
    facade_dir: &std::path::Path,
    manifest: &AndroidPackManifest,
    operating_system: &str,
    device_model: &str,
    system_memory_mb: i32,
    system_locale: &str,
    processor_frequency_mhz: i32,
    builtins: &serde_json::Value,
    features: &[&str],
    input_axes: &[BootInputAxisJson],
) -> Vec<u8> {
    let mut w = BootBinWriter::with_capacity(256 * 1024);
    w.buf.extend_from_slice(BOOT_CONFIG_MAGIC);
    w.write_u32(BOOT_CONFIG_VERSION);

    w.write_str(&data_dir.to_string_lossy());
    w.write_str(&managed_dir.to_string_lossy());
    w.write_str(&facade_dir.to_string_lossy());
    w.write_str(&manifest.product_name);
    w.write_str(&manifest.company_name);
    w.write_str(&manifest.package_name);
    w.write_str(&manifest.version_name);
    w.write_str(&manifest.unity_version);
    w.write_str(operating_system);
    w.write_str(device_model);
    let first_scene = manifest
        .scenes
        .first()
        .map(|s| s.unity_path.as_str())
        .unwrap_or("");
    w.write_str(first_scene);

    w.write_f32(manifest.fixed_delta_time);
    w.write_f32(manifest.maximum_delta_time);
    w.write_f32(manifest.time_scale);
    w.write_i32(manifest.color_space);
    w.write_i32(manifest.transparency_sort_mode);
    for c in manifest.transparency_sort_axis {
        w.write_f32(c);
    }
    for h in manifest.tier_use_hdr {
        w.write_bool(h);
    }

    w.write_len(manifest.tags.len());
    for t in &manifest.tags {
        w.write_str(t);
    }
    w.write_len(manifest.layers.len());
    for l in &manifest.layers {
        w.write_str(l);
    }
    w.write_len(manifest.sorting_layers.len());
    for sl in &manifest.sorting_layers {
        w.write_str(&sl.name);
        w.write_i32(sl.id);
        w.write_bool(sl.locked);
    }
    w.write_len(manifest.scenes.len());
    for s in &manifest.scenes {
        w.write_str(&s.unity_path);
        w.write_str(&s.pack_path);
    }

    w.write_len(manifest.game_assemblies.len());
    for a in &manifest.game_assemblies {
        w.write_str(&a.name);
        w.write_str(&data_dir.join(&a.pack_path).to_string_lossy());
        w.write_opt_str(a.plugin_guid.as_deref());
        let has_id = a.identity_name.is_some();
        w.write_bool(has_id);
        w.write_str(a.identity_name.as_deref().unwrap_or(""));
        w.write_str(a.identity_version.as_deref().unwrap_or(""));
        w.write_bool(a.is_reference_assembly);
        w.write_len(a.scripts.len());
        for sc in &a.scripts {
            w.write_str(&sc.file_name);
            w.write_opt_str(sc.class_name.as_deref());
            w.write_str(&sc.guid);
            w.write_opt_str(sc.namespace.as_deref());
            w.write_i32(sc.execution_order);
        }
        w.write_bool(a.has_prebaked_plugin_scripts);
        w.write_len(a.plugin_scripts.len());
        for ps in &a.plugin_scripts {
            w.write_i64(ps.file_id);
            w.write_str(&ps.type_full_name);
            let flags = u8::from(ps.is_script_class)
                | (u8::from(ps.is_plugin_asset) << 1)
                | (u8::from(ps.is_nested) << 2);
            w.write_u8(flags);
        }
    }

    w.write_len(manifest.preloaded_assets.len());
    for p in &manifest.preloaded_assets {
        w.write_str(&p.guid);
        w.write_i64(p.file_id);
    }

    // Built-in resource tables (`extra` and `default`).
    if let Some(root_map) = builtins.as_object() {
        let mut tables: Vec<(&str, Vec<(i64, i32, &str, &str)>)> = Vec::new();
        for (kind, val) in root_map {
            let Some(entries_map) = val.as_object() else {
                continue;
            };
            let mut rows = Vec::with_capacity(entries_map.len());
            for (id_str, item) in entries_map {
                let Ok(file_id) = id_str.parse::<i64>() else {
                    continue;
                };
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let class_id = obj.get("class").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let path = obj.get("path").and_then(|v| v.as_str()).unwrap_or("");
                rows.push((file_id, class_id, name, path));
            }
            tables.push((kind.as_str(), rows));
        }
        w.write_len(tables.len());
        for (kind, rows) in tables {
            w.write_str(kind);
            w.write_len(rows.len());
            for (file_id, class_id, name, path) in rows {
                w.write_i64(file_id);
                w.write_i32(class_id);
                w.write_str(name);
                w.write_str(path);
            }
        }
    } else {
        w.write_len(0);
    }

    w.write_bool(true); // has_features
    w.write_len(features.len());
    for f in features {
        w.write_str(f);
    }

    w.write_len(input_axes.len());
    for ax in input_axes {
        w.write_str(&ax.name);
        w.write_str(&ax.negative);
        w.write_str(&ax.positive);
        w.write_str(&ax.alt_negative);
        w.write_str(&ax.alt_positive);
        w.write_f32(ax.gravity);
        w.write_f32(ax.dead);
        w.write_f32(ax.sensitivity);
        w.write_bool(ax.snap);
        w.write_bool(ax.invert);
        w.write_i32(ax.kind);
        w.write_i32(ax.axis);
        w.write_i32(ax.joy_num);
    }

    let shader_guids: Vec<(String, &str)> = manifest
        .asset_index
        .iter()
        .filter_map(|e| {
            e.shader_name
                .as_deref()
                .map(|sn| (e.guid.to_ascii_lowercase(), sn))
        })
        .collect();
    w.write_len(shader_guids.len());
    for (guid, name) in &shader_guids {
        w.write_str(guid);
        w.write_str(name);
    }

    w.write_len(manifest.shader_headers.len());
    for (name, hdr) in &manifest.shader_headers {
        w.write_str(name);
        w.write_str(hdr);
    }

    w.write_bool(manifest.has_runtime_initializer_manifest);
    w.write_len(manifest.runtime_initializers.len());
    for init in &manifest.runtime_initializers {
        w.write_str(&init.assembly_name);
        w.write_str(&init.type_full_name);
        w.write_str(&init.method_name);
    }

    // Available Unity module facade assembly stems (loaded lazily from APK memory without disk
    // extraction on Android).
    let facade_names: Vec<&str> = manifest
        .managed_facades
        .iter()
        .filter_map(|p| std::path::Path::new(p).file_stem().and_then(|s| s.to_str()))
        .collect();
    w.write_len(facade_names.len());
    for name in facade_names {
        w.write_str(name);
    }

    w.write_len(manifest.shader_defines.len());
    for def in &manifest.shader_defines {
        w.write_str(def);
    }

    w.write_i32(manifest.active_input_handler);
    w.write_str(&manifest.cloud_project_id);
    w.write_i32(system_memory_mb);
    w.write_str(system_locale);
    w.write_i32(processor_frequency_mhz);

    // Compact packed asset index for bulk managed `AssetDatabaseRuntime` + `Resources.PackedFinder`
    // seeding during `PrepareDomain`, eliminating thousands of per-asset `asset-info` /
    // `resources-find` JSON FFI round-trips during boot and scene transitions.
    w.write_len(manifest.asset_index.len());
    for entry in &manifest.asset_index {
        w.write_str(&entry.guid.to_ascii_lowercase());
        w.write_str(&entry.unity_path);
        w.write_str(&entry.pack_path);
        w.write_str(&entry.kind);
        w.write_i64(entry.main_file_id);
        w.write_opt_str(entry.main_name.as_deref());
    }

    w.write_str(&persistent_data_dir.to_string_lossy());

    w.buf
}

pub(crate) fn encode_start_player_config_binary(
    gpu: &AndroidGpuIdentity,
    screen_width: u32,
    screen_height: u32,
) -> Vec<u8> {
    let mut w = BootBinWriter::with_capacity(256);
    w.buf.extend_from_slice(START_PLAYER_MAGIC);
    w.write_u32(START_PLAYER_VERSION);
    w.write_str(gpu.device_type);
    w.write_str(&gpu.name);
    w.write_str(&gpu.vendor);
    w.write_str(&gpu.version);
    w.write_i32(gpu.vendor_id);
    w.write_i32(gpu.device_id);
    w.write_u32(gpu.memory_mb);
    w.write_i32(screen_width.max(1) as i32);
    w.write_i32(screen_height.max(1) as i32);
    w.buf
}

/// Conservative default `System.GC.HeapHardLimitPercent` for 64-bit Android CoreCLR hosts:
/// 25% of physical RAM yields 512 MB on 2 GB emulators, 1 GB on 4 GB devices, and 2 GB on 8 GB
/// devices — ample headroom for mobile Unity managed heaps without Gen2 thrashing or OOMs, while
/// bounding managed heap growth before Android's `lmkd` terminates the process (since native, GPU,
/// texture, and shader memory share the same PSS budget).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const DEFAULT_MOBILE_GC_HEAP_HARD_LIMIT_PERCENT: u8 = 25;

/// Aggressive default `System.GC.ConserveMemory` (`0..=9`) for Android CoreCLR hosts:
/// level `9` keeps managed heap fragmentation and committed GC pages minimal on mobile so
/// Android `dumpsys meminfo` PSS drops promptly after startup and scene-load spikes.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const DEFAULT_MOBILE_GC_CONSERVE_MEMORY: u8 = 9;

/// Parses `UNBOUND_GC_CONSERVE_MEMORY` (`0..=9` decimal). Returns `(resolved_level, invalid_override)`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn resolve_gc_conserve_memory(override_val: Option<&str>) -> (u8, bool) {
    let Some(raw) = override_val else {
        return (DEFAULT_MOBILE_GC_CONSERVE_MEMORY, false);
    };
    let trimmed = raw.trim();
    match trimmed.parse::<u8>() {
        Ok(level) if level <= 9 => (level, false),
        _ => (DEFAULT_MOBILE_GC_CONSERVE_MEMORY, true),
    }
}

/// Parses `UNBOUND_GC_HEAP_HARD_LIMIT_PERCENT` (`1..=99` decimal; `"0"`/`"off"`/`"none"`/`"false"`
/// disables the property). Returns `(resolved_percent, invalid_override)`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn resolve_gc_heap_hard_limit_percent(override_val: Option<&str>) -> (Option<u8>, bool) {
    let Some(raw) = override_val else {
        return (Some(DEFAULT_MOBILE_GC_HEAP_HARD_LIMIT_PERCENT), false);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (Some(DEFAULT_MOBILE_GC_HEAP_HARD_LIMIT_PERCENT), true);
    }
    if trimmed == "0"
        || trimmed.eq_ignore_ascii_case("off")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("false")
    {
        return (None, false);
    }
    match trimmed.parse::<u8>() {
        Ok(pct) if (1..=99).contains(&pct) => (Some(pct), false),
        _ => (Some(DEFAULT_MOBILE_GC_HEAP_HARD_LIMIT_PERCENT), true),
    }
}

/// Builds the `(key, value)` runtime host configuration properties passed to `coreclr_initialize`
/// on Android (`System.GC.HeapHardLimitPercent` and `System.GC.ConserveMemory` use decimal
/// notation per CoreCLR `configProperties` rules, while `DOTNET_GCHeapHardLimitPercent` and
/// `DOTNET_GCConserveMemory` still take precedence natively if set).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn build_coreclr_host_properties(
    tpa_str: String,
    managed_dir_str: &str,
    native_search: String,
    heap_hard_limit_percent_override: Option<&str>,
    conserve_memory_override: Option<&str>,
) -> (Vec<(&'static str, String)>, bool, bool) {
    let (heap_limit_percent, invalid_heap_override) =
        resolve_gc_heap_hard_limit_percent(heap_hard_limit_percent_override);
    let (conserve_memory, invalid_conserve_override) =
        resolve_gc_conserve_memory(conserve_memory_override);
    let mut props = vec![
        ("TRUSTED_PLATFORM_ASSEMBLIES", tpa_str),
        ("APP_PATHS", managed_dir_str.to_string()),
        ("APP_NI_PATHS", managed_dir_str.to_string()),
        ("NATIVE_DLL_SEARCH_DIRECTORIES", native_search),
        ("System.Globalization.Invariant", "true".to_string()),
        (
            "System.Globalization.PredefinedCulturesOnly",
            "false".to_string(),
        ),
        // Tune CoreCLR GC for mobile memory budgets: Workstation GC (single heap),
        // release unused GC segments back to Android OS (`RetainVM=false`), and use
        // aggressive memory conservation (`ConserveMemory=9` by default, overridable via
        // `UNBOUND_GC_CONSERVE_MEMORY` or `DOTNET_GCConserveMemory`) to keep Peak PSS low.
        ("System.GC.Server", "false".to_string()),
        ("System.GC.RetainVM", "false".to_string()),
        ("System.GC.ConserveMemory", conserve_memory.to_string()),
        ("System.GC.HeapCount", "1".to_string()),
    ];
    if let Some(pct) = heap_limit_percent {
        props.push(("System.GC.HeapHardLimitPercent", pct.to_string()));
    }
    (props, invalid_heap_override, invalid_conserve_override)
}

/// Default `DOTNET_*` process environment variables applied on Android before CoreCLR starts.
///
/// - `DOTNET_EnableDiagnostics=0`: disables the diagnostic IPC pipe / thread on mobile.
/// - `DOTNET_TC_QuickJitForLoops=0`: compiles hot loop methods directly to Tier-1 optimized code
///   on first invocation so physics/simulation update loops do not stall in Tier-0 QuickJIT.
/// - `DOTNET_TieredPGO=0`: disables dynamic Tiered PGO instrumentation/profile tables on mobile
///   unless the user overrides `DOTNET_TieredPGO` explicitly, cutting JIT code-page & profile RAM.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const DEFAULT_ANDROID_DOTNET_ENV_VARS: &[(&std::ffi::CStr, &std::ffi::CStr)] = &[
    (c"DOTNET_EnableDiagnostics", c"0"),
    (c"DOTNET_TC_QuickJitForLoops", c"0"),
    (c"DOTNET_TieredPGO", c"0"),
];

/// Applies [`DEFAULT_ANDROID_DOTNET_ENV_VARS`] with `overwrite = false` (matching
/// `libc::setenv(key, value, 0)` no-overwrite semantics) so unset mobile keys receive their
/// defaults while any explicit user override already present in the environment is preserved.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn apply_default_android_dotnet_env<F>(mut set_env: F)
where
    F: FnMut(&std::ffi::CStr, &std::ffi::CStr, bool),
{
    for &(key, value) in DEFAULT_ANDROID_DOTNET_ENV_VARS {
        set_env(key, value, false);
    }
}

#[cfg(target_os = "android")]
mod android_coreclr {
    use super::*;
    use anyhow::{Context, Result, bail};
    use libloading::Library;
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

    type CoreClrCreateDelegateFn = unsafe extern "C" fn(
        host_handle: *mut c_void,
        domain_id: c_uint,
        entry_point_assembly_name: *const c_char,
        entry_point_type_name: *const c_char,
        entry_point_method_name: *const c_char,
        delegate: *mut *mut c_void,
    ) -> c_int;

    type ManagedRegisterCallbacksFn = unsafe extern "C" fn() -> c_int;

    type CoreClrShutdownFn =
        unsafe extern "C" fn(host_handle: *mut c_void, domain_id: c_uint) -> c_int;

    type ManagedInitFn = unsafe extern "C" fn(*const u8, i32) -> i32;
    type ManagedTickFn = unsafe extern "C" fn(f32, i32, i32) -> i32;
    type ManagedDeliverMessageFn =
        unsafe extern "C" fn(*const c_char, *const c_char, *const c_char);
    type ManagedShutdownFn = unsafe extern "C" fn();

    #[derive(Clone, Copy)]
    struct RegisteredHostCallbacks {
        prepare: ManagedInitFn,
        start: ManagedInitFn,
        tick: ManagedTickFn,
        deliver_message: ManagedDeliverMessageFn,
        shutdown: ManagedShutdownFn,
    }

    static REGISTERED_CALLBACKS: OnceLock<Mutex<Option<RegisteredHostCallbacks>>> = OnceLock::new();

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn unbound_android_register_host_callbacks(
        prepare: ManagedInitFn,
        start: ManagedInitFn,
        tick: ManagedTickFn,
        deliver_message: ManagedDeliverMessageFn,
        shutdown: ManagedShutdownFn,
    ) {
        let cell = REGISTERED_CALLBACKS.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = cell.lock() {
            *guard = Some(RegisteredHostCallbacks {
                prepare,
                start,
                tick,
                deliver_message,
                shutdown,
            });
        }
    }

    /// Reads an Android system property via Bionic's `__system_property_get`.
    fn read_android_prop(name: &std::ffi::CStr) -> String {
        unsafe extern "C" {
            fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int;
        }
        let mut buf = [0u8; 128];
        let len = unsafe { __system_property_get(name.as_ptr(), buf.as_mut_ptr().cast()) };
        if len <= 0 {
            return String::new();
        }
        let n = (len as usize).min(buf.len() - 1);
        String::from_utf8_lossy(&buf[..n]).trim().to_string()
    }

    /// Formats `SystemInfo.operatingSystem` matching Unity Android's convention:
    /// `Android OS <release> / API-<sdk> (<build_id>/<incremental>)`.
    fn android_operating_system_string() -> String {
        let release = read_android_prop(c"ro.build.version.release");
        let sdk = read_android_prop(c"ro.build.version.sdk");
        let id = read_android_prop(c"ro.build.id");
        let inc = read_android_prop(c"ro.build.version.incremental");
        let rel = if release.is_empty() { "14" } else { &release };
        let api = if sdk.is_empty() { "34" } else { &sdk };
        if !id.is_empty() && !inc.is_empty() {
            format!("Android OS {rel} / API-{api} ({id}/{inc})")
        } else {
            format!("Android OS {rel} / API-{api}")
        }
    }

    fn android_device_model_string() -> String {
        let mfg = read_android_prop(c"ro.product.manufacturer");
        let model = read_android_prop(c"ro.product.model");
        if !mfg.is_empty() && !model.is_empty() {
            format!("{mfg} {model}")
        } else if !model.is_empty() {
            model
        } else {
            "Android".to_string()
        }
    }

    fn android_system_locale_string() -> String {
        let jni_locale = crate::jni_bridge::default_locale_tag();
        let persist_locale = read_android_prop(c"persist.sys.locale");
        let product_locale = read_android_prop(c"ro.product.locale");
        let persist_lang = read_android_prop(c"persist.sys.language");
        let persist_country = read_android_prop(c"persist.sys.country");
        let product_lang = read_android_prop(c"ro.product.locale.language");
        let product_region = read_android_prop(c"ro.product.locale.region");
        super::resolve_android_locale_tag(
            &jni_locale,
            &persist_locale,
            &product_locale,
            &persist_lang,
            &persist_country,
            &product_lang,
            &product_region,
        )
    }

    /// Enables `explicit-null-checks` in `MONO_DEBUG` before initializing `.NET`'s Android MonoVM
    /// (`libcoreclr.so`) so managed null dereferences emit explicit branch checks instead of raising
    /// hardware `SIGSEGV`. Native SDK crash handlers loaded at runtime can replace or preempt the
    /// process `SIGSEGV` handler, which otherwise turns caught `NullReferenceException`s into fatal
    /// native crashes.
    fn configure_mono_explicit_null_checks() {
        let existing = std::env::var("MONO_DEBUG").ok();
        let merged = super::merge_mono_debug_option(existing.as_deref(), "explicit-null-checks");
        if let Ok(val) = CString::new(merged.as_str()) {
            unsafe {
                libc::setenv(c"MONO_DEBUG".as_ptr(), val.as_ptr(), 1);
            }
        }
        crate::android_log_info(&format!("Unbound: MONO_DEBUG={merged}"));
    }

    /// Configures OpenSSL's CA certificate directory on Android (Android 14+ moved root CAs to
    /// `/apex/com.android.conscrypt/cacerts`; older releases use `/system/etc/security/cacerts`).
    fn configure_android_tls_certs() {
        if std::env::var_os("SSL_CERT_DIR").is_some() {
            return;
        }
        let mut dirs = Vec::new();
        for p in [
            "/apex/com.android.conscrypt/cacerts",
            "/system/etc/security/cacerts",
        ] {
            if Path::new(p).is_dir() {
                dirs.push(p);
            }
        }
        if !dirs.is_empty() {
            let joined = dirs.join(":");
            if let Ok(val) = CString::new(joined.as_str()) {
                unsafe {
                    libc::setenv(c"SSL_CERT_DIR".as_ptr(), val.as_ptr(), 0);
                }
            }
            crate::android_log_info(&format!("Unbound: SSL_CERT_DIR={joined}"));
        }
    }

    /// Preloads our bundled OpenSSL 3 `libcrypto.so` / `libssl.so` from the app's native library
    /// directory with `RTLD_LOCAL` so `.NET`'s `libSystem.Security.Cryptography.Native.OpenSsl.so`
    /// resolves our OpenSSL 3 libraries rather than Android's system BoringSSL, without exporting
    /// OpenSSL entries globally to unrelated native plugins.
    fn preload_android_openssl(native_dir: &str) {
        if native_dir.is_empty() {
            return;
        }
        let dir = Path::new(native_dir);
        let crypto = dir.join("libcrypto.so");
        let ssl = dir.join("libssl.so");
        if !crypto.is_file() || !ssl.is_file() {
            return;
        }
        for path in [&crypto, &ssl] {
            if let Ok(c_path) = CString::new(path.to_string_lossy().as_bytes()) {
                unsafe {
                    let handle = libc::dlopen(c_path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                    if handle.is_null() {
                        let err = libc::dlerror();
                        let msg = if err.is_null() {
                            "unknown dlopen error".to_string()
                        } else {
                            CStr::from_ptr(err).to_string_lossy().into_owned()
                        };
                        crate::android_log_warn(&format!(
                            "Unbound: preload {} failed: {msg}",
                            path.display()
                        ));
                        return;
                    }
                    if path == &ssl {
                        let ver_sym = libc::dlsym(handle, c"OpenSSL_version_num".as_ptr());
                        if !ver_sym.is_null() {
                            let ver_fn: unsafe extern "C" fn() -> libc::c_ulong =
                                std::mem::transmute(ver_sym);
                            let ver = ver_fn();
                            crate::android_log_info(&format!(
                                "Unbound: preloaded OpenSSL from {} (version=0x{ver:08x})",
                                path.display()
                            ));
                        }
                    }
                }
            }
        }
    }

    /// Preloads `libunbound_physx.so` (PhysX 4.1 + NvCloth + Mbed TLS + libtess2) if packaged
    /// in the APK native lib directory so P/Invoke resolves it immediately and logs its API version.
    fn preload_android_physx(native_dir: &str) {
        if native_dir.is_empty() {
            return;
        }
        let physx = Path::new(native_dir).join("libunbound_physx.so");
        if !physx.is_file() {
            return;
        }
        let Ok(c_path) = CString::new(physx.to_string_lossy().as_bytes()) else {
            return;
        };
        unsafe {
            let handle = libc::dlopen(c_path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if handle.is_null() {
                let err = libc::dlerror();
                let msg = if err.is_null() {
                    "unknown dlopen error".to_string()
                } else {
                    CStr::from_ptr(err).to_string_lossy().into_owned()
                };
                crate::android_log_warn(&format!(
                    "Unbound: preload {} failed: {msg}",
                    physx.display()
                ));
                return;
            }
            let ver_sym = libc::dlsym(handle, c"ua3_version".as_ptr());
            if !ver_sym.is_null() {
                let ver_fn: unsafe extern "C" fn() -> c_int = std::mem::transmute(ver_sym);
                let ver = ver_fn();
                crate::android_log_info(&format!(
                    "Unbound: preloaded PhysX 4.1 runtime from {} (ua3_version={ver})",
                    physx.display()
                ));
            }
        }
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

    /// Pre-booted CoreCLR + `GameDomain.Load` state produced on a background thread during
    /// `android_main` so extraction, CoreCLR init, and managed assembly loading overlap with
    /// `wgpu` Vulkan/GLES3 device initialization and precompiled shader loading.
    pub struct AndroidManagedPreboot {
        lib: Library,
        host_handle: *mut c_void,
        domain_id: c_uint,
        shutdown_coreclr: Option<CoreClrShutdownFn>,
        callbacks: RegisteredHostCallbacks,
    }

    // SAFETY: `AndroidManagedPreboot` owns the CoreCLR host handle and function pointers and is
    // moved once across the JoinHandle boundary to the `android_main` thread before any gameplay
    // or UI callbacks execute.
    unsafe impl Send for AndroidManagedPreboot {}

    /// Spawns background APK payload extraction, native library preloading, CoreCLR initialization,
    /// and `AndroidEntry.PrepareDomain` (`GameDomain.Load` + pre-baked initializer seeding) so
    /// cold boot overlaps with GPU surface initialization.
    pub(crate) fn spawn_managed_preboot(
        app: AndroidApp,
        manifest: AndroidPackManifest,
    ) -> std::thread::JoinHandle<Result<AndroidManagedPreboot>> {
        std::thread::spawn(move || preboot_managed_host(&app, &manifest))
    }

    fn extract_apk_payload(app: &AndroidApp, manifest: &AndroidPackManifest) -> Result<PathBuf> {
        let t0 = std::time::Instant::now();
        super::set_android_app_handle(app);
        let base = app
            .internal_data_path()
            .context("AndroidApp::internal_data_path() returned None")?;
        let data_dir = base.join("unbound");
        fs::create_dir_all(&data_dir)?;

        let stamp_path = data_dir.join(".build_stamp");
        let expected_stamp = format!(
            "v4:{}:{}:{}:{}",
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
            for sub in [
                "managed",
                "facades",
                "game",
                "scenes",
                "assets",
                "ProjectSettings",
            ] {
                let d = data_dir.join(sub);
                if d.exists() {
                    let _ = fs::remove_dir_all(&d);
                }
            }

            // Longest-processing-time (LPT) scheduling: place the multi-megabyte R2R assemblies
            // first so worker threads finish balanced instead of stalling on UnityEngine.CoreModule
            // at the tail. Non-core BCL DLLs (~132 files, ~44 MB) and module facades (~65 files)
            // are deferred and extracted/loaded lazily on first demand.
            let mut upfront_large: Vec<&str> = Vec::new();
            let mut upfront: Vec<&str> = Vec::new();
            let mut deferred = 0usize;
            for p in &manifest.managed_assemblies {
                if !super::is_upfront_managed_dll(p) {
                    deferred += 1;
                    continue;
                }
                if p.ends_with("UnityEngine.CoreModule.dll")
                    || p.ends_with("System.Private.CoreLib.dll")
                {
                    upfront_large.push(p.as_str());
                } else {
                    upfront.push(p.as_str());
                }
            }
            upfront_large.extend(upfront);
            let mut upfront = upfront_large;
            // Facade DLLs are loaded directly from APK memory via `unbound_android_read_facade_dll`.
            deferred += manifest.managed_facades.len();
            for a in &manifest.game_assemblies {
                upfront.push(a.pack_path.as_str());
            }
            // Scenes and non-upfront assets (`.utex`, `.umesh`, `.prefab`, `.mat`, `.asset`,
            // `.wav`, `.bundle`, etc.) are read directly from APK or lazily extracted on demand.
            deferred += manifest.scenes.len();
            for a in &manifest.assets {
                if super::should_extract_asset_upfront(a) {
                    upfront.push(a.as_str());
                } else {
                    deferred += 1;
                }
            }

            let mut unique_dirs = std::collections::BTreeSet::new();
            for rel in &upfront {
                if let Some(parent) = data_dir.join(rel).parent() {
                    unique_dirs.insert(parent.to_path_buf());
                }
            }
            for dir in unique_dirs {
                fs::create_dir_all(dir)?;
            }

            let workers = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2)
                .clamp(2, 4);
            let next_idx = std::sync::atomic::AtomicUsize::new(0);
            let extracted_count = std::sync::atomic::AtomicUsize::new(0);
            let first_err: std::sync::Mutex<Option<anyhow::Error>> = std::sync::Mutex::new(None);
            std::thread::scope(|s| {
                for _ in 0..workers {
                    let app_ref = app;
                    let data_ref = &data_dir;
                    let files_ref = &upfront;
                    let next_ref = &next_idx;
                    let count_ref = &extracted_count;
                    let err_ref = &first_err;
                    s.spawn(move || {
                        loop {
                            let i = next_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if i >= files_ref.len() {
                                break;
                            }
                            let rel = files_ref[i];
                            let dst = data_ref.join(rel);
                            match crate::asset_pack::extract_packed_android_asset_direct(
                                app_ref, rel, &dst,
                            ) {
                                Ok(true) => {
                                    count_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                }
                                Ok(false) => {
                                    crate::android_log_warn(&format!(
                                        "Unbound: APK asset missing during extraction: {rel}"
                                    ));
                                }
                                Err(err) => {
                                    if let Ok(mut slot) = err_ref.lock()
                                        && slot.is_none()
                                    {
                                        *slot = Some(err);
                                    }
                                    break;
                                }
                            }
                        }
                    });
                }
            });
            if let Some(err) = first_err.into_inner().ok().and_then(|e| e) {
                return Err(err);
            }
            let extracted = extracted_count.load(std::sync::atomic::Ordering::Relaxed);

            fs::write(&stamp_path, &expected_stamp)?;
            crate::android_log_info(&format!(
                "Unbound: extracted {extracted} upfront payload files in {}ms (deferred={deferred}, workers={workers}) to {}",
                t0.elapsed().as_millis(),
                data_dir.display()
            ));
        } else {
            crate::android_log_info(&format!(
                "Unbound: reused extracted payload in {}ms at {}",
                t0.elapsed().as_millis(),
                data_dir.display()
            ));
        }

        let t_reg = std::time::Instant::now();
        super::register_lazy_dll_tables(data_dir.clone(), manifest);
        register_extracted_assets(data_dir.clone(), manifest);
        crate::android_log_info(&format!(
            "Unbound: registered {} indexed assets in {}ms",
            manifest.asset_index.len(),
            t_reg.elapsed().as_millis()
        ));
        Ok(data_dir)
    }

    /// Configures process-wide environment variables (`SSL_CERT_DIR`, `DOTNET_*`, `MONO_DEBUG`,
    /// `TMPDIR`) synchronously on `android_main` BEFORE any background preboot/audio/shader
    /// threads or `winit`/`wgpu` drivers are spawned so `libc::setenv` never races with concurrent
    /// `getenv` calls.
    pub fn configure_android_process_env(app: &AndroidApp) {
        configure_android_tls_certs();
        apply_default_android_dotnet_env(|key, value, overwrite| unsafe {
            libc::setenv(key.as_ptr(), value.as_ptr(), libc::c_int::from(overwrite));
        });
        let native_dir = detect_native_lib_dir()
            .map(|p| {
                let _ = NATIVE_LIB_DIR.set(p.clone());
                p.to_string_lossy().into_owned()
            })
            .unwrap_or_default();
        let has_extracted_coreclr =
            !native_dir.is_empty() && Path::new(&native_dir).join("libcoreclr.so").is_file();
        let is_coreclr = if has_extracted_coreclr {
            Path::new(&native_dir).join("libclrjit.so").is_file()
        } else {
            cfg!(target_pointer_width = "64")
        };
        if !is_coreclr {
            configure_mono_explicit_null_checks();
        }
        let base_dir = app
            .internal_data_path()
            .unwrap_or_else(|| PathBuf::from("/data/local/tmp"));
        let cache_dir = base_dir.join("unbound").join("cache");
        let _ = fs::create_dir_all(&cache_dir);
        if let Ok(c_tmp) = CString::new(cache_dir.to_string_lossy().as_bytes()) {
            unsafe {
                libc::setenv(c"TMPDIR".as_ptr(), c_tmp.as_ptr(), 0);
            }
        }
    }

    fn preboot_managed_host(
        app: &AndroidApp,
        manifest: &AndroidPackManifest,
    ) -> Result<AndroidManagedPreboot> {
        prepare_thread();

        // Start APK payload extraction while preloading native shared libraries (`libcoreclr.so`,
        // `libunbound_physx.so`, OpenSSL).
        let extract_handle = {
            let app_clone = app.clone();
            let manifest_clone = manifest.clone();
            std::thread::spawn(move || extract_apk_payload(&app_clone, &manifest_clone))
        };

        let native_dir = NATIVE_LIB_DIR
            .get()
            .cloned()
            .or_else(|| {
                let detected = detect_native_lib_dir();
                if let Some(ref p) = detected {
                    let _ = NATIVE_LIB_DIR.set(p.clone());
                }
                detected
            })
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let has_extracted_coreclr =
            !native_dir.is_empty() && Path::new(&native_dir).join("libcoreclr.so").is_file();
        let is_coreclr = if has_extracted_coreclr {
            Path::new(&native_dir).join("libclrjit.so").is_file()
        } else {
            cfg!(target_pointer_width = "64")
        };
        preload_android_openssl(&native_dir);
        preload_android_physx(&native_dir);
        let native_search = if native_dir.is_empty() {
            "/system/lib64:/vendor/lib64".to_string()
        } else {
            format!("{native_dir}:/system/lib64:/vendor/lib64")
        };

        let coreclr_path = if has_extracted_coreclr {
            Path::new(&native_dir)
                .join("libcoreclr.so")
                .to_string_lossy()
                .into_owned()
        } else {
            "libcoreclr.so".to_string()
        };

        // SAFETY: Loading libcoreclr.so packaged alongside libunbound.so in the APK's native lib dir.
        let lib = unsafe { Library::new(&coreclr_path) }
            .with_context(|| format!("dlopen({coreclr_path}) failed"))?;

        let init_coreclr: CoreClrInitializeFn = unsafe { *lib.get(b"coreclr_initialize\0")? };
        let create_delegate: CoreClrCreateDelegateFn =
            unsafe { *lib.get(b"coreclr_create_delegate\0")? };
        let shutdown_coreclr: Option<CoreClrShutdownFn> = unsafe {
            lib.get::<CoreClrShutdownFn>(b"coreclr_shutdown\0")
                .ok()
                .map(|s| *s)
        };

        let data_dir = match extract_handle.join() {
            Ok(res) => res?,
            Err(_) => extract_apk_payload(app, manifest)?,
        };
        let runtime_span = unbound_graphics::stage_profile::StageSpan::begin();
        let managed_dir = data_dir.join("managed");
        let facade_dir = data_dir.join("facades");

        let cache_dir = data_dir.join("cache");
        let _ = fs::create_dir_all(&cache_dir);

        let corelib = managed_dir.join("System.Private.CoreLib.dll");
        if !corelib.is_file() {
            bail!(
                "managed runtime payload missing System.Private.CoreLib.dll in {}",
                managed_dir.display()
            );
        }

        let mut tpa_paths: Vec<String> = Vec::new();
        tpa_paths.push(corelib.to_string_lossy().into_owned());
        let mut other_dlls: Vec<PathBuf> = fs::read_dir(&managed_dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && p.extension().and_then(|e| e.to_str()) == Some("dll")
                    && p.file_name().and_then(|n| n.to_str()) != Some("System.Private.CoreLib.dll")
            })
            .collect();
        other_dlls.sort();
        for p in other_dlls {
            tpa_paths.push(p.to_string_lossy().into_owned());
        }
        let tpa_str = tpa_paths.join(":");

        crate::android_log_info(&format!(
            "Unbound: loading {} runtime from {coreclr_path} (TPA={} DLLs, native_dir={native_dir})",
            if is_coreclr { "CoreCLR" } else { "MonoVM" },
            tpa_paths.len()
        ));

        let exe_path = CString::new(
            managed_dir
                .join("Unbound.AndroidHost.dll")
                .to_string_lossy()
                .as_ref(),
        )?;
        let domain_name = CString::new("UnboundAndroid")?;
        let managed_dir_str = managed_dir.to_string_lossy().into_owned();

        let heap_limit_env = std::env::var("UNBOUND_GC_HEAP_HARD_LIMIT_PERCENT").ok();
        let conserve_mem_env = std::env::var("UNBOUND_GC_CONSERVE_MEMORY").ok();
        let (host_props, invalid_heap_limit, invalid_conserve_mem) = build_coreclr_host_properties(
            tpa_str,
            managed_dir_str.as_str(),
            native_search,
            heap_limit_env.as_deref(),
            conserve_mem_env.as_deref(),
        );
        if invalid_heap_limit {
            crate::android_log_warn(&format!(
                "Unbound: ignoring invalid UNBOUND_GC_HEAP_HARD_LIMIT_PERCENT={:?}; using default {}%",
                heap_limit_env.as_deref().unwrap_or(""),
                DEFAULT_MOBILE_GC_HEAP_HARD_LIMIT_PERCENT
            ));
        }
        if invalid_conserve_mem {
            crate::android_log_warn(&format!(
                "Unbound: ignoring invalid UNBOUND_GC_CONSERVE_MEMORY={:?}; using default {}",
                conserve_mem_env.as_deref().unwrap_or(""),
                DEFAULT_MOBILE_GC_CONSERVE_MEMORY
            ));
        }
        let mut keys_c = Vec::with_capacity(host_props.len());
        let mut vals_c = Vec::with_capacity(host_props.len());
        for (k, v) in host_props {
            keys_c.push(CString::new(k)?);
            vals_c.push(CString::new(v)?);
        }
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
        if is_coreclr {
            let guard = super::CoreClrSignalGuard::capture_default();
            let active = guard.active_count();
            let segv_addr = guard.handler_addr(libc::SIGSEGV).unwrap_or(0);
            let segv_mod = super::describe_symbol_module(segv_addr);
            let _ = super::CORECLR_SIGNAL_GUARD.set(Mutex::new(guard));
            crate::android_log_info(&format!(
                "Unbound: armed CoreCLR signal guard (active={active}, SIGSEGV=0x{segv_addr:x} {segv_mod})"
            ));
        }

        let asm_name = CString::new("Unbound.AndroidHost")?;
        let type_name = CString::new("Unbound.AndroidHost.AndroidEntry")?;
        let method_name = CString::new("RegisterCallbacks")?;
        let mut register_ptr: *mut c_void = std::ptr::null_mut();
        let del_hr = unsafe {
            create_delegate(
                host_handle,
                domain_id,
                asm_name.as_ptr(),
                type_name.as_ptr(),
                method_name.as_ptr(),
                &mut register_ptr,
            )
        };
        if del_hr != 0 || register_ptr.is_null() {
            bail!(
                "coreclr_create_delegate(Unbound.AndroidHost.AndroidEntry.RegisterCallbacks) failed: hr=0x{del_hr:08x}"
            );
        }
        let t_del = std::time::Instant::now();
        let register_fn: ManagedRegisterCallbacksFn = unsafe { std::mem::transmute(register_ptr) };
        let reg_status = unsafe { register_fn() };
        super::restore_coreclr_signals_if_preempted();
        if reg_status != 0 {
            bail!("Unbound.AndroidHost.AndroidEntry.RegisterCallbacks returned {reg_status}");
        }
        crate::android_log_info(&format!(
            "Unbound: RegisterCallbacks completed in {}ms",
            t_del.elapsed().as_millis()
        ));
        runtime_span.finish("runtime_init");

        let callbacks = REGISTERED_CALLBACKS
            .get()
            .and_then(|m| m.lock().ok())
            .and_then(|g| *g)
            .context("Unbound.AndroidHost.RegisterCallbacks did not register host callbacks")?;

        let parsed_ver = manifest
            .unity_version
            .parse::<unbound_compat::UnityVersion>()
            .unwrap_or(unbound_compat::UnityVersion::new(6000, 0, 71));
        let measured_eac = unbound_compat::TextureCompressionRules::for_version(parsed_ver)
            .measured_runtime_encoder;
        super::MEASURED_RUNTIME_ENCODER.store(measured_eac, Ordering::Relaxed);

        let t_cfg = std::time::Instant::now();
        let os_str = android_operating_system_string();
        let dev_model = android_device_model_string();
        let system_memory_mb = super::query_system_memory_mb();
        let system_locale = android_system_locale_string();
        let processor_freq_mhz = super::read_android_processor_frequency_mhz();
        let builtins = super::builtin_resources_for_version(&manifest.unity_version);
        let features = super::compat_features_for_version(&manifest.unity_version);
        let input_axes = super::load_input_axes(&data_dir, &manifest.unity_version);
        let persistent_data_dir = super::resolve_android_persistent_data_dir(
            app.external_data_path(),
            app.internal_data_path(),
            &data_dir,
        );
        let cfg_bytes = super::encode_boot_config_binary(
            &data_dir,
            &persistent_data_dir,
            &managed_dir,
            &facade_dir,
            manifest,
            &os_str,
            &dev_model,
            system_memory_mb,
            &system_locale,
            processor_freq_mhz,
            &builtins,
            &features,
            &input_axes,
        );
        crate::android_log_info(&format!(
            "Unbound: BootConfig binary encoded ({} bytes, ram={}MB, locale='{}', cpu_mhz={}) in {}ms",
            cfg_bytes.len(),
            system_memory_mb,
            system_locale,
            processor_freq_mhz,
            t_cfg.elapsed().as_millis()
        ));

        let t_prep = std::time::Instant::now();
        let prep_status =
            unsafe { (callbacks.prepare)(cfg_bytes.as_ptr(), cfg_bytes.len() as i32) };
        super::restore_coreclr_signals_if_preempted();
        crate::android_log_info(&format!(
            "Unbound: AndroidEntry.PrepareDomain returned status={prep_status} in {}ms",
            t_prep.elapsed().as_millis()
        ));
        if prep_status != 0 {
            bail!("Unbound.AndroidHost.AndroidEntry.PrepareDomain returned status {prep_status}");
        }

        Ok(AndroidManagedPreboot {
            lib,
            host_handle,
            domain_id,
            shutdown_coreclr,
            callbacks,
        })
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
            gpu: &AndroidGpuIdentity,
            screen_width: u32,
            screen_height: u32,
            prefetched_managed: Option<std::thread::JoinHandle<Result<AndroidManagedPreboot>>>,
        ) -> Result<Self> {
            prepare_thread();
            crate::jni_bridge::ensure_looper_prepared();
            let t_join = std::time::Instant::now();
            let preboot = match prefetched_managed {
                Some(handle) => match handle.join() {
                    Ok(res) => res?,
                    Err(_) => preboot_managed_host(app, manifest)?,
                },
                None => preboot_managed_host(app, manifest)?,
            };
            crate::android_log_info(&format!(
                "Unbound: joined managed preboot in {}ms",
                t_join.elapsed().as_millis()
            ));

            set_android_display_size(screen_width.max(1) as i32, screen_height.max(1) as i32);
            let (render_w, render_h) = {
                let (dw, dh) = android_display_size();
                if dw > 0 && dh > 0 {
                    (dw, dh)
                } else {
                    (screen_width.max(1), screen_height.max(1))
                }
            };
            let start_bytes = super::encode_start_player_config_binary(gpu, render_w, render_h);
            super::restore_coreclr_signals_if_preempted();
            let t_start = std::time::Instant::now();
            let status = unsafe {
                (preboot.callbacks.start)(start_bytes.as_ptr(), start_bytes.len() as i32)
            };
            super::restore_coreclr_signals_if_preempted();
            crate::android_log_info(&format!(
                "Unbound: AndroidEntry.StartPlayer returned status={status} in {}ms",
                t_start.elapsed().as_millis()
            ));
            if status != 0 {
                bail!("Unbound.AndroidHost.AndroidEntry.StartPlayer returned status {status}");
            }

            Ok(Self {
                _lib: preboot.lib,
                host_handle: preboot.host_handle,
                domain_id: preboot.domain_id,
                shutdown_coreclr: preboot.shutdown_coreclr,
                tick_fn: preboot.callbacks.tick,
                deliver_message_fn: preboot.callbacks.deliver_message,
                shutdown_fn: preboot.callbacks.shutdown,
            })
        }

        pub fn tick(&self, delta_time: f32, width: u32, height: u32) -> bool {
            prepare_thread();
            super::restore_coreclr_signals_if_preempted();
            unsafe { (self.tick_fn)(delta_time, width.max(1) as i32, height.max(1) as i32) != 0 }
        }

        pub fn deliver_message(&self, game_object: &str, method: &str, message: &str) {
            prepare_thread();
            super::restore_coreclr_signals_if_preempted();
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
pub use android_coreclr::{AndroidManagedHost, AndroidManagedPreboot};
#[cfg(target_os = "android")]
pub(crate) use android_coreclr::{configure_android_process_env, spawn_managed_preboot};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI32, Ordering};

    static SCENE_STATE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static EXTRACTED_ASSETS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn unified_render_precompiled_bundle_answers_shader_list_and_find() {
        let _guard = SCENE_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let bundle = unbound_shaders::bundle::PrecompiledShaderBundle {
            device: "Vulkan".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: vec![unbound_shaders::bundle::PackedShaderEntry {
                name: "UnboundTest/MobileUnified".to_string(),
                guid: Some("0123456789abcdef0123456789abcdef".to_string()),
                virtual_path: "precompiled/MobileUnified.shader".to_string(),
                stripped_shaderlab:
                    "Shader \"UnboundTest/MobileUnified\" { SubShader { Pass { } } }".to_string(),
            }],
            variants: Vec::new(),
            compute_kernels: Vec::new(),
        };
        let bytes = bundle.encode().expect("encode bundle");
        let (shaders, variants) =
            crate::unified_render::install_precompiled_bundle_bytes(&bytes).expect("install");
        assert_eq!(shaders, 1);
        assert_eq!(variants, 0);

        let call_native = |method: &str, req: &str| -> (i32, String) {
            let mut buf = NativeBuffer::empty();
            let rc = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut buf,
                )
            };
            let slice = if !buf.data.is_null() && buf.length > 0 {
                unsafe { std::slice::from_raw_parts(buf.data, buf.length as usize) }
            } else {
                &[]
            };
            let s = String::from_utf8_lossy(slice).into_owned();
            unsafe { unbound_android_free_buffer(buf) };
            (rc, s)
        };

        let (rc_list, list_json) = call_native("shader-list", "{}");
        assert_eq!(rc_list, 0);
        let names: Vec<String> = serde_json::from_str(&list_json).unwrap();
        assert!(names.contains(&"UnboundTest/MobileUnified".to_string()));

        let (rc_find, find_json) =
            call_native("shader-find", r#"{"name":"UnboundTest/MobileUnified"}"#);
        assert_eq!(rc_find, 0);
        assert_eq!(find_json, "\"0123456789abcdef0123456789abcdef\"");
    }

    static TOUCH_QUEUE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn touch_queue_and_target_fps_round_trip() {
        let _pacing_guard = super::PACING_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _touch_guard = TOUCH_QUEUE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut drain = [AndroidTouchEvent::default(); 32];
        let _ = unsafe { unbound_android_poll_touches(drain.as_mut_ptr(), 32) };

        push_android_touch(1, 0, 120.5, 340.25);
        push_android_touch(2, 1, 200.0, 400.0);
        let mut out = [AndroidTouchEvent::default(); 4];
        let count = unsafe { unbound_android_poll_touches(out.as_mut_ptr(), 4) };
        assert_eq!(count, 2);
        assert_eq!(out[0].finger_id, 1);
        assert_eq!(out[0].phase, 0);
        assert_eq!(out[1].finger_id, 2);
        assert_eq!(out[1].phase, 1);

        unbound_android_set_target_frame_rate(-1);
        assert_eq!(target_frame_rate(), -1);
        assert_eq!(unbound_android_effective_target_frame_rate(), 30);

        for explicit in [60, 120, 24] {
            unbound_android_set_target_frame_rate(explicit);
            assert_eq!(target_frame_rate(), explicit);
            assert_eq!(unbound_android_effective_target_frame_rate(), explicit);
        }

        unbound_android_set_presentation_pacing(0, 120);
        assert_eq!(unbound_mobile_runtime::rpc::vsync_count(), 0);
        assert_eq!(target_frame_rate(), 120);
        assert_eq!(unbound_android_effective_target_frame_rate(), 120);

        unbound_android_set_presentation_pacing(2, 60);
        assert_eq!(unbound_mobile_runtime::rpc::vsync_count(), 2);
        assert_eq!(target_frame_rate(), 60);

        unbound_android_set_presentation_pacing(-4, -1);
        assert_eq!(unbound_mobile_runtime::rpc::vsync_count(), 0);
        assert_eq!(target_frame_rate(), -1);
        assert_eq!(unbound_android_effective_target_frame_rate(), 30);

        unbound_android_set_presentation_pacing(1, -1);
        assert_eq!(unbound_mobile_runtime::rpc::vsync_count(), 1);
        assert_eq!(target_frame_rate(), -1);
        assert_eq!(unbound_android_effective_target_frame_rate(), 30);
    }

    #[test]
    fn overlay_passthrough_touch_scales_view_coords_to_surface_pixels() {
        let _display_guard = DISPLAY_METRICS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _touch_guard = TOUCH_QUEUE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut drain = [AndroidTouchEvent::default(); 32];
        let _ = unsafe { unbound_android_poll_touches(drain.as_mut_ptr(), 32) };

        set_android_display_size(540, 1200);
        push_android_overlay_passthrough_touch(7, 0, 540.0, 1200.0, 1080, 2400);
        push_android_overlay_passthrough_touch(7, 3, 270.0, 600.0, 1080, 2400);

        let mut out = [AndroidTouchEvent::default(); 4];
        let count = unsafe { unbound_android_poll_touches(out.as_mut_ptr(), 4) };
        assert_eq!(count, 2);
        assert_eq!(out[0].finger_id, 7);
        assert_eq!(out[0].phase, 0);
        assert!((out[0].x - 270.0).abs() < 1e-3);
        assert!((out[0].y - 600.0).abs() < 1e-3);
        assert_eq!(out[1].finger_id, 7);
        assert_eq!(out[1].phase, 3);
        assert!((out[1].x - 135.0).abs() < 1e-3);
        assert!((out[1].y - 300.0).abs() < 1e-3);
    }

    #[test]
    fn image_decode_png_returns_bottom_up_rgba8() {
        // Encode a tiny 2x2 PNG where top row is red and bottom row is blue.
        let mut img = image::RgbaImage::new(2, 2);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(0, 1, image::Rgba([0, 0, 255, 255]));
        img.put_pixel(1, 1, image::Rgba([0, 0, 255, 255]));
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();

        let mut w = 0;
        let mut h = 0;
        let mut is_jpeg = 1;
        let mut buf = NativeBuffer::empty();
        let ok = unsafe {
            unbound_android_image_decode(
                png_bytes.as_ptr(),
                png_bytes.len() as i32,
                &mut w,
                &mut h,
                &mut is_jpeg,
                &mut buf,
            )
        };
        assert_eq!(ok, 1);
        assert_eq!((w, h, is_jpeg), (2, 2, 0));
        assert_eq!(buf.length, 16);
        let pixels = unsafe { std::slice::from_raw_parts(buf.data, 16) };
        // Row 0 in Unity bottom-up layout must be the blue bottom row.
        assert_eq!(&pixels[0..4], &[0, 0, 255, 255]);
        assert_eq!(&pixels[8..12], &[255, 0, 0, 255]);
        unsafe { unbound_android_free_buffer(buf) };
    }

    #[test]
    fn declared_shader_name_handles_bom_and_comments() {
        assert_eq!(
            declared_shader_name("\u{feff}Shader \"Custom/Visibility\"\n{\n}"),
            Some("Custom/Visibility")
        );
        assert_eq!(
            declared_shader_name("// header\n  Shader \"UI/CustomMask\" {"),
            Some("UI/CustomMask")
        );
        assert_eq!(declared_shader_name("SubShader { Pass {} }"), None);
    }

    #[test]
    fn document_loader_expands_prefab_instance_pointing_to_umesh() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_umesh_prefab_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let model_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let model_docs = vec![
            unbound_yaml::Document {
                class_id: 1,
                file_id: 919132149155446097,
                stripped: false,
                type_name: "GameObject".into(),
                body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                    (
                        "m_Name".into(),
                        unbound_yaml::Value::Scalar("ModelRoot".into()),
                    ),
                    (
                        "m_Component".into(),
                        unbound_yaml::Value::Seq(vec![unbound_yaml::Value::Map(
                            unbound_yaml::Map::from(vec![(
                                "component".into(),
                                unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![(
                                    "fileID".into(),
                                    unbound_yaml::Value::Scalar("400000".into()),
                                )])),
                            )]),
                        )]),
                    ),
                ])),
            },
            unbound_yaml::Document {
                class_id: 4,
                file_id: 400000,
                stripped: false,
                type_name: "Transform".into(),
                body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                    (
                        "m_GameObject".into(),
                        unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![(
                            "fileID".into(),
                            unbound_yaml::Value::Scalar("919132149155446097".into()),
                        )])),
                    ),
                    (
                        "m_Father".into(),
                        unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![(
                            "fileID".into(),
                            unbound_yaml::Value::Scalar("0".into()),
                        )])),
                    ),
                    ("m_Children".into(), unbound_yaml::Value::Seq(vec![])),
                ])),
            },
        ];
        let docs_blob = unbound_scene::encode_documents(&model_docs);
        let umesh_bytes =
            unbound_bundle::umesh::encode(919132149155446097, &docs_blob, &[]).unwrap();
        let umesh_path = dir.join("prop.umesh");
        std::fs::write(&umesh_path, &umesh_bytes).unwrap();

        let scene_path = dir.join("scene.unity");
        std::fs::write(
            &scene_path,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1001 &1000\nPrefabInstance:\n  m_Modification:\n    m_TransformParent: {{fileID: 0}}\n    m_Modifications: []\n    m_RemovedComponents: []\n    m_RemovedGameObjects: []\n    m_AddedGameObjects: []\n    m_AddedComponents: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {model_guid}, type: 3}}\n"
            ),
        )
        .unwrap();

        let umesh_clone = umesh_path.clone();
        let loader = unbound_scene::DocumentLoader::new(move |guid: unbound_yaml::Guid| {
            (guid.to_string().eq_ignore_ascii_case(model_guid)).then(|| umesh_clone.clone())
        })
        .with_synthesizer(Box::new(synthesize_android_umesh));

        let expanded = loader.load(&scene_path).unwrap();
        assert!(
            expanded
                .iter()
                .any(|d| d.type_name == "GameObject" && !d.stripped),
            "expected expanded GameObject from .umesh PrefabInstance"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn texture_raw_and_decode_blocks_handle_utex_round_trip() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir =
            std::env::temp_dir().join(format!("unbound_android_utex_call_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let blocks = vec![0u8; unbound_bundle::utex::UtexFormat::Etc2Rgb8.expected_byte_len(4, 4)];
        let utex_bytes = unbound_bundle::utex::encode(
            unbound_bundle::utex::UtexFormat::Etc2Rgb8,
            true,
            4,
            4,
            &blocks,
        )
        .unwrap();
        let utex_path = dir.join("tex.utex");
        std::fs::write(&utex_path, &utex_bytes).unwrap();

        let guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        {
            let mut table = extracted_assets().lock().unwrap_or_else(|e| e.into_inner());
            table.by_guid.insert(
                guid.into(),
                Arc::new(IndexedAsset {
                    guid: guid.into(),
                    unity_path: "Assets/tex.png".into(),
                    pack_path: "assets/Assets/tex.png.utex".into(),
                    local_file: utex_path.clone(),
                    kind: "texture".into(),
                    main_file_id: 0,
                    main_name: None,
                    texture: None,
                    audio: None,
                }),
            );
        }

        let call_native = |method: &str, req: &str| -> (i32, String) {
            let mut buf = NativeBuffer::empty();
            let rc = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut buf,
                )
            };
            let slice = if !buf.data.is_null() && buf.length > 0 {
                unsafe { std::slice::from_raw_parts(buf.data, buf.length as usize) }
            } else {
                &[]
            };
            let s = String::from_utf8_lossy(slice).into_owned();
            unsafe { unbound_android_free_buffer(buf) };
            (rc, s)
        };

        let (rc, raw_json) = call_native("texture-raw", &format!(r#"{{"guid":"{guid}"}}"#));
        assert_eq!(rc, 0, "texture-raw failed: {raw_json}");
        let raw_val: serde_json::Value = serde_json::from_str(&raw_json).unwrap();
        assert_eq!(raw_val["format"].as_i64(), Some(45));
        let raw_b64 = raw_val["raw"].as_str().unwrap();

        let decode_req = serde_json::json!({
            "format": 45,
            "width": 4,
            "height": 4,
            "data": raw_b64,
        })
        .to_string();
        let (rc2, dec_json) = call_native("texture-decode-blocks", &decode_req);
        assert_eq!(rc2, 0, "texture-decode-blocks failed: {dec_json}");
        let dec_val: serde_json::Value = serde_json::from_str(&dec_json).unwrap();
        let rgba = crate::bundles::decode_base64(dec_val["rgba"].as_str().unwrap()).unwrap();
        assert_eq!(rgba.len(), 4 * 4 * 4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn android_safe_area_and_cutouts_convert_top_left_to_bottom_left_with_edge_cases() {
        // Portrait Pixel screen (1080x2400): top camera cutout 118px, bottom gesture bar 63px.
        let raw_cutouts = [[490, 0, 590, 118], [0, 0, 0, 0]]; // second rect is degenerate -> skipped
        let (safe, cutouts, count) =
            compute_android_safe_area_and_cutouts(1080, 2400, 0, 118, 0, 63, &raw_cutouts);
        assert_eq!(safe, [0.0, 63.0, 1080.0, 2400.0 - 118.0 - 63.0]);
        assert_eq!(count, 1);
        assert_eq!(
            cutouts[0],
            AndroidCutoutRect {
                x: 490.0,
                y: 2400.0 - 118.0,
                width: 100.0,
                height: 118.0,
            }
        );

        // Landscape screen (2400x1080): left cutout 118px, bottom gesture inset 48px.
        let landscape_cutout = [[0, 490, 118, 590]];
        let (safe_l, cutouts_l, count_l) =
            compute_android_safe_area_and_cutouts(2400, 1080, 118, 0, 0, 48, &landscape_cutout);
        assert_eq!(safe_l, [118.0, 48.0, 2400.0 - 118.0, 1080.0 - 48.0]);
        assert_eq!(count_l, 1);
        assert_eq!(
            cutouts_l[0],
            AndroidCutoutRect {
                x: 0.0,
                y: 1080.0 - 590.0,
                width: 118.0,
                height: 100.0,
            }
        );

        // Edge case: insets exceeding screen collapse safe area -> falls back cleanly to full screen.
        let (fallback, _, fallback_cutouts) =
            compute_android_safe_area_and_cutouts(1080, 2400, 700, 1500, 700, 1500, &[]);
        assert_eq!(fallback, [0.0, 0.0, 1080.0, 2400.0]);
        assert_eq!(fallback_cutouts, 0);

        // Negative insets are clamped to 0.
        let (clamped, _, _) =
            compute_android_safe_area_and_cutouts(1080, 1920, -20, -10, -5, -15, &[]);
        assert_eq!(clamped, [0.0, 0.0, 1080.0, 1920.0]);

        // Round-trip via set_android_display_metrics + C-ABI getter.
        let _guard = DISPLAY_METRICS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set_android_display_metrics(420.0, 0, 118, 0, 63, 1, &[[490, 0, 590, 118]]);
        let mut dm = AndroidDisplayMetrics::default();
        assert_eq!(
            unsafe { unbound_android_get_display_metrics(1080, 2400, &mut dm) },
            1
        );
        assert!(dm.version >= 1);
        assert_eq!(dm.dpi, 420.0);
        assert_eq!(dm.safe_y, 63.0);
        assert_eq!(dm.safe_height, 2219.0);
        assert_eq!(dm.orientation, 1);
        assert_eq!(dm.cutout_count, 1);
        assert_eq!(dm.cutouts[0].y, 2282.0);
    }

    #[test]
    fn android_safe_area_modes_cover_zero_insets_landscape_right_and_letterboxed_window() {
        // 1) Zero insets (e.g. non-notched device or full-window safe area): exact full screen, 0 cutouts.
        let (safe_zero, _, count_zero) =
            compute_android_safe_area_and_cutouts(1080, 2400, 0, 0, 0, 0, &[]);
        assert_eq!(safe_zero, [0.0, 0.0, 1080.0, 2400.0]);
        assert_eq!(count_zero, 0);

        // 2) LandscapeRight (2400x1080): right camera cutout 120px, bottom gesture bar 48px.
        let (safe_lr, cutouts_lr, count_lr) = compute_android_safe_area_and_cutouts(
            2400,
            1080,
            0,
            0,
            120,
            48,
            &[[2280, 460, 2400, 620]],
        );
        assert_eq!(safe_lr, [0.0, 48.0, 2280.0, 1032.0]);
        assert_eq!(count_lr, 1);
        assert_eq!(
            cutouts_lr[0],
            AndroidCutoutRect {
                x: 2280.0,
                y: 1080.0 - 620.0,
                width: 120.0,
                height: 160.0,
            }
        );

        // 3) renderOutsideSafeArea == false (letterboxed window mode): Android WindowManager shrinks
        //    the surface to the safe bounds (e.g. 1080x2219 excluding 118px top cutout + 63px bottom)
        //    and delivers zero window-relative insets and no display cutout rects -> Screen.safeArea
        //    fills the shrunk window (0, 0, 1080, 2219) with 0 cutouts (matches Unity 6000.0 docs).
        let _guard = DISPLAY_METRICS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set_android_display_size(1080, 2219);
        set_android_display_metrics(420.0, 0, 0, 0, 0, 1, &[]);
        let mut dm_letterboxed = AndroidDisplayMetrics::default();
        assert_eq!(
            unsafe { unbound_android_get_display_metrics(1080, 2219, &mut dm_letterboxed) },
            1
        );
        assert_eq!(
            (
                dm_letterboxed.safe_x,
                dm_letterboxed.safe_y,
                dm_letterboxed.safe_width,
                dm_letterboxed.safe_height
            ),
            (0.0, 0.0, 1080.0, 2219.0)
        );
        assert_eq!(dm_letterboxed.cutout_count, 0);

        // 4) Control — renderOutsideSafeArea == true (edge-to-edge mode): full 1080x2400 surface
        //    with top notch (118px) and bottom 3-button nav / gesture bar (150px) reports
        //    bottom-left Screen.safeArea = (0, 150, 1080, 2132) and top cutout at y = 2282.
        set_android_display_size(1080, 2400);
        set_android_display_metrics(
            420.0,
            0,
            118,
            0,
            150,
            1,
            &[[490, 0, 590, 118], [440, 2360, 640, 2400]],
        );
        let mut dm_edge = AndroidDisplayMetrics::default();
        assert_eq!(
            unsafe { unbound_android_get_display_metrics(1080, 2400, &mut dm_edge) },
            1
        );
        assert_eq!(
            (
                dm_edge.safe_x,
                dm_edge.safe_y,
                dm_edge.safe_width,
                dm_edge.safe_height
            ),
            (0.0, 150.0, 1080.0, 2132.0)
        );
        assert_eq!(dm_edge.cutout_count, 2);
        assert_eq!(
            dm_edge.cutouts[0],
            AndroidCutoutRect {
                x: 490.0,
                y: 2282.0,
                width: 100.0,
                height: 118.0,
            }
        );
        assert_eq!(
            dm_edge.cutouts[1],
            AndroidCutoutRect {
                x: 440.0,
                y: 0.0,
                width: 200.0,
                height: 40.0,
            }
        );
    }

    #[test]
    fn android_key_event_queue_back_button_and_lifecycle_dispatch() {
        // Drain any residual events first.
        let mut drain_buf = [AndroidKeyEvent::default(); 32];
        unsafe {
            unbound_android_poll_key_events(drain_buf.as_mut_ptr(), 32);
        }

        push_android_key_event(27, true);
        push_android_key_event(27, false);
        let mut polled = [AndroidKeyEvent::default(); 8];
        let count = unsafe { unbound_android_poll_key_events(polled.as_mut_ptr(), 8) };
        assert_eq!(count, 2);
        assert_eq!(
            polled[0],
            AndroidKeyEvent {
                key_code: 27,
                pressed: 1
            }
        );
        assert_eq!(
            polled[1],
            AndroidKeyEvent {
                key_code: 27,
                pressed: 0
            }
        );
        assert_eq!(
            unsafe { unbound_android_poll_key_events(polled.as_mut_ptr(), 8) },
            0
        );

        unbound_android_set_back_button_leaves_app(1);
        assert!(back_button_leaves_app());
        unbound_android_set_back_button_leaves_app(0);
        assert!(!back_button_leaves_app());

        static LAST_KIND: AtomicI32 = AtomicI32::new(0);
        static LAST_VAL: AtomicI32 = AtomicI32::new(-1);
        unsafe extern "C" fn on_life(kind: i32, val: i32, _payload: *const c_char) {
            LAST_KIND.store(kind, Ordering::SeqCst);
            LAST_VAL.store(val, Ordering::SeqCst);
        }
        unbound_android_register_lifecycle_callback(Some(on_life));
        dispatch_lifecycle(1, 1, None);
        assert_eq!(LAST_KIND.load(Ordering::SeqCst), 1);
        assert_eq!(LAST_VAL.load(Ordering::SeqCst), 1);
        dispatch_lifecycle(2, 0, None);
        assert_eq!(LAST_KIND.load(Ordering::SeqCst), 2);
        assert_eq!(LAST_VAL.load(Ordering::SeqCst), 0);
        unbound_android_register_lifecycle_callback(None);
    }

    #[test]
    fn utex_format_maps_to_expected_render_protocol_codes() {
        use unbound_bundle::utex::UtexFormat;
        use unbound_mobile_runtime::assets::utex_to_protocol_format;
        assert_eq!(utex_to_protocol_format(UtexFormat::Rgba8, true), 0);
        assert_eq!(utex_to_protocol_format(UtexFormat::Rgba8, false), 1);
        assert_eq!(utex_to_protocol_format(UtexFormat::Etc2Rgb8, true), 65);
        assert_eq!(utex_to_protocol_format(UtexFormat::Etc2Rgba8, false), 68);
        assert_eq!(utex_to_protocol_format(UtexFormat::Astc4x4, true), 47);
        assert_eq!(utex_to_protocol_format(UtexFormat::Astc6x6, false), 55);
        assert_eq!(utex_to_protocol_format(UtexFormat::Astc8x8, true), 50);
    }

    static DISPLAY_METRICS_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn android_display_metrics_version_and_orientation_rotation_flip_cleanly() {
        let _guard = DISPLAY_METRICS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let before = unbound_android_display_metrics_version();
        set_android_display_metrics(420.0, 0, 128, 0, 48, 1, &[[492, 0, 610, 128]]);
        let after = unbound_android_display_metrics_version();
        assert!(after > before || (before == u64::MAX && after == 1));

        let mut out = AndroidDisplayMetrics::default();
        assert_eq!(
            unsafe { unbound_android_get_display_metrics(1080, 2400, &mut out) },
            1
        );
        assert_eq!(out.version, after);
        assert_eq!(out.dpi, 420.0);
        assert_eq!(out.orientation, 1);
        assert_eq!(
            (out.safe_x, out.safe_y, out.safe_width, out.safe_height),
            (0.0, 48.0, 1080.0, 2224.0)
        );
        assert_eq!(out.cutout_count, 1);
        assert_eq!(
            out.cutouts[0],
            AndroidCutoutRect {
                x: 492.0,
                y: 2272.0,
                width: 118.0,
                height: 128.0,
            }
        );

        // Rotate to LandscapeLeft (2400x1080) with left cutout.
        set_android_display_metrics(420.0, 128, 0, 0, 48, 3, &[[0, 481, 128, 599]]);
        let rotated = unbound_android_display_metrics_version();
        assert_ne!(rotated, after);
        assert_eq!(
            unsafe { unbound_android_get_display_metrics(2400, 1080, &mut out) },
            1
        );
        assert_eq!(out.orientation, 3);
        assert_eq!(
            (out.safe_x, out.safe_y, out.safe_width, out.safe_height),
            (128.0, 48.0, 2272.0, 1032.0)
        );
        assert_eq!(out.cutouts[0].y, 1080.0 - 599.0);

        // Identical display metrics must not spuriously bump version.
        set_android_display_metrics(420.0, 128, 0, 0, 48, 3, &[[0, 481, 128, 599]]);
        assert_eq!(unbound_android_display_metrics_version(), rotated);
    }

    #[test]
    fn android_display_info_and_gpu_info_rpcs_return_live_data_and_cache_versions() {
        let _guard = DISPLAY_METRICS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        set_android_display_size(1440, 3120);
        set_android_display_metrics(560.0, 0, 104, 0, 52, 1, &[[660, 0, 780, 104]]);
        let ver = unbound_android_display_metrics_version();
        assert!(ver >= 1);

        let call_rpc = |method: &str, req: &str| -> (i32, String) {
            let mut out = NativeBuffer::empty();
            let rc = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut out,
                )
            };
            let text = if !out.data.is_null() && out.length > 0 {
                let bytes = unsafe { std::slice::from_raw_parts(out.data, out.length as usize) };
                String::from_utf8_lossy(bytes).into_owned()
            } else {
                String::new()
            };
            unsafe { unbound_android_free_buffer(out) };
            (rc, text)
        };

        let (rc, body) = call_rpc("display-info", "{}");
        assert_eq!(rc, 0, "display-info failed: {body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["available"], true);
        assert_eq!(v["version"], ver);
        assert_eq!(v["name"], "Android Display");
        assert_eq!(v["width"], 1440);
        assert_eq!(v["height"], 3120);
        assert_eq!(v["dpi"], 560.0);
        assert_eq!(v["workArea"], serde_json::json!([0, 52, 1440, 2964]));

        let (rc_same, body_same) = call_rpc("display-info", &format!(r#"{{"since":{ver}}}"#));
        assert_eq!(rc_same, 0);
        let same: serde_json::Value = serde_json::from_str(&body_same).unwrap();
        assert_eq!(same["version"], ver);
        assert_eq!(same["unchanged"], true);

        // Resizing bumps version and invalidates the cached display-info answer.
        set_android_display_size(3120, 1440);
        let ver2 = unbound_android_display_metrics_version();
        assert_ne!(ver2, ver);
        let (rc2, body2) = call_rpc("display-info", &format!(r#"{{"since":{ver}}}"#));
        assert_eq!(rc2, 0);
        let v2: serde_json::Value = serde_json::from_str(&body2).unwrap();
        assert_eq!(v2["version"], ver2);
        assert_eq!(v2["available"], true);
        assert_eq!(v2["width"], 3120);
        assert_eq!(v2["height"], 1440);

        // gpu-info RPC: unavailable before adapter attaches, populated afterward.
        crate::unified_render::set_gpu_identity(None);
        let (rc_none, body_none) = call_rpc("gpu-info", "{}");
        assert_eq!(rc_none, 0);
        let none_json: serde_json::Value = serde_json::from_str(&body_none).unwrap();
        assert_eq!(none_json["available"], false);

        assert_eq!(crate::unified_render::gpu_vendor_name(0x5143), "Qualcomm");
        assert_eq!(crate::unified_render::gpu_vendor_name(0x13B5), "ARM");
        assert_eq!(crate::unified_render::gpu_vendor_name(0x9999), "0x9999");

        crate::unified_render::set_gpu_identity(Some(AndroidGpuIdentity {
            device_type: "Vulkan",
            name: "Adreno (TM) 750".to_string(),
            vendor: crate::unified_render::gpu_vendor_name(0x5143),
            version: "Vulkan 1.3.268".to_string(),
            vendor_id: 0x5143,
            device_id: 0x4305,
            memory_mb: 4096,
        }));
        let (rc_gpu, body_gpu) = call_rpc("gpu-info", "{}");
        assert_eq!(rc_gpu, 0);
        let gpu_json: serde_json::Value = serde_json::from_str(&body_gpu).unwrap();
        assert_eq!(gpu_json["available"], true);
        assert_eq!(gpu_json["name"], "Adreno (TM) 750");
        assert_eq!(gpu_json["vendor"], "Qualcomm");
        assert_eq!(gpu_json["version"], "Vulkan 1.3.268");
        assert_eq!(gpu_json["vendorId"], 0x5143);
        assert_eq!(gpu_json["deviceId"], 0x4305);
        assert_eq!(gpu_json["memoryMb"], 4096);
        crate::unified_render::set_gpu_identity(None);
    }

    #[test]
    fn merge_mono_debug_option_appends_without_duplicating() {
        assert_eq!(
            merge_mono_debug_option(None, "explicit-null-checks"),
            "explicit-null-checks"
        );
        assert_eq!(
            merge_mono_debug_option(Some(""), "explicit-null-checks"),
            "explicit-null-checks"
        );
        assert_eq!(
            merge_mono_debug_option(Some("casts, mdb-optimizations"), "explicit-null-checks"),
            "casts,mdb-optimizations,explicit-null-checks"
        );
        assert_eq!(
            merge_mono_debug_option(
                Some("casts, explicit-null-checks , gdb"),
                "explicit-null-checks"
            ),
            "casts,explicit-null-checks,gdb"
        );
    }

    #[cfg(unix)]
    #[test]
    fn coreclr_signal_guard_restores_preempted_handler_and_skips_default() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static MOCK_TAG: AtomicUsize = AtomicUsize::new(0);

        #[inline(never)]
        extern "C" fn mock_coreclr_handler(
            _sig: libc::c_int,
            _info: *mut libc::siginfo_t,
            _ctx: *mut libc::c_void,
        ) {
            MOCK_TAG.fetch_add(1, Ordering::SeqCst);
        }
        #[inline(never)]
        extern "C" fn mock_sdk_handler(
            _sig: libc::c_int,
            _info: *mut libc::siginfo_t,
            _ctx: *mut libc::c_void,
        ) {
            MOCK_TAG.fetch_add(2, Ordering::SeqCst);
        }
        assert_eq!(std::hint::black_box(MOCK_TAG.load(Ordering::SeqCst)), 0);
        assert_ne!(
            mock_coreclr_handler as *const () as usize,
            mock_sdk_handler as *const () as usize
        );

        struct RestoreSig(libc::c_int, libc::sigaction);
        impl Drop for RestoreSig {
            fn drop(&mut self) {
                unsafe {
                    libc::sigaction(self.0, &self.1, std::ptr::null_mut());
                }
            }
        }

        let mut prev_usr1: libc::sigaction = unsafe { std::mem::zeroed() };
        let mut prev_usr2: libc::sigaction = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGUSR1, std::ptr::null(), &mut prev_usr1) },
            0
        );
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGUSR2, std::ptr::null(), &mut prev_usr2) },
            0
        );
        let _restore1 = RestoreSig(libc::SIGUSR1, prev_usr1);
        let _restore2 = RestoreSig(libc::SIGUSR2, prev_usr2);

        // Install mock CoreCLR handler on SIGUSR1 and explicit SIG_DFL on SIGUSR2 (control).
        let mut coreclr_act: libc::sigaction = unsafe { std::mem::zeroed() };
        coreclr_act.sa_flags = libc::SA_SIGINFO;
        coreclr_act.sa_sigaction = mock_coreclr_handler as *const () as usize;
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGUSR1, &coreclr_act, std::ptr::null_mut()) },
            0
        );
        let mut dfl_act: libc::sigaction = unsafe { std::mem::zeroed() };
        dfl_act.sa_sigaction = libc::SIG_DFL;
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGUSR2, &dfl_act, std::ptr::null_mut()) },
            0
        );

        let mut guard = CoreClrSignalGuard::capture_for([
            (libc::SIGUSR1, "SIGUSR1"),
            (libc::SIGUSR2, "SIGUSR2"),
        ]);
        assert_eq!(guard.active_count(), 1);
        assert_eq!(
            guard.handler_addr(libc::SIGUSR1),
            Some(mock_coreclr_handler as *const () as usize)
        );
        assert_eq!(guard.handler_addr(libc::SIGUSR2), None);

        // Unpreempted: no restore and no callback.
        let mut logged = Vec::new();
        assert_eq!(
            guard.restore_if_preempted(|n, p, r| logged.push((n, p, r))),
            0
        );
        assert!(logged.is_empty());

        // Simulate a native crash SDK overwriting SIGUSR1 and SIGUSR2.
        let mut sdk_act: libc::sigaction = unsafe { std::mem::zeroed() };
        sdk_act.sa_flags = libc::SA_SIGINFO;
        sdk_act.sa_sigaction = mock_sdk_handler as *const () as usize;
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGUSR1, &sdk_act, std::ptr::null_mut()) },
            0
        );
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGUSR2, &sdk_act, std::ptr::null_mut()) },
            0
        );

        assert_eq!(
            guard.restore_if_preempted(|n, p, r| logged.push((n, p, r))),
            1
        );
        assert_eq!(logged.len(), 1);
        assert_eq!(
            logged[0],
            (
                "SIGUSR1",
                mock_sdk_handler as *const () as usize,
                mock_coreclr_handler as *const () as usize,
            )
        );

        // SIGUSR1 is restored to CoreCLR; SIGUSR2 control remains untouched at SDK handler.
        let mut after1: libc::sigaction = unsafe { std::mem::zeroed() };
        let mut after2: libc::sigaction = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGUSR1, std::ptr::null(), &mut after1) },
            0
        );
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGUSR2, std::ptr::null(), &mut after2) },
            0
        );
        assert_eq!(
            after1.sa_sigaction,
            mock_coreclr_handler as *const () as usize
        );
        assert_eq!(after2.sa_sigaction, mock_sdk_handler as *const () as usize);

        // Re-preemption by the same SDK restores again without duplicating the callback.
        assert_eq!(
            unsafe { libc::sigaction(libc::SIGUSR1, &sdk_act, std::ptr::null_mut()) },
            0
        );
        assert_eq!(
            guard.restore_if_preempted(|n, p, r| logged.push((n, p, r))),
            1
        );
        assert_eq!(logged.len(), 1);

        // Read-only capture of the default CoreCLR signal set succeeds without mutating handlers.
        let default_guard = CoreClrSignalGuard::capture_default();
        assert!(default_guard.active_count() <= CORECLR_MANAGED_SIGNALS.len());
    }

    #[test]
    fn compat_features_for_version_matches_release_profile() {
        let f6000 = compat_features_for_version("6000.0.71f1");
        assert!(f6000.contains(&"ImplicitUguiReferences"));
        assert!(f6000.contains(&"RigidbodyLinearVelocity"));
        assert!(f6000.contains(&"UguiContainsTextMeshPro"));

        let f2019_1 = compat_features_for_version("2019.1.0f1");
        assert!(!f2019_1.contains(&"ImplicitUguiReferences"));
        assert!(!f2019_1.contains(&"RigidbodyLinearVelocity"));

        let f2022 = compat_features_for_version("2022.3.20f1");
        assert!(f2022.contains(&"ImplicitUguiReferences"));
        assert!(!f2022.contains(&"RigidbodyLinearVelocity"));

        // Unparseable version falls back to the measured 6000.0 profile rather than empty.
        let fallback = compat_features_for_version("not-a-version");
        assert!(fallback.contains(&"ImplicitUguiReferences"));
    }

    #[test]
    fn upfront_extraction_policy_defers_assets_and_bundles() {
        assert!(should_extract_asset_upfront(
            "ProjectSettings/GraphicsSettings.asset"
        ));
        assert!(should_extract_asset_upfront(
            "assets/Assets/StreamingAssets/aa/settings.json"
        ));
        assert!(should_extract_asset_upfront(
            "assets/Assets/StreamingAssets/aa/catalog.json"
        ));
        assert!(should_extract_asset_upfront(
            "assets/Assets/StreamingAssets/Audio/Init.bnk"
        ));
        assert!(!should_extract_asset_upfront(
            "assets/Assets/StreamingAssets/aa/Android/core.bundle"
        ));
        assert!(!should_extract_asset_upfront(
            "assets/Assets/Textures/Hero.png.utex"
        ));
        assert!(!should_extract_asset_upfront(
            "assets/Assets/Models/Tree.fbx.umesh"
        ));
        assert!(!should_extract_asset_upfront(
            "assets/Assets/Prefabs/Player.prefab"
        ));
    }

    #[test]
    fn register_extracted_assets_uses_precomputed_file_id_and_shader_name_without_disk_io() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use crate::asset_pack::PackedAssetEntry;
        let missing_dir = std::env::temp_dir().join("unbound_android_nonexistent_test_dir");
        let manifest = AndroidPackManifest {
            asset_index: vec![
                PackedAssetEntry {
                    guid: "11111111111111111111111111111111".into(),
                    unity_path: "Assets/Data/Settings.asset".into(),
                    pack_path: "assets/Assets/Data/Settings.asset".into(),
                    kind: "yaml".into(),
                    main_file_id: 11400000,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                PackedAssetEntry {
                    guid: "22222222222222222222222222222222".into(),
                    unity_path: "Packages/com.unity.render-pipelines.universal/Shaders/PostProcessing/Bloom.shader".into(),
                    pack_path: "assets/Packages/com.unity.render-pipelines.universal/Shaders/PostProcessing/Bloom.shader".into(),
                    kind: "shader".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: Some("Hidden/Universal Render Pipeline/Bloom".into()),
                    texture: None,
                    audio: None,
                },
            ],
            ..AndroidPackManifest::default()
        };
        register_extracted_assets(missing_dir, &manifest);
        let (main_file_id, bloom_guid) = {
            let table = extracted_assets().lock().unwrap_or_else(|e| e.into_inner());
            (
                table
                    .by_guid
                    .get("11111111111111111111111111111111")
                    .map(|a| a.main_file_id),
                table
                    .shaders_by_name
                    .as_ref()
                    .and_then(|m| m.get("Hidden/Universal Render Pipeline/Bloom"))
                    .cloned(),
            )
        };
        assert_eq!(main_file_id, Some(11400000));
        assert_eq!(
            bloom_guid.as_deref(),
            Some("22222222222222222222222222222222")
        );
    }

    #[test]
    fn texture_decode_blocks_decodes_etc2_rgba8_and_rejects_unsupported_flags() {
        let blocks = vec![0u8; 8];
        let mut out = NativeBuffer::empty();
        // Unity TextureFormat.ETC2_RGB = 45.
        let rc = unsafe {
            unbound_android_texture_decode_blocks(
                45,
                4,
                4,
                0,
                blocks.as_ptr(),
                blocks.len() as i64,
                &mut out,
            )
        };
        assert_eq!(rc, 0, "expected ETC2_RGB 4x4 decode to succeed");
        assert_eq!(out.length, 4 * 4 * 4);
        unsafe { unbound_android_free_buffer(out) };

        // eac16 (flags = 2) on EAC_R (format 41) decodes normalized RGBA f32 (16 bytes/texel).
        let eac_r = [128u8, 13, 255, 255, 255, 255, 255, 255];
        let mut eac_out = NativeBuffer::empty();
        let rc_eac = unsafe {
            unbound_android_texture_decode_blocks(
                41,
                4,
                4,
                2,
                eac_r.as_ptr(),
                eac_r.len() as i64,
                &mut eac_out,
            )
        };
        assert_eq!(rc_eac, 0, "expected EAC_R eac16 4x4 decode to succeed");
        assert_eq!(eac_out.length, 4 * 4 * 16);
        let first_r = unsafe {
            let bytes = std::slice::from_raw_parts(eac_out.data, 4);
            f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        };
        assert!((first_r - 33200.0 / 65535.0).abs() < 1e-6);
        unsafe { unbound_android_free_buffer(eac_out) };

        // Float flag (flags = 1) succeeds on HDR formats (e.g. ASTC_HDR_4x4 = 66) and fails
        // loudly on non-HDR LDR formats (e.g. ETC2_RGB = 45).
        let mut astc_hdr = [0u8; 16];
        astc_hdr[0] = 0xFC;
        astc_hdr[1] = 0xFF;
        astc_hdr[2..8].fill(0xFF);
        for (i, v) in [3.5f32, 1.25, 0.5, 1.0].iter().enumerate() {
            astc_hdr[8 + i * 2..10 + i * 2]
                .copy_from_slice(&unbound_bundle::utex::f32_to_f16(*v).to_le_bytes());
        }
        let mut hdr_out = NativeBuffer::empty();
        let rc_hdr = unsafe {
            unbound_android_texture_decode_blocks(
                66,
                4,
                4,
                1,
                astc_hdr.as_ptr(),
                astc_hdr.len() as i64,
                &mut hdr_out,
            )
        };
        assert_eq!(rc_hdr, 0, "expected ASTC_HDR_4x4 float decode to succeed");
        assert_eq!(hdr_out.length, 4 * 4 * 16);
        let hdr_r = unsafe {
            let bytes = std::slice::from_raw_parts(hdr_out.data, 4);
            f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        };
        assert!((hdr_r - 3.5).abs() < 1e-3);
        unsafe { unbound_android_free_buffer(hdr_out) };

        let mut err_ldr = NativeBuffer::empty();
        let rc_ldr = unsafe {
            unbound_android_texture_decode_blocks(
                45,
                4,
                4,
                1,
                blocks.as_ptr(),
                blocks.len() as i64,
                &mut err_ldr,
            )
        };
        assert_ne!(rc_ldr, 0);
        let ldr_msg = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(
                err_ldr.data,
                err_ldr.length as usize,
            ))
            .into_owned()
        };
        assert!(
            ldr_msg.contains("unsupported HDR block format"),
            "msg={ldr_msg}"
        );
        unsafe { unbound_android_free_buffer(err_ldr) };

        // Unknown flags (flags = 4) must still fail loudly.
        let mut err_out = NativeBuffer::empty();
        let rc_flags = unsafe {
            unbound_android_texture_decode_blocks(
                45,
                4,
                4,
                4,
                blocks.as_ptr(),
                blocks.len() as i64,
                &mut err_out,
            )
        };
        assert_ne!(rc_flags, 0);
        let err_msg = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(
                err_out.data,
                err_out.length as usize,
            ))
            .into_owned()
        };
        assert!(
            err_msg.contains("block texture decode flags"),
            "msg={err_msg}"
        );
        unsafe { unbound_android_free_buffer(err_out) };
    }

    #[test]
    fn load_documents_reads_prebaked_udoc_directly() {
        let dir =
            std::env::temp_dir().join(format!("unbound_android_udoc_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let yaml_path = dir.join("Sample.asset");
        std::fs::write(
            &yaml_path,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Sample\n",
        )
        .unwrap();
        let docs = unbound_scene::read_documents(&yaml_path).unwrap();
        let udoc_bytes = unbound_scene::encode_documents(&docs);
        let udoc_path = dir.join("Sample.asset.udoc");
        std::fs::write(&udoc_path, &udoc_bytes).unwrap();

        let path_str = udoc_path.to_string_lossy().into_owned();
        let mut out = NativeBuffer::empty();
        let rc = unsafe {
            unbound_android_load_documents(path_str.as_ptr(), path_str.len() as i32, &mut out)
        };
        assert_eq!(rc, 0, "expected udoc load to succeed");
        let got = unsafe { std::slice::from_raw_parts(out.data, out.length as usize) };
        assert_eq!(got, udoc_bytes.as_slice());
        unsafe { unbound_android_free_buffer(out) };

        // LZ4-compressed UDZ1 .udoc must also decompress transparently back to UYB2.
        let mut big_uyb2 = udoc_bytes.clone();
        for _ in 0..32 {
            big_uyb2.extend_from_slice(b"Transform\0m_LocalPosition\0m_LocalRotation\0");
        }
        let compressed_udoc = unbound_bundle::udoc::encode(&big_uyb2).unwrap();
        assert_eq!(&compressed_udoc[..4], unbound_bundle::udoc::UDOC_LZ4_MAGIC);
        let comp_path = dir.join("Compressed.asset.udoc");
        std::fs::write(&comp_path, &compressed_udoc).unwrap();
        let comp_str = comp_path.to_string_lossy().into_owned();
        let mut comp_out = NativeBuffer::empty();
        let comp_rc = unsafe {
            unbound_android_load_documents(comp_str.as_ptr(), comp_str.len() as i32, &mut comp_out)
        };
        assert_eq!(comp_rc, 0, "expected compressed UDZ1 udoc load to succeed");
        let comp_got =
            unsafe { std::slice::from_raw_parts(comp_out.data, comp_out.length as usize) };
        assert_eq!(comp_got, big_uyb2.as_slice());
        unsafe { unbound_android_free_buffer(comp_out) };

        // Reject corrupt .udoc header cleanly.
        let bad_path = dir.join("Corrupt.asset.udoc");
        std::fs::write(&bad_path, b"NOPE1234").unwrap();
        let bad_str = bad_path.to_string_lossy().into_owned();
        let mut bad_out = NativeBuffer::empty();
        let bad_rc = unsafe {
            unbound_android_load_documents(bad_str.as_ptr(), bad_str.len() as i32, &mut bad_out)
        };
        assert_ne!(bad_rc, 0);
        unsafe { unbound_android_free_buffer(bad_out) };

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn call_binary_rejects_unknown_method_and_empty_bundle() {
        let mut out_json = NativeBuffer::empty();
        let mut out_blob = NativeBuffer::empty();
        let method = "unknown-op";
        let req = "{}";
        let rc = unsafe {
            unbound_android_call_binary(
                method.as_ptr(),
                method.len() as i32,
                req.as_ptr(),
                req.len() as i32,
                std::ptr::null(),
                0,
                &mut out_json,
                &mut out_blob,
            )
        };
        assert_ne!(rc, 0);
        let err_text = unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(
                out_json.data,
                out_json.length as usize,
            ))
            .into_owned()
        };
        assert!(err_text.contains("unsupported Android binary call"));
        unsafe {
            unbound_android_free_buffer(out_json);
            unbound_android_free_buffer(out_blob);
        }

        let mut out_json2 = NativeBuffer::empty();
        let mut out_blob2 = NativeBuffer::empty();
        let method2 = "bundle-open";
        let rc2 = unsafe {
            unbound_android_call_binary(
                method2.as_ptr(),
                method2.len() as i32,
                req.as_ptr(),
                req.len() as i32,
                std::ptr::null(),
                0,
                &mut out_json2,
                &mut out_blob2,
            )
        };
        assert_ne!(rc2, 0);
        unsafe {
            unbound_android_free_buffer(out_json2);
            unbound_android_free_buffer(out_blob2);
        }
    }

    #[test]
    fn android_call_binary_model_clip_curves_resolves_v6_umesh() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_clip_curves_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut umc1 = b"UMC1".to_vec();
        umc1.extend_from_slice(&1u32.to_le_bytes());
        umc1.push(3u8); // float curve
        umc1.extend_from_slice(&4u32.to_le_bytes());
        umc1.extend_from_slice(b"Body");
        umc1.extend_from_slice(&5u32.to_le_bytes());
        umc1.extend_from_slice(b"Blink");
        umc1.extend_from_slice(&137i32.to_le_bytes());
        umc1.extend_from_slice(&2u32.to_le_bytes());
        for f in [0.0f32, 0.0, 0.0, 100.0, 1.0, 100.0, 100.0, 0.0] {
            umc1.extend_from_slice(&f.to_le_bytes());
        }

        let umesh_bytes = unbound_bundle::umesh::encode_for_zip_archive_with_clips(
            919132149155446097,
            b"UYB2",
            &[],
            &[umc1.clone()],
        )
        .unwrap();
        let umesh_path = dir.join("char.fbx.umesh");
        std::fs::write(&umesh_path, &umesh_bytes).unwrap();

        let guid = "cccccccccccccccccccccccccccccccc";
        {
            let mut table = extracted_assets().lock().unwrap_or_else(|e| e.into_inner());
            table.by_guid.insert(
                guid.into(),
                Arc::new(IndexedAsset {
                    guid: guid.into(),
                    unity_path: "Assets/char.fbx".into(),
                    pack_path: "assets/Assets/char.fbx.umesh".into(),
                    local_file: umesh_path.clone(),
                    kind: "model".into(),
                    main_file_id: 919132149155446097,
                    main_name: None,
                    texture: None,
                    audio: None,
                }),
            );
        }

        let method = "model-clip-curves";
        let req = format!(r#"{{"guid":"{}","index":0}}"#, guid.to_ascii_uppercase());
        let mut out_json = NativeBuffer::empty();
        let mut out_blob = NativeBuffer::empty();
        let rc = unsafe {
            unbound_android_call_binary(
                method.as_ptr(),
                method.len() as i32,
                req.as_ptr(),
                req.len() as i32,
                std::ptr::null(),
                0,
                &mut out_json,
                &mut out_blob,
            )
        };
        assert_eq!(rc, 0);
        let got_blob =
            unsafe { std::slice::from_raw_parts(out_blob.data, out_blob.length as usize).to_vec() };
        assert_eq!(got_blob, umc1);
        unsafe {
            unbound_android_free_buffer(out_json);
            unbound_android_free_buffer(out_blob);
        }

        // Out-of-range clip index must fail cleanly.
        let req_bad = format!(r#"{{"guid":"{guid}","index":1}}"#);
        let mut err_json = NativeBuffer::empty();
        let mut err_blob = NativeBuffer::empty();
        let rc_bad = unsafe {
            unbound_android_call_binary(
                method.as_ptr(),
                method.len() as i32,
                req_bad.as_ptr(),
                req_bad.len() as i32,
                std::ptr::null(),
                0,
                &mut err_json,
                &mut err_blob,
            )
        };
        assert_ne!(rc_bad, 0);
        unsafe {
            unbound_android_free_buffer(err_json);
            unbound_android_free_buffer(err_blob);
        }

        {
            let mut table = extracted_assets().lock().unwrap_or_else(|e| e.into_inner());
            table.by_guid.remove(guid);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_umesh_json_to_owned_mesh_quantizes_colors_drops_short_channels_and_builds_submeshes() {
        fn b64_f32(vals: &[f32]) -> String {
            let mut bytes = Vec::with_capacity(vals.len() * 4);
            for v in vals {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            base64_encode(&bytes)
        }
        fn b64_u32(vals: &[u32]) -> String {
            let mut bytes = Vec::with_capacity(vals.len() * 4);
            for v in vals {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            base64_encode(&bytes)
        }

        let payload = serde_json::json!({
            "name": "TestMesh",
            "vertexCount": 3,
            "positions": b64_f32(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
            "normals": b64_f32(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]),
            // Intentionally short (2 verts instead of 3): must be dropped like model_mesh_owned.
            "tangents": b64_f32(&[1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0]),
            // Out-of-range and fractional colors: must clamp and UNorm8-quantize.
            "colors": b64_f32(&[-0.5, 0.5, 1.5, 1.0, 0.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0]),
            "uvs": [
                b64_f32(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0]),
                // Short UV1 (1 vert): must be dropped.
                b64_f32(&[0.5, 0.5]),
            ],
            "submeshes": [b64_u32(&[0, 1, 2]), b64_u32(&[2, 1, 0])],
        });
        let mesh =
            parse_umesh_payload_to_owned_mesh(&serde_json::to_vec(&payload).unwrap()).unwrap();
        assert_eq!(mesh.positions.len(), 3);
        assert_eq!(mesh.normals.len(), 3);
        assert!(
            mesh.tangents.is_empty(),
            "short tangent channel must be dropped"
        );
        assert_eq!(mesh.colors.len(), 3);
        assert_eq!(mesh.colors[0].x, 0.0);
        assert_eq!(mesh.colors[0].y, 128.0 / 255.0);
        assert_eq!(mesh.colors[0].z, 1.0);
        assert_eq!(mesh.uv[0].len(), 3);
        assert!(mesh.uv[1].is_empty(), "short UV1 channel must be dropped");
        assert_eq!(mesh.indices, vec![0, 1, 2, 2, 1, 0]);
        assert_eq!(mesh.submeshes.len(), 2);
        assert_eq!(mesh.submeshes[0].index_start, 0);
        assert_eq!(mesh.submeshes[0].index_count, 3);
        assert_eq!(mesh.submeshes[1].index_start, 3);
        assert_eq!(mesh.submeshes[1].index_count, 3);
    }

    #[test]
    fn load_input_axes_reads_project_input_manager_and_falls_back_to_profile() {
        let dir =
            std::env::temp_dir().join(format!("unbound_android_input_axes_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let settings = dir.join("ProjectSettings");
        std::fs::create_dir_all(&settings).unwrap();

        // Fallback when InputManager.asset is absent: profile defaults (18 Unity 6000.0 axes).
        let fallback = load_input_axes(&dir, "6000.0.71f1");
        assert!(
            fallback.len() >= 11,
            "expected default profile axes, got {}",
            fallback.len()
        );
        assert!(fallback.iter().any(|a| a.name == "Horizontal"));
        assert!(fallback.iter().any(|a| a.name == "Submit"));
        assert!(!fallback.iter().any(|a| a.name == "Tap"));

        // Project-specific InputManager.asset with custom buttons & duplicate axis names.
        let yaml = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!13 &1
InputManager:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Axes:
  - serializedVersion: 3
    m_Name: Tap
    negativeButton:
    positiveButton: space
    altNegativeButton:
    altPositiveButton: mouse 0
    gravity: 1000
    dead: 0.001
    sensitivity: 1000
    snap: 1
    invert: 0
    type: 0
    axis: 0
    joyNum: 0
  - serializedVersion: 3
    m_Name: Tap
    negativeButton:
    positiveButton: up
    altNegativeButton:
    altPositiveButton:
    gravity: 1000
    dead: 0.001
    sensitivity: 1000
    snap: 0
    invert: 1
    type: 0
    axis: 0
    joyNum: 0
  - serializedVersion: 3
    m_Name: Music
    negativeButton:
    positiveButton: m
    altNegativeButton:
    altPositiveButton:
    gravity: 1000
    dead: 0.001
    sensitivity: 1000
    snap: 0
    invert: 0
    type: 0
    axis: 0
    joyNum: 0
"#;
        std::fs::write(settings.join("InputManager.asset"), yaml).unwrap();
        let axes = load_input_axes(&dir, "6000.0.71f1");
        assert_eq!(axes.len(), 3);
        assert_eq!(axes[0].name, "Tap");
        assert_eq!(axes[0].positive, "space");
        assert_eq!(axes[0].alt_positive, "mouse 0");
        assert!(axes[0].snap);
        assert!(!axes[0].invert);
        assert_eq!(axes[1].name, "Tap");
        assert_eq!(axes[1].positive, "up");
        assert!(axes[1].invert);
        assert_eq!(axes[2].name, "Music");
        assert_eq!(axes[2].positive, "m");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn declared_shader_name_is_case_insensitive_with_boundary_check() {
        assert_eq!(
            declared_shader_name("Shader \"Custom/Lit\" {}"),
            Some("Custom/Lit")
        );
        assert_eq!(
            declared_shader_name("\u{feff}  shader \"Custom/Lower\" {}"),
            Some("Custom/Lower")
        );
        assert_eq!(
            declared_shader_name("SHADER\"Custom/Tight\" {}"),
            Some("Custom/Tight")
        );
        assert_eq!(declared_shader_name("ShaderGraph \"Not/AShader\" {}"), None);
        assert_eq!(declared_shader_name("shader \"\" {}"), None);
    }

    #[test]
    fn unknown_android_rpc_fails_explicitly_and_common_mobile_rpcs_work() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let call = |method: &str, req: &str| -> (i32, String) {
            let mut buf = NativeBuffer::empty();
            let rc = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut buf,
                )
            };
            let text = if buf.data.is_null() || buf.length <= 0 {
                String::new()
            } else {
                unsafe {
                    String::from_utf8_lossy(std::slice::from_raw_parts(
                        buf.data,
                        buf.length as usize,
                    ))
                    .into_owned()
                }
            };
            unsafe { unbound_android_free_buffer(buf) };
            (rc, text)
        };

        let (rc, err) = call("nonexistent-android-rpc", "{}");
        assert_eq!(rc, 1, "unknown RPC must return error status 1, got: {err}");
        assert!(err.contains("unsupported Android native RPC"), "err={err}");

        let (rc_set, _) = call("clipboard-set", r#"{"text":"android-clip"}"#);
        assert_eq!(rc_set, 0);
        let (rc_get, clip) = call("clipboard-get", "{}");
        assert_eq!(rc_get, 0);
        let clip_val: serde_json::Value = serde_json::from_str(&clip).unwrap();
        assert_eq!(clip_val["text"], "android-clip");

        let (rc_stats, stats_str) = call("memory-stats", "{}");
        assert_eq!(rc_stats, 0);
        let stats: serde_json::Value = serde_json::from_str(&stats_str).unwrap();
        assert!(stats["audioClips"].is_u64());
        assert!(stats["spriteTextures"].is_u64());

        let (rc_decl, decl_str) = call("compute-declarations", r#"{"file":"Assets/Test.compute"}"#);
        assert_eq!(rc_decl, 0);
        let decl: serde_json::Value = serde_json::from_str(&decl_str).unwrap();
        assert!(decl.get("found").is_some());
    }

    #[test]
    fn binary_boot_config_and_start_player_wire_encoding() {
        use crate::asset_pack::{
            PackedAssemblyEntry, PackedPluginScript, PackedPreloadedAsset,
            PackedRuntimeInitializer, PackedSceneEntry, PackedScriptEntry, PackedSortingLayer,
        };
        let mut manifest = AndroidPackManifest {
            format_version: 5,
            build_id: "b1".into(),
            product_name: "TestApp".into(),
            company_name: "TestCo".into(),
            cloud_project_id: "264da68f-1111-2222-3333-444455556666".into(),
            package_name: "com.test.app".into(),
            version_name: "1.2.3".into(),
            unity_version: "6000.0.71f1".into(),
            scenes: vec![PackedSceneEntry {
                build_index: 0,
                unity_path: "Assets/Main.unity".into(),
                pack_path: "scenes/0.unity".into(),
            }],
            game_assemblies: vec![PackedAssemblyEntry {
                name: "TestPlugin".into(),
                pack_path: "game/TestPlugin.dll".into(),
                plugin_guid: Some("0123456789abcdef0123456789abcdef".into()),
                scripts: vec![PackedScriptEntry {
                    file_name: "Foo".into(),
                    class_name: Some("Foo".into()),
                    guid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                    namespace: Some("Game.Core".into()),
                    execution_order: -50,
                }],
                identity_name: Some("TestPlugin".into()),
                identity_version: Some("2.0.0.0".into()),
                is_reference_assembly: false,
                has_prebaked_plugin_scripts: true,
                plugin_scripts: vec![PackedPluginScript {
                    file_id: 11500042,
                    type_full_name: "Game.Core.PluginMono".into(),
                    is_script_class: true,
                    is_plugin_asset: true,
                    is_nested: false,
                }],
            }],
            preloaded_assets: vec![PackedPreloadedAsset {
                guid: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                file_id: 11400000,
            }],
            tags: vec!["Untagged".into()],
            layers: vec!["Default".into()],
            sorting_layers: vec![PackedSortingLayer {
                name: "Default".into(),
                id: 0,
                locked: false,
            }],
            has_runtime_initializer_manifest: true,
            runtime_initializers: vec![PackedRuntimeInitializer {
                assembly_name: "TestPlugin".into(),
                type_full_name: "Game.Core.Bootstrap".into(),
                method_name: "Init".into(),
            }],
            active_input_handler: 2,
            ..AndroidPackManifest::default()
        };
        manifest
            .shader_headers
            .insert("Custom/Unlit".into(), "Shader \"Custom/Unlit\" {}".into());
        manifest.shader_defines = vec![
            "SHADER_API_MOBILE".into(),
            "UNITY_NO_DXT5nm".into(),
            "UNITY_NO_SCREENSPACE_SHADOWS".into(),
        ];

        let builtins = serde_json::json!({
            "extra": {
                "10754": { "class": 21, "name": "Sprites-Default", "path": "Sprites-Default.mat" }
            }
        });
        let axes = vec![BootInputAxisJson {
            name: "Horizontal".into(),
            negative: "left".into(),
            positive: "right".into(),
            alt_negative: "a".into(),
            alt_positive: "d".into(),
            gravity: 3.0,
            dead: 0.001,
            sensitivity: 3.0,
            snap: true,
            invert: false,
            kind: 0,
            axis: 0,
            joy_num: 0,
        }];
        let persistent_dir =
            std::path::Path::new("/storage/emulated/0/Android/data/com.test.app/files");
        let bytes = encode_boot_config_binary(
            std::path::Path::new("/data/unbound"),
            persistent_dir,
            std::path::Path::new("/data/unbound/managed"),
            std::path::Path::new("/data/unbound/facades"),
            &manifest,
            "Android OS 15",
            "TestDevice",
            3922,
            "en-US",
            3187,
            &builtins,
            &["ImplicitUguiReferences"],
            &axes,
        );
        assert_eq!(&bytes[..4], BOOT_CONFIG_MAGIC);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            BOOT_CONFIG_VERSION
        );
        // Verify pre-baked runtime initializer & plugin script names made it into the binary stream.
        let as_lossy = String::from_utf8_lossy(&bytes);
        assert!(as_lossy.contains("Game.Core.PluginMono"));
        assert!(as_lossy.contains("Game.Core.Bootstrap"));
        assert!(as_lossy.contains("Sprites-Default"));
        assert!(as_lossy.contains("UNITY_NO_SCREENSPACE_SHADOWS"));
        let cloud_id = b"264da68f-1111-2222-3333-444455556666";
        let locale = b"en-US";
        // Trailing fields in v9: active_input_handler (4) + cloud_id (4+len) + mem (4)
        // + locale (4+len) + freq (4) + asset_index count (4, 0 entries) + persistent_dir (4+len).
        let persistent_bytes = persistent_dir.to_string_lossy().into_owned().into_bytes();
        let tail_start = bytes.len()
            - persistent_bytes.len()
            - 4
            - 4
            - 4
            - locale.len()
            - 4
            - 4
            - cloud_id.len()
            - 4
            - 4;
        assert_eq!(
            i32::from_le_bytes(bytes[tail_start..tail_start + 4].try_into().unwrap()),
            2
        );
        let cloud_len_off = tail_start + 4;
        assert_eq!(
            u32::from_le_bytes(bytes[cloud_len_off..cloud_len_off + 4].try_into().unwrap())
                as usize,
            cloud_id.len()
        );
        assert_eq!(
            &bytes[cloud_len_off + 4..cloud_len_off + 4 + cloud_id.len()],
            cloud_id
        );
        let mem_off = cloud_len_off + 4 + cloud_id.len();
        assert_eq!(
            i32::from_le_bytes(bytes[mem_off..mem_off + 4].try_into().unwrap()),
            3922
        );
        let locale_len_off = mem_off + 4;
        assert_eq!(
            u32::from_le_bytes(
                bytes[locale_len_off..locale_len_off + 4]
                    .try_into()
                    .unwrap()
            ) as usize,
            locale.len()
        );
        assert_eq!(
            &bytes[locale_len_off + 4..locale_len_off + 4 + locale.len()],
            locale
        );
        let freq_off = locale_len_off + 4 + locale.len();
        assert_eq!(
            i32::from_le_bytes(bytes[freq_off..freq_off + 4].try_into().unwrap()),
            3187
        );
        let asset_idx_off = freq_off + 4;
        assert_eq!(
            u32::from_le_bytes(bytes[asset_idx_off..asset_idx_off + 4].try_into().unwrap()),
            0
        );
        let persistent_len_off = asset_idx_off + 4;
        assert_eq!(
            u32::from_le_bytes(
                bytes[persistent_len_off..persistent_len_off + 4]
                    .try_into()
                    .unwrap()
            ) as usize,
            persistent_bytes.len()
        );
        assert_eq!(
            &bytes[persistent_len_off + 4..persistent_len_off + 4 + persistent_bytes.len()],
            persistent_bytes.as_slice()
        );
        assert_eq!(persistent_len_off + 4 + persistent_bytes.len(), bytes.len());

        let gpu = AndroidGpuIdentity {
            device_type: "Vulkan",
            name: "TestGPU".into(),
            vendor: "Qualcomm".into(),
            version: "1.3".into(),
            vendor_id: 0x5143,
            device_id: 42,
            memory_mb: 2048,
        };
        let start_bytes = encode_start_player_config_binary(&gpu, 1080, 2400);
        assert_eq!(&start_bytes[..4], START_PLAYER_MAGIC);
        assert_eq!(
            u32::from_le_bytes(start_bytes[4..8].try_into().unwrap()),
            START_PLAYER_VERSION
        );
        assert!(String::from_utf8_lossy(&start_bytes).contains("TestGPU"));
    }

    #[test]
    fn resolve_android_persistent_data_dir_prefers_external_then_internal_then_data_dir() {
        let data_dir = std::path::Path::new("/data/user/0/com.example.App/files/unbound");
        assert_eq!(
            resolve_android_persistent_data_dir(
                Some(PathBuf::from(
                    "/storage/emulated/0/Android/data/com.example.App/files"
                )),
                Some(PathBuf::from("/data/user/0/com.example.App/files")),
                data_dir,
            ),
            PathBuf::from("/storage/emulated/0/Android/data/com.example.App/files")
        );
        assert_eq!(
            resolve_android_persistent_data_dir(
                None,
                Some(PathBuf::from("/data/user/0/com.example.App/files")),
                data_dir,
            ),
            PathBuf::from("/data/user/0/com.example.App/files")
        );
        assert_eq!(
            resolve_android_persistent_data_dir(Some(PathBuf::new()), None, data_dir),
            data_dir.join("persistent")
        );
    }

    #[test]
    fn resolve_android_locale_tag_prefers_jni_and_falls_back_to_system_properties() {
        assert_eq!(
            resolve_android_locale_tag("zh-Hans-CN", "en-US", "fr-FR", "de", "DE", "ja", "JP"),
            "zh-Hans-CN"
        );
        assert_eq!(
            resolve_android_locale_tag("und", "ru-RU", "en-US", "de", "DE", "ja", "JP"),
            "ru-RU"
        );
        assert_eq!(
            resolve_android_locale_tag("", "", "en-US", "de", "DE", "ja", "JP"),
            "en-US"
        );
        assert_eq!(
            resolve_android_locale_tag("", "", "", "pt", "BR", "ja", "JP"),
            "pt-BR"
        );
        assert_eq!(
            resolve_android_locale_tag("", "", "", "", "", "ja", "JP"),
            "ja-JP"
        );
        assert_eq!(resolve_android_locale_tag("", "", "", "", "", "", ""), "");
    }

    #[test]
    fn parse_cpufreq_khz_and_proc_cpuinfo_handle_big_little_and_malformed_inputs() {
        assert_eq!(parse_cpufreq_khz_to_mhz("1804800\n"), Some(1804));
        assert_eq!(parse_cpufreq_khz_to_mhz("  3187200  "), Some(3187));
        assert_eq!(parse_cpufreq_khz_to_mhz("1000"), Some(1));
        assert_eq!(parse_cpufreq_khz_to_mhz("999"), None);
        assert_eq!(parse_cpufreq_khz_to_mhz("0"), None);
        assert_eq!(parse_cpufreq_khz_to_mhz("-2400000"), None);
        assert_eq!(parse_cpufreq_khz_to_mhz("not-a-number"), None);
        assert_eq!(parse_cpufreq_khz_to_mhz(""), None);
        assert_eq!(parse_cpufreq_khz_to_mhz("9999999999999999"), Some(i32::MAX));

        let x86_cpuinfo = "\
processor\t: 0
model name\t: Emulator Virtual CPU
cpu MHz\t\t: 2100.500
bogomips\t: 4200.00

processor\t: 1
cpu MHz\t\t: 2850.750
bogomips\t: 4200.00
";
        assert_eq!(parse_proc_cpuinfo_freq_mhz(x86_cpuinfo), 2850);

        let arm64_emulator_cpuinfo = "\
processor\t: 0
BogoMIPS\t: 48.00
Features\t: fp asimd
CPU architecture: 8

processor\t: 1
BogoMIPS\t: 125.50
";
        assert_eq!(parse_proc_cpuinfo_freq_mhz(arm64_emulator_cpuinfo), 125);

        let malformed_cpuinfo = "\
cpu MHz : NaN
cpu MHz : inf
cpu MHz : -100
cpu MHz : 0.5
BogoMIPS : garbage
no colon here
";
        assert_eq!(parse_proc_cpuinfo_freq_mhz(malformed_cpuinfo), 0);
        assert_eq!(parse_proc_cpuinfo_freq_mhz(""), 0);
    }

    #[test]
    fn read_cpu_max_frequency_mhz_handles_big_little_policy_and_cpuinfo_fallbacks() {
        let base = std::env::temp_dir().join(format!(
            "unbound_cpufreq_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&base);

        // 1. big.LITTLE cluster: cpu0..cpu3 (1804.8 MHz), cpu4..cpu6 (2419.2 MHz), cpu7 (3187.2 MHz)
        let big_little = base.join("big_little");
        for (idx, khz) in [(0, "1804800\n"), (4, "2419200\n"), (7, "3187200\n")] {
            let dir = big_little.join(format!("cpu{idx}/cpufreq"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("cpuinfo_max_freq"), khz).unwrap();
        }
        // Non-numeric cpu* directories (e.g. cpuidle) must be ignored.
        std::fs::create_dir_all(big_little.join("cpuidle/cpufreq")).unwrap();
        std::fs::write(
            big_little.join("cpuidle/cpufreq/cpuinfo_max_freq"),
            "9999000\n",
        )
        .unwrap();
        let cpuinfo_file = base.join("cpuinfo_x86");
        std::fs::write(&cpuinfo_file, "cpu MHz\t: 1500.0\n").unwrap();
        assert_eq!(
            read_cpu_max_frequency_mhz_from_paths(&big_little, &cpuinfo_file),
            3187
        );

        // 2. cpu0 lacks cpufreq, cpu2 only exposes scaling_max_freq -> reads cpu2 scaling_max_freq
        let partial = base.join("partial");
        std::fs::create_dir_all(partial.join("cpu0")).unwrap();
        std::fs::create_dir_all(partial.join("cpu2/cpufreq")).unwrap();
        std::fs::write(partial.join("cpu2/cpufreq/scaling_max_freq"), "2208000\n").unwrap();
        assert_eq!(
            read_cpu_max_frequency_mhz_from_paths(&partial, &cpuinfo_file),
            2208
        );

        // 3. Policy-only layout (`cpufreq/policy0`, `cpufreq/policy4`)
        let policy_only = base.join("policy_only");
        std::fs::create_dir_all(policy_only.join("cpufreq/policy0")).unwrap();
        std::fs::create_dir_all(policy_only.join("cpufreq/policy4")).unwrap();
        std::fs::write(
            policy_only.join("cpufreq/policy0/cpuinfo_max_freq"),
            "1800000\n",
        )
        .unwrap();
        std::fs::write(
            policy_only.join("cpufreq/policy4/scaling_max_freq"),
            "2600000\n",
        )
        .unwrap();
        assert_eq!(
            read_cpu_max_frequency_mhz_from_paths(&policy_only, &cpuinfo_file),
            2600
        );

        // 3b. Partially-offline big.LITTLE cluster: online cpu0 is 1800 MHz, offline big cluster
        // still exposes cpufreq/policy4 at 3100 MHz -> max across both wins.
        let hybrid = base.join("hybrid_policy");
        std::fs::create_dir_all(hybrid.join("cpu0/cpufreq")).unwrap();
        std::fs::create_dir_all(hybrid.join("cpufreq/policy4")).unwrap();
        std::fs::write(hybrid.join("cpu0/cpufreq/cpuinfo_max_freq"), "1800000\n").unwrap();
        std::fs::write(hybrid.join("cpufreq/policy4/cpuinfo_max_freq"), "3100000\n").unwrap();
        assert_eq!(
            read_cpu_max_frequency_mhz_from_paths(&hybrid, &cpuinfo_file),
            3100
        );

        // 4. Emulator without cpufreq sysfs -> falls back to /proc/cpuinfo `cpu MHz`
        let empty_sys = base.join("empty_sys");
        std::fs::create_dir_all(&empty_sys).unwrap();
        assert_eq!(
            read_cpu_max_frequency_mhz_from_paths(&empty_sys, &cpuinfo_file),
            1500
        );

        // 5. ARM64 emulator without cpufreq or `cpu MHz` -> falls back to `BogoMIPS`
        let cpuinfo_arm = base.join("cpuinfo_arm");
        std::fs::write(&cpuinfo_arm, "processor\t: 0\nBogoMIPS\t: 48.00\n").unwrap();
        assert_eq!(
            read_cpu_max_frequency_mhz_from_paths(&empty_sys, &cpuinfo_arm),
            48
        );

        // 6. Missing paths -> returns 0 cleanly
        assert_eq!(
            read_cpu_max_frequency_mhz_from_paths(
                &base.join("nonexistent_sys"),
                &base.join("nonexistent_cpuinfo")
            ),
            0
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn upfront_bcl_filter_and_lazy_dll_registry() {
        assert!(is_upfront_managed_dll("managed/System.Private.CoreLib.dll"));
        assert!(is_upfront_managed_dll("managed/UnityEngine.CoreModule.dll"));
        assert!(is_upfront_managed_dll("managed/Unbound.AndroidHost.dll"));
        assert!(is_upfront_managed_dll("managed/Unbound.StandaloneHost.dll"));
        assert!(is_upfront_managed_dll("managed/System.Runtime.dll"));
        // Large cold BCL assemblies stay deferred until first reference.
        assert!(!is_upfront_managed_dll("managed/System.Private.Xml.dll"));
        assert!(!is_upfront_managed_dll("managed/System.Data.Common.dll"));
        assert!(!is_upfront_managed_dll(
            "managed/Microsoft.VisualBasic.Core.dll"
        ));
        assert!(!is_upfront_managed_dll("managed/System.Text.Json.dll"));

        let tmp =
            std::env::temp_dir().join(format!("unbound_lazy_dll_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("managed")).unwrap();
        std::fs::create_dir_all(tmp.join("facades")).unwrap();
        std::fs::write(tmp.join("managed/System.Private.Xml.dll"), b"XMLDLL").unwrap();
        std::fs::write(tmp.join("facades/UnityEngine.PhysicsModule.dll"), b"FACADE").unwrap();

        let manifest = AndroidPackManifest {
            managed_assemblies: vec!["managed/System.Private.Xml.dll".into()],
            managed_facades: vec!["facades/UnityEngine.PhysicsModule.dll".into()],
            ..AndroidPackManifest::default()
        };
        register_lazy_dll_tables(tmp.clone(), &manifest);

        let mut out = NativeBuffer::empty();
        let name = b"System.Private.Xml";
        let ok = unsafe {
            unbound_android_ensure_managed_dll(name.as_ptr(), name.len() as i32, &mut out)
        };
        assert_eq!(ok, 1);
        let path = unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(out.data, out.length as usize))
                .unwrap()
                .to_string()
        };
        unsafe { unbound_android_free_buffer(out) };
        assert!(path.ends_with("managed/System.Private.Xml.dll"));

        let mut f_out = NativeBuffer::empty();
        let fname = b"UnityEngine.PhysicsModule";
        let fok = unsafe {
            unbound_android_read_facade_dll(fname.as_ptr(), fname.len() as i32, &mut f_out)
        };
        assert_eq!(fok, 1);
        let fbytes =
            unsafe { std::slice::from_raw_parts(f_out.data, f_out.length as usize).to_vec() };
        unsafe { unbound_android_free_buffer(f_out) };
        assert_eq!(fbytes, b"FACADE");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn aliased_resources_asset_resolves_both_guids_without_duplicating_resources_load_all() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_alias_resources_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let asset_file = tmp.join("assets/Packages/com.unbound.sample/Resources/Settings.asset");
        std::fs::create_dir_all(asset_file.parent().unwrap()).unwrap();
        std::fs::write(&asset_file, "%YAML 1.1\n").unwrap();

        let primary = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string();
        let alias = "11111111111111111111111111111111".to_string();
        let unity_path = "Packages/com.unbound.sample/Resources/Settings.asset".to_string();
        let pack_path = "assets/Packages/com.unbound.sample/Resources/Settings.asset".to_string();

        let manifest = AndroidPackManifest {
            asset_index: vec![
                crate::asset_pack::PackedAssetEntry {
                    guid: primary.clone(),
                    unity_path: unity_path.clone(),
                    pack_path: pack_path.clone(),
                    kind: "yaml".into(),
                    main_file_id: 11400000,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                crate::asset_pack::PackedAssetEntry {
                    guid: alias.clone(),
                    unity_path: unity_path.clone(),
                    pack_path,
                    kind: "yaml".into(),
                    main_file_id: 11400000,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
            ],
            ..AndroidPackManifest::default()
        };

        register_extracted_assets(tmp.clone(), &manifest);
        let key = resources_key_from_unity_path(&unity_path).unwrap();
        let (has_primary, has_alias, resource_guids) = {
            let table = extracted_assets().lock().unwrap_or_else(|e| e.into_inner());
            (
                table.by_guid.contains_key(&primary),
                table.by_guid.contains_key(&alias),
                table
                    .resources_by_key
                    .get(&key)
                    .map(|entries| entries.iter().map(|e| e.guid.clone()).collect::<Vec<_>>()),
            )
        };
        assert!(has_primary);
        assert!(has_alias);
        let resource_guids = resource_guids.unwrap();
        assert_eq!(
            resource_guids.len(),
            1,
            "Resources lookup must deduplicate primary + alias rows sharing one unity_path"
        );
        assert_eq!(resource_guids[0], primary);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn android_rpc_handles_editor_resource_ime_state_and_ime_request() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_editor_res_ime_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let theme_file = tmp.join("Resources/ui_default_theme.bin");
        std::fs::create_dir_all(theme_file.parent().unwrap()).unwrap();

        let payload = serde_json::json!({
            "paths": {
                "stylesheets/generated/default.tss.asset": [42, 114]
            },
            "objects": {
                "42": { "m_Name": "DefaultTheme", "m_Script": { "fileID": 11500000 } }
            },
            "builtins": {
                unbound_mobile_runtime::editor_resources::DEFAULT_GUID: {
                    "11000": {
                        "classId": 114,
                        "fields": {
                            "m_Name": "GameSkin",
                            "m_Font": {
                                "fileID": 10102,
                                "guid": unbound_mobile_runtime::editor_resources::DEFAULT_GUID
                            }
                        }
                    }
                }
            }
        });
        let raw = serde_json::to_vec(&payload).unwrap();
        let envelope = unbound_bundle::udoc::compress_lz4_envelope(
            unbound_mobile_runtime::editor_resources::BAKED_EDITOR_RESOURCES_MAGIC,
            &raw,
        )
        .unwrap();
        std::fs::write(&theme_file, &envelope).unwrap();

        register_extracted_assets(tmp.clone(), &AndroidPackManifest::default());

        let call_rpc = |method: &str, req: &str| -> (i32, String) {
            let mut out = NativeBuffer {
                data: std::ptr::null_mut(),
                length: 0,
            };
            let code = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut out,
                )
            };
            let text = if !out.data.is_null() && out.length > 0 {
                let slice = unsafe { std::slice::from_raw_parts(out.data, out.length as usize) };
                String::from_utf8_lossy(slice).into_owned()
            } else {
                String::new()
            };
            unsafe { unbound_android_free_buffer(out) };
            (code, text)
        };

        // 1. editor-resource by path, name, pathId, guid+fileId, and unknown guid error.
        let (code, body) = call_rpc(
            "editor-resource",
            r#"{"path":"StyleSheets\\Generated\\Default.tss.asset"}"#,
        );
        assert_eq!(code, 0, "editor-resource path failed: {body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["pathId"], 42);
        assert_eq!(v["classId"], 114);

        let (code, body) = call_rpc("editor-resource", r#"{"name":"default.tss"}"#);
        assert_eq!(code, 0, "editor-resource name failed: {body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["pathId"], 42);

        let (code, body) = call_rpc("editor-resource", r#"{"pathId":42}"#);
        assert_eq!(code, 0, "editor-resource pathId failed: {body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["m_Name"], "DefaultTheme");

        let (code, body) = call_rpc(
            "editor-resource",
            r#"{"guid":"0000000000000000d000000000000000","fileId":42}"#,
        );
        assert_eq!(code, 0, "editor-resource guid failed: {body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["m_Name"], "DefaultTheme");

        // Built-in GameSkin from unity default resources resolves via DEFAULT_GUID.
        let (code, body) = call_rpc(
            "editor-resource",
            r#"{"guid":"0000000000000000e000000000000000","fileId":11000}"#,
        );
        assert_eq!(code, 0, "editor-resource GameSkin guid failed: {body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["classId"], 114);
        assert_eq!(v["fields"]["m_Name"], "GameSkin");

        let (code, _) = call_rpc(
            "editor-resource",
            r#"{"guid":"11111111111111111111111111111111","fileId":42}"#,
        );
        assert_ne!(code, 0, "non-editor guid must fail");

        let (code, body) = call_rpc("editor-resource", r#"{"path":"Missing/Asset.tss"}"#);
        assert_eq!(code, 0);
        assert_eq!(body, "null");

        // 2. ime-state
        let (code, body) = call_rpc("ime-state", "{}");
        assert_eq!(code, 0, "ime-state failed: {body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["available"], false);
        assert_eq!(v["silent"], true);
        assert_eq!(v["composition"], "");
        assert!(v["cursor"].is_null());
        assert_eq!(v["selected"], false);

        // 3. ime-request valid + invalid
        let (code, body) = call_rpc("ime-request", r#"{"enabled":true,"position":[10.5,20.25]}"#);
        assert_eq!(code, 0, "ime-request valid failed: {body}");
        assert_eq!(body, "{}");

        let (code, _) = call_rpc(
            "ime-request",
            r#"{"enabled":true,"position":[0.0,0.0],"extra":1}"#,
        );
        assert_ne!(code, 0, "ime-request unknown field must be rejected");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn android_rpc_sprite_geometry_traces_packed_utex_png_and_inline_rgba() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_sprite_geometry_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("assets")).unwrap();

        // Build a 32x32 diamond image (bottom-up RGBA8 for .utex, top-down for PNG).
        let size = 32u32;
        let mut rgba_bottom_up = vec![0u8; (size * size * 4) as usize];
        let mut img_top_down = image::RgbaImage::new(size, size);
        for y in 0..size as i32 {
            for x in 0..size as i32 {
                if (x - 16).abs() + (y - 16).abs() <= 10 {
                    let i = ((y as u32 * size + x as u32) * 4) as usize;
                    rgba_bottom_up[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                    img_top_down.put_pixel(
                        x as u32,
                        size - 1 - y as u32,
                        image::Rgba([255, 255, 255, 255]),
                    );
                }
            }
        }

        let png_rel = "assets/diamond.png";
        let png_path = tmp.join(png_rel);
        img_top_down.save(&png_path).unwrap();

        let utex_rel = "assets/diamond.utex";
        let utex_path = tmp.join(utex_rel);
        let utex_bytes = unbound_bundle::utex::encode(
            unbound_bundle::utex::UtexFormat::Rgba8,
            true,
            size,
            size,
            &rgba_bottom_up,
        )
        .unwrap();
        std::fs::write(&utex_path, utex_bytes).unwrap();

        let png_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let utex_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string();
        let manifest = AndroidPackManifest {
            asset_index: vec![
                crate::asset_pack::PackedAssetEntry {
                    guid: png_guid.clone(),
                    unity_path: "Assets/Sprites/diamond.png".to_string(),
                    pack_path: png_rel.to_string(),
                    kind: "texture".to_string(),
                    main_file_id: 2800000,
                    main_name: Some("diamond".to_string()),
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                crate::asset_pack::PackedAssetEntry {
                    guid: utex_guid.clone(),
                    unity_path: "Assets/Sprites/diamond_utex.png".to_string(),
                    pack_path: utex_rel.to_string(),
                    kind: "texture".to_string(),
                    main_file_id: 2800000,
                    main_name: Some("diamond_utex".to_string()),
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
            ],
            ..AndroidPackManifest::default()
        };
        register_extracted_assets(tmp.clone(), &manifest);

        let call_rpc = |method: &str, req: &str| -> (i32, String) {
            let mut out = NativeBuffer {
                data: std::ptr::null_mut(),
                length: 0,
            };
            let code = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut out,
                )
            };
            let text = if !out.data.is_null() && out.length > 0 {
                let slice = unsafe { std::slice::from_raw_parts(out.data, out.length as usize) };
                String::from_utf8_lossy(slice).into_owned()
            } else {
                String::new()
            };
            unsafe { unbound_android_free_buffer(out) };
            (code, text)
        };

        // 1. Packed PNG texture GUID -> tight mesh + cropped textureRect + physics outline.
        let png_req = serde_json::json!({
            "guid": png_guid,
            "rect": [0.0, 0.0, 32.0, 32.0],
            "pivot": [0.5, 0.5],
            "pixelsPerUnit": 100.0,
            "extrude": 1,
            "tight": true,
            "physics": true,
        })
        .to_string();
        let (code, png_body) = call_rpc("sprite-geometry", &png_req);
        assert_eq!(code, 0, "sprite-geometry PNG guid failed: {png_body}");
        let png_geom: serde_json::Value = serde_json::from_str(&png_body).unwrap();
        assert!(
            png_geom["mesh"]["vertices"].as_array().unwrap().len() >= 4,
            "expected tight mesh vertices: {png_geom}"
        );
        assert!(
            png_geom["mesh"]["triangles"].as_array().unwrap().len() >= 6,
            "expected tight mesh triangles: {png_geom}"
        );
        assert!(
            !png_geom["physics"].as_array().unwrap().is_empty(),
            "expected fallback physics shape: {png_geom}"
        );

        // 2. Packed .utex texture GUID produces identical geometry to the PNG source.
        let utex_req = serde_json::json!({
            "guid": utex_guid,
            "rect": [0.0, 0.0, 32.0, 32.0],
            "pivot": [0.5, 0.5],
            "pixelsPerUnit": 100.0,
            "extrude": 1,
            "tight": true,
            "physics": true,
        })
        .to_string();
        let (code, utex_body) = call_rpc("sprite-geometry", &utex_req);
        assert_eq!(code, 0, "sprite-geometry .utex guid failed: {utex_body}");
        let utex_geom: serde_json::Value = serde_json::from_str(&utex_body).unwrap();
        assert_eq!(utex_geom, png_geom);

        // 3. Inline base64 RGBA + window (Sprite.Create) also succeeds and matches.
        let encode_b64 = |bytes: &[u8]| -> String {
            const TABLE: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
            for chunk in bytes.chunks(3) {
                let b0 = chunk[0] as u32;
                let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
                let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
                let n = (b0 << 16) | (b1 << 8) | b2;
                out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
                out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
                out.push(if chunk.len() > 1 {
                    TABLE[((n >> 6) & 0x3F) as usize] as char
                } else {
                    '='
                });
                out.push(if chunk.len() > 2 {
                    TABLE[(n & 0x3F) as usize] as char
                } else {
                    '='
                });
            }
            out
        };
        let inline_req = serde_json::json!({
            "rgba": encode_b64(&rgba_bottom_up),
            "width": 32,
            "height": 32,
            "window": [0, 0, 32, 32],
            "rect": [0.0, 0.0, 32.0, 32.0],
            "pivot": [0.5, 0.5],
            "pixelsPerUnit": 100.0,
            "extrude": 1,
            "tight": true,
            "physics": true,
        })
        .to_string();
        let (code, inline_body) = call_rpc("sprite-geometry", &inline_req);
        assert_eq!(code, 0, "sprite-geometry inline rgba failed: {inline_body}");
        let inline_geom: serde_json::Value = serde_json::from_str(&inline_body).unwrap();
        assert_eq!(inline_geom, png_geom);

        // 4. Unknown GUID fails cleanly instead of reporting unsupported RPC.
        let missing_req = serde_json::json!({
            "guid": "cccccccccccccccccccccccccccccccc",
            "rect": [0.0, 0.0, 32.0, 32.0],
            "pivot": [0.5, 0.5],
            "pixelsPerUnit": 100.0,
            "extrude": 1,
            "tight": true,
            "physics": false,
        })
        .to_string();
        let (code, err_body) = call_rpc("sprite-geometry", &missing_req);
        assert_ne!(code, 0);
        assert!(!err_body.contains("unsupported Android native RPC method"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn coreclr_host_properties_apply_conservative_mobile_gc_bounds_and_overrides() {
        let find_prop = |props: &[(&str, String)], key: &str| -> Option<String> {
            props
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone())
        };

        // Default config: Workstation GC, RetainVM=false, ConserveMemory=9, HeapHardLimitPercent=25.
        let (defaults, invalid_heap, invalid_conserve) = build_coreclr_host_properties(
            "/app/System.Private.CoreLib.dll".into(),
            "/app/managed",
            "/app/lib".into(),
            None,
            None,
        );
        assert!(!invalid_heap);
        assert!(!invalid_conserve);
        assert_eq!(
            find_prop(&defaults, "System.GC.Server").as_deref(),
            Some("false")
        );
        assert_eq!(
            find_prop(&defaults, "System.GC.RetainVM").as_deref(),
            Some("false")
        );
        assert_eq!(
            find_prop(&defaults, "System.GC.ConserveMemory").as_deref(),
            Some("9")
        );
        assert_eq!(
            find_prop(&defaults, "System.GC.HeapCount").as_deref(),
            Some("1")
        );
        assert_eq!(
            find_prop(&defaults, "System.GC.HeapHardLimitPercent").as_deref(),
            Some("25")
        );

        // Explicit valid decimal overrides (`UNBOUND_GC_HEAP_HARD_LIMIT_PERCENT=40`, `UNBOUND_GC_CONSERVE_MEMORY=5`).
        let (custom, invalid_heap, invalid_conserve) = build_coreclr_host_properties(
            "tpa".into(),
            "/managed",
            "/native".into(),
            Some(" 40 "),
            Some(" 5 "),
        );
        assert!(!invalid_heap);
        assert!(!invalid_conserve);
        assert_eq!(
            find_prop(&custom, "System.GC.HeapHardLimitPercent").as_deref(),
            Some("40")
        );
        assert_eq!(
            find_prop(&custom, "System.GC.ConserveMemory").as_deref(),
            Some("5")
        );

        // ConserveMemory allows full 0..=9 range and falls back to 9 on invalid values.
        for valid in ["0", "1", "5", "9"] {
            let (props, _, invalid_c) = build_coreclr_host_properties(
                "tpa".into(),
                "/managed",
                "/native".into(),
                None,
                Some(valid),
            );
            assert!(!invalid_c);
            assert_eq!(
                find_prop(&props, "System.GC.ConserveMemory").as_deref(),
                Some(valid)
            );
        }
        for bad in ["", "10", "255", "-1", "abc"] {
            let (props, _, invalid_c) = build_coreclr_host_properties(
                "tpa".into(),
                "/managed",
                "/native".into(),
                None,
                Some(bad),
            );
            assert!(
                invalid_c,
                "invalid ConserveMemory `{bad}` must flag warning"
            );
            assert_eq!(
                find_prop(&props, "System.GC.ConserveMemory").as_deref(),
                Some("9"),
                "invalid ConserveMemory `{bad}` must fall back to default 9"
            );
        }

        // Explicit opt-out (`0`, `off`, `none`, `false`) omits `System.GC.HeapHardLimitPercent`.
        for disable in ["0", "off", "NONE", "false"] {
            let (disabled, invalid_heap, invalid_conserve) = build_coreclr_host_properties(
                "tpa".into(),
                "/managed",
                "/native".into(),
                Some(disable),
                None,
            );
            assert!(!invalid_heap, "disable value `{disable}` must be valid");
            assert!(!invalid_conserve);
            assert_eq!(
                find_prop(&disabled, "System.GC.HeapHardLimitPercent"),
                None,
                "disable value `{disable}` must omit System.GC.HeapHardLimitPercent"
            );
        }

        // Invalid or out-of-range overrides safely fall back to the conservative 25% default.
        for bad in ["", "100", "255", "-5", "0x1E", "abc"] {
            let (fallback, invalid_heap, invalid_conserve) = build_coreclr_host_properties(
                "tpa".into(),
                "/managed",
                "/native".into(),
                Some(bad),
                None,
            );
            assert!(invalid_heap, "invalid value `{bad}` must flag warning");
            assert!(!invalid_conserve);
            assert_eq!(
                find_prop(&fallback, "System.GC.HeapHardLimitPercent").as_deref(),
                Some("25"),
                "invalid value `{bad}` must fall back to default 25%"
            );
        }
    }

    #[test]
    fn android_dotnet_tiered_pgo_and_gc_ram_defaults_respect_explicit_user_overrides() {
        let find = |entries: &[(&str, String)], key: &str| -> Option<String> {
            entries
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone())
        };
        let simulate_android_env =
            |initial: &[(&'static str, &str)]| -> Vec<(&'static str, String)> {
                let mut env_map: std::collections::BTreeMap<&'static str, String> =
                    initial.iter().map(|&(k, v)| (k, v.to_string())).collect();
                apply_default_android_dotnet_env(|key, value, overwrite| {
                    let key_str = key.to_str().expect("ASCII DOTNET env key");
                    let val_str = value.to_str().expect("ASCII DOTNET env default");
                    assert!(
                        !overwrite,
                        "Android default {key_str} must use overwrite=false so user overrides win"
                    );
                    if overwrite || !env_map.contains_key(key_str) {
                        env_map.insert(
                            DEFAULT_ANDROID_DOTNET_ENV_VARS
                                .iter()
                                .find(|(k, _)| *k == key)
                                .expect("key in DEFAULT_ANDROID_DOTNET_ENV_VARS")
                                .0
                                .to_str()
                                .unwrap(),
                            val_str.to_string(),
                        );
                    }
                });
                env_map.into_iter().collect()
            };

        // 1. Defaults (no explicit overrides): DOTNET_TieredPGO=0, DOTNET_TC_QuickJitForLoops=0,
        //    DOTNET_EnableDiagnostics=0, System.GC.ConserveMemory=9, System.GC.HeapHardLimitPercent=25.
        let default_env = simulate_android_env(&[]);
        assert_eq!(
            find(&default_env, "DOTNET_TieredPGO").as_deref(),
            Some("0"),
            "Android must disable dynamic Tiered PGO by default to bound JIT RAM"
        );
        assert_eq!(
            find(&default_env, "DOTNET_TC_QuickJitForLoops").as_deref(),
            Some("0"),
            "Android must disable Tier-0 QuickJIT for loops by default"
        );
        assert_eq!(
            find(&default_env, "DOTNET_EnableDiagnostics").as_deref(),
            Some("0"),
            "Android must disable diagnostics IPC by default"
        );

        let (default_props, invalid_heap, invalid_conserve) =
            build_coreclr_host_properties("tpa".into(), "/managed", "/native".into(), None, None);
        assert!(!invalid_heap && !invalid_conserve);
        assert_eq!(
            find(&default_props, "System.GC.ConserveMemory").as_deref(),
            Some("9"),
            "Android must default System.GC.ConserveMemory to 9"
        );
        assert_eq!(
            find(&default_props, "System.GC.HeapHardLimitPercent").as_deref(),
            Some("25"),
            "Android must default System.GC.HeapHardLimitPercent to 25"
        );

        // 2. Explicit user overrides must be preserved verbatim (matching setenv overwrite=0
        //    and explicit UNBOUND_GC_* overrides).
        let overridden_env = simulate_android_env(&[
            ("DOTNET_TieredPGO", "1"),
            ("DOTNET_TC_QuickJitForLoops", "1"),
            ("DOTNET_EnableDiagnostics", "1"),
        ]);
        assert_eq!(
            find(&overridden_env, "DOTNET_TieredPGO").as_deref(),
            Some("1"),
            "explicit user DOTNET_TieredPGO=1 override must not be clobbered"
        );
        assert_eq!(
            find(&overridden_env, "DOTNET_TC_QuickJitForLoops").as_deref(),
            Some("1")
        );
        assert_eq!(
            find(&overridden_env, "DOTNET_EnableDiagnostics").as_deref(),
            Some("1")
        );

        // Partial override: overriding only DOTNET_TieredPGO leaves sibling defaults intact.
        let partial_env = simulate_android_env(&[("DOTNET_TieredPGO", "1")]);
        assert_eq!(find(&partial_env, "DOTNET_TieredPGO").as_deref(), Some("1"));
        assert_eq!(
            find(&partial_env, "DOTNET_TC_QuickJitForLoops").as_deref(),
            Some("0")
        );
        assert_eq!(
            find(&partial_env, "DOTNET_EnableDiagnostics").as_deref(),
            Some("0")
        );

        let (overridden_props, invalid_heap, invalid_conserve) = build_coreclr_host_properties(
            "tpa".into(),
            "/managed",
            "/native".into(),
            Some("50"),
            Some("3"),
        );
        assert!(!invalid_heap && !invalid_conserve);
        assert_eq!(
            find(&overridden_props, "System.GC.ConserveMemory").as_deref(),
            Some("3"),
            "explicit user ConserveMemory override must apply"
        );
        assert_eq!(
            find(&overridden_props, "System.GC.HeapHardLimitPercent").as_deref(),
            Some("50"),
            "explicit user HeapHardLimitPercent override must apply"
        );

        let (disabled_heap_props, invalid_heap, invalid_conserve) = build_coreclr_host_properties(
            "tpa".into(),
            "/managed",
            "/native".into(),
            Some("off"),
            Some("0"),
        );
        assert!(!invalid_heap && !invalid_conserve);
        assert_eq!(
            find(&disabled_heap_props, "System.GC.ConserveMemory").as_deref(),
            Some("0")
        );
        assert_eq!(
            find(&disabled_heap_props, "System.GC.HeapHardLimitPercent"),
            None,
            "explicit HeapHardLimitPercent=off opt-out must omit the property"
        );
    }

    #[test]
    fn lazy_precompiled_shader_bundle_file_retains_zero_resident_variants_and_reloads_on_miss() {
        let _guard = SCENE_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        // Construct a multi-megabyte shader bundle (~4.8 MB of uncompressed WGSL across 48
        // variants + 1 compute kernel) mirroring a commercial mobile game's `shaders.ushader`.
        let program_src = "CGPROGRAM\n#pragma vertex vert\n#pragma fragment frag\nENDCG";
        let program_key = unbound_shaders::bundle::qualify_program_key(
            &unbound_shaders::bundle::program_key(true, program_src),
            Some("ForwardBase"),
        );
        let stripped_shaderlab = format!(
            "Shader \"UnboundTest/LazyBundle\" {{ SubShader {{ Pass {{ Tags {{ \"LightMode\" = \"ForwardBase\" }} CGPROGRAM\n// UNBOUND_PRECOMPILED:{}\nENDCG }} }} }}",
            unbound_shaders::bundle::program_key(true, program_src)
        );
        let pad_v = "v".repeat(48 * 1024);
        let pad_f = "f".repeat(52 * 1024);
        let mut variants = Vec::with_capacity(48);
        let mut total_uncompressed_wgsl_bytes = 0usize;
        for i in 0..48usize {
            let vertex = format!(
                "@vertex fn vs() -> @builtin(position) vec4<f32> {{ return vec4<f32>(0.0); }}\n// var_{i} {pad_v}\n"
            );
            let fragment = format!(
                "@fragment fn fs() -> @location(0) vec4<f32> {{ return vec4<f32>(1.0); }}\n// var_{i} {pad_f}\n"
            );
            total_uncompressed_wgsl_bytes += vertex.len() + fragment.len();
            variants.push(unbound_shaders::bundle::PrecompiledVariant {
                shader_name: "UnboundTest/LazyBundle".to_string(),
                program_key: program_key.clone(),
                keywords: vec![format!("KW_{i:02}")],
                linear: false,
                uav_formats: Vec::new(),
                compiled: unbound_shaders::Compiled {
                    vertex,
                    fragment,
                    vertex_entry: "vs".to_string(),
                    fragment_entry: "fs".to_string(),
                    uniforms: Vec::new(),
                    instanced_properties: Vec::new(),
                    mesh_instance_stride: None,
                    mesh_instance_uniform_scaling: false,
                    mesh_instance_max_count: None,
                    uniform_size: 0,
                    uniform_bindings: Vec::new(),
                    textures: Vec::new(),
                    texture_dims: Vec::new(),
                    main_texture: false,
                    keywords: vec![format!("KW_{i:02}")],
                    texture_slots: Vec::new(),
                    texture_aliases: Vec::new(),
                    blocks: Vec::new(),
                    buffers: Vec::new(),
                    storage_textures: Vec::new(),
                    extra_vertex_inputs: false,
                    vertex_inputs: false,
                    framebuffer_fetch: 0,
                    native_stages: None,
                    native_fragment_outputs: 0,
                    native_fragment_output_kinds: Vec::new(),
                    fragment_without_depth: None,
                    gles_pretranslated: None,
                },
            });
        }
        assert!(
            total_uncompressed_wgsl_bytes > 4 * 1024 * 1024,
            "test bundle must exceed 4 MiB uncompressed WGSL"
        );

        let compute_wgsl = format!(
            "@compute @workgroup_size(8, 8, 1) fn CSMain() {{}}\n// {}\n",
            "c".repeat(64 * 1024)
        );
        let bundle = unbound_shaders::bundle::PrecompiledShaderBundle {
            device: "Vulkan".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: vec![unbound_shaders::bundle::PackedShaderEntry {
                name: "UnboundTest/LazyBundle".to_string(),
                guid: Some("fedcba9876543210fedcba9876543210".to_string()),
                virtual_path: "precompiled/LazyBundle.shader".to_string(),
                stripped_shaderlab,
            }],
            variants,
            compute_kernels: vec![unbound_shaders::bundle::PrecompiledComputeKernel {
                file: "Assets/Shaders/Test.compute".to_string(),
                kernel: "CSMain".to_string(),
                keywords: vec!["COMPUTE_FAST".to_string()],
                compiled: unbound_shaders::compute::CompiledKernel {
                    wgsl: compute_wgsl.clone(),
                    entry: "CSMain".to_string(),
                    workgroup_size: [8, 8, 1],
                    blocks: Vec::new(),
                    resources: Vec::new(),
                    keywords: vec!["COMPUTE_FAST".to_string()],
                },
            }],
        };

        let encoded = bundle.encode().expect("encode multi-MB bundle");
        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_lazy_ushader_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let bundle_path = tmp.join("shaders.ushader");
        std::fs::write(&bundle_path, &encoded).unwrap();

        // Control: eager in-memory `from_bundle` retains all 48 decoded variants in RAM.
        let eager_index = unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(bundle);
        assert_eq!(eager_index.resident_variant_count(), 48);
        drop(eager_index);

        // Lazy file-backed path retains ZERO decoded variants in RAM (>90% reduction).
        let (shaders, variant_count) =
            crate::unified_render::install_precompiled_bundle_file(&bundle_path, "6000.0.71f1")
                .expect("open lazy bundle file");
        assert_eq!(shaders, 1);
        assert_eq!(variant_count, 48);
        assert_eq!(
            crate::unified_render::precompiled_resident_variant_count(),
            0,
            "lazy file-backed shaders.ushader must retain 0 decoded variants in RAM"
        );

        let call_native = |method: &str, req: &str| -> (i32, String) {
            let mut buf = NativeBuffer::empty();
            let rc = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut buf,
                )
            };
            let slice = if !buf.data.is_null() && buf.length > 0 {
                unsafe { std::slice::from_raw_parts(buf.data, buf.length as usize) }
            } else {
                &[]
            };
            let s = String::from_utf8_lossy(slice).into_owned();
            unsafe { unbound_android_free_buffer(buf) };
            (rc, s)
        };

        let (rc_list, list_json) = call_native("shader-list", "{}");
        assert_eq!(rc_list, 0);
        let names: Vec<String> = serde_json::from_str(&list_json).unwrap();
        assert!(names.contains(&"UnboundTest/LazyBundle".to_string()));

        let (rc_find, find_json) =
            call_native("shader-find", r#"{"name":"UnboundTest/LazyBundle"}"#);
        assert_eq!(rc_find, 0);
        assert_eq!(find_json, "\"fedcba9876543210fedcba9876543210\"");

        let (rc_decl, decl_json) = call_native(
            "shader-declarations",
            r#"{"name":"UnboundTest/LazyBundle"}"#,
        );
        assert_eq!(rc_decl, 0);
        let decl: serde_json::Value = serde_json::from_str(&decl_json).unwrap();
        assert_eq!(decl["found"], true);

        let (rc_ct, ct_json) = call_native(
            "compute-kernel-threads",
            r#"{"file":"Assets/Shaders/Test.compute","kernel":"CSMain","keywords":["COMPUTE_FAST"]}"#,
        );
        assert_eq!(rc_ct, 0);
        let ct: serde_json::Value = serde_json::from_str(&ct_json).unwrap();
        assert_eq!(ct["x"], 8);
        assert_eq!(ct["y"], 8);
        assert_eq!(ct["z"], 1);

        // On-demand lookup decodes one variant, dropping it releases its weak slot, and a
        // subsequent lookup reloads identically from disk without pinning any other variant.
        let idx = crate::unified_render::precompiled_index().expect("precompiled index installed");
        let prog = unbound_shaders::Program {
            file: PathBuf::from("precompiled/LazyBundle.shader"),
            source: program_src.to_string(),
            cg: true,
            light_mode: Some("ForwardBase".to_string()),
        };
        let first = idx
            .lookup_graphics(
                "UnboundTest/LazyBundle",
                &prog,
                &["KW_17".to_string()],
                false,
                &[],
            )
            .expect("first lazy lookup");
        assert!(first.vertex.contains("var_17"));
        let weak_first = std::sync::Arc::downgrade(&first);
        drop(first);
        assert!(
            weak_first.upgrade().is_none(),
            "dropping caller Arc must release decompressed WGSL immediately"
        );
        let reloaded = idx
            .lookup_graphics(
                "UnboundTest/LazyBundle",
                &prog,
                &["KW_17".to_string()],
                false,
                &[],
            )
            .expect("reload on miss");
        assert!(reloaded.vertex.contains("var_17"));
        assert_eq!(idx.resident_variant_count(), 0);

        let comp = idx
            .lookup_compute(
                "Assets/Shaders/Test.compute",
                "CSMain",
                &["COMPUTE_FAST".to_string()],
            )
            .expect("lazy compute lookup");
        assert_eq!(comp.wgsl, compute_wgsl);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn texture_and_mesh_cache_caps_and_trim_release_cpu_buffers_while_preserving_readable_reads() {
        let _guard = SCENE_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_ram_trim_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let assets_dir = tmp.join("assets");
        std::fs::create_dir_all(&assets_dir).unwrap();

        // 1) Small 16x16 readable RGBA8 `.utex` (1 KiB — cached in TRACED_SPRITE_TEXELS).
        let small_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let small_pixels: Vec<u8> = (0..(16 * 16 * 4))
            .map(|i| if i % 4 == 3 { 255 } else { (i % 251) as u8 })
            .collect();
        let small_utex = unbound_bundle::utex::encode_layered(
            unbound_bundle::utex::UtexFormat::Rgba8,
            true,
            unbound_bundle::utex::UtexDimension::Tex2D,
            16,
            16,
            1,
            1,
            1,
            1,
            1,
            1,
            &[(16, 16, small_pixels.clone())],
        )
        .unwrap();
        std::fs::write(assets_dir.join("small.utex"), &small_utex).unwrap();

        // 2) Oversized 1536x1536 non-readable RGBA8 `.utex` (9 MiB > 4 MiB cap — must NOT pin in TRACED_SPRITE_TEXELS).
        let large_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let large_pixels = vec![0xFFu8; 1536 * 1536 * 4];
        let large_utex = unbound_bundle::utex::encode_layered(
            unbound_bundle::utex::UtexFormat::Rgba8,
            true,
            unbound_bundle::utex::UtexDimension::Tex2D,
            1536,
            1536,
            1,
            1,
            1,
            1,
            1,
            1,
            &[(1536, 1536, large_pixels)],
        )
        .unwrap();
        std::fs::write(assets_dir.join("large.utex"), &large_utex).unwrap();

        // 3) Synthetic 512 KiB `.umesh` file cached in LAST_UMESH_BYTES.
        let umesh_path = assets_dir.join("mesh.umesh");
        let umesh_bytes = vec![0x55u8; 512 * 1024];
        std::fs::write(&umesh_path, &umesh_bytes).unwrap();

        let manifest = crate::asset_pack::AndroidPackManifest {
            asset_index: vec![
                crate::asset_pack::PackedAssetEntry {
                    guid: small_guid.into(),
                    unity_path: "Assets/Small.png".into(),
                    pack_path: "assets/small.utex".into(),
                    kind: "texture".into(),
                    main_file_id: 2800000,
                    main_name: None,
                    shader_name: None,
                    texture: Some(crate::asset_pack::PackedTextureMeta {
                        srgb: true,
                        filter_mode: 1,
                        wrap_u: 1,
                        wrap_v: 1,
                        wrap_w: 1,
                        aniso_level: 1,
                        readable: true,
                        alpha_is_transparency: false,
                        is_cubemap: false,
                        mipmaps: false,
                        usage_mode: 0,
                        ignore_mipmap_limit: false,
                        sprites: Vec::new(),
                        secondary_textures: Vec::new(),
                    }),
                    audio: None,
                },
                crate::asset_pack::PackedAssetEntry {
                    guid: large_guid.into(),
                    unity_path: "Assets/Large.png".into(),
                    pack_path: "assets/large.utex".into(),
                    kind: "texture".into(),
                    main_file_id: 2800000,
                    main_name: None,
                    shader_name: None,
                    texture: Some(crate::asset_pack::PackedTextureMeta {
                        srgb: true,
                        filter_mode: 1,
                        wrap_u: 1,
                        wrap_v: 1,
                        wrap_w: 1,
                        aniso_level: 1,
                        readable: false,
                        alpha_is_transparency: false,
                        is_cubemap: false,
                        mipmaps: false,
                        usage_mode: 0,
                        ignore_mipmap_limit: false,
                        sprites: Vec::new(),
                        secondary_textures: Vec::new(),
                    }),
                    audio: None,
                },
            ],
            ..crate::asset_pack::AndroidPackManifest::default()
        };
        register_extracted_assets(tmp.clone(), &manifest);
        let _ = trim_native_caches();

        // Non-readable 9 MiB texture upload succeeds and leaves zero retained CPU pixel cache.
        let mut large_info = ImportedTextureInfo::default();
        let rc = unsafe {
            unbound_android_import_texture(
                101,
                large_guid.as_ptr(),
                large_guid.len() as i32,
                &mut large_info,
            )
        };
        assert_eq!(rc, 0);
        assert_eq!(
            (large_info.width, large_info.height, large_info.readable),
            (1536, 1536, 0)
        );
        assert!(
            TRACED_SPRITE_TEXELS
                .get()
                .and_then(|m| m.lock().ok())
                .is_none_or(|g| g.is_none()),
            "GPU texture import must not populate CPU texel cache"
        );

        // Oversized 9 MiB sprite-geometry trace returns full dimensions without pinning 9 MiB in cache.
        let traced_large = resolve_android_sprite_texels(large_guid).expect("trace large");
        assert_eq!((traced_large.width, traced_large.height), (1536, 1536));
        drop(traced_large);
        assert!(
            TRACED_SPRITE_TEXELS
                .get()
                .and_then(|m| m.lock().ok())
                .is_none_or(|g| g.is_none()),
            "sprite-geometry texels > 4 MiB cap must not remain pinned in TRACED_SPRITE_TEXELS"
        );

        // Populate small sprite cache + `.umesh` MRU cache, then verify `trim_native_caches()` drops 100% of both.
        let _traced_small = resolve_android_sprite_texels(small_guid).expect("trace small");
        let _umesh_arc =
            read_umesh_bytes_cached("assets/mesh.umesh", &umesh_path).expect("read umesh");
        drop(_traced_small);
        drop(_umesh_arc);

        let stats = trim_native_caches();
        assert_eq!(stats.cleared_umesh_bytes, 512 * 1024);
        assert_eq!(stats.cleared_sprite_texel_bytes, 16 * 16 * 4);
        assert!(stats.freed_bytes >= 512 * 1024 + 16 * 16 * 4);
        let second = trim_native_caches();
        assert_eq!(
            second.freed_bytes, 0,
            "second trim must see 0 retained cache bytes"
        );

        // Control: `isReadable` texture pixel reads (`decode_indexed_texture`) continue working after trim!
        let (_, readable_decoded) =
            decode_indexed_texture(small_guid).expect("readable decode after trim");
        assert_eq!((readable_decoded.width, readable_decoded.height), (16, 16));
        assert_eq!(readable_decoded.rgba_bottom_up, small_pixels);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn trim_native_caches_evicts_assetbundle_block_cache_and_keeps_archive_readable() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = trim_native_caches();

        // Build a >256 KiB chunked LZ4 UnityFS archive so `Archive::open_bytes` selects lazy
        // chunked storage backed by the global decoded-block LRU cache.
        let payload: Vec<u8> = (0..(384 * 1024))
            .map(|i| ((i * 31 + 17) & 0xff) as u8)
            .collect();
        let raw_bundle = unbound_bundle::bundle::Bundle {
            unity_version: "6000.0.71f1".into(),
            files: vec![unbound_bundle::bundle::BundleFile {
                path: "CAB-lowmem-test".into(),
                flags: unbound_bundle::bundle::NODE_SERIALIZED,
                data: payload.clone(),
            }],
        }
        .write();
        let archive =
            unbound_bundle::bundle::Archive::open_bytes(raw_bundle, 0).expect("open lazy bundle");

        // Reading a small slice decodes and caches its 128 KiB block in the global LRU cache.
        let first_slice = archive
            .stream("CAB-lowmem-test", 0, 64)
            .expect("read before trim");
        assert_eq!(first_slice.as_ref(), &payload[..64]);
        let cached_before = unbound_bundle::bundle::global_block_cache_bytes();
        assert!(
            cached_before >= 128 * 1024,
            "expected >= 128 KiB cached before trim, got {cached_before}"
        );

        let stats = trim_native_caches();
        assert_eq!(stats.cleared_bundle_block_cache_bytes, cached_before);
        assert!(stats.freed_bytes >= cached_before);
        assert_eq!(unbound_bundle::bundle::global_block_cache_bytes(), 0);

        let second = trim_native_caches();
        assert_eq!(second.cleared_bundle_block_cache_bytes, 0);

        // Control: the open Archive remains readable and re-decodes blocks on demand after trim.
        let after_trim = archive
            .stream("CAB-lowmem-test", 128 * 1024, 64)
            .expect("read after trim");
        assert_eq!(after_trim.as_ref(), &payload[128 * 1024..128 * 1024 + 64]);
        assert!(unbound_bundle::bundle::global_block_cache_bytes() >= 128 * 1024);

        drop(archive);
        let _ = trim_native_caches();
    }

    #[test]
    fn load_documents_and_subdoc_read_from_udocpack_and_trim_cache() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = trim_native_caches();

        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_udocpack_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let scene_yaml =
            "%YAML 1.1\n--- !u!1 &10\nGameObject:\n  m_Name: PackedHero\n  m_IsActive: 1\n";
        let asset_yaml = "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: PackedMat\n--- !u!74 &7400000\nAnimationClip:\n  m_Name: PackedClip\n";
        let scene_docs = unbound_yaml::parse_documents(scene_yaml).unwrap();
        let asset_docs = unbound_yaml::parse_documents(asset_yaml).unwrap();
        let scene_uyb3 = unbound_scene::encode_documents(&scene_docs);
        let asset_uyb3 = unbound_scene::encode_documents(&asset_docs);

        let mut builder = unbound_bundle::udocpack::UdocPackBuilder::new(
            unbound_bundle::udocpack::UdocPackConfig {
                asset_chunk_target_bytes: 64 * 1024,
                scene_chunk_target_bytes: 64 * 1024,
                asset_codec: unbound_bundle::udocpack::ChunkCodec::Deflate,
                scene_codec: unbound_bundle::udocpack::ChunkCodec::Deflate,
                ..Default::default()
            },
        );
        builder
            .add_entry("scenes/0.unity.udoc", scene_uyb3.clone())
            .unwrap();
        builder
            .add_entry("assets/Assets/Mat.mat.udoc", asset_uyb3.clone())
            .unwrap();
        // Add a second small asset so the asset chunk has entry_count > 1 and exercises LRU caching.
        builder
            .add_entry("assets/Assets/Mat2.mat.udoc", asset_uyb3.clone())
            .unwrap();
        let pack_path = tmp.join("docs.udocpack");
        builder.write_to_file(&pack_path).unwrap();

        let mut manifest = AndroidPackManifest::default();
        manifest.scenes.push(crate::asset_pack::PackedSceneEntry {
            build_index: 0,
            unity_path: "Assets/Scenes/Main.unity".into(),
            pack_path: "scenes/0.unity.udoc".into(),
        });
        manifest.assets.push("assets/Assets/Mat.mat.udoc".into());
        manifest.assets.push("assets/Assets/Mat2.mat.udoc".into());
        manifest
            .asset_index
            .push(crate::asset_pack::PackedAssetEntry {
                guid: "00112233445566778899aabbccddeeff".into(),
                unity_path: "Assets/Mat.mat".into(),
                pack_path: "assets/Assets/Mat.mat.udoc".into(),
                kind: "yaml".into(),
                main_file_id: 2100000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            });
        register_extracted_assets(tmp.clone(), &manifest);

        // Verify loading by Unity path, pack path, GUID, AND absolute data_dir path — with NO
        // loose `.udoc` files present on disk!
        let abs_scene = tmp
            .join("scenes/0.unity.udoc")
            .to_string_lossy()
            .into_owned();
        for (req, expected) in [
            ("Assets/Scenes/Main.unity", scene_uyb3.as_slice()),
            ("scenes/0.unity.udoc", scene_uyb3.as_slice()),
            (abs_scene.as_str(), scene_uyb3.as_slice()),
            ("00112233445566778899aabbccddeeff", asset_uyb3.as_slice()),
            ("Assets/Mat.mat", asset_uyb3.as_slice()),
        ] {
            let mut buf = NativeBuffer::empty();
            let rc =
                unsafe { unbound_android_load_documents(req.as_ptr(), req.len() as i32, &mut buf) };
            assert_eq!(
                rc, 0,
                "expected load from docs.udocpack to succeed for {req}"
            );
            let got = unsafe { std::slice::from_raw_parts(buf.data, buf.length as usize) }.to_vec();
            unsafe { unbound_android_free_buffer(buf) };
            assert_eq!(got.as_slice(), expected, "payload mismatch for {req}");
        }

        // Verify `subdoc:` extraction works directly against `docs.udocpack`.
        let subdoc_req = "subdoc:7400000:Assets/Mat.mat";
        let mut sub_buf = NativeBuffer::empty();
        let sub_rc = unsafe {
            unbound_android_load_documents(
                subdoc_req.as_ptr(),
                subdoc_req.len() as i32,
                &mut sub_buf,
            )
        };
        assert_eq!(sub_rc, 0, "expected subdoc from docs.udocpack to succeed");
        let sub_got =
            unsafe { std::slice::from_raw_parts(sub_buf.data, sub_buf.length as usize) }.to_vec();
        unsafe { unbound_android_free_buffer(sub_buf) };
        let decoded_sub = unbound_scene::decode_documents(&sub_got).unwrap();
        assert_eq!(decoded_sub.len(), 1);
        assert_eq!(decoded_sub[0].file_id, 7400000);
        assert_eq!(decoded_sub[0].class_id, 74);

        // Control: routine `trim_caches_rpc_reply()` (UnloadUnusedAssets) keeps hot `.udocpack`
        // chunks warm within the warm cap instead of evicting everything between scenes.
        let rpc_trim: serde_json::Value = serde_json::from_str(&trim_caches_rpc_reply()).unwrap();
        assert_eq!(
            rpc_trim["udocpackBytes"].as_u64(),
            Some(0),
            "routine UnloadUnusedAssets trim should keep small hot .udocpack chunks warm"
        );

        // Verify `trim_native_caches()` (LowMemory/TrimMemory) evicts the multi-entry `.udocpack` chunk LRU cache.
        let trim_stats = trim_native_caches();
        assert!(
            trim_stats.cleared_udocpack_bytes > 0,
            "expected trim_native_caches to free cached .udocpack chunk bytes"
        );
        let second_trim = trim_native_caches();
        assert_eq!(second_trim.cleared_udocpack_bytes, 0);

        register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn android_rpc_dispatches_audio_prefetch_and_clip_ready() {
        let req = r#"{"handle":0}"#;
        for (method, expected_key) in [("audio-prefetch-clip", "ok"), ("audio-clip-ready", "ready")]
        {
            let mut out = NativeBuffer::empty();
            let rc = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut out,
                )
            };
            assert_eq!(
                rc, 0,
                "expected {method} RPC to succeed via unbound_android_call"
            );
            let body =
                unsafe { std::slice::from_raw_parts(out.data, out.length as usize) }.to_vec();
            unsafe { unbound_android_free_buffer(out) };
            let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert!(
                parsed.get(expected_key).is_some(),
                "expected {method} JSON response to contain '{expected_key}', got {parsed}"
            );
        }
    }

    #[test]
    fn android_follow_prefetch_orders_docs_audio_textures_and_respects_cancel_and_cap() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = trim_native_caches();

        let guid_tex_bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1u8];
        let guid_audio_bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2u8];
        let guid_doc_bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3u8];
        let guid_tex = "00000000000000000000000000000001";
        let guid_audio = "00000000000000000000000000000002";
        let guid_doc = "00000000000000000000000000000003";
        let mut manifest = AndroidPackManifest::default();
        manifest
            .asset_index
            .push(crate::asset_pack::PackedAssetEntry {
                guid: guid_tex.to_string(),
                unity_path: "Assets/Tex.png".to_string(),
                pack_path: "assets/Assets/Tex.png.utex".to_string(),
                kind: "texture".to_string(),
                main_file_id: 2800000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            });
        manifest
            .asset_index
            .push(crate::asset_pack::PackedAssetEntry {
                guid: guid_audio.to_string(),
                unity_path: "Assets/Bgm.ogg".to_string(),
                pack_path: "assets/Assets/Bgm.ogg".to_string(),
                kind: "audio".to_string(),
                main_file_id: 8300000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            });
        manifest
            .asset_index
            .push(crate::asset_pack::PackedAssetEntry {
                guid: guid_doc.to_string(),
                unity_path: "Assets/Stage.prefab".to_string(),
                pack_path: "assets/Assets/Stage.prefab.udoc".to_string(),
                kind: "yaml".to_string(),
                main_file_id: 100000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            });
        register_extracted_assets(PathBuf::from("/tmp/unbound-follow-test"), &manifest);

        let generation = {
            let mut st = android_prefetch().lock().unwrap();
            st.next_generation += 1;
            st.next_generation
        };
        let guids = [guid_tex_bytes, guid_audio_bytes, guid_doc_bytes];
        let tasks = collect_android_follow_tasks(generation, &guids, 1);
        assert_eq!(tasks.len(), 3);
        assert!(matches!(tasks[0], AndroidPrefetchTask::Doc { .. }));
        assert!(matches!(tasks[1], AndroidPrefetchTask::Audio { .. }));
        assert!(matches!(tasks[2], AndroidPrefetchTask::Texture { .. }));

        // Control: cancelling the generation drops follow tasks and prevents re-inserting
        // the cancelled generation into `dispatched_docs`.
        clear_android_prefetch(generation);
        let cancelled = collect_android_follow_tasks(generation, &guids, 1);
        assert!(cancelled.is_empty());
        assert!(
            !android_prefetch()
                .lock()
                .unwrap()
                .dispatched_docs
                .contains_key(&generation),
            "cancelled generation must not be re-inserted into dispatched_docs"
        );

        register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
    }

    #[test]
    fn routine_trim_caches_evicts_over_cap_udocpack_chunks_while_keeping_warm_cap() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = trim_native_caches();

        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_warm_cap_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let mut cfg = unbound_bundle::udocpack::UdocPackConfig::mobile();
        cfg.asset_chunk_target_bytes = 64 * 1024;
        let mut builder = unbound_bundle::udocpack::UdocPackBuilder::new(cfg);
        let mut entry_paths = Vec::new();
        // Create 10 multi-entry asset groups (2 entries each) so reading one entry per group
        // populates the LRU well above ROUTINE_UDOCPACK_WARM_CHUNKS (4).
        for chunk in 0..10usize {
            for item in 0..2usize {
                let payload = format!("payload_{chunk}_{item}_").repeat(1800);
                let yaml = format!(
                    "%YAML 1.1\n--- !u!1 &{}\nGameObject:\n  m_Name: {payload}\n",
                    chunk * 10 + item + 1
                );
                let docs = unbound_yaml::parse_documents(&yaml).unwrap();
                let encoded = unbound_scene::encode_documents(&docs);
                let pack_path =
                    format!("assets/Assets/Prefabs/Group{chunk}/Item{item}.prefab.udoc");
                builder.add_entry(&pack_path, encoded).unwrap();
                if item == 0 {
                    entry_paths.push(pack_path);
                }
            }
        }
        let pack_file = tmp.join("docs.udocpack");
        builder.write_to_file(&pack_file).unwrap();

        let manifest = AndroidPackManifest::default();
        register_extracted_assets(tmp.clone(), &manifest);
        {
            let reader =
                current_udoc_pack().expect("register_extracted_assets should open docs.udocpack");
            assert!(
                reader.chunk_count() > ROUTINE_UDOCPACK_WARM_CHUNKS,
                "test fixture must exceed ROUTINE_UDOCPACK_WARM_CHUNKS ({}), got {}",
                ROUTINE_UDOCPACK_WARM_CHUNKS,
                reader.chunk_count()
            );
            for path in &entry_paths {
                assert!(reader.read_entry(path).unwrap().is_some());
            }
        }

        // Routine trim trims excess chunks down to the warm cap (evicting > 0 bytes) while keeping
        // the hottest chunks warm so a subsequent full LowMemory trim still frees the warm tail.
        let rpc_trim: serde_json::Value = serde_json::from_str(&trim_caches_rpc_reply()).unwrap();
        assert!(
            rpc_trim["udocpackBytes"].as_u64().unwrap_or(0) > 0,
            "routine trim should evict chunks above the warm cap"
        );
        let low_mem_trim = trim_native_caches();
        assert!(
            low_mem_trim.cleared_udocpack_bytes > 0,
            "routine trim must leave the hottest chunks warm until LowMemory trim_native_caches"
        );

        register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn trim_native_caches_evicts_registered_open_bundle_caches() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = trim_native_caches();

        let payload: Vec<u8> = (0..(384 * 1024))
            .map(|i| ((i * 19 + 7) & 0xff) as u8)
            .collect();
        let raw_bundle = unbound_bundle::bundle::Bundle {
            unity_version: "6000.0.71f1".into(),
            files: vec![unbound_bundle::bundle::BundleFile {
                path: "CAB-trim-open-test".into(),
                flags: unbound_bundle::bundle::NODE_SERIALIZED,
                data: payload.clone(),
            }],
        }
        .write();
        let resp: serde_json::Value =
            serde_json::from_str(&crate::bundles::open_owned(raw_bundle, 0).unwrap()).unwrap();
        let id = resp["id"].as_u64().unwrap();

        let slice = crate::bundles::read_stream_slice(id, "CAB-trim-open-test", 0, 64).unwrap();
        assert_eq!(slice, &payload[..64]);

        let stats = trim_native_caches();
        assert!(
            stats.cleared_open_bundle_bytes >= 128 * 1024,
            "expected open bundle cache eviction >= 128 KiB, got {}",
            stats.cleared_open_bundle_bytes
        );
        assert!(stats.cleared_bundle_block_cache_bytes >= stats.cleared_open_bundle_bytes);
        assert_eq!(unbound_bundle::bundle::global_block_cache_bytes(), 0);

        // Control: open bundle stays usable after trim_native_caches().
        let after =
            crate::bundles::read_stream_slice(id, "CAB-trim-open-test", 128 * 1024, 64).unwrap();
        assert_eq!(after, &payload[128 * 1024..128 * 1024 + 64]);

        crate::bundles::close(id);
        let _ = trim_native_caches();
    }

    #[test]
    fn parse_proc_meminfo_total_mb_parses_standard_and_rejects_invalid() {
        let android_4gb = "MemTotal:        4016128 kB\nMemFree:          512000 kB\nMemAvailable:    1800000 kB\n";
        assert_eq!(parse_proc_meminfo_total_mb(android_4gb), Some(3922));

        let tabbed = "MemFree: 1000 kB\nMemTotal:\t8388608\tkB\n";
        assert_eq!(parse_proc_meminfo_total_mb(tabbed), Some(8192));

        // Truncates fractional MiB toward zero (`floor(kB / 1024)`).
        assert_eq!(
            parse_proc_meminfo_total_mb("MemTotal: 4017151 kB\n"),
            Some(3922)
        );

        // Rejects missing, zero, sub-1MiB, or malformed lines.
        assert_eq!(parse_proc_meminfo_total_mb("MemFree: 4016128 kB\n"), None);
        assert_eq!(parse_proc_meminfo_total_mb("MemTotal: 0 kB\n"), None);
        assert_eq!(parse_proc_meminfo_total_mb("MemTotal: 1023 kB\n"), None);
        assert_eq!(
            parse_proc_meminfo_total_mb("MemTotal: notanumber kB\n"),
            None
        );
        assert_eq!(parse_proc_meminfo_total_mb(""), None);
    }

    #[test]
    fn query_system_memory_mb_matches_linux_host() {
        let mb = query_system_memory_mb();
        assert!(mb > 0, "expected positive system memory in MiB, got {mb}");
        #[cfg(target_os = "linux")]
        {
            let text = std::fs::read_to_string("/proc/meminfo").expect("read /proc/meminfo");
            let expected = parse_proc_meminfo_total_mb(&text).expect("parse /proc/meminfo");
            assert_eq!(mb, expected);
        }
    }

    #[test]
    fn android_texture_import_preserves_multi_mip_utex_and_generates_non_utex_mipmaps() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_mip_import_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let assets_dir = tmp.join("assets");
        std::fs::create_dir_all(&assets_dir).unwrap();

        // 1) Multi-mip ETC2 RGB8 `.utex` (16x16 -> 5 mips: 16, 8, 4, 2, 1).
        let etc2_guid = "60606060606060606060606060606001";
        let etc2_subs: Vec<(u32, u32, Vec<u8>)> = [(16u32, 16u32), (8, 8), (4, 4), (2, 2), (1, 1)]
            .into_iter()
            .enumerate()
            .map(|(lvl, (mw, mh))| {
                let len = unbound_bundle::utex::UtexFormat::Etc2Rgb8.expected_byte_len(mw, mh);
                (mw, mh, vec![(lvl as u8) + 1; len])
            })
            .collect();
        let etc2_total_bytes: usize = etc2_subs.iter().map(|(_, _, b)| b.len()).sum();
        let etc2_utex = unbound_bundle::utex::encode_layered(
            unbound_bundle::utex::UtexFormat::Etc2Rgb8,
            true,
            unbound_bundle::utex::UtexDimension::Tex2D,
            16,
            16,
            1,
            5,
            0,
            0,
            0,
            1,
            &etc2_subs,
        )
        .unwrap();
        std::fs::write(assets_dir.join("terrain.utex"), &etc2_utex).unwrap();

        // 2) Multi-mip ASTC 6x6 `.utex` (16x16 -> 5 mips: 16, 8, 4, 2, 1).
        let astc_subs: Vec<(u32, u32, Vec<u8>)> = [(16u32, 16u32), (8, 8), (4, 4), (2, 2), (1, 1)]
            .into_iter()
            .enumerate()
            .map(|(lvl, (mw, mh))| {
                let len = unbound_bundle::utex::UtexFormat::Astc6x6.expected_byte_len(mw, mh);
                (mw, mh, vec![(lvl as u8) + 10; len])
            })
            .collect();
        let astc_total_bytes: usize = astc_subs.iter().map(|(_, _, b)| b.len()).sum();
        let astc_utex = unbound_bundle::utex::encode_layered(
            unbound_bundle::utex::UtexFormat::Astc6x6,
            true,
            unbound_bundle::utex::UtexDimension::Tex2D,
            16,
            16,
            1,
            5,
            0,
            0,
            0,
            2,
            &astc_subs,
        )
        .unwrap();
        std::fs::write(assets_dir.join("splat_astc.utex"), &astc_utex).unwrap();

        // 3) Non-`.utex` 8x8 black/white checkerboard PNG shared across sRGB mipmapped, linear
        //    mipmapped, and non-mipmapped UI sprite control entries.
        let mut checker_img = image::RgbaImage::new(8, 8);
        for y in 0..8 {
            for x in 0..8 {
                let c = if (x + y) % 2 == 0 { 0u8 } else { 255u8 };
                checker_img.put_pixel(x, y, image::Rgba([c, c, c, 255]));
            }
        }
        let png_path = assets_dir.join("checker.png");
        checker_img.save(&png_path).unwrap();
        let png_bytes = std::fs::read(&png_path).unwrap();

        // 4) Legacy single-mip RGBA8 `.utex` (8x8) whose `.meta` enables mipmaps.
        let legacy_utex = unbound_bundle::utex::encode_layered(
            unbound_bundle::utex::UtexFormat::Rgba8,
            true,
            unbound_bundle::utex::UtexDimension::Tex2D,
            8,
            8,
            1,
            1,
            0,
            0,
            0,
            1,
            &[(8, 8, vec![200u8; 8 * 8 * 4])],
        )
        .unwrap();
        let legacy_path = assets_dir.join("legacy.utex");
        std::fs::write(&legacy_path, &legacy_utex).unwrap();

        // 5) Transparent 8x8 PNG with black RGB in alpha=0 pixels and green RGB in opaque pixels
        //    to verify `alpha_is_transparency` dilation matches between GPU upload and
        //    `texture-pixels` RPC mip 1.
        let mut alpha_img = image::RgbaImage::new(8, 8);
        for y in 0..8 {
            for x in 0..8 {
                let px = if x < 4 {
                    [20, 220, 40, 255]
                } else {
                    [0, 0, 0, 0]
                };
                alpha_img.put_pixel(x, y, image::Rgba(px));
            }
        }
        let alpha_png_path = assets_dir.join("alpha_dilate.png");
        alpha_img.save(&alpha_png_path).unwrap();
        let alpha_png_bytes = std::fs::read(&alpha_png_path).unwrap();

        let make_meta = |srgb: bool, mipmaps: bool| crate::asset_pack::PackedTextureMeta {
            srgb,
            filter_mode: 1,
            wrap_u: 0,
            wrap_v: 0,
            wrap_w: 0,
            aniso_level: 1,
            readable: true,
            alpha_is_transparency: false,
            is_cubemap: false,
            mipmaps,
            usage_mode: 0,
            ignore_mipmap_limit: false,
            sprites: Vec::new(),
            secondary_textures: Vec::new(),
        };

        let make_indexed =
            |pack_path: &str, local_file: PathBuf, srgb: bool, mipmaps: bool| IndexedAsset {
                guid: String::new(),
                unity_path: String::new(),
                pack_path: pack_path.into(),
                local_file,
                kind: "texture".into(),
                main_file_id: 2800000,
                main_name: None,
                texture: Some(make_meta(srgb, mipmaps)),
                audio: None,
            };

        // Multi-mip ETC2 `.utex` preserves all 5 mips and exact block buffer length.
        let (gpu_etc2, info_etc2) = prepare_imported_android_texture(
            &make_indexed(
                "assets/terrain.utex",
                assets_dir.join("terrain.utex"),
                true,
                true,
            ),
            etc2_utex.clone(),
        )
        .expect("etc2 import");
        assert_eq!(gpu_etc2.mip_count, 5);
        assert_eq!(info_etc2.mip_count, 5);
        assert_eq!(gpu_etc2.data.len(), etc2_total_bytes);
        assert!(!gpu_etc2.auto_generate_mips);

        // Multi-mip ASTC 6x6 `.utex` preserves all 5 mips down to 1x1.
        let (gpu_astc, info_astc) = prepare_imported_android_texture(
            &make_indexed(
                "assets/splat_astc.utex",
                assets_dir.join("splat_astc.utex"),
                true,
                true,
            ),
            astc_utex,
        )
        .expect("astc import");
        assert_eq!(gpu_astc.mip_count, 5);
        assert_eq!(info_astc.mip_count, 5);
        assert_eq!(gpu_astc.data.len(), astc_total_bytes);

        // Non-`.utex` PNG with `mipmaps: true, srgb: true` generates full 4-level mip chain (8->4->2->1)
        // with linear-light sRGB averaging (~188) on mip 1.
        let (gpu_png_srgb, info_png_srgb) = prepare_imported_android_texture(
            &make_indexed("assets/checker.png", png_path.clone(), true, true),
            png_bytes.clone(),
        )
        .expect("png srgb import");
        assert_eq!(gpu_png_srgb.mip_count, 4);
        assert_eq!(info_png_srgb.mip_count, 4);
        assert_eq!(gpu_png_srgb.data.len(), (64 + 16 + 4 + 1) * 4);
        let srgb_mip1 = &gpu_png_srgb.data[64 * 4..(64 + 16) * 4];
        assert!(
            srgb_mip1
                .chunks_exact(4)
                .all(|px| (186..=190).contains(&px[0]) && px[3] == 255),
            "non-.utex sRGB mip 1 should average in linear light (~188), got {:?}",
            &srgb_mip1[0..4]
        );

        // Non-`.utex` PNG with `mipmaps: true, srgb: false` averages linearly (128).
        let (gpu_png_lin, info_png_lin) = prepare_imported_android_texture(
            &make_indexed("assets/checker.png", png_path.clone(), false, true),
            png_bytes.clone(),
        )
        .expect("png linear import");
        assert_eq!(gpu_png_lin.mip_count, 4);
        assert_eq!(info_png_lin.mip_count, 4);
        let lin_mip1 = &gpu_png_lin.data[64 * 4..(64 + 16) * 4];
        assert!(
            lin_mip1
                .chunks_exact(4)
                .all(|px| px == [128, 128, 128, 255]),
            "non-.utex linear mip 1 should be [128,128,128,255], got {:?}",
            &lin_mip1[0..4]
        );

        // Control: non-`.utex` UI sprite with `mipmaps: false` stays single-mip (`mip_count == 1`).
        let (gpu_ui, info_ui) = prepare_imported_android_texture(
            &make_indexed("assets/checker.png", png_path.clone(), true, false),
            png_bytes,
        )
        .expect("ui sprite import");
        assert_eq!(gpu_ui.mip_count, 1);
        assert_eq!(info_ui.mip_count, 1);
        assert_eq!(gpu_ui.data.len(), 64 * 4);

        // Fallback: legacy single-mip RGBA8 `.utex` with `mipmaps: true` generates full mip chain.
        let (gpu_legacy, info_legacy) = prepare_imported_android_texture(
            &make_indexed("assets/legacy.utex", legacy_path.clone(), true, true),
            legacy_utex,
        )
        .expect("legacy single-mip rgba8 utex import");
        assert_eq!(gpu_legacy.mip_count, 4);
        assert_eq!(info_legacy.mip_count, 4);
        assert_eq!(gpu_legacy.data.len(), (64 + 16 + 4 + 1) * 4);

        // Transparent non-`.utex` PNG with `alpha_is_transparency: true` dilates before mipgen.
        let mut alpha_meta = make_meta(true, true);
        alpha_meta.alpha_is_transparency = true;
        let alpha_indexed = IndexedAsset {
            guid: String::new(),
            unity_path: String::new(),
            pack_path: "assets/alpha_dilate.png".into(),
            local_file: alpha_png_path.clone(),
            kind: "texture".into(),
            main_file_id: 2800000,
            main_name: None,
            texture: Some(alpha_meta.clone()),
            audio: None,
        };
        let (gpu_alpha, info_alpha) =
            prepare_imported_android_texture(&alpha_indexed, alpha_png_bytes)
                .expect("alpha_dilate png import");
        assert_eq!(gpu_alpha.mip_count, 4);
        assert_eq!(info_alpha.mip_count, 4);

        // Verify `texture-raw` returns all concatenated mip blocks for multi-mip `.utex`,
        // and `texture-pixels` with `mip: 1` matches GPU-uploaded mip 1 for non-`.utex` PNG,
        // `alpha_is_transparency` PNG, and legacy single-mip `Rgba8` `.utex`.
        let png_guid = "60606060606060606060606060606003";
        let legacy_guid = "60606060606060606060606060606004";
        let alpha_guid = "60606060606060606060606060606005";
        let manifest = crate::asset_pack::AndroidPackManifest {
            asset_index: vec![
                crate::asset_pack::PackedAssetEntry {
                    guid: etc2_guid.into(),
                    unity_path: "Assets/Terrain.png".into(),
                    pack_path: "assets/terrain.utex".into(),
                    kind: "texture".into(),
                    main_file_id: 2800000,
                    main_name: None,
                    shader_name: None,
                    texture: Some(make_meta(true, true)),
                    audio: None,
                },
                crate::asset_pack::PackedAssetEntry {
                    guid: png_guid.into(),
                    unity_path: "Assets/Checker.png".into(),
                    pack_path: "assets/checker.png".into(),
                    kind: "texture".into(),
                    main_file_id: 2800000,
                    main_name: None,
                    shader_name: None,
                    texture: Some(make_meta(true, true)),
                    audio: None,
                },
                crate::asset_pack::PackedAssetEntry {
                    guid: legacy_guid.into(),
                    unity_path: "Assets/Legacy.png".into(),
                    pack_path: "assets/legacy.utex".into(),
                    kind: "texture".into(),
                    main_file_id: 2800000,
                    main_name: None,
                    shader_name: None,
                    texture: Some(make_meta(true, true)),
                    audio: None,
                },
                crate::asset_pack::PackedAssetEntry {
                    guid: alpha_guid.into(),
                    unity_path: "Assets/AlphaDilate.png".into(),
                    pack_path: "assets/alpha_dilate.png".into(),
                    kind: "texture".into(),
                    main_file_id: 2800000,
                    main_name: None,
                    shader_name: None,
                    texture: Some(alpha_meta),
                    audio: None,
                },
            ],
            ..crate::asset_pack::AndroidPackManifest::default()
        };
        register_extracted_assets(tmp.clone(), &manifest);

        let call_rpc = |method: &str, req: &str| -> (i32, String) {
            let mut out = NativeBuffer::empty();
            let rc = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut out,
                )
            };
            let body = if out.data.is_null() || out.length <= 0 {
                String::new()
            } else {
                let s = String::from_utf8_lossy(unsafe {
                    std::slice::from_raw_parts(out.data, out.length as usize)
                })
                .into_owned();
                unsafe { unbound_android_free_buffer(out) };
                s
            };
            (rc, body)
        };

        let (rc_raw, raw_body) = call_rpc("texture-raw", &format!(r#"{{"guid":"{etc2_guid}"}}"#));
        assert_eq!(rc_raw, 0, "texture-raw failed: {raw_body}");
        let raw_json: serde_json::Value = serde_json::from_str(&raw_body).unwrap();
        let raw_b64 = raw_json["raw"].as_str().unwrap();
        let decoded_len =
            raw_b64.len() / 4 * 3 - raw_b64.bytes().rev().take_while(|&b| b == b'=').count();
        assert_eq!(
            decoded_len, etc2_total_bytes,
            "texture-raw must include all 5 mip levels for multi-mip .utex"
        );

        let (rc_px, px_body) = call_rpc(
            "texture-pixels",
            &format!(r#"{{"guid":"{png_guid}","mip":1}}"#),
        );
        assert_eq!(rc_px, 0, "texture-pixels mip 1 failed: {px_body}");
        let px_json: serde_json::Value = serde_json::from_str(&px_body).unwrap();
        assert_eq!(px_json["width"].as_u64(), Some(4));
        assert_eq!(px_json["height"].as_u64(), Some(4));
        assert_eq!(
            px_json["rgba"].as_str(),
            Some(base64_encode(srgb_mip1).as_str()),
            "texture-pixels mip 1 must match GPU-uploaded mip 1"
        );

        let (rc_legacy_px, legacy_px_body) = call_rpc(
            "texture-pixels",
            &format!(r#"{{"guid":"{legacy_guid}","mip":1}}"#),
        );
        assert_eq!(
            rc_legacy_px, 0,
            "legacy single-mip Rgba8 .utex texture-pixels mip 1 failed: {legacy_px_body}"
        );
        let legacy_px_json: serde_json::Value = serde_json::from_str(&legacy_px_body).unwrap();
        assert_eq!(legacy_px_json["width"].as_u64(), Some(4));
        assert_eq!(legacy_px_json["height"].as_u64(), Some(4));
        assert_eq!(
            legacy_px_json["rgba"].as_str(),
            Some(base64_encode(&gpu_legacy.data[64 * 4..(64 + 16) * 4]).as_str()),
            "legacy .utex texture-pixels mip 1 must match GPU fallback mip 1"
        );

        let (rc_alpha_px, alpha_px_body) = call_rpc(
            "texture-pixels",
            &format!(r#"{{"guid":"{alpha_guid}","mip":1}}"#),
        );
        assert_eq!(
            rc_alpha_px, 0,
            "alpha_is_transparency texture-pixels mip 1 failed: {alpha_px_body}"
        );
        let alpha_px_json: serde_json::Value = serde_json::from_str(&alpha_px_body).unwrap();
        assert_eq!(alpha_px_json["width"].as_u64(), Some(4));
        assert_eq!(alpha_px_json["height"].as_u64(), Some(4));
        assert_eq!(
            alpha_px_json["rgba"].as_str(),
            Some(base64_encode(&gpu_alpha.data[64 * 4..(64 + 16) * 4]).as_str()),
            "alpha_is_transparency texture-pixels mip 1 must match dilated GPU mip 1"
        );

        register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn native_buffer_boxed_slice_handles_spare_capacity_empty_error_paths_and_layout() {
        // C-ABI layout and alignment assertions matching `Unbound.Runtime.NativeBuffer`.
        let expected_len_offset = std::mem::size_of::<*mut u8>().max(std::mem::align_of::<i64>());
        assert_eq!(std::mem::offset_of!(NativeBuffer, data), 0);
        assert_eq!(
            std::mem::offset_of!(NativeBuffer, length),
            expected_len_offset
        );
        assert_eq!(
            std::mem::align_of::<NativeBuffer>(),
            std::mem::align_of::<*mut u8>().max(std::mem::align_of::<i64>())
        );
        assert_eq!(
            std::mem::size_of::<NativeBuffer>(),
            expected_len_offset + std::mem::size_of::<i64>()
        );

        // Empty buffers (including a Vec with large spare capacity) normalize to `(null, 0)`.
        let empty_default = NativeBuffer::empty();
        assert!(empty_default.data.is_null());
        assert_eq!(empty_default.length, 0);
        unsafe { unbound_android_free_buffer(empty_default) };

        let empty_spare = NativeBuffer::from_vec(Vec::with_capacity(4096));
        assert!(empty_spare.data.is_null());
        assert_eq!(empty_spare.length, 0);
        unsafe { unbound_android_free_buffer(empty_spare) };

        let empty_boxed = NativeBuffer::from_boxed_slice(Vec::<u8>::new().into_boxed_slice());
        assert!(empty_boxed.data.is_null());
        assert_eq!(empty_boxed.length, 0);
        unsafe { unbound_android_free_buffer(empty_boxed) };

        // Defensive no-ops for null / negative-length / zero-length inputs.
        unsafe {
            unbound_android_free_buffer(NativeBuffer {
                data: std::ptr::null_mut(),
                length: 64,
            });
            unbound_android_free_buffer(NativeBuffer {
                data: std::ptr::dangling_mut(),
                length: 0,
            });
            unbound_android_free_buffer(NativeBuffer {
                data: std::ptr::dangling_mut(),
                length: -1,
            });
        }

        // Non-empty Vec with huge excess spare capacity must convert to exact `Box<[u8]>`.
        let mut spare = Vec::with_capacity(4096);
        spare.extend_from_slice(b"android-ffi-ok");
        assert!(spare.capacity() >= 4096);
        let buf = NativeBuffer::from_vec(spare);
        assert!(!buf.data.is_null());
        assert_eq!(buf.length, 14);
        let recovered = unsafe { buf.into_boxed_slice() }.expect("non-empty boxed slice");
        assert_eq!(&*recovered, b"android-ffi-ok");

        // Repeated alloc/free cycles across varying payload lengths with excess spare capacity.
        for cycle in 0..64usize {
            for &len in &[0usize, 1, 7, 13, 64, 257, 1024, 4096] {
                let mut v = Vec::with_capacity(len + 4096);
                for i in 0..len {
                    v.push(((i + cycle) & 0xFF) as u8);
                }
                let nb = NativeBuffer::from_vec(v);
                if len == 0 {
                    assert!(nb.data.is_null());
                    assert_eq!(nb.length, 0);
                } else {
                    assert!(!nb.data.is_null());
                    assert_eq!(nb.length as usize, len);
                    let slice = unsafe { std::slice::from_raw_parts(nb.data, nb.length as usize) };
                    assert_eq!(slice[0], (cycle & 0xFF) as u8);
                    assert_eq!(slice[len - 1], ((len - 1 + cycle) & 0xFF) as u8);
                }
                unsafe { unbound_android_free_buffer(nb) };
            }
        }

        // Error paths through FFI produce valid `NativeBuffer` payloads freed via `unbound_android_free_buffer`.
        let mut err_buf = NativeBuffer::empty();
        let rc_empty =
            unsafe { unbound_android_call(std::ptr::null(), 0, std::ptr::null(), 0, &mut err_buf) };
        assert_ne!(rc_empty, 0);
        if !err_buf.data.is_null() && err_buf.length > 0 {
            let msg = unsafe {
                std::str::from_utf8(std::slice::from_raw_parts(
                    err_buf.data,
                    err_buf.length as usize,
                ))
            };
            assert!(msg.is_ok_and(|s| !s.is_empty()));
            unsafe { unbound_android_free_buffer(err_buf) };
        }

        let unknown = b"nonexistent-method-xyz";
        let mut unknown_buf = NativeBuffer::empty();
        let rc_unknown = unsafe {
            unbound_android_call(
                unknown.as_ptr(),
                unknown.len() as i32,
                b"{}".as_ptr(),
                2,
                &mut unknown_buf,
            )
        };
        assert_ne!(rc_unknown, 0);
        assert!(!unknown_buf.data.is_null());
        assert!(unknown_buf.length > 0);
        unsafe { unbound_android_free_buffer(unknown_buf) };
    }

    #[test]
    fn bundle_trim_caches_rpc_evicts_all_android_native_decode_caches() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = trim_native_caches();

        // Seed LAST_UMESH_BYTES directly to simulate a decoded model retained from boot/scene load.
        let umesh_payload = vec![0xABu8; 256 * 1024];
        LAST_UMESH_BYTES
            .get_or_init(|| Mutex::new(UmeshBytesLru::default()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                "test-trim-rpc.umesh".to_string(),
                std::sync::Arc::new(umesh_payload),
            );

        for method in ["bundle-trim-caches", "trim-native-caches"] {
            if method == "trim-native-caches" {
                LAST_UMESH_BYTES
                    .get_or_init(|| Mutex::new(UmeshBytesLru::default()))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(
                        "test-trim-rpc-2.umesh".to_string(),
                        std::sync::Arc::new(vec![0xCDu8; 128 * 1024]),
                    );
            }
            let mut out = NativeBuffer::empty();
            let req = b"{}";
            let rc = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut out,
                )
            };
            assert_eq!(rc, 0, "{method} RPC must succeed");
            let reply_str = std::str::from_utf8(unsafe {
                std::slice::from_raw_parts(out.data, out.length as usize)
            })
            .unwrap()
            .to_string();
            unsafe { unbound_android_free_buffer(out) };

            let json: serde_json::Value = serde_json::from_str(&reply_str).unwrap();
            assert!(
                json["umeshBytes"].as_u64().unwrap_or(0) >= 128 * 1024,
                "{method} must evict native .umesh MRU cache: {reply_str}"
            );
            assert!(
                json["freedBytes"].as_u64().unwrap_or(0) >= 128 * 1024,
                "{method} must report freedBytes: {reply_str}"
            );
        }

        // Control: second trim with empty caches reports 0 freed bytes.
        let second: serde_json::Value = serde_json::from_str(&trim_caches_rpc_reply()).unwrap();
        assert_eq!(second["freedBytes"].as_u64(), Some(0));
    }

    #[test]
    fn android_scene_prefetch_warms_udoc_and_textures_handles_offmain_and_clears() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_scene_prefetch_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("scenes")).unwrap();
        std::fs::create_dir_all(tmp.join("assets/Assets")).unwrap();

        let tex_guid = "11111111111111111111111111111111";
        let mat_guid = "22222222222222222222222222222222";
        let scene_pack = "scenes/Stage.unity.udoc";
        let mat_pack = "assets/Assets/Stage.mat.udoc";
        let tex_pack = "assets/Assets/Stage.png.utex";

        let rgba = [255u8, 64, 32, 255].repeat(4 * 4);
        let utex = unbound_bundle::utex::encode(
            unbound_bundle::utex::UtexFormat::Rgba8,
            true,
            4,
            4,
            &rgba,
        )
        .unwrap();
        std::fs::write(tmp.join(tex_pack), &utex).unwrap();

        let mat_docs = vec![unbound_yaml::Document {
            class_id: 21,
            file_id: 2100000,
            stripped: false,
            type_name: "Material".into(),
            body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![(
                "m_Tex".into(),
                unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                    (
                        "fileID".into(),
                        unbound_yaml::Value::Scalar("2800000".into()),
                    ),
                    ("guid".into(), unbound_yaml::Value::Scalar(tex_guid.into())),
                ])),
            )])),
        }];
        let mat_uyb = unbound_scene::encode_documents(&mat_docs);
        std::fs::write(
            tmp.join(mat_pack),
            unbound_bundle::udoc::encode(&mat_uyb).unwrap(),
        )
        .unwrap();

        let scene_docs = vec![unbound_yaml::Document {
            class_id: 23,
            file_id: 1001,
            stripped: false,
            type_name: "MeshRenderer".into(),
            body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![(
                "m_Mat".into(),
                unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                    (
                        "fileID".into(),
                        unbound_yaml::Value::Scalar("2100000".into()),
                    ),
                    ("guid".into(), unbound_yaml::Value::Scalar(mat_guid.into())),
                ])),
            )])),
        }];
        let scene_uyb = unbound_scene::encode_documents(&scene_docs);
        std::fs::write(
            tmp.join(scene_pack),
            unbound_bundle::udoc::encode(&scene_uyb).unwrap(),
        )
        .unwrap();

        let manifest = AndroidPackManifest {
            scenes: vec![crate::asset_pack::PackedSceneEntry {
                build_index: 0,
                unity_path: "Assets/Scenes/Stage.unity".into(),
                pack_path: scene_pack.into(),
            }],
            asset_index: vec![
                crate::asset_pack::PackedAssetEntry {
                    guid: tex_guid.into(),
                    unity_path: "Assets/Stage.png".into(),
                    pack_path: tex_pack.into(),
                    kind: "texture".into(),
                    main_file_id: 2800000,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                crate::asset_pack::PackedAssetEntry {
                    guid: mat_guid.into(),
                    unity_path: "Assets/Stage.mat".into(),
                    pack_path: mat_pack.into(),
                    kind: "material".into(),
                    main_file_id: 2100000,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
            ],
            ..Default::default()
        };
        register_extracted_assets(tmp.clone(), &manifest);

        // Verify Arc sharing in register_extracted_assets.
        {
            let table = extracted_assets().lock().unwrap_or_else(|e| e.into_inner());
            let by_g = table.by_guid.get(tex_guid).unwrap();
            let by_p = table.by_path.get("assets/stage.png").unwrap();
            assert!(Arc::ptr_eq(by_g, by_p));
        }

        let call_rpc = |method: &str, req: &str| -> (i32, String) {
            let mut buf = NativeBuffer::empty();
            let rc = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut buf,
                )
            };
            let body = if !buf.data.is_null() && buf.length > 0 {
                let s = unsafe { std::slice::from_raw_parts(buf.data, buf.length as usize) };
                String::from_utf8_lossy(s).into_owned()
            } else {
                String::new()
            };
            unsafe { unbound_android_free_buffer(buf) };
            (rc, body)
        };

        // 1. scene-prefetch caches root scene .udoc immediately and asynchronously warms mat .udoc
        //    + transitively referenced Stage.png texture (depth 1 hop).
        let (rc, body) = call_rpc(
            "scene-prefetch",
            r#"{"key":"Assets/Scenes/Stage.unity","packAtlases":true}"#,
        );
        assert_eq!(rc, 0, "scene-prefetch failed: {body}");
        let resp: serde_json::Value = serde_json::from_str(&body).unwrap();
        let gen1 = resp["generation"].as_u64().unwrap();
        assert!(gen1 > 0);
        assert_eq!(resp["guids"], serde_json::json!([mat_guid]));
        assert_eq!(resp["warmPrefabs"], serde_json::json!([]));

        // Wait up to 2s for background worker to decode mat .udoc and follow texture hop.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut tex_prefetched = false;
        while std::time::Instant::now() < deadline {
            if android_prefetch()
                .lock()
                .ok()
                .is_some_and(|st| st.textures.contains_key(tex_guid))
            {
                tex_prefetched = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            tex_prefetched,
            "background worker must follow .udoc material hop and prefetch texture"
        );

        // 2. offmain: load_documents consumes the cached scene .udoc cleanly.
        let offmain_key = "offmain:Assets/Scenes/Stage.unity";
        let mut doc_buf = NativeBuffer::empty();
        let doc_rc = unsafe {
            unbound_android_load_documents(
                offmain_key.as_ptr(),
                offmain_key.len() as i32,
                &mut doc_buf,
            )
        };
        assert_eq!(doc_rc, 0);
        let loaded_bytes = if !doc_buf.data.is_null() && doc_buf.length > 0 {
            unsafe { std::slice::from_raw_parts(doc_buf.data, doc_buf.length as usize) }.to_vec()
        } else {
            Vec::new()
        };
        unsafe { unbound_android_free_buffer(doc_buf) };
        assert_eq!(loaded_bytes, scene_uyb);

        // 3. take_prefetched_android_texture consumes texture and decrements byte counter.
        let (gpu_tex, info) = take_prefetched_android_texture(tex_guid).unwrap();
        assert_eq!(gpu_tex.width, 4);
        assert_eq!(info.height, 4);
        assert_eq!(
            android_prefetch().lock().unwrap().texture_bytes,
            0,
            "taking prefetched texture must decrement byte counter"
        );

        // 4. assets-prefetch warms texture directly and scene-prefetch-clear evicts it.
        let (rc2, body2) = call_rpc(
            "assets-prefetch",
            &format!(r#"{{"guids":["{}"]}}"#, tex_guid.to_ascii_uppercase()),
        );
        assert_eq!(rc2, 0, "assets-prefetch failed: {body2}");
        let gen2 = serde_json::from_str::<serde_json::Value>(&body2).unwrap()["generation"]
            .as_u64()
            .unwrap();
        assert!(gen2 > gen1);

        let deadline2 = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline2 {
            if android_prefetch()
                .lock()
                .ok()
                .is_some_and(|st| st.textures.contains_key(tex_guid))
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            android_prefetch()
                .lock()
                .unwrap()
                .textures
                .contains_key(tex_guid)
        );

        let (rc_clr, clr_body) = call_rpc(
            "scene-prefetch-clear",
            &format!(r#"{{"generation":{gen2}}}"#),
        );
        assert_eq!(rc_clr, 0);
        assert_eq!(clr_body, "true");
        assert!(android_prefetch().lock().unwrap().textures.is_empty());
        assert_eq!(android_prefetch().lock().unwrap().texture_bytes, 0);

        register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn fixed_dpi_resolution_scaling_matches_unity_formula_and_scales_safe_area_cutouts() {
        // Exact Unity FixedDPI scaling: 1080x2400 @ 420dpi, target=320, factor=1.0 -> 823x1829.
        assert_eq!(
            compute_fixed_dpi_resolution(1080, 2400, 420.0, 1, 320.0, 1.0),
            (823, 1829)
        );
        // QualitySettings.resolutionScalingFixedDPIFactor < 1.0 scales target DPI further.
        assert_eq!(
            compute_fixed_dpi_resolution(1080, 2400, 420.0, 1, 320.0, 0.75),
            (617, 1371)
        );
        // Never upscales past native resolution when target_dpi * factor >= device dpi.
        assert_eq!(
            compute_fixed_dpi_resolution(1080, 2400, 280.0, 1, 320.0, 1.0),
            (1080, 2400)
        );
        // Control: Disabled mode (0) keeps full native resolution.
        assert_eq!(
            compute_fixed_dpi_resolution(1080, 2400, 420.0, 0, 320.0, 1.0),
            (1080, 2400)
        );
        // Invalid/unset DPI keeps native resolution.
        assert_eq!(
            compute_fixed_dpi_resolution(1080, 2400, 0.0, 1, 320.0, 1.0),
            (1080, 2400)
        );

        let _guard = DISPLAY_METRICS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set_android_fixed_dpi_config(1, 320.0, 1.0);
        set_android_display_size(1080, 2400);
        set_android_display_metrics(420.0, 0, 118, 0, 63, 1, &[[490, 0, 590, 118]]);

        assert_eq!(android_display_size(), (823, 1829));

        // C-ABI display metrics scale physical notch/nav insets into 823x1829 space while keeping
        // physical Screen.dpi = 420.0.
        let mut dm = AndroidDisplayMetrics::default();
        assert_eq!(
            unsafe { unbound_android_get_display_metrics(823, 1829, &mut dm) },
            1
        );
        assert_eq!(dm.dpi, 420.0);
        // 63 * (1829/2400) = 48.01 -> 48; 118 * (1829/2400) = 89.93 -> 90; safe_h = 1829 - 90 - 48 = 1691.
        assert_eq!(dm.safe_x, 0.0);
        assert_eq!(dm.safe_y, 48.0);
        assert_eq!(dm.safe_width, 823.0);
        assert_eq!(dm.safe_height, 1691.0);
        assert_eq!(dm.cutout_count, 1);
        // Cutout top=0, bottom=118 -> scaled bottom=90 -> Unity bottom-left y = 1829 - 90 = 1739.
        assert_eq!(dm.cutouts[0].y, 1739.0);
        assert_eq!(dm.cutouts[0].height, 90.0);

        // `display-info` RPC reports the scaled 823x1829 resolution and physical DPI.
        let info_str = handle_display_info("{}").unwrap();
        let info: serde_json::Value = serde_json::from_str(&info_str).unwrap();
        assert_eq!(info["width"].as_i64(), Some(823));
        assert_eq!(info["height"].as_i64(), Some(1829));
        assert_eq!(info["dpi"].as_f64(), Some(420.0));

        // Reset FixedDPI config so sibling display-metrics tests observe Disabled defaults.
        set_android_fixed_dpi_config(0, 30.0, 1.0);
        assert_eq!(android_display_size(), (1080, 2400));
    }

    #[test]
    fn android_load_documents_handles_meta_prefix_missing_and_present() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!(
            "unbound_android_meta_doc_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("assets/Assets/UI")).unwrap();

        let guid_without_meta = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let guid_with_meta = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let pack_without_meta = "assets/Assets/UI/PanelStyle.uss";
        let pack_with_meta = "assets/Assets/UI/Theme.tss";
        std::fs::write(tmp.join(pack_without_meta), ".btn { width: 132px; }\n").unwrap();
        std::fs::write(
            tmp.join(pack_with_meta),
            "@import url(\"PanelStyle.uss\");\n",
        )
        .unwrap();
        std::fs::write(
            tmp.join(format!("{pack_with_meta}.meta")),
            "fileFormatVersion: 2\nguid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\nStyleSheetImporter:\n  disableValidation: 0\n",
        )
        .unwrap();

        let manifest = AndroidPackManifest {
            asset_index: vec![
                crate::asset_pack::PackedAssetEntry {
                    guid: guid_without_meta.into(),
                    unity_path: "Assets/UI/PanelStyle.uss".into(),
                    pack_path: pack_without_meta.into(),
                    kind: "stylesheet".into(),
                    main_file_id: 7433441132597879392,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                crate::asset_pack::PackedAssetEntry {
                    guid: guid_with_meta.into(),
                    unity_path: "Assets/UI/Theme.tss".into(),
                    pack_path: pack_with_meta.into(),
                    kind: "stylesheet".into(),
                    main_file_id: -4733365628477956816,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
            ],
            ..Default::default()
        };
        register_extracted_assets(tmp.clone(), &manifest);

        let load_doc = |key: &str| -> (i32, Vec<u8>) {
            let mut buf = NativeBuffer::empty();
            let rc =
                unsafe { unbound_android_load_documents(key.as_ptr(), key.len() as i32, &mut buf) };
            let bytes = if !buf.data.is_null() && buf.length > 0 {
                unsafe { std::slice::from_raw_parts(buf.data, buf.length as usize) }.to_vec()
            } else {
                Vec::new()
            };
            unsafe { unbound_android_free_buffer(buf) };
            (rc, bytes)
        };

        // 1. Packed asset without .meta returns status 0 + empty_uyb2() (matches standalone/iOS).
        let (rc_no_meta, bytes_no_meta) = load_doc(&format!("meta:{guid_without_meta}"));
        assert_eq!(
            rc_no_meta, 0,
            "meta:<guid> without packed .meta must succeed"
        );
        assert_eq!(bytes_no_meta, unbound_scene::empty_uyb2());

        // 2. Packed asset with .meta returns status 0 + encoded importer YAML document.
        let (rc_with_meta, bytes_with_meta) = load_doc(&format!("meta:{guid_with_meta}"));
        assert_eq!(
            rc_with_meta, 0,
            "meta:<guid> with packed .meta must succeed"
        );
        assert_ne!(bytes_with_meta, unbound_scene::empty_uyb2());
        assert!(
            bytes_with_meta.starts_with(b"UYB2") || bytes_with_meta.starts_with(b"UYB3"),
            "encoded meta document must start with UYB2/UYB3 magic"
        );
        assert!(
            bytes_with_meta
                .windows(b"StyleSheetImporter".len())
                .any(|w| w == b"StyleSheetImporter"),
            "encoded meta document must preserve importer type name"
        );

        // 3. Fallback meta/<guid>.meta resolves even for GUIDs absent from by_guid.
        let guid_meta_dir_only = "dddddddddddddddddddddddddddddddd";
        std::fs::create_dir_all(tmp.join("meta")).unwrap();
        std::fs::write(
            tmp.join(format!("meta/{guid_meta_dir_only}.meta")),
            "fileFormatVersion: 2\nguid: dddddddddddddddddddddddddddddddd\nScriptedImporter:\n  disableValidation: 1\n",
        )
        .unwrap();
        let (rc_meta_dir, bytes_meta_dir) = load_doc(&format!("meta:{guid_meta_dir_only}"));
        assert_eq!(rc_meta_dir, 0);
        assert!(
            bytes_meta_dir
                .windows(b"ScriptedImporter".len())
                .any(|w| w == b"ScriptedImporter"),
            "meta/<guid>.meta fallback must load importer document even when GUID is not in by_guid"
        );

        // 4. Unknown GUID under meta: still returns empty_uyb2() with status 0.
        let (rc_unknown_meta, bytes_unknown_meta) =
            load_doc("meta:cccccccccccccccccccccccccccccccc");
        assert_eq!(rc_unknown_meta, 0);
        assert_eq!(bytes_unknown_meta, unbound_scene::empty_uyb2());

        // 5. Control: missing non-meta document request still returns status 1.
        let (rc_missing, _) = load_doc("Assets/UI/DoesNotExist.uss");
        assert_eq!(rc_missing, 1);

        register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn scene_prefetch_walks_multi_hop_prefabs_umesh_prioritizes_docs_and_skips_consumed_textures() {
        let _assets_guard = EXTRACTED_ASSETS_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = trim_native_caches();

        let tmp = std::env::temp_dir().join(format!(
            "unbound-android-prefetch-multihop-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("assets")).unwrap();

        let make_ref_doc = |class_id: i32, file_id: i64, type_name: &str, guid: &str| {
            let docs = vec![unbound_yaml::Document {
                class_id,
                file_id,
                stripped: false,
                type_name: type_name.into(),
                body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![(
                    "m_Ref".into(),
                    unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                        ("fileID".into(), unbound_yaml::Value::Scalar("1001".into())),
                        ("guid".into(), unbound_yaml::Value::Scalar(guid.into())),
                    ])),
                )])),
            }];
            unbound_scene::encode_documents(&docs)
        };

        // 1. Unit check for doc-first queue ordering: newly pushed Doc tasks jump ahead of queued
        //    Texture / UmeshDocs / Audio tasks while preserving batch order.
        let dummy_asset = Arc::new(IndexedAsset {
            guid: "11111111111111111111111111111111".into(),
            unity_path: "Assets/T.png".into(),
            pack_path: "assets/t.png".into(),
            local_file: tmp.join("assets/t.png"),
            kind: "texture".into(),
            main_file_id: 2800000,
            main_name: None,
            texture: None,
            audio: None,
        });
        let mut q = VecDeque::new();
        q.push_back(AndroidPrefetchTask::Texture {
            generation: 1,
            asset: Arc::clone(&dummy_asset),
        });
        enqueue_android_prefetch_into_queue(
            &mut q,
            vec![
                AndroidPrefetchTask::Doc {
                    generation: 1,
                    pack_path: "assets/doc_a.udoc".into(),
                    local_file: tmp.join("assets/doc_a.udoc"),
                    follow_depth: 2,
                },
                AndroidPrefetchTask::Doc {
                    generation: 1,
                    pack_path: "assets/doc_b.udoc".into(),
                    local_file: tmp.join("assets/doc_b.udoc"),
                    follow_depth: 2,
                },
                AndroidPrefetchTask::UmeshDocs {
                    generation: 1,
                    pack_path: "assets/model.umesh".into(),
                    local_file: tmp.join("assets/model.umesh"),
                    follow_depth: 1,
                },
            ],
        );
        let order: Vec<&str> = q
            .iter()
            .map(|t| match t {
                AndroidPrefetchTask::Doc { pack_path, .. } => pack_path.as_str(),
                AndroidPrefetchTask::UmeshDocs { pack_path, .. } => pack_path.as_str(),
                AndroidPrefetchTask::Texture { .. } => "texture",
                AndroidPrefetchTask::Audio { .. } => "audio",
            })
            .collect();
        assert_eq!(
            order,
            vec![
                "assets/doc_a.udoc",
                "assets/doc_b.udoc",
                "texture",
                "assets/model.umesh"
            ],
            "Doc tasks must jump ahead of queued Texture tasks in batch order"
        );

        // 2. Build a 4-hop chain (Scene -> Prefab -> NestedPrefab -> Material -> DeepTexture)
        //    plus a `.umesh` branch (Scene -> Model.umesh -> ModelTex) and a direct ConsumedTex.
        let deep_tex_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let model_tex_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let consumed_tex_guid = "cccccccccccccccccccccccccccccccc";
        let mat_guid = "dddddddddddddddddddddddddddddddd";
        let nested_prefab_guid = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
        let root_prefab_guid = "11111111111111111111111111111112";
        let model_guid = "22222222222222222222222222222223";

        let png_img = image::RgbaImage::from_pixel(4, 4, image::Rgba([0x20, 0x80, 0xE0, 0xFF]));
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(png_img)
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        std::fs::write(tmp.join("assets/deep.png"), &png_bytes).unwrap();
        std::fs::write(tmp.join("assets/model.png"), &png_bytes).unwrap();
        std::fs::write(tmp.join("assets/consumed.png"), &png_bytes).unwrap();

        let mat_uyb = make_ref_doc(21, 2100000, "Material", deep_tex_guid);
        std::fs::write(
            tmp.join("assets/mat.udoc"),
            unbound_bundle::udoc::encode(&mat_uyb).unwrap(),
        )
        .unwrap();
        let nested_uyb = make_ref_doc(1, 1001, "GameObject", mat_guid);
        std::fs::write(
            tmp.join("assets/nested.udoc"),
            unbound_bundle::udoc::encode(&nested_uyb).unwrap(),
        )
        .unwrap();
        let root_prefab_uyb = make_ref_doc(1, 1001, "GameObject", nested_prefab_guid);
        std::fs::write(
            tmp.join("assets/root_prefab.udoc"),
            unbound_bundle::udoc::encode(&root_prefab_uyb).unwrap(),
        )
        .unwrap();

        // Build a real `.umesh` container whose docs blob references `model_tex_guid`.
        let model_uyb = make_ref_doc(23, 1001, "MeshRenderer", model_tex_guid);
        let umesh_blob = unbound_bundle::umesh::encode(1001, &model_uyb, &[]).unwrap();
        std::fs::write(tmp.join("assets/car.umesh"), &umesh_blob).unwrap();

        let scene_docs = vec![unbound_yaml::Document {
            class_id: 1001,
            file_id: 1,
            stripped: false,
            type_name: "PrefabInstance".into(),
            body: unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                (
                    "m_SourcePrefab".into(),
                    unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                        ("fileID".into(), unbound_yaml::Value::Scalar("1001".into())),
                        (
                            "guid".into(),
                            unbound_yaml::Value::Scalar(root_prefab_guid.into()),
                        ),
                    ])),
                ),
                (
                    "m_Model".into(),
                    unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                        ("fileID".into(), unbound_yaml::Value::Scalar("1001".into())),
                        (
                            "guid".into(),
                            unbound_yaml::Value::Scalar(model_guid.into()),
                        ),
                    ])),
                ),
                (
                    "m_DirectTex".into(),
                    unbound_yaml::Value::Map(unbound_yaml::Map::from(vec![
                        (
                            "fileID".into(),
                            unbound_yaml::Value::Scalar("2800000".into()),
                        ),
                        (
                            "guid".into(),
                            unbound_yaml::Value::Scalar(consumed_tex_guid.into()),
                        ),
                    ])),
                ),
            ])),
        }];
        let scene_uyb = unbound_scene::encode_documents(&scene_docs);
        std::fs::write(
            tmp.join("assets/level.udoc"),
            unbound_bundle::udoc::encode(&scene_uyb).unwrap(),
        )
        .unwrap();

        let entry =
            |guid: &str, unity: &str, pack: &str, kind: &str| crate::asset_pack::PackedAssetEntry {
                guid: guid.into(),
                unity_path: unity.into(),
                pack_path: pack.into(),
                kind: kind.into(),
                main_file_id: 1001,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            };
        let manifest = AndroidPackManifest {
            scenes: vec![crate::asset_pack::PackedSceneEntry {
                build_index: 0,
                unity_path: "Assets/Scenes/Level.unity".into(),
                pack_path: "assets/level.udoc".into(),
            }],
            asset_index: vec![
                entry(
                    deep_tex_guid,
                    "Assets/Deep.png",
                    "assets/deep.png",
                    "texture",
                ),
                entry(
                    model_tex_guid,
                    "Assets/Model.png",
                    "assets/model.png",
                    "texture",
                ),
                entry(
                    consumed_tex_guid,
                    "Assets/Consumed.png",
                    "assets/consumed.png",
                    "texture",
                ),
                entry(mat_guid, "Assets/Mat.mat", "assets/mat.udoc", "material"),
                entry(
                    nested_prefab_guid,
                    "Assets/Nested.prefab",
                    "assets/nested.udoc",
                    "prefab",
                ),
                entry(
                    root_prefab_guid,
                    "Assets/Root.prefab",
                    "assets/root_prefab.udoc",
                    "prefab",
                ),
                entry(model_guid, "Assets/Car.fbx", "assets/car.umesh", "model"),
            ],
            ..Default::default()
        };
        register_extracted_assets(tmp.clone(), &manifest);

        let call_rpc = |method: &str, req: &str| -> (i32, String) {
            let mut buf = NativeBuffer::empty();
            let rc = unsafe {
                unbound_android_call(
                    method.as_ptr(),
                    method.len() as i32,
                    req.as_ptr(),
                    req.len() as i32,
                    &mut buf,
                )
            };
            let body = if !buf.data.is_null() && buf.length > 0 {
                let s = unsafe { std::slice::from_raw_parts(buf.data, buf.length as usize) };
                String::from_utf8_lossy(s).into_owned()
            } else {
                String::new()
            };
            unsafe { unbound_android_free_buffer(buf) };
            (rc, body)
        };

        let (rc, body) = call_rpc(
            "scene-prefetch",
            r#"{"key":"Assets/Scenes/Level.unity","packAtlases":true}"#,
        );
        assert_eq!(rc, 0, "scene-prefetch failed: {body}");
        let gen1 = serde_json::from_str::<serde_json::Value>(&body).unwrap()["generation"]
            .as_u64()
            .unwrap();
        assert!(gen1 > 0);

        // Wait for background workers to walk all 3 hops (Scene -> RootPrefab -> NestedPrefab ->
        // Material -> DeepTexture) AND warm Car.umesh docs + ModelTex.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut ready = false;
        while std::time::Instant::now() < deadline {
            if android_prefetch().lock().ok().is_some_and(|st| {
                st.textures.contains_key(deep_tex_guid)
                    && st.textures.contains_key(model_tex_guid)
                    && st.docs.contains_key("assets/car.umesh")
            }) {
                ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            ready,
            "multi-hop scene-prefetch must warm deep prefab->material->texture AND .umesh docs->texture"
        );

        // Consuming the prefetched `.umesh` via unbound_android_load_documents succeeds cleanly
        // and drains its prefetched doc entry.
        let model_key = "Assets/Car.fbx";
        let mut doc_buf = NativeBuffer::empty();
        let doc_rc = unsafe {
            unbound_android_load_documents(model_key.as_ptr(), model_key.len() as i32, &mut doc_buf)
        };
        assert_eq!(doc_rc, 0);
        let loaded_model_uyb = if !doc_buf.data.is_null() && doc_buf.length > 0 {
            unsafe { std::slice::from_raw_parts(doc_buf.data, doc_buf.length as usize) }.to_vec()
        } else {
            Vec::new()
        };
        unsafe { unbound_android_free_buffer(doc_buf) };
        assert_eq!(loaded_model_uyb, model_uyb);
        assert!(
            !android_prefetch()
                .lock()
                .unwrap()
                .docs
                .contains_key("assets/car.umesh"),
            "loading prefetched .umesh docs must consume its cache entry"
        );

        // 3. Anti-collision consumed-texture skip: mark `consumed_tex_guid` as already imported in
        //    the active generation, verify worker insert skips it, then clear generation and verify
        //    a later generation can prefetch it again (e.g. after UnloadUnusedAssets).
        let _ = take_prefetched_android_texture(consumed_tex_guid);
        let (reused_tex, reused_info) = take_prefetched_android_texture(deep_tex_guid).unwrap();
        mark_android_texture_consumed(consumed_tex_guid);
        insert_prefetched_android_texture(gen1, consumed_tex_guid.into(), reused_tex, reused_info);
        assert!(
            !android_prefetch()
                .lock()
                .unwrap()
                .textures
                .contains_key(consumed_tex_guid),
            "already-consumed texture in active generation must not be retained in prefetch cache"
        );

        let _ = call_rpc(
            "scene-prefetch-clear",
            &format!(r#"{{"generation":{gen1}}}"#),
        );
        let (rc2, body2) = call_rpc(
            "assets-prefetch",
            &format!(r#"{{"guids":["{consumed_tex_guid}"]}}"#),
        );
        assert_eq!(rc2, 0, "second assets-prefetch failed: {body2}");
        let deadline2 = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut reprefetched = false;
        while std::time::Instant::now() < deadline2 {
            if android_prefetch()
                .lock()
                .ok()
                .is_some_and(|st| st.textures.contains_key(consumed_tex_guid))
            {
                reprefetched = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            reprefetched,
            "after clearing prior generation, a subsequent generation must be able to prefetch the texture again"
        );

        // 4. Multi-entry UmeshBytesLru holds multiple small models within the 4 MiB ceiling and
        //    evicts oldest entries cleanly without exceeding the budget.
        let mut lru = UmeshBytesLru::default();
        for i in 0..10usize {
            lru.insert(
                format!("assets/m{i}.umesh"),
                Arc::new(vec![i as u8; 256 * 1024]),
            );
        }
        assert_eq!(lru.entries.len(), UMESH_LRU_CACHE_MAX_ENTRIES);
        assert_eq!(lru.total_bytes, UMESH_LRU_CACHE_MAX_ENTRIES * 256 * 1024);
        assert!(lru.get("assets/m0.umesh").is_none());
        assert!(lru.get("assets/m9.umesh").is_some());
        // Inserting a 3 MiB entry evicts older 256 KiB entries to stay <= 4 MiB.
        lru.insert(
            "assets/big.umesh".into(),
            Arc::new(vec![0xFF; 3 * 1024 * 1024]),
        );
        assert!(lru.total_bytes <= UMESH_MRU_CACHE_MAX_BYTES);
        assert!(lru.get("assets/big.umesh").is_some());
        let before_clear = lru.total_bytes;
        assert!(before_clear > 0);
        assert_eq!(lru.clear(), before_clear);
        assert!(lru.entries.is_empty());
        assert_eq!(lru.total_bytes, 0);

        let _ = trim_native_caches();
        register_extracted_assets(PathBuf::new(), &AndroidPackManifest::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
