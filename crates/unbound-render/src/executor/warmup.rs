use super::*;
use crate::async_shader::VariantKey;
use crate::compiled::{Depthless, ProgramGpu, PsoBuildInputs};
use std::sync::atomic::{AtomicUsize, Ordering};
use unbound_shaders::Program;
#[cfg(feature = "runtime-shader-compile")]
use unbound_shaders::ShaderCompiler;

/// Wire prefix inside [`crate::protocol::ShaderWarmupRequest::shader`] carrying a JSON array of
/// [`WarmupBatchItem`]s over the existing `shader-warmup` RPC without changing the protocol struct.
const WARMUP_BATCH_PREFIX: &str = "\0shader-warmup-batch:";

#[derive(serde::Deserialize)]
struct WarmupBatchItem {
    #[serde(default)]
    all_variants: bool,
    #[serde(default)]
    shader: String,
    #[serde(default)]
    passes: Vec<usize>,
    #[serde(default)]
    keywords: Vec<String>,
}

struct WarmupVariantPlan {
    key: VariantKey,
    pruned_key: Option<VariantKey>,
    extra_aliases: Vec<VariantKey>,
    shader: String,
    source: Program,
    pass_state: crate::materials::RenderState,
    stencil_ref: u32,
}

/// Primary draw topology warmed up for a shader variant.
///
/// Rare topologies (`Lines`, `LineStrip`, `Points` on non-geometry shaders) remain lazy on-demand
/// to avoid multiplying every warmed variant across 4 topologies.
fn primary_warmup_topology(
    patch_control_points: u32,
    geometry_input: Option<unbound_shaders::stages::GeometryInput>,
) -> resources::Topology {
    if patch_control_points > 0 {
        return resources::Topology::Triangles;
    }
    match geometry_input {
        Some(unbound_shaders::stages::GeometryInput::Points) => resources::Topology::Points,
        Some(unbound_shaders::stages::GeometryInput::Lines) => resources::Topology::Lines,
        Some(unbound_shaders::stages::GeometryInput::Triangles) | None => {
            resources::Topology::Triangles
        }
    }
}

/// Canonicalize a single warmed variant's keyword list without duplicating instanced variants into
/// both non-instanced and replay modes.
fn warmup_variant_keywords(variant: &[String]) -> Vec<String> {
    let instancing = variant.iter().any(|k| k == super::INSTANCING_KEYWORD);
    let mut keywords: Vec<String> = variant
        .iter()
        .filter(|k| *k != super::INSTANCING_KEYWORD)
        .cloned()
        .collect();
    if instancing {
        keywords.push(super::INSTANCING_KEYWORD.into());
        if !keywords
            .iter()
            .any(|k| k == unbound_shaders::MESH_INSTANCE_REPLAY)
        {
            keywords.push(unbound_shaders::MESH_INSTANCE_REPLAY.into());
        }
    }
    keywords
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
        let items: Vec<WarmupBatchItem> =
            if let Some(payload) = request.shader.strip_prefix(WARMUP_BATCH_PREFIX) {
                serde_json::from_str(payload)
                    .map_err(|e| format!("invalid shader-warmup batch payload: {e}"))?
            } else {
                vec![WarmupBatchItem {
                    all_variants: request.all_variants,
                    shader: request.shader,
                    passes: request.passes,
                    keywords: request.keywords,
                }]
            };
        if items.is_empty() {
            return Ok("{}".into());
        }

        let target = match self.state.target.clone() {
            Some(target) => target,
            None => self.screen_target(self.targets.color_space),
        };
        let layout = self.shaders.pipelines.texture_layout.clone();
        let linear = self.targets.color_space == 1;
        // Normal non-mirrored draws (`mirrored = false`, `flip_winding = false`) pass `top_down`
        // as `winding_turned` into `draw_state`. Negative-scale mirrored draws remain lazy.
        let default_winding_turned = self.gpu.conventions.top_down(target.screen_like);

        // Resolve each unique shader once across the batch and collect all
        // `(resolved_idx, pass_index, keyword_sets)` entries so cold variants and their primary
        // PSO compile in parallel before the canonical install/validation loop below.
        let mut sources: Vec<ResolvedMaterial> = Vec::new();
        let mut single_source_cache: HashMap<String, usize> = HashMap::default();
        let mut expanded: Vec<(usize, usize, Vec<Vec<String>>)> = Vec::new();

        for item in items {
            let source_indices: Vec<usize> = if item.all_variants {
                let material = owned::Material {
                    shader: item.shader,
                    render_queue: -1,
                    ..Default::default()
                };
                let resolved_list = self.shaders.resolver.warmup_sources(&material)?;
                let start = sources.len();
                sources.extend(resolved_list);
                (start..sources.len()).collect()
            } else if let Some(&idx) = single_source_cache.get(&item.shader) {
                vec![idx]
            } else {
                let shader_name = item.shader;
                let material = owned::Material {
                    shader: shader_name.clone(),
                    render_queue: -1,
                    ..Default::default()
                };
                let resolved = self.shaders.resolver.resolve(&material);
                let idx = sources.len();
                sources.push(resolved);
                single_source_cache.insert(shader_name, idx);
                vec![idx]
            };

            for src_idx in source_indices {
                let passes: Vec<usize> = if item.all_variants {
                    (0..sources[src_idx].all.len()).collect()
                } else {
                    item.passes.clone()
                };
                for index in passes {
                    let pass = match sources[src_idx]
                        .all
                        .get(index)
                        .ok_or("warm-up pass is out of range")?
                    {
                        Ok(pass) => pass,
                        Err(why) => {
                            tracing::warn!(
                                "shader `{}` pass {index} cannot draw during warm-up: {why}",
                                sources[src_idx].shader
                            );
                            continue;
                        }
                    };
                    if pass.grab.is_some() {
                        continue;
                    }
                    let raw_variants: Vec<Vec<String>> = if item.all_variants {
                        self.shaders
                            .compiled
                            .warmup_variants(&pass.program, linear)?
                            .collect()
                    } else {
                        vec![item.keywords.clone()]
                    };
                    let mut kw_sets = Vec::with_capacity(raw_variants.len());
                    for variant in raw_variants {
                        kw_sets.push(warmup_variant_keywords(&variant));
                    }
                    expanded.push((src_idx, index, kw_sets));
                }
            }
        }

        self.parallel_prewarm_variants(
            &sources,
            &expanded,
            &target,
            &layout,
            linear,
            default_winding_turned,
        );

        let build_pso_on_worker =
            !self.gpu.is_gles && self.shaders.compiled.worker_gpu_create_allowed();
        let mut cold_psos: Vec<(u32, PipelineKey)> = Vec::new();
        let mut seen_cold_psos: HashSet<(u32, PipelineKey)> = HashSet::default();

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
                let topology = primary_warmup_topology(
                    self.shaders.compiled.patch_control_points(id),
                    self.shaders.compiled.geometry_input(id),
                );
                let (state, _) = self.draw_state(
                    if errored {
                        Default::default()
                    } else {
                        pass.state
                    },
                    pass.stencil_ref,
                    default_winding_turned,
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
                if !self.shaders.compiled.has_pipeline(id, &pk) && seen_cold_psos.insert((id, pk)) {
                    cold_psos.push((id, pk));
                }
            }
        }

        if build_pso_on_worker && cold_psos.len() >= 2 {
            self.parallel_prewarm_pipelines_batch(&cold_psos);
        }
        for (id, pk) in cold_psos {
            self.shaders.compiled.pipeline(&self.gpu.device, id, pk)?;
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
        default_winding_turned: bool,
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
        let render_states: Vec<crate::materials::RenderState> = plans
            .iter()
            .map(|p| {
                self.draw_state(p.pass_state, p.stencil_ref, default_winding_turned)
                    .0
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
                                settings.compiler().map_err(|e| format!("{e:#}"))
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
                            let patch_control_points = gpu
                                .native_stages
                                .as_ref()
                                .map_or(0, |s| s.patch_control_points);
                            let geometry_input = gpu
                                .program
                                .native_stages
                                .as_ref()
                                .and_then(|s| s.geometry_input);
                            let topology =
                                primary_warmup_topology(patch_control_points, geometry_input);
                            let raw_pk = PipelineKey {
                                state: render_states[idx],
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
                            if !gpu.pipelines.contains_key(&pk) {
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
        let mut gles_precompile_ids: Vec<u32> = Vec::new();
        for (idx, from_bundle, result) in outcomes {
            let plan = &plans[idx];
            if let Some(id) = self.shaders.compiled.install_precompiled_variant(
                plan.key.clone(),
                plan.pruned_key.clone(),
                plan.extra_aliases.clone(),
                from_bundle,
                &plan.shader,
                result,
            ) && self.gpu.is_gles
            {
                gles_precompile_ids.push(id);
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

    fn parallel_prewarm_pipelines_batch(&mut self, keys: &[(u32, PipelineKey)]) {
        let mut jobs: Vec<(u32, PipelineKey, PsoBuildInputs)> = Vec::with_capacity(keys.len());
        for &(program_id, pk) in keys {
            if let Some(inputs) = self.shaders.compiled.clone_pso_inputs(program_id) {
                jobs.push((program_id, pk, inputs));
            }
        }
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
                let Some((_, pk, inputs)) = jobs.get(idx) else {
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
                    *pk,
                    pipeline_cache,
                );
                out.push((idx, res));
            }
            out
        };

        let mut outcomes = Vec::with_capacity(jobs.len());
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
            let (program_id, pk, _) = &jobs[idx];
            self.shaders
                .compiled
                .install_precompiled_pipeline(*program_id, *pk, res);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn make_warmup_compiled(rgb: &str, keywords: Vec<String>) -> unbound_shaders::Compiled {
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
            keywords,
            fragment_without_depth: None,
            gles_pretranslated: None,
            native_fragment_outputs: 1,
            native_fragment_output_kinds: Vec::new(),
            native_stages: None,
        }
    }

    #[test]
    fn warmup_variant_keywords_avoids_instancing_duplication() {
        assert_eq!(warmup_variant_keywords(&[]), Vec::<String>::new());
        assert_eq!(
            warmup_variant_keywords(&["RED".into()]),
            vec!["RED".to_string()]
        );
        assert_eq!(
            warmup_variant_keywords(&["RED".into(), super::super::INSTANCING_KEYWORD.into()]),
            vec![
                "RED".to_string(),
                super::super::INSTANCING_KEYWORD.to_string(),
                unbound_shaders::MESH_INSTANCE_REPLAY.to_string(),
            ]
        );
    }

    #[test]
    fn primary_warmup_topology_picks_single_topology_per_stage() {
        assert_eq!(
            primary_warmup_topology(0, None),
            resources::Topology::Triangles
        );
        assert_eq!(
            primary_warmup_topology(0, Some(unbound_shaders::stages::GeometryInput::Points)),
            resources::Topology::Points
        );
        assert_eq!(
            primary_warmup_topology(0, Some(unbound_shaders::stages::GeometryInput::Lines)),
            resources::Topology::Lines
        );
        assert_eq!(
            primary_warmup_topology(3, Some(unbound_shaders::stages::GeometryInput::Points)),
            resources::Topology::Triangles
        );
    }

    #[test]
    fn shader_warmup_batch_compiles_one_primary_pipeline_per_variant_and_preserves_mirrored_control()
     {
        let Some((mut renderer, _guard)) = super::super::tests::test_renderer() else {
            return;
        };
        let src_a = "Shader \"Test/WarmupA\" { SubShader { Pass { Cull Back ZWrite Off ZTest Always HLSLPROGRAM\n// __UNBOUND_PRECOMPILED__:pk_wa\nENDHLSL } } }";
        let src_b = "Shader \"Test/WarmupB\" { SubShader { Pass { Cull Back ZWrite Off ZTest Always HLSLPROGRAM\n// __UNBOUND_PRECOMPILED__:pk_wb\nENDHLSL } } }";
        let bundle = unbound_shaders::bundle::PrecompiledShaderBundle {
            device: "vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Test/WarmupA".into(),
                    guid: None,
                    virtual_path: "precompiled/WarmupA.shader".into(),
                    stripped_shaderlab: src_a.into(),
                },
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Test/WarmupB".into(),
                    guid: None,
                    virtual_path: "precompiled/WarmupB.shader".into(),
                    stripped_shaderlab: src_b.into(),
                },
            ],
            variants: vec![
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/WarmupA".into(),
                    program_key: "pk_wa".into(),
                    keywords: Vec::new(),
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_warmup_compiled("0.85, 0.15, 0.15", Vec::new()),
                },
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/WarmupA".into(),
                    program_key: "pk_wa".into(),
                    keywords: vec!["GREEN_ON".into()],
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_warmup_compiled("0.15, 0.85, 0.15", vec!["GREEN_ON".into()]),
                },
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/WarmupA".into(),
                    program_key: "pk_wa".into(),
                    keywords: vec![
                        super::super::INSTANCING_KEYWORD.into(),
                        unbound_shaders::MESH_INSTANCE_REPLAY.into(),
                    ],
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_warmup_compiled(
                        "0.15, 0.15, 0.85",
                        vec![
                            super::super::INSTANCING_KEYWORD.into(),
                            unbound_shaders::MESH_INSTANCE_REPLAY.into(),
                        ],
                    ),
                },
                unbound_shaders::bundle::PrecompiledVariant {
                    shader_name: "Test/WarmupB".into(),
                    program_key: "pk_wb".into(),
                    keywords: Vec::new(),
                    linear: false,
                    uav_formats: Vec::new(),
                    compiled: make_warmup_compiled("0.85, 0.85, 0.15", Vec::new()),
                },
            ],
            compute_kernels: Vec::new(),
        };
        let precompiled =
            Arc::new(unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(bundle));
        let dir =
            std::env::temp_dir().join(format!("unbound-warmup-batch-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("WarmupA.shader"), src_a).expect("write WarmupA");
        std::fs::write(dir.join("WarmupB.shader"), src_b).expect("write WarmupB");
        renderer.shaders.resolver =
            Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir.clone()]));
        renderer.shaders.compiled = compiled::CompiledPrograms::new(None)
            .with_precompiled(precompiled.clone())
            .with_worker_gpu_create(!renderer.gpu.is_gles);

        // Create two RTs (RGBA8 for initial warmup + draws, RGBA16F for re-warm format control).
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
        renderer.apply(Upload::UploadTexture(
            102,
            owned::Texture {
                width: 16,
                height: 16,
                layers: 1,
                mip_count: 1,
                format: texture_format::RGBA_HALF,
                render_target: true,
                samples: 1,
                ..Default::default()
            },
        ));

        // Fullscreen CCW triangle (front-facing with Cull Back when non-mirrored).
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

        // Set current render target to RT 101 so warm-up targets RGBA8.
        let mut init_batch = CommandBatch::new();
        let empty_targets = init_batch.push_targets(&[]);
        init_batch.push(Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 0,
            fixed_game_view: false,
        });
        init_batch.push(Command::SetTarget {
            color: 101,
            depth: commands::NO_TEXTURE,
            mip: 0,
            slice: 0,
            extra: empty_targets,
        });
        init_batch.push(Command::EndFrame);
        renderer.execute(init_batch);

        // Send a single batched warmup covering 4 variants (including INSTANCING_ON) across 2 shaders.
        let batch_payload = format!(
            "{WARMUP_BATCH_PREFIX}{}",
            serde_json::json!([
                {"shader": "Test/WarmupA", "passes": [0], "keywords": [], "all_variants": false},
                {"shader": "Test/WarmupA", "passes": [0], "keywords": ["GREEN_ON"], "all_variants": false},
                {"shader": "Test/WarmupA", "passes": [0], "keywords": ["INSTANCING_ON"], "all_variants": false},
                {"shader": "Test/WarmupB", "passes": [0], "keywords": [], "all_variants": false},
            ])
        );
        renderer
            .shader_warmup(crate::protocol::ShaderWarmupRequest {
                shader: batch_payload.clone(),
                passes: Vec::new(),
                keywords: Vec::new(),
                all_variants: false,
                stats: false,
            })
            .expect("batched shader warmup must succeed");

        // Must compile strictly O(N) pipelines: 1 primary PSO per variant (NOT 8N-16N!).
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/WarmupA"),
            (3, 3),
            "WarmupA must compile exactly 3 programs and 3 primary pipelines (1 per variant)"
        );
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/WarmupB"),
            (1, 1),
            "WarmupB must compile exactly 1 program and 1 primary pipeline"
        );

        // Draw non-mirrored WarmupA[GREEN_ON] into RT 101 -> must hit warmed PSO (0 new PSOs!)
        // and render exact green pixels.
        renderer.apply(Upload::UpdateMaterial(
            20,
            owned::Material {
                shader: "Test/WarmupA".into(),
                render_queue: 2000,
                keywords: vec!["GREEN_ON".into()],
                ..owned::Material::default()
            },
        ));
        let draw_with_model = |renderer: &mut UnityRenderer, model: [f32; 16]| -> [u8; 4] {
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
                material: 20,
                main_texture: 0,
                model,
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

        let normal_px = draw_with_model(&mut renderer, IDENTITY);
        assert!(
            normal_px[1] >= 200 && normal_px[0] <= 50 && normal_px[2] <= 50,
            "warmed non-mirrored draw must render green, got {normal_px:?}"
        );
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/WarmupA"),
            (3, 3),
            "warmed non-mirrored draw must compile zero additional pipelines"
        );

        // Control: negative-scale mirrored draw creates its mirrored PSO lazily on demand!
        let mut mirrored_model = IDENTITY;
        mirrored_model[0] = -1.0;
        let _mirrored_px = draw_with_model(&mut renderer, mirrored_model);
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/WarmupA"),
            (3, 4),
            "negative-scale mirrored draw must lazily add 1 mirrored pipeline on demand"
        );

        // Re-warming the batch for a different target format (RGBA16F) compiles N cold PSOs
        // via parallel_prewarm_pipelines_batch.
        let mut hdr_batch = CommandBatch::new();
        let empty_targets = hdr_batch.push_targets(&[]);
        hdr_batch.push(Command::BeginFrame {
            screen_width: 16,
            screen_height: 16,
            color_space: 0,
            fixed_game_view: false,
        });
        hdr_batch.push(Command::SetTarget {
            color: 102,
            depth: commands::NO_TEXTURE,
            mip: 0,
            slice: 0,
            extra: empty_targets,
        });
        hdr_batch.push(Command::EndFrame);
        renderer.execute(hdr_batch);
        renderer
            .shader_warmup(crate::protocol::ShaderWarmupRequest {
                shader: batch_payload.clone(),
                passes: Vec::new(),
                keywords: Vec::new(),
                all_variants: false,
                stats: false,
            })
            .expect("second-format batched warmup must succeed");
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/WarmupA"),
            (3, 7),
            "re-warming WarmupA for RGBA16F must add exactly 3 new primary pipelines"
        );
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/WarmupB"),
            (1, 2),
            "re-warming WarmupB for RGBA16F must add exactly 1 new primary pipeline"
        );

        // Serial / GLES-safe path (`worker_gpu_create_allowed = false`): must compile exact O(N).
        renderer.shaders.compiled = compiled::CompiledPrograms::new(None)
            .with_precompiled(precompiled)
            .with_worker_gpu_create(false);
        renderer
            .shader_warmup(crate::protocol::ShaderWarmupRequest {
                shader: batch_payload,
                passes: Vec::new(),
                keywords: Vec::new(),
                all_variants: false,
                stats: false,
            })
            .expect("serial/GLES-safe batched warmup must succeed");
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/WarmupA"),
            (3, 3)
        );
        assert_eq!(
            renderer.shaders.compiled.prepared_counts("Test/WarmupB"),
            (1, 1)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
