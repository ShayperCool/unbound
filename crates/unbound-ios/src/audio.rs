//! Real-time iOS stereo audio engine (`AudioToolbox` `AudioQueue`) + `AudioClip` decoding
//! (AssetBundle FSB5 Vorbis/PCM16/IMA-ADPCM via `unbound_assets::fsb5`, plus `.wav`/`.ogg`/
//! `.mp3`/`.flac`/`.aiff` via `symphonia`) and zero-allocation stereo mixing.
//!
//! Exports the exact `NativeApi` audio C ABI (`AudioClipInfo`, `AudioSourcePacket`,
//! `AudioSourceCommand`, `AudioSourceState`, `AudioFramePacket`, `AudioStatus`) shared with
//! `managed/UnityEngine/Audio/AudioProtocol.cs` so `UnityEngine.AudioSource`, `AudioClip`,
//! `AudioListener`, `AudioSettings`, and `AudioMixerGroup` run natively on iOS.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::json;
use symphonia::core::{
    codecs::audio::AudioDecoderOptions,
    errors::Error as SymphoniaError,
    formats::{FormatOptions, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};

// ============================================================================
// C ABI structs matching `managed/UnityEngine/Audio/AudioProtocol.cs`
// ============================================================================

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioClipInfo {
    pub frames: i32,
    pub channels: i32,
    pub frequency: i32,
    pub load_type: i32,
    pub preload: i32,
    pub load_in_background: i32,
    pub ambisonic: i32,
    pub compression_format: i32,
    pub is_tracker: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioFilterDescriptor {
    pub id: u64,
    pub kind: i32,
    pub stage: i32,
    pub cutoff: f32,
    pub resonance: f32,
    pub delay: f32,
    pub decay: f32,
    pub dry_mix: f32,
    pub wet_mix: f32,
    pub reverb: [f32; 14],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AudioSourcePacket {
    pub clip: u64,
    pub group: u64,
    pub position: Vec3,
    pub velocity: Vec3,
    pub volume: f32,
    pub pitch: f32,
    pub pan_stereo: f32,
    pub spatial_blend: f32,
    pub spread: f32,
    pub doppler_level: f32,
    pub min_distance: f32,
    pub max_distance: f32,
    pub reverb_zone_mix: f32,
    pub rolloff_mode: i32,
    pub priority: i32,
    pub flags: u32,
    pub curve_length: i32,
    pub _pad: i32,
    pub rolloff_curve: *const f32,
    pub spatial_blend_curve: *const f32,
    pub spread_curve: *const f32,
    pub filter_count: i32,
    pub _pad2: i32,
    pub filters: *const AudioFilterDescriptor,
    pub listener_position: Vec3,
    pub listener_forward: Vec3,
    pub listener_up: Vec3,
    pub doppler_listener_position: Vec3,
    pub source_matrix: [f32; 16],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioSourceCommand {
    pub kind: i32,
    pub _pad: i32,
    pub time: f64,
    pub clip: u64,
    pub volume_scale: f32,
    pub stream_token: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioSourceState {
    pub main: i32,
    pub one_shots: i32,
    pub is_virtual: i32,
    pub has_channel: i32,
    pub position: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AudioFramePacket {
    pub delta_time: f64,
    pub listener_position: Vec3,
    pub listener_forward: Vec3,
    pub listener_up: Vec3,
    pub listener_velocity: Vec3,
    pub listener_volume: f32,
    pub flags: i32,
    pub filter_count: i32,
    pub listener_plan: u32,
    pub filters: *const AudioFilterDescriptor,
    pub zone: AudioFilterDescriptor,
    pub listener_matrix: [f32; 16],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct AudioStatus {
    pub dsp_time: f64,
    pub sample_rate: i32,
    pub buffer_size: i32,
    pub speaker_mode: i32,
    pub device: i32,
    pub real_voices: i32,
    pub playing_sources: i32,
}

pub type AudioCallback = extern "C" fn(i32, u64, *mut f32, i32, i32, i64);

mod source_flags {
    pub const LOOP: u32 = 1;
    pub const MUTE: u32 = 1 << 1;
    pub const IGNORE_LISTENER_VOLUME: u32 = 1 << 2;
    pub const IGNORE_LISTENER_PAUSE: u32 = 1 << 3;
}

mod command {
    pub const PLAY: i32 = 1;
    pub const STOP: i32 = 2;
    pub const PAUSE: i32 = 3;
    pub const UNPAUSE: i32 = 4;
    pub const PLAY_ONE_SHOT: i32 = 5;
    pub const SEEK: i32 = 6;
    pub const SET_SCHEDULED_START: i32 = 7;
    pub const SET_SCHEDULED_END: i32 = 8;
    pub const STOP_MAIN: i32 = 9;
    pub const RESET_COMPONENTS: i32 = 10;
}

mod voice_state {
    pub const NONE: i32 = 0;
    pub const SCHEDULED: i32 = 1;
    pub const PLAYING: i32 = 2;
    pub const PAUSED: i32 = 3;
}

mod frame_flags {
    pub const HAS_LISTENER: i32 = 1;
    pub const PAUSED: i32 = 1 << 1;
}

// ============================================================================
// Decoded clips, voices, and zero-alloc real-time stereo mixer
// ============================================================================

const DEFAULT_SAMPLE_RATE: u32 = 48_000;
const DEFAULT_DSP_BUFFER_SIZE: u32 = 1024;
const MAX_ONE_SHOTS_PER_SOURCE: usize = 16;
const OUTPUT_RING_FRAMES: usize = 4096;
const INV_I16_SCALE: f32 = 1.0 / 32767.0;

#[inline]
fn f32_to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

#[inline]
fn i16_to_f32(s: i16) -> f32 {
    f32::from(s) * INV_I16_SCALE
}

#[derive(Debug, Clone)]
enum LazyClipSource {
    /// Compressed FSB5 bank slice + subsound index kept in memory so lazy decode still succeeds
    /// even after `AssetBundle.Unload(false)` closes the source bundle.
    Fsb5 { bytes: Arc<[u8]>, subsound: usize },
    /// Project asset GUID (packed audio file remains on disk under `Data/unbound/audio/`).
    AssetGuid(String),
}

#[derive(Debug, Clone)]
struct ClipData {
    frames: usize,
    channels: usize,
    frequency: u32,
    /// Interleaved 16-bit PCM samples (`frames * channels`, half the RAM of f32).
    /// Empty while deferred until first play or `GetData`.
    samples: Vec<i16>,
    /// Compact compressed source for on-demand decoding and unload/reload.
    lazy_source: Option<LazyClipSource>,
}

#[derive(Debug, Clone, Copy)]
struct SourceParams {
    clip: u64,
    group: u64,
    position: Vec3,
    volume: f32,
    pitch: f32,
    pan_stereo: f32,
    spatial_blend: f32,
    min_distance: f32,
    max_distance: f32,
    rolloff_mode: i32,
    flags: u32,
}

impl Default for SourceParams {
    fn default() -> Self {
        Self {
            clip: 0,
            group: 0,
            position: Vec3::default(),
            volume: 1.0,
            pitch: 1.0,
            pan_stereo: 0.0,
            spatial_blend: 0.0,
            min_distance: 1.0,
            max_distance: 500.0,
            rolloff_mode: 0,
            flags: 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct OneShotVoice {
    clip: u64,
    position: f64,
    volume_scale: f32,
    active: bool,
}

impl Default for OneShotVoice {
    fn default() -> Self {
        Self {
            clip: 0,
            position: 0.0,
            volume_scale: 1.0,
            active: false,
        }
    }
}

#[derive(Debug, Clone)]
struct SourceEntry {
    params: SourceParams,
    main_state: i32,
    main_pos: f64,
    pending_seek: Option<f64>,
    scheduled_start: f64,
    scheduled_end: f64,
    has_scheduled_end: bool,
    one_shots: [OneShotVoice; MAX_ONE_SHOTS_PER_SOURCE],
    one_shot_count: usize,
}

impl Default for SourceEntry {
    fn default() -> Self {
        Self {
            params: SourceParams::default(),
            main_state: voice_state::NONE,
            main_pos: 0.0,
            pending_seek: None,
            scheduled_start: 0.0,
            scheduled_end: 0.0,
            has_scheduled_end: false,
            one_shots: [OneShotVoice::default(); MAX_ONE_SHOTS_PER_SOURCE],
            one_shot_count: 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct GroupParams {
    gain: f32,
    pitch: f32,
}

impl Default for GroupParams {
    fn default() -> Self {
        Self {
            gain: 1.0,
            pitch: 1.0,
        }
    }
}

struct MixerState {
    sample_rate: u32,
    dsp_buffer_size: u32,
    speaker_mode: i32,
    real_voices: u32,
    virtual_voices: u32,
    listener_position: Vec3,
    listener_forward: Vec3,
    listener_up: Vec3,
    listener_volume: f32,
    listener_paused: bool,
    has_listener: bool,
    clips: HashMap<u64, Arc<ClipData>>,
    groups: HashMap<u64, GroupParams>,
    sources: HashMap<u64, SourceEntry>,
    output_ring_l: Vec<f32>,
    output_ring_r: Vec<f32>,
    output_ring_pos: usize,
    virtual_remainder_frames: f64,
}

impl MixerState {
    fn new() -> Self {
        Self {
            sample_rate: DEFAULT_SAMPLE_RATE,
            dsp_buffer_size: DEFAULT_DSP_BUFFER_SIZE,
            speaker_mode: 2, // Stereo
            real_voices: 32,
            virtual_voices: 512,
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
            listener_volume: 1.0,
            listener_paused: false,
            has_listener: true,
            clips: HashMap::with_capacity(128),
            groups: HashMap::with_capacity(16),
            sources: HashMap::with_capacity(64),
            output_ring_l: vec![0.0; OUTPUT_RING_FRAMES],
            output_ring_r: vec![0.0; OUTPUT_RING_FRAMES],
            output_ring_pos: 0,
            virtual_remainder_frames: 0.0,
        }
    }

    /// Zero-allocation stereo/multichannel render into `out` (`frames * channels` interleaved floats).
    /// Safe to invoke directly from a CoreAudio `AudioQueue` real-time callback thread.
    fn render_interleaved(&mut self, out: &mut [f32], channels: usize, dsp_frames: &AtomicU64) {
        if channels == 0 || out.len() < channels {
            return;
        }
        let frames = out.len() / channels;
        for s in &mut out[..frames * channels] {
            *s = 0.0;
        }

        let rate = self.sample_rate.max(1) as f64;
        let start_frame = dsp_frames.load(Ordering::Relaxed);
        let dsp_start_sec = start_frame as f64 / rate;
        let dsp_end_sec = (start_frame + frames as u64) as f64 / rate;

        // Precompute listener right vector (left-handed Unity coordinates: up x forward).
        let right = cross(self.listener_up, self.listener_forward);
        let right = normalize_or(
            right,
            Vec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
        );

        for src in self.sources.values_mut() {
            let p = src.params;
            let ignore_pause = (p.flags & source_flags::IGNORE_LISTENER_PAUSE) != 0;
            if self.listener_paused && !ignore_pause {
                continue;
            }
            let muted = (p.flags & source_flags::MUTE) != 0;
            let looping = (p.flags & source_flags::LOOP) != 0;
            let group = if p.group != 0 {
                self.groups.get(&p.group).copied().unwrap_or_default()
            } else {
                GroupParams::default()
            };
            let listener_vol = if (p.flags & source_flags::IGNORE_LISTENER_VOLUME) != 0 {
                1.0
            } else {
                self.listener_volume.clamp(0.0, 1.0)
            };
            let spatial_gain = compute_distance_attenuation(
                p.position,
                self.listener_position,
                p.spatial_blend,
                p.min_distance,
                p.max_distance,
                p.rolloff_mode,
            );
            let pan = compute_effective_pan(
                p.pan_stereo,
                p.spatial_blend,
                p.position,
                self.listener_position,
                right,
            );
            let (pan_l, pan_r) = pan_gains(if pan.is_finite() { pan } else { 0.0 });
            let raw_gain = p.volume * group.gain * listener_vol * spatial_gain;
            let base_gain = if muted || !self.has_listener || !raw_gain.is_finite() {
                0.0
            } else {
                raw_gain.clamp(0.0, 4.0)
            };
            let raw_pitch = p.pitch * group.pitch;
            let pitch = if raw_pitch.is_finite() {
                raw_pitch.clamp(-16.0, 16.0)
            } else {
                0.0
            };

            if src.main_state == voice_state::SCHEDULED && dsp_end_sec >= src.scheduled_start {
                src.main_state = voice_state::PLAYING;
            }

            if src.main_state == voice_state::PLAYING {
                if let Some(clip) = self.clips.get(&p.clip) {
                    if clip.frames > 0 && clip.channels > 0 && pitch != 0.0 {
                        let step = (clip.frequency as f64 / rate) * f64::from(pitch);
                        let end_limit = if src.has_scheduled_end {
                            let rem = (src.scheduled_end - dsp_start_sec) * rate;
                            if rem.is_finite() {
                                rem.clamp(0.0, frames as f64) as usize
                            } else {
                                frames
                            }
                        } else {
                            frames
                        };
                        let finished = mix_clip_voice(
                            clip,
                            &mut src.main_pos,
                            step,
                            looping,
                            base_gain * pan_l,
                            base_gain * pan_r,
                            out,
                            end_limit,
                            channels,
                        );
                        if finished || (src.has_scheduled_end && dsp_end_sec >= src.scheduled_end) {
                            src.main_state = voice_state::NONE;
                            src.main_pos = 0.0;
                            src.has_scheduled_end = false;
                        }
                    } else if clip.frames == 0 {
                        src.main_state = voice_state::NONE;
                    }
                } else {
                    src.main_state = voice_state::NONE;
                }
            }

            if src.one_shot_count > 0 {
                let mut alive = 0usize;
                for os in &mut src.one_shots {
                    if !os.active {
                        continue;
                    }
                    if let Some(clip) = self.clips.get(&os.clip) {
                        if clip.frames > 0 && clip.channels > 0 {
                            if pitch == 0.0 {
                                alive += 1;
                                continue;
                            }
                            let step = (clip.frequency as f64 / rate) * f64::from(pitch.abs());
                            let raw_os_gain = base_gain * os.volume_scale;
                            let g = if raw_os_gain.is_finite() {
                                raw_os_gain.clamp(0.0, 4.0)
                            } else {
                                0.0
                            };
                            let finished = mix_clip_voice(
                                clip,
                                &mut os.position,
                                step,
                                false,
                                g * pan_l,
                                g * pan_r,
                                out,
                                frames,
                                channels,
                            );
                            if finished {
                                os.active = false;
                            } else {
                                alive += 1;
                            }
                        } else {
                            os.active = false;
                        }
                    } else {
                        os.active = false;
                    }
                }
                src.one_shot_count = alive;
            }
        }

        let ring_len = self.output_ring_l.len();
        for f in 0..frames {
            let base = f * channels;
            let raw_l = out[base];
            let l = if raw_l.is_finite() {
                raw_l.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let r = if channels >= 2 {
                let raw_r = out[base + 1];
                if raw_r.is_finite() {
                    raw_r.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            } else {
                l
            };
            out[base] = l;
            if channels >= 2 {
                out[base + 1] = r;
            }
            for c in 2..channels {
                out[base + c] = 0.0;
            }
            let rpos = self.output_ring_pos;
            self.output_ring_l[rpos] = l;
            self.output_ring_r[rpos] = r;
            self.output_ring_pos = (rpos + 1) % ring_len;
        }

        dsp_frames.fetch_add(frames as u64, Ordering::Release);
    }

    fn count_playing_sources(&self) -> (i32, i32) {
        let mut sources = 0i32;
        let mut voices = 0i32;
        for src in self.sources.values() {
            let main_on = src.main_state == voice_state::PLAYING;
            let os = src.one_shot_count as i32;
            if main_on || os > 0 {
                sources += 1;
                voices += i32::from(main_on) + os;
            }
        }
        (sources, voices)
    }
}

#[allow(clippy::too_many_arguments)]
fn mix_clip_voice(
    clip: &ClipData,
    pos: &mut f64,
    step: f64,
    looping: bool,
    gain_l: f32,
    gain_r: f32,
    out: &mut [f32],
    frames: usize,
    out_channels: usize,
) -> bool {
    let total = clip.frames;
    let ch = clip.channels;
    let samples = &clip.samples;
    if total == 0 || ch == 0 || samples.len() < total * ch || !step.is_finite() || !pos.is_finite()
    {
        return true;
    }
    let total_f = total as f64;
    let gain_l = if gain_l.is_finite() { gain_l } else { 0.0 };
    let gain_r = if gain_r.is_finite() { gain_r } else { 0.0 };
    let audible = gain_l.abs() > 1e-6 || gain_r.abs() > 1e-6;

    for f in 0..frames {
        let mut p = *pos;
        if p < 0.0 || p >= total_f {
            if looping {
                p = p.rem_euclid(total_f);
            } else {
                return true;
            }
        }
        if audible {
            let idx0 = (p as usize).min(total - 1);
            let frac = (p - idx0 as f64) as f32;
            let idx1 = if idx0 + 1 < total {
                idx0 + 1
            } else if looping {
                0
            } else {
                idx0
            };
            let base0 = idx0 * ch;
            let base1 = idx1 * ch;
            let l0 = i16_to_f32(samples[base0]);
            let l1 = i16_to_f32(samples[base1]);
            let sl = l0 + (l1 - l0) * frac;
            let sr = if ch >= 2 {
                let r0 = i16_to_f32(samples[base0 + 1]);
                let r1 = i16_to_f32(samples[base1 + 1]);
                r0 + (r1 - r0) * frac
            } else {
                sl
            };
            let obase = f * out_channels;
            out[obase] += sl * gain_l;
            if out_channels >= 2 {
                out[obase + 1] += sr * gain_r;
            }
        }
        *pos = p + step;
        if !looping && (*pos < 0.0 || *pos >= total_f) {
            return true;
        }
    }
    false
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3 {
        x: a.y * b.z - a.z * b.y,
        y: a.z * b.x - a.x * b.z,
        z: a.x * b.y - a.y * b.x,
    }
}

fn normalize_or(v: Vec3, fallback: Vec3) -> Vec3 {
    let len_sq = v.x * v.x + v.y * v.y + v.z * v.z;
    if len_sq > 1e-8 {
        let inv = len_sq.sqrt().recip();
        Vec3 {
            x: v.x * inv,
            y: v.y * inv,
            z: v.z * inv,
        }
    } else {
        fallback
    }
}

fn compute_distance_attenuation(
    src_pos: Vec3,
    listener_pos: Vec3,
    spatial_blend: f32,
    min_dist: f32,
    max_dist: f32,
    rolloff_mode: i32,
) -> f32 {
    let blend = spatial_blend.clamp(0.0, 1.0);
    if blend <= 1e-4 {
        return 1.0;
    }
    let dx = src_pos.x - listener_pos.x;
    let dy = src_pos.y - listener_pos.y;
    let dz = src_pos.z - listener_pos.z;
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let min_d = min_dist.max(0.001);
    let max_d = max_dist.max(min_d + 0.001);
    let atten = match rolloff_mode {
        1 => {
            if dist <= min_d {
                1.0
            } else if dist >= max_d {
                0.0
            } else {
                1.0 - (dist - min_d) / (max_d - min_d)
            }
        }
        _ => {
            if dist <= min_d {
                1.0
            } else {
                (min_d / dist.min(max_d)).clamp(0.0, 1.0)
            }
        }
    };
    1.0 + (atten - 1.0) * blend
}

fn compute_effective_pan(
    pan_stereo: f32,
    spatial_blend: f32,
    src_pos: Vec3,
    listener_pos: Vec3,
    listener_right: Vec3,
) -> f32 {
    let blend = spatial_blend.clamp(0.0, 1.0);
    let pan2d = pan_stereo.clamp(-1.0, 1.0);
    if blend <= 1e-4 {
        return pan2d;
    }
    let dx = src_pos.x - listener_pos.x;
    let dy = src_pos.y - listener_pos.y;
    let dz = src_pos.z - listener_pos.z;
    let len = (dx * dx + dy * dy + dz * dz).sqrt();
    let pan3d = if len > 1e-5 {
        ((dx * listener_right.x + dy * listener_right.y + dz * listener_right.z) / len)
            .clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (pan2d * (1.0 - blend) + pan3d * blend).clamp(-1.0, 1.0)
}

fn pan_gains(pan: f32) -> (f32, f32) {
    let p = pan.clamp(-1.0, 1.0);
    let l = (1.0 - p).min(1.0);
    let r = (1.0 + p).min(1.0);
    (l, r)
}

// ============================================================================
// AudioEngine singleton + iOS AudioQueue (`AudioToolbox`) backend
// ============================================================================

struct AudioEngine {
    mixer: Mutex<MixerState>,
    dsp_frames: AtomicU64,
    sample_rate: AtomicU32,
    has_device: AtomicBool,
    #[cfg(target_os = "ios")]
    running: AtomicBool,
    #[cfg(target_os = "ios")]
    queue: Mutex<Option<audio_queue::AudioQueueHandle>>,
}

impl AudioEngine {
    fn new() -> Self {
        Self {
            mixer: Mutex::new(MixerState::new()),
            dsp_frames: AtomicU64::new(0),
            sample_rate: AtomicU32::new(DEFAULT_SAMPLE_RATE),
            has_device: AtomicBool::new(false),
            #[cfg(target_os = "ios")]
            running: AtomicBool::new(false),
            #[cfg(target_os = "ios")]
            queue: Mutex::new(None),
        }
    }

    fn dsp_time(&self) -> f64 {
        let rate = self.sample_rate.load(Ordering::Acquire).max(1) as f64;
        self.dsp_frames.load(Ordering::Acquire) as f64 / rate
    }
}

fn engine() -> &'static AudioEngine {
    static ENGINE: OnceLock<AudioEngine> = OnceLock::new();
    ENGINE.get_or_init(AudioEngine::new)
}

#[cfg(target_os = "ios")]
mod audio_queue {
    use super::{DEFAULT_DSP_BUFFER_SIZE, DEFAULT_SAMPLE_RATE, engine};
    use anyhow::{Result, bail};
    use std::ffi::c_void;
    use std::sync::atomic::Ordering;

    const AUDIO_FORMAT_LINEAR_PCM: u32 = 0x6C70_636D; // 'lpcm'
    const AUDIO_FORMAT_FLAG_IS_FLOAT: u32 = 1 << 0;
    const AUDIO_FORMAT_FLAG_IS_PACKED: u32 = 1 << 3;
    const BUFFER_COUNT: usize = 3;
    const CHANNELS: u32 = 2;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AudioStreamBasicDescription {
        m_sample_rate: f64,
        m_format_id: u32,
        m_format_flags: u32,
        m_bytes_per_packet: u32,
        m_frames_per_packet: u32,
        m_bytes_per_frame: u32,
        m_channels_per_frame: u32,
        m_bits_per_channel: u32,
        m_reserved: u32,
    }

    #[repr(C)]
    struct AudioQueueBuffer {
        m_audio_data_bytes_capacity: u32,
        m_audio_data: *mut c_void,
        m_audio_data_byte_size: u32,
        m_user_data: *mut c_void,
        m_packet_description_capacity: u32,
        m_packet_descriptions: *mut c_void,
        m_packet_description_count: u32,
    }

    type AudioQueueRef = *mut c_void;
    type AudioQueueOutputCallback =
        unsafe extern "C" fn(*mut c_void, AudioQueueRef, *mut AudioQueueBuffer);

    #[link(name = "AudioToolbox", kind = "framework")]
    unsafe extern "C" {
        fn AudioQueueNewOutput(
            in_format: *const AudioStreamBasicDescription,
            in_callback_proc: AudioQueueOutputCallback,
            in_user_data: *mut c_void,
            in_callback_run_loop: *mut c_void,
            in_callback_run_loop_mode: *mut c_void,
            in_flags: u32,
            out_aq: *mut AudioQueueRef,
        ) -> i32;
        fn AudioQueueAllocateBuffer(
            in_aq: AudioQueueRef,
            in_buffer_byte_size: u32,
            out_buffer: *mut *mut AudioQueueBuffer,
        ) -> i32;
        fn AudioQueueEnqueueBuffer(
            in_aq: AudioQueueRef,
            in_buffer: *mut AudioQueueBuffer,
            in_num_packet_descs: u32,
            in_packet_descs: *const c_void,
        ) -> i32;
        fn AudioQueueStart(in_aq: AudioQueueRef, in_start_time: *const c_void) -> i32;
        fn AudioQueuePause(in_aq: AudioQueueRef) -> i32;
        fn AudioQueueStop(in_aq: AudioQueueRef, in_immediate: u8) -> i32;
        fn AudioQueueDispose(in_aq: AudioQueueRef, in_immediate: u8) -> i32;
    }

    /// Real-time CoreAudio callback executed on AudioQueue's internal audio thread.
    /// Strictly zero-allocation and lock-free (`try_lock()`) to prevent priority inversion.
    unsafe extern "C" fn output_callback(
        _user_data: *mut c_void,
        queue: AudioQueueRef,
        buffer: *mut AudioQueueBuffer,
    ) {
        if queue.is_null() || buffer.is_null() {
            return;
        }
        let eng = engine();
        if !eng.running.load(Ordering::Acquire) {
            return;
        }
        let buf = unsafe { &mut *buffer };
        if buf.m_audio_data.is_null() {
            return;
        }
        let capacity_bytes = buf.m_audio_data_bytes_capacity as usize;
        let sample_count = capacity_bytes / std::mem::size_of::<f32>();
        let frame_count = sample_count / (CHANNELS as usize);
        let used_samples = frame_count * (CHANNELS as usize);
        if used_samples == 0 {
            return;
        }
        let out =
            unsafe { std::slice::from_raw_parts_mut(buf.m_audio_data.cast::<f32>(), used_samples) };
        if let Ok(mut mixer) = eng.mixer.try_lock() {
            mixer.render_interleaved(out, CHANNELS as usize, &eng.dsp_frames);
        } else {
            out.fill(0.0);
            eng.dsp_frames
                .fetch_add(frame_count as u64, Ordering::Release);
        }
        buf.m_audio_data_byte_size = (used_samples * std::mem::size_of::<f32>()) as u32;
        unsafe {
            let _ = AudioQueueEnqueueBuffer(queue, buffer, 0, std::ptr::null());
        }
    }

    pub struct AudioQueueHandle {
        queue: AudioQueueRef,
        pub sample_rate: u32,
        pub channels: u32,
        pub buffer_frames: u32,
    }

    // SAFETY: `AudioQueueRef` is thread-safe per Apple AudioToolbox documentation and is
    // exclusively managed under `AudioEngine::queue` mutex on lifecycle boundaries.
    unsafe impl Send for AudioQueueHandle {}

    impl AudioQueueHandle {
        pub fn open_and_start() -> Result<Self> {
            let sample_rate = DEFAULT_SAMPLE_RATE;
            let buffer_frames = DEFAULT_DSP_BUFFER_SIZE;
            let bytes_per_frame = CHANNELS * std::mem::size_of::<f32>() as u32;
            let asbd = AudioStreamBasicDescription {
                m_sample_rate: f64::from(sample_rate),
                m_format_id: AUDIO_FORMAT_LINEAR_PCM,
                m_format_flags: AUDIO_FORMAT_FLAG_IS_FLOAT | AUDIO_FORMAT_FLAG_IS_PACKED,
                m_bytes_per_packet: bytes_per_frame,
                m_frames_per_packet: 1,
                m_bytes_per_frame: bytes_per_frame,
                m_channels_per_frame: CHANNELS,
                m_bits_per_channel: 32,
                m_reserved: 0,
            };

            let mut queue: AudioQueueRef = std::ptr::null_mut();
            let status = unsafe {
                AudioQueueNewOutput(
                    &asbd,
                    output_callback,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                    &mut queue,
                )
            };
            if status != 0 || queue.is_null() {
                bail!("AudioQueueNewOutput failed (OSStatus={status})");
            }

            let eng = engine();
            eng.sample_rate.store(sample_rate, Ordering::Release);
            if let Ok(mut m) = eng.mixer.lock() {
                m.sample_rate = sample_rate;
                m.dsp_buffer_size = buffer_frames;
            }
            eng.running.store(true, Ordering::Release);

            let buffer_bytes = buffer_frames * bytes_per_frame;
            for _ in 0..BUFFER_COUNT {
                let mut buf: *mut AudioQueueBuffer = std::ptr::null_mut();
                let alloc_status =
                    unsafe { AudioQueueAllocateBuffer(queue, buffer_bytes, &mut buf) };
                if alloc_status != 0 || buf.is_null() {
                    eng.running.store(false, Ordering::Release);
                    unsafe {
                        let _ = AudioQueueDispose(queue, 1);
                    }
                    bail!("AudioQueueAllocateBuffer failed (OSStatus={alloc_status})");
                }
                unsafe {
                    let b = &mut *buf;
                    if !b.m_audio_data.is_null() {
                        std::ptr::write_bytes(
                            b.m_audio_data.cast::<u8>(),
                            0,
                            buffer_bytes as usize,
                        );
                    }
                    b.m_audio_data_byte_size = buffer_bytes;
                    let enq_status = AudioQueueEnqueueBuffer(queue, buf, 0, std::ptr::null());
                    if enq_status != 0 {
                        eng.running.store(false, Ordering::Release);
                        let _ = AudioQueueDispose(queue, 1);
                        bail!("AudioQueueEnqueueBuffer failed (OSStatus={enq_status})");
                    }
                }
            }

            let start_status = unsafe { AudioQueueStart(queue, std::ptr::null()) };
            if start_status != 0 {
                eng.running.store(false, Ordering::Release);
                unsafe {
                    let _ = AudioQueueDispose(queue, 1);
                }
                bail!("AudioQueueStart failed (OSStatus={start_status})");
            }

            Ok(Self {
                queue,
                sample_rate,
                channels: CHANNELS,
                buffer_frames,
            })
        }

        pub fn pause(&self) {
            if !self.queue.is_null() {
                unsafe {
                    let _ = AudioQueuePause(self.queue);
                }
            }
        }

        pub fn resume(&self) -> bool {
            if self.queue.is_null() {
                return false;
            }
            let status = unsafe { AudioQueueStart(self.queue, std::ptr::null()) };
            status == 0
        }

        pub fn stop_and_dispose(&mut self) {
            engine().running.store(false, Ordering::Release);
            if !self.queue.is_null() {
                unsafe {
                    let _ = AudioQueueStop(self.queue, 1);
                    let _ = AudioQueueDispose(self.queue, 1);
                }
                self.queue = std::ptr::null_mut();
            }
        }
    }

    impl Drop for AudioQueueHandle {
        fn drop(&mut self) {
            self.stop_and_dispose();
        }
    }
}

/// Initializes the real-time iOS `AudioQueue` output stream (idempotent).
pub fn init_device() {
    #[cfg(target_os = "ios")]
    {
        let eng = engine();
        let mut slot = eng.queue.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return;
        }
        match audio_queue::AudioQueueHandle::open_and_start() {
            Ok(handle) => {
                eng.has_device.store(true, Ordering::Release);
                crate::ios_log_info(&format!(
                    "AudioQueue output started ({} Hz, {} ch, {} frames/buf)",
                    handle.sample_rate, handle.channels, handle.buffer_frames
                ));
                *slot = Some(handle);
            }
            Err(err) => {
                crate::ios_log_error(&format!(
                    "AudioQueue output unavailable ({err:#}); falling back to virtual audio clock"
                ));
            }
        }
    }
}

/// Pauses real-time `AudioQueue` output on app backgrounding or `AVAudioSession` interruption.
pub fn pause_device() {
    #[cfg(target_os = "ios")]
    {
        let eng = engine();
        let slot = eng.queue.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = slot.as_ref() {
            handle.pause();
        }
    }
}

/// Resumes real-time `AudioQueue` output on foreground resume or end of `AVAudioSession` interruption.
pub fn resume_device() {
    #[cfg(target_os = "ios")]
    {
        let eng = engine();
        let mut slot = eng.queue.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = slot.as_ref() {
            if handle.resume() {
                eng.has_device.store(true, Ordering::Release);
                return;
            }
            eng.has_device.store(false, Ordering::Release);
            *slot = None;
        }
        match audio_queue::AudioQueueHandle::open_and_start() {
            Ok(handle) => {
                eng.has_device.store(true, Ordering::Release);
                *slot = Some(handle);
            }
            Err(_) => {
                eng.has_device.store(false, Ordering::Release);
            }
        }
    }
}

/// Stops and disposes the `AudioQueue` output stream cleanly on app termination.
pub fn shutdown_device() {
    #[cfg(target_os = "ios")]
    {
        let eng = engine();
        eng.has_device.store(false, Ordering::Release);
        let mut slot = eng.queue.lock().unwrap_or_else(|e| e.into_inner());
        *slot = None;
    }
}

// ============================================================================
// Clip decoding: Symphonia (WAV/OGG/MP3/FLAC/AIFF) + AssetBundle FSB5
// ============================================================================

fn decode_with_symphonia(bytes: Vec<u8>, ext_hint: Option<&str>) -> Result<ClipData> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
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

    let mut samples: Vec<i16> = Vec::new();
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
        samples.reserve(chunk.len());
        for &s in &chunk {
            samples.push(f32_to_i16(s));
        }
    }
    let (Some(channels), Some(sample_rate)) = (channels, sample_rate) else {
        bail!("decoded audio clip missing channels or sample rate");
    };
    if channels == 0 {
        bail!("decoded audio clip has zero channels");
    }
    let frames = samples.len() / channels;
    samples.truncate(frames * channels);
    Ok(ClipData {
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

/// Header-only probe for a bundle FSB5 clip (`frames`, `channels`, `frequency` with zero PCM RAM).
/// Retains the compact compressed FSB5 slice so lazy decoding succeeds even after
/// `AssetBundle.Unload(false)`.
fn probe_bundle_clip(key: &str) -> Result<ClipData> {
    let (bundle_id, stream_name, offset, size, subsound) = parse_bundle_clip_key(key)?;
    let fsb_bytes = crate::bundles::read_stream_slice(bundle_id, stream_name, offset, size)?;
    let sound = unbound_assets::fsb5::parse(&fsb_bytes, subsound)
        .with_context(|| format!("probing FSB5 clip from {stream_name}@{offset}+{size}"))?;
    Ok(ClipData {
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

static LOGGED_FIRST_DECODE: AtomicBool = AtomicBool::new(false);
static LOGGED_FIRST_PLAY: AtomicBool = AtomicBool::new(false);

fn decode_fsb5_bytes(fsb_bytes: &[u8], subsound: usize) -> Result<ClipData> {
    let decoded = unbound_assets::fsb5::decode(fsb_bytes, subsound)
        .with_context(|| format!("decoding FSB5 subsound {subsound}"))?;
    let samples: Vec<i16> = decoded.samples.into_iter().map(f32_to_i16).collect();
    let frames = if decoded.channels > 0 {
        samples.len() / decoded.channels
    } else {
        0
    };
    if !LOGGED_FIRST_DECODE.swap(true, Ordering::Relaxed) {
        eprintln!(
            "[Unbound] Decoded first iOS audio clip (FSB5): frames={frames} ch={} rate={} Hz",
            decoded.channels, decoded.rate
        );
    }
    Ok(ClipData {
        frames,
        channels: decoded.channels,
        frequency: decoded.rate,
        samples,
        lazy_source: None,
    })
}

fn find_packed_audio_file(guid: &str) -> Option<PathBuf> {
    let base = crate::gfx::bundle_data_dir();
    let audio_dir = base.join("unbound/audio");
    let lower = guid.to_ascii_lowercase();
    for ext in ["wav", "ogg", "mp3", "flac", "aif", "aiff"] {
        let candidate = audio_dir.join(format!("{lower}.{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn decode_project_clip_by_guid(guid: &str) -> Result<ClipData> {
    let path = find_packed_audio_file(guid)
        .with_context(|| format!("audio asset guid '{guid}' not found in iOS pack"))?;
    let ext = Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let bytes = std::fs::read(&path)
        .with_context(|| format!("reading packed audio file {}", path.display()))?;
    let mut clip = decode_with_symphonia(bytes, ext.as_deref())?;
    if !LOGGED_FIRST_DECODE.swap(true, Ordering::Relaxed) {
        eprintln!(
            "[Unbound] Decoded first iOS audio clip (project): frames={} ch={} rate={} Hz",
            clip.frames, clip.channels, clip.frequency
        );
    }
    clip.lazy_source = Some(LazyClipSource::AssetGuid(guid.to_string()));
    Ok(clip)
}

/// Decodes a lazily probed clip on the calling thread (outside the mixer lock) before first playback.
fn ensure_clip_decoded(handle: u64) {
    if handle == 0 {
        return;
    }
    let source = {
        let Ok(m) = engine().mixer.lock() else {
            return;
        };
        match m.clips.get(&handle) {
            Some(c) if c.samples.is_empty() => c.lazy_source.clone(),
            _ => return,
        }
    };
    let Some(source) = source else {
        return;
    };
    let decoded = match &source {
        LazyClipSource::Fsb5 { bytes, subsound } => decode_fsb5_bytes(bytes, *subsound),
        LazyClipSource::AssetGuid(guid) => decode_project_clip_by_guid(guid),
    };
    match decoded {
        Ok(mut clip) => {
            clip.lazy_source = Some(source);
            if let Ok(mut m) = engine().mixer.lock()
                && let Some(slot) = m.clips.get_mut(&handle)
            {
                *slot = Arc::new(clip);
            }
        }
        Err(err) => {
            crate::ios_log_error(&format!(
                "lazy audio decode for clip {handle} failed: {err:#}"
            ));
            if let Ok(mut m) = engine().mixer.lock()
                && let Some(c) = m.clips.get_mut(&handle)
            {
                Arc::make_mut(c).lazy_source = None;
            }
        }
    }
}

// ============================================================================
// JSON RPC handlers (called by `bundles::handle_native_call`)
// ============================================================================

pub fn handle_audio_call(method: &str, request: &str) -> Option<Result<String>> {
    match method {
        "audio-settings" => Some(Ok(audio_settings_json())),
        "audio-load-clip" => {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(request)
                && let Some(h) = v.get("handle").and_then(|x| x.as_u64())
            {
                ensure_clip_decoded(h);
            }
            Some(Ok(r#"{"ok":true}"#.to_string()))
        }
        "audio-unload-clip" => {
            let mut unloaded = false;
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(request)
                && let Some(h) = v.get("handle").and_then(|x| x.as_u64())
                && let Ok(mut m) = engine().mixer.lock()
                && let Some(clip) = m.clips.get_mut(&h)
                && clip.lazy_source.is_some()
            {
                let c = Arc::make_mut(clip);
                c.samples.clear();
                c.samples.shrink_to_fit();
                unloaded = true;
            }
            Some(Ok(format!(r#"{{"unloaded":{unloaded}}}"#)))
        }
        "audio-reset" => Some(Ok(handle_audio_reset(request))),
        _ => None,
    }
}

fn audio_settings_json() -> String {
    let eng = engine();
    let (rate, buf, mode, real_v, virt_v) = eng
        .mixer
        .lock()
        .map(|m| {
            (
                m.sample_rate,
                m.dsp_buffer_size,
                m.speaker_mode,
                m.real_voices,
                m.virtual_voices,
            )
        })
        .unwrap_or((DEFAULT_SAMPLE_RATE, DEFAULT_DSP_BUFFER_SIZE, 2, 32, 512));
    let has_dev = eng.has_device.load(Ordering::Acquire);
    json!({
        "project": {
            "volume": 1.0,
            "rolloffScale": 1.0,
            "dopplerFactor": 1.0,
            "speakerMode": mode,
            "sampleRate": 0,
            "dspBufferSize": buf,
            "virtualVoices": virt_v,
            "realVoices": real_v,
            "disableAudio": false,
            "spatializerPlugin": "",
            "ambisonicDecoderPlugin": ""
        },
        "configuration": {
            "speakerMode": mode,
            "dspBufferSize": buf,
            "sampleRate": rate,
            "numRealVoices": real_v,
            "numVirtualVoices": virt_v
        },
        "device": has_dev,
        "driverCapabilities": 2,
        "activeSpeakerMode": mode
    })
    .to_string()
}

fn handle_audio_reset(request: &str) -> String {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(request)
        && let Ok(mut m) = engine().mixer.lock()
    {
        if let Some(v) = val.get("dspBufferSize").and_then(|x| x.as_u64())
            && v > 0
        {
            m.dsp_buffer_size = v as u32;
        }
        if let Some(v) = val.get("numRealVoices").and_then(|x| x.as_u64())
            && v > 0
        {
            m.real_voices = v as u32;
        }
        if let Some(v) = val.get("numVirtualVoices").and_then(|x| x.as_u64())
            && v > 0
        {
            m.virtual_voices = v as u32;
        }
        for src in m.sources.values_mut() {
            src.main_state = voice_state::NONE;
            src.main_pos = 0.0;
            src.pending_seek = None;
            src.has_scheduled_end = false;
            for os in &mut src.one_shots {
                os.active = false;
            }
            src.one_shot_count = 0;
        }
    }
    r#"{"ok":true}"#.to_string()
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
// C ABI exports matching `managed/UnityEngine/Runtime/NativeApi.g.cs`
// ============================================================================

/// Pauses (`paused != 0`) or resumes (`paused == 0`) the iOS `AudioQueue` hardware stream
/// (invoked by `UnityAppController` on `AVAudioSessionInterruptionNotification`).
#[unsafe(no_mangle)]
pub extern "C" fn unbound_ios_audio_set_paused(paused: i32) {
    if paused != 0 {
        pause_device();
    } else {
        resume_device();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_import_clip(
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
    let decoded = if clean_key.starts_with("bundle:") {
        probe_bundle_clip(key)
    } else {
        decode_project_clip_by_guid(clean_key)
    };
    match decoded {
        Ok(clip) => {
            let info = AudioClipInfo {
                frames: clip.frames.min(i32::MAX as usize) as i32,
                channels: clip.channels.min(i32::MAX as usize) as i32,
                frequency: clip.frequency.min(i32::MAX as u32) as i32,
                load_type: 0,
                preload: 1,
                load_in_background: 0,
                ambisonic: i32::from(ambisonic),
                compression_format: 0,
                is_tracker: 0,
            };
            if let Ok(mut m) = engine().mixer.lock() {
                m.clips.insert(handle, Arc::new(clip));
            }
            unsafe {
                *out_info = info;
            }
            0
        }
        Err(err) => {
            crate::ios_log_error(&format!("audio_import_clip('{key}') failed: {err:#}"));
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_decode_clip(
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
    let decoded = if slice.len() >= 4 && &slice[..4] == b"FSB5" {
        if header_only != 0 {
            unbound_assets::fsb5::parse(slice, 0).map(|s| ClipData {
                frames: s.frames,
                channels: s.channels,
                frequency: s.rate,
                samples: Vec::new(),
                lazy_source: None,
            })
        } else {
            decode_fsb5_bytes(slice, 0)
        }
    } else {
        decode_with_symphonia(slice.to_vec(), hint_for_unity_audio_type(audio_type))
    };
    match decoded {
        Ok(clip) => {
            let info = AudioClipInfo {
                frames: clip.frames.min(i32::MAX as usize) as i32,
                channels: clip.channels.min(i32::MAX as usize) as i32,
                frequency: clip.frequency.min(i32::MAX as u32) as i32,
                load_type: 0,
                preload: 1,
                load_in_background: 0,
                ambisonic: 0,
                compression_format: 0,
                is_tracker: 0,
            };
            if header_only == 0
                && let Ok(mut m) = engine().mixer.lock()
            {
                m.clips.insert(handle, Arc::new(clip));
            }
            unsafe {
                *out_info = info;
            }
            0
        }
        Err(err) => {
            crate::ios_log_error(&format!("audio_decode_clip failed: {err:#}"));
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_create_clip(
    handle: u64,
    frames: i32,
    channels: i32,
    frequency: i32,
    _stream: i32,
) {
    if handle == 0 || frames < 0 || channels <= 0 || frequency <= 0 {
        return;
    }
    let f = frames as usize;
    let c = channels as usize;
    let total = f.saturating_mul(c);
    let clip = ClipData {
        frames: f,
        channels: c,
        frequency: frequency as u32,
        samples: vec![0i16; total],
        lazy_source: None,
    };
    if let Ok(mut m) = engine().mixer.lock() {
        m.clips.insert(handle, Arc::new(clip));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_clip_data(
    handle: u64,
    offset_frames: i32,
    data: *mut f32,
    len: i32,
    write: i32,
) -> i32 {
    if handle == 0 || data.is_null() || len <= 0 || offset_frames < 0 {
        return 0;
    }
    ensure_clip_decoded(handle);
    let Ok(mut m) = engine().mixer.lock() else {
        return 0;
    };
    let Some(clip_arc) = m.clips.get_mut(&handle) else {
        return 0;
    };
    let total = clip_arc.samples.len();
    if total == 0 || clip_arc.channels == 0 {
        return 0;
    }
    let start = (offset_frames as usize).saturating_mul(clip_arc.channels);
    let slice = unsafe { std::slice::from_raw_parts_mut(data, len as usize) };
    if write != 0 {
        let clip = Arc::make_mut(clip_arc);
        for (i, &v) in slice.iter().enumerate() {
            clip.samples[(start + i) % total] = f32_to_i16(v);
        }
    } else {
        for (i, out) in slice.iter_mut().enumerate() {
            *out = i16_to_f32(clip_arc.samples[(start + i) % total]);
        }
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_release_clip(handle: u64) {
    if handle != 0
        && let Ok(mut m) = engine().mixer.lock()
    {
        m.clips.remove(&handle);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_update_source(
    handle: u64,
    packet: *const AudioSourcePacket,
) -> i32 {
    if handle == 0 || packet.is_null() {
        return 0;
    }
    let p = unsafe { &*packet };
    if let Ok(mut m) = engine().mixer.lock() {
        let entry = m.sources.entry(handle).or_default();
        entry.params = SourceParams {
            clip: p.clip,
            group: p.group,
            position: p.position,
            volume: p.volume,
            pitch: p.pitch,
            pan_stereo: p.pan_stereo,
            spatial_blend: p.spatial_blend,
            min_distance: p.min_distance,
            max_distance: p.max_distance,
            rolloff_mode: p.rolloff_mode,
            flags: p.flags,
        };
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_source_command(
    handle: u64,
    cmd: *const AudioSourceCommand,
) -> i32 {
    if handle == 0 || cmd.is_null() {
        return 0;
    }
    let c = unsafe { &*cmd };
    // Decode lazy FSB5 clips on the main thread outside the mixer lock before starting playback.
    match c.kind {
        command::PLAY | command::SET_SCHEDULED_START => {
            let clip_to_decode = if c.clip != 0 {
                c.clip
            } else {
                engine()
                    .mixer
                    .lock()
                    .ok()
                    .and_then(|m| m.sources.get(&handle).map(|s| s.params.clip))
                    .unwrap_or(0)
            };
            if clip_to_decode != 0 {
                ensure_clip_decoded(clip_to_decode);
            }
        }
        command::PLAY_ONE_SHOT => {
            if c.clip != 0 {
                ensure_clip_decoded(c.clip);
            }
        }
        _ => {}
    }
    let now = engine().dsp_time();
    let Ok(mut m) = engine().mixer.lock() else {
        return 0;
    };
    let clip_frames = m
        .sources
        .get(&handle)
        .and_then(|s| m.clips.get(&s.params.clip).map(|c| c.frames))
        .unwrap_or(0);
    let os_frames = if c.clip != 0 {
        m.clips.get(&c.clip).map(|cl| cl.frames).unwrap_or(0)
    } else {
        0
    };
    let entry = m.sources.entry(handle).or_default();
    match c.kind {
        command::PLAY => {
            if entry.params.clip != 0
                && clip_frames > 0
                && !LOGGED_FIRST_PLAY.swap(true, Ordering::Relaxed)
            {
                eprintln!(
                    "[Unbound] Started first iOS audio voice: source={handle} clip={} frames={clip_frames}",
                    entry.params.clip
                );
            }
            if entry.main_state == voice_state::PAUSED {
                entry.main_state = voice_state::PLAYING;
            } else {
                entry.has_scheduled_end = false;
                if let Some(seek_pos) = entry.pending_seek.take() {
                    entry.main_pos = seek_pos;
                } else if entry.params.pitch < 0.0 && clip_frames > 0 {
                    entry.main_pos = (clip_frames - 1) as f64;
                } else {
                    entry.main_pos = 0.0;
                }
                if c.time > now + 1e-4 {
                    entry.main_state = voice_state::SCHEDULED;
                    entry.scheduled_start = c.time;
                } else if c.time < 0.0 {
                    entry.main_state = voice_state::SCHEDULED;
                    entry.scheduled_start = now - c.time;
                } else {
                    entry.main_state = voice_state::PLAYING;
                }
            }
            1
        }
        command::STOP => {
            entry.main_state = voice_state::NONE;
            entry.main_pos = 0.0;
            entry.pending_seek = None;
            entry.has_scheduled_end = false;
            for os in &mut entry.one_shots {
                os.active = false;
            }
            entry.one_shot_count = 0;
            1
        }
        command::STOP_MAIN => {
            entry.main_state = voice_state::NONE;
            entry.main_pos = 0.0;
            entry.pending_seek = None;
            entry.has_scheduled_end = false;
            1
        }
        command::PAUSE => {
            if entry.main_state == voice_state::PLAYING {
                entry.main_state = voice_state::PAUSED;
            }
            1
        }
        command::UNPAUSE => {
            if entry.main_state == voice_state::PAUSED {
                entry.main_state = voice_state::PLAYING;
            }
            1
        }
        command::PLAY_ONE_SHOT => {
            if c.clip != 0 {
                if os_frames > 0 && !LOGGED_FIRST_PLAY.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "[Unbound] Started first iOS audio one-shot: source={handle} clip={} frames={os_frames}",
                        c.clip
                    );
                }
                let mut placed = false;
                for os in &mut entry.one_shots {
                    if !os.active {
                        *os = OneShotVoice {
                            clip: c.clip,
                            position: 0.0,
                            volume_scale: c.volume_scale.max(0.0),
                            active: true,
                        };
                        placed = true;
                        break;
                    }
                }
                if !placed {
                    entry.one_shots[0] = OneShotVoice {
                        clip: c.clip,
                        position: 0.0,
                        volume_scale: c.volume_scale.max(0.0),
                        active: true,
                    };
                }
                entry.one_shot_count = entry.one_shots.iter().filter(|o| o.active).count();
            }
            1
        }
        command::SEEK => {
            let seek_time = if c.time.is_finite() { c.time } else { 0.0 };
            let clamped = if clip_frames > 0 {
                seek_time.clamp(0.0, (clip_frames - 1) as f64)
            } else {
                seek_time.max(0.0)
            };
            entry.main_pos = clamped;
            if entry.main_state == voice_state::NONE {
                entry.pending_seek = Some(clamped);
            }
            1
        }
        command::SET_SCHEDULED_START => {
            if c.time > now {
                entry.scheduled_start = c.time;
                entry.main_state = voice_state::SCHEDULED;
            } else {
                entry.main_state = voice_state::PLAYING;
            }
            1
        }
        command::SET_SCHEDULED_END => {
            entry.scheduled_end = c.time;
            entry.has_scheduled_end = true;
            1
        }
        command::RESET_COMPONENTS => 1,
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_source_state(
    handle: u64,
    out_state: *mut AudioSourceState,
) {
    if out_state.is_null() {
        return;
    }
    let state = if handle != 0
        && let Ok(m) = engine().mixer.lock()
        && let Some(src) = m.sources.get(&handle)
    {
        AudioSourceState {
            main: src.main_state,
            one_shots: src.one_shot_count as i32,
            is_virtual: 0,
            has_channel: i32::from(src.main_state != voice_state::NONE || src.one_shot_count > 0),
            position: src.main_pos,
        }
    } else {
        AudioSourceState::default()
    };
    unsafe {
        *out_state = state;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_release_source(handle: u64) {
    if handle != 0
        && let Ok(mut m) = engine().mixer.lock()
    {
        m.sources.remove(&handle);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_update_group(handle: u64, gain: f32, pitch: f32) {
    if handle != 0
        && let Ok(mut m) = engine().mixer.lock()
    {
        m.groups.insert(handle, GroupParams { gain, pitch });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_frame(
    packet: *const AudioFramePacket,
    out_status: *mut AudioStatus,
) {
    let eng = engine();
    let (sample_rate, buffer_size, speaker_mode, playing_sources, real_voices) = {
        if let Ok(mut m) = eng.mixer.lock() {
            if !packet.is_null() {
                let p = unsafe { &*packet };
                m.listener_position = p.listener_position;
                m.listener_forward = p.listener_forward;
                m.listener_up = p.listener_up;
                m.listener_volume = p.listener_volume;
                m.has_listener = (p.flags & frame_flags::HAS_LISTENER) != 0;
                m.listener_paused = (p.flags & frame_flags::PAUSED) != 0;
            }
            let (sources, voices) = m.count_playing_sources();
            (
                m.sample_rate,
                m.dsp_buffer_size,
                m.speaker_mode,
                sources,
                voices,
            )
        } else {
            (DEFAULT_SAMPLE_RATE, DEFAULT_DSP_BUFFER_SIZE, 2, 0, 0)
        }
    };

    if !out_status.is_null() {
        unsafe {
            *out_status = AudioStatus {
                dsp_time: eng.dsp_time(),
                sample_rate: sample_rate as i32,
                buffer_size: buffer_size as i32,
                speaker_mode,
                device: i32::from(eng.has_device.load(Ordering::Acquire)),
                real_voices,
                playing_sources,
            };
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_dsp_time() -> f64 {
    engine().dsp_time()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_advance(real_delta: f64) {
    let eng = engine();
    if eng.has_device.load(Ordering::Acquire) || !real_delta.is_finite() || real_delta <= 0.0 {
        return;
    }
    if let Ok(mut m) = eng.mixer.lock() {
        let rate = f64::from(m.sample_rate.max(1));
        let total = m.virtual_remainder_frames + real_delta.min(0.25) * rate;
        let frames = total.floor() as usize;
        m.virtual_remainder_frames = total - frames as f64;
        if frames > 0 {
            let chunk = frames.min(2048);
            let mut scratch = [0.0f32; 2048 * 2];
            let mut rem = frames;
            while rem > 0 {
                let n = rem.min(chunk);
                m.render_interleaved(&mut scratch[..n * 2], 2, &eng.dsp_frames);
                rem -= n;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_output_data(
    _handle: u64,
    channel: i32,
    data: *mut f32,
    len: i32,
    _window: i32,
) -> i32 {
    if data.is_null() || len <= 0 {
        return 0;
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(data, len as usize) };
    let Ok(m) = engine().mixer.lock() else {
        slice.fill(0.0);
        return 0;
    };
    let ring = if channel == 1 {
        &m.output_ring_r
    } else {
        &m.output_ring_l
    };
    let rlen = ring.len();
    let n = slice.len().min(rlen);
    let start = (m.output_ring_pos + rlen - n) % rlen;
    for i in 0..n {
        slice[i] = ring[(start + i) % rlen];
    }
    for s in &mut slice[n..] {
        *s = 0.0;
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_ios_audio_set_callback(_cb: Option<AudioCallback>) {
    // Filter callbacks are desktop-only; mobile mix path is strictly zero-alloc.
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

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
    fn mixer_renders_main_loop_and_one_shot_voices() {
        let mut mixer = MixerState::new();
        mixer.sample_rate = 48_000;
        let clip_a = Arc::new(ClipData {
            frames: 4,
            channels: 1,
            frequency: 48_000,
            samples: vec![f32_to_i16(0.5); 4],
            lazy_source: None,
        });
        let clip_b = Arc::new(ClipData {
            frames: 2,
            channels: 1,
            frequency: 48_000,
            samples: vec![f32_to_i16(0.25); 2],
            lazy_source: None,
        });
        mixer.clips.insert(1, clip_a);
        mixer.clips.insert(2, clip_b);

        let mut src = SourceEntry::default();
        src.params.clip = 1;
        src.params.volume = 1.0;
        src.params.pitch = 1.0;
        src.params.flags = source_flags::LOOP;
        src.main_state = voice_state::PLAYING;
        src.one_shots[0] = OneShotVoice {
            clip: 2,
            position: 0.0,
            volume_scale: 1.0,
            active: true,
        };
        src.one_shot_count = 1;
        mixer.sources.insert(10, src);

        let dsp = AtomicU64::new(0);
        let mut out = vec![0.0f32; 8 * 2];
        mixer.render_interleaved(&mut out, 2, &dsp);

        assert!((out[0] - 0.75).abs() < 1e-3);
        assert!((out[1] - 0.75).abs() < 1e-3);
        assert!((out[4] - 0.5).abs() < 1e-3);
        assert!((out[14] - 0.5).abs() < 1e-3);
        assert_eq!(dsp.load(Ordering::Relaxed), 8);
        assert_eq!(mixer.sources[&10].one_shot_count, 0);
        assert_eq!(mixer.sources[&10].main_state, voice_state::PLAYING);
    }

    #[test]
    fn mixer_respects_listener_pause_and_ignore_flag() {
        let mut mixer = MixerState::new();
        mixer.listener_paused = true;
        mixer.clips.insert(
            1,
            Arc::new(ClipData {
                frames: 8,
                channels: 1,
                frequency: 48_000,
                samples: vec![f32_to_i16(0.4); 8],
                lazy_source: None,
            }),
        );
        let mut s1 = SourceEntry::default();
        s1.params.clip = 1;
        s1.main_state = voice_state::PLAYING;
        mixer.sources.insert(1, s1);

        let dsp = AtomicU64::new(0);
        let mut out = vec![0.0f32; 4 * 2];
        mixer.render_interleaved(&mut out, 2, &dsp);
        assert!(out.iter().all(|&x| x == 0.0));

        mixer.sources.get_mut(&1).unwrap().params.flags = source_flags::IGNORE_LISTENER_PAUSE;
        mixer.render_interleaved(&mut out, 2, &dsp);
        assert!((out[0] - 0.4).abs() < 1e-3);
    }

    #[test]
    fn decodes_minimal_pcm16_wav_via_symphonia() {
        let mut wav = Vec::new();
        let samples: [i16; 4] = [0, 16384, -16384, 32767];
        let data_len = (samples.len() * 2) as u32;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&44100u32.to_le_bytes());
        wav.extend_from_slice(&(44100u32 * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            wav.extend_from_slice(&s.to_le_bytes());
        }
        let decoded = decode_with_symphonia(wav, Some("wav")).unwrap();
        assert_eq!(decoded.channels, 1);
        assert_eq!(decoded.frequency, 44100);
        assert_eq!(decoded.frames, 4);
        assert!((i16_to_f32(decoded.samples[1]) - 0.5).abs() < 1e-3);
        assert!((i16_to_f32(decoded.samples[2]) + 0.5).abs() < 1e-3);
    }

    #[test]
    fn play_command_restarts_active_source_and_preserves_paused_position() {
        let clip_handle = 990_101;
        let src_handle = 990_102;
        unsafe {
            unbound_ios_audio_create_clip(clip_handle, 100, 1, 48_000, 0);
            let pkt = AudioSourcePacket {
                clip: clip_handle,
                group: 0,
                position: Vec3::default(),
                velocity: Vec3::default(),
                volume: 1.0,
                pitch: 1.0,
                pan_stereo: 0.0,
                spatial_blend: 0.0,
                spread: 0.0,
                doppler_level: 0.0,
                min_distance: 1.0,
                max_distance: 500.0,
                reverb_zone_mix: 1.0,
                rolloff_mode: 0,
                priority: 128,
                flags: 0,
                curve_length: 0,
                _pad: 0,
                rolloff_curve: std::ptr::null(),
                spatial_blend_curve: std::ptr::null(),
                spread_curve: std::ptr::null(),
                filter_count: 0,
                _pad2: 0,
                filters: std::ptr::null(),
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
                doppler_listener_position: Vec3::default(),
                source_matrix: [0.0; 16],
            };
            unbound_ios_audio_update_source(src_handle, &pkt);
            let play = AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            };
            let seek = AudioSourceCommand {
                kind: command::SEEK,
                time: 42.0,
                ..Default::default()
            };
            let pause = AudioSourceCommand {
                kind: command::PAUSE,
                ..Default::default()
            };
            let sched_end = AudioSourceCommand {
                kind: command::SET_SCHEDULED_END,
                time: 5.0,
                ..Default::default()
            };

            unbound_ios_audio_source_command(src_handle, &play);
            unbound_ios_audio_source_command(src_handle, &seek);
            unbound_ios_audio_source_command(src_handle, &sched_end);
            unbound_ios_audio_source_command(src_handle, &play);
            let mut st = AudioSourceState::default();
            unbound_ios_audio_source_state(src_handle, &mut st);
            assert_eq!(st.main, voice_state::PLAYING);
            assert_eq!(st.position, 0.0);

            unbound_ios_audio_source_command(src_handle, &seek);
            unbound_ios_audio_source_command(src_handle, &pause);
            unbound_ios_audio_source_command(src_handle, &play);
            unbound_ios_audio_source_state(src_handle, &mut st);
            assert_eq!(st.main, voice_state::PLAYING);
            assert_eq!(st.position, 42.0);

            unbound_ios_audio_release_source(src_handle);
            unbound_ios_audio_release_clip(clip_handle);
        }
    }

    #[test]
    fn mixer_keeps_one_shots_at_zero_pitch_and_sanitizes_nan_params() {
        let mut mixer = MixerState::new();
        let dsp = AtomicU64::new(0);
        mixer.clips.insert(
            1,
            Arc::new(ClipData {
                frames: 64,
                channels: 1,
                frequency: 48_000,
                samples: vec![16_384; 64],
                lazy_source: None,
            }),
        );
        let mut src = SourceEntry::default();
        src.params.clip = 1;
        src.params.volume = 1.0;
        src.params.pitch = 0.0;
        src.one_shots[0] = OneShotVoice {
            clip: 1,
            position: 0.0,
            volume_scale: 1.0,
            active: true,
        };
        src.one_shot_count = 1;
        mixer.sources.insert(10, src);

        let mut out = vec![0.0f32; 32 * 2];
        mixer.render_interleaved(&mut out, 2, &dsp);
        assert_eq!(mixer.sources[&10].one_shot_count, 1);
        assert!(mixer.sources[&10].one_shots[0].active);

        // NaN pitch/volume/pan must never poison output samples.
        let s = mixer.sources.get_mut(&10).unwrap();
        s.params.pitch = f32::NAN;
        s.params.volume = f32::NAN;
        s.params.pan_stereo = f32::NAN;
        s.main_state = voice_state::PLAYING;
        mixer.render_interleaved(&mut out, 2, &dsp);
        assert!(out.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn seek_sanitizes_nan_and_infinity_without_terminating_playback() {
        let clip_handle = 801;
        let src_handle = 802;
        unsafe {
            unbound_ios_audio_create_clip(clip_handle, 256, 1, 48_000, 0);
            let mut pkt: AudioSourcePacket = std::mem::zeroed();
            pkt.clip = clip_handle;
            pkt.volume = 1.0;
            pkt.pitch = 1.0;
            unbound_ios_audio_update_source(src_handle, &pkt);

            let play = AudioSourceCommand {
                kind: command::PLAY,
                ..Default::default()
            };
            let seek_nan = AudioSourceCommand {
                kind: command::SEEK,
                time: f64::NAN,
                ..Default::default()
            };
            unbound_ios_audio_source_command(src_handle, &play);
            unbound_ios_audio_source_command(src_handle, &seek_nan);
            let mut st = AudioSourceState::default();
            unbound_ios_audio_source_state(src_handle, &mut st);
            assert_eq!(st.main, voice_state::PLAYING);
            assert_eq!(st.position, 0.0);

            unbound_ios_audio_release_source(src_handle);
            unbound_ios_audio_release_clip(clip_handle);
        }
    }
}
