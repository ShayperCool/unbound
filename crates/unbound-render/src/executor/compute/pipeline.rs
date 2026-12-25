use super::emulate_unsupported_rw_storage_textures;
use super::formats::{
    specialize_precompiled_kernel_formats, storage_read_sample_type, view_dimension,
    wgpu_storage_format,
};
use super::types::{CONSTANT_OFFSET_SUFFIX, COUNTER_SUFFIX, KernelGpu, KernelKey, KernelLookup};
use super::wgsl::analyze_non_filtering_bindings;
use crate::executor::UnityRenderer;
use crate::protocol::{PropName, owned::PropertyValue};
use rustc_hash::FxHashMap;
use std::sync::Arc;
#[cfg(feature = "runtime-shader-compile")]
use unbound_shaders::compute::ComputeProgram;
use unbound_shaders::compute::{CompiledKernel, ResourceKind};

impl UnityRenderer {
    /// A kernel's thread group size.
    pub fn kernel_threads(
        &mut self,
        file: &str,
        kernel: &str,
        keywords: &[String],
    ) -> Result<[u32; 3], String> {
        let interned: Vec<crate::protocol::PropName> = keywords
            .iter()
            .map(|k| crate::protocol::PropName::intern(k))
            .collect();
        Ok(self
            .kernel(file, kernel, &interned, &[], &[])?
            .kernel
            .workgroup_size)
    }

    pub(super) fn kernel(
        &mut self,
        file: &str,
        kernel: &str,
        keywords: &[crate::protocol::PropName],
        formats: &[(usize, &'static str)],
        properties: &[(crate::protocol::PropName, PropertyValue)],
    ) -> Result<Arc<KernelGpu>, String> {
        let lookup = KernelLookup {
            file,
            kernel,
            keywords,
            formats,
            properties,
        };
        if let Some(found) = self.shaders.kernels.get(&lookup) {
            return found.clone();
        }
        let owned_keywords: Vec<String> = keywords.iter().map(|k| k.as_str().to_string()).collect();
        let key = KernelKey {
            file: file.into(),
            kernel: kernel.into(),
            keywords: owned_keywords,
            formats: formats
                .iter()
                .map(|(index, format)| {
                    (properties[*index].0.as_str().to_string(), (*format).into())
                })
                .collect(),
        };
        let built = self.build_kernel(file, kernel, &key.keywords, &key.formats);
        if let Err(e) = &built {
            tracing::error!("compute kernel `{kernel}` of {file} cannot run: {e}");
        }
        self.shaders.kernels.insert(key, built.clone());
        built
    }

    fn build_kernel(
        &mut self,
        file: &str,
        kernel: &str,
        keywords: &[String],
        formats: &[(String, String)],
    ) -> Result<Arc<KernelGpu>, String> {
        let compiled = if let Some(bundle) = self.shaders.compiled.precompiled()
            && let Some(hit) = lookup_precompiled_compute_kernel(bundle, file, kernel, keywords)
        {
            specialize_precompiled_kernel_formats(hit, formats)
        } else {
            #[cfg(feature = "runtime-shader-compile")]
            {
                let source =
                    std::fs::read_to_string(file).map_err(|e| format!("reading {file}: {e}"))?;
                let program = ComputeProgram {
                    file: file.into(),
                    source,
                };
                let compiler = self
                    .shaders
                    .compiled
                    .compiler()
                    .ok_or("shaders cannot be compiled on this machine")?;
                compiler
                    .compile_kernel(&program, kernel, keywords, formats)
                    .map_err(|e| format!("{e:#}"))?
            }
            #[cfg(not(feature = "runtime-shader-compile"))]
            {
                let _ = formats;
                return Err(format!(
                    "precompiled compute kernel `{file}`::{kernel} not found in bundle"
                ));
            }
        };
        build_kernel_gpu(
            &self.gpu.device,
            self.gpu.storage_caps,
            self.gpu.pipeline_cache.as_deref(),
            file,
            kernel,
            compiled,
        )
    }
}

/// Builds a [`KernelGpu`] (bind group layout, shader module, compute pipeline, and interned
/// resource names) from a compiled compute kernel. Shared by synchronous dispatch execution and
/// parallel batch pre-compilation.
pub(in crate::executor) fn build_kernel_gpu(
    device: &wgpu::Device,
    storage_caps: crate::resources::StorageTextureCaps,
    pipeline_cache: Option<&crate::vulkan_pipeline_cache::VulkanPipelineCache>,
    file: &str,
    kernel: &str,
    compiled: Arc<CompiledKernel>,
) -> Result<Arc<KernelGpu>, String> {
    let (compiled, emulated_rw) =
        emulate_unsupported_rw_storage_textures(kernel, compiled, storage_caps)?;
    let (filterable_textures, non_filtering_samplers) = analyze_non_filtering_bindings(&compiled);
    let mut entries: Vec<wgpu::BindGroupLayoutEntry> = Vec::new();
    let entry = |binding: u32, ty: wgpu::BindingType| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty,
        count: None,
    };
    let mut sampled_textures = 0u32;
    let mut storage_textures = 0u32;
    for block in &compiled.blocks {
        entries.push(entry(
            block.binding,
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        ));
    }
    for (resource_index, r) in compiled.resources.iter().enumerate() {
        let ty = match &r.kind {
            ResourceKind::Buffer { read_only } => wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage {
                    read_only: *read_only,
                },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            ResourceKind::Texture {
                dim,
                sample,
                multisampled,
            } => {
                sampled_textures += 1;
                wgpu::BindingType::Texture {
                    sample_type: match sample.as_str() {
                        "sint" => wgpu::TextureSampleType::Sint,
                        "uint" => wgpu::TextureSampleType::Uint,
                        "depth" => wgpu::TextureSampleType::Depth,
                        _ => wgpu::TextureSampleType::Float {
                            filterable: filterable_textures[resource_index],
                        },
                    },
                    view_dimension: view_dimension(*dim),
                    multisampled: *multisampled,
                }
            }
            ResourceKind::StorageTexture {
                dim,
                format,
                write_only,
            } => {
                storage_textures += 1;
                wgpu::BindingType::StorageTexture {
                    access: if *write_only {
                        wgpu::StorageTextureAccess::WriteOnly
                    } else {
                        wgpu::StorageTextureAccess::ReadWrite
                    },
                    format: wgpu_storage_format(format),
                    view_dimension: view_dimension(*dim),
                }
            }
            ResourceKind::Sampler {
                comparison,
                unfiltered,
                ..
            } => wgpu::BindingType::Sampler(if *comparison {
                wgpu::SamplerBindingType::Comparison
            } else if *unfiltered || non_filtering_samplers[resource_index] {
                wgpu::SamplerBindingType::NonFiltering
            } else {
                wgpu::SamplerBindingType::Filtering
            }),
        };
        entries.push(entry(r.binding, ty));
    }
    for em in &emulated_rw {
        let Some((sample_type, _)) = storage_read_sample_type(em.format) else {
            return Err(format!(
                "compute kernel `{kernel}` of {file}: emulated read_write format {:?} has no sampled read type",
                em.format,
            ));
        };
        sampled_textures += 1;
        entries.push(entry(
            em.read_binding,
            wgpu::BindingType::Texture {
                sample_type,
                view_dimension: view_dimension(em.dim),
                multisampled: false,
            },
        ));
    }
    let limits = device.limits();
    if entries.len() as u32 > limits.max_bindings_per_bind_group {
        return Err(format!(
            "compute kernel `{kernel}` of {file}: {} bindings exceed device limit {}",
            entries.len(),
            limits.max_bindings_per_bind_group,
        ));
    }
    if sampled_textures > limits.max_sampled_textures_per_shader_stage {
        return Err(format!(
            "compute kernel `{kernel}` of {file}: {sampled_textures} sampled textures exceed device limit {}",
            limits.max_sampled_textures_per_shader_stage,
        ));
    }
    if storage_textures > limits.max_storage_textures_per_shader_stage {
        return Err(format!(
            "compute kernel `{kernel}` of {file}: {storage_textures} storage textures exceed device limit {}",
            limits.max_storage_textures_per_shader_stage,
        ));
    }
    entries.sort_by_key(|e| e.binding);
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("unbound kernel"),
        entries: &entries,
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("unbound kernel"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let _pso_scope = crate::stage_profile::scope_pso();
    // SAFETY: Compute kernels are compiled from trusted project HLSL sources by
    // `unbound-shaders` using `compiled::shader_runtime_checks()`.
    let module = unsafe {
        device.create_shader_module_trusted(
            wgpu::ShaderModuleDescriptor {
                label: Some(kernel),
                source: wgpu::ShaderSource::Wgsl(compiled.wgsl.clone().into()),
            },
            crate::compiled::shader_runtime_checks(),
        )
    };
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(kernel),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some(&compiled.entry),
        compilation_options: Default::default(),
        cache: pipeline_cache
            .map(crate::vulkan_pipeline_cache::VulkanPipelineCache::wgpu_cache_for_create),
    });
    drop(_pso_scope);
    if !emulated_rw.is_empty() {
        tracing::info!(
            "compute kernel `{kernel}` of {file}: emulating {} read_write storage texture binding(s) via write-only + read snapshot copy",
            emulated_rw.len(),
        );
    }
    tracing::info!(
        "compute kernel `{kernel}` of {file}: compiled ({})",
        if compiled.keywords.is_empty() {
            "no keywords".to_string()
        } else {
            compiled.keywords.join(" ")
        }
    );
    let sampler_defaults = compiled
        .resources
        .iter()
        .map(|resource| match &resource.kind {
            ResourceKind::Sampler { comparison, .. } => {
                let key = match unbound_shaders::InlineSampler::parse(&resource.name) {
                    Ok(Some(state)) => crate::executor::SamplerKey::inline(state),
                    Ok(None) => crate::executor::SamplerKey::LINEAR_CLAMP,
                    Err(wrong) => {
                        tracing::error!(
                            "compute kernel `{kernel}` of {file}: {wrong}; the sampler is bilinear and clamped unless a texture's state replaces it"
                        );
                        crate::executor::SamplerKey::LINEAR_CLAMP
                    }
                };
                Some(crate::executor::SamplerKey {
                    compare: if *comparison { 4 } else { 0 },
                    ..key
                })
            }
            _ => None,
        })
        .collect();
    let block_names: Vec<PropName> = compiled
        .blocks
        .iter()
        .map(|b| PropName::intern(&b.name))
        .collect();
    let block_uniform_names: Vec<Vec<PropName>> = compiled
        .blocks
        .iter()
        .map(|b| {
            b.uniforms
                .iter()
                .map(|u| PropName::intern(&u.name))
                .collect()
        })
        .collect();
    let constant_names: Vec<(PropName, PropName)> = compiled
        .blocks
        .iter()
        .map(|block| {
            (
                PropName::intern(&format!("{}{}", block.name, CONSTANT_OFFSET_SUFFIX)),
                PropName::intern(&format!("{}@size", block.name)),
            )
        })
        .collect();
    let resource_names: Vec<PropName> = compiled
        .resources
        .iter()
        .map(|r| PropName::intern(&r.name))
        .collect();
    let counter_owner_names: Vec<Option<PropName>> = compiled
        .resources
        .iter()
        .map(|r| r.name.strip_suffix(COUNTER_SUFFIX).map(PropName::intern))
        .collect();
    let sampler_texture_names: Vec<Option<(PropName, PropName)>> = compiled
        .resources
        .iter()
        .map(|resource| match &resource.kind {
            ResourceKind::Sampler {
                texture: Some(name),
                ..
            } => Some((
                PropName::intern(name),
                PropName::intern(&format!("_{name}")),
            )),
            _ => None,
        })
        .collect();
    Ok(Arc::new(KernelGpu {
        emulated_rw,
        filterable_textures,
        non_filtering_samplers,
        sampler_defaults,
        block_names,
        block_uniform_names,
        constant_names,
        resource_names,
        counter_owner_names,
        sampler_texture_names,
        kernel: compiled,
        layout,
        pipeline,
    }))
}

/// Extracts normalized bundle-relative compute shader lookup keys from an on-device path
/// (such as a randomized iOS Simulator/device container path
/// `<container>/<App>.app/Data/unbound/raw/<hash>.bin`), in lookup priority order.
pub(crate) fn precompiled_compute_bundle_keys(file: &str) -> Vec<String> {
    let slash = file.replace('\\', "/");
    let lower = slash.to_ascii_lowercase();
    let mut keys = Vec::new();
    let mut push = |candidate: String| {
        let c = candidate.trim_start_matches('/').to_string();
        if !c.is_empty() && !keys.iter().any(|k| k == &c) {
            keys.push(c);
        }
    };

    if let Some(idx) = lower.rfind("/data/unbound/") {
        let after_data = &lower[idx + "/data/".len()..];
        let after_unbound = &lower[idx + "/data/unbound/".len()..];
        push(after_unbound.to_string());
        push(after_data.to_string());
        push(lower[idx + 1..].to_string());
    } else if let Some(idx) = lower.rfind("/unbound/") {
        let after_unbound = &lower[idx + "/unbound/".len()..];
        push(after_unbound.to_string());
        push(lower[idx + 1..].to_string());
    }
    if let Some(idx) = lower.rfind("/raw/") {
        push(lower[idx + 1..].to_string());
    }
    keys
}

struct CachedResourcesJsonMap {
    path: std::path::PathBuf,
    len: u64,
    modified: Option<std::time::SystemTime>,
    by_raw_path: FxHashMap<String, String>,
}

fn resolve_packed_raw_compute_unity_path(file: &str) -> Option<String> {
    let slash = file.replace('\\', "/");
    let lower = slash.to_ascii_lowercase();
    let marker = "/unbound/raw/";
    let idx = lower.rfind(marker)?;
    let unbound_dir = std::path::Path::new(&slash[..idx + "/unbound".len()]);
    let raw_rel = &lower[idx + "/unbound/".len()..];
    let res_path = unbound_dir.join("resources.json");
    let meta = std::fs::metadata(&res_path).ok()?;
    let len = meta.len();
    let modified = meta.modified().ok();

    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<CachedResourcesJsonMap>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.as_ref()
            && cached.path == res_path
            && cached.len == len
            && cached.modified == modified
        {
            return cached.by_raw_path.get(raw_rel).cloned();
        }
    }

    let text = std::fs::read_to_string(&res_path).ok()?;
    let root: serde_json::Value = serde_json::from_str(&text).ok()?;
    let mut by_raw_path = FxHashMap::default();
    if let Some(assets) = root.get("assets").and_then(serde_json::Value::as_object) {
        for entry in assets.values() {
            if let (Some(raw_p), Some(unity_p)) = (
                entry.get("raw_path").and_then(serde_json::Value::as_str),
                entry.get("path").and_then(serde_json::Value::as_str),
            ) && !raw_p.is_empty()
                && !unity_p.is_empty()
            {
                by_raw_path.insert(
                    raw_p.replace('\\', "/").to_ascii_lowercase(),
                    unity_p.to_string(),
                );
            }
        }
    }
    let found = by_raw_path.get(raw_rel).cloned();
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(CachedResourcesJsonMap {
        path: res_path,
        len,
        modified,
        by_raw_path,
    });
    found
}

/// Looks up a precompiled compute kernel in `bundle`, normalizing randomized iOS/mobile
/// app-container paths (`<container>/Data/unbound/raw/<hash>.bin`) to bundle-relative keys
/// and resolving packed raw compute hashes via sibling `resources.json` when present.
pub(crate) fn lookup_precompiled_compute_kernel(
    bundle: &unbound_shaders::bundle::PrecompiledShaderIndex,
    file: &str,
    kernel: &str,
    keywords: &[String],
) -> Option<Arc<CompiledKernel>> {
    if let Some(hit) = bundle.lookup_compute(file, kernel, keywords) {
        return Some(hit);
    }
    for candidate in precompiled_compute_bundle_keys(file) {
        if let Some(hit) = bundle.lookup_compute(&candidate, kernel, keywords) {
            return Some(hit);
        }
    }
    if let Some(unity_path) = resolve_packed_raw_compute_unity_path(file)
        && let Some(hit) = bundle.lookup_compute(&unity_path, kernel, keywords)
    {
        return Some(hit);
    }
    None
}
