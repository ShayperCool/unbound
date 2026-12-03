using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using NUnit.Framework;
using UnityEditor;
using UnityEditor.Presets;
using UnityEditor.SceneManagement;
using UnityEngine;

[InitializeOnLoad]
public static class DefaultPresetsProbe
{
    const string Variable = "DEFAULT_PRESETS_OUT";
    const string ProfileVariable = "DEFAULT_PRESETS_PROFILE";
    static readonly byte[] PngBytes = Convert.FromBase64String(
        "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAAL0lEQVR42hXKMQEAMBACMYQhjBFR+PtepyyR1Fq94FByz26DQymMMHD5Y4wxcPgAuL0fObgpuyQAAAAASUVORK5CYII=");

    static bool s_PlayStarted;
    static StreamWriter s_Out;

    static DefaultPresetsProbe()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        EditorApplication.update += TickPlay;
    }

    public static void RecordPlay()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        EditorApplication.EnterPlaymode();
    }

    static void TickPlay()
    {
        if (s_PlayStarted || !EditorApplication.isPlaying) return;
        s_PlayStarted = true;
        EditorApplication.update -= TickPlay;
        Run("play");
        EditorApplication.Exit(0);
    }

    static string Escape(string value) =>
        (value ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r").Replace("\t", "\\t");

    static void Row(string key, string value) =>
        s_Out.Write("{\"k\":\"" + Escape(key) + "\",\"v\":\"" + Escape(value) + "\"}\n");

    static void Try(string key, Func<string> action)
    {
        string result;
        try { result = action(); }
        catch (Exception e) { result = "throws " + e.GetType().FullName + ": " + e.Message; }
        Row(key, result);
    }

    static string Vec(Vector3 v) =>
        string.Format(CultureInfo.InvariantCulture, "({0:0.##},{1:0.##},{2:0.##})", v.x, v.y, v.z);

    static string BoxSummary(BoxCollider b) =>
        b == null ? "null" : $"size={Vec(b.size)} center={Vec(b.center)} trigger={b.isTrigger}";

    static string Names(Preset[] presets) =>
        presets == null ? "null" : "[" + string.Join(",", presets.Select(p => p == null ? "null" : p.name)) + "]";

    static string TexSummary(string path)
    {
        var ti = AssetImporter.GetAtPath(path) as TextureImporter;
        if (ti == null) return "null";
        string meta = File.Exists(path + ".meta") ? File.ReadAllText(path + ".meta") : "";
        string metaReadable = MetaVal(meta, "isReadable");
        string metaMip = MetaVal(meta, "enableMipMap");
        string metaFilter = MetaVal(meta, "filterMode");
        string metaPpu = MetaVal(meta, "spritePixelsToUnits");
        return $"imp(r={ti.isReadable},m={ti.mipmapEnabled},f={ti.filterMode},ppu={ti.spritePixelsPerUnit}) meta(r={metaReadable},m={metaMip},f={metaFilter},ppu={metaPpu})";
    }

    static string TuneSummary(string path)
    {
        var dp = AssetImporter.GetAtPath(path) as DefaultPresetImporter;
        var asset = AssetDatabase.LoadAssetAtPath<TextAsset>(path);
        string meta = File.Exists(path + ".meta") ? File.ReadAllText(path + ".meta") : "";
        return $"imp(scale={dp?.scale},tag={dp?.tag}) asset={asset?.text} meta(scale={MetaVal(meta, "scale")},tag={MetaVal(meta, "tag")})";
    }

    static string MetaVal(string meta, string key)
    {
        foreach (var raw in meta.Split('\n'))
        {
            var line = raw.Trim();
            if (line.StartsWith(key + ":", StringComparison.Ordinal))
                return line.Substring(key.Length + 1).Trim();
        }
        return "<none>";
    }

    public static void Run(string mode)
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        s_Out = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false));
        try
        {
            string profile = Environment.GetEnvironmentVariable(ProfileVariable) ?? "";
            if (profile == "legacy-v1")
            {
                if (mode == "edit") RecordLegacyV1Meta();
                RecordObjects(mode);
                if (mode == "edit") RecordImports(mode);
            }
            else
            {
                RecordObjects(mode);
                if (mode == "edit")
                {
                    RecordFilters(mode);
                    RecordImports(mode);
                }
            }
        }
        catch (Exception e)
        {
            Row(mode + ".aborted", e.GetType().FullName + ": " + e.Message);
        }
        s_Out.Write("{\"k\":\"complete\",\"v\":true}\n");
        s_Out.Dispose();
    }

    static string DefaultPresetSummary(DefaultPreset[] list) =>
        list == null ? "null" : "[" + string.Join(",", list.Select(d => $"{(d.preset == null ? "null" : d.preset.name)}|f={d.filter ?? "<null>"}|e={d.enabled}")) + "]";

    static void RecordLegacyV1Meta()
    {
        string pmPath = "ProjectSettings/PresetManager.asset";
        string text = File.Exists(pmPath) ? File.ReadAllText(pmPath) : "";
        Row("v1.disk.hasDefaultList", text.Contains("m_DefaultList:").ToString());
        Row("v1.disk.hasDefaultPresets", text.Contains("m_DefaultPresets:").ToString());
        Row("v1.disk.hasSerializedV2", text.Contains("serializedVersion: 2").ToString());

        var pmObj = AssetDatabase.LoadMainAssetAtPath(pmPath);
        if (pmObj != null)
        {
            using (var so = new SerializedObject(pmObj))
            {
                var dpProp = so.FindProperty("m_DefaultPresets");
                var dlProp = so.FindProperty("m_DefaultList");
                Row("v1.so.defaultListNull", (dlProp == null).ToString());
                Row("v1.so.defaultPresetsSize", dpProp != null ? dpProp.arraySize.ToString(CultureInfo.InvariantCulture) : "null");
                if (dpProp != null && dpProp.arraySize > 0)
                {
                    var first = dpProp.GetArrayElementAtIndex(0);
                    Row("v1.so.firstNativeTypeID", first.FindPropertyRelative("first.m_NativeTypeID").intValue.ToString(CultureInfo.InvariantCulture));
                    var second = first.FindPropertyRelative("second");
                    Row("v1.so.firstPresetCount", second.arraySize.ToString(CultureInfo.InvariantCulture));
                    if (second.arraySize > 0)
                    {
                        var item0 = second.GetArrayElementAtIndex(0);
                        Row("v1.so.firstFilter", item0.FindPropertyRelative("m_Filter").stringValue);
                        Row("v1.so.firstDisabled", item0.FindPropertyRelative("m_Disabled").boolValue.ToString());
                    }
                }
            }
        }
        AssetDatabase.SaveAssets();
        Row("v1.disk.unchangedAfterSave", (File.Exists(pmPath) && File.ReadAllText(pmPath) == text).ToString());

        var types = Preset.GetAllDefaultTypes();
        Row("v1.api.allTypes", string.Join(",", types.Select(t => t.GetManagedTypeName()).OrderBy(s => s, StringComparer.Ordinal)));

        var probeGo = new GameObject("V1ApiProbe");
        try
        {
            var box = probeGo.AddComponent<BoxCollider>();
            var beh = probeGo.AddComponent<PresetBehaviour>();
            Row("v1.api.boxDefaults", DefaultPresetSummary(Preset.GetDefaultPresetsForType(new PresetType(box))));
            Row("v1.api.behDefaults", DefaultPresetSummary(Preset.GetDefaultPresetsForType(new PresetType(beh))));
            Row("v1.api.transformDefaults", DefaultPresetSummary(Preset.GetDefaultPresetsForType(new PresetType(probeGo.transform))));
            var ti = AssetImporter.GetAtPath("Assets/Textures/Existing.png");
            Row("v1.api.texDefaults", DefaultPresetSummary(Preset.GetDefaultPresetsForType(new PresetType(ti))));
            var dp = AssetImporter.GetAtPath("Assets/Tunes/Existing.dp");
            Row("v1.api.tuneDefaults", DefaultPresetSummary(Preset.GetDefaultPresetsForType(new PresetType(dp))));
        }
        finally { UnityEngine.Object.DestroyImmediate(probeGo); }
    }

    static void RecordObjects(string mode)
    {
        var addedSnapshots = new List<string>();
        Action<Component> onAdded = c =>
        {
            string info = c switch
            {
                Transform t => $"Transform:pos={Vec(t.localPosition)} scale={Vec(t.localScale)}",
                BoxCollider b => "BoxCollider:" + BoxSummary(b),
                PresetBehaviour pb => "PresetBehaviour:" + pb.Summary(),
                NeedsBoxBehaviour nb => "NeedsBox:" + nb.note,
                _ => c.GetType().Name,
            };
            addedSnapshots.Add(info);
        };
        ObjectFactory.componentWasAdded += onAdded;
        var cleanup = new List<UnityEngine.Object>();
        try
        {
            // 1. ObjectFactory.CreateGameObject with matching Hero* filter
            addedSnapshots.Clear();
            var hero = ObjectFactory.CreateGameObject("HeroRoot", typeof(BoxCollider), typeof(PresetBehaviour));
            cleanup.Add(hero);
            Row(mode + ".factory.hero.transform", $"pos={Vec(hero.transform.localPosition)} scale={Vec(hero.transform.localScale)}");
            Row(mode + ".factory.hero.box", BoxSummary(hero.GetComponent<BoxCollider>()));
            Row(mode + ".factory.hero.beh", hero.GetComponent<PresetBehaviour>().Summary());
            Row(mode + ".factory.hero.events", string.Join(" | ", addedSnapshots));

            // 2. ObjectFactory.CreateGameObject with non-matching PlainRoot name
            addedSnapshots.Clear();
            var plain = ObjectFactory.CreateGameObject("PlainRoot", typeof(BoxCollider), typeof(PresetBehaviour));
            cleanup.Add(plain);
            Row(mode + ".factory.plain.transform", $"pos={Vec(plain.transform.localPosition)} scale={Vec(plain.transform.localScale)}");
            Row(mode + ".factory.plain.box", BoxSummary(plain.GetComponent<BoxCollider>()));
            Row(mode + ".factory.plain.beh", plain.GetComponent<PresetBehaviour>().Summary());

            // 3. ObjectFactory.AddComponent with RequireComponent(typeof(BoxCollider))
            addedSnapshots.Clear();
            var reqHost = new GameObject("HeroReq");
            cleanup.Add(reqHost);
            ObjectFactory.AddComponent<NeedsBoxBehaviour>(reqHost);
            Row(mode + ".factory.require.box", BoxSummary(reqHost.GetComponent<BoxCollider>()));
            Row(mode + ".factory.require.events", string.Join(" | ", addedSnapshots));

            // 3b. ObjectFactory.AddComponent<PresetBehaviour> on an already-active GameObject
            addedSnapshots.Clear();
            var activeHost = new GameObject("HeroActive");
            cleanup.Add(activeHost);
            var activeBeh = ObjectFactory.AddComponent<PresetBehaviour>(activeHost);
            Row(mode + ".factory.activeAdd.beh", activeBeh.Summary());
            Row(mode + ".factory.activeAdd.events", string.Join(" | ", addedSnapshots));

            // 4. ObjectFactory.CreateInstance<PresetScriptable>()
            var so = ObjectFactory.CreateInstance<PresetScriptable>();
            cleanup.Add(so);
            Row(mode + ".factory.scriptable", so.Summary());
            Row(mode + ".factory.scriptable.lifecycle", so.LifecycleSummary());

            // 5. ObjectFactory.CreatePrimitive(PrimitiveType.Cube)
            var prim = ObjectFactory.CreatePrimitive(PrimitiveType.Cube);
            cleanup.Add(prim);
            Row(mode + ".factory.primitive.box", BoxSummary(prim.GetComponent<BoxCollider>()));

            // 6. Runtime API negative controls (must NOT apply default presets)
            var rtGo = new GameObject("HeroRuntime");
            cleanup.Add(rtGo);
            var rtBox = rtGo.AddComponent<BoxCollider>();
            var rtBeh = rtGo.AddComponent<PresetBehaviour>();
            var rtSo = ScriptableObject.CreateInstance<PresetScriptable>();
            cleanup.Add(rtSo);
            Row(mode + ".runtime.transform", $"pos={Vec(rtGo.transform.localPosition)} scale={Vec(rtGo.transform.localScale)}");
            Row(mode + ".runtime.box", BoxSummary(rtBox));
            Row(mode + ".runtime.beh", rtBeh.Summary());
            Row(mode + ".runtime.scriptable", rtSo.Summary());
            Row(mode + ".runtime.scriptable.lifecycle", rtSo.LifecycleSummary());
        }
        finally
        {
            ObjectFactory.componentWasAdded -= onAdded;
            foreach (var o in cleanup) if (o != null) UnityEngine.Object.DestroyImmediate(o);
        }
    }

    static void RecordFilters(string mode)
    {
        var cleanup = new List<UnityEngine.Object>();
        try
        {
            // Component filter matrix on SphereCollider
            var cases = new[] { "HeroUnit", "heroLower", "Item1", "Item12", "My Hero Sub Item", "Hero/Slash", "Sub/HeroUnit", "Plain" };
            foreach (var name in cases)
            {
                var go = new GameObject(name);
                cleanup.Add(go);
                var sp = go.AddComponent<SphereCollider>();
                Try($"{mode}.filter.comp.{name}", () => Names(Preset.GetDefaultPresetsForObject(sp)));
            }

            // AssetImporter filter matrix on TextureImporter & DefaultPresetImporter
            foreach (var path in new[]
            {
                "Assets/Textures/Hero.png",
                "Assets/Textures/Sub/Icon.png",
                "Assets/Textures/Sub/Deep/Map.png",
                "Assets/Other/Hero.png",
                "Assets/Tunes/One.dp",
                "Assets/Tunes/Sub/Two.dp",
                "Assets/Filters/Hero.fp",
                "Assets/Filters/Sub/HeroChild.fp",
                "Assets/Filters/Sub/Icon.fp",
                "Assets/Filters/Other/Hero.fp",
            })
            {
                Try($"{mode}.filter.asset.{path}", () => Names(Preset.GetDefaultPresetsForObject(AssetImporter.GetAtPath(path))));
            }

            // ScriptableObject filter matrix (in-memory unnamed, in-memory named, asset MyData, asset OtherData)
            var memUnnamed = ScriptableObject.CreateInstance<PresetScriptable>();
            cleanup.Add(memUnnamed);
            var memNamed = ScriptableObject.CreateInstance<PresetScriptable>();
            memNamed.name = "MyMemory";
            cleanup.Add(memNamed);
            var myAsset = AssetDatabase.LoadAssetAtPath<PresetScriptable>("Assets/Data/MyData.asset");
            var otherAsset = AssetDatabase.LoadAssetAtPath<PresetScriptable>("Assets/Data/OtherData.asset");
            Try($"{mode}.filter.so.memUnnamed", () => Names(Preset.GetDefaultPresetsForObject(memUnnamed)));
            Try($"{mode}.filter.so.memNamed", () => Names(Preset.GetDefaultPresetsForObject(memNamed)));
            Try($"{mode}.filter.so.myAsset", () => Names(Preset.GetDefaultPresetsForObject(myAsset)));
            Try($"{mode}.filter.so.otherAsset", () => Names(Preset.GetDefaultPresetsForObject(otherAsset)));
        }
        finally
        {
            foreach (var o in cleanup) if (o != null) UnityEngine.Object.DestroyImmediate(o);
        }
    }

    static void RecordImports(string mode)
    {
        // 1. Existing assets (had .meta before project open): untouched
        Row(mode + ".import.existing.tex", TexSummary("Assets/Textures/Existing.png"));
        Row(mode + ".import.existing.tune", TuneSummary("Assets/Tunes/Existing.dp"));

        // 2. Startup new assets (staged without .meta before opening project)
        Row(mode + ".import.startup.tex", TexSummary("Assets/Textures/StartupFresh.png"));
        Row(mode + ".import.startup.texSub", TexSummary("Assets/Textures/Sub/StartupSub.png"));
        Row(mode + ".import.startup.tune", TuneSummary("Assets/Tunes/StartupFresh.dp"));

        // 3. Session ImportAsset of new files without .meta
        DefaultPresetImportLog.Events.Clear();
        File.WriteAllBytes("Assets/Textures/Fresh.png", PngBytes);
        AssetDatabase.ImportAsset("Assets/Textures/Fresh.png");
        Row(mode + ".import.fresh.tex", TexSummary("Assets/Textures/Fresh.png"));
        Row(mode + ".import.fresh.tex.events", string.Join(" | ", DefaultPresetImportLog.Events));

        DefaultPresetImportLog.Events.Clear();
        File.WriteAllBytes("Assets/Textures/Sub/FreshSub.png", PngBytes);
        AssetDatabase.ImportAsset("Assets/Textures/Sub/FreshSub.png");
        Row(mode + ".import.fresh.texSub", TexSummary("Assets/Textures/Sub/FreshSub.png"));
        Row(mode + ".import.fresh.texSub.events", string.Join(" | ", DefaultPresetImportLog.Events));

        DefaultPresetImportLog.Events.Clear();
        File.WriteAllBytes("Assets/Other/FreshOther.png", PngBytes);
        AssetDatabase.ImportAsset("Assets/Other/FreshOther.png");
        Row(mode + ".import.fresh.texOther", TexSummary("Assets/Other/FreshOther.png"));
        Row(mode + ".import.fresh.texOther.events", string.Join(" | ", DefaultPresetImportLog.Events));

        DefaultPresetImportLog.Events.Clear();
        File.WriteAllText("Assets/Tunes/Fresh.dp", "fresh\n");
        AssetDatabase.ImportAsset("Assets/Tunes/Fresh.dp");
        Row(mode + ".import.fresh.tune", TuneSummary("Assets/Tunes/Fresh.dp"));
        Row(mode + ".import.fresh.tune.events", string.Join(" | ", DefaultPresetImportLog.Events));

        DefaultPresetImportLog.Events.Clear();
        File.WriteAllText("Assets/Tunes/Sub/FreshSub.dp", "freshsub\n");
        AssetDatabase.ImportAsset("Assets/Tunes/Sub/FreshSub.dp");
        Row(mode + ".import.fresh.tuneSub", TuneSummary("Assets/Tunes/Sub/FreshSub.dp"));
        Row(mode + ".import.fresh.tuneSub.events", string.Join(" | ", DefaultPresetImportLog.Events));

        // 4. Session Refresh of new files without .meta
        DefaultPresetImportLog.Events.Clear();
        File.WriteAllBytes("Assets/Textures/Refreshed.png", PngBytes);
        File.WriteAllText("Assets/Tunes/Refreshed.dp", "refreshed\n");
        AssetDatabase.Refresh();
        Row(mode + ".import.refreshed.tex", TexSummary("Assets/Textures/Refreshed.png"));
        Row(mode + ".import.refreshed.tune", TuneSummary("Assets/Tunes/Refreshed.dp"));

        // 5. Reimport existing asset after user edits: importSettingsMissing is False and defaults NOT re-applied
        var ti = (TextureImporter)AssetImporter.GetAtPath("Assets/Textures/Fresh.png");
        ti.isReadable = false;
        ti.filterMode = FilterMode.Point;
        ti.SaveAndReimport();
        DefaultPresetImportLog.Events.Clear();
        AssetDatabase.ImportAsset("Assets/Textures/Fresh.png", ImportAssetOptions.ForceUpdate);
        Row(mode + ".import.reimport.tex", TexSummary("Assets/Textures/Fresh.png"));
        Row(mode + ".import.reimport.tex.events", string.Join(" | ", DefaultPresetImportLog.Events));
    }
}

public class DefaultPresetsEditTests
{
    [Test]
    public void RecordDefaultPresetsInEditMode()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable("DEFAULT_PRESETS_OUT"))) return;
        DefaultPresetsProbe.Run("edit");
    }
}
