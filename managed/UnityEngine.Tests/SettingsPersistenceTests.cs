using System;
using System.Collections.Generic;
using System.IO;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using Xunit;
using Object = UnityEngine.Object;

namespace UnityEngine.Tests
{
    [Collection("Serial")]
    public sealed class SettingsPersistenceTests
    {
        sealed class CaptureLogs : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args)
                => Entries.Add((logType, args == null || args.Length == 0 ? format : string.Format(format, args)));
            public void LogException(Exception exception, Object context)
                => Entries.Add((LogType.Exception, exception.Message));
        }

        static string Repo()
        {
            var dir = AppContext.BaseDirectory;
            while (dir != null && !File.Exists(Path.Combine(dir, "Cargo.toml")))
                dir = Path.GetDirectoryName(dir);
            return dir ?? throw new InvalidOperationException("Could not locate repo root.");
        }

        static string CreateProjectCopy()
        {
            var root = Path.Combine(Path.GetTempPath(), "unbound-settings-persist-" + Guid.NewGuid().ToString("N"));
            var ps = Path.Combine(root, "ProjectSettings");
            Directory.CreateDirectory(ps);
            var src = Path.Combine(Repo(), "tests", "projects", "scenesave", "ProjectSettings");
            foreach (var name in new[] { "VersionControlSettings.asset", "EditorSettings.asset", "ProjectSettings.asset" })
                File.Copy(Path.Combine(src, name), Path.Combine(ps, name));
            return root;
        }

        [Fact]
        public void VersionControlEditorAndPlayerSettingsPersistInEditModeAndFollowPlayModeRules()
        {
            using var pin = TestRelease.Pin(TestRelease.Measured);
            var root = CreateProjectCopy();
            var beforeProject = ProjectInfo.ProjectPath;
            bool beforePlaying = EditorSession.IsPlaying;
            try
            {
                ProjectInfo.ProjectPath = root;
                EditorSession.IsPlaying = false;
                SettingsAssets.Reset();

                var vcsPath = Path.Combine(root, "ProjectSettings", "VersionControlSettings.asset");
                var esPath = Path.Combine(root, "ProjectSettings", "EditorSettings.asset");
                var psPath = Path.Combine(root, "ProjectSettings", "ProjectSettings.asset");

                // 1. VersionControlSettings.mode validation and Edit-mode persistence
                Assert.Equal("Visible Meta Files", VersionControlSettings.mode);
                foreach (var bad in new[] { null, "", "Generic", "Auto detect", "NoSuchMode", "hidden meta files", "PlasticSCM" })
                {
                    VersionControlSettings.mode = bad;
                    Assert.Equal("Visible Meta Files", VersionControlSettings.mode);
                }
                Assert.Empty(SettingsAssets.Unsaved());

                VersionControlSettings.mode = "Hidden Meta Files";
                Assert.Equal("Hidden Meta Files", VersionControlSettings.mode);
                Assert.Contains("m_Mode: Visible Meta Files", File.ReadAllText(vcsPath));
                AssetDatabase.SaveAssets();
                Assert.Contains("m_Mode: Hidden Meta Files", File.ReadAllText(vcsPath));

#pragma warning disable CS0618
                EditorSettings.externalVersionControl = "Perforce";
                Assert.Equal("Perforce", VersionControlSettings.mode);
                Assert.Equal("Perforce", EditorSettings.externalVersionControl);
                Assert.Throws<NotSupportedException>(() => AssetDatabase.SaveAssets());
                EditorSettings.externalVersionControl = "Visible Meta Files";
                Assert.Equal("Visible Meta Files", VersionControlSettings.mode);
#pragma warning restore CS0618
                AssetDatabase.SaveAssets();
                Assert.Contains("m_Mode: Visible Meta Files", File.ReadAllText(vcsPath));

                var vcsSo = new SerializedObject(AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/VersionControlSettings.asset")[0]);
                vcsSo.FindProperty("m_Mode").stringValue = "Hidden Meta Files";
                Assert.True(vcsSo.ApplyModifiedProperties());
                Assert.Equal("Hidden Meta Files", VersionControlSettings.mode);
                AssetDatabase.SaveAssets();
                Assert.Contains("m_Mode: Hidden Meta Files", File.ReadAllText(vcsPath));
                VersionControlSettings.mode = "Visible Meta Files";
                AssetDatabase.SaveAssets();

                // 2. EditorSettings unified enterPlayModeOptionsEnabled + cached fields persistence
                Assert.False(EditorSettings.enterPlayModeOptionsEnabled);
                Assert.Equal(EnterPlayModeOptions.None, EditorSettings.enterPlayModeOptions);
                Assert.True(EditorSettings.forceAssetUnloadAndGCOnSceneLoad);
                Assert.False(EditorSettings.inspectorUseIMGUIDefaultInspector);

                EditorSettings.enterPlayModeOptionsEnabled = true;
                Assert.True(EditorSettings.enterPlayModeOptionsEnabled);
                Assert.Equal(EnterPlayModeOptions.DisableDomainReload | EnterPlayModeOptions.DisableSceneReload, EditorSettings.enterPlayModeOptions);

                EditorSettings.enterPlayModeOptionsEnabled = false;
                Assert.False(EditorSettings.enterPlayModeOptionsEnabled);
                Assert.Equal(EnterPlayModeOptions.None, EditorSettings.enterPlayModeOptions);

                EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.DisableDomainReload;
                Assert.True(EditorSettings.enterPlayModeOptionsEnabled);
                EditorSettings.enterPlayModeOptionsEnabled = true;
                Assert.Equal(EnterPlayModeOptions.DisableDomainReload, EditorSettings.enterPlayModeOptions);

                EditorSettings.forceAssetUnloadAndGCOnSceneLoad = false;
                EditorSettings.inspectorUseIMGUIDefaultInspector = true;
                AssetDatabase.SaveAssets();
                var savedEs = File.ReadAllText(esPath);
                Assert.Contains("m_EnterPlayModeOptionsEnabled: 1", savedEs);
                Assert.Contains("m_EnterPlayModeOptions: 1", savedEs);
                Assert.Contains("m_ForceAssetUnloadAndGCOnSceneLoad: 0", savedEs);
                Assert.Contains("m_InspectorUseIMGUIDefaultInspector: 1", savedEs);

                var esSo = new SerializedObject(AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/EditorSettings.asset")[0]);
                esSo.FindProperty("m_EnterPlayModeOptionsEnabled").boolValue = false;
                esSo.FindProperty("m_EnterPlayModeOptions").intValue = (int)EnterPlayModeOptions.DisableSceneReload;
                Assert.True(esSo.ApplyModifiedProperties());
                Assert.True(EditorSettings.enterPlayModeOptionsEnabled);
                Assert.Equal(EnterPlayModeOptions.DisableSceneReload, EditorSettings.enterPlayModeOptions);
                AssetDatabase.SaveAssets();

                // 3. PlayerSettings properties + Application.runInBackground persistence
                Assert.False(PlayerSettings.runInBackground);
                Assert.False(Application.runInBackground);
                Assert.Equal(1920, PlayerSettings.defaultScreenWidth);
                Assert.Equal(1080, PlayerSettings.defaultScreenHeight);
                Assert.False(PlayerSettings.allowUnsafeCode);
                Assert.True(PlayerSettings.stripEngineCode);

                PlayerSettings.runInBackground = true;
                Assert.True(Application.runInBackground);
                PlayerSettings.defaultScreenWidth = -10;
                PlayerSettings.defaultScreenHeight = 0;
                Assert.Equal(-10, PlayerSettings.defaultScreenWidth);
                Assert.Equal(0, PlayerSettings.defaultScreenHeight);
                PlayerSettings.defaultScreenWidth = 1280;
                PlayerSettings.defaultScreenHeight = 720;
                PlayerSettings.allowUnsafeCode = true;
                PlayerSettings.stripEngineCode = false;
                AssetDatabase.SaveAssets();
                var savedPs = File.ReadAllText(psPath);
                Assert.Contains("runInBackground: 1", savedPs);
                Assert.Contains("defaultScreenWidth: 1280", savedPs);
                Assert.Contains("defaultScreenHeight: 720", savedPs);
                Assert.Contains("allowUnsafeCode: 1", savedPs);
                Assert.Contains("stripEngineCode: 0", savedPs);

                var psSo = new SerializedObject(AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/ProjectSettings.asset")[0]);
                psSo.FindProperty("runInBackground").boolValue = false;
                psSo.FindProperty("defaultScreenWidth").intValue = 800;
                Assert.True(psSo.ApplyModifiedProperties());
                Assert.False(PlayerSettings.runInBackground);
                Assert.False(Application.runInBackground);
                Assert.Equal(800, PlayerSettings.defaultScreenWidth);
                AssetDatabase.SaveAssets();

                Application.runInBackground = true;
                Assert.True(PlayerSettings.runInBackground);
                AssetDatabase.SaveAssets();
                Assert.Contains("runInBackground: 1", File.ReadAllText(psPath));

                // 4. Play mode: SaveAssets & quit while playing write nothing; exiting Play mode
                // writes VersionControlSettings and EditorSettings, NOT ProjectSettings.
                EditorSession.IsPlaying = true;
                var vcsBeforePlay = File.ReadAllText(vcsPath);
                var esBeforePlay = File.ReadAllText(esPath);
                var psBeforePlay = File.ReadAllText(psPath);

                VersionControlSettings.mode = "Hidden Meta Files";
                EditorSettings.forceAssetUnloadAndGCOnSceneLoad = true;
                PlayerSettings.defaultScreenWidth = 640;
                PlayerSettings.runInBackground = false;
                AssetDatabase.SaveAssets();
                SettingsAssets.SaveOnQuit();
                Assert.Equal(vcsBeforePlay, File.ReadAllText(vcsPath));
                Assert.Equal(esBeforePlay, File.ReadAllText(esPath));
                Assert.Equal(psBeforePlay, File.ReadAllText(psPath));

                EditorSession.IsPlaying = false;
                SettingsAssets.RevertPlayModeEdits();
                Assert.Equal(800, PlayerSettings.defaultScreenWidth);
                Assert.True(PlayerSettings.runInBackground);
                SettingsAssets.SaveOnQuit();
                Assert.Contains("m_Mode: Hidden Meta Files", File.ReadAllText(vcsPath));
                Assert.Contains("m_ForceAssetUnloadAndGCOnSceneLoad: 1", File.ReadAllText(esPath));
                Assert.Equal(psBeforePlay, File.ReadAllText(psPath));
            }
            finally
            {
                ProjectInfo.ProjectPath = beforeProject;
                EditorSession.IsPlaying = beforePlaying;
                SettingsAssets.Reset();
                Directory.Delete(root, true);
            }
        }

        [Fact]
        public void MissingSettingsAssetsAndUnmeasuredReleaseKeepLoudNoticesAndFallbacks()
        {
            var emptyDir = Path.Combine(Path.GetTempPath(), "unbound-settings-empty-" + Guid.NewGuid().ToString("N"));
            var populatedDir = CreateProjectCopy();
            Directory.CreateDirectory(emptyDir);
            var beforeProject = ProjectInfo.ProjectPath;
            bool beforePlaying = EditorSession.IsPlaying;
            var prevHandler = Debug.unityLogger.logHandler;
            var logs = new CaptureLogs();
            Debug.unityLogger.logHandler = logs;
            try
            {
                using (TestRelease.Pin(TestRelease.Measured))
                {
                    ProjectInfo.ProjectPath = emptyDir;
                    EditorSession.IsPlaying = false;
                    SettingsAssets.Reset();

                    string[] keys =
                    {
                        "UnityEditor.VersionControlSettings.mode",
                        "UnityEditor.EditorSettings.m_EnterPlayModeOptions",
                        "UnityEditor.EditorSettings.m_ForceAssetUnloadAndGCOnSceneLoad",
                        "UnityEditor.EditorSettings.m_InspectorUseIMGUIDefaultInspector",
                        "UnityEditor.PlayerSettings.runInBackground",
                        "UnityEditor.PlayerSettings.defaultScreenWidth",
                        "UnityEditor.PlayerSettings.defaultScreenHeight",
                        "UnityEditor.PlayerSettings.allowUnsafeCode",
                        "UnityEditor.PlayerSettings.stripEngineCode",
                    };
                    foreach (var k in keys) Stubs.Forget(k);

                    VersionControlSettings.mode = "Hidden Meta Files";
                    Assert.Equal("Hidden Meta Files", VersionControlSettings.mode);
                    EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.DisableDomainReload;
                    Assert.Equal(EnterPlayModeOptions.DisableDomainReload, EditorSettings.enterPlayModeOptions);
                    EditorSettings.forceAssetUnloadAndGCOnSceneLoad = false;
                    Assert.False(EditorSettings.forceAssetUnloadAndGCOnSceneLoad);
                    EditorSettings.inspectorUseIMGUIDefaultInspector = true;
                    Assert.True(EditorSettings.inspectorUseIMGUIDefaultInspector);
                    PlayerSettings.runInBackground = false;
                    Assert.False(PlayerSettings.runInBackground);
                    PlayerSettings.defaultScreenWidth = 1000;
                    Assert.Equal(1000, PlayerSettings.defaultScreenWidth);
                    PlayerSettings.defaultScreenHeight = 500;
                    Assert.Equal(500, PlayerSettings.defaultScreenHeight);
                    PlayerSettings.allowUnsafeCode = true;
                    Assert.True(PlayerSettings.allowUnsafeCode);
                    PlayerSettings.stripEngineCode = true;
                    Assert.True(PlayerSettings.stripEngineCode);

                    foreach (var k in keys)
                        Assert.Contains(logs.Entries, e => e.Message.Contains(k, StringComparison.Ordinal));
                }

                // Unmeasured release: VersionControlSettings.mode logs setter notice, does not write files,
                // and EditorSettings.enterPlayModeOptionsEnabled stays independent from enterPlayModeOptions.
                using (TestRelease.Pin(TestRelease.Unmeasured))
                {
                    ProjectInfo.ProjectPath = populatedDir;
                    EditorSession.IsPlaying = false;
                    SettingsAssets.Reset();
                    logs.Entries.Clear();
                    Stubs.Forget("UnityEditor.VersionControlSettings.mode setter");

                    var vcsPath = Path.Combine(populatedDir, "ProjectSettings", "VersionControlSettings.asset");
                    var psPath = Path.Combine(populatedDir, "ProjectSettings", "ProjectSettings.asset");
                    var vcsOrig = File.ReadAllText(vcsPath);
                    var psOrig = File.ReadAllText(psPath);

                    VersionControlSettings.mode = "Hidden Meta Files";
                    Assert.Contains(logs.Entries, e => e.Message.Contains("VersionControlSettings.mode setter", StringComparison.Ordinal));

                    EditorSettings.enterPlayModeOptionsEnabled = false;
                    EditorSettings.enterPlayModeOptions = EnterPlayModeOptions.DisableDomainReload;
                    Assert.False(EditorSettings.enterPlayModeOptionsEnabled);
                    Assert.Equal(EnterPlayModeOptions.DisableDomainReload, EditorSettings.enterPlayModeOptions);

                    PlayerSettings.defaultScreenWidth = 640;
                    Assert.Equal(640, PlayerSettings.defaultScreenWidth);
                    AssetDatabase.SaveAssets();
                    Assert.Equal(vcsOrig, File.ReadAllText(vcsPath));
                    Assert.Equal(psOrig, File.ReadAllText(psPath));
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
    }
}
