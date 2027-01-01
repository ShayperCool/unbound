use super::super::*;

impl Mixer {
    /// Numeric admission failure for the managed control path; no audio-thread diagnostics.
    pub fn command_error(&self, handle: u64, command: &AudioSourceCommand) -> i32 {
        let source = self.sources.get(&handle);
        let default = SourceParams::default();
        let params = source.map_or(&default, |source| &source.params);
        let mode = InputMode::of(
            params,
            self.output_rules.multichannel_voices,
            self.config.speaker_mode,
        );
        let has_active_ambi = self.plugins.active_ambisonic().is_some();
        let Some(store) = read_clip_store_guard(&self.clip_store, self.rt_nonblocking) else {
            return 0;
        };
        let rejects = |handle| {
            let clip = store.clips.get(&handle);
            if has_active_ambi && clip.is_some_and(|c| c.ambisonic) {
                false
            } else {
                mode.rejects(clip)
            }
        };
        let rejected = match command.kind {
            command::PLAY => rejects(params.clip),
            command::PLAY_ONE_SHOT => rejects(command.clip),
            command::UNPAUSE => source.is_some_and(|source| {
                source
                    .main
                    .iter()
                    .chain(&source.one_shots)
                    .any(|voice| rejects(voice.clip))
            }),
            _ => false,
        };
        if rejected { INPUT_UNSUPPORTED } else { 0 }
    }

    /// Reports admission before a later render can change the source's voice counts.
    pub fn command(&mut self, handle: u64, cmd: &AudioSourceCommand) -> bool {
        self.command_prepared(handle, cmd, None, None, None, None, None, None)
    }

    /// Zero-allocation / zero-deallocation variant of [`Self::command`] for the real-time audio
    /// thread: consumes caller-prepared stream ring buffer, plugin instances, and scratch buffers,
    /// and retires any displaced or unused heap payloads to `retire`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn command_prepared(
        &mut self,
        handle: u64,
        cmd: &AudioSourceCommand,
        caller_clip_meta: Option<crate::queue::ClipCommandMeta>,
        mut prepared_stream: Option<Box<StreamState>>,
        mut prepared_spatializer: Option<(PluginInstance, usize)>,
        mut prepared_ambisonic: Option<(PluginInstance, usize)>,
        mut prepared_buffers: Option<Box<PreparedSourceResources>>,
        retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
    ) -> bool {
        let retire_unused =
            |stream: Option<Box<StreamState>>,
             spat: Option<(PluginInstance, usize)>,
             ambi: Option<(PluginInstance, usize)>,
             bufs: Option<Box<PreparedSourceResources>>| {
                if let Some(s) = stream {
                    s.mark_closed();
                    if let Some(retire) = retire {
                        retire.push(crate::queue::RetiredPayload::Stream(s));
                    }
                }
                if let Some(retire) = retire {
                    if let Some((p, _)) = spat {
                        retire.push(crate::queue::RetiredPayload::Plugin(p));
                    }
                    if let Some((p, _)) = ambi {
                        retire.push(crate::queue::RetiredPayload::Plugin(p));
                    }
                    if let Some(b) = bufs {
                        retire.push(crate::queue::RetiredPayload::PreparedSource(b));
                    }
                }
            };
        if self.command_error(handle, cmd) != 0 {
            retire_unused(
                prepared_stream,
                prepared_spatializer,
                prepared_ambisonic,
                prepared_buffers,
            );
            return false;
        }
        self.ensure_source_capacity(handle);
        let now = self.frames;
        let rate = self.config.sample_rate;
        let output_rules = self.output_rules;
        let callback = self.callback;
        let active_ambi_def = self.plugins.active_ambisonic();
        let active_ambi_id = active_ambi_def
            .as_ref()
            .map(|def| std::sync::Arc::as_ptr(def) as usize);
        let active_spat_def = self.plugins.active_spatializer();
        let active_spat_id = active_spat_def
            .as_ref()
            .map(|def| std::sync::Arc::as_ptr(def) as usize);
        let config = self.config;
        let zone_exists = self.zone.is_some();
        let nonblocking = self.rt_nonblocking;
        let Self {
            sources,
            clip_store,
            group_nodes,
            defer_voice_submission,
            completed_stream_tokens,
            tracked_stream_tokens,
            ..
        } = self;
        let source = sources.entry(handle).or_default();
        source.state_may_have_changed = true;
        if let Some(prep) = prepared_buffers.as_deref_mut() {
            source.install_prepared_buffers(prep, &config, retire);
        }
        let deferred = *defer_voice_submission
            || group_nodes
                .get(&source.params.group)
                .is_some_and(|n| n.spec.mixer != 0);
        source.component_playback = deferred;
        let start_frame = |time: f64| -> u64 {
            if time < 0.0 {
                now + output_rules.scheduled_frame(-time, rate)
            } else {
                output_rules.scheduled_frame(time, rate).max(now)
            }
        };
        let retire_voice_stream = |voice: &mut Voice| {
            if let Some(stream) = voice.stream.take() {
                stream.mark_closed();
                if let Some(retire) = retire {
                    retire.push(crate::queue::RetiredPayload::Stream(stream));
                }
            }
        };
        let mut admitted = true;
        match cmd.kind {
            command::PLAY => {
                // Play on a paused source resumes it (as UnPause does).
                if let Some(main) = &mut source.main
                    && main.paused
                {
                    main.paused = false;
                    if cmd.stream_token != 0 {
                        if main.stream_token == 0 {
                            *tracked_stream_tokens += 1;
                            if completed_stream_tokens.capacity() < *tracked_stream_tokens {
                                completed_stream_tokens.reserve(
                                    *tracked_stream_tokens - completed_stream_tokens.len(),
                                );
                            }
                        }
                        main.stream_token = cmd.stream_token;
                    }
                    source.filter_paused = false;
                    source.one_shots.iter_mut().for_each(|v| v.paused = false);
                    retire_unused(
                        prepared_stream,
                        prepared_spatializer,
                        prepared_ambisonic,
                        prepared_buffers,
                    );
                    return true;
                }
                source.played = true;
                source.components_stopped = false;
                source.filter_paused = false;
                if let Some(cm) = source.completed_main.take()
                    && !cm.stream_released
                    && cm.stream_token != 0
                {
                    *tracked_stream_tokens = tracked_stream_tokens.saturating_sub(1);
                }
                if source.one_shots.is_empty() && !source.params.has(source_flags::FILTER) {
                    source.filtered.clear();
                    source.filtered_offset = 0;
                }
                let clip_handle = source.params.clip;
                if clip_handle == 0 && source.params.has(source_flags::FILTER) {
                    if let Some(mut old) = source.main.take() {
                        if old.stream_token != 0 {
                            *tracked_stream_tokens = tracked_stream_tokens.saturating_sub(1);
                        }
                        retire_voice_stream(&mut old);
                    }
                    source.generator =
                        GeneratorState::restarted(std::mem::take(&mut source.generator));
                    // Native clipless generators ignore both scheduled boundaries.
                    let mut voice = Voice::new(0, 0.0, now, 1.0);
                    voice.submitted = !deferred;
                    source.main = Some(voice);
                    say_generator_spatializer(source);
                    retire_unused(
                        prepared_stream,
                        prepared_spatializer,
                        prepared_ambisonic,
                        prepared_buffers,
                    );
                    return true;
                }
                let (clip_meta, clip_compressed_source) =
                    match read_clip_store_guard(clip_store, nonblocking) {
                        Some(store) => {
                            let compressed = store.clip_compressed.contains_key(&clip_handle);
                            let source = if compressed
                                && !nonblocking
                                && !prepared_stream.as_ref().is_some_and(|s| s.is_compressed())
                            {
                                store.clip_compressed.get(&clip_handle).cloned()
                            } else {
                                None
                            };
                            let meta = store.clips.get(&clip_handle).map(|c| {
                                (
                                    c.frames,
                                    c.channels,
                                    c.stream,
                                    compressed,
                                    c.ambisonic,
                                    c.disallows_negative_pitch,
                                )
                            });
                            (meta, source)
                        }
                        None => (
                            caller_clip_meta.filter(|m| m.clip == clip_handle).map(|m| {
                                (
                                    m.frames,
                                    m.channels,
                                    m.stream,
                                    m.compressed,
                                    m.ambisonic,
                                    m.disallows_negative_pitch,
                                )
                            }),
                            None,
                        ),
                    };
                let Some((
                    clip_frames,
                    clip_channels,
                    clip_stream,
                    clip_compressed,
                    clip_ambisonic,
                    clip_disallows_negative_pitch,
                )) = clip_meta
                else {
                    if let Some(mut old) = source.main.take() {
                        if old.stream_token != 0 {
                            *tracked_stream_tokens = tracked_stream_tokens.saturating_sub(1);
                        }
                        retire_voice_stream(&mut old);
                    }
                    retire_unused(
                        prepared_stream,
                        prepared_spatializer,
                        prepared_ambisonic,
                        prepared_buffers,
                    );
                    return false;
                };
                if source.params.has(source_flags::SPATIALIZE) {
                    if source.spatializer_dsp.is_none()
                        && let Some((inst, id)) = prepared_spatializer.take()
                    {
                        if active_spat_id == Some(id) && source.spatializer_failed != Some(id) {
                            source.spatializer_dsp = Some(inst);
                        } else {
                            prepared_spatializer = Some((inst, id));
                        }
                    }
                    source.attach_spatializer(active_spat_def.clone(), &config);
                }
                if clip_ambisonic {
                    if source.ambisonic_dsp.is_none()
                        && let Some((inst, id)) = prepared_ambisonic.take()
                    {
                        if active_ambi_id == Some(id) && source.ambisonic_failed != Some(id) {
                            source.ambisonic_dsp = Some(inst);
                        } else {
                            prepared_ambisonic = Some((inst, id));
                        }
                    }
                    if source.ambisonic_dsp.is_none()
                        && let Some(def) = active_ambi_def.clone()
                    {
                        let id = std::sync::Arc::as_ptr(&def) as usize;
                        if source.ambisonic_failed != Some(id) {
                            source.ambisonic_dsp =
                                PluginInstance::new(def, InstanceKind::Ambisonic, &config);
                            source.ambisonic_failed = source.ambisonic_dsp.is_none().then_some(id);
                        }
                    }
                    if zone_exists {
                        say_plugin_zone_send(source);
                    }
                    if let Some(dsp) = source.ambisonic_dsp.as_mut() {
                        for (idx, &val) in source.ambisonic_params.iter().enumerate() {
                            if val < f32::INFINITY {
                                let _ = dsp.set_float(idx as i32, val);
                            }
                        }
                        source.reserve_buffers(&config);
                    }
                } else if let Some(old_ambi) = source.ambisonic_dsp.take()
                    && let Some(retire) = retire
                {
                    retire.push(crate::queue::RetiredPayload::Plugin(old_ambi));
                }
                let mut position = if output_rules.stream_completion {
                    source.pending_position.clamp(0.0, clip_frames as f64)
                } else {
                    source.pending_position
                };
                source.pending_position = 0.0;
                let effective_pitch = if output_rules.stream_completion
                    && clip_disallows_negative_pitch
                    && source.params.pitch < 0.0
                {
                    0.0
                } else {
                    source.params.pitch
                };
                if position == 0.0 && effective_pitch < 0.0 && !clip_stream && !clip_compressed {
                    position = clip_frames as f64;
                }
                // A second Play before submission restarts the pending voice immediately.
                // Unlike replay of an already submitted voice, this includes the explicit
                // Play following playOnAwake on enable. The independent submission probe
                // distinguishes replay, Stop/Play, two Play calls and disable/enable.
                let restart_pending = source.main.as_ref().is_some_and(|v| !v.submitted);
                let mut reused_stream: Option<Box<StreamState>> = None;
                if let Some(mut old) = source.main.take() {
                    if old.stream_token != 0 {
                        *tracked_stream_tokens = tracked_stream_tokens.saturating_sub(1);
                    }
                    if clip_stream
                        && !clip_compressed
                        && prepared_stream.is_none()
                        && old.stream.as_ref().is_some_and(|s| !s.is_compressed())
                    {
                        reused_stream = old.stream.take();
                    } else {
                        retire_voice_stream(&mut old);
                    }
                }
                let mut voice = Voice::new(clip_handle, position, start_frame(cmd.time), 1.0);
                voice.submitted = !deferred || restart_pending;
                voice.start_pending = deferred;
                voice.stream_token = cmd.stream_token;
                if cmd.stream_token != 0 {
                    *tracked_stream_tokens += 1;
                }
                if clip_stream {
                    let origin = (position as usize).min(clip_frames);
                    voice.position = 0.0;
                    let mut stream = if let Some(mut s) = prepared_stream.take() {
                        s.reset_to(origin);
                        s
                    } else if let Some(mut s) = reused_stream.take() {
                        s.reset_to(origin);
                        s
                    } else {
                        Box::new(StreamState::at(origin))
                    };
                    stream.origin = origin;
                    stream.cursor = origin;
                    voice.stream = Some(stream);
                    if let Some(cb) = callback {
                        invoke_callback(
                            cb,
                            callback::PCM_SET_POSITION,
                            clip_handle,
                            std::ptr::null_mut(),
                            0,
                            0,
                            position as i64,
                        );
                    }
                } else if clip_compressed {
                    let origin = (position as usize).min(clip_frames);
                    voice.position = 0.0;
                    if let Some(mut s) = prepared_stream.take().filter(|s| s.is_compressed()) {
                        s.reset_to(origin);
                        voice.stream = Some(s);
                    } else if let Some(src) = clip_compressed_source {
                        match CompressedStream::new_inline(
                            src.as_ref(),
                            clip_channels.max(1),
                            clip_frames,
                            origin,
                            source.params.flags & source_flags::LOOP != 0,
                        ) {
                            Ok(cs) => {
                                voice.stream =
                                    Some(Box::new(StreamState::from_compressed(origin, cs)));
                            }
                            Err(err) => {
                                tracing::warn!(
                                    "AudioClip {clip_handle}: failed to open compressed decoder: {err:#}"
                                );
                            }
                        }
                    }
                }
                if let Some(unused) = reused_stream {
                    unused.mark_closed();
                    if let Some(retire) = retire {
                        retire.push(crate::queue::RetiredPayload::Stream(unused));
                    }
                }
                source.main = Some(voice);
            }
            command::STOP => {
                *tracked_stream_tokens =
                    tracked_stream_tokens.saturating_sub(source.tracked_stream_tokens());
                if let Some(mut old) = source.main.take() {
                    retire_voice_stream(&mut old);
                }
                for mut shot in source.one_shots.drain(..) {
                    retire_voice_stream(&mut shot);
                }
                source.completed_shots.clear();
                source.completed_main = None;
                source.pending_position = 0.0;
                source.saved_seek_position = 0.0;
                source.generator = GeneratorState::restarted(std::mem::take(&mut source.generator));
                source.filtered.clear();
                source.filtered_offset = 0;
                source.filter_started = false;
                source.filter_paused = false;
                source.played = true;
                // A generator played again ramps its source gain up from silence. Unity
                // 6000.0.71f1, tests/projects/audiodistortion script_generator_quiet_restart.
                source.generator_gain = None;
                // Explicit Stop freezes histories even across idle buffers. Natural completion
                // still cuts the tail and clears them. Unity 6000.0.71f1,
                // tests/projects/audiodistortion component_lifecycle controls.
                source.components_stopped = source.params.has(source_flags::COMPONENT_HISTORY);
                source.chain_tail = None;
            }
            command::RESET_COMPONENTS => {
                source.chain.restart();
                source.lanes.iter_mut().for_each(FilterChain::restart);
            }
            command::STOP_MAIN => {
                if let Some(cm) = source.completed_main.take()
                    && !cm.stream_released
                    && cm.stream_token != 0
                {
                    *tracked_stream_tokens = tracked_stream_tokens.saturating_sub(1);
                }
                if let Some(mut old) = source.main.take() {
                    if old.stream_token != 0 {
                        *tracked_stream_tokens = tracked_stream_tokens.saturating_sub(1);
                    }
                    retire_voice_stream(&mut old);
                }
                source.pending_position = 0.0;
                source.saved_seek_position = 0.0;
            }
            command::PAUSE => {
                source.filter_paused = true;
                if let Some(main) = &mut source.main {
                    main.paused = true;
                }
                source.one_shots.iter_mut().for_each(|v| v.paused = true);
            }
            command::UNPAUSE => {
                source.filter_paused = false;
                if let Some(main) = &mut source.main {
                    main.paused = false;
                }
                source.one_shots.iter_mut().for_each(|v| v.paused = false);
            }
            command::PLAY_ONE_SHOT => {
                source.components_stopped = false;
                let (clip_meta, clip_compressed_source) =
                    match read_clip_store_guard(clip_store, nonblocking) {
                        Some(store) => {
                            let compressed = store.clip_compressed.contains_key(&cmd.clip);
                            let source = if compressed
                                && !nonblocking
                                && !prepared_stream.as_ref().is_some_and(|s| s.is_compressed())
                            {
                                store.clip_compressed.get(&cmd.clip).cloned()
                            } else {
                                None
                            };
                            let meta = store.clips.get(&cmd.clip).map(|c| {
                                (
                                    c.frames,
                                    c.channels,
                                    c.stream,
                                    compressed,
                                    c.disallows_negative_pitch,
                                )
                            });
                            (meta, source)
                        }
                        None => (
                            caller_clip_meta.filter(|m| m.clip == cmd.clip).map(|m| {
                                (
                                    m.frames,
                                    m.channels,
                                    m.stream,
                                    m.compressed,
                                    m.disallows_negative_pitch,
                                )
                            }),
                            None,
                        ),
                    };
                let Some((
                    clip_frames,
                    clip_channels,
                    clip_stream,
                    clip_compressed,
                    clip_disallows_negative_pitch,
                )) = clip_meta
                else {
                    retire_unused(
                        prepared_stream,
                        prepared_spatializer,
                        prepared_ambisonic,
                        prepared_buffers,
                    );
                    return false;
                };
                let effective_pitch = if output_rules.stream_completion
                    && clip_disallows_negative_pitch
                    && source.params.pitch < 0.0
                {
                    0.0
                } else {
                    source.params.pitch
                };
                let position = if effective_pitch < 0.0 && !clip_stream && !clip_compressed {
                    clip_frames as f64
                } else {
                    0.0
                };
                source.played = true;
                source.filter_paused = false;
                let mut voice = Voice::new(cmd.clip, position, now, cmd.volume_scale);
                voice.submitted = !deferred;
                voice.stream_token = cmd.stream_token;
                if cmd.stream_token != 0 {
                    *tracked_stream_tokens += 1;
                }
                if clip_stream {
                    voice.stream = Some(match prepared_stream.take() {
                        Some(mut s) => {
                            s.reset_to(0);
                            s
                        }
                        None => Box::new(StreamState::default()),
                    });
                } else if clip_compressed {
                    if let Some(mut s) = prepared_stream.take().filter(|s| s.is_compressed()) {
                        s.reset_to(0);
                        voice.stream = Some(s);
                    } else if let Some(src) = clip_compressed_source {
                        match CompressedStream::new_inline(
                            src.as_ref(),
                            clip_channels.max(1),
                            clip_frames,
                            0,
                            false,
                        ) {
                            Ok(cs) => {
                                voice.stream = Some(Box::new(StreamState::from_compressed(0, cs)));
                            }
                            Err(err) => {
                                tracing::warn!(
                                    "AudioClip {}: failed to open compressed decoder: {err:#}",
                                    cmd.clip
                                );
                            }
                        }
                    }
                }
                source.one_shots.push(voice);
                source.completed_shots.reserve(source.one_shots.len());
            }
            command::SEEK => {
                let clip_handle = source.main.as_ref().map_or(source.params.clip, |v| v.clip);
                let frames = match read_clip_store_guard(clip_store, nonblocking) {
                    Some(store) => store.clips.get(&clip_handle).map(|c| c.frames).unwrap_or(0),
                    None => caller_clip_meta
                        .filter(|m| m.clip == clip_handle)
                        .map_or(0, |m| m.frames),
                } as f64;
                let position = cmd.time.clamp(0.0, frames);
                if output_rules.stream_completion {
                    source.saved_seek_position = position;
                }
                match &mut source.main {
                    Some(main) => {
                        if let Some(stream) = &mut main.stream {
                            // Reset in place so seeking a streamed clip allocates and frees nothing.
                            let invoke_pcm_pos = !stream.is_compressed();
                            stream.reset_to(position as usize);
                            main.position = 0.0;
                            if invoke_pcm_pos && let Some(cb) = callback {
                                invoke_callback(
                                    cb,
                                    callback::PCM_SET_POSITION,
                                    clip_handle,
                                    std::ptr::null_mut(),
                                    0,
                                    0,
                                    position as i64,
                                );
                            }
                        } else {
                            main.position = position;
                        }
                    }
                    None => source.pending_position = position,
                }
            }
            command::SET_SCHEDULED_START => {
                if let Some(main) = &mut source.main
                    && now < main.start_at
                    && !(output_rules.scheduled_start_times && main.start_pending)
                {
                    main.start_at = start_frame(cmd.time);
                }
            }
            command::SET_SCHEDULED_END => {
                if let Some(main) = &mut source.main
                    && main.clip != 0
                {
                    main.end_at = (cmd.time.max(0.0) * rate as f64) as u64;
                }
            }
            _ => admitted = false,
        }
        retire_unused(
            prepared_stream,
            prepared_spatializer,
            prepared_ambisonic,
            prepared_buffers,
        );
        if admitted
            && cmd.stream_token != 0
            && completed_stream_tokens.capacity() < *tracked_stream_tokens
        {
            completed_stream_tokens.reserve(*tracked_stream_tokens - completed_stream_tokens.len());
        }
        admitted
    }
}
