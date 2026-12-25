use std::collections::HashMap;

use super::fxc_decls::{is_ident_byte, is_type_name};

/// The functions of a program: where each one's header starts, and its body as the byte range
/// inside its braces (top-level blocks other than `struct`/`cbuffer` bodies and initializer
/// lists).
pub(crate) fn function_bodies(source: &str) -> Vec<(usize, std::ops::Range<usize>)> {
    let bytes = source.as_bytes();
    let mut bodies = Vec::new();
    let (mut depth, mut header_start, mut open, mut function) = (0usize, 0usize, 0usize, false);
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'{' => {
                if depth == 0 {
                    let mut first: Option<&str> = None;
                    let mut has_eq = false;
                    let mut has_rparen = false;
                    for line in source[header_start..i].lines() {
                        let trimmed = line.trim_start();
                        if trimmed.starts_with('#') {
                            continue;
                        }
                        if first.is_none() {
                            first = trimmed.split_whitespace().next();
                        }
                        if !has_eq && trimmed.contains('=') {
                            has_eq = true;
                        }
                        if !has_rparen && trimmed.contains(')') {
                            has_rparen = true;
                        }
                    }
                    let first = first.unwrap_or("");
                    function =
                        !matches!(first, "struct" | "cbuffer" | "tbuffer") && !has_eq && has_rparen;
                    open = i + 1;
                }
                depth += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    if function {
                        bodies.push((header_start, open..i));
                    }
                    header_start = i + 1;
                }
            }
            b';' if depth == 0 => header_start = i + 1,
            _ => {}
        }
    }
    bodies
}

/// Where `name` occurs as an identifier in `text` (not as a member after `.`).
pub(crate) fn identifier_uses<'a>(
    text: &'a str,
    name: &'a str,
) -> impl Iterator<Item = usize> + 'a {
    let bytes = text.as_bytes();
    text.match_indices(name)
        .map(|(at, _)| at)
        .filter(move |&at| {
            let end = at + name.len();
            (at == 0 || !(is_ident_byte(bytes[at - 1]) || bytes[at - 1] == b'.'))
                && (end == bytes.len() || !is_ident_byte(bytes[end]))
        })
}

/// Scans every maximal identifier token in `text` not immediately preceded by `.`, invoking `f`
/// with `(ident, start_offset, end_offset)`.
fn scan_ident_uses<'a>(text: &'a str, mut f: impl FnMut(&'a str, usize, usize)) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if is_ident_byte(bytes[i]) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
            if start == 0 || bytes[start - 1] != b'.' {
                f(&text[start..i], start, i);
            }
        } else {
            i += 1;
        }
    }
}

/// Skips leading whitespace and `#...` preprocessor lines, returning the remaining slice.
fn skip_ws_and_pp(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if s.starts_with('#') {
            match s.find('\n') {
                Some(nl) => s = &s[nl + 1..],
                None => return "",
            }
        } else {
            return s;
        }
    }
}

/// Advances past an initializer, register/semantic, or array declarator to right after the next
/// top-level `,` (tracking `()[]{}` nesting and skipping `#...\n` lines and quoted strings).
fn skip_to_next_comma(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    let mut at_line_start = false;
    while i < bytes.len() {
        let b = bytes[i];
        if at_line_start && b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        match b {
            b'\n' => {
                at_line_start = true;
                i += 1;
            }
            b' ' | b'\t' | b'\r' => {
                i += 1;
            }
            b'"' => {
                at_line_start = false;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
            }
            b'(' | b'[' | b'{' => {
                at_line_start = false;
                depth += 1;
                i += 1;
            }
            b')' | b']' | b'}' => {
                at_line_start = false;
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b',' if depth == 0 => {
                return Some(&s[i + 1..]);
            }
            _ => {
                at_line_start = false;
                i += 1;
            }
        }
    }
    None
}

/// Parses `[uniform] type decl1 [, decl2 ...]` from a raw declaration slice, skipping `#` lines
/// without heap allocation on non-matching statements. Each simple scalar/vector declarator
/// (`name [: ...] [= ...]`, excluding arrays and function prototypes) is passed to `emit`.
fn parse_global_decls<'a>(raw: &'a str, mut emit: impl FnMut(&'a str, &'a str)) {
    let mut s = skip_ws_and_pp(raw);
    let ty;
    loop {
        let len = s.bytes().take_while(|&b| is_ident_byte(b)).count();
        if len == 0 {
            return;
        }
        let word = &s[..len];
        s = skip_ws_and_pp(&s[len..]);
        if word == "uniform" {
            continue;
        }
        ty = word;
        break;
    }
    if !is_type_name(ty) {
        return;
    }
    let mut first = true;
    while !s.is_empty() {
        s = skip_ws_and_pp(s);
        let len = s.bytes().take_while(|&b| is_ident_byte(b)).count();
        if len == 0 {
            return;
        }
        let name = &s[..len];
        s = skip_ws_and_pp(&s[len..]);
        match s.as_bytes().first() {
            // Function declaration (`float Foo(...)`): not a variable declaration at all.
            Some(b'(') if first => return,
            // Simple declarator ended by `;` (end of slice), `,`, `:`, or `=`.
            None => {
                emit(ty, name);
                return;
            }
            Some(b',') => {
                emit(ty, name);
                s = &s[1..];
            }
            Some(b':') | Some(b'=') => {
                emit(ty, name);
                match skip_to_next_comma(s) {
                    Some(rest) => s = rest,
                    None => return,
                }
            }
            // Array declarator (`float a[4], b;`): skip this declarator, continue to next `,`.
            Some(b'[') => match skip_to_next_comma(s) {
                Some(rest) => s = rest,
                None => return,
            },
            // Unexpected trailing tokens before `,` / `:` / `=` (not a simple global declaration).
            _ => return,
        }
        first = false;
    }
}

/// Globals a function writes (`_Time *= x;`, `_MainTex_ST.zw -= y;`), which FXC (Unity compiles
/// with backwards compatibility) allows as a copy of the uniform each invocation writes, and
/// glslang rejects as a write to a uniform. Each becomes a `static` copy, initialized from the
/// uniform (which keeps its name, as properties bind by name), that the functions use instead.
pub(super) fn writable_globals_cow(source: &str) -> std::borrow::Cow<'_, str> {
    let functions = function_bodies(source);
    if functions.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }
    // Declarations outside functions: `[uniform] type name [: register(..)];`, at the top level
    // or in a cbuffer; each with where its copy can be declared (after it, or after the cbuffer).
    let mut globals: Vec<(&str, &str, usize)> = Vec::new();
    let bytes = source.as_bytes();
    let (mut depth, mut start, mut cbuffer_members) = (0usize, 0usize, Vec::new());
    let mut in_cbuffer = false;
    let mut fn_idx = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        while fn_idx < functions.len() && functions[fn_idx].1.end <= i {
            fn_idx += 1;
        }
        if fn_idx < functions.len() && i >= functions[fn_idx].1.start {
            i = functions[fn_idx].1.end;
            continue;
        }
        match bytes[i] {
            b'{' => {
                if depth == 0 {
                    let header = source[start..i].trim_start();
                    in_cbuffer = header.starts_with("cbuffer") || header.starts_with("tbuffer");
                }
                depth += 1;
                start = i + 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                start = i + 1;
                if depth == 0 {
                    if !cbuffer_members.is_empty() {
                        let after = source[i + 1..]
                            .find(|c: char| !c.is_whitespace())
                            .filter(|&n| bytes[i + 1 + n] == b';')
                            .map_or(i + 1, |n| i + 2 + n);
                        for (ty, name) in cbuffer_members.drain(..) {
                            globals.push((ty, name, after));
                        }
                    }
                }
            }
            b';' => {
                if depth == 0 || (depth == 1 && in_cbuffer) {
                    parse_global_decls(&source[start..i], |ty, name| {
                        if depth == 0 {
                            globals.push((ty, name, i + 1));
                        } else {
                            cbuffer_members.push((ty, name));
                        }
                    });
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if globals.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }
    // A name declared again (FXC merges repeated declarations): its first declaration.
    let mut global_index: HashMap<&str, usize> = HashMap::with_capacity(globals.len());
    let mut deduped: Vec<(&str, &str, usize)> = Vec::with_capacity(globals.len());
    for g in globals {
        if !global_index.contains_key(g.1) {
            let idx = deduped.len();
            global_index.insert(g.1, idx);
            deduped.push(g);
        }
    }
    let globals = deduped;

    // Single linear scan over all function headers and bodies: find globals written by at least
    // one function that sees them (not shadowed by a parameter or local of the same name).
    let mut shadowed_stamp = vec![0u32; globals.len()];
    let mut is_written = vec![false; globals.len()];
    let mut fn_writes: Vec<usize> = Vec::new();
    for (fn_i, (header, body)) in functions.iter().enumerate() {
        let stamp = (fn_i as u32) + 1;
        fn_writes.clear();
        scan_ident_uses(&source[*header..body.start], |ident, _, _| {
            if let Some(&gi) = global_index.get(ident) {
                shadowed_stamp[gi] = stamp;
            }
        });
        let text = &source[body.clone()];
        let tb = text.as_bytes();
        scan_ident_uses(text, |ident, at, end| {
            let Some(&gi) = global_index.get(ident) else {
                return;
            };
            if shadowed_stamp[gi] == stamp {
                return;
            }
            let before = text[..at].trim_end();
            let prev_word = before
                .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .next()
                .unwrap_or("");
            if is_type_name(prev_word) {
                shadowed_stamp[gi] = stamp;
                return;
            }
            if is_written[gi] {
                return;
            }
            let mut after_end = end;
            // A swizzle or member: `.xyzw`.
            if tb.get(after_end) == Some(&b'.') {
                after_end += 1;
                while after_end < tb.len() && is_ident_byte(tb[after_end]) {
                    after_end += 1;
                }
            }
            let after = text[after_end..].trim_start();
            let written_here = (after.starts_with('=') && !after.starts_with("=="))
                || ["+=", "-=", "*=", "/=", "%=", "++", "--"]
                    .iter()
                    .any(|op| after.starts_with(op))
                || before.ends_with("++")
                || before.ends_with("--");
            if written_here {
                fn_writes.push(gi);
            }
        });
        for &gi in &fn_writes {
            if shadowed_stamp[gi] != stamp {
                is_written[gi] = true;
            }
        }
    }

    let written: Vec<(&str, &str, usize)> = globals
        .into_iter()
        .enumerate()
        .filter_map(|(gi, g)| is_written[gi].then_some(g))
        .collect();
    if written.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }

    // The functions that see a global: not those with a parameter or local of its name.
    let sees = |header: usize, body: &std::ops::Range<usize>, name: &str| {
        identifier_uses(&source[header..body.start], name)
            .next()
            .is_none()
            && !identifier_uses(&source[body.clone()], name).any(|at| {
                let before = source[body.start..body.start + at].trim_end();
                let word = before
                    .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .next()
                    .unwrap_or("");
                is_type_name(word)
            })
    };
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for &(ty, name, at) in &written {
        edits.push((at, at, format!("\nstatic {ty} {name}__unbound = {name};\n")));
        for (header, body) in &functions {
            if !sees(*header, body, name) {
                continue;
            }
            for at in identifier_uses(&source[body.clone()], name) {
                let at = body.start + at;
                edits.push((at, at + name.len(), format!("{name}__unbound")));
            }
        }
    }
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(source.len() + 64 * edits.len());
    let mut copied = 0;
    for (start, end, text) in edits {
        out.push_str(&source[copied..start]);
        out.push_str(&text);
        copied = end;
    }
    out.push_str(&source[copied..]);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
pub(crate) fn writable_globals(source: &str) -> String {
    writable_globals_cow(source).into_owned()
}

/// A constructor alone as a statement (`half4(c.rgb, 1.0);`, its value unused), which FXC takes
/// as an expression and glslang as a broken declaration: it is parenthesized.
pub(super) fn constructor_statements_cow(source: &str) -> std::borrow::Cow<'_, str> {
    let bytes = source.as_bytes();
    let mut edits = Vec::new();
    for (_, body) in function_bodies(source) {
        let mut i = body.start;
        while i < body.end {
            if !(bytes[i].is_ascii_alphabetic() && (i == 0 || !is_ident_byte(bytes[i - 1]))) {
                i += 1;
                continue;
            }
            let mut end = i;
            while end < body.end && is_ident_byte(bytes[end]) {
                end += 1;
            }
            if bytes.get(end) == Some(&b'(') && is_type_name(&source[i..end]) {
                let previous = source[body.start..i]
                    .trim_end()
                    .bytes()
                    .last()
                    .unwrap_or(b'{');
                if matches!(previous, b';' | b'{' | b'}') {
                    let mut parens = 0;
                    let mut close = end;
                    while close < body.end {
                        match bytes[close] {
                            b'(' => parens += 1,
                            b')' => {
                                parens -= 1;
                                if parens == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        close += 1;
                    }
                    if close < body.end && source[close + 1..body.end].trim_start().starts_with(';')
                    {
                        edits.push(i);
                        edits.push(close + 1);
                    }
                }
            }
            i = end;
        }
    }
    if edits.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len() + edits.len());
    let mut copied = 0;
    for (n, at) in edits.into_iter().enumerate() {
        out.push_str(&source[copied..at]);
        out.push(if n % 2 == 0 { '(' } else { ')' });
        copied = at;
    }
    out.push_str(&source[copied..]);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
pub(crate) fn constructor_statements(source: &str) -> String {
    constructor_statements_cow(source).into_owned()
}
