//! Shared Unity `StreamingAssets` Android APK-root layout helpers.

/// Manifest `pack_path` prefix for `Assets/StreamingAssets/` entries.
pub const STREAMING_ASSETS_PACK_PREFIX: &str = "assets/Assets/StreamingAssets/";

/// If `pack_path` is a `StreamingAssets` manifest path (`assets/Assets/StreamingAssets/<rel>`)
/// that belongs at Unity's Android APK root `assets/<rel>`, returns its normalized `/`-separated
/// relative path `Some(<rel>)`.
///
/// Validation and collision guard:
/// - Splits `<rel>` on both `'/'` and `'\\'`.
/// - Returns `None` if any segment is `".."` (rejecting parent traversal such as
///   `../unbound/manifest.json` or `sub/../unbound/manifest.json`).
/// - Skips empty and `"."` segments (normalizing leading slashes, duplicate separators, and
///   `./` segments).
/// - Returns `None` if no normal segments remain or if the first segment matches `"unbound"`
///   case-insensitively (protecting Unbound's reserved `assets/unbound/` namespace).
pub fn streaming_assets_apk_root_rel(pack_path: &str) -> Option<String> {
    let rel = pack_path.strip_prefix(STREAMING_ASSETS_PACK_PREFIX)?;
    let mut segments = Vec::new();
    for seg in rel.split(['/', '\\']) {
        if seg == ".." {
            return None;
        }
        if seg.is_empty() || seg == "." {
            continue;
        }
        segments.push(seg);
    }
    if segments.is_empty() || segments[0].eq_ignore_ascii_case("unbound") {
        return None;
    }
    Some(segments.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_valid_streaming_assets_and_guards_unbound_and_traversal() {
        // Normal StreamingAssets map to normalized APK-root relative paths.
        assert_eq!(
            streaming_assets_apk_root_rel(
                "assets/Assets/StreamingAssets/Audio/GeneratedSoundBanks/Android/Init.bnk"
            ),
            Some("Audio/GeneratedSoundBanks/Android/Init.bnk".to_string())
        );
        assert_eq!(
            streaming_assets_apk_root_rel("assets/Assets/StreamingAssets/./Audio/./Init.bnk"),
            Some("Audio/Init.bnk".to_string())
        );
        assert_eq!(
            streaming_assets_apk_root_rel("assets/Assets/StreamingAssets///Audio\\Init.bnk"),
            Some("Audio/Init.bnk".to_string())
        );
        assert_eq!(
            streaming_assets_apk_root_rel("assets/Assets/StreamingAssets/data/unbound/file.bin"),
            Some("data/unbound/file.bin".to_string())
        );

        // Reserved `unbound` first segment (any case, slashes, backslashes, or `.` prefixes) -> None.
        for blocked in [
            "assets/Assets/StreamingAssets/unbound/foo.bin",
            "assets/Assets/StreamingAssets/Unbound/foo.bin",
            "assets/Assets/StreamingAssets/UNBOUND/manifest.json",
            "assets/Assets/StreamingAssets/unbound",
            "assets/Assets/StreamingAssets/unbound\\foo.bin",
            "assets/Assets/StreamingAssets/Unbound\\docs.udocpack",
            "assets/Assets/StreamingAssets/./unbound/foo.bin",
            "assets/Assets/StreamingAssets/././Unbound/manifest.json",
            "assets/Assets/StreamingAssets////unbound/foo.bin",
            "assets/Assets/StreamingAssets/\\\\unbound\\foo.bin",
        ] {
            assert_eq!(
                streaming_assets_apk_root_rel(blocked),
                None,
                "expected collision guard to reject {blocked}"
            );
        }

        // Parent traversal (`..`) anywhere in `<rel>` -> None.
        for traversal in [
            "assets/Assets/StreamingAssets/../unbound/manifest.json",
            "assets/Assets/StreamingAssets/sub/../unbound/manifest.json",
            "assets/Assets/StreamingAssets/sub\\..\\unbound\\manifest.json",
            "assets/Assets/StreamingAssets/Audio/../../evil.bin",
            "assets/Assets/StreamingAssets/..",
        ] {
            assert_eq!(
                streaming_assets_apk_root_rel(traversal),
                None,
                "expected traversal guard to reject {traversal}"
            );
        }

        // Empty / dot-only / non-StreamingAssets paths -> None.
        for empty_or_other in [
            "assets/Assets/StreamingAssets/",
            "assets/Assets/StreamingAssets/.",
            "assets/Assets/StreamingAssets/././",
            "assets/Assets/StreamingAssets///",
            "assets/Assets/Textures/hero.utex",
            "ProjectSettings/TagManager.asset",
        ] {
            assert_eq!(
                streaming_assets_apk_root_rel(empty_or_other),
                None,
                "expected None for {empty_or_other}"
            );
        }
    }
}
