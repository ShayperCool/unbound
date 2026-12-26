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
    /// Lowercased simple assembly names referenced inside `CustomAttribute` (`0x0c`) `#Blob`
    /// assembly-qualified type strings (e.g. `[RequireComponent(typeof(Terrain))]`).
    pub custom_attr_asm_refs: BTreeSet<String>,
    /// Target lowercased assembly name -> `(namespace, name)` types referenced inside
    /// `CustomAttribute` (`0x0c`) `#Blob` entries.
    pub custom_attr_type_refs: BTreeMap<String, BTreeSet<(String, String)>>,
}

/// Additional non-assembly roots discovered from serialized scenes, prefabs, ScriptableObjects,
/// and project assets so optional `UnityEngine.*Module.dll` facades are never pruned while any
/// serialized component or runtime asset depends on them.
#[derive(Debug, Clone, Default)]
pub struct ManagedTrimExtraRoots {
    /// Unity serialized class IDs observed across reachable scenes, prefabs, and YAML assets.
    pub serialized_class_ids: BTreeSet<i32>,
    /// Explicit lowercased assembly stems to keep (e.g. `"unityengine.uielementsmodule"` when
    /// UI Toolkit `.uxml`/`.uss`/`.tss` assets are present).
    pub extra_assembly_roots: BTreeSet<String>,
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

/// Core Unity engine & Android runtime facades that must NEVER be pruned even if no game assembly
/// carries a direct `AssemblyRef` to them.
const CORE_UNITY_MODULE_ROOTS: &[&str] = &[
    "unityengine",
    "unityengine.coremodule",
    "unityengine.sharedinternalsmodule",
    "unityengine.androidjnimodule",
    "unityengine.runtimeinitializeonloadmanagerinitializermodule",
];

/// Strict allow-list of optional leaf `UnityEngine.*Module` facades that may be pruned ONLY when
/// zero game/package/host `AssemblyRef`s, `TypeRef`s, `CustomAttribute` blobs, `link.xml` rules,
/// and serialized scene/prefab/asset class IDs reference them.
///
/// Any `UnityEngine.*` assembly not listed here (including `UnityEngine.dll`,
/// `UnityEngine.CoreModule.dll`, input/core modules, or future unrecognized modules) is kept
/// conservatively.
const PRUNEABLE_OPTIONAL_UNITY_MODULES: &[&str] = &[
    "unityengine.accessibilitymodule",
    "unityengine.aimodule",
    "unityengine.amdmodule",
    "unityengine.animationmodule",
    "unityengine.armodule",
    "unityengine.assetbundlemodule",
    "unityengine.audiomodule",
    "unityengine.clothmodule",
    "unityengine.clusterinputmodule",
    "unityengine.clusterrenderermodule",
    "unityengine.contentloadmodule",
    "unityengine.crashreportingmodule",
    "unityengine.directormodule",
    "unityengine.dspgraphmodule",
    "unityengine.gamecentermodule",
    "unityengine.gimodule",
    "unityengine.graphicsstatecollectionserializermodule",
    "unityengine.gridmodule",
    "unityengine.hierarchycoremodule",
    "unityengine.hotreloadmodule",
    "unityengine.identifiersmodule",
    "unityengine.imageconversionmodule",
    "unityengine.imguimodule",
    "unityengine.insightsmodule",
    "unityengine.jsonserializemodule",
    "unityengine.localizationmodule",
    "unityengine.marshallingmodule",
    "unityengine.multiplayermodule",
    "unityengine.nvidiamodule",
    "unityengine.particlesystemmodule",
    "unityengine.performancereportingmodule",
    "unityengine.physics2dmodule",
    "unityengine.physicsmodule",
    "unityengine.propertiesmodule",
    "unityengine.screencapturemodule",
    "unityengine.shadervariantanalyticsmodule",
    "unityengine.spritemaskmodule",
    "unityengine.spriteshapemodule",
    "unityengine.streamingmodule",
    "unityengine.substancemodule",
    "unityengine.subsystemsmodule",
    "unityengine.terrainmodule",
    "unityengine.terrainphysicsmodule",
    "unityengine.textcorefontenginemodule",
    "unityengine.textcoretextenginemodule",
    "unityengine.textrenderingmodule",
    "unityengine.tilemapmodule",
    "unityengine.tlsmodule",
    "unityengine.uielementsmodule",
    "unityengine.uimodule",
    "unityengine.umbramodule",
    "unityengine.unityanalyticscommonmodule",
    "unityengine.unityanalyticsmodule",
    "unityengine.unityconnectmodule",
    "unityengine.unityconsentmodule",
    "unityengine.unitycurlmodule",
    "unityengine.unitytestprotocolmodule",
    "unityengine.unitywebrequestassetbundlemodule",
    "unityengine.unitywebrequestaudiomodule",
    "unityengine.unitywebrequestmodule",
    "unityengine.unitywebrequesttexturemodule",
    "unityengine.unitywebrequestwwwmodule",
    "unityengine.vehiclesmodule",
    "unityengine.vfxmodule",
    "unityengine.videomodule",
    "unityengine.virtualtexturingmodule",
    "unityengine.vrmodule",
    "unityengine.windmodule",
    "unityengine.xrmodule",
];

/// Returns `true` if `name` is an eligible managed `.dll` for release Android payloads,
/// rejecting debug info (`.pdb`, `.mdb`, `.dbg`), XML documentation (`.xml`), and other
/// non-assembly sidecars.
pub fn is_release_managed_dll_name(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
}

/// Removes duplicate facade DLLs whose lowercased filename is already shipped in `managed_dlls`
/// (e.g. `netstandard.dll` or `UnityEngine.CoreModule.dll`) or duplicated within `facade_dlls`,
/// and filters out non-`.dll` sidecars while preserving deterministic sorted order.
pub fn deduplicate_facade_dlls(
    managed_dlls: &[(String, PathBuf)],
    facade_dlls: Vec<(String, PathBuf)>,
) -> Vec<(String, PathBuf)> {
    let managed_lower: HashSet<String> = managed_dlls
        .iter()
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect();
    let mut seen: HashSet<String> = HashSet::with_capacity(facade_dlls.len());
    let mut out: Vec<(String, PathBuf)> = Vec::with_capacity(facade_dlls.len());
    for (name, path) in facade_dlls {
        if !is_release_managed_dll_name(&name) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if managed_lower.contains(&lower) || !seen.insert(lower) {
            continue;
        }
        out.push((name, path));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Maps a Unity serialized runtime `class_id` (from scenes, prefabs, materials, or `.asset`
/// files) to the lowercased `UnityEngine.*Module` facade stem that owns that class, or `None`
/// for `Core` / built-in / unknown class IDs.
///
/// Sourced from Unity's runtime class-ID table (`data/profiles/class-ids-unity-6000.0.71f1.jsonl`).
pub fn unity_module_for_class_id(class_id: i32) -> Option<&'static str> {
    match class_id {
        // AIModule (NavMeshAgent, NavMeshObstacle, OffMeshLink, NavMeshData, ...)
        126 | 191 | 195 | 196 | 208 | 238 => Some("unityengine.aimodule"),
        // AnimationModule (AnimationClip, Avatar, Animator, AnimatorController, ...)
        74 | 90 | 91 | 93 | 95 | 111 | 207 | 221 | 319 | 285_090_594 | 895_512_359
        | 1_183_024_399 | 1_773_428_102 | 1_818_360_608 | 1_818_360_609 | 1_818_360_610 => {
            Some("unityengine.animationmodule")
        }
        // AssetBundleModule (AssetBundle, AssetBundleManifest)
        142 | 290 => Some("unityengine.assetbundlemodule"),
        // AudioModule (AudioManager, AudioListener, AudioSource, AudioClip, AudioMixer, filters)
        11
        | 81
        | 82
        | 83
        | 152
        | 158
        | 164..=170
        | 180
        | 181
        | 237
        | 240
        | 271..=273
        | 355_983_997
        | 1_233_149_941
        | 1_307_931_743 => Some("unityengine.audiomodule"),
        // ClothModule (Cloth)
        183 => Some("unityengine.clothmodule"),
        // ClusterInputModule (ClusterInputManager)
        236 => Some("unityengine.clusterinputmodule"),
        // DirectorModule (PlayableDirector)
        320 => Some("unityengine.directormodule"),
        // GridModule (Grid, GridLayout)
        156_049_354 | 1_742_807_556 => Some("unityengine.gridmodule"),
        // LocalizationModule (LocalizationAsset)
        2_083_778_819 => Some("unityengine.localizationmodule"),
        // MarshallingModule
        900 | 702_665_669 => Some("unityengine.marshallingmodule"),
        // MultiplayerModule (MultiplayerManager, MultiplayerRolesData)
        655_991_488 | 1_652_712_579 => Some("unityengine.multiplayermodule"),
        // ParticleSystemModule (ParticleSystem, ParticleSystemRenderer, ParticleSystemForceField)
        198 | 199 | 330 => Some("unityengine.particlesystemmodule"),
        // PhysicsModule (Rigidbody, Collider, MeshCollider, BoxCollider, SphereCollider, ...)
        54..=57 | 59 | 64 | 65 | 75 | 134..=136 | 138 | 143..=145 | 153 | 171_741_748 => {
            Some("unityengine.physicsmodule")
        }
        // Physics2DModule (Rigidbody2D, Collider2D, BoxCollider2D, CircleCollider2D, Joints, ...)
        19 | 50 | 53 | 58 | 60..=62 | 66 | 68 | 70 | 229..=235 | 246..=257 | 893_571_522 => {
            Some("unityengine.physics2dmodule")
        }
        // SpriteMaskModule (SpriteMask)
        331 => Some("unityengine.spritemaskmodule"),
        // SpriteShapeModule (SpriteShapeRenderer)
        1_971_053_207 => Some("unityengine.spriteshapemodule"),
        // StreamingModule (StreamingManager, StreamingController)
        1_403_656_975 | 1_542_919_678 => Some("unityengine.streamingmodule"),
        // SubstanceModule (SubstanceArchive, ProceduralMaterial, ProceduralTexture)
        184..=186 => Some("unityengine.substancemodule"),
        // TerrainModule (TerrainData, Tree, Terrain, SpeedTreeWindAsset)
        156 | 193 | 218 | 228 | 1_953_259_897 => Some("unityengine.terrainmodule"),
        // TerrainPhysicsModule (TerrainCollider)
        154 => Some("unityengine.terrainphysicsmodule"),
        // TextRenderingModule (TextMesh, Font)
        102 | 128 => Some("unityengine.textrenderingmodule"),
        // TilemapModule (TilemapCollider2D, TilemapRenderer, Tilemap)
        19_719_996 | 483_693_784 | 1_839_735_485 => Some("unityengine.tilemapmodule"),
        // UIModule (CanvasRenderer, Canvas, CanvasGroup)
        222 | 223 | 225 => Some("unityengine.uimodule"),
        // UIElementsModule (UIRenderer)
        1_931_382_933 => Some("unityengine.uielementsmodule"),
        // UmbraModule (OcclusionCullingSettings, OcclusionCullingData)
        29 | 363 => Some("unityengine.umbramodule"),
        // UnityConnectModule (UnityConnectSettings)
        310 => Some("unityengine.unityconnectmodule"),
        // VFXModule (VFXRenderer, VFXManager, VisualEffectAsset, VisualEffectObject, VisualEffect)
        73_398_921 | 937_362_698 | 2_058_629_509 | 2_059_678_085 | 2_083_052_967 => {
            Some("unityengine.vfxmodule")
        }
        // VehiclesModule (WheelCollider)
        146 => Some("unityengine.vehiclesmodule"),
        // VideoModule (VideoPlayer, VideoClip)
        328 | 329 => Some("unityengine.videomodule"),
        // WindModule (WindZone)
        182 => Some("unityengine.windmodule"),
        _ => None,
    }
}

/// Fast, zero-allocation byte scanner extracting Unity YAML document class IDs (`--- !u!<id> `)
/// into `out`.
pub fn scan_yaml_class_ids(bytes: &[u8], out: &mut BTreeSet<i32>) {
    const PREFIX: &[u8] = b"--- !u!";
    for line in bytes.split(|&b| b == b'\n') {
        let trimmed = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(rest) = trimmed.strip_prefix(PREFIX) else {
            continue;
        };
        let end = rest
            .iter()
            .position(|&b| !b.is_ascii_digit())
            .unwrap_or(rest.len());
        if end == 0 {
            continue;
        }
        if let Ok(s) = std::str::from_utf8(&rest[..end])
            && let Ok(cid) = s.parse::<i32>()
        {
            out.insert(cid);
        }
    }
}

/// Fast O(1) PE/CLI header check returning `true` when `data` is a managed PE image with a
/// non-empty ReadyToRun `ManagedNativeHeader` directory (CLI header offset +68).
pub fn pe_has_ready_to_run(data: &[u8]) -> bool {
    let Some((cli_off, cli_sz, _sections)) = parse_pe_cli_header_location(data) else {
        return false;
    };
    if cli_sz < 72 {
        return false;
    }
    cli_off
        .checked_add(68)
        .and_then(|off| le_u32(data, off))
        .unwrap_or(0)
        > 0
}

/// Fast PE/CLI header check directly from an open file without reading the entire assembly body
/// into memory. Reads only the DOS/PE/section headers and the 72-byte CLI header.
pub fn file_has_ready_to_run(path: &std::path::Path) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    const MAX_PE_HEADER_SCAN: usize = 256 * 1024;
    let mut f = fs::File::open(path)?;
    let mut hdr = Vec::with_capacity(4096);
    let extend_to = |f: &mut fs::File, hdr: &mut Vec<u8>, target: usize| -> std::io::Result<()> {
        if target <= hdr.len() || target > MAX_PE_HEADER_SCAN {
            return Ok(());
        }
        let mut n = hdr.len();
        hdr.resize(target, 0);
        while n < target {
            match f.read(&mut hdr[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        hdr.truncate(n);
        Ok(())
    };
    extend_to(&mut f, &mut hdr, 4096)?;
    // If an unusually large DOS stub places `e_lfanew` past 4 KiB, extend through the 24-byte
    // PE/COFF header first so `n_sec` and `opt_sz` can be read before sizing the section table.
    if let Some(pe) = le_u32(&hdr, 60).map(|v| v as usize) {
        if let Some(coff_end) = pe.checked_add(24) {
            extend_to(&mut f, &mut hdr, coff_end)?;
        }
        if let Some(pe_end_needed) = le_u16(&hdr, pe.saturating_add(6)).and_then(|n_sec| {
            let opt_sz = le_u16(&hdr, pe.checked_add(20)?)? as usize;
            pe.checked_add(24)?
                .checked_add(opt_sz)?
                .checked_add((n_sec as usize).checked_mul(40)?)
        }) {
            extend_to(&mut f, &mut hdr, pe_end_needed)?;
        }
    }
    let Some((cli_off, cli_sz, _)) = parse_pe_cli_header_location_from_headers(&hdr) else {
        return Ok(false);
    };
    if cli_sz < 72 {
        return Ok(false);
    }
    if let Some(end) = cli_off.checked_add(72)
        && end <= hdr.len()
    {
        return Ok(le_u32(&hdr, cli_off + 68).unwrap_or(0) > 0);
    }
    f.seek(SeekFrom::Start(cli_off as u64))?;
    let mut cli = [0u8; 72];
    let mut read_cli = 0usize;
    while read_cli < cli.len() {
        match f.read(&mut cli[read_cli..]) {
            Ok(0) => return Ok(false),
            Ok(k) => read_cli += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(le_u32(&cli, 68).unwrap_or(0) > 0)
}

/// Validates PE/optional/data-directory/section headers and returns
/// `(cli_file_offset, cli_size, sections[(va, raw_size, raw_addr)])` with full bounds checks
/// (`opt_sz`, `NumberOfRvaAndSizes > 14`, `cli_size >= 72`, file-backed RVA range, checked math).
fn parse_pe_cli_header_location_from_headers(
    data: &[u8],
) -> Option<(usize, u32, Vec<(u32, u32, u32)>)> {
    if data.len() < 64 || &data[..2] != b"MZ" {
        return None;
    }
    let pe = le_u32(data, 60)? as usize;
    let pe_end = pe.checked_add(4)?;
    if data.get(pe..pe_end)? != b"PE\0\0" {
        return None;
    }
    let n_sec = le_u16(data, pe.checked_add(6)?)? as usize;
    let opt_sz = le_u16(data, pe.checked_add(20)?)? as usize;
    let opt = pe.checked_add(24)?;
    let magic = le_u16(data, opt)?;
    let dirs_rel = match magic {
        0x10b => 96usize,
        0x20b => 112usize,
        _ => return None,
    };
    // CLI header is data directory index 14 (requires 15 entries inside the optional header).
    if opt_sz < dirs_rel.checked_add(15 * 8)? {
        return None;
    }
    let dirs_off = opt.checked_add(dirs_rel)?;
    let num_rva_and_sizes = le_u32(data, dirs_off.checked_sub(4)?)?;
    if num_rva_and_sizes <= 14 {
        return None;
    }
    let cli_dir_off = dirs_off.checked_add(14 * 8)?;
    let cli_rva = le_u32(data, cli_dir_off)?;
    let cli_sz = le_u32(data, cli_dir_off.checked_add(4)?)?;
    if cli_rva == 0 || cli_sz < 72 {
        return None;
    }

    let sec_off = opt.checked_add(opt_sz)?;
    if n_sec > 4096 {
        return None;
    }
    let mut sections: Vec<(u32, u32, u32)> = Vec::with_capacity(n_sec);
    for i in 0..n_sec {
        let base = sec_off.checked_add(i.checked_mul(40)?)?;
        let va = le_u32(data, base.checked_add(12)?)?;
        let rsz = le_u32(data, base.checked_add(16)?)?;
        let ra = le_u32(data, base.checked_add(20)?)?;
        sections.push((va, rsz, ra));
    }
    let cli_off = sections.iter().find_map(|&(va, rsz, ra)| {
        let delta = cli_rva.checked_sub(va)?;
        (delta < rsz).then(|| (ra as usize).checked_add(delta as usize))?
    })?;
    Some((cli_off, cli_sz, sections))
}

fn parse_pe_cli_header_location(data: &[u8]) -> Option<(usize, u32, Vec<(u32, u32, u32)>)> {
    let (cli_off, cli_sz, sections) = parse_pe_cli_header_location_from_headers(data)?;
    if cli_off.checked_add(72)? > data.len() {
        return None;
    }
    Some((cli_off, cli_sz, sections))
}

#[inline]
fn le_u16(b: &[u8], off: usize) -> Option<u16> {
    let end = off.checked_add(2)?;
    Some(u16::from_le_bytes(b.get(off..end)?.try_into().ok()?))
}

#[inline]
fn le_u32(b: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    Some(u32::from_le_bytes(b.get(off..end)?.try_into().ok()?))
}

#[inline]
fn le_u64(b: &[u8], off: usize) -> Option<u64> {
    let end = off.checked_add(8)?;
    Some(u64::from_le_bytes(b.get(off..end)?.try_into().ok()?))
}

#[inline]
fn read_idx(b: &[u8], off: usize, size: usize) -> Option<u32> {
    match size {
        2 => le_u16(b, off).map(u32::from),
        4 => le_u32(b, off),
        _ => None,
    }
}

/// Parses ECMA-335 `AssemblyRef`, `TypeRef`, `CustomAttribute`, and `ExportedType` metadata tables
/// from raw PE/CLI DLL bytes. Returns `None` if `data` is not a valid managed PE/CLI assembly.
pub fn parse_assembly_metadata(data: &[u8]) -> Option<AssemblyMetadata> {
    let (cli_off, _cli_sz, sections) = parse_pe_cli_header_location(data)?;
    let rva2off = |rva: u32| -> Option<usize> {
        sections.iter().find_map(|&(va, rsz, ra)| {
            let delta = rva.checked_sub(va)?;
            (delta < rsz).then(|| (ra as usize).checked_add(delta as usize))?
        })
    };

    let meta_rva = le_u32(data, cli_off.checked_add(8)?)?;
    let meta_sz = le_u32(data, cli_off.checked_add(12)?)?;
    let r2r_sz = le_u32(data, cli_off.checked_add(68)?).unwrap_or(0);
    if meta_rva == 0 || meta_sz < 20 {
        return None;
    }
    let meta_off = rva2off(meta_rva)?;
    if data.get(meta_off..meta_off.checked_add(4)?)? != b"BSJB" {
        return None;
    }
    let ver_len = le_u32(data, meta_off + 12)? as usize;
    let mut off = meta_off.checked_add(16)?.checked_add((ver_len + 3) & !3)?;
    let n_streams = le_u16(data, off + 2)? as usize;
    off += 4;

    let mut tables_stream: Option<(usize, usize)> = None;
    let mut strings_stream: Option<(usize, usize)> = None;
    let mut blob_stream: Option<(usize, usize)> = None;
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
        } else if name == b"#Blob" {
            blob_stream = Some((abs, ssz));
        }
    }

    let (t_off, _t_sz) = tables_stream?;
    let (str_off, str_sz) = strings_stream?;
    let get_blob = |idx: u32| -> Option<&[u8]> {
        let (blob_off, blob_sz) = blob_stream?;
        let idx = idx as usize;
        if idx == 0 || idx >= blob_sz {
            return None;
        }
        let slice = &data[blob_off + idx..blob_off + blob_sz];
        let b0 = *slice.first()?;
        let (hdr, len) = if (b0 & 0x80) == 0 {
            (1usize, usize::from(b0))
        } else if (b0 & 0xC0) == 0x80 {
            let b1 = *slice.get(1)?;
            (2usize, (usize::from(b0 & 0x3F) << 8) | usize::from(b1))
        } else if (b0 & 0xE0) == 0xC0 {
            let b1 = *slice.get(1)?;
            let b2 = *slice.get(2)?;
            let b3 = *slice.get(3)?;
            (
                4usize,
                (usize::from(b0 & 0x1F) << 24)
                    | (usize::from(b1) << 16)
                    | (usize::from(b2) << 8)
                    | usize::from(b3),
            )
        } else {
            return None;
        };
        let end = hdr.checked_add(len)?;
        slice.get(hdr..end)
    };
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
    let mut custom_attr_asm_refs: BTreeSet<String> = BTreeSet::new();
    let mut custom_attr_type_refs: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();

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
            0x0c => {
                if blob_stream.is_some() {
                    let val_off = hca + cat;
                    for r in 0..cnt {
                        let row = pos + r * rsz;
                        let blob_idx = read_idx(data, row + val_off, blob_ix)?;
                        if let Some(blob) = get_blob(blob_idx)
                            && blob.len() >= 4
                            && blob[0] == 0x01
                            && blob[1] == 0x00
                        {
                            extract_custom_attr_type_refs(
                                &blob[2..],
                                &mut custom_attr_asm_refs,
                                &mut custom_attr_type_refs,
                            );
                        }
                    }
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
        custom_attr_asm_refs,
        custom_attr_type_refs,
    })
}

/// Decodes an ECMA-335 compressed unsigned integer (`II.23.2`) used as `SerString` length prefix.
fn read_ser_string(bytes: &[u8], pos: usize) -> Option<(&str, usize)> {
    let b0 = *bytes.get(pos)?;
    if b0 == 0xFF {
        // Null SerString
        return Some(("", pos + 1));
    }
    let (slen, hdr_len) = if (b0 & 0x80) == 0 {
        (b0 as usize, 1usize)
    } else if (b0 & 0xC0) == 0x80 {
        let b1 = *bytes.get(pos + 1)?;
        ((((b0 & 0x3F) as usize) << 8) | (b1 as usize), 2usize)
    } else if (b0 & 0xE0) == 0xC0 {
        let b1 = *bytes.get(pos + 1)?;
        let b2 = *bytes.get(pos + 2)?;
        let b3 = *bytes.get(pos + 3)?;
        (
            (((b0 & 0x1F) as usize) << 24)
                | ((b1 as usize) << 16)
                | ((b2 as usize) << 8)
                | (b3 as usize),
            4usize,
        )
    } else {
        return None;
    };
    let start = pos + hdr_len;
    let end = start.checked_add(slen)?;
    if end > bytes.len() {
        return None;
    }
    let slice = &bytes[start..end];
    if slice.contains(&0) {
        return None;
    }
    let s = std::str::from_utf8(slice).ok()?;
    Some((s, end))
}

/// Scans an ECMA-335 `CustomAttribute` `#Blob` payload (past the `0x0001` prolog) for
/// assembly-qualified type strings (`"<FullType>, <AssemblyName>[, Version=...]"`) such as
/// `typeof(T)` arguments in `[RequireComponent(typeof(Terrain))]`, array/generic `typeof(T[])` /
/// `typeof(List<T>)`, or `[TypeConverter("...")]`.
///
/// First attempts exact ECMA-335 `SerString` framing (handling blobs whose fixed args are strings
/// or `System.Type` plus optional `string`/`Type` named args) so length-prefix bytes (e.g.
/// `0x2C == ','` for a 44-byte string or `0x53 == 'S'` for an 83-byte string) are never confused
/// with string content. Falls back to bounded byte scanning for blobs with mixed primitive fixed
/// args, requiring a non-empty CLR type name before `,` so 44-byte `SerString` length prefixes
/// (e.g. `[assembly: InternalsVisibleTo("UnityEngine.UnityWebRequestAssetBundleModule")]`) are
/// still ignored.
fn extract_custom_attr_type_refs(
    bytes: &[u8],
    asm_out: &mut BTreeSet<String>,
    type_out: &mut BTreeMap<String, BTreeSet<(String, String)>>,
) {
    // Fast, exact path: 0+ leading `SerString` fixed args followed by `u16 NumNamed` and
    // optional `string`/`System.Type` named arguments consuming the full blob.
    if let Some(parsed_strings) = try_parse_ser_strings_exact(bytes) {
        for s in parsed_strings {
            extract_type_refs_from_slice(s.as_bytes(), asm_out, type_out);
        }
        return;
    }
    // Fallback for blobs with primitive fixed arguments (e.g. `(int, Type)` or `(bool, string)`),
    // enum named arguments, boxed `object`s, or `SZARRAY` payloads: locate every valid ECMA-335
    // `SerString` inside `bytes` so length-prefix bytes (e.g. `0x2E == '.'` for a 46-byte string
    // or `0x66 == 'f'` for a 102-byte string) are stripped before type extraction.
    for pos in 0..bytes.len() {
        if let Some((s, _)) = read_ser_string(bytes, pos)
            && s.len() >= 3
            && s.as_bytes().contains(&b',')
        {
            extract_type_refs_from_slice(s.as_bytes(), asm_out, type_out);
        }
    }
}

fn try_parse_ser_strings_exact(bytes: &[u8]) -> Option<Vec<&str>> {
    // Try every valid split point where `pos` reaches `u16 NumNamed` followed by exact named args.
    let mut strings = Vec::new();
    let mut pos = 0usize;
    loop {
        if pos + 2 <= bytes.len() {
            let num_named = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            if num_named == 0 && pos + 2 == bytes.len() {
                return Some(strings);
            }
            if num_named > 0 {
                if let Some(named_vals) = try_parse_named_args_exact(&bytes[pos + 2..], num_named) {
                    strings.extend(named_vals);
                    return Some(strings);
                }
            }
        }
        let (s, next) = read_ser_string(bytes, pos)?;
        if !s.is_empty() {
            strings.push(s);
        }
        if next == pos {
            return None;
        }
        pos = next;
    }
}

fn try_parse_named_args_exact(bytes: &[u8], num_named: usize) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    for _ in 0..num_named {
        let kind = *bytes.get(pos)?;
        if kind != 0x53 && kind != 0x54 {
            return None;
        }
        let field_type = *bytes.get(pos + 1)?;
        pos += 2;
        // Skip field/property name SerString.
        let (_name, next) = read_ser_string(bytes, pos)?;
        pos = next;
        match field_type {
            // ELEMENT_TYPE_STRING (0x0E) or System.Type (0x50)
            0x0E | 0x50 => {
                let (val, next) = read_ser_string(bytes, pos)?;
                if !val.is_empty() {
                    out.push(val);
                }
                pos = next;
            }
            // Fixed-size primitive named args: bool/i1/u1 (1), char/i2/u2 (2), i4/u4/r4 (4), i8/u8/r8 (8)
            0x02 | 0x04 | 0x05 => pos = pos.checked_add(1)?,
            0x03 | 0x06 | 0x07 => pos = pos.checked_add(2)?,
            0x08 | 0x09 | 0x0C => pos = pos.checked_add(4)?,
            0x0A | 0x0B | 0x0D => pos = pos.checked_add(8)?,
            _ => return None,
        }
        if pos > bytes.len() {
            return None;
        }
    }
    if pos == bytes.len() { Some(out) } else { None }
}

fn extract_type_refs_from_slice(
    bytes: &[u8],
    asm_out: &mut BTreeSet<String>,
    type_out: &mut BTreeMap<String, BTreeSet<(String, String)>>,
) {
    let is_asm_char = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-');
    let is_type_char =
        |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'/' | b'`' | b'-');

    let len = bytes.len();
    for i in 0..len {
        if bytes[i] != b',' {
            continue;
        }
        let mut asm_start = i + 1;
        while asm_start < len && bytes[asm_start] == b' ' {
            asm_start += 1;
        }
        let mut asm_end = asm_start;
        while asm_end < len && is_asm_char(bytes[asm_end]) {
            asm_end += 1;
        }
        if asm_end == asm_start {
            continue;
        }
        // Skip key=value assembly-identity attributes (`Version=`, `Culture=`, `PublicKeyToken=`).
        if asm_end < len && bytes[asm_end] == b'=' {
            continue;
        }
        let token = &bytes[asm_start..asm_end];
        if !token.iter().any(|b| b.is_ascii_alphabetic()) {
            continue;
        }
        let Ok(token_str) = std::str::from_utf8(token) else {
            continue;
        };
        let asm_lower = stem_lower(token_str);

        // Scan backwards before `,` for a preceding CLR type name, peeling off any trailing
        // array (`[]`, `[,]`, `[*]`), pointer/byref (`*`, `&`), or balanced generic argument list
        // (`[[...]]`) so `typeof(Foo[])` and `typeof(List<Bar>)` resolve their outer type name
        // cleanly (while inner generic type arguments are visited at their own `,` positions).
        let mut type_end = i;
        while type_end > 0 && bytes[type_end - 1] == b' ' {
            type_end -= 1;
        }
        loop {
            if type_end > 0 && matches!(bytes[type_end - 1], b'*' | b'&') {
                type_end -= 1;
            } else if type_end > 0 && bytes[type_end - 1] == b']' {
                let mut depth = 0usize;
                let mut scan = type_end;
                let mut matched_open = None;
                while scan > 0 {
                    scan -= 1;
                    match bytes[scan] {
                        b']' => depth += 1,
                        b'[' => {
                            depth -= 1;
                            if depth == 0 {
                                matched_open = Some(scan);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(open) = matched_open {
                    type_end = open;
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        let mut type_start = type_end;
        while type_start > 0 && is_type_char(bytes[type_start - 1]) {
            type_start -= 1;
        }
        let raw_type = std::str::from_utf8(&bytes[type_start..type_end]).unwrap_or("");
        // Require a valid preceding CLR type identifier so a 44-byte `SerString` length prefix
        // (`0x2C == ','`) immediately before an assembly name (e.g. InternalsVisibleTo) is ignored.
        if raw_type.is_empty()
            || !raw_type.as_bytes()[0].is_ascii_alphabetic() && raw_type.as_bytes()[0] != b'_'
        {
            continue;
        }

        // Avoid English prose false matches like "[Tooltip(\"Hello, world\")]" while preserving
        // every dotted assembly name, core short assembly name, or dotted CLR type reference.
        let looks_like_asm = asm_lower.contains('.')
            || matches!(
                asm_lower.as_str(),
                "mscorlib" | "netstandard" | "unityengine" | "system"
            )
            || raw_type.contains('.');
        if !looks_like_asm {
            continue;
        }

        asm_out.insert(asm_lower.clone());
        let top = raw_type.split(['+', '/']).next().unwrap_or(raw_type).trim();
        let (ns, name) = match top.rsplit_once('.') {
            Some((ns, n)) => (ns.to_string(), n.to_string()),
            None => (String::new(), top.to_string()),
        };
        if !name.is_empty() && !name.as_bytes()[0].is_ascii_digit() {
            type_out.entry(asm_lower).or_default().insert((ns, name));
        }
    }
}

fn is_core_unity_module(stem: &str) -> bool {
    CORE_UNITY_MODULE_ROOTS.contains(&stem)
}

fn is_pruneable_optional_unity_module(stem: &str) -> bool {
    PRUNEABLE_OPTIONAL_UNITY_MODULES.contains(&stem)
}

fn is_protected_unity_facade(stem: &str) -> bool {
    is_unbound_host_assembly(stem)
        || is_core_unity_module(stem)
        || (stem.starts_with("unityengine.") && !is_pruneable_optional_unity_module(stem))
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
/// (`UnityEngine.*Module.dll`) via type-aware ECMA-335 assembly reference, `CustomAttribute`, and
/// `ExportedType` forwarder closure starting from `game_dll_paths`, Unbound host assemblies,
/// `link_rules`, and the curated runtime/reflection root set.
///
/// If any root game assembly cannot be parsed as a valid ECMA-335 assembly, falls back safely to
/// keeping every managed and facade assembly.
pub fn compute_reachable_managed_assemblies(
    game_dll_paths: &[PathBuf],
    managed_dlls: &[(String, PathBuf)],
    facade_dlls: &[(String, PathBuf)],
    link_rules: &UnityLinkRules,
) -> ManagedTrimSelection {
    compute_reachable_managed_assemblies_with_roots(
        game_dll_paths,
        managed_dlls,
        facade_dlls,
        link_rules,
        &ManagedTrimExtraRoots::default(),
    )
}

/// Computes the reachable subset of `managed_dlls` (.NET BCL) and `facade_dlls`
/// (`UnityEngine.*Module.dll`), additionally preserving any `UnityEngine.*Module` required by
/// serialized scene/prefab/asset class IDs or explicit extra roots in `extra_roots`.
///
/// Optional `UnityEngine.*Module.dll` facades are pruned ONLY when they are on
/// [`PRUNEABLE_OPTIONAL_UNITY_MODULES`] and have zero references across game/package/host
/// `AssemblyRef`s, `TypeRef`s, `CustomAttribute` blobs, `link.xml`, and `extra_roots`.
pub fn compute_reachable_managed_assemblies_with_roots(
    game_dll_paths: &[PathBuf],
    managed_dlls: &[(String, PathBuf)],
    facade_dlls: &[(String, PathBuf)],
    link_rules: &UnityLinkRules,
    extra_roots: &ManagedTrimExtraRoots,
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
    // 2. All Unbound host / core engine assemblies in `managed_dlls` and all protected Unity
    //    facades (including non-allow-listed `UnityEngine.*` modules) in `facade_dlls` are
    //    unconditional roots so their own dependencies are also traversed in the fixpoint loop.
    for (name, _) in managed_dlls {
        let stem = stem_lower(name);
        if is_unbound_host_assembly(&stem) || is_core_unity_module(&stem) {
            needed_assemblies.insert(stem);
        }
    }
    for (name, _) in facade_dlls {
        let stem = stem_lower(name);
        if is_protected_unity_facade(&stem) {
            needed_assemblies.insert(stem);
        }
    }
    // 2b. Serialized scene/prefab/ScriptableObject component class IDs & explicit extra roots
    //     keep their owning `UnityEngine.*Module.dll` facade even with zero C# AssemblyRefs.
    for &class_id in &extra_roots.serialized_class_ids {
        if let Some(module_stem) = unity_module_for_class_id(class_id) {
            needed_assemblies.insert(module_stem.to_string());
        }
    }
    for root in &extra_roots.extra_assembly_roots {
        needed_assemblies.insert(stem_lower(root));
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
            for ref_asm in &meta.custom_attr_asm_refs {
                if by_stem.contains_key(ref_asm) && needed_assemblies.insert(ref_asm.clone()) {
                    changed = true;
                }
            }
            for (ref_asm, tns) in &meta.custom_attr_type_refs {
                if by_stem.contains_key(ref_asm) {
                    if needed_assemblies.insert(ref_asm.clone()) {
                        changed = true;
                    }
                    for tn in tns {
                        if needed_types.insert((ref_asm.clone(), tn.clone())) {
                            changed = true;
                        }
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
        if is_protected_unity_facade(&stem)
            || needed_assemblies.contains(&stem)
            || !by_stem.contains_key(&stem)
        {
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
        pe[dirs - 4..dirs].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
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

    /// Builds a minimal PE32+ ECMA-335 `.dll` containing `#Blob` custom attribute blobs
    /// (each entry in `custom_attr_strings` is encoded as a valid `0x0001` prolog + `SerString`).
    fn build_synthetic_dll_with_custom_attrs(
        type_def_count: u32,
        asm_refs: &[&str],
        custom_attr_strings: &[&str],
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
        while !strings.len().is_multiple_of(4) {
            strings.push(0);
        }

        // Build `#Blob` stream: leading 0 byte, then each CustomAttribute blob
        // (`[len] 0x01 0x00 [serstring_len] [utf8...] 0x00 0x00`).
        let mut blobs = vec![0u8];
        let mut ca_blob_offs: Vec<u16> = Vec::with_capacity(custom_attr_strings.len());
        for s in custom_attr_strings {
            let mut payload = Vec::with_capacity(s.len() + 6);
            payload.extend_from_slice(&[0x01, 0x00]); // prolog
            assert!(
                s.len() < 128,
                "test helper expects short custom attr string"
            );
            payload.push(s.len() as u8);
            payload.extend_from_slice(s.as_bytes());
            payload.extend_from_slice(&[0x00, 0x00]); // NumNamed = 0
            assert!(payload.len() < 128);
            ca_blob_offs.push(blobs.len() as u16);
            blobs.push(payload.len() as u8);
            blobs.extend_from_slice(&payload);
        }
        while !blobs.len().is_multiple_of(4) {
            blobs.push(0);
        }

        let mut valid: u64 = 0;
        let mut row_counts: Vec<u32> = Vec::new();
        if type_def_count > 0 {
            valid |= 1u64 << 0x02;
            row_counts.push(type_def_count);
        }
        if !ca_blob_offs.is_empty() {
            valid |= 1u64 << 0x0c;
            row_counts.push(ca_blob_offs.len() as u32);
        }
        if !asm_ref_str_offs.is_empty() {
            valid |= 1u64 << 0x23;
            row_counts.push(asm_ref_str_offs.len() as u32);
        }

        let mut tables = Vec::new();
        tables.extend_from_slice(&0u32.to_le_bytes());
        tables.push(2);
        tables.push(0);
        tables.push(0); // HeapSizes: all 2-byte
        tables.push(1);
        tables.extend_from_slice(&valid.to_le_bytes());
        tables.extend_from_slice(&0u64.to_le_bytes());
        for rc in &row_counts {
            tables.extend_from_slice(&rc.to_le_bytes());
        }
        // 0x02 TypeDef: 14 bytes/row
        for _ in 0..type_def_count {
            tables.extend_from_slice(&[0u8; 14]);
        }
        // 0x0c CustomAttribute: hca(2) + cat(2) + blob(2) = 6 bytes/row
        for &blob_off in &ca_blob_offs {
            tables.extend_from_slice(&0u16.to_le_bytes());
            tables.extend_from_slice(&0u16.to_le_bytes());
            tables.extend_from_slice(&blob_off.to_le_bytes());
        }
        // 0x23 AssemblyRef: 20 bytes/row
        for &nm_off in &asm_ref_str_offs {
            tables.extend_from_slice(&[0u8; 14]);
            tables.extend_from_slice(&nm_off.to_le_bytes());
            tables.extend_from_slice(&[0u8; 4]);
        }
        while !tables.len().is_multiple_of(4) {
            tables.push(0);
        }

        let ver = b"v4.0.30319\0\0";
        let mut meta = Vec::new();
        meta.extend_from_slice(b"BSJB");
        meta.extend_from_slice(&1u16.to_le_bytes());
        meta.extend_from_slice(&1u16.to_le_bytes());
        meta.extend_from_slice(&0u32.to_le_bytes());
        meta.extend_from_slice(&(ver.len() as u32).to_le_bytes());
        meta.extend_from_slice(ver);
        meta.extend_from_slice(&0u16.to_le_bytes());
        meta.extend_from_slice(&3u16.to_le_bytes()); // #~, #Strings, #Blob

        let header_end = meta.len() + (8 + 4) + (8 + 12) + (8 + 8);
        let tables_off = header_end as u32;
        let strings_off = tables_off + tables.len() as u32;
        let blobs_off = strings_off + strings.len() as u32;
        meta.extend_from_slice(&tables_off.to_le_bytes());
        meta.extend_from_slice(&(tables.len() as u32).to_le_bytes());
        meta.extend_from_slice(b"#~\0\0");
        meta.extend_from_slice(&strings_off.to_le_bytes());
        meta.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        meta.extend_from_slice(b"#Strings\0\0\0\0");
        meta.extend_from_slice(&blobs_off.to_le_bytes());
        meta.extend_from_slice(&(blobs.len() as u32).to_le_bytes());
        meta.extend_from_slice(b"#Blob\0\0\0");
        meta.extend_from_slice(&tables);
        meta.extend_from_slice(&strings);
        meta.extend_from_slice(&blobs);

        let mut pe = vec![0u8; 0x200];
        pe[0..2].copy_from_slice(b"MZ");
        pe[60..64].copy_from_slice(&0x80u32.to_le_bytes());
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
        pe[0x94..0x96].copy_from_slice(&240u16.to_le_bytes());
        let opt = 0x98;
        pe[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        let cli_rva: u32 = 0x2000;
        let dirs = opt + 112;
        pe[dirs - 4..dirs].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
        pe[dirs + 14 * 8..dirs + 14 * 8 + 4].copy_from_slice(&cli_rva.to_le_bytes());
        pe[dirs + 14 * 8 + 4..dirs + 14 * 8 + 8].copy_from_slice(&72u32.to_le_bytes());
        let sec = opt + 240;
        let sec_size = (72 + meta.len()) as u32;
        pe[sec..sec + 5].copy_from_slice(b".text");
        pe[sec + 8..sec + 12].copy_from_slice(&sec_size.to_le_bytes());
        pe[sec + 12..sec + 16].copy_from_slice(&cli_rva.to_le_bytes());
        pe[sec + 16..sec + 20].copy_from_slice(&sec_size.to_le_bytes());
        pe[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());

        let mut cli = [0u8; 72];
        cli[0..4].copy_from_slice(&72u32.to_le_bytes());
        cli[8..12].copy_from_slice(&(cli_rva + 72).to_le_bytes());
        cli[12..16].copy_from_slice(&(meta.len() as u32).to_le_bytes());
        pe.extend_from_slice(&cli);
        pe.extend_from_slice(&meta);
        pe
    }

    #[test]
    fn optional_unity_modules_pruned_when_unreferenced_and_preserved_by_each_root_kind() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_unity_modules_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();

        // Game references ONLY AudioModule via AssemblyRef (no Terrain, Tilemap, Video, VFX,
        // Wind, Cloth, Streaming, Subsystems, XR, VR, AR, AI, Grid).
        let game = dir.join("Assembly-CSharp.dll");
        fs::write(
            &game,
            build_synthetic_dll(
                4,
                &["UnityEngine.CoreModule", "UnityEngine.AudioModule"],
                &[(2, "UnityEngine", "AudioSource")],
                &[],
                false,
            ),
        )
        .unwrap();

        let core_mod = dir.join("UnityEngine.CoreModule.dll");
        fs::write(&core_mod, build_synthetic_dll(100, &[], &[], &[], false)).unwrap();

        let facade_names = [
            "UnityEngine.dll",
            "UnityEngine.SharedInternalsModule.dll",
            "UnityEngine.AndroidJNIModule.dll",
            "UnityEngine.InputLegacyModule.dll",
            "UnityEngine.FutureUnknownModule.dll",
            "UnityEngine.AudioModule.dll",
            "UnityEngine.VFXModule.dll",
            "UnityEngine.TerrainModule.dll",
            "UnityEngine.TilemapModule.dll",
            "UnityEngine.VideoModule.dll",
            "UnityEngine.WindModule.dll",
            "UnityEngine.ClothModule.dll",
            "UnityEngine.StreamingModule.dll",
            "UnityEngine.SubsystemsModule.dll",
            "UnityEngine.XRModule.dll",
            "UnityEngine.VRModule.dll",
            "UnityEngine.ARModule.dll",
            "UnityEngine.AIModule.dll",
            "UnityEngine.GridModule.dll",
            "UnityEngine.UIElementsModule.dll",
        ];
        let mut facades = Vec::new();
        for name in facade_names {
            let p = dir.join(name);
            fs::write(
                &p,
                build_synthetic_dll(
                    1,
                    &["UnityEngine.CoreModule"],
                    &[],
                    &[(1, "UnityEngine", "StubType")],
                    false,
                ),
            )
            .unwrap();
            facades.push((name.to_string(), p));
        }

        let managed = vec![("UnityEngine.CoreModule.dll".into(), core_mod)];

        // Baseline: NO link.xml and NO serialized scene components.
        let sel_base = compute_reachable_managed_assemblies_with_roots(
            &[game.clone()],
            &managed,
            &facades,
            &UnityLinkRules::default(),
            &ManagedTrimExtraRoots::default(),
        );
        assert!(sel_base.fallback_reason.is_none());
        let kept_base: BTreeSet<&str> = sel_base
            .kept_facades
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        let pruned_base: BTreeSet<&str> = sel_base
            .pruned_facades
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();

        // Core / umbrella / non-allow-listed modules MUST ALWAYS be preserved.
        for always_kept in [
            "UnityEngine.dll",
            "UnityEngine.SharedInternalsModule.dll",
            "UnityEngine.AndroidJNIModule.dll",
            "UnityEngine.InputLegacyModule.dll",
            "UnityEngine.FutureUnknownModule.dll",
            "UnityEngine.AudioModule.dll", // AssemblyRef root
        ] {
            assert!(
                kept_base.contains(always_kept),
                "expected {always_kept} to be preserved"
            );
        }
        // Unreferenced optional leaf modules MUST be pruned.
        for expected_pruned in [
            "UnityEngine.VFXModule.dll",
            "UnityEngine.TerrainModule.dll",
            "UnityEngine.TilemapModule.dll",
            "UnityEngine.VideoModule.dll",
            "UnityEngine.WindModule.dll",
            "UnityEngine.ClothModule.dll",
            "UnityEngine.StreamingModule.dll",
            "UnityEngine.SubsystemsModule.dll",
            "UnityEngine.XRModule.dll",
            "UnityEngine.VRModule.dll",
            "UnityEngine.ARModule.dll",
            "UnityEngine.AIModule.dll",
            "UnityEngine.GridModule.dll",
            "UnityEngine.UIElementsModule.dll",
        ] {
            assert!(
                pruned_base.contains(expected_pruned),
                "expected unreferenced optional leaf {expected_pruned} to be pruned"
            );
        }

        // Control: preserve VFX via link.xml, Terrain/Tilemap/Video via serialized scene YAML
        // class IDs, and UIElements via extra_assembly_roots.
        let mut link_rules = UnityLinkRules::default();
        parse_unity_link_xml_into(
            r#"<linker><assembly fullname="UnityEngine.VFXModule" preserve="all"/></linker>"#,
            &mut link_rules,
        );
        let mut extra_roots = ManagedTrimExtraRoots::default();
        let scene_yaml = b"%YAML 1.1\n--- !u!1 &10\nGameObject:\n--- !u!218 &20\nTerrain:\n--- !u!1839735485 &30\nTilemap:\n--- !u!328 &40\nVideoPlayer:\n";
        scan_yaml_class_ids(scene_yaml, &mut extra_roots.serialized_class_ids);
        extra_roots
            .extra_assembly_roots
            .insert("unityengine.uielementsmodule".into());

        let sel_ctrl = compute_reachable_managed_assemblies_with_roots(
            &[game],
            &managed,
            &facades,
            &link_rules,
            &extra_roots,
        );
        let kept_ctrl: BTreeSet<&str> = sel_ctrl
            .kept_facades
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        let pruned_ctrl: BTreeSet<&str> = sel_ctrl
            .pruned_facades
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();

        for must_keep in [
            "UnityEngine.VFXModule.dll",
            "UnityEngine.TerrainModule.dll",
            "UnityEngine.TilemapModule.dll",
            "UnityEngine.VideoModule.dll",
            "UnityEngine.UIElementsModule.dll",
            "UnityEngine.AudioModule.dll",
            "UnityEngine.dll",
        ] {
            assert!(
                kept_ctrl.contains(must_keep),
                "control root should preserve {must_keep}"
            );
        }
        // Still-unreferenced optional modules stay pruned.
        for still_pruned in [
            "UnityEngine.WindModule.dll",
            "UnityEngine.ClothModule.dll",
            "UnityEngine.XRModule.dll",
            "UnityEngine.VRModule.dll",
            "UnityEngine.ARModule.dll",
            "UnityEngine.AIModule.dll",
            "UnityEngine.GridModule.dll",
        ] {
            assert!(
                pruned_ctrl.contains(still_pruned),
                "still-unreferenced optional module {still_pruned} should remain pruned"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_attribute_blob_typeof_preserves_target_module_without_assembly_ref() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_custom_attr_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();

        // Game DLL has NO AssemblyRef to ClothModule, only a CustomAttribute `#Blob` referencing
        // `typeof(UnityEngine.Cloth)` plus an unrelated English prose Tooltip string.
        let game = dir.join("GameAttr.dll");
        fs::write(
            &game,
            build_synthetic_dll_with_custom_attrs(
                3,
                &["UnityEngine.CoreModule"],
                &[
                    "UnityEngine.Cloth, UnityEngine.ClothModule, Version=0.0.0.0, Culture=neutral, PublicKeyToken=null",
                    "Hello, world",
                ],
            ),
        )
        .unwrap();

        let core_mod = dir.join("UnityEngine.CoreModule.dll");
        fs::write(&core_mod, build_synthetic_dll(10, &[], &[], &[], false)).unwrap();
        let cloth = dir.join("UnityEngine.ClothModule.dll");
        fs::write(
            &cloth,
            build_synthetic_dll(
                1,
                &["UnityEngine.CoreModule"],
                &[],
                &[(1, "UnityEngine", "Cloth")],
                false,
            ),
        )
        .unwrap();
        let wind = dir.join("UnityEngine.WindModule.dll");
        fs::write(
            &wind,
            build_synthetic_dll(
                1,
                &["UnityEngine.CoreModule"],
                &[],
                &[(1, "UnityEngine", "WindZone")],
                false,
            ),
        )
        .unwrap();

        let sel = compute_reachable_managed_assemblies_with_roots(
            &[game],
            &[("UnityEngine.CoreModule.dll".into(), core_mod)],
            &[
                ("UnityEngine.ClothModule.dll".into(), cloth),
                ("UnityEngine.WindModule.dll".into(), wind),
            ],
            &UnityLinkRules::default(),
            &ManagedTrimExtraRoots::default(),
        );
        let kept_f: BTreeSet<&str> = sel.kept_facades.iter().map(|(n, _)| n.as_str()).collect();
        let pruned_f: BTreeSet<&str> = sel.pruned_facades.iter().map(|(n, _)| n.as_str()).collect();
        assert!(
            kept_f.contains("UnityEngine.ClothModule.dll"),
            "CustomAttribute typeof(UnityEngine.Cloth) must preserve ClothModule"
        );
        assert!(
            pruned_f.contains("UnityEngine.WindModule.dll"),
            "unreferenced WindModule should still be pruned"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deduplicate_facade_dlls_removes_managed_duplicates_and_non_dll_sidecars() {
        assert!(is_release_managed_dll_name("System.Runtime.dll"));
        assert!(is_release_managed_dll_name("MyLib.DLL"));
        assert!(!is_release_managed_dll_name("System.Runtime.pdb"));
        assert!(!is_release_managed_dll_name("System.Runtime.xml"));
        assert!(!is_release_managed_dll_name("System.Runtime.mdb"));

        let managed = vec![
            (
                "netstandard.dll".into(),
                PathBuf::from("/m/netstandard.dll"),
            ),
            (
                "UnityEngine.CoreModule.dll".into(),
                PathBuf::from("/m/UnityEngine.CoreModule.dll"),
            ),
        ];
        let facades = vec![
            ("UnityEngine.AudioModule.dll".into(), PathBuf::from("/f/a")),
            (
                "netstandard.dll".into(),
                PathBuf::from("/f/netstandard.dll"),
            ),
            (
                "UnityEngine.AudioModule.pdb".into(),
                PathBuf::from("/f/a.pdb"),
            ),
            (
                "UnityEngine.AudioModule.xml".into(),
                PathBuf::from("/f/a.xml"),
            ),
            ("unityengine.audiomodule.dll".into(), PathBuf::from("/f/a2")),
        ];
        let deduped = deduplicate_facade_dlls(&managed, facades);
        let names: Vec<&str> = deduped.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["UnityEngine.AudioModule.dll"]);

        // Control: when `netstandard.dll` is NOT in `managed`, keep it in `facades`.
        let kept_when_missing = deduplicate_facade_dlls(
            &[],
            vec![(
                "netstandard.dll".into(),
                PathBuf::from("/f/netstandard.dll"),
            )],
        );
        assert_eq!(kept_when_missing.len(), 1);
    }

    #[test]
    fn parallel_trim_is_deterministic_and_pe_has_r2r_matches_parser() {
        let with_r2r = build_synthetic_dll(4, &[], &[], &[], true);
        let without_r2r = build_synthetic_dll(4, &[], &[], &[], false);
        assert!(pe_has_ready_to_run(&with_r2r));
        assert!(!pe_has_ready_to_run(&without_r2r));
        assert!(!pe_has_ready_to_run(b"not-a-pe"));

        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_det_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        let game = dir.join("Game.dll");
        fs::write(
            &game,
            build_synthetic_dll(5, &["System.Used0"], &[], &[], false),
        )
        .unwrap();

        let mut managed = Vec::new();
        for i in 0..32 {
            let name = format!("System.Used{i}.dll");
            let next = if i < 8 {
                vec![format!("System.Used{}", i + 1)]
            } else {
                Vec::new()
            };
            let refs: Vec<&str> = next.iter().map(String::as_str).collect();
            let p = dir.join(&name);
            fs::write(&p, build_synthetic_dll(3, &refs, &[], &[], i % 2 == 0)).unwrap();
            managed.push((name, p));
        }

        let first = compute_reachable_managed_assemblies(
            std::slice::from_ref(&game),
            &managed,
            &[],
            &UnityLinkRules::default(),
        );
        for _ in 0..5 {
            let next = compute_reachable_managed_assemblies(
                std::slice::from_ref(&game),
                &managed,
                &[],
                &UnityLinkRules::default(),
            );
            assert_eq!(first.kept_managed, next.kept_managed);
            assert_eq!(first.pruned_managed, next.pruned_managed);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_attribute_handles_array_generic_typeof_and_ignores_44_byte_serstring() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_cattr_edge_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();

        // 1. Array `typeof(System.Foo[])` + generic `typeof(System.Box`1[[System.Bar, netstandard]])`
        //    through pure facade `netstandard.dll` MUST forward to the defining BCL assemblies.
        let arr_str = "System.Foo[], netstandard, Version=2.1.0.0";
        let gen_str = "System.Box`1[[System.Bar, netstandard, Version=2.1.0.0]], netstandard, Version=2.1.0.0";

        // 2. 44-byte SerString (`0x2C == ','`) as in
        //    `[assembly: InternalsVisibleTo("UnityEngine.UnityWebRequestAssetBundleModule")]`
        //    MUST NOT be misparsed as `, UnityEngine.UnityWebRequestAssetBundleModule`.
        let ivt_name = "UnityEngine.UnityWebRequestAssetBundleModule";
        assert_eq!(ivt_name.len(), 44);
        assert_eq!(ivt_name.len() as u8, b',');

        let game = dir.join("Game.dll");
        fs::write(
            &game,
            build_synthetic_dll_with_custom_attrs(2, &[], &[arr_str, gen_str, ivt_name]),
        )
        .unwrap();
        let netstandard = dir.join("netstandard.dll");
        fs::write(
            &netstandard,
            build_synthetic_dll(
                1,
                &[
                    "System.FooImpl",
                    "System.BoxImpl",
                    "System.BarImpl",
                    "System.UnusedImpl",
                ],
                &[],
                &[
                    (1, "System", "Foo"),
                    (2, "System", "Box`1"),
                    (3, "System", "Bar"),
                    (4, "System", "Unused"),
                ],
                false,
            ),
        )
        .unwrap();
        let foo_impl = dir.join("System.FooImpl.dll");
        let box_impl = dir.join("System.BoxImpl.dll");
        let bar_impl = dir.join("System.BarImpl.dll");
        let unused_impl = dir.join("System.UnusedImpl.dll");
        for p in [&foo_impl, &box_impl, &bar_impl, &unused_impl] {
            fs::write(p, build_synthetic_dll(2, &[], &[], &[], false)).unwrap();
        }
        let uwr_ab = dir.join("UnityEngine.UnityWebRequestAssetBundleModule.dll");
        fs::write(&uwr_ab, build_synthetic_dll(1, &[], &[], &[], false)).unwrap();

        let sel = compute_reachable_managed_assemblies_with_roots(
            &[game],
            &[
                ("netstandard.dll".into(), netstandard),
                ("System.FooImpl.dll".into(), foo_impl),
                ("System.BoxImpl.dll".into(), box_impl),
                ("System.BarImpl.dll".into(), bar_impl),
                ("System.UnusedImpl.dll".into(), unused_impl),
            ],
            &[(
                "UnityEngine.UnityWebRequestAssetBundleModule.dll".into(),
                uwr_ab,
            )],
            &UnityLinkRules::default(),
            &ManagedTrimExtraRoots::default(),
        );
        let kept_m: BTreeSet<&str> = sel.kept_managed.iter().map(|(n, _)| n.as_str()).collect();
        let pruned_m: BTreeSet<&str> = sel.pruned_managed.iter().map(|(n, _)| n.as_str()).collect();
        let pruned_f: BTreeSet<&str> = sel.pruned_facades.iter().map(|(n, _)| n.as_str()).collect();

        assert!(
            kept_m.contains("System.FooImpl.dll"),
            "array typeof(System.Foo[]) must resolve through facade"
        );
        assert!(
            kept_m.contains("System.BoxImpl.dll"),
            "generic outer typeof(System.Box`1[...]) must resolve through facade"
        );
        assert!(
            kept_m.contains("System.BarImpl.dll"),
            "generic arg typeof(...[System.Bar]) must resolve through facade"
        );
        assert!(
            pruned_m.contains("System.UnusedImpl.dll"),
            "unreferenced impl should be pruned"
        );
        assert!(
            pruned_f.contains("UnityEngine.UnityWebRequestAssetBundleModule.dll"),
            "44-byte InternalsVisibleTo SerString length (0x2C) must NOT keep unreferenced module"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pe_header_bounds_checks_reject_short_data_dirs_and_file_check_matches_memory() {
        let mut with_r2r = build_synthetic_dll(4, &[], &[], &[], true);
        let without_r2r = build_synthetic_dll(4, &[], &[], &[], false);
        assert!(pe_has_ready_to_run(&with_r2r));
        assert!(!pe_has_ready_to_run(&without_r2r));

        // Verify file_has_ready_to_run matches pe_has_ready_to_run without full-file reads.
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_pe_bounds_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        let p_r2r = dir.join("r2r.dll");
        let p_il = dir.join("il.dll");
        fs::write(&p_r2r, &with_r2r).unwrap();
        fs::write(&p_il, &without_r2r).unwrap();
        assert!(file_has_ready_to_run(&p_r2r).unwrap());
        assert!(!file_has_ready_to_run(&p_il).unwrap());

        // Set NumberOfRvaAndSizes = 14 (no CLI directory at index 14): both must reject cleanly.
        let pe = le_u32(&with_r2r, 60).unwrap() as usize;
        let opt = pe + 24;
        let magic = le_u16(&with_r2r, opt).unwrap();
        let dirs_rel = if magic == 0x10b { 96 } else { 112 };
        let num_rva_off = opt + dirs_rel - 4;
        with_r2r[num_rva_off..num_rva_off + 4].copy_from_slice(&14u32.to_le_bytes());
        assert!(
            !pe_has_ready_to_run(&with_r2r),
            "PE with NumberOfRvaAndSizes == 14 must not read CLI directory"
        );
        assert!(
            parse_assembly_metadata(&with_r2r).is_none(),
            "parse_assembly_metadata must reject PE with NumberOfRvaAndSizes == 14"
        );

        // Also reject truncated SizeOfOptionalHeader smaller than 15 data directories.
        let mut short_opt = build_synthetic_dll(4, &[], &[], &[], true);
        short_opt[pe + 20..pe + 22].copy_from_slice(&(dirs_rel as u16 + 14 * 8).to_le_bytes());
        assert!(!pe_has_ready_to_run(&short_opt));
        assert!(parse_assembly_metadata(&short_opt).is_none());

        // Large DOS stub placing `e_lfanew` at 4096 (>= 4076): `file_has_ready_to_run` must extend
        // past the initial 4 KiB header read and still match `pe_has_ready_to_run`.
        let make_large_stub_pe = |has_r2r: bool| -> Vec<u8> {
            let pe_off = 4096usize;
            let opt_off = pe_off + 24;
            let sec_off = opt_off + 224;
            let cli_off = 0x2000usize;
            let mut img = vec![0u8; cli_off + 0x100];
            img[0..2].copy_from_slice(b"MZ");
            img[60..64].copy_from_slice(&(pe_off as u32).to_le_bytes());
            img[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
            img[pe_off + 6..pe_off + 8].copy_from_slice(&1u16.to_le_bytes());
            img[pe_off + 20..pe_off + 22].copy_from_slice(&224u16.to_le_bytes());
            img[opt_off..opt_off + 2].copy_from_slice(&0x10bu16.to_le_bytes());
            img[opt_off + 92..opt_off + 96].copy_from_slice(&16u32.to_le_bytes());
            let dd = opt_off + 96;
            img[dd + 14 * 8..dd + 14 * 8 + 4].copy_from_slice(&0x2000u32.to_le_bytes());
            img[dd + 14 * 8 + 4..dd + 14 * 8 + 8].copy_from_slice(&72u32.to_le_bytes());
            img[sec_off + 8..sec_off + 12].copy_from_slice(&0x100u32.to_le_bytes());
            img[sec_off + 12..sec_off + 16].copy_from_slice(&0x2000u32.to_le_bytes());
            img[sec_off + 16..sec_off + 20].copy_from_slice(&0x100u32.to_le_bytes());
            img[sec_off + 20..sec_off + 24].copy_from_slice(&(cli_off as u32).to_le_bytes());
            img[cli_off..cli_off + 4].copy_from_slice(&72u32.to_le_bytes());
            if has_r2r {
                img[cli_off + 64..cli_off + 68].copy_from_slice(&0x2080u32.to_le_bytes());
                img[cli_off + 68..cli_off + 72].copy_from_slice(&16u32.to_le_bytes());
            }
            img
        };
        let big_r2r = make_large_stub_pe(true);
        let big_il = make_large_stub_pe(false);
        let p_big_r2r = dir.join("big_stub_r2r.dll");
        let p_big_il = dir.join("big_stub_il.dll");
        fs::write(&p_big_r2r, &big_r2r).unwrap();
        fs::write(&p_big_il, &big_il).unwrap();
        assert!(pe_has_ready_to_run(&big_r2r));
        assert!(file_has_ready_to_run(&p_big_r2r).unwrap());
        assert!(!pe_has_ready_to_run(&big_il));
        assert!(!file_has_ready_to_run(&p_big_il).unwrap());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_attribute_fallback_frames_serstrings_without_length_prefix_bleed() {
        // 1. Mixed `(int, Type)` blob with a 46-byte (`0x2E == '.'`) SerString:
        //    previously raw scanning saw `".UnityEngine.Terrain"` and dropped the reference!
        let terrain_ref = "UnityEngine.Terrain, UnityEngine.TerrainModule";
        assert_eq!(terrain_ref.len(), 46);
        assert_eq!(terrain_ref.len() as u8, b'.');
        let mut blob_46 = vec![0x01, 0x00, 0x00, 0x00]; // i32 fixed arg = 1
        blob_46.push(terrain_ref.len() as u8);
        blob_46.extend_from_slice(terrain_ref.as_bytes());
        blob_46.extend_from_slice(&[0x00, 0x00]); // NumNamed = 0

        let mut asms = BTreeSet::new();
        let mut types = BTreeMap::new();
        extract_custom_attr_type_refs(&blob_46, &mut asms, &mut types);
        assert!(
            asms.contains("unityengine.terrainmodule"),
            "46-byte (0x2E) SerString in mixed (int, Type) blob must not be dropped: {asms:?}"
        );
        assert!(
            types
                .get("unityengine.terrainmodule")
                .is_some_and(|s| s.contains(&("UnityEngine".into(), "Terrain".into()))),
            "46-byte SerString type must not be corrupted: {types:?}"
        );

        // 2. Mixed `(int, Type)` blob with a 102-byte (`0x66 == 'f'`) full assembly-qualified name:
        //    previously raw scanning prefixed `'f'` onto `"System.Xml"` -> `"fSystem.Xml"`,
        //    causing pure-facade (`netstandard.dll`) forwarding to miss!
        let xml_ref = "System.Xml.XmlDocument, netstandard, Version=2.1.0.0, Culture=neutral, PublicKeyToken=cc7b13ffcd2ddd51";
        assert_eq!(xml_ref.len(), 102);
        assert_eq!(xml_ref.len() as u8, b'f');
        let mut blob_102 = vec![0x2A, 0x00, 0x00, 0x00]; // i32 fixed arg = 42
        blob_102.push(xml_ref.len() as u8);
        blob_102.extend_from_slice(xml_ref.as_bytes());
        blob_102.extend_from_slice(&[0x00, 0x00]); // NumNamed = 0

        let mut asms2 = BTreeSet::new();
        let mut types2 = BTreeMap::new();
        extract_custom_attr_type_refs(&blob_102, &mut asms2, &mut types2);
        assert!(asms2.contains("netstandard"));
        assert!(
            types2
                .get("netstandard")
                .is_some_and(|s| s.contains(&("System.Xml".into(), "XmlDocument".into()))),
            "102-byte (0x66) SerString in mixed (int, Type) blob must preserve exact namespace: {types2:?}"
        );

        // 3. Control: 44-byte (`0x2C == ','`) InternalsVisibleTo string in a mixed blob still
        //    must NOT falsely match as an assembly ref.
        let ivt_name = "UnityEngine.UnityWebRequestAssetBundleModule";
        assert_eq!(ivt_name.len(), 44);
        let mut blob_ivt = vec![0x01, 0x00, 0x00, 0x00];
        blob_ivt.push(ivt_name.len() as u8);
        blob_ivt.extend_from_slice(ivt_name.as_bytes());
        blob_ivt.extend_from_slice(&[0x00, 0x00]);
        let mut asms3 = BTreeSet::new();
        let mut types3 = BTreeMap::new();
        extract_custom_attr_type_refs(&blob_ivt, &mut asms3, &mut types3);
        assert!(
            !asms3.contains("unityengine.unitywebrequestassetbundlemodule"),
            "44-byte InternalsVisibleTo string in mixed blob must remain ignored: {asms3:?}"
        );
    }

    #[test]
    fn non_allowlisted_unity_facade_roots_its_dependencies_in_fixpoint() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_managed_trim_protected_facade_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();

        let game = dir.join("Game.dll");
        fs::write(&game, build_synthetic_dll(2, &[], &[], &[], false)).unwrap();

        let protected_facade = dir.join("UnityEngine.CustomFutureModule.dll");
        fs::write(
            &protected_facade,
            build_synthetic_dll(2, &["CustomFutureHelper"], &[], &[], false),
        )
        .unwrap();
        let helper = dir.join("CustomFutureHelper.dll");
        fs::write(&helper, build_synthetic_dll(2, &[], &[], &[], false)).unwrap();
        let unused = dir.join("UnusedHelper.dll");
        fs::write(&unused, build_synthetic_dll(2, &[], &[], &[], false)).unwrap();

        let sel = compute_reachable_managed_assemblies_with_roots(
            &[game],
            &[
                ("CustomFutureHelper.dll".into(), helper),
                ("UnusedHelper.dll".into(), unused),
            ],
            &[(
                "UnityEngine.CustomFutureModule.dll".into(),
                protected_facade,
            )],
            &UnityLinkRules::default(),
            &ManagedTrimExtraRoots::default(),
        );
        let kept_m: BTreeSet<&str> = sel.kept_managed.iter().map(|(n, _)| n.as_str()).collect();
        let kept_f: BTreeSet<&str> = sel.kept_facades.iter().map(|(n, _)| n.as_str()).collect();
        assert!(kept_f.contains("UnityEngine.CustomFutureModule.dll"));
        assert!(
            kept_m.contains("CustomFutureHelper.dll"),
            "non-allow-listed protected UnityEngine.* facade must traverse its AssemblyRefs"
        );
        assert!(!kept_m.contains("UnusedHelper.dll"));

        let _ = fs::remove_dir_all(&dir);
    }
}
