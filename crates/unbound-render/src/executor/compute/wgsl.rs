use super::EmulatedRwBinding;
use super::formats::{storage_read_sample_type, wgpu_storage_format};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;
use unbound_shaders::compute::{CompiledKernel, ResourceKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WgslTokKind<'a> {
    Ident(&'a str),
    Number(&'a str),
    Punct(u8),
}

#[derive(Clone, Copy, Debug)]
struct WgslTok<'a> {
    start: usize,
    end: usize,
    kind: WgslTokKind<'a>,
}

/// Tokenizes WGSL source into identifiers, numeric literals, and ASCII punctuation while skipping
/// whitespace, `//` line comments, and nested `/* ... */` block comments.
fn tokenize_wgsl(src: &str) -> Vec<WgslTok<'_>> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::new();
    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1u32;
            while i + 1 < len && depth > 0 {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                i = len;
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' || !b.is_ascii() {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || !bytes[i].is_ascii())
            {
                i += 1;
            }
            out.push(WgslTok {
                start,
                end: i,
                kind: WgslTokKind::Ident(&src[start..i]),
            });
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push(WgslTok {
                start,
                end: i,
                kind: WgslTokKind::Number(&src[start..i]),
            });
            continue;
        }
        out.push(WgslTok {
            start: i,
            end: i + 1,
            kind: WgslTokKind::Punct(b),
        });
        i += 1;
    }
    out
}

fn parse_wgsl_u32(literal: &str) -> Option<u32> {
    let trimmed = literal.trim_end_matches(['u', 'U', 'i', 'I']);
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u32>().ok()
    }
}

struct RwStorageDecl<'a> {
    var_ident_tok: usize,
    var_ident: &'a str,
    dim_suffix: &'a str,
    access_start: usize,
    access_end: usize,
    semi_end: usize,
}

/// Locates the top-level `@group(0) @binding(target_binding) var <ident>: texture_storage_<dim><fmt, read_write>;`
/// declaration in `tokens`.
fn find_rw_storage_decl<'a>(
    tokens: &[WgslTok<'a>],
    target_binding: u32,
) -> Option<RwStorageDecl<'a>> {
    let mut brace_depth = 0u32;
    let mut paren_depth = 0u32;
    for (idx, tok) in tokens.iter().enumerate() {
        match tok.kind {
            WgslTokKind::Punct(b'{') => brace_depth += 1,
            WgslTokKind::Punct(b'}') => brace_depth = brace_depth.saturating_sub(1),
            WgslTokKind::Punct(b'(') => paren_depth += 1,
            WgslTokKind::Punct(b')') => paren_depth = paren_depth.saturating_sub(1),
            WgslTokKind::Ident("var") if brace_depth == 0 && paren_depth == 0 => {
                // Scan backwards across preceding `@attr(...)` attributes.
                let mut attr_end = idx;
                let mut found_binding: Option<u32> = None;
                let mut found_group: Option<u32> = None;
                while attr_end >= 4 && tokens[attr_end - 1].kind == WgslTokKind::Punct(b')') {
                    let mut depth = 1u32;
                    let mut j = attr_end - 1;
                    while j > 0 && depth > 0 {
                        j -= 1;
                        match tokens[j].kind {
                            WgslTokKind::Punct(b')') => depth += 1,
                            WgslTokKind::Punct(b'(') => depth -= 1,
                            _ => {}
                        }
                    }
                    if depth != 0 || j < 2 {
                        break;
                    }
                    let (WgslTokKind::Punct(b'@'), WgslTokKind::Ident(attr_name)) =
                        (tokens[j - 2].kind, tokens[j - 1].kind)
                    else {
                        break;
                    };
                    if attr_end - j == 3
                        && let WgslTokKind::Number(num) = tokens[j + 1].kind
                        && let Some(val) = parse_wgsl_u32(num)
                    {
                        if attr_name == "binding" {
                            found_binding = Some(val);
                        } else if attr_name == "group" {
                            found_group = Some(val);
                        }
                    }
                    attr_end = j - 2;
                }
                if found_binding != Some(target_binding) || found_group.unwrap_or(0) != 0 {
                    continue;
                }
                // Match: var <ident> : texture_storage_<dim> < <fmt> , read_write > ;
                let WgslTokKind::Ident(var_ident) = tokens.get(idx + 1)?.kind else {
                    continue;
                };
                if tokens.get(idx + 2)?.kind != WgslTokKind::Punct(b':') {
                    continue;
                }
                let WgslTokKind::Ident(tex_type) = tokens.get(idx + 3)?.kind else {
                    continue;
                };
                let dim_suffix = match tex_type {
                    "texture_storage_1d" => "1d",
                    "texture_storage_2d" => "2d",
                    "texture_storage_2d_array" => "2d_array",
                    "texture_storage_3d" => "3d",
                    _ => continue,
                };
                if tokens.get(idx + 4)?.kind != WgslTokKind::Punct(b'<') {
                    continue;
                }
                let WgslTokKind::Ident(_) = tokens.get(idx + 5)?.kind else {
                    continue;
                };
                if tokens.get(idx + 6)?.kind != WgslTokKind::Punct(b',') {
                    continue;
                }
                let access_tok = *tokens.get(idx + 7)?;
                if access_tok.kind != WgslTokKind::Ident("read_write") {
                    continue;
                }
                if tokens.get(idx + 8)?.kind != WgslTokKind::Punct(b'>') {
                    continue;
                }
                let semi_tok = *tokens.get(idx + 9)?;
                if semi_tok.kind != WgslTokKind::Punct(b';') {
                    continue;
                }
                return Some(RwStorageDecl {
                    var_ident_tok: idx + 1,
                    var_ident,
                    dim_suffix,
                    access_start: access_tok.start,
                    access_end: access_tok.end,
                    semi_end: semi_tok.end,
                });
            }
            _ => {}
        }
    }
    None
}

/// Validates storage texture access against `storage_caps` and rewrites any `read_write` storage
/// texture whose format lacks `STORAGE_READ_WRITE` on this device:
/// - If the shader never calls `textureLoad` on the variable, it is downgraded in place to `write`
///   with zero extra bindings or copies.
/// - If the shader calls `textureLoad`, the binding is split into a `write`-only storage binding
///   at its original slot plus a synthetic read-only `texture_*` binding populated by a
///   pre-dispatch snapshot copy of the bound mip.
/// - Returns `Err` cleanly (never panicking in `wgpu`) when a format lacks even `WriteOnly` support
///   or when the variable is referenced in an unsupported pattern (e.g. passed to a helper function).
pub(crate) fn emulate_unsupported_rw_storage_textures(
    kernel: &str,
    compiled: Arc<CompiledKernel>,
    storage_caps: crate::resources::StorageTextureCaps,
) -> Result<(Arc<CompiledKernel>, Vec<EmulatedRwBinding>), String> {
    let mut needs_rw_emulation = false;
    for r in &compiled.resources {
        let ResourceKind::StorageTexture {
            format, write_only, ..
        } = &r.kind
        else {
            continue;
        };
        let wgpu_fmt = wgpu_storage_format(format);
        if !storage_caps.supports_write_only(wgpu_fmt) {
            return Err(format!(
                "compute kernel `{kernel}`: storage texture `{}` ({wgpu_fmt:?}) does not support storage write access on this device",
                r.name,
            ));
        }
        if !*write_only && !storage_caps.supports_read_write(wgpu_fmt) {
            needs_rw_emulation = true;
        }
    }
    if !needs_rw_emulation {
        return Ok((compiled, Vec::new()));
    }

    let tokens = tokenize_wgsl(&compiled.wgsl);
    let mut next_free_binding = compiled
        .blocks
        .iter()
        .map(|b| b.binding)
        .chain(compiled.resources.iter().map(|r| r.binding))
        .max()
        .map_or(0, |m| m.saturating_add(1));

    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut emulated: Vec<EmulatedRwBinding> = Vec::new();
    let mut downgraded_indices: Vec<usize> = Vec::new();

    for (resource_index, r) in compiled.resources.iter().enumerate() {
        let ResourceKind::StorageTexture {
            dim,
            format,
            write_only,
        } = &r.kind
        else {
            continue;
        };
        if *write_only {
            continue;
        }
        let wgpu_fmt = wgpu_storage_format(format);
        if storage_caps.supports_read_write(wgpu_fmt) {
            continue;
        }
        let Some(decl) = find_rw_storage_decl(&tokens, r.binding) else {
            return Err(format!(
                "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}) at binding {}: declaration not found in WGSL",
                r.name, r.binding,
            ));
        };

        // Scan every non-declaration reference to `decl.var_ident` in the shader.
        let mut load_sites: Vec<(usize, usize, usize, bool)> = Vec::new();
        for (k, tok) in tokens.iter().enumerate() {
            if k == decl.var_ident_tok {
                continue;
            }
            let WgslTokKind::Ident(name) = tok.kind else {
                continue;
            };
            if name != decl.var_ident {
                continue;
            }
            // Ignore struct member accesses like `foo._DstDepth`.
            if k > 0 && tokens[k - 1].kind == WgslTokKind::Punct(b'.') {
                continue;
            }
            let callee = if k >= 2
                && tokens[k - 1].kind == WgslTokKind::Punct(b'(')
                && let WgslTokKind::Ident(c) = tokens[k - 2].kind
            {
                c
            } else {
                return Err(format!(
                    "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): WGSL variable `{}` is referenced outside supported texture built-ins",
                    r.name, decl.var_ident,
                ));
            };
            match callee {
                "textureStore" | "textureDimensions" | "textureNumLayers" => {
                    let next_ok = matches!(
                        tokens.get(k + 1).map(|t| t.kind),
                        Some(WgslTokKind::Punct(b',' | b')'))
                    );
                    if !next_ok {
                        return Err(format!(
                            "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): unexpected `{callee}` call syntax",
                            r.name,
                        ));
                    }
                }
                "textureLoad" => {
                    if tokens.get(k + 1).map(|t| t.kind) != Some(WgslTokKind::Punct(b',')) {
                        return Err(format!(
                            "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): unexpected `textureLoad` call syntax",
                            r.name,
                        ));
                    }
                    let mut depth = 1u32;
                    let mut close_idx = k;
                    while close_idx + 1 < tokens.len() && depth > 0 {
                        close_idx += 1;
                        match tokens[close_idx].kind {
                            WgslTokKind::Punct(b'(') => depth += 1,
                            WgslTokKind::Punct(b')') => depth -= 1,
                            _ => {}
                        }
                    }
                    if depth != 0 {
                        return Err(format!(
                            "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): unbalanced `textureLoad` call",
                            r.name,
                        ));
                    }
                    let trailing_comma = tokens[close_idx - 1].kind == WgslTokKind::Punct(b',');
                    load_sites.push((tok.start, tok.end, tokens[close_idx].start, trailing_comma));
                }
                _ => {
                    return Err(format!(
                        "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): WGSL variable `{}` is passed to unsupported function `{callee}`",
                        r.name, decl.var_ident,
                    ));
                }
            }
        }

        // Always downgrade the storage declaration access from `read_write` to `write`.
        edits.push((decl.access_start, decl.access_end, "write".to_string()));
        downgraded_indices.push(resource_index);

        if !load_sites.is_empty() {
            let Some((_, wgsl_scalar)) = storage_read_sample_type(wgpu_fmt) else {
                return Err(format!(
                    "compute kernel `{kernel}`: cannot emulate unsupported read_write storage texture `{}` ({wgpu_fmt:?}): format has no sampled read type",
                    r.name,
                ));
            };
            let read_binding = next_free_binding;
            next_free_binding = next_free_binding.saturating_add(1);
            let mut read_ident = format!("unbound_rw_read_{read_binding}");
            let mut disambig = 0u32;
            while compiled.wgsl.contains(&read_ident) {
                disambig += 1;
                read_ident = format!("unbound_rw_read_{read_binding}_{disambig}");
            }
            let read_decl = format!(
                "\n@group(0) @binding({read_binding})\nvar {read_ident}: texture_{}<{wgsl_scalar}>;",
                decl.dim_suffix,
            );
            edits.push((decl.semi_end, decl.semi_end, read_decl));
            for (id_start, id_end, close_pos, trailing_comma) in load_sites {
                edits.push((id_start, id_end, read_ident.clone()));
                edits.push((
                    close_pos,
                    close_pos,
                    if trailing_comma { " 0" } else { ", 0" }.to_string(),
                ));
            }
            emulated.push(EmulatedRwBinding {
                resource_index,
                write_binding: r.binding,
                read_binding,
                dim: *dim,
                format: wgpu_fmt,
            });
        }
    }

    // Apply all disjoint text edits from highest offset to lowest so earlier indices stay valid.
    edits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut prev_start = usize::MAX;
    let mut cloned = (*compiled).clone();
    for (start, end, replacement) in edits {
        if end > prev_start {
            return Err(format!(
                "compute kernel `{kernel}`: overlapping WGSL rewrite while emulating read_write storage texture"
            ));
        }
        cloned.wgsl.replace_range(start..end, &replacement);
        prev_start = start;
    }
    for idx in downgraded_indices {
        if let ResourceKind::StorageTexture { write_only, .. } = &mut cloned.resources[idx].kind {
            *write_only = true;
        }
    }
    Ok((Arc::new(cloned), emulated))
}

/// Maps every top-level `@group(0) @binding(b) var <ident>: ...;` declaration to `(ident, tok_idx)`.
fn find_top_level_binding_vars<'a>(tokens: &[WgslTok<'a>]) -> FxHashMap<u32, (&'a str, usize)> {
    let mut out = FxHashMap::default();
    let mut brace_depth = 0u32;
    let mut paren_depth = 0u32;
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i].kind {
            WgslTokKind::Punct(b'{') => {
                brace_depth += 1;
                i += 1;
                continue;
            }
            WgslTokKind::Punct(b'}') => {
                brace_depth = brace_depth.saturating_sub(1);
                i += 1;
                continue;
            }
            WgslTokKind::Punct(b'(') => {
                paren_depth += 1;
                i += 1;
                continue;
            }
            WgslTokKind::Punct(b')') => {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
                continue;
            }
            _ => {}
        }
        if brace_depth != 0 || paren_depth != 0 || tokens[i].kind != WgslTokKind::Punct(b'@') {
            i += 1;
            continue;
        }
        let mut group: Option<u32> = None;
        let mut binding: Option<u32> = None;
        let mut j = i;
        while j < tokens.len() && tokens[j].kind == WgslTokKind::Punct(b'@') {
            j += 1;
            let Some(WgslTokKind::Ident(attr)) = tokens.get(j).map(|t| t.kind) else {
                break;
            };
            j += 1;
            if tokens.get(j).map(|t| t.kind) == Some(WgslTokKind::Punct(b'(')) {
                let mut depth = 1u32;
                let arg_start = j + 1;
                j += 1;
                while j < tokens.len() && depth > 0 {
                    match tokens[j].kind {
                        WgslTokKind::Punct(b'(') => depth += 1,
                        WgslTokKind::Punct(b')') => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                if depth == 0 && j - 1 == arg_start + 1 {
                    if let WgslTokKind::Number(num) = tokens[arg_start].kind {
                        let parsed = parse_wgsl_u32(num);
                        if attr == "group" {
                            group = parsed;
                        } else if attr == "binding" {
                            binding = parsed;
                        }
                    }
                }
            }
        }
        if group == Some(0)
            && let Some(b) = binding
            && tokens.get(j).map(|t| t.kind) == Some(WgslTokKind::Ident("var"))
        {
            let mut k = j + 1;
            if tokens.get(k).map(|t| t.kind) == Some(WgslTokKind::Punct(b'<')) {
                let mut depth = 1u32;
                k += 1;
                while k < tokens.len() && depth > 0 {
                    match tokens[k].kind {
                        WgslTokKind::Punct(b'<') => depth += 1,
                        WgslTokKind::Punct(b'>') => depth -= 1,
                        _ => {}
                    }
                    k += 1;
                }
            }
            if let Some(WgslTokKind::Ident(ident)) = tokens.get(k).map(|t| t.kind)
                && tokens.get(k + 1).map(|t| t.kind) == Some(WgslTokKind::Punct(b':'))
            {
                out.insert(b, (ident, k));
                i = k + 2;
                continue;
            }
        }
        i = j.max(i + 1);
    }
    out
}

/// Splits the top-level comma-separated argument token slices of a call starting at `lparen_idx`.
fn call_arg_ranges(tokens: &[WgslTok<'_>], lparen_idx: usize) -> Option<Vec<(usize, usize)>> {
    if tokens.get(lparen_idx).map(|t| t.kind) != Some(WgslTokKind::Punct(b'(')) {
        return None;
    }
    let mut args = Vec::new();
    let mut depth = 1u32;
    let mut bracket = 0u32;
    let mut start = lparen_idx + 1;
    let mut i = lparen_idx + 1;
    while i < tokens.len() && depth > 0 {
        match tokens[i].kind {
            WgslTokKind::Punct(b'(') => depth += 1,
            WgslTokKind::Punct(b')') => {
                depth -= 1;
                if depth == 0 {
                    if i > start {
                        args.push((start, i));
                    }
                    return Some(args);
                }
            }
            WgslTokKind::Punct(b'[') => bracket += 1,
            WgslTokKind::Punct(b']') => bracket = bracket.saturating_sub(1),
            WgslTokKind::Punct(b',') if depth == 1 && bracket == 0 => {
                args.push((start, i));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Determines which float `ResourceKind::Texture` bindings do not require filtering
/// (`Float { filterable: false }`) and which non-comparison `ResourceKind::Sampler` bindings can
/// safely use `SamplerBindingType::NonFiltering` without changing results.
///
/// Specifically:
/// - Float textures read only via `textureLoad` / `textureDimensions` / `textureNumLevels` /
///   `textureNumLayers` / `textureNumSamples` never filter and accept non-filterable float formats
///   (e.g. `R32Float` on devices without `FLOAT32_FILTERABLE`).
/// - Float textures read only via `textureGather` (which ignores sampler filter mode on all GPUs)
///   with samplers used solely in `textureGather` (or explicit inline point samplers) bind with
///   `Float { filterable: false }` and `SamplerBindingType::NonFiltering`.
/// - Float textures sampled only via explicit inline point samplers (`filter == 0`, no texture
///   override) likewise bind with `Float { filterable: false }` and `NonFiltering`.
pub(super) fn analyze_non_filtering_bindings(compiled: &CompiledKernel) -> (Vec<bool>, Vec<bool>) {
    let n = compiled.resources.len();
    let mut filterable_textures = vec![false; n];
    let mut non_filtering_samplers = vec![false; n];

    let mut has_float_tex = false;
    for (i, r) in compiled.resources.iter().enumerate() {
        match &r.kind {
            ResourceKind::Texture {
                sample,
                multisampled,
                ..
            } if !matches!(sample.as_str(), "sint" | "uint" | "depth") && !*multisampled => {
                filterable_textures[i] = true;
                has_float_tex = true;
            }
            ResourceKind::Sampler {
                comparison: false,
                unfiltered: true,
                ..
            } => {
                non_filtering_samplers[i] = true;
            }
            _ => {}
        }
    }
    if !has_float_tex {
        return (filterable_textures, non_filtering_samplers);
    }

    let tokens = tokenize_wgsl(&compiled.wgsl);
    let binding_vars = find_top_level_binding_vars(&tokens);

    let mut float_tex_by_ident: FxHashMap<&str, usize> = FxHashMap::default();
    let mut sampler_by_ident: FxHashMap<&str, usize> = FxHashMap::default();
    let mut decl_toks: FxHashSet<usize> = FxHashSet::default();
    let mut tex_requires_filtering = vec![false; n];
    let mut tex_paired_samplers: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut sampler_can_be_non_filtering = vec![false; n];
    let mut sampler_is_inline_point = vec![false; n];

    for (i, r) in compiled.resources.iter().enumerate() {
        match &r.kind {
            ResourceKind::Texture {
                sample,
                multisampled,
                ..
            } if !matches!(sample.as_str(), "sint" | "uint" | "depth") && !*multisampled => {
                if let Some(&(ident, tok_idx)) = binding_vars.get(&r.binding) {
                    float_tex_by_ident.insert(ident, i);
                    decl_toks.insert(tok_idx);
                } else {
                    tex_requires_filtering[i] = true;
                }
            }
            ResourceKind::Sampler {
                texture,
                comparison: false,
                unfiltered,
            } => {
                // `unbound-shaders` populates `texture = Some(...)` whenever a sampler name
                // starts with `sampler_` / `sampler` (including Unity's inline samplers such as
                // `sampler_PointClamp`). Treat it as an inline point sampler only when no texture
                // resource in this kernel matches that name so a bound texture's runtime sampler
                // state can never be overridden.
                let has_matching_texture = texture.as_deref().is_some_and(|t| {
                    compiled.resources.iter().any(|res| {
                        matches!(res.kind, ResourceKind::Texture { .. })
                            && (res.name == t || res.name.strip_prefix('_') == Some(t))
                    })
                });
                let inline_point = !has_matching_texture
                    && matches!(
                        unbound_shaders::InlineSampler::parse(&r.name),
                        Ok(Some(state)) if state.filter == 0
                    );
                sampler_is_inline_point[i] = inline_point;
                if *unfiltered || inline_point {
                    sampler_can_be_non_filtering[i] = true;
                }
                if let Some(&(ident, tok_idx)) = binding_vars.get(&r.binding) {
                    sampler_by_ident.insert(ident, i);
                    decl_toks.insert(tok_idx);
                    sampler_can_be_non_filtering[i] = true;
                }
            }
            _ => {}
        }
    }

    let single_ident = |range: (usize, usize)| -> Option<(&str, usize)> {
        if range.1 == range.0 + 1
            && let WgslTokKind::Ident(id) = tokens[range.0].kind
        {
            Some((id, range.0))
        } else {
            None
        }
    };

    let mut accounted_tokens: FxHashSet<usize> = FxHashSet::default();
    for i in 0..tokens.len() {
        let WgslTokKind::Ident(callee) = tokens[i].kind else {
            continue;
        };
        if i > 0 && tokens[i - 1].kind == WgslTokKind::Punct(b'.') {
            continue;
        }
        if tokens.get(i + 1).map(|t| t.kind) != Some(WgslTokKind::Punct(b'(')) {
            continue;
        }
        match callee {
            "textureLoad" | "textureDimensions" | "textureNumLevels" | "textureNumLayers"
            | "textureNumSamples" => {
                if let Some(args) = call_arg_ranges(&tokens, i + 1)
                    && let Some(&first) = args.first()
                    && let Some((tex_id, tok_idx)) = single_ident(first)
                    && float_tex_by_ident.contains_key(tex_id)
                {
                    accounted_tokens.insert(tok_idx);
                }
            }
            "textureGather" => {
                if let Some(args) = call_arg_ranges(&tokens, i + 1) {
                    if args.len() >= 4
                        && let Some((tex_id, tex_tok)) = single_ident(args[1])
                        && let Some(&tex_idx) = float_tex_by_ident.get(tex_id)
                        && let Some((samp_id, samp_tok)) = single_ident(args[2])
                        && let Some(&samp_idx) = sampler_by_ident.get(samp_id)
                    {
                        accounted_tokens.insert(tex_tok);
                        accounted_tokens.insert(samp_tok);
                        if !tex_paired_samplers[tex_idx].contains(&samp_idx) {
                            tex_paired_samplers[tex_idx].push(samp_idx);
                        }
                    } else if args.len() >= 3
                        && single_ident(args[0]).is_some()
                        && let Some((samp_id, samp_tok)) = single_ident(args[1])
                        && sampler_by_ident.contains_key(samp_id)
                    {
                        // Depth `textureGather(depth_tex, samp, coords, ...)` also never filters.
                        accounted_tokens.insert(samp_tok);
                    }
                }
            }
            "textureSample"
            | "textureSampleLevel"
            | "textureSampleGrad"
            | "textureSampleBias"
            | "textureSampleBaseClampToEdge" => {
                if let Some(args) = call_arg_ranges(&tokens, i + 1)
                    && args.len() >= 2
                    && let Some((tex_id, tex_tok)) = single_ident(args[0])
                    && let Some(&tex_idx) = float_tex_by_ident.get(tex_id)
                    && let Some((samp_id, samp_tok)) = single_ident(args[1])
                    && let Some(&samp_idx) = sampler_by_ident.get(samp_id)
                    && sampler_is_inline_point[samp_idx]
                {
                    accounted_tokens.insert(tex_tok);
                    accounted_tokens.insert(samp_tok);
                    if !tex_paired_samplers[tex_idx].contains(&samp_idx) {
                        tex_paired_samplers[tex_idx].push(samp_idx);
                    }
                }
            }
            _ => {}
        }
    }

    for (i, tok) in tokens.iter().enumerate() {
        let WgslTokKind::Ident(ident) = tok.kind else {
            continue;
        };
        if decl_toks.contains(&i) || accounted_tokens.contains(&i) {
            continue;
        }
        if i > 0 && tokens[i - 1].kind == WgslTokKind::Punct(b'.') {
            continue;
        }
        if let Some(&tex_idx) = float_tex_by_ident.get(ident) {
            tex_requires_filtering[tex_idx] = true;
        }
        if let Some(&samp_idx) = sampler_by_ident.get(ident)
            && !non_filtering_samplers[samp_idx]
            && !sampler_is_inline_point[samp_idx]
        {
            sampler_can_be_non_filtering[samp_idx] = false;
        }
    }

    for i in 0..n {
        if !filterable_textures[i] {
            continue;
        }
        if !tex_requires_filtering[i]
            && tex_paired_samplers[i]
                .iter()
                .all(|&s| sampler_can_be_non_filtering[s])
        {
            filterable_textures[i] = false;
            for &s in &tex_paired_samplers[i] {
                non_filtering_samplers[s] = true;
            }
        }
    }

    (filterable_textures, non_filtering_samplers)
}
