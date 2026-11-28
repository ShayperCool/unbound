using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEditorInternal;
using UnityEngine;

public static class EditorFileIconsProbe
{
    const string Variable = "EDITOR_FILE_ICONS_OUT";
    [Serializable] struct Row { public string k; public string v; }

    [InitializeOnLoadMethod]
    static void OnLoad()
    {
        if (Environment.GetEnvironmentVariable("EDITOR_FILE_ICONS_ENGINE") == "1") Record();
    }

    public static void Record()
    {
        string output = Environment.GetEnvironmentVariable(Variable);
        if (!string.IsNullOrEmpty(output)) EditorApplication.delayCall += () => Sample(output);
    }

    static void Sample(string output)
    {
        var rows = new List<string>();
        void Add(string key, string value) => rows.Add(JsonUtility.ToJson(new Row { k = key, v = value }));
        string Description(Texture result) => result == null ? "<null>" : result.name + "|" + result.width + "x" + result.height;
        string Outcome(Func<Texture> action)
        {
            try { return Description(action()); }
            catch (Exception ex) { return (ex.InnerException ?? ex).GetType().Name; }
        }

        Add("skin", EditorGUIUtility.isProSkin.ToString());
        foreach (string ext in "cginc cs guiskin dll asmdef asmref mat physicmaterial prefab shader txt unity prefs anim meta mixer uxml uss lighting controller overridecontroller mask scenetemplate ttf otf aac flac png jps ico omf hdr fbx c4d mesh 3df mp4 dat colors particledoublecurvessigned vulkandevicefilter d3d12devicefilter asset json uabundle".Split(' '))
        {
            string path = "Assets/DoesNotExist." + ext;
            Add("find." + ext, Outcome(() => InternalEditorUtility.FindIconForFile(path)));
            Add("get." + ext, Outcome(() => InternalEditorUtility.GetIconForFile(path)));
        }

        foreach (string path in new[] { null, "", "cs", ".CS", "a.cs/", "A.PREFAB", "A.PREFAB ", "missing.CGINC", "dir.cs/file" })
        {
            Add("syntax.find." + (path ?? "<null>"), Outcome(() => InternalEditorUtility.FindIconForFile(path)));
            Add("syntax.get." + (path ?? "<null>"), Outcome(() => InternalEditorUtility.GetIconForFile(path)));
        }
        CultureInfo previous = CultureInfo.CurrentCulture;
        try
        {
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("tr-TR");
            Add("turkish.TIF", Outcome(() => InternalEditorUtility.FindIconForFile("missing.TIF")));
            Add("turkish.tif", Outcome(() => InternalEditorUtility.FindIconForFile("missing.tif")));
        }
        finally { CultureInfo.CurrentCulture = previous; }

        rows.Add("{\"k\":\"complete\",\"v\":true}");
        Directory.CreateDirectory(output);
        File.WriteAllLines(Path.Combine(output, "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }
}
