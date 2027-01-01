//! Compile selected graphics passes and compute kernels and emit versioned bundles.

use super::{
    PrecompileSummary, PrecompileTarget,
    discovery::ShaderDependencies,
    variants::{PassCompileJob, SelectedCompute, SelectedPass},
};
use anyhow::{Context, Result};
use rayon::prelude::*;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use unbound_shaders::{
    Settings, ShaderCompiler, SharedShaderCache,
    bundle::{
        BUNDLE_FORMAT_VERSION, PrecompiledComputeKernel, PrecompiledShaderBundle,
        PrecompiledVariant,
    },
    compute::ComputeProgram,
};

/// Cache version for host-side mobile/standalone shader precompilation selection, compute kernels & UAV rules.
const PRECOMPILE_CACHE_VERSION: u32 = 45;

pub(super) fn hash_collected_shader_includes(
    hasher: &mut blake3::Hasher,
    files: &BTreeMap<String, PathBuf>,
) {
    hasher.update(b"includes\0");
    for (rel, path) in files {
        if let Ok(bytes) = fs::read(path) {
            hasher.update(rel.as_bytes());
            hasher.update(b"\0");
            hasher.update(blake3::hash(&bytes).as_bytes());
        }
    }
}

/// The same key and paths are used for cache lookup and atomic publication.
pub(super) struct BundleCache {
    key: String,
    dir: PathBuf,
    path: PathBuf,
}

impl BundleCache {
    pub(super) fn new(
        target: &PrecompileTarget,
        version: unbound_compat::UnityVersion,
        inputs: &ShaderDependencies,
        settings: &Settings,
    ) -> Self {
        let profile = &inputs.profile;
        let mut cache_hasher = blake3::Hasher::new();
        cache_hasher.update(&PRECOMPILE_CACHE_VERSION.to_le_bytes());
        cache_hasher.update(&BUNDLE_FORMAT_VERSION.to_le_bytes());
        cache_hasher.update(&unbound_shaders::FORMAT_VERSION.to_le_bytes());
        cache_hasher.update(unbound_shaders::COMPILER.as_bytes());
        cache_hasher.update(target.target_name.as_bytes());
        cache_hasher.update(target.device.pragma_renderer().as_bytes());
        cache_hasher.update(&[
            u8::from(profile.linear),
            u8::from(profile.has_urp),
            u8::from(inputs.has_postprocessing),
            u8::from(inputs.reachability_scoped),
        ]);
        profile.urp_profile.fold_into(&mut cache_hasher);
        cache_hasher.update(profile.active_pipeline.as_bytes());
        cache_hasher.update(version.to_string().as_bytes());
        for def in &settings.platform_defines {
            cache_hasher.update(def.as_bytes());
            cache_hasher.update(b"\0");
        }
        hash_collected_shader_includes(&mut cache_hasher, &inputs.include_files);
        cache_hasher.update(b"pkg_includes\0");
        for (name, root) in &settings.includes.packages {
            cache_hasher.update(name.as_bytes());
            cache_hasher.update(b"=");
            cache_hasher.update(root.to_string_lossy().as_bytes());
            cache_hasher.update(b"\0");
        }

        for shader in &inputs.shaders {
            cache_hasher.update(shader.name.as_bytes());
            cache_hasher.update(b"\0");
            if let Some(guid) = &shader.guid {
                cache_hasher.update(guid.as_bytes());
            }
            cache_hasher.update(b"\0");
            cache_hasher.update(shader.content_hash.as_bytes());
            for kws in &shader.material_sets {
                for k in kws {
                    cache_hasher.update(k.as_bytes());
                    cache_hasher.update(b",");
                }
                cache_hasher.update(b";");
            }
            if shader.material_instancing {
                cache_hasher.update(b"inst\0");
            }
        }

        cache_hasher.update(b"compute\0");
        for file in &inputs.compute_files {
            cache_hasher.update(file.rel_key.as_bytes());
            cache_hasher.update(b"\0");
            cache_hasher.update(blake3::hash(&file.bytes).as_bytes());
        }

        let key = cache_hasher.finalize().to_hex().to_string();
        let dir = unbound_project::cache_root().join("mobile-shader-bundles");
        let path = dir.join(format!("{key}.ushader"));
        Self { key, dir, path }
    }

    pub(super) fn restore(&self, output_path: &Path) -> Result<Option<PrecompileSummary>> {
        if self.path.is_file()
            && let Ok(bytes) = fs::read(&self.path)
            && let Ok(decoded) = PrecompiledShaderBundle::decode(&bytes)
        {
            if let Some(parent) = output_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(output_path, &bytes)
                .with_context(|| format!("writing cached {}", output_path.display()))?;
            return Ok(Some(PrecompileSummary {
                shader_count: decoded.shaders.len(),
                variant_count: decoded.variants.len(),
                compute_kernel_count: decoded.compute_kernels.len(),
                bundle_bytes: bytes.len(),
                from_cache: true,
            }));
        }
        Ok(None)
    }

    pub(super) fn emit(
        &self,
        target: &PrecompileTarget,
        mut bundle: PrecompiledShaderBundle,
        output_path: &Path,
    ) -> Result<PrecompileSummary> {
        if target.target_name.eq_ignore_ascii_case("Android") {
            bundle.populate_gles_pretranslated();
        }

        let encoded = if target.target_name.eq_ignore_ascii_case("Standalone") {
            bundle.encode_compact()?
        } else {
            bundle.encode()?
        };
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(output_path, &encoded)
            .with_context(|| format!("writing {}", output_path.display()))?;

        // Save to host bundle cache atomically via unique per-thread temp file + rename.
        if fs::create_dir_all(&self.dir).is_ok() {
            static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = self
                .dir
                .join(format!("{}.tmp.{}.{seq}", self.key, std::process::id()));
            if fs::write(&tmp, &encoded)
                .and_then(|()| fs::rename(&tmp, &self.path))
                .is_err()
            {
                let _ = fs::remove_file(&tmp);
            }
        }

        Ok(PrecompileSummary {
            shader_count: bundle.shaders.len(),
            variant_count: bundle.variants.len(),
            compute_kernel_count: bundle.compute_kernels.len(),
            bundle_bytes: encoded.len(),
            from_cache: false,
        })
    }
}

pub(super) fn compile_single_job_variant(
    compiler: &mut ShaderCompiler,
    job: &PassCompileJob,
    selected: Vec<String>,
    is_project_shader: bool,
) -> std::result::Result<Vec<PrecompiledVariant>, (Vec<String>, String)> {
    match compiler.compile(&job.program, &selected, job.linear) {
        Ok(compiled) => {
            let mut out = Vec::with_capacity(2);
            let declared_uavs: Vec<(u32, String)> = compiled
                .storage_textures
                .iter()
                .map(|st| (st.register, st.format.clone()))
                .collect();
            out.push(PrecompiledVariant {
                shader_name: job.shader_name.clone(),
                program_key: job.program_key.clone(),
                keywords: selected.clone(),
                linear: job.linear,
                uav_formats: declared_uavs.clone(),
                compiled: (*compiled).clone(),
            });
            // If the pass declares storage textures (UAVs) defaulting to `Rgba8Unorm`, also
            // precompile an HDR `Rgba16Float` UAV specialization (`PrecompiledShaderIndex` aliases
            // the default variant under `uav_formats: []` in memory without duplicating serialized
            // bytes).
            if !declared_uavs.is_empty() && declared_uavs.iter().any(|(_, f)| f == "Rgba8Unorm") {
                let hdr_uavs: Vec<(u32, String)> = declared_uavs
                    .iter()
                    .map(|(reg, f)| {
                        (
                            *reg,
                            if f == "Rgba8Unorm" {
                                "Rgba16Float".to_string()
                            } else {
                                f.clone()
                            },
                        )
                    })
                    .collect();
                if let Ok(hdr_compiled) = compiler.compile_with_uav_formats(
                    &job.program,
                    &selected,
                    job.linear,
                    &hdr_uavs,
                ) {
                    out.push(PrecompiledVariant {
                        shader_name: job.shader_name.clone(),
                        program_key: job.program_key.clone(),
                        keywords: selected,
                        linear: job.linear,
                        uav_formats: hdr_uavs,
                        compiled: (*hdr_compiled).clone(),
                    });
                }
            }
            Ok(out)
        }
        Err(err) => {
            if is_project_shader && selected.is_empty() {
                tracing::warn!(
                    "precompile: failed compiling project shader `{}` ({}) base variant (linear={}): {err:#}",
                    job.shader_name,
                    job.program.file.display(),
                    job.linear
                );
            } else {
                tracing::debug!(
                    "precompile skip `{}` (keywords={:?}, linear={}): {err:#}",
                    job.shader_name,
                    selected,
                    job.linear
                );
            }
            Err((selected, format!("{err:#}")))
        }
    }
}

pub(super) fn compile_passes(
    passes: &[SelectedPass<'_>],
    settings: &Settings,
    shared_cache: &SharedShaderCache,
) -> Vec<PrecompiledVariant> {
    if passes.is_empty() {
        return Vec::new();
    }
    // Flatten all `(job_idx, selected)` variants across passes so large multi-variant
    // shaders (e.g. Standard, URP/Lit) saturate all CPU cores instead of straggling on one core,
    // while keeping deterministic `(job_idx, selected_idx)` ordering via Rayon indexed `collect`.
    let total_variants: usize = passes.iter().map(|p| p.keyword_sets.len()).sum();
    let mut flat_tasks = Vec::with_capacity(total_variants);
    for (job_idx, pass) in passes.iter().enumerate() {
        for selected in &pass.keyword_sets {
            flat_tasks.push((job_idx, selected));
        }
    }

    let results: Vec<Option<std::result::Result<Vec<PrecompiledVariant>, (Vec<String>, String)>>> =
        flat_tasks
            .par_iter()
            .map_init(
                || ShaderCompiler::with_shared_cache(settings.clone(), shared_cache.clone()).ok(),
                |compiler_opt, (job_idx, selected)| {
                    let compiler = compiler_opt.as_mut()?;
                    Some(compile_single_job_variant(
                        compiler,
                        passes[*job_idx].job,
                        (*selected).clone(),
                        passes[*job_idx].is_project_shader,
                    ))
                },
            )
            .collect();

    let mut out = Vec::with_capacity(total_variants);
    let mut succeeded_counts = vec![0usize; passes.len()];
    let mut first_errors: Vec<Option<(Vec<String>, String)>> = vec![None; passes.len()];
    for ((job_idx, _), res) in flat_tasks.iter().zip(results) {
        match res {
            Some(Ok(variants)) => {
                succeeded_counts[*job_idx] += variants.len();
                out.extend(variants);
            }
            Some(Err(err_info)) => {
                if passes[*job_idx].is_project_shader && first_errors[*job_idx].is_none() {
                    first_errors[*job_idx] = Some(err_info);
                }
            }
            None => {}
        }
    }
    for (job_idx, pass) in passes.iter().enumerate() {
        let job = pass.job;
        let attempted = pass.keyword_sets.len();
        if pass.is_project_shader
            && succeeded_counts[job_idx] == 0
            && attempted > 0
            && let Some((sample_keywords, sample_err)) = first_errors[job_idx].take()
        {
            tracing::warn!(
                "precompile: project shader `{}` ({}) produced 0 compiled variants ({attempted} attempted, linear={}, sample keywords={sample_keywords:?}): {sample_err}",
                job.shader_name,
                job.program.file.display(),
                job.linear
            );
        }
    }
    out
}

pub(super) fn compile_single_compute_kernel(
    compiler: &mut ShaderCompiler,
    rel_key: &str,
    program: &ComputeProgram,
    kernel_name: &str,
    keywords: &[String],
) -> Option<PrecompiledComputeKernel> {
    match compiler.compile_kernel(program, kernel_name, keywords, &[]) {
        Ok(compiled) => Some(PrecompiledComputeKernel {
            file: rel_key.to_string(),
            kernel: kernel_name.to_string(),
            keywords: compiled.keywords.clone(),
            compiled: (*compiled).clone(),
        }),
        Err(err) => {
            tracing::warn!(
                "precompile compute `{rel_key}`::{kernel_name} (keywords={keywords:?}) failed: {err:#}"
            );
            None
        }
    }
}

pub(super) fn compile_compute(
    prepared: &[SelectedCompute<'_>],
    settings: &Settings,
    shared_cache: &SharedShaderCache,
) -> Vec<PrecompiledComputeKernel> {
    // Preserve file, kernel and keyword order while distributing multi-kernel files.
    let mut flat_tasks = Vec::new();
    for file in prepared {
        for kernel in &file.kernels {
            for keywords in &file.keyword_sets {
                flat_tasks.push((file, kernel, keywords));
            }
        }
    }

    flat_tasks
        .par_iter()
        .map_init(
            || ShaderCompiler::with_shared_cache(settings.clone(), shared_cache.clone()).ok(),
            |compiler, &(file, kernel, keywords)| {
                compile_single_compute_kernel(
                    compiler.as_mut()?,
                    file.rel_key,
                    &file.program,
                    kernel,
                    keywords,
                )
            },
        )
        .flatten()
        .collect()
}
