# CommandBuffer.SetInstanceMultiplier probe

Measures `CommandBuffer.SetInstanceMultiplier` across non-instanced, instanced, procedural, indirect, blit, camera, immediate, and cross-frame draw paths on Unity 6000.0.71f1 (Linux OpenGL Core in `Reference/unity-6000.0.71f1.jsonl`, Linux Vulkan in `Reference/unity-6000.0.71f1/vulkan.jsonl`, and macOS arm64 Metal in `Reference/unity-6000.0.71f1/metal.jsonl`).

## Contracts and measured observations (Unity 6000.0.71f1)

Official documentation:
- [CommandBuffer.SetInstanceMultiplier](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Rendering.CommandBuffer.SetInstanceMultiplier.html): sets a persistent multiplier for every direct draw call's GPU instance count; `0` resets to `1`; indirect draw calls are excluded.

Measured on Unity 6000.0.71f1 Linux OpenGL Core, Linux Vulkan, and macOS arm64 Metal (two byte-identical independent Editor captures per device):
- Multipliers `0` (treated as `1`), `1`, `2`, and `3` multiply GPU instance counts and `SV_InstanceID` (`0..count*m - 1`) across:
  - `CommandBuffer.DrawMesh` (non-instanced and `multi_compile_instancing` shaders with `enableInstancing` false/true, single-pass and multi-pass `shaderPass = -1`)
  - `CommandBuffer.DrawMultipleMeshes` (`shaderPass = 0`)
  - `CommandBuffer.DrawRenderer` (single-pass and multi-pass)
  - `CommandBuffer.DrawMeshInstanced` (`count = 0, 1, 2`, single-pass and multi-pass, verifying both raw `SV_InstanceID` and logical `unity_InstanceID`)
  - `CommandBuffer.DrawMeshInstancedProcedural` (`count = 1, 2`, single-pass and multi-pass)
  - `CommandBuffer.DrawProcedural` (non-indexed, 16-bit indexed, and 32-bit indexed; single-pass and multi-pass)
  - `CommandBuffer.Blit` and `Graphics.Blit`
  - Camera-queued `Graphics.DrawMesh`, `Graphics.RenderMesh`, `Graphics.DrawMeshInstanced`, `Graphics.RenderMeshInstanced` (including `startInstance = 1`), `Graphics.DrawMeshInstancedProcedural`, `Graphics.RenderMeshPrimitives`, `Graphics.DrawProcedural` (non-indexed and indexed), `Graphics.RenderPrimitives`, `Graphics.RenderPrimitivesIndexed`, and scene `MeshRenderer` draws (both before/during `Camera.Render()` and via `Camera.AddCommandBuffer(CameraEvent.BeforeForwardOpaque, ...)`)
  - Immediate `Graphics.DrawMeshNow` and `Graphics.DrawProceduralNow` (non-indexed and indexed)
- Persistence: persists across commands and render-target switches within one `CommandBuffer`, across separate `CommandBuffer`s, across `Camera.Render()`, and across frame boundaries (`yield return null`), and resets cleanly via `SetInstanceMultiplier(1)` or `SetInstanceMultiplier(0)`.
- Indirect draws excluded (`multiplier == 3` keeps indirect `instanceCount == 2`, including non-zero `startInstance = 1` where raw `SV_InstanceID` starts at `0` on OpenGL Core and Metal and at `startInstance` on Vulkan):
  - `CommandBuffer.DrawMeshInstancedIndirect` (`ComputeBuffer` and `GraphicsBuffer`)
  - `CommandBuffer.DrawProceduralIndirect` (non-indexed and 16-/32-bit indexed, `ComputeBuffer` and `GraphicsBuffer`)
  - `Graphics.DrawMeshInstancedIndirect`, `Graphics.RenderMeshIndirect`, `Graphics.DrawProceduralIndirect` (non-indexed and indexed), `Graphics.RenderPrimitivesIndirect`, `Graphics.RenderPrimitivesIndexedIndirect`, and `Graphics.DrawProceduralIndirectNow` (non-indexed and indexed)
- Zero / non-positive instance counts under `SetInstanceMultiplier`:
  - `CommandBuffer.DrawMeshInstancedProcedural` and `Graphics.DrawMeshInstancedProcedural` throw `ArgumentOutOfRangeException("count")` for `count <= 0` (`Compat.DrawMeshInstancedProceduralRejectsNonPositiveCount`) on all three devices.
  - `Graphics.RenderMeshPrimitives` draws `1 * multiplier` instances when `instanceCount == 0` on all three devices (`Compat.RenderingMeasured`).
  - `CommandBuffer.DrawProcedural`, `Graphics.DrawProcedural`, `Graphics.DrawProceduralNow`, `Graphics.RenderPrimitives`, and `Graphics.RenderPrimitivesIndexed` with `instanceCount == 0` follow the device's `ZeroProceduralInstanceMode`:
    - Metal: draws `1 * multiplier` instances (`DrawOneMultiplied`).
    - OpenGL Core: draws `1` instance unmultiplied regardless of `SetInstanceMultiplier` (`DrawOneUnmultiplied`).
    - Vulkan (and unmeasured release families): draws `0` instances (`Skip`).
  - Negative `instanceCount` on `Graphics.DrawProcedural`, `Graphics.RenderPrimitives`, `Graphics.RenderPrimitivesIndexed`, and `Graphics.RenderMeshPrimitives` draws nothing on OpenGL Core and Metal; on Vulkan, those calls are omitted from the probe because the Unity Vulkan Editor submits an unsigned-wrapped draw count causing a GPU timeout (Unbound skips negative counts safely). Negative `instanceCount` on `CommandBuffer.DrawProcedural` / `Graphics.DrawProceduralNow` is omitted on all devices for the same reason.
  - `CommandBuffer.DrawMultipleMeshes(..., shaderPass: -1)` is omitted because the Unity 6000.0.71f1 Editor asserts/crashes natively on that call.

## Usage

```sh
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/instancemultiplier/run.py native --device opengl --label gl-ref
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/instancemultiplier/run.py publish --device opengl gl-ref-1 gl-ref-2
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/instancemultiplier/run.py native --device vulkan --label vk-ref
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/instancemultiplier/run.py publish --device vulkan vk-ref-1 vk-ref-2
python3 tests/projects/instancemultiplier/run.py check
python3 tests/projects/instancemultiplier/run.py check --device vulkan
```
