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

public static class DupCompProbe
{
    static readonly List<string> s_Events = new List<string>();
    static readonly List<string> s_Logs = new List<string>();

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)]
    static void HookLogs()
    {
        s_Events.Clear();
        s_Logs.Clear();
        Application.logMessageReceived += OnLog;
    }

    static void OnLog(string message, string stack, LogType type)
    {
        if (type == LogType.Warning || type == LogType.Error || type == LogType.Exception)
            s_Logs.Add(type + ":" + message.Replace("\r", "").Replace("\n", "\\n"));
    }

    public static void RecordEvent(string kind, string goName, string label)
    {
        s_Events.Add($"{kind}:{goName}:{label}");
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Record()
    {
        var directory = Environment.GetEnvironmentVariable("PREFAB_DUP_COMP_OUT");
        if (string.IsNullOrEmpty(directory)) return;
        Application.logMessageReceived -= OnLog;

        var rows = new List<(string K, string V)>();
        var targets = new[]
        {
            "InstAddedEnd",
            "InstAddedEnd/BaseChild",
            "InstAddedFront",
            "InstAddedTwice",
            "InstRemovedAndAdded",
            "DirectSceneDup",
        };
        foreach (var path in targets)
        {
            var go = GameObject.Find(path);
            if (go == null)
            {
                rows.Add((path + ".found", "false"));
                continue;
            }
            var dis = go.GetComponents<DupDisallowed>();
            rows.Add((path + ".disallowed.count", dis.Length.ToString(CultureInfo.InvariantCulture)));
            rows.Add((path + ".disallowed.labels", string.Join(",", dis.Select(c => c.label))));
            var firstDis = go.GetComponent<DupDisallowed>();
            rows.Add((path + ".disallowed.get", firstDis != null ? firstDis.label : "null"));

            var bases = go.GetComponents<DupBase>();
            rows.Add((path + ".derived.count", bases.Length.ToString(CultureInfo.InvariantCulture)));
            rows.Add((path + ".derived.types_labels", string.Join(",", bases.Select(c => c.GetType().Name + ":" + c.label))));
            var firstBase = go.GetComponent<DupBase>();
            rows.Add((path + ".derived.get", firstBase != null ? firstBase.GetType().Name + ":" + firstBase.label : "null"));

            var allowed = go.GetComponents<DupAllowed>();
            rows.Add((path + ".allowed.count", allowed.Length.ToString(CultureInfo.InvariantCulture)));
            rows.Add((path + ".allowed.labels", string.Join(",", allowed.Select(c => c.label))));

            var cams = go.GetComponents<Camera>();
            rows.Add((path + ".camera.count", cams.Length.ToString(CultureInfo.InvariantCulture)));
            rows.Add((path + ".camera.fovs", string.Join(",", cams.Select(c => Mathf.RoundToInt(c.fieldOfView).ToString(CultureInfo.InvariantCulture)))));
            var firstCam = go.GetComponent<Camera>();
            rows.Add((path + ".camera.get", firstCam != null ? Mathf.RoundToInt(firstCam.fieldOfView).ToString(CultureInfo.InvariantCulture) : "null"));

            // All component types in GetComponents<Component>() order (excluding Transform)
            var all = go.GetComponents<Component>().Where(c => !(c is Transform));
            rows.Add((path + ".all_order", string.Join(",", all.Select(c => c == null ? "null" : c.GetType().Name))));
        }

        var refGo = GameObject.Find("RefHolder");
        if (refGo != null)
        {
            var h = refGo.GetComponent<DupRefHolder>();
            rows.Add(("refs.prefabRef", h.prefabRef != null ? h.prefabRef.label : "null"));
            rows.Add(("refs.addedRef", h.addedRef != null ? h.addedRef.label : "null"));
            var inst = GameObject.Find("InstAddedEnd")?.GetComponent<DupDisallowed>();
            rows.Add(("refs.prefabRef_same_as_get", ReferenceEquals(h.prefabRef, inst).ToString().ToLowerInvariant()));
            rows.Add(("refs.addedRef_same_as_get", ReferenceEquals(h.addedRef, inst).ToString().ToLowerInvariant()));
        }

        // Group lifecycle events per GameObject path (order across different GameObjects is unspecified).
        foreach (var path in targets)
        {
            var evs = s_Events.Where(e => e.Split(':')[1] == path).ToList();
            rows.Add((path + ".lifecycle", string.Join(",", evs)));
        }
        rows.Add(("warnings_and_errors", string.Join("||", s_Logs)));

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

    static string Escape(string s) => (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"");
}
