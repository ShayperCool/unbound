//! Renderer construction, deferred batching/hazard flushing, staging uploads, and resource apply.

use super::*;

/// Maximum coalesced CPU-to-GPU staging payload accumulated in a single deferred batch before
/// forcing a submission, bounding transient upload memory on large loads or offscreen runs while
/// keeping dynamic particle-heavy frames inside the reusable `StagingRing`.
pub(super) const MAX_STAGING_BATCH_BYTES: usize = 32 * 1024 * 1024;
/// Largest individual buffer upload coalesced through the shared staging buffer; larger single
/// uploads write directly via `wgpu::Queue::write_buffer` so the reusable staging buffer does not
/// grow to hold one-off giant assets.
pub(super) const MAX_COALESCED_UPLOAD_BYTES: usize = 4 * 1024 * 1024;
/// Maximum queued operations in a deferred mid-frame batch before forcing a submission (bounds
/// memory for offscreen workloads that do not issue `Command::EndFrame`).
pub(super) const MAX_DEFERRED_OPS: usize = 8192;
/// Maximum per-draw uniform slots in a deferred mid-frame batch before forcing a submission.
pub(super) const MAX_DEFERRED_UNIFORMS: usize = 65_536;
/// Oversized reusable staging buffers above this threshold are released after idle frames.
pub(super) const STAGING_HIGH_WATER_BYTES: u64 = 1024 * 1024;
/// Idle frames before an oversized reusable staging buffer is released.
pub(super) const STAGING_HIGH_WATER_IDLE_FRAMES: u64 = 8;
/// Maximum pooled `Pass::items` vectors retained across frames for FIFO per-pass reuse.
pub(super) const MAX_POOLED_PASS_ITEMS: usize = 32;
/// Maximum retained capacity of one pooled `Pass::items` vector (prevents one-off giant spikes).
pub(super) const MAX_POOLED_PASS_ITEM_CAP: usize = 16_384;
/// Maximum retained capacity of `passes_scratch`.
pub(super) const MAX_POOLED_PASSES_CAP: usize = 512;
/// Idle frames before transient feedback/repack/resolve helper GPU resources are released.
pub(super) const TRANSIENT_GPU_CACHE_IDLE_FRAMES: u64 = 60;
/// Idle frames before unused GrabPass/framebuffer-fetch textures are released from VRAM.
pub(super) const GRAB_TEXTURE_IDLE_FRAMES: u64 = 120;
/// Maximum detached dynamic mesh buffers retained in the cross-frame reuse pool.
const MAX_POOLED_MESH_BUFFERS: usize = 32;
/// Maximum total VRAM bytes held in the detached dynamic mesh buffer pool.
#[cfg(any(target_os = "android", target_os = "ios"))]
const MAX_POOLED_MESH_BUFFER_BYTES: u64 = 4 * 1024 * 1024;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MAX_POOLED_MESH_BUFFER_BYTES: u64 = 16 * 1024 * 1024;

const MESH_VERTEX_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::VERTEX
    .union(wgpu::BufferUsages::STORAGE)
    .union(wgpu::BufferUsages::COPY_SRC);
const MESH_EXTRA_USAGE: wgpu::BufferUsages =
    wgpu::BufferUsages::VERTEX.union(wgpu::BufferUsages::STORAGE);
const MESH_INDEX_USAGE: wgpu::BufferUsages =
    wgpu::BufferUsages::INDEX.union(wgpu::BufferUsages::STORAGE);

/// GPU-to-GPU static vertex section copy scheduled when detaching a deformed mesh mid-frame
/// or expanding compact vertex sections.
pub(super) struct MeshSectionCopy {
    pub(super) source: wgpu::Buffer,
    pub(super) destination: wgpu::Buffer,
    pub(super) src_offset: u64,
    pub(super) dst_offset: u64,
    pub(super) size: u64,
}

/// A range of bytes uploaded once per submission via [`staging::StagingRing`] and copied
/// into `destination` in exact command-stream order inside the same `wgpu::CommandEncoder`.
/// A mapped `StagingRing` chunk written directly during pre-pass mesh uploads (eliminating the
/// CPU `pre_stage_uploads` -> mapped staging double-copy in `encode_frame`).
pub(super) struct DirectPreStageChunk {
    pub(super) chunk: staging::AcquiredChunk,
    pub(super) written: u64,
}

/// A buffer copy sourced from [`UnityRenderer::pre_stage_direct_chunks`].
pub(super) struct DirectPreStageCopy {
    pub(super) chunk_idx: usize,
    pub(super) src_offset: u64,
    pub(super) destination: wgpu::Buffer,
    pub(super) dst_offset: u64,
    pub(super) size: u64,
}

pub(super) struct StageCopy {
    pub(super) staging_offset: u64,
    pub(super) destination: wgpu::Buffer,
    pub(super) destination_offset: u64,
    pub(super) size: u64,
}

impl StageCopy {
    pub(super) fn append(
        staging: &mut Vec<u8>,
        destination: &wgpu::Buffer,
        destination_offset: u64,
        data: &[u8],
        padded_len: usize,
    ) -> Self {
        let staging_offset = staging.len() as u64;
        staging.extend_from_slice(data);
        if padded_len > data.len() {
            staging.resize(staging.len() + (padded_len - data.len()), 0);
        }
        Self {
            staging_offset,
            destination: destination.clone(),
            destination_offset,
            size: padded_len as u64,
        }
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        staging: &wgpu::Buffer,
        base_offset: u64,
    ) {
        encoder.copy_buffer_to_buffer(
            staging,
            base_offset + self.staging_offset,
            &self.destination,
            self.destination_offset,
            self.size,
        );
    }
}

/// An indirect draw's arguments copied on the GPU, after the work before the draw, into its
/// slot of [`IndirectArgsPool`], zeroing `startInstance` when the device's raw `SV_InstanceID`
/// starts at 0 (`!DeviceConventions::indirect_instance_id_from_start`: OpenGL Core and Metal;
/// `tests/projects/cmdbuffers` `render.indexed.startinstance.*`, `tests/projects/renderindirectwrapw`).
/// On Vulkan, raw `SV_InstanceID` includes `startInstance` (matching `UnityIndirect.cginc`'s
/// `SHADER_API_VULKAN` helpers), so the arguments are kept intact. The caller's buffer keeps its
/// arguments for the shader's `unity_IndirectDrawArgs` reads. Where `SV_VertexID` counts from the
/// draw's first vertex (`DeviceConventions::vertex_id_from_draw_start`), the base vertex (indexed)
/// or start vertex is zeroed too for programs that read no vertex inputs.
pub(super) struct ArgsCopy {
    pub(super) source: wgpu::Buffer,
    pub(super) source_offset: u64,
    pub(super) destination: wgpu::Buffer,
    pub(super) destination_offset: u64,
    pub(super) indexed: bool,
    pub(super) zero_first_vertex: bool,
    pub(super) zero_start_instance: bool,
}

impl ArgsCopy {
    pub(super) fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        // Indexed: index count, instance count, first index, base vertex, start instance (20 B);
        // non-indexed: vertex count, instance count, first vertex, start instance (16 B).
        // `IndirectArgsPool::clear_used_ranges` zeroes every allocated slot once at the start of
        // the encoder, so trailing zeroed words (`start_instance` and, right before it,
        // `first_vertex` / `base_vertex`) only need to be omitted from the copy length.
        let size = if self.indexed { INDIRECT_ARGS_SLOT } else { 16 };
        let counts = size - INDIRECT_START_INSTANCE_SIZE;
        if self.zero_start_instance {
            let copy_len = if self.zero_first_vertex {
                counts - INDIRECT_FIRST_VERTEX_SIZE
            } else {
                counts
            };
            encoder.copy_buffer_to_buffer(
                &self.source,
                self.source_offset,
                &self.destination,
                self.destination_offset,
                copy_len,
            );
        } else if self.zero_first_vertex {
            let prefix = counts - INDIRECT_FIRST_VERTEX_SIZE;
            encoder.copy_buffer_to_buffer(
                &self.source,
                self.source_offset,
                &self.destination,
                self.destination_offset,
                prefix,
            );
            encoder.copy_buffer_to_buffer(
                &self.source,
                self.source_offset + counts,
                &self.destination,
                self.destination_offset + counts,
                INDIRECT_START_INSTANCE_SIZE,
            );
        } else {
            encoder.copy_buffer_to_buffer(
                &self.source,
                self.source_offset,
                &self.destination,
                self.destination_offset,
                size,
            );
        }
    }
}

/// The base vertex and first bound vertex of a direct draw whose `SV_VertexID` must read the
/// index alone (`DeviceConventions::vertex_id_from_draw_start`; a non-indexed draw's start vertex
/// is its shape's base vertex here): a program that reads no vertex inputs draws without the
/// base vertex, which moves nothing else for it; one that does binds its vertex buffers from a
/// positive base vertex inside them (`vertices`), the same vertices with ids from the index. A
/// negative base vertex, or one past the buffers, stays added to the id (unmeasured).
pub(super) fn first_vertex_binding(
    base_vertex: i32,
    vertex_inputs: bool,
    vertices: u64,
) -> (i32, u32) {
    match base_vertex {
        0 => (0, 0),
        _ if !vertex_inputs => (0, 0),
        b if b > 0 && (b as u64) < vertices => (0, b as u32),
        b => (b, 0),
    }
}

/// The bytes of an indirect draw's base vertex (indexed) or start vertex argument.
pub(super) const INDIRECT_FIRST_VERTEX_SIZE: u64 = 4;

/// The bytes of an indirect draw's start instance argument.
pub(super) const INDIRECT_START_INSTANCE_SIZE: u64 = 4;
/// One slot of [`IndirectArgsPool`]: the indexed arguments' 20 bytes (the others use 16).
pub(super) const INDIRECT_ARGS_SLOT: u64 = 20;

/// Key deduplicating sanitized indirect draw argument copies within a single submission.
pub(super) type IndirectArgsCacheKey = (u64, u64, u64, bool, bool, bool);

/// The arguments buffer every indirect draw of a submission draws from, one slot each, grown by
/// doubling; slots are reused by the next submission, which the queue runs after this one.
#[derive(Default)]
pub(super) struct IndirectArgsPool {
    pub(super) buffer: Option<wgpu::Buffer>,
    pub(super) used: u64,
    /// Smaller buffers outgrown earlier in the same submission whose used prefix still needs
    /// bulk zeroing before their `ArgsCopy`s run.
    pub(super) retired_to_zero: Vec<(wgpu::Buffer, u64)>,
    /// Per-submission cache from `(args_handle, revision, offset, indexed, zero_first_vertex,
    /// zero_start_instance)` to the already-scheduled sanitized `(buffer, offset)`.
    pub(super) cache: HashMap<IndirectArgsCacheKey, (wgpu::Buffer, u64)>,
}

impl IndirectArgsPool {
    /// The next slot: its buffer and byte offset.
    pub(super) fn slot(&mut self, device: &wgpu::Device) -> (wgpu::Buffer, u64) {
        let offset = self.used * INDIRECT_ARGS_SLOT;
        if self
            .buffer
            .as_ref()
            .is_none_or(|b| b.size() < offset + INDIRECT_ARGS_SLOT)
        {
            if let Some(old) = self.buffer.take()
                && self.used > 0
            {
                self.retired_to_zero
                    .push((old, self.used * INDIRECT_ARGS_SLOT));
            }
            // Draws planned before keep the smaller buffer they copied into.
            let slots = (self.used + 1).next_power_of_two().max(64);
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("unbound indirect args"),
                size: slots * INDIRECT_ARGS_SLOT,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::INDIRECT,
                mapped_at_creation: false,
            }));
            self.used = 0;
        }
        let offset = self.used * INDIRECT_ARGS_SLOT;
        self.used += 1;
        (self.buffer.clone().unwrap(), offset)
    }

    /// Zeroes every slot allocated during this submission once at encoder start so individual
    /// `ArgsCopy`s never emit per-draw `clear_buffer` blits.
    pub(super) fn clear_used_ranges(&mut self, encoder: &mut wgpu::CommandEncoder) {
        for (buf, bytes) in self.retired_to_zero.drain(..) {
            if bytes > 0 {
                encoder.clear_buffer(&buf, 0, Some(bytes));
            }
        }
        if self.used > 0
            && let Some(buf) = &self.buffer
        {
            encoder.clear_buffer(buf, 0, Some(self.used * INDIRECT_ARGS_SLOT));
        }
    }

    pub(super) fn reset(&mut self) {
        self.used = 0;
        self.retired_to_zero.clear();
        self.cache.clear();
    }
}

/// Copies `bytes` into `shadow` at `destination_offset`, returning `false` without panicking
/// if the offset overflows or the target range exceeds `shadow.len()`.
pub(super) fn copy_into_shadow_checked(
    shadow: &mut [u8],
    destination_offset: u64,
    bytes: &[u8],
) -> bool {
    let Some(start) = usize::try_from(destination_offset).ok() else {
        return false;
    };
    let Some(end) = start.checked_add(bytes.len()) else {
        return false;
    };
    let Some(target) = shadow.get_mut(start..end) else {
        return false;
    };
    target.copy_from_slice(bytes);
    true
}

impl UnityRenderer {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: wgpu::Queue,
        resolver: Resolver,
        mut compiled: compiled::CompiledPrograms,
        presented: Arc<Mutex<Option<Presented>>>,
        conventions: DeviceConventions,
        rendering_measured: bool,
        pipeline_cache: Option<Arc<crate::vulkan_pipeline_cache::VulkanPipelineCache>>,
    ) -> Self {
        let adapter_info = adapter.get_info();
        let storage_caps = resources::StorageTextureCaps::query(&adapter, &device);
        compiled.set_worker_gpu_create_allowed(adapter_info.backend != wgpu::Backend::Gl);
        compiled.set_storage_caps(storage_caps);
        let vulkan_timing = vulkan_timing::VulkanFrameTiming::new(&device, &queue, &adapter_info);
        let pipelines = Pipelines::new(&device, pipeline_cache.clone());
        let mipmaps = mipmaps::Mipmaps::with_pipeline_cache(pipeline_cache.clone());
        let downlevel = adapter.get_downlevel_capabilities().flags;
        let indirect_execution = downlevel.contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION);
        let indirect_first_instance = device
            .features()
            .contains(wgpu::Features::INDIRECT_FIRST_INSTANCE);
        let view_formats_supported = downlevel.contains(wgpu::DownlevelFlags::VIEW_FORMATS);
        let defaults = resources::default_textures_with_options(
            &device,
            &queue,
            Some(view_formats_supported),
            false,
        );
        let defaults_srgb = (!view_formats_supported).then(|| {
            resources::default_textures_with_options(&device, &queue, Some(false), true)
                .into_iter()
                .collect()
        });
        let readback_hub = readback::AsyncReadbackHub::new(device.clone());
        #[cfg(target_os = "linux")]
        let vulkan_plugins = (unbound_graphics::current_device()
            == unbound_compat::GraphicsDevice::Vulkan)
            .then(|| plugins_vulkan::VulkanPlugins::new(&device, &queue))
            .flatten();
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let metal_plugins = (unbound_graphics::current_device()
            == unbound_compat::GraphicsDevice::Metal)
            .then(|| plugins_metal::MetalPlugins::new(&device, &queue))
            .flatten();
        #[cfg(target_os = "macos")]
        let metal_timing = (unbound_graphics::current_device()
            == unbound_compat::GraphicsDevice::Metal)
            .then(|| metal_timing::MetalFrameTiming::new(&device, &queue))
            .flatten();
        #[cfg(target_os = "macos")]
        let metal_fence_queue = metal_timing::MetalFenceSignaler::new(&queue);
        UnityRenderer {
            gpu: GpuContext {
                adapter,
                device,
                queue,
                pipeline_cache,
                conventions,
                stored_depth_reads: resources::stored_depth_reads(&adapter_info),
                warn_stored_depth_fallback: resources::warns_stored_depth_fallback(&adapter_info),
                is_gles: adapter_info.backend == wgpu::Backend::Gl,
                indirect_execution,
                indirect_first_instance,
                view_formats_supported,
                storage_caps,
                vulkan_strict_shadow_compare: resources::uses_vulkan_strict_shadow_compare(
                    rendering_measured,
                    conventions.device,
                    adapter_info.backend,
                ),
                plugins: Default::default(),
                #[cfg(target_os = "linux")]
                vulkan_plugins,
                #[cfg(any(target_os = "macos", target_os = "ios"))]
                metal_plugins,
                #[cfg(target_os = "macos")]
                metal_timing,
                #[cfg(target_os = "macos")]
                metal_fence_queue,
                vulkan_timing,
                #[cfg(any(target_os = "macos", target_os = "ios"))]
                plugin_target_drawn: false,
                #[cfg(any(target_os = "macos", target_os = "ios"))]
                plugin_redirect: Default::default(),
                frames_completed: Default::default(),
                plugin_pass_open: false,
                fence_issued: 0,
                fence_completed: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                submit_count: 0,
                #[cfg(test)]
                tile_opt_stats: TileOptStats::default(),
            },
            resources: ResourceTables {
                meshes: HashMap::default(),
                mesh_buffers: HashMap::default(),
                mesh_buffer_meshes: Default::default(),
                mesh_build_scratch: Vec::new(),
                mesh_buffer_pool: Vec::new(),
                mesh_buffer_pool_bytes: 0,
                zero_extra: None,
                zero_uv: None,
                white_color: None,
                default_nt: None,
                textures: HashMap::default(),
                full_resolution: HashMap::default(),
                texture_mip_biases: HashMap::default(),
                texture_mip_limits: HashMap::default(),
                changed_mip_views: HashSet::default(),
                mipmap_limit: 0,
                defaults: defaults.into_iter().collect(),
                defaults_srgb,
                early_srgb_uploads: HashMap::default(),
                rt_srgb_packets: HashMap::default(),
                dim_defaults: HashMap::default(),
                depth_default: [None, None],
                integer_defaults: [None, None],
                integer_array_defaults: HashMap::default(),
                samplers: HashMap::default(),
                materials: HashMap::default(),
                material_stream_masks: Arc::new(std::sync::RwLock::new(HashMap::default())),
                buffers: HashMap::default(),
                empty_storage: None,
                anisotropy: [1, 9, 16],
                generation: 1,
                readback: Default::default(),
                readback_hub,
            },
            shaders: ShaderAndBindingCache {
                resolver,
                pipelines,
                compiled,
                error_program: None,
                mipmaps,
                kernels: Default::default(),
                compute_bindings: Default::default(),
                unaligned_count: None,
                framebuffer_resolve_layout: None,
                framebuffer_resolve_pipelines: Default::default(),
                framebuffer_resolve_groups: Vec::new(),
                depth_copy_pipelines: std::array::from_fn(|_| None),
                packed_bits_pipelines: HashMap::default(),
                depth_blit_pipelines: HashMap::default(),
                desaturate_pipelines: HashMap::default(),
                desaturate_scratch: None,
                desaturate_scratch_gen: 0,
                desaturate_uniform: None,
                desaturate_bind_group: None,
                selection_outline_pipelines: HashMap::default(),
                selection_outline_uniform: None,
                selection_outline_bind_group: None,
                msaa_seed_layout: None,
                msaa_seed_pipelines: HashMap::default(),
                depth_textures_sampled: HashSet::default(),
                bit_views: HashMap::default(),
                stencil_views: HashMap::default(),
                depth_main_groups: HashMap::default(),
                program_texture_groups: Default::default(),
                program_buffer_groups: Default::default(),
                fast_buffer_bgs: Default::default(),
                texture_group_epoch: 1,
                buffer_group_epoch: 1,
            },
            targets: RenderTargetState {
                screens: [None, None, None, None],
                screen_depth: None,
                screen_depth_needs_clear: false,
                direct_swapchain: None,
                last_screen_was_direct_swapchain: false,
                screen_readback_seen: false,
                direct_swapchain_readback_warned: false,
                framebuffer_fetch_seen: false,
                screen_slot: 0,
                prev_screen_slot: None,
                last_scene_slot: None,
                last_game_slot: None,
                screen_size: (1, 1),
                screen_touched: false,
                in_screen_frame: false,
                screen_in_pending_batch: false,
                screen_stand_in: 0,
                target_handles: (0, 0),
                target_extra_handles: Vec::new(),
                target_generation: 1,
                target_format_ids: Default::default(),
                target_resolved_generation: 0,
                target_resolved_color_space: -1,
                target_resolved_no_srgb_write: false,
                target_resolved_gamma_framebuffer_srgb: false,
                target_resolved_screen_slot: usize::MAX,
                target_resolved_screen_size: (0, 0),
                target_resolved_stand_in: u64::MAX,
                active_target_marked: (0, 0),
                pending_mips: Default::default(),
                pending_packed: Default::default(),
                resolve_history: Default::default(),
                resolve_targets: Default::default(),
                clean_depth_only_clear: HashMap::default(),
                discarded_msaa: HashSet::default(),
                framebuffer_dirty: true,
                depth_target: None,
                repack_textures: Vec::new(),
                feedback_copies: HashMap::default(),
                grabs: GrabSlots::default(),
                grab_last_frame: HashMap::default(),
                grabbed: HashSet::default(),
                color_space: 0,
                color_space_known: false,
                default_rendering_layer: 1,
            },
            batch: DrawBatchAndStagingState {
                deferred_passes: Vec::new(),
                passes_scratch: Vec::new(),
                pass_item_pool: VecDeque::new(),
                deferred_open: false,
                staging_uploads: Vec::new(),
                pre_stage_uploads: Vec::new(),
                pre_stage_copies: Vec::new(),
                pre_stage_direct_chunks: Vec::new(),
                pre_stage_direct_copies: Vec::new(),
                pre_stage_mesh_copies: Vec::new(),
                retired_mesh_buffers: Vec::new(),
                pre_stage_direct_targets: Default::default(),
                pre_stage_direct_bytes: 0,
                pre_stage_buffer_handles: Default::default(),
                staging_ring: Default::default(),
                staging_high_water_frame: 0,
                pending_gles_uploads: Vec::new(),
                pending_gles_upload_bytes: 0,
                pending_mesh_handles: Default::default(),
                shared_index_handles: Default::default(),
                last_pending_mesh: 0,
                pending_texture_handles: Default::default(),
                pending_texture_storage: Default::default(),
                released_depth_textures: Default::default(),
                released_msaa_textures: Default::default(),
                policy_depth_next: Default::default(),
                policy_msaa_next: Default::default(),
                pending_buffer_handles: Default::default(),
                last_pending_buffer: 0,
                last_indirect_args: None,
                dispatch_fills: Vec::new(),
                pre_draw: Vec::new(),
                pre_copies: Vec::new(),
                depth_reads: HashMap::default(),
                texture_slot_scratch: Vec::new(),
                texture_override_scratch: Vec::new(),
                buffer_slot_scratch: Vec::new(),
                planned_scratch: Vec::new(),
                pass_indices_scratch: Vec::new(),
                variant_keywords_scratch: Vec::new(),
                precompile_keywords: Vec::new(),
                instanced_fallback_overrides: Vec::new(),
                last_prop_summary: None,
                prop_summaries: HashMap::default(),
                batch_id: 1,
                draw_buffer: None,
                draw_buffer_gen: 0,
                indirect_args: IndirectArgsPool::default(),
                draw_bind_group: None,
                uniforms: Vec::new(),
                white_draw_uniform: None,
                draw_color_uniforms: Default::default(),
                multi_draw_ranges: Vec::new(),
                multi_draw_indirect_args: Vec::new(),
                multi_draw_indirect_buf: None,
            },
            shader_state: ShaderGlobalState {
                known_props: KnownProps::new(),
                globals: Arc::new(Vec::new()),
                globals_index: Default::default(),
                globals_revision: 0,
                globals_index_revision: u64::MAX,
                global_textures_revision: 0,
                global_buffers: Default::default(),
                cbuffer_range_names: Default::default(),
                global_buffers_revision: 0,
                shadow_buffer_count: 0,
                shadow_buffers_revision: 0,
                has_global_shadow_buffer: false,
                uav_textures: [0; 8],
                keywords: Vec::new(),
                keyword_scratch: Vec::new(),
                keyword_set: 0,
                keyword_sets: Default::default(),
                pass_tags: Vec::new(),
                pass_tags_id: 0,
                pass_tags_sets: Default::default(),
                camera_revision: 1,
                last_camera_time_bits: u32::MAX,
            },
            frame: FramePresentationAndTelemetry {
                frame_number: 0,
                presented,
                presented_scene: None,
                presented_game: None,
                published_preview: None,
                published_thumbnails: None,
                preview_generation: 0,
                fixed_game_view: false,
                frame_is_scene_view: false,
                frame_stats: crate::RenderStats::default(),
                frame_started: Instant::now(),
                frame_debug_active: false,
                frame_debug_draw_cursor: 0,
                frame_debug_executed_draws: 0,
                frame_debug_passes: Vec::new(),
                frame_debug_events: Vec::new(),
                started: Instant::now(),
                warned: Default::default(),
                multiplied_instances_warned: false,
                multiplied_past_batch_warned: false,
                traced_frames: 0,
                perf: RenderPerfAccum::default(),
            },
            state: State {
                target: None,
                viewport: [0.0; 4],
                cached_viewport: None,
                view: IDENTITY,
                projection: IDENTITY,
                cached_gpu_projection: None,
                camera: None,
                overlay: false,
                invert_culling: false,
                wireframe: false,
                point_mode: false,
                state_flags: 0,
                no_srgb_write: false,
                gamma_framebuffer_srgb: false,
                depth_bias: [0.0; 2],
                gizmo_draw: false,
                state_override: None,
                state_override_hash: 0,
                draw_setup: None,
                instance_multiplier: 1,
                mesh_instance: None,
                dots: None,
                dots_visible: Vec::new(),
                draw_indices: None,
                draw_shape: None,
                instanced_batch: None,
                instanced_floats: Vec::new(),
                draw_index_range: None,
                draw_index_ranges: Vec::new(),
            },
        }
    }

    /// Attaches separate Scene View and Game View presented slots for multi-viewport editors.
    pub fn with_viewport_slots(
        mut self,
        presented_scene: Arc<Mutex<Option<Presented>>>,
        presented_game: Arc<Mutex<Option<Presented>>>,
    ) -> Self {
        self.frame.presented_scene = Some(presented_scene);
        self.frame.presented_game = Some(presented_game);
        self
    }

    /// Attaches the shared native GPU preview texture slot for the Editor Asset Preview Pane.
    pub fn with_preview_slot(
        mut self,
        published_preview: Arc<Mutex<Option<PublishedPreviewTexture>>>,
    ) -> Self {
        self.frame.published_preview = Some(published_preview);
        self
    }

    /// Attaches the shared native GPU thumbnail ring slot for the Project Browser.
    pub fn with_thumbnail_slot(
        mut self,
        published_thumbnails: Arc<Mutex<Vec<PublishedPreviewTexture>>>,
    ) -> Self {
        self.frame.published_thumbnails = Some(published_thumbnails);
        self
    }

    /// Sets the project's initial color space (`0` = Gamma, `1` = Linear) before any textures
    /// are uploaded, avoiding downlevel primary-sRGB re-uploads on the first frame.
    pub fn with_color_space(mut self, color_space: i32) -> Self {
        self.targets.color_space = color_space.clamp(0, 1);
        self.targets.color_space_known = true;
        self
    }

    #[cfg(test)]
    pub(crate) fn set_view_formats_supported_for_test(&mut self, supported: bool) {
        self.gpu.view_formats_supported = supported;
        let defaults = resources::default_textures_with_options(
            &self.gpu.device,
            &self.gpu.queue,
            Some(supported),
            false,
        );
        self.resources.defaults = defaults.into_iter().collect();
        self.resources.defaults_srgb = (!supported).then(|| {
            resources::default_textures_with_options(
                &self.gpu.device,
                &self.gpu.queue,
                Some(false),
                true,
            )
            .into_iter()
            .collect()
        });
        self.resources.integer_array_defaults.clear();
        self.targets.screens = [None, None, None, None];
        self.targets.screen_depth = None;
        self.targets.screen_depth_needs_clear = false;
        self.targets.direct_swapchain = None;
        self.targets.last_screen_was_direct_swapchain = false;
        self.targets.feedback_copies.clear();
        self.shaders.texture_group_epoch = self.shaders.texture_group_epoch.wrapping_add(1).max(1);
        self.shaders.program_texture_groups.clear();
        for mat in self.resources.materials.values_mut() {
            mat.fast_texture_bgs.clear();
            mat.srp_cache.clear();
        }
        self.resources.generation += 1;
    }

    /// Updates the active project color space (`0` = Gamma, `1` = Linear). On downlevel adapters
    /// without `VIEW_FORMATS` (e.g. OpenGL ES 3.0), primary sRGB textures cannot switch encoding
    /// via alternate `TextureView`s, so any early color uploads (received before the first
    /// `BeginFrame` / `ColorSpace`) and metadata-only color render targets are recreated in the
    /// matching physical format.
    pub(super) fn set_color_space(&mut self, space: i32) {
        let space = space.clamp(0, 1);
        let prev_space = self.targets.color_space;
        self.targets.color_space = space;
        self.targets.color_space_known = true;
        let early = std::mem::take(&mut self.resources.early_srgb_uploads);
        if self.gpu.view_formats_supported || space == prev_space {
            return;
        }
        let linear = space == 1;
        let mut reuploaded_any = false;
        for (handle, mut packet) in early {
            if let Some(existing) = self.resources.textures.get(&handle)
                && existing.texture.format().is_srgb() != linear
            {
                packet.depth_compare = existing.depth_compare;
                packet.filter_mode = existing.sampler_key.filter;
                self.reupload_primary_srgb_texture(handle, &packet, linear);
                reuploaded_any = true;
            }
        }
        let rt_handles: Vec<u64> = self
            .resources
            .rt_srgb_packets
            .keys()
            .copied()
            .filter(|h| {
                self.resources
                    .textures
                    .get(h)
                    .is_some_and(|t| t.texture.format().is_srgb() != linear)
            })
            .collect();
        for handle in rt_handles {
            if let Some(mut packet) = self.resources.rt_srgb_packets.get(&handle).cloned() {
                if let Some(existing) = self.resources.textures.get(&handle) {
                    packet.depth_compare = existing.depth_compare;
                    packet.filter_mode = existing.sampler_key.filter;
                }
                self.reupload_primary_srgb_texture(handle, &packet, linear);
                reuploaded_any = true;
            }
        }
        self.shaders.texture_group_epoch = self.shaders.texture_group_epoch.wrapping_add(1).max(1);
        self.shaders.program_texture_groups.clear();
        for mat in self.resources.materials.values_mut() {
            mat.fast_texture_bgs.clear();
            mat.srp_cache.clear();
        }
        if reuploaded_any {
            self.resources.generation += 1;
        }
    }

    fn reupload_primary_srgb_texture(
        &mut self,
        handle: u64,
        packet: &owned::Texture,
        linear: bool,
    ) {
        let device = self.gpu.device.clone();
        self.resources.generation += 1;
        let old = self.resources.textures.remove(&handle);
        let prev_depth = old.as_ref().and_then(|g| g.depth_texture.clone());
        let prev_msaa = old
            .as_ref()
            .and_then(|g| g.msaa.as_ref().map(|(v, _)| v.texture().clone()));
        let previous = old
            .as_ref()
            .map(|gpu| (gpu.texture.clone(), gpu.sampler_key));
        let gpu = resources::upload_texture_with_options(
            &device,
            &self.gpu.queue,
            old,
            packet,
            self.resources.generation,
            self.gpu.conventions.native_metal_packed,
            self.gpu.view_formats_supported,
            linear,
            &mut |desc| device.create_texture(desc),
        );
        if let Some(prev_d) = prev_depth.as_ref() {
            self.targets
                .clean_depth_only_clear
                .retain(|v, _| v.texture() != prev_d);
            if gpu.depth_texture.as_ref() != Some(prev_d) {
                self.shaders.depth_textures_sampled.remove(prev_d);
            }
        }
        if let Some(prev_m) = prev_msaa.as_ref()
            && gpu.msaa.as_ref().map(|(v, _)| v.texture()) != Some(prev_m)
        {
            self.targets.discarded_msaa.remove(prev_m);
        }
        self.install_texture(handle, gpu, previous, packet);
    }

    /// Puts a texture's new storage in place of `previous` (its texture and sampler): what
    /// referred to the previous texture is released, the new one's mips and resolve history
    /// prepared. `packet` describes it.
    pub(super) fn install_texture(
        &mut self,
        handle: u64,
        mut gpu: GpuTexture,
        previous: Option<(wgpu::Texture, SamplerKey)>,
        packet: &owned::Texture,
    ) {
        let device = self.gpu.device.clone();
        if let Some((previous, sampler)) = &previous {
            self.evict_texture_groups(handle);
            if *sampler != gpu.sampler_key {
                self.shaders.compute_bindings.release_sampler(&gpu.texture);
            }
            if *previous != gpu.texture {
                self.plugin_texture_replaced(handle, &gpu.texture);
                if !self.storage_held(previous) {
                    self.shaders.compute_bindings.release_texture(previous);
                    self.shaders.mipmaps.release(previous);
                    self.targets.pending_mips.remove(previous);
                    self.targets
                        .pending_packed
                        .retain(|(t, _, _), _| *t != *previous);
                    self.release_resolve_history(previous);
                }
                self.shaders.bit_views.retain(|(h, _), _| *h != handle);
                self.shaders.stencil_views.remove(&handle);
                self.shaders
                    .depth_main_groups
                    .retain(|(h, _), _| *h != handle);
                self.targets.feedback_copies.remove(&handle);
            }
        }
        self.prepare_resolve_history(&gpu, packet.retain_resolve, packet.dimension);
        #[cfg(target_os = "linux")]
        if let Some(plugins) = self.gpu.vulkan_plugins.as_mut() {
            plugins.release_depth_resolve(handle);
        }
        #[cfg(target_os = "linux")]
        if let Some(plugins) = self.gpu.vulkan_plugins.as_mut()
            && let (Some(source), Some(destination)) = (&gpu.depth, &gpu.native_depth)
            && source.texture().format().has_stencil_aspect()
        {
            if plugins.prepare_depth_resolve(
                &self.gpu.adapter,
                &device,
                handle,
                source,
                &destination.view,
                self.frame.frame_number + 1,
            ) {
                // Establish wgpu's initialization state before raw publication or plugin writes.
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("unbound native depth initialization"),
                });
                for view in [source, &destination.view] {
                    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("unbound native depth initialization"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            }),
                        }),
                        ..Default::default()
                    }));
                }
                self.gpu.queue.submit([encoder.finish()]);
            } else {
                tracing::warn!(
                    "Unbound: Vulkan depth/stencil publication requires matching 2D attachments and sample-zero depth/stencil resolve support; stencil publication is unsupported on this device"
                );
            }
        }
        if let Some(resolve) = &mut gpu.native_depth {
            if resolve.group.is_none() {
                let (_, layout) = self.depth_blit_pipeline(
                    true,
                    1,
                    false,
                    resolve.view.texture().format(),
                    self.gpu.conventions.depth_resolve_sample(gpu.samples),
                    false,
                );
                resolve.group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("unbound native depth resolve"),
                    layout: &layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(
                            gpu.depth_msaa.as_ref().expect("multisampled depth"),
                        ),
                    }],
                }));
            }
        }
        gpu.set_mip_base(self.mip_base(handle));
        self.resources.textures.insert(handle, gpu);
    }

    pub(super) fn warn_once(&mut self, key: WarnKey, message: impl FnOnce() -> String) {
        if self.frame.warned.insert(key) {
            tracing::warn!("{}", message());
        }
    }

    /// The buffer a draw's external indices are read from (`DrawIndices`, render protocols 8 and
    /// 10): `count` indices of `size` bytes from `first`, drawn with the base vertex of `shape` (a
    /// `DrawShape`'s, else 0; an indirect draw's arguments give their own). None, warned once,
    /// when the planned draws cannot read them safely ([`external_index_refusal`]): the draw is
    /// skipped.
    pub(super) fn external_indices(
        &mut self,
        (handle, size, first, count): (u64, u8, u32, u32),
        shape: DrawShape,
        planned: &[Planned],
    ) -> Option<wgpu::Buffer> {
        let buffer = self
            .resources
            .buffers
            .get(&handle)
            .map(|b| (b.buffer.clone(), b.size));
        let draws: Vec<DrawInputs> = planned
            .iter()
            .filter_map(|p| match p {
                Planned::Draw(d) => Some(DrawInputs {
                    vertex_inputs: self.shaders.compiled.reads_vertex_inputs(d.program.0),
                    indirect: d.has_indirect(),
                    vertex_bytes: u64::from(d.mesh.sections.vertices)
                        * size_of::<resources::Vertex>() as u64,
                    extra_bytes: if d.vertex_stream_mask & resources::VERTEX_STREAM_EXTRA != 0 {
                        d.mesh
                            .extra
                            .as_ref()
                            .or(self.resources.zero_extra.as_ref())
                            .map(wgpu::Buffer::size)
                    } else {
                        None
                    },
                }),
                _ => None,
            })
            .collect();
        let source = buffer
            .as_ref()
            .map(|(b, size)| (*size, b.usage().contains(wgpu::BufferUsages::INDEX)));
        if let Some(why) =
            external_index_refusal(source, (size, first, count), shape.base_vertex, &draws)
        {
            self.warn_once(
                WarnKey::Named(WarnKind::ExternalIndices, handle, PropName::intern(why)),
                || {
                    format!(
                        "a draw's {}-bit indices from buffer {handle}: {why}; skipped",
                        size * 8
                    )
                },
            );
            return None;
        }
        buffer.map(|(b, _)| b)
    }

    pub(super) fn mark_pending_texture(&mut self, raw: u64) {
        if raw == 0 || raw == commands::NO_TEXTURE {
            return;
        }
        let plain = handle::split(raw).0;
        if plain != 0 {
            self.batch.pending_texture_handles.insert(plain);
        }
    }

    pub(super) fn mark_active_target_textures(&mut self) {
        let key = (self.batch.batch_id, self.targets.target_generation);
        if self.targets.active_target_marked == key {
            return;
        }
        self.targets.active_target_marked = key;
        let (c, d) = self.targets.target_handles;
        self.mark_pending_texture(c);
        self.mark_pending_texture(d);
        for i in 0..self.targets.target_extra_handles.len() {
            let h = self.targets.target_extra_handles[i];
            self.mark_pending_texture(h);
        }
    }

    #[inline]
    pub(super) fn sync_msaa_targets(&mut self, target: Option<&Target>, passes: &mut Vec<Op>) {
        if self.targets.resolve_history.is_empty()
            && self.targets.resolve_targets.iter().all(Option::is_none)
        {
            return;
        }
        let next = self.msaa_targets(target);
        self.switch_msaa_targets(next, passes);
    }

    #[inline]
    pub(super) fn mark_msaa_written_if_needed(&mut self, target: &Target) {
        if !self.targets.resolve_history.is_empty() {
            self.mark_msaa_written(target);
        }
    }

    pub(super) fn has_pending_work(&self) -> bool {
        !self.batch.deferred_passes.is_empty()
            || !self.batch.pre_stage_copies.is_empty()
            || !self.batch.pre_stage_direct_copies.is_empty()
            || !self.batch.pre_stage_mesh_copies.is_empty()
    }

    pub(super) fn exceeds_pending_budget(&self, passes: &[Op]) -> bool {
        passes.len() >= MAX_DEFERRED_OPS
            || self.batch.uniforms.len() >= MAX_DEFERRED_UNIFORMS
            || self.batch.pre_stage_uploads.len()
                + self.batch.pre_stage_direct_bytes
                + self.batch.staging_uploads.len()
                >= MAX_STAGING_BATCH_BYTES
    }

    pub(super) fn reset_pending_batch(&mut self) {
        self.batch.batch_id = self.batch.batch_id.wrapping_add(1).max(1);
        self.targets.screen_in_pending_batch = false;
        self.batch.uniforms.clear();
        self.batch.white_draw_uniform = None;
        self.batch.draw_color_uniforms.clear();
        self.batch.multi_draw_ranges.clear();
        self.batch.multi_draw_indirect_args.clear();
        self.shaders.compute_bindings.begin();
        self.shaders.compiled.begin_frame();
        self.batch.staging_uploads.clear();
        self.batch.pre_stage_uploads.clear();
        self.batch.pre_stage_copies.clear();
        for dc in self.batch.pre_stage_direct_chunks.drain(..) {
            self.batch.staging_ring.return_mapped_unused(dc.chunk);
        }
        self.batch.pre_stage_direct_copies.clear();
        self.batch.pre_stage_mesh_copies.clear();
        self.recycle_retired_mesh_buffers();
        self.batch.pre_stage_direct_targets.clear();
        self.batch.pre_stage_direct_bytes = 0;
        self.batch.pre_stage_buffer_handles.clear();
        self.batch.pending_mesh_handles.clear();
        self.batch.shared_index_handles.clear();
        self.batch.last_pending_mesh = 0;
        self.batch.pending_texture_handles.clear();
        self.batch.pending_texture_storage.clear();
        for depth_tex in self.batch.released_depth_textures.drain() {
            self.targets
                .clean_depth_only_clear
                .retain(|v, _| v.texture() != &depth_tex);
            self.shaders.depth_textures_sampled.remove(&depth_tex);
        }
        for msaa_tex in self.batch.released_msaa_textures.drain() {
            self.targets.discarded_msaa.remove(&msaa_tex);
        }
        self.batch.pending_buffer_handles.clear();
        self.batch.last_pending_buffer = 0;
        self.batch.last_indirect_args = None;
    }

    pub(super) fn texture_storage_pending(&self, handle: u64) -> bool {
        self.resources
            .textures
            .get(&handle)
            .is_some_and(|t| self.batch.pending_texture_storage.contains(&t.texture))
            || self
                .resources
                .full_resolution
                .get(&handle)
                .is_some_and(|f| self.batch.pending_texture_storage.contains(&f.gpu.texture))
    }

    pub(super) fn is_plugin_shared(&self, handle: u64) -> bool {
        #[cfg(target_os = "linux")]
        let vulkan_shared = self
            .gpu
            .vulkan_plugins
            .as_ref()
            .is_some_and(|p| p.has_shared(handle));
        #[cfg(not(target_os = "linux"))]
        let vulkan_shared = false;
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let metal_shared = self
            .gpu
            .metal_plugins
            .as_ref()
            .is_some_and(|p| p.has_shared(handle));
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        let metal_shared = false;
        self.gpu.plugins.has_shared(handle) || vulkan_shared || metal_shared
    }

    pub(super) fn texture_upload_needs_flush(&self, handle: u64) -> bool {
        self.batch.pending_texture_handles.contains(&handle)
            || self.texture_storage_pending(handle)
            || self.targets.target_handles.0 == handle
            || self.targets.target_handles.1 == handle
            || self.targets.target_extra_handles.contains(&handle)
            || self.targets.depth_target == Some(handle)
            || self.is_plugin_shared(handle)
    }

    /// Whether `Upload::ReleaseTexture(handle)` requires flushing `deferred_passes` first.
    /// Deferred passes hold cloned `wgpu::Texture` / `wgpu::TextureView` / `wgpu::BindGroup`
    /// handles, so releasing an unbound temporary render target mid-frame does not need to split
    /// `queue.submit()` unless mipmap/packed/resolve state or native plugins still reference it.
    pub(super) fn texture_release_needs_flush(&self, handle: u64) -> bool {
        if self.texture_storage_pending(handle)
            || self.targets.target_handles.0 == handle
            || self.targets.target_handles.1 == handle
            || self.targets.target_extra_handles.contains(&handle)
            || self.targets.depth_target == Some(handle)
            || self.is_plugin_shared(handle)
        {
            return true;
        }
        if let Some(t) = self.resources.textures.get(&handle) {
            if self.targets.pending_mips.contains_key(&t.texture)
                || self.targets.resolve_history.contains_key(&t.texture)
                || self
                    .targets
                    .pending_packed
                    .keys()
                    .any(|(tex, _, _)| *tex == t.texture)
            {
                return true;
            }
        }
        false
    }

    /// Encodes and submits any unsubmitted deferred passes.
    pub fn flush_deferred(&mut self) {
        self.drain_pending_gles_uploads();
        if !self.has_pending_work() {
            return;
        }
        let mut passes = std::mem::take(&mut self.batch.deferred_passes);
        self.batch.deferred_open = false;
        self.process_packed(&mut passes);
        self.encode(passes);
        self.reset_pending_batch();
    }

    /// Drains queued GLES uploads so bulk startup/scene texture loads release CPU pixel buffers
    /// promptly without waiting for `EndFrame`. On Android/wasm32 GLES when no render pass is
    /// pending, also commits `wgpu_core`'s `PendingWrites` staging buffers via an empty queue
    /// submit inside the pinned EGL context; on Android (`GlFenceBehavior::Normal`), waits on
    /// the submission fence at this coarser `UPLOAD_STAGING_FLUSH_BYTES` boundary so
    /// `LifetimeTracker::active` staging buffers are actually reclaimed to bound Peak PSS.
    pub(crate) fn flush_upload_staging(&mut self) {
        let should_flush_idle =
            cfg!(any(target_arch = "wasm32", target_os = "android")) && self.gpu.is_gles;
        let wait_for_reclaim = cfg!(target_os = "android") && self.gpu.is_gles;
        if self.batch.pending_gles_uploads.is_empty() && !should_flush_idle {
            return;
        }
        let perf_t0 = crate::stage_profile::is_enabled().then(Instant::now);
        if self.batch.pending_gles_uploads.is_empty() {
            if !self.has_pending_work() {
                let device = self.gpu.device.clone();
                crate::gl_interop::deferring_forgets(|| {
                    device.with_gles_context_pinned(|| {
                        let idx = self.gpu.queue.submit(std::iter::empty());
                        if wait_for_reclaim {
                            let _ = self.gpu.device.poll(wgpu::PollType::Wait {
                                submission_index: Some(idx),
                                timeout: None,
                            });
                        }
                    })
                });
            }
        } else {
            self.drain_pending_gles_uploads_with_policy(
                should_flush_idle,
                should_flush_idle,
                wait_for_reclaim,
            );
        }
        if let Some(t0) = perf_t0 {
            self.frame.perf.upload_us += t0.elapsed().as_micros() as u64;
        }
    }

    /// Maximum queued bytes of deferred GLES uploads before auto-draining under one EGL pin.
    /// Android uses a tighter 4 MiB ceiling to bound transient CPU RAM during large scene/bundle
    /// load bursts alongside incremental `PendingWrites` flushes.
    const MAX_PENDING_GLES_UPLOAD_BYTES: usize =
        Self::max_pending_gles_upload_bytes(cfg!(target_os = "android"), cfg!(target_os = "ios"));
    /// Byte threshold for incremental idle `wgpu_core` GLES `PendingWrites` flushes during bulk
    /// startup/scene loads (`!has_pending_work()`).
    const GLES_IDLE_PENDING_WRITES_FLUSH_BYTES: usize = Self::gles_idle_pending_writes_flush_bytes(
        cfg!(target_os = "android"),
        cfg!(target_arch = "wasm32"),
    );
    /// Maximum count of deferred GLES uploads before auto-draining under one EGL pin.
    const MAX_PENDING_GLES_UPLOADS: usize = 256;

    pub(super) const fn max_pending_gles_upload_bytes(is_android: bool, is_ios: bool) -> usize {
        if is_android {
            4 * 1024 * 1024
        } else if is_ios {
            12 * 1024 * 1024
        } else {
            32 * 1024 * 1024
        }
    }

    pub(super) const fn gles_idle_pending_writes_flush_bytes(
        is_android: bool,
        is_wasm: bool,
    ) -> usize {
        if is_wasm {
            256 * 1024
        } else if is_android {
            4 * 1024 * 1024
        } else {
            32 * 1024 * 1024
        }
    }

    /// Returns whether an idle GLES upload burst should submit an empty queue batch to drain
    /// `wgpu_core::PendingWrites` staging memory before the next `EndFrame`.
    pub(super) const fn should_flush_idle_gles_pending_writes(
        is_gles: bool,
        allow_idle_flush: bool,
        has_pending_work: bool,
        accum_bytes: usize,
        flush_threshold: usize,
    ) -> bool {
        is_gles
            && allow_idle_flush
            && !has_pending_work
            && accum_bytes > 0
            && accum_bytes >= flush_threshold
    }

    /// Approximate bytes staged into `wgpu_core`'s `PendingWrites` by `upload` during bulk
    /// startup/scene loads (non-empty textures via `queue.write_texture` and static/prepacked
    /// meshes via `mapped_at_creation` + `unmap`). Returns `0` for render targets, CPU-only
    /// updates, releases, and per-frame dynamic deforms.
    pub(super) fn upload_pending_writes_bytes(upload: &Upload) -> usize {
        match upload {
            Upload::UploadTexture(_, tex) => {
                if tex.render_target || tex.data.is_empty() {
                    0
                } else {
                    tex.data.len()
                }
            }
            Upload::UploadMesh(_, _)
            | Upload::UploadMeshPrepacked(_, _)
            | Upload::UploadMeshPrepackedBatch(_) => Self::upload_approx_bytes(upload),
            _ => 0,
        }
    }

    /// Returns whether `upload` can be applied purely on CPU without binding an EGL/GL context.
    fn upload_is_cpu_only(upload: &Upload) -> bool {
        matches!(
            upload,
            Upload::UpdateMaterial(_, _)
                | Upload::ReleaseMaterial(_)
                | Upload::TextureMipBias(_, _)
                | Upload::TextureSampler(_, _)
        )
    }

    fn upload_approx_bytes(upload: &Upload) -> usize {
        match upload {
            Upload::UploadMesh(_, mesh) => {
                mesh.positions.len() * 12
                    + mesh.normals.len() * 12
                    + mesh.tangents.len() * 16
                    + mesh.colors.len() * 16
                    + mesh.uv.iter().map(|u| u.len() * 16).sum::<usize>()
                    + mesh.indices.len() * 4
            }
            Upload::UploadMeshPrepacked(_, mesh) => {
                mesh.vertex_bytes.len()
                    + mesh.indices.len() * 4
                    + mesh.extra_vertices.as_ref().map_or(0, |v| v.len() * 64)
            }
            Upload::UploadMeshPrepackedBatch(meshes) => meshes
                .iter()
                .map(|(_, m)| {
                    m.vertex_bytes.len()
                        + m.indices.len() * 4
                        + m.extra_vertices.as_ref().map_or(0, |v| v.len() * 64)
                })
                .sum(),
            Upload::UploadMeshDeformed {
                positions, normals, ..
            } => positions.len() * 12 + normals.len() * 12,
            Upload::UploadMeshDeformedNative { snapshot, .. } => {
                snapshot.positions.len() * 12
                    + snapshot.normals.len() * 12
                    + snapshot.tangents.len() * 16
            }
            Upload::UploadTexture(_, tex) => tex.data.len(),
            _ => 64,
        }
    }

    fn take_pooled_mesh_buffer(
        &mut self,
        usage: wgpu::BufferUsages,
        min_size: u64,
    ) -> Option<wgpu::Buffer> {
        let max_acceptable = min_size.max(4096).saturating_mul(4);
        let mut best_idx: Option<usize> = None;
        let mut best_size = u64::MAX;
        for (idx, (u, buf)) in self.resources.mesh_buffer_pool.iter().enumerate() {
            let sz = buf.size();
            if *u == usage && sz >= min_size && sz <= max_acceptable && sz < best_size {
                best_idx = Some(idx);
                best_size = sz;
            }
        }
        best_idx.map(|idx| {
            let (_, buf) = self.resources.mesh_buffer_pool.swap_remove(idx);
            self.resources.mesh_buffer_pool_bytes = self
                .resources
                .mesh_buffer_pool_bytes
                .saturating_sub(buf.size());
            buf
        })
    }

    fn retire_mesh_buffer(&mut self, usage: wgpu::BufferUsages, buffer: wgpu::Buffer) {
        self.batch.retired_mesh_buffers.push((usage, buffer));
    }

    fn recycle_retired_mesh_buffers(&mut self) {
        for (usage, buf) in self.batch.retired_mesh_buffers.drain(..) {
            let sz = buf.size();
            if sz > MAX_COALESCED_UPLOAD_BYTES as u64 {
                continue;
            }
            while !self.resources.mesh_buffer_pool.is_empty()
                && (self.resources.mesh_buffer_pool.len() >= MAX_POOLED_MESH_BUFFERS
                    || self.resources.mesh_buffer_pool_bytes.saturating_add(sz)
                        > MAX_POOLED_MESH_BUFFER_BYTES)
            {
                let (_, evicted) = self.resources.mesh_buffer_pool.remove(0);
                self.resources.mesh_buffer_pool_bytes = self
                    .resources
                    .mesh_buffer_pool_bytes
                    .saturating_sub(evicted.size());
            }
            if self.resources.mesh_buffer_pool_bytes.saturating_add(sz)
                <= MAX_POOLED_MESH_BUFFER_BYTES
            {
                self.resources.mesh_buffer_pool_bytes =
                    self.resources.mesh_buffer_pool_bytes.saturating_add(sz);
                self.resources.mesh_buffer_pool.push((usage, buf));
            }
        }
    }

    #[inline]
    fn mesh_requires_flush(&self, handle: u64) -> bool {
        self.batch.pending_mesh_handles.contains(&handle)
            && (self.mesh_has_gpu_indices(handle)
                || self.resources.mesh_buffer_meshes.contains(&handle))
    }

    /// Drains all buffered GLES uploads inside the caller's already-pinned EGL context.
    /// Callers outside `apply()` are responsible for attributing elapsed time to `upload_us`
    /// (and `gles_drain_us` when running inside `execute()`).
    pub(super) fn drain_pending_gles_uploads_in_pin(&mut self) {
        self.drain_pending_gles_uploads_in_pin_with_policy(
            false,
            false,
            false,
            Self::GLES_IDLE_PENDING_WRITES_FLUSH_BYTES,
        );
    }

    /// Drains all buffered GLES uploads inside the caller's already-pinned EGL context,
    /// optionally flushing `wgpu_core`'s `PendingWrites` staging memory via
    /// `queue.submit(std::iter::empty())` during idle bulk load bursts (`!self.has_pending_work()`)
    /// so Android/wasm32 scene loads do not spike CPU RAM before the first `EndFrame`.
    /// When `wait_for_reclaim` is true and at least one idle submit occurs, waits on the final
    /// submission fence so `LifetimeTracker::active` staging buffers are reclaimed immediately.
    pub(super) fn drain_pending_gles_uploads_in_pin_with_policy(
        &mut self,
        allow_idle_flush: bool,
        flush_remainder: bool,
        wait_for_reclaim: bool,
        flush_threshold: usize,
    ) -> usize {
        if self.batch.pending_gles_uploads.is_empty() {
            return 0;
        }
        let mut queued = std::mem::take(&mut self.batch.pending_gles_uploads);
        self.batch.pending_gles_upload_bytes = 0;
        let mut idle_staged_bytes: usize = 0;
        let mut idle_flushes: usize = 0;
        let mut last_submit: Option<wgpu::SubmissionIndex> = None;
        for upload in queued.drain(..) {
            let staged = if allow_idle_flush {
                Self::upload_pending_writes_bytes(&upload)
            } else {
                0
            };
            self.apply_inner(upload);
            if staged > 0 {
                idle_staged_bytes = idle_staged_bytes.saturating_add(staged);
                if Self::should_flush_idle_gles_pending_writes(
                    self.gpu.is_gles,
                    allow_idle_flush,
                    self.has_pending_work(),
                    idle_staged_bytes,
                    flush_threshold,
                ) {
                    idle_staged_bytes = 0;
                    idle_flushes += 1;
                    last_submit = Some(self.gpu.queue.submit(std::iter::empty()));
                }
            }
        }
        if flush_remainder
            && idle_staged_bytes > 0
            && Self::should_flush_idle_gles_pending_writes(
                self.gpu.is_gles,
                allow_idle_flush,
                self.has_pending_work(),
                idle_staged_bytes,
                1,
            )
        {
            idle_flushes += 1;
            last_submit = Some(self.gpu.queue.submit(std::iter::empty()));
        }
        if wait_for_reclaim && !self.has_pending_work() {
            let idx = last_submit.unwrap_or_else(|| self.gpu.queue.submit(std::iter::empty()));
            let _ = self.gpu.device.poll(wgpu::PollType::Wait {
                submission_index: Some(idx),
                timeout: None,
            });
        }
        if self.batch.pending_gles_uploads.is_empty() {
            if queued.capacity() > Self::MAX_PENDING_GLES_UPLOADS {
                queued.shrink_to(Self::MAX_PENDING_GLES_UPLOADS);
            }
            self.batch.pending_gles_uploads = queued;
        }
        idle_flushes
    }

    /// Drains all buffered GLES uploads under a single `with_gles_context_pinned` scope without
    /// modifying `upload_us` (used by `apply()`, which already times the whole call).
    fn drain_pending_gles_uploads_with_policy(
        &mut self,
        allow_idle_flush: bool,
        flush_remainder: bool,
        wait_for_reclaim: bool,
    ) {
        if self.batch.pending_gles_uploads.is_empty() {
            return;
        }
        let threshold = Self::GLES_IDLE_PENDING_WRITES_FLUSH_BYTES;
        if self.gpu.is_gles {
            let device = self.gpu.device.clone();
            crate::gl_interop::deferring_forgets(|| {
                device.with_gles_context_pinned(|| {
                    self.drain_pending_gles_uploads_in_pin_with_policy(
                        allow_idle_flush,
                        flush_remainder,
                        wait_for_reclaim,
                        threshold,
                    );
                })
            });
        } else {
            self.drain_pending_gles_uploads_in_pin_with_policy(
                allow_idle_flush,
                flush_remainder,
                wait_for_reclaim,
                threshold,
            );
        }
    }

    /// Drains all buffered GLES uploads under a single `with_gles_context_pinned` scope and
    /// attributes elapsed time to `upload_us` (never `gles_drain_us`, which is only for drains
    /// inside `execute()`).
    pub(super) fn drain_pending_gles_uploads(&mut self) {
        if self.batch.pending_gles_uploads.is_empty() {
            return;
        }
        let perf_t0 = crate::stage_profile::is_enabled().then(Instant::now);
        self.drain_pending_gles_uploads_with_policy(false, false, false);
        if let Some(t0) = perf_t0 {
            self.frame.perf.upload_us += t0.elapsed().as_micros() as u64;
        }
    }

    pub(super) fn last_pass_is_native_packed(passes: &[Op]) -> bool {
        matches!(passes.last(), Some(Op::Pass(pass)) if pass.target.has_native_packed())
    }

    pub(super) fn upload_needs_flush(&self, upload: &Upload) -> bool {
        if !self.has_pending_work() {
            return false;
        }
        match upload {
            Upload::UpdateMaterial(_, _)
            | Upload::ReleaseMaterial(_)
            | Upload::ReleaseMesh(_)
            | Upload::TextureMipBias(_, _)
            | Upload::TextureMipLimit(_, _, _)
            | Upload::TextureSampler(_, _) => false,
            Upload::UploadMesh(handle, _)
            | Upload::UploadMeshPrepacked(handle, _)
            | Upload::UploadMeshDeformed { handle, .. }
            | Upload::UploadMeshDeformedNative { handle, .. } => self.mesh_requires_flush(*handle),
            Upload::UploadMeshPrepackedBatch(meshes) => meshes
                .iter()
                .any(|(handle, _)| self.mesh_requires_flush(*handle)),
            Upload::UploadTexture(handle, _) => self.texture_upload_needs_flush(*handle),
            Upload::ReleaseTexture(handle) => self.texture_release_needs_flush(*handle),
        }
    }

    /// Applies a resource change.
    pub fn apply(&mut self, upload: Upload) {
        let perf_t0 = if crate::stage_profile::is_enabled() {
            match &upload {
                Upload::UploadMeshDeformed { .. } | Upload::UploadMeshDeformedNative { .. } => {
                    self.frame.perf.deforms += 1
                }
                Upload::UploadMesh(_, _)
                | Upload::UploadMeshPrepacked(_, _)
                | Upload::UploadMeshPrepackedBatch(_) => self.frame.perf.mesh_uploads += 1,
                Upload::UploadTexture(_, _) => self.frame.perf.tex_uploads += 1,
                Upload::UpdateMaterial(_, _) => self.frame.perf.mat_updates += 1,
                _ => {}
            }
            Some(Instant::now())
        } else {
            None
        };
        if self.upload_needs_flush(&upload) {
            self.flush_deferred();
        }
        if self.gpu.is_gles {
            if Self::upload_is_cpu_only(&upload) && self.batch.pending_gles_uploads.is_empty() {
                self.apply_inner(upload);
                if let Some(t0) = perf_t0 {
                    self.frame.perf.upload_us += t0.elapsed().as_micros() as u64;
                }
                return;
            }
            let bytes = Self::upload_approx_bytes(&upload);
            self.batch.pending_gles_uploads.push(upload);
            self.batch.pending_gles_upload_bytes =
                self.batch.pending_gles_upload_bytes.saturating_add(bytes);
            if self.batch.pending_gles_uploads.len() >= Self::MAX_PENDING_GLES_UPLOADS
                || self.batch.pending_gles_upload_bytes >= Self::MAX_PENDING_GLES_UPLOAD_BYTES
            {
                // Flush `wgpu_core` GLES `PendingWrites` incrementally on Android/wasm32 during
                // idle load bursts (`!has_pending_work()`) once staged bytes reach the threshold.
                // `flush_remainder = false` keeps count-triggered steady-state drains (e.g., many
                // material updates plus one tiny texture) from issuing spurious empty submits;
                // `flush_upload_staging()` commits any remainder and waits for reclaim at the
                // coarser `UPLOAD_STAGING_FLUSH_BYTES` boundary.
                let flush_idle = cfg!(any(target_arch = "wasm32", target_os = "android"));
                self.drain_pending_gles_uploads_with_policy(flush_idle, false, false);
            }
        } else {
            self.apply_inner(upload);
        }
        if let Some(t0) = perf_t0 {
            self.frame.perf.upload_us += t0.elapsed().as_micros() as u64;
        }
    }

    /// Uploads mesh buffer bytes without transient `wgpu` staging buffer allocations:
    /// - When creating/growing a buffer, maps it at creation and copies directly.
    /// - When updating an existing buffer up to `MAX_COALESCED_UPLOAD_BYTES` within the current
    ///   batch's `MAX_STAGING_BATCH_BYTES` budget, coalesces the upload into `pre_stage_uploads` /
    ///   `pre_stage_copies` so the reusable [`staging::StagingRing`] carries it on the next
    ///   submission (zero per-frame `MTLBuffer` / `IOGPUResourceCreate` syscalls for dynamic
    ///   skinned and particle meshes).
    /// - Falls back to [`resources::write_buffer`] only when an oversized reused buffer exceeds the
    ///   staging budget, discarding any earlier pending staged copy targeting the same buffer so
    ///   the direct write cannot be overwritten on submission.
    /// Streams `data` directly into a mapped [`staging::StagingRing`] chunk for `buffer` at
    /// `dst_offset`, eliminating the intermediate `pre_stage_uploads` copy in `encode_frame`.
    /// Returns `false` if the write exceeds staging budgets or cannot acquire a mapped chunk.
    pub(super) fn stage_direct_write(
        &mut self,
        buffer: &wgpu::Buffer,
        dst_offset: u64,
        data: &[u8],
    ) -> bool {
        let len = data.len();
        if len == 0 {
            return true;
        }
        let aligned = len.next_multiple_of(4);
        let slot_bytes = aligned.next_multiple_of(wgpu::MAP_ALIGNMENT as usize);
        let staged_bytes = self.batch.pre_stage_uploads.len()
            + self.batch.pre_stage_direct_bytes
            + self.batch.staging_uploads.len();
        if slot_bytes > MAX_COALESCED_UPLOAD_BYTES
            || staged_bytes.saturating_add(slot_bytes) > MAX_STAGING_BATCH_BYTES
        {
            return false;
        }
        let aligned_u64 = aligned as u64;
        let slot_u64 = slot_bytes as u64;
        let end_dst = dst_offset + aligned_u64;
        // Drop any earlier staged copy whose destination range is fully overwritten by this write.
        // Fast path: when this buffer has not been direct-staged yet in this batch (typical for
        // distinct dynamic particle/trail meshes), skip the O(N) scan of `pre_stage_direct_copies`.
        let already_direct_targeted = self.batch.pre_stage_direct_targets.contains(buffer);
        if already_direct_targeted {
            self.batch.pre_stage_direct_copies.retain(|c| {
                !(c.destination == *buffer
                    && c.dst_offset >= dst_offset
                    && c.dst_offset + c.size <= end_dst)
            });
        }
        if !self.batch.pre_stage_copies.is_empty() {
            self.batch.pre_stage_copies.retain(|c| {
                !(c.destination == *buffer
                    && c.destination_offset >= dst_offset
                    && c.destination_offset + c.size <= end_dst)
            });
        }
        if !self.batch.pre_stage_mesh_copies.is_empty() {
            self.batch.pre_stage_mesh_copies.retain(|c| {
                !(c.destination == *buffer
                    && c.dst_offset < end_dst
                    && c.dst_offset + c.size > dst_offset)
            });
        }
        let need_new_chunk = self
            .batch
            .pre_stage_direct_chunks
            .last()
            .is_none_or(|c| c.chunk.buffer.size().saturating_sub(c.written) < slot_u64);
        if need_new_chunk {
            // Scale subsequent chunks in the same frame (256 KiB -> 512 KiB -> 1 MiB -> 2 MiB) so
            // heavy dynamic particle/mesh upload frames reuse a handful of larger mapped chunks
            // instead of churning dozens of 256 KiB buffers past `MAX_RETAINED_CHUNKS`.
            let min_chunk = (256 * 1024u64) << self.batch.pre_stage_direct_chunks.len().min(3);
            let req = slot_u64.max(min_chunk);
            let Some(chunk) =
                self.batch
                    .staging_ring
                    .acquire(&self.gpu.device, req, self.frame.frame_number)
            else {
                return false;
            };
            self.batch
                .pre_stage_direct_chunks
                .push(DirectPreStageChunk { chunk, written: 0 });
        }
        let chunk_idx = self.batch.pre_stage_direct_chunks.len() - 1;
        let dc = &mut self.batch.pre_stage_direct_chunks[chunk_idx];
        let src_offset = dc.written;
        let Ok(mut mapped) = dc
            .chunk
            .buffer
            .slice(src_offset..src_offset + aligned_u64)
            .get_mapped_range_mut()
        else {
            return false;
        };
        mapped.slice(..len).copy_from_slice(data);
        if aligned > len {
            mapped.slice(len..aligned).fill(0);
        }
        drop(mapped);
        // Advance by `wgpu::MAP_ALIGNMENT` (8 bytes) so subsequent `get_mapped_range_mut()`
        // calls on the same chunk stay properly aligned even after 4-byte-aligned index writes.
        dc.written += slot_u64;
        self.batch.pre_stage_direct_bytes += slot_bytes;
        if !already_direct_targeted {
            self.batch.pre_stage_direct_targets.insert(buffer.clone());
        }
        self.batch.pre_stage_direct_copies.push(DirectPreStageCopy {
            chunk_idx,
            src_offset,
            destination: buffer.clone(),
            dst_offset,
            size: aligned_u64,
        });
        true
    }

    /// Streams two sections (`data_a` at `dst_a` and `data_b` at `dst_b`) of `buffer` into a
    /// single mapped [`staging::StagingRing`] range so deformed mesh uploads (positions +
    /// normals/tangents) perform one `get_mapped_range_mut` lock/validation instead of two, and
    /// coalesce into a single GPU copy when `dst_b == dst_a + data_a.len()`.
    pub(super) fn stage_direct_write_pair(
        &mut self,
        buffer: &wgpu::Buffer,
        dst_a: u64,
        data_a: &[u8],
        dst_b: u64,
        data_b: &[u8],
    ) -> bool {
        let len_a = data_a.len();
        let len_b = data_b.len();
        if len_a == 0 {
            return self.stage_direct_write(buffer, dst_b, data_b);
        }
        if len_b == 0 {
            return self.stage_direct_write(buffer, dst_a, data_a);
        }
        let aligned_a = len_a.next_multiple_of(4);
        let aligned_b = len_b.next_multiple_of(4);
        let contiguous =
            len_a == aligned_a && len_b == aligned_b && dst_b == dst_a.saturating_add(len_a as u64);
        let (b_src_rel, map_bytes, total_slot) = if contiguous {
            let total = len_a + len_b;
            (
                len_a,
                total,
                total.next_multiple_of(wgpu::MAP_ALIGNMENT as usize),
            )
        } else {
            let slot_a = aligned_a.next_multiple_of(wgpu::MAP_ALIGNMENT as usize);
            let slot_b = aligned_b.next_multiple_of(wgpu::MAP_ALIGNMENT as usize);
            (slot_a, slot_a + aligned_b, slot_a + slot_b)
        };
        let staged_bytes = self.batch.pre_stage_uploads.len()
            + self.batch.pre_stage_direct_bytes
            + self.batch.staging_uploads.len();
        if total_slot > MAX_COALESCED_UPLOAD_BYTES
            || staged_bytes.saturating_add(total_slot) > MAX_STAGING_BATCH_BYTES
        {
            return false;
        }
        let total_slot_u64 = total_slot as u64;
        let need_new_chunk = self
            .batch
            .pre_stage_direct_chunks
            .last()
            .is_none_or(|c| c.chunk.buffer.size().saturating_sub(c.written) < total_slot_u64);
        if need_new_chunk {
            let min_chunk = (256 * 1024u64) << self.batch.pre_stage_direct_chunks.len().min(3);
            let req = total_slot_u64.max(min_chunk);
            let Some(chunk) =
                self.batch
                    .staging_ring
                    .acquire(&self.gpu.device, req, self.frame.frame_number)
            else {
                return false;
            };
            self.batch
                .pre_stage_direct_chunks
                .push(DirectPreStageChunk { chunk, written: 0 });
        }
        let chunk_idx = self.batch.pre_stage_direct_chunks.len() - 1;
        let dc = &mut self.batch.pre_stage_direct_chunks[chunk_idx];
        let src_offset = dc.written;
        let Ok(mut mapped) = dc
            .chunk
            .buffer
            .slice(src_offset..src_offset + map_bytes as u64)
            .get_mapped_range_mut()
        else {
            return false;
        };
        mapped.slice(..len_a).copy_from_slice(data_a);
        if aligned_a > len_a {
            mapped.slice(len_a..aligned_a).fill(0);
        }
        mapped
            .slice(b_src_rel..b_src_rel + len_b)
            .copy_from_slice(data_b);
        if aligned_b > len_b {
            mapped
                .slice(b_src_rel + len_b..b_src_rel + aligned_b)
                .fill(0);
        }
        drop(mapped);
        dc.written += total_slot_u64;
        self.batch.pre_stage_direct_bytes += total_slot;
        // Prune superseded copies only after staging acquisition and mapping succeed. When
        // `contiguous` is true, `[dst_a, end_b)` is one uninterrupted span, so pruning against
        // `[dst_a, end_b)` also removes an earlier coalesced pair copy for the same mesh.
        let end_a = dst_a + aligned_a as u64;
        let end_b = dst_b + aligned_b as u64;
        let covered = |off: u64, sz: u64| {
            let end = off + sz;
            if contiguous {
                off >= dst_a && end <= end_b
            } else {
                (off >= dst_a && end <= end_a) || (off >= dst_b && end <= end_b)
            }
        };
        let already_direct_targeted = self.batch.pre_stage_direct_targets.contains(buffer);
        if already_direct_targeted {
            self.batch
                .pre_stage_direct_copies
                .retain(|c| !(c.destination == *buffer && covered(c.dst_offset, c.size)));
        }
        if !self.batch.pre_stage_copies.is_empty() {
            self.batch
                .pre_stage_copies
                .retain(|c| !(c.destination == *buffer && covered(c.destination_offset, c.size)));
        }
        if !self.batch.pre_stage_mesh_copies.is_empty() {
            self.batch.pre_stage_mesh_copies.retain(|c| {
                !(c.destination == *buffer
                    && if contiguous {
                        c.dst_offset < end_b && c.dst_offset + c.size > dst_a
                    } else {
                        (c.dst_offset < end_a && c.dst_offset + c.size > dst_a)
                            || (c.dst_offset < end_b && c.dst_offset + c.size > dst_b)
                    })
            });
        }
        if !already_direct_targeted {
            self.batch.pre_stage_direct_targets.insert(buffer.clone());
        }
        if contiguous {
            self.batch.pre_stage_direct_copies.push(DirectPreStageCopy {
                chunk_idx,
                src_offset,
                destination: buffer.clone(),
                dst_offset: dst_a,
                size: (len_a + len_b) as u64,
            });
        } else {
            self.batch.pre_stage_direct_copies.push(DirectPreStageCopy {
                chunk_idx,
                src_offset,
                destination: buffer.clone(),
                dst_offset: dst_a,
                size: aligned_a as u64,
            });
            self.batch.pre_stage_direct_copies.push(DirectPreStageCopy {
                chunk_idx,
                src_offset: src_offset + b_src_rel as u64,
                destination: buffer.clone(),
                dst_offset: dst_b,
                size: aligned_b as u64,
            });
        }
        true
    }

    pub(super) fn write_mesh_buffer(
        &mut self,
        existing: Option<wgpu::Buffer>,
        data: &[u8],
        usage: wgpu::BufferUsages,
        label: &str,
    ) -> wgpu::Buffer {
        let size = (data.len() as u64).max(16).next_multiple_of(4);
        match existing {
            Some(buffer) if buffer.size() >= size => {
                if !data.is_empty() {
                    if !self.batch.pre_stage_mesh_copies.is_empty() {
                        self.batch
                            .pre_stage_mesh_copies
                            .retain(|c| c.destination != buffer);
                    }
                    if self.stage_direct_write(&buffer, 0, data) {
                        return buffer;
                    }
                    // Drop any superseded pre-stage copy targeting this exact mesh buffer so
                    // repeated uploads within one batch neither double-copy nor overwrite a
                    // fallback `queue.write_buffer`.
                    self.batch
                        .pre_stage_copies
                        .retain(|c| c.destination != buffer);
                    if self.batch.pre_stage_direct_targets.remove(&buffer) {
                        self.batch
                            .pre_stage_direct_copies
                            .retain(|c| c.destination != buffer);
                    }
                    return resources::write_buffer(
                        &self.gpu.device,
                        &self.gpu.queue,
                        Some(buffer),
                        data,
                        usage,
                        label,
                    );
                }
                buffer
            }
            other => {
                // First upload allocates exact size (most meshes are static imported assets);
                // only growing an existing dynamic mesh rounds up to amortize reallocations.
                let alloc_size = resources::buffer_alloc_size(data.len(), other.is_some());
                let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: alloc_size,
                    usage: usage | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: !data.is_empty(),
                });
                if !data.is_empty() {
                    let copy_len = data.len();
                    let padded = copy_len.next_multiple_of(4);
                    {
                        let mut mapped = buffer
                            .slice(0..padded as u64)
                            .get_mapped_range_mut()
                            .expect("buffer created mapped_at_creation");
                        mapped.slice(..copy_len).copy_from_slice(data);
                        if padded > copy_len {
                            mapped.slice(copy_len..padded).fill(0);
                        }
                    }
                    buffer.unmap();
                }
                buffer
            }
        }
    }

    pub(super) fn fallback_write_partial_mesh_buffer(
        &mut self,
        buf: &wgpu::Buffer,
        offset: u64,
        data: &[u8],
    ) {
        let end = offset + data.len().next_multiple_of(4) as u64;
        let has_partial_overlap = self.batch.pre_stage_copies.iter().any(|c| {
            c.destination == *buf
                && c.destination_offset < end
                && c.destination_offset + c.size > offset
                && (c.destination_offset < offset || c.destination_offset + c.size > end)
        }) || self.batch.pre_stage_direct_copies.iter().any(|c| {
            c.destination == *buf
                && c.dst_offset < end
                && c.dst_offset + c.size > offset
                && (c.dst_offset < offset || c.dst_offset + c.size > end)
        }) || self.batch.pre_stage_mesh_copies.iter().any(|c| {
            c.destination == *buf
                && c.dst_offset < end
                && c.dst_offset + c.size > offset
                && (c.dst_offset < offset || c.dst_offset + c.size > end)
        });
        if has_partial_overlap {
            // An earlier staged copy extends outside `[offset, end)` (for example a full
            // `UploadMesh` covering UV/color streams); flush it before `queue.write_buffer`.
            self.flush_deferred();
        } else {
            self.batch.pre_stage_copies.retain(|c| {
                !(c.destination == *buf
                    && c.destination_offset >= offset
                    && c.destination_offset + c.size <= end)
            });
            self.batch.pre_stage_direct_copies.retain(|c| {
                !(c.destination == *buf && c.dst_offset >= offset && c.dst_offset + c.size <= end)
            });
            if !self.batch.pre_stage_mesh_copies.is_empty() {
                self.batch.pre_stage_mesh_copies.retain(|c| {
                    !(c.destination == *buf
                        && c.dst_offset >= offset
                        && c.dst_offset + c.size <= end)
                });
            }
        }
        self.gpu.queue.write_buffer(buf, offset, data);
    }

    /// Batched steady-state upload for `Upload::UploadMeshPrepackedBatch`: maps each staging chunk
    /// once for the entire run of in-place dynamic meshes instead of calling `get_mapped_range_mut`
    /// twice per mesh, cutting per-mesh wgpu lock and validation overhead on particle-heavy frames.
    fn apply_prepacked_mesh_batch(
        &mut self,
        meshes: Vec<(u64, crate::protocol::owned::PrepackedMesh)>,
    ) {
        if meshes.len() <= 1 {
            for (handle, mesh) in meshes {
                self.apply_prepacked_mesh(handle, mesh);
            }
            return;
        }
        let _mesh_scope = crate::stage_profile::scope_mesh();
        let perf_on = crate::stage_profile::is_enabled();

        struct FastItem {
            handle: u64,
            mesh: crate::protocol::owned::PrepackedMesh,
            vertex_buf: wgpu::Buffer,
            index_buf: wgpu::Buffer,
            v_aligned: u64,
            v_slot: u64,
            i_aligned: u64,
            i_slot: u64,
        }

        let mut fast_items: Vec<FastItem> = Vec::with_capacity(meshes.len());
        let mut fallback_items: Vec<(u64, crate::protocol::owned::PrepackedMesh)> = Vec::new();
        let mut total_fast_slot_bytes: u64 = 0;

        let staged_base = self.batch.pre_stage_uploads.len()
            + self.batch.pre_stage_direct_bytes
            + self.batch.staging_uploads.len();
        let mut running_staged = staged_base;

        for (handle, mesh) in meshes {
            let v_len = mesh.vertex_bytes.len();
            let v_aligned = v_len.next_multiple_of(4);
            let v_slot = if v_len > 0 {
                v_aligned.next_multiple_of(wgpu::MAP_ALIGNMENT as usize)
            } else {
                0
            };
            let v_size = (v_aligned as u64).max(16);
            let desired_fmt = if mesh.index_is_u16 {
                wgpu::IndexFormat::Uint16
            } else {
                wgpu::IndexFormat::Uint32
            };
            let i_len = mesh.index_bytes().len();
            let i_aligned = i_len.next_multiple_of(4);
            let i_slot = if i_len > 0 {
                i_aligned.next_multiple_of(wgpu::MAP_ALIGNMENT as usize)
            } else {
                0
            };
            let i_size = if mesh.indices_unchanged {
                0
            } else {
                (i_aligned as u64).max(16)
            };

            let detached = self.batch.pending_mesh_handles.contains(&handle);
            let index_shared_write =
                !mesh.indices_unchanged && self.batch.shared_index_handles.contains(&handle);
            let fits_budget = v_slot <= MAX_COALESCED_UPLOAD_BYTES
                && i_slot <= MAX_COALESCED_UPLOAD_BYTES
                && running_staged.saturating_add(v_slot).saturating_add(i_slot)
                    <= MAX_STAGING_BATCH_BYTES;

            if !detached
                && !index_shared_write
                && fits_budget
                && mesh.extra_vertices.is_none()
                && !self.mesh_has_gpu_indices(handle)
                && let Some((vertex_buf, index_buf)) =
                    self.resources.meshes.get(&handle).and_then(|m| {
                        let idx_ok = if mesh.indices_unchanged {
                            mesh.index_pattern_tag != 0
                                && m.index_pattern_tag == mesh.index_pattern_tag
                                && m.index_format == desired_fmt
                                && m.uploaded_index_count >= mesh.index_count
                        } else {
                            m.index.size() >= i_size
                        };
                        if m.extra.is_none() && m.vertex.size() >= v_size && idx_ok {
                            Some((m.vertex.clone(), m.index.clone()))
                        } else {
                            None
                        }
                    })
            {
                running_staged = running_staged.saturating_add(v_slot).saturating_add(i_slot);
                total_fast_slot_bytes = total_fast_slot_bytes
                    .saturating_add(v_slot as u64)
                    .saturating_add(i_slot as u64);
                fast_items.push(FastItem {
                    handle,
                    mesh,
                    vertex_buf,
                    index_buf,
                    v_aligned: v_aligned as u64,
                    v_slot: v_slot as u64,
                    i_aligned: i_aligned as u64,
                    i_slot: i_slot as u64,
                });
            } else {
                fallback_items.push((handle, mesh));
            }
        }

        if !fast_items.is_empty() && total_fast_slot_bytes > 0 {
            let idx = 0usize;
            while idx < fast_items.len() {
                // Ensure the active chunk has room for at least the next item; prefer a chunk
                // large enough for the remaining batch so the entire batch maps in one call.
                let first_need = fast_items[idx].v_slot + fast_items[idx].i_slot;
                let rem_bytes: u64 = fast_items[idx..]
                    .iter()
                    .map(|it| it.v_slot + it.i_slot)
                    .sum();
                let need_new_chunk =
                    self.batch.pre_stage_direct_chunks.last().is_none_or(|c| {
                        c.chunk.buffer.size().saturating_sub(c.written) < first_need
                    });
                if need_new_chunk {
                    let min_chunk =
                        (256 * 1024u64) << self.batch.pre_stage_direct_chunks.len().min(3);
                    let req = rem_bytes
                        .min(MAX_COALESCED_UPLOAD_BYTES as u64 * 4)
                        .max(first_need)
                        .max(min_chunk);
                    let Some(chunk) = self.batch.staging_ring.acquire(
                        &self.gpu.device,
                        req,
                        self.frame.frame_number,
                    ) else {
                        // Staging ring unavailable: fall back cleanly for remaining items.
                        for item in fast_items.drain(idx..) {
                            self.apply_prepacked_mesh(item.handle, item.mesh);
                        }
                        break;
                    };
                    self.batch
                        .pre_stage_direct_chunks
                        .push(DirectPreStageChunk { chunk, written: 0 });
                }

                let chunk_idx = self.batch.pre_stage_direct_chunks.len() - 1;
                let avail = {
                    let dc = &self.batch.pre_stage_direct_chunks[chunk_idx];
                    dc.chunk.buffer.size().saturating_sub(dc.written)
                };
                let mut end_idx = idx;
                let mut span_bytes: u64 = 0;
                while end_idx < fast_items.len() {
                    let need = fast_items[end_idx].v_slot + fast_items[end_idx].i_slot;
                    if span_bytes + need > avail {
                        break;
                    }
                    span_bytes += need;
                    end_idx += 1;
                }
                if end_idx == idx {
                    // Single item larger than available space (should not happen after acquire).
                    let item = fast_items.remove(idx);
                    self.apply_prepacked_mesh(item.handle, item.mesh);
                    continue;
                }

                // Prune any earlier pending writes targeting buffers in this slice.
                for item in &fast_items[idx..end_idx] {
                    for (buf, aligned) in [
                        (&item.vertex_buf, item.v_aligned),
                        (&item.index_buf, item.i_aligned),
                    ] {
                        if aligned == 0 {
                            continue;
                        }
                        if self.batch.pre_stage_direct_targets.contains(buf) {
                            self.batch.pre_stage_direct_copies.retain(|c| {
                                !(c.destination == *buf && c.dst_offset + c.size <= aligned)
                            });
                        }
                        if !self.batch.pre_stage_copies.is_empty() {
                            self.batch.pre_stage_copies.retain(|c| {
                                !(c.destination == *buf && c.destination_offset + c.size <= aligned)
                            });
                        }
                        if !self.batch.pre_stage_mesh_copies.is_empty() {
                            self.batch
                                .pre_stage_mesh_copies
                                .retain(|c| c.destination != *buf);
                        }
                    }
                }

                let base_offset = self.batch.pre_stage_direct_chunks[chunk_idx].written;
                let map_ok = if span_bytes > 0 {
                    let dc = &mut self.batch.pre_stage_direct_chunks[chunk_idx];
                    if let Ok(mut mapped) = dc
                        .chunk
                        .buffer
                        .slice(base_offset..base_offset + span_bytes)
                        .get_mapped_range_mut()
                    {
                        let mut rel: u64 = 0;
                        for item in &fast_items[idx..end_idx] {
                            let v_len = item.mesh.vertex_bytes.len();
                            if v_len > 0 {
                                let r = rel as usize;
                                let va = item.v_aligned as usize;
                                mapped
                                    .slice(r..r + v_len)
                                    .copy_from_slice(&item.mesh.vertex_bytes);
                                if va > v_len {
                                    mapped.slice(r + v_len..r + va).fill(0);
                                }
                                rel += item.v_slot;
                            }
                            let idx_bytes: &[u8] = item.mesh.index_bytes();
                            let i_len = idx_bytes.len();
                            if i_len > 0 {
                                let r = rel as usize;
                                let ia = item.i_aligned as usize;
                                mapped.slice(r..r + i_len).copy_from_slice(idx_bytes);
                                if ia > i_len {
                                    mapped.slice(r + i_len..r + ia).fill(0);
                                }
                                rel += item.i_slot;
                            }
                        }
                        drop(mapped);
                        dc.written += span_bytes;
                        true
                    } else {
                        false
                    }
                } else {
                    true
                };

                if !map_ok {
                    for item in fast_items.drain(idx..end_idx) {
                        self.apply_prepacked_mesh(item.handle, item.mesh);
                    }
                    continue;
                }

                let mut rel: u64 = 0;
                self.batch.pre_stage_direct_bytes += span_bytes as usize;
                for item in fast_items.drain(idx..end_idx) {
                    if perf_on {
                        self.frame.perf.mesh_upload_bytes +=
                            (item.mesh.vertex_bytes.len() + item.mesh.index_bytes().len()) as u64;
                        self.frame.perf.mesh_prepacked_in_place += 1;
                    }
                    if item.v_aligned > 0 {
                        if !self
                            .batch
                            .pre_stage_direct_targets
                            .contains(&item.vertex_buf)
                        {
                            self.batch
                                .pre_stage_direct_targets
                                .insert(item.vertex_buf.clone());
                        }
                        self.batch.pre_stage_direct_copies.push(DirectPreStageCopy {
                            chunk_idx,
                            src_offset: base_offset + rel,
                            destination: item.vertex_buf,
                            dst_offset: 0,
                            size: item.v_aligned,
                        });
                        rel += item.v_slot;
                    }
                    if item.i_aligned > 0 {
                        if !self
                            .batch
                            .pre_stage_direct_targets
                            .contains(&item.index_buf)
                        {
                            self.batch
                                .pre_stage_direct_targets
                                .insert(item.index_buf.clone());
                        }
                        self.batch.pre_stage_direct_copies.push(DirectPreStageCopy {
                            chunk_idx,
                            src_offset: base_offset + rel,
                            destination: item.index_buf,
                            dst_offset: 0,
                            size: item.i_aligned,
                        });
                        rel += item.i_slot;
                    }
                    self.invalidate_mesh_buffers(item.handle, false);
                    if let Some(existing) = self.resources.meshes.get_mut(&item.handle) {
                        let bufs = Arc::make_mut(&mut existing.buffers);
                        bufs.sections = item.mesh.sections;
                        bufs.index_format = if item.mesh.index_is_u16 {
                            wgpu::IndexFormat::Uint16
                        } else {
                            wgpu::IndexFormat::Uint32
                        };
                        bufs.present_stream_mask = resources::compute_present_stream_mask(
                            &bufs.sections,
                            bufs.extra.is_some(),
                        );
                        existing.all_positions_zero = item.mesh.all_positions_zero;
                        existing.fullscreen_coverage =
                            resources::classify_fullscreen_prepacked(&item.mesh);
                        if !item.mesh.indices_unchanged {
                            existing.index_pattern_tag = item.mesh.index_pattern_tag;
                            existing.uploaded_index_count = item.mesh.index_count;
                        }
                        let sub = resources::SubMesh {
                            start: 0,
                            count: item.mesh.index_count,
                            quad_start: 0,
                            quad_count: 0,
                            base_vertex: 0,
                            topology: resources::Topology::Triangles,
                        };
                        if existing.submeshes.len() == 1 {
                            existing.submeshes[0] = sub;
                        } else {
                            existing.submeshes.clear();
                            existing.submeshes.push(sub);
                        }
                    }
                    crate::protocol::owned::recycle_prepacked_mesh(item.mesh);
                }
                // `drain(idx..end_idx)` shifted remaining elements down to `idx`.
            }
        } else {
            for item in fast_items {
                self.apply_prepacked_mesh(item.handle, item.mesh);
            }
        }

        for (handle, mesh) in fallback_items {
            self.apply_prepacked_mesh(handle, mesh);
        }
    }

    fn apply_prepacked_mesh(
        &mut self,
        handle: u64,
        mut mesh: crate::protocol::owned::PrepackedMesh,
    ) {
        let _mesh_scope = crate::stage_profile::scope_mesh();
        let perf_on = crate::stage_profile::is_enabled();
        let detached = self.batch.pending_mesh_handles.remove(&handle);
        if perf_on {
            self.frame.perf.mesh_upload_bytes +=
                (mesh.vertex_bytes.len() + mesh.index_bytes().len()) as u64;
        }
        if detached && self.batch.last_pending_mesh == handle {
            self.batch.last_pending_mesh = 0;
        }
        // Steady-state fast path for dynamic particle/trail meshes whose existing GPU buffers
        // already cover the new upload: stage directly in place without removing/reinserting the
        // `GpuMesh`, allocating a fresh `Vec<SubMesh>`, or churning `wgpu::Buffer` handles.
        let v_len = mesh.vertex_bytes.len();
        let v_aligned = v_len.next_multiple_of(4);
        let v_slot = v_aligned.next_multiple_of(wgpu::MAP_ALIGNMENT as usize);
        let v_size = (v_aligned as u64).max(16);
        let desired_fmt = if mesh.index_is_u16 {
            wgpu::IndexFormat::Uint16
        } else {
            wgpu::IndexFormat::Uint32
        };
        let idx_bytes: &[u8] = mesh.index_bytes();
        let i_len = idx_bytes.len();
        let i_aligned = i_len.next_multiple_of(4);
        let i_slot = i_aligned.next_multiple_of(wgpu::MAP_ALIGNMENT as usize);
        let i_size = if mesh.indices_unchanged {
            0
        } else {
            (i_aligned as u64).max(16)
        };
        let staged_bytes = self.batch.pre_stage_uploads.len()
            + self.batch.pre_stage_direct_bytes
            + self.batch.staging_uploads.len();
        let both_fit_staging = v_slot <= MAX_COALESCED_UPLOAD_BYTES
            && i_slot <= MAX_COALESCED_UPLOAD_BYTES
            && staged_bytes.saturating_add(v_slot).saturating_add(i_slot)
                <= MAX_STAGING_BATCH_BYTES;
        let index_shared_write =
            !mesh.indices_unchanged && self.batch.shared_index_handles.contains(&handle);
        if !detached
            && !index_shared_write
            && both_fit_staging
            && mesh.extra_vertices.is_none()
            && !self.mesh_has_gpu_indices(handle)
            && let Some((vertex_buf, index_buf)) =
                self.resources.meshes.get(&handle).and_then(|m| {
                    let idx_ok = if mesh.indices_unchanged {
                        mesh.index_pattern_tag != 0
                            && m.index_pattern_tag == mesh.index_pattern_tag
                            && m.index_format == desired_fmt
                            && m.uploaded_index_count >= mesh.index_count
                    } else {
                        m.index.size() >= i_size
                    };
                    if m.extra.is_none() && m.vertex.size() >= v_size && idx_ok {
                        Some((m.vertex.clone(), m.index.clone()))
                    } else {
                        None
                    }
                })
        {
            // A full prepacked upload replaces the entire vertex layout (including `v_len == 0`),
            // so drop any queued `pre_stage_mesh_copies` targeting `vertex_buf` before staging.
            if !self.batch.pre_stage_mesh_copies.is_empty() {
                self.batch
                    .pre_stage_mesh_copies
                    .retain(|c| c.destination != vertex_buf);
            }
            let v_ok = v_len == 0 || self.stage_direct_write(&vertex_buf, 0, &mesh.vertex_bytes);
            if v_ok {
                let i_ok = i_len == 0 || self.stage_direct_write(&index_buf, 0, idx_bytes);
                if !i_ok {
                    // Vertex upload already succeeded in place; fall back only for the index
                    // buffer without duplicating the staged vertex copy.
                    self.batch
                        .pre_stage_copies
                        .retain(|c| c.destination != index_buf);
                    if self.batch.pre_stage_direct_targets.remove(&index_buf) {
                        self.batch
                            .pre_stage_direct_copies
                            .retain(|c| c.destination != index_buf);
                    }
                    let _ = resources::write_buffer(
                        &self.gpu.device,
                        &self.gpu.queue,
                        Some(index_buf),
                        idx_bytes,
                        MESH_INDEX_USAGE,
                        "unbound indices",
                    );
                }
                self.invalidate_mesh_buffers(handle, false);
                if let Some(existing) = self.resources.meshes.get_mut(&handle) {
                    let bufs = Arc::make_mut(&mut existing.buffers);
                    bufs.sections = mesh.sections;
                    bufs.index_format = if mesh.index_is_u16 {
                        wgpu::IndexFormat::Uint16
                    } else {
                        wgpu::IndexFormat::Uint32
                    };
                    bufs.present_stream_mask = resources::compute_present_stream_mask(
                        &bufs.sections,
                        bufs.extra.is_some(),
                    );
                    existing.all_positions_zero = mesh.all_positions_zero;
                    existing.fullscreen_coverage = resources::classify_fullscreen_prepacked(&mesh);
                    if !mesh.indices_unchanged {
                        existing.index_pattern_tag = mesh.index_pattern_tag;
                        existing.uploaded_index_count = mesh.index_count;
                    }
                    let sub = resources::SubMesh {
                        start: 0,
                        count: mesh.index_count,
                        quad_start: 0,
                        quad_count: 0,
                        base_vertex: 0,
                        topology: resources::Topology::Triangles,
                    };
                    if existing.submeshes.len() == 1 {
                        existing.submeshes[0] = sub;
                    } else {
                        existing.submeshes.clear();
                        existing.submeshes.push(sub);
                    }
                }
                crate::protocol::owned::recycle_prepacked_mesh(mesh);
                if perf_on {
                    self.frame.perf.mesh_prepacked_in_place += 1;
                }
                return;
            }
        }
        if perf_on {
            if detached {
                self.frame.perf.mesh_prepacked_detached += 1;
            } else {
                self.frame.perf.mesh_prepacked_grow += 1;
            }
        }

        let old = self.resources.meshes.remove(&handle);
        let (old_vertex, old_extra, old_index, old_idx_tag, old_idx_count, old_idx_fmt) = match old
        {
            Some(m) => {
                let (v, e, i, fmt) = match Arc::try_unwrap(m.buffers) {
                    Ok(b) => (b.vertex, b.extra, b.index, b.index_format),
                    Err(arc) => (
                        arc.vertex.clone(),
                        arc.extra.clone(),
                        arc.index.clone(),
                        arc.index_format,
                    ),
                };
                (
                    Some(v),
                    e,
                    Some(i),
                    m.index_pattern_tag,
                    m.uploaded_index_count,
                    Some(fmt),
                )
            }
            None => (None, None, None, 0, 0, None),
        };
        let keep_unchanged_indices = mesh.indices_unchanged
            && mesh.index_pattern_tag != 0
            && old_index.is_some()
            && old_idx_tag == mesh.index_pattern_tag
            && old_idx_fmt == Some(desired_fmt)
            && old_idx_count >= mesh.index_count;
        let index_detached = detached || self.batch.shared_index_handles.contains(&handle);
        let (reuse_vertex, reuse_extra, reuse_index) = if detached {
            if let Some(b) = old_vertex {
                self.retire_mesh_buffer(MESH_VERTEX_USAGE, b);
            }
            if let Some(b) = old_extra {
                self.retire_mesh_buffer(MESH_EXTRA_USAGE, b);
            }
            let reused_idx = if keep_unchanged_indices {
                // `old_index` is immutable when `indices_unchanged` is true, so sharing it
                // across the detached prior draw and the new mesh avoids reallocation and upload.
                // Mark `handle` in `shared_index_handles` so any subsequent index-writing upload
                // before submit retires `old_index` instead of mutating it in place.
                self.batch.shared_index_handles.insert(handle);
                old_index
            } else {
                self.batch.shared_index_handles.remove(&handle);
                if let Some(b) = old_index {
                    self.retire_mesh_buffer(MESH_INDEX_USAGE, b);
                }
                self.take_pooled_mesh_buffer(MESH_INDEX_USAGE, i_size.max(16))
            };
            let extra_need = mesh.extra_vertices.as_ref().map(|e| {
                (std::mem::size_of_val(e.as_slice()) as u64)
                    .max(16)
                    .next_multiple_of(4)
            });
            (
                self.take_pooled_mesh_buffer(MESH_VERTEX_USAGE, v_size),
                extra_need.and_then(|sz| self.take_pooled_mesh_buffer(MESH_EXTRA_USAGE, sz)),
                reused_idx,
            )
        } else if !keep_unchanged_indices && index_detached {
            self.batch.shared_index_handles.remove(&handle);
            if let Some(b) = old_index {
                self.retire_mesh_buffer(MESH_INDEX_USAGE, b);
            }
            (
                old_vertex,
                old_extra,
                self.take_pooled_mesh_buffer(MESH_INDEX_USAGE, i_size.max(16)),
            )
        } else {
            (old_vertex, old_extra, old_index)
        };
        let extra = mesh.extra_vertices.take().map(|e| {
            self.write_mesh_buffer(
                reuse_extra,
                bytemuck::cast_slice(&e),
                MESH_EXTRA_USAGE,
                "unbound extra vertices",
            )
        });
        let vertex = self.write_mesh_buffer(
            reuse_vertex,
            &mesh.vertex_bytes,
            MESH_VERTEX_USAGE,
            "unbound vertices",
        );
        let keep_gpu_indices = !keep_unchanged_indices
            && !index_detached
            && self.mesh_has_gpu_indices(handle)
            && reuse_index
                .as_ref()
                .is_some_and(|buffer| buffer.size() >= (mesh.index_bytes().len() as u64).max(16));
        self.invalidate_mesh_buffers(handle, keep_gpu_indices);
        let (index, index_pattern_tag, uploaded_index_count, submesh_count) =
            if keep_unchanged_indices {
                (
                    reuse_index.unwrap(),
                    old_idx_tag,
                    old_idx_count,
                    mesh.index_count,
                )
            } else if keep_gpu_indices {
                (reuse_index.unwrap(), 0, 0, mesh.index_count)
            } else if mesh.indices_unchanged {
                debug_assert!(
                    !mesh.indices_unchanged,
                    "indices_unchanged upload missed cached GPU index buffer for mesh {handle}"
                );
                (
                    self.write_mesh_buffer(reuse_index, &[], MESH_INDEX_USAGE, "unbound indices"),
                    0,
                    0,
                    0,
                )
            } else {
                (
                    self.write_mesh_buffer(
                        reuse_index,
                        mesh.index_bytes(),
                        MESH_INDEX_USAGE,
                        "unbound indices",
                    ),
                    mesh.index_pattern_tag,
                    mesh.index_count,
                    mesh.index_count,
                )
            };
        let index_format = if mesh.index_is_u16 && !keep_gpu_indices {
            wgpu::IndexFormat::Uint16
        } else {
            wgpu::IndexFormat::Uint32
        };
        let submeshes = vec![resources::SubMesh {
            start: 0,
            count: submesh_count,
            quad_start: 0,
            quad_count: 0,
            base_vertex: 0,
            topology: resources::Topology::Triangles,
        }];
        let sections = mesh.sections;
        let all_positions_zero = mesh.all_positions_zero;
        let fullscreen_coverage = resources::classify_fullscreen_prepacked(&mesh);
        crate::protocol::owned::recycle_prepacked_mesh(mesh);
        self.resources.meshes.insert(
            handle,
            GpuMesh {
                buffers: Arc::new(resources::GpuMeshBuffers::new(
                    vertex,
                    sections,
                    extra,
                    index,
                    index_format,
                )),
                submeshes,
                all_positions_zero,
                fullscreen_coverage,
                index_pattern_tag,
                uploaded_index_count,
            },
        );
    }

    /// Directly streams native skinning output slices into an existing mesh's vertex buffer
    /// without intermediate heap `Vec` allocations. On GLES backends, queues a lightweight
    /// `UploadMeshDeformedNative` entry drained inside the single pinned EGL context scope.
    /// Returns `Some(staged_bytes)` if handled directly, or `None` to fall back to `UploadMeshDeformed`.
    pub fn try_apply_mesh_deformed_native(
        &mut self,
        handle: u64,
        skin_output_id: u64,
    ) -> Option<usize> {
        if self.gpu.is_gles {
            let snapshot = unbound_world::skinning::snapshot_deformed_output(skin_output_id)?;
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
            let staged = snapshot.positions.len().saturating_mul(
                size_of::<resources::PositionVertex>()
                    + size_of::<resources::NormalTangentVertex>(),
            );
            self.apply(Upload::UploadMeshDeformedNative { handle, snapshot });
            return Some(staged);
        }
        let perf_t0 = if crate::stage_profile::is_enabled() {
            self.frame.perf.deforms += 1;
            Some(Instant::now())
        } else {
            None
        };
        if self.has_pending_work() && self.mesh_requires_flush(handle) {
            self.flush_deferred();
        }
        let staged = unbound_world::skinning::with_deformed_output(
            skin_output_id,
            |positions, normals, tangents| {
                if unbound_world::sprite_batch::has_cached_meshes()
                    && let Ok(mut cache) = unbound_world::sprite_batch::global_cache().write()
                {
                    cache.update_mesh_deformed(handle, positions, normals, tangents);
                }
                self.apply_mesh_deformed_slices(handle, positions, normals, tangents);
                positions.len().saturating_mul(
                    size_of::<resources::PositionVertex>()
                        + size_of::<resources::NormalTangentVertex>(),
                )
            },
        )
        .unwrap_or(0);
        if let Some(t0) = perf_t0 {
            self.frame.perf.upload_us += t0.elapsed().as_micros() as u64;
        }
        Some(staged)
    }

    fn apply_mesh_deformed_slices(
        &mut self,
        handle: u64,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        tangents: &[[f32; 4]],
    ) {
        let _mesh_scope = crate::stage_profile::scope_mesh();
        let n = positions.len();
        let target = self.resources.meshes.get_mut(&handle).and_then(|m| {
            if m.sections.vertices == n as u32 && m.vertex.size() >= m.sections.total_bytes {
                m.all_positions_zero = positions
                    .iter()
                    .all(|p| p[0] == 0.0 && p[1] == 0.0 && p[2] == 0.0);
                m.fullscreen_coverage = resources::FullscreenMeshCoverage::None;
                Some((m.vertex.clone(), m.sections))
            } else {
                None
            }
        });
        if let Some((mut vertex_buf, mut sections)) = target {
            if n > 0 {
                let needs_nt_upgrade =
                    !sections.has_nt() && (!normals.is_empty() || !tangents.is_empty());
                let target_sections = if needs_nt_upgrade {
                    sections.with_nt()
                } else {
                    sections
                };
                // Only remove from `pending_mesh_handles` when actually detaching and writing the
                // deformed slices; skipped/empty deforms leave the existing in-flight buffer bound.
                let detached = self.batch.pending_mesh_handles.remove(&handle);
                if detached {
                    self.batch.shared_index_handles.insert(handle);
                }
                if detached && self.batch.last_pending_mesh == handle {
                    self.batch.last_pending_mesh = 0;
                }
                if detached || needs_nt_upgrade {
                    let need_size = target_sections.total_bytes.max(16).next_multiple_of(4);
                    let new_buf = self
                        .take_pooled_mesh_buffer(MESH_VERTEX_USAGE, need_size)
                        .unwrap_or_else(|| {
                            let alloc_size = resources::buffer_alloc_size(
                                target_sections.total_bytes as usize,
                                true,
                            );
                            self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                                label: Some("unbound vertices"),
                                size: alloc_size,
                                usage: MESH_VERTEX_USAGE | wgpu::BufferUsages::COPY_DST,
                                mapped_at_creation: false,
                            })
                        });
                    if sections.has_uv0() {
                        let uv0_len = (n as u64 * size_of::<resources::Uv0Vertex>() as u64)
                            .next_multiple_of(4);
                        if uv0_len > 0 {
                            self.batch.pre_stage_mesh_copies.push(MeshSectionCopy {
                                source: vertex_buf.clone(),
                                destination: new_buf.clone(),
                                src_offset: sections.uv0_offset,
                                dst_offset: target_sections.uv0_offset,
                                size: uv0_len,
                            });
                        }
                    }
                    if let (Some(src_tail), Some(dst_tail)) =
                        (sections.tail_offset(), target_sections.tail_offset())
                    {
                        let tail_len = sections.total_bytes.saturating_sub(src_tail);
                        if tail_len > 0 {
                            self.batch.pre_stage_mesh_copies.push(MeshSectionCopy {
                                source: vertex_buf.clone(),
                                destination: new_buf.clone(),
                                src_offset: src_tail,
                                dst_offset: dst_tail,
                                size: tail_len,
                            });
                        }
                    }
                    if let Some(m) = self.resources.meshes.get_mut(&handle) {
                        m.buffers = Arc::new(resources::GpuMeshBuffers::new(
                            new_buf.clone(),
                            target_sections,
                            m.buffers.extra.clone(),
                            m.buffers.index.clone(),
                            m.buffers.index_format,
                        ));
                    }
                    self.retire_mesh_buffer(MESH_VERTEX_USAGE, vertex_buf);
                    vertex_buf = new_buf;
                    sections = target_sections;
                }
                let pos_slice: &[u8] = bytemuck::cast_slice(positions);
                if sections.has_nt() {
                    // Pack normals+tangents in L1-cached scratch first, then stream both positions
                    // and normals+tangents through a single mapped staging range (and a single GPU
                    // copy when UV0 is absent and NT immediately follows Pos).
                    let nt_bytes = n * size_of::<resources::NormalTangentVertex>();
                    let mut scratch = std::mem::take(&mut self.resources.mesh_build_scratch);
                    scratch.resize(nt_bytes, 0);
                    resources::write_normal_tangent_section_raw(
                        n,
                        normals,
                        tangents,
                        &mut scratch[..nt_bytes],
                    );
                    if !self.stage_direct_write_pair(
                        &vertex_buf,
                        0,
                        pos_slice,
                        sections.nt_offset,
                        &scratch[..nt_bytes],
                    ) {
                        if !self.stage_direct_write(&vertex_buf, 0, pos_slice) {
                            self.fallback_write_partial_mesh_buffer(&vertex_buf, 0, pos_slice);
                        }
                        if !self.stage_direct_write(
                            &vertex_buf,
                            sections.nt_offset,
                            &scratch[..nt_bytes],
                        ) {
                            self.fallback_write_partial_mesh_buffer(
                                &vertex_buf,
                                sections.nt_offset,
                                &scratch[..nt_bytes],
                            );
                        }
                    }
                    if scratch.capacity() > MAX_COALESCED_UPLOAD_BYTES {
                        scratch = Vec::new();
                    }
                    self.resources.mesh_build_scratch = scratch;
                } else if !self.stage_direct_write(&vertex_buf, 0, pos_slice) {
                    self.fallback_write_partial_mesh_buffer(&vertex_buf, 0, pos_slice);
                }
            }
            self.invalidate_mesh_buffers(handle, true);
        }
    }

    pub(super) fn apply_inner(&mut self, upload: Upload) {
        let device = self.gpu.device.clone();
        match upload {
            Upload::UploadMeshDeformed {
                handle,
                positions,
                normals,
                tangents,
            } => {
                const _: () =
                    assert!(size_of::<crate::protocol::Vector3>() == size_of::<[f32; 3]>());
                const _: () =
                    assert!(align_of::<crate::protocol::Vector3>() == align_of::<[f32; 3]>());
                const _: () =
                    assert!(size_of::<crate::protocol::Vector4>() == size_of::<[f32; 4]>());
                const _: () =
                    assert!(align_of::<crate::protocol::Vector4>() == align_of::<[f32; 4]>());
                // SAFETY: `Vector3`/`Vector4` are `#[repr(C)]` f32 tuples layout-identical to `[f32; 3]`/`[f32; 4]`.
                let raw_pos: &[[f32; 3]] = unsafe {
                    std::slice::from_raw_parts(
                        positions.as_ptr().cast::<[f32; 3]>(),
                        positions.len(),
                    )
                };
                let raw_norm: &[[f32; 3]] = unsafe {
                    std::slice::from_raw_parts(normals.as_ptr().cast::<[f32; 3]>(), normals.len())
                };
                let raw_tan: &[[f32; 4]] = unsafe {
                    std::slice::from_raw_parts(tangents.as_ptr().cast::<[f32; 4]>(), tangents.len())
                };
                self.apply_mesh_deformed_slices(handle, raw_pos, raw_norm, raw_tan);
            }
            Upload::UploadMeshDeformedNative { handle, snapshot } => {
                self.apply_mesh_deformed_slices(
                    handle,
                    &snapshot.positions,
                    &snapshot.normals,
                    &snapshot.tangents,
                );
            }
            Upload::UploadMesh(handle, mesh) => {
                if crate::stage_profile::is_enabled() {
                    self.frame.perf.mesh_upload_slow += 1;
                }
                let _mesh_scope = crate::stage_profile::scope_mesh();
                let detached = self.batch.pending_mesh_handles.remove(&handle);
                let index_detached = detached || self.batch.shared_index_handles.remove(&handle);
                if detached && self.batch.last_pending_mesh == handle {
                    self.batch.last_pending_mesh = 0;
                }
                let sections = resources::VertexSections::for_mesh(&mesh);
                let total_bytes = sections.total_bytes as usize;
                let (indices, submeshes) = resources::build_mesh_indices_cow(&mesh);
                let extra_vertices = resources::build_extra(&mesh);
                let old = self.resources.meshes.remove(&handle);
                let (old_vertex, old_extra, old_index) = match old {
                    Some(m) => match Arc::try_unwrap(m.buffers) {
                        Ok(b) => (Some(b.vertex), b.extra, Some(b.index)),
                        Err(arc) => (
                            Some(arc.vertex.clone()),
                            arc.extra.clone(),
                            Some(arc.index.clone()),
                        ),
                    },
                    None => (None, None, None),
                };
                let vertex_size = (total_bytes as u64).max(16).next_multiple_of(4);
                let index_size = (indices.len() as u64 * 4).max(16).next_multiple_of(4);
                let (reuse_vertex, reuse_extra, reuse_index) = if detached {
                    if let Some(b) = old_vertex {
                        self.retire_mesh_buffer(MESH_VERTEX_USAGE, b);
                    }
                    if let Some(b) = old_extra {
                        self.retire_mesh_buffer(MESH_EXTRA_USAGE, b);
                    }
                    if let Some(b) = old_index {
                        self.retire_mesh_buffer(MESH_INDEX_USAGE, b);
                    }
                    let extra_need = extra_vertices.as_ref().map(|e| {
                        (std::mem::size_of_val(e.as_slice()) as u64)
                            .max(16)
                            .next_multiple_of(4)
                    });
                    (
                        self.take_pooled_mesh_buffer(MESH_VERTEX_USAGE, vertex_size),
                        extra_need
                            .and_then(|sz| self.take_pooled_mesh_buffer(MESH_EXTRA_USAGE, sz)),
                        self.take_pooled_mesh_buffer(MESH_INDEX_USAGE, index_size),
                    )
                } else if index_detached {
                    if let Some(b) = old_index {
                        self.retire_mesh_buffer(MESH_INDEX_USAGE, b);
                    }
                    (
                        old_vertex,
                        old_extra,
                        self.take_pooled_mesh_buffer(MESH_INDEX_USAGE, index_size),
                    )
                } else {
                    (old_vertex, old_extra, old_index)
                };
                let extra = extra_vertices.map(|e| {
                    self.write_mesh_buffer(
                        reuse_extra,
                        bytemuck::cast_slice(&e),
                        MESH_EXTRA_USAGE,
                        "unbound extra vertices",
                    )
                });
                let vertex = match reuse_vertex {
                    Some(buffer) if buffer.size() >= vertex_size => {
                        let mut scratch = std::mem::take(&mut self.resources.mesh_build_scratch);
                        if scratch.len() < total_bytes {
                            scratch.resize(total_bytes, 0);
                        } else {
                            scratch.truncate(total_bytes);
                        }
                        resources::write_mesh_soa_into(&mesh, sections, &mut scratch);
                        let buf = self.write_mesh_buffer(
                            Some(buffer),
                            &scratch,
                            MESH_VERTEX_USAGE,
                            "unbound vertices",
                        );
                        if scratch.capacity() > MAX_COALESCED_UPLOAD_BYTES {
                            scratch = Vec::new();
                        }
                        self.resources.mesh_build_scratch = scratch;
                        buf
                    }
                    other => {
                        let alloc_size =
                            resources::buffer_alloc_size(total_bytes, detached || other.is_some());
                        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("unbound vertices"),
                            size: alloc_size,
                            usage: MESH_VERTEX_USAGE | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: total_bytes > 0,
                        });
                        if total_bytes > 0 {
                            let padded = total_bytes.next_multiple_of(4);
                            {
                                let mut mapped = buffer
                                    .slice(0..padded as u64)
                                    .get_mapped_range_mut()
                                    .expect("buffer created mapped_at_creation");
                                resources::write_mesh_soa_to_mapped(
                                    &mesh,
                                    sections,
                                    mapped.slice(..total_bytes),
                                );
                                if padded > total_bytes {
                                    mapped.slice(total_bytes..padded).fill(0);
                                }
                            }
                            buffer.unmap();
                        }
                        buffer
                    }
                };
                let keep_gpu_indices = !index_detached
                    && self.mesh_has_gpu_indices(handle)
                    && reuse_index
                        .as_ref()
                        .is_some_and(|buffer| buffer.size() >= (indices.len() as u64 * 4).max(16));
                self.invalidate_mesh_buffers(handle, keep_gpu_indices);
                let index = if keep_gpu_indices {
                    reuse_index.unwrap()
                } else {
                    self.write_mesh_buffer(
                        reuse_index,
                        bytemuck::cast_slice(&indices),
                        MESH_INDEX_USAGE,
                        "unbound indices",
                    )
                };
                let all_positions_zero = mesh
                    .positions
                    .iter()
                    .all(|p| p.x == 0.0 && p.y == 0.0 && p.z == 0.0);
                let fullscreen_coverage = resources::classify_fullscreen_mesh(
                    &mesh.positions,
                    &indices,
                    &submeshes,
                    all_positions_zero,
                );
                self.resources.meshes.insert(
                    handle,
                    GpuMesh {
                        buffers: Arc::new(resources::GpuMeshBuffers::new(
                            vertex,
                            sections,
                            extra,
                            index,
                            wgpu::IndexFormat::Uint32,
                        )),
                        submeshes,
                        all_positions_zero,
                        fullscreen_coverage,
                        index_pattern_tag: 0,
                        uploaded_index_count: 0,
                    },
                );
            }
            Upload::UploadMeshPrepacked(handle, mesh) => {
                self.apply_prepacked_mesh(handle, mesh);
            }
            Upload::UploadMeshPrepackedBatch(meshes) => {
                self.apply_prepacked_mesh_batch(meshes);
            }
            Upload::ReleaseMesh(handle) => {
                self.batch.shared_index_handles.remove(&handle);
                self.resources.meshes.remove(&handle);
                for slot in 0..4 {
                    self.resources.mesh_buffers.remove(&(handle, slot));
                }
                self.resources.mesh_buffer_meshes.remove(&handle);
            }
            Upload::UploadTexture(handle, mut texture) => {
                // Stored in the screen's channel order only where the screen is blue first.
                texture.screen_order &= self.gpu.conventions.screen_bgra;
                let mut old = self.resources.textures.remove(&handle);
                let prev_generation = old.as_ref().map(|g| g.generation);
                let prev_depth = old.as_ref().and_then(|g| g.depth_texture.clone());
                let prev_msaa = old
                    .as_ref()
                    .and_then(|g| g.msaa.as_ref().map(|(v, _)| v.texture().clone()));
                let previous = old
                    .as_ref()
                    .map(|gpu| (gpu.texture.clone(), gpu.sampler_key));
                let size = (texture.width.max(1) as u32, texture.height.max(1) as u32);
                let mut restored = None;
                let mut stashed_full_resolution = false;
                let mut dropped_full_res_depth: Option<wgpu::Texture> = None;
                let mut dropped_full_res_msaa: Option<wgpu::Texture> = None;
                if let (Some(logical), Some(full)) = (texture.logical, &old)
                    && size != logical
                    && (full.width, full.height) == logical
                {
                    // Scaled from its full size: that allocation is kept, the scaled one new,
                    // its samples published first if it is still the bound target.
                    let gpu = old.take().expect("matched");
                    self.publish_resolve_now(&gpu.texture);
                    let kept = FullResolution {
                        mips: self.targets.pending_mips.get(&gpu.texture).copied(),
                        resolve: self.targets.resolve_history.remove(&gpu.texture),
                        gpu,
                    };
                    if let Some(prev_full) = self.resources.full_resolution.insert(handle, kept) {
                        dropped_full_res_depth = prev_full.gpu.depth_texture;
                        dropped_full_res_msaa =
                            prev_full.gpu.msaa.map(|(v, _)| v.texture().clone());
                    }
                    stashed_full_resolution = true;
                } else if let Some(full) = self.resources.full_resolution.remove(&handle) {
                    if (full.gpu.width, full.gpu.height) == size {
                        // At its full size again (the factors may still round up to it): the
                        // kept allocation, whose shape the upload checks.
                        restored = Some((full.gpu.texture.clone(), full.mips, full.resolve));
                        old = Some(full.gpu);
                    } else if texture.logical.is_some() {
                        // Scaled to another size: still kept.
                        self.resources.full_resolution.insert(handle, full);
                    } else {
                        dropped_full_res_depth = full.gpu.depth_texture;
                        dropped_full_res_msaa = full.gpu.msaa.map(|(v, _)| v.texture().clone());
                    }
                }
                let next_generation = self.resources.generation + 1;
                let mut gpu = resources::upload_texture_with_options(
                    &device,
                    &self.gpu.queue,
                    old,
                    &texture,
                    next_generation,
                    self.gpu.conventions.native_metal_packed,
                    self.gpu.view_formats_supported,
                    self.targets.color_space == 1,
                    &mut |desc| device.create_texture(desc),
                );
                let restored_kept = restored.is_some();
                // What it had when it was scaled, if it is the one kept: its pending automatic
                // mips and its retained resolve (a multisampled texture's published image).
                if let Some((_, mips, resolve)) =
                    restored.filter(|(kept, _, _)| *kept == gpu.texture)
                {
                    if let Some(format) = mips {
                        self.targets
                            .pending_mips
                            .insert(gpu.texture.clone(), format);
                    }
                    if let Some(resolve) = resolve {
                        self.targets
                            .resolve_history
                            .insert(gpu.texture.clone(), resolve);
                    }
                }
                if !stashed_full_resolution {
                    if let Some(prev_d) = prev_depth.as_ref() {
                        self.targets
                            .clean_depth_only_clear
                            .retain(|v, _| v.texture() != prev_d);
                        if gpu.depth_texture.as_ref() != Some(prev_d) {
                            self.shaders.depth_textures_sampled.remove(prev_d);
                        }
                    }
                    if let Some(prev_m) = prev_msaa.as_ref()
                        && gpu.msaa.as_ref().map(|(v, _)| v.texture()) != Some(prev_m)
                    {
                        self.targets.discarded_msaa.remove(prev_m);
                    }
                }
                if let Some(dropped_d) = dropped_full_res_depth.as_ref() {
                    self.targets
                        .clean_depth_only_clear
                        .retain(|v, _| v.texture() != dropped_d);
                    self.shaders.depth_textures_sampled.remove(dropped_d);
                }
                if let Some(dropped_m) = dropped_full_res_msaa.as_ref() {
                    self.targets.discarded_msaa.remove(dropped_m);
                }
                if !self.gpu.view_formats_supported {
                    let is_color_format =
                        gpu.format == 0 || texture_format::block_color(gpu.format);
                    if gpu.render_target
                        && texture.data.is_empty()
                        && !gpu.random_write
                        && is_color_format
                    {
                        self.resources.early_srgb_uploads.remove(&handle);
                        self.resources
                            .rt_srgb_packets
                            .insert(handle, texture.clone());
                    } else if !self.targets.color_space_known
                        && !gpu.render_target
                        && is_color_format
                    {
                        self.resources.rt_srgb_packets.remove(&handle);
                        if texture.data.is_empty() {
                            if let Some(prev) = self.resources.early_srgb_uploads.get_mut(&handle) {
                                prev.filter_mode = texture.filter_mode;
                                prev.wrap_u = texture.wrap_u;
                                prev.wrap_v = texture.wrap_v;
                                prev.wrap_w = texture.wrap_w;
                                prev.aniso_level = texture.aniso_level;
                                prev.depth_compare = texture.depth_compare;
                                prev.logical = texture.logical;
                            }
                        } else {
                            self.resources
                                .early_srgb_uploads
                                .insert(handle, texture.clone());
                        }
                    } else {
                        self.resources.early_srgb_uploads.remove(&handle);
                        self.resources.rt_srgb_packets.remove(&handle);
                    }
                }
                let preserved_in_place = !restored_kept
                    && !stashed_full_resolution
                    && !gpu.render_target
                    && !texture.retain_resolve
                    && gpu.native_depth.is_none()
                    && prev_generation == Some(gpu.generation)
                    && previous.as_ref().is_some_and(|(prev_tex, prev_sampler)| {
                        *prev_tex == gpu.texture && *prev_sampler == gpu.sampler_key
                    });
                if preserved_in_place {
                    let mip_changed = gpu.set_mip_base(self.mip_base(handle));
                    if mip_changed {
                        self.resources.generation += 1;
                        gpu.generation = self.resources.generation;
                        self.evict_texture_groups(handle);
                    }
                    self.resources.textures.insert(handle, gpu);
                } else {
                    self.resources.generation += 1;
                    gpu.generation = self.resources.generation;
                    self.install_texture(handle, gpu, previous, &texture);
                }
            }
            Upload::ReleaseTexture(handle) => {
                #[cfg(target_os = "linux")]
                self.restore_external_vulkan(handle);
                self.resources.generation += 1;
                let has_pending = self.has_pending_work();
                // Before the plugins forget it: an external texture's storage stays its source's.
                if let Some(texture) = self.resources.textures.remove(&handle) {
                    if let Some(depth_tex) = texture.depth_texture.as_ref() {
                        if has_pending {
                            // Keep `depth_textures_sampled` and `clean_depth_only_clear` intact
                            // until the pending batch finishes encoding, then clean them up in
                            // `reset_pending_batch`.
                            self.batch.released_depth_textures.insert(depth_tex.clone());
                        } else {
                            self.targets
                                .clean_depth_only_clear
                                .retain(|v, _| v.texture() != depth_tex);
                            self.shaders.depth_textures_sampled.remove(depth_tex);
                        }
                    }
                    if let Some((msaa_view, _)) = texture.msaa.as_ref() {
                        let msaa_tex = msaa_view.texture().clone();
                        if has_pending {
                            // Keep `discarded_msaa` intact until the pending batch finishes
                            // encoding so any earlier pending LoadOp::Load pass still seeds it.
                            self.batch.released_msaa_textures.insert(msaa_tex);
                        } else {
                            self.targets.discarded_msaa.remove(&msaa_tex);
                        }
                    }
                    if !self.storage_held(&texture.texture) {
                        self.shaders
                            .compute_bindings
                            .release_texture(&texture.texture);
                        self.shaders.mipmaps.release(&texture.texture);
                        self.targets.pending_mips.remove(&texture.texture);
                        self.targets
                            .pending_packed
                            .retain(|(t, _, _), _| *t != texture.texture);
                        self.release_resolve_history(&texture.texture);
                    }
                }
                self.release_plugin_texture(handle);
                self.resources.early_srgb_uploads.remove(&handle);
                self.resources.rt_srgb_packets.remove(&handle);
                self.resources.texture_mip_biases.remove(&handle);
                self.resources.texture_mip_limits.remove(&handle);
                self.shaders.bit_views.retain(|(h, _), _| *h != handle);
                self.shaders.stencil_views.remove(&handle);
                self.shaders
                    .depth_main_groups
                    .retain(|(h, _), _| *h != handle);
                self.targets.feedback_copies.remove(&handle);
                self.targets.grab_last_frame.remove(&handle);
                if let Some(full) = self.resources.full_resolution.remove(&handle) {
                    if let Some(depth_tex) = full.gpu.depth_texture.as_ref() {
                        if has_pending {
                            self.batch.released_depth_textures.insert(depth_tex.clone());
                        } else {
                            self.targets
                                .clean_depth_only_clear
                                .retain(|v, _| v.texture() != depth_tex);
                            self.shaders.depth_textures_sampled.remove(depth_tex);
                        }
                    }
                    if let Some((msaa_view, _)) = full.gpu.msaa.as_ref() {
                        let msaa_tex = msaa_view.texture().clone();
                        if has_pending {
                            self.batch.released_msaa_textures.insert(msaa_tex);
                        } else {
                            self.targets.discarded_msaa.remove(&msaa_tex);
                        }
                    }
                }
                self.evict_texture_groups(handle);
            }
            Upload::TextureMipBias(handle, bias) => {
                self.resources.texture_mip_biases.insert(handle, bias);
                self.evict_texture_groups(handle);
                if let Some(texture) = self.resources.textures.get_mut(&handle) {
                    self.resources.generation += 1;
                    let bias = if bias == 0.0 || !self.gpu.conventions.mip_bias {
                        0
                    } else {
                        bias.to_bits()
                    };
                    if texture.sampler_key.lod_bias_bits != bias {
                        self.shaders
                            .compute_bindings
                            .release_sampler(&texture.texture);
                        texture.sampler_key.lod_bias_bits = bias;
                    }
                    texture.generation = self.resources.generation;
                    texture.bind_groups = [None, None];
                }
            }
            Upload::TextureMipLimit(handle, max_drop, fixed) => {
                if max_drop == 0 {
                    self.resources.texture_mip_limits.remove(&handle);
                } else {
                    self.resources
                        .texture_mip_limits
                        .insert(handle, (max_drop, fixed));
                }
                self.apply_mip_base(handle);
            }
            Upload::TextureSampler(handle, [filter, wrap_u, wrap_v, wrap_w, aniso]) => {
                if let Some(packet) = self.resources.early_srgb_uploads.get_mut(&handle) {
                    packet.filter_mode = filter;
                    packet.wrap_u = wrap_u;
                    packet.wrap_v = wrap_v;
                    packet.wrap_w = wrap_w;
                    packet.aniso_level = aniso;
                }
                if let Some(packet) = self.resources.rt_srgb_packets.get_mut(&handle) {
                    packet.filter_mode = filter;
                    packet.wrap_u = wrap_u;
                    packet.wrap_v = wrap_v;
                    packet.wrap_w = wrap_w;
                    packet.aniso_level = aniso;
                }
                self.evict_texture_groups(handle);
                if let Some(texture) = self.resources.textures.get_mut(&handle) {
                    self.resources.generation += 1;
                    if (
                        texture.sampler_key.filter,
                        texture.sampler_key.wrap_u,
                        texture.sampler_key.wrap_v,
                        texture.sampler_key.wrap_w,
                        texture.sampler_key.aniso,
                    ) != (filter, wrap_u, wrap_v, wrap_w, aniso)
                    {
                        self.shaders
                            .compute_bindings
                            .release_sampler(&texture.texture);
                    }
                    texture.sampler_key.filter = filter;
                    texture.sampler_key.wrap_u = wrap_u;
                    texture.sampler_key.wrap_v = wrap_v;
                    texture.sampler_key.wrap_w = wrap_w;
                    texture.sampler_key.aniso = aniso;
                    texture.generation = self.resources.generation;
                    texture.bind_groups = [None, None];
                }
            }
            Upload::UpdateMaterial(handle, material) => {
                self.apply_update_material(handle, material);
            }
            Upload::ReleaseMaterial(handle) => {
                if let Some(prev) = self.resources.materials.remove(&handle)
                    && prev.published_stream_mask.is_some()
                    && let Ok(mut masks) = self.resources.material_stream_masks.write()
                {
                    masks.remove(&handle);
                }
            }
        }
    }

    pub(super) fn apply_update_material(&mut self, handle: u64, material: owned::Material) {
        for (prop_name, prop_val) in &material.properties {
            if matches!(prop_val, owned::PropertyValue::Buffer(_)) {
                self.ensure_cbuffer_range_names(*prop_name);
            }
        }
        if let Some(existing) = self.resources.materials.get_mut(&handle)
            && existing.resolved.material.shader == material.shader
        {
            let had_published = existing.published_stream_mask.is_some();
            let uniform_only = existing.update_same_shader(material);
            if !uniform_only
                && had_published
                && let Ok(mut masks) = self.resources.material_stream_masks.write()
            {
                masks.remove(&handle);
            }
        } else {
            let had_published = self
                .resources
                .materials
                .get(&handle)
                .is_some_and(|m| m.published_stream_mask.is_some());
            if had_published && let Ok(mut masks) = self.resources.material_stream_masks.write() {
                masks.remove(&handle);
            }
            let resolved = self.shaders.resolver.resolve(&material);
            self.resources
                .materials
                .insert(handle, GpuMaterial::new(resolved));
        }
    }

    /// Shared map of observed per-material vertex stream masks (`VERTEX_STREAM_*`).
    pub fn material_stream_masks(&self) -> Arc<std::sync::RwLock<HashMap<u64, u8>>> {
        self.resources.material_stream_masks.clone()
    }

    /// The top mips a texture drops: the quality level's limit, at most the texture's own; a
    /// fixed count whatever the limit.
    pub(super) fn mip_base(&self, handle: u64) -> u32 {
        self.resources
            .texture_mip_limits
            .get(&handle)
            .map_or(0, |&(max, fixed)| {
                if fixed {
                    max
                } else {
                    max.min(self.resources.mipmap_limit)
                }
            })
    }

    fn update_mip_view(texture: &mut GpuTexture, base: u32, generation: &mut u64) -> bool {
        if !texture.set_mip_base(base) {
            return false;
        }
        *generation += 1;
        texture.generation = *generation;
        true
    }

    fn apply_mip_base(&mut self, handle: u64) {
        let base = self.mip_base(handle);
        if let Some(texture) = self.resources.textures.get_mut(&handle)
            && Self::update_mip_view(texture, base, &mut self.resources.generation)
        {
            self.shaders
                .compute_bindings
                .release_texture(&texture.texture);
            self.evict_texture_groups(handle);
        }
    }

    /// Keep invalidation inside this command: earlier draws own their old groups,
    /// and the next draw must already bind the new sampled views.
    pub(super) fn set_mipmap_limit(&mut self, limit: u32) {
        let resources = &mut self.resources;
        if limit == resources.mipmap_limit {
            return;
        }
        resources.mipmap_limit = limit;
        for (&handle, &(max, fixed)) in &resources.texture_mip_limits {
            if !fixed
                && let Some(texture) = resources.textures.get_mut(&handle)
                && Self::update_mip_view(texture, max.min(limit), &mut resources.generation)
            {
                resources.changed_mip_views.insert(handle);
                self.shaders.stencil_views.remove(&handle);
            }
        }
        if resources.changed_mip_views.is_empty() {
            return;
        }
        let mut changed = std::mem::take(&mut resources.changed_mip_views);
        self.shaders
            .compute_bindings
            .release_textures(changed.iter().map(|h| &resources.textures[h].texture));
        self.evict_texture_groups_matching(|h| changed.contains(&h));
        changed.clear();
        self.resources.changed_mip_views = changed;
    }

    #[cfg(feature = "runtime-shader-compile")]
    pub(crate) fn refresh_shader_includes(
        &mut self,
        dirty: Option<&std::collections::HashSet<std::path::PathBuf>>,
        watched_roots: &[std::path::PathBuf],
    ) -> bool {
        let Some(settings) = self.shaders.compiled.worker_settings() else {
            return false;
        };
        let files = settings.includes.changed_consumers(dirty, watched_roots);
        if files.is_empty() {
            return false;
        }
        self.flush_deferred();
        self.shaders.compiled.invalidate_consumers(&files);
        self.shaders
            .kernels
            .retain(|key, _| !files.contains(std::path::Path::new(&key.file)));
        self.reset_shader_bindings();
        true
    }

    /// Rescans shader roots, clears compiled graphics/compute shader and program bind-group caches,
    /// and re-resolves all live GPU materials so newly imported or modified shaders take effect
    /// immediately without restarting the process.
    pub fn invalidate_shaders(&mut self) {
        self.flush_deferred();
        self.shaders.resolver.reload_shaders();
        self.shaders.compiled.invalidate_shaders();
        self.shaders.kernels.clear();
        self.reset_shader_bindings();
    }

    fn reset_shader_bindings(&mut self) {
        self.rebuild_material_programs();
        self.shaders.program_texture_groups.clear();
        self.shaders.program_buffer_groups.clear();
        self.shaders.fast_buffer_bgs.clear();
        self.shaders.texture_group_epoch = self.shaders.texture_group_epoch.wrapping_add(1);
        self.shaders.buffer_group_epoch = self.shaders.buffer_group_epoch.wrapping_add(1);
        self.frame.warned.retain(|key| {
            !matches!(
                key.kind(),
                WarnKind::ShaderPassError | WarnKind::ShaderPassMissing
            )
        });
    }

    /// The render thread is the sole publisher. Clearing the shared map in place
    /// starts a new program generation for all readers, including the backend
    /// holding its original Arc. Until a real draw publishes again, particle
    /// packing keeps the configured normal and tangent streams.
    pub(super) fn rebuild_material_programs(&mut self) {
        if let Ok(mut masks) = self.resources.material_stream_masks.write() {
            masks.clear();
        }
        self.shaders.error_program = None;
        for mat in self.resources.materials.values_mut() {
            let resolved = self.shaders.resolver.resolve(&mat.resolved.material);
            *mat = GpuMaterial::new(resolved);
        }
    }
}

#[cfg(test)]
mod android_gles_upload_tests {
    use super::*;

    #[test]
    fn android_gles_upload_and_idle_flush_thresholds() {
        // Android uses 4 MiB bounds for both the deferred GLES upload queue and incremental
        // `wgpu_core::PendingWrites` flushes so large scene/bundle bursts do not spike Peak PSS.
        assert_eq!(
            UnityRenderer::max_pending_gles_upload_bytes(true, false),
            4 * 1024 * 1024
        );
        assert_eq!(
            UnityRenderer::max_pending_gles_upload_bytes(false, true),
            12 * 1024 * 1024
        );
        assert_eq!(
            UnityRenderer::max_pending_gles_upload_bytes(false, false),
            32 * 1024 * 1024
        );

        assert_eq!(
            UnityRenderer::gles_idle_pending_writes_flush_bytes(true, false),
            4 * 1024 * 1024
        );
        assert_eq!(
            UnityRenderer::gles_idle_pending_writes_flush_bytes(false, true),
            256 * 1024
        );
        assert_eq!(
            UnityRenderer::gles_idle_pending_writes_flush_bytes(false, false),
            32 * 1024 * 1024
        );

        const THRESH: usize = 4 * 1024 * 1024;
        // Fires when idle GLES upload burst reaches threshold.
        assert!(UnityRenderer::should_flush_idle_gles_pending_writes(
            true, true, false, THRESH, THRESH
        ));
        // Below threshold: keeps batching.
        assert!(!UnityRenderer::should_flush_idle_gles_pending_writes(
            true,
            true,
            false,
            THRESH - 1,
            THRESH
        ));
        // Controls: steady-state frame (`has_pending_work = true`), non-GLES backend, or
        // `allow_idle_flush = false` (drain inside `execute()`) must NEVER flush mid-frame.
        assert!(!UnityRenderer::should_flush_idle_gles_pending_writes(
            true, true, true, THRESH, THRESH
        ));
        assert!(!UnityRenderer::should_flush_idle_gles_pending_writes(
            false, true, false, THRESH, THRESH
        ));
        assert!(!UnityRenderer::should_flush_idle_gles_pending_writes(
            true, false, false, THRESH, THRESH
        ));
        assert!(!UnityRenderer::should_flush_idle_gles_pending_writes(
            true, true, false, 0, 0
        ));
    }

    #[test]
    fn upload_pending_writes_bytes_classifies_bulk_assets_vs_transient_ops() {
        let tex_bytes = vec![0xABu8; 64 * 64 * 4];
        let tex_upload = Upload::UploadTexture(
            1,
            owned::Texture {
                width: 64,
                height: 64,
                dimension: 2,
                format: 0, // RGBA8 (protocol format 0)
                mip_count: 1,
                layers: 1,
                render_target: false,
                filter_mode: 1,
                aniso_level: 1,
                samples: 1,
                data: tex_bytes.clone(),
                ..Default::default()
            },
        );
        assert_eq!(
            UnityRenderer::upload_pending_writes_bytes(&tex_upload),
            tex_bytes.len()
        );

        // Render target and empty texture controls must report 0 staged bytes.
        let rt_upload = Upload::UploadTexture(
            2,
            owned::Texture {
                width: 64,
                height: 64,
                dimension: 2,
                format: 0,
                mip_count: 1,
                layers: 1,
                render_target: true,
                filter_mode: 1,
                aniso_level: 1,
                samples: 1,
                data: Vec::new(),
                ..Default::default()
            },
        );
        assert_eq!(UnityRenderer::upload_pending_writes_bytes(&rt_upload), 0);

        let deform = Upload::UploadMeshDeformed {
            handle: 3,
            positions: vec![crate::protocol::Vector3::default(); 64],
            normals: Vec::new(),
            tangents: Vec::new(),
        };
        assert_eq!(UnityRenderer::upload_pending_writes_bytes(&deform), 0);
    }

    #[test]
    fn gles_idle_pending_writes_flush_commits_burst_and_preserves_texels() {
        let Some((mut renderer, _gpu_lock)) = super::tests::test_renderer() else {
            return;
        };
        // Simulate GLES idle burst draining at a 32 KiB threshold with 3 textures of 16 KiB each
        // (64x64 RGBA8 = 16 KiB): expect 1 threshold flush after 2 textures (32 KiB) and 1
        // remainder flush after the 3rd texture (16 KiB), with exact texel readback parity.
        renderer.gpu.is_gles = true;
        let make_tex = |handle: u64, color: [u8; 4]| {
            let mut data = Vec::with_capacity(64 * 64 * 4);
            for _ in 0..(64 * 64) {
                data.extend_from_slice(&color);
            }
            Upload::UploadTexture(
                handle,
                owned::Texture {
                    width: 64,
                    height: 64,
                    dimension: 2,
                    format: 0, // RGBA8 (protocol format 0)
                    mip_count: 1,
                    layers: 1,
                    render_target: false,
                    filter_mode: 0,
                    wrap_u: 1,
                    wrap_v: 1,
                    wrap_w: 1,
                    aniso_level: 1,
                    samples: 1,
                    data,
                    ..Default::default()
                },
            )
        };
        renderer
            .batch
            .pending_gles_uploads
            .push(make_tex(9001, [10, 20, 30, 255]));
        renderer
            .batch
            .pending_gles_uploads
            .push(make_tex(9002, [40, 80, 120, 255]));
        renderer
            .batch
            .pending_gles_uploads
            .push(make_tex(9003, [200, 150, 50, 255]));
        renderer.batch.pending_gles_upload_bytes = 3 * 64 * 64 * 4;

        let flushes =
            renderer.drain_pending_gles_uploads_in_pin_with_policy(true, true, true, 32 * 1024);
        assert_eq!(
            flushes, 2,
            "3x16 KiB idle uploads at 32 KiB threshold must flush once at 32 KiB and once for the 16 KiB remainder"
        );
        assert!(renderer.batch.pending_gles_uploads.is_empty());

        // Control 1: count-triggered `apply()` drain (`flush_remainder = false`) below the byte
        // threshold must NOT emit a spurious empty submit (e.g., 255 material updates + 1 small
        // 16 KiB texture on a steady-state frame).
        renderer
            .batch
            .pending_gles_uploads
            .push(make_tex(9006, [77, 88, 99, 255]));
        renderer.batch.pending_gles_upload_bytes = 64 * 64 * 4;
        let sub_threshold_flushes =
            renderer.drain_pending_gles_uploads_in_pin_with_policy(true, false, false, 32 * 1024);
        assert_eq!(
            sub_threshold_flushes, 0,
            "sub-threshold drain with flush_remainder=false must not issue a spurious empty submit"
        );

        // Control 2: when `allow_idle_flush` is false (steady-state `execute()` drain), 0 idle
        // flushes occur even above threshold.
        renderer
            .batch
            .pending_gles_uploads
            .push(make_tex(9004, [11, 22, 33, 255]));
        renderer
            .batch
            .pending_gles_uploads
            .push(make_tex(9005, [44, 55, 66, 255]));
        renderer.batch.pending_gles_upload_bytes = 2 * 64 * 64 * 4;
        let no_flushes =
            renderer.drain_pending_gles_uploads_in_pin_with_policy(false, false, false, 32 * 1024);
        assert_eq!(
            no_flushes, 0,
            "steady-state execute() drain must never trigger idle PendingWrites submits"
        );

        // Verify uploaded texels survived the incremental flush + reclaim wait intact via GPU readback.
        let read_opts = crate::protocol::TextureReadOptions::default();
        let px_a = renderer
            .read_texture(9001, 0, 0, [0, 0, 4, 4], read_opts)
            .expect("readback texture 9001");
        let px_c = renderer
            .read_texture(9003, 0, 0, [0, 0, 4, 4], read_opts)
            .expect("readback texture 9003");
        let px_sub = renderer
            .read_texture(9006, 0, 0, [0, 0, 4, 4], read_opts)
            .expect("readback texture 9006");
        assert_eq!(&px_a[..4], &[10, 20, 30, 255]);
        assert_eq!(&px_c[..4], &[200, 150, 50, 255]);
        assert_eq!(&px_sub[..4], &[77, 88, 99, 255]);
    }
}
