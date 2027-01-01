//! Unity's binary serialized files (the install's built-in resources, `unity_builtin_extra`):
//! the objects a file holds and, where the file carries type trees, each object's fields read
//! into the same value tree a YAML asset parses to.
use anyhow::{Context, Result, bail};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use unbound_yaml::{Map, Value};

/// A node of a type tree: a field (or array element) with its type, nesting level and flags.
#[derive(Debug, Clone)]
pub struct TypeNode {
    pub level: u8,
    pub type_name: Cow<'static, str>,
    pub name: Cow<'static, str>,
    pub byte_size: i32,
    pub meta_flag: u32,
}

/// An object of the file: where its data lies and its type.
#[derive(Debug, Clone, Copy)]
pub struct ObjectInfo {
    pub path_id: i64,
    pub offset: usize,
    pub size: usize,
    pub class_id: i32,
    type_index: usize,
}

pub struct SerializedFile<'a> {
    data: &'a [u8],
    pub version: u32,
    pub unity_version: String,
    /// Per type: its class and type tree (empty without type trees).
    types: Vec<(i32, Vec<TypeNode>)>,
    /// The types `[SerializeReference]` data is read with (empty without type trees).
    ref_types: Vec<RefType>,
    pub objects: Vec<ObjectInfo>,
    /// The files references with a nonzero `m_FileID` point to (`m_FileID` 1 is the first).
    pub externals: Vec<External>,
}

/// A type of the objects managed references hold: its class, namespace, assembly and type tree.
#[derive(Debug, Clone)]
struct RefType {
    class: String,
    namespace: String,
    assembly: String,
    nodes: Vec<TypeNode>,
}

/// A file another file references: by asset GUID (in a project) or by path (built-in files).
#[derive(Debug, Clone)]
pub struct External {
    pub guid: [u8; 16],
    pub path: String,
}

impl External {
    /// The GUID as a `.meta` writes it: each byte's nibbles swapped, low nibble first.
    pub fn guid_hex(&self) -> String {
        self.guid
            .iter()
            .map(|b| format!("{:x}{:x}", b & 0xf, b >> 4))
            .collect()
    }
}

/// A field aligns the stream to 4 bytes after it.
const ALIGN: u32 = 0x4000;

struct HeaderSkeleton {
    version: u32,
    unity_version: String,
    type_trees: bool,
    types_start: usize,
    types_end: usize,
    type_entries: Vec<(i32, Option<RawTypeTreeSpan>)>,
    objects: Vec<ObjectInfo>,
    externals: Vec<External>,
    ref_range: Option<std::ops::Range<usize>>,
}

/// Shared header, type-table span, object-table, script-type, external, and ref-type bounds
/// parser used by both [`SerializedFile::parse`] and [`SerializedFileIndex::parse`].
fn parse_header_skeleton(data: &[u8]) -> Result<HeaderSkeleton> {
    let be32 = |o: usize| -> Result<u32> {
        Ok(u32::from_be_bytes(
            data.get(o..o + 4).context("truncated")?.try_into()?,
        ))
    };
    let be64 = |o: usize| -> Result<u64> {
        Ok(u64::from_be_bytes(
            data.get(o..o + 8).context("truncated")?.try_into()?,
        ))
    };
    let le32 = |o: usize| -> Result<u32> {
        Ok(u32::from_le_bytes(
            data.get(o..o + 4).context("truncated")?.try_into()?,
        ))
    };
    let le64 = |o: usize| -> Result<u64> {
        Ok(u64::from_le_bytes(
            data.get(o..o + 8).context("truncated")?.try_into()?,
        ))
    };
    let version = be32(8)?;
    if !(9..=30).contains(&version) {
        bail!("unsupported serialized file version {version}");
    }
    let (data_offset, big_endian, mut off) = if version >= 22 {
        (
            be64(32)? as usize,
            data.get(16).copied().unwrap_or(0) != 0,
            48,
        )
    } else {
        (
            be32(12)? as usize,
            data.get(16).copied().unwrap_or(0) != 0,
            20,
        )
    };
    if big_endian {
        bail!("big-endian serialized files are not supported");
    }
    let end = data
        .get(off..)
        .context("truncated")?
        .iter()
        .position(|&b| b == 0)
        .context("truncated")?;
    let unity_version = String::from_utf8_lossy(&data[off..off + end]).into_owned();
    off += end + 1;
    off += 4; // target platform
    let type_trees = *data.get(off).context("truncated")? != 0;
    off += 1;
    let type_count = le32(off)? as usize;
    off += 4;

    let types_start = off;
    let mut type_entries = Vec::with_capacity(type_count);
    for _ in 0..type_count {
        let (class_id, span, _) =
            skip_type(data, version, type_trees, &mut off, false, types_start)?;
        type_entries.push((class_id, span));
    }
    let types_end = off;

    let object_count = le32(off)? as usize;
    off += 4;
    let mut objects = Vec::with_capacity(object_count);
    for _ in 0..object_count {
        off = (off + 3) & !3;
        let path_id = le64(off)? as i64;
        off += 8;
        let start = if version >= 22 {
            off += 8;
            le64(off - 8)? as usize
        } else {
            off += 4;
            le32(off - 4)? as usize
        };
        let size = le32(off)? as usize;
        let type_index = le32(off + 4)? as usize;
        off += 8;
        let class_id = type_entries.get(type_index).map_or(0, |t| t.0);
        objects.push(ObjectInfo {
            path_id,
            offset: data_offset + start,
            size,
            class_id,
            type_index,
        });
    }

    let mut externals = Vec::new();
    if version >= 11 {
        let script_types = le32(off)? as usize;
        off += 4;
        for _ in 0..script_types {
            off += 4;
            if version >= 14 {
                off = ((off + 3) & !3) + 8;
            } else {
                off += 4;
            }
        }
    }
    let cstr = |o: usize| -> Result<(String, usize)> {
        let rest = data.get(o..).context("truncated")?;
        let end = rest.iter().position(|&b| b == 0).context("truncated")?;
        Ok((
            String::from_utf8_lossy(&rest[..end]).into_owned(),
            o + end + 1,
        ))
    };
    if let Ok(count) = le32(off) {
        off += 4;
        for _ in 0..count {
            let (_, next) = cstr(off)?;
            off = next;
            let guid: [u8; 16] = data.get(off..off + 16).context("truncated")?.try_into()?;
            off += 16 + 4;
            let (path, next) = cstr(off)?;
            off = next;
            externals.push(External { guid, path });
        }
    }

    // Bound the managed reference types table strictly to its serialized byte range (or at most
    // `data_offset` if malformed) so `SerializedFileIndex::parse(&full_file)` never copies object
    // payloads into `raw_ref_buf`.
    let ref_range = if version >= 20 && le32(off).is_ok_and(|ref_count| ref_count > 0) {
        let ref_start = off;
        let ref_limit = if data_offset >= ref_start && data_offset <= data.len() {
            data_offset
        } else {
            data.len()
        };
        let mut ref_off = ref_start;
        let ref_count = le32(ref_off).unwrap_or(0) as usize;
        ref_off += 4;
        let mut walk_ok = true;
        for _ in 0..ref_count {
            if skip_type(
                &data[..ref_limit],
                version,
                type_trees,
                &mut ref_off,
                true,
                ref_start,
            )
            .is_err()
            {
                walk_ok = false;
                break;
            }
        }
        let ref_end = if walk_ok { ref_off } else { ref_limit };
        Some(ref_start..ref_end)
    } else {
        None
    };

    Ok(HeaderSkeleton {
        version,
        unity_version,
        type_trees,
        types_start,
        types_end,
        type_entries,
        objects,
        externals,
        ref_range,
    })
}

impl<'a> SerializedFile<'a> {
    /// Reads the header, the types and the object table (format 9 and later, little-endian data).
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let skel = parse_header_skeleton(data)?;
        let raw_types = &data[skel.types_start..skel.types_end];
        let mut types = Vec::with_capacity(skel.type_entries.len());
        for (class_id, span) in skel.type_entries {
            let nodes = match span {
                Some(span) => parse_type_tree_span(raw_types, skel.version, span)?,
                None => Vec::new(),
            };
            types.push((class_id, nodes));
        }
        // The types of the objects `[SerializeReference]` fields hold (format 20 and later). A
        // table that does not read leaves the file's other objects readable: only reading a
        // managed reference's data then fails, naming its type.
        let ref_types = match skel.ref_range {
            Some(range) => {
                parse_ref_types(&data[range], skel.version, skel.type_trees, 0).unwrap_or_default()
            }
            None => Vec::new(),
        };
        Ok(SerializedFile {
            data,
            version: skel.version,
            unity_version: skel.unity_version,
            types,
            ref_types,
            objects: skel.objects,
            externals: skel.externals,
        })
    }

    pub fn info(&self, path_id: i64) -> Result<ObjectInfo> {
        self.objects
            .iter()
            .find(|o| o.path_id == path_id)
            .copied()
            .with_context(|| format!("no object {path_id}"))
    }

    /// The raw data of an object.
    pub fn object_data(&self, path_id: i64) -> Result<&'a [u8]> {
        let o = self.info(path_id)?;
        self.data
            .get(o.offset..o.offset + o.size)
            .context("the object lies outside the file")
    }

    /// An object's fields by its type tree: structs as maps, arrays as sequences, strings as
    /// scalars, byte arrays as hexadecimal scalars, references as `{m_FileID, m_PathID}`.
    pub fn read(&self, path_id: i64) -> Result<Value> {
        let o = self.info(path_id)?;
        let nodes = &self
            .types
            .get(o.type_index)
            .with_context(|| {
                format!(
                    "object {} has out-of-range type_index {}",
                    o.path_id, o.type_index
                )
            })?
            .1;
        if nodes.is_empty() {
            bail!("the file has no type tree for object {path_id}");
        }
        let type_plan = build_plan(nodes);
        let ref_plans: Vec<Vec<NodePlan>> = self
            .ref_types
            .iter()
            .map(|r| build_plan(&r.nodes))
            .collect();
        self.read_with_plan(o, &type_plan, &ref_plans, None)
    }

    fn read_with_plan(
        &self,
        o: ObjectInfo,
        type_plan: &[NodePlan],
        ref_plans: &[Vec<NodePlan>],
        pptr: Option<(&[String], Option<&mut Vec<i64>>)>,
    ) -> Result<Value> {
        let nodes = &self
            .types
            .get(o.type_index)
            .with_context(|| {
                format!(
                    "object {} has out-of-range type_index {}",
                    o.path_id, o.type_index
                )
            })?
            .1;
        if nodes.is_empty() {
            bail!("the file has no type tree for object {}", o.path_id);
        }
        let slice = self
            .data
            .get(o.offset..o.offset + o.size)
            .context("the object lies outside the file")?;
        let mut r = Reader::new(slice);
        let mut ctx = DecodeCtx {
            refs: &self.ref_types,
            ref_plans,
            pptr,
        };
        read_node(nodes, type_plan, 0, &mut r, &mut ctx)
    }
}

/// The table of managed reference types at `off`: a count, then each type.
fn parse_ref_types(
    data: &[u8],
    version: u32,
    type_trees: bool,
    mut off: usize,
) -> Result<Vec<RefType>> {
    let count = u32::from_le_bytes(data.get(off..off + 4).context("truncated")?.try_into()?);
    off += 4;
    let mut types = Vec::new();
    for _ in 0..count {
        let (_, nodes, names) = parse_type(data, version, type_trees, &mut off, true)?;
        let (class, namespace, assembly) = names.unwrap_or_default();
        types.push(RefType {
            class,
            namespace,
            assembly,
            nodes,
        });
    }
    Ok(types)
}

/// A parsed type: its class, type tree and, for a managed reference's type, its class,
/// namespace and assembly names.
type ParsedType = (i32, Vec<TypeNode>, Option<(String, String, String)>);

/// Byte span of one raw type tree inside a serialized file header or copied type-table buffer.
#[derive(Debug, Clone, Copy)]
struct RawTypeTreeSpan {
    nodes_offset: usize,
    node_count: usize,
    strings_offset: usize,
    strings_len: usize,
}

/// Scans one type entry in a serialized file header without allocating `TypeNode`s, validating
/// bounds and returning `(class_id, raw_span_relative_to_base, ref_names)`.
fn skip_type(
    data: &[u8],
    version: u32,
    type_trees: bool,
    off: &mut usize,
    is_ref: bool,
    span_base: usize,
) -> Result<(
    i32,
    Option<RawTypeTreeSpan>,
    Option<(String, String, String)>,
)> {
    let le16 = |o: usize| -> Result<u16> {
        Ok(u16::from_le_bytes(
            data.get(o..o + 2).context("truncated")?.try_into()?,
        ))
    };
    let le32 = |o: usize| -> Result<u32> {
        Ok(u32::from_le_bytes(
            data.get(o..o + 4).context("truncated")?.try_into()?,
        ))
    };
    let cstr = |o: usize| -> Result<(String, usize)> {
        let rest = data.get(o..).context("truncated")?;
        let end = rest.iter().position(|&b| b == 0).context("truncated")?;
        Ok((
            String::from_utf8_lossy(&rest[..end]).into_owned(),
            o + end + 1,
        ))
    };
    let class_id = le32(*off)? as i32;
    let script_index = le16(*off + 5)? as i16;
    *off += 4 + 1 + 2;
    // A script's hash: of a MonoBehaviour type, or of a referenced type that names its script.
    let has_script = if is_ref {
        script_index >= 0
    } else {
        class_id == 114 || class_id < 0
    };
    if has_script {
        *off += 16;
    }
    *off += 16;
    if *off > data.len() {
        bail!("truncated");
    }
    let mut span = None;
    let mut names = None;
    if type_trees {
        if version < 12 {
            bail!("serialized files with old-style type trees are not supported");
        }
        let count = le32(*off)? as usize;
        let strings_size = le32(*off + 4)? as usize;
        let node_size = if version >= 19 { 32usize } else { 24usize };
        let nodes_at = *off + 8;
        let nodes_bytes = count
            .checked_mul(node_size)
            .context("truncated type tree")?;
        let strings_at = nodes_at
            .checked_add(nodes_bytes)
            .context("truncated type tree")?;
        let strings_end = strings_at
            .checked_add(strings_size)
            .context("truncated type tree")?;
        if strings_end > data.len() {
            bail!("truncated type tree");
        }
        if count > 0 {
            span = Some(RawTypeTreeSpan {
                nodes_offset: nodes_at - span_base,
                node_count: count,
                strings_offset: strings_at - span_base,
                strings_len: strings_size,
            });
        }
        *off = strings_end;
        // Type trees end with the type's dependencies, or a referenced type's names (format 21).
        if version >= 21 {
            if is_ref {
                let (class, next) = cstr(*off)?;
                let (namespace, next) = cstr(next)?;
                let (assembly, next) = cstr(next)?;
                *off = next;
                names = Some((class, namespace, assembly));
            } else {
                let dependencies = le32(*off)? as usize;
                let dep_bytes = dependencies.checked_mul(4).context("truncated type tree")?;
                let next = (*off)
                    .checked_add(4)
                    .and_then(|v| v.checked_add(dep_bytes))
                    .context("truncated type tree")?;
                if next > data.len() {
                    bail!("truncated type tree");
                }
                *off = next;
            }
        }
    }
    Ok((class_id, span, names))
}

/// Decodes a previously validated [`RawTypeTreeSpan`] into `TypeNode`s, borrowing Unity's
/// shared common strings without heap allocation.
fn parse_type_tree_span(data: &[u8], version: u32, span: RawTypeTreeSpan) -> Result<Vec<TypeNode>> {
    let le32 = |o: usize| -> Result<u32> {
        Ok(u32::from_le_bytes(
            data.get(o..o + 4)
                .context("truncated type tree")?
                .try_into()?,
        ))
    };
    let node_size = if version >= 19 { 32 } else { 24 };
    let strings = data
        .get(span.strings_offset..span.strings_offset + span.strings_len)
        .context("truncated type tree")?;
    let name = |offset: u32| -> Cow<'static, str> {
        if offset & 0x8000_0000 != 0 {
            Cow::Borrowed(common_string(offset & 0x7fff_ffff))
        } else {
            let s = &strings[(offset as usize).min(strings.len())..];
            let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
            Cow::Owned(String::from_utf8_lossy(&s[..end]).into_owned())
        }
    };
    let mut nodes = Vec::with_capacity(span.node_count);
    for k in 0..span.node_count {
        let n = span.nodes_offset + k * node_size;
        nodes.push(TypeNode {
            level: data[n + 2],
            type_name: name(le32(n + 4)?),
            name: name(le32(n + 8)?),
            byte_size: le32(n + 12)? as i32,
            meta_flag: le32(n + 20)?,
        });
    }
    Ok(nodes)
}

/// One type of the file's type table at `off` (advanced past it); `is_ref` for the table of
/// managed reference types, whose entries name their type instead of listing dependencies.
fn parse_type(
    data: &[u8],
    version: u32,
    type_trees: bool,
    off: &mut usize,
    is_ref: bool,
) -> Result<ParsedType> {
    let (class_id, span, names) = skip_type(data, version, type_trees, off, is_ref, 0)?;
    let nodes = match span {
        Some(span) => parse_type_tree_span(data, version, span)?,
        None => Vec::new(),
    };
    Ok((class_id, nodes, names))
}

#[cfg(test)]
fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = vec![0u8; bytes.len() * 2];
    for (&b, dst) in bytes.iter().zip(out.chunks_exact_mut(2)) {
        dst[0] = HEX[(b >> 4) as usize];
        dst[1] = HEX[(b & 0x0f) as usize];
    }
    // SAFETY: `HEX` contains only ASCII bytes.
    unsafe { String::from_utf8_unchecked(out) }
}

#[inline]
fn fmt_u64(mut n: u64) -> String {
    if n == 0 {
        return "0".to_owned();
    }
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    while n != 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    // SAFETY: `buf[i..]` contains only ASCII digits.
    unsafe { String::from_utf8_unchecked(buf[i..].to_vec()) }
}

#[inline]
fn fmt_i64(n: i64) -> String {
    if n == 0 {
        return "0".to_owned();
    }
    if n > 0 {
        return fmt_u64(n as u64);
    }
    let mut mag = n.unsigned_abs();
    let mut buf = [0u8; 21];
    let mut i = buf.len();
    while mag != 0 {
        i -= 1;
        buf[i] = b'0' + (mag % 10) as u8;
        mag /= 10;
    }
    i -= 1;
    buf[i] = b'-';
    // SAFETY: `buf[i..]` contains only '-' and ASCII digits.
    unsafe { String::from_utf8_unchecked(buf[i..].to_vec()) }
}

/// Precomputes direct child indices for every node in a type tree in O(n) time.
fn children_table(nodes: &[TypeNode]) -> Vec<Vec<usize>> {
    let mut table = vec![Vec::new(); nodes.len()];
    let mut stack: Vec<(u8, usize)> = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        while stack.last().is_some_and(|&(lvl, _)| lvl >= node.level) {
            stack.pop();
        }
        if let Some(&(parent_lvl, parent)) = stack.last()
            && parent_lvl + 1 == node.level
        {
            table[parent].push(i);
        }
        stack.push((node.level, i));
    }
    table
}

#[derive(Copy, Clone, Debug)]
enum LeafKind {
    Bool,
    U8,
    I8,
    I16,
    U16,
    I32,
    U32,
    F32,
    I64,
    U64,
    F64,
}

impl LeafKind {
    fn from_type_name(name: &str) -> Option<Self> {
        match name {
            "bool" => Some(Self::Bool),
            "UInt8" | "char" => Some(Self::U8),
            "SInt8" => Some(Self::I8),
            "SInt16" | "short" => Some(Self::I16),
            "UInt16" | "unsigned short" => Some(Self::U16),
            "SInt32" | "int" | "Type*" => Some(Self::I32),
            "UInt32" | "unsigned int" => Some(Self::U32),
            "float" => Some(Self::F32),
            "SInt64" | "long long" => Some(Self::I64),
            "UInt64" | "unsigned long long" | "FileSize" => Some(Self::U64),
            "double" => Some(Self::F64),
            _ => None,
        }
    }

    fn is_int(self) -> bool {
        matches!(
            self,
            Self::U8
                | Self::I8
                | Self::I16
                | Self::U16
                | Self::I32
                | Self::U32
                | Self::I64
                | Self::U64
        )
    }
}

#[derive(Clone, Debug)]
enum NodeKind {
    TypelessData,
    Leaf(LeafKind),
    UnknownLeaf,
    ByteArray {
        is_string: bool,
        array_align: bool,
    },
    Array {
        element: usize,
        array_align: bool,
    },
    /// Invalid type tree (`Array` node without an element child); surfaces the exact same error.
    ArrayMissingElement,
    /// Pre-classified `{m_FileID, m_PathID}` PPtr struct decoded in a single pass.
    PPtr {
        file_kind: LeafKind,
        file_align: bool,
        path_kind: LeafKind,
        path_align: bool,
    },
    Struct {
        /// `(child_index, is_referenced_data)`
        fields: Vec<(usize, bool)>,
    },
}

#[derive(Clone, Debug)]
struct NodePlan {
    kind: NodeKind,
    align: bool,
}

fn build_plan(nodes: &[TypeNode]) -> Vec<NodePlan> {
    let kids_table = children_table(nodes);
    let mut plans = Vec::with_capacity(nodes.len());
    for (i, node) in nodes.iter().enumerate() {
        let kids = &kids_table[i];
        let kind = if node.type_name == "TypelessData" {
            NodeKind::TypelessData
        } else if kids.is_empty() {
            match LeafKind::from_type_name(&node.type_name) {
                Some(lk) => NodeKind::Leaf(lk),
                None => NodeKind::UnknownLeaf,
            }
        } else if nodes[kids[0]].type_name == "Array" {
            let array = kids[0];
            let array_align = nodes[array].meta_flag & ALIGN != 0;
            if let Some(&element) = kids_table[array].get(1) {
                let element_type = nodes[element].type_name.as_ref();
                if kids_table[element].is_empty()
                    && matches!(element_type, "char" | "UInt8" | "SInt8")
                {
                    NodeKind::ByteArray {
                        is_string: node.type_name == "string",
                        array_align,
                    }
                } else {
                    NodeKind::Array {
                        element,
                        array_align,
                    }
                }
            } else {
                NodeKind::ArrayMissingElement
            }
        } else if i > 0
            && kids.len() == 2
            && nodes[kids[0]].name == "m_FileID"
            && nodes[kids[1]].name == "m_PathID"
            && kids_table[kids[0]].is_empty()
            && kids_table[kids[1]].is_empty()
            && let (Some(file_kind), Some(path_kind)) = (
                LeafKind::from_type_name(&nodes[kids[0]].type_name),
                LeafKind::from_type_name(&nodes[kids[1]].type_name),
            )
            && file_kind.is_int()
            && path_kind.is_int()
        {
            NodeKind::PPtr {
                file_kind,
                file_align: nodes[kids[0]].meta_flag & ALIGN != 0,
                path_kind,
                path_align: nodes[kids[1]].meta_flag & ALIGN != 0,
            }
        } else {
            let fields = kids
                .iter()
                .map(|&k| (k, nodes[k].type_name == REFERENCED_DATA))
                .collect();
            NodeKind::Struct { fields }
        };
        plans.push(NodePlan {
            kind,
            align: node.meta_flag & ALIGN != 0,
        });
    }
    plans
}

struct DecodeCtx<'a, 'b> {
    refs: &'a [RefType],
    ref_plans: &'a [Vec<NodePlan>],
    /// When `Some`, rewrites PPtrs directly into `{fileID[, guid, type]}` using precomputed
    /// external GUID strings and optionally appends nonzero local `fileID`s for closure BFS.
    pptr: Option<(&'a [String], Option<&'b mut Vec<i64>>)>,
}

#[inline]
fn read_leaf_i64(kind: LeafKind, r: &mut Reader) -> Result<i64> {
    Ok(match kind {
        LeafKind::I32 => r.i32()? as i64,
        LeafKind::I64 => r.i64()?,
        LeafKind::U32 => (r.i32()? as u32) as i64,
        LeafKind::U64 => i64::try_from(r.i64()? as u64).unwrap_or(0),
        LeafKind::I16 => i16::from_le_bytes(r.bytes(2)?.try_into()?) as i64,
        LeafKind::U16 => u16::from_le_bytes(r.bytes(2)?.try_into()?) as i64,
        LeafKind::I8 => (r.bytes(1)?[0] as i8) as i64,
        LeafKind::U8 => r.bytes(1)?[0] as i64,
        _ => 0,
    })
}

fn read_node(
    nodes: &[TypeNode],
    plans: &[NodePlan],
    i: usize,
    r: &mut Reader,
    ctx: &mut DecodeCtx<'_, '_>,
) -> Result<Value> {
    let plan = &plans[i];
    let value = match &plan.kind {
        NodeKind::TypelessData => {
            // Raw bytes (texture image data): a count, then the bytes.
            let count = r.i32()?.max(0) as usize;
            Value::Bytes(r.bytes(count)?.to_vec())
        }
        NodeKind::Leaf(kind) => read_leaf(*kind, r)?,
        NodeKind::UnknownLeaf => bail!("unknown leaf type `{}`", nodes[i].type_name),
        NodeKind::ByteArray {
            is_string,
            array_align,
        } => {
            let count = r.i32()?.max(0) as usize;
            let bytes = r.bytes(count)?;
            let value = if *is_string {
                // A string that is not UTF-8 (a TextAsset of binary bytes) keeps its bytes.
                match std::str::from_utf8(bytes) {
                    Ok(text) => Value::Scalar(text.to_string()),
                    Err(_) => {
                        let mut raw = Map::default();
                        raw.0.push(("_bytes".into(), Value::Bytes(bytes.to_vec())));
                        Value::Map(raw)
                    }
                }
            } else {
                Value::Bytes(bytes.to_vec())
            };
            if *array_align {
                r.align();
            }
            value
        }
        NodeKind::Array {
            element,
            array_align,
        } => {
            let count = r.i32()?.max(0) as usize;
            let mut items = Vec::with_capacity(count.min(1 << 16));
            for _ in 0..count {
                items.push(read_node(nodes, plans, *element, r, ctx)?);
            }
            if *array_align {
                r.align();
            }
            Value::Seq(items)
        }
        NodeKind::ArrayMissingElement => bail!("an array without an element type"),
        NodeKind::PPtr {
            file_kind,
            file_align,
            path_kind,
            path_align,
        } => {
            if let Some((external_guids, local_refs)) = ctx.pptr.as_mut() {
                let file_id = read_leaf_i64(*file_kind, r)
                    .with_context(|| "field `m_FileID` (PPtr)".to_string())?;
                if *file_align {
                    r.align();
                }
                let path_id = read_leaf_i64(*path_kind, r)
                    .with_context(|| "field `m_PathID` (PPtr)".to_string())?;
                if *path_align {
                    r.align();
                }
                if file_id > 0 {
                    let mut out = Map::default();
                    out.0.reserve(3);
                    out.0
                        .push(("fileID".to_owned(), Value::Scalar(fmt_i64(path_id))));
                    let guid = external_guids
                        .get((file_id as usize) - 1)
                        .cloned()
                        .unwrap_or_else(|| "0".repeat(32));
                    out.0.push(("guid".to_owned(), Value::Scalar(guid)));
                    out.0
                        .push(("type".to_owned(), Value::Scalar("2".to_owned())));
                    Value::Map(out)
                } else {
                    if path_id != 0
                        && let Some(locals) = local_refs.as_deref_mut()
                    {
                        locals.push(path_id);
                    }
                    let mut out = Map::default();
                    out.0.reserve(1);
                    out.0
                        .push(("fileID".to_owned(), Value::Scalar(fmt_i64(path_id))));
                    Value::Map(out)
                }
            } else {
                let file_val = read_leaf(*file_kind, r)?;
                if *file_align {
                    r.align();
                }
                let path_val = read_leaf(*path_kind, r)?;
                if *path_align {
                    r.align();
                }
                let mut map = Map::default();
                map.0.reserve(2);
                map.0.push(("m_FileID".to_owned(), file_val));
                map.0.push(("m_PathID".to_owned(), path_val));
                Value::Map(map)
            }
        }
        NodeKind::Struct { fields } => {
            let mut map = Map::default();
            map.0.reserve(fields.len());
            for &(k, is_ref_data) in fields {
                let v = if is_ref_data {
                    read_referenced(&map, &nodes[k], r, ctx)
                } else {
                    read_node(nodes, plans, k, r, ctx)
                }
                .with_context(|| format!("field `{}` ({})", nodes[k].name, nodes[k].type_name))?;
                map.0.push((nodes[k].name.as_ref().to_owned(), v));
            }
            Value::Map(map)
        }
    };
    if plan.align {
        r.align();
    }
    Ok(value)
}

/// The node type of a managed reference's data: its layout is its type's, which the entry's
/// `type` field (`class`, `ns`, `asm`, read before it) names.
const REFERENCED_DATA: &str = "ReferencedObjectData";
/// The node type of an object's managed reference registry.
const REGISTRY: &str = "ManagedReferencesRegistry";

/// A managed reference's data, read with the type tree of the type its entry names; a null
/// reference (an empty class) has none.
fn read_referenced(
    entry: &Map,
    node: &TypeNode,
    r: &mut Reader,
    ctx: &mut DecodeCtx<'_, '_>,
) -> Result<Value> {
    let ty_map = entry.get("type");
    let name = |key: &str| {
        ty_map
            .and_then(|t| t.get(key))
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    let (class, namespace, assembly) = (name("class"), name("ns"), name("asm"));
    let value = if class.is_empty() {
        Value::Null
    } else {
        let (ref_idx, ty) = ctx
            .refs
            .iter()
            .enumerate()
            .find(|(_, t)| t.class == class && t.namespace == namespace && t.assembly == assembly)
            .with_context(|| {
                format!("no type tree for the referenced type {namespace}.{class} ({assembly})")
            })?;
        if ty.nodes.is_empty() {
            bail!("no type tree for the referenced type {namespace}.{class} ({assembly})");
        }
        // A referenced type's tree ends with the registry of the object holding it, which its
        // data does not repeat.
        let plan = &ctx.ref_plans[ref_idx];
        let mut map = Map::default();
        if let NodeKind::Struct { fields } = &plan[0].kind {
            map.0.reserve(fields.len());
            for &(k, is_ref_data) in fields {
                if ty.nodes[k].type_name == REGISTRY {
                    continue;
                }
                let v = if is_ref_data {
                    read_referenced(&map, &ty.nodes[k], r, ctx)
                } else {
                    read_node(&ty.nodes, plan, k, r, ctx)
                }
                .with_context(|| {
                    format!("field `{}` ({})", ty.nodes[k].name, ty.nodes[k].type_name)
                })?;
                map.0.push((ty.nodes[k].name.as_ref().to_owned(), v));
            }
        }
        if plan[0].align {
            r.align();
        }
        Value::Map(map)
    };
    if node.meta_flag & ALIGN != 0 {
        r.align();
    }
    Ok(value)
}

#[inline]
fn read_leaf(kind: LeafKind, r: &mut Reader) -> Result<Value> {
    let s = match kind {
        LeafKind::Bool => {
            if r.bytes(1)?[0] != 0 {
                "true".to_owned()
            } else {
                "false".to_owned()
            }
        }
        LeafKind::U8 => fmt_u64(r.bytes(1)?[0] as u64),
        LeafKind::I8 => fmt_i64((r.bytes(1)?[0] as i8) as i64),
        LeafKind::I16 => fmt_i64(i16::from_le_bytes(r.bytes(2)?.try_into()?) as i64),
        LeafKind::U16 => fmt_u64(u16::from_le_bytes(r.bytes(2)?.try_into()?) as u64),
        LeafKind::I32 => fmt_i64(r.i32()? as i64),
        LeafKind::U32 => fmt_u64((r.i32()? as u32) as u64),
        LeafKind::F32 => format!("{:?}", r.f32()?),
        LeafKind::I64 => fmt_i64(r.i64()?),
        LeafKind::U64 => fmt_u64(r.i64()? as u64),
        LeafKind::F64 => format!("{:?}", f64::from_le_bytes(r.bytes(8)?.try_into()?)),
    };
    Ok(Value::Scalar(s))
}

const COMMON_STRINGS: &str = "AABB\0AnimationClip\0AnimationCurve\0AnimationState\0Array\0Base\0BitField\0bitset\0bool\0char\0ColorRGBA\0Component\0data\0deque\0double\0dynamic_array\0FastPropertyName\0first\0float\0Font\0GameObject\0Generic Mono\0GradientNEW\0GUID\0GUIStyle\0int\0list\0long long\0map\0Matrix4x4f\0MdFour\0MonoBehaviour\0MonoScript\0m_ByteSize\0m_Curve\0m_EditorClassIdentifier\0m_EditorHideFlags\0m_Enabled\0m_ExtensionPtr\0m_GameObject\0m_Index\0m_IsArray\0m_IsStatic\0m_MetaFlag\0m_Name\0m_ObjectHideFlags\0m_PrefabInternal\0m_PrefabParentObject\0m_Script\0m_StaticEditorFlags\0m_Type\0m_Version\0Object\0pair\0PPtr<Component>\0PPtr<GameObject>\0PPtr<Material>\0PPtr<MonoBehaviour>\0PPtr<MonoScript>\0PPtr<Object>\0PPtr<Prefab>\0PPtr<Sprite>\0PPtr<TextAsset>\0PPtr<Texture>\0PPtr<Texture2D>\0PPtr<Transform>\0Prefab\0Quaternionf\0Rectf\0RectInt\0RectOffset\0second\0set\0short\0size\0SInt16\0SInt32\0SInt64\0SInt8\0staticvector\0string\0TextAsset\0TextMesh\0Texture\0Texture2D\0Transform\0TypelessData\0UInt16\0UInt32\0UInt64\0UInt8\0unsigned int\0unsigned long long\0unsigned short\0vector\0Vector2f\0Vector3f\0Vector4f\0m_ScriptingClassIdentifier\0Gradient\0Type*\0int2_storage\0int3_storage\0BoundsInt\0m_CorrespondingSourceObject\0m_PrefabInstance\0m_PrefabAsset\0FileSize\0Hash128\0RenderingLayerMask\0";

/// Unity's shared type tree strings, by offset (a name offset with the high bit set).
pub fn common_string(offset: u32) -> &'static str {
    let s = &COMMON_STRINGS[(offset as usize).min(COMMON_STRINGS.len())..];
    &s[..s.find('\0').unwrap_or(s.len())]
}

fn common_string_offset(name: &str) -> Option<u32> {
    static TABLE: std::sync::OnceLock<FxHashMap<&'static str, u32>> = std::sync::OnceLock::new();
    let map = TABLE.get_or_init(|| {
        let mut m = FxHashMap::default();
        let mut pos = 0usize;
        while pos < COMMON_STRINGS.len() {
            let rest = &COMMON_STRINGS[pos..];
            let len = rest.find('\0').unwrap_or(rest.len());
            if len > 0 {
                m.insert(&rest[..len], pos as u32);
            }
            pos += len + 1;
        }
        m
    });
    map.get(name).copied()
}

/// Fast prefix check for whether a file of length `file_size` starting with `head` (up to 64
/// bytes) has a valid Unity binary SerializedFile header, avoiding full-file reads on YAML assets.
pub fn looks_like_binary_header(head: &[u8], file_size: u64) -> bool {
    if head.starts_with(b"%YAML") || head.starts_with(b"\xef\xbb\xbf%YAML") || head.len() < 20 {
        return false;
    }
    let be32 = |o: usize| u32::from_be_bytes(head[o..o + 4].try_into().unwrap());
    let version = be32(8);
    if !(9..=30).contains(&version) || head[16] != 0 {
        return false;
    }
    if version >= 22 {
        if head.len() < 48 {
            return false;
        }
        let be64 = |o: usize| u64::from_be_bytes(head[o..o + 8].try_into().unwrap());
        let recorded_size = be64(24);
        let data_offset = be64(32);
        recorded_size == file_size && data_offset <= file_size
    } else {
        let recorded_size = be32(4) as u64;
        let data_offset = be32(12) as u64;
        recorded_size == file_size && data_offset <= file_size
    }
}

/// Whether a file is a binary serialized file rather than Unity's text serialization.
pub fn is_binary(data: &[u8]) -> bool {
    !data.starts_with(b"%YAML") && SerializedFile::parse(data).is_ok()
}

/// Format version of [`documents`] output. Bump whenever the YAML document shape produced from a
/// binary serialized file changes so cached encoded documents invalidate automatically.
pub const DOCUMENTS_FORMAT_VERSION: u32 = 2;

/// A binary asset file (one the Editor wrote with type trees, as `NavMesh.asset`) as the
/// documents its YAML form would hold: each object under its path id, its class's name and its
/// fields read by the type tree.
pub fn documents(data: &[u8]) -> Result<Vec<unbound_yaml::Document>> {
    documents_with(data, External::guid_hex)
}

/// The same, with the GUID a reference into another file gets from that file's external entry.
pub fn documents_with(
    data: &[u8],
    guid_of: impl Fn(&External) -> String,
) -> Result<Vec<unbound_yaml::Document>> {
    documents_with_filter(data, guid_of, |_| true)
}

/// Like [`documents_with`], but decodes only objects whose `class_id` satisfies `include_class`.
/// Useful when opening an AssetBundle to read its `AssetBundle` header (142) and `MonoScript`
/// entries (115) without decoding thousands of asset payloads until an asset is actually loaded.
pub fn documents_with_filter(
    data: &[u8],
    guid_of: impl Fn(&External) -> String,
    include_class: impl Fn(i32) -> bool,
) -> Result<Vec<unbound_yaml::Document>> {
    documents_with_object_filter(data, guid_of, |class_id, _| include_class(class_id))
}

impl<'a> SerializedFile<'a> {
    /// Decodes objects from this already-parsed serialized file whose `(class_id, path_id)`
    /// satisfies `include_object`, decoding binary PPtrs directly into YAML `{fileID, guid, type}`
    /// maps in a single pass.
    pub fn documents_with_object_filter(
        &self,
        guid_of: impl Fn(&External) -> String,
        include_object: impl Fn(i32, i64) -> bool,
    ) -> Result<Vec<unbound_yaml::Document>> {
        let selected: Vec<ObjectInfo> = self
            .objects
            .iter()
            .copied()
            .filter(|o| include_object(o.class_id, o.path_id))
            .collect();
        if selected.is_empty() {
            return Ok(Vec::new());
        }
        let external_guids: Vec<String> = self.externals.iter().map(&guid_of).collect();
        let mut type_plans: Vec<Option<Vec<NodePlan>>> = vec![None; self.types.len()];
        for &o in &selected {
            if let Some(slot) = type_plans.get_mut(o.type_index)
                && slot.is_none()
            {
                *slot = Some(build_plan(&self.types[o.type_index].1));
            }
        }
        let ref_plans: Vec<Vec<NodePlan>> = self
            .ref_types
            .iter()
            .map(|r| build_plan(&r.nodes))
            .collect();
        let decode_one = |o: ObjectInfo| -> Result<unbound_yaml::Document> {
            let nodes = &self
                .types
                .get(o.type_index)
                .with_context(|| {
                    format!(
                        "object {} has out-of-range type_index {}",
                        o.path_id, o.type_index
                    )
                })?
                .1;
            let type_name = nodes
                .first()
                .map(|n| n.type_name.as_ref().to_owned())
                .with_context(|| format!("object {} has no type tree", o.path_id))?;
            let plan = type_plans[o.type_index]
                .as_deref()
                .with_context(|| format!("object {} has no type tree", o.path_id))?;
            let body = self.read_with_plan(o, plan, &ref_plans, Some((&external_guids, None)))?;
            Ok(unbound_yaml::Document {
                class_id: o.class_id,
                file_id: o.path_id,
                stripped: false,
                type_name,
                body,
            })
        };
        #[cfg(feature = "parallel")]
        if selected.len() >= 128 {
            use rayon::prelude::*;
            return selected.par_iter().copied().map(decode_one).collect();
        }
        let mut docs = Vec::with_capacity(selected.len());
        for o in selected {
            docs.push(decode_one(o)?);
        }
        Ok(docs)
    }
}

struct ParsedTypeTree {
    nodes: Vec<TypeNode>,
    plan: Vec<NodePlan>,
    uses_ref_data: bool,
}

struct LazyType {
    span: Option<RawTypeTreeSpan>,
    parsed: OnceLock<Arc<ParsedTypeTree>>,
}

struct ParsedRefTypes {
    types: Vec<RefType>,
    plans: Vec<Vec<NodePlan>>,
}

/// Owned metadata index of a Unity binary serialized file (`header + raw type-table bytes +
/// object table + externals`, with zero raw payload bytes retained). Type trees and decode plans
/// are parsed lazily per `type_index` on first object decode so opening a bundle for its
/// `AssetBundle` header (`class_id` 142) avoids allocating and planning unused type trees.
pub struct SerializedFileIndex {
    pub version: u32,
    pub unity_version: String,
    type_trees: bool,
    raw_type_buf: Box<[u8]>,
    types: Vec<LazyType>,
    raw_ref_buf: Box<[u8]>,
    ref_types: OnceLock<Arc<ParsedRefTypes>>,
    pub objects: Vec<ObjectInfo>,
    id_to_index: FxHashMap<i64, usize>,
    pub externals: Vec<External>,
}

impl SerializedFileIndex {
    /// Returns the byte length of the header + metadata prefix required by [`Self::parse`] given
    /// the first bytes (`>= 48` bytes when available) and total serialized file size.
    pub fn header_prefix_len(head: &[u8], file_size: usize) -> Result<usize> {
        let be32 = |o: usize| -> Result<u32> {
            Ok(u32::from_be_bytes(
                head.get(o..o + 4).context("truncated")?.try_into()?,
            ))
        };
        let be64 = |o: usize| -> Result<u64> {
            Ok(u64::from_be_bytes(
                head.get(o..o + 8).context("truncated")?.try_into()?,
            ))
        };
        let version = be32(8)?;
        if !(9..=30).contains(&version) {
            bail!("unsupported serialized file version {version}");
        }
        let (header_min, data_offset) = if version >= 22 {
            (48usize, usize::try_from(be64(32)?).unwrap_or(file_size))
        } else {
            (20usize, be32(12)? as usize)
        };
        if data_offset >= header_min && data_offset <= file_size {
            Ok(data_offset)
        } else {
            Ok(file_size)
        }
    }

    /// Parses the serialized file metadata from its header prefix (`0..header_prefix_len`)
    /// without eagerly decoding type trees or building decode plans.
    pub fn parse(header: &[u8]) -> Result<Self> {
        let skel = parse_header_skeleton(header)?;
        let any_type_nodes = skel.type_entries.iter().any(|(_, span)| span.is_some());
        let raw_type_buf: Box<[u8]> = if any_type_nodes {
            header[skel.types_start..skel.types_end].into()
        } else {
            Box::default()
        };
        let types: Vec<LazyType> = skel
            .type_entries
            .into_iter()
            .map(|(_, span)| LazyType {
                span,
                parsed: OnceLock::new(),
            })
            .collect();
        let mut id_to_index =
            FxHashMap::with_capacity_and_hasher(skel.objects.len(), Default::default());
        for (idx, obj) in skel.objects.iter().enumerate() {
            id_to_index.insert(obj.path_id, idx);
        }
        let raw_ref_buf: Box<[u8]> = match skel.ref_range {
            Some(range) => header[range].into(),
            None => Box::default(),
        };

        Ok(Self {
            version: skel.version,
            unity_version: skel.unity_version,
            type_trees: skel.type_trees,
            raw_type_buf,
            types,
            raw_ref_buf,
            ref_types: OnceLock::new(),
            objects: skel.objects,
            id_to_index,
            externals: skel.externals,
        })
    }

    fn parsed_type(&self, type_index: usize, path_id: i64) -> Result<&Arc<ParsedTypeTree>> {
        let entry = self.types.get(type_index).with_context(|| {
            format!("object {path_id} has out-of-range type_index {type_index}")
        })?;
        let span = entry
            .span
            .with_context(|| format!("the file has no type tree for object {path_id}"))?;
        if let Some(parsed) = entry.parsed.get() {
            return Ok(parsed);
        }
        let nodes = parse_type_tree_span(&self.raw_type_buf, self.version, span)?;
        let uses_ref_data = nodes.iter().any(|n| n.type_name == REFERENCED_DATA);
        let plan = build_plan(&nodes);
        let built = Arc::new(ParsedTypeTree {
            nodes,
            plan,
            uses_ref_data,
        });
        let _ = entry.parsed.set(built);
        Ok(entry
            .parsed
            .get()
            .expect("OnceLock initialized immediately above"))
    }

    fn parsed_ref_types(&self) -> &Arc<ParsedRefTypes> {
        self.ref_types.get_or_init(|| {
            let types = if self.raw_ref_buf.is_empty() {
                Vec::new()
            } else {
                parse_ref_types(&self.raw_ref_buf, self.version, self.type_trees, 0)
                    .unwrap_or_default()
            };
            let plans = types.iter().map(|r| build_plan(&r.nodes)).collect();
            Arc::new(ParsedRefTypes { types, plans })
        })
    }

    #[cfg(test)]
    pub(crate) fn parsed_type_count(&self) -> usize {
        self.types
            .iter()
            .filter(|t| t.parsed.get().is_some())
            .count()
    }

    fn decode_object(
        &self,
        o: ObjectInfo,
        slice: &[u8],
        external_guids: &[String],
        local_refs: Option<&mut Vec<i64>>,
    ) -> Result<unbound_yaml::Document> {
        let parsed = self.parsed_type(o.type_index, o.path_id)?;
        let type_name = parsed
            .nodes
            .first()
            .map(|n| n.type_name.as_ref().to_owned())
            .with_context(|| format!("object {} has no type tree", o.path_id))?;
        let mut r = Reader::new(slice);
        let (refs, ref_plans): (&[RefType], &[Vec<NodePlan>]) = if parsed.uses_ref_data {
            let rt = self.parsed_ref_types();
            (&rt.types, &rt.plans)
        } else {
            (&[], &[])
        };
        let mut ctx = DecodeCtx {
            refs,
            ref_plans,
            pptr: Some((external_guids, local_refs)),
        };
        let body = read_node(&parsed.nodes, &parsed.plan, 0, &mut r, &mut ctx)?;
        Ok(unbound_yaml::Document {
            class_id: o.class_id,
            file_id: o.path_id,
            stripped: false,
            type_name,
            body,
        })
    }

    /// Decodes only objects whose `(class_id, path_id)` satisfies `include_object`, fetching only
    /// those objects' byte ranges through `read_slice`.
    pub fn documents_with_object_filter<'b>(
        &self,
        mut read_slice: impl FnMut(usize, usize) -> Result<Cow<'b, [u8]>>,
        guid_of: impl Fn(&External) -> String,
        include_object: impl Fn(i32, i64) -> bool,
    ) -> Result<Vec<unbound_yaml::Document>> {
        let external_guids: Vec<String> = self.externals.iter().map(&guid_of).collect();
        let mut docs = Vec::new();
        for &o in &self.objects {
            if !include_object(o.class_id, o.path_id) {
                continue;
            }
            let slice = read_slice(o.offset, o.size)?;
            docs.push(self.decode_object(o, &slice, &external_guids, None)?);
        }
        Ok(docs)
    }

    /// Decodes the transitive local PPtr closure reachable from `seeds` (skipping IDs in `skip`
    /// and bundle-header classes `142` `AssetBundle` / `115` `MonoScript`), reading only the
    /// visited objects' byte ranges and returning documents in original serialized object order.
    pub fn documents_for_closure<'b>(
        &self,
        mut read_slice: impl FnMut(usize, usize) -> Result<Cow<'b, [u8]>>,
        guid_of: impl Fn(&External) -> String,
        seeds: &[i64],
        skip: &HashSet<i64>,
    ) -> Result<Vec<unbound_yaml::Document>> {
        let external_guids: Vec<String> = self.externals.iter().map(&guid_of).collect();
        let mut visited =
            FxHashSet::with_capacity_and_hasher(seeds.len().saturating_mul(2), Default::default());
        let mut queue = VecDeque::with_capacity(seeds.len());
        for &seed in seeds {
            if seed != 0 && !skip.contains(&seed) && visited.insert(seed) {
                queue.push_back(seed);
            }
        }
        let mut collected: Vec<(usize, unbound_yaml::Document)> = Vec::new();
        let mut local_refs = Vec::new();
        while let Some(path_id) = queue.pop_front() {
            let Some(&obj_idx) = self.id_to_index.get(&path_id) else {
                continue;
            };
            let o = self.objects[obj_idx];
            if o.class_id == 142 || o.class_id == 115 {
                continue;
            }
            let slice = read_slice(o.offset, o.size)?;
            local_refs.clear();
            let doc = self.decode_object(o, &slice, &external_guids, Some(&mut local_refs))?;
            for &dep in &local_refs {
                if dep != 0 && !skip.contains(&dep) && visited.insert(dep) {
                    queue.push_back(dep);
                }
            }
            collected.push((obj_idx, doc));
        }
        collected.sort_by_key(|(idx, _)| *idx);
        Ok(collected.into_iter().map(|(_, doc)| doc).collect())
    }
}

/// Like [`documents_with`], but decodes only objects whose `(class_id, path_id)` satisfies
/// `include_object`. Used both for header-only bundle opens and selective `LoadAsset` decoding.
pub fn documents_with_object_filter(
    data: &[u8],
    guid_of: impl Fn(&External) -> String,
    include_object: impl Fn(i32, i64) -> bool,
) -> Result<Vec<unbound_yaml::Document>> {
    SerializedFile::parse(data)?.documents_with_object_filter(guid_of, include_object)
}

/// The objects of a serialized file: path id → (offset, size) of its data.
pub fn objects(file: &[u8]) -> Result<Vec<(i64, usize, usize)>> {
    Ok(SerializedFile::parse(file)?
        .objects
        .iter()
        .map(|o| (o.path_id, o.offset, o.size))
        .collect())
}

/// The data of object `path_id`.
pub fn object(file: &[u8], path_id: i64) -> Result<&[u8]> {
    SerializedFile::parse(file)?.object_data(path_id)
}

/// Little-endian reads of an object's fields, 4-byte aligned as Unity writes them.
pub struct Reader<'a> {
    data: &'a [u8],
    pub at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data, at: 0 }
    }

    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let b = self
            .data
            .get(self.at..self.at + n)
            .context("the object ends early")?;
        self.at += n;
        Ok(b)
    }

    pub fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.bytes(4)?.try_into()?))
    }

    pub fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.bytes(8)?.try_into()?))
    }

    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.bytes(4)?.try_into()?))
    }

    pub fn align(&mut self) {
        self.at = (self.at + 3) & !3;
    }
}

/// Result of serializing documents into a Unity binary SerializedFile (format 22).
#[derive(Debug, Clone)]
pub struct WrittenSerializedFile {
    pub bytes: Vec<u8>,
    /// Per serialized object: `(path_id, absolute_byte_offset, byte_size)`.
    pub objects: Vec<(i64, u64, u64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FieldSchema {
    Null,
    Bool,
    /// Canonical `i32` within `[-16_777_216, 16_777_216]` (exact in `f32`, serialized as `SInt32`).
    SmallInt,
    SInt32,
    SInt64,
    Float,
    Double,
    String,
    TypelessData,
    PPtr,
    RefData,
    Seq(Box<FieldSchema>),
    Map(Vec<(String, FieldSchema)>),
}

type RefTypeKey = (String, String, String);

fn is_pptr_map(map: &Map) -> bool {
    map.0.len() == 2 && map.0[0].0 == "m_FileID" && map.0[1].0 == "m_PathID"
}

fn ref_entry_type_key(map: &Map) -> Option<RefTypeKey> {
    let ty = map.get("type")?.as_map()?;
    let get_str = |k: &str| {
        ty.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    if ty.get("class").is_some() && (map.get("rid").is_some() || map.get("data").is_some()) {
        Some((get_str("class"), get_str("ns"), get_str("asm")))
    } else {
        None
    }
}

fn is_always_text_field(field_name: &str) -> bool {
    matches!(
        field_name,
        "m_Name"
            | "m_TagString"
            | "path"
            | "attribute"
            | "m_Path"
            | "first"
            | "class"
            | "ns"
            | "asm"
            | "m_Text"
            | "m_Shader"
            | "m_AssetName"
            | "guid"
            | "m_Tag"
            | "m_AtlasTags"
            | "m_PackedSpriteNamesToIndex"
            | "m_FontNames"
            | "stringParameter"
            | "functionName"
            | "m_AtlasName"
    )
}

fn is_always_text_seq_field(field_name: &str) -> bool {
    matches!(
        field_name,
        "m_AtlasTags" | "m_PackedSpriteNamesToIndex" | "m_FontNames" | "m_StringTagMap"
    )
}

fn allows_int_to_float_widening(class_id: i32, field_name: &str) -> bool {
    is_builtin_numeric_class(class_id) && !is_always_text_field(field_name)
}

fn is_builtin_numeric_class(class_id: i32) -> bool {
    matches!(
        class_id,
        4 | 21
            | 23
            | 28
            | 33
            | 43
            | 54
            | 64
            | 65
            | 74
            | 82
            | 83
            | 89
            | 90
            | 91
            | 95
            | 108
            | 111
            | 120
            | 128
            | 135
            | 136
            | 137
            | 198
            | 199
            | 212
            | 213
            | 222
            | 223
            | 224
            | 225
            | 687078895
    )
}

fn is_hex_blob(s: &str) -> bool {
    s.len().is_multiple_of(2) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn infer_scalar_schema(class_id: i32, field_name: &str, s: &str) -> FieldSchema {
    match field_name {
        "image data" | "m_FontData" | "m_IndexBuffer" => return FieldSchema::TypelessData,
        "_typelessdata" if is_hex_blob(s) => return FieldSchema::TypelessData,
        "m_IsStreamedSceneAssetBundle" => return FieldSchema::Bool,
        "m_PathFlags" | "preloadIndex" | "preloadSize" | "m_FileID" => return FieldSchema::SInt32,
        "m_PathID" => return FieldSchema::SInt64,
        _ => {}
    }
    if s.is_empty() || is_always_text_field(field_name) {
        return FieldSchema::String;
    }
    let first = s.as_bytes()[0];
    if !(first.is_ascii_digit() || first == b'-') {
        return FieldSchema::String;
    }
    if let Ok(v) = s.parse::<i32>()
        && v.to_string() == s
    {
        return if (-16_777_216..=16_777_216).contains(&v) {
            FieldSchema::SmallInt
        } else {
            FieldSchema::SInt32
        };
    }
    if let Ok(v) = s.parse::<i64>()
        && v.to_string() == s
    {
        return FieldSchema::SInt64;
    }
    if let Ok(v) = s.parse::<f32>()
        && v.is_finite()
    {
        if format!("{v:?}") == s {
            return FieldSchema::Float;
        }
        // Built-in engine classes (e.g. AnimationClip curves, ParticleSystem curves, Transform,
        // Mesh bind poses) store floating-point properties as 32-bit floats even when YAML or
        // Rust `f32::to_string()` formatted tiny values in fixed-decimal/scientific notation
        // (e.g. `1.23e-05`) or negative zero (`"-0"`).
        // Never apply lossy float coercion to user-defined scripts (`MonoBehaviour` 114, etc.),
        // which may hold `double` fields or formatted numeric strings such as `"1.00"`.
        if is_builtin_numeric_class(class_id)
            && (s == "-0" || s.contains('.') || s.contains('e') || s.contains('E'))
        {
            return FieldSchema::Float;
        }
    }
    if let Ok(v) = s.parse::<f64>()
        && v.is_finite()
        && format!("{v:?}") == s
    {
        return FieldSchema::Double;
    }
    FieldSchema::String
}

fn merge_schema(a: FieldSchema, b: FieldSchema, class_id: i32, field_name: &str) -> FieldSchema {
    use FieldSchema::*;
    if a == b {
        return a;
    }
    match (a, b) {
        (Null, other) | (other, Null) => other,
        (Seq(ea), Seq(eb)) => Seq(Box::new(merge_schema(*ea, *eb, class_id, "data"))),
        (Map(mut ma), Map(mb)) => {
            for (k, vb) in mb {
                if let Some((_, va)) = ma.iter_mut().find(|(ka, _)| ka == &k) {
                    let prev = std::mem::replace(va, Null);
                    *va = merge_schema(prev, vb, class_id, &k);
                } else {
                    ma.push((k, vb));
                }
            }
            Map(ma)
        }
        (PPtr, Map(m)) | (Map(m), PPtr) => {
            if m.is_empty() {
                PPtr
            } else {
                let pptr_map = vec![("m_FileID".into(), SInt32), ("m_PathID".into(), SInt64)];
                merge_schema(Map(pptr_map), Map(m), class_id, field_name)
            }
        }
        (SmallInt, SInt32) | (SInt32, SmallInt) => SInt32,
        (SmallInt | SInt32, SInt64) | (SInt64, SmallInt | SInt32) => SInt64,
        (SmallInt, Float) | (Float, SmallInt)
            if allows_int_to_float_widening(class_id, field_name) =>
        {
            Float
        }
        (SmallInt | SInt32 | Float, Double) | (Double, SmallInt | SInt32 | Float)
            if allows_int_to_float_widening(class_id, field_name) =>
        {
            Double
        }
        (
            Bool | SmallInt | SInt32 | SInt64 | Float | Double | String,
            Bool | SmallInt | SInt32 | SInt64 | Float | Double | String,
        ) => String,
        // Preserve structured maps/seqs/PPtrs/binary blobs if mixed with a scalar/null fallback.
        (Map(m), _) | (_, Map(m)) => Map(m),
        (Seq(s), _) | (_, Seq(s)) => Seq(s),
        (PPtr, _) | (_, PPtr) => PPtr,
        (TypelessData, _) | (_, TypelessData) => TypelessData,
        (_, other) => other,
    }
}

fn infer_schema(
    class_id: i32,
    field_name: &str,
    value: &Value,
    ref_schemas: &mut Vec<(RefTypeKey, FieldSchema)>,
) -> FieldSchema {
    infer_schema_inner(class_id, field_name, value, false, ref_schemas)
}

fn infer_schema_inner(
    class_id: i32,
    field_name: &str,
    value: &Value,
    force_text: bool,
    ref_schemas: &mut Vec<(RefTypeKey, FieldSchema)>,
) -> FieldSchema {
    match value {
        Value::Null => FieldSchema::Null,
        Value::Scalar(s) => {
            if force_text {
                FieldSchema::String
            } else {
                infer_scalar_schema(class_id, field_name, s)
            }
        }
        Value::Bytes(_) => FieldSchema::TypelessData,
        Value::Seq(items) => {
            let elem_force_text = force_text || is_always_text_seq_field(field_name);
            let mut elem = FieldSchema::Null;
            for item in items {
                let s = infer_schema_inner(class_id, "data", item, elem_force_text, ref_schemas);
                elem = merge_schema(elem, s, class_id, "data");
            }
            // Reserve `Seq(Null)` strictly for genuinely empty `[]` sequences until
            // `normalize_schema_for_wire` so merging across sibling array elements, sibling
            // documents, or `ref_schemas` preserves any concrete element type (e.g. `PPtr`,
            // `SInt32`, `Float`). A non-empty sequence of `Value::Null` elements encodes strings
            // and must not merge with `Seq(Map(...))`.
            if !items.is_empty() && elem == FieldSchema::Null {
                elem = FieldSchema::String;
            }
            FieldSchema::Seq(Box::new(elem))
        }
        Value::Map(map) => {
            if is_pptr_map(map) {
                return FieldSchema::PPtr;
            }
            let ref_key = ref_entry_type_key(map);
            let mut saw_ref_data = false;
            let mut fields: Vec<(String, FieldSchema)> = Vec::with_capacity(map.0.len());
            for (k, v) in &map.0 {
                let child = if k == "data" && ref_key.is_some() {
                    saw_ref_data = true;
                    if let Some(ref key) = ref_key
                        && !key.0.is_empty()
                    {
                        let data_schema = infer_schema_inner(-2, "Base", v, false, ref_schemas);
                        if let Some((_, existing)) =
                            ref_schemas.iter_mut().find(|(rk, _)| rk == key)
                        {
                            let prev = std::mem::replace(existing, FieldSchema::Null);
                            *existing = merge_schema(prev, data_schema, -2, "Base");
                        } else {
                            ref_schemas.push((key.clone(), data_schema));
                        }
                    }
                    FieldSchema::RefData
                } else {
                    infer_schema_inner(class_id, k, v, force_text, ref_schemas)
                };
                if let Some((_, existing)) = fields.iter_mut().find(|(ek, _)| ek == k) {
                    let prev = std::mem::replace(existing, FieldSchema::Null);
                    *existing = merge_schema(prev, child, class_id, k);
                } else {
                    fields.push((k.clone(), child));
                }
            }
            if !saw_ref_data
                && let Some(ref key) = ref_key
                && !key.0.is_empty()
                && !ref_schemas.iter().any(|(rk, _)| rk == key)
            {
                ref_schemas.push((key.clone(), FieldSchema::Map(Vec::new())));
            }
            FieldSchema::Map(fields)
        }
    }
}

fn build_type_nodes(
    root_type_name: &str,
    root_field_name: &str,
    schema: &FieldSchema,
    level: u8,
    out: &mut Vec<TypeNode>,
) {
    match schema {
        FieldSchema::Null | FieldSchema::String => {
            out.push(TypeNode {
                level,
                type_name: Cow::Borrowed("string"),
                name: Cow::Owned(root_field_name.to_string()),
                byte_size: -1,
                meta_flag: 0,
            });
            out.push(TypeNode {
                level: level.saturating_add(1),
                type_name: Cow::Borrowed("Array"),
                name: Cow::Borrowed("Array"),
                byte_size: -1,
                meta_flag: ALIGN,
            });
            out.push(TypeNode {
                level: level.saturating_add(2),
                type_name: Cow::Borrowed("int"),
                name: Cow::Borrowed("size"),
                byte_size: 4,
                meta_flag: 0,
            });
            out.push(TypeNode {
                level: level.saturating_add(2),
                type_name: Cow::Borrowed("char"),
                name: Cow::Borrowed("data"),
                byte_size: 1,
                meta_flag: 0,
            });
        }
        FieldSchema::Bool => {
            out.push(TypeNode {
                level,
                type_name: Cow::Borrowed("bool"),
                name: Cow::Owned(root_field_name.to_string()),
                byte_size: 1,
                meta_flag: ALIGN,
            });
        }
        FieldSchema::SmallInt | FieldSchema::SInt32 => {
            out.push(TypeNode {
                level,
                type_name: Cow::Borrowed("SInt32"),
                name: Cow::Owned(root_field_name.to_string()),
                byte_size: 4,
                meta_flag: 0,
            });
        }
        FieldSchema::SInt64 => {
            out.push(TypeNode {
                level,
                type_name: Cow::Borrowed("SInt64"),
                name: Cow::Owned(root_field_name.to_string()),
                byte_size: 8,
                meta_flag: 0,
            });
        }
        FieldSchema::Float => {
            out.push(TypeNode {
                level,
                type_name: Cow::Borrowed("float"),
                name: Cow::Owned(root_field_name.to_string()),
                byte_size: 4,
                meta_flag: 0,
            });
        }
        FieldSchema::Double => {
            out.push(TypeNode {
                level,
                type_name: Cow::Borrowed("double"),
                name: Cow::Owned(root_field_name.to_string()),
                byte_size: 8,
                meta_flag: 0,
            });
        }
        FieldSchema::TypelessData => {
            out.push(TypeNode {
                level,
                type_name: Cow::Borrowed("TypelessData"),
                name: Cow::Owned(root_field_name.to_string()),
                byte_size: -1,
                meta_flag: ALIGN,
            });
        }
        FieldSchema::PPtr => {
            out.push(TypeNode {
                level,
                type_name: Cow::Borrowed("PPtr<Object>"),
                name: Cow::Owned(root_field_name.to_string()),
                byte_size: 12,
                meta_flag: 0,
            });
            out.push(TypeNode {
                level: level.saturating_add(1),
                type_name: Cow::Borrowed("int"),
                name: Cow::Borrowed("m_FileID"),
                byte_size: 4,
                meta_flag: 0,
            });
            out.push(TypeNode {
                level: level.saturating_add(1),
                type_name: Cow::Borrowed("SInt64"),
                name: Cow::Borrowed("m_PathID"),
                byte_size: 8,
                meta_flag: 0,
            });
        }
        FieldSchema::RefData => {
            out.push(TypeNode {
                level,
                type_name: Cow::Borrowed(REFERENCED_DATA),
                name: Cow::Owned(root_field_name.to_string()),
                byte_size: -1,
                meta_flag: 0,
            });
        }
        FieldSchema::Seq(elem) => {
            out.push(TypeNode {
                level,
                type_name: Cow::Borrowed("vector"),
                name: Cow::Owned(root_field_name.to_string()),
                byte_size: -1,
                meta_flag: 0,
            });
            out.push(TypeNode {
                level: level.saturating_add(1),
                type_name: Cow::Borrowed("Array"),
                name: Cow::Borrowed("Array"),
                byte_size: -1,
                meta_flag: 0,
            });
            out.push(TypeNode {
                level: level.saturating_add(2),
                type_name: Cow::Borrowed("int"),
                name: Cow::Borrowed("size"),
                byte_size: 4,
                meta_flag: 0,
            });
            build_type_nodes("Generic", "data", elem, level.saturating_add(2), out);
        }
        FieldSchema::Map(fields) => {
            if fields.is_empty() && level > 0 {
                // Unity represents an empty nested YAML map `{}` (e.g. AnimatorStateMachine
                // `m_StateMachineTransitions: {}`) as a 0-length `map` container rather than a
                // childless leaf node.
                out.push(TypeNode {
                    level,
                    type_name: Cow::Borrowed("map"),
                    name: Cow::Owned(root_field_name.to_string()),
                    byte_size: -1,
                    meta_flag: 0,
                });
                out.push(TypeNode {
                    level: level.saturating_add(1),
                    type_name: Cow::Borrowed("Array"),
                    name: Cow::Borrowed("Array"),
                    byte_size: -1,
                    meta_flag: 0,
                });
                out.push(TypeNode {
                    level: level.saturating_add(2),
                    type_name: Cow::Borrowed("int"),
                    name: Cow::Borrowed("size"),
                    byte_size: 4,
                    meta_flag: 0,
                });
                out.push(TypeNode {
                    level: level.saturating_add(2),
                    type_name: Cow::Borrowed("pair"),
                    name: Cow::Borrowed("data"),
                    byte_size: -1,
                    meta_flag: 0,
                });
                build_type_nodes(
                    "Generic",
                    "first",
                    &FieldSchema::String,
                    level.saturating_add(3),
                    out,
                );
                build_type_nodes(
                    "Generic",
                    "second",
                    &FieldSchema::String,
                    level.saturating_add(3),
                    out,
                );
            } else {
                out.push(TypeNode {
                    level,
                    type_name: Cow::Owned(root_type_name.to_string()),
                    name: Cow::Owned(root_field_name.to_string()),
                    byte_size: -1,
                    meta_flag: 0,
                });
                for (k, child) in fields {
                    build_type_nodes("Generic", k, child, level.saturating_add(1), out);
                }
            }
        }
    }
}

fn align4(buf: &mut Vec<u8>) {
    while buf.len() & 3 != 0 {
        buf.push(0);
    }
}

fn write_hex_bytes(hex: &str) -> Vec<u8> {
    let raw = hex.as_bytes();
    let mut out = Vec::with_capacity(raw.len() / 2);
    let nib = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    for pair in raw.chunks_exact(2) {
        if let (Some(hi), Some(lo)) = (nib(pair[0]), nib(pair[1])) {
            out.push((hi << 4) | lo);
        }
    }
    out
}

fn write_value_by_schema(
    schema: &FieldSchema,
    value: &Value,
    ref_schemas: &[(RefTypeKey, FieldSchema)],
    is_root: bool,
    out: &mut Vec<u8>,
) {
    match schema {
        FieldSchema::Null | FieldSchema::String => {
            let s = match value {
                Value::Scalar(s) => s.as_bytes(),
                _ => &[],
            };
            out.extend_from_slice(&(s.len() as i32).to_le_bytes());
            out.extend_from_slice(s);
            align4(out);
        }
        FieldSchema::Bool => {
            let b = match value {
                Value::Scalar(s) => matches!(s.as_str(), "1" | "true" | "True"),
                _ => false,
            };
            out.push(u8::from(b));
            align4(out);
        }
        FieldSchema::SmallInt | FieldSchema::SInt32 => {
            let v = match value {
                Value::Scalar(s) => s.parse::<i32>().unwrap_or(0),
                _ => 0,
            };
            out.extend_from_slice(&v.to_le_bytes());
        }
        FieldSchema::SInt64 => {
            let v = match value {
                Value::Scalar(s) => s.parse::<i64>().unwrap_or(0),
                _ => 0,
            };
            out.extend_from_slice(&v.to_le_bytes());
        }
        FieldSchema::Float => {
            let v = match value {
                Value::Scalar(s) => s.parse::<f32>().unwrap_or(0.0),
                _ => 0.0,
            };
            out.extend_from_slice(&v.to_le_bytes());
        }
        FieldSchema::Double => {
            let v = match value {
                Value::Scalar(s) => s.parse::<f64>().unwrap_or(0.0),
                _ => 0.0,
            };
            out.extend_from_slice(&v.to_le_bytes());
        }
        FieldSchema::TypelessData => {
            let bytes: std::borrow::Cow<'_, [u8]> = match value {
                Value::Bytes(b) => std::borrow::Cow::Borrowed(b.as_slice()),
                Value::Scalar(hex) => std::borrow::Cow::Owned(write_hex_bytes(hex)),
                _ => std::borrow::Cow::Borrowed(&[]),
            };
            out.extend_from_slice(&(bytes.len() as i32).to_le_bytes());
            out.extend_from_slice(&bytes);
            align4(out);
        }
        FieldSchema::PPtr => {
            let (file_id, path_id) = match value {
                Value::Map(m) => {
                    let f = m
                        .get("m_FileID")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(0);
                    let p = m
                        .get("m_PathID")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<i64>().ok())
                        .unwrap_or(0);
                    (f, p)
                }
                _ => (0, 0),
            };
            out.extend_from_slice(&file_id.to_le_bytes());
            out.extend_from_slice(&path_id.to_le_bytes());
        }
        FieldSchema::RefData => {
            // Handled by parent Map where sibling `type` gives the concrete RefTypeKey.
        }
        FieldSchema::Seq(elem_schema) => match value {
            Value::Seq(items) => {
                out.extend_from_slice(&(items.len() as i32).to_le_bytes());
                for item in items {
                    write_value_by_schema(elem_schema, item, ref_schemas, false, out);
                }
            }
            _ => {
                out.extend_from_slice(&0i32.to_le_bytes());
            }
        },
        FieldSchema::Map(fields) => {
            if fields.is_empty() && !is_root {
                out.extend_from_slice(&0i32.to_le_bytes());
                return;
            }
            let empty_map = Map::default();
            let map = match value {
                Value::Map(m) => m,
                _ => &empty_map,
            };
            let ref_key = ref_entry_type_key(map);
            for (k, child_schema) in fields {
                let child_val = map.get(k).unwrap_or(&Value::Null);
                if matches!(child_schema, FieldSchema::RefData) {
                    if let Some(ref key) = ref_key
                        && !key.0.is_empty()
                        && let Some((_, FieldSchema::Map(ref_fields))) =
                            ref_schemas.iter().find(|(rk, _)| rk == key)
                    {
                        let ref_map = match child_val {
                            Value::Map(m) => m,
                            _ => &empty_map,
                        };
                        for (rk, rf_schema) in ref_fields {
                            let rv = ref_map.get(rk).unwrap_or(&Value::Null);
                            write_value_by_schema(rf_schema, rv, ref_schemas, false, out);
                        }
                    }
                } else {
                    write_value_by_schema(child_schema, child_val, ref_schemas, false, out);
                }
            }
        }
    }
}

fn normalize_schema_for_wire(schema: &mut FieldSchema) {
    match schema {
        FieldSchema::Null => *schema = FieldSchema::String,
        FieldSchema::SmallInt => *schema = FieldSchema::SInt32,
        FieldSchema::Seq(elem) => {
            if **elem == FieldSchema::Null {
                **elem = FieldSchema::String;
            } else {
                normalize_schema_for_wire(elem);
            }
        }
        FieldSchema::Map(fields) => {
            for (_, child) in fields {
                normalize_schema_for_wire(child);
            }
        }
        _ => {}
    }
}

/// Returns whether two document schemas have identical map structure (same field names and order,
/// differing only in compatible scalar numeric/text representations or empty `Seq(Null)` vs
/// populated `Seq(T)`) so they can share one merged TypeTree without injecting missing fields.
fn can_merge_schemas(a: &FieldSchema, b: &FieldSchema) -> bool {
    use FieldSchema::*;
    if a == b {
        return true;
    }
    match (a, b) {
        (Seq(ea), Seq(eb)) => {
            matches!(ea.as_ref(), Null) || matches!(eb.as_ref(), Null) || can_merge_schemas(ea, eb)
        }
        (Map(fa), Map(fb)) => {
            fa.len() == fb.len()
                && fa
                    .iter()
                    .zip(fb.iter())
                    .all(|((ka, va), (kb, vb))| ka == kb && can_merge_schemas(va, vb))
        }
        (Null, String) | (String, Null) => true,
        (
            Bool | SmallInt | SInt32 | SInt64 | Float | Double | String,
            Bool | SmallInt | SInt32 | SInt64 | Float | Double | String,
        ) => true,
        _ => false,
    }
}

fn monobehaviour_script_key(body: &Value) -> Option<(i32, i64)> {
    let script = body.as_map()?.get("m_Script")?.as_map()?;
    let file_id = script
        .get("m_FileID")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0);
    let path_id = script
        .get("m_PathID")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    Some((file_id, path_id))
}

fn write_type_entry(
    meta: &mut Vec<u8>,
    class_id: i32,
    script_index: i16,
    nodes: &[TypeNode],
    ref_names: Option<&RefTypeKey>,
) {
    meta.extend_from_slice(&class_id.to_le_bytes());
    meta.push(0); // is_stripped_type
    meta.extend_from_slice(&script_index.to_le_bytes());
    let is_ref = ref_names.is_some();
    let has_script = if is_ref {
        script_index >= 0
    } else {
        class_id == 114 || class_id < 0
    };
    if has_script {
        meta.extend_from_slice(&[0u8; 16]);
    }
    meta.extend_from_slice(&[0u8; 16]); // old_type_hash

    // Build deduplicated local string buffer for this type tree, preferring Unity's shared
    // COMMON string table (high bit set) whenever a type or field name is present there.
    fn intern_str<'a>(
        s: &'a str,
        strings: &mut Vec<u8>,
        local: &mut FxHashMap<&'a str, u32>,
    ) -> u32 {
        if let Some(common_off) = common_string_offset(s) {
            return 0x8000_0000 | common_off;
        }
        if let Some(&off) = local.get(s) {
            return off;
        }
        let off = strings.len() as u32;
        strings.extend_from_slice(s.as_bytes());
        strings.push(0);
        local.insert(s, off);
        off
    }
    let mut strings = Vec::new();
    let mut local_intern: FxHashMap<&str, u32> = FxHashMap::default();
    let mut offsets: Vec<(u32, u32)> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let t_off = intern_str(&node.type_name, &mut strings, &mut local_intern);
        let n_off = intern_str(&node.name, &mut strings, &mut local_intern);
        offsets.push((t_off, n_off));
    }

    meta.extend_from_slice(&(nodes.len() as u32).to_le_bytes());
    meta.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    for (k, (node, &(t_off, n_off))) in nodes.iter().zip(offsets.iter()).enumerate() {
        let type_flags: u8 = u8::from(node.type_name == "Array");
        meta.extend_from_slice(&1u16.to_le_bytes()); // version
        meta.push(node.level);
        meta.push(type_flags);
        meta.extend_from_slice(&t_off.to_le_bytes());
        meta.extend_from_slice(&n_off.to_le_bytes());
        meta.extend_from_slice(&node.byte_size.to_le_bytes());
        meta.extend_from_slice(&(k as i32).to_le_bytes());
        meta.extend_from_slice(&node.meta_flag.to_le_bytes());
        meta.extend_from_slice(&0u64.to_le_bytes()); // ref_type_hash (version >= 19)
    }
    meta.extend_from_slice(&strings);
    if let Some((class, ns, asm)) = ref_names {
        meta.extend_from_slice(class.as_bytes());
        meta.push(0);
        meta.extend_from_slice(ns.as_bytes());
        meta.push(0);
        meta.extend_from_slice(asm.as_bytes());
        meta.push(0);
    } else {
        meta.extend_from_slice(&0u32.to_le_bytes()); // type_dependencies_count
    }
}

fn is_yaml_kv_map_field(field_name: &str) -> bool {
    matches!(
        field_name,
        "m_TexEnvs" | "m_Floats" | "m_Ints" | "m_Colors" | "m_RenderDataMap"
    )
}

/// Converts Unity YAML map-as-sequence entries (`- _MainTex: { ... }`, `- _Color: { ... }`)
/// into Unity's canonical binary `pair { first, second }` entries so `infer_schema` does not
/// merge distinct property keys into one multi-key struct.
fn normalize_yaml_maps_for_binary(field_name: &str, value: &Value) -> Value {
    match value {
        Value::Map(map) => Value::Map(Map::from(
            map.0
                .iter()
                .map(|(k, v)| (k.clone(), normalize_yaml_maps_for_binary(k, v)))
                .collect::<Vec<_>>(),
        )),
        Value::Seq(items) => {
            let all_single_key = !items.is_empty()
                && items.iter().all(
                    |item| matches!(item, Value::Map(m) if m.0.len() == 1 && m.0[0].0 != "first"),
                );
            let distinct_keys = if all_single_key && items.len() >= 2 {
                let first_key = match &items[0] {
                    Value::Map(m) => m.0[0].0.as_str(),
                    _ => "",
                };
                items[1..].iter().any(|item| match item {
                    Value::Map(m) => m.0[0].0.as_str() != first_key,
                    _ => false,
                })
            } else {
                false
            };
            if all_single_key && (distinct_keys || is_yaml_kv_map_field(field_name)) {
                Value::Seq(
                    items
                        .iter()
                        .map(|item| match item {
                            Value::Map(m) => {
                                let (k, v) = &m.0[0];
                                Value::Map(Map::from(vec![
                                    ("first".to_string(), Value::Scalar(k.clone())),
                                    (
                                        "second".to_string(),
                                        normalize_yaml_maps_for_binary("second", v),
                                    ),
                                ]))
                            }
                            other => other.clone(),
                        })
                        .collect(),
                )
            } else {
                Value::Seq(
                    items
                        .iter()
                        .map(|item| normalize_yaml_maps_for_binary("data", item))
                        .collect(),
                )
            }
        }
        other => other.clone(),
    }
}

/// Serializes `docs` and `externals` into a Unity format-22 little-endian binary `SerializedFile`
/// with full type trees (including polymorphic `[SerializeReference]` ref types), readable by
/// [`SerializedFile::parse`] and [`documents_with`].
pub fn write_serialized_file(
    unity_version: &str,
    target_platform: i32,
    docs: &[unbound_yaml::Document],
    externals: &[External],
) -> Result<WrittenSerializedFile> {
    const VERSION: u32 = 22;

    let normalized_bodies: Vec<Value> = docs
        .iter()
        .map(|doc| normalize_yaml_maps_for_binary("Base", &doc.body))
        .collect();

    let mut ref_schemas: Vec<(RefTypeKey, FieldSchema)> = Vec::new();
    let mut doc_schemas: Vec<FieldSchema> = Vec::with_capacity(docs.len());
    for (doc, body) in docs.iter().zip(normalized_bodies.iter()) {
        let mut schema = infer_schema(doc.class_id, "Base", body, &mut ref_schemas);
        if !matches!(schema, FieldSchema::Map(ref f) if !f.is_empty()) {
            schema = FieldSchema::Map(vec![("m_Name".to_string(), FieldSchema::String)]);
        }
        doc_schemas.push(schema);
    }
    for (_, schema) in &mut ref_schemas {
        normalize_schema_for_wire(schema);
    }

    // Merge structurally compatible schemas per `(class_id, type_name, MonoBehaviour script)`
    // before emitting TypeTrees so instances differing only in int-vs-float scalars or empty vs
    // populated arrays share one TypeTree instead of multiplying metadata hundreds of times.
    let mut types: Vec<(i32, String, FieldSchema, Vec<TypeNode>)> = Vec::new();
    let mut buckets: FxHashMap<(i32, &str, Option<(i32, i64)>), Vec<usize>> = FxHashMap::default();
    let mut doc_type_indices: Vec<usize> = Vec::with_capacity(docs.len());
    for ((doc, body), schema) in docs
        .iter()
        .zip(normalized_bodies.iter())
        .zip(doc_schemas.into_iter())
    {
        let script_key = if doc.class_id == 114 {
            monobehaviour_script_key(body)
        } else {
            None
        };
        let bucket = buckets
            .entry((doc.class_id, doc.type_name.as_str(), script_key))
            .or_default();
        if let Some(&idx) = bucket
            .iter()
            .find(|&&ti| can_merge_schemas(&types[ti].2, &schema))
        {
            let prev = std::mem::replace(&mut types[idx].2, FieldSchema::Null);
            types[idx].2 = merge_schema(prev, schema, doc.class_id, "Base");
            doc_type_indices.push(idx);
        } else {
            let idx = types.len();
            types.push((doc.class_id, doc.type_name.clone(), schema, Vec::new()));
            bucket.push(idx);
            doc_type_indices.push(idx);
        }
    }
    for (_, tname, schema, nodes) in &mut types {
        normalize_schema_for_wire(schema);
        build_type_nodes(tname, "Base", schema, 0, nodes);
    }

    // Encode each object's binary payload with 8-byte alignment between objects.
    let mut data_section = Vec::new();
    let mut obj_entries: Vec<(i64, u64, u32, u32)> = Vec::with_capacity(docs.len());
    for (idx, doc) in docs.iter().enumerate() {
        while data_section.len() & 7 != 0 {
            data_section.push(0);
        }
        let start = data_section.len() as u64;
        let type_idx = doc_type_indices[idx];
        write_value_by_schema(
            &types[type_idx].2,
            &normalized_bodies[idx],
            &ref_schemas,
            true,
            &mut data_section,
        );
        let size = (data_section.len() as u64 - start) as u32;
        obj_entries.push((doc.file_id, start, size, type_idx as u32));
    }

    // Build metadata section.
    let mut meta = Vec::new();
    meta.extend_from_slice(unity_version.as_bytes());
    meta.push(0);
    meta.extend_from_slice(&target_platform.to_le_bytes());
    meta.push(1); // enable_type_tree = true

    meta.extend_from_slice(&(types.len() as u32).to_le_bytes());
    let mut next_script_idx: i16 = 0;
    for (class_id, _, _, nodes) in &types {
        let script_idx = if *class_id == 114 {
            let s = next_script_idx;
            next_script_idx = next_script_idx.wrapping_add(1);
            s
        } else {
            -1
        };
        write_type_entry(&mut meta, *class_id, script_idx, nodes, None);
    }

    meta.extend_from_slice(&(obj_entries.len() as u32).to_le_bytes());
    for &(path_id, byte_start, byte_size, type_index) in &obj_entries {
        align4(&mut meta);
        meta.extend_from_slice(&path_id.to_le_bytes());
        meta.extend_from_slice(&byte_start.to_le_bytes());
        meta.extend_from_slice(&byte_size.to_le_bytes());
        meta.extend_from_slice(&type_index.to_le_bytes());
    }

    // Script types table (empty).
    meta.extend_from_slice(&0u32.to_le_bytes());

    // External file references.
    meta.extend_from_slice(&(externals.len() as u32).to_le_bytes());
    for ext in externals {
        meta.push(0); // temp_empty
        meta.extend_from_slice(&ext.guid);
        meta.extend_from_slice(&0i32.to_le_bytes()); // external type
        meta.extend_from_slice(ext.path.as_bytes());
        meta.push(0);
    }

    // Managed reference types (`[SerializeReference]`).
    meta.extend_from_slice(&(ref_schemas.len() as u32).to_le_bytes());
    for (key, schema) in &ref_schemas {
        let mut nodes = Vec::new();
        let root_schema = if matches!(schema, FieldSchema::Map(_)) {
            schema.clone()
        } else {
            FieldSchema::Map(Vec::new())
        };
        build_type_nodes(&key.0, "Base", &root_schema, 0, &mut nodes);
        write_type_entry(&mut meta, -2, -1, &nodes, Some(key));
    }

    meta.push(0); // user_information

    let metadata_size = meta.len() as u32;
    let header_and_meta = 48usize + meta.len();
    let data_offset = header_and_meta.next_multiple_of(16) as u64;
    let file_size = data_offset + data_section.len() as u64;

    let mut out = Vec::with_capacity(file_size as usize);
    out.extend_from_slice(&0u32.to_be_bytes()); // legacy metadata_size
    out.extend_from_slice(&0u32.to_be_bytes()); // legacy file_size
    out.extend_from_slice(&VERSION.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // legacy data_offset
    out.push(0); // big_endian = false
    out.extend_from_slice(&[0u8; 3]); // reserved
    out.extend_from_slice(&metadata_size.to_be_bytes());
    out.extend_from_slice(&file_size.to_be_bytes());
    out.extend_from_slice(&data_offset.to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes()); // unknown
    out.extend_from_slice(&meta);
    out.resize(data_offset as usize, 0);
    out.extend_from_slice(&data_section);

    let objects = obj_entries
        .into_iter()
        .map(|(path_id, start, size, _)| (path_id, data_offset + start, u64::from(size)))
        .collect();

    Ok(WrittenSerializedFile {
        bytes: out,
        objects,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_hex_matches_lowercase_byte_formatting() {
        let all_bytes: Vec<u8> = (0u8..=255).collect();
        let expected: String = all_bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(encode_hex(&all_bytes), expected);
        assert_eq!(encode_hex(&[]), "");
        let large = vec![0xab; 65_536];
        let hex = encode_hex(&large);
        assert_eq!(hex.len(), large.len() * 2);
        assert!(hex.starts_with("abababab"));
        assert!(hex.ends_with("abababab"));
    }

    #[test]
    fn children_table_matches_nested_levels_and_level_gaps() {
        let node = |level: u8| TypeNode {
            level,
            type_name: Cow::Borrowed(""),
            name: Cow::Borrowed(""),
            byte_size: 0,
            meta_flag: 0,
        };
        let nodes = vec![
            node(0), // 0: root -> children [1, 4, 6]
            node(1), // 1 -> children [2, 3]
            node(2), // 2
            node(2), // 3
            node(1), // 4 -> level jump to 3 (skipped), child [5] is not direct
            node(3), // 5
            node(1), // 6 -> child [7]
            node(2), // 7
        ];
        let table = children_table(&nodes);
        assert_eq!(table[0], vec![1, 4, 6]);
        assert_eq!(table[1], vec![2, 3]);
        assert!(table[2].is_empty());
        assert!(table[3].is_empty());
        assert!(table[4].is_empty());
        assert!(table[5].is_empty());
        assert_eq!(table[6], vec![7]);
        assert!(table[7].is_empty());
        assert!(children_table(&[]).is_empty());
    }

    #[test]
    fn write_serialized_file_round_trips_objects_externals_typeless_data_and_managed_references() {
        let ab_doc = unbound_yaml::Document {
            class_id: 142,
            file_id: 1,
            type_name: "AssetBundle".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("test_bundle".into())),
                (
                    "m_Container".into(),
                    Value::Seq(vec![Value::Map(Map::from(vec![
                        ("first".into(), Value::Scalar("assets/demo.asset".into())),
                        (
                            "second".into(),
                            Value::Map(Map::from(vec![
                                ("preloadIndex".into(), Value::Scalar("0".into())),
                                ("preloadSize".into(), Value::Scalar("1".into())),
                                (
                                    "asset".into(),
                                    Value::Map(Map::from(vec![
                                        ("m_FileID".into(), Value::Scalar("0".into())),
                                        ("m_PathID".into(), Value::Scalar("200".into())),
                                    ])),
                                ),
                            ])),
                        ),
                    ]))]),
                ),
            ])),
            stripped: false,
        };

        let script_doc = unbound_yaml::Document {
            class_id: 115,
            file_id: 100,
            type_name: "MonoScript".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("SampleAsset".into())),
                ("m_ClassName".into(), Value::Scalar("SampleAsset".into())),
                ("m_Namespace".into(), Value::Scalar("Demo".into())),
                (
                    "m_AssemblyName".into(),
                    Value::Scalar("Assembly-CSharp.dll".into()),
                ),
            ])),
            stripped: false,
        };

        // MonoBehaviour with polymorphic [SerializeReference] ManagedReferencesRegistry and external PPtr.
        let mb_doc = unbound_yaml::Document {
            class_id: 114,
            file_id: 200,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("DemoData".into())),
                ("m_Enabled".into(), Value::Scalar("1".into())),
                (
                    "m_Script".into(),
                    Value::Map(Map::from(vec![
                        ("m_FileID".into(), Value::Scalar("0".into())),
                        ("m_PathID".into(), Value::Scalar("100".into())),
                    ])),
                ),
                (
                    "externalRef".into(),
                    Value::Map(Map::from(vec![
                        ("m_FileID".into(), Value::Scalar("1".into())),
                        ("m_PathID".into(), Value::Scalar("999".into())),
                    ])),
                ),
                ("m_EmptyTransitions".into(), Value::Map(Map::default())),
                (
                    "references".into(),
                    Value::Map(Map::from(vec![
                        ("version".into(), Value::Scalar("2".into())),
                        (
                            "RefIds".into(),
                            Value::Seq(vec![Value::Map(Map::from(vec![
                                ("rid".into(), Value::Scalar("7".into())),
                                (
                                    "type".into(),
                                    Value::Map(Map::from(vec![
                                        ("class".into(), Value::Scalar("Payload".into())),
                                        ("ns".into(), Value::Scalar("Demo".into())),
                                        ("asm".into(), Value::Scalar("Assembly-CSharp".into())),
                                    ])),
                                ),
                                (
                                    "data".into(),
                                    Value::Map(Map::from(vec![
                                        ("label".into(), Value::Scalar("hello".into())),
                                        ("count".into(), Value::Scalar("42".into())),
                                    ])),
                                ),
                            ]))]),
                        ),
                    ])),
                ),
            ])),
            stripped: false,
        };

        // Texture2D with TypelessData hex image payload.
        let tex_doc = unbound_yaml::Document {
            class_id: 28,
            file_id: 300,
            type_name: "Texture2D".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("Pixel".into())),
                ("m_Width".into(), Value::Scalar("1".into())),
                ("m_Height".into(), Value::Scalar("1".into())),
                ("image data".into(), Value::Scalar("ff0080ff".into())),
            ])),
            stripped: false,
        };

        // Second Texture2D with identical schema to verify type deduplication.
        let tex_doc2 = unbound_yaml::Document {
            class_id: 28,
            file_id: 301,
            type_name: "Texture2D".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("Pixel2".into())),
                ("m_Width".into(), Value::Scalar("2".into())),
                ("m_Height".into(), Value::Scalar("2".into())),
                ("image data".into(), Value::Scalar("01020304".into())),
            ])),
            stripped: false,
        };

        let externals = vec![External {
            guid: [0x11; 16],
            path: "archive:/CAB-shared/CAB-shared".to_string(),
        }];

        let written = write_serialized_file(
            "6000.0.71f1",
            13,
            &[ab_doc, script_doc, mb_doc, tex_doc, tex_doc2],
            &externals,
        )
        .expect("write_serialized_file");

        assert_eq!(written.objects.len(), 5);
        for &(pid, offset, size) in &written.objects {
            assert!(pid > 0);
            assert!(offset as usize + size as usize <= written.bytes.len());
            assert!(size > 0);
        }

        let parsed = SerializedFile::parse(&written.bytes).expect("SerializedFile::parse");
        assert_eq!(parsed.unity_version, "6000.0.71f1");
        assert_eq!(parsed.objects.len(), 5);
        // 5 objects across 4 distinct schemas -> Texture2D deduplicated.
        assert_eq!(parsed.types.len(), 4);
        assert_eq!(parsed.externals.len(), 1);
        assert_eq!(parsed.externals[0].path, "archive:/CAB-shared/CAB-shared");

        let decoded =
            documents_with(&written.bytes, |ext| ext.path.clone()).expect("documents_with");
        assert_eq!(decoded.len(), 5);

        let mb = decoded.iter().find(|d| d.file_id == 200).unwrap();
        assert_eq!(mb.class_id, 114);
        let mb_map = mb.body.as_map().unwrap();
        assert_eq!(mb_map.get("m_Name").unwrap().as_str(), Some("DemoData"));
        let ext_ref = mb_map.get("externalRef").unwrap().as_map().unwrap();
        assert_eq!(
            ext_ref.get("guid").unwrap().as_str(),
            Some("archive:/CAB-shared/CAB-shared")
        );
        let ref_ids = mb_map
            .get("references")
            .unwrap()
            .as_map()
            .unwrap()
            .get("RefIds")
            .unwrap()
            .as_seq()
            .unwrap();
        assert_eq!(ref_ids.len(), 1);
        let entry = ref_ids[0].as_map().unwrap();
        assert_eq!(entry.get("rid").unwrap().as_i64(), Some(7));
        let data = entry.get("data").unwrap().as_map().unwrap();
        assert_eq!(data.get("label").unwrap().as_str(), Some("hello"));
        assert_eq!(data.get("count").unwrap().as_i64(), Some(42));

        let tex = decoded.iter().find(|d| d.file_id == 300).unwrap();
        assert_eq!(
            tex.body
                .as_map()
                .unwrap()
                .get("image data")
                .unwrap()
                .as_bytes(),
            Some(&[0xff, 0x00, 0x80, 0xff][..])
        );
    }

    #[test]
    fn write_serialized_file_handles_empty_and_missing_serialize_reference_data() {
        let doc = unbound_yaml::Document {
            class_id: 114,
            file_id: 42,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".to_string(), Value::Scalar("RefEdgeCases".into())),
                (
                    "references".to_string(),
                    Value::Map(Map::from(vec![(
                        "RefIds".to_string(),
                        Value::Seq(vec![
                            // Entry with Null data (empty YAML `data:`).
                            Value::Map(Map::from(vec![
                                ("rid".to_string(), Value::Scalar("1".into())),
                                (
                                    "type".to_string(),
                                    Value::Map(Map::from(vec![
                                        ("class".to_string(), Value::Scalar("EmptyPayload".into())),
                                        ("ns".to_string(), Value::Scalar("Game".into())),
                                        (
                                            "asm".to_string(),
                                            Value::Scalar("Assembly-CSharp".into()),
                                        ),
                                    ])),
                                ),
                                ("data".to_string(), Value::Null),
                            ])),
                            // Entry with omitted `data` key sharing a type that has fields.
                            Value::Map(Map::from(vec![
                                ("rid".to_string(), Value::Scalar("2".into())),
                                (
                                    "type".to_string(),
                                    Value::Map(Map::from(vec![
                                        (
                                            "class".to_string(),
                                            Value::Scalar("SharedPayload".into()),
                                        ),
                                        ("ns".to_string(), Value::Scalar("Game".into())),
                                        (
                                            "asm".to_string(),
                                            Value::Scalar("Assembly-CSharp".into()),
                                        ),
                                    ])),
                                ),
                            ])),
                            // Second entry of SharedPayload with populated `data`.
                            Value::Map(Map::from(vec![
                                ("rid".to_string(), Value::Scalar("3".into())),
                                (
                                    "type".to_string(),
                                    Value::Map(Map::from(vec![
                                        (
                                            "class".to_string(),
                                            Value::Scalar("SharedPayload".into()),
                                        ),
                                        ("ns".to_string(), Value::Scalar("Game".into())),
                                        (
                                            "asm".to_string(),
                                            Value::Scalar("Assembly-CSharp".into()),
                                        ),
                                    ])),
                                ),
                                (
                                    "data".to_string(),
                                    Value::Map(Map::from(vec![(
                                        "tag".to_string(),
                                        Value::Scalar("ok".into()),
                                    )])),
                                ),
                            ])),
                        ]),
                    )])),
                ),
                // Trailing field to confirm stream alignment is preserved.
                ("m_Trailing".to_string(), Value::Scalar("after-refs".into())),
            ])),
        };

        let written =
            write_serialized_file("6000.0.71f1", 19, &[doc], &[]).expect("write_serialized_file");
        let decoded =
            documents_with(&written.bytes, |ext| ext.path.clone()).expect("documents_with");
        assert_eq!(decoded.len(), 1);
        let body = decoded[0].body.as_map().unwrap();
        assert_eq!(body.get("m_Trailing").unwrap().as_str(), Some("after-refs"));
        let ref_ids = body
            .get("references")
            .unwrap()
            .as_map()
            .unwrap()
            .get("RefIds")
            .unwrap()
            .as_seq()
            .unwrap();
        assert_eq!(ref_ids.len(), 3);
        assert_eq!(
            ref_ids[0].as_map().unwrap().get("rid").unwrap().as_i64(),
            Some(1)
        );
        assert_eq!(
            ref_ids[1].as_map().unwrap().get("rid").unwrap().as_i64(),
            Some(2)
        );
        assert_eq!(
            ref_ids[2].as_map().unwrap().get("rid").unwrap().as_i64(),
            Some(3)
        );
        assert_eq!(
            ref_ids[2]
                .as_map()
                .unwrap()
                .get("data")
                .unwrap()
                .as_map()
                .unwrap()
                .get("tag")
                .unwrap()
                .as_str(),
            Some("ok")
        );
    }

    #[test]
    fn write_serialized_file_normalizes_material_maps_and_mesh_index_buffer() {
        let mat_doc = unbound_yaml::Document {
            class_id: 21,
            file_id: 10,
            stripped: false,
            type_name: "Material".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".to_string(), Value::Scalar("SampleFontMat".into())),
                (
                    "m_SavedProperties".to_string(),
                    Value::Map(Map::from(vec![
                        (
                            "m_TexEnvs".to_string(),
                            Value::Seq(vec![
                                Value::Map(Map::from(vec![(
                                    "_MainTex".to_string(),
                                    Value::Map(Map::from(vec![
                                        (
                                            "m_Texture".to_string(),
                                            Value::Map(Map::from(vec![
                                                ("m_FileID".to_string(), Value::Scalar("0".into())),
                                                (
                                                    "m_PathID".to_string(),
                                                    Value::Scalar("42".into()),
                                                ),
                                            ])),
                                        ),
                                        (
                                            "m_Scale".to_string(),
                                            Value::Map(Map::from(vec![
                                                ("x".to_string(), Value::Scalar("1".into())),
                                                ("y".to_string(), Value::Scalar("1".into())),
                                            ])),
                                        ),
                                    ])),
                                )])),
                                Value::Map(Map::from(vec![(
                                    "_FaceTex".to_string(),
                                    Value::Map(Map::from(vec![
                                        (
                                            "m_Texture".to_string(),
                                            Value::Map(Map::from(vec![
                                                ("m_FileID".to_string(), Value::Scalar("0".into())),
                                                ("m_PathID".to_string(), Value::Scalar("0".into())),
                                            ])),
                                        ),
                                        (
                                            "m_Scale".to_string(),
                                            Value::Map(Map::from(vec![
                                                ("x".to_string(), Value::Scalar("2".into())),
                                                ("y".to_string(), Value::Scalar("2".into())),
                                            ])),
                                        ),
                                    ])),
                                )])),
                            ]),
                        ),
                        (
                            "m_Floats".to_string(),
                            Value::Seq(vec![
                                Value::Map(Map::from(vec![(
                                    "_GradientScale".to_string(),
                                    Value::Scalar("10".into()),
                                )])),
                                Value::Map(Map::from(vec![(
                                    "_ScaleRatioA".to_string(),
                                    Value::Scalar("0.9".into()),
                                )])),
                            ]),
                        ),
                        (
                            "m_Colors".to_string(),
                            Value::Seq(vec![Value::Map(Map::from(vec![(
                                "_FaceColor".to_string(),
                                Value::Map(Map::from(vec![
                                    ("r".to_string(), Value::Scalar("1".into())),
                                    ("g".to_string(), Value::Scalar("0.5".into())),
                                    ("b".to_string(), Value::Scalar("0.25".into())),
                                    ("a".to_string(), Value::Scalar("1".into())),
                                ])),
                            )]))]),
                        ),
                    ])),
                ),
            ])),
        };
        let mesh_doc = unbound_yaml::Document {
            class_id: 43,
            file_id: 11,
            stripped: false,
            type_name: "Mesh".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".to_string(), Value::Scalar("Tri".into())),
                ("m_IndexFormat".to_string(), Value::Scalar("0".into())),
                (
                    "m_IndexBuffer".to_string(),
                    Value::Scalar("000001000200".into()),
                ),
            ])),
        };

        let written = write_serialized_file("6000.0.71f1", 13, &[mat_doc, mesh_doc], &[])
            .expect("write_serialized_file");
        let decoded =
            documents_with(&written.bytes, |ext| ext.path.clone()).expect("documents_with");
        assert_eq!(decoded.len(), 2);

        let saved = decoded[0].body.get("m_SavedProperties").unwrap();
        let tex_envs = saved.get("m_TexEnvs").and_then(Value::as_seq).unwrap();
        assert_eq!(tex_envs.len(), 2);
        assert_eq!(
            tex_envs[0].get("first").and_then(Value::as_str),
            Some("_MainTex")
        );
        assert_eq!(
            tex_envs[0]
                .get("second")
                .and_then(|s| s.get("m_Texture"))
                .and_then(|r| r.get("fileID"))
                .and_then(Value::as_str),
            Some("42")
        );
        assert_eq!(
            tex_envs[1].get("first").and_then(Value::as_str),
            Some("_FaceTex")
        );
        let floats = saved.get("m_Floats").and_then(Value::as_seq).unwrap();
        assert_eq!(
            floats[0].get("first").and_then(Value::as_str),
            Some("_GradientScale")
        );
        assert_eq!(
            floats[0].get("second").and_then(Value::as_str),
            Some("10.0")
        );
        assert_eq!(
            floats[1].get("first").and_then(Value::as_str),
            Some("_ScaleRatioA")
        );
        assert_eq!(floats[1].get("second").and_then(Value::as_str), Some("0.9"));
        let colors = saved.get("m_Colors").and_then(Value::as_seq).unwrap();
        assert_eq!(colors.len(), 1);
        assert_eq!(
            colors[0].get("first").and_then(Value::as_str),
            Some("_FaceColor")
        );
        assert_eq!(
            colors[0]
                .get("second")
                .and_then(|c| c.get("g"))
                .and_then(Value::as_str),
            Some("0.5")
        );
        assert_eq!(
            decoded[1]
                .body
                .get("m_IndexBuffer")
                .and_then(Value::as_bytes),
            Some(&[0x00, 0x00, 0x01, 0x00, 0x02, 0x00][..])
        );
    }

    #[test]
    fn write_serialized_file_encodes_numeric_curves_and_typelessdata_compactly_with_exact_string_preservation()
     {
        // AnimationClip with 100 keyframes (mix of integer "0", float "0.33333334", scientific
        // notation "1.25e-5", and long fixed decimal) + MonoBehaviour with leading-zero strings
        // ("00", "01", "-0") and mixed string array ["0", "0.5"] that must round-trip verbatim.
        let mut keys = Vec::new();
        for i in 0..100 {
            let t = if i == 0 {
                "0".to_string()
            } else {
                format!("{}", i as f32 / 30.0)
            };
            let v = if i == 0 {
                "0.00000000000000027755576".to_string()
            } else {
                format!("{}", (i as f32 * 0.125).sin())
            };
            keys.push(Value::Map(Map::from(vec![
                ("time".into(), Value::Scalar(t)),
                (
                    "value".into(),
                    Value::Map(Map::from(vec![
                        ("x".into(), Value::Scalar(v.clone())),
                        ("y".into(), Value::Scalar("0".into())),
                        ("z".into(), Value::Scalar("1.25e-5".into())),
                        ("w".into(), Value::Scalar("1".into())),
                    ])),
                ),
                ("weightedMode".into(), Value::Scalar("0".into())),
            ])));
        }
        let clip_doc = unbound_yaml::Document {
            class_id: 74,
            file_id: 7400000,
            stripped: false,
            type_name: "AnimationClip".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("007".into())),
                (
                    "m_RotationCurves".into(),
                    Value::Seq(vec![Value::Map(Map::from(vec![
                        ("path".into(), Value::Scalar("0".into())),
                        (
                            "curve".into(),
                            Value::Map(Map::from(vec![("m_Curve".into(), Value::Seq(keys))])),
                        ),
                    ]))]),
                ),
            ])),
        };
        let mb_doc = unbound_yaml::Document {
            class_id: 114,
            file_id: 11400000,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("Config".into())),
                ("code".into(), Value::Scalar("0012".into())),
                ("negZero".into(), Value::Scalar("-0".into())),
                (
                    "labels".into(),
                    Value::Seq(vec![Value::Scalar("0".into()), Value::Scalar("0.5".into())]),
                ),
                (
                    "_typelessdata".into(),
                    Value::Scalar("deadbeef01020304".into()),
                ),
            ])),
        };

        let written = write_serialized_file("6000.0.71f1", 13, &[clip_doc, mb_doc], &[])
            .expect("write_serialized_file");
        // Compact binary encoding: 100 keyframes * (6 * 4B) = ~2.4 KB vs >10 KB as ASCII strings.
        assert!(
            written.bytes.len() < 4_500,
            "expected compact binary SerializedFile (<4.5 KB), got {} bytes",
            written.bytes.len()
        );

        let sf = SerializedFile::parse(&written.bytes).expect("parse written");
        let clip_nodes = &sf.types[0].1;
        assert!(
            clip_nodes
                .iter()
                .any(|n| n.name == "time" && n.type_name == "float"),
            "expected binary float TypeNode for AnimationClip keyframe time"
        );
        assert!(
            clip_nodes
                .iter()
                .any(|n| n.name == "weightedMode" && n.type_name == "SInt32"),
            "expected binary SInt32 TypeNode for AnimationClip weightedMode"
        );

        let decoded = documents_with(&written.bytes, |ext| ext.path.clone()).expect("decode");
        assert_eq!(
            decoded[0].body.get("m_Name").and_then(Value::as_str),
            Some("007")
        );
        assert_eq!(
            decoded[0]
                .body
                .get("m_RotationCurves")
                .and_then(Value::as_seq)
                .and_then(|s| s.first())
                .and_then(|c| c.get("path"))
                .and_then(Value::as_str),
            Some("0")
        );
        assert_eq!(
            decoded[1].body.get("code").and_then(Value::as_str),
            Some("0012")
        );
        assert_eq!(
            decoded[1].body.get("negZero").and_then(Value::as_str),
            Some("-0")
        );
        let labels = decoded[1]
            .body
            .get("labels")
            .and_then(Value::as_seq)
            .expect("labels seq");
        assert_eq!(
            labels[0].as_str(),
            Some("0"),
            "MonoBehaviour string array element '0' must not widen to '0.0'"
        );
        assert_eq!(labels[1].as_str(), Some("0.5"));
        assert_eq!(
            decoded[1]
                .body
                .get("_typelessdata")
                .and_then(Value::as_bytes),
            Some(&[0xde, 0xad, 0xbe, 0xef, 0x01, 0x02, 0x03, 0x04][..])
        );
    }

    #[test]
    fn serialized_file_preserves_monobehaviour_doubles_and_text_collections() {
        let mb1 = unbound_yaml::Document {
            class_id: 114,
            file_id: 11400001,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("MB1".into())),
                ("time".into(), Value::Scalar("0.1234567890123456".into())),
                ("x".into(), Value::Scalar("1.00".into())),
                ("y".into(), Value::Scalar("0".into())),
            ])),
        };
        let mb2 = unbound_yaml::Document {
            class_id: 114,
            file_id: 11400002,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("MB2".into())),
                ("time".into(), Value::Scalar("0.9876543210987654".into())),
                ("x".into(), Value::Scalar("2.50".into())),
                ("y".into(), Value::Scalar("0.5".into())),
            ])),
        };
        let sprite_doc = unbound_yaml::Document {
            class_id: 213,
            file_id: 21300000,
            stripped: false,
            type_name: "Sprite".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("1.00".into())),
                (
                    "m_AtlasTags".into(),
                    Value::Seq(vec![
                        Value::Scalar("1.00".into()),
                        Value::Scalar("007".into()),
                    ]),
                ),
            ])),
        };
        let mat_doc = unbound_yaml::Document {
            class_id: 21,
            file_id: 2100000,
            stripped: false,
            type_name: "Material".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("M".into())),
                (
                    "m_StringTagMap".into(),
                    Value::Seq(vec![Value::Map(Map::from(vec![
                        ("first".into(), Value::Scalar("RenderType".into())),
                        ("second".into(), Value::Scalar("1.00".into())),
                    ]))]),
                ),
            ])),
        };
        let clip_doc = unbound_yaml::Document {
            class_id: 74,
            file_id: 7400000,
            stripped: false,
            type_name: "AnimationClip".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("Clip".into())),
                (
                    "m_Events".into(),
                    Value::Seq(vec![Value::Map(Map::from(vec![
                        ("time".into(), Value::Scalar("0.25".into())),
                        ("functionName".into(), Value::Scalar("1.00".into())),
                        ("stringParameter".into(), Value::Scalar("01.50".into())),
                    ]))]),
                ),
            ])),
        };

        let written = write_serialized_file(
            "6000.0.71f1",
            13,
            &[mb1, mb2, sprite_doc, mat_doc, clip_doc],
            &[],
        )
        .expect("write_serialized_file");
        let sf = SerializedFile::parse(&written.bytes).expect("parse");
        let mb_nodes = &sf.types[0].1;
        assert!(
            mb_nodes
                .iter()
                .any(|n| n.name == "time" && n.type_name == "double"),
            "MonoBehaviour double `time` must encode as double, not lossy float"
        );
        let decoded = documents_with(&written.bytes, |ext| ext.path.clone()).expect("decode");
        assert_eq!(
            decoded[0].body.get("time").and_then(Value::as_str),
            Some("0.1234567890123456")
        );
        assert_eq!(
            decoded[0].body.get("x").and_then(Value::as_str),
            Some("1.00")
        );
        assert_eq!(decoded[0].body.get("y").and_then(Value::as_str), Some("0"));
        assert_eq!(
            decoded[1].body.get("y").and_then(Value::as_str),
            Some("0.5")
        );
        let atlas_tags = decoded[2]
            .body
            .get("m_AtlasTags")
            .and_then(Value::as_seq)
            .expect("m_AtlasTags");
        assert_eq!(atlas_tags[0].as_str(), Some("1.00"));
        assert_eq!(atlas_tags[1].as_str(), Some("007"));
        let tag_map = decoded[3]
            .body
            .get("m_StringTagMap")
            .and_then(Value::as_seq)
            .expect("m_StringTagMap");
        assert_eq!(
            tag_map[0].get("second").and_then(Value::as_str),
            Some("1.00")
        );
        let events = decoded[4]
            .body
            .get("m_Events")
            .and_then(Value::as_seq)
            .expect("m_Events");
        assert_eq!(
            events[0].get("functionName").and_then(Value::as_str),
            Some("1.00")
        );
        assert_eq!(
            events[0].get("stringParameter").and_then(Value::as_str),
            Some("01.50")
        );
    }

    #[test]
    fn single_pass_pptr_and_parallel_decode_preserve_exact_values_and_closure() {
        for &n in &[i64::MIN, -1_000_000_000_000, -42, -1, 0, 1, 42, i64::MAX] {
            assert_eq!(fmt_i64(n), n.to_string());
        }
        for &n in &[0u64, 1, 9, 10, 42, u32::MAX as u64, u64::MAX] {
            assert_eq!(fmt_u64(n), n.to_string());
        }

        // Build >128 objects to exercise both sequential and parallel decode paths plus local/external PPtrs.
        let mut docs = Vec::with_capacity(160);
        for i in 1..=160i64 {
            let next_id = if i < 160 { i + 1 } else { 0 };
            let mut fields = vec![
                ("m_Name".to_string(), Value::Scalar(format!("Node_{i}"))),
                (
                    "m_Local".to_string(),
                    Value::Map(Map::from(vec![
                        ("m_FileID".to_string(), Value::Scalar("0".to_string())),
                        ("m_PathID".to_string(), Value::Scalar(next_id.to_string())),
                    ])),
                ),
                (
                    "m_External".to_string(),
                    Value::Map(Map::from(vec![
                        ("m_FileID".to_string(), Value::Scalar("1".to_string())),
                        ("m_PathID".to_string(), Value::Scalar((i * 10).to_string())),
                    ])),
                ),
            ];
            if i == 1 {
                fields.push((
                    "m_NegRef".to_string(),
                    Value::Map(Map::from(vec![
                        ("m_FileID".to_string(), Value::Scalar("0".to_string())),
                        (
                            "m_PathID".to_string(),
                            Value::Scalar("-9876543210".to_string()),
                        ),
                    ])),
                ));
            }
            docs.push(unbound_yaml::Document {
                class_id: 114,
                file_id: i,
                stripped: false,
                type_name: "MonoBehaviour".to_string(),
                body: Value::Map(Map::from(fields)),
            });
        }
        let external = External {
            guid: [
                0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe, 0x10, 0x32, 0x54, 0x76, 0x98, 0xba,
                0xdc, 0xfe,
            ],
            path: "archive:/CAB-shared/CAB-shared".to_string(),
        };
        let written = write_serialized_file("6000.0.71f1", 13, &docs, &[external])
            .expect("write_serialized_file");

        // Raw SerializedFile::read still returns raw {m_FileID, m_PathID} pairs.
        let sf = SerializedFile::parse(&written.bytes).expect("parse");
        let raw1 = sf.read(1).expect("raw read 1");
        assert_eq!(
            raw1.get("m_Local")
                .and_then(|m| m.get("m_FileID"))
                .and_then(Value::as_str),
            Some("0")
        );
        assert_eq!(
            raw1.get("m_Local")
                .and_then(|m| m.get("m_PathID"))
                .and_then(Value::as_str),
            Some("2")
        );
        assert_eq!(
            raw1.get("m_External")
                .and_then(|m| m.get("m_FileID"))
                .and_then(Value::as_str),
            Some("1")
        );

        // Full parallel decode preserves exact order, local/external PPtrs, and negative fileIDs.
        let decoded = sf
            .documents_with_object_filter(|e| format!("ext:{}", e.path), |_, _| true)
            .expect("parallel decode");
        assert_eq!(decoded.len(), 160);
        for (idx, doc) in decoded.iter().enumerate() {
            let id = (idx + 1) as i64;
            assert_eq!(doc.file_id, id);
            assert_eq!(
                doc.body
                    .get("m_External")
                    .and_then(|m| m.get("guid"))
                    .and_then(Value::as_str),
                Some("ext:archive:/CAB-shared/CAB-shared")
            );
            assert_eq!(
                doc.body
                    .get("m_External")
                    .and_then(|m| m.get("type"))
                    .and_then(Value::as_str),
                Some("2")
            );
        }
        assert_eq!(
            decoded[0]
                .body
                .get("m_NegRef")
                .and_then(|m| m.get("fileID"))
                .and_then(Value::as_str),
            Some("-9876543210")
        );

        // Transitive local closure follows chain 158 -> 159 -> 160 while honoring skip={160}.
        let hdr_len = SerializedFileIndex::header_prefix_len(&written.bytes, written.bytes.len())
            .expect("header_prefix_len");
        let index = SerializedFileIndex::parse(&written.bytes[..hdr_len]).expect("parse index");
        let mut skip = HashSet::new();
        skip.insert(160);
        let closure = index
            .documents_for_closure(
                |off, len| Ok(Cow::Borrowed(&written.bytes[off..off + len])),
                |e| e.guid_hex(),
                &[158],
                &skip,
            )
            .expect("closure");
        let ids: Vec<i64> = closure.iter().map(|d| d.file_id).collect();
        assert_eq!(ids, vec![158, 159]);
    }

    #[test]
    fn write_serialized_file_preserves_typed_seq_schemas_when_merged_with_empty_sequences() {
        let pptr = |file_id: &str, path_id: &str| {
            Value::Map(Map::from(vec![
                ("m_FileID".to_string(), Value::Scalar(file_id.to_string())),
                ("m_PathID".to_string(), Value::Scalar(path_id.to_string())),
            ]))
        };
        let entry = |targets: Vec<Value>,
                     reverse_targets: Vec<Value>,
                     ints: Vec<Value>,
                     floats: Vec<Value>,
                     always_empty: Vec<Value>,
                     nested: Vec<Value>| {
            Value::Map(Map::from(vec![
                ("m_Targets".to_string(), Value::Seq(targets)),
                ("m_ReverseTargets".to_string(), Value::Seq(reverse_targets)),
                ("m_Ints".to_string(), Value::Seq(ints)),
                ("m_Floats".to_string(), Value::Seq(floats)),
                ("m_AlwaysEmpty".to_string(), Value::Seq(always_empty)),
                ("m_Nested".to_string(), Value::Seq(nested)),
            ]))
        };

        let ref_entry = |rid: &str, refs: Vec<Value>| {
            Value::Map(Map::from(vec![
                ("rid".to_string(), Value::Scalar(rid.to_string())),
                (
                    "type".to_string(),
                    Value::Map(Map::from(vec![
                        ("class".to_string(), Value::Scalar("RefNode".to_string())),
                        ("ns".to_string(), Value::Scalar("Game".to_string())),
                        (
                            "asm".to_string(),
                            Value::Scalar("Assembly-CSharp".to_string()),
                        ),
                    ])),
                ),
                (
                    "data".to_string(),
                    Value::Map(Map::from(vec![("m_Refs".to_string(), Value::Seq(refs))])),
                ),
            ]))
        };

        // Element 0 has non-empty PPtr/int/float/nested arrays; element 1 has empty `[]` for the
        // same fields. Merging across elements must keep the concrete element schema rather than
        // downgrading to `string` and dropping PPtrs.
        let doc = unbound_yaml::Document {
            class_id: 114,
            file_id: 42,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".to_string(), Value::Scalar("Pipeline".to_string())),
                ("m_GameObject".to_string(), pptr("0", "10")),
                ("m_Script".to_string(), pptr("1", "11500000")),
                (
                    "m_Groups".to_string(),
                    Value::Seq(vec![Value::Map(Map::from(vec![(
                        "m_Items".to_string(),
                        Value::Seq(vec![
                            entry(
                                vec![pptr("0", "8075470048662599355")],
                                vec![],
                                vec![
                                    Value::Scalar("7".to_string()),
                                    Value::Scalar("9".to_string()),
                                ],
                                vec![Value::Scalar("0.5".to_string())],
                                vec![],
                                vec![Value::Seq(vec![pptr("0", "99")]), Value::Seq(vec![])],
                            ),
                            entry(
                                vec![],
                                vec![pptr("1", "2100000")],
                                vec![],
                                vec![],
                                vec![],
                                vec![Value::Seq(vec![]), Value::Seq(vec![pptr("0", "100")])],
                            ),
                        ]),
                    )]))]),
                ),
                (
                    "references".to_string(),
                    Value::Map(Map::from(vec![(
                        "RefIds".to_string(),
                        Value::Seq(vec![ref_entry("1", vec![pptr("0", "555")])]),
                    )])),
                ),
            ])),
        };
        let doc_empty_ref = unbound_yaml::Document {
            class_id: 114,
            file_id: 43,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(Map::from(vec![
                (
                    "m_Name".to_string(),
                    Value::Scalar("PipelineEmptyRef".to_string()),
                ),
                ("m_GameObject".to_string(), pptr("0", "11")),
                ("m_Script".to_string(), pptr("1", "11500000")),
                (
                    "references".to_string(),
                    Value::Map(Map::from(vec![(
                        "RefIds".to_string(),
                        Value::Seq(vec![ref_entry("2", vec![])]),
                    )])),
                ),
            ])),
        };
        let external = External {
            guid: [0xAB; 16],
            path: "archive:/CAB-ext/CAB-ext".to_string(),
        };
        let expected_guid = external.guid_hex();
        let written = write_serialized_file("6000.0.71f1", 13, &[doc, doc_empty_ref], &[external])
            .expect("write");

        let sf = SerializedFile::parse(&written.bytes).expect("parse");
        let decoded = sf
            .documents_with_object_filter(|e| e.guid_hex(), |_, _| true)
            .expect("decode documents");
        assert_eq!(decoded.len(), 2);
        let items = decoded[0]
            .body
            .get("m_Groups")
            .and_then(Value::as_seq)
            .and_then(|g| g.first())
            .and_then(|g| g.get("m_Items"))
            .and_then(Value::as_seq)
            .expect("m_Groups[0].m_Items");
        assert_eq!(items.len(), 2);

        // Element 0's local PPtr array must survive merge with element 1's empty `[]`.
        let targets0 = items[0]
            .get("m_Targets")
            .and_then(Value::as_seq)
            .expect("m_Targets[0]");
        assert_eq!(targets0.len(), 1);
        assert_eq!(
            targets0[0].get("fileID").and_then(Value::as_str),
            Some("8075470048662599355"),
            "m_Targets[0] PPtr must not be corrupted to string when sibling item has empty []"
        );
        assert_eq!(
            items[1]
                .get("m_Targets")
                .and_then(Value::as_seq)
                .map(<[_]>::len),
            Some(0)
        );

        // Reversed order (`[]` then `[PPtr]`) must also preserve external PPtrs.
        let rev1 = items[1]
            .get("m_ReverseTargets")
            .and_then(Value::as_seq)
            .expect("m_ReverseTargets[1]");
        assert_eq!(rev1.len(), 1);
        assert_eq!(
            rev1[0].get("fileID").and_then(Value::as_str),
            Some("2100000")
        );
        assert_eq!(
            rev1[0].get("guid").and_then(Value::as_str),
            Some(expected_guid.as_str())
        );

        // Typed numeric arrays merged with empty `[]` keep exact values and wire types.
        let ints0: Vec<&str> = items[0]
            .get("m_Ints")
            .and_then(Value::as_seq)
            .expect("m_Ints")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(ints0, vec!["7", "9"]);
        let floats0: Vec<&str> = items[0]
            .get("m_Floats")
            .and_then(Value::as_seq)
            .expect("m_Floats")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(floats0, vec!["0.5"]);
        assert_eq!(
            items[0]
                .get("m_AlwaysEmpty")
                .and_then(Value::as_seq)
                .map(<[_]>::len),
            Some(0)
        );

        // Nested sequences mixing `[PPtr]` and `[]` in both orders must keep PPtrs.
        let nested0 = items[0]
            .get("m_Nested")
            .and_then(Value::as_seq)
            .expect("m_Nested[0]");
        assert_eq!(
            nested0[0]
                .as_seq()
                .and_then(|s| s.first())
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_str),
            Some("99")
        );
        let nested1 = items[1]
            .get("m_Nested")
            .and_then(Value::as_seq)
            .expect("m_Nested[1]");
        assert_eq!(
            nested1[1]
                .as_seq()
                .and_then(|s| s.first())
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_str),
            Some("100")
        );

        // Cross-document `[SerializeReference]` ref_schemas must also preserve PPtr arrays when a
        // later document encodes an empty `[]` for the same managed reference type.
        let ref_ids0 = decoded[0]
            .body
            .get("references")
            .and_then(|r| r.get("RefIds"))
            .and_then(Value::as_seq)
            .expect("doc0 RefIds");
        assert_eq!(
            ref_ids0[0]
                .get("data")
                .and_then(|d| d.get("m_Refs"))
                .and_then(Value::as_seq)
                .and_then(|s| s.first())
                .and_then(|p| p.get("fileID"))
                .and_then(Value::as_str),
            Some("555")
        );

        // Verify the TypeTree itself kept concrete element types (not `string`) for PPtr/int/float.
        let nodes = &sf.types[0].1;
        let elem_type_of = |seq_field: &str| -> Option<&str> {
            let pos = nodes.iter().position(|n| n.name == seq_field)?;
            nodes
                .get(pos + 3)
                .filter(|n| n.name == "data")
                .map(|n| n.type_name.as_ref())
        };
        assert_eq!(elem_type_of("m_Targets"), Some("PPtr<Object>"));
        assert_eq!(elem_type_of("m_ReverseTargets"), Some("PPtr<Object>"));
        assert_eq!(elem_type_of("m_Ints"), Some("SInt32"));
        assert_eq!(elem_type_of("m_Floats"), Some("float"));
        assert_eq!(elem_type_of("m_AlwaysEmpty"), Some("string"));

        // Direct merge_schema symmetry check for PPtr vs scalar/empty-map.
        assert_eq!(
            merge_schema(FieldSchema::PPtr, FieldSchema::String, 114, "x"),
            FieldSchema::PPtr
        );
        assert_eq!(
            merge_schema(FieldSchema::String, FieldSchema::PPtr, 114, "x"),
            FieldSchema::PPtr
        );
        assert_eq!(
            merge_schema(FieldSchema::PPtr, FieldSchema::Map(Vec::new()), 114, "x"),
            FieldSchema::PPtr
        );
        assert_eq!(
            merge_schema(FieldSchema::Map(Vec::new()), FieldSchema::PPtr, 114, "x"),
            FieldSchema::PPtr
        );
    }

    #[test]
    fn write_serialized_file_merges_compatible_builtin_type_trees_and_isolates_scripts() {
        let mut docs = Vec::new();
        // 40 ParticleSystem objects with mixed int/float scalars and empty vs populated sequences.
        for i in 0..40i64 {
            let events = if i % 2 == 0 {
                Value::Seq(Vec::new())
            } else {
                Value::Seq(vec![Value::Map(Map::from(vec![
                    ("time".into(), Value::Scalar("0.5".into())),
                    ("count".into(), Value::Scalar("3".into())),
                ]))])
            };
            docs.push(unbound_yaml::Document {
                class_id: 198,
                file_id: 100 + i,
                stripped: false,
                type_name: "ParticleSystem".to_string(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), Value::Scalar(format!("PS_{i}"))),
                    (
                        "lengthInSec".into(),
                        Value::Scalar(if i % 2 == 0 { "5" } else { "2.5" }.into()),
                    ),
                    (
                        "startDelay".into(),
                        Value::Scalar(if i % 3 == 0 { "0" } else { "0.25" }.into()),
                    ),
                    ("m_Bursts".into(), events),
                ])),
            });
        }
        // 20 Transform objects with mixed int/float coordinates.
        for i in 0..20i64 {
            docs.push(unbound_yaml::Document {
                class_id: 4,
                file_id: 200 + i,
                stripped: false,
                type_name: "Transform".to_string(),
                body: Value::Map(Map::from(vec![(
                    "m_LocalPosition".into(),
                    Value::Map(Map::from(vec![
                        (
                            "x".into(),
                            Value::Scalar(if i % 2 == 0 { "0" } else { "1.5" }.into()),
                        ),
                        ("y".into(), Value::Scalar("2".into())),
                        ("z".into(), Value::Scalar("-3.25".into())),
                    ])),
                )])),
            });
        }
        // Control: two MonoBehaviours referencing distinct scripts keep distinct TypeTrees and
        // preserve formatted numeric strings and double precision without lossy float widening.
        docs.push(unbound_yaml::Document {
            class_id: 114,
            file_id: 300,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(Map::from(vec![
                (
                    "m_Script".into(),
                    Value::Map(Map::from(vec![
                        ("m_FileID".into(), Value::Scalar("0".into())),
                        ("m_PathID".into(), Value::Scalar("11".into())),
                    ])),
                ),
                ("formatted".into(), Value::Scalar("1.00".into())),
                (
                    "precise".into(),
                    Value::Scalar("0.12345678901234568".into()),
                ),
            ])),
        });
        docs.push(unbound_yaml::Document {
            class_id: 114,
            file_id: 301,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(Map::from(vec![
                (
                    "m_Script".into(),
                    Value::Map(Map::from(vec![
                        ("m_FileID".into(), Value::Scalar("0".into())),
                        ("m_PathID".into(), Value::Scalar("22".into())),
                    ])),
                ),
                ("formatted".into(), Value::Scalar("1".into())),
                ("precise".into(), Value::Scalar("2.5".into())),
            ])),
        });

        let written =
            write_serialized_file("6000.0.71f1", 13, &docs, &[]).expect("write_serialized_file");
        let sf = SerializedFile::parse(&written.bytes).expect("parse");
        // 1 ParticleSystem + 1 Transform + 2 distinct MonoBehaviours = 4 (not 62).
        assert_eq!(
            sf.types.len(),
            4,
            "compatible built-in instances must merge into one TypeTree per class while distinct MonoBehaviour scripts stay isolated"
        );

        let decoded = documents_with(&written.bytes, |e| e.guid_hex()).expect("decode");
        assert_eq!(decoded.len(), docs.len());
        assert_eq!(
            decoded[0].body.get("lengthInSec").and_then(Value::as_str),
            Some("5.0")
        );
        assert_eq!(
            decoded[1].body.get("lengthInSec").and_then(Value::as_str),
            Some("2.5")
        );
        assert_eq!(
            decoded[0]
                .body
                .get("m_Bursts")
                .and_then(Value::as_seq)
                .map(|s| s.len()),
            Some(0)
        );
        assert_eq!(
            decoded[1]
                .body
                .get("m_Bursts")
                .and_then(Value::as_seq)
                .map(|s| s.len()),
            Some(1)
        );
        let mb0 = decoded.iter().find(|d| d.file_id == 300).unwrap();
        assert_eq!(
            mb0.body.get("formatted").and_then(Value::as_str),
            Some("1.00")
        );
        assert_eq!(
            mb0.body.get("precise").and_then(Value::as_str),
            Some("0.12345678901234568")
        );
    }

    #[test]
    fn serialized_file_index_parses_type_trees_lazily_and_borrows_common_strings() {
        let docs = vec![
            unbound_yaml::Document {
                class_id: 142,
                file_id: 1,
                stripped: false,
                type_name: "AssetBundle".to_string(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), Value::Scalar("lazy_bundle".into())),
                    (
                        "m_IsStreamedSceneAssetBundle".into(),
                        Value::Scalar("0".into()),
                    ),
                ])),
            },
            unbound_yaml::Document {
                class_id: 4,
                file_id: 2,
                stripped: false,
                type_name: "Transform".to_string(),
                body: Value::Map(Map::from(vec![(
                    "m_LocalPosition".into(),
                    Value::Map(Map::from(vec![
                        ("x".into(), Value::Scalar("1.0".into())),
                        ("y".into(), Value::Scalar("2.0".into())),
                        ("z".into(), Value::Scalar("3.0".into())),
                    ])),
                )])),
            },
            unbound_yaml::Document {
                class_id: 21,
                file_id: 3,
                stripped: false,
                type_name: "Material".to_string(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("Mat".into()),
                )])),
            },
            unbound_yaml::Document {
                class_id: 114,
                file_id: 4,
                stripped: false,
                type_name: "MonoBehaviour".to_string(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), Value::Scalar("WithRef".into())),
                    (
                        "references".into(),
                        Value::Map(Map::from(vec![(
                            "RefIds".into(),
                            Value::Seq(vec![Value::Map(Map::from(vec![
                                ("rid".into(), Value::Scalar("7".into())),
                                (
                                    "type".into(),
                                    Value::Map(Map::from(vec![
                                        ("class".into(), Value::Scalar("Payload".into())),
                                        ("ns".into(), Value::Scalar("Demo".into())),
                                        ("asm".into(), Value::Scalar("Game".into())),
                                    ])),
                                ),
                                (
                                    "data".into(),
                                    Value::Map(Map::from(vec![(
                                        "label".into(),
                                        Value::Scalar("lazy-ref-ok".into()),
                                    )])),
                                ),
                            ]))]),
                        )])),
                    ),
                ])),
            },
        ];

        let written =
            write_serialized_file("6000.0.71f1", 13, &docs, &[]).expect("write_serialized_file");
        let hdr_len = SerializedFileIndex::header_prefix_len(&written.bytes, written.bytes.len())
            .expect("header_prefix_len");
        let index = SerializedFileIndex::parse(&written.bytes[..hdr_len]).expect("parse index");
        assert_eq!(
            index.parsed_type_count(),
            0,
            "SerializedFileIndex::parse must not eagerly parse any TypeTree"
        );
        assert!(
            index.ref_types.get().is_none(),
            "SerializedFileIndex::parse must not eagerly parse ref_types"
        );

        // Decoding only class 142 (AssetBundle) parses only 1 TypeTree and leaves ref_types untouched.
        let hdr_docs = index
            .documents_with_object_filter(
                |off, len| Ok(Cow::Borrowed(&written.bytes[off..off + len])),
                |e| e.guid_hex(),
                |cid, _| cid == 142,
            )
            .expect("header filter");
        assert_eq!(hdr_docs.len(), 1);
        assert_eq!(
            hdr_docs[0].body.get("m_Name").and_then(Value::as_str),
            Some("lazy_bundle")
        );
        assert_eq!(index.parsed_type_count(), 1);
        assert!(index.ref_types.get().is_none());

        // Common Unity TypeNode strings (string, Array, int, char, size, data, m_Name) are borrowed.
        let ab_parsed = index.parsed_type(index.objects[0].type_index, 1).unwrap();
        assert!(
            ab_parsed
                .nodes
                .iter()
                .any(|n| matches!(&n.name, Cow::Borrowed(s) if *s == "m_Name")),
            "expected Unity common string m_Name to be Cow::Borrowed without heap allocation"
        );
        assert!(
            ab_parsed
                .nodes
                .iter()
                .any(|n| matches!(&n.type_name, Cow::Borrowed(s) if *s == "string")),
            "expected Unity common string type_name to be Cow::Borrowed"
        );

        // On-demand decode of the MonoBehaviour lazily parses its TypeTree and ref_types.
        let mb_docs = index
            .documents_with_object_filter(
                |off, len| Ok(Cow::Borrowed(&written.bytes[off..off + len])),
                |e| e.guid_hex(),
                |cid, _| cid == 114,
            )
            .expect("mb decode");
        assert_eq!(mb_docs.len(), 1);
        assert_eq!(index.parsed_type_count(), 2);
        assert!(index.ref_types.get().is_some());
        let label = mb_docs[0]
            .body
            .get("references")
            .and_then(|r| r.get("RefIds"))
            .and_then(Value::as_seq)
            .and_then(|s| s.first())
            .and_then(|e| e.get("data"))
            .and_then(|d| d.get("label"))
            .and_then(Value::as_str);
        assert_eq!(label, Some("lazy-ref-ok"));

        // Passing the full file buffer (including object payloads) to `SerializedFileIndex::parse`
        // must bound `raw_ref_buf` to the header's ref table rather than copying object payloads.
        let full_index = SerializedFileIndex::parse(&written.bytes).expect("parse full");
        assert!(
            full_index.raw_ref_buf.len() < hdr_len,
            "raw_ref_buf ({}) must stay strictly bounded to header ref table (< hdr_len {})",
            full_index.raw_ref_buf.len(),
            hdr_len
        );
    }

    #[test]
    fn write_serialized_file_keeps_typelessdata_and_non_empty_null_seq_distinct() {
        let mb_script = Value::Map(unbound_yaml::Map::from(vec![
            ("m_FileID".into(), Value::Scalar("0".into())),
            ("m_PathID".into(), Value::Scalar("55".into())),
        ]));
        let docs = vec![
            // Same MonoBehaviour script: doc 1 has binary `Value::Bytes` on `payload`,
            // doc 2 has non-hex string `"hello"` on `payload`. Merging would corrupt `"hello"`.
            unbound_yaml::Document {
                class_id: 114,
                file_id: 10,
                stripped: false,
                type_name: "MonoBehaviour".to_string(),
                body: Value::Map(unbound_yaml::Map::from(vec![
                    ("m_Script".into(), mb_script.clone()),
                    ("payload".into(), Value::Bytes(vec![0xde, 0xad, 0xbe, 0xef])),
                ])),
            },
            unbound_yaml::Document {
                class_id: 114,
                file_id: 11,
                stripped: false,
                type_name: "MonoBehaviour".to_string(),
                body: Value::Map(unbound_yaml::Map::from(vec![
                    ("m_Script".into(), mb_script.clone()),
                    ("payload".into(), Value::Scalar("hello".into())),
                ])),
            },
            // Same class: doc 3 has non-empty `[Value::Null]` (`- ` in YAML),
            // doc 4 has populated `Seq(Map)`. Merging would turn `[""]` into `[{x: "0"}]`.
            unbound_yaml::Document {
                class_id: 114,
                file_id: 12,
                stripped: false,
                type_name: "MonoBehaviour".to_string(),
                body: Value::Map(unbound_yaml::Map::from(vec![
                    ("m_Script".into(), mb_script.clone()),
                    ("items".into(), Value::Seq(vec![Value::Null])),
                ])),
            },
            unbound_yaml::Document {
                class_id: 114,
                file_id: 13,
                stripped: false,
                type_name: "MonoBehaviour".to_string(),
                body: Value::Map(unbound_yaml::Map::from(vec![
                    ("m_Script".into(), mb_script),
                    (
                        "items".into(),
                        Value::Seq(vec![Value::Map(unbound_yaml::Map::from(vec![(
                            "x".into(),
                            Value::Scalar("7".into()),
                        )]))]),
                    ),
                ])),
            },
        ];

        let written =
            write_serialized_file("6000.0.71f1", 13, &docs, &[]).expect("write_serialized_file");
        let parsed = SerializedFile::parse(&written.bytes).expect("parse");
        assert_eq!(
            parsed.types.len(),
            4,
            "TypelessData vs String and non-empty [Null] vs Seq(Map) must not merge"
        );

        let decoded = documents(&written.bytes).expect("decode");
        assert_eq!(
            decoded[0].body.get("payload"),
            Some(&Value::Bytes(vec![0xde, 0xad, 0xbe, 0xef]))
        );
        assert_eq!(
            decoded[1].body.get("payload").and_then(Value::as_str),
            Some("hello")
        );
        assert_eq!(
            decoded[2].body.get("items"),
            Some(&Value::Seq(vec![Value::Scalar(String::new())]))
        );
        assert_eq!(
            decoded[3]
                .body
                .get("items")
                .and_then(Value::as_seq)
                .and_then(|s| s.first())
                .and_then(|m| m.get("x"))
                .and_then(Value::as_str),
            Some("7")
        );
    }

    #[test]
    fn negative_zero_encodes_as_float_for_builtin_numeric_classes_only() {
        let clip_doc = unbound_yaml::Document {
            class_id: 74,
            file_id: 1,
            stripped: false,
            type_name: "AnimationClip".to_string(),
            body: Value::Map(unbound_yaml::Map::from(vec![
                ("m_Name".into(), Value::Scalar("NegZero".into())),
                (
                    "m_PositionCurves".into(),
                    Value::Seq(vec![Value::Map(unbound_yaml::Map::from(vec![
                        ("path".into(), Value::Scalar("Root".into())),
                        (
                            "curve".into(),
                            Value::Map(unbound_yaml::Map::from(vec![(
                                "m_Curve".into(),
                                Value::Seq(vec![
                                    Value::Map(unbound_yaml::Map::from(vec![
                                        ("time".into(), Value::Scalar("0".into())),
                                        (
                                            "value".into(),
                                            Value::Map(unbound_yaml::Map::from(vec![
                                                ("x".into(), Value::Scalar("-0".into())),
                                                ("y".into(), Value::Scalar("1.25".into())),
                                                ("z".into(), Value::Scalar("0".into())),
                                            ])),
                                        ),
                                    ])),
                                    Value::Map(unbound_yaml::Map::from(vec![
                                        ("time".into(), Value::Scalar("1".into())),
                                        (
                                            "value".into(),
                                            Value::Map(unbound_yaml::Map::from(vec![
                                                ("x".into(), Value::Scalar("0.5".into())),
                                                ("y".into(), Value::Scalar("-0".into())),
                                                ("z".into(), Value::Scalar("-0".into())),
                                            ])),
                                        ),
                                    ])),
                                ]),
                            )])),
                        ),
                    ]))]),
                ),
            ])),
        };
        let mb_doc = unbound_yaml::Document {
            class_id: 114,
            file_id: 2,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(unbound_yaml::Map::from(vec![
                (
                    "m_Script".into(),
                    Value::Map(unbound_yaml::Map::from(vec![
                        ("m_FileID".into(), Value::Scalar("0".into())),
                        ("m_PathID".into(), Value::Scalar("10".into())),
                    ])),
                ),
                // Control: user MonoBehaviour must not coerce formatted numeric strings like "-0".
                ("label".into(), Value::Scalar("-0".into())),
            ])),
        };

        let written = write_serialized_file("6000.0.71f1", 13, &[clip_doc, mb_doc], &[])
            .expect("write_serialized_file");
        let parsed = SerializedFile::parse(&written.bytes).expect("parse");

        let (_, clip_nodes) = parsed
            .types
            .iter()
            .find(|(class_id, _)| *class_id == 74)
            .expect("AnimationClip type tree");
        for axis in ["x", "y", "z"] {
            let node = clip_nodes
                .iter()
                .find(|n| n.name == axis)
                .expect("axis node");
            assert_eq!(
                node.type_name.as_ref(),
                "float",
                "AnimationClip axis `{axis}` with `-0` must stay float, not string"
            );
        }

        let (_, mb_nodes) = parsed
            .types
            .iter()
            .find(|(class_id, _)| *class_id == 114)
            .expect("MonoBehaviour type tree");
        let label_node = mb_nodes
            .iter()
            .find(|n| n.name == "label")
            .expect("label node");
        assert_eq!(
            label_node.type_name.as_ref(),
            "string",
            "MonoBehaviour `-0` scalar must remain string (control)"
        );

        let decoded = documents(&written.bytes).expect("decode");
        assert_eq!(
            decoded[1].body.get("label").and_then(Value::as_str),
            Some("-0")
        );
    }
}
