use super::*;

#[test]
fn edm4u_ios_pods_parses_sources_versions_flags_and_generates_podfile() {
    let xml = r#"
        <dependencies>
          <iosPods>
            <sources>
              <source>https://github.com/CocoaPods/Specs.git</source>
            </sources>
            <iosPod name="Firebase/Analytics" version="10.29.0" minTargetSdk="13.0" bitcodeEnabled="false" />
            <iosPod name="Firebase/Analytics" version="11.2.0" minTargetSdk="15.0" addToAllTargets="true" />
            <iosPod name="AppLovinSDK" version="12.6.0" minTargetSdk="12.0">
              <sources>
                <source>https://github.com/AppLovin/AppLovin-MAX-Specs.git</source>
              </sources>
            </iosPod>
            <iosPod name="AppsFlyerFramework" version="6.15.2" modular_headers="true" />
          </iosPods>
        </dependencies>
        "#;

    let mut res = EdmIosResolution::default();
    parse_edm4u_ios_xml_into(xml, &mut res).unwrap();

    assert_eq!(res.pods.len(), 3);
    let fb = &res.pods["Firebase/Analytics"];
    assert_eq!(fb.version.as_deref(), Some("11.2.0"));
    assert_eq!(fb.min_target_sdk.as_deref(), Some("15.0"));
    assert!(fb.add_to_all_targets);

    let podfile = generate_podfile(&res, "14.0");
    assert!(podfile.contains("platform :ios, '15.0'"));
    assert!(podfile.contains("source 'https://cdn.cocoapods.org/'"));
    assert!(podfile.contains("source 'https://github.com/AppLovin/AppLovin-MAX-Specs.git'"));
    assert!(podfile.contains("pod 'Firebase/Analytics', '11.2.0'"));
    assert!(podfile.contains("pod 'AppLovinSDK', '12.6.0'"));
    assert!(podfile.contains("pod 'AppsFlyerFramework', '6.15.2', :modular_headers => true"));
    assert!(podfile.contains("use_frameworks! :linkage => :static"));
    assert!(podfile.contains("ENABLE_BITCODE"));
}

#[test]
fn info_plist_merges_sdk_overrides_cleanly() {
    let dir = std::env::temp_dir().join(format!("unbound-ios-plist-test-{}", std::process::id()));
    let ios_plugins = dir.join("Assets/Plugins/iOS");
    fs::create_dir_all(&ios_plugins).unwrap();
    fs::write(
        ios_plugins.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>GADApplicationIdentifier</key>
    <string>ca-app-pub-3940256099942544~1458002511</string>
    <key>NSUserTrackingUsageDescription</key>
    <string>Used to deliver relevant ads.</string>
    <key>SKAdNetworkItems</key>
    <array>
        <dict>
            <key>SKAdNetworkIdentifier</key>
            <string>cstr6suwn9.skadnetwork</string>
        </dict>
    </array>
</dict>
</plist>
"#,
    )
    .unwrap();

    let merged = generate_merged_info_plist(
        &dir,
        "SampleGame",
        "com.example.sample",
        "1.2.3",
        "7",
        "15.0",
        &["UIInterfaceOrientationPortrait"],
        true,
        false,
    );
    let _ = fs::remove_dir_all(&dir);

    assert!(
        merged.contains("<key>CFBundleIdentifier</key>\n\t<string>com.example.sample</string>")
    );
    assert!(merged.contains("<key>GADApplicationIdentifier</key>\n\t<string>ca-app-pub-3940256099942544~1458002511</string>"));
    assert!(merged.contains("<key>NSUserTrackingUsageDescription</key>"));
    assert!(merged.contains("cstr6suwn9.skadnetwork"));
}

#[test]
fn scan_ios_plugins_honors_sdk_and_framework_dependencies() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-plugin-scan-test-{}",
        std::process::id()
    ));
    let ios_dir = dir.join("Assets/Plugins/iOS");
    fs::create_dir_all(&ios_dir).unwrap();
    let mm_path = ios_dir.join("SdkBridge.mm");
    fs::write(&mm_path, "// bridge").unwrap();
    fs::write(
        format!("{}.meta", mm_path.display()),
        r#"fileFormatVersion: 2
guid: 11111111111111111111111111111111
PluginImporter:
  platformData:
  - first:
      iPhone: iOS
    second:
      enabled: 1
      settings:
        CompileFlags: -fno-objc-arc
        FrameworkDependencies: StoreKit;AdSupport;AppTrackingTransparency
        SDK: AnySDK
"#,
    )
    .unwrap();

    let dev_only = ios_dir.join("libdeviceonly.a");
    fs::write(&dev_only, b"!<arch>\n").unwrap();
    fs::write(
        format!("{}.meta", dev_only.display()),
        r#"fileFormatVersion: 2
guid: 22222222222222222222222222222222
PluginImporter:
  platformData:
  - first:
      iPhone: iOS
    second:
      enabled: 1
      settings:
        SDK: DeviceSDK
"#,
    )
    .unwrap();

    let sim_plugins = scan_ios_plugins(&dir, IosSdk::Simulator).unwrap();
    let dev_plugins = scan_ios_plugins(&dir, IosSdk::Device).unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(sim_plugins.len(), 1);
    assert_eq!(
        sim_plugins[0].compile_flags.as_deref(),
        Some("-fno-objc-arc")
    );
    assert_eq!(
        sim_plugins[0].framework_dependencies,
        vec!["StoreKit", "AdSupport", "AppTrackingTransparency"]
    );
    assert_eq!(dev_plugins.len(), 2);
}

#[test]
fn scans_upm_packages_for_edm4u_pods_and_native_plugins() {
    let dir = std::env::temp_dir().join(format!("unbound-ios-upm-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let pkg_root = dir.join("Library/PackageCache/com.example.sdk@1.0.0");
    fs::create_dir_all(pkg_root.join("Editor")).unwrap();
    fs::create_dir_all(pkg_root.join("Runtime/Plugins/iOS")).unwrap();
    fs::create_dir_all(pkg_root.join("Tests/iOS")).unwrap();

    fs::write(
            pkg_root.join("Editor/SdkDependencies.xml"),
            r#"<dependencies><iosPods><iosPod name="ExampleSdkPod" version="2.3.0" minTargetSdk="14.0" /></iosPods></dependencies>"#,
        )
        .unwrap();
    fs::write(
        pkg_root.join("Runtime/Plugins/iOS/ExampleBridge.mm"),
        "extern \"C\" void example_bridge(void) {}\n",
    )
    .unwrap();
    fs::write(
        pkg_root.join("Tests/iOS/IgnoredTestBridge.mm"),
        "extern \"C\" void ignored_test(void) {}\n",
    )
    .unwrap();

    let pkg = unbound_project::packages::Package {
        name: "com.example.sdk".into(),
        version: "1.0.0".into(),
        source: unbound_project::packages::PackageSource::Registry,
        root: pkg_root,
        testable: false,
        replaces: None,
        replaced_requested_version: None,
        compat_version: None,
        compat: None,
    };

    let edm = scan_edm4u_ios_pods_with_packages(&dir, std::slice::from_ref(&pkg)).unwrap();
    assert!(edm.pods.contains_key("ExampleSdkPod"));
    assert_eq!(edm.pods["ExampleSdkPod"].version.as_deref(), Some("2.3.0"));
    assert_eq!(edm.effective_deployment_target("13.0"), "14.0");

    let plugins =
        scan_ios_plugins_with_packages(&dir, std::slice::from_ref(&pkg), IosSdk::Device).unwrap();
    assert_eq!(plugins.len(), 1);
    assert_eq!(
        plugins[0].rel_path,
        "Packages/com.example.sdk/Runtime/Plugins/iOS/ExampleBridge.mm"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn runtime_sources_include_unity_plugin_headers_and_pause_abi() {
    let dir = std::env::temp_dir().join(format!("unbound-ios-hdrs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    write_unity_ios_runtime_sources(&dir).unwrap();

    assert!(dir.join("Classes/Prefix.pch").is_file());
    assert!(dir.join("Classes/Preprocessor.h").is_file());
    assert!(dir.join("Classes/UI/Keyboard.mm").is_file());
    assert!(
        dir.join("Classes/PluginBase/AppDelegateListener.h")
            .is_file()
    );
    assert!(dir.join("Classes/PluginBase/LifeCycleListener.h").is_file());
    assert!(
        dir.join("Classes/UnityFramework/UnityFramework.h")
            .is_file()
    );
    let swift_compat =
        fs::read_to_string(dir.join("Classes/UnityFramework/UnityFramework-Swift.h")).unwrap();
    assert!(swift_compat.contains("#ifndef UNBOUND_UNITY_FRAMEWORK_SWIFT_H"));
    assert!(swift_compat.contains("#if __has_include(<UnityFramework-Swift.h>)"));
    assert!(swift_compat.contains("#import <UnityFramework-Swift.h>"));
    assert!(swift_compat.contains("#import <Foundation/Foundation.h>"));

    let header = fs::read_to_string(dir.join("Classes/UnityAppController.h")).unwrap();
    assert!(header.contains("UnityUpdateMuteState(int mute)"));
    let pch = fs::read_to_string(dir.join("Classes/Prefix.pch")).unwrap();
    assert!(pch.contains("UnityUpdateMuteState(int mute)"));
    assert!(header.contains("UnityPause"));
    assert!(header.contains("UnityIsPaused"));
    assert!(header.contains("_didResignActive"));
    assert!(header.contains("UnityGetMetalDevice"));
    assert!(header.contains("GetAppController"));

    assert!(is_test_or_editor_assembly("UnityEngine.TestRunner"));
    assert!(is_test_or_editor_assembly("nunit.framework"));
    assert!(is_test_or_editor_assembly("Example.Editor"));
    assert!(!is_test_or_editor_assembly("Assembly-CSharp"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn generates_app_icon_asset_catalog_and_launch_screen_in_xcode_project() {
    let dir = std::env::temp_dir().join(format!("unbound-ios-icon-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let proj_dir = dir.join("Project");
    let xcode_dir = dir.join("Xcode");
    fs::create_dir_all(proj_dir.join("Assets")).unwrap();
    fs::create_dir_all(&xcode_dir).unwrap();

    generate_ios_app_icon_catalog(&proj_dir, &xcode_dir).unwrap();
    assert!(xcode_dir.join("Images.xcassets/Contents.json").is_file());
    let appicon_json =
        fs::read_to_string(xcode_dir.join("Images.xcassets/AppIcon.appiconset/Contents.json"))
            .unwrap();
    assert!(appicon_json.contains("Icon-1024.png"));
    let png_bytes =
        fs::read(xcode_dir.join("Images.xcassets/AppIcon.appiconset/Icon-1024.png")).unwrap();
    assert_eq!(&png_bytes[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);

    generate_xcode_project(
        &xcode_dir,
        &XcodeProjectSpec {
            product_name: "IconSample",
            bundle_id: "com.example.iconsample",
            version_name: "1.0.0",
            build_number: "1",
            deployment_target: "15.0",
            team_id: None,
            has_google_service_plist: false,
            has_managed_aot: false,
            has_physx: false,
            compile_launch_storyboard: true,
            compile_asset_catalog: true,
            fallback_bundle_icons: &[],
            staged_plugins: &[],
            needs_native_lib_build_phase: false,
        },
    )
    .unwrap();

    let pbx = fs::read_to_string(xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj")).unwrap();
    assert!(pbx.contains("Images.xcassets in Resources"));
    assert!(pbx.contains("LaunchScreen.storyboard in Resources"));
    assert!(pbx.contains("ASSETCATALOG_COMPILER_APPICON_NAME = AppIcon;"));

    let plist = generate_merged_info_plist(
        &proj_dir,
        "IconSample",
        "com.example.iconsample",
        "1.0.0",
        "1",
        "15.0",
        &["UIInterfaceOrientationPortrait"],
        true,
        false,
    );
    assert!(plist.contains("<key>UILaunchStoryboardName</key>"));
    assert!(plist.contains("<string>LaunchScreen</string>"));
    assert!(!plist.contains("<key>CFBundleIcons</key>"));

    // Verify fallback when ibtool/actool cannot compile on the host: Images.xcassets and
    // LaunchScreen.storyboard stay in the project file tree, pre-sized PNGs are bundled, and
    // Info.plist uses UILaunchScreen + CFBundleIcons.
    let fallback_icons = generate_fallback_bundle_app_icons(&xcode_dir).unwrap();
    assert!(!fallback_icons.is_empty());
    generate_xcode_project(
        &xcode_dir,
        &XcodeProjectSpec {
            product_name: "IconSample",
            bundle_id: "com.example.iconsample",
            version_name: "1.0.0",
            build_number: "1",
            deployment_target: "15.0",
            team_id: None,
            has_google_service_plist: false,
            has_managed_aot: false,
            has_physx: false,
            compile_launch_storyboard: false,
            compile_asset_catalog: false,
            fallback_bundle_icons: &fallback_icons,
            staged_plugins: &[],
            needs_native_lib_build_phase: false,
        },
    )
    .unwrap();
    let pbx_fallback =
        fs::read_to_string(xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj")).unwrap();
    assert!(!pbx_fallback.contains("Images.xcassets in Resources"));
    assert!(pbx_fallback.contains("Images.xcassets"));
    assert!(pbx_fallback.contains("AppIcon60x60@2x.png in Resources"));
    assert!(!pbx_fallback.contains("LaunchScreen.storyboard in Resources"));
    assert!(pbx_fallback.contains("LaunchScreen.storyboard"));
    let plist_fallback = generate_merged_info_plist(
        &proj_dir,
        "IconSample",
        "com.example.iconsample",
        "1.0.0",
        "1",
        "15.0",
        &["UIInterfaceOrientationPortrait"],
        false,
        true,
    );
    assert!(plist_fallback.contains("<key>UILaunchScreen</key>"));
    assert!(!plist_fallback.contains("<key>UILaunchStoryboardName</key>"));
    assert!(plist_fallback.contains("<key>CFBundleIcons</key>"));
    assert!(plist_fallback.contains("<string>AppIcon60x60</string>"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ios_orientations_uikit_mapping_plist_and_opaque_icon_resizing() {
    // Unity LandscapeLeft (3) -> UIKit UIInterfaceOrientationLandscapeRight;
    // Unity LandscapeRight (2) -> UIKit UIInterfaceOrientationLandscapeLeft.
    assert_eq!(
        supported_orientations(0, [true; 4]),
        vec!["UIInterfaceOrientationPortrait"]
    );
    assert_eq!(
        supported_orientations(3, [true; 4]),
        vec!["UIInterfaceOrientationLandscapeRight"]
    );
    assert_eq!(
        supported_orientations(2, [true; 4]),
        vec!["UIInterfaceOrientationLandscapeLeft"]
    );
    assert_eq!(
        supported_orientations(4, [false, false, false, true]),
        vec!["UIInterfaceOrientationLandscapeRight"]
    );

    let dir = std::env::temp_dir().join(format!("unbound-ios-ux-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("Assets/Icons")).unwrap();
    fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

    let src_png = dir.join("Assets/Icons/ios_icon.png");
    let mut rgba = image::RgbaImage::from_pixel(512, 512, image::Rgba([20, 200, 120, 128]));
    rgba.put_pixel(0, 0, image::Rgba([255, 0, 0, 0]));
    rgba.save_with_format(&src_png, image::ImageFormat::Png)
        .unwrap();
    let guid = "fedcba9876543210fedcba9876543210";
    fs::write(
        dir.join("Assets/Icons/ios_icon.png.meta"),
        format!("fileFormatVersion: 2\nguid: {guid}\n"),
    )
    .unwrap();
    fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  \
                 productName: MobileUxApp\n  bundleVersion: 3.2.1\n  buildNumber:\n    iPhone: 88\n  \
                 m_BuildTargetPlatformIcons:\n  - m_BuildTarget: iPhone\n    m_Icons:\n    \
                 - m_Textures:\n      - {{fileID: 2800000, guid: {guid}, type: 3}}\n      \
                 m_Width: 1024\n      m_Kind: 4\n"
            ),
        )
        .unwrap();

    let xcode_dir = dir.join("XcodeProject");
    generate_ios_app_icon_catalog(&dir, &xcode_dir).unwrap();
    let icon_1024 = xcode_dir.join("Images.xcassets/AppIcon.appiconset/Icon-1024.png");
    let decoded_1024 = image::open(&icon_1024).unwrap();
    assert_eq!((decoded_1024.width(), decoded_1024.height()), (1024, 1024));
    assert!(
        !decoded_1024.color().has_alpha(),
        "iOS App Store icon must be opaque RGB without alpha"
    );

    let fallback = generate_fallback_bundle_app_icons(&xcode_dir).unwrap();
    assert_eq!(fallback.len(), 5);
    for (name, expected_px) in [
        ("AppIcon60x60@2x.png", 120),
        ("AppIcon60x60@3x.png", 180),
        ("AppIcon76x76~ipad.png", 76),
        ("AppIcon76x76@2x~ipad.png", 152),
        ("AppIcon83.5x83.5@2x~ipad.png", 167),
    ] {
        let p = xcode_dir.join(name);
        let img = image::open(&p).unwrap();
        assert_eq!((img.width(), img.height()), (expected_px, expected_px));
        assert!(!img.color().has_alpha());
    }

    let plist = generate_merged_info_plist(
        &dir,
        "MobileUxApp",
        "com.example.mobileux",
        "3.2.1",
        "88",
        "15.0",
        &["UIInterfaceOrientationLandscapeRight"],
        false,
        true,
    );
    assert!(plist.contains("<key>UIInterfaceOrientation</key>"));
    assert!(plist.contains("<string>UIInterfaceOrientationLandscapeRight</string>"));
    assert!(plist.contains("<key>UISupportedInterfaceOrientations~ipad</key>"));
    assert!(plist.contains("<key>CFBundleDisplayName</key>\n\t<string>MobileUxApp</string>"));
    assert!(plist.contains("<key>CFBundleShortVersionString</key>\n\t<string>3.2.1</string>"));
    assert!(plist.contains("<key>CFBundleVersion</key>\n\t<string>88</string>"));
    assert!(plist.contains("<string>AppIcon83.5x83.5</string>"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ios_sdk_unity_sdk_version_and_plugin_rescan_after_meta_activation() {
    assert_eq!(IosSdk::Simulator.unity_sdk_version(), "SimulatorSDK");
    assert_eq!(IosSdk::Device.unity_sdk_version(), "DeviceSDK");

    let dir =
        std::env::temp_dir().join(format!("unbound-ios-plugin-rescan-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let sim_dir = dir.join("Assets/Audio/Plugins/iOS/iphonesimulator/Profile");
    let dev_dir = dir.join("Assets/Audio/Plugins/iOS/iphoneos/Profile");
    fs::create_dir_all(&sim_dir).unwrap();
    fs::create_dir_all(&dev_dir).unwrap();

    let sim_lib = sim_dir.join("libSoundEngine.a");
    let dev_lib = dev_dir.join("libSoundEngine.a");
    fs::write(&sim_lib, b"!<arch>\n").unwrap();
    fs::write(&dev_lib, b"!<arch>\n").unwrap();

    let meta_for = |guid: &str, ios_enabled: u8| {
        format!(
            concat!(
                "fileFormatVersion: 2\n",
                "guid: {guid}\n",
                "PluginImporter:\n",
                "  externalObjects: {{}}\n",
                "  serializedVersion: 3\n",
                "  defineConstraints: []\n",
                "  isPreloaded: 0\n",
                "  isOverridable: 0\n",
                "  isExplicitlyReferenced: 0\n",
                "  platformData:\n",
                "    Any:\n",
                "      enabled: 0\n",
                "      settings: {{}}\n",
                "    iOS:\n",
                "      enabled: {ios_enabled}\n",
                "      settings:\n",
                "        CPU: AnyCPU\n",
                "  userData: \n",
                "  assetBundleName: \n",
                "  assetBundleVariant: \n",
            ),
            guid = guid,
            ios_enabled = ios_enabled,
        )
    };

    // Before preprocess: only device archive is enabled.
    fs::write(
        format!("{}.meta", sim_lib.display()),
        meta_for("11111111111111111111111111111111", 0),
    )
    .unwrap();
    fs::write(
        format!("{}.meta", dev_lib.display()),
        meta_for("22222222222222222222222222222222", 1),
    )
    .unwrap();

    let (before, _) =
        scan_ios_plugins_with_skipped(&dir, &[], IosSdk::Simulator, false, false, &[]).unwrap();
    assert_eq!(before.len(), 1);
    assert!(
        before[0]
            .rel_path
            .contains("iphoneos/Profile/libSoundEngine.a")
    );

    // After preprocess PluginImporter.SaveAndReimport(): simulator archive enabled, device deactivated.
    fs::write(
        format!("{}.meta", sim_lib.display()),
        meta_for("11111111111111111111111111111111", 1),
    )
    .unwrap();
    fs::write(
        format!("{}.meta", dev_lib.display()),
        meta_for("22222222222222222222222222222222", 0),
    )
    .unwrap();

    let (after, _) =
        scan_ios_plugins_with_skipped(&dir, &[], IosSdk::Simulator, false, false, &[]).unwrap();
    assert_eq!(after.len(), 1);
    assert!(
        after[0]
            .rel_path
            .contains("iphonesimulator/Profile/libSoundEngine.a")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reconcile_postprocess_podfile_merges_unity_framework_into_unity_iphone() {
    let single_target_pbx = "\
/* Begin PBXNativeTarget section */
\t\tAABBCCDD0011223344556677 /* Unity-iPhone */ = {
\t\t\tisa = PBXNativeTarget;
\t\t\tname = \"Unity-iPhone\";
\t\t};
/* End PBXNativeTarget section */
";
    let edm_podfile = "\
source 'https://cdn.cocoapods.org/'
platform :ios, '13.0'

target 'UnityFramework' do
  pod 'AlphaSDK', '1.2.3'
  pod 'BetaSDK/Core', '~> 4.0'
  pod 'BetaSDK/Analytics', '~> 4.0'
  pod 'SharedPod', '2.0'
end
target 'Unity-iPhone' do
  pod 'SharedPod', '2.0'
  pod 'AppOnlyPod', '3.0'
end
use_frameworks! :linkage => :static
";
    let reconciled = reconcile_postprocess_podfile(edm_podfile, single_target_pbx, "12.0", None)
        .expect("should reconcile UnityFramework target");
    assert!(!reconciled.contains("target 'UnityFramework'"));
    assert_eq!(reconciled.matches("target 'Unity-iPhone' do").count(), 1);
    assert_eq!(reconciled.matches("pod 'SharedPod'").count(), 1);
    assert!(reconciled.contains("pod 'AlphaSDK', '1.2.3'"));
    assert!(reconciled.contains("pod 'BetaSDK/Core', '~> 4.0'"));
    assert!(reconciled.contains("pod 'BetaSDK/Analytics', '~> 4.0'"));
    assert!(reconciled.contains("pod 'AppOnlyPod', '3.0'"));
    assert!(reconciled.contains("use_frameworks! :linkage => :static"));
    assert!(reconciled.contains("post_install do |installer|"));
    assert!(reconciled.contains("ENABLE_BITCODE"));
    // Higher platform version from Podfile ('13.0') wins over base '12.0'.
    assert!(reconciled.contains("platform :ios, '13.0'"));
    assert!(reconciled.contains("IPHONEOS_DEPLOYMENT_TARGET'] = '13.0'"));

    // Higher EDM4U deployment_target ('15.0') must raise a downgraded postprocess Podfile
    // `platform :ios, '13.0'` line (both with target merge and without target merge).
    let raised = reconcile_postprocess_podfile(edm_podfile, single_target_pbx, "15.0", None)
        .expect("should raise downgraded platform :ios during target merge");
    assert!(raised.contains("platform :ios, '15.0'"), "{raised}");
    assert!(!raised.contains("platform :ios, '13.0'"), "{raised}");
    assert!(raised.contains("IPHONEOS_DEPLOYMENT_TARGET'] = '15.0'"));

    let single_target_podfile =
        "platform :ios, '13.0'\ntarget 'Unity-iPhone' do\n  pod 'Firebase/Core', '12.6.0'\nend\n";
    let raised_only =
        reconcile_postprocess_podfile(single_target_podfile, single_target_pbx, "15.0", None)
            .expect("should raise downgraded platform :ios without target merge");
    assert!(
        raised_only.contains("platform :ios, '15.0'"),
        "{raised_only}"
    );
    assert!(
        reconcile_postprocess_podfile(single_target_podfile, single_target_pbx, "13.0", None)
            .is_none(),
        "matching platform :ios should require no rewrite"
    );
}

#[test]
fn reconcile_postprocess_podfile_preserves_extensions_custom_post_install_and_nested_targets() {
    let single_target_pbx = "\
\t\tAABBCCDD0011223344556677 = {
\t\t\tisa = PBXNativeTarget;
\t\t\tname = \"Unity-iPhone\";
\t\t};
";
    let custom_podfile = "\
platform :ios, '14.0'
target 'Unity-iPhone' do
  pod 'MainPod'
  target 'UnityFramework' do
    inherit! :search_paths
    pod 'MainPod', '1.5'
    pod 'ExtraPod', '2.0'
  end
end

target 'NotificationServiceExtension' do
  pod 'PushExtPod', '1.0'
end

post_install do |installer|
  # custom hook
end
";
    let reconciled = reconcile_postprocess_podfile(custom_podfile, single_target_pbx, "13.0", None)
        .expect("should unwrap nested UnityFramework");
    assert!(!reconciled.contains("target 'UnityFramework'"));
    assert!(!reconciled.contains("inherit! :search_paths"));
    // Richer declaration with version replaces bare `pod 'MainPod'`.
    assert_eq!(reconciled.matches("pod 'MainPod'").count(), 1);
    assert!(reconciled.contains("pod 'MainPod', '1.5'"));
    assert!(reconciled.contains("pod 'ExtraPod', '2.0'"));
    // Extension target and custom post_install preserved verbatim with no duplicate hook.
    assert!(reconciled.contains("target 'NotificationServiceExtension' do"));
    assert!(reconciled.contains("pod 'PushExtPod', '1.0'"));
    assert_eq!(reconciled.matches("post_install do").count(), 1);
    assert!(reconciled.contains("# custom hook"));
}

#[test]
fn reconcile_postprocess_podfile_skips_when_unity_framework_exists_or_not_referenced() {
    let two_target_pbx = "\
// !$*UTF8*$!
{
\tarchiveVersion = 1;
\tclasses = {
\t};
\tobjectVersion = 54;
\tobjects = {
/* Begin PBXGroup section */
\t\t0000 = {
\t\t\tisa = PBXGroup;
\t\t\tname = UnityFramework;
\t\t};
/* End PBXGroup section */
/* Begin PBXNativeTarget section */
\t\t1111 /* Unity-iPhone */ = {
\t\t\tisa = PBXNativeTarget;
\t\t\tname = \"Unity-iPhone\";
\t\t};
\t\t2222 /* UnityFramework */ = {
\t\t\tisa = PBXNativeTarget;
\t\t\tname = UnityFramework;
\t\t};
/* End PBXNativeTarget section */
\t};
\trootObject = 9999;
}
";
    assert!(pbxproj_has_native_target(two_target_pbx, "Unity-iPhone"));
    assert!(pbxproj_has_native_target(two_target_pbx, "UnityFramework"));
    assert!(!pbxproj_has_native_target(two_target_pbx, "MissingTarget"));

    let podfile_with_fw = "target 'UnityFramework' do\n  pod 'Foo', '1.0'\nend\n";
    assert!(reconcile_postprocess_podfile(podfile_with_fw, two_target_pbx, "13.0", None).is_none());

    let single_target_pbx = "\
// !$*UTF8*$!
{
\tarchiveVersion = 1;
\tclasses = {
\t};
\tobjectVersion = 54;
\tobjects = {
\t\t0000 = {
\t\t\tisa = PBXGroup;
\t\t\tname = UnityFramework;
\t\t};
\t\t1111 /* Unity-iPhone */ = {
\t\t\tisa = PBXNativeTarget;
\t\t\tname = \"Unity-iPhone\";
\t\t};
\t};
\trootObject = 9999;
}
";
    assert!(pbxproj_has_native_target(single_target_pbx, "Unity-iPhone"));
    assert!(!pbxproj_has_native_target(
        single_target_pbx,
        "UnityFramework"
    ));

    let podfile_single = "target 'Unity-iPhone' do\n  pod 'Foo', '1.0'\nend\n";
    assert!(
        reconcile_postprocess_podfile(podfile_single, single_target_pbx, "13.0", None).is_none()
    );

    // `beginning = ...` must not be treated as a Ruby `begin` block opener, and inline
    // one-line target bodies must be preserved when merging into `Unity-iPhone`.
    let podfile_edge = "\
beginning = true
begin_setup = 'ok'
target 'UnityFramework' do pod 'InlinePod', '1.0' end
target 'Unity-iPhone' do
  pod 'AppPod', '2.0'
end
";
    let merged_edge = reconcile_postprocess_podfile(podfile_edge, single_target_pbx, "13.0", None)
        .expect("should merge inline UnityFramework target after begin-prefixed vars");
    assert!(!merged_edge.contains("target 'UnityFramework'"));
    assert!(merged_edge.contains("beginning = true"));
    assert!(merged_edge.contains("pod 'InlinePod', '1.0'"));
    assert!(merged_edge.contains("pod 'AppPod', '2.0'"));

    // Portable local pod override rewrites host path back to staged LocalPods path.
    let mut overrides = BTreeMap::new();
    overrides.insert(
        "LocalPlugin".to_string(),
        "LocalPods/LocalPlugin".to_string(),
    );
    let podfile_with_host_path = "target 'UnityFramework' do\n  pod 'LocalPlugin', :path => '/Users/dev/proj/Assets/LocalPlugin'\nend\ntarget 'Unity-iPhone' do end\n";
    let rewritten = reconcile_postprocess_podfile(
        podfile_with_host_path,
        single_target_pbx,
        "13.0",
        Some(&overrides),
    )
    .expect("should reconcile and rewrite local pod path");
    assert!(rewritten.contains("pod 'LocalPlugin', :path => 'LocalPods/LocalPlugin'"));
    assert!(!rewritten.contains("/Users/dev/proj"));
}

#[test]
fn scan_ios_plugins_honors_explicit_ios_meta_under_editor_dir() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-editor-meta-plugin-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let editor_plugin_dir = dir.join("Assets/Tools/Editor/Native");
    fs::create_dir_all(&editor_plugin_dir).unwrap();

    let included = editor_plugin_dir.join("IncludedBridge.mm");
    let excluded = editor_plugin_dir.join("EditorOnlyHelper.mm");
    fs::write(&included, "void included_bridge(void) {}\n").unwrap();
    fs::write(&excluded, "void editor_only(void) {}\n").unwrap();

    // Explicit .meta enabling iOS platform overrides Editor/ directory exclusion.
    fs::write(
            editor_plugin_dir.join("IncludedBridge.mm.meta"),
            "fileFormatVersion: 2\nPluginImporter:\n  platformData:\n  - first:\n      iPhone: iOS\n    second:\n      enabled: 1\n",
        )
        .unwrap();
    // Control: Editor/ file with no iOS-enabled .meta remains excluded.
    fs::write(
            editor_plugin_dir.join("EditorOnlyHelper.mm.meta"),
            "fileFormatVersion: 2\nPluginImporter:\n  platformData:\n  - first:\n      Editor: Editor\n    second:\n      enabled: 1\n",
        )
        .unwrap();

    let (kept, _) =
        scan_ios_plugins_with_skipped(&dir, &[], IosSdk::Device, true, false, &[]).unwrap();
    assert!(
        kept.iter()
            .any(|p| p.rel_path.ends_with("IncludedBridge.mm"))
    );
    assert!(
        !kept
            .iter()
            .any(|p| p.rel_path.ends_with("EditorOnlyHelper.mm"))
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ios_templates_expose_unity_abi_url_and_pause_hooks() {
    let app_controller_h = include_str!("../../../templates/ios/UnityAppController.h");
    let app_controller_mm = include_str!("../../../templates/ios/UnityAppController.mm");
    let prefix_pch = include_str!("../../../templates/ios/Prefix.pch");

    assert!(app_controller_h.contains("void UnitySetAbsoluteURL(const char* url);"));
    assert!(app_controller_h.contains("extern const char* AppControllerClassName;"));
    assert!(prefix_pch.contains("int UnityIsPaused(void);"));
    assert!(prefix_pch.contains("void UnityPause(int pause);"));
    assert!(prefix_pch.contains("void UnitySetAbsoluteURL(const char* url);"));
    assert!(prefix_pch.contains("extern const char* AppControllerClassName;"));
    assert!(
        app_controller_mm.contains("const char* AppControllerClassName = \"UnityAppController\";")
    );
    assert!(app_controller_mm.contains("void UnitySetAbsoluteURL(const char* url)"));
    assert!(app_controller_mm.contains("sourceApplication:(NSString*)sourceApplication"));
    assert!(app_controller_mm.contains("annotation:(id)annotation"));
    // Both openURL delegate entry points route through the private helper to prevent mutual recursion.
    assert_eq!(
        app_controller_mm
            .matches("[self unboundHandleOpenURL:url options:options]")
            .count(),
        2
    );
}

#[test]
fn detects_transient_pod_network_errors() {
    assert!(is_transient_pod_network_error(
        "curl: (18) transfer closed with 21456281 bytes remaining to read"
    ));
    assert!(is_transient_pod_network_error(
        "curl: (56) Recv failure: Connection reset by peer"
    ));
    assert!(is_transient_pod_network_error(
        "curl: (92) HTTP/2 stream 1 was not closed cleanly"
    ));
    assert!(!is_transient_pod_network_error(
        "[!] Unable to find a specification for `NonexistentPod`"
    ));
}

#[test]
fn filter_excluded_ios_plugins_honors_include_in_build_delegate_exclusions() {
    let mut plugins = vec![
        IosPluginEntry {
            source_path: PathBuf::from("/tmp/Bridge.mm"),
            rel_path: "Packages/com.example.sdk/Runtime/Plugins/iOS/Bridge.mm".into(),
            kind: IosPluginKind::ObjCppSource,
            embed: false,
            compile_flags: None,
            framework_dependencies: Vec::new(),
            retag_arm64_for_sim: false,
        },
        IosPluginEntry {
            source_path: PathBuf::from("/tmp/Analytics.m"),
            rel_path: "Assets/Analytics/Plugins/iOS/Analytics.m".into(),
            kind: IosPluginKind::ObjCSource,
            embed: false,
            compile_flags: None,
            framework_dependencies: Vec::new(),
            retag_arm64_for_sim: false,
        },
    ];
    let excluded = vec!["Packages\\com.example.sdk\\Runtime\\Plugins\\iOS\\Bridge.mm".to_string()];
    let removed = filter_excluded_ios_plugins(&mut plugins, &excluded);
    assert_eq!(removed, 1);
    assert_eq!(plugins.len(), 1);
    assert_eq!(
        plugins[0].rel_path,
        "Assets/Analytics/Plugins/iOS/Analytics.m"
    );
}
