using System;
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
        }
    }

    public static void Write() => EditorApplication.delayCall += () =>
    {
        foreach (var tag in Tags) InternalEditorUtility.AddTag(tag.Name);
        AssetDatabase.SaveAssets();
        Capture();
    };

    public static void Read() => EditorApplication.delayCall += Capture;

    static void Capture()
    {
        var tags = InternalEditorUtility.tags;
        using var settings = new SerializedObject(AssetDatabase.LoadMainAssetAtPath(SettingsPath));
        var stored = settings.FindProperty("tags");
        var serialized = Enumerable.Range(0, stored.arraySize)
            .Select(i => stored.GetArrayElementAtIndex(i).stringValue).ToArray();
        var rows = Tags.Select(tag => Encode(tag.Key, tags.Contains(tag.Name) + "|" + serialized.Contains(tag.Name))).ToList();
        rows.Add(Encode("settingsBytes", Convert.ToBase64String(File.ReadAllBytes(SettingsPath))));
        rows.Add("{\"k\":\"complete\",\"v\":true}");
        File.WriteAllLines(Path.Combine(Environment.GetEnvironmentVariable(Output), "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }

    static string Encode(string key, string value) => JsonUtility.ToJson(new Row { k = key, v = value });
}
