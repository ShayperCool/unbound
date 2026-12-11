# TextureImporter modern `.meta` files without a DefaultTexturePlatform entry

What Unity 6000.0.71f1 imports (format, size, sRGB flag, mip count, and GPU-sampled pixel colour)
for `TextureImporter` `.meta` files with `serializedVersion >= 4` whose `platformSettings` list is
empty or omits `DefaultTexturePlatform`, when top-level legacy fields (`textureFormat: 1`,
`maxTextureSize: 8`, `compressionQuality: 90`) are present.

`Assets/Textures` holds 16x16 opaque green `(0, 255, 0)` PNGs with these `.meta` settings:

| texture | `.meta` settings |
| --- | --- |
| `EmptyV13` | `serializedVersion: 13`, `platformSettings: []`, `textureFormat: 1`, `maxTextureSize: 8`, `compressionQuality: 90`, all `*Set: 0` |
| `EmptyV7` | `serializedVersion: 7`, `platformSettings: []`, `textureFormat: 1`, `maxTextureSize: 8`, `compressionQuality: 90`, all `*Set: 0` |
| `NoDefaultEntry` | `serializedVersion: 13`, `platformSettings` has only `Standalone` with `overridden: 0`, `maxTextureSize: 8`, `textureFormat: 1`; top-level `textureFormat: 1`, `*Set: 0` |
| `ControlOverriddenAlpha8` | `serializedVersion: 13`, `platformSettings` has `Standalone` with `overridden: 1`, `maxTextureSize: 8`, `textureFormat: 1` (`Alpha8`) |
| `ControlLegacySetFlags` | `serializedVersion: 13`, `platformSettings: []`, `textureFormat: 1`, `maxTextureSize: 8`, `compressionQuality: 85`, `maxTextureSizeSet: 1`, `compressionQualitySet: 1`, `textureFormatSet: 1` |

`Assets/Scripts/TextureEmptyPlatformProbe.cs` loads each texture in Play mode, records its
`width`/`height`/`format`/`isDataSRGB`/`mipmapCount`, blits it to an sRGB `RenderTexture`, and
reads back the GPU-sampled RGBA byte values into `values.jsonl` (`$TEXTUREEMPTYPLATFORM_OUT`,
exact comparison, tolerance `0`).

What it shows:

- `EmptyV13`, `EmptyV7`, and `NoDefaultEntry` ignore the legacy top-level `textureFormat: 1` and
  `maxTextureSize: 8` when the `*Set` flags are `0`, importing at `16x16` as `DXT1` and sampling
  green `(0, 255, 0, 255)` on the GPU.
- `ControlOverriddenAlpha8` honours an overridden `Standalone` entry requesting `Alpha8` (`8x8`,
  sampling `(0, 0, 0, 255)` on the GPU).
- `ControlLegacySetFlags` honours nonzero `*Set` flags (`8x8`, `RGB24` uncompressed rather than
  `Alpha8`, sampling `(0, 255, 0, 255)` on the GPU).

Record and gate:

    python3 tests/projects/textureemptyplatform/run.py record --label A
    python3 tests/projects/textureemptyplatform/run.py record --label B
    python3 tests/projects/textureemptyplatform/run.py publish A B
    python3 tests/projects/textureemptyplatform/run.py gate
