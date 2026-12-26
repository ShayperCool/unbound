use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::StageSpvKey;
use super::fxc_decls::{fxc_compatible_detail, is_ident_byte};
use crate::{
    Context, Path, Result, ShaderCompiler, anyhow, inout_parameters, matrix_casts,
    truncating_overloads,
};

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
        o.set_suppress_warnings();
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
        let expanded: std::borrow::Cow<'_, str> = if did_shaderc_preprocess {
            std::borrow::Cow::Owned(
                self.compiler
                    .preprocess(source, &name, entry, Some(&o))
                    .map_err(|e| anyhow!("{}: {e}", stage_name(kind)))?
                    .as_text(),
            )
        } else {
            std::borrow::Cow::Borrowed(source)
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
            self.compiler
                .compile_into_spirv(&widened, kind, &name, entry, Some(&o))
                .ok()
        };
        let handle_fixed_error =
            |fixed: &str, e: shaderc::Error| -> Result<shaderc::CompilationArtifact> {
                if let Some(artifact) = compile_with_truncation(fixed, &e) {
                    return Ok(artifact);
                }
                let all = fxc_compatible_detail(&expanded, inout_parameters::Scope::All).text;
                if all.as_ref() == fixed {
                    dump_failed(fixed, &name, kind);
                    return Err(anyhow!("{}: {e}", stage_name(kind)));
                }
                self.compiler
                .compile_into_spirv(&all, kind, &name, entry, Some(&o))
                .or_else(|retried| {
                    if let Some(artifact) = compile_with_truncation(&all, &retried) {
                        return Ok(artifact);
                    }
                    dump_failed(fixed, &name, kind);
                    dump_failed(&all, &format!("{name}.inout"), kind);
                    Err(anyhow!(
                        "{}: {e}; with every scalar and vector `inout` parameter split: {retried}",
                        stage_name(kind)
                    ))
                })
            };
        let fixed_bools = fxc_compatible_detail(&expanded, inout_parameters::Scope::Bools);
        let fixed_is_same_as_source =
            !did_shaderc_preprocess && matches!(fixed_bools.text, std::borrow::Cow::Borrowed(_));
        let prefer_fixed = fixed_bools.must_rewrite || fixed_bools.has_rw_texture_member;
        let artifact = if fixed_bools.crashes {
            self.compiler
                .compile_into_spirv(&fixed_bools.text, kind, &name, entry, Some(&o))
                .or_else(|e| handle_fixed_error(&fixed_bools.text, e))?
        } else if prefer_fixed {
            match self
                .compiler
                .compile_into_spirv(&fixed_bools.text, kind, &name, entry, Some(&o))
                .or_else(|e| handle_fixed_error(&fixed_bools.text, e))
            {
                Ok(artifact) => artifact,
                Err(fixed_err) => self
                    .compiler
                    .compile_into_spirv(source, kind, &name, entry, Some(&o))
                    .map_err(|_| fixed_err)?,
            }
        } else if fixed_is_same_as_source {
            self.compiler
                .compile_into_spirv(source, kind, &name, entry, Some(&o))
                .or_else(|e| handle_fixed_error(source, e))?
        } else {
            match self
                .compiler
                .compile_into_spirv(source, kind, &name, entry, Some(&o))
            {
                Ok(artifact) => artifact,
                // Code FXC (Unity's compiler) accepts and glslang does not: compile again with
                // the macros expanded and those constructs rewritten.
                Err(_) => self
                    .compiler
                    .compile_into_spirv(&fixed_bools.text, kind, &name, entry, Some(&o))
                    .or_else(|e| handle_fixed_error(&fixed_bools.text, e))?,
            }
        };
        let spv = Arc::new(artifact.as_binary().to_vec());
        self.shared.insert_stage_spv(stage_key, spv.clone());
        Ok(spv)
    }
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
