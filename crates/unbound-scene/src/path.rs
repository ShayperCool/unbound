//! Property paths of prefab modifications: `m_LocalPosition.x`, `m_Materials.Array.data[0]`,
//! `items.Array.size`, `managedReferences[1234].field`.
use unbound_yaml::{Map, Value};

#[derive(Debug, Clone, PartialEq)]
enum Step<'a> {
    Key(&'a str),
    Index(usize),
    Size,
    ManagedReference(i64),
}

fn parse(path: &str) -> Option<Vec<Step<'_>>> {
    let mut steps = Vec::new();
    let mut parts = path.split('.');
    while let Some(part) = parts.next() {
        if part == "Array" {
            match parts.next() {
                Some("size") => {
                    if parts.next().is_some() {
                        return None;
                    }
                    steps.push(Step::Size);
                }
                Some(data) => {
                    let index = data
                        .strip_prefix("data[")
                        .and_then(|s| s.strip_suffix(']'))
                        .and_then(|s| s.parse().ok())?;
                    steps.push(Step::Index(index));
                }
                None => return None,
            }
        } else if let Some(rest) = part.strip_prefix("managedReferences[") {
            let rid = rest.strip_suffix(']')?.parse().ok()?;
            steps.push(Step::ManagedReference(rid));
        } else {
            steps.push(Step::Key(part));
        }
    }
    Some(steps)
}

/// Whether a property path declares or clears a managed reference entry itself
/// (`managedReferences[1234]`), rather than a field beneath it.
pub fn is_managed_reference_decl(path: &str) -> bool {
    path.strip_prefix("managedReferences[")
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|id| id.parse::<i64>().is_ok())
}

/// Whether a property path names an array's size (`*.Array.size` or `Array.size`).
pub fn is_array_size(path: &str) -> bool {
    path == "Array.size" || path.ends_with(".Array.size")
}

/// Number of array element hops (`Array.data[i]`) enclosing a path: outer `Array.size`
/// modifications have smaller depth and are applied before inner ones.
pub fn array_depth(path: &str) -> usize {
    let mut depth = 0;
    let mut parts = path.split('.');
    while let Some(part) = parts.next() {
        if part == "Array"
            && let Some(next) = parts.next()
            && next.starts_with("data[")
            && next.ends_with(']')
        {
            depth += 1;
        }
    }
    depth
}

/// The node a path names, if it exists.
pub fn get<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut node = root;
    let mut parts = path.split('.');
    while let Some(part) = parts.next() {
        if part == "Array" {
            match parts.next()? {
                "size" => return None,
                data => {
                    let index: usize = data
                        .strip_prefix("data[")
                        .and_then(|s| s.strip_suffix(']'))
                        .and_then(|s| s.parse().ok())?;
                    node = node.as_seq()?.get(index)?;
                }
            }
        } else if let Some(rest) = part.strip_prefix("managedReferences[") {
            let rid: i64 = rest.strip_suffix(']')?.parse().ok()?;
            node = managed_data(node, rid)?;
        } else {
            node = node.get(part)?;
        }
    }
    Some(node)
}

fn is_v1_hex_rid(key: &str, rid: i64) -> bool {
    rid >= 0
        && key.len() == 8
        && key.bytes().all(|b| b.is_ascii_hexdigit())
        && i64::from_str_radix(key, 16).ok() == Some(rid)
}

fn managed_data(root: &Value, rid: i64) -> Option<&Value> {
    let refs = root.get("references")?;
    if let Some(entries) = refs.get("RefIds").and_then(Value::as_seq) {
        return entries
            .iter()
            .find(|entry| entry.get("rid").and_then(Value::as_i64) == Some(rid))?
            .get("data");
    }
    refs.as_map()?
        .0
        .iter()
        .find(|(k, _)| is_v1_hex_rid(k, rid))?
        .1
        .get("data")
}

fn managed_data_mut(root: &mut Value, rid: i64) -> Option<&mut Value> {
    let refs = root.as_map_mut()?.get_mut("references")?.as_map_mut()?;
    if refs.get("RefIds").is_some() {
        let Value::Seq(entries) = refs.get_mut("RefIds")? else {
            return None;
        };
        return entries
            .iter_mut()
            .find(|entry| entry.get("rid").and_then(Value::as_i64) == Some(rid))?
            .as_map_mut()?
            .get_mut("data");
    }
    refs.0
        .iter_mut()
        .find(|(k, _)| is_v1_hex_rid(k, rid))?
        .1
        .as_map_mut()?
        .get_mut("data")
}

/// Parses Unity's prefab-override managed reference type string (`"<assembly> <ns>.<class>"` or
/// `"<assembly> <class>"`) into `(class, ns, asm)`.
fn parse_managed_type(spec: &str) -> Option<(&str, &str, &str)> {
    let spec = spec.trim();
    if spec.is_empty() {
        return None;
    }
    let (asm, full_type) = spec.split_once(' ')?;
    let full_type = full_type.trim_start();
    if asm.is_empty() || full_type.is_empty() {
        return None;
    }
    // Stop before nested-type `/` or generic markers `` ` `` / `[` when locating the namespace dot.
    let prefix_end = full_type.find(['/', '`', '[']).unwrap_or(full_type.len());
    let (ns, class) = match full_type[..prefix_end].rfind('.') {
        Some(dot) => (&full_type[..dot], &full_type[dot + 1..]),
        None => ("", full_type),
    };
    Some((class, ns, asm))
}

fn managed_type_value(class: &str, ns: &str, asm: &str) -> Value {
    let mut ty = Map::default();
    ty.0.push(("class".into(), Value::Scalar(class.to_string())));
    ty.0.push(("ns".into(), Value::Scalar(ns.to_string())));
    ty.0.push(("asm".into(), Value::Scalar(asm.to_string())));
    Value::Map(ty)
}

fn set_managed_reference(root: &mut Value, rid: i64, value: &Value) -> bool {
    let spec = value.as_str().unwrap_or("").trim();
    if spec.is_empty() {
        let mut removed = false;
        if let Some(refs) = root
            .as_map_mut()
            .and_then(|m| m.get_mut("references"))
            .and_then(Value::as_map_mut)
        {
            if let Some(Value::Seq(entries)) = refs.get_mut("RefIds") {
                let before = entries.len();
                entries.retain(|entry| entry.get("rid").and_then(Value::as_i64) != Some(rid));
                removed = entries.len() != before;
            } else {
                let before = refs.0.len();
                refs.0.retain(|(k, _)| !is_v1_hex_rid(k, rid));
                removed = refs.0.len() != before;
            }
        }
        return removed;
    }
    let Some((class, ns, asm)) = parse_managed_type(spec) else {
        return false;
    };
    let root_map = ensure_map(root);
    let refs_val = match root_map.get_mut("references") {
        Some(v) => v,
        None => {
            root_map.insert("references", Value::Map(Map::default()));
            root_map.get_mut("references").unwrap()
        }
    };
    let refs_map = ensure_map(refs_val);
    if refs_map.get("RefIds").is_none() {
        let mut migrated = Vec::new();
        let mut v1_keys = Vec::new();
        for (k, v) in &refs_map.0 {
            if k.len() == 8
                && k.bytes().all(|b| b.is_ascii_hexdigit())
                && let Ok(parsed_rid) = i64::from_str_radix(k, 16)
                && let Some(m) = v.as_map()
                && m.get("type").is_some()
            {
                let mut entry = m.clone();
                entry.insert("rid", Value::Scalar(parsed_rid.to_string()));
                migrated.push(Value::Map(entry));
                v1_keys.push(k.clone());
            }
        }
        for k in v1_keys {
            refs_map.remove(&k);
        }
        refs_map.insert("version", Value::Scalar("2".into()));
        refs_map.insert("RefIds", Value::Seq(migrated));
    }
    if refs_map.get("version").is_none() {
        refs_map.insert("version", Value::Scalar("2".into()));
    }
    let entries = ensure_seq(refs_map.get_mut("RefIds").unwrap());
    let new_type = managed_type_value(class, ns, asm);
    if let Some(existing) = entries
        .iter_mut()
        .find(|entry| entry.get("rid").and_then(Value::as_i64) == Some(rid))
    {
        let existing_map = ensure_map(existing);
        let same_type = existing_map.get("type").is_some_and(|t| {
            t.get("class").and_then(Value::as_str) == Some(class)
                && t.get("ns").and_then(Value::as_str) == Some(ns)
                && t.get("asm").and_then(Value::as_str) == Some(asm)
        });
        existing_map.insert("type", new_type);
        if !same_type || existing_map.get("data").is_none() {
            existing_map.insert("data", Value::Map(Map::default()));
        }
    } else {
        let mut entry = Map::default();
        entry.0.push(("rid".into(), Value::Scalar(rid.to_string())));
        entry.0.push(("type".into(), new_type));
        entry.0.push(("data".into(), Value::Map(Map::default())));
        entries.push(Value::Map(entry));
    }
    true
}

fn ensure_map(node: &mut Value) -> &mut Map {
    if !matches!(node, Value::Map(_)) {
        *node = Value::Map(Map::default());
    }
    match node {
        Value::Map(map) => map,
        _ => unreachable!(),
    }
}

/// Map keys used when prefab array modifications (`Array.size`, `Array.data[i]`) are applied to a
/// Unity packed-hex primitive/enum array scalar. Element byte width depends on the C# field type,
/// so the Rust flattener records the base hex scalar plus ordered operations for the managed
/// deserializer (`BuiltinReaders.HexArrayWithOps`) to replay with the field's exact type.
pub const HEX_BASE_KEY: &str = "__unbound_hex";
pub const HEX_OPS_KEY: &str = "ops";

fn is_hex_array_scalar(s: &str) -> bool {
    !s.is_empty() && s.len().is_multiple_of(2) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn hex_ops_mut(node: &mut Value) -> Option<&mut Vec<Value>> {
    let is_existing = matches!(node, Value::Map(map) if map.get(HEX_BASE_KEY).is_some());
    if !is_existing {
        let Value::Scalar(s) = node else {
            return None;
        };
        if !is_hex_array_scalar(s) {
            return None;
        }
        let base = std::mem::take(s);
        let mut map = Map::default();
        map.0.push((HEX_BASE_KEY.into(), Value::Scalar(base)));
        map.0.push((HEX_OPS_KEY.into(), Value::Seq(Vec::new())));
        *node = Value::Map(map);
    }
    match node {
        Value::Map(map) => match map.get_mut(HEX_OPS_KEY) {
            Some(Value::Seq(ops)) => Some(ops),
            _ => None,
        },
        _ => unreachable!(),
    }
}

fn ensure_seq(node: &mut Value) -> &mut Vec<Value> {
    if !matches!(node, Value::Seq(_)) {
        *node = Value::Seq(Vec::new());
    }
    match node {
        Value::Seq(seq) => seq,
        _ => unreachable!(),
    }
}

/// Sets the node a path names, creating missing mappings on the way.
/// `Array.size` resizes the sequence, default-initializing newly grown slots (`Value::Null`) and
/// ignoring negative or non-integer sizes; out-of-bounds `Array.data[i]` paths are ignored without
/// growing the array, matching Unity 6000.0.71f1 (`tests/projects/prefabarrayoverride`).
pub fn set(root: &mut Value, path: &str, value: Value) {
    set_inner(root, path, value, false);
}

/// Like [`set`], returning `true` when the path resolved and wrote a value (or resized an array).
pub(crate) fn set_applied(root: &mut Value, path: &str, value: Value) -> bool {
    set_inner(root, path, value, false)
}

/// Like [`set`], but creates and grows intermediate `Value::Seq` slots (filled with `Value::Null`)
/// when traversing `Array.data[i]` indices. Used for parallel modification-layer stamp trees.
pub(crate) fn set_creating_seqs(root: &mut Value, path: &str, value: Value) -> bool {
    set_inner(root, path, value, true)
}

fn set_inner(root: &mut Value, path: &str, value: Value, create_seqs: bool) -> bool {
    if !path.contains('.') && path != "Array" && !path.starts_with("managedReferences[") {
        ensure_map(root).insert(path, value);
        return true;
    }
    let Some(steps) = parse(path) else {
        return false;
    };
    let size_value = if matches!(steps.last(), Some(Step::Size)) {
        match value.as_i64().filter(|&n| n >= 0) {
            Some(n) => Some(n as usize),
            None => return false,
        }
    } else {
        None
    };
    let mut node = root;
    for (i, step) in steps.iter().enumerate() {
        let last = i + 1 == steps.len();
        match step {
            Step::Size => {
                let Some(size) = size_value else {
                    return false;
                };
                if !create_seqs && let Some(ops) = hex_ops_mut(node) {
                    let mut op = Map::default();
                    op.0.push(("size".into(), Value::Scalar(size.to_string())));
                    ops.push(Value::Map(op));
                    return true;
                }
                let seq = ensure_seq(node);
                seq.resize(size, Value::Null);
                return true;
            }
            Step::Key(key) => {
                let map = ensure_map(node);
                let pos = map.0.iter().position(|(k, _)| k == *key);
                let idx = match pos {
                    Some(idx) => idx,
                    None => {
                        if matches!(steps.get(i + 1), Some(Step::Index(_))) {
                            if !create_seqs {
                                return false;
                            }
                            map.0.push(((*key).to_string(), Value::Seq(Vec::new())));
                            map.0.len() - 1
                        } else {
                            map.0.push(((*key).to_string(), Value::Null));
                            map.0.len() - 1
                        }
                    }
                };
                node = &mut map.0[idx].1;
            }
            Step::Index(index) => {
                if !create_seqs
                    && last
                    && let Some(ops) = hex_ops_mut(node)
                {
                    let mut op = Map::default();
                    op.0.push(("index".into(), Value::Scalar(index.to_string())));
                    op.0.push(("value".into(), value));
                    ops.push(Value::Map(op));
                    return true;
                }
                if create_seqs {
                    let seq = ensure_seq(node);
                    if *index >= seq.len() {
                        seq.resize(*index + 1, Value::Null);
                    }
                    node = &mut seq[*index];
                } else {
                    let Value::Seq(seq) = node else {
                        return false;
                    };
                    if *index >= seq.len() {
                        return false;
                    }
                    node = &mut seq[*index];
                }
            }
            Step::ManagedReference(rid) => {
                if last {
                    return set_managed_reference(node, *rid, &value);
                }
                match managed_data_mut(node, *rid) {
                    Some(data) => node = data,
                    None => return false,
                }
            }
        }
        if last {
            *node = value;
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yaml(text: &str) -> Value {
        unbound_yaml::parse_value(text).unwrap()
    }

    #[test]
    fn sets_nested_and_array_paths() {
        let mut v = yaml("m_LocalPosition: {x: 1, y: 2, z: 3}\nm_Materials:\n- {fileID: 1}\n");
        set(&mut v, "m_LocalPosition.y", Value::Scalar("5".into()));
        assert_eq!(v.path("m_LocalPosition.y").unwrap().as_f64(), Some(5.0));
        set(&mut v, "m_Materials.Array.size", Value::Scalar("3".into()));
        assert_eq!(v.get("m_Materials").unwrap().as_seq().unwrap().len(), 3);
        set(&mut v, "m_Materials.Array.data[2]", yaml("{fileID: 7}"));
        assert_eq!(
            get(&v, "m_Materials.Array.data[2].fileID")
                .unwrap()
                .as_i64(),
            Some(7)
        );
        set(&mut v, "newField.inner", Value::Scalar("x".into()));
        assert_eq!(v.path("newField.inner").unwrap().as_str(), Some("x"));
    }

    #[test]
    fn sets_managed_references() {
        let mut v = yaml(
            "value: {rid: 5}\nreferences:\n  version: 2\n  RefIds:\n  - rid: 5\n    type: {class: A, ns: , asm: Game}\n    data:\n      hp: 1\n",
        );
        set(&mut v, "managedReferences[5].hp", Value::Scalar("9".into()));
        assert_eq!(
            get(&v, "managedReferences[5].hp").unwrap().as_i64(),
            Some(9)
        );
    }

    #[test]
    fn preserves_packed_hex_arrays_across_overrides() {
        let mut v = yaml("m_ApplyToSortingLayers: 05df62fb\nempty: \n");
        // Grow from 1 to 2 and set slot 1 (leaving slot 0 in the base hex intact).
        set(
            &mut v,
            "m_ApplyToSortingLayers.Array.size",
            Value::Scalar("2".into()),
        );
        set(
            &mut v,
            "m_ApplyToSortingLayers.Array.data[1]",
            Value::Scalar("456875869".into()),
        );
        // Nested variant override on top of the already-modified packed-hex array.
        set(
            &mut v,
            "m_ApplyToSortingLayers.Array.size",
            Value::Scalar("3".into()),
        );
        set(
            &mut v,
            "m_ApplyToSortingLayers.Array.data[2]",
            Value::Scalar("777".into()),
        );
        let field = v.get("m_ApplyToSortingLayers").unwrap();
        assert_eq!(field.get(HEX_BASE_KEY).unwrap().as_str(), Some("05df62fb"));
        let ops = field.get(HEX_OPS_KEY).unwrap().as_seq().unwrap();
        assert_eq!(ops.len(), 4);
        assert_eq!(ops[0].get("size").unwrap().as_i64(), Some(2));
        assert_eq!(ops[1].get("index").unwrap().as_i64(), Some(1));
        assert_eq!(ops[1].get("value").unwrap().as_i64(), Some(456875869));
        assert_eq!(ops[2].get("size").unwrap().as_i64(), Some(3));
        assert_eq!(ops[3].get("index").unwrap().as_i64(), Some(2));
        assert_eq!(ops[3].get("value").unwrap().as_i64(), Some(777));

        // Empty scalar falls back to a regular sequence.
        set(&mut v, "empty.Array.size", Value::Scalar("1".into()));
        set(&mut v, "empty.Array.data[0]", Value::Scalar("42".into()));
        assert_eq!(
            v.get("empty").unwrap().as_seq().unwrap()[0].as_i64(),
            Some(42)
        );
    }

    #[test]
    fn array_bounds_default_growth_and_size_validation() {
        let mut v = yaml("pts:\n- {x: 1, y: 2, z: 3}\n- {x: 4, y: 5, z: 6}\nempty: []\nblank: \n");

        // Out-of-bounds Array.data[i] without Array.size does not grow arrays or create missing keys.
        set(&mut v, "pts.Array.data[2].x", Value::Scalar("99".into()));
        set(&mut v, "empty.Array.data[0].x", Value::Scalar("42".into()));
        set(&mut v, "blank.Array.data[0]", Value::Scalar("7".into()));
        set(&mut v, "missing.Array.data[0].x", Value::Scalar("5".into()));
        assert_eq!(v.get("pts").unwrap().as_seq().unwrap().len(), 2);
        assert_eq!(v.get("empty").unwrap().as_seq().unwrap().len(), 0);
        assert!(matches!(v.get("blank"), Some(Value::Null)));
        assert!(v.get("missing").is_none());

        // Malformed Array.data[...] does not overwrite element 0, and trailing segments after
        // Array.size are rejected upfront without mutating existing or missing keys.
        set(&mut v, "pts.Array.data[bad].x", Value::Scalar("777".into()));
        assert_eq!(
            v.path("pts").unwrap().as_seq().unwrap()[0]
                .get("x")
                .unwrap()
                .as_i64(),
            Some(1)
        );
        set(&mut v, "pts.Array.size.extra", Value::Scalar("1".into()));
        set(
            &mut v,
            "missing.Array.size.extra",
            Value::Scalar("2".into()),
        );
        assert_eq!(v.get("pts").unwrap().as_seq().unwrap().len(), 2);
        assert!(v.get("missing").is_none());

        // Negative or non-integer Array.size leaves existing length unchanged.
        set(&mut v, "pts.Array.size", Value::Scalar("-1".into()));
        set(&mut v, "pts.Array.size", Value::Scalar("nan".into()));
        assert_eq!(v.get("pts").unwrap().as_seq().unwrap().len(), 2);

        // Growing fills newly added slots with Value::Null rather than duplicating the last element.
        set(&mut v, "pts.Array.size", Value::Scalar("4".into()));
        let pts = v.get("pts").unwrap().as_seq().unwrap();
        assert_eq!(pts.len(), 4);
        assert!(matches!(pts[2], Value::Null));
        assert!(matches!(pts[3], Value::Null));

        // Shrinking + stale OOB write preserves the shrunk length.
        set(&mut v, "pts.Array.size", Value::Scalar("2".into()));
        set(&mut v, "pts.Array.data[2].x", Value::Scalar("123".into()));
        assert_eq!(v.get("pts").unwrap().as_seq().unwrap().len(), 2);

        // Helper checks.
        assert!(is_array_size("pts.Array.size"));
        assert!(is_array_size("Array.size"));
        assert!(!is_array_size("myArray.size"));
        assert_eq!(array_depth("pts.Array.size"), 0);
        assert_eq!(array_depth("groups.Array.data[1].points.Array.size"), 1);
        assert_eq!(
            array_depth("a.Array.data[0].b.Array.data[2].c.Array.size"),
            2
        );

        // Single-key fast path vs reserved/invalid standalone tokens.
        set(&mut v, "singleKey", Value::Scalar("ok".into()));
        assert_eq!(get(&v, "singleKey").and_then(Value::as_str), Some("ok"));
        set(&mut v, "singleKey", Value::Scalar("updated".into()));
        assert_eq!(
            get(&v, "singleKey").and_then(Value::as_str),
            Some("updated")
        );
        set(&mut v, "Array", Value::Scalar("ignored".into()));
        assert!(v.get("Array").is_none());
        assert!(get(&v, "pts.Array.size").is_none());
        assert!(get(&v, "pts.Array.data[bad]").is_none());
    }

    #[test]
    fn managed_reference_declarations_create_update_and_clear_entries() {
        let mut v = Value::Map(Map::default());
        assert!(is_managed_reference_decl("managedReferences[42]"));
        assert!(!is_managed_reference_decl("managedReferences[42].Label"));
        assert!(!is_managed_reference_decl("managedReferences[bad]"));

        // Creating a new entry when no references table exists yet.
        set(
            &mut v,
            "managedReferences[9001]",
            Value::Scalar("My.Tools My.Feedbacks.ScaleEffect".into()),
        );
        set(
            &mut v,
            "managedReferences[9001].Label",
            Value::Scalar("Scale".into()),
        );
        set(
            &mut v,
            "managedReferences[9001].Items.Array.size",
            Value::Scalar("2".into()),
        );
        set(
            &mut v,
            "managedReferences[9001].Items.Array.data[1]",
            Value::Scalar("7".into()),
        );

        assert_eq!(
            get(&v, "managedReferences[9001].Label").and_then(Value::as_str),
            Some("Scale")
        );
        assert_eq!(
            get(&v, "managedReferences[9001].Items.Array.data[1]").and_then(Value::as_i64),
            Some(7)
        );
        let ref_ids = v.path("references.RefIds").and_then(Value::as_seq).unwrap();
        assert_eq!(ref_ids.len(), 1);
        assert_eq!(
            ref_ids[0].path("type.asm").and_then(Value::as_str),
            Some("My.Tools")
        );
        assert_eq!(
            ref_ids[0].path("type.ns").and_then(Value::as_str),
            Some("My.Feedbacks")
        );
        assert_eq!(
            ref_ids[0].path("type.class").and_then(Value::as_str),
            Some("ScaleEffect")
        );

        // Same-type re-declaration preserves data; different-type resets data.
        set(
            &mut v,
            "managedReferences[9001]",
            Value::Scalar("My.Tools My.Feedbacks.ScaleEffect".into()),
        );
        assert_eq!(
            get(&v, "managedReferences[9001].Label").and_then(Value::as_str),
            Some("Scale")
        );
        set(
            &mut v,
            "managedReferences[9001]",
            Value::Scalar("Assembly-CSharp GlobalEffect/Inner".into()),
        );
        assert!(get(&v, "managedReferences[9001].Label").is_none());
        let ref_ids = v.path("references.RefIds").and_then(Value::as_seq).unwrap();
        assert_eq!(
            ref_ids[0].path("type.asm").and_then(Value::as_str),
            Some("Assembly-CSharp")
        );
        assert_eq!(ref_ids[0].path("type.ns").and_then(Value::as_str), Some(""));
        assert_eq!(
            ref_ids[0].path("type.class").and_then(Value::as_str),
            Some("GlobalEffect/Inner")
        );

        // Empty value removes the entry.
        set(
            &mut v,
            "managedReferences[9001]",
            Value::Scalar(String::new()),
        );
        assert!(get(&v, "managedReferences[9001]").is_none());
        assert!(
            v.path("references.RefIds")
                .and_then(Value::as_seq)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn managed_references_v1_hex_paths_clear_migration_and_closed_generics() {
        // Legacy v1 references table keyed by 8-char lowercase hex rid ("0000001a" == 26).
        let yaml = "\
references:
  version: 1
  0000001a:
    type: {class: OldEffect, ns: Old.Ns, asm: Old.Asm}
    data:
      Strength: 3
";
        let mut v = unbound_yaml::parse_value(yaml).unwrap();

        // Reading and updating a field inside a v1 hex entry.
        assert_eq!(
            get(&v, "managedReferences[26].Strength").and_then(Value::as_i64),
            Some(3)
        );
        set(
            &mut v,
            "managedReferences[26].Strength",
            Value::Scalar("9".into()),
        );
        assert_eq!(
            get(&v, "managedReferences[26].Strength").and_then(Value::as_i64),
            Some(9)
        );

        // Declaring a new entry migrates v1 hex entries into v2 RefIds without losing existing data,
        // and parses closed-generic managed type specifications accurately.
        set(
            &mut v,
            "managedReferences[99]",
            Value::Scalar("My.Asm My.Ns.Wrapper`1[[Other.Item, Other.Asm]]".into()),
        );
        assert_eq!(
            get(&v, "managedReferences[26].Strength").and_then(Value::as_i64),
            Some(9)
        );
        let ref_ids = v.path("references.RefIds").and_then(Value::as_seq).unwrap();
        assert_eq!(ref_ids.len(), 2);
        let migrated = ref_ids
            .iter()
            .find(|e| e.get("rid").and_then(Value::as_i64) == Some(26))
            .expect("v1 entry should be preserved in v2 RefIds");
        assert_eq!(
            migrated.path("type.class").and_then(Value::as_str),
            Some("OldEffect")
        );
        let generic = ref_ids
            .iter()
            .find(|e| e.get("rid").and_then(Value::as_i64) == Some(99))
            .expect("new closed-generic entry should exist");
        assert_eq!(
            generic.path("type.asm").and_then(Value::as_str),
            Some("My.Asm")
        );
        assert_eq!(
            generic.path("type.ns").and_then(Value::as_str),
            Some("My.Ns")
        );
        assert_eq!(
            generic.path("type.class").and_then(Value::as_str),
            Some("Wrapper`1[[Other.Item, Other.Asm]]")
        );

        // Clearing directly on a v1 table removes its hex-keyed entry without migrating.
        let mut v1_only = unbound_yaml::parse_value(yaml).unwrap();
        set(
            &mut v1_only,
            "managedReferences[26]",
            Value::Scalar(String::new()),
        );
        assert!(get(&v1_only, "managedReferences[26].Strength").is_none());
        assert!(v1_only.path("references.0000001a").is_none());
        assert!(v1_only.path("references.RefIds").is_none());
    }
}
