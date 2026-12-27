use super::super::*;

/// Said once: a clipless generator source keeps playing without its spatializer.
static GENERATOR_SPATIALIZER_SAID: AtomicBool = AtomicBool::new(false);
/// Said once: where a plugin source sends to the reverb zones is not measured.
static PLUGIN_ZONE_SEND_SAID: AtomicBool = AtomicBool::new(false);

/// Says once that a spatialized clipless generator keeps playing without its spatializer.
pub(in crate::mixer) fn say_generator_spatializer(source: &Source) {
    if source.spatializer_dsp.is_some()
        && source.filter_only()
        && !GENERATOR_SPATIALIZER_SAID.swap(true, Ordering::Relaxed)
    {
        tracing::warn!(
            "Unbound: a spatialized AudioSource without a clip whose OnAudioFilterRead \
             generates its sound plays without the spatializer plugin (not measured \
             against Unity)"
        );
    }
}

/// Says once that a source run through a spatializer or ambisonic decoder plugin sends to the
/// reverb zones after the plugin (Unbound's choice; the plain voices' send is measured).
pub(in crate::mixer) fn say_plugin_zone_send(source: &Source) {
    if source.params.reverb_zone_mix > 0.0
        && (source.spatializer_dsp.is_some() || source.ambisonic_dsp.is_some())
        && !PLUGIN_ZONE_SEND_SAID.swap(true, Ordering::Relaxed)
    {
        tracing::warn!(
            "Unbound: an AudioSource run through a spatializer or ambisonic decoder plugin sends \
             to the reverb zones after the plugin (not measured against Unity)"
        );
    }
}

/// Pre-allocated per-source DSP/filter/plugin/scratch resources constructed on the calling
/// thread so applying `UpdateSource` / `SourceCommand` / `SourceSetSpatialize` inside
/// `drain_commands_locked` performs zero heap allocations and zero deallocations on the
/// real-time audio thread.
pub(crate) struct PreparedSourceResources {
    pub(crate) config_rate: u32,
    pub(crate) config_buffer: u32,
    pub(crate) config_channels: usize,
    pub(crate) filters: Option<PreparedFilterSet>,
    pub(crate) spatializer: Option<(PluginInstance, usize)>,
    pub(crate) bypass_dry: Vec<f32>,
    pub(crate) layout_scratch: Vec<f32>,
    pub(crate) filtered: Vec<f32>,
    pub(crate) gen_current: Vec<f32>,
    pub(crate) gen_next: Vec<f32>,
    pub(crate) filtered_extra: Vec<f32>,
    pub(crate) bypass_extra: Vec<f32>,
    pub(crate) plugin_in: Vec<f32>,
    pub(crate) plugin_out: Vec<f32>,
    pub(crate) ambi_in: Vec<f32>,
    pub(crate) ambi_out: Vec<f32>,
    pub(crate) one_shots_buf: Vec<Voice>,
    pub(crate) completed_shots_buf: Vec<CompletedVoice>,
}

impl PreparedSourceResources {
    /// Pre-allocates backing capacity for a source's `one_shots` and `completed_shots` vectors
    /// on the calling thread so `PLAY_ONE_SHOT` bursts allocate and free zero bytes on the
    /// real-time audio thread.
    pub(crate) fn with_one_shot_capacity(cap: usize) -> Self {
        Self {
            config_rate: 0,
            config_buffer: 0,
            config_channels: 0,
            filters: None,
            spatializer: None,
            bypass_dry: Vec::new(),
            layout_scratch: Vec::new(),
            filtered: Vec::new(),
            gen_current: Vec::new(),
            gen_next: Vec::new(),
            filtered_extra: Vec::new(),
            bypass_extra: Vec::new(),
            plugin_in: Vec::new(),
            plugin_out: Vec::new(),
            ambi_in: Vec::new(),
            ambi_out: Vec::new(),
            one_shots_buf: Vec::with_capacity(cap),
            completed_shots_buf: Vec::with_capacity(cap.saturating_mul(2)),
        }
    }

    /// Pre-allocates the scratch buffers that `Source::reserve_buffers` / `update_source` would
    /// otherwise allocate on the audio thread.
    pub(crate) fn with_buffers(
        config: &MixerConfig,
        want_filter_buffers: bool,
        want_spatializer_buffers: bool,
        want_ambisonic_buffers: bool,
    ) -> Self {
        let channels = config.output_channels();
        let frames = config.buffer_size.max(1) as usize;
        let block_frames = config.buffer_size.max(BLOCK as u32) as usize;
        let pairs = config.extra_pairs();
        let want_common = want_filter_buffers || want_spatializer_buffers || want_ambisonic_buffers;
        let want_plugin = want_spatializer_buffers || want_ambisonic_buffers;
        let plugin_len = if want_plugin {
            frames * channels.max(2)
        } else {
            0
        };
        let ambi_len = if want_ambisonic_buffers {
            frames * MAX_INPUT_CHANNELS.max(MAX_OUTPUT_CHANNELS)
        } else {
            0
        };
        Self {
            config_rate: config.sample_rate,
            config_buffer: config.buffer_size,
            config_channels: channels,
            filters: None,
            spatializer: None,
            bypass_dry: if want_common {
                vec![0.0; block_frames * 2]
            } else {
                Vec::new()
            },
            layout_scratch: if want_common {
                Vec::with_capacity(block_frames * channels)
            } else {
                Vec::new()
            },
            filtered: if want_common {
                Vec::with_capacity(frames * 2)
            } else {
                Vec::new()
            },
            gen_current: if want_common {
                Vec::with_capacity(frames * channels)
            } else {
                Vec::new()
            },
            gen_next: if want_common {
                Vec::with_capacity(frames * channels)
            } else {
                Vec::new()
            },
            filtered_extra: if want_common && pairs > 0 {
                vec![0.0; pairs * frames * 2]
            } else {
                Vec::new()
            },
            bypass_extra: if want_common && pairs > 0 {
                vec![0.0; pairs * block_frames * 2]
            } else {
                Vec::new()
            },
            plugin_in: if plugin_len > 0 {
                vec![0.0; plugin_len]
            } else {
                Vec::new()
            },
            plugin_out: if plugin_len > 0 {
                vec![0.0; plugin_len]
            } else {
                Vec::new()
            },
            ambi_in: if ambi_len > 0 {
                vec![0.0; ambi_len]
            } else {
                Vec::new()
            },
            ambi_out: if ambi_len > 0 {
                vec![0.0; ambi_len]
            } else {
                Vec::new()
            },
            one_shots_buf: Vec::new(),
            completed_shots_buf: Vec::new(),
        }
    }
}

impl Source {
    /// Installs caller-preallocated scratch buffers whose capacity exceeds this source's current
    /// buffers, retiring any displaced non-empty buffers off the real-time audio thread.
    pub(in crate::mixer) fn install_prepared_buffers(
        &mut self,
        prep: &mut PreparedSourceResources,
        config: &MixerConfig,
        retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
    ) {
        if prep.one_shots_buf.capacity() > self.one_shots.capacity() {
            let mut next = std::mem::take(&mut prep.one_shots_buf);
            next.clear();
            next.extend(self.one_shots.drain(..));
            let old = std::mem::replace(&mut self.one_shots, next);
            if old.capacity() > 0
                && let Some(retire) = retire
            {
                retire.push(crate::queue::RetiredPayload::Voices(old));
            }
        }
        if prep.completed_shots_buf.capacity() > self.completed_shots.capacity() {
            let mut next = std::mem::take(&mut prep.completed_shots_buf);
            next.clear();
            next.extend(self.completed_shots.drain(..));
            let old = std::mem::replace(&mut self.completed_shots, next);
            if old.capacity() > 0
                && let Some(retire) = retire
            {
                retire.push(crate::queue::RetiredPayload::CompletedVoices(old));
            }
        }
        if prep.config_rate != config.sample_rate
            || prep.config_buffer != config.buffer_size
            || prep.config_channels != config.output_channels()
        {
            return;
        }
        let swap_cap = |dst: &mut Vec<f32>, src: &mut Vec<f32>, keep_len: bool| {
            let needs_replace = if keep_len {
                dst.len() < src.len()
            } else {
                dst.capacity() < src.capacity()
            };
            if needs_replace && src.capacity() > 0 {
                if !keep_len && !dst.is_empty() && src.capacity() >= dst.len() {
                    src.clear();
                    src.extend_from_slice(dst);
                }
                let old = std::mem::replace(dst, std::mem::take(src));
                if old.capacity() > 0
                    && let Some(retire) = retire
                {
                    retire.push(crate::queue::RetiredPayload::VecF32(old));
                }
            }
        };
        swap_cap(&mut self.bypass_dry, &mut prep.bypass_dry, true);
        swap_cap(&mut self.layout_scratch, &mut prep.layout_scratch, false);
        swap_cap(&mut self.filtered, &mut prep.filtered, false);
        swap_cap(&mut self.generator.current, &mut prep.gen_current, false);
        swap_cap(&mut self.generator.next, &mut prep.gen_next, false);
        swap_cap(&mut self.filtered_extra, &mut prep.filtered_extra, true);
        swap_cap(&mut self.bypass_extra, &mut prep.bypass_extra, true);
        swap_cap(&mut self.plugin_in, &mut prep.plugin_in, true);
        swap_cap(&mut self.plugin_out, &mut prep.plugin_out, true);
        swap_cap(&mut self.ambi_in, &mut prep.ambi_in, true);
        swap_cap(&mut self.ambi_out, &mut prep.ambi_out, true);
    }

    pub(in crate::mixer) fn tracked_stream_tokens(&self) -> usize {
        usize::from(self.main.as_ref().is_some_and(|v| v.stream_token != 0))
            + usize::from(
                self.completed_main
                    .is_some_and(|v| !v.stream_released && v.stream_token != 0),
            )
            + self
                .one_shots
                .iter()
                .filter(|v| v.stream_token != 0)
                .count()
            + self
                .completed_shots
                .iter()
                .filter(|v| !v.stream_released && v.stream_token != 0)
                .count()
    }
    /// Sizes the scripts', plugins' and components' buffers for `config` on the control thread, so
    /// the first render after Play, Stop or a configuration change does not allocate.
    pub(in crate::mixer) fn reserve_buffers(&mut self, config: &MixerConfig) {
        let channels = config.output_channels();
        let reserve = |buffer: &mut Vec<f32>, samples: usize| {
            buffer.reserve(samples.saturating_sub(buffer.len()));
        };
        let frames = config.buffer_size.max(1) as usize;
        let block_frames = config.buffer_size.max(BLOCK as u32) as usize;
        if self.bypass_dry.len() < block_frames * 2 {
            self.bypass_dry.resize(block_frames * 2, 0.0);
        }
        reserve(&mut self.layout_scratch, block_frames * channels);
        reserve(&mut self.filtered, frames * 2);
        reserve(&mut self.generator.current, frames * channels);
        reserve(&mut self.generator.next, frames * channels);
        self.reserve_lanes(config);
        self.reserve_plugin_buffers(config);
    }

    /// Creates the source's spatializer instance from `def` when it has none, then sizes the
    /// plugin buffers.
    pub(in crate::mixer) fn attach_spatializer(
        &mut self,
        def: Option<std::sync::Arc<plugin::EffectDef>>,
        config: &MixerConfig,
    ) {
        if self.spatializer_dsp.is_none()
            && let Some(def) = def
        {
            let id = std::sync::Arc::as_ptr(&def) as usize;
            if self.spatializer_failed != Some(id) {
                self.spatializer_dsp = PluginInstance::new(def, InstanceKind::Spatializer, config);
                self.spatializer_failed = self.spatializer_dsp.is_none().then_some(id);
            }
        }
        if self.spatializer_dsp.is_some() {
            self.reserve_buffers(config);
        }
    }

    pub(in crate::mixer) fn reserve_plugin_buffers(&mut self, config: &MixerConfig) {
        if self.spatializer_dsp.is_none() && self.ambisonic_dsp.is_none() {
            return;
        }
        let frames = config.buffer_size.max(1) as usize;
        let plugin_len = frames * config.output_channels().max(2);
        if self.plugin_in.len() < plugin_len {
            self.plugin_in.resize(plugin_len, 0.0);
        }
        if self.plugin_out.len() < plugin_len {
            self.plugin_out.resize(plugin_len, 0.0);
        }
        if self.ambisonic_dsp.is_some() {
            let ambi_len = frames * MAX_INPUT_CHANNELS.max(MAX_OUTPUT_CHANNELS);
            if self.ambi_in.len() < ambi_len {
                self.ambi_in.resize(ambi_len, 0.0);
            }
            if self.ambi_out.len() < ambi_len {
                self.ambi_out.resize(ambi_len, 0.0);
            }
        }
    }

    /// Sizes the extra pairs' script and bypass buffers for `config` on the control thread.
    pub(in crate::mixer) fn reserve_lanes(&mut self, config: &MixerConfig) {
        let pairs = config.extra_pairs();
        let length = config.buffer_size.max(1) as usize * 2;
        self.filtered_extra.resize(pairs * length, 0.0);
        self.bypass_extra.resize(
            pairs * config.buffer_size.max(BLOCK as u32) as usize * 2,
            0.0,
        );
    }

    pub(in crate::mixer) fn process_components(
        &mut self,
        samples: &mut [f32],
        extra: Option<&mut Lanes<'_>>,
        stage: Option<i32>,
        bypass: bool,
        last: bool,
    ) {
        self.chain
            .process_layout(&mut self.lanes, samples, extra, stage, bypass, last);
    }

    /// `begin`: the extra pairs' dry signal moves aside and the pairs carry silence, as
    /// [`Source::begin_bypass`] does for the front pair; otherwise it joins them again.
    pub(in crate::mixer) fn bypass_lanes(
        &mut self,
        extra: Option<&mut Lanes<'_>>,
        frames: usize,
        begin: bool,
    ) {
        let Some(extra) = extra else {
            return;
        };
        let length = self.bypass_extra.len() / self.lanes.len().max(1);
        for pair in 0..self.lanes.len() {
            let Some(dry) = self
                .bypass_extra
                .get_mut(pair * length..pair * length + frames * 2)
            else {
                return;
            };
            let samples = extra.pair(pair, frames);
            if begin {
                dry.copy_from_slice(samples);
                samples.fill(0.0);
            } else {
                for (sample, dry) in samples.iter_mut().zip(dry.iter()) {
                    *sample += *dry;
                }
            }
        }
    }

    pub(in crate::mixer) fn reset_chains(&mut self) {
        self.chain.reset();
        self.lanes.iter_mut().for_each(FilterChain::reset);
    }

    pub(in crate::mixer) fn filter_only(&self) -> bool {
        self.params.clip == 0 && self.params.has(source_flags::FILTER) && self.main.is_some()
    }

    pub(in crate::mixer) fn begin_bypass(&mut self, samples: &mut [f32]) {
        self.bypass_dry[..samples.len()].copy_from_slice(samples);
        samples.fill(0.0);
    }

    pub(in crate::mixer) fn scale_generator(
        &mut self,
        samples: &mut [f32],
        mut extra: Option<&mut Lanes<'_>>,
        target: f32,
    ) {
        let gain = self
            .generator_gain
            .get_or_insert_with(|| ParameterRamp::new(0.0));
        for (frame, stereo) in samples.chunks_exact_mut(2).enumerate() {
            let value = gain.gain(target, VOICE_GAIN_RAMP_FRAMES);
            if value != 1.0 {
                stereo[0] *= value;
                stereo[1] *= value;
                if let Some(lanes) = extra.as_deref_mut() {
                    for channel in 0..lanes.channels {
                        let i = lanes.index(channel, frame);
                        lanes.samples[i] *= value;
                    }
                }
            }
        }
    }

    /// Active components of a bypassed source process silence; their output (tails of earlier
    /// input) joins the dry route.
    pub(in crate::mixer) fn run_bypassed_components(
        &mut self,
        samples: &mut [f32],
        mut extra: Option<&mut Lanes<'_>>,
        stage: Option<i32>,
        last: bool,
    ) {
        if self.chain.filters.is_empty() {
            return;
        }
        let Some(silence) = self.bypass_dry.get_mut(..samples.len()) else {
            return;
        };
        silence.fill(0.0);
        self.bypass_extra.fill(0.0);
        let stride = self.bypass_extra.len() / self.lanes.len().max(1);
        let mut lanes = Lanes {
            samples: &mut self.bypass_extra,
            stride,
            offset: 0,
            channels: extra.as_ref().map_or(0, |e| e.channels),
        };
        self.chain.process_layout(
            &mut self.lanes,
            silence,
            extra.as_ref().map(|_| &mut lanes),
            stage,
            false,
            last,
        );
        for (sample, wet) in samples.iter_mut().zip(silence.iter()) {
            *sample += *wet;
        }
        if let Some(extra) = extra.as_mut() {
            for pair in 0..self.lanes.len() {
                for (sample, wet) in extra
                    .pair(pair, samples.len() / 2)
                    .iter_mut()
                    .zip(&self.bypass_extra[pair * stride..pair * stride + samples.len()])
                {
                    *sample += *wet;
                }
            }
        }
    }

    pub(in crate::mixer) fn end_bypass(&self, samples: &mut [f32]) {
        for (sample, dry) in samples.iter_mut().zip(&self.bypass_dry) {
            *sample += *dry;
        }
    }

    pub(in crate::mixer) fn active(&self) -> bool {
        self.main.as_ref().is_some_and(|v| !v.paused) || self.one_shots.iter().any(|v| !v.paused)
    }

    #[cfg(test)]
    pub(crate) fn main_stream_ring_stats(&self) -> Option<(usize, usize, usize)> {
        self.main.as_ref()?.stream.as_ref().map(|s| {
            (
                s.ring_capacity_frames(),
                s.ring_read_frame(),
                s.ring_len_frames(),
            )
        })
    }
}
