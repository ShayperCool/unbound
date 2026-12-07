# Depth-only `RenderTexture` Parity Probe

Measures and verifies Unity 6000.0.71f1 depth-only `RenderTexture` (`RenderTextureFormat.Depth`,
`RenderTextureFormat.Shadowmap`, and `GraphicsFormat.None` color + `GraphicsFormat.None` depth
descriptors) on Linux OpenGL Core (`Reference/unity-6000.0.71f1.jsonl`) and Linux Vulkan
(`Reference/unity-6000.0.71f1/vulkan.jsonl`):

- Descriptor creation and zero-depth upgrade:
  - Standard `Depth` (16/24/32) and `Shadowmap` (24) formats, `depthStencilFormat`, `depth`, and
    `shadowSamplingMode`.
  - Zero-depth `new RenderTexture(4, 4, 0, Depth/Shadowmap)` and
    `new RenderTexture(new RenderTextureDescriptor(4, 4, GraphicsFormat.None, GraphicsFormat.None))`
    log Unity's warning in the constructor and upgrade `depthStencilFormat` to `D16_UNorm` (16 bits),
    producing a usable depth target.
- Binding, clearing, drawing, and sampling (with ordinary color-RT controls):
  - `CommandBuffer.SetRenderTarget` + `ClearRenderTarget` + `DrawProcedural`, `RenderTexture.active`
    + `GL.Clear`, `Graphics.Blit`, `SetRenderTarget(rt.colorBuffer, rt.depthBuffer)`, and
    cross-target `SetRenderTarget(colorRt.colorBuffer, depthRt.depthBuffer)`.
  - `Shadowmap` sampling in both `ShadowSamplingMode.RawDepth` and `ShadowSamplingMode.CompareDepths`.
- Readback:
  - `Texture2D.ReadPixels` with `RenderTexture.active` set to a depth-only RT logs 0 warnings/errors
    on both OpenGL Core and Vulkan, leaving the destination untouched on Vulkan (on OpenGL Core,
    the Editor leaves uninitialized heap bytes in the destination so the probe records only the
    zero-log contract on OpenGL Core and both zero logs and the untouched sentinel on Vulkan).
  - `AsyncGPUReadback.Request` on a depth-only RT completes with `done == true`, `hasError == true`,
    and `Error:AsyncGPUReadback - None (0) graphics format is not supported as source for async read back`.
- `Graphics.CopyTexture` and `CommandBuffer.CopyTexture`:
  - Whole-texture, element/mip, and full-subresource region copies between matching depth-only RTs
    (`Depth` 24, `Depth` 16, `Shadowmap` 24) succeed with 0 logs and copy depth values.
  - Partial sub-region copies involving a depth-only RT fail with
    `Error:Graphics.CopyTexture called with depth resource with region not fitting whole subresource (...)`
    and leave the destination untouched.
  - Whole-level copies between mismatched depth formats (`D24 -> D16`) check byte size using
    `depthStencilFormat` (`Graphics.CopyTexture called with mismatching data size ...`).
  - Whole-texture copies between mismatched depth/color format groups (`D24 <-> Shadowmap`,
    `D24 -> D16`, `D16 -> ARGB32`) log OpenGL's format-group error on OpenGL Core and silently skip
    on Vulkan, leaving the destination untouched.
  - Mipmapped depth-only RTs (`useMipMap = true`) report their declared `mipmapCount` while
    allocating 1 GPU mip level (`CopyTexture(..., mip 1)` logs `have 1 mips`).

## Running

```bash
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/depthrt/run.py native --label gl-ref --device opengl
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/depthrt/run.py publish gl-ref-1 gl-ref-2 --device opengl
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/depthrt/run.py native --label vk-ref --device vulkan
UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1 python3 tests/projects/depthrt/run.py publish vk-ref-1 vk-ref-2 --device vulkan

python3 tests/projects/depthrt/run.py check
python3 tests/projects/depthrt/run.py check --device vulkan
```
