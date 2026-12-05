# Animation SyncLayer and AnimatorControllerPlayable parameter curve controls

Unity 6000.0.71f1, Play mode (`Assets/Editor/AnimSyncCurveProbe.cs`). Reuses the project settings
and scene from `tests/projects/animatorapi`.

Sections:
* `synclayer.*`: `Animation.SyncLayer` with `WrapMode.Once` (both positive speeds, both negative
  speeds, mixed-sign speeds with positive and negative net synced speed, `CrossFade`/`Blend` fadeout),
  `WrapMode.Loop` with negative speeds and exact speed cancellation (`avgNormSpeed == 0`), weights
  dropping to zero after a prior sync and reassigning `AnimationState.speed`, and calling
  `SyncLayer` off the main thread.
* `playablecurve.*`: `AnimatorControllerPlayable.IsParameterControlledByCurve` and curve-driven
  parameter values under outer `AnimationMixerPlayable` (own curve at weight 0.5/0/1, sibling
  `AnimationClipPlayable` curving float and int parameters, sibling `AnimatorControllerPlayable`),
  outer `AnimationLayerMixerPlayable`, unconnected playables, and multi-Animator `PlayableGraph`s
  (separate outputs to two Animators, null-target first output, two outputs targeting the same
  Animator, moving or sharing a playable between two Animator outputs, and curves on the
  Animator's own `runtimeAnimatorController`).

```
python3 tests/projects/animsynccurve/run.py record --label native1
python3 tests/projects/animsynccurve/run.py record --label native2
python3 tests/projects/animsynccurve/run.py publish native1 native2
UNBOUND=<unbound> python3 tests/projects/animsynccurve/run.py gate
```

Numeric values compare within `1e-4`; strings and booleans compare exactly.
