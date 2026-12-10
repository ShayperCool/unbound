# FBX empty AnimationCurveNode and channel-detection probe

Measures which animation curves Unity 6000.0.71f1 emits from FBX `AnimationCurveNode`s across
Generic, Legacy, and Humanoid rigs, compression settings, `removeConstantScaleCurves`, multi-layer
takes, pivoted nodes, blendshapes, and animated custom properties. `make_models.py` generates
ASCII FBX 7.4 files (Y up, centimetres, one-second take `"Take 001"` at 30 fps).

| Model | Rig / Settings | Coverage |
|---|---|---|
| `ChannelsGenericOff` | Generic, compression Off | Empty curve nodes (matching & differing defaults), 0-key curves, out-of-span curves, single-axis constant & varying curves (with differing unkeyed T/R/S defaults), non-unit rest scale controls (`ConstScaleNonUnitSame`, `ConstScaleNonUnitToOne`), 2-key cubic scale pulse (`CubicScalePulse`), constant keyed controls (matching & differing rest) across T/R/S |
| `ChannelsGenericReduced` | Generic, KeyframeReduction | Same FBX under KeyframeReduction |
| `ChannelsGenericOptimal` | Generic, Optimal | Same FBX under Optimal compression |
| `ChannelsGenericRemoveConstScale` | Generic, Optimal + `removeConstantScaleCurves: 1` | Verifies constant rest-equal scale curves (unit & non-unit rest, and cubic keys whose keyframe values equal rest) are stripped while differing constant scale curves (including non-unit rest animated to `(1,1,1)`) are kept |
| `ChannelsLegacyOff` | Legacy, compression Off | Same FBX under Legacy rig, compression Off |
| `ChannelsLegacyOptimal` | Legacy, Optimal | Same FBX under Legacy rig, Optimal compression |
| `ChannelsLegacyRemoveConstScale` | Legacy, Optimal + `removeConstantScaleCurves: 1` | Verifies `removeConstantScaleCurves` on Legacy clips |
| `TargetRig` | Generic, `importAnimation: 0` | Matching bone hierarchy with shifted rest offsets used as runtime playback control |
| `MultiLayer` | Generic, Optimal + `importAnimatedCustomProperties: 1` | Two-layer `AnimStack`: empty on both layers, empty L0 + keyed L1, 0-key L0 + keyed L1, custom user property 0-key L0 + keyed L1 |
| `Pivoted` | Generic, Optimal | Nodes with `RotationPivot` (unreferenced, empty curve node, keyed rotation only) and `ScalingPivot` with partial single-axis `Lcl Scaling` whose unkeyed defaults differ from rest (`ScalePivotPartial`) |
| `Extras` | Generic, Optimal + `importAnimatedCustomProperties: 1` | Blendshapes (`DeformPercent`: empty, 0-key, keyed) and custom user property (empty, 0-key, keyed) |
| `HumanMaskNone` | Humanoid, compression Off, default mask | Humanoid skeleton + extra bones (`ExtraEmpty`, `ExtraKeyed`) |
| `HumanMaskModel` | Humanoid, compression Off, `CreateFromThisModel` mask | Same Humanoid FBX with full transform mask enabling extra bones |
| `AllEmptyTake` | Generic, Optimal | Take whose only `AnimationCurveNode`s have 0 connected curves |

`EmptyCurveProbe` records each model's imported clips, curve bindings, evaluated values at 0, 0.5,
and 1 s, the instantiated prefab rest poses of `ChannelsGenericOff` and `AllEmptyTake`, and runtime
playback onto `TargetRig` (Generic via `Animator.Update` and Legacy via `Animation.Sample`) so that
spurious constant curves overwriting target rest poses fail loudly.

The assets are committed. To regenerate them:

```bash
python3 tests/projects/modelanimempty/make_models.py
python3 tests/projects/modelanimempty/run.py create --release 6000.0.71f1
```

Record two independent Editor captures, publish after they match byte-for-byte, and run Unbound:

```bash
python3 tests/projects/modelanimempty/run.py editor --release 6000.0.71f1 --label <label>
python3 tests/projects/modelanimempty/run.py publish --release 6000.0.71f1 --label <label>
python3 tests/projects/modelanimempty/run.py unbound --release 6000.0.71f1
```

What Unity 6000.0.71f1 does (measured):

- On a single-layer `AnimStack`, a transform channel (`Lcl Translation`, `Lcl Rotation`,
  `Lcl Scaling`) or blendshape (`DeformPercent`) emits curves only when at least one connected
  `AnimationCurve` has at least one keyframe whose time span overlaps the take's `[begin, end]`.
  Empty curve nodes (whether defaults match or differ from rest), 0-key curves, and out-of-span
  curves emit no curves across Generic, Legacy, Humanoid, and all compression modes.
- On a non-pivoted single-layer `AnimStack`, a single keyed axis marks its transform channel
  animated. Unkeyed axes of `Lcl Translation` and `Lcl Scaling` take the node's rest `Lcl`
  property; unkeyed axes of `Lcl Rotation` take the `AnimationCurveNode` default.
- On pivoted nodes (`RotationPivot` / `ScalingPivot`), nodes with no animated channels emit no
  curves; nodes with at least one animated channel emit translation, rotation, and scale curves
  evaluated from the full FBX transform (including `AnimationCurveNode` channel defaults on unkeyed
  axes, as seen in `ScalePivotPartial`).
- Constant keyed curves are kept across compression modes unless `removeConstantScaleCurves` is
  enabled, which drops `Lcl Scaling` curves on single-layer stacks whose keyframe values across
  present axes all equal the node's rest `Lcl Scaling` (including non-unit rest scales like
  `(2,2,2)` and cubic curves whose keyframe values match rest, while keeping curves whose keyframe
  values differ from rest even if equal to `(1,1,1)`).
- On a multi-layer `AnimStack` (`layers > 1`), layers are baked before import, so any
  `AnimationCurveNode` on any layer produces a baked curve. For animated custom user properties, a
  0-key curve on an earlier layer does not shadow a keyed curve on a later layer.
- Humanoid clips with a `CreateFromThisModel` mask emit only animated channels of unmasked extra
  bones (not unkeyed channels or empty curve nodes).
- A take whose only curve nodes are empty imports no `AnimationClip`.
- The instantiated prefab's rest pose (`rest.ChannelsGenericOff`) evaluates take 0 at `t = 0`
  including `AnimationCurveNode` defaults.
