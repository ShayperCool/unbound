//! What shaders declare (SubShaders and their tags, pass names and tags, keyword spaces), for the
//! managed `Shader`/`ComputeShader` metadata API. A provider the host installs answers, with or
//! without a renderer; the managed side asks through the native API's string `call`
//! (`shader-declarations`, `compute-declarations`), so the typed native API is unchanged.
//!
//! Answers are JSON. A shader (`{"name": ...}`):
//!
//! ```text
//! { "found": bool,             // a shader by the name exists
//!   "builtin": bool,           // answered from Unity's serialized built-in shader
//!   "subshaders_known": bool,  // `subshaders` is complete (own, then the Fallback chain's)
//!   "keywords_known": bool,    // `keywords` is the complete keyword space
//!   "transient": bool,         // something unknown may become known (an unreadable file):
//!                              // ask again later instead of keeping this answer
//!   "reason": string,          // why something is unknown (empty when everything is known)
//!   "subshaders": [{ "tags": [[name, value]], "passes": [{ "name", "tags": [[name, value]] }],
//!                    "lod": u32,          // its `LOD` (0: none)
//!                    "runs": bool|null    // whether the device runs it: false when it runs
//!                  }],                    //   none of its passes; null when not known (GLSL,
//!                                         //   `#include_with_pragmas` not read, stages not
//!                                         //   measured on the device)
//!   "keywords": [{ "name", "local", "dynamic" }] }
//! ```
//!
//! Each pass may also send `keyword_sets: [[name, ...], ...]`: choices read from its program
//! for variant validation, including explicit placeholders. Null/missing means unknown (older
//! hosts, serialized built-ins, surface/fixed-function programs). Light-pass shorthand lists
//! currently carry membership only, as singleton sets; their combination restrictions are not
//! established by this reply. Project choices use the profile's keyword rules, like the space.
//! Replies also carry `keyword_sets_reason` (empty when known) and `keyword_sets_transient`
//! (retry an unavailable input). These fields are optional for older hosts. A per-pass transient
//! makes the managed answer retryable even when the root's other parts are known.
//!
//! `lod` and `runs` are optional: an older host omits them, and the managed side then keeps the
//! renderer's pass list for `Shader.passCount` (the behaviour before they were sent). A built-in
//! shader's SubShaders always run (their serialized form does not say otherwise).
//!
//! A compute shader file (`{"file": ...}`): `{ found, keywords_known, transient, reason,
//! keywords }`. A known keyword list may be empty (a file that declares nothing); an unknown one
//! is never presented as empty. Without a provider both methods fail, and the managed side keeps
//! its name-based behaviour.
use std::sync::{Arc, RwLock};

/// Maps the compatibility profile's shader keyword rules to `unbound-shaders`'s ShaderLab
/// selection rules without coupling `unbound-shaders` to `unbound-compat`.
pub fn selection_rules(
    rules: Option<unbound_compat::ShaderKeywordRules>,
) -> Option<unbound_shaders::shaderlab::SelectionRules> {
    rules.map(|r| match r {
        unbound_compat::ShaderKeywordRules::Unity6000_0 => {
            unbound_shaders::shaderlab::SelectionRules::Unity6000_0
        }
    })
}

/// The project's folder for importer-generated shaders (`ShaderUtil.CreateShaderAsset`) inside
/// Unbound's per-project directory (`unbound_project::unbound_dir`).
pub fn generated_shaders(project_root: &std::path::Path) -> std::path::PathBuf {
    unbound_shaders::shaderlab::generated_shaders_in(&unbound_project::unbound_dir(project_root))
}

pub trait Provider: Send + Sync {
    /// A shader by name (see the module documentation).
    fn shader(&self, name: &str) -> String;
    /// A compute shader file's keywords (see the module documentation).
    fn compute(&self, file: &str) -> String;
    /// All known project and built-in shader names as a JSON array of strings.
    fn all_shaders(&self) -> String {
        "[]".into()
    }
    /// Compiler messages (errors and warnings) for a `.shader` asset file as a JSON array.
    fn shader_messages(&self, _file: &str) -> String {
        "[]".into()
    }
    /// Compiler messages (errors and warnings) for a `.compute` asset file as a JSON array.
    fn compute_messages(&self, _file: &str) -> String {
        "[]".into()
    }
    /// A shader's passes under `pipeline` (same JSON schema as `RenderBackend::shader_passes`).
    /// Returning `None` falls back to the active render backend.
    fn shader_passes(&self, _shader: &str, _pipeline: &str) -> Option<String> {
        None
    }
    /// A compute kernel's thread group size `(x, y, z)`. Returning `None` falls back to the
    /// active render backend.
    fn compute_kernel_threads(
        &self,
        _file: &str,
        _kernel: &str,
        _keywords: &[String],
    ) -> Option<Result<[u32; 3], String>> {
        None
    }
}

static PROVIDER: RwLock<Option<Arc<dyn Provider>>> = RwLock::new(None);
static RENDER_PIPELINE: RwLock<String> = RwLock::new(String::new());

/// Installs the provider (None removes it). Installing must not read anything: the provider
/// does its work when asked.
pub fn set_provider(provider: Option<Arc<dyn Provider>>) {
    *PROVIDER.write().unwrap_or_else(|e| e.into_inner()) = provider;
    set_render_pipeline("");
}

/// Records the active `Shader.globalRenderPipeline` tag submitted on the render command stream so
/// host-side `shader-passes` queries match the renderer without blocking on the render thread.
pub(crate) fn set_render_pipeline(tag: &str) {
    let mut guard = RENDER_PIPELINE.write().unwrap_or_else(|e| e.into_inner());
    if guard.as_str() != tag {
        guard.clear();
        guard.push_str(tag);
    }
}

pub(crate) fn render_pipeline() -> String {
    RENDER_PIPELINE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub(crate) fn provider() -> Option<Arc<dyn Provider>> {
    PROVIDER.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The message of the error both methods give without a provider.
pub const UNAVAILABLE: &str = "shader declarations are not available in this host";

/// `shader-declarations`: `{"name": ...}`.
pub(crate) fn shader_request(request: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        name: String,
    }
    let r: Request = serde_json::from_str(request)?;
    let provider = provider().ok_or_else(|| anyhow::anyhow!(UNAVAILABLE))?;
    Ok(provider.shader(&r.name))
}

/// `compute-declarations`: `{"file": ...}`.
pub(crate) fn compute_request(request: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        file: String,
    }
    let r: Request = serde_json::from_str(request)?;
    let provider = provider().ok_or_else(|| anyhow::anyhow!(UNAVAILABLE))?;
    Ok(provider.compute(&r.file))
}

/// `shader-list`: returns JSON array of all known shader names (built-in + project).
pub(crate) fn all_shaders_request() -> anyhow::Result<String> {
    let provider = provider().ok_or_else(|| anyhow::anyhow!(UNAVAILABLE))?;
    Ok(provider.all_shaders())
}

/// `shader-messages`: `{"file": ...}`.
pub(crate) fn shader_messages_request(request: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        file: String,
    }
    let r: Request = serde_json::from_str(request)?;
    let provider = provider().ok_or_else(|| anyhow::anyhow!(UNAVAILABLE))?;
    Ok(provider.shader_messages(&r.file))
}

/// `compute-messages`: `{"file": ...}`.
pub(crate) fn compute_messages_request(request: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        file: String,
    }
    let r: Request = serde_json::from_str(request)?;
    let provider = provider().ok_or_else(|| anyhow::anyhow!(UNAVAILABLE))?;
    Ok(provider.compute_messages(&r.file))
}

/// `shader-passes` served directly by the installed provider when available.
pub(crate) fn shader_passes_request(shader: &str) -> Option<String> {
    let provider = provider()?;
    let pipeline = render_pipeline();
    provider.shader_passes(shader, &pipeline)
}

/// `compute-kernel-threads` served directly by the installed provider when available.
pub(crate) fn compute_kernel_threads_request(
    file: &str,
    kernel: &str,
    keywords: &[String],
) -> Option<Result<[u32; 3], String>> {
    let provider = provider()?;
    provider.compute_kernel_threads(file, kernel, keywords)
}

#[cfg(test)]
pub(crate) static TEST_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The provider is process-wide: tests that install one take turns.
    static SERIAL: &Mutex<()> = &TEST_SERIAL;

    struct Fixed;

    impl Provider for Fixed {
        fn shader(&self, name: &str) -> String {
            format!("{{\"found\":true,\"asked\":\"{name}\"}}")
        }
        fn compute(&self, file: &str) -> String {
            format!("{{\"found\":false,\"asked\":\"{file}\"}}")
        }
    }

    #[test]
    fn requests_reach_the_installed_provider_or_fail_without_one() {
        let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        set_provider(None);
        let err = shader_request(r#"{"name":"Standard"}"#).unwrap_err();
        assert!(format!("{err:#}").contains(UNAVAILABLE));
        let err = compute_request(r#"{"file":"a.compute"}"#).unwrap_err();
        assert!(format!("{err:#}").contains(UNAVAILABLE));

        set_provider(Some(Arc::new(Fixed)));
        assert_eq!(
            shader_request(r#"{"name":"Standard"}"#).unwrap(),
            r#"{"found":true,"asked":"Standard"}"#
        );
        assert_eq!(
            compute_request(r#"{"file":"a.compute"}"#).unwrap(),
            r#"{"found":false,"asked":"a.compute"}"#
        );
        // A malformed request is an error, not an answer.
        assert!(shader_request("{}").is_err());
        // Default provider returns None for shader-passes and compute-kernel-threads.
        assert!(shader_passes_request("Standard").is_none());
        assert!(compute_kernel_threads_request("a.compute", "CSMain", &[]).is_none());
        set_provider(None);
    }

    struct WithPassesAndCompute;

    impl Provider for WithPassesAndCompute {
        fn shader(&self, _name: &str) -> String {
            "{}".into()
        }
        fn compute(&self, _file: &str) -> String {
            "{}".into()
        }
        fn shader_passes(&self, shader: &str, pipeline: &str) -> Option<String> {
            Some(format!("{shader}|{pipeline}"))
        }
        fn compute_kernel_threads(
            &self,
            _file: &str,
            kernel: &str,
            keywords: &[String],
        ) -> Option<Result<[u32; 3], String>> {
            Some(Ok([kernel.len() as u32, keywords.len() as u32, 1]))
        }
    }

    #[test]
    fn passes_and_compute_threads_follow_provider_and_pipeline_tag() {
        let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        set_provider(Some(Arc::new(WithPassesAndCompute)));
        assert_eq!(
            shader_passes_request("Custom/Lit").as_deref(),
            Some("Custom/Lit|")
        );
        set_render_pipeline("UniversalPipeline");
        assert_eq!(
            shader_passes_request("Custom/Lit").as_deref(),
            Some("Custom/Lit|UniversalPipeline")
        );
        assert_eq!(
            compute_kernel_threads_request("a.compute", "CSMain", &["K1".into()]),
            Some(Ok([6, 1, 1]))
        );
        // Reinstalling the provider resets the tracked render pipeline tag.
        set_provider(Some(Arc::new(WithPassesAndCompute)));
        assert_eq!(
            shader_passes_request("Custom/Lit").as_deref(),
            Some("Custom/Lit|")
        );
        set_provider(None);
    }
}
