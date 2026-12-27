//! The AudioMixer SFX Reverb effect of Unity 6000.0.71f1, identified from Native impulse
//! responses at 48000 and 44100 Hz (tests/projects/mixerreverb). The input is summed to mono and
//! passes the Room HF and Room LF filters. Early reflections pass two allpasses, then four taps
//! per channel. The late reverb is a ring of eight damped lines that feeds back through a
//! three-stage rotation butterfly whose angle follows Diffusion; the butterfly also fans each
//! line out to eight output taps alternating between the channels. The line damping uses the
//! DMO-style I3DL2 coefficients (as in OpenMPT's BSD-licensed `I3DL2Reverb.cpp`).
use serde::Deserialize;

// Parameter and tap changes crossfade through one complete DSP buffer. Equal endpoints
// retain their exact arithmetic. Unity 6000.0.71f1, tests/projects/audioreverb live controls.
fn blend(from: f32, to: f32, phase: usize, size: usize) -> f32 {
    if from == to {
        to
    } else {
        (from * (size - phase) as f32 + to * phase as f32) / size as f32
    }
}

impl Coefficients {
    fn at(self, target: Self, phase: usize, size: usize) -> Self {
        let value = |from, to| blend(from, to, phase, size);
        let mut c = target;
        c.hf = value(self.hf, target.hf);
        c.early_gain = value(self.early_gain, target.early_gain);
        c.late_gain = value(self.late_gain, target.late_gain);
        c.rotation.0 = value(self.rotation.0, target.rotation.0);
        c.rotation.1 = value(self.rotation.1, target.rotation.1);
        for i in 0..8 {
            c.damping[i] = value(self.damping[i], target.damping[i]);
        }
        c
    }
}

/// Parameters in the Editor's units (mB, seconds, percent, Hz), clamped to the Editor ranges.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SfxReverbSpec {
    pub dry_level: f32,
    pub room: f32,
    pub room_hf: f32,
    pub decay_time: f32,
    pub decay_hf_ratio: f32,
    pub reflections: f32,
    pub reflect_delay: f32,
    pub reverb: f32,
    pub reverb_delay: f32,
    pub diffusion: f32,
    pub density: f32,
    pub hf_reference: f32,
    pub room_lf: f32,
    pub lf_reference: f32,
}

// Other releases retain the previous 48/44.1 kHz delay approximation pending measurement.
const LEGACY_EARLY_MS: [[f32; 4]; 2] =
    [[0.0, 7.926, 20.075, 50.781], [4.984, 12.616, 31.932, 80.76]];
const LEGACY_ALLPASS_MS: [f32; 2] = [5.885, 7.676];
// Unity 6000.0.71f1, tests/projects/audiopitch settings controls. Nonzero delays
// truncate the single-precision seconds-to-samples product, then subtract one sample.
const FIRST_EARLY_TAP_SECONDS: f32 = 0.005;
const EARLY_TAP_RATIO: f32 = 1.59;
const ALLPASS_SECONDS: [f32; 2] = [0.0059, 0.0077];
const EARLY_ALLPASS_GAIN: f32 = 0.63;
// Late input taps use the sum of Reflect Delay and Reverb Delay before truncation.
// Output delays are a separate geometric series; their histories stay separate on retuning.
const LATE_TAP_S: f32 = 0.0187;
const LATE_TAP_RATIO: f32 = 1.29;
const OUTPUT_TAP_SECONDS: f32 = 0.0015;
const OUTPUT_TAP_RATIO: f32 = 1.47;
/// The nominal length of line k is 61 ms * 1.32^k at Density 100.
const LINE_MS: f32 = 61.0;
const LINE_RATIO: f32 = 1.32;
/// A backend resource limit for the delay histories, not a Unity restriction.
const MAX_HISTORY_BYTES: usize = 8 * 1024 * 1024;

fn frames(ms: f32, rate: u32) -> usize {
    (ms as f64 * rate as f64 / 1000.0) as usize
}

fn sample_delay(seconds: f32, rate: u32) -> usize {
    ((seconds * rate as f32) as usize).saturating_sub(1)
}

fn early_offsets(rate: u32, measured: bool) -> [[usize; 4]; 2] {
    if !measured {
        return LEGACY_EARLY_MS.map(|row| row.map(|ms| frames(ms, rate)));
    }
    let mut offsets = [[0; 4]; 2];
    let mut seconds = FIRST_EARLY_TAP_SECONDS;
    for tap in 1..8 {
        offsets[tap % 2][tap / 2] = sample_delay(seconds, rate);
        seconds *= EARLY_TAP_RATIO;
    }
    offsets
}

fn allpass_delays(rate: u32, measured: bool) -> [usize; 2] {
    if measured {
        ALLPASS_SECONDS.map(|seconds| sample_delay(seconds, rate).max(1))
    } else {
        LEGACY_ALLPASS_MS.map(|ms| frames(ms, rate).max(1))
    }
}
fn level(mb: f32) -> f32 {
    10f32.powf(mb / 2000.0)
}

fn ring(len: usize) -> anyhow::Result<Vec<f32>> {
    let mut v = Vec::new();
    v.try_reserve_exact(len)?;
    v.resize(len, 0.0);
    Ok(v)
}

#[derive(Default, Clone, Copy, PartialEq)]
struct Coefficients {
    dry: f32,
    hf: f32,
    lf_b: [f32; 3],
    lf_a: [f32; 2],
    lf: bool,
    early_gain: f32,
    early: [[usize; 4]; 2],
    late_gain: f32,
    late: [usize; 8],
    feedback: [usize; 8],
    decay: [f32; 8],
    damping: [f32; 8],
    rotation: (f32, f32),
    fan_out: [usize; 8],
}

/// Empty network state before the first period: the initial input delays are 40/60 ms,
/// and the gains, damping and rotation approach the first requested parameters together.
fn startup_coefficients(mut c: Coefficients, rate: u32) -> Coefficients {
    const INITIAL_EARLY_DELAY: f32 = 0.04;
    const INITIAL_LATE_DELAY: f32 = 0.06;
    const INITIAL_INPUT_POLE: f32 = 0.02;
    const INITIAL_LINE_POLE: f32 = 0.6;
    const INITIAL_FEEDBACK_GAIN: f32 = 0.32;
    let rate = rate as f32;
    c.hf = INITIAL_INPUT_POLE;
    c.early_gain = 0.0;
    c.late_gain = 0.0;
    c.rotation = (1.0, 1.0);
    c.damping.fill(INITIAL_LINE_POLE);
    c.decay.fill(INITIAL_FEEDBACK_GAIN);
    c.early[0][0] = ((INITIAL_EARLY_DELAY * rate) as usize).saturating_sub(1);
    let mut tap = LATE_TAP_S;
    for (index, delay) in c.late.iter_mut().enumerate() {
        let seconds = if index == 0 {
            INITIAL_LATE_DELAY
        } else {
            let seconds = INITIAL_LATE_DELAY + tap;
            tap *= LATE_TAP_RATIO;
            seconds
        };
        *delay = ((seconds * rate) as usize).saturating_sub(1);
    }
    c
}

pub struct SfxReverb {
    rate: u32,
    measured_response: bool,
    early_offsets: [[usize; 4]; 2],
    c: Coefficients,
    previous: Coefficients,
    pending: Coefficients,
    configured: bool,
    startup_pending: bool,
    /// Set at a DSP-buffer boundary when the pending parameters differ from the previous ones.
    transitioning: bool,
    buffer_size: usize,
    buffer_position: usize,
    input: Vec<f32>,
    early_output: Vec<f32>,
    lines: Vec<f32>,
    line_len: usize,
    allpass: [Vec<f32>; 2],
    allpass_pos: [usize; 2],
    input_pos: usize,
    early_pos: usize,
    line_pos: usize,
    hf: [f32; 2],
    lf: [f32; 4],
    damped: [f32; 8],
}

impl SfxReverb {
    pub fn new(rate: u32, buffer_size: u32) -> anyhow::Result<Self> {
        Self::with_measured_response(rate, buffer_size, false)
    }

    pub fn with_measured_response(
        rate: u32,
        buffer_size: u32,
        measured: bool,
    ) -> anyhow::Result<Self> {
        // The longest input read is the late network at maximal Reflect and Reverb Delay.
        let input = frames(400.0 + LATE_TAP_S * 1000.0 * LATE_TAP_RATIO.powi(6), rate) + 3;
        let line_len = (LINE_MS * LINE_RATIO.powi(7) * rate as f32 / 1000.0).round() as usize + 2;
        let bytes = (input + 8 * line_len) * std::mem::size_of::<f32>();
        anyhow::ensure!(
            bytes <= MAX_HISTORY_BYTES,
            "AudioMixer SFX Reverb history exceeds the supported 8 MiB limit at {rate} Hz"
        );
        let offsets = early_offsets(rate, measured);
        let delays = allpass_delays(rate, measured);
        Ok(Self {
            rate,
            measured_response: measured,
            early_offsets: offsets,
            c: Coefficients::default(),
            previous: Coefficients::default(),
            pending: Coefficients::default(),
            configured: false,
            startup_pending: false,
            transitioning: false,
            buffer_size: buffer_size.max(1) as usize,
            buffer_position: 0,
            input: ring(input)?,
            early_output: ring(offsets[1][3] + 1)?,
            lines: ring(8 * line_len)?,
            line_len,
            allpass: [ring(delays[0])?, ring(delays[1])?],
            allpass_pos: [0; 2],
            input_pos: 0,
            early_pos: 0,
            line_pos: 0,
            hf: [0.0; 2],
            lf: [0.0; 4],
            damped: [0.0; 8],
        })
    }

    pub fn measured_response(&self) -> bool {
        self.measured_response
    }

    /// Initial coefficients and input taps approach the requested settings over one DSP period.
    /// Unity 6000.0.71f1, tests/projects/audiopitch wet startup controls.
    pub(crate) fn enable_startup(&mut self) {
        self.startup_pending = true;
    }

    /// Starts an empty shared zone return before its first active parameter update.
    /// Ordinary effects approach their first parameters during processing instead.
    pub fn initialize_zone_return(&mut self) {
        self.tune(&SfxReverbSpec {
            dry_level: -10000.0,
            room: -10000.0,
            room_hf: 0.0,
            decay_time: 1.0,
            decay_hf_ratio: 0.5,
            reflections: -10000.0,
            reflect_delay: 0.04,
            reverb: 0.0,
            reverb_delay: 0.02,
            diffusion: 100.0,
            density: 100.0,
            hf_reference: 5000.0,
            room_lf: 0.0,
            lf_reference: 250.0,
        });
        // The same empty-network coefficients precede activation of the shared return.
        // Unity 6000.0.71f1, tests/projects/audioreverb lifecycle controls.
        self.c = startup_coefficients(self.c, self.rate);
        self.previous = self.c;
        self.transitioning = false;
        self.pending = self.c;
    }

    pub fn configuration(&self) -> (u32, u32) {
        (self.rate, self.buffer_size as u32)
    }

    /// Forgets every history; coefficients stay.
    pub fn clear(&mut self) {
        self.input.fill(0.0);
        self.early_output.fill(0.0);
        self.lines.fill(0.0);
        for line in self.allpass.iter_mut() {
            line.fill(0.0);
        }
        self.allpass_pos = [0; 2];
        self.input_pos = 0;
        self.early_pos = 0;
        self.line_pos = 0;
        self.hf = [0.0; 2];
        self.lf = [0.0; 4];
        self.damped = [0.0; 8];
        self.buffer_position = 0;
        self.c = self.pending;
        self.previous = self.c;
        self.transitioning = false;
    }

    /// The first parameters apply at once; later ones take effect at the next DSP-buffer
    /// boundary and crossfade through that buffer, as measured on the zone return.
    pub fn tune(&mut self, p: &SfxReverbSpec) {
        let rate = self.rate as f32;
        let mut c = Coefficients {
            dry: level(p.dry_level.clamp(-10000.0, 0.0)),
            ..Default::default()
        };
        let room = p.room.clamp(-10000.0, 0.0);
        // Room HF: two identical one-poles; their combined gain at HF Reference is the Room HF level.
        // The cosine is used as is down to the 20 Hz reference; only the discriminant is limited
        // at zero (tests/projects/audiodistortion live sfxreverb_hfref20).
        let g = level(p.room_hf.clamp(-10000.0, 0.0));
        let w = 2.0 * std::f32::consts::PI * p.hf_reference.clamp(20.0, 20000.0) / rate;
        if g < 1.0 {
            let k = 1.0 - g * w.cos();
            c.hf = (k - (k * k - (1.0 - g) * (1.0 - g)).max(0.0).sqrt()) / (1.0 - g);
            c.hf = c.hf.clamp(0.0, 0.99);
        }
        // The low shelf uses a tangent frequency and a square-root amplitude ratio.
        // Its transposed state also preserves the measured response across live retuning.
        let room_lf = p.room_lf.clamp(-10000.0, 0.0);
        if room_lf < 0.0 {
            c.lf = true;
            if self.measured_response {
                let t = (p.lf_reference.clamp(20.0, 1000.0) * std::f32::consts::PI / rate).tan();
                let root_gain = ((room_lf / 100.0) * (std::f32::consts::LN_10 / 40.0)).exp();
                let u = t / root_gain;
                let s = std::f32::consts::SQRT_2;
                let inverse = 1.0 / ((u + s) * u + 1.0);
                c.lf_b = [
                    ((t + s) * t + 1.0) * inverse,
                    2.0 * ((t * t - 1.0) * inverse),
                    ((t - s) * t + 1.0) * inverse,
                ];
                c.lf_a = [
                    (2.0 * (u * u - 1.0)) * inverse,
                    ((u - s) * u + 1.0) * inverse,
                ];
            } else {
                let g = level(room_lf);
                let k =
                    1.0 / (std::f32::consts::PI * p.lf_reference.clamp(20.0, 1000.0) / rate).tan();
                let s = std::f32::consts::SQRT_2;
                let digital = |n2: f32, n1: f32, n0: f32| {
                    [
                        n2 * k * k + n1 * k + n0,
                        2.0 * (n0 - n2 * k * k),
                        n2 * k * k - n1 * k + n0,
                    ]
                };
                let b = digital(g, g * s, g);
                let a = digital(g, g.sqrt() * s, 1.0);
                c.lf_b = [b[0] / a[0], b[1] / a[0], b[2] / a[0]];
                c.lf_a = [a[1] / a[0], a[2] / a[0]];
            }
        }
        // The Native rounding is float32: 0.02 * 48000 must give 960.
        let reflect = p.reflect_delay.clamp(0.0, 0.3);
        let early_base = ((reflect * rate) as usize).saturating_sub(1);
        for (taps, offsets) in c.early.iter_mut().zip(self.early_offsets) {
            for (tap, offset) in taps.iter_mut().zip(offsets) {
                *tap = early_base + offset;
            }
        }
        c.early_gain = std::f32::consts::FRAC_1_SQRT_2
            * 0.5
            * level(room + p.reflections.clamp(-10000.0, 1000.0));
        // Input and output delays retain their separate histories during parameter changes.
        // Their sum gives the measured static onsets at both output rates.
        let reverb_delay = p.reverb_delay.clamp(0.0, 0.1);
        let late_delay = reflect + reverb_delay;
        let mut tap = LATE_TAP_S;
        let density = p.density.clamp(0.0, 100.0) / 100.0;
        let scale = 0.1 + 0.9 * density * density * density;
        let decay = p.decay_time.clamp(0.1, 20.0);
        // Decay HF Ratio above 1 measures as 1 (no damping).
        let ratio = p.decay_hf_ratio.clamp(0.1, 1.0);
        let mut energy = 0.0;
        for k in 0..8 {
            let m = LINE_MS * rate / 1000.0 * scale * LINE_RATIO.powi(k as i32);
            c.late[k] = if k == 0 {
                ((late_delay * rate) as usize).max(1)
            } else {
                let frames = ((late_delay + tap) * rate) as usize;
                tap *= LATE_TAP_RATIO;
                frames
            };
            c.late[k] = c.late[k].saturating_sub(1);
            c.feedback[k] = (m.round() as usize).saturating_sub(1).max(1);
            let c1 = 10f32.powf(m / rate * -60.0 / decay / 20.0);
            c.decay[k] = c1;
            c.damping[k] = damping(c1, ratio, w).min(0.99);
            energy += 1.0 - c1 * c1;
        }
        c.late_gain =
            (energy / 8.0).sqrt() / 8f32.sqrt() * level(room + p.reverb.clamp(-10000.0, 2000.0));
        let angle = std::f32::consts::FRAC_PI_4 * p.diffusion.clamp(0.0, 100.0) / 100.0;
        // A three-stage butterfly uses its tangent and a separate normalization gain.
        // Both values follow the DSP-buffer transition.
        c.rotation = (angle.tan(), (angle.cos() as f64).powi(3) as f32);
        let mut output_delay = OUTPUT_TAP_SECONDS * rate;
        for delay in &mut c.fan_out {
            *delay = ((output_delay as f64 + 0.5) as usize).saturating_sub(1);
            output_delay *= OUTPUT_TAP_RATIO;
        }
        self.pending = c;
        if !self.configured {
            self.c = c;
            self.previous = self.c;
            self.transitioning = false;
            self.configured = true;
        }
    }

    /// Applies parameters at once: the path of releases whose DSP-buffer crossfade
    /// ([`Self::tune`]) is unmeasured, for zones, mixer effects and components alike.
    pub fn tune_immediate(&mut self, p: &SfxReverbSpec) {
        self.tune(p);
        self.c = self.pending;
        self.previous = self.c;
        self.transitioning = false;
    }

    #[inline(always)]
    fn input_at(&self, delay: usize) -> f32 {
        let n = self.input.len();
        let d = if delay < n { delay } else { delay % n };
        let idx = if self.input_pos >= d {
            self.input_pos - d
        } else {
            self.input_pos + n - d
        };
        self.input[idx]
    }

    #[inline(always)]
    fn line_at(&self, line: usize, delay: usize) -> f32 {
        let n = self.line_len;
        let d = if delay < n { delay } else { delay % n };
        let idx = if self.line_pos >= d {
            self.line_pos - d
        } else {
            self.line_pos + n - d
        };
        self.lines[line * n + idx]
    }

    fn input_tap(&self, old: usize, new: usize, phase: usize, size: usize) -> f32 {
        if old == new {
            self.input_at(new)
        } else {
            blend(self.input_at(old), self.input_at(new), phase, size)
        }
    }

    /// Processes interleaved stereo in place: dry level plus early and late reverb.
    pub fn process(&mut self, samples: &mut [f32]) {
        self.process_linked(samples, &mut [], 2);
    }

    /// One common eight-line network for all active speakers. Extra lanes store channel pairs;
    /// `channels` excludes the unused slot of an odd layout. No histories are allocated here.
    pub fn process_linked(&mut self, front: &mut [f32], extra: &mut [&mut [f32]], channels: usize) {
        self.process_linked_with(front, extra, channels, |_, _, _| {});
    }

    /// Runs the network and an optional caller-owned output mix with the original dry frame.
    pub(crate) fn process_linked_with(
        &mut self,
        front: &mut [f32],
        extra: &mut [&mut [f32]],
        channels: usize,
        mut finish: impl FnMut(&mut [f32], &[f32], usize),
    ) {
        super::channels::process_frames(front, extra, channels, |input, frame| {
            let mut dry = [0.0; 8];
            dry[..channels].copy_from_slice(input);
            self.process_frame(input);
            finish(input, &dry[..channels], frame);
        });
    }

    pub(crate) fn process_frame(&mut self, speakers: &mut [f32]) {
        // Mono retains both reflection paths and folds their common network output.
        // Unity 6000.0.71f1, tests/projects/audiopitch mono controls.
        if speakers.len() == 1 {
            let mut pair = [speakers[0]; 2];
            self.process_frame(&mut pair);
            speakers[0] = (pair[0] + pair[1]) * 0.5;
            return;
        }
        let channels = speakers.len();
        if self.buffer_position == 0 {
            self.previous = self.c;
            if self.startup_pending {
                self.previous = startup_coefficients(self.previous, self.rate);
                self.startup_pending = false;
            }
            self.c = self.pending;
            self.transitioning = self.previous != self.c;
        }
        let phase = self.buffer_position;
        let size = self.buffer_size;
        let c = if self.transitioning {
            self.previous.at(self.c, phase, size)
        } else {
            self.c
        };

        let mut mono = speakers[0] + speakers[1];
        for &sample in &speakers[2..] {
            mono += sample;
        }
        if c.hf != 0.0 {
            self.hf[0] = (self.hf[0] - mono) * c.hf + mono;
            self.hf[1] = (self.hf[1] - self.hf[0]) * c.hf + self.hf[0];
            mono = self.hf[1];
        } else {
            self.hf.fill(mono);
        }
        if c.lf {
            let y = if self.measured_response {
                let y = c.lf_b[0] * mono + self.lf[0];
                self.lf[0] = (c.lf_b[1] * mono + self.lf[1]) - c.lf_a[0] * y;
                self.lf[1] = c.lf_b[2] * mono - c.lf_a[1] * y;
                y
            } else {
                let [x1, x2, y1, y2] = self.lf;
                let y = c.lf_b[0] * mono + c.lf_b[1] * x1 + c.lf_b[2] * x2
                    - c.lf_a[0] * y1
                    - c.lf_a[1] * y2;
                self.lf = [mono, x1, y, y1];
                y
            };
            mono = y;
        }
        self.input[self.input_pos] = mono;
        let mut out = [0.0f32; 8];
        let mut x =
            self.input_tap(self.previous.early[0][0], c.early[0][0], phase, size) * c.early_gain;
        for (line, pos) in self.allpass.iter_mut().zip(&mut self.allpass_pos) {
            let delayed = line[*pos];
            let v = x + EARLY_ALLPASS_GAIN * delayed;
            x = delayed - EARLY_ALLPASS_GAIN * v;
            line[*pos] = v;
            *pos += 1;
            if *pos == line.len() {
                *pos = 0;
            }
        }
        let early_len = self.early_output.len();
        self.early_output[self.early_pos] = x;
        for (ch, output) in out[..channels].iter_mut().enumerate() {
            for tap in (0..8 / channels).map(|k| ch + k * channels) {
                let offset = c.early[tap % 2][tap / 2] - c.early[0][0];
                let d = if offset < early_len {
                    offset
                } else {
                    offset % early_len
                };
                let idx = if self.early_pos >= d {
                    self.early_pos - d
                } else {
                    self.early_pos + early_len - d
                };
                *output += self.early_output[idx];
            }
        }
        let mut y = [0.0f32; 8];
        for (k, y) in y.iter_mut().enumerate() {
            let input = self.input_tap(self.previous.late[k], c.late[k], phase, size);
            let line = (k + 1) & 7;
            let feedback = if self.previous.feedback[k] == c.feedback[k]
                && self.previous.decay[k] == c.decay[k]
            {
                c.decay[k] * self.line_at(line, c.feedback[k])
            } else {
                blend(
                    self.previous.decay[k] * self.line_at(line, self.previous.feedback[k]),
                    c.decay[k] * self.line_at(line, c.feedback[k]),
                    phase,
                    size,
                )
            };
            let v = (input * c.late_gain + feedback) * c.rotation.1;
            self.damped[k] = (self.damped[k] - v) * c.damping[k] + v;
            *y = self.damped[k];
        }
        // Rotate the eight feedback lines through three unnormalized butterfly stages.
        let (rotation, _) = c.rotation;
        for bit in [1, 2, 4] {
            for i in (0..8).filter(|i| i & bit == 0) {
                let (a, b) = (y[i], y[i | bit]);
                y[i] = a + rotation * b;
                y[i | bit] = b - rotation * a;
            }
        }
        let len = self.line_len;
        let at = self.line_pos;
        for (u, value) in y.iter().enumerate() {
            self.lines[u * len + at] = *value;
        }
        for ch in 0..channels {
            let mut late = 0.0;
            for tap in (0..8 / channels).map(|k| ch + k * channels) {
                late += self.line_at((tap + 1) & 7, c.fan_out[tap]);
            }
            speakers[ch] = c.dry * speakers[ch] + out[ch] + late;
        }
        self.input_pos += 1;
        if self.input_pos == self.input.len() {
            self.input_pos = 0;
        }
        self.early_pos += 1;
        if self.early_pos == early_len {
            self.early_pos = 0;
        }
        self.line_pos += 1;
        if self.line_pos == len {
            self.line_pos = 0;
        }
        self.buffer_position += 1;
        if self.buffer_position == self.buffer_size {
            self.buffer_position = 0;
        }
    }
}

/// DMO-style high-frequency damping pole for a line whose broadband gain per pass is `c1`.
fn damping(c1: f32, ratio: f32, w: f32) -> f32 {
    let c21 = (c1.powf(2.0 - 2.0 / ratio) - 1.0) / (1.0 - w.cos());
    // A short decay with a low ratio overflows the power: the pole is then at its limit, as it
    // already is for every finite c21 large enough to overflow c22 * c22 (Native PaddedCell,
    // tests/projects/audioreverb).
    if c21 == f32::INFINITY {
        return 1.0;
    }
    if c21 == 0.0 || !c21.is_finite() {
        return 0.0;
    }
    let c22 = -2.0 * c21 - 2.0;
    let c23 = (c22 * c22 - c21 * c21 * 4.0).max(0.0).sqrt();
    let mut c2 = (c23 - c22) / (c21 + c21);
    if c2.abs() > 1.0 {
        c2 = (-c22 - c23) / (c21 + c21);
    }
    if c2.is_finite() { c2 } else { 0.0 }
}

#[cfg(test)]
#[path = "reverb_tests.rs"]
mod tests;
