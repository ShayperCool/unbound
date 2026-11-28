using System;
using System.Collections.Generic;
using System.IO;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEditor.SpeedTree.Importer;
using UnityEngine;

public static class RemapTypeProbe
{
    [Serializable] struct Row { public string k; public string v; }

    sealed class Logged : ILogHandler
    {
        public readonly List<string> Lines = new List<string>();
        public void LogFormat(LogType type, UnityEngine.Object context, string format, params object[] args) =>
            Lines.Add(type + ":" + string.Format(format, args));
        public void LogException(Exception error, UnityEngine.Object context) =>
            Lines.Add("Exception:" + error.GetType().Name + ":" + error.Message);
    }

    [InitializeOnLoadMethod]
    static void RecordInEngine()
    {
        if (Environment.GetEnvironmentVariable("REMAP_TYPE_ENGINE") == "1") Record();
    }

    public static void Record()
    {
        string outDir = Environment.GetEnvironmentVariable("REMAP_TYPE_OUT");
        if (!string.IsNullOrEmpty(outDir)) EditorApplication.delayCall += () => Sample(outDir);
    }

    static void Sample(string outDir)
    {
        var rows = new List<string>();
        void Read(string key, Func<object> observe)
        {
            string result;
            var captured = new Logged();
            var previous = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = captured;
            try { result = observe().ToString(); }
            catch (Exception e) { result = e.GetType().Name + "|" + e.Message; }
            finally { Debug.unityLogger.logHandler = previous; }
            rows.Add(JsonUtility.ToJson(new Row { k = key, v = result }));
            rows.Add(JsonUtility.ToJson(new Row { k = key + ".logs", v = string.Join("\n", captured.Lines) }));
        }

        var baseline = (ScriptedImporter)AssetImporter.GetAtPath("Assets/default.baseremap");
        var custom = (ScriptedImporter)AssetImporter.GetAtPath("Assets/custom.customremap");
        CustomRemapProbeImporter.Calls = 0;
        Read("default.material", () => baseline.SupportsRemappedAssetType(typeof(Material)));
        Read("default.null", () => baseline.SupportsRemappedAssetType(null));
        Read("default.valueType", () => baseline.SupportsRemappedAssetType(typeof(int)));
        Read("default.thread", () => System.Threading.Tasks.Task.Run(() =>
            baseline.SupportsRemappedAssetType(typeof(Material))).GetAwaiter().GetResult());
        Read("custom.material", () => custom.SupportsRemappedAssetType(typeof(Material)));
        Read("custom.null", () => custom.SupportsRemappedAssetType(null));
        Read("custom.baseFallback", () => custom.SupportsRemappedAssetType(typeof(Mesh)));
        Read("custom.throw", () => custom.SupportsRemappedAssetType(typeof(AudioClip)));
        Read("custom.calls", () => CustomRemapProbeImporter.Calls);
        var unattached = new BaseRemapProbeImporter();
        Read("unattached.default", () => unattached.SupportsRemappedAssetType(typeof(Material)));
        var speedTree = new SpeedTree9Importer();
        Read("speedtree.material", () => speedTree.SupportsRemappedAssetType(typeof(Material)));
        Read("speedtree.mesh", () => speedTree.SupportsRemappedAssetType(typeof(Mesh)));
        Read("speedtree.null", () => speedTree.SupportsRemappedAssetType(null));

        Directory.CreateDirectory(outDir);
        rows.Add("{\"k\":\"complete\",\"v\":true}");
        File.WriteAllLines(Path.Combine(outDir, "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }
}
