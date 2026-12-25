use super::fxc_decls::is_type_name;

/// Removes `cbuffer UnityInstancing_*` blocks whose sole struct-array body has no fields (which
/// Unity's `UnityInstancing` headers emit under options like `nomatrices` or `nolightmap` and
/// which glslang compiles into SPIR-V block arrays missing `ArrayStride`), preserving newlines.
pub(super) fn strip_empty_instancing_cbuffers(text: String) -> String {
    const NEEDLE: &str = "UnityInstancing_";
    if !text.contains(NEEDLE) {
        return text;
    }
    let bytes = text.as_bytes();
    let mut edits: Vec<(usize, usize)> = Vec::new();
    let mut search = 0;
    while let Some(rel) = text[search..].find(NEEDLE) {
        let name_start = search + rel;
        search = name_start + NEEDLE.len();
        // Must be preceded by `cbuffer` + whitespace.
        let mut p = name_start;
        while p > 0 && bytes[p - 1].is_ascii_whitespace() {
            p -= 1;
        }
        if p < 7 || &bytes[p - 7..p] != b"cbuffer" {
            continue;
        }
        let kw_start = p - 7;
        if kw_start > 0
            && (bytes[kw_start - 1].is_ascii_alphanumeric() || bytes[kw_start - 1] == b'_')
        {
            continue;
        }
        // Advance past the cbuffer name and optional `: register(...)` to `{`.
        let mut q = search;
        while q < bytes.len() && bytes[q] != b'{' && bytes[q] != b';' {
            q += 1;
        }
        if q >= bytes.len() || bytes[q] != b'{' {
            continue;
        }
        let cb_open = q;
        let Some(cb_close) = find_matching_brace(bytes, cb_open) else {
            continue;
        };
        let mut cb_end = cb_close + 1;
        let mut after = cb_end;
        while after < bytes.len() && bytes[after].is_ascii_whitespace() {
            after += 1;
        }
        if after < bytes.len() && bytes[after] == b';' {
            cb_end = after + 1;
        }
        if cbuffer_has_only_empty_struct(&bytes[cb_open + 1..cb_close]) {
            edits.push((kw_start, cb_end));
        }
        search = cb_end;
    }
    if edits.is_empty() {
        return text;
    }
    let mut out = text.into_bytes();
    for (s, e) in edits {
        for b in &mut out[s..e] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    // SAFETY: only ASCII non-newline bytes in ASCII ranges were replaced with ASCII space.
    String::from_utf8(out).expect("ASCII replacement preserves UTF-8")
}

fn find_matching_brace(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'"' => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn cbuffer_has_only_empty_struct(body: &[u8]) -> bool {
    let mut i = skip_ws_and_directives(body, 0);
    if i >= body.len() {
        return true;
    }
    if !body[i..].starts_with(b"struct") {
        return false;
    }
    i += 6;
    if i < body.len() && (body[i].is_ascii_alphanumeric() || body[i] == b'_') {
        return false;
    }
    // Optional struct tag name before `{`.
    while i < body.len() && body[i] != b'{' {
        if body[i] == b';' {
            return false;
        }
        i += 1;
    }
    if i >= body.len() {
        return false;
    }
    let Some(s_close) = find_matching_brace(body, i) else {
        return false;
    };
    // The struct body must contain only whitespace, `;`, or `#line ...` directives.
    let inner = &body[i + 1..s_close];
    let mut j = 0;
    while j < inner.len() {
        j = skip_ws_and_directives(inner, j);
        if j < inner.len() {
            if inner[j] == b';' {
                j += 1;
            } else {
                return false;
            }
        }
    }
    // After `}`, expect the array declarator (`name[N];`) and nothing else.
    let mut k = s_close + 1;
    while k < body.len() && body[k] != b';' {
        if body[k] == b'{' || body[k] == b'}' {
            return false;
        }
        k += 1;
    }
    if k < body.len() && body[k] == b';' {
        k += 1;
    }
    skip_ws_and_directives(body, k) == body.len()
}

fn skip_ws_and_directives(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if bytes[i] == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            break;
        }
    }
    i
}

/// A struct member `boolN name : SEMANTIC;` (a varying or vertex input): FXC passes it as an
/// integer, which interpolates flat; SPIR-V allows no bool in a stage's inputs and outputs. It
/// becomes `nointerpolation uintN`, which converts to and from bool as FXC's did. System values
/// (`SV_*`, `VFACE`) keep their type.
pub(super) fn flat_bool_varyings_cow(source: &str) -> std::borrow::Cow<'_, str> {
    if !source.contains("bool") {
        return std::borrow::Cow::Borrowed(source);
    }
    let bytes = source.as_bytes();
    let ident = |at: usize| -> usize {
        let mut end = at;
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            end += 1;
        }
        end
    };
    let skip_space = |mut at: usize| -> usize {
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        at
    };
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while let Some(found) = source[i..].find("bool") {
        let at = i + found;
        i = at + 4;
        if at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_') {
            continue;
        }
        let type_end = ident(at);
        let dims = &source[at + 4..type_end];
        if !(dims.is_empty() || matches!(dims, "1" | "2" | "3" | "4")) {
            continue;
        }
        let name_start = skip_space(type_end);
        let name_end = ident(name_start);
        if name_end == name_start {
            continue;
        }
        let colon = skip_space(name_end);
        if bytes.get(colon) != Some(&b':') {
            continue;
        }
        let semantic_start = skip_space(colon + 1);
        let semantic_end = ident(semantic_start);
        let semantic = &source[semantic_start..semantic_end];
        if semantic.is_empty()
            || semantic.len() >= 3 && semantic[..3].eq_ignore_ascii_case("SV_")
            || semantic.eq_ignore_ascii_case("VFACE")
        {
            continue;
        }
        if bytes.get(skip_space(semantic_end)) != Some(&b';') {
            continue;
        }
        if out.is_empty() {
            out.reserve(source.len() + 64);
        }
        out.push_str(&source[copied..at]);
        out.push_str("nointerpolation uint");
        out.push_str(dims);
        copied = type_end;
    }
    if out.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }
    out.push_str(&source[copied..]);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
pub(crate) fn flat_bool_varyings(source: &str) -> String {
    flat_bool_varyings_cow(source).into_owned()
}

/// A member's semantic that is a type name once expanded (`fixed3 other : fixed3;`, the macro
/// becoming `half3`), which FXC takes as any semantic and glslang does not parse: it becomes the
/// user semantic `UNBOUND_<type>`.
pub(super) fn rename_type_semantics_cow(source: &str) -> std::borrow::Cow<'_, str> {
    let mut out = String::new();
    let mut copied = 0usize;
    let mut pos = 0usize;
    while let Some(rel) = source[pos..].find(':') {
        let colon = pos + rel;
        let after = &source[colon + 1..];
        let trimmed = after.trim_start();
        let word_len = trimmed
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(trimmed.len());
        let word = &trimmed[..word_len];
        if is_type_name(word) && trimmed[word_len..].trim_start().starts_with(';') {
            if out.is_empty() {
                out.reserve(source.len() + 64);
            }
            let skipped = after.len() - trimmed.len();
            let word_start = colon + 1 + skipped;
            out.push_str(&source[copied..word_start]);
            out.push_str("UNBOUND_");
            out.push_str(word);
            copied = word_start + word_len;
            pos = copied;
        } else {
            pos = colon + 1;
        }
    }
    if out.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }
    out.push_str(&source[copied..]);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
pub(crate) fn rename_type_semantics(source: &str) -> String {
    rename_type_semantics_cow(source).into_owned()
}

/// Renames `SV_Target` / `SV_Target<n>` semantics on members of a vertex-to-fragment interpolator
/// struct (identified by also carrying a varying semantic such as `SV_POSITION`, `POSITION`, or
/// `TEXCOORD*`) to `UNBOUND_VARYING_<semantic>`. FXC treats `SV_Target` on a `v2f` struct member
/// as an ordinary varying semantic, whereas glslang assigns it fragment input location 0 and fails
/// SPIR-V validation when `TEXCOORD0` also occupies location 0. Fragment return semantics and
/// MRT fragment output structs (which never carry `SV_POSITION`/`POSITION`/`TEXCOORD*`) are left
/// untouched.
pub(super) fn rename_varying_target_semantics_cow(source: &str) -> std::borrow::Cow<'_, str> {
    let bytes = source.as_bytes();
    if !bytes
        .windows(9)
        .any(|w| w.eq_ignore_ascii_case(b"sv_target"))
    {
        return std::borrow::Cow::Borrowed(source);
    }

    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut replacements: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0usize;

    while let Some(rel) = source[pos..].find("struct") {
        let kw = pos + rel;
        let kw_end = kw + 6;
        let prev_ok = kw == 0 || !is_ident(bytes[kw - 1]);
        let next_ok = bytes.get(kw_end).is_some_and(|b| !is_ident(*b));
        if !prev_ok || !next_ok {
            pos = kw_end;
            continue;
        }
        // Advance past optional struct name to `{`.
        let mut cursor = kw_end;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor < bytes.len() && is_ident(bytes[cursor]) {
            while cursor < bytes.len() && is_ident(bytes[cursor]) {
                cursor += 1;
            }
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
        }
        if bytes.get(cursor) != Some(&b'{') {
            pos = kw_end;
            continue;
        }
        let body_start = cursor + 1;
        let mut depth = 1usize;
        let mut scan = body_start;
        while scan < bytes.len() && depth > 0 {
            match bytes[scan] {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            scan += 1;
        }
        if depth != 0 {
            break;
        }
        let body_end = scan - 1;
        let body = &source[body_start..body_end];

        let mut has_varying_semantic = false;
        let mut target_spans: Vec<(usize, usize)> = Vec::new();
        let mut bpos = 0usize;
        while let Some(crel) = body[bpos..].find(':') {
            let colon = bpos + crel;
            let after = &body[colon + 1..];
            let trimmed = after.trim_start();
            let word_len = trimmed
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(trimmed.len());
            let sem = &trimmed[..word_len];
            if !sem.is_empty() && trimmed[word_len..].trim_start().starts_with(';') {
                if sem.eq_ignore_ascii_case("SV_POSITION")
                    || sem.eq_ignore_ascii_case("POSITION")
                    || sem.eq_ignore_ascii_case("POSITION0")
                    || (sem.len() >= 8 && sem[..8].eq_ignore_ascii_case("TEXCOORD"))
                {
                    has_varying_semantic = true;
                } else if sem.len() >= 9
                    && sem[..9].eq_ignore_ascii_case("SV_TARGET")
                    && sem[9..].bytes().all(|b| b.is_ascii_digit())
                {
                    let skipped = after.len() - trimmed.len();
                    let abs_start = body_start + colon + 1 + skipped;
                    target_spans.push((abs_start, abs_start + word_len));
                }
            }
            bpos = colon + 1;
        }
        if has_varying_semantic && !target_spans.is_empty() {
            replacements.extend(target_spans);
        }
        pos = scan;
    }

    if replacements.is_empty() {
        return std::borrow::Cow::Borrowed(source);
    }

    let mut out = String::with_capacity(source.len() + replacements.len() * 16);
    let mut copied = 0usize;
    for (start, end) in replacements {
        out.push_str(&source[copied..start]);
        out.push_str("UNBOUND_VARYING_");
        out.push_str(&source[start..end]);
        copied = end;
    }
    out.push_str(&source[copied..]);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
pub(crate) fn rename_varying_target_semantics(source: &str) -> String {
    rename_varying_target_semantics_cow(source).into_owned()
}
