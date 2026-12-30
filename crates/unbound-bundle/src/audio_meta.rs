//! Shared compact `AudioImporter` metadata packed into standalone mobile manifests
//! (`manifest.json`) so mobile runtimes can configure `Streaming` / `CompressedInMemory` /
//! `DecompressOnLoad` / `loadInBackground` playback and report clip dimensions without opening
//! or probing every audio file on the main thread during scene load.

use serde::{Deserialize, Serialize};

fn default_audio_preload() -> i32 {
    1
}

fn default_true() -> bool {
    true
}

/// Compact per-clip audio metadata serialized into mobile `PackedAssetEntry` manifests.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedAudioMeta {
    pub frames: i32,
    pub channels: i32,
    pub frequency: i32,
    #[serde(default)]
    pub load_type: i32,
    #[serde(default = "default_audio_preload")]
    pub preload: i32,
    #[serde(default)]
    pub load_in_background: i32,
    #[serde(default)]
    pub ambisonic: i32,
    #[serde(default)]
    pub compression_format: i32,
    #[serde(default)]
    pub force_to_mono: bool,
    #[serde(default = "default_true")]
    pub normalize: bool,
    #[serde(default)]
    pub sample_rate_setting: i32,
    #[serde(default)]
    pub sample_rate_override: u32,
    #[serde(default)]
    pub is_tracker: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_audio_meta_round_trips_and_applies_defaults() {
        let full = PackedAudioMeta {
            frames: 5_472_000,
            channels: 2,
            frequency: 48_000,
            load_type: 2,
            preload: 0,
            load_in_background: 1,
            ambisonic: 0,
            compression_format: 1,
            force_to_mono: true,
            normalize: false,
            sample_rate_setting: 2,
            sample_rate_override: 22_050,
            is_tracker: 0,
        };
        let json = serde_json::to_string(&full).unwrap();
        let parsed: PackedAudioMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, full);

        let minimal: PackedAudioMeta =
            serde_json::from_str(r#"{"frames":1024,"channels":1,"frequency":44100}"#).unwrap();
        assert_eq!(minimal.frames, 1024);
        assert_eq!(minimal.channels, 1);
        assert_eq!(minimal.frequency, 44100);
        assert_eq!(minimal.load_type, 0);
        assert_eq!(minimal.preload, 1);
        assert_eq!(minimal.load_in_background, 0);
        assert_eq!(minimal.ambisonic, 0);
        assert_eq!(minimal.compression_format, 0);
        assert!(!minimal.force_to_mono);
        assert!(minimal.normalize);
        assert_eq!(minimal.sample_rate_setting, 0);
        assert_eq!(minimal.sample_rate_override, 0);
        assert_eq!(minimal.is_tracker, 0);
    }
}
