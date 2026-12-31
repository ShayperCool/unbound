//! The tree a Unity YAML document reads into. Scalars stay text: their type is only known to the
//! reader of a field (the engine or the game's serialized class).
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum Value {
    #[default]
    Null,
    Scalar(String),
    Seq(Vec<Value>),
    Map(Map),
    /// Raw binary payload (e.g. decoded AssetBundle `TypelessData` / `ByteArray` / texture pixels /
    /// mesh vertex streams) kept un-hexed until serialization so large blobs never incur 2x hex
    /// string inflation. Kept at the end of the enum so existing postcard/serde discriminant tags
    /// for `Null`/`Scalar`/`Seq`/`Map` stay unchanged. Encodes as `TAG_RAW_BYTES` in `UYB3`/`UYB2`.
    Bytes(Vec<u8>),
}

impl Value {
    /// The heap bytes this value holds (strings, byte buffers, vectors), roughly: for memory accounting.
    pub fn heap_size(&self) -> usize {
        match self {
            Value::Null => 0,
            Value::Scalar(s) => s.capacity(),
            Value::Bytes(b) => b.capacity(),
            Value::Seq(items) => {
                items.capacity() * std::mem::size_of::<Value>()
                    + items.iter().map(Value::heap_size).sum::<usize>()
            }
            Value::Map(map) => {
                map.0.capacity() * std::mem::size_of::<(String, Value)>()
                    + map
                        .0
                        .iter()
                        .map(|(k, v)| k.capacity() + v.heap_size())
                        .sum::<usize>()
            }
        }
    }
    /// Releases excess capacity held by strings, byte buffers, sequences, and maps across this tree.
    pub fn shrink_to_fit(&mut self) {
        match self {
            Value::Null => {}
            Value::Scalar(s) => s.shrink_to_fit(),
            Value::Bytes(b) => b.shrink_to_fit(),
            Value::Seq(items) => {
                items.shrink_to_fit();
                for item in items {
                    item.shrink_to_fit();
                }
            }
            Value::Map(map) => {
                map.0.shrink_to_fit();
                for (k, v) in &mut map.0 {
                    k.shrink_to_fit();
                    v.shrink_to_fit();
                }
            }
        }
    }
}

/// A mapping in source order. Unity mappings are small; a linear scan beats hashing.
/// `TrackedMap` is boxed so ordinary untracked maps keep `Value` compact (40 bytes instead of 64).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Map(
    pub Vec<(String, Value)>,
    #[serde(skip)] pub(crate) Option<Box<crate::reads::TrackedMap>>,
);

impl From<Vec<(String, Value)>> for Map {
    fn from(entries: Vec<(String, Value)>) -> Self {
        Self(entries, None)
    }
}

impl PartialEq for Map {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Map {
    pub fn get(&self, key: &str) -> Option<&Value> {
        let value = self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)?;
        if let Some(reads) = &self.1 {
            reads.note(key);
        }
        Some(value)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.0.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Sets `key`, keeping its position when it exists and appending it otherwise.
    pub fn insert(&mut self, key: &str, value: Value) {
        match self.get_mut(key) {
            Some(slot) => *slot = value,
            None => self.0.push((key.to_string(), value)),
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        if let Some(reads) = &self.1 {
            reads.note(key);
        }
        let index = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(index).1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.0.iter().map(|(k, v)| {
            if let Some(reads) = &self.1 {
                reads.note(k);
            }
            (k.as_str(), v)
        })
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// `{fileID: 123, guid: abc, type: 3}`: a reference to an object, local when `guid` is empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ObjectRef {
    pub file_id: i64,
    pub guid: Guid,
    pub kind: i32,
}

impl ObjectRef {
    pub fn is_null(&self) -> bool {
        self.file_id == 0
    }

    pub fn is_local(&self) -> bool {
        self.guid.is_zero()
    }
}

/// A 128-bit asset GUID as Unity writes it: 32 lowercase hex digits.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
pub struct Guid(pub u128);

impl Guid {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.len() != 32 {
            return None;
        }
        u128::from_str_radix(text, 16).ok().map(Guid)
    }

    pub fn is_zero(&self) -> bool {
        self.0 == 0
    }
}

impl std::fmt::Display for Guid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Scalar(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&Map> {
        match self {
            Value::Map(m) => Some(m),
            _ => None,
        }
    }

    pub fn as_map_mut(&mut self) -> Option<&mut Map> {
        match self {
            Value::Map(m) => Some(m),
            _ => None,
        }
    }

    pub fn as_seq(&self) -> Option<&[Value]> {
        match self {
            Value::Seq(s) => Some(s),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_map()?.get(key)
    }

    /// Follows a dotted path of keys: `m_LocalPosition.x`.
    pub fn path(&self, path: &str) -> Option<&Value> {
        path.split('.').try_fold(self, |value, key| value.get(key))
    }

    pub fn as_i64(&self) -> Option<i64> {
        self.as_str()?.trim().parse().ok()
    }

    pub fn as_f64(&self) -> Option<f64> {
        parse_float(self.as_str()?)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.as_str()?.trim() {
            "0" | "false" => Some(false),
            "1" | "true" => Some(true),
            _ => None,
        }
    }

    pub fn as_guid(&self) -> Option<Guid> {
        Guid::parse(self.as_str()?)
    }

    /// Reads `{fileID, guid, type}`. A missing or malformed field reads as null.
    pub fn as_ref(&self) -> Option<ObjectRef> {
        let map = self.as_map()?;
        let file_id = map.get("fileID")?.as_i64()?;
        let guid = map.get("guid").and_then(Value::as_guid).unwrap_or_default();
        let kind = map.get("type").and_then(Value::as_i64).unwrap_or(0) as i32;
        Some(ObjectRef {
            file_id,
            guid,
            kind,
        })
    }
}

/// Unity writes floats in C's `%g`-like forms, plus `Infinity`, `-Infinity` and `NaN`.
pub fn parse_float(text: &str) -> Option<f64> {
    let text = text.trim();
    match text {
        "Infinity" | "inf" => Some(f64::INFINITY),
        "-Infinity" | "-inf" => Some(f64::NEG_INFINITY),
        "NaN" | "nan" => Some(f64::NAN),
        _ => text.parse().ok(),
    }
}

/// Encodes raw bytes as lowercase hexadecimal ASCII.
pub fn to_lower_hex(raw: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = vec![0u8; raw.len() * 2];
    for (dst, &b) in out.chunks_exact_mut(2).zip(raw.iter()) {
        dst[0] = HEX[(b >> 4) as usize];
        dst[1] = HEX[(b & 0x0f) as usize];
    }
    String::from_utf8(out).expect("ASCII hex digits are valid UTF-8")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_bytes_keeps_enum_compact_and_accounts_heap() {
        assert_eq!(std::mem::size_of::<Value>(), 32);
        let mut buf = Vec::with_capacity(128);
        buf.extend_from_slice(&[0x00, 0x0a, 0xfe, 0xff]);
        let mut v = Value::Bytes(buf);
        assert_eq!(v.as_bytes(), Some(&[0x00, 0x0a, 0xfe, 0xff][..]));
        assert_eq!(v.as_str(), None);
        assert_eq!(v.heap_size(), 128);
        v.shrink_to_fit();
        assert_eq!(v.heap_size(), 4);
        assert_eq!(to_lower_hex(v.as_bytes().unwrap()), "000afeff");
        assert_eq!(to_lower_hex(&[]), "");
    }
}
