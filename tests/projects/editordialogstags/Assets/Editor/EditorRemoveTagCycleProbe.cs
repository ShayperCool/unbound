using System;
using System.IO;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEditorInternal;
using UnityEngine;

public static class EditorRemoveTagCycleProbe
{
    const string Output = "EDITOR_REMOVE_TAG_CYCLE_OUT";
    const string SettingsPath = "ProjectSettings/TagManager.asset";

    [Serializable]
    struct Row { public string k; public string v; }

    [InitializeOnLoadMethod]
    static void Observe()
    {
        if (Environment.GetEnvironmentVariable(Output) != null)
            EditorApplication.playModeStateChanged += OnPlayModeChanged;
        if (Environment.GetEnvironmentVariable("EDITOR_REMOVE_TAG_CYCLE_ENGINE") == "1")
            EditorApplication.delayCall += Record;
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        var output = Environment.GetEnvironmentVariable(Output);
        InternalEditorUtility.AddTag("KeepInEdit");
        InternalEditorUtility.AddTag("RemoveInPlay");
        InternalEditorUtility.AddTag("RemoveInEdit");
        AssetDatabase.SaveAssets();
        Snapshot(output, "edit.seeded");
        InternalEditorUtility.RemoveTag("RemoveInEdit");
        Snapshot(output, "edit.removedPending");
        EditorApplication.EnterPlaymode();
    }

    static void OnPlayModeChanged(PlayModeStateChange change)
    {
        var output = Environment.GetEnvironmentVariable(Output);
        if (change == PlayModeStateChange.EnteredPlayMode) EditorApplication.delayCall += () =>
        {
            Snapshot(output, "play.initial");
            InternalEditorUtility.RemoveTag("RemoveInPlay");
            Snapshot(output, "play.removed");
            AssetDatabase.SaveAssets();
            Snapshot(output, "play.saved");
            File.WriteAllText(Path.Combine(output, "leaving"), "");
            EditorApplication.ExitPlaymode();
        };
        if (change == PlayModeStateChange.EnteredEditMode && File.Exists(Path.Combine(output, "leaving")))
            EditorApplication.delayCall += () =>
            {
                Snapshot(output, "edit.afterPlay");
                AssetDatabase.SaveAssets();
                Snapshot(output, "edit.afterSave");
                File.AppendAllLines(Path.Combine(output, "values.jsonl"), new[] { "{\"k\":\"complete\",\"v\":true}" });
                EditorApplication.Exit(0);
            };
    }

    static void Snapshot(string output, string key)
    {
        var manager = AssetDatabase.LoadAllAssetsAtPath(SettingsPath)[0];
        using var serialized = new SerializedObject(manager);
        var tags = serialized.FindProperty("tags");
        var serializedTags = new string[tags.arraySize];
        for (int i = 0; i < serializedTags.Length; i++) serializedTags[i] = tags.GetArrayElementAtIndex(i).stringValue;
        string value = string.Join("|",
            EditorApplication.isPlaying,
            EditorUtility.IsDirty(manager),
            EditorUtility.GetDirtyCount(manager),
            string.Join(",", InternalEditorUtility.tags),
            string.Join(",", serializedTags),
            Convert.ToBase64String(File.ReadAllBytes(SettingsPath)));
        Directory.CreateDirectory(output);
        File.AppendAllLines(Path.Combine(output, "values.jsonl"), new[] { JsonUtility.ToJson(new Row { k = key, v = value }) });
    }
}
