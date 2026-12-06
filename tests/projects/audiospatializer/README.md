# audiospatializer

Measures native audio spatializer and ambisonic decoder plugins (`AudioPluginInterface.h`, API version `0x010403`) against Unity 6000.0.71f1:

- Plugin discovery (recorded in a second Editor session on a project the first session imported, as a real project opens): which native libraries register their effects at startup and after a script's first call into them, by file name (the documented case-insensitive `audioplugin` prefix, with and without `lib`) and "Load on startup" (`isPreloaded`) (`run.py` `LIBRARIES`, compiled as `.so` on Linux x86_64 and as a mix of `.dylib`, directory `.bundle` including renamed `CFBundleExecutable`, and flat `.bundle` on macOS arm64); plain effects are left out of `AudioSettings.GetSpatializerPluginNames`.
- `AudioSettings.GetSpatializerPluginNames`, `GetSpatializerPluginName`, `SetSpatializerPluginName` (valid, empty, null, invalid, ambisonic, plain effect, `OnAudioConfigurationChanged`).
- `AudioSource.SetSpatializerFloat` / `GetSpatializerFloat` (defaults, clamping, out-of-range indices, `spatialize = false` vs `true`, before/during/after playback, live updates, plugin switching/clearing).
- `UnityAudioEffectState` and `UnityAudioSpatializerData` fields (`structsize`, `samplerate`, `dspbuffersize`, `hostapiversion`, `inchannels`, `outchannels`, `length`, `listenermatrix`, `sourcematrix`, `spatialblend`, `reverbzonemix`, `spread`, `stereopan`, `minDistance`, `maxDistance`).
- `AudioSource.spatializePostEffects` ordering relative to `OnAudioFilterRead`, at attenuation 1 and at a distance where the Linear rolloff gives 0.7 (`spat.post_effects_*_attn`: with post effects the filter sees the unattenuated signal and the attenuation follows the spatializer).
- A stereo clip into a spatializer (`spat.stereo_clip`: left to left, right to right, unscaled).
- Where a non-looping clip's sound starts and ends on a spatialized and a plain source (`*.play_once`, `*.one_shot`, `*.one_shot_again`: frames carrying sound, first and last frame).
- `UnityAudioEffectDefinitionFlags_AppliesDistanceAttenuation` and `distanceattenuationcallback`.
- Ambisonic decoder plugin (`IsAmbisonicDecoder | UseOutputChannelCount`) with a 4-channel `ambisonic: 1` clip vs a plain 4-channel clip: `SetAmbisonicDecoderFloat` / `GetAmbisonicDecoderFloat`, `UnityAudioAmbisonicData` (`ambisonicOutChannels`, `volume`, `mute`, matrices), and interaction with `AudioSource.spatialize`.

Numeric tolerance: `0.002` (audio/matrix rounding).
