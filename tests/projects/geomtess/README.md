# geomtess

Parity probe for desktop GPU shader stages and conservative rasterization against Unity 6000.0.71f1
on OpenGL Core and Vulkan.

## Coverage

- `SystemInfo.supportsGeometryShaders`, `SystemInfo.supportsTessellationShaders`,
  `SystemInfo.supportsConservativeRaster`
- Conservative rasterization: `Conservative Off` vs `Conservative On` vs `Conservative [_Cons]`
  material property, plus SRP `RenderStateBlock` `RasterState.conservative` overrides (both on and off)
  on a sub-pixel triangle where conservative rasterization lights pixels that normal rasterization misses
- Geometry shaders (`#pragma geometry`):
  - point-to-quad expansion (`MeshTopology.Points`)
  - line-to-ribbon expansion (`MeshTopology.Lines`)
  - `CommandBuffer.DrawProcedural` vertex-buffer-less geometry shader
  - `SV_PrimitiveID` coloring and primitive discard
  - `MeshRenderer` + `CommandBuffer.DrawMesh` + `Material.SetPass` / `Graphics.DrawMeshNow`
  - preprocessor defines (`SHADER_TARGET`, `SHADER_STAGE_GEOMETRY`, `SHADER_AVAILABLE_GEOMETRY`)
  - invalid geometry shader compile error handling (`ShaderUtil.ShaderHasError` + magenta error fallback)
- Tessellation shaders (`#pragma hull` + `#pragma domain`):
  - triangle domain (`[domain("tri")]`) with vertex displacement and `SV_DomainLocation` interpolation
  - CW vs CCW `outputtopology` with `Cull Back` / `Cull Front` winding controls
  - `integer`, `fractional_even`, and `fractional_odd` partitioning controls
  - quad domain (`[domain("quad")]`) with `MeshTopology.Quads` 4-control-point patches
  - combined 5-stage tessellation + geometry pipeline (`VS -> HS -> DS -> GS -> FS`)
  - preprocessor defines (`SHADER_TARGET`, `SHADER_STAGE_HULL`, `SHADER_STAGE_DOMAIN`, `SHADER_AVAILABLE_TESSELLATION`)
- SubShader selection when SubShader 0 uses geometry or tessellation stages and SubShader 1 is a vertex/fragment fallback

## Usage

```bash
python3 tests/projects/geomtess/run.py check
python3 tests/projects/geomtess/run.py check --device vulkan
```
