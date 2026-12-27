use super::super::*;

impl Mixer {
    /// Immediately updates `AudioSource.spatialize` on a source so consecutive
    /// `spatialize = false; spatialize = true;` transitions release the previous spatializer DSP
    /// before attaching the currently selected spatializer plugin.
    pub fn source_set_spatialize(&mut self, handle: u64, spatialize: bool) {
        self.source_set_spatialize_prepared(handle, spatialize, None, None, None);
    }

    /// Zero-allocation / zero-deallocation variant of [`Self::source_set_spatialize`] for the
    /// real-time audio thread: installs caller-prepared plugin instance & scratch buffers and
    /// retires displaced or unused heap payloads to `retire`.
    pub(crate) fn source_set_spatialize_prepared(
        &mut self,
        handle: u64,
        spatialize: bool,
        mut prepared_spatializer: Option<(PluginInstance, usize)>,
        mut prepared_buffers: Option<Box<PreparedSourceResources>>,
        retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
    ) {
        self.prepare_source(handle);
        let active_def = spatialize
            .then(|| self.plugins.active_spatializer())
            .flatten();
        let active_id = active_def
            .as_ref()
            .map(|def| std::sync::Arc::as_ptr(def) as usize);
        let config = self.config;
        let zone_exists = self.zone.is_some();
        let source = self.sources.entry(handle).or_default();
        // Changing `spatialize` tries a plugin that failed to create again.
        source.spatializer_failed = None;
        if let Some(prep) = prepared_buffers.as_deref_mut() {
            source.install_prepared_buffers(prep, &config, retire);
        }
        if spatialize {
            source.params.flags |= source_flags::SPATIALIZE;
            if source.spatializer_dsp.is_none()
                && let Some((inst, id)) = prepared_spatializer.take()
            {
                if active_id == Some(id) {
                    source.spatializer_dsp = Some(inst);
                } else if let Some(retire) = retire {
                    retire.push(crate::queue::RetiredPayload::Plugin(inst));
                }
            }
            source.attach_spatializer(active_def, &config);
            say_generator_spatializer(source);
            if zone_exists {
                say_plugin_zone_send(source);
            }
        } else {
            source.params.flags &= !source_flags::SPATIALIZE;
            if let Some(old_dsp) = source.spatializer_dsp.take()
                && let Some(retire) = retire
            {
                retire.push(crate::queue::RetiredPayload::Plugin(old_dsp));
            }
            if !source.params.has(source_flags::FILTER) && source.ambisonic_dsp.is_none() {
                source.filtered.clear();
                source.filtered_offset = 0;
            }
        }
        if let Some((unused, _)) = prepared_spatializer
            && let Some(retire) = retire
        {
            retire.push(crate::queue::RetiredPayload::Plugin(unused));
        }
        if let Some(prep) = prepared_buffers
            && let Some(retire) = retire
        {
            retire.push(crate::queue::RetiredPayload::PreparedSource(prep));
        }
    }

    pub(in crate::mixer) fn ensure_spatializer_dsp(
        &mut self,
        handle: u64,
    ) -> Option<&mut PluginInstance> {
        self.prepare_source(handle);
        let has_flag = self
            .sources
            .get(&handle)
            .is_some_and(|s| s.params.has(source_flags::SPATIALIZE));
        if !has_flag {
            return None;
        }
        let needs_create = self
            .sources
            .get(&handle)
            .is_some_and(|s| s.spatializer_dsp.is_none());
        if needs_create {
            let def = self.plugins.active_spatializer()?;
            let config = self.config;
            self.sources
                .get_mut(&handle)?
                .attach_spatializer(Some(def), &config);
        }
        self.sources
            .get_mut(&handle)
            .and_then(|s| s.spatializer_dsp.as_mut())
    }

    pub fn set_spatializer_float(&mut self, handle: u64, index: i32, value: f32) -> bool {
        let Some(dsp) = self.ensure_spatializer_dsp(handle) else {
            return false;
        };
        dsp.set_float(index, value)
    }

    pub fn get_spatializer_float(&mut self, handle: u64, index: i32) -> Option<f32> {
        let dsp = self.ensure_spatializer_dsp(handle)?;
        dsp.get_float(index)
    }

    pub fn set_ambisonic_float(&mut self, handle: u64, index: i32, value: f32) -> bool {
        let Some(def) = self.plugins.active_ambisonic() else {
            return false;
        };
        if index < 0 || (index as u32) >= def.num_parameters {
            return false;
        }
        self.prepare_source(handle);
        let source = self.sources.entry(handle).or_default();
        if source.ambisonic_params.len() < def.num_parameters as usize {
            source
                .ambisonic_params
                .resize(def.num_parameters as usize, f32::INFINITY);
        }
        source.ambisonic_params[index as usize] = value;
        if let Some(dsp) = source.ambisonic_dsp.as_mut() {
            return dsp.set_float(index, value);
        }
        true
    }

    pub fn get_ambisonic_float(&mut self, handle: u64, index: i32) -> Option<f32> {
        let def = self.plugins.active_ambisonic()?;
        if index < 0 || (index as u32) >= def.num_parameters {
            return None;
        }
        let source = self.sources.get(&handle)?;
        let cached = *source.ambisonic_params.get(index as usize)?;
        (cached < f32::INFINITY).then_some(cached)
    }

    pub(crate) fn attach_source_output_ring(
        &mut self,
        handle: u64,
        ring: SharedRing,
        create_if_missing: bool,
    ) -> Option<SharedRing> {
        if create_if_missing {
            self.prepare_source(handle);
            let source = self.sources.entry(handle).or_default();
            if source.output.is_none() {
                source.output = Some(ring);
                return None;
            }
        } else if let Some(source) = self.sources.get_mut(&handle)
            && source.output.is_none()
        {
            source.output = Some(ring);
            return None;
        }
        Some(ring)
    }

    pub(crate) fn source_output_ring(&self, handle: u64) -> Option<SharedRing> {
        self.sources.get(&handle).and_then(|s| s.output.clone())
    }

    pub(crate) fn source_mut(&mut self, handle: u64) -> Option<&mut Source> {
        self.sources.get_mut(&handle)
    }

    pub(crate) fn has_completed_stream_tokens(&self) -> bool {
        !self.completed_stream_tokens.is_empty()
    }

    pub(crate) fn drain_completed_stream_tokens(&mut self, out: &mut Vec<(u64, i32)>) {
        out.extend(self.completed_stream_tokens.drain(..));
    }

    #[inline]
    fn build_source_snapshot(
        frames: u64,
        handle: u64,
        source: &Source,
        clips: &HashMap<u64, Clip>,
    ) -> PublishedSourceSnapshot {
        let state = Self::source_state_from_parts(frames, source, clips);
        let active_main_clip = source.main.as_ref().map_or(0, |v| v.clip);
        let active_multichannel_one_shot = source
            .one_shots
            .iter()
            .any(|v| clips.get(&v.clip).is_some_and(|c| c.channels > 2));
        PublishedSourceSnapshot {
            handle,
            state,
            active_main_clip,
            active_multichannel_one_shot,
            input_rejected: source.input_rejected,
        }
    }

    /// Snapshots only sources whose published state may have changed since the last publish into
    /// `out` under a lazy `clip_store` read, releasing `clip_store` before returning so callers
    /// never nest `PublishedState` and `ClipStore`. Returns `false` if `rt_nonblocking` is active
    /// and `clip_store` is contended.
    pub(crate) fn snapshot_source_states_changed(
        &mut self,
        out: &mut Vec<PublishedSourceSnapshot>,
    ) -> bool {
        out.clear();
        let frames = self.frames;
        let nonblocking = self.rt_nonblocking;
        let mut store_guard = None;
        for (&handle, source) in &mut self.sources {
            if !source.needs_publish_check() {
                continue;
            }
            if store_guard.is_none() {
                let Some(guard) = read_clip_store_guard(&self.clip_store, nonblocking) else {
                    return false;
                };
                store_guard = Some(guard);
            }
            let store = store_guard.as_ref().unwrap();
            let snap = Self::build_source_snapshot(frames, handle, source, &store.clips);
            source.state_may_have_changed = false;
            if source
                .last_published
                .as_ref()
                .is_none_or(|prev| !prev.same_as(&snap))
            {
                source.last_published = Some(snap);
                out.push(snap);
            }
        }
        true
    }

    /// Snapshots only the listed `handles` into `out` under `clip_store` read. When `force_emit`
    /// is true (e.g. after draining commands whose optimistic state was written on the control
    /// thread), every live listed handle is emitted even if its state matches `last_published`.
    /// Returns `false` if `rt_nonblocking` is active and `clip_store` is contended.
    pub(crate) fn snapshot_source_states_for_handles(
        &mut self,
        handles: &[u64],
        force_emit: bool,
        out: &mut Vec<PublishedSourceSnapshot>,
    ) -> bool {
        out.clear();
        if handles.is_empty() {
            return true;
        }
        let frames = self.frames;
        let Some(store) = read_clip_store_guard(&self.clip_store, self.rt_nonblocking) else {
            return false;
        };
        for &handle in handles {
            let Some(source) = self.sources.get_mut(&handle) else {
                continue;
            };
            let snap = Self::build_source_snapshot(frames, handle, source, &store.clips);
            source.state_may_have_changed = false;
            let changed = source
                .last_published
                .as_ref()
                .is_none_or(|prev| !prev.same_as(&snap));
            if force_emit || changed {
                source.last_published = Some(snap);
                out.push(snap);
            }
        }
        true
    }

    /// Snapshots one live source handle under `clip_store.read()` and updates its cached
    /// `last_published` state.
    pub(crate) fn snapshot_single_source(
        &mut self,
        handle: u64,
    ) -> Option<PublishedSourceSnapshot> {
        let frames = self.frames;
        let source = self.sources.get_mut(&handle)?;
        let store = self.clip_store.read().unwrap_or_else(|e| e.into_inner());
        let snap = Self::build_source_snapshot(frames, handle, source, &store.clips);
        source.state_may_have_changed = false;
        source.last_published = Some(snap);
        Some(snap)
    }

    pub(crate) fn input_mode_rejects_clip(
        params: &SourceParams,
        multichannel_voices: bool,
        speaker_mode: i32,
        has_active_ambi: bool,
        clip: Option<&Clip>,
    ) -> bool {
        if has_active_ambi && clip.is_some_and(|c| c.ambisonic) {
            false
        } else {
            InputMode::of(params, multichannel_voices, speaker_mode).rejects(clip)
        }
    }

    pub(in crate::mixer) fn prepare_source(&mut self, handle: u64) {
        self.sources.entry(handle).or_default();
        let target_len = self.sources.len();
        self.voice_priority
            .reserve(target_len.saturating_sub(self.voice_priority.len()));
        self.render_active_sources
            .reserve(target_len.saturating_sub(self.render_active_sources.len()));
    }

    pub fn release_source(&mut self, handle: u64) {
        let _ = self.release_source_returning(handle);
    }

    pub(crate) fn release_source_returning(&mut self, handle: u64) -> Option<Source> {
        let source = self.sources.remove(&handle)?;
        for voice in source.main.iter().chain(&source.one_shots) {
            if let Some(stream) = &voice.stream {
                stream.mark_closed();
            }
        }
        self.tracked_stream_tokens = self
            .tracked_stream_tokens
            .saturating_sub(source.tracked_stream_tokens());
        Some(source)
    }

    pub fn source(&self, handle: u64) -> Option<&Source> {
        self.sources.get(&handle)
    }

    pub fn source_state(&self, handle: u64) -> AudioSourceState {
        let Some(source) = self.sources.get(&handle) else {
            return AudioSourceState::default();
        };
        let store = self.clip_store.read().unwrap_or_else(|e| e.into_inner());
        self.source_state_with_clips(source, &store.clips)
    }

    pub(in crate::mixer) fn source_state_with_clips(
        &self,
        source: &Source,
        clips: &HashMap<u64, Clip>,
    ) -> AudioSourceState {
        Self::source_state_from_parts(self.frames, source, clips)
    }

    pub(in crate::mixer) fn source_state_from_parts(
        frames: u64,
        source: &Source,
        clips: &HashMap<u64, Clip>,
    ) -> AudioSourceState {
        let completed_shots = source
            .completed_shots
            .iter()
            .filter(|s| !s.rejected)
            .count();
        let active_completed_main = source.completed_main.is_some_and(|main| !main.rejected);
        let mut state = AudioSourceState {
            main: voice_state::NONE,
            one_shots: (source.one_shots.len() + completed_shots) as i32,
            is_virtual: (source.is_virtual
                || (source.main.is_none()
                    && source.one_shots.is_empty()
                    && completed_shots == 0
                    && !active_completed_main
                    && (source.params.clip != 0 || source.played))) as i32,
            has_channel: (source.main.is_some()
                || source
                    .completed_main
                    .is_some_and(|main| !main.rejected && !main.stream_released))
                as i32,
            position: source.pending_position,
        };
        if let Some(main) = &source.main {
            state.main = if main.paused {
                voice_state::PAUSED
            } else if frames < main.start_at {
                voice_state::SCHEDULED
            } else {
                voice_state::PLAYING
            };
            state.position = match (&main.stream, clips.get(&main.clip)) {
                (Some(stream), Some(clip)) if clip.frames > 0 => {
                    (stream.origin as f64 + main.position) % clip.frames as f64
                }
                _ => main.position,
            };
        }
        state
    }

    /// Sources with a voice that is not paused.
    pub fn playing_sources(&self) -> usize {
        self.sources.values().filter(|s| s.active()).count()
    }
}
