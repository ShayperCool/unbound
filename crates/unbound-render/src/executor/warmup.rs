use super::*;
use crate::async_shader::VariantKey;
use crate::compiled::{Depthless, ProgramGpu};
use std::sync::atomic::{AtomicUsize, Ordering};
use unbound_shaders::Program;
#[cfg(feature = "runtime-shader-compile")]
use unbound_shaders::ShaderCompiler;

struct WarmupVariantPlan {
    key: VariantKey,
    pruned_key: Option<VariantKey>,
    extra_aliases: Vec<VariantKey>,
    shader: String,
    source: Program,
    pass_state: crate::materials::RenderState,
    stencil_ref: u32,
}

impl UnityRenderer {
    /// Prepare real GPU programs and pipelines for the current attachment configuration.
    /// As with an ordinary draw, a different later render state can require another pipeline.
    pub fn shader_warmup(
        &mut self,
        request: crate::protocol::ShaderWarmupRequest,
    ) -> Result<String, String> {
        if request.stats {
            let (programs, pipelines) = self.shaders.compiled.prepared_counts(&request.shader);
            return Ok(
                serde_json::json!({"programs": programs, "pipelines": pipelines}).to_string(),
            );
        }
        let material = owned::Material {
            shader: request.shader,
            render_queue: -1,
            keywords: request.keywords,
            ..Default::default()
        };
        let sources = if request.all_variants {
            self.shaders.resolver.warmup_sources(&material)?
        } else {
            vec![self.shaders.resolver.resolve(&material)]
        };
        let target = match self.state.target.clone() {
            Some(target) => target,
            None => self.screen_target(self.targets.color_space),
        };
        let layout = self.shaders.pipelines.texture_layout.clone();
        let linear = self.targets.color_space == 1;

        // Collect all (resolved_idx, pass_index, keywords) entries once so we can compile cold
        // variants and their topology/mirrored PSOs in parallel before running the exact
        // canonical warmup loop below.
        let mut expanded: Vec<(usize, usize, Vec<Vec<String>>)> = Vec::new();
        for (src_idx, resolved) in sources.iter().enumerate() {
            let passes: Vec<usize> = if request.all_variants {
                (0..resolved.all.len()).collect()
            } else {
                request.passes.clone()
            };
            for index in passes {
                let pass = match resolved
                    .all
                    .get(index)
                    .ok_or("warm-up pass is out of range")?
                {
                    Ok(pass) => pass,
                    Err(why) => {
                        tracing::warn!(
                            "shader `{}` pass {index} cannot draw during warm-up: {why}",
                            resolved.shader
                        );
                        continue;
                    }
                };
                if pass.grab.is_some() {
                    continue;
                }
                let raw_variants: Vec<Vec<String>> = if request.all_variants {
                    self.shaders
                        .compiled
                        .warmup_variants(&pass.program, linear)?
                        .collect()
                } else {
                    vec![material.keywords.clone()]
                };
                let mut kw_sets = Vec::with_capacity(raw_variants.len());
                for variant in raw_variants {
                    let instancing = variant.iter().any(|k| k == super::INSTANCING_KEYWORD);
                    for replay in [false, true] {
                        if replay && !instancing {
                            continue;
                        }
                        let mut keywords: Vec<String> = variant
                            .iter()
                            .filter(|k| *k != super::INSTANCING_KEYWORD)
                            .cloned()
                            .collect();
                        if replay {
                            keywords.push(super::INSTANCING_KEYWORD.into());
                            keywords.push(unbound_shaders::MESH_INSTANCE_REPLAY.into());
                        }
                        kw_sets.push(keywords);
                    }
                }
                expanded.push((src_idx, index, kw_sets));
            }
        }

        self.parallel_prewarm_variants(&sources, &expanded, &target, &layout, linear);

        let build_pso_on_worker =
            !self.gpu.is_gles && self.shaders.compiled.worker_gpu_create_allowed();
        for (src_idx, index, kw_sets) in expanded {
            let resolved = &sources[src_idx];
            let Ok(pass) = &resolved.all[index] else {
                continue;
            };
            for keywords in kw_sets {
                let (id, errored) = self.variant_or_error(
                    &resolved.shader,
                    &pass.program,
                    &keywords,
                    linear,
                    &layout,
                    &[None; 8],
                );
                let id = id.ok_or_else(|| {
                    format!(
                        "shader `{}` pass {index} could not be warmed up",
                        resolved.shader
                    )
                })?;
                // Program preparation does not require this attachment configuration.
                // As with other later target changes, an incompatible scalar type can
                // require a pipeline on the first draw into the appropriate target.
                if !self
                    .shaders
                    .compiled
                    .accepts_target(id, target.format, &target.extra_formats())
                {
                    continue;
                }
                let topologies: &[resources::Topology] =
                    if self.shaders.compiled.patch_control_points(id) > 0 {
                        &[resources::Topology::Triangles]
                    } else {
                        match self.shaders.compiled.geometry_input(id) {
                            Some(unbound_shaders::stages::GeometryInput::Points) => {
                                &[resources::Topology::Points]
                            }
                            Some(unbound_shaders::stages::GeometryInput::Lines) => {
                                &[resources::Topology::Lines, resources::Topology::LineStrip]
                            }
                            Some(unbound_shaders::stages::GeometryInput::Triangles) => {
                                &[resources::Topology::Triangles]
                            }
                            None => &[
                                resources::Topology::Triangles,
                                resources::Topology::Lines,
                                resources::Topology::LineStrip,
                                resources::Topology::Points,
                            ],
                        }
                    };
                let mut needed_keys: Vec<PipelineKey> = Vec::with_capacity(topologies.len() * 2);
                for &topology in topologies {
                    for mirrored in [false, true] {
                        let (state, _) = self.draw_state(
                            if errored {
                                Default::default()
                            } else {
                                pass.state
                            },
                            pass.stencil_ref,
                            mirrored,
                        );
                        let pk = PipelineKey {
                            state,
                            topology,
                            strip_index: strip_index(topology, false),
                            format: target.format,
                            depth: target.depth_format,
                            samples: target.samples,
                            depth_bias: self.state.depth_bias.map(f32::to_bits),
                            extra: target.extra_formats(),
                            packed: target.packed_formats(),
                            color_unorm8: false,
                        };
                        if !self.shaders.compiled.has_pipeline(id, &pk)
                            && !needed_keys.contains(&pk)
                        {
                            needed_keys.push(pk);
                        }
                    }
                }
                if build_pso_on_worker && needed_keys.len() >= 2 {
                    self.parallel_prewarm_pipelines(id, &needed_keys);
                }
                for pk in needed_keys {
                    self.shaders.compiled.pipeline(&self.gpu.device, id, pk)?;
                }
            }
        }
        Ok("{}".into())
    }

    fn parallel_prewarm_variants(
        &mut self,
        sources: &[ResolvedMaterial],
        expanded: &[(usize, usize, Vec<Vec<String>>)],
        target: &Target,
        layout: &wgpu::BindGroupLayout,
        linear: bool,
    ) {
        let precompiled = self.shaders.compiled.precompiled().cloned();
        #[cfg(feature = "runtime-shader-compile")]
        let worker_settings = self.shaders.compiled.worker_settings().cloned();
        #[cfg(not(feature = "runtime-shader-compile"))]
        let worker_settings: Option<()> = None;
        if precompiled.is_none() && worker_settings.is_none() {
            return;
        }

        let mut plans: Vec<WarmupVariantPlan> = Vec::new();
        let mut seen: HashMap<VariantKey, usize> = HashMap::default();
        for (src_idx, index, kw_sets) in expanded {
            let resolved = &sources[*src_idx];
            let Ok(pass) = &resolved.all[*index] else {
                continue;
            };
            for keywords in kw_sets {
                let variant_key = VariantKey::from_hash(pass.program_hash, keywords, linear, &[]);
                let pruned_key = self
                    .shaders
                    .compiled
                    .prune_precompiled_keywords(&resolved.shader, keywords)
                    .map(|pkw| VariantKey::from_hash(pass.program_hash, &pkw, linear, &[]));
                if self
                    .shaders
                    .compiled
                    .variant_lookup_cached(&variant_key)
                    .is_some()
                {
                    continue;
                }
                if let Some(pk) = pruned_key.as_ref()
                    && let Some(Ok(id)) = self.shaders.compiled.variant_lookup_cached(pk)
                {
                    self.shaders.compiled.alias_pruned_variant(variant_key, id);
                    continue;
                }
                let dedup = pruned_key.as_ref().unwrap_or(&variant_key);
                if let Some(&plan_idx) = seen.get(dedup) {
                    if variant_key != plans[plan_idx].key
                        && !plans[plan_idx].extra_aliases.contains(&variant_key)
                    {
                        plans[plan_idx].extra_aliases.push(variant_key);
                    }
                } else {
                    let plan_idx = plans.len();
                    seen.insert(dedup.clone(), plan_idx);
                    plans.push(WarmupVariantPlan {
                        key: variant_key,
                        pruned_key,
                        extra_aliases: Vec::new(),
                        shader: resolved.shader.clone(),
                        source: pass.program.clone(),
                        pass_state: pass.state,
                        stencil_ref: pass.stencil_ref,
                    });
                }
            }
        }
        if plans.len() < 2 {
            return;
        }

        let build_pso_on_worker =
            !self.gpu.is_gles && self.shaders.compiled.worker_gpu_create_allowed();
        let max_workers = std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(4)
            .saturating_sub(2)
            .clamp(2, 4);
        let worker_count = plans.len().min(max_workers);
        let next_idx = AtomicUsize::new(0);
        let device = self.gpu.device.clone();
        let storage_caps = self.gpu.storage_caps;
        let pipeline_cache = self.gpu.pipeline_cache.as_deref();
        let target_format = target.format;
        let target_depth = target.depth_format;
        let target_samples = target.samples;
        let target_extra = target.extra_formats();
        let target_packed = target.packed_formats();
        let depth_bias = self.state.depth_bias.map(f32::to_bits);
        let state_pair: Vec<(crate::materials::RenderState, crate::materials::RenderState)> = plans
            .iter()
            .map(|p| {
                (
                    self.draw_state(p.pass_state, p.stencil_ref, false).0,
                    self.draw_state(p.pass_state, p.stencil_ref, true).0,
                )
            })
            .collect();

        let worker_fn = || {
            #[cfg(feature = "runtime-shader-compile")]
            let mut local_compiler: Option<Result<ShaderCompiler, String>> = None;
            let mut local_native_placeholder: Option<wgpu::ShaderModule> = None;
            let mut out = Vec::new();
            loop {
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                let Some(plan) = plans.get(idx) else {
                    break;
                };
                let lookup_kws = plan
                    .pruned_key
                    .as_ref()
                    .map_or(plan.key.keywords.as_slice(), |pk| pk.keywords.as_slice());
                let mut from_bundle = false;
                let compiled_res = if let Some(bundle) = precompiled.as_deref()
                    && let Some(hit) =
                        bundle.lookup_graphics(&plan.shader, &plan.source, lookup_kws, linear, &[])
                {
                    from_bundle = true;
                    Ok(hit)
                } else {
                    #[cfg(feature = "runtime-shader-compile")]
                    {
                        if let Some(settings) = worker_settings.as_ref() {
                            let compiler = local_compiler.get_or_insert_with(|| {
                                ShaderCompiler::new(settings.clone()).map_err(|e| format!("{e:#}"))
                            });
                            match compiler {
                                Ok(compiler) => compiler
                                    .compile_with_uav_formats(
                                        &plan.source,
                                        &plan.key.keywords,
                                        linear,
                                        &[],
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
                let result: Result<(ProgramGpu, Vec<(PipelineKey, String)>), String> = compiled_res
                    .and_then(|program| {
                        let mut gpu = compiled::build_program_gpu(
                            &device,
                            storage_caps,
                            &plan.shader,
                            program,
                            linear,
                            layout,
                            &mut local_native_placeholder,
                        )?;
                        let mut failed_psos = Vec::new();
                        if build_pso_on_worker
                            && crate::pipelines::output_mismatch(
                                target_format,
                                &target_extra,
                                gpu.fragment_meta.output_kinds,
                            )
                            .is_none()
                        {
                            let topologies: &[resources::Topology] = if gpu
                                .native_stages
                                .as_ref()
                                .is_some_and(|s| s.patch_control_points > 0)
                            {
                                &[resources::Topology::Triangles]
                            } else {
                                match gpu
                                    .program
                                    .native_stages
                                    .as_ref()
                                    .and_then(|s| s.geometry_input)
                                {
                                    Some(unbound_shaders::stages::GeometryInput::Points) => {
                                        &[resources::Topology::Points]
                                    }
                                    Some(unbound_shaders::stages::GeometryInput::Lines) => &[
                                        resources::Topology::Lines,
                                        resources::Topology::LineStrip,
                                    ],
                                    Some(unbound_shaders::stages::GeometryInput::Triangles) => {
                                        &[resources::Topology::Triangles]
                                    }
                                    None => &[
                                        resources::Topology::Triangles,
                                        resources::Topology::Lines,
                                        resources::Topology::LineStrip,
                                        resources::Topology::Points,
                                    ],
                                }
                            };
                            let (state_normal, state_mirrored) = state_pair[idx];
                            for &topology in topologies {
                                for state in [state_normal, state_mirrored] {
                                    let raw_pk = PipelineKey {
                                        state,
                                        topology,
                                        strip_index: strip_index(topology, false),
                                        format: target_format,
                                        depth: target_depth,
                                        samples: target_samples,
                                        depth_bias,
                                        extra: target_extra,
                                        packed: target_packed,
                                        color_unorm8: false,
                                    };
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
                        }
                        Ok((gpu, failed_psos))
                    });
                out.push((idx, from_bundle, result));
            }
            out
        };

        let mut outcomes = Vec::with_capacity(plans.len());
        std::thread::scope(|s| {
            let mut handles = Vec::with_capacity(worker_count - 1);
            for _ in 1..worker_count {
                handles.push(s.spawn(&worker_fn));
            }
            outcomes.extend(worker_fn());
            for handle in handles {
                if let Ok(mut part) = handle.join() {
                    outcomes.append(&mut part);
                }
            }
        });
        outcomes.sort_unstable_by_key(|(idx, _, _)| *idx);
        for (idx, from_bundle, result) in outcomes {
            let plan = &plans[idx];
            self.shaders.compiled.install_precompiled_variant(
                plan.key.clone(),
                plan.pruned_key.clone(),
                plan.extra_aliases.clone(),
                from_bundle,
                &plan.shader,
                result,
            );
        }
    }

    fn parallel_prewarm_pipelines(&mut self, program_id: u32, keys: &[PipelineKey]) {
        let Some(inputs) = self.shaders.compiled.clone_pso_inputs(program_id) else {
            return;
        };
        let max_workers = std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(4)
            .saturating_sub(2)
            .clamp(2, 4);
        let worker_count = keys.len().min(max_workers);
        let next_idx = AtomicUsize::new(0);
        let device = self.gpu.device.clone();
        let pipeline_cache = self.gpu.pipeline_cache.as_deref();

        let worker_fn = || {
            let mut out: Vec<(
                usize,
                Result<
                    (wgpu::RenderPipeline, Option<Result<Depthless, String>>),
                    (String, Option<Result<Depthless, String>>),
                >,
            )> = Vec::new();
            loop {
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                let Some(&pk) = keys.get(idx) else {
                    break;
                };
                let res = compiled::build_render_pipeline_for_program(
                    &device,
                    &inputs.shader,
                    &inputs.layout,
                    &inputs.vertex,
                    &inputs.fragment,
                    inputs.fragment_meta,
                    &inputs.program,
                    inputs.vertex_stream_mask,
                    inputs.native_stages.as_ref(),
                    inputs.depthless.as_ref(),
                    pk,
                    pipeline_cache,
                );
                out.push((idx, res));
            }
            out
        };

        let mut outcomes = Vec::with_capacity(keys.len());
        std::thread::scope(|s| {
            let mut handles = Vec::with_capacity(worker_count - 1);
            for _ in 1..worker_count {
                handles.push(s.spawn(&worker_fn));
            }
            outcomes.extend(worker_fn());
            for handle in handles {
                if let Ok(mut part) = handle.join() {
                    outcomes.append(&mut part);
                }
            }
        });
        outcomes.sort_unstable_by_key(|(idx, _)| *idx);
        for (idx, res) in outcomes {
            self.shaders
                .compiled
                .install_precompiled_pipeline(program_id, keys[idx], res);
        }
    }

    pub(super) fn draw_state(
        &self,
        mut state: crate::materials::RenderState,
        mut stencil_ref: u32,
        mirrored: bool,
    ) -> (crate::materials::RenderState, u32) {
        if state.gui_ztest {
            state.ztest = if self.state.overlay { 8 } else { 4 };
        }
        if let Some(o) = &self.state.state_override {
            stencil_ref = apply_override(&mut state, stencil_ref, o);
        }
        state.wireframe = self.state.wireframe;
        state.point_mode = self.state.point_mode;
        // The device's depth direction: tests and offsets mirrored on reversed Z.
        if self.gpu.conventions.reversed_z {
            state.ztest = super::mirror_compare(state.ztest);
            state.offset = state.offset.map(|o| -o);
        }
        state.faces_turned = self.state.invert_culling != mirrored;
        (state, stencil_ref)
    }
}
