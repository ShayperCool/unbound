//! GPU tests verifying wgpu pre-pass skipping, Metal command-buffer and compute-encoder
//! coalescing, per-group bind-group dirty masks, and lock-free memory-init tracking.

use std::sync::mpsc;

fn new_gpu_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        crate::render::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .ok()?;
    crate::render::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
}

fn read_u32_buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    src: &wgpu::Buffer,
    count: usize,
) -> Vec<u32> {
    let byte_len = (count * size_of::<u32>()) as u64;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: byte_len,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.copy_buffer_to_buffer(src, 0, &staging, 0, byte_len);
    queue.submit([enc.finish()]);
    let slice = staging.slice(..);
    let (tx, rx) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().unwrap().unwrap();
    let mapped = slice.get_mapped_range().unwrap();
    let out: Vec<u32> = mapped
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect();
    drop(mapped);
    staging.unmap();
    out
}

fn read_rgba8_pixel(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture) -> [u8; 4] {
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("tex readback"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([enc.finish()]);
    let slice = staging.slice(..4);
    let (tx, rx) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().unwrap().unwrap();
    let mapped = slice.get_mapped_range().unwrap();
    let px = [mapped[0], mapped[1], mapped[2], mapped[3]];
    drop(mapped);
    staging.unmap();
    px
}

#[test]
fn coalesced_compute_passes_preserve_chained_buffer_hazards() {
    let _guard = crate::render::gpu_test_lock();
    let Some((device, queue)) = new_gpu_device() else {
        return;
    };

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("chain_compute"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            @group(0) @binding(0) var<storage, read_write> data: array<u32>;
            @compute @workgroup_size(1)
            fn add_one() {
                data[0] = data[0] + 1u;
            }
            @compute @workgroup_size(1)
            fn double_val() {
                data[0] = data[0] * 2u;
            }
            "#
            .into(),
        ),
    });

    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let add_pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("add_one"),
        layout: Some(&layout),
        module: &shader,
        entry_point: Some("add_one"),
        compilation_options: Default::default(),
        cache: None,
    });
    let dbl_pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("double_val"),
        layout: Some(&layout),
        module: &shader,
        entry_point: Some("double_val"),
        compilation_options: Default::default(),
        cache: None,
    });

    // Uninitialized buffer verifies zero-init + 12 consecutive coalesced compute passes:
    // (((((0 + 1) * 2) + 1) * 2) + 1) * 2 ...
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("chain_buf"),
        size: 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buf.as_entire_binding(),
        }],
    });

    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let mut expected = 0u32;
    for step in 0..12 {
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("coalesced_dispatch"),
            timestamp_writes: None,
        });
        if step % 2 == 0 {
            pass.set_pipeline(&add_pipe);
            expected += 1;
        } else {
            pass.set_pipeline(&dbl_pipe);
            expected *= 2;
        }
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    queue.submit([enc.finish()]);

    let got = read_u32_buffer(&device, &queue, &buf, 1);
    assert_eq!(got[0], expected);
}

#[test]
fn discarded_attachment_triggers_zero_init_fixup_before_sampling() {
    let _guard = crate::render::gpu_test_lock();
    let Some((device, queue)) = new_gpu_device() else {
        return;
    };

    let tex_desc = wgpu::TextureDescriptor {
        label: Some("discarded_rt"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    };
    let discarded_tex = device.create_texture(&tex_desc);
    let output_tex = device.create_texture(&tex_desc);
    let discarded_view = discarded_tex.create_view(&Default::default());
    let output_view = output_tex.create_view(&Default::default());

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sample_tex"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            @group(0) @binding(0) var src_tex: texture_2d<f32>;
            @vertex fn vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
                var pos = array<vec2<f32>, 3>(
                    vec2<f32>(-1.0, -1.0),
                    vec2<f32>(3.0, -1.0),
                    vec2<f32>(-1.0, 3.0),
                );
                return vec4<f32>(pos[idx], 0.0, 1.0);
            }
            @fragment fn fs() -> @location(0) vec4<f32> {
                return textureLoad(src_tex, vec2<i32>(0, 0), 0);
            }
            "#
            .into(),
        ),
    });

    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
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
        multiview_mask: None,
        cache: None,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&discarded_view),
        }],
    });

    // First initialize `discarded_tex` to solid red (marks `fully_initialized = true`).
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &discarded_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &[255u8, 0, 0, 255].repeat(16),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16),
            rows_per_image: Some(4),
        },
        tex_desc.size,
    );

    // Same CommandEncoder: pass 1 clears to green with StoreOp::Discard, pass 2 samples it.
    // WebGPU requires a zero-init fixup before pass 2 reads the discarded surface.
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let _p1 = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("discard_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &discarded_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::GREEN),
                    store: wgpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }
    {
        let mut p2 = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sample_after_discard"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &output_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        p2.set_pipeline(&pipe);
        p2.set_bind_group(0, &bg, &[]);
        p2.draw(0..3, 0..1);
    }
    queue.submit([enc.finish()]);
    assert_eq!(
        read_rgba8_pixel(&device, &queue, &output_tex),
        [0, 0, 0, 0],
        "sampling a discarded surface in the same encoder must observe zeroed memory"
    );

    // Cross-submission check: discard in submission A, sample in submission B.
    // Verifies `Texture::fully_initialized` atomic flag resets to false on discard.
    let mut enc_a = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let _p = enc_a.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("discard_sub_a"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &discarded_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }
    queue.submit([enc_a.finish()]);

    let mut enc_b = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut p = enc_b.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sample_sub_b"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &output_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        p.set_pipeline(&pipe);
        p.set_bind_group(0, &bg, &[]);
        p.draw(0..3, 0..1);
    }
    queue.submit([enc_b.finish()]);
    assert_eq!(
        read_rgba8_pixel(&device, &queue, &output_tex),
        [0, 0, 0, 0],
        "sampling a discarded surface in a later submission must observe zeroed memory"
    );
}

#[test]
fn rebinding_group0_dynamic_offset_preserves_higher_bind_groups() {
    let _guard = crate::render::gpu_test_lock();
    let Some((device, queue)) = new_gpu_device() else {
        return;
    };

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("dyn_offset_multi_group"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            struct Scale { v: vec4<f32> };
            @group(0) @binding(0) var<uniform> u_scale: Scale;
            @group(1) @binding(0) var<uniform> u_bias: Scale;
            @group(2) @binding(0) var u_tex: texture_2d<f32>;

            @vertex fn vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
                var pos = array<vec2<f32>, 3>(
                    vec2<f32>(-1.0, -1.0),
                    vec2<f32>(3.0, -1.0),
                    vec2<f32>(-1.0, 3.0),
                );
                return vec4<f32>(pos[idx], 0.0, 1.0);
            }
            @fragment fn fs() -> @location(0) vec4<f32> {
                let t = textureLoad(u_tex, vec2<i32>(0, 0), 0);
                return t * u_scale.v + u_bias.v;
            }
            "#
            .into(),
        ),
    });

    let bgl0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: wgpu::BufferSize::new(16),
            },
            count: None,
        }],
    });
    let bgl1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(16),
            },
            count: None,
        }],
    });
    let bgl2 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&bgl0), Some(&bgl1), Some(&bgl2)],
        immediate_size: 0,
    });
    let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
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
        multiview_mask: None,
        cache: None,
    });

    let align = device.limits().min_uniform_buffer_offset_alignment.max(256) as usize;
    let mut dyn_bytes = vec![0u8; align * 2];
    let first_scale: [f32; 4] = [0.5, 0.0, 0.0, 1.0];
    let second_scale: [f32; 4] = [0.0, 0.5, 0.0, 1.0];
    for (i, v) in first_scale.iter().enumerate() {
        dyn_bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    for (i, v) in second_scale.iter().enumerate() {
        dyn_bytes[align + i * 4..align + (i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    let dyn_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: dyn_bytes.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&dyn_buf, 0, &dyn_bytes);

    let mut bias_bytes = [0u8; 16];
    let bias: [f32; 4] = [0.0, 0.0, 0.25, 0.0];
    for (i, v) in bias.iter().enumerate() {
        bias_bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    let bias_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&bias_buf, 0, &bias_bytes);

    let tex_desc = wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    };
    let src_tex = device.create_texture(&tex_desc);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &src_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &[255u8, 255, 255, 255].repeat(4),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: Some(2),
        },
        tex_desc.size,
    );
    let out_tex = device.create_texture(&tex_desc);

    let bg0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &bgl0,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &dyn_buf,
                offset: 0,
                size: wgpu::BufferSize::new(16),
            }),
        }],
    });
    let bg1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &bgl1,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: bias_buf.as_entire_binding(),
        }],
    });
    let src_view = src_tex.create_view(&Default::default());
    let bg2 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &bgl2,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&src_view),
        }],
    });

    let out_view = out_tex.create_view(&Default::default());
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("multi_draw"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &out_view,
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
        rp.set_pipeline(&pipe);
        rp.set_bind_group(0, &bg0, &[0]);
        rp.set_bind_group(1, &bg1, &[]);
        rp.set_bind_group(2, &bg2, &[]);
        // Draw 1: scale=(0.5,0,0,1), bias=(0,0,0.25,0), tex=(1,1,1,1) -> (0.5, 0, 0.25, 1)
        rp.draw(0..3, 0..1);
        // Rebind ONLY group 0 with new dynamic offset; groups 1 and 2 must remain intact.
        rp.set_bind_group(0, &bg0, &[align as u32]);
        // Draw 2: scale=(0,0.5,0,1), bias=(0,0,0.25,0), tex=(1,1,1,1) -> (0, 0.5, 0.25, 1)
        rp.draw(0..3, 0..1);
    }
    queue.submit([enc.finish()]);

    let px = read_rgba8_pixel(&device, &queue, &out_tex);
    assert!(px[0] <= 1, "expected R~0, got {px:?}");
    assert!((126..=129).contains(&px[1]), "expected G~128, got {px:?}");
    assert!(
        (62..=66).contains(&px[2]),
        "expected B~64 from preserved group 1, got {px:?}"
    );
    assert_eq!(
        px[3], 255,
        "expected A=255 from preserved group 2, got {px:?}"
    );
}

#[test]
fn indirect_draw_and_neighboring_passes_preserve_ordering() {
    let _guard = crate::render::gpu_test_lock();
    let Some((device, queue)) = new_gpu_device() else {
        return;
    };

    let tex_desc = wgpu::TextureDescriptor {
        label: Some("indirect_rt"),
        size: wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    };
    let out_tex = device.create_texture(&tex_desc);
    let out_view = out_tex.create_view(&Default::default());

    // Compute shader fills indirect draw args: vertex_count=3, instance_count=1, first_vertex=0, first_instance=0.
    let cs = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("fill_indirect"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            @group(0) @binding(0) var<storage, read_write> args: array<u32, 4>;
            @compute @workgroup_size(1)
            fn main() {
                args[0] = 3u;
                args[1] = 1u;
                args[2] = 0u;
                args[3] = 0u;
            }
            "#
            .into(),
        ),
    });
    let cs_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let cs_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&cs_bgl)],
        immediate_size: 0,
    });
    let cs_pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: Some(&cs_layout),
        module: &cs,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let rs = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("indirect_render"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            @vertex fn vs(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
                var pos = array<vec2<f32>, 3>(
                    vec2<f32>(-1.0, -1.0),
                    vec2<f32>(3.0, -1.0),
                    vec2<f32>(-1.0, 3.0),
                );
                return vec4<f32>(pos[idx], 0.0, 1.0);
            }
            @fragment fn fs() -> @location(0) vec4<f32> {
                return vec4<f32>(0.0, 1.0, 0.0, 1.0);
            }
            "#
            .into(),
        ),
    });
    let r_pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &rs,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &rs,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });

    let indirect_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("indirect_args"),
        size: 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::INDIRECT,
        mapped_at_creation: false,
    });
    let cs_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &cs_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: indirect_buf.as_entire_binding(),
        }],
    });

    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut cp = enc.begin_compute_pass(&Default::default());
        cp.set_pipeline(&cs_pipe);
        cp.set_bind_group(0, &cs_bg, &[]);
        cp.dispatch_workgroups(1, 1, 1);
    }
    {
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("indirect_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &out_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::RED),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rp.set_pipeline(&r_pipe);
        rp.draw_indirect(&indirect_buf, 0);
    }
    queue.submit([enc.finish()]);
    assert_eq!(
        read_rgba8_pixel(&device, &queue, &out_tex),
        [0, 255, 0, 255],
        "indirect draw following a coalesced compute pass must draw green"
    );
}
