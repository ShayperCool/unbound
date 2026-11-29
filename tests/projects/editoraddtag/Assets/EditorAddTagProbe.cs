using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;
using Object = UnityEngine.Object;

public static class EditorAddTagProbe
{
    const string Path = "ProjectSettings/TagManager.asset";
    const string Variable = "EDITOR_ADD_TAG_OUT";
    [Serializable] struct Row { public string k; public string v; }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void RecordPlay() => Record();

    [InitializeOnLoadMethod]
    static void RecordEngineEdit()
    {
        if (Environment.GetEnvironmentVariable("EDITOR_ADD_TAG_ENGINE_EDIT") == "1") Record();
    }

    public static void Record()
    {
        string output = Environment.GetEnvironmentVariable(Variable);
        if (!string.IsNullOrEmpty(output)) EditorApplication.delayCall += () => Sample(output);
    }

    static void Sample(string output)
    {
        var rows = new List<string>();
        var go = new GameObject("Tag test object");
        string before = FileBytes();
        InternalEditorUtility.AddTag("ColdFirst");
        var manager = AssetDatabase.LoadAllAssetsAtPath(Path)[0];
        var serialized = new SerializedObject(manager);
        var tags = serialized.FindProperty("tags");
        string FileBytes() => Convert.ToBase64String(File.ReadAllBytes(Path));
        string Contents() => string.Join("|", InternalEditorUtility.tags);
        void Add(string key, object v) => rows.Add(JsonUtility.ToJson(new Row { k = key, v = v?.ToString() ?? "<null>" }));

        int initialDirty = EditorUtility.GetDirtyCount(manager);
        Add("cold.sameFile", before == FileBytes());
        Add("cold.dirty", EditorUtility.IsDirty(manager));
        string WorkerOutcome(string tag)
        {
            try { InternalEditorUtility.AddTag(tag); return "ok"; }
            catch (Exception e) { return e.GetType().Name + "|" + e.Message; }
        }
        var worker = Task.Run(() => new[] { WorkerOutcome("WorkerTag"), WorkerOutcome(null) });
        if (!worker.Wait(TimeSpan.FromSeconds(10))) throw new TimeoutException("Tag worker did not complete");
        Add("thread.value", worker.Result[0]);
        Add("thread.null", worker.Result[1]);
        Add("thread.added", Array.IndexOf(InternalEditorUtility.tags, "WorkerTag") >= 0);
        Add("thread.dirtyDelta", EditorUtility.GetDirtyCount(manager) - initialDirty);
        Add("initial.playing", EditorApplication.isPlaying);
        Add("initial.tags", Contents());
        Add("initial.serialized", tags.arraySize);
        void Apply(string key, string tag)
        {
            try
            {
                InternalEditorUtility.AddTag(tag);
                Add(key + ".call", "ok");
            }
            catch (Exception e) { Add(key + ".call", e.GetType().Name); }
            Add(key + ".tags", Contents());
            Add(key + ".sameFile", before == FileBytes());
            Add(key + ".dirtySinceStart", EditorUtility.GetDirtyCount(manager) - initialDirty);
        }

        Apply("plain", "First");
        Add("plain.serializedBeforeUpdate", tags.arraySize);
        serialized.Update();
        Add("plain.serializedAfterUpdate", tags.arraySize);
        if (tags.arraySize != 0) Add("plain.serializedLastTag", tags.GetArrayElementAtIndex(tags.arraySize - 1).stringValue);
        go.tag = "First";
        Add("plain.assign", go.tag);
        Add("plain.find", GameObject.FindWithTag("First") == go);
        Apply("duplicate", "First");
        Apply("builtin", "Player");
        Apply("null", null);
        Apply("empty", "");
        Apply("case", "first");
        Apply("whitespace", "   ");
        Apply("padded", " Tag ");
        Apply("colon", "Fancy: Cat");
        Apply("hash", "Cat #pet");
        Apply("newline", "Cat\nDog");
        Apply("nonbreaking", "\u00a0");
        Apply("unicode", "Café");
        Apply("emoji", "Cat💎Dog");
        Apply("long", string.Join(" ", Enumerable.Repeat("longer", 20)));
        Apply("width.plainKeep", new string('A', 75) + " B");
        Apply("width.plainWrap", new string('A', 76) + " B");
        Apply("width.quoted", " " + new string('C', 74) + " D");
        Apply("width.escaped", "é" + new string('E', 71) + " F");
        AssetDatabase.SaveAssetIfDirty(manager);
        Add("saveOne.file", FileBytes());
        Add("saveOne.dirty", EditorUtility.IsDirty(manager));
        AssetDatabase.SaveAssets();
        Add("saveAll.file", FileBytes());
        Add("saveAll.dirty", EditorUtility.IsDirty(manager));
        Add("saveAll.held", go.tag);
        Add("saveAll.tags", Contents());

        Object.DestroyImmediate(go);
        rows.Add("{\"k\":\"complete\",\"v\":true}");
        Directory.CreateDirectory(output);
        File.WriteAllLines(System.IO.Path.Combine(output, "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }
}
