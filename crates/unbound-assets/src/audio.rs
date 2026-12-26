//! The audio importer: decodes a clip to interleaved `f32` samples and reads `AudioImporter`
//! settings.
//!
//! `forceToMono` (with `normalize`) and an overridden sample rate (`sampleRateSetting: 2`) change
//! the samples, as they do in Unity (the Editor imports for the active build target, so a clip's
//! `frequency` and `samples` are the overridden ones); load type and compression describe how
//! Unity stores the clip and are exposed for the runtime (`AudioClip.loadType`,
//! `preloadAudioData`, ...). "Optimize sample rate" keeps the source rate. An ADPCM clip's frames
//! round up to FMOD's blocks of 64; its samples (and a Vorbis clip's) are the source's, not the
//! lossy codec's.
use crate::{
    Importer, asset_name,
    meta::{boolean, importer, int},
};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
};
use symphonia::core::{
    codecs::audio::{AudioCodecId, AudioDecoder, AudioDecoderOptions, well_known::*},
    errors::Error as SymphoniaError,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    units::Timestamp,
};
use unbound_yaml::Value;

/// File extensions Unity's AudioImporter handles that this importer decodes.
pub const EXTENSIONS: &[&str] = &[
    "wav", "mp3", "ogg", "aif", "aiff", "flac", "mod", "xm", "s3m", "it",
];

/// The fileID of the AudioClip object of an imported clip.
pub const AUDIO_CLIP_FILE_ID: i64 = 8_300_000;

/// `loadType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoadType {
    DecompressOnLoad,
    CompressedInMemory,
    Streaming,
}

/// The per-platform sample settings (`defaultSettings` or a platform override).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SampleSettings {
    pub load_type: LoadType,
    /// `sampleRateSetting`: 0 preserve, 1 optimize, 2 override.
    pub sample_rate_setting: i32,
    pub sample_rate_override: u32,
    /// `compressionFormat`: 0 PCM, 1 Vorbis, 2 ADPCM, ...
    pub compression_format: i32,
    pub quality: f32,
    pub preload_audio_data: bool,
}

/// The `AudioImporter` settings of a `.meta`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioSettings {
    pub force_to_mono: bool,
    /// Peak-normalize the mono downmix (only with `force_to_mono`).
    pub normalize: bool,
    pub load_in_background: bool,
    pub ambisonic: bool,
    /// The `defaultSettings`, or the build target's override.
    pub sample: SampleSettings,
}

/// The AudioImporter's serialized version in the 6000.0 Editor's .meta files
/// (`crate::new_meta`).
const CURRENT_SERIALIZED_VERSION: i64 = 8;

impl AudioSettings {
    /// Reads the settings, applying the `platformSettingOverrides` entry of `build_target` when
    /// present.
    pub fn read(meta: &Value, build_target: &str) -> Self {
        let imp = importer(meta, "AudioImporter");
        // Before 2022 `preloadAudioData` lived at the top level; now it is per platform, off where
        // settings of the release's serialized version lack it (matches the Unity 6000.0.71f1
        // Editor, tests/projects/importermeta change.Assets/Audio/Missing.wav; older versions
        // without it are not measured and preload, as before).
        let preload_default = boolean(imp, "preloadAudioData")
            .unwrap_or(int(imp, "serializedVersion").unwrap_or(0) < CURRENT_SERIALIZED_VERSION);
        let sample = |v: &Value| SampleSettings {
            load_type: match int(v, "loadType").unwrap_or(0) {
                1 => LoadType::CompressedInMemory,
                2 => LoadType::Streaming,
                _ => LoadType::DecompressOnLoad,
            },
            sample_rate_setting: {
                let setting = int(v, "sampleRateSetting").unwrap_or(0) as i32;
                if setting == 1 {
                    // Optimize currently preserves the source rate.
                    unbound_yaml::reads::unapplied(v, "sampleRateSetting");
                }
                setting
            },
            sample_rate_override: int(v, "sampleRateOverride").unwrap_or(44100) as u32,
            compression_format: {
                let format = int(v, "compressionFormat").unwrap_or(1) as i32;
                if format != 0 {
                    // Clip metadata and ADPCM frame padding are applied, but the lossy sample
                    // conversion of compressed formats is not.
                    unbound_yaml::reads::unapplied(v, "compressionFormat");
                }
                format
            },
            quality: {
                let quality = crate::meta::float(v, "quality").unwrap_or(1.0);
                // The value is retained for inspection; decoded samples currently keep source
                // fidelity rather than applying the importer's lossy quality setting.
                unbound_yaml::reads::unapplied(v, "quality");
                quality
            },
            preload_audio_data: boolean(v, "preloadAudioData").unwrap_or(preload_default),
        };
        // Keyed by platform name in Unity 6000.0 (e.g. `Android`, `Standalone`, `iPhone`,
        // `Nintendo Switch`, `Windows Store Apps`, `GameCoreScarlett`), or by `BuildTargetGroup`
        // number in older `.meta` files.
        let group = build_target_group(build_target);
        let canonical = canonical_platform_name(build_target);
        let platform = imp
            .get("platformSettingOverrides")
            .and_then(Value::as_map)
            .and_then(|m| {
                m.get(canonical)
                    .or_else(|| group.and_then(|g| m.get(g)))
                    .or_else(|| m.get(build_target))
            });
        let default = imp.get("defaultSettings").unwrap_or(&Value::Null);
        Self {
            force_to_mono: boolean(imp, "forceToMono").unwrap_or(false),
            normalize: boolean(imp, "normalize").unwrap_or(true),
            load_in_background: boolean(imp, "loadInBackground").unwrap_or(false),
            ambisonic: boolean(imp, "ambisonic").unwrap_or(false),
            sample: sample(platform.unwrap_or(default)),
        }
    }
}

/// The `BuildTargetGroup` number of a build target name, as older audio overrides are keyed.
fn build_target_group(build_target: &str) -> Option<&'static str> {
    Some(match build_target {
        "Standalone" => "1",
        "iPhone" | "iOS" => "4",
        "Android" => "7",
        "WebGL" => "13",
        "WSA" | "Metro" | "Windows Store Apps" | "WindowsStoreApps" => "14",
        "Switch" | "Nintendo Switch" => "27",
        _ => return None,
    })
}

/// Canonical `BuildPipeline.GetBuildTargetGroupName` key used by Unity 6000.0 `.meta` files.
fn canonical_platform_name(build_target: &str) -> &str {
    match build_target {
        "iOS" => "iPhone",
        "WSA" | "Metro" | "WindowsStoreApps" => "Windows Store Apps",
        "Switch" => "Nintendo Switch",
        "Switch2" => "Nintendo Switch 2",
        "GameCoreXboxSeries" => "GameCoreScarlett",
        _ => build_target,
    }
}

/// Compact uncompressed metadata stored in the UAI2 cache header for [`AudioImporter`] so
/// metadata-only queries (`import_audio`, scene prefetch) never allocate or decompress full PCM.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioCacheHeader {
    pub frames: usize,
    pub channels: u16,
    pub sample_rate: u32,
    pub settings: AudioSettings,
    pub is_tracker: bool,
}

impl AudioCacheHeader {
    pub fn from_imported(imported: &ImportedAudio) -> Self {
        Self {
            frames: imported.frames(),
            channels: imported.channels,
            sample_rate: imported.sample_rate,
            settings: imported.settings.clone(),
            is_tracker: imported.is_tracker,
        }
    }
}

/// A decoded clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedAudio {
    /// The AudioClip's name: the file name without extension.
    pub name: String,
    pub channels: u16,
    pub sample_rate: u32,
    /// Interleaved samples in `[-1, 1]`; `frames * channels` of them.
    #[serde(with = "f32_bytes")]
    pub samples: Vec<f32>,
    pub settings: AudioSettings,
    /// Whether the source was a tracker module (`.mod`, `.xm`, `.s3m`, `.it`).
    pub is_tracker: bool,
}

impl ImportedAudio {
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1) as usize
    }

    /// `AudioClip.length` in seconds.
    pub fn length(&self) -> f64 {
        self.frames() as f64 / self.sample_rate.max(1) as f64
    }
}

/// The audio importer. Its option is the build target whose overrides apply.
#[derive(Debug, Clone)]
pub struct AudioImporter {
    pub build_target: String,
    /// A `.meta` that names no importer imports with the audio importer's oldest settings
    /// ([`crate::new_meta::guid_only_section`]): the release families where that is measured.
    pub guid_only_section: bool,
    /// The mixer's initial output sample rate, at which tracker modules decode (default 48000 Hz).
    pub output_sample_rate: u32,
}

impl Default for AudioImporter {
    fn default() -> Self {
        Self {
            build_target: "Standalone".into(),
            guid_only_section: false,
            output_sample_rate: 48_000,
        }
    }
}

impl Importer for AudioImporter {
    type Output = ImportedAudio;
    const KIND: &'static str = "audio";
    // 4: converted PCM samples (mono downmix, resampling) are stored as 16-bit samples.
    // 5: so are unconverted samples finer than 16 bits (24-bit, float).
    // 6: settings of serialized version 8 without `preloadAudioData` do not preload (did).
    // 7: a .meta that names no importer imports with the oldest settings (compressed in memory).
    // 8: tracker modules (.mod, .xm, .s3m, .it) decode to stereo PCM at output_sample_rate and
    //    carry `is_tracker`.
    // 9: `platformSettingOverrides` resolves Unity 6000.0 canonical platform names (e.g. `iPhone`
    //    for `iOS`, `Nintendo Switch` for `Switch`, `Windows Store Apps` for `WSA`).
    // 10: write compact `AudioCacheHeader` in UAI2 cache entries for zero-PCM metadata reads.
    const VERSION: u32 = 10;

    fn cache_header(&self, output: &ImportedAudio) -> Option<Vec<u8>> {
        postcard::to_allocvec(&AudioCacheHeader::from_imported(output)).ok()
    }

    fn import(&self, source: &Path, bytes: &[u8], meta: &Value) -> Result<ImportedAudio> {
        let oldest = if self.guid_only_section {
            crate::new_meta::with_guid_only_section(
                meta,
                crate::new_meta::NewImporter::Audio,
                "AudioImporter",
            )
        } else {
            None
        };
        let settings = AudioSettings::read(oldest.as_ref().unwrap_or(meta), &self.build_target);
        if let Some(format) = source
            .extension()
            .and_then(|e| e.to_str())
            .and_then(crate::tracker::TrackerFormat::from_extension)
        {
            // Tracker modules render directly to stereo PCM at the mixer's output sample rate,
            // ignoring forceToMono, sampleRateOverride and compressionFormat (matches the Unity
            // 6000.0.71f1 Editor, tests/projects/audiotracker).
            let rate = if self.output_sample_rate == 0 {
                48_000
            } else {
                self.output_sample_rate
            };
            let decoded = crate::tracker::decode(bytes, Some(format), rate)
                .context("decoding tracker module")?;
            return Ok(ImportedAudio {
                name: asset_name(source),
                channels: decoded.channels,
                sample_rate: decoded.sample_rate,
                samples: decoded.samples,
                settings,
                is_tracker: true,
            });
        }
        let decoded = decode_source(source, bytes, false).context("decoding")?;
        let (channels, mut sample_rate, mut samples) =
            (decoded.channels, decoded.sample_rate, decoded.samples);
        let mut channels = channels;
        let mut converted = false;
        if settings.force_to_mono && channels > 1 {
            samples = downmix(&samples, channels as usize, settings.normalize);
            channels = 1;
            converted = true;
        }
        let target = settings.sample.sample_rate_override;
        if settings.sample.sample_rate_setting == 2 && target > 0 && target != sample_rate {
            samples = resample(&samples, channels as usize, sample_rate, target);
            sample_rate = target;
            converted = true;
        }
        if settings.sample.compression_format == PCM {
            if converted {
                quantize_pcm16(&mut samples);
            } else {
                store_pcm16(&mut samples, decoded.format);
            }
        }
        // ADPCM (FMOD's) keeps blocks of 64 frames: the clip is as long as its last block.
        if settings.sample.compression_format == 2 {
            let frames = samples.len() / channels.max(1) as usize;
            samples.resize(frames.div_ceil(64) * 64 * channels.max(1) as usize, 0.0);
        }
        Ok(ImportedAudio {
            name: asset_name(source),
            channels,
            sample_rate,
            samples,
            settings,
            is_tracker: false,
        })
    }

    fn options_key(&self) -> String {
        if self.guid_only_section {
            format!("{}+guid-only-section", self.build_target)
        } else {
            self.build_target.clone()
        }
    }

    fn source_key(&self, source: &Path) -> Result<String> {
        let is_tracker = source
            .extension()
            .and_then(|e| e.to_str())
            .and_then(crate::tracker::TrackerFormat::from_extension)
            .is_some();
        if is_tracker && self.output_sample_rate != 0 && self.output_sample_rate != 48_000 {
            return Ok(format!("rate={}", self.output_sample_rate));
        }
        Ok(String::new())
    }
}

/// Decodes the default audio track: `(channels, sample rate, interleaved samples)`.
pub fn decode(source: &Path, bytes: &[u8]) -> Result<(u16, u32, Vec<f32>)> {
    decode_packets(source, bytes, false)
}

/// Zero-copy [`MediaSource`] cursor over shared compressed bytes (`CompressedInMemory`).
struct ArcSliceCursor {
    data: Arc<[u8]>,
    pos: usize,
}

impl Read for ArcSliceCursor {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.data.len().saturating_sub(self.pos);
        let n = remaining.min(buf.len());
        if n > 0 {
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
        }
        Ok(n)
    }
}

impl Seek for ArcSliceCursor {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let len = self.data.len() as i128;
        let next: i128 = match pos {
            SeekFrom::Start(offset) => i128::from(offset),
            SeekFrom::End(offset) => len + i128::from(offset),
            SeekFrom::Current(offset) => (self.pos as i128) + i128::from(offset),
        };
        if next < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seek before start of audio slice",
            ));
        }
        self.pos = next.min(len) as usize;
        Ok(self.pos as u64)
    }
}

impl MediaSource for ArcSliceCursor {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.data.len() as u64)
    }
}

/// Backing storage for an on-demand [`AudioStreamDecoder`].
#[derive(Clone, Debug)]
pub enum AudioStreamBacking {
    /// `CompressedInMemory`: keeps only the raw compressed file bytes in RAM.
    Bytes {
        data: Arc<[u8]>,
        extension: Option<String>,
    },
    /// `Streaming`: keeps only the file path (0 resident audio bytes in RAM).
    File { path: PathBuf },
}

impl AudioStreamBacking {
    pub fn resident_bytes(&self) -> usize {
        match self {
            Self::Bytes { data, .. } => data.len(),
            Self::File { .. } => 0,
        }
    }

    fn open_media(&self) -> Result<(Box<dyn MediaSource>, Option<&str>)> {
        match self {
            Self::Bytes { data, extension } => Ok((
                Box::new(ArcSliceCursor {
                    data: data.clone(),
                    pos: 0,
                }),
                extension.as_deref(),
            )),
            Self::File { path } => {
                let file = std::fs::File::open(path)
                    .with_context(|| format!("opening streaming audio {}", path.display()))?;
                let ext = path.extension().and_then(|e| e.to_str());
                Ok((Box::new(file), ext))
            }
        }
    }
}

/// Returns `true` when an audio asset's importer settings can be streamed/decoded on the fly by
/// [`AudioStreamDecoder`] with identical output to [`AudioImporter::import`] (no whole-file
/// peak normalization, no sample-rate resampling, and not a tracker module).
pub fn can_stream_settings(
    settings: &AudioSettings,
    source_channels: usize,
    source_sample_rate: u32,
    is_tracker: bool,
) -> bool {
    if is_tracker {
        return false;
    }
    if settings.force_to_mono && source_channels > 1 && settings.normalize {
        return false;
    }
    let target = settings.sample.sample_rate_override;
    if settings.sample.sample_rate_setting == 2 && target > 0 && target != source_sample_rate {
        return false;
    }
    true
}

/// Sequential, seekable Symphonia decoder used for `CompressedInMemory` and `Streaming` clips so
/// playback decodes only a small ring buffer at a time instead of retaining full PCM in RAM.
pub struct AudioStreamDecoder {
    backing: AudioStreamBacking,
    force_to_mono: bool,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    start_ts: i64,
    seek_preroll_frames: usize,
    broken_container_seek: bool,
    source_channels: usize,
    sample_rate: u32,
    pending: Vec<f32>,
    pending_offset: usize,
    skip_frames: usize,
    packet_scratch: Vec<f32>,
    eof: bool,
}

impl AudioStreamDecoder {
    pub fn open(backing: AudioStreamBacking, force_to_mono: bool) -> Result<Self> {
        let (
            format,
            decoder,
            track_id,
            start_ts,
            seek_preroll_frames,
            broken_container_seek,
            channels,
            sample_rate,
        ) = Self::open_reader(&backing)?;
        let mut stream = Self {
            backing,
            force_to_mono,
            format,
            decoder,
            track_id,
            start_ts,
            seek_preroll_frames,
            broken_container_seek,
            source_channels: channels.unwrap_or(0),
            sample_rate: sample_rate.unwrap_or(0),
            pending: Vec::new(),
            pending_offset: 0,
            skip_frames: 0,
            packet_scratch: Vec::new(),
            eof: false,
        };
        if stream.source_channels == 0 || stream.sample_rate == 0 {
            stream.decode_next_packet();
            if stream.source_channels == 0 || stream.sample_rate == 0 {
                bail!("streaming audio missing channel layout or sample rate");
            }
        }
        Ok(stream)
    }

    #[allow(clippy::type_complexity)]
    fn open_reader(
        backing: &AudioStreamBacking,
    ) -> Result<(
        Box<dyn FormatReader>,
        Box<dyn AudioDecoder>,
        u32,
        i64,
        usize,
        bool,
        Option<usize>,
        Option<u32>,
    )> {
        let (media, ext) = backing.open_media()?;
        let mss = MediaSourceStream::new(media, Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = ext {
            hint.with_extension(ext);
        }
        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| anyhow!("unsupported audio container: {e}"))?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| anyhow!("no audio track"))?;
        let track_id = track.id;
        let start_ts = track.start_ts.get();
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| anyhow!("no audio codec parameters"))?
            .clone();
        // MPEG-1 Layer III allows a 511-byte bit reservoir, which at 32 kbps (~83 main_data
        // bytes/frame) spans up to 7 frames plus IMDCT/polyphase warmup; Symphonia's MPA demuxer
        // only backs up at most 4 reference frames on seek, so pre-roll 10 MPEG frames (11520
        // samples) on MP3 seeks to guarantee a primed reservoir and filterbank.
        let seek_preroll_frames = if params.codec == CODEC_ID_MP3 {
            10 * 1152
        } else {
            0
        };
        let channels = params.channels.as_ref().map(|c| c.count());
        let sample_rate = params.sample_rate;
        let non_sample_time_base = match (track.time_base, sample_rate) {
            (Some(tb), Some(sr)) => tb.numer.get() != 1 || tb.denom.get() != sr,
            _ => false,
        };
        // Symphonia 0.6.1's RIFF/WAV demuxer computes `seek_pos = data_start + actual_ts * block_size`,
        // which treats ADPCM block byte size as bytes-per-frame and seeks past EOF. Also fall back
        // to reopen+skip if a container uses a non-sample-rate time base.
        let broken_container_seek = non_sample_time_base
            || matches!(
                params.codec,
                CODEC_ID_ADPCM_IMA_WAV
                    | CODEC_ID_ADPCM_MS
                    | CODEC_ID_ADPCM_G722
                    | CODEC_ID_ADPCM_G726
                    | CODEC_ID_ADPCM_G726LE
                    | CODEC_ID_ADPCM_IMA_QT
            );
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|e| anyhow!("unsupported audio codec: {e}"))?;
        Ok((
            format,
            decoder,
            track_id,
            start_ts,
            seek_preroll_frames,
            broken_container_seek,
            channels,
            sample_rate,
        ))
    }

    fn reopen_from_start(&mut self) -> Result<()> {
        let (
            format,
            decoder,
            track_id,
            start_ts,
            seek_preroll_frames,
            broken_container_seek,
            channels,
            sample_rate,
        ) = Self::open_reader(&self.backing)?;
        self.format = format;
        self.decoder = decoder;
        self.track_id = track_id;
        self.start_ts = start_ts;
        self.seek_preroll_frames = seek_preroll_frames;
        self.broken_container_seek = broken_container_seek;
        if let Some(ch) = channels {
            self.source_channels = ch;
        }
        if let Some(rate) = sample_rate {
            self.sample_rate = rate;
        }
        self.pending.clear();
        self.pending_offset = 0;
        self.skip_frames = 0;
        self.eof = false;
        Ok(())
    }

    /// Effective output channel count (`1` when `force_to_mono` is active, else source channels).
    pub fn channels(&self) -> usize {
        if self.force_to_mono {
            1
        } else {
            self.source_channels.max(1)
        }
    }

    pub fn source_channels(&self) -> usize {
        self.source_channels.max(1)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Seeks to 0-based interleaved output frame `frame`.
    pub fn seek(&mut self, frame: usize) -> Result<()> {
        self.pending.clear();
        self.pending_offset = 0;
        self.skip_frames = 0;
        self.eof = false;
        if self.broken_container_seek {
            self.reopen_from_start()?;
            self.skip_frames = frame;
            return Ok(());
        }
        let target_ts = self
            .start_ts
            .saturating_add(i64::try_from(frame).unwrap_or(i64::MAX));
        let seek_ts = self.start_ts.saturating_add(
            i64::try_from(frame.saturating_sub(self.seek_preroll_frames)).unwrap_or(i64::MAX),
        );
        match self.format.seek(
            SeekMode::Accurate,
            SeekTo::Timestamp {
                ts: Timestamp::new(seek_ts),
                track_id: self.track_id,
            },
        ) {
            Ok(seeked) if seeked.actual_ts <= Timestamp::new(target_ts) => {
                self.decoder.reset();
                // Symphonia trims encoder delay (`ts < start_ts`) via `packet.trim_start` before
                // emitting decoded frames, so count post-trim frames from `max(actual_ts, start_ts)`.
                let post_trim_ts = seeked.actual_ts.get().max(self.start_ts);
                self.skip_frames = target_ts.saturating_sub(post_trim_ts) as usize;
                Ok(())
            }
            // Some containers (notably VBR MP3s without a Xing/VBRI header) estimate `num_frames`
            // from the first packet's bitrate and report `SeekErrorKind::OutOfRange` for valid
            // mid-file positions. Fall back to reopening from the start and skipping frames so
            // both valid seeks and true past-EOF seeks stay exact.
            _ => {
                self.reopen_from_start()?;
                self.skip_frames = frame;
                Ok(())
            }
        }
    }

    /// Decodes up to `out.len() / self.channels()` interleaved frames into `out`, returning the
    /// number of frames written (`0` indicates end-of-stream).
    pub fn read_frames(&mut self, out: &mut [f32]) -> usize {
        let out_ch = self.channels();
        let want_frames = out.len() / out_ch;
        if want_frames == 0 {
            return 0;
        }
        let mut written_frames = 0usize;
        while written_frames < want_frames {
            if self.pending_offset >= self.pending.len() {
                if self.eof || !self.decode_next_packet() {
                    break;
                }
            }
            let avail_samples = self.pending.len() - self.pending_offset;
            let avail_frames = avail_samples / out_ch;
            if avail_frames == 0 {
                self.pending.clear();
                self.pending_offset = 0;
                continue;
            }
            let take_frames = avail_frames.min(want_frames - written_frames);
            let take_samples = take_frames * out_ch;
            let dst_start = written_frames * out_ch;
            out[dst_start..dst_start + take_samples].copy_from_slice(
                &self.pending[self.pending_offset..self.pending_offset + take_samples],
            );
            self.pending_offset += take_samples;
            written_frames += take_frames;
        }
        written_frames
    }

    fn decode_next_packet(&mut self) -> bool {
        self.pending.clear();
        self.pending_offset = 0;
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => {
                    self.eof = true;
                    return false;
                }
                Err(SymphoniaError::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    self.eof = true;
                    return false;
                }
                Err(_) => {
                    self.eof = true;
                    return false;
                }
            };
            if packet.track_id != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(buffer) => {
                    let spec = buffer.spec();
                    let src_ch = spec.channels().count();
                    if src_ch == 0 {
                        continue;
                    }
                    if self.source_channels == 0 {
                        self.source_channels = src_ch;
                    } else if src_ch != self.source_channels {
                        self.skip_frames = self.skip_frames.saturating_sub(buffer.frames());
                        continue;
                    }
                    if self.sample_rate == 0 {
                        self.sample_rate = spec.rate();
                    }
                    buffer.copy_to_vec_interleaved(&mut self.packet_scratch);
                    let decoded_frames = self.packet_scratch.len() / src_ch;
                    if decoded_frames == 0 {
                        continue;
                    }
                    if self.skip_frames >= decoded_frames {
                        self.skip_frames -= decoded_frames;
                        continue;
                    }
                    let start_frame = self.skip_frames;
                    self.skip_frames = 0;
                    let slice = &self.packet_scratch[start_frame * src_ch..];
                    if self.force_to_mono && src_ch > 1 {
                        let inv = 1.0 / src_ch as f32;
                        self.pending.reserve(decoded_frames - start_frame);
                        for frame in slice.chunks_exact(src_ch) {
                            let sum: f32 = frame.iter().sum();
                            self.pending.push(sum * inv);
                        }
                    } else {
                        self.pending.extend_from_slice(slice);
                    }
                    if !self.pending.is_empty() {
                        return true;
                    }
                }
                Err(SymphoniaError::DecodeError(_)) => {
                    let dur = usize::try_from(packet.dur.get()).unwrap_or(usize::MAX);
                    self.skip_frames = self.skip_frames.saturating_sub(dur);
                    continue;
                }
                Err(_) => {
                    self.eof = true;
                    return false;
                }
            }
        }
    }
}

/// [`decode`]; `untrimmed` keeps the frames the container marks as encoder delay and padding
/// (an MPEG file's LAME tag), as a plain decoder outputs them.
pub fn decode_packets(
    source: &Path,
    bytes: &[u8],
    untrimmed: bool,
) -> Result<(u16, u32, Vec<f32>)> {
    let decoded = decode_source(source, bytes, untrimmed)?;
    Ok((decoded.channels, decoded.sample_rate, decoded.samples))
}

/// A decoded audio track.
struct Decoded {
    channels: u16,
    sample_rate: u32,
    /// Interleaved.
    samples: Vec<f32>,
    /// What the source's samples are, for a PCM source.
    format: Option<PcmSource>,
}

fn decode_source(source: &Path, bytes: &[u8], untrimmed: bool) -> Result<Decoded> {
    let cursor = std::io::Cursor::new(bytes.to_vec());
    let stream = MediaSourceStream::new(Box::new(cursor), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = source.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| anyhow!("unsupported audio container: {e}"))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| anyhow!("no audio track"))?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| anyhow!("no audio codec parameters"))?
        .clone();
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(|e| anyhow!("unsupported audio codec: {e}"))?;

    let mut channels = params.channels.as_ref().map(|c| c.count() as u16);
    let mut sample_rate = params.sample_rate;
    let mut samples: Vec<f32> = Vec::new();
    let mut chunk: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            // Some encoders leave a truncated last frame: keep what decoded.
            Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(e) => return Err(anyhow!("demuxing: {e}")),
        };
        if packet.track_id != track_id {
            continue;
        }
        let mut packet = packet;
        if untrimmed {
            packet.trim_start = Default::default();
            packet.trim_end = Default::default();
        }
        match decoder.decode(&packet) {
            Ok(buffer) => {
                let spec = buffer.spec();
                channels.get_or_insert(spec.channels().count() as u16);
                sample_rate.get_or_insert(spec.rate());
                buffer.copy_to_vec_interleaved(&mut chunk);
                samples.extend_from_slice(&chunk);
            }
            // A corrupt packet is skipped, as players do.
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(e) => return Err(anyhow!("decoding: {e}")),
        }
    }
    let (Some(channels), Some(sample_rate)) = (channels, sample_rate) else {
        bail!("no channel layout or sample rate");
    };
    if channels == 0 {
        bail!("no channels");
    }
    Ok(Decoded {
        channels,
        sample_rate,
        samples,
        format: PcmSource::of(params.codec),
    })
}

/// `AudioCompressionFormat.PCM`.
const PCM: i32 = 0;

/// Converted samples as a PCM import stores them: 16-bit, full scale 32767 truncated toward zero,
/// read back over 32768 (matches the Unity 6000.0.71f1 Editor, tests/projects/assetpostprocessors
/// Tone.wav forced to mono and normalized: every sample, the peak reading -32767/32768; downmixes
/// without normalization and resampled clips take the same rule, unmeasured).
pub fn quantize_pcm16(samples: &mut [f32]) {
    for s in samples {
        *s = (s.clamp(-1.0, 1.0) * 32767.0).trunc() / 32768.0;
    }
}

/// Unconverted samples as a PCM import stores them: 16-bit, read back over 32768. Integer samples
/// finer than 16 bits keep their top 16 bits (a 24-bit sample shifted right by 8, rounding toward
/// negative infinity), float samples take full scale 32767 truncated toward zero, as converted
/// samples do ([`quantize_pcm16`]); 8- and 16-bit samples are stored as they are (matches the
/// Unity 6000.0.71f1 Editor, tests/projects/assetpostprocessors Tone8, Tone24 and ToneFloat;
/// 32-bit integer and 64-bit float samples take the same rules, unmeasured). Compressed sources'
/// samples are left as decoded (unmeasured).
fn store_pcm16(samples: &mut [f32], format: Option<PcmSource>) {
    match format {
        Some(PcmSource::FineInteger) => {
            for s in samples {
                *s = (*s * 32768.0).floor().clamp(-32768.0, 32767.0) / 32768.0;
            }
        }
        Some(PcmSource::Float) => quantize_pcm16(samples),
        None => {}
    }
}

/// The samples of a PCM source finer than 16 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PcmSource {
    /// 24- or 32-bit integers.
    FineInteger,
    /// 32- or 64-bit floats.
    Float,
}

impl PcmSource {
    fn of(codec: AudioCodecId) -> Option<Self> {
        const FINE_INTEGER: &[AudioCodecId] = &[
            CODEC_ID_PCM_S24LE,
            CODEC_ID_PCM_S24LE_PLANAR,
            CODEC_ID_PCM_S24BE,
            CODEC_ID_PCM_S24BE_PLANAR,
            CODEC_ID_PCM_U24LE,
            CODEC_ID_PCM_U24LE_PLANAR,
            CODEC_ID_PCM_U24BE,
            CODEC_ID_PCM_U24BE_PLANAR,
            CODEC_ID_PCM_S32LE,
            CODEC_ID_PCM_S32LE_PLANAR,
            CODEC_ID_PCM_S32BE,
            CODEC_ID_PCM_S32BE_PLANAR,
            CODEC_ID_PCM_U32LE,
            CODEC_ID_PCM_U32LE_PLANAR,
            CODEC_ID_PCM_U32BE,
            CODEC_ID_PCM_U32BE_PLANAR,
        ];
        const FLOAT: &[AudioCodecId] = &[
            CODEC_ID_PCM_F32LE,
            CODEC_ID_PCM_F32LE_PLANAR,
            CODEC_ID_PCM_F32BE,
            CODEC_ID_PCM_F32BE_PLANAR,
            CODEC_ID_PCM_F64LE,
            CODEC_ID_PCM_F64LE_PLANAR,
            CODEC_ID_PCM_F64BE,
            CODEC_ID_PCM_F64BE_PLANAR,
        ];
        if FINE_INTEGER.contains(&codec) {
            Some(Self::FineInteger)
        } else if FLOAT.contains(&codec) {
            Some(Self::Float)
        } else {
            None
        }
    }
}

/// Averages the channels; with `normalize` the result is scaled so its peak is 1.
pub fn downmix(samples: &[f32], channels: usize, normalize: bool) -> Vec<f32> {
    let mut mono: Vec<f32> = samples
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();
    if normalize {
        let peak = mono.iter().fold(0f32, |m, s| m.max(s.abs()));
        if peak > 0.0 {
            let gain = 1.0 / peak;
            mono.iter_mut().for_each(|s| *s *= gain);
        }
    }
    mono
}

/// Converts interleaved samples to another rate (Catmull-Rom interpolation); the length becomes
/// `ceil(frames * to / from)`.
pub fn resample(samples: &[f32], channels: usize, from: u32, to: u32) -> Vec<f32> {
    let channels = channels.max(1);
    let frames = samples.len() / channels;
    if frames == 0 || from == 0 || to == 0 {
        return samples.to_vec();
    }
    let out_frames = (frames as u64 * to as u64).div_ceil(from as u64) as usize;
    let step = from as f64 / to as f64;
    let at = |i: isize, c: usize| -> f32 {
        let i = i.clamp(0, frames as isize - 1) as usize;
        samples[i * channels + c]
    };
    let mut out = Vec::with_capacity(out_frames * channels);
    for n in 0..out_frames {
        let x = n as f64 * step;
        let i = x.floor() as isize;
        let t = (x - i as f64) as f32;
        for c in 0..channels {
            let (p0, p1, p2, p3) = (at(i - 1, c), at(i, c), at(i + 1, c), at(i + 2, c));
            let a = -0.5 * p0 + 1.5 * p1 - 1.5 * p2 + 0.5 * p3;
            let b = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
            let d = -0.5 * p0 + 0.5 * p2;
            out.push(((a * t + b) * t + d) * t + p1);
        }
    }
    out
}

/// Serializes `Vec<f32>` as one little-endian byte string without intermediate copies on
/// little-endian hosts (much faster than a sequence or `ByteBuf` round-trip).
mod f32_bytes {
    use serde::{Deserializer, Serializer, de};
    use std::fmt;

    pub fn serialize<S: Serializer>(samples: &[f32], s: S) -> Result<S::Ok, S::Error> {
        #[cfg(target_endian = "little")]
        {
            let byte_len = samples.len().checked_mul(4).ok_or_else(|| {
                serde::ser::Error::custom("audio sample buffer byte length overflow")
            })?;
            // SAFETY: `samples` is a valid aligned slice of `f32` and `u8` has alignment 1;
            // on little-endian hosts its in-memory representation is little-endian IEEE 754.
            let bytes =
                unsafe { std::slice::from_raw_parts(samples.as_ptr().cast::<u8>(), byte_len) };
            serde_bytes::serialize(bytes, s)
        }
        #[cfg(not(target_endian = "little"))]
        {
            let mut bytes = Vec::with_capacity(samples.len() * 4);
            for v in samples {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            serde_bytes::serialize(&bytes, s)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<f32>, D::Error> {
        struct Visitor;

        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Vec<f32>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("little-endian f32 audio sample bytes")
            }

            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
                let count = bytes.len() / 4;
                #[cfg(target_endian = "little")]
                {
                    let mut out = Vec::<f32>::with_capacity(count);
                    // SAFETY: `out` has capacity for `count` `f32` values (`count * 4` bytes),
                    // `bytes` has at least `count * 4` initialized bytes, and the buffers do not
                    // overlap.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            bytes.as_ptr(),
                            out.as_mut_ptr().cast::<u8>(),
                            count * 4,
                        );
                        out.set_len(count);
                    }
                    Ok(out)
                }
                #[cfg(not(target_endian = "little"))]
                {
                    Ok(bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| f32::from_le_bytes(*c))
                        .collect())
                }
            }

            fn visit_byte_buf<E: de::Error>(self, bytes: Vec<u8>) -> Result<Self::Value, E> {
                self.visit_bytes(&bytes)
            }
        }

        d.deserialize_bytes(Visitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_pcm_mono_downmix_is_stored_as_16_bit_samples_with_its_peak_at_32767() {
        // Two stereo frames (-8000, -12000) and (-7224, -11752) of 32768: their means are -10000
        // and -9488, and normalized the first is the peak.
        let stereo = [-8000.0, -12000.0, -7224.0, -11752.0].map(|s: f32| s / 32768.0);
        let mut mono = super::downmix(&stereo, 2, true);
        super::quantize_pcm16(&mut mono);
        assert_eq!(mono, vec![-32767.0 / 32768.0, -31089.0 / 32768.0]);
        // Out of range samples clamp; fractions truncate toward zero; silence stays silent.
        let mut wide = vec![1.5, -2.0, 0.0, 0.99 / 32767.0, -1.99 / 32767.0];
        super::quantize_pcm16(&mut wide);
        assert_eq!(
            wide,
            vec![
                32767.0 / 32768.0,
                -32767.0 / 32768.0,
                0.0,
                0.0,
                -1.0 / 32768.0
            ]
        );
    }

    const META: &str = r#"fileFormatVersion: 2
guid: 95ae7d4f554d8b944a386dd2f0648975
AudioImporter:
  externalObjects: {}
  serializedVersion: 6
  defaultSettings:
    loadType: 0
    sampleRateSetting: 0
    sampleRateOverride: 44100
    compressionFormat: 1
    quality: 1
    conversionMode: 0
  platformSettingOverrides:
    7:
      loadType: 2
      sampleRateSetting: 2
      sampleRateOverride: 22050
      compressionFormat: 1
      quality: 0.5
      conversionMode: 0
  forceToMono: 1
  normalize: 0
  preloadAudioData: 0
  loadInBackground: 1
  ambisonic: 0
  3D: 1
"#;

    #[test]
    fn settings_of_the_current_version_without_preload_do_not_preload() {
        let current = "AudioImporter:\n  serializedVersion: 8\n  defaultSettings:\n    loadType: 0\n  forceToMono: 0\n";
        let s = AudioSettings::read(&unbound_yaml::parse_value(current).unwrap(), "Standalone");
        assert!(!s.sample.preload_audio_data);
        let older = "AudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n  forceToMono: 0\n";
        let s = AudioSettings::read(&unbound_yaml::parse_value(older).unwrap(), "Standalone");
        assert!(s.sample.preload_audio_data);
    }

    #[test]
    fn reads_settings() {
        let meta = unbound_yaml::parse_value(META).unwrap();
        let s = AudioSettings::read(&meta, "Standalone");
        assert!(s.force_to_mono && !s.normalize && s.load_in_background && !s.ambisonic);
        assert_eq!(s.sample.load_type, LoadType::DecompressOnLoad);
        assert_eq!(s.sample.compression_format, 1);
        assert!(!s.sample.preload_audio_data);
        let android = AudioSettings::read(&meta, "Android");
        assert_eq!(android.sample.load_type, LoadType::Streaming);
        assert_eq!(android.sample.sample_rate_override, 22050);
        assert_eq!(android.sample.quality, 0.5);
    }

    #[test]
    fn reads_string_keyed_platform_overrides_including_aliases() {
        let meta = unbound_yaml::parse_value(
            "AudioImporter:\n  serializedVersion: 8\n  defaultSettings:\n    loadType: 0\n    sampleRateOverride: 44100\n    compressionFormat: 1\n  platformSettingOverrides:\n    Android:\n      serializedVersion: 2\n      loadType: 2\n      sampleRateSetting: 2\n      sampleRateOverride: 22050\n      compressionFormat: 2\n      quality: 0.5\n      conversionMode: 1\n      preloadAudioData: 1\n    Nintendo Switch:\n      serializedVersion: 2\n      loadType: 1\n      sampleRateSetting: 2\n      sampleRateOverride: 32000\n      compressionFormat: 0\n      quality: 1\n      conversionMode: 0\n      preloadAudioData: 1\n    Windows Store Apps:\n      serializedVersion: 2\n      loadType: 2\n      sampleRateSetting: 2\n      sampleRateOverride: 24000\n      compressionFormat: 1\n      quality: 0.6\n      conversionMode: 0\n      preloadAudioData: 0\n    iPhone:\n      serializedVersion: 2\n      loadType: 1\n      sampleRateSetting: 1\n      sampleRateOverride: 48000\n      compressionFormat: 1\n      quality: 0.75\n      conversionMode: 0\n      preloadAudioData: 0\n",
        )
        .unwrap();
        let android = AudioSettings::read(&meta, "Android");
        assert_eq!(android.sample.load_type, LoadType::Streaming);
        assert_eq!(android.sample.sample_rate_override, 22050);
        assert_eq!(android.sample.compression_format, 2);
        assert!(android.sample.preload_audio_data);
        let ios = AudioSettings::read(&meta, "iOS");
        assert_eq!(ios.sample.load_type, LoadType::CompressedInMemory);
        assert_eq!(ios.sample.sample_rate_override, 48000);
        let iphone = AudioSettings::read(&meta, "iPhone");
        assert_eq!(iphone.sample.load_type, LoadType::CompressedInMemory);
        assert_eq!(iphone.sample.sample_rate_override, 48000);
        let switch = AudioSettings::read(&meta, "Switch");
        assert_eq!(switch.sample.load_type, LoadType::CompressedInMemory);
        assert_eq!(switch.sample.sample_rate_override, 32000);
        let wsa = AudioSettings::read(&meta, "WSA");
        assert_eq!(wsa.sample.load_type, LoadType::Streaming);
        assert_eq!(wsa.sample.sample_rate_override, 24000);
    }

    fn wav(channels: u16, rate: u32, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        wav_data(1, 16, channels, rate, &data)
    }

    /// A WAVE file of `bits`-bit samples in `data` (format 1: integer PCM, 3: IEEE float).
    fn wav_data(format: u16, bits: u16, channels: u16, rate: u32, data: &[u8]) -> Vec<u8> {
        let block = channels * bits / 8;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&format.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * block as u32).to_le_bytes());
        out.extend_from_slice(&block.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn unconverted_pcm_finer_than_16_bits_is_stored_as_16_bit_samples() {
        // tests/projects/assetpostprocessors Tone24.wav and ToneFloat.wav: their first samples
        // and what a PCM import gives back (in units of 2^-15).
        let ramp = |i: i32| ((i * 7919) % 20000) as f64 / 10000.0 - 1.0 + 1.0 / 3_000_000.0;
        let int24: Vec<u8> = (0..4)
            .flat_map(|i| {
                let q = (ramp(i) * 8_388_608.0) as i32;
                q.to_le_bytes()[..3].to_vec()
            })
            .collect();
        let float: Vec<u8> = (0..4)
            .flat_map(|i| (ramp(i) as f32).to_le_bytes())
            .collect();
        let pcm = unbound_yaml::parse_value(
            "AudioImporter:\n  defaultSettings:\n    loadType: 0\n    compressionFormat: 0\n",
        )
        .unwrap();
        let units = |samples: &[f32]| samples.iter().map(|s| s * 32768.0).collect::<Vec<_>>();
        let import = |bytes: &[u8], meta: &Value| {
            AudioImporter::default()
                .import(Path::new("a.wav"), bytes, meta)
                .unwrap()
                .samples
        };
        let bytes24 = wav_data(1, 24, 1, 22050, &int24);
        assert_eq!(
            units(&import(&bytes24, &pcm)),
            [-32768.0, -6820.0, 19129.0, -20458.0]
        );
        let bytes_float = wav_data(3, 32, 1, 22050, &float);
        assert_eq!(
            units(&import(&bytes_float, &pcm)),
            [-32766.0, -6818.0, 19129.0, -20456.0]
        );
        // 16-bit samples are stored as they are; another compression format keeps the decoded
        // samples whole.
        let bytes16 = wav(1, 22050, &[-32768, 1, 32767]);
        assert_eq!(units(&import(&bytes16, &pcm)), [-32768.0, 1.0, 32767.0]);
        let vorbis = Value::Null;
        assert_eq!(
            import(&bytes24, &vorbis)[1],
            (ramp(1) * 8_388_608.0) as i32 as f32 / 8_388_608.0
        );
    }

    #[test]
    fn decodes_wav_and_forces_mono() {
        let bytes = wav(2, 22050, &[16384, 0, -16384, 0, 8192, 8192]);
        let stereo = AudioImporter::default()
            .import(Path::new("a.wav"), &bytes, &Value::Null)
            .unwrap();
        assert_eq!((stereo.channels, stereo.sample_rate), (2, 22050));
        assert_eq!(stereo.frames(), 3);
        assert_eq!(stereo.samples[0], 0.5);

        let meta = unbound_yaml::parse_value("AudioImporter:\n  forceToMono: 1\n  normalize: 1\n")
            .unwrap();
        let mono = AudioImporter::default()
            .import(Path::new("a.wav"), &bytes, &meta)
            .unwrap();
        assert_eq!(mono.channels, 1);
        // (0.25, -0.25, 0.25) normalized by its peak.
        assert_eq!(mono.samples, [1.0, -1.0, 1.0]);
    }

    #[test]
    fn overridden_sample_rate_resamples() {
        let samples: Vec<i16> = (0..100).map(|i| (i * 100) as i16).collect();
        let bytes = wav(1, 44100, &samples);
        let meta = unbound_yaml::parse_value(
            "AudioImporter:\n  defaultSettings:\n    sampleRateSetting: 2\n    sampleRateOverride: 22050\n",
        )
        .unwrap();
        let clip = AudioImporter::default()
            .import(Path::new("a.wav"), &bytes, &meta)
            .unwrap();
        assert_eq!(clip.sample_rate, 22050);
        assert_eq!(clip.frames(), 50);
        // A ramp stays a ramp: every other source sample.
        assert!((clip.samples[10] - samples[20] as f32 / 32768.0).abs() < 1e-4);
    }

    #[test]
    fn samples_round_trip_through_postcard() {
        let bytes = wav(1, 8000, &[1, 2, 3]);
        let clip = AudioImporter::default()
            .import(Path::new("a.wav"), &bytes, &Value::Null)
            .unwrap();
        let encoded = postcard::to_allocvec(&clip).unwrap();
        let decoded: ImportedAudio = postcard::from_bytes(&encoded).unwrap();
        assert_eq!(decoded, clip);
    }

    #[test]
    fn f32_bytes_handles_empty_odd_and_large_buffers() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Wrap(#[serde(with = "super::f32_bytes")] Vec<f32>);

        for samples in [
            Vec::new(),
            vec![0.0_f32, -0.0, 1.0, -1.0, 0.12345678],
            (0..4097).map(|i| (i as f32 / 2048.0) - 1.0).collect(),
        ] {
            let original = Wrap(samples);
            let encoded = postcard::to_allocvec(&original).unwrap();
            let decoded: Wrap = postcard::from_bytes(&encoded).unwrap();
            assert_eq!(decoded.0.len(), original.0.len());
            for (a, b) in original.0.iter().zip(&decoded.0) {
                assert_eq!(a.to_bits(), b.to_bits());
            }
        }
    }

    #[test]
    fn tracker_imports_ignore_force_mono_and_sample_rate_override() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/audiotracker/Assets/Audio");
        let xm = std::fs::read(root.join("tone.xm")).unwrap();
        let meta = unbound_yaml::parse_value(
            "AudioImporter:\n  forceToMono: 1\n  normalize: 1\n  defaultSettings:\n    sampleRateSetting: 2\n    sampleRateOverride: 22050\n    compressionFormat: 2\n",
        )
        .unwrap();
        let clip = AudioImporter::default()
            .import(Path::new("tone.xm"), &xm, &meta)
            .unwrap();
        assert!(clip.is_tracker);
        assert_eq!((clip.channels, clip.sample_rate), (2, 48_000));
        assert_eq!(clip.frames(), 92_160);
        // Output sample rate follows the importer's configured mixer rate and affects only tracker
        // source_key values (not options_key or non-tracker assets like WAV).
        let mut at44 = AudioImporter::default();
        at44.output_sample_rate = 44_100;
        assert_eq!(at44.options_key(), AudioImporter::default().options_key());
        assert_eq!(
            at44.source_key(Path::new("tone.wav")).unwrap(),
            AudioImporter::default()
                .source_key(Path::new("tone.wav"))
                .unwrap()
        );
        assert_ne!(
            at44.source_key(Path::new("tone.xm")).unwrap(),
            AudioImporter::default()
                .source_key(Path::new("tone.xm"))
                .unwrap()
        );
        let clip44 = at44.import(Path::new("tone.xm"), &xm, &meta).unwrap();
        assert_eq!(
            (clip44.channels, clip44.sample_rate, clip44.frames()),
            (2, 44_100, 84_672)
        );
    }

    #[test]
    fn audio_stream_decoder_matches_full_decode_seeks_and_slashes_ram() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/networkcaching/Content/audio");

        for (file, check_ratio) in [
            ("stereo.ogg", true),
            ("tone.mp3", true),
            ("vbr.mp3", true),
            ("adpcm.wav", false),
        ] {
            let path = root.join(file);
            let raw: Arc<[u8]> = std::fs::read(&path).unwrap().into();
            let full = AudioImporter::default()
                .import(&path, &raw, &Value::Null)
                .unwrap();
            let ch = full.channels as usize;
            let frames = full.frames();
            assert!(frames > 1000, "{file}: expected >1000 frames, got {frames}");

            if check_ratio {
                let f32_bytes = full.samples.len() * std::mem::size_of::<f32>();
                let i16_bytes = full.samples.len() * std::mem::size_of::<i16>();
                assert!(
                    raw.len() * 5 <= f32_bytes && raw.len() * 4 <= i16_bytes,
                    "{file}: expected CompressedInMemory raw bytes ({}) <= 1/5 f32 ({f32_bytes}) and <= 1/4 PCM16 ({i16_bytes})",
                    raw.len()
                );
            }

            // 1. CompressedInMemory (`Bytes`) full sequential stream matches `AudioImporter::import`.
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_string);
            let bytes_backing = AudioStreamBacking::Bytes {
                data: raw.clone(),
                extension: ext,
            };
            assert_eq!(bytes_backing.resident_bytes(), raw.len());
            let mut dec = AudioStreamDecoder::open(bytes_backing, false).unwrap();
            assert_eq!(dec.channels(), ch);
            assert_eq!(dec.sample_rate(), full.sample_rate);
            let mut streamed = Vec::with_capacity(full.samples.len());
            let mut buf = vec![0.0f32; 512 * ch];
            loop {
                let got = dec.read_frames(&mut buf);
                if got == 0 {
                    break;
                }
                streamed.extend_from_slice(&buf[..got * ch]);
            }
            assert_eq!(streamed.len(), full.samples.len(), "{file} sample count");
            let max_diff = streamed
                .iter()
                .zip(&full.samples)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(
                max_diff < 1e-6,
                "{file}: sequential stream differed from full import by {max_diff}"
            );

            // 2. Seeking forward and rewinding to frame 0 matches full import (within codec
            //    overlap-add tolerance at arbitrary mid-file seek points).
            for target in [200, frames / 3, (frames * 2) / 3, 0] {
                dec.seek(target).unwrap();
                let check_frames = 512.min(frames - target);
                let mut slice = vec![0.0f32; check_frames * ch];
                let mut read = 0usize;
                while read < check_frames {
                    let got = dec.read_frames(&mut slice[read * ch..]);
                    if got == 0 {
                        break;
                    }
                    read += got;
                }
                assert_eq!(read, check_frames, "{file} seek({target}) read count");
                let expected = &full.samples[target * ch..(target + check_frames) * ch];
                // After a mid-file seek in MDCT codecs (Vorbis/MP3), the first packet's overlap
                // window warms up cleanly; verify RMS across the read window is tightly matched.
                let sum_sq: f64 = slice
                    .iter()
                    .zip(expected)
                    .map(|(&a, &b)| {
                        let d = (a - b) as f64;
                        d * d
                    })
                    .sum();
                let rms = (sum_sq / slice.len() as f64).sqrt();
                assert!(
                    rms < 0.02,
                    "{file}: seek({target}) RMS error {rms} too large"
                );
            }

            // 3. Streaming (`File`) retains 0 resident bytes and matches full import.
            let file_backing = AudioStreamBacking::File { path: path.clone() };
            assert_eq!(file_backing.resident_bytes(), 0);
            let mut file_dec = AudioStreamDecoder::open(file_backing, false).unwrap();
            let mut head = vec![0.0f32; 1024 * ch];
            let got = file_dec.read_frames(&mut head);
            assert_eq!(got, 1024);
            assert_eq!(&head, &full.samples[..1024 * ch]);
        }

        // 4. `force_to_mono` without normalize streams identical mono downmix on the fly.
        let ogg_path = root.join("stereo.ogg");
        let ogg_bytes: Arc<[u8]> = std::fs::read(&ogg_path).unwrap().into();
        let meta = unbound_yaml::parse_value("AudioImporter:\n  forceToMono: 1\n  normalize: 0\n")
            .unwrap();
        let mono_full = AudioImporter::default()
            .import(&ogg_path, &ogg_bytes, &meta)
            .unwrap();
        assert_eq!(mono_full.channels, 1);
        let mut mono_dec = AudioStreamDecoder::open(
            AudioStreamBacking::Bytes {
                data: ogg_bytes,
                extension: Some("ogg".into()),
            },
            true,
        )
        .unwrap();
        assert_eq!(mono_dec.channels(), 1);
        let mut mono_streamed = Vec::new();
        let mut buf = vec![0.0f32; 512];
        loop {
            let got = mono_dec.read_frames(&mut buf);
            if got == 0 {
                break;
            }
            mono_streamed.extend_from_slice(&buf[..got]);
        }
        assert_eq!(mono_streamed.len(), mono_full.samples.len());
        let max_mono_diff = mono_streamed
            .iter()
            .zip(&mono_full.samples)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_mono_diff < 1e-6, "mono stream diff {max_mono_diff}");
    }

    #[test]
    fn audio_cache_header_reads_metadata_without_decompressing_pcm() {
        let dir =
            std::env::temp_dir().join(format!("unbound-audio-header-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav_path = dir.join("clip.wav");
        let meta_path = dir.join("clip.wav.meta");
        let bytes = wav(2, 44_100, &[1000, -1000, 2000, -2000, 3000, -3000]);
        std::fs::write(&wav_path, &bytes).unwrap();
        std::fs::write(
            &meta_path,
            "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nAudioImporter:\n  serializedVersion: 8\n  defaultSettings:\n    loadType: 2\n    compressionFormat: 1\n    preloadAudioData: 0\n  ambisonic: 1\n",
        )
        .unwrap();

        let cache = crate::AssetCache::new(dir.join("cache"));
        let importer = AudioImporter::default();
        let imported = cache
            .get_or_import(&importer, &wav_path, &meta_path)
            .unwrap();
        let (_, header) = cache
            .get_header::<AudioImporter, AudioCacheHeader>(&importer, &wav_path, &meta_path)
            .unwrap();
        let header = header.expect("cached audio entry must contain AudioCacheHeader");
        assert_eq!(header, AudioCacheHeader::from_imported(&imported));
        assert_eq!(header.frames, 3);
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 44_100);
        assert_eq!(header.settings.sample.load_type, LoadType::Streaming);
        assert_eq!(header.settings.sample.compression_format, 1);
        assert!(!header.settings.sample.preload_audio_data);
        assert!(header.settings.ambisonic);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn arc_slice_cursor_seek_clamps_and_handles_large_offsets_without_truncation() {
        let mut cursor = ArcSliceCursor {
            data: Arc::from([1u8, 2, 3, 4, 5, 6, 7, 8]),
            pos: 0,
        };
        assert_eq!(cursor.seek(SeekFrom::Start(u64::MAX)).unwrap(), 8);
        assert_eq!(cursor.seek(SeekFrom::Start(3)).unwrap(), 3);
        assert_eq!(cursor.seek(SeekFrom::Current(i64::MAX)).unwrap(), 8);
        assert_eq!(cursor.seek(SeekFrom::End(-2)).unwrap(), 6);
        assert!(cursor.seek(SeekFrom::End(i64::MIN)).is_err());
        assert!(cursor.seek(SeekFrom::Current(-100)).is_err());
    }

    #[test]
    fn audio_stream_decoder_rejects_empty_and_corrupt_inputs() {
        let empty = AudioStreamBacking::Bytes {
            data: Arc::from([] as [u8; 0]),
            extension: Some("wav".into()),
        };
        assert!(AudioStreamDecoder::open(empty, false).is_err());

        let corrupt = AudioStreamBacking::Bytes {
            data: Arc::from(b"not-a-valid-audio-file".as_slice()),
            extension: Some("ogg".into()),
        };
        assert!(AudioStreamDecoder::open(corrupt, false).is_err());
    }
}
