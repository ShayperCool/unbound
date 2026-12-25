use crate::build_android_gradle::{
    resize_icon_to_png, resolve_icon_path_by_guid, strip_xml_comments, xml_escape,
};
use crate::ios_incremental::{
    IOS_ICON_CACHE_VERSION, blake3_file_hex, blake3_hex, copy_file_if_changed,
    write_bytes_if_changed, write_str_if_changed,
};
use anyhow::Result;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;
use walkdir::WalkDir;

// =============================================================================
// `GoogleService-Info.plist` Detection & `Info.plist` Merging
// =============================================================================

/// Searches `Assets/` for Firebase's `GoogleService-Info.plist`.
pub fn find_google_service_info_plist(project_root: &Path) -> Option<PathBuf> {
    let preferred = [
        project_root.join("Assets/GoogleService-Info.plist"),
        project_root.join("Assets/StreamingAssets/GoogleService-Info.plist"),
        project_root.join("Assets/Plugins/iOS/GoogleService-Info.plist"),
    ];
    for p in preferred {
        if p.is_file() {
            return Some(p);
        }
    }
    let assets_dir = project_root.join("Assets");
    if !assets_dir.is_dir() {
        return None;
    }
    let mut found = Vec::new();
    for entry in WalkDir::new(&assets_dir).into_iter().filter_map(|e| e.ok()) {
        if entry.file_type().is_file()
            && entry
                .file_name()
                .to_str()
                .is_some_and(|n| n == "GoogleService-Info.plist")
        {
            found.push(entry.path().to_path_buf());
        }
    }
    found.sort();
    found.into_iter().next()
}

/// Searches `Assets/` for standard AdMob / AppLovin MAX iOS settings assets defining
/// `adMobIosAppId` or `googleMobileAdsIOSAppId` (e.g. `ca-app-pub-...~...`).
pub(super) fn find_admob_ios_app_id(project_root: &Path) -> Option<String> {
    let assets_dir = project_root.join("Assets");
    if !assets_dir.is_dir() {
        return None;
    }
    let mut candidates = Vec::new();
    for entry in WalkDir::new(&assets_dir).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str() else {
            continue;
        };
        if name.eq_ignore_ascii_case("AppLovinSettings.asset")
            || name.eq_ignore_ascii_case("GoogleMobileAdsSettings.asset")
        {
            candidates.push(entry.path().to_path_buf());
        }
    }
    candidates.sort();
    for path in candidates {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines() {
            let trimmed = line.trim();
            for key in ["adMobIosAppId:", "googleMobileAdsIOSAppId:"] {
                if let Some(rest) = trimmed.strip_prefix(key) {
                    let val = rest.trim().trim_matches('"').trim_matches('\'').trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Generates the app's `Info.plist`, merging any overrides from `Assets/Plugins/iOS/Info.plist`.
#[allow(clippy::too_many_arguments)]
pub fn generate_merged_info_plist(
    project_root: &Path,
    product_name: &str,
    bundle_id: &str,
    version_name: &str,
    build_number: &str,
    deployment_target: &str,
    orientations: &[&str],
    use_launch_storyboard: bool,
    use_fallback_bundle_icons: bool,
) -> String {
    let mut entries: BTreeMap<String, String> = BTreeMap::new();
    entries.insert(
        "CFBundleDevelopmentRegion".into(),
        "<string>en</string>".into(),
    );
    entries.insert(
        "CFBundleDisplayName".into(),
        format!("<string>{}</string>", xml_escape(product_name)),
    );
    entries.insert(
        "CFBundleExecutable".into(),
        "<string>$(EXECUTABLE_NAME)</string>".into(),
    );
    entries.insert(
        "CFBundleIdentifier".into(),
        format!("<string>{}</string>", xml_escape(bundle_id)),
    );
    entries.insert(
        "CFBundleInfoDictionaryVersion".into(),
        "<string>6.0</string>".into(),
    );
    entries.insert(
        "CFBundleName".into(),
        format!("<string>{}</string>", xml_escape(product_name)),
    );
    entries.insert("CFBundlePackageType".into(), "<string>APPL</string>".into());
    entries.insert(
        "CFBundleShortVersionString".into(),
        format!("<string>{}</string>", xml_escape(version_name)),
    );
    entries.insert(
        "CFBundleVersion".into(),
        format!("<string>{}</string>", xml_escape(build_number)),
    );
    entries.insert("LSRequiresIPhoneOS".into(), "<true/>".into());
    entries.insert(
        "MinimumOSVersion".into(),
        format!("<string>{}</string>", xml_escape(deployment_target)),
    );
    if use_launch_storyboard {
        entries.insert(
            "UILaunchStoryboardName".into(),
            "<string>LaunchScreen</string>".into(),
        );
    } else {
        entries.insert("UILaunchScreen".into(), "<dict/>".into());
    }
    if use_fallback_bundle_icons {
        entries.insert(
            "CFBundleIcons".into(),
            "<dict>\n\t\t<key>CFBundlePrimaryIcon</key>\n\t\t<dict>\n\t\t\t<key>CFBundleIconFiles</key>\n\t\t\t<array>\n\t\t\t\t<string>AppIcon60x60</string>\n\t\t\t</array>\n\t\t</dict>\n\t</dict>".into(),
        );
        entries.insert(
            "CFBundleIcons~ipad".into(),
            "<dict>\n\t\t<key>CFBundlePrimaryIcon</key>\n\t\t<dict>\n\t\t\t<key>CFBundleIconFiles</key>\n\t\t\t<array>\n\t\t\t\t<string>AppIcon76x76</string>\n\t\t\t\t<string>AppIcon83.5x83.5</string>\n\t\t\t</array>\n\t\t</dict>\n\t</dict>".into(),
        );
    }
    entries.insert(
        "UIRequiredDeviceCapabilities".into(),
        "<array>\n\t\t<string>arm64</string>\n\t\t<string>metal</string>\n\t</array>".into(),
    );
    entries.insert("UIRequiresFullScreen".into(), "<true/>".into());

    if let Some(initial_orientation) = orientations.first() {
        entries.insert(
            "UIInterfaceOrientation".into(),
            format!("<string>{initial_orientation}</string>"),
        );
    }
    let orient_items = orientations
        .iter()
        .map(|o| format!("\t\t<string>{o}</string>"))
        .collect::<Vec<_>>()
        .join("\n");
    let orient_array = format!("<array>\n{orient_items}\n\t</array>");
    entries.insert(
        "UISupportedInterfaceOrientations".into(),
        orient_array.clone(),
    );
    entries.insert("UISupportedInterfaceOrientations~ipad".into(), orient_array);

    // Merge user/SDK overrides from `Assets/Plugins/iOS/Info.plist` if present.
    let override_path = project_root.join("Assets/Plugins/iOS/Info.plist");
    if let Ok(override_xml) = fs::read_to_string(&override_path) {
        for (k, v) in parse_plist_top_level_dict(&override_xml) {
            entries.insert(k, v);
        }
    }

    // If Google Mobile Ads / AppLovin MAX settings declare an iOS AdMob App ID and Info.plist
    // does not already set `GADApplicationIdentifier`, merge it automatically so the Google Mobile
    // Ads SDK does not abort launch with `GADInvalidInitializationException`.
    if !entries.contains_key("GADApplicationIdentifier")
        && let Some(app_id) = find_admob_ios_app_id(project_root)
    {
        entries.insert(
            "GADApplicationIdentifier".into(),
            format!("<string>{}</string>", xml_escape(&app_id)),
        );
    }

    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(
        "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
    );
    out.push_str("<plist version=\"1.0\">\n<dict>\n");
    for (key, value_xml) in &entries {
        out.push_str(&format!("\t<key>{}</key>\n", xml_escape(key)));
        out.push_str(&format!("\t{value_xml}\n"));
    }
    out.push_str("</dict>\n</plist>\n");
    out
}

/// Parses top-level `<key>...</key><value>...</value>` pairs from an XML `.plist` `<dict>`.
pub fn parse_plist_top_level_dict(plist_xml: &str) -> Vec<(String, String)> {
    let clean = strip_xml_comments(plist_xml);
    let Some(dict_start_rel) = clean.find("<dict>") else {
        return Vec::new();
    };
    let body_start = dict_start_rel + "<dict>".len();
    let Some(dict_end_rel) = clean.rfind("</dict>") else {
        return Vec::new();
    };
    if dict_end_rel <= body_start {
        return Vec::new();
    }
    let body = &clean[body_start..dict_end_rel];
    let mut pairs = Vec::new();
    let mut pos = 0;

    while pos < body.len() {
        let Some(k_rel) = body[pos..].find("<key>") else {
            break;
        };
        let k_start = pos + k_rel + "<key>".len();
        let Some(k_end_rel) = body[k_start..].find("</key>") else {
            break;
        };
        let key = body[k_start..k_start + k_end_rel].trim().to_string();
        let after_key = k_start + k_end_rel + "</key>".len();

        let Some(val_rel) = body[after_key..].find('<') else {
            break;
        };
        let val_start = after_key + val_rel;
        let Some((val_xml, next_pos)) = consume_xml_node(&body[val_start..]) else {
            break;
        };
        if !key.is_empty() {
            pairs.push((key, val_xml.trim().to_string()));
        }
        pos = val_start + next_pos;
    }
    pairs
}

pub(super) fn consume_xml_node(s: &str) -> Option<(&str, usize)> {
    if !s.starts_with('<') {
        return None;
    }
    let open_end = s.find('>')?;
    let open_tag = &s[..=open_end];
    if open_tag.ends_with("/>") {
        return Some((open_tag, open_end + 1));
    }
    let tag_name = open_tag[1..open_end]
        .split_whitespace()
        .next()
        .unwrap_or("");
    if tag_name.is_empty() {
        return None;
    }
    let open_pat = format!("<{tag_name}");
    let close_pat = format!("</{tag_name}>");
    let mut depth = 1usize;
    let mut scan = open_end + 1;
    while depth > 0 && scan < s.len() {
        let next_open = s[scan..].find(&open_pat).and_then(|o| {
            let abs = scan + o;
            let ch = s[abs + open_pat.len()..].chars().next();
            matches!(ch, Some(' ' | '\t' | '\r' | '\n' | '/' | '>')).then_some(abs)
        });
        let next_close = s[scan..].find(&close_pat).map(|c| scan + c);
        match (next_open, next_close) {
            (Some(o), Some(c)) if o < c => {
                let end = s[o..].find('>')?;
                if !s[o..o + end].trim_end().ends_with('/') {
                    depth += 1;
                }
                scan = o + end + 1;
            }
            (_, Some(c)) => {
                depth -= 1;
                scan = c + close_pat.len();
            }
            _ => return None,
        }
    }
    if depth == 0 {
        Some((&s[..scan], scan))
    } else {
        None
    }
}

/// Probes whether `xcrun ibtool` can compile `LaunchScreen.storyboard` with the active Xcode
/// installation. Xcode requires the matching iOS platform runtime to run Interface Builder; when
/// only an older simulator runtime is installed, `ibtool` fails with "Platform Not Installed"
/// while `actool` and `UILaunchScreen` continue to work normally.
pub(super) fn can_compile_launch_storyboard(
    storyboard_path: &Path,
    deployment_target: &str,
) -> bool {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (storyboard_path, deployment_target);
        true
    }
    #[cfg(target_os = "macos")]
    {
        let probe_dir = std::env::temp_dir().join(format!(
            "unbound-ibtool-probe-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        if fs::create_dir_all(&probe_dir).is_err() {
            return true;
        }
        let ok = Command::new("/usr/bin/xcrun")
            .args([
                "ibtool",
                "--errors",
                "--minimum-deployment-target",
                deployment_target,
                "--target-device",
                "iphone",
                "--compilation-directory",
            ])
            .arg(&probe_dir)
            .arg(storyboard_path)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        let _ = fs::remove_dir_all(&probe_dir);
        ok
    }
}

/// Probes whether `xcrun actool` can compile `Images.xcassets` with the active Xcode installation.
pub(super) fn can_compile_asset_catalog(xcassets_path: &Path, deployment_target: &str) -> bool {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (xcassets_path, deployment_target);
        true
    }
    #[cfg(target_os = "macos")]
    {
        let probe_dir = std::env::temp_dir().join(format!(
            "unbound-actool-probe-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        if fs::create_dir_all(&probe_dir).is_err() {
            return true;
        }
        let partial = probe_dir.join("partial.plist");
        let ok = Command::new("/usr/bin/xcrun")
            .args([
                "actool",
                "--output-format",
                "human-readable-text",
                "--platform",
                "iphoneos",
                "--minimum-deployment-target",
                deployment_target,
                "--target-device",
                "iphone",
                "--target-device",
                "ipad",
                "--app-icon",
                "AppIcon",
                "--output-partial-info-plist",
            ])
            .arg(&partial)
            .arg("--compile")
            .arg(&probe_dir)
            .arg(xcassets_path)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        let _ = fs::remove_dir_all(&probe_dir);
        ok
    }
}

/// Produces pre-sized bundle-root PNG app icons (`AppIcon60x60@2x.png`, `AppIcon60x60@3x.png`,
/// `AppIcon76x76~ipad.png`, `AppIcon76x76@2x~ipad.png`, `AppIcon83.5x83.5@2x~ipad.png`) from
/// `Images.xcassets/AppIcon.appiconset/Icon-1024.png` for hosts whose Xcode SDK lacks the
/// matching iOS platform runtime for `actool`.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn generate_fallback_bundle_app_icons(xcode_dir: &Path) -> Result<Vec<String>> {
    generate_fallback_bundle_app_icons_cached(xcode_dir, None)
}

pub(super) fn generate_fallback_bundle_app_icons_cached(
    xcode_dir: &Path,
    icon_cache_dir: Option<&Path>,
) -> Result<Vec<String>> {
    let src = xcode_dir.join("Images.xcassets/AppIcon.appiconset/Icon-1024.png");
    if !src.is_file() {
        return Ok(Vec::new());
    }
    let src_hash = icon_cache_dir.and_then(|_| blake3_file_hex(&src).ok());
    let targets = [
        ("AppIcon60x60@2x.png", 120u32),
        ("AppIcon60x60@3x.png", 180u32),
        ("AppIcon76x76~ipad.png", 76u32),
        ("AppIcon76x76@2x~ipad.png", 152u32),
        ("AppIcon83.5x83.5@2x~ipad.png", 167u32),
    ];
    let mut created = Vec::new();
    for (name, px) in targets {
        let dst = xcode_dir.join(name);
        let mut staged = false;
        if let (Some(cache_dir), Some(sh)) = (icon_cache_dir, src_hash.as_deref()) {
            let key = blake3_hex(format!("v{IOS_ICON_CACHE_VERSION}:fb:{px}:{sh}").as_bytes());
            let cached = cache_dir.join(format!("{key}.png"));
            if cached.is_file() {
                copy_file_if_changed(&cached, &dst)?;
                staged = true;
            } else {
                fs::create_dir_all(cache_dir)?;
                let tmp = cache_dir.join(format!(".{key}.{}.tmp.png", std::process::id()));
                if resize_icon_to_png(&src, &tmp, px, true).is_ok() && tmp.is_file() {
                    let _ = fs::rename(&tmp, &cached);
                    let src_use = if cached.is_file() { &cached } else { &tmp };
                    copy_file_if_changed(src_use, &dst)?;
                    let _ = fs::remove_file(&tmp);
                    staged = true;
                } else {
                    let _ = fs::remove_file(&tmp);
                }
            }
        }
        if !staged {
            let tmp = dst.with_extension(format!("icon.{}.tmp.png", std::process::id()));
            if resize_icon_to_png(&src, &tmp, px, true).is_ok() && tmp.is_file() {
                copy_file_if_changed(&tmp, &dst)?;
                let _ = fs::remove_file(&tmp);
            } else {
                let _ = fs::remove_file(&tmp);
                let _ = copy_file_if_changed(&src, &dst);
            }
        }
        if dst.is_file() {
            created.push(name.to_string());
        }
    }
    Ok(created)
}

// =============================================================================
// Generated Objective-C++ Runtime Host & Unity Native Plugin Headers
// =============================================================================

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn generate_ios_app_icon_catalog(project_root: &Path, xcode_dir: &Path) -> Result<()> {
    generate_ios_app_icon_catalog_cached(project_root, xcode_dir, None)
}

pub(super) fn generate_ios_app_icon_catalog_cached(
    project_root: &Path,
    xcode_dir: &Path,
    icon_cache_dir: Option<&Path>,
) -> Result<()> {
    let xcassets = xcode_dir.join("Images.xcassets");
    let appiconset = xcassets.join("AppIcon.appiconset");
    fs::create_dir_all(&appiconset)?;

    write_str_if_changed(
        &xcassets.join("Contents.json"),
        "{\n  \"info\" : {\n    \"author\" : \"xcode\",\n    \"version\" : 1\n  }\n}\n",
    )?;

    write_str_if_changed(
        &appiconset.join("Contents.json"),
        r#"{
  "images" : [
    {
      "filename" : "Icon-1024.png",
      "idiom" : "universal",
      "platform" : "ios",
      "size" : "1024x1024"
    }
  ],
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}
"#,
    )?;

    let icon_dst = appiconset.join("Icon-1024.png");
    if let Some(src_icon) = find_project_ios_icon(project_root) {
        if let Some(cache_dir) = icon_cache_dir
            && let Ok(src_hash) = blake3_file_hex(&src_icon)
        {
            let key = blake3_hex(format!("v{IOS_ICON_CACHE_VERSION}:1024:{src_hash}").as_bytes());
            let cached = cache_dir.join(format!("{key}.png"));
            if cached.is_file() {
                copy_file_if_changed(&cached, &icon_dst)?;
                return Ok(());
            }
            fs::create_dir_all(cache_dir)?;
            let tmp = cache_dir.join(format!(".{key}.{}.tmp.png", std::process::id()));
            if resize_icon_to_png(&src_icon, &tmp, 1024, true).is_ok() && tmp.is_file() {
                let _ = fs::rename(&tmp, &cached);
                let src_use = if cached.is_file() { &cached } else { &tmp };
                copy_file_if_changed(src_use, &icon_dst)?;
                let _ = fs::remove_file(&tmp);
                return Ok(());
            }
            let _ = fs::remove_file(&tmp);
        } else {
            let tmp_dst = appiconset.join(format!(".Icon-1024.{}.tmp.png", std::process::id()));
            if resize_icon_to_png(&src_icon, &tmp_dst, 1024, true).is_ok() && tmp_dst.is_file() {
                copy_file_if_changed(&tmp_dst, &icon_dst)?;
                let _ = fs::remove_file(&tmp_dst);
                return Ok(());
            }
            let _ = fs::remove_file(&tmp_dst);
        }
        // Fallback via macOS `sips` for formats not decoded by the Rust `image` crate (e.g. PSD/TIFF/WebP),
        // then re-run `resize_icon_to_png` so the final 1024x1024 PNG is guaranteed opaque RGB8.
        #[cfg(target_os = "macos")]
        {
            let tmp_png = appiconset.join(".sips-tmp.png");
            let tmp_out = appiconset.join(".sips-out.png");
            let sips_ok = Command::new("/usr/bin/sips")
                .args(["-s", "format", "png", "-z", "1024", "1024"])
                .arg(&src_icon)
                .arg("--out")
                .arg(&tmp_png)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            let converted = sips_ok
                && resize_icon_to_png(&tmp_png, &tmp_out, 1024, true).is_ok()
                && tmp_out.is_file();
            let _ = fs::remove_file(&tmp_png);
            if converted {
                if let Some(cache_dir) = icon_cache_dir
                    && let Ok(src_hash) = blake3_file_hex(&src_icon)
                {
                    let key =
                        blake3_hex(format!("v{IOS_ICON_CACHE_VERSION}:1024:{src_hash}").as_bytes());
                    let _ = copy_file_if_changed(&tmp_out, &cache_dir.join(format!("{key}.png")));
                }
                copy_file_if_changed(&tmp_out, &icon_dst)?;
                let _ = fs::remove_file(&tmp_out);
                return Ok(());
            }
            let _ = fs::remove_file(&tmp_out);
        }
    }

    // Clean fallback solid/gradient 1024x1024 opaque RGB PNG when no PlayerSettings icon is set.
    write_fallback_app_icon_png(&icon_dst, 1024, 1024)?;
    Ok(())
}

pub(super) fn find_project_ios_icon(project_root: &Path) -> Option<PathBuf> {
    let settings = unbound_project::Settings::read(project_root).ok()?;
    let guid = settings.icon_guid_for("iOS")?;
    resolve_icon_path_by_guid(project_root, guid)
}

pub(super) fn write_fallback_app_icon_png(path: &Path, width: u32, height: u32) -> Result<()> {
    // Minimal valid uncompressed-DEFLATE RGB8 PNG (opaque, App Store compliant).
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
            }
        }
        !crc
    }
    fn adler32(bytes: &[u8]) -> u32 {
        let mut s1 = 1u32;
        let mut s2 = 0u32;
        for &b in bytes {
            s1 = (s1 + u32::from(b)) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        (s2 << 16) | s1
    }
    fn push_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(chunk_type);
        out.extend_from_slice(data);
        let c = crc32(&out[start..]);
        out.extend_from_slice(&c.to_be_bytes());
    }

    let row_len = 1 + (width as usize) * 3;
    let mut raw = Vec::with_capacity(row_len * (height as usize));
    for y in 0..height {
        raw.push(0); // filter type None
        let t = y as f32 / height.max(1) as f32;
        let r = (24.0 + t * 28.0) as u8;
        let g = (48.0 + t * 64.0) as u8;
        let b = (96.0 + t * 92.0) as u8;
        for _ in 0..width {
            raw.push(r);
            raw.push(g);
            raw.push(b);
        }
    }

    // Wrap raw scanlines in valid zlib stored blocks (max 65535 bytes per block).
    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 1) * 5 + 6);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut offset = 0usize;
    while offset < raw.len() {
        let end = (offset + 65535).min(raw.len());
        let block = &raw[offset..end];
        let is_final = end == raw.len();
        zlib.push(u8::from(is_final));
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
        offset = end;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 2; // color type RGB (no alpha)
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    write_bytes_if_changed(path, &png)?;
    Ok(())
}

pub(super) fn write_unity_ios_runtime_sources(xcode_dir: &Path) -> Result<()> {
    let classes_dir = xcode_dir.join("Classes");
    let plugin_base_dir = classes_dir.join("PluginBase");
    let unity_headers_dir = plugin_base_dir.join("Unity");
    let unity_classes_dir = classes_dir.join("Unity");
    let unity_fw_headers_dir = classes_dir.join("UnityFramework");
    let ui_dir = classes_dir.join("UI");
    fs::create_dir_all(&unity_headers_dir)?;
    fs::create_dir_all(&unity_classes_dir)?;
    fs::create_dir_all(&unity_fw_headers_dir)?;
    fs::create_dir_all(&ui_dir)?;

    write_str_if_changed(&classes_dir.join("Prefix.pch"), PREFIX_PCH)?;
    write_str_if_changed(&classes_dir.join("Preprocessor.h"), PREPROCESSOR_H)?;
    write_str_if_changed(&classes_dir.join("UnityInterface.h"), UNITY_INTERFACE_H)?;
    write_str_if_changed(
        &unity_classes_dir.join("UnityInterface.h"),
        UNITY_INTERFACE_H,
    )?;
    write_str_if_changed(&ui_dir.join("Keyboard.mm"), KEYBOARD_MM)?;
    write_str_if_changed(
        &plugin_base_dir.join("AppDelegateListener.h"),
        APP_DELEGATE_LISTENER_H,
    )?;
    write_str_if_changed(
        &plugin_base_dir.join("LifeCycleListener.h"),
        LIFE_CYCLE_LISTENER_H,
    )?;
    write_str_if_changed(
        &unity_fw_headers_dir.join("UnityFramework.h"),
        UNITY_FRAMEWORK_H,
    )?;
    write_str_if_changed(
        &unity_fw_headers_dir.join("UnityFramework-Swift.h"),
        UNITY_FRAMEWORK_SWIFT_H,
    )?;
    write_str_if_changed(
        &unity_headers_dir.join("IUnityInterface.h"),
        IUNITY_INTERFACE_H,
    )?;
    write_str_if_changed(
        &unity_headers_dir.join("IUnityGraphics.h"),
        IUNITY_GRAPHICS_H,
    )?;
    write_str_if_changed(
        &unity_headers_dir.join("IUnityGraphicsMetal.h"),
        IUNITY_GRAPHICS_METAL_H,
    )?;
    write_str_if_changed(
        &classes_dir.join("UnityAppController.h"),
        UNITY_APP_CONTROLLER_H,
    )?;
    write_str_if_changed(
        &classes_dir.join("UnityAppController.mm"),
        UNITY_APP_CONTROLLER_MM,
    )?;
    write_str_if_changed(&classes_dir.join("main.mm"), MAIN_MM)?;
    Ok(())
}

pub(super) const PREFIX_PCH: &str = include_str!("../../templates/ios/Prefix.pch");

pub(super) const PREPROCESSOR_H: &str = include_str!("../../templates/ios/Preprocessor.h");

pub(super) const KEYBOARD_MM: &str = include_str!("../../templates/ios/Keyboard.mm");

pub(super) const APP_DELEGATE_LISTENER_H: &str =
    include_str!("../../templates/ios/AppDelegateListener.h");

pub(super) const LIFE_CYCLE_LISTENER_H: &str =
    include_str!("../../templates/ios/LifeCycleListener.h");

pub(super) const UNITY_FRAMEWORK_H: &str = include_str!("../../templates/ios/UnityFramework.h");

pub(super) const UNITY_FRAMEWORK_SWIFT_H: &str =
    include_str!("../../templates/ios/UnityFramework-Swift.h");

pub(super) const IUNITY_INTERFACE_H: &str = include_str!("../../templates/ios/IUnityInterface.h");

pub(super) const UNITY_INTERFACE_H: &str = include_str!("../../templates/ios/UnityInterface.h");

pub(super) const IUNITY_GRAPHICS_H: &str = include_str!("../../templates/ios/IUnityGraphics.h");

pub(super) const IUNITY_GRAPHICS_METAL_H: &str =
    include_str!("../../templates/ios/IUnityGraphicsMetal.h");

pub(super) const UNITY_APP_CONTROLLER_H: &str =
    include_str!("../../templates/ios/UnityAppController.h");

pub(super) const UNITY_APP_CONTROLLER_MM: &str =
    include_str!("../../templates/ios/UnityAppController.mm");

pub(super) const MAIN_MM: &str = include_str!("../../templates/ios/main.mm");

pub(super) const LAUNCH_SCREEN_STORYBOARD: &str =
    include_str!("../../templates/ios/LaunchScreen.storyboard");
