# importerreimport

Parity probe for Unity 6000.0.71f1 covering:

1. `TextureImporter.SaveAndReimport`, `WriteImportSettingsIfDirty` + `AssetDatabase.ImportAsset`,
   and `.meta` disk edits + `AssetDatabase.Refresh` on loaded `Texture2D` assets (preserving
   object identity, updating held references and `Material.mainTexture` in place, switching
   between `Default` and `Sprite` texture types).
2. `ModelImporter.SaveAndReimport`, `AssetDatabase.ImportAsset`, and `.meta` disk edits +
   `AssetDatabase.Refresh` on loaded `.obj` model `GameObject` and `Mesh` assets (`globalScale`,
   `isReadable`, `importNormals`, object identity / instance IDs).
3. `AssetDatabase.ImportAsset` on unchanged and modified assets (`Default` and `ForceUpdate`).
4. `ShaderUtil` compiler message APIs (`GetShaderMessageCount`, `GetShaderMessages`,
   `GetShaderMessages(Shader, ShaderCompilerPlatform)`, `ShaderHasError`, `ShaderHasWarnings`,
   `ClearShaderMessages`, `ClearShaderErrors`, `GetComputeShaderMessageCount`,
   `GetComputeShaderMessages`, `GetRayTracingShaderMessageCount`, `GetRayTracingShaderMessages`)
   on valid, syntax-broken, compile-error, warning, cleared, reimported, and null/destroyed
   `Shader`, `ComputeShader`, and `RayTracingShader` objects.

Run:

```bash
python3 tests/projects/importerreimport/run.py record --label r1
python3 tests/projects/importerreimport/run.py record --label r2
python3 tests/projects/importerreimport/run.py publish r1 r2
python3 tests/projects/importerreimport/run.py gate
```
