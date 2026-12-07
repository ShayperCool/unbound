# Alpha8 GPU storage parity probe

Verifies that `TextureFormat.Alpha8` textures use single-channel 1-byte/texel GPU storage
(`R8Unorm` with hardware `(0, 0, 0, R)` view swizzle) while matching Unity `6000.0.71f1`
semantics across OpenGL Core, Vulkan, and macOS arm64 Metal:

- Format metadata and `SystemInfo.IsFormatSupported` for unnamed `GraphicsFormat` 54 (`Alpha8`).
- CPU pixel and raw data APIs (`LoadRawTextureData`, `GetRawTextureData`, `SetPixelData`,
  `GetPixelData`, `SetPixels32`, `GetPixels32`, `GetPixels`, `GetPixel`, `GetPixelBilinear`).
- 2D GPU sampling: point, bilinear, explicit `SampleLevel` across mip levels, `Load`,
  `GatherRed`/`GatherGreen`/`GatherBlue`/`GatherAlpha`, `linear: true/false`, auto-generated mips
  with `makeNoLongerReadable: true`, `QualitySettings.globalTextureMipmapLimit`, `UI/Default`
  blit, and `Reinitialize` between `RGBA32` and `Alpha8`.
- Multi-dimensional `Alpha8` GPU sampling: `Texture2DArray`, `Texture3D`, `Cubemap`, and
  `CubemapArray`.
- `Graphics.CopyTexture`, `CommandBuffer.CopyTexture`, `Graphics.Blit`, and
  `Graphics.ConvertTexture` across `Alpha8` <-> `Alpha8`, `Alpha8` <-> `R8`,
  `Alpha8` <-> `RenderTexture(R8)`, `Alpha8` <-> `RGBA32`, and `Texture2DArray` slices.
- `AsyncGPUReadback` (implicit, `Alpha8`, `R8`, `RGBA32`, mip 1, and sub-regions) on OpenGL Core,
  Vulkan, and macOS arm64 Metal.
- `Profiler.GetRuntimeMemorySizeLong` confirming `Alpha8` matches `R8` and uses 1 byte/texel vs
  4 bytes/texel for `RGBA32`.

## Usage

```bash
python3 tests/projects/alpha8storage/run.py check
python3 tests/projects/alpha8storage/run.py check --device vulkan
python3 tests/projects/alpha8storage/run.py check --device metal
```

To re-record the canonical Unity `6000.0.71f1` Editor references (two independent GPU captures):

```bash
python3 tests/projects/alpha8storage/run.py native --label gl --device opengl
python3 tests/projects/alpha8storage/run.py publish gl-1 gl-2 --device opengl
python3 tests/projects/alpha8storage/run.py native --label vk --device vulkan
python3 tests/projects/alpha8storage/run.py publish vk-1 vk-2 --device vulkan
python3 tests/projects/alpha8storage/run.py native --label metal --device metal
python3 tests/projects/alpha8storage/run.py publish metal-1 metal-2 --device metal
```
