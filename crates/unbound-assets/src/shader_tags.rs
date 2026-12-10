//! Canonical ShaderLab query tags shared by declaration and renderer metadata.
/// Tag names Unity stores upper-cased (looked up case-insensitively).
const UPPER_NAMES: [&str; 4] = ["Queue", "IgnoreProjector", "LightMode", "ShadowSupport"];
/// `LightMode` values Unity stores upper-cased across all releases; others (`Vertex`, `VertexLM`,
/// a render pipeline's own) as written.
const UPPER_LIGHT_MODES: [&str; 8] = [
    "Always",
    "ForwardBase",
    "ForwardAdd",
    "Deferred",
    "ShadowCaster",
    "Meta",
    "MotionVectors",
    "GrabPass",
];
/// Additional `LightMode` values measured upper-cased in Unity 6000.0.71f1
/// (`tests/projects/shadersubselection` `excluded.MixedPrepass*`, `excluded.MixedSrpDefaultUnlit`).
const MEASURED_UPPER_LIGHT_MODES: [&str; 3] = ["PrepassBase", "PrepassFinal", "SRPDefaultUnlit"];
/// Tags whose values Unity stores as `true`/`false`.
const BOOLEAN_TAGS: [&str; 5] = [
    "IgnoreProjector",
    "ForceSupported",
    "CanUseSpriteAtlas",
    "TerrainCompatible",
    "DisableBatching",
];

/// Tags as Unity stores them from a source, under the base rules (preserving unmeasured-release
/// behavior for callers without a measured compatibility profile). Sorted by name.
pub fn canonical_tags<'a>(
    tags: impl Iterator<Item = (&'a String, &'a String)>,
) -> Vec<(String, String)> {
    canonical_tags_for_rules(tags, false)
}

/// Tags as Unity stores them from a source; when `measured` is true (Unity 6000.0 compatibility
/// profile), also upper-cases the measured `PrepassBase`, `PrepassFinal`, and `SRPDefaultUnlit`
/// `LightMode` values. Sorted by name.
pub fn canonical_tags_for_rules<'a>(
    tags: impl Iterator<Item = (&'a String, &'a String)>,
    measured: bool,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = tags
        .map(|(k, v)| {
            let name = match UPPER_NAMES.iter().find(|n| n.eq_ignore_ascii_case(k)) {
                Some(n) => n.to_ascii_uppercase(),
                None => k.clone(),
            };
            let value = if k.eq_ignore_ascii_case("LightMode")
                && (UPPER_LIGHT_MODES.iter().any(|m| m.eq_ignore_ascii_case(v))
                    || (measured
                        && MEASURED_UPPER_LIGHT_MODES
                            .iter()
                            .any(|m| m.eq_ignore_ascii_case(v))))
            {
                v.to_ascii_uppercase()
            } else if BOOLEAN_TAGS.iter().any(|t| t.eq_ignore_ascii_case(k))
                && (v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false"))
            {
                v.to_ascii_lowercase()
            } else if k.eq_ignore_ascii_case("DisableBatching")
                && v.eq_ignore_ascii_case("LODFading")
            {
                "LodFading".to_string()
            } else {
                v.clone()
            };
            (name, value)
        })
        .collect();
    out.sort();
    out
}

/// The `Shader "Name"` declaration of a ShaderLab source file, matched ASCII case-insensitively
/// (as Unity's ShaderLab reads keywords, `tests/projects/shaderlab1d`).
///
/// Skips leading UTF-8 BOMs, whitespace, `//` and `/* ... */` comments, string literals, and
/// `CG`/`HLSL`/`GLSL` program/include blocks without allocating.
pub fn declared_shader_name(text: &str) -> Option<&str> {
    const PROGRAM_OPEN: [&str; 6] = [
        "CGPROGRAM",
        "CGINCLUDE",
        "HLSLPROGRAM",
        "HLSLINCLUDE",
        "GLSLPROGRAM",
        "GLSLINCLUDE",
    ];
    const PROGRAM_CLOSE: [&str; 3] = ["ENDCG", "ENDHLSL", "ENDGLSL"];

    let bytes = text.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let skip_ws_and_comments = |mut pos: usize| -> usize {
        while pos < bytes.len() {
            let b = bytes[pos];
            if b < 0x80 && b.is_ascii_whitespace() {
                pos += 1;
                continue;
            }
            if b == b'/' && bytes.get(pos + 1) == Some(&b'/') {
                pos = text[pos + 2..]
                    .find('\n')
                    .map_or(bytes.len(), |rel| pos + 2 + rel + 1);
                continue;
            }
            if b == b'/' && bytes.get(pos + 1) == Some(&b'*') {
                pos = text[pos + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |rel| pos + 2 + rel + 2);
                continue;
            }
            if b >= 0x80 {
                let ch = text[pos..].chars().next().unwrap();
                if ch.is_whitespace() || ch == '\u{feff}' {
                    pos += ch.len_utf8();
                    continue;
                }
            }
            break;
        }
        pos
    };

    let mut i = if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    while i < bytes.len() {
        i = skip_ws_and_comments(i);
        if i >= bytes.len() {
            return None;
        }
        let b = bytes[i];
        if b == b'"' {
            i = text[i + 1..]
                .find('"')
                .map_or(bytes.len(), |rel| i + 1 + rel + 1);
            continue;
        }
        if is_ident(b) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident(bytes[i]) {
                i += 1;
            }
            let word = &text[start..i];
            if PROGRAM_OPEN.contains(&word) {
                // Advance past the matching END* whole-word marker.
                let mut pos = i;
                let mut found = None;
                while pos < bytes.len() {
                    if is_ident(bytes[pos]) {
                        let w_start = pos;
                        pos += 1;
                        while pos < bytes.len() && is_ident(bytes[pos]) {
                            pos += 1;
                        }
                        if PROGRAM_CLOSE.contains(&&text[w_start..pos]) {
                            found = Some(pos);
                            break;
                        }
                    } else {
                        let ch = text[pos..].chars().next().unwrap();
                        pos += ch.len_utf8();
                    }
                }
                i = found.unwrap_or(bytes.len());
                continue;
            }
            if word.eq_ignore_ascii_case("Shader") {
                let after = skip_ws_and_comments(i);
                if bytes.get(after) == Some(&b'"') {
                    let name_start = after + 1;
                    if let Some(rel) = text[name_start..].find('"') {
                        return Some(&text[name_start..name_start + rel]);
                    }
                    return None;
                }
            }
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_shader_name_handles_case_comments_bom_and_program_blocks() {
        assert_eq!(
            declared_shader_name("shader \"Lower/Name\" {}"),
            Some("Lower/Name")
        );
        assert_eq!(
            declared_shader_name("SHADER \"Upper/Name\" {}"),
            Some("Upper/Name")
        );
        assert_eq!(
            declared_shader_name(
                "\u{feff}// lead comment\n/* block\ncomment */ sHaDeR /* mid */ \"Mixed/Fast\" {}"
            ),
            Some("Mixed/Fast")
        );
        assert_eq!(
            declared_shader_name("CGINCLUDE\n// Shader \"Wrong\"\nENDCG\nshader \"AfterBlock\" {}"),
            Some("AfterBlock")
        );
        assert_eq!(
            declared_shader_name("ShaderFoo \"NotShader\" shader \"Real/Name\" {}"),
            Some("Real/Name")
        );
        assert_eq!(declared_shader_name("/* only comment */"), None);
        assert_eq!(declared_shader_name("Pass {}"), None);
    }
}
