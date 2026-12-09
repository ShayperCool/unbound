//! The binary encoding the managed engine decodes (`YBinary` in UnityEngine.CoreModule):
//!
//! ```text
//! file  := "UYB2" u32:string_count str* u32:doc_count doc*
//! doc   := i32:classId i64:fileId u8:stripped u32:typeName_idx value
//! value := u8:0 (null)
//!        | u8:1 u32:str_idx (interned scalar)
//!        | u8:2 u32:n value*
//!        | u8:3 u32:n (u32:key_idx value)*
//!        | u8:4 u32:length utf8 (inline scalar)
//! str   := u32:length utf8
//! ```
//! Little endian. All type names, map keys, and scalars up to [`INTERN_MAX_BYTES`] bytes are
//! interned once in the leading string table so repeated YAML keys (`fileID`, `guid`, `x`, `y`,
//! ...) and short values are encoded and decoded once per buffer.
use std::collections::HashMap;
use unbound_yaml::{Document, Value};

/// Magic header of the `YBinary` wire format (`encode_documents`).
pub const BINARY_MAGIC: &[u8; 4] = b"UYB2";
/// Bump whenever the `YBinary` encoding layout changes so cached encoded documents invalidate.
pub const BINARY_FORMAT_VERSION: u32 = 2;
/// Maximum byte length of a scalar value interned in the `UYB2` string table.
const INTERN_MAX_BYTES: usize = 64;

struct StringTable<'a> {
    index: HashMap<&'a str, u32>,
    strings: Vec<&'a str>,
    total_bytes: usize,
}

impl<'a> StringTable<'a> {
    fn new() -> Self {
        Self {
            index: HashMap::with_capacity(256),
            strings: Vec::with_capacity(256),
            total_bytes: 0,
        }
    }

    fn intern(&mut self, s: &'a str) -> u32 {
        if let Some(&id) = self.index.get(s) {
            return id;
        }
        let id = self.strings.len() as u32;
        self.strings.push(s);
        self.index.insert(s, id);
        self.total_bytes += 4 + s.len();
        id
    }
}

pub fn encode_documents(docs: &[Document]) -> Vec<u8> {
    let mut table = StringTable::new();
    let mut body = Vec::with_capacity(docs.len() * 128);
    for doc in docs {
        body.extend_from_slice(&doc.class_id.to_le_bytes());
        body.extend_from_slice(&doc.file_id.to_le_bytes());
        body.push(doc.stripped as u8);
        let type_idx = table.intern(&doc.type_name);
        body.extend_from_slice(&type_idx.to_le_bytes());
        value_indexed(&mut body, &doc.body, &mut table);
    }
    let mut out = Vec::with_capacity(12 + table.total_bytes + body.len());
    out.extend_from_slice(BINARY_MAGIC);
    out.extend_from_slice(&(table.strings.len() as u32).to_le_bytes());
    for s in &table.strings {
        string(&mut out, s);
    }
    out.extend_from_slice(&(docs.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

pub fn encode_value(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    value(&mut out, v);
    out
}

fn string(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn value_indexed<'a>(out: &mut Vec<u8>, v: &'a Value, table: &mut StringTable<'a>) {
    match v {
        Value::Null => out.push(0),
        Value::Scalar(s) => {
            if s.len() <= INTERN_MAX_BYTES {
                out.push(1);
                let idx = table.intern(s);
                out.extend_from_slice(&idx.to_le_bytes());
            } else {
                out.push(4);
                string(out, s);
            }
        }
        Value::Seq(items) => {
            out.push(2);
            out.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for item in items {
                value_indexed(out, item, table);
            }
        }
        Value::Map(map) => {
            out.push(3);
            out.extend_from_slice(&(map.len() as u32).to_le_bytes());
            for (k, item) in map.iter() {
                let key_idx = table.intern(k);
                out.extend_from_slice(&key_idx.to_le_bytes());
                value_indexed(out, item, table);
            }
        }
    }
}

fn value(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Null => out.push(0),
        Value::Scalar(s) => {
            out.push(1);
            string(out, s);
        }
        Value::Seq(items) => {
            out.push(2);
            out.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for item in items {
                value(out, item);
            }
        }
        Value::Map(map) => {
            out.push(3);
            out.extend_from_slice(&(map.len() as u32).to_le_bytes());
            for (k, item) in map.iter() {
                string(out, k);
                value(out, item);
            }
        }
    }
}
