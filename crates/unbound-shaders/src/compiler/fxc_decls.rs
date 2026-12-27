use std::collections::HashSet;

use super::fxc_globals::{constructor_statements_cow, writable_globals_cow};
use super::fxc_semantics::{
    flat_bool_varyings_cow, rename_type_semantics_cow, rename_varying_target_semantics_cow,
};
use crate::{
    array_length, buffer_members, buffer_parameters, empty_structs, exponents, inout_parameters,
    matrix_lerp, matrix_swizzles, opaque_members, scopes, struct_methods,
};

pub(super) struct FxcRewrite<'a> {
    pub(super) text: std::borrow::Cow<'a, str>,
    /// True when a pass modified a construct that glslang rejects or miscompiles without the
    /// rewrite, so compiling the rewritten source first avoids a wasted failing compile.
    pub(super) must_rewrite: bool,
    /// True when the program calls `frexp` or splits a scalar `inout bool` parameter (glslang can
    /// crash the process on either, so raw compilation must never be attempted).
    pub(super) crashes: bool,
    /// True when any top-level struct declares a storage-texture (`RWTexture*`) member.
    pub(super) has_rw_texture_member: bool,
}

/// Expanded HLSL rewritten where FXC is more lenient than glslang: overloads that differ only in
/// `half`/minimum precision types (one stays), empty member declarations (`;;` in a struct or
/// cbuffer, left by macros), namespaces and member functions defined outside their struct
/// ([`scopes`]), half literals (`1.0h`, which glslang types as 16-bit floats that mix with no
/// integer; `half` is `float` on desktop), buffers held in structs ([`buffer_members`]) or passed to functions
/// with their counters ([`buffer_parameters`]), matrix
/// swizzles of several elements ([`matrix_swizzles`]), `frexp` and `ldexp` ([`exponents`]),
/// arguments converted to scalar and vector `inout` parameters ([`inout_parameters`]),
/// functions declared to return a `const` value ([`plain_returns`]), structs declared without
/// members ([`empty_structs`]).
pub(super) fn fxc_compatible_detail<'a>(
    source: &'a str,
    inout: inout_parameters::Scope,
) -> FxcRewrite<'a> {
    use std::borrow::Cow;
    let mut text = Cow::Borrowed(source);
    let mut toks: Option<Vec<scopes::Token>> = None;
    let mut must_rewrite = false;
    let mut crashes = false;

    if text.contains("signed") {
        let t = toks.get_or_insert_with(|| scopes::tokens(&text));
        if let Some(next) = lower_signed_unsigned_types_with_tokens(&text, t) {
            text = Cow::Owned(next);
            toks = None;
            must_rewrite = true;
        }
    }
    if text.contains("inout") && (inout == inout_parameters::Scope::All || text.contains("bool")) {
        let t = toks.get_or_insert_with(|| scopes::tokens(&text));
        if let Some(next) = inout_parameters::inout_parameters_with_tokens(&text, t, inout) {
            text = Cow::Owned(next);
            toks = None;
            must_rewrite = true;
            if inout == inout_parameters::Scope::Bools {
                crashes = true;
            }
        }
    }
    must_rewrite |= scopes::flatten_scopes_with_tokens(&mut text, &mut toks);
    if array_length::array_length_may_apply(&text) {
        let t = toks.get_or_insert_with(|| scopes::tokens(&text));
        if let Some(next) = array_length::array_length_with_tokens(&text, t) {
            text = Cow::Owned(next);
            toks = None;
            must_rewrite = true;
        }
    }
    if text.contains("struct") {
        let t = toks.get_or_insert_with(|| scopes::tokens(&text));
        if let Some(next) = opaque_members::opaque_members_with_tokens(&text, t) {
            text = Cow::Owned(next);
            toks = None;
            must_rewrite = true;
        }
        let t = toks.get_or_insert_with(|| scopes::tokens(&text));
        if let Some(next) = struct_methods::lower_struct_methods_with_tokens(&text, t) {
            text = Cow::Owned(next);
            toks = None;
            must_rewrite = true;
        }
    }
    if text.contains("const") {
        let t = toks.get_or_insert_with(|| scopes::tokens(&text));
        if let Some(next) = plain_returns_with_tokens(&text, t) {
            text = Cow::Owned(next);
            toks = None;
        }
        if text.contains("uniform") {
            let t = toks.get_or_insert_with(|| scopes::tokens(&text));
            if let Some(next) = strip_uniform_const_with_tokens(&text, t) {
                text = Cow::Owned(next);
                toks = None;
                must_rewrite = true;
            }
        }
    }
    if text.contains("StructuredBuffer") {
        let t = toks.get_or_insert_with(|| scopes::tokens(&text));
        if let Some(next) = buffer_parameters::buffer_parameters_with_tokens(&text, t) {
            text = Cow::Owned(next);
            toks = None;
            must_rewrite = true;
        }
    }
    if matrix_lerp::matrix_lerp_may_apply(&text) {
        let t = toks.get_or_insert_with(|| scopes::tokens(&text));
        if let Cow::Owned(next) = matrix_lerp::matrix_lerp_with_tokens(&text, t) {
            text = Cow::Owned(next);
            toks = None;
            must_rewrite = true;
        }
    }
    drop(toks);

    macro_rules! apply_cow {
        ($func:path, $required:expr) => {
            if let Cow::Owned(next) = $func(&text) {
                text = Cow::Owned(next);
                if $required {
                    must_rewrite = true;
                }
            }
        };
    }

    let (exp_out, calls_frexp) = exponents::exponent_calls_detail(&text);
    if calls_frexp {
        crashes = true;
    }
    if let Cow::Owned(next) = exp_out {
        text = Cow::Owned(next);
        must_rewrite = true;
    }
    apply_cow!(matrix_swizzles::matrix_swizzles_cow, true);
    apply_cow!(half_literals_cow, false);
    apply_cow!(drop_duplicate_overloads_cow, true);
    apply_cow!(drop_empty_declarations_cow, false);
    apply_cow!(rename_type_semantics_cow, true);
    apply_cow!(rename_varying_target_semantics_cow, true);
    apply_cow!(flat_bool_varyings_cow, true);
    apply_cow!(constructor_statements_cow, true);
    apply_cow!(writable_globals_cow, true);
    let (bm_out, has_rw_texture_member) = buffer_members::buffer_members_detail(&text);
    if let Cow::Owned(next) = bm_out {
        text = Cow::Owned(next);
        must_rewrite = true;
    }
    apply_cow!(empty_structs::empty_structs_cow, false);
    FxcRewrite {
        text,
        must_rewrite,
        crashes,
        has_rw_texture_member,
    }
}

#[cfg(test)]
pub(crate) fn fxc_compatible(source: &str, inout: inout_parameters::Scope) -> String {
    fxc_compatible_detail(source, inout).text.into_owned()
}

/// Returns true for HLSL unsigned integer scalar/vector/matrix type keywords:
/// `uint`, `uint1`..`uint4`, and `uint1x1`..`uint4x4`.
fn is_hlsl_uint_type(word: &str) -> bool {
    word.strip_prefix('u').is_some_and(crate::is_hlsl_int_type)
}

/// HLSL storage/type qualifiers that may appear between `unsigned`/`signed` and `int*` (or
/// between `int*` and `unsigned`/`signed`), e.g. `unsigned static const int x;` or
/// `int const unsigned x;`.
const HLSL_TYPE_QUALIFIERS: [&str; 14] = [
    "const",
    "static",
    "uniform",
    "volatile",
    "precise",
    "groupshared",
    "extern",
    "row_major",
    "column_major",
    "nointerpolation",
    "linear",
    "centroid",
    "noperspective",
    "sample",
];

/// Lowers HLSL `unsigned int` / `unsigned intN` / `unsigned intNxM` / `int unsigned` /
/// standalone `unsigned` type specifiers to `uint` / `uintN` / `uintNxM`, and `signed int` /
/// `signed intN` / `signed intNxM` to `int` / `intN` / `intNxM`.
///
/// glslang's HLSL frontend rejects `unsigned` as a GLSL reserved word (`'unsigned' : Reserved
/// word.`). Operates on [`scopes::Token`]s so comments, string literals, preprocessor lines,
/// and identifiers containing `unsigned`/`signed` as a substring (e.g. `unsigned_flag`) are
/// never modified. Uses per-token edits so intervening comments, `#line`/`#pragma` directives,
/// and newlines are preserved verbatim.
fn lower_signed_unsigned_types_with_tokens(source: &str, toks: &[scopes::Token]) -> Option<String> {
    use crate::is_hlsl_int_type;
    use scopes::{Kind, text};

    let bytes = source.as_bytes();
    // Delete a leading sign keyword (`unsigned`/`signed`), consuming at most one following
    // horizontal space so `unsigned int x` becomes `uint x` while never touching newlines,
    // comments, or `#line`/`#pragma` directives.
    let del_leading = |tok: &scopes::Token| -> (usize, usize, String) {
        let end = if matches!(bytes.get(tok.end), Some(b' ' | b'\t')) {
            tok.end + 1
        } else {
            tok.end
        };
        (tok.start, end, String::new())
    };
    // Delete a trailing sign keyword (`int unsigned` / `int signed x`), consuming at most one
    // preceding horizontal space so `int unsigned x` becomes `uint x` while preserving newlines,
    // comments, and directives.
    let del_trailing = |tok: &scopes::Token| -> (usize, usize, String) {
        let start = if tok.start > 0 && matches!(bytes[tok.start - 1], b' ' | b'\t') {
            tok.start - 1
        } else {
            tok.start
        };
        (start, tok.end, String::new())
    };
    let skip_qualifiers = |mut j: usize| -> usize {
        while let Some(qt) = toks.get(j).filter(|qt| qt.kind == Kind::Word) {
            if HLSL_TYPE_QUALIFIERS.contains(&text(source, qt)) {
                j += 1;
            } else {
                break;
            }
        }
        j
    };

    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut k = 0usize;
    while k < toks.len() {
        let t = &toks[k];
        if t.kind != Kind::Word {
            k += 1;
            continue;
        }
        let prev_is_member_op = k > 0
            && toks[k - 1].kind == Kind::Punct
            && matches!(text(source, &toks[k - 1]), "." | "::");
        if prev_is_member_op {
            k += 1;
            continue;
        }
        let w = text(source, t);

        if w == "unsigned" {
            let j = skip_qualifiers(k + 1);
            if let Some(target) = toks.get(j).filter(|nt| nt.kind == Kind::Word) {
                let tw = text(source, target);
                if is_hlsl_int_type(tw) {
                    edits.push(del_leading(t));
                    edits.push((target.start, target.end, format!("u{tw}")));
                    k = j + 1;
                    continue;
                }
                if is_hlsl_uint_type(tw) {
                    k += 1;
                    continue;
                }
            }
            edits.push((t.start, t.end, "uint".to_string()));
            k += 1;
            continue;
        }

        if w == "signed" {
            let j = skip_qualifiers(k + 1);
            if let Some(target) = toks.get(j).filter(|nt| nt.kind == Kind::Word)
                && is_hlsl_int_type(text(source, target))
            {
                edits.push(del_leading(t));
                k = j + 1;
                continue;
            }
            k += 1;
            continue;
        }

        if is_hlsl_int_type(w) {
            let j = skip_qualifiers(k + 1);
            if let Some(sign_tok) = toks.get(j).filter(|nt| nt.kind == Kind::Word) {
                let sw = text(source, sign_tok);
                if sw == "unsigned" {
                    edits.push((t.start, t.end, format!("u{w}")));
                    edits.push(del_trailing(sign_tok));
                    k = j + 1;
                    continue;
                }
                if sw == "signed" && toks.get(j + 1).is_some_and(|nt| nt.kind == Kind::Word) {
                    edits.push(del_trailing(sign_tok));
                    k = j + 1;
                    continue;
                }
            }
        }

        k += 1;
    }

    if edits.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(source.len());
    let mut copied = 0usize;
    for (start, end, rep) in edits {
        out.push_str(&source[copied..start]);
        out.push_str(&rep);
        copied = end;
    }
    out.push_str(&source[copied..]);
    Some(out)
}

#[cfg(test)]
pub(crate) fn lower_signed_unsigned_types(source: &str) -> String {
    if !source.contains("signed") {
        return source.to_string();
    }
    let toks = scopes::tokens(source);
    lower_signed_unsigned_types_with_tokens(source, &toks).unwrap_or_else(|| source.to_string())
}

/// Functions declared to return a `const` value (`const StripData GetStripData(uint i) {..}`,
/// the Visual Effect Graph's strip helpers) without the qualifier. To FXC it says nothing of a
/// value returned by copy; glslang takes a call of such a function for a constant expression,
/// and rejects `const StripData data = GetStripData(i);` as a constant of another type.
fn plain_returns_with_tokens(source: &str, toks: &[scopes::Token]) -> Option<String> {
    use scopes::{Kind, edit, matching, text};
    let word = |k: usize| {
        toks.get(k)
            .filter(|t| t.kind == Kind::Word)
            .map(|t| text(source, t))
    };
    let punct = |k: usize| {
        toks.get(k)
            .filter(|t| t.kind == Kind::Punct)
            .map(|t| text(source, t))
    };
    let mut removed = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        // `const Type name(parameters)` outside any braces, then a body, `;` or a semantic.
        if t.depth != 0
            || word(k) != Some("const")
            || word(k + 1).is_none()
            || word(k + 2).is_none()
        {
            continue;
        }
        if punct(k + 3) != Some("(") {
            continue;
        }
        let Some(close) = matching(source, toks, k + 3) else {
            continue;
        };
        if matches!(punct(close + 1), Some("{" | ";" | ":")) {
            removed.push(t.start..t.end);
        }
    }
    if removed.is_empty() {
        return None;
    }
    Some(edit(source, removed, Vec::new()))
}

#[cfg(test)]
pub(crate) fn plain_returns(source: &str) -> String {
    if !source.contains("const") {
        return source.to_string();
    }
    let toks = scopes::tokens(source);
    plain_returns_with_tokens(source, &toks).unwrap_or_else(|| source.to_string())
}

/// Drops redundant `const` qualifiers from top-level (or `cbuffer`/`tbuffer`) `uniform const` /
/// `const uniform` shader parameter declarations. FXC accepts `uniform const` (including on
/// `sampler2D` and matrix uniforms) as an ordinary read-only uniform parameter, whereas glslang
/// tries to implicitly zero-initialize `const` globals without initializers — failing with
/// `'initializer list' : cannot implicitly initialize opaque members` on `sampler2D_f` structs
/// and risking constant-folding scalar/vector/matrix uniforms instead of binding them in `$Globals`.
pub(crate) fn strip_uniform_const_with_tokens(
    source: &str,
    toks: &[scopes::Token],
) -> Option<String> {
    use scopes::{Kind, edit, matching, text};
    let is_decl_qualifier = |w: &str| {
        matches!(
            w,
            "uniform"
                | "const"
                | "extern"
                | "volatile"
                | "precise"
                | "globallycoherent"
                | "row_major"
                | "column_major"
                | "nointerpolation"
                | "linear"
                | "centroid"
                | "noperspective"
                | "sample"
                | "snorm"
                | "unorm"
        )
    };

    let mut removed = Vec::new();
    let mut k = 0usize;
    let mut stmt_start = true;
    let mut in_cbuffer = false;
    while k < toks.len() {
        let t = &toks[k];
        if t.depth == 0 {
            in_cbuffer = false;
        }
        if t.depth == 0 && t.kind == Kind::Word && matches!(text(source, t), "cbuffer" | "tbuffer")
        {
            // Advance to `{` of this cbuffer/tbuffer and scan its depth-1 member declarations.
            while k < toks.len()
                && !(toks[k].depth == 0
                    && toks[k].kind == Kind::Punct
                    && text(source, &toks[k]) == "{")
            {
                if toks[k].kind == Kind::Punct && text(source, &toks[k]) == ";" {
                    break;
                }
                k += 1;
            }
            if k < toks.len() && toks[k].kind == Kind::Punct && text(source, &toks[k]) == "{" {
                in_cbuffer = true;
                stmt_start = true;
                k += 1;
                continue;
            }
        }
        let at_decl_scope = t.depth == 0 || (t.depth == 1 && in_cbuffer);
        if !at_decl_scope {
            stmt_start = false;
            k += 1;
            continue;
        }
        if t.kind == Kind::Punct {
            let p = text(source, t);
            if p == "[" && stmt_start {
                if let Some(close) = matching(source, toks, k) {
                    k = close + 1;
                    continue;
                }
            }
            if p == "{" {
                if let Some(close) = matching(source, toks, k) {
                    k = close + 1;
                    stmt_start = true;
                    continue;
                }
            }
            stmt_start = matches!(p, ";" | "}");
            k += 1;
            continue;
        }
        if stmt_start && t.kind == Kind::Word && is_decl_qualifier(text(source, t)) {
            let mut j = k;
            let mut saw_uniform = false;
            let mut saw_static = false;
            let mut const_spans = Vec::new();
            while j < toks.len() && toks[j].kind == Kind::Word {
                let w = text(source, &toks[j]);
                if w == "static" {
                    saw_static = true;
                    j += 1;
                    continue;
                }
                if !is_decl_qualifier(w) {
                    break;
                }
                if w == "uniform" {
                    saw_uniform = true;
                } else if w == "const" {
                    const_spans.push(toks[j].start..toks[j].end);
                }
                j += 1;
            }
            if saw_uniform && !saw_static && !const_spans.is_empty() {
                removed.extend(const_spans);
            }
            stmt_start = false;
            k = j;
            continue;
        }
        stmt_start = false;
        k += 1;
    }
    if removed.is_empty() {
        return None;
    }
    Some(edit(source, removed, Vec::new()))
}

/// Float literals with the `h` suffix (`1.0h`) written as plain float literals. FXC reads them as
/// `half`, which is `float` on desktop, so `uint * 1.0h` multiplies as floats; glslang rejects a
/// `uint` times such a literal (URP's `PackMaterialFlags`, in Terrain Lit's passes).
fn half_literals_cow(source: &str) -> std::borrow::Cow<'_, str> {
    let bytes = source.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        // A number starts with a digit, or a `.` before one, after a non-identifier byte.
        let starts = (b.is_ascii_digit()
            || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)))
            && (i == 0 || !is_ident_byte(bytes[i - 1]));
        if !starts {
            i += 1;
            continue;
        }
        let start = i;
        let hex = b == b'0' && matches!(bytes.get(i + 1), Some(b'x' | b'X'));
        let mut fractional = false;
        while i < bytes.len() {
            let c = bytes[i];
            if c.is_ascii_digit() || (hex && c.is_ascii_hexdigit()) || (hex && i == start + 1) {
                i += 1;
            } else if c == b'.' && !hex {
                fractional = true;
                i += 1;
            } else if (c == b'e' || c == b'E') && !hex {
                fractional = true;
                i += 1;
                if matches!(bytes.get(i), Some(b'+' | b'-')) {
                    i += 1;
                }
            } else {
                break;
            }
        }
        let suffixed = !hex
            && matches!(bytes.get(i), Some(b'h' | b'H'))
            && !bytes.get(i + 1).is_some_and(|&c| is_ident_byte(c));
        if suffixed {
            if out.is_empty() {
                out.reserve(source.len());
            }
            out.push_str(&source[copied..i]);
            // `1h` is a float too.
            if !fractional {
                out.push_str(".0");
            }
            i += 1;
            copied = i;
        } else {
            // The rest of the token (`1.0f`, `2u`, an identifier glued to it) stays as it is.
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
        }
    }
    if out.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }
    out.push_str(&source[copied..]);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
pub(crate) fn half_literals(source: &str) -> String {
    half_literals_cow(source).into_owned()
}

pub(crate) fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub(super) fn is_type_name(word: &str) -> bool {
    let base = word.trim_end_matches(|c: char| c.is_ascii_digit() || c == 'x');
    let dims = &word[base.len()..];
    let dims_ok = dims.is_empty()
        || dims.bytes().all(|c| c.is_ascii_digit() || c == b'x')
            && dims.as_bytes().first().is_some_and(u8::is_ascii_digit);
    dims_ok
        && matches!(
            base,
            "float"
                | "half"
                | "fixed"
                | "double"
                | "int"
                | "uint"
                | "bool"
                | "min16float"
                | "min10float"
                | "min16int"
                | "min16uint"
        )
}

/// Removes a `;` that only repeats the previous one inside braces (not in a `for (;;)`).
fn drop_empty_declarations_cow(source: &str) -> std::borrow::Cow<'_, str> {
    let bytes = source.as_bytes();
    let mut out = String::new();
    let mut copied = 0usize;
    let (mut braces, mut parens) = (0i32, 0i32);
    let mut last_significant = b' ';
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'{' => braces += 1,
            b'}' => braces -= 1,
            b'(' => parens += 1,
            b')' => parens -= 1,
            _ => {}
        }
        if b == b';' && last_significant == b';' && braces > 0 && parens == 0 {
            if out.is_empty() {
                out.reserve(source.len());
            }
            out.push_str(&source[copied..i]);
            copied = i + 1;
            i += 1;
            continue;
        }
        if b < 0x80 {
            if !b.is_ascii_whitespace() {
                last_significant = b;
            }
            i += 1;
        } else {
            let ch = source[i..].chars().next().unwrap();
            if !ch.is_whitespace() {
                last_significant = 0xff;
            }
            i += ch.len_utf8();
        }
    }
    if out.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }
    out.push_str(&source[copied..]);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
pub(crate) fn drop_empty_declarations(source: &str) -> String {
    drop_empty_declarations_cow(source).into_owned()
}

/// Drops top-level function definitions whose signature repeats an earlier one once `half` and
/// minimum precision types are read as the full types glslang gives them (the first definition
/// stays; the render pipelines define the float overload first, and on desktop half is float).
fn drop_duplicate_overloads_cow(source: &str) -> std::borrow::Cow<'_, str> {
    fn push_normalized_word(word: &str, out: &mut String) {
        if let Some(rest) = word.strip_prefix("half")
            && rest.bytes().all(|c| c.is_ascii_digit() || c == b'x')
        {
            out.push_str("float");
            out.push_str(rest);
            out.push(' ');
            return;
        }
        if word.contains("min1") {
            let mut rem = word;
            while !rem.is_empty() {
                if let Some(rest) = rem.strip_prefix("min16float") {
                    out.push_str("float");
                    rem = rest;
                } else if let Some(rest) = rem.strip_prefix("min10float") {
                    out.push_str("float");
                    rem = rest;
                } else if let Some(rest) = rem.strip_prefix("min16uint") {
                    out.push_str("uint");
                    rem = rest;
                } else if let Some(rest) = rem.strip_prefix("min16int") {
                    out.push_str("int");
                    rem = rest;
                } else if let Some(rest) = rem.strip_prefix("min12int") {
                    out.push_str("int");
                    rem = rest;
                } else {
                    let ch = rem.chars().next().unwrap();
                    out.push(ch);
                    rem = &rem[ch.len_utf8()..];
                }
            }
            out.push(' ');
            return;
        }
        out.push_str(word);
        out.push(' ');
    }

    fn normalize_into(header: &str, out: &mut String) -> bool {
        if !header.contains('(') || !header.contains(')') {
            return false;
        }
        // Locate first `(` and last `)` across non-preprocessor lines, plus the leading word.
        let mut first_word: Option<&str> = None;
        let mut first_open: Option<usize> = None;
        let mut last_close: Option<usize> = None;
        let mut offset = 0usize;
        for line in header.split_inclusive('\n') {
            let line_start = offset;
            offset += line.len();
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                continue;
            }
            if first_word.is_none() {
                first_word = trimmed.split_whitespace().next();
            }
            if first_open.is_none()
                && let Some(pos) = line.find('(')
            {
                first_open = Some(line_start + pos);
            }
            if let Some(pos) = line.rfind(')') {
                last_close = Some(line_start + pos);
            }
        }
        let (Some(open), Some(close), Some(first)) = (first_open, last_close, first_word) else {
            return false;
        };
        if open > close {
            return false;
        }
        if matches!(
            first,
            "struct" | "cbuffer" | "tbuffer" | "class" | "interface" | "namespace"
        ) {
            return false;
        }
        out.clear();
        for line in header[..=close].split_inclusive('\n') {
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                continue;
            }
            let bytes = line.as_bytes();
            let mut k = 0usize;
            while k < bytes.len() {
                let b = bytes[k];
                if b < 0x80 && b.is_ascii_whitespace() {
                    k += 1;
                    continue;
                }
                if matches!(b, b'(' | b')' | b',') {
                    out.push(b as char);
                    out.push(' ');
                    k += 1;
                    continue;
                }
                let tok_start = k;
                while k < bytes.len() {
                    let c = bytes[k];
                    if (c < 0x80 && c.is_ascii_whitespace()) || matches!(c, b'(' | b')' | b',') {
                        break;
                    }
                    k += if c < 0x80 {
                        1
                    } else {
                        let ch = line[k..].chars().next().unwrap();
                        if ch.is_whitespace() {
                            break;
                        }
                        ch.len_utf8()
                    };
                }
                if k > tok_start {
                    push_normalized_word(&line[tok_start..k], out);
                } else {
                    let ch = line[k..].chars().next().unwrap();
                    k += ch.len_utf8();
                }
            }
        }
        true
    }

    let bytes = source.as_bytes();
    let mut seen: HashSet<String> = HashSet::new();
    let mut sig_buf = String::with_capacity(128);
    let mut out = String::new();
    let mut depth = 0usize;
    // The start of the current top-level declaration (after the last `;` or `}` at depth 0).
    let mut start = 0usize;
    let mut has_non_ws = false;
    let mut starts_with_hash = false;
    let mut copied = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'{' => {
                if depth == 0 {
                    let header = &source[start..i];
                    if normalize_into(header, &mut sig_buf) {
                        if seen.contains(sig_buf.as_str()) {
                            // Skip this definition: from its header to its closing brace.
                            let mut d = 0usize;
                            let mut j = i;
                            while j < bytes.len() {
                                match bytes[j] {
                                    b'{' => d += 1,
                                    b'}' => {
                                        d -= 1;
                                        if d == 0 {
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                                j += 1;
                            }
                            if out.is_empty() {
                                out.reserve(source.len());
                            }
                            out.push_str(&source[copied..start]);
                            copied = (j + 1).min(bytes.len());
                            start = copied;
                            has_non_ws = false;
                            starts_with_hash = false;
                            i = copied;
                            continue;
                        }
                        seen.insert(sig_buf.clone());
                    }
                }
                depth += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    start = i + 1;
                    has_non_ws = false;
                    starts_with_hash = false;
                }
            }
            b';' if depth == 0 => {
                start = i + 1;
                has_non_ws = false;
                starts_with_hash = false;
            }
            b'\n' if depth == 0 => {
                if starts_with_hash {
                    start = i + 1;
                    has_non_ws = false;
                    starts_with_hash = false;
                }
            }
            _ if depth == 0 && !has_non_ws => {
                if b < 0x80 {
                    if !b.is_ascii_whitespace() {
                        has_non_ws = true;
                        starts_with_hash = b == b'#';
                    }
                } else {
                    let ch = source[i..].chars().next().unwrap();
                    if !ch.is_whitespace() {
                        has_non_ws = true;
                        starts_with_hash = false;
                    }
                    i += ch.len_utf8();
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if out.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }
    out.push_str(&source[copied..]);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
pub(crate) fn drop_duplicate_overloads(source: &str) -> String {
    drop_duplicate_overloads_cow(source).into_owned()
}
