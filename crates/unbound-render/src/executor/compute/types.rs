use crate::protocol::{PropName, owned::PropertyValue};
use std::sync::Arc;
use unbound_shaders::{TextureDim, compute::CompiledKernel};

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
pub(in crate::executor) struct RwReadCopyOp {
    pub(in crate::executor) source: wgpu::Texture,
    pub(in crate::executor) source_mip: u32,
    pub(in crate::executor) destination: wgpu::Texture,
    pub(in crate::executor) extent: wgpu::Extent3d,
}

pub struct DispatchOp {
    pub(in crate::executor) pipeline: wgpu::ComputePipeline,
    pub(in crate::executor) bind_group: wgpu::BindGroup,
    pub(in crate::executor) groups: [u32; 3],
    /// Group counts read on the GPU: the arguments buffer and a byte offset.
    pub(in crate::executor) indirect: Option<(wgpu::Buffer, u64)>,
    /// Pre-dispatch snapshot copies for emulated `read_write` storage textures (empty on devices
    /// with native `STORAGE_READ_WRITE` support).
    pub(in crate::executor) pre_copies: Vec<RwReadCopyOp>,
}

/// A copy between buffers (or from a buffer's counter), encoded in order with the passes.
pub struct BufferCopyOp {
    pub(super) source: wgpu::Buffer,
    pub(super) source_offset: u64,
    pub(super) destination: wgpu::Buffer,
    pub(super) destination_offset: u64,
    pub(super) size: u64,
}

/// The suffix of the int property holding the byte offset a constant buffer bound by a cbuffer's
/// name is read from (`ComputeShader.SetConstantBuffer`).
pub(super) const CONSTANT_OFFSET_SUFFIX: &str = "@offset";

/// The suffix glslang gives the block holding a buffer's hidden counter.
pub(in crate::executor) const COUNTER_SUFFIX: &str = "@count";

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
    pub(super) kernel: Arc<CompiledKernel>,
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) pipeline: wgpu::ComputePipeline,
    pub(super) emulated_rw: Vec<EmulatedRwBinding>,
    /// Per-resource flag: true when a `ResourceKind::Texture` slot's bind group layout expects
    /// `TextureSampleType::Float { filterable: true }`.
    pub(super) filterable_textures: Vec<bool>,
    /// Per-resource flag: true when a `ResourceKind::Sampler` slot's bind group layout uses
    /// `SamplerBindingType::NonFiltering` (either integer-unfiltered or gather/point-only).
    pub(super) non_filtering_samplers: Vec<bool>,
    pub(super) sampler_defaults: Vec<Option<crate::executor::SamplerKey>>,
    /// Pre-interned names for each block and its uniforms (`blocks[i].name` and `uniforms[j].name`).
    pub(super) block_names: Vec<PropName>,
    pub(super) block_uniform_names: Vec<Vec<PropName>>,
    /// Pre-interned `(<block>@offset, <block>@size)` names for each block.
    pub(super) constant_names: Vec<(PropName, PropName)>,
    /// Pre-interned names for `kernel.resources[i].name`.
    pub(super) resource_names: Vec<PropName>,
    /// Pre-interned counter owner name when `resources[i].name` ends with `@count`.
    pub(super) counter_owner_names: Vec<Option<PropName>>,
    /// Pre-interned `(texture, _<texture>)` names when `resources[i].kind` is a texture sampler.
    pub(super) sampler_texture_names: Vec<Option<(PropName, PropName)>>,
}

#[derive(Clone, Hash, PartialEq, Eq)]
pub(in crate::executor) struct KernelKey {
    pub(in crate::executor) file: String,
    pub(in crate::executor) kernel: String,
    pub(in crate::executor) keywords: Vec<String>,
    pub(in crate::executor) formats: Vec<(String, String)>,
}

pub(in crate::executor) struct KernelLookup<'a> {
    pub(in crate::executor) file: &'a str,
    pub(in crate::executor) kernel: &'a str,
    pub(in crate::executor) keywords: &'a [crate::protocol::PropName],
    pub(in crate::executor) formats: &'a [(usize, &'static str)],
    pub(in crate::executor) properties: &'a [(crate::protocol::PropName, PropertyValue)],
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
pub(in crate::executor) type KernelCache =
    hashbrown::HashMap<KernelKey, Result<Arc<KernelGpu>, String>>;
