//! The windowed player: a `winit` + `wgpu` host that drives the game's frames on the main thread
//! and executes the managed engine's rendering commands with Unity's shaders compiled from their
//! sources.
//!
//! ```text
//! main thread (winit event loop)                       render thread (GpuBackend)
//! ──────────────────────────────                       ──────────────────────────
//! FrameDriver::frame ─calls─▶ GpuBackend ─▶ UnityRenderer   Presenter: shows the latest frame
//!                              (encodes and queues on the GPU)
//! ```
pub use unbound_render::backend;
pub mod input;
pub mod overlay;
#[cfg(feature = "remote")]
pub mod remote;
pub mod render;
pub use unbound_runtime::{FrameInput, KeyEvent, PenEvent};
pub use unbound_shaders::{materials, shaderlab};

mod app;
mod host_display;
mod host_ime;
#[cfg(target_os = "linux")]
mod host_keyboard;
mod host_pen;
mod host_pointer;
#[cfg(target_os = "macos")]
mod macos_activity;

pub use app::{
    AppOptions, FrameDriver, HeadlessRenderer, Vec2, configure_desktop_mobile_texture_bypass,
    fitted_window_size, init_headless_renderer, init_headless_renderer_lazy,
    init_headless_renderer_with_precompiled, initialize_display, initialize_ime,
    initialize_keyboard, provide_plugin_interfaces, run, run_returning_exit_code, run_with_overlay,
    set_software_gpu, software_gpu, start_device, start_device_with_forced,
    start_headless_device_with_forced,
};

#[allow(unused_imports)]
pub(crate) use app::{
    EditorIdleInput, FramePacer, choose_event_loop_control_flow, effective_vsync_count,
    is_editor_idle, post_present_frame_period, should_defer_step_for_pacer,
    should_run_post_present_pacer,
};
