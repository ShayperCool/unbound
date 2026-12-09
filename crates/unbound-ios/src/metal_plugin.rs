//! Real iOS `IUnityGraphicsMetal`, `IUnityGraphicsMetalV1`, and `IUnityGraphicsMetalV2`
//! implementation backed by `wgpu-hal`'s Metal backend (`MTLDevice`, `MTLCommandQueue`,
//! `MTLCommandBuffer`, `MTLRenderCommandEncoder`, `MTLRenderPassDescriptor`, `MTLTexture`),
//! sharing the C ABI vtable definitions from `unbound_plugin_api::metal`.
#![cfg(target_os = "ios")]

use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSBundle, NSString};
use objc2_metal::{
    MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue, MTLDevice, MTLLoadAction,
    MTLRenderCommandEncoder, MTLRenderPassDescriptor, MTLStoreAction, MTLTexture,
};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use unbound_plugin_api::guid;
use unbound_plugin_api::metal::{IUnityGraphicsMetalV1, IUnityGraphicsMetalV2, MetalObject};
use wgpu::hal::api::Metal;

type Device = ProtocolObject<dyn MTLDevice>;
type Queue = ProtocolObject<dyn MTLCommandQueue>;
type Texture = ProtocolObject<dyn MTLTexture>;
type CommandBuffer = ProtocolObject<dyn MTLCommandBuffer>;
type RenderEncoder = ProtocolObject<dyn MTLRenderCommandEncoder>;

const V1_MEMBERS: IUnityGraphicsMetalV1 = IUnityGraphicsMetalV1 {
    metal_bundle,
    metal_device,
    current_command_buffer,
    current_command_encoder,
    end_current_command_encoder,
    current_render_pass_descriptor,
    render_buffer_from_handle,
    texture_from_render_buffer,
    aa_resolved_texture_from_render_buffer,
    stencil_texture_from_render_buffer,
};

// Three distinct static vtable instances matching Unity's three interface GUIDs.
static PLAIN: IUnityGraphicsMetalV1 = V1_MEMBERS;
static V1: IUnityGraphicsMetalV1 = V1_MEMBERS;
static V2: IUnityGraphicsMetalV2 = IUnityGraphicsMetalV2 {
    commit_current_command_buffer,
    command_queue,
    v1: V1_MEMBERS,
};

struct SendRetained<T: ?Sized>(Retained<T>);
// SAFETY: Metal devices, command queues, command buffers, and textures are thread-safe to retain
// and share across threads under mutex synchronization.
unsafe impl<T: ?Sized> Send for SendRetained<T> {}
unsafe impl<T: ?Sized> Sync for SendRetained<T> {}

struct ActiveDevice {
    _device: SendRetained<Device>,
    _queue: SendRetained<Queue>,
}

struct OpenEncoder {
    encoder: Retained<RenderEncoder>,
    pass: Retained<MTLRenderPassDescriptor>,
}

struct FrameContext {
    screen_texture: Option<Retained<Texture>>,
    command_buffer: Option<Retained<CommandBuffer>>,
    open_encoder: Option<OpenEncoder>,
    committed: Vec<Retained<CommandBuffer>>,
}

// SAFETY: Synchronized via `FRAME_STATE` mutex.
unsafe impl Send for FrameContext {}

static DEVICE_PTR: AtomicUsize = AtomicUsize::new(0);
static QUEUE_PTR: AtomicUsize = AtomicUsize::new(0);
static BUNDLE_PTR: AtomicUsize = AtomicUsize::new(0);
static HELD_DEVICE: OnceLock<Mutex<Option<ActiveDevice>>> = OnceLock::new();
static FRAME_STATE: OnceLock<Mutex<FrameContext>> = OnceLock::new();
static REGISTERED_TEXTURES: OnceLock<Mutex<HashMap<usize, SendRetained<Texture>>>> =
    OnceLock::new();

fn held_device() -> &'static Mutex<Option<ActiveDevice>> {
    HELD_DEVICE.get_or_init(|| Mutex::new(None))
}

fn frame_state() -> &'static Mutex<FrameContext> {
    FRAME_STATE.get_or_init(|| {
        Mutex::new(FrameContext {
            screen_texture: None,
            command_buffer: None,
            open_encoder: None,
            committed: Vec::new(),
        })
    })
}

fn registered_textures() -> &'static Mutex<HashMap<usize, SendRetained<Texture>>> {
    REGISTERED_TEXTURES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn obj_ptr<T: ?Sized + Message>(retained: &Retained<T>) -> MetalObject {
    Retained::as_ptr(retained) as *mut c_void
}

fn queue_ref() -> Option<&'static Queue> {
    let raw = QUEUE_PTR.load(Ordering::Acquire) as *const Queue;
    // SAFETY: Retained in `HELD_DEVICE` for the renderer's lifetime.
    unsafe { raw.as_ref() }
}

/// Registers `IUnityGraphicsMetal`, `IUnityGraphicsMetalV1`, and `IUnityGraphicsMetalV2` in the
/// shared `unbound_plugin_api` registry.
pub fn provide_metal_plugin_interfaces() {
    unbound_plugin_api::provide(guid::GRAPHICS_METAL, &PLAIN as *const _ as usize);
    unbound_plugin_api::provide(guid::GRAPHICS_METAL_V1, &V1 as *const _ as usize);
    unbound_plugin_api::provide(guid::GRAPHICS_METAL_V2, &V2 as *const _ as usize);
}

/// Captures and retains the live `id<MTLDevice>` and `id<MTLCommandQueue>` from `wgpu-hal`.
pub fn attach_device(device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
    let Some(raw_device) = (unsafe { device.as_hal::<Metal>() }).map(|d| d.raw_device().clone())
    else {
        return false;
    };
    let Some(raw_queue) = (unsafe { queue.as_hal::<Metal>() }).map(|q| q.as_raw().retain()) else {
        return false;
    };
    DEVICE_PTR.store(Retained::as_ptr(&raw_device) as usize, Ordering::Release);
    QUEUE_PTR.store(Retained::as_ptr(&raw_queue) as usize, Ordering::Release);
    let mut guard = held_device()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Some(ActiveDevice {
        _device: SendRetained(raw_device),
        _queue: SendRetained(raw_queue),
    });
    true
}

/// Clears retained Metal handles on renderer teardown.
pub fn detach_device() {
    end_frame_scope();
    DEVICE_PTR.store(0, Ordering::Release);
    QUEUE_PTR.store(0, Ordering::Release);
    registered_textures()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
    *held_device()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// Registers a `wgpu::Texture` so native plugins can query its underlying `MTLTexture` via
/// `TextureFromRenderBuffer`.
pub fn register_texture(handle: usize, texture: &wgpu::Texture) {
    if let Some(raw) = unsafe { texture.as_hal::<Metal>().map(|t| t.raw_handle().retain()) } {
        registered_textures()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(handle, SendRetained(raw));
    }
}

/// Runs `f` with the current drawable's `MTLTexture` exposed to `IUnityGraphicsMetal*`, then
/// ends any plugin-opened encoder and commits any plugin-used command buffer before presentation.
pub fn with_frame_scope<R>(screen_texture: &wgpu::Texture, f: impl FnOnce() -> R) -> R {
    let raw_screen = unsafe {
        screen_texture
            .as_hal::<Metal>()
            .map(|t| t.raw_handle().retain())
    };
    {
        let mut state = frame_state()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.screen_texture = raw_screen;
        state.committed.clear();
    }
    let result = f();
    end_frame_scope();
    result
}

fn end_frame_scope() {
    let mut state = frame_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(open) = state.open_encoder.take() {
        open.encoder.endEncoding();
    }
    if let Some(cb) = state.command_buffer.take() {
        cb.commit();
    }
    state.committed.clear();
    state.screen_texture = None;
}

fn ensure_command_buffer(state: &mut FrameContext) -> Option<&Retained<CommandBuffer>> {
    if state.command_buffer.is_none() {
        state.command_buffer = queue_ref().and_then(|q| q.commandBuffer());
    }
    state.command_buffer.as_ref()
}

fn ensure_encoder(state: &mut FrameContext) -> Option<&OpenEncoder> {
    if state.open_encoder.is_none() {
        let screen = state.screen_texture.clone()?;
        let cb = ensure_command_buffer(state)?.clone();
        let pass = MTLRenderPassDescriptor::new();
        let color = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
        color.setTexture(Some(&screen));
        color.setLoadAction(MTLLoadAction::Load);
        color.setStoreAction(MTLStoreAction::Store);
        let encoder = cb.renderCommandEncoderWithDescriptor(&pass)?;
        state.open_encoder = Some(OpenEncoder { encoder, pass });
    }
    state.open_encoder.as_ref()
}

extern "C" fn metal_bundle() -> MetalObject {
    let cached = BUNDLE_PTR.load(Ordering::Acquire);
    if cached != 0 {
        return cached as MetalObject;
    }
    let Some(found) = NSBundle::bundleWithIdentifier(&NSString::from_str("com.apple.Metal")) else {
        return std::ptr::null_mut();
    };
    let raw = Retained::into_raw(found) as usize;
    match BUNDLE_PTR.compare_exchange(0, raw, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => raw as MetalObject,
        Err(existing) => {
            drop(unsafe { Retained::from_raw(raw as *mut NSBundle) });
            existing as MetalObject
        }
    }
}

extern "C" fn metal_device() -> MetalObject {
    DEVICE_PTR.load(Ordering::Acquire) as MetalObject
}

extern "C" fn command_queue() -> MetalObject {
    QUEUE_PTR.load(Ordering::Acquire) as MetalObject
}

extern "C" fn current_command_buffer() -> MetalObject {
    let mut state = frame_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ensure_command_buffer(&mut state).map_or(std::ptr::null_mut(), obj_ptr)
}

extern "C" fn current_command_encoder() -> MetalObject {
    let mut state = frame_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ensure_encoder(&mut state).map_or(std::ptr::null_mut(), |open| obj_ptr(&open.encoder))
}

extern "C" fn end_current_command_encoder() {
    let mut state = frame_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(open) = state.open_encoder.take() {
        open.encoder.endEncoding();
    }
}

extern "C" fn current_render_pass_descriptor() -> MetalObject {
    let mut state = frame_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ensure_encoder(&mut state).map_or(std::ptr::null_mut(), |open| obj_ptr(&open.pass))
}

extern "C" fn commit_current_command_buffer() -> MetalObject {
    let mut state = frame_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(open) = state.open_encoder.take() {
        open.encoder.endEncoding();
    }
    let _ = ensure_command_buffer(&mut state);
    let Some(cb) = state.command_buffer.take() else {
        return std::ptr::null_mut();
    };
    cb.commit();
    let ptr = obj_ptr(&cb);
    state.committed.push(cb);
    ptr
}

extern "C" fn render_buffer_from_handle(handle: MetalObject) -> MetalObject {
    handle
}

extern "C" fn texture_from_render_buffer(buffer: MetalObject) -> MetalObject {
    let key = buffer as usize;
    if let Some(tex) = registered_textures()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&key)
    {
        return obj_ptr(&tex.0);
    }
    // If the plugin passed the current screen handle (0 or screen ptr), return the screen texture.
    let state = frame_state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if key == 0 {
        return state
            .screen_texture
            .as_ref()
            .map_or(std::ptr::null_mut(), obj_ptr);
    }
    std::ptr::null_mut()
}

extern "C" fn aa_resolved_texture_from_render_buffer(_buffer: MetalObject) -> MetalObject {
    std::ptr::null_mut()
}

extern "C" fn stencil_texture_from_render_buffer(_buffer: MetalObject) -> MetalObject {
    std::ptr::null_mut()
}
