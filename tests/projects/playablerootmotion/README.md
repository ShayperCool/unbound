# Generic playable root motion and AnimationStream velocity/rotation controls

Unity 6000.0.71f1, Play mode (`Assets/Editor/PlayableRootMotionProbe.cs`).

Covers generic (non-humanoid) playable graph root motion and `AnimationStream` root-motion
queries/writes with an absolute numeric tolerance of `2e-4`:
* `clipJob.*`: `AnimationClipPlayable` -> `IAnimationJob` reading `velocity`, `angularVelocity`,
  `rootMotionPosition`, `rootMotionRotation` in `ProcessRootMotion` and `ProcessAnimation` under a
  rotated non-uniformly scaled parent (Euler and quaternion root curves, loop wrap crossing,
  negative playback speed, `applyRootMotion = false`, and `OnAnimatorMove` with `applyRootMotion = false`).
* `mixer.*`: `AnimationMixerPlayable` blending two translating + rotating clips at unit (`0.5/0.5`),
  under-unit (`0.3/0.3`), over-unit (`0.8/0.6`), and endpoint (`1/0`, `0/1`) weights.
* `layer.*`: `AnimationLayerMixerPlayable` override layers (`0.0`, `0.4`, `1.0`), additive layers
  (`0.5`, `1.0`), an override layer whose clip animates only a child transform, and an override layer
  whose `AvatarMask` excludes the root.
* `ctrlJob.*`: `AnimatorControllerPlayable` -> `IAnimationJob` reading stream velocities and
  overriding `velocity` / `angularVelocity` in `ProcessRootMotion`.
* `copyMotion.*`: two-input `IAnimationJob` reading both input streams and calling
  `CopyAnimationStreamMotion(GetInputStream(1))`.
* `noProcessInputs.*`: `AnimationScriptPlayable` with `SetProcessInputs(false)` setting stream
  velocities directly.
* `outputs.*`: weighted single output (`0.5`) and two blended outputs (`1.0`, `0.5`) on one Animator.

```
python3 tests/projects/playablerootmotion/run.py record --label native1
python3 tests/projects/playablerootmotion/run.py record --label native2
python3 tests/projects/playablerootmotion/run.py publish native1 native2
UNBOUND=<unbound> python3 tests/projects/playablerootmotion/run.py gate
```
