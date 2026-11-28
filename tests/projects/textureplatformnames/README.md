# Texture platform names and alpha selection

The Unity 6000.0.71f1 Edit Mode probe reads the importer's default platform name
and the mutable name used by the inspector. It changes that field in a private
project and observes how `GetDefaultPlatformTextureSettings()` resolves aliases
and fallback names. The private copy of the texture from `textureplatforms` gives Standalone a distinct size and override flag.

The probe also checks both values of `grayscaleToAlpha` against the underlying
`alphaSource`, starting from both None and FromGrayScale. It records invalid
receivers and verifies when the importer's settings reach the complete `.meta`. The save
is compared as both text and raw bytes.
The fixture contains entries for Standalone, Android, and iOS.

The managed wrappers agree in the published Unity 6000.0.71f1 and 6000.3.0f1
sources. The gate compares all values and captured logs exactly. Each recording
uses a private project. Publishing requires two independent, agreeing captures.

- [Texture Import Settings](https://docs.unity3d.com/6000.0/Documentation/Manual/texture-type-default.html)
- [TextureImporter.alphaSource](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/TextureImporter-alphaSource.html)
- [TextureImporter.GetDefaultPlatformTextureSettings](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/TextureImporter.GetDefaultPlatformTextureSettings.html)

```sh
export UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1
python3 tests/projects/textureplatformnames/run.py record --label a
python3 tests/projects/textureplatformnames/run.py record --label b
python3 tests/projects/textureplatformnames/run.py publish a b
python3 tests/projects/textureplatformnames/run.py gate
```
