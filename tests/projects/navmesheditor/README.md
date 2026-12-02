# navmesheditor

Measures Unity 6000.0.71f1 Linux GPU Editor behaviour for the remaining `UnityEditor.AI` static helpers:
- `UnityEditor.AI.NavMeshEditorHelpers`: `OpenAgentSettings`, `OpenAreaSettings`, `DrawAgentDiagram`, `DrawBuildDebug`, `isPackageInstalled`, `DisplayInstallPackageButtonIfNeeded`, and `SetupLegacyNavigationWindow`.
- `UnityEditor.AI.NavMeshBuilder`: `BuildNavMesh`, `BuildNavMeshAsync`, `BuildNavMeshForMultipleScenes` (null/empty/duplicate/null-duplicate/missing paths, dirty-scene cancellation, single- and two-scene bakes), and `sceneNavMeshData` setter vs live `NavMesh.SamplePosition`.

## Reference

`Reference/unity-6000.0.71f1/values.jsonl` was published from two independent agreeing Unity 6000.0.71f1 Linux GPU Editor captures.

## Running

```bash
python3 tests/projects/navmesheditor/run.py gate
```
