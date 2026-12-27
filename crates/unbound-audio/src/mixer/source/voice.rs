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

/// Returns true when a non-looping stream voice reaches the end of its current clip iteration.
///
/// Compressed streams retain a monotonic cumulative `position` across loops, so disabling `loop`
/// mid-iteration after >=1 wrap must finish the current loop cleanly instead of terminating early.
#[inline]
fn stream_reached_end(
    prev_pos: f64,
    next_pos: f64,
    origin: f64,
    frames: f64,
    is_compressed: bool,
) -> bool {
    if !is_compressed {
        return next_pos + origin >= frames;
    }
    if frames <= 0.0 || (prev_pos == 0.0 && origin >= frames) {
        return true;
    }
    if next_pos <= prev_pos {
        return false;
    }
    let prev_total = prev_pos + origin;
    let next_total = next_pos + origin;
    let loop_end = ((prev_total / frames).floor() + 1.0) * frames;
    next_total >= loop_end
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
    let (origin, is_compressed) = voice.stream.as_ref().map_or((0.0, false), |stream| {
        (stream.origin as f64, stream.is_compressed())
    });
    for dsp in start..end {
        if dsp < voice.start_at {
            continue;
        }
        if dsp >= voice.end_at {
            return true;
        }
        let prev = position;
        position += if voice.stream.is_some() {
            step.abs()
        } else {
            step
        };
        if !looping {
            if voice.stream.is_some() {
                if stream_reached_end(prev, position, origin, clip.frames as f64, is_compressed) {
                    return true;
                }
            } else if position >= clip.frames as f64 || position < 0.0 {
                return true;
            }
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
    nonblocking: bool,
) -> [f32; MAX_INPUT_CHANNELS] {
    if let Some(stream) = &mut voice.stream {
        let i = voice.position.floor();
        let frac = (voice.position - i) as f32;
        let i = i as u64;
        stream.ensure(i + 1, clip, voice.clip, looping, callback, nonblocking);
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
        let prev = voice.position;
        voice.position += step.abs();
        stream.trim(voice.position, clip.channels);
        if !looping
            && stream_reached_end(
                prev,
                voice.position,
                stream.origin as f64,
                frames,
                stream.is_compressed(),
            )
        {
            stream.completed_naturally = true;
            true
        } else {
            false
        }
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
    target: &[f32],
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
            nonblocking,
            out,
            callback,
            zone_send,
            extra,
        );
    }
    let store = read_clip_store_guard(clip_store, nonblocking)?;
    let pcm16 = if store.clip_pcm16.is_empty() {
        None
    } else {
        store.clip_pcm16.get(&voice.clip).map(Vec::as_slice)
    };
    render_voice(
        voice,
        store.clips.get(&voice.clip),
        pcm16,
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
        nonblocking,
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
    if let Some(stream) = voice.stream.take() {
        stream.mark_closed();
        if let Some(retire) = retire {
            retire.push(crate::queue::RetiredPayload::Stream(stream));
        }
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

enum StreamFastReader<'a> {
    Compressed(&'a compressed::CompressedRing),
    Callback {
        buf: &'a [f32],
        mask: usize,
        channels: usize,
        read_frame: usize,
        base: u64,
    },
}

impl StreamFastReader<'_> {
    #[inline(always)]
    fn read_stereo(&self, logical_frame: u64) -> (f32, f32) {
        match *self {
            Self::Compressed(ring) => ring.read_stereo(logical_frame),
            Self::Callback {
                buf,
                mask,
                channels,
                read_frame,
                base,
            } => {
                let rel = (logical_frame - base) as usize;
                let slot = (read_frame + rel) & mask;
                let at = slot * channels;
                if channels == 1 {
                    let s = buf[at];
                    (s, s)
                } else {
                    (buf[at], buf[at + 1])
                }
            }
        }
    }

    #[inline(always)]
    fn sample(&self, pos: f64, unity_aligned: bool) -> (f32, f32) {
        if unity_aligned {
            self.read_stereo(pos as u64)
        } else {
            let i = pos.floor();
            let frac = (pos - i) as f32;
            let idx = i as u64;
            let (l0, r0) = self.read_stereo(idx);
            let (l1, r1) = self.read_stereo(idx + 1);
            (l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac)
        }
    }
}

/// Steady-gain stereo/mono streamed/compressed mixing fast path (in-bounds, pre-verified ring
/// window, 2-input stereo output). Preserves bit-exact sample interpolation and position advance.
#[allow(clippy::too_many_arguments)]
#[inline]
fn mix_stream_steady_fast(
    reader: StreamFastReader<'_>,
    out_slice: &mut [f32],
    pos_inout: &mut f64,
    step_abs: f64,
    m0: f32,
    m1: f32,
    m2: f32,
    m3: f32,
    v: f32,
) {
    let count = out_slice.len() / 2;
    if count == 0 {
        return;
    }
    let mut pos = *pos_inout;
    let unity_aligned = step_abs == 1.0 && pos == pos.floor();
    if (m0 == 0.0 && m1 == 0.0 && m2 == 0.0 && m3 == 0.0) || v == 0.0 {
        if unity_aligned {
            pos += count as f64;
        } else {
            for _ in 0..count {
                pos += step_abs;
            }
        }
        *pos_inout = pos;
        return;
    }
    if unity_aligned {
        let mut idx = pos as u64;
        for dst in out_slice.chunks_exact_mut(2) {
            let (s0, s1) = reader.read_stereo(idx);
            dst[0] += (m0 * s0 + m1 * s1) * v;
            dst[1] += (m2 * s0 + m3 * s1) * v;
            idx += 1;
        }
        *pos_inout = pos + count as f64;
    } else {
        for dst in out_slice.chunks_exact_mut(2) {
            let (s0, s1) = reader.sample(pos, false);
            dst[0] += (m0 * s0 + m1 * s1) * v;
            dst[1] += (m2 * s0 + m3 * s1) * v;
            pos += step_abs;
        }
        *pos_inout = pos;
    }
}

/// Steady-gain stereo/mono decoded mixing fast path (in-bounds, positive step, 2-input stereo out).
#[allow(clippy::too_many_arguments)]
#[inline]
fn mix_steady_stereo_fast(
    clip: &Clip,
    pcm16: Option<&[i16]>,
    out_slice: &mut [f32],
    pos_inout: &mut f64,
    step: f64,
    m0: f32,
    m1: f32,
    m2: f32,
    m3: f32,
    v: f32,
    measured_lerp: bool,
) {
    let count = out_slice.len() / 2;
    if count == 0 {
        return;
    }
    let mut pos = *pos_inout;
    if (m0 == 0.0 && m1 == 0.0 && m2 == 0.0 && m3 == 0.0) || v == 0.0 {
        for _ in 0..count {
            pos += step;
        }
        *pos_inout = pos;
        return;
    }
    let unity_aligned = step == 1.0 && pos == pos.floor();
    if unity_aligned {
        let start = pos as usize;
        if let Some(samples) = pcm16 {
            if clip.channels == 1 {
                for (&raw, dst) in samples[start..start + count]
                    .iter()
                    .zip(out_slice.chunks_exact_mut(2))
                {
                    let s = raw as f32 * PCM16_INV_SCALE;
                    dst[0] += (m0 * s + m1 * s) * v;
                    dst[1] += (m2 * s + m3 * s) * v;
                }
            } else {
                for (src, dst) in samples[start * 2..(start + count) * 2]
                    .chunks_exact(2)
                    .zip(out_slice.chunks_exact_mut(2))
                {
                    let s0 = src[0] as f32 * PCM16_INV_SCALE;
                    let s1 = src[1] as f32 * PCM16_INV_SCALE;
                    dst[0] += (m0 * s0 + m1 * s1) * v;
                    dst[1] += (m2 * s0 + m3 * s1) * v;
                }
            }
        } else if clip.channels == 1 {
            for (&s, dst) in clip.samples[start..start + count]
                .iter()
                .zip(out_slice.chunks_exact_mut(2))
            {
                dst[0] += (m0 * s + m1 * s) * v;
                dst[1] += (m2 * s + m3 * s) * v;
            }
        } else {
            for (src, dst) in clip.samples[start * 2..(start + count) * 2]
                .chunks_exact(2)
                .zip(out_slice.chunks_exact_mut(2))
            {
                let s0 = src[0];
                let s1 = src[1];
                dst[0] += (m0 * s0 + m1 * s1) * v;
                dst[1] += (m2 * s0 + m3 * s1) * v;
            }
        }
        *pos_inout = pos + count as f64;
        return;
    }
    if let Some(samples) = pcm16 {
        if clip.channels == 1 {
            if measured_lerp {
                for dst in out_slice.chunks_exact_mut(2) {
                    let idx = pos as usize;
                    let fraction = (pos - idx as f64) as f32;
                    let a = samples[idx] as f32 * PCM16_INV_SCALE;
                    let b = samples[idx + 1] as f32 * PCM16_INV_SCALE;
                    let s = a * (1.0 - fraction) + b * fraction;
                    dst[0] += (m0 * s + m1 * s) * v;
                    dst[1] += (m2 * s + m3 * s) * v;
                    pos += step;
                }
            } else {
                for dst in out_slice.chunks_exact_mut(2) {
                    let idx = pos as usize;
                    let fraction = (pos - idx as f64) as f32;
                    let a = samples[idx] as f32 * PCM16_INV_SCALE;
                    let b = samples[idx + 1] as f32 * PCM16_INV_SCALE;
                    let s = a + (b - a) * fraction;
                    dst[0] += (m0 * s + m1 * s) * v;
                    dst[1] += (m2 * s + m3 * s) * v;
                    pos += step;
                }
            }
        } else if measured_lerp {
            for dst in out_slice.chunks_exact_mut(2) {
                let idx = pos as usize;
                let fraction = (pos - idx as f64) as f32;
                let base = idx * 2;
                let one_minus = 1.0 - fraction;
                let s0 = (samples[base] as f32 * PCM16_INV_SCALE) * one_minus
                    + (samples[base + 2] as f32 * PCM16_INV_SCALE) * fraction;
                let s1 = (samples[base + 1] as f32 * PCM16_INV_SCALE) * one_minus
                    + (samples[base + 3] as f32 * PCM16_INV_SCALE) * fraction;
                dst[0] += (m0 * s0 + m1 * s1) * v;
                dst[1] += (m2 * s0 + m3 * s1) * v;
                pos += step;
            }
        } else {
            for dst in out_slice.chunks_exact_mut(2) {
                let idx = pos as usize;
                let fraction = (pos - idx as f64) as f32;
                let base = idx * 2;
                let a0 = samples[base] as f32 * PCM16_INV_SCALE;
                let a1 = samples[base + 1] as f32 * PCM16_INV_SCALE;
                let b0 = samples[base + 2] as f32 * PCM16_INV_SCALE;
                let b1 = samples[base + 3] as f32 * PCM16_INV_SCALE;
                let s0 = a0 + (b0 - a0) * fraction;
                let s1 = a1 + (b1 - a1) * fraction;
                dst[0] += (m0 * s0 + m1 * s1) * v;
                dst[1] += (m2 * s0 + m3 * s1) * v;
                pos += step;
            }
        }
    } else if clip.channels == 1 {
        let samples = &clip.samples;
        if measured_lerp {
            for dst in out_slice.chunks_exact_mut(2) {
                let idx = pos as usize;
                let fraction = (pos - idx as f64) as f32;
                let s = samples[idx] * (1.0 - fraction) + samples[idx + 1] * fraction;
                dst[0] += (m0 * s + m1 * s) * v;
                dst[1] += (m2 * s + m3 * s) * v;
                pos += step;
            }
        } else {
            for dst in out_slice.chunks_exact_mut(2) {
                let idx = pos as usize;
                let fraction = (pos - idx as f64) as f32;
                let a = samples[idx];
                let s = a + (samples[idx + 1] - a) * fraction;
                dst[0] += (m0 * s + m1 * s) * v;
                dst[1] += (m2 * s + m3 * s) * v;
                pos += step;
            }
        }
    } else {
        let samples = &clip.samples;
        if measured_lerp {
            for dst in out_slice.chunks_exact_mut(2) {
                let idx = pos as usize;
                let fraction = (pos - idx as f64) as f32;
                let base = idx * 2;
                let one_minus = 1.0 - fraction;
                let s0 = samples[base] * one_minus + samples[base + 2] * fraction;
                let s1 = samples[base + 1] * one_minus + samples[base + 3] * fraction;
                dst[0] += (m0 * s0 + m1 * s1) * v;
                dst[1] += (m2 * s0 + m3 * s1) * v;
                pos += step;
            }
        } else {
            for dst in out_slice.chunks_exact_mut(2) {
                let idx = pos as usize;
                let fraction = (pos - idx as f64) as f32;
                let base = idx * 2;
                let a0 = samples[base];
                let a1 = samples[base + 1];
                let s0 = a0 + (samples[base + 2] - a0) * fraction;
                let s1 = a1 + (samples[base + 3] - a1) * fraction;
                dst[0] += (m0 * s0 + m1 * s1) * v;
                dst[1] += (m2 * s0 + m3 * s1) * v;
                pos += step;
            }
        }
    }
    *pos_inout = pos;
}

/// Fetch one in-bounds decoded mono or stereo sample pair at `pos >= 0.0`.
#[inline(always)]
fn sample_stereo_inbounds(
    clip: &Clip,
    pcm16: Option<&[i16]>,
    pos: f64,
    unity_aligned: bool,
    measured_lerp: bool,
) -> (f32, f32) {
    let idx = pos as usize;
    if unity_aligned {
        if let Some(samples) = pcm16 {
            if clip.channels == 1 {
                let s = samples[idx] as f32 * PCM16_INV_SCALE;
                (s, s)
            } else {
                let base = idx * 2;
                (
                    samples[base] as f32 * PCM16_INV_SCALE,
                    samples[base + 1] as f32 * PCM16_INV_SCALE,
                )
            }
        } else if clip.channels == 1 {
            let s = clip.samples[idx];
            (s, s)
        } else {
            let base = idx * 2;
            (clip.samples[base], clip.samples[base + 1])
        }
    } else {
        let fraction = (pos - idx as f64) as f32;
        if let Some(samples) = pcm16 {
            if clip.channels == 1 {
                let a = samples[idx] as f32 * PCM16_INV_SCALE;
                let b = samples[idx + 1] as f32 * PCM16_INV_SCALE;
                let s = if measured_lerp {
                    a * (1.0 - fraction) + b * fraction
                } else {
                    a + (b - a) * fraction
                };
                (s, s)
            } else {
                let base = idx * 2;
                let a0 = samples[base] as f32 * PCM16_INV_SCALE;
                let a1 = samples[base + 1] as f32 * PCM16_INV_SCALE;
                let b0 = samples[base + 2] as f32 * PCM16_INV_SCALE;
                let b1 = samples[base + 3] as f32 * PCM16_INV_SCALE;
                if measured_lerp {
                    let one_minus = 1.0 - fraction;
                    (
                        a0 * one_minus + b0 * fraction,
                        a1 * one_minus + b1 * fraction,
                    )
                } else {
                    (a0 + (b0 - a0) * fraction, a1 + (b1 - a1) * fraction)
                }
            }
        } else if clip.channels == 1 {
            let a = clip.samples[idx];
            let b = clip.samples[idx + 1];
            let s = if measured_lerp {
                a * (1.0 - fraction) + b * fraction
            } else {
                a + (b - a) * fraction
            };
            (s, s)
        } else {
            let base = idx * 2;
            let a0 = clip.samples[base];
            let a1 = clip.samples[base + 1];
            let b0 = clip.samples[base + 2];
            let b1 = clip.samples[base + 3];
            if measured_lerp {
                let one_minus = 1.0 - fraction;
                (
                    a0 * one_minus + b0 * fraction,
                    a1 * one_minus + b1 * fraction,
                )
            } else {
                (a0 + (b0 - a0) * fraction, a1 + (b1 - a1) * fraction)
            }
        }
    }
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
    target: &[f32],
    entries: usize,
    inputs: usize,
    looping: bool,
    measured_resampling: bool,
    measured_matrix: bool,
    stream_completion: bool,
    nonblocking: bool,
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
    debug_assert_eq!(target.len(), entries);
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
    let mut from_small = [0.0f32; spatial::MATRIX_ENTRIES];
    let mut from_wide: Option<Matrix> = None;
    if !measured_matrix {
        if entries <= spatial::MATRIX_ENTRIES {
            from_small[..entries].copy_from_slice(&voice.matrix[..entries]);
        } else {
            let mut w = [0.0f32; MATRIX_ENTRIES];
            w[..entries].copy_from_slice(&voice.matrix[..entries]);
            from_wide = Some(w);
        }
    }
    voice.matrix[..entries].copy_from_slice(target);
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
        measured_matrix && !clip.stream,
        measured_resampling && !clip.stream,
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
    if n > 0
        && voice.stream.is_none()
        && zone_send.is_none()
        && extra.is_none()
        && inputs == 2
        && entries == 4
        && t0 >= voice.start_at
        && t0.saturating_add(n as u64) <= voice.end_at
        && step > 0.0
        && (clip.channels == 1 || clip.channels == 2)
        && clip.frames >= 2
        && pcm16.map_or(clip.samples.len(), |s| s.len()) >= clip.frames * clip.channels
        && voice.position >= 0.0
        && voice.position + step * (n as f64) < (clip.frames - 2) as f64
        && let Some(out_buf) = out.as_deref_mut()
        && out_buf.len() >= n * 2
    {
        let v = voice.volume_scale;
        let mut pos = voice.position;
        let unity_aligned = step == 1.0 && pos == pos.floor();
        if measured_matrix {
            let ramp_n = if voice.fade_frames < VOICE_GAIN_RAMP_FRAMES {
                n.min((VOICE_GAIN_RAMP_FRAMES - voice.fade_frames) as usize)
            } else {
                0
            };
            if ramp_n > 0 {
                let mut m0 = voice.fade_matrix[0];
                let mut m1 = voice.fade_matrix[1];
                let mut m2 = voice.fade_matrix[2];
                let mut m3 = voice.fade_matrix[3];
                let d0 = voice.fade_delta[0] / VOICE_GAIN_RAMP_FRAMES as f32;
                let d1 = voice.fade_delta[1] / VOICE_GAIN_RAMP_FRAMES as f32;
                let d2 = voice.fade_delta[2] / VOICE_GAIN_RAMP_FRAMES as f32;
                let d3 = voice.fade_delta[3] / VOICE_GAIN_RAMP_FRAMES as f32;
                for dst in out_buf[..ramp_n * 2].chunks_exact_mut(2) {
                    let (s0, s1) = sample_stereo_inbounds(clip, pcm16, pos, unity_aligned, true);
                    dst[0] += (m0 * s0 + m1 * s1) * v;
                    dst[1] += (m2 * s0 + m3 * s1) * v;
                    m0 += d0;
                    m1 += d1;
                    m2 += d2;
                    m3 += d3;
                    pos += step;
                }
                voice.fade_frames += ramp_n as u32;
                if voice.fade_frames == VOICE_GAIN_RAMP_FRAMES {
                    voice.fade_matrix[..4].copy_from_slice(&target[..4]);
                } else {
                    voice.fade_matrix[0] = m0;
                    voice.fade_matrix[1] = m1;
                    voice.fade_matrix[2] = m2;
                    voice.fade_matrix[3] = m3;
                }
            }
            if ramp_n < n {
                mix_steady_stereo_fast(
                    clip,
                    pcm16,
                    &mut out_buf[ramp_n * 2..n * 2],
                    &mut pos,
                    step,
                    voice.fade_matrix[0],
                    voice.fade_matrix[1],
                    voice.fade_matrix[2],
                    voice.fade_matrix[3],
                    v,
                    true,
                );
            }
        } else {
            let f0 = from_small[0];
            let f1 = from_small[1];
            let f2 = from_small[2];
            let f3 = from_small[3];
            let t0_g = target[0];
            let t1_g = target[1];
            let t2_g = target[2];
            let t3_g = target[3];
            let steady = f0 == t0_g && f1 == t1_g && f2 == t2_g && f3 == t3_g;
            let inv_n = 1.0 / n as f32;
            let dt0 = t0_g - f0;
            let dt1 = t1_g - f1;
            let dt2 = t2_g - f2;
            let dt3 = t3_g - f3;
            let ramp_n = if voice.fade_frames < VOICE_GAIN_RAMP_FRAMES {
                n.min((VOICE_GAIN_RAMP_FRAMES - voice.fade_frames) as usize)
            } else {
                0
            };
            if ramp_n > 0 {
                let fd0 = voice.fade_delta[0];
                let fd1 = voice.fade_delta[1];
                let fd2 = voice.fade_delta[2];
                let fd3 = voice.fade_delta[3];
                let d0 = fd0 / VOICE_GAIN_RAMP_FRAMES as f32;
                let d1 = fd1 / VOICE_GAIN_RAMP_FRAMES as f32;
                let d2 = fd2 / VOICE_GAIN_RAMP_FRAMES as f32;
                let d3 = fd3 / VOICE_GAIN_RAMP_FRAMES as f32;
                let mut fm0 = voice.fade_matrix[0];
                let mut fm1 = voice.fade_matrix[1];
                let mut fm2 = voice.fade_matrix[2];
                let mut fm3 = voice.fade_matrix[3];
                let mut ff = voice.fade_frames;
                for (f, dst) in out_buf[..ramp_n * 2].chunks_exact_mut(2).enumerate() {
                    let (s0, s1) = sample_stereo_inbounds(clip, pcm16, pos, unity_aligned, false);
                    let t = (f + 1) as f32 * inv_n;
                    let r0 = f0 + dt0 * t;
                    let r1 = f1 + dt1 * t;
                    let r2 = f2 + dt2 * t;
                    let r3 = f3 + dt3 * t;
                    let ff_ratio = ff as f32 / VOICE_GAIN_RAMP_FRAMES as f32;
                    let g0 = if r0 == fd0 {
                        fm0
                    } else if fd0 != 0.0 {
                        (r0 / fd0) * fm0
                    } else {
                        r0 * ff_ratio
                    };
                    let g1 = if r1 == fd1 {
                        fm1
                    } else if fd1 != 0.0 {
                        (r1 / fd1) * fm1
                    } else {
                        r1 * ff_ratio
                    };
                    let g2 = if r2 == fd2 {
                        fm2
                    } else if fd2 != 0.0 {
                        (r2 / fd2) * fm2
                    } else {
                        r2 * ff_ratio
                    };
                    let g3 = if r3 == fd3 {
                        fm3
                    } else if fd3 != 0.0 {
                        (r3 / fd3) * fm3
                    } else {
                        r3 * ff_ratio
                    };
                    dst[0] += (g0 * s0 + g1 * s1) * v;
                    dst[1] += (g2 * s0 + g3 * s1) * v;
                    fm0 += d0;
                    fm1 += d1;
                    fm2 += d2;
                    fm3 += d3;
                    ff += 1;
                    pos += step;
                }
                voice.fade_frames = ff;
                voice.fade_matrix[0] = fm0;
                voice.fade_matrix[1] = fm1;
                voice.fade_matrix[2] = fm2;
                voice.fade_matrix[3] = fm3;
            }
            if ramp_n < n {
                if steady {
                    mix_steady_stereo_fast(
                        clip,
                        pcm16,
                        &mut out_buf[ramp_n * 2..n * 2],
                        &mut pos,
                        step,
                        t0_g,
                        t1_g,
                        t2_g,
                        t3_g,
                        v,
                        false,
                    );
                } else {
                    for (idx_f, dst) in out_buf[ramp_n * 2..n * 2].chunks_exact_mut(2).enumerate() {
                        let f = ramp_n + idx_f;
                        let (s0, s1) =
                            sample_stereo_inbounds(clip, pcm16, pos, unity_aligned, false);
                        let t = (f + 1) as f32 * inv_n;
                        let g0 = f0 + dt0 * t;
                        let g1 = f1 + dt1 * t;
                        let g2 = f2 + dt2 * t;
                        let g3 = f3 + dt3 * t;
                        dst[0] += (g0 * s0 + g1 * s1) * v;
                        dst[1] += (g2 * s0 + g3 * s1) * v;
                        pos += step;
                    }
                }
            }
        }
        voice.position = pos;
        voice.rendered = true;
        voice.zone_send.next_at = t0 + n as u64;
        voice.zone_send.next_position = voice.position;
        return None;
    }
    // Block fast path for streamed & compressed stereo/mono voices: verifies the ring window once
    // before the block and trims once at block end, eliminating per-sample atomic loads/stores and
    // per-frame `[f32; MAX_INPUT_CHANNELS]` copies while staying bit-identical to the generic loop.
    let step_abs = step.abs();
    if n > 0
        && voice.stream.is_some()
        && zone_send.is_none()
        && extra.is_none()
        && inputs == 2
        && entries == 4
        && t0 >= voice.start_at
        && t0.saturating_add(n as u64) <= voice.end_at
        && step_abs.is_finite()
        && step_abs <= 16.0
        && voice.position.is_finite()
        && voice.position >= 0.0
        && voice.position < (u64::MAX / 2) as f64
        && let Some(out_buf) = out.as_deref_mut()
        && out_buf.len() >= n * 2
    {
        let max_pos = voice.position + step_abs * (n as f64);
        let stream = voice.stream.as_mut().unwrap();
        let safe_from_eof = max_pos.is_finite()
            && if looping {
                true
            } else if stream.is_compressed() {
                let frames = clip.frames as f64;
                let prev_total = voice.position + stream.origin as f64;
                if frames <= 0.0 || (voice.position == 0.0 && stream.origin as f64 >= frames) {
                    false
                } else {
                    let loop_end = ((prev_total / frames).floor() + 1.0) * frames;
                    max_pos + stream.origin as f64 + 2.0 < loop_end
                }
            } else {
                max_pos + stream.origin as f64 + 2.0 < clip.frames as f64
            };
        if safe_from_eof {
            let first_i = voice.position.floor() as u64;
            let max_read_i = (max_pos.floor() as u64).saturating_add(2);
            if stream.is_compressed() {
                stream.ensure(max_read_i, clip, voice.clip, looping, callback, nonblocking);
            }
            let fast_reader = if let Some((ring, read, write)) = stream.compressed_ready_window() {
                (first_i >= read && max_read_i < write)
                    .then_some(StreamFastReader::Compressed(ring))
            } else if let Some((buf, cap, ch, base, read_frame, len)) =
                stream.callback_ready_window()
            {
                (cap.is_power_of_two()
                    && first_i >= base
                    && max_read_i < base.saturating_add(len as u64)
                    && buf.len() >= cap * ch)
                    .then_some(StreamFastReader::Callback {
                        buf,
                        mask: cap - 1,
                        channels: ch,
                        read_frame,
                        base,
                    })
            } else {
                None
            };
            if let Some(reader) = fast_reader {
                let v = voice.volume_scale;
                let mut pos = voice.position;
                let unity_aligned = step_abs == 1.0 && pos == pos.floor();
                if measured_matrix {
                    let ramp_n = if voice.fade_frames < VOICE_GAIN_RAMP_FRAMES {
                        n.min((VOICE_GAIN_RAMP_FRAMES - voice.fade_frames) as usize)
                    } else {
                        0
                    };
                    if ramp_n > 0 {
                        let mut m0 = voice.fade_matrix[0];
                        let mut m1 = voice.fade_matrix[1];
                        let mut m2 = voice.fade_matrix[2];
                        let mut m3 = voice.fade_matrix[3];
                        let d0 = voice.fade_delta[0] / VOICE_GAIN_RAMP_FRAMES as f32;
                        let d1 = voice.fade_delta[1] / VOICE_GAIN_RAMP_FRAMES as f32;
                        let d2 = voice.fade_delta[2] / VOICE_GAIN_RAMP_FRAMES as f32;
                        let d3 = voice.fade_delta[3] / VOICE_GAIN_RAMP_FRAMES as f32;
                        for dst in out_buf[..ramp_n * 2].chunks_exact_mut(2) {
                            let (s0, s1) = reader.sample(pos, unity_aligned);
                            dst[0] += (m0 * s0 + m1 * s1) * v;
                            dst[1] += (m2 * s0 + m3 * s1) * v;
                            m0 += d0;
                            m1 += d1;
                            m2 += d2;
                            m3 += d3;
                            pos += step_abs;
                        }
                        voice.fade_frames += ramp_n as u32;
                        if voice.fade_frames == VOICE_GAIN_RAMP_FRAMES {
                            voice.fade_matrix[..4].copy_from_slice(&target[..4]);
                        } else {
                            voice.fade_matrix[0] = m0;
                            voice.fade_matrix[1] = m1;
                            voice.fade_matrix[2] = m2;
                            voice.fade_matrix[3] = m3;
                        }
                    }
                    if ramp_n < n {
                        mix_stream_steady_fast(
                            reader,
                            &mut out_buf[ramp_n * 2..n * 2],
                            &mut pos,
                            step_abs,
                            voice.fade_matrix[0],
                            voice.fade_matrix[1],
                            voice.fade_matrix[2],
                            voice.fade_matrix[3],
                            v,
                        );
                    }
                } else {
                    let f0 = from_small[0];
                    let f1 = from_small[1];
                    let f2 = from_small[2];
                    let f3 = from_small[3];
                    let t0_g = target[0];
                    let t1_g = target[1];
                    let t2_g = target[2];
                    let t3_g = target[3];
                    let steady = f0 == t0_g && f1 == t1_g && f2 == t2_g && f3 == t3_g;
                    let inv_n = 1.0 / n as f32;
                    let dt0 = t0_g - f0;
                    let dt1 = t1_g - f1;
                    let dt2 = t2_g - f2;
                    let dt3 = t3_g - f3;
                    let ramp_n = if voice.fade_frames < VOICE_GAIN_RAMP_FRAMES {
                        n.min((VOICE_GAIN_RAMP_FRAMES - voice.fade_frames) as usize)
                    } else {
                        0
                    };
                    if ramp_n > 0 {
                        let fd0 = voice.fade_delta[0];
                        let fd1 = voice.fade_delta[1];
                        let fd2 = voice.fade_delta[2];
                        let fd3 = voice.fade_delta[3];
                        let d0 = fd0 / VOICE_GAIN_RAMP_FRAMES as f32;
                        let d1 = fd1 / VOICE_GAIN_RAMP_FRAMES as f32;
                        let d2 = fd2 / VOICE_GAIN_RAMP_FRAMES as f32;
                        let d3 = fd3 / VOICE_GAIN_RAMP_FRAMES as f32;
                        let mut fm0 = voice.fade_matrix[0];
                        let mut fm1 = voice.fade_matrix[1];
                        let mut fm2 = voice.fade_matrix[2];
                        let mut fm3 = voice.fade_matrix[3];
                        let mut ff = voice.fade_frames;
                        for (f, dst) in out_buf[..ramp_n * 2].chunks_exact_mut(2).enumerate() {
                            let (s0, s1) = reader.sample(pos, unity_aligned);
                            let t = (f + 1) as f32 * inv_n;
                            let r0 = f0 + dt0 * t;
                            let r1 = f1 + dt1 * t;
                            let r2 = f2 + dt2 * t;
                            let r3 = f3 + dt3 * t;
                            let ff_ratio = ff as f32 / VOICE_GAIN_RAMP_FRAMES as f32;
                            let g0 = if r0 == fd0 {
                                fm0
                            } else if fd0 != 0.0 {
                                (r0 / fd0) * fm0
                            } else {
                                r0 * ff_ratio
                            };
                            let g1 = if r1 == fd1 {
                                fm1
                            } else if fd1 != 0.0 {
                                (r1 / fd1) * fm1
                            } else {
                                r1 * ff_ratio
                            };
                            let g2 = if r2 == fd2 {
                                fm2
                            } else if fd2 != 0.0 {
                                (r2 / fd2) * fm2
                            } else {
                                r2 * ff_ratio
                            };
                            let g3 = if r3 == fd3 {
                                fm3
                            } else if fd3 != 0.0 {
                                (r3 / fd3) * fm3
                            } else {
                                r3 * ff_ratio
                            };
                            dst[0] += (g0 * s0 + g1 * s1) * v;
                            dst[1] += (g2 * s0 + g3 * s1) * v;
                            fm0 += d0;
                            fm1 += d1;
                            fm2 += d2;
                            fm3 += d3;
                            ff += 1;
                            pos += step_abs;
                        }
                        voice.fade_frames = ff;
                        voice.fade_matrix[0] = fm0;
                        voice.fade_matrix[1] = fm1;
                        voice.fade_matrix[2] = fm2;
                        voice.fade_matrix[3] = fm3;
                    }
                    if ramp_n < n {
                        if steady {
                            mix_stream_steady_fast(
                                reader,
                                &mut out_buf[ramp_n * 2..n * 2],
                                &mut pos,
                                step_abs,
                                t0_g,
                                t1_g,
                                t2_g,
                                t3_g,
                                v,
                            );
                        } else {
                            for (idx_f, dst) in
                                out_buf[ramp_n * 2..n * 2].chunks_exact_mut(2).enumerate()
                            {
                                let f = ramp_n + idx_f;
                                let (s0, s1) = reader.sample(pos, unity_aligned);
                                let t = (f + 1) as f32 * inv_n;
                                let g0 = f0 + dt0 * t;
                                let g1 = f1 + dt1 * t;
                                let g2 = f2 + dt2 * t;
                                let g3 = f3 + dt3 * t;
                                dst[0] += (g0 * s0 + g1 * s1) * v;
                                dst[1] += (g2 * s0 + g3 * s1) * v;
                                pos += step_abs;
                            }
                        }
                    }
                }
                voice.position = pos;
                stream.trim(pos, clip.channels);
                voice.rendered = true;
                voice.zone_send.next_at = t0 + n as u64;
                voice.zone_send.next_position = pos;
                return None;
            }
        }
    }
    let from: &[f32] = match &from_wide {
        Some(w) => &w[..entries],
        None => &from_small[..entries.min(from_small.len())],
    };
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
                nonblocking,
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
