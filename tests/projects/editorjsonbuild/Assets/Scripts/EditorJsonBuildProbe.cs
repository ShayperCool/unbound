using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Measures UnityEditor.Json, UnityEditor.BuildTargetConverter,
/// UnityEditor.PostprocessBuildPlayer (boot config and manifest path),
/// UnityEditor.EditorBuildSettings internal scene-list helpers, and
/// UnityEditor.EditorUtility path/state helpers against Unity 6000.0.71f1.
/// </summary>
public static class EditorJsonBuildProbe
{
    static readonly StringBuilder s_Rows = new StringBuilder();
    const BindingFlags k_AnyStatic = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

    sealed class SamplePoco
    {
        public int Count = 7;
        public string Label { get; set; } = "ok";
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Begin()
    {
        var output = Environment.GetEnvironmentVariable("EDITORJSONBUILD_PROBE_OUT");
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
        RecordJson();
        RecordBuildTargetConverter();
        RecordPostprocessBuildPlayer();
        RecordEditorBuildSettings();
        RecordEditorUtility();
    }

    static void RecordJson()
    {
        var editorAsm = typeof(EditorApplication).Assembly;
        var jsonType = editorAsm.GetType("UnityEditor.Json", true);
        var deserialize = jsonType.GetMethod("Deserialize", k_AnyStatic);
        var serialize = jsonType.GetMethod("Serialize", k_AnyStatic);

        string DeserDesc(string input)
        {
            try
            {
                var v = deserialize.Invoke(null, new object[] { input });
                return DescribeJsonValue(v);
            }
            catch (TargetInvocationException tie) { return "ex:" + (tie.InnerException ?? tie).GetType().Name; }
            catch (Exception e) { return "ex:" + e.GetType().Name; }
        }

        Row("json.deser.null", DeserDesc(null));
        Row("json.deser.empty", DeserDesc(""));
        Row("json.deser.ws", DeserDesc("   \t\r\n  "));
        Row("json.deser.true", DeserDesc("true"));
        Row("json.deser.false", DeserDesc("false"));
        Row("json.deser.nullLit", DeserDesc("null"));
        Row("json.deser.int", DeserDesc("42"));
        Row("json.deser.negInt", DeserDesc("-1234567890123"));
        Row("json.deser.double", DeserDesc("3.14159"));
        Row("json.deser.exp", DeserDesc("1.5e3"));
        Row("json.deser.str", DeserDesc("\"hello\\n\\t\\\"\\\\\\/\\b\\f\\u3041\""));
        Row("json.deser.emptyObj", DeserDesc("{}"));
        Row("json.deser.emptyArr", DeserDesc("[]"));
        Row("json.deser.arr", DeserDesc("[1, 2.5, \"a\", true, false, null, []]"));
        Row("json.deser.obj", DeserDesc("{\"a\":1,\"b\":{\"c\":[true,\"x\"]}}"));
        Row("json.deser.malformedObj", DeserDesc("{"));
        Row("json.deser.malformedArr", DeserDesc("[1"));
        Row("json.deser.malformedColon", DeserDesc("{\"a\"}"));
        Row("json.deser.malformedWord", DeserDesc("notjson"));
        Row("json.deser.trailingCommaArr", DeserDesc("[1, 2,]"));
        Row("json.deser.trailingCommaObj", DeserDesc("{\"a\":1,}"));

        string Ser(object obj, bool pretty = false, string indent = "  ") =>
            (string)serialize.Invoke(null, new object[] { obj, pretty, indent });

        Row("json.ser.null", Ser(null));
        Row("json.ser.delegate", Ser((Action)(() => { })));
        Row("json.ser.true", Ser(true));
        Row("json.ser.false", Ser(false));
        Row("json.ser.char", Ser('Z'));
        Row("json.ser.strEscapes", Ser("a\"b\\c\bd\fe\nf\rg\th\u3041"));
        Row("json.ser.sbyte", Ser((sbyte)-5));
        Row("json.ser.byte", Ser((byte)200));
        Row("json.ser.short", Ser((short)-1234));
        Row("json.ser.ushort", Ser((ushort)65000));
        Row("json.ser.int", Ser(42));
        Row("json.ser.uint", Ser(4000000000u));
        Row("json.ser.long", Ser(-9000000000000L));
        Row("json.ser.ulong", Ser(9000000000000UL));
        Row("json.ser.float", Ser(1.5f));
        Row("json.ser.double", Ser(3.25d));
        Row("json.ser.decimal", Ser(12.5m));
        Row("json.ser.emptyArr", Ser(new List<object>()));
        Row("json.ser.emptyObj", Ser(new Dictionary<string, object>()));
        Row("json.ser.emptyArrPretty", Ser(new List<object>(), true));
        Row("json.ser.emptyObjPretty", Ser(new Dictionary<string, object>(), true));

        var nested = new Dictionary<string, object>
        {
            ["num"] = 10,
            ["list"] = new List<object> { true, "hi", new Dictionary<string, object> { ["k"] = 2 } },
        };
        Row("json.ser.nested", Ser(nested));
        Row("json.ser.nestedPretty", Ser(nested, true));
        Row("json.ser.nestedTab", Ser(nested, true, "\t"));
        Row("json.ser.poco", Ser(new SamplePoco()));
    }

    static string DescribeJsonValue(object v)
    {
        if (v == null) return "null";
        if (v is bool b) return "bool:" + b;
        if (v is long l) return "long:" + l.ToString(CultureInfo.InvariantCulture);
        if (v is double d) return "double:" + d.ToString("R", CultureInfo.InvariantCulture);
        if (v is string s) return "str:" + s;
        if (v is List<object> list)
        {
            var sb = new StringBuilder("list[");
            for (int i = 0; i < list.Count; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append(DescribeJsonValue(list[i]));
            }
            return sb.Append(']').ToString();
        }
        if (v is Dictionary<string, object> dict)
        {
            var keys = new List<string>(dict.Keys);
            keys.Sort(StringComparer.Ordinal);
            var sb = new StringBuilder("dict{");
            for (int i = 0; i < keys.Count; i++)
            {
                if (i > 0) sb.Append(',');
                sb.Append(keys[i]).Append('=').Append(DescribeJsonValue(dict[keys[i]]));
            }
            return sb.Append('}').ToString();
        }
        return v.GetType().Name + ":" + v;
    }

    static void RecordBuildTargetConverter()
    {
        var editorAsm = typeof(EditorApplication).Assembly;
        var convType = editorAsm.GetType("UnityEditor.BuildTargetConverter", true);
        var tryConvert = convType.GetMethod("TryConvertToRuntimePlatform", k_AnyStatic);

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
        foreach (var t in targets)
        {
            var tag = t == (BuildTarget)999 ? "invalid999" : t.ToString();
            Row("btc." + tag, CatchTypeOnly(() => tryConvert.Invoke(null, new object[] { t })));
        }
    }

    static void RecordPostprocessBuildPlayer()
    {
        var editorAsm = typeof(EditorApplication).Assembly;
        var pbp = editorAsm.GetType("UnityEditor.PostprocessBuildPlayer", true);
        Row("pbp.streamingAssets", pbp.GetField("StreamingAssets", k_AnyStatic).GetValue(null));

        var addKey = pbp.GetMethod("AddProjectBootConfigKey", k_AnyStatic);
        var addKV = pbp.GetMethod("AddProjectBootConfigKeyValue", k_AnyStatic);
        var removeKey = pbp.GetMethod("RemoveProjectBootConfigKey", k_AnyStatic);
        var getKV = pbp.GetMethod("GetProjectBootConfigKeyValue", k_AnyStatic);
        var clear = pbp.GetMethod("ClearProjectBootConfigEntries", k_AnyStatic);
        var getManifest = pbp.GetMethod("GetStreamingAssetsBundleManifestPath", k_AnyStatic);

        clear.Invoke(null, null);
        object[] args = new object[] { "missing", null };
        bool foundMissing = (bool)getKV.Invoke(null, args);
        Row("pbp.boot.missing", foundMissing + "|" + (args[1] ?? "<null>"));

        addKey.Invoke(null, new object[] { "flag-only" });
        args = new object[] { "flag-only", null };
        bool foundFlag = (bool)getKV.Invoke(null, args);
        Row("pbp.boot.flag", foundFlag + "|" + (args[1] ?? "<null>"));

        addKV.Invoke(null, new object[] { "job-worker-count", "4" });
        args = new object[] { "job-worker-count", null };
        bool foundKV = (bool)getKV.Invoke(null, args);
        Row("pbp.boot.kv", foundKV + "|" + (args[1] ?? "<null>"));

        addKV.Invoke(null, new object[] { "job-worker-count", "8" });
        args = new object[] { "job-worker-count", null };
        bool foundOver = (bool)getKV.Invoke(null, args);
        Row("pbp.boot.overwrite", foundOver + "|" + (args[1] ?? "<null>"));

        Row("pbp.boot.remove1", removeKey.Invoke(null, new object[] { "job-worker-count" }));
        Row("pbp.boot.remove2", removeKey.Invoke(null, new object[] { "job-worker-count" }));

        clear.Invoke(null, null);
        args = new object[] { "flag-only", null };
        Row("pbp.boot.afterClear", getKV.Invoke(null, args) + "|" + (args[1] ?? "<null>"));

        // GetStreamingAssetsBundleManifestPath: absent vs present
        var saDir = "Assets/StreamingAssets";
        var manifest = Path.Combine(saDir, "StreamingAssets.manifest");
        bool existedBefore = Directory.Exists(saDir);
        Row("pbp.manifest.absent", getManifest.Invoke(null, null));
        try
        {
            Directory.CreateDirectory(saDir);
            File.WriteAllText(manifest, "ManifestFileVersion: 0\n");
            Row("pbp.manifest.present", getManifest.Invoke(null, null));
        }
        finally
        {
            if (File.Exists(manifest)) File.Delete(manifest);
            if (!existedBefore && Directory.Exists(saDir)) Directory.Delete(saDir, true);
        }
    }

    static void RecordEditorBuildSettings()
    {
        var ebs = typeof(EditorBuildSettings);
        var fireChanged = ebs.GetMethod("SceneListChanged", k_AnyStatic);
        var getActiveProfile = ebs.GetMethod("GetActiveBuildProfileSceneList", k_AnyStatic);
        var getIgnore = ebs.GetMethod("GetEditorBuildSettingsSceneIgnoreProfile", k_AnyStatic);
        var setIgnore = ebs.GetMethod("SetEditorBuildSettingsSceneIgnoreProfile", k_AnyStatic);

        int fired = 0;
        Action handler = () => fired++;
        EditorBuildSettings.sceneListChanged += handler;
        var savedScenes = EditorBuildSettings.scenes;
        try
        {
            fireChanged.Invoke(null, null);
            Row("ebs.sceneListChanged.fired", fired);
            var activeProfileList = getActiveProfile.Invoke(null, null);
            Row("ebs.activeProfileScenes.isNull", activeProfileList == null);

            var initIgnore = (EditorBuildSettingsScene[])getIgnore.Invoke(null, null);
            Row("ebs.ignoreProfile.initCount", initIgnore.Length);

            int firedBefore = fired;
            var replacement = new[] { new EditorBuildSettingsScene("Assets/Scenes/ProbeDummy.unity", true) };
            setIgnore.Invoke(null, new object[] { replacement });
            var afterSet = (EditorBuildSettingsScene[])getIgnore.Invoke(null, null);
            Row("ebs.ignoreProfile.afterSetCount", afterSet.Length);
            Row("ebs.ignoreProfile.afterSetPath", afterSet.Length > 0 ? afterSet[0].path : "<none>");
            Row("ebs.ignoreProfile.firedDelta", fired - firedBefore);
        }
        finally
        {
            setIgnore.Invoke(null, new object[] { savedScenes });
            EditorBuildSettings.sceneListChanged -= handler;
        }
    }

    static void RecordEditorUtility()
    {
        var eu = typeof(EditorUtility);
        var getTransformPath = eu.GetMethod("GetTransformPath", k_AnyStatic);
        var getHierarchyPath = eu.GetMethod("GetHierarchyPath", k_AnyStatic);
        var getInvalidChars = eu.GetMethod("GetInvalidFilenameChars", k_AnyStatic);
        var isWin10 = eu.GetMethod("IsWindows10OrGreater", k_AnyStatic);
        var internalMuteProp = eu.GetProperty("Internal_AudioMasterMute", k_AnyStatic);
        var audioProfProp = eu.GetProperty("audioProfilingEnabled", k_AnyStatic);
        var safeModeProp = eu.GetProperty("isInSafeMode", k_AnyStatic);
        var muteEvent = eu.GetEvent("onAudioMasterMuteWasUpdated", k_AnyStatic);

        var root = new GameObject("ProbeRoot");
        var child = new GameObject("ProbeChild");
        var leaf = new GameObject("ProbeLeaf");
        child.transform.SetParent(root.transform, false);
        leaf.transform.SetParent(child.transform, false);
        try
        {
            Row("eu.transformPath.root", getTransformPath.Invoke(null, new object[] { root.transform }));
            Row("eu.transformPath.child", getTransformPath.Invoke(null, new object[] { child.transform }));
            Row("eu.transformPath.leaf", getTransformPath.Invoke(null, new object[] { leaf.transform }));

            Row("eu.hierarchyPath.null", getHierarchyPath.Invoke(null, new object[] { null, true }));
            Row("eu.hierarchyPath.noSceneRoot", getHierarchyPath.Invoke(null, new object[] { root, false }));
            Row("eu.hierarchyPath.noSceneLeaf", getHierarchyPath.Invoke(null, new object[] { leaf, false }));
            var withScene = (string)getHierarchyPath.Invoke(null, new object[] { leaf, true });
            Row("eu.hierarchyPath.withSceneMatches", withScene == root.scene.name + "/ProbeRoot/ProbeChild/ProbeLeaf");
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(root);
        }

        Row("eu.unityExtensionsInit", EditorUtility.IsUnityExtensionsInitialized());
        Row("eu.isInSafeMode", safeModeProp.GetValue(null));
        Row("eu.audioProfilingEnabled", audioProfProp.GetValue(null));
        Row("eu.isWin10OrGreater", isWin10.Invoke(null, null));
#pragma warning disable 618
        Row("eu.extractOgg", EditorUtility.ExtractOggFile(null, ""));
#pragma warning restore 618
        var invalid = (string)getInvalidChars.Invoke(null, null);
        Row("eu.invalidFilenameChars", invalid);

        // Internal_AudioMasterMute & onAudioMasterMuteWasUpdated
        bool savedMute = EditorUtility.audioMasterMute;
        var seen = new List<bool>();
        var handlerType = muteEvent.EventHandlerType;
        Action<bool> cb = v => seen.Add(v);
        var del = Delegate.CreateDelegate(handlerType, cb.Target, cb.Method);
        muteEvent.GetAddMethod(true).Invoke(null, new object[] { del });
        try
        {
            Row("eu.mute.initMatches", (bool)internalMuteProp.GetValue(null) == savedMute);
            EditorUtility.audioMasterMute = !savedMute;
            Row("eu.mute.afterFlip", (bool)internalMuteProp.GetValue(null) == !savedMute);
            // Setting same value should not fire again
            EditorUtility.audioMasterMute = !savedMute;
            Row("eu.mute.sameNoFire", seen.Count);
            EditorUtility.audioMasterMute = savedMute;
            Row("eu.mute.eventsCount", seen.Count);
            Row("eu.mute.eventsSeq", string.Join(",", seen));
        }
        finally
        {
            muteEvent.GetRemoveMethod(true).Invoke(null, new object[] { del });
            EditorUtility.audioMasterMute = savedMute;
        }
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
        .Replace("\b", "\\b")
        .Replace("\f", "\\f")
        .Replace("\n", "\\n")
        .Replace("\r", "\\r")
        .Replace("\t", "\\t");
}
