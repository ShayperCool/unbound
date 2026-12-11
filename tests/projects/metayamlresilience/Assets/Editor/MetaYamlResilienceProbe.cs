using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;

public static class MetaYamlResilienceProbe
{
    const string OutVar = "META_YAML_RESILIENCE_OUT";

    static readonly List<(string k, string v)> s_Rows = new List<(string, string)>();

    public static void RecordAndExit()
    {
        EditorApplication.delayCall += () =>
        {
            int code = 0;
            try
            {
                Record();
            }
            catch (Exception ex)
            {
                Debug.LogException(ex);
                code = 1;
            }
            EditorApplication.Exit(code);
        };
    }

    public static void Record()
    {
        s_Rows.Clear();
        RecordTextureCase("valid_tex", "Assets/Cases/ValidTex.png", "b0170000000000000000000000000001");
        RecordTextureCase("conflict_guid_tex", "Assets/Cases/ConflictGuidTex.png", "b0170000000000000000000000000002");
        RecordFolderCase("conflict_folder", "Assets/Cases/ConflictFolder", "b0170000000000000000000000000003");
        RecordTextCase("conflict_text", "Assets/Cases/ConflictText.txt", "b0170000000000000000000000000004");
        RecordModelCase("valid_model", "Assets/Cases/ValidModel.obj", "b0170000000000000000000000000005");
        RecordModelCase("conflict_model", "Assets/Cases/ConflictModel.obj", "b0170000000000000000000000000006");
        RecordTextureCase("conflict_body_tex", "Assets/Cases/ConflictBodyTex.png", "b0170000000000000000000000000007");
        RecordTextCase("malformed_yaml_text", "Assets/Cases/MalformedYaml.txt", "b0170000000000000000000000000008");
        WriteOut();
    }

    static void RecordCommon(string key, string path, string expectedGuid)
    {
        var guid = AssetDatabase.AssetPathToGUID(path);
        Add($"{key}.guid", guid);
        Add($"{key}.guidMatchesExpected", (guid == expectedGuid).ToString());
        Add($"{key}.roundtripPath", string.IsNullOrEmpty(guid) ? "<empty>" : AssetDatabase.GUIDToAssetPath(guid));
        var metaDisk = path + ".meta";
        var metaText = File.Exists(metaDisk) ? File.ReadAllText(metaDisk) : "";
        Add($"{key}.metaStillHasConflictOrRaw", (metaText.Contains("<<<<<<<") || metaText.Contains("<<<<<<<<") || metaText.Contains(": [unclosed")).ToString());
    }

    static void RecordTextureCase(string key, string path, string expectedGuid)
    {
        RecordCommon(key, path, expectedGuid);
        Add($"{key}.importer", TryStr(() =>
        {
            var imp = AssetImporter.GetAtPath(path);
            if (imp == null) return "<null>";
            if (imp is TextureImporter ti)
                return $"{ti.GetType().Name}|readable={ti.isReadable}|filter={ti.filterMode}|userData={ti.userData}";
            return $"{imp.GetType().Name}|userData={imp.userData}";
        }));
        Add($"{key}.load", TryStr(() =>
        {
            var tex = AssetDatabase.LoadAssetAtPath<Texture2D>(path);
            if (tex != null) return $"{tex.GetType().Name}|{tex.width}x{tex.height}|readable={tex.isReadable}";
            var main = AssetDatabase.LoadMainAssetAtPath(path);
            return main == null ? "<null>" : $"main={main.GetType().Name}";
        }));
    }

    static void RecordFolderCase(string key, string path, string expectedGuid)
    {
        RecordCommon(key, path, expectedGuid);
        Add($"{key}.isValidFolder", AssetDatabase.IsValidFolder(path).ToString());
        Add($"{key}.importer", TryStr(() =>
        {
            var imp = AssetImporter.GetAtPath(path);
            return imp == null ? "<null>" : $"{imp.GetType().Name}|userData={imp.userData}";
        }));
    }

    static void RecordTextCase(string key, string path, string expectedGuid)
    {
        RecordCommon(key, path, expectedGuid);
        Add($"{key}.importer", TryStr(() =>
        {
            var imp = AssetImporter.GetAtPath(path);
            return imp == null ? "<null>" : $"{imp.GetType().Name}|userData={imp.userData}";
        }));
        Add($"{key}.load", TryStr(() =>
        {
            var ta = AssetDatabase.LoadAssetAtPath<TextAsset>(path);
            return ta == null ? "<null>" : $"{ta.GetType().Name}|{ta.text.Trim()}";
        }));
    }

    static void RecordModelCase(string key, string path, string expectedGuid)
    {
        RecordCommon(key, path, expectedGuid);
        Add($"{key}.importer", TryStr(() =>
        {
            var imp = AssetImporter.GetAtPath(path);
            if (imp == null) return "<null>";
            if (imp is ModelImporter mi)
                return $"{mi.GetType().Name}|scale={mi.globalScale.ToString("G9", CultureInfo.InvariantCulture)}|readable={mi.isReadable}|userData={mi.userData}";
            return $"{imp.GetType().Name}|userData={imp.userData}";
        }));
        Add($"{key}.load", TryStr(() =>
        {
            var go = AssetDatabase.LoadAssetAtPath<GameObject>(path);
            if (go == null) return "<null>";
            var mf = go.GetComponentInChildren<MeshFilter>();
            var mesh = mf != null ? mf.sharedMesh : null;
            return $"{go.GetType().Name}|mesh={(mesh != null)}|verts={(mesh != null ? mesh.vertexCount : -1)}";
        }));
    }

    static void Add(string k, string v) => s_Rows.Add((k, v ?? "<null>"));

    static string TryStr(Func<string> fn)
    {
        try { return fn(); }
        catch (Exception ex) { return "EX:" + ex.GetType().Name + ":" + ex.Message.Replace("\r", "").Replace("\n", "|"); }
    }

    static string Escape(string s) => s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\r", "\\r").Replace("\n", "\\n");

    static void WriteOut()
    {
        string dir = Environment.GetEnvironmentVariable(OutVar);
        if (string.IsNullOrEmpty(dir)) throw new InvalidOperationException(OutVar + " not set");
        Directory.CreateDirectory(dir);
        var sb = new StringBuilder();
        foreach (var (k, v) in s_Rows)
            sb.Append("{\"k\":\"").Append(Escape(k)).Append("\",\"v\":\"").Append(Escape(v)).Append("\"}\n");
        sb.Append("{\"k\":\"complete\",\"v\":true}\n");
        File.WriteAllText(Path.Combine(dir, "values.jsonl"), sb.ToString(), new UTF8Encoding(false));
    }
}
