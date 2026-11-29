using System;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEditor.Build;
using UnityEngine;

/// <summary>
/// Records UnityEditor.BuildPipeline target/group name mappings,
/// UnityEditor.EditorUserBuildSettings properties/methods, and
/// UnityEditor.EditorUserSettings settings against the Unity 6000.0.71f1 Editor.
/// </summary>
public static class EditorUserBuildSettingsProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();
    const BindingFlags k_AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("EDITORUSERBUILDSETTINGS_PROBE_OUT");
        if (string.IsNullOrEmpty(output)) return;
        try { Record(); }
        catch (Exception e) { Row("probe.error", e.ToString()); }
        s_Rows.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(output);
        File.WriteAllText(Path.Combine(output, "values.jsonl"), s_Rows.ToString());
        EditorApplication.Exit(0);
    }

    static void Record()
    {
        RecordBuildPipeline();
        RecordPlatformSettingsAndBase64();
        RecordUserBuildSettings();
        RecordUserSettings();
    }

    static void RecordBuildPipeline()
    {
        var targets = new BuildTarget[]
        {
            BuildTarget.NoTarget,
            BuildTarget.StandaloneOSX,
            BuildTarget.StandaloneWindows,
            BuildTarget.StandaloneWindows64,
            BuildTarget.StandaloneLinux64,
            BuildTarget.iOS,
            BuildTarget.Android,
            BuildTarget.WebGL,
            BuildTarget.WSAPlayer,
            BuildTarget.PS4,
            BuildTarget.XboxOne,
            BuildTarget.tvOS,
            BuildTarget.Switch,
            BuildTarget.LinuxHeadlessSimulation,
            BuildTarget.GameCoreXboxSeries,
            BuildTarget.GameCoreXboxOne,
            BuildTarget.PS5,
            BuildTarget.EmbeddedLinux,
            BuildTarget.QNX,
            BuildTarget.VisionOS,
            BuildTarget.Switch2,
            BuildTarget.Kepler,
            (BuildTarget)999,
        };

        var getTargetByName = typeof(BuildPipeline).GetMethod("GetBuildTargetByName", k_AnyStatic);
        var getGroupByName = typeof(BuildPipeline).GetMethod("GetBuildTargetGroupByName", k_AnyStatic);
        var getGroupNameByTarget = typeof(BuildPipeline).GetMethod("GetBuildTargetGroupName", k_AnyStatic, null, new[] { typeof(BuildTarget) }, null);
        var getGroupNameByGroup = typeof(BuildPipeline).GetMethod("GetBuildTargetGroupName", k_AnyStatic, null, new[] { typeof(BuildTargetGroup) }, null);
        var getGroupDisplay = typeof(BuildPipeline).GetMethod("GetBuildTargetGroupDisplayName", k_AnyStatic);
        var getEditorTargetName = typeof(BuildPipeline).GetMethod("GetEditorTargetName", k_AnyStatic);

        foreach (var t in targets)
        {
            var tag = t == (BuildTarget)999 ? "invalid999" : t.ToString();
            var name = BuildPipeline.GetBuildTargetName(t);
            Row("bp.targetName." + tag, name);
            Row("bp.targetGroup." + tag, BuildPipeline.GetBuildTargetGroup(t));
            Row("bp.targetGroupName." + tag, getGroupNameByTarget.Invoke(null, new object[] { t }));
            if (!string.IsNullOrEmpty(name))
                Row("bp.byName." + tag, getTargetByName.Invoke(null, new object[] { name }));
        }

        foreach (var s in new[]
        {
            "", "Unknown", "win64", "WIN64", "StandaloneWindows64", "Android", "android", "iOS", "iPhone",
            "WebGL", "Linux64", "OSXUniversal",
            "standaloneosx", "osxintel64", "osxarm64", "osx",
            "standalonewindows", "standalonelinux64",
            "wsaplayer", "wsa", "metro",
            "linuxheadlesssimulation", "gamecorexboxseries",
            "Server"
        })
            Row("bp.byNameStr." + (s == "" ? "empty" : s), getTargetByName.Invoke(null, new object[] { s }));
        var expectedHostTarget = Application.platform == RuntimePlatform.OSXEditor ? BuildTarget.StandaloneOSX : BuildTarget.StandaloneLinux64;
        Row("bp.byNameStr.Standalone_isHost", (BuildTarget)getTargetByName.Invoke(null, new object[] { "Standalone" }) == expectedHostTarget);
        Row("bp.byNameStr.null", CatchTypeOnly(() => getTargetByName.Invoke(null, new object[] { null })));

        var groups = new BuildTargetGroup[]
        {
            BuildTargetGroup.Unknown,
            BuildTargetGroup.Standalone,
            BuildTargetGroup.iOS,
            BuildTargetGroup.Android,
            BuildTargetGroup.WebGL,
            BuildTargetGroup.WSA,
            BuildTargetGroup.PS4,
            BuildTargetGroup.XboxOne,
            BuildTargetGroup.tvOS,
            BuildTargetGroup.Switch,
            BuildTargetGroup.LinuxHeadlessSimulation,
            BuildTargetGroup.GameCoreXboxSeries,
            BuildTargetGroup.GameCoreXboxOne,
            BuildTargetGroup.PS5,
            BuildTargetGroup.EmbeddedLinux,
            BuildTargetGroup.QNX,
            BuildTargetGroup.VisionOS,
            BuildTargetGroup.Switch2,
            BuildTargetGroup.Kepler,
            (BuildTargetGroup)999,
        };
        foreach (var g in groups)
        {
            var tag = g == (BuildTargetGroup)999 ? "invalid999" : g.ToString();
            Row("bp.grpName." + tag, getGroupNameByGroup.Invoke(null, new object[] { g }));
            Row("bp.grpDisplay." + tag, getGroupDisplay.Invoke(null, new object[] { g }));
        }

        foreach (var s in new[]
        {
            "", "Unknown", "Standalone", "standalone", "Server", "iOS", "iPhone", "Android", "WebGL",
            "WSA", "Metro", "Windows Store Apps", "WindowsStoreApps",
            "PS4", "PS5", "XboxOne", "tvOS", "Switch", "Nintendo Switch",
            "LinuxHeadlessSimulation", "CloudRendering", "GameCoreXboxSeries", "GameCoreScarlett",
            "GameCoreXboxOne", "EmbeddedLinux", "QNX", "VisionOS", "Switch2", "Nintendo Switch 2", "Kepler"
        })
            Row("bp.grpByName." + (s == "" ? "empty" : s.Replace(' ', '_')), getGroupByName.Invoke(null, new object[] { s }));
        Row("bp.grpByName.null", CatchTypeOnly(() => getGroupByName.Invoke(null, new object[] { null })));

        // GetEditorTargetName
        var edName = (string)getEditorTargetName.Invoke(null, null);
        Row("bp.editorTargetName", edName);
    }

    static void RecordPlatformSettingsAndBase64()
    {
        Row("eubs.plat.missing_key", EditorUserBuildSettings.GetPlatformSettings("Standalone", "NoSuchKeyXYZ"));
        Row("eubs.plat.missing_plat", EditorUserBuildSettings.GetPlatformSettings("NoSuchPlatXYZ", "NoSuchKeyXYZ"));
        Row("eubs.plat.empty", EditorUserBuildSettings.GetPlatformSettings("", ""));
        Row("eubs.plat.null_both", CatchTypeOnly(() => EditorUserBuildSettings.GetPlatformSettings(null, null)));

        EditorUserBuildSettings.SetPlatformSettings("Standalone", "ProbeKey", "ProbeVal");
        Row("eubs.plat.roundtrip", EditorUserBuildSettings.GetPlatformSettings("Standalone", "ProbeKey"));
        Row("eubs.plat.3arg_get", EditorUserBuildSettings.GetPlatformSettings("IgnoredGroup", "Standalone", "ProbeKey"));
        Row("eubs.plat.case_key", EditorUserBuildSettings.GetPlatformSettings("Standalone", "probekey"));
        Row("eubs.plat.case_plat", EditorUserBuildSettings.GetPlatformSettings("standalone", "ProbeKey"));
        EditorUserBuildSettings.SetPlatformSettings("IgnoredGroup", "Android", "ProbeKey2", "Val2");
        Row("eubs.plat.4arg_set", EditorUserBuildSettings.GetPlatformSettings("Android", "ProbeKey2"));
        EditorUserBuildSettings.SetPlatformSettings("Standalone", "ProbeKey", "");
        Row("eubs.plat.set_empty", EditorUserBuildSettings.GetPlatformSettings("Standalone", "ProbeKey"));
        Row("eubs.plat.set_null", CatchTypeOnly(() => { EditorUserBuildSettings.SetPlatformSettings("Standalone", "ProbeKey", null); return EditorUserBuildSettings.GetPlatformSettings("Standalone", "ProbeKey"); }));

        var encode = typeof(EditorUserBuildSettings).GetMethod("EncodeBase64", k_AnyStatic);
        var decode = typeof(EditorUserBuildSettings).GetMethod("DecodeBase64", k_AnyStatic);
        Row("eubs.b64.enc_null", encode.Invoke(null, new object[] { null }));
        Row("eubs.b64.enc_empty", encode.Invoke(null, new object[] { "" }));
        Row("eubs.b64.enc_hello", encode.Invoke(null, new object[] { "hello" }));
        Row("eubs.b64.enc_utf8", encode.Invoke(null, new object[] { "p@ss/日本語" }));
        Row("eubs.b64.dec_null", decode.Invoke(null, new object[] { null }));
        Row("eubs.b64.dec_empty", decode.Invoke(null, new object[] { "" }));
        Row("eubs.b64.dec_hello", decode.Invoke(null, new object[] { "aGVsbG8=" }));
        Row("eubs.b64.dec_utf8", decode.Invoke(null, new object[] { encode.Invoke(null, new object[] { "p@ss/日本語" }) }));
        Row("eubs.b64.dec_bad", decode.Invoke(null, new object[] { "!!!not-base64!!!" }));
    }

    static void RecordUserBuildSettings()
    {
        var eubs = typeof(EditorUserBuildSettings);

        // waitForManagedDebugger & managedDebuggerFixedPort
        var savedWaitDbg = EditorUserBuildSettings.waitForManagedDebugger;
        var savedPort = EditorUserBuildSettings.managedDebuggerFixedPort;
        try
        {
            Row("eubs.waitDbg.init", savedWaitDbg);
            EditorUserBuildSettings.waitForManagedDebugger = true;
            Row("eubs.waitDbg.true", EditorUserBuildSettings.waitForManagedDebugger);
            Row("eubs.waitDbg.plat", EditorUserBuildSettings.GetPlatformSettings("Editor", "WaitForManagedDebugger"));
            EditorUserBuildSettings.waitForManagedDebugger = false;
            Row("eubs.waitDbg.false", EditorUserBuildSettings.waitForManagedDebugger);
            Row("eubs.waitDbg.plat_false", EditorUserBuildSettings.GetPlatformSettings("Editor", "WaitForManagedDebugger"));

            Row("eubs.dbgPort.init", savedPort);
            EditorUserBuildSettings.managedDebuggerFixedPort = 56000;
            Row("eubs.dbgPort.56000", EditorUserBuildSettings.managedDebuggerFixedPort);
            Row("eubs.dbgPort.plat", EditorUserBuildSettings.GetPlatformSettings("Editor", "ManagedDebuggerFixedPort"));
            EditorUserBuildSettings.managedDebuggerFixedPort = 65535;
            Row("eubs.dbgPort.65535", EditorUserBuildSettings.managedDebuggerFixedPort);
            EditorUserBuildSettings.managedDebuggerFixedPort = 65536;
            Row("eubs.dbgPort.65536", EditorUserBuildSettings.managedDebuggerFixedPort);
            EditorUserBuildSettings.managedDebuggerFixedPort = 0;
            Row("eubs.dbgPort.0", EditorUserBuildSettings.managedDebuggerFixedPort);
            EditorUserBuildSettings.managedDebuggerFixedPort = -5;
            Row("eubs.dbgPort.neg", EditorUserBuildSettings.managedDebuggerFixedPort);
            EditorUserBuildSettings.SetPlatformSettings("Editor", "ManagedDebuggerFixedPort", "notanint");
            Row("eubs.dbgPort.badstr", EditorUserBuildSettings.managedDebuggerFixedPort);
        }
        finally
        {
            EditorUserBuildSettings.waitForManagedDebugger = savedWaitDbg;
            EditorUserBuildSettings.managedDebuggerFixedPort = savedPort;
        }

        // selectedStandaloneTarget & Architecture side effects
        var expectedHost = Application.platform == RuntimePlatform.OSXEditor ? BuildTarget.StandaloneOSX : BuildTarget.StandaloneLinux64;
        var savedSelStandalone = EditorUserBuildSettings.selectedStandaloneTarget;
        var savedWinArch = EditorUserBuildSettings.GetPlatformSettings("Win", "Architecture");
        var savedWin64Arch = EditorUserBuildSettings.GetPlatformSettings("Win64", "Architecture");
        try
        {
            Row("eubs.selStandalone.matchesHost", savedSelStandalone == expectedHost);
            EditorUserBuildSettings.selectedStandaloneTarget = BuildTarget.StandaloneWindows;
            Row("eubs.selStandalone.win", EditorUserBuildSettings.selectedStandaloneTarget);
            Row("eubs.selStandalone.winArch", EditorUserBuildSettings.GetPlatformSettings("Win", "Architecture"));
            EditorUserBuildSettings.selectedStandaloneTarget = BuildTarget.StandaloneWindows64;
            Row("eubs.selStandalone.win64", EditorUserBuildSettings.selectedStandaloneTarget);
            Row("eubs.selStandalone.win64Arch", EditorUserBuildSettings.GetPlatformSettings("Win64", "Architecture"));
            EditorUserBuildSettings.SetPlatformSettings("Win64", "Architecture", "arm64");
            EditorUserBuildSettings.selectedStandaloneTarget = BuildTarget.StandaloneWindows64;
            Row("eubs.selStandalone.win64KeepArm64", EditorUserBuildSettings.GetPlatformSettings("Win64", "Architecture"));
            EditorUserBuildSettings.selectedStandaloneTarget = BuildTarget.Android;
            Row("eubs.selStandalone.android", EditorUserBuildSettings.selectedStandaloneTarget);
        }
        finally
        {
            EditorUserBuildSettings.SetPlatformSettings("Win", "Architecture", savedWinArch);
            EditorUserBuildSettings.SetPlatformSettings("Win64", "Architecture", savedWin64Arch);
            EditorUserBuildSettings.selectedStandaloneTarget = savedSelStandalone;
        }

        // Subtargets & enableHeadlessMode
        var getSelSub = eubs.GetMethod("GetSelectedSubtargetFor", k_AnyStatic);
        var setSelSub = eubs.GetMethod("SetSelectedSubtargetFor", k_AnyStatic);
        var getActSub = eubs.GetMethod("GetActiveSubtargetFor", k_AnyStatic);
        var selStandaloneSubProp = eubs.GetProperty("selectedStandaloneBuildSubtarget", k_AnyStatic);
        Row("eubs.subtarget.sel_win64_init", getSelSub.Invoke(null, new object[] { BuildTarget.StandaloneWindows64 }));
        Row("eubs.subtarget.act_win64_init", getActSub.Invoke(null, new object[] { BuildTarget.StandaloneWindows64 }));
        Row("eubs.subtarget.sel_android_init", getSelSub.Invoke(null, new object[] { BuildTarget.Android }));
        Row("eubs.subtarget.act_android_init", getActSub.Invoke(null, new object[] { BuildTarget.Android }));
        Row("eubs.subtarget.act_ps4_init", getActSub.Invoke(null, new object[] { BuildTarget.PS4 }));
        Row("eubs.subtarget.selStandaloneSub_init", selStandaloneSubProp.GetValue(null));
        setSelSub.Invoke(null, new object[] { BuildTarget.StandaloneWindows64, (int)StandaloneBuildSubtarget.Server });
        Row("eubs.subtarget.sel_win64_server", getSelSub.Invoke(null, new object[] { BuildTarget.StandaloneWindows64 }));
        Row("eubs.subtarget.selStandaloneSub_afterWin64", selStandaloneSubProp.GetValue(null));
        setSelSub.Invoke(null, new object[] { BuildTarget.StandaloneWindows64, (int)StandaloneBuildSubtarget.Default });
        Row("eubs.subtarget.sel_win64_default", getSelSub.Invoke(null, new object[] { BuildTarget.StandaloneWindows64 }));
        Row("eubs.subtarget.selStandaloneSub_afterDefault", selStandaloneSubProp.GetValue(null));
        setSelSub.Invoke(null, new object[] { BuildTarget.StandaloneWindows64, (int)StandaloneBuildSubtarget.Player });
        selStandaloneSubProp.SetValue(null, StandaloneBuildSubtarget.Server);
        Row("eubs.subtarget.sel_win64_afterProp", getSelSub.Invoke(null, new object[] { BuildTarget.StandaloneWindows64 }));
        Row("eubs.subtarget.sel_osx_afterProp", getSelSub.Invoke(null, new object[] { BuildTarget.StandaloneOSX }));
        selStandaloneSubProp.SetValue(null, StandaloneBuildSubtarget.Player);

        // Non-Standalone SetSelectedSubtargetFor / GetActiveSubtargetFor
        var savedAndroidSub = EditorUserBuildSettings.androidBuildSubtarget;
        var savedWebGLSub = EditorUserBuildSettings.webGLBuildSubtarget;
        var savedPs4Sub = EditorUserBuildSettings.ps4BuildSubtarget;
        try
        {
            setSelSub.Invoke(null, new object[] { BuildTarget.Android, 5 });
            Row("eubs.subtarget.sel_android_after5", getSelSub.Invoke(null, new object[] { BuildTarget.Android }));
            Row("eubs.subtarget.act_android_after5", getActSub.Invoke(null, new object[] { BuildTarget.Android }));
            Row("eubs.subtarget.androidProp_after5", EditorUserBuildSettings.androidBuildSubtarget);
            setSelSub.Invoke(null, new object[] { BuildTarget.WebGL, 4 });
            Row("eubs.subtarget.sel_webgl_after4", getSelSub.Invoke(null, new object[] { BuildTarget.WebGL }));
            Row("eubs.subtarget.act_webgl_after4", getActSub.Invoke(null, new object[] { BuildTarget.WebGL }));
            Row("eubs.subtarget.webglProp_after4", EditorUserBuildSettings.webGLBuildSubtarget);
            setSelSub.Invoke(null, new object[] { BuildTarget.PS4, 2 });
            Row("eubs.subtarget.sel_ps4_after2", getSelSub.Invoke(null, new object[] { BuildTarget.PS4 }));
            Row("eubs.subtarget.ps4Prop_after2", EditorUserBuildSettings.ps4BuildSubtarget);
        }
        finally
        {
            setSelSub.Invoke(null, new object[] { BuildTarget.Android, 0 });
            setSelSub.Invoke(null, new object[] { BuildTarget.WebGL, 0 });
            setSelSub.Invoke(null, new object[] { BuildTarget.PS4, 0 });
            EditorUserBuildSettings.androidBuildSubtarget = savedAndroidSub;
            EditorUserBuildSettings.webGLBuildSubtarget = savedWebGLSub;
            EditorUserBuildSettings.ps4BuildSubtarget = savedPs4Sub;
        }

        var savedStandaloneSub = EditorUserBuildSettings.standaloneBuildSubtarget;
        try
        {
#pragma warning disable 618
            Row("eubs.headless.init", EditorUserBuildSettings.enableHeadlessMode);
            EditorUserBuildSettings.enableHeadlessMode = true;
            Row("eubs.headless.true", EditorUserBuildSettings.enableHeadlessMode);
            Row("eubs.headless.sub_server", EditorUserBuildSettings.standaloneBuildSubtarget);
            Row("eubs.subtarget.act_linux64_server", getActSub.Invoke(null, new object[] { BuildTarget.StandaloneLinux64 }));
            EditorUserBuildSettings.enableHeadlessMode = false;
            Row("eubs.headless.false", EditorUserBuildSettings.enableHeadlessMode);
            Row("eubs.headless.sub_player", EditorUserBuildSettings.standaloneBuildSubtarget);
            Row("eubs.subtarget.act_linux64_player", getActSub.Invoke(null, new object[] { BuildTarget.StandaloneLinux64 }));
#pragma warning restore 618
        }
        finally
        {
            EditorUserBuildSettings.standaloneBuildSubtarget = savedStandaloneSub;
        }

        // Texture override & general build flags
        RecordProp("eubs.overrideMaxTex", () => EditorUserBuildSettings.overrideMaxTextureSize, v => EditorUserBuildSettings.overrideMaxTextureSize = v, 512, 0, -1, 123, 16384);
        RecordProp("eubs.overrideTexComp", () => EditorUserBuildSettings.overrideTextureCompression, v => EditorUserBuildSettings.overrideTextureCompression = v, OverrideTextureCompression.ForceUncompressed, OverrideTextureCompression.ForceFastCompressor, OverrideTextureCompression.ForceNoCrunchCompression);
        RecordBool("eubs.explicitNull", () => EditorUserBuildSettings.explicitNullChecks, v => EditorUserBuildSettings.explicitNullChecks = v);
        RecordBool("eubs.explicitDivZero", () => EditorUserBuildSettings.explicitDivideByZeroChecks, v => EditorUserBuildSettings.explicitDivideByZeroChecks = v);
        RecordBool("eubs.explicitArrBounds", () => EditorUserBuildSettings.explicitArrayBoundsChecks, v => EditorUserBuildSettings.explicitArrayBoundsChecks = v);
        RecordBool("eubs.deepProf", () => EditorUserBuildSettings.buildWithDeepProfilingSupport, v => EditorUserBuildSettings.buildWithDeepProfilingSupport = v);
        RecordBool("eubs.waitPlayerConn", () => EditorUserBuildSettings.waitForPlayerConnection, v => EditorUserBuildSettings.waitForPlayerConnection = v);
        RecordBool("eubs.installInBuild", () => EditorUserBuildSettings.installInBuildFolder, v => EditorUserBuildSettings.installInBuildFolder = v);

        // Symlink & Xcode
        RecordBool("eubs.symlinkSources", () => EditorUserBuildSettings.symlinkSources, v => EditorUserBuildSettings.symlinkSources = v);
        var savedSym = EditorUserBuildSettings.symlinkSources;
        try
        {
#pragma warning disable 618
            EditorUserBuildSettings.symlinkLibraries = !savedSym;
            Row("eubs.symlinkLib.syncs", EditorUserBuildSettings.symlinkSources == !savedSym && EditorUserBuildSettings.symlinkLibraries == !savedSym);
#pragma warning restore 618
        }
        finally { EditorUserBuildSettings.symlinkSources = savedSym; }
        RecordInternalProp("eubs.symlinkTramp", eubs, "symlinkTrampoline", true);
        RecordProp("eubs.iosXcode", () => EditorUserBuildSettings.iOSXcodeBuildConfig, v => EditorUserBuildSettings.iOSXcodeBuildConfig = v, XcodeBuildConfig.Debug, XcodeBuildConfig.Release);
        RecordProp("eubs.macXcode", () => EditorUserBuildSettings.macOSXcodeBuildConfig, v => EditorUserBuildSettings.macOSXcodeBuildConfig = v, XcodeBuildConfig.Debug, XcodeBuildConfig.Release);
        RecordInternalProp("eubs.iosBuildConfigType", eubs, "iOSBuildConfigType", Enum.ToObject(eubs.GetProperty("iOSBuildConfigType", k_AnyStatic).PropertyType, (int)XcodeBuildConfig.Debug));
        RecordInternalProp("eubs.appleBuildRun", eubs, "appleBuildAndRunType", Enum.ToObject(eubs.GetProperty("appleBuildAndRunType", k_AnyStatic).PropertyType, 2));
        RecordInternalProp("eubs.appleDeviceId", eubs, "appleDeviceId", "00008110-PROBE");

        // Android
        RecordProp("eubs.androidSub", () => EditorUserBuildSettings.androidBuildSubtarget, v => EditorUserBuildSettings.androidBuildSubtarget = v, MobileTextureSubtarget.ASTC, MobileTextureSubtarget.ETC2);
        RecordProp("eubs.androidSys", () => EditorUserBuildSettings.androidBuildSystem, v => EditorUserBuildSettings.androidBuildSystem = v, AndroidBuildSystem.Gradle, AndroidBuildSystem.VisualStudio);
        RecordProp("eubs.androidType", () => EditorUserBuildSettings.androidBuildType, v => EditorUserBuildSettings.androidBuildType = v, AndroidBuildType.Debug, AndroidBuildType.Development, AndroidBuildType.Release);
#pragma warning disable 618
        RecordBool("eubs.androidLegacySdk", () => EditorUserBuildSettings.androidUseLegacySdkTools, v => EditorUserBuildSettings.androidUseLegacySdkTools = v);
        RecordProp("eubs.androidSymbols", () => EditorUserBuildSettings.androidCreateSymbols, v => EditorUserBuildSettings.androidCreateSymbols = v, AndroidCreateSymbols.Public, AndroidCreateSymbols.Debugging, AndroidCreateSymbols.Disabled);
        var savedSymEnum = EditorUserBuildSettings.androidCreateSymbols;
        try
        {
            EditorUserBuildSettings.androidCreateSymbols = AndroidCreateSymbols.Disabled;
            Row("eubs.androidSymZip.disabled", EditorUserBuildSettings.androidCreateSymbolsZip);
            EditorUserBuildSettings.androidCreateSymbols = AndroidCreateSymbols.Debugging;
            Row("eubs.androidSymZip.debugging", EditorUserBuildSettings.androidCreateSymbolsZip);
            EditorUserBuildSettings.androidCreateSymbolsZip = true;
            Row("eubs.androidSymZip.setTrue", EditorUserBuildSettings.androidCreateSymbols);
            EditorUserBuildSettings.androidCreateSymbolsZip = false;
            Row("eubs.androidSymZip.setFalse", EditorUserBuildSettings.androidCreateSymbols);
        }
        finally { EditorUserBuildSettings.androidCreateSymbols = savedSymEnum; }
        Row("eubs.androidEtc2.init", EditorUserBuildSettings.androidETC2Fallback);
        EditorUserBuildSettings.androidETC2Fallback = AndroidETC2Fallback.Quality16Bit;
        Row("eubs.androidEtc2.afterSet", EditorUserBuildSettings.androidETC2Fallback);
#pragma warning restore 618
        RecordInternalProp("eubs.androidDevSock", eubs, "androidDeviceSocketAddress", "tcp:54321");
        RecordInternalProp("eubs.androidDepId", eubs, "androidCurrentDeploymentTargetId", "emulator-5554");

        // androidDebugMinification / androidReleaseMinification (obsolete error enum, reflect)
        var savedMinDbg = PlayerSettings.Android.minifyDebug;
        var savedMinRel = PlayerSettings.Android.minifyRelease;
        try
        {
            var dbgProp = eubs.GetProperty("androidDebugMinification", k_AnyStatic);
            var relProp = eubs.GetProperty("androidReleaseMinification", k_AnyStatic);
            var minEnum = dbgProp.PropertyType;
            Row("eubs.androidMinDbg.init", dbgProp.GetValue(null));
            dbgProp.SetValue(null, Enum.ToObject(minEnum, 2));
            Row("eubs.androidMinDbg.afterGradle", dbgProp.GetValue(null) + "|" + PlayerSettings.Android.minifyDebug);
            dbgProp.SetValue(null, Enum.ToObject(minEnum, 0));
            Row("eubs.androidMinDbg.afterNone", dbgProp.GetValue(null) + "|" + PlayerSettings.Android.minifyDebug);

            Row("eubs.androidMinRel.init", relProp.GetValue(null));
            relProp.SetValue(null, Enum.ToObject(minEnum, 1));
            Row("eubs.androidMinRel.afterProguard", relProp.GetValue(null) + "|" + PlayerSettings.Android.minifyRelease);
            relProp.SetValue(null, Enum.ToObject(minEnum, 0));
            Row("eubs.androidMinRel.afterNone", relProp.GetValue(null) + "|" + PlayerSettings.Android.minifyRelease);
        }
        finally
        {
            PlayerSettings.Android.minifyDebug = savedMinDbg;
            PlayerSettings.Android.minifyRelease = savedMinRel;
        }

        // WebGL & Compression
        RecordProp("eubs.webglSub", () => EditorUserBuildSettings.webGLBuildSubtarget, v => EditorUserBuildSettings.webGLBuildSubtarget = v, WebGLTextureSubtarget.ASTC, WebGLTextureSubtarget.ETC2);
        RecordStr("eubs.webglBrowserPath", () => EditorUserBuildSettings.webGLClientBrowserPath, v => EditorUserBuildSettings.webGLClientBrowserPath = v, "/usr/bin/chrome");
        RecordProp("eubs.webglBrowserType", () => EditorUserBuildSettings.webGLClientBrowserType, v => EditorUserBuildSettings.webGLClientBrowserType = v, WebGLClientBrowserType.Chrome, WebGLClientBrowserType.Firefox);
        RecordInternalProp("eubs.webglPlatform", eubs, "webGLClientPlatform", Enum.ToObject(eubs.GetProperty("webGLClientPlatform", k_AnyStatic).PropertyType, 1));
        Row("eubs.webglPrebuilt", eubs.GetProperty("webGLUsePreBuiltUnityEngine", k_AnyStatic).GetValue(null));

        var getComp = eubs.GetMethod("GetCompressionType", k_AnyStatic);
        var setComp = eubs.GetMethod("SetCompressionType", k_AnyStatic);
        var compEnum = getComp.ReturnType;
        foreach (var g in new[] { BuildTargetGroup.Standalone, BuildTargetGroup.Android, BuildTargetGroup.iOS, BuildTargetGroup.WebGL, BuildTargetGroup.Unknown })
            Row("eubs.comp.init." + g, getComp.Invoke(null, new object[] { g }));
        var savedAndroidComp = getComp.Invoke(null, new object[] { BuildTargetGroup.Android });
        setComp.Invoke(null, new object[] { BuildTargetGroup.Android, Enum.ToObject(compEnum, 3) });
        Row("eubs.comp.set_android_lz4hc", getComp.Invoke(null, new object[] { BuildTargetGroup.Android }));
        setComp.Invoke(null, new object[] { BuildTargetGroup.Android, savedAndroidComp });

        // WSA / Windows Device Portal
#pragma warning disable 618
        Row("eubs.wsaSub.init", EditorUserBuildSettings.wsaSubtarget);
        EditorUserBuildSettings.wsaSubtarget = WSASubtarget.HoloLens;
        Row("eubs.wsaSub.afterSet", EditorUserBuildSettings.wsaSubtarget);
        RecordProp("eubs.wsaSDK", () => EditorUserBuildSettings.wsaSDK, v => EditorUserBuildSettings.wsaSDK = v, WSASDK.UWP, WSASDK.UniversalSDK81);
#pragma warning restore 618
        RecordProp("eubs.wsaBuildType", () => EditorUserBuildSettings.wsaUWPBuildType, v => EditorUserBuildSettings.wsaUWPBuildType = v, WSAUWPBuildType.D3D, WSAUWPBuildType.XAML);
        RecordStr("eubs.wsaUWPSDK", () => EditorUserBuildSettings.wsaUWPSDK, v => EditorUserBuildSettings.wsaUWPSDK = v, "10.0.19041.0");
        RecordStr("eubs.wsaMinUWPSDK", () => EditorUserBuildSettings.wsaMinUWPSDK, v => EditorUserBuildSettings.wsaMinUWPSDK = v, "10.0.17763.0");
        RecordStr("eubs.wsaArch", () => EditorUserBuildSettings.wsaArchitecture, v => EditorUserBuildSettings.wsaArchitecture = v, "x64");
        RecordStr("eubs.wsaVS", () => EditorUserBuildSettings.wsaUWPVisualStudioVersion, v => EditorUserBuildSettings.wsaUWPVisualStudioVersion = v, "17.0");
        RecordStr("eubs.wdpAddr", () => EditorUserBuildSettings.windowsDevicePortalAddress, v => EditorUserBuildSettings.windowsDevicePortalAddress = v, "127.0.0.1:10080");
        RecordStr("eubs.wdpUser", () => EditorUserBuildSettings.windowsDevicePortalUsername, v => EditorUserBuildSettings.windowsDevicePortalUsername = v, "devuser");
        RecordStr("eubs.wdpPass", () => EditorUserBuildSettings.windowsDevicePortalPassword, v => EditorUserBuildSettings.windowsDevicePortalPassword = v, "s3cr3t!");
        RecordProp("eubs.wsaDeploy", () => EditorUserBuildSettings.wsaBuildAndRunDeployTarget, v => EditorUserBuildSettings.wsaBuildAndRunDeployTarget = v, WSABuildAndRunDeployTarget.DevicePortal, WSABuildAndRunDeployTarget.LocalMachine);
        RecordProp("eubs.winDeploy", () => EditorUserBuildSettings.windowsBuildAndRunDeployTarget, v => EditorUserBuildSettings.windowsBuildAndRunDeployTarget = v, WindowsBuildAndRunDeployTarget.DevicePortal, WindowsBuildAndRunDeployTarget.LocalMachine);

        // PS4
        RecordProp("eubs.ps4Sub", () => EditorUserBuildSettings.ps4BuildSubtarget, v => EditorUserBuildSettings.ps4BuildSubtarget = v, PS4BuildSubtarget.Package, PS4BuildSubtarget.Iso);
        RecordProp("eubs.ps4Hw", () => EditorUserBuildSettings.ps4HardwareTarget, v => EditorUserBuildSettings.ps4HardwareTarget = v, PS4HardwareTarget.ProAndBase, PS4HardwareTarget.BaseOnly);
        RecordBool("eubs.needSubMat", () => EditorUserBuildSettings.needSubmissionMaterials, v => EditorUserBuildSettings.needSubmissionMaterials = v);
#pragma warning disable 618
        Row("eubs.psArc.init", EditorUserBuildSettings.compressWithPsArc);
        EditorUserBuildSettings.compressWithPsArc = true;
        Row("eubs.psArc.afterSet", EditorUserBuildSettings.compressWithPsArc);
#pragma warning restore 618
        RecordBool("eubs.forceInst", () => EditorUserBuildSettings.forceInstallation, v => EditorUserBuildSettings.forceInstallation = v);
        RecordBool("eubs.moveOuter", () => EditorUserBuildSettings.movePackageToDiscOuterEdge, v => EditorUserBuildSettings.movePackageToDiscOuterEdge = v);
        RecordBool("eubs.compFiles", () => EditorUserBuildSettings.compressFilesInPackage, v => EditorUserBuildSettings.compressFilesInPackage = v);

        // Xbox obsolete properties
#pragma warning disable 618
        RecordProp("eubs.xboxDrive", () => EditorUserBuildSettings.xboxOneDeployDrive, v => EditorUserBuildSettings.xboxOneDeployDrive = v, XboxOneDeployDrive.Development, XboxOneDeployDrive.Retail);
        RecordStr("eubs.xboxUser", () => EditorUserBuildSettings.xboxOneUsername, v => EditorUserBuildSettings.xboxOneUsername = v, "xuser");
        RecordStr("eubs.xboxShare", () => EditorUserBuildSettings.xboxOneNetworkSharePath, v => EditorUserBuildSettings.xboxOneNetworkSharePath = v, "\\\\share\\pkg");
        RecordStr("eubs.xboxPorts", () => EditorUserBuildSettings.xboxOneAdditionalDebugPorts, v => EditorUserBuildSettings.xboxOneAdditionalDebugPorts = v, "4600,4601");
        RecordBool("eubs.xboxReboot", () => EditorUserBuildSettings.xboxOneRebootIfDeployFailsAndRetry, v => EditorUserBuildSettings.xboxOneRebootIfDeployFailsAndRetry = v);
#pragma warning restore 618
        RecordInternalProp("eubs.streamRange", eubs, "streamingInstallLaunchRange", 5);
        RecordInternalProp("eubs.xboxSub", eubs, "xboxBuildSubtarget", XboxBuildSubtarget.Master);
        RecordInternalProp("eubs.xboxDeploy", eubs, "xboxOneDeployMethod", Enum.ToObject(eubs.GetProperty("xboxOneDeployMethod", k_AnyStatic).PropertyType, 3));

        // Switch
        RecordBool("eubs.swRom", () => EditorUserBuildSettings.switchCreateRomFile, v => EditorUserBuildSettings.switchCreateRomFile = v);
        RecordBool("eubs.swRomComp", () => EditorUserBuildSettings.switchEnableRomCompression, v => EditorUserBuildSettings.switchEnableRomCompression = v);
        RecordBool("eubs.swADF", () => EditorUserBuildSettings.switchSaveADF, v => EditorUserBuildSettings.switchSaveADF = v);
        RecordProp("eubs.swCompType", () => EditorUserBuildSettings.switchRomCompressionType, v => EditorUserBuildSettings.switchRomCompressionType = v, SwitchRomCompressionType.Lz4, SwitchRomCompressionType.None);
        RecordProp("eubs.swCompLevel", () => EditorUserBuildSettings.switchRomCompressionLevel, v => EditorUserBuildSettings.switchRomCompressionLevel = v, 5, -1, 100);
        RecordStr("eubs.swCompCfg", () => EditorUserBuildSettings.switchRomCompressionConfig, v => EditorUserBuildSettings.switchRomCompressionConfig = v, "cfg.xml");
        RecordBool("eubs.swNvnDbg", () => EditorUserBuildSettings.switchNVNGraphicsDebugger, v => EditorUserBuildSettings.switchNVNGraphicsDebugger = v);
        RecordBool("eubs.swShaderInfo", () => EditorUserBuildSettings.generateNintendoSwitchShaderInfo, v => EditorUserBuildSettings.generateNintendoSwitchShaderInfo = v);
        RecordBool("eubs.swNvnShaderDbg", () => EditorUserBuildSettings.switchNVNShaderDebugging, v => EditorUserBuildSettings.switchNVNShaderDebugging = v);
#pragma warning disable 618
        RecordBool("eubs.swAftermath", () => EditorUserBuildSettings.switchNVNAftermath, v => EditorUserBuildSettings.switchNVNAftermath = v);
#pragma warning restore 618
        RecordProp("eubs.swAftermathLvl", () => EditorUserBuildSettings.switchNVNAftermathLevel, v => EditorUserBuildSettings.switchNVNAftermathLevel = v, 2, -1, 10);
        RecordBool("eubs.swDrawLight", () => EditorUserBuildSettings.switchNVNDrawValidation_Light, v => EditorUserBuildSettings.switchNVNDrawValidation_Light = v);
        RecordBool("eubs.swDrawHeavy", () => EditorUserBuildSettings.switchNVNDrawValidation_Heavy, v => EditorUserBuildSettings.switchNVNDrawValidation_Heavy = v);
        var savedHeavy = EditorUserBuildSettings.switchNVNDrawValidation_Heavy;
        try
        {
#pragma warning disable 618
            EditorUserBuildSettings.switchNVNDrawValidation = !savedHeavy;
            Row("eubs.swDrawAlias.syncs", EditorUserBuildSettings.switchNVNDrawValidation_Heavy == !savedHeavy && EditorUserBuildSettings.switchNVNDrawValidation == !savedHeavy);
#pragma warning restore 618
        }
        finally { EditorUserBuildSettings.switchNVNDrawValidation_Heavy = savedHeavy; }
        RecordBool("eubs.swMemTrack", () => EditorUserBuildSettings.switchEnableMemoryTracker, v => EditorUserBuildSettings.switchEnableMemoryTracker = v);
        RecordBool("eubs.swMemWait", () => EditorUserBuildSettings.switchWaitForMemoryTrackerOnStartup, v => EditorUserBuildSettings.switchWaitForMemoryTrackerOnStartup = v);
        RecordBool("eubs.swDbgPad", () => EditorUserBuildSettings.switchEnableDebugPad, v => EditorUserBuildSettings.switchEnableDebugPad = v);
        RecordBool("eubs.swHostIO", () => EditorUserBuildSettings.switchEnableHostIO, v => EditorUserBuildSettings.switchEnableHostIO = v);
        var savedHostIO = EditorUserBuildSettings.switchEnableHostIO;
        try
        {
#pragma warning disable 618
            EditorUserBuildSettings.switchRedirectWritesToHostMount = !savedHostIO;
            Row("eubs.swHostIOAlias.syncs", EditorUserBuildSettings.switchEnableHostIO == !savedHostIO && EditorUserBuildSettings.switchRedirectWritesToHostMount == !savedHostIO);
#pragma warning restore 618
        }
        finally { EditorUserBuildSettings.switchEnableHostIO = savedHostIO; }
        RecordBool("eubs.swHTCS", () => EditorUserBuildSettings.switchHTCSScriptDebugging, v => EditorUserBuildSettings.switchHTCSScriptDebugging = v);
        RecordBool("eubs.swLegacyNvn", () => EditorUserBuildSettings.switchUseLegacyNvnPoolAllocator, v => EditorUserBuildSettings.switchUseLegacyNvnPoolAllocator = v);
        RecordBool("eubs.swUnpubErr", () => EditorUserBuildSettings.switchEnableUnpublishableErrors, v => EditorUserBuildSettings.switchEnableUnpublishableErrors = v);
        var swShaderProp = eubs.GetProperty("switchShaderCompilerConfig", k_AnyStatic);
        var swShaderInit = swShaderProp.GetValue(null);
        var swShaderType = swShaderProp.PropertyType;
        var swLvlField = swShaderType.GetField("glslcDebugLevel", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
        var swPathField = swShaderType.GetField("debugInfoOutputPath", BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic);
        Row("eubs.swShaderCfg.init", swLvlField.GetValue(swShaderInit) + "|" + (swPathField.GetValue(swShaderInit) ?? "<null>"));
        try
        {
            var nextCfg = Activator.CreateInstance(swShaderType);
            swLvlField.SetValue(nextCfg, 2);
            swPathField.SetValue(nextCfg, "/tmp/sw");
            swShaderProp.SetValue(null, nextCfg);
            var gotCfg = swShaderProp.GetValue(null);
            Row("eubs.swShaderCfg.set", swLvlField.GetValue(gotCfg) + "|" + (swPathField.GetValue(gotCfg) ?? "<null>"));
        }
        finally { swShaderProp.SetValue(null, swShaderInit); }

        // Embedded Linux / QNX / Remote device
        RecordBool("eubs.remInfo", () => EditorUserBuildSettings.remoteDeviceInfo, v => EditorUserBuildSettings.remoteDeviceInfo = v);
        RecordStr("eubs.remAddr", () => EditorUserBuildSettings.remoteDeviceAddress, v => EditorUserBuildSettings.remoteDeviceAddress = v, "10.0.0.2");
        RecordStr("eubs.remUser", () => EditorUserBuildSettings.remoteDeviceUsername, v => EditorUserBuildSettings.remoteDeviceUsername = v, "root");
        RecordStr("eubs.remExp", () => EditorUserBuildSettings.remoteDeviceExports, v => EditorUserBuildSettings.remoteDeviceExports = v, "DISPLAY=:0");
        RecordStr("eubs.remPath", () => EditorUserBuildSettings.pathOnRemoteDevice, v => EditorUserBuildSettings.pathOnRemoteDevice = v, "/opt/game");
#pragma warning disable 618
        RecordProp("eubs.embLinuxArch", () => EditorUserBuildSettings.selectedEmbeddedLinuxArchitecture, v => EditorUserBuildSettings.selectedEmbeddedLinuxArchitecture = v, EmbeddedLinuxArchitecture.X64, EmbeddedLinuxArchitecture.Arm64);
        RecordProp("eubs.qnxOs", () => EditorUserBuildSettings.selectedQnxOsVersion, v => EditorUserBuildSettings.selectedQnxOsVersion = v, QNXOsVersion.Neutrino71, QNXOsVersion.Neutrino70);
        RecordProp("eubs.qnxArch", () => EditorUserBuildSettings.selectedQnxArchitecture, v => EditorUserBuildSettings.selectedQnxArchitecture = v, QNXArchitecture.X64, QNXArchitecture.Arm64);
        Row("eubs.forceOpt", EditorUserBuildSettings.forceOptimizeScriptCompilation);
#pragma warning restore 618
        Row("eubs.il2cppGen.get", eubs.GetProperty("il2CppCodeGeneration", k_AnyStatic).GetValue(null));

        // SwitchActiveBuildTarget same-target overloads
        var actTarget = EditorUserBuildSettings.activeBuildTarget;
        var actGroup = BuildPipeline.GetBuildTargetGroup(actTarget);
#pragma warning disable 618
        Row("eubs.switch1.same", EditorUserBuildSettings.SwitchActiveBuildTarget(actTarget));
#pragma warning restore 618
        Row("eubs.switchAsync.same", EditorUserBuildSettings.SwitchActiveBuildTargetAsync(actGroup, actTarget));
        Row("eubs.switchNamed.same", EditorUserBuildSettings.SwitchActiveBuildTarget(NamedBuildTarget.FromBuildTargetGroup(actGroup), actTarget));
    }

    static void RecordUserSettings()
    {
        var eus = typeof(EditorUserSettings);
        RecordBool("eus.AutomaticAdd", () => EditorUserSettings.AutomaticAdd, v => EditorUserSettings.AutomaticAdd = v);
        RecordBool("eus.WorkOffline", () => EditorUserSettings.WorkOffline, v => EditorUserSettings.WorkOffline = v);
        RecordBool("eus.showFailedCheckout", () => EditorUserSettings.showFailedCheckout, v => EditorUserSettings.showFailedCheckout = v);
        RecordBool("eus.overwriteFailed", () => EditorUserSettings.overwriteFailedCheckoutAssets, v => EditorUserSettings.overwriteFailedCheckoutAssets = v);
        RecordBool("eus.overlayIcons", () => EditorUserSettings.overlayIcons, v => EditorUserSettings.overlayIcons = v);
        RecordBool("eus.hierarchyOverlay", () => EditorUserSettings.hierarchyOverlayIcons, v => EditorUserSettings.hierarchyOverlayIcons = v);
        RecordBool("eus.otherOverlay", () => EditorUserSettings.otherOverlayIcons, v => EditorUserSettings.otherOverlayIcons = v);
        RecordBool("eus.allowAsyncStatus", () => EditorUserSettings.allowAsyncStatusUpdate, v => EditorUserSettings.allowAsyncStatusUpdate = v);
        RecordBool("eus.scanLocalPkgs", () => EditorUserSettings.scanLocalPackagesOnConnect, v => EditorUserSettings.scanLocalPackagesOnConnect = v);
        RecordInternalProp("eus.DebugCmd", eus, "DebugCmd", true);
        RecordInternalProp("eus.DebugOut", eus, "DebugOut", true);
        RecordInternalProp("eus.DebugCom", eus, "DebugCom", true);
        RecordBool("eus.artifactGC", () => EditorUserSettings.artifactGarbageCollection, v => EditorUserSettings.artifactGarbageCollection = v);
        RecordBool("eus.compressOnImport", () => EditorUserSettings.compressAssetsOnImport, v => EditorUserSettings.compressAssetsOnImport = v);
        RecordProp("eus.semanticMerge", () => EditorUserSettings.semanticMergeMode, v => EditorUserSettings.semanticMergeMode = v, SemanticMergeMode.Off, SemanticMergeMode.Premerge, SemanticMergeMode.Ask);

        // Pre-seeded UserSettings/EditorUserSettings.asset entries (flags: 1 private, flags: 0 public, worker counts)
        Row("eus.seeded.private", EditorUserSettings.GetConfigValue("SeededPrivate"));
        Row("eus.seeded.public", EditorUserSettings.GetConfigValue("SeededPublic"));
        Row("eus.seeded.standby", EditorUserSettings.standbyImportWorkerCount);
        Row("eus.seeded.desired", EditorUserSettings.desiredImportWorkerCount);
        Row("eus.seeded.idle", EditorUserSettings.idleImportWorkerShutdownDelayMilliseconds);

        // SetPrivateConfigValue & SoftReset
        var setPriv = eus.GetMethod("SetPrivateConfigValue", k_AnyStatic);
        setPriv.Invoke(null, new object[] { "ProbePrivateKey", "Secret123" });
        Row("eus.private.get", EditorUserSettings.GetConfigValue("ProbePrivateKey"));
        setPriv.Invoke(null, new object[] { "ProbePrivateEmpty", "" });
        Row("eus.private.empty", EditorUserSettings.GetConfigValue("ProbePrivateEmpty"));
        setPriv.Invoke(null, new object[] { "ProbePrivateNull", null });
        Row("eus.private.null", EditorUserSettings.GetConfigValue("ProbePrivateNull"));
        EditorUserSettings.SetConfigValue("ProbePrivateKey", "PublicNow");
        Row("eus.private.overwritten_public", EditorUserSettings.GetConfigValue("ProbePrivateKey"));
        EditorUserSettings.SetConfigValue("ProbePublicKey", "Pub456");
        Row("eus.public.beforeReset", EditorUserSettings.GetConfigValue("ProbePublicKey"));
        var softReset = eus.GetMethod("SoftReset", k_AnyStatic);
        EditorUserSettings.WorkOffline = true;
        softReset.Invoke(null, null);
        Row("eus.softReset.public", EditorUserSettings.GetConfigValue("ProbePublicKey"));
        Row("eus.softReset.private", EditorUserSettings.GetConfigValue("ProbePrivateKey"));
        Row("eus.softReset.seededPrivate", EditorUserSettings.GetConfigValue("SeededPrivate"));
        Row("eus.softReset.seededPublic", EditorUserSettings.GetConfigValue("SeededPublic"));
        Row("eus.softReset.AutomaticAdd", EditorUserSettings.AutomaticAdd);
        Row("eus.softReset.WorkOffline", EditorUserSettings.WorkOffline);
        Row("eus.softReset.showFailedCheckout", EditorUserSettings.showFailedCheckout);
        Row("eus.softReset.overwriteFailed", EditorUserSettings.overwriteFailedCheckoutAssets);
        Row("eus.softReset.overlayIcons", EditorUserSettings.overlayIcons);
        Row("eus.softReset.hierarchyOverlay", EditorUserSettings.hierarchyOverlayIcons);
        Row("eus.softReset.otherOverlay", EditorUserSettings.otherOverlayIcons);
        Row("eus.softReset.allowAsyncStatus", EditorUserSettings.allowAsyncStatusUpdate);
        Row("eus.softReset.scanLocalPkgs", EditorUserSettings.scanLocalPackagesOnConnect);
        Row("eus.softReset.DebugCmd", eus.GetProperty("DebugCmd", k_AnyStatic).GetValue(null));
        Row("eus.softReset.DebugOut", eus.GetProperty("DebugOut", k_AnyStatic).GetValue(null));
        Row("eus.softReset.DebugCom", eus.GetProperty("DebugCom", k_AnyStatic).GetValue(null));
        Row("eus.softReset.artifactGC", EditorUserSettings.artifactGarbageCollection);
        Row("eus.softReset.compressOnImport", EditorUserSettings.compressAssetsOnImport);
        Row("eus.softReset.semanticMerge", EditorUserSettings.semanticMergeMode);
        Row("eus.softReset.standby", EditorUserSettings.standbyImportWorkerCount);
        Row("eus.softReset.idle", EditorUserSettings.idleImportWorkerShutdownDelayMilliseconds);
        int expectedDesired = Math.Max(1, (int)(0.25f * SystemInfo.processorCount));
        Row("eus.softReset.desiredMatchesDefault", EditorUserSettings.desiredImportWorkerCount == expectedDesired);
    }

    static void RecordBool(string prefix, Func<bool> get, Action<bool> set)
    {
        bool init = get();
        Row(prefix + ".init", init);
        try
        {
            set(!init);
            Row(prefix + ".flipped", get());
            set(init);
            Row(prefix + ".restored", get());
        }
        finally { set(init); }
    }

    static void RecordStr(string prefix, Func<string> get, Action<string> set, string testVal)
    {
        string init = get();
        Row(prefix + ".init", init ?? "<null>");
        try
        {
            set(testVal);
            Row(prefix + ".set", get() ?? "<null>");
            set(null);
            Row(prefix + ".set_null", get() ?? "<null>");
            set(init);
            Row(prefix + ".restored", get() ?? "<null>");
        }
        finally { set(init); }
    }

    static void RecordProp<T>(string prefix, Func<T> get, Action<T> set, params T[] values)
    {
        T init = get();
        Row(prefix + ".init", init);
        try
        {
            for (int i = 0; i < values.Length; i++)
            {
                set(values[i]);
                Row(prefix + ".v" + i, get());
            }
        }
        finally { set(init); }
    }

    static void RecordInternalProp(string prefix, Type owner, string name, object testVal)
    {
        var prop = owner.GetProperty(name, k_AnyStatic);
        object init = prop.GetValue(null);
        Row(prefix + ".init", init ?? "<null>");
        try
        {
            prop.SetValue(null, testVal);
            Row(prefix + ".set", prop.GetValue(null) ?? "<null>");
        }
        finally { prop.SetValue(null, init); }
    }

    static string CatchTypeOnly(Func<object> fn)
    {
        try { var v = fn(); return "ok:" + (v == null ? "<null>" : v.ToString()); }
        catch (TargetInvocationException tie) { return "ex:" + (tie.InnerException ?? tie).GetType().Name; }
        catch (Exception e) { return "ex:" + e.GetType().Name; }
    }

    static void Row(string key, object value)
    {
        s_Rows.Append("{\"k\":\"").Append(Escape(key)).Append("\",\"v\":\"")
            .Append(Escape(value?.ToString() ?? "<null>")).Append("\"}\n");
    }

    static string Escape(string s) => s
        .Replace("\\", "\\\\")
        .Replace("\"", "\\\"")
        .Replace("\n", "\\n")
        .Replace("\r", "\\r");
}
