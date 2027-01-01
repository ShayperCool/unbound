use super::compression::block_format;
use crate::protocol::{owned, texture_format};
use std::collections::BTreeSet;
use std::sync::{Mutex, RwLock};

/// What the device does with the formats only some devices have: those of the normalized 16-bit
/// and packed 10-10-10-2 codes ([`texture_format::RG16_UNORM`] ..= [`texture_format::R16_UNORM`]). Each is the format's features
/// as wgpu checks them (the adapter's when the device has
/// `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`, else WebGPU's guaranteed ones), or none where the
/// device lacks the feature the format needs (`TEXTURE_FORMAT_16BIT_NORM`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NormFormatCaps {
    pub r16: Option<wgpu::TextureFormatFeatures>,
    pub rg16: Option<wgpu::TextureFormatFeatures>,
    pub rgba16: Option<wgpu::TextureFormatFeatures>,
    pub rgb10a2: Option<wgpu::TextureFormatFeatures>,
    pub r16snorm: Option<wgpu::TextureFormatFeatures>,
    pub rg16snorm: Option<wgpu::TextureFormatFeatures>,
    pub rgba16snorm: Option<wgpu::TextureFormatFeatures>,
    pub packed_integer_storage: bool,
    pub r8snorm: Option<wgpu::TextureFormatFeatures>,
    pub rg8snorm: Option<wgpu::TextureFormatFeatures>,
    pub rgba8snorm: Option<wgpu::TextureFormatFeatures>,
    pub r8: Option<wgpu::TextureFormatFeatures>,
    pub rg8: Option<wgpu::TextureFormatFeatures>,
    /// The [`INTEGER_FORMATS`] kernels may read and write (bit `i` for the `i`th).
    pub integer_storage: u32,
    /// The device samples, filters, copies, draws into and blends packed 11/11/10 floats
    /// (`Rg11b10Ufloat`), by the format's own features: with WebGPU's
    /// `RG11B10UFLOAT_RENDERABLE` feature, or on a backend that draws into them without it
    /// (wgpu's OpenGL backend).
    pub packed_float_target: bool,
    /// The backend supports native sampled texture view channel swizzles (`TextureViewSwizzle`),
    /// allowing `Alpha8` textures to be stored in 1-byte `R8Unorm` GPU memory.
    pub alpha_swizzle: bool,
    /// The device supports filtering 32-bit float textures (`FLOAT32_FILTERABLE`). When absent
    /// (e.g. mobile adapters without float32 filtering), float32 render targets downgrade to
    /// filterable 16-bit float formats so shaders binding them with filtering samplers never fail.
    pub float32_filterable: bool,
    /// Whether `wgpu::DownlevelFlags::VIEW_FORMATS` is supported by the adapter. When absent
    /// (e.g. Android GLES3 or downlevel mobile adapters), textures omit `view_formats` and
    /// alternate sRGB views to avoid wgpu validation errors.
    pub view_formats: bool,
    /// Whether `R16Float` / `Rg16Float` support `TextureUsages::STORAGE_BINDING` on this device.
    /// WebGPU/GLES3 do not guarantee storage binding on 1- and 2-channel 16-bit float formats.
    pub r16f_storage: bool,
    pub rg16f_storage: bool,
    /// Bitmask of MSAA sample counts (`1 | 2 | 4 | 8`) supported across color and depth render
    /// targets on this device (`0` when device capabilities have not been queried yet).
    pub msaa_sample_mask: u8,
    /// Set by [`Self::with_gl_float_depth_clip_probe`] when a GL/GLES driver fails clip-volume
    /// Z-clipping on `Depth32Float` (`GL_DEPTH_COMPONENT32F`) FBO attachments, so 32-bit
    /// depth-only targets downgrade to 24-bit fixed-point `Depth24Plus`.
    pub avoid_depth32f: bool,
    /// Set by [`Self::with_gl_float_depth_clip_probe`] when a GL/GLES driver fails clip-volume
    /// Z-clipping on `Depth32FloatStencil8` (`GL_DEPTH32F_STENCIL8`) FBO attachments, so 32-bit
    /// depth-stencil targets downgrade to 24-bit fixed-point `Depth24PlusStencil8`.
    pub avoid_depth32f_stencil8: bool,
}

/// The formats of the integer codes, in code order ([`texture_format::integer`]).
const INTEGER_FORMATS: [wgpu::TextureFormat; 18] = {
    use wgpu::TextureFormat as F;
    [
        F::R8Uint,
        F::R8Sint,
        F::R16Uint,
        F::R16Sint,
        F::R32Uint,
        F::R32Sint,
        F::Rg8Uint,
        F::Rg8Sint,
        F::Rg16Uint,
        F::Rg16Sint,
        F::Rg32Uint,
        F::Rg32Sint,
        F::Rgba8Uint,
        F::Rgba8Sint,
        F::Rgba16Uint,
        F::Rgba16Sint,
        F::Rgba32Uint,
        F::Rgba32Sint,
    ]
};

/// The format of an integer code; none for other codes.
pub fn integer_format(code: i32) -> Option<wgpu::TextureFormat> {
    if code == texture_format::RGB10A2_UINT {
        return Some(wgpu::TextureFormat::Rgb10a2Uint);
    }
    let i = usize::try_from(code.checked_sub(texture_format::INTEGER_FIRST)?).ok()?;
    INTEGER_FORMATS.get(i).copied()
}

/// The integer code of a format; none for other formats.
pub fn integer_code(format: wgpu::TextureFormat) -> Option<i32> {
    if format == wgpu::TextureFormat::Rgb10a2Uint {
        return Some(texture_format::RGB10A2_UINT);
    }
    let i = INTEGER_FORMATS.iter().position(|f| *f == format)?;
    Some(texture_format::INTEGER_FIRST + i as i32)
}

/// Whether a format's texels are integers (signed or unsigned).
pub fn is_integer(format: wgpu::TextureFormat) -> bool {
    matches!(
        format.sample_type(None, None),
        Some(wgpu::TextureSampleType::Sint | wgpu::TextureSampleType::Uint)
    )
}

fn storage_read_write(f: wgpu::TextureFormatFeatures) -> bool {
    f.allowed_usages
        .contains(wgpu::TextureUsages::STORAGE_BINDING)
        && f.flags.contains(
            wgpu::TextureFormatFeatureFlags::STORAGE_WRITE_ONLY
                | wgpu::TextureFormatFeatureFlags::STORAGE_READ_WRITE,
        )
}

/// All storage texture formats supported by `compute::wgpu_storage_format` (plus `Bgra8Unorm`),
/// indexed by bit position in [`StorageTextureCaps`].
const STORAGE_TEXTURE_FORMATS: [wgpu::TextureFormat; 40] = {
    use wgpu::TextureFormat as F;
    [
        F::R8Unorm,
        F::Rg8Unorm,
        F::R16Unorm,
        F::R16Float,
        F::R32Float,
        F::R32Uint,
        F::R32Sint,
        F::Rg16Unorm,
        F::Rg16Float,
        F::Rg32Float,
        F::Rgba8Unorm,
        F::Bgra8Unorm,
        F::R8Snorm,
        F::Rg8Snorm,
        F::Rgba8Snorm,
        F::R16Snorm,
        F::Rg16Snorm,
        F::Rgba16Snorm,
        F::Rgb10a2Uint,
        F::Rgba16Unorm,
        F::Rgba16Float,
        F::Rgba32Float,
        F::Rgb10a2Unorm,
        F::Rg11b10Ufloat,
        F::Rgba32Uint,
        F::Rgba32Sint,
        F::R8Uint,
        F::R8Sint,
        F::R16Uint,
        F::R16Sint,
        F::Rg8Uint,
        F::Rg8Sint,
        F::Rg16Uint,
        F::Rg16Sint,
        F::Rg32Uint,
        F::Rg32Sint,
        F::Rgba8Uint,
        F::Rgba8Sint,
        F::Rgba16Uint,
        F::Rgba16Sint,
    ]
};

const ALL_STORAGE_BITS: u64 = (1u64 << STORAGE_TEXTURE_FORMATS.len()) - 1;

/// Per-format storage-texture access capabilities queried from `(adapter, device)` using the same
/// adapter-specific vs. WebGPU-guaranteed feature rules that `wgpu` enforces in
/// `Device::create_bind_group_layout`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageTextureCaps {
    write_only_bits: u64,
    read_write_bits: u64,
}

impl StorageTextureCaps {
    /// No storage texture access supported for any format.
    pub const NONE: Self = Self {
        write_only_bits: 0,
        read_write_bits: 0,
    };

    /// Both `WriteOnly` and `ReadWrite` supported for every tracked storage format.
    pub const ALL: Self = Self {
        write_only_bits: ALL_STORAGE_BITS,
        read_write_bits: ALL_STORAGE_BITS,
    };

    /// `WriteOnly` supported for every tracked storage format, `ReadWrite` supported for none
    /// (matches Metal `MTLReadWriteTextureTier::TierNone`, e.g. Apple iOS Simulator GPU).
    pub const WRITE_ONLY_ALL: Self = Self {
        write_only_bits: ALL_STORAGE_BITS,
        read_write_bits: 0,
    };

    #[inline]
    fn bit(format: wgpu::TextureFormat) -> Option<u64> {
        STORAGE_TEXTURE_FORMATS
            .iter()
            .position(|&f| f == format)
            .map(|idx| 1u64 << idx)
    }

    /// Queries the device's storage-texture capabilities from `adapter` and `device`, matching
    /// `wgpu-core`'s `Device::describe_format_features` logic.
    pub fn query(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Self {
        let device_features = device.features();
        let using_adapter =
            device_features.contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
        let downlevel = !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::WEBGPU_TEXTURE_FORMAT_SUPPORT);
        let mut write_only_bits = 0u64;
        let mut read_write_bits = 0u64;
        for (i, &format) in STORAGE_TEXTURE_FORMATS.iter().enumerate() {
            if !device_features.contains(format.required_features()) {
                continue;
            }
            let ff = if using_adapter || downlevel {
                adapter.get_texture_format_features(format)
            } else {
                format.guaranteed_format_features(device_features)
            };
            if !ff
                .allowed_usages
                .contains(wgpu::TextureUsages::STORAGE_BINDING)
            {
                continue;
            }
            if ff
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::STORAGE_WRITE_ONLY)
            {
                write_only_bits |= 1u64 << i;
            }
            if ff
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::STORAGE_READ_WRITE)
            {
                read_write_bits |= 1u64 << i;
            }
        }
        Self {
            write_only_bits,
            read_write_bits,
        }
    }

    #[inline]
    pub fn supports_write_only(self, format: wgpu::TextureFormat) -> bool {
        Self::bit(format).is_some_and(|bit| (self.write_only_bits & bit) != 0)
    }

    #[inline]
    pub fn supports_read_write(self, format: wgpu::TextureFormat) -> bool {
        Self::bit(format).is_some_and(|bit| (self.read_write_bits & bit) != 0)
    }

    #[cfg(test)]
    pub fn with_read_write(mut self, format: wgpu::TextureFormat, supported: bool) -> Self {
        if let Some(bit) = Self::bit(format) {
            if supported {
                self.read_write_bits |= bit;
            } else {
                self.read_write_bits &= !bit;
            }
        }
        self
    }

    #[cfg(test)]
    pub fn with_write_only(mut self, format: wgpu::TextureFormat, supported: bool) -> Self {
        if let Some(bit) = Self::bit(format) {
            if supported {
                self.write_only_bits |= bit;
            } else {
                self.write_only_bits &= !bit;
            }
        }
        self
    }
}

impl NormFormatCaps {
    /// Nothing known: every such texture falls back.
    pub const NONE: Self = Self {
        r16: None,
        rg16: None,
        rgba16: None,
        rgb10a2: None,
        r16snorm: None,
        rg16snorm: None,
        rgba16snorm: None,
        packed_integer_storage: false,
        r8snorm: None,
        rg8snorm: None,
        rgba8snorm: None,
        r8: None,
        rg8: None,
        integer_storage: 0,
        packed_float_target: false,
        alpha_swizzle: false,
        float32_filterable: false,
        view_formats: false,
        r16f_storage: false,
        rg16f_storage: false,
        msaa_sample_mask: 0,
        avoid_depth32f: false,
        avoid_depth32f_stencil8: false,
    };

    /// Clamps a requested MSAA sample count (rounded up to the next power of two in `[1, 8]`)
    /// down to the highest supported power-of-two sample count for this device's render-target
    /// formats. Devices such as Apple Metal iOS GPUs support `[1, 4]` without `2`, so requesting
    /// `2` safely falls back to `1` and requesting `8` falls back to `4` across both color and
    /// depth attachments.
    pub fn resolve_msaa_samples(&self, requested: u32) -> u32 {
        let mut samples = requested.clamp(1, 8).next_power_of_two().min(8);
        if self.msaa_sample_mask == 0 {
            return samples;
        }
        while samples > 1 && (self.msaa_sample_mask & (samples as u8)) == 0 {
            samples >>= 1;
        }
        samples
    }

    /// The device's, from its adapter. The device asks for the adapter's features when it is
    /// made, so it has the 16-bit normalized formats exactly where the adapter does.
    pub fn query(adapter: &wgpu::Adapter, device_features: wgpu::Features) -> Self {
        Self::query_with_swizzle(adapter, device_features, false)
    }

    /// As [`Self::query`], recording whether the created device supports native texture view
    /// channel swizzles (`wgpu::Device::supports_texture_view_swizzle`).
    pub fn query_with_swizzle(
        adapter: &wgpu::Adapter,
        device_features: wgpu::Features,
        alpha_swizzle: bool,
    ) -> Self {
        let features = |format: wgpu::TextureFormat| {
            if device_features.contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES) {
                adapter.get_texture_format_features(format)
            } else {
                format.guaranteed_format_features(device_features)
            }
        };
        let norm16 = device_features.contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM);
        let packed_float_target = {
            use wgpu::{TextureFormatFeatureFlags as Flags, TextureUsages as U};
            let f = features(wgpu::TextureFormat::Rg11b10Ufloat);
            f.allowed_usages
                .contains(U::TEXTURE_BINDING | U::COPY_SRC | U::COPY_DST | U::RENDER_ATTACHMENT)
                && f.flags.contains(Flags::FILTERABLE | Flags::BLENDABLE)
        };
        let format_msaa_mask = |format: wgpu::TextureFormat| {
            let flags = features(format).flags;
            let mut mask = 1u8;
            for s in [2u32, 4, 8] {
                if flags.sample_count_supported(s) {
                    mask |= s as u8;
                }
            }
            mask
        };
        let mut msaa_sample_mask = format_msaa_mask(wgpu::TextureFormat::Rgba8Unorm)
            & format_msaa_mask(wgpu::TextureFormat::Bgra8Unorm)
            & format_msaa_mask(wgpu::TextureFormat::Rgba16Float)
            & format_msaa_mask(wgpu::TextureFormat::Depth24PlusStencil8)
            & format_msaa_mask(wgpu::TextureFormat::Depth32Float);
        if device_features.contains(wgpu::Features::DEPTH32FLOAT_STENCIL8) {
            msaa_sample_mask &= format_msaa_mask(wgpu::TextureFormat::Depth32FloatStencil8);
        }
        if packed_float_target {
            msaa_sample_mask &= format_msaa_mask(wgpu::TextureFormat::Rg11b10Ufloat);
        }
        Self {
            r16: norm16.then(|| features(wgpu::TextureFormat::R16Unorm)),
            rg16: norm16.then(|| features(wgpu::TextureFormat::Rg16Unorm)),
            rgba16: norm16.then(|| features(wgpu::TextureFormat::Rgba16Unorm)),
            rgb10a2: Some(features(wgpu::TextureFormat::Rgb10a2Unorm)),
            r16snorm: norm16.then(|| features(wgpu::TextureFormat::R16Snorm)),
            rg16snorm: norm16.then(|| features(wgpu::TextureFormat::Rg16Snorm)),
            rgba16snorm: norm16.then(|| features(wgpu::TextureFormat::Rgba16Snorm)),
            packed_integer_storage: storage_read_write(features(wgpu::TextureFormat::Rgb10a2Uint)),
            r8snorm: Some(features(wgpu::TextureFormat::R8Snorm)),
            rg8snorm: Some(features(wgpu::TextureFormat::Rg8Snorm)),
            rgba8snorm: Some(features(wgpu::TextureFormat::Rgba8Snorm)),
            r8: Some(features(wgpu::TextureFormat::R8Unorm)),
            rg8: Some(features(wgpu::TextureFormat::Rg8Unorm)),
            integer_storage: INTEGER_FORMATS
                .iter()
                .enumerate()
                .filter(|(_, f)| storage_read_write(features(**f)))
                .fold(0, |bits, (i, _)| bits | 1 << i),
            packed_float_target,
            alpha_swizzle,
            float32_filterable: device_features.contains(wgpu::Features::FLOAT32_FILTERABLE),
            view_formats: adapter
                .get_downlevel_capabilities()
                .flags
                .contains(wgpu::DownlevelFlags::VIEW_FORMATS),
            r16f_storage: features(wgpu::TextureFormat::R16Float)
                .allowed_usages
                .contains(wgpu::TextureUsages::STORAGE_BINDING),
            rg16f_storage: features(wgpu::TextureFormat::Rg16Float)
                .allowed_usages
                .contains(wgpu::TextureUsages::STORAGE_BINDING),
            msaa_sample_mask,
            avoid_depth32f: false,
            avoid_depth32f_stencil8: false,
        }
    }

    /// On OpenGL / OpenGL ES (`wgpu::Backend::Gl`), runs a tiny headless render pass to verify
    /// that floating-point depth FBO attachments (`Depth32Float`, `Depth32FloatStencil8`)
    /// actually clip primitives outside `z ∈ [0, w]`.
    ///
    /// Some GLES translation layers (measured on Android Emulator OpenGL ES Translator over
    /// macOS `4.1 Metal - 90.5`) disable clip-volume Z-clipping whenever a `GL_DEPTH_COMPONENT32F`
    /// or `GL_DEPTH32F_STENCIL8` attachment is bound, while fixed-point `GL_DEPTH_COMPONENT24`
    /// and `GL_DEPTH24_STENCIL8` clip cleanly. When the probe detects unclipped fragments on a
    /// float depth format, the corresponding `avoid_depth32f*` flag is set so
    /// [`super::depth_format_with_caps`] selects 24-bit fixed-point depth storage instead.
    ///
    /// Non-GL backends return `self` untouched with zero GPU work.
    pub fn with_gl_float_depth_clip_probe(
        mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        adapter_info: &wgpu::AdapterInfo,
    ) -> Self {
        if adapter_info.backend != wgpu::Backend::Gl {
            return self;
        }
        let (clips_32f, clips_32fs8) = probe_gl_float_depth_clipping(device, queue, adapter_info);
        self.avoid_depth32f = !clips_32f;
        self.avoid_depth32f_stencil8 = !clips_32fs8;
        self
    }
}

/// Interprets the green-channel readback `[in_frustum, below_zero, above_one]` from the GL
/// float-depth frustum-clipping probe:
/// - `Some(true)`: positive control drew and both out-of-frustum quads (`z < 0`, `z > 1`) clipped.
/// - `Some(false)`: positive control drew and at least one out-of-frustum quad was NOT clipped.
/// - `None`: positive control did not draw (probe inconclusive; callers assume clipping works).
pub(crate) fn evaluate_float_depth_clip_readback(
    in_frustum_g: u8,
    below_zero_g: u8,
    above_one_g: u8,
) -> Option<bool> {
    if in_frustum_g < 128 {
        return None;
    }
    Some(below_zero_g < 128 && above_one_g < 128)
}

fn probe_gl_float_depth_clipping(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    adapter_info: &wgpu::AdapterInfo,
) -> (bool, bool) {
    const WIDTH: u32 = 64;
    const HEIGHT: u32 = 4;
    const ROW_BYTES: u32 = WIDTH * 4;
    const PROBE_WGSL: &str = r#"
@vertex
fn vs(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {
    let quad = vid / 6u;
    let corner = vid % 6u;
    let x0 = -1.0 + f32(quad) * 0.5;
    let x1 = x0 + 0.5;
    var x = x0;
    var y = -1.0;
    if (corner == 1u || corner == 2u || corner == 4u) {
        x = x1;
    }
    if (corner == 2u || corner == 4u || corner == 5u) {
        y = 1.0;
    }
    var z = 0.5;
    if (quad == 1u) {
        z = -0.05;
    } else if (quad == 2u) {
        z = 1.10;
    }
    return vec4<f32>(x, y, z, 1.0);
}

@fragment
fn fs() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 1.0, 0.0, 1.0);
}
"#;

    let setup_oom_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let setup_internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("unbound gl float-depth clip probe"),
        source: wgpu::ShaderSource::Wgsl(PROBE_WGSL.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("unbound gl float-depth clip probe layout"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    let color_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound gl float-depth clip probe color"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound gl float-depth clip probe readback"),
        size: u64::from(ROW_BYTES * HEIGHT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let setup_internal_err = crate::device::block_on(setup_internal_scope.pop());
    let setup_oom_err = crate::device::block_on(setup_oom_scope.pop());
    if let Some(err) = setup_internal_err.or(setup_oom_err) {
        tracing::warn!(
            "GL float-depth clip probe setup failed on {} ({}): {err}; keeping float depth formats",
            adapter_info.name,
            adapter_info.driver_info
        );
        return (true, true);
    }

    let probe_one = |depth_format: wgpu::TextureFormat| -> bool {
        let oom_scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal_scope = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("unbound gl float-depth clip probe depth"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: depth_format,
            usage: super::sampler::depth_texture_usage(1),
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("unbound gl float-depth clip probe pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                unclipped_depth: false,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(false),
                // `Always` isolates frustum Z-clipping from depth-compare rejection: on drivers
                // that disable Z-clipping on float depth FBOs without clamping window Z to [0, 1],
                // `GreaterEqual` against clear 0.0 would reject `z = -0.05` and mask the leak.
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("unbound gl float-depth clip probe encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("unbound gl float-depth clip probe pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: depth_format
                        .has_stencil_aspect()
                        .then_some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(0),
                            store: wgpu::StoreOp::Discard,
                        }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.draw(0..18, 0..1);
        }
        encoder.copy_texture_to_buffer(
            color_tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ROW_BYTES),
                    rows_per_image: Some(HEIGHT),
                },
            },
            wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let internal_err = crate::device::block_on(internal_scope.pop());
        let oom_err = crate::device::block_on(oom_scope.pop());
        let mapped_ok = matches!(rx.try_recv(), Ok(Ok(())));
        if let Some(err) = internal_err.or(oom_err) {
            tracing::warn!(
                "GL float-depth clip probe GPU error for {depth_format:?} on {} ({}): {err}; keeping format",
                adapter_info.name,
                adapter_info.driver_info
            );
            if mapped_ok {
                readback.unmap();
            }
            return true;
        }
        if !mapped_ok {
            tracing::warn!(
                "GL float-depth clip probe readback failed for {depth_format:?} on {} ({}); keeping format",
                adapter_info.name,
                adapter_info.driver_info
            );
            return true;
        }
        let result = {
            let mapped = match slice.get_mapped_range() {
                Ok(m) => m,
                Err(_) => return true,
            };
            let row_offset = 2 * ROW_BYTES as usize;
            let g0 = mapped[row_offset + 8 * 4 + 1];
            let g1 = mapped[row_offset + 24 * 4 + 1];
            let g2 = mapped[row_offset + 40 * 4 + 1];
            (g0, g1, g2)
        };
        readback.unmap();

        match evaluate_float_depth_clip_readback(result.0, result.1, result.2) {
            Some(true) => true,
            Some(false) => {
                tracing::warn!(
                    "GL driver {} ({}) disables frustum Z-clipping on {depth_format:?} \
                     (probe green: in_frustum={}, z<0={}, z>1={}); downgrading to 24-bit fixed-point depth",
                    adapter_info.name,
                    adapter_info.driver_info,
                    result.0,
                    result.1,
                    result.2,
                );
                false
            }
            None => {
                tracing::warn!(
                    "GL float-depth clip probe inconclusive for {depth_format:?} on {} ({}) \
                     (in_frustum={}, z<0={}, z>1={}); keeping format",
                    adapter_info.name,
                    adapter_info.driver_info,
                    result.0,
                    result.1,
                    result.2,
                );
                true
            }
        }
    };

    let clips_32f = probe_one(wgpu::TextureFormat::Depth32Float);
    let clips_32fs8 = if device
        .features()
        .contains(wgpu::Features::DEPTH32FLOAT_STENCIL8)
    {
        probe_one(wgpu::TextureFormat::Depth32FloatStencil8)
    } else {
        true
    };
    (clips_32f, clips_32fs8)
}

/// The renderer's device's [`NormFormatCaps`] (none until the renderer reads them).
static NORM_FORMAT_CAPS: RwLock<NormFormatCaps> = RwLock::new(NormFormatCaps::NONE);

/// Records the device's [`NormFormatCaps`], read when the renderer starts.
pub fn set_norm_format_caps(caps: NormFormatCaps) {
    *NORM_FORMAT_CAPS.write().unwrap_or_else(|e| e.into_inner()) = caps;
}

pub(crate) fn norm_format_caps() -> NormFormatCaps {
    *NORM_FORMAT_CAPS.read().unwrap_or_else(|e| e.into_inner())
}

/// The format a normalized 16-bit, 10-10-10-2 or signed normalized 8-bit code is stored in, or
/// why this device cannot keep it. Every such texture must be one the device samples, filters, copies, draws into and
/// blends, whatever its own use, so render textures and textures of one format stay
/// copy-compatible (Graphics.CopyTexture). A multisampled target also needs the sample count
/// and resolving, and one kernels write (enableRandomWrite) storage access.
pub fn norm_format(
    code: i32,
    caps: &NormFormatCaps,
    render_target: bool,
    random_write: bool,
    samples: u32,
) -> Result<wgpu::TextureFormat, String> {
    use wgpu::{TextureFormat as F, TextureFormatFeatureFlags as Flags, TextureUsages as U};
    let (format, features) = match code {
        texture_format::RG16_UNORM => (F::Rg16Unorm, caps.rg16),
        texture_format::RGBA16_UNORM => (F::Rgba16Unorm, caps.rgba16),
        texture_format::RGB10A2_UNORM => (F::Rgb10a2Unorm, caps.rgb10a2),
        texture_format::R16_UNORM => (F::R16Unorm, caps.r16),
        texture_format::R16_SNORM => (F::R16Snorm, caps.r16snorm),
        texture_format::RG16_SNORM => (F::Rg16Snorm, caps.rg16snorm),
        texture_format::RGBA16_SNORM | texture_format::RGB16_SNORM => {
            (F::Rgba16Snorm, caps.rgba16snorm)
        }
        texture_format::R8_SNORM => (F::R8Snorm, caps.r8snorm),
        texture_format::RG8_SNORM => (F::Rg8Snorm, caps.rg8snorm),
        texture_format::RGBA8_SNORM => (F::Rgba8Snorm, caps.rgba8snorm),
        texture_format::R8_UNORM => (F::R8Unorm, caps.r8),
        texture_format::RG8_UNORM => (F::Rg8Unorm, caps.rg8),
        _ => {
            return Err(format!(
                "format code {code} is not a normalized 16-bit, 10-10-10-2, signed normalized 8-bit or one- or two-channel 8-bit code"
            ));
        }
    };
    let Some(features) = features else {
        return Err(match format {
            F::R8Unorm | F::Rg8Unorm => {
                format!("{format:?}: the device's formats are not known yet")
            }
            _ => format!(
                "{format:?} needs the TEXTURE_FORMAT_16BIT_NORM device feature, which this device does not have"
            ),
        });
    };
    let usages = U::TEXTURE_BINDING | U::COPY_SRC | U::COPY_DST | U::RENDER_ATTACHMENT;
    if !features.allowed_usages.contains(usages)
        || !features
            .flags
            .contains(Flags::FILTERABLE | Flags::BLENDABLE)
    {
        return Err(format!(
            "this device cannot sample, filter, copy, draw into and blend {format:?}"
        ));
    }
    if render_target
        && samples > 1
        && !(features.flags.sample_count_supported(samples)
            && features.flags.contains(Flags::MULTISAMPLE_RESOLVE))
    {
        return Err(format!(
            "this device cannot draw into {format:?} with {samples} samples"
        ));
    }
    // Kernels' 16-bit normalized storage also needs TEXTURE_FORMAT_16BIT_NORM (wgpu validates
    // their shaders with it), which a format without features above lacks.
    if random_write {
        if code == texture_format::RGB16_SNORM {
            return Err("three-channel signed targets do not support writable storage".into());
        }
        if !features.allowed_usages.contains(U::STORAGE_BINDING)
            || !features
                .flags
                .contains(Flags::STORAGE_WRITE_ONLY | Flags::STORAGE_READ_WRITE)
        {
            return Err(format!(
                "this device cannot let kernels read and write {format:?}"
            ));
        }
    }
    Ok(format)
}

/// Why a texture is not stored in its code's own format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatFallback {
    /// A code outside the protocol's table (an error: no producer sends one).
    Unknown(String),
    /// A format this device cannot keep for the texture's use.
    Unsupported(String),
    /// A compressed format transcoded to another hardware compressed format on this device.
    Transcoded(String),
}

/// The format a packet's texture is stored in and its bytes per texel on the GPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureStorage {
    pub format: wgpu::TextureFormat,
    pub bytes_per_pixel: u32,
    /// Set when the texture is stored as linear RGBA8 instead of its code's format.
    pub fallback: Option<FormatFallback>,
}

/// The storage of a packet's format code. `samples` is a render target's MSAA sample count.
pub fn texture_storage(t: &owned::Texture, samples: u32, caps: &NormFormatCaps) -> TextureStorage {
    let compressed = block_format(t.format).filter(|_| !t.render_target);
    let stored = |format: wgpu::TextureFormat, bytes_per_pixel: u32| TextureStorage {
        format,
        bytes_per_pixel,
        fallback: None,
    };
    let rgba8 = |fallback: FormatFallback| TextureStorage {
        format: wgpu::TextureFormat::Rgba8Unorm,
        bytes_per_pixel: 4,
        fallback: Some(fallback),
    };
    if let Err(why) = texture_format::validate(t.format) {
        // As the default color target, so the handle still names a texture.
        return rgba8(FormatFallback::Unknown(why));
    }
    match t.format {
        2 => stored(wgpu::TextureFormat::Rgba16Float, 8),
        6 if !t.random_write && !caps.float32_filterable => {
            stored(wgpu::TextureFormat::R16Float, 2)
        }
        6 => stored(wgpu::TextureFormat::R32Float, 4),
        9 if !t.random_write && !caps.float32_filterable => {
            stored(wgpu::TextureFormat::Rgba16Float, 8)
        }
        9 => stored(wgpu::TextureFormat::Rgba32Float, 16),
        10 if !t.random_write && !caps.float32_filterable => {
            stored(wgpu::TextureFormat::Rg16Float, 4)
        }
        10 => stored(wgpu::TextureFormat::Rg32Float, 8),
        11 if t.random_write && !caps.r16f_storage => stored(wgpu::TextureFormat::R32Float, 4),
        11 => stored(wgpu::TextureFormat::R16Float, 2),
        12 if t.random_write && !caps.rg16f_storage => stored(wgpu::TextureFormat::Rgba16Float, 8),
        12 => stored(wgpu::TextureFormat::Rg16Float, 4),
        4 if caps.packed_float_target && !t.random_write => {
            stored(wgpu::TextureFormat::Rg11b10Ufloat, 4)
        }
        4 => stored(wgpu::TextureFormat::Rgba16Float, 8),
        texture_format::ALPHA8 if !t.render_target && !t.random_write && caps.alpha_swizzle => {
            match norm_format(texture_format::R8_UNORM, caps, false, false, 1) {
                Ok(format) => stored(format, 1),
                Err(why) => rgba8(FormatFallback::Unsupported(why)),
            }
        }
        texture_format::RG16_UNORM..=texture_format::R16_UNORM
        | texture_format::R8_SNORM..=texture_format::RGBA8_SNORM
        | texture_format::R16_SNORM..=texture_format::RGB16_SNORM
        | texture_format::R8_UNORM
        | texture_format::RG8_UNORM => {
            // Where the device cannot keep them, linear RGBA8: what they were before they had
            // codes of their own.
            match norm_format(t.format, caps, t.render_target, t.random_write, samples) {
                Ok(format) => stored(format, format.block_copy_size(None).unwrap_or(4)),
                Err(why) => rgba8(FormatFallback::Unsupported(why)),
            }
        }
        texture_format::RGB10A2_UINT => {
            if !t.random_write || caps.packed_integer_storage {
                stored(wgpu::TextureFormat::Rgb10a2Uint, 4)
            } else {
                // As the integer formats kernels cannot read and write on the device: four
                // unsigned 32-bit channels (Metal does not let kernels write this format).
                let wide = wgpu::TextureFormat::Rgba32Uint;
                TextureStorage {
                    format: wide,
                    bytes_per_pixel: 16,
                    fallback: Some(FormatFallback::Unsupported(format!(
                        "this device cannot let kernels read and write {:?}: kept as {wide:?} \
                         (values are not narrowed to 10/10/10/2 bits)",
                        wgpu::TextureFormat::Rgb10a2Uint
                    ))),
                }
            }
        }
        texture_format::INTEGER_FIRST..=texture_format::INTEGER_LAST => {
            let i = (t.format - texture_format::INTEGER_FIRST) as usize;
            let format = INTEGER_FORMATS[i];
            if !t.random_write || caps.integer_storage & 1 << i != 0 {
                stored(format, format.block_copy_size(None).unwrap_or(4))
            } else {
                // Four 32-bit channels of the same signedness, which kernels read and write on
                // every device Unbound runs on (Vulkan; Metal's read-write tier 2).
                let wide = INTEGER_FORMATS[16 + i % 2];
                TextureStorage {
                    format: wide,
                    bytes_per_pixel: 16,
                    fallback: Some(FormatFallback::Unsupported(format!(
                        "this device cannot let kernels read and write {format:?}: kept as {wide:?}"
                    ))),
                }
            }
        }
        _ if compressed.is_some() => stored(compressed.unwrap(), 0),
        _ => stored(wgpu::TextureFormat::Rgba8Unorm, 4),
    }
}

/// Logs a texture's format fallback, once per code and reason.
pub(super) fn report_fallback(code: i32, fallback: &FormatFallback) {
    static REPORTED: Mutex<BTreeSet<(i32, String)>> = Mutex::new(BTreeSet::new());
    let (FormatFallback::Unknown(why)
    | FormatFallback::Unsupported(why)
    | FormatFallback::Transcoded(why)) = fallback;
    if !REPORTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((code, why.clone()))
    {
        return;
    }
    match fallback {
        FormatFallback::Unknown(why) => tracing::error!(
            "texture upload rejected ({why}): the texture is made as linear RGBA8 instead"
        ),
        FormatFallback::Transcoded(why) => {
            tracing::info!("Unbound: compressed texture transcoded (format code {code}): {why}");
        }
        FormatFallback::Unsupported(why) if texture_format::astc_unity(code).is_some() => {
            tracing::warn!(
                "Unbound: ASTC texture decoded to {}: {why}",
                if code >= texture_format::ASTC_HDR_FIRST {
                    "RGBA16F"
                } else {
                    "RGBA8"
                }
            );
        }
        FormatFallback::Unsupported(why) if integer_format(code).is_some() => {
            tracing::warn!("Unbound: a render texture of format code {code}: {why}")
        }
        FormatFallback::Unsupported(why) => tracing::warn!(
            "Unbound: a texture of format code {code} is kept as linear RGBA8 (8 bits per channel, not its own precision): {why}"
        ),
    }
}

/// A texture's storage in the screen's channel order when it is stored as the screen is (a
/// screen camera's stand-in; the executor keeps the flag only where the screen is blue first):
/// 8-bit colors blue first, other storages as they are.
/// Whether `format` supports `wgpu::TextureUsages::STORAGE_BINDING` on `device` given the
/// probed `NormFormatCaps`. Used before allocating a texture with `enableRandomWrite` so
/// incompatible formats degrade cleanly instead of triggering a wgpu validation panic.
pub(crate) fn format_supports_storage_binding(
    format: wgpu::TextureFormat,
    device_features: wgpu::Features,
    caps: &NormFormatCaps,
) -> bool {
    use wgpu::{TextureFormat as F, TextureUsages as U};
    if format
        .guaranteed_format_features(device_features)
        .allowed_usages
        .contains(U::STORAGE_BINDING)
    {
        return true;
    }
    let has_norm_storage = |feats: Option<wgpu::TextureFormatFeatures>| {
        feats.is_some_and(|f| f.allowed_usages.contains(U::STORAGE_BINDING))
    };
    match format {
        F::R16Float => caps.r16f_storage,
        F::Rg16Float => caps.rg16f_storage,
        F::R8Unorm => has_norm_storage(caps.r8),
        F::Rg8Unorm => has_norm_storage(caps.rg8),
        F::R16Unorm => has_norm_storage(caps.r16),
        F::Rg16Unorm => has_norm_storage(caps.rg16),
        F::Rgba16Unorm => has_norm_storage(caps.rgba16),
        F::Rgb10a2Unorm => has_norm_storage(caps.rgb10a2),
        F::R8Snorm => has_norm_storage(caps.r8snorm),
        F::Rg8Snorm => has_norm_storage(caps.rg8snorm),
        F::Rgba8Snorm => has_norm_storage(caps.rgba8snorm),
        F::R16Snorm => has_norm_storage(caps.r16snorm),
        F::Rg16Snorm => has_norm_storage(caps.rg16snorm),
        F::Rgba16Snorm => has_norm_storage(caps.rgba16snorm),
        F::Rgb10a2Uint => caps.packed_integer_storage,
        other => INTEGER_FORMATS
            .iter()
            .position(|&f| f == other)
            .is_some_and(|i| caps.integer_storage & (1 << i) != 0),
    }
}

pub(super) fn screen_ordered(
    format: wgpu::TextureFormat,
    screen_order: bool,
) -> wgpu::TextureFormat {
    match format {
        wgpu::TextureFormat::Rgba8Unorm if screen_order => wgpu::TextureFormat::Bgra8Unorm,
        _ => format,
    }
}
