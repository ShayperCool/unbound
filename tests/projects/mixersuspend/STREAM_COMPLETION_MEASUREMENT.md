# Streamed AudioClip completion and buffer lifetime controls

Unity 6000.0.71f1, Linux Editor, AudioRenderer, stereo 48000 Hz, 1024-frame DSP
buffers. Two independent Editor captures agree bit for bit across all 200,192
records (metadata, log strings and PCM samples). The engine-only gate is
`stream_completion.py gate --release 6000.0.71f1`.

The controls extend `stream_clocks.py` across PCM, Vorbis and ADPCM assets,
`Streaming`, `CompressedInMemory` and `DecompressOnLoad` load types, mono,
stereo and 4-channel clips, 48000 Hz and 44100 Hz sample rates, `Play`,
`PlayDelayed`, `PlayScheduled`, `SetScheduledEndTime`, `PlayOneShot`,
`AudioSource.loop`, `AudioSource.pitch`, `AudioSource.timeSamples` seek before
and during playback, two-source overlapping ownership, and script-created
streamed clips (`AudioClip.Create(..., stream: true)`). Captures allow
background state publication to settle around each `AudioRenderer.Render`.

| Contract or observation | Divergent control and result |
| --- | --- |
| Documented: [AudioClipLoadType.Streaming](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AudioClipLoadType.Streaming.html) streams audio data on demand; [AudioClip.GetData](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AudioClip.GetData.html) and [AudioClip.SetData](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AudioClip.SetData.html) cannot access streamed or compressed sample arrays. | Mono/stereo `Streaming` clips shorter than 0.5 s (`23999` frames at 48 kHz, `22049` frames at 44.1 kHz, `11265` frames mono) skip the stream buffer: PCM allows `GetData`/`SetData` (with written values verified on `GetData` readback) and keeps `loadState == Loaded` after completion or `Stop`, while Vorbis/ADPCM fail `GetData`/`SetData` with the compressed-samples error and keep `loadState == Loaded`. Clips at or above 0.5 s (`24000` at 48 kHz, `22050` at 44.1 kHz, `36000`) use a stream buffer. |
| Measured, multichannel compressed promotion (`channels >= 3`) | `CompressedInMemory` Vorbis (`vorbis_4ch_cim`) preloads `Loaded` yet uses a stream buffer (`GetData`/`SetData` report streamed-samples error, completion/`Stop` transitions `loadState` to `Unloaded`, and `UnloadAudioData()` on an `Instantiate` clone unloads only the clone without unloading the source). `< 0.5 s` 4-channel `Streaming` Vorbis (`vorbis_4ch_stream_short`) also uses a stream buffer. `CompressedInMemory` 4-channel PCM (`pcm_4ch_cim`) does not (`GetData`/`SetData` succeed with readback, `loadState` stays `Loaded`, and an `Instantiate` clone shares load state with the original). |
| Measured, settled compressed completion clocks | Settled Vorbis (`36000` frames) and ADPCM (`36032` padded frames) `Streaming` clips follow the same DSP clock schedule as PCM across immediate `Play`, `PlayDelayed`, `PlayScheduled`, `SetScheduledEndTime`, `loop`, and `pitch = 2`. |
| Measured, automatic stream-buffer release on completion | Immediately after the completing `AudioRenderer.Render`, `isPlaying` is false, `timeSamples` holds the end sample (`36000`, `36032`, `24000`, or scheduled end `4096`), and `clip.loadState` is still `Loaded`. The following audio update transitions `clip.loadState` to `Unloaded` when that voice still owns the clip's stream buffer. |
| Measured, `PlayOneShot` completion | After the completing render (`b35`), the next audio update (`b36`) releases the stream buffer (`loadState == Unloaded`) while `isPlaying` stays true for that frontier period and turns false on the following update (`b37`). |
| Measured, overlapping latest-voice ownership | With `s1` and `s2` playing the same streamed clip, `s1` completing first leaves `loadState == Loaded` until `s2` completes (`overlap.a`); `s2` ending earlier via `SetScheduledEndTime` releases `loadState` to `Unloaded` even while `s1` continues playing (`overlap.b`). |
| Measured, seek restoration and script-streamed completion | Seeking `timeSamples` before or during playback restores that seek position on the audio update after natural completion (`31904` on 36000-frame clips, `20000` on 23999-frame clips, `4096` on `AudioClip.Create(..., stream: true)`). Explicit `Stop()` or replacing `source.clip` resets the position to `0` so a replacement clip plays from `0`. Script-streamed non-looping clips report full `clip.samples` (`11265`) on the completing render before restoring the seek position. |
| Measured, negative `AudioSource.pitch` | Assigning negative `pitch` on a compressed non-`DecompressOnLoad` clip logs the Unity warning and leaves `pitch` unchanged (`1.0`). Setting `pitch = -2` before assigning such a clip preserves `pitch == -2` on the property, logs the warning on `Play()` or `PlayOneShot()`, and plays forward at `+1x` (`1024` frames per 1024-frame block), including for a PCM clip passed to `PlayOneShot` on that source. Conversely, passing a compressed non-`DecompressOnLoad` clip to `PlayOneShot` on a source with `pitch = -2` and an uncompressed main clip logs no warning and stalls silently while `isPlaying` stays true. Uncompressed `Streaming` PCM and `DecompressOnLoad` Vorbis accept negative pitch without warning. |

These controls cover settled `AudioRenderer` publication and deterministic
stream-buffer lifetime on Unity 6000.0.71f1 Linux. Unsettled burst offline
render latency (`Diagnostics/stream-clock-v1`, `Diagnostics/completion-clocks-v2`)
and real-device closing buffer counts during `AudioSettings.Reset`
(`Diagnostics/reset-threads-v1`) depend on asynchronous background threads and
device teardown timing; they are not documented Unity guarantees and remain
diagnostic only.
