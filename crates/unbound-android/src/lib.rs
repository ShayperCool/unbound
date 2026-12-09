//! Standalone Android runtime (`libunbound.so`):
//! - `android_main` entry point via `android-activity` (`NativeActivity`) + `winit` Android loop
//! - `wgpu` Vulkan / OpenGL ES 3 surface & frame loop driven by `assets/unbound/manifest.json`
//! - Real `JavaVM*` / `JNIEnv*` bridge (`jni_bridge`) backing `UnityEngine.AndroidJNI` and
//!   `com.unity3d.player.UnityPlayer`
//! - Unity Native Plugin ABI (`plugins`) sharing `unbound_plugin_api` (`IUnityInterfaces`,
//!   `IUnityGraphics`, `IUnityGraphicsVulkan`, `UnityPluginLoad`, `UnityPluginUnload`)
pub mod asset_pack;
pub mod jni_bridge;
pub mod plugins;
#[cfg(target_os = "android")]
pub mod renderer;

#[cfg(target_os = "android")]
mod logcat {
    use std::ffi::{CString, c_char, c_int};

    const ANDROID_LOG_INFO: c_int = 4;
    const ANDROID_LOG_ERROR: c_int = 6;
    const TAG: &std::ffi::CStr = c"Unbound";

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    pub fn info(msg: &str) {
        if let Ok(c) = CString::new(msg) {
            unsafe {
                __android_log_write(ANDROID_LOG_INFO, TAG.as_ptr(), c.as_ptr());
            }
        }
    }

    pub fn error(msg: &str) {
        if let Ok(c) = CString::new(msg) {
            unsafe {
                __android_log_write(ANDROID_LOG_ERROR, TAG.as_ptr(), c.as_ptr());
            }
        }
    }
}

pub(crate) fn android_log_info(msg: &str) {
    #[cfg(target_os = "android")]
    logcat::info(msg);
    #[cfg(not(target_os = "android"))]
    tracing::info!("{msg}");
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
    use crate::plugins;
    use crate::renderer::AndroidRenderer;
    use std::sync::Arc;
    use winit::application::ApplicationHandler;
    use winit::event::{TouchPhase, WindowEvent};
    use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
    use winit::platform::android::EventLoopBuilderExtAndroid;
    use winit::platform::android::activity::AndroidApp;
    use winit::window::{Window, WindowAttributes, WindowId};

    struct UnboundAndroidApp {
        manifest: AndroidPackManifest,
        window: Option<Arc<Window>>,
        renderer: Option<AndroidRenderer>,
        plugins_initialized: bool,
        frame_count: u64,
    }

    impl UnboundAndroidApp {
        fn new(manifest: AndroidPackManifest) -> Self {
            Self {
                manifest,
                window: None,
                renderer: None,
                plugins_initialized: false,
                frame_count: 0,
            }
        }
    }

    impl ApplicationHandler for UnboundAndroidApp {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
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
            if let Some(renderer) = &mut self.renderer {
                match renderer.recreate_surface(window.clone()) {
                    Ok(()) => {
                        crate::android_log_info(
                            "Unbound: recreated Android surface after resume (preserved GPU device)",
                        );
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
            match AndroidRenderer::new(window.clone(), &self.manifest) {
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

        fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
            crate::android_log_info("Unbound: Android surface suspended");
            if let Some(renderer) = &mut self.renderer {
                renderer.suspend_surface();
            }
            self.window = None;
        }

        fn window_event(
            &mut self,
            event_loop: &ActiveEventLoop,
            _window_id: WindowId,
            event: WindowEvent,
        ) {
            match event {
                WindowEvent::Resized(size) => {
                    if let Some(renderer) = &mut self.renderer {
                        renderer.resize(size.width, size.height);
                    }
                }
                WindowEvent::Touch(touch) => {
                    if matches!(touch.phase, TouchPhase::Started) {
                        crate::android_log_info(&format!(
                            "Unbound: touch id={} at ({:.1}, {:.1})",
                            touch.id, touch.location.x, touch.location.y
                        ));
                    }
                }
                WindowEvent::CloseRequested => {
                    event_loop.exit();
                }
                WindowEvent::RedrawRequested => {
                    jni_bridge::dispatch_pending_unity_messages();
                    for ev in jni_bridge::drain_lifecycle_events() {
                        crate::android_log_info(&format!("Unbound: lifecycle {ev:?}"));
                    }
                    if let Some(renderer) = &mut self.renderer {
                        if let Err(err) = renderer.render_frame() {
                            crate::android_log_error(&format!("Unbound: frame error: {err:#}"));
                        } else {
                            self.frame_count += 1;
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
            plugins::shutdown_plugins();
            self.renderer = None;
            self.window = None;
        }
    }

    /// Native entry point invoked by `android.app.NativeActivity` / `UnityPlayerActivity`.
    #[unsafe(no_mangle)]
    pub fn android_main(app: AndroidApp) {
        jni_bridge::register_from_android_app(app.vm_as_ptr(), app.activity_as_ptr());
        let manifest = load_android_manifest(&app);
        crate::android_log_info(&format!(
            "Unbound: android_main '{}' v{} (scenes={}, managed={}, plugins={})",
            manifest.product_name,
            manifest.version_name,
            manifest.scenes.len(),
            manifest.managed_assemblies.len(),
            manifest.native_plugins.len(),
        ));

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
        let mut handler = UnboundAndroidApp::new(manifest);
        if let Err(err) = event_loop.run_app(&mut handler) {
            crate::android_log_error(&format!("Unbound: Android event loop error: {err}"));
        }
    }
}
