use super::aot::*;
use crate::build_android_gradle::{
    extract_xml_attr, extract_xml_elements, opening_tag_slice, strip_xml_comments, xml_escape,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

// =============================================================================
// Scene Packing, Script Compilation, and Build Callbacks
// =============================================================================

/// Parsed `<assembly>` rule from one or more Unity `link.xml` files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnityLinkAssemblyRule {
    pub preserve_all: bool,
    /// `type_fullname` -> preserve mode (`"all"`, `"fields"`, `"methods"`, `"nothing"`).
    pub types: BTreeMap<String, String>,
}

/// Aggregated Unity `link.xml` preservation rules scanned from `Assets/` and `Packages/`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnityLinkRules {
    /// Keyed by lowercase simple assembly name (version/culture/token stripped).
    pub assemblies: BTreeMap<String, UnityLinkAssemblyRule>,
    pub source_files: Vec<PathBuf>,
}

pub(super) fn normalize_link_assembly_name(raw: &str) -> String {
    let simple = raw.split(',').next().unwrap_or(raw).trim();
    simple
        .strip_suffix(".dll")
        .or_else(|| simple.strip_suffix(".DLL"))
        .unwrap_or(simple)
        .trim()
        .to_string()
}

pub(super) fn normalize_link_preserve_mode(raw: Option<&str>) -> &'static str {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("nothing") => "nothing",
        Some("fields") => "fields",
        Some("methods") => "methods",
        _ => "all",
    }
}

pub(super) fn merge_preserve_mode(existing: Option<&str>, incoming: &str) -> String {
    match (existing, incoming) {
        (Some("all"), _) | (_, "all") => "all".to_string(),
        (Some("fields"), "methods") | (Some("methods"), "fields") => "all".to_string(),
        (Some("nothing"), other) => other.to_string(),
        (Some(cur), "nothing") => cur.to_string(),
        (Some(cur), _) => cur.to_string(),
        (None, inc) => inc.to_string(),
    }
}

/// Parses one Unity `link.xml` document into `out`.
pub fn parse_unity_link_xml_into(xml: &str, out: &mut UnityLinkRules) {
    let clean = strip_xml_comments(xml);
    for asm_el in extract_xml_elements(&clean, "assembly") {
        let header = opening_tag_slice(&asm_el);
        let Some(raw_name) = extract_xml_attr(header, "fullname") else {
            continue;
        };
        let simple_name = normalize_link_assembly_name(&raw_name);
        if simple_name.is_empty() {
            continue;
        }
        let key = simple_name.to_ascii_lowercase();
        let asm_preserve_attr = extract_xml_attr(header, "preserve");
        let type_els = extract_xml_elements(&asm_el, "type");
        let ns_els = extract_xml_elements(&asm_el, "namespace");

        let rule = out.assemblies.entry(key).or_default();
        if let Some(ref p) = asm_preserve_attr {
            let mode = normalize_link_preserve_mode(Some(p));
            if mode == "all" {
                rule.preserve_all = true;
            }
        } else if type_els.is_empty() && ns_els.is_empty() {
            // Self-closing `<assembly fullname="Foo" />` without children preserves the assembly.
            rule.preserve_all = true;
        }

        for type_el in type_els {
            let th = opening_tag_slice(&type_el);
            let Some(ty_name) = extract_xml_attr(th, "fullname")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let mode = normalize_link_preserve_mode(extract_xml_attr(th, "preserve").as_deref());
            let merged = merge_preserve_mode(rule.types.get(&ty_name).map(String::as_str), mode);
            rule.types.insert(ty_name, merged);
        }

        for ns_el in ns_els {
            let nh = opening_tag_slice(&ns_el);
            let Some(ns_name) = extract_xml_attr(nh, "fullname")
                .map(|s| s.trim().trim_end_matches('.').to_string())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let mode = normalize_link_preserve_mode(extract_xml_attr(nh, "preserve").as_deref());
            if mode == "nothing" {
                continue;
            }
            let wildcard = format!("{ns_name}.*");
            let merged = merge_preserve_mode(rule.types.get(&wildcard).map(String::as_str), mode);
            rule.types.insert(wildcard, merged);
        }
    }
}

/// Returns true if a Unity `link.xml` `<type fullname="...">` pattern should be expanded to
/// exact defined type names before NativeAOT trimming. Excludes whole-assembly `*` and leading
/// nested wildcards (`*/Foo*`, `*+Foo*`) which trigger unbounded generic expansion in ILC.
pub(super) fn is_expandable_link_xml_wildcard(pat: &str) -> bool {
    pat != "*" && pat.contains('*') && !pat.starts_with("*/") && !pat.starts_with("*+")
}

/// Scans `Assets/` and resolved UPM packages for Unity `link.xml` files (excluding `Editor/`,
/// `Tests/`, and hidden directories).
pub fn scan_unity_link_xml(
    project_root: &Path,
    packages: &[unbound_project::packages::Package],
) -> Result<UnityLinkRules> {
    let mut rules = UnityLinkRules::default();
    let mut candidates: Vec<PathBuf> = Vec::new();

    let mut scan_root = |root: &Path| {
        if !root.is_dir() {
            return;
        }
        for entry in WalkDir::new(root)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                let name = e.file_name().to_string_lossy();
                if e.file_type().is_dir()
                    && (name.starts_with('.')
                        || name.ends_with('~')
                        || name.eq_ignore_ascii_case("Editor")
                        || name.eq_ignore_ascii_case("Tests")
                        || name.eq_ignore_ascii_case("Test"))
                {
                    return false;
                }
                true
            })
            .filter_map(|e| e.ok())
        {
            if entry.file_type().is_file()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case("link.xml"))
            {
                candidates.push(entry.into_path());
            }
        }
    };

    scan_root(&project_root.join("Assets"));
    let mut visited_roots: BTreeSet<PathBuf> = BTreeSet::new();
    for pkg in packages {
        if visited_roots.insert(pkg.root.clone()) {
            scan_root(&pkg.root);
        }
    }
    let packages_dir = project_root.join("Packages");
    if packages_dir.is_dir() {
        for entry in fs::read_dir(&packages_dir).into_iter().flatten().flatten() {
            let p = entry.path();
            if p.is_dir() && visited_roots.insert(p.clone()) {
                scan_root(&p);
            }
        }
    }

    candidates.sort();
    candidates.dedup();
    for path in candidates {
        if let Ok(xml) = fs::read_to_string(&path) {
            parse_unity_link_xml_into(&xml, &mut rules);
            rules.source_files.push(path);
        }
    }
    Ok(rules)
}

/// Converts aggregated Unity `link.xml` rules into a .NET NativeAOT `<TrimmerRootDescriptor>`
/// XML document, filtering to assemblies present in `available_assemblies` (lowercase -> canonical
/// simple assembly name) so platform-excluded or legacy BCL assemblies never break ILC.
pub fn generate_nativeaot_trim_descriptor(
    rules: &UnityLinkRules,
    available_assemblies: &BTreeMap<String, String>,
) -> Option<String> {
    let mut xml = String::from("<linker>\n");
    let mut emitted_assemblies = 0usize;

    for (lower_asm, rule) in &rules.assemblies {
        let Some(canonical_asm) = available_assemblies.get(lower_asm) else {
            continue;
        };
        if !rule.preserve_all && rule.types.is_empty() {
            continue;
        }
        xml.push_str(&format!(
            "  <assembly fullname=\"{}\">\n",
            xml_escape(canonical_asm)
        ));
        if rule.preserve_all {
            xml.push_str("    <type fullname=\"*\" preserve=\"all\" />\n");
        } else {
            for (ty, mode) in &rule.types {
                // Unity link.xml uses `/` for nested types (e.g. `Outer/Inner`), whereas .NET
                // ILLink/NativeAOT trimmer descriptors use `+` (`Outer+Inner`). Skip leading
                // wildcard nested patterns (`*/Foo*` -> `*+Foo*`) which trigger unbounded generic
                // expansion in NativeAOT ILC.
                let il_ty = ty.replace('/', "+");
                if il_ty.starts_with("*+") {
                    continue;
                }
                xml.push_str(&format!(
                    "    <type fullname=\"{}\" preserve=\"{}\" />\n",
                    xml_escape(&il_ty),
                    xml_escape(mode)
                ));
            }
        }
        xml.push_str("  </assembly>\n");
        emitted_assemblies += 1;
    }

    if emitted_assemblies == 0 {
        None
    } else {
        xml.push_str("</linker>\n");
        Some(xml)
    }
}

pub(super) fn extract_preserve_derived_attribute_names(source: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if !trimmed.contains("PreserveAttribute") || !trimmed.contains("class ") {
            continue;
        }
        let Some(after_class) = trimmed.split("class ").nth(1) else {
            continue;
        };
        let Some((cls_part, base_part)) = after_class.split_once(':') else {
            continue;
        };
        if !base_part
            .split([',', '{', ' ', '\t'])
            .any(|tok| tok == "PreserveAttribute" || tok.ends_with(".PreserveAttribute"))
        {
            continue;
        }
        let cls_name = cls_part.split(['<', ' ', '\t']).next().unwrap_or("").trim();
        if cls_name.is_empty() {
            continue;
        }
        names.push(cls_name.to_string());
        if let Some(short) = cls_name.strip_suffix("Attribute")
            && !short.is_empty()
        {
            names.push(short.to_string());
        }
    }
    names
}

/// Replaces C# comments (`//...`, `/*...*/`), string literals (`"..."`, `@"..."`, `@$"..."`,
/// `$@"..."`), and char literals (`'...'`) with spaces while preserving line breaks so
/// brace-depth tracking and keyword scanning are not fooled by unbalanced braces or `"class "`
/// inside comments or literals.
pub(super) fn strip_csharp_comments_and_literals(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("//") {
            out.push_str("  ");
            rest = after;
            if let Some(nl) = rest.find('\n') {
                for _ in rest[..nl].chars() {
                    out.push(' ');
                }
                out.push('\n');
                rest = &rest[nl + 1..];
            } else {
                for _ in rest.chars() {
                    out.push(' ');
                }
                rest = "";
            }
        } else if let Some(after) = rest.strip_prefix("/*") {
            out.push_str("  ");
            rest = after;
            let (body, tail) = match rest.find("*/") {
                Some(end) => (&rest[..end], &rest[end + 2..]),
                None => (rest, ""),
            };
            for c in body.chars() {
                out.push(if c == '\n' { '\n' } else { ' ' });
            }
            if !tail.is_empty() || rest.ends_with("*/") {
                out.push_str("  ");
            }
            rest = tail;
        } else if let Some((prefix_len, after)) = rest
            .strip_prefix("@$\"")
            .or_else(|| rest.strip_prefix("$@\""))
            .map(|a| (3, a))
            .or_else(|| rest.strip_prefix("@\"").map(|a| (2, a)))
        {
            for _ in 0..prefix_len {
                out.push(' ');
            }
            rest = after;
            while let Some(c) = rest.chars().next() {
                rest = &rest[c.len_utf8()..];
                if c == '"' {
                    out.push(' ');
                    if let Some(after_esc) = rest.strip_prefix('"') {
                        out.push(' ');
                        rest = after_esc;
                        continue;
                    }
                    break;
                }
                out.push(if c == '\n' { '\n' } else { ' ' });
            }
        } else if let Some(after) = rest.strip_prefix('"') {
            out.push(' ');
            rest = after;
            while let Some(c) = rest.chars().next() {
                rest = &rest[c.len_utf8()..];
                if c == '\\' {
                    out.push(' ');
                    if let Some(esc) = rest.chars().next() {
                        rest = &rest[esc.len_utf8()..];
                        out.push(if esc == '\n' { '\n' } else { ' ' });
                    }
                    continue;
                }
                if c == '"' {
                    out.push(' ');
                    break;
                }
                if c == '\n' {
                    out.push('\n');
                    break;
                }
                out.push(' ');
            }
        } else if let Some(after) = rest.strip_prefix('\'') {
            out.push(' ');
            rest = after;
            while let Some(c) = rest.chars().next() {
                rest = &rest[c.len_utf8()..];
                if c == '\\' {
                    out.push(' ');
                    if let Some(esc) = rest.chars().next() {
                        rest = &rest[esc.len_utf8()..];
                        out.push(if esc == '\n' { '\n' } else { ' ' });
                    }
                    continue;
                }
                if c == '\'' {
                    out.push(' ');
                    break;
                }
                if c == '\n' {
                    out.push('\n');
                    break;
                }
                out.push(' ');
            }
        } else if let Some(c) = rest.chars().next() {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

pub(super) fn strip_attribute_brackets(prefix: &str) -> String {
    let mut out = String::with_capacity(prefix.len());
    let mut depth: usize = 0;
    for ch in prefix.chars() {
        match ch {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Extracts `(full_name, simple_name, is_instantiable, bases)` for every `class` declared in a
/// C# source file (both primary file-stem classes and secondary or nested helper classes in
/// multi-type files, such as pooled `MonoBehaviour` components declared alongside their pooler).
pub(super) fn extract_all_class_bases(
    source: &str,
    namespace: &str,
) -> Vec<(String, String, bool, Vec<String>)> {
    let cleaned = strip_csharp_comments_and_literals(source);
    let mut out = Vec::new();
    let mut brace_depth: usize = 0;
    let mut type_stack: Vec<(String, usize)> = Vec::new();
    let mut pending_push_type: Option<String> = None;

    for line in cleaned.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty()
            && let Some((prefix, after)) = trimmed.split_once("class ")
            && prefix
                .as_bytes()
                .last()
                .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_' && *b != b'@')
        {
            let prefix_no_attrs = strip_attribute_brackets(prefix);
            if !prefix_no_attrs.contains("where ")
                && !prefix_no_attrs.contains(['=', '(', ';', '?', ':'])
            {
                let header = after.trim_start();
                let raw_ident = header
                    .split(['<', ':', '{', ';', ' ', '\t', '('])
                    .next()
                    .unwrap_or("")
                    .trim();
                if !raw_ident.is_empty()
                    && raw_ident
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    let rest = &header[raw_ident.len()..];
                    let is_generic = rest.trim_start().starts_with('<');
                    let is_abstract = prefix_no_attrs
                        .split_whitespace()
                        .any(|tok| tok == "abstract" || tok == "static");
                    let is_instantiable = !is_generic && !is_abstract;
                    let qual_type = if let Some((parent, _)) = type_stack.last() {
                        format!("{parent}/{raw_ident}")
                    } else if namespace.is_empty() {
                        raw_ident.to_string()
                    } else {
                        format!("{namespace}.{raw_ident}")
                    };
                    if let Some((_, base_part)) = rest.split_once(':') {
                        let base_list = base_part.split(['{', ';']).next().unwrap_or(base_part);
                        let base_list = base_list.split(" where ").next().unwrap_or(base_list);
                        let mut bases = Vec::new();
                        for raw in base_list.split(',') {
                            let tok = raw.split('<').next().unwrap_or(raw).trim();
                            let simple = tok.rsplit('.').next().unwrap_or(tok).trim();
                            if !simple.is_empty()
                                && simple
                                    .bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                            {
                                bases.push(simple.to_string());
                            }
                        }
                        if !bases.is_empty() {
                            out.push((
                                qual_type.clone(),
                                raw_ident.to_string(),
                                is_instantiable,
                                bases,
                            ));
                        }
                    }
                    if !trimmed.ends_with(';') {
                        pending_push_type = Some(qual_type);
                    }
                }
            }
        }

        for ch in line.chars() {
            if ch == '{' {
                brace_depth += 1;
                if let Some(ty) = pending_push_type.take() {
                    type_stack.push((ty, brace_depth));
                }
            } else if ch == '}' {
                while type_stack.last().is_some_and(|(_, d)| *d == brace_depth) {
                    type_stack.pop();
                }
                brace_depth = brace_depth.saturating_sub(1);
            }
        }
    }
    out
}

pub(super) fn extract_first_namespace(source: &str) -> Option<String> {
    for line in source.lines() {
        let code = line.split("//").next().unwrap_or(line).trim();
        let Some(rest) = code.strip_prefix("namespace ") else {
            continue;
        };
        let ns = rest
            .split(['{', ';', ' ', '\t'])
            .next()
            .unwrap_or("")
            .trim();
        if !ns.is_empty()
            && ns
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
        {
            return Some(ns.to_string());
        }
    }
    None
}

/// Extracts all non-static `[Serializable]` / `[System.Serializable]` class/struct full names
/// declared in a C# source file (including generic arity suffixes like ``Foo`2``, abstract bases,
/// nested types such as `Outer+Inner`, and helper data types declared alongside a primary
/// `MonoBehaviour`/`ScriptableObject`).
pub(super) fn extract_serializable_type_names(source: &str, namespace: &str) -> Vec<String> {
    extract_declared_type_names(source, namespace, true)
}

/// Shared C# type declaration scanner used for `[Serializable]` types and JSON/DataContract
/// DTO files. When `require_serializable_attr` is `true`, only types annotated with
/// `[Serializable]` / `[System.Serializable]` are returned; when `false`, every non-static
/// `class` / `struct` declared in the file (including multi-DTO siblings and nested types) is
/// returned.
pub(super) fn extract_declared_type_names(
    source: &str,
    namespace: &str,
    require_serializable_attr: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut pending_serializable = false;
    let mut brace_depth: usize = 0;
    // Stack of `(enclosing_type_name, depth_at_which_body_closes)` for nested type qualification.
    let mut type_stack: Vec<(String, usize)> = Vec::new();
    let mut pending_push_type: Option<String> = None;

    for line in source.lines() {
        let code = line.split("//").next().unwrap_or(line);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }
        if require_serializable_attr
            && trimmed.starts_with('[')
            && (trimmed.contains("[Serializable")
                || trimmed.contains("[System.Serializable")
                || trimmed.contains("Serializable]")
                || trimmed
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
                    .any(|tok| {
                        matches!(
                            tok,
                            "Serializable"
                                | "SerializableAttribute"
                                | "System.Serializable"
                                | "System.SerializableAttribute"
                        )
                    }))
        {
            pending_serializable = true;
        }

        let kw = if trimmed.contains("class ") {
            Some("class ")
        } else if trimmed.contains("struct ") {
            Some("struct ")
        } else {
            None
        };

        if let Some(kw) = kw
            && let Some((prefix, after)) = trimmed.split_once(kw)
            && (prefix.is_empty() || prefix.ends_with(|c: char| c.is_whitespace() || c == ']'))
            && !prefix.contains('"')
            && !prefix.contains("where ")
        {
            let is_static = prefix.split_whitespace().any(|tok| tok == "static");
            let header = after.trim_start();
            let raw_ident = header
                .split(['<', ':', '{', ';', ' ', '\t'])
                .next()
                .unwrap_or("")
                .trim();
            let generic_arity = if let Some(rest) = header.strip_prefix(raw_ident) {
                let rest_trimmed = rest.trim_start();
                if let Some(after_lt) = rest_trimmed.strip_prefix('<') {
                    after_lt.find('>').map(|end| {
                        let params = &after_lt[..end];
                        params.split(',').filter(|p| !p.trim().is_empty()).count()
                    })
                } else {
                    None
                }
            } else {
                None
            };
            let il_name = match generic_arity {
                Some(arity) if arity > 0 => format!("{raw_ident}`{arity}"),
                _ => raw_ident.to_string(),
            };
            if !raw_ident.is_empty()
                && raw_ident
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                let qual_type = if let Some((parent, _)) = type_stack.last() {
                    format!("{parent}+{il_name}")
                } else if namespace.is_empty() {
                    il_name
                } else {
                    format!("{namespace}.{il_name}")
                };
                if (!require_serializable_attr || pending_serializable) && !is_static {
                    out.push(qual_type.clone());
                }
                pending_serializable = false;
                if !trimmed.ends_with(';') {
                    pending_push_type = Some(qual_type);
                }
            } else {
                pending_serializable = false;
            }
        } else if pending_serializable
            && !trimmed.starts_with('[')
            && !trimmed.contains("[Serializable")
        {
            pending_serializable = false;
        }

        for ch in code.chars() {
            if ch == '{' {
                brace_depth += 1;
                if let Some(ty) = pending_push_type.take() {
                    type_stack.push((ty, brace_depth));
                }
            } else if ch == '}' {
                while type_stack.last().is_some_and(|(_, d)| *d == brace_depth) {
                    type_stack.pop();
                }
                brace_depth = brace_depth.saturating_sub(1);
            }
        }
    }
    out
}

/// Classifies serialization/DTO types in a C# source file into either `preserved_types`
/// (`preserve="all"`, for JSON/DataContract DTOs whose properties/getters/setters are bound via
/// reflection) or `serializable_types` (`preserve="fields"` + `.ctor`, for plain `[Serializable]`
/// types).
pub(super) fn classify_source_serialization_trim_roots(
    asm_name: &str,
    full_name: &str,
    namespace: &str,
    text: &str,
    preserved_types: &mut BTreeMap<String, BTreeSet<String>>,
    serializable_types: &mut BTreeMap<String, BTreeSet<String>>,
) {
    if text.contains("JsonProperty")
        || text.contains("JsonConstructor")
        || text.contains("JsonObject")
        || text.contains("DataContract")
        || text.contains("DataMember")
    {
        // JSON/DataContract DTOs frequently bind properties (getters/setters) via reflection,
        // and multi-DTO files often omit `[Serializable]`, so preserve all non-static types
        // declared in the file with `preserve="all"`.
        let entry = preserved_types.entry(asm_name.to_string()).or_default();
        entry.insert(full_name.to_string());
        for dto_ty in extract_declared_type_names(text, namespace, false) {
            entry.insert(dto_ty.replace('+', "/"));
        }
    } else if text.contains("Serializable") {
        // Include the primary class so nested `[Serializable]` structs/classes
        // declared inside it (e.g. `Outer/Settings`) are preserved.
        let entry = serializable_types.entry(asm_name.to_string()).or_default();
        entry.insert(full_name.to_string());
        for ser_ty in extract_serializable_type_names(text, namespace) {
            entry.insert(ser_ty.replace('+', "/"));
        }
    }
}

/// Resolves DI container bindings and JSON deserialization type references (e.g.
/// `Container.Bind<T>()`, `.To<T>()`, `Register<T>()`, `DeserializeObject<T>()`) into
/// `preserved_types` (`preserve="all"`) so reflection-based instantiation and property-binding
/// attributes (`[Inject]`, `[JsonProperty]`, config binders) work under NativeAOT trimming.
pub(super) fn resolve_di_bound_trim_roots(
    di_bound_type_refs: &BTreeSet<String>,
    all_player_types_by_simple: &BTreeMap<String, Vec<(String, String)>>,
    preserved_types: &mut BTreeMap<String, BTreeSet<String>>,
) {
    for di_ref in di_bound_type_refs {
        let simple = di_ref.rsplit('.').next().unwrap_or(di_ref);
        let Some(candidates) = all_player_types_by_simple.get(simple) else {
            continue;
        };
        let suffix = if di_ref.contains('.') {
            Some(format!(".{di_ref}"))
        } else {
            None
        };
        let mut matched_qualified = false;
        if let Some(ref suf) = suffix {
            for (asm_name, full_name) in candidates {
                if full_name == di_ref || full_name.ends_with(suf) {
                    preserved_types
                        .entry(asm_name.clone())
                        .or_default()
                        .insert(full_name.clone());
                    matched_qualified = true;
                }
            }
        }
        if !matched_qualified {
            for (asm_name, full_name) in candidates {
                preserved_types
                    .entry(asm_name.clone())
                    .or_default()
                    .insert(full_name.clone());
            }
        }
    }
}

/// Extracts all concrete, non-generic `class` / `struct` simple+full names declared in a C#
/// source file so DI and JSON deserialization references resolve helper classes declared in
/// multi-type files as well as the primary file-stem type.
pub(super) fn extract_declared_concrete_types(
    source: &str,
    namespace: &str,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let code = trimmed.split("//").next().unwrap_or(trimmed);
        let kw = if code.contains("class ") {
            "class "
        } else if code.contains("struct ") {
            "struct "
        } else {
            continue;
        };
        let Some((prefix, after)) = code.split_once(kw) else {
            continue;
        };
        if prefix
            .split_whitespace()
            .any(|tok| tok == "abstract" || tok == "static")
        {
            continue;
        }
        let name_tok = after
            .split([':', '{', ';', ' ', '\t', '('])
            .next()
            .unwrap_or("")
            .trim();
        if name_tok.is_empty()
            || name_tok.contains('<')
            || !name_tok
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            continue;
        }
        let full = if namespace.is_empty() {
            name_tok.to_string()
        } else {
            format!("{namespace}.{name_tok}")
        };
        out.push((name_tok.to_string(), full));
    }
    out
}

/// Extracts type names referenced as DI container binding or JSON deserialization targets
/// (Zenject/Extenject, VContainer, Reflex, MS.Extensions.DI, Newtonsoft.Json, JsonUtility,
/// System.Text.Json) so NativeAOT preserves their constructors and fields even when declared in
/// non-root assemblies.
pub(super) fn extract_di_bound_type_names(source: &str) -> Vec<String> {
    const GENERIC_DI_METHODS: &[&str] = &[
        ".Bind<",
        ".BindInterfacesAndSelfTo<",
        ".BindInterfacesTo<",
        ".BindFactory<",
        ".BindIFactory<",
        ".BindMemoryPool<",
        ".BindSignal<",
        ".DeclareSignal<",
        ".To<",
        ".FromFactory<",
        ".FromIFactory<",
        ".FromSubContainerResolveAll<",
        ".Install<",
        ".Instantiate<",
        ".Register<",
        ".RegisterEntryPoint<",
        ".RegisterFactory<",
        ".AddSingleton<",
        ".AddTransient<",
        ".AddScoped<",
        ".AddService<",
        ".DeserializeObject<",
        ".Deserialize<",
        ".FromJson<",
        ".FromJsonOverwrite<",
        ".DeserializeAnonymousType<",
    ];

    fn push_type_expr(expr: &str, out: &mut Vec<String>) {
        let mut token = String::new();
        for ch in expr.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
                token.push(ch);
            } else if !token.is_empty() {
                let trimmed = token.trim_matches('.');
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
                token.clear();
            }
        }
        let trimmed = token.trim_matches('.');
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }

    let mut out = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        // Strip trailing single-line comments.
        let code = trimmed.split("//").next().unwrap_or(trimmed);
        for pat in GENERIC_DI_METHODS {
            let mut search_from = 0usize;
            while let Some(rel) = code[search_from..].find(pat) {
                let open = search_from + rel + pat.len() - 1;
                let mut depth = 0i32;
                let mut end = None;
                for (i, ch) in code[open..].char_indices() {
                    match ch {
                        '<' => depth += 1,
                        '>' => {
                            depth -= 1;
                            if depth == 0 {
                                end = Some(open + i);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(close) = end {
                    push_type_expr(&code[open + 1..close], &mut out);
                    search_from = close + 1;
                } else {
                    break;
                }
            }
        }
        if code.contains("typeof(")
            && (code.contains("Bind")
                || code.contains(".To(")
                || code.contains("Install")
                || code.contains("Instantiate")
                || code.contains("Register")
                || code.contains("Deserialize")
                || code.contains("FromJson")
                || code.contains("JsonConverter")
                || code.contains("NamingStrategy"))
        {
            let mut search_from = 0usize;
            while let Some(rel) = code[search_from..].find("typeof(") {
                let start = search_from + rel + "typeof(".len();
                if let Some(end_rel) = code[start..].find(')') {
                    push_type_expr(&code[start..start + end_rel], &mut out);
                    search_from = start + end_rel + 1;
                } else {
                    break;
                }
            }
        }
    }
    out
}

pub(super) fn source_uses_preserve_attribute(source: &str, attr_names: &BTreeSet<String>) -> bool {
    for attr in attr_names {
        let bracketed = format!("[{attr}");
        if let Some(pos) = source.find(&bracketed) {
            let next = source.as_bytes().get(pos + bracketed.len()).copied();
            if matches!(
                next,
                Some(b']' | b'(' | b',' | b' ' | b'\t' | b'\r' | b'\n') | None
            ) {
                return true;
            }
        }
    }
    false
}

pub(super) fn build_game_trim_roots_xml(compiled: &IosCompiledManaged) -> Option<String> {
    if compiled.root_types.is_empty() && compiled.serializable_types.is_empty() {
        return None;
    }
    let mut all_asms: BTreeSet<&String> = BTreeSet::new();
    all_asms.extend(compiled.root_types.keys());
    all_asms.extend(compiled.serializable_types.keys());
    let mut roots_xml = String::from("<linker>\n");
    for asm in all_asms {
        roots_xml.push_str(&format!("  <assembly fullname=\"{}\">\n", xml_escape(asm)));
        let full_set = compiled.root_types.get(asm);
        if let Some(types) = full_set {
            for ty in types {
                let norm = ty.replace('+', "/");
                let esc = xml_escape(&norm);
                roots_xml.push_str(&format!(
                    "    <type fullname=\"{esc}\" preserve=\"all\" />\n"
                ));
            }
        }
        if let Some(ser_types) = compiled.serializable_types.get(asm) {
            for ty in ser_types {
                if full_set.is_some_and(|s| s.contains(ty)) {
                    continue;
                }
                let norm = ty.replace('+', "/");
                let esc = xml_escape(&norm);
                roots_xml.push_str(&format!(
                    "    <type fullname=\"{esc}\" preserve=\"fields\"><method name=\".ctor\" /></type>\n"
                ));
            }
        }
        roots_xml.push_str("  </assembly>\n");
    }
    roots_xml.push_str("</linker>\n");
    Some(roots_xml)
}

pub(super) fn build_link_trim_roots_xml(compiled: &IosCompiledManaged) -> Option<String> {
    let mut available_assemblies: BTreeMap<String, String> = BTreeMap::new();
    available_assemblies.insert(
        "unityengine.coremodule".to_string(),
        "UnityEngine.CoreModule".to_string(),
    );
    for dll in &compiled.dll_paths {
        if let Some(stem) = dll.file_stem().and_then(|s| s.to_str()) {
            available_assemblies.insert(stem.to_ascii_lowercase(), stem.to_string());
        }
    }
    let mut extra_link_rules = compiled.link_rules.clone();
    if available_assemblies.contains_key("unity.resourcemanager") {
        let rule = extra_link_rules
            .assemblies
            .entry("unity.resourcemanager".to_string())
            .or_default();
        for ty in [
            "UnityEngine.ResourceManagement.ResourceProviders.AssetBundleProvider",
            "UnityEngine.ResourceManagement.ResourceProviders.AssetBundleRequestOptions",
            "UnityEngine.ResourceManagement.ResourceProviders.BundledAssetProvider",
            "UnityEngine.ResourceManagement.ResourceProviders.IAssetBundleResource",
            "UnityEngine.ResourceManagement.ResourceProviders.InstanceProvider",
            "UnityEngine.ResourceManagement.ResourceProviders.SceneProvider",
            "UnityEngine.ResourceManagement.ResourceProviders.JsonAssetProvider",
            "UnityEngine.ResourceManagement.ResourceProviders.TextDataProvider",
        ] {
            rule.types
                .entry(ty.to_string())
                .or_insert_with(|| "all".to_string());
        }
    }
    if available_assemblies.contains_key("newtonsoft.json") {
        let rule = extra_link_rules
            .assemblies
            .entry("newtonsoft.json".to_string())
            .or_default();
        for ty in [
            "Newtonsoft.Json.Converters.StringEnumConverter",
            "Newtonsoft.Json.Converters.IsoDateTimeConverter",
            "Newtonsoft.Json.Converters.JavaScriptDateTimeConverter",
            "Newtonsoft.Json.Converters.UnixDateTimeConverter",
            "Newtonsoft.Json.Converters.VersionConverter",
            "Newtonsoft.Json.Converters.BinaryConverter",
            "Newtonsoft.Json.Converters.BsonObjectIdConverter",
            "Newtonsoft.Json.Converters.DataSetConverter",
            "Newtonsoft.Json.Converters.DataTableConverter",
            "Newtonsoft.Json.Converters.DiscriminatedUnionConverter",
            "Newtonsoft.Json.Converters.EntityKeyMemberConverter",
            "Newtonsoft.Json.Converters.ExpandoObjectConverter",
            "Newtonsoft.Json.Converters.KeyValuePairConverter",
            "Newtonsoft.Json.Converters.RegexConverter",
            "Newtonsoft.Json.Converters.XmlNodeConverter",
            "Newtonsoft.Json.Serialization.CamelCasePropertyNamesContractResolver",
            "Newtonsoft.Json.Serialization.DefaultContractResolver",
            "Newtonsoft.Json.Serialization.CamelCaseNamingStrategy",
            "Newtonsoft.Json.Serialization.DefaultNamingStrategy",
            "Newtonsoft.Json.Serialization.KebabCaseNamingStrategy",
            "Newtonsoft.Json.Serialization.SnakeCaseNamingStrategy",
        ] {
            rule.types
                .entry(ty.to_string())
                .or_insert_with(|| "all".to_string());
        }
    }
    generate_nativeaot_trim_descriptor(&extra_link_rules, &available_assemblies)
}

pub(super) fn build_game_binary_formatter_rd_xml(compiled: &IosCompiledManaged) -> Option<String> {
    if compiled.binary_formatter_rd_types.is_empty() {
        return None;
    }
    let mut rd_xml = String::from(
        "<Directives xmlns=\"http://schemas.microsoft.com/netfx/2013/01/metadata\">\n  <Application>\n    <Assembly Name=\"System.Private.CoreLib\">\n",
    );
    for ty in &compiled.binary_formatter_rd_types {
        rd_xml.push_str(&format!(
            "      <Type Name=\"{}\">\n        <Method Name=\".ctor\" Dynamic=\"Required\" />\n      </Type>\n",
            xml_escape(ty)
        ));
    }
    rd_xml.push_str("    </Assembly>\n  </Application>\n</Directives>\n");
    Some(rd_xml)
}

pub(super) fn is_primary_assets_asmdef_path(assets_root: &Path, asmdef_path: &Path) -> bool {
    asmdef_path
        .strip_prefix(assets_root)
        .ok()
        .is_some_and(|rel| {
            rel.components().count() == 1
                || rel
                    .components()
                    .next()
                    .is_some_and(|c| c.as_os_str().eq_ignore_ascii_case("scripts"))
        })
}

pub(super) fn build_game_odin_serializer_rd_xml(compiled: &IosCompiledManaged) -> Option<String> {
    if compiled.odin_serializer_rd_types.is_empty() {
        return None;
    }
    let mut sirenix_types = Vec::new();
    let mut corelib_types = Vec::new();
    for ty in &compiled.odin_serializer_rd_types {
        if ty.starts_with("System.") {
            corelib_types.push(ty);
        } else {
            sirenix_types.push(ty);
        }
    }
    let mut rd_xml = String::from(
        "<Directives xmlns=\"http://schemas.microsoft.com/netfx/2013/01/metadata\">\n  <Application>\n",
    );
    if !sirenix_types.is_empty() {
        rd_xml.push_str("    <Assembly Name=\"Sirenix.Serialization\">\n");
        for ty in sirenix_types {
            rd_xml.push_str(&format!(
                "      <Type Name=\"{}\" Dynamic=\"Required All\" />\n",
                xml_escape(ty)
            ));
        }
        rd_xml.push_str("    </Assembly>\n");
    }
    if !corelib_types.is_empty() {
        rd_xml.push_str("    <Assembly Name=\"System.Private.CoreLib\">\n");
        for ty in corelib_types {
            rd_xml.push_str(&format!(
                "      <Type Name=\"{}\" Dynamic=\"Required All\" />\n",
                xml_escape(ty)
            ));
        }
        rd_xml.push_str("    </Assembly>\n");
    }
    rd_xml.push_str("  </Application>\n</Directives>\n");
    Some(rd_xml)
}

pub(super) fn build_game_dynamic_deps_cs(compiled: &IosCompiledManaged) -> Option<String> {
    if compiled.dynamic_dependency_types.is_empty() {
        return None;
    }
    let mut cs = String::from(
        "// Auto-generated by Unbound iOS build for closed-generic NativeAOT reflection dependencies.\n\
         using System.Diagnostics.CodeAnalysis;\n\n\
         namespace Unbound.IosHost\n\
         {\n\
             internal static partial class IosScriptRegistry\n\
             {\n",
    );
    for (asm, ty) in &compiled.dynamic_dependency_types {
        let esc_ty = ty.replace('\\', "\\\\").replace('"', "\\\"");
        let esc_asm = asm.replace('\\', "\\\\").replace('"', "\\\"");
        cs.push_str(&format!(
            "        [DynamicDependency(DynamicallyAccessedMemberTypes.All, \"{esc_ty}\", \"{esc_asm}\")]\n"
        ));
    }
    cs.push_str(
        "        static partial void RegisterGenerated() { }\n\
             }\n\
         }\n",
    );
    Some(cs)
}
