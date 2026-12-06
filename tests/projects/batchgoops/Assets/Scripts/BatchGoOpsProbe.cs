using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading.Tasks;
using Unity.Collections;
using UnityEngine;
using UnityEngine.SceneManagement;

/// <summary>
/// Parity probe for GameObject.SetGameObjectsActive, GameObject.InstantiateGameObjects, and
/// scene-loaded prefab instance wake guarantees. Writes keyed rows to $BATCHGOOPS_OUT/values.jsonl
/// and non-compared diagnostics to $BATCHGOOPS_OUT/diag.txt.
/// </summary>
public class BatchGoOpsProbe : MonoBehaviour
{
    const string Variable = "BATCHGOOPS_OUT";
    static StreamWriter s_Output;
    static StreamWriter s_Diag;
    static readonly List<string> s_Trace = new List<string>();
    static readonly List<string> s_Logs = new List<string>();
    static bool s_Recording;
    static bool s_CaptureLogs;
    internal static Action<BatchRecorder, string> StaticHook;

    internal static void OnCallback(BatchRecorder r, string cb)
    {
        if (!s_Recording || string.IsNullOrEmpty(r.Label)) return;
        s_Trace.Add(r.Label + ":" + cb + (r.gameObject.activeSelf ? "+" : "-") + (r.gameObject.activeInHierarchy ? "+" : "-"));
    }

    static string JsonEscape(string s)
    {
        if (s == null) return "";
        return s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\r", "\\r").Replace("\n", "\\n");
    }

    static void Row(string key, string value) =>
        s_Output.Write("{\"k\":\"" + JsonEscape(key) + "\",\"v\":\"" + JsonEscape(value) + "\"}\n");

    static void RowBool(string key, bool value) =>
        s_Output.Write("{\"k\":\"" + JsonEscape(key) + "\",\"v\":" + (value ? "true" : "false") + "}\n");

    static void RowInt(string key, int value) =>
        s_Output.Write("{\"k\":\"" + JsonEscape(key) + "\",\"v\":" + value.ToString(CultureInfo.InvariantCulture) + "}\n");

    static string FmtVec(Vector3 v) =>
        string.Format(CultureInfo.InvariantCulture, "({0:0.###},{1:0.###},{2:0.###})", v.x, v.y, v.z);

    static string FmtQuat(Quaternion q)
    {
        // Canonicalize sign so q and -q format identically.
        if (q.w < 0f) q = new Quaternion(-q.x, -q.y, -q.z, -q.w);
        return string.Format(CultureInfo.InvariantCulture, "({0:0.###},{1:0.###},{2:0.###},{3:0.###})", q.x, q.y, q.z, q.w);
    }

    static void OnLog(string condition, string stackTrace, LogType type)
    {
        if (!s_CaptureLogs) return;
        if (type == LogType.Error || type == LogType.Exception || type == LogType.Assert || type == LogType.Warning)
        {
            string firstLine = condition ?? "";
            int nl = firstLine.IndexOf('\n');
            if (nl >= 0) firstLine = firstLine.Substring(0, nl);
            s_Logs.Add(type + ":" + firstLine);
        }
    }

    static string TraceCall(Action action, out string logs)
    {
        s_Trace.Clear();
        s_Logs.Clear();
        s_Recording = true;
        s_CaptureLogs = true;
        try { action(); }
        finally
        {
            s_Recording = false;
            s_CaptureLogs = false;
        }
        logs = string.Join(" | ", s_Logs.ToArray());
        return string.Join(" ", s_Trace.ToArray());
    }

    static string CatchEx(Action action)
    {
        try
        {
            action();
            return "none";
        }
        catch (Exception ex)
        {
            string msg = ex.Message ?? "";
            int nl = msg.IndexOf('\n');
            if (nl >= 0) msg = msg.Substring(0, nl);
            string param = ex is ArgumentException ae ? (ae.ParamName ?? "") : "";
            return ex.GetType().Name + "|" + param + "|" + msg;
        }
    }

    static string CatchOffThread(Action action)
    {
        return Task.Run(() => CatchEx(action)).GetAwaiter().GetResult();
    }

    static Dictionary<string, GameObject> MakeTree(string prefix, bool activeRoot = true)
    {
        var nodes = new Dictionary<string, GameObject>();
        foreach (var n in new[] { "P", "C1", "G", "C2" }) nodes[n] = new GameObject(prefix + n);
        if (!activeRoot) nodes["P"].SetActive(false);
        nodes["C1"].transform.SetParent(nodes["P"].transform, false);
        nodes["G"].transform.SetParent(nodes["C1"].transform, false);
        nodes["C2"].transform.SetParent(nodes["P"].transform, false);
        return nodes;
    }

    static T AddRec<T>(Dictionary<string, GameObject> nodes, string node, string label) where T : BatchRecorder
    {
        var r = nodes[node].AddComponent<T>();
        r.Label = label;
        return r;
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Launch()
    {
        if (string.IsNullOrEmpty(Environment.GetEnvironmentVariable(Variable))) return;
        var driver = new GameObject("BatchGoOpsDriver");
        DontDestroyOnLoad(driver);
        driver.AddComponent<BatchGoOpsProbe>().StartCoroutine(RunAll());
    }

    static IEnumerator RunAll()
    {
        var dir = Environment.GetEnvironmentVariable(Variable);
        Directory.CreateDirectory(dir);
        s_Output = new StreamWriter(Path.Combine(dir, "values.jsonl"), false, new UTF8Encoding(false));
        s_Diag = new StreamWriter(Path.Combine(dir, "diag.txt"), false, new UTF8Encoding(false));
        Application.logMessageReceived += OnLog;
        try
        {
            yield return null;
            yield return RunSetGameObjectsActiveCases();
            yield return RunInstantiateGameObjectsCases();
            yield return RunPrefabSceneCases();
            s_Output.Write("{\"k\":\"complete\",\"v\":true}\n");
        }
        finally
        {
            Application.logMessageReceived -= OnLog;
            StaticHook = null;
            s_Diag.Dispose();
            s_Output.Dispose();
        }
#if UNITY_EDITOR
        UnityEditor.EditorApplication.Exit(0);
#endif
    }

    // ------------------------------------------------------------------ SetGameObjectsActive

    static IEnumerator RunSetGameObjectsActiveCases()
    {
        // Validation and main-thread checks.
        Row("sga.uninit.off", CatchEx(() => GameObject.SetGameObjectsActive(default(NativeArray<int>), false)));
        Row("sga.uninit.on", CatchEx(() => GameObject.SetGameObjectsActive(default(NativeArray<int>), true)));
        using (var empty = new NativeArray<int>(0, Allocator.Temp))
        {
            Row("sga.emptyNative.off", CatchEx(() => GameObject.SetGameObjectsActive(empty, false)));
            Row("sga.emptyNative.on", CatchEx(() => GameObject.SetGameObjectsActive(empty, true)));
        }
        Row("sga.emptySpan.off", CatchEx(() => GameObject.SetGameObjectsActive(ReadOnlySpan<int>.Empty, false)));
        Row("sga.emptySpan.on", CatchEx(() => GameObject.SetGameObjectsActive(ReadOnlySpan<int>.Empty, true)));

        using (var emptyPersist = new NativeArray<int>(0, Allocator.Persistent))
        using (var oneZero = new NativeArray<int>(new[] { 0 }, Allocator.Persistent))
        {
            Row("sga.offThread.emptyNative", CatchOffThread(() => GameObject.SetGameObjectsActive(emptyPersist, true)));
            Row("sga.offThread.emptySpan", CatchOffThread(() => GameObject.SetGameObjectsActive(ReadOnlySpan<int>.Empty, true)));
            Row("sga.offThread.native", CatchOffThread(() => GameObject.SetGameObjectsActive(oneZero, true)));
            Row("sga.offThread.span", CatchOffThread(() => GameObject.SetGameObjectsActive(new ReadOnlySpan<int>(new[] { 0 }), true)));
        }

        // Order, duplicates, invalid/non-GameObject/destroyed IDs (NativeArray & ReadOnlySpan).
        var a = new GameObject("sgaA");
        var recA = a.AddComponent<BatchRecorder>();
        recA.Label = "A";
        var b = new GameObject("sgaB");
        var recB = b.AddComponent<BatchRecorder>();
        recB.Label = "B";
        var dead = new GameObject("sgaDead");
        int deadId = dead.GetInstanceID();
        DestroyImmediate(dead);
        yield return null;

        int[] mixedIds =
        {
            b.GetInstanceID(), 0, -999999, 999999,
            a.transform.GetInstanceID(), recA.GetInstanceID(), deadId,
            a.GetInstanceID(), a.GetInstanceID()
        };
        using (var arr = new NativeArray<int>(mixedIds, Allocator.Temp))
        {
            Row("sga.skipOrder.native.off", TraceCall(() => GameObject.SetGameObjectsActive(arr, false), out var logsOff));
            Row("sga.skipOrder.native.offLogs", logsOff);
            Row("sga.skipOrder.native.offState", (b.activeSelf ? "+" : "-") + (a.activeSelf ? "+" : "-"));
            Row("sga.skipOrder.native.on", TraceCall(() => GameObject.SetGameObjectsActive(arr, true), out var logsOn));
            Row("sga.skipOrder.native.onLogs", logsOn);
            Row("sga.skipOrder.native.onState", (b.activeSelf ? "+" : "-") + (a.activeSelf ? "+" : "-"));
        }

        Row("sga.skipOrder.span.off", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)mixedIds, false), out var spanOffLogs));
        Row("sga.skipOrder.span.offLogs", spanOffLogs);
        Row("sga.skipOrder.span.on", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)mixedIds, true), out var spanOnLogs));
        Row("sga.skipOrder.span.onLogs", spanOnLogs);

        // Already-active and already-inactive no-ops.
        Row("sga.alreadyOn", TraceCall(() => GameObject.SetGameObjectsActive(new ReadOnlySpan<int>(new[] { a.GetInstanceID(), b.GetInstanceID() }), true), out _));
        a.SetActive(false);
        Row("sga.alreadyOff", TraceCall(() => GameObject.SetGameObjectsActive(new ReadOnlySpan<int>(new[] { a.GetInstanceID() }), false), out _));

        // Active child under inactive parent: activeSelf toggles without callbacks.
        var inactParent = new GameObject("inactParent");
        inactParent.SetActive(false);
        var subChild = new GameObject("subChild");
        subChild.transform.SetParent(inactParent.transform, false);
        var subRec = subChild.AddComponent<BatchRecorder>();
        subRec.Label = "Sub";
        int[] subIds = { subChild.GetInstanceID() };
        Row("sga.underInactive.off", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)subIds, false), out _));
        RowBool("sga.underInactive.offSelf", subChild.activeSelf);
        Row("sga.underInactive.on", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)subIds, true), out _));
        RowBool("sga.underInactive.onSelf", subChild.activeSelf);
        DestroyImmediate(inactParent);
        DestroyImmediate(a);
        DestroyImmediate(b);

        // Nested parent-child pairs in BOTH orders: [P, C1] and [C1, P].
        var tNest1 = MakeTree("N1_");
        foreach (var n in new[] { "C2", "C1", "P", "G" }) AddRec<BatchRecorder>(tNest1, n, "N1." + n);
        yield return null;
        int[] pThenC = { tNest1["P"].GetInstanceID(), tNest1["C1"].GetInstanceID() };
        Row("sga.nestedPC.off", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)pThenC, false), out _));
        Row("sga.nestedPC.offSelf", (tNest1["P"].activeSelf ? "+" : "-") + (tNest1["C1"].activeSelf ? "+" : "-"));
        Row("sga.nestedPC.on", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)pThenC, true), out _));
        Row("sga.nestedPC.onSelf", (tNest1["P"].activeSelf ? "+" : "-") + (tNest1["C1"].activeSelf ? "+" : "-"));
        DestroyImmediate(tNest1["P"]);

        var tNest2 = MakeTree("N2_");
        foreach (var n in new[] { "C2", "C1", "P", "G" }) AddRec<BatchRecorder>(tNest2, n, "N2." + n);
        yield return null;
        int[] cThenP = { tNest2["C1"].GetInstanceID(), tNest2["P"].GetInstanceID() };
        Row("sga.nestedCP.off", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)cThenP, false), out _));
        Row("sga.nestedCP.offSelf", (tNest2["P"].activeSelf ? "+" : "-") + (tNest2["C1"].activeSelf ? "+" : "-"));
        Row("sga.nestedCP.on", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)cThenP, true), out _));
        Row("sga.nestedCP.onSelf", (tNest2["P"].activeSelf ? "+" : "-") + (tNest2["C1"].activeSelf ? "+" : "-"));
        DestroyImmediate(tNest2["P"]);

        // Multi-tree with mixed Script Execution Order (first activation and deactivation).
        var seo1 = MakeTree("S1_", activeRoot: false);
        AddRec<BatchLateRecorder>(seo1, "C1", "1C1.late");
        AddRec<BatchRecorder>(seo1, "C2", "1C2");
        AddRec<BatchRecorder>(seo1, "P", "1P");
        AddRec<BatchEarlyRecorder>(seo1, "G", "1G.early");

        var seo2 = MakeTree("S2_", activeRoot: false);
        AddRec<BatchLateRecorder>(seo2, "C1", "2C1.late");
        AddRec<BatchRecorder>(seo2, "C2", "2C2");
        AddRec<BatchRecorder>(seo2, "P", "2P");
        AddRec<BatchEarlyRecorder>(seo2, "G", "2G.early");

        using (var batchSeo = new NativeArray<int>(new[] { seo2["P"].GetInstanceID(), seo1["P"].GetInstanceID() }, Allocator.Temp))
        {
            Row("sga.multiTreeSeo.wake", TraceCall(() => GameObject.SetGameObjectsActive(batchSeo, true), out _));
            Row("sga.multiTreeSeo.off", TraceCall(() => GameObject.SetGameObjectsActive(batchSeo, false), out _));
            Row("sga.multiTreeSeo.on", TraceCall(() => GameObject.SetGameObjectsActive(batchSeo, true), out _));
        }
        DestroyImmediate(seo1["P"]);
        DestroyImmediate(seo2["P"]);

        // Callback destroys later target in the same batch.
        var d0 = new GameObject("sgaD0");
        var d0Rec = d0.AddComponent<BatchRecorder>();
        d0Rec.Label = "D0";
        var d1 = new GameObject("sgaD1");
        var d1Rec = d1.AddComponent<BatchRecorder>();
        d1Rec.Label = "D1";
        d0Rec.Hook = (r, cb) => { if (cb == "D" && d1 != null) DestroyImmediate(d1); };
        int[] destroyBatch = { d0.GetInstanceID(), d1.GetInstanceID() };
        Row("sga.destroyLater.off", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)destroyBatch, false), out var dLogs));
        Row("sga.destroyLater.logs", dLogs);
        RowBool("sga.destroyLater.d1Null", d1 == null);
        DestroyImmediate(d0);

        // Callback mutates later entry in the NativeArray during iteration.
        var m0 = new GameObject("sgaM0");
        var m0Rec = m0.AddComponent<BatchRecorder>();
        m0Rec.Label = "M0";
        var m1 = new GameObject("sgaM1");
        var m1Rec = m1.AddComponent<BatchRecorder>();
        m1Rec.Label = "M1";
        var m2 = new GameObject("sgaM2");
        var m2Rec = m2.AddComponent<BatchRecorder>();
        m2Rec.Label = "M2";
        using (var mutArr = new NativeArray<int>(new[] { m0.GetInstanceID(), m1.GetInstanceID() }, Allocator.Temp))
        {
            var localArr = mutArr;
            m0Rec.Hook = (r, cb) => { if (cb == "D") localArr[1] = m2.GetInstanceID(); };
            Row("sga.mutateLater.off", TraceCall(() => GameObject.SetGameObjectsActive(localArr, false), out _));
            Row("sga.mutateLater.self", (m0.activeSelf ? "+" : "-") + (m1.activeSelf ? "+" : "-") + (m2.activeSelf ? "+" : "-"));
        }
        DestroyImmediate(m0);
        DestroyImmediate(m1);
        DestroyImmediate(m2);

        // Reentrant self-toggle during OnDisable logs Unity's transition error and continues batch.
        var r0 = new GameObject("sgaR0");
        var r0Rec = r0.AddComponent<BatchRecorder>();
        r0Rec.Label = "R0";
        var r1 = new GameObject("sgaR1");
        var r1Rec = r1.AddComponent<BatchRecorder>();
        r1Rec.Label = "R1";
        bool reentered = false;
        r0Rec.Hook = (r, cb) =>
        {
            if (cb == "D" && !reentered)
            {
                reentered = true;
                r.gameObject.SetActive(true);
            }
        };
        int[] reentBatch = { r0.GetInstanceID(), r1.GetInstanceID() };
        Row("sga.reentrant.off", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)reentBatch, false), out var rLogs));
        Row("sga.reentrant.logs", rLogs);
        Row("sga.reentrant.self", (r0.activeSelf ? "+" : "-") + (r1.activeSelf ? "+" : "-"));
        DestroyImmediate(r0);
        DestroyImmediate(r1);

        // Loaded prefab asset passed to SetGameObjectsActive: toggles activeSelf without callbacks.
        var prefabAsset = Resources.Load<GameObject>("BatchPrefab");
        bool origPrefabActive = prefabAsset.activeSelf;
        int[] prefabIds = { prefabAsset.GetInstanceID() };
        Row("sga.prefabAsset.off", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)prefabIds, false), out var pOffLogs));
        RowBool("sga.prefabAsset.offSelf", prefabAsset.activeSelf);
        Row("sga.prefabAsset.offLogs", pOffLogs);
        Row("sga.prefabAsset.on", TraceCall(() => GameObject.SetGameObjectsActive((ReadOnlySpan<int>)prefabIds, origPrefabActive), out var pOnLogs));
        RowBool("sga.prefabAsset.onSelf", prefabAsset.activeSelf);
        Row("sga.prefabAsset.onLogs", pOnLogs);
    }

    // ------------------------------------------------------------------ InstantiateGameObjects

    static IEnumerator RunInstantiateGameObjectsCases()
    {
        // Validation & main-thread checks.
        var arr0 = new NativeArray<int>(0, Allocator.Persistent);
        var arr1 = new NativeArray<int>(1, Allocator.Persistent);
        var arr2a = new NativeArray<int>(2, Allocator.Persistent);
        var arr2b = new NativeArray<int>(2, Allocator.Persistent);
        try
        {
            Row("igo.uninitIds", CatchEx(() => GameObject.InstantiateGameObjects(0, 1, default, arr1)));
            Row("igo.uninitTransforms", CatchEx(() => GameObject.InstantiateGameObjects(0, 1, arr1, default)));
            Row("igo.countZeroEmpty", CatchEx(() => GameObject.InstantiateGameObjects(0, 0, arr0, arr0)));

            arr2a[0] = 777; arr2a[1] = 778;
            arr2b[0] = 887; arr2b[1] = 888;
            Row("igo.countZeroMismatched", CatchEx(() => GameObject.InstantiateGameObjects(0, 0, arr2a, arr2b)));
            Row("igo.countZeroSentinels", arr2a[0] + "," + arr2a[1] + "|" + arr2b[0] + "," + arr2b[1]);

            Row("igo.countNegEmpty", CatchEx(() => GameObject.InstantiateGameObjects(0, -1, arr0, arr0)));
            Row("igo.countNegNonEmpty", CatchEx(() => GameObject.InstantiateGameObjects(0, -1, arr2a, arr2b)));
            Row("igo.sizeMismatchIds", CatchEx(() => GameObject.InstantiateGameObjects(0, 2, arr1, arr2b)));
            Row("igo.sizeMismatchTransforms", CatchEx(() => GameObject.InstantiateGameObjects(0, 2, arr2a, arr1)));

            Row("igo.offThread.countZero", CatchOffThread(() => GameObject.InstantiateGameObjects(0, 0, arr2a, arr2b)));
            Row("igo.offThread.countOne", CatchOffThread(() => GameObject.InstantiateGameObjects(0, 1, arr1, arr1)));
        }
        finally
        {
            arr0.Dispose(); arr1.Dispose(); arr2a.Dispose(); arr2b.Dispose();
        }

        // Invalid / non-GameObject / destroyed sources overwrite all output slots with 0.
        var helper = new GameObject("igoHelper");
        var helperRec = helper.AddComponent<BatchRecorder>();
        var so = ScriptableObject.CreateInstance<ScriptableObject>();
        var dead = new GameObject("igoDead");
        int deadId = dead.GetInstanceID();
        DestroyImmediate(dead);
        var invalidCases = new (string Name, int Id)[]
        {
            ("zero", 0),
            ("negUnknown", -999999),
            ("posUnknown", 999999),
            ("transform", helper.transform.GetInstanceID()),
            ("behaviour", helperRec.GetInstanceID()),
            ("scriptable", so.GetInstanceID()),
            ("destroyed", deadId),
        };
        var ids3 = new NativeArray<int>(3, Allocator.Temp);
        var trs3 = new NativeArray<int>(3, Allocator.Temp);
        try
        {
            foreach (var c in invalidCases)
            {
                for (int i = 0; i < 3; i++) { ids3[i] = 777 + i; trs3[i] = 888 + i; }
                string trace = TraceCall(() => GameObject.InstantiateGameObjects(c.Id, 3, ids3, trs3), out var logs);
                string vals = ids3[0] + "," + ids3[1] + "," + ids3[2] + "|" + trs3[0] + "," + trs3[1] + "," + trs3[2];
                Row("igo.invalid." + c.Name, vals + "|trace=" + trace + "|logs=" + logs);
            }
        }
        finally
        {
            ids3.Dispose(); trs3.Dispose();
        }
        DestroyImmediate(so);
        DestroyImmediate(helper);

        // Runtime hierarchy source under a transformed parent, with SEO, inactive child, peer ref, hideFlags,
        // and Awake inspecting the output NativeArrays.
        var parent = new GameObject("igoParent");
        parent.transform.position = new Vector3(10f, 20f, 30f);
        parent.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        parent.transform.localScale = new Vector3(2f, 3f, 4f);

        var src = new GameObject("igoSrc");
        src.transform.SetParent(parent.transform, false);
        src.transform.localPosition = new Vector3(1f, 2f, 3f);
        src.transform.localRotation = Quaternion.Euler(0f, 45f, 0f);
        src.transform.localScale = new Vector3(0.5f, 0.5f, 0.5f);
        src.layer = 5;
        src.tag = "MainCamera";
        src.hideFlags = HideFlags.NotEditable;

        var srcC1 = new GameObject("C1");
        srcC1.transform.SetParent(src.transform, false);
        var srcG = new GameObject("G");
        srcG.transform.SetParent(srcC1.transform, false);
        var srcC2 = new GameObject("C2");
        srcC2.transform.SetParent(src.transform, false);
        var srcInact = new GameObject("Inact");
        srcInact.transform.SetParent(src.transform, false);
        srcInact.SetActive(false);

        // Add components in non-pre-order on source to verify clones follow pre-order + SEO.
        var recInact = srcInact.AddComponent<BatchRecorder>(); recInact.Label = "Inact";
        var recC2 = srcC2.AddComponent<BatchRecorder>(); recC2.Label = "C2";
        var recLate = srcC1.AddComponent<BatchLateRecorder>(); recLate.Label = "C1.late";
        var recC1 = srcC1.AddComponent<BatchRecorder>(); recC1.Label = "C1";
        var recP = src.AddComponent<BatchRecorder>(); recP.Label = "P"; recP.Peer = srcC2;
        var recG = srcG.AddComponent<BatchEarlyRecorder>(); recG.Label = "G.early";
        yield return null;

        var rtIds = new NativeArray<int>(3, Allocator.Temp);
        var rtTrs = new NativeArray<int>(3, Allocator.Temp);
        try
        {
            for (int i = 0; i < 3; i++) { rtIds[i] = 777 + i; rtTrs[i] = 888 + i; }
            var awakeSnapshots = new List<string>();
            var localIds = rtIds;
            var localTrs = rtTrs;
            StaticHook = (r, cb) =>
            {
                if (cb == "A" && r.Label == "P")
                {
                    var parts = new string[3];
                    for (int k = 0; k < 3; k++)
                    {
                        string idState = localIds[k] == 777 + k ? "sentinel" : (localIds[k] < 0 && Resources.InstanceIDToObject(localIds[k]) != null ? "valid" : "other:" + localIds[k]);
                        string trState = localTrs[k] == 888 + k ? "sentinel" : (localTrs[k] < 0 && Resources.InstanceIDToObject(localTrs[k]) != null ? "valid" : "other:" + localTrs[k]);
                        parts[k] = idState + "/" + trState;
                    }
                    awakeSnapshots.Add(string.Join(",", parts));
                }
            };
            string trace = TraceCall(() => GameObject.InstantiateGameObjects(src.GetInstanceID(), 3, localIds, localTrs), out var logs);
            StaticHook = null;

            Row("igo.runtime.trace", trace);
            Row("igo.runtime.logs", logs);
            Row("igo.runtime.awakeArrayView", string.Join(" ; ", awakeSnapshots.ToArray()));

            var distinctIds = new HashSet<int>();
            var distinctTrs = new HashSet<int>();
            var copies = new GameObject[3];
            for (int i = 0; i < 3; i++)
            {
                var go = Resources.InstanceIDToObject(rtIds[i]) as GameObject;
                var tr = Resources.InstanceIDToObject(rtTrs[i]) as Transform;
                copies[i] = go;
                distinctIds.Add(rtIds[i]);
                distinctTrs.Add(rtTrs[i]);
                var copyP = go != null ? go.GetComponent<BatchRecorder>() : null;
                var copyC2 = go != null ? go.transform.Find("C2")?.gameObject : null;
                var copyInact = go != null ? go.transform.Find("Inact")?.gameObject : null;
                bool ok = go != null && tr != null && ReferenceEquals(go.transform, tr)
                    && rtIds[i] < 0 && rtTrs[i] < 0 && go.transform.parent == null
                    && copyP != null && copyC2 != null && ReferenceEquals(copyP.Peer, copyC2) && !ReferenceEquals(copyP.Peer, srcC2)
                    && copyInact != null && !copyInact.activeSelf && !copyInact.activeInHierarchy;
                string summary = string.Format(CultureInfo.InvariantCulture,
                    "ok={0}|name={1}|pos={2}|rot={3}|scale={4}|layer={5}|tag={6}|flags={7}|active={8}{9}",
                    ok, go != null ? go.name : "null",
                    go != null ? FmtVec(go.transform.position) : "null",
                    go != null ? FmtQuat(go.transform.rotation) : "null",
                    go != null ? FmtVec(go.transform.localScale) : "null",
                    go != null ? go.layer : -1,
                    go != null ? go.tag : "null",
                    go != null ? go.hideFlags.ToString() : "null",
                    go != null && go.activeSelf ? "+" : "-",
                    go != null && go.activeInHierarchy ? "+" : "-");
                Row("igo.runtime.copy" + i, summary);
            }
            RowBool("igo.runtime.distinctIds", distinctIds.Count == 3 && distinctTrs.Count == 3);
            foreach (var c in copies) if (c != null) DestroyImmediate(c);
        }
        finally
        {
            rtIds.Dispose(); rtTrs.Dispose();
        }
        DestroyImmediate(parent);

        // Inactive source: copies stay inactive, no Awake/OnEnable, valid IDs written.
        var inactSrc = new GameObject("igoInactSrc");
        inactSrc.SetActive(false);
        var inactRec = inactSrc.AddComponent<BatchRecorder>(); inactRec.Label = "IS";
        var inactChild = new GameObject("ISChild");
        inactChild.transform.SetParent(inactSrc.transform, false);
        var inactChildRec = inactChild.AddComponent<BatchRecorder>(); inactChildRec.Label = "ISC";
        using (var ids = new NativeArray<int>(2, Allocator.Temp))
        using (var trs = new NativeArray<int>(2, Allocator.Temp))
        {
            Row("igo.inactiveSrc.trace", TraceCall(() => GameObject.InstantiateGameObjects(inactSrc.GetInstanceID(), 2, ids, trs), out _));
            for (int i = 0; i < 2; i++)
            {
                var go = Resources.InstanceIDToObject(ids[i]) as GameObject;
                var tr = Resources.InstanceIDToObject(trs[i]) as Transform;
                Row("igo.inactiveSrc.copy" + i,
                    (go != null && ReferenceEquals(go.transform, tr) && ids[i] < 0) + "|" +
                    (go != null ? go.name : "null") + "|" +
                    (go != null && go.activeSelf ? "+" : "-") + (go != null && go.activeInHierarchy ? "+" : "-"));
                if (go != null) DestroyImmediate(go);
            }
        }
        DestroyImmediate(inactSrc);

        // Active source under an inactive parent: parentless copies ARE active and wake!
        var offParent = new GameObject("igoOffParent");
        offParent.SetActive(false);
        var activeChild = new GameObject("igoActiveChild");
        activeChild.transform.SetParent(offParent.transform, false);
        var activeChildRec = activeChild.AddComponent<BatchRecorder>(); activeChildRec.Label = "AC";
        using (var ids = new NativeArray<int>(2, Allocator.Temp))
        using (var trs = new NativeArray<int>(2, Allocator.Temp))
        {
            Row("igo.activeUnderInactiveParent.trace", TraceCall(() => GameObject.InstantiateGameObjects(activeChild.GetInstanceID(), 2, ids, trs), out _));
            for (int i = 0; i < 2; i++)
            {
                var go = Resources.InstanceIDToObject(ids[i]) as GameObject;
                Row("igo.activeUnderInactiveParent.copy" + i,
                    (go != null && go.activeSelf && go.activeInHierarchy && go.transform.parent == null).ToString());
                if (go != null) DestroyImmediate(go);
            }
        }
        DestroyImmediate(offParent);

        // Prefab asset sources (active & inactive).
        var prefabActive = Resources.Load<GameObject>("BatchPrefab");
        using (var ids = new NativeArray<int>(2, Allocator.Temp))
        using (var trs = new NativeArray<int>(2, Allocator.Temp))
        {
            Row("igo.prefabActive.trace", TraceCall(() => GameObject.InstantiateGameObjects(prefabActive.GetInstanceID(), 2, ids, trs), out var pLogs));
            Row("igo.prefabActive.logs", pLogs);
            for (int i = 0; i < 2; i++)
            {
                var go = Resources.InstanceIDToObject(ids[i]) as GameObject;
                var tr = Resources.InstanceIDToObject(trs[i]) as Transform;
                var pRec = go != null ? go.GetComponent<BatchRecorder>() : null;
                var c2 = go != null ? go.transform.Find("FC2")?.gameObject : null;
                var inact = go != null ? go.transform.Find("FInactive")?.gameObject : null;
                bool ok = go != null && ReferenceEquals(go.transform, tr) && ids[i] < 0
                    && pRec != null && c2 != null && ReferenceEquals(pRec.Peer, c2)
                    && inact != null && !inact.activeSelf;
                Row("igo.prefabActive.copy" + i,
                    ok + "|" + (go != null ? go.name : "null") + "|" +
                    (go != null ? FmtVec(go.transform.position) : "null") + "|" +
                    (go != null ? FmtVec(go.transform.localScale) : "null") + "|" +
                    (go != null ? go.hideFlags.ToString() : "null"));
                if (go != null) DestroyImmediate(go);
            }
        }

        var prefabInactive = Resources.Load<GameObject>("BatchInactivePrefab");
        using (var ids = new NativeArray<int>(2, Allocator.Temp))
        using (var trs = new NativeArray<int>(2, Allocator.Temp))
        {
            Row("igo.prefabInactive.trace", TraceCall(() => GameObject.InstantiateGameObjects(prefabInactive.GetInstanceID(), 2, ids, trs), out _));
            for (int i = 0; i < 2; i++)
            {
                var go = Resources.InstanceIDToObject(ids[i]) as GameObject;
                Row("igo.prefabInactive.copy" + i,
                    (go != null && !go.activeSelf && !go.activeInHierarchy && ids[i] < 0) + "|" + (go != null ? go.name : "null"));
                if (go != null) DestroyImmediate(go);
            }
        }

        // DestinationScene placement & active-scene switches during copy 0 Awake.
        var initialActive = SceneManager.GetActiveScene();
        var sceneB = SceneManager.CreateScene("BatchSceneB");
        var sceneC = SceneManager.CreateScene("BatchSceneC");
        var tempUnload = SceneManager.CreateScene("BatchSceneUnloaded");
        var unloadOp = SceneManager.UnloadSceneAsync(tempUnload);
        while (unloadOp != null && !unloadOp.isDone) yield return null;

        var ddolHolder = new GameObject("BatchDdolHolder");
        DontDestroyOnLoad(ddolHolder);
        var ddolScene = ddolHolder.scene;

        var sceneSrc = new GameObject("igoSceneSrc");
        var sceneSrcRec = sceneSrc.AddComponent<BatchRecorder>();
        sceneSrcRec.Label = "SS";
        yield return null;

        using (var ids = new NativeArray<int>(2, Allocator.Temp))
        using (var trs = new NativeArray<int>(2, Allocator.Temp))
        {
            // default destinationScene -> active scene
            GameObject.InstantiateGameObjects(sceneSrc.GetInstanceID(), 2, ids, trs);
            var g0 = (GameObject)Resources.InstanceIDToObject(ids[0]);
            var g1 = (GameObject)Resources.InstanceIDToObject(ids[1]);
            Row("igo.scene.default", g0.scene.name + "," + g1.scene.name);
            DestroyImmediate(g0); DestroyImmediate(g1);

            // explicit loaded non-active scene
            GameObject.InstantiateGameObjects(sceneSrc.GetInstanceID(), 2, ids, trs, sceneB);
            g0 = (GameObject)Resources.InstanceIDToObject(ids[0]);
            g1 = (GameObject)Resources.InstanceIDToObject(ids[1]);
            Row("igo.scene.explicit", g0.scene.name + "," + g1.scene.name);
            DestroyImmediate(g0); DestroyImmediate(g1);

            // DontDestroyOnLoad scene
            GameObject.InstantiateGameObjects(sceneSrc.GetInstanceID(), 2, ids, trs, ddolScene);
            g0 = (GameObject)Resources.InstanceIDToObject(ids[0]);
            g1 = (GameObject)Resources.InstanceIDToObject(ids[1]);
            Row("igo.scene.ddol", g0.scene.name + "," + g1.scene.name);
            DestroyImmediate(g0); DestroyImmediate(g1);

            // unloaded scene -> falls back to active scene
            GameObject.InstantiateGameObjects(sceneSrc.GetInstanceID(), 2, ids, trs, tempUnload);
            g0 = (GameObject)Resources.InstanceIDToObject(ids[0]);
            g1 = (GameObject)Resources.InstanceIDToObject(ids[1]);
            Row("igo.scene.unloaded", g0.scene.name + "," + g1.scene.name);
            DestroyImmediate(g0); DestroyImmediate(g1);

            // Active scene switched during copy 0 Awake, with default destinationScene
            int switchCount = 0;
            StaticHook = (r, cb) =>
            {
                if (cb == "A" && r.Label == "SS" && switchCount++ == 0)
                    SceneManager.SetActiveScene(sceneB);
            };
            GameObject.InstantiateGameObjects(sceneSrc.GetInstanceID(), 2, ids, trs);
            StaticHook = null;
            g0 = (GameObject)Resources.InstanceIDToObject(ids[0]);
            g1 = (GameObject)Resources.InstanceIDToObject(ids[1]);
            Row("igo.scene.switchDuringDefault", g0.scene.name + "," + g1.scene.name);
            DestroyImmediate(g0); DestroyImmediate(g1);
            SceneManager.SetActiveScene(initialActive);

            // Active scene switched during copy 0 Awake, with explicit destinationScene (sceneB)
            switchCount = 0;
            StaticHook = (r, cb) =>
            {
                if (cb == "A" && r.Label == "SS" && switchCount++ == 0)
                    SceneManager.SetActiveScene(sceneC);
            };
            GameObject.InstantiateGameObjects(sceneSrc.GetInstanceID(), 2, ids, trs, sceneB);
            StaticHook = null;
            g0 = (GameObject)Resources.InstanceIDToObject(ids[0]);
            g1 = (GameObject)Resources.InstanceIDToObject(ids[1]);
            Row("igo.scene.switchDuringExplicit", g0.scene.name + "," + g1.scene.name);
            DestroyImmediate(g0); DestroyImmediate(g1);
            SceneManager.SetActiveScene(initialActive);
        }
        DestroyImmediate(sceneSrc);
        DestroyImmediate(ddolHolder);

        // Awake throws on copy 0: exception logged, throwing script disabled (and gets OnDisable),
        // sibling script still wakes, output IDs written, copy 1 still created and woken.
        var throwSrc = new GameObject("igoThrowSrc");
        var throwRecA = throwSrc.AddComponent<BatchRecorder>(); throwRecA.Label = "TA";
        var throwRecB = throwSrc.AddComponent<BatchRecorder>(); throwRecB.Label = "TB";
        yield return null;
        using (var ids = new NativeArray<int>(2, Allocator.Temp))
        using (var trs = new NativeArray<int>(2, Allocator.Temp))
        {
            int taCount = 0;
            StaticHook = (r, cb) =>
            {
                if (cb == "A" && r.Label == "TA" && taCount++ == 0)
                    throw new InvalidOperationException("boom-copy0");
            };
            Row("igo.awakeThrows.trace", TraceCall(() => GameObject.InstantiateGameObjects(throwSrc.GetInstanceID(), 2, ids, trs), out var tLogs));
            StaticHook = null;
            Row("igo.awakeThrows.logs", tLogs);
            var c0 = (GameObject)Resources.InstanceIDToObject(ids[0]);
            var c1 = (GameObject)Resources.InstanceIDToObject(ids[1]);
            var c0Recs = c0.GetComponents<BatchRecorder>();
            var c1Recs = c1.GetComponents<BatchRecorder>();
            Row("igo.awakeThrows.enabled",
                (c0Recs[0].enabled ? "+" : "-") + (c0Recs[1].enabled ? "+" : "-") + "|" +
                (c1Recs[0].enabled ? "+" : "-") + (c1Recs[1].enabled ? "+" : "-"));
            DestroyImmediate(c0);
            DestroyImmediate(c1);
        }
        DestroyImmediate(throwSrc);

        // Aliased output arrays (same NativeArray passed for both): Transform ID wins.
        var aliasSrc = new GameObject("igoAliasSrc");
        using (var same = new NativeArray<int>(2, Allocator.Temp))
        {
            GameObject.InstantiateGameObjects(aliasSrc.GetInstanceID(), 2, same, same);
            var o0 = Resources.InstanceIDToObject(same[0]);
            var o1 = Resources.InstanceIDToObject(same[1]);
            Row("igo.aliasedArrays", (o0 is Transform) + "," + (o1 is Transform) + "," + (same[0] != same[1]));
            if (o0 is Transform t0) DestroyImmediate(t0.gameObject);
            if (o1 is Transform t1) DestroyImmediate(t1.gameObject);
        }
        DestroyImmediate(aliasSrc);

        // Deferred Destroy(source) during copy 0 Awake: copy 1 still succeeds.
        var defSrc = new GameObject("igoDefSrc");
        var defRec = defSrc.AddComponent<BatchRecorder>(); defRec.Label = "DS";
        yield return null;
        using (var ids = new NativeArray<int>(2, Allocator.Temp))
        using (var trs = new NativeArray<int>(2, Allocator.Temp))
        {
            int dsCount = 0;
            StaticHook = (r, cb) =>
            {
                if (cb == "A" && r.Label == "DS" && dsCount++ == 0)
                    Destroy(defSrc);
            };
            Row("igo.deferredDestroySource.trace", TraceCall(() => GameObject.InstantiateGameObjects(defSrc.GetInstanceID(), 2, ids, trs), out _));
            StaticHook = null;
            var c0 = Resources.InstanceIDToObject(ids[0]) as GameObject;
            var c1 = Resources.InstanceIDToObject(ids[1]) as GameObject;
            RowBool("igo.deferredDestroySource.bothValid", c0 != null && c1 != null && ids[0] != ids[1]);
            if (c0 != null) DestroyImmediate(c0);
            if (c1 != null) DestroyImmediate(c1);
        }
        yield return null;
    }

    // ------------------------------------------------------------------ Scene prefab instances

    static IEnumerator RunPrefabSceneCases()
    {
        yield return CheckPrefabScene("prefabSceneA", "PrefabOrderA", "OwnA");
        yield return CheckPrefabScene("prefabSceneB", "PrefabOrderB", "OwnB");
    }

    static IEnumerator CheckPrefabScene(string prefix, string sceneName, string ownLabel)
    {
        s_Trace.Clear();
        s_Recording = true;
        var op = SceneManager.LoadSceneAsync(sceneName, LoadSceneMode.Additive);
        while (!op.isDone) yield return null;
        s_Recording = false;
        var events = s_Trace.ToArray();
        s_Trace.Clear();

        s_Diag.WriteLine(prefix + ".raw: " + string.Join(" ", events));

        // 1. Execution order across all prefab instances and scene-own objects:
        //    every Early (-10) before every Default (0) before every Late (+10).
        int maxRank = -100;
        bool seoMonotonic = true;
        foreach (var e in events)
        {
            int rank = e.Contains(".early:") ? -10 : (e.Contains(".late:") ? 10 : 0);
            if (rank < maxRank) seoMonotonic = false;
            if (rank > maxRank) maxRank = rank;
        }
        RowBool(prefix + ".seoMonotonic", seoMonotonic);

        // 2. Within default execution order, every prefab instance script wakes before the scene's own object.
        int lastPrefabDefault = -1;
        int firstOwnDefault = int.MaxValue;
        for (int i = 0; i < events.Length; i++)
        {
            var e = events[i];
            if (e.Contains(".early:") || e.Contains(".late:")) continue;
            if (e.StartsWith(ownLabel + ":", StringComparison.Ordinal))
            {
                if (i < firstOwnDefault) firstOwnDefault = i;
            }
            else
            {
                lastPrefabDefault = i;
            }
        }
        RowBool(prefix + ".prefabsBeforeOwn", lastPrefabDefault >= 0 && lastPrefabDefault < firstOwnDefault);

        // 3. Per-instance internal wake order (each instance independently filtered):
        //    Early (G) -> Default in reverse pre-order (C2, C1, P) -> Late (C1.late).
        foreach (var inst in new[] { "PA", "PB", "PC" })
        {
            var instEvents = events.Where(e => e.StartsWith(inst + "_", StringComparison.Ordinal)).ToArray();
            Row(prefix + "." + inst + ".internal", string.Join(" ", instEvents));
        }

        // 4. Instance ID signs: prefab instances negative, scene-own positive.
        var scene = SceneManager.GetSceneByName(sceneName);
        var signs = new List<string>();
        GameObject paRoot = null;
        foreach (var root in scene.GetRootGameObjects())
        {
            if (root.name == "PA") paRoot = root;
            foreach (var r in root.GetComponentsInChildren<BatchRecorder>(true))
                if (!string.IsNullOrEmpty(r.Label))
                    signs.Add(r.Label + (r.GetInstanceID() < 0 ? "-" : "+"));
        }
        signs.Sort(StringComparer.Ordinal);
        Row(prefix + ".idSigns", string.Join(" ", signs.ToArray()));

        // 5. Diagnostic: relative order of PA, PB, PC default-order wakes (not compared in values.jsonl,
        //    since equal-order wake order among instances of one prefab is unspecified by Unity).
        var instOrder = events
            .Where(e => e.EndsWith("_P:A++", StringComparison.Ordinal))
            .Select(e => e.Substring(0, 2))
            .ToArray();
        s_Diag.WriteLine(prefix + ".instanceOrder: " + string.Join(" ", instOrder));

        // 6. Post-load toggle of PA (deactivation post-order, reactivation SEO + descending ID = pre-order).
        yield return null;
        Row(prefix + ".PA.off", TraceCall(() => paRoot.SetActive(false), out _));
        Row(prefix + ".PA.on", TraceCall(() => paRoot.SetActive(true), out _));

        var unload = SceneManager.UnloadSceneAsync(scene);
        while (unload != null && !unload.isDone) yield return null;
    }
}
