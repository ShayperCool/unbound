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
