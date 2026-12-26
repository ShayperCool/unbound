use super::super::*;

/// True when a source has no filters, plugins, output ring, component chain, or streamed voices,
/// so when unheard its decoded voices can advance analytically without touching any PCM buffer.
pub(in crate::mixer) fn is_simple_unheard_source(
    source: &Source,
    filter: bool,
    has_queued: bool,
    tail: bool,
) -> bool {
    let flags = source.params.flags;
    if filter
        || has_queued
        || tail
        || !source.chain.filters.is_empty()
        || source.output.is_some()
        || flags & source_flags::KEEP_OUTPUT != 0
        || (source.spatializer_dsp.is_some() && flags & source_flags::SPATIALIZE != 0)
        || source.ambisonic_dsp.is_some()
    {
        return false;
    }
    if source.main.as_ref().is_some_and(|v| v.stream.is_some()) {
        return false;
    }
    source.one_shots.iter().all(|v| v.stream.is_none())
}

/// Computes the same DSP completion frontier that `BLOCK`-sized chunking would record for a voice
/// ending on `ended_dsp` inside `[t0, t0 + n)`.
pub(in crate::mixer) fn completion_frontier_for(
    t0: u64,
    n: usize,
    ended_dsp: u64,
    dsp_frames: u64,
) -> u64 {
    let block_end = (t0 + ((ended_dsp.saturating_sub(t0)) / BLOCK as u64 + 1) * BLOCK as u64)
        .min(t0 + n as u64);
    block_end.div_ceil(dsp_frames) * dsp_frames
}

/// Advances all unheard decoded voices of a simple source across `n` frames without touching any
/// PCM buffers, matching `render_source_voices` state transitions and completion frontiers.
#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn advance_unheard_source_voices(
    source: &mut Source,
    clips: &HashMap<u64, Clip>,
    n: usize,
    t0: u64,
    dsp_frames: u64,
    pitch: PlaybackPitch,
    out_rate: u32,
    gains: &VoiceGains,
    looping: bool,
    stream_completion: bool,
    retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
) {
    let measured_resampling = source.params.has(source_flags::DECODED_RESAMPLING);
    let measured_matrix = source.params.has(source_flags::SPATIAL_STEREO);
    let main_target = source
        .main
        .as_ref()
        .and_then(|voice| voice_target(gains, clips.get(&voice.clip)));
    if source.main.is_some() && main_target.is_none() {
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
        && let Some((target, entries, _inputs)) = main_target
    {
        let clip = clips.get(&main.clip);
        let finished = advance_unheard_voice(
            main,
            clip,
            n,
            t0,
            pitch,
            out_rate,
            &target[..entries],
            entries,
            looping,
            measured_resampling,
            measured_matrix,
            stream_completion,
        );
        if let Some((_end, ended_dsp)) = finished {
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
                    end: completion_frontier_for(t0, n, ended_dsp, dsp_frames),
                    stream_token: main.stream_token,
                    stream_released: false,
                    rejected: false,
                });
            }
            retire_voice_stream(main, retire);
            source.main = None;
        }
    }
    source.one_shots.retain_mut(|voice| {
        let Some((target, entries, _inputs)) = voice_target(gains, clips.get(&voice.clip)) else {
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
        let clip = clips.get(&voice.clip);
        let finished = advance_unheard_voice(
            voice,
            clip,
            n,
            t0,
            pitch,
            out_rate,
            &target[..entries],
            entries,
            false,
            measured_resampling,
            measured_matrix,
            stream_completion,
        );
        if let Some((_end, ended_dsp)) = finished {
            if source.component_playback {
                source.completed_shots.push(CompletedVoice {
                    end: completion_frontier_for(t0, n, ended_dsp, dsp_frames),
                    stream_token: voice.stream_token,
                    stream_released: false,
                    rejected: false,
                });
            }
            retire_voice_stream(voice, retire);
        }
        finished.is_none()
    });
}

#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn advance_unheard_voice(
    voice: &mut Voice,
    clip: Option<&Clip>,
    n: usize,
    t0: u64,
    pitch: PlaybackPitch,
    out_rate: u32,
    target: &[f32],
    entries: usize,
    looping: bool,
    measured_resampling: bool,
    measured_matrix: bool,
    stream_completion: bool,
) -> Option<(u64, u64)> {
    let Some(clip) = clip else {
        return Some((t0, t0));
    };
    if voice.paused || !voice.submitted {
        return None;
    }
    if clip.frames == 0 {
        return Some((t0, t0));
    }
    if voice.fresh {
        voice.matrix[..entries].copy_from_slice(target);
        voice.fade_delta[..entries].copy_from_slice(target);
        voice.fresh = false;
    }
    if measured_matrix && &voice.matrix[..entries] != target {
        for i in 0..entries {
            voice.fade_delta[i] = target[i] - voice.fade_matrix[i];
        }
        voice.fade_frames = 0;
    }
    voice.matrix[..entries].copy_from_slice(target);
    let voice_pitch = pitch.for_clip(clip, stream_completion);
    let step = voice_pitch.step(
        clip.rate,
        out_rate,
        measured_matrix && voice.stream.is_none(),
        measured_resampling && voice.stream.is_none(),
    );
    // Invalidate zone send cache so a later virtual-to-real transition recomputes cleanly.
    voice.zone_send.until = 0;
    move_unheard_voice_with_dsp(voice, clip, n, t0, step, looping, measured_matrix, entries)
}

/// A decoded voice nothing hears (virtual, its samples unwanted, or caught up): advances fade,
/// scheduled start/end, and cursor position analytically in O(1) while preserving sample-accurate
/// completion, wrapping, and virtual-to-real handoff.
#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn move_unheard_voice(
    voice: &mut Voice,
    clip: &Clip,
    n: usize,
    t0: u64,
    step: f64,
    looping: bool,
    measured_matrix: bool,
    entries: usize,
) -> Option<u64> {
    move_unheard_voice_with_dsp(voice, clip, n, t0, step, looping, measured_matrix, entries)
        .map(|(end, _)| end)
}

/// Returns `Some((end_frame, ended_dsp))` when the voice finishes during `[t0, t0 + n)`, where
/// `ended_dsp` is the exact DSP frame in `[t0, t0 + n)` that triggered completion.
#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn move_unheard_voice_with_dsp(
    voice: &mut Voice,
    clip: &Clip,
    n: usize,
    t0: u64,
    step: f64,
    looping: bool,
    measured_matrix: bool,
    entries: usize,
) -> Option<(u64, u64)> {
    let t1 = t0 + n as u64;
    if n == 0 {
        voice.zone_send.next_at = t1;
        voice.zone_send.next_position = voice.position;
        return None;
    }
    let pre = voice.start_at.saturating_sub(t0).min(n as u64);
    voice.advance_fade_by(pre, measured_matrix, entries);
    if pre == n as u64 {
        voice.zone_send.next_at = t1;
        voice.zone_send.next_position = voice.position;
        return None;
    }
    let active_start = t0 + pre;
    if active_start >= voice.end_at {
        return Some((active_start, active_start));
    }
    let end_limit = t1.min(voice.end_at);
    let mut play_frames = end_limit - active_start;
    let hits_end_at = voice.end_at < t1;
    let frames = clip.frames as f64;
    voice.rendered = true;

    if !step.is_finite() {
        voice.advance_fade_by(1, measured_matrix, entries);
        voice.position += step;
        if voice.position >= frames || voice.position < 0.0 {
            if !looping {
                return Some((active_start + 1, active_start));
            }
            voice.position = voice.position.rem_euclid(frames);
        }
        voice.advance_fade_by(play_frames - 1, measured_matrix, entries);
        if hits_end_at {
            return Some((voice.end_at, voice.end_at));
        }
        voice.zone_send.next_at = t1;
        voice.zone_send.next_position = voice.position;
        return None;
    }

    if step == 0.0 {
        if voice.position >= frames || voice.position < 0.0 {
            if !looping {
                voice.advance_fade_by(1, measured_matrix, entries);
                return Some((active_start + 1, active_start));
            }
            let wrapped = voice.position.rem_euclid(frames);
            voice.position = if wrapped >= frames { 0.0 } else { wrapped };
        }
        voice.advance_fade_by(play_frames, measured_matrix, entries);
        if hits_end_at {
            return Some((voice.end_at, voice.end_at));
        }
        voice.zone_send.next_at = t1;
        voice.zone_send.next_position = voice.position;
        return None;
    }

    if looping {
        voice.advance_fade_by(play_frames, measured_matrix, entries);
        let next = voice.position + (play_frames as f64) * step;
        if next >= frames || next < 0.0 {
            let wrapped = next.rem_euclid(frames);
            voice.position = if wrapped >= frames { 0.0 } else { wrapped };
        } else {
            voice.position = next;
        }
        if hits_end_at {
            return Some((voice.end_at, voice.end_at));
        }
        voice.zone_send.next_at = t1;
        voice.zone_send.next_position = voice.position;
        return None;
    }

    // Non-looping with finite non-zero step. Handle an out-of-range starting cursor (including
    // reverse playback starting at `position == frames`) with one exact step first.
    let mut cursor_dsp = active_start;
    if voice.position < 0.0 || voice.position >= frames {
        voice.advance_fade_by(1, measured_matrix, entries);
        voice.position += step;
        if voice.position >= frames || voice.position < 0.0 {
            return Some((cursor_dsp + 1, cursor_dsp));
        }
        cursor_dsp += 1;
        play_frames -= 1;
        if play_frames == 0 {
            if hits_end_at {
                return Some((voice.end_at, voice.end_at));
            }
            voice.zone_send.next_at = t1;
            voice.zone_send.next_position = voice.position;
            return None;
        }
    }

    // Now `0.0 <= voice.position < frames` and `play_frames >= 1`.
    let remaining_distance = if step > 0.0 {
        frames - voice.position
    } else {
        voice.position
    };
    let est = (remaining_distance / step.abs()).floor();
    if est > play_frames as f64 + 1.0 {
        let next = voice.position + (play_frames as f64) * step;
        if next >= 0.0 && next < frames {
            voice.advance_fade_by(play_frames, measured_matrix, entries);
            voice.position = next;
            if hits_end_at {
                return Some((voice.end_at, voice.end_at));
            }
            voice.zone_send.next_at = t1;
            voice.zone_send.next_position = voice.position;
            return None;
        }
    }

    // Jump to within a couple frames of the boundary, then step the final frames individually so
    // floating-point rounding near `0.0` or `frames` cannot shift the completion frame.
    let jump = if est >= 2.0 {
        ((est - 2.0).min(play_frames as f64)) as u64
    } else {
        0
    };
    if jump > 0 {
        let jumped = voice.position + (jump as f64) * step;
        if jumped >= 0.0 && jumped < frames {
            voice.advance_fade_by(jump, measured_matrix, entries);
            voice.position = jumped;
            cursor_dsp += jump;
            play_frames -= jump;
        }
    }
    for i in 0..play_frames {
        voice.advance_fade_by(1, measured_matrix, entries);
        voice.position += step;
        if voice.position >= frames || voice.position < 0.0 {
            let dsp = cursor_dsp + i;
            return Some((dsp + 1, dsp));
        }
    }
    if hits_end_at {
        return Some((voice.end_at, voice.end_at));
    }
    voice.zone_send.next_at = t1;
    voice.zone_send.next_position = voice.position;
    None
}
