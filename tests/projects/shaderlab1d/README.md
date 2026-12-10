# Case-insensitive ShaderLab keywords and `sampler1D` / `tex1D` sampling

`Assets/Scripts/ShaderLab1DProbe.cs` checks two ShaderLab / shader compiler behaviours on the
third frame and writes keyed values into `values.jsonl` (`$SHADERLAB_1D_OUT`, `tests/value_probe.py`):

* **`lower.*` / `upper.*`** (`Assets/Shaders/LowerCase.shader`, `Assets/Shaders/MixedCaseFallback.shader`):
  ShaderLab files whose top-level and block keywords (`shader`, `properties`, `category`, `tags`,
  `subshader`, `pass`, `name`, `fallback`, `customeditor`, uppercase `SHADER`/`SUBSHADER`/`PASS`)
  and property type names (`color`, `float`, `range`, `integer`, `vector`, `2d`) are written in
  non-canonical ASCII case, preceded by line or block comments. Records `Shader.Find`, name,
  `renderQueue`, property names/types, `Material.GetPassName(0)`, and rendered pixels via
  `Graphics.Blit` (default property values and material overrides).
* **`s1d.*`** (`Assets/Shaders/Sampler1DProbe.shader`): `sampler1D` properties sampled with
  `tex1D`, `tex1Dlod`, `tex1Dbias`, `tex1Dgrad`, 4-argument `tex1D(s, u, dx, dy)`, `tex1Dproj`
  (`float4`), and vertex-stage `tex1Dlod`. Includes:
  - Unbound default textures (`"white"` and `"black"`).
  - A 4x4 linear `Texture2D` with four distinct coloured rows (red, green, blue, yellow) under both
    `FilterMode.Point` and `FilterMode.Bilinear`: Unity samples `v = 0.5` (point reads row `y = 2`;
    bilinear blends rows `y = 1` and `y = 2` equally).
  - A 4x1 linear `Texture2D` ramp under both `FilterMode.Point` and `FilterMode.Bilinear`.

Values compare exactly (`tolerance = 0`).

Measured in the Unity 6000.0.71f1 Editor on Linux (two byte-identical captures each on OpenGL Core
and Vulkan). Explicit HLSL `Texture1D<float4>` declarations are not measured here (Unity has no
1D texture asset type; Unbound rejects `ImageDimension::D1` explicitly).

    python3 tests/projects/shaderlab1d/run.py record --label A --device opengl
    python3 tests/projects/shaderlab1d/run.py record --label B --device opengl
    python3 tests/projects/shaderlab1d/run.py publish A B --device opengl
    python3 tests/projects/shaderlab1d/run.py record --label VA --device vulkan
    python3 tests/projects/shaderlab1d/run.py record --label VB --device vulkan
    python3 tests/projects/shaderlab1d/run.py publish VA VB --device vulkan
    python3 tests/projects/shaderlab1d/run.py gate
