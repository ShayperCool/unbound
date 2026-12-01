# EditorTools, ToolManager and L10n helpers probe (`editortoolsmanager`)

Measures `UnityEditor.EditorTools` (`ToolAttribute`, `EditorToolAttribute`, `EditorToolContextAttribute`,
`EditorTool`, `EditorToolContext`, `GameObjectToolContext`, `ToolManager`, obsolete `EditorTools`,
`ToolShortcutContext`, `Tools.current` integration, `EditorSnapSettings.activeToolGridSnapEnabled` with
custom `EditorTool.gridSnapEnabled`, and internal `EditorToolManager`/`EditorToolUtility` (including
`GetIcon`/`GetToolbarIcon`)/`EditorTypeAssociation`/`ToolVariantPrefs`), `ActiveEditorTracker.fallbackTracker`,
plus `UnityEditor.LocalizationAttribute` and remaining `UnityEditor.L10n` internal helpers (`ClearCache`,
`GetGroupName`, `Tr(string, object)`, `Tr(string, Assembly)`) in Unity 6000.0.71f1 Editor batch mode.

## Usage

```bash
python3 tests/projects/editortoolsmanager/run.py record --label r1
python3 tests/projects/editortoolsmanager/run.py record --label r2
python3 tests/projects/editortoolsmanager/run.py publish r1 r2
python3 tests/projects/editortoolsmanager/run.py gate
```

## Reference

`Reference/unity-6000.0.71f1/values.jsonl`: two independent, byte-identical Unity 6000.0.71f1
Editor batch captures.
