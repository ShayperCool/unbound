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
        }
    }

    public static void Write() => EditorApplication.delayCall += () =>
    {
        foreach (var tag in Tags) InternalEditorUtility.AddTag(tag.Name);
        AssetDatabase.SaveAssets();
        Capture();
    };

    public static void Read() => EditorApplication.delayCall += Capture;

    public static void RecordLayerNames() => EditorApplication.delayCall += () =>
    {
        try
        {
            using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
            var ordinary = settings.FindProperty("layers").GetArrayElementAtIndex(8);
            var sorting = settings.FindProperty("m_SortingLayers").GetArrayElementAtIndex(1).FindPropertyRelative("name");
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
        var stored = settings.FindProperty("tags");
        var serialized = Enumerable.Range(0, stored.arraySize)
            .Select(i => stored.GetArrayElementAtIndex(i).stringValue).ToArray();
        var rows = Tags.Select(tag => Encode(tag.Key, tags.Contains(tag.Name) + "|" + serialized.Contains(tag.Name))).ToList();
        rows.Add(Encode("settingsBytes", Convert.ToBase64String(File.ReadAllBytes(SettingsPath))));
        Finish(rows);
    }

    static void Finish(IEnumerable<string> rows)
    {
        File.WriteAllLines(Path.Combine(Environment.GetEnvironmentVariable(Output), "values.jsonl"),
            rows.Append("{\"k\":\"complete\",\"v\":true}"));
        EditorApplication.Exit(0);
    }

    static string Encode(string key, string value) => JsonUtility.ToJson(new Row { k = key, v = value });
}
