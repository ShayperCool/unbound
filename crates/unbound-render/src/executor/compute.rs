//! Buffers and compute dispatches: GraphicsBuffer/ComputeBuffer storage, kernels compiled from
//! their `.compute` files (unbound-shaders), and each dispatch's bindings found by name among its
//! own properties, then the global ones.

mod bindings;
mod buffers;
mod dispatch;
mod formats;
mod pipeline;
mod types;
mod wgsl;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_non_filtering;
#[cfg(test)]
mod tests_rw_emulation;

pub use self::types::{BufferCopyOp, DispatchOp, GpuBuffer, KernelGpu};

#[allow(unused_imports)]
pub(crate) use self::formats::wgsl_storage_format_keyword;
pub(crate) use self::formats::{storage_format_name, wgpu_storage_format};
#[allow(unused_imports)]
pub(crate) use self::pipeline::{
    lookup_precompiled_compute_kernel, precompiled_compute_bundle_keys,
};
pub(crate) use self::types::{EmulatedRwBinding, validate_buffer_size};
pub(crate) use self::wgsl::emulate_unsupported_rw_storage_textures;

pub(super) use self::bindings::BindingCache;
pub(super) use self::dispatch::{encode_batch, encode_copy};
pub(super) use self::formats::{collect_dispatch_formats, specialize_precompiled_kernel_formats};
pub(super) use self::pipeline::build_kernel_gpu;
pub(super) use self::types::{COUNTER_SUFFIX, KernelCache, KernelKey, KernelLookup, RwReadCopyOp};
