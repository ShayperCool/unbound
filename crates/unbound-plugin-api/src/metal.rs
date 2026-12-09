//! Shared C ABI definitions for Unity's `IUnityGraphicsMetal`, `IUnityGraphicsMetalV1`, and
//! `IUnityGraphicsMetalV2` native rendering plugin interfaces (`IUnityGraphicsMetal.h`), used by
//! both macOS desktop (`unbound-app`) and iOS (`unbound-ios`) renderers.
use std::ffi::c_void;

/// Opaque Objective-C / Metal object pointer (`id<MTLDevice>`, `id<MTLCommandQueue>`,
/// `id<MTLCommandBuffer>`, `id<MTLCommandEncoder>`, `id<MTLTexture>`, `MTLRenderPassDescriptor*`,
/// `NSBundle*`, or `UnityRenderBuffer`).
pub type MetalObject = *mut c_void;

/// `IUnityGraphicsMetalV1` (10 function pointer slots).
///
/// Unity's `IUnityGraphicsMetal` (legacy GUID) has the identical vtable layout.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IUnityGraphicsMetalV1 {
    pub metal_bundle: extern "C" fn() -> MetalObject,
    pub metal_device: extern "C" fn() -> MetalObject,
    pub current_command_buffer: extern "C" fn() -> MetalObject,
    pub current_command_encoder: extern "C" fn() -> MetalObject,
    pub end_current_command_encoder: extern "C" fn(),
    pub current_render_pass_descriptor: extern "C" fn() -> MetalObject,
    pub render_buffer_from_handle: extern "C" fn(MetalObject) -> MetalObject,
    pub texture_from_render_buffer: extern "C" fn(MetalObject) -> MetalObject,
    pub aa_resolved_texture_from_render_buffer: extern "C" fn(MetalObject) -> MetalObject,
    pub stencil_texture_from_render_buffer: extern "C" fn(MetalObject) -> MetalObject,
}

/// Legacy `IUnityGraphicsMetal` shares the exact vtable layout of [`IUnityGraphicsMetalV1`].
pub type IUnityGraphicsMetal = IUnityGraphicsMetalV1;

/// `IUnityGraphicsMetalV2` (12 function pointer slots: 2 V2 methods followed by all V1 methods).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IUnityGraphicsMetalV2 {
    pub commit_current_command_buffer: extern "C" fn() -> MetalObject,
    pub command_queue: extern "C" fn() -> MetalObject,
    pub v1: IUnityGraphicsMetalV1,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn metal_abi_vtable_slot_counts_and_offsets_match_unity_headers() {
        let ptr_size = size_of::<usize>();
        // IUnityGraphicsMetal / V1 has 10 function pointer slots; V2 prepends 2 slots (12 total).
        assert_eq!(size_of::<IUnityGraphicsMetal>(), 10 * ptr_size);
        assert_eq!(size_of::<IUnityGraphicsMetalV1>(), 10 * ptr_size);
        assert_eq!(size_of::<IUnityGraphicsMetalV2>(), 12 * ptr_size);

        assert_eq!(offset_of!(IUnityGraphicsMetalV1, metal_bundle), 0);
        assert_eq!(offset_of!(IUnityGraphicsMetalV1, metal_device), ptr_size);
        assert_eq!(
            offset_of!(IUnityGraphicsMetalV1, current_command_buffer),
            2 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsMetalV1, current_command_encoder),
            3 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsMetalV1, end_current_command_encoder),
            4 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsMetalV1, current_render_pass_descriptor),
            5 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsMetalV1, render_buffer_from_handle),
            6 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsMetalV1, texture_from_render_buffer),
            7 * ptr_size
        );
        assert_eq!(
            offset_of!(
                IUnityGraphicsMetalV1,
                aa_resolved_texture_from_render_buffer
            ),
            8 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsMetalV1, stencil_texture_from_render_buffer),
            9 * ptr_size
        );

        assert_eq!(
            offset_of!(IUnityGraphicsMetalV2, commit_current_command_buffer),
            0
        );
        assert_eq!(offset_of!(IUnityGraphicsMetalV2, command_queue), ptr_size);
        assert_eq!(offset_of!(IUnityGraphicsMetalV2, v1), 2 * ptr_size);
    }
}
