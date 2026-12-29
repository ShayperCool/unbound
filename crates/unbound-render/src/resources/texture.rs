use super::sampler::SamplerKey;
use super::upload::{upload_texture, upload_texture_with_options};
use crate::protocol::{owned, texture_format};
use std::collections::HashMap;

pub struct NativeDepthResolve {
    pub view: wgpu::TextureView,
    pub sample: wgpu::TextureView,
    pub group: Option<wgpu::BindGroup>,
}

pub struct GpuTexture {
    pub texture: wgpu::Texture,
    /// Raw view (gamma projects; data textures).
    pub view: wgpu::TextureView,
    /// sRGB view of color textures, sampled in linear projects.
    pub srgb_view: Option<wgpu::TextureView>,
    pub sampler_key: SamplerKey,
    pub depth: Option<wgpu::TextureView>,
    /// The depth buffer's depth, for shaders that sample it.
    pub depth_sample: Option<wgpu::TextureView>,
    /// A render target's depth in a filterable color texture, copied after the passes that draw into
    /// it: what sampling a depth-format target outside a depth slot reads (Unity's depth textures
    /// read as their depth), and what its depth element reads
    /// (`render_protocol::handle::DEPTH_ELEMENT`); made the first time a draw or dispatch samples
    /// Color copy of a depth texture when shaders sample it outside depth/comparison slots
    /// (`fill_depth_copy` / `depth_element_view`).
    pub depth_copy: Option<wgpu::TextureView>,
    /// True when the texture's hardware depth buffer has been written or cleared since the last
    /// `Op::DepthCopy` into `depth_copy`, so the next float reader must update `depth_copy` first.
    pub depth_copy_dirty: bool,
    /// A multisampled target's depth buffer, as the depth copy reads it.
    pub depth_msaa: Option<wgpu::TextureView>,
    /// A render target's depth buffer (its layers' views are made as they are drawn into).
    pub depth_texture: Option<wgpu::Texture>,
    /// A render target's multisampled color (raw and sRGB views) that passes resolve into the
    /// texture, and its sample count (1: none).
    pub msaa: Option<(wgpu::TextureView, Option<wgpu::TextureView>)>,
    pub samples: u32,
    pub bind_ms: bool,
    /// Texture-owned comparison state for measured render textures; absent for other releases.
    pub depth_compare: Option<bool>,
    /// A depth-only target ([`is_depth_only`]): it renders through its depth alone and `texture`
    /// is a 1x1 placeholder with no color texels to read or copy.
    pub depth_only: bool,
    /// Published single-sample depth for native plugins. Clears, shader reads and explicit
    /// self-resolves publish it. Vulkan also publishes stencil and ordinary attachment writes
    /// when the device supports depth/stencil resolves (tests/projects/nativegfx).
    pub native_depth: Option<NativeDepthResolve>,
    /// Images (6 for a cubemap) and whether the views are a cube's.
    pub layers: u32,
    pub cube: bool,
    /// A CubemapArray: its view is a cube array.
    pub cube_array: bool,
    /// A texture array (Texture2DArray, a render texture of that dimension), of one layer too.
    pub array: bool,
    /// A 3D texture (`layers` is its depth).
    pub volume: bool,
    /// Writable views, prepared once for each mip.
    pub storage_views: Vec<wgpu::TextureView>,
    /// One attachment view per volume mip, made with the resource and reused across draws.
    pub volume_targets: Vec<(wgpu::TextureView, Option<wgpu::TextureView>)>,
    /// Cached per-`(mip, layer, color_space)` color attachment views for non-volume render targets,
    /// avoiding repeated `create_view` calls and preserving stable Vulkan `ImageView` identities
    /// for persistent framebuffer caching.
    pub color_target_views: rustc_hash::FxHashMap<(u32, u32, i32), wgpu::TextureView>,
    /// Cached per-`(mip, layer)` depth attachment views for render targets.
    pub depth_target_views: rustc_hash::FxHashMap<(u32, u32), wgpu::TextureView>,
    pub width: u32,
    pub height: u32,
    /// A dynamically scaled render texture's size before scaling, which its `_TexelSize` gives.
    pub logical: Option<(u32, u32)>,
    /// Stored in the screen's channel order (a screen camera's stand-in).
    pub screen_order: bool,
    /// Unity's B8G8R8A8 color, kept red first (`owned::Texture::blue_first`; where the device
    /// stores it blue first, copies into and out of red-first textures trade red and blue).
    pub blue_first: bool,
    /// The channel bits drawn values keep (`owned::PACKED_*`; 0: none).
    pub packed: u8,
    /// Native 16-bit packed Metal pixel format when stored natively (`MetalPackedFormat::None`
    /// for ordinary formats or non-Metal devices).
    pub native_packed: wgpu::MetalPackedFormat,
    pub format: i32,
    pub mip_count: u32,
    /// The top mips the quality level's texture mipmap limit drops: `view` and `srgb_view` start
    /// at this mip, so shaders sample (and size) the texture as if those mips were never
    /// uploaded; copies still address the whole chain ([`GpuTexture::set_mip_base`]).
    pub mip_base: u32,
    pub render_target: bool,
    /// Kernels may write it (a storage binding).
    pub random_write: bool,
    pub auto_generate_mips: bool,
    pub defer_mips: bool,
    pub alpha_only: bool,
    /// Bumped on every change: bind groups that use the texture compare it.
    pub generation: u64,
    /// The main-texture bind group per color space.
    pub bind_groups: [Option<wgpu::BindGroup>; 2],
}

/// Creates a sampled texture view, applying `AlphaFromRed` swizzle for `Alpha8` textures stored in
/// 1-byte `R8Unorm` memory (restricting view usage to `TEXTURE_BINDING`).
pub(crate) fn create_sampled_view(
    texture: &wgpu::Texture,
    mut desc: wgpu::TextureViewDescriptor<'_>,
    alpha_only: bool,
) -> wgpu::TextureView {
    if alpha_only && texture.format() == wgpu::TextureFormat::R8Unorm {
        desc.usage = Some(wgpu::TextureUsages::TEXTURE_BINDING);
        texture
            .create_view_swizzled(&desc, wgpu::TextureViewSwizzle::AlphaFromRed)
            .unwrap_or_else(|| texture.create_view(&desc))
    } else {
        texture.create_view(&desc)
    }
}

impl GpuTexture {
    /// Makes the sampled views start at mip `base` (at most the last mip): the texture as the
    /// Editor uploads it under a mipmap limit. False when they already do.
    pub fn set_mip_base(&mut self, base: u32) -> bool {
        let base = base.min(self.mip_count.saturating_sub(1));
        if base == self.mip_base || self.depth_only {
            return false;
        }
        let dimension = if self.cube {
            Some(wgpu::TextureViewDimension::Cube)
        } else if self.cube_array {
            Some(wgpu::TextureViewDimension::CubeArray)
        } else {
            None
        };
        self.view = create_sampled_view(
            &self.texture,
            wgpu::TextureViewDescriptor {
                dimension,
                base_mip_level: base,
                ..Default::default()
            },
            self.alpha_only,
        );
        if self.srgb_view.is_some() {
            let format = self.texture.format().add_srgb_suffix();
            self.srgb_view = Some(self.texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(format),
                dimension,
                usage: view_usage(&self.texture, Some(format)),
                base_mip_level: base,
                ..Default::default()
            }));
        }
        self.mip_base = base;
        self.bind_groups = [None, None];
        true
    }

    /// The format of the render target's depth buffer, if it has one.
    pub fn depth_format(&self) -> Option<wgpu::TextureFormat> {
        self.depth_texture.as_ref().map(|t| t.format())
    }

    pub fn view_for(&self, color_space: i32) -> &wgpu::TextureView {
        if let Some(copy) = self.depth_copy.as_ref().filter(|_| self.format == 5) {
            return copy;
        }
        match (&self.srgb_view, color_space) {
            (Some(srgb), 1) => srgb,
            _ => &self.view,
        }
    }

    /// Color cube targets expose color through their native depth pointer; depth-only cubes
    /// expose their depth image (Unity 6000.0.71f1, tests/projects/nativegfx depthShape).
    pub fn depth_pointer_is_color(&self) -> bool {
        self.cube && self.format != 5
    }

    /// Whether this texture uses sRGB encoding/decoding in Linear color space, either via an
    /// alternate sRGB view (`VIEW_FORMATS`) or because its primary format is itself sRGB.
    pub fn is_srgb(&self) -> bool {
        self.srgb_view.is_some() || self.texture.format().is_srgb()
    }

    /// The format a camera renders into this texture with.
    pub fn target_format(&self, color_space: i32) -> wgpu::TextureFormat {
        match (self.srgb_view.is_some(), color_space) {
            (true, 1) => self.texture.format().add_srgb_suffix(),
            _ => self.texture.format(),
        }
    }
}

/// The usages of a view of `texture` in `format`: an sRGB view of a random-write texture (stored
/// linear, written by kernels) cannot be a storage binding, which wgpu refuses for sRGB.
pub fn view_usage(
    texture: &wgpu::Texture,
    format: Option<wgpu::TextureFormat>,
) -> Option<wgpu::TextureUsages> {
    format
        .filter(|f| f.is_srgb())
        .map(|_| texture.usage() - wgpu::TextureUsages::STORAGE_BINDING)
}

/// Creates (or rewrites in place, when the shape is unchanged) a texture from a packet.
/// A depth-format (Unity `RenderTextureFormat.Depth` / `Shadowmap`) render target that draws
/// through its depth attachment alone: single-sample, one layer, not a volume. Its color image is a
/// 1x1 placeholder; layered and multisampled ones keep a color image of their size, as their views
/// and resolves need.
pub fn is_depth_only(
    t: &owned::Texture,
    render_target: bool,
    samples: u32,
    layers: u32,
    volume: bool,
) -> bool {
    t.format == 5 && render_target && t.depth_bits != 0 && samples == 1 && layers == 1 && !volume
}

/// Unity's default textures by name (`white`, `black`, ...), as 1x1 textures: colors, sampled
/// through an sRGB view in linear projects, except `bump` and `linearGray`, which hold linear data
/// (tests/projects/defaulttextures).
pub fn default_textures(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> HashMap<&'static str, GpuTexture> {
    default_textures_with_options(device, queue, None, false)
}

/// Like [`default_textures`], allowing callers without `DownlevelFlags::VIEW_FORMATS` to create
/// primary-sRGB default textures for Linear color space without alternate texture views.
pub fn default_textures_with_options(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    view_formats: Option<bool>,
    linear_color_space: bool,
) -> HashMap<&'static str, GpuTexture> {
    let pixel = |rgba: [u8; 4], format: i32| owned::Texture {
        width: 1,
        height: 1,
        format,
        mip_count: 1,
        data: rgba.to_vec(),
        filter_mode: 1,
        wrap_u: 0,
        wrap_v: 0,
        wrap_w: 0,
        aniso_level: 1,
        render_target: false,
        random_write: false,
        auto_generate_mips: false,
        defer_mips: false,
        retain_resolve: false,
        bind_ms: false,
        depth_compare: None,
        samples: 1,
        depth_bits: 0,
        layers: 1,
        dimension: 2,
        logical: None,
        screen_order: false,
        blue_first: false,
        packed: 0,
    };
    use texture_format::{LINEAR_RGBA8, SRGB_RGBA8};
    let mut map = HashMap::new();
    for (name, rgba, format) in [
        ("white", [255, 255, 255, 255], SRGB_RGBA8),
        ("black", [0, 0, 0, 0], SRGB_RGBA8),
        ("unbound-unassigned", [128, 128, 128, 128], SRGB_RGBA8),
        // Measured: tests/projects/resources defaults.texels (gamma color space) and
        // tests/projects/defaulttextures (linear).
        ("gray", [127, 127, 127, 127], SRGB_RGBA8),
        ("grey", [127, 127, 127, 127], SRGB_RGBA8),
        ("linearGray", [127, 127, 127, 127], LINEAR_RGBA8),
        ("linearGrey", [127, 127, 127, 127], LINEAR_RGBA8),
        ("bump", [127, 127, 255, 255], LINEAR_RGBA8),
        ("red", [255, 0, 0, 0], SRGB_RGBA8),
    ] {
        let pkt = pixel(rgba, format);
        let gpu = match view_formats {
            Some(vf) => upload_texture_with_options(
                device,
                queue,
                None,
                &pkt,
                0,
                false,
                vf,
                linear_color_space,
                &mut |desc| device.create_texture(desc),
            ),
            None => upload_texture(device, queue, None, &pkt, 0),
        };
        map.insert(name, gpu);
    }
    let nh = nh_roughness_lut();
    let nh_gpu = match view_formats {
        Some(vf) => upload_texture_with_options(
            device,
            queue,
            None,
            &nh,
            0,
            false,
            vf,
            linear_color_space,
            &mut |desc| device.create_texture(desc),
        ),
        None => upload_texture(device, queue, None, &nh, 0),
    };
    map.insert("unity_NHxRoughness", nh_gpu);
    map
}

/// Built-in 256×64 normalized Blinn-Phong specular lookup table (`unity_NHxRoughness`) sampled by
/// `BRDF3_Direct` in `UnityStandardBRDF.cginc` (matches Unity 6000.0.71f1,
/// `tests/projects/surfaceshaderoptions`).
pub(super) fn nh_roughness_lut() -> owned::Texture {
    const WIDTH: usize = 256;
    const HEIGHT: usize = 64;
    // Matches `LUT_RANGE = 16.0` in UnityStandardBRDF.cginc, gamma-encoded with exponent 2.2.
    const LUT_LINEAR_SCALE: f32 = 445.72195;
    let mut data = Vec::with_capacity(WIDTH * HEIGHT * 4);
    for y in 0..HEIGHT {
        let roughness = y as f32 / (HEIGHT as f32 - 0.5);
        let denom = ((1.0 - roughness) * 0.968 + 0.03).log2();
        let m = 10.0 / denom;
        let spec_power = m * m * 0.25;
        let norm = (spec_power + 2.0) / (2.0 * std::f32::consts::PI);
        for x in 0..WIDTH {
            let nh = (x as f32 / (WIDTH as f32 - 1.0)).powf(0.25);
            let linear = (nh.powf(spec_power) * norm / LUT_LINEAR_SCALE).clamp(0.0, 1.0);
            let mut gamma = if linear <= 0.0 {
                0.0
            } else if linear <= 0.0031308 {
                linear * 12.92
            } else if linear < 1.0 {
                1.055 * linear.powf(1.0 / 2.4) - 0.055
            } else {
                1.0
            };
            if x == WIDTH - 1 && roughness < 0.05 {
                gamma *= roughness / 0.05;
            }
            let v = (gamma * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8;
            data.extend_from_slice(&[v, v, v, v]);
        }
    }
    owned::Texture {
        width: WIDTH as i32,
        height: HEIGHT as i32,
        format: texture_format::SRGB_RGBA8,
        mip_count: 1,
        data,
        filter_mode: 1,
        wrap_u: 1,
        wrap_v: 1,
        wrap_w: 1,
        aniso_level: 1,
        render_target: false,
        random_write: false,
        auto_generate_mips: false,
        defer_mips: false,
        retain_resolve: false,
        bind_ms: false,
        depth_compare: None,
        samples: 1,
        depth_bits: 0,
        layers: 1,
        dimension: 2,
        logical: None,
        screen_order: false,
        blue_first: false,
        packed: 0,
    }
}

/// The mip levels a texture gets on the GPU: the requested count, at most a full chain. A
/// volume's chain follows its largest side including the depth (a 4x4x16 Texture3D has 5
/// levels, as in Unity); an array's or cube's layers never add levels.
pub(super) fn gpu_mip_count(
    width: u32,
    height: u32,
    layers: u32,
    volume: bool,
    requested: i32,
) -> u32 {
    let largest = if volume {
        width.max(height).max(layers)
    } else {
        width.max(height)
    };
    (requested.max(1) as u32).min(32 - largest.max(1).leading_zeros())
}
