use super::super::*;
use super::voice::render_voice;

#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn render_ambisonic_voice_locked(
    voice: &mut Voice,
    clip_store: &RwLock<ClipStore>,
    nonblocking: bool,
    n: usize,
    t0: u64,
    pitch: PlaybackPitch,
    stream_completion: bool,
    out_rate: u32,
    looping: bool,
    measured_resampling: bool,
    measured_matrix: bool,
    out: Option<&mut [f32]>,
    callback: Option<Callback>,
) -> Option<u64> {
    if voice.stream.is_some() {
        let clip = {
            let store = read_clip_store_guard(clip_store, nonblocking)?;
            store.clips.get(&voice.clip).map(stream_clip_snapshot)
        };
        let clip = clip.as_ref()?;
        return render_ambisonic_voice(
            voice,
            clip,
            None,
            n,
            t0,
            pitch.for_clip(clip, stream_completion),
            out_rate,
            looping,
            measured_resampling,
            measured_matrix,
            nonblocking,
            out,
            callback,
        );
    }
    let store = read_clip_store_guard(clip_store, nonblocking)?;
    let clip = store.clips.get(&voice.clip)?;
    render_ambisonic_voice(
        voice,
        clip,
        store.clip_pcm16.get(&voice.clip).map(Vec::as_slice),
        n,
        t0,
        pitch.for_clip(clip, stream_completion),
        out_rate,
        looping,
        measured_resampling,
        measured_matrix,
        nonblocking,
        out,
        callback,
    )
}

/// Steps an ambisonic clip voice and writes raw interleaved multi-channel samples at unity gain
/// directly into `out` (length `n * clip.channels`).
#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn render_ambisonic_voice(
    voice: &mut Voice,
    clip: &Clip,
    pcm16: Option<&[i16]>,
    n: usize,
    t0: u64,
    pitch: PlaybackPitch,
    out_rate: u32,
    looping: bool,
    measured_resampling: bool,
    measured_matrix: bool,
    nonblocking: bool,
    mut out: Option<&mut [f32]>,
    callback: Option<Callback>,
) -> Option<u64> {
    if voice.paused || !voice.submitted {
        return None;
    }
    if clip.frames == 0 {
        return Some(t0);
    }
    let ch = clip.channels.min(MAX_INPUT_CHANNELS);
    let step = pitch.step(
        clip.rate,
        out_rate,
        measured_matrix && voice.stream.is_none(),
        measured_resampling && voice.stream.is_none(),
    );
    for f in 0..n {
        let dsp = t0 + f as u64;
        if dsp < voice.start_at {
            continue;
        }
        if dsp >= voice.end_at {
            return Some(dsp);
        }
        if let Some(out) = out.as_deref_mut() {
            let input = voice_frame(
                voice,
                clip,
                pcm16,
                ch,
                looping,
                measured_matrix,
                measured_resampling,
                callback,
                nonblocking,
            );
            let base = f * ch;
            for c in 0..ch {
                out[base + c] += input[c] * voice.volume_scale;
            }
        }
        voice.rendered = true;
        if advance_voice(voice, clip, step, looping) {
            return Some(dsp + 1);
        }
    }
    None
}

/// The gain matrix, its entry count and input width a voice of `clip` mixes with, or None for
/// an input the mode refuses.
pub(in crate::mixer) fn voice_target(
    gains: &VoiceGains,
    clip: Option<&Clip>,
) -> Option<(Matrix, usize, usize)> {
    if gains.input_mode.rejects(clip) {
        // Admission and live parameter updates report this on the control thread.
        // Never render an unsupported six-input voice through the two-input path.
        None
    } else if let Some(width) = clip
        .map(|clip| clip.channels)
        .filter(|width| *width > 2 && gains.input_mode == InputMode::Measured)
    {
        let (matrix, entries) = gains.inputs.matrix(width);
        Some((matrix, entries, width))
    } else {
        Some((
            gains.matrix(clip.map_or(2, |c| c.channels)),
            gains.entries,
            2,
        ))
    }
}

/// Resolves `gains` for `clip` and renders a non-streamed voice with a single clip lookup and
/// without zeroing a 64-float matrix for mono/stereo/surround clips. Returns `Err(())` when
/// `gains.input_mode` rejects `clip`.
#[allow(clippy::too_many_arguments)]
#[inline]
fn render_decoded_voice_with_gains(
    voice: &mut Voice,
    clip: Option<&Clip>,
    pcm16: Option<&[i16]>,
    gains: &VoiceGains,
    n: usize,
    t0: u64,
    pitch: PlaybackPitch,
    rate: u32,
    looping: bool,
    measured_resampling: bool,
    measured_matrix: bool,
    stream_completion: bool,
    out: Option<&mut [f32]>,
    callback: Option<Callback>,
    zone_send: Option<&mut ZoneSend<'_>>,
    extra: Option<&mut Lanes<'_>>,
) -> Result<Option<u64>, ()> {
    if gains.input_mode.rejects(clip) {
        return Err(());
    }
    if let Some(width) = clip
        .map(|c| c.channels)
        .filter(|&w| w > 2 && gains.input_mode == InputMode::Measured)
    {
        let (target, entries) = gains.inputs.matrix(width);
        Ok(render_voice(
            voice,
            clip,
            pcm16,
            n,
            t0,
            pitch,
            rate,
            &target[..entries],
            entries,
            width,
            looping,
            measured_resampling,
            measured_matrix,
            stream_completion,
            false,
            out,
            callback,
            zone_send,
            extra,
        ))
    } else {
        let target = gains.two_input_matrix(clip.map_or(2, |c| c.channels));
        Ok(render_voice(
            voice,
            clip,
            pcm16,
            n,
            t0,
            pitch,
            rate,
            &target[..gains.entries],
            gains.entries,
            2,
            looping,
            measured_resampling,
            measured_matrix,
            stream_completion,
            false,
            out,
            callback,
            zone_send,
            extra,
        ))
    }
}

/// Mixes and advances a source's one-shot voices while `store` is already held (all voices
/// non-streamed).
#[allow(clippy::too_many_arguments)]
fn render_one_shot_voices_with_store(
    source: &mut Source,
    store: &ClipStore,
    out: &mut [f32],
    n: usize,
    t0: u64,
    pitch: PlaybackPitch,
    rate: u32,
    gains: &VoiceGains,
    audible: bool,
    stream_completion: bool,
    callback: Option<Callback>,
    mut zone_send: Option<&mut ZoneSend<'_>>,
    mut extra: Option<&mut Lanes<'_>>,
    retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
) -> Option<u64> {
    if source.one_shots.is_empty() {
        return None;
    }
    let mut finished_at: Option<u64> = None;
    let measured_resampling = source.params.has(source_flags::DECODED_RESAMPLING);
    let measured_matrix = source.params.has(source_flags::SPATIAL_STEREO);
    let has_pcm16 = !store.clip_pcm16.is_empty();
    source.one_shots.retain_mut(|voice| {
        let clip = store.clips.get(&voice.clip);
        let pcm16 = if has_pcm16 {
            store.clip_pcm16.get(&voice.clip).map(Vec::as_slice)
        } else {
            None
        };
        let Ok(finished) = render_decoded_voice_with_gains(
            voice,
            clip,
            pcm16,
            gains,
            n,
            t0,
            pitch,
            rate,
            false,
            measured_resampling,
            measured_matrix,
            stream_completion,
            audible.then_some(&mut *out),
            callback,
            zone_send.as_deref_mut(),
            extra.as_deref_mut().filter(|_| audible),
        ) else {
            source.input_rejected = true;
            if voice.stream_token != 0 {
                source.completed_shots.push(CompletedVoice {
                    end: 0,
                    stream_token: voice.stream_token,
                    stream_released: false,
                    rejected: true,
                });
            }
            retire_voice_stream(voice, retire);
            return false;
        };
        if let Some(end) = finished {
            finished_at = Some(finished_at.map_or(end, |previous| previous.max(end)));
            if source.component_playback {
                source.completed_shots.push(CompletedVoice {
                    end: source.completion_frontier,
                    stream_token: voice.stream_token,
                    stream_released: false,
                    rejected: false,
                });
            }
            retire_voice_stream(voice, retire);
        }
        finished.is_none()
    });
    finished_at
}

/// Mixes and advances a source's one-shot voices; returns the latest frame one ended at.
#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn render_one_shot_voices(
    source: &mut Source,
    clip_store: &RwLock<ClipStore>,
    nonblocking: bool,
    out: &mut [f32],
    n: usize,
    t0: u64,
    pitch: PlaybackPitch,
    rate: u32,
    gains: &VoiceGains,
    audible: bool,
    stream_completion: bool,
    callback: Option<Callback>,
    mut zone_send: Option<&mut ZoneSend<'_>>,
    mut extra: Option<&mut Lanes<'_>>,
    retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
) -> Option<u64> {
    if source.one_shots.is_empty() {
        return None;
    }
    if source.one_shots.iter().all(|v| v.stream.is_none()) {
        let Some(store) = read_clip_store_guard(clip_store, nonblocking) else {
            return None;
        };
        return render_one_shot_voices_with_store(
            source,
            &store,
            out,
            n,
            t0,
            pitch,
            rate,
            gains,
            audible,
            stream_completion,
            callback,
            zone_send,
            extra,
            retire,
        );
    }
    let mut finished_at: Option<u64> = None;
    let measured_resampling = source.params.has(source_flags::DECODED_RESAMPLING);
    let measured_matrix = source.params.has(source_flags::SPATIAL_STEREO);
    source.one_shots.retain_mut(|voice| {
        let target_info = {
            let Some(store) = read_clip_store_guard(clip_store, nonblocking) else {
                // Contended clip store on the RT thread: keep voice intact and retry next block.
                return true;
            };
            voice_target(gains, store.clips.get(&voice.clip))
        };
        let Some((target, entries, inputs)) = target_info else {
            source.input_rejected = true;
            if voice.stream_token != 0 {
                source.completed_shots.push(CompletedVoice {
                    end: 0,
                    stream_token: voice.stream_token,
                    stream_released: false,
                    rejected: true,
                });
            }
            retire_voice_stream(voice, retire);
            return false;
        };
        let finished = render_voice_locked(
            voice,
            clip_store,
            nonblocking,
            n,
            t0,
            pitch,
            rate,
            &target[..entries],
            entries,
            inputs,
            false,
            measured_resampling,
            measured_matrix,
            stream_completion,
            audible.then_some(&mut *out),
            callback,
            zone_send.as_deref_mut(),
            extra.as_deref_mut().filter(|_| audible),
        );
        if let Some(end) = finished {
            finished_at = Some(finished_at.map_or(end, |previous| previous.max(end)));
            if source.component_playback {
                source.completed_shots.push(CompletedVoice {
                    end: source.completion_frontier,
                    stream_token: voice.stream_token,
                    stream_released: false,
                    rejected: false,
                });
            }
            retire_voice_stream(voice, retire);
        }
        finished.is_none()
    });
    finished_at
}

/// Advance decoded voices and accumulate their PCM without invoking the source filter.
#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn render_source_voices(
    source: &mut Source,
    clip_store: &RwLock<ClipStore>,
    nonblocking: bool,
    out: &mut [f32],
    n: usize,
    t0: u64,
    pitch: PlaybackPitch,
    rate: u32,
    gains: &VoiceGains,
    looping: bool,
    audible: bool,
    stream_completion: bool,
    callback: Option<Callback>,
    mut zone_send: Option<&mut ZoneSend<'_>>,
    mut extra: Option<&mut Lanes<'_>>,
    retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
) -> Option<u64> {
    if source.main.is_none() && source.one_shots.is_empty() {
        return None;
    }
    let any_stream = source.main.as_ref().is_some_and(|v| v.stream.is_some())
        || source.one_shots.iter().any(|v| v.stream.is_some());
    if !any_stream {
        let Some(store) = read_clip_store_guard(clip_store, nonblocking) else {
            return None;
        };
        let mut finished_at: Option<u64> = None;
        let measured_resampling = source.params.has(source_flags::DECODED_RESAMPLING);
        let measured_matrix = source.params.has(source_flags::SPATIAL_STEREO);
        let has_pcm16 = !store.clip_pcm16.is_empty();
        let mut reject_main = false;
        if let Some(main) = &mut source.main {
            let clip = store.clips.get(&main.clip);
            if gains.input_mode.rejects(clip) {
                reject_main = true;
            } else if main.clip != 0 {
                let pcm16 = if has_pcm16 {
                    store.clip_pcm16.get(&main.clip).map(Vec::as_slice)
                } else {
                    None
                };
                if let Ok(Some(end)) = render_decoded_voice_with_gains(
                    main,
                    clip,
                    pcm16,
                    gains,
                    n,
                    t0,
                    pitch,
                    rate,
                    looping,
                    measured_resampling,
                    measured_matrix,
                    stream_completion,
                    audible.then_some(&mut *out),
                    callback,
                    zone_send.as_deref_mut(),
                    extra.as_deref_mut().filter(|_| audible),
                ) {
                    finished_at = Some(end);
                    let end_position = if stream_completion {
                        main.completion_position(clip)
                    } else {
                        main.position
                    };
                    source.pending_position = if source.component_playback {
                        end_position
                    } else {
                        0.0
                    };
                    if source.component_playback {
                        source.completed_main = Some(CompletedVoice {
                            end: source.completion_frontier,
                            stream_token: main.stream_token,
                            stream_released: false,
                            rejected: false,
                        });
                    }
                    retire_voice_stream(main, retire);
                    source.main = None;
                }
            }
        }
        if reject_main {
            let rejected_token = source.main.take().map_or(0, |mut v| {
                retire_voice_stream(&mut v, retire);
                v.stream_token
            });
            source.pending_position = 0.0;
            source.saved_seek_position = 0.0;
            source.completed_main = (rejected_token != 0).then_some(CompletedVoice {
                end: 0,
                stream_token: rejected_token,
                stream_released: false,
                rejected: true,
            });
            source.input_rejected = true;
        }
        let shots_end = render_one_shot_voices_with_store(
            source,
            &store,
            out,
            n,
            t0,
            pitch,
            rate,
            gains,
            audible,
            stream_completion,
            callback,
            zone_send,
            extra,
            retire,
        );
        return finished_at.max(shots_end);
    }
    let mut finished_at: Option<u64> = None;
    let measured_resampling = source.params.has(source_flags::DECODED_RESAMPLING);
    let measured_matrix = source.params.has(source_flags::SPATIAL_STEREO);
    let mut store_contended = false;
    let main_target = source.main.as_ref().and_then(|voice| {
        let Some(store) = read_clip_store_guard(clip_store, nonblocking) else {
            store_contended = true;
            return None;
        };
        voice_target(gains, store.clips.get(&voice.clip))
    });
    if source.main.is_some() && main_target.is_none() && !store_contended {
        let rejected_token = source.main.take().map_or(0, |mut v| {
            retire_voice_stream(&mut v, retire);
            v.stream_token
        });
        source.pending_position = 0.0;
        source.saved_seek_position = 0.0;
        source.completed_main = (rejected_token != 0).then_some(CompletedVoice {
            end: 0,
            stream_token: rejected_token,
            stream_released: false,
            rejected: true,
        });
        source.input_rejected = true;
    }
    if let Some(main) = &mut source.main
        && main.clip != 0
        && let Some((target, entries, inputs)) = main_target
    {
        if let Some(end) = render_voice_locked(
            main,
            clip_store,
            nonblocking,
            n,
            t0,
            pitch,
            rate,
            &target[..entries],
            entries,
            inputs,
            looping,
            measured_resampling,
            measured_matrix,
            stream_completion,
            audible.then_some(&mut *out),
            callback,
            zone_send.as_deref_mut(),
            extra.as_deref_mut().filter(|_| audible),
        ) {
            finished_at = Some(end);
            let end_position = if stream_completion {
                if let Some(store) = read_clip_store_guard(clip_store, nonblocking) {
                    main.completion_position(store.clips.get(&main.clip))
                } else {
                    main.completion_position(None)
                }
            } else {
                main.position
            };
            source.pending_position = if source.component_playback {
                end_position
            } else {
                0.0
            };
            if source.component_playback {
                source.completed_main = Some(CompletedVoice {
                    end: source.completion_frontier,
                    stream_token: main.stream_token,
                    stream_released: false,
                    rejected: false,
                });
            }
            retire_voice_stream(main, retire);
            source.main = None;
        }
    }
    let shots_end = render_one_shot_voices(
        source,
        clip_store,
        nonblocking,
        out,
        n,
        t0,
        pitch,
        rate,
        gains,
        audible,
        stream_completion,
        callback,
        zone_send,
        extra,
        retire,
    );
    finished_at.max(shots_end)
}
