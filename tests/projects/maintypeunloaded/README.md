# maintypeunloaded

Measures `AssetDatabase.GetMainAssetTypeAtPath` and `AssetDatabase.GetMainAssetTypeFromGUID`
on unloaded assets (together with `AssetDatabase.IsMainAssetAtPathLoaded` and log counts)
in Unity 6000.0.71f1:

- `TextureImporter` combinations of `textureType` (`Default`, `NormalMap`, `GUI`, `Cookie`
  including `cookieLightType` vs `textureShape` precedence, `Lightmap`, `Cursor`, `Sprite`
  `Single`/`Multiple`/`Polygon`, `SingleChannel`, `DirectionalLightmap`, `Shadowmask`) and
  `textureShape` (`Texture2D`, `TextureCube`, `Texture2DArray`, `Texture3D`), NPOT cubemaps,
  EXR cubemaps, and corrupt source images.
- `IHVImageFormatImporter` `.dds` (2D BC1, cubemap BC1, 2D DX10 BC7, corrupt), `.ktx` (2D ETC2),
  and `.astc` (2D ASTC) textures.
- Native-format YAML assets across Unity extensions (`.mat`, `.anim`, `.controller`,
  `.overrideController`, `.mask`, `.mixer`, `.renderTexture` including `CustomRenderTexture`,
  `.physicMaterial`, `.physicsMaterial2D`, `.spriteatlas`, `.spriteatlasv2`, `.lighting`,
  `.flare`, `.cubemap`, `.terrainlayer`, `.shadervariants`, `.giparams`, `.guiskin`,
  `.fontsettings`, `.preset`, `.playable`, `.signal`, `.brush`), `.asset` files
  (`ScriptableObject` subclasses, namespaced/generic-derived scripts, PPtr texture references
  that must remain unloaded, multi-document assets with explicit and unset `mainObjectFileID`,
  missing/empty/component `m_Script` references, non-`MonoBehaviour` assets, malformed/empty
  files), and a binary-serialized `.asset` (`NavMeshData`).

## Running

```bash
python3 tests/projects/maintypeunloaded/run.py record --label a
python3 tests/projects/maintypeunloaded/run.py record --label b
python3 tests/projects/maintypeunloaded/run.py publish a b
python3 tests/projects/maintypeunloaded/run.py gate
```
