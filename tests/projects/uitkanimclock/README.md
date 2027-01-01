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

## Scheduling during a panel update

The Unity 6000.0 [scheduler API](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/UIElements.IVisualElementScheduledItem.html)
limits execution to attached elements and describes Pause, Resume and ExecuteLater. The
[panel event manual](https://docs.unity3d.com/6000.0/Documentation/Manual/UIE-Panel-Events.html)
places detach before removal and attach after insertion.

The scheduler rows record individual observations in 6000.0.71f1 with a stepped panel clock.
An earlier callback pauses one sibling, pauses then resumes another, delays a third and detaches
a child. Only the resumed sibling runs in that pass. New work and the reattached child run on
the next update. The delayed sibling waits 10 ms. A one-shot that calls ExecuteLater on itself
finishes, and an externally retained one-shot can be resumed after completion. The active flags
track the paused, self-delaying, repeating and detached items respectively. These observations
do not establish a general ordering guarantee for unrelated callbacks.

The control rows show that the item using `Until` is already inactive immediately after its
second callback. The item using `Every(10)` runs at 2000, 2010 and 2020 ms, skipping 2001 ms
even though the first update coincides with its scheduling time.
