use alloc::{string::String, sync::Arc, vec::Vec};
use core::{
    ffi,
    mem::ManuallyDrop,
    ptr,
    sync::atomic::{AtomicU8, AtomicUsize, Ordering},
    time::Duration,
};
use std::sync::LazyLock;

use glow::HasContext;
use hashbrown::HashMap;
use parking_lot::{MappedReentrantMutexGuard, Mutex, ReentrantMutex, ReentrantMutexGuard, RwLock};

/// The amount of time to wait while trying to obtain a lock to the adapter context
const CONTEXT_LOCK_TIMEOUT_SECS: u64 = 6;

const EGL_CONTEXT_FLAGS_KHR: i32 = 0x30FC;
const EGL_CONTEXT_OPENGL_DEBUG_BIT_KHR: i32 = 0x0001;
const EGL_CONTEXT_OPENGL_ROBUST_ACCESS_EXT: i32 = 0x30BF;
const EGL_PLATFORM_WAYLAND_KHR: u32 = 0x31D8;
const EGL_PLATFORM_X11_KHR: u32 = 0x31D5;
const EGL_PLATFORM_XCB_EXT: u32 = 0x31DC;
const EGL_PLATFORM_XCB_SCREEN_EXT: u32 = 0x31DE;
const EGL_PLATFORM_ANGLE_ANGLE: u32 = 0x3202;
const EGL_PLATFORM_ANGLE_NATIVE_PLATFORM_TYPE_ANGLE: u32 = 0x348F;
const EGL_PLATFORM_ANGLE_DEBUG_LAYERS_ENABLED: u32 = 0x3451;
const EGL_PLATFORM_SURFACELESS_MESA: u32 = 0x31DD;
const EGL_GL_COLORSPACE_KHR: u32 = 0x309D;
const EGL_GL_COLORSPACE_SRGB_KHR: u32 = 0x3089;

#[cfg(not(Emscripten))]
type EglInstance = khronos_egl::DynamicInstance<khronos_egl::EGL1_4>;

#[cfg(Emscripten)]
type EglInstance = khronos_egl::Instance<khronos_egl::Static>;

type EglLabel = *const ffi::c_void;

#[allow(clippy::upper_case_acronyms)]
type EGLDEBUGPROCKHR = Option<
    unsafe extern "system" fn(
        error: khronos_egl::Enum,
        command: *const ffi::c_char,
        message_type: u32,
        thread_label: EglLabel,
        object_label: EglLabel,
        message: *const ffi::c_char,
    ),
>;

const EGL_DEBUG_MSG_CRITICAL_KHR: u32 = 0x33B9;
const EGL_DEBUG_MSG_ERROR_KHR: u32 = 0x33BA;
const EGL_DEBUG_MSG_WARN_KHR: u32 = 0x33BB;
const EGL_DEBUG_MSG_INFO_KHR: u32 = 0x33BC;

type EglDebugMessageControlFun = unsafe extern "system" fn(
    proc: EGLDEBUGPROCKHR,
    attrib_list: *const khronos_egl::Attrib,
) -> ffi::c_int;

unsafe extern "system" fn egl_debug_proc(
    error: khronos_egl::Enum,
    command_raw: *const ffi::c_char,
    message_type: u32,
    _thread_label: EglLabel,
    _object_label: EglLabel,
    message_raw: *const ffi::c_char,
) {
    let log_severity = match message_type {
        EGL_DEBUG_MSG_CRITICAL_KHR | EGL_DEBUG_MSG_ERROR_KHR => log::Level::Error,
        EGL_DEBUG_MSG_WARN_KHR => log::Level::Warn,
        // We intentionally suppress info messages down to debug
        // so that users are not inundated with info messages from
        // the runtime.
        EGL_DEBUG_MSG_INFO_KHR => log::Level::Debug,
        _ => log::Level::Trace,
    };
    let command = unsafe { ffi::CStr::from_ptr(command_raw) }.to_string_lossy();
    let message = if message_raw.is_null() {
        "".into()
    } else {
        unsafe { ffi::CStr::from_ptr(message_raw) }.to_string_lossy()
    };

    log::log!(log_severity, "EGL '{command}' code 0x{error:x}: {message}",);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SrgbFrameBufferKind {
    /// No support for SRGB surface
    None,
    /// Using EGL 1.5's support for colorspaces
    Core,
    /// Using EGL_KHR_gl_colorspace
    Khr,
}

static PREFER_32BIT_COLOR_BUFFER: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(true);

/// Controls whether EGL config selection requests a 32-bit RGB(A)8888 color buffer (`true`,
/// matching Unity's default `PlayerSettings.use32BitDisplayBuffer = true`) or prefers a 16-bit
/// RGB565 color buffer (`false`, matching `use32BitDisplayBuffer = false`).
pub fn set_prefer_32bit_color_buffer(enabled: bool) {
    PREFER_32BIT_COLOR_BUFFER.store(enabled, Ordering::Relaxed);
}

/// Returns whether EGL config selection currently requests a 32-bit RGB(A)8888 color buffer.
pub fn prefer_32bit_color_buffer() -> bool {
    PREFER_32BIT_COLOR_BUFFER.load(Ordering::Relaxed)
}

/// Ordered EGL color-channel attribute tiers to try inside `choose_config`.
///
/// Per the EGL specification, unspecified `EGL_RED_SIZE`/`GREEN_SIZE`/`BLUE_SIZE` default to `0`
/// and `eglChooseConfig` sorts matches by `EGL_BUFFER_SIZE` ascending, which causes Android GLES3
/// drivers to pick 16-bit `RGB565` ahead of 32-bit `RGBA8888` unless 8-bit channels are explicitly
/// requested.
fn color_buffer_attribute_tiers(
    prefer_32bit: bool,
    srgb_kind: SrgbFrameBufferKind,
) -> &'static [&'static [khronos_egl::Int]] {
    const RGBA8888: &[khronos_egl::Int] = &[
        khronos_egl::RED_SIZE,
        8,
        khronos_egl::GREEN_SIZE,
        8,
        khronos_egl::BLUE_SIZE,
        8,
        khronos_egl::ALPHA_SIZE,
        8,
    ];
    const RGB888: &[khronos_egl::Int] = &[
        khronos_egl::RED_SIZE,
        8,
        khronos_egl::GREEN_SIZE,
        8,
        khronos_egl::BLUE_SIZE,
        8,
    ];
    const ALPHA8_ONLY: &[khronos_egl::Int] = &[khronos_egl::ALPHA_SIZE, 8];
    const RGB565: &[khronos_egl::Int] = &[
        khronos_egl::BUFFER_SIZE,
        16,
        khronos_egl::RED_SIZE,
        5,
        khronos_egl::GREEN_SIZE,
        6,
        khronos_egl::BLUE_SIZE,
        5,
    ];
    const ANY: &[khronos_egl::Int] = &[];

    const PREFER_32_NO_SRGB: &[&[khronos_egl::Int]] = &[RGBA8888, RGB888, ANY];
    const PREFER_32_SRGB: &[&[khronos_egl::Int]] = &[RGBA8888, ALPHA8_ONLY];
    const PREFER_16: &[&[khronos_egl::Int]] = &[RGB565, ANY];

    if prefer_32bit {
        match srgb_kind {
            SrgbFrameBufferKind::None => PREFER_32_NO_SRGB,
            SrgbFrameBufferKind::Core | SrgbFrameBufferKind::Khr => PREFER_32_SRGB,
        }
    } else {
        PREFER_16
    }
}

/// Choose GLES framebuffer configuration.
fn choose_config(
    egl: &EglInstance,
    display: khronos_egl::Display,
    srgb_kind: SrgbFrameBufferKind,
    prefer_32bit: bool,
) -> Result<(khronos_egl::Config, bool), crate::InstanceError> {
    //TODO: EGL_SLOW_CONFIG
    let tiers = [
        (
            "off-screen",
            &[
                khronos_egl::SURFACE_TYPE,
                khronos_egl::PBUFFER_BIT,
                khronos_egl::RENDERABLE_TYPE,
                khronos_egl::OPENGL_ES2_BIT,
            ][..],
        ),
        (
            "presentation",
            &[khronos_egl::SURFACE_TYPE, khronos_egl::WINDOW_BIT][..],
        ),
        #[cfg(not(target_os = "android"))]
        (
            "native-render",
            &[khronos_egl::NATIVE_RENDERABLE, khronos_egl::TRUE as _][..],
        ),
    ];

    let color_tiers = color_buffer_attribute_tiers(prefer_32bit, srgb_kind);
    let mut attributes = Vec::with_capacity(18);
    for tier_max in (0..tiers.len()).rev() {
        let name = tiers[tier_max].0;
        log::debug!("\tTrying {name}");

        for &color_attrs in color_tiers {
            attributes.clear();
            for &(_, tier_attr) in tiers[..=tier_max].iter() {
                attributes.extend_from_slice(tier_attr);
            }
            attributes.extend_from_slice(color_attrs);
            attributes.push(khronos_egl::NONE);

            match egl.choose_first_config(display, &attributes) {
                Ok(Some(config)) => {
                    if tier_max == 1 {
                        //Note: this has been confirmed to malfunction on Intel+NV laptops,
                        // but also on Angle.
                        log::info!("EGL says it can present to the window but not natively",);
                    }
                    log::debug!(
                        "\tSelected EGL config: R={:?} G={:?} B={:?} A={:?} BUF={:?} VISUAL={:?}",
                        egl.get_config_attrib(display, config, khronos_egl::RED_SIZE),
                        egl.get_config_attrib(display, config, khronos_egl::GREEN_SIZE),
                        egl.get_config_attrib(display, config, khronos_egl::BLUE_SIZE),
                        egl.get_config_attrib(display, config, khronos_egl::ALPHA_SIZE),
                        egl.get_config_attrib(display, config, khronos_egl::BUFFER_SIZE),
                        egl.get_config_attrib(display, config, khronos_egl::NATIVE_VISUAL_ID),
                    );
                    // Android emulator can't natively present either.
                    // Unbound: Linux too (the measured NVIDIA driver has no natively renderable
                    // configs, yet presents to X11 windows).
                    let tier_threshold = if cfg!(target_os = "android")
                        || cfg!(windows)
                        || cfg!(target_env = "ohos")
                        || cfg!(target_os = "linux")
                    {
                        1
                    } else {
                        2
                    };
                    return Ok((config, tier_max >= tier_threshold));
                }
                Ok(None) => {
                    log::debug!("No config found for {name} with color attrs {color_attrs:?}!");
                }
                Err(e) => {
                    log::error!("error in choose_first_config: {e:?}");
                }
            }
        }
    }

    // TODO: include diagnostic details that are currently logged
    Err(crate::InstanceError::new(String::from(
        "unable to find an acceptable EGL framebuffer configuration",
    )))
}

#[derive(Clone, Debug)]
struct EglContext {
    instance: Arc<EglInstance>,
    version: (i32, i32),
    display: khronos_egl::Display,
    raw: khronos_egl::Context,
    pbuffer: Option<khronos_egl::Surface>,
}

impl EglContext {
    fn make_current(&self) {
        self.instance
            .make_current(self.display, self.pbuffer, self.pbuffer, Some(self.raw))
            .unwrap();
    }

    fn unmake_current(&self) {
        self.instance
            .make_current(self.display, None, None, None)
            .unwrap();
    }

    fn lock_current(&self) -> EglContextLock<'_> {
        let previous = self
            .instance
            .get_current_context()
            .filter(|&context| context != self.raw)
            .and_then(|context| {
                Some((
                    self.instance.get_current_display()?,
                    self.instance.get_current_surface(khronos_egl::DRAW),
                    self.instance.get_current_surface(khronos_egl::READ),
                    context,
                ))
            });
        self.make_current();
        EglContextLock {
            instance: &self.instance,
            display: self.display,
            previous,
        }
    }
}

/// A wrapper around a [`glow::Context`] and the required EGL context that uses locking to guarantee
/// exclusive access when shared with multiple threads.
#[derive(Debug)]
pub struct AdapterContext {
    glow: ReentrantMutex<ManuallyDrop<glow::Context>>,
    /// Unbound: nesting depth of active [`AdapterContextPin`] guards on the owning thread.
    /// While non-zero, [`Self::lock`] reuses the already-current EGL context without repeating
    /// `eglMakeCurrent` bind/unbind calls.
    pin_depth: AtomicUsize,
    egl: Option<EglContext>,
}

unsafe impl Sync for AdapterContext {}
unsafe impl Send for AdapterContext {}

impl AdapterContext {
    pub fn is_owned(&self) -> bool {
        self.egl.is_some()
    }

    /// Returns the EGL instance.
    ///
    /// This provides access to EGL functions and the ability to load GL and EGL extension functions.
    pub fn egl_instance(&self) -> Option<&EglInstance> {
        self.egl.as_ref().map(|egl| &*egl.instance)
    }

    /// Returns the EGLDisplay corresponding to the adapter context.
    ///
    /// Returns [`None`] if the adapter was externally created.
    pub fn raw_display(&self) -> Option<&khronos_egl::Display> {
        self.egl.as_ref().map(|egl| &egl.display)
    }

    /// Returns the EGL version the adapter context was created with.
    ///
    /// Returns [`None`] if the adapter was externally created.
    pub fn egl_version(&self) -> Option<(i32, i32)> {
        self.egl.as_ref().map(|egl| egl.version)
    }

    pub fn raw_context(&self) -> *mut ffi::c_void {
        match self.egl {
            Some(ref egl) => egl.raw.as_ptr(),
            None => ptr::null_mut(),
        }
    }
}

impl Drop for AdapterContext {
    fn drop(&mut self) {
        struct CurrentGuard<'a>(&'a EglContext);
        impl Drop for CurrentGuard<'_> {
            fn drop(&mut self) {
                self.0.unmake_current();
            }
        }

        // Context must be current when dropped. See safety docs on
        // `glow::HasContext`.
        //
        // NOTE: This is only set to `None` by `Adapter::new_external` which
        // requires the context to be current when anything that may be holding
        // the `Arc<AdapterShared>` is dropped.
        let _guard = self.egl.as_ref().map(|egl| {
            egl.make_current();
            CurrentGuard(egl)
        });
        let glow = self.glow.get_mut();
        // SAFETY: Field not used after this.
        unsafe { ManuallyDrop::drop(glow) };
    }
}

struct EglContextLock<'a> {
    instance: &'a Arc<EglInstance>,
    display: khronos_egl::Display,
    /// Unbound: another context the thread had current before the lock (display, draw and read
    /// surfaces, context), made current again after it. EGL answers the current context of the
    /// thread's bound client API: a desktop OpenGL context is seen where `eglBindAPI` chose it.
    previous: Option<(
        khronos_egl::Display,
        Option<khronos_egl::Surface>,
        Option<khronos_egl::Surface>,
        khronos_egl::Context,
    )>,
}

impl EglContextLock<'_> {
    fn release(&mut self) {
        let result = match self.previous.take() {
            Some((display, draw, read, context)) => {
                self.instance
                    .make_current(display, draw, read, Some(context))
            }
            None => self.instance.make_current(self.display, None, None, None),
        };
        if let Err(err) = result {
            log::error!("Failed to make EGL context current: {err:?}");
        }
    }
}

/// A guard containing a lock to an [`AdapterContext`], while the GL context is kept current.
#[expect(missing_debug_implementations)]
pub struct AdapterContextLock<'a> {
    glow: ReentrantMutexGuard<'a, ManuallyDrop<glow::Context>>,
    egl: Option<EglContextLock<'a>>,
}

impl<'a> core::ops::Deref for AdapterContextLock<'a> {
    type Target = glow::Context;

    fn deref(&self) -> &Self::Target {
        &self.glow
    }
}

impl<'a> Drop for AdapterContextLock<'a> {
    fn drop(&mut self) {
        if let Some(mut egl) = self.egl.take() {
            egl.release();
        }
    }
}

/// Unbound: keeps the EGL context current on this thread across multiple `wgpu` calls while
/// holding exclusive access to [`AdapterContext`]. Releases the EGL context before unlocking the
/// mutex on drop (including unwind).
#[expect(missing_debug_implementations)]
pub struct AdapterContextPin<'a> {
    context: &'a AdapterContext,
    _glow: ReentrantMutexGuard<'a, ManuallyDrop<glow::Context>>,
    egl: Option<EglContextLock<'a>>,
}

impl Drop for AdapterContextPin<'_> {
    fn drop(&mut self) {
        self.context.pin_depth.fetch_sub(1, Ordering::Relaxed);
        if let Some(mut egl) = self.egl.take() {
            egl.release();
        }
    }
}

/// Unbound: owned handle to the adapter's shared GL context so callers can pin it without holding
/// a `wgpu_core` HAL snatch guard across submissions.
#[derive(Clone, Debug)]
pub struct OwnedAdapterContext(Arc<super::AdapterShared>);

impl OwnedAdapterContext {
    #[track_caller]
    pub fn pin(&self) -> AdapterContextPin<'_> {
        self.0.context.pin()
    }
}

impl AdapterContext {
    /// Get's the [`glow::Context`] without waiting for a lock
    ///
    /// # Safety
    ///
    /// This should only be called when you have manually made sure that the current thread has made
    /// the EGL context current and that no other thread also has the EGL context current.
    /// Additionally, you must manually make the EGL context **not** current after you are done with
    /// it, so that future calls to `lock()` will not fail.
    ///
    /// > **Note:** Calling this function **will** still lock the [`glow::Context`] which adds an
    /// > extra safe-guard against accidental concurrent access to the context.
    pub unsafe fn get_without_egl_lock(&self) -> MappedReentrantMutexGuard<'_, glow::Context> {
        let guard = self
            .glow
            .try_lock_for(Duration::from_secs(CONTEXT_LOCK_TIMEOUT_SECS))
            .expect("Could not lock adapter context. This is most-likely a deadlock.");
        debug_assert_eq!(self.pin_depth.load(Ordering::Relaxed), 0);
        ReentrantMutexGuard::map(guard, |glow| &**glow)
    }

    /// Unbound: locks the [`glow::Context`] mutex without making the pbuffer EGL surface current,
    /// returning `None` if the context is currently pinned on this thread.
    pub unsafe fn try_get_without_egl_lock(
        &self,
    ) -> Option<MappedReentrantMutexGuard<'_, glow::Context>> {
        let guard = self
            .glow
            .try_lock_for(Duration::from_secs(CONTEXT_LOCK_TIMEOUT_SECS))
            .expect("Could not lock adapter context. This is most-likely a deadlock.");
        if self.pin_depth.load(Ordering::Relaxed) != 0 {
            return None;
        }
        Some(ReentrantMutexGuard::map(guard, |glow| &**glow))
    }

    /// Unbound: pins the EGL context current on the calling thread until the returned guard drops.
    #[track_caller]
    pub fn pin(&self) -> AdapterContextPin<'_> {
        let glow = self
            .glow
            .try_lock_for(Duration::from_secs(CONTEXT_LOCK_TIMEOUT_SECS))
            .expect("Could not lock adapter context. This is most-likely a deadlock.");
        let egl = if self.pin_depth.load(Ordering::Relaxed) == 0 {
            self.egl.as_ref().map(|egl| egl.lock_current())
        } else {
            None
        };
        // Increment only after `make_current()` succeeded so a failure cannot leave `pin_depth`
        // stuck non-zero.
        self.pin_depth.fetch_add(1, Ordering::Relaxed);
        AdapterContextPin {
            context: self,
            _glow: glow,
            egl,
        }
    }

    /// Obtain a lock to the EGL context and get handle to the [`glow::Context`] that can be used to
    /// do rendering.
    #[track_caller]
    pub fn lock<'a>(&'a self) -> AdapterContextLock<'a> {
        let glow = self
            .glow
            // Don't lock forever. If it takes longer than 1 second to get the lock we've got a
            // deadlock and should panic to show where we got stuck
            .try_lock_for(Duration::from_secs(CONTEXT_LOCK_TIMEOUT_SECS))
            .expect("Could not lock adapter context. This is most-likely a deadlock.");

        let egl = if self.pin_depth.load(Ordering::Relaxed) > 0 {
            None
        } else {
            self.egl.as_ref().map(|egl| egl.lock_current())
        };

        AdapterContextLock { glow, egl }
    }
}

#[derive(Debug)]
struct Inner {
    /// Note: the context contains a dummy pbuffer (1x1).
    /// Required for `eglMakeCurrent` on platforms that doesn't supports `EGL_KHR_surfaceless_context`.
    egl: EglContext,
    version: (i32, i32),
    supports_native_window: bool,
    config: khronos_egl::Config,
    /// Method by which the framebuffer should support srgb
    srgb_kind: SrgbFrameBufferKind,
}

#[cfg(send_sync)]
unsafe impl Send for Inner {}
#[cfg(send_sync)]
unsafe impl Sync for Inner {}

// Different calls to `eglGetPlatformDisplay` may return the same `Display`, making it a global
// state of all our `EglContext`s. This forces us to track the number of such context to prevent
// terminating the display if it's currently used by another `EglContext`.
static DISPLAYS_REFERENCE_COUNT: LazyLock<Mutex<HashMap<usize, usize>>> =
    LazyLock::new(Default::default);

fn initialize_display(
    egl: &EglInstance,
    display: khronos_egl::Display,
) -> Result<(i32, i32), khronos_egl::Error> {
    let mut guard = DISPLAYS_REFERENCE_COUNT.lock();
    *guard.entry(display.as_ptr() as usize).or_default() += 1;

    // We don't need to check the reference count here since according to the `eglInitialize`
    // documentation, initializing an already initialized EGL display connection has no effect
    // besides returning the version numbers.
    egl.initialize(display)
}

fn terminate_display(
    egl: &EglInstance,
    display: khronos_egl::Display,
) -> Result<(), khronos_egl::Error> {
    let key = &(display.as_ptr() as usize);
    let mut guard = DISPLAYS_REFERENCE_COUNT.lock();
    let count_ref = guard
        .get_mut(key)
        .expect("Attempted to decref a display before incref was called");

    if *count_ref > 1 {
        *count_ref -= 1;

        Ok(())
    } else {
        guard.remove(key);

        egl.terminate(display)
    }
}

fn instance_err<E: core::error::Error + Send + Sync + 'static>(
    message: impl Into<String>,
) -> impl FnOnce(E) -> crate::InstanceError {
    move |e| crate::InstanceError::with_source(message.into(), e)
}

impl Inner {
    fn create(
        flags: wgt::InstanceFlags,
        egl: Arc<EglInstance>,
        display: khronos_egl::Display,
        force_gles_minor_version: wgt::Gles3MinorVersion,
    ) -> Result<Self, crate::InstanceError> {
        let version = initialize_display(&egl, display)
            .map_err(instance_err("failed to initialize EGL display connection"))?;
        let vendor = egl
            .query_string(Some(display), khronos_egl::VENDOR)
            .map_err(instance_err("failed to query EGL vendor"))?;
        let display_extensions = egl
            .query_string(Some(display), khronos_egl::EXTENSIONS)
            .map_err(instance_err("failed to query EGL display extensions"))?
            .to_string_lossy();
        log::debug!("Display vendor {vendor:?}, version {version:?}",);
        log::debug!(
            "Display extensions: {:#?}",
            display_extensions.split_whitespace().collect::<Vec<_>>()
        );

        let srgb_kind = if version >= (1, 5) {
            log::debug!("\tEGL surface: +srgb");
            SrgbFrameBufferKind::Core
        } else if display_extensions.contains("EGL_KHR_gl_colorspace") {
            log::debug!("\tEGL surface: +srgb khr");
            SrgbFrameBufferKind::Khr
        } else {
            log::debug!("\tEGL surface: -srgb");
            SrgbFrameBufferKind::None
        };

        if log::max_level() >= log::LevelFilter::Trace {
            log::trace!("Configurations:");
            let config_count = egl
                .get_config_count(display)
                .map_err(instance_err("failed to get config count"))?;
            let mut configurations = Vec::with_capacity(config_count);
            egl.get_configs(display, &mut configurations)
                .map_err(instance_err("failed to get configs"))?;
            for &config in configurations.iter() {
                log::trace!("\tCONFORMANT=0x{:X?}, RENDERABLE=0x{:X?}, NATIVE_RENDERABLE=0x{:X?}, SURFACE_TYPE=0x{:X?}, ALPHA_SIZE={:?}",
                    egl.get_config_attrib(display, config, khronos_egl::CONFORMANT),
                    egl.get_config_attrib(display, config, khronos_egl::RENDERABLE_TYPE),
                    egl.get_config_attrib(display, config, khronos_egl::NATIVE_RENDERABLE),
                    egl.get_config_attrib(display, config, khronos_egl::SURFACE_TYPE),
                    egl.get_config_attrib(display, config, khronos_egl::ALPHA_SIZE),
                );
            }
        }

        let prefer_32bit = prefer_32bit_color_buffer();
        let (config, supports_native_window) =
            choose_config(&egl, display, srgb_kind, prefer_32bit)?;
        // 16-bit RGB565 and 24-bit RGB888 configs cannot preserve upstream's 8-bit RGBA sRGB
        // framebuffer invariant on Android/EGL drivers.
        let red_bits = egl
            .get_config_attrib(display, config, khronos_egl::RED_SIZE)
            .unwrap_or(0);
        let alpha_bits = egl
            .get_config_attrib(display, config, khronos_egl::ALPHA_SIZE)
            .unwrap_or(0);
        let srgb_kind = if red_bits < 8 || alpha_bits < 8 {
            SrgbFrameBufferKind::None
        } else {
            srgb_kind
        };

        let supports_opengl = if version >= (1, 4) {
            let client_apis = egl
                .query_string(Some(display), khronos_egl::CLIENT_APIS)
                .map_err(instance_err("failed to query EGL client APIs string"))?
                .to_string_lossy();
            client_apis
                .split(' ')
                .any(|client_api| client_api == "OpenGL")
        } else {
            false
        };

        let mut khr_context_flags = 0;
        let supports_khr_context = display_extensions.contains("EGL_KHR_create_context");

        let mut context_attributes = vec![];
        let mut gl_context_attributes = vec![];
        let mut gles_context_attributes = vec![];
        // Unbound: a 4.5 core context first (compute shaders, texture views), as Unity's OpenGL
        // Core device opens; 3.3 when the driver has no 4.5.
        let mut gl45_context_attributes = vec![
            khronos_egl::CONTEXT_MAJOR_VERSION,
            4,
            khronos_egl::CONTEXT_MINOR_VERSION,
            5,
        ];
        gl_context_attributes.push(khronos_egl::CONTEXT_MAJOR_VERSION);
        gl_context_attributes.push(3);
        gl_context_attributes.push(khronos_egl::CONTEXT_MINOR_VERSION);
        gl_context_attributes.push(3);
        if supports_opengl && force_gles_minor_version != wgt::Gles3MinorVersion::Automatic {
            log::warn!("Ignoring specified GLES minor version as OpenGL is used");
        }
        gles_context_attributes.push(khronos_egl::CONTEXT_MAJOR_VERSION);
        gles_context_attributes.push(3); // Request GLES 3.0 or higher
        if force_gles_minor_version != wgt::Gles3MinorVersion::Automatic {
            gles_context_attributes.push(khronos_egl::CONTEXT_MINOR_VERSION);
            gles_context_attributes.push(match force_gles_minor_version {
                wgt::Gles3MinorVersion::Automatic => unreachable!(),
                wgt::Gles3MinorVersion::Version0 => 0,
                wgt::Gles3MinorVersion::Version1 => 1,
                wgt::Gles3MinorVersion::Version2 => 2,
            });
        }
        if flags.contains(wgt::InstanceFlags::DEBUG) {
            if version >= (1, 5) {
                log::debug!("\tEGL context: +debug");
                context_attributes.push(khronos_egl::CONTEXT_OPENGL_DEBUG);
                context_attributes.push(khronos_egl::TRUE as _);
            } else if supports_khr_context {
                log::debug!("\tEGL context: +debug KHR");
                khr_context_flags |= EGL_CONTEXT_OPENGL_DEBUG_BIT_KHR;
            } else {
                log::debug!("\tEGL context: -debug");
            }
        }

        if khr_context_flags != 0 {
            context_attributes.push(EGL_CONTEXT_FLAGS_KHR);
            context_attributes.push(khr_context_flags);
        }

        gl_context_attributes.extend(&context_attributes);
        gl45_context_attributes.extend(&context_attributes);
        gles_context_attributes.extend(&context_attributes);

        let context = {
            #[derive(Copy, Clone)]
            enum Robustness {
                Core,
                Ext,
            }

            let robustness = if version >= (1, 5) {
                Some(Robustness::Core)
            } else if display_extensions.contains("EGL_EXT_create_context_robustness") {
                Some(Robustness::Ext)
            } else {
                None
            };

            let create_context = |api, base_attributes: &[khronos_egl::Int]| {
                egl.bind_api(api)?;

                let mut robustness = robustness;
                loop {
                    let robustness_attributes = match robustness {
                        Some(Robustness::Core) => {
                            vec![
                                khronos_egl::CONTEXT_OPENGL_ROBUST_ACCESS,
                                khronos_egl::TRUE as _,
                                khronos_egl::NONE,
                            ]
                        }
                        Some(Robustness::Ext) => {
                            vec![
                                EGL_CONTEXT_OPENGL_ROBUST_ACCESS_EXT,
                                khronos_egl::TRUE as _,
                                khronos_egl::NONE,
                            ]
                        }
                        None => vec![khronos_egl::NONE],
                    };

                    let mut context_attributes = base_attributes.to_vec();
                    context_attributes.extend(&robustness_attributes);

                    match egl.create_context(display, config, None, &context_attributes) {
                        Ok(context) => {
                            match robustness {
                                Some(Robustness::Core) => {
                                    log::debug!("\tEGL context: +robust access");
                                }
                                Some(Robustness::Ext) => {
                                    log::debug!("\tEGL context: +robust access EXT");
                                }
                                None => {
                                    log::debug!("\tEGL context: -robust access");
                                }
                            }
                            return Ok(context);
                        }

                        // Robust access context creation can fail with different error codes
                        // depending on the EGL path. Retry with a lower robustness level.
                        Err(
                            khronos_egl::Error::BadAttribute
                            | khronos_egl::Error::BadMatch
                            | khronos_egl::Error::BadConfig,
                        ) if robustness.is_some() => {
                            robustness = match robustness {
                                Some(Robustness::Core)
                                    if display_extensions
                                        .contains("EGL_EXT_create_context_robustness") =>
                                {
                                    Some(Robustness::Ext)
                                }
                                _ => None,
                            };
                            continue;
                        }

                        Err(e) => return Err(e),
                    }
                }
            };

            let result = if supports_opengl {
                create_context(khronos_egl::OPENGL_API, &gl45_context_attributes)
                    .or_else(|_| create_context(khronos_egl::OPENGL_API, &gl_context_attributes))
                    .or_else(|gl_error| {
                        log::debug!("Failed to create desktop OpenGL context: {gl_error}, falling back to OpenGL ES");
                        create_context(khronos_egl::OPENGL_ES_API, &gles_context_attributes)
                    },
                )
            } else {
                create_context(khronos_egl::OPENGL_ES_API, &gles_context_attributes)
            };

            result.map_err(|e| {
                crate::InstanceError::with_source(
                    String::from("unable to create OpenGL or GLES 3.x context"),
                    e,
                )
            })
        }?;

        // Testing if context can be binded without surface
        // and creating dummy pbuffer surface if not.
        let pbuffer = if version >= (1, 5)
            || display_extensions.contains("EGL_KHR_surfaceless_context")
            || cfg!(Emscripten)
        {
            log::debug!("\tEGL context: +surfaceless");
            None
        } else {
            let attributes = [
                khronos_egl::WIDTH,
                1,
                khronos_egl::HEIGHT,
                1,
                khronos_egl::NONE,
            ];
            egl.create_pbuffer_surface(display, config, &attributes)
                .map(Some)
                .map_err(|e| {
                    crate::InstanceError::with_source(
                        String::from("error in create_pbuffer_surface"),
                        e,
                    )
                })?
        };

        Ok(Self {
            egl: EglContext {
                instance: egl,
                display,
                raw: context,
                pbuffer,
                version,
            },
            version,
            supports_native_window,
            config,
            srgb_kind,
        })
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // ERROR: Since EglContext is erroneously Clone, these handles could be copied and
        // accidentally used elsewhere outside of Inner, despite us assuming ownership and
        // destroying the handles here.
        if let Err(e) = self
            .egl
            .instance
            .destroy_context(self.egl.display, self.egl.raw)
        {
            log::warn!("Error in destroy_context: {e:?}");
        }

        if let Err(e) = terminate_display(&self.egl.instance, self.egl.display) {
            log::warn!("Error in terminate: {e:?}");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum WindowKind {
    Wayland,
    X11,
    AngleX11,
    Unknown,
}

#[derive(Clone, Debug)]
struct WindowSystemInterface {
    kind: WindowKind,
}

#[derive(Debug)]
pub struct Instance {
    wsi: WindowSystemInterface,
    flags: wgt::InstanceFlags,
    options: wgt::GlBackendOptions,
    inner: Mutex<Inner>,
}

impl Instance {
    pub fn raw_display(&self) -> khronos_egl::Display {
        self.inner
            .try_lock()
            .expect("Could not lock instance. This is most-likely a deadlock.")
            .egl
            .display
    }

    /// Returns the version of the EGL display.
    pub fn egl_version(&self) -> (i32, i32) {
        self.inner
            .try_lock()
            .expect("Could not lock instance. This is most-likely a deadlock.")
            .version
    }

    pub fn egl_config(&self) -> khronos_egl::Config {
        self.inner
            .try_lock()
            .expect("Could not lock instance. This is most-likely a deadlock.")
            .config
    }

    /// Returns the `(red, green, blue, alpha)` channel bit depths of the selected EGL config.
    pub fn egl_color_bits(&self) -> (i32, i32, i32, i32) {
        let inner = self
            .inner
            .try_lock()
            .expect("Could not lock instance. This is most-likely a deadlock.");
        let egl = &inner.egl.instance;
        let display = inner.egl.display;
        let config = inner.config;
        (
            egl.get_config_attrib(display, config, khronos_egl::RED_SIZE)
                .unwrap_or(0),
            egl.get_config_attrib(display, config, khronos_egl::GREEN_SIZE)
                .unwrap_or(0),
            egl.get_config_attrib(display, config, khronos_egl::BLUE_SIZE)
                .unwrap_or(0),
            egl.get_config_attrib(display, config, khronos_egl::ALPHA_SIZE)
                .unwrap_or(0),
        )
    }
}

#[cfg(send_sync)]
static_assertions::assert_impl_all!(Instance: Send, Sync);

impl crate::Instance for Instance {
    type A = super::Api;

    unsafe fn init(desc: &crate::InstanceDescriptor<'_>) -> Result<Self, crate::InstanceError> {
        use raw_window_handle::RawDisplayHandle as Rdh;

        profiling::scope!("Init OpenGL (EGL) Backend");
        #[cfg(Emscripten)]
        let egl_result: Result<EglInstance, khronos_egl::Error> =
            Ok(khronos_egl::Instance::new(khronos_egl::Static));

        #[cfg(not(Emscripten))]
        let egl_result = if cfg!(windows) {
            unsafe {
                khronos_egl::DynamicInstance::<khronos_egl::EGL1_4>::load_required_from_filename(
                    "libEGL.dll",
                )
            }
        } else if cfg!(target_vendor = "apple") {
            unsafe {
                khronos_egl::DynamicInstance::<khronos_egl::EGL1_4>::load_required_from_filename(
                    "libEGL.dylib",
                )
            }
        } else {
            unsafe { khronos_egl::DynamicInstance::<khronos_egl::EGL1_4>::load_required() }
        };
        let egl = egl_result
            .map(Arc::new)
            .map_err(instance_err("unable to open libEGL"))?;

        let client_extensions = egl.query_string(None, khronos_egl::EXTENSIONS);

        let client_ext_str = match client_extensions {
            Ok(ext) => ext.to_string_lossy().into_owned(),
            Err(_) => String::new(),
        };
        log::debug!(
            "Client extensions: {:#?}",
            client_ext_str.split_whitespace().collect::<Vec<_>>()
        );

        #[cfg(not(Emscripten))]
        let egl1_5 = egl.upcast::<khronos_egl::EGL1_5>();

        #[cfg(Emscripten)]
        let egl1_5: Option<&Arc<EglInstance>> = Some(&egl);

        let (display, wsi_kind) = match (desc.display.map(|d| d.as_raw()), egl1_5) {
            (Some(Rdh::Wayland(wayland_display_handle)), Some(egl))
                if client_ext_str.contains("EGL_EXT_platform_wayland") =>
            {
                log::debug!("Using Wayland platform");
                let display_attributes = [khronos_egl::ATTRIB_NONE];
                let display = unsafe {
                    egl.get_platform_display(
                        EGL_PLATFORM_WAYLAND_KHR,
                        wayland_display_handle.display.as_ptr(),
                        &display_attributes,
                    )
                }
                .map_err(instance_err("failed to get Wayland display"))?;
                (display, WindowKind::Wayland)
            }
            (Some(Rdh::Xlib(xlib_display_handle)), Some(egl))
                if client_ext_str.contains("EGL_EXT_platform_x11") =>
            {
                log::debug!("Using X11 platform");
                let display_attributes = [khronos_egl::ATTRIB_NONE];
                let display = unsafe {
                    egl.get_platform_display(
                        EGL_PLATFORM_X11_KHR,
                        xlib_display_handle
                            .display
                            .map_or(khronos_egl::DEFAULT_DISPLAY, ptr::NonNull::as_ptr),
                        &display_attributes,
                    )
                }
                .map_err(instance_err("failed to get X11 display"))?;
                (display, WindowKind::X11)
            }
            (Some(Rdh::Xlib(xlib_display_handle)), Some(egl))
                if client_ext_str.contains("EGL_ANGLE_platform_angle") =>
            {
                log::debug!("Using Angle platform with X11");
                let display_attributes = [
                    EGL_PLATFORM_ANGLE_NATIVE_PLATFORM_TYPE_ANGLE as khronos_egl::Attrib,
                    EGL_PLATFORM_X11_KHR as khronos_egl::Attrib,
                    EGL_PLATFORM_ANGLE_DEBUG_LAYERS_ENABLED as khronos_egl::Attrib,
                    usize::from(desc.flags.contains(wgt::InstanceFlags::VALIDATION)),
                    khronos_egl::ATTRIB_NONE,
                ];
                let display = unsafe {
                    egl.get_platform_display(
                        EGL_PLATFORM_ANGLE_ANGLE,
                        xlib_display_handle
                            .display
                            .map_or(khronos_egl::DEFAULT_DISPLAY, ptr::NonNull::as_ptr),
                        &display_attributes,
                    )
                }
                .map_err(instance_err("failed to get Angle display"))?;
                (display, WindowKind::AngleX11)
            }
            (Some(Rdh::Xcb(xcb_display_handle)), Some(egl))
                if client_ext_str.contains("EGL_EXT_platform_xcb") =>
            {
                log::debug!("Using XCB platform");
                let display_attributes = [
                    EGL_PLATFORM_XCB_SCREEN_EXT as khronos_egl::Attrib,
                    xcb_display_handle.screen as khronos_egl::Attrib,
                    khronos_egl::ATTRIB_NONE,
                ];
                let display = unsafe {
                    egl.get_platform_display(
                        EGL_PLATFORM_XCB_EXT,
                        xcb_display_handle
                            .connection
                            .map_or(khronos_egl::DEFAULT_DISPLAY, ptr::NonNull::as_ptr),
                        &display_attributes,
                    )
                }
                .map_err(instance_err("failed to get XCB display"))?;
                (display, WindowKind::X11)
            }
            // Unbound: without a display handle, the X11 display of `$DISPLAY` where there is
            // one (its windows are presented to whichever connection made them), so that a
            // device made before its window can present to it; else surfaceless, as before.
            (None, Some(egl))
                if client_ext_str.contains("EGL_EXT_platform_x11")
                    && std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()) =>
            {
                log::debug!("Using X11 platform of $DISPLAY");
                let display = unsafe {
                    egl.get_platform_display(
                        EGL_PLATFORM_X11_KHR,
                        khronos_egl::DEFAULT_DISPLAY,
                        &[khronos_egl::ATTRIB_NONE],
                    )
                }
                .map_err(instance_err("failed to get X11 display"))?;
                (display, WindowKind::X11)
            }
            x if client_ext_str.contains("EGL_MESA_platform_surfaceless") => {
                log::debug!(
                    "No (or unknown) windowing system ({x:?}) present. Using surfaceless platform"
                );
                #[allow(
                    clippy::unnecessary_literal_unwrap,
                    reason = "this is only a literal on Emscripten"
                )]
                // TODO: This extension is also supported on EGL 1.4 with EGL_EXT_platform_base: https://registry.khronos.org/EGL/extensions/MESA/EGL_MESA_platform_surfaceless.txt
                let egl = egl1_5.expect("Failed to get EGL 1.5 for surfaceless");
                let display = unsafe {
                    egl.get_platform_display(
                        EGL_PLATFORM_SURFACELESS_MESA,
                        khronos_egl::DEFAULT_DISPLAY,
                        &[khronos_egl::ATTRIB_NONE],
                    )
                }
                .map_err(instance_err("failed to get MESA surfaceless display"))?;
                (display, WindowKind::Unknown)
            }
            x => {
                log::debug!(
                    "No (or unknown) windowing system {x:?} and EGL_MESA_platform_surfaceless not available. Using default platform"
                );
                let display =
                    unsafe { egl.get_display(khronos_egl::DEFAULT_DISPLAY) }.ok_or_else(|| {
                        crate::InstanceError::new("Failed to get default display".into())
                    })?;
                (display, WindowKind::Unknown)
            }
        };

        if desc.flags.contains(wgt::InstanceFlags::VALIDATION)
            && client_ext_str.contains("EGL_KHR_debug")
        {
            log::debug!("Enabling EGL debug output");
            let function: EglDebugMessageControlFun = {
                let addr = egl
                    .get_proc_address("eglDebugMessageControlKHR")
                    .ok_or_else(|| {
                        crate::InstanceError::new(
                            "failed to get `eglDebugMessageControlKHR` proc address".into(),
                        )
                    })?;
                unsafe { core::mem::transmute(addr) }
            };
            let attributes = [
                EGL_DEBUG_MSG_CRITICAL_KHR as khronos_egl::Attrib,
                1,
                EGL_DEBUG_MSG_ERROR_KHR as khronos_egl::Attrib,
                1,
                EGL_DEBUG_MSG_WARN_KHR as khronos_egl::Attrib,
                1,
                EGL_DEBUG_MSG_INFO_KHR as khronos_egl::Attrib,
                1,
                khronos_egl::ATTRIB_NONE,
            ];
            unsafe { (function)(Some(egl_debug_proc), attributes.as_ptr()) };
        }

        let inner = Inner::create(
            desc.flags,
            egl,
            display,
            desc.backend_options.gl.gles_minor_version,
        )?;

        Ok(Instance {
            wsi: WindowSystemInterface { kind: wsi_kind },
            flags: desc.flags,
            options: desc.backend_options.gl.clone(),
            inner: Mutex::new(inner),
        })
    }

    unsafe fn create_surface(
        &self,
        display_handle: raw_window_handle::RawDisplayHandle,
        window_handle: raw_window_handle::RawWindowHandle,
    ) -> Result<Surface, crate::InstanceError> {
        use raw_window_handle::RawWindowHandle as Rwh;

        let inner = self.inner.lock();

        match (window_handle, display_handle) {
            (Rwh::Xlib(_), _) => {}
            (Rwh::Xcb(_), _) => {}
            (Rwh::Win32(_), _) => {}
            (Rwh::AppKit(_), _) => {}
            (Rwh::OhosNdk(_), _) => {}
            #[cfg(target_os = "android")]
            (Rwh::AndroidNdk(handle), _) => {
                let format = inner
                    .egl
                    .instance
                    .get_config_attrib(
                        inner.egl.display,
                        inner.config,
                        khronos_egl::NATIVE_VISUAL_ID,
                    )
                    .map_err(instance_err("failed to get config NATIVE_VISUAL_ID"))?;

                let ret = unsafe {
                    ndk_sys::ANativeWindow_setBuffersGeometry(
                        handle
                            .a_native_window
                            .as_ptr()
                            .cast::<ndk_sys::ANativeWindow>(),
                        0,
                        0,
                        format,
                    )
                };

                if ret != 0 {
                    return Err(crate::InstanceError::new(format!(
                        "error {ret} returned from ANativeWindow_setBuffersGeometry",
                    )));
                }
            }
            (Rwh::Wayland(_), _) => {}
            #[cfg(Emscripten)]
            (Rwh::Web(_), _) => {}
            other => {
                return Err(crate::InstanceError::new(format!(
                    "unsupported window: {other:?}"
                )));
            }
        };

        inner.egl.unmake_current();

        let alpha_bits = inner
            .egl
            .instance
            .get_config_attrib(inner.egl.display, inner.config, khronos_egl::ALPHA_SIZE)
            .unwrap_or(0);

        Ok(Surface {
            egl: inner.egl.clone(),
            wsi: self.wsi.clone(),
            config: inner.config,
            presentable: inner.supports_native_window,
            raw_window_handle: window_handle,
            swapchain: RwLock::new(None),
            srgb_kind: inner.srgb_kind,
            alpha_bits,
            present_finish: AtomicU8::new(if cfg!(target_os = "android") { 1 } else { 0 }),
        })
    }

    unsafe fn enumerate_adapters(
        &self,
        _surface_hint: Option<&Surface>,
    ) -> Vec<crate::ExposedAdapter<super::Api>> {
        let inner = self.inner.lock();
        inner.egl.make_current();

        let mut gl = unsafe {
            glow::Context::from_loader_function(|name| {
                inner
                    .egl
                    .instance
                    .get_proc_address(name)
                    .map_or(ptr::null(), |p| p as *const _)
            })
        };

        // In contrast to OpenGL ES, OpenGL requires explicitly enabling sRGB conversions,
        // as otherwise the user has to do the sRGB conversion.
        if !matches!(inner.srgb_kind, SrgbFrameBufferKind::None) {
            unsafe { gl.enable(glow::FRAMEBUFFER_SRGB) };
        }

        // Unbound: desktop OpenGL filters a cube map across the edges of its faces only when
        // asked to (OpenGL ES and the other backends always do).
        if !gl.version().is_embedded {
            unsafe { gl.enable(glow::TEXTURE_CUBE_MAP_SEAMLESS) };
        }

        if self.flags.contains(wgt::InstanceFlags::DEBUG) && gl.supports_debug() {
            log::debug!("Max label length: {}", unsafe {
                gl.get_parameter_i32(glow::MAX_LABEL_LENGTH)
            });
        }

        if self.flags.contains(wgt::InstanceFlags::VALIDATION) && gl.supports_debug() {
            log::debug!("Enabling GLES debug output");
            unsafe { gl.enable(glow::DEBUG_OUTPUT) };
            unsafe { gl.debug_message_callback(super::gl_debug_message_callback) };
        }

        // Wrap in ManuallyDrop to make it easier to "current" the GL context before dropping this
        // GLOW context, which could also happen if a panic occurs after we uncurrent the context
        // below but before AdapterContext is constructed.
        let gl = ManuallyDrop::new(gl);
        inner.egl.unmake_current();

        unsafe {
            super::Adapter::expose(
                AdapterContext {
                    glow: ReentrantMutex::new(gl),
                    pin_depth: AtomicUsize::new(0),
                    // ERROR: Copying owned reference handles here, be careful to not drop them!
                    egl: Some(inner.egl.clone()),
                },
                self.options.clone(),
            )
        }
        .into_iter()
        .collect()
    }
}

impl super::Adapter {
    /// Creates a new external adapter using the specified loader function.
    ///
    /// # Safety
    ///
    /// - The underlying OpenGL ES context must be current.
    /// - The underlying OpenGL ES context must be current when interfacing with any objects returned by
    ///   wgpu-hal from this adapter.
    /// - The underlying OpenGL ES context must be current when dropping this adapter and when
    ///   dropping any objects returned from this adapter.
    pub unsafe fn new_external(
        fun: impl FnMut(&str) -> *const ffi::c_void,
        options: wgt::GlBackendOptions,
    ) -> Option<crate::ExposedAdapter<super::Api>> {
        let context = unsafe { glow::Context::from_loader_function(fun) };
        unsafe {
            Self::expose(
                AdapterContext {
                    glow: ReentrantMutex::new(ManuallyDrop::new(context)),
                    pin_depth: AtomicUsize::new(0),
                    egl: None,
                },
                options,
            )
        }
    }

    pub fn adapter_context(&self) -> &AdapterContext {
        &self.shared.context
    }
}

impl super::Device {
    /// Returns the underlying EGL context.
    pub fn context(&self) -> &AdapterContext {
        &self.shared.context
    }

    /// Unbound: returns an owned handle to the underlying EGL context for scoped pinning.
    pub fn owned_context(&self) -> OwnedAdapterContext {
        OwnedAdapterContext(Arc::clone(&self.shared))
    }

    /// Unbound: invalidates GL shadow state mutated by direct-present (`present_texture_raw`).
    pub fn on_present(&self) {
        self.shared.on_present();
    }
}

#[derive(Debug)]
pub struct Swapchain {
    surface: khronos_egl::Surface,
    wl_window: Option<*mut wayland_sys::egl::wl_egl_window>,
    framebuffer: glow::Framebuffer,
    renderbuffer: glow::Renderbuffer,
    /// Unbound: read FBO used by `Surface::present_texture` to blit a rendered `TEXTURE_2D`
    /// directly to the window's default framebuffer without an intermediate shader blit pass.
    present_fbo: glow::Framebuffer,
    /// Extent because the window lies
    extent: wgt::Extent3d,
    format: wgt::TextureFormat,
    format_desc: super::TextureFormatDesc,
    #[allow(unused)]
    sample_type: wgt::TextureSampleType,
    /// Unbound: whether the underlying `EGLSurface` was created with `EGL_GL_COLORSPACE_SRGB`.
    surface_is_srgb: bool,
    /// Unbound: desired `eglSwapInterval` (`0` for uncapped/immediate, `1` for VSync).
    swap_interval: i32,
    /// Unbound: last `eglSwapInterval` applied on this surface (`-1` = not yet applied).
    swap_interval_applied: core::sync::atomic::AtomicI32,
}

#[derive(Debug)]
pub struct Surface {
    egl: EglContext,
    wsi: WindowSystemInterface,
    config: khronos_egl::Config,
    pub(super) presentable: bool,
    raw_window_handle: raw_window_handle::RawWindowHandle,
    swapchain: RwLock<Option<Swapchain>>,
    srgb_kind: SrgbFrameBufferKind,
    alpha_bits: i32,
    /// Unbound: cached decision for the desktop NVIDIA multi-threaded present wait
    /// (`0` = unknown, `1` = skip `glFinish`, `2` = call `glFinish`).
    present_finish: AtomicU8,
}

unsafe impl Send for Surface {}
unsafe impl Sync for Surface {}

/// Unbound: returns whether `Surface::present` should wait with `glFinish()` before
/// `eglSwapBuffers`. Only desktop non-Android NVIDIA drivers exhibited the multi-threaded
/// render-texture corruption race (`tests/projects/lod`, NVIDIA 580); on Android and non-NVIDIA
/// GL/GLES drivers `glFinish()` synchronously drains the GPU pipeline every frame.
pub fn needs_present_finish_for_vendor(is_android: bool, vendor: &str) -> bool {
    if is_android {
        return false;
    }
    vendor
        .as_bytes()
        .windows(6)
        .any(|w| w.eq_ignore_ascii_case(b"nvidia"))
}

/// Unbound: returns the `eglSwapInterval` value for a requested `wgpu` present mode (`0` for
/// uncapped modes such as `Immediate`/`AutoNoVsync`/`Mailbox`, `1` for VSync modes).
pub fn egl_swap_interval_for_present_mode(mode: wgt::PresentMode) -> i32 {
    match mode {
        wgt::PresentMode::Immediate | wgt::PresentMode::AutoNoVsync | wgt::PresentMode::Mailbox => {
            0
        }
        wgt::PresentMode::Fifo | wgt::PresentMode::FifoRelaxed | wgt::PresentMode::AutoVsync => 1,
    }
}

/// Unbound: returns whether `glBlitFramebuffer` from a single-sampled `TEXTURE_2D` of `src_format`
/// into an EGL window swapchain of `dst_format` preserves the exact encoded display bytes without
/// unwanted sRGB conversion.
pub fn direct_present_srgb_compatible(
    is_embedded: bool,
    src_format: wgt::TextureFormat,
    dst_format: wgt::TextureFormat,
    dst_has_srgb_framebuffer: bool,
) -> bool {
    if !matches!(
        src_format,
        wgt::TextureFormat::Rgba8Unorm
            | wgt::TextureFormat::Rgba8UnormSrgb
            | wgt::TextureFormat::Bgra8Unorm
            | wgt::TextureFormat::Bgra8UnormSrgb
    ) {
        return false;
    }
    let dst_is_srgb = dst_format.is_srgb() && dst_has_srgb_framebuffer;
    let src_is_srgb = src_format.is_srgb();
    if is_embedded {
        // GLES 3.0 core has no `GL_FRAMEBUFFER_SRGB` disable toggle, so `glBlitFramebuffer`
        // converts whenever source and destination sRGB-ness differ. Require an exact match.
        src_is_srgb == dst_is_srgb
    } else {
        // Desktop GL disables `GL_FRAMEBUFFER_SRGB` around the blit; require matching sRGB-ness
        // or a non-sRGB source so linear filtering never triggers an unwanted sRGB decode.
        src_is_srgb == dst_is_srgb || (!src_is_srgb && dst_has_srgb_framebuffer)
    }
}

pub fn supports_invalidate_framebuffer(version: &glow::Version) -> bool {
    if version.is_embedded {
        version.major >= 3
    } else {
        version.major > 4 || (version.major == 4 && version.minor >= 3)
    }
}

impl Surface {
    fn needs_present_finish(&self, gl: &glow::Context) -> bool {
        let cached = self.present_finish.load(Ordering::Relaxed);
        if cached != 0 {
            return cached == 2;
        }
        let vendor = unsafe { gl.get_parameter_string(glow::VENDOR) };
        let needed = needs_present_finish_for_vendor(cfg!(target_os = "android"), &vendor);
        self.present_finish
            .store(if needed { 2 } else { 1 }, Ordering::Relaxed);
        needed
    }

    /// Unbound: blits a single-sampled `TEXTURE_2D` directly onto the window's default
    /// framebuffer and swaps buffers in a single `eglMakeCurrent(surface)` scope, bypassing the
    /// intermediate swapchain renderbuffer, shader blit pass, and extra `pbuffer` context switch.
    ///
    /// Calls `before_swap` right after detaching `raw_tex` (and optional `glFinish`) and right
    /// before `eglSwapBuffers`, so callers can release `wgpu-core` resource locks before a
    /// potentially VSync-blocking swap.
    ///
    /// Returns `Ok(true)` if the frame was presented directly, or `Ok(false)` when the caller
    /// should fall back to the shader present pass (e.g., unsupported texture kind, sRGB mismatch
    /// on GLES 3.0, or an already-pinned EGL context on this thread).
    pub unsafe fn present_texture_raw(
        &self,
        raw_tex: glow::Texture,
        tex_format: wgt::TextureFormat,
        src_size: (u32, u32),
        flip_y: bool,
        context: &AdapterContext,
        before_swap: impl FnOnce(),
    ) -> Result<bool, crate::SurfaceError> {
        let (src_w, src_h) = src_size;
        if src_w == 0 || src_h == 0 {
            return Ok(false);
        }
        let Some(gl) = (unsafe { context.try_get_without_egl_lock() }) else {
            return Ok(false);
        };
        let swapchain = self.swapchain.read();
        let sc = swapchain.as_ref().ok_or(crate::SurfaceError::Other(
            "Surface has no swap-chain configured",
        ))?;
        let dst_w = sc.extent.width;
        let dst_h = sc.extent.height;
        if dst_w == 0 || dst_h == 0 {
            return Ok(false);
        }
        if !direct_present_srgb_compatible(
            gl.version().is_embedded,
            tex_format,
            sc.format,
            sc.surface_is_srgb,
        ) {
            return Ok(false);
        }

        self.egl
            .instance
            .make_current(
                self.egl.display,
                Some(sc.surface),
                Some(sc.surface),
                Some(self.egl.raw),
            )
            .map_err(|e| {
                log::error!("make_current(surface) failed: {e}");
                crate::SurfaceError::Lost
            })?;

        if sc.swap_interval_applied.load(Ordering::Relaxed) != sc.swap_interval {
            if let Err(e) = self
                .egl
                .instance
                .swap_interval(self.egl.display, sc.swap_interval)
            {
                log::debug!("eglSwapInterval({}) failed: {e}", sc.swap_interval);
            }
            sc.swap_interval_applied
                .store(sc.swap_interval, Ordering::Relaxed);
        }

        struct UnmakeCurrent<'a>(&'a EglContext);
        impl Drop for UnmakeCurrent<'_> {
            fn drop(&mut self) {
                if let Err(e) = self
                    .0
                    .instance
                    .make_current(self.0.display, None, None, None)
                {
                    log::error!("make_current(null) failed: {e}");
                }
            }
        }
        let unmake = UnmakeCurrent(&self.egl);

        unsafe { gl.disable(glow::SCISSOR_TEST) };
        unsafe { gl.color_mask(true, true, true, true) };
        unsafe { gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None) };
        unsafe { gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(sc.present_fbo)) };
        unsafe {
            gl.framebuffer_texture_2d(
                glow::READ_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(raw_tex),
                0,
            )
        };

        if !gl.version().is_embedded && !matches!(self.srgb_kind, SrgbFrameBufferKind::None) {
            unsafe { gl.disable(glow::FRAMEBUFFER_SRGB) };
        }

        let (src_y0, src_y1) = if flip_y {
            (src_h as i32, 0)
        } else {
            (0, src_h as i32)
        };
        let filter = if src_w == dst_w && src_h == dst_h {
            glow::NEAREST
        } else {
            glow::LINEAR
        };
        unsafe {
            gl.blit_framebuffer(
                0,
                src_y0,
                src_w as i32,
                src_y1,
                0,
                0,
                dst_w as i32,
                dst_h as i32,
                glow::COLOR_BUFFER_BIT,
                filter,
            )
        };

        // Match `blit.wgsl` (`vec4(rgb, 1.0)`) on window configs with an alpha channel so
        // transparent clear/draw alpha never makes the OS window translucent.
        if self.alpha_bits > 0 {
            unsafe {
                gl.color_mask(false, false, false, true);
                gl.clear_color(0.0, 0.0, 0.0, 1.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
                gl.color_mask(true, true, true, true);
            }
        }

        if !gl.version().is_embedded && !matches!(self.srgb_kind, SrgbFrameBufferKind::None) {
            unsafe { gl.enable(glow::FRAMEBUFFER_SRGB) };
        }

        unsafe {
            gl.framebuffer_texture_2d(
                glow::READ_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                None,
                0,
            )
        };
        unsafe { gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None) };

        if self.needs_present_finish(&gl) {
            unsafe { gl.finish() };
        }

        before_swap();

        self.egl
            .instance
            .swap_buffers(self.egl.display, sc.surface)
            .map_err(|e| {
                log::error!("swap_buffers failed: {e}");
                crate::SurfaceError::Lost
            })?;

        core::mem::forget(unmake);
        self.egl
            .instance
            .make_current(self.egl.display, None, None, None)
            .map_err(|e| {
                log::error!("make_current(null) failed: {e}");
                crate::SurfaceError::Lost
            })?;

        Ok(true)
    }

    pub(super) unsafe fn present(
        &self,
        _suf_texture: super::Texture,
        context: &AdapterContext,
    ) -> Result<(), crate::SurfaceError> {
        let gl = unsafe { context.get_without_egl_lock() };
        let swapchain = self.swapchain.read();
        let sc = swapchain.as_ref().ok_or(crate::SurfaceError::Other(
            "Surface has no swap-chain configured",
        ))?;

        self.egl
            .instance
            .make_current(
                self.egl.display,
                Some(sc.surface),
                Some(sc.surface),
                Some(self.egl.raw),
            )
            .map_err(|e| {
                log::error!("make_current(surface) failed: {e}");
                crate::SurfaceError::Lost
            })?;

        if sc.swap_interval_applied.load(Ordering::Relaxed) != sc.swap_interval {
            if let Err(e) = self
                .egl
                .instance
                .swap_interval(self.egl.display, sc.swap_interval)
            {
                log::debug!("eglSwapInterval({}) failed: {e}", sc.swap_interval);
            }
            sc.swap_interval_applied
                .store(sc.swap_interval, Ordering::Relaxed);
        }

        unsafe { gl.disable(glow::SCISSOR_TEST) };
        unsafe { gl.color_mask(true, true, true, true) };

        unsafe { gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None) };
        unsafe { gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(sc.framebuffer)) };

        if !matches!(self.srgb_kind, SrgbFrameBufferKind::None) {
            // Disable sRGB conversions for `glBlitFramebuffer` as behavior does diverge between
            // drivers and formats otherwise and we want to ensure no sRGB conversions happen.
            unsafe { gl.disable(glow::FRAMEBUFFER_SRGB) };
        }

        // Note the Y-flipping here. GL's presentation is not flipped,
        // but main rendering is. Therefore, we Y-flip the output positions
        // in the shader, and also this blit.
        unsafe {
            gl.blit_framebuffer(
                0,
                sc.extent.height as i32,
                sc.extent.width as i32,
                0,
                0,
                0,
                sc.extent.width as i32,
                sc.extent.height as i32,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            )
        };

        // Unbound: `sc.renderbuffer` is never read again after presentation; invalidating it lets
        // mobile tile-based GPUs skip storing it back to DRAM.
        if supports_invalidate_framebuffer(gl.version()) {
            unsafe {
                gl.invalidate_framebuffer(glow::READ_FRAMEBUFFER, &[glow::COLOR_ATTACHMENT0])
            };
        }

        if !matches!(self.srgb_kind, SrgbFrameBufferKind::None) {
            unsafe { gl.enable(glow::FRAMEBUFFER_SRGB) };
        }

        unsafe { gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None) };
        // Unbound: the presenting thread lets the window's copy finish before it gives the
        // context up on desktop NVIDIA drivers where another thread making the same context
        // current could corrupt render-texture reads (NVIDIA 580, tests/projects/lod). Skipped on
        // Android and non-NVIDIA GL/GLES drivers where `glFinish()` drains the pipeline every frame.
        if self.needs_present_finish(&gl) {
            unsafe { gl.finish() };
        }

        self.egl
            .instance
            .swap_buffers(self.egl.display, sc.surface)
            .map_err(|e| {
                log::error!("swap_buffers failed: {e}");
                crate::SurfaceError::Lost
                // TODO: should we unset the current context here?
            })?;
        self.egl
            .instance
            .make_current(self.egl.display, None, None, None)
            .map_err(|e| {
                log::error!("make_current(null) failed: {e}");
                crate::SurfaceError::Lost
            })?;

        Ok(())
    }

    unsafe fn unconfigure_impl(
        &self,
        device: &super::Device,
    ) -> Option<(
        khronos_egl::Surface,
        Option<*mut wayland_sys::egl::wl_egl_window>,
        bool,
    )> {
        let gl = &device.shared.context.lock();
        match self.swapchain.write().take() {
            Some(sc) => {
                unsafe { gl.delete_renderbuffer(sc.renderbuffer) };
                unsafe { gl.delete_framebuffer(sc.framebuffer) };
                unsafe { gl.delete_framebuffer(sc.present_fbo) };
                Some((sc.surface, sc.wl_window, sc.surface_is_srgb))
            }
            None => None,
        }
    }

    pub fn supports_srgb(&self) -> bool {
        match self.srgb_kind {
            SrgbFrameBufferKind::None => false,
            _ => true,
        }
    }
}

impl crate::Surface for Surface {
    type A = super::Api;

    unsafe fn configure(
        &self,
        device: &super::Device,
        config: &crate::SurfaceConfiguration,
    ) -> Result<(), crate::SurfaceError> {
        use raw_window_handle::RawWindowHandle as Rwh;

        let want_srgb =
            config.format.is_srgb() && !matches!(self.srgb_kind, SrgbFrameBufferKind::None);
        let reusable_surface = match unsafe { self.unconfigure_impl(device) } {
            Some((sc, wl_window, old_is_srgb)) if old_is_srgb == want_srgb => {
                if let Some(window) = wl_window {
                    wayland_sys::ffi_dispatch!(
                        wayland_sys::egl::wayland_egl_handle(),
                        wl_egl_window_resize,
                        window,
                        config.extent.width as i32,
                        config.extent.height as i32,
                        0,
                        0,
                    );
                }
                Some((sc, wl_window))
            }
            Some((sc, wl_window, _old_is_srgb)) => {
                // Unbound: `EGL_GL_COLORSPACE` is fixed at `eglCreateWindowSurface` time, so
                // switching between Gamma (`Rgba8Unorm`) and Linear (`Rgba8UnormSrgb`) must
                // destroy and recreate the `EGLSurface`.
                let _ = self.egl.instance.destroy_surface(self.egl.display, sc);
                if let Some(window) = wl_window {
                    wayland_sys::ffi_dispatch!(
                        wayland_sys::egl::wayland_egl_handle(),
                        wl_egl_window_destroy,
                        window,
                    );
                }
                None
            }
            None => None,
        };

        let (surface, wl_window) = match reusable_surface {
            Some((sc, wl_window)) => (sc, wl_window),
            None => {
                let mut wl_window = None;
                let (mut temp_xlib_handle, mut temp_xcb_handle);
                let native_window_ptr = match (self.wsi.kind, self.raw_window_handle) {
                    (WindowKind::Unknown | WindowKind::X11, Rwh::Xlib(handle)) => {
                        temp_xlib_handle = handle.window;
                        ptr::from_mut(&mut temp_xlib_handle).cast::<ffi::c_void>()
                    }
                    (WindowKind::AngleX11, Rwh::Xlib(handle)) => handle.window as *mut ffi::c_void,
                    (WindowKind::Unknown | WindowKind::X11, Rwh::Xcb(handle)) => {
                        temp_xcb_handle = handle.window;
                        ptr::from_mut(&mut temp_xcb_handle).cast::<ffi::c_void>()
                    }
                    (WindowKind::AngleX11, Rwh::Xcb(handle)) => {
                        handle.window.get() as *mut ffi::c_void
                    }
                    (WindowKind::Unknown, Rwh::AndroidNdk(handle)) => {
                        handle.a_native_window.as_ptr()
                    }
                    (WindowKind::Unknown, Rwh::OhosNdk(handle)) => handle.native_window.as_ptr(),
                    #[cfg(unix)]
                    (WindowKind::Wayland, Rwh::Wayland(handle)) => {
                        let window = wayland_sys::ffi_dispatch!(
                            wayland_sys::egl::wayland_egl_handle(),
                            wl_egl_window_create,
                            handle.surface.as_ptr().cast(),
                            config.extent.width as i32,
                            config.extent.height as i32,
                        );
                        wl_window = Some(window);
                        window.cast()
                    }
                    #[cfg(Emscripten)]
                    (WindowKind::Unknown, Rwh::Web(handle)) => handle.id as *mut ffi::c_void,
                    (WindowKind::Unknown, Rwh::Win32(handle)) => {
                        handle.hwnd.get() as *mut ffi::c_void
                    }
                    (WindowKind::Unknown, Rwh::AppKit(handle)) => {
                        #[cfg(not(target_os = "macos"))]
                        let window_ptr = handle.ns_view.as_ptr();
                        #[cfg(target_os = "macos")]
                        let window_ptr = {
                            use objc2::msg_send;
                            use objc2::runtime::AnyObject;
                            // ns_view always have a layer and don't need to verify that it exists.
                            let layer: *mut AnyObject =
                                msg_send![handle.ns_view.as_ptr().cast::<AnyObject>(), layer];
                            layer.cast::<ffi::c_void>()
                        };
                        window_ptr
                    }
                    _ => {
                        log::warn!(
                            "Initialized platform {:?} doesn't work with window {:?}",
                            self.wsi.kind,
                            self.raw_window_handle
                        );
                        return Err(crate::SurfaceError::Other("incompatible window kind"));
                    }
                };

                let mut attributes = vec![
                    khronos_egl::RENDER_BUFFER,
                    // We don't want any of the buffering done by the driver, because we
                    // manage a swapchain on our side.
                    // Some drivers just fail on surface creation seeing `EGL_SINGLE_BUFFER`.
                    if cfg!(any(
                        target_os = "android",
                        target_os = "macos",
                        target_env = "ohos"
                    )) || cfg!(windows)
                        || self.wsi.kind == WindowKind::AngleX11
                    {
                        khronos_egl::BACK_BUFFER
                    } else {
                        khronos_egl::SINGLE_BUFFER
                    },
                ];
                if config.format.is_srgb() {
                    match self.srgb_kind {
                        SrgbFrameBufferKind::None => {}
                        SrgbFrameBufferKind::Core => {
                            attributes.push(khronos_egl::GL_COLORSPACE);
                            attributes.push(khronos_egl::GL_COLORSPACE_SRGB);
                        }
                        SrgbFrameBufferKind::Khr => {
                            attributes.push(EGL_GL_COLORSPACE_KHR as i32);
                            attributes.push(EGL_GL_COLORSPACE_SRGB_KHR as i32);
                        }
                    }
                }
                attributes.push(khronos_egl::ATTRIB_NONE as i32);

                #[cfg(not(Emscripten))]
                let egl1_5 = self.egl.instance.upcast::<khronos_egl::EGL1_5>();

                #[cfg(Emscripten)]
                let egl1_5: Option<&Arc<EglInstance>> = Some(&self.egl.instance);

                // Careful, we can still be in 1.4 version even if `upcast` succeeds
                let raw_result = match egl1_5 {
                    Some(egl) if self.wsi.kind != WindowKind::Unknown => {
                        let attributes_usize = attributes
                            .into_iter()
                            .map(|v| v as usize)
                            .collect::<Vec<_>>();
                        unsafe {
                            egl.create_platform_window_surface(
                                self.egl.display,
                                self.config,
                                native_window_ptr,
                                &attributes_usize,
                            )
                        }
                    }
                    _ => unsafe {
                        self.egl.instance.create_window_surface(
                            self.egl.display,
                            self.config,
                            native_window_ptr,
                            Some(&attributes),
                        )
                    },
                };

                match raw_result {
                    Ok(raw) => (raw, wl_window),
                    Err(e) => {
                        log::warn!("Error in create_window_surface: {e:?}");
                        return Err(crate::SurfaceError::Lost);
                    }
                }
            }
        };

        let format_desc = device.shared.describe_texture_format(config.format);
        let gl = &device.shared.context.lock();
        let renderbuffer = unsafe { gl.create_renderbuffer() }.map_err(|error| {
            log::error!("Internal swapchain renderbuffer creation failed: {error}");
            crate::DeviceError::OutOfMemory
        })?;
        unsafe { gl.bind_renderbuffer(glow::RENDERBUFFER, Some(renderbuffer)) };
        unsafe {
            gl.renderbuffer_storage(
                glow::RENDERBUFFER,
                format_desc.internal,
                config.extent.width as _,
                config.extent.height as _,
            )
        };
        let framebuffer = unsafe { gl.create_framebuffer() }.map_err(|error| {
            log::error!("Internal swapchain framebuffer creation failed: {error}");
            crate::DeviceError::OutOfMemory
        })?;
        unsafe { gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer)) };
        unsafe {
            gl.framebuffer_renderbuffer(
                glow::READ_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(renderbuffer),
            )
        };
        unsafe { gl.bind_renderbuffer(glow::RENDERBUFFER, None) };
        unsafe { gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None) };

        let present_fbo = unsafe { gl.create_framebuffer() }.map_err(|error| {
            unsafe { gl.delete_framebuffer(framebuffer) };
            unsafe { gl.delete_renderbuffer(renderbuffer) };
            log::error!("Internal direct-present framebuffer creation failed: {error}");
            crate::DeviceError::OutOfMemory
        })?;

        let swap_interval = egl_swap_interval_for_present_mode(config.present_mode);
        let mut swapchain = self.swapchain.write();
        *swapchain = Some(Swapchain {
            surface,
            wl_window,
            renderbuffer,
            framebuffer,
            present_fbo,
            extent: config.extent,
            format: config.format,
            format_desc,
            sample_type: wgt::TextureSampleType::Float { filterable: false },
            surface_is_srgb: want_srgb,
            swap_interval,
            swap_interval_applied: core::sync::atomic::AtomicI32::new(-1),
        });

        Ok(())
    }

    unsafe fn unconfigure(&self, device: &super::Device) {
        if let Some((surface, wl_window, _)) = unsafe { self.unconfigure_impl(device) } {
            self.egl
                .instance
                .destroy_surface(self.egl.display, surface)
                .unwrap();
            if let Some(window) = wl_window {
                wayland_sys::ffi_dispatch!(
                    wayland_sys::egl::wayland_egl_handle(),
                    wl_egl_window_destroy,
                    window,
                );
            }
        }
    }

    unsafe fn acquire_texture(
        &self,
        _timeout_ms: Option<Duration>, //TODO
        _fence: &super::Fence,
    ) -> Result<crate::AcquiredSurfaceTexture<super::Api>, crate::SurfaceError> {
        let swapchain = self.swapchain.read();
        let sc = swapchain.as_ref().ok_or(crate::SurfaceError::Other(
            "Surface has no swap-chain configured",
        ))?;
        let texture = super::Texture {
            inner: super::TextureInner::Renderbuffer {
                raw: sc.renderbuffer,
            },
            drop_guard: None,
            array_layer_count: 1,
            mip_level_count: 1,
            format: sc.format,
            format_desc: sc.format_desc.clone(),
            copy_size: crate::CopyExtent {
                width: sc.extent.width,
                height: sc.extent.height,
                depth: 1,
            },
        };
        Ok(crate::AcquiredSurfaceTexture {
            texture,
            suboptimal: false,
        })
    }
    unsafe fn discard_texture(&self, _texture: super::Texture) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_buffer_attribute_tiers_requests_8bit_rgb_for_32bit_and_565_for_16bit() {
        let tiers_32_no_srgb = color_buffer_attribute_tiers(true, SrgbFrameBufferKind::None);
        assert_eq!(
            tiers_32_no_srgb[0],
            &[
                khronos_egl::RED_SIZE,
                8,
                khronos_egl::GREEN_SIZE,
                8,
                khronos_egl::BLUE_SIZE,
                8,
                khronos_egl::ALPHA_SIZE,
                8,
            ]
        );
        assert_eq!(
            tiers_32_no_srgb[1],
            &[
                khronos_egl::RED_SIZE,
                8,
                khronos_egl::GREEN_SIZE,
                8,
                khronos_egl::BLUE_SIZE,
                8,
            ]
        );

        let tiers_32_srgb = color_buffer_attribute_tiers(true, SrgbFrameBufferKind::Khr);
        assert_eq!(
            tiers_32_srgb[0],
            &[
                khronos_egl::RED_SIZE,
                8,
                khronos_egl::GREEN_SIZE,
                8,
                khronos_egl::BLUE_SIZE,
                8,
                khronos_egl::ALPHA_SIZE,
                8,
            ]
        );

        // Control: use32BitDisplayBuffer = false requests 16-bit RGB565 first.
        let tiers_16 = color_buffer_attribute_tiers(false, SrgbFrameBufferKind::None);
        assert_eq!(
            tiers_16[0],
            &[
                khronos_egl::BUFFER_SIZE,
                16,
                khronos_egl::RED_SIZE,
                5,
                khronos_egl::GREEN_SIZE,
                6,
                khronos_egl::BLUE_SIZE,
                5,
            ]
        );
    }

    #[test]
    fn present_finish_gate_applies_only_to_non_android_nvidia() {
        assert!(needs_present_finish_for_vendor(false, "NVIDIA Corporation"));
        assert!(needs_present_finish_for_vendor(false, "nvidia"));
        // Controls: Android (including NVIDIA Tegra/Shield or emulator) and non-NVIDIA desktop
        // drivers must never stall the pipeline with `glFinish()`.
        assert!(!needs_present_finish_for_vendor(true, "NVIDIA Corporation"));
        assert!(!needs_present_finish_for_vendor(true, "Google (Apple)"));
        assert!(!needs_present_finish_for_vendor(true, "Qualcomm"));
        assert!(!needs_present_finish_for_vendor(true, "ARM"));
        assert!(!needs_present_finish_for_vendor(false, "Mesa"));
        assert!(!needs_present_finish_for_vendor(false, "Intel"));
        assert!(!needs_present_finish_for_vendor(false, "AMD"));
        assert!(!needs_present_finish_for_vendor(false, ""));
    }

    #[test]
    fn direct_present_srgb_compatibility_guards_gles_and_desktop() {
        use wgt::TextureFormat as Tf;
        // GLES 3.0 (embedded): exact sRGB match required because GL_FRAMEBUFFER_SRGB is absent.
        assert!(direct_present_srgb_compatible(
            true,
            Tf::Rgba8Unorm,
            Tf::Rgba8Unorm,
            false
        ));
        assert!(direct_present_srgb_compatible(
            true,
            Tf::Rgba8UnormSrgb,
            Tf::Rgba8UnormSrgb,
            true
        ));
        assert!(direct_present_srgb_compatible(
            true,
            Tf::Rgba8Unorm,
            Tf::Rgba8UnormSrgb,
            false
        ));
        // Negative controls on GLES: mismatched sRGB-ness and non-8-bit HDR formats must fall back.
        assert!(!direct_present_srgb_compatible(
            true,
            Tf::Rgba8Unorm,
            Tf::Rgba8UnormSrgb,
            true
        ));
        assert!(!direct_present_srgb_compatible(
            true,
            Tf::Rgba8UnormSrgb,
            Tf::Rgba8Unorm,
            false
        ));
        assert!(!direct_present_srgb_compatible(
            true,
            Tf::Rgba16Float,
            Tf::Rgba8Unorm,
            false
        ));

        // Desktop GL: GL_FRAMEBUFFER_SRGB can be disabled for non-sRGB sources onto sRGB surfaces,
        // while sRGB source onto non-sRGB surface falls back cleanly.
        assert!(direct_present_srgb_compatible(
            false,
            Tf::Rgba8Unorm,
            Tf::Rgba8UnormSrgb,
            true
        ));
        assert!(!direct_present_srgb_compatible(
            false,
            Tf::Rgba8UnormSrgb,
            Tf::Rgba8Unorm,
            false
        ));
        assert!(!direct_present_srgb_compatible(
            false,
            Tf::Rgba16Float,
            Tf::Rgba8UnormSrgb,
            true
        ));
    }

    #[test]
    fn invalidate_framebuffer_version_gate() {
        let ver = |is_embedded, major, minor| glow::Version {
            major,
            minor,
            is_embedded,
            revision: None,
            vendor_info: String::new(),
        };
        assert!(supports_invalidate_framebuffer(&ver(true, 3, 0)));
        assert!(supports_invalidate_framebuffer(&ver(true, 3, 2)));
        assert!(!supports_invalidate_framebuffer(&ver(true, 2, 0)));
        assert!(supports_invalidate_framebuffer(&ver(false, 4, 3)));
        assert!(supports_invalidate_framebuffer(&ver(false, 4, 5)));
        assert!(!supports_invalidate_framebuffer(&ver(false, 4, 2)));
        assert!(!supports_invalidate_framebuffer(&ver(false, 3, 3)));
    }

    #[test]
    fn egl_swap_interval_maps_uncapped_to_zero_and_vsync_to_one() {
        assert_eq!(
            egl_swap_interval_for_present_mode(wgt::PresentMode::Immediate),
            0
        );
        assert_eq!(
            egl_swap_interval_for_present_mode(wgt::PresentMode::AutoNoVsync),
            0
        );
        assert_eq!(
            egl_swap_interval_for_present_mode(wgt::PresentMode::Mailbox),
            0
        );
        assert_eq!(
            egl_swap_interval_for_present_mode(wgt::PresentMode::Fifo),
            1
        );
        assert_eq!(
            egl_swap_interval_for_present_mode(wgt::PresentMode::FifoRelaxed),
            1
        );
        assert_eq!(
            egl_swap_interval_for_present_mode(wgt::PresentMode::AutoVsync),
            1
        );
    }
}
