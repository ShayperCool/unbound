using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.Build;
using UnityEngine;
using UnityEngine.Rendering;

namespace PlayerSettingsRestProbe
{
    public class PlayerSettingsRestBehaviour : MonoBehaviour
    {
        const string Variable = "PLAYER_SETTINGS_REST_OUT";
        readonly StringBuilder m_Out = new StringBuilder();

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
        static void Create()
        {
            if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
            new GameObject("probe").AddComponent<PlayerSettingsRestBehaviour>();
        }

        const BindingFlags AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

        static string Try(Func<string> f)
        {
            try { return f(); }
            catch (TargetInvocationException e) { return "EX:" + (e.InnerException ?? e).GetType().Name; }
            catch (Exception e) { return "EX:" + e.GetType().Name; }
        }

        void Put(string key, string value)
        {
            m_Out.Append("{\"k\":").Append(Json(key)).Append(",\"v\":").Append(Json(value)).Append("}\n");
        }

        static string Json(string text)
        {
            var sb = new StringBuilder("\"");
            foreach (char c in text ?? "<null>")
            {
                if (c == '"' || c == '\\') sb.Append('\\').Append(c);
                else if (c < ' ') sb.Append("\\u").Append(((int)c).ToString("x4"));
                else sb.Append(c);
            }
            return sb.Append('"').ToString();
        }

        string ScalarSnapshot()
        {
#pragma warning disable CS0618
            return string.Join("|", new[]
            {
                "mt=" + PlayerSettings.MTRendering,
                "gpuSkin=" + PlayerSettings.gpuSkinning,
                "stereo=" + PlayerSettings.stereoRenderingPath,
                "resDlg=" + PlayerSettings.displayResolutionDialog,
                "useHdr=" + PlayerSettings.useHDRDisplay,
                "allowHdr=" + PlayerSettings.allowHDRDisplaySupport,
                "supWarn=" + PlayerSettings.suppressCommonWarnings,
                "stripMesh=" + PlayerSettings.stripUnusedMeshComponents,
                "bakeCol=" + PlayerSettings.bakeCollisionMeshes,
                "http=" + PlayerSettings.insecureHttpOption,
                "mipStrip=" + PlayerSettings.mipStripping,
                "cloudId=" + PlayerSettings.cloudProjectId,
                "orient=" + PlayerSettings.defaultInterfaceOrientation,
                "crashApi=" + PlayerSettings.enableCrashReportAPI,
            });
#pragma warning restore CS0618
        }

        string AndroidSnapshot()
        {
            var minTarget = typeof(PlayerSettings.Android).GetMethod("GetMinTargetAPILevel", AnyStatic).Invoke(null, null);
            return string.Join("|", new[]
            {
                "arch=" + PlayerSettings.Android.targetArchitectures,
                "split=" + PlayerSettings.Android.splitApplicationBinary,
                "minTarget=" + minTarget,
                "entry=" + PlayerSettings.Android.applicationEntry,
                "armv9=" + PlayerSettings.Android.enableArmv9SecurityFeatures,
                "useKs=" + PlayerSettings.Android.useCustomKeystore,
                "ksName=" + (PlayerSettings.Android.keystoreName ?? "<null>"),
                "ksPass=" + (PlayerSettings.Android.keystorePass ?? "<null>"),
                "kaName=" + (PlayerSettings.Android.keyaliasName ?? "<null>"),
                "kaPass=" + (PlayerSettings.Android.keyaliasPass ?? "<null>"),
                "safeArea=" + PlayerSettings.Android.renderOutsideSafeArea,
                "fullscreen=" + PlayerSettings.Android.startInFullscreen,
                "sdCard=" + PlayerSettings.Android.forceSDCardPermission,
                "tv=" + PlayerSettings.Android.androidTVCompatibility,
                "minDbg=" + PlayerSettings.Android.minifyDebug,
                "minRel=" + PlayerSettings.Android.minifyRelease,
            });
        }

        void Start()
        {
            var dir = Environment.GetEnvironmentVariable(Variable);
            RecordAndroid();
            RecordPerPlatformMaps();
            RecordScalarsAndStackTrace();
            RecordBatchingJobsAndGraphicsApis();

            var beforeText = File.ReadAllText("ProjectSettings/ProjectSettings.asset");
            AssetDatabase.SaveAssets();
            var afterText = File.ReadAllText("ProjectSettings/ProjectSettings.asset");
            Put("playNoSave", (beforeText == afterText).ToString());

            m_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), m_Out.ToString());
            EditorApplication.Exit(0);
        }

        void RecordPerPlatformMaps()
        {
            var targets = new[]
            {
                NamedBuildTarget.Standalone,
                NamedBuildTarget.Android,
                NamedBuildTarget.iOS,
                NamedBuildTarget.WebGL,
                NamedBuildTarget.Server,
            };

            Put("map.defaults", string.Join(";", targets.Select(t =>
                t.TargetName + "=" +
                PlayerSettings.GetDefaultScriptingBackend(t) + "," +
                PlayerSettings.GetScriptingBackend(t) + "," +
                PlayerSettings.GetApiCompatibilityLevel(t) + "," +
                PlayerSettings.GetIl2CppCompilerConfiguration(t) + "," +
                PlayerSettings.GetIl2CppCodeGeneration(t) + "," +
                PlayerSettings.GetIl2CppStacktraceInformation(t) + "," +
                PlayerSettings.GetManagedStrippingLevel(t) + "," +
                PlayerSettings.GetArchitecture(t) + "," +
                PlayerSettings.GetMobileMTRendering(t))));

            Put("map.unknown", string.Join("|", new[]
            {
                "defBack=" + Try(() => PlayerSettings.GetDefaultScriptingBackend(NamedBuildTarget.Unknown).ToString()),
                "getBack=" + Try(() => PlayerSettings.GetScriptingBackend(NamedBuildTarget.Unknown).ToString()),
                "setBack=" + Try(() => { PlayerSettings.SetScriptingBackend(NamedBuildTarget.Unknown, ScriptingImplementation.IL2CPP); return "ok"; }),
                "getApi=" + Try(() => PlayerSettings.GetApiCompatibilityLevel(NamedBuildTarget.Unknown).ToString()),
                "setApi=" + Try(() => { PlayerSettings.SetApiCompatibilityLevel(NamedBuildTarget.Unknown, ApiCompatibilityLevel.NET_Unity_4_8); return "ok"; }),
                "getCfg=" + Try(() => PlayerSettings.GetIl2CppCompilerConfiguration(NamedBuildTarget.Unknown).ToString()),
                "setCfg=" + Try(() => { PlayerSettings.SetIl2CppCompilerConfiguration(NamedBuildTarget.Unknown, Il2CppCompilerConfiguration.Debug); return "ok"; }),
                "getGen=" + Try(() => PlayerSettings.GetIl2CppCodeGeneration(NamedBuildTarget.Unknown).ToString()),
                "setGen=" + Try(() => { PlayerSettings.SetIl2CppCodeGeneration(NamedBuildTarget.Unknown, Il2CppCodeGeneration.OptimizeSize); return "ok"; }),
                "getSt=" + Try(() => PlayerSettings.GetIl2CppStacktraceInformation(NamedBuildTarget.Unknown).ToString()),
                "setSt=" + Try(() => { PlayerSettings.SetIl2CppStacktraceInformation(NamedBuildTarget.Unknown, Il2CppStacktraceInformation.MethodFileLineNumber); return "ok"; }),
                "getStrip=" + Try(() => PlayerSettings.GetManagedStrippingLevel(NamedBuildTarget.Unknown).ToString()),
                "setStrip=" + Try(() => { PlayerSettings.SetManagedStrippingLevel(NamedBuildTarget.Unknown, ManagedStrippingLevel.Low); return "ok"; }),
                "getArch=" + Try(() => PlayerSettings.GetArchitecture(NamedBuildTarget.Unknown).ToString()),
                "setArch=" + Try(() => { PlayerSettings.SetArchitecture(NamedBuildTarget.Unknown, 1); return "ok"; }),
                "getMobMt=" + Try(() => PlayerSettings.GetMobileMTRendering(NamedBuildTarget.Unknown).ToString()),
                "setMobMt=" + Try(() => { PlayerSettings.SetMobileMTRendering(NamedBuildTarget.Unknown, true); return "ok"; }),
            }));

            PlayerSettings.SetScriptingBackend(NamedBuildTarget.Standalone, ScriptingImplementation.IL2CPP);
            PlayerSettings.SetScriptingBackend(NamedBuildTarget.Android, ScriptingImplementation.Mono2x);
            Put("map.stripFollowsBackend",
                PlayerSettings.GetManagedStrippingLevel(NamedBuildTarget.Standalone) + "|" +
                PlayerSettings.GetManagedStrippingLevel(NamedBuildTarget.Android));
            PlayerSettings.SetScriptingBackend(NamedBuildTarget.Android, ScriptingImplementation.IL2CPP);
            PlayerSettings.SetApiCompatibilityLevel(NamedBuildTarget.Standalone, ApiCompatibilityLevel.NET_Unity_4_8);
            PlayerSettings.SetApiCompatibilityLevel(NamedBuildTarget.Android, ApiCompatibilityLevel.NET_Standard);
            PlayerSettings.SetIl2CppCompilerConfiguration(NamedBuildTarget.Standalone, Il2CppCompilerConfiguration.Master);
            PlayerSettings.SetIl2CppCompilerConfiguration(NamedBuildTarget.Android, Il2CppCompilerConfiguration.Debug);
            PlayerSettings.SetIl2CppCompilerConfiguration(NamedBuildTarget.iOS, Il2CppCompilerConfiguration.Debug);
            Put("map.il2cppCfgIos", PlayerSettings.GetIl2CppCompilerConfiguration(NamedBuildTarget.iOS).ToString());
            PlayerSettings.SetIl2CppCodeGeneration(NamedBuildTarget.Standalone, Il2CppCodeGeneration.OptimizeSize);
            PlayerSettings.SetIl2CppCodeGeneration(NamedBuildTarget.Android, Il2CppCodeGeneration.OptimizeSize);
            PlayerSettings.SetIl2CppStacktraceInformation(NamedBuildTarget.Standalone, Il2CppStacktraceInformation.MethodFileLineNumber);
            PlayerSettings.SetIl2CppStacktraceInformation(NamedBuildTarget.WebGL, Il2CppStacktraceInformation.MethodFileLineNumber);
            PlayerSettings.SetManagedStrippingLevel(NamedBuildTarget.Standalone, ManagedStrippingLevel.High);
            PlayerSettings.SetManagedStrippingLevel(NamedBuildTarget.Android, ManagedStrippingLevel.Medium);
            PlayerSettings.SetArchitecture(NamedBuildTarget.Standalone, 2);
            PlayerSettings.SetArchitecture(NamedBuildTarget.iOS, 1);
            PlayerSettings.SetMobileMTRendering(NamedBuildTarget.Android, false);
            PlayerSettings.SetMobileMTRendering(NamedBuildTarget.iOS, false);

            Put("map.afterSet", string.Join(";", targets.Select(t =>
                t.TargetName + "=" +
                PlayerSettings.GetScriptingBackend(t) + "," +
                PlayerSettings.GetApiCompatibilityLevel(t) + "," +
                PlayerSettings.GetIl2CppCompilerConfiguration(t) + "," +
                PlayerSettings.GetIl2CppCodeGeneration(t) + "," +
                PlayerSettings.GetIl2CppStacktraceInformation(t) + "," +
                PlayerSettings.GetManagedStrippingLevel(t) + "," +
                PlayerSettings.GetArchitecture(t) + "," +
                PlayerSettings.GetMobileMTRendering(t))));

            // Obsolete BuildTargetGroup overloads match NamedBuildTarget
#pragma warning disable CS0618
            Put("map.groupOverloads", string.Join("|", new[]
            {
                PlayerSettings.GetScriptingBackend(BuildTargetGroup.Android).ToString(),
                PlayerSettings.GetApiCompatibilityLevel(BuildTargetGroup.Standalone).ToString(),
                PlayerSettings.GetIl2CppCompilerConfiguration(BuildTargetGroup.Standalone).ToString(),
                PlayerSettings.GetManagedStrippingLevel(BuildTargetGroup.Android).ToString(),
                PlayerSettings.GetArchitecture(BuildTargetGroup.iOS).ToString(),
                PlayerSettings.GetMobileMTRendering(BuildTargetGroup.Android).ToString(),
            }));
#pragma warning restore CS0618
        }

        void RecordScalarsAndStackTrace()
        {
            Put("scalar.project", ScalarSnapshot());

#pragma warning disable CS0618
            PlayerSettings.MTRendering = false;
            PlayerSettings.gpuSkinning = true;
            PlayerSettings.stereoRenderingPath = StereoRenderingPath.Instancing;
            PlayerSettings.displayResolutionDialog = ResolutionDialogSetting.Enabled;
            PlayerSettings.useHDRDisplay = true;
            PlayerSettings.allowHDRDisplaySupport = true;
            PlayerSettings.suppressCommonWarnings = false;
            PlayerSettings.stripUnusedMeshComponents = true;
            PlayerSettings.bakeCollisionMeshes = true;
            PlayerSettings.insecureHttpOption = InsecureHttpOption.AlwaysAllowed;
            PlayerSettings.mipStripping = true;
            typeof(PlayerSettings).GetMethod("SetCloudProjectId", AnyStatic).Invoke(null, new object[] { "proj-123" });
            PlayerSettings.defaultInterfaceOrientation = UIOrientation.LandscapeLeft;
            PlayerSettings.enableCrashReportAPI = true;
#pragma warning restore CS0618
            Put("scalar.afterSet", ScalarSnapshot());
            Put("scalar.cloudAppSync", PlayerSettings.cloudProjectId + "|" + (Application.cloudProjectId ?? "<null>"));

            var logTypes = new[] { LogType.Error, LogType.Assert, LogType.Warning, LogType.Log, LogType.Exception };
            Put("stacktrace.init", string.Join("|", logTypes.Select(lt => lt + "=" + PlayerSettings.GetStackTraceLogType(lt) + "/" + Application.GetStackTraceLogType(lt))));
            PlayerSettings.SetStackTraceLogType(LogType.Log, StackTraceLogType.None);
            PlayerSettings.SetStackTraceLogType(LogType.Warning, StackTraceLogType.Full);
            Put("stacktrace.afterSet", string.Join("|", logTypes.Select(lt => lt + "=" + PlayerSettings.GetStackTraceLogType(lt) + "/" + Application.GetStackTraceLogType(lt))));
        }

        void RecordBatchingJobsAndGraphicsApis()
        {
            var platforms = new[]
            {
                BuildTarget.StandaloneWindows64,
                BuildTarget.StandaloneOSX,
                BuildTarget.StandaloneLinux64,
                BuildTarget.Android,
                BuildTarget.iOS,
                BuildTarget.WebGL,
            };

            var getBatch = typeof(PlayerSettings).GetMethod("GetBatchingForPlatform", AnyStatic);
            var setBatch = typeof(PlayerSettings).GetMethod("SetBatchingForPlatform", AnyStatic);
            var getJobs = typeof(PlayerSettings).GetMethod("GetGraphicsJobsForPlatform", AnyStatic);
            var setJobs = typeof(PlayerSettings).GetMethod("SetGraphicsJobsForPlatform", AnyStatic);

            string ReadBatch(BuildTarget p)
            {
                var args = new object[] { p, 0, 0 };
                getBatch.Invoke(null, args);
                return p + ":" + args[1] + "," + args[2] + "/" + PlayerSettings.GetStaticBatchingForPlatform(p) + "," + PlayerSettings.GetDynamicBatchingForPlatform(p);
            }

            Put("batching.defaults", string.Join("|", platforms.Select(ReadBatch)));
            PlayerSettings.SetStaticBatchingForPlatform(BuildTarget.Android, false);
            PlayerSettings.SetDynamicBatchingForPlatform(BuildTarget.Android, true);
            setBatch.Invoke(null, new object[] { BuildTarget.StandaloneLinux64, 0, 1 });
            Put("batching.afterSet", string.Join("|", platforms.Select(ReadBatch)));

            Put("gfxJobs.defaults", string.Join("|", platforms.Select(p => p + "=" + getJobs.Invoke(null, new object[] { p }))));
            setJobs.Invoke(null, new object[] { BuildTarget.Android, true });
            setJobs.Invoke(null, new object[] { BuildTarget.StandaloneOSX, true });
            Put("gfxJobs.afterSet", string.Join("|", platforms.Select(p => p + "=" + getJobs.Invoke(null, new object[] { p }))));
            var active = EditorUserBuildSettings.activeBuildTarget;
            bool beforeJobs = PlayerSettings.graphicsJobs;
            bool beforeActiveJobs = (bool)getJobs.Invoke(null, new object[] { active });
            PlayerSettings.graphicsJobs = !beforeJobs;
            bool afterJobs = PlayerSettings.graphicsJobs;
            bool afterActiveJobs = (bool)getJobs.Invoke(null, new object[] { active });
            Put("gfxJobs.activeProp", (beforeJobs == beforeActiveJobs) + "|" + (afterJobs == !beforeJobs) + "|" + (afterJobs == afterActiveJobs));

            Put("gfxApi.defaults", string.Join("|", platforms.Select(p =>
                p + "=" + PlayerSettings.GetUseDefaultGraphicsAPIs(p) + ":" + string.Join(",", PlayerSettings.GetGraphicsAPIs(p)))));
            PlayerSettings.SetUseDefaultGraphicsAPIs(BuildTarget.Android, false);
            PlayerSettings.SetGraphicsAPIs(BuildTarget.Android, new[] { GraphicsDeviceType.OpenGLES3 });
            Put("gfxApi.afterManual",
                PlayerSettings.GetUseDefaultGraphicsAPIs(BuildTarget.Android) + ":" +
                string.Join(",", PlayerSettings.GetGraphicsAPIs(BuildTarget.Android)));
            PlayerSettings.SetUseDefaultGraphicsAPIs(BuildTarget.Android, true);
            Put("gfxApi.afterAuto",
                PlayerSettings.GetUseDefaultGraphicsAPIs(BuildTarget.Android) + ":" +
                string.Join(",", PlayerSettings.GetGraphicsAPIs(BuildTarget.Android)));

            // Calling SetGraphicsAPIs while automatic is true: fresh platform (StandaloneLinux64) vs
            // toggled-back-to-auto platform (Android).
            PlayerSettings.SetGraphicsAPIs(BuildTarget.StandaloneLinux64, new[] { GraphicsDeviceType.Vulkan });
            var linuxAfterSetWhileAuto = PlayerSettings.GetUseDefaultGraphicsAPIs(BuildTarget.StandaloneLinux64) + ":" +
                string.Join(",", PlayerSettings.GetGraphicsAPIs(BuildTarget.StandaloneLinux64));
            PlayerSettings.SetGraphicsAPIs(BuildTarget.Android, new[] { GraphicsDeviceType.OpenGLES3 });
            var androidAfterSetWhileAuto = PlayerSettings.GetUseDefaultGraphicsAPIs(BuildTarget.Android) + ":" +
                string.Join(",", PlayerSettings.GetGraphicsAPIs(BuildTarget.Android));
            Put("gfxApi.setWhileAuto", "Linux=" + linuxAfterSetWhileAuto + "|Android=" + androidAfterSetWhileAuto);
        }

        void RecordAndroid()
        {
            Put("android.project", AndroidSnapshot());

            PlayerSettings.Android.minSdkVersion = AndroidSdkVersions.AndroidApiLevel29;
            PlayerSettings.Android.targetArchitectures = AndroidArchitecture.ARMv7 | AndroidArchitecture.ARM64;
            PlayerSettings.Android.splitApplicationBinary = true;
            PlayerSettings.Android.applicationEntry = AndroidApplicationEntry.Activity | AndroidApplicationEntry.GameActivity;
            PlayerSettings.Android.enableArmv9SecurityFeatures = true;
            PlayerSettings.Android.useCustomKeystore = true;
            PlayerSettings.Android.keystoreName = "my.keystore";
            PlayerSettings.Android.keystorePass = "ks-secret";
            PlayerSettings.Android.keyaliasName = "my-alias";
            PlayerSettings.Android.keyaliasPass = "ka-secret";
            PlayerSettings.Android.renderOutsideSafeArea = false;
            PlayerSettings.Android.startInFullscreen = false;
            PlayerSettings.Android.forceSDCardPermission = true;
            PlayerSettings.Android.androidTVCompatibility = true;
            PlayerSettings.Android.minifyDebug = true;
            PlayerSettings.Android.minifyRelease = true;
            Put("android.afterSet", AndroidSnapshot());

            var insideAbs = Path.Combine(Directory.GetCurrentDirectory(), "Keys", "release.keystore");
            PlayerSettings.Android.keystoreName = insideAbs;
            var insideRead = PlayerSettings.Android.keystoreName ?? "<null>";
            PlayerSettings.Android.keystoreName = "/tmp/unbound-external.keystore";
            var outsideRead = PlayerSettings.Android.keystoreName ?? "<null>";
            Put("android.keystorePaths", insideRead + "|" + outsideRead);

            PlayerSettings.Android.keystoreName = null;
            PlayerSettings.Android.keystorePass = null;
            PlayerSettings.Android.keyaliasName = null;
            PlayerSettings.Android.keyaliasPass = null;
            Put("android.nullStrings",
                (PlayerSettings.Android.keystoreName ?? "<null>") + "|" +
                (PlayerSettings.Android.keystorePass ?? "<null>") + "|" +
                (PlayerSettings.Android.keyaliasName ?? "<null>") + "|" +
                (PlayerSettings.Android.keyaliasPass ?? "<null>"));
        }
    }
}
