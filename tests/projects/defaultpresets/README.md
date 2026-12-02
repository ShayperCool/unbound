# defaultpresets

Measures automatic application of `ProjectSettings/PresetManager.asset` default presets in Unity 6000.0.71f1 across:

- `ObjectFactory` (`CreateGameObject`, `AddComponent` including `[RequireComponent]` and already-active `Awake` order, `CreateInstance<ScriptableObject>`, `CreatePrimitive`) in Edit mode and Play mode, contrasted with runtime creation APIs (`new GameObject`, `AddComponent`, `ScriptableObject.CreateInstance`) which do not apply defaults.
- `Preset.GetDefaultPresetsForObject` filter matching across `Component`, `AssetImporter` (`TextureImporter`, `ScriptedImporter`), and `ScriptableObject` (empty, `glob:"..."` with `*`, `?`, `**`, `**/`, filename vs full path, case sensitivity, `{a|b}` non-expansion control, plain name words, multi-word AND, and compound `glob:` + name filters).
- New asset imports via `PresetManagerPostProcessor` (`GetPostprocessOrder() == -1000`, `AssetImporter.importSettingsMissing`): startup new files without `.meta`, session `AssetDatabase.ImportAsset`, session `AssetDatabase.Refresh`, ordering relative to user postprocessors (`-1001` before, `0` after), exclusions, disabled entries, existing assets untouched, and forced reimports (`importSettingsMissing == false`).
- Legacy v1 `ProjectSettings/PresetManager.asset` (`--profile legacy-v1`, `m_DefaultList` with `type` + `defaultPresets`, omitted and explicit `m_Filter`/`m_Disabled`): verifies Unity 6000.0.71f1 leaves the v1 asset unmodified on disk on project load while exposing its types/entries through `Preset.GetAllDefaultTypes`/`GetDefaultPresetsForType` and applying them across Edit/Play `ObjectFactory` and new asset imports (`Reference/unity-6000.0.71f1/legacy-v1.jsonl`).

Run the gate (runs both `default` and `legacy-v1` profiles):

```sh
python3 tests/projects/defaultpresets/run.py gate
```
