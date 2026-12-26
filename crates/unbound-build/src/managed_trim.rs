//! Type-aware ECMA-335 assembly reference & type-forwarder closure pruning for standalone Android
//! builds.
//!
//! Parses PE/CLI metadata (`AssemblyRef`, `TypeRef`, `ExportedType`, `TypeDef` count, and
//! ReadyToRun native header) directly in Rust without loading assemblies into CoreCLR. Pure
//! type-forwarder facades (`netstandard.dll`, `mscorlib.dll`, `System.dll`, `UnityEngine.*Module`)
//! are resolved at the `(Namespace, Name)` type level so referencing a single type through
//! `netstandard.dll` only pulls in the target BCL assembly that defines that type rather than
//! pulling in the entire .NET shared framework.

use crate::build_ios::UnityLinkRules;
use anyhow::{Result, bail};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

/// Default CLI / `BuildPipeline.BuildPlayer` managed trim mode for Android builds.
pub const DEFAULT_ANDROID_MANAGED_TRIM_MODE: &str = "auto";

/// User-configurable managed trimming mode for `unbound build android`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AndroidManagedTrimMode {
    /// `Full` for `--release` builds, `Off` for debug builds.
    #[default]
    Auto,
    /// Prune unreachable BCL/facade DLLs AND strip ReadyToRun native code from BCL DLLs.
    Full,
    /// Prune unreachable BCL/facade DLLs only (keep ReadyToRun native code).
    Assemblies,
    /// Strip ReadyToRun native code from BCL DLLs only (keep all BCL/facade DLLs).
    R2r,
    /// Disable both assembly pruning and ReadyToRun stripping.
    Off,
}

/// Concrete actions resolved from [`AndroidManagedTrimMode`] and `is_release`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedManagedTrim {
    pub prune_assemblies: bool,
    pub strip_r2r: bool,
}

impl AndroidManagedTrimMode {
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(Self::Auto),
            "full" | "all" | "on" | "true" => Ok(Self::Full),
            "assemblies" | "prune" => Ok(Self::Assemblies),
            "r2r" | "il" | "strip-r2r" => Ok(Self::R2r),
            "off" | "none" | "false" => Ok(Self::Off),
            other => bail!(
                "unsupported Android managed trim mode '{other}' \
                 (expected auto, full, assemblies, r2r, or off)"
            ),
        }
    }

    pub fn resolve(self, is_release: bool) -> ResolvedManagedTrim {
        match self {
            Self::Auto => ResolvedManagedTrim {
                prune_assemblies: is_release,
                strip_r2r: is_release,
            },
            Self::Full => ResolvedManagedTrim {
                prune_assemblies: true,
                strip_r2r: true,
            },
            Self::Assemblies => ResolvedManagedTrim {
                prune_assemblies: true,
                strip_r2r: false,
            },
            Self::R2r => ResolvedManagedTrim {
                prune_assemblies: false,
                strip_r2r: true,
            },
            Self::Off => ResolvedManagedTrim {
                prune_assemblies: false,
                strip_r2r: false,
            },
        }
    }
}

/// Parsed ECMA-335 dependency metadata from a single managed `.dll`.
#[derive(Debug, Clone, Default)]
pub struct AssemblyMetadata {
    pub has_r2r: bool,
    pub type_def_count: u32,
    pub is_pure_facade: bool,
    /// Lowercased simple names from the `AssemblyRef` (`0x23`) table.
    pub asm_refs: BTreeSet<String>,
    /// Target lowercased `AssemblyRef` name -> referenced `(namespace, name)` types (`0x01 TypeRef`).
    pub type_refs: BTreeMap<String, BTreeSet<(String, String)>>,
    /// Forwarded `(namespace, name)` -> target lowercased `AssemblyRef` name (`0x27 ExportedType`).
    pub exported_types: HashMap<(String, String), String>,
}

/// Outcome of type-aware BCL & facade pruning.
#[derive(Debug, Clone)]
pub struct ManagedTrimSelection {
    pub kept_managed: Vec<(String, PathBuf)>,
    pub pruned_managed: Vec<(String, PathBuf)>,
    pub kept_facades: Vec<(String, PathBuf)>,
    pub pruned_facades: Vec<(String, PathBuf)>,
    pub fallback_reason: Option<String>,
}

/// CoreCLR runtime and common reflection roots always kept when pruning Android BCL DLLs.
const CORE_RUNTIME_ROOTS: &[&str] = &[
    "system.private.corelib",
    "mscorlib",
    "netstandard",
    "system.runtime",
    "system.runtime.extensions",
    "system.runtime.interopservices",
    "system.runtime.compilerservices.unsafe",
    "system.runtime.numerics",
    "system.runtime.loader",
    "system.buffers",
    "system.memory",
    "system.numerics.vectors",
    "system.objectmodel",
    "system.threading",
    "system.threading.thread",
    "system.threading.threadpool",
    "system.threading.tasks",
    "system.threading.tasks.extensions",
    "system.threading.overlapped",
    "system.collections",
    "system.collections.concurrent",
    "system.collections.nongeneric",
    "system.collections.specialized",
    "system.linq",
    "system.reflection",
    "system.reflection.emit",
    "system.reflection.emit.ilgeneration",
    "system.reflection.emit.lightweight",
    "system.reflection.primitives",
    "system.reflection.typeextensions",
    "system.text.encoding",
    "system.text.encoding.extensions",
    "system.text.regularexpressions",
    "system.text.json",
    "system.text.encodings.web",
    "system.io",
    "system.io.filesystem",
    "system.io.filesystem.primitives",
    "system.io.compression",
    "system.io.compression.brotli",
    "system.io.memorymappedfiles",
    "system.globalization",
    "system.resources.resourcemanager",
    "system.diagnostics.debug",
    "system.diagnostics.stacktrace",
    "system.diagnostics.tracesource",
    "system.diagnostics.tracing",
    "system.diagnostics.process",
    "system.componentmodel",
    "system.componentmodel.primitives",
    "system.componentmodel.typeconverter",
    "system.private.uri",
    "microsoft.win32.primitives",
];

/// Networking & TLS assemblies dynamically resolved by CoreCLR's `SocketsHttpHandler` / Android
/// `SslStream` whenever HTTP/socket networking is reachable.
const NETWORKING_TLS_ROOTS: &[&str] = &[
    "system.net.http",
    "system.net.sockets",
    "system.net.security",
    "system.net.nameresolution",
    "system.net.requests",
    "system.net.networkinformation",
    "system.net.servicepoint",
    "system.net.primitives",
    "system.security.cryptography",
    "system.security.cryptography.primitives",
    "system.security.cryptography.x509certificates",
    "system.security.cryptography.algorithms",
    "system.security.cryptography.encoding",
    "system.security.cryptography.csp",
    "system.security.claims",
    "system.security.principal",
    "system.formats.asn1",
];

const NETWORKING_TRIGGERS: &[&str] = &[
    "system.net.http",
    "system.net.sockets",
    "system.net.primitives",
    "system.net.security",
    "unityengine.unitywebrequestmodule",
];

/// Reflection targets commonly instantiated dynamically by Newtonsoft.Json when present.
const NEWTONSOFT_REFLECTION_ROOTS: &[&str] = &[
    "system.linq.expressions",
    "system.runtime.serialization.primitives",
    "system.runtime.serialization.formatters",
    "system.xml.readerwriter",
    "system.private.xml",
];

#[inline]
fn le_u16(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(off..off + 2)?.try_into().ok()?))
}

#[inline]
fn le_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

#[inline]
fn le_u64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off + 8)?.try_into().ok()?))
}

#[inline]
fn read_idx(b: &[u8], off: usize, size: usize) -> Option<u32> {
    match size {
        2 => le_u16(b, off).map(u32::from),
        4 => le_u32(b, off),
        _ => None,
    }
}

/// Parses ECMA-335 `AssemblyRef`, `TypeRef`, and `ExportedType` metadata tables from raw PE/CLI
/// DLL bytes. Returns `None` if `data` is not a valid managed PE/CLI assembly.
pub fn parse_assembly_metadata(data: &[u8]) -> Option<AssemblyMetadata> {
    if data.len() < 64 || &data[..2] != b"MZ" {
        return None;
    }
    let pe = le_u32(data, 60)? as usize;
    if data.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let n_sec = le_u16(data, pe + 6)? as usize;
    let opt_sz = le_u16(data, pe + 20)? as usize;
    let opt = pe.checked_add(24)?;
    let magic = le_u16(data, opt)?;
    let dirs_off = opt.checked_add(match magic {
        0x10b => 96,
        0x20b => 112,
        _ => return None,
    })?;
    let cli_rva = le_u32(data, dirs_off + 14 * 8)?;
    if cli_rva == 0 {
        return None;
    }

    let sec_off = opt.checked_add(opt_sz)?;
    let mut sections: Vec<(u32, u32, u32)> = Vec::with_capacity(n_sec);
    for i in 0..n_sec {
        let base = sec_off.checked_add(i * 40)?;
        let vsz = le_u32(data, base + 8)?;
        let va = le_u32(data, base + 12)?;
        let rsz = le_u32(data, base + 16)?;
        let ra = le_u32(data, base + 20)?;
        sections.push((va, vsz.max(rsz), ra));
    }
    let rva2off = |rva: u32| -> Option<usize> {
        sections.iter().find_map(|&(va, span, ra)| {
            (rva >= va && rva < va.saturating_add(span))
                .then(|| (ra as usize).saturating_add((rva - va) as usize))
        })
    };

    let cli_off = rva2off(cli_rva)?;
    let meta_rva = le_u32(data, cli_off + 8)?;
    let meta_sz = le_u32(data, cli_off + 12)?;
    let r2r_sz = le_u32(data, cli_off + 68).unwrap_or(0);
    if meta_rva == 0 || meta_sz < 20 {
        return None;
    }
    let meta_off = rva2off(meta_rva)?;
    if data.get(meta_off..meta_off + 4)? != b"BSJB" {
        return None;
    }
    let ver_len = le_u32(data, meta_off + 12)? as usize;
    let mut off = meta_off.checked_add(16)?.checked_add((ver_len + 3) & !3)?;
    let n_streams = le_u16(data, off + 2)? as usize;
    off += 4;

    let mut tables_stream: Option<(usize, usize)> = None;
    let mut strings_stream: Option<(usize, usize)> = None;
    for _ in 0..n_streams {
        let soff = le_u32(data, off)? as usize;
        let ssz = le_u32(data, off + 4)? as usize;
        off += 8;
        let tail = data.get(off..)?;
        let nul = tail.iter().position(|&b| b == 0)?;
        let name = &tail[..nul];
        off = off.checked_add((nul + 4) & !3)?;
        let abs = meta_off.checked_add(soff)?;
        if abs.checked_add(ssz)? > data.len() {
            return None;
        }
        if name == b"#~" || name == b"#-" {
            tables_stream = Some((abs, ssz));
        } else if name == b"#Strings" {
            strings_stream = Some((abs, ssz));
        }
    }

    let (t_off, _t_sz) = tables_stream?;
    let (str_off, str_sz) = strings_stream?;
    let get_str = |idx: u32| -> String {
        let idx = idx as usize;
        if idx == 0 || idx >= str_sz {
            return String::new();
        }
        let slice = &data[str_off + idx..str_off + str_sz];
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        String::from_utf8_lossy(&slice[..end]).into_owned()
    };

    let heap_sizes = *data.get(t_off + 6)?;
    let str_ix = if (heap_sizes & 1) != 0 { 4 } else { 2 };
    let guid_ix = if (heap_sizes & 2) != 0 { 4 } else { 2 };
    let blob_ix = if (heap_sizes & 4) != 0 { 4 } else { 2 };
    let valid = le_u64(data, t_off + 8)?;

    let mut pos = t_off.checked_add(24)?;
    let mut counts = [0u32; 64];
    for (tid, slot) in counts.iter_mut().enumerate() {
        if ((valid >> tid) & 1) != 0 {
            *slot = le_u32(data, pos)?;
            pos += 4;
        }
    }
    // Uncompressed `#-` streams may include a 4-byte extra-data word after row counts.
    if (heap_sizes & 0x40) != 0 {
        pos = pos.checked_add(4)?;
    }

    let tid_ix = |t: usize| -> usize { if counts[t] >= (1 << 16) { 4 } else { 2 } };
    let coded = |bits: u32, tables: &[usize]| -> usize {
        let max_rows = tables.iter().map(|&t| counts[t]).max().unwrap_or(0);
        if max_rows >= (1u32 << (16 - bits)) {
            4
        } else {
            2
        }
    };

    let tdor = coded(2, &[0x02, 0x01, 0x1b]);
    let hc = coded(2, &[0x04, 0x08, 0x17]);
    let hca = coded(
        5,
        &[
            0x06, 0x04, 0x01, 0x02, 0x08, 0x09, 0x0a, 0x00, 0x0e, 0x17, 0x14, 0x11, 0x1a, 0x1b,
            0x20, 0x23, 0x26, 0x27, 0x28, 0x2a, 0x2c, 0x2b,
        ],
    );
    let hfm = coded(1, &[0x04, 0x08]);
    let hds = coded(2, &[0x02, 0x06, 0x20]);
    let mrp = coded(3, &[0x02, 0x01, 0x1a, 0x06, 0x1b]);
    let hs = coded(1, &[0x14, 0x17]);
    let mdor = coded(1, &[0x06, 0x0a]);
    let mf = coded(1, &[0x04, 0x06]);
    let imp = coded(2, &[0x26, 0x23, 0x27]);
    let cat = coded(3, &[0x06, 0x0a]);
    let rs = coded(2, &[0x00, 0x1a, 0x23, 0x01]);
    let tomd = coded(1, &[0x02, 0x06]);

    let row_sizes: [usize; 0x2d] = [
        2 + str_ix + guid_ix * 3,                            // 0x00 Module
        rs + str_ix * 2,                                     // 0x01 TypeRef
        4 + str_ix * 2 + tdor + tid_ix(0x04) + tid_ix(0x06), // 0x02 TypeDef
        tid_ix(0x04),                                        // 0x03 FieldPtr
        2 + str_ix + blob_ix,                                // 0x04 Field
        tid_ix(0x06),                                        // 0x05 MethodPtr
        4 + 2 + 2 + str_ix + blob_ix + tid_ix(0x08),         // 0x06 MethodDef
        tid_ix(0x08),                                        // 0x07 ParamPtr
        2 + 2 + str_ix,                                      // 0x08 Param
        tid_ix(0x02) + tdor,                                 // 0x09 InterfaceImpl
        mrp + str_ix + blob_ix,                              // 0x0a MemberRef
        2 + hc + blob_ix,                                    // 0x0b Constant
        hca + cat + blob_ix,                                 // 0x0c CustomAttribute
        hfm + blob_ix,                                       // 0x0d FieldMarshal
        2 + hds + blob_ix,                                   // 0x0e DeclSecurity
        2 + 4 + tid_ix(0x02),                                // 0x0f ClassLayout
        4 + tid_ix(0x04),                                    // 0x10 FieldLayout
        blob_ix,                                             // 0x11 StandAloneSig
        tid_ix(0x02) + tid_ix(0x14),                         // 0x12 EventMap
        tid_ix(0x14),                                        // 0x13 EventPtr
        2 + str_ix + tdor,                                   // 0x14 Event
        tid_ix(0x02) + tid_ix(0x17),                         // 0x15 PropertyMap
        tid_ix(0x17),                                        // 0x16 PropertyPtr
        2 + str_ix + blob_ix,                                // 0x17 Property
        2 + tid_ix(0x06) + hs,                               // 0x18 MethodSemantics
        tid_ix(0x02) + mdor + mdor,                          // 0x19 MethodImpl
        str_ix,                                              // 0x1a ModuleRef
        blob_ix,                                             // 0x1b TypeSpec
        2 + mf + str_ix + tid_ix(0x1a),                      // 0x1c ImplMap
        4 + tid_ix(0x04),                                    // 0x1d FieldRVA
        8,                                      // 0x1e ENCLog (Token u32 + FuncCode u32)
        4,                                      // 0x1f ENCMap
        4 + 8 + 4 + blob_ix + str_ix * 2,       // 0x20 Assembly
        4,                                      // 0x21 AssemblyProcessor
        12,                                     // 0x22 AssemblyOS
        8 + 4 + blob_ix + str_ix * 2 + blob_ix, // 0x23 AssemblyRef
        4 + tid_ix(0x23),                       // 0x24 AssemblyRefProcessor
        12 + tid_ix(0x23),                      // 0x25 AssemblyRefOS
        4 + str_ix + blob_ix,                   // 0x26 File
        4 + 4 + str_ix * 2 + imp,               // 0x27 ExportedType
        4 + 4 + str_ix + imp,                   // 0x28 ManifestResource
        tid_ix(0x02) * 2,                       // 0x29 NestedClass
        2 + 2 + tomd + str_ix,                  // 0x2a GenericParam
        mdor + blob_ix,                         // 0x2b MethodSpec
        tid_ix(0x2a) + tdor,                    // 0x2c GenericParamConstraint
    ];

    let mut type_refs_raw: Vec<(u32, u32, String, String)> = Vec::new();
    let mut asm_refs_vec: Vec<String> = Vec::new();
    let mut exported_raw: Vec<(u32, u32, String, String)> = Vec::new();

    for (tid, &rsz) in row_sizes.iter().enumerate() {
        let cnt = counts[tid] as usize;
        if cnt == 0 {
            continue;
        }
        let table_bytes = cnt.checked_mul(rsz)?;
        if pos.checked_add(table_bytes)? > data.len() {
            return None;
        }
        match tid {
            0x01 => {
                type_refs_raw.reserve(cnt);
                for r in 0..cnt {
                    let row = pos + r * rsz;
                    let scope = read_idx(data, row, rs)?;
                    let tname = get_str(read_idx(data, row + rs, str_ix)?);
                    let tns = get_str(read_idx(data, row + rs + str_ix, str_ix)?);
                    type_refs_raw.push((scope & 3, scope >> 2, tns, tname));
                }
            }
            0x23 => {
                asm_refs_vec.reserve(cnt);
                for r in 0..cnt {
                    let row = pos + r * rsz;
                    let name_idx = read_idx(data, row + 8 + 4 + blob_ix, str_ix)?;
                    asm_refs_vec.push(get_str(name_idx).to_ascii_lowercase());
                }
            }
            0x27 => {
                exported_raw.reserve(cnt);
                for r in 0..cnt {
                    let row = pos + r * rsz;
                    let tname = get_str(read_idx(data, row + 8, str_ix)?);
                    let tns = get_str(read_idx(data, row + 8 + str_ix, str_ix)?);
                    let impv = read_idx(data, row + 8 + str_ix * 2, imp)?;
                    exported_raw.push((impv & 3, impv >> 2, tns, tname));
                }
            }
            _ => {}
        }
        pos += table_bytes;
    }

    // Resolve TypeRef chains (including nested TypeRefs) to their top-level AssemblyRef scope.
    let mut type_refs: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
    for start_idx in 0..type_refs_raw.len() {
        let mut idx = start_idx;
        let mut steps = 0usize;
        while steps < 32 {
            steps += 1;
            let (tag, rid, ref tns, ref tname) = type_refs_raw[idx];
            match tag {
                // ResolutionScope::AssemblyRef (1-based)
                2 => {
                    let ri = rid as usize;
                    if ri >= 1 && ri <= asm_refs_vec.len() {
                        type_refs
                            .entry(asm_refs_vec[ri - 1].clone())
                            .or_default()
                            .insert((tns.clone(), tname.clone()));
                    }
                    break;
                }
                // ResolutionScope::TypeRef (nested type, 1-based)
                3 => {
                    let ri = rid as usize;
                    if ri >= 1 && ri <= type_refs_raw.len() && ri - 1 != idx {
                        idx = ri - 1;
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
    }

    // Record top-level ExportedType rows (`Implementation::AssemblyRef`, tag == 1).
    // Nested ExportedType rows (`Implementation::ExportedType`, tag == 2) carry an empty
    // namespace and must NOT be inserted under `("", nested_name)` where they could clobber a
    // top-level global-namespace type; nested `TypeRef`s already resolve up to their enclosing
    // top-level `TypeRef` before querying `exported_types`.
    let mut exported_types: HashMap<(String, String), String> =
        HashMap::with_capacity(exported_raw.len());
    for (tag, rid, tns, tname) in &exported_raw {
        if *tag == 1 {
            let ri = *rid as usize;
            if ri >= 1 && ri <= asm_refs_vec.len() {
                exported_types.insert((tns.clone(), tname.clone()), asm_refs_vec[ri - 1].clone());
            }
        }
    }

    let type_def_count = counts[0x02];
    // Pure type-forwarder facades (`netstandard.dll`, `mscorlib.dll`, `System.dll`,
    // `UnityEngine.*Module.dll`) define only `<Module>` (`type_def_count <= 1`) and forward types
    // via `ExportedType`.
    let is_pure_facade = type_def_count <= 1 && !exported_types.is_empty();
    let asm_refs: BTreeSet<String> = asm_refs_vec.into_iter().filter(|s| !s.is_empty()).collect();

    Some(AssemblyMetadata {
        has_r2r: r2r_sz > 0,
        type_def_count,
        is_pure_facade,
        asm_refs,
        type_refs,
        exported_types,
    })
}

fn stem_lower(name: &str) -> String {
    let trimmed = name
        .strip_suffix(".dll")
        .or_else(|| name.strip_suffix(".DLL"))
        .unwrap_or(name);
    trimmed.to_ascii_lowercase()
}

fn is_unbound_host_assembly(stem: &str) -> bool {
    stem.starts_with("unbound.")
        || stem == "unityengine.coremodule"
        || stem == "unityengine"
        || stem == "system.private.corelib"
}

fn is_core_facade_assembly(stem: &str) -> bool {
    matches!(
        stem,
        "netstandard" | "mscorlib" | "system.runtime" | "system"
    )
}

/// Simple `*` glob matcher for Unity `link.xml` `<type fullname="...">` wildcard patterns.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// Computes the reachable subset of `managed_dlls` (.NET BCL) and `facade_dlls`
/// (`UnityEngine.*Module.dll`) via type-aware ECMA-335 assembly reference and `ExportedType`
/// forwarder closure starting from `game_dll_paths`, Unbound host assemblies, `link_rules`, and
/// the curated runtime/reflection root set.
///
/// If any root game assembly cannot be parsed as a valid ECMA-335 assembly, falls back safely to
/// keeping every managed and facade assembly.
pub fn compute_reachable_managed_assemblies(
    game_dll_paths: &[PathBuf],
    managed_dlls: &[(String, PathBuf)],
    facade_dlls: &[(String, PathBuf)],
    link_rules: &UnityLinkRules,
) -> ManagedTrimSelection {
    let keep_all = |reason: String| ManagedTrimSelection {
        kept_managed: managed_dlls.to_vec(),
        pruned_managed: Vec::new(),
        kept_facades: facade_dlls.to_vec(),
        pruned_facades: Vec::new(),
        fallback_reason: Some(reason),
    };

    // Parse all candidate assemblies in parallel.
    let mut to_parse: Vec<(String, PathBuf, bool)> =
        Vec::with_capacity(game_dll_paths.len() + managed_dlls.len() + facade_dlls.len());
    for p in game_dll_paths {
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            to_parse.push((stem_lower(name), p.clone(), true));
        }
    }
    for (name, p) in managed_dlls {
        to_parse.push((stem_lower(name), p.clone(), false));
    }
    for (name, p) in facade_dlls {
        to_parse.push((stem_lower(name), p.clone(), false));
    }

    let parsed: Vec<(String, PathBuf, bool, Option<AssemblyMetadata>)> = to_parse
        .into_par_iter()
        .map(|(stem, path, is_game)| {
            let meta = fs::read(&path)
                .ok()
                .and_then(|bytes| parse_assembly_metadata(&bytes));
            (stem, path, is_game, meta)
        })
        .collect();

    let mut by_stem: HashMap<String, AssemblyMetadata> = HashMap::with_capacity(parsed.len());
    let mut game_stems: HashSet<String> = HashSet::with_capacity(game_dll_paths.len());
    for (stem, path, is_game, meta_opt) in parsed {
        if is_game {
            game_stems.insert(stem.clone());
        }
        match meta_opt {
            Some(meta) => {
                // Prefer game or non-facade implementation metadata if a stem appears twice
                // (e.g. a facade copy of netstandard alongside the BCL copy).
                by_stem
                    .entry(stem)
                    .and_modify(|existing| {
                        if existing.is_pure_facade && !meta.is_pure_facade {
                            *existing = meta.clone();
                        }
                    })
                    .or_insert(meta);
            }
            None if is_game
                || is_unbound_host_assembly(&stem)
                || is_core_facade_assembly(&stem) =>
            {
                return keep_all(format!(
                    "could not parse ECMA-335 metadata of required assembly {}",
                    path.display()
                ));
            }
            None => {}
        }
    }

    let mut needed_assemblies: HashSet<String> = HashSet::new();
    let mut preserve_all_facades: HashSet<String> = HashSet::new();

    // 1. All game assemblies are roots.
    for stem in &game_stems {
        needed_assemblies.insert(stem.clone());
    }
    // 2. All Unbound host / core engine assemblies in managed_dlls are roots.
    for (name, _) in managed_dlls {
        let stem = stem_lower(name);
        if is_unbound_host_assembly(&stem) {
            needed_assemblies.insert(stem);
        }
    }
    // 3. Curated CoreCLR runtime & reflection roots.
    for &root in CORE_RUNTIME_ROOTS {
        needed_assemblies.insert(root.to_string());
    }
    // 4. Unity `link.xml` preserved assemblies & specific type/namespace rules.
    let mut needed_types: HashSet<(String, (String, String))> = HashSet::new();
    for (asm_lower, rule) in &link_rules.assemblies {
        needed_assemblies.insert(asm_lower.clone());
        if rule.preserve_all {
            preserve_all_facades.insert(asm_lower.clone());
        }
        for (type_full, mode) in &rule.types {
            if mode == "nothing" {
                continue;
            }
            if type_full == "*" {
                preserve_all_facades.insert(asm_lower.clone());
            } else if let Some(prefix) = type_full.strip_suffix(".*") {
                if let Some(meta) = by_stem.get(asm_lower) {
                    for (ns, name) in meta.exported_types.keys() {
                        if ns == prefix || ns.starts_with(&format!("{prefix}.")) {
                            needed_types.insert((asm_lower.clone(), (ns.clone(), name.clone())));
                        }
                    }
                }
            } else if type_full.contains('*') {
                if let Some(meta) = by_stem.get(asm_lower) {
                    for (ns, name) in meta.exported_types.keys() {
                        let full = if ns.is_empty() {
                            name.clone()
                        } else {
                            format!("{ns}.{name}")
                        };
                        if wildcard_match(type_full, &full) {
                            needed_types.insert((asm_lower.clone(), (ns.clone(), name.clone())));
                        }
                    }
                }
            } else {
                // Strip nested type suffix (`Outer/Inner` or `Outer+Inner`) to top-level type.
                let top = type_full
                    .split(['/', '+'])
                    .next()
                    .unwrap_or(type_full)
                    .trim();
                let (ns, name) = match top.rsplit_once('.') {
                    Some((ns, n)) => (ns.to_string(), n.to_string()),
                    None => (String::new(), top.to_string()),
                };
                if !name.is_empty() {
                    needed_types.insert((asm_lower.clone(), (ns, name)));
                }
            }
        }
    }
    let mut processed_non_facade: HashSet<String> = HashSet::new();
    let mut processed_types: HashSet<(String, (String, String))> = HashSet::new();
    let mut networking_roots_added = false;
    let mut newtonsoft_roots_added = false;

    loop {
        let mut changed = false;

        // Conditional subsystem roots triggered by reachability.
        if !networking_roots_added
            && NETWORKING_TRIGGERS
                .iter()
                .any(|&t| needed_assemblies.contains(t))
        {
            networking_roots_added = true;
            for &r in NETWORKING_TLS_ROOTS {
                if needed_assemblies.insert(r.to_string()) {
                    changed = true;
                }
            }
        }
        if !newtonsoft_roots_added && needed_assemblies.contains("newtonsoft.json") {
            newtonsoft_roots_added = true;
            for &r in NEWTONSOFT_REFLECTION_ROOTS {
                if needed_assemblies.insert(r.to_string()) {
                    changed = true;
                }
            }
        }

        let current_asms: Vec<String> = needed_assemblies.iter().cloned().collect();
        for asm in current_asms {
            if processed_non_facade.contains(&asm) {
                continue;
            }
            let Some(meta) = by_stem.get(&asm) else {
                continue;
            };
            let expand_as_impl = !meta.is_pure_facade
                || game_stems.contains(&asm)
                || preserve_all_facades.contains(&asm);
            if !expand_as_impl {
                continue;
            }
            processed_non_facade.insert(asm.clone());
            changed = true;

            for ref_asm in &meta.asm_refs {
                if by_stem.contains_key(ref_asm) && needed_assemblies.insert(ref_asm.clone()) {
                    changed = true;
                }
            }
            for (ref_asm, tns) in &meta.type_refs {
                for tn in tns {
                    if needed_types.insert((ref_asm.clone(), tn.clone())) {
                        changed = true;
                    }
                }
            }
            // If a facade was explicitly marked preserve="all" in link.xml, keep all its
            // forwarded targets too.
            if preserve_all_facades.contains(&asm) {
                for target_asm in meta.exported_types.values() {
                    if by_stem.contains_key(target_asm)
                        && needed_assemblies.insert(target_asm.clone())
                    {
                        changed = true;
                    }
                }
            }
        }

        let pending_types: Vec<(String, (String, String))> =
            needed_types.difference(&processed_types).cloned().collect();
        for req in pending_types {
            processed_types.insert(req.clone());
            let (ref_asm, tn) = req;
            let Some(meta) = by_stem.get(&ref_asm) else {
                continue;
            };
            if needed_assemblies.insert(ref_asm.clone()) {
                changed = true;
            }
            if let Some(target_asm) = meta.exported_types.get(&tn)
                && by_stem.contains_key(target_asm)
            {
                if needed_assemblies.insert(target_asm.clone()) {
                    changed = true;
                }
                if by_stem
                    .get(target_asm)
                    .is_some_and(|m| !m.exported_types.is_empty())
                    && needed_types.insert((target_asm.clone(), tn))
                {
                    changed = true;
                }
            }
        }

        if !changed {
            break;
        }
    }

    let mut kept_managed = Vec::with_capacity(managed_dlls.len());
    let mut pruned_managed = Vec::new();
    for (name, path) in managed_dlls {
        let stem = stem_lower(name);
        if needed_assemblies.contains(&stem) || !by_stem.contains_key(&stem) {
            kept_managed.push((name.clone(), path.clone()));
        } else {
            pruned_managed.push((name.clone(), path.clone()));
        }
    }

    let mut kept_facades = Vec::with_capacity(facade_dlls.len());
    let mut pruned_facades = Vec::new();
    for (name, path) in facade_dlls {
        let stem = stem_lower(name);
        if needed_assemblies.contains(&stem) || !by_stem.contains_key(&stem) {
            kept_facades.push((name.clone(), path.clone()));
        } else {
            pruned_facades.push((name.clone(), path.clone()));
        }
    }

    ManagedTrimSelection {
        kept_managed,
        pruned_managed,
        kept_facades,
        pruned_facades,
        fallback_reason: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_ios::parse_unity_link_xml_into;

    /// Builds a minimal synthetic PE32/PE32+ ECMA-335 `.dll` in memory with full control over
    /// `TypeRef` scope tags (`(tag, rid, ns, name)`), `ExportedType` implementation tags
    /// (`(tag, rid, ns, name)`), `ENCLog` (`0x1e`) rows, PE32 vs PE32+, and `#-` extra-data word.
    #[allow(clippy::too_many_arguments)]
    fn build_synthetic_dll_ex(
        pe32: bool,
        uncompressed_stream_with_extra_data: bool,
        enc_log_rows: u32,
        type_def_count: u32,
        asm_refs: &[&str],
        type_refs: &[(u32, u32, &str, &str)],
        exported_types: &[(u32, u32, &str, &str)],
        has_r2r: bool,
    ) -> Vec<u8> {
        let mut strings = vec![0u8];
        let mut intern = |s: &str| -> u16 {
            if s.is_empty() {
                return 0;
            }
            let off = strings.len() as u16;
            strings.extend_from_slice(s.as_bytes());
            strings.push(0);
            off
        };

        let asm_ref_str_offs: Vec<u16> = asm_refs.iter().map(|s| intern(s)).collect();
        let tr_offs: Vec<(u32, u32, u16, u16)> = type_refs
            .iter()
            .map(|(tag, rid, ns, nm)| (*tag, *rid, intern(ns), intern(nm)))
            .collect();
        let et_offs: Vec<(u32, u32, u16, u16)> = exported_types
            .iter()
            .map(|(tag, rid, ns, nm)| (*tag, *rid, intern(ns), intern(nm)))
            .collect();
        while !strings.len().is_multiple_of(4) {
            strings.push(0);
        }

        let mut valid: u64 = 0;
        let mut row_counts: Vec<u32> = Vec::new();
        if !tr_offs.is_empty() {
            valid |= 1u64 << 0x01;
            row_counts.push(tr_offs.len() as u32);
        }
        if type_def_count > 0 {
            valid |= 1u64 << 0x02;
            row_counts.push(type_def_count);
        }
        if enc_log_rows > 0 {
            valid |= 1u64 << 0x1e;
            row_counts.push(enc_log_rows);
        }
        if !asm_ref_str_offs.is_empty() {
            valid |= 1u64 << 0x23;
            row_counts.push(asm_ref_str_offs.len() as u32);
        }
        if !et_offs.is_empty() {
            valid |= 1u64 << 0x27;
            row_counts.push(et_offs.len() as u32);
        }

        let mut tables = Vec::new();
        tables.extend_from_slice(&0u32.to_le_bytes()); // Reserved
        tables.push(2); // MajorVersion
        tables.push(0); // MinorVersion
        tables.push(if uncompressed_stream_with_extra_data {
            0x40
        } else {
            0
        }); // HeapSizes (all 2-byte, optional 0x40 extra-data bit)
        tables.push(1); // Reserved
        tables.extend_from_slice(&valid.to_le_bytes());
        tables.extend_from_slice(&0u64.to_le_bytes()); // Sorted
        for rc in &row_counts {
            tables.extend_from_slice(&rc.to_le_bytes());
        }
        if uncompressed_stream_with_extra_data {
            tables.extend_from_slice(&0x1234_5678u32.to_le_bytes());
        }
        // 0x01 TypeRef: rs(2) + name(2) + ns(2)
        for &(tag, rid, ns_off, nm_off) in &tr_offs {
            let scope = ((rid << 2) | (tag & 3)) as u16;
            tables.extend_from_slice(&scope.to_le_bytes());
            tables.extend_from_slice(&nm_off.to_le_bytes());
            tables.extend_from_slice(&ns_off.to_le_bytes());
        }
        // 0x02 TypeDef: flags(4) + name(2) + ns(2) + extends(2) + field(2) + method(2) = 14 bytes
        for _ in 0..type_def_count {
            tables.extend_from_slice(&[0u8; 14]);
        }
        // 0x1e ENCLog: Token(4) + FuncCode(4) = 8 bytes
        for _ in 0..enc_log_rows {
            tables.extend_from_slice(&[0xAAu8; 8]);
        }
        // 0x23 AssemblyRef: ver(8) + flags(4) + pubkey(2) + name(2) + culture(2) + hash(2) = 20 bytes
        for &nm_off in &asm_ref_str_offs {
            tables.extend_from_slice(&[0u8; 14]);
            tables.extend_from_slice(&nm_off.to_le_bytes());
            tables.extend_from_slice(&[0u8; 4]);
        }
        // 0x27 ExportedType: flags(4) + typedefid(4) + name(2) + ns(2) + imp(2) = 14 bytes
        for &(tag, rid, ns_off, nm_off) in &et_offs {
            tables.extend_from_slice(&[0u8; 8]);
            tables.extend_from_slice(&nm_off.to_le_bytes());
            tables.extend_from_slice(&ns_off.to_le_bytes());
            let imp = ((rid << 2) | (tag & 3)) as u16;
            tables.extend_from_slice(&imp.to_le_bytes());
        }
        while !tables.len().is_multiple_of(4) {
            tables.push(0);
        }

        // Metadata root ("BSJB")
        let ver = b"v4.0.30319\0\0"; // 12 bytes (4-byte aligned)
        let mut meta = Vec::new();
        meta.extend_from_slice(b"BSJB");
        meta.extend_from_slice(&1u16.to_le_bytes());
        meta.extend_from_slice(&1u16.to_le_bytes());
        meta.extend_from_slice(&0u32.to_le_bytes());
        meta.extend_from_slice(&(ver.len() as u32).to_le_bytes());
        meta.extend_from_slice(ver);
        meta.extend_from_slice(&0u16.to_le_bytes()); // flags
        meta.extend_from_slice(&2u16.to_le_bytes()); // 2 streams

        // Stream headers: "#~\0\0" or "#-\0\0" (4 bytes) and "#Strings\0\0\0\0" (12 bytes)
        let header_end = meta.len() + (8 + 4) + (8 + 12);
        let tables_off = header_end as u32;
        let strings_off = tables_off + tables.len() as u32;
        meta.extend_from_slice(&tables_off.to_le_bytes());
        meta.extend_from_slice(&(tables.len() as u32).to_le_bytes());
        meta.extend_from_slice(if uncompressed_stream_with_extra_data {
            b"#-\0\0"
        } else {
            b"#~\0\0"
        });
        meta.extend_from_slice(&strings_off.to_le_bytes());
        meta.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        meta.extend_from_slice(b"#Strings\0\0\0\0");
        meta.extend_from_slice(&tables);
        meta.extend_from_slice(&strings);

        // Assemble minimal PE32 or PE32+ image with 1 section at RVA 0x2000, file offset 0x200.
        let mut pe = vec![0u8; 0x200];
        pe[0..2].copy_from_slice(b"MZ");
        pe[60..64].copy_from_slice(&0x80u32.to_le_bytes());
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        let (opt_size, magic, dirs_rel) = if pe32 {
            (224u16, 0x10bu16, 96usize)
        } else {
            (240u16, 0x20bu16, 112usize)
        };
        pe[0x94..0x96].copy_from_slice(&opt_size.to_le_bytes());
        let opt = 0x98;
        pe[opt..opt + 2].copy_from_slice(&magic.to_le_bytes());
        let cli_rva: u32 = 0x2000;
        let dirs = opt + dirs_rel;
        pe[dirs + 14 * 8..dirs + 14 * 8 + 4].copy_from_slice(&cli_rva.to_le_bytes());
        pe[dirs + 14 * 8 + 4..dirs + 14 * 8 + 8].copy_from_slice(&72u32.to_le_bytes());

        let sec = opt + (opt_size as usize);
        let sec_size = (72 + meta.len()) as u32;
        pe[sec..sec + 5].copy_from_slice(b".text");
        pe[sec + 8..sec + 12].copy_from_slice(&sec_size.to_le_bytes());
        pe[sec + 12..sec + 16].copy_from_slice(&cli_rva.to_le_bytes());
        pe[sec + 16..sec + 20].copy_from_slice(&sec_size.to_le_bytes());
        pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());

        // CLI header (72 bytes) at file offset 0x200
        let mut cli = [0u8; 72];
        cli[0..4].copy_from_slice(&72u32.to_le_bytes());
        cli[8..12].copy_from_slice(&(cli_rva + 72).to_le_bytes());
        cli[12..16].copy_from_slice(&(meta.len() as u32).to_le_bytes());
        if has_r2r {
            cli[64..68].copy_from_slice(&0x3000u32.to_le_bytes());
            cli[68..72].copy_from_slice(&16u32.to_le_bytes());
        }
        pe.extend_from_slice(&cli);
        pe.extend_from_slice(&meta);
        pe
    }

    /// Builds a minimal synthetic PE32+ ECMA-335 `.dll` in memory containing the specified
    /// `TypeDef` count, `AssemblyRef` names, `TypeRef` entries `(asm_ref_1based, ns, name)`,
    /// and `ExportedType` entries `(asm_ref_1based, ns, name)`.
    fn build_synthetic_dll(
        type_def_count: u32,
        asm_refs: &[&str],
        type_refs: &[(u32, &str, &str)],
        exported_types: &[(u32, &str, &str)],
        has_r2r: bool,
    ) -> Vec<u8> {
        let tr: Vec<(u32, u32, &str, &str)> = type_refs
            .iter()
            .map(|&(r, ns, nm)| (2, r, ns, nm))
            .collect();
        let et: Vec<(u32, u32, &str, &str)> = exported_types
            .iter()
            .map(|&(r, ns, nm)| (1, r, ns, nm))
            .collect();
        build_synthetic_dll_ex(false, false, 0, type_def_count, asm_refs, &tr, &et, has_r2r)
    }

    #[test]
    fn trim_mode_parsing_and_release_defaults() {
        let auto_rel = AndroidManagedTrimMode::parse("auto").unwrap().resolve(true);
        assert!(auto_rel.prune_assemblies && auto_rel.strip_r2r);

        let auto_dbg = AndroidManagedTrimMode::parse("auto")
            .unwrap()
            .resolve(false);
        assert!(!auto_dbg.prune_assemblies && !auto_dbg.strip_r2r);

        let asm_only = AndroidManagedTrimMode::parse("assemblies")
            .unwrap()
            .resolve(false);
        assert!(asm_only.prune_assemblies && !asm_only.strip_r2r);

        let r2r_only = AndroidManagedTrimMode::parse("r2r").unwrap().resolve(false);
        assert!(!r2r_only.prune_assemblies && r2r_only.strip_r2r);

        let off = AndroidManagedTrimMode::parse("off").unwrap().resolve(true);
        assert!(!off.prune_assemblies && !off.strip_r2r);

        assert!(AndroidManagedTrimMode::parse("invalid").is_err());
    }

    #[test]
    fn type_aware_forwarder_closure_prunes_unreferenced_targets_and_respects_link_xml() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();

        // Game references `System.UsedType` via `netstandard` facade, and `UnityEngine.AudioClip`
        // via `UnityEngine.AudioModule` facade.
        let game = dir.join("Assembly-CSharp.dll");
        fs::write(
            &game,
            build_synthetic_dll(
                5,
                &["netstandard", "UnityEngine.AudioModule"],
                &[(1, "System", "UsedType"), (2, "UnityEngine", "AudioClip")],
                &[],
                false,
            ),
        )
        .unwrap();

        // `netstandard` is a pure forwarder facade pointing to UsedImpl, UnusedXml, and LinkKept.
        let netstandard = dir.join("netstandard.dll");
        fs::write(
            &netstandard,
            build_synthetic_dll(
                1,
                &["System.UsedImpl", "System.UnusedXml", "System.LinkKept"],
                &[],
                &[
                    (1, "System", "UsedType"),
                    (2, "System.Xml", "XmlDocument"),
                    (3, "System.Special", "KeptByLink"),
                ],
                false,
            ),
        )
        .unwrap();

        let used_impl = dir.join("System.UsedImpl.dll");
        fs::write(
            &used_impl,
            build_synthetic_dll(10, &["System.TransitiveDep"], &[], &[], true),
        )
        .unwrap();

        let transitive_dep = dir.join("System.TransitiveDep.dll");
        fs::write(&transitive_dep, build_synthetic_dll(4, &[], &[], &[], true)).unwrap();

        let unused_xml = dir.join("System.UnusedXml.dll");
        fs::write(&unused_xml, build_synthetic_dll(50, &[], &[], &[], true)).unwrap();

        let link_kept = dir.join("System.LinkKept.dll");
        fs::write(&link_kept, build_synthetic_dll(5, &[], &[], &[], false)).unwrap();

        let audio_facade = dir.join("UnityEngine.AudioModule.dll");
        fs::write(
            &audio_facade,
            build_synthetic_dll(
                1,
                &["UnityEngine.CoreModule"],
                &[],
                &[(1, "UnityEngine", "AudioClip")],
                false,
            ),
        )
        .unwrap();

        let unused_vr_facade = dir.join("UnityEngine.VRModule.dll");
        fs::write(
            &unused_vr_facade,
            build_synthetic_dll(
                1,
                &["UnityEngine.CoreModule"],
                &[],
                &[(1, "UnityEngine", "VRDevice")],
                false,
            ),
        )
        .unwrap();

        let mut link_rules = UnityLinkRules::default();
        parse_unity_link_xml_into(
            r#"<linker><assembly fullname="System.LinkKept" preserve="all"/></linker>"#,
            &mut link_rules,
        );

        let managed = vec![
            ("netstandard.dll".into(), netstandard),
            ("System.UsedImpl.dll".into(), used_impl),
            ("System.TransitiveDep.dll".into(), transitive_dep),
            ("System.UnusedXml.dll".into(), unused_xml),
            ("System.LinkKept.dll".into(), link_kept),
        ];
        let facades = vec![
            ("UnityEngine.AudioModule.dll".into(), audio_facade),
            ("UnityEngine.VRModule.dll".into(), unused_vr_facade),
        ];

        let sel = compute_reachable_managed_assemblies(&[game], &managed, &facades, &link_rules);
        assert!(sel.fallback_reason.is_none());

        let kept_m: BTreeSet<&str> = sel.kept_managed.iter().map(|(n, _)| n.as_str()).collect();
        let pruned_m: BTreeSet<&str> = sel.pruned_managed.iter().map(|(n, _)| n.as_str()).collect();
        assert!(kept_m.contains("netstandard.dll"));
        assert!(kept_m.contains("System.UsedImpl.dll"));
        assert!(kept_m.contains("System.TransitiveDep.dll"));
        assert!(kept_m.contains("System.LinkKept.dll"));
        assert!(pruned_m.contains("System.UnusedXml.dll"));

        let kept_f: BTreeSet<&str> = sel.kept_facades.iter().map(|(n, _)| n.as_str()).collect();
        let pruned_f: BTreeSet<&str> = sel.pruned_facades.iter().map(|(n, _)| n.as_str()).collect();
        assert!(kept_f.contains("UnityEngine.AudioModule.dll"));
        assert!(pruned_f.contains("UnityEngine.VRModule.dll"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn link_xml_type_rule_resolves_through_facade_without_keeping_unrelated_targets() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_link_type_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();

        let game = dir.join("Game.dll");
        fs::write(&game, build_synthetic_dll(3, &[], &[], &[], false)).unwrap();

        // Facade forwarding TypeA -> TargetA and TypeB -> TargetB.
        let facade = dir.join("System.Facade.dll");
        fs::write(
            &facade,
            build_synthetic_dll(
                1,
                &["System.TargetA", "System.TargetB"],
                &[],
                &[(1, "Demo", "TypeA"), (2, "Demo", "TypeB")],
                false,
            ),
        )
        .unwrap();

        let target_a = dir.join("System.TargetA.dll");
        fs::write(&target_a, build_synthetic_dll(4, &[], &[], &[], false)).unwrap();
        let target_b = dir.join("System.TargetB.dll");
        fs::write(&target_b, build_synthetic_dll(4, &[], &[], &[], false)).unwrap();

        let mut link_rules = UnityLinkRules::default();
        parse_unity_link_xml_into(
            r#"<linker><assembly fullname="System.Facade"><type fullname="Demo.TypeA/Nested" preserve="all"/></assembly></linker>"#,
            &mut link_rules,
        );

        let managed = vec![
            ("System.Facade.dll".into(), facade),
            ("System.TargetA.dll".into(), target_a),
            ("System.TargetB.dll".into(), target_b),
        ];
        let sel = compute_reachable_managed_assemblies(&[game], &managed, &[], &link_rules);
        assert!(sel.fallback_reason.is_none());
        let kept: BTreeSet<&str> = sel.kept_managed.iter().map(|(n, _)| n.as_str()).collect();
        let pruned: BTreeSet<&str> = sel.pruned_managed.iter().map(|(n, _)| n.as_str()).collect();
        assert!(kept.contains("System.Facade.dll"));
        assert!(kept.contains("System.TargetA.dll"));
        assert!(pruned.contains("System.TargetB.dll"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_root_game_dll_triggers_safe_keep_all_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_fallback_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        let corrupt_game = dir.join("BrokenGame.dll");
        fs::write(&corrupt_game, b"not-a-pe-file").unwrap();
        let bcl = dir.join("System.UnusedXml.dll");
        fs::write(&bcl, build_synthetic_dll(10, &[], &[], &[], false)).unwrap();

        let managed = vec![("System.UnusedXml.dll".into(), bcl)];
        let sel = compute_reachable_managed_assemblies(
            &[corrupt_game],
            &managed,
            &[],
            &UnityLinkRules::default(),
        );
        assert!(sel.fallback_reason.is_some());
        assert_eq!(sel.kept_managed.len(), 1);
        assert!(sel.pruned_managed.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn nested_typeref_and_exportedtype_and_pe32_enclog_edge_cases() {
        // 1. PE32 (0x10b) + `#-` stream with `heap_sizes & 0x40` extra-data word + 2 ENCLog rows
        //    (8 bytes each) must still decode AssemblyRef and ExportedType accurately.
        let pe32_bytes = build_synthetic_dll_ex(
            true,
            true,
            2,
            1,
            &["System.TargetA", "System.TargetB"],
            &[
                (2, 1, "Demo", "Outer"), // TypeRef #1 -> AssemblyRef #1
                (3, 1, "", "Inner"),     // TypeRef #2 -> nested in TypeRef #1
            ],
            &[
                (1, 1, "", "SharedName"), // Top-level global-namespace ExportedType -> TargetA
                (1, 2, "Demo", "Other"),  // Top-level ExportedType -> TargetB
                (2, 2, "", "SharedName"), // Nested ExportedType inside Other (must NOT clobber global SharedName!)
            ],
            false,
        );
        let meta = parse_assembly_metadata(&pe32_bytes).expect("PE32 #- ENCLog parse");
        assert!(meta.is_pure_facade);
        assert!(meta.asm_refs.contains("system.targeta"));
        assert!(meta.asm_refs.contains("system.targetb"));
        // Nested TypeRef #2 resolved up to enclosing TypeRef #1 (`Demo.Outer` in TargetA).
        assert_eq!(
            meta.type_refs
                .get("system.targeta")
                .map(|s| s.iter().cloned().collect::<Vec<_>>()),
            Some(vec![("Demo".into(), "Outer".into())])
        );
        // Global-namespace top-level `("", "SharedName")` must still point to TargetA, NOT TargetB!
        assert_eq!(
            meta.exported_types
                .get(&(String::new(), "SharedName".to_string()))
                .map(String::as_str),
            Some("system.targeta")
        );
    }

    #[test]
    fn corrupt_core_facade_triggers_keep_all_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_corrupt_facade_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        let game = dir.join("Game.dll");
        fs::write(
            &game,
            build_synthetic_dll(4, &["netstandard"], &[], &[], false),
        )
        .unwrap();
        let netstandard = dir.join("netstandard.dll");
        fs::write(&netstandard, b"corrupt-facade").unwrap();
        let unused = dir.join("System.Unused.dll");
        fs::write(&unused, build_synthetic_dll(10, &[], &[], &[], false)).unwrap();

        let managed = vec![
            ("netstandard.dll".into(), netstandard),
            ("System.Unused.dll".into(), unused),
        ];
        let sel = compute_reachable_managed_assemblies(
            &[game],
            &managed,
            &[],
            &UnityLinkRules::default(),
        );
        assert!(sel.fallback_reason.is_some());
        assert_eq!(sel.kept_managed.len(), 2);
        assert!(sel.pruned_managed.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn root_game_facade_expands_refs_and_link_xml_supports_general_wildcards() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_root_and_glob_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();

        // A tiny game assembly with only `<Module>` (`type_def_count == 1`) + `[TypeForwardedTo]`
        // must still expand its own `AssemblyRef`s (not be treated as an unexpanded pure facade).
        let game = dir.join("TinyGame.dll");
        fs::write(
            &game,
            build_synthetic_dll(
                1,
                &["System.GameDep"],
                &[],
                &[(1, "Game", "Forwarded")],
                false,
            ),
        )
        .unwrap();

        let game_dep = dir.join("System.GameDep.dll");
        fs::write(&game_dep, build_synthetic_dll(4, &[], &[], &[], false)).unwrap();

        // Facade with types matched by a non-`.*` wildcard `<type fullname="Demo.Net*"/>`.
        let facade = dir.join("System.Facade.dll");
        fs::write(
            &facade,
            build_synthetic_dll(
                1,
                &["System.NetMatch", "System.OtherMiss"],
                &[],
                &[(1, "Demo", "NetClient"), (2, "Demo", "AudioEngine")],
                false,
            ),
        )
        .unwrap();
        let net_match = dir.join("System.NetMatch.dll");
        fs::write(&net_match, build_synthetic_dll(4, &[], &[], &[], false)).unwrap();
        let other_miss = dir.join("System.OtherMiss.dll");
        fs::write(&other_miss, build_synthetic_dll(4, &[], &[], &[], false)).unwrap();

        let mut link_rules = UnityLinkRules::default();
        parse_unity_link_xml_into(
            r#"<linker><assembly fullname="System.Facade"><type fullname="Demo.Net*" preserve="all"/></assembly></linker>"#,
            &mut link_rules,
        );

        let managed = vec![
            ("System.GameDep.dll".into(), game_dep),
            ("System.Facade.dll".into(), facade),
            ("System.NetMatch.dll".into(), net_match),
            ("System.OtherMiss.dll".into(), other_miss),
        ];
        let sel = compute_reachable_managed_assemblies(&[game], &managed, &[], &link_rules);
        assert!(sel.fallback_reason.is_none());
        let kept: BTreeSet<&str> = sel.kept_managed.iter().map(|(n, _)| n.as_str()).collect();
        let pruned: BTreeSet<&str> = sel.pruned_managed.iter().map(|(n, _)| n.as_str()).collect();
        assert!(kept.contains("System.GameDep.dll"));
        assert!(kept.contains("System.Facade.dll"));
        assert!(kept.contains("System.NetMatch.dll"));
        assert!(pruned.contains("System.OtherMiss.dll"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn android_host_csproj_and_release_trim_auto_invariant() {
        // Default mode (`auto` / empty / `Default::default`) must enable BOTH assembly pruning
        // and ReadyToRun stripping for release builds while leaving debug builds untrimmed.
        for mode in [
            AndroidManagedTrimMode::default(),
            AndroidManagedTrimMode::parse(DEFAULT_ANDROID_MANAGED_TRIM_MODE).unwrap(),
            AndroidManagedTrimMode::parse("").unwrap(),
        ] {
            assert_eq!(
                mode.resolve(true),
                ResolvedManagedTrim {
                    prune_assemblies: true,
                    strip_r2r: true,
                },
                "release builds must prune unreachable BCL assemblies and strip R2R"
            );
            assert_eq!(
                mode.resolve(false),
                ResolvedManagedTrim {
                    prune_assemblies: false,
                    strip_r2r: false,
                },
                "debug builds must resolve Auto managed trim to Off"
            );
        }

        // Unbound.AndroidHost.csproj keeps PublishTrimmed=false so dynamic game/SDK assemblies
        // stay loadable at runtime (relying on `managed_trim` above for release APK size), and
        // must keep diagnostic/editor bloat excluded.
        let csproj_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../managed/Unbound.AndroidHost/Unbound.AndroidHost.csproj");
        let csproj = fs::read_to_string(&csproj_path).unwrap_or_else(|err| {
            panic!("failed to read {}: {err}", csproj_path.display());
        });
        assert!(
            csproj.contains("<PublishTrimmed>false</PublishTrimmed>"),
            "Unbound.AndroidHost.csproj must declare <PublishTrimmed>false</PublishTrimmed>"
        );
        for required_flag in [
            "<DebuggerSupport>false</DebuggerSupport>",
            "<EventSourceSupport>false</EventSourceSupport>",
            "<MetricsSupport>false</MetricsSupport>",
        ] {
            assert!(
                csproj.contains(required_flag),
                "Unbound.AndroidHost.csproj must keep {required_flag} to prevent runtime bloat"
            );
        }
        assert!(
            !csproj.contains("UnityEditor.csproj") && !csproj.contains("Unbound.Mcp.csproj"),
            "Unbound.AndroidHost.csproj must never reference Editor or MCP assemblies"
        );
    }

    #[test]
    fn minimal_game_prunes_unreferenced_heavy_bcl_assemblies() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_minimal_guard_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();

        let game = dir.join("Assembly-CSharp.dll");
        fs::write(
            &game,
            build_synthetic_dll(
                3,
                &["System.Runtime", "UnityEngine.CoreModule"],
                &[],
                &[],
                false,
            ),
        )
        .unwrap();

        let corelib = dir.join("System.Private.CoreLib.dll");
        fs::write(&corelib, build_synthetic_dll(50, &[], &[], &[], true)).unwrap();
        let runtime = dir.join("System.Runtime.dll");
        fs::write(
            &runtime,
            build_synthetic_dll(1, &["System.Private.CoreLib"], &[], &[], false),
        )
        .unwrap();

        let unused_names = [
            "System.Data.Common.dll",
            "System.Private.Xml.dll",
            "System.Drawing.Common.dll",
        ];
        let mut managed = vec![
            ("System.Private.CoreLib.dll".into(), corelib),
            ("System.Runtime.dll".into(), runtime),
        ];
        for name in unused_names {
            let p = dir.join(name);
            fs::write(&p, build_synthetic_dll(20, &[], &[], &[], true)).unwrap();
            managed.push((name.into(), p));
        }

        let sel = compute_reachable_managed_assemblies(
            &[game],
            &managed,
            &[],
            &UnityLinkRules::default(),
        );
        assert!(sel.fallback_reason.is_none());
        let kept: BTreeSet<&str> = sel.kept_managed.iter().map(|(n, _)| n.as_str()).collect();
        let pruned: BTreeSet<&str> = sel.pruned_managed.iter().map(|(n, _)| n.as_str()).collect();
        assert!(kept.contains("System.Private.CoreLib.dll"));
        assert!(kept.contains("System.Runtime.dll"));
        for name in unused_names {
            assert!(
                pruned.contains(name),
                "minimal game should prune unreferenced heavy BCL assembly {name}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
