use super::super::*;

/// An AudioSource's parameters (a copy of its packet with the curves).
#[derive(Debug, Clone)]
pub struct SourceParams {
    pub clip: u64,
    pub group: u64,
    pub position: Vector3,
    pub velocity: Vector3,
    pub listener_snapshot: Option<(Listener, Vector3)>,
    pub volume: f32,
    pub pitch: f32,
    pub pan_stereo: f32,
    pub spatial_blend: f32,
    pub spread: f32,
    pub doppler_level: f32,
    pub min_distance: f32,
    pub max_distance: f32,
    /// The linear send gain into the reverb zones.
    pub reverb_zone_mix: f32,
    pub rolloff_mode: i32,
    pub priority: i32,
    pub flags: u32,
    pub rolloff_curve: Vec<f32>,
    pub spatial_blend_curve: Vec<f32>,
    pub spread_curve: Vec<f32>,
    /// Single-sample inline curves from measured per-frame evaluation (`curve_length == 1`),
    /// avoiding per-frame heap allocations in `SourceParams::from_packet`.
    pub rolloff_scalar: Option<f32>,
    pub spatial_blend_scalar: Option<f32>,
    pub spread_scalar: Option<f32>,
    /// The enabled filter components of the source's GameObject, in component order.
    pub filters: Vec<AudioFilterDescriptor>,
    /// Why the packet's filter descriptors were refused; the source then keeps its chain.
    pub filters_rejected: Option<String>,
    /// Source `Transform.localToWorldMatrix` (column-major), for spatializer/ambisonic plugins.
    pub source_matrix: [f32; 16],
}

impl Default for SourceParams {
    fn default() -> Self {
        Self {
            clip: 0,
            group: 0,
            position: Vector3::default(),
            velocity: Vector3::default(),
            listener_snapshot: None,
            volume: 1.0,
            pitch: 1.0,
            pan_stereo: 0.0,
            spatial_blend: 0.0,
            spread: 0.0,
            doppler_level: 1.0,
            min_distance: 1.0,
            max_distance: 500.0,
            reverb_zone_mix: 1.0,
            rolloff_mode: spatial::LOGARITHMIC,
            priority: 128,
            flags: 0,
            rolloff_curve: Vec::new(),
            spatial_blend_curve: Vec::new(),
            spread_curve: Vec::new(),
            rolloff_scalar: None,
            spatial_blend_scalar: None,
            spread_scalar: None,
            filters: Vec::new(),
            filters_rejected: None,
            source_matrix: plugin::IDENTITY_MATRIX,
        }
    }
}

impl SourceParams {
    /// # Safety
    /// The packet's curve pointers must be null or point at `curve_length` floats; its filter
    /// pointer must be null or point at `filter_count` descriptors.
    pub unsafe fn from_packet(p: &AudioSourcePacket) -> Self {
        let curve = |ptr: *const f32| -> (Vec<f32>, Option<f32>) {
            if ptr.is_null() || p.curve_length <= 0 {
                (Vec::new(), None)
            } else if p.curve_length == 1 {
                // SAFETY: caller guarantees `ptr` points at `curve_length` floats.
                (Vec::new(), Some(unsafe { *ptr }))
            } else {
                (
                    unsafe { std::slice::from_raw_parts(ptr, p.curve_length as usize) }.to_vec(),
                    None,
                )
            }
        };
        let (rolloff_curve, rolloff_scalar) = curve(p.rolloff_curve);
        let (spatial_blend_curve, spatial_blend_scalar) = curve(p.spatial_blend_curve);
        let (spread_curve, spread_scalar) = curve(p.spread_curve);
        let (filters, filters_rejected) = match unsafe { decode_filters(p) } {
            Ok(filters) => (filters, None),
            Err(error) => (Vec::new(), Some(format!("{error:#}"))),
        };
        Self {
            clip: p.clip,
            group: p.group,
            position: p.position,
            velocity: p.velocity,
            listener_snapshot: (p.flags & source_flags::LISTENER_SNAPSHOT != 0).then_some((
                Listener {
                    position: p.listener_position,
                    forward: p.listener_forward,
                    up: p.listener_up,
                    velocity: Vector3::default(),
                },
                p.doppler_listener_position,
            )),
            volume: p.volume,
            pitch: p.pitch,
            pan_stereo: p.pan_stereo,
            spatial_blend: p.spatial_blend,
            spread: p.spread,
            doppler_level: p.doppler_level,
            min_distance: p.min_distance,
            max_distance: p.max_distance,
            reverb_zone_mix: p.reverb_zone_mix,
            rolloff_mode: p.rolloff_mode,
            priority: p.priority,
            flags: p.flags,
            rolloff_curve,
            spatial_blend_curve,
            spread_curve,
            rolloff_scalar,
            spatial_blend_scalar,
            spread_scalar,
            filters,
            filters_rejected,
            source_matrix: p.source_matrix,
        }
    }

    pub(crate) fn has(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CompletedVoice {
    pub(in crate::mixer) end: u64,
    pub(in crate::mixer) stream_token: i32,
    pub(in crate::mixer) stream_released: bool,
    pub(in crate::mixer) rejected: bool,
}

#[derive(Debug)]
pub(crate) struct Voice {
    pub(in crate::mixer) clip: u64,
    /// In clip frames; for a streamed clip, frames played since it started.
    pub(in crate::mixer) position: f64,
    pub(in crate::mixer) start_at: u64,
    pub(in crate::mixer) end_at: u64,
    pub(in crate::mixer) paused: bool,
    pub(in crate::mixer) submitted: bool,
    /// The audio update has not yet published the initial scheduled start.
    pub(in crate::mixer) start_pending: bool,
    pub(in crate::mixer) volume_scale: f32,
    /// Non-zero monotonic token tracking a streamed clip's buffer ownership.
    pub(in crate::mixer) stream_token: i32,
    /// The previous gain matrix, indexed by output and the voice's input width.
    pub(in crate::mixer) matrix: Matrix,
    pub(in crate::mixer) fresh: bool,
    /// Startup and measured parameter changes use the same 64-sample gain ramp.
    pub(in crate::mixer) fade_frames: u32,
    /// Target minus the gain at the start of the current ramp.
    pub(in crate::mixer) fade_delta: Matrix,
    /// Accumulated gain for the next sample.
    pub(in crate::mixer) fade_matrix: Matrix,
    pub(in crate::mixer) stream: Option<Box<StreamState>>,
    pub(in crate::mixer) zone_send: ZoneSendState,
    /// Set after the first rendered frame; gain changes do not make a voice new again.
    pub(in crate::mixer) rendered: bool,
}

impl Voice {
    pub(in crate::mixer) fn new(
        clip: u64,
        position: f64,
        start_at: u64,
        volume_scale: f32,
    ) -> Self {
        Self {
            clip,
            position,
            start_at,
            end_at: u64::MAX,
            paused: false,
            submitted: true,
            start_pending: false,
            volume_scale,
            stream_token: 0,
            matrix: [0.0; MATRIX_ENTRIES],
            fresh: true,
            fade_frames: 0,
            fade_delta: [0.0; MATRIX_ENTRIES],
            fade_matrix: [0.0; MATRIX_ENTRIES],
            stream: None,
            zone_send: ZoneSendState::default(),
            rendered: false,
        }
    }

    /// The voice's clip-frame position at completion, including a script stream's origin.
    pub(in crate::mixer) fn completion_position(&self, clip: Option<&Clip>) -> f64 {
        match (&self.stream, clip) {
            (Some(stream), Some(clip)) if clip.frames > 0 => {
                if stream.is_compressed() && !stream.completed_naturally {
                    (stream.origin as f64 + self.position) % clip.frames as f64
                } else {
                    (stream.origin as f64 + self.position).min(clip.frames as f64)
                }
            }
            (Some(stream), _) => stream.origin as f64 + self.position,
            _ => self.position,
        }
    }

    /// Advances the gain ramp of the first `entries` matrix entries.
    pub(in crate::mixer) fn advance_fade(&mut self, measured: bool, entries: usize) {
        if self.fade_frames < VOICE_GAIN_RAMP_FRAMES {
            for i in 0..entries {
                self.fade_matrix[i] += self.fade_delta[i] / VOICE_GAIN_RAMP_FRAMES as f32;
            }
            self.fade_frames += 1;
            if measured && self.fade_frames == VOICE_GAIN_RAMP_FRAMES {
                self.fade_matrix[..entries].copy_from_slice(&self.matrix[..entries]);
            }
        }
    }

    /// Advances the gain ramp by `count` frames in O(1) once complete, preserving bit-exact
    /// per-frame ramp accumulation over the remaining ramp window (at most 64 frames).
    pub(in crate::mixer) fn advance_fade_by(&mut self, count: u64, measured: bool, entries: usize) {
        if count == 0 || self.fade_frames >= VOICE_GAIN_RAMP_FRAMES {
            return;
        }
        let remaining = (VOICE_GAIN_RAMP_FRAMES - self.fade_frames) as u64;
        if measured && count >= remaining {
            self.fade_frames = VOICE_GAIN_RAMP_FRAMES;
            self.fade_matrix[..entries].copy_from_slice(&self.matrix[..entries]);
            return;
        }
        for _ in 0..count.min(remaining) {
            self.advance_fade(measured, entries);
        }
    }
}

#[derive(Debug, Default)]
pub struct Source {
    pub params: SourceParams,
    /// Computed once per render chunk and reused while mixing this source's voices.
    pub(in crate::mixer) spatial: spatial::Spatialized,
    /// Mixer spatial epoch for which `spatial` is valid (0 = dirty).
    pub(in crate::mixer) cached_spatial_epoch: u64,
    pub(in crate::mixer) main: Option<Voice>,
    pub(in crate::mixer) one_shots: Vec<Voice>,
    /// Where the next `Play` starts (`time` set while stopped).
    pub(in crate::mixer) pending_position: f64,
    /// Last explicit seek position, restored on natural/scheduled completion (6000.0).
    pub(in crate::mixer) saved_seek_position: f64,
    pub(in crate::mixer) is_virtual: bool,
    pub(in crate::mixer) output: Option<SharedRing>,
    pub(in crate::mixer) generator: GeneratorState,
    pub(in crate::mixer) generator_gain: Option<ParameterRamp>,
    pub(in crate::mixer) played: bool,
    // Processing survives natural voice completion; explicit Stop tears it down.
    pub(in crate::mixer) filter_started: bool,
    pub(in crate::mixer) filter_paused: bool,
    pub(in crate::mixer) filtered: Vec<f32>,
    /// The scripts' buffer in the output layout's channel count (see [`call_in_layout`]).
    pub(in crate::mixer) layout_scratch: Vec<f32>,
    pub(in crate::mixer) bypass_dry: Vec<f32>,
    pub(in crate::mixer) filtered_offset: usize,
    pub(in crate::mixer) component_playback: bool,
    pub(in crate::mixer) completed_shots: Vec<CompletedVoice>,
    pub(in crate::mixer) completed_main: Option<CompletedVoice>,
    /// A render-side admission failure awaiting a control-thread diagnostic.
    pub(in crate::mixer) input_rejected: bool,
    pub(in crate::mixer) completion_frontier: u64,
    /// Its filter components (`params.filters`), with this source's own state.
    pub(in crate::mixer) chain: FilterChain,
    /// The same components on each extra channel pair of the output layout.
    pub(in crate::mixer) lanes: Vec<FilterChain>,
    /// The extra channel pairs of `filtered` and `bypass_dry`, one buffer length per pair.
    pub(in crate::mixer) filtered_extra: Vec<f32>,
    pub(in crate::mixer) bypass_extra: Vec<f32>,
    /// The mixer frame up to which the components still run after the last voice ended.
    pub(in crate::mixer) chain_tail: Option<u64>,
    /// Explicit Stop freezes component histories until playback resumes.
    pub(in crate::mixer) components_stopped: bool,
    /// Native audio spatializer DSP instance (owned per source while `spatialize` is enabled).
    pub(in crate::mixer) spatializer_dsp: Option<PluginInstance>,
    /// Native ambisonic decoder DSP instance (active when playing an ambisonic clip).
    pub(in crate::mixer) ambisonic_dsp: Option<PluginInstance>,
    /// The plugin definitions (their addresses) whose `create` failed for this source: not
    /// retried until `spatialize` changes, another plugin is selected or audio restarts.
    pub(in crate::mixer) spatializer_failed: Option<usize>,
    pub(in crate::mixer) ambisonic_failed: Option<usize>,
    /// Cached `SetAmbisonicDecoderFloat` values (`f32::INFINITY` sentinel = never set).
    pub(in crate::mixer) ambisonic_params: Vec<f32>,
    /// Preallocated scratch buffers for native plugin DSP callbacks (zero render-thread allocs).
    pub(in crate::mixer) plugin_in: Vec<f32>,
    pub(in crate::mixer) plugin_out: Vec<f32>,
    pub(in crate::mixer) ambi_in: Vec<f32>,
    pub(in crate::mixer) ambi_out: Vec<f32>,
    /// Distance attenuation applied before/after spatializer DSP for the current render chunk.
    pub(in crate::mixer) spatializer_pre_attn: f32,
    pub(in crate::mixer) spatializer_post_attn: f32,
    /// Last snapshot exported to `PublishedState`; unchanged idle sources skip republishing.
    pub(in crate::mixer) last_published: Option<PublishedSourceSnapshot>,
    /// Set whenever a control mutation or virtualization transition may alter published state.
    pub(in crate::mixer) state_may_have_changed: bool,
    /// Per-batch stamp for O(1) coalescing of repeated dirty source handles during RT drains.
    pub(in crate::mixer) dirty_stamp: u64,
    /// Active round-robin publish sweep stamp so >256 simultaneously active sources never starve
    /// when `snapshot_source_states_changed` bounds per-quantum snapshot output.
    pub(in crate::mixer) published_sweep: u64,
}

impl Source {
    #[inline]
    pub(crate) fn force_republish(&mut self) {
        self.last_published = None;
        self.state_may_have_changed = true;
        self.published_sweep = 0;
    }

    #[inline]
    pub(in crate::mixer) fn needs_publish_check(&self) -> bool {
        self.state_may_have_changed
            || self.main.is_some()
            || !self.one_shots.is_empty()
            || self.completed_main.is_some()
            || !self.completed_shots.is_empty()
            || self.input_rejected
            || self.is_virtual
            || self.last_published.as_ref().is_none_or(|prev| {
                prev.state.main != voice_state::NONE
                    || prev.state.one_shots > 0
                    || prev.state.has_channel != 0
                    || prev.state.is_virtual != i32::from(self.params.clip != 0 || self.played)
                    || prev.state.position.to_bits() != self.pending_position.to_bits()
                    || prev.active_main_clip != 0
                    || prev.active_multichannel_one_shot
                    || prev.input_rejected
            })
    }
}

/// Clipless filters supply PCM ahead of playback, in configured DSP buffers. The
/// first pull primes the current and next buffer; later pulls consume the prior
/// callback's samples while requesting the next one. Pausing preserves that queue.
#[derive(Debug, Default)]
pub(in crate::mixer) struct GeneratorState {
    pub(in crate::mixer) current: Vec<f32>,
    pub(in crate::mixer) next: Vec<f32>,
    pub(in crate::mixer) offset: usize,
}

impl GeneratorState {
    /// An empty queue that keeps `previous`'s buffers, so the next fill reuses them.
    pub(in crate::mixer) fn restarted(mut previous: Self) -> Self {
        previous.current.clear();
        previous.next.clear();
        previous.offset = 0;
        previous
    }

    /// Fills stereo `out` from DSP buffers of `frames` frames generated in the output layout's
    /// `channels` (Unity 6000.0.71f1 passes the layout's channel count to a clipless source's
    /// `OnAudioFilterRead`, tests/projects/audiopitch `context_*_generator`).
    pub(in crate::mixer) fn render(
        &mut self,
        handle: u64,
        out: &mut [f32],
        mut extra: Option<&mut Lanes<'_>>,
        frames: usize,
        channels: usize,
        callback: Option<Callback>,
    ) {
        let length = frames * channels;
        let fill = |buffer: &mut Vec<f32>| {
            buffer.resize(length, 0.0);
            buffer.fill(0.0);
            if let Some(cb) = callback {
                invoke_callback(
                    cb,
                    callback::SOURCE_FILTER,
                    handle,
                    buffer.as_mut_ptr(),
                    frames as i32,
                    channels as i32,
                    0,
                );
            }
        };
        if self.current.len() != length {
            self.current.clear();
            self.next.clear();
            self.offset = 0;
            fill(&mut self.current);
        }
        let mut written = 0;
        while written < out.len() {
            if self.offset == 0 {
                fill(&mut self.next);
            }
            let count = ((out.len() - written) / 2).min((length - self.offset) / channels);
            fold(
                &self.current[self.offset..self.offset + count * channels],
                &mut out[written..written + count * 2],
                extra
                    .as_deref_mut()
                    .map(|lanes| lanes.advanced(written / 2))
                    .as_mut(),
            );
            written += count * 2;
            self.offset += count * channels;
            if self.offset == length {
                std::mem::swap(&mut self.current, &mut self.next);
                self.offset = 0;
            }
        }
    }
}

pub(in crate::mixer) fn frame_of(seconds: f64, rate: u32) -> u64 {
    (seconds.max(0.0) * rate as f64).round() as u64
}
