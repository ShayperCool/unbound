using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;

public static class EditorAddTagReopenProbe
{
    const string Output = "EDITOR_ADD_TAG_REOPEN_OUT";
    const string SettingsPath = "ProjectSettings/TagManager.asset";

    static readonly (string Key, string Name)[] Tags = {
        ("multilineHash", "Hash\n#Tail"),
        ("wrappedHash", new string('A', 76) + " #tail"),
        ("literalNull", "null"),
        ("literalTilde", "~"),
        ("supplementary", "Tag💎"),
        ("nonbreaking", "Tag\u00a0"),
    };

    [Serializable]
    struct Row { public string k; public string v; }

    [InitializeOnLoadMethod]
    static void RecordEngine()
    {
        switch (Environment.GetEnvironmentVariable("EDITOR_ADD_TAG_REOPEN_ENGINE"))
        {
            case "write": Write(); break;
            case "read": Read(); break;
            case "layers": RecordLayerNames(); break;
            case "continuations-write": WriteContinuations(); break;
            case "continuations-read": ReadContinuations(); break;
        }
    }

    public static void Write() => EditorApplication.delayCall += () =>
    {
        foreach (var tag in Tags) InternalEditorUtility.AddTag(tag.Name);
        AssetDatabase.SaveAssets();
        Capture();
    };

    public static void Read() => EditorApplication.delayCall += Capture;

    static readonly string LongSortingName = new string('W', 76) + " #sort";

    public static void WriteContinuations() => EditorApplication.delayCall += () =>
    {
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        var live = InternalEditorUtility.tags;
        bool allLive = ReadTags(settings).All(live.Contains);
        SortingName(settings).stringValue = LongSortingName;
        settings.ApplyModifiedProperties();
        AssetDatabase.SaveAssets();
        CaptureContinuations(allLive);
    };

    public static void ReadContinuations() => EditorApplication.delayCall += () => CaptureContinuations();

    static SerializedProperty SortingName(SerializedObject settings) =>
        settings.FindProperty("m_SortingLayers").GetArrayElementAtIndex(1).FindPropertyRelative("name");

    static void CaptureContinuations(bool? liveBeforeWrite = null)
    {
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        var serialized = ReadTags(settings);
        var liveTags = InternalEditorUtility.tags;
        var lines = File.ReadAllLines(SettingsPath);
        int sorting = Array.FindIndex(lines, line => line.StartsWith("  - name: WWWW", StringComparison.Ordinal));
        Finish(new[] {
            Encode("tags.serialized", string.Join("|", serialized)),
            Encode("tags.allLive", (liveBeforeWrite ?? serialized.All(liveTags.Contains)).ToString()),
            Encode("sorting.name", SortingLayer.IDToName(42) + "|" + SortingLayer.NameToID(LongSortingName) + "|" + SortingName(settings).stringValue),
            Encode("sorting.lines", sorting < 0 ? "" : string.Join("\n", lines.Skip(sorting).Take(2))),
        });
    }

    public static void RecordLayerNames() => EditorApplication.delayCall += () =>
    {
        try
        {
            using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
            var ordinary = settings.FindProperty("layers").GetArrayElementAtIndex(8);
            var sorting = SortingName(settings);
            var rendering = settings.FindProperty("m_RenderingLayers").GetArrayElementAtIndex(1);
            Finish(new[] {
                Encode("layer", LayerMask.NameToLayer("null") + "|" + LayerMask.LayerToName(8) + "|" + ordinary.stringValue),
                Encode("sorting", SortingLayer.NameToID("null") + "|" + SortingLayer.IDToName(42) + "|" + sorting.stringValue),
                Encode("rendering", RenderingLayerMask.NameToRenderingLayer("~") + "|" + RenderingLayerMask.RenderingLayerToName(1) + "|" + rendering.stringValue),
            });
        }
        catch (Exception error)
        {
            Debug.LogException(error);
            EditorApplication.Exit(1);
        }
    };

    static void Capture()
    {
        var tags = InternalEditorUtility.tags;
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        var serialized = ReadTags(settings);
        var rows = Tags.Select(tag => Encode(tag.Key, tags.Contains(tag.Name) + "|" + serialized.Contains(tag.Name))).ToList();
        rows.Add(Encode("settingsBytes", Convert.ToBase64String(File.ReadAllBytes(SettingsPath))));
        Finish(rows);
    }

    static string[] ReadTags(SerializedObject settings)
    {
        var stored = settings.FindProperty("tags");
        return Enumerable.Range(0, stored.arraySize).Select(i => stored.GetArrayElementAtIndex(i).stringValue).ToArray();
    }

    static void Finish(IEnumerable<string> rows)
    {
        File.WriteAllLines(Path.Combine(Environment.GetEnvironmentVariable(Output), "values.jsonl"),
            rows.Append("{\"k\":\"complete\",\"v\":true}"));
        EditorApplication.Exit(0);
    }

    static string Encode(string key, string value) => JsonUtility.ToJson(new Row { k = key, v = value });
}
