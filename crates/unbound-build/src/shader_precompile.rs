//! Host-side shader precompilation for standalone mobile builds (Android & iOS).
//!
//! Compiles built-in engine shaders, render-pipeline shaders, project `.shader` files, generated
//! ShaderGraph shaders, and material keyword variants on the build host via `unbound-shaders`,
//! packing the resulting WGSL modules, reflection metadata, and stripped ShaderLab descriptions
//! into a versioned LZ4-compressed `shaders.ushader` bundle.

mod compile;
mod discovery;
mod profile;
#[cfg(test)]
mod tests;
mod variants;

use anyhow::Result;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use unbound_graphics::GraphicsDevice;
use unbound_project::Project;
use unbound_shaders::{
    Settings, SharedShaderCache,
    bundle::{PrecompiledComputeKernel, PrecompiledShaderBundle, PrecompiledVariant},
};

pub use discovery::detect_active_pipeline_for_project;
pub(crate) use discovery::{
    declared_shadergraph_name_from_text, project_uses_linear_color_space,
    resolve_platform_default_quality_index,
};

/// Target platform options for host shader precompilation.
#[derive(Debug, Clone)]
pub struct PrecompileTarget {
    /// Unity build target name (`"ios"` or `"android"`).
    pub target_name: &'static str,
    /// Graphics backend the compiled WGSL targets (`Metal` on iOS, `Vulkan` on Android).
    pub device: GraphicsDevice,
    /// Optional explicit list of `.shader` / `.shadergraph` paths discovered for this build.
    pub extra_shader_files: Vec<PathBuf>,
    /// Optional reachable project/package asset files computed by asset discovery (enabled build
    /// scenes, `Resources/`, `StreamingAssets/`, `ProjectSettings/`, transitive refs). When `Some`,
    /// shader and material selection is restricted to reachable assets plus `GraphicsSettings`
    /// (`m_AlwaysIncludedShaders` / `m_PreloadedShaders`), Addressables groups/catalogs,
    /// `Resources/` shaders, static `Shader.Find` literals, and active-pipeline essentials. When
    /// `None`, falls back to unfiltered scanning of all project shaders and materials.
    pub reachable_files: Option<BTreeSet<PathBuf>>,
}

/// Summary metrics returned by [`precompile_project_shaders`].
#[derive(Debug, Clone, Default)]
pub struct PrecompileSummary {
    pub shader_count: usize,
    pub variant_count: usize,
    pub compute_kernel_count: usize,
    pub bundle_bytes: usize,
    pub from_cache: bool,
}

/// Precompiles project, package, and built-in Unity shaders into `output_path` (`shaders.ushader`).
pub fn precompile_project_shaders(
    project: &Project,
    target: &PrecompileTarget,
    output_path: &Path,
) -> Result<PrecompileSummary> {
    let inputs = discovery::discover(project, target);
    let settings = build_mobile_shader_settings(project, target, Some(inputs.cg_includes.clone()));
    let cache = compile::BundleCache::new(target, project.version, &inputs, &settings);
    if let Some(summary) = cache.restore(output_path)? {
        return Ok(summary);
    }

    // Only resolve pragmas on a cache miss. Both stages share the same compiler caches.
    let (packed_entries, jobs) = variants::build_compile_jobs(&inputs.shaders, &inputs.profile);
    let shared_cache = SharedShaderCache::new();
    let compiled_variants = compile_jobs_parallel(
        &jobs,
        &settings,
        &shared_cache,
        &project.assets,
        &inputs.generated,
    );
    let compiled_compute_kernels =
        compile_compute_files_parallel(&inputs.compute_files, &settings, &shared_cache);

    let bundle = PrecompiledShaderBundle {
        device: format!("{:?}", target.device),
        unity_version: project.version.to_string(),
        shaders: packed_entries,
        variants: compiled_variants,
        compute_kernels: compiled_compute_kernels,
    };
    cache.emit(target, bundle, output_path)
}

fn compile_jobs_parallel(
    compile_jobs: &[variants::PassCompileJob],
    settings: &Settings,
    shared_cache: &SharedShaderCache,
    project_assets_root: &Path,
    generated_shaders_root: &Path,
) -> Vec<PrecompiledVariant> {
    if compile_jobs.is_empty() {
        return Vec::new();
    }
    let passes = variants::select_passes(
        compile_jobs,
        settings,
        shared_cache,
        project_assets_root,
        generated_shaders_root,
    );
    compile::compile_passes(&passes, settings, shared_cache)
}

fn compile_compute_files_parallel(
    compute_files: &[discovery::ComputeSource],
    settings: &Settings,
    shared_cache: &SharedShaderCache,
) -> Vec<PrecompiledComputeKernel> {
    if compute_files.is_empty() {
        return Vec::new();
    }
    let kernels = variants::select_compute(compute_files, settings, shared_cache);
    compile::compile_compute(&kernels, settings, shared_cache)
}

/// Maps a precompile target name (`"android"`, `"Android"`, `"ios"`, `"iOS"`, `"webgl"`, ...) to
/// the canonical Unity `BuildTargetGroup` expected by [`unbound_project::Settings::shader_defines`].
fn shader_define_group(target_name: &str) -> &str {
    if target_name.eq_ignore_ascii_case("android") {
        "Android"
    } else if target_name.eq_ignore_ascii_case("ios") || target_name.eq_ignore_ascii_case("iphone")
    {
        "iOS"
    } else if target_name.eq_ignore_ascii_case("webgl") {
        "WebGL"
    } else {
        target_name
    }
}

fn build_mobile_shader_settings(
    project: &Project,
    target: &PrecompileTarget,
    cg_includes: Option<PathBuf>,
) -> Settings {
    Settings {
        includes: unbound_shaders::Includes {
            project: project.root.clone(),
            packages: project.shader_include_packages(),
            cg_includes,
        },
        unity_version: unbound_runtime::shader_declarations::unity_version_macro(project.version),
        cache_dir: Some(unbound_project::cache_root().join("shaders")),
        platform_defines: project
            .settings
            .shader_defines(shader_define_group(target.target_name), target.device)
            .into_iter()
            .map(String::from)
            .collect(),
        device: target.device,
        opengl_shading_language: false,
    }
}
