# Meta YAML resilience

Unity 6000.0.71f1 reference probe for `.meta` files containing version-control merge conflict
markers (`<<<<<<<`, `=======`, `>>>>>>>`, 7- and 8-character markers with optional path suffixes)
and malformed non-conflict YAML.

## Cases and controls

- `valid_tex`: valid `TextureImporter` `.meta` with non-default `isReadable: 1`, `filterMode: 0`,
  `userData: valid-tex` (control proving valid settings apply).
- `conflict_guid_tex`: merge conflict around `guid:` on a 16×4 PNG (recovers first GUID, leaves
  `.meta` untouched, falls back to guid-only `TextureImporter` defaults).
- `conflict_folder`: 8-character merge conflict with `:path` suffixes around `guid:` on a folder
  (recovers first GUID, `IsValidFolder` is true, `AssetImporter` returns with empty `userData`).
- `conflict_text`: merge conflict around `guid:` on a `.txt` asset (recovers first GUID,
  `TextScriptImporter` defaults, loads `TextAsset`).
- `valid_model`: valid `ModelImporter` `.meta` with non-default `globalScale: 2`, `userData`
  (control proving valid model settings apply).
- `conflict_model`: merge conflict around `guid:` on a `.obj` model (recovers first GUID,
  `ModelImporter` defaults `scale=1`, `readable=True`, loads 3-vertex mesh without throwing).
- `conflict_body_tex`: valid top-level `guid:` and `TextureImporter:` with merge conflict inside
  the importer body (recovers GUID, keeps `Texture2D` default `TextureImporter` settings).
- `malformed_yaml_text`: valid `guid:` followed by unclosed flow YAML syntax `: [unclosed`
  (control proving non-conflict YAML syntax errors ignore the asset).

## Running

```bash
python3 tests/projects/metayamlresilience/run.py record --label r1
python3 tests/projects/metayamlresilience/run.py record --label r2
python3 tests/projects/metayamlresilience/run.py publish r1 r2
python3 tests/projects/metayamlresilience/run.py gate
```
