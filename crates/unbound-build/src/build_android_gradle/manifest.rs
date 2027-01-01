//! Deterministic Android manifest composition. The caller supplies plugin XML in priority order.

use super::xml::{
    extract_xml_attr, extract_xml_attrs, extract_xml_elements, find_tag_end, inner_xml_text,
    opening_tag_slice, strip_xml_comments, xml_escape,
};
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Android launcher window display and aspect-ratio manifest settings derived from `PlayerSettings`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AndroidDisplayManifestConfig {
    /// `PlayerSettings.Android.resizeableActivity` (`android:resizeableActivity` on launcher `<activity>`).
    pub resizeable_activity: bool,
    /// Explicit max aspect ratio to declare (`android:maxAspectRatio` and `android.max_aspect`):
    /// `Some(1.86)` for LegacyWideScreen (mode 0), `None` for NativeAspect (mode 1),
    /// `Some(android_max_aspect_ratio)` for Custom (mode 2, when finite and > 0).
    pub max_aspect_ratio: Option<f32>,
    /// Explicit min aspect ratio to declare (`android:minAspectRatio` on launcher `<activity>`):
    /// `Some(android_min_aspect_ratio)` for Custom (mode 2, when finite and > 1.0).
    pub min_aspect_ratio: Option<f32>,
    /// `PlayerSettings.Android.renderOutsideSafeArea` (`unity.render-outside-safearea` meta-data).
    pub render_outside_safe_area: bool,
    /// `PlayerSettings.Android.startInFullscreen` (`unity.launch-fullscreen` meta-data, default `true`;
    /// false when `startInFullscreen` is disabled or `androidFullscreenMode == 3` (`Windowed`)).
    pub start_in_fullscreen: bool,
    /// `PlayerSettings.use32BitDisplayBuffer` (`unity.use-32-bit-display-buffer` meta-data, default `true`).
    pub use_32_bit_display_buffer: bool,
}

impl Default for AndroidDisplayManifestConfig {
    fn default() -> Self {
        Self {
            resizeable_activity: true,
            max_aspect_ratio: None,
            min_aspect_ratio: None,
            render_outside_safe_area: true,
            start_in_fullscreen: true,
            use_32_bit_display_buffer: true,
        }
    }
}

impl AndroidDisplayManifestConfig {
    /// Legacy Wide Screen aspect ratio cap (`androidSupportedAspectRatio == 0`).
    pub const LEGACY_MAX_ASPECT_RATIO: f32 = 1.86;

    /// Derives manifest display/aspect-ratio settings from `Settings` loaded via `Settings::read`
    /// (which populates Unity 6000.0 defaults; `Settings::default()` is zero-initialized).
    pub fn from_settings(settings: &unbound_project::Settings) -> Self {
        let (max_aspect_ratio, min_aspect_ratio) = match settings.android_supported_aspect_ratio {
            0 => (Some(Self::LEGACY_MAX_ASPECT_RATIO), None),
            2 => (
                (settings.android_max_aspect_ratio.is_finite()
                    && settings.android_max_aspect_ratio > 0.0)
                    .then_some(settings.android_max_aspect_ratio),
                (settings.android_min_aspect_ratio.is_finite()
                    && settings.android_min_aspect_ratio > 1.0)
                    .then_some(settings.android_min_aspect_ratio),
            ),
            _ => (None, None),
        };
        Self {
            resizeable_activity: settings.android_resizeable_activity,
            max_aspect_ratio,
            min_aspect_ratio,
            render_outside_safe_area: settings.android_render_outside_safe_area,
            start_in_fullscreen: settings.android_start_in_fullscreen
                && settings.android_fullscreen_mode != 3,
            use_32_bit_display_buffer: settings.use_32_bit_display_buffer,
        }
    }
}

fn format_aspect_ratio(ratio: f32) -> String {
    let raw = format!("{ratio:.4}");
    let trimmed = raw.trim_end_matches('0');
    if let Some(whole) = trimmed.strip_suffix('.') {
        format!("{whole}.0")
    } else {
        trimmed.to_string()
    }
}

/// Options for generating the merged `AndroidManifest.xml`.
pub struct ManifestMergeOptions<'a> {
    pub package_name: &'a str,
    pub version_name: &'a str,
    pub version_code: i32,
    pub min_sdk: u32,
    pub target_sdk: u32,
    pub screen_orientation: &'a str,
    pub is_game: bool,
    pub display: AndroidDisplayManifestConfig,
    /// When `true`, emits `android:icon="@mipmap/ic_launcher"` on `<application>` (unless a
    /// plugin manifest already specifies `android:icon`).
    pub has_app_icon: bool,
    /// When `true` (Gradle / AGP 8 mode), omit `package="..."`, `versionCode`, `versionName`,
    /// `<uses-sdk>`, and keep `${applicationId}` placeholders for AGP expansion.
    pub for_gradle_agp8: bool,
    pub plugin_manifests: &'a [PathBuf],
}

/// Merge plugin contents without consulting the filesystem or toolchain.
/// Later named declarations replace earlier ones, while components preserve plugin order.
pub fn merge_manifest_strings(
    opts: &ManifestMergeOptions<'_>,
    plugin_manifest_texts: &[String],
) -> Result<String> {
    let mut permissions: BTreeMap<String, String> = BTreeMap::new();
    permissions.insert(
        "android.permission.VIBRATE".into(),
        "<uses-permission android:name=\"android.permission.VIBRATE\" />".into(),
    );
    permissions.insert(
        "android.permission.ACCESS_NETWORK_STATE".into(),
        "<uses-permission android:name=\"android.permission.ACCESS_NETWORK_STATE\" />".into(),
    );
    let mut features: BTreeMap<String, String> = BTreeMap::new();
    let mut queries_blocks: Vec<String> = Vec::new();
    let mut meta_data: BTreeMap<String, String> = BTreeMap::new();
    let mut properties: BTreeMap<String, String> = BTreeMap::new();
    let mut providers: Vec<String> = Vec::new();
    let mut services: Vec<String> = Vec::new();
    let mut receivers: Vec<String> = Vec::new();
    let mut activities: Vec<String> = Vec::new();
    let mut custom_launcher_activity: Option<String> = None;
    let mut custom_app_icon: Option<String> = None;
    let mut app_extra_attrs: BTreeMap<String, String> = BTreeMap::new();
    let mut app_tools_list_attrs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut uses_tools_ns = false;

    for raw in plugin_manifest_texts {
        let clean = strip_xml_comments(raw.trim_start_matches('\u{feff}'));
        if clean.contains("tools:") {
            uses_tools_ns = true;
        }
        let prepared = if opts.for_gradle_agp8 {
            clean
        } else {
            clean
                .replace("${applicationId}", opts.package_name)
                .replace("${packageName}", opts.package_name)
        };

        for el in extract_xml_elements(&prepared, "uses-permission") {
            let key = extract_xml_attr(opening_tag_slice(&el), "android:name")
                .unwrap_or_else(|| el.clone());
            permissions.insert(key, el);
        }
        for el in extract_xml_elements(&prepared, "uses-permission-sdk-23") {
            let key = extract_xml_attr(opening_tag_slice(&el), "android:name")
                .unwrap_or_else(|| el.clone());
            permissions.insert(format!("sdk23:{key}"), el);
        }
        for el in extract_xml_elements(&prepared, "uses-feature") {
            let hdr = opening_tag_slice(&el);
            let key = extract_xml_attr(hdr, "android:name")
                .or_else(|| extract_xml_attr(hdr, "android:glEsVersion"))
                .unwrap_or_else(|| el.clone());
            features.insert(key, el);
        }
        for el in extract_xml_elements(&prepared, "queries") {
            queries_blocks.push(el);
        }

        // Extract `<application>` children so nested `<meta-data>` inside `<activity>`/`<provider>`/`<service>`
        // stays attached to its parent element rather than being duplicated at `<application>` level.
        for app_block in extract_xml_elements(&prepared, "application") {
            let app_header = opening_tag_slice(&app_block);
            if custom_app_icon.is_none()
                && let Some(icon) = extract_xml_attr(app_header, "android:icon")
                && !icon.trim().is_empty()
                // Unity's template manifests declare `@drawable/app_icon` or `@mipmap/app_icon`
                // expecting the player builder to generate icons from ProjectSettings.asset;
                // let our staged `@mipmap/ic_launcher` supply it cleanly without dangling refs.
                && !matches!(icon.trim(), "@drawable/app_icon" | "@mipmap/app_icon")
            {
                custom_app_icon = Some(icon);
            }
            for (attr_name, attr_val) in extract_xml_attrs(app_header) {
                let val_trimmed = attr_val.trim();
                if val_trimmed.is_empty() || attr_name.starts_with("xmlns:") {
                    continue;
                }
                if matches!(
                    attr_name.as_str(),
                    "android:label"
                        | "android:icon"
                        | "android:hasCode"
                        | "android:extractNativeLibs"
                        | "android:appCategory"
                        | "android:debuggable"
                ) {
                    continue;
                }
                if attr_name == "android:roundIcon"
                    && matches!(
                        val_trimmed,
                        "@drawable/app_icon_round" | "@mipmap/app_icon_round"
                    )
                {
                    continue;
                }
                if attr_name.starts_with("tools:") {
                    if !opts.for_gradle_agp8 {
                        continue;
                    }
                    uses_tools_ns = true;
                    if matches!(
                        attr_name.as_str(),
                        "tools:replace" | "tools:remove" | "tools:ignore"
                    ) {
                        let items = app_tools_list_attrs.entry(attr_name).or_default();
                        for part in val_trimmed
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            if !items.iter().any(|existing| existing == part) {
                                items.push(part.to_string());
                            }
                        }
                    } else {
                        app_extra_attrs.insert(attr_name, val_trimmed.to_string());
                    }
                    continue;
                }
                app_extra_attrs.insert(attr_name, val_trimmed.to_string());
            }
            let app_inner = inner_xml_text(&app_block);
            for child in extract_direct_child_elements(&app_inner) {
                match child.tag.as_str() {
                    "meta-data" => {
                        let key = extract_xml_attr(opening_tag_slice(&child.raw), "android:name")
                            .unwrap_or_else(|| child.raw.clone());
                        meta_data.insert(key, child.raw);
                    }
                    "property" => {
                        let key = extract_xml_attr(opening_tag_slice(&child.raw), "android:name")
                            .unwrap_or_else(|| child.raw.clone());
                        properties.insert(key, child.raw);
                    }
                    "provider" => providers.push(child.raw),
                    "service" => services.push(child.raw),
                    "receiver" => receivers.push(child.raw),
                    "activity" | "activity-alias" => {
                        let is_launcher = child.raw.contains("android.intent.action.MAIN")
                            && child.raw.contains("android.intent.category.LAUNCHER");
                        if is_launcher {
                            custom_launcher_activity = Some(child.raw);
                        } else {
                            activities.push(child.raw);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    let tools_ns = if uses_tools_ns {
        "\n    xmlns:tools=\"http://schemas.android.com/tools\""
    } else {
        ""
    };
    let manifest_attrs = if opts.for_gradle_agp8 {
        String::new()
    } else {
        format!(
            "\n    package=\"{}\"\n    android:versionCode=\"{}\"\n    android:versionName=\"{}\"",
            xml_escape(opts.package_name),
            opts.version_code,
            xml_escape(opts.version_name),
        )
    };
    let uses_sdk_xml = if opts.for_gradle_agp8 {
        String::new()
    } else {
        format!(
            "    <uses-sdk\n        android:minSdkVersion=\"{}\"\n        android:targetSdkVersion=\"{}\" />\n",
            opts.min_sdk, opts.target_sdk
        )
    };

    let mut top_extra = String::new();
    for perm in permissions.values() {
        top_extra.push_str(&indent_xml(perm, "    "));
        top_extra.push('\n');
    }
    for feat in features.values() {
        if !feat.contains("0x00030000") {
            top_extra.push_str(&indent_xml(feat, "    "));
            top_extra.push('\n');
        }
    }
    for q in &queries_blocks {
        top_extra.push_str(&indent_xml(q, "    "));
        top_extra.push('\n');
    }

    meta_data
        .entry("unity.render-outside-safearea".to_string())
        .or_insert_with(|| {
            format!(
                "<meta-data android:name=\"unity.render-outside-safearea\" android:value=\"{}\" />",
                if opts.display.render_outside_safe_area {
                    "true"
                } else {
                    "false"
                }
            )
        });
    meta_data
        .entry("unity.launch-fullscreen".to_string())
        .or_insert_with(|| {
            format!(
                "<meta-data android:name=\"unity.launch-fullscreen\" android:value=\"{}\" />",
                if opts.display.start_in_fullscreen {
                    "true"
                } else {
                    "false"
                }
            )
        });
    meta_data
        .entry("unity.use-32-bit-display-buffer".to_string())
        .or_insert_with(|| {
            format!(
                "<meta-data android:name=\"unity.use-32-bit-display-buffer\" android:value=\"{}\" />",
                if opts.display.use_32_bit_display_buffer {
                    "true"
                } else {
                    "false"
                }
            )
        });
    if let Some(max_ratio) = opts.display.max_aspect_ratio {
        let ratio_str = format_aspect_ratio(max_ratio);
        meta_data
            .entry("android.max_aspect".to_string())
            .or_insert_with(|| {
                format!(
                    "<meta-data android:name=\"android.max_aspect\" android:value=\"{ratio_str}\" />"
                )
            });
    }

    let app_has_theme = app_extra_attrs.contains_key("android:theme");
    let launcher_activity = custom_launcher_activity
        .map(|raw| {
            ensure_lib_name_meta(
                &raw,
                opts.screen_orientation,
                opts.display,
                opts.target_sdk,
                app_has_theme,
            )
        })
        .unwrap_or_else(|| {
            let mut aspect_attrs = String::new();
            if let Some(max_ratio) = opts.display.max_aspect_ratio {
                aspect_attrs.push_str(&format!(
                    "\n    android:maxAspectRatio=\"{}\"",
                    format_aspect_ratio(max_ratio)
                ));
            }
            if opts.target_sdk >= 29
                && let Some(min_ratio) = opts.display.min_aspect_ratio
            {
                aspect_attrs.push_str(&format!(
                    "\n    android:minAspectRatio=\"{}\"",
                    format_aspect_ratio(min_ratio)
                ));
            }
            let theme_attr = if app_has_theme {
                ""
            } else {
                "\n    android:theme=\"@style/UnityThemeSelector\""
            };
            format!(
                r#"<activity
    android:name="com.unity3d.player.UnityPlayerActivity"{theme_attr}
    android:exported="true"
    android:launchMode="singleTask"
    android:screenOrientation="{orientation}"
    android:resizeableActivity="{resizeable}"{aspect_attrs}
    android:configChanges="mcc|mnc|locale|touchscreen|keyboard|keyboardHidden|navigation|orientation|screenLayout|uiMode|screenSize|smallestScreenSize|fontScale|layoutDirection|density">
    <meta-data android:name="android.app.lib_name" android:value="unbound" />
    <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
    </intent-filter>
</activity>"#,
                theme_attr = theme_attr,
                orientation = opts.screen_orientation,
                resizeable = if opts.display.resizeable_activity {
                    "true"
                } else {
                    "false"
                },
                aspect_attrs = aspect_attrs,
            )
        });

    let mut app_children = String::new();
    app_children.push_str(&indent_xml(&launcher_activity, "        "));
    app_children.push('\n');
    for act in &activities {
        app_children.push_str(&indent_xml(act, "        "));
        app_children.push('\n');
    }
    for md in meta_data.values() {
        app_children.push_str(&indent_xml(md, "        "));
        app_children.push('\n');
    }
    for prop in properties.values() {
        app_children.push_str(&indent_xml(prop, "        "));
        app_children.push('\n');
    }
    for prov in &providers {
        app_children.push_str(&indent_xml(prov, "        "));
        app_children.push('\n');
    }
    for svc in &services {
        app_children.push_str(&indent_xml(svc, "        "));
        app_children.push('\n');
    }
    for rcv in &receivers {
        app_children.push_str(&indent_xml(rcv, "        "));
        app_children.push('\n');
    }

    let app_category = if opts.is_game {
        " android:appCategory=\"game\""
    } else {
        ""
    };
    let app_icon = if let Some(ref icon) = custom_app_icon {
        format!("\n        android:icon=\"{}\"", xml_escape(icon))
    } else if opts.has_app_icon {
        "\n        android:icon=\"@mipmap/ic_launcher\"".to_string()
    } else {
        String::new()
    };
    let mut app_extra_attr_xml = String::new();
    for (k, v) in &app_extra_attrs {
        app_extra_attr_xml.push_str(&format!("\n        {k}=\"{}\"", xml_escape(v)));
    }
    for (k, items) in &app_tools_list_attrs {
        if !items.is_empty() {
            app_extra_attr_xml.push_str(&format!(
                "\n        {k}=\"{}\"",
                xml_escape(&items.join(","))
            ));
        }
    }

    Ok(format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"{tools_ns}{manifest_attrs}>

{uses_sdk_xml}    <uses-feature android:glEsVersion="0x00030000" android:required="true" />
{top_extra}
    <application
        android:label="@string/app_name"{app_icon}
        android:hasCode="true"
        android:extractNativeLibs="true"{app_category}{app_extra_attr_xml}>
{app_children}    </application>
</manifest>
"#
    ))
}

fn ensure_lib_name_meta(
    activity_xml: &str,
    screen_orientation: &str,
    display: AndroidDisplayManifestConfig,
    target_sdk: u32,
    app_has_theme: bool,
) -> String {
    let mut out = activity_xml.to_string();
    // Android 12+ (`targetSdk >= 31`) requires explicit `android:exported="true"` on activities
    // with intent-filters (such as the launcher activity), and we apply PlayerSettings screen
    // orientation, resizeableActivity, and aspect-ratio bounds when the project manifest's
    // launcher activity does not override them.
    if let Some(tag_end) = out.find('>') {
        let header = out[..tag_end].to_string();
        let is_activity_alias = header.trim_start().starts_with("<activity-alias");
        let mut extra_attrs = String::new();
        if extract_xml_attr(&header, "android:exported").is_none() {
            extra_attrs.push_str(" android:exported=\"true\"");
        }
        if !is_activity_alias {
            if !app_has_theme && extract_xml_attr(&header, "android:theme").is_none() {
                extra_attrs.push_str(" android:theme=\"@style/UnityThemeSelector\"");
            }
            if extract_xml_attr(&header, "android:resizeableActivity").is_none() {
                extra_attrs.push_str(if display.resizeable_activity {
                    " android:resizeableActivity=\"true\""
                } else {
                    " android:resizeableActivity=\"false\""
                });
            }
            if let Some(max_ratio) = display.max_aspect_ratio
                && extract_xml_attr(&header, "android:maxAspectRatio").is_none()
            {
                extra_attrs.push_str(&format!(
                    " android:maxAspectRatio=\"{}\"",
                    format_aspect_ratio(max_ratio)
                ));
            }
            if target_sdk >= 29
                && let Some(min_ratio) = display.min_aspect_ratio
                && extract_xml_attr(&header, "android:minAspectRatio").is_none()
            {
                extra_attrs.push_str(&format!(
                    " android:minAspectRatio=\"{}\"",
                    format_aspect_ratio(min_ratio)
                ));
            }
        }
        if !screen_orientation.is_empty() {
            let attr_match = header
                .find("android:screenOrientation=\"")
                .map(|pos| (pos + "android:screenOrientation=\"".len(), '"'))
                .or_else(|| {
                    header
                        .find("android:screenOrientation='")
                        .map(|pos| (pos + "android:screenOrientation='".len(), '\''))
                });
            if let Some((val_start, quote)) = attr_match {
                if let Some(rel_end) = header[val_start..].find(quote) {
                    let existing = &header[val_start..val_start + rel_end];
                    // Unity's Android manifest merge replaces default `fullSensor` / `unspecified`
                    // on the launcher activity with the PlayerSettings orientation (e.g.
                    // `sensorLandscape` when only landscape autorotation is enabled).
                    if (existing == "fullSensor" || existing == "unspecified")
                        && existing != screen_orientation
                    {
                        out.replace_range(
                            val_start..val_start + rel_end,
                            &xml_escape(screen_orientation),
                        );
                    }
                }
            } else if !header.contains("android:screenOrientation=") {
                extra_attrs.push_str(&format!(
                    " android:screenOrientation=\"{}\"",
                    xml_escape(screen_orientation)
                ));
            }
        }
        if !extra_attrs.is_empty()
            && let Some(new_tag_end) = out.find('>')
        {
            out.insert_str(new_tag_end, &extra_attrs);
        }
    }
    if out.contains("android.app.lib_name") {
        return out;
    }
    if let Some(pos) = out.rfind("</activity>") {
        let mut with_meta = String::with_capacity(out.len() + 80);
        with_meta.push_str(&out[..pos]);
        with_meta.push_str(
            "    <meta-data android:name=\"android.app.lib_name\" android:value=\"unbound\" />\n",
        );
        with_meta.push_str(&out[pos..]);
        with_meta
    } else {
        out
    }
}

/// Extracts the `package="..."` attribute from a `<manifest ...>` element.
pub fn extract_manifest_package(xml: &str) -> Option<String> {
    let clean = strip_xml_comments(xml);
    let idx = clean.find("<manifest")?;
    let slice = &clean[idx..];
    let end = slice.find('>')?;
    extract_xml_attr(&slice[..=end], "package")
}

/// Strips the `package="..."` attribute from a `<manifest ...>` tag for AGP 8 compatibility.
pub fn strip_manifest_package_attr(xml: &str) -> String {
    let Some(m_start) = xml.find("<manifest") else {
        return xml.to_string();
    };
    let Some(rel_end) = xml[m_start..].find('>') else {
        return xml.to_string();
    };
    let tag_end = m_start + rel_end;
    let header = &xml[m_start..tag_end];
    let cleaned_header = remove_xml_attr(header, "package");
    let mut out = String::with_capacity(xml.len());
    out.push_str(&xml[..m_start]);
    out.push_str(&cleaned_header);
    out.push_str(&xml[tag_end..]);
    out
}

fn remove_xml_attr(tag_header: &str, attr_name: &str) -> String {
    let bytes = tag_header.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Look for whitespace followed by `attr_name` followed by `=`
        if bytes[i].is_ascii_whitespace() {
            let ws_start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if tag_header[i..].starts_with(attr_name) {
                let after_name = i + attr_name.len();
                let mut j = after_name;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'=' {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                        let quote = bytes[j];
                        j += 1;
                        while j < bytes.len() && bytes[j] != quote {
                            j += 1;
                        }
                        if j < bytes.len() {
                            j += 1;
                        }
                        let mut res = String::with_capacity(tag_header.len());
                        res.push_str(&tag_header[..ws_start]);
                        res.push_str(&tag_header[j..]);
                        return res;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    tag_header.to_string()
}

fn indent_xml(xml: &str, prefix: &str) -> String {
    xml.lines()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                format!("{prefix}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct XmlChild {
    tag: String,
    raw: String,
}

/// Extracts direct child XML elements inside an element body (used for `<application>`).
fn extract_direct_child_elements(inner: &str) -> Vec<XmlChild> {
    let mut children = Vec::new();
    let bytes = inner.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel) = inner[i..].find('<') else {
            break;
        };
        let start = i + rel;
        if inner[start..].starts_with("</")
            || inner[start..].starts_with("<?")
            || inner[start..].starts_with("<!")
        {
            match find_tag_end(&inner[start..]) {
                Some(e) => {
                    i = start + e + 1;
                    continue;
                }
                None => break,
            }
        }
        // Parse tag name
        let name_start = start + 1;
        let mut name_end = name_start;
        while name_end < bytes.len()
            && !bytes[name_end].is_ascii_whitespace()
            && bytes[name_end] != b'/'
            && bytes[name_end] != b'>'
        {
            name_end += 1;
        }
        let tag = inner[name_start..name_end].to_string();
        let Some(open_end_rel) = find_tag_end(&inner[start..]) else {
            break;
        };
        let open_end = start + open_end_rel;
        if inner[start..open_end].trim_end().ends_with('/') {
            children.push(XmlChild {
                tag,
                raw: inner[start..=open_end].to_string(),
            });
            i = open_end + 1;
            continue;
        }
        // Scan until matching closing `</tag>`
        let close_pat = format!("</{tag}>");
        let open_pat = format!("<{tag}");
        let mut depth = 1usize;
        let mut scan = open_end + 1;
        while depth > 0 && scan < inner.len() {
            let next_open = inner[scan..].find(&open_pat).and_then(|o| {
                let abs = scan + o;
                let ch = inner[abs + open_pat.len()..].chars().next();
                matches!(ch, Some(' ' | '\t' | '\r' | '\n' | '/' | '>')).then_some(abs)
            });
            let next_close = inner[scan..].find(&close_pat).map(|c| scan + c);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    if let Some(e) = find_tag_end(&inner[o..]) {
                        if !inner[o..o + e].trim_end().ends_with('/') {
                            depth += 1;
                        }
                        scan = o + e + 1;
                    } else {
                        break;
                    }
                }
                (_, Some(c)) => {
                    depth -= 1;
                    scan = c + close_pat.len();
                }
                _ => break,
            }
        }
        if depth == 0 {
            children.push(XmlChild {
                tag,
                raw: inner[start..scan].to_string(),
            });
            i = scan;
        } else {
            i = open_end + 1;
        }
    }
    children
}

#[cfg(test)]
mod tests;
