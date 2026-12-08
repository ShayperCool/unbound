//! Unity's YAML text serialization: scenes, prefabs, assets, `.meta` files and settings.
mod parse;
pub mod reads;
mod value;

pub use value::{Guid, Map, ObjectRef, Value, parse_float};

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
