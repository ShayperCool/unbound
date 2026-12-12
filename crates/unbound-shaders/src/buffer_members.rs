//! Buffer and storage-texture (`RWTexture*`) members of structs (`struct APVResources {
//! StructuredBuffer<int> index; ... }`, `struct APVResourcesRW { RWTexture3D<float4> L0_L1Rx; ... }`,
//! URP's Adaptive Probe Volume resources): HLSL resolves a resource held in a struct statically to
//! the global it was given, whereas glslang cannot hold a buffer in a struct at all ("could not
//! create assignment") and flattens `RWTexture*` struct fields into storage-image function
//! parameters whose format/access cannot be specialized per global. A buffer or storage-texture
//! member that every assignment in the program gives the same global resource is that global: its
//! declaration and assignments are dropped and its uses read the global. An unused buffer or
//! storage-texture member (never assigned and never read) is also dropped so dead struct fields do
//! not become storage-image parameters. A member given several globals, or anything but a global,
//! is left as it is, and glslang or kernel fitting reports the program.
use crate::{function_bodies, identifier_uses, is_ident_byte};
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

/// The buffer types glslang compiles as storage blocks (read-only textures and typed `Buffer`s in
/// structs are flattened by glslang itself).
const BUFFER_TYPES: &[&str] = &[
    "StructuredBuffer",
    "RWStructuredBuffer",
    "ByteAddressBuffer",
    "RWByteAddressBuffer",
    "AppendStructuredBuffer",
    "ConsumeStructuredBuffer",
    "RasterizerOrderedStructuredBuffer",
    "RasterizerOrderedByteAddressBuffer",
];

/// Storage-texture types whose format/access depend on the bound global texture and therefore
/// cannot be passed through function parameters after struct flattening.
const RW_TEXTURE_TYPES: &[&str] = &[
    "RWTexture1D",
    "RWTexture1DArray",
    "RWTexture2D",
    "RWTexture2DArray",
    "RWTexture3D",
    "RasterizerOrderedTexture1D",
    "RasterizerOrderedTexture1DArray",
    "RasterizerOrderedTexture2D",
    "RasterizerOrderedTexture2DArray",
    "RasterizerOrderedTexture3D",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResourceKind {
    Buffer,
    RwTexture,
}

/// A buffer or storage-texture member of a top-level struct: the struct, the member, its kind and
/// its declaration's range (through its `;`).
struct Member {
    owner: String,
    name: String,
    kind: ResourceKind,
    declaration: Range<usize>,
}

/// Whether a declaration (`StructuredBuffer < int > index` or `RWTexture3D<float4> L0_L1Rx`) has a
/// buffer or storage-texture type; its kind and name (the last identifier).
fn resource_declaration(text: &str) -> Option<(ResourceKind, String)> {
    let mut text = text.trim();
    loop {
        let stripped = ["globallycoherent", "uniform"].iter().find_map(|qual| {
            text.strip_prefix(qual)
                .filter(|r| r.starts_with(char::is_whitespace))
                .map(str::trim_start)
        });
        match stripped {
            Some(rest) => text = rest,
            None => break,
        }
    }
    let first: String = text
        .chars()
        .take_while(|&c| is_ident_byte(c as u8))
        .collect();
    let kind = if BUFFER_TYPES.contains(&first.as_str()) {
        ResourceKind::Buffer
    } else if RW_TEXTURE_TYPES.contains(&first.as_str()) {
        ResourceKind::RwTexture
    } else {
        return None;
    };
    let name: String = text
        .chars()
        .rev()
        .skip_while(|c| c.is_whitespace())
        .take_while(|&c| is_ident_byte(c as u8))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    (!name.is_empty() && name != first).then_some((kind, name))
}

/// Top-level declarations of buffers and storage textures so a global referenced earlier in the
/// file (e.g. a helper included before the compute file's `RWTexture*` declarations) can be hoisted
/// above its first substituted use.
struct GlobalDecl {
    range: Range<usize>,
    text: String,
}

/// Joins non-preprocessor lines (dropping `#...` directives such as `#line`) into a single string.
fn strip_preprocessor_lines(raw: &str) -> String {
    raw.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Byte offset of the first non-empty, non-preprocessor line within `raw` (anchored at `base`).
fn first_non_directive_offset(raw: &str, base: usize) -> usize {
    raw.split_inclusive('\n')
        .scan(base, |pos, line| {
            let start = *pos;
            *pos += line.len();
            Some((start, line))
        })
        .find(|(_, line)| {
            let t = line.trim_start();
            !t.is_empty() && !t.starts_with('#')
        })
        .map(|(start, _)| start)
        .unwrap_or(base)
}

/// Every buffer or storage-texture member declared in top-level `struct` bodies.
fn struct_resource_members(source: &str, struct_list: &[(String, Range<usize>)]) -> Vec<Member> {
    let mut members = Vec::new();
    for (owner, body) in struct_list {
        let body_text = &source[body.clone()];
        if !body_text.contains("Buffer")
            && !body_text.contains("RWTexture")
            && !body_text.contains("RasterizerOrderedTexture")
        {
            continue;
        }
        let mut start = body.start;
        for (offset, _) in body_text.match_indices(';') {
            let end = body.start + offset + 1;
            let raw = &source[start..end - 1];
            let statement = strip_preprocessor_lines(raw);
            if let Some((kind, name)) =
                resource_declaration(statement.trim().split(':').next().unwrap_or(""))
            {
                let decl_offset = first_non_directive_offset(raw, start);
                members.push(Member {
                    owner: owner.clone(),
                    name,
                    kind,
                    declaration: decl_offset..end,
                });
            }
            start = end;
        }
    }
    members
}

/// Whether `source` declares any top-level struct with a storage-texture (`RWTexture*` /
/// `RasterizerOrderedTexture*`) member: glslang accepts such structs by flattening them into
/// storage-image function parameters, so programs with them prefer [`buffer_members`] first.
#[cfg(test)]
pub(crate) fn has_rw_texture_member(source: &str) -> bool {
    if !source.contains("RWTexture") && !source.contains("RasterizerOrderedTexture") {
        return false;
    }
    let struct_list = structs(source);
    struct_resource_members(source, &struct_list)
        .iter()
        .any(|m| m.kind == ResourceKind::RwTexture)
}

/// The top-level `struct` bodies: each struct's name and the byte range inside its braces.
fn structs(source: &str) -> Vec<(String, Range<usize>)> {
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b's' if depth == 0
                && source[i..].starts_with("struct")
                && (i == 0 || !is_ident_byte(bytes[i - 1]))
                && bytes.get(i + 6).is_some_and(|b| b.is_ascii_whitespace()) =>
            {
                let rest = &source[i + 6..];
                let name: String = rest
                    .trim_start()
                    .chars()
                    .take_while(|&c| is_ident_byte(c as u8))
                    .collect();
                let Some(open) = source[i..].find(['{', ';']).map(|o| i + o) else {
                    break;
                };
                if bytes[open] == b'{' && !name.is_empty() {
                    let mut level = 0usize;
                    let mut close = open;
                    for (j, &b) in bytes.iter().enumerate().skip(open) {
                        match b {
                            b'{' => level += 1,
                            b'}' => {
                                level -= 1;
                                if level == 0 {
                                    close = j;
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    if close > open {
                        found.push((name, open + 1..close));
                        i = close + 1;
                        continue;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    found
}

/// Advances past an initializer `= <expr>` (skipping balanced `()`, `[]`, `{}`) to the next
/// top-level `,` or `;` (or end of slice). Returns `(after_initializer, was_brace_init)`.
fn skip_initializer(tail: &str) -> (&str, bool) {
    let Some(after_eq) = tail.strip_prefix('=') else {
        return (tail, false);
    };
    let expr = after_eq.trim_start();
    let brace_init = expr.starts_with('{');
    let mut parens = 0usize;
    let mut brackets = 0usize;
    let mut braces = 0usize;
    for (i, b) in expr.bytes().enumerate() {
        match b {
            b'(' => parens += 1,
            b')' => parens = parens.saturating_sub(1),
            b'[' => brackets += 1,
            b']' => brackets = brackets.saturating_sub(1),
            b'{' => braces += 1,
            b'}' => braces = braces.saturating_sub(1),
            b',' | b';' if parens == 0 && brackets == 0 && braces == 0 => {
                return (&expr[i..], brace_init);
            }
            _ => {}
        }
    }
    ("", brace_init)
}

/// The names declared with type `owner` in `text` (`APVResources apvRes`, a parameter or a local,
/// including comma-separated local lists with optional initializers such as
/// `APVResources a = (APVResources)0, b;`). Also reports whether any declarator of `owner` is an
/// array (`S arr[2]`) or uses a brace initializer (`S s = { ... }`), which direct `var.member`
/// rewriting does not track.
fn variables_of(text: &str, owner: &str) -> (HashSet<String>, bool) {
    let mut names = HashSet::new();
    let mut indirect = false;
    for at in identifier_uses(text, owner) {
        let rest = &text[at + owner.len()..];
        let trimmed = rest.trim_start();
        if trimmed.len() == rest.len() {
            continue;
        }
        let name: String = trimmed
            .chars()
            .take_while(|&c| is_ident_byte(c as u8))
            .collect();
        if !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) {
            let after_first = trimmed[name.len()..].trim_start();
            // Function definition/call return type (`S MakeS(...)`) is not a variable.
            if after_first.starts_with('(') {
                continue;
            }
            if after_first.starts_with('[') {
                indirect = true;
            }
            names.insert(name);
            let (mut tail, brace_init) = skip_initializer(after_first);
            if brace_init {
                indirect = true;
            }
            tail = tail.trim_start();
            while let Some(after_comma) = tail.strip_prefix(',') {
                let next = after_comma.trim_start();
                let extra: String = next
                    .chars()
                    .take_while(|&c| is_ident_byte(c as u8))
                    .collect();
                if extra.is_empty() || extra.starts_with(|c: char| c.is_ascii_digit()) {
                    break;
                }
                let after_extra = next[extra.len()..].trim_start();
                if after_extra.starts_with('[') {
                    indirect = true;
                }
                if after_extra.starts_with([',', ';', '=', '[']) {
                    names.insert(extra);
                    let rest_after_brackets = if after_extra.starts_with('[') {
                        after_extra
                            .find(']')
                            .map(|c| after_extra[c + 1..].trim_start())
                            .unwrap_or("")
                    } else {
                        after_extra
                    };
                    let (next_tail, extra_brace) = skip_initializer(rest_after_brackets);
                    if extra_brace {
                        indirect = true;
                    }
                    tail = next_tail.trim_start();
                } else {
                    break;
                }
            }
        }
    }
    (names, indirect)
}

/// Whether `byte_pos` lies on a preprocessor directive line (`#...`, e.g. `#line 1 "Foo.hlsl"`).
fn is_on_preprocessor_line(source: &str, byte_pos: usize) -> bool {
    let line_start = source[..byte_pos].rfind('\n').map_or(0, |p| p + 1);
    source[line_start..byte_pos].trim_start().starts_with('#')
}

/// Whether `owner` is used indirectly outside direct function-local/parameter `var.member`
/// declarations (nested inside another struct, declared as a top-level variable such as
/// `static S g;` or `struct S { ... } g;`, or declared as an array / brace-initialized inside a
/// function).
fn owner_has_indirect_use(
    source: &str,
    owner: &str,
    scopes: &[Range<usize>],
    struct_list: &[(String, Range<usize>)],
) -> bool {
    // Nested struct member (`struct Outer { S inner; };`) or trailing declarator
    // (`struct S { ... } g;`).
    for (name, body) in struct_list {
        if name == owner
            && let Some(semi) = source[body.end + 1..].find(';')
        {
            let trailing = strip_preprocessor_lines(&source[body.end + 1..body.end + 1 + semi]);
            if !trailing.trim().is_empty() {
                return true;
            }
        }
        for rel in identifier_uses(&source[body.clone()], owner) {
            if !is_on_preprocessor_line(source, body.start + rel) {
                return true;
            }
        }
    }
    // Top-level variable (`static S g;`, `S g;`) outside functions and struct definitions.
    for at in identifier_uses(source, owner) {
        if is_on_preprocessor_line(source, at)
            || scopes.iter().any(|s| s.contains(&at))
            || struct_list.iter().any(|(_, b)| b.contains(&at))
        {
            continue;
        }
        let before = source[..at].trim_end();
        if before.ends_with("struct")
            && before
                .as_bytes()
                .get(before.len().saturating_sub(7))
                .is_none_or(|&b| before.len() == 6 || !is_ident_byte(b))
        {
            continue;
        }
        // Exempt top-level function forward declarations (`S MakeS(...);`, `void F(S x);`):
        // find the enclosing top-level `;`-terminated statement.
        let stmt_start = source[..at].rfind([';', '}']).map_or(0, |p| p + 1);
        let stmt_end = source[at..].find(';').map_or(source.len(), |p| at + p);
        let stmt = strip_preprocessor_lines(&source[stmt_start..stmt_end]);
        let trimmed = stmt.trim();
        if let Some(paren) = trimmed.find('(')
            && !trimmed[..paren].contains('=')
            && trimmed.ends_with(')')
        {
            continue;
        }
        return true;
    }
    false
}

/// Function names declared with return type `owner` (e.g. `APVResources FillAPVResources(...)`).
fn functions_returning(source: &str, owner: &str) -> HashSet<String> {
    let mut names = HashSet::new();
    for at in identifier_uses(source, owner) {
        if is_on_preprocessor_line(source, at) {
            continue;
        }
        let rest = &source[at + owner.len()..];
        let trimmed = rest.trim_start();
        if trimmed.len() == rest.len() {
            continue;
        }
        let name: String = trimmed
            .chars()
            .take_while(|&c| is_ident_byte(c as u8))
            .collect();
        if !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && trimmed[name.len()..].trim_start().starts_with('(')
        {
            names.insert(name);
        }
    }
    names
}

/// Whether `).<member>` appears in `text` on a parenthesized expression or call that can produce
/// `owner` (e.g. `MakeS().tex`, `(cond ? a : b).tex`, `((S)x).tex`), without false-positiving on
/// unrelated receivers such as `GetOther().index`.
fn has_paren_member_access(
    text: &str,
    owner: &str,
    member: &str,
    vars: &HashSet<String>,
    returning_owner: &HashSet<String>,
) -> bool {
    let bytes = text.as_bytes();
    for (at, _) in text.match_indices(member) {
        let end = at + member.len();
        if end < bytes.len() && is_ident_byte(bytes[end]) {
            continue;
        }
        if at > 0 && is_ident_byte(bytes[at - 1]) {
            continue;
        }
        let mut j = at;
        while j > 0 && bytes[j - 1].is_ascii_whitespace() {
            j -= 1;
        }
        if j == 0 || bytes[j - 1] != b'.' {
            continue;
        }
        j -= 1;
        while j > 0 && bytes[j - 1].is_ascii_whitespace() {
            j -= 1;
        }
        if j == 0 || bytes[j - 1] != b')' {
            continue;
        }
        // Walk back from the matching `)` to its opening `(`.
        let close = j - 1;
        let mut depth = 0usize;
        let mut open = None;
        for k in (0..=close).rev() {
            match bytes[k] {
                b')' => depth += 1,
                b'(' => {
                    depth -= 1;
                    if depth == 0 {
                        open = Some(k);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(open) = open else {
            continue;
        };
        // Check if this is a call to a function returning `owner` (`MakeS(...).member`).
        let before = text[..open].trim_end();
        let callee: String = before
            .chars()
            .rev()
            .take_while(|&c| is_ident_byte(c as u8))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if !callee.is_empty() && returning_owner.contains(&callee) {
            return true;
        }
        // Check if the parenthesized expression references any `owner` variable, function
        // returning `owner`, or cast to `owner` (`(cond ? a : b).member`, `((S)0).member`).
        let inside = &text[open + 1..close];
        if identifier_uses(inside, owner).next().is_some()
            || vars
                .iter()
                .any(|v| identifier_uses(inside, v).next().is_some())
            || returning_owner
                .iter()
                .any(|f| identifier_uses(inside, f).next().is_some())
        {
            return true;
        }
    }
    false
}

/// `variable.member` occurrences in `text`: where each starts and ends.
fn member_uses(text: &str, variable: &str, member: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    identifier_uses(text, variable)
        .filter_map(|at| {
            let mut j = at + variable.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j) != Some(&b'.') {
                return None;
            }
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let end = j + member.len();
            (text[j..].starts_with(member) && (end == bytes.len() || !is_ident_byte(bytes[end])))
                .then_some(at..end)
        })
        .collect()
}

/// An assignment `<use> = <identifier>;` starting at a member use: the identifier and the range
/// through the `;`. None for any other use (a read, `==`, a compound or non-identifier write).
fn assignment(text: &str, use_end: usize) -> Option<(String, usize)> {
    let rest = &text[use_end..];
    let after = rest.trim_start();
    if !after.starts_with('=') || after.starts_with("==") {
        return None;
    }
    let value_start = use_end + (rest.len() - after.len()) + 1;
    let semicolon = value_start + text[value_start..].find(';')?;
    let value = text[value_start..semicolon].trim();
    (!value.is_empty() && value.bytes().all(is_ident_byte))
        .then(|| (value.to_string(), semicolon + 1))
}

/// Writes in every write of a member that is not `= <identifier>` (`+=` and the like on a buffer
/// are not HLSL, but an out-argument or a non-identifier value would be).
fn written_otherwise(text: &str, use_end: usize) -> bool {
    let after = text[use_end..].trim_start();
    after.starts_with('=') && !after.starts_with("==") && assignment(text, use_end).is_none()
}

/// The program with every buffer or storage-texture struct member that is given one global
/// resource replaced by it (and unused ones dropped), together with whether any top-level struct
/// declares a storage-texture (`RWTexture*` / `RasterizerOrderedTexture*`) member.
pub(crate) fn buffer_members_detail(source: &str) -> (std::borrow::Cow<'_, str>, bool) {
    if !source.contains("Buffer")
        && !source.contains("RWTexture")
        && !source.contains("RasterizerOrderedTexture")
    {
        return (std::borrow::Cow::Borrowed(source), false);
    }
    let struct_list = structs(source);
    let members = struct_resource_members(source, &struct_list);
    if members.is_empty() {
        return (std::borrow::Cow::Borrowed(source), false);
    }
    let has_rw_texture = members.iter().any(|m| m.kind == ResourceKind::RwTexture);
    (
        std::borrow::Cow::Owned(buffer_members_inner(source, struct_list, members)),
        has_rw_texture,
    )
}

#[cfg(test)]
pub(crate) fn buffer_members(source: &str) -> String {
    buffer_members_detail(source).0.into_owned()
}

fn buffer_members_inner(
    source: &str,
    struct_list: Vec<(String, Range<usize>)>,
    members: Vec<Member>,
) -> String {
    let functions = function_bodies(source);
    // Top-level buffer and storage-texture declarations (outside struct bodies and functions).
    let mut buffer_globals: std::collections::HashMap<String, GlobalDecl> =
        std::collections::HashMap::new();
    let mut rw_texture_globals: std::collections::HashMap<String, GlobalDecl> =
        std::collections::HashMap::new();
    let mut statement_start = 0usize;
    let mut depth = 0usize;
    for (i, b) in source.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    statement_start = i + 1;
                }
            }
            b';' if depth == 0 => {
                let raw_statement = &source[statement_start..i];
                let statement = strip_preprocessor_lines(raw_statement);
                let trimmed = statement.trim();
                if let Some((kind, name)) =
                    resource_declaration(trimmed.split(':').next().unwrap_or(""))
                {
                    let decl_offset = first_non_directive_offset(raw_statement, statement_start);
                    let decl = GlobalDecl {
                        range: decl_offset..i + 1,
                        text: format!("{trimmed};"),
                    };
                    match kind {
                        ResourceKind::Buffer => buffer_globals.insert(name, decl),
                        ResourceKind::RwTexture => rw_texture_globals.insert(name, decl),
                    };
                }
                statement_start = i + 1;
            }
            _ => {}
        }
    }

    // Scopes: each function (its header and body) with the names it declares of each struct.
    let scopes: Vec<Range<usize>> = functions.iter().map(|(h, b)| *h..b.end).collect();
    let indirect_owners: HashSet<String> = members
        .iter()
        .map(|m| m.owner.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .filter(|owner| owner_has_indirect_use(source, owner, &scopes, &struct_list))
        .collect();
    let owner_returners: std::collections::HashMap<String, HashSet<String>> = members
        .iter()
        .map(|m| m.owner.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .map(|owner| {
            let fns = functions_returning(source, &owner);
            (owner, fns)
        })
        .collect();
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut hoisted: std::collections::HashMap<String, (usize, Range<usize>, String)> =
        std::collections::HashMap::new();
    let mut removed = HashSet::new();
    for member in &members {
        if indirect_owners.contains(&member.owner) {
            continue;
        }
        let returning_owner = &owner_returners[&member.owner];
        let mut assigned = BTreeSet::new();
        let mut writes = Vec::new();
        let mut reads = Vec::new();
        let mut earliest_read_scope: Option<usize> = None;
        let mut unsupported = false;
        for scope in &scopes {
            let text = &source[scope.clone()];
            let (vars, indirect_decl) = variables_of(text, &member.owner);
            if indirect_decl
                || has_paren_member_access(
                    text,
                    &member.owner,
                    &member.name,
                    &vars,
                    returning_owner,
                )
            {
                unsupported = true;
            }
            for variable in vars {
                for range in member_uses(text, &variable, &member.name) {
                    let at = scope.start + range.start;
                    let end = scope.start + range.end;
                    if let Some((value, through)) = assignment(source, end) {
                        assigned.insert(value);
                        writes.push(at..through);
                    } else if written_otherwise(source, end) {
                        unsupported = true;
                    } else {
                        reads.push(at..end);
                        earliest_read_scope = Some(
                            earliest_read_scope.map_or(scope.start, |prev| prev.min(scope.start)),
                        );
                    }
                }
            }
        }
        if !unsupported && assigned.is_empty() && reads.is_empty() {
            edits.push((member.declaration.clone(), String::new()));
            removed.insert(member.declaration.start);
            continue;
        }
        let global = match (unsupported, assigned.len()) {
            (false, 1) => assigned.into_iter().next().unwrap(),
            _ => continue,
        };
        let matching_globals = match member.kind {
            ResourceKind::Buffer => &buffer_globals,
            ResourceKind::RwTexture => &rw_texture_globals,
        };
        let Some(decl) = matching_globals.get(&global) else {
            continue;
        };
        if let Some(use_pos) = earliest_read_scope
            && use_pos < decl.range.start
        {
            hoisted
                .entry(global.clone())
                .and_modify(|(pos, _, _)| *pos = (*pos).min(use_pos))
                .or_insert_with(|| (use_pos, decl.range.clone(), decl.text.clone()));
        }
        edits.push((member.declaration.clone(), String::new()));
        // A write becomes an empty statement, so a statement it was the body of keeps one.
        edits.extend(writes.into_iter().map(|r| (r, ";".to_string())));
        edits.extend(reads.into_iter().map(|r| (r, global.clone())));
        removed.insert(member.declaration.start);
    }
    if edits.is_empty() {
        return source.to_string();
    }
    let mut hoisted_list: Vec<_> = hoisted.into_values().collect();
    // Deterministic order for globals hoisted to the same insertion point.
    hoisted_list.sort_by_key(|(insert_at, orig_range, _)| (*insert_at, orig_range.start));
    for (insert_at, orig_range, text) in hoisted_list {
        edits.push((orig_range, String::new()));
        edits.push((insert_at..insert_at, format!("\n{text}\n")));
    }
    // A struct left without members keeps one, as HLSL needs.
    for (_, body) in &struct_list {
        let declared = source[body.clone()].matches(';').count();
        let dropped = removed.iter().filter(|&&at| body.contains(&at)).count();
        if dropped > 0 && dropped == declared {
            edits.push((
                body.start..body.start,
                " int unbound_no_members;".to_string(),
            ));
        }
    }
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = source.to_string();
    for (range, text) in edits {
        out.replace_range(range, &text);
    }
    out
}

#[cfg(test)]
#[path = "buffer_members_tests.rs"]
mod tests;
