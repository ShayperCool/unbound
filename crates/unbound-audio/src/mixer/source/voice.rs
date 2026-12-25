use super::super::*;

#[derive(Clone, Copy)]
pub(in crate::mixer) struct PlaybackPitch {
    pub(in crate::mixer) source: f32,
    pub(in crate::mixer) group: f32,
    pub(in crate::mixer) doppler: f32,
}

impl PlaybackPitch {
    pub(in crate::mixer) fn for_clip(self, clip: &Clip, stream_completion: bool) -> Self {
        if stream_completion && clip.disallows_negative_pitch && self.source < 0.0 {
            Self {
                source: 0.0,
                ..self
            }
        } else {
            self
        }
    }

    pub(in crate::mixer) fn step(
        self,
        clip_rate: u32,
        output_rate: u32,
        measured: bool,
        resampling: bool,
    ) -> f64 {
        if measured {
            // Decoded playback uses a single-precision frequency, limited to 1 MHz,
            // before accumulating phase in f64 (audiodistortion rate/extreme controls).
            const MAX_DECODED_FREQUENCY: f32 = 1_000_000.0;
            let frequency = clip_rate as f32 * self.source * self.doppler * self.group;
            (frequency.clamp(-MAX_DECODED_FREQUENCY, MAX_DECODED_FREQUENCY) / output_rate as f32)
                as f64
        } else {
            let pitch = self.source as f64 * self.group as f64 * self.doppler as f64;
            if resampling {
                pitch * (clip_rate as f32 / output_rate as f32) as f64
            } else {
                pitch * clip_rate as f64 / output_rate as f64
            }
        }
    }
}

#[derive(Debug, Default)]
pub(in crate::mixer) struct ZoneSendState {
    pub(in crate::mixer) until: u64,
    pub(in crate::mixer) next_at: u64,
    pub(in crate::mixer) next_position: f64,
    pub(in crate::mixer) end_at: u64,
    pub(in crate::mixer) looping: bool,
    pub(in crate::mixer) step: f64,
    pub(in crate::mixer) include: bool,
    pub(in crate::mixer) gain: Option<ParameterRamp>,
    pub(in crate::mixer) return_id: Option<u64>,
}

impl ZoneSendState {
    pub(in crate::mixer) fn connection_gain(
        &mut self,
        gain: f32,
        return_id: u64,
        already_playing: bool,
    ) -> f32 {
        if self.return_id != Some(return_id) {
            self.return_id = Some(return_id);
            self.gain = Some(ParameterRamp::new(if already_playing { 0.0 } else { gain }));
        }
        self.gain
            .as_mut()
            .expect("prepared zone connection")
            .next(gain, VOICE_GAIN_RAMP_FRAMES)
    }
}

/// Reused zone input receives each decoded voice before source components.
pub(in crate::mixer) struct ZoneSend<'a> {
    pub(in crate::mixer) return_id: u64,
    pub(in crate::mixer) samples: &'a mut [f32],
    pub(in crate::mixer) extra: Option<Lanes<'a>>,
    pub(in crate::mixer) gain: f32,
    pub(in crate::mixer) buffer_size: u64,
}

/// A naturally completing voice omits its entire last DSP buffer from the zone send.
/// Predict with the same additions as playback, including partial device periods, so a
/// fractional cursor near an endpoint cannot select a different buffer.
pub(in crate::mixer) fn voice_finishes_before(
    voice: &Voice,
    clip: &Clip,
    step: f64,
    start: u64,
    end: u64,
    looping: bool,
) -> bool {
    if looping && voice.end_at >= end {
        return false;
    }
    let mut position = voice.position;
    let origin = voice
        .stream
        .as_ref()
        .map_or(0.0, |stream| stream.origin as f64);
    for dsp in start..end {
        if dsp < voice.start_at {
            continue;
        }
        if dsp >= voice.end_at {
            return true;
        }
        position += if voice.stream.is_some() {
            step.abs()
        } else {
            step
        };
        if !looping && (position + origin >= clip.frames as f64 || position < 0.0) {
            return true;
        }
    }
    false
}

/// A voice's input frame at its position: `inputs` channels when wider than stereo, else the
/// stereo pair (a stream's pair as its reader folds it).
#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn voice_frame(
    voice: &mut Voice,
    clip: &Clip,
    pcm16: Option<&[i16]>,
    inputs: usize,
    looping: bool,
    measured_matrix: bool,
    measured_resampling: bool,
    callback: Option<Callback>,
) -> [f32; MAX_INPUT_CHANNELS] {
    if let Some(stream) = &mut voice.stream {
        let i = voice.position.floor();
        let frac = (voice.position - i) as f32;
        let i = i as u64;
        stream.ensure(i + 1, clip, voice.clip, looping, callback);
        let mut input = [0.0; MAX_INPUT_CHANNELS];
        if inputs > 2 {
            let (first, next) = (stream.frames(i, inputs), stream.frames(i + 1, inputs));
            for (value, (a, b)) in input.iter_mut().zip(first.iter().zip(&next)) {
                *value = a + (b - a) * frac;
            }
        } else {
            let (l0, r0) = stream.frame(i, clip.channels);
            let (l1, r1) = stream.frame(i + 1, clip.channels);
            input[0] = l0 + (l1 - l0) * frac;
            input[1] = r0 + (r1 - r0) * frac;
        }
        input
    } else if inputs > 2 {
        decoded_voice_frame::<MAX_INPUT_CHANNELS>(
            clip,
            pcm16,
            voice.position,
            looping,
            measured_matrix,
            measured_resampling,
        )
    } else {
        let [left, right] = decoded_voice_frame::<2>(
            clip,
            pcm16,
            voice.position,
            looping,
            measured_matrix,
            measured_resampling,
        );
        let mut input = [0.0; MAX_INPUT_CHANNELS];
        input[0] = left;
        input[1] = right;
        input
    }
}

/// Moves a voice one output frame on; true when a non-looping voice reached its clip's end.
pub(in crate::mixer) fn advance_voice(
    voice: &mut Voice,
    clip: &Clip,
    step: f64,
    looping: bool,
) -> bool {
    let frames = clip.frames as f64;
    if let Some(stream) = &mut voice.stream {
        voice.position += step.abs();
        stream.trim(voice.position, clip.channels);
        // A non-looping stream ends at the end of the clip.
        !looping && voice.position + stream.origin as f64 >= frames
    } else {
        voice.position += step;
        if voice.position >= frames || voice.position < 0.0 {
            if !looping {
                return true;
            }
            voice.position = voice.position.rem_euclid(frames);
        }
        false
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn render_voice_locked(
    voice: &mut Voice,
    clip_store: &RwLock<ClipStore>,
    nonblocking: bool,
    n: usize,
    t0: u64,
    pitch: PlaybackPitch,
    out_rate: u32,
    target: Matrix,
    entries: usize,
    inputs: usize,
    looping: bool,
    measured_resampling: bool,
    measured_matrix: bool,
    stream_completion: bool,
    out: Option<&mut [f32]>,
    callback: Option<Callback>,
    zone_send: Option<&mut ZoneSend<'_>>,
    extra: Option<&mut Lanes<'_>>,
) -> Option<u64> {
    if voice.stream.is_some() {
        let clip = {
            let store = read_clip_store_guard(clip_store, nonblocking)?;
            store.clips.get(&voice.clip).map(stream_clip_snapshot)
        };
        return render_voice(
            voice,
            clip.as_ref(),
            None,
            n,
            t0,
            pitch,
            out_rate,
            target,
            entries,
            inputs,
            looping,
            measured_resampling,
            measured_matrix,
            stream_completion,
            out,
            callback,
            zone_send,
            extra,
        );
    }
    let store = read_clip_store_guard(clip_store, nonblocking)?;
    render_voice(
        voice,
        store.clips.get(&voice.clip),
        store.clip_pcm16.get(&voice.clip).map(Vec::as_slice),
        n,
        t0,
        pitch,
        out_rate,
        target,
        entries,
        inputs,
        looping,
        measured_resampling,
        measured_matrix,
        stream_completion,
        out,
        callback,
        zone_send,
        extra,
    )
}

#[inline]
pub(in crate::mixer) fn retire_voice_stream(
    voice: &mut Voice,
    retire: Option<&crate::queue::LockFreeQueue<crate::queue::RetiredPayload>>,
) {
    if let (Some(retire), Some(stream)) = (retire, voice.stream.take()) {
        retire.push(crate::queue::RetiredPayload::Stream(stream));
    }
}

/// Resample decoded input lanes before their channel matrix, sharing the existing
/// boundary and arithmetic rules between ordinary and six-input voices.
pub(in crate::mixer) fn decoded_voice_frame<const CHANNELS: usize>(
    clip: &Clip,
    pcm16: Option<&[i16]>,
    position: f64,
    looping: bool,
    measured_matrix: bool,
    measured_resampling: bool,
) -> [f32; CHANNELS] {
    if clip.frames == 0 {
        return [0.0; CHANNELS];
    }
    let integer = position.floor();
    let fraction = (position - integer) as f32;
    let first = integer as i64;
    let fetch = |index: i64| {
        let index = if index >= 0 && (index as usize) < clip.frames {
            index as usize
        } else if looping || measured_matrix {
            index.rem_euclid(clip.frames as i64) as usize
        } else if measured_resampling {
            index.clamp(0, clip.frames as i64 - 1) as usize
        } else {
            return [0.0; CHANNELS];
        };
        clip.frame::<CHANNELS>(index, pcm16)
    };
    let a = fetch(first);
    let b = fetch(first + 1);
    std::array::from_fn(|channel| {
        if measured_matrix {
            a[channel] * (1.0 - fraction) + b[channel] * fraction
        } else {
            a[channel] + (b[channel] - a[channel]) * fraction
        }
    })
}

/// Mixes `n` frames of a voice into `out` (stereo) when given, and advances it either way.
/// Returns the absolute frame just after the voice ends, or None while it still runs.
#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn render_voice(
    voice: &mut Voice,
    clip: Option<&Clip>,
    pcm16: Option<&[i16]>,
    n: usize,
    t0: u64,
    pitch: PlaybackPitch,
    out_rate: u32,
    target: Matrix,
    entries: usize,
    inputs: usize,
    looping: bool,
    measured_resampling: bool,
    measured_matrix: bool,
    stream_completion: bool,
    mut out: Option<&mut [f32]>,
    callback: Option<Callback>,
    mut zone_send: Option<&mut ZoneSend<'_>>,
    mut extra: Option<&mut Lanes<'_>>,
) -> Option<u64> {
    let Some(clip) = clip else {
        return Some(t0);
    };
    if voice.paused || !voice.submitted {
        return None;
    }
    if clip.frames == 0 {
        return Some(t0);
    }
    if voice.fresh {
        voice.matrix = target;
        voice.fade_delta = target;
        voice.fresh = false;
    }
    if measured_matrix && voice.matrix != target {
        for i in 0..entries {
            voice.fade_delta[i] = target[i] - voice.fade_matrix[i];
        }
        voice.fade_frames = 0;
    }
    let from = voice.matrix;
    voice.matrix = target;
    let clamped_negative = stream_completion && clip.disallows_negative_pitch && pitch.source < 0.0;
    let voice_pitch = pitch.for_clip(clip, stream_completion);
    if clamped_negative {
        out = None;
        zone_send = None;
        extra = None;
    }
    let step = voice_pitch.step(
        clip.rate,
        out_rate,
        measured_matrix && voice.stream.is_none(),
        measured_resampling && voice.stream.is_none(),
    );
    if zone_send.is_some()
        && (voice.zone_send.next_at != t0
            || voice.zone_send.next_position != voice.position
            || voice.zone_send.step != step
            || voice.zone_send.end_at != voice.end_at
            || voice.zone_send.looping != looping)
    {
        voice.zone_send.until = 0;
    }
    if out.is_none() && voice.stream.is_none() && zone_send.is_none() {
        return move_unheard_voice(voice, clip, n, t0, step, looping, measured_matrix, entries);
    }
    if measured_matrix
        && n > 0
        && voice.stream.is_none()
        && zone_send.is_none()
        && extra.is_none()
        && inputs == 2
        && entries == 4
        && voice.fade_frames >= VOICE_GAIN_RAMP_FRAMES
        && t0 >= voice.start_at
        && t0.saturating_add(n as u64) <= voice.end_at
        && step > 0.0
        && (clip.channels == 1 || clip.channels == 2)
        && clip.frames >= 2
        && (clip.samples.len() >= clip.frames * clip.channels
            || pcm16.is_some_and(|s| s.len() >= clip.frames * clip.channels))
        && voice.position >= 0.0
        && voice.position + step * (n as f64) < (clip.frames - 2) as f64
        && let Some(out_buf) = out.as_deref_mut()
        && out_buf.len() >= n * 2
    {
        let m0 = voice.fade_matrix[0];
        let m1 = voice.fade_matrix[1];
        let m2 = voice.fade_matrix[2];
        let m3 = voice.fade_matrix[3];
        let v = voice.volume_scale;
        let mut pos = voice.position;
        if (m0 == 0.0 && m1 == 0.0 && m2 == 0.0 && m3 == 0.0) || v == 0.0 {
            for _ in 0..n {
                pos += step;
            }
        } else if let Some(samples) = pcm16 {
            if clip.channels == 1 {
                for f in 0..n {
                    let integer = pos.floor();
                    let fraction = (pos - integer) as f32;
                    let idx = integer as usize;
                    let a = samples[idx] as f32 * PCM16_INV_SCALE;
                    let b = samples[idx + 1] as f32 * PCM16_INV_SCALE;
                    let s = a * (1.0 - fraction) + b * fraction;
                    let left = (m0 * s + m1 * s) * v;
                    let right = (m2 * s + m3 * s) * v;
                    out_buf[f * 2] += left;
                    out_buf[f * 2 + 1] += right;
                    pos += step;
                }
            } else {
                for f in 0..n {
                    let integer = pos.floor();
                    let fraction = (pos - integer) as f32;
                    let base = (integer as usize) * 2;
                    let one_minus = 1.0 - fraction;
                    let s0 = (samples[base] as f32 * PCM16_INV_SCALE) * one_minus
                        + (samples[base + 2] as f32 * PCM16_INV_SCALE) * fraction;
                    let s1 = (samples[base + 1] as f32 * PCM16_INV_SCALE) * one_minus
                        + (samples[base + 3] as f32 * PCM16_INV_SCALE) * fraction;
                    let left = (m0 * s0 + m1 * s1) * v;
                    let right = (m2 * s0 + m3 * s1) * v;
                    out_buf[f * 2] += left;
                    out_buf[f * 2 + 1] += right;
                    pos += step;
                }
            }
        } else if clip.channels == 1 {
            let samples = &clip.samples;
            for f in 0..n {
                let integer = pos.floor();
                let fraction = (pos - integer) as f32;
                let idx = integer as usize;
                let s = samples[idx] * (1.0 - fraction) + samples[idx + 1] * fraction;
                let left = (m0 * s + m1 * s) * v;
                let right = (m2 * s + m3 * s) * v;
                out_buf[f * 2] += left;
                out_buf[f * 2 + 1] += right;
                pos += step;
            }
        } else {
            let samples = &clip.samples;
            for f in 0..n {
                let integer = pos.floor();
                let fraction = (pos - integer) as f32;
                let base = (integer as usize) * 2;
                let one_minus = 1.0 - fraction;
                let s0 = samples[base] * one_minus + samples[base + 2] * fraction;
                let s1 = samples[base + 1] * one_minus + samples[base + 3] * fraction;
                let left = (m0 * s0 + m1 * s1) * v;
                let right = (m2 * s0 + m3 * s1) * v;
                out_buf[f * 2] += left;
                out_buf[f * 2 + 1] += right;
                pos += step;
            }
        }
        voice.position = pos;
        voice.rendered = true;
        voice.zone_send.next_at = t0 + n as u64;
        voice.zone_send.next_position = voice.position;
        return None;
    }
    let inv_n = 1.0 / n as f32;
    // The ramped gains of a voice without the measured matrix ramp, frame by frame.
    let mut ramp = [0.0; MATRIX_ENTRIES];
    for f in 0..n {
        let dsp = t0 + f as u64;
        if dsp < voice.start_at {
            // The scheduled route has already started processing silence. Its
            // startup matrix ramp elapses before the decoded clip becomes audible.
            voice.advance_fade(measured_matrix, entries);
            continue;
        }
        if dsp >= voice.end_at {
            return Some(dsp);
        }
        if let Some(send) = zone_send.as_ref()
            && dsp >= voice.zone_send.until
        {
            let until = (dsp / send.buffer_size + 1) * send.buffer_size;
            voice.zone_send.include =
                !voice_finishes_before(voice, clip, step, dsp, until, looping);
            voice.zone_send.until = until;
            voice.zone_send.step = step;
            voice.zone_send.end_at = voice.end_at;
            voice.zone_send.looping = looping;
        }
        // Nothing hears a voice without an output buffer: every consumer of its frame is in the
        // output branch below (a zone send's bookkeeping runs above).
        let input = if out.is_none() && voice.stream.is_none() {
            [0.0; MAX_INPUT_CHANNELS]
        } else {
            voice_frame(
                voice,
                clip,
                pcm16,
                inputs,
                looping,
                measured_matrix,
                measured_resampling,
                callback,
            )
        };
        if let Some(out) = out.as_deref_mut() {
            let t = (f + 1) as f32 * inv_n;
            let m = if measured_matrix {
                &voice.fade_matrix
            } else {
                for i in 0..entries {
                    ramp[i] = from[i] + (target[i] - from[i]) * t;
                }
                if voice.fade_frames < VOICE_GAIN_RAMP_FRAMES {
                    for (i, gain) in ramp[..entries].iter_mut().enumerate() {
                        *gain = if *gain == voice.fade_delta[i] {
                            voice.fade_matrix[i]
                        } else if voice.fade_delta[i] != 0.0 {
                            (*gain / voice.fade_delta[i]) * voice.fade_matrix[i]
                        } else {
                            *gain * voice.fade_frames as f32 / VOICE_GAIN_RAMP_FRAMES as f32
                        };
                    }
                }
                &ramp
            };
            let v = voice.volume_scale;
            let left = matrix_output(m, &input, inputs, 0) * v;
            let right = matrix_output(m, &input, inputs, 1) * v;
            out[f * 2] += left;
            out[f * 2 + 1] += right;
            if let Some(lanes) = extra.as_deref_mut() {
                for channel in 0..entries / inputs - 2 {
                    lanes.add(
                        channel,
                        f,
                        matrix_output(m, &input, inputs, 2 + channel) * v,
                    );
                }
            }
            if let Some(send) = zone_send.as_deref_mut() {
                // Zone send changes use the same 64-frame connection ramp as voice gains.
                // Unity 6000.0.71f1, tests/projects/audioreverb live bypass controls.
                let gain =
                    voice
                        .zone_send
                        .connection_gain(send.gain, send.return_id, voice.rendered);
                if voice.zone_send.include {
                    send.samples[f * 2] += left * gain;
                    send.samples[f * 2 + 1] += right * gain;
                    if let Some(lanes) = send.extra.as_mut() {
                        for channel in 0..lanes.channels {
                            let value = matrix_output(m, &input, inputs, 2 + channel) * v;
                            lanes.add(channel, f, value * gain);
                        }
                    }
                }
            }
        }
        voice.advance_fade(measured_matrix, entries);
        voice.rendered = true;
        if advance_voice(voice, clip, step, looping) {
            return Some(dsp + 1);
        }
    }
    voice.zone_send.next_at = t0 + n as u64;
    voice.zone_send.next_position = voice.position;
    None
}
