using System;
using System.Collections.Generic;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.AI;
using UnityEngine;
using UnityEngine.AI;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    public class NavMeshEditorTests
    {
        sealed class CollectingLogHandler : ILogHandler
        {
            readonly List<(LogType type, string msg)> m_Logs;
            public CollectingLogHandler(List<(LogType type, string msg)> logs) => m_Logs = logs;
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => m_Logs.Add((logType, args == null || args.Length == 0 ? format : string.Format(format, args)));
            public void LogException(Exception exception, Object context)
                => m_Logs.Add((LogType.Exception, exception?.ToString() ?? ""));
        }

        [Fact]
        public void OpenSettings_InvokesEventsAndLogsWarningsWhenPackageAbsent()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var logs = new List<(LogType type, string msg)>();
                var prevHandler = Debug.unityLogger.logHandler;
                Debug.unityLogger.logHandler = new CollectingLogHandler(logs);
                var receivedIds = new List<int>();
                int areaCalls = 0;
                Action<int> onAgent = id => receivedIds.Add(id);
                Action onArea = () => areaCalls++;
                NavMeshEditorHelpers.agentTypeSettingsClicked += onAgent;
                NavMeshEditorHelpers.areaSettingsClicked += onArea;
                try
                {
                    Assert.False(NavMeshEditorHelpers.isPackageInstalled);
                    NavMeshEditorHelpers.OpenAgentSettings(0);
                    NavMeshEditorHelpers.OpenAgentSettings(-12345);
                    NavMeshEditorHelpers.OpenAreaSettings();

                    Assert.Equal(new[] { 0, -12345 }, receivedIds);
                    Assert.Equal(1, areaCalls);
                    Assert.Contains(logs, l => l.type == LogType.Warning && l.msg.Contains("Unable to open Agent settings", StringComparison.Ordinal));
                    Assert.Contains(logs, l => l.type == LogType.Warning && l.msg.Contains("Unable to open Area settings", StringComparison.Ordinal));
                }
                finally
                {
                    NavMeshEditorHelpers.agentTypeSettingsClicked -= onAgent;
                    NavMeshEditorHelpers.areaSettingsClicked -= onArea;
                    Debug.unityLogger.logHandler = prevHandler;
                }
            }
        }

        [Fact]
        public void DrawHelpersAndSetupLegacy_HandleNullEmptyAndRepaint()
        {
            using (TestRelease.Pin(TestRelease.Measured))
            {
                var logs = new List<(LogType type, string msg)>();
                var prevHandler = Debug.unityLogger.logHandler;
                var prevEvent = Event.current;
                Debug.unityLogger.logHandler = new CollectingLogHandler(logs);
                var emptyData = new NavMeshData();
                try
                {
                    Event.current = null;
                    Assert.Throws<NullReferenceException>(() =>
                        NavMeshEditorHelpers.DrawAgentDiagram(new Rect(0, 0, 120, 120), 0.5f, 2f, 0.4f, 45f));

                    Event.current = new Event { type = EventType.Layout };
                    NavMeshEditorHelpers.DrawAgentDiagram(new Rect(0, 0, 120, 120), 0.5f, 2f, 0.4f, 45f);

                    NavMeshEditorHelpers.DrawBuildDebug(null);
                    NavMeshEditorHelpers.DrawBuildDebug(null, NavMeshBuildDebugFlags.All);
                    NavMeshEditorHelpers.DrawBuildDebug(emptyData);
                    NavMeshEditorHelpers.DrawBuildDebug(emptyData, NavMeshBuildDebugFlags.PolygonMeshes);
                    NavMeshEditorHelpers.SetupLegacyNavigationWindow();
                    Assert.Empty(logs);

                    // Non-empty NavMeshData with non-None flags reports Stubs.Ignored loudly.
                    emptyData.m_Tiles.Add(new DotRecast.Detour.DtMeshData());
                    Stubs.Forget("UnityEditor.AI.NavMeshEditorHelpers.DrawBuildDebug");
                    NavMeshEditorHelpers.DrawBuildDebug(emptyData, NavMeshBuildDebugFlags.All);
                    Assert.Contains(logs, l => l.msg.Contains("UnityEditor.AI.NavMeshEditorHelpers.DrawBuildDebug", StringComparison.Ordinal));
                }
                finally
                {
                    Event.current = prevEvent;
                    Debug.unityLogger.logHandler = prevHandler;
                    Stubs.Forget("UnityEditor.AI.NavMeshEditorHelpers.DrawBuildDebug");
                    Object.DestroyImmediate(emptyData);
                }
            }
        }

        [Fact]
        public void LegacyNavMeshBuilder_BuildAsyncCancelAndMultiSceneValidation()
        {
            #pragma warning disable 618
            using (TestRelease.Pin(TestRelease.Measured))
            {
                try
                {
                    UnityEditor.AI.NavMeshBuilder.Cancel();
                    Assert.False(UnityEditor.AI.NavMeshBuilder.isRunning);

                    // BuildNavMesh bakes NavigationStatic geometry into sceneNavMeshData and live NavMesh.
                    var scene = UnityEditor.SceneManagement.EditorSceneManager.NewScene(
                        UnityEditor.SceneManagement.NewSceneSetup.EmptyScene,
                        UnityEditor.SceneManagement.NewSceneMode.Single);
                    var floor = GameObject.CreatePrimitive(PrimitiveType.Cube);
                    floor.transform.position = new Vector3(0f, -0.5f, 0f);
                    floor.transform.localScale = new Vector3(10f, 1f, 10f);
                    GameObjectUtility.SetStaticEditorFlags(floor, StaticEditorFlags.NavigationStatic);
                    try
                    {
                        UnityEditor.AI.NavMeshBuilder.ClearAllNavMeshes();
                        Assert.Null(UnityEditor.AI.NavMeshBuilder.sceneNavMeshData);
                        Assert.False(NavMesh.SamplePosition(Vector3.zero, out _, 2f, NavMesh.AllAreas));

                        UnityEditor.AI.NavMeshBuilder.BuildNavMesh();
                        Assert.False(UnityEditor.AI.NavMeshBuilder.isRunning);
                        Assert.NotNull(UnityEditor.AI.NavMeshBuilder.sceneNavMeshData);
                        Assert.True(NavMesh.SamplePosition(Vector3.zero, out _, 2f, NavMesh.AllAreas));
                        Assert.False(NavMesh.SamplePosition(new Vector3(100f, 0f, 100f), out _, 2f, NavMesh.AllAreas));

                        // Cancelled BuildNavMeshAsync does not overwrite cleared NavMesh on next tick.
                        UnityEditor.AI.NavMeshBuilder.ClearAllNavMeshes();
                        UnityEditor.AI.NavMeshBuilder.BuildNavMeshAsync();
                        Assert.True(UnityEditor.AI.NavMeshBuilder.isRunning);
                        UnityEditor.AI.NavMeshBuilder.Cancel();
                        Assert.False(UnityEditor.AI.NavMeshBuilder.isRunning);
                        EditorApplication.Internal_CallDelayFunctions();
                        Assert.Null(UnityEditor.AI.NavMeshBuilder.sceneNavMeshData);

                        // Uncancelled BuildNavMeshAsync completes on next editor delayCall tick.
                        UnityEditor.AI.NavMeshBuilder.BuildNavMeshAsync();
                        Assert.True(UnityEditor.AI.NavMeshBuilder.isRunning);
                        EditorApplication.Internal_CallDelayFunctions();
                        Assert.False(UnityEditor.AI.NavMeshBuilder.isRunning);
                        Assert.NotNull(UnityEditor.AI.NavMeshBuilder.sceneNavMeshData);
                        Assert.True(NavMesh.SamplePosition(Vector3.zero, out _, 2f, NavMesh.AllAreas));
                    }
                    finally
                    {
                        Object.DestroyImmediate(floor);
                    }

                    Assert.Throws<NullReferenceException>(() => UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(null));
                    UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(Array.Empty<string>());
                    var ex = Assert.Throws<Exception>(() =>
                        UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(new[] { "Assets/A.unity", "Assets/A.unity" }));
                    Assert.Equal("No duplicate scene names are allowed", ex.Message);
                }
                finally
                {
                    UnityEditor.AI.NavMeshBuilder.Cancel();
                    UnityEditor.AI.NavMeshBuilder.ClearAllNavMeshes();
                }
            }
            #pragma warning restore 618
        }

        [Fact]
        public void UnmeasuredRelease_ReportsNotImplementedForAllNewMembers()
        {
            #pragma warning disable 618
            var expectedKeys = new[]
            {
                "UnityEditor.AI.NavMeshEditorHelpers.OpenAgentSettings",
                "UnityEditor.AI.NavMeshEditorHelpers.OpenAreaSettings",
                "UnityEditor.AI.NavMeshEditorHelpers.DisplayInstallPackageButtonIfNeeded",
                "UnityEditor.AI.NavMeshEditorHelpers.DrawAgentDiagram",
                "UnityEditor.AI.NavMeshEditorHelpers.DrawBuildDebug",
                "UnityEditor.AI.NavMeshEditorHelpers.SetupLegacyNavigationWindow",
                "UnityEditor.AI.NavMeshBuilder.BuildNavMesh",
                "UnityEditor.AI.NavMeshBuilder.BuildNavMeshAsync",
                "UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes",
            };
            foreach (var k in expectedKeys) Stubs.Forget(k);

            var logs = new List<(LogType type, string msg)>();
            var prevHandler = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = new CollectingLogHandler(logs);
            try
            {
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    NavMeshEditorHelpers.OpenAgentSettings(0);
                    NavMeshEditorHelpers.OpenAreaSettings();
                    NavMeshEditorHelpers.DisplayInstallPackageButtonIfNeeded();
                    NavMeshEditorHelpers.DrawAgentDiagram(new Rect(0, 0, 10, 10), 0.5f, 2f, 0.4f, 45f);
                    NavMeshEditorHelpers.DrawBuildDebug(null);
                    NavMeshEditorHelpers.SetupLegacyNavigationWindow();
                    UnityEditor.AI.NavMeshBuilder.BuildNavMesh();
                    UnityEditor.AI.NavMeshBuilder.BuildNavMeshAsync();
                    UnityEditor.AI.NavMeshBuilder.BuildNavMeshForMultipleScenes(null);
                }

                foreach (var k in expectedKeys)
                    Assert.Contains(logs, l => l.msg.Contains(k, StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                foreach (var k in expectedKeys) Stubs.Forget(k);
            }
            #pragma warning restore 618
        }
    }
}
