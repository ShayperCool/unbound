mod commands;
mod lifecycle;
mod matrix;
mod playback;
mod resources;
mod types;
mod unheard;
mod update;
mod voice;

pub use matrix::INPUT_UNSUPPORTED;
pub use types::{Source, SourceParams};

pub(crate) use resources::PreparedSourceResources;
pub(crate) use types::{CompletedVoice, Voice};

#[cfg(test)]
pub(super) use matrix::input_matrix;
pub(super) use matrix::{
    InputMode, Inputs, MATRIX_ENTRIES, MAX_INPUT_CHANNELS, Matrix, VOICE_GAIN_RAMP_FRAMES,
    VoiceGains, matrix_output, source_playback_params, source_spatial, source_voice_gains,
};
pub(super) use playback::{
    render_ambisonic_voice_locked, render_one_shot_voices, render_source_voices, voice_target,
};
pub(super) use resources::{say_generator_spatializer, say_plugin_zone_send};
pub(super) use types::{GeneratorState, frame_of};
pub(super) use unheard::{
    advance_unheard_source_voices, advance_unheard_voice, is_simple_unheard_source,
    move_unheard_voice,
};
#[cfg(test)]
pub(super) use voice::decoded_voice_frame;
pub(super) use voice::{
    PlaybackPitch, ZoneSend, ZoneSendState, advance_voice, render_voice_locked,
    retire_voice_stream, voice_frame,
};
