//! HLSL struct member function lowering for glslang.
//!
//! DXC, FXC, and Unity accept HLSL member functions inside `struct T { ... }` whose return types
//! or parameter types refer to `T` itself (e.g. `transform Inverse()`, `bool IntersectsAabb(in
//! aabb b, bool in2D = false)`), parameter names that shadow another struct type name (e.g.
//! `void Transform(in transform transform)`), `this.field` accesses alongside shadowed parameters,
//! overloaded methods, and chained calls on read-only `StructuredBuffer<T>` elements or rvalues
//! (`buf[0].frame.Inverse().TransformPoint(p)`).
//!
//! glslang's HLSL parser does not insert `T` into its symbol table until after the closing `}` of
//! `struct T`, rejecting self-referential method signatures with `'member type' : Expected` /
//! `'member-function definition' : Expected` / `'declaration' : Expected`, and rejecting parameter
//! names that match a struct type name.
//!
//! This pass desugars struct member functions into top-level free functions emitted immediately
//! after each `struct S { ... };` declaration:
//! - Data fields (and `static const` data members) stay inside `struct S { ... };`.
//! - Each instance method becomes `Ret __unbound_m_<S>_<Method>(in S _this, ...)` when it does
//!   not mutate `this` (allowing calls on read-only `StructuredBuffer` elements and rvalues), or
//!   `Ret __unbound_m_<S>_<Method>(inout S _this, ...)` when it may mutate `this` directly or
//!   transitively (supporting local variables, `groupshared` arrays, and `RWStructuredBuffer`
//!   elements).
//! - Each static method becomes `Ret __unbound_m_<S>_<Method>(...)` with no `_this` parameter.
//! - Forward declarations carry default parameter values so methods may call sibling methods
//!   declared later in the struct with omitted default arguments.
//! - Parameter names that shadow any struct type name (or `_this`) are renamed in the lowered
//!   signature and body.
//! - Inside lowered method bodies, `this` / `this.field` and unshadowed field accesses become
//!   `_this` / `_this.field`, and sibling method calls become lowered free-function calls.
//! - Across the entire program (including inside lowered methods), member call expressions
//!   `expr.Method(args)` — including chained and nested calls — are rewritten to free-function
//!   calls passing the lowered receiver as the first argument.

use crate::scopes::{Kind, Token, edit, matching, text};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// Prefix for lowered struct member free functions (`__unbound_m_<Struct>_<Method>`).
const METHOD_PREFIX: &str = "__unbound_m_";
/// Name of the explicit receiver parameter in lowered instance methods.
const THIS_PARAM: &str = "_this";
/// Prefix for renamed parameters that shadow a struct type name or `_this`.
const RENAMED_PARAM_PREFIX: &str = "_unbound_p_";

/// HLSL declaration/parameter qualifiers that precede a type name.
const TYPE_QUALIFIERS: &[&str] = &[
    "in",
    "out",
    "inout",
    "uniform",
    "const",
    "static",
    "inline",
    "extern",
    "volatile",
    "precise",
    "groupshared",
    "globallycoherent",
    "row_major",
    "column_major",
    "nointerpolation",
    "linear",
    "centroid",
    "noperspective",
    "sample",
    "snorm",
    "unorm",
];

/// HLSL buffer templates whose indexed elements (`buf[i]`, `buf.Load(i)`, `buf.Consume()`) have
/// the template argument's type `T`.
const STRUCTURED_BUFFER_TEMPLATES: &[&str] = &[
    "StructuredBuffer",
    "RWStructuredBuffer",
    "AppendStructuredBuffer",
    "ConsumeStructuredBuffer",
    "RasterizerOrderedStructuredBuffer",
    "Buffer",
    "RWBuffer",
    "ConstantBuffer",
];

/// HLSL built-in resource object prefixes whose methods (`Sample`, `Load`, `GetDimensions`, ...)
/// must never be mistaken for user struct methods when receiver type inference falls back.
const BUILTIN_OBJECT_PREFIXES: &[&str] = &[
    "Texture",
    "RWTexture",
    "RasterizerOrderedTexture",
    "Sampler",
    "ByteAddressBuffer",
    "RWByteAddressBuffer",
    "RasterizerOrderedByteAddressBuffer",
    "RaytracingAccelerationStructure",
    "RayQuery",
    "PointStream",
    "LineStream",
    "TriangleStream",
    "InputPatch",
    "OutputPatch",
];

/// Built-in HLSL object method names that must never be rewritten via fallback when the receiver
/// type could not be statically resolved to a known struct.
const BUILTIN_OBJECT_METHODS: &[&str] = &[
    "Sample",
    "SampleLevel",
    "SampleBias",
    "SampleGrad",
    "SampleCmp",
    "SampleCmpLevelZero",
    "SampleCmpLevel",
    "Gather",
    "GatherRed",
    "GatherGreen",
    "GatherBlue",
    "GatherAlpha",
    "GatherCmp",
    "GatherCmpRed",
    "GatherCmpGreen",
    "GatherCmpBlue",
    "GatherCmpAlpha",
    "Load",
    "Load2",
    "Load3",
    "Load4",
    "Store",
    "Store2",
    "Store3",
    "Store4",
    "InterlockedAdd",
    "InterlockedAnd",
    "InterlockedOr",
    "InterlockedXor",
    "InterlockedMin",
    "InterlockedMax",
    "InterlockedExchange",
    "InterlockedCompareExchange",
    "InterlockedCompareStore",
    "GetDimensions",
    "CalculateLevelOfDetail",
    "CalculateLevelOfDetailUnclamped",
    "IncrementCounter",
    "DecrementCounter",
    "Append",
    "Consume",
    "RestartStrip",
];

/// Static type approximation used to resolve receiver struct types on chained member calls.
#[derive(Clone, Debug, PartialEq, Eq)]
enum TypeInfo {
    Struct(String),
    Container(Box<TypeInfo>),
    BuiltinObject,
    Other,
}

impl TypeInfo {
    fn as_struct(&self) -> Option<&str> {
        match self {
            TypeInfo::Struct(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn elem(&self) -> TypeInfo {
        match self {
            TypeInfo::Container(inner) => (**inner).clone(),
            _ => TypeInfo::Other,
        }
    }
}

struct FieldInfo {
    name: String,
    ty: TypeInfo,
    is_static: bool,
}

struct ParamInfo {
    tok_range: Range<usize>,
    name_tok: Option<usize>,
    name: Option<String>,
    renamed_name: Option<String>,
    ty: TypeInfo,
    default_eq_tok: Option<usize>,
    is_out_or_inout: bool,
}

struct MethodInfo {
    item_start: usize,
    item_end: usize,
    ret_start: usize,
    ret_end: usize,
    ret_ty: TypeInfo,
    name: String,
    is_static: bool,
    params: Vec<ParamInfo>,
    /// Semantic tokens between `)` and `{`/`;` (rare on struct methods, preserved if present).
    post_sig_range: Range<usize>,
    body_open: Option<usize>,
    body_close: Option<usize>,
    mutates_this: bool,
}

struct StructInfo {
    name: String,
    /// Closing `}` token of the struct body.
    close: usize,
    /// Terminating `;` token of the struct declaration (`struct S { ... };` or `struct S { ... } x;`).
    semi: usize,
    fields: Vec<FieldInfo>,
    methods: Vec<MethodInfo>,
}

/// Lowers HLSL struct member functions into free functions if any top-level struct declares at
/// least one member function. Returns `None` when no struct declares member functions.
pub(crate) fn lower_struct_methods_with_tokens(source: &str, toks: &[Token]) -> Option<String> {
    if !source.contains("struct") || !has_any_struct_method(source, toks) {
        return None;
    }

    let mut structs = collect_structs(source, toks);
    let has_any_methods = structs.iter().any(|s| !s.methods.is_empty());
    if !has_any_methods {
        return None;
    }

    let struct_map: HashMap<String, usize> = structs
        .iter()
        .enumerate()
        .map(|(idx, s)| (s.name.clone(), idx))
        .collect();

    // Resolve all field, return, and parameter types now that every top-level struct name is known.
    resolve_struct_types(source, toks, &mut structs, &struct_map);

    // Collect global variable types, free function return types, and free function out/inout masks.
    let (global_types, func_returns, func_out_params) =
        collect_top_level_env(source, toks, &struct_map);

    // Build method lookup tables for mutability analysis and call lowering.
    // Unique method name -> struct index if only one lowered struct defines that method name.
    let mut unique_method_owner: HashMap<String, Option<usize>> = HashMap::new();
    for (s_idx, s) in structs.iter().enumerate() {
        for m in &s.methods {
            unique_method_owner
                .entry(m.name.clone())
                .and_modify(|owner| {
                    if *owner != Some(s_idx) {
                        *owner = None;
                    }
                })
                .or_insert(Some(s_idx));
        }
    }

    // Compute which instance methods may mutate `this` (fixed-point across all structs).
    compute_mutability(
        source,
        toks,
        &mut structs,
        &struct_map,
        &func_out_params,
        &unique_method_owner,
    );

    let ctx = RewriteCtx {
        source,
        toks,
        structs: &structs,
        struct_map: &struct_map,
        global_types: &global_types,
        func_returns: &func_returns,
        unique_method_owner: &unique_method_owner,
    };

    // Build edits:
    // 1. Remove method declarations/definitions from each struct body and emit lowered forward
    //    declarations + definitions right after `struct S { ... };`.
    // 2. Rewrite method calls in all non-struct top-level function bodies.
    let mut removed: Vec<Range<usize>> = Vec::new();
    let mut inserts: Vec<(usize, String)> = Vec::new();
    let mut line_tracker = LineTracker::new(source);

    for (s_idx, s) in structs.iter().enumerate() {
        if s.methods.is_empty() {
            continue;
        }
        for m in &s.methods {
            removed.push(toks[m.item_start].start..toks[m.item_end].end);
        }
        let emitted = emit_lowered_struct_methods(&ctx, s_idx, &mut line_tracker);
        let insert_at = toks[s.semi].end;
        inserts.push((insert_at, emitted));
    }

    // Rewrite top-level function bodies (outside structs) for member calls `expr.Method(args)` and
    // static member calls `S::Method(args)`.
    rewrite_top_level_bodies(&ctx, &mut removed, &mut inserts);

    Some(edit(source, removed, inserts))
}

/// Zero-allocation pre-scan checking whether any top-level `struct Name { ... }` declares at
/// least one member function. Allows shaders with plain data structs to bail out immediately.
fn has_any_struct_method(source: &str, toks: &[Token]) -> bool {
    let mut k = 0usize;
    while k < toks.len() {
        if toks[k].depth != 0 || !is_tok(source, toks, k, "struct") {
            k += 1;
            continue;
        }
        if word_at(source, toks, k + 1).is_none() || !is_tok(source, toks, k + 2, "{") {
            k += 1;
            continue;
        }
        let Some(close) = matching(source, toks, k + 2) else {
            k += 1;
            continue;
        };
        let member_depth = toks[k + 2].depth + 1;
        let mut m = k + 3;
        while m < close {
            if is_tok(source, toks, m, ";") {
                m += 1;
                continue;
            }
            let after_attrs = skip_attributes(source, toks, m, close);
            let mut j = after_attrs;
            let mut saw_eq = false;
            while j < close {
                if toks[j].depth == member_depth {
                    let s = text(source, &toks[j]);
                    if s == ";" {
                        break;
                    }
                    if s == "=" {
                        saw_eq = true;
                    } else if s == "("
                        && !saw_eq
                        && j > after_attrs
                        && toks[j - 1].kind == Kind::Word
                    {
                        if let Some(pc) = matching(source, toks, j)
                            && pc < close
                        {
                            let mut after_sig = pc + 1;
                            while after_sig < close
                                && !(toks[after_sig].depth == member_depth
                                    && matches!(text(source, &toks[after_sig]), "{" | ";"))
                            {
                                after_sig += 1;
                            }
                            if after_sig < close
                                && matches!(text(source, &toks[after_sig]), "{" | ";")
                            {
                                return true;
                            }
                        }
                        break;
                    } else if s == "{" {
                        if let Some(bc) = matching(source, toks, j) {
                            j = bc + 1;
                            continue;
                        }
                    }
                }
                j += 1;
            }
            m = (j + 1).min(close);
        }
        k = close + 1;
    }
    false
}

#[cfg(test)]
pub(crate) fn lower_struct_methods(source: &str) -> String {
    if !source.contains("struct") {
        return source.to_string();
    }
    let toks = crate::scopes::tokens(source);
    lower_struct_methods_with_tokens(source, &toks).unwrap_or_else(|| source.to_string())
}

/// Checks if token `k` has text `s`.
#[inline]
fn is_tok(source: &str, toks: &[Token], k: usize, s: &str) -> bool {
    toks.get(k).is_some_and(|t| text(source, t) == s)
}

#[inline]
fn word_at<'a>(source: &'a str, toks: &[Token], k: usize) -> Option<&'a str> {
    toks.get(k)
        .filter(|t| t.kind == Kind::Word)
        .map(|t| text(source, t))
}

/// Monotonic single-pass tracker of logical 1-based line numbers and active `#line` filenames.
struct LineTracker<'a> {
    source: &'a str,
    offset: usize,
    line: usize,
    file: Option<String>,
    at_line_start: bool,
}

impl<'a> LineTracker<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            offset: 0,
            line: 1,
            file: None,
            at_line_start: true,
        }
    }

    /// Advances to `byte_offset` (which must be `>= self.offset`) and returns `(line, file)`.
    fn at(&mut self, byte_offset: usize) -> (usize, Option<String>) {
        let limit = byte_offset.min(self.source.len());
        debug_assert!(limit >= self.offset);
        let bytes = self.source.as_bytes();
        while self.offset < limit {
            let nl = bytes[self.offset..limit]
                .iter()
                .position(|&b| b == b'\n')
                .map(|rel| self.offset + rel + 1);
            let chunk_end = nl.unwrap_or(limit);
            let ended_with_nl = nl.is_some();
            if self.at_line_start {
                let raw = &self.source[self.offset..chunk_end];
                let trimmed = raw.trim_start();
                if let Some(rest) = trimmed.strip_prefix("#line")
                    && rest.starts_with(|c: char| c.is_ascii_whitespace())
                {
                    let rest = rest.trim();
                    let mut parts = rest.splitn(2, char::is_whitespace);
                    if let Some(num_str) = parts.next()
                        && let Ok(parsed) = num_str.parse::<usize>()
                    {
                        if let Some(fpart) = parts.next().map(str::trim)
                            && fpart.starts_with('"')
                            && let Some(end_q) = fpart[1..].find('"')
                        {
                            self.file = Some(fpart[1..1 + end_q].to_string());
                        }
                        self.line = parsed;
                        self.offset = chunk_end;
                        self.at_line_start = ended_with_nl;
                        continue;
                    }
                }
            }
            if ended_with_nl {
                self.line += 1;
            }
            self.offset = chunk_end;
            self.at_line_start = ended_with_nl;
        }
        (self.line, self.file.clone())
    }
}

fn format_line_directive(line: usize, file: Option<&str>) -> String {
    match file {
        Some(f) => format!("\n#line {line} \"{f}\"\n"),
        None => format!("\n#line {line}\n"),
    }
}

/// Parses comma-separated call arguments between `open` and `close` (exclusive).
/// Only tracks `()`, `[]`, `{}` nesting so `<` / `>` comparisons (`foo(a < b, c)`) never
/// suppress argument splitting.
fn call_args(source: &str, toks: &[Token], open: usize, close: usize) -> Vec<Range<usize>> {
    let mut items = Vec::new();
    let mut start = open + 1;
    let mut nesting = 0i32;
    for k in open + 1..close {
        match text(source, &toks[k]) {
            "(" | "[" | "{" => nesting += 1,
            ")" | "]" | "}" => nesting -= 1,
            "," if nesting == 0 => {
                if start < k {
                    items.push(start..k);
                }
                start = k + 1;
            }
            _ => {}
        }
    }
    if start < close {
        items.push(start..close);
    }
    items
}

/// Parses comma-separated parameter declarations between `open` and `close` (exclusive).
/// Tracks template `<...>` nesting only before `=` (so `Texture2DMS<float4, 4> t` stays one
/// parameter while default value expressions like `bool f = a < b, int x = 0` split cleanly).
fn param_list_items(source: &str, toks: &[Token], open: usize, close: usize) -> Vec<Range<usize>> {
    let mut items = Vec::new();
    let mut start = open + 1;
    let mut nesting = 0i32;
    let mut angle_nesting = 0i32;
    let mut in_default = false;
    for k in open + 1..close {
        match text(source, &toks[k]) {
            "(" | "[" | "{" => nesting += 1,
            ")" | "]" | "}" => nesting -= 1,
            "=" if nesting == 0 && angle_nesting == 0 => in_default = true,
            "<" if nesting == 0 && !in_default => angle_nesting += 1,
            ">" if nesting == 0 && !in_default && angle_nesting > 0 => angle_nesting -= 1,
            "," if nesting == 0 && angle_nesting == 0 => {
                if start < k {
                    items.push(start..k);
                }
                start = k + 1;
                in_default = false;
            }
            _ => {}
        }
    }
    if start < close {
        items.push(start..close);
    }
    items
}

/// Skips leading `[attr(...)]` attribute blocks starting at `k` (within `limit`).
fn skip_attributes(source: &str, toks: &[Token], mut k: usize, limit: usize) -> usize {
    while k < limit && is_tok(source, toks, k, "[") {
        if let Some(close) = matching(source, toks, k)
            && close < limit
        {
            k = close + 1;
        } else {
            break;
        }
    }
    k
}

/// Returns `true` when `base` is an HLSL template type name that may be followed by `<...>`.
fn is_template_type_base(base: &str) -> bool {
    STRUCTURED_BUFFER_TEMPLATES.contains(&base)
        || BUILTIN_OBJECT_PREFIXES.iter().any(|p| base.starts_with(p))
        || matches!(base, "vector" | "matrix")
}

/// Scans balanced `<...>` starting at `toks[open] == "<"` within `limit`, aborting if any token
/// inside cannot appear in a type template argument list (such as `&&`, `||`, `;`, `=`, `(`, etc.).
fn match_template_angles(source: &str, toks: &[Token], open: usize, limit: usize) -> Option<usize> {
    if open >= limit || !is_tok(source, toks, open, "<") {
        return None;
    }
    let mut depth = 0i32;
    let mut j = open;
    while j < limit {
        match text(source, &toks[j]) {
            "<" => depth += 1,
            ">" => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            ";" | "=" | "(" | ")" | "{" | "}" | "?" | ":" | "+" | "-" | "*" | "/" | "%" | "!"
            | "&" | "|" | "^" => return None,
            _ => {}
        }
        j += 1;
    }
    None
}

/// Finds the exclusive token index ending the single HLSL statement starting at `start` (within
/// `limit`). Handles leading `[attributes]`, compound `{ ... }` blocks, `if (...) stmt [else
/// stmt]`, `for (...) stmt`, `while (...) stmt`, `do stmt while (...);`, `switch (...) { ... }`,
/// and plain statements ending at `;` at balanced parentheses.
fn find_stmt_end(source: &str, toks: &[Token], start: usize, limit: usize) -> usize {
    let k = skip_attributes(source, toks, start, limit);
    if k >= limit {
        return limit;
    }
    let s = text(source, &toks[k]);
    if s == "{" {
        return matching(source, toks, k).map_or(limit, |c| (c + 1).min(limit));
    }
    if s == ";" {
        return (k + 1).min(limit);
    }
    if s == "if"
        && k + 1 < limit
        && is_tok(source, toks, k + 1, "(")
        && let Some(c) = matching(source, toks, k + 1)
        && c < limit
    {
        let then_end = find_stmt_end(source, toks, c + 1, limit);
        if then_end < limit && is_tok(source, toks, then_end, "else") {
            return find_stmt_end(source, toks, then_end + 1, limit);
        }
        return then_end;
    }
    if matches!(s, "for" | "while" | "switch")
        && k + 1 < limit
        && is_tok(source, toks, k + 1, "(")
        && let Some(c) = matching(source, toks, k + 1)
        && c < limit
    {
        return find_stmt_end(source, toks, c + 1, limit);
    }
    if s == "do" {
        let body_end = find_stmt_end(source, toks, k + 1, limit);
        let mut j = body_end;
        if j < limit && is_tok(source, toks, j, "while") {
            j += 1;
            if j < limit
                && is_tok(source, toks, j, "(")
                && let Some(c) = matching(source, toks, j)
            {
                j = (c + 1).min(limit);
            }
            if j < limit && is_tok(source, toks, j, ";") {
                j += 1;
            }
            return j.min(limit);
        }
        return body_end;
    }
    let d = toks[k].depth;
    let mut j = k;
    let mut paren = 0i32;
    while j < limit {
        if toks[j].depth == d {
            match text(source, &toks[j]) {
                "(" => paren += 1,
                ")" => paren -= 1,
                ";" if paren <= 0 => return j + 1,
                _ => {}
            }
        }
        j += 1;
    }
    limit
}

/// Parses a type specification starting at `k` (after qualifiers) within `limit`.
/// Returns `(type_info, next_token_after_type)`.
fn parse_type_spec(
    source: &str,
    toks: &[Token],
    mut k: usize,
    limit: usize,
    struct_map: &HashMap<String, usize>,
) -> (TypeInfo, usize) {
    while k < limit {
        if let Some(w) = word_at(source, toks, k)
            && TYPE_QUALIFIERS.contains(&w)
        {
            k += 1;
            continue;
        }
        break;
    }
    if k >= limit {
        return (TypeInfo::Other, k);
    }
    // Optional `struct` keyword before type name (`struct Foo x;`).
    if is_tok(source, toks, k, "struct") && k + 1 < limit {
        k += 1;
    }
    let Some(base) = word_at(source, toks, k) else {
        return (TypeInfo::Other, k);
    };
    k += 1;

    // Template arguments `< ... >` only for known HLSL template bases (e.g.
    // `StructuredBuffer<inertialFrame>`, `vector<float, 4>`). Never treat `<` / `>` in
    // comparison expressions (`a < b && c > d`) as a template list.
    if k < limit
        && is_template_type_base(base)
        && let Some(close) = match_template_angles(source, toks, k, limit)
    {
        if STRUCTURED_BUFFER_TEMPLATES.contains(&base) {
            let (inner, _) = parse_type_spec(source, toks, k + 1, close, struct_map);
            return (TypeInfo::Container(Box::new(inner)), close + 1);
        }
        if BUILTIN_OBJECT_PREFIXES.iter().any(|p| base.starts_with(p)) {
            return (TypeInfo::BuiltinObject, close + 1);
        }
        return (TypeInfo::Other, close + 1);
    }

    if struct_map.contains_key(base) {
        (TypeInfo::Struct(base.to_string()), k)
    } else if BUILTIN_OBJECT_PREFIXES.iter().any(|p| base.starts_with(p))
        || STRUCTURED_BUFFER_TEMPLATES.contains(&base)
    {
        (TypeInfo::BuiltinObject, k)
    } else {
        (TypeInfo::Other, k)
    }
}

/// Collects all top-level `struct Name { ... }` definitions and splits their members into data
/// fields and member functions.
fn collect_structs(source: &str, toks: &[Token]) -> Vec<StructInfo> {
    let mut structs = Vec::new();
    let mut k = 0usize;
    while k < toks.len() {
        if toks[k].depth != 0 || !is_tok(source, toks, k, "struct") {
            k += 1;
            continue;
        }
        let Some(name) = word_at(source, toks, k + 1) else {
            k += 1;
            continue;
        };
        if !is_tok(source, toks, k + 2, "{") {
            k += 1;
            continue;
        }
        let Some(close) = matching(source, toks, k + 2) else {
            k += 1;
            continue;
        };
        // Find terminating `;` at depth 0 after `}`.
        let mut semi = close + 1;
        while semi < toks.len() && !(toks[semi].depth == 0 && is_tok(source, toks, semi, ";")) {
            semi += 1;
        }
        if semi >= toks.len() {
            k = close + 1;
            continue;
        }

        let member_depth = toks[k + 2].depth + 1;
        let mut fields = Vec::new();
        let mut methods = Vec::new();
        let mut m = k + 3;
        while m < close {
            if is_tok(source, toks, m, ";") {
                m += 1;
                continue;
            }
            let item_start = m;
            let after_attrs = skip_attributes(source, toks, m, close);

            // Scan to find whether this member is a function (`name ( ... ) ... { ... }` or `;`)
            // or a field declaration (`... ;`).
            let mut j = after_attrs;
            let mut saw_eq = false;
            let mut method_paren: Option<usize> = None;
            while j < close {
                if toks[j].depth == member_depth {
                    let s = text(source, &toks[j]);
                    if s == ";" {
                        break;
                    }
                    if s == "=" {
                        saw_eq = true;
                    } else if s == "("
                        && !saw_eq
                        && j > after_attrs
                        && toks[j - 1].kind == Kind::Word
                    {
                        method_paren = Some(j);
                        break;
                    } else if s == "{" {
                        if let Some(bc) = matching(source, toks, j) {
                            j = bc + 1;
                            continue;
                        }
                    }
                }
                j += 1;
            }

            if let Some(paren_open) = method_paren
                && let Some(paren_close) = matching(source, toks, paren_open)
                && paren_close < close
            {
                let mut after_sig = paren_close + 1;
                while after_sig < close
                    && !(toks[after_sig].depth == member_depth
                        && matches!(text(source, &toks[after_sig]), "{" | ";"))
                {
                    after_sig += 1;
                }
                let (body_open, body_close, item_end) = if after_sig < close
                    && is_tok(source, toks, after_sig, "{")
                    && let Some(bc) = matching(source, toks, after_sig)
                {
                    (Some(after_sig), Some(bc), bc)
                } else if after_sig < close && is_tok(source, toks, after_sig, ";") {
                    (None, None, after_sig)
                } else {
                    m = after_sig.min(close);
                    continue;
                };

                let name_tok = paren_open - 1;
                let method_name = text(source, &toks[name_tok]).to_string();
                let ret_start = after_attrs;
                let mut is_static = false;
                let mut q = after_attrs;
                while q < name_tok {
                    if let Some(w) = word_at(source, toks, q)
                        && TYPE_QUALIFIERS.contains(&w)
                    {
                        if w == "static" {
                            is_static = true;
                        }
                        q += 1;
                        continue;
                    }
                    break;
                }

                let raw_params = param_list_items(source, toks, paren_open, paren_close);
                let mut params = Vec::with_capacity(raw_params.len());
                for pr in raw_params {
                    // Single `void` parameter list: `Foo(void)`.
                    if pr.len() == 1 && is_tok(source, toks, pr.start, "void") {
                        continue;
                    }
                    let default_eq_tok = (pr.start..pr.end)
                        .find(|&t| toks[t].depth == member_depth && is_tok(source, toks, t, "="));
                    let sig_end = default_eq_tok.unwrap_or(pr.end);
                    let sem_tok = (pr.start..sig_end)
                        .find(|&t| toks[t].depth == member_depth && is_tok(source, toks, t, ":"));
                    let decl_end = sem_tok.unwrap_or(sig_end);
                    let arr_tok = (pr.start..decl_end)
                        .find(|&t| toks[t].depth == member_depth && is_tok(source, toks, t, "["));
                    let before_arr = arr_tok.unwrap_or(decl_end);
                    let is_out_or_inout = (pr.start..before_arr).any(|t| {
                        word_at(source, toks, t).is_some_and(|w| matches!(w, "out" | "inout"))
                    });
                    // Parameter type and optional name are resolved in `resolve_struct_types` once
                    // every struct name is known so unnamed parameters (`in aabb`) are never
                    // mistaken for a parameter name.
                    params.push(ParamInfo {
                        tok_range: pr,
                        name_tok: None,
                        name: None,
                        renamed_name: None,
                        ty: TypeInfo::Other,
                        default_eq_tok,
                        is_out_or_inout,
                    });
                }

                methods.push(MethodInfo {
                    item_start,
                    item_end,
                    ret_start,
                    ret_end: name_tok,
                    ret_ty: TypeInfo::Other,
                    name: method_name,
                    is_static,
                    params,
                    post_sig_range: paren_close + 1..after_sig,
                    body_open,
                    body_close,
                    mutates_this: false,
                });
                m = item_end + 1;
                continue;
            }

            // Data field(s) ending at `;` (`j`).
            if j < close && is_tok(source, toks, j, ";") {
                let is_static = (after_attrs..j)
                    .any(|t| toks[t].depth == member_depth && is_tok(source, toks, t, "static"));
                // Record field names now; types are resolved in `resolve_struct_types`.
                // Split comma-separated declarators after the base type tokens.
                let decl_range = after_attrs..j;
                for (fname, _is_arr) in extract_field_declarators(source, toks, decl_range.clone())
                {
                    fields.push(FieldInfo {
                        name: fname,
                        ty: TypeInfo::Other,
                        is_static,
                    });
                }
                m = j + 1;
            } else {
                break;
            }
        }

        structs.push(StructInfo {
            name: name.to_string(),
            close,
            semi,
            fields,
            methods,
        });
        k = semi + 1;
    }
    structs
}

/// Extracts `(field_name, array_dims)` for each comma-separated declarator in a field declaration
/// token range `range` (excluding trailing `;`).
fn extract_field_declarators(
    source: &str,
    toks: &[Token],
    range: Range<usize>,
) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    // Skip qualifiers + base type + optional template `<...>`.
    let mut k = range.start;
    while k < range.end {
        if let Some(w) = word_at(source, toks, k)
            && TYPE_QUALIFIERS.contains(&w)
        {
            k += 1;
            continue;
        }
        break;
    }
    if k < range.end && is_tok(source, toks, k, "struct") {
        k += 1;
    }
    let base_word = word_at(source, toks, k);
    if k < range.end && toks[k].kind == Kind::Word {
        k += 1;
    }
    if k < range.end
        && base_word.is_some_and(is_template_type_base)
        && let Some(close) = match_template_angles(source, toks, k, range.end)
    {
        k = close + 1;
    }

    // Now scan comma-separated declarators in `k..range.end`.
    let mut cur = k;
    let mut nesting = 0i32;
    let mut flush = |start: usize, end: usize| {
        if start >= end {
            return;
        }
        // First word in the declarator before `:`, `=`, or `[` is the field name.
        let mut name = None;
        let mut dims = 0usize;
        let mut j = start;
        while j < end {
            let s = text(source, &toks[j]);
            if s == "=" || s == ":" {
                break;
            }
            if s == "[" {
                dims += 1;
                if let Some(c) = matching(source, toks, j) {
                    j = c + 1;
                    continue;
                }
            } else if name.is_none() && toks[j].kind == Kind::Word {
                name = Some(s.to_string());
            }
            j += 1;
        }
        if let Some(n) = name {
            out.push((n, dims));
        }
    };
    for j in k..range.end {
        match text(source, &toks[j]) {
            "(" | "[" | "{" => nesting += 1,
            ")" | "]" | "}" => nesting -= 1,
            "," if nesting == 0 => {
                flush(cur, j);
                cur = j + 1;
            }
            _ => {}
        }
    }
    flush(cur, range.end);
    out
}

/// Resolves exact `TypeInfo` for every field, method return type, and method parameter across all
/// collected structs, and marks any parameter whose name shadows a struct type name or `_this`.
fn resolve_struct_types(
    source: &str,
    toks: &[Token],
    structs: &mut [StructInfo],
    struct_map: &HashMap<String, usize>,
) {
    // Re-scan struct field declarations to populate exact `TypeInfo` (wrapping array dims).
    let mut s_cursor = 0usize;
    let mut k = 0usize;
    while k < toks.len() && s_cursor < structs.len() {
        if toks[k].depth == 0
            && is_tok(source, toks, k, "struct")
            && word_at(source, toks, k + 1) == Some(structs[s_cursor].name.as_str())
            && is_tok(source, toks, k + 2, "{")
        {
            let close = structs[s_cursor].close;
            let member_depth = toks[k + 2].depth + 1;
            let mut field_types: HashMap<String, TypeInfo> = HashMap::new();
            let mut m = k + 3;
            while m < close {
                if is_tok(source, toks, m, ";") {
                    m += 1;
                    continue;
                }
                let after_attrs = skip_attributes(source, toks, m, close);
                // Skip if this is a method.
                if let Some(meth) = structs[s_cursor]
                    .methods
                    .iter()
                    .find(|meth| meth.item_start == m)
                {
                    m = meth.item_end + 1;
                    continue;
                }
                let mut j = after_attrs;
                while j < close && !(toks[j].depth == member_depth && is_tok(source, toks, j, ";"))
                {
                    j += 1;
                }
                if j < close {
                    let (base_ty, _) = parse_type_spec(source, toks, after_attrs, j, struct_map);
                    for (fname, dims) in extract_field_declarators(source, toks, after_attrs..j) {
                        let mut ty = base_ty.clone();
                        for _ in 0..dims {
                            ty = TypeInfo::Container(Box::new(ty));
                        }
                        field_types.insert(fname, ty);
                    }
                    m = j + 1;
                } else {
                    break;
                }
            }
            for f in &mut structs[s_cursor].fields {
                if let Some(ty) = field_types.get(&f.name) {
                    f.ty = ty.clone();
                }
            }
            for meth in &mut structs[s_cursor].methods {
                let (ret_ty, _) =
                    parse_type_spec(source, toks, meth.ret_start, meth.ret_end, struct_map);
                meth.ret_ty = ret_ty;
                let mut used_param_names: HashSet<String> = HashSet::new();
                for p in &mut meth.params {
                    let sig_end = p.default_eq_tok.unwrap_or(p.tok_range.end);
                    let sem_tok = (p.tok_range.start..sig_end)
                        .find(|&t| toks[t].depth == member_depth && is_tok(source, toks, t, ":"));
                    let decl_end = sem_tok.unwrap_or(sig_end);
                    let arr_tok = (p.tok_range.start..decl_end)
                        .find(|&t| toks[t].depth == member_depth && is_tok(source, toks, t, "["));
                    let before_arr = arr_tok.unwrap_or(decl_end);

                    let (mut pty, after_type) =
                        parse_type_spec(source, toks, p.tok_range.start, before_arr, struct_map);
                    let name_tok_opt = (after_type..before_arr)
                        .rev()
                        .find(|&t| toks[t].kind == Kind::Word);
                    let pname = name_tok_opt.map(|t| text(source, &toks[t]).to_string());
                    if let Some(ref n) = pname {
                        used_param_names.insert(n.clone());
                    }
                    // Wrap array brackets (`T arr[4]` or unnamed `T[4]`).
                    let mut t = name_tok_opt.map_or(after_type, |nt| nt + 1);
                    while t < decl_end {
                        if is_tok(source, toks, t, "[") {
                            pty = TypeInfo::Container(Box::new(pty));
                            if let Some(c) = matching(source, toks, t) {
                                t = c + 1;
                                continue;
                            }
                        }
                        t += 1;
                    }
                    p.name_tok = name_tok_opt;
                    p.name = pname;
                    p.ty = pty;
                }
                for p in &mut meth.params {
                    if let Some(ref pname) = p.name
                        && (struct_map.contains_key(pname) || pname == THIS_PARAM)
                    {
                        let mut cand = format!("{RENAMED_PARAM_PREFIX}{pname}");
                        let mut suffix = 1usize;
                        while used_param_names.contains(&cand) || struct_map.contains_key(&cand) {
                            cand = format!("{RENAMED_PARAM_PREFIX}{pname}_{suffix}");
                            suffix += 1;
                        }
                        used_param_names.insert(cand.clone());
                        p.renamed_name = Some(cand);
                    }
                }
            }
            k = structs[s_cursor].semi + 1;
            s_cursor += 1;
            continue;
        }
        k += 1;
    }
}

/// Collects global/cbuffer variable types, top-level free function return types, and free function
/// `out`/`inout` parameter masks.
fn collect_top_level_env(
    source: &str,
    toks: &[Token],
    struct_map: &HashMap<String, usize>,
) -> (
    HashMap<String, TypeInfo>,
    HashMap<String, TypeInfo>,
    HashMap<String, Vec<bool>>,
) {
    let mut globals: HashMap<String, TypeInfo> = HashMap::new();
    let mut func_returns: HashMap<String, Option<TypeInfo>> = HashMap::new();
    let mut func_out_params: HashMap<String, Vec<bool>> = HashMap::new();

    let mut k = 0usize;
    while k < toks.len() {
        if toks[k].depth != 0 || is_tok(source, toks, k, ";") {
            k += 1;
            continue;
        }
        let after_attrs = skip_attributes(source, toks, k, toks.len());
        if after_attrs >= toks.len() {
            break;
        }
        // Skip struct definitions, recording any inline variables (`struct S { ... } var;`).
        if is_tok(source, toks, after_attrs, "struct") {
            let sname = word_at(source, toks, after_attrs + 1).map(str::to_string);
            let mut j = after_attrs + 1;
            while j < toks.len()
                && !(toks[j].depth == 0 && matches!(text(source, &toks[j]), "{" | ";"))
            {
                j += 1;
            }
            if j < toks.len() && is_tok(source, toks, j, "{") {
                if let Some(close) = matching(source, toks, j) {
                    let var_start = close + 1;
                    j = var_start;
                    while j < toks.len() && !(toks[j].depth == 0 && is_tok(source, toks, j, ";")) {
                        j += 1;
                    }
                    if let Some(ref sn) = sname
                        && var_start < j
                        && struct_map.contains_key(sn)
                    {
                        // Extract inline variable declarators between `}` and `;`.
                        let mut cur = var_start;
                        let mut nesting = 0i32;
                        let mut flush_inline = |st: usize, en: usize| {
                            let mut vname = None;
                            let mut dims = 0usize;
                            let mut t = st;
                            while t < en {
                                let ts = text(source, &toks[t]);
                                if ts == "=" || ts == ":" {
                                    break;
                                }
                                if ts == "[" {
                                    dims += 1;
                                    if let Some(c) = matching(source, toks, t) {
                                        t = c + 1;
                                        continue;
                                    }
                                } else if vname.is_none() && toks[t].kind == Kind::Word {
                                    vname = Some(ts.to_string());
                                }
                                t += 1;
                            }
                            if let Some(vn) = vname {
                                let mut ty = TypeInfo::Struct(sn.clone());
                                for _ in 0..dims {
                                    ty = TypeInfo::Container(Box::new(ty));
                                }
                                globals.insert(vn, ty);
                            }
                        };
                        for t in var_start..j {
                            match text(source, &toks[t]) {
                                "(" | "[" | "{" => nesting += 1,
                                ")" | "]" | "}" => nesting -= 1,
                                "," if nesting == 0 => {
                                    flush_inline(cur, t);
                                    cur = t + 1;
                                }
                                _ => {}
                            }
                        }
                        flush_inline(cur, j);
                    }
                }
            }
            k = (j + 1).min(toks.len());
            continue;
        }
        // Collect cbuffer/tbuffer members as global variables too.
        if matches!(
            word_at(source, toks, after_attrs),
            Some("cbuffer" | "tbuffer")
        ) {
            let mut j = after_attrs + 1;
            while j < toks.len()
                && !(toks[j].depth == 0 && matches!(text(source, &toks[j]), "{" | ";"))
            {
                j += 1;
            }
            if j < toks.len()
                && is_tok(source, toks, j, "{")
                && let Some(close) = matching(source, toks, j)
            {
                let d = toks[j].depth + 1;
                let mut m = j + 1;
                while m < close {
                    let mut semi = m;
                    while semi < close
                        && !(toks[semi].depth == d && is_tok(source, toks, semi, ";"))
                    {
                        semi += 1;
                    }
                    if semi < close {
                        record_var_decl(source, toks, m..semi, struct_map, &mut globals);
                        m = semi + 1;
                    } else {
                        break;
                    }
                }
                k = close + 1;
                continue;
            }
            k = (j + 1).min(toks.len());
            continue;
        }

        // Distinguish function vs variable declaration at depth 0.
        let mut j = after_attrs;
        let mut saw_eq = false;
        let mut func_paren: Option<usize> = None;
        while j < toks.len() {
            if toks[j].depth == 0 {
                let s = text(source, &toks[j]);
                if s == ";" {
                    break;
                }
                if s == "=" {
                    saw_eq = true;
                } else if s == "(" && !saw_eq && j > after_attrs && toks[j - 1].kind == Kind::Word {
                    func_paren = Some(j);
                    break;
                } else if s == "{" {
                    if let Some(c) = matching(source, toks, j) {
                        j = c + 1;
                        continue;
                    }
                }
            }
            j += 1;
        }

        if let Some(paren_open) = func_paren
            && let Some(paren_close) = matching(source, toks, paren_open)
        {
            let name_tok = paren_open - 1;
            let fname = text(source, &toks[name_tok]).to_string();
            let (ret_ty, _) = parse_type_spec(source, toks, after_attrs, name_tok, struct_map);
            func_returns
                .entry(fname.clone())
                .and_modify(|existing| {
                    if existing.as_ref() != Some(&ret_ty) {
                        *existing = None;
                    }
                })
                .or_insert(Some(ret_ty));

            let params = param_list_items(source, toks, paren_open, paren_close);
            let out_mask: Vec<bool> = params
                .iter()
                .map(|pr| {
                    (pr.start..pr.end).any(|t| {
                        word_at(source, toks, t).is_some_and(|w| matches!(w, "out" | "inout"))
                    })
                })
                .collect();
            func_out_params
                .entry(fname)
                .and_modify(|prev| {
                    if prev.len() < out_mask.len() {
                        prev.resize(out_mask.len(), false);
                    }
                    for (a, b) in prev.iter_mut().zip(out_mask.iter()) {
                        *a |= *b;
                    }
                })
                .or_insert(out_mask);

            let mut after = paren_close + 1;
            while after < toks.len()
                && !(toks[after].depth == 0 && matches!(text(source, &toks[after]), "{" | ";"))
            {
                after += 1;
            }
            if after < toks.len() && is_tok(source, toks, after, "{") {
                k = matching(source, toks, after).map_or(after + 1, |c| c + 1);
            } else {
                k = (after + 1).min(toks.len());
            }
            continue;
        }

        if j < toks.len() && is_tok(source, toks, j, ";") {
            record_var_decl(source, toks, after_attrs..j, struct_map, &mut globals);
            k = j + 1;
        } else {
            break;
        }
    }

    let resolved_returns = func_returns
        .into_iter()
        .filter_map(|(k, v)| v.map(|ty| (k, ty)))
        .collect();
    (globals, resolved_returns, func_out_params)
}

fn record_var_decl(
    source: &str,
    toks: &[Token],
    range: Range<usize>,
    struct_map: &HashMap<String, usize>,
    env: &mut HashMap<String, TypeInfo>,
) {
    let (base_ty, _) = parse_type_spec(source, toks, range.start, range.end, struct_map);
    for (vname, dims) in extract_field_declarators(source, toks, range) {
        let mut ty = base_ty.clone();
        for _ in 0..dims {
            ty = TypeInfo::Container(Box::new(ty));
        }
        env.insert(vname, ty);
    }
}

/// Checks if token `k` begins an assignment operator (`=`, `+=`, `-=`, `*=`, `/=`, `%=`, `&=`,
/// `|=`, `^=`, `<<=`, `>>=`), excluding comparison operators (`==`, `!=`, `<=`, `>=`).
fn is_assign_op(source: &str, toks: &[Token], k: usize) -> bool {
    let Some(t) = toks.get(k) else {
        return false;
    };
    if t.kind != Kind::Punct {
        return false;
    }
    let s = text(source, t);
    if s == "=" {
        // Not `==`!
        let next_eq = toks
            .get(k + 1)
            .is_some_and(|n| n.start == t.end && text(source, n) == "=");
        let prev_cmp = k > 0
            && toks[k - 1].end == t.start
            && matches!(text(source, &toks[k - 1]), "=" | "!" | "<" | ">");
        return !next_eq && !prev_cmp;
    }
    if matches!(s, "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^") {
        return toks
            .get(k + 1)
            .is_some_and(|n| n.start == t.end && text(source, n) == "=");
    }
    if matches!(s, "<" | ">") {
        return toks.get(k + 1).is_some_and(|n1| {
            n1.start == t.end
                && text(source, n1) == s
                && toks
                    .get(k + 2)
                    .is_some_and(|n2| n2.start == n1.end && text(source, n2) == "=")
        });
    }
    false
}

/// Checks if tokens `k` and `k+1` form adjacent `++` or `--`.
fn is_inc_dec(source: &str, toks: &[Token], k: usize) -> bool {
    let (Some(a), Some(b)) = (toks.get(k), toks.get(k + 1)) else {
        return false;
    };
    a.kind == Kind::Punct
        && b.kind == Kind::Punct
        && a.end == b.start
        && matches!((text(source, a), text(source, b)), ("+", "+") | ("-", "-"))
}

/// Fixed-point mutability analysis over all instance methods of all structs.
fn compute_mutability(
    source: &str,
    toks: &[Token],
    structs: &mut [StructInfo],
    struct_map: &HashMap<String, usize>,
    func_out_params: &HashMap<String, Vec<bool>>,
    unique_method_owner: &HashMap<String, Option<usize>>,
) {
    // Dependency edges: (caller_s, caller_m) -> list of (callee_s, callee_method_name, arg_count).
    let mut deps: Vec<Vec<(usize, String, usize)>> = Vec::new();
    let mut direct_mut: Vec<bool> = Vec::new();
    let mut method_index: HashMap<(usize, usize), usize> = HashMap::new();

    for (s_idx, s) in structs.iter().enumerate() {
        for (m_idx, _) in s.methods.iter().enumerate() {
            let flat = direct_mut.len();
            method_index.insert((s_idx, m_idx), flat);
            direct_mut.push(false);
            deps.push(Vec::new());
        }
    }

    for (s_idx, s) in structs.iter().enumerate() {
        let field_map: HashMap<&str, &FieldInfo> =
            s.fields.iter().map(|f| (f.name.as_str(), f)).collect();
        let method_names: HashSet<&str> = s.methods.iter().map(|m| m.name.as_str()).collect();

        for (m_idx, m) in s.methods.iter().enumerate() {
            if m.is_static {
                continue;
            }
            let Some(body_open) = m.body_open else {
                // Prototype-only method without a body: conservatively treat as mutating.
                direct_mut[method_index[&(s_idx, m_idx)]] = true;
                continue;
            };
            let body_close = m.body_close.unwrap();
            let flat = method_index[&(s_idx, m_idx)];

            // Scope stack of local/parameter names shadowing fields.
            let mut scopes: Vec<HashMap<String, TypeInfo>> = Vec::new();
            let mut param_scope = HashMap::new();
            for p in &m.params {
                if let Some(ref pname) = p.name {
                    param_scope.insert(pname.clone(), p.ty.clone());
                }
            }
            scopes.push(param_scope);
            scopes.push(HashMap::new());

            let mut scan_ctx = MutabilityScanCtx {
                source,
                toks,
                structs,
                struct_map,
                func_out_params,
                unique_method_owner,
                s_idx,
                field_map: &field_map,
                method_names: &method_names,
                direct_mut: &mut direct_mut[flat],
                deps: &mut deps[flat],
            };
            scan_mutability_range(&mut scan_ctx, body_open + 1, body_close, &mut scopes, true);
        }
    }

    // Propagate mutability to fixed point.
    let mut mutates = direct_mut;
    loop {
        let mut changed = false;
        for (s_idx, s) in structs.iter().enumerate() {
            for (m_idx, _) in s.methods.iter().enumerate() {
                let flat = method_index[&(s_idx, m_idx)];
                if mutates[flat] {
                    continue;
                }
                for (callee_s, callee_name, argc) in &deps[flat] {
                    let callee_mutates =
                        structs[*callee_s]
                            .methods
                            .iter()
                            .enumerate()
                            .any(|(cm_idx, cm)| {
                                if cm.name != *callee_name || cm.is_static {
                                    return false;
                                }
                                let required = cm
                                    .params
                                    .iter()
                                    .filter(|p| p.default_eq_tok.is_none())
                                    .count();
                                let arity_ok = *argc >= required && *argc <= cm.params.len();
                                arity_ok && mutates[method_index[&(*callee_s, cm_idx)]]
                            });
                    if callee_mutates {
                        mutates[flat] = true;
                        changed = true;
                        break;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    for (s_idx, s) in structs.iter_mut().enumerate() {
        for (m_idx, m) in s.methods.iter_mut().enumerate() {
            if !m.is_static {
                m.mutates_this = mutates[method_index[&(s_idx, m_idx)]];
            }
        }
    }
}

struct MutabilityScanCtx<'a> {
    source: &'a str,
    toks: &'a [Token],
    structs: &'a [StructInfo],
    struct_map: &'a HashMap<String, usize>,
    func_out_params: &'a HashMap<String, Vec<bool>>,
    unique_method_owner: &'a HashMap<String, Option<usize>>,
    s_idx: usize,
    field_map: &'a HashMap<&'a str, &'a FieldInfo>,
    method_names: &'a HashSet<&'a str>,
    direct_mut: &'a mut bool,
    deps: &'a mut Vec<(usize, String, usize)>,
}

/// Returns `true` when argument index `ai` (out of `argc` arguments) of HLSL built-in `name` is
/// an `out`/`inout` destination written by the intrinsic.
fn is_builtin_out_arg(name: &str, ai: usize, argc: usize) -> bool {
    if name.starts_with("Interlocked") {
        return ai == 0 || ai + 1 == argc;
    }
    match name {
        "sincos" => ai == 1 || ai == 2,
        "modf" | "frexp" => ai == 1,
        "asuint" => argc == 3 && (ai == 1 || ai == 2),
        _ => false,
    }
}

/// Finds the first `;` inside `for (init; cond; step)` (`open_plus_one..close`) at matching brace
/// depth and paren depth 0.
fn find_for_first_semi(source: &str, toks: &[Token], open: usize, close: usize) -> Option<usize> {
    let d = toks[open].depth;
    let mut pdepth = 0i32;
    for t in open + 1..close {
        if toks[t].depth == d {
            match text(source, &toks[t]) {
                "(" => pdepth += 1,
                ")" => pdepth -= 1,
                ";" if pdepth == 0 => return Some(t),
                _ => {}
            }
        }
    }
    None
}

/// Finds the `:` terminating a `case <expr>:` label starting after `case` (`start..limit`),
/// skipping over any nested `? :` ternary expressions and parenthesized sub-expressions.
fn find_case_colon(source: &str, toks: &[Token], start: usize, limit: usize) -> Option<usize> {
    let d = toks.get(start)?.depth;
    let mut pdepth = 0i32;
    let mut ternary = 0i32;
    for t in start..limit {
        if toks[t].depth == d {
            match text(source, &toks[t]) {
                "(" | "[" => pdepth += 1,
                ")" | "]" => pdepth -= 1,
                "?" if pdepth == 0 => ternary += 1,
                ":" if pdepth == 0 => {
                    if ternary > 0 {
                        ternary -= 1;
                    } else {
                        return Some(t);
                    }
                }
                ";" if pdepth == 0 => return None,
                _ => {}
            }
        }
    }
    None
}

fn scan_mutability_range(
    ctx: &mut MutabilityScanCtx<'_>,
    start: usize,
    end: usize,
    scopes: &mut Vec<HashMap<String, TypeInfo>>,
    allow_decls: bool,
) {
    let source = ctx.source;
    let toks = ctx.toks;
    let base_scope_len = scopes.len();
    let mut k = start;
    let mut stmt_start = true;

    while k < end {
        let s_tok = text(source, &toks[k]);
        if s_tok == "{" {
            scopes.push(HashMap::new());
            stmt_start = true;
            k += 1;
            continue;
        }
        if s_tok == "}" {
            if scopes.len() > base_scope_len {
                scopes.pop();
            }
            stmt_start = true;
            k += 1;
            continue;
        }
        if s_tok == ";" {
            stmt_start = true;
            k += 1;
            continue;
        }

        // `default:` and `case <expr>:` restore `stmt_start = true` for the labeled statement.
        if s_tok == "default" && k + 1 < end && is_tok(source, toks, k + 1, ":") {
            stmt_start = true;
            k += 2;
            continue;
        }
        if s_tok == "case"
            && let Some(colon) = find_case_colon(source, toks, k + 1, end)
        {
            scan_mutability_range(ctx, k + 1, colon, scopes, false);
            stmt_start = true;
            k = colon + 1;
            continue;
        }

        // `for (init; cond; step) body`: push a dedicated scope covering header + single body
        // statement so loop variables never leak and shadow struct fields after the loop ends.
        if s_tok == "for"
            && k + 1 < end
            && is_tok(source, toks, k + 1, "(")
            && let Some(fc) = matching(source, toks, k + 1)
            && fc < end
        {
            scopes.push(HashMap::new());
            if let Some(semi) = find_for_first_semi(source, toks, k + 1, fc) {
                scan_mutability_range(ctx, k + 2, semi, scopes, true);
                scan_mutability_range(ctx, semi + 1, fc, scopes, false);
            } else {
                scan_mutability_range(ctx, k + 2, fc, scopes, true);
            }
            let body_start = fc + 1;
            let body_end = if body_start < end {
                find_stmt_end(source, toks, body_start, end)
            } else {
                body_start
            };
            if body_start < body_end {
                scan_mutability_range(ctx, body_start, body_end, scopes, true);
            }
            scopes.pop();
            stmt_start = true;
            k = body_end;
            continue;
        }

        // `if` / `while` / `switch` condition cannot declare locals (outside C++ init) and
        // restores `stmt_start = true` for the controlled statement.
        if matches!(s_tok, "if" | "while" | "switch")
            && k + 1 < end
            && is_tok(source, toks, k + 1, "(")
            && let Some(pc) = matching(source, toks, k + 1)
            && pc < end
        {
            scan_mutability_range(ctx, k + 2, pc, scopes, false);
            stmt_start = true;
            k = pc + 1;
            continue;
        }
        if matches!(s_tok, "else" | "do") {
            stmt_start = true;
            k += 1;
            continue;
        }

        if allow_decls
            && stmt_start
            && let Some((decl_names, after_decl)) =
                try_parse_local_decl(source, toks, k, end, ctx.struct_map)
        {
            for (vn, vty) in decl_names {
                scopes.last_mut().unwrap().insert(vn, vty);
            }
            stmt_start = false;
            k = after_decl.min(end);
            continue;
        }
        stmt_start = false;

        // Check for prefix `++` / `--` on `this` or an unshadowed field.
        if is_inc_dec(source, toks, k) {
            if let Some(after_target) =
                match_this_or_field_lvalue(source, toks, k + 2, end, ctx.field_map, scopes)
            {
                *ctx.direct_mut = true;
                k = after_target;
                continue;
            }
            k += 2;
            continue;
        }

        // Static qualified struct method call `StructName::Method(args)` passing `this`/field to
        // an `out`/`inout` parameter.
        if toks[k].kind == Kind::Word
            && let Some(&target_si) = ctx.struct_map.get(s_tok)
            && k + 3 < end
            && is_tok(source, toks, k + 1, "::")
            && toks[k + 2].kind == Kind::Word
            && is_tok(source, toks, k + 3, "(")
            && let Some(ac) = matching(source, toks, k + 3)
            && ac < end
        {
            let mname = text(source, &toks[k + 2]);
            let args = call_args(source, toks, k + 3, ac);
            for (ai, arg_r) in args.iter().enumerate() {
                let writes_arg = ctx.structs[target_si].methods.iter().any(|meth| {
                    meth.name == mname && meth.params.get(ai).is_some_and(|p| p.is_out_or_inout)
                });
                if writes_arg
                    && match_this_or_field_lvalue(
                        source,
                        toks,
                        arg_r.start,
                        arg_r.end,
                        ctx.field_map,
                        scopes,
                    ) == Some(arg_r.end)
                {
                    *ctx.direct_mut = true;
                }
            }
            k += 1;
            continue;
        }

        // Unqualified call `name(args)`: check sibling methods (both mutating `this` and
        // `out`/`inout` params on instance or static siblings), built-in `out` intrinsics, and
        // top-level free functions with `out`/`inout` parameters.
        if toks[k].kind == Kind::Word
            && k + 1 < end
            && is_tok(source, toks, k + 1, "(")
            && !(k > start && matches!(text(source, &toks[k - 1]), "." | "::"))
            && let Some(arg_close) = matching(source, toks, k + 1)
            && arg_close < end
        {
            let callee_name = s_tok;
            let args = call_args(source, toks, k + 1, arg_close);
            let is_sibling = ctx.method_names.contains(callee_name);
            if is_sibling {
                ctx.deps
                    .push((ctx.s_idx, callee_name.to_string(), args.len()));
            }
            let out_mask = ctx.func_out_params.get(callee_name);
            for (ai, arg_r) in args.iter().enumerate() {
                let sibling_writes = is_sibling
                    && ctx.structs[ctx.s_idx].methods.iter().any(|meth| {
                        meth.name == callee_name
                            && meth.params.get(ai).is_some_and(|p| p.is_out_or_inout)
                    });
                let writes_arg = sibling_writes
                    || is_builtin_out_arg(callee_name, ai, args.len())
                    || out_mask.is_some_and(|m| m.get(ai).copied().unwrap_or(false));
                if writes_arg
                    && match_this_or_field_lvalue(
                        source,
                        toks,
                        arg_r.start,
                        arg_r.end,
                        ctx.field_map,
                        scopes,
                    ) == Some(arg_r.end)
                {
                    *ctx.direct_mut = true;
                }
            }
            k += 1;
            continue;
        }

        // Check references to `this` or an unshadowed field of `structs[s_idx]`.
        if toks[k].kind == Kind::Word
            && !(k > start && matches!(text(source, &toks[k - 1]), "." | "::"))
        {
            let is_this = s_tok == "this";
            let shadowed = !is_this && scopes.iter().any(|sc| sc.contains_key(s_tok));
            let field_opt = if !is_this && !shadowed {
                ctx.field_map.get(s_tok).copied()
            } else {
                None
            };
            if is_this || field_opt.is_some() {
                let mut cur_ty = if is_this {
                    TypeInfo::Struct(ctx.structs[ctx.s_idx].name.clone())
                } else {
                    field_opt.unwrap().ty.clone()
                };
                let mut chain_end = k + 1;
                let mut ended_with_call = false;
                while chain_end < end {
                    if is_tok(source, toks, chain_end, "[")
                        && let Some(bc) = matching(source, toks, chain_end)
                        && bc < end
                    {
                        cur_ty = cur_ty.elem();
                        chain_end = bc + 1;
                    } else if is_tok(source, toks, chain_end, ".")
                        && chain_end + 1 < end
                        && toks[chain_end + 1].kind == Kind::Word
                    {
                        let mem = text(source, &toks[chain_end + 1]);
                        if chain_end + 2 < end
                            && is_tok(source, toks, chain_end + 2, "(")
                            && let Some(ac) = matching(source, toks, chain_end + 2)
                            && ac < end
                        {
                            let args = call_args(source, toks, chain_end + 2, ac);
                            if let Some(target_s) = cur_ty
                                .as_struct()
                                .and_then(|sn| ctx.struct_map.get(sn).copied())
                            {
                                ctx.deps.push((target_s, mem.to_string(), args.len()));
                            }
                            ended_with_call = true;
                            break;
                        } else {
                            if let Some(target_s) = cur_ty
                                .as_struct()
                                .and_then(|sn| ctx.struct_map.get(sn).copied())
                            {
                                cur_ty = ctx.structs[target_s]
                                    .fields
                                    .iter()
                                    .find(|f| f.name == mem)
                                    .map_or(TypeInfo::Other, |f| f.ty.clone());
                            } else {
                                cur_ty = TypeInfo::Other;
                            }
                            chain_end += 2;
                        }
                    } else {
                        break;
                    }
                }
                if !ended_with_call
                    && (is_assign_op(source, toks, chain_end)
                        || is_inc_dec(source, toks, chain_end))
                {
                    *ctx.direct_mut = true;
                }
            }
        }

        // Check if any member call `recv.SubMethod(..., this.f, ...)` passes `this` or a field
        // into an `out`/`inout` parameter of `SubMethod`.
        if is_tok(source, toks, k, ".")
            && k + 1 < end
            && toks[k + 1].kind == Kind::Word
            && k + 2 < end
            && is_tok(source, toks, k + 2, "(")
            && let Some(ac) = matching(source, toks, k + 2)
            && ac < end
        {
            let mname = text(source, &toks[k + 1]);
            let args = call_args(source, toks, k + 2, ac);
            let any_out = |arg_i: usize| -> bool {
                let owner_matches = |si: usize| {
                    ctx.structs[si].methods.iter().any(|meth| {
                        meth.name == mname
                            && meth.params.get(arg_i).is_some_and(|p| p.is_out_or_inout)
                    })
                };
                if let Some(Some(si)) = ctx.unique_method_owner.get(mname) {
                    owner_matches(*si)
                } else {
                    (0..ctx.structs.len()).any(owner_matches)
                }
            };
            for (ai, arg_r) in args.iter().enumerate() {
                if any_out(ai)
                    && match_this_or_field_lvalue(
                        source,
                        toks,
                        arg_r.start,
                        arg_r.end,
                        ctx.field_map,
                        scopes,
                    ) == Some(arg_r.end)
                {
                    *ctx.direct_mut = true;
                }
            }
        }

        k += 1;
    }

    while scopes.len() > base_scope_len {
        scopes.pop();
    }
}

/// If `toks[start..limit]` starts with an lvalue rooted at `this` or an unshadowed field of the
/// current struct (followed only by `.member` and `[index]` suffixes), returns the token index
/// right after the lvalue.
fn match_this_or_field_lvalue(
    source: &str,
    toks: &[Token],
    start: usize,
    limit: usize,
    field_map: &HashMap<&str, &FieldInfo>,
    scopes: &[HashMap<String, TypeInfo>],
) -> Option<usize> {
    let w = word_at(source, toks, start)?;
    let is_this = w == "this";
    if !is_this && (scopes.iter().any(|sc| sc.contains_key(w)) || !field_map.contains_key(w)) {
        return None;
    }
    let mut end = start + 1;
    while end < limit {
        if is_tok(source, toks, end, "[")
            && let Some(c) = matching(source, toks, end)
            && c < limit
        {
            end = c + 1;
        } else if is_tok(source, toks, end, ".")
            && end + 1 < limit
            && toks[end + 1].kind == Kind::Word
            && !is_tok(source, toks, end + 2, "(")
        {
            end += 2;
        } else {
            break;
        }
    }
    Some(end)
}

/// Attempts to recognize a local variable declaration starting at `k` inside a statement
/// (`[qualifiers] Type name [= init] [, name2 ...] ;`).
/// Returns `Some((declared_vars, token_index_after_type_and_first_name))` where scanning should
/// continue from the returned token so any initializer expressions still get rewritten/analyzed.
fn try_parse_local_decl(
    source: &str,
    toks: &[Token],
    k: usize,
    limit: usize,
    struct_map: &HashMap<String, usize>,
) -> Option<(Vec<(String, TypeInfo)>, usize)> {
    let mut j = k;
    let mut saw_qualifier = false;
    while j < limit {
        if let Some(w) = word_at(source, toks, j)
            && TYPE_QUALIFIERS.contains(&w)
        {
            saw_qualifier = true;
            j += 1;
            continue;
        }
        break;
    }
    if j >= limit {
        return None;
    }
    let first_word = word_at(source, toks, j)?;
    // Keywords that begin statements, never variable declarations.
    if matches!(
        first_word,
        "return"
            | "if"
            | "else"
            | "for"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "default"
            | "break"
            | "continue"
            | "discard"
            | "this"
    ) {
        return None;
    }
    let (base_ty, after_type) = parse_type_spec(source, toks, j, limit, struct_map);
    if after_type >= limit || toks[after_type].kind != Kind::Word {
        return None;
    }
    // Distinguish `Type name ...` from `expr ...`:
    // After `name` must be `;`, `,`, `=`, `[`, or `:` (semantic).
    let after_name = after_type + 1;
    if after_name >= limit {
        return None;
    }
    if !matches!(text(source, &toks[after_name]), ";" | "," | "=" | "[" | ":") {
        return None;
    }
    // Also verify `first_word` looks like a type (a known struct, a qualifier was present, a
    // builtin HLSL type/vector/matrix/buffer, or a known template base followed by `<...>`).
    let is_known_type = saw_qualifier
        || base_ty != TypeInfo::Other
        || is_hlsl_builtin_type(first_word)
        || (is_template_type_base(first_word)
            && match_template_angles(source, toks, j + 1, limit).is_some());
    if !is_known_type {
        // Still allow user typedefs/enums when two plain identifiers precede `;`/`=`/`[`/`,`:
        // in HLSL/C, two adjacent identifiers at statement start (`Foo bar;`, `Foo bar = ...`)
        // can only be a declaration.
        if first_word.as_bytes()[0].is_ascii_digit() {
            return None;
        }
    }

    // Find end of this declaration statement (at current brace depth).
    let d = toks[k].depth;
    let mut end = after_name;
    let mut paren = 0i32;
    while end < limit {
        if toks[end].depth == d {
            match text(source, &toks[end]) {
                "(" => paren += 1,
                ")" => paren -= 1,
                ";" if paren == 0 => break,
                _ => {}
            }
        }
        end += 1;
    }

    let mut vars = Vec::new();
    for (vname, dims) in extract_field_declarators(source, toks, j..end) {
        let mut ty = base_ty.clone();
        for _ in 0..dims {
            ty = TypeInfo::Container(Box::new(ty));
        }
        vars.push((vname, ty));
    }
    if vars.is_empty() {
        return None;
    }
    Some((vars, after_name))
}

fn is_hlsl_builtin_type(word: &str) -> bool {
    if matches!(
        word,
        "void"
            | "bool"
            | "int"
            | "uint"
            | "dword"
            | "half"
            | "float"
            | "double"
            | "fixed"
            | "real"
            | "min16float"
            | "min10float"
            | "min16int"
            | "min12int"
            | "min16uint"
            | "string"
    ) {
        return true;
    }
    let base = word.trim_end_matches(|c: char| c.is_ascii_digit() || c == 'x');
    matches!(
        base,
        "bool"
            | "int"
            | "uint"
            | "half"
            | "float"
            | "double"
            | "fixed"
            | "real"
            | "min16float"
            | "min10float"
            | "min16int"
            | "min12int"
            | "min16uint"
    ) && !base.is_empty()
        && word.len() > base.len()
}

fn method_return_type(s: &StructInfo, method_name: &str, argc: usize) -> TypeInfo {
    let mut found: Option<&TypeInfo> = None;
    for m in &s.methods {
        if m.name != method_name {
            continue;
        }
        let required = m
            .params
            .iter()
            .filter(|p| p.default_eq_tok.is_none())
            .count();
        if argc >= required && argc <= m.params.len() {
            match found {
                None => found = Some(&m.ret_ty),
                Some(prev) if prev == &m.ret_ty => {}
                Some(_) => return TypeInfo::Other,
            }
        }
    }
    if let Some(ty) = found {
        return ty.clone();
    }
    // Fallback: if all overloads of this method return the same type.
    for m in &s.methods {
        if m.name != method_name {
            continue;
        }
        match found {
            None => found = Some(&m.ret_ty),
            Some(prev) if prev == &m.ret_ty => {}
            Some(_) => return TypeInfo::Other,
        }
    }
    found.cloned().unwrap_or(TypeInfo::Other)
}

struct RewriteCtx<'a> {
    source: &'a str,
    toks: &'a [Token],
    structs: &'a [StructInfo],
    struct_map: &'a HashMap<String, usize>,
    global_types: &'a HashMap<String, TypeInfo>,
    func_returns: &'a HashMap<String, TypeInfo>,
    unique_method_owner: &'a HashMap<String, Option<usize>>,
}

struct MethodSelfCtx<'a> {
    struct_idx: usize,
    is_static: bool,
    fields: HashMap<&'a str, TypeInfo>,
    static_fields: HashSet<&'a str>,
    methods: HashMap<&'a str, bool>, // method_name -> is_static (true only if all overloads static)
    renamed_params: HashMap<&'a str, &'a str>,
}

/// Emits lowered forward declarations and definitions for all methods of `structs[s_idx]`.
fn emit_lowered_struct_methods(
    ctx: &RewriteCtx<'_>,
    s_idx: usize,
    line_tracker: &mut LineTracker<'_>,
) -> String {
    let s = &ctx.structs[s_idx];
    let mut out = String::new();

    // 1. Emit forward declarations (carrying any default parameter values).
    out.push('\n');
    for m in &s.methods {
        out.push_str(&format_method_signature(ctx, s_idx, m, true));
        out.push_str(";\n");
    }

    // 2. Emit lowered definitions with `#line` directives pointing back to original source lines.
    let field_map: HashMap<&str, TypeInfo> = s
        .fields
        .iter()
        .map(|f| (f.name.as_str(), f.ty.clone()))
        .collect();
    let static_fields: HashSet<&str> = s
        .fields
        .iter()
        .filter(|f| f.is_static)
        .map(|f| f.name.as_str())
        .collect();
    let mut method_is_static: HashMap<&str, bool> = HashMap::new();
    for m in &s.methods {
        method_is_static
            .entry(m.name.as_str())
            .and_modify(|st| *st &= m.is_static)
            .or_insert(m.is_static);
    }

    for m in &s.methods {
        let Some(body_open) = m.body_open else {
            continue;
        };
        let body_close = m.body_close.unwrap();
        let (mline, mfile) = line_tracker.at(ctx.toks[m.item_start].start);
        out.push_str(&format_line_directive(mline, mfile.as_deref()));
        out.push_str(&format_method_signature(ctx, s_idx, m, false));
        out.push(' ');

        let mut renamed_params: HashMap<&str, &str> = HashMap::new();
        let mut param_scope: HashMap<String, TypeInfo> = HashMap::new();
        for p in &m.params {
            if let Some(ref orig) = p.name {
                param_scope.insert(orig.clone(), p.ty.clone());
                if let Some(ref ren) = p.renamed_name {
                    renamed_params.insert(orig.as_str(), ren.as_str());
                }
            }
        }
        let self_ctx = MethodSelfCtx {
            struct_idx: s_idx,
            is_static: m.is_static,
            fields: field_map.clone(),
            static_fields: static_fields.clone(),
            methods: method_is_static.clone(),
            renamed_params,
        };
        let mut scopes = vec![param_scope, HashMap::new()];
        let body_text = rewrite_token_range(
            ctx,
            body_open,
            body_close + 1,
            &mut scopes,
            Some(&self_ctx),
            true,
        );
        out.push_str(&body_text);
        out.push('\n');
    }

    let (after_line, after_file) = line_tracker.at(ctx.toks[s.semi].end);
    out.push_str(&format_line_directive(after_line, after_file.as_deref()));
    out
}

fn lowered_method_name(struct_name: &str, method_name: &str) -> String {
    format!("{METHOD_PREFIX}{struct_name}_{method_name}")
}

/// Renders a method's return type tokens while stripping leading/interleaved `static` and `inline`
/// method storage qualifiers that do not belong on a free-function return type.
fn format_return_type(ctx: &RewriteCtx<'_>, ret_start: usize, ret_end: usize) -> String {
    if ret_start >= ret_end {
        return "void".to_string();
    }
    let has_strip = (ret_start..ret_end).any(|k| {
        word_at(ctx.source, ctx.toks, k).is_some_and(|w| matches!(w, "static" | "inline"))
    });
    if !has_strip {
        return ctx.source[ctx.toks[ret_start].start..ctx.toks[ret_end - 1].end]
            .trim()
            .to_string();
    }
    let mut out = String::new();
    let mut prev_end: Option<usize> = None;
    for k in ret_start..ret_end {
        if word_at(ctx.source, ctx.toks, k).is_some_and(|w| matches!(w, "static" | "inline")) {
            continue;
        }
        if let Some(pe) = prev_end
            && ctx.toks[k].start > pe
        {
            out.push(' ');
        }
        out.push_str(text(ctx.source, &ctx.toks[k]));
        prev_end = Some(ctx.toks[k].end);
    }
    if out.is_empty() {
        "void".to_string()
    } else {
        out
    }
}

fn format_method_signature(
    ctx: &RewriteCtx<'_>,
    s_idx: usize,
    m: &MethodInfo,
    include_defaults: bool,
) -> String {
    let s = &ctx.structs[s_idx];
    let ret = format_return_type(ctx, m.ret_start, m.ret_end);
    let lowered = lowered_method_name(&s.name, &m.name);
    let mut sig = format!("{ret} {lowered}(");
    let mut first_param = true;
    if !m.is_static {
        let qual = if m.mutates_this { "inout" } else { "in" };
        sig.push_str(&format!("{qual} {} {THIS_PARAM}", s.name));
        first_param = false;
    }
    for p in &m.params {
        if !first_param {
            sig.push_str(", ");
        }
        first_param = false;
        let end_tok = if include_defaults {
            p.tok_range.end
        } else {
            p.default_eq_tok.unwrap_or(p.tok_range.end)
        };
        if p.tok_range.start >= end_tok {
            continue;
        }
        let raw_start = ctx.toks[p.tok_range.start].start;
        let raw_end = ctx.toks[end_tok - 1].end;
        if let (Some(nt), Some(renamed)) = (p.name_tok, &p.renamed_name)
            && nt >= p.tok_range.start
            && nt < end_tok
        {
            let nt_start = ctx.toks[nt].start;
            let nt_end = ctx.toks[nt].end;
            sig.push_str(ctx.source[raw_start..nt_start].trim_start());
            sig.push_str(renamed);
            sig.push_str(ctx.source[nt_end..raw_end].trim_end());
        } else {
            sig.push_str(ctx.source[raw_start..raw_end].trim());
        }
    }
    sig.push(')');
    if !m.post_sig_range.is_empty() {
        let ps = ctx.toks[m.post_sig_range.start].start;
        let pe = ctx.toks[m.post_sig_range.end - 1].end;
        let post = ctx.source[ps..pe].trim();
        if !post.is_empty() && post != "const" {
            sig.push(' ');
            sig.push_str(post);
        }
    }
    sig
}

/// Rewrites top-level function bodies (outside structs) that call struct methods.
fn rewrite_top_level_bodies(
    ctx: &RewriteCtx<'_>,
    removed: &mut Vec<Range<usize>>,
    inserts: &mut Vec<(usize, String)>,
) {
    let toks = ctx.toks;
    let source = ctx.source;
    let mut k = 0usize;
    while k < toks.len() {
        if toks[k].depth != 0 {
            k += 1;
            continue;
        }
        let after_attrs = skip_attributes(source, toks, k, toks.len());
        if after_attrs >= toks.len() {
            break;
        }
        // Skip structs and cbuffers.
        if matches!(
            word_at(source, toks, after_attrs),
            Some("struct" | "cbuffer" | "tbuffer")
        ) {
            let mut j = after_attrs + 1;
            while j < toks.len()
                && !(toks[j].depth == 0 && matches!(text(source, &toks[j]), "{" | ";"))
            {
                j += 1;
            }
            if j < toks.len() && is_tok(source, toks, j, "{") {
                k = matching(source, toks, j).map_or(j + 1, |c| c + 1);
            } else {
                k = (j + 1).min(toks.len());
            }
            continue;
        }
        // Look for top-level function definition `ret name ( params ) [: sem] { body }`.
        let mut j = after_attrs;
        let mut saw_eq = false;
        let mut func_paren = None;
        while j < toks.len() {
            if toks[j].depth == 0 {
                let s = text(source, &toks[j]);
                if s == ";" {
                    break;
                }
                if s == "=" {
                    saw_eq = true;
                } else if s == "(" && !saw_eq && j > after_attrs && toks[j - 1].kind == Kind::Word {
                    func_paren = Some(j);
                    break;
                } else if s == "{" {
                    if let Some(c) = matching(source, toks, j) {
                        j = c + 1;
                        continue;
                    }
                }
            }
            j += 1;
        }
        if let Some(paren_open) = func_paren
            && let Some(paren_close) = matching(source, toks, paren_open)
        {
            let mut after = paren_close + 1;
            while after < toks.len()
                && !(toks[after].depth == 0 && matches!(text(source, &toks[after]), "{" | ";"))
            {
                after += 1;
            }
            if after < toks.len()
                && is_tok(source, toks, after, "{")
                && let Some(body_close) = matching(source, toks, after)
            {
                // Collect function parameters into initial scope.
                let mut param_scope: HashMap<String, TypeInfo> = HashMap::new();
                for pr in param_list_items(source, toks, paren_open, paren_close) {
                    if pr.len() == 1 && is_tok(source, toks, pr.start, "void") {
                        continue;
                    }
                    let sig_end = (pr.start..pr.end)
                        .find(|&t| matches!(text(source, &toks[t]), "=" | ":"))
                        .unwrap_or(pr.end);
                    let arr_tok = (pr.start..sig_end).find(|&t| is_tok(source, toks, t, "["));
                    let before_arr = arr_tok.unwrap_or(sig_end);
                    let (mut pty, after_type) =
                        parse_type_spec(source, toks, pr.start, before_arr, ctx.struct_map);
                    if let Some(nt) = (after_type..before_arr)
                        .rev()
                        .find(|&t| toks[t].kind == Kind::Word)
                    {
                        let mut t = nt + 1;
                        while t < sig_end {
                            if is_tok(source, toks, t, "[") {
                                pty = TypeInfo::Container(Box::new(pty));
                                if let Some(c) = matching(source, toks, t) {
                                    t = c + 1;
                                    continue;
                                }
                            }
                            t += 1;
                        }
                        param_scope.insert(text(source, &toks[nt]).to_string(), pty);
                    }
                }
                let mut scopes = vec![param_scope, HashMap::new()];
                let orig = &source[toks[after].start..toks[body_close].end];
                let rewritten =
                    rewrite_token_range(ctx, after, body_close + 1, &mut scopes, None, true);
                if rewritten != orig {
                    removed.push(toks[after].start..toks[body_close].end);
                    inserts.push((toks[after].start, rewritten));
                }
                k = body_close + 1;
                continue;
            }
            k = (after + 1).min(toks.len());
            continue;
        }
        k = (j + 1).min(toks.len());
    }
}

/// Rewrites `toks[start..end]` preserving original trivia (whitespace, comments, `#line`) between
/// untouched tokens, while rewriting:
/// - `this` / unshadowed field accesses / renamed parameters (when `self_ctx` is `Some`),
/// - unqualified sibling method calls (when `self_ctx` is `Some`),
/// - static struct method calls `S::Method(args)`,
/// - chained & nested member method calls `expr.Method(args)`.
fn rewrite_token_range(
    ctx: &RewriteCtx<'_>,
    start: usize,
    end: usize,
    scopes: &mut Vec<HashMap<String, TypeInfo>>,
    self_ctx: Option<&MethodSelfCtx<'_>>,
    allow_decls: bool,
) -> String {
    if start >= end {
        return String::new();
    }
    let source = ctx.source;
    let toks = ctx.toks;
    let mut out = String::with_capacity(toks[end - 1].end - toks[start].start + 32);
    let mut prev_byte = toks[start].start;
    let mut k = start;
    let mut stmt_start = true;
    let base_scope_len = scopes.len();

    while k < end {
        // Emit original trivia between previous token and `toks[k]`.
        if toks[k].start > prev_byte {
            out.push_str(&source[prev_byte..toks[k].start]);
        }

        let s_tok = text(source, &toks[k]);

        if s_tok == "{" {
            out.push('{');
            prev_byte = toks[k].end;
            scopes.push(HashMap::new());
            stmt_start = true;
            k += 1;
            continue;
        }
        if s_tok == "}" {
            out.push('}');
            prev_byte = toks[k].end;
            if scopes.len() > base_scope_len {
                scopes.pop();
            }
            stmt_start = true;
            k += 1;
            continue;
        }
        if s_tok == ";" {
            out.push(';');
            prev_byte = toks[k].end;
            stmt_start = true;
            k += 1;
            continue;
        }

        // `default:` and `case <expr>:` labels restore `stmt_start = true` so a local variable
        // declaration immediately following a switch label is tracked accurately.
        if s_tok == "default" && k + 1 < end && is_tok(source, toks, k + 1, ":") {
            out.push_str(&source[toks[k].start..toks[k + 1].end]);
            prev_byte = toks[k + 1].end;
            stmt_start = true;
            k += 2;
            continue;
        }
        if s_tok == "case"
            && let Some(colon) = find_case_colon(source, toks, k + 1, end)
        {
            out.push_str("case");
            if k + 1 < colon {
                out.push_str(&source[toks[k].end..toks[k + 1].start]);
                let expr = rewrite_token_range(ctx, k + 1, colon, scopes, self_ctx, false);
                out.push_str(&expr);
                out.push_str(&source[toks[colon - 1].end..toks[colon].end]);
            } else {
                out.push_str(&source[toks[k].end..toks[colon].end]);
            }
            prev_byte = toks[colon].end;
            stmt_start = true;
            k = colon + 1;
            continue;
        }

        // `for (init; cond; step) body`: track loop-header local declaration scoped to the loop
        // body so it does not leak and shadow struct fields after the loop ends. Only `init`
        // allows local declarations (`cond` and `step` are pure expressions).
        if s_tok == "for"
            && k + 1 < end
            && is_tok(source, toks, k + 1, "(")
            && let Some(fc) = matching(source, toks, k + 1)
            && fc < end
        {
            out.push_str("for");
            out.push_str(&source[toks[k].end..toks[k + 1].end]);
            scopes.push(HashMap::new());
            if k + 2 < fc {
                out.push_str(&source[toks[k + 1].end..toks[k + 2].start]);
                if let Some(semi) = find_for_first_semi(source, toks, k + 1, fc) {
                    if k + 2 < semi {
                        let init_str =
                            rewrite_token_range(ctx, k + 2, semi, scopes, self_ctx, true);
                        out.push_str(&init_str);
                        out.push_str(&source[toks[semi - 1].end..toks[semi].end]);
                    } else {
                        out.push(';');
                    }
                    if semi + 1 < fc {
                        out.push_str(&source[toks[semi].end..toks[semi + 1].start]);
                        let rest_str =
                            rewrite_token_range(ctx, semi + 1, fc, scopes, self_ctx, false);
                        out.push_str(&rest_str);
                        out.push_str(&source[toks[fc - 1].end..toks[fc].end]);
                    } else {
                        out.push_str(&source[toks[semi].end..toks[fc].end]);
                    }
                } else {
                    let inner = rewrite_token_range(ctx, k + 2, fc, scopes, self_ctx, true);
                    out.push_str(&inner);
                    out.push_str(&source[toks[fc - 1].end..toks[fc].end]);
                }
            } else {
                out.push_str(&source[toks[k + 1].end..toks[fc].end]);
            }
            let body_start = fc + 1;
            let body_end = if body_start < end {
                find_stmt_end(source, toks, body_start, end)
            } else {
                body_start
            };
            if body_start < body_end {
                out.push_str(&source[toks[fc].end..toks[body_start].start]);
                let body = rewrite_token_range(ctx, body_start, body_end, scopes, self_ctx, true);
                out.push_str(&body);
                scopes.pop();
                prev_byte = toks[body_end - 1].end;
                stmt_start = true;
                k = body_end;
            } else {
                scopes.pop();
                prev_byte = toks[fc].end;
                stmt_start = true;
                k = fc + 1;
            }
            continue;
        }

        // `if` / `while` / `switch`: rewrite parenthesized condition with `allow_decls = false`
        // and restore `stmt_start = true` for the controlled statement.
        if matches!(s_tok, "if" | "while" | "switch")
            && k + 1 < end
            && is_tok(source, toks, k + 1, "(")
            && let Some(pc) = matching(source, toks, k + 1)
            && pc < end
        {
            out.push_str(s_tok);
            out.push_str(&source[toks[k].end..toks[k + 1].end]);
            if k + 2 < pc {
                out.push_str(&source[toks[k + 1].end..toks[k + 2].start]);
                let cond = rewrite_token_range(ctx, k + 2, pc, scopes, self_ctx, false);
                out.push_str(&cond);
                out.push_str(&source[toks[pc - 1].end..toks[pc].end]);
            } else {
                out.push_str(&source[toks[k + 1].end..toks[pc].end]);
            }
            prev_byte = toks[pc].end;
            stmt_start = true;
            k = pc + 1;
            continue;
        }

        // Track local variable declarations at statement start so their types & field shadowing
        // are known for the remainder of the block.
        if allow_decls
            && stmt_start
            && let Some((decl_vars, after_name)) =
                try_parse_local_decl(source, toks, k, end, ctx.struct_map)
        {
            for (vn, vty) in decl_vars {
                scopes.last_mut().unwrap().insert(vn, vty);
            }
            // Copy the type + first variable name verbatim without rewriting the type name!
            out.push_str(&source[toks[k].start..toks[after_name - 1].end]);
            prev_byte = toks[after_name - 1].end;
            stmt_start = false;
            k = after_name;
            continue;
        }

        // Skip keywords that take parenthesized condition/expression without being calls.
        if matches!(s_tok, "if" | "while" | "switch" | "return" | "else" | "do") {
            out.push_str(s_tok);
            prev_byte = toks[k].end;
            stmt_start = matches!(s_tok, "else" | "do");
            k += 1;
            continue;
        }

        stmt_start = false;

        // Check for a postfix expression chain starting at `k` (`ident`, `S::M(...)`, or `(...)`).
        let starts_chain = toks[k].kind == Kind::Word || s_tok == "(";
        let prev_is_member = k > start && matches!(text(source, &toks[k - 1]), "." | "::");
        if starts_chain && !prev_is_member {
            let (rendered, _ty, next_k) = rewrite_postfix_chain(ctx, k, end, scopes, self_ctx);
            out.push_str(&rendered);
            prev_byte = toks[next_k - 1].end;
            k = next_k;
            continue;
        }

        // Default: copy token verbatim.
        out.push_str(s_tok);
        prev_byte = toks[k].end;
        k += 1;
    }

    if toks[end - 1].end > prev_byte {
        out.push_str(&source[prev_byte..toks[end - 1].end]);
    }
    while scopes.len() > base_scope_len {
        scopes.pop();
    }
    out
}

/// Looks up the static type of an identifier in the current local scopes, current struct fields,
/// or global environment.
fn lookup_var_type(
    name: &str,
    ctx: &RewriteCtx<'_>,
    scopes: &[HashMap<String, TypeInfo>],
    self_ctx: Option<&MethodSelfCtx<'_>>,
) -> TypeInfo {
    for sc in scopes.iter().rev() {
        if let Some(ty) = sc.get(name) {
            return ty.clone();
        }
    }
    if let Some(sc) = self_ctx {
        if name == "this" {
            return TypeInfo::Struct(ctx.structs[sc.struct_idx].name.clone());
        }
        if let Some(ty) = sc.fields.get(name) {
            return ty.clone();
        }
    }
    ctx.global_types
        .get(name)
        .cloned()
        .unwrap_or(TypeInfo::Other)
}

/// Parses and rewrites a single postfix chain starting at `k` (within `end`), returning
/// `(rewritten_text, deduced_type, next_token_index)`.
fn rewrite_postfix_chain(
    ctx: &RewriteCtx<'_>,
    k: usize,
    end: usize,
    scopes: &mut Vec<HashMap<String, TypeInfo>>,
    self_ctx: Option<&MethodSelfCtx<'_>>,
) -> (String, TypeInfo, usize) {
    let source = ctx.source;
    let toks = ctx.toks;

    // 1. Parse primary expression.
    let (mut acc, mut ty, mut cur) = if is_tok(source, toks, k, "(")
        && let Some(close) = matching(source, toks, k)
        && close < end
    {
        // Check C-style cast `(StructType)expr` vs parenthesized expression `(expr)`.
        // Do not treat `(w)` as a cast when `w` is shadowed by a parameter/local variable (e.g.
        // `void Foo(float transform) { float y = (transform) + 1.0; }`).
        if close == k + 2
            && let Some(w) = word_at(source, toks, k + 1)
            && ctx.struct_map.contains_key(w)
            && !scopes.iter().any(|sc| sc.contains_key(w))
            && close + 1 < end
            && (toks[close + 1].kind == Kind::Word
                || matches!(text(source, &toks[close + 1]), "(" | "-" | "+" | "!" | "~"))
        {
            // Keep cast `(StructType)` verbatim; the operand is handled by subsequent tokens.
            return (
                source[toks[k].start..toks[close].end].to_string(),
                TypeInfo::Struct(w.to_string()),
                close + 1,
            );
        }
        let inner = if k + 1 < close {
            // Deduce inner type if `(expr)` is a single postfix chain or cast.
            let (inner_text, inner_ty) = rewrite_paren_inner(ctx, k + 1, close, scopes, self_ctx);
            let mut s = String::new();
            s.push('(');
            s.push_str(&source[toks[k].end..toks[k + 1].start]);
            s.push_str(&inner_text);
            s.push_str(&source[toks[close - 1].end..toks[close].start]);
            s.push(')');
            (s, inner_ty)
        } else {
            (
                source[toks[k].start..toks[close].end].to_string(),
                TypeInfo::Other,
            )
        };
        (inner.0, inner.1, close + 1)
    } else if toks[k].kind == Kind::Word {
        let w = text(source, &toks[k]);

        // Static struct method call: `StructName::Method(args)`.
        if let Some(&s_idx) = ctx.struct_map.get(w)
            && k + 3 < end
            && is_tok(source, toks, k + 1, "::")
            && toks[k + 2].kind == Kind::Word
            && is_tok(source, toks, k + 3, "(")
            && let Some(ac) = matching(source, toks, k + 3)
            && ac < end
        {
            let mname = text(source, &toks[k + 2]);
            let s = &ctx.structs[s_idx];
            if s.methods.iter().any(|m| m.name == mname) {
                let args = call_args(source, toks, k + 3, ac);
                let rewritten_args: Vec<String> = args
                    .iter()
                    .map(|ar| rewrite_token_range(ctx, ar.start, ar.end, scopes, self_ctx, false))
                    .collect();
                let call = format!(
                    "{}({})",
                    lowered_method_name(&s.name, mname),
                    rewritten_args.join(", ")
                );
                let ret_ty = method_return_type(s, mname, args.len());
                (call, ret_ty, ac + 1)
            } else {
                (
                    source[toks[k].start..toks[k + 2].end].to_string(),
                    TypeInfo::Other,
                    k + 3,
                )
            }
        }
        // Unqualified function/method call: `name(args)`.
        else if k + 1 < end
            && is_tok(source, toks, k + 1, "(")
            && let Some(ac) = matching(source, toks, k + 1)
            && ac < end
        {
            let args = call_args(source, toks, k + 1, ac);
            let rewritten_args: Vec<String> = args
                .iter()
                .map(|ar| rewrite_token_range(ctx, ar.start, ar.end, scopes, self_ctx, false))
                .collect();
            if let Some(sc) = self_ctx
                && let Some(&is_static_method) = sc.methods.get(w)
            {
                let s = &ctx.structs[sc.struct_idx];
                let lowered = lowered_method_name(&s.name, w);
                let call = if is_static_method || sc.is_static {
                    format!("{lowered}({})", rewritten_args.join(", "))
                } else if rewritten_args.is_empty() {
                    format!("{lowered}({THIS_PARAM})")
                } else {
                    format!("{lowered}({THIS_PARAM}, {})", rewritten_args.join(", "))
                };
                let ret_ty = method_return_type(s, w, args.len());
                (call, ret_ty, ac + 1)
            } else {
                let call = format!("{w}({})", rewritten_args.join(", "));
                let ret_ty = ctx.func_returns.get(w).cloned().unwrap_or_else(|| {
                    if ctx.struct_map.contains_key(w) {
                        TypeInfo::Struct(w.to_string())
                    } else {
                        TypeInfo::Other
                    }
                });
                (call, ret_ty, ac + 1)
            }
        }
        // Plain identifier (`this`, renamed param, unshadowed field, or local/global var).
        else {
            let mut rendered = w.to_string();
            let mut vty = lookup_var_type(w, ctx, scopes, self_ctx);
            if let Some(sc) = self_ctx {
                if w == "this" && !sc.is_static {
                    rendered = THIS_PARAM.to_string();
                    vty = TypeInfo::Struct(ctx.structs[sc.struct_idx].name.clone());
                } else {
                    let shadowed = scopes.iter().any(|scope| scope.contains_key(w));
                    if shadowed {
                        // If it's a renamed parameter (shadowed struct type name or `_this`) and
                        // not shadowed by an inner local variable, use the renamed parameter name.
                        let inner_shadowed = scopes[1..].iter().any(|scope| scope.contains_key(w));
                        if !inner_shadowed && let Some(&ren) = sc.renamed_params.get(w) {
                            rendered = ren.to_string();
                        }
                    } else if sc.static_fields.contains(w) {
                        rendered = format!("{}::{w}", ctx.structs[sc.struct_idx].name);
                    } else if !sc.is_static && sc.fields.contains_key(w) {
                        rendered = format!("{THIS_PARAM}.{w}");
                    }
                }
            }
            (rendered, vty, k + 1)
        }
    } else {
        return (text(source, &toks[k]).to_string(), TypeInfo::Other, k + 1);
    };

    // 2. Consume postfix suffixes: `[index]`, `.field`, `.Method(args)`.
    while cur < end {
        if is_tok(source, toks, cur, "[")
            && let Some(bc) = matching(source, toks, cur)
            && bc < end
        {
            let idx_text = rewrite_token_range(ctx, cur + 1, bc, scopes, self_ctx, false);
            acc.push('[');
            acc.push_str(&idx_text);
            acc.push(']');
            ty = ty.elem();
            cur = bc + 1;
            continue;
        }
        if is_tok(source, toks, cur, ".") && cur + 1 < end && toks[cur + 1].kind == Kind::Word {
            let member = text(source, &toks[cur + 1]);
            if cur + 2 < end
                && is_tok(source, toks, cur + 2, "(")
                && let Some(ac) = matching(source, toks, cur + 2)
                && ac < end
            {
                let args = call_args(source, toks, cur + 2, ac);
                let rewritten_args: Vec<String> = args
                    .iter()
                    .map(|ar| rewrite_token_range(ctx, ar.start, ar.end, scopes, self_ctx, false))
                    .collect();

                // Resolve whether `acc.member(args)` is a struct method call.
                let target_struct: Option<usize> = if let Some(sn) = ty.as_struct() {
                    ctx.struct_map
                        .get(sn)
                        .copied()
                        .filter(|&si| ctx.structs[si].methods.iter().any(|m| m.name == member))
                } else if !matches!(ty, TypeInfo::BuiltinObject | TypeInfo::Container(_))
                    && !BUILTIN_OBJECT_METHODS.contains(&member)
                {
                    ctx.unique_method_owner.get(member).copied().flatten()
                } else {
                    None
                };

                if let Some(s_idx) = target_struct {
                    let s = &ctx.structs[s_idx];
                    let lowered = lowered_method_name(&s.name, member);
                    let is_static_only = s
                        .methods
                        .iter()
                        .filter(|m| m.name == member)
                        .all(|m| m.is_static);
                    acc = if is_static_only {
                        format!("{lowered}({})", rewritten_args.join(", "))
                    } else if rewritten_args.is_empty() {
                        format!("{lowered}({acc})")
                    } else {
                        format!("{lowered}({acc}, {})", rewritten_args.join(", "))
                    };
                    ty = method_return_type(s, member, args.len());
                } else {
                    // Built-in object method (e.g. `buf.Load(i)`, `buf.Consume()`, `tex.Sample(...)`).
                    acc.push('.');
                    acc.push_str(member);
                    acc.push('(');
                    acc.push_str(&rewritten_args.join(", "));
                    acc.push(')');
                    if matches!(ty, TypeInfo::Container(_)) && matches!(member, "Load" | "Consume")
                    {
                        ty = ty.elem();
                    } else {
                        ty = TypeInfo::Other;
                    }
                }
                cur = ac + 1;
                continue;
            }

            // Plain field access `.member`.
            acc.push('.');
            acc.push_str(member);
            if let Some(sn) = ty.as_struct()
                && let Some(&s_idx) = ctx.struct_map.get(sn)
            {
                ty = ctx.structs[s_idx]
                    .fields
                    .iter()
                    .find(|f| f.name == member)
                    .map_or(TypeInfo::Other, |f| f.ty.clone());
            } else {
                ty = TypeInfo::Other;
            }
            cur += 2;
            continue;
        }
        break;
    }

    (acc, ty, cur)
}

/// Rewrites the tokens inside `(...)` and returns `(text, deduced_type)` so parenthesized
/// receivers like `(a.Inverse()).TransformPoint(p)` or `((aabb)0).IntersectsAabb(b)` preserve
/// their struct type.
fn rewrite_paren_inner(
    ctx: &RewriteCtx<'_>,
    start: usize,
    end: usize,
    scopes: &mut Vec<HashMap<String, TypeInfo>>,
    self_ctx: Option<&MethodSelfCtx<'_>>,
) -> (String, TypeInfo) {
    let source = ctx.source;
    let toks = ctx.toks;
    // Pattern 1: C-style cast `(StructType)expr` inside outer parens `((StructType)expr)`.
    if is_tok(source, toks, start, "(")
        && let Some(c) = matching(source, toks, start)
        && c == start + 2
        && c + 1 < end
        && let Some(w) = word_at(source, toks, start + 1)
        && ctx.struct_map.contains_key(w)
        && !scopes.iter().any(|sc| sc.contains_key(w))
    {
        let text = rewrite_token_range(ctx, start, end, scopes, self_ctx, false);
        return (text, TypeInfo::Struct(w.to_string()));
    }
    // Pattern 2: Single postfix chain spanning `start..end`.
    if toks[start].kind == Kind::Word || is_tok(source, toks, start, "(") {
        let mut temp_scopes = scopes.clone();
        let (rendered, ty, next_k) =
            rewrite_postfix_chain(ctx, start, end, &mut temp_scopes, self_ctx);
        if next_k == end {
            *scopes = temp_scopes;
            return (rendered, ty);
        }
    }
    (
        rewrite_token_range(ctx, start, end, scopes, self_ctx, false),
        TypeInfo::Other,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_struct_methods_returns_none() {
        let src =
            "struct Plain { float4 a; float4 b; };\nfloat4 f(Plain p) { return p.a + p.b; }\n";
        let toks = crate::scopes::tokens(src);
        assert!(lower_struct_methods_with_tokens(src, &toks).is_none());
    }

    #[test]
    fn self_referential_methods_and_shadowed_param_type_lower_cleanly() {
        let src = r#"
struct transform {
    float4 translation;
    float4 scale;
    float4 rotation;
    transform Transform(float4 t, float4 r, float4 s) {
        transform tr;
        tr.translation = t;
        tr.rotation = r;
        tr.scale = s;
        return tr;
    }
    transform Inverse() {
        return Transform(-translation, rotation, 1.0 / scale);
    }
    float4 TransformPoint(float4 p) {
        return p * scale + translation;
    }
};
struct aabb {
    float4 min_;
    float4 max_;
    bool IntersectsAabb(in aabb b, bool in2D = false) {
        if (in2D) return all(min_.xy <= b.max_.xy);
        return all(min_.xyz <= b.max_.xyz);
    }
    void EncapsulateBounds(in aabb bounds) {
        min_ = min(min_, bounds.min_);
        max_ = max(max_, bounds.max_);
    }
    void Transform(in transform transform) {
        min_ = transform.TransformPoint(min_);
        max_ = transform.TransformPoint(max_);
    }
};
"#;
        let out = lower_struct_methods(src);
        // Structs retain only data fields.
        assert!(out.contains("in transform _this"), "{out}");
        assert!(
            out.contains("in aabb _this, in aabb b, bool in2D = false);"),
            "{out}"
        );
        assert!(out.contains("inout aabb _this, in aabb bounds"), "{out}");
        assert!(
            out.contains("inout aabb _this, in transform _unbound_p_transform"),
            "{out}"
        );
        assert!(
            out.contains("__unbound_m_transform_TransformPoint(_unbound_p_transform, _this.min_)"),
            "{out}"
        );
    }

    #[test]
    fn for_loop_scoping_comparison_args_and_static_methods_lower_cleanly() {
        let src = r#"
struct Counter {
    int i;
    static Counter Zero() {
        Counter c;
        c.i = 0;
        return c;
    }
    int Pick(bool flag, int fallback) {
        for (int i = 0; i < 4; i++) {
            fallback += i;
        }
        return flag ? i : fallback;
    }
    int Eval(int a, int b) {
        return Pick(a < b, a > b ? 1 : 2);
    }
};
int Run(int a, int b) {
    Counter c = Counter::Zero();
    return c.Eval(a, b);
}
"#;
        let out = lower_struct_methods(src);
        // `for (int i = ...)` must NOT shadow `this.i` after the loop ends.
        assert!(out.contains("return flag ? _this.i : fallback;"), "{out}");
        // Comparison operators `<` and `>` inside method call arguments must not break splitting.
        assert!(
            out.contains("__unbound_m_Counter_Pick(_this, a < b, a > b ? 1 : 2)"),
            "{out}"
        );
        // Static method call lowers without `_this`.
        assert!(
            out.contains("Counter c = __unbound_m_Counter_Zero();"),
            "{out}"
        );
    }

    #[test]
    fn comparison_angles_not_misread_as_template_declarations() {
        let src = r#"
struct Bounds {
    float4 min_;
    float4 max_;
    int count;
    int limit;
    int Check(float4 p, float4 arr[4]) {
        int hits = 0;
        for (int i = 0; i < count && limit > i; i++) {
            if (min_.x < p.x && max_.x > arr[i].x) {
                hits += 1;
            }
        }
        return hits;
    }
};
"#;
        let out = lower_struct_methods(src);
        assert!(
            out.contains("for (int i = 0; i < _this.count && _this.limit > i; i++)"),
            "{out}"
        );
        assert!(
            out.contains("if (_this.min_.x < p.x && _this.max_.x > arr[i].x)"),
            "{out}"
        );
        // `Check` does not mutate `this`.
        assert!(out.contains("in Bounds _this"), "{out}");
    }

    #[test]
    fn for_loop_mutability_scoping_and_braceless_nested_bodies() {
        let src = r#"
struct State {
    int i;
    int acc;
    void MutateAfterFor() {
        for (int i = 0; i < 4; i++)
            if (i > 1) {
                acc += i;
            } else {
                acc += 0;
            }
        i = 9;
    }
    int ReadOnlyNestedFor() {
        int sum = 0;
        for (int i = 0; i < 3; i++)
            for (int j = 0; j < 2; j++)
                sum += i + j;
        return sum + i;
    }
};
"#;
        let out = lower_struct_methods(src);
        // `i = 9;` after the `for` loop mutates `this.i` -> must be `inout State _this`.
        assert!(
            out.contains("void __unbound_m_State_MutateAfterFor(inout State _this)"),
            "{out}"
        );
        assert!(out.contains("_this.i = 9;"), "{out}");
        // `ReadOnlyNestedFor` only mutates loop locals `i`/`j` and `sum` -> must stay `in`.
        assert!(
            out.contains("int __unbound_m_State_ReadOnlyNestedFor(in State _this)"),
            "{out}"
        );
        assert!(out.contains("return sum + _this.i;"), "{out}");
    }

    #[test]
    fn builtin_out_intrinsics_and_static_sibling_out_mark_mutating() {
        let src = r#"
struct Trig {
    float s;
    float c;
    float frac;
    static void Fill(out float dst, float val) {
        dst = val;
    }
    void ComputeSinCos(float a) {
        sincos(a, s, c);
    }
    float ComputeModf(float a) {
        return modf(a, frac);
    }
    void FillViaStatic(float v) {
        Fill(s, v);
    }
    void FillViaQualifiedStatic(float v) {
        Trig::Fill(c, v);
    }
};
"#;
        let out = lower_struct_methods(src);
        assert!(
            out.contains("void __unbound_m_Trig_ComputeSinCos(inout Trig _this, float a)"),
            "{out}"
        );
        assert!(
            out.contains("float __unbound_m_Trig_ComputeModf(inout Trig _this, float a)"),
            "{out}"
        );
        assert!(
            out.contains("void __unbound_m_Trig_FillViaStatic(inout Trig _this, float v)"),
            "{out}"
        );
        assert!(
            out.contains("void __unbound_m_Trig_FillViaQualifiedStatic(inout Trig _this, float v)"),
            "{out}"
        );
    }

    #[test]
    fn unnamed_struct_param_not_renamed_and_shadowed_paren_var_rewritten() {
        let src = r#"
struct transform {
    float x;
    void Dummy(in transform);
    float UseShadowed(float transform) {
        return (transform) + x;
    }
    const static transform Identity() {
        transform t;
        t.x = 1.0;
        return t;
    }
    void Touch() {
        x = 2.0;
    }
    float Touch(float v) {
        return x + v;
    }
    float CallNonMutatingOverload(float v) {
        return Touch(v);
    }
};
"#;
        let out = lower_struct_methods(src);
        // Unnamed `in transform` parameter must keep its type name untouched.
        assert!(
            out.contains("void __unbound_m_transform_Dummy(inout transform _this, in transform);"),
            "{out}"
        );
        // Shadowed `(transform) + x` must rewrite `(transform)` to `(_unbound_p_transform)`.
        assert!(
            out.contains("return (_unbound_p_transform) + _this.x;"),
            "{out}"
        );
        // `const static` must strip `static` while keeping `const` and no `_this`.
        assert!(
            out.contains("const transform __unbound_m_transform_Identity()"),
            "{out}"
        );
        assert!(!out.contains("const static transform"), "{out}");
        // 1-arg non-mutating `Touch(v)` must not inherit mutability from 0-arg `Touch()`.
        assert!(
            out.contains("float __unbound_m_transform_CallNonMutatingOverload(in transform _this"),
            "{out}"
        );
    }

    #[test]
    fn switch_case_local_declarations_track_shadowing() {
        let src = r#"
struct Box2 {
    int x;
    int Get() { return x; }
};
struct Selector {
    int val;
    int Pick(int mode) {
        switch (mode) {
            case 0:
                Box2 b;
                b.x = 7;
                return b.Get();
            default:
                return val;
        }
    }
};
"#;
        let out = lower_struct_methods(src);
        assert!(out.contains("Box2 b;"), "{out}");
        assert!(out.contains("return __unbound_m_Box2_Get(b);"), "{out}");
        assert!(out.contains("return _this.val;"), "{out}");
        assert!(out.contains("in Selector _this"), "{out}");
    }
}
