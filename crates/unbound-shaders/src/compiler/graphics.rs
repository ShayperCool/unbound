use std::sync::Arc;

use super::glslang::uav_registers;
use super::preprocess::FRAMEBUFFER_FETCH_AVAILABLE;
use crate::{
    Compiled, Context, FETCH_MULTISAMPLED, GPU_INSTANCING_BATCH, MESH_INSTANCE_REPLAY, Program,
    Result, ShaderCompiler, bail, cache_key_hasher, fetch, fit, precache, stages, surface,
};

/// 128-bit BLAKE3 key for [`ShaderCompiler::memory`], avoiding `Program` / keyword / UAV vector
/// clones on every cache lookup.
fn graphics_memory_key(
    prog_hash: [u8; 16],
    selected: &[String],
    linear: bool,
    uav_formats: &[(u32, String)],
) -> [u8; 16] {
    let mut h = blake3::Hasher::new();
    h.update(&prog_hash);
    h.update(&[u8::from(linear)]);
    h.update(&(selected.len() as u64).to_le_bytes());
    for kw in selected {
        h.update(&(kw.len() as u64).to_le_bytes());
        h.update(kw.as_bytes());
    }
    h.update(&(uav_formats.len() as u64).to_le_bytes());
    for (reg, fmt) in uav_formats {
        h.update(&reg.to_le_bytes());
        h.update(&(fmt.len() as u64).to_le_bytes());
        h.update(fmt.as_bytes());
    }
    let mut out = [0u8; 16];
    out.copy_from_slice(&h.finalize().as_bytes()[..16]);
    out
}

/// Materializes a [`Compiled`] handle with `selected` stamped into `compiled.keywords`, reusing
/// the `Arc` directly when the keywords already match.
fn with_selected_keywords(compiled: Arc<Compiled>, selected: Vec<String>) -> Arc<Compiled> {
    if compiled.keywords == selected {
        compiled
    } else {
        let mut cloned = (*compiled).clone();
        cloned.keywords = selected;
        Arc::new(cloned)
    }
}

impl ShaderCompiler {
    /// The variant of `program` a material with `keywords` enabled draws with.
    pub fn compile(
        &mut self,
        program: &Program,
        keywords: &[String],
        linear: bool,
    ) -> Result<Arc<Compiled>> {
        self.compile_with_uav_formats(program, keywords, linear, &[])
    }

    /// Like [`Self::compile`], specializing fragment `RWTexture*` storage textures bound to UAV
    /// registers (`register(uN)`) to the actual bound texture formats.
    pub fn compile_with_uav_formats(
        &mut self,
        program: &Program,
        keywords: &[String],
        linear: bool,
        uav_texture_formats: &[(u32, String)],
    ) -> Result<Arc<Compiled>> {
        let prog_hash = program.content_hash();
        self.ensure_pragmas(program, prog_hash, linear)?;
        let (selected, fetch_multisampled) = {
            let pragmas = &self.pragmas[&(prog_hash, linear)];
            if let Some(what) = &pragmas.unsupported {
                bail!(
                    "{what} programs are not supported (Unbound compiles vertex/fragment programs)"
                );
            }
            if pragmas.vertex.is_none() {
                bail!("no #pragma vertex");
            }
            if pragmas.fragment.is_none() {
                bail!("no #pragma fragment");
            }
            let has_extra_stages =
                pragmas.hull.is_some() || pragmas.domain.is_some() || pragmas.geometry.is_some();
            if pragmas.hull.is_some() != pragmas.domain.is_some() {
                bail!("tessellation requires both #pragma hull and #pragma domain");
            }
            if has_extra_stages && self.settings.device == unbound_graphics::GraphicsDevice::Metal {
                bail!("geometry/tessellation stages are not supported on Metal");
            }
            let mut selected = pragmas.select(keywords);
            if keywords.iter().any(|k| k == MESH_INSTANCE_REPLAY) {
                selected.push(MESH_INSTANCE_REPLAY.into());
            }
            if keywords.iter().any(|k| k == GPU_INSTANCING_BATCH)
                && selected.iter().any(|k| k == "INSTANCING_ON")
            {
                selected.push(GPU_INSTANCING_BATCH.into());
            }
            let fetch_multisampled = keywords.iter().any(|k| k == FETCH_MULTISAMPLED);
            if fetch_multisampled {
                selected.push(FETCH_MULTISAMPLED.into());
            }
            (selected, fetch_multisampled)
        };
        let uav_already_sorted = uav_texture_formats.windows(2).all(|w| w[0] <= w[1]);
        let sorted_uav_owned;
        let uav_slice: &[(u32, String)] = if uav_already_sorted {
            uav_texture_formats
        } else {
            let mut v = uav_texture_formats.to_vec();
            v.sort();
            sorted_uav_owned = v;
            &sorted_uav_owned
        };
        let key = graphics_memory_key(prog_hash, &selected, linear, uav_slice);
        if let Some(c) = self.memory.get(&key) {
            return Ok(c.clone());
        }
        // Cache miss: clone the needed metadata once for disk-cache lookup or compilation.
        let pragmas = self.pragmas[&(prog_hash, linear)].clone();
        let vertex_entry = pragmas.vertex.clone().expect("checked above");
        let fragment_entry = pragmas.fragment.clone().expect("checked above");
        let hull_entry = pragmas.hull.clone();
        let domain_entry = pragmas.domain.clone();
        let geometry_entry = pragmas.geometry.clone();
        let has_extra_stages =
            hull_entry.is_some() || domain_entry.is_some() || geometry_entry.is_some();
        let uav_formats = uav_slice.to_vec();
        let variant = pragmas
            .requirements
            .variant(&selected, self.settings.device);
        if let Some(feature) = variant.missing {
            bail!(
                "the variant requires `{feature}`: the Unity Editor draws such a variant with the error shader"
            );
        }
        let cache_dir = self.cache_dir();
        let empty_pre_path = cache_dir.as_ref().map(|dir| {
            let pre_key = precache::graphics_key(
                &self.settings,
                program,
                &selected,
                linear,
                &[],
                &pragmas,
                &variant,
            );
            dir.join(format!("g-{pre_key}.json"))
        });
        let uav_pre_path = if uav_formats.is_empty() {
            None
        } else {
            cache_dir.as_ref().map(|dir| {
                let pre_key = precache::graphics_key(
                    &self.settings,
                    program,
                    &selected,
                    linear,
                    &uav_formats,
                    &pragmas,
                    &variant,
                );
                dir.join(format!("g-{pre_key}.json"))
            })
        };
        if let Some(dir) = &cache_dir {
            let hit = empty_pre_path
                .as_deref()
                .and_then(precache::read_json::<precache::CachedGraphicsIndex>)
                .filter(|idx| {
                    (uav_formats.is_empty() || !idx.has_rw_texture)
                        && self.cached_deps_valid(&program.file, &idx.deps)
                })
                .or_else(|| {
                    uav_pre_path
                        .as_deref()
                        .and_then(precache::read_json::<precache::CachedGraphicsIndex>)
                        .filter(|idx| self.cached_deps_valid(&program.file, &idx.deps))
                });
            if let Some(index) = hit
                && let Some(mut compiled) = precache::read_json::<Compiled>(
                    &dir.join(format!("{}.json", index.compiled_hash)),
                )
            {
                compiled.keywords = selected.clone();
                if compiled.framebuffer_fetch != 0
                    && self
                        .warned
                        .insert((program.file.clone(), FRAMEBUFFER_FETCH_AVAILABLE.into()))
                {
                    tracing::warn!(
                        "{}: the program reads its color targets (framebuffer fetch): Unbound copies \
                         them before each of its draws, so triangles of one draw that overlap read the \
                         color from before the draw (Metal's read what the earlier ones wrote)",
                        program.file.display()
                    );
                }
                let compiled = Arc::new(compiled);
                if !index.has_rw_texture && !uav_formats.is_empty() {
                    let ek = graphics_memory_key(prog_hash, &selected, linear, &[]);
                    self.memory.insert(ek, compiled.clone());
                }
                self.memory.insert(key, compiled.clone());
                return Ok(compiled);
            }
        }

        let mut deps = precache::DepRecorder::default();
        let generated;
        let program = match &pragmas.surface {
            Some(words) => {
                // The pass is generated for the variant's code, as Unity analyses each variant.
                let surface = surface::Surface::parse(words)?;
                let probe = surface.program(program, None);
                let defines = self.defines(
                    &probe,
                    &selected,
                    &pragmas.instancing_options,
                    &variant,
                    linear,
                    "SHADER_STAGE_FRAGMENT",
                );
                let text = self
                    .preprocess_with_dynamic_branch_tracked(
                        &probe,
                        &defines,
                        &pragmas.dynamic_branch_keywords,
                        Some(&mut deps),
                    )?
                    .text;
                let analysis = surface
                    .analyse(&text)
                    .with_context(|| format!("surface shader {}", program.file.display()))?;
                generated = surface.program(program, Some(&analysis));
                &generated
            }
            None => program,
        };
        let vertex_defines = self.defines(
            program,
            &selected,
            &pragmas.instancing_options,
            &variant,
            linear,
            "SHADER_STAGE_VERTEX",
        );
        let fragment_defines = self.defines(
            program,
            &selected,
            &pragmas.instancing_options,
            &variant,
            linear,
            "SHADER_STAGE_FRAGMENT",
        );
        let opengl_tex_macros = has_extra_stages && self.settings.opengl_shading_language;
        let (vertex, hull_pp, domain_pp, geometry_pp, fragment) = if !has_extra_stages {
            let (v_res, f_res) = rayon::join(
                || {
                    let mut d = precache::DepRecorder::default();
                    let r = self.preprocess_stage_tracked(
                        program,
                        &vertex_defines,
                        &pragmas.dynamic_branch_keywords,
                        opengl_tex_macros,
                        Some(&mut d),
                    );
                    (r, d)
                },
                || {
                    let mut d = precache::DepRecorder::default();
                    let r = self.preprocess_stage_tracked(
                        program,
                        &fragment_defines,
                        &pragmas.dynamic_branch_keywords,
                        opengl_tex_macros,
                        Some(&mut d),
                    );
                    (r, d)
                },
            );
            let vertex = v_res.0?;
            let fragment = f_res.0?;
            deps.merge(&v_res.1.into_deps());
            deps.merge(&f_res.1.into_deps());
            (vertex, None, None, None, fragment)
        } else {
            let vertex = self.preprocess_stage_tracked(
                program,
                &vertex_defines,
                &pragmas.dynamic_branch_keywords,
                opengl_tex_macros,
                Some(&mut deps),
            )?;
            let hull_pp = match hull_entry.as_deref() {
                Some(_) => {
                    let d = self.defines(
                        program,
                        &selected,
                        &pragmas.instancing_options,
                        &variant,
                        linear,
                        "SHADER_STAGE_HULL",
                    );
                    Some(self.preprocess_stage_tracked(
                        program,
                        &d,
                        &pragmas.dynamic_branch_keywords,
                        opengl_tex_macros,
                        Some(&mut deps),
                    )?)
                }
                None => None,
            };
            let domain_pp = match domain_entry.as_deref() {
                Some(_) => {
                    let d = self.defines(
                        program,
                        &selected,
                        &pragmas.instancing_options,
                        &variant,
                        linear,
                        "SHADER_STAGE_DOMAIN",
                    );
                    Some(self.preprocess_stage_tracked(
                        program,
                        &d,
                        &pragmas.dynamic_branch_keywords,
                        opengl_tex_macros,
                        Some(&mut deps),
                    )?)
                }
                None => None,
            };
            let geometry_pp = match geometry_entry.as_deref() {
                Some(_) => {
                    let d = self.defines(
                        program,
                        &selected,
                        &pragmas.instancing_options,
                        &variant,
                        linear,
                        "SHADER_STAGE_GEOMETRY",
                    );
                    Some(self.preprocess_stage_tracked(
                        program,
                        &d,
                        &pragmas.dynamic_branch_keywords,
                        opengl_tex_macros,
                        Some(&mut deps),
                    )?)
                }
                None => None,
            };
            let fragment = self.preprocess_stage_tracked(
                program,
                &fragment_defines,
                &pragmas.dynamic_branch_keywords,
                opengl_tex_macros,
                Some(&mut deps),
            )?;
            (vertex, hull_pp, domain_pp, geometry_pp, fragment)
        };
        let mut instanced_set = vertex.instanced_properties.clone();
        for pp in [&hull_pp, &domain_pp, &geometry_pp].into_iter().flatten() {
            instanced_set.extend(pp.instanced_properties.iter().cloned());
        }
        instanced_set.extend(fragment.instanced_properties.iter().cloned());
        let mut instanced_properties: Vec<_> = instanced_set.into_iter().collect();
        instanced_properties.sort();
        let mesh_instance_stride = vertex
            .instanced_buffer_sizes
            .values()
            .chain(
                [&hull_pp, &domain_pp, &geometry_pp]
                    .into_iter()
                    .flatten()
                    .flat_map(|pp| pp.instanced_buffer_sizes.values()),
            )
            .chain(fragment.instanced_buffer_sizes.values())
            .try_fold(0u32, |max, size| {
                size.map(|size| max.max(size.div_ceil(16) * 16))
            });
        let options: Vec<_> = vertex
            .pragmas
            .iter()
            .filter(|p| p.words.first().is_some_and(|w| w == "instancing_options"))
            .flat_map(|p| p.words.iter().skip(1))
            .collect();
        let mesh_instance_uniform_scaling =
            options.iter().any(|w| w.as_str() == "assumeuniformscaling");
        let mesh_instance_max_count = options.iter().find_map(|w| {
            w.strip_prefix("forcemaxcount:")
                .and_then(|n| n.parse::<u32>().ok())
        });
        // Only a device with framebuffer fetch takes an `inout` color target.
        let fetches = self
            .settings
            .platform_defines
            .iter()
            .any(|k| k == FRAMEBUFFER_FETCH_AVAILABLE);
        let vertex_source = vertex.text;
        let (fragment_source, framebuffer_fetch) = if fetches {
            fetch::rewrite(&fragment.text, &fragment_entry, fetch_multisampled)
                .with_context(|| program.file.display().to_string())?
        } else {
            (fragment.text, 0)
        };
        if framebuffer_fetch != 0
            && self
                .warned
                .insert((program.file.clone(), FRAMEBUFFER_FETCH_AVAILABLE.into()))
        {
            tracing::warn!(
                "{}: the program reads its color targets (framebuffer fetch): Unbound copies \
                 them before each of its draws, so triangles of one draw that overlap read the \
                 color from before the draw (Metal's read what the earlier ones wrote)",
                program.file.display()
            );
        }

        let has_rw_texture = fragment_source.contains("RWTexture")
            || vertex_source.contains("RWTexture")
            || hull_pp
                .as_ref()
                .is_some_and(|p| p.text.contains("RWTexture"))
            || domain_pp
                .as_ref()
                .is_some_and(|p| p.text.contains("RWTexture"))
            || geometry_pp
                .as_ref()
                .is_some_and(|p| p.text.contains("RWTexture"));
        let effective_uav_formats: Vec<(u32, String)> = if has_rw_texture {
            uav_formats.clone()
        } else {
            Vec::new()
        };
        let effective_key = if effective_uav_formats.len() != uav_formats.len() {
            let ek = graphics_memory_key(prog_hash, &selected, linear, &effective_uav_formats);
            if let Some(c) = self.memory.get(&ek) {
                let c = c.clone();
                self.memory.insert(key, c.clone());
                return Ok(c);
            }
            Some(ek)
        } else {
            None
        };

        let content_hash = {
            let mut h = cache_key_hasher();
            h.update(b"native-sampler-lod-bias-v2");
            // The device's clip space is fitted after compiling.
            h.update(self.settings.device.name().as_bytes());
            h.update(&[self.settings.opengl_shading_language as u8]);
            h.update(&framebuffer_fetch.to_le_bytes());
            for part in [
                vertex_source.as_str(),
                hull_pp.as_ref().map_or("", |p| p.text.as_str()),
                domain_pp.as_ref().map_or("", |p| p.text.as_str()),
                geometry_pp.as_ref().map_or("", |p| p.text.as_str()),
                fragment_source.as_str(),
                vertex_entry.as_str(),
                hull_entry.as_deref().unwrap_or(""),
                domain_entry.as_deref().unwrap_or(""),
                geometry_entry.as_deref().unwrap_or(""),
                fragment_entry.as_str(),
            ] {
                h.update(&(part.len() as u64).to_le_bytes());
                h.update(part.as_bytes());
            }
            // Note: `selected` keywords are intentionally omitted from the content hash because
            // preprocessing has already expanded every `#if`/`defined(...)` branch; `keywords` is
            // stamped onto the returned `Compiled` after cache lookup so unused keyword variants
            // share one glslang + naga compile.
            h.update(&(instanced_properties.len() as u64).to_le_bytes());
            for prop in &instanced_properties {
                h.update(&(prop.len() as u64).to_le_bytes());
                h.update(prop.as_bytes());
            }
            h.update(format!("{mesh_instance_stride:?}/{mesh_instance_uniform_scaling}/{mesh_instance_max_count:?}").as_bytes());
            h.update(&(effective_uav_formats.len() as u64).to_le_bytes());
            for (reg, fmt) in &effective_uav_formats {
                h.update(&reg.to_le_bytes());
                h.update(&(fmt.len() as u64).to_le_bytes());
                h.update(fmt.as_bytes());
            }
            h.finalize()
        };
        let content_hash_bytes = *content_hash.as_bytes();
        let hash = content_hash.to_hex().to_string();
        let index_path = if has_rw_texture && !uav_formats.is_empty() {
            uav_pre_path.as_deref()
        } else {
            empty_pre_path.as_deref()
        };
        let cached = cache_dir.as_ref().map(|d| d.join(format!("{hash}.json")));
        if let Some(shared_hit) = self.shared.get_graphics(&content_hash_bytes) {
            let compiled = with_selected_keywords(shared_hit, selected);
            if let Some(path) = &cached
                && let Some(pre) = index_path
            {
                let disk_ready = path.exists() || precache::write_json(path, compiled.as_ref());
                if disk_ready {
                    precache::write_json(
                        pre,
                        &precache::CachedGraphicsIndex {
                            deps: deps.into_deps(),
                            compiled_hash: hash,
                            has_rw_texture,
                        },
                    );
                }
            }
            if let Some(ek) = effective_key {
                self.memory.insert(ek, compiled.clone());
            }
            self.memory.insert(key, compiled.clone());
            return Ok(compiled);
        }
        if let Some(path) = &cached
            && let Ok(text) = std::fs::read_to_string(path)
            && let Ok(mut compiled) = serde_json::from_str::<Compiled>(&text)
        {
            compiled.keywords = selected;
            if let Some(pre) = index_path {
                precache::write_json(
                    pre,
                    &precache::CachedGraphicsIndex {
                        deps: deps.into_deps(),
                        compiled_hash: hash,
                        has_rw_texture,
                    },
                );
            }
            let compiled = Arc::new(compiled);
            self.shared
                .insert_graphics(content_hash_bytes, compiled.clone());
            if let Some(ek) = effective_key {
                self.memory.insert(ek, compiled.clone());
            }
            self.memory.insert(key, compiled.clone());
            return Ok(compiled);
        }

        let mut compiled = if has_extra_stages {
            let opengl_spv = self.settings.opengl_shading_language;
            // Neither OpenGL Core (bottom-up RT, gl_Position.y unflipped) nor Vulkan (wgpu's
            // negative-height viewport already maps WebGPU Y-up NDC to Vulkan's Y-down framebuffer,
            // matching `fit::ClipSpace::Renderer`) should invert clip-space Y.
            let vertex_spv = self.glslang_stage(
                &vertex_source,
                shaderc::ShaderKind::Vertex,
                &vertex_entry,
                &program.file,
                opengl_spv,
            )?;
            let hull_spv = match (hull_pp.as_ref(), hull_entry.as_deref()) {
                (Some(pp), Some(entry)) => Some((
                    self.glslang_stage(
                        &pp.text,
                        shaderc::ShaderKind::TessControl,
                        entry,
                        &program.file,
                        opengl_spv,
                    )?,
                    entry,
                    pp.text.as_str(),
                )),
                _ => None,
            };
            let domain_spv = match (domain_pp.as_ref(), domain_entry.as_deref()) {
                (Some(pp), Some(entry)) => Some((
                    self.glslang_stage(
                        &pp.text,
                        shaderc::ShaderKind::TessEvaluation,
                        entry,
                        &program.file,
                        opengl_spv,
                    )?,
                    entry,
                )),
                _ => None,
            };
            let geometry_spv = match (geometry_pp.as_ref(), geometry_entry.as_deref()) {
                (Some(pp), Some(entry)) => Some((
                    self.glslang_stage(
                        &pp.text,
                        shaderc::ShaderKind::Geometry,
                        entry,
                        &program.file,
                        opengl_spv,
                    )?,
                    entry,
                )),
                _ => None,
            };
            let fragment_spv = self.glslang_stage(
                &fragment_source,
                shaderc::ShaderKind::Fragment,
                &fragment_entry,
                &program.file,
                opengl_spv,
            )?;
            let mut all_uav_regs = uav_registers(&vertex_source);
            for pp in [&hull_pp, &domain_pp, &geometry_pp].into_iter().flatten() {
                all_uav_regs.extend(uav_registers(&pp.text));
            }
            all_uav_regs.extend(uav_registers(&fragment_source));
            self.shared.record_fit_run();
            stages::fit_stages(
                (vertex_spv.as_slice(), &vertex_entry),
                hull_spv.as_ref().map(|(w, e, s)| (w.as_slice(), *e, *s)),
                domain_spv.as_ref().map(|(w, e)| (w.as_slice(), *e)),
                geometry_spv.as_ref().map(|(w, e)| (w.as_slice(), *e)),
                (fragment_spv.as_slice(), &fragment_entry),
                &all_uav_regs,
                &effective_uav_formats,
                self.settings.device.named_samplers(),
                opengl_spv,
            )?
        } else {
            let (vertex_spv, fragment_spv) = rayon::join(
                || {
                    self.glslang(
                        &vertex_source,
                        shaderc::ShaderKind::Vertex,
                        &vertex_entry,
                        &program.file,
                    )
                },
                || {
                    self.glslang(
                        &fragment_source,
                        shaderc::ShaderKind::Fragment,
                        &fragment_entry,
                        &program.file,
                    )
                },
            );
            let vertex_spv = vertex_spv?;
            let fragment_spv = fragment_spv?;
            self.shared.record_fit_run();
            fit::fit(
                vertex_spv.as_slice(),
                fragment_spv.as_slice(),
                &uav_registers(&fragment_source),
                &effective_uav_formats,
                fit::ClipSpace::of(self.settings.device.conventions()),
                self.settings.device.named_samplers(),
                self.settings.opengl_shading_language,
            )?
        };
        compiled.keywords = selected;
        compiled.framebuffer_fetch = framebuffer_fetch;
        compiled.instanced_properties = instanced_properties;
        compiled.mesh_instance_stride = mesh_instance_stride;
        compiled.mesh_instance_uniform_scaling = mesh_instance_uniform_scaling;
        compiled.mesh_instance_max_count = mesh_instance_max_count;
        if let Some(path) = &cached
            && precache::write_json(path, &compiled)
            && let Some(pre) = index_path
        {
            precache::write_json(
                pre,
                &precache::CachedGraphicsIndex {
                    deps: deps.into_deps(),
                    compiled_hash: hash,
                    has_rw_texture,
                },
            );
        }
        let compiled = Arc::new(compiled);
        self.shared
            .insert_graphics(content_hash_bytes, compiled.clone());
        if let Some(ek) = effective_key {
            self.memory.insert(ek, compiled.clone());
        }
        self.memory.insert(key, compiled.clone());
        Ok(compiled)
    }
}
