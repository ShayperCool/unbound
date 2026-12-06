# Playable root motion: offset, motion-to-delta, remove-scale, pose playables, and humanoid graph shapes

Unity 6000.0.71f1, Play mode (`Assets/Editor/PlayableMotionProbe.cs`).

Covers generic and humanoid playable root-motion graphs with an absolute numeric tolerance of `1e-3`:
* `offset.*`: `AnimationOffsetPlayable` defaults, direct/chained/mixed/unanimated generic and humanoid
  root-motion graphs, `applyRootMotion` on/off, and `OnAnimatorMove`.
* `m2d.*`: `AnimationMotionXToDeltaPlayable` default `IsAbsoluteMotion` and `AnimationClipPlayable`
  default `GetRemoveStartOffset`, absolute vs relative modes with `applyRootMotion` on/off and
  `removeStartOffset` on/off, combined with `AnimationOffsetPlayable` and `AnimationMixerPlayable`
  on generic and humanoid rigs.
* `remScale.*`: `AnimationRemoveScalePlayable` direct and under `AnimationMotionXToDeltaPlayable` on
  scaled generic (including root/child scale curves) and humanoid rigs.
* `pose.*`: `AnimationPosePlayable` defaults and setters (`mustReadPreviousPose`, `readDefaultPose`,
  `applyFootIK`; connecting `AnimationPosePlayable` to an output crashes the Unity 6000.0.71f1 Editor).
* `human.*`: humanoid output graph shapes — shared clip nodes, `AnimatorControllerPlayable` below
  mixers/layer mixers/jobs, job velocity/angularVelocity writes and `CopyAnimationStreamMotion`,
  `SetProcessInputs(false)`, fractional and multiple `AnimationPlayableOutput`s, attached
  `runtimeAnimatorController` (both explicit sequential and deferred player-loop frames) blended
  with a playable output, mirrored clips in mixers, `AnimationClipPlayable`
  `OverrideLoopTime`/`LoopTime`, and `OnAnimatorMove`.

```
python3 tests/projects/playablemotion/run.py record --label native1
python3 tests/projects/playablemotion/run.py record --label native2
python3 tests/projects/playablemotion/run.py publish native1 native2
UNBOUND=<unbound> python3 tests/projects/playablemotion/run.py gate
```
