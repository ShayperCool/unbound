use std::{path::PathBuf, sync::Arc};
use unbound_runtime::FrameInput;

/// Two-dimensional `f32` vector for window/input coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

impl From<[f32; 2]> for Vec2 {
    fn from([x, y]: [f32; 2]) -> Self {
        Self { x, y }
    }
}

impl std::ops::Add for Vec2 {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl std::ops::AddAssign for Vec2 {
    fn add_assign(&mut self, rhs: Self) {
        self.x += rhs.x;
        self.y += rhs.y;
    }
}

impl std::ops::Sub for Vec2 {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl std::ops::Mul<f32> for Vec2 {
    type Output = Self;
    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs)
    }
}

impl std::ops::Mul for Vec2 {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        Self::new(self.x * rhs.x, self.y * rhs.y)
    }
}

impl std::ops::Div<f32> for Vec2 {
    type Output = Self;
    fn div(self, rhs: f32) -> Self {
        Self::new(self.x / rhs, self.y / rhs)
    }
}

/// What produces frames: the managed game, or a synthetic producer (tests, demos). Called on
/// the main thread only.
pub trait FrameDriver: 'static {
    /// Runs one frame; false when the game asked to quit.
    fn frame(&mut self, input: &FrameInput) -> bool;
    fn shutdown(&mut self);
    /// Process exit code requested via `Application.Quit(exitCode)`, if any.
    fn exit_code(&self) -> Option<i32> {
        None
    }
    /// Whether wall-clock frame pacing applies (false under scripted `--fixed-fps`).
    fn is_wall_clock_paced(&self) -> bool {
        true
    }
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

    fn exit_code(&self) -> Option<i32> {
        unbound_runtime::Game::exit_code(self)
    }

    fn is_wall_clock_paced(&self) -> bool {
        !self.has_fixed_delta()
    }
}

impl FrameDriver for unbound_runtime::standalone_pack::StandaloneGame {
    fn frame(&mut self, input: &FrameInput) -> bool {
        unbound_runtime::standalone_pack::StandaloneGame::frame(self, input)
    }

    fn shutdown(&mut self) {
        unbound_runtime::standalone_pack::StandaloneGame::shutdown(self);
    }

    fn exit_code(&self) -> Option<i32> {
        unbound_runtime::standalone_pack::StandaloneGame::exit_code(self)
    }

    fn is_wall_clock_paced(&self) -> bool {
        !self.has_fixed_delta()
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
    /// Optional host-precompiled `shaders.ushader` index for standalone desktop players.
    pub precompiled_shaders: Option<Arc<unbound_shaders::bundle::PrecompiledShaderIndex>>,
    /// Initial Unity `FullScreenMode` (`0` ExclusiveFullScreen, `1` FullScreenWindow,
    /// `2` MaximizedWindow, `3` Windowed). `None` opens a standard resizable window.
    pub fullscreen_mode: Option<u8>,
    /// Whether the window may be resized by the user (defaults to `true`).
    pub resizable: bool,
    /// Optional RGBA8 window icon `(width, height, rgba_bytes)` applied to the OS window.
    pub window_icon: Option<(u32, u32, Vec<u8>)>,
    /// Remote play: the session the window's frames go to and whose viewers' input joins the
    /// window's.
    #[cfg(feature = "remote")]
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
            precompiled_shaders: None,
            fullscreen_mode: None,
            resizable: true,
            window_icon: None,
            #[cfg(feature = "remote")]
            remote: None,
            mac_warp_measured: false,
            mac_pen_measured: false,
            linux_warp_measured: false,
            ime_supported: false,
            metal_packed_measured: false,
        }
    }
}
