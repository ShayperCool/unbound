//! Android native plugin loader and Unity Native Plugin ABI wiring (`IUnityInterfaces`,
//! `IUnityGraphics`, `IUnityGraphicsVulkan`, `UnityPluginLoad`, `UnityPluginUnload`,
//! `GL.IssuePluginEvent`), reusing `unbound_plugin_api`.
use libloading::Library;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use unbound_plugin_api::{IUnityInterfaces, device_event};

type UnityPluginLoadFn = unsafe extern "C" fn(*const IUnityInterfaces);
type UnityPluginUnloadFn = unsafe extern "C" fn();
pub type UnityRenderingEvent = unsafe extern "C" fn(i32);
pub type UnityRenderingEventAndData = unsafe extern "C" fn(i32, *mut c_void);

struct LoadedPlugin {
    name: String,
    _library: Library,
    unload: Option<UnityPluginUnloadFn>,
}

static LOADED_PLUGINS: OnceLock<Mutex<Vec<LoadedPlugin>>> = OnceLock::new();

fn plugins() -> &'static Mutex<Vec<LoadedPlugin>> {
    LOADED_PLUGINS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Initializes the shared `IUnityInterfaces` registry for the active Android graphics backend
/// (`RENDERER_VULKAN` or `RENDERER_OPENGLES30`).
pub fn init_graphics_interface(renderer_id: i32) {
    unbound_plugin_api::set_renderer(renderer_id);
}

/// Loads each packaged native plugin (from `lib/<abi>/`) via `dlopen`, resolves `UnityPluginLoad`
/// / `UnityPluginUnload`, and passes `IUnityInterfaces*`.
pub fn load_plugins(names: &[String]) {
    let interfaces = unbound_plugin_api::interfaces();
    let mut loaded = plugins().lock().unwrap();
    for name in names {
        if loaded.iter().any(|p| p.name == *name) {
            continue;
        }
        // SAFETY: Loading a packaged shared library from the APK's native library directory.
        let lib = match unsafe { Library::new(name) } {
            Ok(lib) => lib,
            Err(err) => {
                crate::android_log_error(&format!(
                    "Unbound: failed to dlopen plugin {name}: {err}"
                ));
                continue;
            }
        };
        let load_fn = unsafe {
            lib.get::<UnityPluginLoadFn>(b"UnityPluginLoad\0")
                .ok()
                .map(|s| *s)
        };
        let unload_fn = unsafe {
            lib.get::<UnityPluginUnloadFn>(b"UnityPluginUnload\0")
                .ok()
                .map(|s| *s)
        };
        if let Some(load) = load_fn {
            unsafe { load(interfaces) };
        }
        crate::android_log_info(&format!("Unbound: loaded native plugin {name}"));
        loaded.push(LoadedPlugin {
            name: name.clone(),
            _library: lib,
            unload: unload_fn,
        });
    }
}

/// Notifies registered plugin device callbacks of `kUnityGfxDeviceEventInitialize`.
pub fn notify_device_initialized() {
    unbound_plugin_api::send_device_event(device_event::INITIALIZE);
}

/// Shuts down device callbacks and invokes `UnityPluginUnload` on every loaded plugin.
pub fn shutdown_plugins() {
    unbound_plugin_api::shutdown();
    let mut loaded = plugins().lock().unwrap();
    for plugin in loaded.drain(..).rev() {
        if let Some(unload) = plugin.unload {
            unsafe { unload() };
        }
    }
}

/// Invokes a `GL.IssuePluginEvent` callback directly from the render stream.
///
/// # Safety
/// `callback` must be a valid `UnityRenderingEvent` function pointer returned by a loaded plugin.
pub unsafe fn issue_plugin_event(callback: Option<UnityRenderingEvent>, event_id: i32) {
    if let Some(cb) = callback {
        unsafe { cb(event_id) };
    }
}

/// Invokes a `GL.IssuePluginEventAndData` callback directly from the render stream.
///
/// # Safety
/// `callback` must be a valid `UnityRenderingEventAndData` function pointer.
pub unsafe fn issue_plugin_event_and_data(
    callback: Option<UnityRenderingEventAndData>,
    event_id: i32,
    data: *mut c_void,
) {
    if let Some(cb) = callback {
        unsafe { cb(event_id, data) };
    }
}

/// Exposes `IUnityInterfaces*` to managed/native callers via C ABI.
#[unsafe(no_mangle)]
pub extern "C" fn unbound_get_unity_interfaces() -> *const IUnityInterfaces {
    unbound_plugin_api::interfaces()
}

/// Invokes a plugin's `UnityPluginLoad(IUnityInterfaces*)` function pointer from managed code.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_plugin_load(load_fn: *const c_void) {
    if !load_fn.is_null() {
        let f: UnityPluginLoadFn = unsafe { std::mem::transmute(load_fn) };
        unsafe { f(unbound_plugin_api::interfaces()) };
    }
}

/// Invokes a `GL.IssuePluginEvent` callback from managed code (`UnityEngine.GL`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_issue_plugin_event(callback: usize, event_id: i32) {
    if callback != 0 {
        let f: UnityRenderingEvent = unsafe { std::mem::transmute(callback) };
        unsafe { issue_plugin_event(Some(f), event_id) };
    }
}

/// Invokes a `CommandBuffer.IssuePluginEventAndData` callback from managed code.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_issue_plugin_event_and_data(
    callback: usize,
    event_id: i32,
    data: *mut c_void,
) {
    if callback != 0 {
        let f: UnityRenderingEventAndData = unsafe { std::mem::transmute(callback) };
        unsafe { issue_plugin_event_and_data(Some(f), event_id, data) };
    }
}

/// Android `IUnityGraphicsVulkan` / `IUnityGraphicsVulkanV2` bridge exposing the active `wgpu`
/// Vulkan instance, physical device, logical device, and graphics queue.
#[cfg(target_os = "android")]
pub mod vulkan {
    use ash::vk;
    use std::ffi::{c_char, c_void};
    use std::sync::Mutex;
    use unbound_plugin_api::guid;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct UnityVulkanInstance {
        pub pipeline_cache: vk::PipelineCache,
        pub instance: vk::Instance,
        pub physical_device: vk::PhysicalDevice,
        pub device: vk::Device,
        pub graphics_queue: vk::Queue,
        pub get_instance_proc_addr: Option<vk::PFN_vkGetInstanceProcAddr>,
        pub queue_family_index: u32,
        pub reserved: [usize; 8],
    }

    type InitCallback = Option<
        unsafe extern "C" fn(
            vk::PFN_vkGetInstanceProcAddr,
            *mut c_void,
        ) -> vk::PFN_vkGetInstanceProcAddr,
    >;
    type QueueCallback = Option<unsafe extern "C" fn(i32, *mut c_void)>;

    #[repr(C)]
    struct IUnityGraphicsVulkan {
        intercept_initialization: unsafe extern "C" fn(InitCallback, *mut c_void) -> bool,
        intercept_vulkan_api:
            unsafe extern "C" fn(*const c_char, vk::PFN_vkVoidFunction) -> vk::PFN_vkVoidFunction,
        configure_event: unsafe extern "C" fn(i32, *const c_void),
        instance: unsafe extern "C" fn() -> UnityVulkanInstance,
        command_recording_state: unsafe extern "C" fn(*mut c_void, i32) -> bool,
        access_texture: unsafe extern "C" fn(
            *mut c_void,
            *const vk::ImageSubresource,
            vk::ImageLayout,
            vk::PipelineStageFlags,
            vk::AccessFlags,
            i32,
            *mut c_void,
        ) -> bool,
        access_render_buffer_texture: unsafe extern "C" fn(
            *mut c_void,
            *const vk::ImageSubresource,
            vk::ImageLayout,
            vk::PipelineStageFlags,
            vk::AccessFlags,
            i32,
            *mut c_void,
        ) -> bool,
        access_render_buffer_resolve_texture: unsafe extern "C" fn(
            *mut c_void,
            *const vk::ImageSubresource,
            vk::ImageLayout,
            vk::PipelineStageFlags,
            vk::AccessFlags,
            i32,
            *mut c_void,
        ) -> bool,
        access_buffer: unsafe extern "C" fn(
            *mut c_void,
            vk::PipelineStageFlags,
            vk::AccessFlags,
            i32,
            *mut c_void,
        ) -> bool,
        ensure_outside_render_pass: unsafe extern "C" fn(),
        ensure_inside_render_pass: unsafe extern "C" fn(),
        access_queue: unsafe extern "C" fn(QueueCallback, i32, *mut c_void, bool),
        configure_swapchain: unsafe extern "C" fn(*const c_void) -> bool,
        access_texture_by_id: unsafe extern "C" fn(
            u32,
            *const vk::ImageSubresource,
            vk::ImageLayout,
            vk::PipelineStageFlags,
            vk::AccessFlags,
            i32,
            *mut c_void,
        ) -> bool,
    }

    #[repr(C)]
    struct IUnityGraphicsVulkanV2 {
        v1: IUnityGraphicsVulkan,
        add_intercept_initialization: unsafe extern "C" fn(InitCallback, *mut c_void, i32) -> bool,
        remove_intercept_initialization: unsafe extern "C" fn(InitCallback) -> bool,
    }

    static VULKAN_INSTANCE: Mutex<Option<UnityVulkanInstance>> = Mutex::new(None);

    unsafe extern "C" fn intercept_initialization(_: InitCallback, _: *mut c_void) -> bool {
        false
    }
    unsafe extern "C" fn add_intercept_initialization(
        _: InitCallback,
        _: *mut c_void,
        _: i32,
    ) -> bool {
        false
    }
    unsafe extern "C" fn remove_intercept_initialization(_: InitCallback) -> bool {
        false
    }
    unsafe extern "C" fn intercept_vulkan_api(
        _: *const c_char,
        _: vk::PFN_vkVoidFunction,
    ) -> vk::PFN_vkVoidFunction {
        None
    }
    unsafe extern "C" fn configure_event(_: i32, _: *const c_void) {}
    unsafe extern "C" fn instance() -> UnityVulkanInstance {
        VULKAN_INSTANCE.lock().unwrap().unwrap_or_default()
    }
    unsafe extern "C" fn command_recording_state(_: *mut c_void, _: i32) -> bool {
        false
    }
    unsafe extern "C" fn access_texture(
        _: *mut c_void,
        _: *const vk::ImageSubresource,
        _: vk::ImageLayout,
        _: vk::PipelineStageFlags,
        _: vk::AccessFlags,
        _: i32,
        _: *mut c_void,
    ) -> bool {
        false
    }
    unsafe extern "C" fn access_buffer(
        _: *mut c_void,
        _: vk::PipelineStageFlags,
        _: vk::AccessFlags,
        _: i32,
        _: *mut c_void,
    ) -> bool {
        false
    }
    unsafe extern "C" fn ensure_outside_render_pass() {}
    unsafe extern "C" fn ensure_inside_render_pass() {}
    unsafe extern "C" fn access_queue(_: QueueCallback, _: i32, _: *mut c_void, _: bool) {}
    unsafe extern "C" fn configure_swapchain(_: *const c_void) -> bool {
        false
    }
    unsafe extern "C" fn access_texture_by_id(
        _: u32,
        _: *const vk::ImageSubresource,
        _: vk::ImageLayout,
        _: vk::PipelineStageFlags,
        _: vk::AccessFlags,
        _: i32,
        _: *mut c_void,
    ) -> bool {
        false
    }

    const V1_FUNCTIONS: IUnityGraphicsVulkan = IUnityGraphicsVulkan {
        intercept_initialization,
        intercept_vulkan_api,
        configure_event,
        instance,
        command_recording_state,
        access_texture,
        access_render_buffer_texture: access_texture,
        access_render_buffer_resolve_texture: access_texture,
        access_buffer,
        ensure_outside_render_pass,
        ensure_inside_render_pass,
        access_queue,
        configure_swapchain,
        access_texture_by_id,
    };

    static V1: IUnityGraphicsVulkan = V1_FUNCTIONS;
    static V2: IUnityGraphicsVulkanV2 = IUnityGraphicsVulkanV2 {
        v1: V1_FUNCTIONS,
        add_intercept_initialization,
        remove_intercept_initialization,
    };

    /// Registers the active Vulkan instance/device handles and exposes `IUnityGraphicsVulkan`
    /// and `IUnityGraphicsVulkanV2` through `IUnityInterfaces`.
    pub fn provide(handles: UnityVulkanInstance) {
        *VULKAN_INSTANCE.lock().unwrap() = Some(handles);
        unbound_plugin_api::provide(guid::GRAPHICS_VULKAN, &V1 as *const _ as usize);
        unbound_plugin_api::provide(guid::GRAPHICS_VULKAN_V2, &V2 as *const _ as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI32, Ordering};
    use unbound_plugin_api::{IUnityGraphics, RENDERER_VULKAN, guid};

    #[test]
    fn android_plugin_interface_reports_vulkan_renderer() {
        init_graphics_interface(RENDERER_VULKAN);
        let table = unsafe { &*unbound_get_unity_interfaces() };
        let gfx_ptr = (table.get_interface_split)(guid::GRAPHICS.high, guid::GRAPHICS.low)
            as *const IUnityGraphics;
        assert!(!gfx_ptr.is_null());
        let renderer = unsafe { ((*gfx_ptr).get_renderer)() };
        assert_eq!(renderer, RENDERER_VULKAN);
    }

    static SEEN_EVENT: AtomicI32 = AtomicI32::new(0);
    unsafe extern "C" fn record_event(event_id: i32) {
        SEEN_EVENT.store(event_id, Ordering::SeqCst);
    }

    #[test]
    fn issue_plugin_event_invokes_callback() {
        unsafe { issue_plugin_event(Some(record_event), 42) };
        assert_eq!(SEEN_EVENT.load(Ordering::SeqCst), 42);
    }
}
