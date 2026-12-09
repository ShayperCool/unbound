# UI Toolkit animation clock and Panel.UpdateAnimations

Measures `Panel.TimeSinceStartup`, `Panel.DefaultTimeSinceStartupMs`, `Panel.TimeSinceStartupMs`,
`Panel.UpdateAnimations`, `VisualElement.experimental.animation.Scale`, and CSS transitions in
Unity 6000.0.71f1 Editor Play Mode.

```sh
python3 tests/projects/uitkanimclock/run.py native --label reference-a
python3 tests/projects/uitkanimclock/run.py native --label reference-b
python3 tests/projects/uitkanimclock/run.py publish reference-a reference-b
python3 tests/projects/uitkanimclock/run.py check
```

- `clock.editorDelegate`: `Panel.TimeSinceStartup` is initialized in Editor Play Mode and tracks
  `EditorApplication.timeSinceStartup * 1000.0`.
- `clock.nullFallback`: setting `Panel.TimeSinceStartup = null` falls back to
  `Panel.DefaultTimeSinceStartupMs()` (`(long)(Time.realtimeSinceStartup * 1000f)`).
- `clock.captureFramerateFast`, `clock.captureFramerateSlow`, `clock.timeScaleScaled`: controls
  verifying that `Panel.TimeSinceStartupMs()`, `ValueAnimation<T>.Scale`, and CSS transitions all
  advance on wall time, unaffected by `Time.captureFramerate = 30` (both faster and slower than the
  capture delta) and `Time.timeScale = 0.2f`.
- `update.*`: deterministic millisecond clock stepped solely via `Panel.UpdateAnimations()`,
  confirming it advances both `ValueAnimation<T>.Scale(1f, 200)` (after `display: None -> Flex`
  and `transform.scale = 0.1`) and CSS `opacity` transitions together.
