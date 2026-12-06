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
    while let Some(rest) = text
        .strip_prefix("globallycoherent")
        .filter(|r| r.starts_with(char::is_whitespace))
    {
        text = rest.trim_start();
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

/// Whether `source` declares any top-level struct with a storage-texture (`RWTexture*` /
/// `RasterizerOrderedTexture*`) member: glslang accepts such structs by flattening them into
/// storage-image function parameters, so programs with them compile through [`buffer_members`] at
/// once instead of only on glslang error.
pub(crate) fn has_rw_texture_member(source: &str) -> bool {
    if !source.contains("RWTexture") && !source.contains("RasterizerOrderedTexture") {
        return false;
    }
    for (_, body) in structs(source) {
        let mut start = body.start;
        for (offset, _) in source[body.clone()].match_indices(';') {
            let end = body.start + offset + 1;
            if matches!(
                resource_declaration(&source[start..end - 1]),
                Some((ResourceKind::RwTexture, _))
            ) {
                return true;
            }
            start = end;
        }
    }
    false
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

/// The names declared with type `owner` in `text` (`APVResources apvRes`, a parameter or a local,
/// including comma-separated local lists such as `APVResources a, b;`).
fn variables_of(text: &str, owner: &str) -> HashSet<String> {
    let mut names = HashSet::new();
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
            names.insert(name.clone());
            let mut tail = trimmed[name.len()..].trim_start();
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
                if after_extra.starts_with([',', ';', '=']) {
                    names.insert(extra);
                    tail = after_extra;
                } else {
                    break;
                }
            }
        }
    }
    names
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
/// resource replaced by it (and unused ones dropped).
pub(crate) fn buffer_members(source: &str) -> String {
    if !source.contains("Buffer")
        && !source.contains("RWTexture")
        && !source.contains("RasterizerOrderedTexture")
    {
        return source.to_string();
    }
    let mut members = Vec::new();
    for (owner, body) in structs(source) {
        let mut start = body.start;
        for (offset, _) in source[body.clone()].match_indices(';') {
            let end = body.start + offset + 1;
            if let Some((kind, name)) = resource_declaration(&source[start..end - 1]) {
                members.push(Member {
                    owner: owner.clone(),
                    name,
                    kind,
                    declaration: start..end,
                });
            }
            start = end;
        }
    }
    if members.is_empty() {
        return source.to_string();
    }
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
                let statement = raw_statement
                    .lines()
                    .filter(|l| !l.trim_start().starts_with('#'))
                    .collect::<Vec<_>>()
                    .join(" ");
                let trimmed = statement.trim();
                let cleaned = trimmed.trim_start_matches("uniform ").to_string();
                if let Some((kind, name)) =
                    resource_declaration(cleaned.split(':').next().unwrap_or(""))
                {
                    // Find exact byte range of the non-preprocessor declaration text (through `;`).
                    let decl_offset = raw_statement
                        .split_inclusive('\n')
                        .scan(statement_start, |pos, line| {
                            let start = *pos;
                            *pos += line.len();
                            Some((start, line))
                        })
                        .find(|(_, line)| {
                            let t = line.trim_start();
                            !t.is_empty() && !t.starts_with('#')
                        })
                        .map(|(start, _)| start)
                        .unwrap_or(statement_start);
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
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut hoisted: std::collections::HashMap<String, (usize, Range<usize>, String)> =
        std::collections::HashMap::new();
    let mut removed = HashSet::new();
    for member in &members {
        let mut assigned = BTreeSet::new();
        let mut writes = Vec::new();
        let mut reads = Vec::new();
        let mut earliest_read_scope: Option<usize> = None;
        let mut unsupported = false;
        for scope in &scopes {
            let text = &source[scope.clone()];
            for variable in variables_of(text, &member.owner) {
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
    for (_, body) in structs(source) {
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
mod tests {
    use super::buffer_members;

    /// glslang (as the compiler runs it) on a vertex program.
    fn compiles(source: &str) -> Result<(), String> {
        let compiler = shaderc::Compiler::new().unwrap();
        let mut o = shaderc::CompileOptions::new().unwrap();
        o.set_source_language(shaderc::SourceLanguage::HLSL);
        o.set_auto_bind_uniforms(true);
        o.set_hlsl_functionality1(true);
        o.set_target_env(
            shaderc::TargetEnv::Vulkan,
            shaderc::EnvVersion::Vulkan1_1 as u32,
        );
        compiler
            .compile_into_spirv(source, shaderc::ShaderKind::Vertex, "t", "main", Some(&o))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// URP's Adaptive Probe Volume resources: a struct holding a structured buffer and a texture,
    /// filled from globals and read by another function.
    const APV: &str = "StructuredBuffer<int> _APVResIndex;\n\
        Texture3D _APVResL0;\n\
        SamplerState s_linear_clamp_sampler;\n\
        struct APVResources\n{\n StructuredBuffer < int > index;\n Texture3D L0;\n};\n\
        struct Other { int index; };\n\
        APVResources FillAPVResources()\n{\n APVResources apvRes;\n apvRes.index = _APVResIndex;\n apvRes.L0 = _APVResL0;\n return apvRes;\n}\n\
        float Sample(APVResources apvRes, float3 uvw, Other other)\n{\n \
        return apvRes.L0.SampleLevel(s_linear_clamp_sampler, uvw, 0).x + apvRes . index[other.index];\n}\n\
        float4 main(float4 p : POSITION) : SV_Position\n{\n Other o; o.index = 2;\n \
        APVResources r = FillAPVResources();\n return float4(Sample(r, p.xyz, o), 0, 0, 1);\n}\n";

    #[test]
    fn a_buffer_member_given_one_global_is_that_global() {
        assert!(
            compiles(APV).is_err(),
            "glslang holds no buffer in a struct"
        );
        let fixed = buffer_members(APV);
        assert!(
            !fixed.contains("StructuredBuffer < int > index;"),
            "{fixed}"
        );
        assert!(!fixed.contains("apvRes.index = _APVResIndex;"), "{fixed}");
        assert!(fixed.contains("_APVResIndex[other.index]"), "{fixed}");
        // The texture member and the other struct's `index` are left alone.
        assert!(fixed.contains("apvRes.L0 = _APVResL0;"), "{fixed}");
        assert!(fixed.contains("o.index = 2;"), "{fixed}");
        compiles(&fixed).unwrap();
    }

    #[test]
    fn a_write_that_is_a_statement_body_leaves_an_empty_one() {
        let guarded = APV.replace(
            " apvRes.index = _APVResIndex;\n apvRes.L0 = _APVResL0;",
            " if (_APVResL0.Load(int4(0, 0, 0, 0)).x > 0) apvRes.index = _APVResIndex;\n apvRes.L0 = _APVResL0;",
        );
        assert_ne!(guarded, APV);
        let fixed = buffer_members(&guarded);
        // The texture assignment stays unconditional.
        assert!(fixed.contains(") ;\n apvRes.L0 = _APVResL0;"), "{fixed}");
        compiles(&fixed).unwrap();
    }

    #[test]
    fn a_member_given_two_globals_is_left_for_glslang_to_report() {
        let two = APV
            .replace(
                "StructuredBuffer<int> _APVResIndex;",
                "StructuredBuffer<int> _APVResIndex;\nStructuredBuffer<int> _Other;",
            )
            .replace(
                "return float4(",
                "APVResources s = r; s.index = _Other;\n return float4(",
            );
        assert_eq!(buffer_members(&two), two);
        assert!(compiles(&two).is_err());
    }

    #[test]
    fn a_member_given_a_non_global_is_left_alone() {
        let local = APV.replace(
            "apvRes.index = _APVResIndex;",
            "apvRes.index = Pick(_APVResIndex);",
        );
        assert_eq!(buffer_members(&local), local);
    }

    #[test]
    fn a_struct_left_without_members_keeps_one() {
        let only = "StructuredBuffer<float> _B;\nstruct R { StructuredBuffer<float> b; };\n\
            float4 main(float4 p : POSITION) : SV_Position { R r; r.b = _B; return float4(r.b[0], 0, 0, 1); }";
        let fixed = buffer_members(only);
        assert!(
            fixed.contains("struct R { int unbound_no_members; }"),
            "{fixed}"
        );
        assert!(fixed.contains("float4(_B[0], 0, 0, 1)"), "{fixed}");
        compiles(&fixed).unwrap();
    }

    #[test]
    fn programs_without_buffer_members_are_unchanged() {
        let plain = "StructuredBuffer<float> _B;\nstruct R { float x; };\nfloat4 main() : SV_Position { return _B[0]; }";
        assert_eq!(buffer_members(plain), plain);
    }

    #[test]
    fn rw_texture_struct_members_resolve_to_globals_and_drop_unused_fields() {
        let src = "RWTexture3D<float4> _Out_L0;\n\
            RWTexture3D<float4> _Out_L1;\n\
            struct APVResourcesRW {\n\
                RWTexture3D<float4> L0;\n\
                RWTexture3D<float4> L1;\n\
                RWTexture3D<float4> UnusedL2;\n\
            };\n\
            void Store(APVResourcesRW r, int3 loc, float4 v) {\n\
                r.L0[loc].rgba = v;\n\
                r.L1[loc].rgba = v;\n\
            }\n\
            [numthreads(4, 4, 4)]\n\
            void CSMain(uint3 id : SV_DispatchThreadID) {\n\
                APVResourcesRW outRes;\n\
                outRes.L0 = _Out_L0;\n\
                outRes.L1 = _Out_L1;\n\
                Store(outRes, int3(id), float4(1, 2, 3, 4));\n\
            }\n";
        assert!(super::has_rw_texture_member(src));
        let fixed = buffer_members(src);
        assert!(
            fixed.contains("struct APVResourcesRW { int unbound_no_members;"),
            "{fixed}"
        );
        assert!(fixed.contains("_Out_L0[loc].rgba = v;"), "{fixed}");
        assert!(fixed.contains("_Out_L1[loc].rgba = v;"), "{fixed}");
        assert!(!fixed.contains("UnusedL2"), "{fixed}");
    }

    #[test]
    fn comma_separated_struct_locals_detect_multiple_global_assignments() {
        let src = "RWTexture3D<float4> _A;\n\
            RWTexture3D<float4> _B;\n\
            struct S { RWTexture3D<float4> tex; };\n\
            void Write(S s, int3 p) { s.tex[p] = float4(1, 0, 0, 1); }\n\
            [numthreads(1, 1, 1)]\n\
            void CSMain(uint3 id : SV_DispatchThreadID) {\n\
                S a, b;\n\
                a.tex = _A;\n\
                b.tex = _B;\n\
                Write(a, int3(id));\n\
                Write(b, int3(id));\n\
            }\n";
        assert_eq!(buffer_members(src), src);
    }
}
