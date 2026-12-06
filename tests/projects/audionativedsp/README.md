# Native Audio DSP Effects, Callbacks, and Non-Stereo Spatializer Probe

Measures Unity's Native Audio Plugin SDK (`AudioPluginInterface.h`) in Unity 6000.0.71f1 for:

- Plain AudioMixer native DSP effects: registration via `MixerEffectDefinitions`, `UnityAudioEffectState` fields, default parameter values, exposed `AudioMixer.SetFloat`/`GetFloat`/`ClearFloat`, parameter range clamping, snapshot transitions, effect and group bypass, slot wet mixing (`0 dB`, `-6 dB`, `-80 dB`, `+6 dB`, live changes), multiple instances in a group, block-0 zero-latency series and parallel alignment, `def.channels = 2` controls, `AudioSettings.Reset` lifecycle, and surround speaker modes.
- Sidechain target native DSP effects (`IS_SIDECHAIN_TARGET`): `MixerEffectDefinitions.EffectCanBeSidechainTarget`, `state.flags`, `Send` routing and level scaling, and sidechain buffer clearing when the send source stops.
- Global listener matrix propagation for mixer effects with `NEEDS_SPATIALIZER_DATA`.
- `getfloatbuffer` callback through `UnityEditor.Audio.AudioMixerEffectController.GetFloatBuffer` and `UnityEditor.Audio.AudioMixerEffectPlugin.GetFloatBuffer` (zero vs non-zero return codes, non-finite float values, unknown buffer name, and null callback).
- `setposition` callback on ambisonic decoder, spatializer, and plain mixer DSP effects across `Play`, `timeSamples` and `time` seeks before and during playback, and looping wrap.
- Non-stereo spatializer and ambisonic decoder plugins across `Mono`, `Stereo`, `Quad`, `Surround` (5.0), `Mode5point1`, `Mode7point1`, and `Prologic` (with an 8-channel device on Linux in `Reference/unity-6000.0.71f1/values.jsonl`, and with a 2-channel CoreAudio Stereo device on macOS arm64 in `Reference/unity-6000.0.71f1/macos-stereo/values.jsonl` where `AudioPluginNativeDspProbe.bundle` is packaged as a macOS bundle directory), including mono/stereo/quad/6-channel clips, `def.channels = 2`, and `spatializePostEffects` controls with and without `OnAudioFilterRead`.

## Running

```bash
python3 tests/projects/audionativedsp/run.py record --label run1
python3 tests/projects/audionativedsp/run.py record --label run2
python3 tests/projects/audionativedsp/run.py publish run1 run2
python3 tests/projects/audionativedsp/run.py gate
```

On macOS arm64, `record` and `publish` default to the `macos-stereo` profile; `gate` verifies both the 2-channel `macos-stereo` reference (`UNBOUND_AUDIO_DEVICE_CHANNELS=2`) and the 8-channel reference (`UNBOUND_AUDIO_DEVICE_CHANNELS=8`) on Linux and macOS.

Numeric tolerance is `0.002` (matching `tests/projects/audiospatializer`).
