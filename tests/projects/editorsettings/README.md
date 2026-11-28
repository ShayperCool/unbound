# EditorSettings probe

Records Unity 6000.0.71f1 `EditorSettings` and internal `FileOpenInfo` / `IFileOpenInfo`
behavior in Play mode (batch mode Editor, macOS; the values do not depend on the OS):

- `es.singleton`, `es.project`, `es.set`: `EditorSettings.GetEditorSettings()`, all serialized
  `ProjectSettings/EditorSettings.asset` properties (non-default initial values), `PPtr<SceneAsset>`
  (`prefabRegularEnvironment` / `prefabUIEnvironment`), `projectGenerationUserExtensions` /
  `projectGenerationBuiltinExtensions`, `unityRemote*` (`EditorUserSettings`), and Unity's no-op
  obsolete/fixed setters (`webSecurityEmulation*`, `*CookiesInLightmapper`, `cachingShaderPreprocessor`).
- `es.etc.*`: `SetEtcTextureCompressorLegacyBehavior`, `SetEtcTextureCompressorDefaultBehavior`,
  and the serialized offsets (`+1`, `+1`, `+3`) between `EditorSettings.etcTexture*Compressor` and
  `m_EtcTexture*Compressor`.
- `es.spPad.edge`, `es.csBatch.edge`, `es.userExt.null`, `es.userExtRaw.null`, `es.csStr.null`,
  `es.playNoSave`: unclamped ints, null handling, and Play mode `SaveAssets` non-persistence.
- `fileopen.*`: `FileOpenInfo` default (`""`, `1`), assignment, and null/negative values.

## Usage

```bash
python3 tests/projects/editorsettings/run.py record --label run-a
python3 tests/projects/editorsettings/run.py record --label run-b
python3 tests/projects/editorsettings/run.py publish run-a run-b
python3 tests/projects/editorsettings/run.py gate
```

## Reference

`Reference/unity-6000.0.71f1/values.jsonl`: two independent, byte-identical macOS batch captures.
