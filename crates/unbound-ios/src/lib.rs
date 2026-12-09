//! Standalone iOS static runtime library (`libunbound_ios.a`):
//! - `wgpu` Metal surface attached to `UnityAppController`'s `CAMetalLayer`
//! - `IUnityInterfaces`, `IUnityGraphics`, `IUnityGraphicsMetal` / `V1` / `V2`, and
//!   `UnityRegisterRenderingPluginV5` / `UnityRegisterRenderingPlugin`
//! - Thread-safe `UnitySendMessage` queue and `UIApplicationDelegate` lifecycle bridge
//!   (`didFinishLaunchingWithOptions`, `didBecomeActive`, `willResignActive`, `openURL`,
//!   `continueUserActivity`)
pub mod manifest;
pub mod messages;
#[cfg(target_os = "ios")]
pub mod metal_plugin;
pub mod plugins;
#[cfg(target_os = "ios")]
pub mod renderer;

use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

pub(crate) fn ios_log_info(msg: &str) {
    #[cfg(target_os = "ios")]
    {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "[Unbound] {msg}");
    }
    #[cfg(not(target_os = "ios"))]
    tracing::info!("{msg}");
}

pub(crate) fn ios_log_error(msg: &str) {
    #[cfg(target_os = "ios")]
    {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "[Unbound][ERROR] {msg}");
    }
    #[cfg(not(target_os = "ios"))]
    tracing::error!("{msg}");
}

struct IosEngineState {
    manifest: manifest::IosPackManifest,
    #[cfg(target_os = "ios")]
    renderer: Option<renderer::IosMetalRenderer>,
    paused: bool,
    frame_count: u64,
    initialized: bool,
}

impl Default for IosEngineState {
    fn default() -> Self {
        Self {
            manifest: manifest::IosPackManifest::default(),
            #[cfg(target_os = "ios")]
            renderer: None,
            paused: false,
            frame_count: 0,
            initialized: false,
        }
    }
}

static ENGINE: OnceLock<Mutex<IosEngineState>> = OnceLock::new();

fn engine() -> &'static Mutex<IosEngineState> {
    ENGINE.get_or_init(|| Mutex::new(IosEngineState::default()))
}

/// Initializes the iOS engine state from the app bundle's `Data` directory.
/// Returns `0` on success.
///
/// # Safety
/// `bundle_data_dir`, if non-null, must point to a NUL-terminated UTF-8 path string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_init(bundle_data_dir: *const c_char) -> i32 {
    let manifest = if bundle_data_dir.is_null() {
        manifest::IosPackManifest::default()
    } else {
        let dir_str = unsafe { CStr::from_ptr(bundle_data_dir) }.to_string_lossy();
        manifest::load_from_data_dir(Path::new(dir_str.as_ref()))
    };

    plugins::init_graphics_interface();
    ios_log_info(&format!(
        "unbound_ios_init '{}' ({}) v{} ({}) scenes={} managed={} plugins={}",
        manifest.product_name,
        manifest.bundle_identifier,
        manifest.version_name,
        manifest.build_number,
        manifest.scenes.len(),
        manifest.managed_assemblies.len(),
        manifest.native_plugins.len(),
    ));

    let mut state = engine()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.manifest = manifest;
    state.initialized = true;
    0
}

/// Attaches the `wgpu` Metal surface to `UnityAppController`'s `CAMetalLayer`, wires
/// `IUnityGraphicsMetal{,V1,V2}`, and notifies all statically registered rendering plugins.
/// Returns `0` on success, non-zero on failure.
///
/// # Safety
/// `ca_metal_layer` must be a valid `CAMetalLayer*` on iOS.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_attach_metal_layer(
    ca_metal_layer: *mut c_void,
    width: u32,
    height: u32,
) -> i32 {
    #[cfg(target_os = "ios")]
    {
        let manifest = {
            let state = engine()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.manifest.clone()
        };
        match unsafe { renderer::IosMetalRenderer::new(ca_metal_layer, width, height, &manifest) } {
            Ok(renderer) => {
                {
                    let mut state = engine()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.renderer = Some(renderer);
                }
                plugins::notify_device_initialized();
                ios_log_info(&format!(
                    "Metal surface attached ({width}x{height}) and plugins initialized"
                ));
                0
            }
            Err(err) => {
                ios_log_error(&format!("unbound_ios_attach_metal_layer failed: {err:#}"));
                -1
            }
        }
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (ca_metal_layer, width, height);
        plugins::notify_device_initialized();
        0
    }
}

/// Updates the Metal drawable size when the view's bounds or scale change.
#[unsafe(no_mangle)]
pub extern "C" fn unbound_ios_resize(width: u32, height: u32) {
    #[cfg(target_os = "ios")]
    {
        let mut state = engine()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(renderer) = &mut state.renderer {
            renderer.resize(width, height);
        }
    }
    #[cfg(not(target_os = "ios"))]
    let _ = (width, height);
}

/// Renders one frame on the `CADisplayLink` tick, draining queued `UnitySendMessage` items,
/// lifecycle events, and native rendering plugin events. Returns `0` on success.
#[unsafe(no_mangle)]
pub extern "C" fn unbound_ios_render_frame() -> i32 {
    let dispatched = messages::dispatch_pending_unity_messages();
    for ev in messages::drain_lifecycle_events() {
        ios_log_info(&format!("lifecycle {ev:?}"));
    }

    let mut state = engine()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.paused {
        return 0;
    }

    #[cfg(target_os = "ios")]
    if let Some(renderer) = &mut state.renderer {
        if let Err(err) = renderer.render_frame() {
            ios_log_error(&format!("render_frame failed: {err:#}"));
            return -1;
        }
    }
    state.frame_count += 1;
    if state.frame_count == 1 || (dispatched > 0 && state.frame_count <= 5) {
        ios_log_info(&format!(
            "rendered Metal frame #{} (dispatched_messages={dispatched})",
            state.frame_count
        ));
    }
    0
}

/// Pauses rendering (e.g. `applicationWillResignActive` / `applicationDidEnterBackground`).
#[unsafe(no_mangle)]
pub extern "C" fn unbound_ios_pause() {
    let mut state = engine()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !state.paused {
        state.paused = true;
        drop(state);
        plugins::notify_before_reset();
    }
}

/// Resumes rendering (e.g. `applicationDidBecomeActive`).
#[unsafe(no_mangle)]
pub extern "C" fn unbound_ios_resume() {
    let mut state = engine()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.paused {
        state.paused = false;
        drop(state);
        plugins::notify_after_reset();
    }
}

/// Shuts down plugins and releases Metal resources (`applicationWillTerminate`).
#[unsafe(no_mangle)]
pub extern "C" fn unbound_ios_shutdown() {
    plugins::shutdown_plugins();
    let mut state = engine()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ios_log_info(&format!(
        "unbound_ios_shutdown after {} frames",
        state.frame_count
    ));
    #[cfg(target_os = "ios")]
    {
        state.renderer = None;
    }
    state.initialized = false;
}

/// Records an iOS `UIApplicationDelegate` lifecycle or deep-link event.
///
/// # Safety
/// `payload`, if non-null, must point to a NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_lifecycle_event(kind: i32, payload: *const c_char) {
    let text = if payload.is_null() {
        None
    } else {
        Some(
            unsafe { CStr::from_ptr(payload) }
                .to_string_lossy()
                .into_owned(),
        )
    };
    if let Some(event) = messages::IosLifecycleEvent::from_code(kind, text) {
        messages::enqueue_lifecycle_event(event);
    }
}

/// Thread-safe `UnitySendMessage` queue entry point called by `UnityAppController` and native SDKs.
///
/// # Safety
/// Non-null pointers must reference valid NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_unity_send_message(
    obj: *const c_char,
    method: *const c_char,
    msg: *const c_char,
) {
    unsafe { messages::enqueue_unity_message_cstr(obj, method, msg) };
}

/// Standard Unity iOS C ABI entry point `UnitySendMessage(obj, method, msg)`.
///
/// # Safety
/// Non-null pointers must reference valid NUL-terminated C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn UnitySendMessage(
    obj: *const c_char,
    method: *const c_char,
    msg: *const c_char,
) {
    unsafe { unbound_ios_unity_send_message(obj, method, msg) };
}

/// Standard Unity iOS static plugin registration entry point `UnityRegisterRenderingPluginV5`.
#[unsafe(no_mangle)]
pub extern "C" fn UnityRegisterRenderingPluginV5(
    load: Option<plugins::UnityPluginLoadFn>,
    unload: Option<plugins::UnityPluginUnloadFn>,
) {
    plugins::register_rendering_plugin_v5(load, unload);
}

/// Legacy Unity iOS static plugin registration entry point `UnityRegisterRenderingPlugin`.
#[unsafe(no_mangle)]
pub extern "C" fn UnityRegisterRenderingPlugin(
    load: Option<plugins::UnityPluginLoadFn>,
    unload: Option<plugins::UnityPluginUnloadFn>,
) {
    plugins::register_rendering_plugin_v5(load, unload);
}

/// Queues a plugin rendering callback (`GL.IssuePluginEvent`).
#[unsafe(no_mangle)]
pub extern "C" fn unbound_ios_issue_plugin_event(
    callback: Option<plugins::UnityRenderingEvent>,
    event_id: i32,
) {
    plugins::issue_plugin_event(callback, event_id);
}

/// Queues a plugin rendering callback with user data (`CommandBuffer.IssuePluginEventAndData`).
#[unsafe(no_mangle)]
pub extern "C" fn unbound_ios_issue_plugin_event_and_data(
    callback: Option<plugins::UnityRenderingEventAndData>,
    event_id: i32,
    data: *mut c_void,
) {
    plugins::issue_plugin_event_and_data(callback, event_id, data);
}

/// Registers a managed/native sink to receive drained `UnitySendMessage` items.
#[unsafe(no_mangle)]
pub extern "C" fn unbound_ios_set_message_callback(sink: Option<messages::MessageCallback>) {
    messages::set_message_sink(sink);
}
