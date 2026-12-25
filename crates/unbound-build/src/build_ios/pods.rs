use super::*;
use crate::build_android_gradle::{
    compare_version_strings, extract_xml_attr, extract_xml_elements, inner_xml_text,
    opening_tag_slice, strip_xml_comments,
};
use crate::ios_incremental::{
    IOS_INCREMENTAL_FORMAT_VERSION, copy_file_if_changed, hash_dir_contents, hash_file_into,
    hash_str, prune_directory_to_expected, remove_dir_if_exists, sync_dir_into_expected,
};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

// =============================================================================
// EDM4U `<iosPods>` Parser & `Podfile` Generator
// =============================================================================

/// A single `<iosPod>` dependency parsed from an EDM4U `*Dependencies.xml` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IosPodSpec {
    pub name: String,
    pub version: Option<String>,
    pub bitcode_enabled: bool,
    pub min_target_sdk: Option<String>,
    pub add_to_all_targets: bool,
    pub path: Option<String>,
    pub modular_headers: bool,
    pub subspecs: BTreeSet<String>,
    pub sources: BTreeSet<String>,
}

/// Aggregated EDM4U iOS CocoaPods dependencies across all `*Dependencies.xml` files in a project.
#[derive(Debug, Clone, Default)]
pub struct EdmIosResolution {
    pub sources: BTreeSet<String>,
    pub pods: BTreeMap<String, IosPodSpec>,
    pub source_files: Vec<PathBuf>,
}

impl EdmIosResolution {
    pub fn is_empty(&self) -> bool {
        self.pods.is_empty()
    }

    /// Computes the highest `minTargetSdk` across all pods, compared against `base_target`.
    pub fn effective_deployment_target(&self, base_target: &str) -> String {
        let mut best = base_target.to_string();
        for pod in self.pods.values() {
            if let Some(min_sdk) = &pod.min_target_sdk
                && compare_version_strings(min_sdk, &best) == std::cmp::Ordering::Greater
            {
                best = min_sdk.clone();
            }
        }
        best
    }
}

/// Scans `Assets/` and `Packages/` (including `Editor/` folders) for EDM4U `*Dependencies.xml`
/// files containing `<iosPods>` declarations.
#[cfg_attr(not(test), allow(dead_code))]
pub fn scan_edm4u_ios_pods(project_root: &Path) -> Result<EdmIosResolution> {
    scan_edm4u_ios_pods_with_packages(project_root, &[])
}

/// Scans `Assets/`, `Packages/`, and resolved UPM packages (including `Library/PackageCache`
/// packages via `Project::packages`) for EDM4U `*Dependencies.xml` files containing `<iosPods>`.
pub fn scan_edm4u_ios_pods_with_packages(
    project_root: &Path,
    packages: &[unbound_project::packages::Package],
) -> Result<EdmIosResolution> {
    let mut resolution = EdmIosResolution::default();
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen_roots: BTreeSet<PathBuf> = BTreeSet::new();
    for root_name in ["Assets", "Packages"] {
        let dir = project_root.join(root_name);
        if dir.is_dir() {
            let canon = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
            if seen_roots.insert(canon) {
                roots.push(dir);
            }
        }
    }
    for pkg in packages {
        if pkg.root.is_dir() {
            let canon = fs::canonicalize(&pkg.root).unwrap_or_else(|_| pkg.root.clone());
            // Skip packages already located inside `Packages/` (embedded packages).
            let already_covered = seen_roots.iter().any(|r| canon.starts_with(r));
            if !already_covered && seen_roots.insert(canon) {
                roots.push(pkg.root.clone());
            }
        }
    }

    let mut xml_files = Vec::new();
    for dir in roots {
        let mut iter = WalkDir::new(&dir).into_iter();
        while let Some(Ok(entry)) = iter.next() {
            if entry.file_type().is_dir()
                && entry.path() != dir
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with('~') || n.starts_with('.'))
            {
                iter.skip_current_dir();
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str() else {
                continue;
            };
            if name.to_ascii_lowercase().ends_with("dependencies.xml") {
                xml_files.push(entry.path().to_path_buf());
            }
        }
    }
    xml_files.sort();
    xml_files.dedup();
    for path in xml_files {
        let Ok(xml) = fs::read_to_string(&path) else {
            continue;
        };
        if !xml.contains("<iosPods") && !xml.contains("<iosPod") {
            continue;
        }
        parse_edm4u_ios_xml_into(&xml, &mut resolution)?;
        resolution.source_files.push(path);
    }
    Ok(resolution)
}

/// Parses a single EDM4U `*Dependencies.xml` document's `<iosPods>` section into `out`.
pub fn parse_edm4u_ios_xml_into(xml: &str, out: &mut EdmIosResolution) -> Result<()> {
    let clean = strip_xml_comments(xml);
    let blocks = extract_xml_elements(&clean, "iosPods");
    let targets: Vec<&str> = if blocks.is_empty() {
        vec![clean.as_str()]
    } else {
        blocks.iter().map(String::as_str).collect()
    };

    for block in targets {
        let pod_elements = extract_xml_elements(block, "iosPod");
        let mut top_level = block.to_string();
        for pod_el in &pod_elements {
            top_level = top_level.replacen(pod_el, "", 1);
        }
        for src in extract_pod_sources(&top_level) {
            out.sources.insert(src);
        }

        for pod_el in pod_elements {
            let header = opening_tag_slice(&pod_el);
            let Some(name) = extract_xml_attr(header, "name")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let version = extract_xml_attr(header, "version")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let bitcode_enabled = extract_xml_attr(header, "bitcodeEnabled")
                .map(|s| s.eq_ignore_ascii_case("true") || s == "1")
                .unwrap_or(false);
            let min_target_sdk = extract_xml_attr(header, "minTargetSdk")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let add_to_all_targets = extract_xml_attr(header, "addToAllTargets")
                .map(|s| s.eq_ignore_ascii_case("true") || s == "1")
                .unwrap_or(false);
            let path = extract_xml_attr(header, "path")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let modular_headers = extract_xml_attr(header, "modular_headers")
                .map(|s| s.eq_ignore_ascii_case("true") || s == "1")
                .unwrap_or(false);

            let mut pod_sources = BTreeSet::new();
            for src in extract_pod_sources(&pod_el) {
                out.sources.insert(src.clone());
                pod_sources.insert(src);
            }

            let mut subspecs = BTreeSet::new();
            for sub_el in extract_xml_elements(&pod_el, "subspec") {
                let text = inner_xml_text(&sub_el).trim().to_string();
                if !text.is_empty() {
                    subspecs.insert(text);
                }
            }

            match out.pods.get_mut(&name) {
                Some(existing) => {
                    if let Some(new_ver) = version {
                        let replace = match &existing.version {
                            Some(old_ver) => {
                                compare_version_strings(&new_ver, old_ver)
                                    == std::cmp::Ordering::Greater
                            }
                            None => true,
                        };
                        if replace {
                            existing.version = Some(new_ver);
                        }
                    }
                    if let Some(new_min) = min_target_sdk {
                        let replace = match &existing.min_target_sdk {
                            Some(old_min) => {
                                compare_version_strings(&new_min, old_min)
                                    == std::cmp::Ordering::Greater
                            }
                            None => true,
                        };
                        if replace {
                            existing.min_target_sdk = Some(new_min);
                        }
                    }
                    existing.bitcode_enabled |= bitcode_enabled;
                    existing.add_to_all_targets |= add_to_all_targets;
                    existing.modular_headers |= modular_headers;
                    if existing.path.is_none() {
                        existing.path = path;
                    }
                    existing.subspecs.extend(subspecs);
                    existing.sources.extend(pod_sources);
                }
                None => {
                    out.pods.insert(
                        name.clone(),
                        IosPodSpec {
                            name,
                            version,
                            bitcode_enabled,
                            min_target_sdk,
                            add_to_all_targets,
                            path,
                            modular_headers,
                            subspecs,
                            sources: pod_sources,
                        },
                    );
                }
            }
        }
    }
    Ok(())
}

pub(super) fn extract_pod_sources(xml: &str) -> Vec<String> {
    let mut urls = Vec::new();
    for src_el in extract_xml_elements(xml, "source") {
        let text = inner_xml_text(&src_el).trim().to_string();
        if !text.is_empty() {
            urls.push(text);
        }
    }
    urls
}

/// Generates a CocoaPods `Podfile` from parsed EDM4U `<iosPods>` declarations.
#[cfg_attr(not(test), allow(dead_code))]
pub fn generate_podfile(edm: &EdmIosResolution, base_deployment_target: &str) -> String {
    generate_podfile_for_project(edm, base_deployment_target, None)
}

/// Generates a CocoaPods `Podfile`, optionally resolving relative `:path` pods against
/// `project_root` so local podspecs resolve from the generated `XcodeProject/` directory.
pub fn generate_podfile_for_project(
    edm: &EdmIosResolution,
    base_deployment_target: &str,
    project_root: Option<&Path>,
) -> String {
    generate_podfile_with_local_overrides(edm, base_deployment_target, project_root, None)
}

/// Generates a CocoaPods `Podfile`, substituting any staged relative `:path` overrides (used by
/// portable Xcode project exports so `Podfile` never contains host-specific absolute paths).
pub fn generate_podfile_with_local_overrides(
    edm: &EdmIosResolution,
    base_deployment_target: &str,
    project_root: Option<&Path>,
    local_pod_overrides: Option<&BTreeMap<String, String>>,
) -> String {
    let effective_target = edm.effective_deployment_target(base_deployment_target);
    let mut out = String::new();
    out.push_str("# Auto-generated by Unbound from EDM4U *Dependencies.xml (<iosPods>)\n");

    let local_only = crate::build_ios_assets::all_pods_are_local(&edm.pods);
    let mut sources: BTreeSet<String> = edm.sources.clone();
    if !local_only {
        sources.insert("https://cdn.cocoapods.org/".to_string());
    }
    for src in &sources {
        out.push_str(&format!("source '{}'\n", ruby_escape(src)));
    }
    out.push('\n');
    out.push_str(&format!(
        "platform :ios, '{}'\n",
        ruby_escape(&effective_target)
    ));
    out.push_str("use_frameworks! :linkage => :static\n\n");
    out.push_str("target 'Unity-iPhone' do\n");
    for pod in edm.pods.values() {
        let mut line = format!("  pod '{}'", ruby_escape(&pod.name));
        if let Some(ver) = &pod.version {
            line.push_str(&format!(", '{}'", ruby_escape(ver)));
        }
        if let Some(path) = &pod.path {
            let resolved = if let Some(rel_override) =
                local_pod_overrides.and_then(|map| map.get(&pod.name))
            {
                rel_override.clone()
            } else if let Some(root) = project_root {
                let p = Path::new(path);
                if p.is_relative() && root.join(p).exists() {
                    fs::canonicalize(root.join(p))
                        .unwrap_or_else(|_| root.join(p))
                        .to_string_lossy()
                        .into_owned()
                } else {
                    path.clone()
                }
            } else {
                path.clone()
            };
            line.push_str(&format!(", :path => '{}'", ruby_escape(&resolved)));
        }
        if !pod.subspecs.is_empty() {
            let joined = pod
                .subspecs
                .iter()
                .map(|s| format!("'{}'", ruby_escape(s)))
                .collect::<Vec<_>>()
                .join(", ");
            line.push_str(&format!(", :subspecs => [{joined}]"));
        }
        if pod.modular_headers {
            line.push_str(", :modular_headers => true");
        }
        if pod.add_to_all_targets {
            line.push_str(" # addToAllTargets=true");
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("end\n\n");
    append_default_post_install(&mut out, &effective_target);
    out
}

pub(super) fn append_default_post_install(out: &mut String, effective_target: &str) {
    out.push_str("post_install do |installer|\n");
    out.push_str("  installer.pods_project.targets.each do |target|\n");
    out.push_str("    target.build_configurations.each do |config|\n");
    out.push_str("      config.build_settings['ENABLE_BITCODE'] = 'NO'\n");
    out.push_str(&format!(
        "      config.build_settings['IPHONEOS_DEPLOYMENT_TARGET'] = '{}'\n",
        ruby_escape(effective_target)
    ));
    out.push_str("    end\n");
    out.push_str("  end\n");
    out.push_str("end\n");
}

/// Checks whether a `project.pbxproj` file defines a `PBXNativeTarget` with the given `name`.
pub(crate) fn pbxproj_has_native_target(pbxproj: &str, target_name: &str) -> bool {
    #[derive(Default)]
    struct PbxBlock {
        is_native_target: bool,
        matched_name: bool,
    }

    let check_stmt = |stmt: &str, stack: &mut [PbxBlock]| {
        let Some(top) = stack.last_mut() else {
            return;
        };
        let Some((key, val)) = stmt.trim().split_once('=') else {
            return;
        };
        match key.trim() {
            "isa" if val.trim() == "PBXNativeTarget" => {
                top.is_native_target = true;
            }
            "name" => {
                let trimmed = val.trim();
                let unquoted = trimmed
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .unwrap_or(trimmed);
                if unquoted == target_name {
                    top.matched_name = true;
                }
            }
            _ => {}
        }
    };

    let mut stack: Vec<PbxBlock> = Vec::new();
    let mut in_block_comment = false;

    for raw_line in pbxproj.lines() {
        let mut clean = String::with_capacity(raw_line.len());
        let mut chars = raw_line.chars().peekable();
        let mut in_quote = false;
        let mut escaped = false;
        while let Some(ch) = chars.next() {
            if in_block_comment {
                if ch == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    in_block_comment = false;
                }
                continue;
            }
            if in_quote {
                clean.push(ch);
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_quote = false;
                }
                continue;
            }
            if ch == '/' && chars.peek() == Some(&'*') {
                chars.next();
                in_block_comment = true;
                continue;
            }
            if ch == '/' && chars.peek() == Some(&'/') {
                break;
            }
            if ch == '"' {
                in_quote = true;
            }
            clean.push(ch);
        }

        let mut token = String::new();
        let mut in_q = false;
        let mut esc = false;
        for ch in clean.chars() {
            if in_q {
                token.push(ch);
                if esc {
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == '"' {
                    in_q = false;
                }
                continue;
            }
            match ch {
                '"' => {
                    in_q = true;
                    token.push(ch);
                }
                '{' => {
                    token.clear();
                    stack.push(PbxBlock::default());
                }
                ';' => {
                    check_stmt(&token, &mut stack);
                    token.clear();
                }
                '}' => {
                    check_stmt(&token, &mut stack);
                    token.clear();
                    if let Some(popped) = stack.pop()
                        && popped.is_native_target
                        && popped.matched_name
                    {
                        return true;
                    }
                }
                _ => token.push(ch),
            }
        }
    }
    false
}

pub(super) fn strip_ruby_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_single || in_double => escaped = true,
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

pub(super) fn parse_ruby_quoted_prefix(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    let quote = s.chars().next()?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let rest = &s[quote.len_utf8()..];
    let mut escaped = false;
    for (idx, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == quote {
            return Some((&rest[..idx], &rest[idx + quote.len_utf8()..]));
        }
    }
    None
}

/// Parses `target 'Name' do` / `target "Name" do` / `target('Name') do`, returning
/// `(target_name, inline_body)` where `inline_body` is `Some(body)` for one-line
/// `target '...' do [body] end` and `None` for multi-line blocks.
pub(super) fn parse_podfile_target_header(code: &str) -> Option<(&str, Option<&str>)> {
    let trimmed = code.trim();
    let after_kw = trimmed
        .strip_prefix("target")
        .filter(|r| r.starts_with(char::is_whitespace) || r.starts_with('('))?;
    let after_open = after_kw.trim_start();
    let (name, mut tail) = if let Some(inner) = after_open.strip_prefix('(') {
        let (n, after_quote) = parse_ruby_quoted_prefix(inner)?;
        let after_paren = after_quote.trim_start().strip_prefix(')')?;
        (n, after_paren.trim())
    } else {
        let (n, after_quote) = parse_ruby_quoted_prefix(after_open)?;
        (n, after_quote.trim())
    };
    if tail == "do"
        || tail.starts_with("do ")
        || tail.starts_with("do\t")
        || tail.starts_with("do|")
    {
        tail = tail[2..].trim();
        let inline_body = if tail == "end" {
            Some("")
        } else if let Some(body) = tail.strip_suffix(" end") {
            Some(body.trim())
        } else if let Some(body) = tail.strip_suffix(";end") {
            Some(body.trim())
        } else {
            None
        };
        return Some((name, inline_body));
    }
    None
}

pub(super) fn parse_pod_declaration_name(code: &str) -> Option<&str> {
    let trimmed = code.trim();
    let after_kw = trimmed
        .strip_prefix("pod")
        .filter(|r| r.starts_with(char::is_whitespace) || r.starts_with('('))?;
    let after_open = after_kw.trim_start();
    let (name, _) = if let Some(inner) = after_open.strip_prefix('(') {
        parse_ruby_quoted_prefix(inner)?
    } else {
        parse_ruby_quoted_prefix(after_open)?
    };
    Some(name)
}

pub(super) fn parse_platform_ios_version(code: &str) -> Option<&str> {
    let trimmed = code.trim();
    let rest = trimmed
        .strip_prefix("platform")
        .filter(|r| r.starts_with(char::is_whitespace))?
        .trim_start();
    let rest = rest.strip_prefix(":ios")?.trim_start();
    let rest = rest.strip_prefix(',')?.trim_start();
    let (ver, _) = parse_ruby_quoted_prefix(rest)?;
    Some(ver)
}

pub(super) fn ruby_block_depth_delta(code: &str) -> i32 {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if trimmed == "end"
        || trimmed.starts_with("end ")
        || trimmed.starts_with("end;")
        || trimmed.starts_with("end.")
    {
        return -1;
    }
    let opens_do = trimmed == "do"
        || trimmed.ends_with(" do")
        || trimmed.ends_with("\tdo")
        || trimmed
            .rfind(" do |")
            .is_some_and(|pos| trimmed[pos + 5..].contains('|'))
        || trimmed
            .rfind(" do|")
            .is_some_and(|pos| trimmed[pos + 4..].contains('|'));
    let opens_kw = [
        "if ", "unless ", "case ", "while ", "until ", "for ", "def ", "class ", "module ",
    ]
    .iter()
    .any(|kw| trimmed.starts_with(kw))
        || trimmed == "begin"
        || trimmed.starts_with("begin ")
        || trimmed.starts_with("begin\t")
        || trimmed.starts_with("begin;");
    let closes_inline = trimmed.ends_with(" end") || trimmed.ends_with(";end");
    if (opens_do || opens_kw) && !closes_inline {
        1
    } else {
        0
    }
}

pub(super) fn rewrite_pod_local_path(line: &str, new_path: &str) -> Option<String> {
    let code = strip_ruby_comment(line);
    let comment = &line[code.len()..];
    for needle in [":path =>", "path:"] {
        if let Some(key_pos) = code.find(needle) {
            let after_key = &code[key_pos + needle.len()..];
            let ws_len = after_key.len() - after_key.trim_start().len();
            let val_start = key_pos + needle.len() + ws_len;
            let (old_val, tail) = parse_ruby_quoted_prefix(&code[val_start..])?;
            if old_val == new_path {
                return None;
            }
            let quote = code[val_start..].chars().next()?;
            let mut out = String::with_capacity(line.len() + new_path.len());
            out.push_str(&code[..val_start]);
            out.push(quote);
            out.push_str(&ruby_escape(new_path));
            out.push(quote);
            out.push_str(tail);
            out.push_str(comment);
            return Some(out);
        }
    }
    None
}

pub(super) fn rewrite_platform_ios_version(line: &str, new_version: &str) -> Option<String> {
    let code = strip_ruby_comment(line);
    let trimmed = code.trim();
    let old_ver = parse_platform_ios_version(trimmed)?;
    if compare_version_strings(new_version, old_ver) != std::cmp::Ordering::Greater {
        return None;
    }
    let indent_len = code.len() - code.trim_start().len();
    let indent = &code[..indent_len];
    let comment = &line[code.len()..];
    Some(format!(
        "{indent}platform :ios, '{}'{}",
        ruby_escape(new_version),
        comment
    ))
}

/// Reconciles a postprocess-modified `Podfile` against `Unity-iPhone.xcodeproj/project.pbxproj`.
///
/// Third-party iOS build postprocessors (such as EDM4U's iOS resolver) target `UnityFramework`
/// by default for Unity 2019.3+ two-target projects. When `project.pbxproj` is a single-target
/// `Unity-iPhone` project without a `UnityFramework` native target, this merges `UnityFramework`
/// and `Unity-iPhone` target blocks into one deduplicated `target 'Unity-iPhone' do ... end`
/// block while preserving other targets (such as notification extensions), sources, linkage
/// directives, and custom `post_install` hooks. Returns `None` when no rewrite is needed.
pub(crate) fn reconcile_postprocess_podfile(
    podfile: &str,
    pbxproj: &str,
    deployment_target: &str,
    local_pod_overrides: Option<&BTreeMap<String, String>>,
) -> Option<String> {
    let has_unity_framework_target = pbxproj_has_native_target(pbxproj, "UnityFramework");

    let mut has_unity_framework_directive = false;
    let mut has_post_install = false;
    let mut podfile_platform: Option<String> = None;
    for raw_line in podfile.lines() {
        let code = strip_ruby_comment(raw_line).trim();
        if let Some((name, _)) = parse_podfile_target_header(code)
            && name == "UnityFramework"
        {
            has_unity_framework_directive = true;
        }
        if code.starts_with("post_install")
            && code
                .as_bytes()
                .get("post_install".len())
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'(')
        {
            has_post_install = true;
        }
        if let Some(ver) = parse_platform_ios_version(code) {
            podfile_platform = Some(ver.to_string());
        }
    }

    let need_target_merge = !has_unity_framework_target && has_unity_framework_directive;
    let need_platform_bump = podfile_platform.as_deref().is_some_and(|p| {
        compare_version_strings(deployment_target, p) == std::cmp::Ordering::Greater
    });
    if !need_target_merge {
        // Even without a target rewrite, restore staged relative `:path` overrides for portable
        // Xcode exports and enforce the EDM4U minimum deployment target if a postprocess callback
        // downgraded `platform :ios` below a pod's `minTargetSdk`.
        let overrides = local_pod_overrides.filter(|m| !m.is_empty());
        if overrides.is_none() && !need_platform_bump {
            return None;
        }
        let mut changed = false;
        let mut out_lines = Vec::new();
        for raw_line in podfile.lines() {
            if need_platform_bump
                && let Some(rewritten) = rewrite_platform_ios_version(raw_line, deployment_target)
            {
                out_lines.push(rewritten);
                changed = true;
                continue;
            }
            let code = strip_ruby_comment(raw_line);
            if let Some(overrides) = overrides
                && let Some(pod_name) = parse_pod_declaration_name(code)
                && let Some(rel) = overrides.get(pod_name)
                && let Some(rewritten) = rewrite_pod_local_path(raw_line, rel)
            {
                out_lines.push(rewritten);
                changed = true;
                continue;
            }
            out_lines.push(raw_line.to_string());
        }
        if !changed {
            return None;
        }
        let mut out = out_lines.join("\n");
        if podfile.ends_with('\n') {
            out.push('\n');
        }
        return Some(out);
    }

    enum TopItem {
        Line(String),
        MergedTarget,
    }

    let mut top_items: Vec<TopItem> = Vec::new();
    let mut inserted_merged_placeholder = false;
    let mut merged_body: Vec<String> = Vec::new();

    // State while scanning top-level blocks.
    let mut in_merged_target = false;
    let mut merged_target_depth: i32 = 0;
    let mut in_nested_unwrapped_target = false;
    let mut nested_unwrapped_depth: i32 = 0;
    let mut other_top_depth: i32 = 0;

    for raw_line in podfile.lines() {
        let code = strip_ruby_comment(raw_line);
        let trimmed = code.trim();

        if !in_merged_target {
            if other_top_depth == 0
                && let Some((name, inline_body)) = parse_podfile_target_header(trimmed)
                && (name == "UnityFramework" || name == "Unity-iPhone")
            {
                if !inserted_merged_placeholder {
                    top_items.push(TopItem::MergedTarget);
                    inserted_merged_placeholder = true;
                }
                if let Some(body) = inline_body {
                    for stmt in body.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                        merged_body.push(format!("  {stmt}"));
                    }
                } else {
                    in_merged_target = true;
                    merged_target_depth = 1;
                }
                continue;
            }
            other_top_depth = (other_top_depth + ruby_block_depth_delta(trimmed)).max(0);
            top_items.push(TopItem::Line(raw_line.to_string()));
            continue;
        }

        // Inside a top-level `target 'UnityFramework'` or `target 'Unity-iPhone'` block.
        if in_nested_unwrapped_target {
            let delta = ruby_block_depth_delta(trimmed);
            nested_unwrapped_depth += delta;
            if nested_unwrapped_depth <= 0 {
                in_nested_unwrapped_target = false;
                nested_unwrapped_depth = 0;
                continue;
            }
            if nested_unwrapped_depth == 1 && trimmed.starts_with("inherit!") {
                continue;
            }
            merged_body.push(raw_line.to_string());
            continue;
        }

        if merged_target_depth == 1
            && let Some((name, inline_body)) = parse_podfile_target_header(trimmed)
            && (name == "UnityFramework" || name == "Unity-iPhone")
        {
            if let Some(body) = inline_body {
                for stmt in body.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                    if !stmt.starts_with("inherit!") {
                        merged_body.push(format!("  {stmt}"));
                    }
                }
            } else {
                in_nested_unwrapped_target = true;
                nested_unwrapped_depth = 1;
            }
            continue;
        }

        let delta = ruby_block_depth_delta(trimmed);
        merged_target_depth += delta;
        if merged_target_depth <= 0 {
            in_merged_target = false;
            merged_target_depth = 0;
            continue;
        }
        merged_body.push(raw_line.to_string());
    }

    // Deduplicate pod declarations at the top level of the merged `Unity-iPhone` target while
    // preserving order and leaving nested blocks (such as test sub-targets) untouched.
    let mut deduped_body: Vec<String> = Vec::new();
    let mut seen_pods: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut body_depth: i32 = 0;
    for raw_line in merged_body {
        let mut line = raw_line;
        let code = strip_ruby_comment(&line);
        let trimmed = code.trim();
        let next_depth = (body_depth + ruby_block_depth_delta(trimmed)).max(0);
        if body_depth == 0
            && next_depth == 0
            && let Some(pod_name) = parse_pod_declaration_name(code)
        {
            let pod_name_owned = pod_name.to_string();
            if let Some(overrides) = local_pod_overrides
                && let Some(rel) = overrides.get(&pod_name_owned)
                && let Some(rewritten) = rewrite_pod_local_path(&line, rel)
            {
                line = rewritten;
            }
            // Normalize nested indentation to 2 spaces for top-level pod lines.
            let normalized = format!("  {}", line.trim_start());
            if let Some(&prev_idx) = seen_pods.get(&pod_name_owned) {
                // Keep the richer declaration if the later entry has extra options (version/path)
                // and the earlier entry was a bare `pod 'Name'`.
                let prev_has_args = strip_ruby_comment(&deduped_body[prev_idx]).contains(',');
                let curr_has_args = strip_ruby_comment(&normalized).contains(',');
                if !prev_has_args && curr_has_args {
                    deduped_body[prev_idx] = normalized;
                }
                continue;
            }
            seen_pods.insert(pod_name_owned, deduped_body.len());
            deduped_body.push(normalized);
        } else {
            // Avoid leading/duplicate blank lines from dropped empty blocks.
            if line.trim().is_empty()
                && (deduped_body.is_empty()
                    || deduped_body.last().is_some_and(|l| l.trim().is_empty()))
            {
                continue;
            }
            deduped_body.push(line);
        }
        body_depth = next_depth;
    }
    while deduped_body.last().is_some_and(|l| l.trim().is_empty()) {
        deduped_body.pop();
    }

    let mut out = String::with_capacity(podfile.len() + 256);
    for item in top_items {
        match item {
            TopItem::Line(l) => {
                if need_platform_bump
                    && let Some(rewritten) = rewrite_platform_ios_version(&l, deployment_target)
                {
                    out.push_str(&rewritten);
                } else {
                    out.push_str(&l);
                }
                out.push('\n');
            }
            TopItem::MergedTarget => {
                out.push_str("target 'Unity-iPhone' do\n");
                for b in &deduped_body {
                    out.push_str(b);
                    out.push('\n');
                }
                out.push_str("end\n");
            }
        }
    }

    if !has_post_install {
        let effective_target = match podfile_platform {
            Some(ref p)
                if compare_version_strings(p, deployment_target) == std::cmp::Ordering::Greater =>
            {
                p.as_str()
            }
            _ => deployment_target,
        };
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
        append_default_post_install(&mut out, effective_target);
    }

    Some(out)
}

/// Stages local `:path` CocoaPods into `<xcode_dir>/LocalPods/<pod>` so exported Xcode projects
/// stay 100% self-contained and portable across operating systems with relative `Podfile` paths.
pub(super) fn stage_local_pods_for_export(
    edm: &EdmIosResolution,
    project_root: &Path,
    xcode_dir: &Path,
) -> Result<BTreeMap<String, String>> {
    let local_pods_root = xcode_dir.join("LocalPods");
    let mut overrides = BTreeMap::new();
    let mut used_dirs: BTreeSet<String> = BTreeSet::new();
    let mut expected_files: BTreeSet<PathBuf> = BTreeSet::new();
    let canon_project =
        fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    let forbidden_pod_parents = [
        canon_project.clone(),
        canon_project.join("Assets"),
        canon_project.join("Packages"),
    ];

    for pod in edm.pods.values() {
        let Some(raw_path) = &pod.path else {
            continue;
        };
        let normalized_path = raw_path.replace('\\', "/");
        let p = Path::new(&normalized_path);
        let src = if p.is_relative() {
            project_root.join(p)
        } else {
            p.to_path_buf()
        };
        if !src.exists() {
            continue;
        }
        let base_name = sanitize_filename(&pod.name);
        let mut dir_name = base_name.clone();
        let mut suffix = 2u32;
        while !used_dirs.insert(dir_name.clone()) {
            dir_name = format!("{base_name}-{suffix}");
            suffix += 1;
        }
        let dst = local_pods_root.join(&dir_name);
        if src.is_dir() {
            sync_dir_into_expected(&src, &dst, true, &mut expected_files, &local_pods_root)?;
        } else if src.is_file() {
            // When `:path` points directly at a `.podspec` (or `.podspec.json`) inside a dedicated
            // pod folder, stage its entire parent directory so sibling sources/headers/frameworks
            // referenced relative to the podspec are preserved.
            let is_podspec = src.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                let lower = n.to_ascii_lowercase();
                lower.ends_with(".podspec") || lower.ends_with(".podspec.json")
            });
            let stage_parent = is_podspec.then(|| src.parent()).flatten().filter(|parent| {
                let canon_parent =
                    fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
                !forbidden_pod_parents.iter().any(|f| f == &canon_parent)
            });
            if let Some(pod_dir) = stage_parent {
                sync_dir_into_expected(pod_dir, &dst, true, &mut expected_files, &local_pods_root)?;
            } else {
                fs::create_dir_all(&dst)?;
                let fname = src
                    .file_name()
                    .unwrap_or_else(|| std::ffi::OsStr::new("Pod.podspec"));
                let dst_file = dst.join(fname);
                copy_file_if_changed(&src, &dst_file)?;
                if let Ok(rel) = dst_file.strip_prefix(&local_pods_root) {
                    expected_files.insert(rel.to_path_buf());
                }
            }
        }
        overrides.insert(pod.name.clone(), format!("LocalPods/{dir_name}"));
    }
    if expected_files.is_empty() {
        remove_dir_if_exists(&local_pods_root)?;
    } else {
        prune_directory_to_expected(&local_pods_root, &expected_files, true)?;
    }
    Ok(overrides)
}

pub(super) fn ruby_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

pub(super) fn compute_podfile_fingerprint(
    xcode_dir: &Path,
    deployment_target: &str,
    sdk: IosSdk,
) -> Result<Option<String>> {
    let podfile_path = xcode_dir.join("Podfile");
    if !podfile_path.is_file() {
        return Ok(None);
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-ios-podfile-v1\0");
    hasher.update(&IOS_INCREMENTAL_FORMAT_VERSION.to_le_bytes());
    hash_str(&mut hasher, sdk.xcode_sdk_name());
    hash_str(&mut hasher, deployment_target);
    hash_file_into(&mut hasher, &podfile_path)?;
    let local_pods = xcode_dir.join("LocalPods");
    hash_str(&mut hasher, &hash_dir_contents(&local_pods, false)?);
    Ok(Some(hasher.finalize().to_hex().to_string()))
}

/// Returns `true` when `pod install` output indicates a transient CDN / transport drop where
/// retrying (and falling back to HTTP/1.1) can succeed.
pub(super) fn is_transient_pod_network_error(output: &str) -> bool {
    const TRANSIENT_CURL_CODES: &[&str] = &[
        "curl: (18)", // partial file / transfer closed mid-stream
        "curl: (28)", // operation timed out
        "curl: (35)", // SSL connect error
        "curl: (52)", // empty reply from server
        "curl: (56)", // recv failure / connection reset
        "curl: (92)", // HTTP/2 framing layer error
    ];
    TRANSIENT_CURL_CODES
        .iter()
        .any(|code| output.contains(code))
}
