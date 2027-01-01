//! The render backend the managed engine talks to. Once the GPU device is installed, a dedicated
//! render thread (`Unbound Render`, an Unbound design: the measured Editor renders on its main
//! thread, tests/projects/nativegfx) owns [`UnityRenderer`] and executes uploads and command
//! streams in strict FIFO order while the game thread builds the next frame (up to two frames in
//! flight). Synchronous readbacks and queries flush in order on the render thread. Native plugin
//! callbacks and native-texture interop retire the render thread (outside `-force-gfx-mt`) and
//! transfer ownership of [`UnityRenderer`] directly to a main-thread slot so plugin thread
//! identity, OpenGL context ownership, and log deferral are preserved without per-call channel
//! handoffs or thread wakeups (see [`GpuBackend`]). A panic on the render thread stops the
//! process. Calls made before the renderer exists wait in order until [`GpuBackend::install`];
//! shader queries before then are answered by the backend's own resolver.
use crate::executor::{
    UnityRenderer, Upload,
    readback::{AsyncReadbackHub, AsyncReadbackRequest},
};
use crate::materials::Resolver;
use crate::protocol::{
    AsyncReadbackPoll, PropName, RenderBackend, ShaderWarmupRequest, TextureReadOptions,
    commands::{self, Command, CommandBatch},
    owned,
};
use crate::shaderlab::ShaderIndex;
use rustc_hash::FxHashMap;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

/// Maximum completed frames (`Command::EndFrame`) allowed to be queued ahead of the render thread.
/// Two frames in flight match `desired_maximum_frame_latency = 2` so managed simulation overlaps
/// with GPU command encoding and `eglSwapBuffers` / swapchain present jitter without growing
/// latency or command-buffer memory unboundedly.
const MAX_IN_FLIGHT_FRAMES: usize = 2;

/// Maximum completed frames (`Command::EndFrame`) retained in [`BackendState::Pending`] before
/// older frames are folded into persistent state and dropped. Prevents unbounded RAM growth in
/// `--no-render` / `--render-on-demand` runs while preserving state needed if a GPU starts later.
const MAX_PENDING_END_FRAMES: usize = 1;

/// Maximum pending command batches retained in [`BackendState::Pending`] even when callers never
/// emit `Command::EndFrame`, preventing unbounded command accumulation in headless/script-only runs.
const MAX_PENDING_COMMAND_BATCHES: usize = 64;

/// Maximum coalesced per-buffer write chunks kept for one pending buffer before older overlapping
/// writes are collapsed.
const MAX_PENDING_BUFFER_WRITES: usize = 64;

enum Pending {
    Upload(Upload),
    Commands(CommandBatch),
    Warmup(ShaderWarmupRequest),
    /// Reclaimed slot from a superseded upload, released resource, or folded command batch.
    Tombstone,
}

#[derive(Default)]
struct PendingTextureSlots {
    upload: Option<usize>,
    mip_bias: Option<usize>,
    sampler: Option<usize>,
    mip_limit: Option<usize>,
}

#[derive(Default)]
struct PendingMeshSlots {
    base: Option<usize>,
    deformed: Option<usize>,
}

struct PendingBuffer {
    size: u64,
    usage: u32,
    writes: Vec<(u64, Vec<u8>)>,
    counter: Option<u32>,
}

#[derive(Default)]
struct PendingState {
    color_space: Option<i32>,
    render_pipeline: Option<PropName>,
    anisotropy: Option<(i32, i32, i32)>,
    mipmap_limit: Option<i32>,
    default_rendering_layer: Option<u32>,
    srp_batching: Option<bool>,
    globals: FxHashMap<PropName, owned::PropertyValue>,
    keywords: FxHashMap<PropName, bool>,
    shadow_sampling: FxHashMap<u64, (bool, Option<i32>)>,
    materials: FxHashMap<u64, owned::Material>,
    buffers: FxHashMap<u64, PendingBuffer>,
}

impl PendingState {
    fn fold_batch(
        &mut self,
        batch: &CommandBatch,
        batch_seq: u64,
        material_op_seq: &FxHashMap<u64, u64>,
    ) {
        for cmd in batch.commands() {
            match cmd {
                &Command::ColorSpace(space) => self.color_space = Some(space),
                Command::RenderPipeline(tag) => self.render_pipeline = Some(*tag),
                &Command::Anisotropy {
                    mode,
                    forced_min,
                    global_max,
                } => self.anisotropy = Some((mode, forced_min, global_max)),
                &Command::MipmapLimit(limit) => self.mipmap_limit = Some(limit),
                &Command::DefaultRenderingLayer(layer) => {
                    self.default_rendering_layer = Some(layer);
                }
                &Command::SrpBatching(enabled) => self.srp_batching = Some(enabled),
                Command::Global(name, value) => {
                    self.globals.insert(*name, value.clone());
                }
                &Command::Keyword(name, enabled) => {
                    self.keywords.insert(name, enabled);
                }
                &Command::SetShadowSamplingMode {
                    texture,
                    compare,
                    filter,
                } => {
                    self.shadow_sampling.insert(texture, (compare, filter));
                }
                &Command::UpdateMaterial(u) => {
                    // Never let an older folded command batch overwrite a newer
                    // `Upload::UpdateMaterial` or resurrect a material released by a newer
                    // `Upload::ReleaseMaterial` queued after this batch.
                    if material_op_seq
                        .get(&u.handle)
                        .is_some_and(|&op_seq| op_seq > batch_seq)
                    {
                        continue;
                    }
                    let mat = owned::Material {
                        shader: u.shader.as_str().to_string(),
                        render_queue: u.render_queue,
                        keywords: batch
                            .names(u.keywords)
                            .iter()
                            .map(|k| k.as_str().to_string())
                            .collect(),
                        properties: batch.properties(u.properties).to_vec(),
                        index: Default::default(),
                    };
                    self.materials.insert(u.handle, mat);
                }
                &Command::CreateBuffer {
                    handle,
                    size,
                    usage,
                } => {
                    self.buffers.insert(
                        handle,
                        PendingBuffer {
                            size,
                            usage,
                            writes: Vec::new(),
                            counter: None,
                        },
                    );
                }
                &Command::BufferData {
                    handle,
                    offset,
                    data,
                } => {
                    if let Some(buf) = self.buffers.get_mut(&handle) {
                        let bytes = batch.bytes(data);
                        if offset == 0 && (bytes.len() as u64) >= buf.size {
                            buf.writes.clear();
                            buf.writes.push((offset, bytes.to_vec()));
                        } else {
                            // Remove any earlier write completely covered by `[offset, new_end)`
                            // and append the new write at the back so newer writes always replay
                            // after earlier overlapping writes of different sizes.
                            let new_end = offset.saturating_add(bytes.len() as u64);
                            buf.writes.retain(|(off, existing)| {
                                let existing_end = off.saturating_add(existing.len() as u64);
                                !(*off >= offset && existing_end <= new_end)
                            });
                            if buf.writes.len() >= MAX_PENDING_BUFFER_WRITES {
                                buf.writes.remove(0);
                            }
                            buf.writes.push((offset, bytes.to_vec()));
                        }
                    }
                }
                &Command::SetCounter { buffer, value } => {
                    if let Some(buf) = self.buffers.get_mut(&buffer) {
                        buf.counter = Some(value);
                    }
                }
                &Command::ReleaseBuffer(handle) => {
                    self.buffers.remove(&handle);
                }
                _ => {}
            }
        }
    }

    /// Splits folded state into:
    /// 1. `pre_uploads`: global render state + folded buffers (must run before retained commands
    ///    and can run before texture/mesh uploads), and
    /// 2. `post_uploads`: folded `SetShadowSamplingMode` commands (must run AFTER queued
    ///    `UploadTexture` packets so the target textures exist, and BEFORE retained commands so
    ///    any newer `SetShadowSamplingMode` in retained frames still takes precedence).
    fn take_replay_batches(&mut self) -> (Option<CommandBatch>, Option<CommandBatch>) {
        let mut pre = CommandBatch::default();
        if let Some(space) = self.color_space.take() {
            pre.push(Command::ColorSpace(space));
        }
        if let Some(tag) = self.render_pipeline.take() {
            pre.push(Command::RenderPipeline(tag));
        }
        if let Some((mode, forced_min, global_max)) = self.anisotropy.take() {
            pre.push(Command::Anisotropy {
                mode,
                forced_min,
                global_max,
            });
        }
        if let Some(limit) = self.mipmap_limit.take() {
            pre.push(Command::MipmapLimit(limit));
        }
        if let Some(layer) = self.default_rendering_layer.take() {
            pre.push(Command::DefaultRenderingLayer(layer));
        }
        if let Some(enabled) = self.srp_batching.take() {
            pre.push(Command::SrpBatching(enabled));
        }
        for (name, value) in self.globals.drain() {
            pre.push(Command::Global(name, value));
        }
        for (name, enabled) in self.keywords.drain() {
            pre.push(Command::Keyword(name, enabled));
        }
        for (handle, buf) in self.buffers.drain() {
            pre.push(Command::CreateBuffer {
                handle,
                size: buf.size,
                usage: buf.usage,
            });
            for (offset, bytes) in buf.writes {
                let data = pre.push_bytes(&bytes);
                pre.push(Command::BufferData {
                    handle,
                    offset,
                    data,
                });
            }
            if let Some(value) = buf.counter {
                pre.push(Command::SetCounter {
                    buffer: handle,
                    value,
                });
            }
        }
        let mut post = CommandBatch::default();
        for (texture, (compare, filter)) in self.shadow_sampling.drain() {
            post.push(Command::SetShadowSamplingMode {
                texture,
                compare,
                filter,
            });
        }
        for (handle, mat) in self.materials.drain() {
            let keywords = post.push_names(mat.keywords.iter().map(|k| PropName::intern(k)));
            let properties = post.push_properties(mat.properties);
            post.push(Command::UpdateMaterial(commands::UpdateMaterial {
                handle,
                shader: PropName::intern(&mat.shader),
                render_queue: mat.render_queue,
                keywords,
                properties,
            }));
        }
        (
            (!pre.is_empty()).then_some(pre),
            (!post.is_empty()).then_some(post),
        )
    }
}

/// Cumulative staged texture/mesh upload byte budget before committing pending `wgpu::Queue`
/// staging writes and reclaiming staging buffers. Without periodic flushes during bulk startup or
/// scene-load uploads, `wgpu::Queue::write_texture` accumulates host-visible Vulkan staging
/// buffers before the first `EndFrame` submit. Mobile uses a tighter 16 MiB cap to keep peak PSS
/// low during scene loads.
#[cfg(any(target_os = "android", target_os = "ios"))]
const UPLOAD_STAGING_FLUSH_BYTES: usize = 16 * 1024 * 1024;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const UPLOAD_STAGING_FLUSH_BYTES: usize = 64 * 1024 * 1024;

/// Estimates the host-visible GPU staging bytes queued by one [`Upload`], accounting for RGBA8
/// software expansion when mobile-compressed textures upload on desktop GPUs.
fn upload_staging_bytes(upload: &Upload) -> usize {
    match upload {
        Upload::UploadTexture(_, t) => {
            if t.render_target || t.data.is_empty() {
                return 0;
            }
            let base_rgba = (t.width.max(0) as usize)
                .saturating_mul(t.height.max(0) as usize)
                .saturating_mul(4)
                .saturating_mul(t.layers.max(1) as usize);
            let with_mips = if t.mip_count > 1 {
                base_rgba.saturating_add(base_rgba / 3)
            } else {
                base_rgba
            };
            t.data.len().max(with_mips)
        }
        Upload::UploadMesh(_, m) => m
            .positions
            .len()
            .saturating_mul(112)
            .saturating_add(m.indices.len().saturating_mul(4)),
        Upload::UploadMeshPrepacked(_, m) => m
            .vertex_bytes
            .len()
            .saturating_add(m.indices.len().saturating_mul(4))
            .saturating_add(m.extra_vertices.as_ref().map_or(0, |e| {
                e.len()
                    .saturating_mul(size_of::<crate::protocol::ExtraVertex>())
            })),
        Upload::UploadMeshPrepackedBatch(meshes) => meshes.iter().fold(0usize, |acc, (_, m)| {
            acc.saturating_add(
                m.vertex_bytes
                    .len()
                    .saturating_add(m.indices.len().saturating_mul(4))
                    .saturating_add(m.extra_vertices.as_ref().map_or(0, |e| {
                        e.len()
                            .saturating_mul(size_of::<crate::protocol::ExtraVertex>())
                    })),
            )
        }),
        Upload::UploadMeshDeformed {
            positions,
            normals,
            tangents,
            ..
        } => positions
            .len()
            .saturating_mul(12)
            .saturating_add(normals.len().saturating_mul(12))
            .saturating_add(tangents.len().saturating_mul(16)),
        Upload::UploadMeshDeformedNative { snapshot, .. } => snapshot
            .positions
            .len()
            .saturating_mul(12)
            .saturating_add(snapshot.normals.len().saturating_mul(12))
            .saturating_add(snapshot.tangents.len().saturating_mul(16)),
        _ => 0,
    }
}

type MaterialStreamMasks = Arc<std::sync::RwLock<FxHashMap<u64, u8>>>;

/// What the render thread drives: the renderer (a stand-in in tests).
trait Rendering: Send + 'static {
    fn apply(&mut self, upload: Upload);
    fn try_apply_mesh_deformed_native(
        &mut self,
        _handle: u64,
        _skin_output_id: u64,
    ) -> Option<usize> {
        None
    }
    fn execute(&mut self, commands: CommandBatch);
    fn flush_deferred(&mut self) {}
    /// Commits queued `wgpu` staging writes and waits for transfer completion so host-visible
    /// staging buffers are reclaimed during bulk uploads between frames.
    fn flush_upload_staging(&mut self) {}
    fn shader_warmup(&mut self, request: ShaderWarmupRequest) -> Result<String, String>;
    fn invalidate_shaders(&mut self) {}
    #[cfg(target_os = "macos")]
    fn metal_timing_ring(&self) -> Option<Arc<crate::executor::metal_timing::MetalGpuTimingRing>> {
        None
    }
    fn vulkan_timing_ring(
        &self,
    ) -> Option<Arc<crate::executor::vulkan_timing::VulkanGpuTimingRing>> {
        None
    }
    fn graphics_fence_completed_atomic(&self) -> Option<Arc<std::sync::atomic::AtomicU64>> {
        None
    }
    fn readback_hub(&self) -> Option<Arc<AsyncReadbackHub>> {
        None
    }
    fn material_stream_masks(&self) -> Option<MaterialStreamMasks> {
        None
    }
    fn enqueue_async_readback(&mut self, _request: AsyncReadbackRequest) {}
}

impl Rendering for UnityRenderer {
    fn apply(&mut self, upload: Upload) {
        UnityRenderer::apply(self, upload);
    }

    fn try_apply_mesh_deformed_native(
        &mut self,
        handle: u64,
        skin_output_id: u64,
    ) -> Option<usize> {
        UnityRenderer::try_apply_mesh_deformed_native(self, handle, skin_output_id)
    }

    fn execute(&mut self, commands: CommandBatch) {
        UnityRenderer::execute(self, commands);
    }

    fn flush_deferred(&mut self) {
        UnityRenderer::flush_deferred(self);
    }

    fn flush_upload_staging(&mut self) {
        UnityRenderer::flush_upload_staging(self);
    }

    fn shader_warmup(&mut self, request: ShaderWarmupRequest) -> Result<String, String> {
        UnityRenderer::shader_warmup(self, request)
    }

    fn invalidate_shaders(&mut self) {
        UnityRenderer::invalidate_shaders(self);
    }

    #[cfg(target_os = "macos")]
    fn metal_timing_ring(&self) -> Option<Arc<crate::executor::metal_timing::MetalGpuTimingRing>> {
        UnityRenderer::metal_timing_ring(self)
    }

    fn vulkan_timing_ring(
        &self,
    ) -> Option<Arc<crate::executor::vulkan_timing::VulkanGpuTimingRing>> {
        UnityRenderer::vulkan_timing_ring(self)
    }

    fn graphics_fence_completed_atomic(&self) -> Option<Arc<std::sync::atomic::AtomicU64>> {
        Some(UnityRenderer::graphics_fence_completed_atomic(self))
    }

    fn readback_hub(&self) -> Option<Arc<AsyncReadbackHub>> {
        Some(UnityRenderer::readback_hub(self))
    }

    fn material_stream_masks(&self) -> Option<MaterialStreamMasks> {
        Some(UnityRenderer::material_stream_masks(self))
    }

    fn enqueue_async_readback(&mut self, request: AsyncReadbackRequest) {
        UnityRenderer::enqueue_async_readback(self, request);
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
const MAX_RAW_COMMAND_POOL: usize = 4;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAX_RAW_COMMAND_POOL: usize = 8;

#[cfg(any(target_os = "android", target_os = "ios"))]
const MAX_RAW_COMMAND_POOL_CAP: usize = 1024 * 1024;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAX_RAW_COMMAND_POOL_CAP: usize = 4 * 1024 * 1024;

fn raw_command_pool() -> &'static Mutex<Vec<Vec<u8>>> {
    static POOL: std::sync::OnceLock<Mutex<Vec<Vec<u8>>>> = std::sync::OnceLock::new();
    POOL.get_or_init(|| Mutex::new(Vec::with_capacity(MAX_RAW_COMMAND_POOL)))
}

fn acquire_raw_command_buffer(min_len: usize) -> Vec<u8> {
    let mut buf = raw_command_pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop()
        .unwrap_or_else(|| Vec::with_capacity(min_len));
    buf.clear();
    if buf.capacity() < min_len {
        buf.reserve(min_len - buf.len());
    }
    buf
}

fn recycle_raw_command_buffer(mut buf: Vec<u8>) {
    buf.clear();
    if buf.capacity() > MAX_RAW_COMMAND_POOL_CAP {
        return;
    }
    let mut pool = raw_command_pool().lock().unwrap_or_else(|e| e.into_inner());
    if pool.len() < MAX_RAW_COMMAND_POOL {
        pool.push(buf);
    }
}

/// Render-thread-owned swapchain presenter hook driven directly by `"Unbound Render"`.
///
/// Keeping the swapchain presenter on the same thread as [`UnityRenderer`] satisfies EGL's
/// single-thread `EGLContext` affinity without cross-thread context switches while letting
/// the host main thread overlap Frame N+1 simulation with Frame N draw + present
/// (`MAX_IN_FLIGHT_FRAMES = 2`).
pub trait RenderThreadPresenter<R = UnityRenderer>: Send + 'static {
    /// Runs on `"Unbound Render"` immediately before `renderer.execute(commands)` for a batch
    /// containing `end_frames > 0`, enabling direct-to-swapchain surface acquisition when eligible.
    fn on_before_execute(
        &mut self,
        _renderer: &mut R,
        _commands: &CommandBatch,
        _end_frames: usize,
    ) {
    }

    /// Runs on `"Unbound Render"` immediately after `renderer.execute(commands)` finishes a batch
    /// containing `end_frames > 0`, strictly BEFORE `in_flight_frames` is decremented.
    fn on_end_frame(&mut self, renderer: &mut R, end_frames: usize);

    /// Runs on `"Unbound Render"` during shutdown strictly BEFORE `renderer` (`UnityRenderer`) is
    /// dropped, so swapchain surfaces (`EGLSurface` / `VkSurfaceKHR`) are destroyed while the GPU
    /// device and platform window handle are still live.
    fn on_before_renderer_drop(&mut self) {}

    /// Type-erased mutable access for synchronous or FIFO lifecycle operations on the presenter
    /// (`SuspendSurface`, `RecreateSurface`, `Resize`, etc.).
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
}

enum RenderMsg<R> {
    Upload(Upload),
    Commands {
        commands: CommandBatch,
        end_frames: usize,
    },
    RawCommands {
        bytes: Vec<u8>,
        end_frames: usize,
    },
    AsyncReadback(AsyncReadbackRequest),
    FlushDeferred,
    Call(Box<dyn FnOnce(&mut R) + Send>),
    /// Executes on `"Unbound Render"` in strict FIFO order with mutable access to both the
    /// renderer and the optional render-thread-owned [`RenderThreadPresenter`].
    CallWithPresenter(Box<dyn FnOnce(&mut R, Option<&mut dyn RenderThreadPresenter<R>>) + Send>),
    /// Temporarily lends `UnityRenderer` to the caller thread (in strict FIFO order after all
    /// prior messages finish) so native-texture interop in multithreaded mode runs on the caller
    /// thread after draining prior work.
    Lend {
        take_tx: SyncSender<R>,
        return_rx: Receiver<R>,
    },
    /// Permanently transfers `UnityRenderer` out of the render thread after draining all prior
    /// messages, then exits the render thread.
    Retire(SyncSender<Box<R>>),
    Flush(SyncSender<()>),
    Shutdown(SyncSender<()>),
}

struct QueueState<R> {
    items: VecDeque<RenderMsg<R>>,
    in_flight_frames: usize,
    closed: bool,
}

struct RenderQueue<R> {
    state: Mutex<QueueState<R>>,
    has_work: Condvar,
    frame_slot: Condvar,
}

impl<R> RenderQueue<R> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(QueueState {
                items: VecDeque::new(),
                in_flight_frames: 0,
                closed: false,
            }),
            has_work: Condvar::new(),
            frame_slot: Condvar::new(),
        })
    }

    fn push(&self, msg: RenderMsg<R>) -> Result<(), RenderMsg<R>> {
        let mut q = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if q.closed {
            return Err(msg);
        }
        q.items.push_back(msg);
        self.has_work.notify_one();
        Ok(())
    }

    fn push_commands(&self, commands: CommandBatch, end_frames: usize) -> Result<(), CommandBatch> {
        let mut q = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if end_frames > 0 {
            while q.in_flight_frames >= MAX_IN_FLIGHT_FRAMES && !q.closed {
                q = self.frame_slot.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        }
        if q.closed {
            return Err(commands);
        }
        q.in_flight_frames += end_frames;
        q.items.push_back(RenderMsg::Commands {
            commands,
            end_frames,
        });
        self.has_work.notify_one();
        Ok(())
    }

    fn push_raw_commands(&self, bytes: Vec<u8>, end_frames: usize) -> bool {
        let mut q = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if end_frames > 0 {
            while q.in_flight_frames >= MAX_IN_FLIGHT_FRAMES && !q.closed {
                q = self.frame_slot.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        }
        if q.closed {
            recycle_raw_command_buffer(bytes);
            return false;
        }
        q.in_flight_frames += end_frames;
        q.items
            .push_back(RenderMsg::RawCommands { bytes, end_frames });
        self.has_work.notify_one();
        true
    }

    /// Enqueues a retirement handoff and closes the queue to new pushes while letting the worker
    /// drain every previously queued item in FIFO order before handing ownership back.
    fn begin_retire(&self, reply: SyncSender<Box<R>>) -> bool {
        let mut q = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if q.closed {
            return false;
        }
        q.items.push_back(RenderMsg::Retire(reply));
        q.closed = true;
        self.has_work.notify_all();
        self.frame_slot.notify_all();
        true
    }

    fn complete_frames(&self, count: usize) {
        if count == 0 {
            return;
        }
        let mut q = self.state.lock().unwrap_or_else(|e| e.into_inner());
        q.in_flight_frames = q.in_flight_frames.saturating_sub(count);
        self.frame_slot.notify_all();
    }

    fn pop(&self) -> Option<RenderMsg<R>> {
        let mut q = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(msg) = q.items.pop_front() {
                return Some(msg);
            }
            if q.closed {
                return None;
            }
            q = self.has_work.wait(q).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn close(&self) {
        let mut q = self.state.lock().unwrap_or_else(|e| e.into_inner());
        q.closed = true;
        // Drop any queued sync senders so callers waiting on replies unblock immediately.
        q.items.clear();
        self.has_work.notify_all();
        self.frame_slot.notify_all();
    }
}

/// Ensures the render queue is closed and waiting callers unblock even if the render thread
/// unwinds on a panic.
struct CloseOnDrop<R>(Arc<RenderQueue<R>>);

impl<R> Drop for CloseOnDrop<R> {
    fn drop(&mut self) {
        self.0.close();
    }
}

struct Worker<R = UnityRenderer> {
    queue: Arc<RenderQueue<R>>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl<R: Rendering> Worker<R> {
    fn spawn(renderer: R, staging_flusher: Option<Arc<dyn Fn() + Send + Sync>>) -> Arc<Self> {
        let queue = RenderQueue::new();
        let worker_queue = Arc::clone(&queue);
        let handle = std::thread::Builder::new()
            .name("Unbound Render".into())
            .spawn(move || {
                let _close_on_exit = CloseOnDrop(Arc::clone(&worker_queue));
                // A renderer that panics leaves nothing drawn from then on: stop the process
                // loudly, as a panic on the game thread did before the render thread existed.
                let run = std::panic::AssertUnwindSafe(|| {
                    Self::serve(&worker_queue, renderer, None, staging_flusher.as_deref())
                });
                if let Err(panic) = std::panic::catch_unwind(run) {
                    let message = panic
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| panic.downcast_ref::<String>().cloned())
                        .unwrap_or_default();
                    tracing::error!("the render thread panicked: {message}");
                    eprintln!("Unbound: the render thread panicked: {message}");
                    std::process::abort();
                }
            })
            .expect("failed to spawn Unbound Render thread");
        Arc::new(Self {
            queue,
            join: Mutex::new(Some(handle)),
        })
    }

    /// The render thread's loop: the queue's messages in order until it closes or shuts down.
    fn serve(
        worker_queue: &RenderQueue<R>,
        mut renderer: R,
        mut presenter: Option<Box<dyn RenderThreadPresenter<R>>>,
        staging_flusher: Option<&(dyn Fn() + Send + Sync)>,
    ) {
        let mut staged_bytes: usize = 0;
        while let Some(msg) = worker_queue.pop() {
            match msg {
                RenderMsg::Upload(u) => {
                    let bytes = upload_staging_bytes(&u);
                    renderer.apply(u);
                    staged_bytes = staged_bytes.saturating_add(bytes);
                    if staged_bytes >= UPLOAD_STAGING_FLUSH_BYTES {
                        renderer.flush_upload_staging();
                        if let Some(flush) = staging_flusher {
                            flush();
                        }
                        staged_bytes = 0;
                    }
                }
                RenderMsg::Commands {
                    commands,
                    end_frames,
                } => {
                    if end_frames > 0
                        && let Some(p) = presenter.as_mut()
                    {
                        p.on_before_execute(&mut renderer, &commands, end_frames);
                    }
                    // Plugin callbacks among them (multithreaded rendering) log after the batch.
                    unbound_plugin_api::while_rendering(|| renderer.execute(commands));
                    if end_frames > 0 {
                        staged_bytes = 0;
                        if let Some(p) = presenter.as_mut() {
                            p.on_end_frame(&mut renderer, end_frames);
                        }
                    }
                    worker_queue.complete_frames(end_frames);
                }
                RenderMsg::RawCommands { bytes, end_frames } => {
                    let parsed = crate::commands::parse_session(&bytes, false);
                    recycle_raw_command_buffer(bytes);
                    match parsed {
                        Ok(commands) => {
                            if end_frames > 0
                                && let Some(p) = presenter.as_mut()
                            {
                                p.on_before_execute(&mut renderer, &commands, end_frames);
                            }
                            unbound_plugin_api::while_rendering(|| renderer.execute(commands));
                            if end_frames > 0 {
                                staged_bytes = 0;
                                if let Some(p) = presenter.as_mut() {
                                    p.on_end_frame(&mut renderer, end_frames);
                                }
                            }
                        }
                        Err(error) => {
                            tracing::error!("a rendering command stream is malformed: {error}");
                            if end_frames > 0 {
                                staged_bytes = 0;
                            }
                        }
                    }
                    worker_queue.complete_frames(end_frames);
                }
                RenderMsg::AsyncReadback(request) => renderer.enqueue_async_readback(request),
                RenderMsg::FlushDeferred => {
                    renderer.flush_deferred();
                }
                RenderMsg::Call(op) => {
                    op(&mut renderer);
                }
                RenderMsg::CallWithPresenter(op) => {
                    op(&mut renderer, presenter.as_deref_mut());
                }
                RenderMsg::Lend { take_tx, return_rx } => {
                    if take_tx.send(renderer).is_err() {
                        if let Some(p) = presenter.as_mut() {
                            p.on_before_renderer_drop();
                        }
                        drop(presenter);
                        return;
                    }
                    match return_rx.recv() {
                        Ok(returned) => renderer = returned,
                        Err(_) => {
                            if let Some(p) = presenter.as_mut() {
                                p.on_before_renderer_drop();
                            }
                            drop(presenter);
                            return;
                        }
                    }
                }
                RenderMsg::Retire(reply) => {
                    renderer.flush_deferred();
                    if let Some(p) = presenter.as_mut() {
                        p.on_before_renderer_drop();
                    }
                    drop(presenter);
                    let _ = reply.send(Box::new(renderer));
                    return;
                }
                RenderMsg::Flush(reply) => {
                    renderer.flush_deferred();
                    let _ = reply.send(());
                }
                RenderMsg::Shutdown(reply) => {
                    renderer.flush_deferred();
                    if let Some(p) = presenter.as_mut() {
                        p.on_before_renderer_drop();
                    }
                    drop(renderer);
                    drop(presenter);
                    worker_queue.close();
                    let _ = reply.send(());
                    return;
                }
            }
        }
        if let Some(p) = presenter.as_mut() {
            p.on_before_renderer_drop();
        }
        drop(renderer);
        drop(presenter);
    }

    fn call_with_presenter<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut R, Option<&mut dyn RenderThreadPresenter<R>>) -> T + Send + 'static,
    ) -> Option<T> {
        let (tx, rx) = mpsc::sync_channel(1);
        let msg = RenderMsg::CallWithPresenter(Box::new(move |r, p| {
            let _ = tx.send(op(r, p));
        }));
        if self.queue.push(msg).is_err() {
            return None;
        }
        rx.recv().ok()
    }

    fn post_with_presenter(
        &self,
        op: impl FnOnce(&mut R, Option<&mut dyn RenderThreadPresenter<R>>) + Send + 'static,
    ) -> bool {
        self.queue
            .push(RenderMsg::CallWithPresenter(Box::new(op)))
            .is_ok()
    }

    fn call<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut R) -> T + Send + 'static,
    ) -> Result<Option<T>, Box<dyn FnOnce(&mut R) -> T + Send + 'static>> {
        let (tx, rx) = mpsc::sync_channel(1);
        let op_slot = Arc::new(Mutex::new(Some(
            Box::new(op) as Box<dyn FnOnce(&mut R) -> T + Send + 'static>
        )));
        let worker_slot = Arc::clone(&op_slot);
        let msg = RenderMsg::Call(Box::new(move |r| {
            if let Some(f) = worker_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = tx.send(f(r));
            }
        }));
        if self.queue.push(msg).is_err() {
            if let Some(f) = op_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                return Err(f);
            }
            return Ok(None);
        }
        Ok(rx.recv().ok())
    }

    /// Runs `op` on the caller thread after every previously queued upload and command has
    /// completed on the render thread, then returns `UnityRenderer` to the render thread (even
    /// if `op` unwinds).
    fn with_renderer_on_caller<T>(&self, op: impl FnOnce(&mut R) -> T) -> Option<T> {
        let (take_tx, take_rx) = mpsc::sync_channel(1);
        let (return_tx, return_rx) = mpsc::sync_channel(1);
        if self
            .queue
            .push(RenderMsg::Lend { take_tx, return_rx })
            .is_err()
        {
            return None;
        }
        let renderer = take_rx.recv().ok()?;
        struct ReturnOnDrop<R> {
            renderer: Option<R>,
            return_tx: SyncSender<R>,
        }
        impl<R> Drop for ReturnOnDrop<R> {
            fn drop(&mut self) {
                if let Some(renderer) = self.renderer.take() {
                    let _ = self.return_tx.send(renderer);
                }
            }
        }
        let mut guard = ReturnOnDrop {
            renderer: Some(renderer),
            return_tx,
        };
        Some(op(guard.renderer.as_mut().unwrap()))
    }

    fn flush(&self) -> bool {
        let (tx, rx) = mpsc::sync_channel(1);
        if self.queue.push(RenderMsg::Flush(tx)).is_ok() {
            let _ = rx.recv();
            return true;
        }
        false
    }

    /// Drains all previously queued work, transfers ownership of the renderer back to the caller,
    /// and joins the retired render thread.
    fn retire(&self) -> Option<Box<R>> {
        let handle = self.join.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        let (tx, rx) = mpsc::sync_channel(1);
        let renderer = if self.queue.begin_retire(tx) {
            rx.recv().ok()
        } else {
            None
        };
        let _ = handle.join();
        renderer
    }

    fn shutdown(&self) {
        let handle = self.join.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some(handle) = handle else {
            return;
        };
        let (tx, rx) = mpsc::sync_channel(1);
        if self.queue.push(RenderMsg::Shutdown(tx)).is_ok() {
            let _ = rx.recv();
        } else {
            self.queue.close();
        }
        let _ = handle.join();
    }
}

enum BackendState<R> {
    Pending,
    Threaded(Arc<Worker<R>>),
    Direct,
    Stopped,
}

/// Maximum orphan `Upload::ReleaseMesh` packets retained while [`BackendState::Pending`]
/// (bounds memory if managed finalizers release never-uploaded meshes in `--no-render` mode).
const MAX_PENDING_ORPHAN_RELEASES: usize = 64;

struct Inner<R = UnityRenderer> {
    state: BackendState<R>,
    pending: Vec<Pending>,
    pending_tombstones: usize,
    pending_meshes: FxHashMap<u64, PendingMeshSlots>,
    pending_orphan_releases: VecDeque<usize>,
    pending_textures: FxHashMap<u64, PendingTextureSlots>,
    pending_materials: FxHashMap<u64, usize>,
    /// Monotonic sequence assigned to pending uploads/command batches so folding an older command
    /// batch never overwrites a newer `Upload::UpdateMaterial` or resurrects a released material.
    pending_seq: u64,
    pending_material_op_seq: FxHashMap<u64, u64>,
    pending_command_batches: VecDeque<(usize, bool, u64)>,
    pending_end_frames: usize,
    pending_state: PendingState,
    /// Latest `Command::RenderPipeline` tag submitted while [`BackendState::Pending`], indexed
    /// for O(1) `shader_passes` queries without scanning `pending`.
    pending_pipeline_tag: String,
    /// Where `.shader` files are, for the resolver.
    shader_roots: Vec<PathBuf>,
    /// Release compatibility rules for shader parsing and SubShader selection.
    shader_rules: Option<unbound_compat::ShaderKeywordRules>,
    /// The shader resolver before the renderer takes it, made on the first shader query (one
    /// made before the GPU is up, e.g. a render pipeline looking up its blit passes when it is
    /// created in the first frame's scripts).
    resolver: Option<Resolver>,
}

impl<R> Default for Inner<R> {
    fn default() -> Self {
        Self {
            state: BackendState::Pending,
            pending: Vec::new(),
            pending_tombstones: 0,
            pending_meshes: FxHashMap::default(),
            pending_orphan_releases: VecDeque::new(),
            pending_textures: FxHashMap::default(),
            pending_materials: FxHashMap::default(),
            pending_seq: 0,
            pending_material_op_seq: FxHashMap::default(),
            pending_command_batches: VecDeque::new(),
            pending_end_frames: 0,
            pending_state: PendingState::default(),
            pending_pipeline_tag: String::new(),
            shader_roots: Vec::new(),
            shader_rules: Some(unbound_compat::ShaderKeywordRules::Unity6000_0),
            resolver: None,
        }
    }
}

impl<R> Inner<R> {
    #[inline]
    fn tombstone(&mut self, idx: usize) {
        if !matches!(self.pending[idx], Pending::Tombstone) {
            self.pending[idx] = Pending::Tombstone;
            self.pending_tombstones += 1;
        }
    }

    fn maybe_compact(&mut self) {
        if self.pending_tombstones < 64 || self.pending_tombstones * 2 < self.pending.len() {
            return;
        }
        let old = std::mem::take(&mut self.pending);
        let live = old.len().saturating_sub(self.pending_tombstones);
        self.pending = Vec::with_capacity(live);
        self.pending_tombstones = 0;
        self.pending_meshes.clear();
        self.pending_orphan_releases.clear();
        self.pending_textures.clear();
        self.pending_materials.clear();
        let mut old_batch_seqs: FxHashMap<usize, u64> = self
            .pending_command_batches
            .drain(..)
            .map(|(old_idx, _, seq)| (old_idx, seq))
            .collect();
        self.pending_end_frames = 0;
        for (old_idx, item) in old.into_iter().enumerate() {
            if matches!(item, Pending::Tombstone) {
                continue;
            }
            let idx = self.pending.len();
            match &item {
                Pending::Upload(u) => match u {
                    Upload::UploadMesh(h, _) | Upload::UploadMeshPrepacked(h, _) => {
                        self.pending_meshes.entry(*h).or_default().base = Some(idx);
                    }
                    Upload::UploadMeshDeformed { handle, .. }
                    | Upload::UploadMeshDeformedNative { handle, .. } => {
                        self.pending_meshes.entry(*handle).or_default().deformed = Some(idx);
                    }
                    Upload::ReleaseMesh(_) => {
                        self.pending_orphan_releases.push_back(idx);
                    }
                    Upload::UploadTexture(h, _) => {
                        self.pending_textures.entry(*h).or_default().upload = Some(idx);
                    }
                    Upload::TextureMipBias(h, _) => {
                        self.pending_textures.entry(*h).or_default().mip_bias = Some(idx);
                    }
                    Upload::TextureSampler(h, _) => {
                        self.pending_textures.entry(*h).or_default().sampler = Some(idx);
                    }
                    Upload::TextureMipLimit(h, _, _) => {
                        self.pending_textures.entry(*h).or_default().mip_limit = Some(idx);
                    }
                    Upload::UpdateMaterial(h, _) => {
                        self.pending_materials.insert(*h, idx);
                    }
                    Upload::UploadMeshPrepackedBatch(_)
                    | Upload::ReleaseTexture(_)
                    | Upload::ReleaseMaterial(_) => {}
                },
                Pending::Commands(batch) => {
                    let has_end = batch.iter().any(|c| matches!(c, Command::EndFrame));
                    if has_end {
                        self.pending_end_frames += 1;
                    }
                    let seq = old_batch_seqs.remove(&old_idx).unwrap_or(0);
                    self.pending_command_batches.push_back((idx, has_end, seq));
                }
                Pending::Warmup(_) | Pending::Tombstone => {}
            }
            self.pending.push(item);
        }
    }

    fn push_pending_upload(&mut self, upload: Upload) {
        match upload {
            Upload::UploadMeshPrepackedBatch(meshes) => {
                for (h, m) in meshes {
                    self.push_pending_upload(Upload::UploadMeshPrepacked(h, m));
                }
                return;
            }
            Upload::UploadMesh(h, mesh) => {
                let (old_base, old_deformed) = self
                    .pending_meshes
                    .get_mut(&h)
                    .map(|slots| (slots.base.take(), slots.deformed.take()))
                    .unwrap_or((None, None));
                if let Some(old) = old_base {
                    self.tombstone(old);
                }
                if let Some(old) = old_deformed {
                    self.tombstone(old);
                }
                let idx = self.pending.len();
                self.pending
                    .push(Pending::Upload(Upload::UploadMesh(h, mesh)));
                self.pending_meshes.entry(h).or_default().base = Some(idx);
            }
            Upload::UploadMeshPrepacked(h, mut mesh) => {
                let (old_base, old_deformed) = self
                    .pending_meshes
                    .get_mut(&h)
                    .map(|slots| (slots.base.take(), slots.deformed.take()))
                    .unwrap_or((None, None));
                if let Some(old) = old_base {
                    // Preserve indices when superseding a prior prepacked mesh with an
                    // `indices_unchanged` delta that omitted them.
                    if mesh.indices_unchanged
                        && mesh.indices.is_empty()
                        && mesh.indices_u16.is_empty()
                        && let Pending::Upload(Upload::UploadMeshPrepacked(_, prev)) =
                            &mut self.pending[old]
                    {
                        if !prev.indices.is_empty() || !prev.indices_u16.is_empty() {
                            mesh.indices = std::mem::take(&mut prev.indices);
                            mesh.indices_u16 = std::mem::take(&mut prev.indices_u16);
                            mesh.index_is_u16 = prev.index_is_u16;
                            mesh.indices_unchanged = false;
                        }
                    }
                    self.tombstone(old);
                }
                if let Some(old) = old_deformed {
                    self.tombstone(old);
                }
                let idx = self.pending.len();
                self.pending
                    .push(Pending::Upload(Upload::UploadMeshPrepacked(h, mesh)));
                self.pending_meshes.entry(h).or_default().base = Some(idx);
            }
            upload @ (Upload::UploadMeshDeformed { .. }
            | Upload::UploadMeshDeformedNative { .. }) => {
                let h = match &upload {
                    Upload::UploadMeshDeformed { handle, .. }
                    | Upload::UploadMeshDeformedNative { handle, .. } => *handle,
                    _ => unreachable!(),
                };
                if let Some(old) = self
                    .pending_meshes
                    .get_mut(&h)
                    .and_then(|slots| slots.deformed.take())
                {
                    self.tombstone(old);
                }
                let idx = self.pending.len();
                self.pending.push(Pending::Upload(upload));
                self.pending_meshes.entry(h).or_default().deformed = Some(idx);
            }
            Upload::ReleaseMesh(h) => {
                if let Some(slots) = self.pending_meshes.remove(&h) {
                    if let Some(old) = slots.base {
                        self.tombstone(old);
                    }
                    if let Some(old) = slots.deformed {
                        self.tombstone(old);
                    }
                } else {
                    while self.pending_orphan_releases.len() >= MAX_PENDING_ORPHAN_RELEASES {
                        if let Some(old) = self.pending_orphan_releases.pop_front() {
                            self.tombstone(old);
                        }
                    }
                    let idx = self.pending.len();
                    self.pending.push(Pending::Upload(Upload::ReleaseMesh(h)));
                    self.pending_orphan_releases.push_back(idx);
                }
            }
            Upload::UploadTexture(h, tex) => {
                // A metadata/sampler-only packet (`data.is_empty() && !render_target`) merges into
                // an existing queued pixel texture of the same shape so pixel data is not lost.
                if tex.data.is_empty()
                    && !tex.render_target
                    && let Some(old_idx) = self.pending_textures.get(&h).and_then(|s| s.upload)
                    && let Pending::Upload(Upload::UploadTexture(_, old_tex)) =
                        &mut self.pending[old_idx]
                    && !old_tex.data.is_empty()
                    && old_tex.width == tex.width
                    && old_tex.height == tex.height
                    && old_tex.layers == tex.layers
                    && old_tex.dimension == tex.dimension
                {
                    old_tex.filter_mode = tex.filter_mode;
                    old_tex.wrap_u = tex.wrap_u;
                    old_tex.wrap_v = tex.wrap_v;
                    old_tex.wrap_w = tex.wrap_w;
                    old_tex.aniso_level = tex.aniso_level;
                    old_tex.depth_compare = tex.depth_compare;
                    old_tex.logical = tex.logical;
                    old_tex.blue_first = tex.blue_first;
                    if let Some(old_sampler) = self
                        .pending_textures
                        .get_mut(&h)
                        .and_then(|s| s.sampler.take())
                    {
                        self.tombstone(old_sampler);
                    }
                    self.maybe_compact();
                    return;
                }
                let (old_upload, old_sampler) = self
                    .pending_textures
                    .get_mut(&h)
                    .map(|slots| (slots.upload.take(), slots.sampler.take()))
                    .unwrap_or((None, None));
                if let Some(old) = old_upload {
                    self.tombstone(old);
                }
                if let Some(old) = old_sampler {
                    self.tombstone(old);
                }
                let idx = self.pending.len();
                self.pending
                    .push(Pending::Upload(Upload::UploadTexture(h, tex)));
                self.pending_textures.entry(h).or_default().upload = Some(idx);
            }
            Upload::TextureMipBias(h, bias) => {
                if let Some(old) = self
                    .pending_textures
                    .get_mut(&h)
                    .and_then(|s| s.mip_bias.take())
                {
                    self.tombstone(old);
                }
                let idx = self.pending.len();
                self.pending
                    .push(Pending::Upload(Upload::TextureMipBias(h, bias)));
                self.pending_textures.entry(h).or_default().mip_bias = Some(idx);
            }
            Upload::TextureSampler(h, props) => {
                if let Some(old) = self
                    .pending_textures
                    .get_mut(&h)
                    .and_then(|s| s.sampler.take())
                {
                    self.tombstone(old);
                }
                let idx = self.pending.len();
                self.pending
                    .push(Pending::Upload(Upload::TextureSampler(h, props)));
                self.pending_textures.entry(h).or_default().sampler = Some(idx);
            }
            Upload::TextureMipLimit(h, max_drop, fixed) => {
                if let Some(old) = self
                    .pending_textures
                    .get_mut(&h)
                    .and_then(|s| s.mip_limit.take())
                {
                    self.tombstone(old);
                }
                let idx = self.pending.len();
                self.pending
                    .push(Pending::Upload(Upload::TextureMipLimit(h, max_drop, fixed)));
                self.pending_textures.entry(h).or_default().mip_limit = Some(idx);
            }
            Upload::ReleaseTexture(h) => {
                if let Some(slots) = self.pending_textures.remove(&h) {
                    if let Some(old) = slots.upload {
                        self.tombstone(old);
                    }
                    if let Some(old) = slots.mip_bias {
                        self.tombstone(old);
                    }
                    if let Some(old) = slots.sampler {
                        self.tombstone(old);
                    }
                    if let Some(old) = slots.mip_limit {
                        self.tombstone(old);
                    }
                }
                self.pending_state.shadow_sampling.remove(&h);
            }
            Upload::UpdateMaterial(h, mat) => {
                self.pending_seq += 1;
                let seq = self.pending_seq;
                self.pending_material_op_seq.insert(h, seq);
                self.pending_state.materials.remove(&h);
                if let Some(old) = self.pending_materials.remove(&h) {
                    self.tombstone(old);
                }
                let idx = self.pending.len();
                self.pending
                    .push(Pending::Upload(Upload::UpdateMaterial(h, mat)));
                self.pending_materials.insert(h, idx);
            }
            Upload::ReleaseMaterial(h) => {
                self.pending_seq += 1;
                let seq = self.pending_seq;
                self.pending_material_op_seq.insert(h, seq);
                self.pending_state.materials.remove(&h);
                if let Some(old) = self.pending_materials.remove(&h) {
                    self.tombstone(old);
                }
            }
        }
        self.maybe_compact();
    }

    fn fold_oldest_pending_batch(&mut self) -> Option<bool> {
        let (idx, has_end, batch_seq) = self.pending_command_batches.pop_front()?;
        if let Pending::Commands(batch) =
            std::mem::replace(&mut self.pending[idx], Pending::Tombstone)
        {
            self.pending_tombstones += 1;
            self.pending_state
                .fold_batch(&batch, batch_seq, &self.pending_material_op_seq);
        }
        if has_end {
            self.pending_end_frames = self.pending_end_frames.saturating_sub(1);
        }
        Some(has_end)
    }

    fn push_pending_commands(&mut self, commands: CommandBatch) {
        let mut has_end_frame = false;
        for cmd in commands.commands() {
            match cmd {
                Command::EndFrame => has_end_frame = true,
                Command::RenderPipeline(tag) => {
                    self.pending_pipeline_tag.clear();
                    self.pending_pipeline_tag.push_str(tag.as_str());
                }
                _ => {}
            }
        }
        self.pending_seq += 1;
        let seq = self.pending_seq;
        let idx = self.pending.len();
        self.pending.push(Pending::Commands(commands));
        self.pending_command_batches
            .push_back((idx, has_end_frame, seq));
        if has_end_frame {
            self.pending_end_frames += 1;
        }
        while self.pending_end_frames > MAX_PENDING_END_FRAMES {
            // Fold every batch of the oldest completed frame up through its `EndFrame`.
            loop {
                match self.fold_oldest_pending_batch() {
                    Some(true) | None => break,
                    Some(false) => {}
                }
            }
        }
        while self.pending_command_batches.len() > MAX_PENDING_COMMAND_BATCHES {
            if self.fold_oldest_pending_batch().is_none() {
                break;
            }
        }
        self.maybe_compact();
    }

    fn push_pending_warmup(&mut self, request: ShaderWarmupRequest) {
        let already_queued = self.pending.iter().any(|p| {
            matches!(
                p,
                Pending::Warmup(existing)
                    if existing.all_variants == request.all_variants
                        && existing.stats == request.stats
                        && existing.shader == request.shader
                        && existing.passes == request.passes
                        && existing.keywords == request.keywords
            )
        });
        if !already_queued {
            self.pending.push(Pending::Warmup(request));
        }
    }

    fn clear_pending_indices(&mut self) {
        self.pending_tombstones = 0;
        self.pending_meshes.clear();
        self.pending_orphan_releases.clear();
        self.pending_textures.clear();
        self.pending_materials.clear();
        self.pending_seq = 0;
        self.pending_material_op_seq.clear();
        self.pending_command_batches.clear();
        self.pending_end_frames = 0;
        self.pending_pipeline_tag.clear();
    }
}

pub use crate::{forced_multithreading, set_forced_multithreading};

fn selection_rules(
    rules: Option<unbound_compat::ShaderKeywordRules>,
) -> Option<crate::shaderlab::SelectionRules> {
    rules.map(|r| match r {
        unbound_compat::ShaderKeywordRules::Unity6000_0 => {
            crate::shaderlab::SelectionRules::Unity6000_0
        }
    })
}

impl<R> Inner<R> {
    fn resolver(&mut self) -> &mut Resolver {
        let roots = &self.shader_roots;
        let rules = self.shader_rules;
        self.resolver.get_or_insert_with(|| {
            #[cfg(feature = "desktop")]
            let is_unbound_dir: Option<fn(&std::path::Path) -> bool> =
                Some(unbound_project::is_unbound_dir);
            #[cfg(not(feature = "desktop"))]
            let is_unbound_dir: Option<fn(&std::path::Path) -> bool> = None;
            let index = ShaderIndex::scan_with(roots, selection_rules(rules), is_unbound_dir);
            if !roots.is_empty() {
                tracing::info!("indexed {} shaders", index.len());
            }
            Resolver::new(index)
        })
    }
}

/// The backend of the engine's renderer (see the module's description and [`Backend`]).
#[derive(Default)]
pub struct GpuBackend(Backend<UnityRenderer>);

impl Drop for GpuBackend {
    fn drop(&mut self) {
        // Flush any in-flight plugin work and clear the shared plugin OpenGL interop context
        // BEFORE `Backend<UnityRenderer>::drop` tears down the renderer's `wgpu::Device` / EGL
        // display. Pending-only backends never initialized a GPU share group and skip teardown.
        if self.0.is_installed() {
            self.0.flush();
            crate::gl_interop::clear();
        }
    }
}

// Explicit `Send`/`Sync` impls stop rustc's auto-trait solver at `GpuBackend` so downstream crates
// wrapping it in `Arc<GpuBackend>` or `OnceLock<Arc<GpuBackend>>` (e.g. `unbound-ios`,
// `unbound-android`, `unbound-app` examples) do not overflow the default recursion limit walking
// `UnityRenderer`'s nested `wgpu_core`/`naga` fields.
const _: fn(&GpuBackend) = |GpuBackend(inner)| {
    fn assert_send_sync<T: Send + Sync>(_: &T) {}
    assert_send_sync(inner);
};
// SAFETY: `GpuBackend` holds only `Backend<UnityRenderer>`, proven `Send + Sync` at compile time
// by the exhaustive destructuring assertion above.
unsafe impl Send for GpuBackend {}
unsafe impl Sync for GpuBackend {}

/// Execution mode for [`Backend`]. Transitions are strictly monotonic:
/// `MODE_THREADED -> MODE_DIRECT_PENDING -> MODE_DIRECT_ACTIVE` or
/// `MODE_THREADED -> MODE_DIRECT_ACTIVE`.
const MODE_THREADED: u8 = 0;
const MODE_DIRECT_PENDING: u8 = 1;
const MODE_DIRECT_ACTIVE: u8 = 2;

/// Where uploads, command batches and calls to the renderer run (a stand-in renderer in tests).
struct Backend<R: Rendering> {
    inner: Mutex<Inner<R>>,
    /// Main-thread renderer slot populated once direct mode is active and the render worker has
    /// been retired (or skipped during one-time initialization in `install()`). Never acquire
    /// `inner` while holding `direct_renderer`.
    direct_renderer: Mutex<Option<Box<R>>>,
    /// Monotonic mode state (`MODE_THREADED`, `MODE_DIRECT_PENDING`, `MODE_DIRECT_ACTIVE`).
    /// Once direct mode is enabled (a native plugin loaded, a plugin event was issued, or a native
    /// texture pointer was handed out outside `-force-gfx-mt`), the render thread is retired and
    /// uploads/command batches execute directly on `direct_renderer` without channel roundtrips.
    mode: std::sync::atomic::AtomicU8,
    /// Serializes the one-time transition into direct mode (and coordinates with `install`).
    going_direct: Mutex<()>,
    /// Multithreaded rendering (`SystemInfo.renderingThreadingMode` MultiThreaded: Vulkan with
    /// `-force-gfx-mt`): plugin callbacks run on the render thread in the order they were
    /// issued, and nothing moves to the game thread (`direct` stays off); a native pointer waits
    /// for the render thread. Latched once the process-wide forced mode is set (or overridden in
    /// tests) and fixed to `false` once `go_direct()` commits to direct mode.
    multithreaded: std::sync::OnceLock<bool>,
    /// True while a thread-affine [`RenderThreadPresenter`] owns the active swapchain surface on
    /// `"Unbound Render"`. Prevents `go_direct()` from retiring the worker and routes native
    /// texture queries through `"Unbound Render"` so `EGLContext` never migrates across threads.
    thread_pinned_presenter: std::sync::atomic::AtomicBool,
    /// Monotonic count of `Command::EndFrame` submissions accepted by `submit`.
    submitted_gpu_frames: std::sync::atomic::AtomicU64,
    /// Cumulative staged upload bytes accumulated on the direct-mode path since the last submit
    /// or staging flush.
    direct_staged_bytes: std::sync::atomic::AtomicUsize,
    /// Optional GPU staging flusher (`queue.submit([])` + `device.poll(Wait)`) installed from
    /// [`crate::device::RenderResources`] for explicit-staging backends (Vulkan/Metal/DX12).
    /// Stored behind a `Mutex` so recreating the GPU device on mobile Activity resume replaces
    /// the previous device/queue handles instead of retaining a destroyed device forever.
    staging_flusher: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Lock-free Metal GPU frame timing ring shared with `UnityRenderer` on macOS.
    #[cfg(target_os = "macos")]
    metal_timing: std::sync::RwLock<Option<Arc<crate::executor::metal_timing::MetalGpuTimingRing>>>,
    /// Lock-free Vulkan GPU frame timing ring shared with `UnityRenderer`.
    vulkan_timing:
        std::sync::RwLock<Option<Arc<crate::executor::vulkan_timing::VulkanGpuTimingRing>>>,
    /// Lock-free GPU graphics fence completion sequence shared with `UnityRenderer`.
    fence_completed: std::sync::RwLock<Option<Arc<std::sync::atomic::AtomicU64>>>,
    /// Asynchronous GPU readback coordinator shared with `UnityRenderer`.
    /// Stored behind a `RwLock` so tearing down or recreating a thread-pinned renderer drops the
    /// old `AsyncReadbackHub` (and its `wgpu::Device` handle) on `"Unbound Render"` and installs
    /// the new hub cleanly on rebuild.
    readback_hub: std::sync::RwLock<Option<Arc<AsyncReadbackHub>>>,
    /// Coalesces non-blocking async readback polls posted onto a thread-pinned render worker so
    /// polling every frame never builds a backlog in `RenderQueue`.
    readback_poll_pending: Arc<std::sync::atomic::AtomicBool>,
    /// Set to `true` as soon as the host requests any readback of screen (`texture == 0`), so
    /// queued frames not yet executed on `"Unbound Render"` immediately disable direct-to-swapchain
    /// rendering and preserve exact offscreen screen pixels for `ReadPixels` / `ScreenCapture`.
    screen_readback_requested: Arc<std::sync::atomic::AtomicBool>,
    /// Each installed renderer has its own program generation. Replace the map
    /// on device recreation so even late writes by an old renderer are isolated.
    material_stream_masks: std::sync::RwLock<Option<MaterialStreamMasks>>,
    /// When true (headless runs without swapchain/VSync pacing), `poll_async_readbacks` flushes
    /// queued readbacks and waits for mapped staging copies so frame-to-frame readback timing is
    /// deterministic. Interactive windowed runs leave this false for non-blocking polling.
    deterministic_readback_poll: std::sync::atomic::AtomicBool,
    /// Per-mesh monotonic particle index cache so steady-state particle batches skip
    /// re-packing and re-uploading unchanged index buffers.
    particle_gpu_index_cache: Mutex<unbound_world::particle_mesh::ParticleGpuIndexCache>,
    has_particle_gpu_index_cache: std::sync::atomic::AtomicBool,
}

impl<R: Rendering> Backend<R> {
    fn material_needs_normal_tangent(&self, handle: u64) -> bool {
        if handle == 0 {
            return true;
        }
        let Ok(current) = self.material_stream_masks.read() else {
            return true;
        };
        current
            .as_ref()
            .and_then(|masks| masks.read().ok()?.get(&handle).copied())
            .is_none_or(|mask| (mask & crate::resources::VERTEX_STREAM_NT) != 0)
    }

    #[inline]
    fn invalidate_particle_index_cache(&self, handle: u64) {
        if handle != 0
            && self
                .has_particle_gpu_index_cache
                .load(std::sync::atomic::Ordering::Relaxed)
        {
            self.particle_gpu_index_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .invalidate(handle);
        }
    }
}

impl<R: Rendering> Default for Backend<R> {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            direct_renderer: Mutex::new(None),
            mode: std::sync::atomic::AtomicU8::new(MODE_THREADED),
            going_direct: Mutex::new(()),
            multithreaded: std::sync::OnceLock::new(),
            thread_pinned_presenter: std::sync::atomic::AtomicBool::new(false),
            submitted_gpu_frames: std::sync::atomic::AtomicU64::new(0),
            direct_staged_bytes: std::sync::atomic::AtomicUsize::new(0),
            staging_flusher: Mutex::new(None),
            #[cfg(target_os = "macos")]
            metal_timing: std::sync::RwLock::new(None),
            vulkan_timing: std::sync::RwLock::new(None),
            fence_completed: std::sync::RwLock::new(None),
            readback_hub: std::sync::RwLock::new(None),
            readback_poll_pending: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            screen_readback_requested: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            material_stream_masks: Default::default(),
            deterministic_readback_poll: std::sync::atomic::AtomicBool::new(false),
            particle_gpu_index_cache: Mutex::new(
                unbound_world::particle_mesh::ParticleGpuIndexCache::default(),
            ),
            has_particle_gpu_index_cache: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl<R: Rendering> Drop for Backend<R> {
    fn drop(&mut self) {
        let prev = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut inner.state, BackendState::Stopped)
        };
        // Release `Backend`-side clones of GPU handles (`readback_hub`, `staging_flusher`,
        // timing rings) BEFORE shutting down the worker so `"Unbound Render"` holds the last
        // strong reference and drops `wgpu::Device` / `EGLContext` on its owning thread.
        self.clear_shared_handles();
        match prev {
            BackendState::Threaded(worker) => worker.shutdown(),
            BackendState::Direct => {
                if let Some(mut renderer) = self
                    .direct_renderer
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    renderer.flush_deferred();
                }
            }
            BackendState::Pending | BackendState::Stopped => {}
        }
    }
}

impl GpuBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// A backend whose shaders are under `shader_roots` (Assets and package roots, then Unity's
    /// built-in shaders).
    pub fn with_shader_roots(shader_roots: Vec<PathBuf>) -> Self {
        Self::with_shader_roots_and_rules(
            shader_roots,
            Some(unbound_compat::ShaderKeywordRules::Unity6000_0),
        )
    }

    /// [`GpuBackend::with_shader_roots`] with explicit release compatibility `rules` (`None`
    /// keeps unmeasured release-family shader selection behavior).
    pub fn with_shader_roots_and_rules(
        shader_roots: Vec<PathBuf>,
        rules: Option<unbound_compat::ShaderKeywordRules>,
    ) -> Self {
        let backend = Self::default();
        let mut inner = backend.0.inner.lock().unwrap();
        inner.shader_roots = shader_roots;
        inner.shader_rules = rules;
        drop(inner);
        backend
    }

    /// Creates a backend seeded with an explicit [`Resolver`] (e.g. built from a precompiled
    /// `shaders.ushader` bundle on mobile).
    pub fn with_resolver(
        resolver: Resolver,
        rules: Option<unbound_compat::ShaderKeywordRules>,
    ) -> Self {
        let backend = Self::default();
        let mut inner = backend.0.inner.lock().unwrap();
        inner.shader_rules = rules;
        inner.resolver = Some(resolver);
        drop(inner);
        backend
    }

    /// Installs or replaces the pre-renderer [`Resolver`] (useful when a mobile bundle loads after
    /// `GpuBackend::new()`).
    pub fn set_resolver(&self, resolver: Resolver) {
        let mut inner = self.0.inner.lock().unwrap();
        inner.resolver = Some(resolver);
    }

    /// Permanently moves rendering onto the calling thread (zero render-thread spawn; ideal for
    /// single-threaded mobile CADisplayLink / Android NativeActivity render loops).
    pub fn enable_direct_mode(&self) {
        self.0.go_direct();
    }

    /// Whether the project's Unity release belongs to the measured `6000.0` family.
    pub fn rendering_measured(&self) -> bool {
        self.0.inner.lock().unwrap().shader_rules
            == Some(unbound_compat::ShaderKeywordRules::Unity6000_0)
    }

    /// The shader resolver for the renderer (the one that answered queries so far), under the
    /// built-in pipeline as a new one is: the pipeline tag among the pending commands reaches it
    /// in order when they run. `shader_roots` are used when the backend was made without any.
    pub fn take_resolver(&self, shader_roots: &[PathBuf]) -> Resolver {
        let mut inner = self.0.inner.lock().unwrap();
        if inner.resolver.is_none() && inner.shader_roots.is_empty() {
            inner.shader_roots = shader_roots.to_vec();
        }
        inner.resolver();
        let mut resolver = inner.resolver.take().expect("made above");
        resolver.set_pipeline("");
        resolver
    }

    /// Registers the GPU `(device, queue)` handles so bulk upload drains can commit and reclaim
    /// host-visible `wgpu` staging buffers before the first `EndFrame` submit. Skipped for OpenGL,
    /// which uploads directly without a Vulkan/Metal/DX12 staging belt.
    pub fn set_gpu_upload_flusher(
        &self,
        device: wgpu::Device,
        queue: wgpu::Queue,
        backend: wgpu::Backend,
    ) {
        let next: Option<Arc<dyn Fn() + Send + Sync>> = if backend == wgpu::Backend::Gl {
            None
        } else {
            Some(Arc::new(move || {
                let idx = queue.submit(std::iter::empty());
                let _ = device.poll(wgpu::PollType::Wait {
                    submission_index: Some(idx),
                    timeout: None,
                });
            }))
        };
        let prev = {
            let mut slot = self
                .0
                .staging_flusher
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *slot, next)
        };
        drop(prev);
    }

    /// Configures whether `poll_async_readbacks` deterministically flushes and waits for mapped
    /// readbacks (enabled for headless runs with no swapchain pacing; disabled in interactive mode).
    pub fn set_deterministic_readback_poll(&self, enabled: bool) {
        self.0
            .deterministic_readback_poll
            .store(enabled, std::sync::atomic::Ordering::Release);
    }

    /// Hands the backend its renderer, drains what waited for it, and starts the render thread.
    pub fn install(&self, renderer: UnityRenderer) {
        unbound_plugin_api::while_rendering(|| self.0.install(renderer));
    }

    /// Spawns `"Unbound Render"`, runs `init` exclusively on that thread to create the GPU
    /// device/surface/presenter/`UnityRenderer` (so thread-affine `EGLContext`s are never bound
    /// on the calling thread), drains pending uploads/commands on `"Unbound Render"`, and leaves
    /// the presenter owned on `"Unbound Render"` for automatic end-of-frame presentation and
    /// synchronous lifecycle barriers.
    pub fn install_on_render_thread<M, E, F>(&self, init: F) -> Result<M, E>
    where
        M: Send + 'static,
        E: Send + 'static,
        F: FnOnce() -> Result<
                (
                    UnityRenderer,
                    Box<dyn RenderThreadPresenter<UnityRenderer>>,
                    M,
                ),
                E,
            > + Send
            + 'static,
    {
        self.0.install_on_render_thread(init)
    }

    /// Runs `op` synchronously on `"Unbound Render"` in strict FIFO order with mutable access to
    /// both [`UnityRenderer`] and the installed [`RenderThreadPresenter`] (if any).
    ///
    /// Uses non-frame `RenderQueue::push()`, so it never blocks on
    /// `in_flight_frames >= MAX_IN_FLIGHT_FRAMES` and cleanly drains any in-flight frames first
    /// (used for Android `SuspendSurface` / `RecreateSurface` lifecycle barriers).
    pub fn call_with_presenter<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut UnityRenderer, Option<&mut dyn RenderThreadPresenter<UnityRenderer>>) -> T
        + Send
        + 'static,
    ) -> Option<T> {
        self.0.call_with_presenter(op)
    }

    /// Enqueues `op` asynchronously onto `"Unbound Render"` in strict FIFO order (used for
    /// non-blocking presenter updates such as `Resize`).
    pub fn post_with_presenter(
        &self,
        op: impl FnOnce(&mut UnityRenderer, Option<&mut dyn RenderThreadPresenter<UnityRenderer>>)
        + Send
        + 'static,
    ) -> bool {
        self.0.post_with_presenter(op)
    }

    /// Drains all queued work on `"Unbound Render"`, tears down the presenter's swapchain surface
    /// before dropping `UnityRenderer`/device on `"Unbound Render"`, joins the thread, and resets
    /// the backend to `Pending` so a future device creation can cleanly reinstall.
    pub fn shutdown_render_thread(&self) {
        self.0.shutdown_to_pending();
    }

    /// Returns the shared atomic flag flipped to `true` as soon as any screen (`texture == 0`)
    /// readback is requested, so render-thread presenters can switch queued frames onto the
    /// offscreen screen ring before they execute.
    pub fn screen_readback_requested(&self) -> Arc<std::sync::atomic::AtomicBool> {
        Arc::clone(&self.0.screen_readback_requested)
    }

    /// Waits until every upload and command submitted before this call has finished executing on
    /// the render thread (for frame-exact screenshots/snapshots, plugin context handoff, and
    /// clean shutdown).
    pub fn flush(&self) {
        self.0.flush();
    }
}

struct PendingReplay {
    folded_pre: Option<CommandBatch>,
    folded_post: Option<CommandBatch>,
    items: Vec<Pending>,
}

fn drain_pending_onto_renderer<R: Rendering>(
    renderer: &mut R,
    replay: PendingReplay,
    staging_flusher: Option<&(dyn Fn() + Send + Sync)>,
) {
    let mut staged_bytes: usize = 0;
    if let Some(pre) = replay.folded_pre {
        renderer.execute(pre);
    }
    // Phase 1: replay all surviving uploads before any retained command batches so superseded
    // textures, meshes, and materials always exist when retained commands reference them.
    let mut deferred_commands_and_warmups = Vec::new();
    for pending in replay.items {
        match pending {
            Pending::Upload(u) => {
                let bytes = upload_staging_bytes(&u);
                renderer.apply(u);
                staged_bytes = staged_bytes.saturating_add(bytes);
                if staged_bytes >= UPLOAD_STAGING_FLUSH_BYTES {
                    renderer.flush_upload_staging();
                    if let Some(flush) = staging_flusher {
                        flush();
                    }
                    staged_bytes = 0;
                }
            }
            other @ (Pending::Commands(_) | Pending::Warmup(_)) => {
                deferred_commands_and_warmups.push(other);
            }
            Pending::Tombstone => {}
        }
    }
    // Phase 2: replay folded texture-dependent commands (SetShadowSamplingMode) AFTER queued
    // texture uploads and BEFORE retained command batches so newer frames still win.
    if let Some(post) = replay.folded_post {
        renderer.execute(post);
    }
    // Phase 3: replay retained command batches and warmups in original order.
    for pending in deferred_commands_and_warmups {
        match pending {
            Pending::Commands(c) => {
                let has_end_frame = c.iter().any(|cmd| matches!(cmd, Command::EndFrame));
                renderer.execute(c);
                if has_end_frame {
                    staged_bytes = 0;
                }
            }
            Pending::Warmup(request) => {
                renderer
                    .shader_warmup(request)
                    .unwrap_or_else(|why| panic!("startup shader warm-up failed: {why}"));
            }
            Pending::Upload(_) | Pending::Tombstone => {}
        }
    }
    if staged_bytes > 0 {
        renderer.flush_upload_staging();
        if let Some(flush) = staging_flusher {
            flush();
        }
    }
}

struct RendererSharedHandles {
    #[cfg(target_os = "macos")]
    metal_timing: Option<Arc<crate::executor::metal_timing::MetalGpuTimingRing>>,
    vulkan_timing: Option<Arc<crate::executor::vulkan_timing::VulkanGpuTimingRing>>,
    fence_completed: Option<Arc<std::sync::atomic::AtomicU64>>,
    readback_hub: Option<Arc<AsyncReadbackHub>>,
    material_stream_masks: Option<MaterialStreamMasks>,
}

impl RendererSharedHandles {
    fn from_renderer<R: Rendering>(renderer: &R) -> Self {
        Self {
            #[cfg(target_os = "macos")]
            metal_timing: renderer.metal_timing_ring(),
            vulkan_timing: renderer.vulkan_timing_ring(),
            fence_completed: renderer.graphics_fence_completed_atomic(),
            readback_hub: renderer.readback_hub(),
            material_stream_masks: renderer.material_stream_masks(),
        }
    }
}

impl<R: Rendering> Backend<R> {
    fn readback_hub(&self) -> Option<Arc<AsyncReadbackHub>> {
        self.readback_hub
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn register_shared_handles(&self, handles: RendererSharedHandles) {
        #[cfg(target_os = "macos")]
        {
            *self.metal_timing.write().unwrap_or_else(|e| e.into_inner()) = handles.metal_timing;
        }
        *self
            .vulkan_timing
            .write()
            .unwrap_or_else(|e| e.into_inner()) = handles.vulkan_timing;
        *self
            .fence_completed
            .write()
            .unwrap_or_else(|e| e.into_inner()) = handles.fence_completed;
        *self.readback_hub.write().unwrap_or_else(|e| e.into_inner()) = handles.readback_hub;
        self.readback_poll_pending
            .store(false, std::sync::atomic::Ordering::Release);
        *self
            .material_stream_masks
            .write()
            .unwrap_or_else(|e| e.into_inner()) = handles.material_stream_masks;
    }

    fn clear_shared_handles(&self) {
        #[cfg(target_os = "macos")]
        {
            *self.metal_timing.write().unwrap_or_else(|e| e.into_inner()) = None;
        }
        *self
            .vulkan_timing
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .fence_completed
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self.readback_hub.write().unwrap_or_else(|e| e.into_inner()) = None;
        self.readback_poll_pending
            .store(false, std::sync::atomic::Ordering::Release);
        *self
            .material_stream_masks
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .staging_flusher
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn take_pending_replay(inner: &mut Inner<R>) -> PendingReplay {
        let (folded_pre, folded_post) = inner.pending_state.take_replay_batches();
        let items = std::mem::take(&mut inner.pending);
        inner.clear_pending_indices();
        PendingReplay {
            folded_pre,
            folded_post,
            items,
        }
    }

    /// Runs what waited for the renderer, in order, then either starts the render thread or
    /// installs the renderer directly into the main-thread slot if `go_direct()` already ran.
    fn install(&self, mut renderer: R) {
        let handles = RendererSharedHandles::from_renderer(&renderer);
        let _switching = self.going_direct.lock().unwrap_or_else(|e| e.into_inner());
        self.register_shared_handles(handles);
        let staging_flusher = self
            .staging_flusher
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut inner = self.inner.lock().unwrap();
        let replay = Self::take_pending_replay(&mut inner);
        drain_pending_onto_renderer(&mut renderer, replay, staging_flusher.as_deref());
        if self.is_direct() {
            *self
                .direct_renderer
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(Box::new(renderer));
            inner.state = BackendState::Direct;
            self.mode
                .store(MODE_DIRECT_ACTIVE, std::sync::atomic::Ordering::Release);
        } else {
            inner.state = BackendState::Threaded(Worker::spawn(renderer, staging_flusher));
        }
    }

    /// Spawns `"Unbound Render"`, runs `init` on that thread to build `(renderer, presenter, meta)`,
    /// transitions `BackendState` to `Threaded`, drains pending items on `"Unbound Render"`, and
    /// enters the render loop.
    fn install_on_render_thread<M, E, F>(&self, init: F) -> Result<M, E>
    where
        M: Send + 'static,
        E: Send + 'static,
        F: FnOnce() -> Result<(R, Box<dyn RenderThreadPresenter<R>>, M), E> + Send + 'static,
    {
        let _switching = self.going_direct.lock().unwrap_or_else(|e| e.into_inner());
        self.shutdown_worker_locked();
        debug_assert!(
            !self.is_direct(),
            "install_on_render_thread must not be called when direct mode is enabled"
        );
        let _ = self.multithreaded.set(true);
        self.thread_pinned_presenter
            .store(true, std::sync::atomic::Ordering::Release);

        let queue = RenderQueue::new();
        let worker_queue = Arc::clone(&queue);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(M, RendererSharedHandles), E>>(1);
        let (go_tx, go_rx) =
            mpsc::sync_channel::<(PendingReplay, Option<Arc<dyn Fn() + Send + Sync>>)>(1);
        let (drained_tx, drained_rx) = mpsc::sync_channel::<()>(1);

        let handle = std::thread::Builder::new()
            .name("Unbound Render".into())
            .spawn(move || {
                let (mut renderer, mut presenter, meta) = match init() {
                    Ok(v) => v,
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                        return;
                    }
                };
                let handles = RendererSharedHandles::from_renderer(&renderer);
                if ready_tx.send(Ok((meta, handles))).is_err() {
                    presenter.on_before_renderer_drop();
                    drop(renderer);
                    drop(presenter);
                    return;
                }
                let Ok((replay, staging_flusher)) = go_rx.recv() else {
                    presenter.on_before_renderer_drop();
                    drop(renderer);
                    drop(presenter);
                    return;
                };
                let _close_on_exit = CloseOnDrop(Arc::clone(&worker_queue));
                let run = std::panic::AssertUnwindSafe(move || {
                    unbound_plugin_api::while_rendering(|| {
                        drain_pending_onto_renderer(
                            &mut renderer,
                            replay,
                            staging_flusher.as_deref(),
                        );
                    });
                    let _ = drained_tx.send(());
                    Worker::serve(
                        &worker_queue,
                        renderer,
                        Some(presenter),
                        staging_flusher.as_deref(),
                    );
                });
                if let Err(panic) = std::panic::catch_unwind(run) {
                    let message = panic
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| panic.downcast_ref::<String>().cloned())
                        .unwrap_or_default();
                    tracing::error!("the render thread panicked: {message}");
                    eprintln!("Unbound: the render thread panicked: {message}");
                    std::process::abort();
                }
            })
            .expect("failed to spawn Unbound Render thread");

        let (meta, handles) = match ready_rx.recv() {
            Ok(Ok(ok)) => ok,
            Ok(Err(err)) => {
                let _ = handle.join();
                self.thread_pinned_presenter
                    .store(false, std::sync::atomic::Ordering::Release);
                return Err(err);
            }
            Err(_) => {
                self.thread_pinned_presenter
                    .store(false, std::sync::atomic::Ordering::Release);
                match handle.join() {
                    Err(payload) => std::panic::resume_unwind(payload),
                    Ok(()) => panic!("Unbound Render thread exited before reporting init status"),
                }
            }
        };

        self.register_shared_handles(handles);
        let staging_flusher = self
            .staging_flusher
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let worker = Arc::new(Worker {
            queue,
            join: Mutex::new(Some(handle)),
        });
        let replay = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let replay = Self::take_pending_replay(&mut inner);
            inner.state = BackendState::Threaded(Arc::clone(&worker));
            replay
        };
        if go_tx.send((replay, staging_flusher)).is_ok() {
            let _ = drained_rx.recv();
        }
        Ok(meta)
    }

    fn call_with_presenter<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut R, Option<&mut dyn RenderThreadPresenter<R>>) -> T + Send + 'static,
    ) -> Option<T> {
        let worker = self.worker()?;
        worker.call_with_presenter(op)
    }

    fn post_with_presenter(
        &self,
        op: impl FnOnce(&mut R, Option<&mut dyn RenderThreadPresenter<R>>) + Send + 'static,
    ) -> bool {
        let Some(worker) = self.worker() else {
            return false;
        };
        worker.post_with_presenter(op)
    }

    fn shutdown_to_pending(&self) {
        let _switching = self.going_direct.lock().unwrap_or_else(|e| e.into_inner());
        self.shutdown_worker_locked();
    }

    fn shutdown_worker_locked(&self) {
        let prev = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            match &inner.state {
                BackendState::Threaded(_) => {
                    std::mem::replace(&mut inner.state, BackendState::Pending)
                }
                _ => return,
            }
        };
        // Release `Backend`-held GPU clones (`readback_hub`, `staging_flusher`, timing rings)
        // BEFORE `worker.shutdown()` so `"Unbound Render"` drops the last `wgpu::Device` /
        // `EGLContext` references on its own thread before joining.
        self.clear_shared_handles();
        if let BackendState::Threaded(worker) = prev {
            worker.shutdown();
        }
        self.thread_pinned_presenter
            .store(false, std::sync::atomic::Ordering::Release);
        self.screen_readback_requested
            .store(false, std::sync::atomic::Ordering::Release);
    }

    fn has_thread_pinned_presenter(&self) -> bool {
        self.thread_pinned_presenter
            .load(std::sync::atomic::Ordering::Acquire)
    }

    fn is_direct(&self) -> bool {
        self.mode.load(std::sync::atomic::Ordering::Acquire) != MODE_THREADED
    }

    fn is_direct_active(&self) -> bool {
        self.mode.load(std::sync::atomic::Ordering::Acquire) == MODE_DIRECT_ACTIVE
    }

    fn with_direct<T>(&self, op: impl FnOnce(&mut R) -> T) -> Option<T> {
        let mut guard = self
            .direct_renderer
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let renderer = guard.as_deref_mut()?;
        Some(op(renderer))
    }

    /// Waits for any in-flight `go_direct()` transition to finish, then runs `op` on the direct
    /// slot if direct mode is active.
    fn fallback_direct_after_closed<T>(&self, op: impl FnOnce(&mut R) -> T) -> Option<T> {
        let _switching = self.going_direct.lock().unwrap_or_else(|e| e.into_inner());
        drop(_switching);
        if self.is_direct_active() {
            self.with_direct(op)
        } else {
            None
        }
    }

    fn is_installed(&self) -> bool {
        if self.is_direct_active() {
            return true;
        }
        matches!(
            self.inner.lock().unwrap().state,
            BackendState::Threaded(_) | BackendState::Direct
        )
    }

    fn worker(&self) -> Option<Arc<Worker<R>>> {
        match &self.inner.lock().unwrap().state {
            BackendState::Threaded(w) => Some(Arc::clone(w)),
            _ => None,
        }
    }

    fn flush(&self) {
        if self.is_direct_active() {
            let _ = self.with_direct(|r| r.flush_deferred());
            return;
        }
        let worker = {
            let inner = self.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(w) => Arc::clone(w),
                BackendState::Direct => {
                    drop(inner);
                    let _ = self.with_direct(|r| r.flush_deferred());
                    return;
                }
                BackendState::Pending | BackendState::Stopped => return,
            }
        };
        if !worker.flush() {
            let _ = self.fallback_direct_after_closed(|r| r.flush_deferred());
        }
    }

    fn record_direct_staged_bytes(&self, r: &mut R, bytes: usize) {
        if bytes > 0 {
            let prev = self
                .direct_staged_bytes
                .fetch_add(bytes, std::sync::atomic::Ordering::AcqRel);
            if prev.saturating_add(bytes) >= UPLOAD_STAGING_FLUSH_BYTES {
                r.flush_upload_staging();
                let flusher = self
                    .staging_flusher
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let Some(flush) = flusher {
                    flush();
                }
                self.direct_staged_bytes
                    .store(0, std::sync::atomic::Ordering::Release);
            }
        }
    }

    fn apply_direct_upload(&self, r: &mut R, upload: Upload) {
        let bytes = upload_staging_bytes(&upload);
        r.apply(upload);
        self.record_direct_staged_bytes(r, bytes);
    }

    fn try_upload_mesh_deformed_native(&self, handle: u64, skin_output_id: u64) -> bool {
        if self.is_direct_active() {
            return self
                .with_direct(|r| {
                    let Some(bytes) = r.try_apply_mesh_deformed_native(handle, skin_output_id)
                    else {
                        return false;
                    };
                    self.record_direct_staged_bytes(r, bytes);
                    true
                })
                .unwrap_or(false);
        }
        let Some(snapshot) = unbound_world::skinning::snapshot_deformed_output(skin_output_id)
        else {
            return false;
        };
        if unbound_world::sprite_batch::has_cached_meshes()
            && let Ok(mut cache) = unbound_world::sprite_batch::global_cache().write()
        {
            cache.update_mesh_deformed(
                handle,
                &snapshot.positions,
                &snapshot.normals,
                &snapshot.tangents,
            );
        }
        self.upload(Upload::UploadMeshDeformedNative { handle, snapshot });
        true
    }

    fn upload(&self, upload: Upload) {
        if self.is_direct_active() {
            let _ = self.with_direct(|r| self.apply_direct_upload(r, upload));
            return;
        }
        let worker = {
            let mut inner = self.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(worker) => Arc::clone(worker),
                BackendState::Direct => {
                    drop(inner);
                    let _ = self.with_direct(|r| self.apply_direct_upload(r, upload));
                    return;
                }
                BackendState::Pending => {
                    inner.push_pending_upload(upload);
                    return;
                }
                BackendState::Stopped => return,
            }
        };
        if let Err(RenderMsg::Upload(upload)) = worker.queue.push(RenderMsg::Upload(upload)) {
            let _ = self.fallback_direct_after_closed(|r| self.apply_direct_upload(r, upload));
        }
    }

    /// A command batch: queued for the render thread, or run directly on the caller once direct
    /// (a batch with a plugin event retires the render thread first).
    fn submit(&self, commands: CommandBatch) {
        let end_frames = commands
            .iter()
            .filter(|c| matches!(c, Command::EndFrame))
            .count();
        if end_frames > 0 {
            self.submitted_gpu_frames
                .fetch_add(end_frames as u64, std::sync::atomic::Ordering::Release);
        }
        // A plugin event, also one waiting for the device: the plugin works with it from now on
        // (multithreaded: on the render thread, as the batch's other commands).
        if !self.multithreaded() && commands.iter().any(|c| matches!(c, Command::Plugin(_))) {
            self.go_direct();
        }
        if self.is_direct_active() {
            unbound_plugin_api::while_rendering(|| {
                let _ = self.with_direct(|r| r.execute(commands));
            });
            if end_frames > 0 {
                self.direct_staged_bytes
                    .store(0, std::sync::atomic::Ordering::Release);
            }
            return;
        }
        let worker = {
            let mut inner = self.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(w) => Arc::clone(w),
                BackendState::Direct => {
                    drop(inner);
                    unbound_plugin_api::while_rendering(|| {
                        let _ = self.with_direct(|r| r.execute(commands));
                    });
                    if end_frames > 0 {
                        self.direct_staged_bytes
                            .store(0, std::sync::atomic::Ordering::Release);
                    }
                    return;
                }
                BackendState::Pending => {
                    inner.push_pending_commands(commands);
                    return;
                }
                BackendState::Stopped => return,
            }
        };
        if let Err(commands) = worker.queue.push_commands(commands, end_frames) {
            unbound_plugin_api::while_rendering(|| {
                let _ = self.fallback_direct_after_closed(|r| r.execute(commands));
            });
            if end_frames > 0 {
                self.direct_staged_bytes
                    .store(0, std::sync::atomic::Ordering::Release);
            }
        }
    }

    /// Submits an encoded command stream for asynchronous decoding on the render thread whenever
    /// the background render worker is active (not direct). Returns `false` when direct execution
    /// or deferred startup queuing requires synchronous parsing on the caller thread.
    fn submit_raw(&self, bytes: &[u8], end_frames: usize) -> bool {
        if self.is_direct() {
            return false;
        }
        let worker = {
            let inner = self.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(w) => Arc::clone(w),
                _ => return false,
            }
        };
        if end_frames > 0 {
            self.submitted_gpu_frames
                .fetch_add(end_frames as u64, std::sync::atomic::Ordering::Release);
        }
        let mut owned = acquire_raw_command_buffer(bytes.len());
        owned.extend_from_slice(bytes);
        if !worker.queue.push_raw_commands(owned, end_frames) {
            if end_frames > 0 {
                self.submitted_gpu_frames
                    .fetch_sub(end_frames as u64, std::sync::atomic::Ordering::Release);
            }
            return false;
        }
        true
    }

    /// Executes a synchronous closure on the renderer (directly on the main-thread slot once
    /// direct, or queued onto the render thread otherwise). Returns `None` if the renderer is not
    /// installed yet or has stopped.
    fn call<T: Send + 'static>(&self, op: impl FnOnce(&mut R) -> T + Send + 'static) -> Option<T> {
        if self.is_direct_active() {
            return self.with_direct(op);
        }
        let worker = {
            let inner = self.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(w) => Arc::clone(w),
                BackendState::Direct => {
                    drop(inner);
                    return self.with_direct(op);
                }
                BackendState::Pending | BackendState::Stopped => return None,
            }
        };
        match worker.call(op) {
            Ok(result) => result,
            Err(op) => self.fallback_direct_after_closed(|r| op(r)),
        }
    }

    /// Like [`Backend::call`], distinguishing not-yet-installed from stopped.
    fn call_if_up<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut R) -> T + Send + 'static,
    ) -> Result<T, String> {
        if self.is_direct_active() {
            return self
                .with_direct(op)
                .ok_or_else(|| "the renderer has stopped".to_string());
        }
        let worker = {
            let inner = self.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(w) => Arc::clone(w),
                BackendState::Direct => {
                    drop(inner);
                    return self
                        .with_direct(op)
                        .ok_or_else(|| "the renderer has stopped".to_string());
                }
                BackendState::Pending => return Err("the renderer is not up yet".to_string()),
                BackendState::Stopped => return Err("the renderer has stopped".to_string()),
            }
        };
        match worker.call(op) {
            Ok(result) => result.ok_or_else(|| "the renderer has stopped".to_string()),
            Err(op) => self
                .fallback_direct_after_closed(|r| op(r))
                .ok_or_else(|| "the renderer has stopped".to_string()),
        }
    }

    fn enqueue_async_readback(&self, req: AsyncReadbackRequest) -> bool {
        if self.is_direct_active() {
            return self
                .with_direct(|r| r.enqueue_async_readback(req))
                .is_some();
        }
        let worker = {
            let inner = self.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(w) => Arc::clone(w),
                BackendState::Direct => {
                    drop(inner);
                    return self
                        .with_direct(|r| r.enqueue_async_readback(req))
                        .is_some();
                }
                BackendState::Pending | BackendState::Stopped => return false,
            }
        };
        match worker.queue.push(RenderMsg::AsyncReadback(req)) {
            Ok(()) => true,
            Err(RenderMsg::AsyncReadback(req)) => self
                .fallback_direct_after_closed(|r| r.enqueue_async_readback(req))
                .is_some(),
            Err(_) => unreachable!(),
        }
    }

    fn flush_deferred_async(&self) {
        if self.is_direct_active() {
            let _ = self.with_direct(|r| r.flush_deferred());
            return;
        }
        let worker = {
            let inner = self.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(w) => Arc::clone(w),
                BackendState::Direct => {
                    drop(inner);
                    let _ = self.with_direct(|r| r.flush_deferred());
                    return;
                }
                BackendState::Pending | BackendState::Stopped => return,
            }
        };
        if worker.queue.push(RenderMsg::FlushDeferred).is_err() {
            let _ = self.fallback_direct_after_closed(|r| r.flush_deferred());
        }
    }

    /// Native device work on the renderer (a native pointer handed to a plugin): on the caller,
    /// direct from now on (outside `-force-gfx-mt`). None without a renderer or when it stopped.
    fn lend<T>(&self, op: impl FnOnce(&mut R) -> T) -> Option<T> {
        debug_assert!(
            !self.has_thread_pinned_presenter(),
            "Backend::lend must not migrate a thread-pinned renderer off its owning render thread"
        );
        if !self.is_installed() {
            return None;
        }
        // Multithreaded, a native pointer only waits for the render thread (Unity 6000.0
        // Texture.GetNativeTexturePtr: "will synchronize with the rendering thread").
        if !self.multithreaded() {
            self.go_direct();
        }
        if self.is_direct_active() {
            return self.with_direct(|r| {
                r.flush_deferred();
                op(r)
            });
        }
        let worker = self.worker()?;
        worker.with_renderer_on_caller(|r| {
            r.flush_deferred();
            op(r)
        })
    }

    /// A plugin loading, queried or shutting down: rendering runs on the game thread from now
    /// on, and on OpenGL Core the work runs with the plugins' context current.
    fn plugin_context(&self, work: &mut dyn FnMut()) {
        if self.multithreaded() {
            // The callbacks already issued run before the plugin's own work.
            self.flush();
        } else {
            self.go_direct();
        }
        // Only OpenGL Core has a context of the plugins' to make current (the other devices'
        // plugins use the device's own interface): the work alone elsewhere. Likewise, before any
        // renderer or GPU device has been started (e.g. deferred `RenderMode::OnDemand` / `None`),
        // skip `gl_interop::with` so native plugin load/unload cannot spuriously initialize OpenGL.
        if (!self.is_installed() && !crate::device::is_started())
            || unbound_graphics::current_device() != unbound_compat::GraphicsDevice::OpenGLCore
        {
            return work();
        }
        // Flush any queued texture/target uploads before the plugin inspects the GL share group.
        self.flush();
        // The renderer is not held meanwhile: the plugin may call back into the engine.
        let mut ran = false;
        let _ = crate::gl_interop::with(|_| {
            ran = true;
            work();
        });
        if !ran {
            work();
        }
    }

    fn multithreaded(&self) -> bool {
        if let Some(&latched) = self.multithreaded.get() {
            return latched;
        }
        match forced_multithreading() {
            Some(enabled) => *self.multithreaded.get_or_init(|| enabled),
            None => false,
        }
    }

    /// Permanently moves rendering onto the calling game thread: drains every previously queued
    /// item, retires and joins the render thread, and stores the renderer in `direct_renderer`.
    fn go_direct(&self) {
        if self.has_thread_pinned_presenter() {
            return;
        }
        let _ = self.multithreaded.set(false);
        if self.is_direct() {
            return;
        }
        let _switching = self.going_direct.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_direct() || self.has_thread_pinned_presenter() {
            return;
        }
        let worker = {
            let inner = self.inner.lock().unwrap();
            match &inner.state {
                BackendState::Pending => {
                    self.mode
                        .store(MODE_DIRECT_PENDING, std::sync::atomic::Ordering::Release);
                    return;
                }
                BackendState::Direct => {
                    self.mode
                        .store(MODE_DIRECT_ACTIVE, std::sync::atomic::Ordering::Release);
                    return;
                }
                BackendState::Stopped => return,
                BackendState::Threaded(w) => Arc::clone(w),
            }
        };
        if let Some(renderer) = worker.retire() {
            *self
                .direct_renderer
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(renderer);
            let mut inner = self.inner.lock().unwrap();
            inner.state = BackendState::Direct;
            self.mode
                .store(MODE_DIRECT_ACTIVE, std::sync::atomic::Ordering::Release);
        } else {
            self.inner.lock().unwrap().state = BackendState::Stopped;
        }
    }
}

impl RenderBackend for GpuBackend {
    fn upload_mesh(&self, handle: u64, mesh: owned::Mesh) {
        self.0.invalidate_particle_index_cache(handle);
        self.0.upload(Upload::UploadMesh(handle, mesh));
    }

    fn supports_prepacked_mesh(&self) -> bool {
        true
    }

    fn particle_gpu_index_cache(
        &self,
    ) -> Option<&std::sync::Mutex<unbound_world::particle_mesh::ParticleGpuIndexCache>> {
        self.0
            .has_particle_gpu_index_cache
            .store(true, std::sync::atomic::Ordering::Relaxed);
        Some(&self.0.particle_gpu_index_cache)
    }

    fn material_needs_normal_tangent(&self, handle: u64) -> bool {
        self.0.material_needs_normal_tangent(handle)
    }

    fn upload_mesh_prepacked(&self, handle: u64, mesh: owned::PrepackedMesh) {
        if !mesh.indices_unchanged {
            self.0.invalidate_particle_index_cache(handle);
        }
        self.0.upload(Upload::UploadMeshPrepacked(handle, mesh));
    }

    fn upload_meshes_prepacked_batch(&self, meshes: Vec<(u64, owned::PrepackedMesh)>) {
        if !meshes.is_empty() {
            if self
                .0
                .has_particle_gpu_index_cache
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                for (handle, mesh) in &meshes {
                    if !mesh.indices_unchanged && mesh.index_pattern_tag == 0 {
                        self.0.invalidate_particle_index_cache(*handle);
                    }
                }
            }
            self.0.upload(Upload::UploadMeshPrepackedBatch(meshes));
        }
    }

    fn upload_mesh_deformed(
        &self,
        handle: u64,
        positions: Vec<crate::protocol::Vector3>,
        normals: Vec<crate::protocol::Vector3>,
        tangents: Vec<crate::protocol::Vector4>,
    ) {
        self.0.upload(Upload::UploadMeshDeformed {
            handle,
            positions,
            normals,
            tangents,
        });
    }

    fn upload_mesh_deformed_native(&self, handle: u64, skin_output_id: u64) -> bool {
        self.0
            .try_upload_mesh_deformed_native(handle, skin_output_id)
    }

    fn release_mesh(&self, handle: u64) {
        self.0.invalidate_particle_index_cache(handle);
        self.0.upload(Upload::ReleaseMesh(handle));
    }

    fn upload_texture(&self, handle: u64, texture: owned::Texture) {
        self.0.upload(Upload::UploadTexture(handle, texture));
    }

    fn release_texture(&self, handle: u64) {
        self.0.upload(Upload::ReleaseTexture(handle));
    }

    fn texture_mip_bias(&self, handle: u64, bias: f32) {
        self.0.upload(Upload::TextureMipBias(handle, bias));
    }

    fn texture_sampler(&self, handle: u64, properties: [i32; 5]) {
        self.0.upload(Upload::TextureSampler(handle, properties));
    }

    fn texture_mip_limit(&self, handle: u64, max_drop: u32, fixed: bool) {
        self.0
            .upload(Upload::TextureMipLimit(handle, max_drop, fixed));
    }

    fn update_material(&self, handle: u64, material: owned::Material) {
        self.0.upload(Upload::UpdateMaterial(handle, material));
    }

    fn release_material(&self, handle: u64) {
        self.0.upload(Upload::ReleaseMaterial(handle));
    }

    fn submit_commands(&self, commands: CommandBatch) {
        // The game thread keeps the plugins' OpenGL context current between script calls.
        crate::gl_interop::mark_render_thread();
        self.0.submit(commands);
    }

    fn submit_raw_commands(&self, bytes: &[u8], end_frames: usize) -> bool {
        crate::gl_interop::mark_render_thread();
        self.0.submit_raw(bytes, end_frames)
    }

    fn flush_commands(&self) {
        self.0.flush();
    }

    fn read_buffer(&self, buffer: u64, offset: u64, size: u64) -> Option<Vec<u8>> {
        self.0.call(move |r| r.read_buffer(buffer, offset, size))?
    }

    fn read_buffer_async(&self, buffer: u64, offset: u64, size: u64) -> u64 {
        if !self.0.is_installed() {
            return 0;
        }
        let Some(hub) = self.0.readback_hub() else {
            return 0;
        };
        let id = hub.allocate_queued();
        let req = AsyncReadbackRequest::Buffer {
            id,
            handle: buffer,
            offset,
            size,
        };
        if !self.0.enqueue_async_readback(req) {
            hub.cancel(id);
            return 0;
        }
        id
    }

    fn read_texture_async(
        &self,
        texture: u64,
        mip: u32,
        layer: u32,
        rect: [i32; 4],
        options: TextureReadOptions,
    ) -> u64 {
        if !self.0.is_installed() {
            return 0;
        }
        if texture == 0 {
            self.0
                .screen_readback_requested
                .store(true, std::sync::atomic::Ordering::Release);
        }
        let Some(hub) = self.0.readback_hub() else {
            return 0;
        };
        let id = hub.allocate_queued();
        let req = AsyncReadbackRequest::Texture {
            id,
            texture,
            mip,
            layer,
            rect,
            options,
        };
        if !self.0.enqueue_async_readback(req) {
            hub.cancel(id);
            return 0;
        }
        id
    }

    fn poll_async_readbacks(&self) {
        let Some(hub) = self.0.readback_hub() else {
            return;
        };
        let deterministic = self
            .0
            .deterministic_readback_poll
            .load(std::sync::atomic::Ordering::Acquire);
        if self.0.has_thread_pinned_presenter() {
            // Keep all `wgpu::Device::poll` calls strictly on `"Unbound Render"` so a thread-
            // affine EGL context is never touched from `android_main`. The common idle path
            // (no queued or mapped readbacks) stays wait-free with two atomic loads.
            if !hub.has_queued() && !hub.has_mapped() {
                return;
            }
            if deterministic {
                let _ = self.0.call(move |r| {
                    r.flush_deferred();
                    hub.poll_wait_mapped();
                });
                return;
            }
            if !self
                .0
                .readback_poll_pending
                .swap(true, std::sync::atomic::Ordering::AcqRel)
            {
                let pending_flag = Arc::clone(&self.0.readback_poll_pending);
                if !self.0.post_with_presenter(move |r, _| {
                    pending_flag.store(false, std::sync::atomic::Ordering::Release);
                    r.flush_deferred();
                    hub.poll_nonblocking();
                }) {
                    self.0
                        .readback_poll_pending
                        .store(false, std::sync::atomic::Ordering::Release);
                }
            }
            return;
        }
        if deterministic {
            if hub.has_queued() {
                self.0.flush();
            }
            hub.poll_wait_mapped();
            return;
        }
        if hub.has_queued() {
            self.0.flush_deferred_async();
        }
        hub.poll_nonblocking();
    }

    fn try_take_async_readback(&self, id: u64) -> AsyncReadbackPoll {
        let Some(hub) = self.0.readback_hub() else {
            return AsyncReadbackPoll::Error;
        };
        if self.0.has_thread_pinned_presenter() {
            // Pending / Ready / Error states are pure CPU checks; only a completed `Mapped`
            // staging buffer needs `get_mapped_range` + `unmap` on `"Unbound Render"`.
            if let Some(poll) = hub.try_take_cpu_only(id) {
                return poll;
            }
            return self
                .0
                .call(move |_r| hub.try_take(id))
                .unwrap_or(AsyncReadbackPoll::Error);
        }
        hub.try_take(id)
    }

    fn wait_async_readback(&self, id: u64) -> Option<Vec<u8>> {
        let hub = self.0.readback_hub()?;
        if self.0.has_thread_pinned_presenter() {
            match hub.try_take_cpu_only(id) {
                Some(AsyncReadbackPoll::Ready(bytes)) => return Some(bytes),
                Some(AsyncReadbackPoll::Error) => return None,
                Some(AsyncReadbackPoll::Pending) | None => {}
            }
            return self
                .0
                .call(move |r| {
                    hub.wait(id, || {
                        r.flush_deferred();
                    })
                })
                .flatten();
        }
        hub.wait(id, || {
            self.0.flush();
        })
    }

    fn cancel_async_readback(&self, id: u64) {
        let Some(hub) = self.0.readback_hub() else {
            return;
        };
        if self.0.has_thread_pinned_presenter() {
            if hub.cancel_cpu_only(id) {
                return;
            }
            let hub_for_worker = Arc::clone(&hub);
            if !self.0.post_with_presenter(move |_r, _| {
                hub_for_worker.cancel(id);
            }) {
                hub.cancel(id);
            }
            return;
        }
        hub.cancel(id);
    }

    fn graphics_fence(&self, insert: bool) -> Result<u64, String> {
        self.0.call_if_up(move |r| r.graphics_fence(insert))?
    }

    fn shader_passes(&self, shader: &str) -> Result<String, String> {
        if self.0.is_direct_active() {
            return self
                .0
                .with_direct(|r| r.shader_passes(shader))
                .ok_or_else(|| "the renderer has stopped".to_string());
        }
        let worker = {
            let mut inner = self.0.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(w) => Arc::clone(w),
                BackendState::Direct => {
                    drop(inner);
                    return self
                        .0
                        .with_direct(|r| r.shader_passes(shader))
                        .ok_or_else(|| "the renderer has stopped".to_string());
                }
                BackendState::Stopped => return Err("the renderer has stopped".to_string()),
                BackendState::Pending => {
                    if inner.shader_roots.is_empty() && inner.resolver.is_none() {
                        return Err("the renderer is not up yet".into());
                    }
                    // The pipeline the waiting commands leave active, tracked in O(1) on submit.
                    let tag = inner.pending_pipeline_tag.clone();
                    let resolver = inner.resolver();
                    resolver.set_pipeline(&tag);
                    return Ok(resolver.describe(shader));
                }
            }
        };
        let shader = shader.to_string();
        match worker.call(move |r| r.shader_passes(&shader)) {
            Ok(result) => result.ok_or_else(|| "the renderer has stopped".to_string()),
            Err(op) => self
                .0
                .fallback_direct_after_closed(|r| op(r))
                .ok_or_else(|| "the renderer has stopped".to_string()),
        }
    }

    fn shader_warmup(&self, request: ShaderWarmupRequest) -> Result<String, String> {
        if self.0.is_direct_active() {
            return self
                .0
                .with_direct(|r| r.shader_warmup(request))
                .ok_or_else(|| "the renderer has stopped".to_string())?;
        }
        let worker = {
            let mut inner = self.0.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(w) => Arc::clone(w),
                BackendState::Direct => {
                    drop(inner);
                    return self
                        .0
                        .with_direct(|r| r.shader_warmup(request))
                        .ok_or_else(|| "the renderer has stopped".to_string())?;
                }
                BackendState::Stopped => return Err("the renderer has stopped".to_string()),
                BackendState::Pending => {
                    if request.stats {
                        return Err("shader statistics require an active renderer".into());
                    }
                    // Like uploads and draws, preparation waits for the device and keeps submission order.
                    inner.push_pending_warmup(request);
                    return Ok("{}".into());
                }
            }
        };
        match worker.call(move |r| r.shader_warmup(request)) {
            Ok(result) => result.ok_or_else(|| "the renderer has stopped".to_string())?,
            Err(op) => self
                .0
                .fallback_direct_after_closed(|r| op(r))
                .ok_or_else(|| "the renderer has stopped".to_string())?,
        }
    }

    #[cfg(feature = "runtime-shader-compile")]
    fn refresh_shader_includes(
        &self,
        dirty: Option<&std::collections::HashSet<PathBuf>>,
        watched_roots: &[PathBuf],
    ) -> bool {
        let watched_roots = watched_roots.to_vec();
        let dirty = dirty.cloned();
        self.0
            .call(move |renderer| renderer.refresh_shader_includes(dirty.as_ref(), &watched_roots))
            .unwrap_or(false)
    }

    fn invalidate_shaders(&self) {
        if self.0.is_direct_active() {
            let _ = self.0.with_direct(Rendering::invalidate_shaders);
            return;
        }
        let worker = {
            let mut inner = self.0.inner.lock().unwrap();
            match &inner.state {
                BackendState::Threaded(w) => Arc::clone(w),
                BackendState::Direct => {
                    drop(inner);
                    let _ = self.0.with_direct(Rendering::invalidate_shaders);
                    return;
                }
                BackendState::Stopped => return,
                BackendState::Pending => {
                    if let Some(resolver) = inner.resolver.as_mut() {
                        resolver.reload_shaders();
                    }
                    return;
                }
            }
        };
        if let Err(op) = worker.call(Rendering::invalidate_shaders) {
            let _ = self.0.fallback_direct_after_closed(|r| op(r));
        }
    }

    fn kernel_threads(
        &self,
        file: &str,
        kernel: &str,
        keywords: &[String],
    ) -> Result<[u32; 3], String> {
        if self.0.is_direct_active() {
            return self
                .0
                .with_direct(|r| r.kernel_threads(file, kernel, keywords))
                .ok_or_else(|| "the renderer has stopped".to_string())?;
        }
        let file = file.to_string();
        let kernel = kernel.to_string();
        let keywords = keywords.to_vec();
        self.0
            .call_if_up(move |r| r.kernel_threads(&file, &kernel, &keywords))?
    }

    fn with_plugin_context(&self, work: &mut dyn FnMut()) {
        self.0.plugin_context(work);
    }

    fn native_texture(&self, texture: u64, depth: bool) -> u64 {
        if self.0.has_thread_pinned_presenter() {
            if texture == 0 {
                self.0.flush();
                return 0;
            }
            return self
                .0
                .call(move |r| {
                    r.flush_deferred();
                    r.native_texture(texture, depth)
                })
                .unwrap_or(0);
        }
        if texture == 0 {
            // No texture (one not created): the query only waits for the render thread.
            return self.0.lend(|_| 0).unwrap_or(0);
        }
        // A native pointer is for a plugin's own device work.
        self.0
            .lend(|r| r.native_texture(texture, depth))
            .unwrap_or(0)
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    fn render_buffer_texture(&self, texture: u64, image: u8) -> u64 {
        if self.0.has_thread_pinned_presenter() {
            return self
                .0
                .call(move |r| {
                    r.flush_deferred();
                    r.metal_render_buffer_texture(texture, image)
                })
                .unwrap_or(0);
        }
        self.0
            .lend(|r| r.metal_render_buffer_texture(texture, image))
            .unwrap_or(0)
    }

    fn external_texture(
        &self,
        texture: u64,
        native: u64,
        info: &crate::protocol::ExternalTextureInfo,
    ) -> Result<(), String> {
        if !self.0.is_installed() {
            return Err("the renderer is not up yet".to_string());
        }
        if self.0.has_thread_pinned_presenter() {
            let info = *info;
            return self
                .0
                .call(move |r| {
                    r.flush_deferred();
                    r.external_texture(texture, native, &info)
                })
                .ok_or_else(|| "the renderer has stopped".to_string())?;
        }
        self.0
            .lend(|r| r.external_texture(texture, native, info))
            .ok_or_else(|| "the renderer has stopped".to_string())?
    }

    fn read_pixels(&self, texture: u64, rect: [i32; 4], float: bool) -> Option<Vec<u8>> {
        if texture == 0 {
            self.0
                .screen_readback_requested
                .store(true, std::sync::atomic::Ordering::Release);
        }
        self.0.call(move |r| r.read_pixels(texture, rect, float))?
    }

    fn read_texture(
        &self,
        texture: u64,
        mip: u32,
        layer: u32,
        rect: [i32; 4],
        options: TextureReadOptions,
    ) -> Option<Vec<u8>> {
        if texture == 0 {
            self.0
                .screen_readback_requested
                .store(true, std::sync::atomic::Ordering::Release);
        }
        self.0
            .call(move |r| r.read_texture(texture, mip, layer, rect, options))?
    }

    fn gpu_submitted_frame_id(&self) -> u64 {
        self.0
            .submitted_gpu_frames
            .load(std::sync::atomic::Ordering::Acquire)
    }

    fn gpu_frame_time_ns(&self, gpu_frame_id: u64) -> u64 {
        #[cfg(target_os = "macos")]
        if let Some(ring) = self
            .0
            .metal_timing
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            return ring.gpu_frame_time_ns(gpu_frame_id);
        }
        self.0
            .vulkan_timing
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, |ring| ring.gpu_frame_time_ns(gpu_frame_id))
    }

    fn graphics_fence_completed(&self) -> u64 {
        self.0
            .fence_completed
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, |c| c.load(std::sync::atomic::Ordering::Acquire))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHADER: &str = r#"Shader "Test/Pipelines" {
SubShader {
    Tags { "RenderPipeline" = "UniversalPipeline" }
    Pass { Name "First" }
    Pass { Name "Second" }
}
SubShader {
    Pass { Name "Builtin" }
}
}"#;

    fn names(json: &str) -> Vec<String> {
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        value["passes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn startup_warmup_keeps_command_order_and_does_not_fake_statistics() {
        let backend = GpuBackend::new();
        backend.submit_commands(vec![Command::ColorSpace(1)].into());
        backend
            .shader_warmup(ShaderWarmupRequest {
                shader: "Test/Warm".into(),
                passes: vec![0],
                ..Default::default()
            })
            .unwrap();
        assert!(
            backend
                .shader_warmup(ShaderWarmupRequest {
                    stats: true,
                    ..Default::default()
                })
                .is_err()
        );
        backend.submit_commands(vec![Command::ColorSpace(0)].into());
        let inner = backend.0.inner.lock().unwrap();
        assert!(matches!(
            &inner.pending[..],
            [
                Pending::Commands(_),
                Pending::Warmup(_),
                Pending::Commands(_)
            ]
        ));
    }

    #[test]
    fn shader_queries_are_answered_before_the_renderer_is_up() {
        let dir = std::env::temp_dir().join(format!("unbound-backend-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("s.shader"), SHADER).unwrap();
        let backend = GpuBackend::with_shader_roots(vec![dir.clone()]);
        // The built-in pipeline's SubShader, then the one the waiting pipeline tag selects.
        assert_eq!(
            names(&backend.shader_passes("Test/Pipelines").unwrap()),
            ["Builtin"]
        );
        backend.submit_commands(vec![Command::RenderPipeline("UniversalPipeline".into())].into());
        assert_eq!(
            names(&backend.shader_passes("Test/Pipelines").unwrap()),
            ["First", "Second"]
        );
        // The renderer takes the same resolver back under the built-in pipeline: the waiting
        // tag reaches it in order.
        let mut resolver = backend.take_resolver(&[]);
        assert_eq!(names(&resolver.describe("Test/Pipelines")), ["Builtin"]);
        // Without shader roots nothing can answer before the renderer.
        assert!(GpuBackend::new().shader_passes("Test/Pipelines").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_queue_allows_two_in_flight_frames_and_backpressures_third() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        assert_eq!(MAX_IN_FLIGHT_FRAMES, 2);
        let queue = RenderQueue::<UnityRenderer>::new();
        // Mid-frame chunks and Frames 1 & 2 enqueue immediately (0 -> 1 -> 2 in flight).
        assert!(
            queue
                .push_commands(vec![Command::ColorSpace(1)].into(), 0)
                .is_ok()
        );
        assert!(
            queue
                .push_commands(vec![Command::EndFrame].into(), 1)
                .is_ok()
        );
        assert!(
            queue
                .push_commands(vec![Command::EndFrame].into(), 1)
                .is_ok()
        );

        // Frame 3 MUST block until one of the two in-flight frames completes.
        let pushed_third = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&pushed_third);
        let q2 = Arc::clone(&queue);
        let producer = std::thread::spawn(move || {
            assert!(q2.push_commands(vec![Command::EndFrame].into(), 1).is_ok());
            flag.store(true, Ordering::SeqCst);
        });

        // Give the producer a moment to hit the backpressure wait.
        std::thread::sleep(Duration::from_millis(25));
        assert!(!pushed_third.load(Ordering::SeqCst));

        // FIFO: first item is ColorSpace(1) (0 end frames), second is Frame 1 (1 end frame).
        let first = queue.pop().unwrap();
        assert!(matches!(first, RenderMsg::Commands { end_frames: 0, .. }));
        assert!(!pushed_third.load(Ordering::SeqCst));

        let second = queue.pop().unwrap();
        assert!(matches!(second, RenderMsg::Commands { end_frames: 1, .. }));
        queue.complete_frames(1);

        producer.join().unwrap();
        assert!(pushed_third.load(Ordering::SeqCst));

        let third = queue.pop().unwrap();
        assert!(matches!(third, RenderMsg::Commands { end_frames: 1, .. }));
        queue.complete_frames(1);
        let fourth = queue.pop().unwrap();
        assert!(matches!(fourth, RenderMsg::Commands { end_frames: 1, .. }));
        queue.complete_frames(1);
        queue.close();
        assert!(queue.pop().is_none());
    }

    #[test]
    fn render_queue_close_unblocks_waiting_end_frame_and_lend_waiter() {
        use std::time::Duration;

        let queue = RenderQueue::<UnityRenderer>::new();
        // Queue a lend request and two in-flight frames (filling MAX_IN_FLIGHT_FRAMES == 2), then
        // spawn a third EndFrame producer that blocks on `frame_slot` before closing the queue.
        let (take_tx, take_rx) = mpsc::sync_channel(1);
        let (_return_tx, return_rx) = mpsc::sync_channel(1);
        assert!(queue.push(RenderMsg::Lend { take_tx, return_rx }).is_ok());
        assert!(
            queue
                .push_commands(vec![Command::EndFrame].into(), 1)
                .is_ok()
        );
        assert!(
            queue
                .push_commands(vec![Command::EndFrame].into(), 1)
                .is_ok()
        );

        let q2 = Arc::clone(&queue);
        let blocked_producer =
            std::thread::spawn(move || q2.push_commands(vec![Command::EndFrame].into(), 1).is_ok());

        std::thread::sleep(Duration::from_millis(25));
        queue.close();

        // Both the queued lend receiver and the backpressured EndFrame producer unblock immediately.
        assert!(take_rx.recv().is_err());
        assert!(!blocked_producer.join().unwrap());
        let (take_tx2, _take_rx2) = mpsc::sync_channel(1);
        let (_return_tx2, return_rx2) = mpsc::sync_channel(1);
        assert!(
            queue
                .push(RenderMsg::Lend {
                    take_tx: take_tx2,
                    return_rx: return_rx2,
                })
                .is_err()
        );
    }

    #[test]
    fn reinstall_reads_only_the_new_renderers_stream_masks() {
        struct Publisher(MaterialStreamMasks);
        impl Rendering for Publisher {
            fn apply(&mut self, _: Upload) {}
            fn execute(&mut self, _: CommandBatch) {}
            fn shader_warmup(&mut self, _: ShaderWarmupRequest) -> Result<String, String> {
                unreachable!()
            }
            fn material_stream_masks(&self) -> Option<MaterialStreamMasks> {
                Some(Arc::clone(&self.0))
            }
        }

        // Android can replace a device while keeping its direct-mode backend.
        let backend = Backend::default();
        backend.go_direct();
        let old = MaterialStreamMasks::default();
        let new = MaterialStreamMasks::default();
        backend.install(Publisher(old.clone()));
        old.write().unwrap().insert(7, 0);
        assert!(!backend.material_needs_normal_tangent(7));
        backend.install(Publisher(new.clone()));
        assert!(backend.material_needs_normal_tangent(7));
        new.write()
            .unwrap()
            .insert(7, crate::resources::VERTEX_STREAM_NT);
        assert!(backend.material_needs_normal_tangent(7));
        new.write().unwrap().insert(7, 0);
        old.write().unwrap().clear();
        assert!(!backend.material_needs_normal_tangent(7));
    }

    /// A stand-in renderer: what ran, in order, and on which thread; `ColorSpace(99)` panics.
    struct Recorder(Arc<Mutex<Vec<(String, std::thread::ThreadId)>>>);

    impl Rendering for Recorder {
        fn apply(&mut self, _upload: Upload) {
            self.0
                .lock()
                .unwrap()
                .push(("upload".into(), std::thread::current().id()));
        }

        fn execute(&mut self, commands: CommandBatch) {
            for command in commands.commands() {
                if let Command::ColorSpace(n) = *command {
                    assert_ne!(n, 99, "test panic on the render thread");
                    self.0
                        .lock()
                        .unwrap()
                        .push((format!("commands {n}"), std::thread::current().id()));
                }
            }
        }

        fn shader_warmup(&mut self, _request: ShaderWarmupRequest) -> Result<String, String> {
            self.0
                .lock()
                .unwrap()
                .push(("warmup".into(), std::thread::current().id()));
            Ok("{}".into())
        }
    }

    type Log = Arc<Mutex<Vec<(String, std::thread::ThreadId)>>>;

    fn recording() -> (Backend<Recorder>, Log) {
        let log = Log::default();
        let backend = Backend::default();
        backend.install(Recorder(Arc::clone(&log)));
        (backend, log)
    }

    fn plugin_event() -> Command {
        Command::Plugin(crate::commands::PluginCall::Event { callback: 0, id: 0 })
    }

    /// What ran, in order, and whether on the calling thread (else on the render thread).
    fn ran(log: &Log) -> Vec<(String, bool)> {
        let caller = std::thread::current().id();
        let log = log.lock().unwrap();
        log.iter()
            .map(|(name, thread)| (name.clone(), *thread == caller))
            .collect()
    }

    fn on(entries: &[(&str, bool)]) -> Vec<(String, bool)> {
        entries
            .iter()
            .map(|(name, caller)| (name.to_string(), *caller))
            .collect()
    }

    static FORCED_MT_TEST_LOCK: Mutex<()> = Mutex::new(());

    struct ForcedMultithreadingGuard {
        prev: Option<bool>,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl ForcedMultithreadingGuard {
        fn new(value: Option<bool>) -> Self {
            let lock = FORCED_MT_TEST_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let prev = forced_multithreading();
            Self::apply(value);
            Self { prev, _lock: lock }
        }

        fn set(&self, value: Option<bool>) {
            Self::apply(value);
        }

        fn apply(value: Option<bool>) {
            match value {
                Some(enabled) => set_forced_multithreading(enabled),
                None => crate::clear_forced_multithreading_for_test(),
            }
        }
    }

    impl Drop for ForcedMultithreadingGuard {
        fn drop(&mut self) {
            Self::apply(self.prev);
        }
    }

    /// Uploads and batches run on the render thread until a batch with a plugin event; that
    /// batch and everything after it run on the calling thread, in order.
    #[test]
    fn a_plugin_event_moves_rendering_to_the_caller() {
        let _mt = ForcedMultithreadingGuard::new(None);
        let (backend, log) = recording();
        backend.upload(Upload::ReleaseMesh(1));
        backend.submit(vec![Command::ColorSpace(1)].into());
        backend.submit(vec![plugin_event(), Command::ColorSpace(2)].into());
        backend.upload(Upload::ReleaseMesh(2));
        backend.submit(vec![Command::ColorSpace(3)].into());
        backend.flush();
        assert_eq!(
            ran(&log),
            on(&[
                ("upload", false),
                ("commands 1", false),
                ("commands 2", true),
                ("upload", true),
                ("commands 3", true),
            ])
        );
    }

    /// A native pointer handed out (native texture, external texture, render buffer) moves
    /// rendering to the caller as well.
    #[test]
    fn a_native_pointer_moves_rendering_to_the_caller() {
        let _mt = ForcedMultithreadingGuard::new(None);
        let (backend, log) = recording();
        backend.submit(vec![Command::ColorSpace(1)].into());
        assert_eq!(backend.lend(|_| 7), Some(7));
        backend.upload(Upload::ReleaseMesh(1));
        backend.submit(vec![Command::ColorSpace(2)].into());
        backend.flush();
        assert_eq!(
            ran(&log),
            on(&[
                ("commands 1", false),
                ("upload", true),
                ("commands 2", true)
            ])
        );
    }

    /// A plugin's load, query or shutdown moves rendering to the caller.
    #[test]
    fn a_plugin_context_moves_rendering_to_the_caller() {
        let _mt = ForcedMultithreadingGuard::new(None);
        let (backend, log) = recording();
        backend.submit(vec![Command::ColorSpace(1)].into());
        // The plugin's work starts after what was queued before it has run.
        let mut seen = Vec::new();
        // On OpenGL Core the plugin context goes through gl_interop::with.
        let pending = crate::gl_interop::PENDING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        backend.plugin_context(&mut || seen = ran(&log));
        drop(pending);
        assert_eq!(seen, on(&[("commands 1", false)]));
        backend.submit(vec![Command::ColorSpace(2)].into());
        backend.flush();
        assert_eq!(
            ran(&log),
            on(&[("commands 1", false), ("commands 2", true)])
        );
    }

    /// A plugin event issued before the renderer exists: everything after the renderer is
    /// installed runs on the caller (what waited runs where the renderer is installed).
    #[test]
    fn a_plugin_event_before_the_renderer_moves_its_rendering_to_the_caller() {
        let _mt = ForcedMultithreadingGuard::new(None);
        let log = Log::default();
        let backend = Backend::default();
        backend.submit(vec![plugin_event(), Command::ColorSpace(1)].into());
        backend.install(Recorder(Arc::clone(&log)));
        backend.upload(Upload::ReleaseMesh(1));
        backend.submit(vec![Command::ColorSpace(2)].into());
        backend.flush();
        assert_eq!(
            ran(&log),
            on(&[("commands 1", true), ("upload", true), ("commands 2", true)])
        );
    }

    /// Setting process-wide forced multithreading before `Backend::multithreaded()` reflects both
    /// `Some(true)` and `Some(false)`, including when plugin work arrives before `install()`;
    /// querying while unset does not latch stale `false`, while committing to direct mode fixes
    /// `multithreaded()` to `false`.
    #[test]
    fn forced_multithreading_before_backend_use_reflects_true_and_false() {
        let mt = ForcedMultithreadingGuard::new(Some(true));
        assert_eq!(forced_multithreading(), Some(true));
        let log_mt = Log::default();
        let backend_mt = Backend::default();
        // Plugin load / event before `install()` must observe `true` and keep rendering threaded.
        let pending = crate::gl_interop::PENDING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        backend_mt.plugin_context(&mut || {});
        drop(pending);
        assert!(backend_mt.multithreaded());
        assert!(!backend_mt.is_direct());
        backend_mt.submit(vec![plugin_event(), Command::ColorSpace(1)].into());
        backend_mt.install(Recorder(Arc::clone(&log_mt)));
        backend_mt.submit(vec![plugin_event(), Command::ColorSpace(2)].into());
        backend_mt.flush();
        assert_eq!(
            ran(&log_mt),
            on(&[("commands 1", true), ("commands 2", false)])
        );

        // Explicit `Some(false)` latches non-multithreaded mode and retires to direct on plugins.
        mt.set(Some(false));
        assert_eq!(forced_multithreading(), Some(false));
        let log_direct = Log::default();
        let backend_direct = Backend::default();
        assert!(!backend_direct.multithreaded());
        backend_direct.submit(vec![plugin_event(), Command::ColorSpace(1)].into());
        assert!(backend_direct.is_direct());
        backend_direct.install(Recorder(Arc::clone(&log_direct)));
        backend_direct.submit(vec![Command::ColorSpace(2)].into());
        backend_direct.flush();
        assert_eq!(
            ran(&log_direct),
            on(&[("commands 1", true), ("commands 2", true)])
        );

        // Control: reading `multithreaded()` while unset must not silently latch stale `false`.
        mt.set(None);
        assert_eq!(forced_multithreading(), None);
        let backend_late = Backend::<Recorder>::default();
        backend_late.submit(vec![Command::ColorSpace(1)].into());
        assert!(!backend_late.multithreaded());
        mt.set(Some(true));
        assert!(backend_late.multithreaded());

        // Control: once `go_direct()` commits to direct mode, a later forced-MT write does not
        // flip that already-direct backend to `true`.
        mt.set(None);
        let backend_committed_direct = Backend::<Recorder>::default();
        backend_committed_direct.go_direct();
        mt.set(Some(true));
        assert!(!backend_committed_direct.multithreaded());
    }

    /// Multithreaded rendering: plugin events run on the render thread with the batches around
    /// them, in order, and neither a native pointer nor a plugin context moves rendering to the
    /// caller (a native pointer runs on the caller after what was queued).
    #[test]
    fn multithreaded_rendering_keeps_plugin_work_on_the_render_thread() {
        let log = Log::default();
        let backend = Backend::default();
        backend.multithreaded.set(true).unwrap();
        backend.install(Recorder(Arc::clone(&log)));
        backend.submit(vec![Command::ColorSpace(1)].into());
        backend.submit(vec![plugin_event(), Command::ColorSpace(2)].into());
        backend.upload(Upload::ReleaseMesh(1));
        let mut seen = Vec::new();
        // On OpenGL Core the plugin context goes through gl_interop::with.
        let pending = crate::gl_interop::PENDING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        backend.plugin_context(&mut || seen = ran(&log));
        drop(pending);
        assert_eq!(
            seen,
            on(&[
                ("commands 1", false),
                ("commands 2", false),
                ("upload", false)
            ])
        );
        assert_eq!(
            backend.lend(|r| r.execute(vec![Command::ColorSpace(3)].into())),
            Some(())
        );
        backend.submit(vec![Command::ColorSpace(4)].into());
        backend.flush();
        assert_eq!(
            ran(&log),
            on(&[
                ("commands 1", false),
                ("commands 2", false),
                ("upload", false),
                ("commands 3", true),
                ("commands 4", false),
            ])
        );
    }

    /// Raw command streams decode on the render thread in strict FIFO order alongside uploads and
    /// pre-parsed batches whenever the render worker is active (including default non-forced-MT
    /// mode), and fall back to synchronous parsing before worker install or in direct mode.
    #[test]
    fn submit_raw_decodes_on_render_thread_in_fifo_order() {
        let log = Log::default();
        let backend = Backend::default();
        // Before worker installation, submit_raw declines so caller parses synchronously.
        let raw_cs1: [u8; 5] = [19, 1, 0, 0, 0]; // ColorSpace(1)
        let raw_cs2_end: [u8; 6] = [19, 2, 0, 0, 0, 2]; // ColorSpace(2), EndFrame
        assert!(!backend.submit_raw(&raw_cs1, 0));

        // Default mode (without `-force-gfx-mt` / `multithreaded`) still decodes on the render
        // thread as long as rendering has not switched to direct mode.
        backend.install(Recorder(Arc::clone(&log)));
        assert!(backend.submit_raw(&raw_cs1, 0));
        backend.upload(Upload::ReleaseMesh(1));
        assert!(backend.submit_raw(&raw_cs2_end, 1));
        backend.submit(vec![Command::ColorSpace(3)].into());
        backend.flush();
        assert_eq!(
            backend
                .submitted_gpu_frames
                .load(std::sync::atomic::Ordering::Acquire),
            1
        );
        assert_eq!(
            ran(&log),
            on(&[
                ("commands 1", false),
                ("upload", false),
                ("commands 2", false),
                ("commands 3", false),
            ])
        );

        // Once direct mode is active, submit_raw declines.
        backend.go_direct();
        assert!(!backend.submit_raw(&raw_cs1, 0));
    }

    /// Without any plugin work everything stays on the render thread.
    #[test]
    fn without_plugins_rendering_stays_on_the_render_thread() {
        let (backend, log) = recording();
        backend.upload(Upload::ReleaseMesh(1));
        backend.submit(vec![Command::ColorSpace(1)].into());
        backend.flush();
        assert_eq!(ran(&log), on(&[("upload", false), ("commands 1", false)]));
    }

    /// A lent renderer runs the caller's work on the calling thread, after everything queued
    /// before it ran on the render thread, and goes back to the render thread afterwards.
    #[test]
    fn a_lent_renderer_runs_on_the_caller_after_what_was_queued() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let worker = Worker::spawn(Recorder(Arc::clone(&log)), None);
        assert!(
            worker
                .queue
                .push(RenderMsg::Upload(Upload::ReleaseMesh(1)))
                .is_ok()
        );
        assert!(
            worker
                .queue
                .push_commands(vec![Command::ColorSpace(1)].into(), 0)
                .is_ok()
        );
        let caller = std::thread::current().id();
        worker
            .with_renderer_on_caller(|r| r.execute(vec![Command::ColorSpace(2)].into()))
            .unwrap();
        assert!(
            worker
                .queue
                .push_commands(vec![Command::ColorSpace(3)].into(), 0)
                .is_ok()
        );
        assert!(worker.flush());
        let log = log.lock().unwrap().clone();
        let names: Vec<&str> = log.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["upload", "commands 1", "commands 2", "commands 3"]);
        assert_ne!(log[0].1, caller);
        assert_eq!(log[2].1, caller);
        assert_eq!(log[3].1, log[0].1);
        worker.shutdown();
    }

    /// `go_direct()` retires and joins the background render worker, moving renderer ownership
    /// into `direct_renderer` so subsequent uploads, commands, calls, lends, and flushes execute
    /// directly on the caller without a background worker thread.
    #[test]
    fn go_direct_retires_worker_and_executes_directly() {
        let (backend, log) = recording();
        assert!(backend.worker().is_some());
        backend.upload(Upload::ReleaseMesh(1));
        backend.submit(vec![Command::ColorSpace(1)].into());

        backend.go_direct();
        // Worker thread is retired and direct_renderer holds the owned renderer.
        assert!(backend.is_direct_active());
        assert!(backend.worker().is_none());
        assert!(backend.direct_renderer.lock().unwrap().is_some());

        // Subsequent operations execute directly on the calling thread in order.
        backend.upload(Upload::ReleaseMesh(2));
        backend.submit(vec![Command::ColorSpace(2)].into());
        assert_eq!(
            backend.call(|r| {
                r.execute(vec![Command::ColorSpace(3)].into());
                42
            }),
            Some(42)
        );
        assert_eq!(
            backend.call_if_up(|r| r.shader_warmup(ShaderWarmupRequest::default())),
            Ok(Ok("{}".to_string()))
        );
        assert_eq!(
            backend.lend(|r| {
                r.execute(vec![Command::ColorSpace(4)].into());
                99
            }),
            Some(99)
        );
        backend.flush();

        assert_eq!(
            ran(&log),
            on(&[
                ("upload", false),
                ("commands 1", false),
                ("upload", true),
                ("commands 2", true),
                ("commands 3", true),
                ("warmup", true),
                ("commands 4", true),
            ])
        );
    }

    /// Calling `go_direct()` before `install()` skips spawning a worker thread altogether and
    /// installs the renderer straight into `direct_renderer`.
    #[test]
    fn go_direct_before_install_skips_worker_spawn() {
        let log = Log::default();
        let backend = Backend::default();
        backend.go_direct();
        assert!(backend.is_direct());
        assert!(!backend.is_direct_active());
        backend.upload(Upload::ReleaseMesh(1));
        backend.install(Recorder(Arc::clone(&log)));
        assert!(backend.is_direct_active());
        assert!(backend.worker().is_none());
        assert!(backend.direct_renderer.lock().unwrap().is_some());
        backend.submit(vec![Command::ColorSpace(1)].into());
        assert_eq!(ran(&log), on(&[("upload", true), ("commands 1", true)]));
    }

    /// A panic on the render thread stops the process (it would otherwise go on without
    /// rendering). Run as a child process that must die.
    #[test]
    fn a_render_thread_panic_aborts_the_process() {
        const CHILD: &str = "UNBOUND_RENDER_PANIC_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let worker = Worker::spawn(Recorder(Arc::new(Mutex::new(Vec::new()))), None);
            let _ = worker
                .queue
                .push_commands(vec![Command::ColorSpace(99)].into(), 0);
            worker.flush();
            // Not reached: the process aborts before the flush returns.
            std::process::exit(0);
        }
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "backend::tests::a_render_thread_panic_aborts_the_process",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(
            !status.success(),
            "the child process went on after the panic"
        );
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(status.signal(), Some(6), "{status:?}");
        }
    }

    struct FlushCountingRenderer(Arc<std::sync::atomic::AtomicUsize>);

    impl Rendering for FlushCountingRenderer {
        fn apply(&mut self, _upload: Upload) {}
        fn execute(&mut self, _commands: CommandBatch) {}
        fn flush_upload_staging(&mut self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        fn shader_warmup(&mut self, _request: ShaderWarmupRequest) -> Result<String, String> {
            Ok("{}".into())
        }
    }

    fn dummy_texture_upload(
        id: u64,
        width: i32,
        height: i32,
        mip_count: i32,
        data_len: usize,
    ) -> Upload {
        Upload::UploadTexture(
            id,
            owned::Texture {
                width,
                height,
                mip_count,
                layers: 1,
                data: vec![1u8; data_len],
                ..Default::default()
            },
        )
    }

    #[test]
    fn upload_staging_bytes_estimates_compressed_expansion_and_mips() {
        // 2048x2048 compressed texture (small compressed payload) expands to 16 MiB base + ~5.33 MiB mips.
        let compressed = dummy_texture_upload(1, 2048, 2048, 12, 1024 * 1024);
        let expected_rgba = 2048 * 2048 * 4;
        assert_eq!(
            upload_staging_bytes(&compressed),
            expected_rgba + expected_rgba / 3
        );
        // Render targets and release commands stage zero upload bytes.
        let rt = Upload::UploadTexture(
            2,
            owned::Texture {
                width: 2048,
                height: 2048,
                render_target: true,
                ..Default::default()
            },
        );
        assert_eq!(upload_staging_bytes(&rt), 0);
        assert_eq!(upload_staging_bytes(&Upload::ReleaseTexture(2)), 0);
    }

    #[test]
    fn upload_staging_flushes_at_threshold_and_resets_on_end_frame() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // 1) Queued pre-install uploads > 64 MiB flush mid-install and once more at end of install.
        let flushes = Arc::new(AtomicUsize::new(0));
        let backend = Backend::default();
        // Each 2048x2048x1 mip=1 texture stages 16 MiB; 5 textures = 80 MiB (1 mid-flush at 64 + 1 tail flush at 16).
        for id in 1..=5 {
            backend.upload(dummy_texture_upload(id, 2048, 2048, 1, 16));
        }
        backend.install(FlushCountingRenderer(Arc::clone(&flushes)));
        assert_eq!(flushes.load(Ordering::Acquire), 2);

        // 2) Control: 3 textures (48 MiB) -> EndFrame resets accumulator -> 3 more textures (48 MiB)
        // must trigger zero mid-stream staging flushes.
        flushes.store(0, Ordering::Release);
        for id in 10..13 {
            backend.upload(dummy_texture_upload(id, 2048, 2048, 1, 16));
        }
        backend.submit(vec![Command::EndFrame].into());
        for id in 13..16 {
            backend.upload(dummy_texture_upload(id, 2048, 2048, 1, 16));
        }
        backend.flush();
        assert_eq!(flushes.load(Ordering::Acquire), 0);

        // 3) 4 textures (64 MiB) without an intervening EndFrame triggers a worker staging flush,
        // even when `backend.flush()` runs between uploads (a no-op flush_deferred must not clear
        // the staging accumulator).
        for id in 20..22 {
            backend.upload(dummy_texture_upload(id, 2048, 2048, 1, 16));
        }
        backend.flush();
        for id in 22..24 {
            backend.upload(dummy_texture_upload(id, 2048, 2048, 1, 16));
        }
        backend.flush();
        assert_eq!(flushes.load(Ordering::Acquire), 1);

        // 4) Direct mode applies the same budget and resets on EndFrame.
        backend.go_direct();
        flushes.store(0, Ordering::Release);
        for id in 30..33 {
            backend.upload(dummy_texture_upload(id, 2048, 2048, 1, 16));
        }
        backend.submit(vec![Command::EndFrame].into());
        for id in 33..36 {
            backend.upload(dummy_texture_upload(id, 2048, 2048, 1, 16));
        }
        assert_eq!(flushes.load(Ordering::Acquire), 0);
        backend.upload(dummy_texture_upload(36, 2048, 2048, 1, 16));
        assert_eq!(flushes.load(Ordering::Acquire), 1);
    }

    #[test]
    fn gpu_backend_invalidate_shaders_reloads_pending_resolver() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-gpu-backend-shader-reload-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let backend = GpuBackend::with_shader_roots(vec![dir.clone()]);
        let before: serde_json::Value =
            serde_json::from_str(&backend.shader_passes("Tests/BackendHot").unwrap()).unwrap();
        assert_eq!(before["found"], false);
        assert_eq!(before["known"], false);

        std::fs::write(
            dir.join("BackendHot.shader"),
            r#"Shader "Tests/BackendHot" { SubShader { Pass { Name "HOT" } } }"#,
        )
        .unwrap();
        backend.invalidate_shaders();

        let after: serde_json::Value =
            serde_json::from_str(&backend.shader_passes("Tests/BackendHot").unwrap()).unwrap();
        assert_eq!(after["found"], true);
        assert_eq!(after["known"], true);
        assert_eq!(after["passes"][0]["name"], "HOT");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_plugin_context_does_not_initialize_gl_interop_before_gpu_start() {
        let _mt = ForcedMultithreadingGuard::new(None);
        let pending = crate::gl_interop::PENDING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let was_initialized = crate::gl_interop::is_initialized();
        let backend: Backend<Recorder> = Backend::default();
        let mut ran_work = false;
        backend.plugin_context(&mut || ran_work = true);
        assert!(ran_work);
        assert!(
            backend.is_direct(),
            "plugin_context before install still latches direct mode"
        );
        if !was_initialized && !crate::device::is_started() {
            assert!(
                !crate::gl_interop::is_initialized(),
                "plugin_context on a pending backend with no GPU device must not initialize gl_interop"
            );
        }
        drop(pending);
    }

    #[test]
    fn pending_queue_bounds_memory_across_upload_release_and_frame_cycles() {
        let backend: Backend<Recorder> = Backend::default();
        // Simulate thousands of upload/update/release and frame cycles while `BackendState::Pending`
        // (e.g. `--no-render` / `--render-on-demand`), plus a few long-lived handles.
        let make_tex = |len: usize| owned::Texture {
            width: 16,
            height: 16,
            data: vec![0xAB; len],
            ..Default::default()
        };
        let make_mesh = |verts: usize| owned::Mesh {
            positions: vec![
                crate::protocol::Vector3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0
                };
                verts
            ],
            ..Default::default()
        };
        let make_mat = || owned::Material {
            shader: "Standard".into(),
            ..Default::default()
        };

        // Long-lived resources that must survive compaction.
        backend.upload(Upload::UploadTexture(1, make_tex(1024)));
        backend.upload(Upload::UploadMesh(2, make_mesh(64)));
        backend.upload(Upload::UpdateMaterial(3, make_mat()));

        for cycle in 0u64..4000 {
            let h = 100 + cycle;
            // Repeatedly overwrite long-lived handles + allocate/release transient handles.
            backend.upload(Upload::UploadTexture(1, make_tex(1024)));
            backend.upload(Upload::UploadTexture(h, make_tex(4096)));
            backend.upload(Upload::TextureMipBias(h, 1.0));
            backend.upload(Upload::TextureSampler(h, [1, 0, 0, 0, 1]));
            backend.upload(Upload::ReleaseTexture(h));

            backend.upload(Upload::UploadMesh(2, make_mesh(32)));
            backend.upload(Upload::UploadMesh(h, make_mesh(128)));
            backend.upload(Upload::ReleaseMesh(h));

            backend.upload(Upload::UpdateMaterial(3, make_mat()));
            backend.upload(Upload::UpdateMaterial(h, make_mat()));
            backend.upload(Upload::ReleaseMaterial(h));

            let mut batch = CommandBatch::default();
            if cycle == 100 {
                batch.push(Command::ColorSpace(1));
                batch.push(Command::RenderPipeline("UniversalPipeline".into()));
            }
            batch.push(Command::CreateBuffer {
                handle: h,
                size: 4096,
                usage: 0,
            });
            let data = batch.push_bytes(&[0xCD; 512]);
            batch.push(Command::BufferData {
                handle: h,
                offset: 0,
                data,
            });
            batch.push(Command::ReleaseBuffer(h));
            batch.push(Command::EndFrame);
            backend.submit(batch);
        }

        let inner = backend.inner.lock().unwrap();
        assert!(
            inner.pending.len() <= 128,
            "pending queue must stay bounded across 4000 cycles, got len={}",
            inner.pending.len()
        );
        assert_eq!(inner.pending_textures.len(), 1);
        assert_eq!(inner.pending_meshes.len(), 1);
        assert_eq!(inner.pending_materials.len(), 1);
        assert!(inner.pending_state.buffers.is_empty());
        assert_eq!(inner.pending_pipeline_tag, "UniversalPipeline");
        assert!(inner.pending_end_frames <= MAX_PENDING_END_FRAMES);
        assert_eq!(inner.pending_state.color_space, Some(1));
        drop(inner);

        // Installing the renderer replays the folded state and live resources cleanly.
        let log = Log::default();
        backend.install(Recorder(Arc::clone(&log)));
        backend.flush();
        let entries = log.lock().unwrap();
        assert!(
            entries.iter().any(|(msg, _)| msg == "commands 1"),
            "folded ColorSpace(1) must be replayed on install"
        );
        let uploads = entries.iter().filter(|(msg, _)| msg == "upload").count();
        assert_eq!(
            uploads, 3,
            "only the 3 surviving live resources (texture 1, mesh 2, material 3) should upload"
        );
    }

    #[test]
    fn pending_fold_preserves_write_order_shadow_sampling_buffer_lifetime_and_upload_order() {
        // 1. Overlapping BufferData writes of different sizes must preserve chronological order:
        //    (0..4 = A), (0..8 = B), (0..4 = C) -> final bytes must be [C, B_hi], not [B_lo, B_hi].
        let mut state = PendingState::default();
        let mut b = CommandBatch::default();
        b.push(Command::CreateBuffer {
            handle: 10,
            size: 16,
            usage: 0,
        });
        let a = b.push_bytes(&[1, 1, 1, 1]);
        b.push(Command::BufferData {
            handle: 10,
            offset: 0,
            data: a,
        });
        let mid = b.push_bytes(&[2, 2, 2, 2, 3, 3, 3, 3]);
        b.push(Command::BufferData {
            handle: 10,
            offset: 0,
            data: mid,
        });
        let c = b.push_bytes(&[9, 9, 9, 9]);
        b.push(Command::BufferData {
            handle: 10,
            offset: 0,
            data: c,
        });
        state.fold_batch(&b, 0, &FxHashMap::default());
        let (pre, _post) = state.take_replay_batches();
        let pre = pre.expect("folded buffer batch");
        let mut mem = [0u8; 16];
        for cmd in pre.commands() {
            if let &Command::BufferData {
                handle: 10,
                offset,
                data,
            } = cmd
            {
                let bytes = pre.bytes(data);
                let at = offset as usize;
                mem[at..at + bytes.len()].copy_from_slice(bytes);
            }
        }
        assert_eq!(
            &mem[..8],
            &[9, 9, 9, 9, 3, 3, 3, 3],
            "newer overlapping write must not be clobbered by an earlier wider write"
        );

        // 2. Folded SetShadowSamplingMode must replay AFTER UploadTexture and BEFORE retained
        //    commands; superseded uploads after a retained command batch must still replay BEFORE
        //    retained commands; ReleaseBuffer in a retained batch must NOT erase a folded
        //    CreateBuffer before the retained batch runs!
        #[derive(Default)]
        struct DetailedRecorder(Arc<Mutex<Vec<String>>>);
        impl Rendering for DetailedRecorder {
            fn apply(&mut self, upload: Upload) {
                let tag = match upload {
                    Upload::UploadTexture(h, _) => format!("upload_tex:{h}"),
                    Upload::UploadMesh(h, _) => format!("upload_mesh:{h}"),
                    Upload::UpdateMaterial(h, _) => format!("upload_mat:{h}"),
                    Upload::ReleaseMesh(h) => format!("release_mesh:{h}"),
                    _ => "upload_other".into(),
                };
                self.0.lock().unwrap().push(tag);
            }
            fn execute(&mut self, commands: CommandBatch) {
                let mut log = self.0.lock().unwrap();
                for cmd in commands.commands() {
                    match cmd {
                        Command::CreateBuffer { handle, .. } => {
                            log.push(format!("create_buf:{handle}"))
                        }
                        Command::ReleaseBuffer(h) => log.push(format!("release_buf:{h}")),
                        Command::SetShadowSamplingMode { texture, .. } => {
                            log.push(format!("shadow_mode:{texture}"))
                        }
                        Command::ColorSpace(s) => log.push(format!("color_space:{s}")),
                        Command::EndFrame => log.push("end_frame".into()),
                        _ => {}
                    }
                }
            }
            fn shader_warmup(&mut self, _request: ShaderWarmupRequest) -> Result<String, String> {
                Ok("{}".into())
            }
        }

        let backend: Backend<DetailedRecorder> = Backend::default();
        backend.upload(Upload::UploadTexture(
            1,
            owned::Texture {
                width: 4,
                height: 4,
                data: vec![0; 64],
                ..Default::default()
            },
        ));
        // Frame 0 (will be folded when Frame 1 arrives): creates buffer 50 and sets shadow mode on tex 1.
        let mut frame0 = CommandBatch::default();
        frame0.push(Command::CreateBuffer {
            handle: 50,
            size: 64,
            usage: 0,
        });
        frame0.push(Command::SetShadowSamplingMode {
            texture: 1,
            compare: true,
            filter: None,
        });
        frame0.push(Command::EndFrame);
        backend.submit(frame0);

        // Frame 1 (retained in pending): uses and releases buffer 50, then ends frame.
        let mut frame1 = CommandBatch::default();
        frame1.push(Command::ColorSpace(1));
        frame1.push(Command::ReleaseBuffer(50));
        frame1.push(Command::EndFrame);
        backend.submit(frame1);

        // Supersede texture 1 AFTER retained Frame 1, and flood orphan ReleaseMesh calls.
        backend.upload(Upload::UploadTexture(
            1,
            owned::Texture {
                width: 4,
                height: 4,
                data: vec![1; 64],
                ..Default::default()
            },
        ));
        for orphan in 10_000u64..10_500 {
            backend.upload(Upload::ReleaseMesh(orphan));
        }
        {
            let inner = backend.inner.lock().unwrap();
            assert!(
                inner.pending_orphan_releases.len() <= MAX_PENDING_ORPHAN_RELEASES,
                "orphan ReleaseMesh entries must be strictly bounded"
            );
        }

        let log = Arc::new(Mutex::new(Vec::new()));
        backend.install(DetailedRecorder(Arc::clone(&log)));
        backend.flush();
        let events = log.lock().unwrap().clone();

        let pos = |needle: &str| {
            events
                .iter()
                .position(|e| e == needle)
                .unwrap_or_else(|| panic!("missing `{needle}` in {events:?}"))
        };
        assert!(
            pos("create_buf:50") < pos("release_buf:50"),
            "folded CreateBuffer(50) must survive and replay before retained ReleaseBuffer(50): {events:?}"
        );
        assert!(
            pos("upload_tex:1") < pos("shadow_mode:1"),
            "UploadTexture(1) must replay BEFORE folded SetShadowSamplingMode(1): {events:?}"
        );
        assert!(
            pos("shadow_mode:1") < pos("color_space:1"),
            "folded SetShadowSamplingMode(1) must replay BEFORE retained Frame 1 commands: {events:?}"
        );
        assert!(
            pos("upload_tex:1") < pos("color_space:1"),
            "superseded UploadTexture(1) must replay BEFORE retained Frame 1 commands: {events:?}"
        );
    }

    #[test]
    fn pending_fold_does_not_clobber_newer_material_upload_or_resurrect_release() {
        struct MatRecorder(Arc<Mutex<Vec<(u64, String)>>>);
        impl Rendering for MatRecorder {
            fn apply(&mut self, upload: Upload) {
                match upload {
                    Upload::UpdateMaterial(h, m) => {
                        self.0.lock().unwrap().push((h, m.shader));
                    }
                    Upload::ReleaseMaterial(h) => {
                        self.0.lock().unwrap().push((h, "RELEASED".into()));
                    }
                    _ => {}
                }
            }
            fn execute(&mut self, commands: CommandBatch) {
                let mut log = self.0.lock().unwrap();
                for cmd in commands.commands() {
                    if let Command::UpdateMaterial(u) = cmd {
                        log.push((u.handle, u.shader.as_str().to_string()));
                    }
                }
            }
            fn shader_warmup(&mut self, _request: ShaderWarmupRequest) -> Result<String, String> {
                Ok("{}".into())
            }
        }

        let backend: Backend<MatRecorder> = Backend::default();

        // Frame 0 submits inline Command::UpdateMaterial for mat 10 (blue) and mat 20 (old).
        let mut frame0 = CommandBatch::default();
        let kw = frame0.push_names([]);
        let props = frame0.push_properties([]);
        frame0.push(Command::UpdateMaterial(commands::UpdateMaterial {
            handle: 10,
            shader: PropName::intern("Shader/StaleBlue"),
            render_queue: 2000,
            keywords: kw,
            properties: props,
        }));
        frame0.push(Command::UpdateMaterial(commands::UpdateMaterial {
            handle: 20,
            shader: PropName::intern("Shader/WillRelease"),
            render_queue: 2000,
            keywords: kw,
            properties: props,
        }));
        frame0.push(Command::EndFrame);
        backend.submit(frame0);

        // Before Frame 0 folds: mat 10 is updated via Upload::UpdateMaterial (green) and mat 20
        // is released via Upload::ReleaseMaterial.
        backend.upload(Upload::UpdateMaterial(
            10,
            owned::Material {
                shader: "Shader/NewerGreen".into(),
                render_queue: 2000,
                keywords: Vec::new(),
                properties: Vec::new(),
                index: Default::default(),
            },
        ));
        backend.upload(Upload::ReleaseMaterial(20));

        // Frame 1 triggers folding of Frame 0.
        let mut frame1 = CommandBatch::default();
        frame1.push(Command::EndFrame);
        backend.submit(frame1);

        let log = Arc::new(Mutex::new(Vec::new()));
        backend.install(MatRecorder(Arc::clone(&log)));
        backend.flush();
        let events = log.lock().unwrap().clone();

        let mat10: Vec<&str> = events
            .iter()
            .filter(|(h, _)| *h == 10)
            .map(|(_, s)| s.as_str())
            .collect();
        assert_eq!(
            mat10,
            vec!["Shader/NewerGreen"],
            "folded Frame 0 Command::UpdateMaterial(10) must not clobber newer Upload::UpdateMaterial(10): {events:?}"
        );
        let mat20: Vec<&str> = events
            .iter()
            .filter(|(h, _)| *h == 20)
            .map(|(_, s)| s.as_str())
            .collect();
        assert!(
            mat20.is_empty(),
            "folded Frame 0 Command::UpdateMaterial(20) must not resurrect released material 20: {events:?}"
        );
    }

    #[test]
    fn threaded_presenter_lifecycle_affinity_drop_order_and_reinstall() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct LifecycleRenderer {
            events: Arc<Mutex<Vec<(String, std::thread::ThreadId, Option<String>)>>>,
            frames_executed: Arc<AtomicUsize>,
        }

        impl LifecycleRenderer {
            fn record(&self, label: impl Into<String>) {
                let current = std::thread::current();
                self.events.lock().unwrap().push((
                    label.into(),
                    current.id(),
                    current.name().map(str::to_string),
                ));
            }
        }

        impl Drop for LifecycleRenderer {
            fn drop(&mut self) {
                self.record("drop_renderer");
            }
        }

        impl Rendering for LifecycleRenderer {
            fn apply(&mut self, _upload: Upload) {
                self.record("upload");
            }
            fn execute(&mut self, commands: CommandBatch) {
                for cmd in commands.commands() {
                    match cmd {
                        Command::ColorSpace(n) => self.record(format!("exec_cs:{n}")),
                        Command::EndFrame => {
                            let idx = self.frames_executed.fetch_add(1, Ordering::AcqRel) + 1;
                            self.record(format!("exec_end:{idx}"));
                        }
                        Command::Plugin(_) => self.record("exec_plugin"),
                        _ => {}
                    }
                }
            }
            fn flush_deferred(&mut self) {
                self.record("flush_deferred");
            }
            fn shader_warmup(&mut self, _request: ShaderWarmupRequest) -> Result<String, String> {
                self.record("shader_warmup");
                Ok("{}".into())
            }
        }

        struct MockPresenter {
            events: Arc<Mutex<Vec<(String, std::thread::ThreadId, Option<String>)>>>,
            has_surface: bool,
            size: (u32, u32),
            presents: usize,
        }

        impl MockPresenter {
            fn record(&self, label: impl Into<String>) {
                let current = std::thread::current();
                self.events.lock().unwrap().push((
                    label.into(),
                    current.id(),
                    current.name().map(str::to_string),
                ));
            }
        }

        impl RenderThreadPresenter<LifecycleRenderer> for MockPresenter {
            fn on_end_frame(&mut self, _renderer: &mut LifecycleRenderer, end_frames: usize) {
                if self.has_surface {
                    self.presents += 1;
                    self.record(format!(
                        "present:{}x{}:n={}:ef={}",
                        self.size.0, self.size.1, self.presents, end_frames
                    ));
                } else {
                    self.record("present_skipped_suspended");
                }
            }

            fn on_before_renderer_drop(&mut self) {
                self.has_surface = false;
                self.record("destroy_surface_before_renderer_drop");
            }

            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
        }

        impl Drop for MockPresenter {
            fn drop(&mut self) {
                self.record("drop_presenter_resources");
            }
        }

        let caller_tid = std::thread::current().id();
        let backend: Backend<LifecycleRenderer> = Backend::default();

        // Pre-install pending upload/command + control: failed init preserves pending queue.
        backend.upload(Upload::ReleaseMesh(1));
        let err = backend.install_on_render_thread::<(), &'static str, _>(|| Err("no gpu"));
        assert_eq!(err, Err("no gpu"));
        assert!(!backend.has_thread_pinned_presenter());

        // Real threaded install: init + pending drain run exclusively on "Unbound Render".
        let events = Arc::new(Mutex::new(Vec::new()));
        let frames_executed = Arc::new(AtomicUsize::new(0));
        let ev_init = Arc::clone(&events);
        let fe_init = Arc::clone(&frames_executed);
        let render_tid = backend
            .install_on_render_thread(move || {
                let tid = std::thread::current().id();
                ev_init.lock().unwrap().push((
                    "init".into(),
                    tid,
                    std::thread::current().name().map(str::to_string),
                ));
                let renderer = LifecycleRenderer {
                    events: Arc::clone(&ev_init),
                    frames_executed: fe_init,
                };
                let presenter = MockPresenter {
                    events: ev_init,
                    has_surface: true,
                    size: (1080, 2400),
                    presents: 0,
                };
                Ok::<_, ()>((
                    renderer,
                    Box::new(presenter) as Box<dyn RenderThreadPresenter<LifecycleRenderer>>,
                    tid,
                ))
            })
            .expect("threaded install");
        assert_ne!(render_tid, caller_tid);
        assert!(backend.has_thread_pinned_presenter());

        // Frame 1 via raw command stream: ColorSpace(1) + EndFrame -> presents on render thread.
        let raw_cs1_end: [u8; 6] = [19, 1, 0, 0, 0, 2];
        assert!(backend.submit_raw(&raw_cs1_end, 1));

        // Plugin event must NOT retire a thread-pinned presenter to direct mode.
        backend.submit(vec![plugin_event()].into());
        assert!(!backend.is_direct());
        assert!(backend.has_thread_pinned_presenter());

        // SuspendSurface barrier: drains Frame 1 + plugin, destroys surface synchronously.
        backend
            .call_with_presenter(|r, p| {
                r.flush_deferred();
                let mp = p
                    .expect("presenter")
                    .as_any_mut()
                    .downcast_mut::<MockPresenter>()
                    .unwrap();
                mp.has_surface = false;
                mp.record("suspend_surface");
            })
            .expect("suspend barrier");

        // Submit Frame 2 while suspended: executes without panic/deadlock and skips present.
        backend.submit(vec![Command::ColorSpace(2), Command::EndFrame].into());
        // Synchronous ReadPixels-style call while suspended stays FIFO-ordered without deadlock.
        let seen_while_suspended = backend
            .call(|r| {
                r.record("read_pixels_suspended");
                r.frames_executed.load(Ordering::Acquire)
            })
            .expect("read_pixels while suspended");
        assert_eq!(seen_while_suspended, 2);

        // RecreateSurface barrier + Resize FIFO + Frame 3 -> presents with updated size.
        let recreated = backend
            .call_with_presenter(|_r, p| {
                let mp = p
                    .expect("presenter")
                    .as_any_mut()
                    .downcast_mut::<MockPresenter>()
                    .unwrap();
                mp.has_surface = true;
                mp.size = (1200, 2600);
                mp.record("recreate_surface");
                mp.size
            })
            .expect("recreate barrier");
        assert_eq!(recreated, (1200, 2600));

        assert!(backend.post_with_presenter(|_r, p| {
            let mp = p
                .expect("presenter")
                .as_any_mut()
                .downcast_mut::<MockPresenter>()
                .unwrap();
            mp.size = (2600, 1200);
            mp.record("resize");
        }));

        backend.submit(vec![Command::ColorSpace(3), Command::EndFrame].into());
        let seen_after_resume = backend
            .call(|r| {
                r.record("read_pixels_active");
                r.frames_executed.load(Ordering::Acquire)
            })
            .expect("read_pixels after resume");
        assert_eq!(seen_after_resume, 3);

        // Shutdown drains FIFO, destroys surface BEFORE dropping renderer BEFORE dropping resources.
        backend.shutdown_to_pending();
        assert!(!backend.has_thread_pinned_presenter());

        let log = events.lock().unwrap().clone();
        for (label, tid, name) in &log {
            assert_eq!(
                *tid, render_tid,
                "event `{label}` ran on wrong thread (expected Unbound Render)"
            );
            assert_eq!(
                name.as_deref(),
                Some("Unbound Render"),
                "event `{label}` thread name mismatch"
            );
        }
        let labels: Vec<&str> = log.iter().map(|(s, _, _)| s.as_str()).collect();
        let idx = |needle: &str| {
            labels
                .iter()
                .position(|&s| s == needle)
                .unwrap_or_else(|| panic!("missing `{needle}` in {labels:?}"))
        };
        assert!(idx("init") < idx("upload"));
        assert!(idx("upload") < idx("exec_cs:1"));
        assert!(idx("exec_end:1") < idx("present:1080x2400:n=1:ef=1"));
        assert!(idx("present:1080x2400:n=1:ef=1") < idx("exec_plugin"));
        assert!(idx("exec_plugin") < idx("suspend_surface"));
        assert!(idx("suspend_surface") < idx("exec_end:2"));
        assert!(idx("exec_end:2") < idx("present_skipped_suspended"));
        assert!(idx("present_skipped_suspended") < idx("read_pixels_suspended"));
        assert!(idx("read_pixels_suspended") < idx("recreate_surface"));
        assert!(idx("recreate_surface") < idx("resize"));
        assert!(idx("resize") < idx("exec_end:3"));
        assert!(idx("exec_end:3") < idx("present:2600x1200:n=2:ef=1"));
        assert!(idx("present:2600x1200:n=2:ef=1") < idx("read_pixels_active"));
        assert!(
            idx("destroy_surface_before_renderer_drop") < idx("drop_renderer"),
            "EGLSurface/SurfacePresenter MUST drop BEFORE UnityRenderer: {labels:?}"
        );
        assert!(
            idx("drop_renderer") < idx("drop_presenter_resources"),
            "UnityRenderer MUST drop BEFORE RenderResources: {labels:?}"
        );

        // Control: reinstall on a fresh render thread succeeds cleanly after shutdown_to_pending.
        let events2 = Arc::new(Mutex::new(Vec::new()));
        let ev2 = Arc::clone(&events2);
        let tid2 = backend
            .install_on_render_thread(move || {
                let tid = std::thread::current().id();
                let renderer = LifecycleRenderer {
                    events: Arc::clone(&ev2),
                    frames_executed: Arc::new(AtomicUsize::new(0)),
                };
                let presenter = MockPresenter {
                    events: ev2,
                    has_surface: true,
                    size: (800, 600),
                    presents: 0,
                };
                Ok::<_, ()>((
                    renderer,
                    Box::new(presenter) as Box<dyn RenderThreadPresenter<LifecycleRenderer>>,
                    tid,
                ))
            })
            .expect("reinstall after shutdown");
        assert_ne!(tid2, caller_tid);
        backend.submit(vec![Command::EndFrame].into());
        backend.shutdown_to_pending();
        let labels2: Vec<String> = events2
            .lock()
            .unwrap()
            .iter()
            .map(|(s, _, _)| s.clone())
            .collect();
        assert!(labels2.iter().any(|s| s == "present:800x600:n=1:ef=1"));
    }

    #[test]
    fn threaded_max_in_flight_backpressure_and_barrier_never_deadlock() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        struct GatedRenderer {
            frame1_entered: Arc<std::sync::Barrier>,
            frame1_release: Arc<(Mutex<bool>, Condvar)>,
            order: Arc<Mutex<Vec<String>>>,
        }

        impl Rendering for GatedRenderer {
            fn apply(&mut self, _: Upload) {}
            fn execute(&mut self, commands: CommandBatch) {
                for cmd in commands.commands() {
                    if let Command::ColorSpace(n) = *cmd {
                        self.order.lock().unwrap().push(format!("exec:{n}"));
                        if n == 1 {
                            self.frame1_entered.wait();
                            let (lock, cv) = &*self.frame1_release;
                            let mut go = lock.lock().unwrap();
                            while !*go {
                                go = cv.wait(go).unwrap();
                            }
                        }
                    }
                }
            }
            fn shader_warmup(&mut self, _: ShaderWarmupRequest) -> Result<String, String> {
                Ok("{}".into())
            }
        }

        struct GatedPresenter {
            present1_release: Arc<(Mutex<bool>, Condvar)>,
            present_entered: Arc<AtomicBool>,
            order: Arc<Mutex<Vec<String>>>,
            presents: usize,
        }

        impl RenderThreadPresenter<GatedRenderer> for GatedPresenter {
            fn on_before_execute(
                &mut self,
                _r: &mut GatedRenderer,
                _commands: &CommandBatch,
                _end_frames: usize,
            ) {
                self.order
                    .lock()
                    .unwrap()
                    .push(format!("before_exec:{}", self.presents + 1));
            }

            fn on_end_frame(&mut self, _r: &mut GatedRenderer, _end_frames: usize) {
                self.presents += 1;
                self.order
                    .lock()
                    .unwrap()
                    .push(format!("present_start:{}", self.presents));
                if self.presents == 1 {
                    self.present_entered.store(true, Ordering::Release);
                    let (lock, cv) = &*self.present1_release;
                    let mut go = lock.lock().unwrap();
                    while !*go {
                        go = cv.wait(go).unwrap();
                    }
                }
                self.order
                    .lock()
                    .unwrap()
                    .push(format!("present_done:{}", self.presents));
            }
            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
        }

        let frame1_entered = Arc::new(std::sync::Barrier::new(2));
        let frame1_release = Arc::new((Mutex::new(false), Condvar::new()));
        let present1_release = Arc::new((Mutex::new(false), Condvar::new()));
        let present_entered = Arc::new(AtomicBool::new(false));
        let order = Arc::new(Mutex::new(Vec::new()));

        let backend = Arc::new(Backend::<GatedRenderer>::default());
        {
            let fe = Arc::clone(&frame1_entered);
            let fr = Arc::clone(&frame1_release);
            let pr = Arc::clone(&present1_release);
            let pe = Arc::clone(&present_entered);
            let ord = Arc::clone(&order);
            backend
                .install_on_render_thread(move || {
                    let r = GatedRenderer {
                        frame1_entered: fe,
                        frame1_release: fr,
                        order: Arc::clone(&ord),
                    };
                    let p = GatedPresenter {
                        present1_release: pr,
                        present_entered: pe,
                        order: ord,
                        presents: 0,
                    };
                    Ok::<_, ()>((
                        r,
                        Box::new(p) as Box<dyn RenderThreadPresenter<GatedRenderer>>,
                        (),
                    ))
                })
                .unwrap();
        }

        // Submit Frame 1 -> occupies slot 1 (`in_flight_frames == 1`).
        backend.submit(vec![Command::ColorSpace(1), Command::EndFrame].into());
        // Wait until Frame 1 is actively executing on "Unbound Render".
        frame1_entered.wait();

        // Submit Frame 2 -> MUST overlap immediately without blocking (`in_flight_frames == 2`).
        backend.submit(vec![Command::ColorSpace(2), Command::EndFrame].into());

        // A producer submitting Frame 3 MUST block on `MAX_IN_FLIGHT_FRAMES == 2` even while
        // Frame 1 is in `on_end_frame` (present must complete BEFORE `complete_frames`).
        let frame3_submitted = Arc::new(AtomicBool::new(false));
        let f3_flag = Arc::clone(&frame3_submitted);
        let b3_frame = Arc::clone(&backend);
        let frame3_thread = std::thread::spawn(move || {
            b3_frame.submit(vec![Command::ColorSpace(3), Command::EndFrame].into());
            f3_flag.store(true, Ordering::Release);
        });

        // Meanwhile, enqueue a synchronous non-frame `call_with_presenter` (SuspendSurface)
        // barrier AND a synchronous `call` (sync readback) barrier while `in_flight_frames == 2`!
        // Neither may block on `frame_slot`.
        let barrier_done = Arc::new(AtomicBool::new(false));
        let bd_flag = Arc::clone(&barrier_done);
        let b_barrier = Arc::clone(&backend);
        let ord_barrier = Arc::clone(&order);
        let barrier_thread = std::thread::spawn(move || {
            let ord_suspend = Arc::clone(&ord_barrier);
            let res = b_barrier.call_with_presenter(move |_r, _p| {
                ord_suspend.lock().unwrap().push("suspend_barrier".into());
                42u32
            });
            assert_eq!(res, Some(42));
            let readback_res = b_barrier.call(move |_r| {
                ord_barrier.lock().unwrap().push("sync_readback".into());
                7u32
            });
            assert_eq!(readback_res, Some(7));
            bd_flag.store(true, Ordering::Release);
        });

        std::thread::sleep(Duration::from_millis(25));
        assert!(
            !frame3_submitted.load(Ordering::Acquire),
            "Frame 3 must stay backpressured while 2 frames are in flight"
        );
        assert!(!barrier_done.load(Ordering::Acquire));

        // Release Frame 1 execute, holding it inside `on_end_frame` (present).
        {
            let (lock, cv) = &*frame1_release;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        while !present_entered.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        std::thread::sleep(Duration::from_millis(20));
        assert!(
            !frame3_submitted.load(Ordering::Acquire),
            "Frame 3 MUST remain backpressured until Frame 1's on_end_frame present finishes"
        );

        // Release Frame 1 present -> unblocks `complete_frames(1)`, drains Frame 2, barrier,
        // readback, and Frame 3 without deadlock.
        {
            let (lock, cv) = &*present1_release;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        barrier_thread.join().unwrap();
        frame3_thread.join().unwrap();
        assert!(barrier_done.load(Ordering::Acquire));
        assert!(frame3_submitted.load(Ordering::Acquire));
        backend.shutdown_to_pending();

        let ord = order.lock().unwrap().clone();
        let pos = |s: &str| ord.iter().position(|x| x == s).unwrap();
        assert!(pos("before_exec:1") < pos("exec:1"));
        assert!(pos("exec:1") < pos("present_start:1"));
        assert!(pos("present_start:1") < pos("present_done:1"));
        assert!(pos("present_done:1") < pos("before_exec:2"));
        assert!(pos("before_exec:2") < pos("exec:2"));
        assert!(pos("exec:2") < pos("present_done:2"));
        assert!(
            pos("present_done:2") < pos("suspend_barrier"),
            "suspend barrier must drain both in-flight frames before running: {ord:?}"
        );
        assert!(
            pos("suspend_barrier") < pos("sync_readback"),
            "sync readback barrier runs in strict FIFO order after suspend barrier: {ord:?}"
        );
        assert!(
            pos("suspend_barrier") < pos("exec:3"),
            "non-frame barrier pushed while Frame 3 was waiting on frame_slot runs before Frame 3: {ord:?}"
        );
    }

    #[test]
    fn threaded_upload_mesh_deformed_native_is_zero_race_across_frame_overwrite() {
        use unbound_world::skinning::{
            NativeBoneWeight, NativeRetainedSkinJob, NativeSkinBounds, NativeSkinSourceDesc,
            SKIN_FLAG_IS_SKINNED, api as skin_api,
        };

        let _skin_lock = crate::gpu_test_lock();
        unbound_world::skinning::reset_retained_store();

        // Create a 2-vertex retained skinning source & output.
        let src_pos = [[1.0_f32, 0.0, 0.0], [0.0, 2.0, 0.0]];
        let src_norm = [[0.0_f32, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let src_tan = [[1.0_f32, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, -1.0]];
        let weights = [
            NativeBoneWeight {
                weight0: 1.0,
                ..Default::default()
            },
            NativeBoneWeight {
                weight0: 1.0,
                ..Default::default()
            },
        ];
        let desc = NativeSkinSourceDesc {
            vertex_count: 2,
            flags: 0,
            positions: src_pos.as_ptr(),
            normals: src_norm.as_ptr(),
            tangents: src_tan.as_ptr(),
            fixed_weights: weights.as_ptr(),
            fixed_weights_len: 2,
            var_counts: std::ptr::null(),
            var_counts_len: 0,
            var_offsets: std::ptr::null(),
            var_offsets_len: 0,
            var_influences: std::ptr::null(),
            var_influences_len: 0,
            blend_shape_count: 0,
            blend_frame_total: 0,
            blend_shape_frame_counts: std::ptr::null(),
            blend_frames: std::ptr::null(),
        };
        let api = skin_api();
        let source_id = (api.source_upsert)(0, &desc);
        let output_id = (api.output_create)();
        assert_ne!(source_id, 0);
        assert_ne!(output_id, 0);

        let translation_mat = |tx: f32, ty: f32, tz: f32| -> [f32; 16] {
            [
                1.0, 0.0, 0.0, 0.0, // col 0
                0.0, 1.0, 0.0, 0.0, // col 1
                0.0, 0.0, 1.0, 0.0, // col 2
                tx, ty, tz, 1.0, // col 3
            ]
        };
        let identity = translation_mat(0.0, 0.0, 0.0);
        let run_skin = |tx: f32, ty: f32, tz: f32| {
            let mat = translation_mat(tx, ty, tz);
            let mut bounds = NativeSkinBounds::default();
            let job = NativeRetainedSkinJob {
                source_id,
                output_id,
                flags: SKIN_FLAG_IS_SKINNED,
                max_bones: 4,
                bone_count: 1,
                blend_weight_count: 0,
                matrices: &mat,
                normal_matrices: &identity,
                fallback: identity,
                normal_fallback: identity,
                blend_weights: std::ptr::null(),
                out_bounds: &mut bounds,
            };
            assert_eq!((api.skin_mesh_retained)(&job), 1);
        };

        struct DeformCapture {
            gate: Arc<(Mutex<usize>, Condvar)>,
            captured: Arc<Mutex<Vec<(u64, Vec<[f32; 3]>, usize)>>>,
            captured_cv: Arc<Condvar>,
        }

        impl Rendering for DeformCapture {
            fn apply(&mut self, upload: Upload) {
                if let Upload::UploadMeshDeformedNative { handle, snapshot } = upload {
                    let ptr = Arc::as_ptr(&snapshot) as usize;
                    let positions = snapshot.positions.clone();
                    // Drop `snapshot` BEFORE notifying the caller so `Arc::strong_count` is
                    // guaranteed to be 1 before Frame 4 acquires a writable front buffer.
                    drop(snapshot);
                    let mut cap = self.captured.lock().unwrap();
                    cap.push((handle, positions, ptr));
                    drop(cap);
                    self.captured_cv.notify_all();
                }
            }
            fn execute(&mut self, commands: CommandBatch) {
                for cmd in commands.commands() {
                    if let &Command::ColorSpace(gate_id) = cmd
                        && gate_id >= 70
                    {
                        let needed = (gate_id - 70) as usize;
                        let (lock, cv) = &*self.gate;
                        let mut released = lock.lock().unwrap();
                        while *released < needed {
                            released = cv.wait(released).unwrap();
                        }
                    }
                }
            }
            fn shader_warmup(&mut self, _: ShaderWarmupRequest) -> Result<String, String> {
                Ok("{}".into())
            }
        }

        let gate = Arc::new((Mutex::new(0usize), Condvar::new()));
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_cv = Arc::new(Condvar::new());

        let backend = Backend::<DeformCapture>::default();
        backend.install(DeformCapture {
            gate: Arc::clone(&gate),
            captured: Arc::clone(&captured),
            captured_cv: Arc::clone(&captured_cv),
        });
        assert!(!backend.is_direct());

        // Block "Unbound Render" at gate 1 so Frame 1's deformed upload stays queued while
        // Frames 2 and 3 skin into the exact same `output_id`.
        backend.submit(vec![Command::ColorSpace(71)].into());

        // Frame 1: skin Pose A (+10, +20, +30) and submit threaded native deformed upload,
        // followed by gate 2 so we can drain Frame 1 while keeping Frames 2 & 3 in flight!
        run_skin(10.0, 20.0, 30.0);
        assert!(
            backend.try_upload_mesh_deformed_native(42, output_id),
            "threaded backend must accept try_upload_mesh_deformed_native without Vec fallback"
        );
        backend.submit(vec![Command::ColorSpace(72)].into());

        // Control: Frame 2 AND Frame 3 overwrite the SAME `output_id` with Pose B and Pose C
        // BEFORE Frame 1 has even been dequeued on "Unbound Render" (covers
        // `MAX_IN_FLIGHT_FRAMES == 2` where 2 frames are queued while a 3rd skins)!
        run_skin(99.0, 88.0, 77.0);
        assert!(backend.try_upload_mesh_deformed_native(42, output_id));
        run_skin(44.0, 55.0, 66.0);
        assert!(backend.try_upload_mesh_deformed_native(42, output_id));

        // Release ONLY gate 1 so Frame 1's upload completes and drops its `Arc`, while
        // Frames 2 & 3 remain blocked behind gate 2 (still concurrently in flight!).
        {
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = 1;
            cv.notify_all();
        }
        {
            let mut cap = captured.lock().unwrap();
            while cap.is_empty() {
                cap = captured_cv.wait(cap).unwrap();
            }
        }

        // Steady-state recycling check WITH 2 FRAMES STILL IN FLIGHT: Frame 4 must recycle
        // Frame 1's exact snapshot Arc without allocating a 4th buffer!
        run_skin(5.0, 6.0, 7.0);
        assert!(backend.try_upload_mesh_deformed_native(42, output_id));

        // Release gate 2 and flush all remaining frames.
        {
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = 2;
            cv.notify_all();
        }
        backend.flush();

        let cap = captured.lock().unwrap().clone();
        assert_eq!(cap.len(), 4);
        // Frame 1 received exact Pose A (uncorrupted by Frame 2/3 concurrent overwrites).
        assert_eq!(cap[0].0, 42);
        assert_eq!(cap[0].1, vec![[11.0, 20.0, 30.0], [10.0, 22.0, 30.0]]);
        // Frame 2 received exact Pose B in a distinct snapshot Arc.
        assert_eq!(cap[1].0, 42);
        assert_eq!(cap[1].1, vec![[100.0, 88.0, 77.0], [99.0, 90.0, 77.0]]);
        // Frame 3 received exact Pose C in a third distinct snapshot Arc.
        assert_eq!(cap[2].0, 42);
        assert_eq!(cap[2].1, vec![[45.0, 55.0, 66.0], [44.0, 57.0, 66.0]]);
        assert_ne!(cap[0].2, cap[1].2);
        assert_ne!(cap[1].2, cap[2].2);
        assert_ne!(cap[0].2, cap[2].2);
        // Frame 4 (skinned while Frames 2 & 3 were STILL in flight!) recycled Frame 1's exact Arc.
        assert_eq!(cap[3].1, vec![[6.0, 6.0, 7.0], [5.0, 8.0, 7.0]]);
        assert_eq!(
            cap[3].2, cap[0].2,
            "steady-state frame with 2 frames in flight must recycle Frame 1's exact snapshot Arc"
        );

        unbound_world::skinning::reset_retained_store();
    }

    #[test]
    fn screen_readback_flag_triggers_only_for_screen_handle_zero() {
        use std::sync::atomic::Ordering;

        let backend = GpuBackend::new();
        let flag = backend.screen_readback_requested();
        assert!(!flag.load(Ordering::Acquire));

        // Control: reading an offscreen render texture (`handle != 0`) does NOT disable direct swapchain.
        let _ = backend.read_pixels(99, [0, 0, 4, 4], false);
        let _ = backend.read_texture(99, 0, 0, [0, 0, 4, 4], TextureReadOptions::default());
        assert!(!flag.load(Ordering::Acquire));

        // Screen readback (`handle == 0`) immediately sets the shared atomic flag.
        let _ = backend.read_pixels(0, [0, 0, 4, 4], false);
        assert!(flag.load(Ordering::Acquire));
    }

    #[test]
    fn threaded_presenter_shared_handles_clear_on_render_thread_and_replace_on_reinstall() {
        struct DropProbe {
            label: &'static str,
            log: Arc<Mutex<Vec<(&'static str, std::thread::ThreadId)>>>,
        }
        impl Drop for DropProbe {
            fn drop(&mut self) {
                self.log
                    .lock()
                    .unwrap()
                    .push((self.label, std::thread::current().id()));
            }
        }

        struct FenceRenderer {
            fence: Arc<std::sync::atomic::AtomicU64>,
            _drop: DropProbe,
        }
        impl Rendering for FenceRenderer {
            fn apply(&mut self, _upload: Upload) {}
            fn execute(&mut self, _commands: CommandBatch) {}
            fn shader_warmup(&mut self, _request: ShaderWarmupRequest) -> Result<String, String> {
                Ok("{}".into())
            }
            fn graphics_fence_completed_atomic(&self) -> Option<Arc<std::sync::atomic::AtomicU64>> {
                Some(Arc::clone(&self.fence))
            }
        }

        struct LatestClearingPresenter {
            latest: Arc<Mutex<Option<DropProbe>>>,
            _drop: DropProbe,
        }
        impl RenderThreadPresenter<FenceRenderer> for LatestClearingPresenter {
            fn on_end_frame(&mut self, _renderer: &mut FenceRenderer, _end_frames: usize) {}
            fn on_before_renderer_drop(&mut self) {
                *self.latest.lock().unwrap() = None;
            }
            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
        }

        let main_tid = std::thread::current().id();
        let drops = Arc::new(Mutex::new(Vec::new()));
        let latest = Arc::new(Mutex::new(Some(DropProbe {
            label: "latest_view",
            log: Arc::clone(&drops),
        })));
        let fence1 = Arc::new(std::sync::atomic::AtomicU64::new(7));

        let backend = Backend::<FenceRenderer>::default();
        let flusher_probe = DropProbe {
            label: "staging_flusher",
            log: Arc::clone(&drops),
        };
        *backend.staging_flusher.lock().unwrap() = Some(Arc::new(move || {
            let _keep_alive = &flusher_probe;
        }));

        let render_tid_1 = {
            let drops = Arc::clone(&drops);
            let latest = Arc::clone(&latest);
            let fence1 = Arc::clone(&fence1);
            let tid_slot = Arc::new(Mutex::new(None));
            let tid_slot_c = Arc::clone(&tid_slot);
            backend
                .install_on_render_thread(move || -> Result<_, String> {
                    *tid_slot_c.lock().unwrap() = Some(std::thread::current().id());
                    Ok((
                        FenceRenderer {
                            fence: fence1,
                            _drop: DropProbe {
                                label: "renderer_1",
                                log: Arc::clone(&drops),
                            },
                        },
                        Box::new(LatestClearingPresenter {
                            latest,
                            _drop: DropProbe {
                                label: "presenter_1",
                                log: drops,
                            },
                        }),
                        (),
                    ))
                })
                .expect("install #1");
            let tid = tid_slot.lock().unwrap().expect("render tid #1");
            assert_ne!(tid, main_tid);
            tid
        };

        assert_eq!(
            backend
                .fence_completed
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .load(std::sync::atomic::Ordering::Acquire),
            7
        );

        // Shut down: staging_flusher, latest_view, renderer_1, and presenter_1 must ALL drop on
        // "Unbound Render" before shutdown returns, with latest_view strictly before renderer_1.
        backend.shutdown_to_pending();
        assert!(
            backend.fence_completed.read().unwrap().is_none(),
            "shared fence handle must be cleared on shutdown"
        );
        assert!(
            backend.staging_flusher.lock().unwrap().is_none(),
            "staging_flusher must be cleared on shutdown"
        );

        let drop_log = drops.lock().unwrap().clone();
        for (label, tid) in &drop_log {
            assert_eq!(
                *tid, render_tid_1,
                "{label} must drop on the owning render thread, not caller thread"
            );
        }
        let labels: Vec<&str> = drop_log.iter().map(|(l, _)| *l).collect();
        let pos = |name: &str| {
            labels
                .iter()
                .position(|l| *l == name)
                .unwrap_or_else(|| panic!("missing drop event {name} in {labels:?}"))
        };
        assert!(
            pos("latest_view") < pos("renderer_1"),
            "latest_view TextureView must drop BEFORE renderer_1: {labels:?}"
        );
        assert!(
            pos("renderer_1") < pos("presenter_1"),
            "renderer_1 must drop BEFORE presenter_1/RenderResources: {labels:?}"
        );
        assert!(
            labels.contains(&"staging_flusher"),
            "staging_flusher must drop on render thread before shutdown joins: {labels:?}"
        );

        // Reinstall renderer #2 with a fresh fence atomic: Backend must serve the new handle and
        // ignore mutations to the old handle.
        let fence2 = Arc::new(std::sync::atomic::AtomicU64::new(42));
        let fence2_c = Arc::clone(&fence2);
        let drops2 = Arc::clone(&drops);
        let latest2 = Arc::clone(&latest);
        backend
            .install_on_render_thread(move || -> Result<_, String> {
                Ok((
                    FenceRenderer {
                        fence: fence2_c,
                        _drop: DropProbe {
                            label: "renderer_2",
                            log: Arc::clone(&drops2),
                        },
                    },
                    Box::new(LatestClearingPresenter {
                        latest: latest2,
                        _drop: DropProbe {
                            label: "presenter_2",
                            log: drops2,
                        },
                    }),
                    (),
                ))
            })
            .expect("install #2");

        // Control: mutating old renderer #1's atomic does NOT affect Backend after reinstall.
        fence1.store(999, std::sync::atomic::Ordering::Release);
        assert_eq!(
            backend
                .fence_completed
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .load(std::sync::atomic::Ordering::Acquire),
            42
        );
        fence2.store(84, std::sync::atomic::Ordering::Release);
        assert_eq!(
            backend
                .fence_completed
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .load(std::sync::atomic::Ordering::Acquire),
            84
        );
        backend.shutdown_to_pending();
    }
}
