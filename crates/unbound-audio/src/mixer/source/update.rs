use super::super::*;

impl Mixer {
    pub fn update_source(&mut self, handle: u64, params: SourceParams) -> i32 {
        self.update_source_replacing(handle, params).0
    }

    /// Updates a source and returns any replaced [`SourceParams`] whose heap allocations the
    /// real-time audio thread should retire off-thread instead of dropping inline.
    pub(crate) fn update_source_replacing(
        &mut self,
        handle: u64,
        params: SourceParams,
    ) -> (i32, Option<SourceParams>) {
        self.update_source_prepared(handle, params, None, None)
    }

    /// Zero-allocation / zero-deallocation source update for the real-time audio thread:
    /// installs caller-prepared filter DSP objects, plugin instances, and scratch buffers, and
    /// retires displaced or unused heap payloads to `retire`.
    pub(crate) fn update_source_prepared(
        &mut self,
        handle: u64,
        mut params: SourceParams,
        mut prepared: Option<Box<PreparedSourceResources>>,
        retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
    ) -> (i32, Option<SourceParams>) {
        let rate = self.config.sample_rate;
        let buffer = self.config.buffer_size;
        let pairs = self.config.extra_pairs();
        let config = self.config;
        let active_spat_def = self.plugins.active_spatializer();
        let active_spat_id = active_spat_def
            .as_ref()
            .map(|def| std::sync::Arc::as_ptr(def) as usize);
        let len_before = self.sources.len();
        let source = match self.sources.entry(handle) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let target_len = len_before + 1;
                self.voice_priority
                    .reserve(target_len.saturating_sub(self.voice_priority.len()));
                self.render_active_sources
                    .reserve(target_len.saturating_sub(self.render_active_sources.len()));
                entry.insert(Source::default())
            }
        };
        source.state_may_have_changed = true;
        if let Some(prep) = prepared.as_deref_mut() {
            source.install_prepared_buffers(prep, &config, retire);
        }
        if params.has(source_flags::FILTER) || !params.filters.is_empty() {
            let bypass_len = config.buffer_size.max(BLOCK as u32) as usize * 2;
            if source.bypass_dry.len() < bypass_len {
                source.bypass_dry.resize(bypass_len, 0.0);
            }
            source.reserve_buffers(&config);
        }
        if params.has(source_flags::KEEP_OUTPUT) && source.output.is_none() {
            source.output = Some(SharedRing::new());
        }
        // A refused chain leaves the previous, valid one (and its state) in place; the rest of
        // the packet still applies. Swap instead of cloning so the rejected Vec is retired with
        // `old_params` off the real-time audio thread with zero RT allocation/deallocation.
        if let Some(error) = params.filters_rejected.take() {
            tracing::error!("AudioSource {handle}: filter components rejected: {error}");
            std::mem::swap(&mut params.filters, &mut source.params.filters);
        } else if params.filters != source.params.filters {
            if let Err(error) = FilterChain::validate(&params.filters, rate, buffer) {
                tracing::error!("AudioSource {handle}: filter components rejected: {error:#}");
                std::mem::swap(&mut params.filters, &mut source.params.filters);
            } else {
                let transitions = params.has(source_flags::EFFECT_TRANSITIONS);
                let mut applied_prepared = false;
                if params.filters.is_empty() {
                    let old_chain = std::mem::take(&mut source.chain.filters);
                    source.chain.primed = false;
                    let old_lanes = std::mem::take(&mut source.lanes);
                    if let Some(retire) = retire {
                        if old_chain.capacity() > 0 {
                            retire.push(crate::queue::RetiredPayload::FilterChain(old_chain));
                        }
                        if old_lanes.capacity() > 0 {
                            retire.push(crate::queue::RetiredPayload::FilterLanes(old_lanes));
                        }
                    }
                    applied_prepared = true;
                } else if let Some(prep) = prepared.as_deref_mut()
                    && let Some(mut fprep) = prep.filters.take()
                {
                    if fprep.config_rate == rate
                        && fprep.config_buffer == buffer
                        && fprep.extra_pairs == pairs
                    {
                        let main_vec = std::mem::take(&mut fprep.main_vec);
                        if let Err(error) = source.chain.apply_prepared(
                            &params.filters,
                            rate,
                            buffer,
                            transitions,
                            main_vec,
                            &mut fprep.main_new,
                            &mut fprep.spare_echo_histories,
                            retire,
                        ) {
                            tracing::error!(
                                "AudioSource {handle}: filter components dropped: {error:#}"
                            );
                            params.filters = Vec::new();
                        } else {
                            if source.lanes.len() != pairs {
                                let old_lanes = std::mem::replace(
                                    &mut source.lanes,
                                    std::mem::take(&mut fprep.lanes_outer),
                                );
                                if let Some(retire) = retire
                                    && old_lanes.capacity() > 0
                                {
                                    retire
                                        .push(crate::queue::RetiredPayload::FilterLanes(old_lanes));
                                }
                            }
                            let mut failed = false;
                            for (i, lane) in source.lanes.iter_mut().enumerate() {
                                let lane_vec = fprep
                                    .lane_vecs
                                    .get_mut(i)
                                    .map(std::mem::take)
                                    .unwrap_or_default();
                                let mut empty_new = Vec::new();
                                let mut empty_spares = Vec::new();
                                let lane_new = fprep.lane_new.get_mut(i).unwrap_or(&mut empty_new);
                                let lane_spares = fprep
                                    .lane_spare_echo_histories
                                    .get_mut(i)
                                    .unwrap_or(&mut empty_spares);
                                if lane
                                    .apply_prepared(
                                        &params.filters,
                                        rate,
                                        buffer,
                                        transitions,
                                        lane_vec,
                                        lane_new,
                                        lane_spares,
                                        retire,
                                    )
                                    .is_err()
                                {
                                    failed = true;
                                    break;
                                }
                            }
                            if failed {
                                let old_lanes = std::mem::take(&mut source.lanes);
                                if let Some(retire) = retire
                                    && old_lanes.capacity() > 0
                                {
                                    retire
                                        .push(crate::queue::RetiredPayload::FilterLanes(old_lanes));
                                }
                            }
                        }
                        applied_prepared = true;
                    }
                    // Put remaining unused fields back into `prep.filters` so retiring `prepared`
                    // drops them off the audio thread without an extra Box allocation.
                    prep.filters = Some(fprep);
                }
                if !applied_prepared {
                    if let Err(error) =
                        source
                            .chain
                            .apply(&params.filters, rate, buffer, transitions)
                    {
                        tracing::error!(
                            "AudioSource {handle}: filter components dropped: {error:#}"
                        );
                        params.filters = Vec::new();
                    } else {
                        // The extra channel pairs take the same components, each keeping its
                        // state; a pair that cannot rebuilds every pair from the front chain.
                        let failed = source.lanes.iter_mut().any(|lane| {
                            lane.apply(&params.filters, rate, buffer, transitions)
                                .is_err()
                        });
                        if failed {
                            source.lanes.clear();
                        }
                    }
                }
            }
        }
        if let Err(error) = sync_lanes(&mut source.lanes, &source.chain, pairs, &config) {
            tracing::error!("AudioSource {handle}: surround components dropped: {error:#}");
            let old_lanes = std::mem::take(&mut source.lanes);
            if let Some(retire) = retire
                && old_lanes.capacity() > 0
            {
                retire.push(crate::queue::RetiredPayload::FilterLanes(old_lanes));
            }
        }
        configure_chains(
            &mut source.chain,
            &mut source.lanes,
            &config,
            params.has(source_flags::SURROUND_EFFECTS),
        );
        let previous_params = std::mem::replace(&mut source.params, params);
        // Check `.capacity() > 0` rather than `!.is_empty()` so empty-with-capacity Vecs are
        // retired off-thread instead of deallocating on the real-time audio thread.
        let retired_params = (previous_params.filters.capacity() > 0
            || previous_params.rolloff_curve.capacity() > 0
            || previous_params.spatial_blend_curve.capacity() > 0
            || previous_params.spread_curve.capacity() > 0
            || previous_params.filters_rejected.is_some())
        .then_some(previous_params);
        source.cached_spatial_epoch = 0;
        if source.params.has(source_flags::SPATIALIZE) {
            if source.spatializer_dsp.is_none()
                && let Some(prep) = prepared.as_deref_mut()
                && let Some((inst, id)) = prep.spatializer.take()
            {
                if active_spat_id == Some(id) && source.spatializer_failed != Some(id) {
                    source.spatializer_dsp = Some(inst);
                } else {
                    prep.spatializer = Some((inst, id));
                }
            }
            source.attach_spatializer(active_spat_def, &config);
            say_generator_spatializer(source);
        } else {
            if let Some(old_dsp) = source.spatializer_dsp.take()
                && let Some(retire) = retire
            {
                retire.push(crate::queue::RetiredPayload::Plugin(old_dsp));
            }
            source.spatializer_failed = None;
            if !source.params.has(source_flags::FILTER) && source.ambisonic_dsp.is_none() {
                source.filtered.clear();
                source.filtered_offset = 0;
            }
        }
        if let Some(prep) = prepared
            && let Some(retire) = retire
        {
            retire.push(crate::queue::RetiredPayload::PreparedSource(prep));
        }
        if self.zone.is_some() {
            say_plugin_zone_send(source);
        }
        let has_active_ambi = self.plugins.active_ambisonic().is_some();
        let mode = InputMode::of(
            &source.params,
            self.output_rules.multichannel_voices,
            self.config.speaker_mode,
        );
        let rejects = |clip: Option<&Clip>| {
            if has_active_ambi && clip.is_some_and(|c| c.ambisonic) {
                false
            } else {
                mode.rejects(clip)
            }
        };
        let mut rejected = std::mem::take(&mut source.input_rejected);
        if !self.defer_stream_completion_callbacks {
            self.completed_stream_tokens.clear();
        }
        if mode != InputMode::Legacy
            && (source.main.is_some() || !source.one_shots.is_empty())
            && let Some(store) = read_clip_store_guard(&self.clip_store, self.rt_nonblocking)
            && store.multichannel_clips > 0
        {
            if source
                .main
                .as_ref()
                .is_some_and(|voice| rejects(store.clips.get(&voice.clip)))
            {
                if let Some(mut main) = source.main.take() {
                    if main.stream_token != 0 {
                        self.tracked_stream_tokens = self.tracked_stream_tokens.saturating_sub(1);
                        self.completed_stream_tokens
                            .push((handle, main.stream_token));
                    }
                    if let Some(stream) = main.stream.take() {
                        stream.mark_closed();
                        if let Some(retire) = retire {
                            retire.push(crate::queue::RetiredPayload::Stream(stream));
                        }
                    }
                }
                source.pending_position = 0.0;
                source.saved_seek_position = 0.0;
                if let Some(cm) = source.completed_main.take()
                    && !cm.stream_released
                    && cm.stream_token != 0
                {
                    self.tracked_stream_tokens = self.tracked_stream_tokens.saturating_sub(1);
                }
                rejected = true;
            }
            source.one_shots.retain_mut(|voice| {
                let keep = !rejects(store.clips.get(&voice.clip));
                if !keep {
                    rejected = true;
                    if voice.stream_token != 0 {
                        self.tracked_stream_tokens = self.tracked_stream_tokens.saturating_sub(1);
                        self.completed_stream_tokens
                            .push((handle, voice.stream_token));
                    }
                    if let Some(stream) = voice.stream.take() {
                        stream.mark_closed();
                        if let Some(retire) = retire {
                            retire.push(crate::queue::RetiredPayload::Stream(stream));
                        }
                    }
                }
                keep
            });
        }
        if !self.defer_stream_completion_callbacks
            && let Some(cb) = self.callback
        {
            for &(src, token) in &self.completed_stream_tokens {
                invoke_callback(
                    cb,
                    callback::STREAM_VOICE_COMPLETED,
                    src,
                    std::ptr::null_mut(),
                    0,
                    0,
                    token as i64,
                );
            }
        }
        (if rejected { INPUT_UNSUPPORTED } else { 0 }, retired_params)
    }
}
