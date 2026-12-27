use super::preprocess::{PRECISION_TYPES, SAMPLERS, dynamic_branch_preamble_lines};
use crate::{Diagnostic, Program, ShaderCompiler, compute, targets};

impl ShaderCompiler {
    /// Collects compiler diagnostics (unrecognized `#pragma` warnings and preprocess/HLSL compile
    /// errors) for a shader pass's default variant without running naga translation or disk caching.
    pub fn check_program(&mut self, program: &Program, linear: bool) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        let discovered = match self.discover_output(program, linear) {
            Ok(pp) => pp,
            Err(e) => {
                let text = format!("{e:#}");
                let line = self.extract_preprocess_line(&text, &program.source, program.cg, 0);
                out.push(Diagnostic {
                    message: first_line(&text),
                    details: text,
                    line,
                    is_warning: false,
                });
                return out;
            }
        };
        let preamble = self.source_preamble_lines(program.cg);
        for (raw_line, words) in &discovered.top_pragmas {
            let Some(directive) = words.first().map(String::as_str) else {
                continue;
            };
            if !is_known_unity_pragma(directive) {
                out.push(Diagnostic {
                    message: format!("Unrecognized #pragma directive: {directive}"),
                    details: String::new(),
                    line: raw_line.saturating_sub(preamble).max(1),
                    is_warning: true,
                });
            }
        }
        let key = (program.content_hash(), linear);
        let pragmas = if let Some(p) = self.pragmas.get(&key) {
            p.clone()
        } else {
            match self.finish_pragmas(key, program, linear, &discovered.pragmas) {
                Ok(p) => p,
                Err(e) => {
                    let text = format!("{e:#}");
                    let line = self.extract_preprocess_line(&text, &program.source, program.cg, 0);
                    out.push(Diagnostic {
                        message: first_line(&text),
                        details: text,
                        line,
                        is_warning: false,
                    });
                    return out;
                }
            }
        };
        if pragmas.unsupported.is_some() {
            return out;
        }
        let selected = pragmas.select(&[]);
        let variant = pragmas
            .requirements
            .variant(&selected, self.settings.device);
        if variant.missing.is_some() {
            return out;
        }
        let stages = [
            (
                pragmas.vertex.as_deref(),
                shaderc::ShaderKind::Vertex,
                "SHADER_STAGE_VERTEX",
            ),
            (
                pragmas.hull.as_deref(),
                shaderc::ShaderKind::TessControl,
                "SHADER_STAGE_HULL",
            ),
            (
                pragmas.domain.as_deref(),
                shaderc::ShaderKind::TessEvaluation,
                "SHADER_STAGE_DOMAIN",
            ),
            (
                pragmas.geometry.as_deref(),
                shaderc::ShaderKind::Geometry,
                "SHADER_STAGE_GEOMETRY",
            ),
            (
                pragmas.fragment.as_deref(),
                shaderc::ShaderKind::Fragment,
                "SHADER_STAGE_FRAGMENT",
            ),
        ];
        for (entry_opt, kind, stage_define) in stages {
            let Some(entry) = entry_opt else {
                continue;
            };
            let defines = self.defines(
                program,
                &selected,
                &pragmas.instancing_options,
                &variant,
                linear,
                stage_define,
            );
            let preprocessed = match self.preprocess_with_dynamic_branch_tracked(
                program,
                &defines,
                &pragmas.dynamic_branch_keywords,
                None,
            ) {
                Ok(pp) => pp,
                Err(e) => {
                    let text = format!("{e:#}");
                    let extra_lines =
                        dynamic_branch_preamble_lines(&pragmas.dynamic_branch_keywords);
                    let line = self.extract_preprocess_line(
                        &text,
                        &program.source,
                        program.cg,
                        extra_lines,
                    );
                    out.push(Diagnostic {
                        message: first_line(&text),
                        details: text,
                        line,
                        is_warning: false,
                    });
                    continue;
                }
            };
            if let Err(e) = self.glslang(&preprocessed.text, kind, entry, &program.file) {
                let text = format!("{e:#}");
                let preamble_lines = self.preamble_line_count(&preprocessed.text, &program.source);
                let raw_line = extract_glslang_line(&text);
                let rel_line = raw_line
                    .map(|l| l.saturating_sub(preamble_lines).max(1))
                    .unwrap_or_else(|| extract_source_line(&text, &program.source));
                out.push(Diagnostic {
                    message: first_line(&text),
                    details: text,
                    line: rel_line,
                    is_warning: false,
                });
            }
        }
        out
    }

    /// Collects preprocess and HLSL compile diagnostics for a `.compute` asset.
    pub fn check_compute(&mut self, program: &compute::ComputeProgram) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        let pragmas = match self.compute_pragmas(program) {
            Ok(p) => p,
            Err(e) => {
                let text = format!("{e:#}");
                let line = self.extract_preprocess_line(&text, &program.source, false, 0);
                out.push(Diagnostic {
                    message: first_line(&text),
                    details: text,
                    line,
                    is_warning: false,
                });
                return out;
            }
        };
        let p = Program {
            file: program.file.clone(),
            source: program.source.clone(),
            cg: false,
            light_mode: None,
        };
        let selected = pragmas.select(&[]);
        for kernel in &pragmas.kernels {
            let mut defines = self.defines(
                &p,
                &selected,
                &[],
                &targets::Variant::COMPUTE,
                true,
                "SHADER_STAGE_COMPUTE",
            );
            defines.extend(kernel.defines.iter().cloned());
            let preprocessed = match self.preprocess(&p, &defines) {
                Ok(pp) => pp,
                Err(e) => {
                    let text = format!("{e:#}");
                    let line = self.extract_preprocess_line(&text, &program.source, false, 0);
                    out.push(Diagnostic {
                        message: first_line(&text),
                        details: text,
                        line,
                        is_warning: false,
                    });
                    continue;
                }
            };
            if let Err(e) = self.glslang(
                &preprocessed.text,
                shaderc::ShaderKind::Compute,
                &kernel.name,
                &program.file,
            ) {
                let text = format!("{e:#}");
                let preamble_lines = self.preamble_line_count(&preprocessed.text, &program.source);
                let raw_line = extract_glslang_line(&text);
                let rel_line = raw_line
                    .map(|l| l.saturating_sub(preamble_lines).max(1))
                    .unwrap_or_else(|| extract_source_line(&text, &program.source));
                out.push(Diagnostic {
                    message: first_line(&text),
                    details: text,
                    line: rel_line,
                    is_warning: false,
                });
            }
        }
        out
    }

    fn preamble_line_count(&self, preprocessed: &str, original: &str) -> u32 {
        let total_pre = preprocessed.lines().count();
        let total_orig = original.lines().count();
        total_pre.saturating_sub(total_orig) as u32
    }

    fn source_preamble_lines(&self, cg: bool) -> u32 {
        let mut count = SAMPLERS.lines().count();
        if self.settings.device.compiler_precision_types() {
            count += PRECISION_TYPES.lines().count();
        }
        if cg {
            count += 3;
        }
        count as u32
    }

    fn extract_preprocess_line(
        &self,
        err_text: &str,
        source: &str,
        cg: bool,
        extra_preamble_lines: u32,
    ) -> u32 {
        let preamble = self.source_preamble_lines(cg) + extra_preamble_lines;
        if let Some(raw) = extract_glslang_line(err_text) {
            return raw.saturating_sub(preamble).max(1);
        }
        extract_source_line(err_text, source)
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or(text).trim().to_string()
}

fn extract_glslang_line(text: &str) -> Option<u32> {
    // glslang formats errors as `<file>:<line>: error: ...`.
    for line in text.lines() {
        let mut parts = line.split(':');
        let _ = parts.next();
        for seg in parts {
            let trimmed = seg.trim();
            if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(n) = trimmed.parse::<u32>()
                    && n > 0
                {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn extract_source_line(err_text: &str, source: &str) -> u32 {
    if let Some(n) = extract_glslang_line(err_text) {
        return n;
    }
    // Match missing `#include "..."` or `#error` directive directly in source.
    if let Some(start) = err_text.find('`')
        && let Some(end) = err_text[start + 1..].find('`')
    {
        let needle = &err_text[start + 1..start + 1 + end];
        if !needle.is_empty() {
            for (idx, line) in source.lines().enumerate() {
                if line.contains(needle) {
                    return (idx + 1) as u32;
                }
            }
        }
    }
    for (idx, line) in source.lines().enumerate() {
        let t = line.trim_start_matches(crate::is_ws_or_bom);
        if t.starts_with("#error") || t.starts_with("#include") {
            return (idx + 1) as u32;
        }
    }
    1
}

fn is_known_unity_pragma(directive: &str) -> bool {
    matches!(
        directive,
        "vertex"
            | "fragment"
            | "geometry"
            | "hull"
            | "domain"
            | "raytracing"
            | "surface"
            | "kernel"
            | "target"
            | "require"
            | "only_renderers"
            | "exclude_renderers"
            | "skip_variants"
            | "instancing_options"
            | "enable_cbuffer"
            | "enable_d3d11_debug_symbols"
            | "prefer_hlslcc"
            | "use_dxc"
            | "debug"
            | "editor_sync_compilation"
            | "fragmentoption"
            | "hardware_tier_variants"
            | "dynamic_branch"
            | "no_explicit_bindings"
            | "warning"
            | "disable_fastmath"
            | "disable_optimizations"
            | "argument"
            | "pack_matrix"
            | "unroll"
            | "loop"
            | "branch"
            | "flatten"
            | "call"
            | "forcecase"
            | "fastopt"
            | "once"
            | "glsl"
            | "nolightmap"
            | "nofog"
            | "noambient"
            | "novertexlights"
            | "noselfshadow"
            | "addshadow"
            | "fullforwardshadows"
            | "exclude_path"
            | "multi_compile"
            | "shader_feature"
            | "shader_feature_local"
            | "multi_compile_local"
            | "multi_compile_fog"
            | "multi_compile_instancing"
            | "multi_compile_fwdbase"
            | "multi_compile_fwdbase_fullshadows"
            | "multi_compile_fwdadd"
            | "multi_compile_fwdadd_fullshadows"
            | "multi_compile_shadowcaster"
            | "multi_compile_prepassfinal"
            | "multi_compile_particles"
            | "multi_compile_fragment"
            | "multi_compile_vertex"
            | "multi_compile_local_fragment"
            | "multi_compile_local_vertex"
            | "shader_feature_fragment"
            | "shader_feature_vertex"
            | "shader_feature_local_fragment"
            | "shader_feature_local_vertex"
            | "dynamic_branch_local"
            | "dynamic_branch_vertex"
            | "dynamic_branch_fragment"
            | "dynamic_branch_local_vertex"
            | "dynamic_branch_local_fragment"
    ) || directive.starts_with("multi_compile")
        || directive.starts_with("shader_feature")
        || directive.starts_with("dynamic_branch")
        || directive.starts_with("hlslcc_")
}
