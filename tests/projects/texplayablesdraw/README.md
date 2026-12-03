# texplayablesdraw

Measures `UnityEngine.Experimental.Playables.TexturePlayableOutput` GPU drawing (`CameraPlayable`,
`MaterialEffectPlayable`, `TextureMixerPlayable`, and `TexturePlayableOutput`) in Play mode against
Unity 6000.0.71f1 (two byte-identical Linux GPU batch Editor captures in `Reference/unity-6000.0.71f1/`).
Tolerance `1e-2`.

* `cam.*`, `output.*`: `CameraPlayable` copying `camera.targetTexture` to same-size, different-size
  (including `RenderTexture.active` update), and different-format (`ARGBFloat`) targets, disabled
  camera that never called `Render()`, preserving `RenderTexture.active`, `camera.targetTexture == null`,
  `camera == null` (fresh and after valid), null source playable, null target, and paused root node.
* `mat.*`: `MaterialEffectPlayable` single-pass, two-input pass, all-passes (`pass = -1`), chained
  effects, null material, material with no texture properties (`Unlit/Color`), and preserving
  `RenderTexture.active`.
* `mix.*`: `TextureMixerPlayable` blending weights `(1,0)`, `(0,1)`, `(0.5,0.5)`, `(0.25,0.75)`,
  single active input with weight `0.5`, unnormalized `(1,1)`, paused input skipped, 3-input cap,
  zero weights (fresh and after valid), differing input sizes (`4x4` + `8x8`), and preserving
  `RenderTexture.active`.
* `loop.playing`: automatic evaluation via `PlayableGraph.Play()` across frames.

    python3 tests/projects/texplayablesdraw/run.py --label L record   # twice, then publish
    python3 tests/projects/texplayablesdraw/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/texplayablesdraw/run.py gate
