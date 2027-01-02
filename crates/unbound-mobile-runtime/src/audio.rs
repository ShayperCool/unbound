//! Unified mobile audio runtime backed by the shared desktop `f32` [`unbound_audio::Engine`],
//! Symphonia + FSB5 clip decoding, lazy clip hydration, and C-ABI / JSON-RPC forwarding.
//!
//! Hardware output is provided via [`unbound_audio::DeviceOpener`]: Android registers `AAudio`
//! (`crates/unbound-android/src/audio.rs`) and iOS registers CoreAudio `AudioQueue`
//! (`crates/unbound-ios/src/audio.rs`). Both drive the full lock-free `f32` mixer with DSP
//! filters, reverb zones, windowed FFT `GetSpectrumData`, spatial rolloff curves, voice
//! virtualization, and `OnAudioFilterRead` callbacks.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::json;
use symphonia::core::{
    codecs::audio::{AudioDecoder, AudioDecoderOptions, well_known::CODEC_ID_VORBIS},
    errors::Error as SymphoniaError,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    units::Timestamp,
};

use unbound_assets::audio_stream::{AudioStreamBacking, AudioStreamDecoder, can_stream_params};
pub use unbound_audio::Vector3 as Vec3;
use unbound_audio::mixer::{CompressedClipSource, CompressedDecoder, PreparedClipPcm};
pub use unbound_audio::protocol::{
    AudioClipInfo, AudioFilterDescriptor, AudioFramePacket, AudioSourceCommand, AudioSourcePacket,
    AudioSourceState, AudioStatus, Callback as AudioCallback, command, frame_flags, source_flags,
    voice_state,
};
pub use unbound_audio::{AudioDevice, DeviceOpener, Engine, ProjectAudioSettings, RenderFn};
pub use unbound_bundle::audio_meta::PackedAudioMeta;

pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;
pub const DEFAULT_DSP_BUFFER_SIZE: u32 = 1024;
/// Threshold (in audio frames, ~10.4 s at 48 kHz) above which a `DecompressOnLoad` clip played
/// before full PCM is resident starts immediately via `CompressedClipSource` / `DecodeWorker`
/// instead of stalling the main thread with synchronous full-track decode. Full PCM is still
/// materialized on demand if script code calls `AudioClip.GetData` / `SetData`.
pub const LONG_DECOMPRESS_ON_LOAD_FRAMES: usize = 500_000;
/// Estimated decoded PCM16 size threshold (512 KiB, ~3.0 s stereo 44.1 kHz / ~2.7 s stereo 48 kHz)
/// above which compressed mobile `DecompressOnLoad` clips (e.g. OGG/Vorbis, MP3, ADPCM, FLAC)
/// route through `CompressedClipSource` instead of retaining full decoded PCM16 in RAM, keeping
/// short SFX on the instant-access PCM16 path.
pub const MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES: usize = 512 * 1024;

const MAX_PREFETCHED_PCM_ENTRIES: usize = 16;
const MAX_PREFETCHED_PCM_BYTES: usize = 8 * 1024 * 1024;
const AUDIO_PREFETCH_WORKERS: usize = 2;

/// Platform-specific hooks registered by `unbound-android` / `unbound-ios`.
#[derive(Clone, Copy)]
pub struct AudioPlatformHooks {
    pub resolve_project_clip: fn(&str) -> Option<PathBuf>,
    pub resolve_project_clip_meta: fn(&str) -> Option<PackedAudioMeta>,
    pub log_error: fn(&str),
    pub platform_tag: &'static str,
}

fn default_resolve_clip(_guid: &str) -> Option<PathBuf> {
    None
}

pub fn default_resolve_clip_meta(_guid: &str) -> Option<PackedAudioMeta> {
    None
}

fn default_log_error(msg: &str) {
    eprintln!("[Unbound] {msg}");
}

fn platform_hooks() -> &'static Mutex<AudioPlatformHooks> {
    static HOOKS: OnceLock<Mutex<AudioPlatformHooks>> = OnceLock::new();
    HOOKS.get_or_init(|| {
        Mutex::new(AudioPlatformHooks {
            resolve_project_clip: default_resolve_clip,
            resolve_project_clip_meta: default_resolve_clip_meta,
            log_error: default_log_error,
            platform_tag: "mobile",
        })
    })
}

/// Installs platform-specific audio clip resolution and error logging hooks.
pub fn set_platform_hooks(hooks: AudioPlatformHooks) {
    let mut slot = platform_hooks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = hooks;
}

fn current_hooks() -> AudioPlatformHooks {
    platform_hooks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .to_owned()
}

#[derive(Debug, Clone)]
enum LazyClipSource {
    Fsb5 {
        bytes: Arc<[u8]>,
        subsound: usize,
    },
    AssetGuid {
        guid: String,
        meta: Option<PackedAudioMeta>,
        frames: usize,
        channels: usize,
        frequency: u32,
    },
    CompressedBytes {
        data: Arc<[u8]>,
        extension: Option<String>,
    },
}

#[derive(Debug, Clone)]
struct BundleClipMeta {
    key: String,
    frames: i32,
    channels: i32,
    frequency: i32,
    ambisonic: i32,
}

/// Zero-copy seekable Symphonia [`MediaSource`] over a shared `Arc<[u8]>` buffer so
/// `ffi_decode_clip` probes, streams, and (for short clips) decodes without copying the payload.
struct ArcSliceSource {
    data: Arc<[u8]>,
    pos: usize,
}

impl ArcSliceSource {
    fn new(data: Arc<[u8]>) -> Self {
        Self { data, pos: 0 }
    }
}

impl Read for ArcSliceSource {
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

impl Seek for ArcSliceSource {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let len = self.data.len() as i128;
        let next = match pos {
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

impl MediaSource for ArcSliceSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.data.len() as u64)
    }
}

#[inline]
fn estimated_pcm16_bytes(frames: usize, channels: usize) -> u64 {
    (frames as u64)
        .saturating_mul(channels.max(1) as u64)
        .saturating_mul(std::mem::size_of::<i16>() as u64)
}

struct DecodedClip {
    frames: usize,
    channels: usize,
    frequency: u32,
    samples: Vec<f32>,
    lazy_source: Option<LazyClipSource>,
}

struct SymphoniaCompressedDecoder(AudioStreamDecoder);

impl CompressedDecoder for SymphoniaCompressedDecoder {
    fn seek(&mut self, frame: usize) -> Result<()> {
        self.0.seek(frame)
    }

    fn read_frames(&mut self, out: &mut [f32]) -> usize {
        self.0.read_frames(out)
    }
}

/// Vorbis-specific [`CompressedDecoder`] with MDCT overlap preroll and packet-timestamp seek
/// alignment: after `decoder.reset()`, the first Vorbis packet primes the MDCT overlap buffer and
/// emits 0 frames, so aligning against the first emitted packet's post-trim PTS (after a
/// 4096-frame preroll) makes mid-clip seeks and `GetData(offset)` sample-accurate against full
/// decode.
struct VorbisCompressedDecoder {
    backing: AudioStreamBacking,
    force_to_mono: bool,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    base_pts: i64,
    source_channels: usize,
    sample_rate: u32,
    pending: Vec<f32>,
    pending_offset: usize,
    skip_frames: usize,
    seek_target: Option<(usize, i64)>,
    packet_scratch: Vec<f32>,
    eof: bool,
}

impl VorbisCompressedDecoder {
    /// Two maximum-size Vorbis blocks (2 * 2048) guarantee a primed MDCT overlap window before
    /// reaching `target_ts`.
    const SEEK_PREROLL_FRAMES: usize = 4096;

    #[allow(clippy::type_complexity)]
    fn open_reader(
        backing: &AudioStreamBacking,
    ) -> Result<(
        Box<dyn FormatReader>,
        Box<dyn AudioDecoder>,
        u32,
        i64,
        usize,
        u32,
    )> {
        let (media, ext): (Box<dyn MediaSource>, Option<&str>) = match backing {
            AudioStreamBacking::Bytes { data, extension } => (
                Box::new(ArcSliceSource::new(Arc::clone(data))),
                extension.as_deref(),
            ),
            AudioStreamBacking::File { path } => {
                let file = std::fs::File::open(path)
                    .with_context(|| format!("opening streaming Vorbis {}", path.display()))?;
                (Box::new(file), path.extension().and_then(|e| e.to_str()))
            }
        };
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
            .map_err(|e| anyhow!("probing streaming Vorbis: {e}"))?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| anyhow!("no audio track in Vorbis stream"))?;
        let track_id = track.id;
        let start_ts = track.start_ts.get();
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| anyhow!("missing codec params in Vorbis stream"))?
            .clone();
        if params.codec != CODEC_ID_VORBIS {
            bail!("not a Vorbis stream");
        }
        let sample_rate = params
            .sample_rate
            .ok_or_else(|| anyhow!("missing sample rate in Vorbis stream"))?;
        if sample_rate == 0 {
            bail!("Vorbis stream has zero sample rate");
        }
        if let Some(tb) = track.time_base
            && (tb.numer.get() != 1 || tb.denom.get() != sample_rate)
        {
            bail!("non-sample-rate time_base in Vorbis stream");
        }
        let channels = params.channels.as_ref().map_or(0, |c| c.count());
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|e| anyhow!("creating Vorbis decoder: {e}"))?;
        Ok((format, decoder, track_id, start_ts, channels, sample_rate))
    }

    fn try_open(backing: AudioStreamBacking, force_to_mono: bool) -> Option<Self> {
        let (format, decoder, track_id, start_ts, source_channels, sample_rate) =
            Self::open_reader(&backing).ok()?;
        let mut stream = Self {
            backing,
            force_to_mono,
            format,
            decoder,
            track_id,
            base_pts: start_ts,
            source_channels,
            sample_rate,
            pending: Vec::new(),
            pending_offset: 0,
            skip_frames: 0,
            seek_target: None,
            packet_scratch: Vec::new(),
            eof: false,
        };
        // Decode the first non-empty packet up front so we capture the exact post-trim PTS of
        // output frame 0 (accounting for the initial Vorbis MDCT priming packet) while buffering
        // its samples in `pending` for zero wasted work when reading from frame 0.
        if let Some(first_pts) = stream.decode_next_packet_returning_pts() {
            stream.base_pts = first_pts;
        }
        if stream.source_channels == 0 || stream.sample_rate == 0 {
            return None;
        }
        Some(stream)
    }

    fn source_channels(&self) -> usize {
        self.source_channels.max(1)
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn out_channels(&self) -> usize {
        if self.force_to_mono {
            1
        } else {
            self.source_channels.max(1)
        }
    }

    fn reopen_from_start(&mut self) -> Result<()> {
        let (format, decoder, track_id, _start_ts, source_channels, sample_rate) =
            Self::open_reader(&self.backing)?;
        self.format = format;
        self.decoder = decoder;
        self.track_id = track_id;
        if source_channels > 0 {
            self.source_channels = source_channels;
        }
        if sample_rate > 0 {
            self.sample_rate = sample_rate;
        }
        self.pending.clear();
        self.pending_offset = 0;
        self.skip_frames = 0;
        self.seek_target = None;
        self.eof = false;
        Ok(())
    }

    fn seek_with_preroll(&mut self, frame: usize, preroll_frames: usize) -> Result<()> {
        self.pending.clear();
        self.pending_offset = 0;
        self.skip_frames = 0;
        self.seek_target = None;
        self.eof = false;
        if frame <= preroll_frames {
            self.reopen_from_start()?;
            self.skip_frames = frame;
            return Ok(());
        }
        let target_ts = self
            .base_pts
            .saturating_add(i64::try_from(frame).unwrap_or(i64::MAX));
        let seek_ts = self.base_pts.saturating_add(
            i64::try_from(frame.saturating_sub(preroll_frames)).unwrap_or(i64::MAX),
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
                self.seek_target = Some((frame, target_ts));
                Ok(())
            }
            _ => {
                self.reopen_from_start()?;
                self.skip_frames = frame;
                Ok(())
            }
        }
    }

    fn decode_next_packet(&mut self) -> bool {
        self.decode_next_packet_returning_pts().is_some()
    }

    fn decode_next_packet_returning_pts(&mut self) -> Option<i64> {
        self.pending.clear();
        self.pending_offset = 0;
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => {
                    self.eof = true;
                    return None;
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(SymphoniaError::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    self.eof = true;
                    return None;
                }
                Err(_) => {
                    self.eof = true;
                    return None;
                }
            };
            if packet.track_id != self.track_id {
                continue;
            }
            // Symphonia trims `packet.trim_start` encoder-delay frames from the front of the
            // decoded buffer while keeping `packet.pts` at the pre-trim packet start.
            let emitted_ts = packet
                .pts
                .get()
                .saturating_add(i64::try_from(packet.trim_start.get()).unwrap_or(0));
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
                        continue;
                    }
                    buffer.copy_to_vec_interleaved(&mut self.packet_scratch);
                    let decoded_frames = self.packet_scratch.len() / src_ch;
                    if decoded_frames == 0 {
                        continue;
                    }
                    if let Some((requested_frame, target_ts)) = self.seek_target.take() {
                        // First non-empty packet emitted after a Vorbis seek: `emitted_ts` is the
                        // exact frame PTS of its first output sample (post-MDCT prime & trim).
                        if emitted_ts > target_ts {
                            // Seek landed past `target_ts` (e.g. MDCT priming packet bridged over
                            // `target_ts`); fall back to reopening from frame 0 and skipping.
                            if self.reopen_from_start().is_ok() {
                                self.skip_frames = requested_frame;
                                continue;
                            }
                            self.eof = true;
                            return None;
                        }
                        self.skip_frames = usize::try_from(target_ts - emitted_ts).unwrap_or(0);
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
                        return Some(emitted_ts);
                    }
                }
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(_) => {
                    self.eof = true;
                    return None;
                }
            }
        }
    }
}

impl CompressedDecoder for VorbisCompressedDecoder {
    fn seek(&mut self, frame: usize) -> Result<()> {
        self.seek_with_preroll(frame, Self::SEEK_PREROLL_FRAMES)
    }

    fn read_frames(&mut self, out: &mut [f32]) -> usize {
        let out_ch = self.out_channels();
        let want_frames = out.len() / out_ch;
        if want_frames == 0 {
            return 0;
        }
        let mut written_frames = 0usize;
        while written_frames < want_frames {
            if self.pending_offset >= self.pending.len() && (self.eof || !self.decode_next_packet())
            {
                break;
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
}

struct SymphoniaCompressedSource {
    backing: AudioStreamBacking,
    force_to_mono: bool,
    use_vorbis_decoder: bool,
}

impl CompressedClipSource for SymphoniaCompressedSource {
    fn resident_bytes(&self) -> usize {
        self.backing.resident_bytes()
    }

    fn open_decoder(&self) -> Result<Box<dyn CompressedDecoder>> {
        if self.use_vorbis_decoder
            && let Some(vorbis) =
                VorbisCompressedDecoder::try_open(self.backing.clone(), self.force_to_mono)
        {
            return Ok(Box::new(vorbis));
        }
        let dec = AudioStreamDecoder::open(self.backing.clone(), self.force_to_mono)?;
        Ok(Box::new(SymphoniaCompressedDecoder(dec)))
    }
}

#[derive(Clone)]
enum Fsb5Backing {
    Bytes { data: Arc<[u8]>, subsound: usize },
    File { path: PathBuf, subsound: usize },
}

struct Fsb5CompressedDecoder {
    inner: unbound_bundle::fsb5::Fsb5StreamDecoder,
    force_to_mono: bool,
    scratch: Vec<f32>,
}

impl CompressedDecoder for Fsb5CompressedDecoder {
    fn seek(&mut self, frame: usize) -> Result<()> {
        self.inner.seek(frame)
    }

    fn read_frames(&mut self, out: &mut [f32]) -> usize {
        let src_ch = self.inner.channels();
        if !self.force_to_mono || src_ch <= 1 {
            return self.inner.read_frames(out);
        }
        let want_frames = out.len();
        if want_frames == 0 {
            return 0;
        }
        let need_samples = want_frames * src_ch;
        if self.scratch.len() < need_samples {
            self.scratch.resize(need_samples, 0.0);
        }
        let got = self.inner.read_frames(&mut self.scratch[..need_samples]);
        let inv = 1.0 / src_ch as f32;
        for f in 0..got {
            let base = f * src_ch;
            let mut sum = 0.0f32;
            for c in 0..src_ch {
                sum += self.scratch[base + c];
            }
            out[f] = sum * inv;
        }
        got
    }
}

struct Fsb5CompressedSource {
    backing: Fsb5Backing,
    force_to_mono: bool,
}

impl CompressedClipSource for Fsb5CompressedSource {
    fn resident_bytes(&self) -> usize {
        match &self.backing {
            Fsb5Backing::Bytes { data, .. } => data.len(),
            Fsb5Backing::File { .. } => 0,
        }
    }

    fn open_decoder(&self) -> Result<Box<dyn CompressedDecoder>> {
        let (bytes, subsound) = match &self.backing {
            Fsb5Backing::Bytes { data, subsound } => (Arc::clone(data), *subsound),
            Fsb5Backing::File { path, subsound } => {
                let raw: Arc<[u8]> = std::fs::read(path)
                    .with_context(|| format!("reading FSB5 stream {}", path.display()))?
                    .into();
                (raw, *subsound)
            }
        };
        let inner = unbound_bundle::fsb5::open_stream(bytes, subsound)?;
        Ok(Box::new(Fsb5CompressedDecoder {
            inner,
            force_to_mono: self.force_to_mono,
            scratch: Vec::new(),
        }))
    }
}

fn should_stream_fsb5(
    frames: usize,
    channels: usize,
    encoded_len: u64,
    load_type: i32,
    allow_long_decompress_on_load: bool,
) -> bool {
    let pcm16_bytes = estimated_pcm16_bytes(frames, channels);
    match load_type {
        2 => true,
        1 => encoded_len > 0 && (pcm16_bytes == 0 || encoded_len < pcm16_bytes),
        0 if allow_long_decompress_on_load => {
            let long_by_frames = frames > LONG_DECOMPRESS_ON_LOAD_FRAMES;
            let over_mobile_pcm_threshold =
                pcm16_bytes > MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES as u64;
            long_by_frames
                || (over_mobile_pcm_threshold && encoded_len > 0 && encoded_len < pcm16_bytes)
        }
        _ => false,
    }
}

fn try_open_fsb5_compressed_bytes(
    data: Arc<[u8]>,
    subsound: usize,
) -> Option<Arc<dyn CompressedClipSource>> {
    let sound = unbound_bundle::fsb5::probe(&data, subsound).ok()?;
    if !should_stream_fsb5(sound.frames, sound.channels, data.len() as u64, 0, true) {
        return None;
    }
    Some(Arc::new(Fsb5CompressedSource {
        backing: Fsb5Backing::Bytes { data, subsound },
        force_to_mono: false,
    }))
}

fn probe_compressed_decoder_params(
    backing: &AudioStreamBacking,
    force_to_mono: bool,
) -> Option<(bool, usize, usize, u32)> {
    if let Some(vorbis) = VorbisCompressedDecoder::try_open(backing.clone(), force_to_mono) {
        return Some((
            true,
            vorbis.source_channels(),
            vorbis.out_channels(),
            vorbis.sample_rate(),
        ));
    }
    let dec = AudioStreamDecoder::open(backing.clone(), force_to_mono).ok()?;
    Some((
        false,
        dec.source_channels(),
        dec.channels(),
        dec.sample_rate(),
    ))
}

struct PrefetchedClipPcm {
    pcm: PreparedClipPcm,
    bytes: usize,
}

#[derive(Default)]
struct AudioPrefetchState {
    inflight: HashSet<u64>,
    generations: HashMap<u64, u64>,
    guid_inflight: HashSet<String>,
    prefetched_pcm: HashMap<String, PrefetchedClipPcm>,
    prefetched_order: VecDeque<String>,
    prefetched_bytes: usize,
}

type PrefetchJob = Box<dyn FnOnce() + Send + 'static>;

struct AudioPrefetchPool {
    queue: Arc<(Mutex<VecDeque<PrefetchJob>>, Condvar)>,
    started: AtomicBool,
}

impl AudioPrefetchPool {
    fn new() -> Self {
        Self {
            queue: Arc::new((Mutex::new(VecDeque::new()), Condvar::new())),
            started: AtomicBool::new(false),
        }
    }

    fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        if !self.started.swap(true, Ordering::AcqRel) {
            for idx in 0..AUDIO_PREFETCH_WORKERS {
                let q = Arc::clone(&self.queue);
                let _ = std::thread::Builder::new()
                    .name(format!("unbound-audio-prefetch-{idx}"))
                    .spawn(move || {
                        loop {
                            let task = {
                                let (lock, cv) = &*q;
                                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                                while guard.is_empty() {
                                    guard = cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                                }
                                guard.pop_front()
                            };
                            if let Some(task) = task {
                                task();
                            }
                        }
                    });
            }
        }
        let (lock, cv) = &*self.queue;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.push_back(Box::new(job));
        cv.notify_one();
    }
}

struct MobileAudioRuntime {
    engine: Engine,
    lazy_sources: Mutex<HashMap<u64, LazyClipSource>>,
    bundle_meta: Mutex<HashMap<u64, BundleClipMeta>>,
    source_meta: Mutex<HashMap<u64, (u64, bool)>>,
    prefetch_state: Mutex<AudioPrefetchState>,
    prefetch_pool: AudioPrefetchPool,
}

impl MobileAudioRuntime {
    fn new() -> Self {
        Self {
            engine: Engine::new(ProjectAudioSettings::default(), false),
            lazy_sources: Mutex::new(HashMap::new()),
            bundle_meta: Mutex::new(HashMap::new()),
            source_meta: Mutex::new(HashMap::new()),
            prefetch_state: Mutex::new(AudioPrefetchState::default()),
            prefetch_pool: AudioPrefetchPool::new(),
        }
    }
}

/// Removes a matching `LazyClipSource::Fsb5` entry and returns it so callers holding
/// `prefetch_state` can drop the buffer AFTER releasing all runtime locks.
fn take_matching_lazy_fsb5(
    rt: &MobileAudioRuntime,
    handle: u64,
    decoded_bytes: &Arc<[u8]>,
) -> Option<LazyClipSource> {
    let mut map = rt.lazy_sources.lock().unwrap_or_else(|e| e.into_inner());
    match map.get(&handle) {
        Some(LazyClipSource::Fsb5 { bytes, .. }) if Arc::ptr_eq(bytes, decoded_bytes) => {
            map.remove(&handle)
        }
        _ => None,
    }
}

/// Removes a matching `LazyClipSource::CompressedBytes` entry and returns it so callers holding
/// `prefetch_state` can drop the buffer AFTER releasing all runtime locks.
fn take_matching_lazy_compressed_bytes(
    rt: &MobileAudioRuntime,
    handle: u64,
    decoded_bytes: &Arc<[u8]>,
) -> Option<LazyClipSource> {
    let mut map = rt.lazy_sources.lock().unwrap_or_else(|e| e.into_inner());
    match map.get(&handle) {
        Some(LazyClipSource::CompressedBytes { data, .. }) if Arc::ptr_eq(data, decoded_bytes) => {
            map.remove(&handle)
        }
        _ => None,
    }
}

fn prepared_pcm_bytes(pcm: &PreparedClipPcm) -> usize {
    match pcm {
        PreparedClipPcm::Empty => 0,
        PreparedClipPcm::F32(v) => v.len() * std::mem::size_of::<f32>(),
        PreparedClipPcm::I16(v) => v.len() * std::mem::size_of::<i16>(),
    }
}

fn runtime() -> &'static MobileAudioRuntime {
    static RUNTIME: OnceLock<MobileAudioRuntime> = OnceLock::new();
    RUNTIME.get_or_init(MobileAudioRuntime::new)
}

/// Returns a reference to the shared mobile [`unbound_audio::Engine`].
pub fn engine() -> &'static Engine {
    &runtime().engine
}

/// Installs the platform [`DeviceOpener`] (`AAudio` on Android, `AudioQueue` on iOS) and opens
/// the hardware output stream on the shared `f32` [`Engine`]. Returns `true` if a live hardware
/// device is active.
pub fn init_device_with_opener(opener: Arc<dyn DeviceOpener>) -> bool {
    unbound_audio::set_device_opener(opener);
    runtime().engine.open_device_if_needed()
}

/// Returns whether a hardware audio output stream is currently active.
pub fn has_device() -> bool {
    runtime().engine.has_device()
}

/// Pauses hardware output (called when Android/iOS backgrounds or interrupts the app).
pub fn pause_device() {
    runtime().engine.pause_device();
}

/// Resumes (or reopens if disconnected) hardware output.
pub fn resume_device() -> bool {
    runtime().engine.resume_device()
}

/// Stops and closes hardware output on application shutdown.
pub fn shutdown_device() {
    runtime().engine.shutdown_device();
}

// ============================================================================
// Clip decoding: Symphonia (WAV/OGG/MP3/FLAC/AIFF) + AssetBundle FSB5 -> f32
// ============================================================================

fn probe_with_symphonia_source(
    source: Box<dyn MediaSource>,
    ext_hint: Option<&str>,
) -> Result<DecodedClip> {
    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = ext_hint {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| anyhow!("probing audio container: {e}"))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| anyhow!("no audio track found"))?;
    let track_id = track.id;
    let header_frames = track.num_frames.and_then(|n| usize::try_from(n).ok());
    let codec_params = track
        .codec_params
        .as_ref()
        .and_then(|cp| cp.audio())
        .ok_or_else(|| anyhow!("audio track missing codec parameters"))?
        .clone();
    let mut sample_rate = codec_params.sample_rate;
    let mut channels = codec_params.channels.as_ref().map(|c| c.count());

    // Validate codec support up front so unsupported codecs in recognized containers fail loudly
    // at probe/import time rather than silently deferring errors until first playback.
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&codec_params, &AudioDecoderOptions::default())
        .map_err(|e| anyhow!("creating audio decoder: {e}"))?;

    // Fast path: container header already provides channels, sample rate, and frame count
    // (WAV, FLAC, AIFF, seekable Ogg Vorbis, CBR/Xing MP3), so zero packets need decoding.
    if let (Some(ch), Some(rate), Some(frames)) = (channels, sample_rate, header_frames)
        && ch > 0
        && rate > 0
        && frames > 0
    {
        return Ok(DecodedClip {
            frames,
            channels: ch,
            frequency: rate,
            samples: Vec::new(),
            lazy_source: None,
        });
    }

    // Fallback for containers lacking header frame counts (e.g. VBR MP3 without Xing header):
    // count decoded frames packet-by-packet while discarding each buffer immediately so retained
    // PCM stays 0 bytes and peak memory is a single packet.
    let mut frames = 0usize;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(SymphoniaError::IoError(ref e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(err) => return Err(anyhow!("reading audio packet: {err}")),
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(err) => return Err(anyhow!("decoding audio packet: {err}")),
        };
        let spec = decoded.spec();
        channels.get_or_insert(spec.channels().count());
        sample_rate.get_or_insert(spec.rate());
        frames = frames.saturating_add(decoded.frames());
    }
    let (Some(channels), Some(sample_rate)) = (channels, sample_rate) else {
        bail!("probed audio clip missing channels or sample rate");
    };
    if channels == 0 || sample_rate == 0 {
        bail!("probed audio clip has zero channels or sample rate");
    }
    Ok(DecodedClip {
        frames,
        channels,
        frequency: sample_rate,
        samples: Vec::new(),
        lazy_source: None,
    })
}

fn decode_with_symphonia_source(
    source: Box<dyn MediaSource>,
    ext_hint: Option<&str>,
) -> Result<DecodedClip> {
    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = ext_hint {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| anyhow!("probing audio container: {e}"))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| anyhow!("no audio track found"))?;
    let track_id = track.id;
    let codec_params = track
        .codec_params
        .as_ref()
        .and_then(|cp| cp.audio())
        .ok_or_else(|| anyhow!("audio track missing codec parameters"))?
        .clone();
    let mut sample_rate = codec_params.sample_rate;
    let mut channels = codec_params.channels.as_ref().map(|c| c.count());
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&codec_params, &AudioDecoderOptions::default())
        .map_err(|e| anyhow!("creating audio decoder: {e}"))?;

    let mut samples: Vec<f32> = Vec::new();
    let mut chunk: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(SymphoniaError::IoError(ref e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(err) => return Err(anyhow!("reading audio packet: {err}")),
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(err) => return Err(anyhow!("decoding audio packet: {err}")),
        };
        let spec = decoded.spec();
        channels.get_or_insert(spec.channels().count());
        sample_rate.get_or_insert(spec.rate());
        decoded.copy_to_vec_interleaved(&mut chunk);
        samples.extend_from_slice(&chunk);
    }
    let (Some(channels), Some(sample_rate)) = (channels, sample_rate) else {
        bail!("decoded audio clip missing channels or sample rate");
    };
    if channels == 0 {
        bail!("decoded audio clip has zero channels");
    }
    let frames = samples.len() / channels;
    samples.truncate(frames * channels);
    Ok(DecodedClip {
        frames,
        channels,
        frequency: sample_rate,
        samples,
        lazy_source: None,
    })
}

fn parse_bundle_clip_key(key: &str) -> Result<(u64, &str, usize, usize, usize)> {
    let stripped = key
        .strip_prefix("bundle:")
        .context("not a bundle audio clip key")?;
    let without_tag = stripped.strip_suffix("#ambisonic").unwrap_or(stripped);
    let (id_str, rest) = without_tag
        .split_once('/')
        .context("malformed bundle audio key (missing '/')")?;
    let bundle_id: u64 = id_str.parse().context("invalid bundle id in audio key")?;
    let (rest, subsound_str) = rest
        .rsplit_once(':')
        .context("malformed bundle audio key (missing subsound)")?;
    let (rest, size_str) = rest
        .rsplit_once(':')
        .context("malformed bundle audio key (missing size)")?;
    let (stream_name, offset_str) = rest
        .rsplit_once(':')
        .context("malformed bundle audio key (missing offset)")?;
    let offset: usize = offset_str.parse().context("invalid stream offset")?;
    let size: usize = size_str.parse().context("invalid stream size")?;
    let subsound: usize = subsound_str.parse().context("invalid subsound index")?;
    Ok((bundle_id, stream_name, offset, size, subsound))
}

fn probe_bundle_clip(key: &str) -> Result<DecodedClip> {
    let (bundle_id, stream_name, offset, size, subsound) = parse_bundle_clip_key(key)?;
    let fsb_bytes = crate::bundles::read_stream_slice(bundle_id, stream_name, offset, size)?;
    let sound = unbound_bundle::fsb5::probe(&fsb_bytes, subsound)
        .with_context(|| format!("probing FSB5 clip from {stream_name}@{offset}+{size}"))?;
    Ok(DecodedClip {
        frames: sound.frames,
        channels: sound.channels,
        frequency: sound.rate,
        samples: Vec::new(),
        lazy_source: Some(LazyClipSource::Fsb5 {
            bytes: Arc::from(fsb_bytes),
            subsound,
        }),
    })
}

fn decode_bundle_clip_direct(key: &str) -> Result<DecodedClip> {
    let (bundle_id, stream_name, offset, size, subsound) = parse_bundle_clip_key(key)?;
    let fsb_bytes = crate::bundles::read_stream_slice(bundle_id, stream_name, offset, size)?;
    decode_fsb5_bytes(&fsb_bytes, subsound)
}

fn is_bundle_clip_available(key: &str) -> bool {
    let Ok((bundle_id, stream_name, offset, _size, _subsound)) = parse_bundle_clip_key(key) else {
        return false;
    };
    crate::bundles::read_stream_slice(bundle_id, stream_name, offset, 0).is_ok()
}

static LOGGED_FIRST_DECODE: AtomicBool = AtomicBool::new(false);
static LOGGED_FIRST_PLAY: AtomicBool = AtomicBool::new(false);

fn decode_fsb5_bytes(fsb_bytes: &[u8], subsound: usize) -> Result<DecodedClip> {
    let decoded = unbound_bundle::fsb5::decode(fsb_bytes, subsound)
        .with_context(|| format!("decoding FSB5 subsound {subsound}"))?;
    let frames = if decoded.channels > 0 {
        decoded.samples.len() / decoded.channels
    } else {
        0
    };
    if !LOGGED_FIRST_DECODE.swap(true, Ordering::Relaxed) {
        let tag = current_hooks().platform_tag;
        eprintln!(
            "[Unbound] Decoded first {tag} f32 audio clip (FSB5): frames={frames} ch={} rate={} Hz",
            decoded.channels, decoded.rate
        );
    }
    Ok(DecodedClip {
        frames,
        channels: decoded.channels,
        frequency: decoded.rate,
        samples: decoded.samples,
        lazy_source: None,
    })
}

fn open_project_clip_file(guid: &str) -> Result<(std::fs::File, PathBuf, Option<String>, bool)> {
    let hooks = current_hooks();
    let path = (hooks.resolve_project_clip)(guid).with_context(|| {
        format!(
            "audio asset guid '{guid}' not found in {} pack",
            hooks.platform_tag
        )
    })?;
    let ext = Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let mut file = std::fs::File::open(&path)
        .with_context(|| format!("opening packed audio file {}", path.display()))?;
    let mut magic = [0u8; 4];
    let is_fsb5 = file.read_exact(&mut magic).is_ok() && &magic == b"FSB5";
    file.seek(SeekFrom::Start(0))
        .with_context(|| format!("seeking packed audio file {}", path.display()))?;
    Ok((file, path, ext, is_fsb5))
}

fn probe_project_clip_by_guid(guid: &str, meta: Option<PackedAudioMeta>) -> Result<DecodedClip> {
    let (mut file, path, ext, is_fsb5) = open_project_clip_file(guid)?;
    let mut clip = if is_fsb5 {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .with_context(|| format!("reading packed FSB5 audio file {}", path.display()))?;
        let sound = unbound_bundle::fsb5::probe(&bytes, 0)
            .with_context(|| format!("probing packed FSB5 audio {}", path.display()))?;
        DecodedClip {
            frames: sound.frames,
            channels: sound.channels,
            frequency: sound.rate,
            samples: Vec::new(),
            lazy_source: None,
        }
    } else {
        probe_with_symphonia_source(Box::new(file), ext.as_deref())?
    };
    if let Some(m) = meta.as_ref() {
        if m.force_to_mono && clip.channels > 1 {
            clip.channels = 1;
        }
        if m.sample_rate_setting == 2
            && m.sample_rate_override > 0
            && clip.frequency > 0
            && m.sample_rate_override as u32 != clip.frequency
        {
            let target = m.sample_rate_override as u32;
            clip.frames =
                (clip.frames as u64 * target as u64).div_ceil(clip.frequency as u64) as usize;
            clip.frequency = target;
        }
    }
    clip.lazy_source = Some(LazyClipSource::AssetGuid {
        guid: guid.to_string(),
        meta,
        frames: clip.frames,
        channels: clip.channels,
        frequency: clip.frequency,
    });
    Ok(clip)
}

fn apply_meta_postprocess(clip: &mut DecodedClip, meta: Option<&PackedAudioMeta>) {
    let Some(meta) = meta else {
        return;
    };
    if meta.force_to_mono && clip.channels > 1 {
        clip.samples =
            unbound_assets::audio_stream::downmix(&clip.samples, clip.channels, meta.normalize);
        clip.channels = 1;
        clip.frames = clip.samples.len();
    }
    if meta.sample_rate_setting == 2
        && meta.sample_rate_override > 0
        && clip.frequency > 0
        && meta.sample_rate_override as u32 != clip.frequency
    {
        let target = meta.sample_rate_override as u32;
        clip.samples = unbound_assets::audio_stream::resample(
            &clip.samples,
            clip.channels,
            clip.frequency,
            target,
        );
        clip.frequency = target;
        clip.frames = clip.samples.len() / clip.channels.max(1);
    }
}

fn decode_project_clip_by_guid(guid: &str, meta: Option<&PackedAudioMeta>) -> Result<DecodedClip> {
    let hooks = current_hooks();
    let (mut file, path, ext, is_fsb5) = open_project_clip_file(guid)?;
    let mut clip = if is_fsb5 {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .with_context(|| format!("reading packed FSB5 audio file {}", path.display()))?;
        decode_fsb5_bytes(&bytes, 0)?
    } else {
        decode_with_symphonia_source(Box::new(file), ext.as_deref())?
    };
    apply_meta_postprocess(&mut clip, meta);
    if !LOGGED_FIRST_DECODE.swap(true, Ordering::Relaxed) {
        eprintln!(
            "[Unbound] Decoded first {} f32 audio clip (project): frames={} ch={} rate={} Hz",
            hooks.platform_tag, clip.frames, clip.channels, clip.frequency
        );
    }
    clip.lazy_source = Some(LazyClipSource::AssetGuid {
        guid: guid.to_string(),
        meta: meta.cloned(),
        frames: clip.frames,
        channels: clip.channels,
        frequency: clip.frequency,
    });
    Ok(clip)
}

fn is_file_fsb5(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).is_ok() && &magic == b"FSB5"
}

/// Attempts to attach a lock-free streaming/compressed `CompressedClipSource` backed by
/// `unbound_assets::audio_stream::AudioStreamDecoder` + `unbound_audio`'s `DecodeWorker`.
///
/// Eligible cases:
/// - `load_type == 2` (`Streaming`): file-backed (`0` resident PCM bytes, `< 1 ms` `Play()`).
/// - `load_type == 1` (`CompressedInMemory`): compact encoded bytes in RAM when smaller than PCM16.
/// - `load_type == 0` (`DecompressOnLoad`) when `allow_long_decompress_on_load` and either:
///   - `expected_frames > LONG_DECOMPRESS_ON_LOAD_FRAMES` (any streamable format), OR
///   - estimated decoded PCM16 exceeds `MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES` (512 KiB) and the
///     on-disk asset is compressed (`file_len < estimated_pcm16_bytes`, e.g. OGG/Vorbis, MP3,
///     ADPCM, FLAC): file-backed streaming (`< 1 ms` `Play()`, `0` resident PCM) while preserving
///     on-demand full PCM materialization for `AudioClip.GetData` / `SetData`.
fn try_open_mobile_compressed_source(
    guid: &str,
    meta: Option<&PackedAudioMeta>,
    expected_frames: usize,
    expected_channels: usize,
    expected_rate: u32,
    allow_long_decompress_on_load: bool,
) -> Option<Arc<dyn CompressedClipSource>> {
    let load_type = meta.map_or(0, |m| m.load_type);
    let is_tracker = meta.is_some_and(|m| m.is_tracker != 0);
    if is_tracker {
        return None;
    }
    let force_to_mono = meta.is_some_and(|m| m.force_to_mono);
    let normalize = meta.is_some_and(|m| m.normalize);
    let sample_rate_setting = meta.map_or(0, |m| m.sample_rate_setting);
    let sample_rate_override = meta.map_or(0, |m| m.sample_rate_override);

    let hooks = current_hooks();
    let path = (hooks.resolve_project_clip)(guid)?;
    if is_file_fsb5(&path) {
        let file_len = std::fs::metadata(&path).ok()?.len();
        if !should_stream_fsb5(
            expected_frames,
            expected_channels,
            file_len,
            load_type,
            allow_long_decompress_on_load,
        ) {
            return None;
        }
        let (sound_channels, sound_rate, backing) = if load_type == 1 {
            let raw: Arc<[u8]> = std::fs::read(&path).ok()?.into();
            let sound = unbound_bundle::fsb5::probe(&raw, 0).ok()?;
            (
                sound.channels,
                sound.rate,
                Fsb5Backing::Bytes {
                    data: raw,
                    subsound: 0,
                },
            )
        } else {
            let sound = unbound_bundle::fsb5::probe_file(&path, 0).ok()?;
            (
                sound.channels,
                sound.rate,
                Fsb5Backing::File { path, subsound: 0 },
            )
        };
        let out_channels = if force_to_mono && sound_channels > 1 {
            1
        } else {
            sound_channels
        };
        if !can_stream_params(
            force_to_mono,
            normalize,
            sample_rate_setting,
            sample_rate_override,
            sound_channels,
            sound_rate,
            is_tracker,
        ) {
            return None;
        }
        if expected_channels > 0 && out_channels != expected_channels {
            return None;
        }
        if expected_rate > 0 && sound_rate != expected_rate {
            return None;
        }
        return Some(Arc::new(Fsb5CompressedSource {
            backing,
            force_to_mono,
        }));
    }

    let backing = match load_type {
        // Streaming: zero resident audio bytes, decode on demand in DecodeWorker.
        2 => AudioStreamBacking::File { path },
        // CompressedInMemory: retain compact encoded file bytes when smaller than PCM16.
        1 => {
            let pcm16_bytes = estimated_pcm16_bytes(expected_frames, expected_channels);
            let file_len = std::fs::metadata(&path).ok()?.len();
            if file_len == 0 || (pcm16_bytes > 0 && file_len >= pcm16_bytes) {
                return None;
            }
            let raw: Arc<[u8]> = std::fs::read(&path).ok()?.into();
            if raw.is_empty() || (pcm16_bytes > 0 && (raw.len() as u64) >= pcm16_bytes) {
                return None;
            }
            let extension = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_string);
            AudioStreamBacking::Bytes {
                data: raw,
                extension,
            }
        }
        // Long DecompressOnLoad tracks (> ~10 s) or compressed DecompressOnLoad tracks whose
        // decoded PCM16 would exceed MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES (> 512 KiB): stream
        // directly from the packed file via DecodeWorker (0 resident PCM bytes) while short SFX
        // stay on the instant-access PCM16 path.
        0 if allow_long_decompress_on_load => {
            let pcm16_bytes = estimated_pcm16_bytes(expected_frames, expected_channels);
            let long_by_frames = expected_frames > LONG_DECOMPRESS_ON_LOAD_FRAMES;
            let over_mobile_pcm_threshold =
                pcm16_bytes > MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES as u64;
            if !long_by_frames && !over_mobile_pcm_threshold {
                return None;
            }
            if !long_by_frames {
                let file_len = std::fs::metadata(&path).ok()?.len();
                if file_len == 0 || file_len >= pcm16_bytes {
                    return None;
                }
            }
            AudioStreamBacking::File { path }
        }
        _ => return None,
    };

    let (use_vorbis_decoder, source_channels, out_channels, sample_rate) =
        probe_compressed_decoder_params(&backing, force_to_mono)?;
    if !can_stream_params(
        force_to_mono,
        normalize,
        sample_rate_setting,
        sample_rate_override,
        source_channels,
        sample_rate,
        is_tracker,
    ) {
        return None;
    }
    if expected_channels > 0 && out_channels != expected_channels {
        return None;
    }
    if expected_rate > 0 && sample_rate != expected_rate {
        return None;
    }
    Some(Arc::new(SymphoniaCompressedSource {
        backing,
        force_to_mono,
        use_vorbis_decoder,
    }))
}

fn try_open_compressed_bytes_source(
    data: Arc<[u8]>,
    extension: Option<String>,
    expected_frames: usize,
    expected_channels: usize,
    expected_rate: u32,
) -> Option<Arc<dyn CompressedClipSource>> {
    let pcm16_bytes = estimated_pcm16_bytes(expected_frames, expected_channels);
    if data.is_empty() || pcm16_bytes == 0 || (data.len() as u64) >= pcm16_bytes {
        return None;
    }
    if pcm16_bytes <= MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES as u64
        && expected_frames <= LONG_DECOMPRESS_ON_LOAD_FRAMES
    {
        return None;
    }
    let backing = AudioStreamBacking::Bytes { data, extension };
    let (use_vorbis_decoder, _source_channels, out_channels, sample_rate) =
        probe_compressed_decoder_params(&backing, false)?;
    if expected_channels > 0 && out_channels != expected_channels {
        return None;
    }
    if expected_rate > 0 && sample_rate != expected_rate {
        return None;
    }
    Some(Arc::new(SymphoniaCompressedSource {
        backing,
        force_to_mono: false,
        use_vorbis_decoder,
    }))
}

fn store_prefetched_pcm(guid: &str, pcm: PreparedClipPcm) {
    let bytes = prepared_pcm_bytes(&pcm);
    if bytes == 0 || bytes > MAX_PREFETCHED_PCM_BYTES {
        return;
    }
    let rt = runtime();
    let mut st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = st.prefetched_pcm.remove(guid) {
        st.prefetched_bytes = st.prefetched_bytes.saturating_sub(old.bytes);
        if let Some(pos) = st.prefetched_order.iter().position(|g| g == guid) {
            st.prefetched_order.remove(pos);
        }
    }
    while st.prefetched_pcm.len() >= MAX_PREFETCHED_PCM_ENTRIES
        || st.prefetched_bytes.saturating_add(bytes) > MAX_PREFETCHED_PCM_BYTES
    {
        let Some(oldest) = st.prefetched_order.pop_front() else {
            break;
        };
        if let Some(evicted) = st.prefetched_pcm.remove(&oldest) {
            st.prefetched_bytes = st.prefetched_bytes.saturating_sub(evicted.bytes);
        }
    }
    st.prefetched_bytes = st.prefetched_bytes.saturating_add(bytes);
    st.prefetched_pcm
        .insert(guid.to_string(), PrefetchedClipPcm { pcm, bytes });
    st.prefetched_order.push_back(guid.to_string());
}

fn take_prefetched_pcm(guid: &str) -> Option<PreparedClipPcm> {
    let rt = runtime();
    let mut st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
    let entry = st.prefetched_pcm.remove(guid)?;
    st.prefetched_bytes = st.prefetched_bytes.saturating_sub(entry.bytes);
    if let Some(pos) = st.prefetched_order.iter().position(|g| g == guid) {
        st.prefetched_order.remove(pos);
    }
    Some(entry.pcm)
}

/// Drops all pre-decoded short audio clips held in the prefetch staging cache.
/// Returns the approximate number of PCM bytes released.
pub fn clear_prefetched_audio_cache() -> usize {
    let rt = runtime();
    let mut st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
    let freed = st.prefetched_bytes;
    st.prefetched_pcm.clear();
    st.prefetched_order.clear();
    st.prefetched_bytes = 0;
    freed
}

/// Ensures a clip is ready for playback without blocking the main thread on long tracks:
/// attaches `CompressedClipSource` for `Streaming`, `CompressedInMemory`, long
/// `DecompressOnLoad` (`frames > LONG_DECOMPRESS_ON_LOAD_FRAMES`), and compressed mobile
/// `DecompressOnLoad` (`estimated_pcm16_bytes > MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES`) clips,
/// and decodes compact PCM16 for short `DecompressOnLoad` / FSB5 / non-streamable clips.
fn ensure_clip_ready_for_playback(handle: u64) -> bool {
    if handle == 0 {
        return false;
    }
    let rt = runtime();
    let Some(backing) = rt.engine.clip_backing_if_unloaded(handle) else {
        return true;
    };
    let source = rt
        .lazy_sources
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&handle)
        .cloned();
    let Some(source) = source else {
        if backing.starts_with("bundle:") {
            if let Ok((bundle_id, stream_name, offset, size, subsound)) =
                parse_bundle_clip_key(&backing)
                && let Ok(fsb_bytes) =
                    crate::bundles::read_stream_slice(bundle_id, stream_name, offset, size)
            {
                let arc_bytes: Arc<[u8]> = Arc::from(fsb_bytes);
                if let Some(compressed) =
                    try_open_fsb5_compressed_bytes(Arc::clone(&arc_bytes), subsound)
                {
                    let (installed, displaced) = rt.engine.set_clip_compressed(handle, compressed);
                    drop(displaced);
                    if installed || rt.engine.clip_backing_if_unloaded(handle).is_none() {
                        return true;
                    }
                }
                return match decode_fsb5_bytes(&arc_bytes, subsound) {
                    Ok(clip) => {
                        let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(clip.samples);
                        let (installed, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                        drop(displaced);
                        installed || rt.engine.clip_backing_if_unloaded(handle).is_none()
                    }
                    Err(err) => {
                        (current_hooks().log_error)(&format!(
                            "bundle audio re-decode for clip {handle} failed: {err:#}"
                        ));
                        false
                    }
                };
            }
            return match decode_bundle_clip_direct(&backing) {
                Ok(clip) => {
                    let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(clip.samples);
                    let (installed, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                    drop(displaced);
                    installed || rt.engine.clip_backing_if_unloaded(handle).is_none()
                }
                Err(err) => {
                    (current_hooks().log_error)(&format!(
                        "bundle audio re-decode for clip {handle} failed: {err:#}"
                    ));
                    false
                }
            };
        }
        return false;
    };
    match &source {
        LazyClipSource::AssetGuid {
            guid,
            meta,
            frames,
            channels,
            frequency,
        } => {
            let load_type = meta.as_ref().map_or(0, |m| m.load_type);
            let stream_candidate = load_type != 0
                || *frames > LONG_DECOMPRESS_ON_LOAD_FRAMES
                || estimated_pcm16_bytes(*frames, *channels)
                    > MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES as u64;
            if !stream_candidate && let Some(pcm) = take_prefetched_pcm(guid) {
                let (installed, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                drop(displaced);
                if installed || rt.engine.clip_backing_if_unloaded(handle).is_none() {
                    return true;
                }
            }
            if let Some(compressed) = try_open_mobile_compressed_source(
                guid,
                meta.as_ref(),
                *frames,
                *channels,
                *frequency,
                true,
            ) {
                let (installed, displaced) = rt.engine.set_clip_compressed(handle, compressed);
                drop(displaced);
                if installed || rt.engine.clip_backing_if_unloaded(handle).is_none() {
                    return true;
                }
            }
            if load_type == 0
                && stream_candidate
                && let Some(pcm) = take_prefetched_pcm(guid)
            {
                let (installed, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                drop(displaced);
                if installed || rt.engine.clip_backing_if_unloaded(handle).is_none() {
                    return true;
                }
            }
            match decode_project_clip_by_guid(guid, meta.as_ref()) {
                Ok(clip) => {
                    let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(clip.samples);
                    let (installed, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                    drop(displaced);
                    installed || rt.engine.clip_backing_if_unloaded(handle).is_none()
                }
                Err(err) => {
                    (current_hooks().log_error)(&format!(
                        "lazy audio decode for clip {handle} failed: {err:#}"
                    ));
                    rt.lazy_sources
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&handle);
                    false
                }
            }
        }
        LazyClipSource::Fsb5 { bytes, subsound } => {
            if let Some(compressed) = try_open_fsb5_compressed_bytes(Arc::clone(bytes), *subsound) {
                // Hold `prefetch_state` across compressed install and duplicate lazy-FSB5 removal
                // (lock order `prefetch_state -> lazy_sources -> engine`) so open-bundle
                // `UnloadAudioData` drops the sole `Arc<[u8]>` reference cleanly.
                let (ok, displaced, removed_lazy) = {
                    let _st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                    let (installed, displaced) = rt.engine.set_clip_compressed(handle, compressed);
                    let ok = installed || rt.engine.clip_backing_if_unloaded(handle).is_none();
                    let removed_lazy = if ok {
                        take_matching_lazy_fsb5(rt, handle, bytes)
                    } else {
                        None
                    };
                    (ok, displaced, removed_lazy)
                };
                drop(displaced);
                drop(removed_lazy);
                if ok {
                    return true;
                }
            }
            match decode_fsb5_bytes(bytes, *subsound) {
                Ok(clip) => {
                    let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(clip.samples);
                    // Hold `prefetch_state` across PCM install and raw-FSB5 removal (same lock order
                    // as `audio-unload-clip`: `prefetch_state -> lazy_sources -> engine`) so an unload
                    // cannot race between installing PCM and dropping the raw FSB5 copy.
                    let (ok, displaced, removed_lazy) = {
                        let _st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                        let (installed, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                        let ok = installed || rt.engine.clip_backing_if_unloaded(handle).is_none();
                        let removed_lazy = if ok {
                            take_matching_lazy_fsb5(rt, handle, bytes)
                        } else {
                            None
                        };
                        (ok, displaced, removed_lazy)
                    };
                    drop(displaced);
                    drop(removed_lazy);
                    ok
                }
                Err(err) => {
                    (current_hooks().log_error)(&format!(
                        "lazy FSB5 audio decode for clip {handle} failed: {err:#}"
                    ));
                    let removed_lazy = {
                        let _st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                        take_matching_lazy_fsb5(rt, handle, bytes)
                    };
                    drop(removed_lazy);
                    false
                }
            }
        }
        // `CompressedBytes` clips are registered eagerly via `add_clip_compressed` (unbacked),
        // so `clip_backing_if_unloaded(handle)` is always `None` for them.
        LazyClipSource::CompressedBytes { .. } => false,
    }
}

/// Ensures full resident PCM is materialized for `AudioClip.GetData` / `SetData` or reverse pitch,
/// upgrading a clip that started playback via `CompressedClipSource` into full compact PCM on demand.
fn ensure_clip_pcm_materialized(handle: u64) -> bool {
    if handle == 0 {
        return false;
    }
    let rt = runtime();
    let is_compressed = rt.engine.is_clip_compressed(handle);
    let unloaded_backing = if is_compressed {
        None
    } else {
        match rt.engine.clip_backing_if_unloaded(handle) {
            Some(b) => Some(b),
            None => return true,
        }
    };
    let source = rt
        .lazy_sources
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&handle)
        .cloned();
    let Some(source) = source else {
        let meta_info = if is_compressed {
            rt.bundle_meta
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&handle)
                .map(|m| (m.key.clone(), m.frames, m.channels))
        } else {
            None
        };
        if is_compressed
            && let Some((_, frames, channels)) = meta_info.as_ref()
            && *frames > 0
            && *channels > 0
            && let Some(total_samples) = (*frames as usize).checked_mul(*channels as usize)
        {
            // Decode directly from the resident CompressedClipSource in `rt.engine` so SetData
            // and negative-pitch materialization still succeed even after `AssetBundle.Unload(false)`
            // closed the backing bundle archive.
            let mut samples = vec![0.0f32; total_samples];
            if rt.engine.clip_data(handle, 0, &mut samples, false) {
                let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(samples);
                let (installed, displaced) =
                    rt.engine.replace_clip_compressed_with_pcm(handle, pcm);
                drop(displaced);
                return installed;
            }
        }
        let bundle_backing = unloaded_backing.or_else(|| meta_info.map(|(key, _, _)| key));
        if let Some(backing) = bundle_backing.as_deref()
            && backing.starts_with("bundle:")
        {
            return match decode_bundle_clip_direct(backing) {
                Ok(clip) => {
                    let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(clip.samples);
                    let (installed, displaced) =
                        rt.engine.replace_clip_compressed_with_pcm(handle, pcm);
                    drop(displaced);
                    installed
                }
                Err(err) => {
                    (current_hooks().log_error)(&format!(
                        "bundle PCM materialization for clip {handle} failed: {err:#}"
                    ));
                    false
                }
            };
        }
        return false;
    };
    let decoded = match &source {
        LazyClipSource::Fsb5 { bytes, subsound } => decode_fsb5_bytes(bytes, *subsound),
        LazyClipSource::AssetGuid { guid, meta, .. } => {
            decode_project_clip_by_guid(guid, meta.as_ref())
        }
        LazyClipSource::CompressedBytes { data, extension } => decode_with_symphonia_source(
            Box::new(ArcSliceSource::new(Arc::clone(data))),
            extension.as_deref(),
        ),
    };
    match decoded {
        Ok(clip) => {
            let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(clip.samples);
            let (installed, displaced, removed_lazy) = {
                let _st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                let (installed, displaced) =
                    rt.engine.replace_clip_compressed_with_pcm(handle, pcm);
                let removed_lazy = if installed {
                    match &source {
                        LazyClipSource::Fsb5 { bytes, .. } => {
                            take_matching_lazy_fsb5(rt, handle, bytes)
                        }
                        LazyClipSource::CompressedBytes { data, .. } => {
                            take_matching_lazy_compressed_bytes(rt, handle, data)
                        }
                        LazyClipSource::AssetGuid { .. } => None,
                    }
                } else {
                    None
                };
                (installed, displaced, removed_lazy)
            };
            drop(displaced);
            drop(removed_lazy);
            installed
        }
        Err(err) => {
            (current_hooks().log_error)(&format!(
                "PCM materialization for clip {handle} failed: {err:#}"
            ));
            false
        }
    }
}

fn prefetch_clip_handle(handle: u64) -> bool {
    if handle == 0 {
        return false;
    }
    let rt = runtime();
    let Some(backing) = rt.engine.clip_backing_if_unloaded(handle) else {
        return true;
    };
    let source = rt
        .lazy_sources
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&handle)
        .cloned();
    if source.is_none() && !backing.starts_with("bundle:") {
        return false;
    }
    let expected_gen = {
        let mut st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.inflight.insert(handle) {
            return true;
        }
        st.generations.get(&handle).copied().unwrap_or(0)
    };
    rt.prefetch_pool.spawn(move || {
        struct InflightGuard {
            handle: u64,
        }
        impl Drop for InflightGuard {
            fn drop(&mut self) {
                let mut st = runtime()
                    .prefetch_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                st.inflight.remove(&self.handle);
            }
        }
        let _guard = InflightGuard { handle };
        let rt = runtime();
        if rt.engine.clip_backing_if_unloaded(handle).is_none() {
            return;
        }
        match source.as_ref() {
            Some(LazyClipSource::AssetGuid {
                guid,
                meta,
                frames,
                channels,
                frequency,
            }) => {
                if let Some(compressed) = try_open_mobile_compressed_source(
                    guid,
                    meta.as_ref(),
                    *frames,
                    *channels,
                    *frequency,
                    true,
                ) {
                    let st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.generations.get(&handle).copied().unwrap_or(0) == expected_gen {
                        let (_, displaced) = rt.engine.set_clip_compressed(handle, compressed);
                        drop(st);
                        drop(displaced);
                    }
                    return;
                }
                if let Ok(clip) = decode_project_clip_by_guid(guid, meta.as_ref()) {
                    let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(clip.samples);
                    let st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.generations.get(&handle).copied().unwrap_or(0) == expected_gen {
                        let (_, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                        drop(st);
                        drop(displaced);
                    }
                }
            }
            Some(LazyClipSource::Fsb5 { bytes, subsound }) => {
                if let Some(compressed) =
                    try_open_fsb5_compressed_bytes(Arc::clone(bytes), *subsound)
                {
                    let (displaced, removed_lazy) = {
                        let st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                        if st.generations.get(&handle).copied().unwrap_or(0) == expected_gen {
                            let (ok, displaced) = rt.engine.set_clip_compressed(handle, compressed);
                            let removed_lazy = if ok {
                                take_matching_lazy_fsb5(rt, handle, bytes)
                            } else {
                                None
                            };
                            (displaced, removed_lazy)
                        } else {
                            (None, None)
                        }
                    };
                    drop(displaced);
                    drop(removed_lazy);
                    return;
                }
                if let Ok(clip) = decode_fsb5_bytes(bytes, *subsound) {
                    let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(clip.samples);
                    let (displaced, removed_lazy) = {
                        let st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                        if st.generations.get(&handle).copied().unwrap_or(0) == expected_gen {
                            let (ok, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                            let removed_lazy = if ok {
                                take_matching_lazy_fsb5(rt, handle, bytes)
                            } else {
                                None
                            };
                            (Some(displaced), removed_lazy)
                        } else {
                            (None, None)
                        }
                    };
                    drop(displaced);
                    drop(removed_lazy);
                }
            }
            Some(LazyClipSource::CompressedBytes { .. }) => {}
            None => {
                if backing.starts_with("bundle:") {
                    if let Ok((bundle_id, stream_name, offset, size, subsound)) =
                        parse_bundle_clip_key(&backing)
                        && let Ok(fsb_bytes) =
                            crate::bundles::read_stream_slice(bundle_id, stream_name, offset, size)
                    {
                        let arc_bytes: Arc<[u8]> = Arc::from(fsb_bytes);
                        if let Some(compressed) =
                            try_open_fsb5_compressed_bytes(Arc::clone(&arc_bytes), subsound)
                        {
                            let st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                            if st.generations.get(&handle).copied().unwrap_or(0) == expected_gen {
                                let (_, displaced) =
                                    rt.engine.set_clip_compressed(handle, compressed);
                                drop(st);
                                drop(displaced);
                            }
                            return;
                        }
                    }
                    if let Ok(clip) = decode_bundle_clip_direct(&backing) {
                        let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(clip.samples);
                        let st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                        if st.generations.get(&handle).copied().unwrap_or(0) == expected_gen {
                            let (_, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                            drop(st);
                            drop(displaced);
                        }
                    }
                }
            }
        }
    });
    true
}

fn is_clip_ready(handle: u64) -> bool {
    if handle == 0 {
        return true;
    }
    let rt = runtime();
    let in_flight = rt
        .prefetch_state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .inflight
        .contains(&handle);
    !in_flight || rt.engine.clip_backing_if_unloaded(handle).is_none()
}

/// Pre-warms a project audio clip by GUID from a background scene-prefetch worker thread.
///
/// - If a clip handle for `guid` is already registered and unloaded, enqueues background load.
/// - For `Streaming`, `CompressedInMemory`, or long `DecompressOnLoad` tracks, no full-PCM
///   decode is performed (file extraction alone suffices for `< 1 ms` `CompressedClipSource` start).
/// - For short `DecompressOnLoad` clips not yet imported, decodes into the bounded prefetch cache
///   so subsequent `ffi_import_clip` / `Play()` hits warm PCM immediately.
pub fn prefetch_project_clip_by_guid(guid: &str) {
    let guid_lower = guid.to_ascii_lowercase();
    if guid_lower.is_empty() {
        return;
    }
    let rt = runtime();
    let existing_handles: Vec<u64> = {
        let sources = rt.lazy_sources.lock().unwrap_or_else(|e| e.into_inner());
        sources
            .iter()
            .filter_map(|(&h, src)| match src {
                LazyClipSource::AssetGuid { guid: g, .. } if g == &guid_lower => Some(h),
                _ => None,
            })
            .collect()
    };
    if !existing_handles.is_empty() {
        for handle in existing_handles {
            let _ = prefetch_clip_handle(handle);
        }
        return;
    }
    let meta = (current_hooks().resolve_project_clip_meta)(&guid_lower);
    if let Some(m) = meta.as_ref() {
        let frames = m.frames.max(0) as usize;
        let channels = m.channels.max(1) as usize;
        let frequency = m.frequency.max(0) as u32;
        if m.load_type != 0
            || m.preload == 0
            || m.is_tracker != 0
            || frames > LONG_DECOMPRESS_ON_LOAD_FRAMES
        {
            return;
        }
        if estimated_pcm16_bytes(frames, channels) > MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES as u64
            && try_open_mobile_compressed_source(
                &guid_lower,
                Some(m),
                frames,
                channels,
                frequency,
                true,
            )
            .is_some()
        {
            return;
        }
    }
    {
        let mut st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
        if st.prefetched_pcm.contains_key(&guid_lower)
            || !st.guid_inflight.insert(guid_lower.clone())
        {
            return;
        }
    }
    struct GuidGuard {
        guid: String,
    }
    impl Drop for GuidGuard {
        fn drop(&mut self) {
            let mut st = runtime()
                .prefetch_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            st.guid_inflight.remove(&self.guid);
        }
    }
    let _guard = GuidGuard {
        guid: guid_lower.clone(),
    };
    if meta.is_none()
        && let Ok(probed) = probe_project_clip_by_guid(&guid_lower, None)
        && (probed.frames > LONG_DECOMPRESS_ON_LOAD_FRAMES
            || (estimated_pcm16_bytes(probed.frames, probed.channels)
                > MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES as u64
                && try_open_mobile_compressed_source(
                    &guid_lower,
                    None,
                    probed.frames,
                    probed.channels,
                    probed.frequency,
                    true,
                )
                .is_some()))
    {
        return;
    }
    if let Ok(clip) = decode_project_clip_by_guid(&guid_lower, meta.as_ref()) {
        let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(clip.samples);
        store_prefetched_pcm(&guid_lower, pcm);
    }
}

fn hint_for_unity_audio_type(audio_type: i32) -> Option<&'static str> {
    match audio_type {
        2 => Some("aiff"),
        13 => Some("mp3"),
        14 => Some("ogg"),
        20 => Some("wav"),
        _ => None,
    }
}

// ============================================================================
// JSON RPC handlers (`audio-*`, matching desktop `unbound-runtime::state`)
// ============================================================================

pub fn handle_audio_call(method: &str, request: &str) -> Option<Result<String>> {
    let rt = runtime();
    let eng = &rt.engine;
    match method {
        "audio-settings" => Some(Ok(json!({
            "project": eng.settings,
            "configuration": eng.configuration(),
            "device": eng.has_device(),
            "driverCapabilities": unbound_audio::driver_capabilities(eng.device_channels()),
            "activeSpeakerMode": eng.active_speaker_mode(),
        })
        .to_string())),
        "audio-mixer-group" => Some(
            serde_json::from_str::<unbound_audio::effects::GroupSpec>(request)
                .map_err(anyhow::Error::from)
                .and_then(|group| {
                    eng.configure_group(group)?;
                    Ok("{}".to_string())
                }),
        ),
        "audio-load-clip" => {
            let ok = serde_json::from_str::<serde_json::Value>(request)
                .ok()
                .and_then(|v| v.get("handle").and_then(|x| x.as_u64()))
                .map_or(true, ensure_clip_ready_for_playback);
            Some(Ok(json!({ "ok": ok }).to_string()))
        }
        "audio-prefetch-clip" => {
            let ok = serde_json::from_str::<serde_json::Value>(request)
                .ok()
                .and_then(|v| v.get("handle").and_then(|x| x.as_u64()))
                .map_or(false, prefetch_clip_handle);
            Some(Ok(json!({ "ok": ok }).to_string()))
        }
        "audio-clip-ready" => {
            let ready = serde_json::from_str::<serde_json::Value>(request)
                .ok()
                .and_then(|v| v.get("handle").and_then(|x| x.as_u64()))
                .map_or(true, is_clip_ready);
            Some(Ok(json!({ "ready": ready }).to_string()))
        }
        "audio-unload-clip" => {
            let unloaded = serde_json::from_str::<serde_json::Value>(request)
                .ok()
                .and_then(|v| v.get("handle").and_then(|x| x.as_u64()))
                .is_some_and(|h| {
                    // Hold `prefetch_state` across the lazy-source check, bundle availability
                    // check, generation bump, and sample unload (matching lock order
                    // `prefetch_state -> lazy_sources -> bundle_meta -> engine`) so a concurrent
                    // FSB5 PCM install + raw-FSB5 drop cannot race and discard the sole playable
                    // copy after `AssetBundle.Unload(false)`.
                    let (unloaded, freed) = {
                        let mut st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
                        let has_lazy = rt
                            .lazy_sources
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .contains_key(&h);
                        if !has_lazy {
                            let bundle_key = rt
                                .bundle_meta
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .get(&h)
                                .map(|m| m.key.clone());
                            if let Some(key) = bundle_key
                                && !is_bundle_clip_available(&key)
                            {
                                return false;
                            }
                        }
                        let entry = st.generations.entry(h).or_insert(0);
                        *entry = entry.wrapping_add(1);
                        eng.unload_clip_samples(h)
                    };
                    drop(freed);
                    unloaded
                });
            Some(Ok(json!({ "unloaded": unloaded }).to_string()))
        }
        "audio-reset" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Request {
                #[serde(flatten)]
                configuration: unbound_audio::AudioConfiguration,
                #[serde(default)]
                finish_capture_buffer: bool,
            }
            Some(
                serde_json::from_str::<Request>(request)
                    .map_err(anyhow::Error::from)
                    .map(|r| {
                        let ok =
                            eng.reset_with_capture_tail(r.configuration, r.finish_capture_buffer);
                        json!({ "ok": ok }).to_string()
                    }),
            )
        }
        "audio-renderer-start" => Some(Ok(json!(eng.capture_start()).to_string())),
        "audio-renderer-stop" => Some(Ok(json!(eng.capture_stop()).to_string())),
        "audio-renderer-count" => Some(
            serde_json::from_str::<f32>(request)
                .map_err(anyhow::Error::from)
                .map(|dt| json!(eng.capture_sample_count(dt)).to_string()),
        ),
        "audio-renderer-render" => {
            #[derive(Deserialize)]
            struct Request {
                length: usize,
                sinks: Vec<unbound_audio::capture::SinkRequest>,
                #[serde(rename = "deltaTime")]
                delta_time: f32,
            }
            Some(
                serde_json::from_str::<Request>(request)
                    .map_err(anyhow::Error::from)
                    .and_then(|r| {
                        let out = eng.capture_render(r.length, r.sinks, r.delta_time)?;
                        Ok(serde_json::to_string(&out)?)
                    }),
            )
        }
        _ => None,
    }
}

// ============================================================================
// Shared C-ABI audio operation implementations (wrapped by Android & iOS exports)
// ============================================================================

/// # Safety
/// `guid` must point to `guid_len` UTF-8 bytes and `out_info` must be a valid writable pointer.
pub unsafe fn ffi_import_clip(
    handle: u64,
    guid: *const u8,
    guid_len: i32,
    out_info: *mut AudioClipInfo,
) -> i32 {
    if handle == 0 || guid.is_null() || guid_len <= 0 || out_info.is_null() {
        return -1;
    }
    let key =
        match std::str::from_utf8(unsafe { std::slice::from_raw_parts(guid, guid_len as usize) }) {
            Ok(s) => s,
            Err(_) => return -1,
        };
    let ambisonic = key.ends_with("#ambisonic");
    let clean_key = key.strip_suffix("#ambisonic").unwrap_or(key);
    let rt = runtime();

    // Fast path for packed project clips with build-time `PackedAudioMeta`: avoid opening or
    // probing the audio file on the main thread during scene/asset load.
    if !clean_key.starts_with("bundle:") {
        rt.bundle_meta
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&handle);
        let guid_lower = clean_key.to_ascii_lowercase();
        let meta = (current_hooks().resolve_project_clip_meta)(&guid_lower);
        if let Some(m) = meta
            && m.frames >= 0
            && m.channels > 0
            && m.frequency > 0
        {
            let info = AudioClipInfo {
                frames: m.frames,
                channels: m.channels,
                frequency: m.frequency,
                load_type: m.load_type,
                preload: m.preload,
                load_in_background: m.load_in_background,
                ambisonic: i32::from(ambisonic || m.ambisonic != 0),
                compression_format: m.compression_format,
                is_tracker: m.is_tracker,
            };
            let frames = m.frames as usize;
            let channels = m.channels as usize;
            let frequency = m.frequency as u32;
            let mut clip = unbound_audio::Clip::unloaded(channels, frequency, frames);
            clip.ambisonic = info.ambisonic != 0;
            clip.disallows_negative_pitch = info.load_type != 0 && info.compression_format != 0;
            rt.lazy_sources
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    handle,
                    LazyClipSource::AssetGuid {
                        guid: guid_lower.clone(),
                        meta: Some(m),
                        frames,
                        channels,
                        frequency,
                    },
                );
            rt.engine
                .add_backed_clip(handle, clip, clean_key.to_string());
            if info.load_type == 0
                && info.preload != 0
                && frames <= LONG_DECOMPRESS_ON_LOAD_FRAMES
                && estimated_pcm16_bytes(frames, channels)
                    <= MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES as u64
                && let Some(pcm) = take_prefetched_pcm(&guid_lower)
            {
                let (_, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                drop(displaced);
            }
            unsafe {
                *out_info = info;
            }
            return 0;
        }
        let decoded = probe_project_clip_by_guid(&guid_lower, meta.clone());
        match decoded {
            Ok(decoded) => {
                let info = AudioClipInfo {
                    frames: decoded.frames.min(i32::MAX as usize) as i32,
                    channels: decoded.channels.min(i32::MAX as usize) as i32,
                    frequency: decoded.frequency.min(i32::MAX as u32) as i32,
                    load_type: meta.as_ref().map_or(0, |m| m.load_type),
                    preload: meta.as_ref().map_or(1, |m| m.preload),
                    load_in_background: meta.as_ref().map_or(0, |m| m.load_in_background),
                    ambisonic: i32::from(
                        ambisonic || meta.as_ref().is_some_and(|m| m.ambisonic != 0),
                    ),
                    compression_format: meta.as_ref().map_or(0, |m| m.compression_format),
                    is_tracker: meta.as_ref().map_or(0, |m| m.is_tracker),
                };
                let mut clip = unbound_audio::Clip::unloaded(
                    decoded.channels.max(1),
                    decoded.frequency.max(1),
                    decoded.frames,
                );
                clip.ambisonic = info.ambisonic != 0;
                clip.disallows_negative_pitch = info.load_type != 0 && info.compression_format != 0;
                if let Some(lazy) = decoded.lazy_source {
                    rt.lazy_sources
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(handle, lazy);
                    rt.engine
                        .add_backed_clip(handle, clip, clean_key.to_string());
                    if info.load_type == 0
                        && info.preload != 0
                        && decoded.frames <= LONG_DECOMPRESS_ON_LOAD_FRAMES
                        && estimated_pcm16_bytes(decoded.frames, decoded.channels)
                            <= MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES as u64
                        && let Some(pcm) = take_prefetched_pcm(&guid_lower)
                    {
                        let (_, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                        drop(displaced);
                    }
                } else {
                    let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(decoded.samples);
                    rt.engine.add_clip_pcm(handle, clip, pcm);
                }
                unsafe {
                    *out_info = info;
                }
                return 0;
            }
            Err(err) => {
                (current_hooks().log_error)(&format!("audio_import_clip('{key}') failed: {err:#}"));
                return -1;
            }
        }
    }

    let decoded = match probe_bundle_clip(key) {
        Ok(clip) => Ok(clip),
        Err(bundle_err) => {
            // Reload (e.g., AudioSettings.Reset) after AssetBundle.Unload(false): reuse
            // the compact FSB5 bytes retained for this clip handle if not yet decoded, or keep
            // already-decoded resident PCM when the duplicate FSB5 blob was already dropped.
            let retained = rt
                .lazy_sources
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&handle)
                .cloned();
            if let Some(LazyClipSource::Fsb5 { bytes, subsound }) = retained {
                let meta = unbound_bundle::fsb5::probe(&bytes, subsound)
                    .map(|s| (s.frames, s.channels, s.rate));
                meta.map(|(frames, channels, frequency)| DecodedClip {
                    frames,
                    channels,
                    frequency,
                    samples: Vec::new(),
                    lazy_source: Some(LazyClipSource::Fsb5 { bytes, subsound }),
                })
            } else {
                let resident_meta = rt
                    .bundle_meta
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&handle)
                    .cloned();
                if let Some(meta) = resident_meta
                    && meta.key == clean_key
                    && rt.engine.clip_backing_if_unloaded(handle).is_none()
                {
                    let info = AudioClipInfo {
                        frames: meta.frames,
                        channels: meta.channels,
                        frequency: meta.frequency,
                        load_type: 0,
                        preload: 1,
                        load_in_background: 0,
                        ambisonic: i32::from(ambisonic || meta.ambisonic != 0),
                        compression_format: 0,
                        is_tracker: 0,
                    };
                    unsafe {
                        *out_info = info;
                    }
                    return 0;
                }
                Err(bundle_err)
            }
        }
    };
    match decoded {
        Ok(decoded) => {
            let info = AudioClipInfo {
                frames: decoded.frames.min(i32::MAX as usize) as i32,
                channels: decoded.channels.min(i32::MAX as usize) as i32,
                frequency: decoded.frequency.min(i32::MAX as u32) as i32,
                load_type: 0,
                preload: 1,
                load_in_background: 0,
                ambisonic: i32::from(ambisonic),
                compression_format: 0,
                is_tracker: 0,
            };
            rt.bundle_meta
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    handle,
                    BundleClipMeta {
                        key: clean_key.to_string(),
                        frames: info.frames,
                        channels: info.channels,
                        frequency: info.frequency,
                        ambisonic: info.ambisonic,
                    },
                );
            let mut clip = unbound_audio::Clip::unloaded(
                decoded.channels.max(1),
                decoded.frequency.max(1),
                decoded.frames,
            );
            clip.ambisonic = ambisonic;
            if let Some(lazy) = decoded.lazy_source {
                rt.lazy_sources
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(handle, lazy);
                rt.engine
                    .add_backed_clip(handle, clip, clean_key.to_string());
                if !decoded.samples.is_empty() {
                    let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(decoded.samples);
                    let (_, displaced) = rt.engine.set_clip_pcm(handle, pcm);
                    drop(displaced);
                }
            } else {
                let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(decoded.samples);
                rt.engine.add_clip_pcm(handle, clip, pcm);
            }
            unsafe {
                *out_info = info;
            }
            0
        }
        Err(err) => {
            (current_hooks().log_error)(&format!("audio_import_clip('{key}') failed: {err:#}"));
            -1
        }
    }
}

/// # Safety
/// `data` must point to `len` readable bytes and `out_info` must be a valid writable pointer.
pub unsafe fn ffi_decode_clip(
    handle: u64,
    data: *const u8,
    len: i32,
    audio_type: i32,
    header_only: i32,
    out_info: *mut AudioClipInfo,
) -> i32 {
    if handle == 0 || data.is_null() || len <= 0 || out_info.is_null() {
        return -1;
    }
    let slice = unsafe { std::slice::from_raw_parts(data, len as usize) };
    let ext_hint = hint_for_unity_audio_type(audio_type);
    if slice.len() >= 4 && &slice[..4] == b"FSB5" {
        let probed = match unbound_bundle::fsb5::probe(slice, 0) {
            Ok(s) => s,
            Err(err) => {
                (current_hooks().log_error)(&format!("audio_decode_clip failed: {err:#}"));
                return -1;
            }
        };
        let info = AudioClipInfo {
            frames: probed.frames.min(i32::MAX as usize) as i32,
            channels: probed.channels.min(i32::MAX as usize) as i32,
            frequency: probed.rate.min(i32::MAX as u32) as i32,
            load_type: 0,
            preload: 1,
            load_in_background: 0,
            ambisonic: 0,
            compression_format: 0,
            is_tracker: 0,
        };
        if header_only != 0 {
            unsafe {
                *out_info = info;
            }
            return 0;
        }
        let raw: Arc<[u8]> = Arc::from(slice);
        if let Some(compressed) = try_open_fsb5_compressed_bytes(Arc::clone(&raw), 0) {
            let clip = unbound_audio::Clip::unloaded(
                probed.channels.max(1),
                probed.rate.max(1),
                probed.frames,
            );
            let rt = runtime();
            rt.bundle_meta
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&handle);
            rt.lazy_sources
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    handle,
                    LazyClipSource::Fsb5 {
                        bytes: raw,
                        subsound: 0,
                    },
                );
            rt.engine.add_clip_compressed(handle, clip, compressed);
            unsafe {
                *out_info = info;
            }
            return 0;
        }
        return match decode_fsb5_bytes(&raw, 0) {
            Ok(decoded) => {
                let clip = unbound_audio::Clip::unloaded(
                    decoded.channels.max(1),
                    decoded.frequency.max(1),
                    decoded.frames,
                );
                let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(decoded.samples);
                let rt = runtime();
                rt.lazy_sources
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&handle);
                rt.bundle_meta
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&handle);
                rt.engine.add_clip_pcm(handle, clip, pcm);
                unsafe {
                    *out_info = info;
                }
                0
            }
            Err(err) => {
                (current_hooks().log_error)(&format!("audio_decode_clip failed: {err:#}"));
                -1
            }
        };
    }

    if header_only != 0 {
        return match probe_with_symphonia_source(Box::new(Cursor::new(slice.to_vec())), ext_hint) {
            Ok(probed) => {
                let info = AudioClipInfo {
                    frames: probed.frames.min(i32::MAX as usize) as i32,
                    channels: probed.channels.min(i32::MAX as usize) as i32,
                    frequency: probed.frequency.min(i32::MAX as u32) as i32,
                    load_type: 0,
                    preload: 1,
                    load_in_background: 0,
                    ambisonic: 0,
                    compression_format: 0,
                    is_tracker: 0,
                };
                unsafe {
                    *out_info = info;
                }
                0
            }
            Err(err) => {
                (current_hooks().log_error)(&format!("audio_decode_clip failed: {err:#}"));
                -1
            }
        };
    }

    let raw: Arc<[u8]> = Arc::from(slice);
    let probed = match probe_with_symphonia_source(
        Box::new(ArcSliceSource::new(Arc::clone(&raw))),
        ext_hint,
    ) {
        Ok(p) => p,
        Err(err) => {
            (current_hooks().log_error)(&format!("audio_decode_clip failed: {err:#}"));
            return -1;
        }
    };
    let extension = ext_hint.map(str::to_string);
    if let Some(compressed) = try_open_compressed_bytes_source(
        Arc::clone(&raw),
        extension.clone(),
        probed.frames,
        probed.channels,
        probed.frequency,
    ) {
        let info = AudioClipInfo {
            frames: probed.frames.min(i32::MAX as usize) as i32,
            channels: probed.channels.min(i32::MAX as usize) as i32,
            frequency: probed.frequency.min(i32::MAX as u32) as i32,
            load_type: 0,
            preload: 1,
            load_in_background: 0,
            ambisonic: 0,
            compression_format: 0,
            is_tracker: 0,
        };
        let clip = unbound_audio::Clip::unloaded(
            probed.channels.max(1),
            probed.frequency.max(1),
            probed.frames,
        );
        let rt = runtime();
        rt.bundle_meta
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&handle);
        rt.lazy_sources
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                handle,
                LazyClipSource::CompressedBytes {
                    data: raw,
                    extension,
                },
            );
        rt.engine.add_clip_compressed(handle, clip, compressed);
        unsafe {
            *out_info = info;
        }
        return 0;
    }

    match decode_with_symphonia_source(Box::new(ArcSliceSource::new(raw)), ext_hint) {
        Ok(decoded) => {
            let info = AudioClipInfo {
                frames: decoded.frames.min(i32::MAX as usize) as i32,
                channels: decoded.channels.min(i32::MAX as usize) as i32,
                frequency: decoded.frequency.min(i32::MAX as u32) as i32,
                load_type: 0,
                preload: 1,
                load_in_background: 0,
                ambisonic: 0,
                compression_format: 0,
                is_tracker: 0,
            };
            let clip = unbound_audio::Clip::unloaded(
                decoded.channels.max(1),
                decoded.frequency.max(1),
                decoded.frames,
            );
            let pcm = unbound_audio::mixer::prepare_clip_pcm_compact(decoded.samples);
            let rt = runtime();
            rt.lazy_sources
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&handle);
            rt.bundle_meta
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&handle);
            rt.engine.add_clip_pcm(handle, clip, pcm);
            unsafe {
                *out_info = info;
            }
            0
        }
        Err(err) => {
            (current_hooks().log_error)(&format!("audio_decode_clip failed: {err:#}"));
            -1
        }
    }
}

pub fn ffi_create_clip(handle: u64, frames: i32, channels: i32, frequency: i32, stream: i32) {
    if handle == 0 || frames < 0 || channels <= 0 || frequency <= 0 {
        return;
    }
    let channels = channels as usize;
    let frames = frames as usize;
    let clip = if stream != 0 {
        unbound_audio::Clip {
            channels,
            rate: frequency as u32,
            frames,
            samples: Vec::new(),
            stream: true,
            ambisonic: false,
            disallows_negative_pitch: false,
            provider: None,
        }
    } else {
        unbound_audio::Clip::new(channels, frequency as u32, vec![0.0; frames * channels])
    };
    let rt = runtime();
    rt.lazy_sources
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&handle);
    rt.bundle_meta
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&handle);
    rt.engine.add_clip(handle, clip);
}

/// # Safety
/// `data` must point to `len` valid `f32` elements.
pub unsafe fn ffi_clip_data(
    handle: u64,
    offset_frames: i32,
    data: *mut f32,
    len: i32,
    write: i32,
) -> i32 {
    if handle == 0 || data.is_null() || len <= 0 || offset_frames < 0 {
        return 0;
    }
    let rt = runtime();
    let should_materialize = if write != 0 {
        true
    } else if !rt.engine.is_clip_compressed(handle) {
        rt.engine.clip_backing_if_unloaded(handle).is_some()
    } else {
        let lazy = rt
            .lazy_sources
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&handle)
            .cloned();
        matches!(
            lazy,
            Some(LazyClipSource::AssetGuid { meta, .. })
                if meta.as_ref().map_or(true, |m| m.load_type == 0)
        )
    };
    if should_materialize {
        ensure_clip_pcm_materialized(handle);
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(data, len as usize) };
    rt.engine
        .clip_data(handle, offset_frames as usize, slice, write != 0) as i32
}

pub fn ffi_release_clip(handle: u64) {
    if handle == 0 {
        return;
    }
    let rt = runtime();
    let (removed_lazy, removed_meta) = {
        let mut st = rt.prefetch_state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = st.generations.entry(handle).or_insert(0);
        *entry = entry.wrapping_add(1);
        let removed_lazy = rt
            .lazy_sources
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&handle);
        let removed_meta = rt
            .bundle_meta
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&handle);
        (removed_lazy, removed_meta)
    };
    drop(removed_lazy);
    drop(removed_meta);
    rt.engine.release_clip(handle);
}

fn clip_allows_reverse_pcm_upgrade(handle: u64) -> bool {
    let rt = runtime();
    let lazy = rt
        .lazy_sources
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&handle)
        .cloned();
    match lazy {
        Some(LazyClipSource::AssetGuid { meta, .. }) => {
            meta.as_ref().map_or(true, |m| m.load_type == 0)
        }
        Some(LazyClipSource::Fsb5 { .. } | LazyClipSource::CompressedBytes { .. }) => true,
        None => false,
    }
}

/// # Safety
/// `packet` must be a valid readable pointer when non-null.
pub unsafe fn ffi_update_source(handle: u64, packet: *const AudioSourcePacket) -> i32 {
    if handle == 0 || packet.is_null() {
        return 0;
    }
    let params = unsafe { unbound_audio::SourceParams::from_packet(&*packet) };
    let negative_pitch = params.pitch < 0.0;
    let rt = runtime();
    rt.source_meta
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(handle, (params.clip, negative_pitch));
    if negative_pitch
        && params.clip != 0
        && rt.engine.is_clip_compressed(params.clip)
        && clip_allows_reverse_pcm_upgrade(params.clip)
    {
        ensure_clip_pcm_materialized(params.clip);
    }
    rt.engine.update_source(handle, params)
}

/// # Safety
/// `cmd` must be a valid readable pointer when non-null.
pub unsafe fn ffi_source_command(handle: u64, cmd: *const AudioSourceCommand) -> i32 {
    if handle == 0 || cmd.is_null() {
        return 0;
    }
    let c = unsafe { *cmd };
    let rt = runtime();
    match c.kind {
        command::PLAY | command::SET_SCHEDULED_START => {
            let (stored_clip, negative_pitch) = rt
                .source_meta
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&handle)
                .copied()
                .unwrap_or((0, false));
            let clip_handle = if c.clip != 0 { c.clip } else { stored_clip };
            if clip_handle != 0 {
                if negative_pitch && clip_allows_reverse_pcm_upgrade(clip_handle) {
                    ensure_clip_pcm_materialized(clip_handle);
                } else {
                    ensure_clip_ready_for_playback(clip_handle);
                }
                if !LOGGED_FIRST_PLAY.swap(true, Ordering::Relaxed) {
                    let tag = current_hooks().platform_tag;
                    eprintln!(
                        "[Unbound] Started first {tag} voice on unified f32 unbound-audio mixer: source={handle} clip={clip_handle}"
                    );
                }
            }
        }
        command::PLAY_ONE_SHOT => {
            if c.clip != 0 {
                let negative_pitch = rt
                    .source_meta
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&handle)
                    .is_some_and(|&(_, neg)| neg);
                if negative_pitch && clip_allows_reverse_pcm_upgrade(c.clip) {
                    ensure_clip_pcm_materialized(c.clip);
                } else {
                    ensure_clip_ready_for_playback(c.clip);
                }
                if !LOGGED_FIRST_PLAY.swap(true, Ordering::Relaxed) {
                    let tag = current_hooks().platform_tag;
                    eprintln!(
                        "[Unbound] Started first {tag} one-shot on unified f32 unbound-audio mixer: source={handle} clip={}",
                        c.clip
                    );
                }
            }
        }
        _ => {}
    }
    rt.engine.source_command(handle, c)
}

/// # Safety
/// `out_state` must be a valid writable pointer when non-null.
pub unsafe fn ffi_source_state(handle: u64, out_state: *mut AudioSourceState) {
    if out_state.is_null() {
        return;
    }
    let state = if handle != 0 {
        runtime().engine.source_state(handle)
    } else {
        AudioSourceState::default()
    };
    unsafe {
        *out_state = state;
    }
}

pub fn ffi_release_source(handle: u64) {
    if handle == 0 {
        return;
    }
    let rt = runtime();
    rt.source_meta
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&handle);
    rt.engine.release_source(handle);
}

pub fn ffi_update_group(handle: u64, gain: f32, pitch: f32) {
    if handle != 0 {
        runtime().engine.update_group(handle, gain, pitch);
    }
}

/// # Safety
/// `packet` and `out_status` must be valid pointers when non-null.
pub unsafe fn ffi_frame(packet: *const AudioFramePacket, out_status: *mut AudioStatus) {
    if packet.is_null() {
        return;
    }
    let status = runtime().engine.frame(unsafe { &*packet });
    if !out_status.is_null() {
        unsafe {
            *out_status = status;
        }
    }
}

pub fn ffi_dsp_time() -> f64 {
    runtime().engine.dsp_time()
}

pub fn ffi_advance(real_delta: f64) {
    if real_delta.is_finite() && real_delta > 0.0 {
        runtime().engine.advance(real_delta);
    }
}

/// `GetOutputData` (`window < 0`) or windowed FFT `GetSpectrumData` (`window >= 0`).
///
/// # Safety
/// `data` must point to `len` writable `f32` elements.
pub unsafe fn ffi_output_data(
    handle: u64,
    channel: i32,
    data: *mut f32,
    len: i32,
    window: i32,
) -> i32 {
    if data.is_null() || len <= 0 {
        return 0;
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(data, len as usize) };
    runtime()
        .engine
        .output_data(handle, channel.max(0) as usize, slice, window) as i32
}

pub fn ffi_set_callback(cb: Option<AudioCallback>) {
    runtime().engine.set_callback(cb);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;
    use std::mem::{align_of, offset_of, size_of};
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn audio_abi_structs_match_managed_protocol_layout() {
        assert_eq!(size_of::<AudioClipInfo>(), 36);
        assert_eq!(offset_of!(AudioSourcePacket, volume), 40);
        assert_eq!(offset_of!(AudioSourcePacket, flags), 84);
        assert_eq!(offset_of!(AudioSourcePacket, rolloff_curve), 96);
        assert_eq!(offset_of!(AudioSourcePacket, spread_curve), 112);
        assert_eq!(offset_of!(AudioSourcePacket, filter_count), 120);
        assert_eq!(offset_of!(AudioSourcePacket, filters), 128);
        assert_eq!(size_of::<AudioSourcePacket>(), 248);
        assert_eq!(offset_of!(AudioSourcePacket, listener_position), 136);
        assert_eq!(offset_of!(AudioSourcePacket, source_matrix), 184);
        assert_eq!(size_of::<AudioFilterDescriptor>(), 96);
        assert_eq!(align_of::<AudioFilterDescriptor>(), 8);
        assert_eq!(size_of::<AudioSourceCommand>(), 32);
        assert_eq!(size_of::<AudioSourceState>(), 24);
        assert_eq!(size_of::<AudioFramePacket>(), 240);
        assert_eq!(offset_of!(AudioFramePacket, filter_count), 64);
        assert_eq!(offset_of!(AudioFramePacket, zone), 80);
        assert_eq!(offset_of!(AudioFramePacket, listener_matrix), 176);
        assert_eq!(size_of::<AudioStatus>(), 32);
    }

    #[test]
    fn spectrum_data_computes_real_windowed_fft_peak_at_expected_bin() {
        let eng = Engine::new(ProjectAudioSettings::default(), false);
        let rate = eng.configuration().sample_rate;
        let n = 512usize;
        let target_bin = 16usize;
        let freq = target_bin as f32 * rate as f32 / (2 * n) as f32;
        let clip_frames = 4096usize;
        let samples: Vec<f32> = (0..clip_frames)
            .map(|i| (TAU * freq * i as f32 / rate as f32).sin())
            .collect();
        eng.add_clip(1, unbound_audio::Clip::new(1, rate, samples));

        let mut params = unbound_audio::SourceParams::default();
        params.clip = 1;
        params.volume = 1.0;
        params.pitch = 1.0;
        params.flags = source_flags::LOOP;
        eng.update_source(10, params);

        let frame = AudioFramePacket {
            delta_time: 1.0 / 60.0,
            listener_position: Vec3::default(),
            listener_forward: Vec3 {
                x: 0.0,
                y: 0.0,
                z: 1.0,
            },
            listener_up: Vec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            listener_velocity: Vec3::default(),
            listener_volume: 1.0,
            flags: frame_flags::HAS_LISTENER,
            filter_count: 0,
            listener_plan: 0,
            filters: std::ptr::null(),
            zone: AudioFilterDescriptor::default(),
            listener_matrix: unbound_audio::plugin::IDENTITY_MATRIX,
        };
        eng.frame(&frame);
        let mut dummy = vec![0.0f32; n];
        // Prime the listener output ring capture.
        assert!(eng.output_data(0, 0, &mut dummy, -1));

        let play = AudioSourceCommand {
            kind: command::PLAY,
            ..Default::default()
        };
        eng.source_command(10, play);
        eng.frame(&frame);
        eng.advance(0.1);

        let mut rect = vec![0.0f32; n];
        assert!(eng.output_data(0, 0, &mut rect, 0)); // Rectangular FFT
        let (peak_bin, &peak_val) = rect
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert_eq!(
            peak_bin, target_bin,
            "FFT peak should land on bin {target_bin}, got {peak_bin}"
        );
        assert!(peak_val > 0.2, "FFT peak magnitude too low: {peak_val}");
        assert!(
            rect.iter().all(|&v| v >= 0.0),
            "FFT spectrum magnitudes must be non-negative (not raw signed waveform samples)"
        );

        // Control: Hanning window (window=3) widens the main lobe onto adjacent bins compared to
        // Rectangular (window=0), which has near-zero leakage on an exact bin-centered sine.
        let mut hann = vec![0.0f32; n];
        assert!(eng.output_data(0, 0, &mut hann, 3));
        let (hann_peak_bin, _) = hann
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert_eq!(hann_peak_bin, target_bin);
        assert!(
            rect[target_bin + 1] < 0.01 && hann[target_bin + 1] > 0.25,
            "FFTWindow must apply the requested window (rect[k+1]={}, hann[k+1]={})",
            rect[target_bin + 1],
            hann[target_bin + 1]
        );
    }

    #[test]
    fn spatial_rolloff_and_lowpass_filter_affect_mobile_engine_output() {
        let eng = Engine::new(ProjectAudioSettings::default(), false);
        let rate = eng.configuration().sample_rate;
        let clip_frames = 4096usize;
        // High-frequency 8 kHz tone so a 500 Hz low-pass filter strongly attenuates it.
        let samples: Vec<f32> = (0..clip_frames)
            .map(|i| (TAU * 8_000.0 * i as f32 / rate as f32).sin())
            .collect();
        eng.add_clip(2, unbound_audio::Clip::new(1, rate, samples));

        let frame = AudioFramePacket {
            delta_time: 1.0 / 60.0,
            listener_position: Vec3::default(),
            listener_forward: Vec3 {
                x: 0.0,
                y: 0.0,
                z: 1.0,
            },
            listener_up: Vec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            listener_velocity: Vec3::default(),
            listener_volume: 1.0,
            flags: frame_flags::HAS_LISTENER,
            filter_count: 0,
            listener_plan: 0,
            filters: std::ptr::null(),
            zone: AudioFilterDescriptor::default(),
            listener_matrix: unbound_audio::plugin::IDENTITY_MATRIX,
        };
        eng.frame(&frame);
        let mut scratch = vec![0.0f32; 512];
        eng.output_data(0, 0, &mut scratch, -1);

        let rms = |buf: &[f32]| -> f32 {
            (buf.iter().map(|s| s * s).sum::<f32>() / buf.len().max(1) as f32).sqrt()
        };

        // 1. Near 3D source (linear rolloff, min=1, max=10, dist=1 -> gain ~1.0), unfiltered.
        let mut near = unbound_audio::SourceParams::default();
        near.clip = 2;
        near.volume = 1.0;
        near.pitch = 1.0;
        near.spatial_blend = 1.0;
        near.min_distance = 1.0;
        near.max_distance = 10.0;
        near.rolloff_mode = unbound_audio::spatial::LINEAR;
        near.position = Vec3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        };
        near.flags = source_flags::LOOP;
        eng.update_source(20, near.clone());
        eng.source_command(
            20,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        );
        eng.frame(&frame);
        eng.advance(0.08);
        eng.output_data(0, 0, &mut scratch, -1);
        let near_rms = rms(&scratch);
        assert!(
            near_rms > 0.3,
            "expected strong near 3D signal, got {near_rms}"
        );

        // 2. Move source to far edge of linear rolloff (dist=9 -> ~11% gain).
        let mut far = near.clone();
        far.position = Vec3 {
            x: 0.0,
            y: 0.0,
            z: 9.0,
        };
        eng.update_source(20, far);
        eng.frame(&frame);
        eng.advance(0.08);
        eng.output_data(0, 0, &mut scratch, -1);
        let far_rms = rms(&scratch);
        assert!(
            far_rms < near_rms * 0.35,
            "spatial linear rolloff should attenuate far source (near={near_rms}, far={far_rms})"
        );

        // 3. Move back near, attach 500 Hz LowPass DSP filter -> 8 kHz tone strongly attenuated.
        let mut filtered = near;
        filtered.filters = vec![AudioFilterDescriptor {
            id: 1,
            kind: unbound_audio::protocol::filter_kind::LOWPASS,
            stage: 0,
            cutoff: 500.0,
            resonance: 1.0,
            ..Default::default()
        }];
        eng.update_source(20, filtered);
        eng.frame(&frame);
        eng.advance(0.08);
        eng.output_data(0, 0, &mut scratch, -1);
        let lp_rms = rms(&scratch);
        assert!(
            lp_rms < near_rms * 0.15,
            "500 Hz low-pass filter should strongly attenuate 8 kHz tone (dry={near_rms}, lp={lp_rms})"
        );
    }

    #[test]
    fn on_audio_filter_read_callback_invoked_on_unified_engine() {
        static CALLBACK_CALLS: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn test_cb(
            kind: i32,
            _id: u64,
            data: *mut f32,
            samples: i32,
            _channels: i32,
            _seq: i64,
        ) {
            if kind == unbound_audio::protocol::callback::SOURCE_FILTER
                && !data.is_null()
                && samples > 0
            {
                CALLBACK_CALLS.fetch_add(1, Ordering::Relaxed);
            }
        }
        CALLBACK_CALLS.store(0, Ordering::Relaxed);
        let eng = Engine::new(ProjectAudioSettings::default(), false);
        eng.set_callback(Some(test_cb));
        let rate = eng.configuration().sample_rate;
        eng.add_clip(3, unbound_audio::Clip::new(1, rate, vec![0.25; 4096]));

        let mut params = unbound_audio::SourceParams::default();
        params.clip = 3;
        params.volume = 1.0;
        params.pitch = 1.0;
        params.flags = source_flags::LOOP | source_flags::FILTER;
        let frame = AudioFramePacket {
            delta_time: 1.0 / 60.0,
            listener_position: Vec3::default(),
            listener_forward: Vec3 {
                x: 0.0,
                y: 0.0,
                z: 1.0,
            },
            listener_up: Vec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            listener_velocity: Vec3::default(),
            listener_volume: 1.0,
            flags: frame_flags::HAS_LISTENER,
            filter_count: 0,
            listener_plan: 0,
            filters: std::ptr::null(),
            zone: AudioFilterDescriptor::default(),
            listener_matrix: unbound_audio::plugin::IDENTITY_MATRIX,
        };
        eng.update_source(30, params);
        eng.source_command(
            30,
            AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            },
        );
        eng.frame(&frame);
        eng.advance(0.08);
        assert!(
            CALLBACK_CALLS.load(Ordering::Relaxed) > 0,
            "OnAudioFilterRead script filter callback must run on unified engine"
        );
    }

    fn build_pcm16_wav(channels: u16, sample_rate: u32, frames: usize) -> Vec<u8> {
        let data_bytes = (frames * usize::from(channels) * 2) as u32;
        let riff_size = 36 + data_bytes;
        let byte_rate = sample_rate * u32::from(channels) * 2;
        let block_align = channels * 2;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&riff_size.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for i in 0..frames {
            let phase = TAU * 440.0 * i as f32 / sample_rate as f32;
            let sample = (phase.sin() * 16384.0).round() as i16;
            for _ in 0..channels {
                wav.extend_from_slice(&sample.to_le_bytes());
            }
        }
        wav
    }

    static TEST_HOOK_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    #[test]
    fn mobile_project_clip_import_is_lazy_and_unloads_pcm_cleanly() {
        static TEST_PATH: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
        fn resolve_test_guid(guid: &str) -> Option<PathBuf> {
            if guid == "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" {
                TEST_PATH.get()?.lock().ok()?.clone()
            } else {
                None
            }
        }

        let _guard = TEST_HOOK_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir =
            std::env::temp_dir().join(format!("unbound-mobile-audio-lazy-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let wav_path = dir.join("tone_2s.wav");
        let frames = 48_000usize * 2;
        let channels = 2u16;
        let sample_rate = 48_000u32;
        let wav_bytes = build_pcm16_wav(channels, sample_rate, frames);
        std::fs::write(&wav_path, &wav_bytes).expect("write test wav");
        *TEST_PATH.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(wav_path.clone());
        let prev_hooks = current_hooks();
        set_platform_hooks(AudioPlatformHooks {
            resolve_project_clip: resolve_test_guid,
            resolve_project_clip_meta: default_resolve_clip_meta,
            log_error: default_log_error,
            platform_tag: "mobile-test",
        });

        let handle = 910_001u64;
        let source_handle = 910_002u64;
        ffi_release_clip(handle);
        ffi_release_source(source_handle);
        let baseline_bytes = engine().clip_memory().1;

        let guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let mut info = AudioClipInfo::default();
        let rc = unsafe { ffi_import_clip(handle, guid.as_ptr(), guid.len() as i32, &mut info) };
        assert_eq!(rc, 0, "ffi_import_clip should succeed");
        assert_eq!(info.frames, frames as i32);
        assert_eq!(info.channels, i32::from(channels));
        assert_eq!(info.frequency, sample_rate as i32);

        // Regression assertion: importing a project clip retains 0 PCM bytes until used.
        assert_eq!(
            engine().clip_memory().1,
            baseline_bytes,
            "unplayed project clip must retain 0 PCM bytes after ffi_import_clip"
        );

        // Positive control 1: explicit audio-load-clip hydrates PCM and returns exact samples.
        let load_reply = handle_audio_call("audio-load-clip", &format!(r#"{{"handle":{handle}}}"#))
            .expect("audio-load-clip handled")
            .expect("audio-load-clip ok");
        assert!(load_reply.contains("true"));
        let hydrated_bytes = engine().clip_memory().1 - baseline_bytes;
        assert_eq!(
            hydrated_bytes,
            frames * usize::from(channels) * std::mem::size_of::<i16>(),
            "hydrated PCM16 clip should occupy exact compacted i16 size"
        );
        let mut buf = vec![0.0f32; 16];
        let read_ok = unsafe { ffi_clip_data(handle, 0, buf.as_mut_ptr(), buf.len() as i32, 0) };
        assert_eq!(read_ok, 1);
        assert!(
            buf.iter().any(|&s| s.abs() > 0.1),
            "hydrated clip must contain non-zero waveform samples"
        );

        // Positive control 2: audio-unload-clip drops PCM back to 0 bytes while keeping metadata.
        let unload_reply =
            handle_audio_call("audio-unload-clip", &format!(r#"{{"handle":{handle}}}"#))
                .expect("audio-unload-clip handled")
                .expect("audio-unload-clip ok");
        assert!(unload_reply.contains("true"));
        assert_eq!(
            engine().clip_memory().1,
            baseline_bytes,
            "unloaded project clip must drop PCM back to 0 bytes"
        );

        // Positive control 3: PLAY on an unloaded clip re-hydrates lazily and preserves samples.
        let mut pkt: AudioSourcePacket = unsafe { std::mem::zeroed() };
        pkt.clip = handle;
        pkt.volume = 1.0;
        pkt.pitch = 1.0;
        unsafe {
            ffi_update_source(source_handle, &pkt);
            let play = AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            };
            ffi_source_command(source_handle, &play);
        }
        assert_eq!(
            engine().clip_memory().1 - baseline_bytes,
            hydrated_bytes,
            "PLAY must lazily re-hydrate unloaded project clip"
        );
        let mut rehydrated = vec![0.0f32; 16];
        let read_again = unsafe {
            ffi_clip_data(
                handle,
                0,
                rehydrated.as_mut_ptr(),
                rehydrated.len() as i32,
                0,
            )
        };
        assert_eq!(read_again, 1);
        assert_eq!(rehydrated, buf);

        // Positive control 4: header-only decode probes metadata without allocating clip PCM.
        let header_handle = 910_003u64;
        let before_header = engine().clip_memory().1;
        let mut header_info = AudioClipInfo::default();
        let hrc = unsafe {
            ffi_decode_clip(
                header_handle,
                wav_bytes.as_ptr(),
                wav_bytes.len() as i32,
                20, // WAV
                1,  // header_only
                &mut header_info,
            )
        };
        assert_eq!(hrc, 0);
        assert_eq!(header_info.frames, frames as i32);
        assert_eq!(header_info.channels, i32::from(channels));
        assert_eq!(header_info.frequency, sample_rate as i32);
        assert_eq!(engine().clip_memory().1, before_header);

        // Positive control 5: non-seekable probe fallback still counts exact frames with 0 samples.
        let probed = probe_with_symphonia_source(
            Box::new(symphonia::core::io::ReadOnlySource::new(Cursor::new(
                wav_bytes,
            ))),
            Some("wav"),
        )
        .expect("probe non-seekable wav");
        assert_eq!(probed.frames, frames);
        assert_eq!(probed.channels, usize::from(channels));
        assert_eq!(probed.frequency, sample_rate);
        assert!(probed.samples.is_empty());

        ffi_release_source(source_handle);
        ffi_release_clip(handle);
        ffi_release_clip(header_handle);

        // Positive control 6: repeated ensure_clip_ready_for_playback after a missing/corrupt source
        // consistently returns false (never flipping to true with 0 PCM samples on retry).
        let broken_handle = 910_004u64;
        let broken_info_rc =
            unsafe { ffi_import_clip(broken_handle, guid.as_ptr(), guid.len() as i32, &mut info) };
        assert_eq!(broken_info_rc, 0);
        std::fs::remove_file(&wav_path).unwrap();
        assert!(
            !ensure_clip_ready_for_playback(broken_handle),
            "first hydration attempt on missing file must fail"
        );
        assert!(
            !ensure_clip_ready_for_playback(broken_handle),
            "second hydration attempt must still return false instead of reporting Loaded"
        );
        ffi_release_clip(broken_handle);

        // Positive control 7: unsupported FSB5 encoding fails loudly at header_only probe time.
        let unsupported_fsb = {
            // Minimal valid FSB5 header with mode = 14 (OPUS, unsupported by fsb5::probe).
            let mut b = Vec::new();
            b.extend_from_slice(b"FSB5");
            b.extend_from_slice(&1u32.to_le_bytes()); // version 1
            b.extend_from_slice(&1u32.to_le_bytes()); // 1 subsound
            b.extend_from_slice(&8u32.to_le_bytes()); // sample headers size
            b.extend_from_slice(&0u32.to_le_bytes()); // name table size
            b.extend_from_slice(&4u32.to_le_bytes()); // data size
            b.extend_from_slice(&14u32.to_le_bytes()); // mode = OPUS (unsupported)
            b.extend_from_slice(&[0u8; 32]); // zero/hash/padding to 60-byte v1 header
            // 8-byte sample header: freq_idx=8 (44100 Hz) at bits 1..=4, channels_idx=0 (mono) at bit 5,
            // data_offset=0, samples=16 at bits 34..64.
            let sample_hdr: u64 = (8u64 << 1) | (16u64 << 34);
            b.extend_from_slice(&sample_hdr.to_le_bytes());
            b.extend_from_slice(&[0u8; 4]);
            b
        };
        let mut unsupported_info = AudioClipInfo::default();
        let unsupported_rc = unsafe {
            ffi_decode_clip(
                910_005u64,
                unsupported_fsb.as_ptr(),
                unsupported_fsb.len() as i32,
                0,
                1, // header_only
                &mut unsupported_info,
            )
        };
        assert_eq!(
            unsupported_rc, -1,
            "unsupported FSB5 codec must fail loudly at probe time"
        );

        set_platform_hooks(prev_hooks);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn build_mono_ima_adpcm_wav(sample_rate: u32, blocks: usize) -> (Vec<u8>, usize) {
        let block_align: u16 = 256;
        let samples_per_block: u16 = 505; // 1 header sample + 252 * 2 nibbles
        let total_frames = blocks * usize::from(samples_per_block);
        let data_bytes = (blocks * usize::from(block_align)) as u32;
        let byte_rate = (sample_rate * u32::from(block_align)) / u32::from(samples_per_block);
        // fmt chunk: 20 bytes (16 + 2 cbSize + 2 samplesPerBlock), fact chunk: 12 bytes
        let riff_size = 4 + (8 + 20) + (8 + 4) + (8 + data_bytes);
        let mut wav = Vec::with_capacity((8 + riff_size) as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&riff_size.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&20u32.to_le_bytes());
        wav.extend_from_slice(&0x0011u16.to_le_bytes()); // IMA ADPCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes()); // 4 bits per sample
        wav.extend_from_slice(&2u16.to_le_bytes()); // cbSize
        wav.extend_from_slice(&samples_per_block.to_le_bytes());
        wav.extend_from_slice(b"fact");
        wav.extend_from_slice(&4u32.to_le_bytes());
        wav.extend_from_slice(&(total_frames as u32).to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for b in 0..blocks {
            // 4-byte IMA block header: i16 predictor, u8 step_index (0..88), u8 reserved=0.
            let predictor: i16 = if b % 2 == 0 { 8000 } else { -8000 };
            wav.extend_from_slice(&predictor.to_le_bytes());
            wav.push(24u8); // step index
            wav.push(0u8);
            // 252 bytes of alternating positive/negative delta nibbles -> audible non-zero tone.
            for j in 0..252usize {
                wav.push(if (j % 4) < 2 { 0x33 } else { 0xBB });
            }
        }
        (wav, total_frames)
    }

    #[test]
    fn mobile_streaming_compressed_and_long_decompress_on_load_use_compressed_source_and_materialize_for_getdata()
     {
        static PATH_MAP: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
        static META_MAP: OnceLock<Mutex<HashMap<String, PackedAudioMeta>>> = OnceLock::new();
        static FILE_RESOLVE_CALLS: AtomicUsize = AtomicUsize::new(0);

        fn resolve_path(guid: &str) -> Option<PathBuf> {
            FILE_RESOLVE_CALLS.fetch_add(1, Ordering::Relaxed);
            PATH_MAP.get()?.lock().ok()?.get(guid).cloned()
        }
        fn resolve_meta(guid: &str) -> Option<PackedAudioMeta> {
            META_MAP.get()?.lock().ok()?.get(guid).cloned()
        }

        let _guard = TEST_HOOK_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "unbound-mobile-audio-stream-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);

        let rate = 48_000u32;
        let stream_frames = 48_000usize; // 1 s mono WAV marked Streaming (load_type = 2)
        let stream_wav = build_pcm16_wav(1, rate, stream_frames);
        let stream_path = dir.join("stream.wav");
        std::fs::write(&stream_path, &stream_wav).unwrap();

        let (adpcm_wav, adpcm_frames) = build_mono_ima_adpcm_wav(rate, 24);
        let cim_path = dir.join("cim_adpcm.wav");
        std::fs::write(&cim_path, &adpcm_wav).unwrap();

        let long_frames = LONG_DECOMPRESS_ON_LOAD_FRAMES + 4_096; // > 500_000 frames (~10.5 s)
        let long_wav = build_pcm16_wav(1, rate, long_frames);
        let long_path = dir.join("long_bgm.wav");
        std::fs::write(&long_path, &long_wav).unwrap();

        let short_frames = 8_192usize;
        let short_wav = build_pcm16_wav(1, rate, short_frames);
        let short_path = dir.join("short_sfx.wav");
        std::fs::write(&short_path, &short_wav).unwrap();

        let guid_stream = "11111111111111111111111111111111";
        let guid_cim = "22222222222222222222222222222222";
        let guid_long = "33333333333333333333333333333333";
        let guid_short = "44444444444444444444444444444444";

        {
            let mut paths = PATH_MAP
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap();
            paths.clear();
            paths.insert(guid_stream.into(), stream_path);
            paths.insert(guid_cim.into(), cim_path);
            paths.insert(guid_long.into(), long_path);
            paths.insert(guid_short.into(), short_path);

            let mut metas = META_MAP
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap();
            metas.clear();
            metas.insert(
                guid_stream.into(),
                PackedAudioMeta {
                    frames: stream_frames as i32,
                    channels: 1,
                    frequency: rate as i32,
                    load_type: 2, // Streaming
                    preload: 0,
                    load_in_background: 0,
                    ambisonic: 0,
                    compression_format: 1,
                    force_to_mono: false,
                    normalize: false,
                    sample_rate_setting: 0,
                    sample_rate_override: 0,
                    is_tracker: 0,
                },
            );
            metas.insert(
                guid_cim.into(),
                PackedAudioMeta {
                    frames: adpcm_frames as i32,
                    channels: 1,
                    frequency: rate as i32,
                    load_type: 1, // CompressedInMemory
                    preload: 1,
                    load_in_background: 0,
                    ambisonic: 0,
                    compression_format: 2, // ADPCM
                    force_to_mono: false,
                    normalize: false,
                    sample_rate_setting: 0,
                    sample_rate_override: 0,
                    is_tracker: 0,
                },
            );
            metas.insert(
                guid_long.into(),
                PackedAudioMeta {
                    frames: long_frames as i32,
                    channels: 1,
                    frequency: rate as i32,
                    load_type: 0, // DecompressOnLoad
                    preload: 1,
                    load_in_background: 1,
                    ambisonic: 0,
                    compression_format: 1,
                    force_to_mono: false,
                    normalize: false,
                    sample_rate_setting: 0,
                    sample_rate_override: 0,
                    is_tracker: 0,
                },
            );
            metas.insert(
                guid_short.into(),
                PackedAudioMeta {
                    frames: short_frames as i32,
                    channels: 1,
                    frequency: rate as i32,
                    load_type: 0, // DecompressOnLoad
                    preload: 1,
                    load_in_background: 1,
                    ambisonic: 0,
                    compression_format: 0,
                    force_to_mono: false,
                    normalize: false,
                    sample_rate_setting: 0,
                    sample_rate_override: 0,
                    is_tracker: 0,
                },
            );
        }

        let prev_hooks = current_hooks();
        set_platform_hooks(AudioPlatformHooks {
            resolve_project_clip: resolve_path,
            resolve_project_clip_meta: resolve_meta,
            log_error: default_log_error,
            platform_tag: "mobile-stream-test",
        });

        let h_stream = 920_001u64;
        let h_cim = 920_002u64;
        let h_long = 920_003u64;
        let h_short = 920_004u64;
        let src_handle = 920_010u64;
        for h in [h_stream, h_cim, h_long, h_short] {
            ffi_release_clip(h);
        }
        ffi_release_source(src_handle);
        let baseline_bytes = engine().clip_memory().1;

        // 1. Metadata fast-path: ffi_import_clip must not open/probe any file on disk.
        FILE_RESOLVE_CALLS.store(0, Ordering::Relaxed);
        let mut info = AudioClipInfo::default();
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h_stream,
                    guid_stream.as_ptr(),
                    guid_stream.len() as i32,
                    &mut info,
                )
            },
            0
        );
        assert_eq!(info.load_type, 2);
        assert_eq!(info.preload, 0);
        assert_eq!(
            unsafe { ffi_import_clip(h_cim, guid_cim.as_ptr(), guid_cim.len() as i32, &mut info) },
            0
        );
        assert_eq!(info.load_type, 1);
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h_long,
                    guid_long.as_ptr(),
                    guid_long.len() as i32,
                    &mut info,
                )
            },
            0
        );
        assert_eq!(info.load_type, 0);
        assert_eq!(info.load_in_background, 1);
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h_short,
                    guid_short.as_ptr(),
                    guid_short.len() as i32,
                    &mut info,
                )
            },
            0
        );
        assert_eq!(
            FILE_RESOLVE_CALLS.load(Ordering::Relaxed),
            0,
            "PackedAudioMeta fast path must avoid file resolution/probing during ffi_import_clip"
        );
        assert_eq!(engine().clip_memory().1, baseline_bytes);

        // 2. Streaming (load_type = 2): attaches CompressedClipSource with 0 resident bytes.
        let load_stream =
            handle_audio_call("audio-load-clip", &format!(r#"{{"handle":{h_stream}}}"#))
                .unwrap()
                .unwrap();
        assert!(load_stream.contains("true"));
        assert!(
            engine().is_clip_compressed(h_stream),
            "Streaming clip must attach CompressedClipSource"
        );
        assert_eq!(
            engine().clip_memory().1,
            baseline_bytes,
            "Streaming clip must hold 0 resident PCM bytes"
        );

        // 3. CompressedInMemory (load_type = 1): retains compact encoded bytes (< PCM16 size).
        let load_cim = handle_audio_call("audio-load-clip", &format!(r#"{{"handle":{h_cim}}}"#))
            .unwrap()
            .unwrap();
        assert!(load_cim.contains("true"));
        assert!(
            engine().is_clip_compressed(h_cim),
            "CompressedInMemory clip must attach bytes-backed CompressedClipSource"
        );
        let cim_resident = engine().clip_memory().1 - baseline_bytes;
        assert_eq!(
            cim_resident,
            adpcm_wav.len(),
            "CompressedInMemory clip should hold only compact encoded bytes, not expanded PCM"
        );
        assert!(cim_resident < adpcm_frames * std::mem::size_of::<i16>());

        // 4. Long DecompressOnLoad (> 500_000 frames): PLAY attaches CompressedClipSource (0 PCM bytes),
        //    AND subsequent GetData/SetData materializes full PCM on demand (Unity API contract!).
        let mut pkt: AudioSourcePacket = unsafe { std::mem::zeroed() };
        pkt.clip = h_long;
        pkt.volume = 1.0;
        pkt.pitch = 1.0;
        unsafe {
            ffi_update_source(src_handle, &pkt);
            let play = AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            };
            ffi_source_command(src_handle, &play);
        }
        assert!(
            engine().is_clip_compressed(h_long),
            "long DecompressOnLoad clip played before PCM hydration must start via CompressedClipSource"
        );
        assert_eq!(
            engine().clip_memory().1 - baseline_bytes,
            cim_resident,
            "long DecompressOnLoad streaming start must hold 0 resident PCM bytes"
        );

        // Control: GetData() on the long DecompressOnLoad clip materializes full PCM on demand.
        let mut samples = vec![0.0f32; 32];
        let read_ok =
            unsafe { ffi_clip_data(h_long, 0, samples.as_mut_ptr(), samples.len() as i32, 0) };
        assert_eq!(
            read_ok, 1,
            "GetData must succeed on long DecompressOnLoad clip"
        );
        assert!(
            !engine().is_clip_compressed(h_long),
            "GetData must materialize full PCM, replacing CompressedClipSource"
        );
        assert!(
            samples.iter().any(|&s| s.abs() > 0.1),
            "materialized PCM must contain exact non-zero sine samples"
        );
        let write_val = [0.75f32; 4];
        let mut write_buf = write_val;
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_long,
                    10,
                    write_buf.as_mut_ptr(),
                    write_buf.len() as i32,
                    1,
                )
            },
            1,
            "SetData must succeed after PCM materialization"
        );
        let mut read_back = [0.0f32; 4];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_long,
                    10,
                    read_back.as_mut_ptr(),
                    read_back.len() as i32,
                    0,
                )
            },
            1
        );
        for (a, b) in read_back.iter().zip(write_val.iter()) {
            assert!(
                (a - b).abs() < 1e-3,
                "SetData round-trip mismatch: {a} vs {b}"
            );
        }

        // 5. Async background prefetch ("audio-prefetch-clip" + "audio-clip-ready") installs PCM on worker.
        let prefetch_reply =
            handle_audio_call("audio-prefetch-clip", &format!(r#"{{"handle":{h_short}}}"#))
                .unwrap()
                .unwrap();
        assert!(prefetch_reply.contains("true"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let ready_reply =
                handle_audio_call("audio-clip-ready", &format!(r#"{{"handle":{h_short}}}"#))
                    .unwrap()
                    .unwrap();
            if ready_reply.contains("true") && engine().clip_backing_if_unloaded(h_short).is_none()
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "audio-prefetch-clip did not complete within 5 s"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            engine().clip_backing_if_unloaded(h_short).is_none(),
            "background audio prefetch must install PCM onto Engine"
        );

        ffi_release_source(src_handle);
        for h in [h_stream, h_cim, h_long, h_short] {
            ffi_release_clip(h);
        }
        let _ = clear_prefetched_audio_cache();
        set_platform_hooks(prev_hooks);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mobile_sample_rate_override_preload_false_reverse_pitch_and_prefetch_order_controls() {
        let _guard = TEST_HOOK_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = clear_prefetched_audio_cache();

        let dir = std::env::temp_dir().join(format!(
            "unbound_mobile_audio_controls_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let short_wav = dir.join("short_44k.wav");
        let long_wav = dir.join("long_44k.wav");
        // 44100 Hz, 1000 frames (~22 ms)
        std::fs::write(&short_wav, build_pcm16_wav(1, 44100, 1000)).unwrap();
        // 44100 Hz, > LONG_DECOMPRESS_ON_LOAD_FRAMES
        std::fs::write(
            &long_wav,
            build_pcm16_wav(1, 44100, LONG_DECOMPRESS_ON_LOAD_FRAMES + 4096),
        )
        .unwrap();

        let target_rate = 22050u32;
        let expected_resampled_frames = (1000u64 * target_rate as u64).div_ceil(44100) as i32;

        static FIXTURE_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
        *FIXTURE_DIR.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(dir.clone());

        fn resolve_ctrl_clip(guid: &str) -> Option<PathBuf> {
            let root = FIXTURE_DIR.get()?.lock().ok()?.clone()?;
            match guid {
                "10000000000000000000000000000001" | "10000000000000000000000000000002" => {
                    Some(root.join("short_44k.wav"))
                }
                "10000000000000000000000000000003" => Some(root.join("long_44k.wav")),
                _ => None,
            }
        }
        fn resolve_ctrl_meta(guid: &str) -> Option<PackedAudioMeta> {
            match guid {
                // Un-transcoded WAV with OverrideSampleRate = 22050 Hz (half of 44100 Hz).
                "10000000000000000000000000000001" => Some(PackedAudioMeta {
                    frames: (1000u64 * 22050u64).div_ceil(44100) as i32,
                    channels: 1,
                    frequency: 22050,
                    load_type: 0,
                    preload: 1,
                    load_in_background: 0,
                    ambisonic: 0,
                    compression_format: 0,
                    force_to_mono: false,
                    normalize: false,
                    sample_rate_setting: 2,
                    sample_rate_override: 22050,
                    is_tracker: 0,
                }),
                // preload == 0 must not eagerly prefetch or install PCM on ffi_import_clip.
                "10000000000000000000000000000002" => Some(PackedAudioMeta {
                    frames: 1000,
                    channels: 1,
                    frequency: 44100,
                    load_type: 0,
                    preload: 0,
                    load_in_background: 0,
                    ambisonic: 0,
                    compression_format: 0,
                    force_to_mono: false,
                    normalize: false,
                    sample_rate_setting: 0,
                    sample_rate_override: 0,
                    is_tracker: 0,
                }),
                // Long DecompressOnLoad clip played at negative pitch (reverse playback).
                "10000000000000000000000000000003" => Some(PackedAudioMeta {
                    frames: (LONG_DECOMPRESS_ON_LOAD_FRAMES + 4096) as i32,
                    channels: 1,
                    frequency: 44100,
                    load_type: 0,
                    preload: 1,
                    load_in_background: 0,
                    ambisonic: 0,
                    compression_format: 0,
                    force_to_mono: false,
                    normalize: false,
                    sample_rate_setting: 0,
                    sample_rate_override: 0,
                    is_tracker: 0,
                }),
                _ => None,
            }
        }
        fn noop_log(_: &str) {}

        let prev_hooks = current_hooks();
        set_platform_hooks(AudioPlatformHooks {
            resolve_project_clip: resolve_ctrl_clip,
            resolve_project_clip_meta: resolve_ctrl_meta,
            log_error: noop_log,
            platform_tag: "Test",
        });

        // 1. Sample rate override on un-transcoded clip resamples cleanly on decode (no stream mismatch).
        let h_resample = 9501u64;
        let guid_resample = "10000000000000000000000000000001";
        let mut info = AudioClipInfo::default();
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h_resample,
                    guid_resample.as_ptr(),
                    guid_resample.len() as i32,
                    &mut info,
                )
            },
            0
        );
        assert_eq!(info.frequency, 22050);
        assert_eq!(info.frames, expected_resampled_frames);
        assert!(ensure_clip_ready_for_playback(h_resample));
        assert!(
            !engine().is_clip_compressed(h_resample),
            "resampled clip must not attach compressed source"
        );
        let mut read_resampled = vec![0.0f32; expected_resampled_frames as usize];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_resample,
                    0,
                    read_resampled.as_mut_ptr(),
                    read_resampled.len() as i32,
                    0,
                )
            },
            1
        );
        assert!(read_resampled.iter().any(|&s| s.abs() > 1e-4));

        // 2. preload == 0 skips GUID prefetch and keeps clip unloaded after ffi_import_clip.
        let h_no_preload = 9502u64;
        let guid_no_preload = "10000000000000000000000000000002";
        prefetch_project_clip_by_guid(guid_no_preload);
        assert!(
            take_prefetched_pcm(guid_no_preload).is_none(),
            "preload==0 clip must not be prefetched into RAM"
        );
        let mut info_np = AudioClipInfo::default();
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h_no_preload,
                    guid_no_preload.as_ptr(),
                    guid_no_preload.len() as i32,
                    &mut info_np,
                )
            },
            0
        );
        assert_eq!(info_np.preload, 0);
        assert!(engine().clip_backing_if_unloaded(h_no_preload).is_some());

        // 3. Long DecompressOnLoad clip played with negative pitch materializes full PCM for reverse playback.
        let h_rev = 9503u64;
        let guid_rev = "10000000000000000000000000000003";
        let mut info_rev = AudioClipInfo::default();
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h_rev,
                    guid_rev.as_ptr(),
                    guid_rev.len() as i32,
                    &mut info_rev,
                )
            },
            0
        );
        let src_rev = 9603u64;
        let mut pkt: AudioSourcePacket = unsafe { std::mem::zeroed() };
        pkt.clip = h_rev;
        pkt.pitch = -1.0;
        pkt.volume = 1.0;
        unsafe { ffi_update_source(src_rev, &pkt) };
        let play_cmd = AudioSourceCommand {
            kind: command::PLAY,
            clip: h_rev,
            ..AudioSourceCommand::default()
        };
        unsafe { ffi_source_command(src_rev, &play_cmd) };
        assert!(
            !engine().is_clip_compressed(h_rev)
                && engine().clip_backing_if_unloaded(h_rev).is_none(),
            "reverse-pitch Play() on long DecompressOnLoad clip must materialize full PCM"
        );
        pkt.pitch = 1.0;
        unsafe { ffi_update_source(src_rev, &pkt) };

        // 4. store_prefetched_pcm / take_prefetched_pcm keeps prefetched_order free of stale entries.
        let pcm1 = unbound_audio::mixer::prepare_clip_pcm(vec![0.1f32; 64]);
        let pcm2 = unbound_audio::mixer::prepare_clip_pcm(vec![0.2f32; 64]);
        store_prefetched_pcm("aaaa", pcm1);
        store_prefetched_pcm("aaaa", pcm2);
        {
            let st = runtime().prefetch_state.lock().unwrap();
            assert_eq!(st.prefetched_order.len(), 1);
        }
        assert!(take_prefetched_pcm("aaaa").is_some());
        {
            let st = runtime().prefetch_state.lock().unwrap();
            assert!(st.prefetched_order.is_empty());
        }

        ffi_release_source(src_rev);
        for h in [h_resample, h_no_preload, h_rev] {
            ffi_release_clip(h);
        }
        let _ = clear_prefetched_audio_cache();
        set_platform_hooks(prev_hooks);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn build_stereo_sine_pcm(
        sample_rate: u32,
        frames: usize,
        freq_l: f32,
        freq_r: f32,
    ) -> Vec<f32> {
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / sample_rate as f32;
            samples.push((TAU * freq_l * t).sin() * 0.45);
            samples.push((TAU * freq_r * t).sin() * 0.35);
        }
        samples
    }

    #[test]
    fn mobile_ogg_vorbis_threshold_routes_long_to_compressed_and_short_to_compact_pcm16() {
        static OGG_PATHS: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
        fn resolve_ogg_path(guid: &str) -> Option<PathBuf> {
            OGG_PATHS.get()?.lock().ok()?.get(guid).cloned()
        }

        let _guard = TEST_HOOK_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = clear_prefetched_audio_cache();

        let dir = std::env::temp_dir().join(format!(
            "unbound-mobile-audio-ogg-threshold-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let rate = 44_100u32;
        // 4.0 s stereo 44.1 kHz => 176_400 frames => 705_600 bytes PCM16 (> 512 KiB threshold,
        // and well below LONG_DECOMPRESS_ON_LOAD_FRAMES = 500_000).
        let long_frames = rate as usize * 4;
        let long_pcm = build_stereo_sine_pcm(rate, long_frames, 330.0, 550.0);
        let long_ogg =
            unbound_bundle::vorbis::encode_ogg(2, rate, 0.35, &long_pcm).expect("encode long ogg");
        let long_pcm16_bytes = long_frames * 2 * std::mem::size_of::<i16>();
        assert!(long_pcm16_bytes > MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES);
        assert!(long_frames < LONG_DECOMPRESS_ON_LOAD_FRAMES);
        assert!(
            long_ogg.len() * 8 < long_pcm16_bytes,
            "encoded OGG ({} B) should be >8x smaller than PCM16 ({long_pcm16_bytes} B)",
            long_ogg.len()
        );

        // 1.0 s stereo 44.1 kHz => 44_100 frames => 176_400 bytes PCM16 (<= 512 KiB threshold).
        let short_frames = rate as usize;
        let short_pcm = build_stereo_sine_pcm(rate, short_frames, 880.0, 660.0);
        let short_ogg = unbound_bundle::vorbis::encode_ogg(2, rate, 0.35, &short_pcm)
            .expect("encode short ogg");
        let short_pcm16_bytes = short_frames * 2 * std::mem::size_of::<i16>();
        assert!(short_pcm16_bytes <= MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES);

        let long_path = dir.join("bgm_4s.ogg");
        let short_path = dir.join("sfx_1s.ogg");
        let wav_4s = build_pcm16_wav(2, rate, long_frames);
        assert!(
            wav_4s.len() >= long_pcm16_bytes,
            "uncompressed 4s PCM16 WAV must be at least as large as raw PCM16"
        );
        let wav_4s_path = dir.join("uncompressed_4s.wav");
        std::fs::write(&long_path, &long_ogg).unwrap();
        std::fs::write(&short_path, &short_ogg).unwrap();
        std::fs::write(&wav_4s_path, &wav_4s).unwrap();

        let guid_long = "55555555555555555555555555555551";
        let guid_short = "55555555555555555555555555555552";
        let guid_wav_4s = "55555555555555555555555555555553";
        {
            let mut map = OGG_PATHS
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap();
            map.clear();
            map.insert(guid_long.into(), long_path);
            map.insert(guid_short.into(), short_path);
            map.insert(guid_wav_4s.into(), wav_4s_path);
        }

        let prev_hooks = current_hooks();
        set_platform_hooks(AudioPlatformHooks {
            resolve_project_clip: resolve_ogg_path,
            resolve_project_clip_meta: default_resolve_clip_meta,
            log_error: default_log_error,
            platform_tag: "mobile-ogg-test",
        });

        let h_proj_long = 930_001u64;
        let h_proj_short = 930_002u64;
        let h_buf_long = 930_003u64;
        let h_buf_short = 930_004u64;
        let h_buf_rev = 930_005u64;
        let h_proj_wav_4s = 930_006u64;
        let h_buf_wav_4s = 930_007u64;
        let src_rev = 930_010u64;
        for h in [
            h_proj_long,
            h_proj_short,
            h_buf_long,
            h_buf_short,
            h_buf_rev,
            h_proj_wav_4s,
            h_buf_wav_4s,
        ] {
            ffi_release_clip(h);
        }
        ffi_release_source(src_rev);
        let baseline = engine().clip_memory().1;

        // 1. GUID prefetch must NOT eagerly decode long compressed OGG into full PCM.
        prefetch_project_clip_by_guid(guid_long);
        assert!(
            take_prefetched_pcm(guid_long).is_none(),
            "long compressed OGG (> 512 KiB PCM16) must not prefetch full PCM into RAM"
        );

        // 2. Project long OGG (load_type == 0, < 500k frames, > 512 KiB PCM16) streams via
        //    file-backed CompressedClipSource with 0 resident PCM bytes.
        let mut info = AudioClipInfo::default();
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h_proj_long,
                    guid_long.as_ptr(),
                    guid_long.len() as i32,
                    &mut info,
                )
            },
            0
        );
        assert_eq!(info.frames, long_frames as i32);
        assert_eq!(info.channels, 2);
        assert_eq!(info.frequency, rate as i32);
        assert!(ensure_clip_ready_for_playback(h_proj_long));
        assert!(
            engine().is_clip_compressed(h_proj_long),
            "4s stereo OGG (> 512 KiB PCM16) must route through CompressedClipSource"
        );
        assert_eq!(
            engine().clip_memory().1,
            baseline,
            "file-backed compressed OGG must retain 0 PCM bytes in RAM"
        );

        // 3. Project short OGG SFX (<= 512 KiB PCM16) stays on fast-path compact PCM16 (not F32!).
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h_proj_short,
                    guid_short.as_ptr(),
                    guid_short.len() as i32,
                    &mut info,
                )
            },
            0
        );
        assert_eq!(info.frames, short_frames as i32);
        assert_eq!(info.channels, 2);
        assert_eq!(info.frequency, rate as i32);
        assert!(ensure_clip_ready_for_playback(h_proj_short));
        assert!(
            !engine().is_clip_compressed(h_proj_short),
            "short 1s OGG SFX must stay fast-path PCM16"
        );
        let after_short_proj = engine().clip_memory().1;
        assert_eq!(
            after_short_proj - baseline,
            short_pcm16_bytes,
            "short OGG SFX must compact to exact PCM16 size (half of F32)"
        );

        // 4. In-memory ffi_decode_clip for long OGG uses add_clip_compressed(), keeping only
        //    compact OGG bytes in RAM while GetData matches full Symphonia decode.
        let mut buf_info = AudioClipInfo::default();
        assert_eq!(
            unsafe {
                ffi_decode_clip(
                    h_buf_long,
                    long_ogg.as_ptr(),
                    long_ogg.len() as i32,
                    14, // OGGVORBIS
                    0,
                    &mut buf_info,
                )
            },
            0
        );
        assert_eq!(buf_info.frames, long_frames as i32);
        assert_eq!(buf_info.channels, 2);
        assert_eq!(buf_info.frequency, rate as i32);
        assert!(
            engine().is_clip_compressed(h_buf_long),
            "ffi_decode_clip on long OGG must register via add_clip_compressed()"
        );
        let after_buf_long = engine().clip_memory().1;
        assert_eq!(
            after_buf_long - after_short_proj,
            long_ogg.len(),
            "compressed decoded OGG must retain only raw OGG bytes, not full PCM16"
        );

        // Verify GetData on compressed decoded OGG matches full Symphonia decode bit-accurately
        // at frame 0, short-preroll, mid-file, and near-end offsets without growing resident RAM.
        let ref_decoded =
            decode_with_symphonia_source(Box::new(Cursor::new(long_ogg.clone())), Some("ogg"))
                .expect("reference full OGG decode");
        let sample_count = 512usize * 2;
        let mut got = vec![0.0f32; sample_count];
        for offset_frame in [0usize, 100, 22_050, 88_200, long_frames - 1024] {
            assert_eq!(
                unsafe {
                    ffi_clip_data(
                        h_buf_long,
                        offset_frame as i32,
                        got.as_mut_ptr(),
                        got.len() as i32,
                        0,
                    )
                },
                1
            );
            assert!(
                engine().is_clip_compressed(h_buf_long),
                "GetData on ffi_decode_clip compressed OGG must not materialize full PCM"
            );
            assert_eq!(
                engine().clip_memory().1,
                after_buf_long,
                "GetData on compressed OGG must not grow resident clip memory"
            );
            let ref_slice = &ref_decoded.samples[offset_frame * 2..offset_frame * 2 + sample_count];
            let max_diff = got
                .iter()
                .zip(ref_slice.iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(
                max_diff < 1e-5,
                "compressed OGG GetData at frame {offset_frame} must match full PCM decode (max_diff={max_diff})"
            );
        }

        // Control: SetData on ffi_decode_clip compressed OGG materializes compact PCM16 and drops
        // the lazy CompressedBytes entry so raw OGG bytes are not retained alongside PCM16.
        let mut write_vals = [0.5f32, -0.5, 0.25, -0.25];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_buf_long,
                    64,
                    write_vals.as_mut_ptr(),
                    write_vals.len() as i32,
                    1,
                )
            },
            1
        );
        assert!(!engine().is_clip_compressed(h_buf_long));
        assert!(
            !runtime()
                .lazy_sources
                .lock()
                .unwrap()
                .contains_key(&h_buf_long),
            "materializing CompressedBytes for SetData must drop raw OGG lazy source"
        );
        let mut read_back = [0.0f32; 4];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_buf_long,
                    64,
                    read_back.as_mut_ptr(),
                    read_back.len() as i32,
                    0,
                )
            },
            1
        );
        assert_eq!(read_back, write_vals);

        // 5. Short OGG buffer via ffi_decode_clip stays fast-path compact PCM16.
        let before_buf_short = engine().clip_memory().1;
        assert_eq!(
            unsafe {
                ffi_decode_clip(
                    h_buf_short,
                    short_ogg.as_ptr(),
                    short_ogg.len() as i32,
                    14,
                    0,
                    &mut buf_info,
                )
            },
            0
        );
        assert!(!engine().is_clip_compressed(h_buf_short));
        assert_eq!(
            engine().clip_memory().1 - before_buf_short,
            short_pcm16_bytes
        );

        // 6. Reverse pitch on compressed ffi_decode_clip OGG upgrades cleanly to compact PCM16.
        assert_eq!(
            unsafe {
                ffi_decode_clip(
                    h_buf_rev,
                    long_ogg.as_ptr(),
                    long_ogg.len() as i32,
                    14,
                    0,
                    &mut buf_info,
                )
            },
            0
        );
        assert!(engine().is_clip_compressed(h_buf_rev));
        let mut pkt: AudioSourcePacket = unsafe { std::mem::zeroed() };
        pkt.clip = h_buf_rev;
        pkt.pitch = -1.0;
        pkt.volume = 1.0;
        unsafe { ffi_update_source(src_rev, &pkt) };
        assert!(
            !engine().is_clip_compressed(h_buf_rev),
            "negative pitch must materialize compressed decoded OGG for reverse playback"
        );
        assert!(
            !runtime()
                .lazy_sources
                .lock()
                .unwrap()
                .contains_key(&h_buf_rev),
            "reverse-pitch materialization must drop duplicate CompressedBytes lazy source"
        );

        // 7. Control: uncompressed 4s stereo PCM16 WAV (> 512 KiB, < 500_000 frames) stays on
        //    fast-path PCM16 for both project import and in-memory decode (the 512 KiB threshold
        //    only routes genuinely compressed assets whose encoded size is smaller than PCM16).
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h_proj_wav_4s,
                    guid_wav_4s.as_ptr(),
                    guid_wav_4s.len() as i32,
                    &mut info,
                )
            },
            0
        );
        assert!(ensure_clip_ready_for_playback(h_proj_wav_4s));
        assert!(
            !engine().is_clip_compressed(h_proj_wav_4s),
            "uncompressed 4s PCM16 WAV (< 500k frames) must stay fast-path PCM16 on project import"
        );
        assert_eq!(
            unsafe {
                ffi_decode_clip(
                    h_buf_wav_4s,
                    wav_4s.as_ptr(),
                    wav_4s.len() as i32,
                    20, // WAV
                    0,
                    &mut buf_info,
                )
            },
            0
        );
        assert!(
            !engine().is_clip_compressed(h_buf_wav_4s),
            "uncompressed 4s PCM16 WAV must stay fast-path PCM16 on ffi_decode_clip"
        );

        ffi_release_source(src_rev);
        for h in [
            h_proj_long,
            h_proj_short,
            h_buf_long,
            h_buf_short,
            h_buf_rev,
            h_proj_wav_4s,
            h_buf_wav_4s,
        ] {
            ffi_release_clip(h);
        }
        let _ = clear_prefetched_audio_cache();
        set_platform_hooks(prev_hooks);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vorbis_compressed_decoder_edge_cases_mono_seek_wrap_and_overshoot() {
        let rate = 44_100u32;
        let frames = rate as usize * 4;
        let pcm = build_stereo_sine_pcm(rate, frames, 293.66, 440.0);
        let ogg: Arc<[u8]> =
            Arc::from(unbound_bundle::vorbis::encode_ogg(2, rate, 0.35, &pcm).expect("encode ogg"));
        let ref_stereo = decode_with_symphonia_source(
            Box::new(ArcSliceSource::new(Arc::clone(&ogg))),
            Some("ogg"),
        )
        .expect("reference stereo decode");
        let ref_mono = unbound_assets::audio_stream::downmix(&ref_stereo.samples, 2, false);

        // 1. force_to_mono = true: initial read, seek(0) after reading, mid-file seek, near-EOF
        //    seek, and past-EOF seek.
        let backing = AudioStreamBacking::Bytes {
            data: Arc::clone(&ogg),
            extension: Some("ogg".to_string()),
        };
        let mut mono_dec = VorbisCompressedDecoder::try_open(backing.clone(), true)
            .expect("VorbisCompressedDecoder::try_open(force_to_mono=true)");
        assert_eq!(mono_dec.source_channels(), 2);
        assert_eq!(mono_dec.out_channels(), 1);
        assert_eq!(mono_dec.sample_rate(), rate);

        let mut mono_buf = vec![0.0f32; 512];
        assert_eq!(mono_dec.read_frames(&mut mono_buf), 512);
        let diff0 = mono_buf
            .iter()
            .zip(ref_mono[..512].iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(diff0 < 1e-5, "mono initial read diff={diff0}");

        for offset in [0usize, 128, 22_050, frames - 512] {
            mono_dec.seek(offset).expect("mono seek");
            assert_eq!(mono_dec.read_frames(&mut mono_buf), 512);
            let diff = mono_buf
                .iter()
                .zip(ref_mono[offset..offset + 512].iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(
                diff < 1e-5,
                "mono VorbisCompressedDecoder seek({offset}) diff={diff}"
            );
        }

        // Past-EOF seek must cleanly report 0 frames without panicking or wrapping.
        mono_dec.seek(frames + 4096).expect("past-EOF seek");
        assert_eq!(mono_dec.read_frames(&mut mono_buf), 0);

        // 2. Seek overshoot recovery: seeking with 0 preroll causes the post-reset Vorbis MDCT
        //    priming packet to emit 0 frames and the next emitted packet to have
        //    `emitted_ts > target_ts`; decoder must fall back to reopen+skip cleanly instead of
        //    wrapping a negative skip count.
        let mut stereo_dec =
            VorbisCompressedDecoder::try_open(backing, false).expect("stereo Vorbis decoder");
        let overshoot_frame = 44_100usize;
        stereo_dec
            .seek_with_preroll(overshoot_frame, 0)
            .expect("zero-preroll seek");
        let mut stereo_buf = vec![0.0f32; 512 * 2];
        assert_eq!(stereo_dec.read_frames(&mut stereo_buf), 512);
        let overshoot_diff = stereo_buf
            .iter()
            .zip(ref_stereo.samples[overshoot_frame * 2..(overshoot_frame + 512) * 2].iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            overshoot_diff < 1e-5,
            "seek overshoot fallback must decode exact samples (diff={overshoot_diff})"
        );

        // 3. AudioClip.GetData wrap across clip end -> frame 0 on compressed OGG clip.
        let h_wrap = 935_001u64;
        ffi_release_clip(h_wrap);
        let mut info = AudioClipInfo::default();
        assert_eq!(
            unsafe { ffi_decode_clip(h_wrap, ogg.as_ptr(), ogg.len() as i32, 14, 0, &mut info,) },
            0
        );
        assert!(engine().is_clip_compressed(h_wrap));
        let tail_frames = 256usize;
        let head_frames = 256usize;
        let mut wrapped = vec![0.0f32; (tail_frames + head_frames) * 2];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_wrap,
                    (frames - tail_frames) as i32,
                    wrapped.as_mut_ptr(),
                    wrapped.len() as i32,
                    0,
                )
            },
            1
        );
        assert!(engine().is_clip_compressed(h_wrap));
        let tail_diff = wrapped[..tail_frames * 2]
            .iter()
            .zip(ref_stereo.samples[(frames - tail_frames) * 2..frames * 2].iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        let head_diff = wrapped[tail_frames * 2..]
            .iter()
            .zip(ref_stereo.samples[..head_frames * 2].iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            tail_diff < 1e-5 && head_diff < 1e-5,
            "compressed OGG GetData wrap must match both tail (diff={tail_diff}) and wrapped head (diff={head_diff})"
        );
        ffi_release_clip(h_wrap);
    }

    #[test]
    fn mobile_open_bundle_fsb5_unload_and_rehydrate_all_paths() {
        let _guard = TEST_HOOK_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let rate = 44_100u32;
        let frames = 8_192usize;
        let channels = 2usize;
        let pcm = build_stereo_sine_pcm(rate, frames, 440.0, 660.0);
        let fsb_bytes = unbound_bundle::fsb5::encode_vorbis(channels, rate, 0.4, &pcm)
            .expect("encode FSB5 Vorbis");
        let raw_bundle = unbound_bundle::bundle::Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: vec![unbound_bundle::bundle::BundleFile {
                path: "CAB-audio.resS".to_string(),
                flags: 0,
                data: fsb_bytes.clone(),
            }],
        }
        .write();
        let opened: serde_json::Value =
            serde_json::from_str(&crate::bundles::open_owned(raw_bundle, 0).expect("open bundle"))
                .unwrap();
        let bundle_id = opened["id"].as_u64().unwrap();
        let bundle_key = format!("bundle:{bundle_id}/CAB-audio.resS:0:{}:0", fsb_bytes.len());

        let h = 945_001u64;
        ffi_release_clip(h);
        let baseline = engine().clip_memory().1;
        let expected_pcm16_bytes = frames * channels * std::mem::size_of::<i16>();

        let mut info = AudioClipInfo::default();
        assert_eq!(
            unsafe { ffi_import_clip(h, bundle_key.as_ptr(), bundle_key.len() as i32, &mut info) },
            0
        );
        assert_eq!(info.frames, frames as i32);
        assert_eq!(info.channels, channels as i32);
        assert_eq!(info.frequency, rate as i32);
        assert!(runtime().lazy_sources.lock().unwrap().contains_key(&h));
        assert_eq!(engine().clip_memory().1, baseline);

        // Initial hydration decodes to compact PCM16 and drops raw FSB5 from lazy_sources.
        assert!(ensure_clip_ready_for_playback(h));
        assert!(!runtime().lazy_sources.lock().unwrap().contains_key(&h));
        assert_eq!(engine().clip_memory().1 - baseline, expected_pcm16_bytes);

        let mut ref_buf = vec![0.0f32; 128];
        assert_eq!(
            unsafe { ffi_clip_data(h, 0, ref_buf.as_mut_ptr(), ref_buf.len() as i32, 0) },
            1
        );
        assert!(ref_buf.iter().any(|&s| s.abs() > 0.1));

        // 1. Unload while bundle is open -> succeeds, frees PCM, then re-hydrate via
        //    ensure_clip_ready_for_playback directly from the open bundle (still no lazy_sources).
        let unload_open = handle_audio_call("audio-unload-clip", &format!(r#"{{"handle":{h}}}"#))
            .unwrap()
            .unwrap();
        assert!(
            unload_open.contains("true"),
            "audio-unload-clip must succeed while backing AssetBundle is open: {unload_open}"
        );
        assert_eq!(engine().clip_memory().1, baseline);
        assert!(ensure_clip_ready_for_playback(h));
        assert!(!runtime().lazy_sources.lock().unwrap().contains_key(&h));
        assert_eq!(engine().clip_memory().1 - baseline, expected_pcm16_bytes);
        let mut got = vec![0.0f32; 128];
        assert_eq!(
            unsafe { ffi_clip_data(h, 0, got.as_mut_ptr(), got.len() as i32, 0) },
            1
        );
        assert_eq!(got, ref_buf);

        // 2. Unload while bundle is open -> re-hydrate directly via ffi_clip_data
        //    (ensure_clip_pcm_materialized path).
        let unload_2 = handle_audio_call("audio-unload-clip", &format!(r#"{{"handle":{h}}}"#))
            .unwrap()
            .unwrap();
        assert!(unload_2.contains("true"));
        assert_eq!(engine().clip_memory().1, baseline);
        got.fill(0.0);
        assert_eq!(
            unsafe { ffi_clip_data(h, 0, got.as_mut_ptr(), got.len() as i32, 0) },
            1
        );
        assert_eq!(got, ref_buf);
        assert!(!runtime().lazy_sources.lock().unwrap().contains_key(&h));
        assert_eq!(engine().clip_memory().1 - baseline, expected_pcm16_bytes);

        // 3. Unload while bundle is open -> re-hydrate asynchronously via prefetch_clip_handle.
        let unload_3 = handle_audio_call("audio-unload-clip", &format!(r#"{{"handle":{h}}}"#))
            .unwrap()
            .unwrap();
        assert!(unload_3.contains("true"));
        assert_eq!(engine().clip_memory().1, baseline);
        assert!(prefetch_clip_handle(h));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if is_clip_ready(h) && engine().clip_backing_if_unloaded(h).is_none() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "open-bundle FSB5 re-prefetch did not complete within 5 s"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!runtime().lazy_sources.lock().unwrap().contains_key(&h));
        assert_eq!(engine().clip_memory().1 - baseline, expected_pcm16_bytes);
        got.fill(0.0);
        assert_eq!(
            unsafe { ffi_clip_data(h, 0, got.as_mut_ptr(), got.len() as i32, 0) },
            1
        );
        assert_eq!(got, ref_buf);

        // 4. Close the bundle (AssetBundle.Unload(false)):
        //    - audio-unload-clip must now refuse to unload the sole resident PCM copy.
        //    - ffi_import_clip with the SAME key succeeds and preserves resident PCM.
        //    - ffi_import_clip with a DIFFERENT closed bundle key on the same handle must fail!
        crate::bundles::close(bundle_id);
        let unload_closed = handle_audio_call("audio-unload-clip", &format!(r#"{{"handle":{h}}}"#))
            .unwrap()
            .unwrap();
        assert!(unload_closed.contains("false"));
        assert_eq!(engine().clip_memory().1 - baseline, expected_pcm16_bytes);

        let mut reload_info = AudioClipInfo::default();
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h,
                    bundle_key.as_ptr(),
                    bundle_key.len() as i32,
                    &mut reload_info,
                )
            },
            0
        );
        assert_eq!(reload_info.frames, frames as i32);

        let wrong_key = "bundle:999997/different.resS:0:128:0";
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h,
                    wrong_key.as_ptr(),
                    wrong_key.len() as i32,
                    &mut reload_info,
                )
            },
            -1,
            "closed-bundle fallback must reject a different bundle key on an existing handle"
        );

        ffi_release_clip(h);
    }

    #[test]
    fn mobile_fsb5_decode_drops_duplicate_lazy_source_and_preserves_closed_bundle_pcm() {
        let _guard = TEST_HOOK_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let rate = 44_100u32;
        let frames = 8_192usize;
        let channels = 2usize;
        let pcm = build_stereo_sine_pcm(rate, frames, 440.0, 660.0);
        let fsb_pcm16: Arc<[u8]> =
            Arc::from(unbound_bundle::fsb5::encode_pcm16(channels, rate, &pcm));
        let fsb_vorbis: Arc<[u8]> = Arc::from(
            unbound_bundle::fsb5::encode_vorbis(channels, rate, 0.4, &pcm)
                .expect("encode FSB5 Vorbis"),
        );

        let h_sync = 940_001u64;
        let h_prefetch = 940_002u64;
        ffi_release_clip(h_sync);
        ffi_release_clip(h_prefetch);
        let baseline = engine().clip_memory().1;

        let rt = runtime();
        let closed_key = "bundle:999999/closed.resS:0:128:0";
        // Simulate ffi_import_clip("bundle:...") registering an unloaded FSB5 clip.
        rt.bundle_meta.lock().unwrap().insert(
            h_sync,
            BundleClipMeta {
                key: closed_key.to_string(),
                frames: frames as i32,
                channels: channels as i32,
                frequency: rate as i32,
                ambisonic: 0,
            },
        );
        rt.lazy_sources.lock().unwrap().insert(
            h_sync,
            LazyClipSource::Fsb5 {
                bytes: Arc::clone(&fsb_pcm16),
                subsound: 0,
            },
        );
        rt.engine.add_backed_clip(
            h_sync,
            unbound_audio::Clip::unloaded(channels, rate, frames),
            closed_key.to_string(),
        );
        assert_eq!(Arc::strong_count(&fsb_pcm16), 2);
        assert_eq!(engine().clip_memory().1, baseline);

        // 1. Synchronous hydration decodes PCM16 and immediately drops the raw FSB5 Arc<[u8]>.
        assert!(ensure_clip_ready_for_playback(h_sync));
        assert!(
            !rt.lazy_sources.lock().unwrap().contains_key(&h_sync),
            "FSB5 lazy_sources entry must be removed after PCM16 decode"
        );
        assert_eq!(
            Arc::strong_count(&fsb_pcm16),
            1,
            "raw FSB5 Arc<[u8]> must have no remaining runtime references after PCM16 upload"
        );
        let expected_pcm16_bytes = frames * channels * std::mem::size_of::<i16>();
        assert_eq!(engine().clip_memory().1 - baseline, expected_pcm16_bytes);

        let mut read_buf = vec![0.0f32; 64];
        assert_eq!(
            unsafe { ffi_clip_data(h_sync, 0, read_buf.as_mut_ptr(), read_buf.len() as i32, 0) },
            1
        );
        assert!(read_buf.iter().any(|&s| s.abs() > 0.1));

        // 2. Closed-bundle controls after FSB5 drop:
        //    - audio-unload-clip must not destroy the sole PCM copy when the bundle is closed.
        let unload_reply =
            handle_audio_call("audio-unload-clip", &format!(r#"{{"handle":{h_sync}}}"#))
                .unwrap()
                .unwrap();
        assert!(
            unload_reply.contains("false"),
            "audio-unload-clip must keep PCM when bundle is closed and raw FSB5 was dropped"
        );
        assert_eq!(engine().clip_memory().1 - baseline, expected_pcm16_bytes);

        //    - AudioSettings.Reset reload (ffi_import_clip on closed bundle) keeps resident PCM.
        let mut reset_info = AudioClipInfo::default();
        assert_eq!(
            unsafe {
                ffi_import_clip(
                    h_sync,
                    closed_key.as_ptr(),
                    closed_key.len() as i32,
                    &mut reset_info,
                )
            },
            0
        );
        assert_eq!(reset_info.frames, frames as i32);
        assert_eq!(reset_info.channels, channels as i32);
        assert_eq!(reset_info.frequency, rate as i32);
        let mut after_reset = vec![0.0f32; 64];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_sync,
                    0,
                    after_reset.as_mut_ptr(),
                    after_reset.len() as i32,
                    0,
                )
            },
            1
        );
        assert_eq!(after_reset, read_buf);

        // 3. Background prefetch of an FSB5 Vorbis clip compacts to PCM16 and drops raw FSB5.
        let vorbis_key = "bundle:999998/closed_v.resS:0:128:0";
        rt.bundle_meta.lock().unwrap().insert(
            h_prefetch,
            BundleClipMeta {
                key: vorbis_key.to_string(),
                frames: frames as i32,
                channels: channels as i32,
                frequency: rate as i32,
                ambisonic: 0,
            },
        );
        rt.lazy_sources.lock().unwrap().insert(
            h_prefetch,
            LazyClipSource::Fsb5 {
                bytes: Arc::clone(&fsb_vorbis),
                subsound: 0,
            },
        );
        rt.engine.add_backed_clip(
            h_prefetch,
            unbound_audio::Clip::unloaded(channels, rate, frames),
            vorbis_key.to_string(),
        );
        assert_eq!(Arc::strong_count(&fsb_vorbis), 2);
        assert!(prefetch_clip_handle(h_prefetch));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if is_clip_ready(h_prefetch) && rt.engine.clip_backing_if_unloaded(h_prefetch).is_none()
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "FSB5 prefetch did not complete within 5 s"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            !rt.lazy_sources.lock().unwrap().contains_key(&h_prefetch),
            "FSB5 prefetch must drop lazy_sources entry after PCM16 upload"
        );
        assert_eq!(
            Arc::strong_count(&fsb_vorbis),
            1,
            "FSB5 Vorbis Arc<[u8]> must be released after background PCM16 decode"
        );
        assert_eq!(
            engine().clip_memory().1 - baseline,
            expected_pcm16_bytes * 2,
            "FSB5 Vorbis clip must compact to PCM16 (not F32)"
        );

        ffi_release_clip(h_sync);
        ffi_release_clip(h_prefetch);
    }

    #[test]
    fn mobile_long_fsb5_streams_via_compressed_source_and_materializes_on_get_data() {
        let _guard = TEST_HOOK_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let rt = runtime();
        let baseline = engine().clip_memory().1;

        // 4 seconds stereo @ 44.1 kHz -> 705.6 KiB PCM16 (> 512 KiB threshold), Vorbis-compressed
        // to ~45 KiB so it MUST route through `Fsb5CompressedSource` -> `DecodeWorker` instead of
        // synchronously decoding full PCM on the main thread.
        let rate = 44_100u32;
        let channels = 2usize;
        let frames = 176_400usize;
        let mut pcm = Vec::with_capacity(frames * channels);
        for i in 0..frames {
            let t = i as f32 / rate as f32;
            pcm.push(0.45 * (2.0 * std::f32::consts::PI * 330.0 * t).sin());
            pcm.push(0.35 * (2.0 * std::f32::consts::PI * 495.0 * t).cos());
        }
        let fsb_vorbis: Arc<[u8]> =
            Arc::from(unbound_bundle::fsb5::encode_vorbis(channels, rate, 0.4, &pcm).unwrap());
        let full_pcm16_bytes = frames * channels * 2;
        assert!(full_pcm16_bytes > MOBILE_COMPRESSED_PCM_THRESHOLD_BYTES);
        assert!(fsb_vorbis.len() < full_pcm16_bytes / 4);

        // 1. Bundle/lazy long FSB5 clip attaches `Fsb5CompressedSource` without full PCM decode.
        let h_bundle = 99_401u64;
        let key = "bundle:999995/bgm.resS:0:128:0";
        rt.bundle_meta.lock().unwrap().insert(
            h_bundle,
            BundleClipMeta {
                key: key.to_string(),
                frames: frames as i32,
                channels: channels as i32,
                frequency: rate as i32,
                ambisonic: 0,
            },
        );
        rt.lazy_sources.lock().unwrap().insert(
            h_bundle,
            LazyClipSource::Fsb5 {
                bytes: Arc::clone(&fsb_vorbis),
                subsound: 0,
            },
        );
        rt.engine.add_backed_clip(
            h_bundle,
            unbound_audio::Clip::unloaded(channels, rate, frames),
            key.to_string(),
        );

        assert!(ensure_clip_ready_for_playback(h_bundle));
        assert!(
            rt.engine.is_clip_compressed(h_bundle),
            "long compressed FSB5 clip must attach CompressedClipSource instead of decoding full PCM on main thread"
        );
        let compressed_resident = engine().clip_memory().1 - baseline;
        assert_eq!(
            compressed_resident,
            fsb_vorbis.len(),
            "compressed FSB5 clip resident memory should equal encoded bytes, not full PCM16"
        );

        // GetData reads directly from the streaming FSB5 source without materializing full PCM.
        let mut read_buf = vec![0.0f32; 128];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_bundle,
                    1024,
                    read_buf.as_mut_ptr(),
                    read_buf.len() as i32,
                    0,
                )
            },
            1
        );
        assert!(
            read_buf.iter().any(|s| s.abs() > 0.01),
            "streaming GetData must return decoded audio samples"
        );
        assert!(
            rt.engine.is_clip_compressed(h_bundle),
            "GetData on compressed FSB5 clip should stream without eagerly materializing full PCM"
        );

        // Control: SetData upgrades compressed FSB5 to materialized compact PCM16 on demand.
        let mut write_buf = vec![0.25f32; 16];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_bundle,
                    64,
                    write_buf.as_mut_ptr(),
                    write_buf.len() as i32,
                    1,
                )
            },
            1
        );
        assert!(
            !rt.engine.is_clip_compressed(h_bundle),
            "SetData must upgrade compressed FSB5 clip to materialized PCM"
        );
        let mut verify_buf = vec![0.0f32; 16];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_bundle,
                    64,
                    verify_buf.as_mut_ptr(),
                    verify_buf.len() as i32,
                    0,
                )
            },
            1
        );
        assert!((verify_buf[0] - 0.25).abs() < 1e-3);

        // 2. ffi_decode_clip on raw long FSB5 attaches CompressedClipSource directly.
        let h_raw = 99_402u64;
        let mut info = AudioClipInfo::default();
        assert_eq!(
            unsafe {
                ffi_decode_clip(
                    h_raw,
                    fsb_vorbis.as_ptr(),
                    fsb_vorbis.len() as i32,
                    0,
                    0,
                    &mut info,
                )
            },
            0
        );
        assert_eq!(info.frames, frames as i32);
        assert!(
            rt.engine.is_clip_compressed(h_raw),
            "ffi_decode_clip on long FSB5 must register CompressedClipSource without synchronous full decode"
        );

        // 3. Project `.fsb` file on disk opens via `try_open_mobile_compressed_source` with 0 resident bytes.
        static TEST_FSB5_PATH: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
        fn resolve_test_fsb5(g: &str) -> Option<PathBuf> {
            if g != "fsb5streamtestguid00000000000001" {
                return None;
            }
            TEST_FSB5_PATH
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        }
        let tmp = std::env::temp_dir().join(format!(
            "unbound-mobile-fsb5-stream-{}.fsb",
            std::process::id()
        ));
        std::fs::write(&tmp, &*fsb_vorbis).unwrap();
        *TEST_FSB5_PATH
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(tmp.clone());
        let prev_hooks = current_hooks();
        let test_guid = "fsb5streamtestguid00000000000001";
        set_platform_hooks(AudioPlatformHooks {
            resolve_project_clip: resolve_test_fsb5,
            ..prev_hooks
        });
        let meta = PackedAudioMeta {
            load_type: 0,
            preload: 1,
            load_in_background: 0,
            ambisonic: 0,
            compression_format: 1,
            is_tracker: 0,
            force_to_mono: false,
            normalize: true,
            sample_rate_setting: 0,
            sample_rate_override: 0,
            frames: frames as i32,
            channels: channels as i32,
            frequency: rate as i32,
        };
        let src =
            try_open_mobile_compressed_source(test_guid, Some(&meta), frames, channels, rate, true)
                .expect(
                    "project .fsb > 512 KiB PCM16 must open as file-backed Fsb5CompressedSource",
                );
        assert_eq!(
            src.resident_bytes(),
            0,
            "file-backed project .fsb streaming source must retain 0 resident bytes"
        );
        let mut dec = src.open_decoder().unwrap();
        let mut first_chunk = vec![0.0f32; 512 * channels];
        assert_eq!(dec.read_frames(&mut first_chunk), 512);
        assert!(first_chunk.iter().any(|s| s.abs() > 0.01));

        set_platform_hooks(prev_hooks);
        *TEST_FSB5_PATH
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        let _ = std::fs::remove_file(&tmp);

        // 4. Unsupported codec and invalid Vorbis setup CRC fail loudly via ffi_decode_clip
        //    (never silently attached as a failing CompressedClipSource).
        static LOGGED_ERRORS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
        fn capture_err(msg: &str) {
            LOGGED_ERRORS
                .get_or_init(|| Mutex::new(Vec::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(msg.to_string());
        }
        LOGGED_ERRORS
            .get_or_init(|| Mutex::new(Vec::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        let prev_err_hooks = current_hooks();
        set_platform_hooks(AudioPlatformHooks {
            log_error: capture_err,
            ..prev_err_hooks
        });

        let mut bad_codec = (*fsb_vorbis).to_vec();
        bad_codec[24..28].copy_from_slice(&17u32.to_le_bytes()); // Opus (unsupported)
        let h_bad_codec = 99_403u64;
        let mut bad_info = AudioClipInfo::default();
        assert_eq!(
            unsafe {
                ffi_decode_clip(
                    h_bad_codec,
                    bad_codec.as_ptr(),
                    bad_codec.len() as i32,
                    0,
                    0,
                    &mut bad_info,
                )
            },
            -1,
            "unsupported FSB5 codec must fail loudly on ffi_decode_clip"
        );
        assert!(!rt.engine.is_clip_compressed(h_bad_codec));

        let mut bad_crc = (*fsb_vorbis).to_vec();
        // Overwrite the 4-byte Vorbis setup CRC in the VORBISDATA chunk (at header 0x3C + 8 mode + 4 chunk hdr).
        bad_crc[0x3C + 12..0x3C + 16].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        let h_bad_crc = 99_404u64;
        assert_eq!(
            unsafe {
                ffi_decode_clip(
                    h_bad_crc,
                    bad_crc.as_ptr(),
                    bad_crc.len() as i32,
                    0,
                    0,
                    &mut bad_info,
                )
            },
            -1,
            "FSB5 Vorbis with unknown setup CRC must fail loudly on ffi_decode_clip"
        );
        assert!(!rt.engine.is_clip_compressed(h_bad_crc));
        assert!(
            LOGGED_ERRORS
                .get()
                .unwrap()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len()
                >= 2,
            "unsupported FSB5 failures must log explicit errors"
        );
        set_platform_hooks(prev_err_hooks);

        // 5. Bundle streaming FSB5 drops duplicate LazyClipSource::Fsb5 on attach, so:
        //    (a) closed-bundle SetData still materializes full PCM from the resident source, and
        //    (b) open-bundle UnloadAudioData drops the sole Arc<[u8]> reference completely.
        let h_closed = 99_405u64;
        let closed_key = "bundle:999996/closed.resS:0:128:0";
        let shared_fsb = Arc::clone(&fsb_vorbis);
        rt.bundle_meta.lock().unwrap().insert(
            h_closed,
            BundleClipMeta {
                key: closed_key.to_string(),
                frames: frames as i32,
                channels: channels as i32,
                frequency: rate as i32,
                ambisonic: 0,
            },
        );
        rt.lazy_sources.lock().unwrap().insert(
            h_closed,
            LazyClipSource::Fsb5 {
                bytes: Arc::clone(&shared_fsb),
                subsound: 0,
            },
        );
        rt.engine.add_backed_clip(
            h_closed,
            unbound_audio::Clip::unloaded(channels, rate, frames),
            closed_key.to_string(),
        );
        assert!(ensure_clip_ready_for_playback(h_closed));
        assert!(rt.engine.is_clip_compressed(h_closed));
        assert!(
            !rt.lazy_sources.lock().unwrap().contains_key(&h_closed),
            "installing Fsb5CompressedSource must drop duplicate LazyClipSource::Fsb5"
        );
        // Closed bundle (bundle_id 999996 is not open): SetData must still materialize PCM from
        // the resident Fsb5CompressedSource without failing against the closed bundle.
        let mut closed_write = vec![0.5f32; 16];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_closed,
                    32,
                    closed_write.as_mut_ptr(),
                    closed_write.len() as i32,
                    1,
                )
            },
            1,
            "SetData on closed-bundle streaming FSB5 must materialize from resident source"
        );
        assert!(!rt.engine.is_clip_compressed(h_closed));
        let mut closed_verify = vec![0.0f32; 16];
        assert_eq!(
            unsafe {
                ffi_clip_data(
                    h_closed,
                    32,
                    closed_verify.as_mut_ptr(),
                    closed_verify.len() as i32,
                    0,
                )
            },
            1
        );
        assert!((closed_verify[0] - 0.5).abs() < 1e-3);

        // Verify unload_clip_samples drops the sole Arc<[u8]> reference when no duplicate lazy entry remains.
        let h_drop = 99_406u64;
        let unique_fsb: Arc<[u8]> = Arc::from((*fsb_vorbis).to_vec());
        let weak_fsb = Arc::downgrade(&unique_fsb);
        rt.lazy_sources.lock().unwrap().insert(
            h_drop,
            LazyClipSource::Fsb5 {
                bytes: unique_fsb,
                subsound: 0,
            },
        );
        rt.engine.add_backed_clip(
            h_drop,
            unbound_audio::Clip::unloaded(channels, rate, frames),
            "bundle:999997/drop.resS:0:128:0".to_string(),
        );
        assert!(ensure_clip_ready_for_playback(h_drop));
        assert!(rt.engine.is_clip_compressed(h_drop));
        assert!(!rt.lazy_sources.lock().unwrap().contains_key(&h_drop));
        let (unloaded, freed) = rt.engine.unload_clip_samples(h_drop);
        drop(freed);
        assert!(unloaded);
        assert!(
            weak_fsb.upgrade().is_none(),
            "unloading streaming FSB5 clip must drop the sole encoded Arc<[u8]> with zero leak"
        );

        ffi_release_clip(h_bundle);
        ffi_release_clip(h_raw);
        ffi_release_clip(h_closed);
        ffi_release_clip(h_drop);
    }
}
