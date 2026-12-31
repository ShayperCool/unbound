//! Unity's YAML text serialization: scenes, prefabs, assets, `.meta` files and settings.
mod parse;
pub mod reads;
mod value;

pub use value::{Guid, Map, ObjectRef, Value, parse_float, to_lower_hex};

use anyhow::{Context, Result};
use rayon::prelude::*;

/// One `--- !u!<classID> &<fileID>` document.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub class_id: i32,
    pub file_id: i64,
    /// A prefab instance's object listed only so that others can reference it.
    pub stripped: bool,
    /// `GameObject`, `MonoBehaviour`, ...: the single top-level key.
    pub type_name: String,
    pub body: Value,
}

impl Document {
    /// Releases excess heap capacity held by `type_name` and `body`.
    pub fn shrink_to_fit(&mut self) {
        self.type_name.shrink_to_fit();
        self.body.shrink_to_fit();
    }
}

/// Parses a plain YAML block (a `.meta` file, `manifest`-like text without document headers).
pub fn parse_value(text: &str) -> Result<Value> {
    let mut parser = parse::Parser::new(text, 0, false);
    parser.parse_block(0)
}

/// Applies minimal per-object YAML field patches (keyed by `file_id`) onto flattened `Document`
/// bodies, leaving all untouched keys and documents intact. Returns the number of objects patched.
pub fn apply_field_patches(docs: &mut [Document], patches: &[(i64, String)]) -> Result<usize> {
    if patches.is_empty() {
        return Ok(0);
    }
    let mut by_file_id: std::collections::HashMap<i64, usize> =
        std::collections::HashMap::with_capacity(docs.len());
    for (idx, doc) in docs.iter().enumerate() {
        if !doc.stripped {
            by_file_id.entry(doc.file_id).or_insert(idx);
        }
    }

    let mut patched_objects = 0usize;
    for (file_id, fields_yaml) in patches {
        let Some(&doc_idx) = by_file_id.get(file_id) else {
            continue;
        };
        let parsed = parse_value(fields_yaml)
            .with_context(|| format!("parsing validated field patch for fileID {file_id}"))?;
        let Value::Map(patch_map) = parsed else {
            continue;
        };
        let Value::Map(ref mut body_map) = docs[doc_idx].body else {
            continue;
        };
        let mut applied_any = false;
        for (key, value) in patch_map.iter() {
            body_map.insert(key, value.clone());
            applied_any = true;
        }
        if applied_any {
            patched_objects += 1;
        }
    }
    Ok(patched_objects)
}

/// Whether `line` is a version-control merge conflict marker (`<<<<<<<`, `=======`, `>>>>>>>`,
/// or `|||||||`, 7 or more repeated marker characters at column 0 followed by whitespace or EOL).
pub fn is_conflict_marker_line(line: &str) -> bool {
    let bytes = line.trim_end_matches(['\r', '\n']).as_bytes();
    if bytes.len() < 7 {
        return false;
    }
    let ch = bytes[0];
    if !matches!(ch, b'<' | b'=' | b'>' | b'|') {
        return false;
    }
    let run = bytes.iter().take_while(|&&b| b == ch).count();
    if run < 7 {
        return false;
    }
    matches!(bytes.get(run), None | Some(b' ' | b'\t'))
}

/// Parses a Unity `.meta` file, recovering when version-control conflict markers prevent YAML
/// parsing (matches the Unity 6000.0.71f1 Editor, `tests/projects/metayamlresilience`).
///
/// Valid `.meta` files take the fast path (`parse_value`) with zero extra work. When YAML parsing
/// fails on a file containing merge conflict markers and a valid 32-hex `guid:` line:
/// - If the conflict occurs before any top-level `*Importer:` section, recovers a guid-only map
///   (`fileFormatVersion` + `guid`), matching Unity's GUID string-matching fallback.
/// - If a top-level `*Importer:` section appeared before the first conflict marker, keeps an
///   empty section for that importer so it uses its default settings rather than guid-only ones.
/// - Non-conflict YAML syntax errors (such as unclosed flow collections) still return `Err`.
pub fn parse_meta_value(text: &str) -> Result<Value> {
    parse_meta_value_with_recovery(text).map(|(value, _)| value)
}

/// Like [`parse_meta_value`], also reporting whether conflict-marker fallback recovery was used.
pub fn parse_meta_value_with_recovery(text: &str) -> Result<(Value, bool)> {
    match parse_value(text) {
        Ok(value) => Ok((value, false)),
        Err(err) => {
            let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
            let Some(conflict_offset) = first_conflict_marker_offset(clean) else {
                return Err(err);
            };
            let Some(guid) = extract_meta_guid(clean) else {
                return Err(err);
            };
            let prefix = &clean[..conflict_offset];
            let format_version = prefix
                .lines()
                .find_map(|line| line.strip_prefix("fileFormatVersion:"))
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "2".to_string());
            let mut map = Map::default();
            map.insert("fileFormatVersion", Value::Scalar(format_version));
            map.insert("guid", Value::Scalar(guid));
            if let Some(importer) = top_level_importer_section(prefix) {
                map.insert(&importer, Value::Map(Map::default()));
            }
            Ok((Value::Map(map), true))
        }
    }
}

fn first_conflict_marker_offset(text: &str) -> Option<usize> {
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        if is_conflict_marker_line(raw) {
            return Some(offset);
        }
        offset += raw.len();
    }
    None
}

fn extract_meta_guid(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let value = line.strip_prefix("guid:")?.trim();
        (value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| value.to_ascii_lowercase())
    })
}

fn top_level_importer_section(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let trimmed = line.trim_end_matches('\r');
        let key = trimmed.strip_suffix(':')?;
        (!key.starts_with([' ', '\t']) && key.ends_with("Importer")).then(|| key.to_string())
    })
}

/// Parses a tagged multi-document file. Documents are parsed in parallel.
pub fn parse_documents(text: &str) -> Result<Vec<Document>> {
    parse_documents_with(text, false)
}

fn parse_documents_with(text: &str, tag_manager_strings: bool) -> Result<Vec<Document>> {
    if tag_manager_strings {
        let mut parser = parse::Parser::new(text, 0, true);
        let mut documents = Vec::new();
        while let Some((header, line)) = parser.next_document_header() {
            let Some(ids @ (78, _)) = parse::tag_manager_header(header) else {
                continue;
            };
            let mut document = if parser.at_tag_manager_body() {
                parse_document(header, &mut parser, Some(ids))
                    .with_context(|| format!("in document `{header}` (line {line})"))?
            } else {
                // A tagged boundary can recover an object whose settings body is absent.
                Document {
                    class_id: ids.0,
                    file_id: ids.1,
                    stripped: false,
                    type_name: "TagManager".into(),
                    body: Value::Null,
                }
            };
            if let Some(sorting) = document
                .body
                .as_map_mut()
                .and_then(|body| body.get_mut("m_SortingLayers"))
            {
                normalize_tag_manager_sorting(sorting);
            }
            documents.push(document);
        }
        return Ok(documents);
    }
    let mut chunks = Vec::new();
    let mut offset = 0;
    let mut line = 0;
    let mut header: Option<(&str, usize, usize)> = None;
    for raw in text.split_inclusive('\n') {
        if raw.starts_with("--- ") {
            if let Some((h, start, first_line)) = header {
                chunks.push((h, &text[start..offset], first_line));
            }
            header = Some((raw.trim_end(), offset + raw.len(), line + 1));
        }
        offset += raw.len();
        line += 1;
    }
    if let Some((h, start, first_line)) = header {
        chunks.push((h, &text[start..], first_line));
    }
    chunks
        .into_par_iter()
        .map(|(header, body, first_line)| {
            let mut parser = parse::Parser::new(body, first_line, false);
            parse_document(header, &mut parser, None)
                .with_context(|| format!("in document `{header}` (line {first_line})"))
        })
        .collect()
}

fn normalize_tag_manager_sorting(sorting: &mut Value) {
    // A mapping in this array field supplies its values in source order, just like sequence items.
    let entries = match sorting {
        Value::Seq(entries) => std::mem::take(entries),
        Value::Map(map) => std::mem::take(&mut map.0)
            .into_iter()
            .map(|(_, value)| value)
            .collect(),
        _ => return,
    };
    let mut layers = Vec::with_capacity(entries.len());
    let mut has_default = false;
    for (index, entry) in entries.into_iter().enumerate() {
        let mut layer = match entry {
            Value::Map(map) => map,
            _ => Map::default(),
        };
        let (name, default_id) = if index == 0 { ("Default", 0) } else { ("", 1) };
        if layer.get("name").is_none() {
            layer.insert("name", Value::Scalar(name.into()));
        }
        let id = layer.get("uniqueID").map_or(default_id, |field| {
            field
                .as_str()
                .and_then(|text| {
                    parse::decimal_prefix(
                        text.trim_start_matches(|c: char| c.is_ascii_whitespace()),
                    )
                })
                .and_then(|(prefix, _)| prefix.parse::<i64>().ok())
                .unwrap_or(0) as u32
        });
        layer.insert("uniqueID", Value::Scalar(id.to_string()));
        has_default |= id == 0;
        layers.push(Value::Map(layer));
    }
    if !has_default {
        layers.insert(
            0,
            Value::Map(
                vec![
                    ("name".into(), Value::Scalar("Default".into())),
                    ("uniqueID".into(), Value::Scalar("0".into())),
                ]
                .into(),
            ),
        );
    }
    *sorting = Value::Seq(layers);
}

fn parse_document(
    header: &str,
    parser: &mut parse::Parser<'_>,
    settings_ids: Option<(i32, i64)>,
) -> Result<Document> {
    // `--- !u!1 &123 stripped`
    let (mut class_id, mut file_id) = settings_ids.unwrap_or_default();
    let mut stripped = false;
    for part in header.split_whitespace().skip(1) {
        if part == "stripped" {
            stripped = true;
        } else if settings_ids.is_none() {
            if let Some(id) = part.strip_prefix("!u!") {
                class_id = id.parse().context("class id")?;
            } else if let Some(id) = part.strip_prefix('&') {
                file_id = id.parse().context("file id")?;
            }
        }
    }
    let (type_name, body) = if settings_ids.is_some() {
        ("TagManager".into(), parser.parse_tag_manager_body()?)
    } else {
        match parser.parse_block(0)? {
            Value::Map(mut map) if !map.is_empty() => map.0.swap_remove(0),
            _ => (String::new(), Value::Null),
        }
    };
    Ok(Document {
        class_id,
        file_id,
        stripped,
        type_name,
        body,
    })
}

#[cfg(test)]
mod tests;
