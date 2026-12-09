# Scaled Light Matrix Parity Probe

Measures how Unity 6000.0.71f1 builds scale-free rigid light transform matrices across
`VisibleLight.localToWorldMatrix`, `BatchCullingContext.localToWorldMatrix` (for
`BatchCullingViewType.Light`), and URP Forward + Deferred (`StencilDeferred` on Vulkan)
spot light shading when a `Light` or its parent transform has uniform, non-uniform,
sheared, negative, or zero scale.

- **Contract:** [VisibleLight.localToWorldMatrix](https://docs.unity.com/en-us/engine/6000.0/script-reference/unityengine/rendering/visiblelight/localtoworldmatrix)
- **Reference:** `Reference/unity-6000.0.71f1/` (OpenGL Core) and `Reference/unity-6000.0.71f1/vulkan/` (Vulkan), each published from two agreeing Unity 6000.0.71f1 Editor runs.
- **Matrix encoding:** 16 column-major elements rounded to `1e-4` (`Mathf.RoundToInt(v * 10000f)`).
- **Render samples:** RGB bytes (`0..255`) at the spot cone center, mid-cone, and outside the cone on a white URP Lit floor for an unscaled control and four scaled hierarchies sharing the same world position and rotation.

## Running

```bash
python3 tests/projects/scaledlightmatrix/run.py record --label run1 --device opengl
python3 tests/projects/scaledlightmatrix/run.py record --label run2 --device opengl
python3 tests/projects/scaledlightmatrix/run.py publish run1 run2 --device opengl

python3 tests/projects/scaledlightmatrix/run.py record --label vk1 --device vulkan
python3 tests/projects/scaledlightmatrix/run.py record --label vk2 --device vulkan
python3 tests/projects/scaledlightmatrix/run.py publish vk1 vk2 --device vulkan

python3 tests/projects/scaledlightmatrix/run.py gate
```
