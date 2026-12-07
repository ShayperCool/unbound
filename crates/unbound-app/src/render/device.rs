//! The GPU backend that draws each graphics device (`unbound_compat::GraphicsDevice`), and the
//! device's conventions as the renderer applies them. Resolved once at startup.
use unbound_compat::GraphicsDevice;

/// Runs a `wgpu` future to completion on the current thread without a runtime dependency.
pub(crate) fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    use std::thread::{self, Thread};

    struct ThreadWaker(Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::park(),
        }
    }
}

/// The wgpu backend that draws the device: OpenGL Core by wgpu's OpenGL backend (EGL; its
/// vendored changes are in vendor/wgpu-sampler/PATCHES.md), Vulkan by its Vulkan backend. macOS
/// has neither and draws with Metal.
pub fn backends(device: GraphicsDevice) -> wgpu::Backends {
    backends_on(device, unbound_compat::HostOs::current())
}

fn backends_on(device: GraphicsDevice, os: unbound_compat::HostOs) -> wgpu::Backends {
    match (device, os) {
        (GraphicsDevice::Metal, _) | (_, unbound_compat::HostOs::MacOs) => wgpu::Backends::METAL,
        (device, os) if device.drawn_by_opengl(os) => wgpu::Backends::GL,
        (GraphicsDevice::OpenGLCore | GraphicsDevice::Vulkan, unbound_compat::HostOs::Linux) => {
            wgpu::Backends::VULKAN
        }
    }
}

/// What the renderer needs of a backend beyond WebGPU's downlevel defaults: compute programs and
/// views of a texture in another format (sRGB and linear views of one texture).
const REQUIRED: wgpu::DownlevelFlags =
    wgpu::DownlevelFlags::COMPUTE_SHADERS.union(wgpu::DownlevelFlags::VIEW_FORMATS);

/// The renderer's GPU device, made once by [`start`] before the game boots.
static STARTED: std::sync::Mutex<Option<bevy::render::settings::RenderResources>> =
    std::sync::Mutex::new(None);

/// How the device's GPU device is made.
fn settings(device: GraphicsDevice) -> bevy::render::settings::WgpuSettings {
    bevy::render::settings::WgpuSettings {
        // GPU memory in blocks sized to what is used, not the large blocks of the default
        // (`Performance`): the test game held 812 MB of VRAM, half of it unused block space.
        memory_hints: bevy::render::settings::MemoryHints::MemoryUsage,
        backends: Some(backends(device)),
        ..Default::default()
    }
}

/// Whether `$DISPLAY` (its value) names an X11 display.
fn names_x11_display(display: Option<&std::ffi::OsStr>) -> bool {
    display.is_some_and(|name| !name.is_empty())
}

/// Makes the device's GPU device, as the Editor makes its graphics device before Play mode (the
/// plugins loaded when the game boots find it); false when its backend has no adapter with what
/// the renderer needs, or no window system it presents to. The window's renderer takes it
/// ([`take_started`]).
pub fn start(device: GraphicsDevice) -> bool {
    let backends = backends(device);
    if backends == wgpu::Backends::GL && !names_x11_display(std::env::var_os("DISPLAY").as_deref())
    {
        // Its EGL display is X11's (below): without one it could draw but not present.
        tracing::warn!(
            "the {device} graphics device draws into an X11 window and $DISPLAY names no X11 \
             display (under Wayland: Xwayland)"
        );
        return false;
    }
    let usable = |adapter: &wgpu::Adapter| {
        adapter
            .get_downlevel_capabilities()
            .flags
            .contains(REQUIRED)
    };
    // This instance goes before the renderer's is made: the OpenGL backend's terminates the
    // process's EGL display when it goes.
    let any_usable = {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
        });
        block_on(instance.enumerate_adapters(backends))
            .iter()
            .any(usable)
    };
    if !any_usable {
        return false;
    }
    let resources = block_on(bevy::render::renderer::initialize_renderer(
        backends,
        None,
        &settings(device),
    ));
    if !usable(&resources.3) {
        return false;
    }
    if backends == wgpu::Backends::GL {
        // The OpenGL device draws into an X11 window, as the Linux Editor (an X11 application)
        // does: its EGL display is X11's (vendor/wgpu-sampler/PATCHES.md), and EGL presents to
        // windows of its display's window system only. winit takes Wayland where these name it.
        // SAFETY: once, at startup, before the window, the game and its runtime exist. Rust's
        // own reads of the environment are serialized with this; nothing else in the process
        // reads it at this point.
        unsafe {
            std::env::remove_var("WAYLAND_DISPLAY");
            std::env::remove_var("WAYLAND_SOCKET");
        }
    }
    super::gl_interop::set_renderer(resources.0.wgpu_device());
    *STARTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(resources);
    true
}

/// The GPU device [`start`] made for the run's device (made now when none was).
pub fn take_started(device: GraphicsDevice) -> bevy::render::settings::RenderResources {
    let started = || STARTED.lock().unwrap_or_else(|e| e.into_inner()).take();
    started()
        .or_else(|| {
            start(device);
            started()
        })
        .unwrap_or_else(|| panic!("the {device} graphics device has no GPU that can draw it"))
}

/// How the renderer draws for the device: Unity's GPU projection, depth direction and target
/// orientation (see `unbound_compat::Conventions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceConventions {
    /// The screen's rows are stored top-down (Unity draws it with the projection unflipped);
    /// render textures stay bottom-up (drawn with the projection's y flipped).
    pub screen_top_down: bool,
    /// Depth 1 is near: depth tests, clears and biases are mirrored.
    pub reversed_z: bool,
    /// Clip depth from 0 to w: the GPU projection maps [-1, 1] there.
    pub clip_depth_zero_to_one: bool,
    /// Depth resolve selections for 1, 2, 4 and 8 samples, from the device profile.
    pub depth_resolve_samples: [u32; 4],
    /// Whether measured compute comparisons follow the texture-owned sampler state.
    pub compute_depth_sampler_state: bool,
    /// The screen's 8-bit color is stored blue first (`GraphicsDevice::screen_bgra`).
    pub screen_bgra: bool,
    /// Sampling applies `Texture.mipMapBias` (`GraphicsDevice::applies_mip_bias`).
    pub mip_bias: bool,
    /// Clears of packed targets round to their bits (`GraphicsDevice::packed_clears_round`).
    pub packed_clears_round: bool,
    /// Draws into packed targets round to their bits (`GraphicsDevice::packed_writes_round`).
    pub packed_writes_round: bool,
    /// A counter no dispatch has used is copied too (`GraphicsDevice::copies_unused_counters`).
    pub copies_unused_counters: bool,
    /// `SV_VertexID` counts from the draw's first vertex
    /// (`GraphicsDevice::vertex_id_from_draw_start`).
    pub vertex_id_from_draw_start: bool,
    /// An indirect draw's raw `SV_InstanceID` starts at `startInstance`
    /// (`GraphicsDevice::indirect_instance_id_from_start`).
    pub indirect_instance_id_from_start: bool,
    /// Copies between blue-first and red-first 8-bit textures copy the stored bytes
    /// (`GraphicsDevice::stores_bgra_blue_first`).
    pub bgra_copies_bytes: bool,
    /// Copies between `RG8_UNorm` and fallback `RGBA8_SRGB` (`R8G8_SRGB`) convert sRGB on the GPU
    /// (`GraphicsDevice::copies_rg8_srgb_converted`).
    pub rg8_srgb_copies_convert: bool,
    /// Native 16-bit packed Metal render targets (`MTLPixelFormatB5G6R5Unorm`, `A1BGR5Unorm`,
    /// `ABGR4Unorm`) with same-pass coalescing across `UpdateMaterial` (Metal 6000.0).
    pub native_metal_packed: bool,
    /// Integer render target clears truncate float color components instead of reinterpreting
    /// their IEEE-754 float bits (Metal 6000.0).
    pub integer_clear_truncates_float: bool,
}

impl DeviceConventions {
    pub fn depth_resolve_sample(&self, samples: u32) -> u32 {
        self.depth_resolve_samples[samples.max(1).min(8).trailing_zeros() as usize]
    }

    pub fn of(device: GraphicsDevice) -> Self {
        let c = device.conventions();
        Self {
            screen_top_down: c.uv_starts_at_top,
            reversed_z: c.reversed_z,
            clip_depth_zero_to_one: c.clip_depth_zero_to_one,
            depth_resolve_samples: [1, 2, 4, 8].map(|samples| device.depth_resolve_sample(samples)),
            compute_depth_sampler_state: device.compute_depth_sampler_state(),
            screen_bgra: device.screen_bgra(),
            mip_bias: device.applies_mip_bias(),
            packed_clears_round: device.packed_clears_round(),
            packed_writes_round: device.packed_writes_round(),
            copies_unused_counters: device.copies_unused_counters(),
            vertex_id_from_draw_start: device.vertex_id_from_draw_start(),
            indirect_instance_id_from_start: device.indirect_instance_id_from_start(),
            bgra_copies_bytes: device.stores_bgra_blue_first(),
            rg8_srgb_copies_convert: device.copies_rg8_srgb_converted(),
            native_metal_packed: false,
            integer_clear_truncates_float: false,
        }
    }

    /// Enables Metal 6000.0 measured native packed target storage and integer-clear float
    /// truncation when running on a measured Unity 6000.0 project and capable Metal device.
    pub fn with_metal_measured(
        mut self,
        device: GraphicsDevice,
        measured_6000_0: bool,
        supports_metal_packed: bool,
    ) -> Self {
        self.native_metal_packed =
            measured_6000_0 && device.native_packed_targets() && supports_metal_packed;
        self.integer_clear_truncates_float =
            measured_6000_0 && device.integer_clear_truncates_float();
        self
    }

    /// The format the screen's color is stored in.
    pub fn screen_format(&self) -> wgpu::TextureFormat {
        if self.screen_bgra {
            wgpu::TextureFormat::Bgra8Unorm
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        }
    }
}

impl DeviceConventions {
    /// Whether draws into a target use Unity's flipped projection (render textures on a device
    /// whose UV starts at the top; never the screen).
    pub fn flips(&self, screen: bool) -> bool {
        self.screen_top_down && !screen
    }

    /// Whether the target's rows are stored top-down (the screen on such a device).
    pub fn top_down(&self, screen: bool) -> bool {
        self.screen_top_down && screen
    }

    /// `GL.GetGPUProjectionMatrix`: an OpenGL-convention projection (column-major) as the device
    /// draws with it. Depth from [-1, 1] to [0, 1] (reversed: 1 near), y negated when `flip`.
    /// Matches the Unity 6000.0.71f1 Editor on Vulkan to the bit for the measured perspective
    /// and orthographic matrices.
    pub fn gpu_projection(&self, proj: &[f32; 16], flip: bool) -> [f32; 16] {
        let mut m = *proj;
        if self.clip_depth_zero_to_one {
            let sign = if self.reversed_z { -0.5 } else { 0.5 };
            for column in 0..4 {
                let (z, w) = (proj[column * 4 + 2], proj[column * 4 + 3]);
                m[column * 4 + 2] = z * sign + w * 0.5;
            }
        }
        if flip {
            for column in 0..4 {
                m[column * 4 + 1] = -m[column * 4 + 1];
            }
        }
        m
    }

    /// Depth `d` as the device stores it (reversed: 1 - d).
    pub fn depth(&self, d: f32) -> f32 {
        if self.reversed_z { 1.0 - d } else { d }
    }
}

/// Unity's CompareFunction with its operands swapped (Less and Greater, LessEqual and
/// GreaterEqual trade places; the others stay).
pub fn mirror_compare(f: u8) -> u8 {
    match f {
        2 => 5,
        5 => 2,
        4 => 7,
        7 => 4,
        f => f,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row-major text as the Editor prints a Matrix4x4, to column-major.
    fn columns(rows: [f32; 16]) -> [f32; 16] {
        let mut m = [0.0; 16];
        for r in 0..4 {
            for c in 0..4 {
                m[c * 4 + r] = rows[r * 4 + c];
            }
        }
        m
    }

    #[test]
    fn vulkan_gpu_projection_matches_the_editor() {
        // Matrix4x4.Perspective(60, 16/9, 0.3, 1000) and Ortho(-5, 5, -3, 3, 1, 11) through
        // GL.GetGPUProjectionMatrix on the 6000.0.71f1 Editor's Vulkan and OpenGL Core devices.
        let persp = columns([
            0.974278569,
            0.0,
            0.0,
            0.0,
            0.0,
            1.73205078,
            0.0,
            0.0,
            0.0,
            0.0,
            -1.0006001,
            -0.60018003,
            0.0,
            0.0,
            -1.0,
            0.0,
        ]);
        let ortho = columns([
            0.2,
            0.0,
            0.0,
            0.0,
            0.0,
            0.333333343,
            0.0,
            0.0,
            0.0,
            0.0,
            -0.2,
            -1.2,
            0.0,
            0.0,
            0.0,
            1.0,
        ]);
        let vulkan = DeviceConventions::of(GraphicsDevice::Vulkan);
        let gl = DeviceConventions::of(GraphicsDevice::OpenGLCore);
        assert_eq!(gl.gpu_projection(&persp, gl.flips(false)), persp);
        assert_eq!(
            vulkan.gpu_projection(&persp, vulkan.flips(true)),
            columns([
                0.974278569,
                0.0,
                0.0,
                0.0,
                0.0,
                1.73205078,
                0.0,
                0.0,
                0.0,
                0.0,
                0.000300049782,
                0.300090015,
                0.0,
                0.0,
                -1.0,
                0.0
            ])
        );
        assert_eq!(
            vulkan.gpu_projection(&ortho, vulkan.flips(false)),
            columns([
                0.2,
                0.0,
                0.0,
                0.0,
                0.0,
                -0.333333343,
                0.0,
                0.0,
                0.0,
                0.0,
                0.1,
                1.1,
                0.0,
                0.0,
                0.0,
                1.0
            ])
        );
        assert_eq!(vulkan.depth(1.0), 0.0);
        // The OpenGL device needs an X11 display to present to.
        use std::ffi::OsStr;
        assert!(names_x11_display(Some(OsStr::new(":0"))));
        assert!(!names_x11_display(Some(OsStr::new(""))));
        assert!(!names_x11_display(None));
        // Each device by its own backend on Linux (macOS: Metal, as before devices).
        use unbound_compat::HostOs;
        assert_eq!(
            backends_on(GraphicsDevice::OpenGLCore, HostOs::Linux),
            wgpu::Backends::GL
        );
        assert_eq!(
            backends_on(GraphicsDevice::Vulkan, HostOs::Linux),
            wgpu::Backends::VULKAN
        );
        assert_eq!(
            backends_on(GraphicsDevice::OpenGLCore, HostOs::MacOs),
            wgpu::Backends::METAL
        );
        assert_eq!(mirror_compare(4), 7);
        assert_eq!(mirror_compare(8), 8);
    }

    #[test]
    fn metal_measured_conventions_gate_packed_and_integer_clears() {
        let metal_measured = DeviceConventions::of(GraphicsDevice::Metal).with_metal_measured(
            GraphicsDevice::Metal,
            true,
            true,
        );
        assert!(metal_measured.native_metal_packed);
        assert!(metal_measured.integer_clear_truncates_float);

        // Unmeasured release families keep portable 8-bit packed fallback and non-Metal integer clears.
        let metal_unmeasured = DeviceConventions::of(GraphicsDevice::Metal).with_metal_measured(
            GraphicsDevice::Metal,
            false,
            true,
        );
        assert!(!metal_unmeasured.native_metal_packed);
        assert!(!metal_unmeasured.integer_clear_truncates_float);

        // Hardware without format_b5 support disables native packed targets even when measured.
        let metal_no_b5 = DeviceConventions::of(GraphicsDevice::Metal).with_metal_measured(
            GraphicsDevice::Metal,
            true,
            false,
        );
        assert!(!metal_no_b5.native_metal_packed);
        assert!(metal_no_b5.integer_clear_truncates_float);

        // OpenGL Core and Vulkan never enable Metal-specific conventions.
        let gl = DeviceConventions::of(GraphicsDevice::OpenGLCore).with_metal_measured(
            GraphicsDevice::OpenGLCore,
            true,
            true,
        );
        assert!(!gl.native_metal_packed);
        assert!(!gl.integer_clear_truncates_float);
        let vk = DeviceConventions::of(GraphicsDevice::Vulkan).with_metal_measured(
            GraphicsDevice::Vulkan,
            true,
            true,
        );
        assert!(!vk.native_metal_packed);
        assert!(!vk.integer_clear_truncates_float);
    }
}
