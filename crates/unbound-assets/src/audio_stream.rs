//! Shared sequential, seekable Symphonia streaming decoder used by both desktop (`unbound-runtime`)
//! and mobile (`unbound-mobile-runtime`) for `CompressedInMemory`, `Streaming`, and fast-start
//! compressed playback without pulling desktop-only importer dependencies into mobile builds.

use anyhow::{Context, Result, anyhow, bail};
use std::{
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::Arc,
};
use symphonia::core::{
    codecs::audio::{AudioDecoder, AudioDecoderOptions, well_known::*},
    errors::Error as SymphoniaError,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    units::Timestamp,
};

/// Zero-copy [`MediaSource`] cursor over shared compressed bytes (`CompressedInMemory`).
pub(crate) struct ArcSliceCursor {
    pub(crate) data: Arc<[u8]>,
    pub(crate) pos: usize,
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

/// Returns `true` when an audio asset's importer parameters can be streamed/decoded on the fly
/// by [`AudioStreamDecoder`] with identical output to full import (no whole-file peak
/// normalization, no sample-rate resampling, and not a tracker module).
pub fn can_stream_params(
    force_to_mono: bool,
    normalize: bool,
    sample_rate_setting: i32,
    sample_rate_override: u32,
    source_channels: usize,
    source_sample_rate: u32,
    is_tracker: bool,
) -> bool {
    if is_tracker {
        return false;
    }
    if force_to_mono && source_channels > 1 && normalize {
        return false;
    }
    if sample_rate_setting == 2
        && sample_rate_override > 0
        && sample_rate_override != source_sample_rate
    {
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
