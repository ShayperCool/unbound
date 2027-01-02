//! GPU copies of the protocol's meshes and textures.

mod compression;
mod formats;
mod mesh;
mod sampler;
mod texels;
mod texture;
mod upload;

#[cfg(test)]
mod tests;

pub use compression::{block_format, can_upload_blocks, copy_extent};
pub use formats::{
    FormatFallback, NormFormatCaps, StorageTextureCaps, TextureStorage, integer_code,
    integer_format, is_integer, norm_format, set_norm_format_caps, texture_storage,
};
pub use mesh::{
    COLOR_UNORM8_VERTEX_ATTRIBUTES, COLOR_VERTEX_ATTRIBUTES, ColorVertex, EXTRA_VERTEX_ATTRIBUTES,
    ExtraVertex, FullscreenMeshCoverage, GpuMesh, GpuMeshBuffers, NT_VERTEX_ATTRIBUTES,
    NormalTangentVertex, POS_VERTEX_ATTRIBUTES, PositionVertex, SECTION_ABSENT, SubMesh, Topology,
    UV0_VERTEX_ATTRIBUTES, UV1_VERTEX_ATTRIBUTES, UV2_VERTEX_ATTRIBUTES, UV3_VERTEX_ATTRIBUTES,
    Uv0Vertex, VERTEX_STREAM_BASE_ALL, VERTEX_STREAM_COLOR, VERTEX_STREAM_EXTRA, VERTEX_STREAM_NT,
    VERTEX_STREAM_POS, VERTEX_STREAM_UV0, VERTEX_STREAM_UV1, VERTEX_STREAM_UV2, VERTEX_STREAM_UV3,
    Vertex, VertexSections, build_extra, build_mesh_indices_cow, build_mesh_soa,
    classify_fullscreen_mesh, classify_fullscreen_prepacked, color_unorm8_vertex_layout,
    color_vertex_layout, compute_present_stream_mask, extra_vertex_layout, nt_vertex_layout,
    pos_vertex_layout, uv0_vertex_layout, uv1_vertex_layout, uv2_vertex_layout, uv3_vertex_layout,
    write_buffer, write_mesh_soa_into, write_mesh_soa_to_mapped, write_normal_tangent_section,
    write_normal_tangent_section_raw, write_positions_section,
};
pub use sampler::{
    STORED_DEPTH, SamplerKey, TEX2D_ARRAY, compare_function, create_sampler, depth_comparison_mode,
    depth_copy_fills_color, depth_copy_view, depth_format, depth_format_with_caps,
    filled_depth_copy, float_depth_copy_format, normalized_depth_copy_format,
    sampler_compare_function, stored_depth_reads, stored_depth_warning,
    uses_vulkan_strict_shadow_compare, warns_stored_depth_fallback,
};
pub use texels::{
    PACKED_565_BITS, PACKED_4444_BITS, PACKED_5551_BITS, f16_to_f32, integer_clear,
    integer_clear_with_mode, level_byte, metal_packed_format, norm_texel_to_f32, norm_texels,
    packed_bits, packed_clear, rg11b10_to_f32, rgba8_texel_to_rgba, unorm8_clear,
    unorm8_clear_color, unpack_metal_packed_texel, widen_bits,
};
pub use texture::{
    GpuTexture, NativeDepthResolve, default_textures, default_textures_with_options, is_depth_only,
    view_usage,
};
pub use upload::{
    upload_texture, upload_texture_with, upload_texture_with_options, upload_texture_with_packed,
};

#[allow(unused_imports)]
pub(crate) use compression::decode_blocks_mobile;
#[allow(unused_imports)]
pub(crate) use formats::format_supports_storage_binding;
#[cfg(any(target_os = "linux", test))]
pub(crate) use formats::norm_format_caps;
pub(crate) use mesh::buffer_alloc_size;
#[allow(unused_imports)]
pub(crate) use sampler::depth_texture_usage;
pub(crate) use texture::create_sampled_view;

#[cfg(test)]
use compression::{decode_blocks, packet_images, resolve_block_packet, volume_blocks};
#[cfg(test)]
use formats::{evaluate_float_depth_clip_readback, screen_ordered};
#[cfg(test)]
use sampler::{NVIDIA_VENDOR_ID, depth_format_for_bits};
#[cfg(test)]
use texels::f32_to_f16;
#[cfg(test)]
use texture::{gpu_mip_count, nh_roughness_lut};
#[cfg(all(test, target_os = "linux"))]
use upload::multisample_color_usage;
