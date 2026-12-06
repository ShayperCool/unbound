//! The windowed player: a Bevy app that drives the game's frames on the main thread and executes
//! the managed engine's rendering commands with Unity's shaders compiled from their sources.
//!
//! ```text
//! main thread (Bevy PreUpdate)                         render world (Bevy render app)
//! ────────────────────────────                         ──────────────────────────────
//! FrameDriver::frame ─calls─▶ GpuBackend ─▶ UnityRenderer   Presenter: shows the latest frame
//!                              (encodes and queues on the GPU at once)
//! ```
pub mod backend;
pub mod input;
pub mod materials;
pub mod remote;
pub mod render;
pub mod shaderlab;

mod host_display;
mod host_ime;
#[cfg(target_os = "linux")]
mod host_keyboard;
mod host_pen;
mod host_pointer;

/// Opens the host keymap before the managed keyboard is discovered.
pub fn initialize_keyboard() {
    #[cfg(target_os = "linux")]
    host_keyboard::initialize();
}

/// Initializes host input-method state before the first frame runs (macOS and Linux X11).
pub fn initialize_ime() {
    #[cfg(target_os = "macos")]
    {
        host_ime::initialize();
        unbound_runtime::ime::attach(true);
        host_ime::poll_selected();
    }
    #[cfg(target_os = "linux")]
    {
        if host_ime::is_x11_session() {
            unbound_runtime::ime::attach(true);
        }
    }
}

use anyhow::Result;
use backend::GpuBackend;
use bevy::{
    app::AppExit,
    input::{
        ButtonState,
        mouse::{MouseMotion, MouseScrollUnit, MouseWheel},
    },
    prelude::*,
    render::camera::CameraRenderGraph,
    window::{
        CursorGrabMode, CursorIcon, CursorOptions, CustomCursor, CustomCursorImage, ExitCondition,
        PresentMode, PrimaryWindow, SystemCursorIcon, WindowCloseRequested, WindowEvent,
        WindowResolution,
    },
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};
pub use unbound_runtime::{FrameInput, KeyEvent, PenEvent};

/// What produces frames: the managed game, or a synthetic producer (tests, demos). Called on
/// the main thread only.
pub trait FrameDriver: 'static {
    /// Runs one frame; false when the game asked to quit.
    fn frame(&mut self, input: &FrameInput) -> bool;
    fn shutdown(&mut self);
}

impl FrameDriver for unbound_runtime::Game {
    fn frame(&mut self, input: &FrameInput) -> bool {
        // Edits made since the last frame are patched in between frames, as in the Editor; one
        // that cannot be patched ends the session for a restart.
        self.apply_changes();
        if unbound_runtime::restart_requested() {
            return false;
        }
        unbound_runtime::Game::frame(self, input)
    }

    fn shutdown(&mut self) {
        unbound_runtime::Game::shutdown(self);
    }
}

#[derive(Debug, Clone)]
pub struct AppOptions {
    pub title: String,
    /// Window size in physical pixels.
    pub width: u32,
    pub height: u32,
    /// Write the image of the last frame here (PNG) and exit.
    pub screenshot: Option<PathBuf>,
    /// Run this many frames, then exit (after the screenshot, if any).
    pub frames: Option<u32>,
    /// Write the image after these frames (PNG) and keep running.
    pub snapshots: Vec<(u32, PathBuf)>,
    /// Where the project's `.shader` files are (its `Assets` and package roots).
    pub shader_roots: Vec<PathBuf>,
    /// How shader programs compile.
    pub shader_compiler: Option<unbound_shaders::Settings>,
    /// Remote play: the session the window's frames go to and whose viewers' input joins the
    /// window's.
    pub remote: Option<Arc<unbound_remote::Session>>,
    /// True when the project's Unity release family has measured macOS cursor-warp behaviour
    /// (`MeasuredFamily::Unity6000_0`). Unmeasured families retain the prior in-window window path.
    pub mac_warp_measured: bool,
    /// True when the project's Unity release family has measured macOS Input System `Pen` device
    /// and Cocoa tablet event behaviour (`MeasuredFamily::Unity6000_0`).
    pub mac_pen_measured: bool,
    /// True when the project's Unity release family has measured Linux X11 cursor-warp,
    /// outside-window pointer, and locked/confined cursor behaviour (`MeasuredFamily::Unity6000_0`).
    /// Unmeasured families and Wayland retain the prior in-window window path.
    pub linux_warp_measured: bool,
    /// Whether the project's Unity release has measured host IME parity on this OS.
    pub ime_supported: bool,
    /// True when the project's Unity release family has measured Metal 6000.0 native packed
    /// target and integer clear behaviour (`MeasuredFamily::Unity6000_0`).
    pub metal_packed_measured: bool,
}

impl Default for AppOptions {
    fn default() -> Self {
        AppOptions {
            title: "Unbound".into(),
            width: 540,
            height: 960,
            screenshot: None,
            frames: None,
            snapshots: Vec::new(),
            shader_roots: Vec::new(),
            shader_compiler: None,
            remote: None,
            mac_warp_measured: false,
            mac_pen_measured: false,
            linux_warp_measured: false,
            ime_supported: false,
            metal_packed_measured: false,
        }
    }
}

/// Schedule running strictly after `Last` (after `bevy_winit::changed_cursor_options` ungrabs the
/// pointer) so a same-frame unlock + outside-window X11 warp executes without X11 pointer
/// confinement.
#[derive(bevy::ecs::schedule::ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct AfterLast;

/// Deferred unlocked Linux X11 warp queued when `Cursor.lockState` unlocks on the same frame as
/// `Mouse.WarpCursorPosition`.
#[derive(Clone, Copy)]
struct DeferredX11Warp {
    window: host_pointer::PointerWindow,
    x: f64,
    y: f64,
    width: u32,
    height: u32,
}

struct Driver {
    inner: Box<dyn FrameDriver>,
    backend: Arc<GpuBackend>,
    last: Option<Instant>,
    frames: u32,
    stopped: bool,
    keys: input::KeySet,
    text: String,
    key_events: Vec<KeyEvent>,
    pen_events: Vec<PenEvent>,
    mouse: Vec2,
    quit_requested: bool,
    remote: remote::RemoteInput,
    /// The game's cursor request last applied (`unbound_runtime::cursor`).
    cursor_seen: u64,
    /// The game's cursor, and whether Escape gave the pointer back (as the Editor does; a click
    /// in the window takes it again).
    cursor: Option<unbound_runtime::cursor::CursorState>,
    cursor_released: bool,
    /// The images of the cursors set so far ([`CursorImages`]).
    cursor_images: CursorImages,
    /// Whether a warp outside the window was reported (once).
    warp_outside_warned: bool,
    /// True when the project's Unity release family has measured macOS cursor-warp behaviour.
    mac_warp_measured: bool,
    /// True when the project's Unity release family has measured macOS Input System `Pen` behaviour.
    mac_pen_measured: bool,
    /// True when the project's Unity release family has measured Linux X11 cursor-warp behaviour.
    linux_warp_measured: bool,
    /// Post-warp cursor position (window physical pixels from the top left) confirmed by the host
    /// after applying a measured warp at the end of the previous frame; delivered once on the next
    /// frame's `FrameInput` so input backends exclude the warp jump while keeping physical motion.
    applied_warp: Option<Vec2>,
    /// Cumulative Quartz display-point jump `(new_qx - old_qx, new_qy - old_qy)` from locked macOS
    /// warps since the last raw mouse motion event; subtracted once from the first locked motion
    /// event frame so Quartz's warp-induced delta jump is excluded while keeping real motion.
    pending_locked_warp_jump: Option<Vec2>,
    /// Native AppKit mouse-motion event counter snapshot taken on the last frame or locked warp,
    /// used to detect single zero-delta native motion events dropped by winit before Bevy sees them.
    locked_warp_motion_seq: u64,
    /// True once a locked Linux X11 cursor has observed motion or a warp and centered in the view.
    linux_locked_engaged: bool,
    /// Actual root-clamped window-relative anchor where the locked Linux X11 cursor was last
    /// re-centered (prevents phantom deltas when a window's center lies off-screen).
    linux_locked_anchor: Option<Vec2>,
    /// Last physical window size observed while Linux X11 locked cursor was engaged, so a window
    /// resize while locked re-centers without emitting phantom displacement.
    linux_locked_size: Option<(u32, u32)>,
    /// Pending Linux X11 locked-warp delta (right and down in window pixels) to deliver on the next
    /// frame as raw motion while the locked cursor stays centered.
    pending_linux_locked_warp_delta: Option<Vec2>,
    /// Unlocked Linux X11 warp deferred to `AfterLast` when unlocking on the same frame.
    deferred_x11_warp: Option<DeferredX11Warp>,
    /// True after an X11 dead-key press on Linux 6000.0 so the next composed key press can attach
    /// its uncomposed XKB character for legacy `Input.inputString`.
    #[cfg(target_os = "linux")]
    dead_key_pending: bool,
    /// Chronological in-frame left/right Shift state for Linux X11 dead-key uncomposed lookup
    /// (preserves exact Shift state even when Shift is pressed and released in the same frame).
    #[cfg(target_os = "linux")]
    shift_left_down: bool,
    #[cfg(target_os = "linux")]
    shift_right_down: bool,
    /// True when `XMODIFIERS` configures an external XIM server that is actively registered on
    /// the current X11 display (`XIM_SERVERS` + live selection owner).
    #[cfg(target_os = "linux")]
    linux_external_xim: bool,
}

impl Driver {
    fn stop(&mut self) {
        if !self.stopped {
            self.stopped = true;
            self.backend.flush();
            self.inner.shutdown();
            self.backend.flush();
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Resource)]
struct RunSettings {
    screenshot: Option<PathBuf>,
    frames: Option<u32>,
    screenshot_requested: bool,
    /// Set by the screenshot observer once the file is written.
    saved: Arc<AtomicBool>,
    snapshots: Vec<(u32, PathBuf)>,
    /// Snapshots requested but not yet written; the run waits for them before exiting.
    pending: Arc<AtomicUsize>,
    remote: Option<Arc<unbound_remote::Session>>,
    /// A frame for the remote session being captured.
    remote_capture: remote::CaptureState,
    ime_supported: bool,
}

/// Starts the graphics device: makes its GPU device, which the window's renderer then takes;
/// false when its backend has no GPU that can draw it.
pub fn start_device(device: unbound_compat::GraphicsDevice) -> bool {
    render::device::start(device)
}

/// Offers the graphics device's own plugin interfaces (`IUnityGraphicsVulkan` on Vulkan,
/// `IUnityGraphicsMetal` on Metal), before any plugin loads; their device handles are filled
/// once the renderer is up. On OpenGL Core the Vulkan interfaces are answered too, as the Editor
/// answers them, and refuse every call.
pub fn provide_plugin_interfaces(device: unbound_compat::GraphicsDevice) {
    #[cfg(target_os = "macos")]
    if device == unbound_compat::GraphicsDevice::Metal {
        render::executor::provide_metal_plugin_interfaces();
    }
    #[cfg(target_os = "linux")]
    match device {
        unbound_compat::GraphicsDevice::Vulkan => {
            render::executor::provide_vulkan_plugin_interfaces()
        }
        unbound_compat::GraphicsDevice::OpenGLCore => {
            render::executor::provide_vulkan_plugin_interfaces_elsewhere()
        }
        unbound_compat::GraphicsDevice::Metal => {}
    }
    let _ = device;
}

/// Runs the windowed app until the game quits or the window closes. `backend` must be the
/// backend the driver's frames submit to.
pub fn run(
    driver: Box<dyn FrameDriver>,
    backend: Arc<GpuBackend>,
    options: AppOptions,
) -> Result<()> {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: options.title.clone(),
                    // Unity's screen sizes are pixels (`Screen.width`, `Screen.SetResolution`), so is
                    // the size the run asks for: on a display that scales its windows (a HiDPI Mac,
                    // 2x) the window has that many pixels, not that many points.
                    resolution: WindowResolution::new(options.width.max(1), options.height.max(1))
                        .with_scale_factor_override(1.0),
                    resizable: true,
                    // Any size the run asks for (`--size`, `Screen.SetResolution`): Bevy's default
                    // minimum of 180x120 goes into the X11 size hints, and a smaller window is
                    // then made that size.
                    resize_constraints: bevy::window::WindowResizeConstraints {
                        min_width: 1.0,
                        min_height: 1.0,
                        ..default()
                    },
                    present_mode: PresentMode::AutoVsync,
                    // The OpenGL backend's window surfaces take its EGL config's visual, 32-bit
                    // with alpha: winit makes a window of that visual when it may be transparent
                    // (the present writes opaque alpha).
                    transparent: render::device::backends(unbound_runtime::graphics_device::get())
                        == wgpu::Backends::GL,
                    ..default()
                }),
                exit_condition: ExitCondition::DontExit,
                close_when_requested: false,
                ..default()
            })
            .set(bevy::render::RenderPlugin {
                // The GPU device started for the run's graphics device.
                render_creation: bevy::render::settings::RenderCreation::Manual(Box::new(
                    render::device::take_started(unbound_runtime::graphics_device::get()),
                )),
                ..default()
            })
            .build(),
    );
    app.add_plugins(render::UnityRenderPlugin {
        backend: backend.clone(),
        shader_roots: options.shader_roots.clone(),
        shader_compiler: options.shader_compiler.clone(),
        metal_packed_measured: options.metal_packed_measured,
    });
    app.insert_non_send(Driver {
        inner: driver,
        backend,
        last: None,
        frames: 0,
        stopped: false,
        keys: input::KeySet::default(),
        text: String::new(),
        key_events: Vec::new(),
        pen_events: Vec::new(),
        mouse: Vec2::ZERO,
        quit_requested: false,
        remote: remote::RemoteInput::default(),
        cursor_seen: 0,
        cursor: None,
        cursor_released: false,
        cursor_images: CursorImages::default(),
        warp_outside_warned: false,
        mac_warp_measured: options.mac_warp_measured,
        mac_pen_measured: options.mac_pen_measured,
        linux_warp_measured: options.linux_warp_measured,
        applied_warp: None,
        pending_locked_warp_jump: None,
        locked_warp_motion_seq: 0,
        linux_locked_engaged: false,
        linux_locked_anchor: None,
        linux_locked_size: None,
        pending_linux_locked_warp_delta: None,
        deferred_x11_warp: None,
        #[cfg(target_os = "linux")]
        dead_key_pending: false,
        #[cfg(target_os = "linux")]
        shift_left_down: false,
        #[cfg(target_os = "linux")]
        shift_right_down: false,
        #[cfg(target_os = "linux")]
        linux_external_xim: host_ime::has_active_external_xim(),
    });
    app.insert_resource(RunSettings {
        screenshot: options.screenshot.clone(),
        frames: options.frames,
        screenshot_requested: false,
        saved: Arc::new(AtomicBool::new(false)),
        snapshots: options.snapshots.clone(),
        pending: Arc::new(AtomicUsize::new(0)),
        remote: options.remote.clone(),
        remote_capture: Default::default(),
        ime_supported: options.ime_supported,
    });
    app.init_schedule(AfterLast);
    app.world_mut()
        .resource_mut::<bevy::app::MainScheduleOrder>()
        .insert_after(Last, AfterLast);
    app.add_systems(Startup, spawn_view);
    app.add_systems(PreUpdate, drive.after(bevy::input::InputSystems));
    app.add_systems(PreUpdate, publish_display.before(drive));
    app.add_systems(Update, finish_run);
    app.add_systems(AfterLast, flush_deferred_x11_warp);
    match app.run() {
        AppExit::Success => Ok(()),
        AppExit::Error(code) => anyhow::bail!("the app exited with code {code}"),
    }
}

fn spawn_view(mut commands: Commands) {
    commands.spawn((
        Camera2d,
        Camera {
            clear_color: ClearColorConfig::None,
            ..default()
        },
        CameraRenderGraph::new(render::UnityFrameGraph),
        Msaa::Off,
    ));
}

/// The window's mouse buttons in `FrameInput::mouse_buttons` bit order (Unity's `Mouse0` on).
const MOUSE_BUTTONS: [MouseButton; 5] = [
    MouseButton::Left,
    MouseButton::Right,
    MouseButton::Middle,
    MouseButton::Back,
    MouseButton::Forward,
];

#[allow(clippy::too_many_arguments)]
fn drive(
    mut driver: NonSendMut<Driver>,
    mut settings: ResMut<RunSettings>,
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Res<ButtonInput<MouseButton>>,
    mut wheel: MessageReader<MouseWheel>,
    mut window_events: MessageReader<WindowEvent>,
    mut close: MessageReader<WindowCloseRequested>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut mouse_motion: MessageReader<MouseMotion>,
    mut cursors: Query<(Entity, &mut CursorOptions), With<PrimaryWindow>>,
    handles: Query<&bevy::window::RawHandleWrapper, With<PrimaryWindow>>,
    mut images: ResMut<Assets<Image>>,
    captures: Res<render::WindowCaptures>,
    mut commands: Commands,
    mut exit: MessageWriter<AppExit>,
) {
    if close.read().count() > 0 {
        driver.quit_requested = true;
    }
    if driver.stopped {
        return;
    }
    if let Some(limit) = settings.frames
        && driver.frames >= limit
    {
        // Frozen on the last frame: wait for the screenshot (finish_run exits).
        if settings.screenshot.is_some() && !settings.screenshot_requested {
            settings.screenshot_requested = true;
            let path = settings.screenshot.clone().unwrap();
            let saved = settings.saved.clone();
            captures.request(path, move || saved.store(true, Ordering::SeqCst));
        }
        return;
    }
    let Ok(window) = windows.single() else {
        return;
    };
    let now = Instant::now();
    let dt = driver.last.map_or(0.0, |last| (now - last).as_secs_f64());
    driver.last = Some(now);

    let mut set = input::KeySet::default();
    for key in keys.get_pressed() {
        set.set(input::unity_key(*key));
    }
    let mut mouse_buttons = 0u32;
    for (bit, button) in MOUSE_BUTTONS.into_iter().enumerate() {
        if buttons.pressed(button) {
            mouse_buttons |= 1 << bit;
            set.set(input::MOUSE0 + bit as u16);
        }
    }
    driver.keys = set;
    let mut scroll = Vec2::ZERO;
    for event in wheel.read() {
        let scale = match event.unit {
            MouseScrollUnit::Line => 1.0,
            // Unity reports wheel notches; a notch is ~16 pixels of smooth scrolling.
            MouseScrollUnit::Pixel => 1.0 / 16.0,
        };
        scroll += Vec2::new(event.x, event.y) * scale;
    }
    driver.text.clear();
    driver.key_events.clear();
    #[cfg(target_os = "linux")]
    {
        let before = driver.key_events.len();
        host_keyboard::configuration_events(&mut driver.key_events);
        if driver.key_events.len() != before {
            driver.dead_key_pending = false;
        }
    }
    let pointer_window = handles
        .single()
        .ok()
        .map(host_pointer::PointerWindow::of)
        .unwrap_or(host_pointer::PointerWindow::None);
    // The input method is the window's own; a remote session's viewers type elsewhere.
    // On macOS 6000.0 (tests/projects/macime), host IME composition and Carbon TIS input-source
    // selection are active. On Linux X11 6000.0 (tests/projects/linuxime), the host attaches
    // without warnings while compositionString stays empty and imeIsSelected stays false, and
    // committed XIM/compose text flows through normal text events. Wayland, other OSes, and
    // unmeasured release families keep legacy composition explicitly unsupported with a warning.
    let mac_ime_active =
        cfg!(target_os = "macos") && settings.ime_supported && settings.remote.is_none();
    let linux_x11_ime_active = cfg!(target_os = "linux")
        && settings.ime_supported
        && settings.remote.is_none()
        && pointer_window.is_x11();
    if mac_ime_active {
        host_ime::initialize();
        unbound_runtime::ime::attach(true);
        host_ime::poll_selected();
    } else if linux_x11_ime_active {
        unbound_runtime::ime::attach(true);
    } else {
        unbound_runtime::ime::attach(false);
    }
    if cfg!(target_os = "macos") && driver.mac_pen_measured && settings.remote.is_none() {
        host_pen::ensure_monitor();
        host_pen::drain_into(pointer_window, &mut driver.pen_events);
    } else {
        driver.pen_events.clear();
    }
    // Key and mouse button changes in the order they happened: several may fall between two
    // frames (a click within a frame is a press and a release). Also capture the last
    // `CursorMoved` event in physical pixels so unclamped coordinates (such as X11 drags outside
    // the window, where `Window::physical_cursor_position()` returns `None`) and locked-cursor
    // displacement around window center are preserved.
    let mut last_cursor_moved: Option<Vec2> = None;
    for event in window_events.read() {
        match event {
            WindowEvent::CursorMoved(event) => {
                last_cursor_moved = Some(event.position * window.resolution.scale_factor());
            }
            WindowEvent::KeyboardInput(event) => {
                let pressed = event.state == ButtonState::Pressed;
                let unity_key = input::unity_key(event.key_code);
                let start = driver.text.len() as i32;
                if pressed && let Some(text) = &event.text {
                    let text = text.clone();
                    driver.text.push_str(&text);
                }
                let text_length = driver.text.len() as i32 - start;
                driver.key_events.push(KeyEvent {
                    key: i32::from(unity_key),
                    pressed: i32::from(pressed),
                    text_start: start,
                    text_length,
                });
                #[cfg(target_os = "linux")]
                {
                    match event.key_code {
                        KeyCode::ShiftLeft => driver.shift_left_down = pressed,
                        KeyCode::ShiftRight => driver.shift_right_down = pressed,
                        _ => {}
                    }
                    if linux_x11_ime_active && pressed {
                        if matches!(event.logical_key, bevy::input::keyboard::Key::Dead(_)) {
                            // A double dead-key press can commit a standalone accent with
                            // non-empty text; only leave `dead_key_pending` armed when no text
                            // was committed.
                            driver.dead_key_pending =
                                event.text.as_deref().is_none_or(str::is_empty);
                        } else if !is_modifier_key(event.key_code) && driver.dead_key_pending {
                            driver.dead_key_pending = false;
                            if let Some(composed) = &event.text
                                && !composed.is_empty()
                            {
                                let shifted = driver.shift_left_down || driver.shift_right_down;
                                if let Some(raw_ch) =
                                    host_keyboard::uncomposed_char(unity_key, shifted)
                                {
                                    let mut utf8 = [0u8; 4];
                                    let raw_str = raw_ch.encode_utf8(&mut utf8);
                                    if composed.as_str() != raw_str {
                                        let raw_start = driver.text.len() as i32;
                                        driver.text.push_str(raw_str);
                                        let raw_len = driver.text.len() as i32 - raw_start;
                                        driver.key_events.push(KeyEvent {
                                            key: KeyEvent::LEGACY_INPUT_OVERRIDE_KEY,
                                            pressed: 1,
                                            text_start: raw_start,
                                            text_length: raw_len,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
            WindowEvent::MouseButtonInput(event) => {
                let Some(bit) = MOUSE_BUTTONS.iter().position(|b| *b == event.button) else {
                    continue;
                };
                let start = driver.text.len() as i32;
                driver.key_events.push(KeyEvent {
                    key: i32::from(input::MOUSE0 + bit as u16),
                    pressed: i32::from(event.state == ButtonState::Pressed),
                    text_start: start,
                    text_length: 0,
                });
            }
            // Text the input method commits joins the frame's text (`Input.inputString`) and comes
            // as a text-only key event; the composition and whether it is enabled go to
            // `Input.compositionString` and `Input.imeIsSelected`.
            WindowEvent::Ime(input) => {
                use unbound_runtime::ime::{self, ImeEvent};
                if linux_x11_ime_active {
                    // On Linux X11 6000.0 (tests/projects/linuxime), Input.compositionString stays
                    // empty and Input.imeIsSelected stays false; committed text from XIM/compose
                    // still reaches Input.inputString, IMGUI, UI Toolkit, and Input System.
                    if let bevy::window::Ime::Commit { value, .. } = input
                        && !value.is_empty()
                    {
                        #[cfg(target_os = "linux")]
                        {
                            driver.dead_key_pending = false;
                        }
                        let start = driver.text.len() as i32;
                        driver.text.push_str(value);
                        let text_length = driver.text.len() as i32 - start;
                        driver.key_events.push(KeyEvent {
                            key: 0,
                            pressed: 1,
                            text_start: start,
                            text_length,
                        });
                    }
                    continue;
                }
                let is_preedit = matches!(input, bevy::window::Ime::Preedit { .. });
                let is_commit = matches!(input, bevy::window::Ime::Commit { .. });
                let event = match input {
                    bevy::window::Ime::Preedit { value, cursor, .. } => ImeEvent::Preedit {
                        value,
                        cursor: *cursor,
                    },
                    bevy::window::Ime::Commit { value, .. } => ImeEvent::Commit(value),
                    bevy::window::Ime::Enabled { .. } => ImeEvent::Enabled,
                    bevy::window::Ime::Disabled { .. } => ImeEvent::Disabled,
                };
                // On macOS, Carbon TIS (`host_ime`) drives `Input.imeIsSelected` independently of
                // winit's `Ime::Enabled` / `Ime::Disabled` composition lifecycle.
                let (added, composition_changed) =
                    ime::event_with_selection(event, &mut driver.text, !mac_ime_active);
                // Composition changes emit a zero-character KeyDown event (matching Unity
                // 6000.0.71f1 on macOS) so IMGUI and UI Toolkit text fields update their
                // selection and composition preview.
                if mac_ime_active && is_preedit && composition_changed {
                    let start = driver.text.len() as i32;
                    driver.key_events.push(KeyEvent {
                        key: KeyEvent::IME_COMPOSITION_KEY,
                        pressed: 1,
                        text_start: start,
                        text_length: 0,
                    });
                }
                // Committed text also comes as a text-only key event so IMGUI/uGUI/UI Toolkit text
                // fields and the Input System receive it. On macOS 6000.0, NSTextInputClient
                // insertText commits do not populate legacy Input.inputString (measured in
                // tests/projects/macime).
                if !added.is_empty() {
                    driver.key_events.push(KeyEvent {
                        key: if mac_ime_active {
                            KeyEvent::IME_COMMIT_KEY
                        } else {
                            0
                        },
                        pressed: 1,
                        text_start: added.start as i32,
                        text_length: added.len() as i32,
                    });
                }
                if mac_ime_active
                    && is_commit
                    && let Ok(handle) = handles.single()
                {
                    host_ime::finish_external_commit(host_ime::ImeWindow::of(handle));
                }
            }
            WindowEvent::WindowFocused(focused) if !focused.focused => {
                #[cfg(target_os = "linux")]
                {
                    driver.dead_key_pending = false;
                    driver.shift_left_down = false;
                    driver.shift_right_down = false;
                }
            }
            _ => {}
        }
    }
    // On measured macOS families (6000.0), query AppKit directly every frame so the pointer tracks
    // in-window, outside-window, post-warp (CGWarpMouseCursorPosition does not emit NSEvents), and
    // locked-cursor warps accurately (matches the macOS Unity 6000.0.71f1 Editor,
    // tests/projects/initialpointer and tests/projects/inputplatform macos_warp.py). Elsewhere,
    // Bevy supplies the pointer while it is over the window, measured Linux X11 also accepts
    // unclamped `CursorMoved` events delivered during X11 drags outside the window, and AppKit
    // supplies the unlocked pointer outside the window on unmeasured macOS (Q710).
    let linux_x11_measured =
        cfg!(target_os = "linux") && driver.linux_warp_measured && pointer_window.is_x11();
    let cursor_locked = cursors
        .single()
        .is_ok_and(|(_, options)| options.grab_mode == CursorGrabMode::Locked);
    let host_position = if driver.mac_warp_measured {
        host_pointer::position(pointer_window)
    } else {
        None
    };
    let (resolved_mouse, pointer_known) = resolve_pointer_position(
        host_position,
        window.physical_cursor_position(),
        last_cursor_moved,
        linux_x11_measured,
        cursor_locked,
        || host_pointer::position(pointer_window),
    );
    if let Some(pos) = resolved_mouse {
        driver.mouse = pos;
    }
    // The remote viewers' input joins the window's.
    let mut watched = false;
    if let Some(session) = &settings.remote {
        watched = session.watching();
        let events = session.take_input();
        driver.remote.update(events);
        let size = Vec2::new(
            window.physical_width() as f32,
            window.physical_height() as f32,
        );
        if let Some(pointer) = driver.remote.pointer
            && (driver.remote.active || driver.remote.buttons != 0)
        {
            driver.mouse = pointer * size;
        }
        mouse_buttons |= driver.remote.buttons;
        for bit in 0..5 {
            if driver.remote.buttons & (1 << bit) != 0 {
                driver.keys.set(input::MOUSE0 + bit as u16);
            }
        }
        for code in 0..512u16 {
            if driver.remote.keys.contains(code) {
                driver.keys.set(code);
            }
        }
        scroll += driver.remote.scroll;
        let events = std::mem::take(&mut driver.remote.key_events);
        for (key, pressed, text) in &events {
            let start = driver.text.len() as i32;
            if let Some(c) = text {
                driver.text.push(*c);
            }
            let text_length = driver.text.len() as i32 - start;
            driver.key_events.push(KeyEvent {
                key: i32::from(*key),
                pressed: i32::from(*pressed),
                text_start: start,
                text_length,
            });
        }
        driver.remote.key_events = events;
    }
    let motion_seq = host_pointer::native_mouse_motion_count();
    let saw_native_motion = motion_seq != driver.locked_warp_motion_seq;
    driver.locked_warp_motion_seq = motion_seq;
    let mut raw_motion = accumulate_locked_raw_motion(
        mouse_motion.read().map(|event| event.delta),
        saw_native_motion,
        cursor_locked,
        &mut driver.pending_locked_warp_jump,
    );
    let linux_x11_locked_active = linux_x11_measured && cursor_locked;
    if linux_x11_locked_active {
        let size = (window.physical_width(), window.physical_height());
        let (cx, cy) = host_pointer::x11_locked_center(size.0, size.1);
        let center = Vec2::new(cx as f32, cy as f32);
        let resized_while_locked = driver.linux_locked_engaged
            && driver.linux_locked_size.is_some_and(|prev| prev != size);
        if resized_while_locked {
            if let Some((ax, ay)) = host_pointer::x11_recenter(pointer_window, size.0, size.1) {
                driver.linux_locked_anchor = Some(Vec2::new(ax as f32, ay as f32));
            }
            driver.linux_locked_size = Some(size);
            raw_motion = Vec2::ZERO;
        } else {
            let anchor = driver.linux_locked_anchor.unwrap_or(center);
            // Under X11 `XGrabPointer` + root `XI_RawMotion`, X.Org delivers duplicate `XI_RawMotion`
            // events (doubling `MouseMotion`). Measure locked motion from `CursorMoved` displacement
            // around the landed re-center anchor before re-centering (matches the Linux X11 Unity
            // 6000.0.71f1 Editor, `tests/projects/inputplatform` `linux_warp.py`).
            let cursor_pos = last_cursor_moved
                .map(|fallback| window.physical_cursor_position().unwrap_or(fallback));
            let physical_motion = linux_x11_locked_motion(cursor_pos, anchor);
            raw_motion = physical_motion;
            if physical_motion != Vec2::ZERO {
                driver.linux_locked_engaged = true;
                driver.linux_locked_size = Some(size);
                if let Some((ax, ay)) = host_pointer::x11_recenter(pointer_window, size.0, size.1) {
                    driver.linux_locked_anchor = Some(Vec2::new(ax as f32, ay as f32));
                }
            }
        }
        if let Some(warp_delta) = driver.pending_linux_locked_warp_delta.take() {
            raw_motion += warp_delta;
            driver.linux_locked_engaged = true;
            driver.linux_locked_size = Some(size);
        }
        if driver.linux_locked_engaged {
            driver.mouse = center;
        }
    } else if !cursor_locked {
        driver.linux_locked_engaged = false;
        driver.linux_locked_anchor = None;
        driver.linux_locked_size = None;
        driver.pending_linux_locked_warp_delta = None;
    }
    let applied_warp = driver.applied_warp.take();
    let input = FrameInput {
        real_delta_time: dt,
        screen_width: window.physical_width() as i32,
        screen_height: window.physical_height() as i32,
        mouse_x: driver.mouse.x,
        mouse_y: driver.mouse.y,
        scroll_x: scroll.x,
        scroll_y: scroll.y,
        mouse_buttons,
        // A game played from a browser has the focus there.
        focused: i32::from(window.focused || watched),
        keys: driver.keys.0.as_ptr(),
        text: driver.text.as_ptr(),
        text_length: driver.text.len() as i32,
        quit_requested: i32::from(driver.quit_requested),
        key_events: driver.key_events.as_ptr(),
        key_event_count: driver.key_events.len() as i32,
        paced: 1,
        raw_motion_x: raw_motion.x,
        raw_motion_y: raw_motion.y,
        raw_motion: if linux_x11_locked_active {
            FrameInput::RAW_MOTION_LINUX_X11_LOCKED
        } else {
            1
        },
        display_version: unbound_runtime::display::version(),
        ime_version: unbound_runtime::ime::version(),
        pointer_known: i32::from(pointer_known),
        warp_applied: i32::from(applied_warp.is_some()),
        warp_x: applied_warp.map_or(0.0, |p| p.x),
        warp_y: applied_warp.map_or(0.0, |p| p.y),
        pen_events: driver.pen_events.as_ptr(),
        pen_event_count: driver.pen_events.len() as i32,
        fixed_step: 0.0,
    };
    let keep_going = driver.inner.frame(&input);
    if keep_going && driver.mac_pen_measured {
        host_pen::schedule_appkit_drain(pointer_window);
    }
    // The presentation follows the game's vertical sync setting.
    if let Some(vsync) = unbound_runtime::presentation::vsync()
        && let Ok(mut window) = windows.single_mut()
    {
        let mode = if vsync {
            PresentMode::AutoVsync
        } else {
            PresentMode::AutoNoVsync
        };
        if window.present_mode != mode {
            window.present_mode = mode;
        }
    }
    if let Ok((entity, mut options)) = cursors.single_mut() {
        if let Some(mut cursor) = unbound_runtime::cursor::changed(&mut driver.cursor_seen) {
            let warp = cursor.warp.take();
            let was_locked = options.grab_mode == CursorGrabMode::Locked;
            // A warp alone leaves the applied lock, visibility and image (and a pointer Escape
            // gave back) as they are.
            if warp.is_none() || driver.cursor.as_ref() != Some(&cursor) {
                apply_cursor(
                    &cursor,
                    entity,
                    &mut options,
                    driver.mac_warp_measured,
                    linux_x11_measured,
                    &mut images,
                    &mut driver.cursor_images,
                    &mut commands,
                );
                driver.cursor_released = false;
            }
            driver.cursor = Some(cursor);
            let locked = options.grab_mode == CursorGrabMode::Locked;
            if !locked {
                driver.pending_locked_warp_jump = None;
                driver.linux_locked_engaged = false;
                driver.linux_locked_anchor = None;
                driver.linux_locked_size = None;
                driver.pending_linux_locked_warp_delta = None;
            }
            if let Some(warp) = warp
                && let Ok(mut window) = windows.single_mut()
            {
                let size = (window.physical_width(), window.physical_height());
                match warp_cursor(
                    &mut window,
                    pointer_window,
                    warp,
                    driver.mac_warp_measured,
                    driver.linux_warp_measured,
                    was_locked,
                    locked,
                    driver.linux_locked_engaged,
                    driver.mouse,
                    &mut driver.warp_outside_warned,
                ) {
                    WarpAction::None => {}
                    WarpAction::MacApplied(outcome) => {
                        driver.applied_warp = Some(Vec2::new(
                            outcome.landed_pixels.0 as f32,
                            outcome.landed_pixels.1 as f32,
                        ));
                        if locked {
                            let jump = Vec2::new(
                                outcome.quartz_jump.0 as f32,
                                outcome.quartz_jump.1 as f32,
                            );
                            if jump != Vec2::ZERO {
                                let prev = driver.pending_locked_warp_jump.unwrap_or(Vec2::ZERO);
                                driver.pending_locked_warp_jump = Some(prev + jump);
                                driver.locked_warp_motion_seq =
                                    host_pointer::native_mouse_motion_count();
                            }
                        }
                    }
                    WarpAction::LinuxLockedDelta { delta, anchor } => {
                        let prev = driver.pending_linux_locked_warp_delta.unwrap_or(Vec2::ZERO);
                        driver.pending_linux_locked_warp_delta = Some(prev + delta);
                        driver.linux_locked_engaged = true;
                        driver.linux_locked_anchor = Some(anchor);
                        driver.linux_locked_size = Some(size);
                    }
                    WarpAction::LinuxDeferUnlock(deferred) => {
                        driver.deferred_x11_warp = Some(deferred);
                    }
                }
            } else if linux_x11_measured
                && locked
                && !was_locked
                && let Ok(window) = windows.single()
            {
                let size = (window.physical_width(), window.physical_height());
                if let Some((ax, ay)) = host_pointer::x11_recenter(pointer_window, size.0, size.1) {
                    driver.linux_locked_anchor = Some(Vec2::new(ax as f32, ay as f32));
                }
                driver.linux_locked_engaged = true;
                driver.linux_locked_size = Some(size);
            }
        } else if let Some(cursor) = &driver.cursor
            && (cursor.lock != 0 || !cursor.visible)
        {
            // Escape gives the pointer back, a click in the window takes it again (the Editor's
            // game view does so).
            if !driver.cursor_released && keys.just_pressed(KeyCode::Escape) {
                options.grab_mode = CursorGrabMode::None;
                options.visible = true;
                driver.cursor_released = true;
                driver.pending_locked_warp_jump = None;
                driver.linux_locked_engaged = false;
                driver.linux_locked_anchor = None;
                driver.linux_locked_size = None;
                driver.pending_linux_locked_warp_delta = None;
            } else if driver.cursor_released && buttons.just_pressed(MouseButton::Left) {
                options.grab_mode =
                    grab_mode(cursor.lock, driver.mac_warp_measured, linux_x11_measured);
                options.visible = cursor_visible(cursor, linux_x11_measured);
                driver.cursor_released = false;
                if linux_x11_measured
                    && options.grab_mode == CursorGrabMode::Locked
                    && let Ok(window) = windows.single()
                {
                    let size = (window.physical_width(), window.physical_height());
                    if let Some((ax, ay)) =
                        host_pointer::x11_recenter(pointer_window, size.0, size.1)
                    {
                        driver.linux_locked_anchor = Some(Vec2::new(ax as f32, ay as f32));
                    }
                    driver.linux_locked_engaged = true;
                    driver.linux_locked_size = Some(size);
                }
            }
        }
    }
    // The game's IME request (`Input.imeCompositionMode`, `Input.compositionCursorPos` in window
    // pixels from the top left; Bevy places the input method's windows in the system's logical
    // pixels, whatever scale the window's resolution overrides).
    if let Some(request) = unbound_runtime::ime::take_request()
        && settings.remote.is_none()
        && let Ok(mut window) = windows.single_mut()
    {
        let position = Vec2::from(request.position) / window.resolution.base_scale_factor();
        // On Linux X11 without an external XIM server (unset / `@im=local` / `@im=none`), leave
        // winit's `ime_enabled` off so xkbcommon handles dead-key compose locally while preserving
        // physical key events for legacy `Input.inputString` (tests/projects/linuxime). With a
        // configured external XIM server, forward `request.enabled` and `ime_position` to XIM.
        #[cfg(target_os = "linux")]
        let desired_enabled = if linux_x11_ime_active && !driver.linux_external_xim {
            false
        } else {
            request.enabled
        };
        #[cfg(not(target_os = "linux"))]
        let desired_enabled = request.enabled;
        if window.ime_enabled != desired_enabled {
            let disabling = window.ime_enabled && !desired_enabled;
            window.ime_enabled = desired_enabled;
            if disabling
                && mac_ime_active
                && let Ok(handle) = handles.single()
            {
                host_ime::discard_marked_text(host_ime::ImeWindow::of(handle));
            }
        }
        if window.ime_position != position {
            window.ime_position = position;
        }
    }
    driver.frames += 1;
    if let Some(session) = &settings.remote {
        remote::capture(&mut commands, session, &settings.remote_capture);
    }
    let frame = driver.frames;
    for (_, path) in settings.snapshots.iter().filter(|(at, _)| *at == frame) {
        let pending = settings.pending.clone();
        pending.fetch_add(1, Ordering::SeqCst);
        captures.request(path.clone(), move || {
            pending.fetch_sub(1, Ordering::SeqCst);
        });
    }
    if !keep_going || driver.quit_requested {
        driver.stop();
        exit.write(AppExit::Success);
    }
}

fn flush_deferred_x11_warp(mut driver: NonSendMut<Driver>) {
    if let Some(warp) = driver.deferred_x11_warp.take() {
        let _ = host_pointer::x11_warp(warp.window, warp.x, warp.y, warp.width, warp.height, false);
    }
}

#[cfg(target_os = "linux")]
fn is_modifier_key(key: KeyCode) -> bool {
    matches!(
        key,
        KeyCode::ShiftLeft
            | KeyCode::ShiftRight
            | KeyCode::ControlLeft
            | KeyCode::ControlRight
            | KeyCode::AltLeft
            | KeyCode::AltRight
            | KeyCode::SuperLeft
            | KeyCode::SuperRight
            | KeyCode::CapsLock
            | KeyCode::NumLock
    )
}

/// Hardware cursor visibility: per Unity 6000.0 `CursorLockMode.Locked` documentation, a locked
/// cursor is hidden regardless of `Cursor.visible`; applied on measured Linux X11 6000.0 while
/// unmeasured releases and Wayland retain `cursor.visible`.
fn cursor_visible(cursor: &unbound_runtime::cursor::CursorState, linux_x11_measured: bool) -> bool {
    cursor.visible && !(cfg!(target_os = "linux") && linux_x11_measured && cursor.lock == 1)
}

/// The game's cursor on the window: Unity's lock modes as grab modes (X11 confines a locked
/// cursor: its raw motion still reaches the game), the visibility, the image and its hotspot.
#[allow(clippy::too_many_arguments)]
fn apply_cursor(
    cursor: &unbound_runtime::cursor::CursorState,
    window: Entity,
    options: &mut CursorOptions,
    mac_warp_measured: bool,
    linux_warp_measured: bool,
    images: &mut Assets<Image>,
    cursor_images: &mut CursorImages,
    commands: &mut Commands,
) {
    options.grab_mode = grab_mode(cursor.lock, mac_warp_measured, linux_warp_measured);
    options.visible = cursor_visible(cursor, linux_warp_measured);
    let icon = match &cursor.image {
        None => CursorIcon::System(SystemCursorIcon::Default),
        Some(image) => {
            let handle = cursor_images.handle(image, images);
            CursorIcon::Custom(CustomCursor::Image(CustomCursorImage {
                handle,
                hotspot: image.hotspot,
                ..Default::default()
            }))
        }
    };
    commands.entity(window).insert(icon);
}

/// One image per distinct cursor (picture and hotspot): a cursor set again (a texture cursor
/// hovered again, an animated cursor's frames cycled) reuses its image, so the window's cache of
/// system cursors, kept per image and never emptied, holds one entry per distinct cursor and does
/// not grow when cursors repeat.
#[derive(Default)]
struct CursorImages {
    images: std::collections::HashMap<unbound_runtime::cursor::CursorImage, Handle<Image>>,
}

impl CursorImages {
    fn handle(
        &mut self,
        image: &unbound_runtime::cursor::CursorImage,
        images: &mut Assets<Image>,
    ) -> Handle<Image> {
        if let Some(handle) = self.images.get(image) {
            return handle.clone();
        }
        let handle = images.add(Image::new(
            bevy::render::render_resource::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
            bevy::render::render_resource::TextureDimension::D2,
            image.rgba.clone(),
            bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
            bevy::asset::RenderAssetUsages::MAIN_WORLD,
        ));
        self.images.insert(image.clone(), handle.clone());
        handle
    }
}

/// Sums a frame's raw mouse-motion events and removes a macOS Quartz warp-induced displacement
/// once when at least one motion event arrives while locked — whether reported via Bevy's
/// `MouseMotion` stream (including multi-event zero-sum frames) or observed directly on macOS
/// AppKit via `saw_native_motion` (a single zero-delta `NSEvent` dropped by winit) — preserving
/// any genuine physical mouse motion in the frame.
fn accumulate_locked_raw_motion(
    events: impl IntoIterator<Item = Vec2>,
    saw_native_motion: bool,
    locked: bool,
    pending_warp_jump: &mut Option<Vec2>,
) -> Vec2 {
    let mut delta = Vec2::ZERO;
    let mut saw_event = saw_native_motion;
    for event_delta in events {
        delta += event_delta;
        saw_event = true;
    }
    if !locked {
        *pending_warp_jump = None;
        return delta;
    }
    if saw_event && let Some(jump) = pending_warp_jump.take() {
        return delta - jump;
    }
    delta
}

/// Resolves the frame's pointer position and whether the host currently knows it:
/// 1. Measured macOS live AppKit query (`host_position`),
/// 2. Bevy's in-window `Window::physical_cursor_position()`,
/// 3. On measured Linux X11 only, unclamped `CursorMoved` (e.g. X11 implicit button-grab drag
///    outside the window where `Window::physical_cursor_position()` returns `None`),
/// 4. Unlocked host fallback (`unlocked_host_position`, AppKit on unmeasured macOS, Q710).
fn resolve_pointer_position(
    host_position: Option<(f64, f64)>,
    window_cursor: Option<Vec2>,
    last_cursor_moved: Option<Vec2>,
    linux_x11_measured: bool,
    cursor_locked: bool,
    unlocked_host_position: impl FnOnce() -> Option<(f64, f64)>,
) -> (Option<Vec2>, bool) {
    if let Some((x, y)) = host_position {
        (Some(Vec2::new(x as f32, y as f32)), true)
    } else if let Some(position) = window_cursor {
        (Some(position), true)
    } else if linux_x11_measured && let Some(position) = last_cursor_moved {
        (Some(position), true)
    } else if !cursor_locked && let Some((x, y)) = unlocked_host_position() {
        (Some(Vec2::new(x as f32, y as f32)), true)
    } else {
        (None, false)
    }
}

/// Computes locked physical mouse motion on Linux X11 from the frame's last `CursorMoved` position
/// relative to the landed re-center anchor, returning `Vec2::ZERO` when no motion event arrived or
/// when the event is the synthetic re-centering warp at `anchor`.
fn linux_x11_locked_motion(cursor_moved: Option<Vec2>, anchor: Vec2) -> Vec2 {
    match cursor_moved {
        Some(pos) => pos - anchor,
        None => Vec2::ZERO,
    }
}

/// Host-side outcome of applying a `Mouse.WarpCursorPosition` request.
#[derive(Clone, Copy, Debug, PartialEq)]
enum WarpAction {
    None,
    MacApplied(host_pointer::WarpOutcome),
    LinuxLockedDelta { delta: Vec2, anchor: Vec2 },
    LinuxDeferUnlock(DeferredX11Warp),
}

impl std::fmt::Debug for DeferredX11Warp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeferredX11Warp")
            .field("x", &self.x)
            .field("y", &self.y)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

impl PartialEq for DeferredX11Warp {
    fn eq(&self, other: &Self) -> bool {
        self.x == other.x
            && self.y == other.y
            && self.width == other.width
            && self.height == other.height
    }
}

/// `Mouse.WarpCursorPosition`: Unity's screen coordinates (window pixels from the bottom left).
/// On measured macOS families (`mac_warp_measured && warp.mac_measured`), warps directly through
/// AppKit/CoreGraphics so coordinates outside the window and locked cursors are honored without
/// re-associating a locked cursor (disassociating first on a same-frame lock + warp, and
/// cancelling Quartz's local-event suppression on unlocked warps), returning the host-confirmed
/// post-warp position and Quartz displacement. On measured Linux X11 families
/// (`linux_warp_measured && warp.linux_measured`), warps directly through X11 with floor
/// coordinates (including outside-window targets without warning), defers unlocked warps on a
/// same-frame unlock until after `Last` ungrabs the pointer, and computes the root-clamped delta
/// while keeping a locked cursor centered. Elsewhere (Wayland and unmeasured release families),
/// Bevy moves the system's cursor when the window's cursor position changes, only to a position
/// inside the window; one outside is reported (once) and not applied.
#[allow(clippy::too_many_arguments)]
fn warp_cursor(
    window: &mut Window,
    pointer_window: host_pointer::PointerWindow,
    warp: unbound_runtime::cursor::CursorWarp,
    mac_warp_measured: bool,
    linux_warp_measured: bool,
    was_locked: bool,
    locked: bool,
    linux_locked_engaged: bool,
    current_mouse: Vec2,
    warned: &mut bool,
) -> WarpAction {
    warp_cursor_with(
        window,
        pointer_window,
        warp,
        mac_warp_measured,
        linux_warp_measured,
        was_locked,
        locked,
        linux_locked_engaged,
        current_mouse,
        warned,
        |x, y, was_locked, locked| host_pointer::warp(pointer_window, x, y, was_locked, locked),
        |x, y, width, height, locked| {
            host_pointer::x11_warp(pointer_window, x, y, width, height, locked)
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn warp_cursor_with(
    window: &mut Window,
    pointer_window: host_pointer::PointerWindow,
    warp: unbound_runtime::cursor::CursorWarp,
    mac_warp_measured: bool,
    linux_warp_measured: bool,
    was_locked: bool,
    locked: bool,
    linux_locked_engaged: bool,
    current_mouse: Vec2,
    warned: &mut bool,
    mac_host_warp: impl FnOnce(f64, f64, bool, bool) -> Option<Option<host_pointer::WarpOutcome>>,
    linux_host_warp: impl FnOnce(
        f64,
        f64,
        u32,
        u32,
        bool,
    ) -> Option<Option<host_pointer::X11WarpOutcome>>,
) -> WarpAction {
    let [x, y] = warp.position;
    if mac_warp_measured && warp.mac_measured {
        match mac_host_warp(x, y, was_locked, locked) {
            Some(Some(outcome)) => return WarpAction::MacApplied(outcome),
            Some(None) => return WarpAction::None,
            None => {}
        }
    }
    if linux_warp_measured && warp.linux_measured {
        let width = window.physical_width();
        let height = window.physical_height();
        if !locked && was_locked && pointer_window.is_x11() {
            return WarpAction::LinuxDeferUnlock(DeferredX11Warp {
                window: pointer_window,
                x,
                y,
                width,
                height,
            });
        }
        match linux_host_warp(x, y, width, height, locked) {
            Some(Some(outcome)) => {
                if locked {
                    let origin = if was_locked && linux_locked_engaged {
                        outcome.center_in_window
                    } else {
                        (
                            current_mouse.x.floor() as i32,
                            current_mouse.y.floor() as i32,
                        )
                    };
                    let delta = Vec2::new(
                        (outcome.target_in_window.0 - origin.0) as f32,
                        (outcome.target_in_window.1 - origin.1) as f32,
                    );
                    let anchor = Vec2::new(
                        outcome.anchor_in_window.0 as f32,
                        outcome.anchor_in_window.1 as f32,
                    );
                    return WarpAction::LinuxLockedDelta { delta, anchor };
                }
                return WarpAction::None;
            }
            Some(None) => return WarpAction::None,
            None => {}
        }
    }
    let width = f64::from(window.physical_width());
    let height = f64::from(window.physical_height());
    let target = bevy::math::DVec2::new(x, height - y);
    if target.x >= 0.0 && target.y >= 0.0 && target.x < width && target.y < height {
        window.set_physical_cursor_position(Some(target));
    } else if !*warned {
        *warned = true;
        tracing::warn!(
            "Mouse.WarpCursorPosition({x}, {y}) lies outside the {width}x{height} window: \
             Unbound moves the cursor only within the window, this warp and later ones outside it are ignored"
        );
    }
    WarpAction::None
}

/// Unity's `CursorLockMode` as a grab mode. On measured macOS (`mac_warp_measured`) and Linux X11
/// (`linux_warp_measured`) Editor Play mode families, cursor confinement is unsupported (Unity
/// 6000.0 `Cursor.lockState`: standalone Windows/Linux players only), so `Confined` maps to
/// `CursorGrabMode::None`; unmeasured releases retain `CursorGrabMode::Confined`.
fn grab_mode(lock: i32, mac_warp_measured: bool, linux_warp_measured: bool) -> CursorGrabMode {
    match lock {
        1 => CursorGrabMode::Locked,
        2 => {
            #[cfg(target_os = "macos")]
            if mac_warp_measured {
                return CursorGrabMode::None;
            }
            #[cfg(target_os = "linux")]
            if linux_warp_measured {
                return CursorGrabMode::None;
            }
            let _ = (mac_warp_measured, linux_warp_measured);
            CursorGrabMode::Confined
        }
        _ => CursorGrabMode::None,
    }
}

fn finish_run(
    mut driver: NonSendMut<Driver>,
    settings: Res<RunSettings>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(limit) = settings.frames else {
        return;
    };
    let done = if settings.screenshot.is_some() {
        settings.saved.load(Ordering::SeqCst)
    } else {
        driver.frames >= limit
    } && settings.pending.load(Ordering::SeqCst) == 0;
    if done {
        driver.stop();
        exit.write(AppExit::Success);
    }
}

/// The window size the host gives a window asked for at `width` x `height` pixels: on macOS a
/// titled window's content is kept within the main screen's usable area, so a larger request
/// gets that; elsewhere the request itself. Called before the window opens, so scripts see the
/// window's size from the first callback (engine consistency: tests/projects/macdisplay's
/// oversized window).
pub fn fitted_window_size(width: i32, height: i32) -> (i32, i32) {
    match host_display::largest_window_content() {
        Some((largest_width, largest_height)) => {
            (width.min(largest_width), height.min(largest_height))
        }
        None => (width, height),
    }
}

/// Makes host display answers available to Awake/OnEnable before the window is created.
/// If no display can be queried, keep the explicit unavailable answer until window discovery.
pub fn initialize_display() {
    match host_display::snapshot(None, host_display::WindowView::default()) {
        Ok(display) => {
            unbound_runtime::display::publish(unbound_runtime::display::Display::Known(display));
            host_display::watch();
        }
        Err(error) => unbound_runtime::display::publish(
            unbound_runtime::display::Display::Unavailable(format!("{error:#}")),
        ),
    }
}

/// Publishes the display the window is on for `Screen.currentResolution` & co
/// (`unbound_runtime::display`): the monitor the window system places the window on, else the
/// primary monitor. These APIs describe the host desktop, including in a remote session.
/// Republished when the window changes monitor or the monitor's description changes.
fn publish_display(
    // On the main thread, where macOS's host display query reads AppKit.
    _main: NonSend<Driver>,
    windows: Query<Option<&bevy::window::OnMonitor>, With<PrimaryWindow>>,
    handles: Query<&bevy::window::RawHandleWrapper, With<PrimaryWindow>>,
    monitors: Query<(
        Entity,
        Ref<bevy::window::Monitor>,
        bevy::ecs::query::Has<bevy::window::PrimaryMonitor>,
    )>,
    mut published: Local<Option<Option<Entity>>>,
) {
    use unbound_runtime::display::{self, Display, DisplayMode, DisplaySnapshot};
    let on = windows.single().ok().flatten().map(|link| link.0);
    let found = on
        .and_then(|entity| monitors.get(entity).ok())
        .or_else(|| monitors.iter().find(|(_, _, primary)| *primary));
    let key = found.as_ref().map(|(entity, _, _)| *entity);
    let changed = found
        .as_ref()
        .is_some_and(|(_, monitor, _)| monitor.is_changed());
    let host_changed = host_display::changed();
    if *published == Some(key) && !changed && !host_changed {
        return;
    }
    *published = Some(key);
    let view = handles
        .single()
        .ok()
        .and_then(|handle| match handle.get_window_handle() {
            #[cfg(target_os = "macos")]
            wgpu::rwh::RawWindowHandle::AppKit(appkit) => Some(appkit.ns_view),
            _ => None,
        });
    let Some((entity, monitor, _)) = found else {
        // Before the window system reports its monitors, the window itself tells its screen
        // (macOS), so the display known at startup is not dropped.
        if view.is_some()
            && let Ok(snapshot) = host_display::snapshot(None, host_display::WindowView(view))
        {
            display::publish(Display::Known(snapshot));
            return;
        }
        display::publish(Display::Unavailable(
            "the window system reports no monitor".into(),
        ));
        return;
    };
    match host_display::snapshot(monitor.name.as_deref(), host_display::WindowView(view)) {
        Ok(snapshot) => {
            host_display::watch();
            display::publish(Display::Known(snapshot));
            return;
        }
        Err(error) => tracing::warn!("Screen display details unavailable: {error:#}"),
    }
    let details = host_display::Details {
        refresh_numerator: monitor.refresh_rate_millihertz.unwrap_or(0),
        refresh_denominator: if monitor.refresh_rate_millihertz.is_some() {
            1000
        } else {
            1
        },
        ..Default::default()
    };
    display::publish(Display::Known(DisplaySnapshot {
        dpi: details.dpi,
        info_refresh_numerator: details.refresh_numerator,
        info_refresh_denominator: details.refresh_denominator.max(1),
        work_area: details.work_area.unwrap_or([
            0,
            0,
            monitor.physical_width as i32,
            monitor.physical_height as i32,
        ]),
        id: entity.to_bits(),
        name: monitor.name.clone(),
        width: monitor.physical_width,
        height: monitor.physical_height,
        refresh_rate_millihertz: monitor.refresh_rate_millihertz,
        refresh_ratio: None,
        points: None,
        scale_factor: monitor.scale_factor,
        modes: monitor
            .video_modes
            .iter()
            .map(|mode| DisplayMode {
                width: mode.physical_size.x,
                height: mode.physical_size.y,
                refresh_rate_millihertz: mode.refresh_rate_millihertz,
                refresh_ratio: None,
            })
            .collect(),
    }));
}

#[cfg(all(test, target_os = "macos"))]
mod window_size_tests {
    use super::*;

    /// A request the main screen holds is kept; a larger one gets the largest content AppKit
    /// gives a window there.
    #[test]
    fn a_window_larger_than_the_screen_is_fitted_to_it() {
        let (width, height) =
            host_display::largest_window_content().expect("macOS reports its main screen");
        assert!(width > 0 && height > 0);
        assert_eq!(
            fitted_window_size(320, 180),
            (320.min(width), 180.min(height))
        );
        assert_eq!(fitted_window_size(100_000, 100_000), (width, height));
        assert_eq!(fitted_window_size(100_000, 180), (width, 180.min(height)));
    }
}

#[cfg(test)]
mod cursor_image_tests {
    use super::*;
    use unbound_runtime::cursor::CursorImage;

    fn picture(value: u8, hotspot: (u16, u16)) -> CursorImage {
        CursorImage {
            width: 2,
            height: 1,
            rgba: vec![value; 8],
            hotspot,
        }
    }

    #[test]
    fn a_cursor_set_again_reuses_its_image() {
        let mut assets = Assets::<Image>::default();
        let mut cache = CursorImages::default();
        let first = cache.handle(&picture(1, (0, 0)), &mut assets);
        assert_eq!(first, cache.handle(&picture(1, (0, 0)), &mut assets));
        assert_eq!(assets.len(), 1);
    }

    #[test]
    fn another_hotspot_gets_its_own_image() {
        let mut assets = Assets::<Image>::default();
        let mut cache = CursorImages::default();
        let a = cache.handle(&picture(1, (0, 0)), &mut assets);
        let b = cache.handle(&picture(1, (1, 0)), &mut assets);
        assert_ne!(a, b);
    }

    #[test]
    fn a_cycle_of_cursors_adds_no_image_after_its_first_round() {
        let mut assets = Assets::<Image>::default();
        let mut cache = CursorImages::default();
        for _round in 0..3 {
            for value in 0..40u8 {
                cache.handle(&picture(value, (0, 0)), &mut assets);
            }
        }
        assert_eq!(assets.len(), 40);
    }
}

#[cfg(test)]
mod warp_cursor_tests {
    use super::*;
    use host_pointer::{PointerWindow, WarpOutcome, X11WarpOutcome};
    use unbound_runtime::cursor::CursorWarp;

    fn test_window() -> Window {
        Window {
            resolution: WindowResolution::new(640, 360).with_scale_factor_override(1.0),
            ..default()
        }
    }

    #[test]
    fn unmeasured_family_uses_window_path_and_ignores_outside_warps() {
        let mut window = test_window();
        let mut warned = false;
        let mut mac_called = false;
        let mut linux_called = false;

        // In-window warp goes through Bevy's window cursor position (top-left Y).
        let applied = warp_cursor_with(
            &mut window,
            PointerWindow::None,
            CursorWarp {
                position: [120.0, 80.0],
                mac_measured: true,
                linux_measured: true,
            },
            false,
            false,
            false,
            false,
            false,
            Vec2::ZERO,
            &mut warned,
            |_, _, _, _| {
                mac_called = true;
                Some(Some(WarpOutcome {
                    landed_pixels: (120.0, 280.0),
                    quartz_jump: (0.0, 0.0),
                }))
            },
            |_, _, _, _, _| {
                linux_called = true;
                Some(Some(X11WarpOutcome {
                    target_in_window: (120, 280),
                    center_in_window: (320, 180),
                    anchor_in_window: (320, 180),
                }))
            },
        );
        assert_eq!(applied, WarpAction::None);
        assert!(!mac_called && !linux_called);
        assert!(!warned);
        assert_eq!(
            window.physical_cursor_position(),
            Some(Vec2::new(120.0, 280.0))
        );

        // Outside-window warp is ignored and warns once; window cursor position stays unchanged.
        let applied_out = warp_cursor_with(
            &mut window,
            PointerWindow::None,
            CursorWarp {
                position: [-40.0, 80.0],
                mac_measured: true,
                linux_measured: true,
            },
            false,
            false,
            false,
            false,
            false,
            Vec2::ZERO,
            &mut warned,
            |_, _, _, _| {
                mac_called = true;
                Some(Some(WarpOutcome {
                    landed_pixels: (-40.0, 280.0),
                    quartz_jump: (0.0, 0.0),
                }))
            },
            |_, _, _, _, _| {
                linux_called = true;
                Some(Some(X11WarpOutcome {
                    target_in_window: (-40, 280),
                    center_in_window: (320, 180),
                    anchor_in_window: (320, 180),
                }))
            },
        );
        assert_eq!(applied_out, WarpAction::None);
        assert!(!mac_called && !linux_called);
        assert!(warned);
        assert_eq!(
            window.physical_cursor_position(),
            Some(Vec2::new(120.0, 280.0))
        );
    }

    #[test]
    fn measured_macos_path_warps_outside_window_and_forwards_lock_transition() {
        let mut window = test_window();
        let mut warned = false;
        let mut seen = None;

        let applied = warp_cursor_with(
            &mut window,
            PointerWindow::None,
            CursorWarp {
                position: [-40.0, 400.0],
                mac_measured: true,
                linux_measured: false,
            },
            true,
            false,
            false,
            true,
            false,
            Vec2::ZERO,
            &mut warned,
            |x, y, was_locked, locked| {
                seen = Some((x, y, was_locked, locked));
                Some(Some(WarpOutcome {
                    landed_pixels: (-40.0, -40.0),
                    quartz_jump: (-120.0, -15.0),
                }))
            },
            |_, _, _, _, _| None,
        );
        assert_eq!(seen, Some((-40.0, 400.0, false, true)));
        assert_eq!(
            applied,
            WarpAction::MacApplied(WarpOutcome {
                landed_pixels: (-40.0, -40.0),
                quartz_jump: (-120.0, -15.0),
            })
        );
        assert!(!warned);
        // Never touches Bevy's window cursor position (which would re-associate a locked cursor on macOS).
        assert_eq!(window.physical_cursor_position(), None);
    }

    #[test]
    fn measured_linux_x11_path_warps_outside_window_and_handles_lock_transitions() {
        let mut window = test_window();
        let mut warned = false;
        let mut seen = None;

        // Unlocked outside-window warp goes directly through X11 without warning or Bevy mutation.
        let unlocked = warp_cursor_with(
            &mut window,
            PointerWindow::None,
            CursorWarp {
                position: [-40.0, 80.0],
                mac_measured: false,
                linux_measured: true,
            },
            false,
            true,
            false,
            false,
            false,
            Vec2::new(120.0, 280.0),
            &mut warned,
            |_, _, _, _| None,
            |x, y, w, h, locked| {
                seen = Some((x, y, w, h, locked));
                Some(Some(X11WarpOutcome {
                    target_in_window: (-40, 280),
                    center_in_window: (320, 180),
                    anchor_in_window: (320, 180),
                }))
            },
        );
        assert_eq!(seen, Some((-40.0, 80.0, 640, 360, false)));
        assert_eq!(unlocked, WarpAction::None);
        assert!(!warned);
        assert_eq!(window.physical_cursor_position(), None);

        // Same-frame lock + warp computes delta from pre-lock cursor position (120, 280) to (220, 220).
        let same_frame_lock = warp_cursor_with(
            &mut window,
            PointerWindow::None,
            CursorWarp {
                position: [220.0, 140.0],
                mac_measured: false,
                linux_measured: true,
            },
            false,
            true,
            false,
            true,
            false,
            Vec2::new(120.0, 280.0),
            &mut warned,
            |_, _, _, _| None,
            |_, _, _, _, locked| {
                assert!(locked);
                Some(Some(X11WarpOutcome {
                    target_in_window: (220, 220),
                    center_in_window: (320, 180),
                    anchor_in_window: (320, 180),
                }))
            },
        );
        assert_eq!(
            same_frame_lock,
            WarpAction::LinuxLockedDelta {
                delta: Vec2::new(100.0, -60.0),
                anchor: Vec2::new(320.0, 180.0),
            }
        );

        // Settled locked outside-window warp computes delta from window center (320, 180) to (-30, 270)
        // and preserves the root-clamped anchor when the window center lies off-screen.
        let settled_locked = warp_cursor_with(
            &mut window,
            PointerWindow::None,
            CursorWarp {
                position: [-30.0, 90.0],
                mac_measured: false,
                linux_measured: true,
            },
            false,
            true,
            true,
            true,
            true,
            Vec2::new(320.0, 180.0),
            &mut warned,
            |_, _, _, _| None,
            |_, _, _, _, locked| {
                assert!(locked);
                Some(Some(X11WarpOutcome {
                    target_in_window: (-30, 270),
                    center_in_window: (320, 180),
                    anchor_in_window: (100, 180),
                }))
            },
        );
        assert_eq!(
            settled_locked,
            WarpAction::LinuxLockedDelta {
                delta: Vec2::new(-350.0, 90.0),
                anchor: Vec2::new(100.0, 180.0),
            }
        );
        assert!(!warned);

        // Same-frame unlock + outside-window warp on X11 defers to AfterLast so ungrab runs first.
        #[cfg(target_os = "linux")]
        {
            let deferred = warp_cursor_with(
                &mut window,
                PointerWindow::X11(42),
                CursorWarp {
                    position: [-40.0, 80.0],
                    mac_measured: false,
                    linux_measured: true,
                },
                false,
                true,
                true,
                false,
                true,
                Vec2::new(320.0, 180.0),
                &mut warned,
                |_, _, _, _| None,
                |_, _, _, _, _| panic!("same-frame unlock warp should defer to AfterLast"),
            );
            assert_eq!(
                deferred,
                WarpAction::LinuxDeferUnlock(DeferredX11Warp {
                    window: PointerWindow::X11(42),
                    x: -40.0,
                    y: 80.0,
                    width: 640,
                    height: 360,
                })
            );
        }
    }

    #[test]
    fn host_returning_none_falls_back_to_window_path() {
        let mut window = test_window();
        let mut warned = false;

        let applied = warp_cursor_with(
            &mut window,
            PointerWindow::None,
            CursorWarp {
                position: [200.0, 100.0],
                mac_measured: true,
                linux_measured: true,
            },
            true,
            true,
            false,
            false,
            false,
            Vec2::ZERO,
            &mut warned,
            |_, _, _, _| None,
            |_, _, _, _, _| None,
        );
        assert_eq!(applied, WarpAction::None);
        assert!(!warned);
        assert_eq!(
            window.physical_cursor_position(),
            Some(Vec2::new(200.0, 260.0))
        );
    }

    #[test]
    fn locked_raw_motion_subtracts_quartz_warp_jump_once_including_zero_sum_and_zero_delta_events()
    {
        let mut pending = Some(Vec2::new(120.0, -15.0));

        // Frame with no motion events keeps pending jump until a host motion event arrives.
        assert_eq!(
            accumulate_locked_raw_motion(std::iter::empty(), false, true, &mut pending),
            Vec2::ZERO
        );
        assert_eq!(pending, Some(Vec2::new(120.0, -15.0)));

        // First motion event carries warp jump (120, -15) + physical motion (12, -7) = (132, -22).
        assert_eq!(
            accumulate_locked_raw_motion([Vec2::new(132.0, -22.0)], true, true, &mut pending),
            Vec2::new(12.0, -7.0)
        );
        assert_eq!(pending, None);

        // Subsequent motion events pass through unchanged.
        assert_eq!(
            accumulate_locked_raw_motion([Vec2::new(5.0, -3.0)], true, true, &mut pending),
            Vec2::new(5.0, -3.0)
        );

        // Zero-sum motion frame (+132, 0) followed by (-132, 0) with pending (+120, 0) warp jump:
        // consumes the warp correction on that frame and reports (-120, 0) physical motion,
        // leaving the following frame's motion untouched.
        pending = Some(Vec2::new(120.0, 0.0));
        assert_eq!(
            accumulate_locked_raw_motion(
                [Vec2::new(132.0, 0.0), Vec2::new(-132.0, 0.0)],
                true,
                true,
                &mut pending,
            ),
            Vec2::new(-120.0, 0.0)
        );
        assert_eq!(pending, None);
        assert_eq!(
            accumulate_locked_raw_motion([Vec2::new(5.0, -3.0)], true, true, &mut pending),
            Vec2::new(5.0, -3.0)
        );

        // Single zero-delta native NSEvent (physical motion cancelled the warp jump inside one
        // event, so winit dropped DeviceEvent::MouseMotion and Bevy received zero events, while
        // the AppKit monitor observed the native event): consumes pending jump and reports the
        // true physical motion (-120, 15), leaving the next movement untouched.
        pending = Some(Vec2::new(120.0, -15.0));
        assert_eq!(
            accumulate_locked_raw_motion(std::iter::empty(), true, true, &mut pending),
            Vec2::new(-120.0, 15.0)
        );
        assert_eq!(pending, None);
        assert_eq!(
            accumulate_locked_raw_motion([Vec2::new(7.0, -4.0)], true, true, &mut pending),
            Vec2::new(7.0, -4.0)
        );

        // Unlocking clears any unconsumed pending warp jump.
        pending = Some(Vec2::new(50.0, 40.0));
        assert_eq!(
            accumulate_locked_raw_motion([Vec2::new(4.0, 2.0)], true, false, &mut pending),
            Vec2::new(4.0, 2.0)
        );
        assert_eq!(pending, None);
    }

    #[test]
    fn linux_x11_locked_motion_computes_center_displacement_and_ignores_recenter() {
        let center = Vec2::new(600.0, 340.0);
        // No CursorMoved event this frame -> zero motion.
        assert_eq!(linux_x11_locked_motion(None, center), Vec2::ZERO);
        // Synthetic re-centering CursorMoved at exact center -> zero motion.
        assert_eq!(linux_x11_locked_motion(Some(center), center), Vec2::ZERO);
        // Relative motion (+15, -8) from center -> exact 1x displacement.
        assert_eq!(
            linux_x11_locked_motion(Some(Vec2::new(615.0, 332.0)), center),
            Vec2::new(15.0, -8.0)
        );
        // Negative X, positive Y displacement.
        assert_eq!(
            linux_x11_locked_motion(Some(Vec2::new(593.0, 344.0)), center),
            Vec2::new(-7.0, 4.0)
        );
        // Partially off-screen window whose center clamped to anchor (100, 180):
        // synthetic re-center at anchor produces zero phantom motion, real motion measures from anchor.
        let clamped_anchor = Vec2::new(100.0, 180.0);
        assert_eq!(
            linux_x11_locked_motion(Some(clamped_anchor), clamped_anchor),
            Vec2::ZERO
        );
        assert_eq!(
            linux_x11_locked_motion(Some(Vec2::new(115.0, 172.0)), clamped_anchor),
            Vec2::new(15.0, -8.0)
        );
    }

    #[test]
    fn resolve_pointer_position_gates_unclamped_cursor_moved_to_measured_linux_x11() {
        // Unmeasured macOS (CursorMoved inside then CursorLeft -> window_cursor=None):
        // must fall through to AppKit unlocked host position instead of stale last_cursor_moved.
        assert_eq!(
            resolve_pointer_position(
                None,
                None,
                Some(Vec2::new(639.0, 100.0)),
                false,
                false,
                || Some((710.0, 100.0)),
            ),
            (Some(Vec2::new(710.0, 100.0)), true)
        );
        // Unmeasured Linux or Wayland (linux_x11_measured=false, no host fallback):
        // ignores unclamped last_cursor_moved and keeps pointer_known=false.
        assert_eq!(
            resolve_pointer_position(
                None,
                None,
                Some(Vec2::new(1550.0, 400.0)),
                false,
                false,
                || None,
            ),
            (None, false)
        );
        // Measured Linux X11: honors unclamped last_cursor_moved during outside-window drag.
        assert_eq!(
            resolve_pointer_position(
                None,
                None,
                Some(Vec2::new(1550.0, 400.0)),
                true,
                false,
                || None,
            ),
            (Some(Vec2::new(1550.0, 400.0)), true)
        );
        // Measured macOS live host_position always takes priority.
        assert_eq!(
            resolve_pointer_position(
                Some((-40.0, -40.0)),
                Some(Vec2::new(100.0, 100.0)),
                Some(Vec2::new(200.0, 200.0)),
                false,
                false,
                || None,
            ),
            (Some(Vec2::new(-40.0, -40.0)), true)
        );
    }

    #[test]
    fn cursor_visible_hides_hardware_cursor_while_locked_on_measured_linux_x11() {
        let mk = |visible, lock| unbound_runtime::cursor::CursorState {
            visible,
            lock,
            image: None,
            warp: None,
        };
        assert!(cursor_visible(&mk(true, 0), true));
        assert!(!cursor_visible(&mk(false, 0), true));
        assert!(cursor_visible(&mk(true, 2), true));
        assert!(!cursor_visible(&mk(false, 1), true));
        // Unmeasured releases / Wayland keep cursor.visible directly.
        assert!(cursor_visible(&mk(true, 1), false));
        #[cfg(target_os = "linux")]
        assert!(!cursor_visible(&mk(true, 1), true));
        #[cfg(not(target_os = "linux"))]
        assert!(cursor_visible(&mk(true, 1), true));
    }

    #[test]
    fn confined_grab_mode_matches_platform_and_compat_support() {
        assert_eq!(grab_mode(0, true, true), CursorGrabMode::None);
        assert_eq!(grab_mode(1, true, true), CursorGrabMode::Locked);
        assert_eq!(grab_mode(0, false, false), CursorGrabMode::None);
        assert_eq!(grab_mode(1, false, false), CursorGrabMode::Locked);
        // Unmeasured releases keep the existing Confined mapping everywhere.
        assert_eq!(grab_mode(2, false, false), CursorGrabMode::Confined);
        #[cfg(target_os = "macos")]
        assert_eq!(grab_mode(2, true, false), CursorGrabMode::None);
        #[cfg(target_os = "linux")]
        assert_eq!(grab_mode(2, false, true), CursorGrabMode::None);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        assert_eq!(grab_mode(2, true, true), CursorGrabMode::Confined);
    }
}
