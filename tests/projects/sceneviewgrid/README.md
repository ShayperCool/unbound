# SceneViewGrid

Measures `UnityEditor.SceneViewGrid`, `UnityEditor.SceneViewGrid.Grid`,
`UnityEditor.DrawGridParameters`, and `UnityEditor.SceneView` grid wiring in Unity 6000.0
(`SceneView.sceneViewGrids`, `SceneView.showGrid`, `SceneView.showGlobalGrid`,
`SceneView.gridVisibilityChanged`, `SceneView.ResetGridPivot`, `SceneView.OnEnable`/`OnDisable`,
`SceneView` serialization/cloning, and `GridSettings.sizeChanged` pivot snapping).

Run:
- `python3 tests/projects/sceneviewgrid/run.py record --label r1`
- `python3 tests/projects/sceneviewgrid/run.py publish r1 r2`
- `python3 tests/projects/sceneviewgrid/run.py gate`
