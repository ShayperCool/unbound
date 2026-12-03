# renderparams

`RenderParams.renderingLayerMask`, `RenderParams.rendererPriority`, `RenderParams.motionVectorMode`,
and `Graphics.RenderMesh(..., prevObjectToWorld)` across all eight `Graphics.Render*` methods in
both a minimal SRP and the Built-in RP, measured in the Unity 6000.0.71f1 Editor
(`Assets/Scripts/RenderParamsProbe.cs`, `Assets/Scripts/RenderParamsSrpAsset.cs`; two
byte-identical Linux GPU batch Editor captures in `Reference/unity-6000.0.71f1/`). Tolerance `1e-3`.

* `defaults.*`: `new RenderParams(mat)` default `renderingLayerMask` (`1`), `rendererPriority` (`0`),
  and `motionVectorMode` (`0` = `Camera`).
* `builtin.rlm.*`: Built-in RP `asuint(unity_RenderingLayer.x)` readback (`0`) for `RenderMesh`,
  a scene `MeshRenderer`, `CommandBuffer.DrawRenderer`, and `CommandBuffer.DrawMesh` with non-default `renderingLayerMask`.
* `builtin.prio.*`: Built-in RP ignores `RenderParams.rendererPriority` (swapping priorities does
  not flip the winner).
* `builtin.mv.*`, `builtin.mvCamMove.*`: Built-in RP `_CameraMotionVectorsTexture` velocity under
  static and moving cameras across `RenderMesh` (`Camera`, `Object` with shifted/same/null
  `prevObjectToWorld`, `ForceNoMotion`), `RenderMeshInstanced` (plain `Matrix4x4[]` falls back to
  camera motion), `RenderMeshPrimitives`, `RenderMeshIndirect`, and `RenderPrimitives` (enabled and
  disabled `"MotionVectors"` pass).
* `rlm.<method>.*`: `FilteringSettings.renderingLayerMask` inclusion/exclusion and shader
  `asuint(unity_RenderingLayer.x)` readback across all eight `Graphics.Render*` methods
  (`RenderMesh`, `RenderMeshInstanced`, `RenderPrimitives`, `RenderMeshPrimitives`,
  `RenderPrimitivesIndirect`, `RenderMeshIndirect`, `RenderPrimitivesIndexed`,
  `RenderPrimitivesIndexedIndirect`).
* `prio.<method>.*`, `prio.mixed.*`: `SortingCriteria.RendererPriority` draw ordering (lower first,
  higher last) across all eight `Graphics.Render*` methods and mixed against a scene `MeshRenderer`.
* `srp.exclMv.*`: `FilteringSettings.excludeMotionVectorObjects = true` for scene `MeshRenderer`
  and `RenderParams` draws across `Camera` (kept), `Object` (excluded when `"MotionVectors"` pass
  is enabled; kept when disabled), and `ForceNoMotion` (excluded when enabled; kept when disabled).
* `srp.mv.*`, `srp.mvDisabled.*`: SRP `PerObjectData.MotionVectors` pass drawing (enabled and
  disabled `"MotionVectors"` pass) and `unity_MatrixPreviousM` / `unity_MotionVectorsParams`
  readback across all eight `Graphics.Render*` methods (`RenderMesh` with shifted/same/null
  `prevObjectToWorld` including identity `objectToWorld`, `RenderMeshInstanced` plain `Matrix4x4[]`
  returning `"none"`, and all six procedural/indirect/indexed methods).

    python3 tests/projects/renderparams/run.py record --label L   # twice, then publish
    python3 tests/projects/renderparams/run.py publish L1 L2
    UNBOUND=<binary> python3 tests/projects/renderparams/run.py gate
