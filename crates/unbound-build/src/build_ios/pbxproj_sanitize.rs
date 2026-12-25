use super::macho::*;
use super::macho_reloc::*;
use super::plugins::*;
use super::xcode_project::pbx_quote;
use super::*;
use crate::ios_incremental::{copy_file_if_changed, write_str_if_changed};
use anyhow::Result;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub(super) fn unescape_pbx_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next()
        {
            match next {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

pub(super) fn unquote_pbx_token(raw: &str) -> &str {
    let s = raw
        .trim()
        .trim_end_matches(',')
        .trim_end_matches(';')
        .trim();
    s.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(s)
}

pub(super) fn extract_pbx_prop<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key} = ");
    let idx = line.find(&needle)?;
    let rest = &line[idx + needle.len()..];
    if let Some(after_quote) = rest.strip_prefix('"') {
        let end = after_quote.find('"')?;
        Some(&after_quote[..end])
    } else {
        let end = rest.find(';').unwrap_or(rest.len());
        Some(rest[..end].trim())
    }
}

pub(super) fn expand_xcode_path(xcode_dir: &Path, raw: &str) -> PathBuf {
    let dir_str = xcode_dir.to_string_lossy();
    let expanded = raw
        .replace("$(PROJECT_DIR)", &dir_str)
        .replace("${PROJECT_DIR}", &dir_str)
        .replace("$(SRCROOT)", &dir_str)
        .replace("${SRCROOT}", &dir_str);
    let p = PathBuf::from(&expanded);
    if p.is_absolute() {
        p
    } else {
        xcode_dir.join(p)
    }
}

pub(super) fn plugin_kind_for_binary_path(path: &Path) -> Option<IosPluginKind> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    match ext.as_str() {
        "a" => Some(IosPluginKind::StaticLib),
        "dylib" => Some(IosPluginKind::DynamicLib),
        "framework" => Some(IosPluginKind::Framework),
        "xcframework" => Some(IosPluginKind::XcFramework),
        _ => None,
    }
}

pub(super) enum ForceLoadAction {
    Keep,
    Rewrite(String),
    PruneMissing,
    PruneDeviceOnly(PathBuf, IosPluginKind),
}

pub(super) fn remap_force_load_to_plugins_path(
    xcode_dir: &Path,
    raw_trimmed: &str,
    resolved: &Path,
) -> Option<(String, PathBuf)> {
    let rel = resolved.strip_prefix(xcode_dir).ok()?;
    let after_libs = rel.strip_prefix("Libraries").ok()?;
    if after_libs.starts_with("Plugins") {
        return None;
    }
    let candidate = xcode_dir.join("Libraries/Plugins").join(after_libs);
    if !candidate.exists() {
        return None;
    }
    let xcode_dir_prefix = format!(
        "{}/Libraries/",
        xcode_dir.to_string_lossy().trim_end_matches('/')
    );
    let known_prefixes = [
        "Libraries/",
        "$(PROJECT_DIR)/Libraries/",
        "${PROJECT_DIR}/Libraries/",
        "$(SRCROOT)/Libraries/",
        "${SRCROOT}/Libraries/",
        xcode_dir_prefix.as_str(),
    ];
    let rewritten = known_prefixes.iter().find_map(|prefix| {
        raw_trimmed
            .strip_prefix(prefix)
            .map(|rest| format!("{prefix}Plugins/{rest}"))
    })?;
    Some((rewritten, candidate))
}

pub(super) fn format_force_load_path_arg(rewritten: &str, was_inner_quoted: bool) -> String {
    if was_inner_quoted || rewritten.chars().any(char::is_whitespace) {
        format!("\"{rewritten}\"")
    } else {
        rewritten.to_string()
    }
}

pub(super) fn evaluate_force_load_entry(
    xcode_dir: &Path,
    raw_path: &str,
    sdk: IosSdk,
) -> ForceLoadAction {
    let unescaped = unescape_pbx_string(raw_path.trim());
    let raw_inner = unescaped.trim();
    let was_inner_quoted =
        raw_inner.len() >= 2 && raw_inner.starts_with('"') && raw_inner.ends_with('"');
    let trimmed = if was_inner_quoted {
        &raw_inner[1..raw_inner.len() - 1]
    } else {
        raw_inner
    };
    if trimmed.is_empty() {
        return ForceLoadAction::Keep;
    }
    // Never prune Unbound's own managed bootstrap or core static libraries.
    if trimmed.contains("libunbound_") {
        return ForceLoadAction::Keep;
    }
    let dir_str = xcode_dir.to_string_lossy();
    let expanded = trimmed
        .replace("$(PROJECT_DIR)", &dir_str)
        .replace("${PROJECT_DIR}", &dir_str)
        .replace("$(SRCROOT)", &dir_str)
        .replace("${SRCROOT}", &dir_str);
    // Preserve flags using unexpanded Xcode build settings such as $(PODS_ROOT),
    // $(BUILT_PRODUCTS_DIR), $(CONFIGURATION_BUILD_DIR), $(SDKROOT), etc.
    if expanded.contains("$(") || expanded.contains("${") {
        return ForceLoadAction::Keep;
    }
    let resolved = {
        let p = PathBuf::from(&expanded);
        if p.is_absolute() {
            p
        } else {
            xcode_dir.join(p)
        }
    };
    // CocoaPods has not populated Pods/ yet when sanitize_postprocess_pbxproj runs.
    if resolved
        .strip_prefix(xcode_dir)
        .ok()
        .and_then(|rel| rel.components().next())
        .is_some_and(|c| c.as_os_str() == "Pods")
    {
        return ForceLoadAction::Keep;
    }
    let (effective_path, rewritten_token) = if resolved.exists() {
        (resolved, None)
    } else if let Some((rewritten, candidate)) =
        remap_force_load_to_plugins_path(xcode_dir, trimmed, &resolved)
    {
        (
            candidate,
            Some(format_force_load_path_arg(&rewritten, was_inner_quoted)),
        )
    } else {
        return ForceLoadAction::PruneMissing;
    };
    if sdk == IosSdk::Simulator
        && let Some(kind) = plugin_kind_for_binary_path(&effective_path)
        && !binary_supports_ios_simulator_arm64(&effective_path, kind)
    {
        return ForceLoadAction::PruneDeviceOnly(effective_path, kind);
    }
    if let Some(rewritten) = rewritten_token {
        return ForceLoadAction::Rewrite(rewritten);
    }
    ForceLoadAction::Keep
}

/// Iterates top-level `<GUID> [/* comment */] = { ... };` object blocks in a `project.pbxproj`,
/// yielding `(guid, full_block_text)` regardless of whether the object is formatted on one line
/// (Xcode / CocoaPods) or across multiple lines (`PBXProject.WriteToFile`).
pub(super) fn for_each_pbx_object(raw: &str, mut f: impl FnMut(&str, &str)) {
    let mut current_guid: Option<String> = None;
    let mut current_block = String::new();
    let mut depth: i32 = 0;

    for line in raw.lines() {
        let trimmed = line.trim();
        if current_guid.is_none() {
            if let Some(eq_pos) = trimmed.find(" = {") {
                let lhs = trimmed[..eq_pos].trim();
                let guid = lhs.split_whitespace().next().unwrap_or("");
                if guid.len() == 24 && guid.bytes().all(|b| b.is_ascii_hexdigit()) {
                    let rest = &trimmed[eq_pos + 3..];
                    if rest.ends_with("};") {
                        f(guid, rest);
                        continue;
                    }
                    current_guid = Some(guid.to_string());
                    current_block.clear();
                    current_block.push_str(rest);
                    current_block.push('\n');
                    depth = 1;
                }
            }
            continue;
        }

        current_block.push_str(trimmed);
        current_block.push('\n');
        for ch in trimmed.chars() {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
        }
        if depth <= 0
            && let Some(guid) = current_guid.take()
        {
            f(&guid, &current_block);
            current_block.clear();
            depth = 0;
        }
    }
}

/// Relocates any `.modulemap` files placed by iOS postprocess scripts under Unity's
/// `Libraries/<subpath>/` layout into Unbound's staged `Libraries/Plugins/<subpath>/`
/// directory whenever that sibling directory exists, returning `(old_rel_dir, new_rel_dir)` pairs
/// so `project.pbxproj` (`SWIFT_INCLUDE_PATHS` and `PBXFileReference` paths) stay aligned.
pub(super) fn relocate_postprocess_modulemaps(xcode_dir: &Path) -> Result<Vec<(String, String)>> {
    let libs_dir = xcode_dir.join("Libraries");
    if !libs_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut remaps: Vec<(String, String)> = Vec::new();
    let mut stack = vec![libs_dir.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path == libs_dir.join("Plugins") {
                    continue;
                }
                stack.push(path);
                continue;
            }
            let is_modulemap = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("modulemap"));
            if !is_modulemap {
                continue;
            }
            let Some(parent) = path.parent() else {
                continue;
            };
            let Ok(rel_dir) = parent.strip_prefix(&libs_dir) else {
                continue;
            };
            if rel_dir.as_os_str().is_empty() {
                continue;
            }
            let target_dir = libs_dir.join("Plugins").join(rel_dir);
            if !target_dir.is_dir() {
                continue;
            }
            let Some(file_name) = path.file_name() else {
                continue;
            };
            let target_file = target_dir.join(file_name);
            copy_file_if_changed(&path, &target_file)?;
            let _ = fs::remove_file(&path);
            let rel_posix = rel_dir.to_string_lossy().replace('\\', "/");
            let old_rel = format!("Libraries/{rel_posix}");
            let new_rel = format!("Libraries/Plugins/{rel_posix}");
            println!("Relocated postprocess module map: {old_rel} -> {new_rel}");
            if !remaps.iter().any(|(o, _)| o == &old_rel) {
                remaps.push((old_rel, new_rel));
            }
        }
    }
    Ok(remaps)
}

/// Scans `Libraries/**/*.modulemap` for `header "<name>"` declarations whose headers exist
/// alongside the module map and adds guarded `#import` fallbacks to
/// `Classes/UnityFramework/UnityFramework-Swift.h` when `!__has_feature(objc_modules)` (ObjC++),
/// since Swift's generated Objective-C interface header emits `@import <Module>;` only under
/// `objc_modules`.
pub(super) fn forward_plugin_modulemap_headers_to_swift_bridge(xcode_dir: &Path) -> Result<()> {
    let libs_dir = xcode_dir.join("Libraries");
    let swift_bridge = xcode_dir.join("Classes/UnityFramework/UnityFramework-Swift.h");
    if !libs_dir.is_dir() || !swift_bridge.is_file() {
        return Ok(());
    }
    let mut headers: BTreeSet<String> = BTreeSet::new();
    let mut stack = vec![libs_dir];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let is_modulemap = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("modulemap"));
            if !is_modulemap {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            let parent = path.parent().unwrap_or(xcode_dir);
            for line in content.lines() {
                let trimmed = line.trim();
                let Some(rest) = trimmed.strip_prefix("header ") else {
                    continue;
                };
                let rest = rest.trim();
                let Some(inner) = rest.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
                    continue;
                };
                if inner.is_empty()
                    || inner.starts_with('/')
                    || inner.contains("..")
                    || inner.contains('"')
                {
                    continue;
                }
                if parent.join(inner).is_file() {
                    headers.insert(inner.to_string());
                }
            }
        }
    }
    if headers.is_empty() {
        return Ok(());
    }
    let existing = fs::read_to_string(&swift_bridge)?;
    const MARKER: &str = "// Unbound: ObjC++ plugin modulemap header fallbacks";
    if existing.contains(MARKER) {
        return Ok(());
    }
    let anchor = "#if __has_include(<UnityFramework-Swift.h>)";
    if !existing.contains(anchor) {
        return Ok(());
    }
    let mut block = String::from(MARKER);
    block.push_str("\n#if !__has_feature(objc_modules)\n");
    for hdr in &headers {
        block.push_str(&format!(
            "#if __has_include(\"{hdr}\")\n#import \"{hdr}\"\n#endif\n"
        ));
    }
    block.push_str("#endif\n");
    block.push_str(anchor);
    let updated = existing.replacen(anchor, &block, 1);
    write_str_if_changed(&swift_bridge, &updated)?;
    Ok(())
}

/// Sanitizes a postprocessed `Unity-iPhone.xcodeproj/project.pbxproj`:
/// 1. Relocates postprocessor `.modulemap` files from `Libraries/<subpath>` into Unbound's
///    staged `Libraries/Plugins/<subpath>` directory when present, updates `project.pbxproj`
///    references, and forwards module-map headers into `UnityFramework-Swift.h` for ObjC++.
/// 2. Prunes bogus `System/Library/Frameworks/UnityFramework.framework` references in
///    single-target `Unity-iPhone` projects (where no separate `UnityFramework` target exists)
///    and prunes `.modulemap` entries from `PBXResourcesBuildPhase`.
/// 3. Remaps postprocessor `-force_load` entries pointing at Unity's `Libraries/<subpath>` layout
///    to Unbound's staged `Libraries/Plugins/<subpath>` layout when present, and prunes missing
///    (or on Simulator, device-only) `-force_load` entries in `OTHER_LDFLAGS`.
/// 4. On Apple Silicon iOS Simulator (`iphonesimulator`, `arm64`), unlinks postprocessor-added
///    device-only `.framework`/`.a`/`.dylib`/`.xcframework` entries from `PBXFrameworksBuildPhase`
///    and `PBXCopyFilesBuildPhase` while preserving `PBXFileReference` and `FRAMEWORK_SEARCH_PATHS`
///    so plugin `.m`/`.mm` headers still compile.
///
/// Returns the resolved binary file paths of all unlinked device-only postprocess items (empty on
/// `IosSdk::Device`) so weak Simulator stubs can be generated for their exported entries if needed.
/// Replaces occurrences of `old_rel` with `new_rel` in a `project.pbxproj` string only at
/// path/token boundaries so a prefix like `Libraries/Foo` never corrupts `Libraries/FooBar/...`.
pub(super) fn replace_pbx_path_prefix(raw: &mut String, old_rel: &str, new_rel: &str) -> bool {
    if old_rel.is_empty() || old_rel == new_rel || !raw.contains(old_rel) {
        return false;
    }
    let is_path_ident = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'/');
    let is_end_boundary = |b: u8| {
        matches!(
            b,
            b'/' | b'"' | b'\'' | b';' | b',' | b')' | b'}' | b' ' | b'\t' | b'\r' | b'\n'
        )
    };
    let bytes = raw.as_bytes();
    let needle = old_rel.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut cursor = 0usize;
    let mut replaced = false;
    while let Some(rel_idx) = raw[cursor..].find(old_rel) {
        let start = cursor + rel_idx;
        let end = start + needle.len();
        let ok_before = start == 0 || !is_path_ident(bytes[start - 1]);
        let ok_after = end == bytes.len() || is_end_boundary(bytes[end]);
        if ok_before && ok_after {
            out.push_str(&raw[cursor..start]);
            out.push_str(new_rel);
            cursor = end;
            replaced = true;
        } else {
            out.push_str(&raw[cursor..end]);
            cursor = end;
        }
    }
    if replaced {
        out.push_str(&raw[cursor..]);
        *raw = out;
    }
    replaced
}

pub(super) fn sanitize_postprocess_pbxproj(xcode_dir: &Path, sdk: IosSdk) -> Result<Vec<PathBuf>> {
    let pbxproj_path = xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj");
    let Ok(mut raw) = fs::read_to_string(&pbxproj_path) else {
        return Ok(Vec::new());
    };
    let mut changed = false;

    let mut modulemap_remaps = relocate_postprocess_modulemaps(xcode_dir)?;
    modulemap_remaps.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    for (old_rel, new_rel) in &modulemap_remaps {
        if replace_pbx_path_prefix(&mut raw, old_rel, new_rel) {
            changed = true;
        }
    }
    forward_plugin_modulemap_headers_to_swift_bridge(xcode_dir)?;

    let mut has_unity_framework_target = false;
    for_each_pbx_object(&raw, |_guid, block| {
        if block.contains("isa = PBXNativeTarget;")
            && extract_pbx_prop(block, "name") == Some("UnityFramework")
        {
            has_unity_framework_target = true;
        }
    });

    // 1. Identify PBXFileReference GUIDs to prune:
    //    - On single-target Unity-iPhone projects, bogus SDKROOT UnityFramework.framework refs
    //    - Any .modulemap file refs accidentally added to PBXResourcesBuildPhase
    //    - On Simulator, local device-only binaries inside xcode_dir.
    let mut pruned_fw_file_refs: BTreeSet<String> = BTreeSet::new();
    let mut modulemap_file_refs: BTreeSet<String> = BTreeSet::new();
    let mut skipped_binaries: Vec<PathBuf> = Vec::new();
    let mut pruned_fw_build_files: BTreeSet<String> = BTreeSet::new();
    let mut modulemap_res_build_files: BTreeSet<String> = BTreeSet::new();

    for_each_pbx_object(&raw, |guid, block| {
        if !block.contains("isa = PBXFileReference;") {
            return;
        }
        let Some(rel_path) = extract_pbx_prop(block, "path") else {
            return;
        };
        let source_tree = extract_pbx_prop(block, "sourceTree").unwrap_or("<group>");
        if !has_unity_framework_target
            && source_tree == "SDKROOT"
            && (rel_path == "System/Library/Frameworks/UnityFramework.framework"
                || extract_pbx_prop(block, "name") == Some("UnityFramework.framework"))
        {
            println!(
                "Pruning bogus SDKROOT UnityFramework.framework link entry in single-target Unity-iPhone project"
            );
            pruned_fw_file_refs.insert(guid.to_string());
            return;
        }
        if rel_path.to_ascii_lowercase().ends_with(".modulemap") {
            modulemap_file_refs.insert(guid.to_string());
        }
        if sdk != IosSdk::Simulator {
            return;
        }
        if matches!(
            source_tree,
            "SDKROOT" | "BUILT_PRODUCTS_DIR" | "DEVELOPER_DIR"
        ) {
            return;
        }
        if rel_path.starts_with("Pods/")
            || rel_path.starts_with("System/")
            || rel_path.starts_with("usr/")
            || rel_path.contains("libunbound_")
        {
            return;
        }
        let full_path = expand_xcode_path(xcode_dir, rel_path);
        let Some(kind) = plugin_kind_for_binary_path(&full_path) else {
            return;
        };
        if !full_path.exists() {
            return;
        }
        if !binary_supports_ios_simulator_arm64(&full_path, kind) {
            println!(
                "Skipping postprocess device-only iOS binary '{}' for iphonesimulator (arm64): no iOS Simulator arm64 slice",
                rel_path
            );
            pruned_fw_file_refs.insert(guid.to_string());
            push_skipped_sim_binary_paths(&full_path, kind, &mut skipped_binaries);
        }
    });

    // 2. Map those PBXFileReference GUIDs to PBXBuildFile GUIDs.
    if !pruned_fw_file_refs.is_empty() || !modulemap_file_refs.is_empty() {
        for_each_pbx_object(&raw, |bf_guid, block| {
            if !block.contains("isa = PBXBuildFile;") {
                return;
            }
            if let Some(fref_raw) = extract_pbx_prop(block, "fileRef") {
                let fref_guid = fref_raw.split_whitespace().next().unwrap_or(fref_raw);
                if pruned_fw_file_refs.contains(fref_guid) {
                    pruned_fw_build_files.insert(bf_guid.to_string());
                }
                if modulemap_file_refs.contains(fref_guid) {
                    modulemap_res_build_files.insert(bf_guid.to_string());
                }
            }
        });
    }

    // 3. Rewrite project.pbxproj: prune device-only / bogus UnityFramework PBXBuildFile entries
    //    from Frameworks and CopyFiles phases, prune .modulemap from Resources phase, and
    //    remap/prune `-force_load` flags from OTHER_LDFLAGS.
    let lines: Vec<&str> = raw.lines().collect();
    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());
    let mut in_other_ldflags = false;
    let mut in_prunable_phase = false;
    let mut in_resources_phase = false;
    let mut in_phase_files = false;
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.contains("isa = PBXFrameworksBuildPhase;")
            || trimmed.contains("isa = PBXCopyFilesBuildPhase;")
        {
            in_prunable_phase = true;
            in_resources_phase = false;
            in_phase_files = false;
        } else if trimmed.contains("isa = PBXResourcesBuildPhase;") {
            in_prunable_phase = false;
            in_resources_phase = true;
            in_phase_files = false;
        } else if in_prunable_phase || in_resources_phase {
            if trimmed == "files = (" {
                in_phase_files = true;
            } else if in_phase_files && trimmed == ");" {
                in_phase_files = false;
            } else if trimmed == "};" {
                in_prunable_phase = false;
                in_resources_phase = false;
                in_phase_files = false;
            } else if in_phase_files {
                if let Some(entry_tok) = trimmed.split_whitespace().next() {
                    let entry_guid = entry_tok.trim_end_matches(',');
                    if (in_prunable_phase && pruned_fw_build_files.contains(entry_guid))
                        || (in_resources_phase && modulemap_res_build_files.contains(entry_guid))
                    {
                        changed = true;
                        i += 1;
                        continue;
                    }
                }
            }
        }

        if trimmed == "OTHER_LDFLAGS = (" {
            in_other_ldflags = true;
            out_lines.push(line.to_string());
            i += 1;
            continue;
        }
        if in_other_ldflags {
            if trimmed == ");" {
                in_other_ldflags = false;
                out_lines.push(line.to_string());
                i += 1;
                continue;
            }
            let indent = &line[..line.len() - line.trim_start().len()];
            let trailing_comma = if trimmed.ends_with(',') { "," } else { "" };
            let tok = unquote_pbx_token(trimmed);
            if let Some(rest) = tok.strip_prefix("-force_load ") {
                match evaluate_force_load_entry(xcode_dir, rest, sdk) {
                    ForceLoadAction::Keep => {}
                    ForceLoadAction::Rewrite(rewritten) => {
                        println!(
                            "Remapped postprocess linker flag: -force_load {} -> {}",
                            rest.trim(),
                            rewritten
                        );
                        out_lines.push(format!(
                            "{indent}{}{trailing_comma}",
                            pbx_quote(&format!("-force_load {rewritten}"))
                        ));
                        changed = true;
                        i += 1;
                        continue;
                    }
                    ForceLoadAction::PruneMissing => {
                        println!(
                            "Removed missing postprocess linker flag: -force_load {}",
                            rest.trim()
                        );
                        changed = true;
                        i += 1;
                        continue;
                    }
                    ForceLoadAction::PruneDeviceOnly(resolved, kind) => {
                        println!(
                            "Removed device-only Simulator linker flag: -force_load {}",
                            rest.trim()
                        );
                        push_skipped_sim_binary_paths(&resolved, kind, &mut skipped_binaries);
                        changed = true;
                        i += 1;
                        continue;
                    }
                }
            }
            if let Some(rest) = tok.strip_prefix("-Wl,-force_load,") {
                match evaluate_force_load_entry(xcode_dir, rest, sdk) {
                    ForceLoadAction::Keep => {}
                    ForceLoadAction::Rewrite(rewritten) => {
                        println!(
                            "Remapped postprocess linker flag: -Wl,-force_load,{} -> {}",
                            rest.trim(),
                            rewritten
                        );
                        out_lines.push(format!(
                            "{indent}{}{trailing_comma}",
                            pbx_quote(&format!("-Wl,-force_load,{rewritten}"))
                        ));
                        changed = true;
                        i += 1;
                        continue;
                    }
                    ForceLoadAction::PruneMissing => {
                        println!(
                            "Removed missing postprocess linker flag: -Wl,-force_load,{}",
                            rest.trim()
                        );
                        changed = true;
                        i += 1;
                        continue;
                    }
                    ForceLoadAction::PruneDeviceOnly(resolved, kind) => {
                        println!(
                            "Removed device-only Simulator linker flag: -Wl,-force_load,{}",
                            rest.trim()
                        );
                        push_skipped_sim_binary_paths(&resolved, kind, &mut skipped_binaries);
                        changed = true;
                        i += 1;
                        continue;
                    }
                }
            }
            if tok == "-force_load" && i + 1 < lines.len() {
                let next_line = lines[i + 1];
                let next_trimmed = next_line.trim();
                if next_trimmed != ");" {
                    let next_indent = &next_line[..next_line.len() - next_line.trim_start().len()];
                    let next_comma = if next_trimmed.ends_with(',') { "," } else { "" };
                    let next_tok = unquote_pbx_token(next_trimmed);
                    match evaluate_force_load_entry(xcode_dir, next_tok, sdk) {
                        ForceLoadAction::Keep => {}
                        ForceLoadAction::Rewrite(rewritten) => {
                            println!(
                                "Remapped postprocess linker flag: -force_load {} -> {}",
                                next_tok.trim(),
                                rewritten
                            );
                            out_lines.push(line.to_string());
                            out_lines.push(format!(
                                "{next_indent}{}{next_comma}",
                                pbx_quote(&rewritten)
                            ));
                            changed = true;
                            i += 2;
                            continue;
                        }
                        ForceLoadAction::PruneMissing => {
                            println!(
                                "Removed missing postprocess linker flag: -force_load {}",
                                next_tok.trim()
                            );
                            changed = true;
                            i += 2;
                            continue;
                        }
                        ForceLoadAction::PruneDeviceOnly(resolved, kind) => {
                            println!(
                                "Removed device-only Simulator linker flag: -force_load {}",
                                next_tok.trim()
                            );
                            push_skipped_sim_binary_paths(&resolved, kind, &mut skipped_binaries);
                            changed = true;
                            i += 2;
                            continue;
                        }
                    }
                }
            }
        }

        out_lines.push(line.to_string());
        i += 1;
    }

    if changed {
        let mut updated = out_lines.join("\n");
        if raw.ends_with('\n') {
            updated.push('\n');
        }
        write_str_if_changed(&pbxproj_path, &updated)?;
    }

    Ok(skipped_binaries)
}

#[cfg(test)]
pub(super) fn sanitize_pbxproj_for_ios_simulator(xcode_dir: &Path) -> Result<Vec<PathBuf>> {
    sanitize_postprocess_pbxproj(xcode_dir, IosSdk::Simulator)
}

/// Returns `true` when any `OTHER_LDFLAGS` entry in `project.pbxproj` enables `-all_load`.
pub(super) fn pbxproj_has_all_load(raw: &str) -> bool {
    let mut in_other_ldflags = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == "OTHER_LDFLAGS = (" {
            in_other_ldflags = true;
            continue;
        }
        if in_other_ldflags {
            if trimmed == ");" {
                in_other_ldflags = false;
                continue;
            }
            let tok = unquote_pbx_token(trimmed);
            if tok
                .split_whitespace()
                .any(|t| t == "-all_load" || t == "-Wl,-all_load")
            {
                return true;
            }
        } else if let Some(rest) = trimmed.strip_prefix("OTHER_LDFLAGS = ") {
            let val = unquote_pbx_token(rest.trim_end_matches(';'));
            if val
                .split_whitespace()
                .any(|t| t == "-all_load" || t == "-Wl,-all_load")
            {
                return true;
            }
        }
    }
    false
}

/// Deduplicates overlapping object members inside staged plugin static archives (`Libraries/Plugins/**/*.a`)
/// when a postprocessor adds `-all_load` to `OTHER_LDFLAGS` (single-target Xcode projects apply
/// `-all_load` to every linked static archive, which otherwise fails on upstream archives containing
/// duplicate `.o` members).
pub(super) fn deduplicate_staged_plugin_archives_for_all_load(xcode_dir: &Path) -> Result<usize> {
    let plugins_dir = xcode_dir.join("Libraries/Plugins");
    if !plugins_dir.is_dir() {
        return Ok(0);
    }
    let mut total_removed = 0usize;
    for entry in WalkDir::new(&plugins_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_static_lib = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("a"));
        if !is_static_lib {
            continue;
        }
        let removed = deduplicate_archive_members(path)?;
        if removed > 0 {
            println!(
                "Deduplicated {removed} overlapping object member(s) in {} (-all_load safe)",
                path.strip_prefix(xcode_dir).unwrap_or(path).display()
            );
            total_removed += removed;
        }
    }
    Ok(total_removed)
}
