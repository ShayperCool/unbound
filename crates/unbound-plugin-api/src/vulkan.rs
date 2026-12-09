//! Shared C ABI definitions for Unity's `IUnityGraphicsVulkan` and `IUnityGraphicsVulkanV2`
//! native rendering plugin interfaces (`IUnityGraphicsVulkan.h`), used by both desktop
//! (`unbound-app`) and Android (`unbound-android`) renderers.
use ash::vk;
use std::ffi::{c_char, c_void};

/// `UnityVulkanRenderPassPrecondition`.
pub mod render_pass_precondition {
    pub const DONT_CARE: i32 = 0;
    pub const ENSURE_INSIDE: i32 = 1;
    pub const ENSURE_OUTSIDE: i32 = 2;
}

/// `UnityVulkanResourceAccessMode`.
pub mod resource_access {
    pub const OBSERVE_ONLY: i32 = 0;
    pub const PIPELINE_BARRIER: i32 = 1;
    pub const RECREATE: i32 = 2;
}

/// `UnityVulkanGraphicsQueueAccess`.
pub mod queue_access {
    pub const DONT_CARE: i32 = 0;
    pub const ALLOW: i32 = 1;
}

/// `UnityVulkanInstance`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct UnityVulkanInstance {
    pub pipeline_cache: vk::PipelineCache,
    pub instance: vk::Instance,
    pub physical_device: vk::PhysicalDevice,
    pub device: vk::Device,
    pub graphics_queue: vk::Queue,
    pub get_instance_proc_addr: Option<vk::PFN_vkGetInstanceProcAddr>,
    pub queue_family_index: u32,
    pub reserved: [usize; 8],
}

/// `UnityVulkanMemory`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct UnityVulkanMemory {
    pub memory: vk::DeviceMemory,
    pub offset: vk::DeviceSize,
    pub size: vk::DeviceSize,
    pub mapped: usize,
    pub flags: vk::MemoryPropertyFlags,
    pub memory_type_index: u32,
    pub reserved: [usize; 4],
}

/// `UnityVulkanImage`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct UnityVulkanImage {
    pub memory: UnityVulkanMemory,
    pub image: vk::Image,
    pub layout: vk::ImageLayout,
    pub aspect: vk::ImageAspectFlags,
    pub usage: vk::ImageUsageFlags,
    pub format: vk::Format,
    pub extent: vk::Extent3D,
    pub tiling: vk::ImageTiling,
    pub image_type: vk::ImageType,
    pub samples: vk::SampleCountFlags,
    pub layers: i32,
    pub mip_count: i32,
    pub reserved: [usize; 4],
}

/// `UnityVulkanBuffer`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct UnityVulkanBuffer {
    pub memory: UnityVulkanMemory,
    pub buffer: vk::Buffer,
    pub size_in_bytes: usize,
    pub usage: vk::BufferUsageFlags,
    pub reserved: [usize; 4],
}

/// `UnityVulkanRecordingState`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct UnityVulkanRecordingState {
    pub command_buffer: vk::CommandBuffer,
    pub command_buffer_level: vk::CommandBufferLevel,
    pub render_pass: vk::RenderPass,
    pub framebuffer: vk::Framebuffer,
    pub sub_pass_index: i32,
    pub current_frame_number: u64,
    pub safe_frame_number: u64,
    pub reserved: [usize; 4],
}

/// `UnityVulkanPluginEventConfig`.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct EventConfig {
    pub render_pass_precondition: i32,
    pub graphics_queue_access: i32,
    pub flags: u32,
}

/// `UnityVulkanInitCallback`.
pub type InitCallback = Option<
    unsafe extern "C" fn(
        vk::PFN_vkGetInstanceProcAddr,
        *mut c_void,
    ) -> vk::PFN_vkGetInstanceProcAddr,
>;

/// `UnityVulkanQueueCallback` (`UnityRenderingEventAndData`).
pub type QueueCallback = Option<unsafe extern "C" fn(i32, *mut c_void)>;

/// `IUnityGraphicsVulkan` (14 function pointer slots).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IUnityGraphicsVulkan {
    pub intercept_initialization: unsafe extern "C" fn(InitCallback, *mut c_void) -> bool,
    pub intercept_vulkan_api:
        unsafe extern "C" fn(*const c_char, vk::PFN_vkVoidFunction) -> vk::PFN_vkVoidFunction,
    pub configure_event: unsafe extern "C" fn(i32, *const EventConfig),
    pub instance: unsafe extern "C" fn() -> UnityVulkanInstance,
    pub command_recording_state: unsafe extern "C" fn(*mut UnityVulkanRecordingState, i32) -> bool,
    pub access_texture: unsafe extern "C" fn(
        *mut c_void,
        *const vk::ImageSubresource,
        vk::ImageLayout,
        vk::PipelineStageFlags,
        vk::AccessFlags,
        i32,
        *mut UnityVulkanImage,
    ) -> bool,
    pub access_render_buffer_texture: unsafe extern "C" fn(
        *mut c_void,
        *const vk::ImageSubresource,
        vk::ImageLayout,
        vk::PipelineStageFlags,
        vk::AccessFlags,
        i32,
        *mut UnityVulkanImage,
    ) -> bool,
    pub access_render_buffer_resolve_texture: unsafe extern "C" fn(
        *mut c_void,
        *const vk::ImageSubresource,
        vk::ImageLayout,
        vk::PipelineStageFlags,
        vk::AccessFlags,
        i32,
        *mut UnityVulkanImage,
    ) -> bool,
    pub access_buffer: unsafe extern "C" fn(
        *mut c_void,
        vk::PipelineStageFlags,
        vk::AccessFlags,
        i32,
        *mut UnityVulkanBuffer,
    ) -> bool,
    pub ensure_outside_render_pass: unsafe extern "C" fn(),
    pub ensure_inside_render_pass: unsafe extern "C" fn(),
    pub access_queue: unsafe extern "C" fn(QueueCallback, i32, *mut c_void, bool),
    pub configure_swapchain: unsafe extern "C" fn(*const c_void) -> bool,
    pub access_texture_by_id: unsafe extern "C" fn(
        u32,
        *const vk::ImageSubresource,
        vk::ImageLayout,
        vk::PipelineStageFlags,
        vk::AccessFlags,
        i32,
        *mut UnityVulkanImage,
    ) -> bool,
}

/// `IUnityGraphicsVulkanV2` (16 function pointer slots: `IUnityGraphicsVulkan` + 2 interceptors).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IUnityGraphicsVulkanV2 {
    pub v1: IUnityGraphicsVulkan,
    pub add_intercept_initialization: unsafe extern "C" fn(InitCallback, *mut c_void, i32) -> bool,
    pub remove_intercept_initialization: unsafe extern "C" fn(InitCallback) -> bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn vulkan_abi_vtable_slot_counts_match_unity_headers() {
        let ptr_size = size_of::<usize>();
        // IUnityGraphicsVulkan has 14 function pointers; V2 appends 2 more (16 total).
        assert_eq!(size_of::<IUnityGraphicsVulkan>(), 14 * ptr_size);
        assert_eq!(size_of::<IUnityGraphicsVulkanV2>(), 16 * ptr_size);
        assert_eq!(offset_of!(IUnityGraphicsVulkan, instance), 3 * ptr_size);
        assert_eq!(
            offset_of!(IUnityGraphicsVulkan, command_recording_state),
            4 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsVulkan, access_texture),
            5 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsVulkan, ensure_outside_render_pass),
            9 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsVulkan, ensure_inside_render_pass),
            10 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsVulkan, access_texture_by_id),
            13 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsVulkanV2, add_intercept_initialization),
            14 * ptr_size
        );
        assert_eq!(
            offset_of!(IUnityGraphicsVulkanV2, remove_intercept_initialization),
            15 * ptr_size
        );
    }

    #[test]
    fn vulkan_abi_struct_layouts_match_64bit_c_abi() {
        assert_eq!(size_of::<EventConfig>(), 12);
        assert_eq!(align_of::<EventConfig>(), 4);
        assert_eq!(offset_of!(EventConfig, render_pass_precondition), 0);
        assert_eq!(offset_of!(EventConfig, graphics_queue_access), 4);
        assert_eq!(offset_of!(EventConfig, flags), 8);

        if size_of::<usize>() == 8 {
            // UnityVulkanInstance: 6 handles/fn-ptrs (48) + u32 + 4 pad (8) + [usize; 8] (64) = 120
            assert_eq!(size_of::<UnityVulkanInstance>(), 120);
            assert_eq!(offset_of!(UnityVulkanInstance, instance), 8);
            assert_eq!(offset_of!(UnityVulkanInstance, physical_device), 16);
            assert_eq!(offset_of!(UnityVulkanInstance, device), 24);
            assert_eq!(offset_of!(UnityVulkanInstance, graphics_queue), 32);
            assert_eq!(offset_of!(UnityVulkanInstance, get_instance_proc_addr), 40);
            assert_eq!(offset_of!(UnityVulkanInstance, queue_family_index), 48);
            assert_eq!(offset_of!(UnityVulkanInstance, reserved), 56);

            // UnityVulkanMemory: 4x8 (32) + 2x4 (8) + [usize; 4] (32) = 72
            assert_eq!(size_of::<UnityVulkanMemory>(), 72);
            // UnityVulkanImage: memory (72) + image (8) + layout(4)+aspect(4)+usage(4)+format(4)+extent(12)+tiling(4)+type(4)+samples(4)+layers(4)+mips(4) (48) + [usize; 4] (32) = 160
            assert_eq!(size_of::<UnityVulkanImage>(), 160);
            assert_eq!(offset_of!(UnityVulkanImage, image), 72);
            assert_eq!(offset_of!(UnityVulkanImage, format), 92);
            assert_eq!(offset_of!(UnityVulkanImage, extent), 96);
            // UnityVulkanBuffer: memory (72) + buffer (8) + size (8) + usage (4) + 4 pad + [usize; 4] (32) = 128
            assert_eq!(size_of::<UnityVulkanBuffer>(), 128);
            // UnityVulkanRecordingState: cb (8) + level (4) + 4 pad + rp (8) + fb (8) + subpass (4) + 4 pad + 2x8 (16) + [usize; 4] (32) = 88
            assert_eq!(size_of::<UnityVulkanRecordingState>(), 88);
            assert_eq!(offset_of!(UnityVulkanRecordingState, render_pass), 16);
            assert_eq!(offset_of!(UnityVulkanRecordingState, framebuffer), 24);
            assert_eq!(offset_of!(UnityVulkanRecordingState, sub_pass_index), 32);
            assert_eq!(
                offset_of!(UnityVulkanRecordingState, current_frame_number),
                40
            );
            assert_eq!(offset_of!(UnityVulkanRecordingState, safe_frame_number), 48);
        }
    }
}
