#pragma warning disable 0618
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using UnityEditor;
using UnityEngine;

public static class TexturePlatformNamesProbe
{
    [Serializable] struct Row { public string k; public string v; }

    sealed class Logs : ILogHandler
    {
        internal readonly List<string> Lines = new List<string>();
        public void LogFormat(LogType type, UnityEngine.Object context, string format, params object[] args) =>
            Lines.Add(type + ":" + string.Format(format, args));
        public void LogException(Exception e, UnityEngine.Object context) =>
            Lines.Add("Exception:" + e.GetType().Name + ":" + e.Message);
    }

    [InitializeOnLoadMethod]
    static void RecordInEngine()
    {
        if (Environment.GetEnvironmentVariable("TEXTURE_PLATFORM_NAMES_ENGINE") == "1") Record();
    }

    public static void Record()
    {
        string output = Environment.GetEnvironmentVariable("TEXTURE_PLATFORM_NAMES_OUT");
        if (!string.IsNullOrEmpty(output)) EditorApplication.delayCall += () => Sample(output);
    }

    static void Sample(string output)
    {
        var rows = new List<string>();
        void Put(string key, object value) =>
            rows.Add(JsonUtility.ToJson(new Row { k = key, v = value?.ToString() ?? "null" }));
        void Read(string key, Func<object> probe)
        {
            var capture = new Logs();
            var prior = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = capture;
            try { Put(key, probe()); }
            catch (Exception e) { Put(key, e.GetType().Name + "|" + e.Message); }
            finally { Debug.unityLogger.logHandler = prior; }
            Put(key + ".logs", string.Join("\n", capture.Lines));
        }

        const string path = "Assets/Textures/Set.png";
        var importer = (TextureImporter)AssetImporter.GetAtPath(path);
        var platformName = typeof(TextureImporter).GetProperty("defaultPlatformName", BindingFlags.Static | BindingFlags.NonPublic);
        var type = typeof(TextureImporter).Assembly.GetType("UnityEditor.TextureImporterInspector");
        var inspectorName = type.GetField("s_DefaultPlatformName", BindingFlags.Static | BindingFlags.Public);

        Read("names.importer", () => platformName.GetValue(null));
        Read("names.inspector", () => inspectorName.GetValue(null));
        Read("names.settings", () => importer.GetDefaultPlatformTextureSettings().name);
        object savedName = inspectorName.GetValue(null);
        try
        {
            inspectorName.SetValue(null, "Custom Name");
            Read("names.changed", () => inspectorName.GetValue(null));
            Read("names.importerIndependent", () => platformName.GetValue(null));
            Read("names.customSettings", () => DescribePlatform(importer.GetDefaultPlatformTextureSettings()));
            inspectorName.SetValue(null, "StandaloneWindows64");
            Read("names.aliasedSettings", () => DescribePlatform(importer.GetDefaultPlatformTextureSettings()));
            inspectorName.SetValue(null, null);
            Read("names.nullSettings", () => DescribePlatform(importer.GetDefaultPlatformTextureSettings()));
        }
        finally { inspectorName.SetValue(null, savedName); }

        Read("unattached.get", () => new TextureImporter().grayscaleToAlpha);
        Read("unattached.set", () => { new TextureImporter().grayscaleToAlpha = true; return "ok"; });

        byte[] metadata = File.ReadAllBytes(path + ".meta");
        Read("alpha.initial", () => Alpha(importer));
        importer.alphaSource = TextureImporterAlphaSource.None;
        Read("alpha.explicitNone", () => Alpha(importer));
        Read("alpha.falseFromNone", () => { importer.grayscaleToAlpha = false; return Alpha(importer); });
        Read("alpha.true", () => { importer.grayscaleToAlpha = true; return Alpha(importer); });
        Read("alpha.falseFromGray", () => { importer.grayscaleToAlpha = false; return Alpha(importer); });
        Read("alpha.unwritten", () => metadata.SequenceEqual(File.ReadAllBytes(path + ".meta")));

        importer.grayscaleToAlpha = true;
        Read("alpha.save", () =>
        {
            importer.SaveAndReimport();
            return Alpha((TextureImporter)AssetImporter.GetAtPath(path));
        });
        Read("alpha.meta", () => File.ReadAllText(path + ".meta"));
        Read("alpha.metaBytes", () => Convert.ToBase64String(File.ReadAllBytes(path + ".meta")));

        Directory.CreateDirectory(output);
        rows.Add("{\"k\":\"complete\",\"v\":true}");
        File.WriteAllLines(Path.Combine(output, "values.jsonl"), rows);
        EditorApplication.Exit(0);
    }

    static string DescribePlatform(TextureImporterPlatformSettings platform) =>
        $"{platform.name}|{platform.maxTextureSize}|{platform.overridden}";

    static string Alpha(TextureImporter importer) => $"{(int)importer.alphaSource}|{importer.grayscaleToAlpha}";
}
