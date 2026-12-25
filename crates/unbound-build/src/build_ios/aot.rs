use super::finalize::*;
use super::macho_reloc::*;
use super::pipeline::*;
use super::trim_roots::*;
use super::*;
use crate::build_android_gradle::{
    extract_xml_attr, extract_xml_elements, opening_tag_slice, xml_escape,
};
use crate::ios_incremental::{
    IOS_AOT_CACHE_VERSION, IosAotFingerprint, blake3_file_hex, copy_file_if_changed,
    hash_dir_contents, hash_file_into, hash_str, prune_directory_to_expected, remove_dir_if_exists,
    remove_file_if_exists, write_executable_if_changed, write_str_if_changed,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct IosCompiledManaged {
    pub(super) packed_paths: Vec<String>,
    pub(super) dll_paths: Vec<PathBuf>,
    pub(super) root_assembly_names: Vec<String>,
    /// Specific `(assembly, full_type_name)` entries to preserve in `GameTrimRoots.xml`
    /// (scene/Resources `MonoBehaviour`s, `[RuntimeInitializeOnLoadMethod]`, `[Preserve]`,
    /// `[Inject]`, and concrete `MonoBehaviour`/`ScriptableObject` subclasses).
    pub(super) root_types: BTreeMap<String, BTreeSet<String>>,
    /// Data-only `[Serializable]` `(assembly, full_type_name)` entries preserved with fields and
    /// constructors only (`preserve="fields"` + `.ctor`), keeping unused methods trimmed.
    pub(super) serializable_types: BTreeMap<String, BTreeSet<String>>,
    /// Closed BCL collection Runtime Directives (`rd.xml` `<Type Name="..." Dynamic="Required All" />`)
    /// needed for `BinaryFormatter` deserialization of `[Serializable]` `List<T>` types in
    /// assemblies that reference `BinaryFormatter`.
    pub(super) binary_formatter_rd_types: BTreeSet<String>,
    /// Closed `Sirenix.Serialization` (Odin Serializer) formatter/serializer Runtime Directives
    /// (`rd.xml` `<Type Name="..." Dynamic="Required All" />`) needed when Odin instantiates
    /// generic formatters over value/user types via `MakeGenericType` under NativeAOT.
    pub(super) odin_serializer_rd_types: BTreeSet<String>,
    /// Closed generic `(defining_assembly, clr_type_name)` entries emitted as
    /// `[DynamicDependency(DynamicallyAccessedMemberTypes.All, ...)]` attributes on
    /// `IosScriptRegistry.RegisterGenerated()` (for closed generic ECS systems/filters whose
    /// non-public fields and constructors are accessed via reflection under NativeAOT).
    pub(super) dynamic_dependency_types: BTreeSet<(String, String)>,
    /// Aggregated Unity `link.xml` rules converted into `LinkXmlTrimRoots.xml`.
    pub(super) link_rules: UnityLinkRules,
    /// Assemblies to scan for `[RuntimeInitializeOnLoadMethod]` at runtime.
    pub(super) initializer_assemblies: Vec<String>,
    pub(super) facade_dir: Option<PathBuf>,
    pub(super) script_map: BTreeMap<String, IosScriptEntry>,
    /// Precompiled plugin DLL `.meta` GUID -> simple assembly name (for `{fileID: hash, guid}` scripts).
    pub(super) plugin_dll_guids: BTreeMap<String, String>,
    /// Static ECMA-335 assembly references per simple assembly name (for `Assembly.GetReferencedAssemblies` on NativeAOT).
    pub(super) assembly_references: BTreeMap<String, Vec<String>>,
}

pub(super) struct IosManagedAotArtifacts {
    pub(super) managed_lib_bytes: u64,
    pub(super) bootstrap_lib_bytes: u64,
}

/// Filters Unity module type-forwarding facade DLLs needed by `Unbound.IosHost` under NativeAOT.
pub(super) fn collect_ios_facade_dlls(facade_dir: &Path) -> Result<Vec<PathBuf>> {
    if !facade_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut facade_dlls: Vec<PathBuf> = fs::read_dir(facade_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")))
        .collect();
    facade_dlls.sort();
    let mut out = Vec::new();
    for dll in facade_dlls {
        let Some(fname) = dll.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = fname.to_ascii_lowercase();
        // Skip our own UnityEngine.CoreModule (referenced via ProjectReference), Editor
        // facades, and framework assemblies provided by the NativeAOT runtime pack.
        if lower == "unityengine.coremodule.dll"
            || lower.starts_with("unityeditor")
            || lower.starts_with("unity.android.")
            || lower == "mscorlib.dll"
            || lower == "netstandard.dll"
            || lower.starts_with("system.")
        {
            continue;
        }
        if !lower.starts_with("unityengine") && !lower.starts_with("unity.") {
            continue;
        }
        out.push(dll);
    }
    Ok(out)
}

pub(super) fn render_ios_game_props(
    libs_output_dir_prop: &str,
    ref_paths: &[String],
    root_assemblies: &[String],
    descriptor_paths: &[String],
    rd_xml_paths: &[String],
    compile_paths: &[String],
) -> String {
    let mut props = String::new();
    props.push_str("<Project>\n  <PropertyGroup>\n");
    props.push_str(&format!("    {libs_output_dir_prop}\n"));
    props.push_str("  </PropertyGroup>\n  <ItemGroup>\n");
    for path in ref_paths {
        props.push_str(&format!(
            "    <Reference Include=\"{}\" />\n",
            xml_escape(path)
        ));
    }
    for root_asm in root_assemblies {
        props.push_str(&format!(
            "    <TrimmerRootAssembly Include=\"{}\" />\n",
            xml_escape(root_asm)
        ));
    }
    for desc in descriptor_paths {
        props.push_str(&format!(
            "    <TrimmerRootDescriptor Include=\"{}\" />\n",
            xml_escape(desc)
        ));
    }
    for rd_path in rd_xml_paths {
        props.push_str(&format!(
            "    <RdXmlFile Include=\"{}\" />\n",
            xml_escape(rd_path)
        ));
    }
    for cs_path in compile_paths {
        props.push_str(&format!(
            "    <Compile Include=\"{}\" />\n",
            xml_escape(cs_path)
        ));
    }
    props.push_str("  </ItemGroup>\n</Project>\n");
    props
}

/// Stages portable NativeAOT build inputs inside `<xcode_dir>/UnboundManaged/` using strictly
/// relative `$(MSBuildThisFileDirectory)` MSBuild paths so the exported Xcode project builds
/// cleanly on macOS regardless of where it was exported (Linux, Windows, or macOS).
/// Returns a deterministic content fingerprint covering all staged NativeAOT inputs so callers
/// know whether macOS-compiled `Libraries/libunbound_*.a` archives must be invalidated.
pub(super) fn stage_portable_managed_aot_inputs(
    xcode_dir: &Path,
    compiled: &IosCompiledManaged,
    manifest: &IosExportManifest,
) -> Result<String> {
    let managed_root = xcode_dir.join("UnboundManaged");
    let assemblies_dir = managed_root.join("Assemblies");
    let facades_dir = managed_root.join("Facades");
    fs::create_dir_all(&assemblies_dir)?;

    let mut ref_paths: Vec<String> = Vec::new();
    let mut seen_refs: BTreeSet<String> = BTreeSet::new();
    let mut expected_assemblies: BTreeSet<PathBuf> = BTreeSet::new();
    let mut expected_facades: BTreeSet<PathBuf> = BTreeSet::new();

    let mut fp_hasher = blake3::Hasher::new();
    fp_hasher.update(b"unbound-ios-exported-managed\0");
    fp_hasher.update(&IOS_AOT_CACHE_VERSION.to_le_bytes());

    for dll in &compiled.dll_paths {
        let Some(fname) = dll.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let key = fname.to_ascii_lowercase();
        if key.is_empty() || !seen_refs.insert(key) {
            continue;
        }
        let dest = assemblies_dir.join(fname);
        if dll != &dest && dll.is_file() {
            copy_file_if_changed(dll, &dest)?;
        }
        expected_assemblies.insert(PathBuf::from(fname));
        ref_paths.push(format!("$(MSBuildThisFileDirectory)Assemblies/{fname}"));
    }
    prune_directory_to_expected(&assemblies_dir, &expected_assemblies, false)?;

    if let Some(facade_dir) = &compiled.facade_dir {
        let facade_dlls = collect_ios_facade_dlls(facade_dir)?;
        if !facade_dlls.is_empty() {
            fs::create_dir_all(&facades_dir)?;
        }
        for dll in facade_dlls {
            let Some(fname) = dll.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if seen_refs.insert(fname.to_ascii_lowercase()) {
                copy_file_if_changed(&dll, &facades_dir.join(fname))?;
                expected_facades.insert(PathBuf::from(fname));
                ref_paths.push(format!("$(MSBuildThisFileDirectory)Facades/{fname}"));
            }
        }
    }
    prune_directory_to_expected(&facades_dir, &expected_facades, true)?;

    let mut descriptor_paths: Vec<String> = Vec::new();
    let game_trim_path = managed_root.join("GameTrimRoots.xml");
    if let Some(roots_xml) = build_game_trim_roots_xml(compiled) {
        write_str_if_changed(&game_trim_path, &roots_xml)?;
        descriptor_paths.push("$(MSBuildThisFileDirectory)GameTrimRoots.xml".to_string());
    } else {
        remove_file_if_exists(&game_trim_path)?;
    }
    let link_trim_path = managed_root.join("LinkXmlTrimRoots.xml");
    if let Some(link_xml) = build_link_trim_roots_xml(compiled) {
        write_str_if_changed(&link_trim_path, &link_xml)?;
        descriptor_paths.push("$(MSBuildThisFileDirectory)LinkXmlTrimRoots.xml".to_string());
    } else {
        remove_file_if_exists(&link_trim_path)?;
    }

    let mut rd_xml_paths: Vec<String> = Vec::new();
    let bf_rd_path = managed_root.join("GameBinaryFormatterRd.xml");
    if let Some(bf_rd_xml) = build_game_binary_formatter_rd_xml(compiled) {
        write_str_if_changed(&bf_rd_path, &bf_rd_xml)?;
        rd_xml_paths.push("$(MSBuildThisFileDirectory)GameBinaryFormatterRd.xml".to_string());
    } else {
        remove_file_if_exists(&bf_rd_path)?;
    }
    let odin_rd_path = managed_root.join("GameOdinSerializerRd.xml");
    if let Some(odin_rd_xml) = build_game_odin_serializer_rd_xml(compiled) {
        write_str_if_changed(&odin_rd_path, &odin_rd_xml)?;
        rd_xml_paths.push("$(MSBuildThisFileDirectory)GameOdinSerializerRd.xml".to_string());
    } else {
        remove_file_if_exists(&odin_rd_path)?;
    }

    let mut compile_paths: Vec<String> = Vec::new();
    let dyn_cs_path = managed_root.join("GameDynamicDeps.g.cs");
    if let Some(dyn_cs) = build_game_dynamic_deps_cs(compiled) {
        write_str_if_changed(&dyn_cs_path, &dyn_cs)?;
        compile_paths.push("$(MSBuildThisFileDirectory)GameDynamicDeps.g.cs".to_string());
    } else {
        remove_file_if_exists(&dyn_cs_path)?;
    }

    let props_path = managed_root.join("ios_game.props");
    if manifest.has_managed_aot {
        let props = render_ios_game_props(
            "<UnboundIosLibsOutputDir Condition=\"'$(UnboundIosLibsOutputDir)' == ''\">$(MSBuildThisFileDirectory)../Libraries</UnboundIosLibsOutputDir>",
            &ref_paths,
            &compiled.root_assembly_names,
            &descriptor_paths,
            &rd_xml_paths,
            &compile_paths,
        );
        write_str_if_changed(&props_path, &props)?;
    } else {
        remove_file_if_exists(&props_path)?;
    }

    let manifest_json = serde_json::to_string_pretty(manifest)?;
    let manifest_path = managed_root.join("export-manifest.json");
    write_str_if_changed(&manifest_path, &manifest_json)?;

    // Compute deterministic fingerprint over manifest + props + descriptors + staged DLLs.
    hash_str(&mut fp_hasher, &manifest_json);
    for p in [
        &props_path,
        &game_trim_path,
        &link_trim_path,
        &bf_rd_path,
        &odin_rd_path,
        &dyn_cs_path,
    ] {
        hash_file_into(&mut fp_hasher, p)?;
    }
    hash_str(&mut fp_hasher, &hash_dir_contents(&assemblies_dir, false)?);
    hash_str(&mut fp_hasher, &hash_dir_contents(&facades_dir, false)?);
    Ok(fp_hasher.finalize().to_hex().to_string())
}

pub(super) fn write_export_build_scripts_and_readme(
    xcode_dir: &Path,
    manifest: &IosExportManifest,
    has_podfile: bool,
) -> Result<()> {
    let scripts_dir = xcode_dir.join("Scripts");
    fs::create_dir_all(&scripts_dir)?;
    let script_path = scripts_dir.join("build_unbound_ios_libs.sh");
    write_executable_if_changed(&script_path, EXPORT_BUILD_LIBS_SCRIPT)?;

    let pod_step = if has_podfile {
        "1. Install CocoaPods dependencies:\n   ```sh\n   pod install\n   ```\n2. Open `Unity-iPhone.xcworkspace` in Xcode (or build via `xcodebuild -workspace Unity-iPhone.xcworkspace -scheme Unity-iPhone ...`).\n"
    } else {
        "1. Open `Unity-iPhone.xcodeproj` in Xcode (or build via `xcodebuild -project Unity-iPhone.xcodeproj -scheme Unity-iPhone ...`).\n"
    };
    let req_libs = manifest.required_libraries.join(", ");
    let readme = format!(
        "# {} — Unbound iOS Xcode Project\n\n\
         Exported on `{}` (target SDK: `{}`, configuration: `{}`, iOS deployment target: `{}`).\n\n\
         ## Building on macOS\n\n\
         {pod_step}\n\
         ### Native iOS Libraries (`Libraries/`)\n\n\
         Xcode's **Prepare Unbound iOS Native Libraries** build phase runs `Scripts/build_unbound_ios_libs.sh` automatically before compiling & linking. It ensures `{req_libs}` exist for the active SDK (`iphoneos` or `iphonesimulator`) and configuration (`Debug` or `Release`) using whichever option is available on your Mac:\n\n\
         1. **Already populated `Libraries/`** — skips immediately if the required `.a` archives are already present.\n\
         2. **Prebuilt SDK directory** — set `UNBOUND_IOS_LIBS_DIR=/path/to/libs` (either `<dir>/<sdk>/` or `<dir>/`).\n\
         3. **Installed `unbound` CLI + iOS PlaybackEngine module** — install the module once (`unbound modules install ios`) and ensure `unbound` is on `PATH` (or set `UNBOUND_BIN=/path/to/unbound`); Xcode invokes:\n\
            ```sh\n\
            unbound build ios --build-exported-libs . --device --release\n\
            ```\n\
         4. **Unbound source checkout (dev fallback)** — set `UNBOUND_REPO_ROOT=/path/to/unbound` to build via `cargo run`.\n",
        manifest.product_name,
        manifest.export_host_os,
        manifest.sdk,
        manifest.configuration,
        manifest.deployment_target,
    );
    write_str_if_changed(&xcode_dir.join("README.md"), &readme)?;
    Ok(())
}

pub(super) const EXPORT_BUILD_LIBS_SCRIPT: &str = r#"#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
XCODE_DIR="${SRCROOT:-$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)}"
LIBS_DIR="$XCODE_DIR/Libraries"
MANIFEST="$XCODE_DIR/UnboundManaged/export-manifest.json"

MANIFEST_SDK=""
MANIFEST_CONFIG=""
if [ -f "$MANIFEST" ]; then
  MANIFEST_SDK=$(sed -n 's/.*"sdk"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$MANIFEST" | head -n 1 || true)
  MANIFEST_CONFIG=$(sed -n 's/.*"configuration"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$MANIFEST" | head -n 1 || true)
fi

SDK="${PLATFORM_NAME:-${MANIFEST_SDK:-iphoneos}}"
CONFIG="${CONFIGURATION:-${MANIFEST_CONFIG:-Release}}"
for arg in "$@"; do
  case "$arg" in
    --simulator|iphonesimulator) SDK="iphonesimulator" ;;
    --device|iphoneos) SDK="iphoneos" ;;
    --debug|Debug) CONFIG="Debug" ;;
    --release|Release) CONFIG="Release" ;;
  esac
done

HAS_MANAGED_AOT="0"
if [ -f "$MANIFEST" ] && grep -q '"hasManagedAot"[[:space:]]*:[[:space:]]*true' "$MANIFEST"; then
  HAS_MANAGED_AOT="1"
fi
HAS_PHYSX="0"
if [ -f "$MANIFEST" ] && grep -q '"hasPhysx"[[:space:]]*:[[:space:]]*true' "$MANIFEST"; then
  HAS_PHYSX="1"
fi

REQUIRED_LIBS="libunbound_ios.a"
if [ "$HAS_MANAGED_AOT" = "1" ]; then
  REQUIRED_LIBS="$REQUIRED_LIBS libunbound_managed.a libunbound_managed_bootstrap.a"
fi
if [ "$HAS_PHYSX" = "1" ]; then
  REQUIRED_LIBS="$REQUIRED_LIBS libunbound_physx.a"
fi

STAMP_FILE="$LIBS_DIR/.unbound_sdk_stamp"
DESIRED_STAMP="${SDK}|${CONFIG}"

all_libs_present() {
  for lib in $REQUIRED_LIBS; do
    if [ ! -f "$LIBS_DIR/$lib" ]; then
      return 1
    fi
  done
  return 0
}

if all_libs_present; then
  if [ ! -f "$STAMP_FILE" ] || [ "$(cat "$STAMP_FILE" 2>/dev/null || true)" = "$DESIRED_STAMP" ]; then
    exit 0
  fi
fi

mkdir -p "$LIBS_DIR"

if [ -n "${UNBOUND_IOS_LIBS_DIR:-}" ]; then
  SRC_LIBS="$UNBOUND_IOS_LIBS_DIR"
  if [ -d "$UNBOUND_IOS_LIBS_DIR/$SDK" ]; then
    SRC_LIBS="$UNBOUND_IOS_LIBS_DIR/$SDK"
  fi
  SRC_LIBS_CANON=$(CDPATH= cd -- "$SRC_LIBS" 2>/dev/null && pwd || printf '%s' "$SRC_LIBS")
  LIBS_DIR_CANON=$(CDPATH= cd -- "$LIBS_DIR" 2>/dev/null && pwd || printf '%s' "$LIBS_DIR")
  COPIED_ALL="1"
  for lib in $REQUIRED_LIBS; do
    if [ -f "$SRC_LIBS/$lib" ]; then
      if [ "$SRC_LIBS_CANON" != "$LIBS_DIR_CANON" ]; then
        cp -f "$SRC_LIBS/$lib" "$LIBS_DIR/$lib"
      fi
    else
      COPIED_ALL="0"
    fi
  done
  if [ "$COPIED_ALL" = "1" ]; then
    printf '%s\n' "$DESIRED_STAMP" > "$STAMP_FILE"
    exit 0
  fi
fi

if [ -n "${HOME:-}" ]; then
  export PATH="${HOME}/.local/bin:${HOME}/.cargo/bin:${HOME}/.dotnet:/opt/homebrew/bin:/usr/local/bin:/usr/local/share/dotnet:${PATH:-/usr/bin:/bin}"
else
  export PATH="/opt/homebrew/bin:/usr/local/bin:/usr/local/share/dotnet:${PATH:-/usr/bin:/bin}"
fi

SDK_FLAG="--device"
if [ "$SDK" = "iphonesimulator" ]; then
  SDK_FLAG="--simulator"
fi
CONFIG_FLAG="--release"
if [ "$CONFIG" = "Debug" ]; then
  CONFIG_FLAG="--debug"
fi

UNBOUND_CMD="${UNBOUND_BIN:-}"
if [ -z "$UNBOUND_CMD" ] && command -v unbound >/dev/null 2>&1; then
  UNBOUND_CMD="$(command -v unbound)"
fi
if [ -n "$UNBOUND_CMD" ] && [ -x "$UNBOUND_CMD" ]; then
  echo "Building Unbound iOS native libraries ($SDK, $CONFIG) via $UNBOUND_CMD..."
  if [ -n "${UNBOUND_PLAYBACK_ENGINE:-}" ]; then
    exec "$UNBOUND_CMD" build ios --build-exported-libs "$XCODE_DIR" "$SDK_FLAG" "$CONFIG_FLAG" --playback-engine "$UNBOUND_PLAYBACK_ENGINE"
  fi
  exec "$UNBOUND_CMD" build ios --build-exported-libs "$XCODE_DIR" "$SDK_FLAG" "$CONFIG_FLAG"
fi

if [ -n "${UNBOUND_REPO_ROOT:-}" ] && [ -f "$UNBOUND_REPO_ROOT/Cargo.toml" ]; then
  echo "Building Unbound iOS native libraries ($SDK, $CONFIG) via UNBOUND_REPO_ROOT=$UNBOUND_REPO_ROOT..."
  cd "$UNBOUND_REPO_ROOT"
  unset SDKROOT IPHONEOS_DEPLOYMENT_TARGET MACOSX_DEPLOYMENT_TARGET PLATFORM_NAME ARCHS VALID_ARCHS CC CXX CFLAGS CXXFLAGS LDFLAGS
  exec cargo run --manifest-path "$UNBOUND_REPO_ROOT/Cargo.toml" --release --locked -p unbound -- \
    build ios --build-exported-libs "$XCODE_DIR" "$SDK_FLAG" "$CONFIG_FLAG"
fi

echo "error: Missing required Unbound iOS static libraries in $LIBS_DIR ($REQUIRED_LIBS)." >&2
echo "note: This Xcode project was exported without macOS-compiled iOS static libraries." >&2
echo "note: On macOS, either:" >&2
echo "note:   1) Install Unbound + the iOS PlaybackEngine module ('unbound modules install ios'), ensure 'unbound' is on PATH (or set UNBOUND_BIN=/path/to/unbound), and rebuild, OR" >&2
echo "note:   2) Run: unbound build ios --build-exported-libs \"$XCODE_DIR\" $SDK_FLAG $CONFIG_FLAG" >&2
echo "note:   3) Place prebuilt static libraries ($REQUIRED_LIBS) into \"$LIBS_DIR\" (or set UNBOUND_IOS_LIBS_DIR)." >&2
exit 1
"#;

pub(super) fn resolve_ios_host_csproj(
    ios_template: Option<&crate::modules::IosPlaybackTemplate>,
) -> Result<(PathBuf, PathBuf)> {
    if let Some(template) = ios_template {
        let host_csproj = template.ios_host_csproj();
        if !host_csproj.is_file() {
            bail!(
                "iOS PlaybackEngine template is missing {}",
                host_csproj.display()
            );
        }
        return Ok((template.managed_dir.clone(), host_csproj));
    }
    let repo_root = find_unbound_repo_root()?;
    let host_csproj = repo_root.join("managed/Unbound.IosHost/Unbound.IosHost.csproj");
    if !host_csproj.is_file() {
        bail!(
            "Unbound.IosHost project not found at {}",
            host_csproj.display()
        );
    }
    Ok((repo_root, host_csproj))
}

pub(super) fn absolutize_host_path(path: &Path) -> Result<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .context("reading current working directory")?
            .join(path)
    };
    Ok(fs::canonicalize(&abs).unwrap_or(abs))
}

/// Ensures every path passed to `dotnet publish` for `Unbound.IosHost` is absolute so setting
/// `cmd.current_dir` to a read-only PlaybackEngine template cache never redirects relative
/// `-o` outputs into the template directory.
pub(super) fn resolve_ios_host_publish_paths(
    props_path: &Path,
    libs_dir: &Path,
) -> Result<(PathBuf, PathBuf, PathBuf, PathBuf)> {
    let abs_props = absolutize_host_path(props_path)?;
    let abs_libs_raw = if libs_dir.is_absolute() {
        libs_dir.to_path_buf()
    } else {
        std::env::current_dir()
            .context("reading current working directory")?
            .join(libs_dir)
    };
    fs::create_dir_all(&abs_libs_raw)?;
    let abs_libs = fs::canonicalize(&abs_libs_raw).unwrap_or(abs_libs_raw);

    // Keep intermediate obj/bin inside a writable build directory next to props_path so
    // precompiled iOS PlaybackEngine template directories remain completely read-only.
    let host_build_dir = abs_props
        .parent()
        .unwrap_or(&abs_libs)
        .join("ios-host-build");
    let obj_dir = host_build_dir.join("obj");
    let bin_dir = host_build_dir.join("bin");
    fs::create_dir_all(&obj_dir)?;
    fs::create_dir_all(&bin_dir)?;
    let abs_obj = fs::canonicalize(&obj_dir).unwrap_or(obj_dir);
    let abs_bin = fs::canonicalize(&bin_dir).unwrap_or(bin_dir);
    Ok((abs_props, abs_libs, abs_obj, abs_bin))
}

pub(super) fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub(super) fn compute_ios_aot_input_hash(
    sdk: IosSdk,
    release: bool,
    abs_props: &Path,
    host_csproj: &Path,
    ios_template: Option<&crate::modules::IosPlaybackTemplate>,
) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-ios-aot-v3\0");
    hasher.update(&IOS_AOT_CACHE_VERSION.to_le_bytes());
    hash_str(&mut hasher, sdk.dotnet_rid());
    hasher.update(&[u8::from(release)]);
    let props_text = fs::read_to_string(abs_props)
        .with_context(|| format!("reading {}", abs_props.display()))?;
    hash_str(&mut hasher, &props_text);

    // Hash every referenced assembly, trimmer descriptor, RD.XML, and generated .cs input
    // listed in `ios_game.props`.
    let props_dir = abs_props.parent().unwrap_or_else(|| Path::new("."));
    let props_dir_prefix = format!("{}/", props_dir.to_string_lossy().trim_end_matches('/'));
    let mut included_paths: Vec<PathBuf> = Vec::new();
    for tag in ["Reference", "TrimmerRootDescriptor", "RdXmlFile", "Compile"] {
        for el in extract_xml_elements(&props_text, tag) {
            let hdr = opening_tag_slice(&el);
            if let Some(inc) = extract_xml_attr(hdr, "Include") {
                let unescaped = xml_unescape(&inc);
                let expanded = unescaped
                    .replace("$(MSBuildThisFileDirectory)", &props_dir_prefix)
                    .replace('\\', "/");
                let p = PathBuf::from(&expanded);
                let resolved = if p.is_absolute() {
                    p
                } else {
                    props_dir.join(p)
                };
                included_paths.push(resolved);
            }
        }
    }
    included_paths.sort();
    included_paths.dedup();
    hasher.update(&(included_paths.len() as u64).to_le_bytes());
    for p in included_paths {
        hash_str(&mut hasher, &p.to_string_lossy());
        hash_file_into(&mut hasher, &p)?;
    }

    hash_file_into(&mut hasher, host_csproj)?;
    if let Some(tpl) = ios_template {
        hash_str(&mut hasher, &tpl.version);
        hash_str(&mut hasher, &hash_dir_contents(&tpl.managed_dir, false)?);
    } else if let Some(host_dir) = host_csproj.parent() {
        const EXCLUDE_BUILD_DIRS: &[&str] = &["bin", "obj"];
        hash_str(
            &mut hasher,
            &crate::ios_incremental::hash_dir_contents_excluding(
                host_dir,
                false,
                EXCLUDE_BUILD_DIRS,
            )?,
        );
        if let Some(managed_root) = host_dir.parent() {
            for rel_dir in [
                "UnityEngine",
                "Unbound.StandaloneHost",
                "Unbound.ReaderFields",
                "Unbound.StubGen",
                "Unbound.ApiTools",
            ] {
                let d = managed_root.join(rel_dir);
                hash_str(&mut hasher, rel_dir);
                hash_str(
                    &mut hasher,
                    &crate::ios_incremental::hash_dir_contents_excluding(
                        &d,
                        false,
                        EXCLUDE_BUILD_DIRS,
                    )?,
                );
            }
            for rel_file in [
                "TrimRoots.xml",
                "BinaryFormatterRd.xml",
                "Directory.Build.props",
            ] {
                let f = managed_root.join(rel_file);
                hash_str(&mut hasher, rel_file);
                hash_file_into(&mut hasher, &f)?;
            }
            if let Some(repo_root) = managed_root.parent() {
                let profiles_dir = repo_root.join("data/profiles");
                hash_str(&mut hasher, "data/profiles");
                hash_str(
                    &mut hasher,
                    &crate::ios_incremental::hash_dir_contents_excluding(
                        &profiles_dir,
                        false,
                        EXCLUDE_BUILD_DIRS,
                    )?,
                );
            }
        }
    }
    Ok(hasher.finalize().to_hex().to_string())
}

pub(super) fn publish_unbound_ios_host_from_props(
    toolchain: &IosToolchain,
    sdk: IosSdk,
    release: bool,
    props_path: &Path,
    libs_dir: &Path,
    ios_template: Option<&crate::modules::IosPlaybackTemplate>,
    clean: bool,
) -> Result<IosManagedAotArtifacts> {
    let dotnet = toolchain
        .dotnet_bin
        .as_ref()
        .context("dotnet SDK 10 is required to build the iOS NativeAOT managed runtime")?;
    let (work_cwd, host_csproj) = resolve_ios_host_csproj(ios_template)?;
    let (abs_props, abs_libs, abs_obj, abs_bin) =
        resolve_ios_host_publish_paths(props_path, libs_dir)?;

    let config = if release { "Release" } else { "Debug" };
    let rid = sdk.dotnet_rid();

    let host_build_root = abs_obj.parent().unwrap_or(&abs_libs);
    let fp_path = host_build_root.join("aot-fingerprint.json");
    let input_hash =
        compute_ios_aot_input_hash(sdk, release, &abs_props, &host_csproj, ios_template)?;
    if !clean
        && let Some(prev_fp) = IosAotFingerprint::load(&fp_path)
        && prev_fp.matches_outputs(&input_hash, &abs_libs)
    {
        let managed_lib = abs_libs.join("libunbound_managed.a");
        let bootstrap_lib = abs_libs.join("libunbound_managed_bootstrap.a");
        println!("Reused up-to-date NativeAOT managed runtime ({rid}, {config})");
        return Ok(IosManagedAotArtifacts {
            managed_lib_bytes: fs::metadata(&managed_lib)?.len(),
            bootstrap_lib_bytes: fs::metadata(&bootstrap_lib)?.len(),
        });
    }
    if clean {
        remove_dir_if_exists(&abs_obj)?;
        remove_dir_if_exists(&abs_bin)?;
        fs::create_dir_all(&abs_obj)?;
        fs::create_dir_all(&abs_bin)?;
    }

    let run_publish = |disable_scanner: bool| -> Result<std::process::Output> {
        let mut cmd = Command::new(dotnet);
        cmd.current_dir(&work_cwd)
            .arg("publish")
            .arg(&host_csproj)
            .args(["-r", rid, "-c", config, "-v", "minimal"])
            .arg(format!("-p:UnboundIosPropsFile={}", abs_props.display()))
            .arg(format!("-p:UnboundIosLibsOutputDir={}", abs_libs.display()));
        if ios_template.is_some() {
            cmd.arg(format!(
                "-p:UnboundIosIntermediateDir={}",
                abs_obj.display()
            ))
            .arg(format!("-p:UnboundIosOutputDir={}", abs_bin.display()));
        }
        clear_xcode_phase_env(&mut cmd);
        if disable_scanner {
            cmd.arg("-p:UnboundIosDisableScanner=true");
        }
        cmd.output()
            .with_context(|| format!("running dotnet publish for {rid}"))
    };

    let mut output = run_publish(false)?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let is_scanner_bug = stdout.contains("ScannerFailedException")
            || stderr.contains("ScannerFailedException")
            || stdout.contains("not computed by the IL scanner")
            || stderr.contains("not computed by the IL scanner");
        if is_scanner_bug {
            println!("NativeAOT IL scanner hit generic-vtable limit; retrying with --noscan...");
            output = run_publish(true)?;
        }
    }

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "dotnet publish Unbound.IosHost ({rid}) failed ({}):\n{}\n{}",
            output.status,
            tail_lines(&stdout, 60),
            tail_lines(&stderr, 60),
        );
    }

    let managed_lib = abs_libs.join("libunbound_managed.a");
    let bootstrap_lib = abs_libs.join("libunbound_managed_bootstrap.a");
    if !managed_lib.is_file() || !bootstrap_lib.is_file() {
        bail!(
            "Unbound.IosHost publish succeeded, but static archives were not found in {}",
            abs_libs.display()
        );
    }

    let reanchored = reanchor_nativeaot_archive_relocs(&managed_lib)?;
    if reanchored > 0 {
        println!(
            "Re-anchored {reanchored} ARM64_RELOC_SUBTRACTOR relocations in {}",
            managed_lib.display()
        );
    }
    let deduped = deduplicate_archive_members(&managed_lib)?;
    if deduped > 0 {
        println!(
            "Deduplicated {deduped} overlapping object member(s) in {}",
            managed_lib.display()
        );
    }

    let fp = IosAotFingerprint {
        format_version: IOS_AOT_CACHE_VERSION,
        input_hash,
        managed_lib_blake3: blake3_file_hex(&managed_lib)?,
        bootstrap_lib_blake3: blake3_file_hex(&bootstrap_lib)?,
    };
    fp.save(&fp_path)?;

    Ok(IosManagedAotArtifacts {
        managed_lib_bytes: fs::metadata(&managed_lib)?.len(),
        bootstrap_lib_bytes: fs::metadata(&bootstrap_lib)?.len(),
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_managed_ios_aot(
    toolchain: &IosToolchain,
    sdk: IosSdk,
    release: bool,
    out_dir: &Path,
    libs_dir: &Path,
    compiled: &IosCompiledManaged,
    ios_template: Option<&crate::modules::IosPlaybackTemplate>,
    clean: bool,
) -> Result<IosManagedAotArtifacts> {
    let aot_work_dir_raw = out_dir.join("ManagedAot");
    fs::create_dir_all(&aot_work_dir_raw)?;
    fs::create_dir_all(libs_dir)?;
    let aot_work_dir = absolutize_host_path(&aot_work_dir_raw)?;
    let abs_libs_dir = absolutize_host_path(libs_dir)?;

    let mut ref_paths: Vec<String> = Vec::new();
    let mut seen_refs: BTreeSet<String> = BTreeSet::new();
    for dll in &compiled.dll_paths {
        let key = dll
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if key.is_empty() || !seen_refs.insert(key) {
            continue;
        }
        let abs_dll = absolutize_host_path(dll)?;
        ref_paths.push(abs_dll.to_string_lossy().into_owned());
    }

    if let Some(facade_dir) = &compiled.facade_dir {
        for dll in collect_ios_facade_dlls(facade_dir)? {
            let Some(fname) = dll.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if seen_refs.insert(fname.to_ascii_lowercase()) {
                let abs_dll = absolutize_host_path(&dll)?;
                ref_paths.push(abs_dll.to_string_lossy().into_owned());
            }
        }
    }

    let mut descriptor_paths: Vec<String> = Vec::new();
    let roots_path = aot_work_dir.join("GameTrimRoots.xml");
    if let Some(roots_xml) = build_game_trim_roots_xml(compiled) {
        write_str_if_changed(&roots_path, &roots_xml)?;
        descriptor_paths.push(roots_path.to_string_lossy().into_owned());
    } else {
        remove_file_if_exists(&roots_path)?;
    }
    let link_roots_path = aot_work_dir.join("LinkXmlTrimRoots.xml");
    if let Some(link_xml) = build_link_trim_roots_xml(compiled) {
        write_str_if_changed(&link_roots_path, &link_xml)?;
        descriptor_paths.push(link_roots_path.to_string_lossy().into_owned());
    } else {
        remove_file_if_exists(&link_roots_path)?;
    }

    let mut rd_xml_paths: Vec<String> = Vec::new();
    let bf_rd_path = aot_work_dir.join("GameBinaryFormatterRd.xml");
    if let Some(bf_rd_xml) = build_game_binary_formatter_rd_xml(compiled) {
        write_str_if_changed(&bf_rd_path, &bf_rd_xml)?;
        rd_xml_paths.push(bf_rd_path.to_string_lossy().into_owned());
    } else {
        remove_file_if_exists(&bf_rd_path)?;
    }
    let odin_rd_path = aot_work_dir.join("GameOdinSerializerRd.xml");
    if let Some(odin_rd_xml) = build_game_odin_serializer_rd_xml(compiled) {
        write_str_if_changed(&odin_rd_path, &odin_rd_xml)?;
        rd_xml_paths.push(odin_rd_path.to_string_lossy().into_owned());
    } else {
        remove_file_if_exists(&odin_rd_path)?;
    }

    let mut compile_paths: Vec<String> = Vec::new();
    let dyn_cs_path = aot_work_dir.join("GameDynamicDeps.g.cs");
    if let Some(dyn_cs) = build_game_dynamic_deps_cs(compiled) {
        write_str_if_changed(&dyn_cs_path, &dyn_cs)?;
        compile_paths.push(dyn_cs_path.to_string_lossy().into_owned());
    } else {
        remove_file_if_exists(&dyn_cs_path)?;
    }

    let libs_prop = format!(
        "<UnboundIosLibsOutputDir>{}</UnboundIosLibsOutputDir>",
        xml_escape(&abs_libs_dir.to_string_lossy())
    );
    let props = render_ios_game_props(
        &libs_prop,
        &ref_paths,
        &compiled.root_assembly_names,
        &descriptor_paths,
        &rd_xml_paths,
        &compile_paths,
    );
    let props_path = aot_work_dir.join("ios_game.props");
    write_str_if_changed(&props_path, &props)?;

    let config = if release { "Release" } else { "Debug" };
    let rid = sdk.dotnet_rid();
    let rooted_type_count: usize = compiled.root_types.values().map(BTreeSet::len).sum();
    println!(
        "Compiling Zero-JIT .NET NativeAOT managed host ({rid}, {config}, {} rooted assembly/ies, {} rooted type(s))...",
        compiled.root_assembly_names.len(),
        rooted_type_count
    );

    publish_unbound_ios_host_from_props(
        toolchain,
        sdk,
        release,
        &props_path,
        &abs_libs_dir,
        ios_template,
        clean,
    )
}
