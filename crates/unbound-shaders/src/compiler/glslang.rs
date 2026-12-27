use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::StageSpvKey;
use super::fxc_decls::{fxc_compatible_detail, is_ident_byte};
use crate::{
    Context, Path, Result, ShaderCompiler, anyhow, inout_parameters, matrix_casts, scopes, spirv,
    truncating_overloads,
};

fn build_compile_options(
    opengl_spv: bool,
    suppress_warnings: bool,
) -> Result<shaderc::CompileOptions<'static>> {
    let mut o = shaderc::CompileOptions::new().context("glslang options")?;
    o.set_source_language(shaderc::SourceLanguage::HLSL);
    o.set_auto_bind_uniforms(true);
    o.set_auto_map_locations(true);
    o.set_hlsl_functionality1(true);
    o.set_hlsl_io_mapping(true);
    // Names survive (textures and uniforms are matched by name); drivers optimize anyway.
    o.set_optimization_level(shaderc::OptimizationLevel::Zero);
    if opengl_spv {
        o.set_target_env(
            shaderc::TargetEnv::OpenGL,
            shaderc::EnvVersion::OpenGL4_5 as u32,
        );
        o.set_auto_combined_image_sampler(true);
    } else {
        o.set_target_env(
            shaderc::TargetEnv::Vulkan,
            shaderc::EnvVersion::Vulkan1_1 as u32,
        );
    }
    if suppress_warnings {
        o.set_suppress_warnings();
    }
    Ok(o)
}

impl ShaderCompiler {
    pub(crate) fn glslang(
        &self,
        source: &str,
        kind: shaderc::ShaderKind,
        entry: &str,
        file: &Path,
    ) -> Result<Arc<Vec<u32>>> {
        self.glslang_stage(source, kind, entry, file, false)
    }

    /// Compiles HLSL `src` to SPIR-V words, disambiguating any top-level helper overload that
    /// shares `entry`'s bare name (which otherwise causes glslang's `HlslParseContext` to mark
    /// multiple functions as entry points and fail silently in `mapIO()` with `0 compilation
    /// errors`). When disambiguated, the compiled SPIR-V `OpEntryPoint` (and `OpName`) is
    /// restored to `entry`.
    fn compile_hlsl_to_spirv(
        &self,
        src: &str,
        kind: shaderc::ShaderKind,
        name: &str,
        entry: &str,
        opts: &shaderc::CompileOptions<'_>,
    ) -> std::result::Result<Vec<u32>, shaderc::Error> {
        let disambiguated = disambiguate_entry_point(src, kind, entry);
        let (effective_src, effective_entry): (&str, &str) = match disambiguated.as_ref() {
            Some((rewritten, alias)) => (rewritten.as_str(), alias.as_str()),
            None => (src, entry),
        };
        let artifact = self.compiler.compile_into_spirv(
            effective_src,
            kind,
            name,
            effective_entry,
            Some(opts),
        )?;
        let words = artifact.as_binary();
        if let Some((_, alias)) = disambiguated.as_ref()
            && let Ok(patched) = restore_spirv_entry_name(words, alias, entry)
        {
            return Ok(patched);
        }
        Ok(words.to_vec())
    }

    /// Formats a `shaderc::Error`, enriching glslang's silent `0 compilation errors` rejections
    /// (such as a missing entry point whose warning was suppressed, duplicate entry points, or
    /// recursion rejected by `mapIO()`) so callers never receive an empty diagnostic.
    fn describe_shaderc_error(
        &self,
        src: &str,
        kind: shaderc::ShaderKind,
        name: &str,
        entry: &str,
        opengl_spv: bool,
        err: &shaderc::Error,
    ) -> String {
        if !is_silent_zero_error(err) {
            return err.to_string();
        }
        let disambiguated = disambiguate_entry_point(src, kind, entry);
        let (effective_src, effective_entry): (&str, &str) = match disambiguated.as_ref() {
            Some((rewritten, alias)) => (rewritten.as_str(), alias.as_str()),
            None => (src, entry),
        };
        if let Ok(warn_opts) = build_compile_options(opengl_spv, false)
            && let Err(warn_err) = self
                .compiler
                .compile_into_spirv(effective_src, kind, name, effective_entry, Some(&warn_opts))
        {
            let detail = match &warn_err {
                shaderc::Error::CompilationError(_, msg)
                | shaderc::Error::InternalError(msg)
                | shaderc::Error::InvalidStage(msg)
                | shaderc::Error::InvalidAssembly(msg) => msg.trim(),
                _ => "",
            };
            if !detail.is_empty() {
                return format!("glslang rejected stage for entry point `{entry}`: {detail}");
            }
        }
        let defs = find_top_level_entry_defs(src, entry);
        match defs.len() {
            0 => format!(
                "glslang rejected stage without emitting errors: entry point `{entry}` was not found"
            ),
            n if n > 1 => format!(
                "glslang rejected stage without emitting errors: {n} top-level definitions share entry point name `{entry}`"
            ),
            _ => format!(
                "glslang rejected stage during linking/IO mapping without emitting error diagnostics for entry point `{entry}`"
            ),
        }
    }

    pub(super) fn glslang_stage(
        &self,
        source: &str,
        kind: shaderc::ShaderKind,
        entry: &str,
        file: &Path,
        opengl_spv: bool,
    ) -> Result<Arc<Vec<u32>>> {
        let source = source.trim_start_matches('\u{feff}');
        let stage_key = StageSpvKey::new(kind, opengl_spv, entry, source);
        if let Some(cached) = self.shared.get_stage_spv(&stage_key) {
            return Ok(cached);
        }
        self.shared.record_glslang_run();
        let o = build_compile_options(opengl_spv, true)?;
        // Before either compile: glslang folds an integer literal cast to a float matrix into
        // another constant from one compile to the next ([`matrix_casts`]).
        let source_cow = matrix_casts::matrix_literal_casts(source);
        let source = source_cow.as_ref();
        let name = file
            .file_name()
            .map_or("shader".into(), |n| n.to_string_lossy().to_string());
        // Macros expanded once: skip shaderc's C++ preprocessor when our preprocessor already
        // stripped comments, line continuations, and non-`#pragma` directives.
        let did_shaderc_preprocess = needs_shaderc_preprocess(source);
        let expanded: Cow<'_, str> = if did_shaderc_preprocess {
            Cow::Owned(
                self.compiler
                    .preprocess(source, &name, entry, Some(&o))
                    .map_err(|e| anyhow!("{}: {e}", stage_name(kind)))?
                    .as_text(),
            )
        } else {
            Cow::Borrowed(source)
        };
        // The rewrite with the first scope of `inout` parameters, then, for a program glslang
        // still rejects, with the second ([`inout_parameters::Scope`]): a program that compiles
        // with the first compiles as it did before the second existed. When glslang reports a
        // missing overload for a user-defined function, retry with truncating wrapper overloads
        // ([`truncating_overloads`]) before failing.
        let compile_with_truncation = |src: &str, err: &shaderc::Error| {
            let missing = truncating_overloads::missing_overload_names(&err.to_string());
            if missing.is_empty() {
                return None;
            }
            let widened = truncating_overloads::add_truncating_overloads(src, &missing);
            if widened == src {
                return None;
            }
            self.compile_hlsl_to_spirv(&widened, kind, &name, entry, &o)
                .ok()
        };
        let handle_fixed_error = |fixed: &str, e: shaderc::Error| -> Result<Vec<u32>> {
            if let Some(words) = compile_with_truncation(fixed, &e) {
                return Ok(words);
            }
            let all = fxc_compatible_detail(&expanded, inout_parameters::Scope::All).text;
            if all.as_ref() == fixed {
                dump_failed(fixed, &name, kind);
                let msg = self.describe_shaderc_error(fixed, kind, &name, entry, opengl_spv, &e);
                return Err(anyhow!("{}: {msg}", stage_name(kind)));
            }
            self.compile_hlsl_to_spirv(&all, kind, &name, entry, &o)
                .or_else(|retried| {
                    if let Some(words) = compile_with_truncation(&all, &retried) {
                        return Ok(words);
                    }
                    dump_failed(fixed, &name, kind);
                    dump_failed(&all, &format!("{name}.inout"), kind);
                    let first_msg =
                        self.describe_shaderc_error(fixed, kind, &name, entry, opengl_spv, &e);
                    let retry_msg = self.describe_shaderc_error(
                        &all, kind, &name, entry, opengl_spv, &retried,
                    );
                    Err(anyhow!(
                        "{}: {first_msg}; with every scalar and vector `inout` parameter split: {retry_msg}",
                        stage_name(kind)
                    ))
                })
        };
        let fixed_bools = fxc_compatible_detail(&expanded, inout_parameters::Scope::Bools);
        let fixed_is_same_as_source =
            !did_shaderc_preprocess && matches!(fixed_bools.text, Cow::Borrowed(_));
        let prefer_fixed = fixed_bools.must_rewrite || fixed_bools.has_rw_texture_member;
        let words = if fixed_bools.crashes {
            self.compile_hlsl_to_spirv(&fixed_bools.text, kind, &name, entry, &o)
                .or_else(|e| handle_fixed_error(&fixed_bools.text, e))?
        } else if prefer_fixed {
            match self
                .compile_hlsl_to_spirv(&fixed_bools.text, kind, &name, entry, &o)
                .or_else(|e| handle_fixed_error(&fixed_bools.text, e))
            {
                Ok(words) => words,
                Err(fixed_err) => self
                    .compile_hlsl_to_spirv(source, kind, &name, entry, &o)
                    .map_err(|_| fixed_err)?,
            }
        } else if fixed_is_same_as_source {
            self.compile_hlsl_to_spirv(source, kind, &name, entry, &o)
                .or_else(|e| handle_fixed_error(source, e))?
        } else {
            match self.compile_hlsl_to_spirv(source, kind, &name, entry, &o) {
                Ok(words) => words,
                // Code FXC (Unity's compiler) accepts and glslang does not: compile again with
                // the macros expanded and those constructs rewritten.
                Err(_) => self
                    .compile_hlsl_to_spirv(&fixed_bools.text, kind, &name, entry, &o)
                    .or_else(|e| handle_fixed_error(&fixed_bools.text, e))?,
            }
        };
        let spv = Arc::new(words);
        self.shared.insert_stage_spv(stage_key, spv.clone());
        Ok(spv)
    }
}

fn is_silent_zero_error(err: &shaderc::Error) -> bool {
    matches!(err, shaderc::Error::CompilationError(0, msg) if msg.trim().is_empty())
}

struct EntryDefCandidate {
    name_start: usize,
    name_end: usize,
    has_numthreads: bool,
    has_stage_attr: bool,
    is_void_return: bool,
    has_return_semantic: bool,
    has_sv_param_semantic: bool,
    has_any_semantic: bool,
    has_struct_return_semantic: bool,
    has_struct_param_semantic: bool,
    has_struct_sv_param_semantic: bool,
}

/// Scans top-level (`depth == 0`) function definitions whose name equals `entry`, along with
/// top-level struct definitions carrying HLSL semantics (so entry points whose semantics live
/// inside their return or parameter structs, such as `struct FragOut { float4 c : SV_Target; };
/// FragOut frag(Varyings i)`, are distinguished from helper overloads).
fn find_top_level_entry_defs(source: &str, entry: &str) -> Vec<EntryDefCandidate> {
    if entry.is_empty() || !source.contains(entry) {
        return Vec::new();
    }
    let toks = scopes::tokens(source);
    let mut defs = Vec::new();
    let mut semantic_structs: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut sv_semantic_structs: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut k = 0usize;
    while k < toks.len() {
        if toks[k].depth != 0 {
            k += 1;
            continue;
        }
        let s = scopes::text(source, &toks[k]);
        if matches!(s, "struct" | "cbuffer" | "tbuffer") {
            let is_struct = s == "struct";
            let struct_name = if is_struct {
                toks.get(k + 1)
                    .filter(|t| t.kind == scopes::Kind::Word)
                    .map(|t| scopes::text(source, t))
            } else {
                None
            };
            let mut j = k + 1;
            while j < toks.len()
                && !(toks[j].depth == 0 && matches!(scopes::text(source, &toks[j]), "{" | ";"))
            {
                j += 1;
            }
            if j < toks.len() && scopes::text(source, &toks[j]) == "{" {
                if let Some(body_close) = scopes::matching(source, &toks, j) {
                    if let Some(sname) = struct_name {
                        let mut has_sem = false;
                        let mut has_sv = false;
                        for t in j + 1..body_close {
                            if toks[t].depth == 1 {
                                let w = scopes::text(source, &toks[t]);
                                if w == ":"
                                    && let Some(sem) = toks.get(t + 1)
                                    && sem.kind == scopes::Kind::Word
                                {
                                    has_sem = true;
                                    if scopes::text(source, sem)
                                        .get(..3)
                                        .is_some_and(|p| p.eq_ignore_ascii_case("SV_"))
                                    {
                                        has_sv = true;
                                    }
                                } else if toks[t].kind == scopes::Kind::Word {
                                    if semantic_structs.contains(w) {
                                        has_sem = true;
                                    }
                                    if sv_semantic_structs.contains(w) {
                                        has_sv = true;
                                    }
                                }
                            }
                        }
                        if has_sem {
                            semantic_structs.insert(sname);
                        }
                        if has_sv {
                            sv_semantic_structs.insert(sname);
                        }
                    }
                    k = body_close + 1;
                } else {
                    k = j + 1;
                }
            } else {
                k = (j + 1).min(toks.len());
            }
            continue;
        }
        // Look for `[attrs...] ret_type entry ( params ) [: sem] { ... }`.
        if toks[k].kind == scopes::Kind::Word
            && s == entry
            && k >= 1
            && (toks[k - 1].kind == scopes::Kind::Word || scopes::text(source, &toks[k - 1]) == ">")
            && k + 1 < toks.len()
            && scopes::text(source, &toks[k + 1]) == "("
            && let Some(close) = scopes::matching(source, &toks, k + 1)
        {
            let mut after = close + 1;
            let mut has_return_semantic = false;
            while after < toks.len()
                && !(toks[after].depth == 0
                    && matches!(scopes::text(source, &toks[after]), "{" | ";" | "=" | "("))
            {
                if scopes::text(source, &toks[after]) == ":" {
                    has_return_semantic = true;
                }
                after += 1;
            }
            if after < toks.len()
                && scopes::text(source, &toks[after]) == "{"
                && let Some(body_close) = scopes::matching(source, &toks, after)
            {
                let item_tok = scopes::item_start(source, &toks, k, 0);
                let mut has_numthreads = false;
                let mut has_stage_attr = false;
                let mut at = item_tok;
                while at < k {
                    if scopes::text(source, &toks[at]) == "["
                        && let Some(attr_close) = scopes::matching(source, &toks, at)
                        && attr_close < k
                    {
                        if let Some(attr_tok) = toks.get(at + 1)
                            && attr_tok.kind == scopes::Kind::Word
                        {
                            let attr_name = scopes::text(source, attr_tok);
                            if attr_name.eq_ignore_ascii_case("numthreads") {
                                has_numthreads = true;
                            } else if attr_name.eq_ignore_ascii_case("domain")
                                || attr_name.eq_ignore_ascii_case("outputtopology")
                                || attr_name.eq_ignore_ascii_case("maxvertexcount")
                                || attr_name.eq_ignore_ascii_case("partitioning")
                                || attr_name.eq_ignore_ascii_case("patchconstantfunc")
                                || attr_name.eq_ignore_ascii_case("outputcontrolpoints")
                            {
                                has_stage_attr = true;
                            }
                        }
                        at = attr_close + 1;
                    } else {
                        at += 1;
                    }
                }
                let ret_word = scopes::text(source, &toks[k - 1]);
                let is_void_return = ret_word == "void";
                let has_struct_return_semantic =
                    toks[k - 1].kind == scopes::Kind::Word && semantic_structs.contains(ret_word);

                let mut has_sv_param_semantic = false;
                let mut has_param_semantic = false;
                let mut has_struct_param_semantic = false;
                let mut has_struct_sv_param_semantic = false;
                let mut at_param_type = true;
                let mut angle_depth = 0usize;
                for t in k + 2..close {
                    let tw = scopes::text(source, &toks[t]);
                    if tw == ":" {
                        has_param_semantic = true;
                        at_param_type = false;
                        if let Some(sem) = toks.get(t + 1)
                            && scopes::text(source, sem)
                                .get(..3)
                                .is_some_and(|p| p.eq_ignore_ascii_case("SV_"))
                        {
                            has_sv_param_semantic = true;
                        }
                    } else if tw == "," && angle_depth == 0 {
                        at_param_type = true;
                    } else if tw == "<" {
                        angle_depth += 1;
                    } else if tw == ">" {
                        angle_depth = angle_depth.saturating_sub(1);
                    } else if toks[t].kind == scopes::Kind::Word
                        && (at_param_type || angle_depth > 0)
                    {
                        if matches!(
                            tw,
                            "in" | "out"
                                | "inout"
                                | "uniform"
                                | "const"
                                | "nointerpolation"
                                | "linear"
                                | "centroid"
                                | "noperspective"
                                | "sample"
                                | "precise"
                                | "point"
                                | "line"
                                | "triangle"
                                | "lineadj"
                                | "triangleadj"
                        ) {
                            continue;
                        }
                        if semantic_structs.contains(tw) {
                            has_struct_param_semantic = true;
                        }
                        if sv_semantic_structs.contains(tw) {
                            has_struct_sv_param_semantic = true;
                        }
                        if angle_depth == 0 {
                            at_param_type = false;
                        }
                    }
                }

                defs.push(EntryDefCandidate {
                    name_start: toks[k].start,
                    name_end: toks[k].end,
                    has_numthreads,
                    has_stage_attr,
                    is_void_return,
                    has_return_semantic,
                    has_sv_param_semantic,
                    has_any_semantic: has_return_semantic || has_param_semantic,
                    has_struct_return_semantic,
                    has_struct_param_semantic,
                    has_struct_sv_param_semantic,
                });
                k = body_close + 1;
                continue;
            }
        }
        k += 1;
    }
    defs
}

/// Zero-allocation pre-filter: returns `true` only when `entry` appears at least twice as a
/// whole identifier immediately followed by optional whitespace and `(`. Prevents full-file
/// tokenization on the 99.9% of shaders that have no entry-point overload collision.
fn has_two_entry_call_heads(source: &str, entry: &str) -> bool {
    if entry.is_empty() {
        return false;
    }
    let bytes = source.as_bytes();
    let elen = entry.len();
    let mut hits = 0usize;
    for (pos, _) in source.match_indices(entry) {
        if pos > 0 && is_ident_byte(bytes[pos - 1]) {
            continue;
        }
        let after = pos + elen;
        if after < bytes.len() && is_ident_byte(bytes[after]) {
            continue;
        }
        let mut j = after;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'(' {
            hits += 1;
            if hits >= 2 {
                return true;
            }
        }
    }
    false
}

/// When `source` defines both an entry point and one or more top-level helper overloads sharing
/// `entry`'s bare name, renames ONLY the unique entry-point definition to a fresh alias so
/// glslang does not mark every overload as an entry point and fail silently in `mapIO()`.
fn disambiguate_entry_point(
    source: &str,
    kind: shaderc::ShaderKind,
    entry: &str,
) -> Option<(String, String)> {
    // Fast path: fewer than two whole-identifier `entry(` occurrences in source.
    if !has_two_entry_call_heads(source, entry) {
        return None;
    }
    let defs = find_top_level_entry_defs(source, entry);
    if defs.len() < 2 {
        return None;
    }

    let pick_unique = |pred: &dyn Fn(&EntryDefCandidate) -> bool| -> Option<usize> {
        let mut found = None;
        for (i, d) in defs.iter().enumerate() {
            if pred(d) {
                if found.is_some() {
                    return None;
                }
                found = Some(i);
            }
        }
        found
    };

    let chosen_idx = match kind {
        shaderc::ShaderKind::Compute => pick_unique(&|d| d.has_numthreads).or_else(|| {
            pick_unique(&|d| {
                d.is_void_return && (d.has_sv_param_semantic || d.has_struct_sv_param_semantic)
            })
        }),
        shaderc::ShaderKind::Geometry
        | shaderc::ShaderKind::TessControl
        | shaderc::ShaderKind::TessEvaluation => pick_unique(&|d| d.has_stage_attr)
            .or_else(|| pick_unique(&|d| d.has_any_semantic))
            .or_else(|| {
                pick_unique(&|d| {
                    d.has_any_semantic || d.has_struct_return_semantic || d.has_struct_param_semantic
                })
            }),
        _ => pick_unique(&|d| d.has_any_semantic)
            .or_else(|| pick_unique(&|d| d.has_return_semantic || d.has_struct_return_semantic))
            .or_else(|| {
                pick_unique(&|d| {
                    d.has_any_semantic || d.has_struct_return_semantic || d.has_struct_param_semantic
                })
            }),
    }?;

    let mut alias = format!("__unbound_ep_{entry}");
    let mut suffix = 1usize;
    while source.contains(&alias) {
        alias = format!("__unbound_ep_{entry}_{suffix}");
        suffix += 1;
    }

    let chosen = &defs[chosen_idx];
    let mut rewritten = String::with_capacity(source.len() + alias.len());
    rewritten.push_str(&source[..chosen.name_start]);
    rewritten.push_str(&alias);
    rewritten.push_str(&source[chosen.name_end..]);
    Some((rewritten, alias))
}

/// Restores `OpEntryPoint`'s name (and its function's `OpName`) from `alias` back to `orig_entry`.
fn restore_spirv_entry_name(words: &[u32], alias: &str, orig_entry: &str) -> Result<Vec<u32>> {
    spirv::validate_header(words)?;
    let mut ep_func_id = None;
    for inst in spirv::iter_instructions(words)? {
        let inst = inst?;
        if let Some(ep) = inst.as_entry_point()
            && ep.name == alias
        {
            ep_func_id = Some(ep.function_id);
            break;
        }
    }
    let Some(ep_func_id) = ep_func_id else {
        return Ok(words.to_vec());
    };

    let mut out = Vec::with_capacity(words.len());
    out.extend_from_slice(&words[..spirv::HEADER_WORDS]);
    for inst in spirv::iter_instructions(words)? {
        let inst = inst?;
        if let Some(ep) = inst.as_entry_point()
            && ep.name == alias
        {
            let start = out.len();
            out.push(0);
            out.push(ep.execution_model);
            out.push(ep.function_id);
            spirv::encode_string_words(orig_entry, &mut out);
            out.extend_from_slice(ep.interface);
            let count = out.len() - start;
            out[start] = spirv::encode_header(count, spirv::op::ENTRY_POINT);
        } else if let Some((id, name)) = inst.as_name()
            && id == ep_func_id
            && name == alias
        {
            spirv::push_name_instruction(id, orig_entry, &mut out);
        } else {
            out.extend_from_slice(inst.slice());
        }
    }
    Ok(out)
}

/// The UAV registers a program declares (`name : register(uN)`), by name: glslang's bindings do
/// not tell a declared register from one it assigned.
pub(crate) fn uav_registers(source: &str) -> HashMap<String, u32> {
    let mut found = HashMap::new();
    for (at, _) in source.match_indices("register") {
        let before = source[..at].trim_end();
        let Some(before) = before.strip_suffix(':') else {
            continue;
        };
        let before = before.trim_end();
        let start = before
            .char_indices()
            .rev()
            .find(|&(_, c)| !(c.is_ascii_alphanumeric() || c == '_'))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let name = &before[start..];
        let after = source[at + "register".len()..].trim_start();
        let Some(after) = after.strip_prefix('(') else {
            continue;
        };
        let Some(digits) = after.trim_start().strip_prefix('u') else {
            continue;
        };
        let end = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        if let (false, Ok(register)) = (name.is_empty(), digits[..end].parse()) {
            found.insert(name.to_string(), register);
        }
    }
    found
}

/// With `UNBOUND_SHADER_DUMP` set to a directory, writes a program glslang rejected there (the
/// error lines number it).
fn dump_failed(source: &str, name: &str, kind: shaderc::ShaderKind) {
    let Some(dir) = std::env::var_os("UNBOUND_SHADER_DUMP") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!(
        "{name}.{}.hlsl",
        stage_name(kind).replace(' ', "-")
    ));
    if std::fs::write(&path, source).is_ok() {
        tracing::info!("wrote the failed program to {}", path.display());
    }
}

/// Whether `source` still contains comments, line continuations, or preprocessor directives
/// other than `#pragma` (such as raw HLSL passed directly in tests) and therefore needs
/// shaderc's C++ preprocessor before FXC-compatibility rewrites.
pub(crate) fn needs_shaderc_preprocess(source: &str) -> bool {
    if source.contains("__LINE__")
        || source.contains("__FILE__")
        || source.contains("__VERSION__")
        || source.contains("GL_")
    {
        return true;
    }
    let bytes = source.as_bytes();
    let mut line_start = true;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line_start = true;
            i += 1;
            continue;
        }
        if b == b'\\' && matches!(bytes.get(i + 1), Some(b'\n' | b'\r')) {
            return true;
        }
        if b == b'/' && matches!(bytes.get(i + 1), Some(b'/' | b'*')) {
            return true;
        }
        if line_start {
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if bytes[i..].starts_with(b"\xEF\xBB\xBF") {
                i += 3;
                continue;
            }
            line_start = false;
            if b == b'#' {
                let rest = source[i + 1..].trim_start_matches([' ', '\t']);
                let is_pragma = rest
                    .strip_prefix("pragma")
                    .is_some_and(|after| after.is_empty() || !is_ident_byte(after.as_bytes()[0]));
                if !is_pragma {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

fn stage_name(kind: shaderc::ShaderKind) -> &'static str {
    match kind {
        shaderc::ShaderKind::Vertex => "vertex program",
        shaderc::ShaderKind::TessControl => "hull program",
        shaderc::ShaderKind::TessEvaluation => "domain program",
        shaderc::ShaderKind::Geometry => "geometry program",
        shaderc::ShaderKind::Compute => "compute program",
        _ => "fragment program",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disambiguate_ignores_numthreads_in_comment_above_helper_overload() {
        let src = r#"
// [numthreads(64, 1, 1)] mentioned in a comment above helper overload
float4 Project(float4 a, float4 b) {
    return a + b;
}

[numthreads(64, 1, 1)]
void Project(uint3 id : SV_DispatchThreadID) {
    float4 v = Project(float4(1, 0, 0, 0), float4(0, 1, 0, 0));
}
"#;
        let (rewritten, active_entry) =
            disambiguate_entry_point(src, shaderc::ShaderKind::Compute, "Project")
                .expect("rewrite");
        assert_eq!(active_entry, "__unbound_ep_Project");
        // Helper keeps original name; only the real `[numthreads]` entry point is renamed.
        assert!(rewritten.contains("float4 Project(float4 a, float4 b)"));
        assert!(rewritten.contains("void __unbound_ep_Project(uint3 id : SV_DispatchThreadID)"));
    }

    #[test]
    fn disambiguate_fast_path_skips_single_entry_shader() {
        let src = r#"
[numthreads(64, 1, 1)]
void CSMain(uint3 id : SV_DispatchThreadID) {}
"#;
        assert!(disambiguate_entry_point(src, shaderc::ShaderKind::Compute, "CSMain").is_none());
    }

    #[test]
    fn disambiguate_picks_struct_return_fragment_entry_over_helper_overload() {
        let src = r#"
struct Varyings {
    float4 positionCS : SV_POSITION;
    float2 uv : TEXCOORD0;
};
struct FragOut {
    float4 color : SV_Target;
};
float4 frag(Varyings input, float scale) {
    return float4(input.uv * scale, 0.0, 1.0);
}
FragOut frag(Varyings input) {
    FragOut o;
    o.color = frag(input, 2.0);
    return o;
}
"#;
        let (rewritten, alias) =
            disambiguate_entry_point(src, shaderc::ShaderKind::Fragment, "frag")
                .expect("struct-return fragment entry must be disambiguated");
        assert_eq!(alias, "__unbound_ep_frag");
        assert!(rewritten.contains("float4 frag(Varyings input, float scale)"));
        assert!(rewritten.contains("FragOut __unbound_ep_frag(Varyings input)"));
    }

    #[test]
    fn disambiguate_picks_struct_sv_param_compute_entry_over_helper_overload() {
        let src = r#"
struct CSInput {
    uint3 id : SV_DispatchThreadID;
};
float4 CSMain(float x) {
    return float4(x, 0, 0, 1);
}
void CSMain(CSInput i) {
    float4 v = CSMain((float)i.id.x);
}
"#;
        let (rewritten, alias) =
            disambiguate_entry_point(src, shaderc::ShaderKind::Compute, "CSMain")
                .expect("struct-SV-param compute entry must be disambiguated");
        assert_eq!(alias, "__unbound_ep_CSMain");
        assert!(rewritten.contains("float4 CSMain(float x)"));
        assert!(rewritten.contains("void __unbound_ep_CSMain(CSInput i)"));
    }
}
