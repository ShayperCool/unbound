# renderindirectwrapw

GPU and API parity probe for `Graphics.RenderMeshPrimitives`,
`GraphicsBuffer.IndirectDrawArgs` / `GraphicsBuffer.IndirectDrawIndexedArgs`
(`Graphics.RenderPrimitivesIndirect`, `Graphics.RenderPrimitivesIndexedIndirect`,
`Graphics.RenderMeshIndirect`), and `Texture.wrapModeW` on 3D textures (`Texture3D`
and 3D `RenderTexture`), measured against the Unity 6000.0.71f1 Editor on Linux
NVIDIA RTX 4060 under OpenGL Core (`Reference/unity-6000.0.71f1.jsonl`) and
Vulkan (`Reference/unity-6000.0.71f1/vulkan.jsonl`), and on macOS arm64 Apple
M2 Pro under Metal (`Reference/unity-6000.0.71f1/metal.jsonl`). Each reference
is published from two byte-identical independent Unity Editor captures.

## Documented Unity 6000.0 references

- [Graphics.RenderMeshPrimitives](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Graphics.RenderMeshPrimitives.html)
- [Graphics.RenderPrimitivesIndirect](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Graphics.RenderPrimitivesIndirect.html)
- [Graphics.RenderPrimitivesIndexedIndirect](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Graphics.RenderPrimitivesIndexedIndirect.html)
- [Graphics.RenderMeshIndirect](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Graphics.RenderMeshIndirect.html)
- [GraphicsBuffer.IndirectDrawArgs](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/GraphicsBuffer.IndirectDrawArgs.html)
- [GraphicsBuffer.IndirectDrawIndexedArgs](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/GraphicsBuffer.IndirectDrawIndexedArgs.html)
- [Texture.wrapModeW](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Texture-wrapModeW.html)

## Coverage

- `args.*`: `IndirectDrawArgs.size` (16), `IndirectDrawIndexedArgs.size` (20),
  `Marshal.SizeOf`, and raw 32-bit word layout for both structs.
- `rmp.*`: `Graphics.RenderMeshPrimitives` basic instancing (`SV_InstanceID`),
  submesh selection (`submeshIndex = 1`), negative and out-of-range `submeshIndex`
  clamping to `subMeshCount - 1`, `instanceCount == 0` rendering 1 instance,
  `RenderParams.worldBounds` center translation in `unity_ObjectToWorld`,
  frustum culling (inside, outside, and `default(Bounds)` at origin vs far camera),
  `MaterialPropertyBlock` submission snapshot, `layer` mask matching / mismatch /
  out-of-range assertion (`[0..31]`) falling back to layer `0`, `camera` filtering,
  empty mesh no-op, null `mesh` (`ArgumentNullException`), and null `material`
  (silent skip).
- `ind.*`: `Graphics.RenderPrimitivesIndirect`, `RenderPrimitivesIndexedIndirect`,
  and `RenderMeshIndirect` with `UnityIndirect.cginc` helpers (`InitIndirectDrawArgs`,
  `GetCommandID`, `GetIndirectVertexID`, `GetIndirectInstanceID`,
  `GetIndirectInstanceID_Base`) and raw `SV_VertexID` / `SV_InstanceID` controls:
  single and multi-command draws, `startCommand > 0`, `startVertex`, `baseVertexIndex`,
  `startIndex`, `startInstance` (including Vulkan's non-zero `SV_InstanceID` base vs
  OpenGL Core's and Metal's zero-based `SV_InstanceID`, and Metal's procedural
  `SV_VertexID` omitting `startVertex` and `baseVertexIndex`), `commandCount == 0`,
  `RenderMeshIndirect` `worldBounds.center` translation, and argument validation
  (null `commandBuffer` /
  `mesh`, null `material`, missing `Target.IndirectArguments`, out-of-bounds offset,
  and negative `commandCount`).
- `wrapw.*`: `Texture3D` and 3D `RenderTexture` `wrapModeW` across all four
  `TextureWrapMode` values (`Repeat`, `Clamp`, `Mirror`, `MirrorOnce`) with point and
  bilinear filtering, independent U/V `Clamp` control, `wrapMode` getter/setter
  interaction with `wrapModeU`/`wrapModeV`/`wrapModeW`, `wrapModeW` set before
  `Apply()` and changed live without re-applying, and inline W-axis sampler overrides
  (`sampler_PointClampU_ClampV_RepeatW`, `sampler_PointClampU_ClampV_MirrorW`,
  `sampler_PointClampU_ClampV_MirrorOnceW`: honoured on Vulkan and Metal,
  texture-owned state on OpenGL Core; on Apple Silicon Metal `MirrorOnce`
  samples as `Mirror` in both texture-owned and inline states, matching
  `tests/projects/samplerstates`).

## Commands

```bash
python3 tests/projects/renderindirectwrapw/run.py native --label gl
python3 tests/projects/renderindirectwrapw/run.py publish gl-1 gl-2
python3 tests/projects/renderindirectwrapw/run.py native --label vk --device vulkan
python3 tests/projects/renderindirectwrapw/run.py publish vk-1 vk-2 --device vulkan
python3 tests/projects/renderindirectwrapw/run.py native --label mtl --device metal
python3 tests/projects/renderindirectwrapw/run.py publish mtl-1 mtl-2 --device metal
python3 tests/projects/renderindirectwrapw/run.py check
python3 tests/projects/renderindirectwrapw/run.py check --device vulkan
python3 tests/projects/renderindirectwrapw/run.py check --device metal
```
