# macOS Metal FrameTimingManager

`FrameTimingManager` and `FrameTiming` invariants in Play mode on Unity 6000.0.71f1 (macOS arm64,
Metal). `Assets/Scripts/MacFrameTimingProbe.cs` records structural invariants and hardware GPU time
scaling controls without asserting raw wall-clock durations:

* **Static queries** (`metal.*`, `timing.enabled`, `timing.cpuFrequency`, `timing.gpuFrequency`,
  `timing.vsyncs*`, `timing.zeroFrames`, `timing.default`): active device `Metal`, feature enabled,
  CPU timer frequency `999999999`, GPU timer frequency `1000000000`, `GetVSyncsPerSecond()`
  returning the rounded display refresh rate (`60` on a 59.95 Hz display), zero-frame request, and
  default `FrameTiming`.
* **Automatic capture & ring growth** (`timing.autoCaptureWithoutCall`, `timing.captureNoEffect`,
  `timing.growsAtMostOnePerFrame`, `timing.countAfter15`, `timing.countOf2`, `timing.newestFirst`,
  `timing.latestSpanUnderOneSecond`): frames accumulate automatically without calling
  `CaptureFrameTimings()`, explicit captures do not alter available counts, and frames are returned
  newest first.
* **`vSyncCount` & `syncInterval`** (`timing.vSync1.*`, `timing.vSync0.*`, `timing.vSync2.*`):
  positive CPU, main, render, and GPU frame times, non-negative present-wait time (which is
  timing-dependent on macOS Metal), ordered timestamps with
  `cpuTimeFrameComplete == cpuTimePresentCalled`, and `syncInterval == 1` across `vSyncCount` 1, 0,
  and 2 while `GetVSyncsPerSecond()` stays at the rounded display refresh rate.
* **Dynamic resolution scales** (`timing.resizedScale`, `timing.restoredScale`): `widthScale` and
  `heightScale` reflect `ScalableBufferManager.ResizeBuffers(0.5f, 0.75f)` and return to `1x1`.
* **GPU workload scaling control** (`gpu.*`): idle camera rendering vs. sustained heavy fragment
  shader blits into a 512x512 render texture (`Hidden/MacFrameTimingHeavyGpu`), verifying that both
  idle and heavy frames report strictly positive `gpuFrameTime`, `cpuTimeFrameComplete ==
  cpuTimePresentCalled`, and the heavy median `gpuFrameTime` is more than 2x the idle median and
  greater than 1 ms.
* **Delay & ring capacity** (`timing.capacity`, `timing.longFrameNewestAfter`,
  `timing.longFrameIndexAfter10`, `timing.ring*`): 250 ms CPU sleep becomes the newest entry four
  frames later (index 6 ten frames later), capacity is 32, and the 28 completed ring entries
  (`0..27`; in the Editor, entries `28..31` wrap into the 4 in-flight frames) are strictly
  newest-first, ordered, have positive `gpuFrameTime`, non-negative present wait, and
  `syncInterval == 1`.

```bash
python3 tests/projects/macframetiming/run.py editor  --release 6000.0.71f1 --label <label>
python3 tests/projects/macframetiming/run.py publish --release 6000.0.71f1 --label <label>
python3 tests/projects/macframetiming/run.py unbound --release 6000.0.71f1
```

On non-macOS hosts, `unbound` exits 0 as not applicable.

Contracts: [Frame timing manager](https://docs.unity3d.com/6000.0/Documentation/Manual/frame-timing-manager.html)
(always active in the Editor; four-frame delay; Metal GPU frame time supported on macOS),
[FrameTimingManager.GetVSyncsPerSecond](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/FrameTimingManager.GetVSyncsPerSecond.html),
[FrameTiming](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/FrameTiming.html).
