use super::tests::test_renderer;
use super::*;

#[test]
fn draw_color_uniform_deduplicates_identical_tints_and_separates_distinct_tints() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    renderer.reset_pending_batch();
    let w1 = renderer.push_draw_color_uniform([1.0, 1.0, 1.0, 1.0]);
    let w2 = renderer.push_draw_color_uniform([1.0, 1.0, 1.0, 1.0]);
    assert_eq!(w1, w2);

    let a1 = renderer.push_draw_color_uniform([0.5, 0.25, 0.75, 1.0]);
    let a2 = renderer.push_draw_color_uniform([0.5, 0.25, 0.75, 1.0]);
    let b = renderer.push_draw_color_uniform([0.1, 0.2, 0.3, 0.4]);
    assert_eq!(a1, a2);
    assert_ne!(w1, a1);
    assert_ne!(a1, b);
    assert_eq!(renderer.batch.uniforms.len(), 3);
    assert_eq!(renderer.batch.uniforms[0].color, [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(renderer.batch.uniforms[1].color, [0.5, 0.25, 0.75, 1.0]);
    assert_eq!(renderer.batch.uniforms[2].color, [0.1, 0.2, 0.3, 0.4]);

    renderer.reset_pending_batch();
    assert!(renderer.batch.uniforms.is_empty());
    assert!(renderer.batch.white_draw_uniform.is_none());
    assert!(renderer.batch.draw_color_uniforms.is_empty());
}

#[test]
fn staging_ring_rounded_size_class_guard_and_unused_return() {
    let Some((renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let mb = 1024 * 1024u64;
    assert_eq!(
        staging::rounded_buffer_size(100, 256 * 1024, 256 * mb),
        256 * 1024
    );
    assert_eq!(
        staging::rounded_buffer_size(512 * 1024, 256 * 1024, 256 * mb),
        512 * 1024
    );
    // Above 1 MiB, uses 1 MiB steps + ~6.25% headroom rather than doubling to 32 MiB.
    assert_eq!(
        staging::rounded_buffer_size(21 * mb, 256 * 1024, 256 * mb),
        23 * mb
    );

    let mut ring = staging::StagingRing::default();
    // Acquire a 4 MiB chunk and return it unused; verify it returns directly to the free pool.
    let big = ring
        .acquire(&renderer.gpu.device, 4 * mb, 1)
        .expect("acquire 4 MiB chunk");
    let (buf, size, last_used) = big.into_parts();
    assert!(size >= 4 * mb && size < 8 * mb);
    ring.return_mapped_unused(staging::AcquiredChunk::from_parts(buf, size, last_used));
    let allocs_after_big = ring.allocations();

    // A small 16 KiB upload must NOT steal the 4 MiB chunk (4x size-class guard).
    let small = ring
        .acquire(&renderer.gpu.device, 16 * 1024, 2)
        .expect("acquire small chunk");
    assert!(
        small.buffer.size() <= 1024 * 1024,
        "small acquire stole oversized chunk of {} bytes",
        small.buffer.size()
    );
    assert_eq!(ring.allocations(), allocs_after_big + 1);
    ring.return_mapped_unused(small);

    // Next 4 MiB acquire reuses the returned 4 MiB chunk with zero new allocations.
    let big2 = ring
        .acquire(&renderer.gpu.device, 4 * mb, 3)
        .expect("reuse 4 MiB chunk");
    assert_eq!(ring.allocations(), allocs_after_big + 1);
    ring.return_mapped_unused(big2);
}

#[test]
fn mapped_uniform_streaming_rollover_readback_and_idle_shrink() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let program = unbound_shaders::Compiled {
        vertex: String::new(),
        fragment: String::new(),
        vertex_entry: String::new(),
        fragment_entry: String::new(),
        instanced_properties: Vec::new(),
        mesh_instance_stride: None,
        mesh_instance_uniform_scaling: false,
        mesh_instance_max_count: None,
        uniform_size: 256,
        uniform_bindings: vec![unbound_shaders::UniformBinding {
            offset: 0,
            size: 256,
        }],
        uniforms: vec![unbound_shaders::Uniform {
            name: "_Val".into(),
            offset: 0,
            rows: 4,
            columns: 1,
            count: 1,
            stride: 0,
            scalar: unbound_shaders::Scalar::Float,
            unread: false,
        }],
        textures: Vec::new(),
        texture_dims: Vec::new(),
        main_texture: false,
        keywords: Vec::new(),
        texture_slots: Vec::new(),
        texture_aliases: Vec::new(),
        buffers: Vec::new(),
        storage_textures: Vec::new(),
        blocks: Vec::new(),
        extra_vertex_inputs: false,
        vertex_inputs: false,
        framebuffer_fetch: 0,
        native_stages: None,
        native_fragment_outputs: 0,
        native_fragment_output_kinds: Vec::new(),
        fragment_without_depth: None,
        gles_pretranslated: None,
    };
    let pid = renderer
        .shaders
        .compiled
        .register_compiled_for_test(&renderer.gpu.device, program);
    let material = owned::Material::default();
    let lab = crate::shaderlab::ShaderLab::default();
    let block = renderer
        .shaders
        .compiled
        .material_block(pid, &material, &lab, false);
    let globals = Vec::new();
    let globals_index = owned::NameIndex::default();
    let size = |_: PropName| None;
    let cb = |_: PropName| None;
    let ident = [
        1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];

    // Force rollover across >256 KiB staging chunk: 1200 draws * 256 B = 307,200 B.
    renderer.shaders.compiled.begin_frame();
    let mut expected_samples = Vec::new();
    for i in 0..1200u32 {
        let ov = vec![(
            PropName::from("_Val"),
            owned::PropertyValue::Vector([i as f32, (i * 2) as f32, 3.5, 4.25]),
        )];
        let values = compiled::DrawValues {
            gizmo_draw: false,
            default_rendering_layer: 1,
            color: [1.0; 4],
            sprite_color: [1.0; 4],
            model: &ident,
            view: &ident,
            proj: &ident,
            gpu_proj: &ident,
            flipped: false,
            reversed_z: true,
            camera_view: &ident,
            camera_proj: &ident,
            camera_clip_planes: None,
            screen: [64.0, 64.0],
            time: 1.0,
            linear: false,
            material: &material,
            overrides: &ov,
            hidden: None,
            lab: &lab,
            globals: &globals,
            globals_index: &globals_index,
            globals_revision: 1,
            textures_generation: 1,
            main_texture_handle: 0,
            texture_size: &size,
            constant_buffer: &cb,
            instance: None,
            instance_empty: false,
            element: None,
        };
        renderer.shaders.compiled.ensure_mapped_chunk(pid, |bytes| {
            renderer
                .batch
                .staging_ring
                .acquire(&renderer.gpu.device, bytes, 1)
                .map(|c| c.into_parts())
        });
        let (offs, _, _) = renderer.shaders.compiled.push_with_hints(
            pid,
            &values,
            Some(&block),
            1,
            false,
            false,
            None,
            None,
        );
        if i == 0 || i == 1023 || i == 1024 || i == 1199 {
            expected_samples.push((
                offs.offsets[0] as u64,
                [i as f32, (i * 2) as f32, 3.5, 4.25],
            ));
        }
    }
    let draws_buf = renderer.gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test draws"),
        size: 256,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let uniform_buf = renderer
        .shaders
        .compiled
        .prepare_buffers_and_groups(&renderer.gpu.device, &draws_buf, 1, 256)
        .expect("uniform buffer created")
        .clone();
    let upload = renderer.shaders.compiled.take_mapped_upload();
    assert!(
        upload.chunks.len() >= 2,
        "expected multi-chunk rollover, got {} chunk(s)",
        upload.chunks.len()
    );
    assert!(!upload.has_fallback);
    assert!(renderer.shaders.compiled.data_bytes().is_empty());
    let readback = renderer.gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test uniform readback"),
        size: uniform_buf.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = renderer
        .gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    for c in &upload.chunks {
        encoder.copy_buffer_to_buffer(&c.buffer, 0, &uniform_buf, c.dst_offset, c.written);
        encoder.copy_buffer_to_buffer(&c.buffer, 0, &readback, c.dst_offset, c.written);
    }
    renderer.gpu.queue.submit([encoder.finish()]);
    for c in upload.chunks {
        renderer
            .batch
            .staging_ring
            .recycle(staging::AcquiredChunk::from_parts(
                c.buffer,
                c.size,
                c.last_used_frame,
            ));
    }
    for (buf, sz, last) in upload.unused_mapped {
        renderer
            .batch
            .staging_ring
            .return_mapped_unused(staging::AcquiredChunk::from_parts(buf, sz, last));
    }

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = renderer
        .gpu
        .device
        .poll(wgpu::PollType::wait_indefinitely());
    rx.recv().unwrap().unwrap();
    let view = slice.get_mapped_range().unwrap();
    for (off, want) in expected_samples {
        let got: [f32; 4] = *bytemuck::from_bytes(&view[off as usize..off as usize + 16]);
        assert_eq!(got, want, "uniform readback mismatch at offset {off}");
    }
    drop(view);
    readback.unmap();

    // Inflate buffer > 4 MiB, then run 65 tiny batches and verify idle shrink triggers.
    renderer.shaders.compiled.begin_frame();
    let big_draws = 18_000u32; // ~4.6 MiB
    for i in 0..big_draws {
        let ov = vec![(
            PropName::from("_Val"),
            owned::PropertyValue::Vector([i as f32, 0.0, 0.0, 1.0]),
        )];
        let values = compiled::DrawValues {
            gizmo_draw: false,
            default_rendering_layer: 1,
            color: [1.0; 4],
            sprite_color: [1.0; 4],
            model: &ident,
            view: &ident,
            proj: &ident,
            gpu_proj: &ident,
            flipped: false,
            reversed_z: true,
            camera_view: &ident,
            camera_proj: &ident,
            camera_clip_planes: None,
            screen: [64.0, 64.0],
            time: 1.0,
            linear: false,
            material: &material,
            overrides: &ov,
            hidden: None,
            lab: &lab,
            globals: &globals,
            globals_index: &globals_index,
            globals_revision: 1,
            textures_generation: 1,
            main_texture_handle: 0,
            texture_size: &size,
            constant_buffer: &cb,
            instance: None,
            instance_empty: false,
            element: None,
        };
        renderer.shaders.compiled.push_with_hints(
            pid,
            &values,
            Some(&block),
            1,
            false,
            false,
            None,
            None,
        );
    }
    let peak_size = renderer
        .shaders
        .compiled
        .prepare_buffers_and_groups(&renderer.gpu.device, &draws_buf, 1, 256)
        .expect("big uniform buffer")
        .size();
    assert!(peak_size >= 4 * 1024 * 1024);

    let mut shrunk_size = peak_size;
    for batch in 0..65u64 {
        renderer.shaders.compiled.begin_frame();
        let values = compiled::DrawValues {
            gizmo_draw: false,
            default_rendering_layer: 1,
            color: [1.0; 4],
            sprite_color: [1.0; 4],
            model: &ident,
            view: &ident,
            proj: &ident,
            gpu_proj: &ident,
            flipped: false,
            reversed_z: true,
            camera_view: &ident,
            camera_proj: &ident,
            camera_clip_planes: None,
            screen: [64.0, 64.0],
            time: batch as f32,
            linear: false,
            material: &material,
            overrides: &[],
            hidden: None,
            lab: &lab,
            globals: &globals,
            globals_index: &globals_index,
            globals_revision: 1,
            textures_generation: 1,
            main_texture_handle: 0,
            texture_size: &size,
            constant_buffer: &cb,
            instance: None,
            instance_empty: false,
            element: None,
        };
        renderer.shaders.compiled.push_with_hints(
            pid,
            &values,
            Some(&block),
            1,
            false,
            false,
            None,
            None,
        );
        shrunk_size = renderer
            .shaders
            .compiled
            .prepare_buffers_and_groups(&renderer.gpu.device, &draws_buf, 1, 256)
            .expect("shrunk uniform buffer")
            .size();
    }
    assert!(
        shrunk_size < peak_size / 2,
        "expected idle shrink from {peak_size}, got {shrunk_size}"
    );
}

#[test]
fn pass_item_pool_reuses_and_caps_across_frames() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    // Seed one allocated Vec<PassItem> and verify open_pass pops it and encode() recycles it
    // back into pass_item_pool across multiple frames without losing capacity.
    renderer
        .batch
        .pass_item_pool
        .push_back(Vec::with_capacity(32));
    for _ in 0..3 {
        let mut b = CommandBatch::new();
        b.push(Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 0,
            fixed_game_view: false,
        });
        b.push(Command::Clear {
            flags: 3,
            color: [0.1, 0.2, 0.3, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        b.push(Command::EndFrame);
        renderer.execute(b);
        assert_eq!(renderer.batch.pass_item_pool.len(), 1);
        assert!(
            renderer.batch.pass_item_pool[0].capacity() >= 32,
            "expected pooled Vec<PassItem> capacity to survive frame reuse"
        );
        assert!(renderer.batch.passes_scratch.is_empty());
    }
    assert!(renderer.batch.pass_item_pool.len() <= MAX_POOLED_PASS_ITEMS);
}

#[test]
fn fast_texture_bind_group_overrides_and_invalidation() {
    let ov_a = vec![
        (PropName::from("_Float"), owned::PropertyValue::Float(1.0)),
        (
            PropName::from("_Lightmap"),
            owned::PropertyValue::Texture {
                handle: 101,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ),
    ];
    let ov_b = vec![
        (PropName::from("_Float"), owned::PropertyValue::Float(2.0)),
        (
            PropName::from("_Lightmap"),
            owned::PropertyValue::Texture {
                handle: 101,
                st: [2.0, 2.0, 0.0, 0.0],
            },
        ),
    ];
    let ov_c = vec![(
        PropName::from("_Lightmap"),
        owned::PropertyValue::Texture {
            handle: 202,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    )];
    assert_eq!(texture_overrides_hash(&[], false, 0), 0);
    assert_eq!(
        texture_overrides_hash(&ov_a, true, 0),
        texture_overrides_hash(&ov_b, true, 0),
        "non-texture overrides and st must not split texture bind group hash"
    );
    assert_ne!(
        texture_overrides_hash(&ov_a, true, 0),
        texture_overrides_hash(&ov_c, true, 0)
    );
    assert_ne!(
        texture_overrides_hash(&ov_a, true, 0),
        texture_overrides_hash(&ov_a, true, 55)
    );
    let expected = [(PropName::from("_Lightmap"), 101u64)];
    assert!(texture_overrides_match(&ov_a, true, &expected));
    assert!(texture_overrides_match(&ov_b, true, &expected));
    assert!(!texture_overrides_match(&ov_c, true, &expected));
    assert!(!texture_overrides_match(&[], false, &expected));
    assert!(texture_overrides_match(&[], false, &[]));
}

#[test]
fn transient_gpu_caches_evict_idle_and_preserve_bound_grabs() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let dummy_tex = |label: &'static str| {
        renderer
            .gpu
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
    };
    renderer
        .targets
        .feedback_copies
        .insert(9001, (dummy_tex("fb"), wgpu::MetalPackedFormat::None, 1));
    let repack = dummy_tex("repack");
    let repack_view = repack.create_view(&wgpu::TextureViewDescriptor::default());
    renderer.targets.repack_textures.push((
        RepackTexture {
            texture: repack,
            native_packed: wgpu::MetalPackedFormat::None,
            target: repack_view,
            alternate: None,
        },
        1,
    ));
    let grab_idle = 9002u64;
    let grab_bound = 9003u64;
    for h in [grab_idle, grab_bound] {
        renderer.apply(Upload::UploadTexture(
            h,
            owned::Texture {
                width: 4,
                height: 4,
                format: 0,
                mip_count: 1,
                data: vec![0u8; 4 * 4 * 4],
                filter_mode: 1,
                wrap_u: 1,
                wrap_v: 1,
                wrap_w: 0,
                aniso_level: 0,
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
            },
        ));
        renderer.targets.grab_last_frame.insert(h, 1);
    }
    Arc::make_mut(&mut renderer.shader_state.globals).push((
        PropName::from("_BoundGrab"),
        owned::PropertyValue::Texture {
            handle: grab_bound,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    ));
    // Advance to frame 180 (multiple of 60, past both TRANSIENT_GPU_CACHE_IDLE_FRAMES and GRAB_TEXTURE_IDLE_FRAMES).
    renderer.frame.frame_number = 179;
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::EndFrame,
        ]
        .into(),
    );
    assert!(renderer.targets.feedback_copies.is_empty());
    assert!(renderer.targets.repack_textures.is_empty());
    assert!(
        !renderer.resources.textures.contains_key(&grab_idle),
        "idle unbound grab texture must be evicted"
    );
    assert!(
        renderer.resources.textures.contains_key(&grab_bound),
        "grab texture still bound in globals must be preserved"
    );
}

#[test]
fn set_target_marks_pending_handles_across_multiple_switches_in_one_batch() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let rt_a = 9101u64;
    let rt_b = 9102u64;
    for h in [rt_a, rt_b] {
        renderer.apply(Upload::UploadTexture(
            h,
            owned::Texture {
                width: 8,
                height: 8,
                format: 0,
                mip_count: 1,
                data: Vec::new(),
                filter_mode: 1,
                wrap_u: 1,
                wrap_v: 1,
                wrap_w: 0,
                aniso_level: 0,
                render_target: true,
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
            },
        ));
    }
    // Switch from rt_a -> Clear -> rt_b within a single deferred batch (no EndFrame) and verify
    // both targets are recorded in `pending_texture_handles` so neither can be released early.
    let mut b = CommandBatch::new();
    b.push(Command::BeginFrame {
        screen_width: 16,
        screen_height: 16,
        color_space: 0,
        fixed_game_view: false,
    });
    let extra = commands::ArenaRange::EMPTY;
    b.push(Command::SetTarget {
        color: rt_a,
        depth: 0,
        mip: 0,
        slice: 0,
        extra,
    });
    b.push(Command::Clear {
        flags: 1,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b.push(Command::SetTarget {
        color: rt_b,
        depth: 0,
        mip: 0,
        slice: 0,
        extra,
    });
    renderer.execute(b);
    assert!(
        renderer.batch.pending_texture_handles.contains(&rt_a),
        "first SetTarget handle must be marked pending"
    );
    assert!(
        renderer.batch.pending_texture_handles.contains(&rt_b),
        "second SetTarget handle in the same batch must be marked pending"
    );
}

#[test]
fn vulkan_renderer_end_to_end_records_gpu_frame_time_and_populates_pipeline_cache() {
    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let info = adapter.get_info();
    let wanted = wgpu::Features::PIPELINE_CACHE
        | wgpu::Features::TIMESTAMP_QUERY
        | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    if !adapter.features().contains(wanted) {
        return;
    }
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("vulkan-e2e-timing-cache-test"),
            required_features: wanted,
            required_limits: adapter.limits(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        }))
    else {
        return;
    };

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let tmp_dir = TempDirGuard(
        std::env::temp_dir().join(format!("unbound-vk-e2e-test-{}", std::process::id())),
    );
    let _ = std::fs::remove_dir_all(&tmp_dir.0);
    let cache_path = tmp_dir.0.join("vk-e2e.bin");
    let pipeline_cache = Some(crate::vulkan_pipeline_cache::VulkanPipelineCache::open_at(
        &device,
        &info,
        cache_path.clone(),
    ));
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[]));
    let compiled =
        compiled::CompiledPrograms::new(None).with_pipeline_cache(pipeline_cache.clone());
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device.clone(),
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        true,
        pipeline_cache.clone(),
    );
    let ring = renderer
        .vulkan_timing_ring()
        .expect("Vulkan renderer should expose non-blocking GPU timing ring");

    // Run 3 frames with a viewport clear (which compiles the viewport clear pipeline through
    // `Pipelines::clear` using the shared `VulkanPipelineCache` and executes timed GPU work).
    for _ in 0..3 {
        let mut b = CommandBatch::new();
        b.push(Command::BeginFrame {
            screen_width: 64,
            screen_height: 64,
            color_space: 0,
            fixed_game_view: false,
        });
        b.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        b.push(Command::Viewport([0.0, 0.0, 0.5, 0.5]));
        b.push(Command::Clear {
            flags: 1,
            color: [0.2, 0.4, 0.6, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        b.push(Command::EndFrame);
        renderer.execute(b);
    }

    // Non-blocking poll loop until all 3 frames complete on the GPU.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while (1..=3).any(|id| ring.gpu_frame_time_ns(id) == 0) && std::time::Instant::now() < deadline
    {
        let _ = device.poll(wgpu::PollType::Poll);
        if let Some(timing) = renderer.gpu.vulkan_timing.as_mut() {
            timing.poll_completed();
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    for id in 1..=3 {
        assert!(
            ring.gpu_frame_time_ns(id) > 0,
            "Vulkan renderer frame {id} should report > 0 ns GPU time"
        );
    }

    let cache = pipeline_cache.unwrap();
    assert!(
        cache.stats().pipelines_created > 0,
        "viewport clear should compile at least one pipeline through VulkanPipelineCache"
    );
    drop(renderer);
    assert!(
        cache_path.exists(),
        "UnityRenderer::drop should persist VulkanPipelineCache to disk"
    );
}

#[test]
fn srp_cache_per_material_persists_across_interleaved_draws_and_same_format_targets() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir =
        std::env::temp_dir().join(format!("unbound-srp-cache-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    struct DirGuard(std::path::PathBuf);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = DirGuard(tmp_dir.clone());
    std::fs::write(
        tmp_dir.join("SrpCacheTest.shader"),
        r#"
Shader "Tests/SrpCacheSolid" {
Properties { _Color ("Color", Color) = (1,1,1,1) }
SubShader {
    Pass {
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4 _Color;
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
        float4 frag(v2f i) : SV_Target { return _Color; }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );
    // Upload a simple triangle mesh and two materials using the test shader,
    // plus two identical-format offscreen render targets (simulating multi-slice passes).
    let mesh_h = 9101u64;
    let mat_a = 9201u64;
    let mat_b = 9202u64;
    let rt_1 = 9301u64;
    let rt_2 = 9302u64;

    let v3 = |x, y, z| crate::protocol::Vector3 { x, y, z };
    renderer.apply(Upload::UploadMesh(
        mesh_h,
        owned::Mesh {
            positions: vec![v3(0.0, 0.0, 0.0), v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0)],
            normals: vec![v3(0.0, 0.0, 1.0); 3],
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: Default::default(),
            indices: vec![0, 1, 2],
            submeshes: vec![crate::protocol::SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    for mat_h in [mat_a, mat_b] {
        renderer.apply(Upload::UpdateMaterial(
            mat_h,
            owned::Material {
                shader: "Tests/SrpCacheSolid".into(),
                ..Default::default()
            },
        ));
    }
    for rt_h in [rt_1, rt_2] {
        renderer.apply(Upload::UploadTexture(
            rt_h,
            owned::Texture {
                width: 32,
                height: 32,
                format: 0,
                mip_count: 1,
                data: Vec::new(),
                filter_mode: 1,
                wrap_u: 1,
                wrap_v: 1,
                wrap_w: 1,
                aniso_level: 1,
                render_target: true,
                random_write: false,
                auto_generate_mips: false,
                defer_mips: false,
                retain_resolve: false,
                bind_ms: false,
                depth_compare: None,
                samples: 1,
                depth_bits: 24,
                layers: 1,
                dimension: 2,
                logical: None,
                screen_order: false,
                blue_first: false,
                packed: 0,
            },
        ));
    }
    let mut setup = CommandBatch::new();
    setup.push(Command::BeginFrame {
        screen_width: 32,
        screen_height: 32,
        color_space: 0,
        fixed_game_view: false,
    });
    setup.push(Command::SrpBatching(true));
    setup.push(Command::SetTarget {
        color: rt_1,
        depth: rt_1,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    setup.push(Command::Viewport([0.0, 0.0, 1.0, 1.0]));
    setup.push(Command::Clear {
        flags: 3,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    // Interleave mat_a, mat_b, mat_a on rt_1, then switch to same-format rt_2 and draw mat_a again.
    let make_draw = |mat_h: u64| {
        Command::Draw(commands::Draw {
            mesh: mesh_h,
            submesh: 0,
            material: mat_h,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
        })
    };
    setup.push(make_draw(mat_a));
    setup.push(make_draw(mat_b));
    setup.push(make_draw(mat_a));
    setup.push(Command::SetTarget {
        color: rt_2,
        depth: rt_2,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    setup.push(Command::Viewport([0.0, 0.0, 1.0, 1.0]));
    setup.push(make_draw(mat_a));
    setup.push(Command::EndFrame);
    renderer.execute(setup);

    // Both materials must retain populated per-material SRP cache entries without evicting each other,
    // and mat_a's entry must have `any_render_target == false` so switching rt_1 -> rt_2 reuses it.
    let cache_a = renderer
        .resources
        .materials
        .get(&mat_a)
        .and_then(|m| m.srp_cache.first())
        .expect("mat_a should retain its per-material SRP cache entry after mat_b drew");
    let cache_b = renderer
        .resources
        .materials
        .get(&mat_b)
        .and_then(|m| m.srp_cache.first())
        .expect("mat_b should retain its own per-material SRP cache entry");
    assert!(!cache_a.any_render_target);
    assert!(!cache_b.any_render_target);
    assert_eq!(cache_a.target_format_id, cache_b.target_format_id);
    // Control: PassTags interning assigns stable IDs for repeated tag sets.
    let mut tags_batch = CommandBatch::new();
    let shd_tags = tags_batch.push_names([PropName::from("ShadowCaster")]);
    tags_batch.push(Command::PassTags(shd_tags));
    renderer.execute(tags_batch);
    let id_shd_1 = renderer.shader_state.pass_tags_id;
    let mut tags_batch2 = CommandBatch::new();
    let fwd_tags2 = tags_batch2.push_names([PropName::from("UniversalForward")]);
    tags_batch2.push(Command::PassTags(fwd_tags2));
    renderer.execute(tags_batch2);
    let id_fwd = renderer.shader_state.pass_tags_id;
    assert_ne!(id_shd_1, id_fwd);
    let mut tags_batch3 = CommandBatch::new();
    let shd_tags3 = tags_batch3.push_names([PropName::from("ShadowCaster")]);
    tags_batch3.push(Command::PassTags(shd_tags3));
    renderer.execute(tags_batch3);
    assert_eq!(renderer.shader_state.pass_tags_id, id_shd_1);
}

#[test]
fn srp_cache_invalidates_rt_and_ignores_stale_fast_texture_and_buffer_metadata() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound-srp-cache-rt-buf-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    struct DirGuard(std::path::PathBuf);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = DirGuard(tmp_dir.clone());
    std::fs::write(
        tmp_dir.join("SrpCacheGlobalTex.shader"),
        r#"
Shader "Tests/SrpCacheGlobalTex" {
Properties { _Color ("Color", Color) = (1,1,1,1) }
SubShader {
    Pass {
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        Texture2D _TestGlobalTex;
        SamplerState sampler_TestGlobalTex;
        float4 _Color;
        struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
        struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.uv = v.uv; return o; }
        float4 frag(v2f i) : SV_Target { return _TestGlobalTex.Sample(sampler_TestGlobalTex, i.uv) * _Color; }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("SrpCacheBuf.shader"),
        r#"
Shader "Tests/SrpCacheBuf" {
Properties { _Color ("Color", Color) = (1,1,1,1) }
SubShader {
    Pass {
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        StructuredBuffer<float4> _TestBuf;
        float4 _Color;
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
        float4 frag(v2f i) : SV_Target { return _TestBuf[0] * _Color; }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let mesh_h = 9401u64;
    let mat_tex = 9501u64;
    let mat_buf_global = 9502u64;
    let mat_buf_local = 9503u64;
    let rt_1 = 9601u64;
    let rt_2 = 9602u64;
    let buf_1 = 9701u64;
    let buf_2 = 9702u64;

    let v3 = |x, y, z| crate::protocol::Vector3 { x, y, z };
    let v4 = |x, y| crate::protocol::Vector4 {
        x,
        y,
        z: 0.0,
        w: 0.0,
    };
    renderer.apply(Upload::UploadMesh(
        mesh_h,
        owned::Mesh {
            positions: vec![v3(0.0, 0.0, 0.0), v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0)],
            normals: vec![v3(0.0, 0.0, 1.0); 3],
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: [
                vec![v4(0.0, 0.0), v4(1.0, 0.0), v4(0.0, 1.0)],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            indices: vec![0, 1, 2],
            submeshes: vec![crate::protocol::SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_tex,
        owned::Material {
            shader: "Tests/SrpCacheGlobalTex".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_buf_global,
        owned::Material {
            shader: "Tests/SrpCacheBuf".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_buf_local,
        owned::Material {
            shader: "Tests/SrpCacheBuf".into(),
            properties: vec![("_TestBuf".into(), owned::PropertyValue::Buffer(buf_2))],
            ..Default::default()
        },
    ));
    for rt_h in [rt_1, rt_2] {
        renderer.apply(Upload::UploadTexture(
            rt_h,
            owned::Texture {
                width: 16,
                height: 16,
                format: 0,
                mip_count: 1,
                data: Vec::new(),
                filter_mode: 1,
                wrap_u: 1,
                wrap_v: 1,
                wrap_w: 1,
                aniso_level: 1,
                render_target: true,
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
            },
        ));
    }

    let make_draw = |mat_h: u64| {
        Command::Draw(commands::Draw {
            mesh: mesh_h,
            submesh: 0,
            material: mat_h,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
        })
    };

    // 1. Create buffers and draw mat_tex while _TestGlobalTex is unbound (handle 0).
    //    This seeds fast_texture_bgs with any_render_target = false.
    let mut b1 = CommandBatch::new();
    b1.push(Command::BeginFrame {
        screen_width: 16,
        screen_height: 16,
        color_space: 0,
        fixed_game_view: false,
    });
    b1.push(Command::SrpBatching(true));
    for buf_h in [buf_1, buf_2] {
        b1.push(Command::CreateBuffer {
            handle: buf_h,
            size: 16,
            usage: commands::buffer::STRUCTURED,
        });
        let data = b1.push_bytes(&[0u8; 16]);
        b1.push(Command::BufferData {
            handle: buf_h,
            offset: 0,
            data,
        });
    }
    b1.push(Command::SetTarget {
        color: rt_2,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b1.push(Command::Viewport([0.0, 0.0, 1.0, 1.0]));
    b1.push(make_draw(mat_tex));
    b1.push(Command::EndFrame);
    renderer.execute(b1);

    let c1 = renderer
        .resources
        .materials
        .get(&mat_tex)
        .and_then(|m| m.srp_cache.first())
        .expect("mat_tex should populate srp_cache on default texture");
    assert!(!c1.any_render_target);
    assert!(c1.can_cross_batch);

    // 2. Bind render target rt_1 to _TestGlobalTex and draw mat_tex again into rt_2.
    //    SrpMaterialCache must NOT inherit stale any_render_target=false from fast_texture_bgs.
    let mut b2 = CommandBatch::new();
    b2.push(Command::BeginFrame {
        screen_width: 16,
        screen_height: 16,
        color_space: 0,
        fixed_game_view: false,
    });
    b2.push(Command::SrpBatching(true));
    b2.push(Command::Global(
        PropName::from("_TestGlobalTex"),
        owned::PropertyValue::Texture {
            handle: rt_1,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    ));
    b2.push(Command::SetTarget {
        color: rt_2,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b2.push(Command::Viewport([0.0, 0.0, 1.0, 1.0]));
    b2.push(make_draw(mat_tex));
    b2.push(Command::EndFrame);
    renderer.execute(b2);

    let c2 = renderer
        .resources
        .materials
        .get(&mat_tex)
        .and_then(|m| m.srp_cache.first())
        .expect("mat_tex should update srp_cache when sampling rt_1");
    assert!(
        c2.any_render_target,
        "sampling a render target must mark srp_cache.any_render_target = true"
    );
    let gen_before = c2.target_generation;

    // 3. Render into rt_1 (bumping target_generation), then redraw mat_tex into rt_2.
    //    The cache entry must miss on target_generation mismatch and refresh its target_generation.
    let mut b3 = CommandBatch::new();
    b3.push(Command::BeginFrame {
        screen_width: 16,
        screen_height: 16,
        color_space: 0,
        fixed_game_view: false,
    });
    b3.push(Command::SrpBatching(true));
    b3.push(Command::SetTarget {
        color: rt_1,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b3.push(Command::Clear {
        flags: 1,
        color: [0.2, 0.4, 0.6, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b3.push(Command::SetTarget {
        color: rt_2,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b3.push(Command::Viewport([0.0, 0.0, 1.0, 1.0]));
    b3.push(make_draw(mat_tex));
    b3.push(Command::EndFrame);
    renderer.execute(b3);

    let c3 = renderer
        .resources
        .materials
        .get(&mat_tex)
        .and_then(|m| m.srp_cache.first())
        .expect("mat_tex should retain srp_cache after rt_1 update");
    assert!(c3.any_render_target);
    assert!(
        c3.target_generation > gen_before,
        "target_generation must advance and invalidate/refresh the RT-sampling srp_cache entry"
    );

    // 4. Buffer metadata control: mat_buf_global seeds fast_buffer_bgs with [buf_1].
    //    mat_buf_local has its own material buffer property (buf_2) and must NOT inherit
    //    mat_buf_global's fast_buffer_bgs entry or set can_cross_batch = true.
    let mut b4 = CommandBatch::new();
    b4.push(Command::BeginFrame {
        screen_width: 16,
        screen_height: 16,
        color_space: 0,
        fixed_game_view: false,
    });
    b4.push(Command::SrpBatching(true));
    b4.push(Command::Global(
        PropName::from("_TestBuf"),
        owned::PropertyValue::Buffer(buf_1),
    ));
    b4.push(Command::SetTarget {
        color: rt_2,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b4.push(Command::Viewport([0.0, 0.0, 1.0, 1.0]));
    b4.push(make_draw(mat_buf_global));
    b4.push(make_draw(mat_buf_local));
    b4.push(Command::EndFrame);
    renderer.execute(b4);

    let cg = renderer
        .resources
        .materials
        .get(&mat_buf_global)
        .and_then(|m| m.srp_cache.first())
        .expect("mat_buf_global should cache");
    assert!(cg.can_cross_batch);
    assert_eq!(&*cg.bound_buffer_handles, &[buf_1]);

    let cl = renderer
        .resources
        .materials
        .get(&mat_buf_local)
        .and_then(|m| m.srp_cache.first())
        .expect("mat_buf_local should cache");
    assert!(
        !cl.can_cross_batch,
        "material with its own buffer property must not inherit global fast_buffer_bgs for cross-batch reuse"
    );
    assert!(cl.bound_buffer_handles.is_empty());
}

#[test]
fn coalesce_empty_clear_passes_folds_mrt_clears_and_respects_order() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let make_rt = |handle: u64, renderer: &mut UnityRenderer| {
        renderer.apply(Upload::UploadTexture(
            handle,
            owned::Texture {
                width: 8,
                height: 8,
                layers: 1,
                mip_count: 1,
                format: 0,
                render_target: true,
                depth_bits: 24,
                samples: 1,
                ..Default::default()
            },
        ));
    };
    make_rt(501, &mut renderer);
    make_rt(502, &mut renderer);
    make_rt(503, &mut renderer);

    let t0 = Arc::new(renderer.resolve_target(501, 0, 0, 0).unwrap());
    let t1 = Arc::new(renderer.resolve_target(502, 0, 0, 0).unwrap());
    let t2 = Arc::new(renderer.resolve_target(503, 0, 0, 0).unwrap());

    let mut mrt = (*t0).clone();
    mrt.extra = vec![
        ExtraColor {
            color: t1.color.clone().unwrap(),
            depth_slice: None,
            resolve: None,
            format: t1.format.unwrap(),
            alpha_one: false,
            texture: t1.texture.clone(),
            auto_mips: false,
            defer_mips: None,
            packed: 0,
            native_packed: wgpu::MetalPackedFormat::None,
            color_bind_ms: false,
            color_plugin_shared: false,
        },
        ExtraColor {
            color: t2.color.clone().unwrap(),
            depth_slice: None,
            resolve: None,
            format: t2.format.unwrap(),
            alpha_one: false,
            texture: t2.texture.clone(),
            auto_mips: false,
            defer_mips: None,
            packed: 0,
            native_packed: wgpu::MetalPackedFormat::None,
            color_bind_ms: false,
            color_plugin_shared: false,
        },
    ];
    mrt.refresh_cached_formats();
    let mrt = Arc::new(mrt);

    let mut clear0 = renderer.new_pass(t0.clone());
    clear0.color_load = wgpu::LoadOp::Clear(wgpu::Color {
        r: 0.1,
        g: 0.2,
        b: 0.3,
        a: 1.0,
    });
    let mut clear1 = renderer.new_pass(t1.clone());
    clear1.color_load = wgpu::LoadOp::Clear(wgpu::Color {
        r: 0.4,
        g: 0.5,
        b: 0.6,
        a: 1.0,
    });
    let mut clear2 = renderer.new_pass(t2.clone());
    clear2.color_load = wgpu::LoadOp::Clear(wgpu::Color {
        r: 0.7,
        g: 0.8,
        b: 0.9,
        a: 1.0,
    });
    let draw_pass = renderer.new_pass(mrt.clone());

    // 1. All 3 empty single-RT clear passes fold into the immediately following 3-MRT pass.
    let mut ops = vec![
        Op::Pass(clear0),
        Op::Pass(clear1),
        Op::Pass(clear2),
        Op::Pass(draw_pass),
    ];
    UnityRenderer::coalesce_empty_clear_passes(&mut ops);
    assert_eq!(
        ops.len(),
        1,
        "all 3 empty clear passes should fold into the MRT pass"
    );
    let Op::Pass(folded) = &ops[0] else {
        panic!("expected Op::Pass");
    };
    assert_eq!(
        folded.color_load,
        wgpu::LoadOp::Clear(wgpu::Color {
            r: 0.1,
            g: 0.2,
            b: 0.3,
            a: 1.0,
        })
    );
    assert_eq!(folded.extra_color_loads.len(), 2);
    assert_eq!(
        folded.extra_color_loads[0],
        wgpu::LoadOp::Clear(wgpu::Color {
            r: 0.4,
            g: 0.5,
            b: 0.6,
            a: 1.0,
        })
    );
    assert_eq!(
        folded.extra_color_loads[1],
        wgpu::LoadOp::Clear(wgpu::Color {
            r: 0.7,
            g: 0.8,
            b: 0.9,
            a: 1.0,
        })
    );

    // 2. Ordering control: an earlier clear of `t0` (red) must NOT leapfrog a kept clear of
    //    `t0` + mismatched depth `t1.depth` (blue) into a following pass on `t0` + `t0.depth`.
    let mut first_red = renderer.new_pass(t0.clone());
    first_red.color_load = wgpu::LoadOp::Clear(wgpu::Color::RED);
    let mut t0_with_t1_depth = (*t0).clone();
    t0_with_t1_depth.depth = t1.depth.clone();
    let mut mid_blue = renderer.new_pass(Arc::new(t0_with_t1_depth));
    mid_blue.color_load = wgpu::LoadOp::Clear(wgpu::Color::BLUE);
    mid_blue.depth_clear = Some((1.0, 0));
    let final_pass = renderer.new_pass(t0.clone());

    let mut ops2 = vec![
        Op::Pass(first_red),
        Op::Pass(mid_blue),
        Op::Pass(final_pass),
    ];
    UnityRenderer::coalesce_empty_clear_passes(&mut ops2);
    assert_eq!(
        ops2.len(),
        3,
        "red clear must not leapfrog kept blue clear on the same color attachment"
    );
    let Op::Pass(final_p) = &ops2[2] else {
        panic!("expected Op::Pass");
    };
    assert_eq!(final_p.color_load, wgpu::LoadOp::Load);
}

#[test]
fn stencil_only_clear_marks_depth_copy_dirty() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    renderer.apply(Upload::UploadTexture(
        601,
        owned::Texture {
            width: 8,
            height: 8,
            layers: 1,
            mip_count: 1,
            format: 0,
            render_target: true,
            depth_bits: 24,
            samples: 1,
            ..Default::default()
        },
    ));
    assert!(renderer.depth_element_view(601).is_some());
    renderer
        .resources
        .textures
        .get_mut(&601)
        .unwrap()
        .depth_copy_dirty = false;

    renderer.execute(
        vec![
            Command::SetTarget {
                color: 601,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: commands::clear::STENCIL,
                color: [0.0; 4],
                depth: 0.25,
                stencil: 1,
            },
        ]
        .into(),
    );
    assert!(
        renderer
            .resources
            .textures
            .get(&601)
            .is_some_and(|t| t.depth_copy_dirty),
        "stencil-only clear also clears depth in encode_frame and must mark depth_copy_dirty"
    );
}

#[test]
fn indirect_args_cache_evicts_on_buffer_release_and_recreate() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let handle = 777u64;
    renderer.create_buffer(handle, 64, 0);
    let (slot_a, off_a) = renderer.batch.indirect_args.slot(&renderer.gpu.device);
    let key = (handle, 0, 0, true, false, true);
    renderer
        .batch
        .indirect_args
        .cache
        .insert(key, (slot_a, off_a));
    assert!(renderer.batch.indirect_args.cache.contains_key(&key));

    // Releasing and recreating the same handle within a single deferred submission must evict
    // the old cache entry so the recreated buffer (which restarts at revision 0) never reuses
    // stale sanitized arguments.
    renderer.release_buffer(handle);
    assert!(
        !renderer.batch.indirect_args.cache.contains_key(&key),
        "release_buffer must evict cached indirect args slots for the released handle"
    );
    renderer.create_buffer(handle, 64, 0);
    assert!(
        !renderer.batch.indirect_args.cache.contains_key(&key),
        "recreating a buffer at the same handle must not hit a prior indirect args slot"
    );
}

#[test]
fn warn_key_deduplicates_typed_keys_without_collisions() {
    let mut warned: rustc_hash::FxHashSet<WarnKey> = Default::default();
    let mut count = 0usize;
    let mut record = |key: WarnKey| -> usize {
        if warned.insert(key) {
            count += 1;
        }
        count
    };

    assert_eq!(record(WarnKey::One(WarnKind::MeshMissing, 42)), 1);
    assert_eq!(record(WarnKey::One(WarnKind::MeshMissing, 42)), 1);

    // Distinct kind with same handle must not collide.
    assert_eq!(record(WarnKey::One(WarnKind::MaterialMissing, 42)), 2);

    // Distinct submesh with same mesh handle must not collide.
    assert_eq!(record(WarnKey::Two(WarnKind::SubmeshRange, 42, 1)), 3);
    assert_eq!(record(WarnKey::Two(WarnKind::SubmeshRange, 42, 2)), 4);
    assert_eq!(record(WarnKey::Two(WarnKind::SubmeshRange, 42, 1)), 4);

    // Named keys deduplicate by interned PropName.
    let shader = PropName::intern("Test/WarnShader");
    assert_eq!(
        record(WarnKey::Named(WarnKind::ShaderPassError, 0, shader)),
        5
    );
    assert_eq!(
        record(WarnKey::Named(WarnKind::ShaderPassError, 0, shader)),
        5
    );
    assert_eq!(
        record(WarnKey::Named(WarnKind::ShaderPassMissing, 0, shader)),
        6
    );
}

#[test]
fn keyword_set_scratch_lookup_is_order_independent_and_reuses_ids() {
    let mut keywords: Vec<PropName> = Vec::new();
    let mut scratch: Vec<PropName> = Vec::new();
    let mut sets: rustc_hash::FxHashMap<Vec<PropName>, u32> = Default::default();
    let mut apply = |name: PropName, on: bool| -> u32 {
        let present = keywords.iter().position(|k| *k == name);
        match (present, on) {
            (None, true) => keywords.push(name),
            (Some(i), false) => {
                keywords.remove(i);
            }
            _ => {}
        }
        scratch.clear();
        scratch.extend_from_slice(&keywords);
        scratch.sort_unstable();
        if let Some(&id) = sets.get(scratch.as_slice()) {
            id
        } else {
            let next = sets.len() as u32 + 1;
            sets.insert(scratch.clone(), next);
            next
        }
    };

    let a = PropName::intern("_KW_A");
    let b = PropName::intern("_KW_B");
    let id_a = apply(a, true);
    let id_ab = apply(b, true);
    let id_b = apply(a, false);
    let id_ba = apply(a, true);
    assert_eq!(id_ab, id_ba, "A+B and B+A must resolve to the same set id");
    assert_ne!(id_a, id_b);
    assert_ne!(id_a, id_ab);
    assert_eq!(sets.len(), 3);
}

#[test]
fn async_shader_queue_dedup_placeholder_ready_swap_blit_sync_and_shutdown() {
    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir =
        std::env::temp_dir().join(format!("unbound-async-shader-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let write_solid_shader = |file: &str, name: &str, rgba: &str| {
        std::fs::write(
            tmp_dir.join(file),
            format!(
                r#"Shader "{name}" {{
SubShader {{
    Pass {{
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        struct appdata {{ float4 vertex : POSITION; }};
        struct v2f {{ float4 pos : SV_POSITION; }};
        v2f vert(appdata v) {{ v2f o; o.pos = v.vertex; return o; }}
        float4 frag(v2f i) : SV_Target {{ return float4({rgba}); }}
        ENDHLSL
    }}
}}
}}"#
            ),
        )
        .unwrap();
    };
    write_solid_shader("Red.shader", "Tests/AsyncRed", "1, 0, 0, 1");
    write_solid_shader("Green.shader", "Tests/AsyncGreen", "0, 1, 0, 1");
    write_solid_shader("Blue.shader", "Tests/AsyncBlue", "0, 0, 1, 1");
    write_solid_shader("Yellow.shader", "Tests/AsyncYellow", "1, 1, 0, 1");
    std::fs::write(
        tmp_dir.join("ProceduralBlit.shader"),
        r#"Shader "Tests/AsyncProceduralBlit" {
    SubShader {
        Pass {
            Cull Off
            ZTest Always
            ZWrite Off
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(uint vid : SV_VertexID) {
                v2f o;
                float2 p = float2((vid == 1) ? 3.0 : -1.0, (vid == 2) ? 3.0 : -1.0);
                o.pos = float4(p, 0.0, 1.0);
                return o;
            }
            float4 frag(v2f i) : SV_Target { return float4(1, 0, 1, 1); }
            ENDHLSL
        }
    }
}"#,
    )
    .unwrap();

    let shader_settings = unbound_shaders::Settings {
        unity_version: 6000071,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let async_toggle = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut compiled = compiled::CompiledPrograms::new(Some(shader_settings.clone()));
    compiled.set_async_enabled_override(Some(Arc::clone(&async_toggle)));
    compiled.set_async_test_delay_ms(80);
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device.clone(),
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let mesh_h = 9501u64;
    let proc_mesh_h = 9502u64;
    let mat_red = 9511u64;
    let mat_green = 9512u64;
    let mat_blue = 9513u64;
    let mat_yellow = 9514u64;
    let mat_proc = 9515u64;
    let v3 = |x, y, z| crate::protocol::Vector3 { x, y, z };
    // Fullscreen clip-space triangle covering [-1, 1] x [-1, 1].
    renderer.apply(Upload::UploadMesh(
        mesh_h,
        owned::Mesh {
            positions: vec![v3(-1.0, -1.0, 0.0), v3(3.0, -1.0, 0.0), v3(-1.0, 3.0, 0.0)],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: Default::default(),
            indices: vec![0, 1, 2],
            submeshes: vec![crate::protocol::SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    // Procedural 3-vertex stand-in mesh (all zero positions), matching ProceduralMeshes.Get.
    renderer.apply(Upload::UploadMesh(
        proc_mesh_h,
        owned::Mesh {
            positions: vec![v3(0.0, 0.0, 0.0); 3],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: Default::default(),
            indices: vec![0, 1, 2],
            submeshes: vec![crate::protocol::SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    for (h, name) in [
        (mat_red, "Tests/AsyncRed"),
        (mat_green, "Tests/AsyncGreen"),
        (mat_blue, "Tests/AsyncBlue"),
        (mat_yellow, "Tests/AsyncYellow"),
        (mat_proc, "Tests/AsyncProceduralBlit"),
    ] {
        renderer.apply(Upload::UpdateMaterial(
            h,
            owned::Material {
                shader: name.into(),
                ..Default::default()
            },
        ));
    }

    let draw_cmd = |material: u64, pass: i32| {
        Command::Draw(commands::Draw {
            mesh: mesh_h,
            submesh: 0,
            material,
            pass,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            properties: commands::ArenaRange::EMPTY,
        })
    };
    let render_frame = |r: &mut UnityRenderer, cmds: Vec<Command>| -> [u8; 4] {
        let mut batch = Vec::with_capacity(cmds.len() + 5);
        batch.push(Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        });
        batch.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        batch.push(Command::Clear {
            flags: 1 | 2,
            color: [0.0, 0.0, 0.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        batch.push(Command::Camera {
            view: IDENTITY,
            projection: IDENTITY,
            clip_planes: Some([0.1, 100.0]),
            flags: 0,
        });
        batch.extend(cmds);
        batch.push(Command::EndFrame);
        r.execute(batch.into());
        let px = r
            .read_pixels(0, [4, 4, 1, 1], false)
            .expect("read back center pixel");
        [px[0], px[1], px[2], px[3]]
    };

    // Control 1: Synchronous mode (`async_enabled == false`) compiles and renders real red
    // immediately on Frame 1 with zero in-flight background jobs.
    let red_px = render_frame(&mut renderer, vec![draw_cmd(mat_red, -1)]);
    assert_eq!(
        red_px,
        [255, 0, 0, 255],
        "sync mode must render real red on frame 1"
    );
    assert_eq!(renderer.shaders.compiled.in_flight_async_count(), 0);

    // Test 2: Async mode (`async_enabled == true`) deduplicates repeated draws of an
    // uncompiled shader and renders the solid cyan (#00FFFF) placeholder on Frame 1.
    async_toggle.store(true, std::sync::atomic::Ordering::Release);
    let cyan_px = render_frame(
        &mut renderer,
        vec![draw_cmd(mat_green, -1), draw_cmd(mat_green, -1)],
    );
    assert_eq!(
        cyan_px,
        [0, 255, 255, 255],
        "async mode must render cyan placeholder while compiling"
    );
    assert_eq!(
        renderer.shaders.compiled.in_flight_async_count(),
        1,
        "identical variant draws must deduplicate to a single background job"
    );

    // Wait for the background worker to complete, then verify Frame 2 seamlessly swaps
    // from cyan placeholder to the real compiled green shader.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while renderer.shaders.compiled.in_flight_async_count() > 0
        && std::time::Instant::now() < deadline
    {
        renderer.shaders.compiled.drain_async_completions();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(renderer.shaders.compiled.in_flight_async_count(), 0);
    let green_px = render_frame(&mut renderer, vec![draw_cmd(mat_green, -1)]);
    assert_eq!(
        green_px,
        [0, 255, 0, 255],
        "frame after completion must swap seamlessly to real green shader"
    );
    assert_eq!(renderer.shaders.compiled.in_flight_async_count(), 0);

    // Test 2b: Worker-thread PSO path (`PipelineLookup::Pending -> PipelineReady`) on an
    // already-compiled variant with a new target format, plus canonical-variant deduplication
    // merging prebuilt pipelines when a different raw keyword set resolves to the same variant.
    let green_program = renderer
        .resources
        .materials
        .get(&mat_green)
        .unwrap()
        .resolved
        .passes[0]
        .program
        .clone();
    let main_layout = renderer.shaders.pipelines.texture_layout.clone();
    let green_id = match renderer.shaders.compiled.variant_async(
        &device,
        "Tests/AsyncGreen",
        &green_program,
        &[],
        false,
        &main_layout,
        &[],
        None,
    ) {
        crate::async_shader::VariantLookup::Ready(id) => id,
        other => panic!("expected Tests/AsyncGreen to be ready, got {other:?}"),
    };
    if !renderer.gpu.is_gles {
        let alt_pk = PipelineKey {
            state: Default::default(),
            topology: resources::Topology::Triangles,
            strip_index: None,
            format: Some(wgpu::TextureFormat::Rgba16Float),
            depth: None,
            samples: 1,
            depth_bias: [0, 0],
            extra: [None; 7],
            packed: [wgpu::MetalPackedFormat::None; 8],
            color_unorm8: false,
        };
        assert!(
            matches!(
                renderer
                    .shaders
                    .compiled
                    .pipeline_async(&device, green_id, alt_pk),
                crate::async_shader::PipelineLookup::Pending
            ),
            "new PipelineKey on non-GL backend must compile asynchronously on worker thread"
        );
        assert_eq!(renderer.shaders.compiled.in_flight_async_count(), 1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while renderer.shaders.compiled.in_flight_async_count() > 0
            && std::time::Instant::now() < deadline
        {
            renderer.shaders.compiled.drain_async_completions();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(renderer.shaders.compiled.in_flight_async_count(), 0);
        assert!(
            matches!(
                renderer
                    .shaders
                    .compiled
                    .pipeline_async(&device, green_id, alt_pk),
                crate::async_shader::PipelineLookup::Ready(_)
            ),
            "drained async pipeline must hit cache immediately"
        );

        // Canonical variant collision: an unused global keyword resolves to the same canonical
        // variant ID and must merge its worker-prebuilt pipeline into the existing ProgramGpu.
        let mut canonical_pk = alt_pk;
        canonical_pk.format = Some(wgpu::TextureFormat::Bgra8Unorm);
        let extra_kw = vec!["UNUSED_GLOBAL_KW".to_string()];
        assert_eq!(
            renderer.shaders.compiled.variant_async(
                &device,
                "Tests/AsyncGreen",
                &green_program,
                &extra_kw,
                false,
                &main_layout,
                &[],
                Some(canonical_pk),
            ),
            crate::async_shader::VariantLookup::Pending
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while renderer.shaders.compiled.in_flight_async_count() > 0
            && std::time::Instant::now() < deadline
        {
            renderer.shaders.compiled.drain_async_completions();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            renderer.shaders.compiled.variant_async(
                &device,
                "Tests/AsyncGreen",
                &green_program,
                &extra_kw,
                false,
                &main_layout,
                &[],
                None,
            ),
            crate::async_shader::VariantLookup::Ready(green_id),
            "canonical variant hit must reuse existing program ID"
        );
        assert!(
            matches!(
                renderer
                    .shaders
                    .compiled
                    .pipeline_async(&device, green_id, canonical_pk),
                crate::async_shader::PipelineLookup::Ready(_)
            ),
            "prebuilt pipeline from canonical collision must be merged into existing ProgramGpu"
        );
        assert_eq!(renderer.shaders.compiled.in_flight_async_count(), 0);
    }

    // Test 2c: OpenGL Core cyan placeholder clip-space transform control.
    let gl_placeholder = crate::async_shader::cyan_placeholder_compiled(false);
    let z01_placeholder = crate::async_shader::cyan_placeholder_compiled(true);
    assert!(
        gl_placeholder.vertex.contains("-clip.y")
            && gl_placeholder
                .vertex
                .contains("clip.z * 0.5 + clip.w * 0.5"),
        "OpenGL Core cyan placeholder must apply OpenGL-to-wgpu clip-space transform"
    );
    assert!(
        !z01_placeholder.vertex.contains("-clip.y"),
        "0..1 clip-space cyan placeholder must not apply OpenGL Y-flip"
    );
    let gl_placeholder_id =
        renderer
            .shaders
            .compiled
            .cyan_placeholder(&device, &main_layout, false);
    assert_ne!(
        gl_placeholder_id,
        renderer
            .shaders
            .compiled
            .cyan_placeholder(&device, &main_layout, true)
    );

    // Test 3: Synchronous boundary control — Graphics.Blit (`pass == -4`) compiles
    // synchronously even while async mode is ON so offscreen/blit targets never capture cyan.
    let blue_px = render_frame(&mut renderer, vec![draw_cmd(mat_blue, -4)]);
    assert_eq!(
        blue_px,
        [0, 0, 255, 255],
        "blit draws (pass == -4) must compile synchronously even when async mode is enabled"
    );
    assert_eq!(renderer.shaders.compiled.in_flight_async_count(), 0);

    // Test 3b: Synchronous boundary control — Procedural fullscreen triangle blits
    // (all-zero 3-vertex stand-in mesh, explicit pass >= 0, identity model, like URP Blitter
    // DrawTriangle / UberPost / FinalBlit) must compile synchronously inside a screen frame
    // so post-processing never drops to a degenerate zero-area placeholder triangle.
    let proc_px = render_frame(
        &mut renderer,
        vec![Command::Draw(commands::Draw {
            mesh: proc_mesh_h,
            submesh: 0,
            material: mat_proc,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            properties: commands::ArenaRange::EMPTY,
        })],
    );
    assert_eq!(
        proc_px,
        [255, 0, 255, 255],
        "procedural fullscreen triangle blits must compile synchronously even in async mode"
    );
    assert_eq!(renderer.shaders.compiled.in_flight_async_count(), 0);

    // Test 3c: Synchronous boundary control — Standalone offscreen batches outside
    // `BeginFrame..EndFrame` (such as Editor `CaptureScreenshotPng` / `Camera.Render` ->
    // `ReadPixels`) must compile synchronously even when async mode is ON so one-shot
    // captures targeting a fresh RT format never read back cyan placeholders.
    let offscreen_rt = 9520u64;
    renderer.apply(Upload::UploadTexture(
        offscreen_rt,
        owned::Texture {
            width: 8,
            height: 8,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.execute(
        vec![
            Command::SetTarget {
                color: offscreen_rt,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: 1,
                color: [0.0, 0.0, 0.0, 0.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::Camera {
                view: IDENTITY,
                projection: IDENTITY,
                clip_planes: Some([0.1, 100.0]),
                flags: 0,
            },
            draw_cmd(mat_yellow, -1),
        ]
        .into(),
    );
    let offscreen_px = renderer
        .read_pixels(offscreen_rt, [4, 4, 1, 1], false)
        .expect("read back offscreen pixel");
    assert_eq!(
        [
            offscreen_px[0],
            offscreen_px[1],
            offscreen_px[2],
            offscreen_px[3]
        ],
        [255, 255, 0, 255],
        "standalone offscreen captures outside BeginFrame..EndFrame must compile synchronously"
    );
    assert_eq!(renderer.shaders.compiled.in_flight_async_count(), 0);

    // Test 4: Graceful shutdown — dropping a `CompiledPrograms` with an active background
    // compile job cleanly cancels, joins workers, and releases global pending telemetry.
    let pending_before = crate::async_shader_config::pending_count();
    {
        let shutdown_toggle = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut drop_compiled = compiled::CompiledPrograms::new(Some(shader_settings));
        drop_compiled.set_async_enabled_override(Some(shutdown_toggle));
        drop_compiled.set_async_test_delay_ms(120);
        let program = renderer.error_program();
        let main_layout = renderer.shaders.pipelines.texture_layout.clone();
        let res = drop_compiled.variant_async(
            &device,
            "Tests/ShutdownDrop",
            &program,
            &[],
            false,
            &main_layout,
            &[],
            None,
        );
        assert_eq!(res, crate::async_shader::VariantLookup::Pending);
        assert!(crate::async_shader_config::pending_count() >= pending_before + 1);
    }
    assert_eq!(
        crate::async_shader_config::pending_count(),
        pending_before,
        "dropping CompiledPrograms must cleanly release pending telemetry count"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn direct_draw_setup_zero_instances_on_srp_fast_path_renders_single_instance() {
    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound-direct-draw-setup-srp-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(
        tmp_dir.join("SolidRed.shader"),
        r#"Shader "Tests/DirectSetupRed" {
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
        float4 frag(v2f i) : SV_Target { return float4(1, 0, 0, 1); }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("SolidBlue.shader"),
        r#"Shader "Tests/DirectSetupBlue" {
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
        float4 frag(v2f i) : SV_Target { return float4(0, 0, 1, 1); }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();

    let shader_settings = unbound_shaders::Settings {
        unity_version: 6000071,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(shader_settings));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let mesh_h = 9601u64;
    let mat_h = 9602u64;
    let mat_blue_h = 9604u64;
    let rt_h = 9603u64;
    let v3 = |x, y, z| crate::protocol::Vector3 { x, y, z };
    renderer.apply(Upload::UploadMesh(
        mesh_h,
        owned::Mesh {
            positions: vec![v3(-1.0, -1.0, 0.0), v3(3.0, -1.0, 0.0), v3(-1.0, 3.0, 0.0)],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: Default::default(),
            indices: vec![0, 1, 2],
            submeshes: vec![crate::protocol::SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/DirectSetupRed".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_blue_h,
        owned::Material {
            shader: "Tests/DirectSetupBlue".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 8,
            height: 8,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    let draw = Command::Draw(commands::Draw {
        mesh: mesh_h,
        submesh: 0,
        material: mat_h,
        pass: -1,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    });

    let draw_blue = Command::Draw(commands::Draw {
        mesh: mesh_h,
        submesh: 0,
        material: mat_blue_h,
        pass: -1,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    });

    // Warm the SRP cache on both materials.
    renderer.execute(
        vec![
            Command::SrpBatching(true),
            Command::SetTarget {
                color: rt_h,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: 1,
                color: [0.0, 0.0, 0.0, 0.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::Camera {
                view: IDENTITY,
                projection: IDENTITY,
                clip_planes: Some([0.1, 100.0]),
                flags: 0,
            },
            draw_blue.clone(),
            draw.clone(),
        ]
        .into(),
    );

    // 1. Direct `DrawSetup { instances: 0, args: 0 }` on the `!open` SRP fast path must draw
    //    1 instance (matching `effective_direct_instances(0, 1) == 1`), not 0.
    renderer.execute(
        vec![
            Command::SetTarget {
                color: rt_h,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: 1,
                color: [0.0, 0.0, 0.0, 0.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::DrawSetup {
                instances: 0,
                args: 0,
                offset: 0,
                indexed: false,
            },
            draw.clone(),
        ]
        .into(),
    );
    let px_not_open = renderer
        .read_pixels(rt_h, [4, 4, 1, 1], false)
        .expect("read back !open pixel");
    assert_eq!(
        &px_not_open[..4],
        &[255, 0, 0, 255],
        "direct DrawSetup(instances=0) on !open SRP fast path must draw 1 instance"
    );

    // 2. Direct `DrawSetup { instances: 0, args: 0 }` on an already-`open` pass (first draw
    //    fills blue with `instances: 2`, second draw overwrites red with `instances: 0` in the
    //    same open pass without an intervening Clear).
    renderer.execute(
        vec![
            Command::SetTarget {
                color: rt_h,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: 1,
                color: [0.0, 0.0, 0.0, 0.0],
                depth: 1.0,
                stencil: 0,
            },
            Command::DrawSetup {
                instances: 2,
                args: 0,
                offset: 0,
                indexed: false,
            },
            draw_blue,
            Command::DrawSetup {
                instances: 0,
                args: 0,
                offset: 0,
                indexed: false,
            },
            draw,
        ]
        .into(),
    );
    let px_open = renderer
        .read_pixels(rt_h, [4, 4, 1, 1], false)
        .expect("read back open pixel");
    assert_eq!(
        &px_open[..4],
        &[255, 0, 0, 255],
        "direct DrawSetup(instances=0) on open SRP fast path must draw 1 instance"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn selection_outline_renders_primary_and_child_on_single_sample_and_msaa_and_skips_invalid() {
    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[]));
    let compiled = compiled::CompiledPrograms::new(None);
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let w = 16usize;
    let h = 16usize;
    // Build a 16x16 mask:
    // - Primary (red=255) square at x in 3..=5, y in 6..=8
    // - Child (green=255) square at x in 10..=12, y in 6..=8
    let mut mask_rgba = vec![0u8; w * h * 4];
    for y in 6..=8 {
        for x in 3..=5 {
            let idx = (y * w + x) * 4;
            mask_rgba[idx] = 255;
            mask_rgba[idx + 3] = 255;
        }
        for x in 10..=12 {
            let idx = (y * w + x) * 4;
            mask_rgba[idx + 1] = 255;
            mask_rgba[idx + 3] = 255;
        }
    }

    let mask_h = 9801u64;
    let rt_1x = 9802u64;
    let rt_4x = 9803u64;
    let non_rt_tex = 9804u64;
    renderer.apply(Upload::UploadTexture(
        mask_h,
        owned::Texture {
            width: w as i32,
            height: h as i32,
            mip_count: 1,
            layers: 1,
            data: mask_rgba,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        rt_1x,
        owned::Texture {
            width: w as i32,
            height: h as i32,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        rt_4x,
        owned::Texture {
            width: w as i32,
            height: h as i32,
            render_target: true,
            samples: 4,
            ..Default::default()
        },
    ));
    // Sampled-only texture lacking RENDER_ATTACHMENT must be safely skipped (no validation panic).
    renderer.apply(Upload::UploadTexture(
        non_rt_tex,
        owned::Texture {
            width: 4,
            height: 4,
            mip_count: 1,
            layers: 1,
            data: vec![0u8; 4 * 4 * 4],
            ..Default::default()
        },
    ));

    let orange = [1.0, 0.42, 0.0, 1.0];
    let blue = [0.2, 0.55, 1.0, 1.0];
    for (label, target) in [("1x", rt_1x), ("4x_msaa", rt_4x)] {
        renderer.execute(
            vec![
                Command::SetTarget {
                    color: target,
                    depth: 0,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: 1,
                    color: [0.0, 0.0, 0.0, 1.0],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::SelectionOutline {
                    target,
                    mask: mask_h,
                    primary_color: orange,
                    child_color: blue,
                    thickness: 1.5,
                },
            ]
            .into(),
        );
        // Read the full 16x16 resolved target and inspect primary outline, primary interior,
        // child outline, and background pixels.
        let pixels = renderer
            .read_pixels(target, [0, 0, w as i32, h as i32], false)
            .expect("read back outline target");
        let px = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * w + x) * 4;
            [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
        };
        // Neighbor of primary square (x=2, y=7) must be orange (high R, medium G, low B).
        let primary_edge = px(2, 7);
        assert!(
            primary_edge[0] > 200 && primary_edge[1] > 70 && primary_edge[2] < 30,
            "{label}: expected orange primary outline at (2,7), got {primary_edge:?}"
        );
        // Interior of primary square (x=4, y=7) must remain untouched black background.
        let primary_inside = px(4, 7);
        assert!(
            primary_inside[0] < 10 && primary_inside[1] < 10 && primary_inside[2] < 10,
            "{label}: expected untouched interior at (4,7), got {primary_inside:?}"
        );
        // Neighbor of child square (x=9, y=7) must be blue (low R, high B).
        let child_edge = px(9, 7);
        assert!(
            child_edge[2] > 200 && child_edge[0] < 80,
            "{label}: expected blue child outline at (9,7), got {child_edge:?}"
        );
        // Far background (x=0, y=0) must remain black.
        let bg = px(0, 0);
        assert!(
            bg[0] < 10 && bg[1] < 10 && bg[2] < 10,
            "{label}: expected black background at (0,0), got {bg:?}"
        );
    }

    // Invalid targets (non-RT texture lacking RENDER_ATTACHMENT, or MSAA texture used as mask)
    // must be ignored cleanly without wgpu validation errors.
    renderer.execute(
        vec![
            Command::SelectionOutline {
                target: non_rt_tex,
                mask: mask_h,
                primary_color: orange,
                child_color: blue,
                thickness: 2.0,
            },
            Command::SelectionOutline {
                target: rt_1x,
                mask: rt_4x,
                primary_color: orange,
                child_color: blue,
                thickness: 2.0,
            },
        ]
        .into(),
    );
}

#[test]
fn prepacked_mesh_in_place_direct_staging_handles_updates_and_budget_fallback() {
    let _gpu_lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound-prepacked-direct-stage-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(
        tmp_dir.join("VertexColor.shader"),
        r#"Shader "Tests/PrepackedVertexColor" {
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        struct appdata { float4 vertex : POSITION; float4 color : COLOR; };
        struct v2f { float4 pos : SV_POSITION; float4 color : COLOR; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.color = v.color; return o; }
        float4 frag(v2f i) : SV_Target { return i.color; }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();

    let shader_settings = unbound_shaders::Settings {
        unity_version: 6000071,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(shader_settings));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let mesh_h = 9701u64;
    let mat_h = 9702u64;
    let rt_h = 9703u64;

    let make_tri = |rgba: [u8; 4]| {
        let positions = [[-1.0f32, -1.0, 0.0], [3.0, -1.0, 0.0], [-1.0, 3.0, 0.0]];
        let colors = [rgba; 3];
        let indices = [0i32, 1, 2];
        owned::pack_particle_mesh_soa(&positions, &[], &[], &colors, [&[]; 8], &indices, 3)
    };

    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/PrepackedVertexColor".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 8,
            height: 8,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));

    // 1. Initial upload creates GpuMesh buffers.
    renderer.apply(Upload::UploadMeshPrepacked(
        mesh_h,
        make_tri([255, 0, 0, 255]),
    ));
    let (v_buf_initial, i_buf_initial) = {
        let m = renderer.resources.meshes.get(&mesh_h).expect("mesh exists");
        (m.vertex.clone(), m.index.clone())
    };

    // 2. Steady-state in-place batch update twice to the SAME handle: must reuse existing GPU
    //    buffers, track targets in `pre_stage_direct_targets`, and draw the LAST color (green).
    renderer.apply(Upload::UploadMeshPrepackedBatch(vec![
        (mesh_h, make_tri([0, 0, 255, 255])),
        (mesh_h, make_tri([0, 255, 0, 255])),
    ]));
    {
        let m = renderer.resources.meshes.get(&mesh_h).expect("mesh exists");
        assert_eq!(
            m.vertex, v_buf_initial,
            "steady-state direct update must reuse vertex buffer"
        );
        assert_eq!(
            m.index, i_buf_initial,
            "steady-state direct update must reuse index buffer"
        );
        assert!(
            renderer
                .batch
                .pre_stage_direct_targets
                .contains(&v_buf_initial),
            "in-place direct staging must track vertex buffer target"
        );
    }

    let draw_and_read = |renderer: &mut UnityRenderer| -> [u8; 4] {
        renderer.execute(
            vec![
                Command::SetTarget {
                    color: rt_h,
                    depth: 0,
                    mip: 0,
                    slice: 0,
                    extra: commands::ArenaRange::EMPTY,
                },
                Command::Clear {
                    flags: 1,
                    color: [0.0, 0.0, 0.0, 0.0],
                    depth: 1.0,
                    stencil: 0,
                },
                Command::Camera {
                    view: IDENTITY,
                    projection: IDENTITY,
                    clip_planes: Some([0.1, 100.0]),
                    flags: 0,
                },
                Command::Draw(commands::Draw {
                    mesh: mesh_h,
                    submesh: 0,
                    material: mat_h,
                    pass: -1,
                    model: IDENTITY,
                    color: [1.0; 4],
                    main_texture: 0,
                    clip: None,
                    properties: commands::ArenaRange::EMPTY,
                    flip_winding: false,
                    raw_winding: false,
                    tint: commands::DrawTint::None,
                }),
            ]
            .into(),
        );
        let px = renderer
            .read_pixels(rt_h, [4, 4, 1, 1], false)
            .expect("read back pixel");
        [px[0], px[1], px[2], px[3]]
    };

    assert_eq!(
        draw_and_read(&mut renderer),
        [0, 255, 0, 255],
        "repeated in-place direct update to the same mesh handle must render the latest payload"
    );
    assert!(
        renderer.batch.pre_stage_direct_targets.is_empty(),
        "execute must clear pre_stage_direct_targets"
    );

    // 3. Staging-budget exhaustion fallback: push staged byte accounting to MAX_STAGING_BATCH_BYTES
    //    so direct in-place staging declines and falls back cleanly to queue write_buffer.
    renderer.batch.pre_stage_direct_bytes = super::uploads::MAX_STAGING_BATCH_BYTES;
    renderer.apply(Upload::UploadMeshPrepacked(
        mesh_h,
        make_tri([0, 0, 255, 255]),
    ));
    renderer.batch.pre_stage_direct_bytes = 0;
    assert_eq!(
        draw_and_read(&mut renderer),
        [0, 0, 255, 255],
        "staging-budget fallback must still upload and render the updated mesh"
    );

    // 4. Monotonic index reuse: upload with a non-zero pattern tag once, then update vertices
    //    only with `indices_unchanged = true` (empty index payload). Must keep the existing GPU
    //    index buffer untouched (not staged in `pre_stage_direct_targets`) and render the new color.
    let make_tri_tagged = |rgba: [u8; 4], indices_unchanged: bool| {
        let positions = [[-1.0f32, -1.0, 0.0], [3.0, -1.0, 0.0], [-1.0, 3.0, 0.0]];
        let colors = [rgba; 3];
        let indices = [0i32, 1, 2];
        owned::pack_particle_mesh_soa_tagged(
            &positions,
            &[],
            &[],
            &colors,
            [&[]; 8],
            &indices,
            3,
            0xCAFE_BABE_0000_0001,
            indices_unchanged,
        )
    };
    renderer.apply(Upload::UploadMeshPrepackedBatch(vec![(
        mesh_h,
        make_tri_tagged([255, 0, 255, 255], false),
    )]));
    assert_eq!(draw_and_read(&mut renderer), [255, 0, 255, 255]);

    let unchanged_payload = make_tri_tagged([255, 255, 0, 255], true);
    assert!(
        unchanged_payload.indices.is_empty() && unchanged_payload.indices_u16.is_empty(),
        "indices_unchanged payload must not pack index bytes"
    );
    renderer.apply(Upload::UploadMeshPrepackedBatch(vec![(
        mesh_h,
        unchanged_payload,
    )]));
    {
        let m = renderer.resources.meshes.get(&mesh_h).expect("mesh exists");
        assert_eq!(
            m.index, i_buf_initial,
            "indices_unchanged must reuse GPU index buffer"
        );
        assert!(
            renderer
                .batch
                .pre_stage_direct_targets
                .contains(&v_buf_initial),
            "vertex stream must still be staged"
        );
        assert!(
            !renderer
                .batch
                .pre_stage_direct_targets
                .contains(&i_buf_initial),
            "indices_unchanged must skip staging GPU index buffer copy"
        );
    }
    assert_eq!(
        draw_and_read(&mut renderer),
        [255, 255, 0, 255],
        "indices_unchanged batch update must render updated vertex color with cached GPU indices"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn detached_mid_frame_mesh_reupload_and_builtin_material_cache_render_both_draws_in_one_submit() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir =
        std::env::temp_dir().join(format!("unbound-detached-mesh-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    struct DirGuard(std::path::PathBuf);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = DirGuard(tmp_dir.clone());
    std::fs::write(
        tmp_dir.join("VCol.shader"),
        r#"
Shader "Tests/DetachedVCol" {
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        struct appdata { float4 vertex : POSITION; float4 color : COLOR; };
        struct v2f { float4 pos : SV_POSITION; float4 color : COLOR; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.color = v.color; return o; }
        float4 frag(v2f i) : SV_Target { return i.color; }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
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

    let rt_h = 9101u64;
    let mesh_h = 9102u64;
    let mat_h = 9103u64;
    let make_rect = |x0: f32, y0: f32, x1: f32, y1: f32, color: [f32; 4]| {
        use crate::protocol::{SubMeshPacket, Vector3, Vector4};
        let c = Vector4 {
            x: color[0],
            y: color[1],
            z: color[2],
            w: color[3],
        };
        owned::Mesh {
            positions: vec![
                Vector3 {
                    x: x0,
                    y: y0,
                    z: 0.5,
                },
                Vector3 {
                    x: x1,
                    y: y0,
                    z: 0.5,
                },
                Vector3 {
                    x: x1,
                    y: y1,
                    z: 0.5,
                },
                Vector3 {
                    x: x0,
                    y: y1,
                    z: 0.5,
                },
            ],
            normals: vec![],
            tangents: vec![],
            colors: vec![c, c, c, c],
            uv: Default::default(),
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: vec![SubMeshPacket {
                index_start: 0,
                index_count: 6,
                base_vertex: 0,
                topology: 0,
            }],
        }
    };

    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 16,
            height: 16,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/DetachedVCol".into(),
            ..Default::default()
        },
    ));
    // Left half red.
    renderer.apply(Upload::UploadMesh(
        mesh_h,
        make_rect(-1.0, -1.0, 0.0, 1.0, [1.0, 0.0, 0.0, 1.0]),
    ));
    renderer.flush_deferred();

    let draw_cmd = Command::Draw(commands::Draw {
        mesh: mesh_h,
        submesh: 0,
        material: mat_h,
        pass: 0,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    });

    let submits_before = renderer.submit_count();
    // Explicitly test with SrpBatching(false) (Built-in RP default).
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::SrpBatching(false),
            Command::SetTarget {
                color: rt_h,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: 1,
                color: [0.0, 0.0, 0.0, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            draw_cmd.clone(),
        ]
        .into(),
    );
    assert_eq!(renderer.submit_count(), submits_before);
    // Built-in RP draw (SrpBatching(false)) must populate per-material srp_cache.
    assert!(
        renderer
            .resources
            .materials
            .get(&mat_h)
            .and_then(|m| m.srp_cache.first())
            .is_some(),
        "Built-in RP draw with SrpBatching(false) must populate per-material cache"
    );

    // Mid-frame UploadMesh re-upload to bottom-right green: ZERO mid-frame flush.
    renderer.apply(Upload::UploadMesh(
        mesh_h,
        make_rect(0.0, -1.0, 1.0, 0.0, [0.0, 1.0, 0.0, 1.0]),
    ));
    assert_eq!(renderer.submit_count(), submits_before);
    renderer.execute(vec![draw_cmd.clone()].into());
    assert_eq!(renderer.submit_count(), submits_before);

    // Mid-frame UploadMeshDeformed moves the same green vertex colors to top-right: ZERO flush.
    use crate::protocol::Vector3;
    renderer.apply(Upload::UploadMeshDeformed {
        handle: mesh_h,
        positions: vec![
            Vector3 {
                x: 0.0,
                y: 0.0,
                z: 0.5,
            },
            Vector3 {
                x: 1.0,
                y: 0.0,
                z: 0.5,
            },
            Vector3 {
                x: 1.0,
                y: 1.0,
                z: 0.5,
            },
            Vector3 {
                x: 0.0,
                y: 1.0,
                z: 0.5,
            },
        ],
        normals: vec![],
        tangents: vec![],
    });
    assert_eq!(renderer.submit_count(), submits_before);
    renderer.execute(vec![draw_cmd, Command::EndFrame].into());
    assert_eq!(
        renderer.submit_count(),
        submits_before + 1,
        "all 3 draws across UploadMesh + UploadMeshDeformed must coalesce into 1 submission"
    );
    assert!(
        !renderer.resources.mesh_buffer_pool.is_empty(),
        "retired mesh buffers must recycle into mesh_buffer_pool after submit"
    );

    let left_px = renderer.read_pixels(rt_h, [3, 8, 1, 1], false).unwrap();
    let bot_right_px = renderer.read_pixels(rt_h, [12, 3, 1, 1], false).unwrap();
    let top_right_px = renderer.read_pixels(rt_h, [12, 12, 1, 1], false).unwrap();
    assert_eq!(
        left_px,
        vec![255, 0, 0, 255],
        "first draw must keep original red geometry"
    );
    assert_eq!(
        bot_right_px,
        vec![0, 255, 0, 255],
        "second draw must render detached green geometry"
    );
    assert_eq!(
        top_right_px,
        vec![0, 255, 0, 255],
        "deformed draw must preserve static green vertex colors"
    );
}

#[test]
fn detached_mesh_controls_chained_deform_prepacked_skipped_pool_and_builtin_overrides() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir =
        std::env::temp_dir().join(format!("unbound-detached-ctrl-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    struct DirGuard(std::path::PathBuf);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = DirGuard(tmp_dir.clone());
    // Shader multiplies vertex color by `_Color` so we verify both static vertex-color
    // preservation across detached/chained/prepacked uploads AND per-draw Built-in RP
    // `MaterialPropertyBlock` `_Color` overrides on `srp_cache` hits.
    std::fs::write(
        tmp_dir.join("DetachedMeshControls.shader"),
        r#"
Shader "Tests/DetachedMeshControls" {
Properties {
    _Color ("Color", Color) = (1, 1, 1, 1)
}
SubShader {
    Pass {
        Cull Off
        ZWrite Off
        ZTest Always
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4 _Color;
        struct a2v { float4 vertex : POSITION; float4 color : COLOR; };
        struct v2f { float4 pos : SV_POSITION; float4 col : COLOR; };
        v2f vert(a2v v) {
            v2f o;
            o.pos = float4(v.vertex.xy, 0.5, 1.0);
            o.col = v.color * _Color;
            return o;
        }
        float4 frag(v2f i) : SV_Target { return i.col; }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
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

    let rt_h = 9201u64;
    let mat_h = 9202u64;
    let mesh_chain = 9203u64;
    let mesh_prepacked = 9204u64;
    let mesh_skipped = 9205u64;

    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 16,
            height: 16,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/DetachedMeshControls".into(),
            properties: vec![(
                PropName::from("_Color"),
                owned::PropertyValue::Vector([1.0, 1.0, 1.0, 1.0]),
            )],
            ..Default::default()
        },
    ));

    let make_rect = |x0: f32, y0: f32, x1: f32, y1: f32, color: [f32; 4]| {
        use crate::protocol::{SubMeshPacket, Vector3, Vector4};
        let c = Vector4 {
            x: color[0],
            y: color[1],
            z: color[2],
            w: color[3],
        };
        owned::Mesh {
            positions: vec![
                Vector3 {
                    x: x0,
                    y: y0,
                    z: 0.5,
                },
                Vector3 {
                    x: x1,
                    y: y0,
                    z: 0.5,
                },
                Vector3 {
                    x: x1,
                    y: y1,
                    z: 0.5,
                },
                Vector3 {
                    x: x0,
                    y: y1,
                    z: 0.5,
                },
            ],
            normals: vec![],
            tangents: vec![],
            uv: Default::default(),
            colors: vec![c, c, c, c],
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: vec![SubMeshPacket {
                index_start: 0,
                index_count: 6,
                topology: 0,
                base_vertex: 0,
            }],
        }
    };
    let make_prepacked = |mesh: &owned::Mesh| {
        let sections = resources::VertexSections::for_mesh(mesh);
        let mut vertex_bytes = vec![0u8; sections.total_bytes as usize];
        resources::write_mesh_soa_into(mesh, sections, &mut vertex_bytes);
        owned::PrepackedMesh {
            vertex_bytes,
            sections,
            extra_vertices: None,
            indices: mesh.indices.clone(),
            indices_u16: Vec::new(),
            index_is_u16: false,
            index_count: mesh.indices.len() as u32,
            all_positions_zero: false,
            index_pattern_tag: 0,
            indices_unchanged: false,
        }
    };
    let rect_pos = |x0: f32, y0: f32, x1: f32, y1: f32| {
        use crate::protocol::Vector3;
        vec![
            Vector3 {
                x: x0,
                y: y0,
                z: 0.5,
            },
            Vector3 {
                x: x1,
                y: y0,
                z: 0.5,
            },
            Vector3 {
                x: x1,
                y: y1,
                z: 0.5,
            },
            Vector3 {
                x: x0,
                y: y1,
                z: 0.5,
            },
        ]
    };
    let draw_mesh = |mesh: u64, properties: commands::ArenaRange| {
        Command::Draw(commands::Draw {
            mesh,
            submesh: 0,
            material: mat_h,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            properties,
            flip_winding: false,
            raw_winding: false,
            tint: commands::DrawTint::None,
        })
    };

    // Initial mesh uploads before Frame 1.
    renderer.apply(Upload::UploadMesh(
        mesh_chain,
        make_rect(-1.0, -1.0, -0.5, 0.0, [1.0, 0.0, 0.0, 1.0]),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_prepacked,
        make_rect(-1.0, 0.0, -0.5, 1.0, [1.0, 0.0, 0.0, 1.0]),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_skipped,
        make_rect(0.0, 0.0, 0.5, 1.0, [1.0, 0.0, 0.0, 1.0]),
    ));
    renderer.flush_deferred();

    // --- Frame 1: Control 1 (chained deforms B0->B1->B2), Control 2 (Draw->Deform->Prepacked),
    //     Control 3 (Draw->mismatched/empty Deform->UploadMesh) ---
    let submits_before = renderer.submit_count();
    renderer.execute(
        vec![
            Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 0,
                fixed_game_view: false,
            },
            Command::SrpBatching(false),
            Command::SetTarget {
                color: rt_h,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: commands::ArenaRange::EMPTY,
            },
            Command::Clear {
                flags: 1,
                color: [0.0, 0.0, 0.0, 1.0],
                depth: 1.0,
                stencil: 0,
            },
            draw_mesh(mesh_chain, commands::ArenaRange::EMPTY),
            draw_mesh(mesh_prepacked, commands::ArenaRange::EMPTY),
            draw_mesh(mesh_skipped, commands::ArenaRange::EMPTY),
        ]
        .into(),
    );

    // Control 1: Chained mid-frame deforms B0 -> B1 -> B2 must preserve static red vertex colors.
    renderer.apply(Upload::UploadMeshDeformed {
        handle: mesh_chain,
        positions: rect_pos(-0.5, -1.0, 0.0, 0.0),
        normals: vec![],
        tangents: vec![],
    });
    renderer.execute(vec![draw_mesh(mesh_chain, commands::ArenaRange::EMPTY)].into());
    renderer.apply(Upload::UploadMeshDeformed {
        handle: mesh_chain,
        positions: rect_pos(0.0, -1.0, 0.5, 0.0),
        normals: vec![],
        tangents: vec![],
    });
    renderer.execute(vec![draw_mesh(mesh_chain, commands::ArenaRange::EMPTY)].into());

    // Control 2 (P1 #1 regression): Draw(B0 red) -> Deform(B0->B1, queues pre_stage_mesh_copies)
    // -> UploadMeshPrepacked(blue into B1 fast-path) -> Draw(B1 blue). Stale B0 red must NOT
    // overwrite B1 blue.
    renderer.apply(Upload::UploadMeshDeformed {
        handle: mesh_prepacked,
        positions: rect_pos(-0.5, 0.0, 0.0, 1.0),
        normals: vec![],
        tangents: vec![],
    });
    let blue_mesh = make_rect(-0.5, 0.0, 0.0, 1.0, [0.0, 0.0, 1.0, 1.0]);
    renderer.apply(Upload::UploadMeshPrepacked(
        mesh_prepacked,
        make_prepacked(&blue_mesh),
    ));
    assert!(
        renderer
            .batch
            .pre_stage_mesh_copies
            .iter()
            .all(|c| c.destination != renderer.resources.meshes[&mesh_prepacked].vertex),
        "UploadMeshPrepacked fast path must prune queued pre_stage_mesh_copies for its vertex buffer"
    );
    renderer.execute(vec![draw_mesh(mesh_prepacked, commands::ArenaRange::EMPTY)].into());

    // Control 3 (P1 #2 regression): Draw(B0 red) -> mismatched & empty UploadMeshDeformed (must
    // NOT drop pending_mesh_handles) -> UploadMesh(green at right half) -> Draw(green).
    renderer.apply(Upload::UploadMeshDeformed {
        handle: mesh_skipped,
        positions: vec![],
        normals: vec![],
        tangents: vec![],
    });
    renderer.apply(Upload::UploadMeshDeformed {
        handle: mesh_skipped,
        positions: vec![
            crate::protocol::Vector3 {
                x: 0.0,
                y: 0.0,
                z: 0.5
            };
            3
        ],
        normals: vec![],
        tangents: vec![],
    });
    assert!(
        renderer.batch.pending_mesh_handles.contains(&mesh_skipped),
        "skipped/empty deform must keep mesh handle in pending_mesh_handles"
    );
    renderer.apply(Upload::UploadMesh(
        mesh_skipped,
        make_rect(0.5, 0.0, 1.0, 1.0, [0.0, 1.0, 0.0, 1.0]),
    ));
    renderer.execute(
        vec![
            draw_mesh(mesh_skipped, commands::ArenaRange::EMPTY),
            Command::EndFrame,
        ]
        .into(),
    );
    assert_eq!(
        renderer.submit_count(),
        submits_before + 1,
        "all Frame 1 draws across chained deforms, prepacked upload, and skipped deform must coalesce into 1 submit"
    );

    // Bottom half in NDC (y = -1..0 -> top-down pixel y = 12): chained deforms B0, B1, B2 all red.
    assert_eq!(
        renderer.read_pixels(rt_h, [2, 12, 1, 1], false).unwrap(),
        vec![255, 0, 0, 255],
        "chained deform draw 1 (B0) must render red"
    );
    assert_eq!(
        renderer.read_pixels(rt_h, [6, 12, 1, 1], false).unwrap(),
        vec![255, 0, 0, 255],
        "chained deform draw 2 (B1) must preserve static red vertex colors"
    );
    assert_eq!(
        renderer.read_pixels(rt_h, [10, 12, 1, 1], false).unwrap(),
        vec![255, 0, 0, 255],
        "chained deform draw 3 (B2) must preserve static red vertex colors via ordered B0->B1->B2 copies"
    );
    // Top half in NDC (y = 0..1 -> top-down pixel y = 3): prepacked control (B0 red, B1 blue)
    // and skipped-deform control (B0 red, detached UploadMesh green).
    assert_eq!(
        renderer.read_pixels(rt_h, [2, 3, 1, 1], false).unwrap(),
        vec![255, 0, 0, 255],
        "prepacked control draw 1 (B0) must keep original red"
    );
    assert_eq!(
        renderer.read_pixels(rt_h, [6, 3, 1, 1], false).unwrap(),
        vec![0, 0, 255, 255],
        "prepacked control draw 2 (B1) must render blue and not be clobbered by stale pre_stage_mesh_copies"
    );
    assert_eq!(
        renderer.read_pixels(rt_h, [10, 3, 1, 1], false).unwrap(),
        vec![255, 0, 0, 255],
        "skipped-deform control draw 1 (B0) must keep original red"
    );
    assert_eq!(
        renderer.read_pixels(rt_h, [14, 3, 1, 1], false).unwrap(),
        vec![0, 255, 0, 255],
        "skipped-deform control draw 2 must render detached green"
    );

    // --- Frame 2: Control 4 (cross-frame mesh_buffer_pool reuse + Built-in RP `srp_cache` hit
    //     with distinct per-draw MaterialPropertyBlock `_Color` overrides) ---
    let pool_before = renderer.resources.mesh_buffer_pool.len();
    assert!(
        pool_before >= 2,
        "Frame 1 must have recycled detached buffers into mesh_buffer_pool"
    );
    renderer.apply(Upload::UploadMesh(
        mesh_chain,
        make_rect(-1.0, -1.0, 0.0, 1.0, [1.0, 1.0, 1.0, 1.0]),
    ));
    let mut frame2 = CommandBatch::new();
    frame2.push(Command::BeginFrame {
        screen_width: 16,
        screen_height: 16,
        color_space: 0,
        fixed_game_view: false,
    });
    frame2.push(Command::SrpBatching(false));
    frame2.push(Command::SetTarget {
        color: rt_h,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    frame2.push(Command::Clear {
        flags: 1,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    let yellow_props = frame2.push_properties([(
        PropName::from("_Color"),
        owned::PropertyValue::Vector([1.0, 1.0, 0.0, 1.0]),
    )]);
    frame2.push(draw_mesh(mesh_chain, yellow_props));
    renderer.execute(frame2);

    // Mid-frame detach on Frame 2 must pull a recycled buffer from `mesh_buffer_pool`.
    renderer.apply(Upload::UploadMesh(
        mesh_chain,
        make_rect(0.0, -1.0, 1.0, 1.0, [1.0, 1.0, 1.0, 1.0]),
    ));
    assert!(
        renderer.resources.mesh_buffer_pool.len() < pool_before,
        "Frame 2 mid-frame detach must reuse a recycled buffer from mesh_buffer_pool"
    );

    let mut frame2_b = CommandBatch::new();
    let cyan_props = frame2_b.push_properties([(
        PropName::from("_Color"),
        owned::PropertyValue::Vector([0.0, 1.0, 1.0, 1.0]),
    )]);
    frame2_b.push(draw_mesh(mesh_chain, cyan_props));
    frame2_b.push(Command::EndFrame);
    renderer.execute(frame2_b);

    assert_eq!(
        renderer.read_pixels(rt_h, [3, 8, 1, 1], false).unwrap(),
        vec![255, 255, 0, 255],
        "Built-in RP srp_cache hit with yellow MaterialPropertyBlock override must render yellow"
    );
    assert_eq!(
        renderer.read_pixels(rt_h, [12, 8, 1, 1], false).unwrap(),
        vec![0, 255, 255, 255],
        "Built-in RP srp_cache hit with cyan MaterialPropertyBlock override + pooled mesh must render cyan"
    );
}

#[test]
fn srp_cache_map_retains_32_texture_overrides_without_thrashing() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let shader = r#"
Shader "Tests/SrpCacheManyOverrides" {
    Properties { _MainTex ("Tex", 2D) = "white" {} }
    SubShader {
        Pass {
            Tags { "LightMode" = "UniversalForward" }
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.uv = v.uv; return o; }
            float4 frag(v2f i) : SV_Target { return _MainTex.Sample(sampler_MainTex, i.uv); }
            ENDHLSL
        }
    }
}
"#;
    let dir = std::env::temp_dir().join(format!(
        "unbound-srp-cache-many-overrides-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SrpCacheManyOverrides.shader"), shader).unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let rt_h = 9001u64;
    let mesh_h = 9002u64;
    let mat_h = 9003u64;
    let v3 = |x, y, z| crate::protocol::Vector3 { x, y, z };
    let v4 = |x, y| crate::protocol::Vector4 {
        x,
        y,
        z: 0.0,
        w: 0.0,
    };
    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 8,
            height: 8,
            format: 0,
            mip_count: 1,
            data: Vec::new(),
            filter_mode: 1,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            aniso_level: 1,
            render_target: true,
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
        },
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_h,
        owned::Mesh {
            positions: vec![v3(0.0, 0.0, 0.0), v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0)],
            normals: vec![v3(0.0, 0.0, 1.0); 3],
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: [
                vec![v4(0.0, 0.0), v4(1.0, 0.0), v4(0.0, 1.0)],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            indices: vec![0, 1, 2],
            submeshes: vec![crate::protocol::SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/SrpCacheManyOverrides".into(),
            ..Default::default()
        },
    ));

    // Upload 32 distinct textures (> old 24-slot limit) bound via per-draw overrides on one material.
    let tex_base = 9100u64;
    for i in 0..32u64 {
        renderer.apply(Upload::UploadTexture(
            tex_base + i,
            owned::Texture {
                width: 1,
                height: 1,
                format: 0,
                mip_count: 1,
                data: vec![(i as u8).saturating_mul(7), 20, 40, 255],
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
            },
        ));
    }

    let draw_32 = |renderer: &mut UnityRenderer| {
        let mut batch = CommandBatch::new();
        batch.push(Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        });
        batch.push(Command::SrpBatching(true));
        batch.push(Command::SetTarget {
            color: rt_h,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        batch.push(Command::Viewport([0.0, 0.0, 1.0, 1.0]));
        let tags = batch.push_names([PropName::from("UniversalForward")]);
        batch.push(Command::PassTags(tags));
        for i in 0..32u64 {
            let props = batch.push_properties([(
                PropName::from("_MainTex"),
                owned::PropertyValue::Texture {
                    handle: tex_base + i,
                    st: [1.0, 1.0, 0.0, 0.0],
                },
            )]);
            batch.push(Command::Draw(commands::Draw {
                mesh: mesh_h,
                submesh: 0,
                material: mat_h,
                pass: -3,
                model: IDENTITY,
                color: [1.0; 4],
                tint: commands::DrawTint::None,
                properties: props,
                main_texture: 0,
                clip: None,
                flip_winding: false,
                raw_winding: false,
            }));
        }
        batch.push(Command::EndFrame);
        renderer.execute(batch);
    };

    // Frame 1 populates all 32 entries without evicting any.
    draw_32(&mut renderer);
    let cache_len = renderer.resources.materials[&mat_h].srp_cache.len();
    assert_eq!(
        cache_len, 32,
        "O(1) srp_cache map must retain all 32 per-object texture overrides without thrashing"
    );

    // Frame 2 must hit all 32 entries with zero evictions and zero new entries.
    draw_32(&mut renderer);
    assert_eq!(renderer.resources.materials[&mat_h].srp_cache.len(), 32);

    // Control: evicting texture 0 removes only its SRP cache entry, keeping the other 31 intact.
    renderer.evict_texture_groups(tex_base);
    assert_eq!(
        renderer.resources.materials[&mat_h].srp_cache.len(),
        31,
        "evicting one texture handle must drop only the affected srp_cache entry"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn material_stream_masks_tracks_unlit_vs_lit_and_clears_on_update() {
    use crate::protocol::RenderBackend;

    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let unlit_shader = r#"
Shader "Tests/UnlitStreamMask" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; float4 color : COLOR; };
            struct v2f { float4 pos : SV_POSITION; float4 col : COLOR; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.col = v.color; return o; }
            float4 frag(v2f i) : SV_Target { return i.col; }
            ENDHLSL
        }
    }
}"#;
    let lit_shader = r#"
Shader "Tests/LitStreamMask" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; float3 normal : NORMAL; };
            struct v2f { float4 pos : SV_POSITION; float3 n : TEXCOORD0; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.n = v.normal; return o; }
            float4 frag(v2f i) : SV_Target { return float4(i.n * 0.5 + 0.5, 1.0); }
            ENDHLSL
        }
    }
}"#;

    let dir = std::env::temp_dir().join(format!("unbound_stream_mask_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let _cleanup = ScopedTempDir(dir.clone());
    std::fs::write(dir.join("UnlitStreamMask.shader"), unlit_shader).unwrap();
    std::fs::write(dir.join("LitStreamMask.shader"), lit_shader).unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );
    let (rt_h, mesh_h, mat_unlit, mat_lit) = (501u64, 502u64, 503u64, 504u64);
    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 8,
            height: 8,
            format: 0,
            mip_count: 1,
            data: Vec::new(),
            filter_mode: 1,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            aniso_level: 1,
            render_target: true,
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
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_unlit,
        owned::Material {
            shader: "Tests/UnlitStreamMask".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_lit,
        owned::Material {
            shader: "Tests/LitStreamMask".into(),
            ..Default::default()
        },
    ));

    let masks = renderer.material_stream_masks();
    let backend = crate::backend::GpuBackend::new();
    backend.install(renderer);
    let draw = |materials: &[u64]| {
        // Use the batch packer's actual backend decision. Missing normals would bind
        // the default -Z instead of the particle's +Z.
        let normals = [[0.0, 0.0, 1.0]; 4];
        let keep = backend.material_needs_normal_tangent(materials[0]);
        backend.upload_mesh_prepacked(
            mesh_h,
            owned::pack_particle_mesh_soa(
                &[[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]],
                if keep { &normals } else { &[] },
                &[],
                &[[255; 4]; 4],
                [&[]; 8],
                &[0, 1, 2, 0, 2, 3],
                6,
            ),
        );
        let mut batch = CommandBatch::new();
        batch.push(Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        });
        batch.push(Command::SetTarget {
            color: rt_h,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        batch.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
        batch.push(Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        });
        for &mat in materials {
            batch.push(Command::Draw(commands::Draw {
                mesh: mesh_h,
                submesh: 0,
                material: mat,
                pass: 0,
                model: IDENTITY,
                color: [1.0; 4],
                tint: commands::DrawTint::None,
                properties: commands::ArenaRange::EMPTY,
                main_texture: 0,
                clip: None,
                flip_winding: false,
                raw_winding: false,
            }));
        }
        batch.push(Command::EndFrame);
        backend.submit_commands(batch);

        backend.read_pixels(rt_h, [0, 0, 8, 8], false).unwrap()
    };
    let assert_center_normal = |pixels: &[u8], blue: u8| {
        let center = &pixels[4 * (4 * 8 + 4)..][..4];
        // The zero X/Y components encode to 0.5, halfway between two UNORM8 values.
        assert!(
            matches!(&center[..2], [127..=128, 127..=128]),
            "unexpected encoded normal {center:?}"
        );
        assert_eq!(&center[2..], &[blue, 255]);
    };
    let lit_pixels = draw(&[mat_unlit, mat_lit]);
    assert_center_normal(&lit_pixels, 255);
    {
        let guard = masks.read().unwrap();
        let unlit_mask = *guard
            .get(&mat_unlit)
            .expect("unlit material stream mask must be published after draw");
        let lit_mask = *guard
            .get(&mat_lit)
            .expect("lit material stream mask must be published after draw");
        assert_eq!(
            unlit_mask & crate::resources::VERTEX_STREAM_NT,
            0,
            "unlit shader must not request VERTEX_STREAM_NT (mask={unlit_mask:#x})"
        );
        assert_ne!(
            lit_mask & crate::resources::VERTEX_STREAM_NT,
            0,
            "lit normal-reading shader must request VERTEX_STREAM_NT (mask={lit_mask:#x})"
        );
    }

    assert!(!backend.material_needs_normal_tangent(mat_unlit));
    // Packing again with the published unlit mask drops the normal. The lit
    // pass now sees the -Z fallback, exactly the failure a stale mask would cause.
    assert_center_normal(&draw(&[mat_unlit, mat_lit]), 0);

    // Same name and material handle, only the shader source changes. The first
    // packing decision precedes publication of any mask from the new programs.
    std::fs::write(
        dir.join("UnlitStreamMask.shader"),
        lit_shader.replace("Tests/LitStreamMask", "Tests/UnlitStreamMask"),
    )
    .unwrap();
    backend.invalidate_shaders();
    let empty_after_reload = masks.read().unwrap().is_empty();
    for frame in ["first", "second"] {
        let pixels = draw(&[mat_unlit]);
        super::tests_perf::assert_pixels_exact_with_tiles(&pixels, &lit_pixels, 8, 8, 2, frame);
        assert!(backend.material_needs_normal_tangent(mat_unlit));
        assert_ne!(
            masks.read().unwrap()[&mat_unlit] & crate::resources::VERTEX_STREAM_NT,
            0
        );
    }
    assert!(empty_after_reload);

    // Control: changing a material's shader also invalidates its cached mask.
    backend.update_material(
        mat_unlit,
        owned::Material {
            shader: "Tests/LitStreamMask".into(),
            ..Default::default()
        },
    );
    backend.flush();
    assert!(
        !masks.read().unwrap().contains_key(&mat_unlit),
        "updating a material must clear its published vertex stream mask"
    );
    // A render pipeline switch also reselects every material's SubShader.
    draw(&[mat_lit]);
    assert!(masks.read().unwrap().contains_key(&mat_lit));
    let mut batch = CommandBatch::new();
    batch.push(Command::RenderPipeline(PropName::intern(
        "UniversalPipeline",
    )));
    backend.submit_commands(batch);
    backend.flush();
    assert!(masks.read().unwrap().is_empty());
}

#[test]
fn prepacked_compact_unorm8_u16_and_default_nt_fallback_renders_expected_pixels() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let unlit_color_shader = r#"
Shader "Tests/CompactPrepackedUnlit" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; float4 color : COLOR; };
            struct v2f { float4 pos : SV_POSITION; float4 col : COLOR; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.col = v.color; return o; }
            float4 frag(v2f i) : SV_Target { return i.col; }
            ENDHLSL
        }
    }
}"#;
    let lit_nt_shader = r#"
Shader "Tests/CompactPrepackedLitNT" {
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; float3 normal : NORMAL; float4 color : COLOR; };
            struct v2f { float4 pos : SV_POSITION; float3 n : TEXCOORD0; float4 col : COLOR; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.n = v.normal; o.col = v.color; return o; }
            float4 frag(v2f i) : SV_Target { return float4(abs(i.n.z) * i.col.r, i.col.g, i.col.b, 1.0); }
            ENDHLSL
        }
    }
}"#;

    let dir = std::env::temp_dir().join(format!(
        "unbound_compact_prepacked_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("CompactPrepackedUnlit.shader"), unlit_color_shader).unwrap();
    std::fs::write(dir.join("CompactPrepackedLitNT.shader"), lit_nt_shader).unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let (rt_unlit, rt_lit, mesh_h, mat_unlit, mat_lit) = (601u64, 602u64, 603u64, 604u64, 605u64);
    for rt in [rt_unlit, rt_lit] {
        renderer.apply(Upload::UploadTexture(
            rt,
            owned::Texture {
                width: 8,
                height: 8,
                format: 0,
                mip_count: 1,
                data: Vec::new(),
                filter_mode: 1,
                wrap_u: 1,
                wrap_v: 1,
                wrap_w: 1,
                aniso_level: 1,
                render_target: true,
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
            },
        ));
    }

    // Build a compact prepacked mesh: color_unorm8=true, index_is_u16=true, omitted normals/tangents.
    let positions = [[-1.0f32, -1.0, 0.0], [3.0, -1.0, 0.0], [-1.0, 3.0, 0.0]];
    let colors = [[255u8, 0, 128, 255]; 3];
    let empty_uvs: [&[[f32; 4]]; 8] = [&[]; 8];
    let indices = [0i32, 1, 2];
    let prepacked = owned::pack_particle_mesh_soa(
        &positions,
        &[],
        &[],
        &colors,
        empty_uvs,
        &indices,
        indices.len(),
    );
    assert!(prepacked.sections.color_unorm8);
    assert!(prepacked.index_is_u16);
    assert!(!prepacked.sections.has_nt());
    renderer.apply(Upload::UploadMeshPrepacked(mesh_h, prepacked));
    renderer.apply(Upload::UpdateMaterial(
        mat_unlit,
        owned::Material {
            shader: "Tests/CompactPrepackedUnlit".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_lit,
        owned::Material {
            shader: "Tests/CompactPrepackedLitNT".into(),
            ..Default::default()
        },
    ));

    let mut batch = CommandBatch::new();
    batch.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 8,
        color_space: 0,
        fixed_game_view: false,
    });
    for (rt, mat) in [(rt_unlit, mat_unlit), (rt_lit, mat_lit)] {
        batch.push(Command::SetTarget {
            color: rt,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        batch.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
        batch.push(Command::Draw(commands::Draw {
            mesh: mesh_h,
            submesh: 0,
            material: mat,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
            main_texture: 0,
            clip: None,
            flip_winding: false,
            raw_winding: false,
        }));
    }
    batch.push(Command::EndFrame);
    renderer.execute(batch);

    let px_unlit = renderer.read_pixels(rt_unlit, [4, 4, 1, 1], false).unwrap();
    assert_eq!(
        px_unlit,
        vec![255, 0, 128, 255],
        "Unorm8x4 + u16 compact prepacked mesh must render exact vertex colors"
    );
    // Control: lit shader sampling NORMAL on a !has_nt() mesh binds shared default_nt (normal=(0,0,1)).
    let px_lit = renderer.read_pixels(rt_lit, [4, 4, 1, 1], false).unwrap();
    assert_eq!(
        px_lit,
        vec![255, 0, 128, 255],
        "Lit shader on a !has_nt() mesh must bind default_nt with unit +Z normal"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clean_depth_element_srp_cache_invalidates_on_mark_depth_dirty_without_set_target() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let shader = r#"
Shader "Tests/SampleDepthSrpCache" {
    Properties { _DepthTex ("Depth", 2D) = "white" {} }
    SubShader {
        Pass {
            Tags { "LightMode" = "UniversalForward" }
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _DepthTex;
            SamplerState sampler_DepthTex;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.uv = v.uv; return o; }
            float4 frag(v2f i) : SV_Target {
                float d = _DepthTex.Sample(sampler_DepthTex, i.uv).r;
                return float4(d, d, d, 1.0);
            }
            ENDHLSL
        }
    }
}"#;

    let dir = std::env::temp_dir().join(format!(
        "unbound_depth_dirty_srp_cache_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SampleDepthSrpCache.shader"), shader).unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let (rt_out, rt_depth, mesh_h, mat_h) = (701u64, 702u64, 703u64, 704u64);
    let v3 = |x, y, z| crate::protocol::Vector3 { x, y, z };
    let v4 = |x, y| crate::protocol::Vector4 {
        x,
        y,
        z: 0.0,
        w: 0.0,
    };
    renderer.apply(Upload::UploadTexture(
        rt_out,
        owned::Texture {
            width: 8,
            height: 8,
            format: 0,
            mip_count: 1,
            data: Vec::new(),
            filter_mode: 0,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            aniso_level: 1,
            render_target: true,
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
        },
    ));
    renderer.apply(Upload::UploadTexture(
        rt_depth,
        owned::Texture {
            width: 8,
            height: 8,
            format: 5, // Depth-only render texture
            mip_count: 1,
            data: Vec::new(),
            filter_mode: 0,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            aniso_level: 1,
            render_target: true,
            random_write: false,
            auto_generate_mips: false,
            defer_mips: false,
            retain_resolve: false,
            bind_ms: false,
            depth_compare: None,
            samples: 1,
            depth_bits: 24,
            layers: 1,
            dimension: 2,
            logical: None,
            screen_order: false,
            blue_first: false,
            packed: 0,
        },
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_h,
        owned::Mesh {
            positions: vec![v3(-1.0, -1.0, 0.0), v3(3.0, -1.0, 0.0), v3(-1.0, 3.0, 0.0)],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: [
                vec![v4(0.0, 0.0), v4(2.0, 0.0), v4(0.0, 2.0)],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            indices: vec![0, 1, 2],
            submeshes: vec![crate::protocol::SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/SampleDepthSrpCache".into(),
            properties: vec![(
                PropName::from("_DepthTex"),
                owned::PropertyValue::Texture {
                    handle: rt_depth | handle::DEPTH_ELEMENT,
                    st: [1.0, 1.0, 0.0, 0.0],
                },
            )],
            ..Default::default()
        },
    ));

    // Step 1: Clear rt_depth to 0.25, then draw into rt_out twice so draw #1 refreshes depth_copy
    // and draw #2 populates srp_cache with clean depth_copy.
    let mut b1 = CommandBatch::new();
    b1.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 8,
        color_space: 0,
        fixed_game_view: false,
    });
    b1.push(Command::SrpBatching(true));
    b1.push(Command::SetTarget {
        color: rt_depth,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b1.push(Command::Clear {
        flags: 2,
        color: [0.0; 4],
        depth: 0.25,
        stencil: 0,
    });
    b1.push(Command::SetTarget {
        color: rt_out,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b1.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    let tags = b1.push_names([PropName::from("UniversalForward")]);
    b1.push(Command::PassTags(tags));
    for _ in 0..2 {
        b1.push(Command::Draw(commands::Draw {
            mesh: mesh_h,
            submesh: 0,
            material: mat_h,
            pass: -3,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
            main_texture: 0,
            clip: None,
            flip_winding: false,
            raw_winding: false,
        }));
    }
    b1.push(Command::EndFrame);
    renderer.execute(b1);

    assert!(
        renderer.resources.materials[&mat_h].srp_cache.len() > 0,
        "clean Element::Depth draw must populate srp_cache"
    );
    assert!(
        !renderer.resources.textures[&rt_depth].depth_copy_dirty,
        "depth_copy must be clean after sampling"
    );

    // Step 2: Dirty rt_depth via mark_depth_dirty WITHOUT changing SetTarget (mirrors CopyTexture/DepthBlit).
    let gen_before = renderer.targets.target_generation;
    renderer.mark_depth_dirty(rt_depth);
    assert_ne!(
        renderer.targets.target_generation, gen_before,
        "mark_depth_dirty on a clean texture with depth_copy must bump target_generation so srp_cache/fast_texture_bgs re-check depth_copy_dirty"
    );
    assert!(renderer.resources.textures[&rt_depth].depth_copy_dirty);

    // Step 3: Draw again on the same bound target without BeginFrame/SetTarget — only
    // mark_depth_dirty bumped target_generation, so the draw must miss srp_cache once and
    // refresh depth_copy.
    let mut b2 = CommandBatch::new();
    b2.push(Command::SrpBatching(true));
    let tags2 = b2.push_names([PropName::from("UniversalForward")]);
    b2.push(Command::PassTags(tags2));
    b2.push(Command::Draw(commands::Draw {
        mesh: mesh_h,
        submesh: 0,
        material: mat_h,
        pass: -3,
        model: IDENTITY,
        color: [1.0; 4],
        tint: commands::DrawTint::None,
        properties: commands::ArenaRange::EMPTY,
        main_texture: 0,
        clip: None,
        flip_winding: false,
        raw_winding: false,
    }));
    b2.push(Command::EndFrame);
    renderer.execute(b2);
    assert!(
        !renderer.resources.textures[&rt_depth].depth_copy_dirty,
        "next draw after mark_depth_dirty without SetTarget must miss cache once and refresh depth_copy"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compact_mesh_renders_defaults_aliased_uvs_and_deform_nt_upgrade_on_gpu() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound_compact_vtx_gpu_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(
        tmp_dir.join("CompactVtx.shader"),
        r#"
Shader "Tests/CompactVtx" {
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        struct appdata {
            float4 vertex : POSITION;
            float3 normal : NORMAL;
            float4 tangent : TANGENT;
            float4 color : COLOR;
            float4 uv0 : TEXCOORD0;
            float4 uv1 : TEXCOORD1;
            float4 uv2 : TEXCOORD2;
            float4 uv3 : TEXCOORD3;
        };
        struct v2f {
            float4 pos : SV_POSITION;
            float4 outColor : COLOR;
        };
        v2f vert(appdata v) {
            v2f o;
            o.pos = v.vertex;
            o.outColor = float4(
                v.color.r * v.uv1.x,
                saturate(-v.normal.z) * v.uv2.x,
                v.tangent.x * v.uv3.x,
                v.color.a
            );
            return o;
        }
        float4 frag(v2f i) : SV_Target { return i.outColor; }
        ENDHLSL
    }
}
}
"#,
    )
    .unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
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

    use crate::protocol::{SubMeshPacket, Vector3, Vector4};
    let rt_h = 9301u64;
    let mat_h = 9302u64;
    let mesh_uv0_h = 9303u64;
    let mesh_pos_only_h = 9304u64;

    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 16,
            height: 16,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/CompactVtx".into(),
            ..Default::default()
        },
    ));

    let quad_pos = |x0: f32, x1: f32| {
        vec![
            Vector3 {
                x: x0,
                y: -1.0,
                z: 0.5,
            },
            Vector3 {
                x: x1,
                y: -1.0,
                z: 0.5,
            },
            Vector3 {
                x: x1,
                y: 1.0,
                z: 0.5,
            },
            Vector3 {
                x: x0,
                y: 1.0,
                z: 0.5,
            },
        ]
    };
    let sub = vec![SubMeshPacket {
        index_start: 0,
        index_count: 6,
        base_vertex: 0,
        topology: 0,
    }];

    // Mesh 1 (left half): positions + UV0=(1,0,0,0) only. No colors, no normals/tangents, no UV1..3.
    let mut uv_left: [Vec<Vector4>; 8] = Default::default();
    uv_left[0] = vec![
        Vector4 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
            w: 0.0
        };
        4
    ];
    renderer.apply(Upload::UploadMesh(
        mesh_uv0_h,
        owned::Mesh {
            positions: quad_pos(-1.0, 0.0),
            normals: vec![],
            tangents: vec![],
            colors: vec![],
            uv: uv_left,
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: sub.clone(),
        },
    ));
    // Mesh 2 (right half): positions only. No UV0..3, no colors, no normals/tangents.
    renderer.apply(Upload::UploadMesh(
        mesh_pos_only_h,
        owned::Mesh {
            positions: quad_pos(0.0, 1.0),
            normals: vec![],
            tangents: vec![],
            colors: vec![],
            uv: Default::default(),
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: sub,
        },
    ));
    renderer.flush_deferred();

    // Verify compact GPU vertex sections omit absent optional channels.
    let sec_uv0 = renderer.resources.meshes[&mesh_uv0_h].sections;
    assert_eq!(sec_uv0.total_bytes, 4 * 12 + 4 * 16); // 112 B vs 480 B full
    assert!(!sec_uv0.has_nt() && !sec_uv0.has_color());
    assert_eq!(sec_uv0.uv1_offset, sec_uv0.uv0_offset);
    let sec_pos = renderer.resources.meshes[&mesh_pos_only_h].sections;
    assert_eq!(sec_pos.total_bytes, 4 * 12); // 48 B vs 480 B full
    assert!(!sec_pos.has_uv0() && !sec_pos.has_nt() && !sec_pos.has_color());

    let make_draw = |mesh: u64| {
        Command::Draw(commands::Draw {
            mesh,
            submesh: 0,
            material: mat_h,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            properties: commands::ArenaRange::EMPTY,
            flip_winding: false,
            raw_winding: false,
            tint: commands::DrawTint::None,
        })
    };

    let mut frame1 = CommandBatch::new();
    frame1.push(Command::BeginFrame {
        screen_width: 16,
        screen_height: 16,
        color_space: 0,
        fixed_game_view: false,
    });
    frame1.push(Command::SetTarget {
        color: rt_h,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    frame1.push(Command::Clear {
        flags: 1,
        color: [0.25, 0.25, 0.25, 0.0],
        depth: 1.0,
        stencil: 0,
    });
    frame1.push(make_draw(mesh_uv0_h));
    frame1.push(make_draw(mesh_pos_only_h));
    frame1.push(Command::EndFrame);
    renderer.execute(frame1);

    // Left half: white color (1) * aliased uv1 (1), default normal -(-1) * aliased uv2 (1),
    // default tangent (1) * aliased uv3 (1), white alpha (1) => [255, 255, 255, 255].
    assert_eq!(
        renderer.read_pixels(rt_h, [4, 8, 1, 1], false).unwrap(),
        vec![255, 255, 255, 255],
        "compact uv0-only mesh must read default white color, default NT, and hardware-aliased UV1..3"
    );
    // Right half: absent UV0..3 reads 0, absent color.a reads 1 => [0, 0, 0, 255].
    assert_eq!(
        renderer.read_pixels(rt_h, [12, 8, 1, 1], false).unwrap(),
        vec![0, 0, 0, 255],
        "position-only mesh must read zero UV0..3 and default white alpha"
    );

    // Deform mesh_uv0_h (which had NO NT section) with custom normals [0, 0, +1] -> must upgrade
    // sections to include NT while preserving UV0, changing G channel from 255 -> 0!
    renderer.apply(Upload::UploadMeshDeformed {
        handle: mesh_uv0_h,
        positions: quad_pos(-1.0, 0.0),
        normals: vec![
            Vector3 {
                x: 0.0,
                y: 0.0,
                z: 1.0
            };
            4
        ],
        tangents: vec![],
    });
    let mut frame2 = CommandBatch::new();
    frame2.push(Command::BeginFrame {
        screen_width: 16,
        screen_height: 16,
        color_space: 0,
        fixed_game_view: false,
    });
    frame2.push(Command::SetTarget {
        color: rt_h,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    frame2.push(Command::Clear {
        flags: 1,
        color: [0.0, 0.0, 0.0, 0.0],
        depth: 1.0,
        stencil: 0,
    });
    frame2.push(make_draw(mesh_uv0_h));
    frame2.push(Command::EndFrame);
    renderer.execute(frame2);

    assert!(renderer.resources.meshes[&mesh_uv0_h].sections.has_nt());
    assert_eq!(
        renderer.read_pixels(rt_h, [4, 8, 1, 1], false).unwrap(),
        vec![255, 0, 255, 255],
        "UploadMeshDeformed upgrading a no-NT compact mesh must preserve UV0 and apply new normals"
    );

    // Control: `Command::MeshBuffers` promotes a compact UV0-only mesh to a full 7-section layout
    // while preserving UV0 and initializing default NT & white Color, and repeated binds on a
    // 0-vertex mesh never reallocate its GPU vertex buffer.
    let mesh_mb_h = 9003u64;
    let mesh_empty_h = 9004u64;
    let src_buf_h = 9101u64;
    let mut uv_mb: [Vec<Vector4>; 8] = Default::default();
    uv_mb[0] = vec![
        Vector4 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        };
        4
    ];
    let mb_pos = quad_pos(-1.0, 0.0);
    renderer.apply(Upload::UploadMesh(
        mesh_mb_h,
        owned::Mesh {
            positions: mb_pos.clone(),
            normals: vec![],
            tangents: vec![],
            colors: vec![],
            uv: uv_mb,
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: vec![SubMeshPacket {
                index_start: 0,
                index_count: 6,
                base_vertex: 0,
                topology: 0,
            }],
        },
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_empty_h,
        owned::Mesh {
            positions: vec![],
            normals: vec![],
            tangents: vec![],
            colors: vec![],
            uv: Default::default(),
            indices: vec![],
            submeshes: vec![],
        },
    ));
    renderer.flush_deferred();

    assert!(!renderer.resources.meshes[&mesh_mb_h].sections.is_full());
    let empty_buf_before = renderer.resources.meshes[&mesh_empty_h].vertex.clone();

    let mut frame3 = CommandBatch::new();
    frame3.push(Command::BeginFrame {
        screen_width: 16,
        screen_height: 16,
        color_space: 0,
        fixed_game_view: false,
    });
    let mut pos_bytes = Vec::with_capacity(4 * 12);
    for p in &mb_pos {
        pos_bytes.extend_from_slice(&p.x.to_le_bytes());
        pos_bytes.extend_from_slice(&p.y.to_le_bytes());
        pos_bytes.extend_from_slice(&p.z.to_le_bytes());
    }
    frame3.push(Command::CreateBuffer {
        handle: src_buf_h,
        size: pos_bytes.len() as u64,
        usage: commands::buffer::VERTEX | commands::buffer::STRUCTURED,
    });
    let pos_data = frame3.push_bytes(&pos_bytes);
    frame3.push(Command::BufferData {
        handle: src_buf_h,
        offset: 0,
        data: pos_data,
    });
    frame3.push(Command::MeshBuffers(Box::new(commands::MeshBuffers {
        mesh: mesh_mb_h,
        source_slot: 0,
        vertex_mask: 1,
        vertices: 4,
        streams: [(src_buf_h, 12), (0, 0), (0, 0), (0, 0)],
        attributes: vec![[0, 0, 3, 0]],
        indices: 0,
        index_size: 4,
        index_count: 0,
        submeshes: vec![],
    })));
    frame3.push(Command::MeshBuffers(Box::new(commands::MeshBuffers {
        mesh: mesh_empty_h,
        source_slot: 0,
        vertex_mask: 1,
        vertices: 0,
        streams: [(src_buf_h, 12), (0, 0), (0, 0), (0, 0)],
        attributes: vec![[0, 0, 3, 0]],
        indices: 0,
        index_size: 4,
        index_count: 0,
        submeshes: vec![],
    })));
    frame3.push(Command::SetTarget {
        color: rt_h,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    frame3.push(Command::Clear {
        flags: 1,
        color: [0.0, 0.0, 0.0, 0.0],
        depth: 1.0,
        stencil: 0,
    });
    frame3.push(make_draw(mesh_mb_h));
    frame3.push(Command::EndFrame);
    renderer.execute(frame3);

    assert!(
        renderer.resources.meshes[&mesh_mb_h].sections.is_full(),
        "Command::MeshBuffers must promote a compact mesh to full 7-section layout"
    );
    assert_eq!(
        renderer.resources.meshes[&mesh_empty_h].vertex, empty_buf_before,
        "Command::MeshBuffers on a 0-vertex mesh must not reallocate its vertex buffer"
    );
    assert_eq!(
        renderer.read_pixels(rt_h, [4, 8, 1, 1], false).unwrap(),
        vec![255, 255, 255, 255],
        "promoted compact mesh must preserve UV0 and default NT/white Color after MeshBuffers bind"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn draw_index_ranges_multi_draw_skips_gap_and_renders_both_disjoint_ranges() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound-draw-index-ranges-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(
        tmp_dir.join("MultiDrawVertexColor.shader"),
        r#"Shader "Tests/MultiDrawVertexColor" {
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        struct appdata { float4 vertex : POSITION; float4 color : COLOR; };
        struct v2f { float4 pos : SV_POSITION; float4 color : COLOR; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.color = v.color; return o; }
        float4 frag(v2f i) : SV_Target { return i.color; }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();

    let shader_settings = unbound_shaders::Settings {
        unity_version: 6000071,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(shader_settings));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let mesh_h = 9801u64;
    let mat_h = 9802u64;
    let rt_h = 9803u64;

    // 3 disjoint quads across X: left [-1..-0.4] (red), middle [-0.3..0.3] (green, culled gap),
    // right [0.4..1.0] (blue). Index ranges: [0..6] left, [6..12] middle gap, [12..18] right.
    let quad_verts = |x0: f32, x1: f32, c: [u8; 4]| {
        (
            [
                [x0, -1.0f32, 0.0],
                [x1, -1.0, 0.0],
                [x1, 1.0, 0.0],
                [x0, 1.0, 0.0],
            ],
            [c; 4],
        )
    };
    let (p0, c0) = quad_verts(-1.0, -0.4, [255, 0, 0, 255]);
    let (p1, c1) = quad_verts(-0.3, 0.3, [0, 255, 0, 255]);
    let (p2, c2) = quad_verts(0.4, 1.0, [0, 0, 255, 255]);
    let mut positions = Vec::with_capacity(12);
    positions.extend_from_slice(&p0);
    positions.extend_from_slice(&p1);
    positions.extend_from_slice(&p2);
    let mut colors = Vec::with_capacity(12);
    colors.extend_from_slice(&c0);
    colors.extend_from_slice(&c1);
    colors.extend_from_slice(&c2);
    let indices = [
        0i32, 1, 2, 0, 2, 3, // left (0..6)
        4, 5, 6, 4, 6, 7, // middle gap (6..12)
        8, 9, 10, 8, 10, 11, // right (12..18)
    ];
    let prepacked =
        owned::pack_particle_mesh_soa(&positions, &[], &[], &colors, [&[]; 8], &indices, 18);

    renderer.apply(Upload::UploadMeshPrepacked(mesh_h, prepacked));
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/MultiDrawVertexColor".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 30,
            height: 10,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));

    // Encode via binary stream so DrawIndexRanges decode + multi-draw execution are both verified.
    let mut src_batch = commands::CommandBatch::default();
    src_batch.push(Command::SetTarget {
        color: rt_h,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    src_batch.push(Command::Clear {
        flags: 1,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    src_batch.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    let r = src_batch.push_visible(&[0u32, 6, 12, 6]);
    src_batch.push(Command::DrawIndexRanges { ranges: r });
    src_batch.push(Command::Draw(commands::Draw {
        mesh: mesh_h,
        submesh: 0,
        material: mat_h,
        pass: -1,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    }));
    let mut w = commands::Writer::default();
    w.write_batch(&src_batch);
    let decoded = commands::parse(&w.bytes).expect("decode DrawIndexRanges");
    renderer.frame.frame_stats = Default::default();
    renderer.execute(decoded);
    renderer.flush_deferred();

    assert_eq!(renderer.frame.frame_stats.draw_calls, 1);
    assert_eq!(renderer.frame.frame_stats.triangles, 4);
    assert_eq!(
        renderer.read_pixels(rt_h, [4, 5, 1, 1], false).unwrap(),
        vec![255, 0, 0, 255],
        "first range (left red quad) must render"
    );
    assert_eq!(
        renderer.read_pixels(rt_h, [15, 5, 1, 1], false).unwrap(),
        vec![0, 0, 0, 255],
        "omitted gap range (middle green quad) must NOT render"
    );
    assert_eq!(
        renderer.read_pixels(rt_h, [26, 5, 1, 1], false).unwrap(),
        vec![0, 0, 255, 255],
        "second range (right blue quad) must render"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn empty_tagged_passes_skip_fast_path_and_invalidate_on_shader_update() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound-empty-tagged-pass-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(
        tmp_dir.join("ForwardOnly.shader"),
        r#"Shader "Tests/ForwardOnly" {
SubShader {
    Pass {
        Tags { "LightMode" = "UniversalForward" }
        Cull Off ZTest Always ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
        float4 frag(v2f i) : SV_Target { return float4(1, 0, 0, 1); }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("WithShadow.shader"),
        r#"Shader "Tests/WithShadow" {
SubShader {
    Pass {
        Tags { "LightMode" = "ShadowCaster" }
        Cull Off ZTest Always ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
        float4 frag(v2f i) : SV_Target { return float4(0, 1, 0, 1); }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();

    let shader_settings = unbound_shaders::Settings {
        unity_version: 6000071,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(shader_settings));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let mesh_h = 9901u64;
    let mat_h = 9902u64;
    let rt_h = 9903u64;
    let positions = [[-1.0f32, -1.0, 0.0], [3.0, -1.0, 0.0], [-1.0, 3.0, 0.0]];
    let indices = [0i32, 1, 2];
    renderer.apply(Upload::UploadMeshPrepacked(
        mesh_h,
        owned::pack_particle_mesh_soa(&positions, &[], &[], &[], [&[]; 8], &indices, 3),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/ForwardOnly".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 8,
            height: 8,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));

    let make_tagged_batch = |tag: &str| {
        let mut b = commands::CommandBatch::default();
        b.push(Command::SetTarget {
            color: rt_h,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        b.push(Command::Clear {
            flags: 1,
            color: [0.0, 0.0, 0.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        b.push(Command::Camera {
            view: IDENTITY,
            projection: IDENTITY,
            clip_planes: Some([0.1, 100.0]),
            flags: 0,
        });
        let tags = b.push_names([PropName::intern(tag)]);
        b.push(Command::PassTags(tags));
        b.push(Command::Draw(commands::Draw {
            mesh: mesh_h,
            submesh: 0,
            material: mat_h,
            pass: -3,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            properties: commands::ArenaRange::EMPTY,
            flip_winding: false,
            raw_winding: false,
            tint: commands::DrawTint::None,
        }));
        b
    };

    // 1. First ShadowCaster tagged draw misses once and records empty_tagged_passes.
    renderer.execute(make_tagged_batch("ShadowCaster"));
    renderer.flush_deferred();
    let shadow_tags_id = renderer.shader_state.pass_tags_id;
    assert!(
        renderer.resources.materials[&mat_h]
            .empty_tagged_passes
            .contains(&shadow_tags_id),
        "0-pass tagged draw must populate empty_tagged_passes"
    );
    assert_eq!(
        renderer.read_pixels(rt_h, [4, 4, 1, 1], false).unwrap(),
        vec![0, 0, 0, 255]
    );

    // 2. Interleave a UniversalForward draw (overwrites single-slot `tagged_passes`), then repeat
    //    ShadowCaster: empty_tagged_passes must still skip immediately without missing.
    renderer.execute(make_tagged_batch("UniversalForward"));
    renderer.flush_deferred();
    assert_eq!(
        renderer.read_pixels(rt_h, [4, 4, 1, 1], false).unwrap(),
        vec![255, 0, 0, 255]
    );
    assert!(
        renderer.resources.materials[&mat_h]
            .empty_tagged_passes
            .contains(&shadow_tags_id)
    );

    // 3. Control: updating material to a shader with a ShadowCaster pass clears empty_tagged_passes
    //    and renders green.
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/WithShadow".into(),
            ..Default::default()
        },
    ));
    assert!(
        renderer.resources.materials[&mat_h]
            .empty_tagged_passes
            .is_empty()
    );
    renderer.execute(make_tagged_batch("ShadowCaster"));
    renderer.flush_deferred();
    assert_eq!(
        renderer.read_pixels(rt_h, [4, 4, 1, 1], false).unwrap(),
        vec![0, 255, 0, 255]
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn state_override_hash_separates_distinct_overrides_in_srp_cache() {
    let ov_a = commands::StateOverride {
        mask: commands::state_mask::DEPTH,
        blend: [0; 7],
        cull: 0,
        offset_units: 0,
        offset_factor: 0.0,
        conservative: false,
        zwrite: false,
        ztest: 4,
        stencil_enabled: false,
        stencil_ref: 0,
        stencil_read_mask: 0xFF,
        stencil_write_mask: 0xFF,
        stencil: [0; 8],
    };
    let ov_b = commands::StateOverride { ztest: 8, ..ov_a };
    let h_none = state_override_hash(None);
    let h_a = state_override_hash(Some(&ov_a));
    let h_b = state_override_hash(Some(&ov_b));
    assert_eq!(h_none, 0);
    assert_ne!(h_a, 0);
    assert_ne!(h_b, 0);
    assert_ne!(
        h_a, h_b,
        "distinct StateOverrides must produce distinct SrpCacheKey hashes"
    );
}

#[test]
fn detached_shared_index_buffer_does_not_corrupt_earlier_draw_on_subsequent_index_write() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound-shared-idx-detach-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(
        tmp_dir.join("SharedIdxVertexColor.shader"),
        r#"Shader "Tests/SharedIdxVertexColor" {
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        struct appdata { float4 vertex : POSITION; float4 color : COLOR; };
        struct v2f { float4 pos : SV_POSITION; float4 color : COLOR; };
        v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.color = v.color; return o; }
        float4 frag(v2f i) : SV_Target { return i.color; }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();

    let shader_settings = unbound_shaders::Settings {
        unity_version: 6000071,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(shader_settings));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let rt_h = 8801u64;
    let mat_h = 8802u64;
    let mesh_h = 8803u64;
    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 8,
            height: 8,
            render_target: true,
            samples: 1,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/SharedIdxVertexColor".into(),
            ..Default::default()
        },
    ));

    // Left half quad [-1..0] in red (verts 0..4), right half quad [0..1] in green (verts 4..8).
    let positions: [[f32; 3]; 8] = [
        [-1.0, -1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0],
        [-1.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [1.0, -1.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let colors: [[u8; 4]; 8] = [
        [255, 0, 0, 255],
        [255, 0, 0, 255],
        [255, 0, 0, 255],
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 255, 0, 255],
        [0, 255, 0, 255],
        [0, 255, 0, 255],
    ];
    let make_prepacked = |indices: &[i32], tag: u64, unchanged: bool| {
        let mut p =
            owned::pack_particle_mesh_soa(&positions, &[], &[], &colors, [&[]; 8], indices, 6);
        p.index_pattern_tag = tag;
        p.indices_unchanged = unchanged;
        p
    };

    // 1. Initial upload with red left-quad indices [0,1,2,0,2,3] and pattern tag 1.
    renderer.apply(Upload::UploadMeshPrepacked(
        mesh_h,
        make_prepacked(&[0, 1, 2, 0, 2, 3], 1, false),
    ));

    // 2. Queue Draw #1 (red left half) WITHOUT flushing so `mesh_h` is pending.
    let mut b1 = commands::CommandBatch::default();
    b1.push(Command::SetTarget {
        color: rt_h,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b1.push(Command::Clear {
        flags: 1,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b1.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b1.push(Command::Draw(commands::Draw {
        mesh: mesh_h,
        submesh: 0,
        material: mat_h,
        pass: -1,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    }));
    renderer.execute(b1);

    // 3. Detached upload with `indices_unchanged = true`: detaches vertex buffer, keeps
    //    `old_index` shared with pending Draw #1, and records `mesh_h` in `shared_index_handles`.
    renderer.apply(Upload::UploadMeshPrepacked(
        mesh_h,
        make_prepacked(&[], 1, true),
    ));
    assert!(renderer.batch.shared_index_handles.contains(&mesh_h));

    // 4. Second upload BEFORE submit writes new green right-quad indices [4,5,6,4,6,7]. Must NOT
    //    overwrite `old_index` in place (which would corrupt pending Draw #1).
    renderer.apply(Upload::UploadMeshPrepacked(
        mesh_h,
        make_prepacked(&[4, 5, 6, 4, 6, 7], 0, false),
    ));
    assert!(!renderer.batch.shared_index_handles.contains(&mesh_h));

    // 5. Queue Draw #2 (green right half) and submit both draws together.
    let mut b2 = commands::CommandBatch::default();
    b2.push(Command::SetTarget {
        color: rt_h,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b2.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b2.push(Command::Draw(commands::Draw {
        mesh: mesh_h,
        submesh: 0,
        material: mat_h,
        pass: -1,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    }));
    renderer.execute(b2);
    renderer.flush_deferred();

    let left = renderer.read_pixels(rt_h, [2, 4, 1, 1], false).unwrap();
    let right = renderer.read_pixels(rt_h, [6, 4, 1, 1], false).unwrap();
    assert_eq!(
        left,
        vec![255, 0, 0, 255],
        "earlier pending draw must keep its original red left-quad indices"
    );
    assert_eq!(
        right,
        vec![0, 255, 0, 255],
        "subsequent draw must use the newly uploaded green right-quad indices"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn msaa_screen_stand_in_preserves_clip_y_and_projection_params_sign_on_gpu() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let supports_2x = adapter
        .features()
        .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
    let required_features = if supports_2x {
        wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
    } else {
        wgpu::Features::empty()
    };
    let msaa_samples = if supports_2x { 2 } else { 4 };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features,
            ..Default::default()
        }))
    else {
        return;
    };
    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound-msaa-screen-standin-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let _tmp_guard = TempDirGuard(tmp_dir.clone());
    std::fs::write(
        tmp_dir.join("ClipYGradient.shader"),
        r#"Shader "Tests/ClipYGradient" {
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4x4 glstate_matrix_projection;
        float4 _ProjectionParams;
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
        v2f vert(appdata v) {
            v2f o;
            o.pos = mul(glstate_matrix_projection, float4(v.vertex.xyz, 1.0));
            o.uv = o.pos.xy / o.pos.w;
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            float r = saturate(i.uv.y * 0.5 + 0.5);
            float g = _ProjectionParams.x > 0.0 ? 1.0 : 0.0;
            return float4(r, g, 0.0, 1.0);
        }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();
    std::fs::write(
        tmp_dir.join("BlitCopySt.shader"),
        r#"Shader "Tests/BlitCopySt" {
Properties {
    _MainTex ("Main", 2D) = "white" {}
}
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4x4 glstate_matrix_projection;
        Texture2D _MainTex;
        SamplerState sampler_MainTex;
        float4 _MainTex_ST;
        struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
        struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
        v2f vert(appdata v) {
            v2f o;
            o.pos = mul(glstate_matrix_projection, float4(v.vertex.xyz, 1.0));
            o.uv = v.uv * _MainTex_ST.xy + _MainTex_ST.zw;
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            return _MainTex.Sample(sampler_MainTex, i.uv);
        }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();

    #[cfg(target_os = "macos")]
    let device_kind = unbound_compat::GraphicsDevice::Metal;
    #[cfg(not(target_os = "macos"))]
    let device_kind = unbound_compat::GraphicsDevice::Vulkan;

    let shader_settings = unbound_shaders::Settings {
        unity_version: 6000071,
        device: device_kind,
        ..Default::default()
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(shader_settings));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(device_kind);
    assert!(
        conventions.flips(false) && !conventions.flips(true) && conventions.top_down(true),
        "test requires a UNITY_UV_STARTS_AT_TOP device profile"
    );
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let rt_standin = 9101u64;
    let rt_regular = 9102u64;
    let quad_ndc = 9103u64;
    let quad_unit = 9104u64;
    let mat_grad = 9105u64;
    let mat_blit_flip = 9106u64;
    let mat_blit_plain = 9107u64;

    renderer.apply(Upload::UploadTexture(
        rt_standin,
        owned::Texture {
            width: 8,
            height: 8,
            render_target: true,
            samples: msaa_samples,
            depth_bits: 24,
            screen_order: true,
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UploadTexture(
        rt_regular,
        owned::Texture {
            width: 8,
            height: 8,
            render_target: true,
            samples: msaa_samples,
            depth_bits: 24,
            screen_order: false,
            ..Default::default()
        },
    ));

    let v3 = |x: f32, y: f32, z: f32| crate::protocol::Vector3 { x, y, z };
    let v4 = |x: f32, y: f32| crate::protocol::Vector4 {
        x,
        y,
        z: 0.0,
        w: 0.0,
    };
    let make_quad = |x0: f32, y0: f32, x1: f32, y1: f32| owned::Mesh {
        positions: vec![
            v3(x0, y0, 0.0),
            v3(x1, y0, 0.0),
            v3(x1, y1, 0.0),
            v3(x0, y1, 0.0),
        ],
        normals: Vec::new(),
        tangents: Vec::new(),
        colors: Vec::new(),
        uv: [
            vec![v4(0.0, 0.0), v4(1.0, 0.0), v4(1.0, 1.0), v4(0.0, 1.0)],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![crate::protocol::SubMeshPacket {
            index_start: 0,
            index_count: 6,
            topology: 0,
            base_vertex: 0,
        }],
    };
    renderer.apply(Upload::UploadMesh(
        quad_ndc,
        make_quad(-1.0, -1.0, 1.0, 1.0),
    ));
    renderer.apply(Upload::UploadMesh(quad_unit, make_quad(0.0, 0.0, 1.0, 1.0)));
    renderer.apply(Upload::UpdateMaterial(
        mat_grad,
        owned::Material {
            shader: "Tests/ClipYGradient".into(),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_blit_flip,
        owned::Material {
            shader: "Tests/BlitCopySt".into(),
            properties: vec![(
                PropName::from("_MainTex"),
                owned::PropertyValue::Texture {
                    handle: rt_standin,
                    st: [1.0, -1.0, 0.0, 1.0],
                },
            )],
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_blit_plain,
        owned::Material {
            shader: "Tests/BlitCopySt".into(),
            properties: vec![(
                PropName::from("_MainTex"),
                owned::PropertyValue::Texture {
                    handle: rt_regular,
                    st: [1.0, 1.0, 0.0, 0.0],
                },
            )],
            ..Default::default()
        },
    ));

    // Matches Immediate.Ortho = Matrix4x4.Ortho(0, 1, 0, 1, -1, 1) (column-major).
    let ortho_unit: [f32; 16] = [
        2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, -1.0, -1.0, 0.0, 1.0,
    ];

    let read_top_bottom = |r: &mut UnityRenderer| -> ([u8; 4], [u8; 4]) {
        let top = r.read_pixels(0, [4, 7, 1, 1], false).unwrap();
        let bottom = r.read_pixels(0, [4, 0, 1, 1], false).unwrap();
        (
            [top[0], top[1], top[2], top[3]],
            [bottom[0], bottom[1], bottom[2], bottom[3]],
        )
    };

    // 1. Baseline: direct screen render (1x, color = 0).
    let mut b_direct = CommandBatch::new();
    b_direct.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 8,
        color_space: 0,
        fixed_game_view: false,
    });
    b_direct.push(Command::SetTarget {
        color: 0,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b_direct.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b_direct.push(Command::Clear {
        flags: 1 | 2,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b_direct.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b_direct.push(Command::Draw(commands::Draw {
        mesh: quad_ndc,
        submesh: 0,
        material: mat_grad,
        pass: -1,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    }));
    b_direct.push(Command::EndFrame);
    renderer.execute(b_direct);
    let (direct_top, direct_bottom) = read_top_bottom(&mut renderer);
    assert!(
        direct_top[0] >= 220 && direct_top[1] == 255,
        "direct screen top pixel must have uv.y≈+1 and _ProjectionParams.x==+1, got {direct_top:?}"
    );
    assert!(
        direct_bottom[0] <= 35 && direct_bottom[1] == 255,
        "direct screen bottom pixel must have uv.y≈-1 and _ProjectionParams.x==+1, got {direct_bottom:?}"
    );

    // 2. Fix path: MSAA screen-ordered stand-in with ScreenStandIn + top-down FlipY resolve.
    let mut b_standin = CommandBatch::new();
    b_standin.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 8,
        color_space: 0,
        fixed_game_view: false,
    });
    b_standin.push(Command::ScreenStandIn(rt_standin));
    b_standin.push(Command::SetTarget {
        color: rt_standin,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b_standin.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b_standin.push(Command::Clear {
        flags: 1 | 2,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b_standin.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b_standin.push(Command::Draw(commands::Draw {
        mesh: quad_ndc,
        submesh: 0,
        material: mat_grad,
        pass: -1,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    }));
    b_standin.push(Command::ScreenStandIn(0));
    b_standin.push(Command::SetTarget {
        color: 0,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b_standin.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b_standin.push(Command::Camera {
        view: IDENTITY,
        projection: ortho_unit,
        clip_planes: None,
        flags: 0,
    });
    b_standin.push(Command::Draw(commands::Draw {
        mesh: quad_unit,
        submesh: 0,
        material: mat_blit_flip,
        pass: -1,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    }));
    b_standin.push(Command::EndFrame);
    renderer.execute(b_standin);
    let (standin_top, standin_bottom) = read_top_bottom(&mut renderer);
    for c in 0..4 {
        assert!(
            standin_top[c].abs_diff(direct_top[c]) <= 2,
            "MSAA screen stand-in top pixel {standin_top:?} must match direct screen {direct_top:?}"
        );
        assert!(
            standin_bottom[c].abs_diff(direct_bottom[c]) <= 2,
            "MSAA screen stand-in bottom pixel {standin_bottom:?} must match direct screen {direct_bottom:?}"
        );
    }

    // 3. Control (pre-fix path): MSAA regular RT without ScreenStandIn flips projection (-1)
    //    and inverts raw clip-space UV (o.pos.xy / o.pos.w) after resolving to the screen.
    let mut b_ctrl = CommandBatch::new();
    b_ctrl.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 8,
        color_space: 0,
        fixed_game_view: false,
    });
    b_ctrl.push(Command::SetTarget {
        color: rt_regular,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b_ctrl.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b_ctrl.push(Command::Clear {
        flags: 1 | 2,
        color: [0.0, 0.0, 0.0, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    b_ctrl.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b_ctrl.push(Command::Draw(commands::Draw {
        mesh: quad_ndc,
        submesh: 0,
        material: mat_grad,
        pass: -1,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    }));
    b_ctrl.push(Command::SetTarget {
        color: 0,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b_ctrl.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b_ctrl.push(Command::Camera {
        view: IDENTITY,
        projection: ortho_unit,
        clip_planes: None,
        flags: 0,
    });
    b_ctrl.push(Command::Draw(commands::Draw {
        mesh: quad_unit,
        submesh: 0,
        material: mat_blit_plain,
        pass: -1,
        model: IDENTITY,
        color: [1.0; 4],
        main_texture: 0,
        clip: None,
        properties: commands::ArenaRange::EMPTY,
        flip_winding: false,
        raw_winding: false,
        tint: commands::DrawTint::None,
    }));
    b_ctrl.push(Command::EndFrame);
    renderer.execute(b_ctrl);
    let (ctrl_top, ctrl_bottom) = read_top_bottom(&mut renderer);
    assert!(
        ctrl_top[0] <= 35 && ctrl_top[1] == 0,
        "regular MSAA RT control must invert clip-space uv.y and set _ProjectionParams.x==-1 at top, got {ctrl_top:?}"
    );
    assert!(
        ctrl_bottom[0] >= 220 && ctrl_bottom[1] == 0,
        "regular MSAA RT control must invert clip-space uv.y and set _ProjectionParams.x==-1 at bottom, got {ctrl_bottom:?}"
    );
}

/// Permanent headless GPU pixel-readback regression test for URP `GetNormalizedScreenSpaceUV` /
/// `TransformNormalizedScreenUV` and `_CameraOpaqueTexture` blit orientation when rendering
/// directly to the backbuffer (`color = 0`, `_ProjectionParams.x == +1`) vs an offscreen
/// intermediate RT (`screen_order = false`, `_ProjectionParams.x == -1`) on `UNITY_UV_STARTS_AT_TOP`
/// backends (Metal / Vulkan).
///
/// Before the fix, URP's `GetNormalizedScreenSpaceUV` divided `SV_Position.xy` by `_ScreenParams.xy`
/// without flipping Y when `_ProjectionParams.x > 0`, sampling `_ScreenSpaceOcclusionTexture` /
/// `_CameraDepthTexture` / `_CameraNormalsTexture` upside-down on direct-to-backbuffer cameras
/// (producing inverted SSAO ghosts on walls and floors). Likewise, blitting `CameraTarget` into
/// `_CameraOpaqueTexture` without `scale=(1,-1), offset=(0,1)` stored the opaque color inverted.
#[test]
fn direct_screen_and_offscreen_rt_screen_space_uv_sampling_match_orientation() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound_screen_uv_orient_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let _tmp_guard = TempDirGuard(tmp_dir.clone());

    // Renders top half (clip y > 0) RED, bottom half (clip y < 0) BLUE.
    std::fs::write(
        tmp_dir.join("TopRedBottomBlue.shader"),
        r#"Shader "Tests/TopRedBottomBlue" {
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4x4 glstate_matrix_projection;
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; float clipY : TEXCOORD0; };
        v2f vert(appdata v) {
            v2f o;
            o.pos = mul(glstate_matrix_projection, float4(v.vertex.xyz, 1.0));
            o.clipY = v.vertex.y;
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            return i.clipY >= 0.0 ? float4(1.0, 0.0, 0.0, 1.0) : float4(0.0, 0.0, 1.0, 1.0);
        }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();

    // Samples `_MaskTex` using URP's fixed `GetNormalizedScreenSpaceUV` (with
    // `TransformNormalizedScreenUV`: flip Y when `UNITY_UV_STARTS_AT_TOP && _ProjectionParams.x > 0`).
    std::fs::write(
        tmp_dir.join("SampleScreenUvFixed.shader"),
        r#"Shader "Tests/SampleScreenUvFixed" {
Properties { _MaskTex ("Mask", 2D) = "black" {} }
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        #if defined(SHADER_API_METAL) || defined(SHADER_API_VULKAN) || defined(SHADER_API_D3D11)
        #define UNITY_UV_STARTS_AT_TOP 1
        #endif
        float4x4 glstate_matrix_projection;
        float4 _ProjectionParams;
        float4 _ScreenParams;
        Texture2D _MaskTex;
        SamplerState sampler_MaskTex;
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) {
            v2f o;
            o.pos = mul(glstate_matrix_projection, float4(v.vertex.xyz, 1.0));
            return o;
        }
        float2 GetNormalizedScreenSpaceUVFixed(float2 positionCS) {
            float2 uv = positionCS.xy / max(_ScreenParams.xy, float2(1.0, 1.0));
            #if UNITY_UV_STARTS_AT_TOP
            if (_ProjectionParams.x > 0.0)
                uv.y = 1.0 - uv.y;
            #endif
            return uv;
        }
        float4 frag(v2f i) : SV_Target {
            return _MaskTex.Sample(sampler_MaskTex, GetNormalizedScreenSpaceUVFixed(i.pos.xy));
        }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();

    // Negative control: legacy unflipped `GetNormalizedScreenSpaceUV` (reproduces the pre-fix bug).
    std::fs::write(
        tmp_dir.join("SampleScreenUvUnflipped.shader"),
        r#"Shader "Tests/SampleScreenUvUnflipped" {
Properties { _MaskTex ("Mask", 2D) = "black" {} }
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4x4 glstate_matrix_projection;
        float4 _ScreenParams;
        Texture2D _MaskTex;
        SamplerState sampler_MaskTex;
        struct appdata { float4 vertex : POSITION; };
        struct v2f { float4 pos : SV_POSITION; };
        v2f vert(appdata v) {
            v2f o;
            o.pos = mul(glstate_matrix_projection, float4(v.vertex.xyz, 1.0));
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            float2 uv = i.pos.xy / max(_ScreenParams.xy, float2(1.0, 1.0));
            return _MaskTex.Sample(sampler_MaskTex, uv);
        }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();

    std::fs::write(
        tmp_dir.join("BlitCopySt.shader"),
        r#"Shader "Tests/BlitCopySt" {
Properties { _MainTex ("Main", 2D) = "white" {} }
SubShader {
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        HLSLPROGRAM
        #pragma vertex vert
        #pragma fragment frag
        float4x4 glstate_matrix_projection;
        Texture2D _MainTex;
        SamplerState sampler_MainTex;
        float4 _MainTex_ST;
        struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
        struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
        v2f vert(appdata v) {
            v2f o;
            o.pos = mul(glstate_matrix_projection, float4(v.vertex.xyz, 1.0));
            o.uv = v.uv * _MainTex_ST.xy + _MainTex_ST.zw;
            return o;
        }
        float4 frag(v2f i) : SV_Target {
            return _MainTex.Sample(sampler_MainTex, i.uv);
        }
        ENDHLSL
    }
}
}"#,
    )
    .unwrap();

    #[cfg(target_os = "macos")]
    let device_kind = unbound_compat::GraphicsDevice::Metal;
    #[cfg(not(target_os = "macos"))]
    let device_kind = unbound_compat::GraphicsDevice::Vulkan;

    let shader_settings = unbound_shaders::Settings {
        unity_version: 6000071,
        device: device_kind,
        ..Default::default()
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(shader_settings));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(device_kind);
    assert!(
        conventions.flips(false) && !conventions.flips(true) && conventions.top_down(true),
        "test requires a UNITY_UV_STARTS_AT_TOP device profile"
    );
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let rt_mask = 9201u64;
    let rt_interm = 9202u64;
    let rt_standin = 9203u64;
    let rt_opaque = 9204u64;
    let quad_ndc = 9205u64;
    let quad_unit = 9206u64;
    let mat_mask = 9207u64;
    let mat_sample_fixed = 9208u64;
    let mat_sample_unflipped = 9209u64;
    let mat_blit_interm = 9210u64;
    let mat_blit_opaque_flip = 9211u64;
    let mat_blit_opaque_plain = 9212u64;
    let mat_sample_opaque = 9213u64;

    for (h, screen_order) in [
        (rt_mask, false),
        (rt_interm, false),
        (rt_standin, true),
        (rt_opaque, false),
    ] {
        renderer.apply(Upload::UploadTexture(
            h,
            owned::Texture {
                width: 8,
                height: 8,
                render_target: true,
                samples: 1,
                depth_bits: 0,
                screen_order,
                ..Default::default()
            },
        ));
    }

    let v3 = |x: f32, y: f32, z: f32| crate::protocol::Vector3 { x, y, z };
    let v4 = |x: f32, y: f32| crate::protocol::Vector4 {
        x,
        y,
        z: 0.0,
        w: 0.0,
    };
    let make_quad = |x0: f32, y0: f32, x1: f32, y1: f32| owned::Mesh {
        positions: vec![
            v3(x0, y0, 0.0),
            v3(x1, y0, 0.0),
            v3(x1, y1, 0.0),
            v3(x0, y1, 0.0),
        ],
        normals: Vec::new(),
        tangents: Vec::new(),
        colors: Vec::new(),
        uv: [
            vec![v4(0.0, 0.0), v4(1.0, 0.0), v4(1.0, 1.0), v4(0.0, 1.0)],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![crate::protocol::SubMeshPacket {
            index_start: 0,
            index_count: 6,
            topology: 0,
            base_vertex: 0,
        }],
    };
    renderer.apply(Upload::UploadMesh(
        quad_ndc,
        make_quad(-1.0, -1.0, 1.0, 1.0),
    ));
    renderer.apply(Upload::UploadMesh(quad_unit, make_quad(0.0, 0.0, 1.0, 1.0)));

    let set_mat =
        |r: &mut UnityRenderer, handle: u64, shader: &str, tex: Option<(&str, u64, [f32; 4])>| {
            let mut properties = Vec::new();
            if let Some((prop, th, st)) = tex {
                properties.push((
                    PropName::from(prop),
                    owned::PropertyValue::Texture { handle: th, st },
                ));
            }
            r.apply(Upload::UpdateMaterial(
                handle,
                owned::Material {
                    shader: shader.into(),
                    properties,
                    ..Default::default()
                },
            ));
        };
    set_mat(&mut renderer, mat_mask, "Tests/TopRedBottomBlue", None);
    set_mat(
        &mut renderer,
        mat_sample_fixed,
        "Tests/SampleScreenUvFixed",
        Some(("_MaskTex", rt_mask, [1.0, 1.0, 0.0, 0.0])),
    );
    set_mat(
        &mut renderer,
        mat_sample_unflipped,
        "Tests/SampleScreenUvUnflipped",
        Some(("_MaskTex", rt_mask, [1.0, 1.0, 0.0, 0.0])),
    );
    set_mat(
        &mut renderer,
        mat_blit_interm,
        "Tests/BlitCopySt",
        Some(("_MainTex", rt_interm, [1.0, 1.0, 0.0, 0.0])),
    );
    set_mat(
        &mut renderer,
        mat_blit_opaque_flip,
        "Tests/BlitCopySt",
        Some(("_MainTex", rt_standin, [1.0, -1.0, 0.0, 1.0])),
    );
    set_mat(
        &mut renderer,
        mat_blit_opaque_plain,
        "Tests/BlitCopySt",
        Some(("_MainTex", rt_standin, [1.0, 1.0, 0.0, 0.0])),
    );
    set_mat(
        &mut renderer,
        mat_sample_opaque,
        "Tests/SampleScreenUvFixed",
        Some(("_MaskTex", rt_opaque, [1.0, 1.0, 0.0, 0.0])),
    );

    let ortho_unit: [f32; 16] = [
        2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, -1.0, -1.0, 0.0, 1.0,
    ];
    let draw_cmd = |mesh: u64, material: u64| {
        Command::Draw(commands::Draw {
            mesh,
            submesh: 0,
            material,
            pass: -1,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            properties: commands::ArenaRange::EMPTY,
            flip_winding: false,
            raw_winding: false,
            tint: commands::DrawTint::None,
        })
    };
    let read_top_bottom = |r: &mut UnityRenderer| -> ([u8; 4], [u8; 4]) {
        let top = r.read_pixels(0, [4, 7, 1, 1], false).unwrap();
        let bottom = r.read_pixels(0, [4, 0, 1, 1], false).unwrap();
        (
            [top[0], top[1], top[2], top[3]],
            [bottom[0], bottom[1], bottom[2], bottom[3]],
        )
    };

    // 1. Direct backbuffer sampling of offscreen RT (`rt_mask`: top=RED, bottom=BLUE):
    // Fixed `GetNormalizedScreenSpaceUV` must produce top=RED, bottom=BLUE on direct screen.
    let mut b1 = CommandBatch::new();
    b1.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 8,
        color_space: 0,
        fixed_game_view: false,
    });
    b1.push(Command::SetTarget {
        color: rt_mask,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b1.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b1.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b1.push(draw_cmd(quad_ndc, mat_mask));
    b1.push(Command::SetTarget {
        color: 0,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b1.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b1.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b1.push(draw_cmd(quad_ndc, mat_sample_fixed));
    b1.push(Command::EndFrame);
    renderer.execute(b1);
    let (direct_top, direct_bottom) = read_top_bottom(&mut renderer);
    assert!(
        direct_top[0] >= 240 && direct_top[2] <= 15,
        "fixed GetNormalizedScreenSpaceUV on direct screen must sample RED at top, got {direct_top:?}"
    );
    assert!(
        direct_bottom[2] >= 240 && direct_bottom[0] <= 15,
        "fixed GetNormalizedScreenSpaceUV on direct screen must sample BLUE at bottom, got {direct_bottom:?}"
    );

    // 2. Negative control: unflipped `GetNormalizedScreenSpaceUV` on direct screen inverts Y
    // (top=BLUE, bottom=RED), confirming the test catches the pre-fix regression.
    let mut b2 = CommandBatch::new();
    b2.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 8,
        color_space: 0,
        fixed_game_view: false,
    });
    b2.push(Command::SetTarget {
        color: 0,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b2.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b2.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b2.push(draw_cmd(quad_ndc, mat_sample_unflipped));
    b2.push(Command::EndFrame);
    renderer.execute(b2);
    let (bug_top, bug_bottom) = read_top_bottom(&mut renderer);
    assert!(
        bug_top[2] >= 240 && bug_bottom[0] >= 240,
        "unflipped control must invert direct-screen sampling (top=BLUE, bottom=RED), got top={bug_top:?} bottom={bug_bottom:?}"
    );

    // 3. Intermediate RT control: fixed `GetNormalizedScreenSpaceUV` into `rt_interm`
    // (`_ProjectionParams.x == -1`) must NOT flip and must blit upright (top=RED, bottom=BLUE).
    let mut b3 = CommandBatch::new();
    b3.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 8,
        color_space: 0,
        fixed_game_view: false,
    });
    b3.push(Command::SetTarget {
        color: rt_interm,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b3.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b3.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b3.push(draw_cmd(quad_ndc, mat_sample_fixed));
    b3.push(Command::SetTarget {
        color: 0,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b3.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b3.push(Command::Camera {
        view: IDENTITY,
        projection: ortho_unit,
        clip_planes: None,
        flags: 0,
    });
    b3.push(draw_cmd(quad_unit, mat_blit_interm));
    b3.push(Command::EndFrame);
    renderer.execute(b3);
    let (interm_top, interm_bottom) = read_top_bottom(&mut renderer);
    assert!(
        interm_top[0] >= 240 && interm_top[2] <= 15,
        "fixed GetNormalizedScreenSpaceUV into intermediate RT must preserve RED at top, got {interm_top:?}"
    );
    assert!(
        interm_bottom[2] >= 240 && interm_bottom[0] <= 15,
        "fixed GetNormalizedScreenSpaceUV into intermediate RT must preserve BLUE at bottom, got {interm_bottom:?}"
    );

    // 4. `_CameraOpaqueTexture` blit from unflipped screen stand-in (`rt_standin`):
    // Flipping Y via `st=(1,-1,0,1)` stores `rt_opaque` bottom-up so direct-screen sampling via
    // fixed `GetNormalizedScreenSpaceUV` yields upright top=RED, bottom=BLUE (while plain
    // `st=(1,1,0,0)` inverts to top=BLUE, bottom=RED).
    let mut b4 = CommandBatch::new();
    b4.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 8,
        color_space: 0,
        fixed_game_view: false,
    });
    b4.push(Command::ScreenStandIn(rt_standin));
    b4.push(Command::SetTarget {
        color: rt_standin,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b4.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b4.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b4.push(draw_cmd(quad_ndc, mat_mask));
    b4.push(Command::ScreenStandIn(0));
    b4.push(Command::SetTarget {
        color: rt_opaque,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b4.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b4.push(Command::Camera {
        view: IDENTITY,
        projection: ortho_unit,
        clip_planes: None,
        flags: 0,
    });
    b4.push(draw_cmd(quad_unit, mat_blit_opaque_flip));
    b4.push(Command::SetTarget {
        color: 0,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b4.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b4.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b4.push(draw_cmd(quad_ndc, mat_sample_opaque));
    b4.push(Command::EndFrame);
    renderer.execute(b4);
    let (opaque_top, opaque_bottom) = read_top_bottom(&mut renderer);
    assert!(
        opaque_top[0] >= 240 && opaque_top[2] <= 15,
        "Y-flipped opaque blit from direct screen must sample RED at top, got {opaque_top:?}"
    );
    assert!(
        opaque_bottom[2] >= 240 && opaque_bottom[0] <= 15,
        "Y-flipped opaque blit from direct screen must sample BLUE at bottom, got {opaque_bottom:?}"
    );

    // Negative control for `_CameraOpaqueTexture`: unflipped blit (`st=(1,1,0,0)`) inverts Y.
    let mut b5 = CommandBatch::new();
    b5.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 8,
        color_space: 0,
        fixed_game_view: false,
    });
    b5.push(Command::SetTarget {
        color: rt_opaque,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b5.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b5.push(Command::Camera {
        view: IDENTITY,
        projection: ortho_unit,
        clip_planes: None,
        flags: 0,
    });
    b5.push(draw_cmd(quad_unit, mat_blit_opaque_plain));
    b5.push(Command::SetTarget {
        color: 0,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    b5.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
    b5.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        clip_planes: Some([0.1, 100.0]),
        flags: 0,
    });
    b5.push(draw_cmd(quad_ndc, mat_sample_opaque));
    b5.push(Command::EndFrame);
    renderer.execute(b5);
    let (opaque_bug_top, opaque_bug_bottom) = read_top_bottom(&mut renderer);
    assert!(
        opaque_bug_top[2] >= 240 && opaque_bug_bottom[0] >= 240,
        "unflipped opaque blit control must invert sampling (top=BLUE, bottom=RED), got top={opaque_bug_top:?} bottom={opaque_bug_bottom:?}"
    );
}

/// Permanent headless GPU pixel-readback regression test for ShaderLab fixed-function
/// `Fog { Color (...) }` overrides (used by built-in additive particle shaders such as
/// `Mobile/Particles/Additive` so transparent/black margins fade to black instead of
/// accumulating scene fog color across the whole particle quad).
#[test]
fn fixed_function_fog_color_override_blends_to_override_instead_of_scene_fog() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let tmp_dir = std::env::temp_dir().join(format!(
        "unbound_fixed_fog_color_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let _tmp_guard = TempDirGuard(tmp_dir.clone());

    std::fs::write(
        tmp_dir.join("UnityCG.cginc"),
        r#"#define fixed float
#define fixed2 float2
#define fixed3 float3
#define fixed4 float4
float4x4 unity_ObjectToWorld;
float4x4 unity_MatrixVP;
float4x4 unity_MatrixV;
float4 unity_FogColor;
float4 unity_FogParams;
float4 UnityObjectToClipPos(float4 pos) {
    return mul(unity_MatrixVP, mul(unity_ObjectToWorld, pos));
}
float3 UnityObjectToViewPos(float4 pos) {
    return mul(unity_MatrixV, mul(unity_ObjectToWorld, pos)).xyz;
}
#define UNITY_CALC_FOG_FACTOR_RAW(coord) float unityFogFactor = (coord) * unity_FogParams.z + unity_FogParams.w
"#,
    )
    .unwrap();
    std::fs::write(tmp_dir.join("UnityLightingCommon.cginc"), "").unwrap();
    std::fs::write(tmp_dir.join("HLSLSupport.cginc"), "").unwrap();
    std::fs::write(tmp_dir.join("UnityShaderVariables.cginc"), "").unwrap();
    std::fs::write(tmp_dir.join("UnityShaderUtilities.cginc"), "").unwrap();

    // Fixed-function additive pass with `Fog { Color (0,0,0,0) }` (like Mobile/Particles/Additive).
    std::fs::write(
        tmp_dir.join("AdditiveFogBlack.shader"),
        r#"Shader "Tests/AdditiveFogBlack" {
SubShader {
    Tags { "Queue"="Transparent" "RenderType"="Transparent" }
    Pass {
        Blend SrcAlpha One
        Cull Off
        ZTest Always
        ZWrite Off
        Fog { Color (0,0,0,0) }
        Color (1,0,0,1)
    }
}
}"#,
    )
    .unwrap();

    // Fixed-function additive pass with explicit green `Fog { Color (0,1,0,1) }`.
    std::fs::write(
        tmp_dir.join("AdditiveFogGreen.shader"),
        r#"Shader "Tests/AdditiveFogGreen" {
SubShader {
    Tags { "Queue"="Transparent" "RenderType"="Transparent" }
    Pass {
        Blend SrcAlpha One
        Cull Off
        ZTest Always
        ZWrite Off
        Fog { Color (0,1,0,1) }
        Color (1,0,0,1)
    }
}
}"#,
    )
    .unwrap();

    // Control: identical pass without `Fog { Color }`, which must blend to scene `unity_FogColor`.
    std::fs::write(
        tmp_dir.join("AdditiveFogScene.shader"),
        r#"Shader "Tests/AdditiveFogScene" {
SubShader {
    Tags { "Queue"="Transparent" "RenderType"="Transparent" }
    Pass {
        Blend SrcAlpha One
        Cull Off
        ZTest Always
        ZWrite Off
        Color (1,0,0,1)
    }
}
}"#,
    )
    .unwrap();

    #[cfg(target_os = "macos")]
    let device_kind = unbound_compat::GraphicsDevice::Metal;
    #[cfg(not(target_os = "macos"))]
    let device_kind = unbound_compat::GraphicsDevice::Vulkan;

    let shader_settings = unbound_shaders::Settings {
        includes: unbound_shaders::Includes {
            project: tmp_dir.clone(),
            packages: Vec::new(),
            cg_includes: Some(tmp_dir.clone()),
        },
        unity_version: 6000071,
        device: device_kind,
        ..Default::default()
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(shader_settings));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(device_kind);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let quad = 9301u64;
    let mat_black = 9302u64;
    let mat_green = 9303u64;
    let mat_scene = 9304u64;
    let v3 = |x: f32, y: f32, z: f32| crate::protocol::Vector3 { x, y, z };
    renderer.apply(Upload::UploadMesh(
        quad,
        owned::Mesh {
            positions: vec![
                v3(-1.0, -1.0, 0.0),
                v3(1.0, -1.0, 0.0),
                v3(1.0, 1.0, 0.0),
                v3(-1.0, 1.0, 0.0),
            ],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: Default::default(),
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: vec![crate::protocol::SubMeshPacket {
                index_start: 0,
                index_count: 6,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    for (handle, shader) in [
        (mat_black, "Tests/AdditiveFogBlack"),
        (mat_green, "Tests/AdditiveFogGreen"),
        (mat_scene, "Tests/AdditiveFogScene"),
    ] {
        renderer.apply(Upload::UpdateMaterial(
            handle,
            owned::Material {
                shader: shader.into(),
                ..Default::default()
            },
        ));
    }

    let render_and_sample = |r: &mut UnityRenderer, material: u64| -> [u8; 4] {
        let mut b = CommandBatch::new();
        b.push(Command::BeginFrame {
            screen_width: 8,
            screen_height: 8,
            color_space: 0,
            fixed_game_view: false,
        });
        b.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        b.push(Command::Viewport([0.0, 0.0, 8.0, 8.0]));
        b.push(Command::Clear {
            flags: 3,
            color: [0.0, 0.0, 0.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        b.push(Command::Camera {
            view: IDENTITY,
            projection: IDENTITY,
            clip_planes: Some([0.1, 100.0]),
            flags: 0,
        });
        b.push(Command::Keyword("FOG_LINEAR".into(), true));
        // Scene fog is bright blue; linear fog params force 100% fog (factor = 0) at any distance.
        b.push(Command::Global(
            PropName::from("unity_FogColor"),
            owned::PropertyValue::Vector([0.2, 0.4, 1.0, 1.0]),
        ));
        b.push(Command::Global(
            PropName::from("unity_FogParams"),
            owned::PropertyValue::Vector([0.0, 0.0, -1.0, 0.0]),
        ));
        b.push(Command::Draw(commands::Draw {
            mesh: quad,
            submesh: 0,
            material,
            pass: -1,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            properties: commands::ArenaRange::EMPTY,
            flip_winding: false,
            raw_winding: false,
            tint: commands::DrawTint::None,
        }));
        b.push(Command::EndFrame);
        r.execute(b);
        let px = r.read_pixels(0, [4, 4, 1, 1], false).unwrap();
        [px[0], px[1], px[2], px[3]]
    };

    let black_px = render_and_sample(&mut renderer, mat_black);
    assert!(
        black_px[0] <= 2 && black_px[1] <= 2 && black_px[2] <= 2,
        "Fog {{ Color (0,0,0,0) }} must attenuate additive quad to black under full fog, got {black_px:?}"
    );

    let green_px = render_and_sample(&mut renderer, mat_green);
    assert!(
        green_px[0] <= 2 && green_px[1] >= 250 && green_px[2] <= 2,
        "Fog {{ Color (0,1,0,1) }} must blend to green override under full fog, got {green_px:?}"
    );

    let scene_px = render_and_sample(&mut renderer, mat_scene);
    assert!(
        scene_px[0] <= 60 && scene_px[1] >= 90 && scene_px[2] >= 245,
        "control pass without Fog Color must blend to scene unity_FogColor (blue), got {scene_px:?}"
    );
}

/// Headless GPU pixel-readback regression test for StretchedBillboard pivot axis orientation
/// and particle trail ribbon rendering.
///
/// With upward velocity (0, 10, 0) and `pivot = (0, 2.0, 0)`, Unity shifts the stretched quad
/// along +velocity (`+Y`) by `2 * pivot.y * size.y`, placing bright pixels in the upper-center
/// region of the framebuffer with zero pixels in the right-sideways region where the pre-fix
/// swapped-axis formula placed it. Also verifies a particle trail ribbon builds and rasterizes
/// bright pixels along its horizontal path.
#[test]
fn stretched_billboard_pivot_and_trail_gpu_pixel_readback() {
    use unbound_world::particle_mesh as pm;
    use unbound_world::particles::{FLAG_AGE_INITIALIZED, NativeCurve, NativeParticle};

    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::default();
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let tmp_dir = std::env::temp_dir().join(format!("unbound_particle_gpu_test_{unique}"));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    struct TempDirCleanup(std::path::PathBuf);
    impl Drop for TempDirCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = TempDirCleanup(tmp_dir.clone());

    std::fs::write(
        tmp_dir.join("UnityCG.cginc"),
        r#"#define fixed float
#define fixed2 float2
#define fixed3 float3
#define fixed4 float4
float4x4 unity_ObjectToWorld;
float4x4 unity_MatrixVP;
float4x4 unity_MatrixV;
float4 UnityObjectToClipPos(float4 pos) {
    return mul(unity_MatrixVP, mul(unity_ObjectToWorld, pos));
}
"#,
    )
    .unwrap();
    std::fs::write(tmp_dir.join("UnityLightingCommon.cginc"), "").unwrap();
    std::fs::write(tmp_dir.join("HLSLSupport.cginc"), "").unwrap();
    std::fs::write(tmp_dir.join("UnityShaderVariables.cginc"), "").unwrap();
    std::fs::write(tmp_dir.join("UnityShaderUtilities.cginc"), "").unwrap();

    std::fs::write(
        tmp_dir.join("UnlitWhite.shader"),
        r#"Shader "Tests/UnlitWhite" {
SubShader {
    Tags { "Queue"="Geometry" "RenderType"="Opaque" }
    Pass {
        Cull Off
        ZTest Always
        ZWrite Off
        Color (1,1,1,1)
    }
}
}"#,
    )
    .unwrap();

    #[cfg(target_os = "macos")]
    let device_kind = unbound_compat::GraphicsDevice::Metal;
    #[cfg(not(target_os = "macos"))]
    let device_kind = unbound_compat::GraphicsDevice::Vulkan;

    let shader_settings = unbound_shaders::Settings {
        includes: unbound_shaders::Includes {
            project: tmp_dir.clone(),
            packages: Vec::new(),
            cg_includes: Some(tmp_dir.clone()),
        },
        unity_version: 6000071,
        device: device_kind,
        ..Default::default()
    };
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[tmp_dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(shader_settings));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(device_kind);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let mat_white = 9401u64;
    renderer.apply(Upload::UpdateMaterial(
        mat_white,
        owned::Material {
            shader: "Tests/UnlitWhite".into(),
            ..Default::default()
        },
    ));

    let api = pm::api();
    let ident_mat: [f32; 16] = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    // Orthographic projection mapping world [-4, 4] x [-4, 4] x [-1, 1] -> NDC [-1, 1].
    let ortho_proj: [f32; 16] = [
        0.25, 0.0, 0.0, 0.0, 0.0, 0.25, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let view = pm::NativeParticleView {
        position: [0.0, 0.0, -10.0],
        orthographic: 1,
        right: [1.0, 0.0, 0.0],
        orthographic_size: 4.0,
        up: [0.0, 1.0, 0.0],
        tan_half_fov: 0.57735026,
        forward: [0.0, 0.0, 1.0],
        aspect: 1.0,
        velocity: [0.0, 0.0, 0.0],
        _pad: 0,
    };

    let build_stretched_mesh = |pivot: [f32; 3]| -> (Vec<crate::protocol::Vector3>, Vec<u32>) {
        let particle = NativeParticle {
            position: [0.0, 0.0, 0.0],
            velocity: [0.0, 10.0, 0.0],
            animated_velocity: [0.0; 3],
            inherited_velocity: [0.0; 3],
            noise_impulse: [0.0; 3],
            noise_sum: [0.0; 3],
            axis_of_rotation: [0.0, 0.0, 1.0],
            rotation: [0.0; 3],
            angular_velocity: [0.0; 3],
            start_size: [0.6, 0.6, 0.6],
            start_color: [255, 255, 255, 255],
            random_seed: 1,
            parent_random_seed: 1,
            lifetime: 1.0,
            start_lifetime: 2.0,
            age_percent: 50.0,
            inv_start_lifetime: 0.5,
            mesh_index: 0,
            emit_accumulator0: 0.0,
            emit_accumulator1: 0.0,
            flags: FLAG_AGE_INITIALIZED,
            trail_id: 0,
            custom_run: 0,
            custom_age: 0.5,
        };
        let curves = [NativeCurve::default(); pm::MESH_CURVE_SLOTS];
        let gradients = [pm::NativeGradient::default(); pm::MESH_GRADIENT_SLOTS];
        let cfg = pm::NativeParticleBuildConfig {
            flags: pm::BUILD_FLAG_MEASURED | pm::BUILD_FLAG_FAST_DEFAULT_UV,
            render_mode: pm::RENDER_MODE_STRETCH,
            to_world: ident_mat,
            emitter_scale: [1.0, 1.0, 1.0],
            output_rotation: [0.0, 0.0, 0.0, 1.0],
            length_scale: 2.0,
            velocity_scale: 0.0,
            pivot,
            max_particle_size: 100.0,
            view,
            ..Default::default()
        };
        let mut pos = [[0.0f32; 3]; 4];
        let mut idx = [0i32; 6];
        let out = pm::NativeParticleMeshOutputs {
            positions: pos.as_mut_ptr(),
            normals: std::ptr::null_mut(),
            tangents: std::ptr::null_mut(),
            colors: std::ptr::null_mut(),
            uvs: [std::ptr::null_mut(); 8],
            indices: idx.as_mut_ptr(),
            vertex_capacity: 4,
            index_capacity: 6,
            particle_first: std::ptr::null_mut(),
            particle_first_index: std::ptr::null_mut(),
            particle_centres: std::ptr::null_mut(),
            particle_transforms: std::ptr::null_mut(),
            particle_capacity: 0,
            _pad: 0,
        };
        let mut res = pm::NativeParticleMeshResult::default();
        let ok = (api.build_quads)(
            &particle,
            1,
            &cfg,
            curves.as_ptr(),
            curves.len() as u32,
            std::ptr::null(),
            0,
            gradients.as_ptr(),
            gradients.len() as u32,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            &out,
            &mut res,
        );
        assert_eq!(ok, 1, "build_quads failed");
        assert_eq!(res.vertex_count, 4);
        assert_eq!(res.index_count, 6);
        let verts = pos[..res.vertex_count as usize]
            .iter()
            .map(|p| crate::protocol::Vector3 {
                x: p[0],
                y: p[1],
                z: p[2],
            })
            .collect();
        let indices = idx[..res.index_count as usize]
            .iter()
            .map(|&i| i as u32)
            .collect();
        (verts, indices)
    };

    const W: usize = 64;
    const H: usize = 64;
    let render_mesh = |r: &mut UnityRenderer,
                       mesh_handle: u64,
                       positions: Vec<crate::protocol::Vector3>,
                       indices: Vec<u32>|
     -> Vec<u8> {
        let index_count = indices.len() as i32;
        r.apply(Upload::UploadMesh(
            mesh_handle,
            owned::Mesh {
                positions,
                normals: Vec::new(),
                tangents: Vec::new(),
                colors: Vec::new(),
                uv: Default::default(),
                indices,
                submeshes: vec![crate::protocol::SubMeshPacket {
                    index_start: 0,
                    index_count,
                    topology: 0,
                    base_vertex: 0,
                }],
            },
        ));
        let mut b = CommandBatch::new();
        b.push(Command::BeginFrame {
            screen_width: W as i32,
            screen_height: H as i32,
            color_space: 0,
            fixed_game_view: false,
        });
        b.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        b.push(Command::Viewport([0.0, 0.0, W as f32, H as f32]));
        b.push(Command::Clear {
            flags: 3,
            color: [0.0, 0.0, 0.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        b.push(Command::Camera {
            view: IDENTITY,
            projection: ortho_proj,
            clip_planes: Some([0.1, 100.0]),
            flags: 0,
        });
        b.push(Command::Draw(commands::Draw {
            mesh: mesh_handle,
            submesh: 0,
            material: mat_white,
            pass: -1,
            model: IDENTITY,
            color: [1.0; 4],
            main_texture: 0,
            clip: None,
            properties: commands::ArenaRange::EMPTY,
            flip_winding: false,
            raw_winding: false,
            tint: commands::DrawTint::None,
        }));
        b.push(Command::EndFrame);
        r.execute(b);
        r.read_pixels(0, [0, 0, W as i32, H as i32], false).unwrap()
    };

    let count_lit = |buf: &[u8], x0: usize, x1: usize, y0: usize, y1: usize| -> usize {
        let mut lit = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let off = (y * W + x) * 4;
                if buf[off] >= 200 && buf[off + 1] >= 200 && buf[off + 2] >= 200 {
                    lit += 1;
                }
            }
        }
        lit
    };

    // Control: pivot = (0, 0, 0) renders at x in [-0.3, 0.3], y in [-1.2, 0.0] -> center-bottom.
    let (ctrl_v, ctrl_i) = build_stretched_mesh([0.0, 0.0, 0.0]);
    let ctrl_px = render_mesh(&mut renderer, 9402, ctrl_v, ctrl_i);
    assert!(
        count_lit(&ctrl_px, 26, 38, 18, 36) > 10,
        "control stretched quad (pivot=0) must rasterize in center-bottom band"
    );
    assert_eq!(
        count_lit(&ctrl_px, 24, 40, 44, 64),
        0,
        "control stretched quad (pivot=0) must not light upper-center band"
    );
    assert_eq!(
        count_lit(&ctrl_px, 44, 64, 0, 64),
        0,
        "control stretched quad (pivot=0) must not light right-sideways band"
    );

    // Fixed case: pivot = (0, 2.0, 0) shifts by +2 * 2.0 * 0.6 = +2.4 along +Y (velocity),
    // placing the quad at x in [-0.3, 0.3], y in [+1.2, +2.4] -> upper-center band, with
    // zero pixels in the right-sideways band where the pre-fix swapped-axis formula drew it.
    let (piv_v, piv_i) = build_stretched_mesh([0.0, 2.0, 0.0]);
    let piv_px = render_mesh(&mut renderer, 9403, piv_v, piv_i);
    assert!(
        count_lit(&piv_px, 26, 38, 40, 56) > 10,
        "stretched quad with pivot=(0,2,0) must rasterize in upper-center band along +velocity"
    );
    assert_eq!(
        count_lit(&piv_px, 44, 64, 0, 64),
        0,
        "stretched quad with pivot=(0,2,0) must not shift sideways into right band"
    );
    assert_eq!(
        count_lit(&piv_px, 0, 64, 0, 36),
        0,
        "stretched quad with pivot=(0,2,0) must shift completely out of lower half"
    );

    // Trail ribbon check: build a horizontal trail ribbon across x in [-2, +2] at y = 0 and verify
    // it rasterizes bright pixels across the horizontal center band.
    let trails = [pm::NativeTrailInput {
        head: [2.0, 0.0, 0.0],
        width: 0.6,
        color: [255, 255, 255, 255],
        lifetime: 2.0,
        head_time: 1.0,
        width_random: 0.5,
        color_random: 0.5,
        point_offset: 0,
        point_count: 3,
        ribbon_offset: 0,
        flags: 0,
    }];
    let trail_pts = [[-2.0, 0.0, 0.0], [-0.5, 0.0, 0.0], [1.0, 0.0, 0.0]];
    let trail_times = [0.2, 0.5, 0.8];
    let trail_cfg = pm::NativeTrailBuildConfig {
        flags: pm::TRAIL_FLAG_MEASURED
            | pm::TRAIL_FLAG_FAST_DEFAULT_UV
            | pm::TRAIL_FLAG_WORLD_SPACE,
        to_world: ident_mat,
        trail_time: 1.0,
        uniform_scale: 1.0,
        maximum_size: 1.0,
        texture_scale_x: 1.0,
        view,
        width_over_trail: NativeCurve {
            scalar: 1.0,
            ..Default::default()
        },
        color_over_trail: pm::NativeGradient {
            color_max: [1.0, 1.0, 1.0, 1.0],
            color_min: [1.0, 1.0, 1.0, 1.0],
            ..Default::default()
        },
        ..Default::default()
    };
    let mut t_pos = [[0.0f32; 3]; 16];
    let mut t_idx = [0i32; 36];
    let t_out = pm::NativeParticleMeshOutputs {
        positions: t_pos.as_mut_ptr(),
        normals: std::ptr::null_mut(),
        tangents: std::ptr::null_mut(),
        colors: std::ptr::null_mut(),
        uvs: [std::ptr::null_mut(); 8],
        indices: t_idx.as_mut_ptr(),
        vertex_capacity: 16,
        index_capacity: 36,
        particle_first: std::ptr::null_mut(),
        particle_first_index: std::ptr::null_mut(),
        particle_centres: std::ptr::null_mut(),
        particle_transforms: std::ptr::null_mut(),
        particle_capacity: 0,
        _pad: 0,
    };
    let mut t_res = pm::NativeParticleMeshResult::default();
    let t_ok = (api.build_trails)(
        trails.as_ptr(),
        trails.len() as u32,
        trail_pts.as_ptr(),
        trail_pts.len() as u32,
        trail_times.as_ptr(),
        trail_times.len() as u32,
        std::ptr::null(),
        std::ptr::null(),
        0,
        &trail_cfg,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        0,
        std::ptr::null(),
        &t_out,
        &mut t_res,
    );
    assert_eq!(t_ok, 1, "build_trails failed");
    assert!(t_res.vertex_count >= 8 && t_res.index_count >= 18);
    let trail_verts: Vec<crate::protocol::Vector3> = t_pos[..t_res.vertex_count as usize]
        .iter()
        .map(|p| crate::protocol::Vector3 {
            x: p[0],
            y: p[1],
            z: p[2],
        })
        .collect();
    let trail_indices: Vec<u32> = t_idx[..t_res.index_count as usize]
        .iter()
        .map(|&i| i as u32)
        .collect();
    let trail_px = render_mesh(&mut renderer, 9404, trail_verts, trail_indices);
    assert!(
        count_lit(&trail_px, 16, 48, 28, 36) > 50,
        "particle trail ribbon must rasterize across horizontal center band"
    );
    assert_eq!(
        count_lit(&trail_px, 0, 64, 0, 20) + count_lit(&trail_px, 0, 64, 44, 64),
        0,
        "particle trail ribbon must not spill into outer vertical bands"
    );
}

#[test]
fn in_place_texture2d_apply_preserves_bind_groups_and_updates_pixels() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let dir =
        std::env::temp_dir().join(format!("unbound-inplace-tex-apply-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let shader_src = r#"
Shader "Tests/InPlaceTexApply" {
    Properties { _MainTex ("Tex", 2D) = "white" {} }
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.uv = v.uv; return o; }
            float4 frag(v2f i) : SV_Target { return _MainTex.Sample(sampler_MainTex, i.uv); }
            ENDHLSL
        }
    }
}"#;
    std::fs::write(dir.join("InPlaceTexApply.shader"), shader_src).unwrap();
    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 600000,
        device: unbound_compat::GraphicsDevice::Vulkan,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(unbound_compat::GraphicsDevice::Vulkan);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let rt_h = 9501u64;
    let mesh_h = 9502u64;
    let mat_h = 9503u64;
    let tex_h = 9504u64;
    let v3 = |x, y, z| crate::protocol::Vector3 { x, y, z };
    let v4 = |x, y| crate::protocol::Vector4 {
        x,
        y,
        z: 0.0,
        w: 0.0,
    };

    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: 4,
            height: 4,
            format: 0,
            mip_count: 1,
            data: Vec::new(),
            filter_mode: 0,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            aniso_level: 1,
            render_target: true,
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
        },
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_h,
        owned::Mesh {
            positions: vec![v3(-1.0, -1.0, 0.0), v3(3.0, -1.0, 0.0), v3(-1.0, 3.0, 0.0)],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: [
                vec![v4(0.0, 0.0), v4(2.0, 0.0), v4(0.0, 2.0)],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            indices: vec![0, 1, 2],
            submeshes: vec![crate::protocol::SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));
    let make_tex = |w: i32, h: i32, filter_mode: i32, rgba: [u8; 4]| owned::Texture {
        width: w,
        height: h,
        format: 0,
        mip_count: 1,
        data: rgba
            .iter()
            .copied()
            .cycle()
            .take((w * h * 4) as usize)
            .collect(),
        filter_mode,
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
    renderer.apply(Upload::UploadTexture(
        tex_h,
        make_tex(4, 4, 0, [255, 0, 0, 255]),
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_h,
        owned::Material {
            shader: "Tests/InPlaceTexApply".into(),
            properties: vec![(
                PropName::from("_MainTex"),
                owned::PropertyValue::Texture {
                    handle: tex_h,
                    st: [1.0, 1.0, 0.0, 0.0],
                },
            )],
            ..Default::default()
        },
    ));

    let draw_and_read = |renderer: &mut UnityRenderer| -> [u8; 4] {
        let mut batch = CommandBatch::new();
        batch.push(Command::BeginFrame {
            screen_width: 4,
            screen_height: 4,
            color_space: 0,
            fixed_game_view: false,
        });
        batch.push(Command::SetTarget {
            color: rt_h,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        batch.push(Command::Viewport([0.0, 0.0, 1.0, 1.0]));
        batch.push(Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        });
        batch.push(Command::Draw(commands::Draw {
            mesh: mesh_h,
            submesh: 0,
            material: mat_h,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
            main_texture: 0,
            clip: None,
            flip_winding: false,
            raw_winding: false,
        }));
        batch.push(Command::EndFrame);
        renderer.execute(batch);
        let px = renderer.read_pixels(rt_h, [0, 0, 4, 4], false).unwrap();
        [px[0], px[1], px[2], px[3]]
    };

    // Frame 1: initial RED texture creates material bind group.
    assert_eq!(draw_and_read(&mut renderer), [255, 0, 0, 255]);

    // Frame 2: in-place Texture2D.Apply() with GREEN pixels (same size, format, sampler)
    // must NOT bump resources.generation or recreate bind groups, yet renders GREEN.
    let gen_before = renderer.resources.generation;
    let tex_gen_before = renderer.resources.textures[&tex_h].generation;
    renderer.frame.perf = RenderPerfAccum::default();
    renderer.apply(Upload::UploadTexture(
        tex_h,
        make_tex(4, 4, 0, [0, 255, 0, 255]),
    ));
    assert_eq!(
        renderer.resources.generation, gen_before,
        "in-place Texture2D.Apply() must not bump resources.generation"
    );
    assert_eq!(
        renderer.resources.textures[&tex_h].generation, tex_gen_before,
        "in-place Texture2D.Apply() must preserve GpuTexture.generation"
    );
    assert_eq!(draw_and_read(&mut renderer), [0, 255, 0, 255]);
    assert_eq!(
        renderer.frame.perf.bg_creates, 0,
        "in-place Texture2D.Apply() must preserve material bind groups (0 bg_creates)"
    );

    // Negative control 1: changing sampler (filter_mode 0 -> 1) MUST invalidate bind groups.
    renderer.frame.perf = RenderPerfAccum::default();
    renderer.apply(Upload::UploadTexture(
        tex_h,
        make_tex(4, 4, 1, [0, 0, 255, 255]),
    ));
    assert!(
        renderer.resources.generation > gen_before,
        "sampler change must bump resources.generation"
    );
    assert_eq!(draw_and_read(&mut renderer), [0, 0, 255, 255]);
    assert!(
        renderer.frame.perf.bg_creates > 0,
        "sampler change must recreate material bind group"
    );

    // Negative control 2: resizing texture (4x4 -> 8x8) MUST invalidate bind groups.
    let gen_before_resize = renderer.resources.generation;
    renderer.frame.perf = RenderPerfAccum::default();
    renderer.apply(Upload::UploadTexture(
        tex_h,
        make_tex(8, 8, 1, [255, 255, 0, 255]),
    ));
    assert!(
        renderer.resources.generation > gen_before_resize,
        "texture resize must bump resources.generation"
    );
    assert_eq!(draw_and_read(&mut renderer), [255, 255, 0, 255]);
    assert!(
        renderer.frame.perf.bg_creates > 0,
        "texture resize must recreate material bind group"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

struct ScopedTempDir(std::path::PathBuf);
impl Drop for ScopedTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn write_skinned_rigid_root_rim_shaders(dir: &std::path::Path, prefix: &str) {
    let subject_shader = format!(
        r#"
Shader "Tests/{prefix}SkinnedRigidRootRim" {{
    SubShader {{
        Pass {{
            Cull Back ZWrite On ZTest LEqual
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma target 3.5
            float4x4 unity_ObjectToWorld;
            float4x4 unity_WorldToObject;
            float4x4 unity_MatrixVP;
            float4 _WorldSpaceCameraPos;

            struct appdata {{
                float4 vertex : POSITION;
                float3 normal : NORMAL;
                float4 uv3 : TEXCOORD3;
            }};
            struct v2f {{
                float4 pos : SV_POSITION;
                float3 worldPos : TEXCOORD0;
                float3 worldN : TEXCOORD1;
            }};

            v2f vert(appdata v) {{
                v2f o;
                float4 wp = mul(unity_ObjectToWorld, v.vertex);
                o.pos = mul(unity_MatrixVP, wp);
                o.worldPos = wp.xyz;
                float3 blendedLocalN = normalize(lerp(v.uv3.xyz, v.normal, 0.5));
                o.worldN = normalize(mul(blendedLocalN, (float3x3)unity_WorldToObject));
                return o;
            }}

            float4 frag(v2f i) : SV_Target {{
                float3 n = normalize(i.worldN);
                float3 vdir = normalize(_WorldSpaceCameraPos.xyz - i.worldPos);
                float3 ldir = normalize(float3(0.35, 0.65, -0.67));
                float ndotl = saturate(dot(n, ldir));
                float rim = pow(1.0 - saturate(dot(n, vdir)), 2.5);
                float3 col = float3(0.18, 0.42, 0.55) * (0.25 + 0.55 * ndotl) + float3(0.95, 0.98, 1.0) * rim;
                return float4(saturate(col), 1.0);
            }}
            ENDHLSL
        }}
    }}
}}"#
    );

    let ref_shader = format!(
        r#"
Shader "Tests/{prefix}SkinnedRigidRootRimRef" {{
    SubShader {{
        Pass {{
            Cull Back ZWrite On ZTest LEqual
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma target 3.5
            float4x4 unity_ObjectToWorld;
            float4x4 unity_MatrixVP;
            float4 _WorldSpaceCameraPos;

            struct appdata {{
                float4 vertex : POSITION;
                float3 normal : NORMAL;
                float4 uv3 : TEXCOORD3;
            }};
            struct v2f {{
                float4 pos : SV_POSITION;
                float3 worldPos : TEXCOORD0;
                float3 worldN : TEXCOORD1;
            }};

            v2f vert(appdata v) {{
                v2f o;
                float4 wp = mul(unity_ObjectToWorld, v.vertex);
                o.pos = mul(unity_MatrixVP, wp);
                o.worldPos = wp.xyz;
                // Exact Unity 6000.0.71f1 skinned normal in rigid root space:
                // v.normal = S * n_rest, v.uv3 = n_rest, unity_ObjectToWorld = R_rigid.
                float3 s = float3(0.8, 0.35, 0.8);
                float3 blended = normalize(lerp(v.uv3.xyz, v.uv3.xyz * s, 0.5));
                o.worldN = normalize(mul((float3x3)unity_ObjectToWorld, blended));
                return o;
            }}

            float4 frag(v2f i) : SV_Target {{
                float3 n = normalize(i.worldN);
                float3 vdir = normalize(_WorldSpaceCameraPos.xyz - i.worldPos);
                float3 ldir = normalize(float3(0.35, 0.65, -0.67));
                float ndotl = saturate(dot(n, ldir));
                float rim = pow(1.0 - saturate(dot(n, vdir)), 2.5);
                float3 col = float3(0.18, 0.42, 0.55) * (0.25 + 0.55 * ndotl) + float3(0.95, 0.98, 1.0) * rim;
                return float4(saturate(col), 1.0);
            }}
            ENDHLSL
        }}
    }}
}}"#
    );

    std::fs::write(
        dir.join(format!("{prefix}SkinnedRigidRootRim.shader")),
        subject_shader,
    )
    .unwrap();
    std::fs::write(
        dir.join(format!("{prefix}SkinnedRigidRootRimRef.shader")),
        ref_shader,
    )
    .unwrap();
}

pub(crate) fn assert_skinned_unscaled_root_rim_and_winding_parity(
    renderer: &mut UnityRenderer,
    prefix: &str,
    handle_base: u64,
) {
    let w = 64i32;
    let h = 64i32;
    let rt_h = handle_base;
    let mat_subject = handle_base + 1;
    let mat_ref = handle_base + 2;
    let mesh_rigid = handle_base + 3;
    let mesh_unscaled = handle_base + 4;
    let mesh_mirrored = handle_base + 5;

    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: w,
            height: h,
            format: 0,
            mip_count: 1,
            data: Vec::new(),
            filter_mode: 0,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            aniso_level: 1,
            render_target: true,
            random_write: false,
            auto_generate_mips: false,
            defer_mips: false,
            retain_resolve: false,
            bind_ms: false,
            depth_compare: None,
            samples: 1,
            depth_bits: 24,
            layers: 1,
            dimension: 2,
            logical: None,
            screen_order: false,
            blue_first: false,
            packed: 0,
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_subject,
        owned::Material {
            shader: format!("Tests/{prefix}SkinnedRigidRootRim"),
            ..Default::default()
        },
    ));
    renderer.apply(Upload::UpdateMaterial(
        mat_ref,
        owned::Material {
            shader: format!("Tests/{prefix}SkinnedRigidRootRimRef"),
            ..Default::default()
        },
    ));

    let build_hemisphere =
        |pos_scale: [f32; 3], norm_scale: [f32; 3], max_theta: f32| -> owned::Mesh {
            let rings = 16usize;
            let segs = 24usize;
            let mut positions = Vec::new();
            let mut normals = Vec::new();
            let mut uv3 = Vec::new();
            let mut indices = Vec::new();
            for r in 0..=rings {
                let theta = (r as f32 / rings as f32) * max_theta;
                let st = theta.sin();
                let ct = theta.cos();
                for s in 0..=segs {
                    let phi = (s as f32 / segs as f32) * std::f32::consts::TAU;
                    let nx = st * phi.cos();
                    let ny = st * phi.sin();
                    let nz = -ct;
                    positions.push(crate::protocol::Vector3 {
                        x: nx * pos_scale[0],
                        y: ny * pos_scale[1],
                        z: nz * pos_scale[2],
                    });
                    normals.push(crate::protocol::Vector3 {
                        x: nx * norm_scale[0],
                        y: ny * norm_scale[1],
                        z: nz * norm_scale[2],
                    });
                    uv3.push(crate::protocol::Vector4 {
                        x: nx,
                        y: ny,
                        z: nz,
                        w: 0.0,
                    });
                }
            }
            let stride = (segs + 1) as u32;
            for r in 0..rings as u32 {
                for s in 0..segs as u32 {
                    let a = r * stride + s;
                    let b = (r + 1) * stride + s;
                    let c = (r + 1) * stride + (s + 1);
                    let d = r * stride + (s + 1);
                    // Unity left-handed front-face winding when viewed from -Z looking +Z.
                    indices.extend_from_slice(&[a, c, b, a, d, c]);
                }
            }
            let index_count = indices.len() as i32;
            owned::Mesh {
                positions,
                normals,
                tangents: Vec::new(),
                colors: Vec::new(),
                uv: [
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    uv3,
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                ],
                indices,
                submeshes: vec![crate::protocol::SubMeshPacket {
                    index_start: 0,
                    index_count,
                    topology: 0,
                    base_vertex: 0,
                }],
            }
        };

    let scale = [0.8_f32, 0.35, 0.8];
    let neg_scale = [-0.8_f32, 0.35, 0.8];
    let rim_theta = std::f32::consts::FRAC_PI_2 * 0.92;
    let front_cap_theta = std::f32::consts::FRAC_PI_2 * 0.5;
    renderer.apply(Upload::UploadMesh(
        mesh_rigid,
        build_hemisphere(scale, scale, rim_theta),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_unscaled,
        build_hemisphere([1.0, 1.0, 1.0], [1.0, 1.0, 1.0], rim_theta),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_mirrored,
        build_hemisphere(neg_scale, neg_scale, front_cap_theta),
    ));

    let rz = 25.0_f32.to_radians();
    let rx = 18.0_f32.to_radians();
    let (sz, cz) = rz.sin_cos();
    let (sx, cx) = rx.sin_cos();
    let r_col0 = [cz, sz, 0.0];
    let r_col1 = [-sz * cx, cz * cx, sx];
    let r_col2 = [sz * sx, -cz * sx, cx];
    let rigid_model: [f32; 16] = [
        r_col0[0], r_col0[1], r_col0[2], 0.0, r_col1[0], r_col1[1], r_col1[2], 0.0, r_col2[0],
        r_col2[1], r_col2[2], 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let scaled_model: [f32; 16] = [
        r_col0[0] * scale[0],
        r_col0[1] * scale[0],
        r_col0[2] * scale[0],
        0.0,
        r_col1[0] * scale[1],
        r_col1[1] * scale[1],
        r_col1[2] * scale[1],
        0.0,
        r_col2[0] * scale[2],
        r_col2[1] * scale[2],
        r_col2[2] * scale[2],
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ];

    let cam_view: [f32; 16] = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, -2.4, 1.0,
    ];
    let fov = 45.0_f32.to_radians();
    let f = 1.0 / (fov * 0.5).tan();
    let n = 0.1_f32;
    let far = 20.0_f32;
    let cam_proj: [f32; 16] = [
        f,
        0.0,
        0.0,
        0.0,
        0.0,
        f,
        0.0,
        0.0,
        0.0,
        0.0,
        -(far + n) / (far - n),
        -1.0,
        0.0,
        0.0,
        -(2.0 * far * n) / (far - n),
        0.0,
    ];

    let render_case = |r: &mut UnityRenderer,
                       mesh: u64,
                       material: u64,
                       model: [f32; 16],
                       flip_winding: bool|
     -> Vec<u8> {
        let mut b = CommandBatch::new();
        b.push(Command::BeginFrame {
            screen_width: w,
            screen_height: h,
            color_space: 0,
            fixed_game_view: false,
        });
        b.push(Command::SetTarget {
            color: rt_h,
            depth: rt_h,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        b.push(Command::Viewport([0.0, 0.0, w as f32, h as f32]));
        b.push(Command::Clear {
            flags: commands::clear::COLOR | commands::clear::DEPTH,
            color: [0.0, 0.0, 0.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        b.push(Command::Camera {
            view: cam_view,
            projection: cam_proj,
            clip_planes: Some([n, far]),
            flags: 0,
        });
        b.push(Command::Draw(commands::Draw {
            mesh,
            submesh: 0,
            material,
            pass: 0,
            model,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
            main_texture: 0,
            clip: None,
            flip_winding,
            raw_winding: false,
        }));
        b.push(Command::EndFrame);
        r.execute(b);
        r.read_pixels(rt_h, [0, 0, w, h], false).unwrap()
    };

    let diff_metrics = |a: &[u8], b: &[u8]| -> (f64, u8, f64) {
        let mut sum = 0u64;
        let mut max_px = 0u8;
        let mut max_tile_mean = 0.0f64;
        let wu = w as usize;
        let hu = h as usize;
        for i in (0..a.len()).step_by(4) {
            for c in 0..3 {
                let d = a[i + c].abs_diff(b[i + c]);
                sum += d as u64;
                max_px = max_px.max(d);
            }
        }
        for ty in (0..hu).step_by(8) {
            for tx in (0..wu).step_by(8) {
                let mut tsum = 0u64;
                let mut tcount = 0u64;
                for y in ty..(ty + 8).min(hu) {
                    for x in tx..(tx + 8).min(wu) {
                        let idx = (y * wu + x) * 4;
                        for c in 0..3 {
                            tsum += a[idx + c].abs_diff(b[idx + c]) as u64;
                            tcount += 1;
                        }
                    }
                }
                max_tile_mean = max_tile_mean.max(tsum as f64 / tcount.max(1) as f64);
            }
        }
        (sum as f64 / ((wu * hu * 3) as f64), max_px, max_tile_mean)
    };

    let count_lit = |px: &[u8]| -> usize {
        px.chunks_exact(4)
            .filter(|c| c[0] > 8 || c[1] > 8 || c[2] > 8)
            .count()
    };

    let ref_px = render_case(renderer, mesh_rigid, mat_ref, rigid_model, false);
    let fixed_px = render_case(renderer, mesh_rigid, mat_subject, rigid_model, false);
    let buggy_px = render_case(renderer, mesh_unscaled, mat_subject, scaled_model, false);

    let ref_lit = count_lit(&ref_px);
    assert!(
        ref_lit > 400,
        "{prefix}: hemisphere must cover substantial screen area (lit={ref_lit})"
    );

    let (fixed_mae, fixed_max, fixed_tile) = diff_metrics(&fixed_px, &ref_px);
    assert!(
        fixed_mae <= 0.5 && fixed_max <= 2 && fixed_tile <= 1.0,
        "{prefix}: unscaled rigid-root skinned draw must match Unity 6000.0.71f1 normal/rim reference \
         (mae={fixed_mae:.3}, max={fixed_max}, max_8x8_tile_mae={fixed_tile:.3})"
    );

    // Negative control: old scaled-model path diverges strongly along the rim (S^-1 inverse-transpose
    // skews the blended normal and amplifies Fresnel brightening).
    let (buggy_mae, buggy_max, buggy_tile) = diff_metrics(&buggy_px, &ref_px);
    assert!(
        buggy_max >= 25 && buggy_tile >= 8.0,
        "{prefix}: scaled-model control must reproduce severe rim/normal divergence \
         (mae={buggy_mae:.3}, max={buggy_max}, max_8x8_tile_mae={buggy_tile:.3})"
    );

    // Negative-scale mirrored rigid-root control:
    // Use unrotated rigid model (`IDENTITY`) so every triangle on the front hemisphere faces the
    // camera (`-Z`). `det(S) < 0` inverts triangle winding in rigid root space while
    // `det(IDENTITY) > 0`, so `flip_winding = true` is required under `Cull Back`.
    let mirrored_fixed_px = render_case(renderer, mesh_mirrored, mat_subject, IDENTITY, true);
    let mirrored_culled_px = render_case(renderer, mesh_mirrored, mat_subject, IDENTITY, false);
    let mirrored_lit = count_lit(&mirrored_fixed_px);
    let culled_lit = count_lit(&mirrored_culled_px);
    assert!(
        mirrored_lit > 200,
        "{prefix}: mirrored rigid-root skinned draw with flip_winding=true must be visible (lit={mirrored_lit})"
    );
    assert_eq!(
        culled_lit, 0,
        "{prefix}: negative control: mirrored rigid-root draw without flip_winding must be back-face culled"
    );
}

/// Headless GPU pixel-readback regression for bone-skinned meshes under non-uniform and negative
/// scale on the primary wgpu backend (Vulkan/Metal).
#[test]
fn skinned_unscaled_root_rigid_model_rim_and_winding_parity() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let dir = std::env::temp_dir().join(format!(
        "unbound-skinned-rigid-root-rim-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let _guard = ScopedTempDir(dir.clone());

    write_skinned_rigid_root_rim_shaders(&dir, "Vk");

    #[cfg(target_os = "macos")]
    let device_kind = unbound_compat::GraphicsDevice::Metal;
    #[cfg(not(target_os = "macos"))]
    let device_kind = unbound_compat::GraphicsDevice::Vulkan;

    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 6000071,
        device: device_kind,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(device_kind);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    assert_skinned_unscaled_root_rim_and_winding_parity(&mut renderer, "Vk", 9601);
}

/// Headless GPU pixel-readback regression verifying that an uncompressed RGBA32 UI sprite
/// preserves crisp thin highlight arcs against dark borders bit-for-bit (`MAE == 0`,
/// `max_tile_diff == 0`), whereas forcing ETC2_RGBA8 block compression introduces localized
/// highlight-arc artefacts (`max_diff >= 15`) that can hide behind a low full-frame mean.
#[test]
#[cfg(feature = "desktop")]
fn uncompressed_ui_sprite_vs_etc2_highlight_arc_pixel_parity() {
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
    });
    let Ok(adapter) =
        crate::device::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
    else {
        return;
    };
    let Ok((device, queue)) =
        crate::device::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
    else {
        return;
    };

    let dir = std::env::temp_dir().join(format!(
        "unbound-ui-sprite-etc2-arc-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let _guard = ScopedTempDir(dir.clone());

    let shader_src = r#"
Shader "Tests/UiSpriteBlit" {
    Properties { _MainTex ("Tex", 2D) = "white" {} }
    SubShader {
        Pass {
            Cull Off ZWrite Off ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; o.uv = float2(v.uv.x, 1.0 - v.uv.y); return o; }
            float4 frag(v2f i) : SV_Target { return _MainTex.Sample(sampler_MainTex, i.uv); }
            ENDHLSL
        }
    }
}"#;
    std::fs::write(dir.join("UiSpriteBlit.shader"), shader_src).unwrap();

    #[cfg(target_os = "macos")]
    let device_kind = unbound_compat::GraphicsDevice::Metal;
    #[cfg(not(target_os = "macos"))]
    let device_kind = unbound_compat::GraphicsDevice::Vulkan;

    let resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
    let compiled = compiled::CompiledPrograms::new(Some(unbound_shaders::Settings {
        unity_version: 6000071,
        device: device_kind,
        ..Default::default()
    }));
    let presented = Arc::new(Mutex::new(None));
    let conventions = DeviceConventions::of(device_kind);
    let mut renderer = UnityRenderer::new(
        adapter,
        device,
        queue,
        resolver,
        compiled,
        presented,
        conventions,
        false,
        None,
    );

    let w = 64u32;
    let h = 64u32;
    let mut src_rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 + 0.5 - 32.0;
            let dy = y as f32 + 0.5 - 32.0;
            let r = (dx * dx + dy * dy).sqrt();
            let angle = dy.atan2(dx);
            let px = if r > 28.0 {
                [0, 0, 0, 0]
            } else if r > 24.5 {
                [22, 18, 56, 255]
            } else if (20.5..=23.5).contains(&r) && (-2.4..=-0.6).contains(&angle) {
                [255, 252, 210, 255]
            } else if (18.5..20.5).contains(&r) && (-2.4..=-0.6).contains(&angle) {
                [255, 118, 12, 255]
            } else {
                [24, 152, 178, 255]
            };
            let idx = ((y * w + x) * 4) as usize;
            src_rgba[idx..idx + 4].copy_from_slice(&px);
        }
    }

    let etc2_bytes = unbound_assets::texture::compress_etc2_rgba8(&src_rgba, w, h);

    let rt_h = 9701u64;
    let mesh_h = 9702u64;
    let mat_uncomp = 9703u64;
    let mat_etc2 = 9704u64;
    let tex_uncomp = 9705u64;
    let tex_etc2 = 9706u64;

    let v3 = |x, y, z| crate::protocol::Vector3 { x, y, z };
    let v4 = |x, y| crate::protocol::Vector4 {
        x,
        y,
        z: 0.0,
        w: 0.0,
    };

    renderer.apply(Upload::UploadTexture(
        rt_h,
        owned::Texture {
            width: w as i32,
            height: h as i32,
            format: 0,
            mip_count: 1,
            data: Vec::new(),
            filter_mode: 0,
            wrap_u: 1,
            wrap_v: 1,
            wrap_w: 1,
            aniso_level: 1,
            render_target: true,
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
        },
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_h,
        owned::Mesh {
            positions: vec![v3(-1.0, -1.0, 0.0), v3(3.0, -1.0, 0.0), v3(-1.0, 3.0, 0.0)],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv: [
                vec![v4(0.0, 0.0), v4(2.0, 0.0), v4(0.0, 2.0)],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            indices: vec![0, 1, 2],
            submeshes: vec![crate::protocol::SubMeshPacket {
                index_start: 0,
                index_count: 3,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));

    let make_sprite_tex = |format: i32, data: Vec<u8>| owned::Texture {
        width: w as i32,
        height: h as i32,
        format,
        mip_count: 1,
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

    renderer.apply(Upload::UploadTexture(
        tex_uncomp,
        make_sprite_tex(0, src_rgba.clone()),
    ));
    renderer.apply(Upload::UploadTexture(
        tex_etc2,
        make_sprite_tex(47, etc2_bytes),
    ));

    for (mat, tex) in [(mat_uncomp, tex_uncomp), (mat_etc2, tex_etc2)] {
        renderer.apply(Upload::UpdateMaterial(
            mat,
            owned::Material {
                shader: "Tests/UiSpriteBlit".into(),
                properties: vec![(
                    PropName::from("_MainTex"),
                    owned::PropertyValue::Texture {
                        handle: tex,
                        st: [1.0, 1.0, 0.0, 0.0],
                    },
                )],
                ..Default::default()
            },
        ));
    }

    let draw_and_read = |r: &mut UnityRenderer, mat: u64| -> Vec<u8> {
        let mut batch = CommandBatch::new();
        batch.push(Command::BeginFrame {
            screen_width: w as i32,
            screen_height: h as i32,
            color_space: 0,
            fixed_game_view: false,
        });
        batch.push(Command::SetTarget {
            color: rt_h,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        batch.push(Command::Viewport([0.0, 0.0, w as f32, h as f32]));
        batch.push(Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        });
        batch.push(Command::Draw(commands::Draw {
            mesh: mesh_h,
            submesh: 0,
            material: mat,
            pass: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
            main_texture: 0,
            clip: None,
            flip_winding: false,
            raw_winding: false,
        }));
        batch.push(Command::EndFrame);
        r.execute(batch);
        r.read_pixels(rt_h, [0, 0, w as i32, h as i32], false)
            .unwrap()
    };

    let uncomp_px = draw_and_read(&mut renderer, mat_uncomp);
    let etc2_px = draw_and_read(&mut renderer, mat_etc2);

    let tile_stats = |rendered: &[u8], reference: &[u8]| -> (f64, u8, f64) {
        let wu = w as usize;
        let hu = h as usize;
        let mut sum = 0u64;
        let mut max_diff = 0u8;
        let mut max_tile_mae = 0.0f64;
        for i in (0..rendered.len()).step_by(4) {
            for c in 0..4 {
                let d = rendered[i + c].abs_diff(reference[i + c]);
                sum += d as u64;
                max_diff = max_diff.max(d);
            }
        }
        for ty in (0..hu).step_by(8) {
            for tx in (0..wu).step_by(8) {
                let mut tsum = 0u64;
                let mut tcount = 0u64;
                for y in ty..(ty + 8).min(hu) {
                    for x in tx..(tx + 8).min(wu) {
                        let idx = (y * wu + x) * 4;
                        for c in 0..4 {
                            tsum += rendered[idx + c].abs_diff(reference[idx + c]) as u64;
                            tcount += 1;
                        }
                    }
                }
                max_tile_mae = max_tile_mae.max(tsum as f64 / tcount.max(1) as f64);
            }
        }
        (sum as f64 / (wu * hu * 4) as f64, max_diff, max_tile_mae)
    };

    let (u_mae, u_max, u_tile) = tile_stats(&uncomp_px, &src_rgba);
    assert_eq!(
        u_max, 0,
        "uncompressed UI sprite must render bit-for-bit exact (mae={u_mae:.4}, max={u_max}, tile={u_tile:.4})"
    );

    let (e_mae, e_max, e_tile) = tile_stats(&etc2_px, &src_rgba);
    assert!(
        e_max >= 15 && e_tile >= 2.0,
        "ETC2_RGBA8 control must exhibit localized highlight-arc error (mae={e_mae:.4}, max={e_max}, tile={e_tile:.4})"
    );
}
