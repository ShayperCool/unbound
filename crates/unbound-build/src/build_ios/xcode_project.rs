use super::plugins::*;
use crate::build_android_gradle::xml_escape;
use crate::ios_incremental::{blake3_file_hex, blake3_hex, write_str_if_changed};
use anyhow::Result;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

pub(super) struct XcodeProjectSpec<'a> {
    pub(super) product_name: &'a str,
    pub(super) bundle_id: &'a str,
    pub(super) version_name: &'a str,
    pub(super) build_number: &'a str,
    pub(super) deployment_target: &'a str,
    pub(super) team_id: Option<&'a str>,
    pub(super) has_google_service_plist: bool,
    pub(super) has_managed_aot: bool,
    pub(super) has_physx: bool,
    pub(super) compile_launch_storyboard: bool,
    pub(super) compile_asset_catalog: bool,
    pub(super) fallback_bundle_icons: &'a [String],
    pub(super) staged_plugins: &'a [StagedPlugin],
    /// When `true` (portable cross-OS Xcode export), wires a Run Script build phase running
    /// `Scripts/build_unbound_ios_libs.sh` before Sources/Frameworks so Xcode builds materialize
    /// `Libraries/libunbound_*.a` automatically on macOS.
    pub(super) needs_native_lib_build_phase: bool,
}

pub(super) fn pbx_id(label: &str) -> String {
    let hash = blake3::hash(label.as_bytes());
    let bytes = hash.as_bytes();
    let mut out = String::with_capacity(24);
    for b in &bytes[..12] {
        out.push_str(&format!("{b:02X}"));
    }
    out
}

pub(super) fn pbx_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'$'));
    if safe {
        s.to_string()
    } else {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

pub(super) struct GeneratedXcodeProject {
    pub(super) raw_pbxproj_blake3: String,
    pub(super) preserved_integrated_pbxproj: bool,
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn generate_xcode_project(xcode_dir: &Path, spec: &XcodeProjectSpec<'_>) -> Result<()> {
    let _ = generate_xcode_project_with_pod_guard(xcode_dir, spec, None)?;
    Ok(())
}

pub(super) fn generate_xcode_project_with_pod_guard(
    xcode_dir: &Path,
    spec: &XcodeProjectSpec<'_>,
    pod_pbxproj_guard: Option<(&str, &str)>,
) -> Result<GeneratedXcodeProject> {
    let proj_dir = xcode_dir.join("Unity-iPhone.xcodeproj");
    let schemes_dir = proj_dir.join("xcshareddata/xcschemes");
    fs::create_dir_all(&schemes_dir)?;

    let project_id = pbx_id("PBXProject:Unity-iPhone");
    let target_id = pbx_id("PBXNativeTarget:Unity-iPhone");
    let main_group_id = pbx_id("PBXGroup:Main");
    let classes_group_id = pbx_id("PBXGroup:Classes");
    let libs_group_id = pbx_id("PBXGroup:Libraries");
    let scripts_group_id = pbx_id("PBXGroup:Scripts");
    let resources_group_id = pbx_id("PBXGroup:Resources");
    let products_group_id = pbx_id("PBXGroup:Products");
    let frameworks_group_id = pbx_id("PBXGroup:Frameworks");

    let prepare_libs_phase_id = pbx_id("PBXShellScriptBuildPhase:PrepareUnboundIosLibs");
    let sources_phase_id = pbx_id("PBXSourcesBuildPhase:Unity-iPhone");
    let frameworks_phase_id = pbx_id("PBXFrameworksBuildPhase:Unity-iPhone");
    let resources_phase_id = pbx_id("PBXResourcesBuildPhase:Unity-iPhone");
    let embed_phase_id = pbx_id("PBXCopyFilesBuildPhase:EmbedFrameworks");
    let prepare_libs_script_ref = pbx_id("PBXFileReference:Scripts/build_unbound_ios_libs.sh");

    let proj_cfg_list_id = pbx_id("XCConfigurationList:Project");
    let target_cfg_list_id = pbx_id("XCConfigurationList:Target");
    let proj_debug_cfg_id = pbx_id("XCBuildConfiguration:Project:Debug");
    let proj_release_cfg_id = pbx_id("XCBuildConfiguration:Project:Release");
    let target_debug_cfg_id = pbx_id("XCBuildConfiguration:Target:Debug");
    let target_release_cfg_id = pbx_id("XCBuildConfiguration:Target:Release");

    let product_ref_id = pbx_id("PBXFileReference:ProductApp");
    let main_mm_ref = pbx_id("PBXFileReference:Classes/main.mm");
    let main_mm_build = pbx_id("PBXBuildFile:Classes/main.mm");
    let app_ctrl_h_ref = pbx_id("PBXFileReference:Classes/UnityAppController.h");
    let app_ctrl_mm_ref = pbx_id("PBXFileReference:Classes/UnityAppController.mm");
    let app_ctrl_mm_build = pbx_id("PBXBuildFile:Classes/UnityAppController.mm");
    let info_plist_ref = pbx_id("PBXFileReference:Info.plist");
    let launch_sb_ref = pbx_id("PBXFileReference:LaunchScreen.storyboard");
    let launch_sb_build = pbx_id("PBXBuildFile:LaunchScreen.storyboard");
    let xcassets_ref = pbx_id("PBXFileReference:Images.xcassets");
    let xcassets_build = pbx_id("PBXBuildFile:Images.xcassets");
    let data_dir_ref = pbx_id("PBXFileReference:Data");
    let data_dir_build = pbx_id("PBXBuildFile:Data");
    let lib_unbound_ref = pbx_id("PBXFileReference:Libraries/libunbound_ios.a");
    let lib_unbound_build = pbx_id("PBXBuildFile:Libraries/libunbound_ios.a");
    let lib_managed_ref = pbx_id("PBXFileReference:Libraries/libunbound_managed.a");
    let lib_managed_build = pbx_id("PBXBuildFile:Libraries/libunbound_managed.a");
    let lib_managed_boot_ref = pbx_id("PBXFileReference:Libraries/libunbound_managed_bootstrap.a");
    let lib_physx_ref = pbx_id("PBXFileReference:Libraries/libunbound_physx.a");
    let lib_physx_build = pbx_id("PBXBuildFile:Libraries/libunbound_physx.a");
    let gs_plist_ref = pbx_id("PBXFileReference:GoogleService-Info.plist");
    let gs_plist_build = pbx_id("PBXBuildFile:GoogleService-Info.plist");

    // Collect Apple system frameworks (baseline + NativeAOT + plugin FrameworkDependencies).
    let mut system_frameworks: BTreeSet<String> = [
        "Foundation",
        "CoreFoundation",
        "UIKit",
        "Metal",
        "QuartzCore",
        "CoreGraphics",
        "CoreMotion",
        "AudioToolbox",
        "AVFoundation",
        "Security",
        "SystemConfiguration",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    if spec.has_managed_aot {
        system_frameworks.insert("Network".to_string());
        system_frameworks.insert("GSS".to_string());
    }

    let mut has_swift = false;
    let mut header_dirs: BTreeSet<String> = [
        "$(SRCROOT)".to_string(),
        "$(SRCROOT)/Classes".to_string(),
        "$(SRCROOT)/Classes/PluginBase".to_string(),
        "$(SRCROOT)/Classes/PluginBase/Unity".to_string(),
        "$(SRCROOT)/Libraries/Plugins".to_string(),
    ]
    .into_iter()
    .collect();
    let mut library_dirs: BTreeSet<String> =
        ["$(SRCROOT)/Libraries".to_string()].into_iter().collect();
    let mut framework_dirs: BTreeSet<String> = BTreeSet::new();

    for p in spec.staged_plugins {
        if p.kind == IosPluginKind::SwiftSource {
            has_swift = true;
        }
        for fw in &p.framework_dependencies {
            system_frameworks.insert(fw.clone());
        }
        if let Some(parent) = Path::new(&p.xcode_rel_path).parent() {
            let parent_str = format!("$(SRCROOT)/{}", parent.to_string_lossy().replace('\\', "/"));
            match p.kind {
                IosPluginKind::Header
                | IosPluginKind::CSource
                | IosPluginKind::CppSource
                | IosPluginKind::ObjCSource
                | IosPluginKind::ObjCppSource => {
                    header_dirs.insert(parent_str);
                }
                IosPluginKind::StaticLib | IosPluginKind::DynamicLib => {
                    library_dirs.insert(parent_str);
                }
                IosPluginKind::Framework | IosPluginKind::XcFramework => {
                    framework_dirs.insert(parent_str);
                }
                _ => {}
            }
        }
    }
    if has_swift {
        // Expose Xcode's generated $(DERIVED_FILE_DIR)/UnityFramework-Swift.h before
        // $(SRCROOT)/Classes so both direct imports and the Classes/UnityFramework forwarding
        // shim resolve the real Swift-generated Objective-C interface header.
        header_dirs.insert("$(DERIVED_FILE_DIR)".to_string());
    }

    let mut build_files_section = String::new();
    let mut file_refs_section = String::new();
    let mut sources_phase_files = vec![main_mm_build.clone(), app_ctrl_mm_build.clone()];
    let mut frameworks_phase_files = vec![lib_unbound_build.clone()];
    let mut resources_phase_files = vec![data_dir_build.clone()];
    if spec.compile_launch_storyboard {
        resources_phase_files.push(launch_sb_build.clone());
    }
    if spec.compile_asset_catalog {
        resources_phase_files.push(xcassets_build.clone());
    }
    let mut embed_phase_files: Vec<String> = Vec::new();
    let mut libs_group_children = vec![lib_unbound_ref.clone()];
    let mut resources_group_children = vec![
        info_plist_ref.clone(),
        launch_sb_ref.clone(),
        xcassets_ref.clone(),
        data_dir_ref.clone(),
    ];
    let mut frameworks_group_children: Vec<String> = Vec::new();

    // Base build files & file references.
    build_files_section.push_str(&format!(
        "\t\t{main_mm_build} /* main.mm in Sources */ = {{isa = PBXBuildFile; fileRef = {main_mm_ref}; }};\n"
    ));
    build_files_section.push_str(&format!(
        "\t\t{app_ctrl_mm_build} /* UnityAppController.mm in Sources */ = {{isa = PBXBuildFile; fileRef = {app_ctrl_mm_ref}; }};\n"
    ));
    build_files_section.push_str(&format!(
        "\t\t{data_dir_build} /* Data in Resources */ = {{isa = PBXBuildFile; fileRef = {data_dir_ref}; }};\n"
    ));
    if spec.compile_launch_storyboard {
        build_files_section.push_str(&format!(
            "\t\t{launch_sb_build} /* LaunchScreen.storyboard in Resources */ = {{isa = PBXBuildFile; fileRef = {launch_sb_ref}; }};\n"
        ));
    }
    if spec.compile_asset_catalog {
        build_files_section.push_str(&format!(
            "\t\t{xcassets_build} /* Images.xcassets in Resources */ = {{isa = PBXBuildFile; fileRef = {xcassets_ref}; }};\n"
        ));
    }
    for icon_name in spec.fallback_bundle_icons {
        let icon_ref = pbx_id(&format!("PBXFileReference:{icon_name}"));
        let icon_build = pbx_id(&format!("PBXBuildFile:{icon_name}"));
        build_files_section.push_str(&format!(
            "\t\t{icon_build} /* {icon_name} in Resources */ = {{isa = PBXBuildFile; fileRef = {icon_ref}; }};\n"
        ));
        file_refs_section.push_str(&format!(
            "\t\t{icon_ref} /* {icon_name} */ = {{isa = PBXFileReference; lastKnownFileType = image.png; path = {}; sourceTree = \"<group>\"; }};\n",
            pbx_quote(icon_name)
        ));
        resources_phase_files.push(icon_build);
        resources_group_children.push(icon_ref);
    }
    build_files_section.push_str(&format!(
        "\t\t{lib_unbound_build} /* libunbound_ios.a in Frameworks */ = {{isa = PBXBuildFile; fileRef = {lib_unbound_ref}; }};\n"
    ));

    file_refs_section.push_str(&format!(
        "\t\t{product_ref_id} /* {}.app */ = {{isa = PBXFileReference; explicitFileType = wrapper.application; includeInIndex = 0; path = {}; sourceTree = BUILT_PRODUCTS_DIR; }};\n",
        spec.product_name,
        pbx_quote(&format!("{}.app", spec.product_name))
    ));
    file_refs_section.push_str(&format!(
        "\t\t{main_mm_ref} /* main.mm */ = {{isa = PBXFileReference; lastKnownFileType = sourcecode.cpp.objcpp; name = main.mm; path = Classes/main.mm; sourceTree = \"<group>\"; }};\n"
    ));
    file_refs_section.push_str(&format!(
        "\t\t{app_ctrl_h_ref} /* UnityAppController.h */ = {{isa = PBXFileReference; lastKnownFileType = sourcecode.c.h; name = UnityAppController.h; path = Classes/UnityAppController.h; sourceTree = \"<group>\"; }};\n"
    ));
    file_refs_section.push_str(&format!(
        "\t\t{app_ctrl_mm_ref} /* UnityAppController.mm */ = {{isa = PBXFileReference; lastKnownFileType = sourcecode.cpp.objcpp; name = UnityAppController.mm; path = Classes/UnityAppController.mm; sourceTree = \"<group>\"; }};\n"
    ));
    file_refs_section.push_str(&format!(
        "\t\t{info_plist_ref} /* Info.plist */ = {{isa = PBXFileReference; lastKnownFileType = text.plist.xml; path = Info.plist; sourceTree = \"<group>\"; }};\n"
    ));
    file_refs_section.push_str(&format!(
        "\t\t{launch_sb_ref} /* LaunchScreen.storyboard */ = {{isa = PBXFileReference; lastKnownFileType = file.storyboard; path = LaunchScreen.storyboard; sourceTree = \"<group>\"; }};\n"
    ));
    file_refs_section.push_str(&format!(
        "\t\t{xcassets_ref} /* Images.xcassets */ = {{isa = PBXFileReference; lastKnownFileType = folder.assetcatalog; path = Images.xcassets; sourceTree = \"<group>\"; }};\n"
    ));
    file_refs_section.push_str(&format!(
        "\t\t{data_dir_ref} /* Data */ = {{isa = PBXFileReference; lastKnownFileType = folder; path = Data; sourceTree = \"<group>\"; }};\n"
    ));
    file_refs_section.push_str(&format!(
        "\t\t{lib_unbound_ref} /* libunbound_ios.a */ = {{isa = PBXFileReference; lastKnownFileType = archive.ar; name = libunbound_ios.a; path = Libraries/libunbound_ios.a; sourceTree = \"<group>\"; }};\n"
    ));

    if spec.has_managed_aot {
        build_files_section.push_str(&format!(
            "\t\t{lib_managed_build} /* libunbound_managed.a in Frameworks */ = {{isa = PBXBuildFile; fileRef = {lib_managed_ref}; }};\n"
        ));
        file_refs_section.push_str(&format!(
            "\t\t{lib_managed_ref} /* libunbound_managed.a */ = {{isa = PBXFileReference; lastKnownFileType = archive.ar; name = libunbound_managed.a; path = Libraries/libunbound_managed.a; sourceTree = \"<group>\"; }};\n"
        ));
        file_refs_section.push_str(&format!(
            "\t\t{lib_managed_boot_ref} /* libunbound_managed_bootstrap.a */ = {{isa = PBXFileReference; lastKnownFileType = archive.ar; name = libunbound_managed_bootstrap.a; path = Libraries/libunbound_managed_bootstrap.a; sourceTree = \"<group>\"; }};\n"
        ));
        frameworks_phase_files.push(lib_managed_build);
        libs_group_children.push(lib_managed_ref);
        libs_group_children.push(lib_managed_boot_ref);
    }

    if spec.has_physx {
        build_files_section.push_str(&format!(
            "\t\t{lib_physx_build} /* libunbound_physx.a in Frameworks */ = {{isa = PBXBuildFile; fileRef = {lib_physx_ref}; }};\n"
        ));
        file_refs_section.push_str(&format!(
            "\t\t{lib_physx_ref} /* libunbound_physx.a */ = {{isa = PBXFileReference; lastKnownFileType = archive.ar; name = libunbound_physx.a; path = Libraries/libunbound_physx.a; sourceTree = \"<group>\"; }};\n"
        ));
        frameworks_phase_files.push(lib_physx_build);
        libs_group_children.push(lib_physx_ref);
    }

    if spec.has_google_service_plist {
        build_files_section.push_str(&format!(
            "\t\t{gs_plist_build} /* GoogleService-Info.plist in Resources */ = {{isa = PBXBuildFile; fileRef = {gs_plist_ref}; }};\n"
        ));
        file_refs_section.push_str(&format!(
            "\t\t{gs_plist_ref} /* GoogleService-Info.plist */ = {{isa = PBXFileReference; lastKnownFileType = text.plist.xml; path = \"GoogleService-Info.plist\"; sourceTree = \"<group>\"; }};\n"
        ));
        resources_phase_files.push(gs_plist_build);
        resources_group_children.push(gs_plist_ref);
    }

    if spec.needs_native_lib_build_phase {
        file_refs_section.push_str(&format!(
            "\t\t{prepare_libs_script_ref} /* build_unbound_ios_libs.sh */ = {{isa = PBXFileReference; lastKnownFileType = text.script.sh; name = build_unbound_ios_libs.sh; path = Scripts/build_unbound_ios_libs.sh; sourceTree = \"<group>\"; }};\n"
        ));
    }

    // Add staged iOS plugins.
    for p in spec.staged_plugins {
        let fref = pbx_id(&format!("PBXFileReference:Plugin:{}", p.xcode_rel_path));
        file_refs_section.push_str(&format!(
            "\t\t{fref} /* {} */ = {{isa = PBXFileReference; lastKnownFileType = {}; name = {}; path = {}; sourceTree = \"<group>\"; }};\n",
            p.name,
            p.kind.pbx_file_type(),
            pbx_quote(&p.name),
            pbx_quote(&p.xcode_rel_path),
        ));
        libs_group_children.push(fref.clone());

        if p.kind.is_compiled_source() {
            let bfile = pbx_id(&format!("PBXBuildFile:Source:{}", p.xcode_rel_path));
            let settings = match &p.compile_flags {
                Some(flags) => format!(" settings = {{COMPILER_FLAGS = {}; }};", pbx_quote(flags)),
                None => String::new(),
            };
            build_files_section.push_str(&format!(
                "\t\t{bfile} /* {} in Sources */ = {{isa = PBXBuildFile; fileRef = {fref};{settings} }};\n",
                p.name
            ));
            sources_phase_files.push(bfile);
        } else if p.kind.is_linked_binary() {
            let bfile = pbx_id(&format!("PBXBuildFile:Framework:{}", p.xcode_rel_path));
            build_files_section.push_str(&format!(
                "\t\t{bfile} /* {} in Frameworks */ = {{isa = PBXBuildFile; fileRef = {fref}; }};\n",
                p.name
            ));
            frameworks_phase_files.push(bfile);

            if p.embed
                && matches!(
                    p.kind,
                    IosPluginKind::Framework
                        | IosPluginKind::XcFramework
                        | IosPluginKind::DynamicLib
                )
            {
                let efile = pbx_id(&format!("PBXBuildFile:Embed:{}", p.xcode_rel_path));
                build_files_section.push_str(&format!(
                    "\t\t{efile} /* {} in Embed Frameworks */ = {{isa = PBXBuildFile; fileRef = {fref}; settings = {{ATTRIBUTES = (CodeSignOnCopy, RemoveHeadersOnCopy, ); }}; }};\n",
                    p.name
                ));
                embed_phase_files.push(efile);
            }
        } else if p.kind == IosPluginKind::Bundle {
            let bfile = pbx_id(&format!("PBXBuildFile:Resource:{}", p.xcode_rel_path));
            build_files_section.push_str(&format!(
                "\t\t{bfile} /* {} in Resources */ = {{isa = PBXBuildFile; fileRef = {fref}; }};\n",
                p.name
            ));
            resources_phase_files.push(bfile);
        }
    }

    // Add system frameworks as SDKROOT file references.
    for fw in &system_frameworks {
        let fref = pbx_id(&format!("PBXFileReference:SysFramework:{fw}"));
        let bfile = pbx_id(&format!("PBXBuildFile:SysFramework:{fw}"));
        file_refs_section.push_str(&format!(
            "\t\t{fref} /* {fw}.framework */ = {{isa = PBXFileReference; lastKnownFileType = wrapper.framework; name = {fw}.framework; path = System/Library/Frameworks/{fw}.framework; sourceTree = SDKROOT; }};\n"
        ));
        build_files_section.push_str(&format!(
            "\t\t{bfile} /* {fw}.framework in Frameworks */ = {{isa = PBXBuildFile; fileRef = {fref}; }};\n"
        ));
        frameworks_group_children.push(fref);
        frameworks_phase_files.push(bfile);
    }

    let format_id_list = |ids: &[String]| -> String {
        ids.iter()
            .map(|id| format!("\t\t\t\t{id},\n"))
            .collect::<String>()
    };

    let format_path_array = |items: &BTreeSet<String>| -> String {
        let mut s = String::from("(\n\t\t\t\t\t\"$(inherited)\",\n");
        for item in items {
            let formatted = if item.chars().any(char::is_whitespace)
                && !(item.starts_with('"') && item.ends_with('"'))
            {
                pbx_quote(&format!("\"{item}\""))
            } else {
                pbx_quote(item)
            };
            s.push_str(&format!("\t\t\t\t\t{formatted},\n"));
        }
        s.push_str("\t\t\t\t)");
        s
    };

    let mut ldflags = vec![
        "$(inherited)".to_string(),
        "-ObjC".to_string(),
        "-lc++".to_string(),
    ];
    if spec.has_managed_aot {
        // Force-load the tiny 6.8 KiB NativeAOT bootstrapper archive so its __mod_init_func
        // constructor registers the runtime initializer while libunbound_managed.a remains
        // fully dead-strippable.
        ldflags.push("-Wl,-force_load,$(SRCROOT)/Libraries/libunbound_managed_bootstrap.a".into());
        ldflags.push("-lz".into());
        ldflags.push("-licucore".into());
        ldflags.push("-ldl".into());
        ldflags.push("-lobjc".into());
        ldflags.push("-lm".into());
    }
    for fw in &system_frameworks {
        ldflags.push("-framework".to_string());
        ldflags.push(fw.clone());
    }
    let ldflags_array = {
        let mut s = String::from("(\n");
        for flag in &ldflags {
            s.push_str(&format!("\t\t\t\t\t{},\n", pbx_quote(flag)));
        }
        s.push_str("\t\t\t\t)");
        s
    };

    let managed_preproc_setting = if spec.has_managed_aot {
        "\t\t\t\tGCC_PREPROCESSOR_DEFINITIONS = (\n\t\t\t\t\t\"$(inherited)\",\n\t\t\t\t\t\"UNBOUND_IOS_HAS_MANAGED=1\",\n\t\t\t\t);\n"
    } else {
        ""
    };

    let team_setting = spec
        .team_id
        .map(|t| format!("\t\t\t\tDEVELOPMENT_TEAM = {};\n", pbx_quote(t)))
        .unwrap_or_default();
    let swift_settings = if has_swift {
        "\t\t\t\tALWAYS_EMBED_SWIFT_STANDARD_LIBRARIES = YES;\n\
         \t\t\t\tDEFINES_MODULE = YES;\n\
         \t\t\t\tSWIFT_OBJC_INTERFACE_HEADER_NAME = \"UnityFramework-Swift.h\";\n\
         \t\t\t\tSWIFT_VERSION = 5.0;\n"
    } else {
        ""
    };
    let header_paths_pbx = format_path_array(&header_dirs);
    let lib_paths_pbx = format_path_array(&library_dirs);
    let fw_paths_pbx = format_path_array(&framework_dirs);
    let target_build_phases = if spec.needs_native_lib_build_phase {
        format!(
            "\t\t\t\t{prepare_libs_phase_id} /* Prepare Unbound iOS Native Libraries */,\n\
             \t\t\t\t{sources_phase_id} /* Sources */,\n\
             \t\t\t\t{frameworks_phase_id} /* Frameworks */,\n\
             \t\t\t\t{resources_phase_id} /* Resources */,\n\
             \t\t\t\t{embed_phase_id} /* Embed Frameworks */,\n"
        )
    } else {
        format!(
            "\t\t\t\t{sources_phase_id} /* Sources */,\n\
             \t\t\t\t{frameworks_phase_id} /* Frameworks */,\n\
             \t\t\t\t{resources_phase_id} /* Resources */,\n\
             \t\t\t\t{embed_phase_id} /* Embed Frameworks */,\n"
        )
    };
    let shell_script_phase_section = if spec.needs_native_lib_build_phase {
        let mut phase_outputs = vec!["$(SRCROOT)/Libraries/libunbound_ios.a"];
        if spec.has_managed_aot {
            phase_outputs.push("$(SRCROOT)/Libraries/libunbound_managed.a");
            phase_outputs.push("$(SRCROOT)/Libraries/libunbound_managed_bootstrap.a");
        }
        if spec.has_physx {
            phase_outputs.push("$(SRCROOT)/Libraries/libunbound_physx.a");
        }
        let output_paths_pbx: String = phase_outputs
            .iter()
            .map(|p| format!("\t\t\t\t\"{p}\",\n"))
            .collect();
        format!(
            "\n/* Begin PBXShellScriptBuildPhase section */\n\
             \t\t{prepare_libs_phase_id} /* Prepare Unbound iOS Native Libraries */ = {{\n\
             \t\t\tisa = PBXShellScriptBuildPhase;\n\
             \t\t\talwaysOutOfDate = 1;\n\
             \t\t\tbuildActionMask = 2147483647;\n\
             \t\t\tfiles = (\n\
             \t\t\t);\n\
             \t\t\tinputFileListPaths = (\n\
             \t\t\t);\n\
             \t\t\tinputPaths = (\n\
             \t\t\t);\n\
             \t\t\tname = \"Prepare Unbound iOS Native Libraries\";\n\
             \t\t\toutputFileListPaths = (\n\
             \t\t\t);\n\
             \t\t\toutputPaths = (\n\
             {output_paths_pbx}\
             \t\t\t);\n\
             \t\t\trunOnlyForDeploymentPostprocessing = 0;\n\
             \t\t\tshellPath = /bin/sh;\n\
             \t\t\tshellScript = \"/bin/sh \\\"${{SRCROOT}}/Scripts/build_unbound_ios_libs.sh\\\"\\n\";\n\
             \t\t}};\n\
             /* End PBXShellScriptBuildPhase section */\n"
        )
    } else {
        String::new()
    };
    let scripts_group_main_entry = if spec.needs_native_lib_build_phase {
        format!("\t\t\t\t{scripts_group_id} /* Scripts */,\n")
    } else {
        String::new()
    };
    let scripts_group_def = if spec.needs_native_lib_build_phase {
        format!(
            "\t\t{scripts_group_id} /* Scripts */ = {{\n\
             \t\t\tisa = PBXGroup;\n\
             \t\t\tchildren = (\n\
             \t\t\t\t{prepare_libs_script_ref} /* build_unbound_ios_libs.sh */,\n\
             \t\t\t);\n\
             \t\t\tname = Scripts;\n\
             \t\t\tsourceTree = \"<group>\";\n\
             \t\t}};\n"
        )
    } else {
        String::new()
    };
    let user_script_sandboxing_setting = if spec.needs_native_lib_build_phase {
        "\t\t\t\tENABLE_USER_SCRIPT_SANDBOXING = NO;\n"
    } else {
        ""
    };

    let pbxproj = format!(
        r#"// !$*UTF8*$!
{{
	archiveVersion = 1;
	classes = {{
	}};
	objectVersion = 56;
	objects = {{

/* Begin PBXBuildFile section */
{build_files_section}/* End PBXBuildFile section */

/* Begin PBXCopyFilesBuildPhase section */
		{embed_phase_id} /* Embed Frameworks */ = {{
			isa = PBXCopyFilesBuildPhase;
			buildActionMask = 2147483647;
			dstPath = "";
			dstSubfolderSpec = 10;
			files = (
{embed_files}			);
			name = "Embed Frameworks";
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXCopyFilesBuildPhase section */

/* Begin PBXFileReference section */
{file_refs_section}/* End PBXFileReference section */

/* Begin PBXFrameworksBuildPhase section */
		{frameworks_phase_id} /* Frameworks */ = {{
			isa = PBXFrameworksBuildPhase;
			buildActionMask = 2147483647;
			files = (
{frameworks_files}			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXFrameworksBuildPhase section */

/* Begin PBXGroup section */
		{main_group_id} = {{
			isa = PBXGroup;
			children = (
				{classes_group_id} /* Classes */,
				{libs_group_id} /* Libraries */,
{scripts_group_main_entry}				{resources_group_id} /* Resources */,
				{frameworks_group_id} /* Frameworks */,
				{products_group_id} /* Products */,
			);
			sourceTree = "<group>";
		}};
		{classes_group_id} /* Classes */ = {{
			isa = PBXGroup;
			children = (
				{main_mm_ref} /* main.mm */,
				{app_ctrl_h_ref} /* UnityAppController.h */,
				{app_ctrl_mm_ref} /* UnityAppController.mm */,
			);
			name = Classes;
			sourceTree = "<group>";
		}};
		{libs_group_id} /* Libraries */ = {{
			isa = PBXGroup;
			children = (
{libs_children}			);
			name = Libraries;
			sourceTree = "<group>";
		}};
{scripts_group_def}		{resources_group_id} /* Resources */ = {{
			isa = PBXGroup;
			children = (
{resources_children}			);
			name = Resources;
			sourceTree = "<group>";
		}};
		{frameworks_group_id} /* Frameworks */ = {{
			isa = PBXGroup;
			children = (
{frameworks_children}			);
			name = Frameworks;
			sourceTree = "<group>";
		}};
		{products_group_id} /* Products */ = {{
			isa = PBXGroup;
			children = (
				{product_ref_id} /* {product_name}.app */,
			);
			name = Products;
			sourceTree = "<group>";
		}};
/* End PBXGroup section */

/* Begin PBXNativeTarget section */
		{target_id} /* Unity-iPhone */ = {{
			isa = PBXNativeTarget;
			buildConfigurationList = {target_cfg_list_id} /* Build configuration list for PBXNativeTarget "Unity-iPhone" */;
			buildPhases = (
{target_build_phases}			);
			buildRules = (
			);
			dependencies = (
			);
			name = "Unity-iPhone";
			productName = {product_name_q};
			productReference = {product_ref_id} /* {product_name}.app */;
			productType = "com.apple.product-type.application";
		}};
/* End PBXNativeTarget section */

/* Begin PBXProject section */
		{project_id} /* Project object */ = {{
			isa = PBXProject;
			attributes = {{
				LastUpgradeCheck = 1600;
				TargetAttributes = {{
					{target_id} = {{
						ProvisioningStyle = Automatic;
					}};
				}};
			}};
			buildConfigurationList = {proj_cfg_list_id} /* Build configuration list for PBXProject "Unity-iPhone" */;
			compatibilityVersion = "Xcode 14.0";
			developmentRegion = en;
			hasScannedForEncodings = 0;
			knownRegions = (
				en,
				Base,
			);
			mainGroup = {main_group_id};
			productRefGroup = {products_group_id} /* Products */;
			projectDirPath = "";
			projectRoot = "";
			targets = (
				{target_id} /* Unity-iPhone */,
			);
		}};
/* End PBXProject section */

/* Begin PBXResourcesBuildPhase section */
		{resources_phase_id} /* Resources */ = {{
			isa = PBXResourcesBuildPhase;
			buildActionMask = 2147483647;
			files = (
{resources_files}			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXResourcesBuildPhase section */
{shell_script_phase_section}
/* Begin PBXSourcesBuildPhase section */
		{sources_phase_id} /* Sources */ = {{
			isa = PBXSourcesBuildPhase;
			buildActionMask = 2147483647;
			files = (
{sources_files}			);
			runOnlyForDeploymentPostprocessing = 0;
		}};
/* End PBXSourcesBuildPhase section */

/* Begin XCBuildConfiguration section */
		{proj_debug_cfg_id} /* Debug */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				ALWAYS_SEARCH_USER_PATHS = NO;
				CLANG_CXX_LANGUAGE_STANDARD = "gnu++17";
				CLANG_ENABLE_MODULES = YES;
				CLANG_ENABLE_OBJC_ARC = YES;
				DEBUG_INFORMATION_FORMAT = dwarf;
				ENABLE_BITCODE = NO;
				ENABLE_STRICT_OBJC_MSGSEND = YES;
{user_script_sandboxing_setting}				GCC_OPTIMIZATION_LEVEL = 0;
				IPHONEOS_DEPLOYMENT_TARGET = {deployment_target};
				SDKROOT = iphoneos;
				SUPPORTED_PLATFORMS = "iphoneos iphonesimulator";
				TARGETED_DEVICE_FAMILY = "1,2";
			}};
			name = Debug;
		}};
		{proj_release_cfg_id} /* Release */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				ALWAYS_SEARCH_USER_PATHS = NO;
				CLANG_CXX_LANGUAGE_STANDARD = "gnu++17";
				CLANG_ENABLE_MODULES = YES;
				CLANG_ENABLE_OBJC_ARC = YES;
				DEAD_CODE_STRIPPING = YES;
				DEBUG_INFORMATION_FORMAT = "dwarf-with-dsym";
				DEPLOYMENT_POSTPROCESSING = YES;
				ENABLE_BITCODE = NO;
				ENABLE_STRICT_OBJC_MSGSEND = YES;
{user_script_sandboxing_setting}				GCC_OPTIMIZATION_LEVEL = z;
				IPHONEOS_DEPLOYMENT_TARGET = {deployment_target};
				SDKROOT = iphoneos;
				SUPPORTED_PLATFORMS = "iphoneos iphonesimulator";
				STRIP_INSTALLED_PRODUCT = YES;
				STRIP_STYLE = "non-global";
				TARGETED_DEVICE_FAMILY = "1,2";
			}};
			name = Release;
		}};
		{target_debug_cfg_id} /* Debug */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				ASSETCATALOG_COMPILER_APPICON_NAME = AppIcon;
				CURRENT_PROJECT_VERSION = {build_number_q};
{team_setting}{managed_preproc_setting}				FRAMEWORK_SEARCH_PATHS = {fw_paths_pbx};
				GCC_PRECOMPILE_PREFIX_HEADER = YES;
				GCC_PREFIX_HEADER = Classes/Prefix.pch;
				HEADER_SEARCH_PATHS = {header_paths_pbx};
				INFOPLIST_FILE = Info.plist;
				LD_RUNPATH_SEARCH_PATHS = (
					"$(inherited)",
					"@executable_path/Frameworks",
				);
				LIBRARY_SEARCH_PATHS = {lib_paths_pbx};
				MARKETING_VERSION = {version_name_q};
				OTHER_LDFLAGS = {ldflags_array};
				PRODUCT_BUNDLE_IDENTIFIER = {bundle_id_q};
				PRODUCT_NAME = {product_name_q};
{swift_settings}			}};
			name = Debug;
		}};
		{target_release_cfg_id} /* Release */ = {{
			isa = XCBuildConfiguration;
			buildSettings = {{
				ASSETCATALOG_COMPILER_APPICON_NAME = AppIcon;
				CURRENT_PROJECT_VERSION = {build_number_q};
				DEAD_CODE_STRIPPING = YES;
{team_setting}{managed_preproc_setting}				FRAMEWORK_SEARCH_PATHS = {fw_paths_pbx};
				GCC_PRECOMPILE_PREFIX_HEADER = YES;
				GCC_PREFIX_HEADER = Classes/Prefix.pch;
				HEADER_SEARCH_PATHS = {header_paths_pbx};
				INFOPLIST_FILE = Info.plist;
				LD_RUNPATH_SEARCH_PATHS = (
					"$(inherited)",
					"@executable_path/Frameworks",
				);
				LIBRARY_SEARCH_PATHS = {lib_paths_pbx};
				MARKETING_VERSION = {version_name_q};
				OTHER_LDFLAGS = {ldflags_array};
				PRODUCT_BUNDLE_IDENTIFIER = {bundle_id_q};
				PRODUCT_NAME = {product_name_q};
{swift_settings}			}};
			name = Release;
		}};
/* End XCBuildConfiguration section */

/* Begin XCConfigurationList section */
		{proj_cfg_list_id} /* Build configuration list for PBXProject "Unity-iPhone" */ = {{
			isa = XCConfigurationList;
			buildConfigurations = (
				{proj_debug_cfg_id} /* Debug */,
				{proj_release_cfg_id} /* Release */,
			);
			defaultConfigurationIsVisible = 0;
			defaultConfigurationName = Release;
		}};
		{target_cfg_list_id} /* Build configuration list for PBXNativeTarget "Unity-iPhone" */ = {{
			isa = XCConfigurationList;
			buildConfigurations = (
				{target_debug_cfg_id} /* Debug */,
				{target_release_cfg_id} /* Release */,
			);
			defaultConfigurationIsVisible = 0;
			defaultConfigurationName = Release;
		}};
/* End XCConfigurationList section */
	}};
	rootObject = {project_id} /* Project object */;
}}
"#,
        embed_files = format_id_list(&embed_phase_files),
        frameworks_files = format_id_list(&frameworks_phase_files),
        libs_children = format_id_list(&libs_group_children),
        resources_children = format_id_list(&resources_group_children),
        frameworks_children = format_id_list(&frameworks_group_children),
        resources_files = format_id_list(&resources_phase_files),
        sources_files = format_id_list(&sources_phase_files),
        product_name = spec.product_name,
        product_name_q = pbx_quote(spec.product_name),
        bundle_id_q = pbx_quote(spec.bundle_id),
        version_name_q = pbx_quote(spec.version_name),
        build_number_q = pbx_quote(spec.build_number),
        deployment_target = pbx_quote(spec.deployment_target),
    );
    let pbxproj_path = proj_dir.join("project.pbxproj");
    let raw_pbxproj_blake3 = blake3_hex(pbxproj.as_bytes());
    let preserved_integrated_pbxproj =
        if let Some((prev_raw_hash, prev_integrated_hash)) = pod_pbxproj_guard {
            raw_pbxproj_blake3 == prev_raw_hash
                && blake3_file_hex(&pbxproj_path).ok().as_deref() == Some(prev_integrated_hash)
        } else {
            false
        };
    if !preserved_integrated_pbxproj {
        write_str_if_changed(&pbxproj_path, &pbxproj)?;
    }

    let xcscheme = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Scheme LastUpgradeVersion = "1600" version = "1.7">
   <BuildAction parallelizeBuildables = "YES" buildImplicitDependencies = "YES">
      <BuildActionEntries>
         <BuildActionEntry buildForTesting = "YES" buildForRunning = "YES" buildForProfiling = "YES" buildForArchiving = "YES" buildForAnalyzing = "YES">
            <BuildableReference BuildableIdentifier = "primary" BlueprintIdentifier = "{target_id}" BuildableName = "{}.app" BlueprintName = "Unity-iPhone" ReferencedContainer = "container:Unity-iPhone.xcodeproj">
            </BuildableReference>
         </BuildActionEntry>
      </BuildActionEntries>
   </BuildAction>
   <LaunchAction buildConfiguration = "Release" selectedDebuggerIdentifier = "Xcode.DebuggerFoundation.Debugger.LLDB" selectedLauncherIdentifier = "Xcode.DebuggerFoundation.Launcher.LLDB" launchStyle = "0" useCustomWorkingDirectory = "NO" ignoresPersistentStateOnLaunch = "NO" debugDocumentVersioning = "YES" allowLocationSimulation = "YES">
      <BuildableProductRunnable runnableDebuggingMode = "0">
         <BuildableReference BuildableIdentifier = "primary" BlueprintIdentifier = "{target_id}" BuildableName = "{}.app" BlueprintName = "Unity-iPhone" ReferencedContainer = "container:Unity-iPhone.xcodeproj">
         </BuildableReference>
      </BuildableProductRunnable>
   </LaunchAction>
   <ArchiveAction buildConfiguration = "Release" revealArchiveInOrganizer = "YES">
   </ArchiveAction>
</Scheme>
"#,
        xml_escape(spec.product_name),
        xml_escape(spec.product_name),
    );
    write_str_if_changed(&schemes_dir.join("Unity-iPhone.xcscheme"), &xcscheme)?;
    Ok(GeneratedXcodeProject {
        raw_pbxproj_blake3,
        preserved_integrated_pbxproj,
    })
}
