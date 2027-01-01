//! Parallel batch pre-compilation of cold compute kernels, graphics shader variants, and render
//! pipelines before `UnityRenderer::execute` processes a `CommandBatch`.
//!
//! On cold-cache frames (such as entering Play Mode on a scene with many VFX compute kernels and
//! `DOTS_INSTANCING_ON` / Play-only graphics variants), all cold shaders in the incoming batch
//! otherwise compile serially on one thread. This pass scans the batch with zero heap allocations
//! on warm frames and, whenever at least two unique cold compile/PSO jobs are discovered, compiles
//! them across a bounded scoped thread pool (HLSL -> WGSL, Naga -> backend shader, GPU library,
//! and pipeline state creation) before handing the populated caches back to `execute`.

use super::*;
use crate::async_shader::VariantKey;
use crate::compiled::{Depthless, ProgramGpu, PsoBuildInputs};
use crate::executor::compute::{KernelGpu, KernelKey, KernelLookup};
use std::sync::atomic::{AtomicUsize, Ordering};
use unbound_shaders::Program;
#[cfg(feature = "runtime-shader-compile")]
use unbound_shaders::{ShaderCompiler, compute::ComputeProgram};

/// Copy-only summary of a bound render target sufficient to compute [`PipelineKey`] without
/// allocating `Arc<Target>` or `wgpu::TextureView`s during the pre-compilation scan.
#[derive(Clone, Copy)]
struct ScanTarget {
    width: u32,
    height: u32,
    format: Option<wgpu::TextureFormat>,
    depth_format: Option<wgpu::TextureFormat>,
    samples: u32,
    screen_like: bool,
    alpha_one: bool,
    any_alpha_one: bool,
    extra_formats: [Option<wgpu::TextureFormat>; 7],
    extra_alpha_one: [bool; 7],
    packed_formats: [wgpu::MetalPackedFormat; 8],
    format_id: Option<u32>,
}

impl ScanTarget {
    fn from_target(t: &Target) -> Self {
        let mut extra_alpha_one = [false; 7];
        for (i, e) in t.extra.iter().enumerate().take(7) {
            extra_alpha_one[i] = e.alpha_one;
        }
        Self {
            width: t.width,
            height: t.height,
            format: t.format,
            depth_format: t.depth_format,
            samples: t.samples,
            screen_like: t.screen_like,
            alpha_one: t.alpha_one,
            any_alpha_one: t.any_alpha_one,
            extra_formats: t.extra_formats(),
            extra_alpha_one,
            packed_formats: t.packed_formats(),
            format_id: (t.format_id != 0).then_some(t.format_id),
        }
    }

    #[inline]
    fn format_key(&self) -> TargetFormatKey {
        let mut alpha_one_mask = u8::from(self.alpha_one);
        for (i, &a) in self.extra_alpha_one.iter().enumerate() {
            if a {
                alpha_one_mask |= 1u8 << (i + 1);
            }
        }
        TargetFormatKey {
            format: self.format,
            depth: self.depth_format,
            samples: self.samples,
            extra: self.extra_formats,
            packed: self.packed_formats,
            alpha_one_mask,
        }
    }
}

struct VariantPrecompileJob {
    key: VariantKey,
    pruned_key: Option<VariantKey>,
    extra_aliases: Vec<VariantKey>,
    shader: String,
    source: Program,
    pipeline_keys: Vec<PipelineKey>,
}

struct PipelinePrecompileJob {
    program_id: u32,
    key: PipelineKey,
    inputs: PsoBuildInputs,
}

enum PrecompileJob {
    Compute(KernelKey),
    Variant(Box<VariantPrecompileJob>),
    Pipeline(Box<PipelinePrecompileJob>),
}

type PipelineBuildOutcome = Result<
    (wgpu::RenderPipeline, Option<Result<Depthless, String>>),
    (String, Option<Result<Depthless, String>>),
>;

enum PrecompileOutcome {
    Compute {
        key: KernelKey,
        result: Result<Arc<KernelGpu>, String>,
    },
    Variant {
        key: VariantKey,
        pruned_key: Option<VariantKey>,
        extra_aliases: Vec<VariantKey>,
        from_bundle: bool,
        shader: String,
        result: Result<(ProgramGpu, Vec<(PipelineKey, String)>), String>,
    },
    Pipeline {
        program_id: u32,
        key: PipelineKey,
        result: PipelineBuildOutcome,
    },
}

struct ScanState<'a> {
    color_space: i32,
    screen_size: (u32, u32),
    in_screen_frame: bool,
    screen_stand_in: u64,
    no_srgb_write: bool,
    gamma_framebuffer_srgb: bool,
    overlay: bool,
    wireframe: bool,
    point_mode: bool,
    invert_culling: bool,
    state_flags: u8,
    state_override: Option<commands::StateOverride>,
    depth_bias: [f32; 2],
    uav_textures: [u64; 8],
    view_is_identity: bool,
    target: Option<ScanTarget>,
    kw_set_id: Option<u32>,
    keywords_dirty: bool,
    pass_tags_id: Option<u32>,
    pass_tags: &'a [PropName],
    graphics_stopped: bool,
    // One-shot draw modifiers consumed by the next Command::Draw.
    dots_flip: Option<bool>,
    has_instanced_batch: bool,
    has_mesh_instance: bool,
    has_draw_setup: bool,
    draw_shape: Option<DrawShape>,
    draw_indices_16: bool,
    draw_index_range: Option<(u32, u32)>,
}

impl UnityRenderer {
    /// Pre-compiles cold compute kernels, synchronous graphics shader variants, and render
    /// pipelines referenced by `batch` in parallel before executing the batch.
    ///
    /// Runs on both runtime-compiler builds and precompiled `shaders.ushader` bundles (desktop
    /// standalone, Android Vulkan/GLES3, iOS Metal). On backends that forbid off-thread pipeline
    /// creation (OpenGL / GLES3), worker threads still run bundle decompression, Naga WGSL parsing
    /// and validation, and bind-group/pipeline-layout construction in parallel via
    /// [`compiled::build_program_gpu`] (which makes zero GL calls), leaving only GLSL codegen and
    /// driver linking to the render thread.
    pub(super) fn precompile_batch(&mut self, batch: &CommandBatch) {
        if batch.is_empty() {
            return;
        }
        let precompiled = self.shaders.compiled.precompiled().cloned();
        #[cfg(feature = "runtime-shader-compile")]
        let worker_settings = self.shaders.compiled.worker_settings().cloned();
        #[cfg(not(feature = "runtime-shader-compile"))]
        let worker_settings: Option<()> = None;

        if precompiled.is_none() && worker_settings.is_none() {
            return;
        }
        let build_pso_on_worker =
            !self.gpu.is_gles && self.shaders.compiled.worker_gpu_create_allowed();

        let jobs = self.collect_precompile_jobs(batch, build_pso_on_worker);
        if jobs.len() < 2 {
            return;
        }

        let max_workers = std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(4)
            .saturating_sub(2)
            .clamp(2, 4);
        let worker_count = jobs.len().min(max_workers);
        let next_idx = AtomicUsize::new(0);
        let device = self.gpu.device.clone();
        let storage_caps = self.gpu.storage_caps;
        let main_texture_layout = self.shaders.pipelines.texture_layout.clone();
        let pipeline_cache = self.gpu.pipeline_cache.as_deref();

        let worker_fn = || -> Vec<(usize, PrecompileOutcome)> {
            #[cfg(feature = "runtime-shader-compile")]
            let mut local_compiler: Option<Result<ShaderCompiler, String>> = None;
            let mut local_native_placeholder: Option<wgpu::ShaderModule> = None;
            let mut out = Vec::new();
            loop {
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                let Some(job) = jobs.get(idx) else {
                    break;
                };
                let outcome = match job {
                    PrecompileJob::Compute(key) => {
                        let compiled_res = if let Some(bundle) = precompiled.as_deref()
                            && let Some(hit) = compute::lookup_precompiled_compute_kernel(
                                bundle,
                                &key.file,
                                &key.kernel,
                                &key.keywords,
                            ) {
                            Ok(compute::specialize_precompiled_kernel_formats(
                                hit,
                                &key.formats,
                            ))
                        } else {
                            #[cfg(feature = "runtime-shader-compile")]
                            {
                                if let Some(settings) = worker_settings.as_ref() {
                                    let compiler = local_compiler.get_or_insert_with(|| {
                                        settings.compiler().map_err(|e| format!("{e:#}"))
                                    });
                                    match compiler {
                                        Ok(compiler) => std::fs::read_to_string(&key.file)
                                            .map_err(|e| format!("reading {}: {e}", key.file))
                                            .and_then(|source| {
                                                let program = ComputeProgram {
                                                    file: key.file.clone().into(),
                                                    source,
                                                };
                                                compiler
                                                    .compile_kernel(
                                                        &program,
                                                        &key.kernel,
                                                        &key.keywords,
                                                        &key.formats,
                                                    )
                                                    .map_err(|e| format!("{e:#}"))
                                            }),
                                        Err(err) => Err(err.clone()),
                                    }
                                } else {
                                    Err(format!(
                                        "precompiled compute kernel `{}`::{} not found in bundle",
                                        key.file, key.kernel
                                    ))
                                }
                            }
                            #[cfg(not(feature = "runtime-shader-compile"))]
                            {
                                Err(format!(
                                    "precompiled compute kernel `{}`::{} not found in bundle",
                                    key.file, key.kernel
                                ))
                            }
                        };
                        let result = compiled_res.and_then(|compiled| {
                            compute::build_kernel_gpu(
                                &device,
                                storage_caps,
                                pipeline_cache,
                                &key.file,
                                &key.kernel,
                                compiled,
                            )
                        });
                        PrecompileOutcome::Compute {
                            key: key.clone(),
                            result,
                        }
                    }
                    PrecompileJob::Variant(vjob) => {
                        let lookup_kws = vjob
                            .pruned_key
                            .as_ref()
                            .map_or(vjob.key.keywords.as_slice(), |pk| pk.keywords.as_slice());
                        let mut from_bundle = false;
                        let compiled_res = if let Some(bundle) = precompiled.as_deref()
                            && let Some(hit) = bundle.lookup_graphics(
                                &vjob.shader,
                                &vjob.source,
                                lookup_kws,
                                vjob.key.linear,
                                &vjob.key.uav_formats,
                            ) {
                            from_bundle = true;
                            Ok(hit)
                        } else {
                            #[cfg(feature = "runtime-shader-compile")]
                            {
                                if let Some(settings) = worker_settings.as_ref() {
                                    let compiler = local_compiler.get_or_insert_with(|| {
                                        settings.compiler().map_err(|e| format!("{e:#}"))
                                    });
                                    match compiler {
                                        Ok(compiler) => compiler
                                            .compile_with_uav_formats(
                                                &vjob.source,
                                                &vjob.key.keywords,
                                                vjob.key.linear,
                                                &vjob.key.uav_formats,
                                            )
                                            .map_err(|e| format!("{e:#}")),
                                        Err(err) => Err(err.clone()),
                                    }
                                } else {
                                    Err("no precompiled variant in bundle".to_string())
                                }
                            }
                            #[cfg(not(feature = "runtime-shader-compile"))]
                            {
                                Err("no precompiled variant in bundle".to_string())
                            }
                        };
                        let result = compiled_res.and_then(|program| {
                            let mut gpu = compiled::build_program_gpu(
                                &device,
                                storage_caps,
                                &vjob.shader,
                                program,
                                vjob.key.linear,
                                &main_texture_layout,
                                &mut local_native_placeholder,
                            )?;
                            let mut failed_psos = Vec::new();
                            if build_pso_on_worker {
                                for &raw_pk in &vjob.pipeline_keys {
                                    let pk = gpu.canonicalize_pipeline_key(raw_pk);
                                    if gpu.pipelines.contains_key(&pk) {
                                        continue;
                                    }
                                    match compiled::build_render_pipeline_for_program(
                                        &device,
                                        &gpu.shader,
                                        &gpu.layout,
                                        &gpu.vertex,
                                        &gpu.fragment,
                                        gpu.fragment_meta,
                                        &gpu.program,
                                        gpu.vertex_stream_mask,
                                        gpu.native_stages.as_ref(),
                                        gpu.depthless.as_ref(),
                                        pk,
                                        pipeline_cache,
                                    ) {
                                        Ok((pipeline, depthless)) => {
                                            if gpu.depthless.is_none()
                                                && let Some(d) = depthless
                                            {
                                                gpu.depthless = Some(d);
                                            }
                                            gpu.pipelines.entry(pk).or_insert(pipeline);
                                        }
                                        Err((reason, depthless)) => {
                                            if gpu.depthless.is_none()
                                                && let Some(d) = depthless
                                            {
                                                gpu.depthless = Some(d);
                                            }
                                            failed_psos.push((pk, reason));
                                        }
                                    }
                                }
                            }
                            Ok((gpu, failed_psos))
                        });
                        PrecompileOutcome::Variant {
                            key: vjob.key.clone(),
                            pruned_key: vjob.pruned_key.clone(),
                            extra_aliases: vjob.extra_aliases.clone(),
                            from_bundle,
                            shader: vjob.shader.clone(),
                            result,
                        }
                    }
                    PrecompileJob::Pipeline(pjob) => {
                        let result = compiled::build_render_pipeline_for_program(
                            &device,
                            &pjob.inputs.shader,
                            &pjob.inputs.layout,
                            &pjob.inputs.vertex,
                            &pjob.inputs.fragment,
                            pjob.inputs.fragment_meta,
                            &pjob.inputs.program,
                            pjob.inputs.vertex_stream_mask,
                            pjob.inputs.native_stages.as_ref(),
                            pjob.inputs.depthless.as_ref(),
                            pjob.key,
                            pipeline_cache,
                        );
                        PrecompileOutcome::Pipeline {
                            program_id: pjob.program_id,
                            key: pjob.key,
                            result,
                        }
                    }
                };
                out.push((idx, outcome));
            }
            out
        };

        let mut all_outcomes: Vec<(usize, PrecompileOutcome)> = Vec::with_capacity(jobs.len());
        std::thread::scope(|s| {
            let mut handles = Vec::with_capacity(worker_count - 1);
            for _ in 1..worker_count {
                handles.push(s.spawn(&worker_fn));
            }
            all_outcomes.extend(worker_fn());
            for handle in handles {
                if let Ok(mut part) = handle.join() {
                    all_outcomes.append(&mut part);
                }
            }
        });
        all_outcomes.sort_unstable_by_key(|(idx, _)| *idx);

        let mut gles_precompile_ids: Vec<u32> = Vec::new();
        for (_, outcome) in all_outcomes {
            match outcome {
                PrecompileOutcome::Compute { key, result } => {
                    if let Err(e) = &result {
                        tracing::error!(
                            "compute kernel `{}` of {} cannot run: {e}",
                            key.kernel,
                            key.file
                        );
                    }
                    self.shaders.kernels.insert(key, result);
                }
                PrecompileOutcome::Variant {
                    key,
                    pruned_key,
                    extra_aliases,
                    from_bundle,
                    shader,
                    result,
                } => {
                    if let Some(id) = self.shaders.compiled.install_precompiled_variant(
                        key,
                        pruned_key,
                        extra_aliases,
                        from_bundle,
                        &shader,
                        result,
                    ) && self.gpu.is_gles
                    {
                        gles_precompile_ids.push(id);
                    }
                }
                PrecompileOutcome::Pipeline {
                    program_id,
                    key,
                    result,
                } => {
                    self.shaders
                        .compiled
                        .install_precompiled_pipeline(program_id, key, result);
                }
            }
        }
        if self.gpu.is_gles && !gles_precompile_ids.is_empty() {
            gles_precompile_ids.sort_unstable();
            gles_precompile_ids.dedup();
            let requests: Vec<wgpu::GlesProgramPrecompile<'_>> = gles_precompile_ids
                .iter()
                .filter_map(|&id| self.shaders.compiled.gles_precompile_descriptor(id))
                .collect();
            if !requests.is_empty() {
                self.gpu.device.precompile_gles_programs(&requests);
            }
        }
    }

    fn collect_precompile_jobs(
        &mut self,
        batch: &CommandBatch,
        build_pso_on_worker: bool,
    ) -> Vec<PrecompileJob> {
        let async_enabled = self.shaders.compiled.async_compilation_enabled();
        let mut formats = std::mem::take(&mut self.shaders.compute_bindings.formats);
        let mut sim_keywords = std::mem::take(&mut self.batch.precompile_keywords);
        sim_keywords.clear();
        let mut pass_indices = std::mem::take(&mut self.batch.pass_indices_scratch);
        pass_indices.clear();

        let mut jobs: Vec<PrecompileJob> = Vec::new();
        // Lazy deduplication maps: stay unallocated on steady-state warm frames.
        let mut seen_kernels: HashSet<KernelKey> = HashSet::default();
        let mut seen_variants: HashMap<VariantKey, usize> = HashMap::default();
        let mut seen_pipelines: HashSet<(u32, PipelineKey)> = HashSet::default();
        // Materials mutated inline via `Command::UpdateMaterial` in this batch: stack-backed set
        // keeps warm frames with <= 16 inline material updates heap-allocation-free while skipping
        // only draws referencing mutated handles instead of aborting precompilation for all others.
        let mut dirty_materials = DirtyMaterials::new();

        let mut scan = ScanState {
            color_space: self.targets.color_space,
            screen_size: self.targets.screen_size,
            in_screen_frame: self.targets.in_screen_frame,
            screen_stand_in: self.targets.screen_stand_in,
            no_srgb_write: self.state.no_srgb_write,
            gamma_framebuffer_srgb: self.state.gamma_framebuffer_srgb,
            overlay: self.state.overlay,
            wireframe: self.state.wireframe,
            point_mode: self.state.point_mode,
            invert_culling: self.state.invert_culling,
            state_flags: self.state.state_flags,
            state_override: self.state.state_override,
            depth_bias: self.state.depth_bias,
            uav_textures: self.shader_state.uav_textures,
            view_is_identity: self.state.view == IDENTITY,
            target: self.state.target.as_deref().map(ScanTarget::from_target),
            kw_set_id: Some(self.shader_state.keyword_set),
            keywords_dirty: false,
            pass_tags_id: Some(self.shader_state.pass_tags_id),
            pass_tags: &self.shader_state.pass_tags,
            graphics_stopped: false,
            dots_flip: self.state.dots.map(|d| {
                d.header[commands::DOTS_HEADER_FLAGS] & commands::DOTS_FLAG_FLIP_WINDING != 0
            }),
            has_instanced_batch: self.state.instanced_batch.is_some(),
            has_mesh_instance: self.state.mesh_instance.is_some(),
            has_draw_setup: self.state.draw_setup.is_some(),
            draw_shape: self.state.draw_shape,
            draw_indices_16: self
                .state
                .draw_indices
                .is_some_and(|(_, size, _, _)| size == commands::DRAW_INDEX_SIZE),
            draw_index_range: self
                .state
                .draw_index_range
                .map(|(first, count, _)| (first, count)),
        };

        for cmd in batch.iter() {
            match cmd {
                &Command::BeginFrame {
                    screen_width,
                    screen_height,
                    color_space,
                    ..
                } => {
                    scan.screen_size = (screen_width.max(1) as u32, screen_height.max(1) as u32);
                    scan.color_space = color_space.clamp(0, 1);
                    scan.in_screen_frame = true;
                    scan.target = None;
                    scan.depth_bias = [0.0; 2];
                    scan.state_override = None;
                    scan.has_instanced_batch = false;
                    scan.draw_index_range = None;
                }
                Command::EndFrame => {
                    scan.in_screen_frame = false;
                }
                &Command::ColorSpace(space) => {
                    scan.color_space = space.clamp(0, 1);
                }
                &Command::ScreenStandIn(texture) => {
                    scan.screen_stand_in = texture;
                }
                &Command::SetTarget {
                    color,
                    depth,
                    mip,
                    slice,
                    extra,
                } => {
                    let extra_handles = batch.targets(extra);
                    scan.target =
                        self.scan_resolve_target(&scan, color, depth, mip, slice, extra_handles);
                }
                &Command::Camera { view, flags, .. } => {
                    scan.view_is_identity = view == IDENTITY;
                    scan.overlay = flags & commands::camera::OVERLAY != 0;
                    scan.invert_culling = flags & commands::camera::INVERT_CULLING != 0;
                    scan.wireframe = flags & commands::camera::WIREFRAME != 0;
                    scan.point_mode = flags & commands::camera::POINT_MODE != 0;
                    scan.state_flags = pack_state_flags(
                        scan.overlay,
                        scan.invert_culling,
                        scan.wireframe,
                        scan.point_mode,
                    );
                    scan.no_srgb_write = flags & commands::camera::NO_SRGB_WRITE != 0;
                    scan.gamma_framebuffer_srgb =
                        flags & commands::camera::GAMMA_FRAMEBUFFER_SRGB != 0;
                }
                &Command::DepthBias { bias, slope } => {
                    let sign = if self.gpu.conventions.reversed_z {
                        -1.0
                    } else {
                        1.0
                    };
                    scan.depth_bias = [bias * sign, slope * sign];
                }
                &Command::StateOverride(o) => {
                    scan.state_override = o;
                }
                Command::Global(name, value) => {
                    if let Some(r) = self
                        .shader_state
                        .known_props
                        .random_write_targets
                        .iter()
                        .position(|k| k == name)
                    {
                        scan.uav_textures[r] = match value {
                            owned::PropertyValue::Texture { handle, .. } => *handle,
                            _ => 0,
                        };
                    }
                }
                &Command::Keyword(name, on) => {
                    if !scan.keywords_dirty {
                        sim_keywords.clear();
                        sim_keywords.extend_from_slice(&self.shader_state.keywords);
                        scan.keywords_dirty = true;
                    }
                    let present = sim_keywords.iter().position(|k| *k == name);
                    let changed = match (present, on) {
                        (None, true) => {
                            sim_keywords.push(name);
                            true
                        }
                        (Some(i), false) => {
                            sim_keywords.remove(i);
                            true
                        }
                        _ => false,
                    };
                    if changed {
                        self.shader_state.keyword_scratch.clear();
                        self.shader_state
                            .keyword_scratch
                            .extend_from_slice(&sim_keywords);
                        self.shader_state.keyword_scratch.sort_unstable();
                        scan.kw_set_id = self
                            .shader_state
                            .keyword_sets
                            .get(self.shader_state.keyword_scratch.as_slice())
                            .copied();
                    }
                }
                &Command::PassTags(tags) => {
                    let tags = batch.names(tags);
                    scan.pass_tags = tags;
                    scan.pass_tags_id = if tags.is_empty() {
                        Some(0)
                    } else {
                        self.shader_state.pass_tags_sets.get(tags).copied()
                    };
                }
                Command::RenderPipeline(pipe) => {
                    if pipe.as_str() != self.shaders.resolver.index.pipeline() {
                        scan.graphics_stopped = true;
                    }
                }
                &Command::UpdateMaterial(u) => {
                    // A mid-batch material update may change shaders, keywords, or property-driven
                    // render state for `u.handle`. Mark only that handle dirty so subsequent draws
                    // referencing other materials still precompile in parallel.
                    dirty_materials.insert(u.handle);
                }
                &Command::DotsDraw(dots) => {
                    let flip = dots.header[commands::DOTS_HEADER_FLAGS]
                        & commands::DOTS_FLAG_FLIP_WINDING
                        != 0;
                    scan.dots_flip = Some(flip);
                }
                Command::InstancedBatch(_) => {
                    scan.has_instanced_batch = true;
                }
                Command::MeshInstance { .. } => {
                    scan.has_mesh_instance = true;
                }
                Command::DrawSetup { .. } => {
                    scan.has_draw_setup = true;
                }
                &Command::DrawIndices { size, .. } => {
                    scan.draw_indices_16 = size == commands::DRAW_INDEX_SIZE;
                }
                &Command::DrawShape {
                    topology,
                    base_vertex,
                    count,
                } => {
                    scan.draw_shape = Some(DrawShape {
                        topology: shape_topology(topology),
                        base_vertex,
                        count,
                        index16: false,
                    });
                }
                &Command::DrawIndexRange {
                    first_index,
                    index_count,
                    ..
                } => {
                    scan.draw_index_range = Some((first_index, index_count));
                }
                &Command::DrawIndexRanges { ranges } => {
                    let vals = batch.visible(ranges);
                    scan.draw_index_range = (vals.len() >= 2).then_some((vals[0], vals[1]));
                }
                Command::Dispatch(d) => {
                    if !build_pso_on_worker {
                        continue;
                    }
                    let keywords = batch.names(d.keywords);
                    let properties = batch.properties(d.properties);
                    compute::collect_dispatch_formats(
                        &self.resources.textures,
                        properties,
                        &mut formats,
                    );
                    let lookup = KernelLookup {
                        file: d.file.as_str(),
                        kernel: d.kernel.as_str(),
                        keywords,
                        formats: &formats,
                        properties,
                    };
                    if self.shaders.kernels.contains_key(&lookup) {
                        continue;
                    }
                    let key = KernelKey {
                        file: d.file.as_str().into(),
                        kernel: d.kernel.as_str().into(),
                        keywords: keywords.iter().map(|k| k.as_str().to_string()).collect(),
                        formats: formats
                            .iter()
                            .map(|(index, format)| {
                                (properties[*index].0.as_str().to_string(), (*format).into())
                            })
                            .collect(),
                    };
                    if seen_kernels.insert(key.clone()) {
                        jobs.push(PrecompileJob::Compute(key));
                    }
                }
                Command::Draw(draw) => {
                    let dots_flip = scan.dots_flip.take();
                    let has_instanced_batch = scan.has_instanced_batch;
                    scan.has_instanced_batch = false;
                    let has_mesh_instance = scan.has_mesh_instance;
                    scan.has_mesh_instance = false;
                    let has_draw_setup = scan.has_draw_setup;
                    scan.has_draw_setup = false;
                    let draw_indices_16 = scan.draw_indices_16;
                    scan.draw_indices_16 = false;
                    let draw_index_range = scan.draw_index_range.take();
                    let mut shape = scan.draw_shape.take().unwrap_or_default();
                    if draw_indices_16 {
                        shape.index16 = true;
                    }

                    if scan.graphics_stopped || dirty_materials.contains(draw.material) {
                        continue;
                    }
                    let Some(target) = scan.target else {
                        continue;
                    };
                    let Some(mesh) = self.resources.meshes.get(&draw.mesh) else {
                        continue;
                    };
                    let submesh_index = draw.submesh.max(0) as usize;
                    let sub_topology = if let Some((first_index, index_count)) = draw_index_range {
                        let max_indices = (mesh.index.size() / 4) as u32;
                        let clamped_start = first_index.min(max_indices);
                        let clamped_count =
                            index_count.min(max_indices.saturating_sub(clamped_start));
                        if clamped_count == 0 {
                            continue;
                        }
                        mesh.submeshes
                            .get(submesh_index)
                            .map_or(resources::Topology::Triangles, |s| s.topology)
                    } else {
                        let Some(sub) = mesh.submeshes.get(submesh_index) else {
                            continue;
                        };
                        if sub.count == 0 {
                            continue;
                        }
                        sub.topology
                    };
                    let Some(material) = self.resources.materials.get(&draw.material) else {
                        continue;
                    };

                    if async_enabled
                        && scan.in_screen_frame
                        && draw.pass != -4
                        && draw.pass != -2
                        && !(draw.pass >= 0
                            && (mesh.sections.vertices == 0
                                || (!has_draw_setup
                                    && draw.model == IDENTITY
                                    && ((mesh.all_positions_zero && mesh.sections.vertices <= 4)
                                        || (!target.screen_like
                                            && mesh.sections.vertices == 4
                                            && scan.view_is_identity)))))
                    {
                        continue;
                    }

                    let mode = if dots_flip.is_some() {
                        InstancingMode::Dots
                    } else if has_instanced_batch {
                        InstancingMode::GpuBatch
                    } else if has_mesh_instance {
                        InstancingMode::MeshReplay
                    } else {
                        let overrides = batch.properties(draw.properties);
                        if overrides
                            .iter()
                            .any(|&(name, _)| name == mesh_batch_limits_prop())
                        {
                            InstancingMode::MeshReplay
                        } else {
                            InstancingMode::None
                        }
                    };
                    let linear = scan.color_space == 1;
                    let multisampled = target.samples > 1;
                    let no_uav = scan.uav_textures == [0; 8];
                    let topology = shape.topology.unwrap_or(sub_topology);
                    let top_down = self.gpu.conventions.top_down(target.screen_like);
                    let mirrored = !draw.raw_winding && determinant3(&draw.model) < 0.0;
                    let flip = dots_flip.unwrap_or(false);
                    let winding_turned = ((mirrored != draw.flip_winding) != top_down) != flip;

                    // Steady-state warm-frame fast path: O(1) 4-slot inline check covering both
                    // SRP and multi-pass / Built-in RP materials without scanning `srp_cache` or
                    // hashing `PipelineKey`.
                    let warm_key = if no_uav
                        && scan.state_override.is_none()
                        && let Some(kw_id) = scan.kw_set_id
                        && let Some(target_format_id) = target.format_id
                        && (draw.pass != -3 || scan.pass_tags_id.is_some())
                    {
                        let effective_index16 =
                            shape.index16 || mesh.index_format == wgpu::IndexFormat::Uint16;
                        Some(PrecompileWarmKey {
                            depth_bias: scan.depth_bias.map(f32::to_bits),
                            pass: draw.pass,
                            pass_tags_id: if draw.pass == -3 {
                                scan.pass_tags_id.unwrap_or(0)
                            } else {
                                0
                            },
                            keyword_set: kw_id,
                            target_format_id,
                            packed_flags: pack_warm_flags(
                                scan.state_flags,
                                scan.color_space,
                                mode,
                                topology,
                                effective_index16,
                                mesh.sections.color_unorm8,
                                winding_turned,
                            ),
                        })
                    } else {
                        None
                    };
                    if let Some(wk) = warm_key
                        && material.precompile_warm.contains(&Some(wk))
                    {
                        continue;
                    }

                    let mut all_passes_warm = warm_key.is_some();
                    let resolved = &material.resolved;
                    let forward = resolved.passes.len();
                    let (explicit_all, explicit_source) = match &resolved.explicit_all {
                        Some((_, all)) => (all.as_slice(), 2u8),
                        None => (resolved.all.as_slice(), 1u8),
                    };
                    pass_indices.clear();
                    match draw.pass {
                        -1 => {
                            for i in 0..resolved.passes.len() {
                                pass_indices.push((i, 0));
                            }
                        }
                        -3 => {
                            if let Some(tid) = scan.pass_tags_id
                                && let Some((cached_id, cached_indices)) =
                                    material.tagged_passes.as_ref()
                                && *cached_id == tid
                            {
                                for &i in cached_indices {
                                    pass_indices.push((i, 1));
                                }
                            } else {
                                for tag in scan.pass_tags {
                                    let Some(i) = resolved.lab.tagged_pass(tag.as_str()) else {
                                        continue;
                                    };
                                    if pass_indices.iter().any(|&(p, _)| p == i) {
                                        continue;
                                    }
                                    if resolved.all[i].is_ok() {
                                        pass_indices.push((i, 1));
                                    }
                                }
                            }
                        }
                        -4 => {
                            for (i, p) in explicit_all.iter().enumerate() {
                                if p.as_ref().is_ok_and(|p| p.grab.is_none()) {
                                    pass_indices.push((i, explicit_source));
                                }
                            }
                        }
                        -2 => {
                            for (i, p) in explicit_all.iter().enumerate() {
                                if p.is_ok() {
                                    pass_indices.push((i, explicit_source));
                                }
                            }
                        }
                        n => {
                            if explicit_all.get(n as usize).is_some_and(Result::is_ok) {
                                pass_indices.push((n as usize, explicit_source));
                            }
                        }
                    }
                    if pass_indices.is_empty() {
                        continue;
                    }

                    for &(raw_index, source) in &pass_indices {
                        let (pass_index, pass) = match source {
                            0 => (raw_index, &resolved.passes[raw_index]),
                            1 => (
                                forward + raw_index,
                                resolved.all[raw_index].as_ref().expect("checked ok"),
                            ),
                            _ => {
                                let (_, passes) =
                                    resolved.explicit_all.as_ref().expect("explicit_all");
                                (
                                    forward + resolved.all.len() + raw_index,
                                    passes[raw_index].as_ref().expect("checked ok"),
                                )
                            }
                        };
                        if pass.grab.is_some() {
                            continue;
                        }

                        let effective_index16 =
                            shape.index16 || mesh.index_format == wgpu::IndexFormat::Uint16;
                        let pk = self.scan_pipeline_key(
                            &scan,
                            &target,
                            pass.state,
                            pass.stencil_ref,
                            winding_turned,
                            topology,
                            effective_index16,
                            mesh.sections.color_unorm8,
                        );

                        // Zero-allocation fast path for steady-state warm frames.
                        if no_uav && let Some(kw_id) = scan.kw_set_id {
                            let fast_key = (
                                pass_index,
                                kw_id,
                                pack_variant_flags(linear, mode, multisampled),
                            );
                            if let Some(&(prog_opt, errored)) =
                                material.variants_no_uav.get(&fast_key)
                            {
                                if errored {
                                    continue;
                                }
                                if let Some(prog_id) = prog_opt {
                                    if build_pso_on_worker
                                        && !self.shaders.compiled.has_pipeline(prog_id, &pk)
                                    {
                                        all_passes_warm = false;
                                        if seen_pipelines.insert((prog_id, pk))
                                            && let Some(inputs) =
                                                self.shaders.compiled.clone_pso_inputs(prog_id)
                                        {
                                            jobs.push(PrecompileJob::Pipeline(Box::new(
                                                PipelinePrecompileJob {
                                                    program_id: prog_id,
                                                    key: pk,
                                                    inputs,
                                                },
                                            )));
                                        }
                                    }
                                    continue;
                                }
                            }
                        }
                        all_passes_warm = false;

                        // Cold path: construct VariantKey and check CompiledPrograms caches.
                        let active_kws: &[PropName] = if scan.keywords_dirty {
                            &sim_keywords
                        } else {
                            &self.shader_state.keywords
                        };
                        let mut keywords = resolved.material.keywords.clone();
                        keywords.extend(active_kws.iter().map(|k| k.as_str().to_owned()));
                        keywords.retain(|k| k != INSTANCING_KEYWORD);
                        match mode {
                            InstancingMode::MeshReplay => {
                                keywords.push(INSTANCING_KEYWORD.into());
                                keywords.push(unbound_shaders::MESH_INSTANCE_REPLAY.into());
                            }
                            InstancingMode::GpuBatch => {
                                keywords.push(INSTANCING_KEYWORD.into());
                                keywords.push(unbound_shaders::GPU_INSTANCING_BATCH.into());
                            }
                            InstancingMode::Dots => {
                                keywords.push(DOTS_INSTANCING_KEYWORD.into());
                            }
                            InstancingMode::None => {}
                        }
                        let uav_formats: Vec<(u32, String)> = if no_uav {
                            Vec::new()
                        } else {
                            scan.uav_textures
                                .iter()
                                .enumerate()
                                .filter_map(|(r, &h)| {
                                    (h != 0)
                                        .then(|| {
                                            self.resources
                                                .textures
                                                .get(&h)
                                                .filter(|t| !t.storage_views.is_empty())
                                                .and_then(|t| {
                                                    compute::storage_format_name(t.texture.format())
                                                })
                                                .map(|name| (r as u32, name.to_string()))
                                        })
                                        .flatten()
                                })
                                .collect()
                        };

                        let variant_key = VariantKey::from_hash(
                            pass.program_hash,
                            &keywords,
                            linear,
                            &uav_formats,
                        );
                        let pruned_key = self
                            .shaders
                            .compiled
                            .prune_precompiled_keywords(&resolved.shader, &keywords)
                            .map(|pkw| {
                                VariantKey::from_hash(pass.program_hash, &pkw, linear, &uav_formats)
                            });
                        let cached = match self.shaders.compiled.variant_lookup_cached(&variant_key)
                        {
                            Some(hit) => Some(hit),
                            None => pruned_key.as_ref().and_then(|pk_var| {
                                let hit = self.shaders.compiled.variant_lookup_cached(pk_var)?;
                                if let Ok(prog_id) = hit {
                                    self.shaders
                                        .compiled
                                        .alias_pruned_variant(variant_key.clone(), prog_id);
                                }
                                Some(hit)
                            }),
                        };
                        match cached {
                            Some(Err(())) => continue,
                            Some(Ok(prog_id)) => {
                                if build_pso_on_worker
                                    && !self.shaders.compiled.has_pipeline(prog_id, &pk)
                                    && seen_pipelines.insert((prog_id, pk))
                                    && let Some(inputs) =
                                        self.shaders.compiled.clone_pso_inputs(prog_id)
                                {
                                    jobs.push(PrecompileJob::Pipeline(Box::new(
                                        PipelinePrecompileJob {
                                            program_id: prog_id,
                                            key: pk,
                                            inputs,
                                        },
                                    )));
                                }
                            }
                            None => {
                                let dedup_key = pruned_key.as_ref().unwrap_or(&variant_key);
                                if let Some(&job_idx) = seen_variants.get(dedup_key) {
                                    if let PrecompileJob::Variant(ref mut vjob) = jobs[job_idx] {
                                        if variant_key != vjob.key
                                            && !vjob.extra_aliases.contains(&variant_key)
                                        {
                                            vjob.extra_aliases.push(variant_key);
                                        }
                                        if build_pso_on_worker && !vjob.pipeline_keys.contains(&pk)
                                        {
                                            vjob.pipeline_keys.push(pk);
                                        }
                                    }
                                } else {
                                    let job_idx = jobs.len();
                                    seen_variants.insert(dedup_key.clone(), job_idx);
                                    jobs.push(PrecompileJob::Variant(Box::new(
                                        VariantPrecompileJob {
                                            key: variant_key,
                                            pruned_key,
                                            extra_aliases: Vec::new(),
                                            shader: resolved.shader.clone(),
                                            source: pass.program.clone(),
                                            pipeline_keys: if build_pso_on_worker {
                                                vec![pk]
                                            } else {
                                                Vec::new()
                                            },
                                        },
                                    )));
                                }
                            }
                        }
                    }
                    if all_passes_warm
                        && let Some(wk) = warm_key
                        && let Some(mat_mut) = self.resources.materials.get_mut(&draw.material)
                    {
                        mat_mut.record_precompile_warm(wk);
                    }
                }
                _ => {}
            }
        }

        self.shaders.compute_bindings.formats = formats;
        self.batch.precompile_keywords = sim_keywords;
        self.batch.pass_indices_scratch = pass_indices;
        jobs
    }

    fn scan_resolve_single_target(
        &self,
        scan: &ScanState<'_>,
        color: u64,
        depth: u64,
        mip: i32,
        slice: i32,
    ) -> Option<ScanTarget> {
        if color == commands::NO_TEXTURE {
            return None;
        }
        let stand_in = scan.screen_stand_in;
        let screen_like = stand_in != 0 && (color == stand_in || depth == stand_in);
        let space = if scan.no_srgb_write {
            0
        } else {
            scan.color_space
        };
        let mut target = if color == 0 {
            let screen_space = if scan.gamma_framebuffer_srgb {
                1
            } else {
                space
            };
            let base = self.gpu.conventions.screen_format();
            let format = if self.gpu.view_formats_supported {
                if screen_space == 1 {
                    base.add_srgb_suffix()
                } else {
                    base
                }
            } else if scan.color_space == 1 {
                base.add_srgb_suffix()
            } else {
                base
            };
            ScanTarget {
                width: scan.screen_size.0,
                height: scan.screen_size.1,
                format: Some(format),
                depth_format: Some(DEPTH_FORMAT),
                samples: 1,
                screen_like: true,
                alpha_one: false,
                any_alpha_one: false,
                extra_formats: [None; 7],
                extra_alpha_one: [false; 7],
                packed_formats: [wgpu::MetalPackedFormat::None; 8],
                format_id: None,
            }
        } else {
            let t = self
                .resources
                .textures
                .get(&color)
                .filter(|t| t.render_target)?;
            let layers = if t.volume {
                t.layers.checked_shr(mip.max(0) as u32).unwrap_or(0).max(1)
            } else {
                t.layers
            };
            if mip < 0 || mip as u32 >= t.mip_count || slice < 0 || slice as u32 >= layers {
                return None;
            }
            let mip_u = mip as u32;
            let width = (t.width >> mip_u).max(1);
            let height = (t.height >> mip_u).max(1);
            let has_depth = t
                .depth_texture
                .as_ref()
                .is_some_and(|d| mip_u < d.mip_level_count());
            if t.depth_only {
                if !has_depth {
                    return None;
                }
                ScanTarget {
                    width,
                    height,
                    format: None,
                    depth_format: t.depth_format(),
                    samples: 1,
                    screen_like,
                    alpha_one: false,
                    any_alpha_one: false,
                    extra_formats: [None; 7],
                    extra_alpha_one: [false; 7],
                    packed_formats: [wgpu::MetalPackedFormat::None; 8],
                    format_id: None,
                }
            } else {
                let samples = if t.msaa.is_some() && mip_u == 0 {
                    t.samples
                } else {
                    1
                };
                let alpha_one = t.format == texture_format::RGB16_SNORM;
                let mut packed_formats = [wgpu::MetalPackedFormat::None; 8];
                packed_formats[0] = t.native_packed;
                ScanTarget {
                    width,
                    height,
                    format: Some(t.target_format(space)),
                    depth_format: has_depth.then(|| t.depth_format()).flatten(),
                    samples,
                    screen_like,
                    alpha_one,
                    any_alpha_one: alpha_one,
                    extra_formats: [None; 7],
                    extra_alpha_one: [false; 7],
                    packed_formats,
                    format_id: None,
                }
            }
        };

        if depth == commands::NO_TEXTURE {
            target.depth_format = None;
        } else if depth != 0 && depth != color {
            let separate = self
                .resources
                .textures
                .get(&depth)
                .and_then(|d| d.depth.as_ref().and(d.depth_format()));
            target.depth_format = separate;
        }
        if target.format.is_none() && target.depth_format.is_none() {
            return None;
        }
        Some(target)
    }

    fn scan_resolve_target(
        &self,
        scan: &ScanState<'_>,
        color: u64,
        depth: u64,
        mip: i32,
        slice: i32,
        extra: &[u64],
    ) -> Option<ScanTarget> {
        let mut target = self.scan_resolve_single_target(scan, color, depth, mip, slice)?;

        if !extra.is_empty() {
            let limits = self.gpu.device.limits();
            let max_attachments = limits.max_color_attachments as usize;
            let max_bytes = limits.max_color_attachment_bytes_per_sample;
            let mut used_bytes = target
                .format
                .and_then(|f| f.target_pixel_byte_cost())
                .unwrap_or(0);
            let mut slot = 0usize;
            for &e in extra {
                if 1 + slot >= max_attachments || slot >= 7 {
                    break;
                }
                let Some(et) =
                    self.scan_resolve_single_target(scan, e, commands::NO_TEXTURE, mip, slice)
                else {
                    continue;
                };
                if et.width != target.width
                    || et.height != target.height
                    || et.samples != target.samples
                {
                    continue;
                }
                let Some(format) = et.format else {
                    continue;
                };
                let align = format.target_component_alignment().unwrap_or(1).max(1);
                let cost = format.target_pixel_byte_cost().unwrap_or(0);
                let next_bytes = used_bytes.next_multiple_of(align).saturating_add(cost);
                if next_bytes > max_bytes {
                    // Stop binding further color targets rather than skipping this slot,
                    // matching execute.rs so PipelineKey attachments match identically.
                    break;
                }
                used_bytes = next_bytes;
                target.extra_formats[slot] = Some(format);
                target.extra_alpha_one[slot] = et.alpha_one;
                target.any_alpha_one |= et.alpha_one;
                target.packed_formats[slot + 1] = et.packed_formats[0];
                slot += 1;
            }
        }
        target.format_id = self
            .targets
            .target_format_ids
            .get(&target.format_key())
            .copied();
        Some(target)
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_pipeline_key(
        &self,
        scan: &ScanState<'_>,
        target: &ScanTarget,
        mut state: crate::materials::RenderState,
        stencil_ref: u32,
        winding_turned: bool,
        topology: resources::Topology,
        index16: bool,
        color_unorm8: bool,
    ) -> PipelineKey {
        if state.gui_ztest {
            state.ztest = if scan.overlay { 8 } else { 4 };
        }
        if let Some(o) = &scan.state_override {
            let _ = apply_override(&mut state, stencil_ref, o);
        }
        state.wireframe = scan.wireframe;
        state.point_mode = scan.point_mode;
        if self.gpu.conventions.reversed_z {
            state.ztest = super::mirror_compare(state.ztest);
            state.offset = state.offset.map(|o| -o);
        }
        state.faces_turned = scan.invert_culling != winding_turned;
        if target.any_alpha_one {
            let mut targets = state.targets.unwrap_or(
                [crate::materials::TargetState {
                    blend: state.blend,
                    color_mask: state.color_mask,
                }; crate::shaderlab::MAX_TARGETS],
            );
            if target.alpha_one {
                targets[0].color_mask &= !1;
            }
            for (i, &a1) in target.extra_alpha_one.iter().enumerate() {
                if a1 {
                    targets[i + 1].color_mask &= !1;
                }
            }
            state.targets = Some(targets);
        }
        PipelineKey {
            state,
            topology,
            strip_index: strip_index(topology, index16),
            format: target.format,
            depth: target.depth_format,
            samples: target.samples,
            depth_bias: scan.depth_bias.map(f32::to_bits),
            extra: target.extra_formats,
            packed: target.packed_formats,
            color_unorm8,
        }
    }
}

/// Small stack-backed set of material handles modified inline during a batch scan.
/// Avoids per-frame heap allocation on warm frames with `<= 16` mid-batch `UpdateMaterial`
/// commands while preserving O(1) lookup for larger batches.
struct DirtyMaterials {
    inline: [u64; 16],
    len: usize,
    overflow: Option<HashSet<u64>>,
}

impl DirtyMaterials {
    #[inline]
    fn new() -> Self {
        Self {
            inline: [0; 16],
            len: 0,
            overflow: None,
        }
    }

    #[inline]
    fn insert(&mut self, handle: u64) {
        if let Some(ref mut set) = self.overflow {
            set.insert(handle);
            return;
        }
        if self.inline[..self.len].contains(&handle) {
            return;
        }
        if self.len < self.inline.len() {
            self.inline[self.len] = handle;
            self.len += 1;
        } else {
            let mut set = HashSet::with_capacity_and_hasher(32, Default::default());
            for &h in &self.inline {
                set.insert(h);
            }
            set.insert(handle);
            self.overflow = Some(set);
        }
    }

    #[inline]
    fn contains(&self, handle: u64) -> bool {
        if let Some(ref set) = self.overflow {
            set.contains(&handle)
        } else {
            self.inline[..self.len].contains(&handle)
        }
    }
}

#[cfg(all(test, feature = "runtime-shader-compile"))]
mod tests {
    use super::*;
    use crate::protocol::commands::Dispatch;

    #[test]
    fn parallel_batch_precompile_populates_compute_kernels_and_is_noop_when_warm() {
        let Some((mut renderer, _guard)) = super::super::tests::test_renderer() else {
            return;
        };
        if renderer.gpu.is_gles {
            return;
        }
        renderer.shaders.compiled =
            compiled::CompiledPrograms::new(Some(unbound_shaders::Settings::default()))
                .with_worker_gpu_create(true);
        let dir =
            std::env::temp_dir().join(format!("unbound-precompile-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file_a = dir.join("a.compute");
        let file_b = dir.join("b.compute");
        let src = r#"
#pragma kernel CSMain
RWStructuredBuffer<uint> OutBuf;
[numthreads(1,1,1)]
void CSMain(uint3 id : SV_DispatchThreadID) {
    OutBuf[id.x] = id.x + 1u;
}
"#;
        std::fs::write(&file_a, src).expect("write a.compute");
        std::fs::write(&file_b, src).expect("write b.compute");

        let mut batch = CommandBatch::new();
        let empty_kw = batch.push_names(std::iter::empty());
        let empty_props = batch.push_properties(std::iter::empty());
        batch.push(Command::Dispatch(Dispatch {
            file: PropName::intern(file_a.to_str().unwrap()),
            kernel: PropName::intern("CSMain"),
            groups: [1, 1, 1],
            indirect: None,
            keywords: empty_kw,
            properties: empty_props,
        }));
        batch.push(Command::Dispatch(Dispatch {
            file: PropName::intern(file_b.to_str().unwrap()),
            kernel: PropName::intern("CSMain"),
            groups: [1, 1, 1],
            indirect: None,
            keywords: empty_kw,
            properties: empty_props,
        }));
        // Duplicate dispatch of `a.compute` must deduplicate into 2 unique jobs, not 3.
        batch.push(Command::Dispatch(Dispatch {
            file: PropName::intern(file_a.to_str().unwrap()),
            kernel: PropName::intern("CSMain"),
            groups: [1, 1, 1],
            indirect: None,
            keywords: empty_kw,
            properties: empty_props,
        }));

        let jobs_before = renderer.collect_precompile_jobs(&batch, true);
        assert_eq!(
            jobs_before.len(),
            2,
            "two unique cold compute kernels expected"
        );

        renderer.precompile_batch(&batch);
        assert!(
            renderer.shaders.kernels.len() >= 2,
            "both compute kernels must be installed in cache"
        );

        let jobs_after = renderer.collect_precompile_jobs(&batch, true);
        assert!(
            jobs_after.is_empty(),
            "warm batch scan must emit zero precompile jobs"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parallel_batch_precompile_populates_graphics_variants_and_pipelines() {
        let Some((mut renderer, _guard)) = super::super::tests::test_renderer() else {
            return;
        };
        if renderer.gpu.is_gles {
            return;
        }
        renderer.shaders.compiled =
            compiled::CompiledPrograms::new(Some(unbound_shaders::Settings::default()))
                .with_worker_gpu_create(true);
        // Create two distinct shaders so both compile in parallel within one batch.
        let shader_a = r#"
Shader "Test/PrecompileA" {
    SubShader {
        Pass {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ ALT_COLOR
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            float4 frag() : SV_Target {
                #ifdef ALT_COLOR
                return float4(0, 1, 0, 1);
                #else
                return float4(1, 0, 0, 1);
                #endif
            }
            ENDHLSL
        }
    }
}
"#;
        let shader_b = r#"
Shader "Test/PrecompileB" {
    SubShader {
        Pass {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            float4 frag() : SV_Target { return float4(0, 0, 1, 1); }
            ENDHLSL
        }
    }
}
"#;
        let dir = std::env::temp_dir().join(format!(
            "unbound-precompile-gfx-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("PrecompileA.shader"), shader_a).expect("write shader A");
        std::fs::write(dir.join("PrecompileB.shader"), shader_b).expect("write shader B");
        renderer.shaders.resolver =
            Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));

        renderer.apply(Upload::UploadMesh(
            1,
            owned::Mesh {
                positions: vec![
                    crate::protocol::Vector3 {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    crate::protocol::Vector3 {
                        x: 1.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    crate::protocol::Vector3 {
                        x: 0.0,
                        y: 1.0,
                        z: 0.0,
                    },
                ],
                normals: Vec::new(),
                tangents: Vec::new(),
                colors: Vec::new(),
                uv: std::array::from_fn(|_| Vec::new()),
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
            10,
            owned::Material {
                shader: "Test/PrecompileA".into(),
                render_queue: 2000,
                ..owned::Material::default()
            },
        ));
        renderer.apply(Upload::UpdateMaterial(
            11,
            owned::Material {
                shader: "Test/PrecompileB".into(),
                render_queue: 2000,
                ..owned::Material::default()
            },
        ));

        let mut batch = CommandBatch::new();
        let empty_targets = batch.push_targets(&[]);
        let empty_props = batch.push_properties(std::iter::empty());
        batch.push(Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 1,
            fixed_game_view: false,
        });
        batch.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: empty_targets,
        });
        batch.push(Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material: 10,
            main_texture: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            pass: -1,
            properties: empty_props,
        }));
        batch.push(Command::Keyword(PropName::intern("ALT_COLOR"), true));
        batch.push(Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material: 10,
            main_texture: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            pass: -1,
            properties: empty_props,
        }));
        batch.push(Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material: 11,
            main_texture: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            pass: -1,
            properties: empty_props,
        }));
        batch.push(Command::EndFrame);

        let jobs_before = renderer.collect_precompile_jobs(&batch, true);
        assert_eq!(
            jobs_before.len(),
            3,
            "expected 3 cold graphics variants (A default, A ALT_COLOR, B)"
        );

        renderer.precompile_batch(&batch);

        let jobs_after = renderer.collect_precompile_jobs(&batch, true);
        assert!(
            jobs_after.is_empty(),
            "warm batch scan after precompile must emit zero variant or pipeline jobs"
        );
        let (a_progs, a_pipes) = renderer
            .shaders
            .compiled
            .prepared_counts("Test/PrecompileA");
        let (b_progs, b_pipes) = renderer
            .shaders
            .compiled
            .prepared_counts("Test/PrecompileB");
        assert_eq!(a_progs, 2);
        assert_eq!(a_pipes, 2);
        assert_eq!(b_progs, 1);
        assert_eq!(b_pipes, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parallel_batch_precompile_populates_cold_pipelines_for_warm_variant_and_respects_guards() {
        let Some((mut renderer, _guard)) = super::super::tests::test_renderer() else {
            return;
        };
        if renderer.gpu.is_gles {
            return;
        }
        renderer.shaders.compiled =
            compiled::CompiledPrograms::new(Some(unbound_shaders::Settings::default()))
                .with_worker_gpu_create(true);

        let shader = r#"
Shader "Test/PrecompilePso" {
    SubShader {
        Pass {
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            float4 frag() : SV_Target { return float4(1, 0, 0, 1); }
            ENDHLSL
        }
    }
}
"#;
        let dir = std::env::temp_dir().join(format!(
            "unbound-precompile-pso-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("PrecompilePso.shader"), shader).expect("write shader");
        let compute_file = dir.join("c.compute");
        std::fs::write(
            &compute_file,
            r#"
#pragma kernel CSMain
RWStructuredBuffer<uint> OutBuf;
[numthreads(1,1,1)]
void CSMain(uint3 id : SV_DispatchThreadID) {
    OutBuf[id.x] = id.x;
}
"#,
        )
        .expect("write compute");
        renderer.shaders.resolver =
            Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));

        renderer.apply(Upload::UploadMesh(
            1,
            owned::Mesh {
                positions: vec![
                    crate::protocol::Vector3 {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    crate::protocol::Vector3 {
                        x: 1.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    crate::protocol::Vector3 {
                        x: 0.0,
                        y: 1.0,
                        z: 0.0,
                    },
                ],
                normals: Vec::new(),
                tangents: Vec::new(),
                colors: Vec::new(),
                uv: std::array::from_fn(|_| Vec::new()),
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
            10,
            owned::Material {
                shader: "Test/PrecompilePso".into(),
                render_queue: 2000,
                ..owned::Material::default()
            },
        ));

        // 1) Guard: when worker_gpu_create_allowed is false (OpenGL Core / GLES),
        //    compute dispatches are skipped (requiring GL context) and single-job batches
        //    fall below the parallel fan-out threshold.
        let mut guard_batch = CommandBatch::new();
        let empty_targets = guard_batch.push_targets(&[]);
        let empty_props = guard_batch.push_properties(std::iter::empty());
        let empty_kw = guard_batch.push_names(std::iter::empty());
        guard_batch.push(Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 1,
            fixed_game_view: false,
        });
        guard_batch.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: empty_targets,
        });
        guard_batch.push(Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material: 10,
            main_texture: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            pass: -1,
            properties: empty_props,
        }));
        guard_batch.push(Command::Dispatch(Dispatch {
            file: PropName::intern(compute_file.to_str().unwrap()),
            kernel: PropName::intern("CSMain"),
            groups: [1, 1, 1],
            indirect: None,
            keywords: empty_kw,
            properties: empty_props,
        }));
        guard_batch.push(Command::EndFrame);

        renderer.shaders.compiled =
            compiled::CompiledPrograms::new(Some(unbound_shaders::Settings::default()))
                .with_worker_gpu_create(false);
        renderer.precompile_batch(&guard_batch);
        assert!(
            renderer.shaders.kernels.is_empty(),
            "worker_gpu_create_allowed == false must not precompile compute kernels"
        );
        assert_eq!(
            renderer
                .shaders
                .compiled
                .prepared_counts("Test/PrecompilePso"),
            (0, 0),
            "single remaining graphics draw below parallel threshold must not precompile"
        );

        // 2) Async shader compilation enabled: skips async-eligible screen draws (pass -1),
        //    but still precompiles compute dispatches and synchronous blit draws (pass -2).
        renderer.shaders.compiled =
            compiled::CompiledPrograms::new(Some(unbound_shaders::Settings::default()))
                .with_worker_gpu_create(true);
        let async_on = Arc::new(std::sync::atomic::AtomicBool::new(true));
        renderer
            .shaders
            .compiled
            .set_async_enabled_override(Some(Arc::clone(&async_on)));

        let async_jobs_skipped = renderer.collect_precompile_jobs(&guard_batch, true);
        assert_eq!(
            async_jobs_skipped.len(),
            1,
            "async-eligible screen draw must be skipped, leaving only the compute dispatch"
        );
        assert!(matches!(async_jobs_skipped[0], PrecompileJob::Compute(_)));

        let mut async_sync_batch = CommandBatch::new();
        let empty_targets = async_sync_batch.push_targets(&[]);
        let empty_props = async_sync_batch.push_properties(std::iter::empty());
        let empty_kw = async_sync_batch.push_names(std::iter::empty());
        async_sync_batch.push(Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 1,
            fixed_game_view: false,
        });
        async_sync_batch.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: empty_targets,
        });
        // pass == -2 (Graphics.Blit) is strictly synchronous even when async shaders are enabled.
        async_sync_batch.push(Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material: 10,
            main_texture: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            pass: -2,
            properties: empty_props,
        }));
        async_sync_batch.push(Command::Dispatch(Dispatch {
            file: PropName::intern(compute_file.to_str().unwrap()),
            kernel: PropName::intern("CSMain"),
            groups: [1, 1, 1],
            indirect: None,
            keywords: empty_kw,
            properties: empty_props,
        }));
        async_sync_batch.push(Command::EndFrame);

        let async_jobs_both = renderer.collect_precompile_jobs(&async_sync_batch, true);
        assert_eq!(
            async_jobs_both.len(),
            2,
            "synchronous pass -2 blit and compute dispatch must both precompile under async mode"
        );
        renderer.precompile_batch(&async_sync_batch);
        assert_eq!(
            renderer
                .shaders
                .compiled
                .prepared_counts("Test/PrecompilePso"),
            (1, 1)
        );
        assert_eq!(renderer.shaders.kernels.len(), 1);

        // 3) PrecompileJob::Pipeline: variant is now warm; two new distinct render states
        //    (e.g. different depth biases) emit two Pipeline jobs and install both PSOs in parallel.
        renderer.shaders.compiled.set_async_enabled_override(None);
        let mut pso_batch = CommandBatch::new();
        let empty_targets = pso_batch.push_targets(&[]);
        let empty_props = pso_batch.push_properties(std::iter::empty());
        pso_batch.push(Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 1,
            fixed_game_view: false,
        });
        pso_batch.push(Command::SetTarget {
            color: 0,
            depth: 0,
            mip: 0,
            slice: 0,
            extra: empty_targets,
        });
        pso_batch.push(Command::DepthBias {
            bias: 1.0,
            slope: 1.0,
        });
        pso_batch.push(Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material: 10,
            main_texture: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            pass: -1,
            properties: empty_props,
        }));
        pso_batch.push(Command::DepthBias {
            bias: 2.0,
            slope: 2.0,
        });
        pso_batch.push(Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material: 10,
            main_texture: 0,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            clip: None,
            flip_winding: false,
            raw_winding: false,
            pass: -1,
            properties: empty_props,
        }));
        pso_batch.push(Command::EndFrame);

        let pso_jobs = renderer.collect_precompile_jobs(&pso_batch, true);
        assert_eq!(pso_jobs.len(), 2, "expected 2 cold Pipeline jobs");
        assert!(
            pso_jobs
                .iter()
                .all(|j| matches!(j, PrecompileJob::Pipeline(_))),
            "warm variant must emit Pipeline jobs rather than Variant jobs"
        );
        renderer.precompile_batch(&pso_batch);
        assert_eq!(
            renderer
                .shaders
                .compiled
                .prepared_counts("Test/PrecompilePso"),
            (1, 3),
            "both cold PSOs must be installed alongside the initial PSO"
        );
        assert!(
            renderer
                .collect_precompile_jobs(&pso_batch, true)
                .is_empty(),
            "warm PSO batch must emit zero jobs"
        );

        // 4) Failed pipeline caching: recording a failed PSO prevents repeated precompile jobs.
        let fake_key = PipelineKey {
            state: crate::materials::RenderState::default(),
            topology: resources::Topology::Triangles,
            strip_index: None,
            format: Some(wgpu::TextureFormat::Rgba8Unorm),
            depth: Some(DEPTH_FORMAT),
            samples: 1,
            depth_bias: [99.0f32.to_bits(), 99.0f32.to_bits()],
            extra: [None; 7],
            packed: [wgpu::MetalPackedFormat::None; 8],
            color_unorm8: false,
        };
        assert!(!renderer.shaders.compiled.has_pipeline(0, &fake_key));
        renderer.shaders.compiled.install_precompiled_pipeline(
            0,
            fake_key,
            Err(("synthetic incompatible target".into(), None)),
        );
        assert!(
            renderer.shaders.compiled.has_pipeline(0, &fake_key),
            "failed precompiled PSO must be cached so warm scans do not re-spawn workers"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_resolve_target_rejects_attachmentless_and_validates_mrt_extra_targets() {
        let Some((mut renderer, _guard)) = super::super::tests::test_renderer() else {
            return;
        };
        // Depth-only RT (DEPTH_ONLY + depth_bits 24).
        renderer.apply(Upload::UploadTexture(
            100,
            owned::Texture {
                width: 16,
                height: 16,
                layers: 1,
                mip_count: 1,
                format: texture_format::DEPTH_ONLY,
                depth_bits: 24,
                render_target: true,
                samples: 1,
                ..Default::default()
            },
        ));
        // Primary color RT (16x16, RGBA32Float = 16 bytes/sample).
        renderer.apply(Upload::UploadTexture(
            101,
            owned::Texture {
                width: 16,
                height: 16,
                layers: 1,
                mip_count: 1,
                format: texture_format::RGBA32_FLOAT,
                render_target: true,
                samples: 1,
                ..Default::default()
            },
        ));
        // Mismatched-size RT (8x8).
        renderer.apply(Upload::UploadTexture(
            102,
            owned::Texture {
                width: 8,
                height: 8,
                layers: 1,
                mip_count: 1,
                format: texture_format::RGBA32_FLOAT,
                render_target: true,
                samples: 1,
                ..Default::default()
            },
        ));
        // Matching-size RGBA32Float RTs for MRT byte-budget test.
        for h in 103..=108u64 {
            renderer.apply(Upload::UploadTexture(
                h,
                owned::Texture {
                    width: 16,
                    height: 16,
                    layers: 1,
                    mip_count: 1,
                    format: texture_format::RGBA32_FLOAT,
                    render_target: true,
                    samples: 1,
                    ..Default::default()
                },
            ));
        }

        let scan = ScanState {
            color_space: 1,
            screen_size: (16, 16),
            in_screen_frame: true,
            screen_stand_in: 0,
            no_srgb_write: false,
            gamma_framebuffer_srgb: false,
            overlay: false,
            wireframe: false,
            point_mode: false,
            invert_culling: false,
            state_flags: 0,
            state_override: None,
            depth_bias: [0.0; 2],
            uav_textures: [0; 8],
            view_is_identity: true,
            target: None,
            kw_set_id: Some(0),
            keywords_dirty: false,
            pass_tags_id: Some(0),
            pass_tags: &[],
            graphics_stopped: false,
            dots_flip: None,
            has_instanced_batch: false,
            has_mesh_instance: false,
            has_draw_setup: false,
            draw_shape: None,
            draw_indices_16: false,
            draw_index_range: None,
        };

        // Depth-only color paired with NO_TEXTURE depth has no attachments -> must return None.
        assert!(
            renderer
                .scan_resolve_target(&scan, 100, commands::NO_TEXTURE, 0, 0, &[])
                .is_none(),
            "depth-only target paired with NO_TEXTURE depth must be rejected as attachmentless"
        );
        // Depth-only color paired with a color-only texture (no depth) -> must return None.
        assert!(
            renderer
                .scan_resolve_target(&scan, 100, 101, 0, 0, &[])
                .is_none(),
            "depth-only target paired with depthless texture must be rejected as attachmentless"
        );
        // Depth-only color paired with itself -> valid depth-only target.
        let valid_depth = renderer
            .scan_resolve_target(&scan, 100, 100, 0, 0, &[])
            .expect("depth-only target with its own depth is valid");
        assert!(valid_depth.format.is_none());
        assert!(valid_depth.depth_format.is_some());

        // Mismatched-size extra MRT attachment must be skipped.
        let mrt_mismatch = renderer
            .scan_resolve_target(&scan, 101, commands::NO_TEXTURE, 0, 0, &[102])
            .expect("primary color RT is valid");
        assert_eq!(
            mrt_mismatch.extra_formats[0], None,
            "mismatched-size extra MRT attachment must not be bound"
        );

        // Byte-per-sample budget enforcement must match device limits and execute.rs identically.
        let extra_handles = [103, 104, 105, 106, 107, 108];
        let mrt_budget = renderer
            .scan_resolve_target(&scan, 101, commands::NO_TEXTURE, 0, 0, &extra_handles)
            .expect("primary color RT is valid");
        let limits = renderer.gpu.device.limits();
        let max_bytes = limits.max_color_attachment_bytes_per_sample;
        let max_attachments = limits.max_color_attachments as usize;
        let pixel_cost = mrt_budget
            .format
            .and_then(|f| f.target_pixel_byte_cost())
            .expect("primary color RT has pixel byte cost");
        let expected_extra = ((max_bytes / pixel_cost) as usize)
            .min(max_attachments)
            .min(8)
            .saturating_sub(1);
        let bound_extra = mrt_budget
            .extra_formats
            .iter()
            .filter(|f| f.is_some())
            .count();
        assert_eq!(
            bound_extra, expected_extra,
            "MRT extra attachments must respect max_color_attachment_bytes_per_sample"
        );
        // Parity control: execute.rs must produce the exact same MRT attachment formats.
        let mut mrt_batch = CommandBatch::new();
        let extra_range = mrt_batch.push_targets(&extra_handles);
        mrt_batch.push(Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 1,
            fixed_game_view: false,
        });
        mrt_batch.push(Command::SetTarget {
            color: 101,
            depth: commands::NO_TEXTURE,
            mip: 0,
            slice: 0,
            extra: extra_range,
        });
        mrt_batch.push(Command::EndFrame);
        renderer.execute(mrt_batch);
        assert_eq!(
            mrt_budget.extra_formats,
            renderer.state.target.as_ref().unwrap().extra_formats(),
            "scan_resolve_target MRT extra formats must match execute.rs"
        );
    }

    #[test]
    fn parallel_batch_precompile_works_for_precompiled_bundle_and_gles_cpu_mode() {
        let Some((mut renderer, _guard)) = super::super::tests::test_renderer() else {
            return;
        };
        let make_compiled = |rgb: &str| {
            unbound_shaders::Compiled {
            vertex: "@vertex fn vs(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(p, 1.0); }".into(),
            fragment: format!("@fragment fn fs() -> @location(0) vec4<f32> {{ return vec4<f32>({rgb}, 1.0); }}"),
            vertex_entry: "vs".into(),
            fragment_entry: "fs".into(),
            uniform_size: 0,
            uniform_bindings: Vec::new(),
            uniforms: Vec::new(),
            instanced_properties: Vec::new(),
            mesh_instance_stride: None,
            mesh_instance_uniform_scaling: false,
            mesh_instance_max_count: None,
            textures: Vec::new(),
            texture_dims: Vec::new(),
            texture_slots: Vec::new(),
            texture_aliases: Vec::new(),
            blocks: Vec::new(),
            buffers: Vec::new(),
            storage_textures: Vec::new(),
            main_texture: false,
            extra_vertex_inputs: false,
            vertex_inputs: true,
            framebuffer_fetch: 0,
            keywords: Vec::new(),
            fragment_without_depth: None,
            gles_pretranslated: None,
            native_fragment_outputs: 1,
            native_fragment_output_kinds: Vec::new(),
            native_stages: None,
        }
        };
        let shader_a_src = "Shader \"Test/BundledA\" { SubShader { Pass { HLSLPROGRAM\n// __UNBOUND_PRECOMPILED__:pk_a\nENDHLSL } } }";
        let shader_b_src = "Shader \"Test/BundledB\" { SubShader { Pass { HLSLPROGRAM\n// __UNBOUND_PRECOMPILED__:pk_b\nENDHLSL } } }";
        let bundle = unbound_shaders::bundle::PrecompiledShaderBundle {
            device: "vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Test/BundledA".into(),
                    guid: None,
                    virtual_path: "precompiled/BundledA.shader".into(),
                    stripped_shaderlab: shader_a_src.into(),
                },
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Test/BundledB".into(),
                    guid: None,
                    virtual_path: "precompiled/BundledB.shader".into(),
                    stripped_shaderlab: shader_b_src.into(),
                },
            ],
            variants: vec![
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/BundledA".into(),
                    program_key: "pk_a".into(),
                    keywords: Vec::new(),
                    linear: true,
                    uav_formats: Vec::new(),
                    compiled: make_compiled("1.0, 0.0, 0.0"),
                },
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/BundledB".into(),
                    program_key: "pk_b".into(),
                    keywords: Vec::new(),
                    linear: true,
                    uav_formats: Vec::new(),
                    compiled: make_compiled("0.0, 1.0, 0.0"),
                },
            ],
            compute_kernels: Vec::new(),
        };
        let precompiled =
            Arc::new(unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(bundle));
        let dir = std::env::temp_dir().join(format!(
            "unbound-precompile-bundle-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("BundledA.shader"), shader_a_src).expect("write BundledA");
        std::fs::write(dir.join("BundledB.shader"), shader_b_src).expect("write BundledB");
        renderer.shaders.resolver =
            Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
        renderer.apply(Upload::UploadMesh(
            1,
            owned::Mesh {
                positions: vec![
                    crate::protocol::Vector3 {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    crate::protocol::Vector3 {
                        x: 1.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    crate::protocol::Vector3 {
                        x: 0.0,
                        y: 1.0,
                        z: 0.0,
                    },
                ],
                normals: Vec::new(),
                tangents: Vec::new(),
                colors: Vec::new(),
                uv: std::array::from_fn(|_| Vec::new()),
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
            20,
            owned::Material {
                shader: "Test/BundledA".into(),
                render_queue: 2000,
                ..owned::Material::default()
            },
        ));
        renderer.apply(Upload::UpdateMaterial(
            21,
            owned::Material {
                shader: "Test/BundledB".into(),
                render_queue: 2000,
                ..owned::Material::default()
            },
        ));

        let build_batch = || {
            let mut batch = CommandBatch::new();
            let empty_targets = batch.push_targets(&[]);
            let empty_props = batch.push_properties(std::iter::empty());
            batch.push(Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 1,
                fixed_game_view: false,
            });
            batch.push(Command::SetTarget {
                color: 0,
                depth: 0,
                mip: 0,
                slice: 0,
                extra: empty_targets,
            });
            batch.push(Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: 20,
                main_texture: 0,
                model: IDENTITY,
                color: [1.0; 4],
                tint: commands::DrawTint::None,
                clip: None,
                flip_winding: false,
                raw_winding: false,
                pass: -1,
                properties: empty_props,
            }));
            batch.push(Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: 21,
                main_texture: 0,
                model: IDENTITY,
                color: [1.0; 4],
                tint: commands::DrawTint::None,
                clip: None,
                flip_winding: false,
                raw_winding: false,
                pass: -1,
                properties: empty_props,
            }));
            batch.push(Command::EndFrame);
            batch
        };

        // Case 1: Precompiled-only bundle (no runtime compiler!) with worker PSO creation allowed.
        if !renderer.gpu.is_gles {
            renderer.shaders.compiled = compiled::CompiledPrograms::new(None)
                .with_precompiled(precompiled.clone())
                .with_worker_gpu_create(true);
            let batch = build_batch();
            assert_eq!(
                renderer.collect_precompile_jobs(&batch, true).len(),
                2,
                "precompiled bundle must discover 2 cold variant jobs"
            );
            renderer.precompile_batch(&batch);
            assert_eq!(
                renderer.shaders.compiled.prepared_counts("Test/BundledA"),
                (1, 1),
                "BundledA program and PSO must be precompiled in parallel"
            );
            assert_eq!(
                renderer.shaders.compiled.prepared_counts("Test/BundledB"),
                (1, 1),
                "BundledB program and PSO must be precompiled in parallel"
            );
            assert!(
                renderer.collect_precompile_jobs(&batch, true).is_empty(),
                "warm precompiled bundle scan must emit zero jobs"
            );
        }

        // Case 2: GLES/CPU-only mode (`worker_gpu_create_allowed = false`): must still build
        // ProgramGpu modules in parallel without building PSOs off-thread!
        renderer.shaders.compiled = compiled::CompiledPrograms::new(None)
            .with_precompiled(precompiled)
            .with_worker_gpu_create(false);
        let batch = build_batch();
        assert_eq!(
            renderer.collect_precompile_jobs(&batch, false).len(),
            2,
            "GLES CPU-only mode must discover 2 cold variant jobs"
        );
        renderer.precompile_batch(&batch);
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/BundledA"),
            (1, 0),
            "GLES CPU-only precompile must build ProgramGpu module without off-thread PSO"
        );
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/BundledB"),
            (1, 0),
            "GLES CPU-only precompile must build ProgramGpu module without off-thread PSO"
        );
        assert!(
            renderer.collect_precompile_jobs(&batch, false).is_empty(),
            "warm GLES CPU-only scan must emit zero jobs"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn precompiled_stripped_shader_feature_disable_falls_back_to_base_pixels() {
        let Some((mut renderer, _guard)) = super::super::tests::test_renderer() else {
            return;
        };
        let make_compiled = |rgb: &str, keywords: Vec<String>| {
            unbound_shaders::Compiled {
            vertex: "@vertex fn vs(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(p, 1.0); }".into(),
            fragment: format!("@fragment fn fs() -> @location(0) vec4<f32> {{ return vec4<f32>({rgb}, 1.0); }}"),
            vertex_entry: "vs".into(),
            fragment_entry: "fs".into(),
            uniform_size: 0,
            uniform_bindings: Vec::new(),
            uniforms: Vec::new(),
            instanced_properties: Vec::new(),
            mesh_instance_stride: None,
            mesh_instance_uniform_scaling: false,
            mesh_instance_max_count: None,
            textures: Vec::new(),
            texture_dims: Vec::new(),
            texture_slots: Vec::new(),
            texture_aliases: Vec::new(),
            blocks: Vec::new(),
            buffers: Vec::new(),
            storage_textures: Vec::new(),
            main_texture: false,
            extra_vertex_inputs: false,
            vertex_inputs: true,
            framebuffer_fetch: 0,
            keywords,
            fragment_without_depth: None,
            gles_pretranslated: None,
            native_fragment_outputs: 1,
            native_fragment_output_kinds: Vec::new(),
            native_stages: None,
        }
        };

        let stripped_src = "Shader \"Test/StrippedFeature\" { SubShader { Pass { Cull Off ZWrite Off ZTest Always HLSLPROGRAM\n// __UNBOUND_PRECOMPILED__:pk_sf\nENDHLSL } } }";
        let control_src = "Shader \"Test/ControlFeature\" { SubShader { Pass { Cull Off ZWrite Off ZTest Always HLSLPROGRAM\n// __UNBOUND_PRECOMPILED__:pk_ctrl\nENDHLSL } } }";
        let bundle = unbound_shaders::bundle::PrecompiledShaderBundle {
            device: "gles3".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Test/StrippedFeature".into(),
                    guid: None,
                    virtual_path: "precompiled/StrippedFeature.shader".into(),
                    stripped_shaderlab: stripped_src.into(),
                },
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Test/ControlFeature".into(),
                    guid: None,
                    virtual_path: "precompiled/ControlFeature.shader".into(),
                    stripped_shaderlab: control_src.into(),
                },
            ],
            variants: vec![
                // Stripped shader_feature shader: only `[]` (dark base) and `[RIM_ON, RTT_ON]`
                // (bright rim) are bundled; `[RIM_ON]` alone was stripped.
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/StrippedFeature".into(),
                    program_key: "pk_sf".into(),
                    keywords: Vec::new(),
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_compiled("0.25, 0.23, 0.22", Vec::new()),
                },
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/StrippedFeature".into(),
                    program_key: "pk_sf".into(),
                    keywords: vec!["RIM_ON".into(), "RTT_ON".into()],
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_compiled(
                        "0.80, 0.80, 0.80",
                        vec!["RIM_ON".into(), "RTT_ON".into()],
                    ),
                },
                // Control shader (e.g. multi_compile or SVC): `[RIM_ON]` IS bundled.
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/ControlFeature".into(),
                    program_key: "pk_ctrl".into(),
                    keywords: Vec::new(),
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_compiled("0.25, 0.23, 0.22", Vec::new()),
                },
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/ControlFeature".into(),
                    program_key: "pk_ctrl".into(),
                    keywords: vec!["RIM_ON".into()],
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_compiled("0.80, 0.80, 0.80", vec!["RIM_ON".into()]),
                },
            ],
            compute_kernels: Vec::new(),
        };
        let precompiled =
            Arc::new(unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(bundle));
        let dir = std::env::temp_dir().join(format!(
            "unbound-precompile-sf-fallback-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("StrippedFeature.shader"), stripped_src).expect("write shader");
        std::fs::write(dir.join("ControlFeature.shader"), control_src).expect("write control");
        renderer.shaders.resolver =
            Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
        renderer.shaders.compiled =
            compiled::CompiledPrograms::new(None).with_precompiled(precompiled);

        // Fullscreen clip-space triangle covering the 16x16 offscreen RT.
        renderer.apply(Upload::UploadMesh(
            1,
            owned::Mesh {
                positions: vec![
                    crate::protocol::Vector3 {
                        x: -1.0,
                        y: -1.0,
                        z: 0.0,
                    },
                    crate::protocol::Vector3 {
                        x: 3.0,
                        y: -1.0,
                        z: 0.0,
                    },
                    crate::protocol::Vector3 {
                        x: -1.0,
                        y: 3.0,
                        z: 0.0,
                    },
                ],
                normals: Vec::new(),
                tangents: Vec::new(),
                colors: Vec::new(),
                uv: std::array::from_fn(|_| Vec::new()),
                indices: vec![0, 1, 2],
                submeshes: vec![crate::protocol::SubMeshPacket {
                    index_start: 0,
                    index_count: 3,
                    topology: 0,
                    base_vertex: 0,
                }],
            },
        ));
        renderer.apply(Upload::UploadTexture(
            101,
            owned::Texture {
                width: 16,
                height: 16,
                layers: 1,
                mip_count: 1,
                format: texture_format::LINEAR_RGBA8,
                render_target: true,
                samples: 1,
                ..Default::default()
            },
        ));

        let draw_and_read = |renderer: &mut UnityRenderer, mat_id: u64| -> [u8; 4] {
            let mut batch = CommandBatch::new();
            let empty_targets = batch.push_targets(&[]);
            let empty_props = batch.push_properties(std::iter::empty());
            batch.push(Command::BeginFrame {
                screen_width: 16,
                screen_height: 16,
                color_space: 0,
                fixed_game_view: false,
            });
            batch.push(Command::SetTarget {
                color: 101,
                depth: commands::NO_TEXTURE,
                mip: 0,
                slice: 0,
                extra: empty_targets,
            });
            batch.push(Command::Clear {
                flags: 1,
                color: [0.0, 0.0, 0.0, 1.0],
                depth: 1.0,
                stencil: 0,
            });
            batch.push(Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: mat_id,
                main_texture: 0,
                model: IDENTITY,
                color: [1.0; 4],
                tint: commands::DrawTint::None,
                clip: None,
                flip_winding: false,
                raw_winding: false,
                pass: -1,
                properties: empty_props,
            }));
            batch.push(Command::EndFrame);
            renderer.execute(batch);
            let px = renderer
                .read_pixels(101, [8, 8, 1, 1], false)
                .expect("readback RT pixel");
            [px[0], px[1], px[2], px[3]]
        };

        // 1. Live pass with [RIM_ON, RTT_ON]: exact bundled variant renders bright rim (~204).
        renderer.apply(Upload::UpdateMaterial(
            20,
            owned::Material {
                shader: "Test/StrippedFeature".into(),
                render_queue: 2000,
                keywords: vec!["RIM_ON".into(), "RTT_ON".into()],
                ..owned::Material::default()
            },
        ));
        let live_px = draw_and_read(&mut renderer, 20);
        assert!(
            live_px[0] >= 195 && live_px[1] >= 195 && live_px[2] >= 195,
            "live [RIM_ON, RTT_ON] draw must render bright rim, got {live_px:?}"
        );

        // 2. Thumbnail pass after DisableKeyword("RTT_ON") -> [RIM_ON] stripped -> falls back to
        //    base `[]` and renders dark base (~64, 59, 56), matching Unity built player.
        renderer.apply(Upload::UpdateMaterial(
            20,
            owned::Material {
                shader: "Test/StrippedFeature".into(),
                render_queue: 2000,
                keywords: vec!["RIM_ON".into()],
                ..owned::Material::default()
            },
        ));
        let thumb_px = draw_and_read(&mut renderer, 20);
        assert!(
            thumb_px[0] <= 75 && thumb_px[1] <= 70 && thumb_px[2] <= 66,
            "stripped [RIM_ON] fallback must render dark base without rim, got {thumb_px:?}"
        );

        // 3. Control: when [RIM_ON] IS bundled (multi_compile / SVC), [RIM_ON] renders bright rim.
        renderer.apply(Upload::UpdateMaterial(
            21,
            owned::Material {
                shader: "Test/ControlFeature".into(),
                render_queue: 2000,
                keywords: vec!["RIM_ON".into()],
                ..owned::Material::default()
            },
        ));
        let ctrl_px = draw_and_read(&mut renderer, 21);
        assert!(
            ctrl_px[0] >= 195 && ctrl_px[1] >= 195 && ctrl_px[2] >= 195,
            "control bundled [RIM_ON] must render bright rim, got {ctrl_px:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parallel_precompile_skips_only_updated_material_and_precompiles_rest_with_exact_pixels() {
        let Some((mut renderer, _guard)) = super::super::tests::test_renderer() else {
            return;
        };
        let make_compiled = |rgb: &str| {
            unbound_shaders::Compiled {
            vertex: "@vertex fn vs(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(p, 1.0); }".into(),
            fragment: format!(
                "@fragment fn fs() -> @location(0) vec4<f32> {{ return vec4<f32>({rgb}, 1.0); }}"
            ),
            vertex_entry: "vs".into(),
            fragment_entry: "fs".into(),
            uniform_size: 0,
            uniform_bindings: Vec::new(),
            uniforms: Vec::new(),
            instanced_properties: Vec::new(),
            mesh_instance_stride: None,
            mesh_instance_uniform_scaling: false,
            mesh_instance_max_count: None,
            textures: Vec::new(),
            texture_dims: Vec::new(),
            texture_slots: Vec::new(),
            texture_aliases: Vec::new(),
            blocks: Vec::new(),
            buffers: Vec::new(),
            storage_textures: Vec::new(),
            main_texture: false,
            extra_vertex_inputs: false,
            vertex_inputs: true,
            framebuffer_fetch: 0,
            keywords: Vec::new(),
            fragment_without_depth: None,
            gles_pretranslated: None,
            native_fragment_outputs: 1,
            native_fragment_output_kinds: Vec::new(),
            native_stages: None,
        }
        };
        let src_a = "Shader \"Test/InlineA\" { SubShader { Pass { Cull Off ZWrite Off ZTest Always HLSLPROGRAM\n// __UNBOUND_PRECOMPILED__:pk_ia\nENDHLSL } } }";
        let src_b = "Shader \"Test/InlineB\" { SubShader { Pass { Cull Off ZWrite Off ZTest Always HLSLPROGRAM\n// __UNBOUND_PRECOMPILED__:pk_ib\nENDHLSL } } }";
        let src_c = "Shader \"Test/InlineC\" { SubShader { Pass { Cull Off ZWrite Off ZTest Always HLSLPROGRAM\n// __UNBOUND_PRECOMPILED__:pk_ic\nENDHLSL } } }";
        let bundle = unbound_shaders::bundle::PrecompiledShaderBundle {
            device: "vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Test/InlineA".into(),
                    guid: None,
                    virtual_path: "precompiled/InlineA.shader".into(),
                    stripped_shaderlab: src_a.into(),
                },
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Test/InlineB".into(),
                    guid: None,
                    virtual_path: "precompiled/InlineB.shader".into(),
                    stripped_shaderlab: src_b.into(),
                },
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Test/InlineC".into(),
                    guid: None,
                    virtual_path: "precompiled/InlineC.shader".into(),
                    stripped_shaderlab: src_c.into(),
                },
            ],
            variants: vec![
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/InlineA".into(),
                    program_key: "pk_ia".into(),
                    keywords: Vec::new(),
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_compiled("0.9, 0.1, 0.1"),
                },
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/InlineB".into(),
                    program_key: "pk_ib".into(),
                    keywords: Vec::new(),
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_compiled("0.1, 0.9, 0.1"),
                },
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/InlineC".into(),
                    program_key: "pk_ic".into(),
                    keywords: Vec::new(),
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_compiled("0.1, 0.2, 0.9"),
                },
            ],
            compute_kernels: Vec::new(),
        };
        let precompiled =
            Arc::new(unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(bundle));
        let dir = std::env::temp_dir().join(format!(
            "unbound-precompile-inline-mat-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("InlineA.shader"), src_a).expect("write InlineA");
        std::fs::write(dir.join("InlineB.shader"), src_b).expect("write InlineB");
        std::fs::write(dir.join("InlineC.shader"), src_c).expect("write InlineC");
        renderer.shaders.resolver =
            Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
        renderer.shaders.compiled = compiled::CompiledPrograms::new(None)
            .with_precompiled(precompiled)
            .with_worker_gpu_create(!renderer.gpu.is_gles);

        renderer.apply(Upload::UploadTexture(
            101,
            owned::Texture {
                width: 16,
                height: 16,
                layers: 1,
                mip_count: 1,
                format: texture_format::LINEAR_RGBA8,
                render_target: true,
                samples: 1,
                ..Default::default()
            },
        ));
        renderer.apply(Upload::UploadMesh(
            1,
            owned::Mesh {
                positions: vec![
                    crate::protocol::Vector3 {
                        x: -1.0,
                        y: -1.0,
                        z: 0.0,
                    },
                    crate::protocol::Vector3 {
                        x: 3.0,
                        y: -1.0,
                        z: 0.0,
                    },
                    crate::protocol::Vector3 {
                        x: -1.0,
                        y: 3.0,
                        z: 0.0,
                    },
                ],
                normals: Vec::new(),
                tangents: Vec::new(),
                colors: Vec::new(),
                uv: std::array::from_fn(|_| Vec::new()),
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
            20,
            owned::Material {
                shader: "Test/InlineA".into(),
                render_queue: 2000,
                ..owned::Material::default()
            },
        ));
        renderer.apply(Upload::UpdateMaterial(
            21,
            owned::Material {
                shader: "Test/InlineB".into(),
                render_queue: 2000,
                ..owned::Material::default()
            },
        ));
        renderer.apply(Upload::UpdateMaterial(
            22,
            owned::Material {
                shader: "Test/InlineA".into(),
                render_queue: 2000,
                ..owned::Material::default()
            },
        ));

        // Build a cold frame batch that mutates material 22 inline (InlineA -> InlineC) BEFORE
        // drawing unrelated cold materials 20 (InlineA), 21 (InlineB), and mutated 22 (InlineC).
        let mut batch = CommandBatch::new();
        let empty_targets = batch.push_targets(&[]);
        let empty_props = batch.push_properties(std::iter::empty());
        let empty_kws = batch.push_names(std::iter::empty());
        batch.push(Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 0,
            fixed_game_view: false,
        });
        batch.push(Command::SetTarget {
            color: 101,
            depth: commands::NO_TEXTURE,
            mip: 0,
            slice: 0,
            extra: empty_targets,
        });
        batch.push(Command::Clear {
            flags: 1,
            color: [0.0, 0.0, 0.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        batch.push(Command::UpdateMaterial(commands::UpdateMaterial {
            handle: 22,
            shader: PropName::from("Test/InlineC"),
            render_queue: 2000,
            keywords: empty_kws,
            properties: empty_props,
        }));
        for mat in [20u64, 21, 22] {
            batch.push(Command::Draw(commands::Draw {
                mesh: 1,
                submesh: 0,
                material: mat,
                main_texture: 0,
                model: IDENTITY,
                color: [1.0; 4],
                tint: commands::DrawTint::None,
                clip: None,
                flip_winding: false,
                raw_winding: false,
                pass: -1,
                properties: empty_props,
            }));
        }
        batch.push(Command::EndFrame);

        // Must discover the 2 unmutated cold variants (InlineA, InlineB) while skipping mutated 22.
        let build_pso = !renderer.gpu.is_gles;
        assert_eq!(
            renderer.collect_precompile_jobs(&batch, build_pso).len(),
            2,
            "inline UpdateMaterial(22) must not abort parallel precompile for materials 20 and 21"
        );
        renderer.precompile_batch(&batch);
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/InlineA"),
            (1, usize::from(build_pso))
        );
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/InlineB"),
            (1, usize::from(build_pso))
        );
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/InlineC"),
            (0, 0),
            "mutated material 22 must wait for execution to pick up its updated shader InlineC"
        );

        // Executing the batch must still render material 22 with its updated InlineC blue color!
        renderer.execute(batch);
        let px = renderer
            .read_pixels(101, [8, 8, 1, 1], false)
            .expect("readback RT pixel");
        assert!(
            px[2] >= 210 && px[0] <= 40 && px[1] <= 70,
            "inline-updated material 22 must render InlineC blue, got {px:?}"
        );
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/InlineC"),
            (1, 1)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dirty_materials_stays_inline_up_to_sixteen_and_overflows_cleanly() {
        let mut dirty = DirtyMaterials::new();
        for h in 1..=16u64 {
            dirty.insert(h);
            // Duplicate insert must not trigger overflow.
            dirty.insert(h);
        }
        assert!(dirty.overflow.is_none());
        for h in 1..=16u64 {
            assert!(dirty.contains(h));
        }
        assert!(!dirty.contains(17));

        // 17th distinct handle transitions cleanly to HashSet overflow while preserving all 1..=16.
        dirty.insert(17);
        dirty.insert(100);
        assert!(dirty.overflow.is_some());
        for h in 1..=17u64 {
            assert!(dirty.contains(h));
        }
        assert!(dirty.contains(100));
        assert!(!dirty.contains(18));
    }
}
