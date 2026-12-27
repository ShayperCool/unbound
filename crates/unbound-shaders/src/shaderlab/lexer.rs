//! ShaderLab lexing, program-block stripping, bundle stripping, and keyword canonicalization.

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Token {
    Word(String),
    Str(String),
    Num(f32),
    /// `[_Name]`
    Prop(String),
    Open,
    Close,
    LParen,
    RParen,
    Comma,
    Eq,
}

/// A program block's code (`CGPROGRAM` ... `ENDCG` and friends).
#[derive(Debug, Clone)]
pub(super) struct Block {
    /// `CGINCLUDE`/`HLSLINCLUDE`: code for every program after it.
    pub(super) include: bool,
    /// CG (`CGPROGRAM`, `CGINCLUDE`) rather than HLSL.
    pub(super) cg: bool,
    /// `GLSLPROGRAM`: not compiled.
    pub(super) glsl: bool,
    /// 1-based line number in the `.shader` file where this block's first code line starts.
    pub(super) start_line: u32,
    pub(super) code: String,
}

/// Placeholder words for program blocks in the stripped text.
pub(super) const BLOCK_WORD: &str = "__unbound_block_";

pub(super) const PROGRAM_OPEN: [&str; 5] = [
    "CGPROGRAM",
    "CGINCLUDE",
    "HLSLPROGRAM",
    "HLSLINCLUDE",
    "GLSLPROGRAM",
];
pub(super) const PROGRAM_CLOSE: [&str; 3] = ["ENDCG", "ENDHLSL", "ENDGLSL"];

/// The first of `words` in `line` as a whole word (before a `//` comment when `code_only`):
/// its byte offset and the word.
pub(super) fn find_word<'w>(
    line: &str,
    words: &[&'w str],
    code_only: bool,
) -> Option<(usize, &'w str)> {
    let end = if code_only {
        line.find("//").unwrap_or(line.len())
    } else {
        line.len()
    };
    let ident = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    words
        .iter()
        .filter_map(|w| {
            let mut from = 0;
            while let Some(at) = line[from..end].find(w) {
                let at = from + at;
                if !ident(line[..at].chars().next_back())
                    && !ident(line[at + w.len()..].chars().next())
                {
                    return Some((at, *w));
                }
                from = at + w.len();
            }
            None
        })
        .min_by_key(|(at, _)| *at)
}

pub(super) fn strip_blocks(source: &str) -> (String, Vec<Block>) {
    let source = source.trim_start_matches('\u{feff}');
    let mut out = String::with_capacity(source.len());
    let mut blocks: Vec<Block> = Vec::new();
    let mut in_program = false;
    let mut in_block_comment = false;

    for (line_idx, raw_line) in source.lines().enumerate() {
        let line_no = (line_idx + 1) as u32;
        let mut rest = raw_line;
        let mut opened_on_this_line = false;
        loop {
            if in_program {
                if rest.contains("END")
                    && let Some((at, close_kw)) = find_word(rest, &PROGRAM_CLOSE, false)
                {
                    let before = &rest[..at];
                    if !before.trim().is_empty()
                        && let Some(block) = blocks.last_mut()
                    {
                        if opened_on_this_line {
                            block.start_line = line_no;
                        }
                        block.code.push_str(before);
                        block.code.push('\n');
                    }
                    in_program = false;
                    opened_on_this_line = false;
                    rest = &rest[at + close_kw.len()..];
                    out.push(' ');
                    continue;
                }
                if let Some(block) = blocks.last_mut() {
                    if opened_on_this_line {
                        if !rest.trim().is_empty() {
                            block.start_line = line_no;
                            block.code.push_str(rest);
                            block.code.push('\n');
                        }
                    } else {
                        block.code.push_str(rest);
                        block.code.push('\n');
                    }
                }
                break;
            }

            let bytes = rest.as_bytes();
            let mut i = 0;
            let mut in_string = false;
            let mut opened: Option<(&'static str, usize)> = None;
            while i < bytes.len() {
                if in_block_comment {
                    if let Some(rel) = rest[i..].find("*/") {
                        in_block_comment = false;
                        out.push(' ');
                        i += rel + 2;
                    } else {
                        i = bytes.len();
                    }
                    continue;
                }
                let b = bytes[i];
                if in_string {
                    if let Some(rel) = rest[i..].find('"') {
                        out.push_str(&rest[i..i + rel + 1]);
                        in_string = false;
                        i += rel + 1;
                    } else {
                        out.push_str(&rest[i..]);
                        i = bytes.len();
                    }
                    continue;
                }
                if b == b'"' {
                    in_string = true;
                    out.push('"');
                    i += 1;
                    continue;
                }
                if i + 1 < bytes.len() && b == b'/' && bytes[i + 1] == b'/' {
                    break;
                }
                if i + 1 < bytes.len() && b == b'/' && bytes[i + 1] == b'*' {
                    in_block_comment = true;
                    i += 2;
                    continue;
                }
                if matches!(b, b'C' | b'H' | b'G') {
                    let prev_ident =
                        i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                    if !prev_ident
                        && let Some(&kw) = PROGRAM_OPEN.iter().find(|&&kw| {
                            rest[i..].starts_with(kw)
                                && !bytes
                                    .get(i + kw.len())
                                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                        })
                    {
                        opened = Some((kw, i + kw.len()));
                        break;
                    }
                }
                let run_start = i;
                i += 1;
                while i < bytes.len() && !matches!(bytes[i], b'"' | b'/' | b'C' | b'H' | b'G') {
                    i += 1;
                }
                out.push_str(&rest[run_start..i]);
            }
            if let Some((kw, next_idx)) = opened {
                out.push_str(&format!(" {BLOCK_WORD}{} ", blocks.len()));
                blocks.push(Block {
                    include: kw.ends_with("INCLUDE"),
                    cg: kw.starts_with("CG"),
                    glsl: kw.starts_with("GLSL"),
                    start_line: line_no + 1,
                    code: String::new(),
                });
                in_program = true;
                opened_on_this_line = true;
                rest = &rest[next_idx..];
                continue;
            }
            break;
        }
        out.push('\n');
    }
    (out, blocks)
}

/// Keeps only uncommented `#pragma` lines from a program block so stripped ShaderLab files
/// preserve `#pragma surface`, `#pragma only_renderers`, `#pragma exclude_renderers`, and
/// stage pragmas without carrying full HLSL bodies on mobile.
fn pragma_lines_only(code: &str) -> String {
    let is_ws_or_bom = crate::is_ws_or_bom;
    let mut kept = String::new();
    let mut in_block_comment = false;
    for line in code.lines() {
        let mut s = line;
        if in_block_comment {
            if let Some(end) = s.find("*/") {
                in_block_comment = false;
                s = &s[end + 2..];
            } else {
                continue;
            }
        }
        // Strip `//` line comments before inspecting `/*` when `//` occurs earlier on the line,
        // so a comment like `// /*` does not enter block-comment mode and drop later pragmas.
        let line_comment = s.find("//");
        let block_start = s.find("/*");
        if let Some(lc) = line_comment
            && block_start.is_none_or(|bs| lc < bs)
        {
            s = &s[..lc];
        } else if let Some(start) = block_start {
            if let Some(end) = s[start + 2..].find("*/") {
                let before = s[..start].trim_matches(is_ws_or_bom);
                let after = s[start + 2 + end + 2..]
                    .split("//")
                    .next()
                    .unwrap_or("")
                    .trim_matches(is_ws_or_bom);
                if before.starts_with('#') || after.starts_with('#') {
                    let combined = format!("{before} {after}");
                    if let Some(rest) = combined.trim_start_matches(is_ws_or_bom).strip_prefix('#')
                        && rest.trim_start_matches(is_ws_or_bom).starts_with("pragma")
                    {
                        kept.push_str(combined.trim_matches(is_ws_or_bom));
                        kept.push('\n');
                    }
                }
                continue;
            } else {
                in_block_comment = true;
                s = &s[..start];
            }
        }
        let code_part = s.split("//").next().unwrap_or("");
        let trimmed = code_part.trim_matches(is_ws_or_bom);
        if let Some(rest) = trimmed.strip_prefix('#')
            && rest.trim_start_matches(is_ws_or_bom).starts_with("pragma")
        {
            kept.push_str(trimmed);
            kept.push('\n');
        }
    }
    kept
}

/// Strips HLSL/CG program bodies from `source`, preserving all ShaderLab structure, render states,
/// tags, properties, and `#pragma` directives, and injecting `// __UNBOUND_PRECOMPILED__:<key>`
/// matching [`crate::bundle::program_key`] of each pass's full combined code.
pub(crate) fn strip_shaderlab_for_bundle(source: &str) -> String {
    let (stripped, blocks) = strip_blocks(source);
    if blocks.is_empty() {
        return stripped;
    }
    let bytes = stripped.as_bytes();

    // Pass 1: collect all `CGINCLUDE`/`HLSLINCLUDE` block indices per brace-delimited scope so
    // trailing include blocks are hoisted in exact parity with `shaderlab::parser::Parser`.
    let mut scope_includes: Vec<Vec<usize>> = vec![Vec::new()];
    {
        let mut scope_stack: Vec<usize> = vec![0];
        let mut next_scope_id = 1usize;
        let mut i = 0usize;
        let mut in_string = false;
        while i < bytes.len() {
            if in_string {
                let ch = stripped[i..].chars().next().unwrap();
                if ch == '"' {
                    in_string = false;
                }
                i += ch.len_utf8();
                continue;
            }
            if bytes[i] == b'"' {
                in_string = true;
                i += 1;
                continue;
            }
            if bytes[i] == b'{' {
                let id = next_scope_id;
                next_scope_id += 1;
                scope_includes.push(Vec::new());
                scope_stack.push(id);
                i += 1;
                continue;
            }
            if bytes[i] == b'}' {
                if scope_stack.len() > 1 {
                    scope_stack.pop();
                }
                i += 1;
                continue;
            }
            if stripped[i..].starts_with(BLOCK_WORD) {
                let num_start = i + BLOCK_WORD.len();
                let mut num_end = num_start;
                while num_end < bytes.len() && bytes[num_end].is_ascii_digit() {
                    num_end += 1;
                }
                if let Ok(idx) = stripped[num_start..num_end].parse::<usize>()
                    && let Some(block) = blocks.get(idx)
                    && block.include
                    && !block.glsl
                    && let Some(&scope_id) = scope_stack.last()
                    && scope_id > 0
                {
                    scope_includes[scope_id].push(idx);
                }
                i = num_end;
                continue;
            }
            let ch = stripped[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
    }

    // Pass 2: emit stripped ShaderLab using the exact same brace-scope stack so every pass's
    // `program_key` combines outer-to-inner hoisted includes identically to `ShaderLab::parse`.
    let mut out = String::with_capacity(stripped.len());
    let mut scope_stack: Vec<usize> = vec![0];
    let mut next_scope_id = 1usize;
    let mut i = 0usize;
    let mut in_string = false;

    while i < bytes.len() {
        if in_string {
            let ch = stripped[i..].chars().next().unwrap();
            out.push(ch);
            if ch == '"' {
                in_string = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if bytes[i] == b'"' {
            in_string = true;
            out.push('"');
            i += 1;
            continue;
        }
        if bytes[i] == b'{' {
            let id = next_scope_id;
            next_scope_id += 1;
            scope_stack.push(id);
            out.push('{');
            i += 1;
            continue;
        }
        if bytes[i] == b'}' {
            if scope_stack.len() > 1 {
                scope_stack.pop();
            }
            out.push('}');
            i += 1;
            continue;
        }
        if stripped[i..].starts_with(BLOCK_WORD) {
            let num_start = i + BLOCK_WORD.len();
            let mut num_end = num_start;
            while num_end < bytes.len() && bytes[num_end].is_ascii_digit() {
                num_end += 1;
            }
            if let Ok(idx) = stripped[num_start..num_end].parse::<usize>()
                && let Some(block) = blocks.get(idx)
            {
                if block.glsl {
                    out.push_str("\nGLSLPROGRAM\nENDGLSL\n");
                } else if block.include {
                    let (open, close) = if block.cg {
                        ("CGINCLUDE", "ENDCG")
                    } else {
                        ("HLSLINCLUDE", "ENDHLSL")
                    };
                    out.push('\n');
                    out.push_str(open);
                    out.push('\n');
                    out.push_str(&pragma_lines_only(&block.code));
                    out.push_str(close);
                    out.push('\n');
                } else {
                    let mut combined = String::new();
                    for &scope_id in &scope_stack {
                        for &inc_idx in &scope_includes[scope_id] {
                            if blocks[inc_idx].cg == block.cg {
                                combined.push_str(&blocks[inc_idx].code);
                            }
                        }
                    }
                    combined.push_str(&block.code);
                    let key = crate::bundle::program_key(block.cg, &combined);
                    let (open, close) = if block.cg {
                        ("CGPROGRAM", "ENDCG")
                    } else {
                        ("HLSLPROGRAM", "ENDHLSL")
                    };
                    out.push('\n');
                    out.push_str(open);
                    out.push('\n');
                    out.push_str(&pragma_lines_only(&block.code));
                    out.push_str(crate::bundle::PRECOMPILED_MARKER);
                    out.push_str(&key);
                    out.push('\n');
                    out.push_str(close);
                    out.push('\n');
                }
                i = num_end;
                continue;
            }
        }
        let ch = stripped[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(super) fn tokenize_text(text: &str) -> Vec<Token> {
    let mut tokens = Vec::with_capacity((text.len() / 6).max(8));
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            match b {
                b if b.is_ascii_whitespace() => i += 1,
                b'{' => {
                    tokens.push(Token::Open);
                    i += 1;
                }
                b'}' => {
                    tokens.push(Token::Close);
                    i += 1;
                }
                b'(' => {
                    tokens.push(Token::LParen);
                    i += 1;
                }
                b')' => {
                    tokens.push(Token::RParen);
                    i += 1;
                }
                b',' => {
                    tokens.push(Token::Comma);
                    i += 1;
                }
                b'=' => {
                    tokens.push(Token::Eq);
                    i += 1;
                }
                b'"' => {
                    let start = i + 1;
                    let end = text[start..]
                        .find('"')
                        .map_or(bytes.len(), |rel| start + rel);
                    tokens.push(Token::Str(text[start..end].to_string()));
                    i = (end + 1).min(bytes.len());
                }
                b'[' => {
                    let start = i + 1;
                    let end = text[start..]
                        .find(']')
                        .map_or(bytes.len(), |rel| start + rel);
                    tokens.push(Token::Prop(text[start..end].trim().to_string()));
                    i = (end + 1).min(bytes.len());
                }
                b if b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'+') => {
                    let start = i;
                    let mut j = i + 1;
                    while j < bytes.len()
                        && (bytes[j].is_ascii_alphanumeric()
                            || bytes[j] == b'.'
                            || bytes[j] == b'-')
                    {
                        j += 1;
                    }
                    let s = &text[start..j];
                    match s.parse::<f32>() {
                        Ok(n) => tokens.push(Token::Num(n)),
                        // `2D`, `3D`: property types.
                        Err(_) => tokens.push(Token::Word(s.to_string())),
                    }
                    i = j;
                }
                _ => {
                    let j = scan_word_end(text, i + 1);
                    tokens.push(Token::Word(text[i..j].to_string()));
                    i = j;
                }
            }
        } else {
            let ch = text[i..].chars().next().unwrap();
            if ch.is_whitespace() || ch == '\u{feff}' {
                i += ch.len_utf8();
                continue;
            }
            let j = scan_word_end(text, i + ch.len_utf8());
            tokens.push(Token::Word(text[i..j].to_string()));
            i = j;
        }
    }
    tokens
}

#[inline]
fn scan_word_end(text: &str, mut j: usize) -> usize {
    let bytes = text.as_bytes();
    while j < bytes.len() {
        let c = bytes[j];
        if c < 0x80 {
            if c.is_ascii_whitespace()
                || matches!(
                    c,
                    b'{' | b'}' | b'(' | b')' | b',' | b'=' | b'"' | b'[' | b']'
                )
            {
                break;
            }
            j += 1;
        } else {
            let ch = text[j..].chars().next().unwrap();
            if crate::is_ws_or_bom(ch) {
                break;
            }
            j += ch.len_utf8();
        }
    }
    j
}

/// A ShaderLab command as Unbound matches it: Unity reads them case-insensitively (the screen-space
/// shadow collector writes `Subshader`).
pub(super) fn command(word: &str) -> &str {
    const KNOWN: [&str; 33] = [
        "Properties",
        "SubShader",
        "Category",
        "Fallback",
        "Dependency",
        "Pass",
        "UsePass",
        "GrabPass",
        "Tags",
        "Blend",
        "BlendOp",
        "ZWrite",
        "ZTest",
        "Cull",
        "Offset",
        "ColorMask",
        "Stencil",
        "Lighting",
        "SeparateSpecular",
        "ColorMaterial",
        "Color",
        "AlphaTest",
        "Material",
        "BindChannels",
        "SetTexture",
        "Fog",
        "Name",
        "LOD",
        "ZClip",
        "AlphaToMask",
        "Conservative",
        "CustomEditor",
        "CustomEditorForRenderPipeline",
    ];
    KNOWN
        .iter()
        .find(|k| k.eq_ignore_ascii_case(word))
        .copied()
        .unwrap_or(word)
}

/// A `Stencil` block's setting as Unbound matches it, case-insensitively like the commands
/// (Unity's deferred shading final pass writes `ref`, `readmask`, `compback`, `compfront`).
pub(super) fn stencil_setting(word: &str) -> &str {
    const KNOWN: [&str; 15] = [
        "Ref",
        "Comp",
        "Pass",
        "Fail",
        "ZFail",
        "CompFront",
        "PassFront",
        "FailFront",
        "ZFailFront",
        "CompBack",
        "PassBack",
        "FailBack",
        "ZFailBack",
        "ReadMask",
        "WriteMask",
    ];
    KNOWN
        .iter()
        .find(|k| k.eq_ignore_ascii_case(word))
        .copied()
        .unwrap_or(word)
}

/// A tag's name as Unbound looks it up: Unity's tag names are case-insensitive (the legacy
/// VertexLit shader writes `"LIGHTMODE"`).
pub(super) fn canonical_tag(name: String) -> String {
    const KNOWN: [&str; 9] = [
        "LightMode",
        "Queue",
        "RenderType",
        "RenderPipeline",
        "IgnoreProjector",
        "DisableBatching",
        "ForceNoShadowCasting",
        "CanUseSpriteAtlas",
        "PreviewType",
    ];
    KNOWN
        .iter()
        .find(|k| k.eq_ignore_ascii_case(&name))
        .map(|k| k.to_string())
        .unwrap_or(name)
}
