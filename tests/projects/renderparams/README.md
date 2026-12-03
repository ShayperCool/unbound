# renderparams

`RenderParams.renderingLayerMask`, `RenderParams.rendererPriority`, `RenderParams.motionVectorMode`,
and `Graphics.RenderMesh(..., prevObjectToWorld)` across all eight `Graphics.Render*` methods in
both a minimal SRP and the Built-in RP, measured in the Unity 6000.0.71f1 Editor
(`Assets/Scripts/RenderParamsProbe.cs`, `Assets/Scripts/RenderParamsSrpAsset.cs`; two
byte-identical Linux GPU batch Editor captures in `Reference/unity-6000.0.71f1/`). Tolerance `1e-3`.

* `defaults.*`: `new RenderParams(mat)` default `renderingLayerMask` (`1`), `rendererPriority` (`0`),
  and `motionVectorMode` (`0` = `Camera`).
* `builtin.rlm.*`: Built-in RP `asuint(unity_RenderingLayer.x)` readback for `RenderMesh` and a
  scene `MeshRenderer` with non-default `renderingLayerMask`.
* `builtin.prio.*`: Built-in RP ignores `RenderParams.rendererPriority` (swapping priorities does
  not flip the winner).
* `builtin.mv.*`, `builtin.mvCamMove.*`: Built-in RP `_CameraMotionVectorsTexture` velocity for
  `RenderMesh` under static and moving cameras across `Camera`, `Object` with shifted
  `prevObjectToWorld`, `Object` with identical `prevObjectToWorld`, `Object` with `prevObjectToWorld = null`
  (falls back to camera motion), and `ForceNoMotion` (zeroes camera motion).
* `rlm.<method>.*`: `FilteringSettings.renderingLayerMask` inclusion/exclusion and shader
  `asuint(unity_RenderingLayer.x)` readback across all eight `Graphics.Render*` methods
  (`RenderMesh`, `RenderMeshInstanced`, `RenderPrimitives`, `RenderMeshPrimitives`,
  `RenderPrimitivesIndirect`, `RenderMeshIndirect`, `RenderPrimitivesIndexed`,
  `RenderPrimitivesIndexedIndirect`).
* `prio.<method>.*`, `prio.mixed.*`: `SortingCriteria.RendererPriority` draw ordering (lower first,
  higher last) across all eight `Graphics.Render*` methods and mixed against a scene `MeshRenderer`.
* `srp.exclMv.*`: `FilteringSettings.excludeMotionVectorObjects = true` for scene `MeshRenderer`
  and `RenderParams` draws across `Camera` (kept), `Object` (excluded), and `ForceNoMotion` (excluded).
* `srp.mv.*`, `srp.mvDisabled.*`: SRP `PerObjectData.MotionVectors` pass drawing (enabled and
  disabled `"MotionVectors"` pass) and `unity_MatrixPreviousM` / `unity_MotionVectorsParams`
  readback across `Camera`, `Object` (`prevTranslated`, `curShift`, `null`), `ForceNoMotion`,
  `RenderPrimitives`, and `RenderMeshPrimitives`.

    python3 tests/projects/renderparams/run.py record --label L   # twice, then publish
    python3 tests/projects/renderparams/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/renderparams/run.py gate
