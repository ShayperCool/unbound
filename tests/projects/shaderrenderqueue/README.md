# shaderrenderqueue

Measures `Shader.renderQueue` and `Shader.isSupported` on Unity 6000.0.71f1 across:
- Supported shaders with explicit `Queue` tags and without `Queue` tags.
- Shaders whose own SubShaders are all device-excluded (`#pragma only_renderers d3d11`) with
  `Fallback Off` (falling back to `Hidden/InternalErrorShader`, `renderQueue == 2000`,
  `isSupported == false`), with a supported `Fallback` shader, and with a later device-supported
  SubShader tagged for another render pipeline.
- Empty shaders (`{}` / `Fallback Off` / `Fallback "..."`), `Hidden/InternalErrorShader` (including
  `ShaderUtil.GetShaderInfo` and `ShaderUtil.GetAllShaderInfo`), and `ShaderUtil.CreateShaderAsset`
  inputs including broken/unbalanced ShaderLab syntax.

## Recording

```bash
python3 tests/projects/shaderrenderqueue/run.py record --label run1
python3 tests/projects/shaderrenderqueue/run.py record --label run2
python3 tests/projects/shaderrenderqueue/run.py publish run1 run2
```

## Checking

```bash
python3 tests/projects/shaderrenderqueue/run.py gate
```
