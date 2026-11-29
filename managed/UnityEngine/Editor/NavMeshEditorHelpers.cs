using System.Collections.Generic;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.AI;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace UnityEditor.AI
{
    /// <summary>The Editor's NavMesh helpers packages use to collect sources (NavMeshSurface does
    /// when it bakes in an Editor stage): the sources of the stage scene's objects.</summary>
    public static partial class NavMeshEditorHelpers
    {
        internal static bool HasPendingAgentDebugInfoRequests() => false;

        internal static void GetAgentsDebugInfoRejectedRequestsCount(out int rejected, out int allowed)
        {
            rejected = 0;
            allowed = 10;
        }

        public static void CollectSourcesInStage(Bounds includedWorldBounds, int includedLayerMask, NavMeshCollectGeometry geometry, int defaultArea,
            bool generateLinksByDefault, List<NavMeshBuildMarkup> markups, bool includeOnlyMarkedObjects, Scene stageProxy, List<NavMeshBuildSource> results) =>
            UnityEngine.AI.NavMeshBuilder.CollectSourcesInScene(includedWorldBounds, null, includedLayerMask, geometry, defaultArea, generateLinksByDefault,
                markups, includeOnlyMarkedObjects, stageProxy, results);

        public static void CollectSourcesInStage(Bounds includedWorldBounds, int includedLayerMask, NavMeshCollectGeometry geometry, int defaultArea,
            List<NavMeshBuildMarkup> markups, Scene stageProxy, List<NavMeshBuildSource> results) =>
            CollectSourcesInStage(includedWorldBounds, includedLayerMask, geometry, defaultArea, false, markups, false, stageProxy, results);

        public static void CollectSourcesInStage(Transform root, int includedLayerMask, NavMeshCollectGeometry geometry, int defaultArea,
            bool generateLinksByDefault, List<NavMeshBuildMarkup> markups, bool includeOnlyMarkedObjects, Scene stageProxy, List<NavMeshBuildSource> results) =>
            UnityEngine.AI.NavMeshBuilder.CollectSourcesInScene(null, root, includedLayerMask, geometry, defaultArea, generateLinksByDefault,
                markups, includeOnlyMarkedObjects, stageProxy, results);

        public static void CollectSourcesInStage(Transform root, int includedLayerMask, NavMeshCollectGeometry geometry, int defaultArea,
            List<NavMeshBuildMarkup> markups, Scene stageProxy, List<NavMeshBuildSource> results) =>
            CollectSourcesInStage(root, includedLayerMask, geometry, defaultArea, false, markups, false, stageProxy, results);
    }

    /// <summary>The Editor's former NavMesh builder: its stage collection is what
    /// NavMeshEditorHelpers collects (Unity 6000.0 marks these as upgradable to it).</summary>
    [System.Obsolete("UnityEditor NavMeshBuilder has been deprecated. Use UnityEngine.AI.NavMeshBuilder instead.")]
    public sealed partial class NavMeshBuilder
    {
        const string k_UseHelpers = "Use NavMeshEditorHelpers.CollectSourcesInStage() instead. (UnityUpgradable) -> NavMeshEditorHelpers.CollectSourcesInStage(*)";

        [System.Obsolete(k_UseHelpers)]
        public static void CollectSourcesInStage(Bounds includedWorldBounds, int includedLayerMask, NavMeshCollectGeometry geometry, int defaultArea,
            bool generateLinksByDefault, List<NavMeshBuildMarkup> markups, bool includeOnlyMarkedObjects, Scene stageProxy, List<NavMeshBuildSource> results) =>
            NavMeshEditorHelpers.CollectSourcesInStage(includedWorldBounds, includedLayerMask, geometry, defaultArea, generateLinksByDefault, markups,
                includeOnlyMarkedObjects, stageProxy, results);

        [System.Obsolete(k_UseHelpers)]
        public static void CollectSourcesInStage(Bounds includedWorldBounds, int includedLayerMask, NavMeshCollectGeometry geometry, int defaultArea,
            List<NavMeshBuildMarkup> markups, Scene stageProxy, List<NavMeshBuildSource> results) =>
            NavMeshEditorHelpers.CollectSourcesInStage(includedWorldBounds, includedLayerMask, geometry, defaultArea, markups, stageProxy, results);

        [System.Obsolete(k_UseHelpers)]
        public static void CollectSourcesInStage(Transform root, int includedLayerMask, NavMeshCollectGeometry geometry, int defaultArea,
            bool generateLinksByDefault, List<NavMeshBuildMarkup> markups, bool includeOnlyMarkedObjects, Scene stageProxy, List<NavMeshBuildSource> results) =>
            NavMeshEditorHelpers.CollectSourcesInStage(root, includedLayerMask, geometry, defaultArea, generateLinksByDefault, markups,
                includeOnlyMarkedObjects, stageProxy, results);

        [System.Obsolete(k_UseHelpers)]
        public static void CollectSourcesInStage(Transform root, int includedLayerMask, NavMeshCollectGeometry geometry, int defaultArea,
            List<NavMeshBuildMarkup> markups, Scene stageProxy, List<NavMeshBuildSource> results) =>
            NavMeshEditorHelpers.CollectSourcesInStage(root, includedLayerMask, geometry, defaultArea, markups, stageProxy, results);

        static readonly System.Runtime.CompilerServices.ConditionalWeakTable<SceneData, Object> s_NavMeshSettings =
            new System.Runtime.CompilerServices.ConditionalWeakTable<SceneData, Object>();
        static readonly System.Runtime.CompilerServices.ConditionalWeakTable<SceneData, Object> s_SceneNavMeshData =
            new System.Runtime.CompilerServices.ConditionalWeakTable<SceneData, Object>();

        [Unbound.EditorFaithful("no asynchronous legacy NavMesh bake runs in Unbound (tests/projects/uitknav navb.isRunning)")]
        public static bool isRunning => false;

        /// <summary>The active scene's legacy NavMeshSettings object (matches the Unity 6000.0.71f1
        /// Editor, tests/projects/uitknav navb.settingsObj).</summary>
        public static Object navMeshSettingsObject
        {
            get
            {
                var active = SceneRegistry.Active;
                if (active == null) return null;
                if (!s_NavMeshSettings.TryGetValue(active, out var obj) || obj == null)
                {
                    obj = ObjectConstruction.CreateWithBacking(typeof(Object));
                    s_NavMeshSettings.Remove(active);
                    s_NavMeshSettings.Add(active, obj);
                }
                return obj;
            }
        }

        internal static Object sceneNavMeshData
        {
            get
            {
                var active = SceneRegistry.Active;
                return active != null && s_SceneNavMeshData.TryGetValue(active, out var data) ? data : null;
            }
            set
            {
                var active = SceneRegistry.Active;
                if (active == null) return;
                s_SceneNavMeshData.Remove(active);
                if (value != null) s_SceneNavMeshData.Add(active, value);
            }
        }

        public static void ClearAllNavMeshes()
        {
            NavMesh.RemoveAllNavMeshData();
            var active = SceneRegistry.Active;
            if (active != null) s_SceneNavMeshData.Remove(active);
        }

        [Unbound.EditorFaithful("no asynchronous legacy NavMesh bake runs in Unbound (tests/projects/uitknav navb.cancel)")]
        public static void Cancel() { }
    }

    /// <summary>Scene-view NavMesh visualization settings (matches the Unity 6000.0.71f1 Editor,
    /// tests/projects/uitknav navvis.*).</summary>
    public sealed partial class NavMeshVisualizationSettings
    {
        static readonly Color32 k_DefaultHeightMeshColor = new Color32(255, 122, 202, 255);
        const float k_DefaultSelectedSurfacesOpacity = 0.5f;
        const float k_DefaultUnselectedSurfacesOpacity = 0.35f;

        public NavMeshVisualizationSettings() { }

        [System.Obsolete("showNavigation is no longer supported and will be removed.")]
        public static int showNavigation { get; set; }

        internal static bool showOnlySelectedSurfaces { get; set; }
        internal static Color32 heightMeshColor { get; set; } = k_DefaultHeightMeshColor;
        internal static float selectedSurfacesOpacity { get; set; } = k_DefaultSelectedSurfacesOpacity;
        internal static float unselectedSurfacesOpacity { get; set; } = k_DefaultUnselectedSurfacesOpacity;
        internal static bool showNavMesh { get; set; }
        internal static bool showHeightMesh { get; set; }
        internal static bool showNavMeshPortals { get; set; }
        internal static bool showNavMeshLinks { get; set; }
        internal static bool showProximityGrid { get; set; }
        internal static bool showHeightMeshBVTree { get; set; }
        internal static bool showHeightMaps { get; set; }
        internal static bool showAgentPath { get; set; }
        internal static bool showAgentPathInfo { get; set; }
        internal static bool showAgentNeighbours { get; set; }
        internal static bool showAgentWalls { get; set; }
        internal static bool showAgentAvoidance { get; set; }
        internal static bool showObstacleCarveHull { get; set; }

        internal static void ResetHeightMeshColor() => heightMeshColor = k_DefaultHeightMeshColor;
        internal static void ResetSelectedSurfacesOpacity() => selectedSurfacesOpacity = k_DefaultSelectedSurfacesOpacity;
        internal static void ResetUnselectedSurfacesOpacity() => unselectedSurfacesOpacity = k_DefaultUnselectedSurfacesOpacity;
    }
}
