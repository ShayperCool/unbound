# Blend shape GPU buffers and legacy weight clamping

Measures `Mesh.GetBlendShapeBuffer(BlendShapeBufferLayout)`, `Mesh.GetBlendShapeBuffer()`,
`Mesh.GetBlendShapeBufferRange(int)`, `BlendShapeBufferRange`, and
`PlayerSettings.legacyClampBlendShapeWeights` against Unity 6000.0.71f1.

## Contracts and controls

- Unity 6000.0 Scripting API:
  [Mesh.GetBlendShapeBuffer](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Mesh.GetBlendShapeBuffer.html),
  [Mesh.GetBlendShapeBufferRange](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Mesh.GetBlendShapeBufferRange.html),
  [BlendShapeBufferRange](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/BlendShapeBufferRange.html),
  [BlendShapeBufferLayout](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Rendering.BlendShapeBufferLayout.html),
  [PlayerSettings.legacyClampBlendShapeWeights](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/PlayerSettings-legacyClampBlendShapeWeights.html).
- Buffer layouts (`PerShape`, default overload, and `PerVertex`): compares buffer validity, element
  count, stride, `GraphicsBuffer.Target` flags, shared native buffer pointer across views, distinct
  managed wrappers, independent disposal, raw `uint[]` GPU readback words across sparse, multi-frame,
  normal-only, tangent-only, and zero-delta shapes, plus non-readable (`UploadMeshData(true)`) meshes,
  mutations (`AddBlendShapeFrame`, `ClearBlendShapes`), invalid layout enum values, empty/all-zero
  meshes, and worker-thread exceptions.
- `GetBlendShapeBufferRange`: compares `startIndex`, `endIndex`, and out-of-range error logs across
  empty, zero-delta, single-frame, and multi-frame meshes.
- `PlayerSettings.legacyClampBlendShapeWeights`: compares `GetBlendShapeWeight` and baked vertices
  at `-50`, `50`, and `150` with clamping off vs on (control: clamping changes baked vertices at
  `-50` and `150` while leaving `50` unchanged).

## Usage

```bash
python3 tests/projects/blendshapebuffers/run.py record --release 6000.0.71f1 --label run-a
python3 tests/projects/blendshapebuffers/run.py record --release 6000.0.71f1 --label run-b
python3 tests/projects/blendshapebuffers/run.py publish --release 6000.0.71f1 run-a run-b
python3 tests/projects/blendshapebuffers/run.py gate --release 6000.0.71f1
```
