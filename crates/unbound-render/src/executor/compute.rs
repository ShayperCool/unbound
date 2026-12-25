//! Buffers and compute dispatches: GraphicsBuffer/ComputeBuffer storage, kernels compiled from
//! their `.compute` files (unbound-shaders), and each dispatch's bindings found by name among its
//! own properties, then the global ones.
use super::{Op, UnityRenderer};
use crate::protocol::{
    PropName,
    commands::{self, buffer},
    owned::PropertyValue,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::{collections::BTreeMap, sync::Arc};
#[cfg(feature = "runtime-shader-compile")]
use unbound_shaders::compute::ComputeProgram;
use unbound_shaders::{
    TextureDim, Uniform,
    compute::{CompiledKernel, ResourceKind},
};
use wgpu::util::DeviceExt;

pub struct GpuBuffer {
    pub buffer: wgpu::Buffer,
    pub size: u64,
    pub revision: u64,
    /// A constant buffer's bytes as written (draws copy them into their uniform blocks; GPU
    /// writes from compute dispatches, `CopyBuffer`, and `CopyCounter` mark `shadow_dirty_range`
    /// and are lazily synchronized before a draw that binds the buffer).
    pub shadow: Option<Vec<u8>>,
    /// Half-open byte range `[start, end)` of `shadow` that was modified on the GPU and needs
    /// synchronization before a subsequent draw binds this constant buffer.
    pub shadow_dirty_range: Option<(u64, u64)>,
    /// The hidden counter of an Append or Counter buffer: one `u32`, bound where a kernel's
    /// `<name>@count` block (glslang's counter of `<name>`) is.
    pub counter: Option<wgpu::Buffer>,
    /// A dispatch has bound the counter: until then CopyCount writes nothing on the devices
    /// whose Editor does so (`DeviceConventions::copies_unused_counters`: all but Metal), while
    /// SetCounterValue still sets where the first dispatch starts.
    pub counter_used: bool,
}

/// Validates and 4-byte-aligns a requested buffer byte length against the device's
/// `max_buffer_size` limit, returning `None` on overflow or when the aligned size exceeds the
/// device limit.
pub(crate) fn validate_buffer_size(requested: u64, max_buffer_size: u64) -> Option<u64> {
    let aligned = requested.max(4).checked_next_multiple_of(4)?;
    (aligned <= max_buffer_size).then_some(aligned)
}

/// A pre-dispatch texture copy populating a synthetic read-only snapshot texture for a compute
/// kernel whose `read_write` storage texture format lacks native `STORAGE_READ_WRITE` support on
/// the active device (e.g. Metal `MTLReadWriteTextureTier::TierNone` on iOS Simulator).
pub(super) struct RwReadCopyOp {
    pub(super) source: wgpu::Texture,
    pub(super) source_mip: u32,
    pub(super) destination: wgpu::Texture,
    pub(super) extent: wgpu::Extent3d,
}

pub struct DispatchOp {
    pub(super) pipeline: wgpu::ComputePipeline,
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) groups: [u32; 3],
    /// Group counts read on the GPU: the arguments buffer and a byte offset.
    pub(super) indirect: Option<(wgpu::Buffer, u64)>,
    /// Pre-dispatch snapshot copies for emulated `read_write` storage textures (empty on devices
    /// with native `STORAGE_READ_WRITE` support).
    pub(super) pre_copies: Vec<RwReadCopyOp>,
}

/// A copy between buffers (or from a buffer's counter), encoded in order with the passes.
pub struct BufferCopyOp {
    source: wgpu::Buffer,
    source_offset: u64,
    destination: wgpu::Buffer,
    destination_offset: u64,
    size: u64,
}

/// The suffix of the int property holding the byte offset a constant buffer bound by a cbuffer's
/// name is read from (`ComputeShader.SetConstantBuffer`).
const CONSTANT_OFFSET_SUFFIX: &str = "@offset";

/// The suffix glslang gives the block holding a buffer's hidden counter.
pub(super) const COUNTER_SUFFIX: &str = "@count";

/// Metadata for a `read_write` storage texture rewritten into a `write`-only storage binding plus
/// a synthetic read-only sampled texture binding fed by a pre-dispatch GPU copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EmulatedRwBinding {
    /// Index into `CompiledKernel::resources` of the original storage texture resource.
    pub resource_index: usize,
    /// Original binding index (now `StorageTextureAccess::WriteOnly`).
    pub write_binding: u32,
    /// Newly allocated binding index (`BindingType::Texture`, non-filterable).
    pub read_binding: u32,
    pub dim: TextureDim,
    pub format: wgpu::TextureFormat,
}

pub struct KernelGpu {
    kernel: Arc<CompiledKernel>,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    emulated_rw: Vec<EmulatedRwBinding>,
    /// Per-resource flag: true when a `ResourceKind::Texture` slot's bind group layout expects
    /// `TextureSampleType::Float { filterable: true }`.
    filterable_textures: Vec<bool>,
    /// Per-resource flag: true when a `ResourceKind::Sampler` slot's bind group layout uses
    /// `SamplerBindingType::NonFiltering` (either integer-unfiltered or gather/point-only).
    non_filtering_samplers: Vec<bool>,
    sampler_defaults: Vec<Option<super::SamplerKey>>,
    /// Pre-interned names for each block and its uniforms (`blocks[i].name` and `uniforms[j].name`).
    block_names: Vec<PropName>,
    block_uniform_names: Vec<Vec<PropName>>,
    /// Pre-interned `(<block>@offset, <block>@size)` names for each block.
    constant_names: Vec<(PropName, PropName)>,
    /// Pre-interned names for `kernel.resources[i].name`.
    resource_names: Vec<PropName>,
    /// Pre-interned counter owner name when `resources[i].name` ends with `@count`.
    counter_owner_names: Vec<Option<PropName>>,
    /// Pre-interned `(texture, _<texture>)` names when `resources[i].kind` is a texture sampler.
    sampler_texture_names: Vec<Option<(PropName, PropName)>>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Bound {
    Buffer(wgpu::Buffer, u64, Option<std::num::NonZeroU64>),
    View(Option<wgpu::Texture>, wgpu::TextureView),
    Sampler(Option<wgpu::Texture>, super::SamplerKey),
}

struct UniformSlot {
    buffer: wgpu::Buffer,
    data: Vec<u8>,
}

// Keep recently used resource combinations and repeated-dispatch slots warm. Retirement bounds
// retained GPU objects by recent work, including workloads whose resource order changes each frame.
const BINDING_IDLE_FRAMES: u64 = 8;

struct ReuseSlots<T> {
    submission: u64,
    next: usize,
    slots: BTreeMap<usize, (u64, T)>,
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
    fn claim(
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

    fn retire(&mut self, cutoff: u64) -> bool {
        self.slots.retain(|_, (frame, _)| *frame >= cutoff);
        !self.slots.is_empty()
    }
}

struct DispatchSlot {
    uniforms: Vec<(usize, UniformSlot)>,
    group: wgpu::BindGroup,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct RwScratchKey {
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
pub(super) struct BindingCache {
    submission: u64,
    frame: u64,
    groups: FxHashMap<
        wgpu::BindGroupLayout,
        hashbrown::HashMap<Vec<(u32, Bound)>, ReuseSlots<DispatchSlot>, rustc_hash::FxBuildHasher>,
    >,
    /// Reusable read-only snapshot textures for emulated `read_write` storage textures, keyed by
    /// source texture and mip geometry so repeated dispatches and frames allocate zero textures.
    rw_scratch: FxHashMap<RwScratchKey, (u64, wgpu::Texture, wgpu::TextureView)>,
    /// Cached bind groups for `Op::DepthCopy`, keyed by `(layout, depth_view)` and retired/evicted
    /// alongside compute bindings so per-frame depth copies allocate zero bind groups.
    depth_copy_groups: FxHashMap<
        (wgpu::BindGroupLayout, wgpu::TextureView),
        (u64, wgpu::Texture, wgpu::BindGroup),
    >,
    /// Constant-buffer handles whose CPU `shadow` lags behind GPU writes (`CopyBuffer` from a
    /// GPU-only/dirty source, `CopyCounter`, or read-write compute dispatch bindings).
    dirty_shadow_buffers: FxHashSet<u64>,
    /// Reusable scratch buffer for collecting dirty constant-buffer handles referenced by a draw.
    dirty_shadow_scratch: Vec<u64>,
    scratch: Vec<(u32, Bound)>,
    pub(super) formats: Vec<(usize, &'static str)>,
}

impl BindingCache {
    pub(super) fn begin(&mut self) {
        self.submission += 1;
    }

    pub(super) fn frame(&mut self, frame: u64) {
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

    pub(super) fn depth_copy_group(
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
    pub(super) fn has_dirty_shadow_buffers(&self) -> bool {
        !self.dirty_shadow_buffers.is_empty()
    }

    #[inline]
    pub(super) fn is_shadow_dirty(&self, handle: u64) -> bool {
        self.dirty_shadow_buffers.contains(&handle)
    }

    #[inline]
    pub(super) fn mark_shadow_dirty(&mut self, handle: u64) {
        self.dirty_shadow_buffers.insert(handle);
    }

    #[inline]
    pub(super) fn clear_shadow_dirty(&mut self, handle: u64) {
        self.dirty_shadow_buffers.remove(&handle);
    }

    #[allow(clippy::too_many_arguments)]
    fn acquire_rw_scratch(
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
    fn group(
        &mut self,
        device: &wgpu::Device,
        pre_stage_uploads: &mut Vec<u8>,
        pre_stage_copies: &mut Vec<super::StageCopy>,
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
                    Bound::Sampler(_, key) => Some(super::super::resources::create_sampler(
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
            let copy = super::StageCopy::append(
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

    pub(super) fn release_texture(&mut self, texture: &wgpu::Texture) {
        let mut evicted_scratch: Vec<wgpu::Texture> = Vec::new();
        self.rw_scratch.retain(|k, (_, scratch, _)| {
            if &k.source == texture {
                evicted_scratch.push(scratch.clone());
                false
            } else {
                true
            }
        });
        self.depth_copy_groups
            .retain(|_, (_, tex, _)| tex != texture);
        for groups in self.groups.values_mut() {
            groups.retain(|bindings, _| {
                !bindings.iter().any(|(_, binding)| match binding {
                    Bound::View(Some(source), _) => {
                        source == texture || evicted_scratch.iter().any(|s| s == source)
                    }
                    Bound::Sampler(Some(source), _) => source == texture,
                    _ => false,
                })
            });
        }
    }

    pub(super) fn release_sampler(&mut self, texture: &wgpu::Texture) {
        for groups in self.groups.values_mut() {
            groups.retain(|bindings, _| !bindings.iter().any(|(_, binding)| matches!(binding, Bound::Sampler(Some(source), _) if source == texture)));
        }
    }

    fn release_buffer(&mut self, buffer: &wgpu::Buffer) {
        for groups in self.groups.values_mut() {
            groups.retain(|bindings, _| !bindings.iter().any(|(_, binding)| matches!(binding, Bound::Buffer(source, _, _) if source == buffer)));
        }
    }
}

#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) struct KernelKey {
    pub(super) file: String,
    pub(super) kernel: String,
    pub(super) keywords: Vec<String>,
    pub(super) formats: Vec<(String, String)>,
}

pub(super) struct KernelLookup<'a> {
    pub(super) file: &'a str,
    pub(super) kernel: &'a str,
    pub(super) keywords: &'a [crate::protocol::PropName],
    pub(super) formats: &'a [(usize, &'static str)],
    pub(super) properties: &'a [(crate::protocol::PropName, PropertyValue)],
}

impl std::hash::Hash for KernelLookup<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.file.hash(state);
        self.kernel.hash(state);
        self.keywords.len().hash(state);
        for kw in self.keywords {
            kw.as_str().hash(state);
        }
        self.formats.len().hash(state);
        for (index, format) in self.formats {
            (self.properties[*index].0.as_str(), *format).hash(state);
        }
    }
}

impl hashbrown::Equivalent<KernelKey> for KernelLookup<'_> {
    fn equivalent(&self, key: &KernelKey) -> bool {
        key.file == self.file
            && key.kernel == self.kernel
            && key.keywords.len() == self.keywords.len()
            && key
                .keywords
                .iter()
                .zip(self.keywords)
                .all(|(a, b)| a.as_str() == b.as_str())
            && key.formats.len() == self.formats.len()
            && key
                .formats
                .iter()
                .zip(self.formats)
                .all(|((name, format), (index, expected))| {
                    name.as_str() == self.properties[*index].0.as_str() && format == expected
                })
    }
}

/// Compiled kernels by source, selected keywords and actual writable texture formats.
pub(super) type KernelCache = hashbrown::HashMap<KernelKey, Result<Arc<KernelGpu>, String>>;

/// naga's name of a texture format a kernel writes (its RW textures are compiled in it).
pub(crate) fn storage_format_name(format: wgpu::TextureFormat) -> Option<&'static str> {
    use wgpu::TextureFormat as F;
    Some(match format.remove_srgb_suffix() {
        F::R8Unorm => "R8Unorm",
        F::Rg8Unorm => "Rg8Unorm",
        F::R16Unorm => "R16Unorm",
        F::R16Float => "R16Float",
        F::R32Float => "R32Float",
        F::R32Uint => "R32Uint",
        F::R32Sint => "R32Sint",
        F::Rg16Unorm => "Rg16Unorm",
        F::Rg16Float => "Rg16Float",
        F::Rg32Float => "Rg32Float",
        F::Rgba8Unorm => "Rgba8Unorm",
        F::R8Snorm => "R8Snorm",
        F::Rg8Snorm => "Rg8Snorm",
        F::Rgba8Snorm => "Rgba8Snorm",
        F::R16Snorm => "R16Snorm",
        F::Rg16Snorm => "Rg16Snorm",
        F::Rgba16Snorm => "Rgba16Snorm",
        F::Rgb10a2Uint => "Rgb10a2Uint",
        F::Rgba16Unorm => "Rgba16Unorm",
        F::Rgba16Float => "Rgba16Float",
        F::Rgba32Float => "Rgba32Float",
        F::Rgb10a2Unorm => "Rgb10a2Unorm",
        F::Rg11b10Ufloat => "Rg11b10Ufloat",
        F::Rgba32Uint => "Rgba32Uint",
        F::Rgba32Sint => "Rgba32Sint",
        F::R8Uint => "R8Uint",
        F::R8Sint => "R8Sint",
        F::R16Uint => "R16Uint",
        F::R16Sint => "R16Sint",
        F::Rg8Uint => "Rg8Uint",
        F::Rg8Sint => "Rg8Sint",
        F::Rg16Uint => "Rg16Uint",
        F::Rg16Sint => "Rg16Sint",
        F::Rg32Uint => "Rg32Uint",
        F::Rg32Sint => "Rg32Sint",
        F::Rgba8Uint => "Rgba8Uint",
        F::Rgba8Sint => "Rgba8Sint",
        F::Rgba16Uint => "Rgba16Uint",
        F::Rgba16Sint => "Rgba16Sint",
        _ => return None,
    })
}

pub(crate) fn wgsl_storage_format_keyword(name: &str) -> Option<&'static str> {
    Some(match name {
        "R8Unorm" => "r8unorm",
        "Rg8Unorm" => "rg8unorm",
        "R16Unorm" => "r16unorm",
        "R16Float" => "r16float",
        "R32Float" => "r32float",
        "R32Uint" => "r32uint",
        "R32Sint" => "r32sint",
        "Rg16Unorm" => "rg16unorm",
        "Rg16Float" => "rg16float",
        "Rg32Float" => "rg32float",
        "Rgba8Unorm" => "rgba8unorm",
        "R8Snorm" => "r8snorm",
        "Rg8Snorm" => "rg8snorm",
        "Rgba8Snorm" => "rgba8snorm",
        "R16Snorm" => "r16snorm",
        "Rg16Snorm" => "rg16snorm",
        "Rgba16Snorm" => "rgba16snorm",
        "Rgb10a2Uint" => "rgb10a2uint",
        "Rgba16Unorm" => "rgba16unorm",
        "Rgba16Float" => "rgba16float",
        "Rgba32Float" => "rgba32float",
        "Rgb10a2Unorm" => "rgb10a2unorm",
        "Rg11b10Ufloat" => "rg11b10ufloat",
        "Rgba32Uint" => "rgba32uint",
        "Rgba32Sint" => "rgba32sint",
        "R8Uint" => "r8uint",
        "R8Sint" => "r8sint",
        "R16Uint" => "r16uint",
        "R16Sint" => "r16sint",
        "Rg8Uint" => "rg8uint",
        "Rg8Sint" => "rg8sint",
        "Rg16Uint" => "rg16uint",
        "Rg16Sint" => "rg16sint",
        "Rg32Uint" => "rg32uint",
        "Rg32Sint" => "rg32sint",
        "Rgba8Uint" => "rgba8uint",
        "Rgba8Sint" => "rgba8sint",
        "Rgba16Uint" => "rgba16uint",
        "Rgba16Sint" => "rgba16sint",
        _ => return None,
    })
}

/// Specializes storage texture formats in a precompiled WGSL compute kernel to match the actual
/// bound `RenderTexture` formats on this dispatch without requiring a runtime HLSL recompile.
fn specialize_precompiled_kernel_formats(
    kernel: Arc<CompiledKernel>,
    formats: &[(String, String)],
) -> Arc<CompiledKernel> {
    if formats.is_empty() {
        return kernel;
    }
    let needs_change = kernel.resources.iter().any(|r| {
        matches!(&r.kind, ResourceKind::StorageTexture { format, .. }
            if formats.iter().any(|(n, f)| n == &r.name && f != format))
    });
    if !needs_change {
        return kernel;
    }

    let mut cloned = (*kernel).clone();
    for r in &mut cloned.resources {
        let ResourceKind::StorageTexture { format, .. } = &mut r.kind else {
            continue;
        };
        let Some((_, target_fmt)) = formats.iter().find(|(n, _)| n == &r.name) else {
            continue;
        };
        if target_fmt == format {
            continue;
        }
        let (Some(old_kw), Some(new_kw)) = (
            wgsl_storage_format_keyword(format),
            wgsl_storage_format_keyword(target_fmt),
        ) else {
            continue;
        };
        let binding_tag = format!("@binding({})", r.binding);
        let Some(tag_pos) = cloned.wgsl.find(&binding_tag) else {
            continue;
        };
        let rest = &cloned.wgsl[tag_pos..];
        let Some(semi_rel) = rest.find(';') else {
            continue;
        };
        let decl = &rest[..semi_rel];
        let Some(ts_rel) = decl.find("texture_storage_") else {
            continue;
        };
        let old_token = format!("<{old_kw},");
        let new_token = format!("<{new_kw},");
        if let Some(tok_rel) = decl[ts_rel..].find(&old_token) {
            let abs_start = tag_pos + ts_rel + tok_rel;
            let abs_end = abs_start + old_token.len();
            cloned.wgsl.replace_range(abs_start..abs_end, &new_token);
            *format = target_fmt.clone();
        }
    }
    Arc::new(cloned)
}

pub(crate) fn wgpu_storage_format(name: &str) -> wgpu::TextureFormat {
    use wgpu::TextureFormat as F;
    match name {
        "R8Unorm" => F::R8Unorm,
        "Rg8Unorm" => F::Rg8Unorm,
        "R16Unorm" => F::R16Unorm,
        "R16Float" => F::R16Float,
        "R32Float" => F::R32Float,
        "R32Uint" => F::R32Uint,
        "R32Sint" => F::R32Sint,
        "Rg16Unorm" => F::Rg16Unorm,
        "Rg16Float" => F::Rg16Float,
        "Rg32Float" => F::Rg32Float,
        "R8Snorm" => F::R8Snorm,
        "Rg8Snorm" => F::Rg8Snorm,
        "Rgba8Snorm" => F::Rgba8Snorm,
        "R16Snorm" => F::R16Snorm,
        "Rg16Snorm" => F::Rg16Snorm,
        "Rgba16Snorm" => F::Rgba16Snorm,
        "Rgb10a2Uint" => F::Rgb10a2Uint,
        "Rgba16Unorm" => F::Rgba16Unorm,
        "Rgba16Float" => F::Rgba16Float,
        "Rgba32Float" => F::Rgba32Float,
        "Rgba32Uint" => F::Rgba32Uint,
        "Rgba32Sint" => F::Rgba32Sint,
        "Rgb10a2Unorm" => F::Rgb10a2Unorm,
        "Rg11b10Ufloat" => F::Rg11b10Ufloat,
        "R8Uint" => F::R8Uint,
        "R8Sint" => F::R8Sint,
        "R16Uint" => F::R16Uint,
        "R16Sint" => F::R16Sint,
        "Rg8Uint" => F::Rg8Uint,
        "Rg8Sint" => F::Rg8Sint,
        "Rg16Uint" => F::Rg16Uint,
        "Rg16Sint" => F::Rg16Sint,
        "Rg32Uint" => F::Rg32Uint,
        "Rg32Sint" => F::Rg32Sint,
        "Rgba8Uint" => F::Rgba8Uint,
        "Rgba8Sint" => F::Rgba8Sint,
        "Rgba16Uint" => F::Rgba16Uint,
        "Rgba16Sint" => F::Rgba16Sint,
        _ => F::Rgba8Unorm,
    }
}

fn view_dimension(dim: TextureDim) -> wgpu::TextureViewDimension {
    super::super::compiled::view_dimension(dim)
}

/// Writes a uniform's value (floats as Unity stores them: matrices column-major) at its offset,
/// converted to its scalar type; arrays element by element at their stride.
fn write_uniform(u: &Uniform, value: &PropertyValue, out: &mut [u8]) {
    let mut put = |at: usize, v: f32, exact: Option<i32>| {
        if at + 4 > out.len() {
            return;
        }
        let bytes = match u.scalar {
            unbound_shaders::Scalar::Float => v.to_le_bytes(),
            unbound_shaders::Scalar::Int => exact.unwrap_or(v as i32).to_le_bytes(),
            unbound_shaders::Scalar::Uint => {
                (exact.map_or(v as i64, i64::from) as u32).to_le_bytes()
            }
        };
        out[at..at + 4].copy_from_slice(&bytes);
    };
    let (rows, columns) = (u.rows.max(1) as usize, u.columns.max(1) as usize);
    let element = |data: &[f32], base: usize, put: &mut dyn FnMut(usize, f32, Option<i32>)| {
        if columns > 1 {
            for c in 0..columns {
                for r in 0..rows {
                    if let Some(v) = data.get(c * 4 + r) {
                        put(base + c * 16 + r * 4, *v, None);
                    }
                }
            }
        } else {
            for r in 0..rows {
                if let Some(v) = data.get(r) {
                    put(base + r * 4, *v, None);
                }
            }
        }
    };
    let offset = u.offset as usize;
    match value {
        PropertyValue::Int(i) => put(offset, *i as f32, Some(*i)),
        PropertyValue::Float(f) => put(offset, *f, None),
        PropertyValue::Vector(v) => element(v, offset, &mut put),
        PropertyValue::Matrix(m) => element(m, offset, &mut put),
        // SetFloats/SetInts: consecutive values from the uniform's offset, as Unity copies them
        // into the constant buffer (array elements are 16 bytes apart there).
        PropertyValue::Array {
            components: 0,
            data,
        } => {
            for (i, v) in data.iter().enumerate() {
                put(offset + i * 4, *v, None);
            }
        }
        PropertyValue::Array { components, data } => {
            let n = (*components).max(1) as usize;
            let count = (u.count.max(1) as usize).min(data.len() / n);
            let stride = if u.count > 1 { u.stride as usize } else { 0 };
            for i in 0..count {
                element(&data[i * n..(i + 1) * n], offset + i * stride, &mut put);
            }
        }
        _ => {}
    }
}

impl UnityRenderer {
    /// A new zeroed buffer (replacing one of the same handle).
    pub(super) fn create_buffer(&mut self, handle: u64, size: u64, usage: u32) {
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
    pub(super) fn set_counter_staged(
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
                self.warn_once(super::WarnKey::One(super::WarnKind::NoCounter, handle), || {
                    format!("buffer {handle} has no counter (not an Append or Counter buffer): its counter value is not set")
                });
                return;
            }
            None => {
                self.warn_once(
                    super::WarnKey::One(super::WarnKind::UnknownBuffer, handle),
                    || format!("a counter value for unknown buffer {handle}: dropped"),
                );
                return;
            }
        };
        let bytes = value.to_le_bytes();
        let hazard = self.batch.pending_buffer_handles.contains(&handle);
        let staged_bytes = self.batch.pre_stage_uploads.len() + self.batch.staging_uploads.len();
        if !hazard && staged_bytes + bytes.len() <= super::MAX_STAGING_BATCH_BYTES {
            let copy = super::StageCopy::append(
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
        if staged_bytes + bytes.len() > super::MAX_STAGING_BATCH_BYTES {
            self.flush_ops(passes, open);
            let copy = super::StageCopy::append(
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
        let copy = super::StageCopy::append(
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
    pub(super) fn plan_buffer_copy(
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
            self.warn_once(super::WarnKey::Two(super::WarnKind::CopyBufMissing, source, destination), || {
                format!("a copy between buffers {source} and {destination}, one of which does not exist: skipped")
            });
            return None;
        };
        if source == destination {
            // Unity copies a buffer onto itself as nothing; wgpu refuses the same buffer twice.
            if source_offset != destination_offset {
                self.warn_once(super::WarnKey::One(super::WarnKind::CopyBufSelf, source), || {
                    format!("a copy within buffer {source} between different offsets is not supported: skipped")
                });
            }
            return None;
        }
        let Some(copy_size) = size.checked_add(3).map(|n| n & !3) else {
            self.warn_once(
                super::WarnKey::Two(super::WarnKind::CopyBufRange, source, destination),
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
            self.warn_once(super::WarnKey::Two(super::WarnKind::CopyBufRange, source, destination), || {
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
    pub(super) fn plan_counter_copy(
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
                self.warn_once(super::WarnKey::One(super::WarnKind::NoCounter, source), || {
                    format!("buffer {source} has no counter (not an Append or Counter buffer): its count is not copied")
                });
                return None;
            }
        };
        let Some(d) = self.resources.buffers.get(&destination) else {
            self.warn_once(
                super::WarnKey::One(super::WarnKind::UnknownBuffer, destination),
                || format!("a count copied into unknown buffer {destination}: dropped"),
            );
            return None;
        };
        let destination_buffer = d.buffer.clone();
        let offset = offset as u64;
        if offset + 4 > d.size {
            self.warn_once(super::WarnKey::One(super::WarnKind::CopyCountRange, destination), || {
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
    pub(super) fn write_buffer_staged(
        &mut self,
        handle: u64,
        offset: u64,
        data: &[u8],
        passes: &mut Vec<Op>,
        open: &mut bool,
    ) {
        let Some(b) = self.resources.buffers.get_mut(&handle) else {
            self.warn_once(
                super::WarnKey::One(super::WarnKind::UnknownBuffer, handle),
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
            self.warn_once(super::WarnKey::One(super::WarnKind::BufAlign, handle), || {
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
        if padded_len <= super::MAX_COALESCED_UPLOAD_BYTES {
            if staged_bytes + padded_len > super::MAX_STAGING_BATCH_BYTES {
                self.flush_ops(passes, open);
                let copy = super::StageCopy::append(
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
                let copy = super::StageCopy::append(
                    &mut self.batch.staging_uploads,
                    &dst,
                    offset,
                    slice,
                    padded_len,
                );
                passes.push(Op::StageCopy(copy));
                *open = false;
            } else {
                let copy = super::StageCopy::append(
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

    pub(super) fn mark_buffer_shadow_dirty(&mut self, handle: u64, start: u64, end: u64) {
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
    pub(super) fn sync_dirty_shadow_buffers_for_draw(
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

    pub(super) fn release_buffer(&mut self, handle: u64) {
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
    pub(super) fn enqueue_buffer_readback(&mut self, id: u64, handle: u64, offset: u64, size: u64) {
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
            super::readback::PendingReadback {
                id,
                copy: super::readback::PendingCopy::Buffer { source, start },
                staging,
                copy_len,
                decode: super::readback::ReadbackDecode::Buffer {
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

    /// A kernel's thread group size.
    pub fn kernel_threads(
        &mut self,
        file: &str,
        kernel: &str,
        keywords: &[String],
    ) -> Result<[u32; 3], String> {
        let interned: Vec<crate::protocol::PropName> = keywords
            .iter()
            .map(|k| crate::protocol::PropName::intern(k))
            .collect();
        Ok(self
            .kernel(file, kernel, &interned, &[], &[])?
            .kernel
            .workgroup_size)
    }

    fn kernel(
        &mut self,
        file: &str,
        kernel: &str,
        keywords: &[crate::protocol::PropName],
        formats: &[(usize, &'static str)],
        properties: &[(crate::protocol::PropName, PropertyValue)],
    ) -> Result<Arc<KernelGpu>, String> {
        let lookup = KernelLookup {
            file,
            kernel,
            keywords,
            formats,
            properties,
        };
        if let Some(found) = self.shaders.kernels.get(&lookup) {
            return found.clone();
        }
        let owned_keywords: Vec<String> = keywords.iter().map(|k| k.as_str().to_string()).collect();
        let key = KernelKey {
            file: file.into(),
            kernel: kernel.into(),
            keywords: owned_keywords,
            formats: formats
                .iter()
                .map(|(index, format)| {
                    (properties[*index].0.as_str().to_string(), (*format).into())
                })
                .collect(),
        };
        let built = self.build_kernel(file, kernel, &key.keywords, &key.formats);
        if let Err(e) = &built {
            tracing::error!("compute kernel `{kernel}` of {file} cannot run: {e}");
        }
        self.shaders.kernels.insert(key, built.clone());
        built
    }

    fn build_kernel(
        &mut self,
        file: &str,
        kernel: &str,
        keywords: &[String],
        formats: &[(String, String)],
    ) -> Result<Arc<KernelGpu>, String> {
        let compiled = if let Some(bundle) = self.shaders.compiled.precompiled()
            && let Some(hit) = lookup_precompiled_compute_kernel(bundle, file, kernel, keywords)
        {
            specialize_precompiled_kernel_formats(hit, formats)
        } else {
            #[cfg(feature = "runtime-shader-compile")]
            {
                let source =
                    std::fs::read_to_string(file).map_err(|e| format!("reading {file}: {e}"))?;
                let program = ComputeProgram {
                    file: file.into(),
                    source,
                };
                let compiler = self
                    .shaders
                    .compiled
                    .compiler()
                    .ok_or("shaders cannot be compiled on this machine")?;
                compiler
                    .compile_kernel(&program, kernel, keywords, formats)
                    .map_err(|e| format!("{e:#}"))?
            }
            #[cfg(not(feature = "runtime-shader-compile"))]
            {
                let _ = formats;
                return Err(format!(
                    "precompiled compute kernel `{file}`::{kernel} not found in bundle"
                ));
            }
        };
        build_kernel_gpu(
            &self.gpu.device,
            self.gpu.storage_caps,
            self.gpu.pipeline_cache.as_deref(),
            file,
            kernel,
            compiled,
        )
    }

    /// A property of a dispatch: its own, else the global one (via O(1) `globals_index`).
    #[inline]
    fn dispatch_value<'a>(
        properties: &'a [(PropName, PropertyValue)],
        globals: &'a [(PropName, PropertyValue)],
        globals_index: &crate::protocol::owned::NameIndex,
        name: PropName,
    ) -> Option<&'a PropertyValue> {
        if let Some((_, v)) = properties.iter().find(|(n, _)| *n == name) {
            return Some(v);
        }
        globals_index.find(globals, name)
    }

    /// The pipeline and bindings of a dispatch, or `None` (logged) when it cannot run.
    pub(super) fn plan_dispatch(
        &mut self,
        d: &commands::Dispatch,
        keywords: &[crate::protocol::PropName],
        properties: &[(crate::protocol::PropName, PropertyValue)],
    ) -> Option<Op> {
        if self.shader_state.globals_index_revision != self.shader_state.globals_revision {
            self.shader_state
                .globals_index
                .refresh(&self.shader_state.globals);
            self.shader_state.globals_index_revision = self.shader_state.globals_revision;
        }
        // RW textures compile in the formats of the textures bound to them.
        let mut formats = std::mem::take(&mut self.shaders.compute_bindings.formats);
        collect_dispatch_formats(&self.resources.textures, properties, &mut formats);
        let gpu = self.kernel(
            d.file.as_str(),
            d.kernel.as_str(),
            keywords,
            &formats,
            properties,
        );
        self.shaders.compute_bindings.formats = formats;
        let gpu = gpu.ok()?;
        let space = self.targets.color_space;
        let mut bound = std::mem::take(&mut self.shaders.compute_bindings.scratch);
        bound.clear();
        let mut pre_copies: Vec<RwReadCopyOp> = Vec::new();
        let mut written_shadow_buffers: Vec<(u64, u64)> = Vec::new();
        let result = (|| {
            for ((block, &block_name), &(offset_name, size_name)) in gpu
                .kernel
                .blocks
                .iter()
                .zip(&gpu.block_names)
                .zip(&gpu.constant_names)
            {
                // Bind the original GPU buffer so earlier GPU writes remain ordered and visible.
                if let Some(PropertyValue::Buffer(handle)) = Self::dispatch_value(
                    properties,
                    &self.shader_state.globals,
                    &self.shader_state.globals_index,
                    block_name,
                ) {
                    let integer = |name: PropName| match Self::dispatch_value(
                        properties,
                        &self.shader_state.globals,
                        &self.shader_state.globals_index,
                        name,
                    ) {
                        Some(PropertyValue::Int(value)) => (*value).max(0) as u64,
                        _ => 0,
                    };
                    let offset = integer(offset_name);
                    let size = integer(size_name);
                    let valid = self.resources.buffers.get(handle).filter(|b| {
                        b.buffer.usage().contains(wgpu::BufferUsages::UNIFORM)
                            && offset.is_multiple_of(
                                self.gpu.device.limits().min_uniform_buffer_offset_alignment as u64,
                            )
                            && size >= block.size.max(16) as u64
                            && offset.checked_add(size).is_some_and(|end| end <= b.size)
                    });
                    let Some(buffer) = valid else {
                        self.warn_once(
                            super::WarnKey::NamedTwo(
                                super::WarnKind::KernelConstant,
                                d.kernel,
                                PropName::intern(&block.name),
                            ),
                            || format!("kernel `{}`: constant buffer `{}` is missing, too small, unaligned or lacks Constant usage: the dispatch is skipped", d.kernel, block.name),
                        );
                        return None;
                    };
                    self.batch.pending_buffer_handles.insert(*handle);
                    bound.push((
                        block.binding,
                        Bound::Buffer(buffer.buffer.clone(), offset, wgpu::BufferSize::new(size)),
                    ));
                    continue;
                }
            }
            for (resource_index, r) in gpu.kernel.resources.iter().enumerate() {
                let value = Self::dispatch_value(
                    properties,
                    &self.shader_state.globals,
                    &self.shader_state.globals_index,
                    gpu.resource_names[resource_index],
                );
                match &r.kind {
                    ResourceKind::Buffer { .. }
                        if gpu.counter_owner_names[resource_index].is_some() =>
                    {
                        // The hidden counter of the buffer bound to the name before the suffix.
                        let owner_prop = gpu.counter_owner_names[resource_index].unwrap();
                        let owner = owner_prop.as_str();
                        let bound_to = match Self::dispatch_value(
                            properties,
                            &self.shader_state.globals,
                            &self.shader_state.globals_index,
                            owner_prop,
                        ) {
                            Some(PropertyValue::Buffer(h)) => Some(*h),
                            _ => None,
                        };
                        let counter = bound_to
                            .and_then(|h| self.resources.buffers.get_mut(&h))
                            .and_then(|b| {
                                b.counter_used |= b.counter.is_some();
                                b.counter.clone()
                            });
                        let Some(counter) = counter else {
                            self.warn_once(
                                super::WarnKey::NamedTwo(super::WarnKind::KernelCount, d.kernel, owner_prop),
                                || {
                            format!(
                                "kernel `{}` uses the counter of buffer `{owner}`, which is not set or not an Append or Counter buffer: the dispatch is skipped",
                                d.kernel
                            )
                        });
                            return None;
                        };
                        if let Some(h) = bound_to {
                            self.batch.pending_buffer_handles.insert(h);
                        }
                        bound.push((r.binding, Bound::Buffer(counter, 0, None)));
                    }
                    ResourceKind::Buffer { read_only } => {
                        let buf_handle = match value {
                            Some(PropertyValue::Buffer(h)) => Some(*h),
                            _ => None,
                        };
                        let Some(b) = buf_handle.and_then(|h| self.resources.buffers.get_mut(&h))
                        else {
                            self.warn_once(
                                super::WarnKey::NamedTwo(
                                    super::WarnKind::KernelBuf,
                                    d.kernel,
                                    gpu.resource_names[resource_index],
                                ),
                                || {
                                format!(
                                    "kernel `{}`: buffer `{}` is not set: the dispatch is skipped",
                                    d.kernel, r.name
                                )
                            });
                            return None;
                        };
                        if !read_only {
                            b.revision = b.revision.wrapping_add(1);
                            if b.shadow.is_some()
                                && let Some(h) = buf_handle
                            {
                                written_shadow_buffers.push((h, b.size));
                            }
                        }
                        let gpu_buf = b.buffer.clone();
                        if let Some(h) = buf_handle {
                            self.batch.pending_buffer_handles.insert(h);
                        }
                        bound.push((r.binding, Bound::Buffer(gpu_buf, 0, None)));
                    }
                    ResourceKind::Texture {
                        dim,
                        sample,
                        multisampled,
                    } => {
                        let raw_handle = match value {
                            Some(PropertyValue::Texture { handle, .. }) => *handle,
                            Some(PropertyValue::Image { handle, .. }) => *handle,
                            _ => 0,
                        };
                        let (handle, element) = crate::protocol::handle::split_element(raw_handle);
                        self.mark_pending_texture(handle);
                        if *multisampled {
                            let kind = match sample.as_str() {
                                "sint" => unbound_shaders::SampleKind::Sint,
                                "uint" => unbound_shaders::SampleKind::Uint,
                                "depth" => unbound_shaders::SampleKind::Depth,
                                _ => unbound_shaders::SampleKind::Float,
                            };
                            let view = if element == crate::protocol::handle::Element::Stencil
                                && sample == "uint"
                                && *dim == TextureDim::D2
                            {
                                self.stencil_element_view(handle, true)
                            } else {
                                self.multisampled_view(raw_handle, *dim, kind, space)
                            };
                            let Some(view) = view else {
                                self.warn_once(
                                    super::WarnKey::NamedTwo(
                                        super::WarnKind::KernelMultisampled,
                                        d.kernel,
                                        gpu.resource_names[resource_index],
                                    ),
                                    || format!(
                                    "kernel `{}`: multisampled texture `{}` requires a compatible 2D bindTextureMS render texture: the dispatch is skipped", d.kernel, r.name));
                                return None;
                            };
                            bound
                                .push((r.binding, Bound::View(Some(view.texture().clone()), view)));
                            continue;
                        }
                        if element == crate::protocol::handle::Element::Stencil {
                            if sample == "uint" && *dim == TextureDim::D2 {
                                let (source, view) = match self.stencil_element_view(handle, false)
                                {
                                    Some(view) => (Some(view.texture().clone()), view),
                                    None => (None, self.integer_default(false)),
                                };
                                bound.push((r.binding, Bound::View(source, view)));
                                continue;
                            }
                            let view = match sample.as_str() {
                                "sint" | "uint" if *dim == TextureDim::D2 => {
                                    self.integer_default(sample == "sint")
                                }
                                "sint" | "uint" => {
                                    self.warn_once(
                                        super::WarnKey::NamedTwo(
                                            super::WarnKind::KernelIntDim,
                                            d.kernel,
                                            gpu.resource_names[resource_index],
                                        ),
                                        || format!("kernel `{}`: missing or incompatible integer texture `{}` ({dim:?}): the dispatch is skipped", d.kernel, r.name),
                                    );
                                    return None;
                                }
                                "depth" if matches!(*dim, TextureDim::D2 | TextureDim::Cube) => {
                                    self.depth_default(*dim == TextureDim::Cube)
                                }
                                "depth" => {
                                    self.warn_once(
                                        super::WarnKey::NamedTwo(
                                            super::WarnKind::KernelDepthArray,
                                            d.kernel,
                                            gpu.resource_names[resource_index],
                                        ),
                                        || format!("kernel `{}`: depth texture `{}` ({dim:?}) has no depth texture of its shape: the dispatch is skipped", d.kernel, r.name),
                                    );
                                    return None;
                                }
                                _ => self.dim_default(*dim, "white"),
                            };
                            bound.push((r.binding, Bound::View(None, view)));
                            continue;
                        }
                        // A depth slot (compared, or read as depth): the texture's depth buffer when
                        // its shape is the slot's, else a far-plane default, as graphics programs
                        // read one (the float copy of a depth target is not a depth texture).
                        if sample == "depth" {
                            let cube_slot = *dim == TextureDim::Cube;
                            let depth = self
                                .resources
                                .textures
                                .get(&handle)
                                .filter(|t| texture_dimension(t) == *dim)
                                .and_then(|t| Some((t.texture.clone(), t.depth_sample.clone()?)));
                            let (source, view) = match depth {
                                Some((texture, view)) => (Some(texture), view),
                                // The far-plane default is 2D or a cube: an array slot without a
                                // depth texture of its shape is skipped.
                                None if !matches!(*dim, TextureDim::D2 | TextureDim::Cube) => {
                                    self.warn_once(
                                        super::WarnKey::NamedTwo(
                                            super::WarnKind::KernelDepthArray,
                                            d.kernel,
                                            gpu.resource_names[resource_index],
                                        ),
                                        || format!("kernel `{}`: depth texture `{}` ({dim:?}) has no depth texture of its shape: the dispatch is skipped", d.kernel, r.name),
                                    );
                                    return None;
                                }
                                None => {
                                    if handle != 0 {
                                        self.warn_once(
                                            super::WarnKey::NamedTwoHandle(
                                                super::WarnKind::KernelDepth,
                                                d.kernel,
                                                gpu.resource_names[resource_index],
                                                handle,
                                            ),
                                            || format!("kernel `{}`: depth texture `{}` is given render texture {handle}, which has no depth buffer of the slot's shape: it reads the far plane", d.kernel, r.name),
                                        );
                                    }
                                    (None, self.depth_default(cube_slot))
                                }
                            };
                            bound.push((r.binding, Bound::View(source, view)));
                            continue;
                        }
                        if element == crate::protocol::handle::Element::Depth {
                            if sample != "sint" && sample != "uint" && *dim == TextureDim::D2 {
                                let created = self.fill_depth_copy(handle);
                                if let Some(view) = self.depth_element_view(handle) {
                                    let dirty = self
                                        .resources
                                        .textures
                                        .get(&handle)
                                        .is_some_and(|t| t.depth_copy_dirty);
                                    if created || dirty {
                                        self.batch.depth_reads.remove(&handle);
                                        if !self.batch.dispatch_fills.contains(&handle) {
                                            self.batch.dispatch_fills.push(handle);
                                        }
                                    }
                                    bound.push((
                                        r.binding,
                                        Bound::View(Some(view.texture().clone()), view),
                                    ));
                                    continue;
                                }
                            }
                            let view = match sample.as_str() {
                                "sint" | "uint" if *dim == TextureDim::D2 => {
                                    self.integer_default(sample == "sint")
                                }
                                "sint" | "uint" => {
                                    self.warn_once(
                                        super::WarnKey::NamedTwo(
                                            super::WarnKind::KernelIntDim,
                                            d.kernel,
                                            gpu.resource_names[resource_index],
                                        ),
                                        || format!("kernel `{}`: missing or incompatible integer texture `{}` ({dim:?}): the dispatch is skipped", d.kernel, r.name),
                                    );
                                    return None;
                                }
                                _ => self.dim_default(*dim, "white"),
                            };
                            bound.push((r.binding, Bound::View(None, view)));
                            continue;
                        }
                        // Integer textures are read by 2D integer slots of their signedness; any
                        // other pairing with an integer slot or texture reads the slot's default.
                        let wanted = match sample.as_str() {
                            "sint" => Some(wgpu::TextureSampleType::Sint),
                            "uint" => Some(wgpu::TextureSampleType::Uint),
                            _ => None,
                        };
                        let has = self
                            .resources
                            .textures
                            .get(&handle)
                            .and_then(|t| t.texture.format().sample_type(None, None))
                            .filter(|t| {
                                matches!(
                                    t,
                                    wgpu::TextureSampleType::Sint | wgpu::TextureSampleType::Uint
                                )
                            });
                        // A depth-only target read as floats reads its filled copy: create it if
                        // missing and queue a lazy depth copy only when depth has been modified
                        // since the last copy.
                        if wanted.is_none() && *dim == TextureDim::D2 {
                            let created = self.fill_depth_copy(handle);
                            let dirty = self.resources.textures.get(&handle).is_some_and(|t| {
                                t.format == 5 && t.depth_copy.is_some() && t.depth_copy_dirty
                            });
                            if created || dirty {
                                self.batch.depth_reads.remove(&handle);
                                if !self.batch.dispatch_fills.contains(&handle) {
                                    self.batch.dispatch_fills.push(handle);
                                }
                            }
                        }
                        let actual = self
                            .resources
                            .textures
                            .get(&handle)
                            .filter(|t| texture_dimension(t) == *dim);
                        let (source, view) = if let Some(texture) = actual.filter(|_| wanted == has)
                        {
                            let view = self.sampled_texture_view(texture, space);
                            let view_format = view.texture().format();
                            if gpu.filterable_textures[resource_index]
                                && view_format.sample_type(None, Some(self.gpu.device.features()))
                                    == Some(wgpu::TextureSampleType::Float { filterable: false })
                            {
                                self.warn_once(
                                    super::WarnKey::NamedTwoHandle(
                                        super::WarnKind::KernelUnfilterableTexture,
                                        d.kernel,
                                        gpu.resource_names[resource_index],
                                        handle,
                                    ),
                                    || format!(
                                        "kernel `{}`: texture `{}` expects a filterable float texture, but render texture {handle} has unfilterable format {view_format:?} on this device: the dispatch is skipped",
                                        d.kernel,
                                        r.name,
                                    ),
                                );
                                return None;
                            }
                            (Some(texture.texture.clone()), view)
                        } else {
                            if handle != 0 && (wanted.is_some() || has.is_some()) {
                                self.warn_once(
                                    super::WarnKey::NamedTwoHandle(
                                        super::WarnKind::KernelInt,
                                        d.kernel,
                                        gpu.resource_names[resource_index],
                                        handle,
                                    ),
                                    || format!("kernel `{}`: texture `{}` ({sample}) cannot read render texture {handle} of another texel type: it reads its default", d.kernel, r.name),
                                );
                            }
                            let view = match wanted {
                                Some(w) if *dim == TextureDim::D2 => {
                                    self.integer_default(w == wgpu::TextureSampleType::Sint)
                                }
                                Some(_) => {
                                    self.warn_once(
                                        super::WarnKey::NamedTwo(
                                            super::WarnKind::KernelIntDim,
                                            d.kernel,
                                            gpu.resource_names[resource_index],
                                        ),
                                        || format!("kernel `{}`: missing or incompatible integer texture `{}` ({dim:?}): the dispatch is skipped", d.kernel, r.name),
                                    );
                                    return None;
                                }
                                None if *dim == TextureDim::D2 => {
                                    self.texture_or_default(0, "white").view_for(space).clone()
                                }
                                None => self.dim_default(*dim, "white"),
                            };
                            (None, view)
                        };
                        bound.push((r.binding, Bound::View(source, view)));
                    }
                    ResourceKind::StorageTexture { dim, format, .. } => {
                        let (handle, mip) = match value {
                            Some(PropertyValue::Image { handle, mip }) => (*handle, *mip),
                            Some(PropertyValue::Texture { handle, .. }) => (*handle, 0),
                            _ => (0, 0),
                        };
                        self.mark_pending_texture(handle);
                        let Some(t) = self.resources.textures.get(&handle) else {
                            self.warn_once(
                                super::WarnKey::NamedTwo(
                                    super::WarnKind::KernelTex,
                                    d.kernel,
                                    gpu.resource_names[resource_index],
                                ),
                                || {
                            format!(
                                "kernel `{}`: RW texture `{}` is not set: the dispatch is skipped",
                                d.kernel, r.name
                            )
                        });
                            return None;
                        };
                        if !t.random_write {
                            self.warn_once(super::WarnKey::One(super::WarnKind::KernelUav, handle), || {
                            format!(
                                "kernel `{}` writes texture `{}`, which is not a random-write target (RenderTexture.enableRandomWrite): skipped",
                                d.kernel, r.name
                            )
                        });
                            return None;
                        }
                        let actual_fmt = t.texture.format();
                        let expected_fmt = wgpu_storage_format(format);
                        if actual_fmt.remove_srgb_suffix() != expected_fmt {
                            self.warn_once(
                                super::WarnKey::NamedTwoHandle(
                                    super::WarnKind::KernelUavDim,
                                    d.kernel,
                                    gpu.resource_names[resource_index],
                                    handle,
                                ),
                                || {
                                    format!(
                                        "kernel `{}`: RW texture `{}` format {:?} does not match storage binding {:?}: the dispatch is skipped",
                                        d.kernel, r.name, actual_fmt, expected_fmt,
                                    )
                                },
                            );
                            return None;
                        }
                        let dimension = if t.volume {
                            TextureDim::D3
                        } else if t.layers > 1 {
                            TextureDim::D2Array
                        } else {
                            TextureDim::D2
                        };
                        if mip < 0 || dimension != *dim || mip as usize >= t.storage_views.len() {
                            self.warn_once(
                                super::WarnKey::Three(
                                    super::WarnKind::KernelUavDim,
                                    handle,
                                    mip as u64,
                                    *dim as u64,
                                ),
                                || format!("kernel `{}`: RW texture `{}` has an incompatible dimension or mip {mip}: the dispatch is skipped", d.kernel, r.name),
                            );
                            return None;
                        }
                        let src_texture = t.texture.clone();
                        let src_size = t.texture.size();
                        let src_usage = t.texture.usage();
                        let storage_view = t.storage_views[mip as usize].clone();
                        bound.push((
                            r.binding,
                            Bound::View(Some(src_texture.clone()), storage_view),
                        ));
                        if let Some(em) = gpu
                            .emulated_rw
                            .iter()
                            .find(|e| e.resource_index == resource_index)
                        {
                            if !src_usage.contains(wgpu::TextureUsages::COPY_SRC) {
                                self.warn_once(
                                    super::WarnKey::NamedTwoHandle(
                                        super::WarnKind::KernelUavDim,
                                        d.kernel,
                                        gpu.resource_names[resource_index],
                                        handle,
                                    ),
                                    || {
                                        format!(
                                            "kernel `{}`: RW texture `{}` lacks COPY_SRC needed to emulate read_write storage access on this device: the dispatch is skipped",
                                            d.kernel, r.name,
                                        )
                                    },
                                );
                                return None;
                            }
                            let mip_u32 = mip as u32;
                            let mip_w = (src_size.width >> mip_u32).max(1);
                            let mip_h = (src_size.height >> mip_u32).max(1);
                            let mip_d = if *dim == TextureDim::D3 {
                                (src_size.depth_or_array_layers >> mip_u32).max(1)
                            } else {
                                src_size.depth_or_array_layers
                            };
                            let (scratch_tex, scratch_view) =
                                self.shaders.compute_bindings.acquire_rw_scratch(
                                    &self.gpu.device,
                                    &src_texture,
                                    mip_u32,
                                    mip_w,
                                    mip_h,
                                    mip_d,
                                    em.format,
                                    *dim,
                                );
                            bound.push((
                                em.read_binding,
                                Bound::View(Some(scratch_tex.clone()), scratch_view),
                            ));
                            pre_copies.push(RwReadCopyOp {
                                source: src_texture,
                                source_mip: mip_u32,
                                destination: scratch_tex,
                                extent: wgpu::Extent3d {
                                    width: mip_w,
                                    height: mip_h,
                                    depth_or_array_layers: mip_d,
                                },
                            });
                        }
                    }
                    ResourceKind::Sampler {
                        comparison,
                        unfiltered,
                        ..
                    } => {
                        let texture = gpu.sampler_texture_names[resource_index].and_then(
                            |(tex_name, alt_name)| match Self::dispatch_value(
                                properties,
                                &self.shader_state.globals,
                                &self.shader_state.globals_index,
                                tex_name,
                            )
                            .or_else(|| {
                                Self::dispatch_value(
                                    properties,
                                    &self.shader_state.globals,
                                    &self.shader_state.globals_index,
                                    alt_name,
                                )
                            }) {
                                Some(
                                    PropertyValue::Texture { handle, .. }
                                    | PropertyValue::Image { handle, .. },
                                ) => self
                                    .resources
                                    .textures
                                    .get(&crate::protocol::handle::split(*handle).0),
                                _ => None,
                            },
                        );
                        let source = texture.map(|texture| texture.texture.clone());
                        let key = texture
                            .map(|texture| texture.sampler_key)
                            .unwrap_or_else(|| {
                                gpu.sampler_defaults[resource_index].expect("sampler fallback")
                            });
                        // A comparison sampler compares less-or-equal through the texture's state,
                        // as a graphics program's does (mirrored with a reversed depth buffer).
                        let key = if *comparison {
                            let state = texture
                                .filter(|t| t.depth_texture.is_some())
                                .and_then(|t| t.depth_compare);
                            let compare = super::resources::depth_comparison_mode(
                                state,
                                texture.is_none(),
                                self.gpu.conventions.compute_depth_sampler_state
                                    && self.gpu.stored_depth_reads,
                            );
                            if self.gpu.conventions.compute_depth_sampler_state
                                && !self.gpu.stored_depth_reads
                                && state == Some(false)
                                && texture.is_some()
                            {
                                self.warn_once(
                                    super::WarnKey::Tag(super::WarnKind::StoredDepthCompare),
                                    super::resources::stored_depth_warning,
                                );
                            }
                            super::SamplerKey { compare, ..key }
                        } else {
                            key
                        };
                        // One sampling an integer texture or bound as a non-filtering sampler
                        // (e.g. gather-only / point-only with an unfilterable float texture)
                        // reads texels unfiltered.
                        let key = if *unfiltered || gpu.non_filtering_samplers[resource_index] {
                            super::SamplerKey {
                                filter: 0,
                                aniso: 1,
                                ..key
                            }
                        } else {
                            key
                        };
                        bound.push((r.binding, Bound::Sampler(source, key)));
                    }
                }
            }
            bound.sort_by_key(|(binding, _)| *binding);
            let indirect = match d.indirect {
                None => None,
                Some((args, offset)) => {
                    if !self.gpu.indirect_execution {
                        self.warn_once(
                            super::WarnKey::One(super::WarnKind::IndirectUnsupported, 1),
                            || {
                                "indirect compute dispatch skipped: adapter lacks INDIRECT_EXECUTION support"
                                    .to_string()
                            },
                        );
                        return None;
                    }
                    let fits = self
                        .resources
                        .buffers
                        .get(&args)
                        .map(|b| (b.buffer.clone(), offset as u64 + 12 <= b.size));
                    match fits {
                        Some((buffer, true)) if offset % 4 == 0 => {
                            self.batch.pending_buffer_handles.insert(args);
                            Some((buffer, offset as u64))
                        }
                        _ => {
                            self.warn_once(super::WarnKey::One(super::WarnKind::KernelArgs, args), || {
                            format!(
                                "kernel `{}`: the indirect arguments at byte {offset} of buffer {args} do not exist, fit or align to 4 bytes: the dispatch is skipped",
                                d.kernel
                            )
                        });
                            return None;
                        }
                    }
                }
            };
            let bind_group = self.shaders.compute_bindings.group(
                &self.gpu.device,
                &mut self.batch.pre_stage_uploads,
                &mut self.batch.pre_stage_copies,
                &gpu,
                &bound,
                properties,
                &self.shader_state.globals,
                &self.shader_state.globals_index,
                self.gpu.conventions.reversed_z,
                self.gpu.vulkan_strict_shadow_compare,
            );
            Some(Op::Dispatch(DispatchOp {
                pipeline: gpu.pipeline.clone(),
                bind_group,
                groups: d.groups,
                indirect,
                pre_copies,
            }))
        })();
        self.shaders.compute_bindings.scratch = bound;
        if result.is_some() {
            for (handle, size) in written_shadow_buffers {
                self.mark_buffer_shadow_dirty(handle, 0, size);
            }
        }
        result
    }
}

/// Collects sorted `(property_index, storage_format_name)` pairs for every RW texture bound on a
/// compute dispatch so `KernelLookup` and `KernelKey` specialize kernels identically.
pub(super) fn collect_dispatch_formats(
    textures: &FxHashMap<u64, crate::resources::GpuTexture>,
    properties: &[(PropName, PropertyValue)],
    out: &mut Vec<(usize, &'static str)>,
) {
    out.clear();
    for (index, (_, value)) in properties.iter().enumerate() {
        if let PropertyValue::Image { handle, .. } = value
            && let Some(t) = textures.get(handle)
            && let Some(f) = storage_format_name(t.texture.format())
        {
            out.push((index, f));
        }
    }
    if out.len() > 1 {
        out.sort_unstable_by(|(a, af), (b, bf)| {
            (properties[*a].0.as_str(), af).cmp(&(properties[*b].0.as_str(), bf))
        });
    }
}

fn storage_read_sample_type(
    format: wgpu::TextureFormat,
) -> Option<(wgpu::TextureSampleType, &'static str)> {
    match format.sample_type(None, Some(wgpu::Features::empty()))? {
        wgpu::TextureSampleType::Float { .. } => {
            Some((wgpu::TextureSampleType::Float { filterable: false }, "f32"))
        }
        wgpu::TextureSampleType::Sint => Some((wgpu::TextureSampleType::Sint, "i32")),
        wgpu::TextureSampleType::Uint => Some((wgpu::TextureSampleType::Uint, "u32")),
        wgpu::TextureSampleType::Depth => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WgslTokKind<'a> {
    Ident(&'a str),
    Number(&'a str),
    Punct(u8),
}

#[derive(Clone, Copy, Debug)]
struct WgslTok<'a> {
    start: usize,
    end: usize,
    kind: WgslTokKind<'a>,
}

/// Tokenizes WGSL source into identifiers, numeric literals, and ASCII punctuation while skipping
/// whitespace, `//` line comments, and nested `/* ... */` block comments.
fn tokenize_wgsl(src: &str) -> Vec<WgslTok<'_>> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::new();
    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1u32;
            while i + 1 < len && depth > 0 {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                i = len;
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' || !b.is_ascii() {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || !bytes[i].is_ascii())
            {
                i += 1;
            }
            out.push(WgslTok {
                start,
                end: i,
                kind: WgslTokKind::Ident(&src[start..i]),
            });
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push(WgslTok {
                start,
                end: i,
                kind: WgslTokKind::Number(&src[start..i]),
            });
            continue;
        }
        out.push(WgslTok {
            start: i,
            end: i + 1,
            kind: WgslTokKind::Punct(b),
        });
        i += 1;
    }
    out
}

fn parse_wgsl_u32(literal: &str) -> Option<u32> {
    let trimmed = literal.trim_end_matches(['u', 'U', 'i', 'I']);
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u32>().ok()
    }
}

struct RwStorageDecl<'a> {
    var_ident_tok: usize,
    var_ident: &'a str,
    dim_suffix: &'a str,
    access_start: usize,
    access_end: usize,
    semi_end: usize,
}

/// Locates the top-level `@group(0) @binding(target_binding) var <ident>: texture_storage_<dim><fmt, read_write>;`
/// declaration in `tokens`.
fn find_rw_storage_decl<'a>(
    tokens: &[WgslTok<'a>],
    target_binding: u32,
) -> Option<RwStorageDecl<'a>> {
    let mut brace_depth = 0u32;
    let mut paren_depth = 0u32;
    for (idx, tok) in tokens.iter().enumerate() {
        match tok.kind {
            WgslTokKind::Punct(b'{') => brace_depth += 1,
            WgslTokKind::Punct(b'}') => brace_depth = brace_depth.saturating_sub(1),
            WgslTokKind::Punct(b'(') => paren_depth += 1,
            WgslTokKind::Punct(b')') => paren_depth = paren_depth.saturating_sub(1),
            WgslTokKind::Ident("var") if brace_depth == 0 && paren_depth == 0 => {
                // Scan backwards across preceding `@attr(...)` attributes.
                let mut attr_end = idx;
                let mut found_binding: Option<u32> = None;
                let mut found_group: Option<u32> = None;
                while attr_end >= 4 && tokens[attr_end - 1].kind == WgslTokKind::Punct(b')') {
                    let mut depth = 1u32;
                    let mut j = attr_end - 1;
                    while j > 0 && depth > 0 {
                        j -= 1;
                        match tokens[j].kind {
                            WgslTokKind::Punct(b')') => depth += 1,
                            WgslTokKind::Punct(b'(') => depth -= 1,
                            _ => {}
                        }
                    }
                    if depth != 0 || j < 2 {
                        break;
                    }
                    let (WgslTokKind::Punct(b'@'), WgslTokKind::Ident(attr_name)) =
                        (tokens[j - 2].kind, tokens[j - 1].kind)
                    else {
                        break;
                    };
                    if attr_end - j == 3
                        && let WgslTokKind::Number(num) = tokens[j + 1].kind
                        && let Some(val) = parse_wgsl_u32(num)
                    {
                        if attr_name == "binding" {
                            found_binding = Some(val);
                        } else if attr_name == "group" {
                            found_group = Some(val);
                        }
                    }
                    attr_end = j - 2;
                }
                if found_binding != Some(target_binding) || found_group.unwrap_or(0) != 0 {
                    continue;
                }
                // Match: var <ident> : texture_storage_<dim> < <fmt> , read_write > ;
                let WgslTokKind::Ident(var_ident) = tokens.get(idx + 1)?.kind else {
                    continue;
                };
                if tokens.get(idx + 2)?.kind != WgslTokKind::Punct(b':') {
                    continue;
                }
                let WgslTokKind::Ident(tex_type) = tokens.get(idx + 3)?.kind else {
                    continue;
                };
                let dim_suffix = match tex_type {
                    "texture_storage_1d" => "1d",
                    "texture_storage_2d" => "2d",
                    "texture_storage_2d_array" => "2d_array",
                    "texture_storage_3d" => "3d",
                    _ => continue,
                };
                if tokens.get(idx + 4)?.kind != WgslTokKind::Punct(b'<') {
                    continue;
                }
                let WgslTokKind::Ident(_) = tokens.get(idx + 5)?.kind else {
                    continue;
                };
                if tokens.get(idx + 6)?.kind != WgslTokKind::Punct(b',') {
                    continue;
                }
                let access_tok = *tokens.get(idx + 7)?;
                if access_tok.kind != WgslTokKind::Ident("read_write") {
                    continue;
                }
                if tokens.get(idx + 8)?.kind != WgslTokKind::Punct(b'>') {
                    continue;
                }
                let semi_tok = *tokens.get(idx + 9)?;
                if semi_tok.kind != WgslTokKind::Punct(b';') {
                    continue;
                }
                return Some(RwStorageDecl {
                    var_ident_tok: idx + 1,
                    var_ident,
                    dim_suffix,
                    access_start: access_tok.start,
                    access_end: access_tok.end,
                    semi_end: semi_tok.end,
                });
            }
            _ => {}
        }
    }
    None
}

/// Validates storage texture access against `storage_caps` and rewrites any `read_write` storage
/// texture whose format lacks `STORAGE_READ_WRITE` on this device:
/// - If the shader never calls `textureLoad` on the variable, it is downgraded in place to `write`
///   with zero extra bindings or copies.
/// - If the shader calls `textureLoad`, the binding is split into a `write`-only storage binding
///   at its original slot plus a synthetic read-only `texture_*` binding populated by a
///   pre-dispatch snapshot copy of the bound mip.
/// - Returns `Err` cleanly (never panicking in `wgpu`) when a format lacks even `WriteOnly` support
///   or when the variable is referenced in an unsupported pattern (e.g. passed to a helper function).
pub(crate) fn emulate_unsupported_rw_storage_textures(
    kernel: &str,
    compiled: Arc<CompiledKernel>,
    storage_caps: crate::resources::StorageTextureCaps,
) -> Result<(Arc<CompiledKernel>, Vec<EmulatedRwBinding>), String> {
    let mut needs_rw_emulation = false;
    for r in &compiled.resources {
        let ResourceKind::StorageTexture {
            format, write_only, ..
        } = &r.kind
        else {
            continue;
        };
        let wgpu_fmt = wgpu_storage_format(format);
        if !storage_caps.supports_write_only(wgpu_fmt) {
            return Err(format!(
                "compute kernel `{kernel}`: storage texture `{}` ({wgpu_fmt:?}) does not support storage write access on this device",
                r.name,
            ));
        }
        if !*write_only && !storage_caps.supports_read_write(wgpu_fmt) {
            needs_rw_emulation = true;
        }
    }
    if !needs_rw_emulation {
        return Ok((compiled, Vec::new()));
    }

    let tokens = tokenize_wgsl(&compiled.wgsl);
    let mut next_free_binding = compiled
        .blocks
        .iter()
        .map(|b| b.binding)
        .chain(compiled.resources.iter().map(|r| r.binding))
        .max()
        .map_or(0, |m| m.saturating_add(1));

    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut emulated: Vec<EmulatedRwBinding> = Vec::new();
    let mut downgraded_indices: Vec<usize> = Vec::new();

    for (resource_index, r) in compiled.resources.iter().enumerate() {
        let ResourceKind::StorageTexture {
            dim,
            format,
            write_only,
        } = &r.kind
        else {
            continue;
        };
        if *write_only {
            continue;
        }
        let wgpu_fmt = wgpu_storage_format(format);
        if storage_caps.supports_read_write(wgpu_fmt) {
            continue;
        }
        let Some(decl) = find_rw_storage_decl(&tokens, r.binding) else {
            return Err(format!(
                "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}) at binding {}: declaration not found in WGSL",
                r.name, r.binding,
            ));
        };

        // Scan every non-declaration reference to `decl.var_ident` in the shader.
        let mut load_sites: Vec<(usize, usize, usize, bool)> = Vec::new();
        for (k, tok) in tokens.iter().enumerate() {
            if k == decl.var_ident_tok {
                continue;
            }
            let WgslTokKind::Ident(name) = tok.kind else {
                continue;
            };
            if name != decl.var_ident {
                continue;
            }
            // Ignore struct member accesses like `foo._DstDepth`.
            if k > 0 && tokens[k - 1].kind == WgslTokKind::Punct(b'.') {
                continue;
            }
            let callee = if k >= 2
                && tokens[k - 1].kind == WgslTokKind::Punct(b'(')
                && let WgslTokKind::Ident(c) = tokens[k - 2].kind
            {
                c
            } else {
                return Err(format!(
                    "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): WGSL variable `{}` is referenced outside supported texture built-ins",
                    r.name, decl.var_ident,
                ));
            };
            match callee {
                "textureStore" | "textureDimensions" | "textureNumLayers" => {
                    let next_ok = matches!(
                        tokens.get(k + 1).map(|t| t.kind),
                        Some(WgslTokKind::Punct(b',' | b')'))
                    );
                    if !next_ok {
                        return Err(format!(
                            "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): unexpected `{callee}` call syntax",
                            r.name,
                        ));
                    }
                }
                "textureLoad" => {
                    if tokens.get(k + 1).map(|t| t.kind) != Some(WgslTokKind::Punct(b',')) {
                        return Err(format!(
                            "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): unexpected `textureLoad` call syntax",
                            r.name,
                        ));
                    }
                    let mut depth = 1u32;
                    let mut close_idx = k;
                    while close_idx + 1 < tokens.len() && depth > 0 {
                        close_idx += 1;
                        match tokens[close_idx].kind {
                            WgslTokKind::Punct(b'(') => depth += 1,
                            WgslTokKind::Punct(b')') => depth -= 1,
                            _ => {}
                        }
                    }
                    if depth != 0 {
                        return Err(format!(
                            "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): unbalanced `textureLoad` call",
                            r.name,
                        ));
                    }
                    let trailing_comma = tokens[close_idx - 1].kind == WgslTokKind::Punct(b',');
                    load_sites.push((tok.start, tok.end, tokens[close_idx].start, trailing_comma));
                }
                _ => {
                    return Err(format!(
                        "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): WGSL variable `{}` is passed to unsupported function `{callee}`",
                        r.name, decl.var_ident,
                    ));
                }
            }
        }

        // Always downgrade the storage declaration access from `read_write` to `write`.
        edits.push((decl.access_start, decl.access_end, "write".to_string()));
        downgraded_indices.push(resource_index);

        if !load_sites.is_empty() {
            let Some((_, wgsl_scalar)) = storage_read_sample_type(wgpu_fmt) else {
                return Err(format!(
                    "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): format has no sampled read type",
                    r.name,
                ));
            };
            let read_binding = next_free_binding;
            next_free_binding = next_free_binding.saturating_add(1);
            let mut read_ident = format!("unbound_rw_read_{read_binding}");
            let mut disambig = 0u32;
            while compiled.wgsl.contains(&read_ident) {
                disambig += 1;
                read_ident = format!("unbound_rw_read_{read_binding}_{disambig}");
            }
            let read_decl = format!(
                "\n@group(0) @binding({read_binding})\nvar {read_ident}: texture_{}<{wgsl_scalar}>;",
                decl.dim_suffix,
            );
            edits.push((decl.semi_end, decl.semi_end, read_decl));
            for (id_start, id_end, close_pos, trailing_comma) in load_sites {
                edits.push((id_start, id_end, read_ident.clone()));
                edits.push((
                    close_pos,
                    close_pos,
                    if trailing_comma { " 0" } else { ", 0" }.to_string(),
                ));
            }
            emulated.push(EmulatedRwBinding {
                resource_index,
                write_binding: r.binding,
                read_binding,
                dim: *dim,
                format: wgpu_fmt,
            });
        }
    }

    // Apply all disjoint text edits from highest offset to lowest so earlier indices stay valid.
    edits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut prev_start = usize::MAX;
    let mut cloned = (*compiled).clone();
    for (start, end, replacement) in edits {
        if end > prev_start {
            return Err(format!(
                "compute kernel `{kernel}`: overlapping WGSL rewrite while emulating read_write storage texture"
            ));
        }
        cloned.wgsl.replace_range(start..end, &replacement);
        prev_start = start;
    }
    for idx in downgraded_indices {
        if let ResourceKind::StorageTexture { write_only, .. } = &mut cloned.resources[idx].kind {
            *write_only = true;
        }
    }
    Ok((Arc::new(cloned), emulated))
}

/// Maps every top-level `@group(0) @binding(b) var <ident>: ...;` declaration to `(ident, tok_idx)`.
fn find_top_level_binding_vars<'a>(tokens: &[WgslTok<'a>]) -> FxHashMap<u32, (&'a str, usize)> {
    let mut out = FxHashMap::default();
    let mut brace_depth = 0u32;
    let mut paren_depth = 0u32;
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i].kind {
            WgslTokKind::Punct(b'{') => {
                brace_depth += 1;
                i += 1;
                continue;
            }
            WgslTokKind::Punct(b'}') => {
                brace_depth = brace_depth.saturating_sub(1);
                i += 1;
                continue;
            }
            WgslTokKind::Punct(b'(') => {
                paren_depth += 1;
                i += 1;
                continue;
            }
            WgslTokKind::Punct(b')') => {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
                continue;
            }
            _ => {}
        }
        if brace_depth != 0 || paren_depth != 0 || tokens[i].kind != WgslTokKind::Punct(b'@') {
            i += 1;
            continue;
        }
        let mut group: Option<u32> = None;
        let mut binding: Option<u32> = None;
        let mut j = i;
        while j < tokens.len() && tokens[j].kind == WgslTokKind::Punct(b'@') {
            j += 1;
            let Some(WgslTokKind::Ident(attr)) = tokens.get(j).map(|t| t.kind) else {
                break;
            };
            j += 1;
            if tokens.get(j).map(|t| t.kind) == Some(WgslTokKind::Punct(b'(')) {
                let mut depth = 1u32;
                let arg_start = j + 1;
                j += 1;
                while j < tokens.len() && depth > 0 {
                    match tokens[j].kind {
                        WgslTokKind::Punct(b'(') => depth += 1,
                        WgslTokKind::Punct(b')') => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                if depth == 0 && j - 1 == arg_start + 1 {
                    if let WgslTokKind::Number(num) = tokens[arg_start].kind {
                        let parsed = parse_wgsl_u32(num);
                        if attr == "group" {
                            group = parsed;
                        } else if attr == "binding" {
                            binding = parsed;
                        }
                    }
                }
            }
        }
        if group == Some(0)
            && let Some(b) = binding
            && tokens.get(j).map(|t| t.kind) == Some(WgslTokKind::Ident("var"))
        {
            let mut k = j + 1;
            if tokens.get(k).map(|t| t.kind) == Some(WgslTokKind::Punct(b'<')) {
                let mut depth = 1u32;
                k += 1;
                while k < tokens.len() && depth > 0 {
                    match tokens[k].kind {
                        WgslTokKind::Punct(b'<') => depth += 1,
                        WgslTokKind::Punct(b'>') => depth -= 1,
                        _ => {}
                    }
                    k += 1;
                }
            }
            if let Some(WgslTokKind::Ident(ident)) = tokens.get(k).map(|t| t.kind)
                && tokens.get(k + 1).map(|t| t.kind) == Some(WgslTokKind::Punct(b':'))
            {
                out.insert(b, (ident, k));
                i = k + 2;
                continue;
            }
        }
        i = j.max(i + 1);
    }
    out
}

/// Splits the top-level comma-separated argument token slices of a call starting at `lparen_idx`.
fn call_arg_ranges(tokens: &[WgslTok<'_>], lparen_idx: usize) -> Option<Vec<(usize, usize)>> {
    if tokens.get(lparen_idx).map(|t| t.kind) != Some(WgslTokKind::Punct(b'(')) {
        return None;
    }
    let mut args = Vec::new();
    let mut depth = 1u32;
    let mut bracket = 0u32;
    let mut start = lparen_idx + 1;
    let mut i = lparen_idx + 1;
    while i < tokens.len() && depth > 0 {
        match tokens[i].kind {
            WgslTokKind::Punct(b'(') => depth += 1,
            WgslTokKind::Punct(b')') => {
                depth -= 1;
                if depth == 0 {
                    if i > start {
                        args.push((start, i));
                    }
                    return Some(args);
                }
            }
            WgslTokKind::Punct(b'[') => bracket += 1,
            WgslTokKind::Punct(b']') => bracket = bracket.saturating_sub(1),
            WgslTokKind::Punct(b',') if depth == 1 && bracket == 0 => {
                args.push((start, i));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Determines which float `ResourceKind::Texture` bindings do not require filtering
/// (`Float { filterable: false }`) and which non-comparison `ResourceKind::Sampler` bindings can
/// safely use `SamplerBindingType::NonFiltering` without changing results.
///
/// Specifically:
/// - Float textures read only via `textureLoad` / `textureDimensions` / `textureNumLevels` /
///   `textureNumLayers` / `textureNumSamples` never filter and accept non-filterable float formats
///   (e.g. `R32Float` on devices without `FLOAT32_FILTERABLE`).
/// - Float textures read only via `textureGather` (which ignores sampler filter mode on all GPUs)
///   with samplers used solely in `textureGather` (or explicit inline point samplers) bind with
///   `Float { filterable: false }` and `SamplerBindingType::NonFiltering`.
/// - Float textures sampled only via explicit inline point samplers (`filter == 0`, no texture
///   override) likewise bind with `Float { filterable: false }` and `NonFiltering`.
fn analyze_non_filtering_bindings(compiled: &CompiledKernel) -> (Vec<bool>, Vec<bool>) {
    let n = compiled.resources.len();
    let mut filterable_textures = vec![false; n];
    let mut non_filtering_samplers = vec![false; n];

    let mut has_float_tex = false;
    for (i, r) in compiled.resources.iter().enumerate() {
        match &r.kind {
            ResourceKind::Texture {
                sample,
                multisampled,
                ..
            } if !matches!(sample.as_str(), "sint" | "uint" | "depth") && !*multisampled => {
                filterable_textures[i] = true;
                has_float_tex = true;
            }
            ResourceKind::Sampler {
                comparison: false,
                unfiltered: true,
                ..
            } => {
                non_filtering_samplers[i] = true;
            }
            _ => {}
        }
    }
    if !has_float_tex {
        return (filterable_textures, non_filtering_samplers);
    }

    let tokens = tokenize_wgsl(&compiled.wgsl);
    let binding_vars = find_top_level_binding_vars(&tokens);

    let mut float_tex_by_ident: FxHashMap<&str, usize> = FxHashMap::default();
    let mut sampler_by_ident: FxHashMap<&str, usize> = FxHashMap::default();
    let mut decl_toks: FxHashSet<usize> = FxHashSet::default();
    let mut tex_requires_filtering = vec![false; n];
    let mut tex_paired_samplers: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut sampler_can_be_non_filtering = vec![false; n];
    let mut sampler_is_inline_point = vec![false; n];

    for (i, r) in compiled.resources.iter().enumerate() {
        match &r.kind {
            ResourceKind::Texture {
                sample,
                multisampled,
                ..
            } if !matches!(sample.as_str(), "sint" | "uint" | "depth") && !*multisampled => {
                if let Some(&(ident, tok_idx)) = binding_vars.get(&r.binding) {
                    float_tex_by_ident.insert(ident, i);
                    decl_toks.insert(tok_idx);
                } else {
                    tex_requires_filtering[i] = true;
                }
            }
            ResourceKind::Sampler {
                texture,
                comparison: false,
                unfiltered,
            } => {
                // `unbound-shaders` populates `texture = Some(...)` whenever a sampler name
                // starts with `sampler_` / `sampler` (including Unity's inline samplers such as
                // `sampler_PointClamp`). Treat it as an inline point sampler only when no texture
                // resource in this kernel matches that name so a bound texture's runtime sampler
                // state can never be overridden.
                let has_matching_texture = texture.as_deref().is_some_and(|t| {
                    compiled.resources.iter().any(|res| {
                        matches!(res.kind, ResourceKind::Texture { .. })
                            && (res.name == t || res.name.strip_prefix('_') == Some(t))
                    })
                });
                let inline_point = !has_matching_texture
                    && matches!(
                        unbound_shaders::InlineSampler::parse(&r.name),
                        Ok(Some(state)) if state.filter == 0
                    );
                sampler_is_inline_point[i] = inline_point;
                if *unfiltered || inline_point {
                    sampler_can_be_non_filtering[i] = true;
                }
                if let Some(&(ident, tok_idx)) = binding_vars.get(&r.binding) {
                    sampler_by_ident.insert(ident, i);
                    decl_toks.insert(tok_idx);
                    sampler_can_be_non_filtering[i] = true;
                }
            }
            _ => {}
        }
    }

    let single_ident = |range: (usize, usize)| -> Option<(&str, usize)> {
        if range.1 == range.0 + 1
            && let WgslTokKind::Ident(id) = tokens[range.0].kind
        {
            Some((id, range.0))
        } else {
            None
        }
    };

    let mut accounted_tokens: FxHashSet<usize> = FxHashSet::default();
    for i in 0..tokens.len() {
        let WgslTokKind::Ident(callee) = tokens[i].kind else {
            continue;
        };
        if i > 0 && tokens[i - 1].kind == WgslTokKind::Punct(b'.') {
            continue;
        }
        if tokens.get(i + 1).map(|t| t.kind) != Some(WgslTokKind::Punct(b'(')) {
            continue;
        }
        match callee {
            "textureLoad" | "textureDimensions" | "textureNumLevels" | "textureNumLayers"
            | "textureNumSamples" => {
                if let Some(args) = call_arg_ranges(&tokens, i + 1)
                    && let Some(&first) = args.first()
                    && let Some((tex_id, tok_idx)) = single_ident(first)
                    && float_tex_by_ident.contains_key(tex_id)
                {
                    accounted_tokens.insert(tok_idx);
                }
            }
            "textureGather" => {
                if let Some(args) = call_arg_ranges(&tokens, i + 1) {
                    if args.len() >= 4
                        && let Some((tex_id, tex_tok)) = single_ident(args[1])
                        && let Some(&tex_idx) = float_tex_by_ident.get(tex_id)
                        && let Some((samp_id, samp_tok)) = single_ident(args[2])
                        && let Some(&samp_idx) = sampler_by_ident.get(samp_id)
                    {
                        accounted_tokens.insert(tex_tok);
                        accounted_tokens.insert(samp_tok);
                        if !tex_paired_samplers[tex_idx].contains(&samp_idx) {
                            tex_paired_samplers[tex_idx].push(samp_idx);
                        }
                    } else if args.len() >= 3
                        && single_ident(args[0]).is_some()
                        && let Some((samp_id, samp_tok)) = single_ident(args[1])
                        && sampler_by_ident.contains_key(samp_id)
                    {
                        // Depth `textureGather(depth_tex, samp, coords, ...)` also never filters.
                        accounted_tokens.insert(samp_tok);
                    }
                }
            }
            "textureSample"
            | "textureSampleLevel"
            | "textureSampleGrad"
            | "textureSampleBias"
            | "textureSampleBaseClampToEdge" => {
                if let Some(args) = call_arg_ranges(&tokens, i + 1)
                    && args.len() >= 2
                    && let Some((tex_id, tex_tok)) = single_ident(args[0])
                    && let Some(&tex_idx) = float_tex_by_ident.get(tex_id)
                    && let Some((samp_id, samp_tok)) = single_ident(args[1])
                    && let Some(&samp_idx) = sampler_by_ident.get(samp_id)
                    && sampler_is_inline_point[samp_idx]
                {
                    accounted_tokens.insert(tex_tok);
                    accounted_tokens.insert(samp_tok);
                    if !tex_paired_samplers[tex_idx].contains(&samp_idx) {
                        tex_paired_samplers[tex_idx].push(samp_idx);
                    }
                }
            }
            _ => {}
        }
    }

    for (i, tok) in tokens.iter().enumerate() {
        let WgslTokKind::Ident(ident) = tok.kind else {
            continue;
        };
        if decl_toks.contains(&i) || accounted_tokens.contains(&i) {
            continue;
        }
        if i > 0 && tokens[i - 1].kind == WgslTokKind::Punct(b'.') {
            continue;
        }
        if let Some(&tex_idx) = float_tex_by_ident.get(ident) {
            tex_requires_filtering[tex_idx] = true;
        }
        if let Some(&samp_idx) = sampler_by_ident.get(ident)
            && !non_filtering_samplers[samp_idx]
            && !sampler_is_inline_point[samp_idx]
        {
            sampler_can_be_non_filtering[samp_idx] = false;
        }
    }

    for i in 0..n {
        if !filterable_textures[i] {
            continue;
        }
        if !tex_requires_filtering[i]
            && tex_paired_samplers[i]
                .iter()
                .all(|&s| sampler_can_be_non_filtering[s])
        {
            filterable_textures[i] = false;
            for &s in &tex_paired_samplers[i] {
                non_filtering_samplers[s] = true;
            }
        }
    }

    (filterable_textures, non_filtering_samplers)
}

/// Builds a [`KernelGpu`] (bind group layout, shader module, compute pipeline, and interned
/// resource names) from a compiled compute kernel. Shared by synchronous dispatch execution and
/// parallel batch pre-compilation.
pub(super) fn build_kernel_gpu(
    device: &wgpu::Device,
    storage_caps: crate::resources::StorageTextureCaps,
    pipeline_cache: Option<&crate::vulkan_pipeline_cache::VulkanPipelineCache>,
    file: &str,
    kernel: &str,
    compiled: Arc<CompiledKernel>,
) -> Result<Arc<KernelGpu>, String> {
    let (compiled, emulated_rw) =
        emulate_unsupported_rw_storage_textures(kernel, compiled, storage_caps)?;
    let (filterable_textures, non_filtering_samplers) = analyze_non_filtering_bindings(&compiled);
    let mut entries: Vec<wgpu::BindGroupLayoutEntry> = Vec::new();
    let entry = |binding: u32, ty: wgpu::BindingType| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty,
        count: None,
    };
    let mut sampled_textures = 0u32;
    let mut storage_textures = 0u32;
    for block in &compiled.blocks {
        entries.push(entry(
            block.binding,
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        ));
    }
    for (resource_index, r) in compiled.resources.iter().enumerate() {
        let ty = match &r.kind {
            ResourceKind::Buffer { read_only } => wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage {
                    read_only: *read_only,
                },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            ResourceKind::Texture {
                dim,
                sample,
                multisampled,
            } => {
                sampled_textures += 1;
                wgpu::BindingType::Texture {
                    sample_type: match sample.as_str() {
                        "sint" => wgpu::TextureSampleType::Sint,
                        "uint" => wgpu::TextureSampleType::Uint,
                        "depth" => wgpu::TextureSampleType::Depth,
                        _ => wgpu::TextureSampleType::Float {
                            filterable: filterable_textures[resource_index],
                        },
                    },
                    view_dimension: view_dimension(*dim),
                    multisampled: *multisampled,
                }
            }
            ResourceKind::StorageTexture {
                dim,
                format,
                write_only,
            } => {
                storage_textures += 1;
                wgpu::BindingType::StorageTexture {
                    access: if *write_only {
                        wgpu::StorageTextureAccess::WriteOnly
                    } else {
                        wgpu::StorageTextureAccess::ReadWrite
                    },
                    format: wgpu_storage_format(format),
                    view_dimension: view_dimension(*dim),
                }
            }
            ResourceKind::Sampler {
                comparison,
                unfiltered,
                ..
            } => wgpu::BindingType::Sampler(if *comparison {
                wgpu::SamplerBindingType::Comparison
            } else if *unfiltered || non_filtering_samplers[resource_index] {
                wgpu::SamplerBindingType::NonFiltering
            } else {
                wgpu::SamplerBindingType::Filtering
            }),
        };
        entries.push(entry(r.binding, ty));
    }
    for em in &emulated_rw {
        let Some((sample_type, _)) = storage_read_sample_type(em.format) else {
            return Err(format!(
                "compute kernel `{kernel}` of {file}: emulated read_write format {:?} has no sampled read type",
                em.format,
            ));
        };
        sampled_textures += 1;
        entries.push(entry(
            em.read_binding,
            wgpu::BindingType::Texture {
                sample_type,
                view_dimension: view_dimension(em.dim),
                multisampled: false,
            },
        ));
    }
    let limits = device.limits();
    if entries.len() as u32 > limits.max_bindings_per_bind_group {
        return Err(format!(
            "compute kernel `{kernel}` of {file}: {} bindings exceed device limit {}",
            entries.len(),
            limits.max_bindings_per_bind_group,
        ));
    }
    if sampled_textures > limits.max_sampled_textures_per_shader_stage {
        return Err(format!(
            "compute kernel `{kernel}` of {file}: {sampled_textures} sampled textures exceed device limit {}",
            limits.max_sampled_textures_per_shader_stage,
        ));
    }
    if storage_textures > limits.max_storage_textures_per_shader_stage {
        return Err(format!(
            "compute kernel `{kernel}` of {file}: {storage_textures} storage textures exceed device limit {}",
            limits.max_storage_textures_per_shader_stage,
        ));
    }
    entries.sort_by_key(|e| e.binding);
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("unbound kernel"),
        entries: &entries,
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("unbound kernel"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let _pso_scope = crate::stage_profile::scope_pso();
    // SAFETY: Compute kernels are compiled from trusted project HLSL sources by
    // `unbound-shaders` using `compiled::shader_runtime_checks()`.
    let module = unsafe {
        device.create_shader_module_trusted(
            wgpu::ShaderModuleDescriptor {
                label: Some(kernel),
                source: wgpu::ShaderSource::Wgsl(compiled.wgsl.clone().into()),
            },
            crate::compiled::shader_runtime_checks(),
        )
    };
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(kernel),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some(&compiled.entry),
        compilation_options: Default::default(),
        cache: pipeline_cache
            .map(crate::vulkan_pipeline_cache::VulkanPipelineCache::wgpu_cache_for_create),
    });
    drop(_pso_scope);
    if !emulated_rw.is_empty() {
        tracing::info!(
            "compute kernel `{kernel}` of {file}: emulating {} read_write storage texture binding(s) via write-only + read snapshot copy",
            emulated_rw.len(),
        );
    }
    tracing::info!(
        "compute kernel `{kernel}` of {file}: compiled ({})",
        if compiled.keywords.is_empty() {
            "no keywords".to_string()
        } else {
            compiled.keywords.join(" ")
        }
    );
    let sampler_defaults = compiled
        .resources
        .iter()
        .map(|resource| match &resource.kind {
            ResourceKind::Sampler { comparison, .. } => {
                let key = match unbound_shaders::InlineSampler::parse(&resource.name) {
                    Ok(Some(state)) => super::SamplerKey::inline(state),
                    Ok(None) => super::SamplerKey::LINEAR_CLAMP,
                    Err(wrong) => {
                        tracing::error!(
                            "compute kernel `{kernel}` of {file}: {wrong}; the sampler is bilinear and clamped unless a texture's state replaces it"
                        );
                        super::SamplerKey::LINEAR_CLAMP
                    }
                };
                Some(super::SamplerKey {
                    compare: if *comparison { 4 } else { 0 },
                    ..key
                })
            }
            _ => None,
        })
        .collect();
    let block_names: Vec<PropName> = compiled
        .blocks
        .iter()
        .map(|b| PropName::intern(&b.name))
        .collect();
    let block_uniform_names: Vec<Vec<PropName>> = compiled
        .blocks
        .iter()
        .map(|b| {
            b.uniforms
                .iter()
                .map(|u| PropName::intern(&u.name))
                .collect()
        })
        .collect();
    let constant_names: Vec<(PropName, PropName)> = compiled
        .blocks
        .iter()
        .map(|block| {
            (
                PropName::intern(&format!("{}{}", block.name, CONSTANT_OFFSET_SUFFIX)),
                PropName::intern(&format!("{}@size", block.name)),
            )
        })
        .collect();
    let resource_names: Vec<PropName> = compiled
        .resources
        .iter()
        .map(|r| PropName::intern(&r.name))
        .collect();
    let counter_owner_names: Vec<Option<PropName>> = compiled
        .resources
        .iter()
        .map(|r| r.name.strip_suffix(COUNTER_SUFFIX).map(PropName::intern))
        .collect();
    let sampler_texture_names: Vec<Option<(PropName, PropName)>> = compiled
        .resources
        .iter()
        .map(|resource| match &resource.kind {
            ResourceKind::Sampler {
                texture: Some(name),
                ..
            } => Some((
                PropName::intern(name),
                PropName::intern(&format!("_{name}")),
            )),
            _ => None,
        })
        .collect();
    Ok(Arc::new(KernelGpu {
        emulated_rw,
        filterable_textures,
        non_filtering_samplers,
        sampler_defaults,
        block_names,
        block_uniform_names,
        constant_names,
        resource_names,
        counter_owner_names,
        sampler_texture_names,
        kernel: compiled,
        layout,
        pipeline,
    }))
}

fn texture_dimension(texture: &super::super::resources::GpuTexture) -> TextureDim {
    if texture.volume {
        TextureDim::D3
    } else if texture.cube_array {
        TextureDim::CubeArray
    } else if texture.cube {
        TextureDim::Cube
    } else if texture.layers > 1 {
        TextureDim::D2Array
    } else {
        TextureDim::D2
    }
}

/// Encodes a contiguous run of planned dispatches, batching consecutive dispatches without
/// pre-dispatch copies into a single compute pass while inserting blit copies immediately before
/// any dispatch that emulates an unsupported `read_write` storage texture.
pub(super) fn encode_batch<'a>(
    encoder: &mut wgpu::CommandEncoder,
    dispatches: impl IntoIterator<Item = &'a DispatchOp>,
    mut timestamp_writes: Option<wgpu::ComputePassTimestampWrites<'_>>,
) {
    let mut iter = dispatches.into_iter().peekable();
    while iter.peek().is_some() {
        if let Some(first) = iter.peek()
            && !first.pre_copies.is_empty()
        {
            for copy in &first.pre_copies {
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &copy.source,
                        mip_level: copy.source_mip,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &copy.destination,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    copy.extent,
                );
            }
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("unbound dispatch"),
            timestamp_writes: timestamp_writes.take(),
        });
        let mut current_pipeline: Option<&wgpu::ComputePipeline> = None;
        let mut current_group: Option<&wgpu::BindGroup> = None;
        let mut first_in_pass = true;
        while let Some(&d) = iter.peek() {
            if !first_in_pass && !d.pre_copies.is_empty() {
                break;
            }
            first_in_pass = false;
            let _ = iter.next();
            if current_pipeline != Some(&d.pipeline) {
                pass.set_pipeline(&d.pipeline);
                current_pipeline = Some(&d.pipeline);
            }
            if current_group != Some(&d.bind_group) {
                pass.set_bind_group(0, &d.bind_group, &[]);
                current_group = Some(&d.bind_group);
            }
            match &d.indirect {
                Some((buffer, offset)) => pass.dispatch_workgroups_indirect(buffer, *offset),
                None => {
                    let [x, y, z] = d.groups;
                    pass.dispatch_workgroups(x, y, z);
                }
            }
        }
    }
}

/// Encodes a planned buffer copy.
pub(super) fn encode_copy(encoder: &mut wgpu::CommandEncoder, c: &BufferCopyOp) {
    encoder.copy_buffer_to_buffer(
        &c.source,
        c.source_offset,
        &c.destination,
        c.destination_offset,
        c.size,
    );
}

/// Extracts normalized bundle-relative compute shader lookup keys from an on-device path
/// (such as a randomized iOS Simulator/device container path
/// `<container>/<App>.app/Data/unbound/raw/<hash>.bin`), in lookup priority order.
pub(crate) fn precompiled_compute_bundle_keys(file: &str) -> Vec<String> {
    let slash = file.replace('\\', "/");
    let lower = slash.to_ascii_lowercase();
    let mut keys = Vec::new();
    let mut push = |candidate: String| {
        let c = candidate.trim_start_matches('/').to_string();
        if !c.is_empty() && !keys.iter().any(|k| k == &c) {
            keys.push(c);
        }
    };

    if let Some(idx) = lower.rfind("/data/unbound/") {
        let after_data = &lower[idx + "/data/".len()..];
        let after_unbound = &lower[idx + "/data/unbound/".len()..];
        push(after_unbound.to_string());
        push(after_data.to_string());
        push(lower[idx + 1..].to_string());
    } else if let Some(idx) = lower.rfind("/unbound/") {
        let after_unbound = &lower[idx + "/unbound/".len()..];
        push(after_unbound.to_string());
        push(lower[idx + 1..].to_string());
    }
    if let Some(idx) = lower.rfind("/raw/") {
        push(lower[idx + 1..].to_string());
    }
    keys
}

struct CachedResourcesJsonMap {
    path: std::path::PathBuf,
    len: u64,
    modified: Option<std::time::SystemTime>,
    by_raw_path: FxHashMap<String, String>,
}

fn resolve_packed_raw_compute_unity_path(file: &str) -> Option<String> {
    let slash = file.replace('\\', "/");
    let lower = slash.to_ascii_lowercase();
    let marker = "/unbound/raw/";
    let idx = lower.rfind(marker)?;
    let unbound_dir = std::path::Path::new(&slash[..idx + "/unbound".len()]);
    let raw_rel = &lower[idx + "/unbound/".len()..];
    let res_path = unbound_dir.join("resources.json");
    let meta = std::fs::metadata(&res_path).ok()?;
    let len = meta.len();
    let modified = meta.modified().ok();

    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<CachedResourcesJsonMap>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.as_ref()
            && cached.path == res_path
            && cached.len == len
            && cached.modified == modified
        {
            return cached.by_raw_path.get(raw_rel).cloned();
        }
    }

    let text = std::fs::read_to_string(&res_path).ok()?;
    let root: serde_json::Value = serde_json::from_str(&text).ok()?;
    let mut by_raw_path = FxHashMap::default();
    if let Some(assets) = root.get("assets").and_then(serde_json::Value::as_object) {
        for entry in assets.values() {
            if let (Some(raw_p), Some(unity_p)) = (
                entry.get("raw_path").and_then(serde_json::Value::as_str),
                entry.get("path").and_then(serde_json::Value::as_str),
            ) && !raw_p.is_empty()
                && !unity_p.is_empty()
            {
                by_raw_path.insert(
                    raw_p.replace('\\', "/").to_ascii_lowercase(),
                    unity_p.to_string(),
                );
            }
        }
    }
    let found = by_raw_path.get(raw_rel).cloned();
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(CachedResourcesJsonMap {
        path: res_path,
        len,
        modified,
        by_raw_path,
    });
    found
}

/// Looks up a precompiled compute kernel in `bundle`, normalizing randomized iOS/mobile
/// app-container paths (`<container>/Data/unbound/raw/<hash>.bin`) to bundle-relative keys
/// and resolving packed raw compute hashes via sibling `resources.json` when present.
pub(crate) fn lookup_precompiled_compute_kernel(
    bundle: &unbound_shaders::bundle::PrecompiledShaderIndex,
    file: &str,
    kernel: &str,
    keywords: &[String],
) -> Option<Arc<CompiledKernel>> {
    if let Some(hit) = bundle.lookup_compute(file, kernel, keywords) {
        return Some(hit);
    }
    for candidate in precompiled_compute_bundle_keys(file) {
        if let Some(hit) = bundle.lookup_compute(&candidate, kernel, keywords) {
            return Some(hit);
        }
    }
    if let Some(unity_path) = resolve_packed_raw_compute_unity_path(file)
        && let Some(hit) = bundle.lookup_compute(&unity_path, kernel, keywords)
    {
        return Some(hit);
    }
    None
}

#[cfg(test)]
mod tests {

    #[test]
    fn dispatch_slots_reuse_resources_when_order_rotates() {
        let mut pools: FxHashMap<usize, ReuseSlots<usize>> = FxHashMap::default();
        let mut allocations = 0;
        for frame in 1..=256 {
            for position in 0..256 {
                let resource = (position + frame as usize) % 256;
                let slot = pools
                    .entry(resource)
                    .or_default()
                    .claim(frame, frame, true, || {
                        allocations += 1;
                        resource
                    });
                assert_eq!(*slot, resource);
            }
        }
        assert_eq!(allocations, 256);
        assert_eq!(
            pools.values().map(|pool| pool.slots.len()).sum::<usize>(),
            256
        );
    }

    #[test]
    fn dispatch_slots_preserve_submission_contents_and_retire_idle_slots() {
        let mut pool = ReuseSlots::default();
        for index in 0..4 {
            assert_eq!(*pool.claim(1, 1, true, || index), index);
        }
        assert_eq!(*pool.claim(2, 2, true, || 99), 0);
        assert_eq!(*pool.claim(2, 2, false, || 99), 0);
        assert!(pool.retire(2));
        assert_eq!(pool.slots.len(), 1);
        assert!(!pool.retire(3));
    }

    #[test]
    fn dispatch_slots_bound_rotating_repetition_history() {
        let mut pools: FxHashMap<usize, ReuseSlots<()>> = FxHashMap::default();
        for frame in 1u64..=256 {
            let resource = frame as usize % 64;
            for _ in 0..64 {
                pools
                    .entry(resource)
                    .or_default()
                    .claim(frame, frame, true, || ());
            }
            let cutoff = frame.saturating_sub(BINDING_IDLE_FRAMES - 1);
            pools.retain(|_, pool| pool.retire(cutoff));
            assert!(
                pools.values().map(|pool| pool.slots.len()).sum::<usize>()
                    <= BINDING_IDLE_FRAMES as usize * 64
            );
        }
    }

    #[test]
    fn kernel_lookup_uses_names_and_formats_independently_of_property_order() {
        let mut cache = hashbrown::HashMap::new();
        cache.insert(
            KernelKey {
                file: "volume.compute".into(),
                kernel: "Fill".into(),
                keywords: vec!["QUALITY".into()],
                formats: vec![("Target".into(), "R32Float".into())],
            },
            17,
        );
        let keywords = vec![crate::protocol::PropName::from("QUALITY")];
        let first = vec![
            (
                crate::protocol::PropName::from("Bias"),
                PropertyValue::Float(1.0),
            ),
            (
                crate::protocol::PropName::from("Target"),
                PropertyValue::Image { handle: 3, mip: 0 },
            ),
        ];
        let second = vec![
            (
                crate::protocol::PropName::from("Target"),
                PropertyValue::Image { handle: 9, mip: 1 },
            ),
            (
                crate::protocol::PropName::from("Bias"),
                PropertyValue::Float(2.0),
            ),
        ];
        for (properties, index) in [(&first, 1), (&second, 0)] {
            let formats = [(index, "R32Float")];
            let lookup = KernelLookup {
                file: "volume.compute",
                kernel: "Fill",
                keywords: &keywords,
                formats: &formats,
                properties,
            };
            assert_eq!(cache.get(&lookup), Some(&17));
            let changed = [(index, "Rgba32Float")];
            assert_eq!(
                cache.get(&KernelLookup {
                    formats: &changed,
                    ..lookup
                }),
                None
            );
        }
    }
    use super::*;

    /// A kernel's RW texture of a normalized 16-bit format binds in that format, not RGBA8, so the
    /// bind group matches the texture the renderer stores.
    #[test]
    fn normalized_16_bit_storage_formats_round_trip() {
        use wgpu::TextureFormat as F;
        for (format, name) in [
            (F::R16Unorm, "R16Unorm"),
            (F::Rg16Unorm, "Rg16Unorm"),
            (F::Rgba16Unorm, "Rgba16Unorm"),
            (F::R16Snorm, "R16Snorm"),
            (F::Rg16Snorm, "Rg16Snorm"),
            (F::Rgba16Snorm, "Rgba16Snorm"),
            (F::Rgb10a2Uint, "Rgb10a2Uint"),
        ] {
            assert_eq!(storage_format_name(format), Some(name));
            assert_eq!(wgpu_storage_format(name), format);
        }
        // Every named format binds as itself.
        for format in [
            F::R8Unorm,
            F::Rg8Unorm,
            F::R16Float,
            F::R32Float,
            F::R32Uint,
            F::R32Sint,
            F::Rg16Float,
            F::Rg32Float,
            F::Rgba8Unorm,
            F::Rgba16Float,
            F::Rgba32Float,
            F::Rgb10a2Unorm,
            F::Rg11b10Ufloat,
        ] {
            let name = storage_format_name(format).unwrap();
            assert_eq!(wgpu_storage_format(name), format, "{name}");
            assert!(wgsl_storage_format_keyword(name).is_some(), "{name}");
        }
    }

    #[test]
    fn specialize_precompiled_kernel_rewrites_matching_storage_binding_only() {
        let base = Arc::new(CompiledKernel {
            wgsl: "@group(0) @binding(12)\nvar _Other: texture_storage_2d<rgba32float, write>;\n@group(0) @binding(13)\nvar _Out: texture_storage_2d<rgba32float, write>;\n".into(),
            entry: "main".into(),
            workgroup_size: [8, 8, 1],
            blocks: Vec::new(),
            resources: vec![
                unbound_shaders::compute::KernelResource {
                    name: "_Other".into(),
                    binding: 12,
                    kind: ResourceKind::StorageTexture {
                        dim: TextureDim::D2,
                        format: "Rgba32Float".into(),
                        write_only: true,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "_Out".into(),
                    binding: 13,
                    kind: ResourceKind::StorageTexture {
                        dim: TextureDim::D2,
                        format: "Rgba32Float".into(),
                        write_only: true,
                    },
                },
            ],
            keywords: Vec::new(),
        });
        let specialized =
            specialize_precompiled_kernel_formats(base, &[("_Out".into(), "Rgb10a2Unorm".into())]);
        assert!(
            specialized
                .wgsl
                .contains("var _Other: texture_storage_2d<rgba32float, write>;")
        );
        assert!(
            specialized
                .wgsl
                .contains("var _Out: texture_storage_2d<rgb10a2unorm, write>;")
        );
        match &specialized.resources[1].kind {
            ResourceKind::StorageTexture { format, .. } => assert_eq!(format, "Rgb10a2Unorm"),
            other => panic!("unexpected resource kind: {other:?}"),
        }
    }

    #[test]
    fn lookup_precompiled_compute_kernel_resolves_randomized_ios_container_paths() {
        use unbound_shaders::bundle::{
            PrecompiledComputeKernel, PrecompiledShaderBundle, PrecompiledShaderIndex,
        };

        let make_kernel = |file: &str, kernel: &str| PrecompiledComputeKernel {
            file: file.into(),
            kernel: kernel.into(),
            keywords: Vec::new(),
            compiled: CompiledKernel {
                wgsl: format!("// {file}::{kernel}"),
                entry: kernel.into(),
                workgroup_size: [8, 8, 1],
                blocks: Vec::new(),
                resources: Vec::new(),
                keywords: Vec::new(),
            },
        };

        let hash_raw = "0123456789abcdef0123456789abcdef";
        let hash_unbound = "fedcba9876543210fedcba9876543210";
        let hash_mapped = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let bundle = PrecompiledShaderIndex::from_bundle(PrecompiledShaderBundle {
            device: "Metal".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: Vec::new(),
            variants: Vec::new(),
            compute_kernels: vec![
                make_kernel(&format!("raw/{hash_raw}.bin"), "MainUploadScatterInstances"),
                make_kernel(
                    &format!("unbound/raw/{hash_unbound}.bin"),
                    "ScatterUpdateProbesMain",
                ),
                make_kernel(
                    "Packages/com.unity.render-pipelines.universal/Shaders/PostProcessing/OccluderDepthDownscale.compute",
                    "OccluderDepthDownscale",
                ),
            ],
        });

        // Randomized iOS Simulator and device container UUIDs must both resolve `raw/<hash>.bin`
        // and `unbound/raw/<hash>.bin` bundle keys.
        let sim_path = format!(
            "/Users/dev/Library/Developer/CoreSimulator/Devices/11111111-2222-3333-4444-555555555555/data/Containers/Bundle/Application/AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE/App.app/Data/unbound/raw/{hash_raw}.bin"
        );
        let device_path = format!(
            "/private/var/containers/Bundle/Application/99999999-8888-7777-6666-555555555555/App.app/Data/unbound/raw/{hash_raw}.bin"
        );
        let sim_hit = lookup_precompiled_compute_kernel(
            &bundle,
            &sim_path,
            "MainUploadScatterInstances",
            &[],
        )
        .expect("simulator container path should resolve raw/<hash>.bin");
        assert_eq!(sim_hit.entry, "MainUploadScatterInstances");
        let dev_hit = lookup_precompiled_compute_kernel(
            &bundle,
            &device_path,
            "MainUploadScatterInstances",
            &[],
        )
        .expect("device container path should resolve raw/<hash>.bin");
        assert_eq!(dev_hit.entry, "MainUploadScatterInstances");

        let unbound_prefixed_path = format!(
            "/var/containers/Bundle/Application/12345678-0000-0000-0000-000000000000/App.app/Data/unbound/raw/{hash_unbound}.bin"
        );
        let hit2 = lookup_precompiled_compute_kernel(
            &bundle,
            &unbound_prefixed_path,
            "ScatterUpdateProbesMain",
            &[],
        )
        .expect("container path should resolve unbound/raw/<hash>.bin");
        assert_eq!(hit2.entry, "ScatterUpdateProbesMain");

        // Packed iOS `Data/unbound/raw/<guid>.bin` mapped through sibling `resources.json` resolves
        // kernels indexed by their Unity asset path (`Packages/.../*.compute`).
        let temp_root =
            std::env::temp_dir().join(format!("unbound-render-ios-compute-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_root);
        let unbound_dir = temp_root.join("App.app/Data/unbound");
        std::fs::create_dir_all(unbound_dir.join("raw")).unwrap();
        std::fs::write(
            unbound_dir.join("resources.json"),
            serde_json::json!({
                "assets": {
                    hash_mapped: {
                        "path": "Packages/com.unity.render-pipelines.universal/Shaders/PostProcessing/OccluderDepthDownscale.compute",
                        "raw_path": format!("raw/{hash_mapped}.bin"),
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let mapped_raw = unbound_dir.join(format!("raw/{hash_mapped}.bin"));
        let mapped_hit = lookup_precompiled_compute_kernel(
            &bundle,
            &mapped_raw.to_string_lossy(),
            "OccluderDepthDownscale",
            &[],
        )
        .expect("packed raw compute path should resolve via sibling resources.json");
        assert_eq!(mapped_hit.entry, "OccluderDepthDownscale");
        let _ = std::fs::remove_dir_all(&temp_root);

        // Negative control: unknown raw hash or wrong kernel name returns None.
        assert!(
            lookup_precompiled_compute_kernel(
                &bundle,
                "/var/containers/Bundle/Application/UUID/App.app/Data/unbound/raw/deadbeef.bin",
                "MainUploadScatterInstances",
                &[],
            )
            .is_none()
        );
        assert!(
            lookup_precompiled_compute_kernel(&bundle, &sim_path, "NonExistentKernel", &[],)
                .is_none()
        );
    }

    fn validate_wgsl(source: &str) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|e| panic!("WGSL parse failed:\n{source}\nerror: {e}"));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("WGSL validation failed:\n{source}\nerror: {e:#}"));
    }

    #[test]
    fn emulate_rw_r32float_splits_binding_and_validates_with_naga() {
        // Matches Naga-emitted WGSL (`<r32float,read_write>` without spaces, helper function
        // referencing global `_DstDepth`, nested parens and comments).
        let wgsl = r#"
// Comment mentioning _DstDepth and @binding(0)
/* Nested /* comment _DstDepth */ */
@group(0) @binding(0)
var _DstDepth: texture_storage_2d<r32float,read_write>;

fn load_depth(coord: vec2<i32>) -> f32 {
    let p = textureLoad(_DstDepth, (coord + vec2<i32>(1, 0)));
    return p.x;
}

@compute @workgroup_size(8, 8, 1)
fn OccluderDepthDownscale(@builtin(global_invocation_id) id: vec3<u32>) {
    let dim = textureDimensions(_DstDepth);
    let c = vec2<i32>(i32(id.x), i32(id.y));
    let a = load_depth(c);
    let b = textureLoad(_DstDepth, vec2<i32>(c.x, c.y + 1),).x;
    if (u32(c.x) < dim.x) {
        textureStore(_DstDepth, c + vec2<i32>(4, 0), vec4<f32>(min(a, b), 0.0, 0.0, 0.0));
    }
}
"#;
        let kernel = Arc::new(CompiledKernel {
            wgsl: wgsl.into(),
            entry: "OccluderDepthDownscale".into(),
            workgroup_size: [8, 8, 1],
            blocks: Vec::new(),
            resources: vec![unbound_shaders::compute::KernelResource {
                name: "_DstDepth".into(),
                binding: 0,
                kind: ResourceKind::StorageTexture {
                    dim: TextureDim::D2,
                    format: "R32Float".into(),
                    write_only: false,
                },
            }],
            keywords: Vec::new(),
        });

        // Control: when ReadWrite is supported, kernel is untouched and no emulation is recorded.
        let (native, native_em) = emulate_unsupported_rw_storage_textures(
            "OccluderDepthDownscale",
            kernel.clone(),
            crate::resources::StorageTextureCaps::ALL,
        )
        .expect("native ReadWrite should succeed");
        assert!(native_em.is_empty());
        assert_eq!(native.wgsl, wgsl);

        // Emulated path (TierNone: WriteOnly supported, ReadWrite unsupported).
        let (rewritten, emulated) = emulate_unsupported_rw_storage_textures(
            "OccluderDepthDownscale",
            kernel,
            crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
        )
        .expect("R32Float ReadWrite emulation should succeed");
        assert_eq!(emulated.len(), 1);
        assert_eq!(emulated[0].resource_index, 0);
        assert_eq!(emulated[0].write_binding, 0);
        assert_eq!(emulated[0].read_binding, 1);
        assert_eq!(emulated[0].format, wgpu::TextureFormat::R32Float);
        assert_eq!(emulated[0].dim, TextureDim::D2);
        match &rewritten.resources[0].kind {
            ResourceKind::StorageTexture { write_only, .. } => assert!(*write_only),
            other => panic!("unexpected kind: {other:?}"),
        }
        assert!(
            rewritten
                .wgsl
                .contains("texture_storage_2d<r32float,write>")
        );
        assert!(rewritten.wgsl.contains("@binding(1)"));
        assert!(rewritten.wgsl.contains("texture_2d<f32>"));
        assert!(!rewritten.wgsl.contains("read_write"));
        validate_wgsl(&rewritten.wgsl);
    }

    #[test]
    fn emulate_rw_downgrades_write_only_when_no_loads_and_handles_array_3d_and_int() {
        // 1. Unused-load read_write downgrades cleanly to write without allocating a read binding.
        let write_only_wgsl = r#"
@binding(2) @group(0)
var _Out: texture_storage_2d<r32float, read_write>;
@compute @workgroup_size(1, 1, 1)
fn main() {
    let dims = textureDimensions(_Out);
    textureStore(_Out, vec2<i32>(0, 0), vec4<f32>(f32(dims.x), 0.0, 0.0, 1.0));
}
"#;
        let wo_kernel = Arc::new(CompiledKernel {
            wgsl: write_only_wgsl.into(),
            entry: "main".into(),
            workgroup_size: [1, 1, 1],
            blocks: Vec::new(),
            resources: vec![unbound_shaders::compute::KernelResource {
                name: "_Out".into(),
                binding: 2,
                kind: ResourceKind::StorageTexture {
                    dim: TextureDim::D2,
                    format: "R32Float".into(),
                    write_only: false,
                },
            }],
            keywords: Vec::new(),
        });
        let (downgraded, em) = emulate_unsupported_rw_storage_textures(
            "main",
            wo_kernel,
            crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
        )
        .expect("unused-load read_write should downgrade to write");
        assert!(em.is_empty(), "no synthetic read binding needed");
        assert!(
            downgraded
                .wgsl
                .contains("texture_storage_2d<r32float, write>")
        );
        validate_wgsl(&downgraded.wgsl);

        // 2. 2DArray R32Uint + 3D R32Sint in one shader with existing block binding 3.
        let multi_wgsl = r#"
@group(0) @binding(0) var _Arr: texture_storage_2d_array<r32uint, read_write>;
@group(0) @binding(1) var _Vol: texture_storage_3d<r32sint, read_write>;
struct Params { offset: u32 }
@group(0) @binding(3) var<uniform> params: Params;
@compute @workgroup_size(1, 1, 1)
fn main() {
    let u = textureLoad(_Arr, vec2<i32>(0, 0), 1);
    let s = textureLoad(_Vol, vec3<i32>(0, 0, 0));
    let layers = textureNumLayers(_Arr);
    textureStore(_Arr, vec2<i32>(0, 0), 1, u + vec4<u32>(params.offset + layers));
    textureStore(_Vol, vec3<i32>(0, 0, 0), s + vec4<i32>(1));
}
"#;
        let multi_kernel = Arc::new(CompiledKernel {
            wgsl: multi_wgsl.into(),
            entry: "main".into(),
            workgroup_size: [1, 1, 1],
            blocks: vec![unbound_shaders::compute::UniformBlock {
                name: "Params".into(),
                binding: 3,
                size: 16,
                uniforms: Vec::new(),
            }],
            resources: vec![
                unbound_shaders::compute::KernelResource {
                    name: "_Arr".into(),
                    binding: 0,
                    kind: ResourceKind::StorageTexture {
                        dim: TextureDim::D2Array,
                        format: "R32Uint".into(),
                        write_only: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "_Vol".into(),
                    binding: 1,
                    kind: ResourceKind::StorageTexture {
                        dim: TextureDim::D3,
                        format: "R32Sint".into(),
                        write_only: false,
                    },
                },
            ],
            keywords: Vec::new(),
        });
        let (multi_out, multi_em) = emulate_unsupported_rw_storage_textures(
            "main",
            multi_kernel,
            crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
        )
        .expect("multi-resource emulation should succeed");
        assert_eq!(multi_em.len(), 2);
        assert_eq!(multi_em[0].read_binding, 4);
        assert_eq!(multi_em[1].read_binding, 5);
        assert!(multi_out.wgsl.contains("texture_2d_array<u32>"));
        assert!(multi_out.wgsl.contains("texture_3d<i32>"));
        validate_wgsl(&multi_out.wgsl);
    }

    #[test]
    fn emulate_rw_rejects_unsupported_write_format_and_helper_param_reference() {
        let helper_wgsl = r#"
@group(0) @binding(0) var _Tex: texture_storage_2d<r32float, read_write>;
fn helper(t: texture_storage_2d<r32float, read_write>) -> f32 {
    return textureLoad(t, vec2<i32>(0, 0)).x;
}
@compute @workgroup_size(1, 1, 1)
fn main() {
    let v = helper(_Tex);
    textureStore(_Tex, vec2<i32>(0, 0), vec4<f32>(v, 0.0, 0.0, 1.0));
}
"#;
        let kernel = Arc::new(CompiledKernel {
            wgsl: helper_wgsl.into(),
            entry: "main".into(),
            workgroup_size: [1, 1, 1],
            blocks: Vec::new(),
            resources: vec![unbound_shaders::compute::KernelResource {
                name: "_Tex".into(),
                binding: 0,
                kind: ResourceKind::StorageTexture {
                    dim: TextureDim::D2,
                    format: "R32Float".into(),
                    write_only: false,
                },
            }],
            keywords: Vec::new(),
        });
        let err = emulate_unsupported_rw_storage_textures(
            "main",
            kernel.clone(),
            crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
        )
        .expect_err("passing storage texture to user function must fail cleanly");
        assert!(err.contains("helper"), "unexpected error: {err}");

        let err_wo = emulate_unsupported_rw_storage_textures(
            "main",
            kernel,
            crate::resources::StorageTextureCaps::NONE,
        )
        .expect_err("format lacking write-only support must fail cleanly");
        assert!(
            err_wo.contains("does not support storage write access"),
            "unexpected error: {err_wo}"
        );
    }

    #[test]
    fn storage_texture_caps_and_r32float_rw_emulation_gpu_roundtrip() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) =
            crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            }))
        else {
            return;
        };
        let features =
            adapter.features() & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        let Ok((device, queue)) =
            crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("rw storage emulation test"),
                required_features: features,
                required_limits: adapter.limits(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            }))
        else {
            return;
        };

        // 1. StorageTextureCaps::query must match wgpu's R32Float WriteOnly capability.
        let queried = crate::resources::StorageTextureCaps::query(&adapter, &device);
        assert!(
            queried.supports_write_only(wgpu::TextureFormat::R32Float),
            "adapter must report WriteOnly storage support for R32Float"
        );
        assert!(
            !queried.supports_write_only(wgpu::TextureFormat::Rgba8UnormSrgb),
            "sRGB format must never report storage support"
        );

        // 2. Build a multi-pass R32Float depth-pyramid-like kernel under simulated TierNone
        // (WriteOnly supported, ReadWrite unsupported) and verify bit-exact GPU execution across
        // two back-to-back dispatches in one `encode_batch`!
        // Layout: 8x1 R32Float texture:
        //   Input texels [0..4] = [0.25, 0.75, 0.50, 0.125]
        //   Pass 1 (step=0): reads [0,1] -> writes min=0.25 to [4]; reads [2,3] -> writes min=0.125 to [5]
        //   Pass 2 (step=1): reads [4,5] -> writes min=0.125 to [6]
        let wgsl = r#"
@group(0) @binding(0) var _DstDepth: texture_storage_2d<r32float,read_write>;
struct Params { src_x: u32, dst_x: u32, count: u32, _pad: u32 }
@group(0) @binding(1) var<uniform> params: Params;

@compute @workgroup_size(4, 1, 1)
fn Downscale(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.count) {
        return;
    }
    let sx = i32(params.src_x + id.x * 2u);
    let a = textureLoad(_DstDepth, vec2<i32>(sx, 0)).x;
    let b = textureLoad(_DstDepth, vec2<i32>(sx + 1, 0)).x;
    textureStore(_DstDepth, vec2<i32>(i32(params.dst_x + id.x), 0), vec4<f32>(min(a, b), 0.0, 0.0, 1.0));
}
"#;
        let compiled = Arc::new(CompiledKernel {
            wgsl: wgsl.into(),
            entry: "Downscale".into(),
            workgroup_size: [4, 1, 1],
            blocks: vec![unbound_shaders::compute::UniformBlock {
                name: "Params".into(),
                binding: 1,
                size: 16,
                uniforms: Vec::new(),
            }],
            resources: vec![unbound_shaders::compute::KernelResource {
                name: "_DstDepth".into(),
                binding: 0,
                kind: ResourceKind::StorageTexture {
                    dim: TextureDim::D2,
                    format: "R32Float".into(),
                    write_only: false,
                },
            }],
            keywords: Vec::new(),
        });

        let gpu = build_kernel_gpu(
            &device,
            crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
            None,
            "DepthPyramid.compute",
            "Downscale",
            compiled.clone(),
        )
        .expect("emulated R32Float ReadWrite kernel must build cleanly under TierNone caps");
        assert_eq!(gpu.emulated_rw.len(), 1);
        assert_eq!(gpu.emulated_rw[0].read_binding, 2);

        // Negative control: build_kernel_gpu returns Err cleanly (no wgpu panic) when WriteOnly is absent.
        let err = build_kernel_gpu(
            &device,
            crate::resources::StorageTextureCaps::NONE,
            None,
            "DepthPyramid.compute",
            "Downscale",
            compiled,
        )
        .err()
        .expect("missing WriteOnly support must return Err cleanly");
        assert!(err.contains("does not support storage write access"));

        // Upload initial R32Float data and run two chained emulated dispatches in one `encode_batch`.
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r32f rw test target"),
            size: wgpu::Extent3d {
                width: 8,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let initial: [f32; 8] = [0.25, 0.75, 0.50, 0.125, 9.0, 9.0, 9.0, 9.0];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&initial),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(32),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 8,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let storage_view = tex.create_view(&wgpu::TextureViewDescriptor {
            format: Some(wgpu::TextureFormat::R32Float),
            usage: Some(wgpu::TextureUsages::STORAGE_BINDING),
            base_mip_level: 0,
            mip_level_count: Some(1),
            ..Default::default()
        });

        let mut cache = BindingCache::default();
        let (scratch_tex, scratch_view) = cache.acquire_rw_scratch(
            &device,
            &tex,
            0,
            8,
            1,
            1,
            wgpu::TextureFormat::R32Float,
            TextureDim::D2,
        );
        // Second acquire for the same key must reuse the exact same scratch texture (zero allocs).
        let (scratch_tex_2, _) = cache.acquire_rw_scratch(
            &device,
            &tex,
            0,
            8,
            1,
            1,
            wgpu::TextureFormat::R32Float,
            TextureDim::D2,
        );
        assert_eq!(scratch_tex, scratch_tex_2);

        let make_dispatch = |src_x: u32, dst_x: u32, count: u32| {
            let params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("params"),
                contents: bytemuck::cast_slice(&[src_x, dst_x, count, 0u32]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("emulated rw bg"),
                layout: &gpu.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&storage_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: params_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&scratch_view),
                    },
                ],
            });
            DispatchOp {
                pipeline: gpu.pipeline.clone(),
                bind_group: bg,
                groups: [1, 1, 1],
                indirect: None,
                pre_copies: vec![RwReadCopyOp {
                    source: tex.clone(),
                    source_mip: 0,
                    destination: scratch_tex.clone(),
                    extent: wgpu::Extent3d {
                        width: 8,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                }],
            }
        };

        let ops = [make_dispatch(0, 4, 2), make_dispatch(4, 6, 1)];
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("r32f readback"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("r32f rw test"),
        });
        encode_batch(&mut encoder, ops.iter(), None);
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 8,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let slice = readback.slice(..32);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let validation_err = crate::device::block_on(scope.pop());
        assert!(
            validation_err.is_none(),
            "unexpected wgpu validation error: {validation_err:?}"
        );
        let data = slice.get_mapped_range().unwrap();
        let floats: &[f32] = bytemuck::cast_slice(&data);
        assert_eq!(floats[4], 0.25, "pass 1 min(0.25, 0.75)");
        assert_eq!(floats[5], 0.125, "pass 1 min(0.50, 0.125)");
        assert_eq!(
            floats[6], 0.125,
            "pass 2 chained min(pass1[4], pass1[5]) must see updated pass 1 results"
        );
        drop(data);
        readback.unmap();

        // Release texture evicts the cached scratch texture cleanly.
        cache.release_texture(&tex);
        assert!(cache.rw_scratch.is_empty());
    }

    #[test]
    fn build_program_gpu_rejects_unsupported_rw_storage_texture_without_panic() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) =
            crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            }))
        else {
            return;
        };
        let Ok((device, _queue)) =
            crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        else {
            return;
        };
        let main_tex_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("main tex"),
            entries: &[],
        });
        let program = unbound_shaders::Compiled {
            vertex: "@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }"
                .into(),
            fragment: "@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }"
                .into(),
            vertex_entry: "vs".into(),
            fragment_entry: "fs".into(),
            uniforms: Vec::new(),
            instanced_properties: Vec::new(),
            mesh_instance_stride: None,
            mesh_instance_uniform_scaling: false,
            mesh_instance_max_count: None,
            uniform_size: 0,
            uniform_bindings: Vec::new(),
            textures: Vec::new(),
            texture_dims: Vec::new(),
            main_texture: false,
            keywords: Vec::new(),
            texture_slots: Vec::new(),
            texture_aliases: Vec::new(),
            blocks: Vec::new(),
            buffers: Vec::new(),
            storage_textures: vec![unbound_shaders::StorageTextureSlot {
                name: "_RwTex".into(),
                dim: TextureDim::D2,
                format: "R32Float".into(),
                write_only: false,
                register: 0,
            }],
            extra_vertex_inputs: false,
            vertex_inputs: false,
            framebuffer_fetch: 0,
            native_stages: None,
            native_fragment_outputs: 1,
            native_fragment_output_kinds: Vec::new(),
            fragment_without_depth: None,
        };
        let mut placeholder = None;
        let err = crate::compiled::build_program_gpu(
            &device,
            crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
            "Test/RwFrag",
            Arc::new(program),
            true,
            &main_tex_layout,
            &mut placeholder,
        )
        .err()
        .expect(
            "fragment shader requiring unsupported ReadWrite storage texture must fail cleanly",
        );
        assert!(err.contains("_RwTex"), "unexpected error: {err}");
        assert!(err.contains("read-write"), "unexpected error: {err}");
    }

    #[test]
    fn non_filtering_bindings_analysis_and_r32float_gather_gpu_roundtrip() {
        // 1. Control: a sampler shared between textureGather and textureSampleLevel must remain
        // Filtering, keeping both textures filterable so wgpu never rejects the pipeline layout.
        let shared_wgsl = r#"
@group(0) @binding(0) var _Depth: texture_2d<f32>;
@group(0) @binding(1) var _Color: texture_2d<f32>;
@group(0) @binding(2) var s_linear_clamp: sampler;
@group(0) @binding(3) var _LoadOnly: texture_2d<f32>;
@compute @workgroup_size(1, 1, 1)
fn main() {
    let g = textureGather(0, _Depth, s_linear_clamp, vec2<f32>(0.5, 0.5));
    let c = textureSampleLevel(_Color, s_linear_clamp, vec2<f32>(0.5, 0.5), 0.0);
    let l = textureLoad(_LoadOnly, vec2<i32>(0, 0), 0);
    _ = g + c + l;
}
"#;
        let shared_compiled = CompiledKernel {
            wgsl: shared_wgsl.into(),
            entry: "main".into(),
            workgroup_size: [1, 1, 1],
            blocks: Vec::new(),
            resources: vec![
                unbound_shaders::compute::KernelResource {
                    name: "_Depth".into(),
                    binding: 0,
                    kind: ResourceKind::Texture {
                        dim: TextureDim::D2,
                        sample: "float".into(),
                        multisampled: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "_Color".into(),
                    binding: 1,
                    kind: ResourceKind::Texture {
                        dim: TextureDim::D2,
                        sample: "float".into(),
                        multisampled: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "s_linear_clamp".into(),
                    binding: 2,
                    kind: ResourceKind::Sampler {
                        texture: None,
                        comparison: false,
                        unfiltered: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "_LoadOnly".into(),
                    binding: 3,
                    kind: ResourceKind::Texture {
                        dim: TextureDim::D2,
                        sample: "float".into(),
                        multisampled: false,
                    },
                },
            ],
            keywords: Vec::new(),
        };
        let (filt, non_filt_samp) = analyze_non_filtering_bindings(&shared_compiled);
        assert_eq!(
            filt,
            vec![true, true, false, false],
            "_LoadOnly is non-filterable while _Depth/_Color stay filterable due to shared linear sampler"
        );
        assert_eq!(non_filt_samp, vec![false, false, false, false]);

        // 1b. Inline point sampler (`sampler_PointClamp` with `texture: Some("PointClamp")` as
        // reflected by `unbound-shaders`) lowers `textureSampleLevel` to non-filterable, while a
        // negative control with a matching `_PointClamp` texture resource keeps both filtering.
        let inline_point_wgsl = r#"
@group(0) @binding(0) var _Src: texture_2d<f32>;
@group(0) @binding(1) var sampler_PointClamp: sampler;
@group(0) @binding(2) var _Mixed: texture_2d<f32>;
@group(0) @binding(3) var sampler_LinearClamp: sampler;
@compute @workgroup_size(1, 1, 1)
fn main() {
    let a = textureSampleLevel(_Src, sampler_PointClamp, vec2<f32>(0.5, 0.5), 0.0);
    let b = textureSampleLevel(_Mixed, sampler_PointClamp, vec2<f32>(0.5, 0.5), 0.0);
    let c = textureSampleLevel(_Mixed, sampler_LinearClamp, vec2<f32>(0.5, 0.5), 0.0);
    _ = a + b + c;
}
"#;
        let inline_point_compiled = CompiledKernel {
            wgsl: inline_point_wgsl.into(),
            entry: "main".into(),
            workgroup_size: [1, 1, 1],
            blocks: Vec::new(),
            resources: vec![
                unbound_shaders::compute::KernelResource {
                    name: "_Src".into(),
                    binding: 0,
                    kind: ResourceKind::Texture {
                        dim: TextureDim::D2,
                        sample: "float".into(),
                        multisampled: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "sampler_PointClamp".into(),
                    binding: 1,
                    kind: ResourceKind::Sampler {
                        texture: Some("PointClamp".into()),
                        comparison: false,
                        unfiltered: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "_Mixed".into(),
                    binding: 2,
                    kind: ResourceKind::Texture {
                        dim: TextureDim::D2,
                        sample: "float".into(),
                        multisampled: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "sampler_LinearClamp".into(),
                    binding: 3,
                    kind: ResourceKind::Sampler {
                        texture: Some("LinearClamp".into()),
                        comparison: false,
                        unfiltered: false,
                    },
                },
            ],
            keywords: Vec::new(),
        };
        let (pt_filt, pt_non_filt_samp) = analyze_non_filtering_bindings(&inline_point_compiled);
        assert_eq!(
            pt_filt,
            vec![false, false, true, false],
            "_Src sampled only with inline sampler_PointClamp lowers to non-filterable; _Mixed stays filterable"
        );
        assert_eq!(pt_non_filt_samp, vec![false, true, false, false]);

        // Negative control: if a texture named `_PointClamp` exists in the kernel, `sampler_PointClamp`
        // pairs with that texture's runtime sampler state and must NOT be treated as inline point.
        let paired_point_wgsl = r#"
@group(0) @binding(0) var _PointClamp: texture_2d<f32>;
@group(0) @binding(1) var sampler_PointClamp: sampler;
@compute @workgroup_size(1, 1, 1)
fn main() {
    let a = textureSampleLevel(_PointClamp, sampler_PointClamp, vec2<f32>(0.5, 0.5), 0.0);
    _ = a;
}
"#;
        let paired_point_compiled = CompiledKernel {
            wgsl: paired_point_wgsl.into(),
            entry: "main".into(),
            workgroup_size: [1, 1, 1],
            blocks: Vec::new(),
            resources: vec![
                unbound_shaders::compute::KernelResource {
                    name: "_PointClamp".into(),
                    binding: 0,
                    kind: ResourceKind::Texture {
                        dim: TextureDim::D2,
                        sample: "float".into(),
                        multisampled: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "sampler_PointClamp".into(),
                    binding: 1,
                    kind: ResourceKind::Sampler {
                        texture: Some("PointClamp".into()),
                        comparison: false,
                        unfiltered: false,
                    },
                },
            ],
            keywords: Vec::new(),
        };
        let (paired_filt, paired_non_filt_samp) =
            analyze_non_filtering_bindings(&paired_point_compiled);
        assert_eq!(paired_filt, vec![true, false]);
        assert_eq!(paired_non_filt_samp, vec![false, false]);

        // 2. Real GPU test on a device WITHOUT FLOAT32_FILTERABLE: gather + load R32Float.
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) =
            crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            }))
        else {
            return;
        };
        // Deliberately request NO FLOAT32_FILTERABLE to replicate iOS Simulator / baseline Metal.
        let Ok((device, queue)) =
            crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("non-filterable r32f gather test"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
            }))
        else {
            return;
        };
        assert!(
            !device
                .features()
                .contains(wgpu::Features::FLOAT32_FILTERABLE)
        );

        let wgsl = r#"
@group(0) @binding(0) var _SrcDepth: texture_2d<f32>;
@group(0) @binding(1) var _DepthPyramid: texture_2d<f32>;
@group(0) @binding(2) var s_linear_clamp_sampler: sampler;
@group(0) @binding(3) var<storage, read_write> _Out: array<f32, 5>;

@compute @workgroup_size(1, 1, 1)
fn GatherTest() {
    let g = textureGather(0, _DepthPyramid, s_linear_clamp_sampler, vec2<f32>(0.5, 0.5));
    let l = textureLoad(_SrcDepth, vec2<i32>(1, 0), 0).x;
    _Out[0] = g.x;
    _Out[1] = g.y;
    _Out[2] = g.z;
    _Out[3] = g.w;
    _Out[4] = l;
}
"#;
        let compiled = Arc::new(CompiledKernel {
            wgsl: wgsl.into(),
            entry: "GatherTest".into(),
            workgroup_size: [1, 1, 1],
            blocks: Vec::new(),
            resources: vec![
                unbound_shaders::compute::KernelResource {
                    name: "_SrcDepth".into(),
                    binding: 0,
                    kind: ResourceKind::Texture {
                        dim: TextureDim::D2,
                        sample: "float".into(),
                        multisampled: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "_DepthPyramid".into(),
                    binding: 1,
                    kind: ResourceKind::Texture {
                        dim: TextureDim::D2,
                        sample: "float".into(),
                        multisampled: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "s_linear_clamp_sampler".into(),
                    binding: 2,
                    kind: ResourceKind::Sampler {
                        texture: None,
                        comparison: false,
                        unfiltered: false,
                    },
                },
                unbound_shaders::compute::KernelResource {
                    name: "_Out".into(),
                    binding: 3,
                    kind: ResourceKind::Buffer { read_only: false },
                },
            ],
            keywords: Vec::new(),
        });

        let gpu = build_kernel_gpu(
            &device,
            crate::resources::StorageTextureCaps::WRITE_ONLY_ALL,
            None,
            "OcclusionTest.compute",
            "GatherTest",
            compiled,
        )
        .expect("gather-only + load-only R32Float kernel must build without FLOAT32_FILTERABLE");
        assert_eq!(gpu.filterable_textures, vec![false, false, false, false]);
        assert_eq!(gpu.non_filtering_samplers, vec![false, false, true, false]);

        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r32f gather source"),
            size: wgpu::Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // Row 0: [0.25, 0.50], Row 1: [0.75, 1.00]
        let mut row_bytes = vec![0u8; 256 * 2];
        row_bytes[0..8].copy_from_slice(bytemuck::cast_slice(&[0.25f32, 0.50f32]));
        row_bytes[256..264].copy_from_slice(bytemuck::cast_slice(&[0.75f32, 1.00f32]));
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &row_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(2),
            },
            wgpu::Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("non-filtering gather sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let out_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gather out"),
            size: 20,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gather readback"),
            size: 20,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("r32f gather bg"),
            layout: &gpu.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: out_buf.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&out_buf, 0, &readback, 0, 20);
        queue.submit(Some(encoder.finish()));

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let validation_err = crate::device::block_on(scope.pop());
        assert!(
            validation_err.is_none(),
            "unexpected wgpu validation error: {validation_err:?}"
        );
        let data = slice.get_mapped_range().unwrap();
        let floats: &[f32] = bytemuck::cast_slice(&data);
        let mut gathered = [floats[0], floats[1], floats[2], floats[3]];
        gathered.sort_by(|a, b| a.total_cmp(b));
        assert_eq!(gathered, [0.25, 0.50, 0.75, 1.00]);
        assert_eq!(floats[4], 0.50, "textureLoad at (1, 0)");
        drop(data);
        readback.unmap();
    }

    #[test]
    fn validate_buffer_size_guards_against_overflow_and_device_limit() {
        assert_eq!(validate_buffer_size(0, 256), Some(4));
        assert_eq!(validate_buffer_size(1, 256), Some(4));
        assert_eq!(validate_buffer_size(5, 256), Some(8));
        assert_eq!(validate_buffer_size(256, 256), Some(256));
        assert_eq!(validate_buffer_size(257, 256), None);
        assert_eq!(validate_buffer_size(u64::MAX, u64::MAX), None);
        assert_eq!(validate_buffer_size(u64::MAX - 2, u64::MAX), None);
    }

    fn make_test_renderer() -> Option<(UnityRenderer, std::sync::MutexGuard<'static, ()>)> {
        let guard = crate::gpu_test_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
        });
        let adapter =
            crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            }))
            .ok()?;
        let (device, queue) =
            crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .ok()?;
        let resolver = crate::materials::Resolver::new(crate::shaderlab::ShaderIndex::scan(&[]));
        let compiled = crate::compiled::CompiledPrograms::new(None);
        let presented = Arc::new(std::sync::Mutex::new(None));
        let conventions =
            crate::executor::DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
        Some((
            UnityRenderer::new(
                adapter,
                device,
                queue,
                resolver,
                compiled,
                presented,
                conventions,
                true,
                None,
            ),
            guard,
        ))
    }

    #[test]
    fn create_buffer_exceeding_max_buffer_size_skips_cleanly_without_panicking() {
        let Some((mut renderer, _gpu_lock)) = make_test_renderer() else {
            return;
        };
        let max_size = renderer.gpu.device.limits().max_buffer_size;

        // Oversized buffer request (including u64::MAX) must NOT panic inside the render thread.
        renderer.create_buffer(7001, max_size.saturating_add(4), buffer::STRUCTURED);
        assert!(
            !renderer.resources.buffers.contains_key(&7001),
            "oversized buffer must be skipped cleanly"
        );
        renderer.create_buffer(7002, u64::MAX, buffer::CONSTANT);
        assert!(
            !renderer.resources.buffers.contains_key(&7002),
            "overflowing buffer size must be skipped cleanly"
        );

        // Control: normal buffer still creates cleanly.
        renderer.create_buffer(7003, 64, buffer::CONSTANT);
        assert!(renderer.resources.buffers.contains_key(&7003));
        assert_eq!(renderer.resources.buffers[&7003].size, 64);
    }

    #[test]
    fn depth_copy_group_caches_by_layout_and_view_and_evicts_on_release() {
        let Some((renderer, _gpu_lock)) = make_test_renderer() else {
            return;
        };
        let device = &renderer.gpu.device;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("depth copy test layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth copy test tex"),
            size: wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());

        let mut cache = BindingCache::default();
        cache.frame(1);
        let bg1 = cache.depth_copy_group(device, &layout, &view);
        assert_eq!(cache.depth_copy_groups.len(), 1);
        cache.frame(2);
        let bg2 = cache.depth_copy_group(device, &layout, &view);
        assert_eq!(bg1, bg2, "repeated depth copy must reuse cached BindGroup");
        assert_eq!(cache.depth_copy_groups.len(), 1);

        // Releasing the backing texture must evict its cached depth copy bind group.
        cache.release_texture(&tex);
        assert!(cache.depth_copy_groups.is_empty());

        // Idle retirement after BINDING_IDLE_FRAMES also bounds retained groups.
        let _bg3 = cache.depth_copy_group(device, &layout, &view);
        assert_eq!(cache.depth_copy_groups.len(), 1);
        cache.frame(2 + BINDING_IDLE_FRAMES);
        assert!(cache.depth_copy_groups.is_empty());
    }

    #[test]
    fn copy_buffer_to_constant_uses_cpu_fast_path_and_lazy_gpu_sync() {
        let Some((mut renderer, _gpu_lock)) = make_test_renderer() else {
            return;
        };

        // Create two CONSTANT buffers (101, 102) and one GPU-only STRUCTURED buffer (103).
        renderer.create_buffer(101, 16, buffer::CONSTANT);
        renderer.create_buffer(102, 16, buffer::CONSTANT);
        renderer.create_buffer(103, 16, buffer::STRUCTURED);

        let mut passes = Vec::new();
        let mut open = false;
        let cpu_bytes = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let gpu_bytes = [42u8; 16];
        renderer.write_buffer_staged(101, 0, &cpu_bytes, &mut passes, &mut open);
        renderer.write_buffer_staged(103, 0, &gpu_bytes, &mut passes, &mut open);

        // 1. CopyBuffer from CPU-shadowed 101 -> 102: zero dirty mark, shadow updated immediately!
        let mut batch = crate::commands::CommandBatch::default();
        batch.push(crate::commands::Command::CopyBuffer {
            source: 101,
            source_offset: 0,
            destination: 102,
            destination_offset: 0,
            size: 16,
        });
        renderer.execute(batch);
        assert!(
            !renderer.shaders.compute_bindings.has_dirty_shadow_buffers(),
            "CPU-shadowed CopyBuffer must not mark dirty or require GPU readback"
        );
        assert_eq!(
            renderer.resources.buffers[&102].shadow.as_deref(),
            Some(&cpu_bytes[..])
        );

        // 2. CopyBuffer from GPU-only 103 -> 102: marks 102 dirty lazily without eager readback.
        let mut batch = crate::commands::CommandBatch::default();
        batch.push(crate::commands::Command::CopyBuffer {
            source: 103,
            source_offset: 0,
            destination: 102,
            destination_offset: 0,
            size: 16,
        });
        renderer.execute(batch);
        assert!(
            renderer.shaders.compute_bindings.is_shadow_dirty(102),
            "GPU-only CopyBuffer must defer synchronization until draw"
        );

        // Unrelated draw that does NOT bind 102 must NOT flush or clear 102's dirty state.
        renderer.sync_dirty_shadow_buffers_for_draw(0, &[], &mut passes, &mut open);
        assert!(
            renderer.shaders.compute_bindings.is_shadow_dirty(102),
            "unrelated draw must not trigger readback for unbound dirty buffer"
        );

        // Draw that DOES bind 102 lazily syncs the shadow to the GPU bytes and clears dirty state.
        let prop = PropName::intern("_TestCB");
        renderer.sync_dirty_shadow_buffers_for_draw(
            0,
            &[(prop, PropertyValue::Buffer(102))],
            &mut passes,
            &mut open,
        );
        assert!(!renderer.shaders.compute_bindings.has_dirty_shadow_buffers());
        assert_eq!(
            renderer.resources.buffers[&102].shadow.as_deref(),
            Some(&gpu_bytes[..])
        );
    }
}
