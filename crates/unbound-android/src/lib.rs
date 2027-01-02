//! Standalone Android runtime (`libunbound.so`):
//! - `android_main` entry point via `android-activity` (`NativeActivity`) + `winit` Android loop
//! - Embedded .NET 10 CoreCLR (`libcoreclr.so`) managed host running real `UnityEngine.CoreModule`
//!   and game `MonoBehaviour` scripts (`managed_host`)
//! - `wgpu` Vulkan / OpenGL ES 3 surface & 3D scene renderer driven by `assets/unbound/manifest.json`
//! - Real `JavaVM*` / `JNIEnv*` bridge (`jni_bridge`) backing `UnityEngine.AndroidJNI` and
//!   `com.unity3d.player.UnityPlayer`
//! - Unity Native Plugin ABI (`plugins`) sharing `unbound_plugin_api` (`IUnityInterfaces`,
//!   `IUnityGraphics`, `IUnityGraphicsVulkan`, `UnityPluginLoad`, `UnityPluginUnload`)
pub mod asset_pack;
pub mod audio;
pub mod bundles;
pub use unbound_mobile_runtime::fonts;
pub mod jni_bridge;
pub mod managed_host;
pub mod plugins;
pub mod unified_render;

/// Android `ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW` threshold (level 10).
/// Levels at or above this (`RUNNING_LOW=10`, `RUNNING_CRITICAL=15`, `UI_HIDDEN=20`,
/// `BACKGROUND=40`, `MODERATE=60`, `COMPLETE=80`) trigger native cache eviction.
pub const TRIM_MEMORY_RUNNING_LOW: i32 = 10;

/// Returns whether an Android `ComponentCallbacks2.onTrimMemory(level)` callback warrants
/// evicting transient native decode and AssetBundle caches.
pub const fn should_trim_for_memory_level(level: i32) -> bool {
    level >= TRIM_MEMORY_RUNNING_LOW
}

#[cfg(target_os = "android")]
mod logcat {
    use std::ffi::{CString, c_char, c_int};

    const ANDROID_LOG_INFO: c_int = 4;
    const ANDROID_LOG_WARN: c_int = 5;
    const ANDROID_LOG_ERROR: c_int = 6;
    const TAG: &std::ffi::CStr = c"Unbound";

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    pub fn write(prio: c_int, msg: &str) {
        if let Ok(c) = CString::new(msg) {
            unsafe {
                __android_log_write(prio, TAG.as_ptr(), c.as_ptr());
            }
        }
    }

    pub fn info(msg: &str) {
        write(ANDROID_LOG_INFO, msg);
    }

    pub fn warn(msg: &str) {
        write(ANDROID_LOG_WARN, msg);
    }

    pub fn error(msg: &str) {
        write(ANDROID_LOG_ERROR, msg);
    }
}

#[cfg(target_os = "android")]
mod android_tracing {
    use std::fmt;
    use tracing::{
        Event, Level, Metadata, Subscriber,
        field::{Field, Visit},
        span::{Attributes, Id, Record},
    };

    struct MsgVisitor(String);
    impl Visit for MsgVisitor {
        fn record_str(&mut self, field: &Field, value: &str) {
            if field.name() == "message" {
                self.0.push_str(value);
            } else {
                let _ = fmt::write(&mut self.0, format_args!(" {}={value}", field.name()));
            }
        }
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            if field.name() == "message" {
                let _ = fmt::write(&mut self.0, format_args!("{value:?}"));
            } else {
                let _ = fmt::write(&mut self.0, format_args!(" {}={value:?}", field.name()));
            }
        }
    }

    struct AndroidTracingSubscriber;
    impl Subscriber for AndroidTracingSubscriber {
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            crate::android_tracing_allows(*metadata.level(), metadata.target())
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let meta = event.metadata();
            if !crate::android_tracing_allows(*meta.level(), meta.target()) {
                return;
            }
            let mut v = MsgVisitor(String::new());
            event.record(&mut v);
            let msg = format!("[{}][{}] {}", meta.level(), meta.target(), v.0);
            match *meta.level() {
                Level::ERROR => crate::android_log_error(&msg),
                Level::WARN => crate::android_log_warn(&msg),
                _ => crate::android_log_info(&msg),
            }
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    pub(crate) fn install() {
        let _ = tracing::subscriber::set_global_default(AndroidTracingSubscriber);
    }
}

/// Explicit allow-list of `tracing` targets forwarded to Android logcat at `Level::INFO`.
///
/// Only one-shot startup, shader warmup, persistent GL/GLES program cache, and deduplicated
/// compressed-texture transcode telemetry targets are permitted so per-frame paths remain silent
/// and logcat stays well within `< 3 MiB` over 5 minutes.
const ANDROID_INFO_TELEMETRY_TARGETS: &[&str] = &[
    "unbound_render::executor::warmup",
    "unbound_render::resources::formats",
    "unbound_render::gles_program_cache",
];

/// Returns `true` when a tracing event at `level` from `target` should be forwarded to Android
/// logcat (`ERROR`/`WARN` always pass; `INFO` passes only for [`ANDROID_INFO_TELEMETRY_TARGETS`];
/// `DEBUG`/`TRACE` are always suppressed).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn android_tracing_allows(level: tracing::Level, target: &str) -> bool {
    if level <= tracing::Level::WARN {
        return true;
    }
    level == tracing::Level::INFO && ANDROID_INFO_TELEMETRY_TARGETS.contains(&target)
}

pub(crate) fn android_log_info(msg: &str) {
    #[cfg(target_os = "android")]
    logcat::info(msg);
    #[cfg(not(target_os = "android"))]
    tracing::info!("{msg}");
}

pub(crate) fn android_log_warn(msg: &str) {
    #[cfg(target_os = "android")]
    logcat::warn(msg);
    #[cfg(not(target_os = "android"))]
    tracing::warn!("{msg}");
}

pub(crate) fn android_log_error(msg: &str) {
    #[cfg(target_os = "android")]
    logcat::error(msg);
    #[cfg(not(target_os = "android"))]
    tracing::error!("{msg}");
}

#[cfg(target_os = "android")]
mod app_loop {
    use crate::asset_pack::{AndroidPackManifest, load_android_manifest};
    use crate::jni_bridge;
    use crate::managed_host::{AndroidManagedHost, AndroidManagedPreboot};
    use crate::plugins;
    use crate::unified_render::AndroidUnifiedRenderer;
    use std::sync::Arc;
    use std::time::Instant;
    use winit::application::ApplicationHandler;
    use winit::event::{ElementState, TouchPhase, WindowEvent};
    use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
    use winit::keyboard::{Key, KeyCode as WinitKeyCode, NamedKey, PhysicalKey};
    use winit::platform::android::EventLoopBuilderExtAndroid;
    use winit::platform::android::activity::AndroidApp;
    use winit::window::{Window, WindowAttributes, WindowId};

    struct UnboundAndroidApp {
        android_app: AndroidApp,
        manifest: AndroidPackManifest,
        prefetched_managed: Option<std::thread::JoinHandle<anyhow::Result<AndroidManagedPreboot>>>,
        prefetched_audio: Option<std::thread::JoinHandle<()>>,
        prefetched_shaders: Option<std::thread::JoinHandle<()>>,
        window: Option<Arc<Window>>,
        renderer: Option<AndroidUnifiedRenderer>,
        managed: Option<AndroidManagedHost>,
        managed_attempted: bool,
        plugins_initialized: bool,
        last_frame: Instant,
        frame_count: u64,
        perf_window_frames: u32,
        perf_tick_us: u64,
        perf_present_frames: u64,
        perf_present_us: u64,
        view_size: (u32, u32),
    }

    impl UnboundAndroidApp {
        fn new(
            android_app: AndroidApp,
            manifest: AndroidPackManifest,
            prefetched_managed: Option<
                std::thread::JoinHandle<anyhow::Result<AndroidManagedPreboot>>,
            >,
            prefetched_audio: Option<std::thread::JoinHandle<()>>,
            prefetched_shaders: Option<std::thread::JoinHandle<()>>,
        ) -> Self {
            Self {
                android_app,
                manifest,
                prefetched_managed,
                prefetched_audio,
                prefetched_shaders,
                window: None,
                renderer: None,
                managed: None,
                managed_attempted: false,
                plugins_initialized: false,
                last_frame: Instant::now(),
                frame_count: 0,
                perf_window_frames: 0,
                perf_tick_us: 0,
                perf_present_frames: 0,
                perf_present_us: 0,
                view_size: (0, 0),
            }
        }
        fn drain_and_dispatch_lifecycle(&self) {
            for ev in jni_bridge::drain_lifecycle_events() {
                crate::android_log_info(&format!("Unbound: lifecycle {ev:?}"));
                match ev {
                    jni_bridge::AndroidLifecycleEvent::Lifecycle(ref name) => {
                        if name == "onPause" {
                            crate::audio::pause_device();
                            crate::managed_host::dispatch_lifecycle(1, 1, None);
                        } else if name == "onResume" {
                            crate::audio::resume_device();
                            crate::managed_host::dispatch_lifecycle(1, 0, None);
                        }
                    }
                    jni_bridge::AndroidLifecycleEvent::WindowFocusChanged(has_focus) => {
                        crate::managed_host::dispatch_lifecycle(2, i32::from(has_focus), None);
                    }
                    jni_bridge::AndroidLifecycleEvent::LowMemory => {
                        let stats = crate::managed_host::trim_native_caches();
                        crate::android_log_info(&format!(
                            "Unbound: LowMemory trimmed native caches (freed_bytes={}, open_bundle_blocks={}, bundle_blocks={}, font_bytes={}, subdocs={}, editor_resources={})",
                            stats.freed_bytes,
                            stats.cleared_open_bundle_bytes,
                            stats.cleared_bundle_block_cache_bytes,
                            stats.cleared_font_bytes,
                            stats.cleared_subdoc_cache,
                            stats.cleared_editor_resources,
                        ));
                        crate::managed_host::dispatch_lifecycle(3, 0, None);
                        crate::managed_host::purge_native_allocator();
                    }
                    jni_bridge::AndroidLifecycleEvent::TrimMemory(level)
                        if crate::should_trim_for_memory_level(level) =>
                    {
                        let stats = crate::managed_host::trim_native_caches();
                        crate::android_log_info(&format!(
                            "Unbound: TrimMemory(level={level}) trimmed native caches (freed_bytes={}, open_bundle_blocks={}, bundle_blocks={}, font_bytes={}, subdocs={}, editor_resources={})",
                            stats.freed_bytes,
                            stats.cleared_open_bundle_bytes,
                            stats.cleared_bundle_block_cache_bytes,
                            stats.cleared_font_bytes,
                            stats.cleared_subdoc_cache,
                            stats.cleared_editor_resources,
                        ));
                        crate::managed_host::dispatch_lifecycle(5, level, None);
                        crate::managed_host::purge_native_allocator();
                    }
                    jni_bridge::AndroidLifecycleEvent::NewIntent { ref data_uri, .. }
                        if !data_uri.is_empty() =>
                    {
                        crate::managed_host::dispatch_lifecycle(4, 0, Some(data_uri));
                    }
                    _ => {}
                }
            }
        }
    }

    impl ApplicationHandler for UnboundAndroidApp {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            event_loop.set_control_flow(ControlFlow::Poll);
            let attrs = WindowAttributes::default().with_title(&self.manifest.product_name);
            let window = match event_loop.create_window(attrs) {
                Ok(w) => Arc::new(w),
                Err(err) => {
                    crate::android_log_error(&format!(
                        "Unbound: create_window failed on resume: {err}"
                    ));
                    return;
                }
            };
            let win_size = window.inner_size();
            if win_size.width > 0 && win_size.height > 0 {
                self.view_size = (win_size.width, win_size.height);
                crate::managed_host::set_android_display_size(
                    win_size.width as i32,
                    win_size.height as i32,
                );
            }
            if let Some(renderer) = &mut self.renderer {
                crate::audio::resume_device();
                match renderer.recreate_surface(window.clone()) {
                    Ok(()) => {
                        crate::android_log_info(
                            "Unbound: recreated Android surface after resume (preserved GPU device)",
                        );
                        self.last_frame = Instant::now();
                        self.window = Some(window.clone());
                        window.request_redraw();
                        return;
                    }
                    Err(err) => {
                        crate::android_log_error(&format!(
                            "Unbound: surface recreation failed ({err:#}); rebuilding renderer"
                        ));
                        self.renderer = None;
                    }
                }
            }
            match AndroidUnifiedRenderer::new(
                window.clone(),
                &self.android_app,
                &self.manifest,
                self.prefetched_shaders.take(),
            ) {
                Ok(renderer) => {
                    crate::android_log_info(&format!(
                        "Unbound: resumed '{}' ({}) on {:?}",
                        self.manifest.product_name,
                        self.manifest.package_name,
                        renderer.backend()
                    ));
                    if !self.plugins_initialized {
                        plugins::load_plugins_with_preload(
                            &self.manifest.preloaded_plugins,
                            &self.manifest.native_plugins,
                        );
                        plugins::notify_device_initialized();
                        self.plugins_initialized = true;
                    }
                    if !self.managed_attempted && !self.manifest.managed_assemblies.is_empty() {
                        self.managed_attempted = true;
                        if let Some(audio_handle) = self.prefetched_audio.take() {
                            let _ = audio_handle.join();
                        } else {
                            crate::audio::init_device();
                        }
                        let (w, h) = renderer.surface_size();
                        match AndroidManagedHost::start(
                            &self.android_app,
                            &self.manifest,
                            renderer.gpu_identity(),
                            w,
                            h,
                            self.prefetched_managed.take(),
                        ) {
                            Ok(host) => {
                                crate::android_log_info("Unbound: managed runtime booted");
                                self.managed = Some(host);
                                self.manifest.trim_after_boot();
                            }
                            Err(err) => {
                                crate::android_log_error(&format!(
                                    "Unbound: failed to boot managed runtime: {err:#}"
                                ));
                            }
                        }
                    }
                    self.last_frame = Instant::now();
                    self.renderer = Some(renderer);
                    self.window = Some(window.clone());
                    window.request_redraw();
                }
                Err(err) => {
                    crate::android_log_error(&format!(
                        "Unbound: failed to initialize Android renderer: {err:#}"
                    ));
                }
            }
        }

        fn suspended(&mut self, event_loop: &ActiveEventLoop) {
            crate::android_log_info("Unbound: Android surface suspended");
            self.drain_and_dispatch_lifecycle();
            crate::audio::pause_device();
            if let Some(renderer) = &mut self.renderer {
                renderer.suspend_surface();
            }
            self.window = None;
            event_loop.set_control_flow(ControlFlow::Wait);
        }

        fn window_event(
            &mut self,
            event_loop: &ActiveEventLoop,
            _window_id: WindowId,
            event: WindowEvent,
        ) {
            match event {
                WindowEvent::Resized(size) => {
                    if size.width > 0 && size.height > 0 {
                        self.view_size = (size.width, size.height);
                        crate::managed_host::set_android_display_size(
                            size.width as i32,
                            size.height as i32,
                        );
                    }
                    if let Some(renderer) = &mut self.renderer {
                        renderer.resize(size.width, size.height);
                    }
                }
                WindowEvent::Touch(touch) => {
                    let phase = match touch.phase {
                        TouchPhase::Started => 0,
                        TouchPhase::Moved => 1,
                        TouchPhase::Ended => 3,
                        TouchPhase::Cancelled => 4,
                    };
                    let (raw_x, raw_y) = (touch.location.x as f32, touch.location.y as f32);
                    let (tx, ty) = {
                        let (dw, dh) = crate::managed_host::android_display_size();
                        let (sw, sh) = if dw > 0 && dh > 0 {
                            (dw, dh)
                        } else if let Some(renderer) = &self.renderer {
                            renderer.surface_size()
                        } else {
                            (0, 0)
                        };
                        let (vw, vh) = self.view_size;
                        if sw > 0 && sh > 0 && vw > 0 && vh > 0 {
                            unbound_mobile_runtime::input::scale_view_to_surface_pixels(
                                raw_x, raw_y, vw, vh, sw, sh,
                            )
                        } else {
                            (raw_x, raw_y)
                        }
                    };
                    crate::managed_host::push_android_touch(touch.id as i32, phase, tx, ty);
                }
                WindowEvent::KeyboardInput { event, .. } => {
                    // Android hardware Back (`KEYCODE_BACK` / Android(4) / GoBack) is forwarded
                    // directly by `UnityPlayerActivity.dispatchKeyEvent` so we do not double-push
                    // `KeyCode.Escape` when `Input.backButtonLeavesApp == true` lets the key pass
                    // through to `NativeActivity`. Still map external keyboard Escape / BrowserBack.
                    let is_external_escape = matches!(
                        event.physical_key,
                        PhysicalKey::Code(WinitKeyCode::Escape | WinitKeyCode::BrowserBack)
                    ) || matches!(
                        event.logical_key,
                        Key::Named(NamedKey::Escape | NamedKey::BrowserBack)
                    );
                    if is_external_escape {
                        crate::managed_host::push_android_key_event(
                            27, // UnityEngine.KeyCode.Escape
                            event.state == ElementState::Pressed,
                        );
                    }
                }
                WindowEvent::CloseRequested => {
                    event_loop.exit();
                }
                WindowEvent::RedrawRequested => {
                    jni_bridge::dispatch_pending_unity_messages();
                    self.drain_and_dispatch_lifecycle();
                    let frame_start = Instant::now();
                    let dt = frame_start.duration_since(self.last_frame).as_secs_f32();
                    self.last_frame = frame_start;

                    let t_tick0 = Instant::now();
                    if let (Some(managed), Some(renderer)) = (&self.managed, &self.renderer) {
                        let (dw, dh) = crate::managed_host::android_display_size();
                        let (w, h) = if dw > 0 && dh > 0 {
                            (dw, dh)
                        } else {
                            renderer.surface_size()
                        };
                        if managed.tick(dt, w, h) {
                            event_loop.exit();
                            return;
                        }
                    }
                    let tick_us = t_tick0.elapsed().as_micros() as u64;

                    let managed_active = self.managed.is_some();
                    if let Some(renderer) = &mut self.renderer {
                        match renderer.render_frame(managed_active) {
                            Err(err) => {
                                crate::android_log_error(&format!("Unbound: frame error: {err:#}"));
                            }
                            Ok((pres_frames, pres_us)) => {
                                self.frame_count += 1;
                                if self.frame_count > 1 {
                                    unbound_graphics::stage_profile::maybe_emit_burst();
                                    self.perf_window_frames += 1;
                                    self.perf_tick_us += tick_us;
                                    self.perf_present_frames += pres_frames;
                                    self.perf_present_us += pres_us;
                                    if self.perf_window_frames >= 300 {
                                        let n = f64::from(self.perf_window_frames);
                                        let present_avg = if self.perf_present_frames > 0 {
                                            self.perf_present_us as f64
                                                / (1000.0 * self.perf_present_frames as f64)
                                        } else {
                                            0.0
                                        };
                                        crate::android_log_info(&format!(
                                            "Unbound: frame_perf n={} tick_avg={:.2}ms present_avg={:.2}ms",
                                            self.frame_count,
                                            self.perf_tick_us as f64 / (1000.0 * n),
                                            present_avg,
                                        ));
                                        self.perf_window_frames = 0;
                                        self.perf_tick_us = 0;
                                        self.perf_present_frames = 0;
                                        self.perf_present_us = 0;
                                    }
                                }
                                if self.frame_count == 1 || self.frame_count == 30 {
                                    crate::android_log_info(&format!(
                                        "Unbound: rendered frame {}",
                                        self.frame_count
                                    ));
                                }
                            }
                        }
                    }
                    let target_fps = crate::managed_host::effective_target_frame_rate();
                    if target_fps > 0 {
                        let budget =
                            std::time::Duration::from_secs_f64(1.0 / f64::from(target_fps));
                        let spent = frame_start.elapsed();
                        if spent < budget {
                            std::thread::sleep(budget - spent);
                        }
                    }
                    if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }
                _ => {}
            }
        }

        fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
            crate::android_log_info(&format!(
                "Unbound: exiting after {} frames",
                self.frame_count
            ));
            if let Some(mut managed) = self.managed.take() {
                managed.shutdown();
            }
            crate::audio::shutdown_device();
            if let Some(renderer) = &self.renderer {
                renderer.flush();
            }
            plugins::shutdown_plugins();
            self.renderer = None;
            self.window = None;
        }
    }

    fn format_android_backtrace() -> String {
        #[repr(C)]
        struct UnwindContext {
            _private: [u8; 0],
        }
        type TraceFn = unsafe extern "C" fn(*mut UnwindContext, *mut std::ffi::c_void) -> i32;
        unsafe extern "C" {
            fn _Unwind_Backtrace(trace: TraceFn, arg: *mut std::ffi::c_void) -> i32;
            fn _Unwind_GetIP(ctx: *mut UnwindContext) -> usize;
        }
        struct State {
            addrs: Vec<usize>,
        }
        unsafe extern "C" fn cb(ctx: *mut UnwindContext, arg: *mut std::ffi::c_void) -> i32 {
            let state = unsafe { &mut *(arg as *mut State) };
            if state.addrs.len() < 40 {
                let ip = unsafe { _Unwind_GetIP(ctx) };
                if ip != 0 {
                    state.addrs.push(ip);
                }
            }
            0 // _URC_NO_REASON
        }
        let mut state = State {
            addrs: Vec::with_capacity(40),
        };
        unsafe {
            _Unwind_Backtrace(cb, (&mut state as *mut State).cast());
        }
        let mut out = String::new();
        for (i, &addr) in state.addrs.iter().enumerate() {
            let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
            if unsafe { libc::dladdr(addr as *const std::ffi::c_void, &mut info) } != 0 {
                let fname = if info.dli_fname.is_null() {
                    "<unknown>"
                } else {
                    unsafe { std::ffi::CStr::from_ptr(info.dli_fname) }
                        .to_str()
                        .unwrap_or("<non-utf8>")
                };
                let sname = if info.dli_sname.is_null() {
                    ""
                } else {
                    unsafe { std::ffi::CStr::from_ptr(info.dli_sname) }
                        .to_str()
                        .unwrap_or("")
                };
                let off = addr.saturating_sub(info.dli_fbase as usize);
                out.push_str(&format!(
                    "  #{i:02}: 0x{addr:x} {fname}+0x{off:x} {sname}\n"
                ));
            } else {
                out.push_str(&format!("  #{i:02}: 0x{addr:x} <jit/unknown>\n"));
            }
        }
        out
    }

    /// Native entry point invoked by `android.app.NativeActivity` / `UnityPlayerActivity`.
    #[unsafe(no_mangle)]
    pub fn android_main(app: AndroidApp) {
        crate::android_tracing::install();
        crate::managed_host::configure_native_allocator();
        std::panic::set_hook(Box::new(|info| {
            let bt = format_android_backtrace();
            crate::android_log_error(&format!("Unbound panic: {info}\n{bt}"));
        }));
        jni_bridge::register_from_android_app(app.vm_as_ptr(), app.activity_as_ptr());
        unbound_graphics::stage_profile::set_log_sink(crate::android_log_info);
        let intent_stage_profile = jni_bridge::intent_extra_stage_profile_enabled();
        if unbound_graphics::stage_profile::enable_from_host(intent_stage_profile) {
            unsafe {
                libc::setenv(c"UNBOUND_STAGE_PROFILE".as_ptr(), c"1".as_ptr(), 1);
            }
            unbound_graphics::stage_profile::emit_process_entry();
        }
        let asset_index_span = unbound_graphics::stage_profile::StageSpan::begin();
        let manifest = load_android_manifest(&app);
        asset_index_span.finish("asset_index_init");
        crate::managed_host::set_android_fixed_dpi_config(
            manifest.resolution_scaling_mode,
            manifest.target_pixel_density,
            manifest.resolution_scaling_fixed_dpi_factor,
        );
        if let Some(density_dpi) = app.config().density()
            && density_dpi > 0
        {
            crate::managed_host::seed_android_dpi_if_unset(density_dpi as f32);
        }
        crate::android_log_info(&format!(
            "Unbound: android_main '{}' v{} (scenes={}, runtime_dlls={}, game_asms={}, plugins={})",
            manifest.product_name,
            manifest.version_name,
            manifest.scenes.len(),
            manifest.managed_assemblies.len(),
            manifest.game_assemblies.len(),
            manifest.native_plugins.len(),
        ));

        if !manifest.managed_assemblies.is_empty() {
            crate::managed_host::configure_android_process_env(&app);
        }

        let prefetched_managed = (!manifest.managed_assemblies.is_empty())
            .then(|| crate::managed_host::spawn_managed_preboot(app.clone(), manifest.clone()));
        let prefetched_audio = (!manifest.managed_assemblies.is_empty())
            .then(|| std::thread::spawn(crate::audio::init_device));
        let prefetched_shaders =
            (!crate::unified_render::precompiled_shaders_loaded()).then(|| {
                crate::unified_render::spawn_precompiled_shader_load(
                    app.clone(),
                    manifest.build_id.clone(),
                    manifest.unity_version.clone(),
                )
            });
        let app_clone = app.clone();
        let event_loop = match EventLoop::builder().with_android_app(app).build() {
            Ok(el) => el,
            Err(err) => {
                crate::android_log_error(&format!(
                    "Unbound: failed to build Android EventLoop: {err}"
                ));
                return;
            }
        };
        event_loop.set_control_flow(ControlFlow::Poll);
        let mut handler = UnboundAndroidApp::new(
            app_clone,
            manifest,
            prefetched_managed,
            prefetched_audio,
            prefetched_shaders,
        );
        if let Err(err) = event_loop.run_app(&mut handler) {
            crate::android_log_error(&format!("Unbound: Android event loop error: {err}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_trim_for_memory_level_matches_android_component_callbacks2_thresholds() {
        // Below TRIM_MEMORY_RUNNING_LOW (10): do not aggressively trim.
        assert!(!should_trim_for_memory_level(0));
        assert!(!should_trim_for_memory_level(5)); // TRIM_MEMORY_RUNNING_MODERATE
        assert!(!should_trim_for_memory_level(9));

        // TRIM_MEMORY_RUNNING_LOW and above: trim native caches.
        assert!(should_trim_for_memory_level(10)); // TRIM_MEMORY_RUNNING_LOW
        assert!(should_trim_for_memory_level(15)); // TRIM_MEMORY_RUNNING_CRITICAL
        assert!(should_trim_for_memory_level(20)); // TRIM_MEMORY_UI_HIDDEN
        assert!(should_trim_for_memory_level(40)); // TRIM_MEMORY_BACKGROUND
        assert!(should_trim_for_memory_level(60)); // TRIM_MEMORY_MODERATE
        assert!(should_trim_for_memory_level(80)); // TRIM_MEMORY_COMPLETE
    }

    #[test]
    fn android_tracing_allows_targeted_info_telemetry_and_blocks_per_frame_noise() {
        use tracing::Level;

        // Allowed 1-line startup / warmup / deduplicated transcode targets pass at INFO.
        assert!(android_tracing_allows(
            Level::INFO,
            "unbound_render::executor::warmup"
        ));
        assert!(android_tracing_allows(
            Level::INFO,
            "unbound_render::resources::formats"
        ));
        assert!(android_tracing_allows(
            Level::INFO,
            "unbound_render::gles_program_cache"
        ));

        // Controls: unrelated / hot-path / third-party targets MUST remain blocked at INFO.
        assert!(!android_tracing_allows(
            Level::INFO,
            "unbound_render::executor::execute"
        ));
        assert!(!android_tracing_allows(
            Level::INFO,
            "unbound_render::executor::encode"
        ));
        assert!(!android_tracing_allows(Level::INFO, "wgpu_core::device"));
        assert!(!android_tracing_allows(Level::INFO, "unbound_android"));

        // DEBUG and TRACE are always suppressed, even for allow-listed targets.
        assert!(!android_tracing_allows(
            Level::DEBUG,
            "unbound_render::executor::warmup"
        ));
        assert!(!android_tracing_allows(
            Level::TRACE,
            "unbound_render::resources::formats"
        ));

        // WARN and ERROR always pass regardless of target.
        assert!(android_tracing_allows(Level::WARN, "wgpu_core::device"));
        assert!(android_tracing_allows(Level::ERROR, "any::module"));
    }
}
