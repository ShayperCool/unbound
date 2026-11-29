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
        sealed class DummyRpA : RenderPipelineAsset<DummyPipeline>
        {
            protected override RenderPipeline CreatePipeline() => new DummyPipeline();
        }

        sealed class DummyRpB : RenderPipelineAsset<DummyPipeline>
        {
            protected override RenderPipeline CreatePipeline() => new DummyPipeline();
        }

        sealed class DummyPipeline : RenderPipeline
        {
            protected override void Render(ScriptableRenderContext context, Camera[] cameras) { }
        }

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
                Assert.Equal(2, QualitySettings.GetActiveQualityLevelsForPlatformCount("Android"));
                Assert.Equal(new[] { 0, 1 }, QualitySettings.GetActiveQualityLevelsForPlatform("Android"));
                Assert.Equal(3, QualitySettings.GetActiveQualityLevelsForPlatformCount("iPhone"));
                Assert.Equal(4, QualitySettings.GetActiveQualityLevelsForPlatformCount("iOS"));
                Assert.Equal(0, QualitySettings.GetActiveQualityLevelsForPlatformCount("tvOS"));
                Assert.Empty(QualitySettings.GetActiveQualityLevelsForPlatform("tvOS"));
                Assert.Equal(4, QualitySettings.GetActiveQualityLevelsForPlatformCount("Unknown"));
                Assert.Equal(4, QualitySettings.GetActiveQualityLevelsForPlatformCount(""));
                Assert.Equal(4, QualitySettings.GetActiveQualityLevelsForPlatformCount(null));

                QualitySettings.GetRenderPipelineAssetsForPlatform<RenderPipelineAsset>("tvOS", out var emptySet, out bool emptyAll);
                Assert.Empty(emptySet);
                Assert.True(emptyAll);

                QualitySettings.GetRenderPipelineAssetsForPlatform<RenderPipelineAsset>("Standalone", out var stSet, out bool stAll);
                Assert.Empty(stSet);
                Assert.False(stAll);
            }
            finally
            {
                QualitySettings.Internal_SetAllLevels(prev);
            }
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
            Scene created = default;
            try
            {
                Unbound.Runtime.Stubs.Forget("UnityEditor.Lightmapping.SetLightingDataAssetForScene");
                Unbound.Runtime.SceneRegistry.Loaded.Clear();
                Unbound.Runtime.SceneRegistry.Loaded.AddRange(new[] { sA, sB });
                Unbound.Runtime.SceneRegistry.Active = sA;

                var ldaA = Lightmapping.GetLightingDataAssetForScene(new Scene(sA.Handle));
                Assert.NotNull(ldaA);
                Assert.Equal("LightingData", ldaA.name);

                // EditorSceneManager.NewScene initializes the built-in LightingData reference.
                created = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
                var ldaNew = Lightmapping.GetLightingDataAssetForScene(created);
                Assert.NotNull(ldaNew);
                Assert.Equal("LightingData", ldaNew.name);

                Assert.Throws<ArgumentException>(() => Lightmapping.SetLightingDataAssetForScene(default, null));

                Lightmapping.ClearLightingDataAsset();
                Assert.Null(Lightmapping.lightingDataAsset);
                Assert.NotNull(Lightmapping.GetLightingDataAssetForScene(new Scene(sB.Handle)));

                // Setting null logs no Stubs.Ignored warning; assigning a non-null asset logs Stubs.Ignored.
                Lightmapping.SetLightingDataAssetForScene(new Scene(sA.Handle), null);
                Assert.Null(Lightmapping.GetLightingDataAssetForScene(new Scene(sA.Handle)));
                Assert.Empty(capture.Entries);

                Lightmapping.SetLightingDataAssetForScene(new Scene(sA.Handle), ldaA);
                Assert.Same(ldaA, Lightmapping.GetLightingDataAssetForScene(new Scene(sA.Handle)));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("UnityEditor.Lightmapping.SetLightingDataAssetForScene"));

                LightmapSettings.lightmaps = new[] { new LightmapData() };
                Lightmapping.Clear();
                Assert.Empty(LightmapSettings.lightmaps);
                Assert.Null(Lightmapping.GetLightingDataAssetForScene(new Scene(sB.Handle)));
                Assert.Null(Lightmapping.GetLightingDataAssetForScene(created));

                Lightmapping.ClearDiskCache();
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                LightmapSettings.lightmaps = prevMaps;
                if (created.IsValid() && created.Data != null)
                    Unbound.Runtime.SceneRegistry.Forget(created.Data);
                Unbound.Runtime.SceneRegistry.Loaded.Clear();
                Unbound.Runtime.SceneRegistry.Loaded.AddRange(prevLoaded);
                Unbound.Runtime.SceneRegistry.Active = prevActive;
                Unbound.Runtime.SceneRegistry.Forget(sA);
                Unbound.Runtime.SceneRegistry.Forget(sB);
            }
        }
    }
}
