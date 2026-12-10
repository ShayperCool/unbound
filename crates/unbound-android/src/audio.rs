//! Real-time Android audio engine (`AAudio` via `libaaudio.so`) + `AudioClip` decoding
//! (AssetBundle FSB5 Vorbis/PCM16/IMA-ADPCM via `unbound-bundle::fsb5`, plus `.wav`/`.ogg`/
//! `.mp3`/`.flac`/`.aiff` via `symphonia`) and zero-allocation stereo mixing.
//!
//! Exports the exact `NativeApi` audio C ABI (`AudioClipInfo`, `AudioSourcePacket`,
//! `AudioSourceCommand`, `AudioSourceState`, `AudioFramePacket`, `AudioStatus`) shared with
//! `managed/UnityEngine/Audio/AudioProtocol.cs` so `UnityEngine.AudioSource`, `AudioClip`,
//! `AudioListener`, `AudioSettings`, and `AudioMixerGroup` run natively on Android.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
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
// Decoded clips, voices, and zero-alloc real-time mixer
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
    Fsb5 { bytes: Vec<u8>, subsound: usize },
    /// Project asset GUID (packed file remains on disk).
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
    /// Pre-allocated float mix scratch for `PCM_I16` AAudio fallback (zero-alloc on callback).
    #[cfg(target_os = "android")]
    pcm16_mix_scratch: Vec<f32>,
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
            #[cfg(target_os = "android")]
            pcm16_mix_scratch: vec![0.0; OUTPUT_RING_FRAMES * 2],
        }
    }

    /// Zero-allocation stereo/multichannel render into `out` (`frames * channels` interleaved floats).
    /// Safe to invoke directly from an AAudio real-time callback thread.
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
            let (pan_l, pan_r) = pan_gains(pan);
            let base_gain = if muted || !self.has_listener {
                0.0
            } else {
                (p.volume * group.gain * listener_vol * spatial_gain).clamp(0.0, 4.0)
            };
            let pitch = (p.pitch * group.pitch).clamp(-16.0, 16.0);

            // Handle scheduled start transition.
            if src.main_state == voice_state::SCHEDULED && dsp_end_sec >= src.scheduled_start {
                src.main_state = voice_state::PLAYING;
            }

            // Mix main voice.
            if src.main_state == voice_state::PLAYING {
                if let Some(clip) = self.clips.get(&p.clip) {
                    if clip.frames > 0 && clip.channels > 0 && pitch != 0.0 {
                        let step = (clip.frequency as f64 / rate) * f64::from(pitch);
                        let end_limit = if src.has_scheduled_end {
                            ((src.scheduled_end - dsp_start_sec) * rate).clamp(0.0, frames as f64)
                                as usize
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

            // Mix polyphonic one-shots.
            if src.one_shot_count > 0 {
                let mut alive = 0usize;
                for os in &mut src.one_shots {
                    if !os.active {
                        continue;
                    }
                    if let Some(clip) = self.clips.get(&os.clip) {
                        if clip.frames > 0 && clip.channels > 0 && pitch != 0.0 {
                            let step = (clip.frequency as f64 / rate) * f64::from(pitch.abs());
                            let g = (base_gain * os.volume_scale).clamp(0.0, 4.0);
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

        // Clamp output to [-1, 1] and update listener output ring buffer (zero allocations).
        let ring_len = self.output_ring_l.len();
        for f in 0..frames {
            let base = f * channels;
            let l = out[base].clamp(-1.0, 1.0);
            let r = if channels >= 2 {
                out[base + 1].clamp(-1.0, 1.0)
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
    if total == 0 || ch == 0 || samples.len() < total * ch {
        return true;
    }
    let total_f = total as f64;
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
    let min_d = min_dist.max(0.0001);
    let max_d = max_dist.max(min_d + 0.0001);
    let atten = match rolloff_mode {
        1 => {
            // Linear rolloff
            if dist <= min_d {
                1.0
            } else if dist >= max_d {
                0.0
            } else {
                1.0 - (dist - min_d) / (max_d - min_d)
            }
        }
        _ => {
            // Logarithmic (inverse-distance) rolloff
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
// AudioEngine singleton + AAudio dynamic loader (Android API 26+)
// ============================================================================

struct AudioEngine {
    mixer: Mutex<MixerState>,
    dsp_frames: AtomicU64,
    sample_rate: AtomicU32,
    #[cfg(target_os = "android")]
    stream_channels: AtomicU32,
    #[cfg(target_os = "android")]
    stream_format: AtomicU32,
    has_device: AtomicBool,
    device_disconnected: AtomicBool,
    #[cfg(target_os = "android")]
    aaudio: Mutex<Option<aaudio::AAudioStreamHandle>>,
}

impl AudioEngine {
    fn new() -> Self {
        Self {
            mixer: Mutex::new(MixerState::new()),
            dsp_frames: AtomicU64::new(0),
            sample_rate: AtomicU32::new(DEFAULT_SAMPLE_RATE),
            #[cfg(target_os = "android")]
            stream_channels: AtomicU32::new(2),
            #[cfg(target_os = "android")]
            stream_format: AtomicU32::new(2), // AAUDIO_FORMAT_PCM_FLOAT
            has_device: AtomicBool::new(false),
            device_disconnected: AtomicBool::new(false),
            #[cfg(target_os = "android")]
            aaudio: Mutex::new(None),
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

/// Initializes the Android AAudio output stream (safe to call once at startup).
pub fn init_device() {
    #[cfg(target_os = "android")]
    {
        let eng = engine();
        let mut slot = eng.aaudio.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return;
        }
        match aaudio::AAudioStreamHandle::open_and_start(
            DEFAULT_SAMPLE_RATE,
            |rate, ch, fmt, burst| {
                // Configure mixer & stream atomics BEFORE `request_start` so the very first
                // real-time callback sees exact hardware channels, format, and sample rate.
                eng.sample_rate.store(rate, Ordering::Release);
                eng.stream_channels.store(ch, Ordering::Release);
                eng.stream_format.store(fmt as u32, Ordering::Release);
                if let Ok(mut m) = eng.mixer.lock() {
                    m.sample_rate = rate;
                    if burst > 0 {
                        m.dsp_buffer_size = burst;
                    }
                }
            },
        ) {
            Ok(stream) => {
                let rate = stream.sample_rate;
                let burst = stream.frames_per_burst;
                eng.has_device.store(true, Ordering::Release);
                eng.device_disconnected.store(false, Ordering::Release);
                crate::android_log_info(&format!(
                    "Unbound: AAudio output stream started ({rate} Hz, {} ch, fmt={}, burst={burst} frames)",
                    stream.channels, stream.format
                ));
                *slot = Some(stream);
            }
            Err(err) => {
                crate::android_log_warn(&format!(
                    "Unbound: AAudio output unavailable ({err:#}); falling back to virtual audio clock"
                ));
            }
        }
    }
}

/// Pauses real-time AAudio output when Android suspends / pauses the Activity.
pub fn pause_device() {
    #[cfg(target_os = "android")]
    {
        let eng = engine();
        if let Ok(mut slot) = eng.aaudio.lock()
            && let Some(stream) = slot.as_mut()
        {
            stream.pause();
            crate::android_log_info("Unbound: AAudio output stream paused");
        }
    }
}

/// Resumes (or reopens if disconnected) real-time AAudio output when Android resumes the Activity.
pub fn resume_device() {
    #[cfg(target_os = "android")]
    {
        let eng = engine();
        if eng.device_disconnected.swap(false, Ordering::AcqRel) {
            if let Ok(mut slot) = eng.aaudio.lock() {
                *slot = None;
            }
            eng.has_device.store(false, Ordering::Release);
            init_device();
            return;
        }
        if let Ok(mut slot) = eng.aaudio.lock() {
            if let Some(stream) = slot.as_mut() {
                if stream.resume() {
                    crate::android_log_info("Unbound: AAudio output stream resumed");
                } else {
                    *slot = None;
                    eng.has_device.store(false, Ordering::Release);
                    drop(slot);
                    init_device();
                }
            } else {
                drop(slot);
                init_device();
            }
        }
    }
}

/// Stops and closes the AAudio stream on application exit.
pub fn shutdown_device() {
    #[cfg(target_os = "android")]
    {
        let eng = engine();
        if let Ok(mut slot) = eng.aaudio.lock() {
            *slot = None;
        }
        eng.has_device.store(false, Ordering::Release);
    }
}

#[cfg(target_os = "android")]
mod aaudio {
    use super::*;
    use std::ffi::c_void;

    type AAudioStreamBuilder = c_void;
    type AAudioStream = c_void;
    type AAudioResult = i32;
    type AAudioDataCallbackResult = i32;

    const AAUDIO_OK: AAudioResult = 0;
    const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
    const AAUDIO_SHARING_MODE_SHARED: i32 = 1;
    const AAUDIO_FORMAT_PCM_I16: i32 = 1;
    const AAUDIO_FORMAT_PCM_FLOAT: i32 = 2;
    const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
    const AAUDIO_USAGE_GAME: i32 = 14;
    const AAUDIO_CALLBACK_RESULT_CONTINUE: AAudioDataCallbackResult = 0;
    const AAUDIO_CALLBACK_RESULT_STOP: AAudioDataCallbackResult = 1;

    type DataCallbackFn = unsafe extern "C" fn(
        stream: *mut AAudioStream,
        user_data: *mut c_void,
        audio_data: *mut c_void,
        num_frames: i32,
    ) -> AAudioDataCallbackResult;

    type ErrorCallbackFn = unsafe extern "C" fn(
        stream: *mut AAudioStream,
        user_data: *mut c_void,
        error: AAudioResult,
    );

    struct AAudioFns {
        _lib: libloading::Library,
        create_builder: unsafe extern "C" fn(*mut *mut AAudioStreamBuilder) -> AAudioResult,
        delete_builder: unsafe extern "C" fn(*mut AAudioStreamBuilder) -> AAudioResult,
        set_direction: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_format: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_channel_count: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_sample_rate: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_performance_mode: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_sharing_mode: unsafe extern "C" fn(*mut AAudioStreamBuilder, i32),
        set_usage: Option<unsafe extern "C" fn(*mut AAudioStreamBuilder, i32)>,
        set_data_callback:
            unsafe extern "C" fn(*mut AAudioStreamBuilder, DataCallbackFn, *mut c_void),
        set_error_callback:
            unsafe extern "C" fn(*mut AAudioStreamBuilder, ErrorCallbackFn, *mut c_void),
        open_stream:
            unsafe extern "C" fn(*mut AAudioStreamBuilder, *mut *mut AAudioStream) -> AAudioResult,
        request_start: unsafe extern "C" fn(*mut AAudioStream) -> AAudioResult,
        request_pause: unsafe extern "C" fn(*mut AAudioStream) -> AAudioResult,
        request_stop: unsafe extern "C" fn(*mut AAudioStream) -> AAudioResult,
        close_stream: unsafe extern "C" fn(*mut AAudioStream) -> AAudioResult,
        get_sample_rate: unsafe extern "C" fn(*mut AAudioStream) -> i32,
        get_channel_count: unsafe extern "C" fn(*mut AAudioStream) -> i32,
        get_format: unsafe extern "C" fn(*mut AAudioStream) -> i32,
        get_frames_per_burst: unsafe extern "C" fn(*mut AAudioStream) -> i32,
    }

    unsafe impl Send for AAudioFns {}
    unsafe impl Sync for AAudioFns {}

    fn load_aaudio_fns() -> Result<&'static AAudioFns> {
        static FNS: OnceLock<std::result::Result<AAudioFns, String>> = OnceLock::new();
        let res = FNS.get_or_init(|| unsafe {
            let lib = libloading::Library::new("libaaudio.so")
                .map_err(|e| format!("dlopen libaaudio.so failed: {e}"))?;
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get($name).map_err(|e| {
                        format!(
                            "missing export {}: {e}",
                            std::str::from_utf8($name).unwrap_or("?")
                        )
                    })?
                };
            }
            let set_usage = lib.get(b"AAudioStreamBuilder_setUsage\0").ok().map(|s| *s);
            Ok(AAudioFns {
                create_builder: sym!(b"AAudio_createStreamBuilder\0"),
                delete_builder: sym!(b"AAudioStreamBuilder_delete\0"),
                set_direction: sym!(b"AAudioStreamBuilder_setDirection\0"),
                set_format: sym!(b"AAudioStreamBuilder_setFormat\0"),
                set_channel_count: sym!(b"AAudioStreamBuilder_setChannelCount\0"),
                set_sample_rate: sym!(b"AAudioStreamBuilder_setSampleRate\0"),
                set_performance_mode: sym!(b"AAudioStreamBuilder_setPerformanceMode\0"),
                set_sharing_mode: sym!(b"AAudioStreamBuilder_setSharingMode\0"),
                set_usage,
                set_data_callback: sym!(b"AAudioStreamBuilder_setDataCallback\0"),
                set_error_callback: sym!(b"AAudioStreamBuilder_setErrorCallback\0"),
                open_stream: sym!(b"AAudioStreamBuilder_openStream\0"),
                request_start: sym!(b"AAudioStream_requestStart\0"),
                request_pause: sym!(b"AAudioStream_requestPause\0"),
                request_stop: sym!(b"AAudioStream_requestStop\0"),
                close_stream: sym!(b"AAudioStream_close\0"),
                get_sample_rate: sym!(b"AAudioStream_getSampleRate\0"),
                get_channel_count: sym!(b"AAudioStream_getChannelCount\0"),
                get_format: sym!(b"AAudioStream_getFormat\0"),
                get_frames_per_burst: sym!(b"AAudioStream_getFramesPerBurst\0"),
                _lib: lib,
            })
        });
        match res {
            Ok(fns) => Ok(fns),
            Err(msg) => bail!("{msg}"),
        }
    }

    unsafe extern "C" fn data_callback(
        _stream: *mut AAudioStream,
        _user_data: *mut c_void,
        audio_data: *mut c_void,
        num_frames: i32,
    ) -> AAudioDataCallbackResult {
        if audio_data.is_null() || num_frames <= 0 {
            return AAUDIO_CALLBACK_RESULT_CONTINUE;
        }
        let eng = engine();
        let channels = (eng.stream_channels.load(Ordering::Acquire) as usize).max(1);
        let format = eng.stream_format.load(Ordering::Acquire) as i32;
        let frames = num_frames as usize;
        let total_samples = frames.saturating_mul(channels);

        if format == AAUDIO_FORMAT_PCM_FLOAT {
            let out =
                unsafe { std::slice::from_raw_parts_mut(audio_data.cast::<f32>(), total_samples) };
            // Real-time thread: never block on lock contention; output silence if briefly locked.
            if let Ok(mut mixer) = eng.mixer.try_lock() {
                mixer.render_interleaved(out, channels, &eng.dsp_frames);
            } else {
                out.fill(0.0);
                eng.dsp_frames.fetch_add(frames as u64, Ordering::Release);
            }
            AAUDIO_CALLBACK_RESULT_CONTINUE
        } else if format == AAUDIO_FORMAT_PCM_I16 {
            let out_i16 =
                unsafe { std::slice::from_raw_parts_mut(audio_data.cast::<i16>(), total_samples) };
            if let Ok(mut mixer) = eng.mixer.try_lock() {
                if total_samples <= mixer.pcm16_mix_scratch.len() {
                    let mut scratch = std::mem::take(&mut mixer.pcm16_mix_scratch);
                    mixer.render_interleaved(
                        &mut scratch[..total_samples],
                        channels,
                        &eng.dsp_frames,
                    );
                    for (dst, &src) in out_i16.iter_mut().zip(&scratch[..total_samples]) {
                        *dst = f32_to_i16(src);
                    }
                    mixer.pcm16_mix_scratch = scratch;
                } else {
                    out_i16.fill(0);
                    eng.dsp_frames.fetch_add(frames as u64, Ordering::Release);
                }
            } else {
                out_i16.fill(0);
                eng.dsp_frames.fetch_add(frames as u64, Ordering::Release);
            }
            AAUDIO_CALLBACK_RESULT_CONTINUE
        } else {
            AAUDIO_CALLBACK_RESULT_STOP
        }
    }

    unsafe extern "C" fn error_callback(
        _stream: *mut AAudioStream,
        _user_data: *mut c_void,
        _error: AAudioResult,
    ) {
        engine().device_disconnected.store(true, Ordering::Release);
    }

    pub struct AAudioStreamHandle {
        fns: &'static AAudioFns,
        stream: *mut AAudioStream,
        pub sample_rate: u32,
        pub channels: u32,
        pub format: i32,
        pub frames_per_burst: u32,
    }

    unsafe impl Send for AAudioStreamHandle {}

    impl AAudioStreamHandle {
        pub fn open_and_start<F>(requested_rate: u32, before_start: F) -> Result<Self>
        where
            F: FnOnce(u32, u32, i32, u32),
        {
            let fns = load_aaudio_fns()?;
            let mut builder: *mut AAudioStreamBuilder = std::ptr::null_mut();
            let rc = unsafe { (fns.create_builder)(&mut builder) };
            if rc != AAUDIO_OK || builder.is_null() {
                bail!("AAudio_createStreamBuilder failed with {rc}");
            }
            let channels: u32 = 2;
            unsafe {
                (fns.set_direction)(builder, AAUDIO_DIRECTION_OUTPUT);
                (fns.set_format)(builder, AAUDIO_FORMAT_PCM_FLOAT);
                (fns.set_channel_count)(builder, channels as i32);
                (fns.set_sample_rate)(builder, requested_rate as i32);
                (fns.set_performance_mode)(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
                (fns.set_sharing_mode)(builder, AAUDIO_SHARING_MODE_SHARED);
                if let Some(set_usage) = fns.set_usage {
                    set_usage(builder, AAUDIO_USAGE_GAME);
                }
                (fns.set_data_callback)(builder, data_callback, std::ptr::null_mut());
                (fns.set_error_callback)(builder, error_callback, std::ptr::null_mut());
            }
            let mut stream: *mut AAudioStream = std::ptr::null_mut();
            let open_rc = unsafe { (fns.open_stream)(builder, &mut stream) };
            unsafe {
                (fns.delete_builder)(builder);
            }
            if open_rc != AAUDIO_OK || stream.is_null() {
                bail!("AAudioStreamBuilder_openStream failed with {open_rc}");
            }
            let actual_rate = unsafe { (fns.get_sample_rate)(stream) }.max(8000) as u32;
            let actual_channels = unsafe { (fns.get_channel_count)(stream) }.max(1) as u32;
            let actual_format = unsafe { (fns.get_format)(stream) };
            let burst = unsafe { (fns.get_frames_per_burst)(stream) }.max(0) as u32;
            if actual_format != AAUDIO_FORMAT_PCM_FLOAT && actual_format != AAUDIO_FORMAT_PCM_I16 {
                unsafe {
                    (fns.close_stream)(stream);
                }
                bail!("unsupported AAudio stream format {actual_format}");
            }
            before_start(actual_rate, actual_channels, actual_format, burst);
            let start_rc = unsafe { (fns.request_start)(stream) };
            if start_rc != AAUDIO_OK {
                unsafe {
                    (fns.close_stream)(stream);
                }
                bail!("AAudioStream_requestStart failed with {start_rc}");
            }
            Ok(Self {
                fns,
                stream,
                sample_rate: actual_rate,
                channels: actual_channels,
                format: actual_format,
                frames_per_burst: burst,
            })
        }

        pub fn pause(&mut self) {
            if !self.stream.is_null() {
                unsafe {
                    (self.fns.request_pause)(self.stream);
                }
            }
        }

        pub fn resume(&mut self) -> bool {
            if self.stream.is_null() {
                return false;
            }
            unsafe { (self.fns.request_start)(self.stream) == AAUDIO_OK }
        }
    }

    impl Drop for AAudioStreamHandle {
        fn drop(&mut self) {
            if !self.stream.is_null() {
                unsafe {
                    (self.fns.request_stop)(self.stream);
                    (self.fns.close_stream)(self.stream);
                }
                self.stream = std::ptr::null_mut();
            }
        }
    }
}

// ============================================================================
// Audio file & FSB5 decoding
// ============================================================================

fn decode_with_symphonia(bytes: Vec<u8>, ext_hint: Option<&str>) -> Result<ClipData> {
    let mut hint = Hint::new();
    if let Some(ext) = ext_hint {
        hint.with_extension(ext);
    }
    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| anyhow!("probing audio format: {e}"))?;
    let track = format
        .default_track(TrackType::Audio)
        .context("audio file has no default audio track")?;
    let track_id = track.id;
    let codec_params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .context("audio track missing codec parameters")?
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
    // Split from right: `<stream>:<offset>:<size>:<subsound>`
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
/// Keeps the compact compressed FSB5 slice so lazy decoding still succeeds after `AssetBundle.Unload(false)`.
fn probe_bundle_clip(key: &str) -> Result<ClipData> {
    let (bundle_id, stream_name, offset, size, subsound) = parse_bundle_clip_key(key)?;
    let fsb_bytes = crate::bundles::read_stream_slice(bundle_id, stream_name, offset, size)?;
    let sound = unbound_bundle::fsb5::parse(&fsb_bytes, subsound)
        .with_context(|| format!("probing FSB5 clip from {stream_name}@{offset}+{size}"))?;
    Ok(ClipData {
        frames: sound.frames,
        channels: sound.channels,
        frequency: sound.rate,
        samples: Vec::new(),
        lazy_source: Some(LazyClipSource::Fsb5 {
            bytes: fsb_bytes,
            subsound,
        }),
    })
}

fn decode_fsb5_bytes(fsb_bytes: &[u8], subsound: usize) -> Result<ClipData> {
    let decoded = unbound_bundle::fsb5::decode(fsb_bytes, subsound)
        .with_context(|| format!("decoding FSB5 subsound {subsound}"))?;
    let samples: Vec<i16> = decoded.samples.into_iter().map(f32_to_i16).collect();
    let frames = if decoded.channels > 0 {
        samples.len() / decoded.channels
    } else {
        0
    };
    Ok(ClipData {
        frames,
        channels: decoded.channels,
        frequency: decoded.rate,
        samples,
        lazy_source: None,
    })
}

/// Decodes a lazily probed clip on the main thread (outside the mixer lock) before first playback.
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
            if let Ok(mut m) = engine().mixer.lock() {
                m.clips.insert(handle, Arc::new(clip));
            }
        }
        Err(err) => {
            crate::android_log_warn(&format!(
                "Unbound: lazy audio decode for clip {handle} failed: {err:#}"
            ));
            // Clear lazy_source so we do not retry a failing clip on every play call.
            if let Ok(mut m) = engine().mixer.lock()
                && let Some(c) = m.clips.get_mut(&handle)
            {
                Arc::make_mut(c).lazy_source = None;
            }
        }
    }
}

fn decode_project_clip_by_guid(guid: &str) -> Result<ClipData> {
    let path = crate::managed_host::resolve_packed_asset_file_by_guid(guid)
        .with_context(|| format!("audio asset guid '{guid}' not found in Android pack"))?;
    let ext = Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let bytes = std::fs::read(&path)
        .with_context(|| format!("reading packed audio file {}", path.display()))?;
    let mut clip = decode_with_symphonia(bytes, ext.as_deref())?;
    clip.lazy_source = Some(LazyClipSource::AssetGuid(guid.to_string()));
    Ok(clip)
}

// ============================================================================
// JSON RPC handlers (called by `unbound_android_call`)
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
        "audio-mixer-group" => Some(Ok("{}".to_string())),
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
        if let Some(r) = val.get("sampleRate").and_then(|v| v.as_u64())
            && r >= 8000
        {
            m.sample_rate = r as u32;
            engine().sample_rate.store(r as u32, Ordering::Release);
        }
        if let Some(b) = val.get("dspBufferSize").and_then(|v| v.as_u64())
            && b >= 64
        {
            m.dsp_buffer_size = b as u32;
        }
        if let Some(sm) = val.get("speakerMode").and_then(|v| v.as_i64()) {
            m.speaker_mode = sm as i32;
        }
    }
    r#"{"ok":true}"#.to_string()
}

// ============================================================================
// NativeApi C exports (called by `Unbound.AndroidHost/AndroidEntry.cs`)
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_import_clip(
    handle: u64,
    guid: *const u8,
    guid_len: i32,
    out_info: *mut AudioClipInfo,
) -> i32 {
    if handle == 0 || guid.is_null() || guid_len <= 0 || out_info.is_null() {
        return 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(guid, guid_len as usize) };
    let key = String::from_utf8_lossy(slice);
    // Probe bundle FSB5 headers without allocating PCM until first play; decode loose project files.
    let decoded = if key.starts_with("bundle:") {
        probe_bundle_clip(&key)
    } else {
        decode_project_clip_by_guid(&key.to_ascii_lowercase())
    };
    let clip = match decoded {
        Ok(c) => c,
        Err(err) => {
            crate::android_log_warn(&format!("Unbound: audio import '{key}' failed: {err:#}"));
            return 1;
        }
    };
    let info = AudioClipInfo {
        frames: clip.frames as i32,
        channels: clip.channels as i32,
        frequency: clip.frequency as i32,
        load_type: 0, // DecompressOnLoad
        preload: 1,
        load_in_background: 0,
        ambisonic: i32::from(key.ends_with("#ambisonic")),
        compression_format: 1, // Vorbis / PCM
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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_decode_clip(
    handle: u64,
    data: *const u8,
    len: i32,
    audio_type: i32,
    header_only: i32,
    out_info: *mut AudioClipInfo,
) -> i32 {
    if data.is_null() || len <= 0 || out_info.is_null() {
        return 1;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) }.to_vec();
    let ext = match audio_type {
        2 => Some("aiff"),
        13 => Some("mp3"),
        14 => Some("ogg"),
        20 => Some("wav"),
        _ => None,
    };
    let Ok(clip) = decode_with_symphonia(bytes, ext) else {
        return 1;
    };
    let info = AudioClipInfo {
        frames: clip.frames as i32,
        channels: clip.channels as i32,
        frequency: clip.frequency as i32,
        load_type: 0,
        preload: 1,
        load_in_background: 0,
        ambisonic: 0,
        compression_format: 0,
        is_tracker: 0,
    };
    if header_only == 0
        && handle != 0
        && let Ok(mut m) = engine().mixer.lock()
    {
        m.clips.insert(handle, Arc::new(clip));
    }
    unsafe {
        *out_info = info;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_create_clip(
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
    let clip = ClipData {
        frames: f,
        channels: c,
        frequency: frequency as u32,
        samples: vec![0i16; f.saturating_mul(c)],
        lazy_source: None,
    };
    if let Ok(mut m) = engine().mixer.lock() {
        m.clips.insert(handle, Arc::new(clip));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_clip_data(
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
    let slice = unsafe { std::slice::from_raw_parts_mut(data, len as usize) };
    let Ok(mut m) = engine().mixer.lock() else {
        return 0;
    };
    let Some(clip_arc) = m.clips.get_mut(&handle) else {
        return 0;
    };
    let total = clip_arc.samples.len();
    let ch = clip_arc.channels;
    if total == 0 || ch == 0 {
        return 0;
    }
    let start = (offset_frames as usize).saturating_mul(ch) % total;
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
pub unsafe extern "C" fn unbound_android_audio_release_clip(handle: u64) {
    if handle != 0
        && let Ok(mut m) = engine().mixer.lock()
    {
        m.clips.remove(&handle);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_update_source(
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
pub unsafe extern "C" fn unbound_android_audio_source_command(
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
    let entry = m.sources.entry(handle).or_default();
    match c.kind {
        command::PLAY => {
            if entry.main_state == voice_state::PAUSED {
                entry.main_state = voice_state::PLAYING;
            } else {
                // Restart from pending seek, else 0 (or clip end for reverse playback), and clear any stale scheduled end.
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
                    // PlayDelayed passes negative delay in seconds relative to now.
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
                    // Steal oldest slot (index 0) without allocating.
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
            let target = c.time.max(0.0);
            entry.main_pos = target;
            if entry.main_state == voice_state::NONE {
                entry.pending_seek = Some(target);
            }
            1
        }
        command::SET_SCHEDULED_START => {
            entry.scheduled_start = c.time;
            if entry.main_state == voice_state::NONE {
                entry.main_state = voice_state::SCHEDULED;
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
pub unsafe extern "C" fn unbound_android_audio_source_state(
    handle: u64,
    out_state: *mut AudioSourceState,
) {
    if out_state.is_null() {
        return;
    }
    let state = if handle != 0
        && let Ok(m) = engine().mixer.lock()
    {
        m.sources
            .get(&handle)
            .map(|s| AudioSourceState {
                main: s.main_state,
                one_shots: s.one_shot_count as i32,
                is_virtual: 0,
                has_channel: i32::from(s.main_state != voice_state::NONE),
                position: s.main_pos,
            })
            .unwrap_or_default()
    } else {
        AudioSourceState::default()
    };
    unsafe {
        *out_state = state;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_release_source(handle: u64) {
    if handle != 0
        && let Ok(mut m) = engine().mixer.lock()
    {
        m.sources.remove(&handle);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_update_group(handle: u64, gain: f32, pitch: f32) {
    if handle != 0
        && let Ok(mut m) = engine().mixer.lock()
    {
        m.groups.insert(handle, GroupParams { gain, pitch });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_frame(
    packet: *const AudioFramePacket,
    out_status: *mut AudioStatus,
) {
    let eng = engine();
    if eng.device_disconnected.load(Ordering::Acquire) {
        resume_device();
    }
    let mut status = AudioStatus {
        dsp_time: eng.dsp_time(),
        sample_rate: eng.sample_rate.load(Ordering::Acquire) as i32,
        buffer_size: DEFAULT_DSP_BUFFER_SIZE as i32,
        speaker_mode: 2,
        device: i32::from(eng.has_device.load(Ordering::Acquire)),
        real_voices: 0,
        playing_sources: 0,
    };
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
        let (playing, voices) = m.count_playing_sources();
        status.sample_rate = m.sample_rate as i32;
        status.buffer_size = m.dsp_buffer_size as i32;
        status.speaker_mode = m.speaker_mode;
        status.real_voices = voices;
        status.playing_sources = playing;
    }
    if !out_status.is_null() {
        unsafe {
            *out_status = status;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_audio_dsp_time() -> f64 {
    engine().dsp_time()
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_audio_advance(real_delta: f64) {
    let eng = engine();
    if eng.has_device.load(Ordering::Acquire) {
        // Real AAudio device advances dsp_frames directly on its output thread.
        return;
    }
    if !real_delta.is_finite() || real_delta <= 0.0 {
        return;
    }
    if let Ok(mut m) = eng.mixer.lock() {
        let rate = m.sample_rate.max(1) as f64;
        let block = m.dsp_buffer_size.max(64) as usize;
        m.virtual_remainder_frames += real_delta * rate;
        let blocks = (m.virtual_remainder_frames / block as f64).floor() as usize;
        if blocks > 0 {
            m.virtual_remainder_frames -= (blocks * block) as f64;
            let mut scratch = [0.0f32; 2048];
            let mut remaining = blocks * block;
            while remaining > 0 {
                let chunk = remaining.min(scratch.len() / 2);
                m.render_interleaved(&mut scratch[..chunk * 2], 2, &eng.dsp_frames);
                remaining -= chunk;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unbound_android_audio_output_data(
    _handle: u64,
    channel: i32,
    data: *mut f32,
    len: i32,
    _window: i32,
) -> i32 {
    if data.is_null() || len <= 0 {
        return 0;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(data, len as usize) };
    let Ok(m) = engine().mixer.lock() else {
        out.fill(0.0);
        return 1;
    };
    let ring = if channel == 1 {
        &m.output_ring_r
    } else {
        &m.output_ring_l
    };
    let rlen = ring.len();
    let start = (m.output_ring_pos + rlen - (out.len() % rlen)) % rlen;
    for (i, dst) in out.iter_mut().enumerate() {
        *dst = ring[(start + i) % rlen];
    }
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn unbound_android_audio_set_callback(_cb: Option<AudioCallback>) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn audio_abi_layouts_match_managed_protocol() {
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

        // First 2 frames: main (0.5) + one-shot (0.25) = 0.75 on both L and R.
        assert!((out[0] - 0.75).abs() < 1e-3);
        assert!((out[1] - 0.75).abs() < 1e-3);
        assert!((out[2] - 0.75).abs() < 1e-3);
        // Frames 2..8: one-shot ended, looping main voice continues at 0.5.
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

        // Now mark IGNORE_LISTENER_PAUSE: voice plays while listener is paused.
        mixer.sources.get_mut(&1).unwrap().params.flags = source_flags::IGNORE_LISTENER_PAUSE;
        mixer.render_interleaved(&mut out, 2, &dsp);
        assert!((out[0] - 0.4).abs() < 1e-3);
    }

    #[test]
    fn decodes_minimal_pcm16_wav_via_symphonia() {
        // Minimal 1-channel, 44100 Hz, 16-bit PCM WAV with 4 frames.
        let mut wav = Vec::new();
        let samples: [i16; 4] = [0, 16384, -16384, 32767];
        let data_len = (samples.len() * 2) as u32;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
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
        let clip_handle = 990_001;
        let src_handle = 990_002;
        unsafe {
            unbound_android_audio_create_clip(clip_handle, 100, 1, 48_000, 0);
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
            unbound_android_audio_update_source(src_handle, &pkt);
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

            // Playing + seeking + re-triggering Play must reset main_pos to 0 and clear scheduled_end.
            unbound_android_audio_source_command(src_handle, &play);
            unbound_android_audio_source_command(src_handle, &seek);
            unbound_android_audio_source_command(src_handle, &sched_end);
            unbound_android_audio_source_command(src_handle, &play);
            let mut st = AudioSourceState::default();
            unbound_android_audio_source_state(src_handle, &mut st);
            assert_eq!(st.main, voice_state::PLAYING);
            assert_eq!(st.position, 0.0);

            // Seeking while playing, pausing, then calling Play must resume at 42.0.
            unbound_android_audio_source_command(src_handle, &seek);
            unbound_android_audio_source_command(src_handle, &pause);
            unbound_android_audio_source_command(src_handle, &play);
            unbound_android_audio_source_state(src_handle, &mut st);
            assert_eq!(st.main, voice_state::PLAYING);
            assert_eq!(st.position, 42.0);

            unbound_android_audio_release_source(src_handle);
            unbound_android_audio_release_clip(clip_handle);
        }
    }
}
