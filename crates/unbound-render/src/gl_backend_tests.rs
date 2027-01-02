//! The OpenGL backend's capabilities the renderer relies on, on a real OpenGL device (skipped
//! without an EGL desktop OpenGL one): its 4.5 context, views in another format and of one layer,
//! textures with view formats that are only drawn into, multisampled textures that are also
//! sampled, the sampler LOD bias and the EGL context a thread had current
//! (vendor/wgpu-sampler/PATCHES.md, OpenGL device).
use wgpu::hal::api::Gles;
use wgpu::util::DeviceExt;

/// A device of wgpu's OpenGL backend on desktop OpenGL, which must be a 4.5 context; None
/// without one (no EGL, OpenGL ES only).
fn gl_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::GL,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let adapter = crate::device::block_on(instance.enumerate_adapters(wgpu::Backends::GL))
        .into_iter()
        .find(|a| a.get_info().backend == wgpu::Backend::Gl)?;
    let info = adapter.get_info();
    if info.driver_info.starts_with("OpenGL ES") {
        eprintln!("skipped: {info:?} is OpenGL ES");
        return None;
    }
    let version: Vec<u32> = info
        .driver_info
        .split(|c: char| !c.is_ascii_digit())
        .take(2)
        .map(|n| n.parse().unwrap_or(0))
        .collect();
    assert!(
        version >= vec![4, 5],
        "a desktop OpenGL context below 4.5: {info:?}"
    );
    // The adapter's features and limits, as the renderer's device has them.
    crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("gl backend test"),
        required_features: adapter.features(),
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .ok()
}

const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn texture(
    device: &wgpu::Device,
    size: (u32, u32, u32),
    levels: u32,
    samples: u32,
    usage: wgpu::TextureUsages,
    view_formats: &[wgpu::TextureFormat],
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("gl backend test"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: size.2,
        },
        mip_level_count: levels,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET,
        usage,
        view_formats,
    })
}

/// Level 0, layer 0 of a 4x4 RGBA8 texture, row by row.
fn read(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Vec<[u8; 4]> {
    read_layer(device, queue, texture, 0)
}

/// Level 0 of a layer of a 4x4 RGBA8 texture, row by row.
fn read_layer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    layer: u32,
) -> Vec<[u8; 4]> {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 256 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            ..texture.as_image_copy()
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buffer.slice(..).get_mapped_range().unwrap();
    (0..16)
        .map(|i| {
            let at = (i / 4) * 256 + (i % 4) * 4;
            [data[at], data[at + 1], data[at + 2], data[at + 3]]
        })
        .collect()
}

fn clear(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    resolve: Option<&wgpu::TextureView>,
    color: wgpu::Color,
) {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: resolve,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(color),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
}

/// What a draw's fragment shader reads at binding 0 (and, when it samples, a sampler at 1).
struct Source<'a> {
    view: &'a wgpu::TextureView,
    sample_type: wgpu::TextureSampleType,
    dimension: wgpu::TextureViewDimension,
    multisampled: bool,
    sampler: Option<&'a wgpu::Sampler>,
}

/// Draws a 4x4 target with `fragment` (WGSL: `fs`, reading `t` and maybe `s`, declared by
/// `declarations`) over `source`.
fn draw(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    declarations: &str,
    fragment: &str,
    source: Source,
) -> Vec<[u8; 4]> {
    let code = format!(
        "{declarations}\n\
         @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{\n\
         let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));\n\
         return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);\n}}\n{fragment}"
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(code.into()),
    });
    let mut entries = vec![wgpu::BindGroupLayoutEntry {
        binding: 0,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: source.sample_type,
            view_dimension: source.dimension,
            multisampled: source.multisampled,
        },
        count: None,
    }];
    let mut resources = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: wgpu::BindingResource::TextureView(source.view),
    }];
    if let Some(sampler) = source.sampler {
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        });
        resources.push(wgpu::BindGroupEntry {
            binding: 1,
            resource: wgpu::BindingResource::Sampler(sampler),
        });
    }
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &entries,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(
            &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            }),
        ),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(TARGET.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &resources,
    });
    let target = texture(
        device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    let target_view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
    queue.submit([encoder.finish()]);
    read(device, queue, &target)
}

/// A sampled 2D float texture at 0 and a filtering sampler at 1.
const SAMPLED: &str =
    "@group(0) @binding(0) var t: texture_2d<f32>;\n@group(0) @binding(1) var s: sampler;";

fn sampled<'a>(view: &'a wgpu::TextureView, sampler: &'a wgpu::Sampler) -> Source<'a> {
    Source {
        view,
        sample_type: wgpu::TextureSampleType::Float { filterable: true },
        dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
        sampler: Some(sampler),
    }
}

#[test]
fn an_srgb_view_of_a_linear_texture_encodes_what_it_renders() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
    let srgb = [wgpu::TextureFormat::Rgba8UnormSrgb];
    let encoded = texture(&device, (4, 4, 1), 1, 1, usage, &srgb);
    let plain = texture(&device, (4, 4, 1), 1, 1, usage, &srgb);
    // sRGB 128/255 in linear (alpha is never encoded).
    let gray = wgpu::Color {
        r: 0.215_860_5,
        g: 0.215_860_5,
        b: 0.215_860_5,
        a: 1.0,
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    let srgb_view = encoded.create_view(&wgpu::TextureViewDescriptor {
        format: Some(wgpu::TextureFormat::Rgba8UnormSrgb),
        ..Default::default()
    });
    clear(&mut encoder, &srgb_view, None, gray);
    // The control: the texture's own format stores the value as it is.
    clear(
        &mut encoder,
        &plain.create_view(&Default::default()),
        None,
        gray,
    );
    queue.submit([encoder.finish()]);
    assert_eq!(read(&device, &queue, &encoded)[5], [128, 128, 128, 255]);
    assert_eq!(read(&device, &queue, &plain)[5], [55, 55, 55, 255]);
}

#[test]
fn a_view_of_one_layer_samples_that_layer() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    let layers = texture(
        &device,
        (4, 4, 2),
        1,
        1,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        &[],
    );
    let mut texels = [255u8, 0, 0, 255].repeat(16);
    texels.extend([0u8, 255, 0, 255].repeat(16));
    queue.write_texture(
        layers.as_image_copy(),
        &texels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16),
            rows_per_image: Some(4),
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 2,
        },
    );
    let sampler = device.create_sampler(&Default::default());
    let load = "@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {\n\
                return textureLoad(t, vec2<i32>(p.xy), 0) + 0.0 * textureSample(t, s, p.xy);\n}";
    for (layer, expected) in [(1, [0, 255, 0, 255]), (0, [255, 0, 0, 255])] {
        let view = layers.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: layer,
            array_layer_count: Some(1),
            ..Default::default()
        });
        assert_eq!(
            draw(&device, &queue, SAMPLED, load, sampled(&view, &sampler))[5],
            expected
        );
    }
}

/// A cube texture (six square layers) is drawn into face by face and read back face by face:
/// `Camera.RenderToCubemap`, reflection probes and `Cubemap.GetPixels` do both.
#[test]
fn each_face_of_a_cube_is_drawn_and_read() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    let cube = texture(
        &device,
        (4, 4, 6),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    let shade = |face: u32| (40 * (face + 1)) as u8;
    let mut encoder = device.create_command_encoder(&Default::default());
    for face in 0..6 {
        let view = cube.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: face,
            array_layer_count: Some(1),
            ..Default::default()
        });
        let value = f64::from(shade(face)) / 255.0;
        clear(
            &mut encoder,
            &view,
            None,
            wgpu::Color {
                r: value,
                g: value,
                b: value,
                a: 1.0,
            },
        );
    }
    queue.submit([encoder.finish()]);
    for face in 0..6 {
        let s = shade(face);
        assert_eq!(
            read_layer(&device, &queue, &cube, face)[5],
            [s, s, s, 255],
            "face {face}"
        );
    }
    // A face is copied out into a 2D texture, and a 2D texture into a face.
    let flat = |usage| texture(&device, (4, 4, 1), 1, 1, usage, &[]);
    let out = flat(wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC);
    let whole_level = wgpu::Extent3d {
        width: 4,
        height: 4,
        depth_or_array_layers: 1,
    };
    let face = |texture, z| wgpu::TexelCopyTextureInfo {
        origin: wgpu::Origin3d { x: 0, y: 0, z },
        ..wgpu::Texture::as_image_copy(texture)
    };
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_texture(face(&cube, 3), out.as_image_copy(), whole_level);
    queue.submit([encoder.finish()]);
    let s = shade(3);
    assert_eq!(read(&device, &queue, &out)[5], [s, s, s, 255]);
    let into = texture(
        &device,
        (4, 4, 6),
        1,
        1,
        wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_texture(out.as_image_copy(), face(&into, 4), whole_level);
    // Several faces in one copy.
    encoder.copy_texture_to_texture(
        face(&cube, 0),
        face(&into, 0),
        wgpu::Extent3d {
            depth_or_array_layers: 2,
            ..whole_level
        },
    );
    queue.submit([encoder.finish()]);
    for (layer, shade) in [(4, shade(3)), (0, shade(0)), (1, shade(1)), (5, 0)] {
        let alpha = if shade == 0 { 0 } else { 255 };
        assert_eq!(
            read_layer(&device, &queue, &into, layer)[5],
            [shade, shade, shade, alpha],
            "copied face {layer}"
        );
    }
    // The cube samples each face in its direction.
    let whole = cube.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let declarations = "@group(0) @binding(0) var t: texture_cube<f32>;\n\
                        @group(0) @binding(1) var s: sampler;\n";
    let sample = |direction: &str| {
        let fragment = format!(
            "@fragment fn fs() -> @location(0) vec4<f32> {{\n\
             return textureSample(t, s, vec3<f32>({direction}));\n}}"
        );
        let source = Source {
            view: &whole,
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            dimension: wgpu::TextureViewDimension::Cube,
            multisampled: false,
            sampler: Some(&sampler),
        };
        draw(&device, &queue, declarations, &fragment, source)[5]
    };
    for (face, direction) in [
        "1.0, 0.0, 0.0",
        "-1.0, 0.0, 0.0",
        "0.0, 1.0, 0.0",
        "0.0, -1.0, 0.0",
        "0.0, 0.0, 1.0",
        "0.0, 0.0, -1.0",
    ]
    .into_iter()
    .enumerate()
    {
        let s = shade(face as u32);
        assert_eq!(
            sample(direction),
            [s, s, s, 255],
            "direction of face {face}"
        );
    }
    // On the edge two faces share, their texels are filtered together (seamless cube maps), as
    // Unity's devices filter them: halfway between the +X and the +Z face.
    let edge = sample("1.0, 0.0, 1.0")[0];
    let halfway = (u32::from(shade(0)) + u32::from(shade(4))) / 2;
    assert!(
        u32::from(edge).abs_diff(halfway) <= 1,
        "the +X/+Z edge samples {edge}, not {halfway}"
    );
}

/// A volume's slices are read back from any first slice (`AsyncGPUReadback` of a Texture3D's
/// depth range): the first texel of each slice read, in the buffer's order.
#[test]
fn slices_of_a_volume_are_read_from_any_first_slice() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    let volume = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 4,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: TARGET,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let texels: Vec<u8> = (0..4u8)
        .flat_map(|slice| [50 * (slice + 1), 0, 0, 255].repeat(16))
        .collect();
    queue.write_texture(
        volume.as_image_copy(),
        &texels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16),
            rows_per_image: Some(4),
        },
        volume.size(),
    );
    let read_slices = |first: u32, count: u32| -> Vec<u8> {
        // Rows of 256 bytes, 4 rows a slice.
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256 * 4 * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: first,
                },
                ..volume.as_image_copy()
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(4),
                },
            },
            wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: count,
            },
        );
        queue.submit([encoder.finish()]);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = buffer.slice(..).get_mapped_range().unwrap();
        (0..count as usize).map(|i| data[i * 256 * 4]).collect()
    };
    assert_eq!(read_slices(0, 4), [50, 100, 150, 200]);
    assert_eq!(read_slices(1, 2), [100, 150]);
    assert_eq!(read_slices(3, 1), [200]);
}

/// Kernels write textures of desktop OpenGL's image formats in those formats (RW render
/// textures of integer and 10-10-10-2 formats): the texel a kernel stored, as the format keeps
/// it.
#[test]
fn kernels_store_into_desktop_opengl_image_formats() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    let store = |format: wgpu::TextureFormat, name: &str, value: &str| -> Vec<u8> {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "@group(0) @binding(0) var t: texture_storage_2d<{name}, write>;\n\
                     @compute @workgroup_size(1) fn main() {{\n\
                     textureStore(t, vec2<i32>(1, 1), {value});\n}}"
                )
                .into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(
                    &texture.create_view(&Default::default()),
                ),
            }],
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256 * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        queue.submit([encoder.finish()]);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = buffer.slice(..).get_mapped_range().unwrap();
        let texel = format.block_copy_size(None).unwrap() as usize;
        // The texel at (1, 1).
        data[256 + texel..256 + 2 * texel].to_vec()
    };
    // One 16-bit channel: the others are not kept.
    assert_eq!(
        store(
            wgpu::TextureFormat::R16Sint,
            "r16sint",
            "vec4<i32>(-5, 7, 9, 11)"
        ),
        (-5i16).to_le_bytes()
    );
    assert_eq!(
        store(
            wgpu::TextureFormat::Rg8Uint,
            "rg8uint",
            "vec4<u32>(200u, 7u, 9u, 11u)"
        ),
        [200, 7]
    );
    // Ten bits a color and two of alpha: 0.678 is stored as two thirds.
    let packed = store(
        wgpu::TextureFormat::Rgb10a2Unorm,
        "rgb10a2unorm",
        "vec4<f32>(1.0, 0.0, 0.0, 0.678)",
    );
    let packed = u32::from_le_bytes([packed[0], packed[1], packed[2], packed[3]]);
    assert_eq!((packed & 0x3ff, packed >> 30), (1023, 2));
}

/// Signed normalized targets are drawn into where the driver draws into them (URP's normals
/// texture is `R8G8B8A8_SNorm`): negative values are kept.
#[test]
fn a_signed_normalized_target_keeps_negative_values() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Snorm;
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
    let features = device.adapter_info();
    // Creating the target fails validation where the driver has no such framebuffers; the
    // measured NVIDIA driver has them.
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    if let Some(error) = crate::device::block_on(scope.pop()) {
        assert_ne!(features.vendor, 0x10de, "{error}");
        eprintln!("skipped: {features:?} does not draw into {format:?}");
        return;
    }
    let mut encoder = device.create_command_encoder(&Default::default());
    clear(
        &mut encoder,
        &target.create_view(&Default::default()),
        None,
        wgpu::Color {
            r: -0.5,
            g: 0.5,
            b: -1.0,
            a: 1.0,
        },
    );
    queue.submit([encoder.finish()]);
    let texel = read(&device, &queue, &target)[5].map(|byte| byte as i8);
    assert!(
        (-64..=-63).contains(&texel[0]) && (63..=64).contains(&texel[1]),
        "{texel:?}"
    );
    assert_eq!(texel[2..], [-127, 127]);
}

#[test]
fn a_sampled_multisampled_texture_renders_resolves_and_is_read() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    let msaa = texture(
        &device,
        (4, 4, 1),
        1,
        4,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        &[],
    );
    let resolved = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    // Its depth, also sampled: the depth copies read it as an unfilterable float texture.
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 4,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24PlusStencil8,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let msaa_view = msaa.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &msaa_view,
            depth_slice: None,
            resolve_target: Some(&resolved.create_view(&Default::default())),
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &depth.create_view(&Default::default()),
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(0.25),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    });
    queue.submit([encoder.finish()]);
    assert_eq!(read(&device, &queue, &resolved)[5], [0, 0, 255, 255]);
    let load = "@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {\n\
                return textureLoad(t, vec2<i32>(p.xy), 3);\n}";
    let multisampled = "@group(0) @binding(0) var t: texture_multisampled_2d<f32>;";
    let unfilterable = |view| Source {
        view,
        sample_type: wgpu::TextureSampleType::Float { filterable: false },
        dimension: wgpu::TextureViewDimension::D2,
        multisampled: true,
        sampler: None,
    };
    assert_eq!(
        draw(
            &device,
            &queue,
            multisampled,
            load,
            unfilterable(&msaa_view)
        )[5],
        [0, 0, 255, 255]
    );
    let depth_only = depth.create_view(&wgpu::TextureViewDescriptor {
        aspect: wgpu::TextureAspect::DepthOnly,
        ..Default::default()
    });
    // 0.25 in red; green, blue and alpha as a depth texture reads them (0, 0, 1).
    assert_eq!(
        draw(
            &device,
            &queue,
            multisampled,
            load,
            unfilterable(&depth_only)
        )[5],
        [64, 0, 0, 255]
    );
}

#[test]
fn multisampled_pass_after_renderbuffer_only_pass_draws_cleanly() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    // Pass 1: RENDER_ATTACHMENT-only 1x color and depth targets (allocated as GL renderbuffers).
    let rbo_color = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        &[],
    );
    let rbo_depth = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24PlusStencil8,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    // Pass 2: 4x MSAA texture-backed color and depth targets resolving into a 1x texture.
    let msaa_color = texture(
        &device,
        (4, 4, 1),
        1,
        4,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        &[],
    );
    let msaa_depth = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 4,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24PlusStencil8,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let resolved = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let _pass1 = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &rbo_color.create_view(&Default::default()),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::RED),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &rbo_depth.create_view(&Default::default()),
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
    }
    {
        let _pass2 = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &msaa_color.create_view(&Default::default()),
                depth_slice: None,
                resolve_target: Some(&resolved.create_view(&Default::default())),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::GREEN),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &msaa_depth.create_view(&Default::default()),
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.5),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
    }
    queue.submit([encoder.finish()]);
    assert_eq!(read(&device, &queue, &resolved)[5], [0, 255, 0, 255]);
}

#[test]
fn a_drawn_only_texture_with_view_formats_is_a_texture() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, _queue)) = gl_device() else {
        return;
    };
    let with_views = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        &[wgpu::TextureFormat::Rgba8UnormSrgb],
    );
    // The control: without view formats it stays a renderbuffer.
    let without = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        &[],
    );
    let kind = |t: &wgpu::Texture| {
        let hal = unsafe { t.as_hal::<Gles>() }.expect("an OpenGL texture");
        matches!(hal.inner, wgpu::hal::gles::TextureInner::Texture { .. })
    };
    assert!(kind(&with_views));
    assert!(!kind(&without));
}

#[test]
fn a_context_current_before_the_backend_works_is_current_after() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, _queue)) = gl_device() else {
        return;
    };
    // The same libEGL, loaded again (its handles are the process's).
    let egl = unsafe { khronos_egl::DynamicInstance::<khronos_egl::EGL1_4>::load_required() }
        .expect("libEGL");
    let (display, ours) = {
        let hal = unsafe { device.as_hal::<Gles>() }.expect("an OpenGL device");
        let context = hal.context();
        let display = *context.raw_display().expect("an EGL display");
        let theirs = unsafe { khronos_egl::Context::from_ptr(context.raw_context()) };
        let id = egl
            .query_context(display, theirs, khronos_egl::CONFIG_ID)
            .expect("the context's config");
        let config = egl
            .choose_first_config(display, &[khronos_egl::CONFIG_ID, id, khronos_egl::NONE])
            .unwrap()
            .expect("the context's config");
        egl.bind_api(khronos_egl::OPENGL_API).unwrap();
        // A shared context has the backend's robustness (wgpu asks for robust access first).
        let attributes = |robust: bool| {
            let mut a = vec![
                khronos_egl::CONTEXT_MAJOR_VERSION,
                4,
                khronos_egl::CONTEXT_MINOR_VERSION,
                5,
            ];
            if robust {
                a.extend([
                    khronos_egl::CONTEXT_OPENGL_ROBUST_ACCESS,
                    khronos_egl::TRUE as i32,
                ]);
            }
            a.push(khronos_egl::NONE);
            a
        };
        let ours = egl
            .create_context(display, config, Some(theirs), &attributes(true))
            .or_else(|_| egl.create_context(display, config, Some(theirs), &attributes(false)))
            .expect("a context sharing the backend's");
        (display, ours)
    };
    egl.make_current(display, None, None, Some(ours)).unwrap();
    // Any backend call takes its context and gives the thread's back.
    let _buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    });
    let current = egl.get_current_context();
    egl.make_current(display, None, None, None).unwrap();
    egl.destroy_context(display, ours).unwrap();
    assert_eq!(current, Some(ours));
}

#[test]
fn the_sampler_lod_bias_selects_a_coarser_level() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    let limit = device
        .native_sampler_lod_bias_limit()
        .expect("desktop OpenGL has a LOD bias");
    assert!(limit >= 1.0);
    // Level 0 red, level 1 green, level 2 blue.
    let levels = device.create_texture_with_data(
        &queue,
        &wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 3,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &[
            [255u8, 0, 0, 255].repeat(16),
            [0u8, 255, 0, 255].repeat(4),
            vec![0u8, 0, 255, 255],
        ]
        .concat(),
    );
    let view = levels.create_view(&Default::default());
    let nearest = wgpu::SamplerDescriptor {
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    };
    // One texel per pixel: level 0 without a bias, level 1 with +1, level 0 again with -1.
    let sample = "@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {\n\
                  return textureSample(t, s, p.xy / 4.0);\n}";
    for (bias, expected) in [
        (0.0, [255, 0, 0, 255]),
        (1.0, [0, 255, 0, 255]),
        (-1.0, [255, 0, 0, 255]),
    ] {
        let sampler = device
            .create_sampler_with_lod_bias(&nearest, bias)
            .expect("a biased sampler");
        assert_eq!(
            draw(&device, &queue, SAMPLED, sample, sampled(&view, &sampler))[5],
            expected
        );
    }
}

#[test]
fn a_stage_binds_the_contexts_texture_units() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    // The measured driver gives each stage 32 units (and binds 192 at once): the backend binds
    // 32 textures and samplers, as URP's Lit with probe volumes needs more than 16.
    let limits = device.limits();
    assert_eq!(limits.max_sampled_textures_per_shader_stage, 32);
    assert_eq!(limits.max_samplers_per_shader_stage, 32);
    const COUNT: u32 = 32;
    let sampler = device.create_sampler(&Default::default());
    let views: Vec<wgpu::TextureView> = (0..COUNT)
        .map(|k| {
            let texture = device.create_texture_with_data(
                &queue,
                &wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: TARGET,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &[(k * 8) as u8, 0, 0, 255],
            );
            texture.create_view(&Default::default())
        })
        .collect();
    let mut entries = Vec::new();
    let mut resources = Vec::new();
    let mut declarations = String::new();
    for k in 0..COUNT {
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: 2 * k,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: 2 * k + 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        });
        resources.push(wgpu::BindGroupEntry {
            binding: 2 * k,
            resource: wgpu::BindingResource::TextureView(&views[k as usize]),
        });
        resources.push(wgpu::BindGroupEntry {
            binding: 2 * k + 1,
            resource: wgpu::BindingResource::Sampler(&sampler),
        });
        declarations.push_str(&format!(
            "@group(0) @binding({}) var t{k}: texture_2d<f32>;\n@group(0) @binding({}) var s{k}: sampler;\n",
            2 * k,
            2 * k + 1
        ));
    }
    // Every texture is read; the first, the 17th and the last land in the channels.
    let reads: Vec<String> = (0..COUNT)
        .map(|k| format!("textureSampleLevel(t{k}, s{k}, vec2<f32>(0.5), 0.0).r"))
        .collect();
    let code = format!(
        "{declarations}\
         @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{\n\
         let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));\n\
         return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);\n}}\n\
         @fragment fn fs() -> @location(0) vec4<f32> {{\n\
         let all = {};\n\
         return vec4<f32>(textureSampleLevel(t{last}, s{last}, vec2<f32>(0.5), 0.0).r, \
         textureSampleLevel(t16, s16, vec2<f32>(0.5), 0.0).r, all / {COUNT}.0, 1.0);\n}}",
        reads.join(" + "),
        last = COUNT - 1
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(code.into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &entries,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(
            &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            }),
        ),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(TARGET.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &resources,
    });
    let target = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    let target_view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
    queue.submit([encoder.finish()]);
    // Texture k holds 8k: the last 248, the 17th 128, the mean of 0..248 is 124.
    assert_eq!(read(&device, &queue, &target)[5], [248, 128, 124, 255]);
}

/// Native mirror-clamp follows the context's capability on each axis. Ordinary samplers
/// and the zero-option path remain valid whether or not that capability is present.
#[test]
fn native_mirror_clamp_follows_opengl_support() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, _queue)) = gl_device() else {
        return;
    };
    let supported = device
        .native_sampler_mirror_clamp()
        .expect("OpenGL capability query");
    for axes in [
        [true, false, false],
        [false, true, false],
        [false, false, true],
        [true; 3],
    ] {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let sampler = device.create_sampler_with_native_options(&Default::default(), 0.0, axes);
        assert!(sampler.is_some());
        let error = crate::device::block_on(scope.pop());
        if supported {
            assert!(
                error.is_none(),
                "supported mirror-clamp {axes:?}: {error:?}"
            );
        } else {
            let error = error.expect("unsupported native option must fail");
            assert!(
                error.to_string().contains("mirror-clamp-to-edge"),
                "{error}"
            );
        }
    }
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let _ordinary = device.create_sampler(&Default::default());
    let _native = device.create_sampler_with_native_options(&Default::default(), 0.0, [false; 3]);
    assert!(crate::device::block_on(scope.pop()).is_none());
}

/// Scoped EGL context pinning keeps the GL context current across nested bursts and submissions,
/// preserves a foreign current EGL context, releases cleanly on panic unwind, and does not
/// deadlock against concurrent submissions/allocations from another thread.
#[test]
fn gles_context_pinning_handles_nesting_foreign_context_unwind_and_concurrency() {
    let _gpu_lock = crate::gpu_test_lock();
    use std::sync::Arc;

    let Some((device, queue)) = gl_device() else {
        return;
    };
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let egl = unsafe { khronos_egl::DynamicInstance::<khronos_egl::EGL1_4>::load_required() }
        .expect("libEGL");
    let renderer_ctx = unsafe {
        let hal = device.as_hal::<wgpu::hal::api::Gles>().unwrap();
        khronos_egl::Context::from_ptr(hal.context().raw_context())
    };
    assert_eq!(egl.get_current_context(), None);

    // 1. Nested pinning ACTUALLY keeps the EGL context current across calls and inner drop,
    //    and buffer/texture work + submit produces exact readback.
    let target = device.with_gles_context_pinned(|| {
        assert_eq!(
            egl.get_current_context(),
            Some(renderer_ctx),
            "with_gles_context_pinned must pin the EGL context current"
        );
        let target = device.with_gles_context_pinned(|| {
            assert_eq!(
                egl.get_current_context(),
                Some(renderer_ctx),
                "nested pin must keep the EGL context current"
            );
            let target = texture(
                &device,
                (4, 4, 1),
                1,
                1,
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                &[],
            );
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, &[42u8; 64]);
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target.create_view(&Default::default()),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.2,
                                g: 0.4,
                                b: 0.6,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
            }
            queue.submit([encoder.finish()]);
            assert_eq!(
                egl.get_current_context(),
                Some(renderer_ctx),
                "submit inside pin must not unbind the EGL context"
            );
            target
        });
        assert_eq!(
            egl.get_current_context(),
            Some(renderer_ctx),
            "dropping inner pin must keep outer pinned EGL context current"
        );
        target
    });
    assert_eq!(
        egl.get_current_context(),
        None,
        "dropping outermost pin must release the EGL context"
    );
    assert_eq!(read(&device, &queue, &target)[0], [51, 102, 153, 255]);

    // 2. Panic unwind inside a pinned burst releases the EGL context so another thread can use it.
    let dev_panic = Arc::clone(&device);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        dev_panic.with_gles_context_pinned(|| {
            let _buf = dev_panic.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM,
                mapped_at_creation: false,
            });
            panic!("intentional unwind inside gles pin");
        });
    }));
    assert!(unwound.is_err());
    assert_eq!(
        egl.get_current_context(),
        None,
        "panic unwind must release the pinned EGL context"
    );

    // 3. Another thread immediately locks the device and hammers write_texture/write_buffer/
    //    create_buffer/submit concurrently with pinned bursts (exercises PendingWrites vs pin).
    let dev2 = Arc::clone(&device);
    let q2 = Arc::clone(&queue);
    let worker = std::thread::spawn(move || {
        let tex = texture(
            &dev2,
            (4, 4, 1),
            1,
            1,
            wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
            &[],
        );
        let pixels = [3u8; 4 * 4 * 4];
        for _ in 0..32 {
            let buf = dev2.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 32,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::UNIFORM,
                mapped_at_creation: false,
            });
            q2.write_buffer(&buf, 0, &[7u8; 32]);
            q2.write_texture(
                tex.as_image_copy(),
                &pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(16),
                    rows_per_image: Some(4),
                },
                wgpu::Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 1,
                },
            );
            let encoder = dev2.create_command_encoder(&Default::default());
            q2.submit([encoder.finish()]);
        }
    });
    let main_tex = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        &[],
    );
    let main_pixels = [5u8; 4 * 4 * 4];
    for _ in 0..32 {
        device.with_gles_context_pinned(|| {
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 32,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::UNIFORM,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buf, 0, &[9u8; 32]);
            queue.write_texture(
                main_tex.as_image_copy(),
                &main_pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(16),
                    rows_per_image: Some(4),
                },
                wgpu::Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 1,
                },
            );
            let encoder = device.create_command_encoder(&Default::default());
            queue.submit([encoder.finish()]);
        });
    }
    worker.join().unwrap();

    // 4. Foreign EGL context current before a pinned burst is restored after it returns.
    let (display, ours) = unsafe {
        let hal = device.as_hal::<wgpu::hal::api::Gles>().unwrap();
        let display = *hal.context().raw_display().unwrap();
        let renderer = khronos_egl::Context::from_ptr(hal.context().raw_context());
        let config_id = egl
            .query_context(display, renderer, khronos_egl::CONFIG_ID)
            .expect("the context's config");
        let config = egl
            .choose_first_config(
                display,
                &[khronos_egl::CONFIG_ID, config_id, khronos_egl::NONE],
            )
            .unwrap()
            .unwrap();
        egl.bind_api(khronos_egl::OPENGL_API).unwrap();
        let attributes = |robust: bool| {
            let mut a = vec![
                khronos_egl::CONTEXT_MAJOR_VERSION,
                4,
                khronos_egl::CONTEXT_MINOR_VERSION,
                5,
            ];
            if robust {
                a.extend([
                    khronos_egl::CONTEXT_OPENGL_ROBUST_ACCESS,
                    khronos_egl::TRUE as i32,
                ]);
            }
            a.push(khronos_egl::NONE);
            a
        };
        let ours = egl
            .create_context(display, config, Some(renderer), &attributes(true))
            .or_else(|_| egl.create_context(display, config, Some(renderer), &attributes(false)))
            .expect("a context sharing the backend's");
        (display, ours)
    };
    egl.make_current(display, None, None, Some(ours)).unwrap();
    device.with_gles_context_pinned(|| {
        assert_eq!(
            egl.get_current_context(),
            Some(renderer_ctx),
            "pin must switch from foreign context to renderer context"
        );
        let _buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
    });
    let current = egl.get_current_context();
    egl.make_current(display, None, None, None).unwrap();
    egl.destroy_context(display, ours).unwrap();
    assert_eq!(current, Some(ours));
}

#[test]
fn alpha8_r8unorm_swizzle_samples_zero_rgb_and_preserves_mip_base() {
    let _gpu_lock = crate::gpu_test_lock();
    fn run_on_backend(backends: wgpu::Backends, label: &str) {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
        });
        let Some(adapter) = crate::device::block_on(instance.enumerate_adapters(backends))
            .into_iter()
            .find(|a| {
                let info = a.get_info();
                !(info.backend == wgpu::Backend::Gl && info.driver_info.starts_with("OpenGL ES"))
            })
        else {
            return;
        };
        let Ok((device, queue)) =
            crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some(label),
                required_features: adapter.features(),
                required_limits: adapter.limits(),
                ..Default::default()
            }))
        else {
            return;
        };
        assert!(
            device.supports_texture_view_swizzle(),
            "{label}: expected native texture view swizzle support"
        );
        struct RestoreCaps(super::resources::NormFormatCaps);
        impl Drop for RestoreCaps {
            fn drop(&mut self) {
                super::resources::set_norm_format_caps(self.0);
            }
        }
        let _restore_caps = RestoreCaps(super::resources::norm_format_caps());
        let caps = super::resources::NormFormatCaps::query_with_swizzle(
            &adapter,
            device.features(),
            device.supports_texture_view_swizzle(),
        );
        super::resources::set_norm_format_caps(caps);

        // 4x4 mipmapped Alpha8: mip0=40 (16 bytes), mip1=180 (4 bytes), mip2=220 (1 byte).
        let mut data = vec![40u8; 16];
        data.extend([180u8; 4]);
        data.push(220u8);
        let packet = crate::protocol::owned::Texture {
            width: 4,
            height: 4,
            format: crate::protocol::texture_format::ALPHA8,
            mip_count: 3,
            data,
            filter_mode: 0,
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
        };
        let mut gpu = super::resources::upload_texture(&device, &queue, None, &packet, 1);
        assert_eq!(
            gpu.texture.format(),
            wgpu::TextureFormat::R8Unorm,
            "{label}: Alpha8 must be stored as 1-byte R8Unorm"
        );

        let sampler = device.create_sampler(&Default::default());
        let sample_shader = "@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {\n\
             return textureSampleLevel(t, s, vec2<f32>(0.25, 0.25), 0.0);\n}";
        let load_shader = "@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {\n\
             return textureLoad(t, vec2<i32>(0, 0), 0) + 0.0 * textureSampleLevel(t, s, vec2<f32>(0.25, 0.25), 0.0);\n}";
        assert_eq!(
            draw(
                &device,
                &queue,
                SAMPLED,
                sample_shader,
                sampled(&gpu.view, &sampler),
            )[0],
            [0, 0, 0, 40],
            "{label}: mip0 sample"
        );
        assert_eq!(
            draw(
                &device,
                &queue,
                SAMPLED,
                load_shader,
                sampled(&gpu.view, &sampler),
            )[0],
            [0, 0, 0, 40],
            "{label}: mip0 load"
        );

        // Changing mip_base (mipmap limit) must preserve the (0, 0, 0, R) swizzle.
        assert!(gpu.set_mip_base(1));
        assert_eq!(
            draw(
                &device,
                &queue,
                SAMPLED,
                sample_shader,
                sampled(&gpu.view, &sampler),
            )[0],
            [0, 0, 0, 180],
            "{label}: mip_base=1 sample must keep AlphaFromRed swizzle"
        );
        assert_eq!(
            draw(
                &device,
                &queue,
                SAMPLED,
                load_shader,
                sampled(&gpu.view, &sampler),
            )[0],
            [0, 0, 0, 180],
            "{label}: mip_base=1 load must keep AlphaFromRed swizzle"
        );

        // A parent R8Unorm texture with RENDER_ATTACHMENT usage must reject swizzled views cleanly
        // via validation even when the view descriptor narrows usage to TEXTURE_BINDING.
        let rt_r8 = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("alpha8 swizzle render-target control"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let _ = rt_r8.create_view_swizzled(
            &wgpu::TextureViewDescriptor {
                usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
                ..Default::default()
            },
            wgpu::TextureViewSwizzle::AlphaFromRed,
        );
        assert!(
            crate::device::block_on(scope.pop()).is_some(),
            "{label}: swizzled view on RENDER_ATTACHMENT R8Unorm texture must fail validation"
        );
    }

    run_on_backend(wgpu::Backends::GL, "gl alpha8 swizzle");
    run_on_backend(wgpu::Backends::VULKAN, "vulkan alpha8 swizzle");
}

#[test]
fn conservative_raster_lights_subpixel_triangle_and_resets_state() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    assert!(
        device.supports_native_geometry_shaders(),
        "desktop OpenGL 4.5 context should support GL_ARB_gl_spirv geometry shaders"
    );
    assert!(
        device.supports_native_tessellation_shaders(),
        "desktop OpenGL 4.5 context should support GL_ARB_gl_spirv tessellation shaders"
    );
    if !device
        .features()
        .contains(wgpu::Features::CONSERVATIVE_RASTERIZATION)
    {
        return;
    }
    // Triangle inside the lower-left corner of pixel (2, 2) on a 4x4 target:
    // NDC [0.02..0.12] x [0.02..0.12] covers subpixel [2.04..2.24] x [2.04..2.24],
    // missing pixel center (2.5, 2.5) under normal rasterization and lighting it under
    // conservative rasterization.
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("conservative subpixel"),
        source: wgpu::ShaderSource::Wgsl(
            "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {\n\
               var p = array<vec2<f32>, 3>(vec2<f32>(0.02, 0.02), vec2<f32>(0.12, 0.02), vec2<f32>(0.02, 0.12));\n\
               return vec4<f32>(p[i], 0.0, 1.0);\n\
             }\n\
             @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.0, 0.0, 1.0); }\n"
                .into(),
        ),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    let make_pipeline = |conservative: bool| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(TARGET.into())],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                conservative,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    };
    let pipe_off = make_pipeline(false);
    let pipe_on = make_pipeline(true);
    let draw_with = |pipeline: &wgpu::RenderPipeline| {
        let target = texture(
            &device,
            (4, 4, 1),
            1,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            &[],
        );
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
        read(&device, &queue, &target)
            .into_iter()
            .filter(|px| px[0] > 128)
            .count()
    };
    assert_eq!(
        draw_with(&pipe_off),
        0,
        "subpixel triangle must miss without conservative raster"
    );
    assert!(
        draw_with(&pipe_on) >= 1,
        "subpixel triangle must light at least one pixel with conservative raster"
    );
    assert_eq!(
        draw_with(&pipe_off),
        0,
        "conservative raster state must reset to off for subsequent pipelines"
    );
}

#[test]
fn desktop_float_attachment_retains_hdr_values_when_sampled() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    for format in [
        wgpu::TextureFormat::Rgba32Float,
        wgpu::TextureFormat::Rgba16Float,
    ] {
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("desktop GL float color target"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        clear(
            &mut encoder,
            &view,
            None,
            wgpu::Color {
                r: 4.,
                g: 2.,
                b: -2.,
                a: 4.,
            },
        );
        queue.submit([encoder.finish()]);
        let fragment = "@fragment fn fs() -> @location(0) vec4<f32> {
            let v = textureSample(t, s, vec2<f32>(0.5));
            return vec4<f32>(v.r * 0.25, v.g * 0.5, v.b + 2.0, v.a * 0.25);
        }";
        let pixels = draw(&device, &queue, SAMPLED, fragment, sampled(&view, &sampler));
        assert_eq!(pixels[5], [255, 255, 0, 255], "{format:?}");
    }
}

/// Regression test for running wgpu's GL/GLES3 backend with `GraphicsDevice::Vulkan` reversed-Z
/// conventions and measured Unity 6000.0 rendering rules (Android GLES3 runtime configuration).
///
/// The shadow map (`D16_UNorm`) is cleared to reversed-Z far (`0.0`). On GL/GLES3, comparison
/// samplers must use inclusive `GreaterEqual` (`GL_GEQUAL`) rather than Vulkan's strict `Greater`
/// (`GL_GREATER`), so lit receivers at or beyond `zFar` (`shadowCoord.z <= 0.0`, clamped to `0.0`
/// for fixed-point depth formats) evaluate `0.0 >= 0.0 == 1.0` (lit) instead of `0.0 > 0.0 == 0.0`
/// (falsely shadowed), while occluded receivers remain shadowed.
#[test]
fn gl_backend_vulkan_conventions_shadow_compare_includes_far_plane() {
    use crate::commands::{self, ArenaRange, Command, CommandBatch, Draw, DrawTint};
    use crate::device::DeviceConventions;
    use crate::executor::{UnityRenderer, Upload};
    use crate::materials::Resolver;
    use crate::protocol::{PropName, Vector3, owned};
    use crate::shaderlab::ShaderIndex;
    use std::sync::{Arc, Mutex};

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::GL,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Some(adapter) = crate::device::block_on(instance.enumerate_adapters(wgpu::Backends::GL))
        .into_iter()
        .find(|a| a.get_info().backend == wgpu::Backend::Gl)
    else {
        return;
    };
    let (device, queue) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("gl vulkan-conventions shadow compare test"),
            required_features: adapter.features(),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("gl device");

    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound_gl_vk_shadow_compare_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let _tmp_guard = TempDirGuard(tmp_dir.clone());

    // Self-contained reversed-Z shadow caster + receiver shader (matches UNITY_REVERSED_Z /
    // UNITY_NO_SCREENSPACE_SHADOWS direct shadow map sampling without requiring external includes).
    std::fs::write(
        tmp_dir.join("DirectShadowCompare.shader"),
        r#"Shader "Test/DirectShadowCompare" {
SubShader {
    Pass {
        Name "FORWARD"
        Cull Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        #pragma target 3.5
        float4x4 unity_MatrixVP;
        float4x4 unity_ObjectToWorld;
        float4x4 unity_WorldToShadow[4];
        Texture2D _ShadowMapTexture;
        SamplerComparisonState sampler_ShadowMapTexture;

        struct appdata {
            float4 vertex : POSITION;
        };
        struct v2f {
            float4 pos : SV_POSITION;
            float4 shadowCoord : TEXCOORD0;
        };
        v2f vert(appdata v) {
            v2f o;
            float4 wpos = mul(unity_ObjectToWorld, v.vertex);
            o.pos = mul(unity_MatrixVP, wpos);
            o.shadowCoord = mul(unity_WorldToShadow[0], wpos);
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            float3 coord = i.shadowCoord.xyz / i.shadowCoord.w;
            float atten = _ShadowMapTexture.SampleCmpLevelZero(
                sampler_ShadowMapTexture, coord.xy, coord.z);
            return float4(atten, atten, atten, 1.0);
        }
        ENDHLSL
    }
    Pass {
        Name "ShadowCaster"
        Cull Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        #pragma target 3.5
        float4x4 unity_MatrixVP;
        float4x4 unity_ObjectToWorld;

        struct appdata {
            float4 vertex : POSITION;
        };
        struct v2f {
            float4 pos : SV_POSITION;
        };
        v2f vert(appdata v) {
            v2f o;
            float4 wpos = mul(unity_ObjectToWorld, v.vertex);
            o.pos = mul(unity_MatrixVP, wpos);
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            return float4(0.0, 0.0, 0.0, 1.0);
        }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();

    let resolver = Resolver::new(ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = crate::compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        includes: unbound_shaders::Includes::default(),
        unity_version: 6000071,
        platform_defines: vec!["SHADER_API_MOBILE".into()],
        cache_dir: None,
        device: unbound_graphics::GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_graphics::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        true,
        None,
    );

    let make_quad = |x0: f32, x1: f32, y0: f32, y1: f32, z: f32| owned::Mesh {
        positions: vec![
            Vector3 { x: x0, y: y0, z },
            Vector3 { x: x1, y: y0, z },
            Vector3 { x: x1, y: y1, z },
            Vector3 { x: x0, y: y1, z },
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };

    // 6 horizontal strips in [-1, 1], with shadow ortho depth range z in [-10, 0] mapped to
    // reversed-Z shadow depth: z_shadow = 1.0 + 0.1 * z (z=0 -> 1.0 near, z=-10 -> 0.0 far).
    // Camera ortho has wider depth range [-20, 0] so receivers at z=-10 and z=-12 stay visible.
    let strip = |idx: usize| {
        let w = 2.0 / 6.0;
        (-1.0 + idx as f32 * w, -1.0 + (idx + 1) as f32 * w)
    };
    let (x0, x1) = strip(0);
    renderer.apply(Upload::UploadMesh(1, make_quad(x0, x1, -1.0, 1.0, -2.0))); // front-half unoccluded (z_shadow = 0.8)
    let (x0, x1) = strip(1);
    renderer.apply(Upload::UploadMesh(2, make_quad(x0, x1, -1.0, 1.0, -7.0))); // back-half unoccluded (z_shadow = 0.3)
    let (x0, x1) = strip(2);
    renderer.apply(Upload::UploadMesh(3, make_quad(x0, x1, -1.0, 1.0, -7.0))); // occluded receiver (z_shadow = 0.3)
    renderer.apply(Upload::UploadMesh(13, make_quad(x0, x1, -1.0, 1.0, -2.0))); // caster in front (z_shadow = 0.8)
    let (x0, x1) = strip(3);
    renderer.apply(Upload::UploadMesh(4, make_quad(x0, x1, -1.0, 1.0, -2.0))); // receiver in front of caster (z_shadow = 0.8)
    renderer.apply(Upload::UploadMesh(14, make_quad(x0, x1, -1.0, 1.0, -7.0))); // caster behind (z_shadow = 0.3)
    let (x0, x1) = strip(4);
    renderer.apply(Upload::UploadMesh(5, make_quad(x0, x1, -1.0, 1.0, -10.0))); // at zFar (z_shadow = 0.0)
    // Control caster covering ONLY upper half (y in [0, 1]) of strips 4 and 5 at z=-2.0 (z_shadow = 0.8):
    // proves shadow comparison is active at zFar (upper half occluded -> 0, lower half unoccluded -> 255).
    renderer.apply(Upload::UploadMesh(15, make_quad(x0, x1, 0.0, 1.0, -2.0)));
    let (x0, x1) = strip(5);
    renderer.apply(Upload::UploadMesh(6, make_quad(x0, x1, -1.0, 1.0, -12.0))); // past zFar (z_shadow = -0.2 -> clamped to 0.0)
    renderer.apply(Upload::UploadMesh(16, make_quad(x0, x1, 0.0, 1.0, -2.0)));

    // Depth16Unorm comparison shadow map (format 5 = Depth, depth_bits = 16, depth_compare = Some(true)).
    renderer.apply(Upload::UploadTexture(
        10,
        owned::Texture {
            width: 96,
            height: 32,
            layers: 1,
            mip_count: 1,
            dimension: 2,
            format: 5,
            filter_mode: 0,
            wrap_u: 1,
            wrap_v: 1,
            render_target: true,
            depth_bits: 16,
            samples: 1,
            depth_compare: Some(true),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        11,
        owned::Texture {
            width: 96,
            height: 32,
            layers: 1,
            mip_count: 1,
            dimension: 2,
            format: 0,
            render_target: true,
            depth_bits: 24,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        20,
        owned::Material {
            shader: "Test/DirectShadowCompare".into(),
            ..Default::default()
        },
    ));

    let ident = [
        1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    // OpenGL ortho(-1, 1, -1, 1, near=0, far=10): z_gl = -0.2*z - 1.0 -> Vulkan reversed-Z [1, 0].
    let shadow_ortho = [
        1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -0.2, 0.0, 0.0, 0.0, -1.0, 1.0,
    ];
    // OpenGL ortho(-1, 1, -1, 1, near=0, far=20) so receivers at z=-10 and z=-12 render into color target.
    let cam_ortho = [
        1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -0.1, 0.0, 0.0, 0.0, -1.0, 1.0,
    ];
    // unity_WorldToShadow[0] = BuiltinShadowTileTransform(ShadowDepthScale = -0.5) * shadow_ortho:
    // uv = (0.5*x + 0.5, 0.5*y + 0.5), z_shadow = -0.5 * (-0.2*z - 1.0) + 0.5 = 0.1*z + 1.0.
    let w2s0 = [
        0.5f32, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.1, 0.0, 0.5, 0.5, 1.0, 1.0,
    ];
    let mut w2s = vec![0.0f32; 64];
    w2s[0..16].copy_from_slice(&w2s0);

    let make_draw = |mesh: u64, pass: i32| {
        Command::Draw(Draw {
            mesh,
            submesh: 0,
            material: 20,
            pass,
            model: ident,
            color: [1.0; 4],
            tint: DrawTint::None,
            main_texture: 0,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            properties: ArenaRange::EMPTY,
        })
    };

    let mut batch = CommandBatch::new();
    batch.push(Command::BeginFrame {
        screen_width: 96,
        screen_height: 32,
        color_space: 0,
        fixed_game_view: false,
    });
    // Pass 1: ShadowCaster pass into reversed-Z D16_UNorm shadow map (cleared to 0.0).
    batch.push(Command::SetTarget {
        color: 10,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: ArenaRange::EMPTY,
    });
    batch.push(Command::Viewport([0.0, 0.0, 96.0, 32.0]));
    batch.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    batch.push(Command::Camera {
        view: ident,
        projection: shadow_ortho,
        flags: 0,
        clip_planes: None,
    });
    for caster in [13u64, 14, 15, 16] {
        batch.push(make_draw(caster, 1));
    }

    // Pass 2: Forward receivers sampling _ShadowMapTexture via comparison sampler.
    batch.push(Command::Global(
        PropName::intern("unity_WorldToShadow"),
        owned::PropertyValue::Array {
            components: 16,
            data: w2s.into(),
        },
    ));
    batch.push(Command::Global(
        PropName::intern("_ShadowMapTexture"),
        owned::PropertyValue::Texture {
            handle: 10,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    ));
    batch.push(Command::SetTarget {
        color: 11,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: ArenaRange::EMPTY,
    });
    batch.push(Command::Viewport([0.0, 0.0, 96.0, 32.0]));
    batch.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.5, 0.0, 0.5, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    batch.push(Command::Camera {
        view: ident,
        projection: cam_ortho,
        flags: 0,
        clip_planes: None,
    });
    for recv in [1u64, 2, 3, 4, 5, 6] {
        batch.push(make_draw(recv, 0));
    }
    batch.push(Command::EndFrame);
    renderer.execute(batch);

    let px = renderer
        .read_pixels(11, [0, 0, 96, 32], false)
        .expect("readback");
    // Render targets are stored bottom-up (row 0 = y=-1, row 31 = y=+1).
    let sample = |strip_idx: usize, y_row: usize| {
        let x = strip_idx * 16 + 8;
        let o = (y_row * 96 + x) * 4;
        [px[o], px[o + 1], px[o + 2], px[o + 3]]
    };

    assert_eq!(sample(0, 8)[0], 255, "front-half unoccluded must be lit");
    assert_eq!(sample(1, 8)[0], 255, "back-half unoccluded must be lit");
    assert_eq!(
        sample(2, 8)[0],
        0,
        "receiver behind caster must be shadowed"
    );
    assert_eq!(
        sample(3, 8)[0],
        255,
        "receiver in front of caster must be lit"
    );
    assert_eq!(
        sample(4, 8)[0],
        255,
        "unoccluded receiver at zFar (z_shadow=0.0 vs cleared 0.0) must be lit under GL_GEQUAL"
    );
    assert_eq!(
        sample(5, 8)[0],
        255,
        "unoccluded receiver past zFar (z_shadow=-0.2 clamped to 0.0) must be lit under GL_GEQUAL"
    );
    // Controls: upper half (y in [0, 1], row 24) of strips 4 and 5 has a caster at z_shadow=0.8.
    assert_eq!(
        sample(4, 24)[0],
        0,
        "occluded receiver at zFar must remain shadowed"
    );
    assert_eq!(
        sample(5, 24)[0],
        0,
        "occluded receiver past zFar must remain shadowed"
    );
}

/// Regression test for GL/GLES float-depth frustum-clipping probe and 24-bit fixed-point fallback
/// under Vulkan reversed-Z conventions (`GraphicsDevice::Vulkan` on `wgpu::Backend::Gl`).
///
/// Verifies against the Unity 6000.0.71f1 Editor reference (64x64 viewport, camera at
/// `(0, 46.05, 0)` looking `+Z`, fov 65 deg, near 0.1, far 1000, horizontal plane at `y = -45.45`
/// spanning `z = 10..2800`, `ZWrite Off`, `ZTest LEqual`, `ZClip On`):
/// - `NormFormatCaps::with_gl_float_depth_clip_probe` executes cleanly on `wgpu::Backend::Gl`
///   with zero validation errors (and is a no-op on non-GL adapters).
/// - When `avoid_depth32f` / `avoid_depth32f_stencil8` are set, `upload_texture` allocates
///   `Depth24Plus` / `Depth24PlusStencil8` (and reallocates when reused in place).
/// - Far-clipped plane draws exactly 27 rows (`y = 0..26`) at `far = 1000` across both normal
///   and downgraded depth attachments, while the `far = 3000` control draws 30 rows (`y = 0..29`).
#[test]
fn gl_backend_float_depth_clip_probe_and_far_plane_clipping() {
    use crate::commands::{self, ArenaRange, Command, CommandBatch, Draw, DrawTint};
    use crate::device::DeviceConventions;
    use crate::executor::{UnityRenderer, Upload};
    use crate::materials::Resolver;
    use crate::protocol::{Vector3, owned};
    use crate::shaderlab::ShaderIndex;
    use std::sync::{Arc, Mutex};

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    struct RestoreCaps(super::resources::NormFormatCaps);
    impl Drop for RestoreCaps {
        fn drop(&mut self) {
            super::resources::set_norm_format_caps(self.0);
        }
    }

    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::GL,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Some(adapter) = crate::device::block_on(instance.enumerate_adapters(wgpu::Backends::GL))
        .into_iter()
        .find(|a| a.get_info().backend == wgpu::Backend::Gl)
    else {
        return;
    };
    let adapter_info = adapter.get_info();
    let (device, queue) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("gl float-depth clip probe test"),
            required_features: adapter.features(),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("gl device");

    let _restore_caps = RestoreCaps(super::resources::norm_format_caps());

    // 1. Probe runs with zero wgpu validation errors on GL and is a no-op for non-GL metadata.
    let guard = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let probed_caps = super::resources::NormFormatCaps::query_with_swizzle(
        &adapter,
        device.features(),
        device.supports_texture_view_swizzle(),
    )
    .with_gl_float_depth_clip_probe(&device, &queue, &adapter_info);
    assert!(
        crate::device::block_on(guard.pop()).is_none(),
        "GL float-depth clip probe must not trigger validation errors"
    );

    let non_gl_info = wgpu::AdapterInfo {
        backend: wgpu::Backend::Vulkan,
        ..adapter_info.clone()
    };
    let untouched = super::resources::NormFormatCaps::NONE.with_gl_float_depth_clip_probe(
        &device,
        &queue,
        &non_gl_info,
    );
    assert!(!untouched.avoid_depth32f);
    assert!(!untouched.avoid_depth32f_stencil8);

    // 2. Verify upload_texture downgrades 32F / 32FS8 to 24-bit fixed-point when flagged and
    // reallocates on in-place reuse when the depth format changes.
    let make_rt_packet = |depth_bits: i32| crate::protocol::owned::Texture {
        width: 64,
        height: 64,
        format: 0, // RGBA32
        mip_count: 1,
        render_target: true,
        depth_bits,
        samples: 1,
        layers: 1,
        dimension: 2,
        ..Default::default()
    };

    super::resources::set_norm_format_caps(super::resources::NormFormatCaps {
        avoid_depth32f: false,
        avoid_depth32f_stencil8: false,
        ..probed_caps
    });
    let rt_32f = super::resources::upload_texture(&device, &queue, None, &make_rt_packet(32), 1);
    assert_eq!(
        rt_32f.depth_format(),
        Some(wgpu::TextureFormat::Depth32Float)
    );
    let rt_32fs8 = super::resources::upload_texture(
        &device,
        &queue,
        None,
        &make_rt_packet(crate::protocol::DEPTH32_STENCIL_BITS),
        1,
    );
    if device
        .features()
        .contains(wgpu::Features::DEPTH32FLOAT_STENCIL8)
    {
        assert_eq!(
            rt_32fs8.depth_format(),
            Some(wgpu::TextureFormat::Depth32FloatStencil8)
        );
    }

    let fallback_caps = super::resources::NormFormatCaps {
        avoid_depth32f: true,
        avoid_depth32f_stencil8: true,
        ..probed_caps
    };
    super::resources::set_norm_format_caps(fallback_caps);
    let rt_32f_reused =
        super::resources::upload_texture(&device, &queue, Some(rt_32f), &make_rt_packet(32), 2);
    assert_eq!(
        rt_32f_reused.depth_format(),
        Some(wgpu::TextureFormat::Depth24Plus),
        "avoid_depth32f must downgrade Depth32Float to Depth24Plus"
    );
    let rt_32fs8_reused = super::resources::upload_texture(
        &device,
        &queue,
        Some(rt_32fs8),
        &make_rt_packet(crate::protocol::DEPTH32_STENCIL_BITS),
        2,
    );
    assert_eq!(
        rt_32fs8_reused.depth_format(),
        Some(wgpu::TextureFormat::Depth24PlusStencil8),
        "avoid_depth32f_stencil8 must downgrade Depth32FloatStencil8 to Depth24PlusStencil8"
    );

    // 3. End-to-end UnityRenderer reversed-Z far-clip parity check on wgpu::Backend::Gl with
    // GraphicsDevice::Vulkan conventions, matching the Unity 6000.0.71f1 Editor probe.
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound_gl_vk_far_clip_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let _tmp_guard = TempDirGuard(tmp_dir.clone());

    std::fs::write(
        tmp_dir.join("WaterFarClip.shader"),
        r#"Shader "Test/WaterFarClip" {
SubShader {
    Tags { "Queue"="Transparent" "RenderType"="Transparent" }
    Pass {
        Cull Off
        ZWrite Off
        ZTest LEqual
        ZClip On
        Blend SrcAlpha OneMinusSrcAlpha
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        #pragma target 3.5
        float4x4 unity_MatrixVP;
        float4x4 unity_ObjectToWorld;

        struct appdata {
            float4 vertex : POSITION;
        };
        float4 vert(appdata v) : SV_POSITION {
            return mul(unity_MatrixVP, mul(unity_ObjectToWorld, v.vertex));
        }
        float4 frag() : SV_Target {
            return float4(0.0, 1.0, 0.0, 1.0);
        }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();

    // Unity worldToCameraMatrix for camera at (0, 46.05, 0) looking +Z (right-handed camera
    // space: x_cam = x, y_cam = y - 46.05, z_cam = -z). Column-major storage (`m[col*4 + row]`).
    let to_col_major = |rows: [[f32; 4]; 4]| -> [f32; 16] {
        let mut out = [0.0_f32; 16];
        for r in 0..4 {
            for c in 0..4 {
                out[c * 4 + r] = rows[r][c];
            }
        }
        out
    };
    let cam_view = to_col_major([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, -46.05],
        [0.0, 0.0, -1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);
    // Standard Unity OpenGL-convention perspective projection (converted to Vulkan reversed-Z
    // by `UnityRenderer` under `GraphicsDevice::Vulkan` conventions).
    let make_proj = |far_clip: f32| -> [f32; 16] {
        let fov = 65.0_f32.to_radians();
        let f = 1.0 / (fov * 0.5).tan();
        let n = 0.1_f32;
        to_col_major([
            [f, 0.0, 0.0, 0.0],
            [0.0, f, 0.0, 0.0],
            [
                0.0,
                0.0,
                -(far_clip + n) / (far_clip - n),
                -(2.0 * far_clip * n) / (far_clip - n),
            ],
            [0.0, 0.0, -1.0, 0.0],
        ])
    };
    let ident = [
        1.0_f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];

    let resolver = Resolver::new(ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = crate::compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        includes: unbound_shaders::Includes::default(),
        unity_version: 6000071,
        platform_defines: vec!["SHADER_API_MOBILE".into()],
        cache_dir: None,
        device: unbound_graphics::GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_graphics::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        true,
        None,
    );

    let plane_mesh = owned::Mesh {
        positions: vec![
            Vector3 {
                x: -4000.0,
                y: -45.45,
                z: 10.0,
            },
            Vector3 {
                x: 4000.0,
                y: -45.45,
                z: 10.0,
            },
            Vector3 {
                x: 4000.0,
                y: -45.45,
                z: 2800.0,
            },
            Vector3 {
                x: -4000.0,
                y: -45.45,
                z: 2800.0,
            },
        ],
        indices: vec![0, 2, 1, 0, 3, 2],
        ..Default::default()
    };
    renderer.apply(Upload::UploadMesh(1, plane_mesh));
    renderer.apply(Upload::UpdateMaterial(
        20,
        owned::Material {
            shader: "Test/WaterFarClip".into(),
            ..Default::default()
        },
    ));

    let mut run_case = |rt_handle: u64,
                        depth_bits: i32,
                        far_clip: f32,
                        caps: super::resources::NormFormatCaps|
     -> (usize, usize, usize) {
        super::resources::set_norm_format_caps(caps);
        renderer.apply(Upload::UploadTexture(rt_handle, make_rt_packet(depth_bits)));

        let mut batch = CommandBatch::new();
        batch.push(Command::BeginFrame {
            screen_width: 64,
            screen_height: 64,
            color_space: 0,
            fixed_game_view: false,
        });
        batch.push(Command::SetTarget {
            color: rt_handle,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: ArenaRange::EMPTY,
        });
        batch.push(Command::Viewport([0.0, 0.0, 64.0, 64.0]));
        batch.push(Command::Clear {
            flags: commands::clear::COLOR | commands::clear::DEPTH,
            color: [0.0, 0.0, 1.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        batch.push(Command::Camera {
            view: cam_view,
            projection: make_proj(far_clip),
            flags: 0,
            clip_planes: None,
        });
        batch.push(Command::Draw(Draw {
            mesh: 1,
            submesh: 0,
            material: 20,
            pass: 0,
            model: ident,
            color: [1.0; 4],
            tint: DrawTint::None,
            main_texture: 0,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            properties: ArenaRange::EMPTY,
        }));
        batch.push(Command::EndFrame);
        renderer.execute(batch);

        let px = renderer
            .read_pixels(rt_handle, [0, 0, 64, 64], false)
            .expect("readback");
        let mut count = 0usize;
        let mut min_y = usize::MAX;
        let mut max_y = 0usize;
        for y in 0..64 {
            let o = (y * 64 + 32) * 4;
            if px[o + 1] > 200 {
                count += 1;
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        (count, min_y, max_y)
    };

    // Match Unity 6000.0.71f1 Editor reference: far=1000 clips to 27 rows (y=0..26).
    assert_eq!(
        run_case(
            20,
            crate::protocol::DEPTH32_STENCIL_BITS,
            1000.0,
            fallback_caps
        ),
        (27, 0, 26),
        "downgraded D32FS8 -> Depth24PlusStencil8 must clip spanning plane at far=1000"
    );
    assert_eq!(
        run_case(21, 32, 1000.0, fallback_caps),
        (27, 0, 26),
        "downgraded D32F -> Depth24Plus must clip spanning plane at far=1000"
    );
    assert_eq!(
        run_case(
            22,
            crate::protocol::DEPTH32_STENCIL_BITS,
            1000.0,
            probed_caps
        ),
        (27, 0, 26),
        "conformant D32FS8 must clip spanning plane at far=1000"
    );
    // Negative control: extending far clip to 3000 draws the full plane up to z=2800 (30 rows).
    assert_eq!(
        run_case(
            23,
            crate::protocol::DEPTH32_STENCIL_BITS,
            3000.0,
            fallback_caps
        ),
        (30, 0, 29),
        "control far=3000 must draw unclipped to z=2800 (30 rows, y=0..29)"
    );
}

#[test]
fn gles_state_dedup_preserves_dynamic_ubos_mip_views_copies_and_pipeline_switches() {
    let _gpu_lock = crate::gpu_test_lock();
    use wgpu::util::DeviceExt;

    let Some((device, queue)) = gl_device() else {
        return;
    };

    // Exercise the GLES HAL command-stream state deduplicator on a real GL GPU across:
    // 1) Dynamic UBO offset changes alongside unchanged static UBO + texture + sampler bindings.
    // 2) Two views of the SAME 2-mip texture bound with different mip ranges (`0..1` vs `1..2`),
    //    verifying per-texture-object `TEXTURE_BASE_LEVEL` invalidation when switching back.
    // 3) `copy_texture_to_texture` between render passes (invalidating cached texture units).
    // 4) Switching between two pipelines with identical vertex layout vs different depth compare,
    //    plus repeated `set_vertex_buffer` / `set_index_buffer` within a pass and across passes.
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("gles dedup test"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
struct StaticTint { tint: vec4<f32> };
struct DynamicScale { scale: vec4<f32> };
@group(0) @binding(0) var<uniform> u_static: StaticTint;
@group(0) @binding(1) var<uniform> u_dyn: DynamicScale;
@group(0) @binding(2) var t_tex: texture_2d<f32>;
@group(0) @binding(3) var s_tex: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
};
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(i: VsIn) -> VsOut {
    var o: VsOut;
    o.pos = vec4<f32>(i.pos, 1.0);
    o.uv = i.uv;
    return o;
}

@fragment
fn fs_main(i: VsOut) -> @location(0) vec4<f32> {
    let texel = textureSampleLevel(t_tex, s_tex, i.uv, 0.0);
    return vec4<f32>(texel.rgb * u_static.tint.rgb * u_dyn.scale.rgb, 1.0);
}
"#
            .into(),
        ),
    });

    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });

    let vbuf_layout = wgpu::VertexBufferLayout {
        array_stride: 20,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 12,
                shader_location: 1,
            },
        ],
    };

    let make_pipe = |depth_compare: wgpu::CompareFunction, depth_write: bool| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vbuf_layout.clone())],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth24Plus,
                depth_write_enabled: Some(depth_write),
                depth_compare: Some(depth_compare),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    };
    let pipe_always = make_pipe(wgpu::CompareFunction::Always, true);
    let pipe_less = make_pipe(wgpu::CompareFunction::Less, true);

    // 4 quadrants stored in one shared vertex buffer + one shared index buffer (4 submeshes).
    #[rustfmt::skip]
    let verts: [f32; 4 * 4 * 5] = [
        // Q0: bottom-left  (x in [-1, 0], y in [-1, 0]), z = 0.5
        -1.0, -1.0, 0.5, 0.5, 0.5,   0.0, -1.0, 0.5, 0.5, 0.5,
         0.0,  0.0, 0.5, 0.5, 0.5,  -1.0,  0.0, 0.5, 0.5, 0.5,
        // Q1: bottom-right (x in [0, 1], y in [-1, 0]), z = 0.5
         0.0, -1.0, 0.5, 0.5, 0.5,   1.0, -1.0, 0.5, 0.5, 0.5,
         1.0,  0.0, 0.5, 0.5, 0.5,   0.0,  0.0, 0.5, 0.5, 0.5,
        // Q2: top-left     (x in [-1, 0], y in [0, 1]), z = 0.5
        -1.0,  0.0, 0.5, 0.5, 0.5,   0.0,  0.0, 0.5, 0.5, 0.5,
         0.0,  1.0, 0.5, 0.5, 0.5,  -1.0,  1.0, 0.5, 0.5, 0.5,
        // Q3: top-right    (x in [0, 1], y in [0, 1]), z = 0.8 (behind 0.5 for Less control)
         0.0,  0.0, 0.8, 0.5, 0.5,   1.0,  0.0, 0.8, 0.5, 0.5,
         1.0,  1.0, 0.8, 0.5, 0.5,   0.0,  1.0, 0.8, 0.5, 0.5,
    ];
    let indices: [u16; 24] = [
        0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10, 8, 10, 11, 12, 13, 14, 12, 14, 15,
    ];
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });

    let u_static = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&[1.0f32, 1.0, 1.0, 1.0]),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let align = device.limits().min_uniform_buffer_offset_alignment.max(256) as usize;
    let mut dyn_bytes = vec![0u8; align * 2];
    dyn_bytes[0..16].copy_from_slice(bytemuck::cast_slice(&[1.0f32, 0.5, 0.25, 1.0]));
    dyn_bytes[align..align + 16].copy_from_slice(bytemuck::cast_slice(&[0.5f32, 1.0, 1.0, 1.0]));
    let u_dyn = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &dyn_bytes,
        usage: wgpu::BufferUsages::UNIFORM,
    });

    // 2-mip texture: mip 0 = (200, 100, 40, 255), mip 1 = (40, 200, 100, 255).
    let mip_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
        mip_level_count: 2,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &mip_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &[200, 100, 40, 255].repeat(4),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: Some(2),
        },
        wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
    );
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &mip_tex,
            mip_level: 1,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &[40, 200, 100, 255],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let view_mip0 = mip_tex.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: 0,
        mip_level_count: Some(1),
        ..Default::default()
    });
    let view_mip1 = mip_tex.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: 1,
        mip_level_count: Some(1),
        ..Default::default()
    });

    // Separate copy destination texture updated between Pass 1 and Pass 2.
    let copy_src = texture(
        &device,
        (2, 2, 1),
        1,
        1,
        wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    queue.write_texture(
        copy_src.as_image_copy(),
        &[20, 40, 220, 255].repeat(4),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: Some(2),
        },
        wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
    );

    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
    let make_bg = |view: &wgpu::TextureView| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_static.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &u_dyn,
                        offset: 0,
                        size: wgpu::BufferSize::new(16),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        })
    };
    let bg_mip0 = make_bg(&view_mip0);
    let bg_mip1 = make_bg(&view_mip1);

    let target = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24Plus,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());
    let depth_view = depth.create_view(&Default::default());

    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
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
                    load: wgpu::LoadOp::Clear(0.6),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        rp.set_pipeline(&pipe_always);
        rp.set_vertex_buffer(0, vbuf.slice(..));
        rp.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint16);

        // Draw Q0: mip 0 * dyn[0] = (200*1, 100*0.5, 40*0.25) = (200, 50, 10).
        rp.set_bind_group(0, &bg_mip0, &[0]);
        rp.draw_indexed(0..6, 0, 0..1);

        // Draw Q1: same VB/IB/pipeline/bg_mip0, ONLY dyn offset changes -> (200*0.5, 100*1, 40*1) = (100, 100, 40).
        rp.set_vertex_buffer(0, vbuf.slice(..));
        rp.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint16);
        rp.set_bind_group(0, &bg_mip0, &[align as u32]);
        rp.draw_indexed(6..12, 0, 0..1);

        // Draw Q2: switch to mip 1 of the SAME texture -> (40*0.5, 200*1, 100*1) = (20, 200, 100).
        rp.set_bind_group(0, &bg_mip1, &[align as u32]);
        rp.draw_indexed(12..18, 0, 0..1);

        // Draw Q3: switch to `pipe_less` (same vertex layout & program, different depth compare!).
        // Depth buffer was cleared to 0.6 and Q3 is at z=0.8 -> must be rejected (stays black)!
        rp.set_pipeline(&pipe_less);
        rp.set_bind_group(0, &bg_mip0, &[0]);
        rp.draw_indexed(18..24, 0, 0..1);
    }

    // Copy new color into mip 0 between passes (verifies `copy_texture_to_texture` invalidates
    // cached texture bindings in the same command encoder).
    enc.copy_texture_to_texture(
        copy_src.as_image_copy(),
        wgpu::TexelCopyTextureInfo {
            texture: &mip_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
    );

    // Pass 2: re-bind `pipe_always` + `bg_mip0` (which now holds (20, 40, 220)) and draw Q3!
    {
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        // Control: draw Q3 with `pipe_less` first (still fails depth test 0.8 < 0.6 -> stays black),
        // then switch to `pipe_always` and draw Q3 -> must see copied blue texels (20, 40, 220) * dyn[0] = (20, 20, 55)!
        rp.set_pipeline(&pipe_less);
        rp.set_vertex_buffer(0, vbuf.slice(..));
        rp.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint16);
        rp.set_bind_group(0, &bg_mip1, &[align as u32]);
        rp.draw_indexed(18..24, 0, 0..1);

        rp.set_pipeline(&pipe_always);
        rp.set_bind_group(0, &bg_mip0, &[0]);
        rp.draw_indexed(18..24, 0, 0..1);
    }

    queue.submit([enc.finish()]);
    let px = read(&device, &queue, &target);
    let at = |x: usize, y: usize| px[y * 4 + x];
    let near = |a: [u8; 4], b: [u8; 4], label: &str| {
        for c in 0..4 {
            assert!(
                a[c].abs_diff(b[c]) <= 2,
                "{label}: expected {b:?}, got {a:?}"
            );
        }
    };
    // Row 0 is top (y > 0 in NDC), row 3 is bottom (y < 0 in NDC).
    near(at(0, 3), [200, 50, 10, 255], "Q0 mip0 * dyn[0]");
    near(at(3, 3), [100, 100, 40, 255], "Q1 mip0 * dyn[1]");
    near(at(0, 0), [20, 200, 100, 255], "Q2 mip1 * dyn[1]");
    near(
        at(3, 0),
        [20, 20, 55, 255],
        "Q3 copied mip0 * dyn[0] in pass 2",
    );
}

#[test]
fn gles_direct_blit_matches_shader_present_for_top_down_bottom_up_and_alpha() {
    let _gpu_lock = crate::gpu_test_lock();
    use wgpu::hal::gles::glow::{self, HasContext};

    let Some((device, queue)) = gl_device() else {
        return;
    };

    // Build a 4x4 RGBA8Unorm source texture with distinct colors in all 4 quadrants and alpha = 0
    // in the bottom-right quadrant (testing alpha-to-1.0 parity with `blit.wgsl`).
    let src = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        &[],
    );
    let mut pixels = vec![0u8; 4 * 4 * 4];
    for y in 0..4 {
        for x in 0..4 {
            let color = match (x < 2, y < 2) {
                (true, true) => [220, 40, 30, 255],  // row 0..1 left
                (false, true) => [30, 210, 40, 128], // row 0..1 right (semi-transparent)
                (true, false) => [40, 50, 230, 255], // row 2..3 left
                (false, false) => [240, 200, 10, 0], // row 2..3 right (alpha = 0!)
            };
            let o = (y * 4 + x) * 4;
            pixels[o..o + 4].copy_from_slice(&color);
        }
    }
    queue.write_texture(
        src.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16),
            rows_per_image: Some(4),
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );

    let mut pipelines = crate::pipelines::Pipelines::new(&device, None);
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
    let src_view = src.create_view(&Default::default());

    for &top_down in &[true, false] {
        // 1. Reference: shader `blit.wgsl` (`draw_present`) -> intermediate render target ->
        //    Y-flipped `glBlitFramebuffer` (exact path of `SurfacePresenter` + `egl::Surface::present`).
        let shader_dst = texture(
            &device,
            (4, 4, 1),
            1,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            &[],
        );
        let params = crate::surface::present_params(&device);
        let mode = [1.0f32, 0.0, if top_down { 1.0 } else { 0.0 }, 0.0];
        queue.write_buffer(&params, 0, bytemuck::cast_slice(&mode));
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipelines.blit_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        let pipe = pipelines.blit(&device, wgpu::TextureFormat::Rgba8Unorm);
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &shader_dst.create_view(&Default::default()),
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: crate::surface::present_load_op(true, false),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            crate::surface::draw_present(&mut rp, (&pipe, &bg), (4, 4), (4, 4), false);
        }
        queue.submit([enc.finish()]);
        let shader_px = read(&device, &queue, &shader_dst);
        // `egl::Surface::present` Y-flips `sc.renderbuffer` when blitting to FBO 0, so FBO 0's
        // GL row `y` equals `shader_px` row `3 - y`.
        let mut expected_fbo0 = vec![[0u8; 4]; 16];
        for y in 0..4 {
            for x in 0..4 {
                expected_fbo0[y * 4 + x] = shader_px[(3 - y) * 4 + x];
            }
        }

        // 2. Candidate: exact direct `glBlitFramebuffer` + alpha-clear sequence used by
        //    `egl::Surface::present_texture` into a GL draw FBO acting as FBO 0.
        let direct_fbo0 = device.with_gles_context_pinned(|| {
            let hal_dev = unsafe { device.as_hal::<wgpu::hal::api::Gles>() }.unwrap();
            let hal_src = unsafe { src.as_hal::<wgpu::hal::api::Gles>() }.unwrap();
            let raw_src = match hal_src.inner {
                wgpu::hal::gles::TextureInner::Texture { raw, .. } => raw,
                _ => panic!("expected GL TEXTURE_2D"),
            };
            let gl = hal_dev.context().lock();
            unsafe {
                let read_fbo = gl.create_framebuffer().unwrap();
                let draw_fbo = gl.create_framebuffer().unwrap();
                let dst_rbo = gl.create_renderbuffer().unwrap();
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(dst_rbo));
                gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, 4, 4);
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(draw_fbo));
                gl.framebuffer_renderbuffer(
                    glow::DRAW_FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::RENDERBUFFER,
                    Some(dst_rbo),
                );
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(read_fbo));
                gl.framebuffer_texture_2d(
                    glow::READ_FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(raw_src),
                    0,
                );
                gl.disable(glow::SCISSOR_TEST);
                gl.color_mask(true, true, true, true);
                let (src_y0, src_y1) = if top_down { (4, 0) } else { (0, 4) };
                gl.blit_framebuffer(
                    0,
                    src_y0,
                    4,
                    src_y1,
                    0,
                    0,
                    4,
                    4,
                    glow::COLOR_BUFFER_BIT,
                    glow::NEAREST,
                );
                gl.color_mask(false, false, false, true);
                gl.clear_color(0.0, 0.0, 0.0, 1.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
                gl.color_mask(true, true, true, true);

                let mut out = vec![0u8; 4 * 4 * 4];
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(draw_fbo));
                gl.pixel_store_i32(glow::PACK_ROW_LENGTH, 0);
                gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                gl.read_pixels(
                    0,
                    0,
                    4,
                    4,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut out)),
                );
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
                gl.bind_renderbuffer(glow::RENDERBUFFER, None);
                gl.delete_framebuffer(read_fbo);
                gl.delete_framebuffer(draw_fbo);
                gl.delete_renderbuffer(dst_rbo);
                out.chunks_exact(4)
                    .map(|c| [c[0], c[1], c[2], c[3]])
                    .collect::<Vec<_>>()
            }
        });

        assert_eq!(
            direct_fbo0, expected_fbo0,
            "direct GL blit + alpha-to-1 must match shader present bit-for-bit (top_down={top_down})"
        );
    }
}

#[test]
fn gles_present_policy_helpers_and_pin_guard() {
    use wgpu::hal::gles::{
        direct_present_srgb_compatible, glow, needs_present_finish_for_vendor,
        supports_invalidate_framebuffer,
    };

    // 1. glFinish present gate: desktop non-Android NVIDIA only.
    assert!(needs_present_finish_for_vendor(false, "NVIDIA Corporation"));
    assert!(needs_present_finish_for_vendor(false, "nvidia"));
    assert!(!needs_present_finish_for_vendor(true, "NVIDIA Corporation"));
    assert!(!needs_present_finish_for_vendor(
        true,
        "Google (Apple M2 Pro)"
    ));
    assert!(!needs_present_finish_for_vendor(false, "Mesa"));
    assert!(!needs_present_finish_for_vendor(false, "AMD"));

    // 2. Direct present sRGB & 8-bit format guard.
    let tf = wgpu::TextureFormat::Rgba8Unorm;
    let tf_srgb = wgpu::TextureFormat::Rgba8UnormSrgb;
    let tf_hdr = wgpu::TextureFormat::Rgba16Float;
    assert!(direct_present_srgb_compatible(true, tf, tf, false));
    assert!(direct_present_srgb_compatible(true, tf_srgb, tf_srgb, true));
    assert!(direct_present_srgb_compatible(true, tf, tf_srgb, false));
    assert!(!direct_present_srgb_compatible(true, tf, tf_srgb, true));
    assert!(!direct_present_srgb_compatible(true, tf_srgb, tf, false));
    assert!(!direct_present_srgb_compatible(true, tf_hdr, tf, false));
    assert!(direct_present_srgb_compatible(false, tf, tf_srgb, true));
    assert!(!direct_present_srgb_compatible(false, tf_srgb, tf, false));
    assert!(!direct_present_srgb_compatible(
        false, tf_hdr, tf_srgb, true
    ));

    // 3. glInvalidateFramebuffer version gate (GLES 3.0+, Desktop GL 4.3+).
    let ver = |is_embedded, major, minor| glow::Version {
        major,
        minor,
        is_embedded,
        revision: None,
        vendor_info: String::new(),
    };
    assert!(supports_invalidate_framebuffer(&ver(true, 3, 0)));
    assert!(supports_invalidate_framebuffer(&ver(true, 3, 2)));
    assert!(!supports_invalidate_framebuffer(&ver(true, 2, 0)));
    assert!(supports_invalidate_framebuffer(&ver(false, 4, 3)));
    assert!(supports_invalidate_framebuffer(&ver(false, 4, 5)));
    assert!(!supports_invalidate_framebuffer(&ver(false, 4, 2)));

    // 4. Live EGL context pin guard: `try_get_without_egl_lock` succeeds unpinned without binding
    //    any EGL context, and returns `None` while pinned so direct present never deadlocks.
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, _queue)) = gl_device() else {
        return;
    };
    let egl = unsafe { khronos_egl::DynamicInstance::<khronos_egl::EGL1_4>::load_required() }
        .expect("EGL dynamic instance");
    let hal_dev = unsafe { device.as_hal::<wgpu::hal::api::Gles>() }.unwrap();
    assert_eq!(egl.get_current_context(), None);
    {
        let guard = unsafe { hal_dev.context().try_get_without_egl_lock() };
        assert!(
            guard.is_some(),
            "unpinned EGL context must allow direct-present lock acquisition"
        );
        assert_eq!(
            egl.get_current_context(),
            None,
            "try_get_without_egl_lock must not make pbuffer current"
        );
    }
    device.with_gles_context_pinned(|| {
        let guard = unsafe { hal_dev.context().try_get_without_egl_lock() };
        assert!(
            guard.is_none(),
            "pinned EGL context must reject direct-present lock to avoid deadlock"
        );
    });
    assert_eq!(egl.get_current_context(), None);
}

#[test]
fn gles_command_encoder_dedup_cross_unit_gles30_attrs_and_query_copy() {
    use wgpu::hal::gles::dedup_self_test;

    dedup_self_test::cross_unit_bind_texture_invalidates_conflicting_mip_and_aspect_state();
    dedup_self_test::gles30_vertex_attribute_dedup_and_transition_dirty_mask();
    dedup_self_test::copy_query_results_invalidates_index_buffer_only_for_element_array_target();
}

#[test]
fn gl_program_binary_cache_persists_reloads_and_recovers_from_corruption() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device1, queue1)) = gl_device() else {
        return;
    };
    let supports_binary = unsafe {
        device1
            .as_hal::<Gles>()
            .is_some_and(|hal| hal.supports_program_binary())
    };
    if !supports_binary {
        eprintln!("skipped: GL context does not advertise GL_NUM_PROGRAM_BINARY_FORMATS > 0");
        return;
    }

    let tmp_root =
        std::env::temp_dir().join(format!("unbound-gl-progcache-gpu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_root);
    let cache_dir = tmp_root.join("gl-program-cache");

    let render_once = |device: &wgpu::Device, queue: &wgpu::Queue| -> Vec<[u8; 4]> {
        let configured = crate::gles_program_cache::configure_device(device, Some(&tmp_root));
        assert!(configured, "GL program binary cache should configure");
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gl program binary cache test"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
                @vertex fn vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
                    var pos = array<vec2<f32>, 3>(
                        vec2<f32>(-1.0, -1.0),
                        vec2<f32>( 3.0, -1.0),
                        vec2<f32>(-1.0,  3.0)
                    );
                    return vec4<f32>(pos[idx], 0.0, 1.0);
                }
                @fragment fn fs() -> @location(0) vec4<f32> {
                    return vec4<f32>(42.0 / 255.0, 180.0 / 255.0, 99.0 / 255.0, 1.0);
                }
                "#
                .into(),
            ),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gl program binary cache pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(TARGET.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let tex = texture(
            device,
            (4, 4, 1),
            1,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            &[],
        );
        let view = tex.create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.draw(0..3, 0..1);
        }
        queue.submit(Some(enc.finish()));
        unsafe {
            if let Some(hal) = device.as_hal::<Gles>() {
                hal.flush_program_binary_cache();
            }
        }
        read(device, queue, &tex)
    };

    let expected = vec![[42, 180, 99, 255]; 16];

    // 1. Cold compile + persist to disk.
    let pixels1 = render_once(&device1, &queue1);
    assert_eq!(
        pixels1, expected,
        "cold GL draw should match expected color"
    );
    drop((device1, queue1));

    let cached_files: Vec<_> = std::fs::read_dir(&cache_dir)
        .expect("cache dir should exist after cold compile")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("ugpb"))
        .collect();
    assert!(
        !cached_files.is_empty(),
        "expected at least one persisted .ugpb program binary in {}",
        cache_dir.display()
    );

    // 2. Warm reload on a fresh GL device (hits glProgramBinary from disk).
    let (device2, queue2) = gl_device().expect("second GL device");
    let pixels2 = render_once(&device2, &queue2);
    assert_eq!(
        pixels2, expected,
        "warm glProgramBinary reload must produce identical pixels"
    );
    drop((device2, queue2));

    // 3. Corrupt the cached file on disk -> must recover cleanly via source recompile.
    for path in &cached_files {
        let mut bytes = std::fs::read(path).unwrap();
        if let Some(last) = bytes.last_mut() {
            *last ^= 0xFF;
        }
        std::fs::write(path, &bytes).unwrap();
    }
    let (device3, queue3) = gl_device().expect("third GL device");
    let pixels3 = render_once(&device3, &queue3);
    assert_eq!(
        pixels3, expected,
        "corrupted cache entry must fall back to source compile and render identically"
    );

    let _ = std::fs::remove_dir_all(&tmp_root);
}

/// End-to-end headless GPU pixel-readback regression test on `wgpu::Backends::GL` with
/// `GraphicsDevice::Vulkan` reversed-Z conventions covering:
/// 1. Legacy short fallback ShadowCaster chain (`Fallback "Diffuse"` -> `"Legacy Shaders/Diffuse"`
///    -> `Fallback "VertexLit"` -> `"Legacy Shaders/VertexLit"` ShadowCaster pass) vs `Fallback Off`
///    control.
/// 2. Direct forward directional shadow receiving under `HardOnly` (Point comparison sampler),
///    `Soft` (Bilinear PCF comparison sampler with intermediate edge texels), and Mixed/Hard +
///    `LIGHTMAP_SHADOW_MIXING`.
/// 3. `Unlit/Color` (`unity_builtin_extra` `fileID 10755`) flat unlit color rendering.
#[test]
fn gl_backend_builtin_legacy_fallback_shadows_and_unlit_color_readback() {
    use crate::commands::{self, ArenaRange, Command, CommandBatch, Draw, DrawTint};
    use crate::device::DeviceConventions;
    use crate::executor::{UnityRenderer, Upload};
    use crate::materials::Resolver;
    use crate::protocol::{PropName, Vector3, owned};
    use crate::shaderlab::ShaderIndex;
    use std::sync::{Arc, Mutex};

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::GL,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Some(adapter) = crate::device::block_on(instance.enumerate_adapters(wgpu::Backends::GL))
        .into_iter()
        .find(|a| a.get_info().backend == wgpu::Backend::Gl)
    else {
        return;
    };
    let (device, queue) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("gl legacy fallback shadows and unlit color test"),
            required_features: adapter.features(),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("gl device");

    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound_gl_legacy_fb_shadows_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let _tmp_guard = TempDirGuard(tmp_dir.clone());

    let mobile_toon_body = r#"
SubShader {
    Pass {
        Name "FORWARD"
        Tags { "LightMode"="ForwardBase" }
        Cull Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        #pragma target 3.5
        #pragma multi_compile _ SHADOWS_SCREEN
        #pragma multi_compile _ LIGHTMAP_SHADOW_MIXING
        float4x4 unity_MatrixVP;
        float4x4 unity_ObjectToWorld;
        float4x4 unity_WorldToShadow[4];
        float4 _LightShadowData;
        Texture2D _ShadowMapTexture;
        SamplerComparisonState sampler_ShadowMapTexture;

        struct appdata { float4 vertex : POSITION; };
        struct v2f {
            float4 pos : SV_POSITION;
            float4 shadowCoord : TEXCOORD0;
        };
        v2f vert(appdata v) {
            v2f o;
            float4 wpos = mul(unity_ObjectToWorld, v.vertex);
            o.pos = mul(unity_MatrixVP, wpos);
            o.shadowCoord = mul(unity_WorldToShadow[0], wpos);
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            float lit = 1.0;
        #ifdef SHADOWS_SCREEN
            float3 coord = i.shadowCoord.xyz / i.shadowCoord.w;
            float raw = _ShadowMapTexture.SampleCmpLevelZero(
                sampler_ShadowMapTexture, coord.xy, coord.z);
            lit = lerp(_LightShadowData.x, 1.0, raw);
        #endif
        #ifdef LIGHTMAP_SHADOW_MIXING
            float mixTag = 0.5;
        #else
            float mixTag = 1.0;
        #endif
            return float4(lit, mixTag, lit, 1.0);
        }
        ENDHLSL
    }
}
"#;
    std::fs::write(
        tmp_dir.join("MobileToon.shader"),
        format!("Shader \"Test/MobileToon\" {{{mobile_toon_body} Fallback \"Diffuse\" }}\n"),
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("MobileToonNoFallback.shader"),
        format!("Shader \"Test/MobileToonNoFallback\" {{{mobile_toon_body} Fallback Off }}\n"),
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("LegacyDiffuse.shader"),
        r#"Shader "Legacy Shaders/Diffuse" {
SubShader {
    Pass {
        Name "FORWARD"
        Tags { "LightMode"="ForwardBase" }
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4x4 unity_MatrixVP;
        float4x4 unity_ObjectToWorld;
        float4 vert(float4 v : POSITION) : SV_POSITION {
            return mul(unity_MatrixVP, mul(unity_ObjectToWorld, v));
        }
        float4 frag() : SV_Target { return float4(1.0, 1.0, 1.0, 1.0); }
        ENDHLSL
    }
}
Fallback "VertexLit"
}
"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("LegacyVertexLit.shader"),
        r#"Shader "Legacy Shaders/VertexLit" {
SubShader {
    Pass {
        Name "VERTEX"
        Tags { "LightMode"="Vertex" }
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4x4 unity_MatrixVP;
        float4x4 unity_ObjectToWorld;
        float4 vert(float4 v : POSITION) : SV_POSITION {
            return mul(unity_MatrixVP, mul(unity_ObjectToWorld, v));
        }
        float4 frag() : SV_Target { return float4(1.0, 1.0, 1.0, 1.0); }
        ENDHLSL
    }
    Pass {
        Name "ShadowCaster"
        Tags { "LightMode"="ShadowCaster" }
        Cull Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        #pragma target 3.5
        float4x4 unity_MatrixVP;
        float4x4 unity_ObjectToWorld;
        float4 vert(float4 v : POSITION) : SV_POSITION {
            return mul(unity_MatrixVP, mul(unity_ObjectToWorld, v));
        }
        float4 frag() : SV_Target { return float4(0.0, 0.0, 0.0, 1.0); }
        ENDHLSL
    }
}
Fallback Off
}
"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("UnlitColor.shader"),
        r#"Shader "Unlit/Color" {
Properties { _Color ("Main Color", Color) = (1,1,1,1) }
SubShader {
    Pass {
        Cull Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4x4 unity_MatrixVP;
        float4x4 unity_ObjectToWorld;
        float4 _Color;
        float4 vert(float4 v : POSITION) : SV_POSITION {
            return mul(unity_MatrixVP, mul(unity_ObjectToWorld, v));
        }
        float4 frag() : SV_Target { return _Color; }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();

    // Verify legacy short fallback chain resolves ShadowCaster to `Legacy Shaders/VertexLit` pass 1,
    // while the `Fallback Off` control has no ShadowCaster pass.
    let mut index = ShaderIndex::scan(&[tmp_dir.clone()]);
    let resolve_shadow_caster = |idx: &mut ShaderIndex, start: &str| -> Option<(String, i32)> {
        let mut current = start.to_string();
        for _ in 0..8 {
            let lab = idx.get(&current)?.clone();
            if let Some(pass_idx) = lab.passes.iter().position(|p| {
                p.states
                    .tags
                    .get("LightMode")
                    .is_some_and(|lm| lm == "ShadowCaster")
            }) {
                return Some((lab.name, pass_idx as i32));
            }
            let fb = lab.fallback?;
            if fb.eq_ignore_ascii_case("off") {
                return None;
            }
            current = fb;
        }
        None
    };
    let (caster_shader, caster_pass) = resolve_shadow_caster(&mut index, "Test/MobileToon").expect(
        "Test/MobileToon must inherit ShadowCaster through Fallback \"Diffuse\" -> \"VertexLit\"",
    );
    assert_eq!(caster_shader, "Legacy Shaders/VertexLit");
    assert_eq!(caster_pass, 1);
    assert!(
        resolve_shadow_caster(&mut index, "Test/MobileToonNoFallback").is_none(),
        "Fallback Off control must have no ShadowCaster pass"
    );

    let resolver = Resolver::new(index);
    let compiled = crate::compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        includes: unbound_shaders::Includes::default(),
        unity_version: 6000071,
        platform_defines: vec!["SHADER_API_MOBILE".into()],
        cache_dir: None,
        device: unbound_graphics::GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_graphics::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        true,
        None,
    );

    let make_quad = |x0: f32, x1: f32, y0: f32, y1: f32, z: f32| owned::Mesh {
        positions: vec![
            Vector3 { x: x0, y: y0, z },
            Vector3 { x: x1, y: y0, z },
            Vector3 { x: x1, y: y1, z },
            Vector3 { x: x0, y: y1, z },
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };
    // Full-screen receiver at z = -7.0 (z_shadow = 0.3) and center caster at z = -2.0 (z_shadow = 0.8),
    // spanning u in [5/16, 11/16] on the 16x16 shadow map.
    renderer.apply(Upload::UploadMesh(1, make_quad(-1.0, 1.0, -1.0, 1.0, -7.0)));
    renderer.apply(Upload::UploadMesh(
        2,
        make_quad(-0.375, 0.375, -1.0, 1.0, -2.0),
    ));

    // Shadow maps: handle 10 = HardOnly (Point), handle 11 = Soft (Bilinear); color target = 12.
    for (handle, filter_mode) in [(10u64, 0i32), (11u64, 1i32)] {
        renderer.apply(Upload::UploadTexture(
            handle,
            owned::Texture {
                width: 16,
                height: 16,
                layers: 1,
                mip_count: 1,
                dimension: 2,
                format: 5,
                filter_mode,
                wrap_u: 1,
                wrap_v: 1,
                render_target: true,
                depth_bits: 16,
                samples: 1,
                depth_compare: Some(true),
                ..Default::default()
            },
        ));
    }
    renderer.apply(Upload::UploadTexture(
        12,
        owned::Texture {
            width: 96,
            height: 32,
            layers: 1,
            mip_count: 1,
            dimension: 2,
            format: 0,
            render_target: true,
            depth_bits: 24,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        20,
        owned::Material {
            shader: "Test/MobileToon".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        21,
        owned::Material {
            shader: caster_shader,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        22,
        owned::Material {
            shader: "Unlit/Color".into(),
            properties: vec![(
                PropName::intern("_Color"),
                owned::PropertyValue::Vector([0.2, 0.8, 0.4, 1.0]),
            )],
            ..Default::default()
        },
    ));

    let ident = [
        1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let shadow_ortho = [
        1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -0.2, 0.0, 0.0, 0.0, -1.0, 1.0,
    ];
    let cam_ortho = [
        1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -0.1, 0.0, 0.0, 0.0, -1.0, 1.0,
    ];
    let w2s0 = [
        0.5f32, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.1, 0.0, 0.5, 0.5, 1.0, 1.0,
    ];
    let mut w2s = vec![0.0f32; 64];
    w2s[0..16].copy_from_slice(&w2s0);

    let mut render_shadow_case = |shadow_map: u64,
                                  cast_shadow: bool,
                                  darkness: f32,
                                  lightmap_shadow_mixing: bool|
     -> Vec<u8> {
        let mut batch = CommandBatch::new();
        batch.push(Command::BeginFrame {
            screen_width: 96,
            screen_height: 32,
            color_space: 0,
            fixed_game_view: false,
        });
        batch.push(Command::SetTarget {
            color: shadow_map,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: ArenaRange::EMPTY,
        });
        batch.push(Command::Viewport([0.0, 0.0, 16.0, 16.0]));
        batch.push(Command::Clear {
            flags: commands::clear::DEPTH,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        });
        batch.push(Command::Camera {
            view: ident,
            projection: shadow_ortho,
            flags: 0,
            clip_planes: None,
        });
        if cast_shadow {
            batch.push(Command::Draw(Draw {
                mesh: 2,
                submesh: 0,
                material: 21,
                pass: caster_pass,
                model: ident,
                color: [1.0; 4],
                tint: DrawTint::None,
                main_texture: 0,
                clip: None,
                flip_winding: false,
                raw_winding: false,
                properties: ArenaRange::EMPTY,
            }));
        }

        batch.push(Command::Keyword(PropName::intern("SHADOWS_SCREEN"), true));
        batch.push(Command::Keyword(
            PropName::intern("LIGHTMAP_SHADOW_MIXING"),
            lightmap_shadow_mixing,
        ));
        batch.push(Command::Global(
            PropName::intern("unity_WorldToShadow"),
            owned::PropertyValue::Array {
                components: 16,
                data: w2s.clone().into(),
            },
        ));
        batch.push(Command::Global(
            PropName::intern("_LightShadowData"),
            owned::PropertyValue::Vector([darkness, 1.0, 0.0, 0.0]),
        ));
        batch.push(Command::Global(
            PropName::intern("_ShadowMapTexture"),
            owned::PropertyValue::Texture {
                handle: shadow_map,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ));
        batch.push(Command::SetTarget {
            color: 12,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: ArenaRange::EMPTY,
        });
        batch.push(Command::Viewport([0.0, 0.0, 96.0, 32.0]));
        batch.push(Command::Clear {
            flags: commands::clear::COLOR | commands::clear::DEPTH,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        });
        batch.push(Command::Camera {
            view: ident,
            projection: cam_ortho,
            flags: 0,
            clip_planes: None,
        });
        batch.push(Command::Draw(Draw {
            mesh: 1,
            submesh: 0,
            material: 20,
            pass: 0,
            model: ident,
            color: [1.0; 4],
            tint: DrawTint::None,
            main_texture: 0,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            properties: ArenaRange::EMPTY,
        }));
        batch.push(Command::EndFrame);
        renderer.execute(batch);
        renderer
            .read_pixels(12, [0, 0, 96, 32], false)
            .expect("readback")
    };

    let px_at = |px: &[u8], x: usize, y: usize| {
        let o = (y * 96 + x) * 4;
        [px[o], px[o + 1], px[o + 2], px[o + 3]]
    };

    // Case A: HardOnly (Point sampler, strength 0.327 -> darkness 0.673 -> ~172 inside shadow).
    let hard_px = render_shadow_case(10, true, 0.673, false);
    let hard_center = px_at(&hard_px, 48, 16);
    let hard_outside = px_at(&hard_px, 8, 16);
    assert!(
        (165..=178).contains(&hard_center[0]),
        "HardOnly shadowed center must be ~172, got {hard_center:?}"
    );
    assert_eq!(hard_outside[0], 255, "HardOnly exterior must be lit");
    let hard_intermediate = (24..=36)
        .filter(|&x| {
            let r = px_at(&hard_px, x, 16)[0];
            r > 180 && r < 245
        })
        .count();
    assert_eq!(
        hard_intermediate, 0,
        "HardOnly Point comparison sampler must produce a crisp step without intermediate values"
    );

    // Case B: Soft (Bilinear comparison sampler, darkness 0.2 -> ~51 inside shadow, smooth edge).
    let soft_px = render_shadow_case(11, true, 0.2, false);
    let soft_center = px_at(&soft_px, 48, 16);
    let soft_outside = px_at(&soft_px, 8, 16);
    assert!(
        (45..=58).contains(&soft_center[0]),
        "Soft shadowed center must be ~51, got {soft_center:?}"
    );
    assert_eq!(soft_outside[0], 255, "Soft exterior must be lit");
    let soft_intermediate = (24..=36)
        .filter(|&x| {
            let r = px_at(&soft_px, x, 16)[0];
            r > 65 && r < 240
        })
        .count();
    assert!(
        soft_intermediate >= 2,
        "Soft Bilinear comparison sampler must produce smooth intermediate PCF edge pixels (found {soft_intermediate})"
    );

    // Case C: Mixed/Hard + LIGHTMAP_SHADOW_MIXING (darkness 0.35 -> ~89, green tag ~128).
    let mixed_px = render_shadow_case(10, true, 0.35, true);
    let mixed_center = px_at(&mixed_px, 48, 16);
    let mixed_outside = px_at(&mixed_px, 8, 16);
    assert!(
        (83..=96).contains(&mixed_center[0]) && (120..=135).contains(&mixed_center[1]),
        "Mixed/Hard + LIGHTMAP_SHADOW_MIXING center must be darkened with mix tag ~128, got {mixed_center:?}"
    );
    assert!(
        mixed_outside[0] == 255 && (120..=135).contains(&mixed_outside[1]),
        "Mixed/Hard + LIGHTMAP_SHADOW_MIXING exterior must stay lit with mix tag ~128, got {mixed_outside:?}"
    );

    // Case D: Fallback Off control (no caster drawn) leaves center unshadowed.
    let no_cast_px = render_shadow_case(10, false, 0.2, false);
    assert_eq!(
        px_at(&no_cast_px, 48, 16)[0],
        255,
        "Fallback Off control (no ShadowCaster pass) must not cast a shadow"
    );

    // Case E: `Unlit/Color` (`unity_builtin_extra` fileID 10755) renders flat unlit `_Color`.
    let mut unlit_batch = CommandBatch::new();
    unlit_batch.push(Command::BeginFrame {
        screen_width: 96,
        screen_height: 32,
        color_space: 0,
        fixed_game_view: false,
    });
    unlit_batch.push(Command::SetTarget {
        color: 12,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: ArenaRange::EMPTY,
    });
    unlit_batch.push(Command::Viewport([0.0, 0.0, 96.0, 32.0]));
    unlit_batch.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    unlit_batch.push(Command::Camera {
        view: ident,
        projection: cam_ortho,
        flags: 0,
        clip_planes: None,
    });
    unlit_batch.push(Command::Draw(Draw {
        mesh: 1,
        submesh: 0,
        material: 22,
        pass: 0,
        model: ident,
        color: [1.0; 4],
        tint: DrawTint::None,
        main_texture: 0,
        clip: None,
        flip_winding: false,
        raw_winding: false,
        properties: ArenaRange::EMPTY,
    }));
    unlit_batch.push(Command::EndFrame);
    renderer.execute(unlit_batch);
    let unlit_px = renderer
        .read_pixels(12, [0, 0, 96, 32], false)
        .expect("unlit readback");
    let unlit_center = px_at(&unlit_px, 48, 16);
    assert!(
        (49..=53).contains(&unlit_center[0])
            && (202..=206).contains(&unlit_center[1])
            && (100..=104).contains(&unlit_center[2])
            && unlit_center[3] == 255,
        "Unlit/Color (fileID 10755) must render flat [51, 204, 102, 255], got {unlit_center:?}"
    );
}

#[test]
fn gles_queue_state_caches_fbo_texparam_vao_and_egl_swap_interval() {
    use wgpu::hal::gles::{
        direct_present_srgb_compatible, egl_swap_interval_for_present_mode, state_cache_self_test,
    };

    state_cache_self_test::draw_fbo_attachment_tracking_detaches_only_bound_slots_and_kinds();
    state_cache_self_test::texture_param_cache_skips_identical_binds_and_invalidates_on_recreate();
    state_cache_self_test::vertex_attrib_cache_dedups_binds_enables_and_divisors();
    state_cache_self_test::gl_state_cache_dedups_and_invalidates_on_object_delete();

    // Uncapped present modes map to eglSwapInterval(0); VSync modes map to 1.
    assert_eq!(
        egl_swap_interval_for_present_mode(wgpu::PresentMode::Immediate),
        0
    );
    assert_eq!(
        egl_swap_interval_for_present_mode(wgpu::PresentMode::AutoNoVsync),
        0
    );
    assert_eq!(
        egl_swap_interval_for_present_mode(wgpu::PresentMode::Fifo),
        1
    );

    // Gamma on GLES: Rgba8Unorm source + non-sRGB Rgba8Unorm EGL surface is direct-present compatible.
    assert!(direct_present_srgb_compatible(
        true,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Rgba8Unorm,
        false
    ));
    // Negative control: Gamma Rgba8Unorm source into an sRGB EGL surface must fall back on GLES.
    assert!(!direct_present_srgb_compatible(
        true,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        true
    ));
}

#[test]
fn gl_pretranslated_glsl_batched_precompile_and_ugsl_cache_match_naga_pixels() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };

    let tmp_root = std::env::temp_dir().join(format!(
        "unbound-gl-pretranslate-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_root);
    let _ = crate::gles_program_cache::configure_device(&device, Some(&tmp_root));

    let wgsl = r#"
@vertex fn vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(pos[idx], 0.0, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> {
    return vec4<f32>(0.5019608, 0.2509804, 0.7490196, 1.0);
}
"#;

    let render_with_modules = |vs_mod: &wgpu::ShaderModule,
                               fs_mod: &wgpu::ShaderModule,
                               vs_entry: &str,
                               fs_entry: &str,
                               layout: &wgpu::PipelineLayout|
     -> Vec<[u8; 4]> {
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pretranslate parity"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: vs_mod,
                entry_point: Some(vs_entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: fs_mod,
                entry_point: Some(fs_entry),
                compilation_options: Default::default(),
                targets: &[Some(TARGET.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let target = texture(
            &device,
            (4, 4, 1),
            1,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            &[],
        );
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
        read(&device, &queue, &target)
    };

    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("empty"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });

    // 1. Reference draw via Naga WGSL compilation.
    let naga_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("naga ref"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let ref_pixels = render_with_modules(&naga_mod, &naga_mod, "vs", "fs", &layout);
    assert_eq!(ref_pixels[0], [128, 64, 191, 255]);

    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("pretranslate ubo bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let ubo_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("pretranslate ubo"),
        contents: bytemuck::cast_slice(&[0.5019608f32, 0.2509804, 0.7490196, 1.0]),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let ubo_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("pretranslate ubo bg"),
        layout: &bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: ubo_buf.as_entire_binding(),
        }],
    });
    let ubo_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("pretranslate ubo layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });

    // 2. Pre-translated GLSL passthrough with `needs_binding_remap: true` (UBO without explicit
    // `layout(binding = 0)`) bypasses Naga, remaps the UBO block, and produces bit-exact pixels.
    let vs_stage = unbound_shaders::gles_pretranslate::GlesPretranslatedStage {
        glsl: "#version 450 core\nvoid main() {\n    vec2 pos[3] = vec2[3](vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));\n    gl_Position = vec4(pos[gl_VertexID], 0.0, 1.0);\n    gl_Position.yz = vec2(-gl_Position.y, gl_Position.z * 2.0 - gl_Position.w);\n}\n".to_string(),
        glsl_version: 450,
        writer_flags: 0,
        needs_binding_remap: false,
        name_bindings: Vec::new(),
        sampler_pairs: Vec::new(),
        varyings: Vec::new(),
        clip_distance_count: 0,
    };
    let fs_stage = unbound_shaders::gles_pretranslate::GlesPretranslatedStage {
        glsl: "#version 450 core\nlayout(std140) uniform TintBlock { vec4 tint; };\nlayout(location = 0) out vec4 _fs2p_location0;\nvoid main() {\n    _fs2p_location0 = tint;\n}\n".to_string(),
        glsl_version: 450,
        writer_flags: 0,
        needs_binding_remap: true,
        name_bindings: vec![unbound_shaders::gles_pretranslate::GlesBindingRef {
            name: "TintBlock".to_string(),
            register: unbound_shaders::gles_pretranslate::GLES_REGISTER_UNIFORM_BUFFER,
            slot: 0,
        }],
        sampler_pairs: Vec::new(),
        varyings: Vec::new(),
        clip_distance_count: 0,
    };
    let vs_encoded = unbound_shaders::gles_pretranslate::encode_passthrough_glsl(&vs_stage);
    let fs_encoded = unbound_shaders::gles_pretranslate::encode_passthrough_glsl(&fs_stage);

    let hits_before = unsafe {
        device
            .as_hal::<Gles>()
            .map_or(0, |hal| hal.pretranslated_glsl_hits())
    };
    let vs_pre = unsafe {
        device.create_shader_module_passthrough(wgpu::ShaderModuleDescriptorPassthrough {
            label: Some("pretranslated vs"),
            entry_points: std::borrow::Cow::Owned(vec![wgpu::PassthroughShaderEntryPoint {
                name: std::borrow::Cow::Borrowed("vs"),
                workgroup_size: (0, 0, 0),
            }]),
            glsl: Some(std::borrow::Cow::Owned(vs_encoded)),
            ..Default::default()
        })
    };
    let fs_pre = unsafe {
        device.create_shader_module_passthrough(wgpu::ShaderModuleDescriptorPassthrough {
            label: Some("pretranslated fs"),
            entry_points: std::borrow::Cow::Owned(vec![wgpu::PassthroughShaderEntryPoint {
                name: std::borrow::Cow::Borrowed("fs"),
                workgroup_size: (0, 0, 0),
            }]),
            glsl: Some(std::borrow::Cow::Owned(fs_encoded)),
            ..Default::default()
        })
    };
    // Batch-precompile via the 2-phase pipelined GL link path first.
    let precompiled = device.precompile_gles_programs(&[wgpu::GlesProgramPrecompile {
        layout: &ubo_layout,
        vertex: &vs_pre,
        vertex_entry: "vs",
        fragment: Some(&fs_pre),
        fragment_entry: Some("fs"),
        label: Some("pretranslate parity"),
    }]);
    assert_eq!(
        precompiled, 1,
        "pipelined precompile_gles_programs should link the pre-translated program"
    );
    let pre_pixels = {
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pretranslate parity ubo"),
            layout: Some(&ubo_layout),
            vertex: wgpu::VertexState {
                module: &vs_pre,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &fs_pre,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(TARGET.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let target = texture(
            &device,
            (4, 4, 1),
            1,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            &[],
        );
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &ubo_bg, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
        read(&device, &queue, &target)
    };
    let hits_after = unsafe {
        device
            .as_hal::<Gles>()
            .map_or(0, |hal| hal.pretranslated_glsl_hits())
    };
    assert!(
        hits_after >= hits_before + 2,
        "pre-translated VS + FS must bypass Naga and increment pretranslated_glsl_hits (before={hits_before}, after={hits_after})"
    );
    assert_eq!(
        pre_pixels, ref_pixels,
        "pre-translated GLSL passthrough with needs_binding_remap must produce bit-exact pixels matching Naga WGSL"
    );

    // 3. Flush async disk writer, verify `.ugsl` entries exist on disk, remove `.ugpb` binaries
    // to simulate `GL_NUM_PROGRAM_BINARY_FORMATS == 0`, and verify a fresh GL device hits `.ugsl`
    // (`glsl_disk_cache_hits >= 2`) and renders bit-exact pixels.
    crate::gles_program_cache::flush_device(&device);
    let cache_dir = tmp_root.join("gl-program-cache");
    let mut ugsl_count = 0usize;
    for entry in std::fs::read_dir(&cache_dir)
        .expect("cache dir exists")
        .filter_map(Result::ok)
    {
        let path = entry.path();
        match path.extension().and_then(|s| s.to_str()) {
            Some("ugsl") => ugsl_count += 1,
            Some("ugpb") => {
                let _ = std::fs::remove_file(&path);
            }
            _ => {}
        }
    }
    assert!(
        ugsl_count >= 2,
        "cold WGSL compile must persist translated GLSL .ugsl cache entries (found {ugsl_count})"
    );

    drop(ubo_bg);
    drop(ubo_buf);
    drop(bgl);
    drop(ubo_layout);
    drop(vs_pre);
    drop(fs_pre);
    drop(naga_mod);
    drop(layout);
    drop(queue);
    drop(device);

    if let Some((device2, queue2)) = gl_device() {
        let _ = crate::gles_program_cache::configure_device(&device2, Some(&tmp_root));
        let disk_hits_before = unsafe {
            device2
                .as_hal::<Gles>()
                .map_or(0, |hal| hal.glsl_disk_cache_hits())
        };
        let layout2 = device2.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("empty2"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let naga_mod2 = device2.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("naga warm"),
            source: wgpu::ShaderSource::Wgsl(wgsl.into()),
        });
        let pipeline2 = device2.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ugsl warm parity"),
            layout: Some(&layout2),
            vertex: wgpu::VertexState {
                module: &naga_mod2,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &naga_mod2,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(TARGET.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let target2 = texture(
            &device2,
            (4, 4, 1),
            1,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            &[],
        );
        let view2 = target2.create_view(&Default::default());
        let mut encoder2 = device2.create_command_encoder(&Default::default());
        {
            let mut pass = encoder2.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view2,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline2);
            pass.draw(0..3, 0..1);
        }
        queue2.submit([encoder2.finish()]);
        let warm_pixels = read(&device2, &queue2, &target2);
        let disk_hits_after = unsafe {
            device2
                .as_hal::<Gles>()
                .map_or(0, |hal| hal.glsl_disk_cache_hits())
        };
        assert!(
            disk_hits_after >= disk_hits_before + 2,
            "warm WGSL compile on fresh device must hit .ugsl disk cache (before={disk_hits_before}, after={disk_hits_after})"
        );
        assert_eq!(
            warm_pixels, ref_pixels,
            "warm .ugsl disk cache hit must produce bit-exact pixels matching cold Naga WGSL"
        );
    }

    let _ = std::fs::remove_dir_all(&tmp_root);
}

#[test]
fn gl_gamma_direct_present_blit_preserves_exact_gamma_bytes() {
    use wgpu::hal::gles::glow::HasContext as _;

    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };

    // Source Gamma Rgba8Unorm screen target filled with exact mid-tone bytes [128, 64, 191, 255].
    // Any unwanted sRGB encode/decode shifts 128 -> ~188 or ~55 (>50 units error).
    let expected = [128u8, 64, 191, 255];
    let src_tex = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT,
        &[],
    );
    let src_bytes: Vec<u8> = expected.iter().copied().cycle().take(4 * 4 * 4).collect();
    queue.write_texture(
        src_tex.as_image_copy(),
        &src_bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16),
            rows_per_image: Some(4),
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );

    // 1. Reference shader present onto non-sRGB Rgba8Unorm (color_space=0 Gamma, srgb=false).
    let shader_dst = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    let mut pipelines = crate::pipelines::Pipelines::new(&device, None);
    let blit_pipe = pipelines.blit(&device, TARGET);
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        ..Default::default()
    });
    let params = crate::surface::present_params(&device);
    let frame = crate::executor::Presented {
        color: src_tex.create_view(&Default::default()),
        size: (4, 4),
        frame: 1,
        color_space: 0,
        top_down: false,
        fixed_game_view: false,
        is_scene_view: false,
        slot: 0,
        stats: Default::default(),
    };
    let mode = crate::surface::present_mode_uniform(&frame, false);
    queue.write_buffer(&params, 0, bytemuck::cast_slice(&mode));
    let bg = crate::surface::create_present_bind_group(
        &device,
        &pipelines.blit_layout,
        &sampler,
        &frame,
        &params,
    );
    {
        let dst_view = shader_dst.create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gamma shader present ref"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &dst_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            crate::surface::draw_present(&mut pass, (&blit_pipe, &bg), (4, 4), (4, 4), false);
        }
        queue.submit([enc.finish()]);
    }
    let shader_pixels = read(&device, &queue, &shader_dst);
    assert_eq!(shader_pixels, vec![expected; 16]);

    // 2. Direct glBlitFramebuffer onto non-sRGB Rgba8Unorm FBO (matching Gamma EGL surface).
    let direct_dst = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    // Negative control target: sRGB FBO with GL_FRAMEBUFFER_SRGB enabled (the old bug).
    let srgb_dst = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("srgb negative control"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    // Mark `direct_dst` and `srgb_dst` initialized in wgpu-core so `copy_texture_to_buffer` does
    // not lazy-clear over our raw `glBlitFramebuffer` output.
    let zeros = vec![0u8; 4 * 4 * 4];
    for dst in [&direct_dst, &srgb_dst] {
        queue.write_texture(
            dst.as_image_copy(),
            &zeros,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16),
                rows_per_image: Some(4),
            },
            wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
        );
    }
    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();

    let raw_tex = |t: &wgpu::Texture| -> wgpu::hal::gles::glow::Texture {
        unsafe {
            match t.as_hal::<Gles>().expect("GL texture").inner {
                wgpu::hal::gles::TextureInner::Texture { raw, .. } => raw,
                _ => panic!("expected GL texture"),
            }
        }
    };
    let src_gl = raw_tex(&src_tex);
    let dst_gl = raw_tex(&direct_dst);
    let srgb_gl = raw_tex(&srgb_dst);

    unsafe {
        let hal_dev = device.as_hal::<Gles>().expect("GL device");
        let gl = hal_dev.context().lock();
        let read_fbo = gl.create_framebuffer().unwrap();
        let draw_fbo = gl.create_framebuffer().unwrap();

        gl.disable(wgpu::hal::gles::glow::SCISSOR_TEST);
        gl.color_mask(true, true, true, true);
        gl.bind_framebuffer(wgpu::hal::gles::glow::READ_FRAMEBUFFER, Some(read_fbo));
        gl.framebuffer_texture_2d(
            wgpu::hal::gles::glow::READ_FRAMEBUFFER,
            wgpu::hal::gles::glow::COLOR_ATTACHMENT0,
            wgpu::hal::gles::glow::TEXTURE_2D,
            Some(src_gl),
            0,
        );
        gl.bind_framebuffer(wgpu::hal::gles::glow::DRAW_FRAMEBUFFER, Some(draw_fbo));
        gl.framebuffer_texture_2d(
            wgpu::hal::gles::glow::DRAW_FRAMEBUFFER,
            wgpu::hal::gles::glow::COLOR_ATTACHMENT0,
            wgpu::hal::gles::glow::TEXTURE_2D,
            Some(dst_gl),
            0,
        );
        gl.disable(wgpu::hal::gles::glow::FRAMEBUFFER_SRGB);
        gl.blit_framebuffer(
            0,
            0,
            4,
            4,
            0,
            0,
            4,
            4,
            wgpu::hal::gles::glow::COLOR_BUFFER_BIT,
            wgpu::hal::gles::glow::NEAREST,
        );

        // Negative control: blitting Gamma Rgba8Unorm onto sRGB target with FRAMEBUFFER_SRGB on.
        gl.framebuffer_texture_2d(
            wgpu::hal::gles::glow::DRAW_FRAMEBUFFER,
            wgpu::hal::gles::glow::COLOR_ATTACHMENT0,
            wgpu::hal::gles::glow::TEXTURE_2D,
            Some(srgb_gl),
            0,
        );
        gl.enable(wgpu::hal::gles::glow::FRAMEBUFFER_SRGB);
        gl.blit_framebuffer(
            0,
            0,
            4,
            4,
            0,
            0,
            4,
            4,
            wgpu::hal::gles::glow::COLOR_BUFFER_BIT,
            wgpu::hal::gles::glow::NEAREST,
        );
        gl.bind_framebuffer(wgpu::hal::gles::glow::READ_FRAMEBUFFER, None);
        gl.bind_framebuffer(wgpu::hal::gles::glow::DRAW_FRAMEBUFFER, None);
        gl.delete_framebuffer(read_fbo);
        gl.delete_framebuffer(draw_fbo);
    }

    let direct_pixels = read(&device, &queue, &direct_dst);
    let srgb_pixels = read(&device, &queue, &srgb_dst);
    assert_eq!(
        direct_pixels, shader_pixels,
        "Gamma direct present blit onto non-sRGB Rgba8Unorm must match shader present bit-for-bit"
    );
    assert!(
        srgb_pixels[0][0].abs_diff(expected[0]) > 30,
        "negative control: sRGB destination must shift Gamma mid-tone (got {:?})",
        srgb_pixels[0]
    );
}

/// Headless GLES/OpenGL pixel-readback regression sharing the exact setup and assertions of
/// `skinned_unscaled_root_rigid_model_rim_and_winding_parity` on `wgpu::Backend::Gl`.
#[test]
fn gl_skinned_unscaled_root_rigid_model_rim_and_winding_parity() {
    use crate::device::DeviceConventions;
    use crate::executor::UnityRenderer;
    use crate::materials::Resolver;
    use crate::shaderlab::ShaderIndex;
    use std::sync::{Arc, Mutex};

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::GL,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Some(adapter) = crate::device::block_on(instance.enumerate_adapters(wgpu::Backends::GL))
        .into_iter()
        .find(|a| a.get_info().backend == wgpu::Backend::Gl)
    else {
        return;
    };
    let (device, queue) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("gl skinned rigid root rim parity test"),
            required_features: adapter.features(),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("gl device");

    let dir = std::env::temp_dir().join(format!(
        "unbound_gl_skinned_rigid_root_rim_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let _guard = TempDirGuard(dir.clone());

    crate::executor::tests_gpu::write_skinned_rigid_root_rim_shaders(&dir, "Gl");

    let resolver = Resolver::new(ShaderIndex::scan(&[dir.clone()]));
    let compiled = crate::compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        includes: unbound_shaders::Includes::default(),
        unity_version: 6000071,
        platform_defines: vec!["SHADER_API_MOBILE".into()],
        cache_dir: None,
        device: unbound_graphics::GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_graphics::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        true,
        None,
    );

    crate::executor::tests_gpu::assert_skinned_unscaled_root_rim_and_winding_parity(
        &mut renderer,
        "Gl",
        9801,
    );
}

#[test]
fn gl_state_shadow_cache_handles_resource_destroy_and_recreate() {
    let _lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };

    let format = wgpu::TextureFormat::Rgba8Unorm;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("gl_cache_recycle_shader"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            @group(0) @binding(0) var tex: texture_2d<f32>;
            @group(0) @binding(1) var samp: sampler;
            @group(0) @binding(2) var<uniform> tint: vec4<f32>;

            struct VsOut {
                @builtin(position) pos: vec4<f32>,
                @location(0) uv: vec2<f32>,
            };

            @vertex
            fn vs(@location(0) pos: vec2<f32>) -> VsOut {
                var o: VsOut;
                o.pos = vec4<f32>(pos, 0.0, 1.0);
                o.uv = vec2<f32>(0.5, 0.5);
                return o;
            }

            @fragment
            fn fs(i: VsOut) -> @location(0) vec4<f32> {
                return textureSample(tex, samp, i.uv) * tint;
            }
            "#
            .into(),
        ),
    });

    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 8,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                }],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });

    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());

    let verts: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];

    let render_with_fresh_resources = |tex_rgba: [u8; 4], tint: [f32; 4]| -> [u8; 4] {
        let vb = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: std::mem::size_of_val(&verts) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vb, 0, bytemuck::cast_slice(&verts));

        let ub = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&ub, 0, bytemuck::cast_slice(&tint));

        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            tex.as_image_copy(),
            &tex_rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let tex_view = tex.create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&tex_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: ub.as_entire_binding(),
                },
            ],
        });

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256 * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.draw(0..3, 0..1);
        }
        enc.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(4),
                },
            },
            wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(enc.finish()));
        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range().unwrap();
        let px = [data[0], data[1], data[2], data[3]];
        drop(data);
        readback.unmap();
        // Explicitly drop resources so GL can recycle texture/buffer/sampler names on the next call.
        drop(bg);
        drop(tex_view);
        drop(sampler);
        drop(tex);
        drop(ub);
        drop(vb);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        px
    };

    // Pass 1: red texture * white tint -> red.
    let px1 = render_with_fresh_resources([255, 0, 0, 255], [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(px1, [255, 0, 0, 255], "first draw must render red");

    // Pass 2: after destroying and recreating VB, UB, texture, sampler (potentially recycling
    // identical GL object IDs), green texture * half-blue/full-green tint must update immediately.
    let px2 = render_with_fresh_resources([0, 255, 0, 255], [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(
        px2,
        [0, 255, 0, 255],
        "second draw after GL handle destroy/recreate must render green, not stale red"
    );

    // Pass 3: white texture * blue tint -> blue.
    let px3 = render_with_fresh_resources([255, 255, 255, 255], [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(
        px3,
        [0, 0, 255, 255],
        "third draw after GL handle destroy/recreate must render blue"
    );
}

/// Regression test for `C::BufferBarrier(VERTEX)` invalidating VAO slot-0 format & vertex buffer
/// shadow state (`attrib_formats[0]`, `vertex_buffers[0]`, `attrib_pointers[0]`, `bound_array_buffer`).
///
/// Runs two compute->render cycles reusing the exact same render pipeline and vertex buffer:
/// - Pass 1: compute writes a full-screen triangle with green color into the `STORAGE | VERTEX`
///   buffer, followed by a render pass drawing it.
/// - Pass 2: compute overwrites the same buffer with a blue full-screen triangle; the barrier
///   issues `glVertexAttribPointer(0, 1, GL_BYTE, ...)` between passes, so the second render pass
///   MUST re-establish slot 0's format and vertex buffer binding and render blue (not garbage).
#[test]
fn gl_compute_vertex_buffer_barrier_preserves_slot0_format_and_binding() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    if device.limits().max_compute_workgroups_per_dimension == 0
        || device.limits().max_storage_buffers_per_shader_stage == 0
    {
        return;
    }

    let cs_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("barrier_vb_cs"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            struct Vertex {
                pos: vec4<f32>,
                color: vec4<f32>,
            };
            @group(0) @binding(0) var<storage, read_write> verts: array<Vertex, 3>;
            @group(0) @binding(1) var<uniform> fill_color: vec4<f32>;

            @compute @workgroup_size(1)
            fn main() {
                verts[0] = Vertex(vec4<f32>(-1.0, -1.0, 0.0, 1.0), fill_color);
                verts[1] = Vertex(vec4<f32>( 3.0, -1.0, 0.0, 1.0), fill_color);
                verts[2] = Vertex(vec4<f32>(-1.0,  3.0, 0.0, 1.0), fill_color);
            }
            "#
            .into(),
        ),
    });

    let rs_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("barrier_vb_rs"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            struct VsOut {
                @builtin(position) pos: vec4<f32>,
                @location(0) color: vec4<f32>,
            };
            @vertex
            fn vs_main(@location(0) pos: vec4<f32>, @location(1) color: vec4<f32>) -> VsOut {
                var o: VsOut;
                o.pos = pos;
                o.color = color;
                return o;
            }
            @fragment
            fn fs_main(i: VsOut) -> @location(0) vec4<f32> {
                return i.color;
            }
            "#
            .into(),
        ),
    });

    let cs_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("barrier_vb_cs_bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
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
    let cs_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("barrier_vb_cs_pl"),
        bind_group_layouts: &[Some(&cs_bgl)],
        immediate_size: 0,
    });
    let cs_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("barrier_vb_cs_pipe"),
        layout: Some(&cs_layout),
        module: &cs_module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let rs_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("barrier_vb_rs_pl"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    let rs_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("barrier_vb_rs_pipe"),
        layout: Some(&rs_layout),
        vertex: wgpu::VertexState {
            module: &rs_module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 32,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x4,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x4,
                        offset: 16,
                        shader_location: 1,
                    },
                ],
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module: &rs_module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });

    let vb = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("barrier_vb"),
        size: 3 * 32,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    });
    let ub = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("barrier_ub"),
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let cs_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("barrier_cs_bg"),
        layout: &cs_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: vb.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: ub.as_entire_binding(),
            },
        ],
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("barrier_rt"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("barrier_readback"),
        size: 256 * 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let run_cycle = |color: [f32; 4]| -> [u8; 4] {
        queue.write_buffer(&ub, 0, bytemuck::cast_slice(&color));
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut cpass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            cpass.set_pipeline(&cs_pipeline);
            cpass.set_bind_group(0, &cs_bg, &[]);
            cpass.dispatch_workgroups(1, 1, 1);
        }
        {
            let mut rpass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rpass.set_pipeline(&rs_pipeline);
            rpass.set_vertex_buffer(0, vb.slice(..));
            rpass.draw(0..3, 0..1);
        }
        enc.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(4),
                },
            },
            wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(enc.finish()));
        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range().unwrap();
        let px = [data[0], data[1], data[2], data[3]];
        drop(data);
        readback.unmap();
        px
    };

    assert_eq!(
        run_cycle([0.0, 1.0, 0.0, 1.0]),
        [0, 255, 0, 255],
        "first compute->vertex draw must render green"
    );
    assert_eq!(
        run_cycle([0.0, 0.0, 1.0, 1.0]),
        [0, 0, 255, 255],
        "second compute->vertex draw after BufferBarrier(VERTEX) must render blue, not stale/corrupted slot 0"
    );
}

#[test]
fn precompile_gles_programs_deduplicates_shared_stage_shaders_and_renders_exact_pixels() {
    let _gpu_lock = crate::gpu_test_lock();
    let Some((device, queue)) = gl_device() else {
        return;
    };
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("batch dedup layout"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });

    // Four separate ShaderModule handles sharing the exact same vertex GLSL source (modeling
    // multiple shaders/variants with identical VS), paired with four distinct fragment shaders.
    let vs_stage = unbound_shaders::gles_pretranslate::GlesPretranslatedStage {
        glsl: "#version 450 core\nvoid main() {\n    vec2 pos[3] = vec2[3](vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));\n    gl_Position = vec4(pos[gl_VertexID], 0.0, 1.0);\n    gl_Position.yz = vec2(-gl_Position.y, gl_Position.z * 2.0 - gl_Position.w);\n}\n".to_string(),
        glsl_version: 450,
        writer_flags: 0,
        needs_binding_remap: false,
        name_bindings: Vec::new(),
        sampler_pairs: Vec::new(),
        varyings: Vec::new(),
        clip_distance_count: 0,
    };
    let vs_encoded = unbound_shaders::gles_pretranslate::encode_passthrough_glsl(&vs_stage);

    let colors: [([f32; 4], [u8; 4]); 4] = [
        ([1.0, 0.0, 0.0, 1.0], [255, 0, 0, 255]),
        ([0.0, 1.0, 0.0, 1.0], [0, 255, 0, 255]),
        ([0.0, 0.0, 1.0, 1.0], [0, 0, 255, 255]),
        ([1.0, 1.0, 0.0, 1.0], [255, 255, 0, 255]),
    ];

    let mut vs_mods = Vec::with_capacity(colors.len());
    let mut fs_mods = Vec::with_capacity(colors.len());
    for (idx, (c, _)) in colors.iter().enumerate() {
        let vs_mod = unsafe {
            device.create_shader_module_passthrough(wgpu::ShaderModuleDescriptorPassthrough {
                label: Some(&format!("shared vs {idx}")),
                entry_points: std::borrow::Cow::Owned(vec![wgpu::PassthroughShaderEntryPoint {
                    name: std::borrow::Cow::Borrowed("vs"),
                    workgroup_size: (0, 0, 0),
                }]),
                glsl: Some(std::borrow::Cow::Owned(vs_encoded.clone())),
                ..Default::default()
            })
        };
        let fs_stage = unbound_shaders::gles_pretranslate::GlesPretranslatedStage {
            glsl: format!(
                "#version 450 core\nlayout(location = 0) out vec4 _fs2p_location0;\nvoid main() {{\n    _fs2p_location0 = vec4({:.1}, {:.1}, {:.1}, {:.1});\n}}\n",
                c[0], c[1], c[2], c[3]
            ),
            glsl_version: 450,
            writer_flags: 0,
            needs_binding_remap: false,
            name_bindings: Vec::new(),
            sampler_pairs: Vec::new(),
            varyings: Vec::new(),
            clip_distance_count: 0,
        };
        let fs_encoded = unbound_shaders::gles_pretranslate::encode_passthrough_glsl(&fs_stage);
        let fs_mod = unsafe {
            device.create_shader_module_passthrough(wgpu::ShaderModuleDescriptorPassthrough {
                label: Some(&format!("distinct fs {idx}")),
                entry_points: std::borrow::Cow::Owned(vec![wgpu::PassthroughShaderEntryPoint {
                    name: std::borrow::Cow::Borrowed("fs"),
                    workgroup_size: (0, 0, 0),
                }]),
                glsl: Some(std::borrow::Cow::Owned(fs_encoded)),
                ..Default::default()
            })
        };
        vs_mods.push(vs_mod);
        fs_mods.push(fs_mod);
    }

    // Failing-program control sharing the valid VS in the same batch exercises error detach +
    // single-delete cleanup without disturbing the 4 succeeding programs.
    let bad_fs_stage = unbound_shaders::gles_pretranslate::GlesPretranslatedStage {
        glsl: "#version 450 core\nlayout(location = 0) out vec4 _fs2p_location0;\nvoid main() { _fs2p_location0 = undeclared_symbol_for_error_test; }\n".to_string(),
        glsl_version: 450,
        writer_flags: 0,
        needs_binding_remap: false,
        name_bindings: Vec::new(),
        sampler_pairs: Vec::new(),
        varyings: Vec::new(),
        clip_distance_count: 0,
    };
    let bad_fs_mod = unsafe {
        device.create_shader_module_passthrough(wgpu::ShaderModuleDescriptorPassthrough {
            label: Some("bad fs control"),
            entry_points: std::borrow::Cow::Owned(vec![wgpu::PassthroughShaderEntryPoint {
                name: std::borrow::Cow::Borrowed("fs"),
                workgroup_size: (0, 0, 0),
            }]),
            glsl: Some(std::borrow::Cow::Owned(
                unbound_shaders::gles_pretranslate::encode_passthrough_glsl(&bad_fs_stage),
            )),
            ..Default::default()
        })
    };

    let dedup_hits_before = unsafe {
        device
            .as_hal::<Gles>()
            .map_or(0, |hal| hal.batch_shader_dedup_hits())
    };
    let mut reqs: Vec<wgpu::GlesProgramPrecompile<'_>> = (0..colors.len())
        .map(|i| wgpu::GlesProgramPrecompile {
            layout: &layout,
            vertex: &vs_mods[i],
            vertex_entry: "vs",
            fragment: Some(&fs_mods[i]),
            fragment_entry: Some("fs"),
            label: Some("batch dedup prog"),
        })
        .collect();
    // Include one failing program sharing `vs_mods[0]` (must fail cleanly without double-deleting
    // the shared VS handle) and one duplicate request (must be skipped by `seen_keys`).
    reqs.push(wgpu::GlesProgramPrecompile {
        layout: &layout,
        vertex: &vs_mods[0],
        vertex_entry: "vs",
        fragment: Some(&bad_fs_mod),
        fragment_entry: Some("fs"),
        label: Some("batch dedup bad fs control"),
    });
    reqs.push(wgpu::GlesProgramPrecompile {
        layout: &layout,
        vertex: &vs_mods[0],
        vertex_entry: "vs",
        fragment: Some(&fs_mods[0]),
        fragment_entry: Some("fs"),
        label: Some("batch dedup prog dup"),
    });

    let compiled = device.precompile_gles_programs(&reqs);
    assert_eq!(
        compiled, 4,
        "must link the 4 valid programs while failing the bad-FS control cleanly"
    );
    let dedup_hits_after = unsafe {
        device
            .as_hal::<Gles>()
            .map_or(0, |hal| hal.batch_shader_dedup_hits())
    };
    assert_eq!(
        dedup_hits_after - dedup_hits_before,
        4,
        "shared vertex shader across 5 cold programs (4 valid + 1 bad-FS control) must compile once and be reused 4 times"
    );

    // Every precompiled program must still link/bind cleanly and render bit-exact pixels after
    // batch shaders are detached and deleted.
    let target = texture(
        &device,
        (4, 4, 1),
        1,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        &[],
    );
    let view = target.create_view(&Default::default());
    for (idx, (_, expected_px)) in colors.iter().enumerate() {
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(&format!("batch dedup pipe {idx}")),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &vs_mods[idx],
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &fs_mods[idx],
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(TARGET.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.draw(0..3, 0..1);
        }
        queue.submit([enc.finish()]);
        let pixels = read(&device, &queue, &target);
        assert_eq!(
            pixels[0], *expected_px,
            "precompiled program {idx} rendered wrong pixel after shared shader detach/delete"
        );
    }
}
