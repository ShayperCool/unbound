use super::*;

/// Copies a packet's filter descriptors into owned memory and checks them.
///
/// # Safety
/// With a count in range, `filters` must be null or point at `filter_count` descriptors.
pub(super) unsafe fn decode_filters(
    p: &AudioSourcePacket,
) -> anyhow::Result<Vec<AudioFilterDescriptor>> {
    // A clipless OnAudioFilterRead source plays its first script as the clip; what a component
    // above that script receives is unmeasured.
    let generator = p.clip == 0 && p.flags & source_flags::FILTER != 0;
    unsafe { decode_descriptors(p.filter_count, p.filters, generator, false) }
}

/// The listener's component descriptors; placement/release validation is on the managed side.
///
/// # Safety
/// As [`decode_filters`], for the frame packet's `filters`.
pub unsafe fn decode_listener_filters(
    p: &AudioFramePacket,
) -> anyhow::Result<Vec<AudioFilterDescriptor>> {
    unsafe { decode_descriptors(p.filter_count, p.filters, false, true) }
}

pub(super) unsafe fn decode_descriptors(
    count: i32,
    pointer: *const AudioFilterDescriptor,
    generator: bool,
    listener: bool,
) -> anyhow::Result<Vec<AudioFilterDescriptor>> {
    anyhow::ensure!(
        (0..=MAX_SOURCE_FILTERS).contains(&count),
        "AudioSource filter count {count} is outside 0..={MAX_SOURCE_FILTERS}"
    );
    if count == 0 {
        return Ok(Vec::new());
    }
    anyhow::ensure!(
        !pointer.is_null(),
        "AudioSource filter descriptors are null"
    );
    anyhow::ensure!(
        pointer.is_aligned(),
        "AudioSource filter descriptors are misaligned"
    );
    // Copied before returning: the managed array is pinned for this call only.
    let filters = unsafe { std::slice::from_raw_parts(pointer, count as usize) }.to_vec();
    for (i, f) in filters.iter().enumerate() {
        if listener && i > 0 {
            anyhow::ensure!(
                filter_stage::position(filters[i - 1].stage) <= filter_stage::position(f.stage),
                "listener filter script positions are out of order"
            );
        }
        anyhow::ensure!(
            filter_kind::supported(f.kind),
            "unsupported AudioSource filter kind {}",
            f.kind
        );
        anyhow::ensure!(
            if listener {
                filter_stage::valid_listener(f.stage)
            } else {
                f.stage & !(filter_stage::AFTER_SCRIPTS | filter_stage::BYPASSED) == 0
            },
            "invalid audio filter stage {}",
            f.stage
        );
        anyhow::ensure!(
            !(generator && f.stage == filter_stage::BEFORE_SCRIPTS),
            "an AudioSource filter component above a clipless OnAudioFilterRead generator is unsupported"
        );
        anyhow::ensure!(
            [
                f.cutoff,
                f.resonance,
                f.delay,
                f.decay,
                f.dry_mix,
                f.wet_mix
            ]
            .iter()
            .chain(&f.reverb)
            .all(|v| v.is_finite()),
            "AudioSource filter parameters must be finite"
        );
        anyhow::ensure!(
            filters[..i].iter().all(|other| other.id != f.id),
            "duplicate AudioSource filter component {}",
            f.id
        );
    }
    Ok(filters)
}

/// The mixer kernel a filter component reuses: the AudioMixer effect of the same kind. The
/// reverb filter is the SFX Reverb without wet mixing (tests/projects/audioreverb).
pub(super) fn effect_spec(d: &AudioFilterDescriptor) -> EffectSpec {
    let r = d.reverb;
    EffectSpec {
        id: d.id.to_string(),
        kind: match d.kind {
            filter_kind::LOWPASS => "Lowpass",
            filter_kind::HIGHPASS => "Highpass",
            filter_kind::REVERB => "SFX Reverb",
            filter_kind::DISTORTION => "Distortion",
            filter_kind::CHORUS => "Chorus",
            _ => "Echo",
        }
        .into(),
        bypass: d.stage & filter_stage::BYPASSED != 0,
        gain: 0.0,
        gain_immediate: false,
        gain_ramp_measured: false,
        cutoff: d.cutoff,
        resonance: d.resonance,
        delay: d.delay,
        decay: d.decay,
        max_channels: 0.0,
        dry_mix: d.dry_mix,
        wet_mix: d.wet_mix,
        sfx: (d.kind == filter_kind::REVERB).then(|| sfx_spec(&r)),
        mix_level: None,
        slot_wet_measured: false,
        effect_transitions_measured: false,
        surround_effects_measured: false,
        slot_wet_transitions_measured: false,
        mix_audible: true,
        duck: None,
        send_target: None,
        send_level: 0.0,
        compressor: None,
        eq: None,
        distortion: (d.kind == filter_kind::DISTORTION).then(|| d.cutoff.clamp(0.0, 1.0)),
        flange: None,
        normalize: None,
        pitch_shifter: None,
        native_plugin: None,
        chorus: (d.kind == filter_kind::CHORUS).then(|| crate::chorus::ChorusSpec {
            dry: r[0].clamp(0.0, 1.0),
            wet1: r[1].clamp(0.0, 1.0),
            wet2: r[2].clamp(0.0, 1.0),
            wet3: r[3].clamp(0.0, 1.0),
            delay: (r[4] <= 100.0).then_some(r[4].max(0.0)),
            rate: r[5].clamp(0.0, 20.0),
            depth: r[6].clamp(0.0, 1.0),
        }),
    }
}

/// A reverb descriptor's 14 parameters in [`SfxReverbSpec`]'s field order.
pub(super) fn sfx_spec(r: &[f32; 14]) -> SfxReverbSpec {
    SfxReverbSpec {
        dry_level: r[0],
        room: r[1],
        room_hf: r[2],
        decay_time: r[3],
        decay_hf_ratio: r[4],
        reflections: r[5],
        reflect_delay: r[6],
        reverb: r[7],
        reverb_delay: r[8],
        diffusion: r[9],
        density: r[10],
        hf_reference: r[11],
        room_lf: r[12],
        lf_reference: r[13],
    }
}

/// The reverb zones' SFX Reverb (`AudioReverbZone`; tests/projects/audioreverb). Every source
/// sends its output at its `reverbZoneMix` level; the reverb's output joins the final mix and
/// outlives the sources. The frame's identity retains its histories until the managed zone
/// lifetime ends, as measured by the lifecycle controls.
pub(crate) struct ZoneReverb {
    pub(super) id: u64,
    pub(super) measured_startup: bool,
    pub(super) spec: SfxReverbSpec,
    pub(super) reverb: SfxReverb,
}

pub(crate) struct SourceFilter {
    pub(super) id: u64,
    pub(super) kind: i32,
    pub(super) stage: i32,
    pub(super) effect: Effect,
}

pub(super) enum ListenerStep {
    Scripts(std::ops::Range<usize>),
    Components(std::ops::Range<usize>),
}

/// A source's filter components, each with its own channel histories: no state is shared with
/// another source (or another mixer source of the same GameObject).
#[derive(Default)]
pub(crate) struct FilterChain {
    pub(super) filters: Vec<SourceFilter>,
    /// Samples went through since the last reset.
    pub(super) primed: bool,
}

/// Pre-allocated filter/DSP objects built on the calling thread so applying filter changes
/// inside `drain_commands_locked` performs zero heap allocations and zero deallocations on
/// the real-time audio thread.
pub(crate) struct PreparedFilterSet {
    pub(super) config_rate: u32,
    pub(super) config_buffer: u32,
    pub(super) extra_pairs: usize,
    pub(super) main_new: Vec<SourceFilter>,
    pub(super) lane_new: Vec<Vec<SourceFilter>>,
    pub(super) main_vec: Vec<SourceFilter>,
    pub(super) lane_vecs: Vec<Vec<SourceFilter>>,
    pub(super) lanes_outer: Vec<FilterChain>,
    pub(super) spare_echo_histories: Vec<(u64, Vec<[i16; 2]>)>,
    pub(super) lane_spare_echo_histories: Vec<Vec<(u64, Vec<[i16; 2]>)>>,
}

/// Prepares all heap-owning filter objects (`Box<SfxReverb>`, Echo, Chorus, mirrored surround
/// lanes, and chain `Vec`s) on the calling thread before enqueuing onto the audio command queue.
pub(crate) fn prepare_filter_set(
    filters: &[AudioFilterDescriptor],
    known: &[(u64, i32, f32)],
    rate: u32,
    buffer: u32,
    extra_pairs: usize,
    transitions: bool,
) -> anyhow::Result<PreparedFilterSet> {
    FilterChain::validate(filters, rate, buffer)?;
    let mut main_new = Vec::new();
    let mut lane_new: Vec<Vec<SourceFilter>> = (0..extra_pairs).map(|_| Vec::new()).collect();
    let mut spare_echo_histories = Vec::new();
    let mut lane_spare_echo_histories: Vec<Vec<(u64, Vec<[i16; 2]>)>> =
        (0..extra_pairs).map(|_| Vec::new()).collect();

    for d in filters {
        let existing = known
            .iter()
            .find(|&&(id, kind, _)| id == d.id && kind == d.kind);
        match existing {
            None => {
                let spec = EffectSpec {
                    effect_transitions_measured: transitions,
                    ..effect_spec(d)
                };
                let effect = Effect::new(spec, rate, buffer)?;
                for lane in &mut lane_new {
                    lane.push(SourceFilter {
                        id: d.id,
                        kind: d.kind,
                        stage: filter_stage::position(d.stage),
                        effect: effect.mirror(rate, buffer)?,
                    });
                }
                main_new.push(SourceFilter {
                    id: d.id,
                    kind: d.kind,
                    stage: filter_stage::position(d.stage),
                    effect,
                });
            }
            Some(&(_, kind, prev_delay)) => {
                if kind == filter_kind::ECHO && d.delay != prev_delay {
                    if let Some(buf) = Effect::prealloc_echo_history(d.delay, rate) {
                        spare_echo_histories.push((d.id, buf));
                    }
                    for lane_spares in &mut lane_spare_echo_histories {
                        if let Some(buf) = Effect::prealloc_echo_history(d.delay, rate) {
                            lane_spares.push((d.id, buf));
                        }
                    }
                }
            }
        }
    }

    let main_vec = Vec::with_capacity(filters.len());
    let lane_vecs = (0..extra_pairs)
        .map(|_| Vec::with_capacity(filters.len()))
        .collect();
    let lanes_outer = (0..extra_pairs).map(|_| FilterChain::default()).collect();
    Ok(PreparedFilterSet {
        config_rate: rate,
        config_buffer: buffer,
        extra_pairs,
        main_new,
        lane_new,
        main_vec,
        lane_vecs,
        lanes_outer,
        spare_echo_histories,
        lane_spare_echo_histories,
    })
}

/// Pre-allocates a [`ZoneReverb`] (including its `SfxReverb`) on the calling thread so
/// `AudioCommand::Frame` never allocates `SfxReverb` on the real-time audio thread.
pub(crate) fn prepare_zone_reverb(
    d: &AudioFilterDescriptor,
    rate: u32,
    buffer: u32,
    measured_startup: bool,
) -> Option<Box<ZoneReverb>> {
    if d.kind != filter_kind::REVERB || !d.reverb.iter().all(|v| v.is_finite()) {
        return None;
    }
    let spec = sfx_spec(&d.reverb);
    match SfxReverb::with_measured_response(rate, buffer, measured_startup) {
        Ok(mut reverb) => {
            if measured_startup {
                reverb.initialize_zone_return();
            }
            reverb.tune(&spec);
            Some(Box::new(ZoneReverb {
                id: d.id,
                measured_startup,
                spec,
                reverb,
            }))
        }
        Err(error) => {
            tracing::error!("AudioReverbZone reverb unavailable: {error:#}");
            None
        }
    }
}

fn retire_prepared_filter_set(
    prepared: Box<PreparedFilterSet>,
    retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
) {
    if let Some(retire) = retire {
        retire.push(crate::queue::RetiredPayload::PreparedFilters(prepared));
    }
}

impl std::fmt::Debug for FilterChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilterChain")
            .field("filters", &self.filters.len())
            .field("primed", &self.primed)
            .finish()
    }
}

impl FilterChain {
    /// Checks every component at `rate` (the Echo history bound) without changing anything
    /// or allocating on the real-time audio thread.
    pub(super) fn validate(
        filters: &[AudioFilterDescriptor],
        rate: u32,
        buffer: u32,
    ) -> anyhow::Result<()> {
        for d in filters {
            match d.kind {
                filter_kind::ECHO => {
                    crate::effects::Echo::frames(d.delay, rate)?;
                }
                filter_kind::CHORUS => {
                    crate::chorus::Chorus::frames(rate, buffer)?;
                    let r = d.reverb;
                    let chorus = crate::chorus::ChorusSpec {
                        dry: r[0].clamp(0.0, 1.0),
                        wet1: r[1].clamp(0.0, 1.0),
                        wet2: r[2].clamp(0.0, 1.0),
                        wet3: r[3].clamp(0.0, 1.0),
                        delay: (r[4] <= 100.0).then_some(r[4].max(0.0)),
                        rate: r[5].clamp(0.0, 20.0),
                        depth: r[6].clamp(0.0, 1.0),
                    };
                    chorus.validate()?;
                }
                filter_kind::REVERB => {
                    anyhow::ensure!(
                        d.reverb.iter().all(|v| v.is_finite()),
                        "AudioMixer SFX Reverb '{}' has a non-finite parameter",
                        d.id
                    );
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Matches the components by identity and kind: an unchanged one keeps its histories, a
    /// changed one keeps them and ramps to its new parameters, a new one starts empty. Call
    /// after [`FilterChain::validate`]; a failed allocation then leaves the chain empty.
    pub(super) fn apply(
        &mut self,
        filters: &[AudioFilterDescriptor],
        rate: u32,
        buffer: u32,
        transitions: bool,
    ) -> anyhow::Result<()> {
        let mut old = std::mem::take(&mut self.filters);
        let mut chain = Vec::with_capacity(filters.len());
        for d in filters {
            let spec = EffectSpec {
                effect_transitions_measured: transitions,
                ..effect_spec(d)
            };
            let effect = match old.iter().position(|f| f.id == d.id && f.kind == d.kind) {
                Some(index) => {
                    let mut effect = old.remove(index).effect;
                    effect.update(spec, rate, buffer)?;
                    if d.stage & filter_stage::RECREATED != 0 {
                        effect.reset();
                    } else if d.stage & filter_stage::RECONNECTED != 0 {
                        effect.restart();
                    }
                    effect
                }
                None => Effect::new(spec, rate, buffer)?,
            };
            chain.push(SourceFilter {
                id: d.id,
                kind: d.kind,
                stage: filter_stage::position(d.stage),
                effect,
            });
        }
        self.filters = chain;
        Ok(())
    }

    /// Zero-allocation / zero-deallocation variant of [`Self::apply`] for the real-time audio
    /// thread: existing filters are updated in place without allocating `String`s, newly added
    /// filters are moved out of `pre_new`, and any displaced filters/buffers are sent to `retire`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_prepared(
        &mut self,
        filters: &[AudioFilterDescriptor],
        rate: u32,
        buffer: u32,
        transitions: bool,
        mut chain: Vec<SourceFilter>,
        pre_new: &mut Vec<SourceFilter>,
        spare_echoes: &mut Vec<(u64, Vec<[i16; 2]>)>,
        retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
    ) -> anyhow::Result<()> {
        let mut old = std::mem::take(&mut self.filters);
        chain.clear();
        for d in filters {
            let effect = match old.iter().position(|f| f.id == d.id && f.kind == d.kind) {
                Some(index) => {
                    let mut effect = old.swap_remove(index).effect;
                    let mut spare = spare_echoes
                        .iter()
                        .position(|(id, _)| *id == d.id)
                        .map(|idx| spare_echoes.swap_remove(idx).1);
                    let r = d.reverb;
                    let retired_echo = effect.update_source_filter_in_place(
                        d.stage & filter_stage::BYPASSED != 0,
                        d.cutoff,
                        d.resonance,
                        d.delay,
                        d.decay,
                        d.dry_mix,
                        d.wet_mix,
                        (d.kind == filter_kind::REVERB).then(|| sfx_spec(&r)),
                        (d.kind == filter_kind::DISTORTION).then(|| d.cutoff.clamp(0.0, 1.0)),
                        (d.kind == filter_kind::CHORUS).then(|| crate::chorus::ChorusSpec {
                            dry: r[0].clamp(0.0, 1.0),
                            wet1: r[1].clamp(0.0, 1.0),
                            wet2: r[2].clamp(0.0, 1.0),
                            wet3: r[3].clamp(0.0, 1.0),
                            delay: (r[4] <= 100.0).then_some(r[4].max(0.0)),
                            rate: r[5].clamp(0.0, 20.0),
                            depth: r[6].clamp(0.0, 1.0),
                        }),
                        transitions,
                        rate,
                        buffer,
                        &mut spare,
                        retire.is_none(),
                    )?;
                    if let (Some(retire), Some(buf)) = (retire, retired_echo) {
                        retire.push(crate::queue::RetiredPayload::EchoHistory(buf));
                    }
                    if let (Some(retire), Some(buf)) = (retire, spare) {
                        retire.push(crate::queue::RetiredPayload::EchoHistory(buf));
                    }
                    if d.stage & filter_stage::RECREATED != 0 {
                        effect.reset();
                    } else if d.stage & filter_stage::RECONNECTED != 0 {
                        effect.restart();
                    }
                    effect
                }
                None => {
                    if let Some(pos) = pre_new
                        .iter()
                        .position(|f| f.id == d.id && f.kind == d.kind)
                    {
                        pre_new.swap_remove(pos).effect
                    } else {
                        let spec = EffectSpec {
                            effect_transitions_measured: transitions,
                            ..effect_spec(d)
                        };
                        Effect::new(spec, rate, buffer)?
                    }
                }
            };
            chain.push(SourceFilter {
                id: d.id,
                kind: d.kind,
                stage: filter_stage::position(d.stage),
                effect,
            });
        }
        self.filters = chain;
        if old.capacity() > 0 {
            if let Some(retire) = retire {
                retire.push(crate::queue::RetiredPayload::FilterChain(old));
            }
        }
        Ok(())
    }

    pub(super) fn set_layout(&mut self, config: &MixerConfig, measured: bool, offset: usize) {
        for filter in &mut self.filters {
            filter.effect.set_layout(config.output_channels());
            filter.effect.set_channel_offset(offset);
            filter.effect.spec.surround_effects_measured = measured;
        }
    }

    /// Runs each component across the complete layout before advancing to the next component.
    /// A shared reverb network sees every speaker; other effects retain per-pair histories.
    pub(super) fn process_layout(
        &mut self,
        lanes: &mut [FilterChain],
        samples: &mut [f32],
        extra: Option<&mut Lanes<'_>>,
        stage: Option<i32>,
        bypass: bool,
        last: bool,
    ) {
        let range = if last {
            self.filters
                .iter()
                .rposition(|f| stage.is_none_or(|s| f.stage == s))
                .map_or(0..0, |index| index..index + 1)
        } else {
            0..self.filters.len()
        };
        self.process_range_layout(lanes, samples, extra, range, stage, bypass);
    }

    pub(super) fn process_range_layout(
        &mut self,
        lanes: &mut [FilterChain],
        samples: &mut [f32],
        extra: Option<&mut Lanes<'_>>,
        range: std::ops::Range<usize>,
        stage: Option<i32>,
        bypass: bool,
    ) {
        let frames = samples.len() / 2;
        let mut blocks = extra.map(|e| e.pairs(frames));
        let first = range.start;
        for (offset, filter) in self.filters[range].iter_mut().enumerate() {
            let index = first + offset;
            if stage.is_some_and(|s| filter.stage != s) {
                continue;
            }
            if let Some(blocks) = blocks
                .as_mut()
                .filter(|_| !lanes.is_empty() && filter.effect.links_channels())
            {
                filter
                    .effect
                    .process_shared_reverb(samples, &mut blocks[..lanes.len()], bypass);
            } else {
                filter.effect.process(samples, bypass);
                if let Some(blocks) = blocks.as_mut() {
                    for (pair, chain) in lanes.iter_mut().enumerate() {
                        chain.filters[index].effect.process(blocks[pair], bypass);
                    }
                }
            }
            self.primed |= !bypass;
            for lane in lanes.iter_mut() {
                lane.primed |= !bypass;
            }
        }
    }

    /// Runs the components of `stage` on the front pair alone.
    #[cfg(test)]
    pub(super) fn process(&mut self, samples: &mut [f32], stage: Option<i32>, bypass: bool) {
        self.process_layout(&mut [], samples, None, stage, bypass, false);
    }

    /// A chain of the same components with the same parameters, each starting empty: the
    /// chain of another channel pair.
    pub(super) fn mirrored(&self, rate: u32, buffer: u32) -> anyhow::Result<Self> {
        let filters = self
            .filters
            .iter()
            .map(|f| {
                Ok(SourceFilter {
                    id: f.id,
                    kind: f.kind,
                    stage: f.stage,
                    effect: f.effect.mirror(rate, buffer)?,
                })
            })
            .collect::<anyhow::Result<_>>()?;
        Ok(Self {
            filters,
            primed: false,
        })
    }

    /// The chain reconnected: each component restarts empty (see [`Effect::restart`]).
    pub(super) fn restart(&mut self) {
        self.filters.iter_mut().for_each(|f| f.effect.restart());
    }

    /// Clears every history (the source stopped or went idle); the components stay.
    pub(super) fn reset(&mut self) {
        if self.primed {
            self.filters.iter_mut().for_each(|f| f.effect.reset());
            self.primed = false;
        }
    }

    /// A new output rate (`AudioSettings.Reset`): the components restart empty at it.
    pub(super) fn reconfigure(&mut self, rate: u32, buffer: u32) -> anyhow::Result<()> {
        for filter in &mut self.filters {
            let spec = filter.effect.spec.clone();
            filter.effect.update(spec, rate, buffer)?;
            filter.effect.reset();
        }
        self.primed = false;
        Ok(())
    }
}

/// One chain per extra channel pair, mirroring `main`: kept when the count is unchanged.
pub(super) fn sync_lanes(
    lanes: &mut Vec<FilterChain>,
    main: &FilterChain,
    pairs: usize,
    config: &MixerConfig,
) -> anyhow::Result<()> {
    if lanes.len() != pairs {
        lanes.clear();
        for _ in 0..pairs {
            lanes.push(main.mirrored(config.sample_rate, config.buffer_size)?);
        }
    }
    Ok(())
}

/// Assigns the actual layout and global speaker offsets to a component chain and its lanes.
pub(super) fn configure_chains(
    chain: &mut FilterChain,
    lanes: &mut [FilterChain],
    config: &MixerConfig,
    measured: bool,
) {
    chain.set_layout(config, measured, 0);
    for (pair, lane) in lanes.iter_mut().enumerate() {
        lane.set_layout(config, measured, (pair + 1) * 2);
    }
}

/// Runs a source's native spatializer DSP in-place across all `layout` channels (`front` and
/// optional `extra` lanes), updating `UnityAudioSpatializerData`. When `spat_post` is true
/// (`spatializePostEffects` active), distance attenuation (`spatializer_post_attn`) is applied
/// between source effects and the spatializer input, matching the Unity 6000.0.71f1 Editor
/// (`tests/projects/audionativedsp` `layout.*.spat_post_fx`).
#[allow(clippy::too_many_arguments)]
pub(super) fn run_source_spatializer(
    source: &mut Source,
    front: &mut [f32],
    mut extra: Option<&mut Lanes<'_>>,
    frames: usize,
    layout: usize,
    spat_post: bool,
    listener_matrix: [f32; 16],
    panning: spatial::Panning,
    block_t0: u64,
    dsp_state_flags: u32,
) {
    let Some(spat_dsp) = source.spatializer_dsp.as_mut() else {
        return;
    };
    let ch = layout.max(1);
    let len = frames * ch;
    if source.plugin_in.len() < len {
        source.plugin_in.resize(len, 0.0);
    }
    if source.plugin_out.len() < len {
        source.plugin_out.resize(len, 0.0);
    }
    let pre_scale = if spat_post {
        source.spatializer_post_attn
    } else {
        1.0
    };
    if ch == 1 {
        for f in 0..frames {
            source.plugin_in[f] = (front[f * 2] + front[f * 2 + 1]) * 0.5 * pre_scale;
        }
    } else if ch == 2 {
        if pre_scale == 1.0 {
            source.plugin_in[..len].copy_from_slice(&front[..len]);
        } else {
            for (dst, &src) in source.plugin_in[..len].iter_mut().zip(&front[..len]) {
                *dst = src * pre_scale;
            }
        }
    } else {
        let extra_view = extra.as_deref().map(|l| l.view());
        for f in 0..frames {
            let base = f * ch;
            source.plugin_in[base] = front[f * 2] * pre_scale;
            source.plugin_in[base + 1] = front[f * 2 + 1] * pre_scale;
            for c in 2..ch {
                source.plugin_in[base + c] =
                    extra_view.map_or(0.0, |e| e.get(c - 2, f)) * pre_scale;
            }
        }
    }
    source.plugin_out[..len].fill(0.0);
    if let Some(data) = spat_dsp.spatializer_data_mut() {
        data.listenermatrix = listener_matrix;
        data.sourcematrix = source.params.source_matrix;
        data.spatialblend = panning.blend;
        data.reverbzonemix = source.params.reverb_zone_mix;
        data.spread = panning.spread;
        data.stereopan = source.params.pan_stereo;
        data.min_distance = source.params.min_distance;
        data.max_distance = source.params.max_distance;
    }
    // Matches Unity 6000.0.71f1 (`tests/projects/audionativedsp` `layout.*.spat_fixed2ch`):
    // `UnityAudioEffectDefinition::channels` is ignored and the plugin receives the full output
    // speaker layout channel count.
    if spat_dsp.process(
        &mut source.plugin_in[..len],
        &mut source.plugin_out[..len],
        frames as u32,
        ch as i32,
        ch as i32,
        block_t0,
        dsp_state_flags,
    ) {
        if ch == 1 {
            for f in 0..frames {
                let v = source.plugin_out[f];
                front[f * 2] = v;
                front[f * 2 + 1] = v;
            }
        } else if ch == 2 {
            front[..len].copy_from_slice(&source.plugin_out[..len]);
        } else {
            for f in 0..frames {
                let base = f * ch;
                front[f * 2] = source.plugin_out[base];
                front[f * 2 + 1] = source.plugin_out[base + 1];
                if let Some(lanes) = extra.as_deref_mut() {
                    for c in 2..ch {
                        lanes.set(c - 2, f, source.plugin_out[base + c]);
                    }
                }
            }
        }
    }
}

/// Writes the stereo graph's frames into interleaved frames of `out.len() / (stereo.len() / 2)`
/// channels: the front pair, then silent channels; a mono output (or a one-channel buffer)
/// takes the average of the pair. Unity 6000.0.71f1 leaves every other channel silent for
/// stereo clips in Quad, Surround, 5.1 and 7.1 (tests/projects/audiopitch layout controls).
pub(super) fn spread(stereo: &[f32], extra: Option<Extra<'_>>, out: &mut [f32], mono: bool) {
    let frames = stereo.len() / 2;
    if frames == 0 {
        return;
    }
    let channels = out.len() / frames;
    for (f, (pair, frame)) in stereo
        .chunks_exact(2)
        .zip(out.chunks_exact_mut(channels))
        .enumerate()
    {
        let (l, r) = (pair[0], pair[1]);
        if channels == 1 || mono {
            let m = (l + r) * 0.5;
            frame.fill(0.0);
            frame[0] = m;
            if channels > 1 {
                frame[1] = m;
            }
        } else {
            frame[0] = l;
            frame[1] = r;
            for (c, value) in frame.iter_mut().enumerate().skip(2) {
                *value = extra.map_or(0.0, |e| e.get(c - 2, f));
            }
        }
    }
}

/// Extra channel pairs beside a stereo block, read-only: pair `k`'s frames start at
/// `k * stride` (see [`Lanes`]).
#[derive(Clone, Copy)]
pub(super) struct Extra<'a> {
    pub(super) samples: &'a [f32],
    pub(super) stride: usize,
    /// The layout's channels beyond the front pair: wider outputs get silence.
    pub(super) channels: usize,
}

impl Extra<'_> {
    pub(super) fn get(&self, channel: usize, frame: usize) -> f32 {
        if channel >= self.channels {
            return 0.0;
        }
        self.samples[(channel / 2) * self.stride + frame * 2 + channel % 2]
    }
}
/// The most channels of any output layout (`Mode7point1`).
pub(crate) const MAX_OUTPUT_CHANNELS: usize = 8;
/// Pairs of channels beyond the front pair in the widest layout.
pub(crate) const MAX_EXTRA_PAIRS: usize = (MAX_OUTPUT_CHANNELS - 1) / 2;

/// The output channels beyond the front pair, as stereo pairs in layout order: channel
/// `2 + 2k` and `3 + 2k` interleaved in pair `k`, whose frames start at `k * stride + offset`.
/// The graph carries them beside the front pair through every stage.
pub(super) struct Lanes<'a> {
    pub(super) samples: &'a mut [f32],
    pub(super) stride: usize,
    pub(super) offset: usize,
    /// The layout's channels beyond the front pair (pairs may hold one unused slot).
    pub(super) channels: usize,
}

impl Lanes<'_> {
    pub(super) fn pairs(&mut self, frames: usize) -> [&mut [f32]; MAX_EXTRA_PAIRS] {
        let mut pairs = self.samples.chunks_mut(self.stride);
        let offset = self.offset;
        std::array::from_fn(|_| {
            pairs
                .next()
                .map_or(&mut [][..], |pair| &mut pair[offset..offset + frames * 2])
        })
    }
    pub(super) fn index(&self, channel: usize, frame: usize) -> usize {
        (channel / 2) * self.stride + self.offset + frame * 2 + channel % 2
    }
    /// Adds `value` to extra channel `channel` (layout channel `2 + channel`) at `frame`.
    pub(super) fn add(&mut self, channel: usize, frame: usize, value: f32) {
        let i = self.index(channel, frame);
        self.samples[i] += value;
    }
    pub(super) fn set(&mut self, channel: usize, frame: usize, value: f32) {
        let i = self.index(channel, frame);
        self.samples[i] = value;
    }
    pub(super) fn view(&self) -> Extra<'_> {
        Extra {
            samples: &self.samples[self.offset..],
            stride: self.stride,
            channels: self.channels,
        }
    }
    /// The same lanes `frames` frames later.
    pub(super) fn advanced(&mut self, frames: usize) -> Lanes<'_> {
        Lanes {
            samples: self.samples,
            stride: self.stride,
            offset: self.offset + frames * 2,
            channels: self.channels,
        }
    }
    /// Pair `pair`'s `frames` frames.
    pub(super) fn pair(&mut self, pair: usize, frames: usize) -> &mut [f32] {
        let start = pair * self.stride + self.offset;
        &mut self.samples[start..start + frames * 2]
    }
}

/// The inverse of [`spread`]: frames of `layout.len() / (stereo.len() / 2)` channels back onto
/// the two graph lanes. A mono layout feeds both lanes; wider layouts keep the front pair (the
/// graph carries no other channel).
pub(super) fn fold(layout: &[f32], stereo: &mut [f32], mut extra: Option<&mut Lanes<'_>>) {
    let frames = stereo.len() / 2;
    if frames == 0 {
        return;
    }
    let channels = layout.len() / frames;
    for (f, (frame, pair)) in layout
        .chunks_exact(channels)
        .zip(stereo.chunks_exact_mut(2))
        .enumerate()
    {
        pair[0] = frame[0];
        pair[1] = if channels == 1 { frame[0] } else { frame[1] };
        if let Some(lanes) = extra.as_deref_mut() {
            for (c, value) in frame.iter().enumerate().skip(2) {
                lanes.set(c - 2, f, *value);
            }
        }
    }
}

/// Calls an `OnAudioFilterRead` callback on stereo lanes with the output layout's `channels`,
/// as Unity 6000.0.71f1 does for source and listener scripts (tests/projects/audiopitch
/// `context_*_generator` and `context_*_listener`). `scratch` is sized once per layout.
pub(super) fn call_in_layout(
    cb: Callback,
    kind: i32,
    handle: u64,
    stereo: &mut [f32],
    extra: Option<&mut Lanes<'_>>,
    channels: usize,
    scratch: &mut Vec<f32>,
) {
    call_in_layout_arg(cb, kind, handle, stereo, extra, channels, scratch, 0);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn call_in_layout_arg(
    cb: Callback,
    kind: i32,
    handle: u64,
    stereo: &mut [f32],
    mut extra: Option<&mut Lanes<'_>>,
    channels: usize,
    scratch: &mut Vec<f32>,
    arg: i64,
) {
    let frames = stereo.len() / 2;
    if channels == 2 {
        invoke_callback(cb, kind, handle, stereo.as_mut_ptr(), frames as i32, 2, arg);
        return;
    }
    scratch.resize(frames * channels, 0.0);
    spread(
        stereo,
        extra.as_deref().map(Lanes::view),
        scratch,
        channels == 1,
    );
    invoke_callback(
        cb,
        kind,
        handle,
        scratch.as_mut_ptr(),
        frames as i32,
        channels as i32,
        arg,
    );
    fold(scratch, stereo, extra.as_deref_mut());
}

pub(super) fn listener_script_range(first: usize, end: usize) -> i64 {
    ((end as i64) << 32) | (first as i64 + 1)
}

impl Mixer {
    pub fn effect_get_float_buffer(
        &mut self,
        group_handle: u64,
        effect_id: &str,
        name: &str,
        out: &mut [f32],
    ) -> bool {
        if let Some(node) = self.group_nodes.get_mut(&group_handle)
            && let Some(effect) = node.effects.iter_mut().find(|e| e.spec.id == effect_id)
        {
            return effect.get_float_buffer(name, out);
        }
        false
    }

    /// The listener's components from the frame packet: an unchanged list keeps the chain and
    /// its state; a refused one (reported once) runs none.
    pub fn update_listener_filters(
        &mut self,
        filters: anyhow::Result<Vec<AudioFilterDescriptor>>,
        transitions: bool,
        surround: bool,
    ) {
        let _ = self.update_listener_filters_replacing(
            filters.map_err(|e| format!("{e:#}")),
            transitions,
            surround,
        );
    }

    /// Like [`Self::update_listener_filters`], returning any unused or displaced heap buffer so
    /// the real-time audio thread can retire it off-thread.
    pub(crate) fn update_listener_filters_replacing(
        &mut self,
        filters: Result<Vec<AudioFilterDescriptor>, String>,
        transitions: bool,
        surround: bool,
    ) -> Option<Result<Vec<AudioFilterDescriptor>, String>> {
        self.update_listener_filters_prepared(filters, transitions, surround, None, None)
    }

    /// Zero-allocation / zero-deallocation listener filter update using a pre-allocated
    /// [`PreparedFilterSet`] from the calling thread and retiring displaced DSP state to `retire`.
    pub(crate) fn update_listener_filters_prepared(
        &mut self,
        filters: Result<Vec<AudioFilterDescriptor>, String>,
        transitions: bool,
        surround: bool,
        prepared: Option<Box<PreparedFilterSet>>,
        retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
    ) -> Option<Result<Vec<AudioFilterDescriptor>, String>> {
        let filters = match filters {
            Ok(filters) => filters,
            Err(error) => {
                if let Some(prepared) = prepared {
                    retire_prepared_filter_set(prepared, retire);
                }
                if !self.listener_rejected {
                    tracing::error!("AudioListener filter components rejected: {error}");
                }
                self.listener_rejected = true;
                self.listener_filters.clear();
                let old_chain = std::mem::take(&mut self.listener_chain.filters);
                self.listener_chain.primed = false;
                let old_lanes = std::mem::take(&mut self.listener_lanes);
                if let Some(retire) = retire {
                    if old_chain.capacity() > 0 {
                        retire.push(crate::queue::RetiredPayload::FilterChain(old_chain));
                    }
                    if old_lanes.capacity() > 0 {
                        retire.push(crate::queue::RetiredPayload::FilterLanes(old_lanes));
                    }
                }
                return Some(Err(error));
            }
        };
        self.listener_rejected = false;
        if filters == self.listener_filters {
            if let Some(prepared) = prepared {
                retire_prepared_filter_set(prepared, retire);
            }
            return (filters.capacity() > 0).then_some(Ok(filters));
        }
        let rate = self.config.sample_rate;
        let buffer = self.config.buffer_size;
        let pairs = self.config.extra_pairs();
        let applied_prepared = if filters.is_empty() {
            if let Some(prep) = prepared {
                retire_prepared_filter_set(prep, retire);
            }
            let old_chain = std::mem::take(&mut self.listener_chain.filters);
            self.listener_chain.primed = false;
            let old_lanes = std::mem::take(&mut self.listener_lanes);
            if let Some(retire) = retire {
                if old_chain.capacity() > 0 {
                    retire.push(crate::queue::RetiredPayload::FilterChain(old_chain));
                }
                if old_lanes.capacity() > 0 {
                    retire.push(crate::queue::RetiredPayload::FilterLanes(old_lanes));
                }
            }
            true
        } else {
            match prepared {
                Some(mut prep)
                    if prep.config_rate == rate
                        && prep.config_buffer == buffer
                        && prep.extra_pairs == pairs =>
                {
                    let main_vec = std::mem::take(&mut prep.main_vec);
                    let res = self.listener_chain.apply_prepared(
                        &filters,
                        rate,
                        buffer,
                        transitions,
                        main_vec,
                        &mut prep.main_new,
                        &mut prep.spare_echo_histories,
                        retire,
                    );
                    if let Err(error) = res {
                        tracing::error!("AudioListener filter components dropped: {error:#}");
                        let old_chain = std::mem::take(&mut self.listener_chain.filters);
                        self.listener_chain.primed = false;
                        if let Some(retire) = retire
                            && old_chain.capacity() > 0
                        {
                            retire.push(crate::queue::RetiredPayload::FilterChain(old_chain));
                        }
                    }
                    if self.listener_lanes.len() != pairs {
                        let old_lanes = std::mem::replace(
                            &mut self.listener_lanes,
                            std::mem::take(&mut prep.lanes_outer),
                        );
                        if let Some(retire) = retire
                            && old_lanes.capacity() > 0
                        {
                            retire.push(crate::queue::RetiredPayload::FilterLanes(old_lanes));
                        }
                    }
                    let mut lane_failed = false;
                    for (i, lane) in self.listener_lanes.iter_mut().enumerate() {
                        let lane_vec = prep
                            .lane_vecs
                            .get_mut(i)
                            .map(std::mem::take)
                            .unwrap_or_default();
                        let lane_new = prep
                            .lane_new
                            .get_mut(i)
                            .map(|v| v as &mut Vec<SourceFilter>);
                        let lane_spares = prep
                            .lane_spare_echo_histories
                            .get_mut(i)
                            .map(|v| v as &mut Vec<(u64, Vec<[i16; 2]>)>);
                        let mut empty_new = Vec::new();
                        let mut empty_spares = Vec::new();
                        if lane
                            .apply_prepared(
                                &filters,
                                rate,
                                buffer,
                                transitions,
                                lane_vec,
                                lane_new.unwrap_or(&mut empty_new),
                                lane_spares.unwrap_or(&mut empty_spares),
                                retire,
                            )
                            .is_err()
                        {
                            lane_failed = true;
                            break;
                        }
                    }
                    if lane_failed {
                        let old_lanes = std::mem::take(&mut self.listener_lanes);
                        if let Some(retire) = retire
                            && old_lanes.capacity() > 0
                        {
                            retire.push(crate::queue::RetiredPayload::FilterLanes(old_lanes));
                        }
                    }
                    retire_prepared_filter_set(prep, retire);
                    true
                }
                Some(prep) => {
                    retire_prepared_filter_set(prep, retire);
                    false
                }
                None => false,
            }
        };
        if !applied_prepared {
            if let Err(error) = FilterChain::validate(&filters, rate, buffer).and_then(|()| {
                self.listener_chain
                    .apply(&filters, rate, buffer, transitions)
            }) {
                tracing::error!("AudioListener filter components dropped: {error:#}");
                self.listener_chain = FilterChain::default();
            }
            let failed = self
                .listener_lanes
                .iter_mut()
                .any(|lane| lane.apply(&filters, rate, buffer, transitions).is_err());
            if failed {
                self.listener_lanes.clear();
            }
            if sync_lanes(
                &mut self.listener_lanes,
                &self.listener_chain,
                pairs,
                &self.config,
            )
            .is_err()
            {
                self.listener_lanes.clear();
            }
        }
        configure_chains(
            &mut self.listener_chain,
            &mut self.listener_lanes,
            &self.config,
            surround,
        );
        let displaced = std::mem::replace(&mut self.listener_filters, filters);
        for filter in &mut self.listener_filters {
            filter.stage &= !filter_stage::HISTORY_COMMANDS;
        }
        (displaced.capacity() > 0).then_some(Ok(displaced))
    }

    /// The reverb zones from the frame packet: none (kind 0) removes the zone reverb; the same
    /// `id` keeps its histories and retunes it when its parameters changed.
    pub fn update_zone(&mut self, d: &AudioFilterDescriptor, measured_startup: bool) {
        self.update_zone_prepared(d, measured_startup, None, None);
    }

    /// Like [`Self::update_zone`], installing a caller-preallocated [`ZoneReverb`] and retiring
    /// any displaced or unused [`ZoneReverb`] off the real-time audio thread.
    pub(crate) fn update_zone_prepared(
        &mut self,
        d: &AudioFilterDescriptor,
        measured_startup: bool,
        prepared: Option<Box<ZoneReverb>>,
        retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
    ) {
        let retire_zone = |zone: Option<Box<ZoneReverb>>| {
            if let (Some(retire), Some(zone)) = (retire, zone) {
                retire.push(crate::queue::RetiredPayload::ZoneReverb(zone));
            }
        };
        if d.kind != filter_kind::REVERB {
            retire_zone(prepared);
            retire_zone(self.zone.take());
            return;
        }
        for source in self.sources.values() {
            say_plugin_zone_send(source);
        }
        if !d.reverb.iter().all(|v| v.is_finite()) {
            retire_zone(prepared);
            if self.zone_rejected != Some(d.id) {
                tracing::error!(
                    "AudioReverbZone parameters must be finite; the reverb zones are silent"
                );
            }
            self.zone_rejected = Some(d.id);
            retire_zone(self.zone.take());
            return;
        }
        self.zone_rejected = None;
        let spec = sfx_spec(&d.reverb);
        let rate = self.config.sample_rate;
        let buffer = self.config.buffer_size.max(1);
        if let Some(zone) = &mut self.zone
            && zone.id == d.id
            && zone.measured_startup == measured_startup
            && zone.reverb.configuration() == (rate, buffer)
        {
            retire_zone(prepared);
            if zone.spec != spec {
                if measured_startup {
                    zone.reverb.tune(&spec);
                } else {
                    zone.reverb.tune_immediate(&spec);
                }
                zone.spec = spec;
            }
            return;
        }
        let next_zone = match prepared {
            Some(mut zone)
                if zone.id == d.id
                    && zone.measured_startup == measured_startup
                    && zone.reverb.configuration() == (rate, buffer) =>
            {
                if zone.spec != spec {
                    if measured_startup {
                        zone.reverb.tune(&spec);
                    } else {
                        zone.reverb.tune_immediate(&spec);
                    }
                    zone.spec = spec;
                }
                Some(zone)
            }
            other => {
                retire_zone(other);
                prepare_zone_reverb(d, rate, self.config.buffer_size, measured_startup)
            }
        };
        let old = std::mem::replace(&mut self.zone, next_zone);
        retire_zone(old);
    }

    pub(crate) fn output_data_from_ring(
        ring: &SharedRing,
        channel: usize,
        out: &mut [f32],
        window: i32,
    ) {
        if window < 0 {
            ring.latest(channel, out);
        } else {
            let mut signal = vec![0.0; out.len() * 2];
            ring.latest(channel, &mut signal);
            fft::spectrum(&signal, window, out);
        }
    }

    /// The latest output of a source (0: the listener's mix) for `channel`: samples, or with
    /// `window >= 0` (`FFTWindow`) the spectrum. False when the source is unknown.
    pub fn output_data(
        &mut self,
        handle: u64,
        channel: usize,
        out: &mut [f32],
        window: i32,
    ) -> bool {
        let ring = if handle == 0 {
            self.listener_output_wanted.store(true, Ordering::Release);
            &self.listener_output
        } else {
            let Some(source) = self.sources.get_mut(&handle) else {
                return false;
            };
            source.output.get_or_insert_with(SharedRing::new)
        };
        Self::output_data_from_ring(ring, channel, out, window);
        true
    }

    // ------------------------------------------------------------------ rendering

    pub fn capture(
        &mut self,
        length: usize,
        sinks: Vec<capture::SinkRequest>,
    ) -> anyhow::Result<capture::Output> {
        anyhow::ensure!(
            length <= capture::MAX_SAMPLES,
            "invalid AudioRenderer buffer length"
        );
        for request in &sinks {
            anyhow::ensure!(
                request.length == length,
                "AudioRenderer sink buffer length must match output"
            );
            anyhow::ensure!(
                self.group_nodes.contains_key(&request.handle),
                "unknown AudioRenderer mixer group"
            );
        }
        // Buffers hold the output layout's channels; the graph renders the front pair.
        let channels = self.config.output_channels();
        let buffer = self.config.buffer_size.max(1) as usize;
        let frames = length / (buffer * channels) * buffer;
        for request in sinks {
            self.capture_sinks.insert(
                request.handle,
                capture::Sink {
                    request,
                    samples: Vec::with_capacity(frames * channels),
                },
            );
        }
        let discarded = self.discard_output;
        self.discard_output = false;
        // Native AudioRenderer advances and writes whole DSP buffers; any partial suffix is left
        // untouched in the caller's NativeArray, including buffers shorter than one DSP block.
        let mut samples = vec![0.0; frames * channels];
        // Preserve the internal DSP chunks and their arithmetic. Native capture delivers the
        // listener at the configured DSP-buffer boundary, as the submission profile records.
        // This renders no extra samples and leaves partial caller buffers untouched.
        for block in samples.chunks_mut(buffer * channels) {
            self.render_capture_block(block);
        }
        self.discard_output = discarded;
        for value in &mut samples {
            *value = capture::pcm16(*value);
        }
        let mut sinks: Vec<_> = self
            .capture_sinks
            .drain()
            .map(|(handle, sink)| capture::SinkOutput {
                handle,
                samples: sink.samples,
            })
            .collect();
        sinks.sort_by_key(|s| s.handle);
        Ok(capture::Output {
            ok: true,
            samples,
            sinks,
        })
    }

    /// Prepares callback arrays and source scratch on the control thread before closing output.
    pub fn prepare_capture_block(&mut self, token: u64) -> anyhow::Result<()> {
        let frames = self.config.buffer_size.max(1) as usize;
        let samples = frames * 2;
        let prepare = |count: usize| -> anyhow::Result<()> {
            if count > 0
                && let Some(cb) = self.callback
            {
                let mut ready = 0.0;
                invoke_callback(
                    cb,
                    callback::PREPARE_RENDER_BUFFER,
                    token,
                    &mut ready,
                    count as i32,
                    1,
                    0,
                );
                anyhow::ensure!(
                    ready == 1.0,
                    "managed audio callback buffer preparation failed"
                );
            }
            Ok(())
        };
        prepare(samples)?;
        prepare(frames.min(BLOCK) * 2)?;
        prepare((frames % BLOCK) * 2)?;
        // Scripts receive the output layout's channels (see `call_in_layout`).
        let channels = self.config.output_channels();
        if channels != 2 {
            prepare(frames * channels)?;
            prepare(frames.min(BLOCK) * channels)?;
            prepare((frames % BLOCK) * channels)?;
        }
        for source in self.sources.values_mut() {
            if source.params.has(source_flags::FILTER) {
                source
                    .filtered
                    .try_reserve(samples.saturating_sub(source.filtered.len()))?;
                let layout = frames * channels;
                source
                    .layout_scratch
                    .try_reserve(layout.saturating_sub(source.layout_scratch.len()))?;
                if source.filter_only() {
                    source
                        .generator
                        .current
                        .try_reserve(layout.saturating_sub(source.generator.current.len()))?;
                    source
                        .generator
                        .next
                        .try_reserve(layout.saturating_sub(source.generator.next.len()))?;
                }
            }
            source.completed_shots.try_reserve(source.one_shots.len())?;
            let pitch = PlaybackPitch {
                source: source.params.pitch,
                group: self
                    .groups
                    .get(&source.params.group)
                    .map_or(1.0, |group| group.pitch),
                doppler: source_spatial(&source.params, &self.listener, self.config, None).pitch,
            };
            for voice in source.main.iter_mut().chain(&mut source.one_shots) {
                if let Some(stream) = &mut voice.stream
                    && !stream.is_compressed()
                {
                    let clip_info = {
                        let store = self.clip_store.read().unwrap_or_else(|e| e.into_inner());
                        store
                            .clips
                            .get(&voice.clip)
                            .map(|c| (c.channels, c.frames, c.rate, c.disallows_negative_pitch))
                    };
                    if let Some((clip_channels, clip_frames, clip_rate, disallows_negative_pitch)) =
                        clip_info
                    {
                        let channels = clip_channels.max(1);
                        let voice_pitch = PlaybackPitch {
                            source: if self.output_rules.stream_completion
                                && disallows_negative_pitch
                                && pitch.source < 0.0
                            {
                                0.0
                            } else {
                                pitch.source
                            },
                            ..pitch
                        };
                        let step = voice_pitch.step(
                            clip_rate,
                            self.config.sample_rate.max(1),
                            false,
                            false,
                        );
                        // Reserve the furthest read plus one complete read-ahead chunk. Trimming
                        // can only reduce this bound; preparation performs no PCM reads.
                        let retained = (voice.position - stream.base as f64).max(0.0);
                        let needed_frames = ((retained + frames as f64 * step.abs()).ceil()
                            + STREAM_CHUNK as f64
                            + 2.0) as usize;
                        let needed = needed_frames as f64 * channels as f64;
                        anyhow::ensure!(
                            needed.is_finite() && needed <= capture::MAX_SAMPLES as f64,
                            "closing streamed output exceeds the supported allocation limit"
                        );
                        stream.prepare_ring(needed_frames, channels)?;
                        prepare(STREAM_CHUNK.min(clip_frames).max(1) * channels)?;
                        prepare((clip_frames % STREAM_CHUNK) * channels)?;
                        prepare(
                            (clip_frames.saturating_sub(stream.cursor) % STREAM_CHUNK) * channels,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn capture_buffer_scope(&self, token: u64, enter: bool) {
        if let Some(cb) = self.callback {
            invoke_callback(
                cb,
                callback::RENDER_BUFFER_SCOPE,
                token,
                std::ptr::null_mut(),
                0,
                0,
                i64::from(enter),
            );
        }
    }

    pub fn release_capture_buffers(&self, token: u64) {
        if let Some(cb) = self.callback {
            invoke_callback(
                cb,
                callback::RELEASE_RENDER_BUFFERS,
                token,
                std::ptr::null_mut(),
                0,
                0,
                0,
            );
        }
    }

    // Walk each component and script once, preserving Inspector order across DSP boundaries.
    pub(super) fn listener_pipeline(&mut self, mut apply: impl FnMut(&mut Self, ListenerStep)) {
        let mut first = 0;
        let mut script = 0;
        while first < self.listener_chain.filters.len() {
            let stage = self.listener_chain.filters[first].stage;
            let before = filter_stage::preceding_scripts(stage);
            if before > script {
                apply(self, ListenerStep::Scripts(script..before));
            }
            let mut end = first + 1;
            while end < self.listener_chain.filters.len()
                && self.listener_chain.filters[end].stage == stage
            {
                end += 1;
            }
            apply(self, ListenerStep::Components(first..end));
            first = end;
            script = before;
        }
        apply(self, ListenerStep::Scripts(script..i32::MAX as usize));
    }

    pub(super) fn capture_listener_pipeline(&mut self, block: &mut [f32]) {
        let channels = self.config.output_channels();
        self.listener_pipeline(|mixer, step| match step {
            ListenerStep::Scripts(range) => {
                if let Some(callback) = mixer.callback {
                    invoke_callback(
                        callback,
                        callback::LISTENER_FILTER,
                        mixer.listener_plan,
                        block.as_mut_ptr(),
                        (block.len() / channels) as i32,
                        channels as i32,
                        listener_script_range(range.start, range.end),
                    );
                }
            }
            ListenerStep::Components(range) => {
                for chunk in block.chunks_mut(BLOCK * channels) {
                    let frames = chunk.len() / channels;
                    let mut lanes = Lanes {
                        samples: &mut mixer.mix_extra,
                        stride: BLOCK * 2,
                        offset: 0,
                        channels: channels.saturating_sub(2),
                    };
                    fold(
                        chunk,
                        &mut mixer.mix[..frames * 2],
                        (channels > 2).then_some(&mut lanes),
                    );
                    mixer.listener_chain.process_range_layout(
                        &mut mixer.listener_lanes,
                        &mut mixer.mix[..frames * 2],
                        (channels > 2).then_some(&mut lanes),
                        range.clone(),
                        None,
                        false,
                    );
                    spread(
                        &mixer.mix[..frames * 2],
                        (channels > 2).then(|| lanes.view()),
                        chunk,
                        channels == 1,
                    );
                }
            }
        });
    }

    pub(super) fn live_listener_pipeline(&mut self, frames: usize) {
        let channels = self.config.output_channels();
        self.listener_pipeline(|mixer, step| {
            let mut lanes = Lanes {
                samples: &mut mixer.mix_extra,
                stride: BLOCK * 2,
                offset: 0,
                channels: channels.saturating_sub(2),
            };
            match step {
                ListenerStep::Scripts(range) => {
                    if let Some(callback) = mixer.callback {
                        call_in_layout_arg(
                            callback,
                            callback::LISTENER_FILTER,
                            mixer.listener_plan,
                            &mut mixer.mix[..frames * 2],
                            (channels > 2).then_some(&mut lanes),
                            channels,
                            &mut mixer.listener_layout,
                            listener_script_range(range.start, range.end),
                        );
                    }
                }
                ListenerStep::Components(range) => mixer.listener_chain.process_range_layout(
                    &mut mixer.listener_lanes,
                    &mut mixer.mix[..frames * 2],
                    (channels > 2).then_some(&mut lanes),
                    range,
                    None,
                    false,
                ),
            }
        });
    }

    /// Processes one complete offline output block in the output layout's channels, including
    /// the listener's borrowed buffer: its scripts see, and may write, every channel.
    pub fn render_capture_block(&mut self, block: &mut [f32]) {
        let channels = self.config.output_channels();
        assert!(
            block.len() <= self.capture_listener_return.len(),
            "offline block exceeds its prepared DSP period"
        );
        self.capture_listener_return[..block.len()].fill(0.0);
        self.capture_listener_return_used = false;
        self.capture_listener_batch = true;
        self.render(block, channels);
        if self.listener_chain_measured
            && self.listener_filter
            && self.has_listener
            && !self.listener_chain.filters.is_empty()
        {
            self.capture_listener_pipeline(block);
        } else {
            if self.listener_filter
                && self.has_listener
                && let Some(cb) = self.callback
            {
                invoke_callback(
                    cb,
                    callback::LISTENER_FILTER,
                    self.listener_plan,
                    block.as_mut_ptr(),
                    (block.len() / channels) as i32,
                    channels as i32,
                    0,
                );
            }
        }
        if self.capture_listener_return_used {
            for (sample, value) in block.iter_mut().zip(&self.capture_listener_return) {
                *sample += *value;
            }
        }
        // The output ring keeps the stereo lanes; the mixing buffer is free between blocks.
        for chunk in block.chunks(BLOCK * channels) {
            let frames = chunk.len() / channels;
            fold(chunk, &mut self.mix[..frames * 2], None);
            self.push_ring(&self.listener_output, &self.mix[..frames * 2]);
        }
        self.capture_listener_batch = false;
    }

    pub(super) fn process_zone_return(&mut self, n: usize, pairs: usize) {
        if let Some(zone) = &mut self.zone {
            let input = &mut self.zone_input[..n * 2];
            if self.surround_effects && (pairs > 0 || self.config.output_channels() == 1) {
                let mut lanes = Lanes {
                    samples: &mut self.zone_extra,
                    stride: BLOCK * 2,
                    offset: 0,
                    channels: self.config.output_channels().saturating_sub(2),
                };
                let mut blocks = lanes.pairs(n);
                zone.reverb.process_linked(
                    input,
                    &mut blocks[..pairs],
                    self.config.output_channels(),
                );
            } else {
                zone.reverb.process(input);
            }
        }
    }

    pub(super) fn add_zone_return(&mut self, n: usize, pairs: usize) {
        self.process_zone_return(n, pairs);
        sum_listener_return(
            &mut self.mix,
            &mut self.mix_extra,
            &self.zone_input,
            &self.zone_extra,
            n,
            pairs,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_listener_block(
        &mut self,
        n: usize,
        pairs: usize,
        has_listener: bool,
        listener_components: bool,
        script_active: bool,
        measured_script_route: bool,
        measured_listener_pipeline: bool,
        zone_on: bool,
        listener_bypass_used: bool,
    ) -> DeferredListenerReturn {
        let config = self.config;
        let callback = self.callback;
        // The measured return joins after listener components and scripts (audiopitch listener-scripts).
        // Other profiles retain the previous placement until their graph is measured.
        let zone_after_listener = self.zone.as_ref().is_some_and(|zone| zone.measured_startup);
        if zone_on && !zone_after_listener {
            self.add_zone_return(n, pairs);
        }
        if listener_components && !measured_listener_pipeline {
            if has_listener {
                let mut lanes = Lanes {
                    samples: &mut self.mix_extra,
                    stride: BLOCK * 2,
                    offset: 0,
                    channels: self.config.output_channels().saturating_sub(2),
                };
                self.listener_chain.process_layout(
                    &mut self.listener_lanes,
                    &mut self.mix[..n * 2],
                    (pairs > 0).then_some(&mut lanes),
                    None,
                    false,
                    false,
                );
            }
        }
        if listener_components && !measured_script_route {
            sum_listener_return(
                &mut self.mix,
                &mut self.mix_extra,
                &self.listener_bypass,
                &self.listener_bypass_extra,
                n,
                pairs,
            );
        }
        if self.listener_filter
            && !self.capture_listener_batch
            && has_listener
            && let Some(cb) = callback
        {
            if measured_listener_pipeline {
                self.live_listener_pipeline(n);
            } else {
                let mut extra = (pairs > 0).then(|| Lanes {
                    samples: &mut self.mix_extra[..],
                    stride: BLOCK * 2,
                    offset: 0,
                    channels: config.output_channels() - 2,
                });
                call_in_layout(
                    cb,
                    callback::LISTENER_FILTER,
                    self.listener_plan,
                    &mut self.mix[..n * 2],
                    extra.as_mut(),
                    config.output_channels(),
                    &mut self.listener_layout,
                );
            }
        }
        let deferred = DeferredListenerReturn {
            bypass: measured_script_route && listener_bypass_used && self.capture_listener_batch,
            zone: zone_on && zone_after_listener && script_active && self.capture_listener_batch,
        };
        if measured_script_route && listener_bypass_used && !deferred.bypass {
            sum_listener_return(
                &mut self.mix,
                &mut self.mix_extra,
                &self.listener_bypass,
                &self.listener_bypass_extra,
                n,
                pairs,
            );
        }
        if zone_on && zone_after_listener {
            if deferred.zone {
                self.process_zone_return(n, pairs);
            } else {
                self.add_zone_return(n, pairs);
            }
        }
        if !self.capture_listener_batch {
            self.push_ring(&self.listener_output, &self.mix[..n * 2]);
        }
        deferred
    }
}
