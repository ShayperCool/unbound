use super::macho::*;
use super::*;
use crate::ios_incremental::{
    IOS_RETAG_CACHE_VERSION, copy_file_if_changed, hash_file_into, hash_str,
    prune_directory_to_expected, sync_dir_into_expected, write_str_if_changed,
};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use unbound_project::plugins::Plugin;
use walkdir::WalkDir;

// =============================================================================
// `Assets/Plugins/iOS/` Native Plugin Scanner
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IosPluginKind {
    ObjCSource,   // .m
    ObjCppSource, // .mm
    CSource,      // .c
    CppSource,    // .cpp / .cc
    SwiftSource,  // .swift
    Header,       // .h / .hpp
    StaticLib,    // .a
    DynamicLib,   // .dylib
    Framework,    // .framework directory
    XcFramework,  // .xcframework directory
    Bundle,       // .bundle resource directory
}

impl IosPluginKind {
    pub fn is_compiled_source(self) -> bool {
        matches!(
            self,
            Self::ObjCSource
                | Self::ObjCppSource
                | Self::CSource
                | Self::CppSource
                | Self::SwiftSource
        )
    }

    pub fn is_linked_binary(self) -> bool {
        matches!(
            self,
            Self::StaticLib | Self::DynamicLib | Self::Framework | Self::XcFramework
        )
    }

    pub fn is_bundle_dir(self) -> bool {
        matches!(self, Self::Framework | Self::XcFramework | Self::Bundle)
    }

    pub fn pbx_file_type(self) -> &'static str {
        match self {
            Self::ObjCSource => "sourcecode.c.objc",
            Self::ObjCppSource => "sourcecode.cpp.objcpp",
            Self::CSource => "sourcecode.c.c",
            Self::CppSource => "sourcecode.cpp.cpp",
            Self::SwiftSource => "sourcecode.swift",
            Self::Header => "sourcecode.c.h",
            Self::StaticLib => "archive.ar",
            Self::DynamicLib => "compiled.mach-o.dylib",
            Self::Framework => "wrapper.framework",
            Self::XcFramework => "wrapper.xcframework",
            Self::Bundle => "wrapper.plug-in",
        }
    }
}

#[derive(Debug, Clone)]
pub struct IosPluginEntry {
    pub source_path: PathBuf,
    pub rel_path: String,
    pub kind: IosPluginKind,
    pub embed: bool,
    pub compile_flags: Option<String>,
    pub framework_dependencies: Vec<String>,
    /// When `true` (Apple Silicon Simulator fallback to a sibling `iphoneos` `arm64` static
    /// archive), `stage_ios_plugins` copies the `arm64` slice and retags its `LC_BUILD_VERSION`
    /// platform from `PLATFORM_IOS` (2) to `PLATFORM_IOSSIMULATOR` (7) in the staged copy.
    pub retag_arm64_for_sim: bool,
}

/// Scans `Assets/` and `Packages/` for iOS native plugins respecting `.meta` `PluginImporter`
/// settings (`iOS` enabled, `SDK` DeviceSDK/SimulatorSDK, `AddToEmbeddedBinaries`, `CompileFlags`,
/// `FrameworkDependencies`).
#[cfg_attr(not(test), allow(dead_code))]
pub fn scan_ios_plugins(project_root: &Path, sdk: IosSdk) -> Result<Vec<IosPluginEntry>> {
    scan_ios_plugins_with_packages(project_root, &[], sdk)
}

/// Scans `Assets/`, `Packages/`, and resolved UPM packages for iOS native plugins.
#[cfg_attr(not(test), allow(dead_code))]
pub fn scan_ios_plugins_with_packages(
    project_root: &Path,
    packages: &[unbound_project::packages::Package],
    sdk: IosSdk,
) -> Result<Vec<IosPluginEntry>> {
    Ok(scan_ios_plugins_with_skipped(project_root, packages, sdk, true, false, &[])?.0)
}

/// Scans `Assets/`, `Packages/`, and resolved UPM packages for iOS native plugins, optionally
/// pruning device-only `.a`/`.dylib`/`.framework`/`.xcframework` binaries when targeting
/// `iphonesimulator` (`arm64`). Mach-O / `ar` inspection is pure Rust so portable Xcode exports
/// (`allow_bitcode_recompile == false`) produce host-identical results across Linux, macOS, and Windows.
pub(super) fn scan_ios_plugins_with_skipped(
    project_root: &Path,
    packages: &[unbound_project::packages::Package],
    sdk: IosSdk,
    prune_sim_binaries: bool,
    allow_bitcode_recompile: bool,
    excluded_paths: &[String],
) -> Result<(Vec<IosPluginEntry>, Vec<PathBuf>)> {
    let excluded_set: BTreeSet<String> = excluded_paths
        .iter()
        .map(|p| p.replace('\\', "/").to_ascii_lowercase())
        .collect();
    let mut entries = Vec::new();
    let mut skipped_sim_archives = Vec::new();
    let mut scan_roots: Vec<(PathBuf, Option<String>)> = Vec::new();
    let mut seen_roots: BTreeSet<PathBuf> = BTreeSet::new();
    for root_name in ["Assets", "Packages"] {
        let dir = project_root.join(root_name);
        if dir.is_dir() {
            let canon = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
            if seen_roots.insert(canon) {
                scan_roots.push((dir, None));
            }
        }
    }
    for pkg in packages {
        if pkg.root.is_dir() {
            let canon = fs::canonicalize(&pkg.root).unwrap_or_else(|_| pkg.root.clone());
            let already_covered = seen_roots.iter().any(|r| canon.starts_with(r));
            if !already_covered && seen_roots.insert(canon) {
                scan_roots.push((pkg.root.clone(), Some(pkg.name.clone())));
            }
        }
    }

    for (dir, pkg_name) in scan_roots {
        let mut iter = WalkDir::new(&dir).into_iter();
        while let Some(Ok(entry)) = iter.next() {
            let path = entry.path();
            if path == dir {
                continue;
            }
            if entry.file_type().is_dir()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with('~') || n.starts_with('.'))
            {
                iter.skip_current_dir();
                continue;
            }
            let Some(ext) = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
            else {
                continue;
            };
            let kind = match (entry.file_type().is_dir(), ext.as_str()) {
                (true, "framework") => IosPluginKind::Framework,
                (true, "xcframework") => IosPluginKind::XcFramework,
                (true, "bundle") => IosPluginKind::Bundle,
                (false, "m") => IosPluginKind::ObjCSource,
                (false, "mm") => IosPluginKind::ObjCppSource,
                (false, "c") => IosPluginKind::CSource,
                (false, "cpp" | "cc") => IosPluginKind::CppSource,
                (false, "swift") => IosPluginKind::SwiftSource,
                (false, "h" | "hpp") => IosPluginKind::Header,
                (false, "a") => IosPluginKind::StaticLib,
                (false, "dylib") => IosPluginKind::DynamicLib,
                _ => continue,
            };

            if kind.is_bundle_dir() {
                // Do not recurse inside .framework / .xcframework / .bundle directories.
                iter.skip_current_dir();
            }

            let asset_path = if let Some(pkg) = &pkg_name {
                let Ok(rel) = path.strip_prefix(&dir) else {
                    continue;
                };
                format!(
                    "Packages/{pkg}/{}",
                    rel.to_string_lossy().replace('\\', "/")
                )
            } else {
                let Ok(rel) = path.strip_prefix(project_root) else {
                    continue;
                };
                rel.to_string_lossy().replace('\\', "/")
            };
            // Always skip Tests folders. For Editor folders, only include native plugins that have
            // an explicit PluginImporter `.meta` enabling iOS (some packages ship iOS `.framework`s
            // under an `Editor/` subfolder with `iPhone: enabled: 1` in `.meta`).
            if asset_path
                .split('/')
                .any(|seg| seg.eq_ignore_ascii_case("Tests"))
            {
                continue;
            }
            if !excluded_set.is_empty() && excluded_set.contains(&asset_path.to_ascii_lowercase()) {
                continue;
            }
            let in_editor_dir = asset_path
                .split('/')
                .any(|seg| seg.eq_ignore_ascii_case("Editor"));

            let plugin_meta: Option<Plugin> =
                unbound_project::plugins::native_plugin(path, &asset_path).or_else(|| {
                    if in_editor_dir {
                        return None;
                    }
                    // Files placed under `Plugins/iOS/` without a `.meta` still apply Unity's
                    // folder defaults so synthetic/clean projects work seamlessly.
                    let in_ios_folder = asset_path
                        .split('/')
                        .any(|seg| seg.eq_ignore_ascii_case("iOS"));
                    in_ios_folder.then(|| {
                        unbound_project::plugins::native_plugin_from_meta(
                            path,
                            &asset_path,
                            &unbound_yaml::Value::default(),
                        )
                    })
                });

            let Some(plugin) = plugin_meta else {
                continue;
            };
            if !plugin.compatible_with("iOS") {
                continue;
            }

            // Respect DeviceSDK vs SimulatorSDK plugin setting.
            if let Some(sdk_setting) = plugin.ios_setting("SDK") {
                let s = sdk_setting.trim();
                let compatible_sdk = match sdk {
                    IosSdk::Device => !s.eq_ignore_ascii_case("SimulatorSDK"),
                    IosSdk::Simulator => !s.eq_ignore_ascii_case("DeviceSDK"),
                };
                if !compatible_sdk {
                    continue;
                }
            }

            // For Apple Silicon iOS Simulator builds, static archives that lack a complete `arm64`
            // Simulator slice can still link and run natively when either a sibling `iphoneos`
            // `arm64` archive (e.g. `iphonesimulator/` paired with `iphoneos/`) or the archive
            // itself carries a complete `arm64` `iphoneos` slice (`LC_BUILD_VERSION` or
            // `LC_VERSION_MIN_IPHONEOS`) that can be retagged in place to `IOSSIMULATOR` on the
            // staged copy. Otherwise skip cleanly.
            let mut staged_source_path = path.to_path_buf();
            let mut retag_arm64_for_sim = false;
            if prune_sim_binaries
                && sdk == IosSdk::Simulator
                && matches!(
                    kind,
                    IosPluginKind::StaticLib
                        | IosPluginKind::DynamicLib
                        | IosPluginKind::Framework
                        | IosPluginKind::XcFramework
                )
                && !binary_supports_ios_simulator_arm64(path, kind)
            {
                if kind == IosPluginKind::StaticLib
                    && let Some(sibling_dev) =
                        find_sibling_iphoneos_arm64_archive(path, allow_bitcode_recompile)
                {
                    println!(
                        "Retagging sibling iphoneos arm64 archive for iOS plugin '{}' on iphonesimulator (arm64)",
                        asset_path
                    );
                    staged_source_path = sibling_dev;
                    retag_arm64_for_sim = true;
                } else if kind == IosPluginKind::StaticLib
                    && archive_has_retaggable_iphoneos_arm64(path, allow_bitcode_recompile)
                {
                    println!(
                        "Retagging device-only iphoneos arm64 archive for iOS plugin '{}' on iphonesimulator (arm64)",
                        asset_path
                    );
                    retag_arm64_for_sim = true;
                } else {
                    println!(
                        "Skipping iOS binary plugin '{}' for iphonesimulator (arm64): no iOS Simulator arm64 slice",
                        asset_path
                    );
                    push_skipped_sim_binary_paths(path, kind, &mut skipped_sim_archives);
                    continue;
                }
            }

            let embed = plugin
                .ios_setting("AddToEmbeddedBinaries")
                .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
                .unwrap_or_else(|| match kind {
                    IosPluginKind::Framework | IosPluginKind::DynamicLib => true,
                    IosPluginKind::XcFramework => xcframework_is_dynamic(path),
                    _ => false,
                });

            let compile_flags = plugin
                .ios_setting("CompileFlags")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            let framework_dependencies = plugin
                .ios_setting("FrameworkDependencies")
                .map(|raw| {
                    raw.split([';', ','])
                        .map(|s| s.trim().trim_end_matches(".framework").to_string())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            entries.push(IosPluginEntry {
                source_path: staged_source_path,
                rel_path: asset_path,
                kind,
                embed,
                compile_flags,
                framework_dependencies,
                retag_arm64_for_sim,
            });
        }
    }
    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok((entries, skipped_sim_archives))
}

/// Removes native iOS plugins excluded by `PluginImporter.SetIncludeInBuildDelegate` callbacks
/// (invoked during `BuildPlayerProcessor.PrepareForBuild` / `IPreprocessBuildWithReport`).
pub(super) fn filter_excluded_ios_plugins(
    plugins: &mut Vec<IosPluginEntry>,
    excluded_paths: &[String],
) -> usize {
    if excluded_paths.is_empty() {
        return 0;
    }
    let excluded: BTreeSet<String> = excluded_paths
        .iter()
        .map(|p| p.replace('\\', "/").to_ascii_lowercase())
        .collect();
    let before = plugins.len();
    plugins.retain(|entry| {
        let rel = entry.rel_path.replace('\\', "/").to_ascii_lowercase();
        !excluded.contains(&rel)
    });
    before - plugins.len()
}

pub(super) const SIM_SKIPPED_STUBS_REL_PATH: &str = "Libraries/Plugins/UnboundSimSkippedStubs.c";
pub(super) const SIM_SKIPPED_EXPORTS_REL_PATH: &str = "UnboundManaged/sim-skipped-exports.txt";

pub(super) const SIM_POSTPROCESS_STUBS_REL_PATH: &str =
    "Libraries/Plugins/UnboundSimPostprocessStubs.mm";

pub(super) fn push_skipped_sim_binary_paths(
    path: &Path,
    kind: IosPluginKind,
    out: &mut Vec<PathBuf>,
) {
    match kind {
        IosPluginKind::StaticLib | IosPluginKind::DynamicLib => {
            if path.is_file() {
                out.push(path.to_path_buf());
            }
        }
        IosPluginKind::Framework => {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                let inner = path.join(stem);
                if inner.is_file() {
                    out.push(inner);
                }
            }
        }
        IosPluginKind::XcFramework => {
            for entry in WalkDir::new(path).into_iter().filter_map(|e| e.ok()) {
                let p = entry.path();
                if entry.file_type().is_dir()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("framework"))
                    && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                {
                    let inner = p.join(stem);
                    if inner.is_file() {
                        out.push(inner);
                    }
                } else if entry.file_type().is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("a"))
                {
                    out.push(p.to_path_buf());
                }
            }
        }
        _ => {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SimExportKind {
    CFunc,
    CData,
    ObjcClass,
}

pub(super) fn is_valid_c_ident(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(super) fn write_sim_postprocess_stubs_mm(
    xcode_dir: &Path,
    syms: &BTreeMap<String, SimExportKind>,
) -> Result<StagedPlugin> {
    let plugins_dir = xcode_dir.join("Libraries/Plugins");
    fs::create_dir_all(&plugins_dir)?;
    let stub_path = xcode_dir.join(SIM_POSTPROCESS_STUBS_REL_PATH);
    let mut src = String::from(
        "// Auto-generated weak Simulator stubs for postprocessor-added device-only binaries.\n\
         #import <Foundation/Foundation.h>\n\
         #include <stdint.h>\n\
         #include <string.h>\n\n",
    );
    let mut objc_classes: BTreeSet<&str> = BTreeSet::new();
    let mut c_funcs: Vec<&str> = Vec::new();
    let mut c_data: Vec<&str> = Vec::new();
    for (raw_sym, kind) in syms {
        match kind {
            SimExportKind::ObjcClass => {
                if let Some(cls) = raw_sym
                    .strip_prefix("_OBJC_CLASS_$_")
                    .or_else(|| raw_sym.strip_prefix("_OBJC_METACLASS_$_"))
                    && is_valid_c_ident(cls)
                {
                    objc_classes.insert(cls);
                }
            }
            SimExportKind::CFunc => {
                if let Some(c_name) = raw_sym.strip_prefix('_')
                    && is_valid_c_ident(c_name)
                {
                    c_funcs.push(c_name);
                }
            }
            SimExportKind::CData => {
                if let Some(c_name) = raw_sym.strip_prefix('_')
                    && is_valid_c_ident(c_name)
                {
                    c_data.push(c_name);
                }
            }
        }
    }

    if objc_classes.is_empty() && c_funcs.is_empty() && c_data.is_empty() {
        src.push_str("extern \"C\" int unbound_sim_postprocess_stubs_anchor(void) { return 0; }\n");
    } else {
        if !objc_classes.is_empty() {
            src.push_str(
                "static NSMethodSignature* unbound_sim_stub_signature(SEL sel) {\n\
                 \x20   const char* name = sel_getName(sel);\n\
                 \x20   size_t colons = 0;\n\
                 \x20   if (name != NULL) {\n\
                 \x20       for (const char* p = name; *p != '\\0'; ++p) {\n\
                 \x20           if (*p == ':') ++colons;\n\
                 \x20       }\n\
                 \x20   }\n\
                 \x20   if (colons > 16) colons = 16;\n\
                 \x20   char sig[32];\n\
                 \x20   sig[0] = '@'; sig[1] = '@'; sig[2] = ':';\n\
                 \x20   for (size_t i = 0; i < colons; ++i) sig[3 + i] = '@';\n\
                 \x20   sig[3 + colons] = '\\0';\n\
                 \x20   return [NSMethodSignature signatureWithObjCTypes:sig];\n\
                 }\n\
                 @interface UnboundSimStubObject : NSObject\n\
                 @end\n\
                 @implementation UnboundSimStubObject\n\
                 + (NSMethodSignature *)methodSignatureForSelector:(SEL)sel {\n\
                 \x20   return [super methodSignatureForSelector:sel] ?: unbound_sim_stub_signature(sel);\n\
                 }\n\
                 + (void)forwardInvocation:(NSInvocation *)inv {\n\
                 \x20   unsigned char zero[64] = {0};\n\
                 \x20   NSUInteger len = inv.methodSignature.methodReturnLength;\n\
                 \x20   if (len > 0 && len <= sizeof(zero)) [inv setReturnValue:zero];\n\
                 }\n\
                 - (NSMethodSignature *)methodSignatureForSelector:(SEL)sel {\n\
                 \x20   return [super methodSignatureForSelector:sel] ?: unbound_sim_stub_signature(sel);\n\
                 }\n\
                 - (void)forwardInvocation:(NSInvocation *)inv {\n\
                 \x20   unsigned char zero[64] = {0};\n\
                 \x20   NSUInteger len = inv.methodSignature.methodReturnLength;\n\
                 \x20   if (len > 0 && len <= sizeof(zero)) [inv setReturnValue:zero];\n\
                 }\n\
                 @end\n\n",
            );
            for cls in &objc_classes {
                src.push_str(&format!(
                    "@interface {cls} : UnboundSimStubObject\n@end\n@implementation {cls}\n@end\n"
                ));
            }
            src.push('\n');
        }
        if !c_data.is_empty() {
            src.push_str("extern \"C\" {\n");
            for sym in &c_data {
                src.push_str(&format!("__attribute__((weak)) void* {sym} = NULL;\n"));
            }
            src.push_str("}\n\n");
        }
        if !c_funcs.is_empty() {
            src.push_str("extern \"C\" {\n");
            for sym in &c_funcs {
                src.push_str(&format!(
                    "__attribute__((weak)) intptr_t {sym}(void) {{ return 0; }}\n"
                ));
            }
            src.push_str("}\n");
        }
    }

    write_str_if_changed(&stub_path, &src)?;
    Ok(StagedPlugin {
        xcode_rel_path: SIM_POSTPROCESS_STUBS_REL_PATH.to_string(),
        name: "UnboundSimPostprocessStubs.mm".to_string(),
        kind: IosPluginKind::ObjCppSource,
        embed: false,
        compile_flags: None,
        framework_dependencies: Vec::new(),
    })
}

/// Parses unresolved Mach-O linker identifiers from Apple `ld` diagnostics.
pub(super) fn parse_ld_undefined_symbols(output: &str) -> BTreeSet<String> {
    let mut undefs = BTreeSet::new();
    let mut in_section = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Undefined ") && trimmed.contains(" for architecture ") {
            in_section = true;
            continue;
        }
        if !in_section {
            continue;
        }
        if trimmed.starts_with("ld: ") && trimmed.contains(" not found") {
            in_section = false;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('"')
            && let Some((sym, after)) = rest.split_once("\", referenced from:")
            && after.is_empty()
            && !sym.is_empty()
        {
            undefs.insert(sym.to_string());
        }
    }
    undefs
}

pub(super) fn filter_stubbable_c_export(raw_name: &str) -> Option<&str> {
    let c_name = raw_name.trim().strip_prefix('_')?;
    if !c_name.is_empty()
        && !c_name.starts_with("_Z")
        && !c_name.starts_with("OBJC_")
        && c_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        Some(c_name)
    } else {
        None
    }
}

pub(super) fn undefined_c_exports_in_managed_lib(managed_lib: &Path) -> Result<BTreeSet<String>> {
    let mut needed = BTreeSet::new();
    if !managed_lib.is_file() {
        return Ok(needed);
    }
    let undef_out = Command::new("nm").args(["-u"]).arg(managed_lib).output()?;
    if !undef_out.status.success() {
        return Ok(needed);
    }
    for line in String::from_utf8_lossy(&undef_out.stdout).lines() {
        if let Some(c_name) = filter_stubbable_c_export(line) {
            needed.insert(c_name.to_string());
        }
    }
    Ok(needed)
}

pub(super) fn write_sim_skipped_stubs_c(
    xcode_dir: &Path,
    stub_syms: &BTreeSet<String>,
) -> Result<StagedPlugin> {
    let plugins_dir = xcode_dir.join("Libraries/Plugins");
    fs::create_dir_all(&plugins_dir)?;
    let stub_path = xcode_dir.join(SIM_SKIPPED_STUBS_REL_PATH);
    let mut src = String::from(
        "// Auto-generated weak Simulator stubs for device-only .a plugins without arm64-simulator slices.\n\
         #include <stdint.h>\n\
         #include <string.h>\n\n",
    );
    if stub_syms.is_empty() {
        src.push_str(
            "// Populated when building for iphonesimulator if managed code references skipped archives.\n\
             int unbound_sim_skipped_stubs_anchor(void) { return 0; }\n",
        );
    } else {
        src.push_str("static uintptr_t s_unbound_sim_stub_sentinel[16] = {0};\n\n");
        for sym in stub_syms {
            // SWIG / C P/Invoke string getters are marshaled as heap-allocated C strings (freed by
            // the .NET marshaler via CoTaskMemFree/free), so returning `strdup(...)` avoids both
            // ArgumentNullException on dictionary keys and invalid free() on string literals.
            let body = if sym.ends_with("_DefaultName_get") || sym.ends_with("_NameInternal_get") {
                "return (intptr_t)strdup(\"[DEFAULT]\");"
            } else if sym.ends_with("_error_message")
                || sym.ends_with("_version_string")
                || sym.ends_with("_kEventPurchase_get")
            {
                "return (intptr_t)strdup(\"\");"
            } else if sym.contains("_CreateInternal")
                || sym.contains("_GetInstanceInternal")
                || sym.contains("_GetInstallationsInternal")
            {
                "return (intptr_t)&s_unbound_sim_stub_sentinel;"
            } else {
                "return 0;"
            };
            src.push_str(&format!(
                "__attribute__((weak)) intptr_t {sym}(void) {{ {body} }}\n"
            ));
        }
    }
    write_str_if_changed(&stub_path, &src)?;
    Ok(StagedPlugin {
        xcode_rel_path: SIM_SKIPPED_STUBS_REL_PATH.to_string(),
        name: "UnboundSimSkippedStubs.c".to_string(),
        kind: IosPluginKind::CSource,
        embed: false,
        compile_flags: None,
        framework_dependencies: Vec::new(),
    })
}

/// On Apple Silicon Simulator (`iphonesimulator`, `arm64`), generates weak C no-op stubs solely
/// for `[DllImport("__Internal")]` extern C entry points referenced by `libunbound_managed.a`
/// that were defined in legacy device-only `.a` archives skipped during scanning. Never called
/// for `--device` builds.
pub(super) fn generate_sim_skipped_archive_stubs(
    xcode_dir: &Path,
    managed_lib: &Path,
    skipped_archives: &[PathBuf],
) -> Result<Option<StagedPlugin>> {
    if skipped_archives.is_empty() || !managed_lib.is_file() {
        return Ok(None);
    }
    let needed = undefined_c_exports_in_managed_lib(managed_lib)?;
    if needed.is_empty() {
        return Ok(None);
    }

    let mut defined_in_skipped = BTreeSet::new();
    for archive in skipped_archives {
        extract_defined_c_exports_from_archive(archive, &mut defined_in_skipped);
    }
    let stub_syms: BTreeSet<String> = defined_in_skipped.intersection(&needed).cloned().collect();
    if stub_syms.is_empty() {
        return Ok(None);
    }

    let staged = write_sim_skipped_stubs_c(xcode_dir, &stub_syms)?;
    println!(
        "Generated {} weak Simulator stub(s) for {} skipped device-only .a plugin(s)",
        stub_syms.len(),
        skipped_archives.len()
    );
    Ok(Some(staged))
}

/// For portable `--export-xcode --simulator` exports, extracts the defined C entry points from all
/// pruned device-only `.a` archives into `UnboundManaged/sim-skipped-exports.txt` and registers
/// `Libraries/Plugins/UnboundSimSkippedStubs.c` in the Xcode project so `--build-exported-libs`
/// can populate the exact weak stubs once `libunbound_managed.a` is built on macOS.
pub(super) fn stage_sim_skipped_stubs_for_export(
    xcode_dir: &Path,
    skipped_archives: &[PathBuf],
) -> Result<Option<StagedPlugin>> {
    if skipped_archives.is_empty() {
        return Ok(None);
    }
    let mut candidate_exports = BTreeSet::new();
    for archive in skipped_archives {
        extract_defined_c_exports_from_archive(archive, &mut candidate_exports);
    }
    if candidate_exports.is_empty() {
        return Ok(None);
    }
    let exports_path = xcode_dir.join(SIM_SKIPPED_EXPORTS_REL_PATH);
    if let Some(parent) = exports_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut text = String::new();
    for name in &candidate_exports {
        text.push_str(name);
        text.push('\n');
    }
    write_str_if_changed(&exports_path, &text)?;
    let staged = write_sim_skipped_stubs_c(xcode_dir, &BTreeSet::new())?;
    println!(
        "Recorded {} candidate export(s) from {} skipped device-only .a plugin(s) for Simulator weak stubs",
        candidate_exports.len(),
        skipped_archives.len()
    );
    Ok(Some(staged))
}

pub(super) fn materialize_sim_skipped_stubs_from_needed(
    xcode_dir: &Path,
    needed: &BTreeSet<String>,
) -> Result<usize> {
    let exports_path = xcode_dir.join(SIM_SKIPPED_EXPORTS_REL_PATH);
    if !exports_path.is_file() {
        return Ok(0);
    }
    let text = fs::read_to_string(&exports_path)?;
    let stub_syms: BTreeSet<String> = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && needed.contains(*s))
        .map(str::to_string)
        .collect();
    write_sim_skipped_stubs_c(xcode_dir, &stub_syms)?;
    Ok(stub_syms.len())
}

pub(super) fn materialize_sim_skipped_stubs_for_export(
    xcode_dir: &Path,
    managed_lib: &Path,
) -> Result<()> {
    let exports_path = xcode_dir.join(SIM_SKIPPED_EXPORTS_REL_PATH);
    if !exports_path.is_file() {
        return Ok(());
    }
    let needed = undefined_c_exports_in_managed_lib(managed_lib)?;
    let count = materialize_sim_skipped_stubs_from_needed(xcode_dir, &needed)?;
    if count > 0 {
        println!(
            "Generated {count} weak Simulator stub(s) in {SIM_SKIPPED_STUBS_REL_PATH} for exported Xcode project"
        );
    }
    Ok(())
}

// =============================================================================
// Xcode Project Staging & `project.pbxproj` Generation
// =============================================================================

pub(super) struct StagedPlugin {
    pub(super) xcode_rel_path: String,
    pub(super) name: String,
    pub(super) kind: IosPluginKind,
    pub(super) embed: bool,
    pub(super) compile_flags: Option<String>,
    pub(super) framework_dependencies: Vec<String>,
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn stage_ios_plugins(
    xcode_dir: &Path,
    plugins: &[IosPluginEntry],
    deployment_target: &str,
    allow_bitcode_recompile: bool,
    skipped_sim_archives: &mut Vec<PathBuf>,
) -> Result<Vec<StagedPlugin>> {
    let plugins_root = xcode_dir.join("Libraries/Plugins");
    let (staged, expected) = stage_ios_plugins_incremental(
        xcode_dir,
        plugins,
        deployment_target,
        allow_bitcode_recompile,
        None,
        skipped_sim_archives,
    )?;
    prune_directory_to_expected(&plugins_root, &expected, true)?;
    Ok(staged)
}

pub(super) fn stage_ios_plugins_incremental(
    xcode_dir: &Path,
    plugins: &[IosPluginEntry],
    deployment_target: &str,
    allow_bitcode_recompile: bool,
    retag_cache_dir: Option<&Path>,
    skipped_sim_archives: &mut Vec<PathBuf>,
) -> Result<(Vec<StagedPlugin>, BTreeSet<PathBuf>)> {
    let plugins_root = xcode_dir.join("Libraries/Plugins");
    let mut expected_files: BTreeSet<PathBuf> = BTreeSet::new();
    if plugins.is_empty() {
        return Ok((Vec::new(), expected_files));
    }
    fs::create_dir_all(&plugins_root)?;

    let mut staged = Vec::new();
    for entry in plugins {
        let rel_stripped = entry
            .rel_path
            .strip_prefix("Assets/Plugins/iOS/")
            .or_else(|| entry.rel_path.strip_prefix("Assets/Plugins/"))
            .or_else(|| entry.rel_path.strip_prefix("Assets/"))
            .unwrap_or(&entry.rel_path);
        let dest = plugins_root.join(rel_stripped);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        if entry.source_path.is_dir() {
            sync_dir_into_expected(
                &entry.source_path,
                &dest,
                false,
                &mut expected_files,
                &plugins_root,
            )?;
        } else if entry.retag_arm64_for_sim {
            let retag_ok = if let Some(cache_dir) = retag_cache_dir {
                let mut kh = blake3::Hasher::new();
                kh.update(b"unbound-ios-retag-v1\0");
                kh.update(&IOS_RETAG_CACHE_VERSION.to_le_bytes());
                hash_str(&mut kh, deployment_target);
                kh.update(&[u8::from(allow_bitcode_recompile)]);
                hash_file_into(&mut kh, &entry.source_path)?;
                let cache_key = kh.finalize().to_hex().to_string();
                let cached_path = cache_dir.join(format!("{cache_key}.a"));
                if cached_path.is_file() {
                    copy_file_if_changed(&cached_path, &dest)?;
                    Ok(())
                } else {
                    fs::create_dir_all(cache_dir)?;
                    let tmp_retag =
                        cache_dir.join(format!(".{cache_key}.{}.tmp", std::process::id()));
                    let res = copy_and_retag_archive_for_ios_simulator(
                        &entry.source_path,
                        &tmp_retag,
                        deployment_target,
                        allow_bitcode_recompile,
                    );
                    match res {
                        Ok(_) => {
                            let _ = fs::rename(&tmp_retag, &cached_path);
                            let src_for_dest = if cached_path.is_file() {
                                &cached_path
                            } else {
                                &tmp_retag
                            };
                            copy_file_if_changed(src_for_dest, &dest)?;
                            let _ = fs::remove_file(&tmp_retag);
                            Ok(())
                        }
                        Err(err) => {
                            let _ = fs::remove_file(&tmp_retag);
                            Err(err)
                        }
                    }
                }
            } else {
                let tmp_dest = dest.with_extension(format!("retag.{}.tmp", std::process::id()));
                let res = copy_and_retag_archive_for_ios_simulator(
                    &entry.source_path,
                    &tmp_dest,
                    deployment_target,
                    allow_bitcode_recompile,
                );
                match res {
                    Ok(_) => {
                        copy_file_if_changed(&tmp_dest, &dest)?;
                        let _ = fs::remove_file(&tmp_dest);
                        Ok(())
                    }
                    Err(err) => {
                        let _ = fs::remove_file(&tmp_dest);
                        Err(err)
                    }
                }
            };
            if let Err(err) = retag_ok {
                if archive_contains_llvm_bitcode(&entry.source_path) {
                    eprintln!(
                        "Warning: skipping LLVM bitcode archive '{}' for iphonesimulator (arm64) after recompilation failed: {err:#}",
                        entry.rel_path
                    );
                    let _ = fs::remove_file(&dest);
                    skipped_sim_archives.push(entry.source_path.clone());
                    continue;
                }
                return Err(err);
            }
            if let Ok(rel) = dest.strip_prefix(&plugins_root) {
                expected_files.insert(rel.to_path_buf());
            }
        } else {
            copy_file_if_changed(&entry.source_path, &dest)?;
            if let Ok(rel) = dest.strip_prefix(&plugins_root) {
                expected_files.insert(rel.to_path_buf());
            }
        }
        let xcode_rel_path = format!("Libraries/Plugins/{}", rel_stripped.replace('\\', "/"));
        let name = entry
            .source_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(rel_stripped)
            .to_string();
        staged.push(StagedPlugin {
            xcode_rel_path,
            name,
            kind: entry.kind,
            embed: entry.embed,
            compile_flags: entry.compile_flags.clone(),
            framework_dependencies: entry.framework_dependencies.clone(),
        });
    }
    Ok((staged, expected_files))
}
