//! Audio: the mixer the managed engine's AudioSources, AudioListener and AudioMixers drive, and
//! the output it renders to (see docs/AUDIO.md).
//!
//! The [`Mixer`] owns every voice; the managed side sends parameters and commands through the
//! native API and reads states back. Its dsp clock counts the frames rendered: with an output
//! device (`unbound run` in a window, see [`set_device_opener`]) the device's thread renders
//! continuously; without one (headless runs, no device, audio disabled) a virtual device renders
//! the frame's time in whole DSP buffers each frame, so playback, `time`, `isPlaying` and
//! scheduling behave the same, deterministically, without opening a device.
pub mod capture;
pub(crate) mod channels;
pub mod chorus;
pub mod compressor;
pub mod duck;
pub mod effects;
pub mod fft;
pub mod flange;
pub mod microphone;
pub mod mixer;
pub(crate) mod modulated_delay;
pub mod normalize;
pub mod pitch;
pub mod plugin;
pub mod protocol;
pub(crate) mod queue;
pub(crate) mod ramp;
pub mod reverb;
pub mod spatial;
pub(crate) mod wavetable;

use anyhow::Result;
pub use mixer::{
    Clip, ClipStore, CompressedClipSource, CompressedDecoder, Mixer, MixerConfig, PreparedClipPcm,
    SourceParams, StreamProvider, UnloadedClipData, prepare_clip_pcm, prepare_clip_pcm_compact,
};
use mixer::{
    CompressedStream, DecodeWorker, PreparedSourceResources, PublishedSourceSnapshot, SharedRing,
    StreamState, prepare_filter_set, prepare_zone_reverb,
};
use protocol::{
    AudioFramePacket, AudioSourceCommand, AudioSourceState, AudioStatus, Callback, callback,
    command, filter_kind, frame_flags, source_flags, voice_state,
};
use queue::{
    AudioCommand, FrameUpdate, LockFreeQueue, Pop, RetiredPayload, in_audio_callback,
    invoke_callback,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, RwLock,
        atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
};
use unbound_yaml::Value;

/// 3D vector in Unity's left-handed coordinate system, matching `UnityEngine.Vector3`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vector3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// `ProjectSettings/AudioManager.asset`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAudioSettings {
    /// Global volume: `AudioListener.volume` starts at it.
    pub volume: f32,
    pub rolloff_scale: f32,
    pub doppler_factor: f32,
    /// `AudioSpeakerMode`.
    pub speaker_mode: i32,
    /// 0: the device's rate.
    pub sample_rate: u32,
    pub dsp_buffer_size: u32,
    pub virtual_voices: u32,
    pub real_voices: u32,
    pub disable_audio: bool,
    pub spatializer_plugin: String,
    pub ambisonic_decoder_plugin: String,
}

impl Default for ProjectAudioSettings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            rolloff_scale: 1.0,
            doppler_factor: 1.0,
            speaker_mode: 2,
            sample_rate: 0,
            dsp_buffer_size: 1024,
            virtual_voices: 512,
            real_voices: 32,
            disable_audio: false,
            spatializer_plugin: String::new(),
            ambisonic_decoder_plugin: String::new(),
        }
    }
}

impl ProjectAudioSettings {
    pub fn read(project_root: &Path) -> Self {
        let path = project_root.join("ProjectSettings/AudioManager.asset");
        let body = unbound_yaml::reads::read_documents(&path)
            .ok()
            .and_then(|docs| docs.into_iter().next())
            .map(|d| d.body);
        match body {
            Some(body) => Self::from_value(&body),
            None => Self::default(),
        }
    }

    pub fn from_value(v: &Value) -> Self {
        let d = Self::default();
        let f = |k: &str, default: f32| {
            v.get(k)
                .and_then(Value::as_f64)
                .map_or(default, |x| x as f32)
        };
        let i = |k: &str| v.get(k).and_then(Value::as_i64);
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        // `m_RequestedDSPBufferSize` (2020+) is what the project asks for; 0 is the default.
        let buffer = i("m_RequestedDSPBufferSize")
            .or_else(|| i("m_DSPBufferSize"))
            .unwrap_or(0);
        Self {
            volume: f("m_Volume", d.volume),
            rolloff_scale: f("Rolloff Scale", d.rolloff_scale),
            doppler_factor: f("Doppler Factor", d.doppler_factor),
            speaker_mode: i("Default Speaker Mode").map_or(d.speaker_mode, |m| m as i32),
            sample_rate: i("m_SampleRate").unwrap_or(0).max(0) as u32,
            dsp_buffer_size: if buffer > 0 {
                buffer as u32
            } else {
                d.dsp_buffer_size
            },
            virtual_voices: i("m_VirtualVoiceCount").map_or(d.virtual_voices, |n| n.max(1) as u32),
            real_voices: i("m_RealVoiceCount").map_or(d.real_voices, |n| n.max(1) as u32),
            disable_audio: i("m_DisableAudio").unwrap_or(0) != 0,
            spatializer_plugin: s("m_SpatializerPlugin"),
            ambisonic_decoder_plugin: s("m_AmbisonicDecoderPlugin"),
        }
    }
}

/// Unity's `AudioConfiguration`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioConfiguration {
    pub speaker_mode: i32,
    pub dsp_buffer_size: u32,
    pub sample_rate: u32,
    pub num_real_voices: u32,
    pub num_virtual_voices: u32,
}

/// An open output device; dropping it closes it.
pub trait AudioDevice: Send {
    fn sample_rate(&self) -> u32;
    /// The interleaved channels the device plays.
    fn channels(&self) -> usize;
    fn name(&self) -> String;
    /// Pauses hardware output (mobile suspend / audio interruption).
    fn pause(&mut self) {}
    /// Resumes hardware output; returns `false` if the stream was disconnected and must be reopened.
    fn resume(&mut self) -> bool {
        true
    }
    /// True if the platform reported that the stream disconnected and must be reopened.
    fn is_disconnected(&self) -> bool {
        false
    }
}

/// Renders interleaved frames for `channels` output channels; called on the device's thread.
pub type RenderFn = Box<dyn FnMut(&mut [f32], usize) + Send>;

/// Opens the platform's output device (`unbound-app` provides one).
pub trait DeviceOpener: Send + Sync {
    /// `sample_rate`: the rate to ask for (None: the device's own); `buffer_size`: frames per
    /// callback to ask for.
    fn open(
        &self,
        sample_rate: Option<u32>,
        buffer_size: u32,
        render: RenderFn,
    ) -> Result<Box<dyn AudioDevice>>;
}

static OPENER: RwLock<Option<Arc<dyn DeviceOpener>>> = RwLock::new(None);

/// Installs the output device opener; without one the virtual device is used. Call before the
/// game starts.
pub fn set_device_opener(opener: Arc<dyn DeviceOpener>) {
    *OPENER.write().unwrap() = Some(opener);
}

/// The dsp clock, readable without the mixer's lock (`AudioSettings.dspTime` is called from
/// `OnAudioFilterRead`, while the mixer is busy).
#[derive(Default)]
struct Clock {
    frames: AtomicU64,
    rate: AtomicU32,
}

impl Clock {
    fn store(&self, mixer: &Mixer) {
        self.rate.store(mixer.config.sample_rate, Ordering::Release);
        self.frames.store(mixer.frames(), Ordering::Release);
    }

    fn frames(&self) -> u64 {
        self.frames.load(Ordering::Acquire)
    }

    fn seconds(&self) -> f64 {
        let rate = self.rate.load(Ordering::Acquire).max(1);
        self.frames.load(Ordering::Acquire) as f64 / rate as f64
    }
}

/// Lock-free configuration & status counters mirrored from [`Mixer`] so queries and `AudioFrame`
/// never contend on the render lock.
struct ConfigSnapshot {
    sample_rate: AtomicU32,
    buffer_size: AtomicU32,
    speaker_mode: AtomicI32,
    real_voices: AtomicU32,
    playing_sources: AtomicUsize,
    /// Fallback for re-entrant commands and direct, unpublished mixer sources.
    requested_source_capacity: AtomicUsize,
    /// Single handoff slot. Source is Send but not Sync. Only take this lock for
    /// growth, never while allocating or moving the actual sources.
    prepared_sources: Mutex<Option<mixer::SourceStorage>>,
    has_multichannel_clips: AtomicBool,
    has_active_ambisonic: AtomicBool,
    config_epoch: AtomicU64,
}

impl Default for ConfigSnapshot {
    fn default() -> Self {
        let cfg = MixerConfig::default();
        Self {
            sample_rate: AtomicU32::new(cfg.sample_rate),
            buffer_size: AtomicU32::new(cfg.buffer_size),
            speaker_mode: AtomicI32::new(cfg.speaker_mode),
            real_voices: AtomicU32::new(cfg.real_voices as u32),
            playing_sources: AtomicUsize::new(0),
            requested_source_capacity: AtomicUsize::new(0),
            prepared_sources: Mutex::new(None),
            has_multichannel_clips: AtomicBool::new(false),
            has_active_ambisonic: AtomicBool::new(false),
            config_epoch: AtomicU64::new(1),
        }
    }
}

impl ConfigSnapshot {
    fn store(&self, mixer: &Mixer) {
        self.sample_rate
            .store(mixer.config.sample_rate, Ordering::Release);
        self.buffer_size
            .store(mixer.config.buffer_size, Ordering::Release);
        self.speaker_mode
            .store(mixer.config.speaker_mode, Ordering::Release);
        self.real_voices
            .store(mixer.config.real_voices as u32, Ordering::Release);
        self.playing_sources
            .store(mixer.playing_sources(), Ordering::Release);
        self.has_active_ambisonic.store(
            mixer.plugins.active_ambisonic().is_some(),
            Ordering::Release,
        );
        self.config_epoch.fetch_add(1, Ordering::AcqRel);
    }

    fn mixer_config(&self) -> (MixerConfig, u64) {
        let epoch = self.config_epoch.load(Ordering::Acquire);
        let cfg = MixerConfig {
            sample_rate: self.sample_rate.load(Ordering::Acquire).max(1),
            buffer_size: self.buffer_size.load(Ordering::Acquire).max(1),
            speaker_mode: self.speaker_mode.load(Ordering::Acquire),
            real_voices: self.real_voices.load(Ordering::Acquire).max(1) as usize,
            ..MixerConfig::default()
        };
        (cfg, epoch)
    }
}

const _: () = assert!(std::mem::size_of::<Option<Callback>>() == std::mem::size_of::<usize>());
const _: () = assert!(std::mem::align_of::<Option<Callback>>() == std::mem::align_of::<usize>());

/// Lock-free storage for the installed managed audio callback pointer.
#[derive(Default)]
struct AtomicCallback(AtomicUsize);

impl AtomicCallback {
    fn store(&self, cb: Option<Callback>) {
        self.0
            .store(cb.map_or(0, |f| f as usize), Ordering::Release);
    }

    fn load(&self) -> Option<Callback> {
        let raw = self.0.load(Ordering::Acquire);
        if raw == 0 {
            None
        } else {
            // SAFETY: `raw` was produced by `Callback as usize` in `store`.
            Some(unsafe { std::mem::transmute::<usize, Callback>(raw) })
        }
    }
}

#[derive(Default)]
struct PublishedSource {
    state: AudioSourceState,
    /// Queued commands for this source not yet drained into `Mixer`.
    in_flight: u32,
    clip: u64,
    /// Clip currently playing on the main voice (0 when idle or clipless generator).
    active_main_clip: u64,
    /// True if any active one-shot voice on this source plays a clip with >2 channels.
    active_multichannel_one_shot: bool,
    /// True if a render-time multichannel rejection is pending reporting.
    input_rejected: bool,
    flags: u32,
    pitch: f32,
    spatial_blend: f32,
    spatial_blend_scalar: Option<f32>,
    spatial_blend_curve_has_3d: bool,
    released: bool,
    /// Filter `(id, kind, echo_delay)` last sent for this source so the calling thread only
    /// pre-allocates newly added filters or resized Echo histories.
    known_filters: Vec<(u64, i32, f32)>,
    filters_epoch: u64,
    buffers_epoch: u64,
    has_filter_buffers: bool,
    has_spatializer_buffers: bool,
    has_ambisonic_buffers: bool,
    spatializer_def_id: usize,
    ambisonic_def_id: usize,
    one_shots_capacity: usize,
}

impl PublishedSource {
    fn is_two_d(&self) -> bool {
        self.spatial_blend <= 0.0
            && self.spatial_blend_scalar.is_none_or(|v| v <= 0.0)
            && !self.spatial_blend_curve_has_3d
    }

    fn as_admission_params(&self) -> SourceParams {
        SourceParams {
            clip: self.clip,
            flags: self.flags,
            pitch: self.pitch,
            spatial_blend: if self.is_two_d() { 0.0 } else { 1.0 },
            ..Default::default()
        }
    }
}

/// Leaf-locked snapshot of registered audio plugin metadata so queries (e.g. `AudioMixer.Build`
/// reading `mixer_effect_params`) and calling-thread plugin instantiation never acquire
/// `Engine::mixer` and cannot deadlock inside audio callbacks.
#[derive(Default)]
struct PluginMetadataCache {
    spatializer_names: Vec<String>,
    spatializer_name: String,
    mixer_effect_names: Vec<String>,
    mixer_effect_params: HashMap<String, Vec<plugin::ParamDef>>,
    sidechain_targets: HashSet<String>,
    active_spatializer: Option<Arc<plugin::EffectDef>>,
    active_ambisonic: Option<Arc<plugin::EffectDef>>,
}

impl PluginMetadataCache {
    fn from_registry(plugins: &plugin::PluginRegistry) -> Self {
        let mixer_effect_names = plugins.mixer_effect_names();
        let mut mixer_effect_params = HashMap::with_capacity(mixer_effect_names.len());
        let mut sidechain_targets = HashSet::new();
        for name in &mixer_effect_names {
            if let Some(defs) = plugins.effect_param_defs(name) {
                mixer_effect_params.insert(name.clone(), defs.to_vec());
            }
            if plugins.effect_can_be_sidechain_target(name) {
                sidechain_targets.insert(name.clone());
            }
        }
        Self {
            spatializer_names: plugins.spatializer_names(),
            spatializer_name: plugins.spatializer_name(),
            mixer_effect_names,
            mixer_effect_params,
            sidechain_targets,
            active_spatializer: plugins.active_spatializer(),
            active_ambisonic: plugins.active_ambisonic(),
        }
    }
}

/// Leaf-locked control/query snapshot shared between main thread, callbacks, and the audio thread.
///
/// Lock order invariant: NEVER held while acquiring `Engine::mixer` or `ClipStore` or while
/// invoking any managed callback.
struct PublishedState {
    sources: HashMap<u64, PublishedSource>,
    source_capacity: usize,
    /// A removed bucket may remain a tombstone until the table is rebuilt.
    source_removals: usize,
    source_rings: HashMap<u64, SharedRing>,
    completed_stream_tokens: Vec<(u64, i32)>,
    known_listener_filters: Vec<(u64, i32, f32)>,
    listener_filters_epoch: u64,
    known_zone: Option<(u64, bool, u64)>,
}

impl PublishedState {
    fn new(source_capacity: usize) -> Self {
        Self {
            // Leave room for a quantum of re-entrant source registrations while
            // the next control update prepares the mixer's larger table.
            sources: HashMap::with_capacity(source_capacity + RT_DRAIN_IN_FLIGHT_CAP),
            source_capacity,
            source_removals: 0,
            source_rings: HashMap::with_capacity(16),
            completed_stream_tokens: Vec::with_capacity(64),
            known_listener_filters: Vec::new(),
            listener_filters_epoch: 0,
            known_zone: None,
        }
    }
}

impl Engine {
    /// Reserve before queuing a possible insertion. The publication guard orders
    /// producers, but callbacks also read it, so build and free tables outside it.
    fn source_writer(
        &self,
        handle: Option<u64>,
    ) -> std::sync::RwLockWriteGuard<'_, PublishedState> {
        let config = &self.config_snapshot;
        loop {
            let state = self.published.write().unwrap_or_else(|e| e.into_inner());
            let n = state.sources.len();
            let requested = config.requested_source_capacity.load(Ordering::Acquire);
            let remaining = state.source_capacity.saturating_sub(state.source_removals);
            if requested == 0
                && (n < remaining
                    || (n == remaining && handle.is_none_or(|h| state.sources.contains_key(&h))))
            {
                return state;
            }
            // Even a release followed by the same handle can need fresh space.
            // Keep headroom for churn rather than rebuilding after every removal.
            let minimum = (n + 1 + n / 2).max(requested).max(state.source_capacity);
            if in_audio_callback() {
                config
                    .requested_source_capacity
                    .fetch_max(minimum, Ordering::Release);
                return state;
            }
            let published_capacity = state.sources.capacity();
            drop(state);

            let storage = mixer::SourceStorage::new(minimum);
            let capacity = storage.capacity();
            let mut entries = (published_capacity < capacity + RT_DRAIN_IN_FLIGHT_CAP)
                .then(|| HashMap::with_capacity(capacity + RT_DRAIN_IN_FLIGHT_CAP));

            // A concurrent producer may already have handed off a larger table.
            // Recheck the bound before the swap, then retry with a fresh guard.
            let mut state = self.published.write().unwrap_or_else(|e| e.into_inner());
            if state.source_capacity > capacity || state.sources.len() > capacity {
                continue;
            }
            if let Some(ref mut entries) = entries {
                entries.extend(state.sources.drain());
                std::mem::swap(entries, &mut state.sources);
            }
            let mut slot = config
                .prepared_sources
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let old = slot.replace(storage);
            state.source_capacity = capacity;
            state.source_removals = 0;
            if config.requested_source_capacity.load(Ordering::Acquire) <= capacity {
                config.requested_source_capacity.store(0, Ordering::Release);
            }
            drop(slot);
            drop(state);
            drop(old);
        }
    }
}

/// Check the actual mixer before popping a command that might insert. Published
/// handles are a forecast: direct mixer clients, re-entrant commands and deleted
/// hash buckets can all change the available room. On contention or a shortfall
/// keep the command at the head and continue rendering the current voices.
fn source_command_ready(
    cmd: &AudioCommand,
    mixer: &mut Mixer,
    config: &ConfigSnapshot,
    retire: &LockFreeQueue<RetiredPayload>,
) -> bool {
    let handle = match cmd {
        AudioCommand::UpdateSource { handle, .. }
        | AudioCommand::SourceCommand { handle, .. }
        | AudioCommand::SourceSetSpatialize { handle, .. } => *handle,
        _ => return true,
    };
    let Some(required) = mixer.required_source_growth(handle) else {
        return true;
    };
    let mut slot = match config.prepared_sources.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return false,
    };
    let Some(storage) = slot.take_if(|storage| storage.capacity() >= required) else {
        config
            .requested_source_capacity
            .fetch_max(required, Ordering::Release);
        return false;
    };
    drop(slot);
    retire.push(RetiredPayload::SourceStorage(
        mixer.install_source_storage(storage),
    ));
    true
}

/// Preallocated per-quantum scratch capacities for RT command draining. The RT audio callback
/// stops draining before any scratch buffer or the deferred retirement pool can grow, carrying
/// overflow to the next audio block in strict FIFO order.
const RT_DRAIN_IN_FLIGHT_CAP: usize = 256;
const RT_DRAIN_RELEASED_CAP: usize = 64;
const RT_DRAIN_DIRTY_CAP: usize = 256;
const RT_DRAIN_SNAPSHOT_CAP: usize = 256;
const RT_DRAIN_PENDING_IN_FLIGHT_CAP: usize = 512;
const RT_DRAIN_PENDING_RELEASED_CAP: usize = 128;
/// Preallocated `retire_queue` nodes kept in reserve on the RT audio thread so even a single
/// worst-case `UpdateSource` (up to `MAX_SOURCE_FILTERS = 64` resized Echo histories across 4
/// surround lanes + 13 prepared buffers + filter chain/lanes/prepared/plugin/ring/old_params) plus
/// post-drain `publish_after_mixer_update` / `mixer.render` retirements never falls back to heap
/// allocation (`Box::new`).
const RT_RETIRE_MIN_HEADROOM: usize = 320;

/// Reusable scratch buffers owned by a drainer so RT command drains and publishes allocate nothing
/// and never nest `ClipStore` inside `PublishedState`.
struct DrainScratch {
    in_flight: Vec<u64>,
    released: Vec<u64>,
    dirty_handles: Vec<u64>,
    state_snapshot: Vec<PublishedSourceSnapshot>,
    /// Carried over across RT quanta if `published.try_write()` was briefly contended.
    pending_in_flight: Vec<u64>,
    pending_released: Vec<u64>,
    publish_retry: bool,
}

impl DrainScratch {
    fn new() -> Self {
        Self {
            in_flight: Vec::with_capacity(RT_DRAIN_IN_FLIGHT_CAP),
            released: Vec::with_capacity(RT_DRAIN_RELEASED_CAP),
            dirty_handles: Vec::with_capacity(RT_DRAIN_DIRTY_CAP),
            state_snapshot: Vec::with_capacity(RT_DRAIN_SNAPSHOT_CAP),
            pending_in_flight: Vec::with_capacity(RT_DRAIN_PENDING_IN_FLIGHT_CAP),
            pending_released: Vec::with_capacity(RT_DRAIN_PENDING_RELEASED_CAP),
            publish_retry: false,
        }
    }

    /// True iff all RT scratch buffers and the optional deferred retirement queue have enough
    /// preallocated headroom to pop and execute at least one more command without heap allocation.
    #[inline]
    fn has_rt_headroom(&self, retire: Option<&LockFreeQueue<RetiredPayload>>) -> bool {
        let in_flight_ok = self.in_flight.len() < self.in_flight.capacity()
            && self.pending_in_flight.len() + self.in_flight.len()
                < self.pending_in_flight.capacity();
        let released_ok = self.released.len() < self.released.capacity()
            && self.pending_released.len() + self.released.len() < self.pending_released.capacity();
        let dirty_ok = self.dirty_handles.len() < self.dirty_handles.capacity()
            && self.dirty_handles.len() < self.state_snapshot.capacity();
        let retire_ok = retire.is_none_or(|r| {
            let reserved =
                self.pending_released.len() + self.released.len() + RT_RETIRE_MIN_HEADROOM;
            r.available_pool_nodes() > reserved
        });
        in_flight_ok && released_ok && dirty_ok && retire_ok
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PublishScope {
    /// Snapshot only sources whose state may have changed since the last publish.
    Changed,
    /// Snapshot only the handles recorded in `DrainScratch::dirty_handles`.
    DirtyHandles,
}

fn apply_frame_update(
    mixer: &mut Mixer,
    frame: FrameUpdate,
    retire: Option<&LockFreeQueue<RetiredPayload>>,
) {
    mixer.listener = frame.listener;
    mixer.listener_matrix = frame.listener_matrix;
    mixer.listener_volume = frame.listener_volume.max(0.0);
    mixer.has_listener = frame.flags & frame_flags::HAS_LISTENER != 0;
    mixer.listener_paused = frame.flags & frame_flags::PAUSED != 0;
    mixer.listener_filter = frame.flags & frame_flags::LISTENER_FILTER != 0;
    mixer.listener_plan = frame.listener_plan;
    mixer.surround_effects = frame.flags & frame_flags::SURROUND_EFFECTS != 0;
    mixer.listener_chain_measured = frame.flags & frame_flags::LISTENER_CHAIN != 0;
    let displaced = mixer.update_listener_filters_prepared(
        frame.listener_filters,
        frame.flags & frame_flags::EFFECT_TRANSITIONS != 0,
        frame.flags & frame_flags::SURROUND_EFFECTS != 0,
        frame.prepared_listener_filters,
        retire,
    );
    if let (Some(retire), Some(filters)) = (retire, displaced) {
        retire.push(RetiredPayload::Filters(filters));
    }
    mixer.update_zone_prepared(
        &frame.zone,
        frame.flags & frame_flags::ZONE_STARTUP != 0,
        frame.prepared_zone,
        retire,
    );
    mixer.update_suspension();
}

/// Drains queued commands into `mixer` while holding `Engine::mixer`.
///
/// When `blocking_on_inconsistent` is `false` (real-time audio thread), an in-progress producer
/// swap stops draining after a short spin so the audio thread never stalls waiting on a preempted
/// producer; remaining items are picked up on the next render quantum, and displaced heap payloads
/// are sent to `retire` to be freed on the main thread.
#[allow(clippy::too_many_arguments)]
fn drain_commands_locked(
    mixer: &mut Mixer,
    queue: &LockFreeQueue<AudioCommand>,
    retire: Option<&LockFreeQueue<RetiredPayload>>,
    published: &RwLock<PublishedState>,
    has_completed_stream_tokens: &AtomicBool,
    config_snapshot: &ConfigSnapshot,
    clock: &Clock,
    scratch: &mut DrainScratch,
    blocking_on_inconsistent: bool,
) -> bool {
    if !queue.has_pending() {
        return false;
    }
    scratch.in_flight.clear();
    scratch.released.clear();
    scratch.dirty_handles.clear();
    let dirty_stamp = mixer.next_dirty_stamp();
    let mut drained_any = false;
    let mut saw_frame = false;
    let mut inconsistent_spins = 0u32;
    loop {
        // On the RT audio thread, stop draining before any scratch buffer or the deferred
        // retirement node pool can grow; remaining commands stay in `queue` in strict FIFO order
        // (preserving Frame boundaries and every Play/Stop/Seek/Release command) for the next block.
        if !blocking_on_inconsistent && !scratch.has_rt_headroom(retire) {
            break;
        }
        // SAFETY: Caller holds `Engine::mixer`, guaranteeing single-consumer access to `queue`.
        let next = unsafe {
            queue.try_pop_if(|cmd| {
                retire
                    .is_none_or(|retire| source_command_ready(cmd, mixer, config_snapshot, retire))
            })
        };
        match next {
            Pop::Data(cmd) => {
                drained_any = true;
                inconsistent_spins = 0;
                match cmd {
                    AudioCommand::UpdateSource {
                        handle,
                        params,
                        output_ring,
                        prepared,
                    } => {
                        if let Some(ring) = output_ring
                            && let Some(unused) =
                                mixer.attach_source_output_ring(handle, ring, true)
                            && let Some(retire) = retire
                        {
                            retire.push(RetiredPayload::Ring(unused));
                        }
                        let (_, displaced) =
                            mixer.update_source_prepared(handle, params, prepared, retire);
                        if let (Some(retire), Some(old_params)) = (retire, displaced) {
                            retire.push(RetiredPayload::Params(old_params));
                        }
                        scratch.in_flight.push(handle);
                        if mixer.mark_dirty_if_unseen(handle, dirty_stamp) {
                            scratch.dirty_handles.push(handle);
                        }
                    }
                    AudioCommand::SourceCommand {
                        handle,
                        command,
                        clip_meta,
                        prepared_stream,
                        prepared_spatializer,
                        prepared_ambisonic,
                        prepared_buffers,
                    } => {
                        let _ = mixer.command_prepared(
                            handle,
                            &command,
                            clip_meta,
                            prepared_stream,
                            prepared_spatializer,
                            prepared_ambisonic,
                            prepared_buffers,
                            retire,
                        );
                        scratch.in_flight.push(handle);
                        if mixer.mark_dirty_if_unseen(handle, dirty_stamp) {
                            scratch.dirty_handles.push(handle);
                        }
                    }
                    AudioCommand::ReleaseSource { handle } => {
                        let removed = mixer.release_source_returning(handle);
                        if let (Some(retire), Some(source)) = (retire, removed) {
                            retire.push(RetiredPayload::Source(source));
                        }
                        scratch.in_flight.push(handle);
                        scratch.released.push(handle);
                    }
                    AudioCommand::SourceSetSpatialize {
                        handle,
                        spatialize,
                        prepared_spatializer,
                        prepared_buffers,
                    } => {
                        mixer.source_set_spatialize_prepared(
                            handle,
                            spatialize,
                            prepared_spatializer,
                            prepared_buffers,
                            retire,
                        );
                        if mixer.mark_dirty_if_unseen(handle, dirty_stamp) {
                            scratch.dirty_handles.push(handle);
                        }
                    }
                    AudioCommand::AttachOutputRing { handle, ring } => {
                        if let Some(unused) = mixer.attach_source_output_ring(handle, ring, false)
                            && let Some(retire) = retire
                        {
                            retire.push(RetiredPayload::Ring(unused));
                        }
                    }
                    AudioCommand::UpdateGroup {
                        handle,
                        gain,
                        pitch,
                    } => {
                        mixer.update_group(handle, gain, pitch);
                    }
                    AudioCommand::Frame(frame) => {
                        apply_frame_update(mixer, frame, retire);
                        saw_frame = true;
                    }
                    AudioCommand::SetCallback(cb) => {
                        mixer.set_callback(cb);
                    }
                }
            }
            Pop::Empty => break,
            Pop::Inconsistent => {
                inconsistent_spins += 1;
                if !blocking_on_inconsistent && inconsistent_spins >= 64 {
                    break;
                }
                if inconsistent_spins <= 64 {
                    std::hint::spin_loop();
                } else {
                    std::thread::yield_now();
                }
            }
        }
    }
    if drained_any {
        let scope = if saw_frame {
            PublishScope::Changed
        } else {
            PublishScope::DirtyHandles
        };
        publish_after_mixer_update(
            mixer,
            published,
            has_completed_stream_tokens,
            config_snapshot,
            clock,
            scratch,
            scope,
            true,
            retire,
            blocking_on_inconsistent,
            !blocking_on_inconsistent,
        );
    }
    drained_any
}

/// Refreshes leaf-locked [`PublishedState`], [`ConfigSnapshot`], and [`Clock`] from `mixer`.
/// Snapshots only changed or dirty source states under `ClipStore::read()` FIRST and drops it
/// before acquiring `PublishedState::write()`, preserving the strict non-nesting leaf-lock DAG.
/// When `allow_insert` is `false` (real-time audio thread and reset worker), does zero heap
/// allocations by only updating pre-registered source entries. When `nonblocking` is `true`,
/// uses `try_write()` so the real-time audio thread never blocks on control-thread updates.
#[allow(clippy::too_many_arguments)]
fn publish_after_mixer_update(
    mixer: &mut Mixer,
    published: &RwLock<PublishedState>,
    has_completed_stream_tokens: &AtomicBool,
    config_snapshot: &ConfigSnapshot,
    clock: &Clock,
    scratch: &mut DrainScratch,
    scope: PublishScope,
    apply_drained: bool,
    retire: Option<&LockFreeQueue<RetiredPayload>>,
    allow_insert: bool,
    nonblocking: bool,
) {
    clock.store(mixer);
    config_snapshot
        .playing_sources
        .store(mixer.playing_sources(), Ordering::Release);
    if apply_drained {
        scratch
            .pending_in_flight
            .extend_from_slice(&scratch.in_flight);
        scratch
            .pending_released
            .extend_from_slice(&scratch.released);
    }
    let effective_scope = if scratch.publish_retry {
        PublishScope::Changed
    } else {
        scope
    };
    let snapshot_ok = match effective_scope {
        PublishScope::DirtyHandles => mixer.snapshot_source_states_for_handles(
            &scratch.dirty_handles,
            apply_drained,
            &mut scratch.state_snapshot,
        ),
        PublishScope::Changed => {
            if apply_drained {
                for &handle in &scratch.dirty_handles {
                    if let Some(source) = mixer.source_mut(handle) {
                        source.force_republish();
                    }
                }
            }
            mixer.snapshot_source_states_changed(&mut scratch.state_snapshot)
        }
    };
    if !snapshot_ok {
        scratch.publish_retry = true;
    }
    let has_tokens = mixer.has_completed_stream_tokens();
    let has_pending_bookkeeping =
        !scratch.pending_in_flight.is_empty() || !scratch.pending_released.is_empty();
    if !has_pending_bookkeeping && scratch.state_snapshot.is_empty() && !has_tokens {
        return;
    }
    let mut pub_state = if nonblocking {
        match published.try_write() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                // Keep pending bookkeeping and force a fresh Changed snapshot on the next quantum.
                for snap in &scratch.state_snapshot {
                    if let Some(source) = mixer.source_mut(snap.handle) {
                        source.force_republish();
                    }
                }
                scratch.publish_retry = true;
                return;
            }
        }
    } else {
        published.write().unwrap_or_else(|e| e.into_inner())
    };
    if has_pending_bookkeeping {
        for &handle in &scratch.pending_in_flight {
            if let Some(entry) = pub_state.sources.get_mut(&handle) {
                entry.in_flight = entry.in_flight.saturating_sub(1);
            }
        }
        scratch.pending_in_flight.clear();
        for &handle in &scratch.pending_released {
            let remove = pub_state
                .sources
                .get(&handle)
                .is_some_and(|e| e.in_flight == 0 && e.released);
            if remove {
                pub_state.sources.remove(&handle);
                if let Some(ring) = pub_state.source_rings.remove(&handle)
                    && let Some(retire) = retire
                {
                    retire.push(RetiredPayload::Ring(ring));
                }
            }
        }
        scratch.pending_released.clear();
    }
    if snapshot_ok {
        scratch.publish_retry = false;
    }
    if has_tokens {
        mixer.drain_completed_stream_tokens_bounded(
            &mut pub_state.completed_stream_tokens,
            nonblocking,
        );
        if !pub_state.completed_stream_tokens.is_empty() {
            has_completed_stream_tokens.store(true, Ordering::Release);
        }
    }
    for snap in &scratch.state_snapshot {
        if let Some(entry) = pub_state.sources.get_mut(&snap.handle) {
            if entry.in_flight == 0 && !entry.released {
                entry.state = snap.state;
                entry.active_main_clip = snap.active_main_clip;
                entry.active_multichannel_one_shot = snap.active_multichannel_one_shot;
                entry.input_rejected = snap.input_rejected;
            }
        } else if allow_insert {
            pub_state.sources.insert(
                snap.handle,
                PublishedSource {
                    state: snap.state,
                    active_main_clip: snap.active_main_clip,
                    active_multichannel_one_shot: snap.active_multichannel_one_shot,
                    input_rejected: snap.input_rejected,
                    ..Default::default()
                },
            );
        }
    }
}

/// Dispatches any buffered `STREAM_VOICE_COMPLETED` tokens on the main thread outside all locks,
/// draining without dropping `completed_stream_tokens`'s pre-allocated capacity.
fn dispatch_completed_stream_tokens(
    published: &RwLock<PublishedState>,
    has_completed_stream_tokens: &AtomicBool,
    callback: &AtomicCallback,
) {
    if !has_completed_stream_tokens.load(Ordering::Acquire) {
        return;
    }
    let tokens: Vec<(u64, i32)> = {
        let mut pub_state = published.write().unwrap_or_else(|e| e.into_inner());
        has_completed_stream_tokens.store(false, Ordering::Release);
        if pub_state.completed_stream_tokens.is_empty() {
            return;
        }
        pub_state.completed_stream_tokens.drain(..).collect()
    };
    if let Some(cb) = callback.load() {
        for (handle, token) in tokens {
            invoke_callback(
                cb,
                callback::STREAM_VOICE_COMPLETED,
                handle,
                std::ptr::null_mut(),
                0,
                0,
                token as i64,
            );
        }
    }
}

static NEXT_RENDER_TOKEN: AtomicU64 = AtomicU64::new(1);

/// A reusable execution thread for the captured output that closes during reset.
/// Buffers are allocated and retired by the caller; the render uses the mixer's scratch storage.
struct ResetWorker {
    token: u64,
    mixer: Arc<Mutex<Mixer>>,
    #[cfg(test)]
    allocations: Arc<AtomicU64>,
    sender: Option<std::sync::mpsc::SyncSender<Vec<f32>>>,
    finished: std::sync::mpsc::Receiver<Vec<f32>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ResetWorker {
    fn new(
        mixer: Arc<Mutex<Mixer>>,
        clock: Arc<Clock>,
        published: Arc<RwLock<PublishedState>>,
        has_completed_stream_tokens: Arc<AtomicBool>,
        config_snapshot: Arc<ConfigSnapshot>,
    ) -> std::io::Result<Self> {
        let (sender, receiver) = std::sync::mpsc::sync_channel::<Vec<f32>>(0);
        let (finished, completion) = std::sync::mpsc::sync_channel(0);
        let token = NEXT_RENDER_TOKEN.fetch_add(1, Ordering::Relaxed);
        let worker_mixer = mixer.clone();
        #[cfg(test)]
        let allocations = Arc::new(AtomicU64::new(0));
        #[cfg(test)]
        let worker_allocations = allocations.clone();
        let thread = std::thread::Builder::new()
            .name("unbound-audio-reset".into())
            .spawn(move || {
                let mut scratch = DrainScratch::new();
                while let Ok(mut buffer) = receiver.recv() {
                    {
                        let mut mixer = worker_mixer.lock().unwrap_or_else(|e| e.into_inner());
                        mixer.capture_buffer_scope(token, true);
                        #[cfg(test)]
                        crate::tests::allocations::start();
                        mixer.render_capture_block(&mut buffer);
                        #[cfg(test)]
                        worker_allocations
                            .store(crate::tests::allocations::finish(), Ordering::Relaxed);
                        mixer.capture_buffer_scope(token, false);
                        publish_after_mixer_update(
                            &mut mixer,
                            &published,
                            &has_completed_stream_tokens,
                            &config_snapshot,
                            &clock,
                            &mut scratch,
                            PublishScope::Changed,
                            false,
                            None,
                            false,
                            false,
                        );
                    }
                    if finished.send(buffer).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            token,
            mixer,
            #[cfg(test)]
            allocations,
            sender: Some(sender),
            finished: completion,
            thread: Some(thread),
        })
    }

    fn render(&self, buffer: Vec<f32>) -> Result<()> {
        self.sender
            .as_ref()
            .unwrap()
            .send(buffer)
            .map_err(|_| anyhow::anyhow!("audio reset worker stopped before processing"))?;
        // Return ownership to the caller so the audio thread does not retire the buffer.
        let _buffer = self
            .finished
            .recv()
            .map_err(|_| anyhow::anyhow!("audio reset worker stopped during processing"))?;
        self.mixer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .release_capture_buffers(self.token);
        Ok(())
    }
}

impl Drop for ResetWorker {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.mixer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .release_capture_buffers(self.token);
    }
}

/// The audio system of the running game.
pub struct Engine {
    mixer: Arc<Mutex<Mixer>>,
    clip_store: Arc<RwLock<ClipStore>>,
    listener_output: SharedRing,
    listener_output_wanted: Arc<AtomicBool>,
    meter_enabled: Arc<AtomicBool>,
    cmd_queue: Arc<LockFreeQueue<AudioCommand>>,
    retire_queue: Arc<LockFreeQueue<RetiredPayload>>,
    retire_drain_lock: Mutex<()>,
    control_scratch: Mutex<DrainScratch>,
    published: Arc<RwLock<PublishedState>>,
    has_completed_stream_tokens: Arc<AtomicBool>,
    plugin_meta: RwLock<PluginMetadataCache>,
    config_snapshot: Arc<ConfigSnapshot>,
    callback: Arc<AtomicCallback>,
    clock: Arc<Clock>,
    device: Mutex<Option<Box<dyn AudioDevice>>>,
    has_device_flag: AtomicBool,
    /// Seconds the virtual device still owes.
    owed: Mutex<f64>,
    pub settings: ProjectAudioSettings,
    configuration: Mutex<AudioConfiguration>,
    warned: AtomicBool,
    capturing: Arc<AtomicBool>,
    capture_pending: Mutex<f64>,
    reset_worker: Mutex<Option<ResetWorker>>,
    decode_worker: Mutex<Option<DecodeWorker>>,
    /// The output channels the virtual device stands for (see [`VIRTUAL_CHANNELS_VARIABLE`]).
    virtual_channels: usize,
    output_rules: unbound_compat::AudioOutputRules,
    microphone: microphone::Recorder,
    meter_cache: Mutex<(f32, f32, Vec<(u64, f32, f32)>)>,
}

/// Overrides the channel count of the virtual device that runs without an output device.
pub const VIRTUAL_CHANNELS_VARIABLE: &str = "UNBOUND_AUDIO_DEVICE_CHANNELS";
/// The virtual device's default: a stereo device, the usual output.
const VIRTUAL_CHANNELS: usize = 2;

/// `AudioSettings.driverCapabilities` of a device with `channels` output channels (Unity
/// 6000.0.71f1, tests/projects/audiopitch `device_*`): 4 channels report Quad, 6 report 5.1,
/// 8 report 7.1, every other count Stereo.
pub fn driver_capabilities(channels: usize) -> i32 {
    use mixer::speaker_mode::*;
    match channels {
        4 => QUAD,
        6 => MODE_5POINT1,
        8 => MODE_7POINT1,
        _ => STEREO,
    }
}

/// The layout the mixer runs for a requested speaker mode on a device of `device_channels`: a
/// request above the driver's capabilities runs at the capabilities, Prologic always runs, and
/// `AudioSettings.GetConfiguration` keeps the request (tests/projects/audiopitch `device_*`).
/// The Manual says only that the device may override a requested mode.
fn active_speaker_mode(requested: i32, device_channels: usize) -> i32 {
    let capabilities = driver_capabilities(device_channels);
    if requested != mixer::speaker_mode::PROLOGIC && capabilities < requested {
        capabilities
    } else {
        requested
    }
}

/// The virtual device's rate when the project leaves it to the device.
const VIRTUAL_SAMPLE_RATE: u32 = 48000;

impl Engine {
    /// Starts the audio system with the project's settings; `open_device`: try the installed
    /// output device (else the virtual one).
    pub fn new(settings: ProjectAudioSettings, open_device: bool) -> Self {
        Self::new_with_output_rules(settings, open_device, Default::default())
    }

    pub fn new_with_output_rules(
        settings: ProjectAudioSettings,
        open_device: bool,
        output_rules: unbound_compat::AudioOutputRules,
    ) -> Self {
        let virtual_channels = std::env::var(VIRTUAL_CHANNELS_VARIABLE)
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|channels| (1..=mixer::MAX_OUTPUT_CHANNELS).contains(channels))
            .unwrap_or(VIRTUAL_CHANNELS);
        Self::with_virtual_channels_and_rules(settings, open_device, virtual_channels, output_rules)
    }

    /// [`Engine::new`] with the virtual device's channel count given.
    #[cfg(test)]
    fn with_virtual_channels(
        settings: ProjectAudioSettings,
        open_device: bool,
        virtual_channels: usize,
    ) -> Self {
        Self::with_virtual_channels_and_rules(
            settings,
            open_device,
            virtual_channels,
            Default::default(),
        )
    }

    fn with_virtual_channels_and_rules(
        settings: ProjectAudioSettings,
        open_device: bool,
        virtual_channels: usize,
        output_rules: unbound_compat::AudioOutputRules,
    ) -> Self {
        let mut mixer = Mixer::new(MixerConfig::default());
        mixer.defer_voice_submission = true;
        mixer.defer_stream_completion_callbacks = true;
        mixer.output_rules = output_rules;
        mixer.plugins = plugin::PluginRegistry::new(
            settings.spatializer_plugin.clone(),
            settings.ambisonic_decoder_plugin.clone(),
        );
        let clip_store = mixer.clip_store();
        let listener_output = mixer.listener_output_ring();
        let listener_output_wanted = mixer.listener_output_wanted_flag();
        let meter_enabled = mixer.meter_enabled_flag();
        let configuration = AudioConfiguration {
            speaker_mode: settings.speaker_mode,
            dsp_buffer_size: settings.dsp_buffer_size,
            sample_rate: settings.sample_rate,
            num_real_voices: settings.real_voices,
            num_virtual_voices: settings.virtual_voices,
        };
        let plugin_meta = RwLock::new(PluginMetadataCache::from_registry(&mixer.plugins));
        let published = Arc::new(RwLock::new(PublishedState::new(mixer.source_capacity())));
        let config_snapshot = Arc::new(ConfigSnapshot::default());
        let control_scratch = Mutex::new(DrainScratch::new());
        // Eagerly initialize platform locks on the control thread so RT/hot paths allocate nothing.
        drop(published.read());
        drop(config_snapshot.prepared_sources.lock());
        drop(control_scratch.lock());
        let retire_queue = Arc::new(LockFreeQueue::with_prealloc(1024));
        let mut mixer = mixer;
        mixer.retire_queue = Some(retire_queue.clone());
        let engine = Self {
            mixer: Arc::new(Mutex::new(mixer)),
            clip_store,
            listener_output,
            listener_output_wanted,
            meter_enabled,
            cmd_queue: Arc::new(LockFreeQueue::new()),
            retire_queue,
            retire_drain_lock: Mutex::new(()),
            control_scratch,
            published,
            has_completed_stream_tokens: Arc::new(AtomicBool::new(false)),
            plugin_meta,
            config_snapshot,
            callback: Arc::new(AtomicCallback::default()),
            clock: Arc::new(Clock::default()),
            device: Mutex::new(None),
            has_device_flag: AtomicBool::new(false),
            owed: Mutex::new(0.0),
            settings,
            configuration: Mutex::new(configuration),
            warned: AtomicBool::new(false),
            capturing: Arc::new(AtomicBool::new(false)),
            capture_pending: Mutex::new(0.0),
            reset_worker: Mutex::new(None),
            decode_worker: Mutex::new(None),
            virtual_channels,
            output_rules,
            microphone: microphone::Recorder::new(),
            meter_cache: Mutex::new((0.0, 0.0, Vec::new())),
        };
        engine
            .start(configuration, open_device)
            .expect("initial audio configuration has no mixer effects");
        engine
    }

    /// Enables or disables zero-alloc per-group and master VU/peak metering on the audio thread.
    pub fn set_meter_enabled(&self, enabled: bool) {
        self.meter_enabled.store(enabled, Ordering::Release);
    }

    /// Reads the latest master and per-group linear peak amplitudes `(master_l, master_r, groups)`.
    /// Uses `try_lock()` so polling from the Editor GUI never blocks the real-time audio callback.
    pub fn read_meter_peaks(&self) -> (f32, f32, Vec<(u64, f32, f32)>) {
        if !self.meter_enabled.load(Ordering::Acquire) {
            return (0.0, 0.0, Vec::new());
        }
        if let Ok(guard) = self.mixer.try_lock() {
            if let Ok(mut cache) = self.meter_cache.lock() {
                let (l, r) = guard.read_meter_peaks_into(&mut cache.2);
                cache.0 = l;
                cache.1 = r;
                return cache.clone();
            }
            guard.read_meter_peaks()
        } else {
            self.meter_cache
                .lock()
                .map(|c| c.clone())
                .unwrap_or_else(|_| (0.0, 0.0, Vec::new()))
        }
    }

    pub fn mixer(&self) -> MutexGuard<'_, Mixer> {
        let mut guard = self.mixer.lock().unwrap_or_else(|e| e.into_inner());
        if self.cmd_queue.has_pending() {
            let mut scratch = self
                .control_scratch
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            drain_commands_locked(
                &mut guard,
                &self.cmd_queue,
                None,
                &self.published,
                &self.has_completed_stream_tokens,
                &self.config_snapshot,
                &self.clock,
                &mut scratch,
                true,
            );
        }
        guard
    }

    /// Frees any heap payloads retired off the real-time audio thread; called on the main thread.
    fn reclaim_retired_payloads(&self) {
        if !self.retire_queue.has_pending() {
            return;
        }
        let Ok(_guard) = self.retire_drain_lock.try_lock() else {
            return;
        };
        loop {
            // SAFETY: `retire_drain_lock` guarantees single-consumer access to `retire_queue`.
            match unsafe { self.retire_queue.try_pop() } {
                Pop::Data(payload) => drop(payload),
                Pop::Empty | Pop::Inconsistent => break,
            }
        }
        self.retire_queue.reclaim_overflow();
    }

    /// The mixer configuration for `requested` on a device of `device_channels` (None: the
    /// virtual device).
    fn mixer_config(
        &self,
        requested: AudioConfiguration,
        rate: u32,
        device_channels: Option<usize>,
    ) -> MixerConfig {
        let device_channels = device_channels.unwrap_or(self.virtual_channels);
        MixerConfig {
            sample_rate: rate,
            buffer_size: self.output_rules.buffer_size(requested.dsp_buffer_size),
            speaker_mode: active_speaker_mode(requested.speaker_mode, device_channels),
            real_voices: requested.num_real_voices.max(1) as usize,
            virtual_voices: requested.num_virtual_voices.max(1) as usize,
            rolloff_scale: self.settings.rolloff_scale,
            doppler_factor: self.settings.doppler_factor,
        }
    }

    fn build_render_fn(&self) -> RenderFn {
        let mixer = self.mixer.clone();
        let clip_store = self.clip_store.clone();
        let cmd_queue = self.cmd_queue.clone();
        let retire_queue = self.retire_queue.clone();
        let published = self.published.clone();
        let has_completed_stream_tokens = self.has_completed_stream_tokens.clone();
        let config_snapshot = self.config_snapshot.clone();
        let clock = self.clock.clone();
        let capturing = self.capturing.clone();
        let mut drain_scratch = DrainScratch::new();
        struct RtNonBlockingGuard<'a>(&'a mut Mixer);
        impl Drop for RtNonBlockingGuard<'_> {
            fn drop(&mut self) {
                self.0.rt_nonblocking = false;
            }
        }
        Box::new(move |out, channels| {
            if capturing.load(Ordering::Acquire) {
                out.fill(0.0);
                return;
            }
            // Never block the OS real-time audio callback on main-thread control locks or
            // clip-store writes: output silence for this quantum if contended.
            let mut mixer = match mixer.try_lock() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    out.fill(0.0);
                    return;
                }
            };
            if capturing.load(Ordering::Acquire) {
                out.fill(0.0);
                return;
            }
            match clip_store.try_read() {
                Ok(guard) => drop(guard),
                Err(std::sync::TryLockError::Poisoned(e)) => drop(e.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => {
                    out.fill(0.0);
                    return;
                }
            }
            mixer.rt_nonblocking = true;
            let guard = RtNonBlockingGuard(&mut mixer);
            drain_commands_locked(
                guard.0,
                &cmd_queue,
                Some(&retire_queue),
                &published,
                &has_completed_stream_tokens,
                &config_snapshot,
                &clock,
                &mut drain_scratch,
                false,
            );
            guard.0.render(out, channels);
            publish_after_mixer_update(
                guard.0,
                &published,
                &has_completed_stream_tokens,
                &config_snapshot,
                &clock,
                &mut drain_scratch,
                PublishScope::Changed,
                false,
                Some(&retire_queue),
                false,
                true,
            );
        })
    }

    /// Opens the device (or not) and configures the mixer for it.
    fn start(&self, requested: AudioConfiguration, open_device: bool) -> Result<()> {
        let mut rate = if requested.sample_rate > 0 {
            requested.sample_rate
        } else {
            VIRTUAL_SAMPLE_RATE
        };
        let buffer = self.output_rules.buffer_size(requested.dsp_buffer_size);
        let opener = OPENER.read().unwrap().clone();
        let mut device = None;
        if open_device && !self.settings.disable_audio {
            if let Some(opener) = opener {
                let render = self.build_render_fn();
                let wanted = (requested.sample_rate > 0).then_some(requested.sample_rate);
                match opener.open(wanted, buffer, render) {
                    Ok(opened) => {
                        rate = opened.sample_rate();
                        tracing::info!("audio output: {} at {rate} Hz", opened.name());
                        device = Some(opened);
                    }
                    Err(error) => {
                        if !self.warned.swap(true, Ordering::SeqCst) {
                            tracing::warn!(
                                "no audio output device ({error:#}); audio runs on a virtual clock"
                            );
                        }
                    }
                }
            }
        } else if self.settings.disable_audio && open_device {
            tracing::info!("audio is disabled in the project settings; it runs on a virtual clock");
        }
        {
            let mut mixer = self.mixer();
            let device_channels = device.as_ref().map(|d| d.channels());
            mixer.reconfigure(self.mixer_config(requested, rate, device_channels))?;
            mixer.requested_speaker_mode = requested.speaker_mode;
            mixer.discard_output = device.is_none();
            self.config_snapshot.store(&mixer);
            let mut scratch = self
                .control_scratch
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            publish_after_mixer_update(
                &mut mixer,
                &self.published,
                &self.has_completed_stream_tokens,
                &self.config_snapshot,
                &self.clock,
                &mut scratch,
                PublishScope::Changed,
                false,
                None,
                true,
                false,
            );
        }
        let prev = {
            let mut slot = self.device.lock().unwrap_or_else(|e| e.into_inner());
            self.has_device_flag
                .store(device.is_some(), Ordering::Release);
            std::mem::replace(&mut *slot, device)
        };
        drop(prev);
        Ok(())
    }

    fn attach_inline_compressed_voices(&self, mixer: &mut Mixer) {
        if !mixer.has_inline_compressed_voices() {
            return;
        }
        let mut guard = self.decode_worker.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none()
            && let Ok(worker) = DecodeWorker::spawn()
        {
            *guard = Some(worker);
        }
        if let Some(worker) = guard.as_ref() {
            mixer.attach_decode_worker(worker);
        }
    }

    /// Opens the hardware output device via the registered [`DeviceOpener`] if one is not already
    /// open, preserving active voices unless the hardware sample rate or channel layout changed.
    pub fn open_device_if_needed(&self) -> bool {
        if self.has_device() {
            return true;
        }
        if self.settings.disable_audio {
            return false;
        }
        let opener = OPENER.read().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(opener) = opener else {
            return false;
        };
        let requested = *self.configuration.lock().unwrap_or_else(|e| e.into_inner());
        let buffer = self.output_rules.buffer_size(requested.dsp_buffer_size);
        let wanted = (requested.sample_rate > 0).then_some(requested.sample_rate);
        {
            // Clear discard_output before opening so the first RT callback does not drop output,
            // and move any playing inline compressed decoders to the async decode worker.
            let mut mixer = self.mixer();
            mixer.discard_output = false;
            self.attach_inline_compressed_voices(&mut mixer);
        }
        let render = self.build_render_fn();
        match opener.open(wanted, buffer, render) {
            Ok(opened) => {
                let rate = opened.sample_rate();
                let channels = opened.channels();
                tracing::info!("audio output: {} at {rate} Hz", opened.name());
                {
                    let mut mixer = self.mixer();
                    self.attach_inline_compressed_voices(&mut mixer);
                    let next_cfg = self.mixer_config(requested, rate, Some(channels));
                    if mixer.config.sample_rate != next_cfg.sample_rate
                        || mixer.config.speaker_mode != next_cfg.speaker_mode
                    {
                        if let Err(err) = mixer.reconfigure(next_cfg) {
                            tracing::warn!("audio reconfigure for opened device failed: {err:#}");
                        }
                    }
                    mixer.requested_speaker_mode = requested.speaker_mode;
                    mixer.discard_output = false;
                    self.config_snapshot.store(&mixer);
                    let mut scratch = self
                        .control_scratch
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    publish_after_mixer_update(
                        &mut mixer,
                        &self.published,
                        &self.has_completed_stream_tokens,
                        &self.config_snapshot,
                        &self.clock,
                        &mut scratch,
                        PublishScope::Changed,
                        false,
                        None,
                        true,
                        false,
                    );
                }
                let prev = {
                    let mut slot = self.device.lock().unwrap_or_else(|e| e.into_inner());
                    self.has_device_flag.store(true, Ordering::Release);
                    slot.replace(opened)
                };
                // Drop any prior device outside all locks so callback joins cannot deadlock.
                drop(prev);
                true
            }
            Err(error) => {
                if !self.has_device() {
                    let mut mixer = self.mixer();
                    mixer.discard_output = true;
                }
                if !self.warned.swap(true, Ordering::SeqCst) {
                    tracing::warn!(
                        "no audio output device ({error:#}); audio runs on a virtual clock"
                    );
                }
                false
            }
        }
    }

    /// Pauses the active hardware output device (e.g. mobile app backgrounded / interrupted).
    pub fn pause_device(&self) {
        if let Some(dev) = self
            .device
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            dev.pause();
        }
    }

    /// Resumes the hardware output device, reopening it through [`DeviceOpener`] if the platform
    /// stream was disconnected or failed to resume.
    pub fn resume_device(&self) -> bool {
        let needs_reopen = {
            let mut slot = self.device.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(dev) = slot.as_mut() {
                if !dev.is_disconnected() && dev.resume() {
                    return true;
                }
                let old = slot.take();
                self.has_device_flag.store(false, Ordering::Release);
                drop(slot);
                drop(old);
                true
            } else {
                true
            }
        };
        if needs_reopen {
            self.open_device_if_needed()
        } else {
            true
        }
    }

    /// Stops and closes the active hardware output device, falling back to virtual output.
    pub fn shutdown_device(&self) {
        let old = {
            let mut slot = self.device.lock().unwrap_or_else(|e| e.into_inner());
            self.has_device_flag.store(false, Ordering::Release);
            slot.take()
        };
        drop(old);
        let mut mixer = self.mixer();
        mixer.discard_output = true;
    }

    /// The output channels of the open device, else of the virtual device.
    pub fn device_channels(&self) -> usize {
        self.device
            .lock()
            .unwrap()
            .as_ref()
            .map_or(self.virtual_channels, |d| d.channels())
    }

    pub fn has_device(&self) -> bool {
        self.has_device_flag.load(Ordering::Acquire)
    }

    pub fn active_speaker_mode(&self) -> i32 {
        self.config_snapshot.speaker_mode.load(Ordering::Acquire)
    }

    /// `AudioSettings.GetConfiguration`: the configuration in use (the device's sample rate).
    pub fn configuration(&self) -> AudioConfiguration {
        let mut configuration = *self.configuration.lock().unwrap();
        configuration.sample_rate = self.config_snapshot.sample_rate.load(Ordering::Acquire);
        configuration.dsp_buffer_size = self.config_snapshot.buffer_size.load(Ordering::Acquire);
        configuration
    }

    /// `AudioSettings.Reset`: restarts the output with another configuration; every voice stops.
    pub fn reset(&self, configuration: AudioConfiguration) -> bool {
        self.reset_with_capture_tail(configuration, false)
    }

    pub fn reset_with_capture_tail(
        &self,
        configuration: AudioConfiguration,
        finish_capture_buffer: bool,
    ) -> bool {
        if in_audio_callback() {
            return false;
        }
        let rate = if configuration.sample_rate > 0 {
            configuration.sample_rate
        } else {
            VIRTUAL_SAMPLE_RATE
        };
        let device_channels = self.device.lock().unwrap().as_ref().map(|d| d.channels());
        let config = self.mixer_config(configuration, rate, device_channels);
        if let Err(error) = self.mixer().validate_configuration(&config) {
            tracing::warn!("audio reset rejected: {error:#}");
            return false;
        }
        let tail = if finish_capture_buffer && self.capturing.load(Ordering::Acquire) {
            let samples = {
                let mixer = self.mixer();
                mixer.config.buffer_size.max(1) as usize * mixer.config.output_channels()
            };
            if samples > capture::MAX_SAMPLES {
                tracing::warn!(
                    "audio reset rejected: closing capture buffer exceeds the supported allocation limit"
                );
                return false;
            }
            let mut buffer = Vec::new();
            if buffer.try_reserve_exact(samples).is_err() {
                tracing::warn!("audio reset rejected: cannot allocate closing capture buffer");
                return false;
            }
            buffer.resize(samples, 0.0);
            Some(buffer)
        } else {
            None
        };
        if let Some(buffer) = tail {
            // Finish the old output on an audio thread before configuration notification.
            // Unity 6000.0.71f1, tests/projects/mixersuspend reset delivery controls.
            let mut worker = self.reset_worker.lock().unwrap();
            if worker.is_none() {
                match ResetWorker::new(
                    self.mixer.clone(),
                    self.clock.clone(),
                    self.published.clone(),
                    self.has_completed_stream_tokens.clone(),
                    self.config_snapshot.clone(),
                ) {
                    Ok(created) => *worker = Some(created),
                    Err(error) => {
                        tracing::warn!(
                            "audio reset rejected: cannot start closing output thread: {error}"
                        );
                        return false;
                    }
                }
            }
            let preparation = self
                .mixer()
                .prepare_capture_block(worker.as_ref().unwrap().token);
            if let Err(error) = preparation {
                self.mixer()
                    .release_capture_buffers(worker.as_ref().unwrap().token);
                tracing::warn!("audio reset rejected: cannot prepare closing output: {error:#}");
                return false;
            }
            if let Err(error) = worker.as_ref().unwrap().render(buffer) {
                tracing::warn!("audio reset failed: {error:#}");
                return false;
            }
        }
        let had_device = self.device.lock().unwrap().take().is_some();
        self.has_device_flag.store(false, Ordering::Release);
        let open = had_device || OPENER.read().unwrap().is_some();
        if let Err(error) = self.start(configuration, open) {
            tracing::warn!("audio reset failed: {error:#}");
            return false;
        }
        // Reset stops active microphone recordings (tests/projects/audiomic reset.after.*).
        self.microphone.stop_all();
        *self.configuration.lock().unwrap() = configuration;
        self.capturing.store(false, Ordering::Release);
        true
    }

    // ------------------------------------------------------------------ clips (leaf ClipStore)

    pub fn add_clip(&self, handle: u64, clip: Clip) {
        if clip.channels > 2 {
            self.config_snapshot
                .has_multichannel_clips
                .store(true, Ordering::Release);
        }
        // Drop any displaced clip PCM outside the write lock so RT audio never sees a long write.
        let displaced = self
            .clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .add_clip_replacing(handle, clip);
        drop(displaced);
    }

    pub fn add_clip_pcm(&self, handle: u64, clip: Clip, pcm: PreparedClipPcm) {
        if clip.channels > 2 {
            self.config_snapshot
                .has_multichannel_clips
                .store(true, Ordering::Release);
        }
        let displaced = self
            .clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .add_clip_pcm_replacing(handle, clip, pcm);
        drop(displaced);
    }

    pub fn add_clip_compressed(
        &self,
        handle: u64,
        clip: Clip,
        source: Arc<dyn CompressedClipSource>,
    ) {
        if clip.channels > 2 {
            self.config_snapshot
                .has_multichannel_clips
                .store(true, Ordering::Release);
        }
        let displaced = self
            .clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .add_clip_compressed_replacing(handle, clip, source);
        drop(displaced);
    }

    pub fn add_backed_clip(&self, handle: u64, clip: Clip, backing: String) {
        if clip.channels > 2 {
            self.config_snapshot
                .has_multichannel_clips
                .store(true, Ordering::Release);
        }
        let displaced = self
            .clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .add_backed_clip_replacing(handle, clip, backing);
        drop(displaced);
    }

    pub fn set_clip_provider(&self, handle: u64, provider: StreamProvider) -> bool {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .set_clip_provider(handle, provider)
    }

    pub fn clip_memory(&self) -> (usize, usize) {
        self.clip_store
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clip_memory()
    }

    pub fn clip_backing_if_unloaded(&self, handle: u64) -> Option<String> {
        self.clip_store
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clip_backing_if_unloaded(handle)
    }

    pub fn set_clip_pcm(
        &self,
        handle: u64,
        pcm: PreparedClipPcm,
    ) -> (bool, Option<PreparedClipPcm>) {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .set_clip_pcm(handle, pcm)
    }

    pub fn set_clip_compressed(
        &self,
        handle: u64,
        source: Arc<dyn CompressedClipSource>,
    ) -> (bool, Option<Arc<dyn CompressedClipSource>>) {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .set_clip_compressed(handle, source)
    }

    pub fn is_clip_compressed(&self, handle: u64) -> bool {
        self.clip_store
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_clip_compressed(handle)
    }

    pub fn replace_clip_compressed_with_pcm(
        &self,
        handle: u64,
        pcm: PreparedClipPcm,
    ) -> (bool, Option<UnloadedClipData>) {
        self.clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .replace_clip_compressed_with_pcm(handle, pcm)
    }

    pub fn unload_clip_samples(&self, handle: u64) -> (bool, Option<UnloadedClipData>) {
        if in_audio_callback() {
            return (false, None);
        }
        self.mixer().unload_clip_samples(handle)
    }

    pub fn clip_data(&self, handle: u64, offset: usize, data: &mut [f32], write: bool) -> bool {
        if write {
            self.clip_store
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .clip_data_write(handle, offset, data)
        } else {
            // Release the ClipStore read lock before decoding compressed/streaming clips so
            // slow disk I/O or seeking never queues clip writers ahead of the RT audio callback.
            let compressed = {
                let store = self.clip_store.read().unwrap_or_else(|e| e.into_inner());
                match store.compressed_read_info(handle) {
                    Some(info) => Some(info),
                    None => return store.clip_data_read(handle, offset, data),
                }
            };
            if let Some((source, frames, channels)) = compressed {
                mixer::decode_compressed_clip_data(source.as_ref(), frames, channels, offset, data)
            } else {
                false
            }
        }
    }

    pub fn release_clip(&self, handle: u64) {
        // Stop any microphone recording targeting this clip BEFORE touching clip storage.
        self.microphone.on_clip_released(handle);
        let displaced = self
            .clip_store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .release_clip_returning(handle);
        drop(displaced);
    }

    // ------------------------------------------------------------------ lock-free source & group ops

    pub fn update_source(&self, handle: u64, params: SourceParams) -> i32 {
        if !self.has_device() && !in_audio_callback() {
            let mut mixer = self.mixer();
            let result = mixer.update_source(handle, params);
            let ring = mixer.source_output_ring(handle);
            let snap = mixer.snapshot_single_source(handle);
            self.clock.store(&mixer);
            self.config_snapshot
                .playing_sources
                .store(mixer.playing_sources(), Ordering::Release);
            let has_tokens = mixer.has_completed_stream_tokens();
            {
                let mut pub_state = self.published.write().unwrap_or_else(|e| e.into_inner());
                let entry = pub_state.sources.entry(handle).or_default();
                if let Some(src) = mixer.source(handle) {
                    entry.clip = src.params.clip;
                    entry.flags = src.params.flags;
                    entry.pitch = src.params.pitch;
                    entry.spatial_blend = src.params.spatial_blend;
                    entry.spatial_blend_scalar = src.params.spatial_blend_scalar;
                    entry.spatial_blend_curve_has_3d =
                        src.params.spatial_blend_curve.iter().any(|v| !(*v <= 0.0));
                    entry.released = false;
                }
                if let Some(snap) = snap
                    && entry.in_flight == 0
                    && !entry.released
                {
                    entry.state = snap.state;
                    entry.active_main_clip = snap.active_main_clip;
                    entry.active_multichannel_one_shot = snap.active_multichannel_one_shot;
                    entry.input_rejected = snap.input_rejected;
                }
                if let Some(ring) = ring {
                    pub_state.source_rings.insert(handle, ring);
                }
                if has_tokens {
                    mixer.drain_completed_stream_tokens(&mut pub_state.completed_stream_tokens);
                    if !pub_state.completed_stream_tokens.is_empty() {
                        self.has_completed_stream_tokens
                            .store(true, Ordering::Release);
                    }
                }
            }
            drop(mixer);
            dispatch_completed_stream_tokens(
                &self.published,
                &self.has_completed_stream_tokens,
                &self.callback,
            );
            return result;
        }
        let has_multichannel = self
            .config_snapshot
            .has_multichannel_clips
            .load(Ordering::Acquire);
        // Only reject actively playing multichannel voices or a prior render-time rejection,
        // matching `Mixer::update_source` (idle sources with a multichannel clip return 0).
        let mut rejected = false;
        if has_multichannel && self.output_rules.multichannel_voices {
            let (active_main_clip, active_mc_one_shot, prior_rejected) = {
                let pub_state = self.published.read().unwrap_or_else(|e| e.into_inner());
                pub_state
                    .sources
                    .get(&handle)
                    .map_or((0, false, false), |e| {
                        let main_clip = if e.state.main != voice_state::NONE {
                            e.active_main_clip
                        } else {
                            0
                        };
                        (
                            main_clip,
                            e.state.one_shots > 0 && e.active_multichannel_one_shot,
                            e.input_rejected,
                        )
                    })
            };
            rejected = prior_rejected;
            if !rejected && (active_main_clip != 0 || active_mc_one_shot) {
                let speaker_mode = self.config_snapshot.speaker_mode.load(Ordering::Acquire);
                let has_active_ambi = self
                    .config_snapshot
                    .has_active_ambisonic
                    .load(Ordering::Acquire);
                let store = self.clip_store.read().unwrap_or_else(|e| e.into_inner());
                if active_main_clip != 0
                    && Mixer::input_mode_rejects_clip(
                        &params,
                        true,
                        speaker_mode,
                        has_active_ambi,
                        store.clip(active_main_clip),
                    )
                {
                    rejected = true;
                } else if active_mc_one_shot {
                    // Any 3+ channel non-ambisonic one-shot is rejected whenever the mode is
                    // Unsupported (3D in Prologic).
                    let probe_clip = Clip {
                        channels: 4,
                        ..Default::default()
                    };
                    if Mixer::input_mode_rejects_clip(
                        &params,
                        true,
                        speaker_mode,
                        false,
                        Some(&probe_clip),
                    ) {
                        rejected = true;
                    }
                }
            }
        }
        // Prepare heavy heap resources (`SharedRing`, filter DSP objects, C-plugin spatializer,
        // scratch buffers) on the calling thread OUTSIDE all locks so the real-time audio thread
        // never allocates or instantiates DSP/plugins inside `drain_commands_locked`.
        let (cfg, config_epoch) = self.config_snapshot.mixer_config();
        let on_callback = in_audio_callback();
        let mut prepared_ring: Option<SharedRing> = None;
        let mut prepared_resources: Option<Box<PreparedSourceResources>> = None;
        let mut prepared_known_filters: Option<Vec<(u64, i32, f32)>> = None;
        let mut prepared_spat_id: Option<usize> = None;
        let mut prepared_has_filter_bufs = false;
        let mut prepared_has_spat_bufs = false;
        if !on_callback {
            let (
                need_ring,
                prev_filters,
                prev_filters_epoch,
                prev_buffers_epoch,
                prev_has_filter_bufs,
                prev_has_spat_bufs,
                prev_spat_id,
            ) = {
                let pub_state = self.published.read().unwrap_or_else(|e| e.into_inner());
                let entry = pub_state.sources.get(&handle);
                let was_released = entry.is_none_or(|e| e.released);
                let need_ring = params.has(source_flags::KEEP_OUTPUT)
                    && (was_released || !pub_state.source_rings.contains_key(&handle));
                match entry.filter(|e| !e.released) {
                    Some(e) => (
                        need_ring,
                        e.known_filters.clone(),
                        e.filters_epoch,
                        e.buffers_epoch,
                        e.has_filter_buffers,
                        e.has_spatializer_buffers,
                        e.spatializer_def_id,
                    ),
                    None => (need_ring, Vec::new(), 0, 0, false, false, 0),
                }
            };
            if need_ring {
                prepared_ring = Some(SharedRing::new());
            }
            let want_filter_bufs = (params.has(source_flags::FILTER) || !params.filters.is_empty())
                && (!prev_has_filter_bufs || prev_buffers_epoch != config_epoch);
            let active_spat_def = if params.has(source_flags::SPATIALIZE) {
                self.plugin_meta
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .active_spatializer
                    .clone()
            } else {
                None
            };
            let active_spat_id = active_spat_def
                .as_ref()
                .map_or(0, |def| Arc::as_ptr(def) as usize);
            let need_spat_inst = active_spat_def.is_some() && active_spat_id != prev_spat_id;
            let want_spat_bufs = active_spat_def.is_some()
                && (!prev_has_spat_bufs || prev_buffers_epoch != config_epoch);

            let filters_changed =
                params.filters_rejected.is_none()
                    && (prev_filters_epoch != config_epoch
                        || params.filters.len() != prev_filters.len()
                        || params.filters.iter().zip(&prev_filters).any(
                            |(d, &(id, kind, delay))| {
                                d.id != id
                                    || d.kind != kind
                                    || (d.kind == filter_kind::ECHO && d.delay != delay)
                            },
                        ));
            let prepared_filters = if filters_changed && !params.filters.is_empty() {
                let known_slice: &[(u64, i32, f32)] = if prev_filters_epoch == config_epoch {
                    &prev_filters
                } else {
                    &[]
                };
                match prepare_filter_set(
                    &params.filters,
                    known_slice,
                    cfg.sample_rate,
                    cfg.buffer_size,
                    cfg.extra_pairs(),
                    params.has(source_flags::EFFECT_TRANSITIONS),
                ) {
                    Ok(set) => {
                        prepared_known_filters = Some(
                            params
                                .filters
                                .iter()
                                .map(|d| (d.id, d.kind, d.delay))
                                .collect(),
                        );
                        Some(set)
                    }
                    Err(_) => None,
                }
            } else if filters_changed && params.filters.is_empty() {
                prepared_known_filters = Some(Vec::new());
                None
            } else {
                None
            };

            let prepared_spat = if need_spat_inst && let Some(def) = active_spat_def {
                let inst =
                    plugin::PluginInstance::new(def, plugin::InstanceKind::Spatializer, &cfg);
                if let Some(inst) = inst {
                    prepared_spat_id = Some(active_spat_id);
                    Some((inst, active_spat_id))
                } else {
                    None
                }
            } else {
                None
            };

            if want_filter_bufs
                || want_spat_bufs
                || prepared_filters.is_some()
                || prepared_spat.is_some()
            {
                let mut res = PreparedSourceResources::with_buffers(
                    &cfg,
                    want_filter_bufs,
                    want_spat_bufs,
                    false,
                );
                res.filters = prepared_filters;
                res.spatializer = prepared_spat;
                prepared_has_filter_bufs = want_filter_bufs;
                prepared_has_spat_bufs = want_spat_bufs;
                prepared_resources = Some(Box::new(res));
            }
        }
        let mut unused_ring_to_drop: Option<SharedRing> = None;
        {
            let mut pub_state = self.source_writer(Some(handle));
            let entry = pub_state.sources.entry(handle).or_default();
            entry.in_flight += 1;
            entry.clip = params.clip;
            entry.flags = params.flags;
            entry.pitch = params.pitch;
            entry.spatial_blend = params.spatial_blend;
            entry.spatial_blend_scalar = params.spatial_blend_scalar;
            let was_released = entry.released;
            if was_released {
                entry.known_filters.clear();
                entry.filters_epoch = 0;
                entry.buffers_epoch = 0;
                entry.has_filter_buffers = false;
                entry.has_spatializer_buffers = false;
                entry.has_ambisonic_buffers = false;
                entry.spatializer_def_id = 0;
                entry.ambisonic_def_id = 0;
                entry.one_shots_capacity = 0;
            }
            if let Some(known) = prepared_known_filters {
                entry.known_filters = known;
                entry.filters_epoch = config_epoch;
            }
            if prepared_has_filter_bufs || prepared_has_spat_bufs {
                if entry.buffers_epoch != config_epoch {
                    entry.buffers_epoch = config_epoch;
                    entry.has_filter_buffers = false;
                    entry.has_spatializer_buffers = false;
                    entry.has_ambisonic_buffers = false;
                }
                entry.has_filter_buffers |= prepared_has_filter_bufs;
                entry.has_spatializer_buffers |= prepared_has_spat_bufs;
            }
            if !params.has(source_flags::SPATIALIZE) {
                entry.spatializer_def_id = 0;
            } else if let Some(id) = prepared_spat_id {
                entry.spatializer_def_id = id;
            }
            entry.spatial_blend_curve_has_3d =
                params.spatial_blend_curve.iter().any(|v| !(*v <= 0.0));
            entry.released = false;
            entry.input_rejected = false;
            let output_ring = if params.has(source_flags::KEEP_OUTPUT)
                && (was_released || !pub_state.source_rings.contains_key(&handle))
            {
                let ring = prepared_ring.take().unwrap_or_else(SharedRing::new);
                if let Some(old_ring) = pub_state.source_rings.insert(handle, ring.clone()) {
                    if on_callback {
                        self.retire_queue.push(RetiredPayload::Ring(old_ring));
                    } else {
                        unused_ring_to_drop = Some(old_ring);
                    }
                }
                Some(ring)
            } else {
                if was_released && let Some(old_ring) = pub_state.source_rings.remove(&handle) {
                    if on_callback {
                        self.retire_queue.push(RetiredPayload::Ring(old_ring));
                    } else {
                        unused_ring_to_drop = Some(old_ring);
                    }
                }
                None
            };
            // Push while holding `published.write()` so PublishedState order == cmd_queue FIFO order.
            self.cmd_queue.push(AudioCommand::UpdateSource {
                handle,
                params,
                output_ring,
                prepared: prepared_resources,
            });
        }
        drop(prepared_ring);
        drop(unused_ring_to_drop);
        if rejected {
            mixer::INPUT_UNSUPPORTED
        } else {
            0
        }
    }

    pub fn source_command(&self, handle: u64, cmd: AudioSourceCommand) -> i32 {
        if !self.has_device() && !in_audio_callback() {
            let mut mixer = self.mixer();
            let error = mixer.command_error(handle, &cmd);
            if error != 0 {
                return error;
            }
            let admitted = mixer.command(handle, &cmd);
            let snap = mixer.snapshot_single_source(handle);
            self.clock.store(&mixer);
            self.config_snapshot
                .playing_sources
                .store(mixer.playing_sources(), Ordering::Release);
            let has_tokens = mixer.has_completed_stream_tokens();
            {
                let mut pub_state = self.published.write().unwrap_or_else(|e| e.into_inner());
                let entry = pub_state.sources.entry(handle).or_default();
                entry.released = false;
                if let Some(src) = mixer.source(handle) {
                    entry.clip = src.params.clip;
                    entry.flags = src.params.flags;
                    entry.pitch = src.params.pitch;
                    entry.spatial_blend = src.params.spatial_blend;
                    entry.spatial_blend_scalar = src.params.spatial_blend_scalar;
                    entry.spatial_blend_curve_has_3d =
                        src.params.spatial_blend_curve.iter().any(|v| !(*v <= 0.0));
                }
                if let Some(snap) = snap
                    && entry.in_flight == 0
                    && !entry.released
                {
                    entry.state = snap.state;
                    entry.active_main_clip = snap.active_main_clip;
                    entry.active_multichannel_one_shot = snap.active_multichannel_one_shot;
                    entry.input_rejected = snap.input_rejected;
                }
                if has_tokens {
                    mixer.drain_completed_stream_tokens(&mut pub_state.completed_stream_tokens);
                    if !pub_state.completed_stream_tokens.is_empty() {
                        self.has_completed_stream_tokens
                            .store(true, Ordering::Release);
                    }
                }
            }
            return i32::from(admitted);
        }
        // Lock-free path for real-time audio mode and re-entrant audio callbacks:
        // validate admission against ClipStore + PublishedState (without nesting locks), update
        // optimistic state, and enqueue onto `cmd_queue` atomically under `published.write()`.
        let (cfg, config_epoch) = self.config_snapshot.mixer_config();
        let speaker_mode = cfg.speaker_mode;
        let has_active_ambi = self
            .config_snapshot
            .has_active_ambisonic
            .load(Ordering::Acquire);
        let rate = cfg.sample_rate;
        let now = self.clock.frames();
        let on_callback = in_audio_callback();
        let mut prepared_stream: Option<Box<StreamState>> = None;
        let mut prepared_spatializer: Option<(plugin::PluginInstance, usize)> = None;
        let mut prepared_ambisonic: Option<(plugin::PluginInstance, usize)> = None;
        let mut prepared_buffers: Option<Box<PreparedSourceResources>> = None;
        let mut prepared_one_shot_cap: usize = 0;
        loop {
            let (
                admission_params,
                main_clip,
                active_main_clip,
                optimistic_origin,
                main_paused_settled,
                prev_spat_id,
                prev_ambi_id,
                prev_buf_epoch,
                prev_has_spat_bufs,
                prev_has_ambi_bufs,
                prev_one_shots_live,
                prev_one_shots_cap,
            ) = {
                let pub_state = self.published.read().unwrap_or_else(|e| e.into_inner());
                match pub_state.sources.get(&handle) {
                    Some(entry) if !entry.released => (
                        entry.as_admission_params(),
                        entry.clip,
                        entry.active_main_clip,
                        if entry.state.main == voice_state::NONE {
                            entry.state.position.max(0.0) as usize
                        } else {
                            0
                        },
                        entry.state.main == voice_state::PAUSED && entry.in_flight == 0,
                        entry.spatializer_def_id,
                        entry.ambisonic_def_id,
                        entry.buffers_epoch,
                        entry.has_spatializer_buffers,
                        entry.has_ambisonic_buffers,
                        entry.state.one_shots.max(0) as usize,
                        entry.one_shots_capacity,
                    ),
                    _ => (
                        SourceParams::default(),
                        0,
                        0,
                        0,
                        false,
                        0,
                        0,
                        0,
                        false,
                        false,
                        0,
                        0,
                    ),
                }
            };
            let target_clip = match cmd.kind {
                command::PLAY_ONE_SHOT => cmd.clip,
                command::SEEK => {
                    if active_main_clip != 0 {
                        active_main_clip
                    } else {
                        main_clip
                    }
                }
                command::PLAY | command::UNPAUSE => main_clip,
                _ => 0,
            };
            let (
                clip_exists,
                clip_frames,
                clip_channels,
                clip_stream,
                clip_compressed_source,
                clip_ambisonic,
                clip_disallows_negative_pitch,
                clip_rejected,
            ) = if target_clip != 0 {
                let store = self.clip_store.read().unwrap_or_else(|e| e.into_inner());
                let clip = store.clip(target_clip);
                let compressed_source =
                    if matches!(cmd.kind, command::PLAY | command::PLAY_ONE_SHOT)
                        && !(cmd.kind == command::PLAY && main_paused_settled)
                    {
                        store.clip_compressed.get(&target_clip).cloned()
                    } else {
                        None
                    };
                let rejected = match cmd.kind {
                    command::PLAY | command::PLAY_ONE_SHOT | command::UNPAUSE => {
                        Mixer::input_mode_rejects_clip(
                            &admission_params,
                            self.output_rules.multichannel_voices,
                            speaker_mode,
                            has_active_ambi,
                            clip,
                        )
                    }
                    _ => false,
                };
                (
                    clip.is_some(),
                    clip.map_or(0, |c| c.frames),
                    clip.map_or(0, |c| c.channels),
                    clip.is_some_and(|c| c.stream),
                    compressed_source,
                    clip.is_some_and(|c| c.ambisonic),
                    clip.is_some_and(|c| c.disallows_negative_pitch),
                    rejected,
                )
            } else {
                (false, 0, 0, false, None, false, false, false)
            };
            let clip_meta = clip_exists.then_some(queue::ClipCommandMeta {
                clip: target_clip,
                frames: clip_frames,
                channels: clip_channels,
                stream: clip_stream,
                compressed: clip_compressed_source.is_some(),
                ambisonic: clip_ambisonic,
                disallows_negative_pitch: clip_disallows_negative_pitch,
            });
            if !on_callback && !clip_rejected && clip_exists {
                if clip_stream
                    && matches!(cmd.kind, command::PLAY | command::PLAY_ONE_SHOT)
                    && prepared_stream.is_none()
                {
                    prepared_stream =
                        Some(Box::new(StreamState::preallocated(0, clip_channels.max(1))));
                } else if let Some(ref src) = clip_compressed_source
                    && matches!(cmd.kind, command::PLAY | command::PLAY_ONE_SHOT)
                    && prepared_stream.is_none()
                {
                    let origin = if cmd.kind == command::PLAY {
                        optimistic_origin.min(clip_frames)
                    } else {
                        0
                    };
                    let initial_looping = cmd.kind == command::PLAY
                        && (admission_params.flags & source_flags::LOOP != 0);
                    if let Ok((ring, state)) = CompressedStream::prepare_for_worker(
                        src.as_ref(),
                        clip_channels.max(1),
                        clip_frames,
                        origin,
                        initial_looping,
                    ) {
                        let mut worker_guard =
                            self.decode_worker.lock().unwrap_or_else(|e| e.into_inner());
                        if worker_guard.is_none()
                            && let Ok(worker) = DecodeWorker::spawn()
                        {
                            *worker_guard = Some(worker);
                        }
                        if let Some(worker) = worker_guard.as_ref() {
                            let cs =
                                CompressedStream::from_prepared_worker(ring, state, origin, worker);
                            prepared_stream =
                                Some(Box::new(StreamState::from_compressed(origin, cs)));
                        }
                    }
                }
                if cmd.kind == command::PLAY {
                    let (active_spat, active_ambi) = {
                        let meta = self.plugin_meta.read().unwrap_or_else(|e| e.into_inner());
                        (
                            (admission_params.flags & source_flags::SPATIALIZE != 0)
                                .then(|| meta.active_spatializer.clone())
                                .flatten(),
                            clip_ambisonic
                                .then(|| meta.active_ambisonic.clone())
                                .flatten(),
                        )
                    };
                    let mut want_spat_bufs = false;
                    let mut want_ambi_bufs = false;
                    if let Some(def) = active_spat {
                        let id = Arc::as_ptr(&def) as usize;
                        if id != prev_spat_id && prepared_spatializer.is_none() {
                            if let Some(inst) = plugin::PluginInstance::new(
                                def,
                                plugin::InstanceKind::Spatializer,
                                &cfg,
                            ) {
                                prepared_spatializer = Some((inst, id));
                            }
                        }
                        if !prev_has_spat_bufs || prev_buf_epoch != config_epoch {
                            want_spat_bufs = true;
                        }
                    }
                    if let Some(def) = active_ambi {
                        let id = Arc::as_ptr(&def) as usize;
                        if id != prev_ambi_id && prepared_ambisonic.is_none() {
                            if let Some(inst) = plugin::PluginInstance::new(
                                def,
                                plugin::InstanceKind::Ambisonic,
                                &cfg,
                            ) {
                                prepared_ambisonic = Some((inst, id));
                            }
                        }
                        if !prev_has_ambi_bufs || prev_buf_epoch != config_epoch {
                            want_ambi_bufs = true;
                        }
                    }
                    if (want_spat_bufs || want_ambi_bufs) && prepared_buffers.is_none() {
                        prepared_buffers = Some(Box::new(PreparedSourceResources::with_buffers(
                            &cfg,
                            false,
                            want_spat_bufs,
                            want_ambi_bufs,
                        )));
                    }
                } else if cmd.kind == command::PLAY_ONE_SHOT {
                    let needed = prev_one_shots_live + 1;
                    if needed > prev_one_shots_cap && prepared_buffers.is_none() {
                        let target_cap = needed.next_power_of_two().max(8);
                        prepared_buffers = Some(Box::new(
                            PreparedSourceResources::with_one_shot_capacity(target_cap),
                        ));
                        prepared_one_shot_cap = target_cap;
                    }
                }
            }
            let mut pub_state = self.source_writer(Some(handle));
            // Re-verify `clip` / 2D status did not change between `ClipStore` read and `published.write()`.
            let current_clip = pub_state
                .sources
                .get(&handle)
                .filter(|e| !e.released)
                .map_or(0, |e| e.clip);
            let current_two_d = pub_state
                .sources
                .get(&handle)
                .filter(|e| !e.released)
                .is_none_or(PublishedSource::is_two_d);
            let clip_changed = matches!(cmd.kind, command::PLAY | command::SEEK | command::UNPAUSE)
                && current_clip != main_clip;
            let two_d_changed = matches!(
                cmd.kind,
                command::PLAY | command::PLAY_ONE_SHOT | command::SEEK | command::UNPAUSE
            ) && current_two_d != (admission_params.spatial_blend <= 0.0);
            let one_shot_cap_short = cmd.kind == command::PLAY_ONE_SHOT
                && !on_callback
                && !clip_rejected
                && clip_exists
                && pub_state
                    .sources
                    .get(&handle)
                    .filter(|e| !e.released)
                    .is_some_and(|e| {
                        (e.state.one_shots.max(0) as usize + 1)
                            > e.one_shots_capacity.max(prepared_one_shot_cap)
                    });
            if clip_changed || two_d_changed || one_shot_cap_short {
                drop(pub_state);
                prepared_stream = None;
                prepared_spatializer = None;
                prepared_ambisonic = None;
                prepared_buffers = None;
                prepared_one_shot_cap = 0;
                continue;
            }
            if clip_rejected {
                return mixer::INPUT_UNSUPPORTED;
            }
            let entry = pub_state.sources.entry(handle).or_default();
            let was_released = entry.released;
            let admitted = match cmd.kind {
                command::PLAY => {
                    entry.state.main == voice_state::PAUSED
                        || (entry.clip == 0 && (entry.flags & source_flags::FILTER) != 0)
                        || clip_exists
                }
                command::PLAY_ONE_SHOT => clip_exists,
                command::STOP
                | command::STOP_MAIN
                | command::PAUSE
                | command::UNPAUSE
                | command::SEEK
                | command::SET_SCHEDULED_START
                | command::SET_SCHEDULED_END
                | command::RESET_COMPONENTS => true,
                _ => false,
            };
            entry.in_flight += 1;
            entry.released = false;
            if was_released {
                entry.one_shots_capacity = 0;
            }
            if prepared_one_shot_cap > entry.one_shots_capacity {
                entry.one_shots_capacity = prepared_one_shot_cap;
            }
            if let Some((_, id)) = &prepared_spatializer {
                entry.spatializer_def_id = *id;
            }
            if let Some((_, id)) = &prepared_ambisonic {
                entry.ambisonic_def_id = *id;
            } else if cmd.kind == command::PLAY && !clip_ambisonic {
                entry.ambisonic_def_id = 0;
            }
            if let Some(bufs) = &prepared_buffers
                && (!bufs.plugin_in.is_empty() || !bufs.ambi_in.is_empty())
            {
                if entry.buffers_epoch != config_epoch {
                    entry.buffers_epoch = config_epoch;
                    entry.has_filter_buffers = false;
                    entry.has_spatializer_buffers = false;
                    entry.has_ambisonic_buffers = false;
                }
                entry.has_spatializer_buffers |= !bufs.plugin_in.is_empty();
                entry.has_ambisonic_buffers |= !bufs.ambi_in.is_empty();
            }
            match cmd.kind {
                command::PLAY if admitted => {
                    if entry.state.main == voice_state::PAUSED {
                        entry.state.main = voice_state::PLAYING;
                    } else {
                        let start_at = if cmd.time < 0.0 {
                            now + self.output_rules.scheduled_frame(-cmd.time, rate)
                        } else {
                            self.output_rules.scheduled_frame(cmd.time, rate).max(now)
                        };
                        entry.state.main = if start_at > now {
                            voice_state::SCHEDULED
                        } else {
                            voice_state::PLAYING
                        };
                        entry.state.has_channel = 1;
                        entry.state.is_virtual = 0;
                        entry.active_main_clip = entry.clip;
                    }
                }
                command::PLAY => {
                    entry.state.main = voice_state::NONE;
                    entry.state.has_channel = 0;
                    entry.active_main_clip = 0;
                }
                command::STOP => {
                    entry.state.main = voice_state::NONE;
                    entry.state.one_shots = 0;
                    entry.state.has_channel = 0;
                    entry.state.position = 0.0;
                    entry.active_main_clip = 0;
                    entry.active_multichannel_one_shot = false;
                }
                command::STOP_MAIN => {
                    entry.state.main = voice_state::NONE;
                    entry.state.has_channel = 0;
                    entry.state.position = 0.0;
                    entry.active_main_clip = 0;
                }
                command::PAUSE => {
                    if entry.state.main == voice_state::PLAYING
                        || entry.state.main == voice_state::SCHEDULED
                    {
                        entry.state.main = voice_state::PAUSED;
                    }
                }
                command::UNPAUSE => {
                    if entry.state.main == voice_state::PAUSED {
                        entry.state.main = voice_state::PLAYING;
                    }
                }
                command::PLAY_ONE_SHOT if admitted => {
                    entry.state.one_shots += 1;
                    entry.state.is_virtual = 0;
                    if clip_channels > 2 {
                        entry.active_multichannel_one_shot = true;
                    }
                }
                command::SEEK => {
                    let pos = cmd.time.clamp(0.0, clip_frames as f64);
                    entry.state.position = pos;
                }
                _ => {}
            }
            // Push while holding `published.write()` so PublishedState order == cmd_queue FIFO order.
            self.cmd_queue.push(AudioCommand::SourceCommand {
                handle,
                command: cmd,
                clip_meta,
                prepared_stream,
                prepared_spatializer,
                prepared_ambisonic,
                prepared_buffers,
            });
            return i32::from(admitted);
        }
    }

    pub fn source_state(&self, handle: u64) -> AudioSourceState {
        if !self.has_device() && !in_audio_callback() {
            return self.mixer().source_state(handle);
        }
        let pub_state = self.published.read().unwrap_or_else(|e| e.into_inner());
        pub_state
            .sources
            .get(&handle)
            .filter(|e| !e.released)
            .map_or_else(AudioSourceState::default, |e| e.state)
    }

    pub fn release_source(&self, handle: u64) {
        // Move `known_filters` out on the calling thread so the RT callback never frees a `Vec`
        // when removing the released entry from `PublishedState::sources`.
        let old_known_filters = {
            let mut pub_state = self.published.write().unwrap_or_else(|e| e.into_inner());
            let entry = pub_state.sources.entry(handle).or_default();
            let old_known = std::mem::take(&mut entry.known_filters);
            entry.in_flight += 1;
            entry.released = true;
            entry.state = AudioSourceState::default();
            entry.active_main_clip = 0;
            entry.active_multichannel_one_shot = false;
            entry.input_rejected = false;
            // Push while holding `published.write()` so PublishedState order == cmd_queue FIFO order.
            pub_state.source_removals = pub_state.source_removals.saturating_add(1);
            self.cmd_queue.push(AudioCommand::ReleaseSource { handle });
            old_known
        };
        drop(old_known_filters);
    }

    pub fn configure_group(&self, spec: effects::GroupSpec) -> Result<()> {
        if in_audio_callback() {
            anyhow::bail!("AudioMixer group topology cannot be configured from an audio callback");
        }
        self.mixer().configure_group(spec)
    }

    pub fn update_group(&self, handle: u64, gain: f32, pitch: f32) {
        self.cmd_queue.push(AudioCommand::UpdateGroup {
            handle,
            gain,
            pitch,
        });
    }

    pub fn output_data(&self, handle: u64, channel: usize, out: &mut [f32], window: i32) -> bool {
        if handle == 0 {
            self.listener_output_wanted.store(true, Ordering::Release);
            Mixer::output_data_from_ring(&self.listener_output, channel, out, window);
            return true;
        }
        if !self.has_device() && !in_audio_callback() {
            let mut mixer = self.mixer();
            let ok = mixer.output_data(handle, channel, out, window);
            if ok && let Some(ring) = mixer.source_output_ring(handle) {
                self.published
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .source_rings
                    .entry(handle)
                    .or_insert(ring);
            }
            return ok;
        }
        let ring = {
            let pub_state = self.published.read().unwrap_or_else(|e| e.into_inner());
            if !pub_state.sources.get(&handle).is_some_and(|e| !e.released) {
                return false;
            }
            pub_state.source_rings.get(&handle).cloned()
        };
        let ring = match ring {
            Some(ring) => ring,
            None => {
                // Allocate the 128 KB ring buffer outside `published.write()`.
                let candidate = SharedRing::new();
                let mut pub_state = self.published.write().unwrap_or_else(|e| e.into_inner());
                if !pub_state.sources.get(&handle).is_some_and(|e| !e.released) {
                    drop(pub_state);
                    drop(candidate);
                    return false;
                }
                if let Some(existing) = pub_state.source_rings.get(&handle) {
                    let existing = existing.clone();
                    drop(pub_state);
                    drop(candidate);
                    existing
                } else {
                    pub_state.source_rings.insert(handle, candidate.clone());
                    self.cmd_queue.push(AudioCommand::AttachOutputRing {
                        handle,
                        ring: candidate.clone(),
                    });
                    candidate
                }
            }
        };
        Mixer::output_data_from_ring(&ring, channel, out, window);
        true
    }

    pub fn microphone_devices(&self) -> Vec<String> {
        if self.settings.disable_audio {
            return Vec::new();
        }
        self.microphone.devices()
    }

    pub fn microphone_caps(&self, device_name: Option<&str>) -> (i32, i32) {
        if self.settings.disable_audio {
            return (0, 0);
        }
        self.microphone.device_caps(device_name)
    }

    pub fn microphone_start(
        &self,
        device_name: Option<&str>,
        looping: bool,
        length_sec: i32,
        frequency: i32,
        clip_handle: u64,
    ) -> Result<microphone::StartedRecording, String> {
        if self.settings.disable_audio {
            return Err(format!(
                "Couldn't acquire device ID for device name {}",
                device_name.unwrap_or("")
            ));
        }
        self.microphone.start(
            device_name,
            looping,
            length_sec,
            frequency,
            clip_handle,
            self.clip_store.clone(),
        )
    }

    pub fn microphone_end(&self, device_name: Option<&str>) {
        self.microphone.end(device_name);
    }

    pub fn microphone_is_recording(&self, device_name: Option<&str>) -> bool {
        if self.settings.disable_audio {
            return false;
        }
        self.microphone.is_recording(device_name)
    }

    pub fn microphone_is_any_recording(&self) -> bool {
        if self.settings.disable_audio {
            return false;
        }
        self.microphone.is_any_recording()
    }

    pub fn microphone_position(&self, device_name: Option<&str>) -> i32 {
        if self.settings.disable_audio {
            return 0;
        }
        self.microphone.position(device_name)
    }

    /// Registers a native library's `UnityGetAudioEffectDefinitions` export.
    ///
    /// # Safety
    /// `get_defs` must be a valid `UnityGetAudioEffectDefinitions` function pointer.
    pub unsafe fn register_audio_plugin(&self, get_defs: *const std::ffi::c_void) -> usize {
        if in_audio_callback() {
            return 0;
        }
        let mut mixer = self.mixer();
        let count = unsafe { mixer.register_audio_plugin(get_defs) };
        self.config_snapshot.store(&mixer);
        let meta = PluginMetadataCache::from_registry(&mixer.plugins);
        drop(mixer);
        *self.plugin_meta.write().unwrap_or_else(|e| e.into_inner()) = meta;
        count
    }

    pub fn spatializer_plugin_names(&self) -> Vec<String> {
        self.plugin_meta
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .spatializer_names
            .clone()
    }

    pub fn spatializer_plugin_name(&self) -> String {
        self.plugin_meta
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .spatializer_name
            .clone()
    }

    pub fn set_spatializer_plugin_name(&self, name: &str) -> bool {
        if in_audio_callback() {
            return false;
        }
        let mut mixer = self.mixer();
        let ok = mixer.set_spatializer_plugin_name(name);
        self.config_snapshot.store(&mixer);
        let meta = PluginMetadataCache::from_registry(&mixer.plugins);
        drop(mixer);
        *self.plugin_meta.write().unwrap_or_else(|e| e.into_inner()) = meta;
        ok
    }

    pub fn source_set_spatialize(&self, handle: u64, spatialize: bool) {
        let mut prepared_spatializer = None;
        let mut prepared_buffers = None;
        let (cfg, config_epoch) = self.config_snapshot.mixer_config();
        if spatialize && !in_audio_callback() {
            let active_def = self
                .plugin_meta
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .active_spatializer
                .clone();
            if let Some(def) = active_def {
                let id = Arc::as_ptr(&def) as usize;
                let (need_inst, need_bufs) = {
                    let pub_state = self.published.read().unwrap_or_else(|e| e.into_inner());
                    match pub_state.sources.get(&handle) {
                        Some(entry) if !entry.released => (
                            entry.spatializer_def_id != id,
                            !entry.has_spatializer_buffers || entry.buffers_epoch != config_epoch,
                        ),
                        _ => (true, true),
                    }
                };
                if need_inst
                    && let Some(inst) =
                        plugin::PluginInstance::new(def, plugin::InstanceKind::Spatializer, &cfg)
                {
                    prepared_spatializer = Some((inst, id));
                }
                if need_bufs {
                    prepared_buffers = Some(Box::new(PreparedSourceResources::with_buffers(
                        &cfg, false, true, false,
                    )));
                }
            }
        }
        {
            let mut pub_state = self.source_writer(Some(handle));
            let entry = pub_state.sources.entry(handle).or_default();
            if spatialize {
                entry.flags |= source_flags::SPATIALIZE;
                if let Some((_, id)) = &prepared_spatializer {
                    entry.spatializer_def_id = *id;
                }
                if prepared_buffers.is_some() {
                    if entry.buffers_epoch != config_epoch {
                        entry.buffers_epoch = config_epoch;
                        entry.has_filter_buffers = false;
                        entry.has_ambisonic_buffers = false;
                    }
                    entry.has_spatializer_buffers = true;
                }
            } else {
                entry.flags &= !source_flags::SPATIALIZE;
                entry.spatializer_def_id = 0;
            }
            self.cmd_queue.push(AudioCommand::SourceSetSpatialize {
                handle,
                spatialize,
                prepared_spatializer,
                prepared_buffers,
            });
        }
    }

    pub fn set_spatializer_float(&self, handle: u64, index: i32, value: f32) -> bool {
        if in_audio_callback() {
            return false;
        }
        self.mixer().set_spatializer_float(handle, index, value)
    }

    pub fn get_spatializer_float(&self, handle: u64, index: i32) -> Option<f32> {
        if in_audio_callback() {
            return None;
        }
        self.mixer().get_spatializer_float(handle, index)
    }

    pub fn set_ambisonic_float(&self, handle: u64, index: i32, value: f32) -> bool {
        if in_audio_callback() {
            return false;
        }
        self.mixer().set_ambisonic_float(handle, index, value)
    }

    pub fn get_ambisonic_float(&self, handle: u64, index: i32) -> Option<f32> {
        if in_audio_callback() {
            return None;
        }
        self.mixer().get_ambisonic_float(handle, index)
    }

    pub fn mixer_effect_names(&self) -> Vec<String> {
        self.plugin_meta
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .mixer_effect_names
            .clone()
    }

    pub fn mixer_effect_params(&self, name: &str) -> Option<Vec<plugin::ParamDef>> {
        self.plugin_meta
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .mixer_effect_params
            .get(name)
            .cloned()
    }

    pub fn mixer_effect_can_be_sidechain_target(&self, name: &str) -> bool {
        plugin::PluginRegistry::is_builtin_sidechain_target(name)
            || self
                .plugin_meta
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .sidechain_targets
                .contains(name)
    }

    pub fn mixer_effect_get_float_buffer_into(
        &self,
        group_handle: u64,
        effect_id: &str,
        name: &str,
        out: &mut [f32],
    ) -> bool {
        if in_audio_callback() {
            return false;
        }
        self.mixer()
            .effect_get_float_buffer(group_handle, effect_id, name, out)
    }

    pub fn dsp_time(&self) -> f64 {
        self.clock.seconds()
    }

    pub fn set_callback(&self, callback: Option<Callback>) {
        self.callback.store(callback);
        if !self.has_device() && !in_audio_callback() {
            self.mixer().set_callback(callback);
        } else {
            self.cmd_queue.push(AudioCommand::SetCallback(callback));
        }
    }

    pub fn capture_start(&self) -> bool {
        if in_audio_callback() {
            return false;
        }
        // Finish any device block, including its clock update, before handing the mixer to capture.
        let _mixer = self.mixer();
        let started = !self.capturing.swap(true, Ordering::AcqRel);
        if started {
            *self.capture_pending.lock().unwrap() = 0.0;
        }
        started
    }

    pub fn capture_stop(&self) -> bool {
        self.capturing.swap(false, Ordering::AcqRel)
    }

    pub fn capture_sample_count(&self, delta_time: f32) -> u32 {
        if !self.capturing.load(Ordering::Acquire) {
            return 0;
        }
        let pending = *self.capture_pending.lock().unwrap();
        let buffer_size = self.config_snapshot.buffer_size.load(Ordering::Acquire);
        let sample_rate = self.config_snapshot.sample_rate.load(Ordering::Acquire);
        let block = buffer_size.max(1) as f64;
        (((pending + sample_rate as f64 * delta_time as f64).max(0.0) / block).floor() * block)
            as u32
    }

    pub fn capture_render(
        &self,
        length: usize,
        sinks: Vec<capture::SinkRequest>,
        delta_time: f32,
    ) -> Result<capture::Output> {
        if in_audio_callback() || !self.capturing.load(Ordering::Acquire) {
            return Ok(capture::Output::default());
        }
        let mut mixer = self.mixer();
        let output = mixer.capture(length, sinks)?;
        let mut pending = self.capture_pending.lock().unwrap();
        *pending = (*pending + mixer.config.sample_rate as f64 * delta_time as f64).max(0.0)
            - (length / mixer.config.output_channels()) as f64;
        let mut scratch = self
            .control_scratch
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        publish_after_mixer_update(
            &mut mixer,
            &self.published,
            &self.has_completed_stream_tokens,
            &self.config_snapshot,
            &self.clock,
            &mut scratch,
            PublishScope::Changed,
            false,
            None,
            true,
            false,
        );
        Ok(output)
    }

    /// The virtual device's time at the start of a frame: the real time since the last frame
    /// began, in whole dsp buffers (the rest is owed to the next one), so that the frame's
    /// scripts read a dsp clock that has already counted it, as the Editor's audio thread has
    /// (tests/projects/dspclock). A real device keeps its own time; capture stops the clock.
    pub fn advance(&self, delta_time: f64) {
        if in_audio_callback() || self.has_device() || self.capturing.load(Ordering::Acquire) {
            return;
        }
        let mut mixer = self.mixer();
        let rate = mixer.config.sample_rate as f64;
        let buffer = mixer.config.buffer_size.max(1) as usize;
        let mut owed = self.owed.lock().unwrap();
        *owed += delta_time.max(0.0);
        let buffers = (*owed * rate / buffer as f64).floor() as usize;
        if buffers > 0 {
            mixer.advance_virtual(buffers * buffer);
            *owed -= (buffers * buffer) as f64 / rate;
            let mut scratch = self
                .control_scratch
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            publish_after_mixer_update(
                &mut mixer,
                &self.published,
                &self.has_completed_stream_tokens,
                &self.config_snapshot,
                &self.clock,
                &mut scratch,
                PublishScope::Changed,
                false,
                None,
                true,
                false,
            );
        }
    }

    /// Once per frame: the listener (the virtual device's time is [`Engine::advance`]'s).
    pub fn frame(&self, packet: &AudioFramePacket) -> AudioStatus {
        let virtual_device = !self.has_device();
        // SAFETY: native_api passes a packet whose pointers are valid for this call.
        let listener_filters =
            unsafe { mixer::decode_listener_filters(packet) }.map_err(|e| format!("{e:#}"));
        let on_callback = in_audio_callback();
        let (cfg, config_epoch) = self.config_snapshot.mixer_config();
        let zone_startup = packet.flags & frame_flags::ZONE_STARTUP != 0;
        let mut prepared_listener_filters = None;
        let mut prepared_zone = None;
        let mut next_known_listener_filters: Option<Vec<(u64, i32, f32)>> = None;
        let mut next_known_zone: Option<Option<(u64, bool, u64)>> = None;
        if !virtual_device && !on_callback {
            let (prev_filters, prev_epoch, prev_zone) = {
                let pub_state = self.published.read().unwrap_or_else(|e| e.into_inner());
                (
                    pub_state.known_listener_filters.clone(),
                    pub_state.listener_filters_epoch,
                    pub_state.known_zone,
                )
            };
            if let Ok(ref list) = listener_filters {
                let changed = prev_epoch != config_epoch
                    || list.len() != prev_filters.len()
                    || list
                        .iter()
                        .zip(&prev_filters)
                        .any(|(d, &(id, kind, delay))| {
                            d.id != id
                                || d.kind != kind
                                || (d.kind == filter_kind::ECHO && d.delay != delay)
                        });
                if changed {
                    if !list.is_empty() {
                        let known_slice: &[(u64, i32, f32)] = if prev_epoch == config_epoch {
                            &prev_filters
                        } else {
                            &[]
                        };
                        if let Ok(set) = prepare_filter_set(
                            list,
                            known_slice,
                            cfg.sample_rate,
                            cfg.buffer_size,
                            cfg.extra_pairs(),
                            packet.flags & frame_flags::EFFECT_TRANSITIONS != 0,
                        ) {
                            prepared_listener_filters = Some(Box::new(set));
                            next_known_listener_filters =
                                Some(list.iter().map(|d| (d.id, d.kind, d.delay)).collect());
                        }
                    } else {
                        next_known_listener_filters = Some(Vec::new());
                    }
                }
            } else {
                next_known_listener_filters = Some(Vec::new());
            }
            if packet.zone.kind == filter_kind::REVERB {
                let key = (packet.zone.id, zone_startup, config_epoch);
                if prev_zone != Some(key) {
                    prepared_zone = prepare_zone_reverb(
                        &packet.zone,
                        cfg.sample_rate,
                        cfg.buffer_size,
                        zone_startup,
                    );
                    next_known_zone = Some(prepared_zone.is_some().then_some(key));
                }
            } else if prev_zone.is_some() {
                next_known_zone = Some(None);
            }
        }
        let update = FrameUpdate {
            listener: spatial::Listener {
                position: packet.listener_position,
                forward: packet.listener_forward,
                up: packet.listener_up,
                velocity: packet.listener_velocity,
            },
            listener_matrix: packet.listener_matrix,
            listener_volume: packet.listener_volume.max(0.0),
            flags: packet.flags,
            listener_plan: u64::from(packet.listener_plan),
            listener_filters,
            prepared_listener_filters,
            zone: packet.zone,
            prepared_zone,
        };
        if virtual_device && !on_callback {
            let status = {
                let mut mixer = self.mixer();
                apply_frame_update(&mut mixer, update, None);
                let mut scratch = self
                    .control_scratch
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                publish_after_mixer_update(
                    &mut mixer,
                    &self.published,
                    &self.has_completed_stream_tokens,
                    &self.config_snapshot,
                    &self.clock,
                    &mut scratch,
                    PublishScope::Changed,
                    false,
                    None,
                    true,
                    false,
                );
                AudioStatus {
                    dsp_time: mixer.dsp_time(),
                    sample_rate: mixer.config.sample_rate as i32,
                    buffer_size: mixer.config.buffer_size as i32,
                    speaker_mode: mixer.config.speaker_mode,
                    device: 0,
                    real_voices: mixer.config.real_voices as i32,
                    playing_sources: mixer.playing_sources() as i32,
                }
            };
            self.cmd_queue.reclaim_overflow();
            self.reclaim_retired_payloads();
            dispatch_completed_stream_tokens(
                &self.published,
                &self.has_completed_stream_tokens,
                &self.callback,
            );
            return status;
        }
        if next_known_listener_filters.is_some()
            || next_known_zone.is_some()
            || (!on_callback
                && self
                    .config_snapshot
                    .requested_source_capacity
                    .load(Ordering::Acquire)
                    != 0)
        {
            let mut pub_state = self.source_writer(None);
            if let Some(known) = next_known_listener_filters {
                pub_state.known_listener_filters = known;
                pub_state.listener_filters_epoch = config_epoch;
            }
            if let Some(zone) = next_known_zone {
                pub_state.known_zone = zone;
            }
            self.cmd_queue.push(AudioCommand::Frame(update));
        } else {
            self.cmd_queue.push(AudioCommand::Frame(update));
        }
        if !on_callback {
            self.cmd_queue.reclaim_overflow();
            self.reclaim_retired_payloads();
            dispatch_completed_stream_tokens(
                &self.published,
                &self.has_completed_stream_tokens,
                &self.callback,
            );
        }
        AudioStatus {
            dsp_time: self.clock.seconds(),
            sample_rate: self.config_snapshot.sample_rate.load(Ordering::Acquire) as i32,
            buffer_size: self.config_snapshot.buffer_size.load(Ordering::Acquire) as i32,
            speaker_mode: self.config_snapshot.speaker_mode.load(Ordering::Acquire),
            device: (!virtual_device) as i32,
            real_voices: self.config_snapshot.real_voices.load(Ordering::Acquire) as i32,
            playing_sources: self.config_snapshot.playing_sources.load(Ordering::Acquire) as i32,
        }
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
