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
  normal-only, tangent-only, and zero-delta shapes, small-delta sparsity threshold controls (`-0.0`,
  `1e-7`, `1e-6`, `1e-5`, `1.1e-5`, `5e-5`, `1e-4`, diagonal `(7.5e-6,7.5e-6,0)`, split pos+norm
  `(8e-6,0,0)`, plus normal/tangent `1e-6`/`1e-5`/`1.1e-5`/`1e-4`), non-readable
  (`UploadMeshData(true)`) meshes, mutations (`AddBlendShapeFrame`, `ClearBlendShapes`), invalid
  layout enum values, empty/all-zero meshes, and worker-thread exceptions.
- `GetBlendShapeBufferRange`: compares `startIndex`, `endIndex`, and out-of-range error logs across
  empty, zero-delta, single-frame, and multi-frame meshes.
- `PlayerSettings.legacyClampBlendShapeWeights`: compares `GetBlendShapeWeight` and baked vertices
  at `-50`, `50`, `150`, and `250` across a `100`-weight shape, a two-frame (`25`/`100`) shape, and
  an `Over100` (`200`-weight) shape with clamping off vs on, plus edge controls (`clampEdge.*`)
  covering a negative-only frame (`-50`), non-collinear mixed negative/positive frames (`-50` ->
  `-2`, `100` -> `+6`), and a sub-100 frame (`50`) across `-100..150`.

## Usage

```bash
python3 tests/projects/blendshapebuffers/run.py record --label run-a
python3 tests/projects/blendshapebuffers/run.py record --label run-b
python3 tests/projects/blendshapebuffers/run.py publish run-a run-b
python3 tests/projects/blendshapebuffers/run.py gate
```
