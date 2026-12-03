# assetdbtexturerest

Unity 6000.0.71f1 probe for remaining AssetDatabase, TextureImporter, EditorUtility, and
AssetImporterEditor members:

- `TextureImporter.spritesheet` (read/copy isolation, SerializedObject round-trip, write +
  `SaveAndReimport` + loaded `Sprite` sub-assets, empty/null assignment)
- `TextureImporter.textureFormat` (obsolete getter/setter, interaction with `textureCompression`,
  `crunchedCompression`, default platform settings, and reload after `SaveAndReimport`)
- `AssetDatabase.GetAssetDependencyHash(string)` and `GetAssetDependencyHash(GUID)` (invalid
  inputs, validity, determinism, path/GUID equality, source/meta/dependency invalidation)
- `AssetDatabase.GetAllLabels()` (label aggregation and scores across `SetLabels`/`ClearLabels`)
- `EditorUtility.SaveBuildPanel` and `EditorUtility.OpenWithDefaultApp` (batch-mode behavior)
- `AssetImporterEditor.DrawPreview` (delegation to target asset editor vs `useAssetDrawPreview`)

## Running

```bash
python3 tests/projects/assetdbtexturerest/run.py record --label r1a
python3 tests/projects/assetdbtexturerest/run.py record --label r1b
python3 tests/projects/assetdbtexturerest/run.py publish r1a r1b
python3 tests/projects/assetdbtexturerest/run.py gate
```
