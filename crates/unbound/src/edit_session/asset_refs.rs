use super::EditSession;
use serde_json::{Value, json};
use std::path::PathBuf;
use unbound_mcp::ToolOutput;

impl EditSession {
    pub(super) fn handle_script_create(&mut self, args: &Value) -> ToolOutput {
        let should_compile = args
            .get("compile")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let reload = args.get("reload").and_then(|v| v.as_bool()).unwrap_or(true);

        let mut out = self.exec_managed_tool("script_create", args);
        if should_compile {
            if let ToolOutput::Json(Value::Object(ref mut map)) = out {
                let compile_out = self.run_compile_and_reload(reload, true);
                match compile_out {
                    ToolOutput::Json(val) => {
                        let ok = val
                            .get("errorCount")
                            .and_then(|v| v.as_u64())
                            .is_some_and(|n| n == 0);
                        map.insert("compiled".into(), Value::Bool(ok));
                        map.insert("compile".into(), val);
                    }
                    ToolOutput::Error {
                        code,
                        message,
                        details,
                        ..
                    } => {
                        map.insert("compiled".into(), Value::Bool(false));
                        map.insert(
                            "compile".into(),
                            json!({
                                "error": {
                                    "code": code,
                                    "message": message,
                                    "details": details,
                                }
                            }),
                        );
                    }
                    ToolOutput::Image { .. } => {}
                }
            }
        }
        out
    }

    pub(super) fn handle_asset_references_find(&self, args: &Value) -> ToolOutput {
        let phase = self.mcp.shared().phase().as_str().to_string();
        let make_err = |code: &str, msg: String| ToolOutput::Error {
            code: code.into(),
            message: msg,
            stack_trace: None,
            phase: phase.clone(),
            details: None,
        };

        let mut target_path = match args.get("path") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                let norm = s.replace('\\', "/").trim_end_matches('/').to_string();
                if norm.is_empty() { None } else { Some(norm) }
            }
            Some(_) => {
                return make_err(
                    "invalid_argument",
                    "Parameter 'path' must be a string.".into(),
                );
            }
        };
        let mut target_guid = match args.get("guid") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                let trimmed = s.trim().to_ascii_lowercase();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            }
            Some(_) => {
                return make_err(
                    "invalid_argument",
                    "Parameter 'guid' must be a string.".into(),
                );
            }
        };

        if let Some(ref g) = target_guid {
            if !is_hex32(g) {
                return make_err(
                    "invalid_argument",
                    format!("guid must be a 32-character hex string, got '{g}'."),
                );
            }
        }

        if let Some(ref p) = target_path {
            if p.is_empty()
                || p.contains("..")
                || p.starts_with('/')
                || (!p.starts_with("Assets/") && !p.starts_with("Packages/"))
            {
                return make_err(
                    "invalid_argument",
                    format!("Asset path '{p}' must be a relative path under Assets/ or Packages/."),
                );
            }
            let from_meta = read_meta_guid(&self.project_root.join(format!("{p}.meta")));
            if let (Some(g), Some(mg)) = (&target_guid, &from_meta) {
                if !g.eq_ignore_ascii_case(mg) {
                    return make_err(
                        "invalid_argument",
                        format!("Conflicting 'path' ('{p}', GUID '{mg}') and 'guid' ('{g}')."),
                    );
                }
            }
            if target_guid.is_none() {
                target_guid = from_meta;
            }
        } else if let Some(ref g) = target_guid {
            target_path =
                find_asset_path_by_guid(&self.project_root.join("Assets"), &self.project_root, g)
                    .or_else(|| {
                        find_asset_path_by_guid(
                            &self.project_root.join("Packages"),
                            &self.project_root,
                            g,
                        )
                    });
        } else {
            return make_err(
                "invalid_argument",
                "Provide 'path' or 'guid' to asset_references_find.".into(),
            );
        }

        let Some(target_guid) = target_guid else {
            return make_err(
                "not_found",
                format!(
                    "Could not resolve a GUID for asset '{}'.",
                    target_path.as_deref().unwrap_or("")
                ),
            );
        };

        let folder = match args.get("folder") {
            None | Some(Value::Null) => "Assets".to_string(),
            Some(Value::String(s)) => s.replace('\\', "/").trim_end_matches('/').to_string(),
            Some(_) => {
                return make_err(
                    "invalid_argument",
                    "Parameter 'folder' must be a string.".into(),
                );
            }
        };
        if (folder != "Assets" && !folder.starts_with("Assets/")) || folder.contains("..") {
            return make_err(
                "invalid_argument",
                format!(
                    "'folder' must be 'Assets' or a subfolder under 'Assets/', got '{folder}'."
                ),
            );
        }

        let include_meta = match args.get("includeMeta") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return make_err(
                    "invalid_argument",
                    "Parameter 'includeMeta' must be a boolean.".into(),
                );
            }
        };
        let max_results = match args.get("maxResults") {
            None | Some(Value::Null) => 500,
            Some(Value::Number(num)) => match num.as_i64() {
                Some(n) if (1..=5000).contains(&n) => n as usize,
                Some(n) => {
                    return make_err(
                        "invalid_argument",
                        format!("maxResults must be in [1, 5000], got {n}."),
                    );
                }
                None => {
                    return make_err(
                        "invalid_argument",
                        "Parameter 'maxResults' must be an integer.".into(),
                    );
                }
            },
            Some(_) => {
                return make_err(
                    "invalid_argument",
                    "Parameter 'maxResults' must be an integer.".into(),
                );
            }
        };
        let max_scan_files = match args.get("maxScanFiles") {
            None | Some(Value::Null) => 50_000,
            Some(Value::Number(num)) => match num.as_i64() {
                Some(n) if (1..=100_000).contains(&n) => n as usize,
                Some(n) => {
                    return make_err(
                        "invalid_argument",
                        format!("maxScanFiles must be in [1, 100000], got {n}."),
                    );
                }
                None => {
                    return make_err(
                        "invalid_argument",
                        "Parameter 'maxScanFiles' must be an integer.".into(),
                    );
                }
            },
            Some(_) => {
                return make_err(
                    "invalid_argument",
                    "Parameter 'maxScanFiles' must be an integer.".into(),
                );
            }
        };

        let custom_exts: Option<Vec<String>> = if let Some(ext_val) = args.get("extensions") {
            if ext_val.is_null() {
                None
            } else if let Some(arr) = ext_val.as_array() {
                let mut exts = Vec::with_capacity(arr.len());
                for item in arr {
                    let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        return make_err(
                            "invalid_argument",
                            "Each element of 'extensions' must be a non-empty string.".into(),
                        );
                    };
                    let norm = if s.starts_with('.') {
                        s.to_ascii_lowercase()
                    } else {
                        format!(".{}", s.to_ascii_lowercase())
                    };
                    exts.push(norm);
                }
                Some(exts)
            } else {
                return make_err(
                    "type_mismatch",
                    "'extensions' must be an array of file extensions.".into(),
                );
            }
        } else {
            None
        };

        let search_root = self.project_root.join(&folder);
        let mut references = Vec::new();
        let mut scanned_files: usize = 0;
        let mut truncated = false;

        if search_root.is_dir() {
            let files = collect_sorted_files(&search_root);
            let target_guid_bytes = target_guid.as_bytes();
            for full_path in files {
                let is_meta_file = full_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("meta"));
                if is_meta_file {
                    continue;
                }
                if scanned_files >= max_scan_files {
                    truncated = true;
                    break;
                }

                let ext = full_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| format!(".{}", e.to_ascii_lowercase()))
                    .unwrap_or_default();

                let check_content = match &custom_exts {
                    Some(list) => list.is_empty() || list.iter().any(|e| e == &ext),
                    None => is_default_ref_scan_ext(&ext),
                };
                let meta_path = PathBuf::from(format!("{}.meta", full_path.display()));
                let check_meta = include_meta && meta_path.is_file();
                if !check_content && !check_meta {
                    continue;
                }

                scanned_files += 1;
                let rel = full_path
                    .strip_prefix(&self.project_root)
                    .unwrap_or(&full_path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if target_path
                    .as_deref()
                    .is_some_and(|tp| tp.eq_ignore_ascii_case(&rel))
                {
                    continue;
                }

                let direct_matches = if check_content {
                    count_guid_refs_in_file(&full_path, target_guid_bytes, false)
                } else {
                    0
                };
                let meta_matches = if direct_matches == 0 && check_meta {
                    count_guid_refs_in_file(&meta_path, target_guid_bytes, true)
                } else {
                    0
                };
                let total_matches = direct_matches + meta_matches;
                if total_matches == 0 {
                    continue;
                }

                if references.len() >= max_results {
                    truncated = true;
                    break;
                }

                let ref_guid = read_meta_guid(&meta_path).unwrap_or_default();
                references.push(json!({
                    "path": rel,
                    "guid": ref_guid,
                    "extension": ext,
                    "type": guess_asset_type_from_ext(&ext),
                    "matchCount": total_matches,
                    "viaMeta": direct_matches == 0 && meta_matches > 0,
                }));
            }
        }

        ToolOutput::Json(json!({
            "targetPath": target_path,
            "targetGuid": target_guid,
            "folder": folder,
            "count": references.len(),
            "scannedFiles": scanned_files,
            "truncated": truncated,
            "references": references,
        }))
    }
}

fn is_hex32(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_meta_guid(meta_path: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(meta_path).ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("guid:") {
            let g = rest.trim();
            if is_hex32(g) {
                return Some(g.to_ascii_lowercase());
            }
            break;
        }
    }
    None
}

fn find_asset_path_by_guid(
    assets_root: &std::path::Path,
    project_root: &std::path::Path,
    target_guid: &str,
) -> Option<String> {
    if !assets_root.is_dir() {
        return None;
    }
    for file in collect_sorted_files(assets_root) {
        if file
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("meta"))
        {
            if let Some(g) = read_meta_guid(&file) {
                if g.eq_ignore_ascii_case(target_guid) {
                    let s = file.to_string_lossy();
                    let asset_full = s.strip_suffix(".meta").unwrap_or(&s);
                    let rel = std::path::Path::new(asset_full)
                        .strip_prefix(project_root)
                        .unwrap_or(std::path::Path::new(asset_full))
                        .to_string_lossy()
                        .replace('\\', "/");
                    return Some(rel);
                }
            }
        }
    }
    None
}

fn collect_sorted_files(root: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files = Vec::new();
        let mut subdirs = Vec::new();
        for entry in rd.flatten() {
            let p = entry.path();
            if let Ok(ft) = entry.file_type() {
                if ft.is_dir() {
                    subdirs.push(p);
                } else if ft.is_file() {
                    files.push(p);
                }
            }
        }
        files.sort();
        subdirs.sort();
        out.extend(files);
        for d in subdirs.into_iter().rev() {
            stack.push(d);
        }
    }
    out
}

fn is_default_ref_scan_ext(ext: &str) -> bool {
    matches!(
        ext,
        ".unity"
            | ".prefab"
            | ".mat"
            | ".asset"
            | ".controller"
            | ".overridecontroller"
            | ".anim"
            | ".terrainlayer"
            | ".spriteatlas"
            | ".spriteatlasv2"
            | ".physicmaterial"
            | ".physicsmaterial"
            | ".physicsmaterial2d"
            | ".rendertexture"
            | ".lighting"
            | ".playable"
            | ".mixer"
            | ".mask"
            | ".guiskin"
            | ".fontsettings"
            | ".flare"
            | ".preset"
            | ".signal"
            | ".inputactions"
    )
}

fn guess_asset_type_from_ext(ext: &str) -> &'static str {
    match ext {
        ".unity" => "SceneAsset",
        ".prefab" => "GameObject",
        ".mat" => "Material",
        ".cs" => "MonoScript",
        ".shader" => "Shader",
        ".anim" => "AnimationClip",
        ".controller" => "AnimatorController",
        ".terrainlayer" => "TerrainLayer",
        ".spriteatlas" | ".spriteatlasv2" => "SpriteAtlas",
        ".physicmaterial" | ".physicsmaterial" => "PhysicsMaterial",
        ".physicsmaterial2d" => "PhysicsMaterial2D",
        ".wav" | ".ogg" | ".mp3" | ".aiff" | ".flac" => "AudioClip",
        ".png" | ".jpg" | ".jpeg" | ".tga" | ".psd" | ".exr" => "Texture2D",
        ".fbx" | ".obj" | ".dae" => "GameObject",
        _ => "Object",
    }
}

fn count_guid_refs_in_file(
    path: &std::path::Path,
    target_guid_lower: &[u8],
    is_meta: bool,
) -> usize {
    if target_guid_lower.len() != 32 {
        return 0;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return 0;
    };
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    if !is_meta {
        let is_inputactions = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("inputactions"));
        if !is_inputactions && !slice.starts_with(b"%YAML") {
            return 0;
        }
    }
    if slice.len() < 37 {
        return 0;
    }

    // Fast single-pass ASCII scan for `guid:\s*<32-hex>` matching target_guid_lower.
    let mut count = 0usize;
    let mut i = 0usize;
    let len = slice.len();
    while i + 5 <= len {
        if (slice[i] == b'g' || slice[i] == b'G')
            && (slice[i + 1] == b'u' || slice[i + 1] == b'U')
            && (slice[i + 2] == b'i' || slice[i + 2] == b'I')
            && (slice[i + 3] == b'd' || slice[i + 3] == b'D')
            && slice[i + 4] == b':'
        {
            let at_line_start = i == 0 || slice[i - 1] == b'\n';
            let prev_is_word =
                i > 0 && (slice[i - 1].is_ascii_alphanumeric() || slice[i - 1] == b'_');
            if !prev_is_word && !(is_meta && at_line_start) {
                let mut j = i + 5;
                while j < len && (slice[j] == b' ' || slice[j] == b'\t') {
                    j += 1;
                }
                if j + 32 <= len {
                    let after_ok = j + 32 == len
                        || !(slice[j + 32].is_ascii_alphanumeric() || slice[j + 32] == b'_');
                    if after_ok
                        && slice[j..j + 32]
                            .iter()
                            .zip(target_guid_lower.iter())
                            .all(|(a, b)| a.to_ascii_lowercase() == *b)
                    {
                        count += 1;
                        i = j + 32;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    count
}
