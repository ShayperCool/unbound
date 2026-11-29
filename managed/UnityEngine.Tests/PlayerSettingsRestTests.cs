using System;
using System.Collections.Generic;
using System.IO;
using Unbound.Runtime;
using UnityEditor;
using UnityEditor.Build;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>PlayerSettings and PlayerSettings.Android maps, scalars, stack trace types,
    /// batching, graphics jobs, and graphics APIs (Unity 6000.0.71f1,
    /// tests/projects/playersettingsrest).</summary>
    [Collection("Build target")]
    public sealed class PlayerSettingsRestTests : IDisposable
    {
        readonly string m_PrevProject = ProjectInfo.ProjectPath;
        readonly string m_PrevProjectRoot = ProjectInfo.ProjectRootPath;
        readonly string m_PrevCloudId = ProjectInfo.CloudProjectId;
        readonly BuildTargetGroup m_PrevGroup = EditorUserBuildSettingsInfo.ActiveGroup;
        readonly BuildTarget m_PrevTarget = EditorUserBuildSettingsInfo.ActiveBuildTarget;
        readonly bool m_PrevPlaying = EditorSession.IsPlaying;
        readonly StackTraceLogType[] m_PrevStackTraces = new StackTraceLogType[5];
        readonly List<string> m_TempDirs = new List<string>();

        public PlayerSettingsRestTests()
        {
            for (int i = 0; i < 5; i++)
                m_PrevStackTraces[i] = Application.GetStackTraceLogType((LogType)i);
        }

        public void Dispose()
        {
            ProjectInfo.ProjectPath = m_PrevProject;
            ProjectInfo.ProjectRootPath = m_PrevProjectRoot;
            ProjectInfo.CloudProjectId = m_PrevCloudId;
            EditorUserBuildSettingsInfo.ActiveGroup = m_PrevGroup;
            EditorUserBuildSettingsInfo.ActiveBuildTarget = m_PrevTarget;
            EditorSession.IsPlaying = m_PrevPlaying;
            for (int i = 0; i < 5; i++)
                Application.SetStackTraceLogType((LogType)i, m_PrevStackTraces[i]);
            SettingsAssets.Reset();
            ProjectSettingsText.Invalidate();
            foreach (var dir in m_TempDirs)
            {
                try { Directory.Delete(dir, true); } catch (IOException) { }
            }
        }

        static string Repo()
        {
            var dir = Directory.GetCurrentDirectory();
            while (!Directory.Exists(Path.Combine(dir, "tests", "projects"))) dir = Path.GetDirectoryName(dir);
            return dir;
        }

        string CreateProjectCopy(out string settingsPath)
        {
            var project = Path.Combine(Path.GetTempPath(), "unbound-ps-rest-" + Guid.NewGuid().ToString("N"));
            m_TempDirs.Add(project);
            Directory.CreateDirectory(Path.Combine(project, "ProjectSettings"));
            settingsPath = Path.Combine(project, "ProjectSettings", "ProjectSettings.asset");
            File.Copy(Path.Combine(Repo(), "tests", "projects", "playersettingsvalues", "ProjectSettings", "ProjectSettings.asset"), settingsPath);
            ProjectInfo.ProjectPath = project;
            SettingsAssets.Reset();
            ProjectSettingsText.Invalidate();
            return project;
        }

        sealed class CaptureLogs : ILogHandler
        {
            public readonly List<(LogType Type, string Message)> Entries = new List<(LogType, string)>();
            public void LogFormat(LogType logType, Object context, string format, params object[] args) =>
                Entries.Add((logType, args != null && args.Length > 0 ? string.Format(format, args) : format));
            public void LogException(Exception exception, Object context) =>
                Entries.Add((LogType.Exception, exception?.Message ?? ""));
        }

        static int StubHits(string member)
        {
            foreach (var hit in Stubs.HitReport())
                if (hit.Key == member) return hit.Value;
            return 0;
        }

        [Fact]
        public void PerPlatformMapsDefaultsValidationAndPersistence()
        {
            CreateProjectCopy(out var settingsPath);
            EditorSession.IsPlaying = false;
            using (TestRelease.Pin(TestRelease.Measured))
            {
                Assert.Equal(ScriptingImplementation.Mono2x, PlayerSettings.GetDefaultScriptingBackend(NamedBuildTarget.Standalone));
                Assert.Equal(ScriptingImplementation.IL2CPP, PlayerSettings.GetDefaultScriptingBackend(NamedBuildTarget.Android));
                Assert.Equal(ScriptingImplementation.IL2CPP, PlayerSettings.GetDefaultScriptingBackend(NamedBuildTarget.iOS));
                Assert.Equal(ScriptingImplementation.IL2CPP, PlayerSettings.GetDefaultScriptingBackend(NamedBuildTarget.WebGL));
                Assert.Equal(ScriptingImplementation.Mono2x, PlayerSettings.GetDefaultScriptingBackend(NamedBuildTarget.Server));
                Assert.Equal(ScriptingImplementation.Mono2x, PlayerSettings.GetDefaultScriptingBackend(NamedBuildTarget.Unknown));

                Assert.Equal(ManagedStrippingLevel.Disabled, PlayerSettings.GetManagedStrippingLevel(NamedBuildTarget.Standalone));
                Assert.Equal(ManagedStrippingLevel.Minimal, PlayerSettings.GetManagedStrippingLevel(NamedBuildTarget.Android));
                Assert.Equal(1, PlayerSettings.GetArchitecture(NamedBuildTarget.iOS));
                Assert.Equal(0, PlayerSettings.GetArchitecture(NamedBuildTarget.Standalone));
                Assert.True(PlayerSettings.GetMobileMTRendering(NamedBuildTarget.Android));
                Assert.True(PlayerSettings.GetMobileMTRendering(NamedBuildTarget.iOS));
                Assert.False(PlayerSettings.GetMobileMTRendering(NamedBuildTarget.Standalone));

                // Unknown target: getters return defaults; all 8 setters throw ArgumentException.
                Assert.Equal(ScriptingImplementation.Mono2x, PlayerSettings.GetScriptingBackend(NamedBuildTarget.Unknown));
                Assert.Equal(ApiCompatibilityLevel.NET_Standard_2_0, PlayerSettings.GetApiCompatibilityLevel(NamedBuildTarget.Unknown));
                Assert.Equal(Il2CppCompilerConfiguration.Release, PlayerSettings.GetIl2CppCompilerConfiguration(NamedBuildTarget.Unknown));
                Assert.Equal(Il2CppCodeGeneration.OptimizeSpeed, PlayerSettings.GetIl2CppCodeGeneration(NamedBuildTarget.Unknown));
                Assert.Equal(Il2CppStacktraceInformation.MethodOnly, PlayerSettings.GetIl2CppStacktraceInformation(NamedBuildTarget.Unknown));
                Assert.Equal(ManagedStrippingLevel.Disabled, PlayerSettings.GetManagedStrippingLevel(NamedBuildTarget.Unknown));
                Assert.Equal(0, PlayerSettings.GetArchitecture(NamedBuildTarget.Unknown));
                Assert.False(PlayerSettings.GetMobileMTRendering(NamedBuildTarget.Unknown));

                Assert.Throws<ArgumentException>(() => PlayerSettings.SetScriptingBackend(NamedBuildTarget.Unknown, ScriptingImplementation.IL2CPP));
                Assert.Throws<ArgumentException>(() => PlayerSettings.SetApiCompatibilityLevel(NamedBuildTarget.Unknown, ApiCompatibilityLevel.NET_Unity_4_8));
                Assert.Throws<ArgumentException>(() => PlayerSettings.SetIl2CppCompilerConfiguration(NamedBuildTarget.Unknown, Il2CppCompilerConfiguration.Debug));
                Assert.Throws<ArgumentException>(() => PlayerSettings.SetIl2CppCodeGeneration(NamedBuildTarget.Unknown, Il2CppCodeGeneration.OptimizeSize));
                Assert.Throws<ArgumentException>(() => PlayerSettings.SetIl2CppStacktraceInformation(NamedBuildTarget.Unknown, Il2CppStacktraceInformation.MethodFileLineNumber));
                Assert.Throws<ArgumentException>(() => PlayerSettings.SetManagedStrippingLevel(NamedBuildTarget.Unknown, ManagedStrippingLevel.Low));
                Assert.Throws<ArgumentException>(() => PlayerSettings.SetArchitecture(NamedBuildTarget.Unknown, 1));
                Assert.Throws<ArgumentException>(() => PlayerSettings.SetMobileMTRendering(NamedBuildTarget.Unknown, true));

                // WebGL MethodFileLineNumber logs Unity's warning and falls back to MethodOnly.
                var prevLog = Debug.unityLogger.logHandler;
                var capture = new CaptureLogs();
                Debug.unityLogger.logHandler = capture;
                try
                {
                    PlayerSettings.SetIl2CppStacktraceInformation(NamedBuildTarget.WebGL, Il2CppStacktraceInformation.MethodFileLineNumber);
                }
                finally
                {
                    Debug.unityLogger.logHandler = prevLog;
                }
                Assert.Equal(Il2CppStacktraceInformation.MethodOnly, PlayerSettings.GetIl2CppStacktraceInformation(NamedBuildTarget.WebGL));
                Assert.Contains(capture.Entries, e => e.Type == LogType.Warning && e.Message.Contains("WebGL"));

                // ManagedStrippingLevel fallback follows the target's active scripting backend.
                PlayerSettings.SetScriptingBackend(NamedBuildTarget.Standalone, ScriptingImplementation.IL2CPP);
                Assert.Equal(ManagedStrippingLevel.Minimal, PlayerSettings.GetManagedStrippingLevel(NamedBuildTarget.Standalone));
                PlayerSettings.SetScriptingBackend(NamedBuildTarget.Android, ScriptingImplementation.Mono2x);
                Assert.Equal(ManagedStrippingLevel.Disabled, PlayerSettings.GetManagedStrippingLevel(NamedBuildTarget.Android));
                PlayerSettings.SetScriptingBackend(NamedBuildTarget.Android, ScriptingImplementation.IL2CPP);

                // Mutations persist to YAML on Edit-mode SaveAssets.
                PlayerSettings.SetApiCompatibilityLevel(NamedBuildTarget.Standalone, ApiCompatibilityLevel.NET_Unity_4_8);
                PlayerSettings.SetIl2CppCompilerConfiguration(NamedBuildTarget.Standalone, Il2CppCompilerConfiguration.Master);
                PlayerSettings.SetIl2CppCodeGeneration(NamedBuildTarget.Standalone, Il2CppCodeGeneration.OptimizeSize);
                PlayerSettings.SetIl2CppStacktraceInformation(NamedBuildTarget.Standalone, Il2CppStacktraceInformation.MethodFileLineNumber);
                PlayerSettings.SetManagedStrippingLevel(NamedBuildTarget.Standalone, ManagedStrippingLevel.High);
                PlayerSettings.SetArchitecture(NamedBuildTarget.Standalone, 2);
                PlayerSettings.SetMobileMTRendering(NamedBuildTarget.Android, false);

                AssetDatabase.SaveAssets();
                SettingsAssets.Reset();

                Assert.Equal(ScriptingImplementation.IL2CPP, PlayerSettings.GetScriptingBackend(NamedBuildTarget.Standalone));
                Assert.Equal(ApiCompatibilityLevel.NET_Unity_4_8, PlayerSettings.GetApiCompatibilityLevel(NamedBuildTarget.Standalone));
                Assert.Equal(Il2CppCompilerConfiguration.Master, PlayerSettings.GetIl2CppCompilerConfiguration(NamedBuildTarget.Standalone));
                Assert.Equal(Il2CppCodeGeneration.OptimizeSize, PlayerSettings.GetIl2CppCodeGeneration(NamedBuildTarget.Standalone));
                Assert.Equal(Il2CppStacktraceInformation.MethodFileLineNumber, PlayerSettings.GetIl2CppStacktraceInformation(NamedBuildTarget.Standalone));
                Assert.Equal(ManagedStrippingLevel.High, PlayerSettings.GetManagedStrippingLevel(NamedBuildTarget.Standalone));
                Assert.Equal(2, PlayerSettings.GetArchitecture(NamedBuildTarget.Standalone));
                Assert.False(PlayerSettings.GetMobileMTRendering(NamedBuildTarget.Android));
                Assert.Contains("Standalone: 1", File.ReadAllText(settingsPath));
            }
        }

        [Fact]
        public void ScalarsStackTraceBatchingJobsGraphicsApisAndAndroidPersistAndSync()
        {
            CreateProjectCopy(out var settingsPath);
            EditorSession.IsPlaying = false;
            EditorUserBuildSettingsInfo.ActiveGroup = BuildTargetGroup.Android;
            EditorUserBuildSettingsInfo.ActiveBuildTarget = BuildTarget.Android;
            using (TestRelease.Pin(TestRelease.Measured))
            {
                // StackTraceLogType syncs with Application and persists in m_StackTraceTypes.
                PlayerSettings.SetStackTraceLogType(LogType.Warning, StackTraceLogType.Full);
                PlayerSettings.SetStackTraceLogType(LogType.Log, StackTraceLogType.None);
                Assert.Equal(StackTraceLogType.Full, Application.GetStackTraceLogType(LogType.Warning));
                Assert.Equal(StackTraceLogType.None, Application.GetStackTraceLogType(LogType.Log));

                // Batching is keyed by BuildTargetGroup (all Standalone targets share one entry).
                Assert.False(PlayerSettings.GetStaticBatchingForPlatform(BuildTarget.WebGL));
                Assert.True(PlayerSettings.GetDynamicBatchingForPlatform(BuildTarget.WebGL));
                PlayerSettings.SetBatchingForPlatform(BuildTarget.StandaloneLinux64, 0, 1);
                Assert.False(PlayerSettings.GetStaticBatchingForPlatform(BuildTarget.StandaloneWindows64));
                Assert.False(PlayerSettings.GetStaticBatchingForPlatform(BuildTarget.StandaloneOSX));
                Assert.False(PlayerSettings.GetStaticBatchingForPlatform(BuildTarget.StandaloneLinux64));

                // Graphics jobs are keyed per BuildTarget; graphicsJobs follows activeBuildTarget.
                Assert.True(PlayerSettings.GetGraphicsJobsForPlatform(BuildTarget.StandaloneWindows64));
                Assert.False(PlayerSettings.GetGraphicsJobsForPlatform(BuildTarget.StandaloneOSX));
                Assert.False(PlayerSettings.graphicsJobs);
                PlayerSettings.graphicsJobs = true;
                Assert.True(PlayerSettings.GetGraphicsJobsForPlatform(BuildTarget.Android));
                Assert.False(PlayerSettings.GetGraphicsJobsForPlatform(BuildTarget.iOS));

                // Graphics APIs: disabling automatic preserves default list until explicitly replaced;
                // Graphics.minOpenGLESVersion reflects in-memory edits BEFORE and AFTER SaveAssets.
                Assert.True(PlayerSettings.GetUseDefaultGraphicsAPIs(BuildTarget.Android));
                Assert.Equal(OpenGLESVersion.OpenGLES30, Graphics.minOpenGLESVersion);
                Assert.Equal(new[] { GraphicsDeviceType.Vulkan, GraphicsDeviceType.OpenGLES3 }, PlayerSettings.GetGraphicsAPIs(BuildTarget.Android));
                PlayerSettings.SetUseDefaultGraphicsAPIs(BuildTarget.Android, false);
                Assert.False(PlayerSettings.GetUseDefaultGraphicsAPIs(BuildTarget.Android));
                Assert.Equal(new[] { GraphicsDeviceType.Vulkan, GraphicsDeviceType.OpenGLES3 }, PlayerSettings.GetGraphicsAPIs(BuildTarget.Android));
                PlayerSettings.SetGraphicsAPIs(BuildTarget.Android, new[] { GraphicsDeviceType.Vulkan });
                Assert.Equal(new[] { GraphicsDeviceType.Vulkan }, PlayerSettings.GetGraphicsAPIs(BuildTarget.Android));
                // Immediate in-memory sync before SaveAssets (also applies in Play mode).
                Assert.Equal(OpenGLESVersion.None, Graphics.minOpenGLESVersion);

                // Calling SetGraphicsAPIs while automatic is true: fresh entry clears m_Automatic,
                // existing m_Automatic=1 entry preserves m_Automatic=1 (measured in gfxApi.setWhileAuto).
                PlayerSettings.SetGraphicsAPIs(BuildTarget.StandaloneLinux64, new[] { GraphicsDeviceType.Vulkan });
                Assert.False(PlayerSettings.GetUseDefaultGraphicsAPIs(BuildTarget.StandaloneLinux64));
                Assert.Equal(new[] { GraphicsDeviceType.Vulkan }, PlayerSettings.GetGraphicsAPIs(BuildTarget.StandaloneLinux64));
                PlayerSettings.SetUseDefaultGraphicsAPIs(BuildTarget.Android, true);
                PlayerSettings.SetGraphicsAPIs(BuildTarget.Android, new[] { GraphicsDeviceType.OpenGLES3 });
                Assert.True(PlayerSettings.GetUseDefaultGraphicsAPIs(BuildTarget.Android));
                Assert.Equal(new[] { GraphicsDeviceType.Vulkan, GraphicsDeviceType.OpenGLES3 }, PlayerSettings.GetGraphicsAPIs(BuildTarget.Android));
                // Restore manual Vulkan list for the persistence & Graphics.minOpenGLESVersion checks below.
                PlayerSettings.SetUseDefaultGraphicsAPIs(BuildTarget.Android, false);
                PlayerSettings.SetGraphicsAPIs(BuildTarget.Android, new[] { GraphicsDeviceType.Vulkan });

                // displayResolutionDialog is session-only read/write (not serialized to YAML).
#pragma warning disable CS0618
                Assert.Equal(ResolutionDialogSetting.Disabled, PlayerSettings.displayResolutionDialog);
                PlayerSettings.displayResolutionDialog = ResolutionDialogSetting.Enabled;
                Assert.Equal(ResolutionDialogSetting.Enabled, PlayerSettings.displayResolutionDialog);
#pragma warning restore CS0618

                // Android settings including uint Flags All value, keystore path normalization (both ProjectPath and ProjectRootPath), and null normalization.
                Assert.Equal(23, PlayerSettings.Android.GetMinTargetAPILevel());
                PlayerSettings.Android.targetArchitectures = AndroidArchitecture.All;
                PlayerSettings.Android.applicationEntry = AndroidApplicationEntry.Activity | AndroidApplicationEntry.GameActivity;
                PlayerSettings.Android.keystoreName = Path.Combine(ProjectInfo.ProjectPath, "Keys", "release.keystore");
                Assert.Equal("Keys/release.keystore", PlayerSettings.Android.keystoreName);
                var fakeRoot = Path.Combine(Path.GetTempPath(), "unbound-ps-root-" + Guid.NewGuid().ToString("N"));
                ProjectInfo.ProjectRootPath = fakeRoot;
                PlayerSettings.Android.keystoreName = Path.Combine(fakeRoot, "Keys", "root.keystore");
                Assert.Equal("Keys/root.keystore", PlayerSettings.Android.keystoreName);
                ProjectInfo.ProjectRootPath = m_PrevProjectRoot;
                PlayerSettings.Android.keystoreName = "/tmp/unbound-external.keystore";
                Assert.Equal("/tmp/unbound-external.keystore", PlayerSettings.Android.keystoreName);
                PlayerSettings.Android.keystoreName = "a.keystore";
                PlayerSettings.Android.keystorePass = "secret";
                PlayerSettings.Android.keyaliasName = "alias";
                PlayerSettings.Android.keyaliasPass = "asecret";
                PlayerSettings.SetCloudProjectId("cloud-42");
                Assert.Equal("cloud-42", Application.cloudProjectId);
                PlayerSettings.MTRendering = false;
                PlayerSettings.insecureHttpOption = InsecureHttpOption.AlwaysAllowed;

                AssetDatabase.SaveAssets();
                Assert.Equal(OpenGLESVersion.None, Graphics.minOpenGLESVersion);

                SettingsAssets.Reset();
                Assert.Equal(OpenGLESVersion.None, Graphics.minOpenGLESVersion);
                Assert.Equal(StackTraceLogType.Full, PlayerSettings.GetStackTraceLogType(LogType.Warning));
                Assert.Equal(StackTraceLogType.None, PlayerSettings.GetStackTraceLogType(LogType.Log));
                Assert.Equal(AndroidArchitecture.All, PlayerSettings.Android.targetArchitectures);
                Assert.Equal(AndroidApplicationEntry.Activity | AndroidApplicationEntry.GameActivity, PlayerSettings.Android.applicationEntry);
                Assert.Equal("a.keystore", PlayerSettings.Android.keystoreName);
                Assert.Equal("alias", PlayerSettings.Android.keyaliasName);
                // Session-only secrets and displayResolutionDialog reset across sessions.
                Assert.Equal("", PlayerSettings.Android.keystorePass);
                Assert.Equal("", PlayerSettings.Android.keyaliasPass);
#pragma warning disable CS0618
                Assert.Equal(ResolutionDialogSetting.Disabled, PlayerSettings.displayResolutionDialog);
#pragma warning restore CS0618
                Assert.Equal("cloud-42", PlayerSettings.cloudProjectId);
                Assert.False(PlayerSettings.MTRendering);
                Assert.Equal(InsecureHttpOption.AlwaysAllowed, PlayerSettings.insecureHttpOption);
                Assert.Equal(new[] { GraphicsDeviceType.Vulkan }, PlayerSettings.GetGraphicsAPIs(BuildTarget.Android));
                Assert.Contains("m_BuildTargetGraphicsAPIs:", File.ReadAllText(settingsPath));

                // Startup sync applies saved non-default m_StackTraceTypes and cloudProjectId to Application.
                Application.SetStackTraceLogType(LogType.Warning, StackTraceLogType.ScriptOnly);
                Application.SetStackTraceLogType(LogType.Log, StackTraceLogType.ScriptOnly);
                ProjectInfo.CloudProjectId = "";
                PlayerSettings.SyncStackTraceTypesToApplication();
                Assert.Equal(StackTraceLogType.Full, Application.GetStackTraceLogType(LogType.Warning));
                Assert.Equal(StackTraceLogType.None, Application.GetStackTraceLogType(LogType.Log));
                Assert.Equal("cloud-42", Application.cloudProjectId);

                // SerializedObject.ApplyModifiedProperties syncs m_StackTraceTypes to Application,
                // updates ProjectSettingsText.Int (openGLRequireES32) immediately before SaveAssets(),
                // and signed -1 written to AndroidTargetArchitectures parses as AndroidArchitecture.All.
                PlayerSettings.Android.targetArchitectures = AndroidArchitecture.ARM64;
                PlayerSettings.SetUseDefaultGraphicsAPIs(BuildTarget.Android, true);
                Assert.Equal(OpenGLESVersion.OpenGLES30, Graphics.minOpenGLESVersion);
                var so = new SerializedObject(AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/ProjectSettings.asset")[0]);
                var stProp = so.FindProperty("m_StackTraceTypes");
                stProp.GetArrayElementAtIndex((int)LogType.Error).intValue = (int)StackTraceLogType.Full;
                so.FindProperty("AndroidTargetArchitectures").intValue = -1;
                so.FindProperty("openGLRequireES32").boolValue = true;
                Assert.True(so.ApplyModifiedProperties());
                Assert.Equal("-1", SettingsAssets.Value("ProjectSettings", "AndroidTargetArchitectures"));
                Assert.Equal(StackTraceLogType.Full, PlayerSettings.GetStackTraceLogType(LogType.Error));
                Assert.Equal(StackTraceLogType.Full, Application.GetStackTraceLogType(LogType.Error));
                Assert.Equal(AndroidArchitecture.All, PlayerSettings.Android.targetArchitectures);
                Assert.Equal(OpenGLESVersion.OpenGLES32, Graphics.minOpenGLESVersion);
            }
        }

        [Fact]
        public void MissingSettingsReportsIgnoredAndUnmeasuredReleaseWarnsOnDefaults()
        {
            var emptyDir = Path.Combine(Path.GetTempPath(), "unbound-ps-empty-" + Guid.NewGuid().ToString("N"));
            m_TempDirs.Add(emptyDir);
            Directory.CreateDirectory(emptyDir);
            ProjectInfo.ProjectPath = emptyDir;
            SettingsAssets.Reset();

            using (TestRelease.Pin(TestRelease.Measured))
            {
                int hitsBefore = StubHits("UnityEditor.PlayerSettings.MTRendering");
                PlayerSettings.MTRendering = false;
                Assert.Equal(hitsBefore + 1, StubHits("UnityEditor.PlayerSettings.MTRendering"));

                int mapHitsBefore = StubHits("UnityEditor.PlayerSettings.SetScriptingBackend");
                PlayerSettings.SetScriptingBackend(NamedBuildTarget.Android, ScriptingImplementation.Mono2x);
                Assert.Equal(mapHitsBefore + 1, StubHits("UnityEditor.PlayerSettings.SetScriptingBackend"));
            }

            CreateProjectCopy(out _);
            using (TestRelease.Pin(TestRelease.Unmeasured))
            {
                int defHits = StubHits("UnityEditor.PlayerSettings.GetDefaultScriptingBackend");
                Assert.Equal(ScriptingImplementation.IL2CPP, PlayerSettings.GetDefaultScriptingBackend(NamedBuildTarget.Android));
                Assert.Equal(defHits + 1, StubHits("UnityEditor.PlayerSettings.GetDefaultScriptingBackend"));

                int minHits = StubHits("UnityEditor.PlayerSettings.Android.GetMinTargetAPILevel");
                Assert.Equal(23, PlayerSettings.Android.GetMinTargetAPILevel());
                Assert.Equal(minHits + 1, StubHits("UnityEditor.PlayerSettings.Android.GetMinTargetAPILevel"));

                int useDefHits = StubHits("UnityEditor.PlayerSettings.SetUseDefaultGraphicsAPIs");
                PlayerSettings.SetUseDefaultGraphicsAPIs(BuildTarget.Android, false);
                Assert.Equal(useDefHits + 1, StubHits("UnityEditor.PlayerSettings.SetUseDefaultGraphicsAPIs"));

                // Explicitly set value on unmeasured release reads back from YAML without warning.
                PlayerSettings.SetScriptingBackend(NamedBuildTarget.Standalone, ScriptingImplementation.IL2CPP);
                int backendHits = StubHits("UnityEditor.PlayerSettings.GetScriptingBackend");
                Assert.Equal(ScriptingImplementation.IL2CPP, PlayerSettings.GetScriptingBackend(NamedBuildTarget.Standalone));
                Assert.Equal(backendHits, StubHits("UnityEditor.PlayerSettings.GetScriptingBackend"));
            }

            // Unmeasured platforms on 6000.0 emit Stubs.Ignored on fallback default reads and unmapped graphics target keys.
            CreateProjectCopy(out _);
            using (TestRelease.Pin(TestRelease.Measured))
            {
                int ps5BackendHits = StubHits("UnityEditor.PlayerSettings.GetDefaultScriptingBackend");
                Assert.Equal(ScriptingImplementation.IL2CPP, PlayerSettings.GetDefaultScriptingBackend(NamedBuildTarget.PS5));
                Assert.Equal(ps5BackendHits + 1, StubHits("UnityEditor.PlayerSettings.GetDefaultScriptingBackend"));

                int wsaApiHits = StubHits("UnityEditor.PlayerSettings.GetGraphicsAPIs");
                PlayerSettings.GetGraphicsAPIs(BuildTarget.WSAPlayer);
                Assert.True(StubHits("UnityEditor.PlayerSettings.GetGraphicsAPIs") > wsaApiHits);

                int tvJobsHits = StubHits("UnityEditor.PlayerSettings.GetGraphicsJobsForPlatform");
                PlayerSettings.GetGraphicsJobsForPlatform(BuildTarget.tvOS);
                Assert.True(StubHits("UnityEditor.PlayerSettings.GetGraphicsJobsForPlatform") > tvJobsHits);
            }
        }
    }
}
