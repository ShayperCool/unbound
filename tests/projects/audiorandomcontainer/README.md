# audiorandomcontainer

Measures Unity 6000.0.71f1 `AudioRandomContainer` (classID `1307931743`) and
`AudioContainerElement` (classID `1233149941`) YAML asset deserialization,
`AudioSource.resource` / `AudioSource.clip` interaction, pitch sanitization,
clip-only API diagnostics, playback modes, automatic triggering, loop modes,
and rendered audio output.

## Scope

- Serialized `.asset` loading of `AudioRandomContainer` and its sub-asset
  `AudioContainerElement` entries (all 18 container fields and 3 element fields),
  plus prefab `AudioSource.m_Resource` resolution and `playOnAwake`.
- `Object.Instantiate` on `AudioRandomContainer` and `AudioContainerElement`.
- `AudioSource.resource` and `AudioSource.clip` getter/setter interaction,
  including switching between `AudioClip`, `AudioRandomContainer`, and `null`.
- Controls comparing clip vs container behavior on `time`, `timeSamples`,
  `SetScheduledStartTime`, `SetScheduledEndTime`, and negative/zero `pitch`.
- Lifecycle (`Play`, `Pause`, `UnPause`, `Stop`, `PlayDelayed`, `PlayScheduled`,
  `PlayOneShot` on a container source, disabled source warning, empty container
  warning, `Infinite`+`Pulse` load-time `0.01s` floor clamp, and `Clips`+`Pulse`
  zero-interval `AudioSource.loop = true` infinite-pulse stop guard).
- `AudioRenderer` waveform verification of `Sequential` element order (skipping
  disabled and null-clip elements), container and element dB volume gain,
  container pitch shift in cents, `Automatic` `Offset` (`Clips` loop mode) and
  `Pulse` (`Cycles` loop mode), `Random` `avoidRepeatingLast` and randomization
  range invariants, and `Shuffle` full-cycle coverage.

## Tolerance

Numeric values compare with `tolerance = 1e-5` (tight enough to validate exact
YAML/API floats such as `0.0001` pitch sanitization and `0.05` trigger time,
while covering `render.seq2.rmsRatio`). Frequency checks are recorded as
booleans; strings, booleans, warnings, and enum/integer fields compare exactly.

## Recording & Gating

```bash
python3 tests/projects/audiorandomcontainer/run.py record --label a
python3 tests/projects/audiorandomcontainer/run.py record --label b
python3 tests/projects/audiorandomcontainer/run.py publish a b
python3 tests/projects/audiorandomcontainer/run.py gate
```
