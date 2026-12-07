using System;
using System.Collections.Generic;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class GraphicsCoreTests
    {
        sealed class CaptureLogHandler : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, args == null || args.Length == 0 ? format : string.Format(format, args)));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception?.ToString() ?? ""));
        }

        [Fact]
        public void ShaderUtilAsyncCompilationAndNpotMatchContract()
        {
            bool prev = ShaderUtil.allowAsyncCompilation;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CaptureLogHandler();
            Debug.unityLogger.logHandler = capture;
            try
            {
                Unbound.Runtime.Stubs.Forget("UnityEditor.ShaderUtil.allowAsyncCompilation");
                Assert.False(prev);
                ShaderUtil.allowAsyncCompilation = false;
                Assert.False(ShaderUtil.allowAsyncCompilation);
                Assert.Empty(capture.Entries);

                ShaderUtil.allowAsyncCompilation = true;
                Assert.True(ShaderUtil.allowAsyncCompilation);
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("UnityEditor.ShaderUtil.allowAsyncCompilation"));

                ShaderUtil.allowAsyncCompilation = false;
                Assert.False(ShaderUtil.allowAsyncCompilation);
                Assert.True(ShaderUtil.hardwareSupportsFullNPOT);
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                ShaderUtil.allowAsyncCompilation = prev;
            }
        }

        [Fact]
        public void SystemInfoSupportsGpuRecorderMatchesProfilesAndDeviceFacade()
        {
            var prev = Unbound.Runtime.GraphicsDeviceProfile.Current;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CaptureLogHandler();
            Debug.unityLogger.logHandler = capture;
            try
            {
                Unbound.Runtime.Stubs.Forget("SystemInfo.supportsGpuRecorder");
                Unbound.Runtime.GraphicsDeviceProfile.Select("OpenGLCore");
                Assert.False(SystemInfo.supportsGpuRecorder);
                Assert.False(UnityEngine.Device.SystemInfo.supportsGpuRecorder);
                Assert.Empty(capture.Entries);

                Unbound.Runtime.GraphicsDeviceProfile.Select("Metal");
                Assert.False(SystemInfo.supportsGpuRecorder);
                Assert.False(UnityEngine.Device.SystemInfo.supportsGpuRecorder);
                Assert.Empty(capture.Entries);

                Unbound.Runtime.GraphicsDeviceProfile.Select("Vulkan");
                Assert.False(SystemInfo.supportsGpuRecorder);
                Assert.False(UnityEngine.Device.SystemInfo.supportsGpuRecorder);
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("SystemInfo.supportsGpuRecorder"));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                Unbound.Runtime.GraphicsDeviceProfile.Select(prev.Type.ToString());
            }
        }

        [Fact]
        public void QualitySettingsPlatformQueriesFilterByExactExcludedPlatformName()
        {
            var prev = QualitySettings.s_AllLevels;
            try
            {
                QualitySettings.Internal_SetAllLevels(new List<(string, (string, long)?, string[])>
                {
                    ("L0", null, new[] { "Standalone", "tvOS" }),
                    ("L1", null, new[] { "WebGL", "tvOS" }),
                    ("L2", null, new[] { "Android", "iPhone", "tvOS" }),
                    ("L3", null, new[] { "Android", "tvOS" }),
                });

                Assert.Equal(3, QualitySettings.GetActiveQualityLevelsForPlatformCount("Standalone"));
                Assert.Equal(new[] { 1, 2, 3 }, QualitySettings.GetActiveQualityLevelsForPlatform("Standalone"));
                Assert.Equal(4, QualitySettings.GetActiveQualityLevelsForPlatformCount("standalone"));
                Assert.Equal(2, QualitySettings.GetActiveQualityLevelsForPlatformCount("Android"));
                Assert.Equal(new[] { 0, 1 }, QualitySettings.GetActiveQualityLevelsForPlatform("Android"));
                Assert.Equal(3, QualitySettings.GetActiveQualityLevelsForPlatformCount("iPhone"));
                Assert.Equal(4, QualitySettings.GetActiveQualityLevelsForPlatformCount("iOS"));
                Assert.Equal(0, QualitySettings.GetActiveQualityLevelsForPlatformCount("tvOS"));
                Assert.Empty(QualitySettings.GetActiveQualityLevelsForPlatform("tvOS"));
                Assert.Equal(4, QualitySettings.GetActiveQualityLevelsForPlatformCount("Unknown"));
                Assert.Equal(4, QualitySettings.GetActiveQualityLevelsForPlatformCount(""));
                Assert.Equal(4, QualitySettings.GetActiveQualityLevelsForPlatformCount(null));

                Assert.Equal(3, QualitySettings.InternalGetRenderPipelineAssetsForPlatform("Standalone").Length);
                Assert.Empty(QualitySettings.InternalGetRenderPipelineAssetsForPlatform("tvOS"));

                QualitySettings.GetRenderPipelineAssetsForPlatform<RenderPipelineAsset>("tvOS", out var emptySet2);
                Assert.Empty(emptySet2);

                QualitySettings.GetRenderPipelineAssetsForPlatform<RenderPipelineAsset>("tvOS", out var emptySet, out bool emptyAll);
                Assert.Empty(emptySet);
                Assert.True(emptyAll);

                QualitySettings.GetRenderPipelineAssetsForPlatform<RenderPipelineAsset>("Standalone", out var stSet, out bool stAll);
                Assert.Empty(stSet);
                Assert.False(stAll);

                // Fallback when s_AllLevels is null ignores runtime QualitySettings.renderPipeline overrides.
                var prevPipeline = QualitySettings.renderPipeline;
                var prevNames = QualitySettings.names;
                var prevProjLevels = new List<(string Guid, long FileId)?>(GraphicsSettings.Project.QualityLevels);
                var overrideRp = ScriptableObject.CreateInstance<DummyRpA>();
                try
                {
                    QualitySettings.Internal_SetAllLevels(null);
                    QualitySettings.Internal_SetNames(new[] { "L0", "L1" });
                    GraphicsSettings.Project.QualityLevels.Clear();
                    GraphicsSettings.Project.QualityLevels.Add(null);
                    GraphicsSettings.Project.QualityLevels.Add(null);
                    QualitySettings.renderPipeline = overrideRp;
                    Assert.Same(overrideRp, QualitySettings.GetRenderPipelineAssetAt(QualitySettings.GetQualityLevel()));
                    var fallback = QualitySettings.InternalGetRenderPipelineAssetsForPlatform("Standalone");
                    Assert.Equal(2, fallback.Length);
                    Assert.All(fallback, a => Assert.Null(a));
                }
                finally
                {
                    QualitySettings.renderPipeline = prevPipeline;
                    QualitySettings.Internal_SetNames(prevNames);
                    GraphicsSettings.Project.QualityLevels.Clear();
                    GraphicsSettings.Project.QualityLevels.AddRange(prevProjLevels);
                    Object.DestroyImmediate(overrideRp);
                }
            }
            finally
            {
                QualitySettings.Internal_SetAllLevels(prev);
            }
        }

        sealed class DummyRpA : RenderPipelineAsset
        {
            protected override RenderPipeline CreatePipeline() => null;
        }

        [Fact]
        public void LightmappingSetClearNewSceneAndClearDiskCacheMatchContract()
        {
            var prevLoaded = new List<Unbound.Runtime.SceneData>(Unbound.Runtime.SceneRegistry.Loaded);
            var prevActive = Unbound.Runtime.SceneRegistry.Active;
            var prevMaps = LightmapSettings.lightmaps;
            var prevHandler = Debug.unityLogger.logHandler;
            var capture = new CaptureLogHandler();
            Debug.unityLogger.logHandler = capture;
            var sA = Unbound.Runtime.SceneRegistry.Create("A", "Assets/A.unity", -1);
            sA.IsLoaded = true;
            sA.LightingDataRef = LightingDataAsset.BuiltinDefault;
            var sB = Unbound.Runtime.SceneRegistry.Create("B", "Assets/B.unity", -1);
            sB.IsLoaded = true;
            sB.LightingDataRef = LightingDataAsset.BuiltinDefault;
            var sUnloaded = Unbound.Runtime.SceneRegistry.Create("U", "Assets/U.unity", -1);
            sUnloaded.IsLoaded = false;
            Scene created = default;
            Unbound.Runtime.SceneData preparedUntitled = null;
            var events = new List<string>();
            Action onCleared = () => events.Add("cleared");
            Action onAssetCleared = () => events.Add("assetCleared");
            Lightmapping.lightingDataCleared += onCleared;
            Lightmapping.lightingDataAssetCleared += onAssetCleared;
            try
            {
                Unbound.Runtime.Stubs.Forget("UnityEditor.Lightmapping.SetLightingDataAssetForScene");
                Unbound.Runtime.Stubs.Forget("UnityEditor.Lightmapping.ClearDiskCache");
                Unbound.Runtime.SceneRegistry.Loaded.Clear();
                Unbound.Runtime.SceneRegistry.Loaded.AddRange(new[] { sA, sB, sUnloaded });
                Unbound.Runtime.SceneRegistry.Active = sA;

                var ldaA = Lightmapping.GetLightingDataAssetForScene(new Scene(sA.Handle));
                Assert.NotNull(ldaA);
                Assert.Equal("LightingData", ldaA.name);

                // EditorSceneManager.NewScene and PrepareUntitledPlayModeScene respect Compat.NewObjectDocumentsMeasured.
                created = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
                var ldaNew = Lightmapping.GetLightingDataAssetForScene(created);
                if (Unbound.Runtime.Compat.NewObjectDocumentsMeasured)
                {
                    Assert.NotNull(ldaNew);
                    Assert.Equal("LightingData", ldaNew.name);
                }
                else
                {
                    Assert.Null(ldaNew);
                }

                preparedUntitled = SceneManagerInternal.PrepareUntitledPlayModeScene();
                if (Unbound.Runtime.Compat.NewObjectDocumentsMeasured)
                    Assert.NotNull(Lightmapping.GetLightingDataAssetForScene(new Scene(preparedUntitled.Handle)));
                else
                    Assert.Null(Lightmapping.GetLightingDataAssetForScene(new Scene(preparedUntitled.Handle)));
                Unbound.Runtime.SceneRegistry.Active = sA;

                // EnsureActive() untitled scene also gets BuiltinDefault on measured 6000.0 (null on unmeasured families).
                var savedActive = Unbound.Runtime.SceneRegistry.Active;
                Unbound.Runtime.SceneRegistry.Active = null;
                var ensuredUntitled = Unbound.Runtime.SceneRegistry.EnsureActive();
                try
                {
                    if (Unbound.Runtime.Compat.NewObjectDocumentsMeasured)
                        Assert.Equal("LightingData", Lightmapping.GetLightingDataAssetForScene(new Scene(ensuredUntitled.Handle))?.name);
                    else
                        Assert.Null(Lightmapping.GetLightingDataAssetForScene(new Scene(ensuredUntitled.Handle)));
                }
                finally
                {
                    Unbound.Runtime.SceneRegistry.Forget(ensuredUntitled);
                    Unbound.Runtime.SceneRegistry.Active = savedActive;
                }

                // Invalid and unloaded scenes throw ArgumentException.
                Assert.Throws<ArgumentException>(() => Lightmapping.SetLightingDataAssetForScene(default, null));
                Assert.Throws<ArgumentException>(() => Lightmapping.SetLightingDataAssetForScene(new Scene(sUnloaded.Handle), null));

                // Clear() keeps LightingDataRef on loaded scenes, clears lightmaps & renderer lightmapIndex,
                // does not raise LightProbes.lightProbesUpdated, logs Stubs.Ignored, and raises lightingDataCleared.
                var go = new GameObject("LmRenderer");
                var mr = go.AddComponent<MeshRenderer>();
                mr.lightmapIndex = 3;
                LightmapSettings.lightmaps = new[] { new LightmapData() };
                int probesUpdated = 0;
                Action onProbesUpdated = () => probesUpdated++;
                LightProbes.lightProbesUpdated += onProbesUpdated;
                events.Clear();
                capture.Entries.Clear();
                Unbound.Runtime.Stubs.Forget("UnityEditor.Lightmapping.Clear");
                try
                {
                    Lightmapping.Clear();
                }
                finally
                {
                    LightProbes.lightProbesUpdated -= onProbesUpdated;
                }
                Assert.Equal(0, probesUpdated);
                Assert.Empty(LightmapSettings.lightmaps);
                Assert.Equal(-1, mr.lightmapIndex);
                Assert.NotNull(Lightmapping.GetLightingDataAssetForScene(new Scene(sA.Handle)));
                Assert.NotNull(Lightmapping.GetLightingDataAssetForScene(new Scene(sB.Handle)));
                Assert.Equal(new[] { "cleared" }, events);
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("UnityEditor.Lightmapping.Clear"));

                // ClearLightingDataAsset() clears ALL loaded scenes, marks LightingDataWritten for save,
                // logs Stubs.Ignored for on-disk asset deletion, and raises lightingDataAssetCleared.
                events.Clear();
                capture.Entries.Clear();
                Unbound.Runtime.Stubs.Forget("UnityEditor.Lightmapping.ClearLightingDataAsset");
                Lightmapping.ClearLightingDataAsset();
                Assert.Null(Lightmapping.lightingDataAsset);
                Assert.Null(Lightmapping.GetLightingDataAssetForScene(new Scene(sB.Handle)));
                Assert.True(sA.LightingDataWritten);
                Assert.True(sB.LightingDataWritten);
                Assert.Equal(new[] { "assetCleared" }, events);
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("UnityEditor.Lightmapping.ClearLightingDataAsset"));
                capture.Entries.Clear();

                // SetLightingDataAssetForScene reloads baked lighting live on Unity 6000.0 without
                // Stubs.Ignored; unmeasured families retain the Stubs.Ignored notice on non-null.
                Lightmapping.SetLightingDataAssetForScene(new Scene(sA.Handle), null);
                Assert.Null(Lightmapping.GetLightingDataAssetForScene(new Scene(sA.Handle)));
                Assert.Empty(capture.Entries);

                Lightmapping.SetLightingDataAssetForScene(new Scene(sA.Handle), ldaA);
                Assert.Same(ldaA, Lightmapping.GetLightingDataAssetForScene(new Scene(sA.Handle)));
                if (Unbound.Runtime.Compat.LightmappingHooksMeasured)
                    Assert.DoesNotContain(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("UnityEditor.Lightmapping.SetLightingDataAssetForScene"));
                else
                    Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("UnityEditor.Lightmapping.SetLightingDataAssetForScene"));

                Lightmapping.lightingDataAsset = null;
                Assert.Null(Lightmapping.lightingDataAsset);

                capture.Entries.Clear();
                Lightmapping.ClearDiskCache();
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("UnityEditor.Lightmapping.ClearDiskCache"));
                Object.DestroyImmediate(go);
            }
            finally
            {
                Lightmapping.lightingDataCleared -= onCleared;
                Lightmapping.lightingDataAssetCleared -= onAssetCleared;
                Debug.unityLogger.logHandler = prevHandler;
                LightmapSettings.lightmaps = prevMaps;
                if (created.IsValid() && created.Data != null)
                    Unbound.Runtime.SceneRegistry.Forget(created.Data);
                if (preparedUntitled != null)
                    Unbound.Runtime.SceneRegistry.Forget(preparedUntitled);
                Unbound.Runtime.SceneRegistry.Loaded.Clear();
                Unbound.Runtime.SceneRegistry.Loaded.AddRange(prevLoaded);
                Unbound.Runtime.SceneRegistry.Active = prevActive;
                Unbound.Runtime.SceneRegistry.Forget(sA);
                Unbound.Runtime.SceneRegistry.Forget(sB);
                Unbound.Runtime.SceneRegistry.Forget(sUnloaded);
            }
        }
    }
}
