//! Shared shader header extraction, ShaderGraph stub synthesis, compute kernel pragma scanning,
//! and precompiled shader-bundle header merging across Android, iOS, and Desktop builders.

use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Strips `CGPROGRAM`/`HLSLPROGRAM`/`GLSLPROGRAM` bodies from a `.shader` file while preserving
/// SubShader/Pass commands and `#pragma surface` / `UnpackToVec2` hints for offline
/// `ShaderLab.ParsePassState` + `ShaderLab.Queue` parsing on standalone targets.
pub(crate) fn compact_shaderlab_header(source: &str) -> String {
    let has_packed_uv = source.contains("UnpackToVec2");
    let mut has_surface = false;
    let mut out = String::with_capacity(512);
    let mut in_program = false;
    let mut in_block_comment = false;
    for line in source.trim_start_matches('\u{feff}').lines() {
        // Strip `/* ... */` and `// ...` comments while tracking multiline block comments so
        // commented-out `#pragma surface` or `CGPROGRAM` lines never trigger false positives.
        let mut active = String::with_capacity(line.len());
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if in_block_comment {
                if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    in_block_comment = false;
                    i += 2;
                } else {
                    i += 1;
                }
            } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                break;
            } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                in_block_comment = true;
                i += 2;
            } else {
                let ch = line[i..].chars().next().unwrap();
                active.push(ch);
                i += ch.len_utf8();
            }
        }
        let trimmed = active.trim_matches(unbound_shaders::is_ws_or_bom);
        if trimmed.is_empty() {
            continue;
        }
        let upper = trimmed.to_ascii_uppercase();
        if !in_program {
            if upper.starts_with("CGPROGRAM")
                || upper.starts_with("HLSLPROGRAM")
                || upper.starts_with("GLSLPROGRAM")
                || upper.starts_with("CGINCLUDE")
                || upper.starts_with("HLSLINCLUDE")
                || upper.starts_with("GLSLINCLUDE")
            {
                in_program = true;
                continue;
            }
            out.push_str(trimmed);
            out.push('\n');
        } else {
            if trimmed.to_ascii_lowercase().contains("#pragma surface") {
                has_surface = true;
            }
            if upper.starts_with("ENDCG")
                || upper.starts_with("ENDHLSL")
                || upper.starts_with("ENDGLSL")
            {
                in_program = false;
            }
        }
    }
    if has_packed_uv {
        out.push_str("// UnpackToVec2\n");
    }
    if has_surface {
        // Emit inside a minimal non-comment program block so `ShaderLab.ParsePassState`
        // preserves `#pragma surface` after stripping comments while still stripping the block
        // before tokenizing ShaderLab commands.
        out.push_str("CGPROGRAM\n#pragma surface surf Standard\nENDCG\n");
    }
    out
}

/// Reads an integer JSON field value regardless of whitespace around `:` (handles both
/// pretty-printed and minified `.shadergraph` JSON payloads).
fn json_int_field(text: &str, key: &str) -> Option<i32> {
    let mut search = text;
    while let Some(pos) = search.find(key) {
        let after_key = &search[pos + key.len()..];
        let trimmed = after_key.trim_start();
        if let Some(after_colon) = trimmed.strip_prefix(':') {
            let val = after_colon.trim_start();
            let end = val
                .find(|c: char| !c.is_ascii_digit() && c != '-')
                .unwrap_or(val.len());
            if end > 0
                && let Ok(parsed) = val[..end].parse::<i32>()
            {
                return Some(parsed);
            }
        }
        search = after_key;
    }
    None
}

/// Synthesizes a compact ShaderLab header stub for a `.shadergraph` JSON file capturing its
/// lighting model, surface queue, and blend mode.
pub(crate) fn synthesize_shadergraph_header(name: &str, text: &str) -> String {
    let is_unlit =
        text.contains("UniversalUnlitSubTarget") && !text.contains("UniversalLitSubTarget");
    let is_transparent = json_int_field(text, "\"m_SurfaceType\"") == Some(1);
    let queue = if is_transparent {
        "Tags { \"Queue\" = \"Transparent\" \"RenderType\" = \"Transparent\" } "
    } else {
        ""
    };
    let blend = if !is_transparent {
        ""
    } else {
        match json_int_field(text, "\"m_BlendMode\"") {
            Some(1) => "Blend One OneMinusSrcAlpha ZWrite Off ",
            Some(2) => "Blend SrcAlpha One ZWrite Off ",
            Some(3) => "Blend DstColor Zero ZWrite Off ",
            _ => "Blend SrcAlpha OneMinusSrcAlpha ZWrite Off ",
        }
    };
    if is_unlit {
        format!("Shader \"{name}\" {{ SubShader {{ {queue}Lighting Off Pass {{ {blend}}} }} }}")
    } else {
        format!(
            "Shader \"{name}\" {{ SubShader {{ {queue}Pass {{ Tags {{ \"LightMode\" = \"UniversalForward\" }} {blend}}} }} }}"
        )
    }
}

/// Extracts the declared shader name and compact ShaderLab header from a `.shader` or
/// `.shadergraph` source file, storing the header in `shader_headers`.
pub(crate) fn extract_packed_shader_metadata(
    asset_path: &Path,
    shader_headers: &mut BTreeMap<String, String>,
) -> Option<String> {
    let ext = asset_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "shadergraph" {
        let stem = asset_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Graph");
        let text = fs::read_to_string(asset_path).ok();
        let name = crate::shader_precompile::declared_shadergraph_name_from_text(
            asset_path,
            text.as_deref(),
        )
        .unwrap_or_else(|| format!("Shader Graphs/{stem}"));
        if let Some(text) = text {
            shader_headers
                .entry(name.clone())
                .or_insert_with(|| synthesize_shadergraph_header(&name, &text));
        }
        return Some(name);
    }
    if ext != "shader" {
        return None;
    }
    let text = fs::read_to_string(asset_path).ok()?;
    let name = unbound_shaders::shader_tags::declared_shader_name(&text)?
        .trim()
        .to_string();
    if name.is_empty() {
        return None;
    }
    shader_headers
        .entry(name.clone())
        .or_insert_with(|| compact_shaderlab_header(&text));
    Some(name)
}

/// Extracts `#pragma kernel ...` declarations from a `.compute` source string, stripping any
/// leading UTF-8 BOM (`\u{FEFF}`) or surrounding whitespace so line-1 `#pragma kernel` directives
/// are never missed.
pub(crate) fn extract_compute_kernel_pragmas_from_source(source: &str) -> String {
    let mut out = String::new();
    for line in source.lines() {
        if let Some(after_hash) = unbound_shaders::strip_directive_hash(line)
            && let Some(rest) = after_hash.strip_prefix("pragma")
            && rest.starts_with(char::is_whitespace)
            && rest.split_whitespace().next() == Some("kernel")
        {
            out.push_str(line.trim_matches(unbound_shaders::is_ws_or_bom));
            out.push('\n');
        }
    }
    out
}

/// Extracts `#pragma kernel ...` declarations from a `.compute` source file so standalone hosts'
/// `ImportPackedComputeShader` can resolve kernel indices via `ComputeShader.FindKernel` without
/// shipping raw HLSL source files.
pub(crate) fn extract_compute_kernel_pragmas(path: &Path) -> String {
    let Ok(text) = fs::read_to_string(path) else {
        return String::new();
    };
    extract_compute_kernel_pragmas_from_source(&text)
}

/// Populates compact ShaderLab headers (Properties, Tags, Pass render state, Fallback) for
/// precompiled built-in and package shaders and `#pragma kernel` stubs for precompiled compute
/// shaders stored in `shaders.ushader` so standalone managed `Shader` / `ComputeShader` objects
/// expose their declared properties and kernels without shipping full shader source trees.
pub(crate) fn merge_precompiled_shader_headers(
    shader_bundle_path: &Path,
    shader_headers: &mut BTreeMap<String, String>,
) -> Result<()> {
    let bytes = fs::read(shader_bundle_path)
        .with_context(|| format!("reading {}", shader_bundle_path.display()))?;
    let bundle = unbound_shaders::bundle::PrecompiledShaderBundle::decode(&bytes)
        .with_context(|| format!("decoding {}", shader_bundle_path.display()))?;
    for entry in &bundle.shaders {
        if entry.name.is_empty() || shader_headers.contains_key(&entry.name) {
            continue;
        }
        let header = compact_shaderlab_header(&entry.stripped_shaderlab);
        if !header.is_empty() {
            shader_headers.insert(entry.name.clone(), header);
        }
    }
    let mut compute_kernels_by_file: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for k in &bundle.compute_kernels {
        if !k.file.is_empty() && !k.kernel.is_empty() {
            compute_kernels_by_file
                .entry(k.file.as_str())
                .or_default()
                .insert(k.kernel.as_str());
        }
    }
    for (file, kernels) in compute_kernels_by_file {
        if shader_headers.contains_key(file) {
            continue;
        }
        let mut stub = String::new();
        for kernel in kernels {
            stub.push_str("#pragma kernel ");
            stub.push_str(kernel);
            stub.push('\n');
        }
        if !stub.is_empty() {
            shader_headers.insert(file.to_string(), stub);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesize_shadergraph_header_handles_unlit_transparent_additive() {
        let sg = r#"{"m_Type": "UniversalUnlitSubTarget", "m_SurfaceType": 1, "m_BlendMode": 2}"#;
        let hdr = synthesize_shadergraph_header("Shader Graphs/Glow", sg);
        assert!(hdr.contains("Lighting Off"));
        assert!(hdr.contains("Transparent"));
        assert!(hdr.contains("Blend SrcAlpha One ZWrite Off"));
    }

    #[test]
    fn extract_compute_kernel_pragmas_handles_leading_utf8_bom() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-build-pack-compute-bom-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("BomKernels.compute");
        fs::write(
            &file,
            "\u{feff}#pragma kernel K1\n#pragma kernel K2 MODE_FAST=1\n#pragma kernel_ignored Foo\n#pragma multi_compile _ ALT\n",
        )
        .unwrap();

        let stub = extract_compute_kernel_pragmas(&file);
        assert_eq!(stub, "#pragma kernel K1\n#pragma kernel K2 MODE_FAST=1\n");
        assert!(!stub.contains('\u{feff}'));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compact_shaderlab_header_strips_leading_utf8_bom() {
        let src = "\u{feff}Shader \"Custom/BomSurf\" {\nSubShader {\nPass {\n\u{feff}CGPROGRAM\n\u{feff}#pragma surface surf Standard\nENDCG\n}\n}\n}\n";
        let header = compact_shaderlab_header(src);
        assert!(header.starts_with("Shader \"Custom/BomSurf\""));
        assert!(!header.contains('\u{feff}'));
        assert!(header.contains("#pragma surface surf Standard"));
    }
}
