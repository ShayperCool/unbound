using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using UnityEngine;
using UnityEngine.Analytics;
using UnityEngine.Events;
using UnityEngine.Networking;
using UnityEngine.TestTools;
using Object = UnityEngine.Object;

[Serializable]
public sealed class CoreUtilsEventInt : UnityEvent<int> { }
[Serializable]
public sealed class CoreUtilsEventPair : UnityEvent<int, string> { }
[Serializable]
public sealed class CoreUtilsEventTriple : UnityEvent<int, string, bool> { }
[Serializable]
public sealed class CoreUtilsEventQuad : UnityEvent<int, string, bool, float> { }

public sealed class CoreUtilsExposedEvent : UnityEvent
{
    public MethodInfo CallFindMethodImpl(string name, object target) => FindMethod_Impl(name, target);
    public bool CallValidate3(MethodInfo m, object target, PersistentListenerMode mode) => ValidateRegistration(m, target, mode);
    public bool CallValidate4(MethodInfo m, object target, PersistentListenerMode mode, Type argType) => ValidateRegistration(m, target, mode, argType);
    public void CallRegister3(int index, object target, MethodInfo m) => RegisterPersistentListener(index, target, m);
    public void CallRegister4(int index, object target, Type targetType, MethodInfo m) => RegisterPersistentListener(index, target, targetType, m);
}

public sealed class CoreUtilsAliasEvent : UnityEvent
{
    public int FindCalls;
    protected override MethodInfo FindMethod_Impl(string name, Type targetObjType)
    {
        FindCalls++;
        return base.FindMethod_Impl(name == "AliasPing" ? "Ping" : name, targetObjType);
    }
}

[Serializable]
public struct SampleAnalyticDatum
{
    public int id;
    public string label;
}

static class CoreUtilsProbe
{
    delegate void ResetListContentsIntDelegate(List<int> list, ReadOnlySpan<int> span);
    static readonly StringBuilder s_Out = new StringBuilder();

    static void Emit(string key, object value)
    {
        string text;
        if (value == null) text = "null";
        else if (value is bool b) text = b ? "true" : "false";
        else if (value is float f) text = float.IsNaN(f) ? "NaN" : f.ToString("R", CultureInfo.InvariantCulture);
        else if (value is Vector2 v2) text = $"({Fmt(v2.x)},{Fmt(v2.y)})";
        else if (value is Vector3 v3) text = $"({Fmt(v3.x)},{Fmt(v3.y)},{Fmt(v3.z)})";
        else text = value.ToString();
        s_Out.Append("{\"k\":").Append(JsonStr(key)).Append(",\"v\":").Append(JsonStr(text)).Append("}\n");
    }

    static string Fmt(float f) => float.IsNaN(f) ? "NaN" : f.ToString("R", CultureInfo.InvariantCulture);

    static string JsonStr(string s)
    {
        var sb = new StringBuilder(s.Length + 2);
        sb.Append('"');
        foreach (char c in s)
        {
            if (c == '\\') sb.Append("\\\\");
            else if (c == '"') sb.Append("\\\"");
            else if (c == '\n') sb.Append("\\n");
            else if (c == '\r') sb.Append("\\r");
            else if (c == '\t') sb.Append("\\t");
            else sb.Append(c);
        }
        sb.Append('"');
        return sb.ToString();
    }

    static string TryRun(Action a)
    {
        try { a(); return "ok"; }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return e.GetType().Name + ":" + e.Message; }
        catch (Exception e) { return e.GetType().Name + ":" + e.Message; }
    }

    static string TryEval(Func<object> f)
    {
        try { var r = f(); return r == null ? "null" : r.ToString(); }
        catch (TargetInvocationException tie) { var e = tie.InnerException ?? tie; return "ERR:" + e.GetType().Name; }
        catch (Exception e) { return "ERR:" + e.GetType().Name; }
    }

    [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
    static void Record()
    {
        var dir = Environment.GetEnvironmentVariable("CORE_UTILS_OUT");
        if (string.IsNullOrEmpty(dir)) return;
        Directory.CreateDirectory(dir);
        int code = 0;
        try
        {
            RecordSnapping();
            RecordNoAllocHelpers();
            RecordExcludeFromCoverage();
            RecordDataList();
            RecordUnityEventBaseHelpers();
            RecordWebRequestSuppressErrors();

            s_Out.Append("{\"k\":\"complete\",\"v\":true}\n");
            File.WriteAllText(Path.Combine(dir, "values.jsonl"), s_Out.ToString(), new UTF8Encoding(false));
        }
        catch (Exception e)
        {
            Debug.LogException(e);
            code = 1;
        }
        finally
        {
            UnityEditor.EditorApplication.Exit(code);
        }
    }

    static void RecordSnapping()
    {
        float[] vals = { 0f, 1.4f, 1.6f, -1.4f, -1.6f, 0.5f, 1.5f, 2.5f, -0.5f, -1.5f, -2.5f, 0.25f, 0.75f, 1.25f, 3.7f, -3.7f };
        float[] snaps = { 1f, 0.5f, 0f, -1f, -0.5f };
        foreach (float s in snaps)
            foreach (float v in vals)
                Emit($"snap.f.{Fmt(v)}.{Fmt(s)}", Snapping.Snap(v, s));

        Emit("snap.f.nan.1", Snapping.Snap(float.NaN, 1f));
        Emit("snap.f.1.5.nan", Snapping.Snap(1.5f, float.NaN));
        Emit("snap.f.inf.1", Snapping.Snap(float.PositiveInfinity, 1f));
        Emit("snap.f.1.5.inf", Snapping.Snap(1.5f, float.PositiveInfinity));
        Emit("snap.f.1.5.tiny", Snapping.Snap(1.5f, 1e-7f));

        Emit("snap.v2.norm", Snapping.Snap(new Vector2(1.4f, 2.6f), new Vector2(1f, 0.5f)));
        Emit("snap.v2.zeroX", Snapping.Snap(new Vector2(1.4f, 2.6f), new Vector2(0f, 0.5f)));
        Emit("snap.v2.zeroY", Snapping.Snap(new Vector2(1.4f, 2.6f), new Vector2(1f, 0f)));
        Emit("snap.v2.neg", Snapping.Snap(new Vector2(1.4f, -2.6f), new Vector2(-0.5f, -1f)));
        Emit("snap.v2.mid", Snapping.Snap(new Vector2(0.5f, 1.5f), new Vector2(1f, 1f)));

        var v3 = new Vector3(1.4f, 2.6f, -3.4f);
        var s3 = new Vector3(1f, 0.5f, 2f);
        Emit("snap.v3.default", Snapping.Snap(v3, s3));
        Emit("snap.v3.none", Snapping.Snap(v3, s3, SnapAxis.None));
        Emit("snap.v3.x", Snapping.Snap(v3, s3, SnapAxis.X));
        Emit("snap.v3.y", Snapping.Snap(v3, s3, SnapAxis.Y));
        Emit("snap.v3.z", Snapping.Snap(v3, s3, SnapAxis.Z));
        Emit("snap.v3.xz", Snapping.Snap(v3, s3, SnapAxis.X | SnapAxis.Z));
        Emit("snap.v3.all", Snapping.Snap(v3, s3, SnapAxis.All));
        Emit("snap.v3.zeroX", Snapping.Snap(v3, new Vector3(0f, 0.5f, 2f), SnapAxis.All));
        Emit("snap.v3.neg", Snapping.Snap(v3, new Vector3(-0.5f, 1f, -1f), SnapAxis.All));

        var isCard = typeof(Snapping).GetMethod("IsCardinalDirection", BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
        Emit("snap.isCard.found", isCard != null);
        if (isCard != null)
        {
            (string name, Vector3 dir)[] dirs =
            {
                ("px", new Vector3(1, 0, 0)), ("nx", new Vector3(-1, 0, 0)),
                ("py", new Vector3(0, 1, 0)), ("ny", new Vector3(0, -1, 0)),
                ("pz", new Vector3(0, 0, 1)), ("nz", new Vector3(0, 0, -1)),
                ("zero", Vector3.zero), ("twoX", new Vector3(2, 0, 0)), ("halfX", new Vector3(0.5f, 0, 0)),
                ("diag2", new Vector3(1, 1, 0)), ("diag3", new Vector3(1, 1, 1)),
                ("eps1e7", new Vector3(1, 1e-7f, 0)), ("eps1e6", new Vector3(1, 1e-6f, 0)),
                ("eps1e5", new Vector3(1, 1e-5f, 0)), ("eps1e4", new Vector3(1, 1e-4f, 0)),
                ("eps1e3", new Vector3(1, 1e-3f, 0)), ("eps1e2", new Vector3(1, 1e-2f, 0)),
                ("floatEps", new Vector3(1, float.Epsilon, 0)),
            };
            foreach (var d in dirs)
                Emit("snap.isCard." + d.name, (bool)isCard.Invoke(null, new object[] { d.dir }));
        }
    }

    static void RecordNoAllocHelpers()
    {
        var t = typeof(Application).Assembly.GetType("UnityEngine.NoAllocHelpers");
        Emit("noalloc.type", t != null);
        if (t == null) return;

        var safeArr = t.GetMethod("SafeLength", BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic, null, new[] { typeof(Array) }, null);
        var safeListOpen = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
            .First(m => m.Name == "SafeLength" && m.IsGenericMethodDefinition);
        var safeListInt = safeListOpen.MakeGenericMethod(typeof(int));

        Emit("noalloc.safeArr.null", safeArr.Invoke(null, new object[] { null }));
        Emit("noalloc.safeArr.empty", safeArr.Invoke(null, new object[] { new int[0] }));
        Emit("noalloc.safeArr.3", safeArr.Invoke(null, new object[] { new int[3] }));
        Emit("noalloc.safeArr.2x3", safeArr.Invoke(null, new object[] { new int[2, 3] }));
        Emit("noalloc.safeList.null", safeListInt.Invoke(null, new object[] { null }));
        Emit("noalloc.safeList.empty", safeListInt.Invoke(null, new object[] { new List<int>() }));
        Emit("noalloc.safeList.3", safeListInt.Invoke(null, new object[] { new List<int> { 1, 2, 3 } }));

        var extractOpen = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
            .First(m => m.Name == "ExtractArrayFromList" && m.IsGenericMethodDefinition);
        var extractInt = extractOpen.MakeGenericMethod(typeof(int));
        var extractTOpen = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
            .First(m => m.Name == "ExtractArrayFromListT" && m.IsGenericMethodDefinition);
        var extractTInt = extractTOpen.MakeGenericMethod(typeof(int));

        Emit("noalloc.extract.null", TryEval(() => extractInt.Invoke(null, new object[] { null })));
        var l1 = new List<int>(8) { 10, 20, 30 };
        var arr1 = (int[])extractInt.Invoke(null, new object[] { l1 });
        Emit("noalloc.extract.len", arr1.Length);
        Emit("noalloc.extract.vals", $"{arr1[0]},{arr1[1]},{arr1[2]}");
        arr1[1] = 99;
        Emit("noalloc.extract.alias", l1[1]);
        var arr1t = (int[])extractTInt.Invoke(null, new object[] { l1 });
        Emit("noalloc.extractT.same", ReferenceEquals(arr1, arr1t));
        var emptyArr = (int[])extractInt.Invoke(null, new object[] { new List<int>() });
        Emit("noalloc.extract.emptyLen", emptyArr.Length);

        var ensureOpen = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
            .First(m => m.Name == "EnsureListElemCount" && m.IsGenericMethodDefinition);
        var ensureInt = ensureOpen.MakeGenericMethod(typeof(int));
        var ensureStr = ensureOpen.MakeGenericMethod(typeof(string));

        Emit("noalloc.ensure.null", TryEval(() => { ensureInt.Invoke(null, new object[] { null, 2 }); return "ok"; }));
        var l2 = new List<int> { 1, 2 };
        ensureInt.Invoke(null, new object[] { l2, 5 });
        Emit("noalloc.ensure.grow", l2.Count + ":" + string.Join(",", l2));
        ensureInt.Invoke(null, new object[] { l2, 2 });
        Emit("noalloc.ensure.shrink", l2.Count + ":" + string.Join(",", l2));
        ensureInt.Invoke(null, new object[] { l2, 0 });
        Emit("noalloc.ensure.zero", l2.Count);
        Emit("noalloc.ensure.neg", TryEval(() => { ensureInt.Invoke(null, new object[] { l2, -1 }); return l2.Count; }));

        var ls = new List<string> { "a" };
        ensureStr.Invoke(null, new object[] { ls, 3 });
        Emit("noalloc.ensure.strGrow", ls.Count + ":" + string.Join(",", ls.Select(x => x ?? "<null>")));
        ensureStr.Invoke(null, new object[] { ls, 1 });
        Emit("noalloc.ensure.strShrink", ls.Count + ":" + string.Join(",", ls.Select(x => x ?? "<null>")));

        var lPre = new List<int>(8) { 10, 20, 30 };
        var lPreArr = (int[])extractInt.Invoke(null, new object[] { lPre });
        ensureInt.Invoke(null, new object[] { lPre, 4 });
        Emit("noalloc.ensure.preSized", $"{lPre.Count}|{lPre.Capacity}|{ReferenceEquals(lPreArr, extractInt.Invoke(null, new object[] { lPre }))}|{string.Join(",", lPre)}");
        var lCleared = new List<int>(8) { 10, 20, 30 };
        lCleared.Clear();
        ensureInt.Invoke(null, new object[] { lCleared, 4 });
        Emit("noalloc.ensure.afterClear", $"{lCleared.Count}|{string.Join(",", lCleared)}");

        var resetSizeOpen = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
            .First(m => m.Name == "ResetListSize" && m.IsGenericMethodDefinition);
        var resetSizeInt = resetSizeOpen.MakeGenericMethod(typeof(int));
        var l3 = new List<int>(8) { 4, 5, 6 };
        var l3Arr = (int[])extractInt.Invoke(null, new object[] { l3 });
        resetSizeInt.Invoke(null, new object[] { l3, 5 });
        Emit("noalloc.resetSize.growCap", l3.Count + ":" + string.Join(",", l3.Take(3)));
        resetSizeInt.Invoke(null, new object[] { l3, 2 });
        Emit("noalloc.resetSize.shrink", l3.Count + ":" + string.Join(",", l3));
        var assertLogs = new List<string>();
        Application.LogCallback onAssert = (cond, _, type) => assertLogs.Add(type + ":" + cond);
        Application.logMessageReceived += onAssert;
        try
        {
            resetSizeInt.Invoke(null, new object[] { l3, 20 });
        }
        finally
        {
            Application.logMessageReceived -= onAssert;
        }
        Emit("noalloc.resetSize.growBeyond", $"{l3.Count}:{l3[0]},{l3[1]}|cap={l3.Capacity}|sameArr={ReferenceEquals(l3Arr, extractInt.Invoke(null, new object[] { l3 }))}|logs={string.Join(";", assertLogs)}");
        resetSizeInt.Invoke(null, new object[] { l3, 0 });
        Emit("noalloc.resetSize.zero", l3.Count);
        Emit("noalloc.resetSize.neg", TryEval(() => { resetSizeInt.Invoke(null, new object[] { l3, -1 }); return l3.Count; }));
        Emit("noalloc.resetSize.null", TryEval(() => { resetSizeInt.Invoke(null, new object[] { null, 1 }); return "ok"; }));

        var resetContentsOpen = t.GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
            .FirstOrDefault(m => m.Name == "ResetListContents" && m.IsGenericMethodDefinition);
        Emit("noalloc.resetContents.found", resetContentsOpen != null);
        if (resetContentsOpen != null)
        {
            var del = (ResetListContentsIntDelegate)Delegate.CreateDelegate(
                typeof(ResetListContentsIntDelegate), resetContentsOpen.MakeGenericMethod(typeof(int)));
            var lc = new List<int> { 1, 2, 3, 4 };
            del(lc, new int[] { 7, 8 });
            Emit("noalloc.resetContents.smaller", lc.Count + ":" + string.Join(",", lc) + "|cap=" + lc.Capacity);
            del(lc, new int[] { 7, 8, 9, 10, 11 });
            Emit("noalloc.resetContents.larger", lc.Count + ":" + string.Join(",", lc) + "|cap=" + lc.Capacity);
            var aliasArr = (int[])extractInt.Invoke(null, new object[] { lc });
            del(lc, aliasArr.AsSpan(1, 3));
            Emit("noalloc.resetContents.selfAlias", $"{lc.Count}:{string.Join(",", lc)}|cap={lc.Capacity}|sameArr={ReferenceEquals(aliasArr, extractInt.Invoke(null, new object[] { lc }))}");
            del(lc, ReadOnlySpan<int>.Empty);
            Emit("noalloc.resetContents.empty", lc.Count + "|cap=" + lc.Capacity);
            Emit("noalloc.resetContents.null", TryEval(() => { del(null, new int[] { 1 }); return "ok"; }));
        }
    }

    static void RecordExcludeFromCoverage()
    {
        var attr = typeof(ExcludeFromCoverageAttribute).GetCustomAttribute<AttributeUsageAttribute>();
        Emit("efc.validOn", (int)attr.ValidOn);
        Emit("efc.allowMultiple", attr.AllowMultiple);
        Emit("efc.inherited", attr.Inherited);
        var inst = new ExcludeFromCoverageAttribute();
        Emit("efc.type", inst.GetType().FullName);
    }

    static void RecordDataList()
    {
        var arr = new[]
        {
            new SampleAnalyticDatum { id = 1, label = "a" },
            new SampleAnalyticDatum { id = 2, label = "b" },
        };
        var dl = new IAnalytic.DataList<SampleAnalyticDatum>(arr);
        var items = new List<string>();
        foreach (var o in dl)
        {
            var d = (SampleAnalyticDatum)o;
            items.Add(d.id + ":" + d.label);
        }
        Emit("datalist.items", string.Join(",", items));
        Emit("datalist.isIData", dl is IAnalytic.IData);
        Emit("datalist.json", JsonUtility.ToJson(dl));

        var empty = new IAnalytic.DataList<SampleAnalyticDatum>(Array.Empty<SampleAnalyticDatum>());
        int emptyCount = 0;
        foreach (var _ in empty) emptyCount++;
        Emit("datalist.emptyCount", emptyCount);

        Emit("datalist.nullCtor", TryEval(() =>
        {
            var nl = new IAnalytic.DataList<SampleAnalyticDatum>(null);
            var en = nl.GetEnumerator();
            return en == null ? "enum:null" : ("enum:" + en.MoveNext());
        }));
        Emit("datalist.defaultEnum", TryEval(() =>
        {
            var def = default(IAnalytic.DataList<SampleAnalyticDatum>);
            var en = def.GetEnumerator();
            return en == null ? "enum:null" : ("enum:" + en.MoveNext());
        }));
    }

    static void RecordUnityEventBaseHelpers()
    {
        var recv = new GameObject("Recv").AddComponent<CoreUtilsReceiver>();
        var other = new GameObject("Other").AddComponent<CoreUtilsReceiver>();

        var bf = BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public;
        var addVoid = typeof(UnityEventBase).GetMethod("AddVoidPersistentListener", bf);
        var regVoid = typeof(UnityEventBase).GetMethod("RegisterVoidPersistentListener", bf);
        var regVoidNoVal3 = typeof(UnityEventBase).GetMethod("RegisterVoidPersistentListenerWithoutValidation", bf, null, new[] { typeof(int), typeof(Object), typeof(string) }, null);
        var regVoidNoVal4 = typeof(UnityEventBase).GetMethod("RegisterVoidPersistentListenerWithoutValidation", bf, null, new[] { typeof(int), typeof(Object), typeof(Type), typeof(string) }, null);
        var addInt = typeof(UnityEventBase).GetMethod("AddIntPersistentListener", bf);
        var regInt = typeof(UnityEventBase).GetMethod("RegisterIntPersistentListener", bf);
        var addFloat = typeof(UnityEventBase).GetMethod("AddFloatPersistentListener", bf);
        var regFloat = typeof(UnityEventBase).GetMethod("RegisterFloatPersistentListener", bf);
        var addBool = typeof(UnityEventBase).GetMethod("AddBoolPersistentListener", bf);
        var regBool = typeof(UnityEventBase).GetMethod("RegisterBoolPersistentListener", bf);
        var addStr = typeof(UnityEventBase).GetMethod("AddStringPersistentListener", bf);
        var regStr = typeof(UnityEventBase).GetMethod("RegisterStringPersistentListener", bf);
        var addObj = typeof(UnityEventBase).GetMethod("AddObjectPersistentListener", bf).MakeGenericMethod(typeof(Transform));
        var regObj = typeof(UnityEventBase).GetMethod("RegisterObjectPersistentListener", bf).MakeGenericMethod(typeof(Transform));
        var addEmpty = typeof(UnityEventBase).GetMethod("AddPersistentListener", bf, null, Type.EmptyTypes, null);

        var logs = new List<string>();
        Application.LogCallback onLog = (cond, _, type) => logs.Add(type + ":" + cond);
        Application.logMessageReceived += onLog;
        try
        {
            // 1. RegisterVoidPersistentListenerWithoutValidation (3-arg & 4-arg)
            var ev = new UnityEvent();
            addEmpty.Invoke(ev, null);
            logs.Clear();
            regVoidNoVal3.Invoke(ev, new object[] { 0, recv, "Ping" });
            CoreUtilsReceiver.Calls.Clear();
            ev.Invoke();
            Emit("ue.noval3.valid", $"{ev.GetPersistentTarget(0)?.name}|{ev.GetPersistentMethodName(0)}|calls={string.Join(",", CoreUtilsReceiver.Calls)}|logs={logs.Count}");

            addEmpty.Invoke(ev, null);
            logs.Clear();
            regVoidNoVal3.Invoke(ev, new object[] { 1, recv, "DoesNotExist" });
            Emit("ue.noval3.missingRegLogs", logs.Count);
            Emit("ue.noval3.missingStored", $"{ev.GetPersistentTarget(1)?.name}|{ev.GetPersistentMethodName(1)}");

            addEmpty.Invoke(ev, null);
            logs.Clear();
            Emit("ue.noval3.nullTarget", TryEval(() => { regVoidNoVal3.Invoke(ev, new object[] { 2, null, "StaticPing" }); return (ev.GetPersistentTarget(2)?.name ?? "null") + "|" + ev.GetPersistentMethodName(2); }));

            addEmpty.Invoke(ev, null);
            logs.Clear();
            regVoidNoVal4.Invoke(ev, new object[] { 3, null, typeof(CoreUtilsReceiver), "StaticPing" });
            CoreUtilsReceiver.Calls.Clear();
            var evStatic = new UnityEvent();
            addEmpty.Invoke(evStatic, null);
            regVoidNoVal4.Invoke(evStatic, new object[] { 0, null, typeof(CoreUtilsReceiver), "StaticPing" });
            evStatic.Invoke();
            Emit("ue.noval4.static", $"{evStatic.GetPersistentTarget(0) == null}|{evStatic.GetPersistentMethodName(0)}|calls={string.Join(",", CoreUtilsReceiver.Calls)}|logs={logs.Count}");

            Emit("ue.noval3.oor", TryEval(() => { regVoidNoVal3.Invoke(evStatic, new object[] { 5, recv, "Ping" }); return "ok"; }));

            // 2. Add/Register Void, Int, Float, Bool, String, Object directly on UnityEventBase
            var evAll = new UnityEvent();
            addVoid.Invoke(evAll, new object[] { (UnityAction)recv.Ping });
            addInt.Invoke(evAll, new object[] { (UnityAction<int>)recv.TakeInt, 42 });
            addFloat.Invoke(evAll, new object[] { (UnityAction<float>)recv.TakeFloat, 2.5f });
            addBool.Invoke(evAll, new object[] { (UnityAction<bool>)recv.TakeBool, true });
            addStr.Invoke(evAll, new object[] { (UnityAction<string>)recv.TakeString, "hi" });
            addObj.Invoke(evAll, new object[] { (UnityAction<Transform>)recv.TakeTransform, other.transform });
            CoreUtilsReceiver.Calls.Clear();
            evAll.Invoke();
            Emit("ue.addAll", $"{evAll.GetPersistentEventCount()}|{string.Join(",", CoreUtilsReceiver.Calls)}");

            regVoid.Invoke(evAll, new object[] { 0, (UnityAction)other.Ping });
            regInt.Invoke(evAll, new object[] { 1, (UnityAction<int>)other.TakeInt, 99 });
            regFloat.Invoke(evAll, new object[] { 2, (UnityAction<float>)other.TakeFloat, -1.25f });
            regBool.Invoke(evAll, new object[] { 3, (UnityAction<bool>)other.TakeBool, false });
            regStr.Invoke(evAll, new object[] { 4, (UnityAction<string>)other.TakeString, "bye" });
            regObj.Invoke(evAll, new object[] { 5, (UnityAction<Transform>)other.TakeTransform, recv.transform });
            CoreUtilsReceiver.Calls.Clear();
            evAll.Invoke();
            Emit("ue.regAll", string.Join(",", CoreUtilsReceiver.Calls));

            // 3. Generic UnityEvent<T0..T3>.RegisterPersistentListener
            var e1 = new CoreUtilsEventInt();
            addEmpty.Invoke(e1, null);
            typeof(UnityEvent<int>).GetMethod("RegisterPersistentListener", bf, null, new[] { typeof(int), typeof(UnityAction<int>) }, null)
                .Invoke(e1, new object[] { 0, (UnityAction<int>)recv.TakeInt });
            CoreUtilsReceiver.Calls.Clear();
            e1.Invoke(7);
            Emit("ue.gen1", string.Join(",", CoreUtilsReceiver.Calls));

            var e2 = new CoreUtilsEventPair();
            addEmpty.Invoke(e2, null);
            typeof(UnityEvent<int, string>).GetMethod("RegisterPersistentListener", bf, null, new[] { typeof(int), typeof(UnityAction<int, string>) }, null)
                .Invoke(e2, new object[] { 0, (UnityAction<int, string>)recv.Pair });
            CoreUtilsReceiver.Calls.Clear();
            e2.Invoke(3, "ab");
            Emit("ue.gen2", string.Join(",", CoreUtilsReceiver.Calls));

            var e3 = new CoreUtilsEventTriple();
            addEmpty.Invoke(e3, null);
            typeof(UnityEvent<int, string, bool>).GetMethod("RegisterPersistentListener", bf, null, new[] { typeof(int), typeof(UnityAction<int, string, bool>) }, null)
                .Invoke(e3, new object[] { 0, (UnityAction<int, string, bool>)recv.Triple });
            CoreUtilsReceiver.Calls.Clear();
            e3.Invoke(1, "x", true);
            Emit("ue.gen3", string.Join(",", CoreUtilsReceiver.Calls));

            var e4 = new CoreUtilsEventQuad();
            addEmpty.Invoke(e4, null);
            typeof(UnityEvent<int, string, bool, float>).GetMethod("RegisterPersistentListener", bf, null, new[] { typeof(int), typeof(UnityAction<int, string, bool, float>) }, null)
                .Invoke(e4, new object[] { 0, (UnityAction<int, string, bool, float>)recv.Quad });
            CoreUtilsReceiver.Calls.Clear();
            e4.Invoke(1, "x", false, 3.5f);
            Emit("ue.gen4", string.Join(",", CoreUtilsReceiver.Calls));

            // 4. Protected ValidateRegistration, RegisterPersistentListener, FindMethod_Impl
            var exp = new CoreUtilsExposedEvent();
            var mPing = typeof(CoreUtilsReceiver).GetMethod("Ping");
            var mTakeInt = typeof(CoreUtilsReceiver).GetMethod("TakeInt");
            var mStatic = typeof(CoreUtilsReceiver).GetMethod("StaticPing");
            Emit("ue.findImpl.valid", exp.CallFindMethodImpl("Ping", recv)?.Name ?? "null");
            Emit("ue.findImpl.nullObj", TryEval(() => exp.CallFindMethodImpl("Ping", null)?.Name ?? "null"));
            Emit("ue.val.valid", exp.CallValidate3(mPing, recv, PersistentListenerMode.Void));
            Emit("ue.val.mismatch", exp.CallValidate3(mTakeInt, recv, PersistentListenerMode.Void));
            Emit("ue.val.nullMethod", TryEval(() => exp.CallValidate3(null, recv, PersistentListenerMode.Void)));
            Emit("ue.val.nonObj", TryRun(() => exp.CallValidate3(mPing, new object(), PersistentListenerMode.Void)));
            Emit("ue.val.evDefNonObj", TryRun(() => exp.CallValidate3(mPing, new object(), PersistentListenerMode.EventDefined)));
            Emit("ue.val.wrongDecl", TryRun(() => exp.CallValidate3(typeof(Transform).GetMethod("SetAsFirstSibling"), recv, PersistentListenerMode.Void)));
            Emit("ue.val.static", exp.CallValidate3(mStatic, null, PersistentListenerMode.Void));
            Emit("ue.val4.int", exp.CallValidate4(mTakeInt, recv, PersistentListenerMode.Int, null));

            addEmpty.Invoke(exp, null);
            exp.CallRegister3(0, recv, mPing);
            CoreUtilsReceiver.Calls.Clear();
            exp.Invoke();
            Emit("ue.protReg3", string.Join(",", CoreUtilsReceiver.Calls));
            Emit("ue.protReg3.nullTarget", TryEval(() => { exp.CallRegister3(0, null, mStatic); return "ok"; }));

            addEmpty.Invoke(exp, null);
            exp.CallRegister4(1, null, typeof(CoreUtilsReceiver), mStatic);
            CoreUtilsReceiver.Calls.Clear();
            exp.Invoke();
            Emit("ue.protReg4", string.Join(",", CoreUtilsReceiver.Calls));
            Emit("ue.protReg4.nullType", TryEval(() => { exp.CallRegister4(1, null, null, mStatic); return "ok"; }));

            // 5. FindMethod(string, Type, PersistentListenerMode, Type) & FindMethod(PersistentCall)
            var find4 = typeof(UnityEventBase).GetMethod("FindMethod", bf, null, new[] { typeof(string), typeof(Type), typeof(PersistentListenerMode), typeof(Type) }, null);
            Emit("ue.find4.void", ((MethodInfo)find4.Invoke(exp, new object[] { "Ping", typeof(CoreUtilsReceiver), PersistentListenerMode.Void, null }))?.Name ?? "null");
            Emit("ue.find4.int", ((MethodInfo)find4.Invoke(exp, new object[] { "TakeInt", typeof(CoreUtilsReceiver), PersistentListenerMode.Int, null }))?.Name ?? "null");
            Emit("ue.find4.float", ((MethodInfo)find4.Invoke(exp, new object[] { "TakeFloat", typeof(CoreUtilsReceiver), PersistentListenerMode.Float, null }))?.Name ?? "null");
            Emit("ue.find4.bool", ((MethodInfo)find4.Invoke(exp, new object[] { "TakeBool", typeof(CoreUtilsReceiver), PersistentListenerMode.Bool, null }))?.Name ?? "null");
            Emit("ue.find4.string", ((MethodInfo)find4.Invoke(exp, new object[] { "TakeString", typeof(CoreUtilsReceiver), PersistentListenerMode.String, null }))?.Name ?? "null");
            Emit("ue.find4.obj", ((MethodInfo)find4.Invoke(exp, new object[] { "TakeTransform", typeof(CoreUtilsReceiver), PersistentListenerMode.Object, typeof(Transform) }))?.Name ?? "null");
            Emit("ue.find4.objNull", ((MethodInfo)find4.Invoke(exp, new object[] { "TakeObject", typeof(CoreUtilsReceiver), PersistentListenerMode.Object, null }))?.Name ?? "null");
            Emit("ue.find4.evDef", ((MethodInfo)find4.Invoke(e1, new object[] { "TakeInt", typeof(CoreUtilsReceiver), PersistentListenerMode.EventDefined, null }))?.Name ?? "null");
            Emit("ue.find4.nullType", TryEval(() => ((MethodInfo)find4.Invoke(exp, new object[] { "Ping", null, PersistentListenerMode.Void, null }))?.Name ?? "null"));

            // 6. PersistentCall & PersistentCallGroup direct methods
            var pcType = typeof(UnityEventBase).Assembly.GetType("UnityEngine.Events.PersistentCall");
            var pcgType = typeof(UnityEventBase).Assembly.GetType("UnityEngine.Events.PersistentCallGroup");
            var findPc = typeof(UnityEventBase).GetMethod("FindMethod", bf, null, new[] { pcType }, null);
            var pc = Activator.CreateInstance(pcType);
            pcType.GetMethod("RegisterPersistentListener", bf).Invoke(pc, new object[] { recv, typeof(CoreUtilsReceiver), "Ping" });
            pcType.GetProperty("mode", bf).SetValue(pc, PersistentListenerMode.Void);
            Emit("ue.pc.find", ((MethodInfo)findPc.Invoke(exp, new object[] { pc }))?.Name ?? "null");
            Emit("ue.pc.nullType", TryEval(() => { pcType.GetMethod("RegisterPersistentListener", bf).Invoke(pc, new object[] { recv, null, "Ping" }); return "ok"; }));
            pcType.GetMethod("UnregisterPersistentListener", bf).Invoke(pc, null);
            Emit("ue.pc.unreg", $"{pcType.GetProperty("target", bf).GetValue(pc) == null}|{pcType.GetProperty("methodName", bf).GetValue(pc)}|{pcType.GetProperty("mode", bf).GetValue(pc)}");

            var aliasEv = new CoreUtilsAliasEvent();
            addEmpty.Invoke(aliasEv, null);
            var pcgField = typeof(UnityEventBase).GetField("m_PersistentCalls", bf);
            var aliasGroup = pcgField.GetValue(aliasEv);
            pcgType.GetMethod("RegisterEventPersistentListener", bf).Invoke(aliasGroup, new object[] { 0, recv, typeof(CoreUtilsReceiver), "AliasPing" });
            CoreUtilsReceiver.Calls.Clear();
            aliasEv.Invoke();
            Emit("ue.pc.aliasInvoke", $"{string.Join(",", CoreUtilsReceiver.Calls)}|findCalls={aliasEv.FindCalls}");

            var pcg = Activator.CreateInstance(pcgType);
            pcgType.GetMethod("AddListener", bf, null, Type.EmptyTypes, null).Invoke(pcg, null);
            pcgType.GetMethod("RegisterIntPersistentListener", bf).Invoke(pcg, new object[] { 0, recv, typeof(CoreUtilsReceiver), 77, "TakeInt" });
            pcgType.GetMethod("AddListener", bf, null, Type.EmptyTypes, null).Invoke(pcg, null);
            pcgType.GetMethod("RegisterVoidPersistentListener", bf).Invoke(pcg, new object[] { 1, other, typeof(CoreUtilsReceiver), "Ping" });
            pcgType.GetMethod("RemoveListeners", bf).Invoke(pcg, new object[] { recv, "TakeInt" });
            Emit("ue.pcg.afterRemove", $"{pcgType.GetProperty("Count", bf).GetValue(pcg)}");
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
    }

    static void RecordWebRequestSuppressErrors()
    {
        var prop = typeof(UnityWebRequest).GetProperty("suppressErrorsToConsole", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public);
        Emit("uwr.prop.found", prop != null);
        if (prop == null) return;
        using (var req = UnityWebRequest.Get("http://127.0.0.1:1/test"))
        {
            Emit("uwr.default", (bool)prop.GetValue(req));
            prop.SetValue(req, true);
            Emit("uwr.afterTrue", (bool)prop.GetValue(req));
            prop.SetValue(req, false);
            Emit("uwr.afterFalse", (bool)prop.GetValue(req));
            req.SendWebRequest();
            Emit("uwr.setAfterSend", TryEval(() => { prop.SetValue(req, true); return prop.GetValue(req); }));
        }
        var disposed = UnityWebRequest.Get("http://127.0.0.1:1/test");
        disposed.Dispose();
        Emit("uwr.getAfterDispose", TryEval(() => prop.GetValue(disposed)));
        Emit("uwr.setAfterDispose", TryEval(() => { prop.SetValue(disposed, true); return "ok"; }));
    }
}
