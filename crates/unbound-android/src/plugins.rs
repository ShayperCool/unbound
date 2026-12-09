//! Android native plugin loader and Unity Native Plugin ABI wiring (`IUnityInterfaces`,
//! `IUnityGraphics`, `IUnityGraphicsVulkan`, `UnityPluginLoad`, `UnityPluginUnload`,
//! `GL.IssuePluginEvent`), reusing `unbound_plugin_api`.
use libloading::Library;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use unbound_plugin_api::{IUnityInterfaces, device_event};

type JniOnLoadFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32;
type UnityPluginLoadFn = unsafe extern "C" fn(*const IUnityInterfaces);
type UnityPluginUnloadFn = unsafe extern "C" fn();
pub type UnityRenderingEvent = unsafe extern "C" fn(i32);
pub type UnityRenderingEventAndData = unsafe extern "C" fn(i32, *mut c_void);

struct LoadedPlugin {
    name: String,
    _library: Library,
    unload: Option<UnityPluginUnloadFn>,
    legacy_render_event: Option<UnityRenderingEvent>,
}

static LOADED_PLUGINS: OnceLock<Mutex<Vec<LoadedPlugin>>> = OnceLock::new();
static NATIVE_TEXTURES: OnceLock<Mutex<HashMap<u64, usize>>> = OnceLock::new();

fn plugins() -> &'static Mutex<Vec<LoadedPlugin>> {
    LOADED_PLUGINS.get_or_init(|| Mutex::new(Vec::new()))
}

fn native_textures() -> &'static Mutex<HashMap<u64, usize>> {
    NATIVE_TEXTURES.get_or_init(|| Mutex::new(HashMap::new()))
}

extern "C" fn android_plugin_log_sink(log_type: i32, utf8: *const u8, len: i32) {
    if utf8.is_null() || len <= 0 {
        return;
    }
    let slice = unsafe { std::slice::from_raw_parts(utf8, len as usize) };
    let msg = String::from_utf8_lossy(slice);
    if log_type == 0 || log_type == 4 {
        crate::android_log_error(&format!("[IUnityLog] {msg}"));
    } else {
        crate::android_log_info(&format!("[IUnityLog] {msg}"));
    }
}

/// Initializes the shared `IUnityInterfaces` registry for the active Android graphics backend
/// (`RENDERER_VULKAN` or `RENDERER_OPENGLES30`) and routes `IUnityLog` to Android logcat.
pub fn init_graphics_interface(renderer_id: i32) {
    unbound_plugin_api::set_renderer(renderer_id);
    unbound_plugin_api::set_log_sink(Some(android_plugin_log_sink));
}

/// Orders `preloaded` plugins first, followed by any remaining `all_plugins` without duplicates.
pub fn order_plugins_for_load(preloaded: &[String], all_plugins: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ordered = Vec::with_capacity(preloaded.len() + all_plugins.len());
    for name in preloaded.iter().chain(all_plugins.iter()) {
        if seen.insert(name.as_str()) {
            ordered.push(name.clone());
        }
    }
    ordered
}

/// Loads packaged native plugins (preloaded first) via `dlopen`, invoking `JNI_OnLoad(JavaVM*, null)`
/// when exported and `UnityPluginLoad(IUnityInterfaces*)` when exported.
pub fn load_plugins_with_preload(preloaded: &[String], all_plugins: &[String]) {
    let ordered = order_plugins_for_load(preloaded, all_plugins);
    load_plugins(&ordered);
}

/// Loads each packaged native plugin (from `lib/<abi>/`) via `dlopen`, invokes `JNI_OnLoad`
/// (if exported and `JavaVM*` is available), resolves `UnityPluginLoad` / `UnityPluginUnload` /
/// `UnityRenderEvent`, and passes `IUnityInterfaces*`.
pub fn load_plugins(names: &[String]) {
    let interfaces = unbound_plugin_api::interfaces();
    let vm = crate::jni_bridge::java_vm_ptr();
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
        let jni_on_load = unsafe { lib.get::<JniOnLoadFn>(b"JNI_OnLoad\0").ok().map(|s| *s) };
        if let Some(on_load) = jni_on_load
            && !vm.is_null()
        {
            let version = unsafe { on_load(vm, std::ptr::null_mut()) };
            crate::android_log_info(&format!(
                "Unbound: invoked JNI_OnLoad for {name} (version=0x{version:x})"
            ));
        }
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
        let legacy_render_event = unsafe {
            lib.get::<UnityRenderingEvent>(b"UnityRenderEvent\0")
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
            legacy_render_event,
        });
    }
}

/// Notifies registered plugin device callbacks of `kUnityGfxDeviceEventInitialize`.
pub fn notify_device_initialized() {
    unbound_plugin_api::send_device_event(device_event::INITIALIZE);
}

/// Notifies registered plugin device callbacks of `kUnityGfxDeviceEventBeforeReset` (surface loss).
pub fn notify_before_reset() {
    unbound_plugin_api::send_device_event(device_event::BEFORE_RESET);
}

/// Notifies registered plugin device callbacks of `kUnityGfxDeviceEventAfterReset` (surface recreated).
pub fn notify_after_reset() {
    unbound_plugin_api::send_device_event(device_event::AFTER_RESET);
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_issue_plugin_event(
    callback: Option<UnityRenderingEvent>,
    event_id: i32,
) {
    if let Some(cb) = callback {
        unsafe { cb(event_id) };
    }
}

pub unsafe fn issue_plugin_event(callback: Option<UnityRenderingEvent>, event_id: i32) {
    unsafe { unbound_issue_plugin_event(callback, event_id) };
}

/// Invokes a `GL.IssuePluginEventAndData` callback directly from the render stream.
///
/// # Safety
/// `callback` must be a valid `UnityRenderingEventAndData` function pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_issue_plugin_event_and_data(
    callback: Option<UnityRenderingEventAndData>,
    event_id: i32,
    data: *mut c_void,
) {
    if let Some(cb) = callback {
        unsafe { cb(event_id, data) };
    }
}

pub unsafe fn issue_plugin_event_and_data(
    callback: Option<UnityRenderingEventAndData>,
    event_id: i32,
    data: *mut c_void,
) {
    unsafe { unbound_issue_plugin_event_and_data(callback, event_id, data) };
}

/// Invokes legacy `UnityRenderEvent(event_id)` on all loaded plugins exporting it.
#[unsafe(no_mangle)]
pub extern "C" fn unbound_issue_legacy_plugin_event(event_id: i32) {
    let callbacks: Vec<UnityRenderingEvent> = plugins()
        .lock()
        .unwrap()
        .iter()
        .filter_map(|p| p.legacy_render_event)
        .collect();
    for cb in callbacks {
        unsafe { cb(event_id) };
    }
}

/// Registers a native Vulkan/GLES texture handle backing `Texture2D.GetNativeTexturePtr()`.
pub fn register_native_texture_ptr(texture_id: u64, native_ptr: *mut c_void) {
    if let Ok(mut map) = native_textures().lock() {
        map.insert(texture_id, native_ptr as usize);
    }
}

/// Unregisters a native texture handle when destroyed.
pub fn unregister_native_texture_ptr(texture_id: u64) {
    if let Ok(mut map) = native_textures().lock() {
        map.remove(&texture_id);
    }
}

/// C-ABI lookup for `Texture2D.GetNativeTexturePtr()` on Android.
#[unsafe(no_mangle)]
pub extern "C" fn unbound_get_native_texture_ptr(texture_id: u64) -> *mut c_void {
    native_textures()
        .lock()
        .ok()
        .and_then(|m| m.get(&texture_id).copied())
        .unwrap_or(0) as *mut c_void
}

/// Exposes `IUnityInterfaces*` to managed/native callers via C ABI.
#[unsafe(no_mangle)]
pub extern "C" fn unbound_get_unity_interfaces() -> *const IUnityInterfaces {
    unbound_plugin_api::interfaces()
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
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
    use unbound_plugin_api::{IUnityGraphics, RENDERER_VULKAN, guid};

    #[test]
    fn android_plugin_interfaces_expose_graphics_log_profiler_memory_and_events() {
        init_graphics_interface(RENDERER_VULKAN);
        let table = unsafe { &*unbound_get_unity_interfaces() };
        let gfx_ptr = (table.get_interface_split)(guid::GRAPHICS.high, guid::GRAPHICS.low)
            as *const IUnityGraphics;
        assert!(!gfx_ptr.is_null());
        let renderer = unsafe { ((*gfx_ptr).get_renderer)() };
        assert_eq!(renderer, RENDERER_VULKAN);

        assert!(!(table.get_interface_split)(guid::LOG.high, guid::LOG.low).is_null());
        assert!(!(table.get_interface_split)(guid::PROFILER.high, guid::PROFILER.low).is_null());
        assert!(
            !(table.get_interface_split)(guid::PROFILER_V2.high, guid::PROFILER_V2.low).is_null()
        );
        assert!(
            !(table.get_interface_split)(guid::MEMORY_MANAGER.high, guid::MEMORY_MANAGER.low)
                .is_null()
        );
        assert!(
            !(table.get_interface_split)(guid::EVENT_QUEUE.high, guid::EVENT_QUEUE.low).is_null()
        );
    }

    static SEEN_EVENT: AtomicI32 = AtomicI32::new(0);
    static SEEN_DATA: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn record_event(event_id: i32) {
        SEEN_EVENT.store(event_id, Ordering::SeqCst);
    }

    unsafe extern "C" fn record_event_and_data(event_id: i32, data: *mut c_void) {
        SEEN_EVENT.store(event_id, Ordering::SeqCst);
        SEEN_DATA.store(data as usize, Ordering::SeqCst);
    }

    #[test]
    fn issue_plugin_event_and_native_texture_ptr_work() {
        unsafe { issue_plugin_event(Some(record_event), 42) };
        assert_eq!(SEEN_EVENT.load(Ordering::SeqCst), 42);

        let sentinel = 0xCAFE_BABEusize as *mut c_void;
        unsafe { issue_plugin_event_and_data(Some(record_event_and_data), 99, sentinel) };
        assert_eq!(SEEN_EVENT.load(Ordering::SeqCst), 99);
        assert_eq!(SEEN_DATA.load(Ordering::SeqCst), 0xCAFE_BABE);

        register_native_texture_ptr(7, sentinel);
        assert_eq!(unbound_get_native_texture_ptr(7), sentinel);
        unregister_native_texture_ptr(7);
        assert!(unbound_get_native_texture_ptr(7).is_null());
    }

    #[test]
    fn preload_order_places_preloaded_plugins_first_without_duplicates() {
        let ordered = order_plugins_for_load(
            &["libfirebase.so".into(), "libfmod.so".into()],
            &[
                "libcustom.so".into(),
                "libfirebase.so".into(),
                "libfmod.so".into(),
            ],
        );
        assert_eq!(
            ordered,
            vec!["libfirebase.so", "libfmod.so", "libcustom.so"]
        );
    }
}
