# Editor snap, unsupported and menu helpers probe (`editorsnapmenu`)

Measures `UnityEditor.SavedBool`/`SavedFloat`/`SavedInt`, `UnityEditor.SnapSettings`,
`UnityEditor.EditorSnapSettings`, `UnityEditor.GridSettings`,
`UnityEditor.GridSnapping`, `UnityEditor.Handles.SnapToGrid`, remaining `UnityEditor.Unsupported`
helpers (`useScriptableRenderPipeline`, `SceneTrackerFlushDirty`, `TickHierarchyHasChanged`,
`GetApplicationSettingCompressAssetsOnImport`/`SetApplicationSettingCompressAssetsOnImport`,
`ClearSkinCache`, `CaptureScreenshotImmediate`, `GetFrameTimeCalculatedForEachEditorPlayerLoop`,
`IsEditorPlayerLoopWaiting`, `GetSubmenus*`), and `UnityEditor.Menu` / `UnityEditor.ScriptingMenuItem`
helpers in Unity 6000.0.71f1 Editor Play mode.

## Usage

```bash
python3 tests/projects/editorsnapmenu/run.py record --label r1
python3 tests/projects/editorsnapmenu/run.py record --label r2
python3 tests/projects/editorsnapmenu/run.py publish r1 r2
python3 tests/projects/editorsnapmenu/run.py gate
```

## Reference

`Reference/unity-6000.0.71f1/values.jsonl`: two independent, byte-identical Unity 6000.0.71f1
Editor batch captures.
