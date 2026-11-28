using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using UnityEngine;
using UnityEngine.SceneManagement;
#if UNITY_EDITOR
using UnityEditor;
#endif

public static class DupCompProbe
{
    static readonly List<string> s_Events = new List<string>();
    static readonly List<string> s_Logs = new List<string>();
    static List<(string K, string V)> s_Rows;
    static string s_Directory;

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.BeforeSceneLoad)]
    static void HookLogs()
    {
        s_Events.Clear();
        s_Logs.Clear();
        s_Rows = null;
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

    static void InspectGameObject(List<(string K, string V)> rows, string prefix, GameObject go)
    {
        if (go == null)
        {
            rows.Add((prefix + ".found", "false"));
            return;
        }
        var dis = go.GetComponents<DupDisallowed>();
        rows.Add((prefix + ".disallowed.count", dis.Length.ToString(CultureInfo.InvariantCulture)));
        rows.Add((prefix + ".disallowed.labels", string.Join(",", dis.Select(c => c.label))));
        var firstDis = go.GetComponent<DupDisallowed>();
        rows.Add((prefix + ".disallowed.get", firstDis != null ? firstDis.label : "null"));

        var bases = go.GetComponents<DupBase>();
        rows.Add((prefix + ".derived.count", bases.Length.ToString(CultureInfo.InvariantCulture)));
        rows.Add((prefix + ".derived.types_labels", string.Join(",", bases.Select(c => c.GetType().Name + ":" + c.label))));
        var firstBase = go.GetComponent<DupBase>();
        rows.Add((prefix + ".derived.get", firstBase != null ? firstBase.GetType().Name + ":" + firstBase.label : "null"));

        var allowed = go.GetComponents<DupAllowed>();
        rows.Add((prefix + ".allowed.count", allowed.Length.ToString(CultureInfo.InvariantCulture)));
        rows.Add((prefix + ".allowed.labels", string.Join(",", allowed.Select(c => c.label))));

        var cams = go.GetComponents<Camera>();
        rows.Add((prefix + ".camera.count", cams.Length.ToString(CultureInfo.InvariantCulture)));
        rows.Add((prefix + ".camera.fovs", string.Join(",", cams.Select(c => Mathf.RoundToInt(c.fieldOfView).ToString(CultureInfo.InvariantCulture)))));
        var firstCam = go.GetComponent<Camera>();
        rows.Add((prefix + ".camera.get", firstCam != null ? Mathf.RoundToInt(firstCam.fieldOfView).ToString(CultureInfo.InvariantCulture) : "null"));

        var all = go.GetComponents<Component>().Where(c => !(c is Transform));
        rows.Add((prefix + ".all_order", string.Join(",", all.Select(c => c == null ? "null" : c.GetType().Name))));
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Record()
    {
        s_Directory = Environment.GetEnvironmentVariable("PREFAB_DUP_COMP_OUT");
        if (string.IsNullOrEmpty(s_Directory)) return;

        var rows = new List<(string K, string V)>();
        var targets = new[]
        {
            "InstAddedEnd",
            "InstAddedEnd/BaseChild",
            "InstAddedFront",
            "InstAddedMid",
            "InstAddedTwice",
            "InstRemovedAndAdded",
            "DirectSceneDup",
            "VarInstPlain",
            "VarInstPlain/BaseChild",
            "VarInstOuterAdd",
            "VarInstOuterRemove",
            "VarInstOuterRemove/BaseChild",
        };
        foreach (var path in targets)
            InspectGameObject(rows, path, GameObject.Find(path));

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

        // Stacked [DisallowMultipleComponent] runtime AddComponent probe.
        var stackGo = new GameObject("StackedRuntime");
        stackGo.AddComponent<DupStackSubB>().label = "sub_b";
        var addedA = stackGo.AddComponent<DupStackSubA>();
        rows.Add(("stacked.add_returned_null", (addedA == null).ToString().ToLowerInvariant()));
        var stackBases = stackGo.GetComponents<DupStackBase>();
        rows.Add(("stacked.count", stackBases.Length.ToString(CultureInfo.InvariantCulture)));
        rows.Add(("stacked.types", string.Join(",", stackBases.Select(c => c.GetType().Name))));
        UnityEngine.Object.DestroyImmediate(stackGo);

#if UNITY_EDITOR
        // Standalone Prefab Variant asset load (while log hook is active).
        s_Logs.Clear();
        var variantAsset = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/VariantPrefab.prefab");
        InspectGameObject(rows, "AssetVariant", variantAsset);
        InspectGameObject(rows, "AssetVariant/BaseChild", variantAsset != null ? variantAsset.transform.Find("BaseChild")?.gameObject : null);
        rows.Add(("AssetVariant.warnings_and_errors", string.Join("||", s_Logs)));
#endif

        // Reload Probe.unity with Application.logMessageReceived already active to observe any logs emitted during scene load.
        s_Rows = rows;
        s_Logs.Clear();
        s_Events.Clear();
        SceneManager.sceneLoaded += OnReloaded;
        SceneManager.LoadScene("Probe", LoadSceneMode.Single);
    }

    static void OnReloaded(Scene scene, LoadSceneMode mode)
    {
        SceneManager.sceneLoaded -= OnReloaded;
        Application.logMessageReceived -= OnLog;

        s_Rows.Add(("reload.warnings_and_errors", string.Join("||", s_Logs)));
        var inst = GameObject.Find("InstAddedEnd");
        var dis = inst != null ? inst.GetComponents<DupDisallowed>() : Array.Empty<DupDisallowed>();
        s_Rows.Add(("reload.InstAddedEnd.disallowed.labels", string.Join(",", dis.Select(c => c.label))));

        var sb = new StringBuilder();
        foreach (var (k, v) in s_Rows)
            sb.Append("{\"k\":\"").Append(Escape(k)).Append("\",\"v\":\"").Append(Escape(v)).Append("\"}\n");
        sb.Append("{\"k\":\"complete\",\"v\":true}\n");
        Directory.CreateDirectory(s_Directory);
        File.WriteAllText(Path.Combine(s_Directory, "values.jsonl"), sb.ToString());
#if UNITY_EDITOR
        EditorApplication.delayCall += () => EditorApplication.Exit(0);
#else
        Application.Quit();
#endif
    }

    static string Escape(string s) => (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"");
}
