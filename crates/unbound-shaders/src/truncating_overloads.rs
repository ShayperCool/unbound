//! Implicit vector truncation for user-defined HLSL function arguments.
//!
//! HLSL (FXC and DXC) implicitly truncates a wider vector argument to a narrower vector or scalar
//! `in` parameter when resolving a function call (`float2` passed to `float`, `float4` passed to
//! `float2`, taking `.x` / `.xy` / `.xyz`). glslang's HLSL front end allows implicit vector
//! truncation in assignments and initializers, but rejects it during overload resolution for
//! user-defined functions with `'<name>' : no matching overloaded function found`.
//!
//! When glslang rejects a program with that diagnostic, this module synthesizes forwarding
//! wrapper overloads right after each top-level definition (and prototype, when forward-declared)
//! of the named function(s), for vector widths not already overloaded. Existing overloads with
//! wider matching dimensions take priority (matching HLSL's preference for fewer truncated
//! components), and the total number of generated wrappers per function name is capped so
//! wide-arity functions never expand combinatorially.

use crate::scopes::{Kind, Token, edit, matching, text, tokens};
use std::collections::{BTreeSet, HashSet};

/// Maximum number of synthetic wrapper overloads generated for one function name.
const MAX_WRAPPERS_PER_NAME: usize = 256;

/// Words that cannot start a function return type at top level.
const NON_FUNC_LEADERS: &[&str] = &[
    "struct",
    "cbuffer",
    "tbuffer",
    "class",
    "interface",
    "namespace",
    "typedef",
    "return",
    "if",
    "else",
    "for",
    "while",
    "switch",
    "case",
    "do",
];

/// Qualifiers that may precede a function's return type.
const RETURN_QUALIFIERS: &[&str] = &[
    "inline",
    "static",
    "const",
    "precise",
    "centroid",
    "nointerpolation",
    "noperspective",
    "sample",
    "linear",
    "row_major",
    "column_major",
    "snorm",
    "unorm",
];

/// Qualifiers allowed on an `in` (by-value) parameter.
const IN_PARAM_QUALIFIERS: &[&str] = &[
    "in",
    "const",
    "uniform",
    "precise",
    "centroid",
    "nointerpolation",
    "noperspective",
    "sample",
    "linear",
    "row_major",
    "column_major",
    "snorm",
    "unorm",
];

/// Extracts function names from glslang `'Name' : no matching overloaded function found` errors.
pub(crate) fn missing_overload_names(error_text: &str) -> Vec<String> {
    const NEEDLE: &str = "' : no matching overloaded function found";
    let mut seen = BTreeSet::new();
    for line in error_text.lines() {
        let Some(end) = line.find(NEEDLE) else {
            continue;
        };
        let prefix = &line[..end];
        let Some(start) = prefix.rfind('\'') else {
            continue;
        };
        let name = &prefix[start + 1..];
        if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            seen.insert(name.to_string());
        }
    }
    seen.into_iter().collect()
}

/// Canonical scalar family and vector dimension (1..=4) for glslang overload matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ScalarFamily {
    Float,
    Double,
    Int,
    Uint,
    Bool,
}

impl ScalarFamily {
    fn hlsl_type(self, dim: u8) -> &'static str {
        match (self, dim) {
            (Self::Float, 1) => "float",
            (Self::Float, 2) => "float2",
            (Self::Float, 3) => "float3",
            (Self::Float, 4) => "float4",
            (Self::Double, 1) => "double",
            (Self::Double, 2) => "double2",
            (Self::Double, 3) => "double3",
            (Self::Double, 4) => "double4",
            (Self::Int, 1) => "int",
            (Self::Int, 2) => "int2",
            (Self::Int, 3) => "int3",
            (Self::Int, 4) => "int4",
            (Self::Uint, 1) => "uint",
            (Self::Uint, 2) => "uint2",
            (Self::Uint, 3) => "uint3",
            (Self::Uint, 4) => "uint4",
            (Self::Bool, 1) => "bool",
            (Self::Bool, 2) => "bool2",
            (Self::Bool, 3) => "bool3",
            (Self::Bool, 4) => "bool4",
            _ => unreachable!("vector dim is 1..=4"),
        }
    }
}

fn parse_scalar_or_vec(ty: &str) -> Option<(ScalarFamily, u8)> {
    let (base, dim) = match ty.as_bytes().last() {
        Some(b'1') => (&ty[..ty.len() - 1], 1),
        Some(b'2') => (&ty[..ty.len() - 1], 2),
        Some(b'3') => (&ty[..ty.len() - 1], 3),
        Some(b'4') => (&ty[..ty.len() - 1], 4),
        _ => (ty, 1),
    };
    let family = match base {
        "float" | "half" | "fixed" | "min16float" | "min10float" => ScalarFamily::Float,
        "double" => ScalarFamily::Double,
        "int" | "min16int" | "min12int" => ScalarFamily::Int,
        "uint" | "dword" | "min16uint" => ScalarFamily::Uint,
        "bool" => ScalarFamily::Bool,
        _ => return None,
    };
    Some((family, dim))
}

fn normalize_type(ty: &str) -> String {
    if let Some((fam, dim)) = parse_scalar_or_vec(ty) {
        return fam.hlsl_type(dim).to_string();
    }
    ty.to_string()
}

fn truncation_swizzle(dim: u8) -> &'static str {
    match dim {
        1 => "x",
        2 => "xy",
        3 => "xyz",
        _ => unreachable!("only dims 1..=3 truncate"),
    }
}

#[derive(Debug, Clone)]
struct Param {
    /// Parameter declaration type+qualifiers (without parameter name or default), for forwarding
    /// non-widened parameters as `<decl_prefix> _unbound_t{i}`.
    decl_prefix: String,
    /// Normalized type key for duplicate-signature detection.
    norm_type: String,
    /// Present when this is a simple by-value scalar/vector parameter with dim < 4.
    truncatable: Option<(ScalarFamily, u8)>,
    /// Whether this parameter has a default value (`= ...`).
    has_default: bool,
}

#[derive(Debug, Clone)]
struct FuncDecl {
    name: String,
    return_type: String,
    params: Vec<Param>,
    is_definition: bool,
    /// Byte offset right after `}` (for definitions) or `;` (for forward declarations).
    insert_at: usize,
    /// Sum of dimensions of truncatable parameters (used to prioritize narrower truncations).
    dim_sum: u32,
}

fn parse_param(source: &str, slice: &[Token]) -> Option<Param> {
    if slice.is_empty() {
        return None;
    }
    // Split off any default initializer (`= expr`) at parameter's top level.
    let mut eq_pos = None;
    let mut paren = 0usize;
    let mut angle = 0usize;
    let mut bracket = 0usize;
    for (i, t) in slice.iter().enumerate() {
        if t.kind == Kind::Punct {
            match text(source, t) {
                "(" => paren += 1,
                ")" => paren = paren.saturating_sub(1),
                "<" => angle += 1,
                ">" => angle = angle.saturating_sub(1),
                "[" => bracket += 1,
                "]" => bracket = bracket.saturating_sub(1),
                "=" if paren == 0 && angle == 0 && bracket == 0 => {
                    eq_pos = Some(i);
                    break;
                }
                _ => {}
            }
        }
    }
    let has_default = eq_pos.is_some();
    let head = &slice[..eq_pos.unwrap_or(slice.len())];
    if head.is_empty() {
        return None;
    }
    // Reject parameters with semantics (`: SEMANTIC`), array dimensions (`[N]`), or templates (`<T>`).
    if head
        .iter()
        .any(|t| t.kind == Kind::Punct && matches!(text(source, t), ":" | "[" | "]" | "<" | ">"))
    {
        return None;
    }
    // Every remaining token in a simple parameter is a Word: `[qualifiers...] <type> [name]`.
    if !head.iter().all(|t| t.kind == Kind::Word) {
        return None;
    }
    let words: Vec<&str> = head.iter().map(|t| text(source, t)).collect();
    if words == ["void"] {
        return None;
    }
    // Consume leading qualifiers (`in`, `out`, `inout`, `const`, ...).
    let mut q = 0;
    let mut is_out_or_inout = false;
    while q < words.len() {
        let w = words[q];
        if w == "out" || w == "inout" {
            is_out_or_inout = true;
            q += 1;
        } else if IN_PARAM_QUALIFIERS.contains(&w) {
            q += 1;
        } else {
            break;
        }
    }
    // Expect `<type>` or `<type> <name>`.
    let rest = &words[q..];
    if rest.is_empty() || rest.len() > 2 {
        return None;
    }
    let ty = rest[0];
    let norm_type = normalize_type(ty);
    let mut decl_prefix = words[..q].join(" ");
    if !decl_prefix.is_empty() {
        decl_prefix.push(' ');
    }
    decl_prefix.push_str(ty);
    let truncatable = if !is_out_or_inout {
        parse_scalar_or_vec(ty).filter(|&(_, dim)| dim < 4)
    } else {
        None
    };
    Some(Param {
        decl_prefix,
        norm_type,
        truncatable,
        has_default,
    })
}

fn parse_params(source: &str, toks: &[Token], open: usize, close: usize) -> Option<Vec<Param>> {
    let inner = &toks[open + 1..close];
    if inner.is_empty() {
        return Some(Vec::new());
    }
    if inner.len() == 1 && inner[0].kind == Kind::Word && text(source, &inner[0]) == "void" {
        return Some(Vec::new());
    }
    let mut params = Vec::new();
    let mut start = 0usize;
    let mut paren = 0usize;
    let mut angle = 0usize;
    let mut bracket = 0usize;
    for (i, t) in inner.iter().enumerate() {
        if t.kind == Kind::Punct {
            match text(source, t) {
                "(" => paren += 1,
                ")" => paren = paren.saturating_sub(1),
                "<" => angle += 1,
                ">" => angle = angle.saturating_sub(1),
                "[" => bracket += 1,
                "]" => bracket = bracket.saturating_sub(1),
                "," if paren == 0 && angle == 0 && bracket == 0 => {
                    params.push(parse_param(source, &inner[start..i])?);
                    start = i + 1;
                }
                _ => {}
            }
        }
    }
    params.push(parse_param(source, &inner[start..])?);
    Some(params)
}

/// Scans top-level declarations and definitions whose name is in `targets`.
fn collect_functions(source: &str, toks: &[Token], targets: &HashSet<&str>) -> Vec<FuncDecl> {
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
    let mut decls = Vec::new();
    let mut k = 0usize;
    while k < toks.len() {
        if toks[k].depth != 0 {
            k += 1;
            continue;
        }
        // Match `<return_type> <name> (` where `<name>` is in `targets`.
        let Some(name) = word(k) else {
            k += 1;
            continue;
        };
        if !targets.contains(name) || punct(k + 1) != Some("(") || k == 0 {
            k += 1;
            continue;
        }
        // Previous token at depth 0 must be the return type word (not a keyword or punct).
        let Some(ret_ty) = word(k - 1) else {
            k += 1;
            continue;
        };
        if toks[k - 1].depth != 0 || NON_FUNC_LEADERS.contains(&ret_ty) {
            k += 1;
            continue;
        }
        // Check that anything immediately before `ret_ty` on the same declaration is either a
        // return qualifier, `;`, `}`, or start of file (not a statement/expression token).
        let mut prev = k - 1;
        while prev > 0
            && toks[prev - 1].depth == 0
            && word(prev - 1).is_some_and(|w| RETURN_QUALIFIERS.contains(&w))
        {
            prev -= 1;
        }
        let valid_boundary = prev == 0 || matches!(punct(prev - 1), Some(";" | "}" | "]"));
        if !valid_boundary {
            k += 1;
            continue;
        }
        let Some(close_paren) = matching(source, toks, k + 1) else {
            k += 1;
            continue;
        };
        // Skip entry-point-like functions with a return semantic (`: SV_Target`).
        let (is_definition, insert_at, next_k) = match punct(close_paren + 1) {
            Some("{") => {
                let Some(close_brace) = matching(source, toks, close_paren + 1) else {
                    k = close_paren + 1;
                    continue;
                };
                (true, toks[close_brace].end, close_brace + 1)
            }
            Some(";") => (false, toks[close_paren + 1].end, close_paren + 2),
            _ => {
                k = close_paren + 1;
                continue;
            }
        };
        if let Some(params) = parse_params(source, toks, k + 1, close_paren) {
            let dim_sum = params
                .iter()
                .map(|p| p.truncatable.map_or(4u32, |(_, d)| u32::from(d)))
                .sum();
            decls.push(FuncDecl {
                name: name.to_string(),
                return_type: ret_ty.to_string(),
                params,
                is_definition,
                insert_at,
                dim_sum,
            });
        }
        k = next_k;
    }
    decls
}

/// Generates widened-dimension tuples for a parameter list in true BFS order by number of widened
/// parameters (`k = 1, 2, ...`), emitting uniform-width combinations before mixed-width ones at
/// each `k >= 2` so wide-arity functions with paired vector arguments (e.g. two `float3`s passed
/// to `float` parameters) are reached before the cap.
fn widened_tuples(params: &[Param], limit: usize) -> Vec<Vec<Option<u8>>> {
    let trunc_indices: Vec<(usize, u8)> = params
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.truncatable.map(|(_, d)| (i, d)))
        .collect();
    if trunc_indices.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    // Phase 1: widen 1 parameter at a time (covers the common cases even for wide arity).
    for &(idx, dim) in &trunc_indices {
        for new_dim in (dim + 1)..=4 {
            let mut tuple = vec![None; params.len()];
            tuple[idx] = Some(new_dim);
            out.push(tuple);
            if out.len() >= limit {
                return out;
            }
        }
    }
    if trunc_indices.len() == 1 {
        return out;
    }

    // Choose exact subsets of `k` truncatable parameter positions in lexicographic order.
    fn choose_positions(
        start: usize,
        need: usize,
        n: usize,
        picked: &mut Vec<usize>,
        emit: &mut impl FnMut(&[usize]) -> bool,
    ) -> bool {
        if need == 0 {
            return emit(picked);
        }
        for p in start..=(n - need) {
            picked.push(p);
            let cont = choose_positions(p + 1, need - 1, n, picked, emit);
            picked.pop();
            if !cont {
                return false;
            }
        }
        true
    }

    // Fill mixed-width assignments for a chosen subset of positions (skipping all-equal widths,
    // which were already emitted in the uniform-width pass for this `k`).
    fn emit_mixed_widths(
        slot: usize,
        picked: &[usize],
        trunc_indices: &[(usize, u8)],
        cur: &mut [Option<u8>],
        first_dim: Option<u8>,
        all_same: bool,
        out: &mut Vec<Vec<Option<u8>>>,
        limit: usize,
    ) -> bool {
        if out.len() >= limit {
            return false;
        }
        if slot == picked.len() {
            if !all_same {
                out.push(cur.to_vec());
            }
            return out.len() < limit;
        }
        let (idx, dim) = trunc_indices[picked[slot]];
        for new_dim in (dim + 1)..=4 {
            cur[idx] = Some(new_dim);
            let (fd, same) = match first_dim {
                None => (Some(new_dim), true),
                Some(d) => (Some(d), all_same && d == new_dim),
            };
            let cont =
                emit_mixed_widths(slot + 1, picked, trunc_indices, cur, fd, same, out, limit);
            if !cont {
                cur[idx] = None;
                return false;
            }
        }
        cur[idx] = None;
        true
    }

    // Phase 2: BFS by number of widened parameters `k = 2..=trunc_indices.len()`.
    let mut picked = Vec::with_capacity(trunc_indices.len());
    let mut cur = vec![None; params.len()];
    for k in 2..=trunc_indices.len() {
        // First: all-equal widened width (e.g. `(float3, float3)`) for each subset of size `k`.
        let cont = choose_positions(0, k, trunc_indices.len(), &mut picked, &mut |sub| {
            let min_width = sub
                .iter()
                .map(|&p| trunc_indices[p].1 + 1)
                .max()
                .unwrap_or(2);
            for w in min_width..=4 {
                for &p in sub {
                    cur[trunc_indices[p].0] = Some(w);
                }
                out.push(cur.clone());
                for &p in sub {
                    cur[trunc_indices[p].0] = None;
                }
                if out.len() >= limit {
                    return false;
                }
            }
            true
        });
        if !cont {
            break;
        }
        // Second: mixed-width assignments for each subset of size `k`.
        let cont = choose_positions(0, k, trunc_indices.len(), &mut picked, &mut |sub| {
            emit_mixed_widths(
                0,
                sub,
                &trunc_indices,
                &mut cur,
                None,
                true,
                &mut out,
                limit,
            )
        });
        if !cont {
            break;
        }
    }
    out
}

fn format_wrapper(
    decl: &FuncDecl,
    arity: usize,
    widened: &[Option<u8>],
    definition: bool,
) -> String {
    let mut sig_params = Vec::with_capacity(arity);
    let mut call_args = Vec::with_capacity(arity);
    for (i, p) in decl.params[..arity].iter().enumerate() {
        if let Some(new_dim) = widened[i] {
            let (fam, orig_dim) = p.truncatable.expect("widened param is truncatable");
            sig_params.push(format!("{} _unbound_t{i}", fam.hlsl_type(new_dim)));
            call_args.push(format!("_unbound_t{i}.{}", truncation_swizzle(orig_dim)));
        } else {
            sig_params.push(format!("{} _unbound_t{i}", p.decl_prefix));
            call_args.push(format!("_unbound_t{i}"));
        }
    }
    let header = format!(
        "{} {}({})",
        decl.return_type,
        decl.name,
        sig_params.join(", ")
    );
    if !definition {
        return format!("\n{header};");
    }
    let call = format!("{}({})", decl.name, call_args.join(", "));
    if decl.return_type == "void" {
        format!("\n{header} {{ {call}; }}")
    } else {
        format!("\n{header} {{ return {call}; }}")
    }
}

/// Inserts truncating wrapper overloads for every named function in `names` that has top-level
/// definitions with scalar/vector `in` parameters narrower than 4 components.
pub(crate) fn add_truncating_overloads(source: &str, names: &[String]) -> String {
    if names.is_empty() {
        return source.to_string();
    }
    let targets: HashSet<&str> = names.iter().map(String::as_str).collect();
    let toks = tokens(source);
    let decls = collect_functions(source, &toks, &targets);
    if decls.is_empty() {
        return source.to_string();
    }

    // Track all existing normalized signatures (including default-argument arities) so we never
    // emit a duplicate overload.
    let mut existing: HashSet<(String, Vec<String>)> = HashSet::new();
    for decl in &decls {
        let min_arity = decl
            .params
            .iter()
            .position(|p| p.has_default)
            .unwrap_or(decl.params.len());
        for arity in min_arity..=decl.params.len() {
            let sig: Vec<String> = decl.params[..arity]
                .iter()
                .map(|p| p.norm_type.clone())
                .collect();
            existing.insert((decl.name.clone(), sig));
        }
    }

    // Group definitions (preferring larger original dimensions first so e.g. F(float3) delegates
    // to F(float2) instead of F(float) when both exist).
    let mut def_indices: Vec<usize> = decls
        .iter()
        .enumerate()
        .filter(|(_, d)| d.is_definition)
        .map(|(i, _)| i)
        .collect();
    def_indices.sort_by(|&a, &b| decls[b].dim_sum.cmp(&decls[a].dim_sum).then(a.cmp(&b)));

    let mut inserts: Vec<(usize, String)> = Vec::new();
    let mut generated_per_name: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();

    for def_idx in def_indices {
        let decl = &decls[def_idx];
        let count = generated_per_name.entry(decl.name.clone()).or_insert(0);
        if *count >= MAX_WRAPPERS_PER_NAME {
            continue;
        }
        let min_arity = decl
            .params
            .iter()
            .position(|p| p.has_default)
            .unwrap_or(decl.params.len());
        let mut def_wrappers = String::new();
        let mut proto_wrappers = String::new();
        for arity in min_arity..=decl.params.len() {
            let remaining = MAX_WRAPPERS_PER_NAME.saturating_sub(*count);
            if remaining == 0 {
                break;
            }
            for widened in widened_tuples(&decl.params[..arity], remaining) {
                let sig: Vec<String> = decl.params[..arity]
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        if let Some(new_dim) = widened[i] {
                            let (fam, _) = p.truncatable.unwrap();
                            fam.hlsl_type(new_dim).to_string()
                        } else {
                            p.norm_type.clone()
                        }
                    })
                    .collect();
                if existing.insert((decl.name.clone(), sig)) {
                    def_wrappers.push_str(&format_wrapper(decl, arity, &widened, true));
                    proto_wrappers.push_str(&format_wrapper(decl, arity, &widened, false));
                    *count += 1;
                    if *count >= MAX_WRAPPERS_PER_NAME {
                        break;
                    }
                }
            }
        }
        if !def_wrappers.is_empty() {
            inserts.push((decl.insert_at, def_wrappers));
            // If there was a matching forward declaration before this definition, emit matching
            // prototypes right after it so calls between prototype and definition resolve too.
            let orig_sig: Vec<&str> = decl.params.iter().map(|p| p.norm_type.as_str()).collect();
            for proto in decls.iter().filter(|p| {
                !p.is_definition
                    && p.name == decl.name
                    && p.insert_at < decl.insert_at
                    && p.params.len() == decl.params.len()
                    && p.params
                        .iter()
                        .zip(&orig_sig)
                        .all(|(a, b)| a.norm_type == *b)
            }) {
                inserts.push((proto.insert_at, proto_wrappers.clone()));
            }
        }
    }

    if inserts.is_empty() {
        return source.to_string();
    }
    edit(source, Vec::new(), inserts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile_hlsl(source: &str, entry: &str) -> Result<Vec<u32>, String> {
        let compiler = shaderc::Compiler::new().unwrap();
        let mut o = shaderc::CompileOptions::new().unwrap();
        o.set_source_language(shaderc::SourceLanguage::HLSL);
        o.set_auto_bind_uniforms(true);
        o.set_auto_map_locations(true);
        o.set_hlsl_functionality1(true);
        o.set_hlsl_io_mapping(true);
        o.set_optimization_level(shaderc::OptimizationLevel::Zero);
        o.set_target_env(
            shaderc::TargetEnv::Vulkan,
            shaderc::EnvVersion::Vulkan1_1 as u32,
        );
        compiler
            .compile_into_spirv(source, shaderc::ShaderKind::Vertex, "t", entry, Some(&o))
            .map(|a| a.as_binary().to_vec())
            .map_err(|e| e.to_string())
    }

    #[test]
    fn unpack_uv_float2_to_float_truncation_compiles_with_glslang() {
        let source = r#"
struct appdata_t {
    float4 vertex : POSITION;
    float2 texcoord1 : TEXCOORD1;
};
struct v2f {
    float4 vertex : SV_POSITION;
    float2 texcoord1 : TEXCOORD1;
};
float2 UnpackUV(float uv)
{
    float2 output;
    output.x = floor(uv / 4096.0);
    output.y = uv - 4096.0 * output.x;
    return output * 0.001953125;
}
v2f vert(appdata_t v)
{
    v2f o;
    o.vertex = v.vertex;
    o.texcoord1 = UnpackUV(v.texcoord1) + UnpackUV(0) + UnpackUV(1.5);
    return o;
}
"#;
        let err = compile_hlsl(source, "vert").unwrap_err();
        let names = missing_overload_names(&err);
        assert_eq!(names, vec!["UnpackUV"]);
        let rewritten = add_truncating_overloads(source, &names);
        compile_hlsl(&rewritten, "vert").unwrap();
    }

    #[test]
    fn multi_param_out_and_existing_overloads_prefer_widest_match() {
        let source = r#"
void ScalePair(float a, out float2 b) { b = float2(a, a * 2.0); }
float Pick(float v) { return v; }
float Pick(float2 v) { return v.x + v.y; }
float4 vert(float4 p : POSITION) : SV_POSITION {
    float2 r;
    ScalePair(p.xyz, r);
    return float4(r, Pick(p.xyz), Pick(p.x));
}
"#;
        let err = compile_hlsl(source, "vert").unwrap_err();
        let names = missing_overload_names(&err);
        assert_eq!(names, vec!["ScalePair"]);
        let rewritten = add_truncating_overloads(source, &names);
        compile_hlsl(&rewritten, "vert").unwrap();

        // When both `Pick(float)` and `Pick(float2)` exist, synthesizing `Pick(float3)` delegates
        // to the wider existing overload (`Pick(float2)` via `.xy`) rather than `Pick(float)`.
        let with_pick = add_truncating_overloads(source, &["Pick".into(), "ScalePair".into()]);
        assert!(
            with_pick.contains("float Pick(float3 _unbound_t0) { return Pick(_unbound_t0.xy); }")
        );
        compile_hlsl(&with_pick, "vert").unwrap();
    }

    #[test]
    fn forward_declared_function_emits_matching_prototypes() {
        let source = r#"
float2 UnpackUV(float uv);
float4 vert(float4 p : POSITION) : SV_POSITION {
    return float4(UnpackUV(p.xy), 0, 1);
}
float2 UnpackUV(float uv) {
    return float2(uv, uv * 0.5);
}
"#;
        let err = compile_hlsl(source, "vert").unwrap_err();
        let names = missing_overload_names(&err);
        assert_eq!(names, vec!["UnpackUV"]);
        let rewritten = add_truncating_overloads(source, &names);
        compile_hlsl(&rewritten, "vert").unwrap();
    }

    #[test]
    fn wide_arity_paired_truncation_uses_bfs_within_cap() {
        let source = r#"
struct RampInfo { float offset; float4 color; };
float4 EvalRamp(float ndotl, RampInfo info, float rmin, float rmax, float occ, float occScale) {
    float t = saturate((ndotl - rmin) / max(0.001, rmax - rmin));
    return float4(info.color.rgb * t * (occ * occScale + info.offset), 1.0);
}
float4 frag(float4 p : SV_POSITION) : SV_Target {
    RampInfo ri;
    ri.offset = 0.1;
    ri.color = float4(1, 0.5, 0.25, 1);
    float3 rmin = float3(0.0, 0.0, 0.0);
    float3 rmax = float3(1.0, 1.0, 1.0);
    return EvalRamp(0.5, ri, rmin, rmax, 1.0, 0.5);
}
"#;
        let err = compile_hlsl(source, "frag").unwrap_err();
        let names = missing_overload_names(&err);
        assert_eq!(names, vec!["EvalRamp"]);
        let rewritten = add_truncating_overloads(source, &names);
        compile_hlsl(&rewritten, "frag").unwrap();
    }
}
