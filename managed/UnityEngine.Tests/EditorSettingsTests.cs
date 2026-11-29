using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    public class EditorSettingsTests
    {
        sealed class CaptureLogs : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception?.Message ?? ""));
        }

        static string Repo()
        {
            var dir = Directory.GetCurrentDirectory();
            while (!Directory.Exists(Path.Combine(dir, "tests", "projects"))) dir = Path.GetDirectoryName(dir);
            return dir;
        }

        static int StubHits(string member)
        {
            foreach (var hit in Stubs.HitReport())
                if (hit.Key == member) return hit.Value;
            return 0;
        }

        static void RegisterLoadedAsset(string guid, long fileId, Object obj)
        {
            var method = typeof(AssetDatabaseRuntime).GetMethod("RegisterObject", BindingFlags.Static | BindingFlags.NonPublic);
            method.Invoke(null, new object[] { guid, fileId, obj });
        }

        static void RemoveLoadedAsset(string guid, long fileId, Object obj)
        {
            var objects = (Dictionary<(string, long), Object>)typeof(AssetDatabaseRuntime)
                .GetField("s_Objects", BindingFlags.Static | BindingFlags.NonPublic)
                .GetValue(null);
            objects.Remove((guid, fileId));
            var assetIds = (Dictionary<(string, long), int>)typeof(AssetDatabaseRuntime)
                .GetField("s_AssetIds", BindingFlags.Static | BindingFlags.NonPublic)
                .GetValue(null);
            assetIds.Remove((guid, fileId));
            var idLocations = (Dictionary<int, (string, long)>)typeof(AssetDatabaseRuntime)
                .GetField("s_IdLocations", BindingFlags.Static | BindingFlags.NonPublic)
                .GetValue(null);
            if (obj != null)
            {
                idLocations.Remove(obj.m_InstanceID);
                Object.DestroyImmediate(obj);
            }
        }

        static string GetVcsSetMode()
        {
            var field = typeof(VersionControlSettings).GetField("s_SetMode", BindingFlags.Static | BindingFlags.NonPublic);
            return (string)field.GetValue(null);
        }

        static void SetVcsSetMode(string value)
        {
            var field = typeof(VersionControlSettings).GetField("s_SetMode", BindingFlags.Static | BindingFlags.NonPublic);
            field.SetValue(null, value);
        }

        static void ResetEditorUserSettings()
        {
            typeof(EditorUserSettings).GetField("s_Values", BindingFlags.Static | BindingFlags.NonPublic)?.SetValue(null, null);
            typeof(EditorUserSettings).GetField("s_Own", BindingFlags.Static | BindingFlags.NonPublic)?.SetValue(null, null);
        }

        static int SettingsObjectCount()
        {
            var dict = (System.Collections.IDictionary)typeof(SettingsAssets)
                .GetField("s_ByObject", BindingFlags.Static | BindingFlags.NonPublic)
                .GetValue(null);
            return dict.Count;
        }

        [Fact]
        public void EditorSettingsReadWriteOffsetsExtensionsObjectRefsVcsAndSaveMatchEditor()
        {
            var project = Path.Combine(Path.GetTempPath(), "unbound-editor-settings-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(project, "ProjectSettings"));
            var assetPath = Path.Combine(project, "ProjectSettings", "EditorSettings.asset");
            File.Copy(
                Path.Combine(Repo(), "tests", "projects", "editorsettings", "ProjectSettings", "EditorSettings.asset"),
                assetPath);
            var original = File.ReadAllText(assetPath);
            var beforeProject = ProjectInfo.ProjectPath;
            bool beforePlaying = EditorSession.IsPlaying;
            string beforeVcsSetMode = GetVcsSetMode();
            var prevHandler = Debug.unityLogger.logHandler;
            const string sceneGuid = "1234567890abcdef1234567890abcdef";
            const long sceneFileId = 102900000;
            SceneAsset fakeScene = null;
            ProjectInfo.ProjectPath = project;
            EditorSession.IsPlaying = false;
            SettingsAssets.Reset();
            ResetEditorUserSettings();
            SetVcsSetMode(null);
            try
            {
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    // Reading settings must not eagerly create the EditorSettings Object.
                    Assert.Equal(SerializationMode.Mixed, EditorSettings.serializationMode);
                    Assert.Equal(EditorBehaviorMode.Mode2D, EditorSettings.defaultBehaviorMode);
                    Assert.False(EditorSettings.prefabModeAllowAutoSave);
                    Assert.Equal(SpritePackerMode.AlwaysOnAtlas, EditorSettings.spritePackerMode);
                    Assert.Equal((int)SpritePackerMode.AlwaysOnAtlas, EditorSettings.SpritePackerModeValue);
                    Assert.True(EditorSettings.IsPlayModeAtlasPackingActive);
                    Assert.Null(EditorSettings.prefabRegularEnvironment);
                    Assert.Null(EditorSettings.prefabUIEnvironment);
                    Assert.Equal(3, EditorSettings.spritePackerPaddingPower);
                    Assert.Equal(EditorSettings.Bc7TextureCompressor.Bc7e, EditorSettings.bc7TextureCompressor);
                    Assert.Equal(0, EditorSettings.etcTextureCompressorBehavior);
                    Assert.Equal(-1, EditorSettings.etcTextureFastCompressor);
                    Assert.Equal(0, EditorSettings.etcTextureNormalCompressor);
                    Assert.Equal(0, EditorSettings.etcTextureBestCompressor);
                    Assert.Equal(new[] { "foo", "bar", "baz", "qux" }, EditorSettings.projectGenerationUserExtensions);
                    Assert.Equal(
                        new[] { "cs", "uxml", "uss", "shader", "compute", "cginc", "hlsl", "glslinc", "template", "raytrace" },
                        EditorSettings.projectGenerationBuiltinExtensions);
                    Assert.Equal(AssetPipelineMode.Version2, EditorSettings.assetPipelineMode);
                    Assert.Equal(CacheServerMode.Disabled, EditorSettings.cacheServerMode);
                    Assert.Equal("custom-ns", EditorSettings.cacheServerNamespacePrefix);
                    Assert.Equal(CacheServerValidationMode.Required, EditorSettings.cacheServerValidationMode);
                    Assert.Equal(64, EditorSettings.cacheServerDownloadBatchSize);
                    Assert.False(EditorSettings.assetNamingUsesSpace);
                    Assert.False(EditorSettings.referencedClipsExactNaming);
                    Assert.Equal(0, SettingsObjectCount());

                    var singleton = EditorSettings.GetEditorSettings();
                    Assert.NotNull(singleton);
                    Assert.Equal("Editor Settings", singleton.name);

                    // ETC compressor offsets (+1 for Fast/Normal, +3 for Best) and behavior helpers
                    // preserve etcTextureCompressorBehavior (0 stays 0, 2 stays 2).
                    var so = new SerializedObject(singleton);
                    EditorSettings.etcTextureFastCompressor = 0;
                    EditorSettings.etcTextureNormalCompressor = 0;
                    EditorSettings.etcTextureBestCompressor = 0;
                    so.Update();
                    Assert.Equal(1, so.FindProperty("m_EtcTextureFastCompressor").intValue);
                    Assert.Equal(1, so.FindProperty("m_EtcTextureNormalCompressor").intValue);
                    Assert.Equal(3, so.FindProperty("m_EtcTextureBestCompressor").intValue);

                    EditorSettings.etcTextureCompressorBehavior = 0;
                    EditorSettings.SetEtcTextureCompressorLegacyBehavior();
                    Assert.Equal(0, EditorSettings.etcTextureCompressorBehavior);
                    Assert.Equal(1, EditorSettings.etcTextureFastCompressor);
                    Assert.Equal(1, EditorSettings.etcTextureNormalCompressor);
                    Assert.Equal(2, EditorSettings.etcTextureBestCompressor);

                    EditorSettings.etcTextureCompressorBehavior = 2;
                    EditorSettings.SetEtcTextureCompressorDefaultBehavior();
                    Assert.Equal(2, EditorSettings.etcTextureCompressorBehavior);
                    Assert.Equal(0, EditorSettings.etcTextureFastCompressor);
                    Assert.Equal(1, EditorSettings.etcTextureNormalCompressor);
                    Assert.Equal(1, EditorSettings.etcTextureBestCompressor);

                    // SerializedObject ApplyModifiedProperties keeps all cached EditorSettings fields synced,
                    // and under Unity 6000.0 enterPlayModeOptionsEnabled reflects enterPlayModeOptions != None.
                    EditorSettings.enterPlayModeOptionsEnabled = false;
                    EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.DisableDomainReload;
                    EditorSettings.forceAssetUnloadAndGCOnSceneLoad = false;
                    so.Update();
                    so.FindProperty("m_SpritePackerMode").intValue = (int)SpritePackerMode.Disabled;
                    so.FindProperty("m_SerializationMode").intValue = (int)SerializationMode.ForceBinary;
                    so.ApplyModifiedProperties();
                    Assert.Equal(0, EditorSettings.SpritePackerModeValue);
                    Assert.False(EditorSettings.IsPlayModeAtlasPackingActive);
                    Assert.True(EditorSettings.enterPlayModeOptionsEnabled);
                    Assert.Equal(EnterPlayModeOptions.DisableDomainReload, EditorSettings.enterPlayModeOptions);
                    Assert.False(EditorSettings.forceAssetUnloadAndGCOnSceneLoad);

                    // SerializedObject ApplyModifiedProperties on m_SpritePackerMode works even before Load().
                    SettingsAssets.Reset();
                    var soFresh = new SerializedObject(EditorSettings.GetEditorSettings());
                    soFresh.FindProperty("m_SpritePackerMode").intValue = (int)SpritePackerMode.SpriteAtlasV2;
                    soFresh.ApplyModifiedProperties();
                    Assert.Equal(SpritePackerMode.SpriteAtlasV2, EditorSettings.spritePackerMode);
                    Assert.True(EditorSettings.IsPlayModeAtlasPackingActive);

                    // PPtr<SceneAsset> read/write, Edit-mode SaveAssets YAML persistence (libyaml wraps at col 80),
                    // and cold re-read from disk after SettingsAssets.Reset().
                    fakeScene = new SceneAsset { name = "EnvScene" };
                    RegisterLoadedAsset(sceneGuid, sceneFileId, fakeScene);
                    EditorSettings.prefabRegularEnvironment = fakeScene;
                    EditorSettings.prefabUIEnvironment = fakeScene;
                    Assert.Same(fakeScene, EditorSettings.prefabRegularEnvironment);
                    Assert.Same(fakeScene, EditorSettings.prefabUIEnvironment);
                    AssetDatabase.SaveAssets();
                    var savedWithRef = File.ReadAllText(assetPath);
                    Assert.Contains($"m_PrefabRegularEnvironment: {{fileID: {sceneFileId}, guid: {sceneGuid},\n    type: 2}}", savedWithRef);
                    Assert.Contains($"m_PrefabUIEnvironment: {{fileID: {sceneFileId}, guid: {sceneGuid},\n    type: 2}}", savedWithRef);
                    SettingsAssets.Reset();
                    Assert.Same(fakeScene, EditorSettings.prefabRegularEnvironment);
                    Assert.Same(fakeScene, EditorSettings.prefabUIEnvironment);
                    Assert.Equal(0, SettingsObjectCount());

                    EditorSettings.prefabRegularEnvironment = null;
                    EditorSettings.prefabUIEnvironment = null;
                    Assert.Null(EditorSettings.prefabRegularEnvironment);
                    Assert.Null(EditorSettings.prefabUIEnvironment);
                    AssetDatabase.SaveAssets();
                    var savedCleared = File.ReadAllText(assetPath);
                    Assert.Contains("m_PrefabRegularEnvironment: {fileID: 0}", savedCleared);
                    Assert.Contains("m_PrefabUIEnvironment: {fileID: 0}", savedCleared);

                    // Unity Remote config properties (EditorUserSettings-backed, null normalizes to "").
                    EditorSettings.unityRemoteDevice = "Any iOS Device";
                    EditorSettings.unityRemoteCompression = "PNG";
                    EditorSettings.unityRemoteResolution = "Normal";
                    EditorSettings.unityRemoteJoystickSource = "Local";
                    Assert.Equal("Any iOS Device", EditorSettings.unityRemoteDevice);
                    Assert.Equal("PNG", EditorSettings.unityRemoteCompression);
                    Assert.Equal("Normal", EditorSettings.unityRemoteResolution);
                    Assert.Equal("Local", EditorSettings.unityRemoteJoystickSource);
                    EditorSettings.unityRemoteDevice = null;
                    Assert.Equal("", EditorSettings.unityRemoteDevice);

                    // externalVersionControl delegates to VersionControlSettings.mode (persists when
                    // VersionControlSettings.asset exists, or reports loudly when missing).
                    var vcsLogs = new CaptureLogs();
                    Debug.unityLogger.logHandler = vcsLogs;
                    int vcsMissingBefore = StubHits("UnityEditor.VersionControlSettings.mode");
#pragma warning disable CS0618
                    Assert.Equal("Visible Meta Files", EditorSettings.externalVersionControl);
                    EditorSettings.externalVersionControl = "Hidden Meta Files";
                    Assert.Equal("Hidden Meta Files", EditorSettings.externalVersionControl);
#pragma warning restore CS0618
                    Assert.Equal("Hidden Meta Files", VersionControlSettings.mode);
                    Assert.Equal(vcsMissingBefore + 1, StubHits("UnityEditor.VersionControlSettings.mode"));
                    if (vcsMissingBefore == 0)
                        Assert.Contains(vcsLogs.Entries, e => e.Message.Contains("no readable VersionControlSettings.asset"));
                    Debug.unityLogger.logHandler = prevHandler;

                    // Unclamped integers & null string normalization.
                    EditorSettings.spritePackerPaddingPower = -5;
                    Assert.Equal(-5, EditorSettings.spritePackerPaddingPower);
                    EditorSettings.cacheServerDownloadBatchSize = -1;
                    Assert.Equal(-1, EditorSettings.cacheServerDownloadBatchSize);
                    Assert.Throws<ArgumentNullException>(() => EditorSettings.projectGenerationUserExtensions = null);
                    EditorSettings.Internal_ProjectGenerationUserExtensions = null;
                    Assert.Equal("", EditorSettings.Internal_ProjectGenerationUserExtensions);
                    Assert.Empty(EditorSettings.projectGenerationUserExtensions);
                    EditorSettings.cacheServerEndpoint = null;
                    EditorSettings.cacheServerNamespacePrefix = null;
                    Assert.Equal("", EditorSettings.cacheServerEndpoint);
                    Assert.Equal("", EditorSettings.cacheServerNamespacePrefix);

                    // Obsolete/fixed constants ignore writes.
#pragma warning disable CS0618
                    EditorSettings.webSecurityEmulationEnabled = true;
                    EditorSettings.webSecurityEmulationHostUrl = "http://ignored";
                    EditorSettings.enableCookiesInLightmapper = false;
                    EditorSettings.cachingShaderPreprocessor = false;
                    Assert.False(EditorSettings.webSecurityEmulationEnabled);
                    Assert.Equal("", EditorSettings.webSecurityEmulationHostUrl);
                    Assert.True(EditorSettings.enableCookiesInLightmapper);
                    Assert.True(EditorSettings.cachingShaderPreprocessor);
#pragma warning restore CS0618

                    // Edit mode SaveAssets persists changes to EditorSettings.asset.
                    EditorSettings.serializationMode = SerializationMode.ForceBinary;
                    AssetDatabase.SaveAssets();
                    var saved = File.ReadAllText(assetPath);
                    Assert.NotEqual(original, saved);
                    Assert.Contains("m_SerializationMode: 1", saved);
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                if (fakeScene != null) RemoveLoadedAsset(sceneGuid, sceneFileId, fakeScene);
                SetVcsSetMode(beforeVcsSetMode);
                ProjectInfo.ProjectPath = beforeProject;
                EditorSession.IsPlaying = beforePlaying;
                ResetEditorUserSettings();
                SettingsAssets.Reset();
                Directory.Delete(project, true);
            }
        }

        [Fact]
        public void EditorSettingsMissingAssetAndUnmeasuredReleaseReportLoudly()
        {
            var emptyDir = Path.Combine(Path.GetTempPath(), "unbound-editor-settings-empty-" + Guid.NewGuid().ToString("N"));
            var populatedDir = Path.Combine(Path.GetTempPath(), "unbound-editor-settings-unmeas-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(emptyDir);
            Directory.CreateDirectory(Path.Combine(populatedDir, "ProjectSettings"));
            var assetPath = Path.Combine(populatedDir, "ProjectSettings", "EditorSettings.asset");
            File.Copy(
                Path.Combine(Repo(), "tests", "projects", "editorsettings", "ProjectSettings", "EditorSettings.asset"),
                assetPath);

            var beforeProject = ProjectInfo.ProjectPath;
            bool beforePlaying = EditorSession.IsPlaying;
            var prevHandler = Debug.unityLogger.logHandler;
            var logs = new CaptureLogs();
            Debug.unityLogger.logHandler = logs;
            try
            {
                // Missing EditorSettings.asset: writes report loudly through Stubs.Ignored.
                ProjectInfo.ProjectPath = emptyDir;
                EditorSession.IsPlaying = false;
                SettingsAssets.Reset();
                int serHits = StubHits("UnityEditor.EditorSettings.m_SerializationMode");
                int prefabHits = StubHits("UnityEditor.EditorSettings.prefabRegularEnvironment");
                int packerHits = StubHits("UnityEditor.EditorSettings.m_SpritePackerMode");
                EditorSettings.serializationMode = SerializationMode.ForceBinary;
                EditorSettings.prefabRegularEnvironment = null;
                EditorSettings.spritePackerMode = SpritePackerMode.SpriteAtlasV2;
                Assert.Equal(serHits + 1, StubHits("UnityEditor.EditorSettings.m_SerializationMode"));
                Assert.Equal(prefabHits + 1, StubHits("UnityEditor.EditorSettings.prefabRegularEnvironment"));
                Assert.Equal(packerHits + 1, StubHits("UnityEditor.EditorSettings.m_SpritePackerMode"));
                if (serHits == 0)
                    Assert.Contains(logs.Entries, e => e.Message.Contains("m_SerializationMode"));
                if (prefabHits == 0)
                    Assert.Contains(logs.Entries, e => e.Message.Contains("prefabRegularEnvironment"));
                if (packerHits == 0)
                    Assert.Contains(logs.Entries, e => e.Message.Contains("m_SpritePackerMode"));

                // Unmeasured release family (6000.3): ETC offsets are not applied on either getters or
                // setters, and preset helpers report Stubs.NotImplemented without mutating the file.
                ProjectInfo.ProjectPath = populatedDir;
                SettingsAssets.Reset();
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    int fastHits = StubHits("UnityEditor.EditorSettings.etcTextureFastCompressor");
                    int normHits = StubHits("UnityEditor.EditorSettings.etcTextureNormalCompressor");
                    int bestHits = StubHits("UnityEditor.EditorSettings.etcTextureBestCompressor");
                    int legacyHits = StubHits("UnityEditor.EditorSettings.SetEtcTextureCompressorLegacyBehavior");
                    int defaultHits = StubHits("UnityEditor.EditorSettings.SetEtcTextureCompressorDefaultBehavior");

                    // Raw YAML values in tests/projects/editorsettings/ProjectSettings/EditorSettings.asset are 0, 1, 3.
                    Assert.Equal(0, EditorSettings.etcTextureFastCompressor);
                    Assert.Equal(1, EditorSettings.etcTextureNormalCompressor);
                    Assert.Equal(3, EditorSettings.etcTextureBestCompressor);
                    Assert.Equal(fastHits + 1, StubHits("UnityEditor.EditorSettings.etcTextureFastCompressor"));
                    Assert.Equal(normHits + 1, StubHits("UnityEditor.EditorSettings.etcTextureNormalCompressor"));
                    Assert.Equal(bestHits + 1, StubHits("UnityEditor.EditorSettings.etcTextureBestCompressor"));

                    EditorSettings.SetEtcTextureCompressorLegacyBehavior();
                    EditorSettings.SetEtcTextureCompressorDefaultBehavior();
                    Assert.Equal(legacyHits + 1, StubHits("UnityEditor.EditorSettings.SetEtcTextureCompressorLegacyBehavior"));
                    Assert.Equal(defaultHits + 1, StubHits("UnityEditor.EditorSettings.SetEtcTextureCompressorDefaultBehavior"));
                    Assert.Equal(0, EditorSettings.etcTextureFastCompressor);
                    Assert.Equal(1, EditorSettings.etcTextureNormalCompressor);
                    Assert.Equal(3, EditorSettings.etcTextureBestCompressor);
                    if (legacyHits == 0)
                        Assert.Contains(logs.Entries, e => e.Message.Contains("SetEtcTextureCompressorLegacyBehavior"));

                    // Unmeasured setters emit Stubs.Ignored and write raw values (no +1/+1/+3 offsets).
                    int fastBeforeSet = StubHits("UnityEditor.EditorSettings.etcTextureFastCompressor");
                    int normBeforeSet = StubHits("UnityEditor.EditorSettings.etcTextureNormalCompressor");
                    int bestBeforeSet = StubHits("UnityEditor.EditorSettings.etcTextureBestCompressor");
                    EditorSettings.etcTextureFastCompressor = 2;
                    EditorSettings.etcTextureNormalCompressor = 3;
                    EditorSettings.etcTextureBestCompressor = 4;
                    Assert.Equal(fastBeforeSet + 1, StubHits("UnityEditor.EditorSettings.etcTextureFastCompressor"));
                    Assert.Equal(normBeforeSet + 1, StubHits("UnityEditor.EditorSettings.etcTextureNormalCompressor"));
                    Assert.Equal(bestBeforeSet + 1, StubHits("UnityEditor.EditorSettings.etcTextureBestCompressor"));
                    var body = SettingsAssets.ReadBody("EditorSettings");
                    Assert.Equal("2", body.Get("m_EtcTextureFastCompressor").Text);
                    Assert.Equal("3", body.Get("m_EtcTextureNormalCompressor").Text);
                    Assert.Equal("4", body.Get("m_EtcTextureBestCompressor").Text);
                    Assert.Equal(2, EditorSettings.etcTextureFastCompressor);
                    Assert.Equal(3, EditorSettings.etcTextureNormalCompressor);
                    Assert.Equal(4, EditorSettings.etcTextureBestCompressor);
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = prevHandler;
                ProjectInfo.ProjectPath = beforeProject;
                EditorSession.IsPlaying = beforePlaying;
                SettingsAssets.Reset();
                Directory.Delete(emptyDir, true);
                Directory.Delete(populatedDir, true);
            }
        }

        [Fact]
        public void FileOpenInfoDefaultsAndAssignmentsMatchEditor()
        {
            var info = new FileOpenInfo();
            Assert.Equal("", info.FilePath);
            Assert.Equal(1, info.LineNumber);
            info.FilePath = "Assets/A.cs";
            info.LineNumber = 42;
            Assert.Equal("Assets/A.cs", info.FilePath);
            Assert.Equal(42, info.LineNumber);
            info.FilePath = null;
            info.LineNumber = -1;
            Assert.Null(info.FilePath);
            Assert.Equal(-1, info.LineNumber);
        }
    }
}
