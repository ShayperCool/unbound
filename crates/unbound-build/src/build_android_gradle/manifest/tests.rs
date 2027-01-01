use super::*;

fn merge(gradle: bool, plugins: &[&str]) -> String {
    let opts = ManifestMergeOptions {
        package_name: "org.example.app",
        version_name: "1 & 2",
        version_code: 3,
        min_sdk: 24,
        target_sdk: 35,
        screen_orientation: "landscape",
        is_game: false,
        display: AndroidDisplayManifestConfig::default(),
        has_app_icon: true,
        for_gradle_agp8: gradle,
        plugin_manifests: &[],
    };
    let texts = plugins.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    merge_manifest_strings(&opts, &texts).unwrap()
}

#[test]
fn application_attributes_and_namespaces() {
    let plugins = [
        r#"<manifest xmlns:tools="http://schemas.android.com/tools">
    <application android:label="ignored" android:icon="@mipmap/app_icon"
        android:hasCode="false" android:debuggable="true" android:theme="@style/First"
        tools:replace="android:label, android:theme" tools:node="merge" />
</manifest>"#,
        r#"<manifest><application xmlns:android="http://schemas.android.com/apk/res/android"
        android:icon="@drawable/custom" android:theme='@style/Last'
        tools:replace="android:theme, ,android:icon" tools:remove="android:allowBackup">
        <provider android:name=".Provider" android:authorities="${applicationId}.${packageName}" />
    </application></manifest>"#,
        r#"<manifest><application android:icon="@drawable/other" android:theme=" " /></manifest>"#,
    ];
    let direct = merge(false, &plugins);
    let gradle = merge(true, &plugins);
    for xml in [&direct, &gradle] {
        assert_eq!(xml.matches("xmlns:android=").count(), 1);
        assert_eq!(xml.matches("xmlns:tools=").count(), 1);
        assert!(xml.contains(
            r#"android:label="@string/app_name"
        android:icon="@drawable/custom"
        android:hasCode="true"
        android:extractNativeLibs="true"
        android:theme="@style/Last""#
        ));
        assert_eq!(xml.matches("android:theme=").count(), 1);
        assert!(!xml.contains("android:debuggable="));
    }
    assert!(direct.contains(r#"android:versionName="1 &amp; 2""#));
    assert!(direct.contains(r#"android:authorities="org.example.app.org.example.app""#));
    assert!(!direct.contains("tools:replace="));
    assert!(!direct.contains("tools:node="));
    assert!(!direct.contains("tools:remove="));
    assert!(gradle.contains(r#"android:authorities="${applicationId}.${packageName}""#));
    assert!(gradle.contains(
        r#"tools:node="merge"
        tools:remove="android:allowBackup"
        tools:replace="android:label,android:theme,android:icon""#
    ));
    assert!(!gradle.contains("android:versionName="));
    assert!(!gradle.contains("<uses-sdk"));
    let clean = merge(true, &["<!-- tools:replace --> <manifest />"]);
    assert!(!clean.contains("xmlns:tools"));
    // Full UTF-8 output of the original merger, including whitespace and declaration order.
    assert_eq!(
        blake3::hash(direct.as_bytes()).to_hex().as_str(),
        "72f6a364eee52b538f5d25a2ed13edd9b325a14f949abd40011f6364dd9884bf"
    );
    assert_eq!(
        blake3::hash(gradle.as_bytes()).to_hex().as_str(),
        "ca1b26ca4dc2363e8a40372c60ffc092170b648bbd90c3dc9e4ab553a95dde73"
    );
}

#[test]
fn permissions_and_features_by_key() {
    let xml = merge(
        false,
        &[
            "\u{feff}<manifest><!-- <uses-permission android:name='ignored' /> -->
            <uses-permission android:name='a.camera' android:maxSdkVersion='27' />
            <uses-permission-sdk-23 android:name='a.camera' />
            <uses-feature android:name='camera' android:required='true' />
        </manifest>",
            r#"<manifest>
            <uses-permission android:name="android.permission.VIBRATE" android:maxSdkVersion="32" />
            <uses-permission android:name="a.camera" />
            <uses-permission-sdk-23 android:name='a.camera' />
            <uses-feature android:name="camera" android:required="false" />
            <uses-feature android:glEsVersion="0x00030000" android:required="false" />
        </manifest>"#,
        ],
    );
    let declarations: Vec<_> = xml
        .lines()
        .map(str::trim)
        .filter(|s| s.starts_with("<uses-permission") || s.starts_with("<uses-feature"))
        .collect();
    assert_eq!(
        declarations,
        [
            r#"<uses-feature android:glEsVersion="0x00030000" android:required="true" />"#,
            r#"<uses-permission android:name="a.camera" />"#,
            r#"<uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />"#,
            r#"<uses-permission android:name="android.permission.VIBRATE" android:maxSdkVersion="32" />"#,
            "<uses-permission-sdk-23 android:name='a.camera' />",
            r#"<uses-feature android:name="camera" android:required="false" />"#,
        ]
    );
}

#[test]
fn component_metadata_and_duplicates() {
    let xml = merge(
        false,
        &[
            r#"<manifest><application>
    <service android:name=".Sync"><meta-data android:name="same" android:value="service" /></service>
    <meta-data android:name="same" android:value="old" />
    <provider android:name=".Db"><meta-data android:name="same" android:value="provider" /></provider>
    <activity android:name=".View"><meta-data android:name="same" android:value="activity" /></activity>
</application></manifest>"#,
            r#"<manifest><application>
    <meta-data android:name="same" android:value="new" />
    <meta-data android:name="unity.launch-fullscreen" android:value="false" />
    <service android:name=".Sync" android:exported="false" />
</application></manifest>"#,
        ],
    );
    // Named application metadata is replaced. Components keep their own children and
    // repeated declarations in plugin order within each component kind.
    assert!(!xml.contains(r#"android:value="old""#));
    assert_eq!(xml.matches(r#"android:name="same""#).count(), 4);
    assert_eq!(xml.matches("unity.launch-fullscreen").count(), 1);
    let mut lines = xml.lines().map(str::trim);
    for expected in [
        r#"<activity android:name=".View"><meta-data android:name="same" android:value="activity" /></activity>"#,
        r#"<meta-data android:name="same" android:value="new" />"#,
        r#"<meta-data android:name="unity.launch-fullscreen" android:value="false" />"#,
        r#"<provider android:name=".Db"><meta-data android:name="same" android:value="provider" /></provider>"#,
        r#"<service android:name=".Sync"><meta-data android:name="same" android:value="service" /></service>"#,
        r#"<service android:name=".Sync" android:exported="false" />"#,
    ] {
        assert!(
            lines.any(|line| line == expected),
            "missing or out of order: {expected}\n{xml}"
        );
    }
}

#[test]
fn launcher_conflict_and_alias() {
    let activity = r#"<manifest><application><activity android:name=".Start">
        <intent-filter><action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" /></intent-filter>
        <meta-data android:name="android.app.lib_name" android:value="custom" />
    </activity></application></manifest>"#;
    let alias = r#"<manifest><application><activity-alias android:name=".Alias" android:targetActivity=".Target">
        <intent-filter><action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" /></intent-filter>
    </activity-alias></application></manifest>"#;
    let aliased = merge(true, &[activity, alias]);
    assert!(aliased.contains(r#"<activity-alias android:name=".Alias" android:targetActivity=".Target" android:exported="true""#));
    assert!(!aliased.contains(".Start"));
    assert!(!aliased.contains("android:resizeableActivity"));
    assert!(!aliased.contains("android.app.lib_name"));
    let plain = merge(true, &[alias, activity]);
    assert!(!plain.contains(".Alias"));
    assert!(plain.contains(r#"<activity android:name=".Start" android:exported="true""#));
    assert_eq!(plain.matches("android.app.lib_name").count(), 1);
    assert!(plain.contains(r#"android:value="custom""#));
}

#[test]
fn manifest_merger_handles_multiline_providers_deeplinks_and_placeholders() {
    let sdk_manifest = r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="com.example.sdk">
    <uses-permission android:name="android.permission.INTERNET" />
    <queries>
        <intent>
            <action android:name="android.intent.action.VIEW" />
        </intent>
    </queries>
    <application>
        <meta-data android:name="applovin.sdk.key" android:value="TEST_KEY" />
        <provider
            android:name="com.example.MockInitProvider"
            android:authorities="${applicationId}.mockinitprovider"
            android:exported="false">
            <meta-data android:name="init.mode" android:value="auto" />
        </provider>
        <activity android:name="com.example.DeepLinkActivity" android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.VIEW" />
                <category android:name="android.intent.category.DEFAULT" />
                <data android:scheme="myapp" android:host="open" />
            </intent-filter>
        </activity>
        <receiver android:name="com.example.InstallReceiver" android:exported="true" />
        <service android:name="com.example.PushService" android:exported="false" />
    </application>
</manifest>
"#;
    let direct_opts = ManifestMergeOptions {
        package_name: "com.studio.demo",
        version_name: "1.2.3",
        version_code: 42,
        min_sdk: 24,
        target_sdk: 35,
        screen_orientation: "portrait",
        is_game: true,
        display: AndroidDisplayManifestConfig::default(),
        has_app_icon: false,
        for_gradle_agp8: false,
        plugin_manifests: &[],
    };
    let direct = merge_manifest_strings(&direct_opts, &[sdk_manifest.to_string()]).unwrap();
    assert!(direct.contains("android:authorities=\"com.studio.demo.mockinitprovider\""));
    assert!(direct.contains("<queries>"));
    assert!(direct.contains("com.example.DeepLinkActivity"));
    assert!(direct.contains("android:scheme=\"myapp\""));
    assert!(direct.contains("com.example.InstallReceiver"));
    assert!(direct.contains("com.example.PushService"));
    assert!(direct.contains("applovin.sdk.key"));
    assert!(direct.contains("package=\"com.studio.demo\""));

    let gradle_opts = ManifestMergeOptions {
        for_gradle_agp8: true,
        ..direct_opts
    };
    let gradle = merge_manifest_strings(&gradle_opts, &[sdk_manifest.to_string()]).unwrap();
    assert!(gradle.contains("android:authorities=\"${applicationId}.mockinitprovider\""));
    assert!(!gradle.contains("package=\"com.studio.demo\""));
    assert!(!gradle.contains("<uses-sdk"));
}

#[test]
fn strip_manifest_package_attr_removes_only_package() {
    let xml = "<manifest xmlns:android=\"http://schemas.android.com/apk/res/android\"\n    package=\"com.example.lib\">\n    <application />\n</manifest>";
    assert_eq!(
        extract_manifest_package(xml).as_deref(),
        Some("com.example.lib")
    );
    let stripped = strip_manifest_package_attr(xml);
    assert!(!stripped.contains("package="));
    assert!(stripped.contains("xmlns:android="));
}

#[test]
fn manifest_merger_preserves_property_and_adds_exported_on_launcher() {
    let project_manifest = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>
<manifest xmlns:android=\"http://schemas.android.com/apk/res/android\" xmlns:tools=\"http://schemas.android.com/tools\">
  <uses-permission android:name=\"android.permission.INTERNET\" />
  <application>
    <activity android:name=\"com.unity3d.player.UnityPlayerActivity\">
      <intent-filter>
        <action android:name=\"android.intent.action.MAIN\" />
        <category android:name=\"android.intent.category.LAUNCHER\" />
      </intent-filter>
    </activity>
    <property android:name=\"android.adservices.AD_SERVICES_CONFIG\" android:resource=\"@xml/ga_ad_services_config\" tools:replace=\"android:resource\" />
  </application>
</manifest>";
    let opts = ManifestMergeOptions {
        package_name: "com.example.game",
        version_name: "1.0",
        version_code: 1,
        min_sdk: 24,
        target_sdk: 35,
        screen_orientation: "portrait",
        is_game: true,
        display: AndroidDisplayManifestConfig::default(),
        has_app_icon: false,
        for_gradle_agp8: true,
        plugin_manifests: &[],
    };
    let merged = merge_manifest_strings(&opts, &[project_manifest.to_string()]).unwrap();
    assert!(merged.contains("android.permission.INTERNET"));
    assert!(merged.contains("android:exported=\"true\""));
    assert!(merged.contains("android.app.lib_name"));
    assert!(merged.contains("android.adservices.AD_SERVICES_CONFIG"));
    assert!(merged.contains("tools:replace=\"android:resource\""));
}

#[test]
fn launcher_activity_replaces_default_full_sensor_with_player_settings_orientation() {
    let activity = r#"<activity android:name="com.example.CustomActivity" android:screenOrientation="fullSensor"><intent-filter><action android:name="android.intent.action.MAIN" /></intent-filter></activity>"#;
    let display = AndroidDisplayManifestConfig::default();
    let updated = ensure_lib_name_meta(activity, "sensorLandscape", display, 35, false);
    assert!(updated.contains("android:screenOrientation=\"sensorLandscape\""));
    assert!(!updated.contains("android:screenOrientation=\"fullSensor\""));

    // Explicit non-default orientation (e.g. portrait) in a project manifest is preserved.
    let explicit = r#"<activity android:name="com.example.CustomActivity" android:screenOrientation="portrait"></activity>"#;
    let kept = ensure_lib_name_meta(explicit, "sensorLandscape", display, 35, false);
    assert!(kept.contains("android:screenOrientation=\"portrait\""));

    // Single-quoted screenOrientation attributes are handled without duplication.
    let single_default = r#"<activity android:name="com.example.CustomActivity" android:screenOrientation='fullSensor'></activity>"#;
    let single_updated =
        ensure_lib_name_meta(single_default, "sensorLandscape", display, 35, false);
    assert!(single_updated.contains("android:screenOrientation='sensorLandscape'"));
    assert_eq!(
        single_updated.matches("android:screenOrientation=").count(),
        1
    );

    let single_explicit = r#"<activity android:name="com.example.CustomActivity" android:screenOrientation='portrait'></activity>"#;
    let single_kept = ensure_lib_name_meta(single_explicit, "sensorLandscape", display, 35, false);
    assert!(single_kept.contains("android:screenOrientation='portrait'"));
    assert_eq!(single_kept.matches("android:screenOrientation=").count(), 1);
}

#[test]
fn manifest_emits_use_32_bit_display_buffer_metadata_with_control() {
    let mut settings = unbound_project::Settings::default();
    settings.use_32_bit_display_buffer = true;
    let display_32 = AndroidDisplayManifestConfig::from_settings(&settings);
    assert!(display_32.use_32_bit_display_buffer);
    let merged_32 = merge_manifest_strings(
        &ManifestMergeOptions {
            package_name: "com.example.demo",
            version_name: "1.0",
            version_code: 1,
            min_sdk: 26,
            target_sdk: 35,
            screen_orientation: "sensorLandscape",
            is_game: true,
            display: display_32,
            has_app_icon: false,
            for_gradle_agp8: true,
            plugin_manifests: &[],
        },
        &[],
    )
    .unwrap();
    assert!(
        merged_32.contains(
            r#"<meta-data android:name="unity.use-32-bit-display-buffer" android:value="true" />"#
        ),
        "{merged_32}"
    );

    // Control: use32BitDisplayBuffer = 0 emits value="false".
    settings.use_32_bit_display_buffer = false;
    let display_16 = AndroidDisplayManifestConfig::from_settings(&settings);
    assert!(!display_16.use_32_bit_display_buffer);
    let merged_16 = merge_manifest_strings(
        &ManifestMergeOptions {
            package_name: "com.example.demo",
            version_name: "1.0",
            version_code: 1,
            min_sdk: 26,
            target_sdk: 35,
            screen_orientation: "sensorLandscape",
            is_game: true,
            display: display_16,
            has_app_icon: false,
            for_gradle_agp8: true,
            plugin_manifests: &[],
        },
        &[],
    )
    .unwrap();
    assert!(
        merged_16.contains(
            r#"<meta-data android:name="unity.use-32-bit-display-buffer" android:value="false" />"#
        ),
        "{merged_16}"
    );
}

#[test]
fn manifest_emits_resizeable_activity_aspect_ratios_and_safe_area_metadata() {
    // 1) Custom launcher activity without resizeableActivity + NativeAspect (mode 1) +
    //    plugin-declared android.max_aspect="2.1": must emit resizeableActivity="false"
    //    and unity.render-outside-safearea="false" while keeping the plugin's max_aspect.
    let project_manifest = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android">
  <application>
    <activity android:name="com.example.CustomActivity" android:exported="true" android:screenOrientation="fullSensor">
      <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
      </intent-filter>
    </activity>
    <meta-data android:name="android.max_aspect" android:value="2.1" />
  </application>
</manifest>"#;
    let mut settings = unbound_project::Settings::default();
    settings.android_resizeable_activity = false;
    settings.android_supported_aspect_ratio = 1; // NativeAspect
    settings.android_max_aspect_ratio = 2.4;
    settings.android_min_aspect_ratio = 1.0;
    settings.android_render_outside_safe_area = false;
    let display_native = AndroidDisplayManifestConfig::from_settings(&settings);
    assert_eq!(display_native.max_aspect_ratio, None);
    assert_eq!(display_native.min_aspect_ratio, None);

    let merged_native = merge_manifest_strings(
        &ManifestMergeOptions {
            package_name: "com.example.demo",
            version_name: "1.0",
            version_code: 1,
            min_sdk: 26,
            target_sdk: 35,
            screen_orientation: "sensorLandscape",
            is_game: true,
            display: display_native,
            has_app_icon: false,
            for_gradle_agp8: true,
            plugin_manifests: &[],
        },
        &[project_manifest.to_string()],
    )
    .unwrap();
    assert!(
        merged_native.contains(r#"android:resizeableActivity="false""#),
        "{merged_native}"
    );
    assert!(
        !merged_native.contains("android:maxAspectRatio="),
        "NativeAspect mode must not inject android:maxAspectRatio:\n{merged_native}"
    );
    assert!(
        merged_native.contains(r#"android:name="android.max_aspect" android:value="2.1""#),
        "Plugin android.max_aspect metadata must be preserved:\n{merged_native}"
    );
    assert!(
        merged_native.contains(
            r#"<meta-data android:name="unity.render-outside-safearea" android:value="false" />"#
        ),
        "{merged_native}"
    );

    // 2) LegacyWideScreen (mode 0) emits 1.86 cap on default launcher & metadata.
    settings.android_supported_aspect_ratio = 0;
    let display_legacy = AndroidDisplayManifestConfig::from_settings(&settings);
    let merged_legacy = merge_manifest_strings(
        &ManifestMergeOptions {
            package_name: "com.example.demo",
            version_name: "1.0",
            version_code: 1,
            min_sdk: 26,
            target_sdk: 35,
            screen_orientation: "sensorLandscape",
            is_game: true,
            display: display_legacy,
            has_app_icon: false,
            for_gradle_agp8: false,
            plugin_manifests: &[],
        },
        &[],
    )
    .unwrap();
    assert!(
        merged_legacy.contains(r#"android:maxAspectRatio="1.86""#),
        "{merged_legacy}"
    );
    assert!(
        merged_legacy
            .contains(r#"<meta-data android:name="android.max_aspect" android:value="1.86" />"#),
        "{merged_legacy}"
    );

    // 3) Custom (mode 2) emits both maxAspectRatio and minAspectRatio (on API >= 29).
    settings.android_supported_aspect_ratio = 2;
    settings.android_max_aspect_ratio = 2.1;
    settings.android_min_aspect_ratio = 1.33;
    settings.android_render_outside_safe_area = true;
    let display_custom = AndroidDisplayManifestConfig::from_settings(&settings);
    let merged_custom = merge_manifest_strings(
        &ManifestMergeOptions {
            package_name: "com.example.demo",
            version_name: "1.0",
            version_code: 1,
            min_sdk: 26,
            target_sdk: 35,
            screen_orientation: "sensorLandscape",
            is_game: true,
            display: display_custom,
            has_app_icon: false,
            for_gradle_agp8: false,
            plugin_manifests: &[],
        },
        &[],
    )
    .unwrap();
    assert!(
        merged_custom.contains(r#"android:maxAspectRatio="2.1""#),
        "{merged_custom}"
    );
    assert!(
        merged_custom.contains(r#"android:minAspectRatio="1.33""#),
        "{merged_custom}"
    );
    assert!(
        merged_custom.contains(
            r#"<meta-data android:name="unity.render-outside-safearea" android:value="true" />"#
        ),
        "{merged_custom}"
    );

    // 4) Control: explicit plugin overrides on launcher activity / metadata are preserved.
    let override_manifest = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android">
  <application>
    <activity android:name="com.example.OverrideActivity" android:resizeableActivity="true" android:maxAspectRatio="2.3">
      <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
      </intent-filter>
    </activity>
    <meta-data android:name="unity.render-outside-safearea" android:value="false" />
  </application>
</manifest>"#;
    let merged_override = merge_manifest_strings(
        &ManifestMergeOptions {
            package_name: "com.example.demo",
            version_name: "1.0",
            version_code: 1,
            min_sdk: 26,
            target_sdk: 35,
            screen_orientation: "sensorLandscape",
            is_game: true,
            display: display_custom,
            has_app_icon: false,
            for_gradle_agp8: true,
            plugin_manifests: &[],
        },
        &[override_manifest.to_string()],
    )
    .unwrap();
    assert!(
        merged_override.contains(r#"android:resizeableActivity="true""#),
        "{merged_override}"
    );
    assert!(
        !merged_override.contains(r#"android:resizeableActivity="false""#),
        "{merged_override}"
    );
    assert!(
        merged_override.contains(r#"android:maxAspectRatio="2.3""#),
        "{merged_override}"
    );
    assert!(
        merged_override.contains(
            r#"<meta-data android:name="unity.render-outside-safearea" android:value="false" />"#
        ),
        "{merged_override}"
    );

    // 5) Control: target_sdk < 29 omits android:minAspectRatio while keeping maxAspectRatio.
    let merged_api28 = merge_manifest_strings(
        &ManifestMergeOptions {
            package_name: "com.example.demo",
            version_name: "1.0",
            version_code: 1,
            min_sdk: 26,
            target_sdk: 28,
            screen_orientation: "sensorLandscape",
            is_game: true,
            display: display_custom,
            has_app_icon: false,
            for_gradle_agp8: false,
            plugin_manifests: &[],
        },
        &[],
    )
    .unwrap();
    assert!(
        merged_api28.contains(r#"android:maxAspectRatio="2.1""#),
        "{merged_api28}"
    );
    assert!(
        !merged_api28.contains("android:minAspectRatio="),
        "{merged_api28}"
    );

    // 6) Control: XML whitespace around '=' does not produce duplicate attributes, and
    //    <activity-alias> launchers do not receive <activity>-only display attributes.
    let spaced_override = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android">
  <application>
    <activity android:name="com.example.SpacedActivity" android:resizeableActivity = "true" android:maxAspectRatio = "2.2">
      <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
      </intent-filter>
    </activity>
  </application>
</manifest>"#;
    let merged_spaced = merge_manifest_strings(
        &ManifestMergeOptions {
            package_name: "com.example.demo",
            version_name: "1.0",
            version_code: 1,
            min_sdk: 26,
            target_sdk: 35,
            screen_orientation: "sensorLandscape",
            is_game: true,
            display: display_custom,
            has_app_icon: false,
            for_gradle_agp8: true,
            plugin_manifests: &[],
        },
        &[spaced_override.to_string()],
    )
    .unwrap();
    assert_eq!(
        merged_spaced.matches("android:resizeableActivity").count(),
        1,
        "{merged_spaced}"
    );
    assert_eq!(
        merged_spaced.matches("android:maxAspectRatio").count(),
        1,
        "{merged_spaced}"
    );

    let alias_manifest = r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android">
  <application>
    <activity-alias android:name="com.example.LauncherAlias" android:targetActivity="com.example.Main">
      <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
      </intent-filter>
    </activity-alias>
  </application>
</manifest>"#;
    let merged_alias = merge_manifest_strings(
        &ManifestMergeOptions {
            package_name: "com.example.demo",
            version_name: "1.0",
            version_code: 1,
            min_sdk: 26,
            target_sdk: 35,
            screen_orientation: "sensorLandscape",
            is_game: true,
            display: display_custom,
            has_app_icon: false,
            for_gradle_agp8: true,
            plugin_manifests: &[],
        },
        &[alias_manifest.to_string()],
    )
    .unwrap();
    assert!(
        !merged_alias.contains("android:resizeableActivity"),
        "{merged_alias}"
    );
    assert!(
        !merged_alias.contains("android:maxAspectRatio"),
        "{merged_alias}"
    );
    assert!(
        !merged_alias.contains("android:minAspectRatio"),
        "{merged_alias}"
    );
}
