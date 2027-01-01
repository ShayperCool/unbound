use super::formats::{view_dimension, write_uniform};
use super::types::KernelGpu;
use crate::executor::UnityRenderer;
use crate::protocol::owned::PropertyValue;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use unbound_shaders::TextureDim;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Bound {
    Buffer(wgpu::Buffer, u64, Option<std::num::NonZeroU64>),
    View(Option<wgpu::Texture>, wgpu::TextureView),
    Sampler(Option<wgpu::Texture>, crate::executor::SamplerKey),
}

struct UniformSlot {
    buffer: wgpu::Buffer,
    data: Vec<u8>,
}

// Keep recently used resource combinations and repeated-dispatch slots warm. Retirement bounds
// retained GPU objects by recent work, including workloads whose resource order changes each frame.
pub(super) const BINDING_IDLE_FRAMES: u64 = 8;

pub(super) struct ReuseSlots<T> {
    submission: u64,
    next: usize,
    pub(super) slots: BTreeMap<usize, (u64, T)>,
}

impl<T> Default for ReuseSlots<T> {
    fn default() -> Self {
        Self {
            submission: 0,
            next: 0,
            slots: BTreeMap::new(),
        }
    }
}

impl<T> ReuseSlots<T> {
    pub(super) fn claim(
        &mut self,
        submission: u64,
        frame: u64,
        distinct: bool,
        make: impl FnOnce() -> T,
    ) -> &mut T {
        if self.submission != submission {
            self.submission = submission;
            self.next = 0;
        }
        let index = if distinct {
            let index = self.next;
            self.next += 1;
            index
        } else {
            0
        };
        let slot = self.slots.entry(index).or_insert_with(|| (frame, make()));
        slot.0 = frame;
        &mut slot.1
    }

    pub(super) fn retire(&mut self, cutoff: u64) -> bool {
        self.slots.retain(|_, (frame, _)| *frame >= cutoff);
        !self.slots.is_empty()
    }
}

struct DispatchSlot {
    uniforms: Vec<(usize, UniformSlot)>,
    group: wgpu::BindGroup,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct RwScratchKey {
    source: wgpu::Texture,
    mip: u32,
    width: u32,
    height: u32,
    depth_or_layers: u32,
    format: wgpu::TextureFormat,
    dim: TextureDim,
}

/// A resource combination owns its uniform slots, independent of dispatch ordering. Repeated
/// dispatches within one submission need distinct contents; later submissions reuse those slots.
#[derive(Default)]
pub(in crate::executor) struct BindingCache {
    submission: u64,
    frame: u64,
    groups: FxHashMap<
        wgpu::BindGroupLayout,
        hashbrown::HashMap<Vec<(u32, Bound)>, ReuseSlots<DispatchSlot>, rustc_hash::FxBuildHasher>,
    >,
    /// Reusable read-only snapshot textures for emulated `read_write` storage textures, keyed by
    /// source texture and mip geometry so repeated dispatches and frames allocate zero textures.
    pub(super) rw_scratch: FxHashMap<RwScratchKey, (u64, wgpu::Texture, wgpu::TextureView)>,
    /// Cached bind groups for `Op::DepthCopy`, keyed by `(layout, depth_view)` and retired/evicted
    /// alongside compute bindings so per-frame depth copies allocate zero bind groups.
    pub(super) depth_copy_groups: FxHashMap<
        (wgpu::BindGroupLayout, wgpu::TextureView),
        (u64, wgpu::Texture, wgpu::BindGroup),
    >,
    /// Constant-buffer handles whose CPU `shadow` lags behind GPU writes (`CopyBuffer` from a
    /// GPU-only/dirty source, `CopyCounter`, or read-write compute dispatch bindings).
    dirty_shadow_buffers: FxHashSet<u64>,
    /// Reusable scratch buffer for collecting dirty constant-buffer handles referenced by a draw.
    pub(super) dirty_shadow_scratch: Vec<u64>,
    /// Storage identities for bulk view changes and their read-only copies.
    changed_textures: FxHashSet<wgpu::Texture>,
    evicted_scratch: FxHashSet<wgpu::Texture>,
    pub(super) scratch: Vec<(u32, Bound)>,
    pub(in crate::executor) formats: Vec<(usize, &'static str)>,
}

impl BindingCache {
    pub(in crate::executor) fn begin(&mut self) {
        self.submission += 1;
    }

    pub(in crate::executor) fn frame(&mut self, frame: u64) {
        self.frame = frame;
        let cutoff = frame.saturating_sub(BINDING_IDLE_FRAMES - 1);
        self.groups.retain(|_, groups| {
            groups.retain(|_, slots| slots.retire(cutoff));
            !groups.is_empty()
        });
        self.rw_scratch.retain(|_, (last, _, _)| *last >= cutoff);
        self.depth_copy_groups
            .retain(|_, (last, _, _)| *last >= cutoff);
    }

    pub(in crate::executor) fn depth_copy_group(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        depth: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let key = (layout.clone(), depth.clone());
        let frame = self.frame;
        if let Some(entry) = self.depth_copy_groups.get_mut(&key) {
            entry.0 = frame;
            return entry.2.clone();
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("unbound depth copy"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        });
        self.depth_copy_groups
            .insert(key, (frame, depth.texture().clone(), group.clone()));
        group
    }

    #[inline]
    pub(in crate::executor) fn has_dirty_shadow_buffers(&self) -> bool {
        !self.dirty_shadow_buffers.is_empty()
    }

    #[inline]
    pub(in crate::executor) fn is_shadow_dirty(&self, handle: u64) -> bool {
        self.dirty_shadow_buffers.contains(&handle)
    }

    #[inline]
    pub(in crate::executor) fn mark_shadow_dirty(&mut self, handle: u64) {
        self.dirty_shadow_buffers.insert(handle);
    }

    #[inline]
    pub(in crate::executor) fn clear_shadow_dirty(&mut self, handle: u64) {
        self.dirty_shadow_buffers.remove(&handle);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn acquire_rw_scratch(
        &mut self,
        device: &wgpu::Device,
        source: &wgpu::Texture,
        mip: u32,
        width: u32,
        height: u32,
        depth_or_layers: u32,
        format: wgpu::TextureFormat,
        dim: TextureDim,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let key = RwScratchKey {
            source: source.clone(),
            mip,
            width,
            height,
            depth_or_layers,
            format,
            dim,
        };
        let frame = self.frame;
        let entry = self.rw_scratch.entry(key).or_insert_with(|| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("unbound rw storage read copy"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: depth_or_layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: if dim == TextureDim::D3 {
                    wgpu::TextureDimension::D3
                } else {
                    wgpu::TextureDimension::D2
                },
                format,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("unbound rw storage read copy"),
                format: Some(format),
                dimension: Some(view_dimension(dim)),
                usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
                base_mip_level: 0,
                mip_level_count: Some(1),
                base_array_layer: 0,
                array_layer_count: None,
                ..Default::default()
            });
            (frame, texture, view)
        });
        entry.0 = frame;
        (entry.1.clone(), entry.2.clone())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn group(
        &mut self,
        device: &wgpu::Device,
        pre_stage_uploads: &mut Vec<u8>,
        pre_stage_copies: &mut Vec<crate::executor::StageCopy>,
        gpu: &KernelGpu,
        bindings: &[(u32, Bound)],
        properties: &[(crate::protocol::PropName, PropertyValue)],
        globals: &[(crate::protocol::PropName, PropertyValue)],
        globals_index: &crate::protocol::owned::NameIndex,
        reversed_z: bool,
        vulkan_strict_shadow_compare: bool,
    ) -> wgpu::BindGroup {
        let groups = match self.groups.get_mut(&gpu.layout) {
            Some(g) => g,
            None => self.groups.entry(gpu.layout.clone()).or_default(),
        };
        let slots = match groups.get_mut(bindings) {
            Some(slots) => slots,
            None => groups.entry(bindings.to_vec()).or_default(),
        };
        let generated = |binding| !bindings.iter().any(|(index, _)| *index == binding);
        let distinct = gpu
            .kernel
            .blocks
            .iter()
            .any(|block| generated(block.binding));
        let slot = slots.claim(self.submission, self.frame, distinct, || {
            let uniforms: Vec<_> = gpu
                .kernel
                .blocks
                .iter()
                .enumerate()
                .filter(|(_, block)| generated(block.binding))
                .map(|(index, block)| {
                    let size = (block.size.max(16) as usize).next_multiple_of(4);
                    (
                        index,
                        UniformSlot {
                            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                                label: Some("unbound kernel uniforms"),
                                size: size as u64,
                                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                                mapped_at_creation: false,
                            }),
                            data: vec![0; size],
                        },
                    )
                })
                .collect();
            // Samplers and binding groups are created only when a reusable slot is first needed.
            let samplers: Vec<_> = bindings
                .iter()
                .filter_map(|(_, binding)| match binding {
                    Bound::Sampler(_, key) => Some(crate::resources::create_sampler(
                        device,
                        *key,
                        reversed_z,
                        vulkan_strict_shadow_compare,
                    )),
                    _ => None,
                })
                .collect();
            let mut samplers = samplers.iter();
            let mut entries: Vec<_> = bindings
                .iter()
                .map(|(binding, resource)| wgpu::BindGroupEntry {
                    binding: *binding,
                    resource: match resource {
                        Bound::Buffer(buffer, offset, size) => {
                            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer,
                                offset: *offset,
                                size: *size,
                            })
                        }
                        Bound::View(_, view) => wgpu::BindingResource::TextureView(view),
                        Bound::Sampler(_, _) => {
                            wgpu::BindingResource::Sampler(samplers.next().unwrap())
                        }
                    },
                })
                .collect();
            entries.extend(uniforms.iter().map(|(index, slot)| wgpu::BindGroupEntry {
                binding: gpu.kernel.blocks[*index].binding,
                resource: slot.buffer.as_entire_binding(),
            }));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("unbound kernel"),
                layout: &gpu.layout,
                entries: &entries,
            });
            DispatchSlot { uniforms, group }
        });
        for (index, uniform) in &mut slot.uniforms {
            uniform.data.fill(0);
            for (u, &u_name) in gpu.kernel.blocks[*index]
                .uniforms
                .iter()
                .zip(&gpu.block_uniform_names[*index])
            {
                if let Some(v) =
                    UnityRenderer::dispatch_value(properties, globals, globals_index, u_name)
                {
                    write_uniform(u, v, &mut uniform.data);
                }
            }
            let copy = crate::executor::StageCopy::append(
                pre_stage_uploads,
                &uniform.buffer,
                0,
                &uniform.data,
                uniform.data.len(),
            );
            pre_stage_copies.push(copy);
        }
        slot.group.clone()
    }

    pub(in crate::executor) fn release_texture(&mut self, texture: &wgpu::Texture) {
        self.release_matching_textures(|source| source == texture);
    }

    pub(in crate::executor) fn release_textures<'a>(
        &mut self,
        textures: impl Iterator<Item = &'a wgpu::Texture>,
    ) {
        if self.groups.is_empty() && self.rw_scratch.is_empty() && self.depth_copy_groups.is_empty()
        {
            return;
        }
        let mut changed = std::mem::take(&mut self.changed_textures);
        changed.extend(textures.cloned());
        self.release_matching_textures(|source| changed.contains(source));
        changed.clear();
        self.changed_textures = changed;
    }

    fn release_matching_textures(&mut self, changed: impl Fn(&wgpu::Texture) -> bool) {
        self.rw_scratch.retain(|k, (_, scratch, _)| {
            if changed(&k.source) {
                self.evicted_scratch.insert(scratch.clone());
                false
            } else {
                true
            }
        });
        self.depth_copy_groups
            .retain(|_, (_, tex, _)| !changed(tex));
        for groups in self.groups.values_mut() {
            groups.retain(|bindings, _| {
                !bindings.iter().any(|(_, binding)| match binding {
                    Bound::View(Some(source), _) => {
                        changed(source) || self.evicted_scratch.contains(source)
                    }
                    Bound::Sampler(Some(source), _) => changed(source),
                    _ => false,
                })
            });
        }
        self.evicted_scratch.clear();
    }

    pub(in crate::executor) fn release_sampler(&mut self, texture: &wgpu::Texture) {
        for groups in self.groups.values_mut() {
            groups.retain(|bindings, _| !bindings.iter().any(|(_, binding)| matches!(binding, Bound::Sampler(Some(source), _) if source == texture)));
        }
    }

    pub(super) fn release_buffer(&mut self, buffer: &wgpu::Buffer) {
        for groups in self.groups.values_mut() {
            groups.retain(|bindings, _| !bindings.iter().any(|(_, binding)| matches!(binding, Bound::Buffer(source, _, _) if source == buffer)));
        }
    }
}
