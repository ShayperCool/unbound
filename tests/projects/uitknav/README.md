# uitknav

Measures Unity 6000.0.71f1 Linux GPU Editor behaviour for:
- `UnityEditor.AI.NavMeshVisualizationSettings` (all visualization toggles, opacity, heightMeshColor, and Reset helpers)
- `UnityEditor.AI.NavMeshBuilder` (`isRunning`, `navMeshSettingsObject`, `sceneNavMeshData`, `ClearAllNavMeshes`, `Cancel`)
- `UnityEditor.AI.NavMeshEditorHelpers` (`HasPendingAgentDebugInfoRequests`, `GetAgentsDebugInfoRejectedRequestsCount`, `OpenAgentSettings`, `OpenAreaSettings`, `DrawAgentDiagram`)
- `UnityEditor.UIElements.UIElementsEntryPoint` (`GetAntiAliasing`, `SetAntiAliasing`)
- `UnityEditor.UIElements.AssetMonitoringUtilities` (`GetResetPanelRenderingOnAssetChange`, `SetResetPanelRenderingOnAssetChange`)
- `Unity.UI.Builder.VisualElementExtensions.GetFirstAncestorWithClass`
- `UnityEngine.UIElements.UIElementsUtility.GetCurrentIMGUIContainer`
