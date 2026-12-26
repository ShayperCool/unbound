use super::super::*;

/// Source gain changes accumulate for 64 samples, then reach the exact target.
/// Measured by tests/projects/audiodistortion at both output rates.
pub(in crate::mixer) const VOICE_GAIN_RAMP_FRAMES: u32 = 64;
/// The widest clip whose decoded inputs reach the output through a per-voice matrix.
pub(in crate::mixer) const MAX_INPUT_CHANNELS: usize = 8;
/// Playback was refused because multichannel rendering is outside its measured context.
pub const INPUT_UNSUPPORTED: i32 = -1;

/// How a clip of more than two channels plays.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::mixer) enum InputMode {
    /// Other releases: the first two inputs, unmeasured.
    Legacy,
    /// Every decoded input reaches the layout through [`input_matrix`].
    Measured,
    Unsupported,
}

impl InputMode {
    /// `speaker_mode`: the active output layout. Spatial voices in Prologic output are
    /// unmeasured.
    pub(in crate::mixer) fn of(params: &SourceParams, measured: bool, speaker_mode: i32) -> Self {
        if !measured {
            Self::Legacy
        } else if speaker_mode != speaker_mode::PROLOGIC || two_d(params) {
            Self::Measured
        } else {
            Self::Unsupported
        }
    }

    pub(in crate::mixer) fn rejects(self, clip: Option<&Clip>) -> bool {
        clip.is_some_and(|clip| {
            clip.channels > 2
                && self != Self::Legacy
                && (self != Self::Measured || clip.channels > MAX_INPUT_CHANNELS)
        })
    }
}

/// No spatial blend at any distance.
pub(in crate::mixer) fn two_d(params: &SourceParams) -> bool {
    params.spatial_blend <= 0.0
        && params.spatial_blend_scalar.is_none_or(|v| v <= 0.0)
        && params.spatial_blend_curve.iter().all(|value| *value <= 0.0)
}

/// The pan balance side that scales a 2D gain: `panStereo`'s left or right gain, or none.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::mixer) enum Side {
    L,
    R,
    C,
}

/// One decoded input's 2D gain into one output channel.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::mixer) struct InputGain {
    pub(in crate::mixer) gain: f32,
    pub(in crate::mixer) side: Side,
}

pub(in crate::mixer) type InputRow = [InputGain; MAX_INPUT_CHANNELS];

/// The 2D gains of a clip of `width` channels (3 to 8) into each output channel of `mode`, as
/// `[output][input]`, each scaled by its side's balance. A clip of an odd width other than
/// one reaches only LFE, from its fourth input; Prologic uses the Stereo gains. Unity
/// 6000.0.71f1, tests/projects/audiopitch SIX_LAYOUTS.md, ENCODING.md and INPUT_CONTEXTS.md.
/// The Mono output has one row; its graph carries it on both lanes.
pub(in crate::mixer) fn input_layout(width: usize, mode: i32) -> &'static [InputRow] {
    use Side::{C, L, R};
    const NONE: InputRow = [InputGain { gain: 0.0, side: C }; MAX_INPUT_CHANNELS];
    const fn row(entries: &[(usize, f32, Side)]) -> InputRow {
        let mut row = NONE;
        let mut index = 0;
        while index < entries.len() {
            let (input, gain, side) = entries[index];
            row[input] = InputGain { gain, side };
            index += 1;
        }
        row
    }
    // Prologic, and any other mode the layouts do not list, take the Stereo gains.
    let mode = match mode {
        speaker_mode::MONO
        | speaker_mode::QUAD
        | speaker_mode::SURROUND
        | speaker_mode::MODE_5POINT1
        | speaker_mode::MODE_7POINT1 => mode,
        _ => speaker_mode::STEREO,
    };
    match (width, mode) {
        (3, speaker_mode::MONO) => {
            const GAINS: &[InputRow] = &[NONE];
            GAINS
        }
        (3, speaker_mode::STEREO) => {
            const GAINS: &[InputRow] = &[NONE, NONE];
            GAINS
        }
        (3, speaker_mode::QUAD) => {
            const GAINS: &[InputRow] = &[NONE, NONE, NONE, NONE];
            GAINS
        }
        (3, speaker_mode::SURROUND) => {
            const GAINS: &[InputRow] = &[NONE, NONE, NONE, NONE, NONE];
            GAINS
        }
        (3, speaker_mode::MODE_5POINT1) => {
            const GAINS: &[InputRow] = &[NONE, NONE, NONE, NONE, NONE, NONE];
            GAINS
        }
        (3, speaker_mode::MODE_7POINT1) => {
            const GAINS: &[InputRow] = &[NONE, NONE, NONE, NONE, NONE, NONE, NONE, NONE];
            GAINS
        }
        (4, speaker_mode::MONO) => {
            const GAINS: &[InputRow] = &[row(&[(0, 1.0, L), (2, 0.5, L)])];
            GAINS
        }
        (4, speaker_mode::STEREO) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L), (2, 0.5, L)]),
                row(&[(1, 1.0, R), (3, 0.5, R)]),
            ];
            GAINS
        }
        (4, speaker_mode::QUAD) => {
            const GAINS: &[InputRow] = &[row(&[(0, 1.0, L)]), row(&[(1, 1.0, R)]), NONE, NONE];
            GAINS
        }
        (4, speaker_mode::SURROUND) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L)]),
                row(&[(1, 1.0, R)]),
                row(&[(0, 0.5, C), (1, 0.5, C)]),
                row(&[(3, 1.0, R)]),
                NONE,
            ];
            GAINS
        }
        (4, speaker_mode::MODE_5POINT1) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L)]),
                row(&[(1, 1.0, R)]),
                row(&[(0, 0.5, C), (1, 0.5, C)]),
                row(&[(3, 1.0, C)]),
                row(&[(2, 1.0, L)]),
                row(&[(3, 1.0, R)]),
            ];
            GAINS
        }
        (4, speaker_mode::MODE_7POINT1) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L)]),
                row(&[(1, 1.0, R)]),
                row(&[(0, 0.5, C), (1, 0.5, C)]),
                row(&[(3, 1.0, C)]),
                row(&[(2, 0.5, L)]),
                row(&[(3, 0.5, R)]),
                row(&[(2, 0.5, L)]),
                row(&[(3, 0.5, R)]),
            ];
            GAINS
        }
        (5, speaker_mode::MONO) => {
            const GAINS: &[InputRow] = &[NONE];
            GAINS
        }
        (5, speaker_mode::STEREO) => {
            const GAINS: &[InputRow] = &[NONE, NONE];
            GAINS
        }
        (5, speaker_mode::QUAD) => {
            const GAINS: &[InputRow] = &[NONE, NONE, NONE, NONE];
            GAINS
        }
        (5, speaker_mode::SURROUND) => {
            const GAINS: &[InputRow] = &[NONE, NONE, NONE, NONE, NONE];
            GAINS
        }
        (5, speaker_mode::MODE_5POINT1) => {
            const GAINS: &[InputRow] = &[NONE, NONE, NONE, row(&[(3, 1.0, C)]), NONE, NONE];
            GAINS
        }
        (5, speaker_mode::MODE_7POINT1) => {
            const GAINS: &[InputRow] = &[
                NONE,
                NONE,
                NONE,
                row(&[(3, 1.0, C)]),
                NONE,
                NONE,
                NONE,
                NONE,
            ];
            GAINS
        }
        (6, speaker_mode::MONO) => {
            const GAINS: &[InputRow] = &[row(&[
                (0, 1.0, L),
                (1, 1.0, R),
                (2, 1.0, C),
                (3, 1.0, C),
                (4, 1.0, L),
                (5, 1.0, R),
            ])];
            GAINS
        }
        (6, speaker_mode::STEREO) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L), (2, 0.5, C), (3, 0.5, C), (4, 0.5, L)]),
                row(&[(1, 1.0, R), (2, 0.5, C), (3, 0.5, C), (5, 0.5, R)]),
            ];
            GAINS
        }
        (6, speaker_mode::QUAD) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L), (2, 0.5, C), (3, 0.25, C)]),
                row(&[(1, 1.0, R), (2, 0.5, C), (3, 0.25, C)]),
                NONE,
                NONE,
            ];
            GAINS
        }
        (6, speaker_mode::SURROUND) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L)]),
                row(&[(1, 1.0, R)]),
                row(&[(2, 1.0, C)]),
                row(&[(5, 1.0, R)]),
                NONE,
            ];
            GAINS
        }
        (6, speaker_mode::MODE_5POINT1) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L)]),
                row(&[(1, 1.0, R)]),
                row(&[(2, 1.0, C)]),
                row(&[(3, 1.0, C)]),
                row(&[(4, 1.0, L)]),
                row(&[(5, 1.0, R)]),
            ];
            GAINS
        }
        (6, speaker_mode::MODE_7POINT1) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L)]),
                row(&[(1, 1.0, R)]),
                row(&[(2, 1.0, C)]),
                row(&[(3, 1.0, C)]),
                row(&[(4, 1.0, L)]),
                row(&[(5, 1.0, R)]),
                row(&[(4, 1.0, L)]),
                row(&[(5, 1.0, R)]),
            ];
            GAINS
        }
        (7, speaker_mode::MONO) => {
            const GAINS: &[InputRow] = &[NONE];
            GAINS
        }
        (7, speaker_mode::STEREO) => {
            const GAINS: &[InputRow] = &[NONE, NONE];
            GAINS
        }
        (7, speaker_mode::QUAD) => {
            const GAINS: &[InputRow] = &[NONE, NONE, NONE, NONE];
            GAINS
        }
        (7, speaker_mode::SURROUND) => {
            const GAINS: &[InputRow] = &[NONE, NONE, NONE, NONE, NONE];
            GAINS
        }
        (7, speaker_mode::MODE_5POINT1) => {
            const GAINS: &[InputRow] = &[NONE, NONE, NONE, row(&[(3, 1.0, C)]), NONE, NONE];
            GAINS
        }
        (7, speaker_mode::MODE_7POINT1) => {
            const GAINS: &[InputRow] = &[
                NONE,
                NONE,
                NONE,
                row(&[(3, 1.0, C)]),
                NONE,
                NONE,
                NONE,
                NONE,
            ];
            GAINS
        }
        (8, speaker_mode::MONO) => {
            const GAINS: &[InputRow] = &[row(&[
                (0, 1.0, L),
                (1, 1.0, R),
                (2, 1.0, C),
                (3, 1.0, C),
                (4, 1.0, L),
                (5, 1.0, R),
                (6, 1.0, L),
                (7, 1.0, R),
            ])];
            GAINS
        }
        (8, speaker_mode::STEREO) => {
            const GAINS: &[InputRow] = &[
                row(&[
                    (0, 1.0, L),
                    (2, 0.5, C),
                    (3, 0.5, C),
                    (4, 0.5, L),
                    (6, 0.75, L),
                ]),
                row(&[
                    (1, 1.0, R),
                    (2, 0.5, C),
                    (3, 0.5, C),
                    (5, 0.5, R),
                    (7, 0.75, R),
                ]),
            ];
            GAINS
        }
        (8, speaker_mode::QUAD) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L), (2, 0.5, C), (3, 0.25, C)]),
                row(&[(1, 1.0, R), (2, 0.5, C), (3, 0.25, C)]),
                NONE,
                NONE,
            ];
            GAINS
        }
        (8, speaker_mode::SURROUND) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L)]),
                row(&[(1, 1.0, R)]),
                row(&[(2, 1.0, C)]),
                row(&[(5, 1.0, R), (7, 1.0, R)]),
                NONE,
            ];
            GAINS
        }
        (8, speaker_mode::MODE_5POINT1) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L)]),
                row(&[(1, 1.0, R)]),
                row(&[(2, 1.0, C)]),
                row(&[(3, 1.0, C)]),
                row(&[(4, 1.0, L), (6, 1.0, L)]),
                row(&[(5, 1.0, R), (7, 1.0, R)]),
            ];
            GAINS
        }
        (8, speaker_mode::MODE_7POINT1) => {
            const GAINS: &[InputRow] = &[
                row(&[(0, 1.0, L)]),
                row(&[(1, 1.0, R)]),
                row(&[(2, 1.0, C)]),
                row(&[(3, 1.0, C)]),
                row(&[(4, 1.0, L)]),
                row(&[(5, 1.0, R)]),
                row(&[(6, 1.0, L)]),
                row(&[(7, 1.0, R)]),
            ];
            GAINS
        }
        _ => &[],
    }
}

/// A multichannel voice's `[output * width + input]` gains into the layout of `mode`, and the
/// entries in use. The 2D part is [`input_layout`] with each gain's side balanced by `pan`; the
/// 3D part pans each input on its own turned direction ([`spatial::input_levels_3d`]). The
/// spatial blend mixes both parts' speaker levels, then the blended attenuation and `volume`
/// scale them. Unity 6000.0.71f1, tests/projects/audiopitch SIX_LAYOUTS.md, SIX_SPATIAL.md
/// and INPUT_CONTEXTS.md.
pub(in crate::mixer) fn input_matrix(
    width: usize,
    mode: i32,
    speakers: Option<&SpeakerLayout>,
    panning: &spatial::Panning,
    pan: f32,
    volume: f32,
) -> (Matrix, usize) {
    let layout = input_layout(width, mode);
    let mut matrix = [0.0; MATRIX_ENTRIES];
    // The Mono output's graph carries its single speaker on both lanes.
    let lanes = if mode == speaker_mode::MONO {
        2
    } else {
        layout.len()
    };
    let entries = lanes * width;
    let [left, right] = spatial::balance(pan);
    let balance = |side| match side {
        Side::L => left,
        Side::R => right,
        Side::C => 1.0,
    };
    let row = |output: usize| &layout[output.min(layout.len().saturating_sub(1))];
    if layout.is_empty() {
        return (matrix, 0);
    }
    if panning.blend <= 0.0 {
        for output in 0..lanes {
            for (input, gain) in row(output)[..width].iter().enumerate() {
                matrix[output * width + input] = gain.gain * (balance(gain.side) * volume);
            }
        }
        return (matrix, entries);
    }
    let three_d = match (mode, speakers) {
        (speaker_mode::MONO, _) => spatial::Speakers::Mono,
        (_, Some(layout)) => spatial::Speakers::Surround(layout),
        _ => spatial::Speakers::Stereo,
    };
    let (flat, blend) = (1.0 - panning.blend, panning.blend);
    let scale = panning.volume * volume;
    let turns = spatial::input_turns(width);
    let mut levels = [0.0; 8];
    for (input, turn) in turns[..width].iter().enumerate() {
        spatial::input_levels_3d(three_d, panning, *turn, &mut levels);
        for output in 0..lanes {
            let gain = row(output)[input];
            let level = if mode == speaker_mode::MONO {
                levels[0]
            } else {
                levels[output]
            };
            matrix[output * width + input] =
                (flat * (gain.gain * balance(gain.side)) + blend * level) * scale;
        }
    }
    (matrix, entries)
}

pub(in crate::mixer) fn source_spatial(
    p: &SourceParams,
    listener: &Listener,
    config: MixerConfig,
    speakers: Option<&SpeakerLayout>,
) -> spatial::Spatialized {
    let (sampled_listener, doppler_listener_position) = p
        .listener_snapshot
        .map_or((*listener, None), |(pose, doppler)| (pose, Some(doppler)));
    spatial::spatialize_in(
        &SourceSpatial {
            position: p.position,
            velocity: p.velocity,
            doppler_listener_position,
            pan_stereo: p.pan_stereo,
            spatial_blend: p.spatial_blend,
            spread: p.spread,
            doppler_level: p.doppler_level,
            min_distance: p.min_distance,
            max_distance: p.max_distance,
            rolloff_mode: p.rolloff_mode,
            rolloff_curve: p
                .rolloff_scalar
                .as_ref()
                .map(std::slice::from_ref)
                .or_else(|| (!p.rolloff_curve.is_empty()).then_some(&p.rolloff_curve[..])),
            spatial_blend_curve: p
                .spatial_blend_scalar
                .as_ref()
                .map(std::slice::from_ref)
                .or_else(|| {
                    (!p.spatial_blend_curve.is_empty()).then_some(&p.spatial_blend_curve[..])
                }),
            spread_curve: p
                .spread_scalar
                .as_ref()
                .map(std::slice::from_ref)
                .or_else(|| (!p.spread_curve.is_empty()).then_some(&p.spread_curve[..])),
        },
        &sampled_listener,
        config.rolloff_scale,
        config.doppler_factor,
        p.has(source_flags::SPATIAL_STEREO),
        speakers,
    )
}

/// Gain entries of a voice matrix: up to eight inputs for up to eight output channels.
pub(in crate::mixer) const MATRIX_ENTRIES: usize = 8 * MAX_INPUT_CHANNELS;

/// Output-major gains, `[output * inputs + input]`: two inputs for ordinary voices, the clip's
/// width for measured multichannel voices.
pub(in crate::mixer) type Matrix = [f32; MATRIX_ENTRIES];

/// A two-input matrix of `gains` (`[output * 2 + input]`), the other entries zero.
pub(in crate::mixer) fn two_input_matrix(gains: &[f32]) -> Matrix {
    let mut matrix = [0.0; MATRIX_ENTRIES];
    matrix[..gains.len()].copy_from_slice(gains);
    matrix
}

/// A source's state for this block that [`input_matrix`] needs.
#[derive(Clone, Copy, Default)]
pub(in crate::mixer) struct Inputs {
    pub(in crate::mixer) mode: i32,
    pub(in crate::mixer) speakers: Option<SpeakerLayout>,
    pub(in crate::mixer) panning: spatial::Panning,
    pub(in crate::mixer) pan: f32,
    pub(in crate::mixer) volume: f32,
    /// Native spatializer/ambisonic 4-channel paths leave LFE silent in 5.1/7.1
    /// (`tests/projects/audionativedsp` `layout.mode5point1/mode7point1.spat_quad_pass`, `ambi`).
    pub(in crate::mixer) zero_quad_lfe: bool,
}

impl Inputs {
    pub(in crate::mixer) fn matrix(&self, width: usize) -> (Matrix, usize) {
        let (mut mat, entries) = input_matrix(
            width,
            self.mode,
            self.speakers.as_ref(),
            &self.panning,
            self.pan,
            self.volume,
        );
        if self.zero_quad_lfe
            && width == 4
            && matches!(
                self.mode,
                speaker_mode::MODE_5POINT1 | speaker_mode::MODE_7POINT1
            )
            && entries >= 4 * width
        {
            mat[3 * width..4 * width].fill(0.0);
        }
        (mat, entries)
    }
}

/// Two-input gain matrix (up to 8 output channels × 2 inputs = 16 floats).
pub(in crate::mixer) type TwoInputMatrix = [f32; spatial::MATRIX_ENTRIES];

#[inline]
fn stereo_two_input_matrix(values: &[f32; 4]) -> TwoInputMatrix {
    let mut matrix = [0.0; spatial::MATRIX_ENTRIES];
    matrix[..4].copy_from_slice(values);
    matrix
}

/// A source's output gains for this block, before each voice picks its clip's matrix.
#[derive(Clone, Copy)]
pub(in crate::mixer) struct VoiceGains {
    /// Stereo clips.
    pub(in crate::mixer) target: TwoInputMatrix,
    /// Mono clips, when the release's spatial profile measured them separately.
    pub(in crate::mixer) mono_target: Option<TwoInputMatrix>,
    /// A 2D source's pan, applied with the equal-power law to mono clips without `mono_target`.
    pub(in crate::mixer) mono_pan: Option<f32>,
    /// The matrix entries in use: the front pair's four, then two per extra output channel.
    pub(in crate::mixer) entries: usize,
    /// Measured output can retain every decoded input of a clip wider than stereo.
    pub(in crate::mixer) input_mode: InputMode,
    /// What [`input_matrix`] needs for such a voice.
    pub(in crate::mixer) inputs: Inputs,
}

impl VoiceGains {
    /// Front-pair gains (stereo, Prologic).
    pub(in crate::mixer) fn stereo(
        target: [f32; 4],
        mono_target: Option<[f32; 4]>,
        mono_pan: Option<f32>,
    ) -> Self {
        Self {
            target: stereo_two_input_matrix(&target),
            mono_target: mono_target.map(|matrix| stereo_two_input_matrix(&matrix)),
            mono_pan,
            entries: 4,
            input_mode: InputMode::Legacy,
            inputs: Inputs::default(),
        }
    }
    /// Every output channel of a surround layout of `channels` channels.
    pub(in crate::mixer) fn surround(
        gains: &spatial::SurroundGains,
        volume: f32,
        channels: usize,
    ) -> Self {
        Self {
            target: gains.stereo.map(|g| g * volume),
            mono_target: Some(gains.mono.map(|g| g * volume)),
            mono_pan: None,
            entries: channels * 2,
            input_mode: InputMode::Legacy,
            inputs: Inputs::default(),
        }
    }
    /// A mono output: every voice enters the graph already mono, on both lanes, so
    /// channel-symmetric effects (such as the Pitch Shifter) process it as Unity processes its
    /// single channel and the final `(left + right) / 2` returns it unchanged.
    pub(in crate::mixer) fn mono_output(gains: &spatial::MonoGains, volume: f32) -> Self {
        let [left, right] = gains.stereo.map(|g| g * volume);
        let mono = gains.mono * volume;
        Self::stereo(
            [left, right, left, right],
            Some([mono, 0.0, mono, 0.0]),
            None,
        )
    }
    /// The two-input matrix of a clip with `channels` channels (a mono clip feeds both inputs).
    #[inline]
    pub(in crate::mixer) fn two_input_matrix(&self, channels: usize) -> TwoInputMatrix {
        let mono = channels == 1;
        let mut target = match self.mono_target {
            Some(matrix) if mono => matrix,
            _ => self.target,
        };
        if mono
            && self.mono_target.is_none()
            && let Some(pan) = self.mono_pan
        {
            let pan = pan.clamp(-1.0, 1.0);
            let linear = spatial::balance(pan);
            let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
            let equal_power = [angle.cos(), angle.sin()];
            for channel in 0..2 {
                let scale = if linear[channel] > 0.0 {
                    equal_power[channel] / linear[channel]
                } else {
                    0.0
                };
                target[channel * 2] *= scale;
                target[channel * 2 + 1] *= scale;
            }
        }
        target
    }
    /// The matrix of a clip with `channels` channels (a mono clip feeds both inputs).
    pub(in crate::mixer) fn matrix(&self, channels: usize) -> Matrix {
        two_input_matrix(&self.two_input_matrix(channels))
    }
}

/// Output channel `output` of a voice frame through its matrix `m` of `inputs` inputs per output.
pub(in crate::mixer) fn matrix_output(
    m: &Matrix,
    input: &[f32; MAX_INPUT_CHANNELS],
    inputs: usize,
    output: usize,
) -> f32 {
    let row = &m[output * inputs..(output + 1) * inputs];
    let mut value = row[0] * input[0];
    for (gain, input) in row[1..].iter().zip(&input[1..]) {
        value += gain * input;
    }
    value
}

#[allow(clippy::too_many_arguments)]
pub(in crate::mixer) fn source_playback_params(
    source: &Source,
    s: &spatial::Spatialized,
    groups: &HashMap<u64, Group>,
    group_nodes: &HashMap<u64, GroupNode>,
    listener_volume: f32,
    has_listener: bool,
    config: MixerConfig,
    speakers: Option<SpeakerLayout>,
    multichannel_voices: bool,
) -> (PlaybackPitch, VoiceGains) {
    let flags = source.params.flags;
    let group = match source.params.group {
        0 => Group {
            gain: 1.0,
            pitch: 1.0,
        },
        g => groups.get(&g).copied().unwrap_or(Group {
            gain: 1.0,
            pitch: 1.0,
        }),
    };
    let routed = group_nodes.contains_key(&source.params.group);
    let mut volume = source.params.volume.max(0.0) * if routed { 1.0 } else { group.gain };
    if flags & source_flags::MUTE != 0 || !has_listener {
        volume = 0.0;
    }
    if flags & source_flags::IGNORE_LISTENER_VOLUME == 0 {
        volume *= listener_volume;
    }
    let pitch = PlaybackPitch {
        source: source.params.pitch,
        group: group.pitch,
        doppler: s.pitch,
    };
    let gains = source_voice_gains(source, s, volume, config, speakers, multichannel_voices);
    (pitch, gains)
}

pub(in crate::mixer) fn source_voice_gains(
    source: &Source,
    s: &spatial::Spatialized,
    volume: f32,
    config: MixerConfig,
    speakers: Option<SpeakerLayout>,
    multichannel_voices: bool,
) -> VoiceGains {
    let layout = config.output_channels();
    let mut gains = if config.speaker_mode == speaker_mode::MONO {
        VoiceGains::mono_output(&s.mono_output, volume)
    } else if let Some(surround) = &s.surround {
        VoiceGains::surround(surround, volume, layout)
    } else {
        VoiceGains::stereo(
            s.matrix.map(|g| g * volume),
            s.mono_matrix.map(|m| m.map(|g| g * volume)),
            two_d(&source.params).then_some(source.params.pan_stereo),
        )
    };
    gains.input_mode = InputMode::of(&source.params, multichannel_voices, config.speaker_mode);
    gains.inputs = Inputs {
        mode: config.speaker_mode,
        speakers,
        panning: s.panning,
        pan: source.params.pan_stereo,
        volume,
        zero_quad_lfe: false,
    };
    gains
}
