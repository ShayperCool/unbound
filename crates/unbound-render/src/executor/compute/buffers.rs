use super::types::{BufferCopyOp, DispatchOp, GpuBuffer};
use super::validate_buffer_size;
use crate::executor::{Op, UnityRenderer};
use crate::protocol::{PropName, commands::buffer, owned::PropertyValue};
use wgpu::util::DeviceExt;

impl UnityRenderer {
    /// A new zeroed buffer (replacing one of the same handle).
    pub(in crate::executor) fn create_buffer(&mut self, handle: u64, size: u64, usage: u32) {
        self.release_buffer(handle);
        let mut flags = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC;
        if usage & buffer::VERTEX != 0 {
            flags |= wgpu::BufferUsages::VERTEX;
        }
        // Any buffer can be read as indices (RenderPrimitivesIndexed's documented example binds a
        // Structured one) or hold indirect arguments when the adapter supports INDIRECT_EXECUTION;
        // the managed side checks what Unity allows.
        flags |= wgpu::BufferUsages::INDEX;
        if self.gpu.indirect_execution {
            flags |= wgpu::BufferUsages::INDIRECT;
        }
        if usage & buffer::CONSTANT != 0 {
            flags |= wgpu::BufferUsages::UNIFORM;
        }
        let max_buffer_size = self.gpu.device.limits().max_buffer_size;
        let Some(size) = validate_buffer_size(size, max_buffer_size) else {
            tracing::warn!(
                "buffer {handle}: requested size {size} bytes exceeds device max_buffer_size ({max_buffer_size}); creation skipped"
            );
            return;
        };
        if usage & buffer::CONSTANT != 0 && usize::try_from(size).is_err() {
            tracing::warn!(
                "constant buffer {handle}: size {size} bytes cannot fit in host memory; creation skipped"
            );
            return;
        }
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("unbound buffer"),
            size,
            usage: flags,
            mapped_at_creation: false,
        });
        let shadow = (usage & buffer::CONSTANT != 0).then(|| vec![0u8; size as usize]);
        let counter = (usage & (buffer::APPEND | buffer::COUNTER) != 0).then(|| {
            self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("unbound buffer counter"),
                size: 4,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        });
        let has_shadow = shadow.is_some();
        self.shaders.compute_bindings.clear_shadow_dirty(handle);
        let prev = self.resources.buffers.insert(
            handle,
            GpuBuffer {
                revision: 0,
                buffer,
                size,
                shadow,
                shadow_dirty_range: None,
                counter,
                counter_used: false,
            },
        );
        let prev_had_shadow = prev.as_ref().is_some_and(|b| b.shadow.is_some());
        if prev_had_shadow {
            self.shader_state.shadow_buffer_count =
                self.shader_state.shadow_buffer_count.saturating_sub(1);
        }
        if has_shadow {
            self.shader_state.shadow_buffer_count += 1;
        }
        if prev_had_shadow || has_shadow {
            self.shader_state.shadow_buffers_revision =
                self.shader_state.shadow_buffers_revision.wrapping_add(1);
        }
        self.refresh_has_global_shadow_buffer();
    }

    /// Sets an Append or Counter buffer's hidden counter in exact stream order using coalesced
    /// staging copies rather than forcing a queue submission.
    pub(in crate::executor) fn set_counter_staged(
        &mut self,
        handle: u64,
        value: u32,
        passes: &mut Vec<Op>,
        open: &mut bool,
    ) {
        let counter = match self
            .resources
            .buffers
            .get(&handle)
            .map(|b| b.counter.clone())
        {
            Some(Some(counter)) => counter,
            Some(None) => {
                self.warn_once(crate::executor::WarnKey::One(crate::executor::WarnKind::NoCounter, handle), || {
                    format!("buffer {handle} has no counter (not an Append or Counter buffer): its counter value is not set")
                });
                return;
            }
            None => {
                self.warn_once(
                    crate::executor::WarnKey::One(crate::executor::WarnKind::UnknownBuffer, handle),
                    || format!("a counter value for unknown buffer {handle}: dropped"),
                );
                return;
            }
        };
        let bytes = value.to_le_bytes();
        let hazard = self.batch.pending_buffer_handles.contains(&handle);
        let staged_bytes = self.batch.pre_stage_uploads.len() + self.batch.staging_uploads.len();
        if !hazard && staged_bytes + bytes.len() <= crate::executor::MAX_STAGING_BATCH_BYTES {
            let copy = crate::executor::StageCopy::append(
                &mut self.batch.pre_stage_uploads,
                &counter,
                0,
                &bytes,
                bytes.len(),
            );
            self.batch.pre_stage_copies.push(copy);
            self.batch.pre_stage_buffer_handles.insert(handle);
            return;
        }
        if !hazard {
            if self.batch.pre_stage_buffer_handles.contains(&handle) {
                self.flush_ops(passes, open);
            }
            self.gpu.queue.write_buffer(&counter, 0, &bytes);
            return;
        }
        if staged_bytes + bytes.len() > crate::executor::MAX_STAGING_BATCH_BYTES {
            self.flush_ops(passes, open);
            let copy = crate::executor::StageCopy::append(
                &mut self.batch.pre_stage_uploads,
                &counter,
                0,
                &bytes,
                bytes.len(),
            );
            self.batch.pre_stage_copies.push(copy);
            self.batch.pre_stage_buffer_handles.insert(handle);
            return;
        }
        let copy = crate::executor::StageCopy::append(
            &mut self.batch.staging_uploads,
            &counter,
            0,
            &bytes,
            bytes.len(),
        );
        passes.push(Op::StageCopy(copy));
        *open = false;
    }

    /// A copy of `size` bytes between buffers, or `None` (logged) when it cannot be made: the
    /// buffers must exist, the ranges fit and offsets be multiples of 4. A partial final word
    /// uses the padding present in both backing allocations.
    pub(in crate::executor) fn plan_buffer_copy(
        &mut self,
        source: u64,
        source_offset: u64,
        destination: u64,
        destination_offset: u64,
        size: u64,
    ) -> Option<BufferCopyOp> {
        let (Some(s), Some(d)) = (
            self.resources.buffers.get(&source),
            self.resources.buffers.get(&destination),
        ) else {
            self.warn_once(crate::executor::WarnKey::Two(crate::executor::WarnKind::CopyBufMissing, source, destination), || {
                format!("a copy between buffers {source} and {destination}, one of which does not exist: skipped")
            });
            return None;
        };
        if source == destination {
            // Unity copies a buffer onto itself as nothing; wgpu refuses the same buffer twice.
            if source_offset != destination_offset {
                self.warn_once(crate::executor::WarnKey::One(crate::executor::WarnKind::CopyBufSelf, source), || {
                    format!("a copy within buffer {source} between different offsets is not supported: skipped")
                });
            }
            return None;
        }
        let Some(copy_size) = size.checked_add(3).map(|n| n & !3) else {
            self.warn_once(
                crate::executor::WarnKey::Two(
                    crate::executor::WarnKind::CopyBufRange,
                    source,
                    destination,
                ),
                || "a buffer copy size exceeds the supported range: skipped".into(),
            );
            return None;
        };
        let fits = source_offset
            .checked_add(copy_size)
            .is_some_and(|e| e <= s.size)
            && destination_offset
                .checked_add(copy_size)
                .is_some_and(|e| e <= d.size);
        if !fits || (source_offset | destination_offset) % 4 != 0 {
            self.warn_once(crate::executor::WarnKey::Two(crate::executor::WarnKind::CopyBufRange, source, destination), || {
                format!("a copy of {size} bytes from buffer {source} at {source_offset} to buffer {destination} at {destination_offset} does not fit or is not 4-byte aligned: skipped")
            });
            return None;
        }
        Some(BufferCopyOp {
            source: s.buffer.clone(),
            source_offset,
            destination: d.buffer.clone(),
            destination_offset,
            size: copy_size,
        })
    }

    /// The copy of an Append or Counter buffer's counter into another buffer at byte `offset`:
    /// a buffer copy, or at an offset that is not a multiple of 4 (which Unity writes too) a
    /// one-thread pass that merges the counter's bytes into the two words it spans.
    pub(in crate::executor) fn plan_counter_copy(
        &mut self,
        source: u64,
        destination: u64,
        offset: u32,
    ) -> Option<Op> {
        let counter = self
            .resources
            .buffers
            .get(&source)
            .map(|b| (b.counter.clone(), b.counter_used));
        let copies_unused = self.gpu.conventions.copies_unused_counters;
        let counter = match counter {
            Some((Some(counter), used)) if used || copies_unused => counter,
            // A counter no dispatch has used yet: nothing is written, as on the Editor's
            // OpenGL Core device (`DeviceConventions::copies_unused_counters`).
            Some((Some(_), _)) => return None,
            _ => {
                self.warn_once(crate::executor::WarnKey::One(crate::executor::WarnKind::NoCounter, source), || {
                    format!("buffer {source} has no counter (not an Append or Counter buffer): its count is not copied")
                });
                return None;
            }
        };
        let Some(d) = self.resources.buffers.get(&destination) else {
            self.warn_once(
                crate::executor::WarnKey::One(
                    crate::executor::WarnKind::UnknownBuffer,
                    destination,
                ),
                || format!("a count copied into unknown buffer {destination}: dropped"),
            );
            return None;
        };
        let destination_buffer = d.buffer.clone();
        let offset = offset as u64;
        if offset + 4 > d.size {
            self.warn_once(crate::executor::WarnKey::One(crate::executor::WarnKind::CopyCountRange, destination), || {
                format!("a count copied into buffer {destination} at byte {offset}, past its end: skipped")
            });
            return None;
        }
        if offset % 4 == 0 {
            return Some(Op::BufferCopy(BufferCopyOp {
                source: counter,
                source_offset: 0,
                destination: destination_buffer,
                destination_offset: offset,
                size: 4,
            }));
        }
        let (pipeline, layout) = self.unaligned_count_pipeline();
        let parameters = self
            .gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("unbound unaligned count"),
                contents: &[offset as u32, 0, 0, 0].map(u32::to_le_bytes).concat(),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let bind_group = self
            .gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("unbound unaligned count"),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: counter.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: destination_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: parameters.as_entire_binding(),
                    },
                ],
            });
        Some(Op::Dispatch(DispatchOp {
            pipeline,
            bind_group,
            groups: [1, 1, 1],
            indirect: None,
            pre_copies: Vec::new(),
        }))
    }

    fn unaligned_count_pipeline(&mut self) -> (wgpu::ComputePipeline, wgpu::BindGroupLayout) {
        if let Some((pipeline, layout)) = &self.shaders.unaligned_count {
            return (pipeline.clone(), layout.clone());
        }
        const SOURCE: &str = r#"
@group(0) @binding(0) var<storage, read> counter: array<u32>;
@group(0) @binding(1) var<storage, read_write> destination: array<u32>;
struct Parameters { offset: u32 }
@group(0) @binding(2) var<uniform> parameters: Parameters;
@compute @workgroup_size(1)
fn main() {
    let value = counter[0];
    let word = parameters.offset / 4u;
    let shift = (parameters.offset % 4u) * 8u;
    let low = (1u << shift) - 1u;
    destination[word] = (destination[word] & low) | (value << shift);
    destination[word + 1u] = (destination[word + 1u] & ~low) | (value >> (32u - shift));
}
"#;
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = self
            .gpu
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("unbound unaligned count"),
                entries: &[
                    storage(0, true),
                    storage(1, false),
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let pipeline_layout =
            self.gpu
                .device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("unbound unaligned count"),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                });
        let _pso_scope = crate::stage_profile::scope_pso();
        let module = self
            .gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("unbound unaligned count"),
                source: wgpu::ShaderSource::Wgsl(SOURCE.into()),
            });
        let pipeline =
            self.gpu
                .device
                .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("unbound unaligned count"),
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: Some("main"),
                    compilation_options: Default::default(),
                    cache: self.gpu.pipeline_cache.as_deref().map(
                        crate::vulkan_pipeline_cache::VulkanPipelineCache::wgpu_cache_for_create,
                    ),
                });
        drop(_pso_scope);
        self.shaders.unaligned_count = Some((pipeline.clone(), layout.clone()));
        (pipeline, layout)
    }

    /// Writes `data` into buffer `handle` at `offset` in exact stream order using coalesced
    /// staging copies rather than forcing a queue submission per write.
    pub(in crate::executor) fn write_buffer_staged(
        &mut self,
        handle: u64,
        offset: u64,
        data: &[u8],
        passes: &mut Vec<Op>,
        open: &mut bool,
    ) {
        let Some(b) = self.resources.buffers.get_mut(&handle) else {
            self.warn_once(
                crate::executor::WarnKey::One(crate::executor::WarnKind::UnknownBuffer, handle),
                || format!("data for unknown buffer {handle}: dropped"),
            );
            return;
        };
        let end = (offset + data.len() as u64).min(b.size);
        if end <= offset {
            return;
        }
        let aligned_offset = (offset / 4) * 4;
        if aligned_offset != offset {
            self.warn_once(crate::executor::WarnKey::One(crate::executor::WarnKind::BufAlign, handle), || {
                "a buffer write at an offset that is not a multiple of 4 bytes is not supported: dropped".into()
            });
            return;
        }
        let raw_len = (end - offset) as usize;
        let padded_len = raw_len.next_multiple_of(4).min((b.size - offset) as usize);
        let mut shadow_updated = false;
        let mut cleared_dirty = false;
        if let Some(shadow) = &mut b.shadow {
            let at = offset as usize;
            shadow[at..at + raw_len].copy_from_slice(&data[..raw_len]);
            if padded_len > raw_len {
                shadow[at + raw_len..at + padded_len].fill(0);
            }
            let write_end = offset.saturating_add(padded_len as u64);
            if let Some((ds, de)) = b.shadow_dirty_range
                && offset <= ds
                && write_end >= de
            {
                b.shadow_dirty_range = None;
                cleared_dirty = true;
            }
            shadow_updated = true;
        }
        b.revision = b.revision.wrapping_add(1);
        let dst = b.buffer.clone();
        if cleared_dirty {
            self.shaders.compute_bindings.clear_shadow_dirty(handle);
        }
        if shadow_updated {
            self.shader_state.shadow_buffers_revision =
                self.shader_state.shadow_buffers_revision.wrapping_add(1);
        }
        let slice = &data[..raw_len];
        let hazard = self.batch.pending_buffer_handles.contains(&handle);
        let staged_bytes = self.batch.pre_stage_uploads.len() + self.batch.staging_uploads.len();
        if padded_len <= crate::executor::MAX_COALESCED_UPLOAD_BYTES {
            if staged_bytes + padded_len > crate::executor::MAX_STAGING_BATCH_BYTES {
                self.flush_ops(passes, open);
                let copy = crate::executor::StageCopy::append(
                    &mut self.batch.pre_stage_uploads,
                    &dst,
                    offset,
                    slice,
                    padded_len,
                );
                self.batch.pre_stage_copies.push(copy);
                self.batch.pre_stage_buffer_handles.insert(handle);
                return;
            }
            if hazard {
                let copy = crate::executor::StageCopy::append(
                    &mut self.batch.staging_uploads,
                    &dst,
                    offset,
                    slice,
                    padded_len,
                );
                passes.push(Op::StageCopy(copy));
                *open = false;
            } else {
                let copy = crate::executor::StageCopy::append(
                    &mut self.batch.pre_stage_uploads,
                    &dst,
                    offset,
                    slice,
                    padded_len,
                );
                self.batch.pre_stage_copies.push(copy);
                self.batch.pre_stage_buffer_handles.insert(handle);
            }
            return;
        } else if hazard || self.batch.pre_stage_buffer_handles.contains(&handle) {
            // Oversized upload (> MAX_COALESCED_UPLOAD_BYTES) with prior in-batch or pre-stage
            // references: flush queued work first so direct `queue.write_buffer` stays strictly
            // ordered after them.
            self.flush_ops(passes, open);
        }
        if padded_len == raw_len {
            self.gpu.queue.write_buffer(&dst, offset, slice);
        } else {
            let mut bytes = Vec::with_capacity(padded_len);
            bytes.extend_from_slice(slice);
            bytes.resize(padded_len, 0);
            self.gpu.queue.write_buffer(&dst, offset, &bytes);
        }
    }

    pub(in crate::executor) fn mark_buffer_shadow_dirty(
        &mut self,
        handle: u64,
        start: u64,
        end: u64,
    ) {
        let Some(b) = self.resources.buffers.get_mut(&handle) else {
            return;
        };
        if b.shadow.is_none() {
            return;
        }
        let s = start.min(b.size);
        let e = end.min(b.size);
        if e <= s {
            return;
        }
        b.shadow_dirty_range = Some(match b.shadow_dirty_range {
            Some((prev_s, prev_e)) => (prev_s.min(s), prev_e.max(e)),
            None => (s, e),
        });
        self.shaders.compute_bindings.mark_shadow_dirty(handle);
    }

    /// Lazily synchronizes only the dirty constant-buffer CPU shadows that `draw` can actually
    /// read (via per-draw properties, material properties, or global buffer bindings).
    pub(in crate::executor) fn sync_dirty_shadow_buffers_for_draw(
        &mut self,
        material: u64,
        draw_properties: &[(PropName, PropertyValue)],
        passes: &mut Vec<Op>,
        open: &mut bool,
    ) {
        let mut to_sync = std::mem::take(&mut self.shaders.compute_bindings.dirty_shadow_scratch);
        to_sync.clear();

        let mut consider = |h: u64| {
            if self.shaders.compute_bindings.is_shadow_dirty(h) && !to_sync.contains(&h) {
                to_sync.push(h);
            }
        };
        for (_, value) in draw_properties {
            if let PropertyValue::Buffer(h) = value {
                consider(*h);
            }
        }
        if let Some(mat) = self.resources.materials.get(&material) {
            for (_, value) in &mat.resolved.material.properties {
                if let PropertyValue::Buffer(h) = value {
                    consider(*h);
                }
            }
        }
        for &h in self.shader_state.global_buffers.values() {
            consider(h);
        }

        if !to_sync.is_empty() {
            self.flush_ops(passes, open);
            for &handle in &to_sync {
                let dirty_range = self
                    .resources
                    .buffers
                    .get(&handle)
                    .and_then(|b| b.shadow_dirty_range.map(|(s, e)| (s, e, b.size)));
                let Some((start, end, buf_size)) = dirty_range else {
                    self.shaders.compute_bindings.clear_shadow_dirty(handle);
                    continue;
                };
                let aligned_start = (start / 4) * 4;
                let aligned_end = end.min(buf_size).next_multiple_of(4).min(buf_size);
                if aligned_end <= aligned_start {
                    if let Some(b) = self.resources.buffers.get_mut(&handle) {
                        b.shadow_dirty_range = None;
                    }
                    self.shaders.compute_bindings.clear_shadow_dirty(handle);
                    continue;
                }
                if let Some(bytes) =
                    self.read_buffer(handle, aligned_start, aligned_end - aligned_start)
                {
                    if let Some(b) = self.resources.buffers.get_mut(&handle) {
                        if let Some(shadow) = b.shadow.as_mut() {
                            let at = aligned_start as usize;
                            if let Some(dst_end) = at.checked_add(bytes.len())
                                && dst_end <= shadow.len()
                            {
                                shadow[at..dst_end].copy_from_slice(&bytes);
                                self.shader_state.shadow_buffers_revision =
                                    self.shader_state.shadow_buffers_revision.wrapping_add(1);
                            }
                        }
                        b.shadow_dirty_range = None;
                    }
                    self.shaders.compute_bindings.clear_shadow_dirty(handle);
                } else {
                    tracing::warn!(
                        "lazy constant buffer shadow sync failed for buffer {handle} (range {aligned_start}..{aligned_end}); skipped"
                    );
                    if let Some(b) = self.resources.buffers.get_mut(&handle) {
                        b.shadow_dirty_range = None;
                    }
                    self.shaders.compute_bindings.clear_shadow_dirty(handle);
                }
            }
        }

        to_sync.clear();
        self.shaders.compute_bindings.dirty_shadow_scratch = to_sync;
    }

    pub(in crate::executor) fn release_buffer(&mut self, handle: u64) {
        self.evict_buffer_groups(handle);
        self.shaders.compute_bindings.clear_shadow_dirty(handle);
        self.batch.indirect_args.cache.retain(|k, _| k.0 != handle);
        if self
            .batch
            .last_indirect_args
            .as_ref()
            .is_some_and(|(h, _, _)| *h == handle)
        {
            self.batch.last_indirect_args = None;
        }
        if let Some(buffer) = self.resources.buffers.remove(&handle) {
            if buffer.shadow.is_some() {
                self.shader_state.shadow_buffer_count =
                    self.shader_state.shadow_buffer_count.saturating_sub(1);
                self.shader_state.shadow_buffers_revision =
                    self.shader_state.shadow_buffers_revision.wrapping_add(1);
                self.refresh_has_global_shadow_buffer();
            }
            self.shaders.compute_bindings.release_buffer(&buffer.buffer);
            if let Some(counter) = buffer.counter {
                self.shaders.compute_bindings.release_buffer(&counter);
            }
        }
    }

    /// A buffer's bytes after everything queued.
    pub fn read_buffer(&mut self, handle: u64, offset: u64, size: u64) -> Option<Vec<u8>> {
        self.flush_deferred();
        let b = self.resources.buffers.get(&handle)?;
        let start = (offset / 4) * 4;
        let end = offset
            .saturating_add(size)
            .min(b.size)
            .next_multiple_of(4)
            .min(b.size);
        if end <= start {
            return Some(Vec::new());
        }
        let source = b.buffer.clone();
        self.read_gpu_data(
            end - start,
            "unbound read buffer",
            |encoder, staging| {
                encoder.copy_buffer_to_buffer(&source, start, staging, 0, end - start)
            },
            |data| {
                let skip = (offset - start) as usize;
                let take = (size as usize).min(data.len().saturating_sub(skip));
                Some(data[skip..skip + take].to_vec())
            },
        )
    }

    /// Enqueues an asynchronous GPU buffer copy in strict command-stream order without blocking.
    pub(in crate::executor) fn enqueue_buffer_readback(
        &mut self,
        id: u64,
        handle: u64,
        offset: u64,
        size: u64,
    ) {
        let Some(b) = self.resources.buffers.get(&handle) else {
            self.resources.readback_hub.finish_immediate(id, None);
            return;
        };
        let start = (offset / 4) * 4;
        let end = offset
            .saturating_add(size)
            .min(b.size)
            .next_multiple_of(4)
            .min(b.size);
        if end <= start {
            self.resources
                .readback_hub
                .finish_immediate(id, Some(Vec::new()));
            return;
        }
        let copy_len = end - start;
        let source = b.buffer.clone();
        let Some(staging) = self
            .resources
            .readback_hub
            .acquire_staging(copy_len, self.frame.frame_number)
        else {
            self.resources.readback_hub.finish_immediate(id, None);
            return;
        };
        self.batch.pending_buffer_handles.insert(handle);
        self.batch.deferred_open = false;
        self.batch.deferred_passes.push(Op::AsyncReadback(Some(
            crate::executor::readback::PendingReadback {
                id,
                copy: crate::executor::readback::PendingCopy::Buffer { source, start },
                staging,
                copy_len,
                decode: crate::executor::readback::ReadbackDecode::Buffer {
                    skip: (offset - start) as usize,
                    size: size as usize,
                },
            },
        )));
        if self.exceeds_pending_budget(&self.batch.deferred_passes) {
            self.flush_deferred();
        }
    }

    /// Marker callbacks track GPU completion without retaining one allocation per fence.
    pub fn graphics_fence(&mut self, insert: bool) -> Result<u64, String> {
        use std::sync::atomic::Ordering;
        if insert {
            let had_pending = self.has_pending_work();
            self.flush_deferred();
            self.gpu.fence_issued += 1;
            let sequence = self.gpu.fence_issued;
            self.signal_graphics_fence(sequence, !had_pending);
            Ok(sequence)
        } else {
            self.gpu
                .device
                .poll(wgpu::PollType::Poll)
                .map_err(|e| e.to_string())?;
            Ok(self.gpu.fence_completed.load(Ordering::Acquire))
        }
    }

    /// A shader's passes under the active pipeline (see [`crate::materials::Resolver::describe`]).
    pub fn shader_passes(&mut self, shader: &str) -> String {
        self.shaders.resolver.describe(shader)
    }
}
