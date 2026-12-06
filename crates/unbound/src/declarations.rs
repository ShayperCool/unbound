//! What shaders declare, for the managed `Shader`/`ComputeShader` metadata API (the provider of
//! [`unbound_runtime::shader_declarations`], whose module documentation gives the answers'
//! format): SubShaders with their tags and passes (a shader's `Fallback` chain's SubShaders
//! follow its own, as `Shader.subshaderCount` counts them) and the keyword space.
//!
//! Built-in shaders answer from Unity's serialized shaders in the install's resources (their
//! keyword lists and tags are the engine's own data). Project shaders answer from their ShaderLab
//! source: tags as Unity stores them ([`canonical_tags`]) and the keywords their programs declare
//! ([`unbound_shaders::keywords`]). Both of those are rules of a release, so project shaders are
//! described only for a release the compatibility profile gives rules for
//! ([`unbound_compat::ShaderKeywordRules`]); otherwise they are reported unknown and the managed
//! side keeps its name-based behaviour.
//!
//! Installing the provider reads nothing. The first question scans the project's shader roots;
//! the built-in resources are read when a built-in shader (or a fallback to one) is asked about,
//! Unity's built-in shader sources only when a program needs their includes or a `UsePass` names
//! one of their passes. A failure to get an input is reported as a transient unknown (asked again
//! later), never as an empty or partial answer. Managed known answers are kept for the session.
//! Authored shader, compute and include edits require a process restart, since content hot reload
//! is not implemented. Generated files use content-hashed paths; missing shaders can appear later.
//! Resource and source-discovery failures back off for 30s; resource changes allow an earlier retry.
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use unbound_app::shaderlab::{PassInfo, PassProgram, ShaderIndex, ShaderLab};
use unbound_assets::builtin_shaders::{DeclarationMap, Declarations as Builtin};
use unbound_compat::ShaderKeywordRules;
use unbound_shaders::keywords::{Declared, Space};

/// Unity's built-in shader sources (`builtin_shaders-<release>.zip`): their includes and the
/// directories of their `.shader` files.
pub struct BuiltinSources {
    pub cg_includes: PathBuf,
    pub shader_roots: Vec<PathBuf>,
}

/// Finds (and, the first time, downloads) the built-in shader sources.
pub type FindBuiltinSources = dyn Fn() -> anyhow::Result<BuiltinSources> + Send + Sync;

/// Where the provider finds what it reads. Gathering these reads nothing.
pub struct Inputs {
    /// The project's Assets, its packages and its generated-shaders directory, scanned when
    /// first asked (a directory that does not exist is skipped, never created).
    pub project_roots: Vec<PathBuf>,
    /// How programs are preprocessed (no cache directory: nothing is compiled or cached; the
    /// include directory is resolved when first needed).
    pub settings: unbound_shaders::Settings,
    /// The install's `Editor/Data/CGIncludes` (used when it has `UnityCG.cginc`).
    pub install_cg_includes: PathBuf,
    /// The install's `Editor/Data` (its built-in resources).
    pub unity_data: PathBuf,
    pub cache_root: PathBuf,
    /// The compatibility profile's rules for the project's release (None: not measured).
    pub rules: Option<ShaderKeywordRules>,
    /// The project's release, for messages.
    pub release: String,
    pub builtin_sources: Arc<FindBuiltinSources>,
}

/// Something not known, why, and whether asking again may help.
#[derive(Debug, Clone)]
struct Unknown {
    reason: String,
    transient: bool,
}

impl Unknown {
    fn fixed(reason: impl Into<String>) -> Unknown {
        Unknown {
            reason: reason.into(),
            transient: false,
        }
    }

    fn transient(reason: impl Into<String>) -> Unknown {
        Unknown {
            reason: reason.into(),
            transient: true,
        }
    }
}

/// A known empty choice list and opaque choices remain distinct in every provider reply.
/// `procedural_instancing` is whether the pass's program declares procedural instancing, and
/// `instancing` is whether the pass enables GPU instancing (`#pragma multi_compile_instancing` or
/// a surface shader without `noinstancing`; null: not known).
fn pass_json(
    name: &str,
    tags: &[(String, String)],
    choices: Result<Vec<Vec<String>>, Unknown>,
    procedural_instancing: Option<bool>,
    instancing: Option<bool>,
    is_grab_pass: bool,
    source_code: Option<&str>,
    stages: Option<u8>,
    stage_keywords: Option<Vec<(String, u8)>>,
) -> Value {
    let (sets, reason, transient) = match choices {
        Ok(sets) => (Some(sets), String::new(), false),
        Err(unknown) => (None, unknown.reason, unknown.transient),
    };
    let stage_kw_json = stage_keywords
        .map(|kws| Value::Array(kws.into_iter().map(|(k, mask)| json!([k, mask])).collect()));
    json!({"name": name, "tags": tags_json(tags), "keyword_sets": sets,
        "keyword_sets_reason": reason, "keyword_sets_transient": transient,
        "procedural_instancing": procedural_instancing, "instancing": instancing,
        "is_grab_pass": is_grab_pass, "source_code": source_code,
        "stages": stages, "stage_keywords": stage_kw_json})
}

/// Bitmask of declared `#pragma <stage>` entry points from preprocessed pragmas
/// (using `unbound_shaders::keywords::STAGE_*` bits).
fn stages_from_pragmas(pragmas: &[unbound_shaders::preprocess::Pragma]) -> u8 {
    use unbound_shaders::keywords::{
        STAGE_DOMAIN, STAGE_FRAGMENT, STAGE_GEOMETRY, STAGE_HULL, STAGE_RAYTRACING, STAGE_VERTEX,
    };
    let mut mask = 0u8;
    for p in pragmas {
        match p.words.first().map(String::as_str) {
            Some("vertex") => mask |= STAGE_VERTEX,
            Some("fragment") => mask |= STAGE_FRAGMENT,
            Some("geometry") => mask |= STAGE_GEOMETRY,
            Some("hull") => mask |= STAGE_HULL,
            Some("domain") => mask |= STAGE_DOMAIN,
            Some("raytracing") => mask |= STAGE_RAYTRACING,
            _ => {}
        }
    }
    mask
}

/// The keyword of a procedural instancing variant (`#pragma instancing_options procedural:...`).
const PROCEDURAL_INSTANCING_KEYWORD: &str = "PROCEDURAL_INSTANCING_ON";
/// The keyword of a GPU instancing variant (`#pragma multi_compile_instancing`).
const INSTANCING_KEYWORD: &str = "INSTANCING_ON";

/// Whether a program declares procedural instancing: `#pragma instancing_options` with a
/// `procedural:<function>` option, what particle instancing needs (the built-in particle
/// Standard shaders declare it). An `#include_with_pragmas` is not followed: unknown.
fn procedural_instancing(code: &str) -> Option<bool> {
    let mut found = false;
    for line in code.lines() {
        let Some(rest) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let mut words = rest.split_whitespace();
        match words.next() {
            Some("include_with_pragmas") => return None,
            Some("pragma") if words.next() == Some("instancing_options") => {
                found |= words.any(|w| w.starts_with("procedural:"));
            }
            _ => {}
        }
    }
    Some(found)
}

/// Blanks `//` line comments and `/* ... */` block comments with spaces while preserving newlines
/// and string literals (single pass, matching `ShaderLab.BlankComments`).
fn blank_comments(code: &str) -> String {
    let bytes = code.as_bytes();
    let mut out = String::with_capacity(code.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                    i += code[i..].chars().next().unwrap().len_utf8();
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    i += code[i..].chars().next().unwrap().len_utf8();
                }
            }
            out.push_str(&code[start..i]);
        } else if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                out.push(' ');
                i += 1;
            }
        } else if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            out.push_str("  ");
            i += 2;
            while i < bytes.len() {
                if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    out.push_str("  ");
                    i += 2;
                    break;
                }
                let ch = code[i..].chars().next().unwrap();
                if ch == '\n' || ch == '\r' {
                    out.push(ch);
                } else {
                    out.push(' ');
                }
                i += ch.len_utf8();
            }
        } else {
            let ch = code[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Whether a program declares GPU instancing (`#pragma multi_compile_instancing`, or a surface
/// shader without `noinstancing`, matching the Unity 6000.0.71f1 Editor,
/// tests/projects/materialeditorfields instancing.*). An `#include_with_pragmas` without a direct
/// instancing pragma leaves it unknown.
fn instancing(code: &str, surface: bool) -> Option<bool> {
    let stripped = blank_comments(code);
    let mut saw_include_with_pragmas = false;
    for line in stripped.lines() {
        let Some(rest) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let mut words = rest.split_whitespace();
        match words.next() {
            Some("include_with_pragmas") => saw_include_with_pragmas = true,
            Some("pragma") if words.next() == Some("multi_compile_instancing") => {
                return Some(true);
            }
            _ => {}
        }
    }
    if surface {
        if !surface_options_stripped(&stripped)
            .iter()
            .any(|o| o == "noinstancing")
        {
            return Some(true);
        }
        return if saw_include_with_pragmas {
            None
        } else {
            Some(false)
        };
    }
    if saw_include_with_pragmas {
        None
    } else {
        Some(false)
    }
}

/// The resource files' sizes and modification times when they were read: a change reads them
/// again (their cache entry is keyed by their bytes).
type Stamp = Vec<(u64, Option<std::time::SystemTime>)>;

fn stamp(files: &[PathBuf]) -> Option<Stamp> {
    files
        .iter()
        .map(|f| {
            let m = std::fs::metadata(f).ok()?;
            Some((m.len(), m.modified().ok()))
        })
        .collect()
}

const SOURCE_RETRY_DELAY: Duration = Duration::from_secs(30);

#[derive(Default)]
struct State {
    project: Option<ShaderIndex>,
    builtin: Option<(Arc<DeclarationMap>, Stamp)>,
    sources: Option<(PathBuf, ShaderIndex)>,
    // Input failures are transient, but repeated metadata reads must not repeat large reads or downloads.
    builtin_failed: Option<(Option<Stamp>, Instant, Unknown)>,
    sources_failed: Option<(Instant, Unknown)>,
    compiler: Option<unbound_shaders::ShaderCompiler>,
    /// Conditions already warned about.
    warned: HashSet<String>,
}

/// The provider the runtime asks.
pub struct Provider {
    inputs: Inputs,
    state: Mutex<State>,
}

impl Provider {
    /// Reads nothing: see the module documentation.
    pub fn new(inputs: Inputs) -> Provider {
        Provider {
            inputs,
            state: Mutex::new(State::default()),
        }
    }
}

impl unbound_runtime::shader_declarations::Provider for Provider {
    fn shader(&self, name: &str) -> String {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let answer = state.describe(&self.inputs, name);
        state.warn(&answer);
        answer.to_string()
    }

    fn compute(&self, file: &str) -> String {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let answer = match state.compute_keywords(&self.inputs, file) {
            Ok(keywords) => json!({
                "found": true, "keywords_known": true, "transient": false, "reason": "",
                "keywords": keywords_json(&keywords),
            }),
            Err(u) => json!({
                "found": true, "keywords_known": false, "transient": u.transient,
                "reason": format!("compute shader {file}: {}", u.reason), "keywords": [],
            }),
        };
        state.warn(&answer);
        answer.to_string()
    }

    fn all_shaders(&self) -> String {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut names = std::collections::BTreeSet::<String>::new();
        for name in state.project(&self.inputs).names() {
            names.insert(name);
        }
        match state.builtin(&self.inputs) {
            Ok(map) => {
                for name in map.keys() {
                    names.insert(name.clone());
                }
            }
            Err(u) => {
                let msg = format!("shader list: built-in shaders unavailable: {}", u.reason);
                if state.warned.insert(msg.clone()) {
                    tracing::warn!("{msg}");
                }
            }
        }
        serde_json::to_string(&names.into_iter().collect::<Vec<_>>())
            .unwrap_or_else(|_| "[]".into())
    }

    fn shader_messages(&self, file: &str) -> String {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.shader_messages(&self.inputs, file).to_string()
    }

    fn compute_messages(&self, file: &str) -> String {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.compute_messages(&self.inputs, file).to_string()
    }
}

pub use unbound_assets::shader_tags::{canonical_tags, canonical_tags_for_rules};

fn one_tag(name: &str, value: &str) -> Vec<(String, String)> {
    let (k, v) = (name.to_string(), value.to_string());
    canonical_tags([(&k, &v)].into_iter())
}

fn tags_json(tags: &[(String, String)]) -> Value {
    Value::Array(tags.iter().map(|(k, v)| json!([k, v])).collect())
}

fn keywords_json(keywords: &[Declared]) -> Value {
    serde_json::to_value(keywords).unwrap_or(Value::Array(Vec::new()))
}

fn active_shader_compiler_platform() -> i32 {
    match unbound_runtime::graphics_device::get() {
        unbound_compat::GraphicsDevice::Metal => 14,
        unbound_compat::GraphicsDevice::OpenGLCore => 15,
        unbound_compat::GraphicsDevice::Vulkan => 18,
    }
}

/// A built-in shader's SubShaders as Unity serialized them, its `UsePass` passes resolved by the
/// reader. One that names no pass in the resources makes them unknown, as an unresolved
/// `UsePass` of a project shader does (not a pass without tags).
fn builtin_subshaders(builtin: &Builtin) -> Result<Vec<Value>, Unknown> {
    if let Some(p) = builtin
        .subshaders
        .iter()
        .flat_map(|s| s.passes.iter())
        .find(|p| !p.use_pass.is_empty())
    {
        return Err(Unknown::fixed(format!(
            "its UsePass \"{}\" names no pass",
            p.use_pass
        )));
    }
    // The serialized form names the shader's keywords, not each pass's pragmas: a shader whose
    // keyword space has the procedural/GPU instancing keyword is taken to declare it in every pass.
    let procedural = builtin
        .keywords
        .iter()
        .any(|k| k.name == PROCEDURAL_INSTANCING_KEYWORD);
    let has_instancing = builtin
        .keywords
        .iter()
        .any(|k| k.name == INSTANCING_KEYWORD);
    Ok(builtin
        .subshaders
        .iter()
        .map(|sub| {
            json!({
                "tags": tags_json(&sub.tags),
                "passes": sub.passes.iter().map(|p| pass_json(&p.name, &p.tags,
                    Err(Unknown::fixed("serialized built-in variant choices are not read")), Some(procedural), Some(has_instancing),
                    p.is_grab_pass, None, if p.is_grab_pass { Some(0) } else { None }, None)).collect::<Vec<_>>(),
                "lod": sub.lod,
                // The serialized form does not say which devices a SubShader runs on; a built-in
                // SubShader is taken as one the device runs, as the renderer does.
                "runs": true,
            })
        })
        .collect())
}

/// Whether a program takes pragmas from a file (`#include_with_pragmas`), which may limit the
/// devices the program runs on ([`State::included_limits`] reads them).
fn unread_pragmas(code: &str) -> bool {
    code.lines().any(|line| {
        line.trim_start()
            .strip_prefix('#')
            .map(str::trim_start)
            .and_then(|rest| rest.strip_prefix("include_with_pragmas"))
            .is_some_and(|r| r.starts_with(char::is_whitespace))
    })
}

/// Non-isolated `LightMode` values (built-in render-path tags plus `SRPDefaultUnlit` and
/// `GrabPass`) where excluding a pass in Unity 6000.0.71f1 can reject the whole SubShader,
/// drop sibling passes of the same path, or is not measured as an isolated SRP pass drop.
const NON_ISOLATED_LIGHT_MODES: [&str; 14] = [
    "Always",
    "Vertex",
    "VertexLM",
    "VertexLMRGBM",
    "ForwardBase",
    "ForwardAdd",
    "PrepassBase",
    "PrepassFinal",
    "ShadowCaster",
    "MotionVectors",
    "Deferred",
    "Meta",
    "SRPDefaultUnlit",
    "GrabPass",
];

/// Whether a renderer-excluded pass in a mixed SubShader declares its own explicit custom/SRP
/// `LightMode` tag (for example `UniversalGBuffer`, `ProbeExtra`, `LM0`), so Unity 6000.0.71f1
/// drops only that pass from the runtime SubShader while keeping all declared passes in
/// serialized pass-index order (tests/projects/graphicsrest `mixed.*`/`mixedSub.*`,
/// tests/projects/graphicsgaps `select.restricted.SelY`).
fn dropped_pass_is_isolated_srp(pass: &PassInfo) -> bool {
    if pass.grab.is_some()
        || pass.use_pass.is_some()
        || pass.program.as_ref().is_some_and(|p| p.surface)
    {
        return false;
    }
    let Some(mode) = pass
        .own_tags
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("LightMode"))
        .map(|(_, v)| v.as_str())
    else {
        return false;
    };
    !mode.is_empty()
        && !NON_ISOLATED_LIGHT_MODES
            .iter()
            .any(|builtin| mode.eq_ignore_ascii_case(builtin))
}

/// An answer for a shader, its parts known or not.
struct Description {
    found: bool,
    builtin: bool,
    supported: bool,
    serialized_subshader_count: Option<usize>,
    serialized_subshaders: Option<Result<Vec<Value>, Unknown>>,
    subshaders: Result<Vec<Value>, Unknown>,
    keywords: Result<Vec<Declared>, Unknown>,
}

impl Description {
    fn not_found(why: Option<Unknown>) -> Description {
        let why = why.unwrap_or_else(|| Unknown::fixed("no shader by this name"));
        Description {
            found: false,
            builtin: false,
            supported: true,
            serialized_subshader_count: None,
            serialized_subshaders: None,
            subshaders: Err(why.clone()),
            keywords: Err(why),
        }
    }

    fn to_json(&self, name: &str) -> Value {
        let mut reasons = Vec::new();
        let mut transient = false;
        let ser_err = self
            .serialized_subshaders
            .as_ref()
            .and_then(|r| r.as_ref().err());
        for part in [
            self.subshaders.as_ref().err(),
            self.keywords.as_ref().err(),
            ser_err,
        ]
        .into_iter()
        .flatten()
        {
            transient |= part.transient;
            if !reasons.contains(&part.reason) {
                reasons.push(part.reason.clone());
            }
        }
        let reason = if reasons.is_empty() || !self.found && !transient {
            String::new()
        } else {
            format!("shader `{name}`: {}", reasons.join("; "))
        };
        let (serialized_known, serialized_val) = match &self.serialized_subshaders {
            Some(Ok(list)) => (true, Value::Array(list.clone())),
            Some(Err(_)) => (false, Value::Null),
            None => (self.subshaders.is_ok(), Value::Null),
        };
        json!({
            "found": self.found,
            "builtin": self.builtin,
            "supported": self.supported,
            "serialized_subshader_count": self.serialized_subshader_count,
            "serialized_subshaders_known": serialized_known,
            "serialized_subshaders": serialized_val,
            "subshaders_known": self.subshaders.is_ok(),
            "keywords_known": self.keywords.is_ok(),
            "transient": transient,
            "reason": reason,
            "subshaders": self.subshaders.as_ref().map(|s| Value::Array(s.clone())).unwrap_or(json!([])),
            "keywords": self.keywords.as_ref().map(|k| keywords_json(k)).unwrap_or(json!([])),
        })
    }
}

impl State {
    /// Warns once per condition an answer reports.
    fn warn(&mut self, answer: &Value) {
        let reason = answer["reason"].as_str().unwrap_or("");
        if !reason.is_empty() && self.warned.insert(reason.to_string()) {
            tracing::warn!("{reason}");
        }
    }

    fn project(&mut self, inputs: &Inputs) -> &mut ShaderIndex {
        self.project
            .get_or_insert_with(|| ShaderIndex::scan_for(&inputs.project_roots, inputs.rules))
    }

    /// The built-in shaders' declarations, read again when the resource files changed.
    fn builtin(&mut self, inputs: &Inputs) -> Result<Arc<DeclarationMap>, Unknown> {
        let files = unbound_assets::builtin_shaders::declaration_sources(&inputs.unity_data);
        let now = stamp(&files);
        if let (Some((map, seen)), Some(now)) = (&self.builtin, &now)
            && seen == now
        {
            return Ok(map.clone());
        }
        if let Some((seen, when, why)) = &self.builtin_failed
            && seen == &now
            && when.elapsed() < SOURCE_RETRY_DELAY
        {
            return Err(why.clone());
        }
        self.builtin = None;
        self.builtin_failed = None;
        let map = match unbound_assets::builtin_shaders::declarations(
            &inputs.unity_data,
            &inputs.cache_root,
        ) {
            Ok(map) => map,
            Err(e) => {
                let why =
                    Unknown::transient(format!("Unity's built-in shaders cannot be read: {e:#}"));
                self.builtin_failed = Some((now, Instant::now(), why.clone()));
                return Err(why);
            }
        };
        let map = Arc::new(map);
        if let Some(now) = now {
            self.builtin = Some((map.clone(), now));
        }
        Ok(map)
    }

    /// Failed source discovery retries at most once in 30 seconds across all shader questions.
    fn sources(&mut self, inputs: &Inputs) -> Result<&mut (PathBuf, ShaderIndex), Unknown> {
        self.sources_at(inputs, Instant::now())
    }

    fn sources_at(
        &mut self,
        inputs: &Inputs,
        now: Instant,
    ) -> Result<&mut (PathBuf, ShaderIndex), Unknown> {
        if self.sources.is_none() {
            if let Some((when, why)) = &self.sources_failed
                && now.duration_since(*when) < SOURCE_RETRY_DELAY
            {
                return Err(why.clone());
            }
            let found = match (inputs.builtin_sources)() {
                Ok(found) => found,
                Err(e) => {
                    let why = Unknown::transient(format!(
                        "Unity's built-in shader sources are not available: {e:#}"
                    ));
                    self.sources_failed = Some((now, why.clone()));
                    return Err(why);
                }
            };
            self.sources_failed = None;
            self.sources = Some((
                found.cg_includes,
                ShaderIndex::scan_for(&found.shader_roots, inputs.rules),
            ));
        }
        Ok(self.sources.as_mut().unwrap())
    }

    /// The preprocessor, its includes resolved when first needed.
    fn compiler(&mut self, inputs: &Inputs) -> Result<&unbound_shaders::ShaderCompiler, Unknown> {
        if self.compiler.is_none() {
            let cg = if inputs.install_cg_includes.join("UnityCG.cginc").is_file() {
                inputs.install_cg_includes.clone()
            } else {
                self.sources(inputs)
                    .map_err(|u| {
                        Unknown::transient(format!(
                            "its programs' includes are not available ({})",
                            u.reason
                        ))
                    })?
                    .0
                    .clone()
            };
            let mut settings = inputs.settings.clone();
            settings.includes.cg_includes = Some(cg);
            settings.cache_dir = None;
            let compiler = unbound_shaders::ShaderCompiler::new(settings).map_err(|e| {
                Unknown::transient(format!("shader programs cannot be read: {e:#}"))
            })?;
            self.compiler = Some(compiler);
        }
        Ok(self.compiler.as_ref().unwrap())
    }

    fn compiler_mut(
        &mut self,
        inputs: &Inputs,
    ) -> Result<&mut unbound_shaders::ShaderCompiler, Unknown> {
        let _ = self.compiler(inputs)?;
        Ok(self.compiler.as_mut().unwrap())
    }

    /// Compiler messages for a `.shader` file: ShaderLab syntax errors (platform -1, empty file)
    /// followed by per-pass preprocessor/HLSL warnings and errors on the active graphics device's
    /// shader compiler platform.
    fn shader_messages(&mut self, inputs: &Inputs, file: &str) -> Value {
        let path = Path::new(file);
        let Ok(source) = std::fs::read_to_string(path) else {
            return Value::Array(Vec::new());
        };
        let syntax = ShaderLab::syntax_errors(&source);
        if !syntax.is_empty() {
            let msgs: Vec<Value> = syntax
                .into_iter()
                .map(|(line, message)| {
                    json!({
                        "message": message,
                        "messageDetails": "",
                        "file": "",
                        "line": line as i32,
                        "platform": -1,
                        "severity": 0,
                    })
                })
                .collect();
            return Value::Array(msgs);
        }
        let Some(lab) = ShaderLab::parse_file(&source, path) else {
            return Value::Array(Vec::new());
        };
        let Ok(compiler) = self.compiler_mut(inputs) else {
            return Value::Array(Vec::new());
        };
        let platform = active_shader_compiler_platform();
        let file_label = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut msgs = Vec::new();
        for sub in &lab.subshaders {
            for pass in &sub.declared {
                let Some(prog) = &pass.program else {
                    continue;
                };
                if prog.surface {
                    continue;
                }
                let program = unbound_shaders::Program {
                    file: prog.file.clone(),
                    source: prog.code.clone(),
                    cg: prog.cg,
                    light_mode: pass.states.tags.get("LightMode").cloned(),
                };
                for diag in compiler.check_program(&program, true) {
                    let body_line = diag.line.saturating_sub(prog.include_lines).max(1);
                    let file_line = prog.start_line.saturating_add(body_line.saturating_sub(1));
                    msgs.push(json!({
                        "message": diag.message,
                        "messageDetails": diag.details,
                        "file": file_label,
                        "line": file_line as i32,
                        "platform": platform,
                        "severity": if diag.is_warning { 1 } else { 0 },
                    }));
                }
            }
        }
        Value::Array(msgs)
    }

    /// Compiler messages for a `.compute` file on the active graphics device's compiler platform.
    fn compute_messages(&mut self, inputs: &Inputs, file: &str) -> Value {
        let path = Path::new(file);
        let Ok(source) = std::fs::read_to_string(path) else {
            return Value::Array(Vec::new());
        };
        let Ok(compiler) = self.compiler_mut(inputs) else {
            return Value::Array(Vec::new());
        };
        let platform = active_shader_compiler_platform();
        let file_label = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let program = unbound_shaders::compute::ComputeProgram {
            file: path.to_path_buf(),
            source,
        };
        let msgs: Vec<Value> = compiler
            .check_compute(&program)
            .into_iter()
            .map(|diag| {
                json!({
                    "message": diag.message,
                    "messageDetails": diag.details,
                    "file": file_label,
                    "line": diag.line.max(1) as i32,
                    "platform": platform,
                    "severity": if diag.is_warning { 1 } else { 0 },
                })
            })
            .collect();
        Value::Array(msgs)
    }

    fn describe(&mut self, inputs: &Inputs, name: &str) -> Value {
        self.description(inputs, name).to_json(name)
    }

    /// A project shader hides a built-in one of the same name (as `Shader.Find` finds it).
    fn description(&mut self, inputs: &Inputs, name: &str) -> Description {
        if name.is_empty() {
            return Description::not_found(None);
        }
        if let Some(lab) = self.project(inputs).get(name).cloned() {
            return self.describe_project(inputs, &lab);
        }
        // A project shader that exists but cannot be read now: scan again next time.
        if self.project(inputs).names().iter().any(|n| n == name) {
            self.project = None;
            return Description::not_found(Some(Unknown::transient(
                "its source cannot be read or parsed",
            )));
        }
        let map = match self.builtin(inputs) {
            Ok(map) => map,
            Err(u) => return Description::not_found(Some(u)),
        };
        let Some(builtin) = map.get(name) else {
            return Description::not_found(None);
        };
        if inputs.rules.is_none() {
            let why = Unknown::fixed(format!(
                "SubShaders and keyword spaces of built-in shaders are not measured for Unity {}",
                inputs.release
            ));
            return Description {
                found: true,
                builtin: true,
                supported: true,
                serialized_subshader_count: None,
                serialized_subshaders: None,
                subshaders: Err(why.clone()),
                keywords: Err(why),
            };
        }
        let mut subshaders = builtin_subshaders(builtin);
        let serialized_count = subshaders.as_ref().ok().map(Vec::len);
        if let Ok(list) = &mut subshaders
            && let Err(u) = self.fallbacks(inputs, &builtin.fallback, list, 0)
        {
            subshaders = Err(u);
        }
        let keywords = builtin
            .keywords
            .iter()
            .map(|k| Declared {
                name: k.name.clone(),
                local: k.local,
                dynamic: k.dynamic,
            })
            .collect();
        Description {
            found: true,
            builtin: true,
            supported: true,
            serialized_subshader_count: serialized_count,
            serialized_subshaders: None,
            subshaders,
            keywords: Ok(keywords),
        }
    }

    fn describe_project(&mut self, inputs: &Inputs, lab: &ShaderLab) -> Description {
        let Some(_rules) = inputs.rules else {
            let why = Unknown::fixed(format!(
                "SubShaders and keyword spaces of project shaders are not measured for Unity {}",
                inputs.release
            ));
            return Description {
                found: true,
                builtin: false,
                supported: true,
                serialized_subshader_count: None,
                serialized_subshaders: None,
                subshaders: Err(why.clone()),
                keywords: Err(why),
            };
        };
        let mut has_mixed_measured = false;
        let mut has_mixed_unmeasured = false;
        for sub in &lab.subshaders {
            let dropped_use_pass = sub
                .passes
                .iter()
                .filter(|pass| {
                    pass.use_pass
                        .as_deref()
                        .is_some_and(|target| self.use_pass_dropped(inputs, target))
                })
                .count();
            let kept_passes = sub.passes.len() - dropped_use_pass;
            if (!sub.dropped.is_empty() || dropped_use_pass > 0) && kept_passes > 0 {
                if dropped_use_pass == 0 && sub.dropped.iter().all(dropped_pass_is_isolated_srp) {
                    has_mixed_measured = true;
                } else {
                    has_mixed_unmeasured = true;
                }
            }
        }
        let has_unsupported = lab.subshaders.iter().any(|sub| sub.unsupported);
        let serialized_count = Some(lab.subshaders.len());
        let serialized_subshaders = if has_mixed_unmeasured {
            Some(Err(Unknown::fixed(
                "serialized SubShader passes with mixed supported and renderer-excluded passes are not measured",
            )))
        } else if has_unsupported || has_mixed_measured {
            Some(self.subshader_list(inputs, lab, true))
        } else {
            None
        };
        // Collect device-supported own SubShaders, then the Fallback chain's. When neither yields
        // any supported SubShader (e.g. every own SubShader is excluded by `#pragma only_renderers`
        // / `exclude_renderers` and there is no Fallback), the shader falls back to the error
        // shader and reports `isSupported == false` (matches the Unity 6000.0.71f1 Editor,
        // tests/projects/shadersubselection `excluded.*`).
        let mut supported = true;
        let mut subshaders = self.subshaders(inputs, lab);
        if let (Ok(list), Some(fallback)) = (&mut subshaders, &lab.fallback)
            && let Err(u) = self.fallbacks(inputs, fallback, list, 0)
        {
            subshaders = Err(u);
        }
        if let Ok(list) = &mut subshaders
            && list.is_empty()
        {
            supported = false;
            match self.error_shader_subshaders(inputs) {
                Ok(err_subs) => *list = err_subs,
                Err(u) => subshaders = Err(u),
            }
        }
        // An unreadable Fallback invalidates the index for the NEXT question. A second walk
        // here would rescan immediately, forget that source, and publish/cache a partial answer.
        let keywords = match &subshaders {
            Err(u) if u.transient => Err(u.clone()),
            _ => self.project_keywords(inputs, lab),
        };
        Description {
            found: true,
            builtin: false,
            supported,
            serialized_subshader_count: serialized_count,
            serialized_subshaders,
            subshaders,
            keywords,
        }
    }

    /// The SubShaders of `Hidden/InternalErrorShader` from Unity's built-in shader resources.
    /// Preserves resource read failures rather than synthesizing a partial pass layout.
    fn error_shader_subshaders(&mut self, inputs: &Inputs) -> Result<Vec<Value>, Unknown> {
        let map = self.builtin(inputs)?;
        let err = map.get("Hidden/InternalErrorShader").ok_or_else(|| {
            Unknown::fixed("Hidden/InternalErrorShader is not in the built-in shader resources")
        })?;
        builtin_subshaders(err)
    }

    /// A project shader's keyword space: its own, then each keyword its Fallback chain declares
    /// that it does not, in the chain's order, as that shader declares it (a name it declares
    /// itself keeps its own flags). Matches the Unity 6000.0.71f1 Editor,
    /// tests/projects/graphicsgaps `keywords.*` (KwOwn, KwPlain, KwFall).
    fn project_keywords(
        &mut self,
        inputs: &Inputs,
        lab: &ShaderLab,
    ) -> Result<Vec<Declared>, Unknown> {
        let mut space = self.keywords(inputs, lab)?;
        let mut chain = Vec::new();
        self.fallback_keywords(inputs, lab.fallback.as_deref().unwrap_or(""), &mut chain, 0)?;
        for k in chain {
            if !space.iter().any(|own| own.name == k.name) {
                space.push(k);
            }
        }
        Ok(space)
    }

    fn fallback_keywords(
        &mut self,
        inputs: &Inputs,
        name: &str,
        out: &mut Vec<Declared>,
        depth: u32,
    ) -> Result<(), Unknown> {
        if name.is_empty() {
            return Ok(());
        }
        if depth > 8 {
            return Err(Unknown::fixed(format!(
                "its Fallback chain does not end ({name})"
            )));
        }
        let legacy = format!("Legacy Shaders/{name}");
        for candidate in [name, legacy.as_str()] {
            if let Some(lab) = self.project(inputs).get(candidate).cloned() {
                out.extend(self.keywords(inputs, &lab)?);
                return match &lab.fallback {
                    Some(next) => self.fallback_keywords(inputs, next, out, depth + 1),
                    None => Ok(()),
                };
            }
        }
        for candidate in [name, legacy.as_str()] {
            if self.project(inputs).names().iter().any(|n| n == candidate) {
                self.project = None;
                return Err(Unknown::transient(format!(
                    "its Fallback `{candidate}` cannot be read or parsed"
                )));
            }
        }
        let map = self.builtin(inputs).map_err(|u| {
            Unknown::transient(format!("its Fallback `{name}` is not known: {}", u.reason))
        })?;
        for candidate in [name, legacy.as_str()] {
            if let Some(b) = map.get(candidate) {
                out.extend(b.keywords.iter().map(|k| Declared {
                    name: k.name.clone(),
                    local: k.local,
                    dynamic: k.dynamic,
                }));
                return self.fallback_keywords(inputs, &b.fallback, out, depth + 1);
            }
        }
        Ok(())
    }

    /// A fallback's SubShaders (and its fallback's), by Unity's resolution of the name (the
    /// legacy shaders also answer to their old names, `VertexLit`). A fallback no shader answers
    /// to adds none.
    fn fallbacks(
        &mut self,
        inputs: &Inputs,
        name: &str,
        out: &mut Vec<Value>,
        depth: u32,
    ) -> Result<(), Unknown> {
        if name.is_empty() {
            return Ok(());
        }
        if depth > 8 {
            return Err(Unknown::fixed(format!(
                "its Fallback chain does not end ({name})"
            )));
        }
        let legacy = format!("Legacy Shaders/{name}");
        for candidate in [name, legacy.as_str()] {
            if let Some(lab) = self.project(inputs).get(candidate).cloned() {
                if inputs.rules.is_none() {
                    return Err(Unknown::fixed(format!(
                        "its Fallback `{candidate}` is a project shader, not described for Unity {}",
                        inputs.release
                    )));
                }
                let before = out.len();
                out.extend(self.subshaders(inputs, &lab)?);
                if let Some(f) = &lab.fallback {
                    self.fallbacks(inputs, f, out, depth + 1)?;
                }
                if out.len() == before {
                    // A Fallback shader that exists but has no device-supported SubShaders of its
                    // own or via its fallback chain contributes the error shader's SubShader
                    // (matches the Unity 6000.0.71f1 Editor, tests/projects/shadersubselection
                    // `excluded.ExclDeadFall.*`).
                    out.extend(self.error_shader_subshaders(inputs)?);
                }
                return Ok(());
            }
        }
        for candidate in [name, legacy.as_str()] {
            if self.project(inputs).names().iter().any(|n| n == candidate) {
                self.project = None;
                return Err(Unknown::transient(format!(
                    "its Fallback `{candidate}` cannot be read or parsed"
                )));
            }
        }
        let map = self.builtin(inputs).map_err(|u| {
            Unknown::transient(format!("its Fallback `{name}` is not known: {}", u.reason))
        })?;
        for candidate in [name, legacy.as_str()] {
            if let Some(builtin) = map.get(candidate) {
                out.extend(builtin_subshaders(builtin)?);
                let next = builtin.fallback.clone();
                return self.fallbacks(inputs, &next, out, depth + 1);
            }
        }
        Ok(())
    }

    /// All passes a `UsePass "Shader/PASS"` expands to. Under Unity 6000.0 (`inputs.rules` is
    /// `Some`), searches supported SubShaders of `Shader` in order (expanding chained `UsePass`
    /// entries within each SubShader before advancing) and returns all matching passes from the
    /// first matching SubShader with their exact `PassInfo`. Under unmeasured release families
    /// (`inputs.rules` is `None`), preserves the single-pass `declared_pass` lookup.
    fn use_pass_metas(
        &mut self,
        inputs: &Inputs,
        target: &str,
        depth: u32,
    ) -> Result<Vec<ResolvedUsePass>, Unknown> {
        let unresolved = || Unknown::fixed(format!("its UsePass \"{target}\" names no pass"));
        let (shader, pass) = target.rsplit_once('/').ok_or_else(unresolved)?;
        let measured = inputs.rules.is_some();
        if let Some(lab) = self.project(inputs).get(shader).cloned() {
            if measured {
                for sub in lab.subshaders.iter().filter(|s| !s.unsupported) {
                    let mut matched = Vec::new();
                    for candidate in &sub.passes {
                        if let Some(next) = &candidate.use_pass {
                            if depth >= 4 {
                                continue;
                            }
                            if let Ok(expanded) = self.use_pass_metas(inputs, next, depth + 1) {
                                for entry in expanded {
                                    if entry.name.eq_ignore_ascii_case(pass)
                                        && (sub.dropped.is_empty()
                                            || !unbound_app::shaderlab::pass_dropped_by_excluded_siblings(
                                                &sub.dropped,
                                                entry.effective_mode.as_deref(),
                                            ))
                                    {
                                        matched.push(entry);
                                    }
                                }
                            }
                        } else if candidate.name.eq_ignore_ascii_case(pass) {
                            matched.push(ResolvedUsePass {
                                name: candidate.name.clone(),
                                tags: canonical_tags_for_rules(candidate.own_tags.iter(), true),
                                effective_mode: pass_effective_light_mode(candidate),
                                pass: Some(candidate.clone()),
                            });
                        }
                    }
                    if !matched.is_empty() {
                        return Ok(matched);
                    }
                }
            }
            let found = lab.declared_pass(pass).cloned().ok_or_else(unresolved)?;
            return match &found.use_pass {
                Some(next) if depth < 4 => self.use_pass_metas(inputs, next, depth + 1),
                Some(_) => Err(unresolved()),
                None => Ok(vec![ResolvedUsePass {
                    name: found.name.clone(),
                    tags: canonical_tags_for_rules(found.own_tags.iter(), measured),
                    effective_mode: pass_effective_light_mode(&found),
                    pass: Some(found),
                }]),
            };
        }
        let map = self.builtin(inputs).map_err(|u| {
            Unknown::transient(format!(
                "its UsePass \"{target}\" is not known: {}",
                u.reason
            ))
        })?;
        let Some(b) = map.get(shader) else {
            return Err(unresolved());
        };
        if !measured {
            return b
                .subshaders
                .iter()
                .flat_map(|s| s.passes.iter())
                .find(|p| p.name.eq_ignore_ascii_case(pass))
                .map(|p| {
                    let effective_mode = p
                        .tags
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("LightMode"))
                        .map(|(_, v)| v.clone());
                    vec![ResolvedUsePass {
                        name: p.name.clone(),
                        tags: p.tags.clone(),
                        effective_mode,
                        pass: None,
                    }]
                })
                .ok_or_else(unresolved);
        }
        for sub in &b.subshaders {
            let matched: Vec<_> = sub
                .passes
                .iter()
                .filter(|p| p.name.eq_ignore_ascii_case(pass))
                .map(|p| {
                    let effective_mode = p
                        .tags
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("LightMode"))
                        .map(|(_, v)| v.clone());
                    ResolvedUsePass {
                        name: p.name.clone(),
                        tags: p.tags.clone(),
                        effective_mode,
                        pass: None,
                    }
                })
                .collect();
            if !matched.is_empty() {
                return Ok(matched);
            }
        }
        Err(unresolved())
    }

    /// All passes a `UsePass` names, with their programs: a project shader's, else one of Unity's
    /// built-in shader sources'. Uses the same SubShader-order and chained-`UsePass` resolution
    /// as [`State::use_pass_metas`] on measured releases, and preserves single-pass `declared_pass`
    /// lookup on unmeasured releases.
    fn use_pass_programs(
        &mut self,
        inputs: &Inputs,
        target: &str,
        depth: u32,
    ) -> Result<Vec<PassInfo>, Unknown> {
        let unresolved = || Unknown::fixed(format!("its UsePass \"{target}\" names no pass"));
        let (shader, pass) = target.rsplit_once('/').ok_or_else(unresolved)?;
        let measured = inputs.rules.is_some();
        let lab = match self.project(inputs).get(shader).cloned() {
            Some(lab) => lab,
            None => {
                let (_, index) = self.sources(inputs).map_err(|u| {
                    Unknown::transient(format!(
                        "its UsePass \"{target}\" is not known: {}",
                        u.reason
                    ))
                })?;
                index.get(shader).cloned().ok_or_else(unresolved)?
            }
        };
        if measured {
            for sub in lab.subshaders.iter().filter(|s| !s.unsupported) {
                let mut matched = Vec::new();
                for candidate in &sub.passes {
                    if let Some(next) = &candidate.use_pass {
                        if depth >= 4 {
                            continue;
                        }
                        if let Ok(expanded) = self.use_pass_programs(inputs, next, depth + 1) {
                            for p in expanded {
                                if p.name.eq_ignore_ascii_case(pass)
                                    && (sub.dropped.is_empty()
                                        || !unbound_app::shaderlab::pass_dropped_by_excluded_siblings(
                                            &sub.dropped,
                                            pass_effective_light_mode(&p).as_deref(),
                                        ))
                                {
                                    matched.push(p);
                                }
                            }
                        }
                    } else if candidate.name.eq_ignore_ascii_case(pass) {
                        matched.push(candidate.clone());
                    }
                }
                if !matched.is_empty() {
                    return Ok(matched);
                }
            }
        }
        let found = lab.declared_pass(pass).cloned().ok_or_else(unresolved)?;
        match &found.use_pass {
            Some(next) if depth < 4 => self.use_pass_programs(inputs, next, depth + 1),
            Some(_) => Err(unresolved()),
            None => Ok(vec![found]),
        }
    }

    /// Whether it is not known whether the device runs a pass it keeps: a `GLSLPROGRAM` (which
    /// devices run one is not measured), a program whose `#include_with_pragmas` files limit the
    /// devices or cannot be read ([`State::included_limits`]),
    /// or a `UsePass` of a project shader's pass that is one. A `UsePass` of a built-in shader's
    /// pass is taken as its SubShader is (run).
    fn pass_runs_unknown(&mut self, inputs: &Inputs, pass: &PassInfo, depth: u32) -> bool {
        if pass.glsl {
            return true;
        }
        if let Some(program) = &pass.program {
            return unread_pragmas(&program.code) && self.included_limits(inputs, pass, program);
        }
        let Some(target) = &pass.use_pass else {
            return false;
        };
        let Some((shader, name)) = target.rsplit_once('/') else {
            return true;
        };
        let found = self
            .project(inputs)
            .get(shader)
            .and_then(|lab| lab.declared_pass(name).cloned());
        match found {
            Some(found) if depth < 4 => self.pass_runs_unknown(inputs, &found, depth + 1),
            Some(_) => true,
            None => false,
        }
    }

    /// Whether the pragmas a program's `#include_with_pragmas` files give it (the preprocessed
    /// program's, active branches only) may limit the devices it runs on (`only_renderers`,
    /// `exclude_renderers`), which the renderer does not apply; also where they cannot be read.
    /// URP's shaders take keyword and target pragmas that way, which limit no device.
    fn included_limits(&mut self, inputs: &Inputs, pass: &PassInfo, program: &PassProgram) -> bool {
        let p = unbound_shaders::Program {
            file: program.file.clone(),
            source: program.code.clone(),
            cg: program.cg,
            light_mode: pass.states.tags.get("LightMode").cloned(),
        };
        let Ok(compiler) = self.compiler(inputs) else {
            return true;
        };
        let limits =
            |kind: Option<&str>| matches!(kind, Some("only_renderers" | "exclude_renderers"));
        // The program's own limits (in any branch) are applied by the renderer; more in the
        // preprocessed program came from the included files.
        let own = program
            .code
            .lines()
            .filter(|line| {
                line.trim_start()
                    .strip_prefix('#')
                    .map(str::trim_start)
                    .and_then(|rest| rest.strip_prefix("pragma"))
                    .filter(|rest| rest.starts_with(char::is_whitespace))
                    .is_some_and(|rest| limits(rest.split_whitespace().next()))
            })
            .count();
        match compiler.pragma_lines(&p) {
            Ok(pragmas) => {
                pragmas
                    .iter()
                    .filter(|pragma| limits(pragma.words.first().map(String::as_str)))
                    .count()
                    > own
            }
            Err(_) => true,
        }
    }

    /// Whether a `UsePass` names a project shader's pass the device does not run.
    fn use_pass_dropped(&mut self, inputs: &Inputs, target: &str) -> bool {
        let Some((shader, name)) = target.rsplit_once('/') else {
            return false;
        };
        self.project(inputs)
            .get(shader)
            .is_some_and(|lab| lab.drops_pass(name))
    }

    /// Whether every pass a runnable `UsePass` (project or built-in) expands to has an effective
    /// `LightMode` (including SubShader-inherited tags) dropped as a sibling of `dropped` under
    /// Unity 6000.0 rules.
    fn use_pass_dropped_as_sibling(
        &mut self,
        inputs: &Inputs,
        target: &str,
        dropped: &[PassInfo],
    ) -> bool {
        let Ok(entries) = self.use_pass_metas(inputs, target, 0) else {
            return false;
        };
        !entries.is_empty()
            && entries.iter().all(|entry| {
                unbound_app::shaderlab::pass_dropped_by_excluded_siblings(
                    dropped,
                    entry.effective_mode.as_deref(),
                )
            })
    }

    /// A project shader's own SubShaders: tags and passes (names and own tags as Unity stores
    /// them; a surface program stands for the passes Unity generates for it), their `LOD` and
    /// whether the device runs them (`runs`). The passes are the ones the device runs (a pass
    /// whose program excludes it, or a `UsePass` of such a pass, is not among them, as on the
    /// Editor's OpenGL Core device), and a SubShader the device runs no pass of is not among the
    /// SubShaders (tests/projects/graphicsgaps select.restricted.*, OpenGL Core and Vulkan) unless
    /// the device runs none of the shader's SubShaders (as a Fallback: all are kept, `runs` null,
    /// unmeasured); one
    /// whose passes have geometry or tessellation stages runs as the Editor's device runs them
    /// ([`unbound_app::shaderlab::SubShader::device_runs`]); `runs` is null where that is not
    /// known (unmeasured stages, [`State::pass_runs_unknown`], a SubShader left without passes by
    /// a dropped `UsePass`, which the renderer keeps).
    fn subshaders(&mut self, inputs: &Inputs, lab: &ShaderLab) -> Result<Vec<Value>, Unknown> {
        self.subshader_list(inputs, lab, false)
    }

    fn subshader_list(
        &mut self,
        inputs: &Inputs,
        lab: &ShaderLab,
        include_unsupported: bool,
    ) -> Result<Vec<Value>, Unknown> {
        let mut out = Vec::new();
        for sub in &lab.subshaders {
            // The device's shader drops SubShaders it runs none of the passes of
            // (tests/projects/graphicsgaps select.restricted.SelX/SelO.subshaderCount,
            // tests/projects/shadersubselection excluded.*); serialized own SubShaders keep them.
            if !include_unsupported && sub.unsupported {
                continue;
            }
            let mut passes = Vec::new();
            let mut surface_done = false;
            let mut kept = Vec::new();
            let mut dropped_use_pass_sibling = false;
            for pass in &sub.passes {
                match &pass.use_pass {
                    Some(target) if self.use_pass_dropped(inputs, target) => {}
                    Some(target)
                        if !include_unsupported
                            && inputs.rules.is_some()
                            && !sub.dropped.is_empty()
                            && self.use_pass_dropped_as_sibling(inputs, target, &sub.dropped) =>
                    {
                        dropped_use_pass_sibling = true;
                    }
                    _ => kept.push(pass),
                }
            }
            if !include_unsupported && dropped_use_pass_sibling {
                if kept.len() == 1 && kept[0].grab.is_some() {
                    kept.clear();
                }
                if kept.is_empty() {
                    continue;
                }
            }
            let mut runs = if sub.unsupported || (kept.is_empty() && !sub.passes.is_empty()) {
                None
            } else {
                sub.device_runs(unbound_runtime::graphics_device::get())
            };
            let listed: Vec<&PassInfo> = if include_unsupported || kept.is_empty() {
                sub.declared.iter().collect()
            } else {
                kept
            };
            for pass in listed {
                if runs == Some(true) && self.pass_runs_unknown(inputs, pass, 0) {
                    runs = None;
                }
                if let Some(program) = pass.program.as_ref().filter(|p| p.surface) {
                    let options = surface_options(&program.code);
                    if let Some(option) = options.iter().find(|o| o.as_str() != "noinstancing") {
                        return Err(Unknown::fixed(format!(
                            "surface shader option `{option}` is not measured"
                        )));
                    }
                    if !surface_done {
                        surface_done = true;
                        let surface_instancing = instancing(&program.code, true);
                        for generated in unbound_shaders::keywords::surface_passes(&options) {
                            let tags = one_tag("LightMode", generated.light_mode);
                            passes.push(pass_json(
                                generated.name,
                                &tags,
                                Err(Unknown::fixed("surface variant choices are not read")),
                                procedural_instancing(&program.code),
                                surface_instancing,
                                false,
                                None,
                                None,
                                None,
                            ));
                        }
                    }
                    continue;
                }
                let is_grab = pass.grab.is_some();
                // A UsePass's program is another shader's: not followed here for instancing.
                let procedural = match (&pass.use_pass, &pass.program) {
                    (None, Some(program)) => procedural_instancing(&program.code),
                    (None, None) => Some(false),
                    (Some(_), _) => None,
                };
                let pass_instancing = match (&pass.use_pass, &pass.program) {
                    (None, Some(program)) => instancing(&program.code, false),
                    (None, None) => Some(false),
                    (Some(_), _) => None,
                };
                if is_grab {
                    let tags = one_tag("LightMode", "GrabPass");
                    let (choices, stage_keywords, stages, source_code) =
                        self.pass_program_metadata_direct(inputs, pass);
                    passes.push(pass_json(
                        "",
                        &tags,
                        choices,
                        procedural,
                        pass_instancing,
                        true,
                        source_code.as_deref(),
                        stages,
                        stage_keywords,
                    ));
                } else if let Some(target) = &pass.use_pass {
                    let entries = self.use_pass_metas(inputs, target, 0)?;
                    let needs_builtin_programs = entries.iter().any(|e| e.pass.is_none());
                    let builtin_programs = if needs_builtin_programs {
                        Some(self.use_pass_programs(inputs, target, 0))
                    } else {
                        None
                    };
                    for (idx, entry) in entries.into_iter().enumerate() {
                        if !include_unsupported
                            && inputs.rules.is_some()
                            && !sub.dropped.is_empty()
                            && unbound_app::shaderlab::pass_dropped_by_excluded_siblings(
                                &sub.dropped,
                                entry.effective_mode.as_deref(),
                            )
                        {
                            continue;
                        }
                        let (choices, stage_keywords, stages, source_code) =
                            if let Some(resolved_pass) = &entry.pass {
                                self.pass_program_metadata_direct(inputs, resolved_pass)
                            } else {
                                match builtin_programs.as_ref() {
                                    Some(Ok(list)) => {
                                        match list.get(idx).or_else(|| list.first()) {
                                            Some(p) => self.pass_program_metadata_direct(inputs, p),
                                            None => (
                                                Err(Unknown::fixed(format!(
                                                    "its UsePass \"{target}\" names no pass"
                                                ))),
                                                None,
                                                None,
                                                None,
                                            ),
                                        }
                                    }
                                    Some(Err(u)) => (Err(u.clone()), None, None, None),
                                    None => unreachable!(),
                                }
                            };
                        passes.push(pass_json(
                            &entry.name,
                            &entry.tags,
                            choices,
                            procedural,
                            pass_instancing,
                            false,
                            source_code.as_deref(),
                            stages,
                            stage_keywords,
                        ));
                    }
                } else {
                    let tags =
                        canonical_tags_for_rules(pass.own_tags.iter(), inputs.rules.is_some());
                    let (choices, stage_keywords, stages, source_code) =
                        self.pass_program_metadata_direct(inputs, pass);
                    passes.push(pass_json(
                        &pass.name,
                        &tags,
                        choices,
                        procedural,
                        pass_instancing,
                        false,
                        source_code.as_deref(),
                        stages,
                        stage_keywords,
                    ));
                }
            }
            out.push(json!({
                "tags": tags_json(&canonical_tags_for_rules(sub.tags.iter(), inputs.rules.is_some())),
                "passes": passes,
                "lod": sub.lod,
                "runs": runs,
            }));
        }
        Ok(out)
    }

    /// Variant choices, per-stage keywords, declared shader stages, and source code of an
    /// already-resolved pass (not following `pass.use_pass`).
    fn pass_program_metadata_direct(
        &mut self,
        inputs: &Inputs,
        pass: &PassInfo,
    ) -> (
        Result<Vec<Vec<String>>, Unknown>,
        Option<Vec<(String, u8)>>,
        Option<u8>,
        Option<String>,
    ) {
        if pass.grab.is_some() {
            return (
                Err(Unknown::fixed("this pass's variant choices are not read")),
                Some(Vec::new()),
                Some(0),
                None,
            );
        }
        if pass.glsl {
            return (
                Err(Unknown::fixed("this pass's variant choices are not read")),
                None,
                None,
                None,
            );
        }
        let Some(program) = &pass.program else {
            return (
                Err(Unknown::fixed(
                    "fixed-function variant choices are not read",
                )),
                None,
                None,
                None,
            );
        };
        if program.surface {
            return (
                Err(Unknown::fixed("surface variant choices are not read")),
                None,
                None,
                None,
            );
        }
        let source_code = Some(program.code.clone());
        let p = unbound_shaders::Program {
            file: program.file.clone(),
            source: program.code.clone(),
            cg: program.cg,
            light_mode: pass.states.tags.get("LightMode").cloned(),
        };
        let compiler = match self.compiler(inputs) {
            Ok(c) => c,
            Err(u) => return (Err(u), None, None, source_code),
        };
        let pragmas = match compiler.pragma_lines(&p) {
            Ok(pr) => pr,
            Err(e) => {
                return (
                    Err(Unknown::fixed(format!(
                        "a pass's variant choices cannot be read: {e:#}"
                    ))),
                    None,
                    None,
                    source_code,
                );
            }
        };
        let stages = Some(stages_from_pragmas(&pragmas));
        let choices = unbound_shaders::keywords::variant_sets(&pragmas)
            .map_err(|e| Unknown::fixed(format!("{e:#}")));
        let stage_kws = unbound_shaders::keywords::pass_stage_keywords(&pragmas).ok();
        (choices, stage_kws, stages, source_code)
    }

    /// The keywords a project shader's own SubShaders declare, every declared pass's (the ones
    /// the device does not run included, as before passes were dropped; whether the space
    /// depends on the device is unmeasured) (an error: the space is unknown).
    fn keywords(&mut self, inputs: &Inputs, lab: &ShaderLab) -> Result<Vec<Declared>, Unknown> {
        let mut space = Space::shader();
        for sub in &lab.subshaders {
            let mut surface_done = false;
            for pass in &sub.declared {
                if pass.grab.is_some() {
                    continue;
                }
                let expanded_passes = match &pass.use_pass {
                    Some(target) => self.use_pass_programs(inputs, target, 0)?,
                    None => vec![pass.clone()],
                };
                for pass in expanded_passes {
                    if pass.glsl {
                        return Err(Unknown::fixed("a GLSLPROGRAM pass's keywords are not read"));
                    }
                    let Some(program) = &pass.program else {
                        if pass.states.fog_mode.is_some() {
                            return Err(Unknown::fixed(
                                "a fixed-function pass with explicit Fog Mode is not measured",
                            ));
                        }
                        if pass.states.fixed.lighting == Some(true) {
                            return Err(Unknown::fixed(
                                "a fixed-function pass with Lighting On is not measured",
                            ));
                        }
                        space.add_fixed_function();
                        continue;
                    };
                    if program.surface && surface_done {
                        continue;
                    }
                    let p = unbound_shaders::Program {
                        file: program.file.clone(),
                        source: program.code.clone(),
                        cg: program.cg,
                        light_mode: pass.states.tags.get("LightMode").cloned(),
                    };
                    let compiler = self.compiler(inputs)?;
                    let pragmas = compiler.pragma_lines(&p).map_err(|e| {
                        Unknown::fixed(format!(
                            "a pass's keyword declarations cannot be read: {e:#}"
                        ))
                    })?;
                    let added = if program.surface {
                        surface_done = true;
                        space.add_surface(&pragmas, &surface_options(&program.code))
                    } else {
                        space.add_program(&pragmas)
                    };
                    added.map_err(|e| Unknown::fixed(format!("{e:#}")))?;
                }
            }
        }
        Ok(space.keywords)
    }

    fn compute_keywords(&mut self, inputs: &Inputs, file: &str) -> Result<Vec<Declared>, Unknown> {
        if inputs.rules.is_none() {
            return Err(Unknown::fixed(format!(
                "keyword spaces of compute shaders are not measured for Unity {}",
                inputs.release
            )));
        }
        let source = std::fs::read_to_string(file)
            .map_err(|e| Unknown::transient(format!("it cannot be read: {e}")))?;
        let program = unbound_shaders::compute::ComputeProgram {
            file: Path::new(file).to_path_buf(),
            source,
        };
        let compiler = self.compiler(inputs)?;
        compiler
            .compute_keywords(&program)
            .map_err(|e| Unknown::fixed(format!("its keyword declarations cannot be read: {e:#}")))
    }
}

struct ResolvedUsePass {
    name: String,
    tags: Vec<(String, String)>,
    effective_mode: Option<String>,
    /// Exact project `PassInfo` when resolved from a project shader; `None` when resolved from
    /// Unity's serialized built-in declarations (whose source program is loaded lazily).
    pass: Option<PassInfo>,
}

fn pass_effective_light_mode(pass: &PassInfo) -> Option<String> {
    pass.states
        .tags
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("LightMode"))
        .map(|(_, v)| v.clone())
}

/// A surface program's `#pragma surface` options: the words after its function and lighting
/// model (ignoring `//` and `/* ... */` comments).
fn surface_options(code: &str) -> Vec<String> {
    surface_options_stripped(&blank_comments(code))
}

fn surface_options_stripped(stripped: &str) -> Vec<String> {
    stripped
        .lines()
        .find_map(|line| {
            let rest = line.trim().strip_prefix('#')?.trim_start();
            let mut words = rest.split_whitespace();
            if words.next()? != "pragma" || words.next()? != "surface" {
                return None;
            }
            Some(words.skip(2).map(String::from).collect())
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
