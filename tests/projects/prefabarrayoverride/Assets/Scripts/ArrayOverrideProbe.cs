using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEngine;
#if UNITY_EDITOR
using UnityEditor;
#endif

public static class ArrayOverrideProbe
{
    static string Fmt(float v) => v.ToString("0.###", CultureInfo.InvariantCulture);

    static string FmtVec(Vector3 v) => $"({Fmt(v.x)},{Fmt(v.y)},{Fmt(v.z)})";

    static string FmtVecs(Vector3[] arr)
    {
        if (arr == null) return "null";
        return arr.Length.ToString(CultureInfo.InvariantCulture) + ":[" + string.Join(";", arr.Select(FmtVec)) + "]";
    }

    static string FmtEntries(SampleEntry[] arr)
    {
        if (arr == null) return "null";
        return arr.Length.ToString(CultureInfo.InvariantCulture) + ":["
            + string.Join(";", arr.Select(e => $"({e.id},{Fmt(e.weight)},'{e.label ?? ""}')")) + "]";
    }

    static string FmtUshorts(ushort[] arr)
    {
        if (arr == null) return "null";
        return arr.Length.ToString(CultureInfo.InvariantCulture) + ":["
            + string.Join(",", arr.Select(v => v.ToString(CultureInfo.InvariantCulture))) + "]";
    }

    static string FmtInts(IEnumerable<int> arr)
    {
        if (arr == null) return "null";
        var list = arr.ToList();
        return list.Count.ToString(CultureInfo.InvariantCulture) + ":["
            + string.Join(",", list.Select(v => v.ToString(CultureInfo.InvariantCulture))) + "]";
    }

    static string FmtGroups(NestedGroup[] arr)
    {
        if (arr == null) return "null";
        return arr.Length.ToString(CultureInfo.InvariantCulture) + ":["
            + string.Join("|", arr.Select(g => $"'{g.title ?? ""}'={FmtVecs(g.points)}")) + "]";
    }

    static string FmtLine(LineRenderer lr)
    {
        if (lr == null) return "null";
        var pts = new Vector3[lr.positionCount];
        lr.GetPositions(pts);
        return FmtVecs(pts);
    }

    static void Inspect(List<(string K, string V)> rows, string name)
    {
        var go = GameObject.Find(name);
        if (go == null)
        {
            rows.Add((name + ".found", "false"));
            return;
        }
        var t = go.GetComponent<ArrayOverrideTarget>();
        rows.Add((name + ".shapePath", FmtVecs(t.shapePath)));
        rows.Add((name + ".emptyPath", FmtVecs(t.emptyPath)));
        rows.Add((name + ".entries", FmtEntries(t.entries)));
        rows.Add((name + ".triangles", FmtUshorts(t.triangles)));
        rows.Add((name + ".hexInts", FmtInts(t.hexInts)));
        rows.Add((name + ".emptyHex", FmtInts(t.emptyHex)));
        rows.Add((name + ".hexList", FmtInts(t.hexList)));
        rows.Add((name + ".groups", FmtGroups(t.groups)));
        rows.Add((name + ".ref.items", t.managedRef != null ? FmtVecs(t.managedRef.items) : "null"));
        rows.Add((name + ".ref.hexInts", t.managedRef != null ? FmtInts(t.managedRef.hexInts) : "null"));
        rows.Add((name + ".line", FmtLine(go.GetComponent<LineRenderer>())));
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Record()
    {
        var directory = Environment.GetEnvironmentVariable("PREFAB_ARRAY_OVERRIDE_OUT");
        if (string.IsNullOrEmpty(directory)) return;

        var rows = new List<(string K, string V)>();
        foreach (var name in new[]
        {
            "InstSameSizeStaleOob",
            "InstShrinkStaleOob",
            "InstOobNoSize",
            "InstGrowOrderDataBeforeSize",
            "InstGrowInOrderPartial",
            "InstDuplicateSize",
            "InstNestedArrays",
            "InstVariantPlain",
            "InstVariantChain",
            "InstNegativeSize",
        })
        {
            Inspect(rows, name);
        }

        var sb = new StringBuilder();
        foreach (var (k, v) in rows)
            sb.Append("{\"k\":\"").Append(Escape(k)).Append("\",\"v\":\"").Append(Escape(v)).Append("\"}\n");
        sb.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(directory);
        File.WriteAllText(Path.Combine(directory, "values.jsonl"), sb.ToString());

#if UNITY_EDITOR
        EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    static string Escape(string s) => (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r");
}
