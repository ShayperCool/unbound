# VideoPlayer APIOnly audio output

Measures `VideoAudioOutputMode.APIOnly`, `VideoPlayerExtensions.GetAudioSampleProvider`, and
`AudioSampleProvider` in Editor Play mode against Unity 6000.0.71f1 (two agreeing batch Linux GPU
Editor captures in `Reference/unity-6000.0.71f1/`). Tolerance `0.015`.

Uses `Assets/Video/tone.webm` (VP8 64x48, 10 fps, 3 seconds, 48 kHz stereo Vorbis stepping every
0.5 s through 300, 450, 600, 750, 900, and 1050 Hz, left amplitude 0.5, right amplitude 0.25) on
the `video` probe's scene, runner, packages, and settings:

- `validation.*`: `ArgumentOutOfRangeException` on out-of-range track index,
  `InvalidOperationException` on non-`APIOnly` output mode, unprepared player, and disabled track.
- `meta.*`: `valid`, `id > 0`, `trackIndex`, `owner`, `channelCount`, `sampleRate`,
  `maxSampleFrameCount`, defaults (`freeSampleFrameCountLowThreshold`,
  `enableSampleFramesAvailableEvents`, `enableSilencePadding`), repeated lookup identity, and
  empty-buffer `enableSilencePadding` false vs true control.
- `play.*`, `pause.*`, `seek.*`, `loop.*`: tone steps and steady L/R RMS consumed via
  `AudioSampleProvider.ConsumeSampleFrames`, plus `AudioListener.GetOutputData` silence and
  attached `AudioSource.isPlaying == false`.
- `events.*`: `freeSampleFrameCountLowThreshold` + `enableSampleFramesAvailableEvents` +
  `sampleFramesAvailable` re-entrant consumption, and backpressure (no `sampleFramesOverflow`) when
  unconsumed at 2x playback speed.
- `nativeConsume.*` & `lifecycle.*`: `consumeSampleFramesNativeFunction`, `Dispose()` wrapper
  release + re-lookup while prepared, `VideoPlayer.Stop()` invalidating the provider on the next
  update, and `DestroyImmediate()` invalidating it immediately.

```sh
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/videoaudioapi/run.py record --label native-a
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/videoaudioapi/run.py record --label native-b
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/videoaudioapi/run.py publish native-a native-b
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/videoaudioapi/run.py gate
```
