using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Text.RegularExpressions;
using UnityEditor;
using UnityEngine;

/// <summary>
/// Measures Unity's built-in UI Toolkit ScriptedImporters (StyleSheetImporter,
/// ThemeStyleSheetImporter, UIElementsViewImporter) for .uss, .tss, and .uxml assets:
/// GUID-only metas, full metas, mismatched metas, importer queries, disableValidation
/// serialization & validation suppression, SaveAndReimport, SetLabels, and SetImporterOverride.
/// </summary>
public class UitkImportersProbe : MonoBehaviour
{
    const string Variable = "UITKIMPORTERS_OUT";
    const string Folder = "Assets/Data";
    static StreamWriter output;
    static readonly List<string> logs = new List<string>();
    static readonly Regex s_Guid = new Regex("(?m)^guid: [0-9a-f]{32}$");

    static string Escape(string value) =>
        value.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r").Replace("\t", "\\t");

    static void Row(string key, string value) => output.Write("{\"k\":\"" + key + "\",\"v\":\"" + Escape(value) + "\"}\n");

    static void Meta(string key, string path)
    {
        var meta = path + ".meta";
        Row(key, File.Exists(meta) ? s_Guid.Replace(File.ReadAllText(meta), "guid: (guid)") : "<none>");
    }

    static void Try(string key, Func<string> action)
    {
        logs.Clear();
        string result;
        try { result = action(); }
        catch (Exception e) { result = "throws " + e.GetType().FullName + ": " + e.Message; }
        Row(key, result);
        if (logs.Count > 0) Row(key + ".logs", string.Join("\n---\n", logs));
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        new GameObject("UitkImportersProbe").AddComponent<UitkImportersProbe>();
    }

    void Start()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        Application.logMessageReceived += (message, stack, type) => logs.Add(type + ": " + message);
        output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false));
        try { Run(); }
        catch (Exception e) { Row("aborted", e.GetType().FullName + ": " + e.Message); }
        output.Write("{\"k\":\"complete\",\"v\":true}\n");
        output.Dispose();
#if UNITY_EDITOR
        EditorApplication.Exit(0);
#endif
    }

    static string Names(Type[] types) => types == null ? "null" : "[" + string.Join(",", types.Select(t => t == null ? "null" : t.FullName)) + "]";

    static string Imported(string path)
    {
        var main = AssetDatabase.LoadMainAssetAtPath(path);
        if (main == null) return "null";
        return main.GetType().FullName + (main is TextAsset text ? " '" + text.text.Trim() + "'" : "");
    }

    static string ImporterSummary(AssetImporter importer)
    {
        if (importer == null) return "null";
        var t = importer.GetType();
        var s = t.FullName;
        var dv = t.GetField("disableValidation", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance);
        if (dv != null) s += " disableValidation=" + dv.GetValue(importer);
        if (!string.IsNullOrEmpty(importer.userData)) s += " userData='" + importer.userData + "'";
        return s;
    }

    static void Run()
    {
        var files = Directory.GetFiles(Folder)
            .Where(p => !p.EndsWith(".meta"))
            .Select(p => p.Replace('\\', '/'))
            .OrderBy(p => p, StringComparer.Ordinal)
            .ToArray();

        foreach (var path in files)
        {
            var name = Path.GetFileName(path);
            Meta("open/" + name, path);
            Try("importer/" + name, () => ImporterSummary(AssetImporter.GetAtPath(path)));
            Try("imported/" + name, () => Imported(path));
            Try("type/" + name, () => AssetDatabase.GetImporterType(path)?.FullName ?? "null");
            Try("default/" + name, () => AssetDatabase.GetDefaultImporter(path)?.FullName ?? "null");
            Try("available/" + name, () => Names(AssetDatabase.GetAvailableImporters(path)));
            Try("override/" + name, () => AssetDatabase.GetImporterOverride(path)?.FullName ?? "null");
        }

        // Force-reimport FullStyle.uss (disableValidation: 0) vs NoValidateStyle.uss (disableValidation: 1)
        Try("force/FullStyle.uss", () =>
        {
            AssetDatabase.ImportAsset(Folder + "/FullStyle.uss", ImportAssetOptions.ForceUpdate);
            return Imported(Folder + "/FullStyle.uss");
        });
        Try("force/NoValidateStyle.uss", () =>
        {
            AssetDatabase.ImportAsset(Folder + "/NoValidateStyle.uss", ImportAssetOptions.ForceUpdate);
            return Imported(Folder + "/NoValidateStyle.uss");
        });

        // Edit StyleSheetImporter via SerializedObject + SaveAndReimport
        var editPath = Folder + "/EditStyle.uss";
        Try("edit/so_before", () =>
        {
            var imp = AssetImporter.GetAtPath(editPath);
            using var so = new SerializedObject(imp);
            var prop = so.FindProperty("disableValidation");
            return prop == null ? "<null>" : prop.propertyType + ":" + prop.boolValue;
        });
        Try("edit/set_disableValidation", () =>
        {
            var imp = AssetImporter.GetAtPath(editPath);
            using var so = new SerializedObject(imp);
            so.FindProperty("disableValidation").boolValue = true;
            so.ApplyModifiedPropertiesWithoutUndo();
            imp.SaveAndReimport();
            return ImporterSummary(AssetImporter.GetAtPath(editPath));
        });
        Meta("edit/after_disableValidation.meta", editPath);
        Try("edit/set_userData", () =>
        {
            var imp = AssetImporter.GetAtPath(editPath);
            imp.userData = "styled";
            imp.SaveAndReimport();
            return ImporterSummary(AssetImporter.GetAtPath(editPath));
        });
        Meta("edit/after_userData.meta", editPath);

        // SetLabels on GUID-only and mismatched .uss/.tss/.uxml metas
        foreach (var name in new[] { "GuidStyle.uss", "GuidTheme.tss", "GuidView.uxml", "WrongDefault.uss", "WrongScripted.uss" })
        {
            var path = Folder + "/" + name;
            Try("labels/" + name, () =>
            {
                AssetDatabase.SetLabels(AssetDatabase.LoadMainAssetAtPath(path), new[] { "probe" });
                return ImporterSummary(AssetImporter.GetAtPath(path)) + " | " + Imported(path);
            });
            Meta("labels/" + name + "/meta", path);
        }

        // Override .uss with UssOverrideImporter, then clear override
        var ovrPath = Folder + "/OverrideStyle.uss";
        Try("override_flow/set", () =>
        {
            var ovrType = AssetDatabase.GetAvailableImporters(ovrPath).FirstOrDefault(t => t.Name == "UssOverrideImporter");
            if (ovrType == null) return "missing-override-type";
            typeof(AssetDatabase).GetMethod("SetImporterOverride", BindingFlags.Public | BindingFlags.Static)
                .MakeGenericMethod(ovrType)
                .Invoke(null, new object[] { ovrPath });
            return ImporterSummary(AssetImporter.GetAtPath(ovrPath))
                + " | override=" + (AssetDatabase.GetImporterOverride(ovrPath)?.FullName ?? "null")
                + " | " + Imported(ovrPath);
        });
        Meta("override_flow/set.meta", ovrPath);
        Try("override_flow/clear", () =>
        {
            AssetDatabase.ClearImporterOverride(ovrPath);
            return ImporterSummary(AssetImporter.GetAtPath(ovrPath))
                + " | override=" + (AssetDatabase.GetImporterOverride(ovrPath)?.FullName ?? "null")
                + " | " + Imported(ovrPath);
        });
        Meta("override_flow/clear.meta", ovrPath);

        // Override .uss starting from GUID-only and DefaultImporter .meta files
        foreach (var name in new[] { "GuidOvrStyle.uss", "DefaultOvrStyle.uss" })
        {
            var path = Folder + "/" + name;
            Try("override_" + name + "/set", () =>
            {
                var ovrType = AssetDatabase.GetAvailableImporters(path).FirstOrDefault(t => t.Name == "UssOverrideImporter");
                if (ovrType == null) return "missing-override-type";
                typeof(AssetDatabase).GetMethod("SetImporterOverride", BindingFlags.Public | BindingFlags.Static)
                    .MakeGenericMethod(ovrType)
                    .Invoke(null, new object[] { path });
                return ImporterSummary(AssetImporter.GetAtPath(path))
                    + " | override=" + (AssetDatabase.GetImporterOverride(path)?.FullName ?? "null")
                    + " | " + Imported(path);
            });
            Meta("override_" + name + "/set.meta", path);
            Try("override_" + name + "/clear", () =>
            {
                AssetDatabase.ClearImporterOverride(path);
                return ImporterSummary(AssetImporter.GetAtPath(path))
                    + " | override=" + (AssetDatabase.GetImporterOverride(path)?.FullName ?? "null")
                    + " | " + Imported(path);
            });
            Meta("override_" + name + "/clear.meta", path);
        }

        // Special default-imported folder: Assets/StreamingAssets/StreamStyle.uss
        const string streamPath = "Assets/StreamingAssets/StreamStyle.uss";
        Meta("streaming/open", streamPath);
        Try("streaming/importer", () => ImporterSummary(AssetImporter.GetAtPath(streamPath)));
        Try("streaming/imported", () => Imported(streamPath));
        Try("streaming/type", () => AssetDatabase.GetImporterType(streamPath)?.FullName ?? "null");
        Try("streaming/default", () => AssetDatabase.GetDefaultImporter(streamPath)?.FullName ?? "null");
        Try("streaming/available", () => Names(AssetDatabase.GetAvailableImporters(streamPath)));
        Try("streaming/override", () => AssetDatabase.GetImporterOverride(streamPath)?.FullName ?? "null");
        Try("streaming/labels", () =>
        {
            AssetDatabase.SetLabels(AssetDatabase.LoadMainAssetAtPath(streamPath), new[] { "probe" });
            return ImporterSummary(AssetImporter.GetAtPath(streamPath)) + " | " + Imported(streamPath);
        });
        Meta("streaming/labels.meta", streamPath);

        // In-place reimport of modified .uss and .tss after loading
        foreach (var name in new[] { "ReloadStyle.uss", "ReloadTheme.tss" })
        {
            var path = Folder + "/" + name;
            Try("reload/" + name, () =>
            {
                var before = AssetDatabase.LoadAssetAtPath<UnityEngine.UIElements.StyleSheet>(path);
                int beforeId = before.GetInstanceID();
                bool beforeWarn = before.importedWithWarnings;
                File.WriteAllText(path, ".ok {\n  width: 42px;\n}\n");
                AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);
                var after = AssetDatabase.LoadAssetAtPath<UnityEngine.UIElements.StyleSheet>(path);
                return "type=" + after.GetType().FullName
                    + " alive=" + (before != null)
                    + " equal=" + (before == after)
                    + " idSame=" + (beforeId == after.GetInstanceID())
                    + " beforeWarn=" + beforeWarn
                    + " afterWarn=" + after.importedWithWarnings
                    + " oldWarn=" + before.importedWithWarnings;
            });
        }
    }
}
