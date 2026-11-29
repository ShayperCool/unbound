using System;
using System.IO;
using System.Linq;
using System.Reflection;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEditor.Rendering;
using UnityEditorInternal;
using UnityEngine;

public static class EditorAddTagCycleProbe
{
    const string Output = "EDITOR_ADD_TAG_CYCLE_OUT";
    const string SettingsPath = "ProjectSettings/TagManager.asset";
    const string Tag = "Play tag boundary";
    const string EditTag = "Pending Edit tag";
    const string Layer = "Play layer boundary";
    const string PlaySortingLayer = "Play sorting boundary";
    const int SortingId = 861107;
    const int ReplacedSortingId = 861109;
    const string RenderingLayer = "Play rendering layer boundary";
    const string RenamedRenderingLayer = "Renamed Play rendering layer";

    [Serializable]
    struct Row { public string k; public string v; }

    [InitializeOnLoadMethod]
    static void Observe()
    {
        if (Environment.GetEnvironmentVariable(Output) != null)
            EditorApplication.playModeStateChanged += OnPlayModeChanged;
        if (Environment.GetEnvironmentVariable("EDITOR_ADD_TAG_CYCLE_ENGINE") == "1")
            EditorApplication.delayCall += Record;
    }

    public static void Record()
    {
        EditorSceneManager.OpenScene("Assets/Scenes/Probe.unity");
        var output = Environment.GetEnvironmentVariable(Output);
        Snapshot(output, "edit.initial");
        InternalEditorUtility.AddTag(EditTag);
        Snapshot(output, "edit.added");
        EditorApplication.EnterPlaymode();
    }

    static void OnPlayModeChanged(PlayModeStateChange change)
    {
        var output = Environment.GetEnvironmentVariable(Output);
        if (change == PlayModeStateChange.EnteredPlayMode) EditorApplication.delayCall += () =>
        {
            Snapshot(output, "play.initial");
            InternalEditorUtility.AddTag(Tag);
            Snapshot(output, "play.added");
            AssetDatabase.SaveAssets();
            Snapshot(output, "play.saved");

            var obj = AssetDatabase.LoadMainAssetAtPath(SettingsPath);
            using var settings = new SerializedObject(obj);
            settings.FindProperty("layers").GetArrayElementAtIndex(10).stringValue = Layer;
            LayerSnapshot(output, "play.genericLayer", settings.ApplyModifiedProperties());
            LayerSnapshot(output, "play.renderingLayerAdd", RenderPipelineEditorUtility.TryAddRenderingLayerName(RenderingLayer));
            int index = RenderingLayerMask.NameToRenderingLayer(RenderingLayer);
            LayerSnapshot(output, "play.renderingLayerRename", RenderPipelineEditorUtility.TrySetRenderingLayerName(index, RenamedRenderingLayer));
            LayerSnapshot(output, "play.renderingLayerRemove", RenderPipelineEditorUtility.TryRemoveLastRenderingLayerName());
            LayerSnapshot(output, "play.renderingLayerRetained", RenderPipelineEditorUtility.TryAddRenderingLayerName(RenderingLayer));
            settings.Update();
            var sortingLayers = settings.FindProperty("m_SortingLayers");
            int slot = sortingLayers.arraySize;
            sortingLayers.arraySize++;
            var added = sortingLayers.GetArrayElementAtIndex(slot);
            added.FindPropertyRelative("name").stringValue = PlaySortingLayer;
            added.FindPropertyRelative("uniqueID").intValue = SortingId;
            SortSnapshot(output, "play.sortingAdded", settings.ApplyModifiedProperties());

            var id = settings.FindProperty("m_SortingLayers").GetArrayElementAtIndex(slot).FindPropertyRelative("uniqueID");
            typeof(SerializedProperty).GetProperty("allLongValues", BindingFlags.Instance | BindingFlags.NonPublic)
                .SetValue(id, new long[] { ReplacedSortingId });
            SortSnapshot(output, "play.sortingPerTarget", true);
            File.WriteAllText(Path.Combine(output, "leaving"), "");
            EditorApplication.ExitPlaymode();
        };
        if (change == PlayModeStateChange.EnteredEditMode && File.Exists(Path.Combine(output, "leaving")))
            EditorApplication.delayCall += () =>
            {
                Snapshot(output, "edit.afterPlay");
                AssetDatabase.SaveAssets();
                Snapshot(output, "edit.saved");
                LayerSnapshot(output, "edit.layers", true);
                SortSnapshot(output, "edit.sorting", true);
                File.AppendAllLines(Path.Combine(output, "values.jsonl"), new[] { "{\"k\":\"complete\",\"v\":true}" });
                EditorApplication.Exit(0);
            };
    }

    static void Snapshot(string output, string key)
    {
        var obj = AssetDatabase.LoadMainAssetAtPath(SettingsPath);
        string result = Application.isPlaying + "|" + InternalEditorUtility.tags.Contains(Tag) + "|"
            + EditorUtility.IsDirty(obj) + "|" + File.ReadAllText(SettingsPath).Contains(Tag)
            + "|" + InternalEditorUtility.tags.Contains(EditTag) + "|" + File.ReadAllText(SettingsPath).Contains(EditTag)
            + "|" + EditorUtility.GetDirtyCount(obj);
        Write(output, key, result);
    }

    static void LayerSnapshot(string output, string key, bool applied)
    {
        var obj = AssetDatabase.LoadMainAssetAtPath(SettingsPath);
        string file = File.ReadAllText(SettingsPath);
        string result = applied + "|" + LayerMask.LayerToName(10)
            + "|" + RenderingLayerMask.NameToRenderingLayer(RenderingLayer)
            + "|" + RenderingLayerMask.NameToRenderingLayer(RenamedRenderingLayer)
            + "|" + EditorUtility.GetDirtyCount(obj)
            + "|" + file.Contains(Layer) + "|" + file.Contains(RenderingLayer) + "|" + file.Contains(RenamedRenderingLayer);
        Write(output, key, result);
    }

    static void SortSnapshot(string output, string key, bool applied)
    {
        var obj = AssetDatabase.LoadMainAssetAtPath(SettingsPath);
        using var settings = new SerializedObject(obj);
        var layers = settings.FindProperty("m_SortingLayers");
        var ids = Enumerable.Range(0, layers.arraySize)
            .Select(i => layers.GetArrayElementAtIndex(i).FindPropertyRelative("uniqueID").longValue);
        string result = applied + "|" + SortingLayer.NameToID(PlaySortingLayer) + "|" + SortingLayer.IsValid(SortingId)
            + "|" + SortingLayer.IsValid(ReplacedSortingId) + "|" + string.Join(",", ids)
            + "|" + EditorUtility.GetDirtyCount(obj) + "|" + File.ReadAllText(SettingsPath).Contains(PlaySortingLayer);
        Write(output, key, result);
    }

    static void Write(string output, string key, string result)
    {
        Directory.CreateDirectory(output);
        File.AppendAllLines(Path.Combine(output, "values.jsonl"),
            new[] { JsonUtility.ToJson(new Row { k = key, v = result }) });
    }
}
