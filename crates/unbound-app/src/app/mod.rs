mod cursor;
mod display;
mod drive;
mod events;
mod headless;
mod pacing;
mod secondary;
mod state;
mod step;
mod types;

#[cfg(test)]
mod tests_cursor;
#[cfg(test)]
mod tests_pacing;
#[cfg(test)]
mod tests_platform;

pub use display::{fitted_window_size, initialize_display, initialize_ime, initialize_keyboard};
pub use headless::{
    HeadlessRenderer, configure_desktop_mobile_texture_bypass, init_headless_renderer,
    init_headless_renderer_lazy, init_headless_renderer_with_precompiled,
    provide_plugin_interfaces, set_software_gpu, software_gpu, start_device,
    start_device_with_forced, start_headless_device_with_forced,
};
pub use state::{run, run_returning_exit_code, run_with_overlay};
pub use types::{AppOptions, FrameDriver, Vec2};

#[allow(unused_imports)]
pub(crate) use pacing::{
    EditorIdleInput, FramePacer, choose_event_loop_control_flow, effective_vsync_count,
    is_editor_idle, post_present_frame_period, should_defer_step_for_pacer,
    should_run_post_present_pacer,
};
