using System;
using System.Collections;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Serialization;
using UnityEditor;
using UnityEngine;
using UnityEngine.Networking;

public class YieldMarshallingProbe : MonoBehaviour
{
    [RuntimeInitializeOnLoadMethod]
    static void Install()
    {
        new GameObject("YieldMarshallingProbe").AddComponent<YieldMarshallingProbe>();
    }

    [Serializable]
    class Row
    {
        public string key;
        public string value;
    }

    public class DerivedAsyncOp : AsyncOperation
    {
        public int tag = 42;
    }

    public class DerivedResourceReq : ResourceRequest
    {
        public int tag = 99;
    }

    class HelperBehaviour : MonoBehaviour { }

    StreamWriter output;
    int c1Count;
    int c2Count;
    int crossCount;
    int gcCount;
    int liveWaitTargetCount;
    int yieldFinishedDelta = -1;
    int yieldStoppedDelta = -1;
    int yieldLiveDelta = -1;
    int yieldBareAsyncDelta = -1;

    void Put(string key, object value) =>
        output.WriteLine(JsonUtility.ToJson(new Row
        {
            key = key,
            value = Convert.ToString(value, CultureInfo.InvariantCulture) ?? "null"
        }));

    void Try(string key, Func<object> value)
    {
        try { Put(key, value()); }
        catch (Exception ex) { Put(key, ex.GetType().FullName); }
    }

    void Start()
    {
        string path = Environment.GetEnvironmentVariable("YIELD_MARSHALLING_OUT");
        if (string.IsNullOrEmpty(path)) return;
        try
        {
            output = new StreamWriter(path);
            StartCoroutine(RunAll());
        }
        catch (Exception ex)
        {
            UnityEngine.Debug.LogException(ex);
            EditorApplication.Exit(1);
        }
    }

    IEnumerator RunAll()
    {
        try
        {
            RecordLayoutsAndFields();
        }
        catch (Exception ex)
        {
            UnityEngine.Debug.LogException(ex);
            EditorApplication.Exit(1);
            yield break;
        }

        yield return StartCoroutine(RecordCoroutineOwnership());
        yield return StartCoroutine(RecordAsyncOperationWrappers());
        yield return StartCoroutine(RecordCustomYieldWrappers());

        try
        {
            Put("complete", 1);
            output.Dispose();
            EditorApplication.Exit(0);
        }
        catch (Exception ex)
        {
            UnityEngine.Debug.LogException(ex);
            EditorApplication.Exit(1);
        }
    }

    static string DescribeFields(Type type)
    {
        var fields = type.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly);
        return string.Join(",", fields.Select(f => f.Name + ":" + f.FieldType.Name));
    }

    void RecordSequentialBlittable(string label, Type type, params string[] offsetFields)
    {
        Put("layout." + label + ".kind", type.StructLayoutAttribute.Value);
        Put("layout." + label + ".pack", type.StructLayoutAttribute.Pack);
        Put("layout." + label + ".declaredSize", type.StructLayoutAttribute.Size);
        Try("layout." + label + ".sizeOf", () => Marshal.SizeOf(type));
        Put("layout." + label + ".fields", DescribeFields(type));
        foreach (var field in offsetFields)
            Try("layout." + label + ".offset." + field, () => Marshal.OffsetOf(type, field).ToInt64());
    }

    void RecordSequentialManaged(string label, Type type)
    {
        Put("layout." + label + ".kind", type.StructLayoutAttribute.Value);
        Put("layout." + label + ".pack", type.StructLayoutAttribute.Pack);
        Put("layout." + label + ".declaredSize", type.StructLayoutAttribute.Size);
        Put("layout." + label + ".fields", DescribeFields(type));
    }

    void RecordAutoLayout(string label, Type type)
    {
        Put("layout." + label + ".kind", type.StructLayoutAttribute.Value);
        Put("layout." + label + ".declaredSize", type.StructLayoutAttribute.Size);
        Try("layout." + label + ".sizeOf", () => Marshal.SizeOf(type));
        Put("layout." + label + ".fields", DescribeFields(type));
    }

    void RecordLayoutsAndFields()
    {
        RecordSequentialBlittable("YieldInstruction", typeof(YieldInstruction));
        RecordSequentialBlittable("WaitForSeconds", typeof(WaitForSeconds), "m_Seconds");
        RecordSequentialBlittable("Coroutine", typeof(Coroutine), "m_Ptr");

        RecordSequentialManaged("AsyncOperation", typeof(AsyncOperation));
        RecordSequentialManaged("ResourceRequest", typeof(ResourceRequest));
        RecordSequentialManaged("AssetBundleCreateRequest", typeof(AssetBundleCreateRequest));
        RecordSequentialManaged("AssetBundleRecompressOperation", typeof(AssetBundleRecompressOperation));
        RecordSequentialManaged("AssetBundleRequest", typeof(AssetBundleRequest));
        RecordSequentialManaged("AssetBundleUnloadOperation", typeof(AssetBundleUnloadOperation));
        RecordSequentialManaged("AsyncInstantiateOperation", typeof(AsyncInstantiateOperation));
        RecordSequentialManaged("UnityWebRequestAsyncOperation", typeof(UnityWebRequestAsyncOperation));

        RecordAutoLayout("WaitForFixedUpdate", typeof(WaitForFixedUpdate));
        RecordAutoLayout("WaitForEndOfFrame", typeof(WaitForEndOfFrame));
        RecordAutoLayout("AsyncInstantiateOperationT", typeof(AsyncInstantiateOperation<GameObject>));
        RecordAutoLayout("CustomYieldInstruction", typeof(CustomYieldInstruction));
        RecordAutoLayout("WaitForSecondsRealtime", typeof(WaitForSecondsRealtime));
        RecordAutoLayout("WaitUntil", typeof(WaitUntil));
        RecordAutoLayout("WaitWhile", typeof(WaitWhile));
        RecordAutoLayout("DerivedAsyncOp", typeof(DerivedAsyncOp));
        RecordAutoLayout("DerivedResourceReq", typeof(DerivedResourceReq));

        var derivedAsync = new DerivedAsyncOp();
        Put("derived.asyncOp.tag", derivedAsync.tag);
        Put("derived.asyncOp.isYield", derivedAsync is YieldInstruction);
        var derivedRes = new DerivedResourceReq();
        Put("derived.resourceReq.tag", derivedRes.tag);
        Put("derived.resourceReq.isAsync", derivedRes is AsyncOperation);
    }

    IEnumerator InstantRoutine() { yield break; }

    IEnumerator TickTwoFrames(Action onStep)
    {
        onStep();
        yield return null;
        onStep();
        yield return null;
        onStep();
    }

    IEnumerator YieldCoroutineControl(Coroutine target, Action<int> recordDelta)
    {
        int startFrame = Time.frameCount;
        yield return target;
        recordDelta(Time.frameCount - startFrame);
    }

    IEnumerator YieldBareAsyncControl(AsyncOperation op)
    {
        int startFrame = Time.frameCount;
        yield return op;
        yieldBareAsyncDelta = Time.frameCount - startFrame;
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    void StartAndDropCoroutine()
    {
        StartCoroutine(TickTwoFrames(() => gcCount++));
    }

    IEnumerator RecordCoroutineOwnership()
    {
        var ptrField = typeof(Coroutine).GetField("m_Ptr", BindingFlags.Instance | BindingFlags.NonPublic);
        Put("coroutine.hasPtrField", ptrField != null && ptrField.FieldType == typeof(IntPtr));
        Put("coroutine.publicCtorCount", typeof(Coroutine).GetConstructors(BindingFlags.Instance | BindingFlags.Public).Length);
        var nonPublicCtors = typeof(Coroutine).GetConstructors(BindingFlags.Instance | BindingFlags.NonPublic);
        Put("coroutine.nonPublicCtorCount", nonPublicCtors.Length);
        Put("coroutine.ctorIsPrivate", nonPublicCtors.Length == 1 && nonPublicCtors[0].IsPrivate);

        var instant = StartCoroutine(InstantRoutine());
        Put("coroutine.instantIsNull", instant == null);

        var c1 = StartCoroutine(TickTwoFrames(() => c1Count++));
        var c2 = StartCoroutine(TickTwoFrames(() => c2Count++));
        IntPtr ptr1 = (IntPtr)ptrField.GetValue(c1);
        IntPtr ptr2 = (IntPtr)ptrField.GetValue(c2);
        Put("coroutine.c1.ptrNonZero", ptr1 != IntPtr.Zero);
        Put("coroutine.c2.ptrNonZero", ptr2 != IntPtr.Zero);
        Put("coroutine.distinctPtrs", ptr1 != ptr2);

        // BindingsMarshaller.ConvertToNative via reflection
        var marshaller = typeof(Coroutine).GetNestedType("BindingsMarshaller", BindingFlags.NonPublic);
        var convertToNative = marshaller?.GetMethod("ConvertToNative", BindingFlags.Public | BindingFlags.Static);
        Put("coroutine.marshaller.exists", convertToNative != null);
        if (convertToNative != null)
        {
            IntPtr converted = (IntPtr)convertToNative.Invoke(null, new object[] { c1 });
            Put("coroutine.marshaller.matchesPtr", converted == ptr1);
        }

        // Unmanaged StructureToPtr + PtrToStructure round-trip, stop via cloned wrapper, and zero overwrite
        IntPtr buf = Marshal.AllocHGlobal(32);
        var clone = (Coroutine)FormatterServices.GetUninitializedObject(typeof(Coroutine));
        GC.SuppressFinalize(clone);
        try
        {
            for (int b = 0; b < 32; b++) Marshal.WriteByte(buf, b, 0xaa);
            Marshal.StructureToPtr(c1, buf, false);
            IntPtr rawPtr = Marshal.ReadIntPtr(buf);
            Put("coroutine.marshal.matchesPtr", rawPtr == ptr1);
            Marshal.PtrToStructure(buf, clone);
            IntPtr clonePtr = (IntPtr)ptrField.GetValue(clone);
            Put("coroutine.restore.matchesPtr", clonePtr == ptr1);
            StopCoroutine(clone);

            // Overwrite clone.m_Ptr back to IntPtr.Zero via unmanaged PtrToStructure
            Marshal.WriteIntPtr(buf, IntPtr.Zero);
            Marshal.PtrToStructure(buf, clone);
            Put("coroutine.overwriteZero.isZero", (IntPtr)ptrField.GetValue(clone) == IntPtr.Zero);
        }
        finally
        {
            ptrField.SetValue(clone, IntPtr.Zero);
            Marshal.FreeHGlobal(buf);
        }

        // Zero-constructed Coroutine (m_Ptr == IntPtr.Zero)
        var zeroCoroutine = (Coroutine)FormatterServices.GetUninitializedObject(typeof(Coroutine));
        GC.SuppressFinalize(zeroCoroutine);
        Put("coroutine.zero.ptrIsZero", (IntPtr)ptrField.GetValue(zeroCoroutine) == IntPtr.Zero);
        Try("coroutine.zero.stop", () => { StopCoroutine(zeroCoroutine); return "ok"; });
        Try("coroutine.null.stop", () => { StopCoroutine((Coroutine)null); return "ok"; });

        // Cross-MonoBehaviour StopCoroutine control
        var otherGo = new GameObject("OtherHolder");
        var otherMb = otherGo.AddComponent<HelperBehaviour>();
        var cCross = StartCoroutine(TickTwoFrames(() => crossCount++));
        otherMb.StopCoroutine(cCross);

        // GC-finalized live Coroutine control
        StartAndDropCoroutine();
        GC.Collect();
        GC.WaitForPendingFinalizers();
        GC.Collect();

        // Advance 3 frames so c2 and gcCount finish and c1/cCross prove stopped
        yield return null;
        yield return null;
        yield return null;

        Put("coroutine.c1.countAfterStop", c1Count);
        Put("coroutine.c2.countAfterFinish", c2Count);
        Put("coroutine.cross.countAfterStop", crossCount);
        Put("coroutine.gc.countAfterCollect", gcCount);

        // m_Ptr stability after stop and natural finish
        Put("coroutine.c1.ptrUnchangedAfterStop", (IntPtr)ptrField.GetValue(c1) == ptr1);
        Put("coroutine.c2.ptrUnchangedAfterFinish", (IntPtr)ptrField.GetValue(c2) == ptr2);
        Try("coroutine.c1.secondStop", () => { StopCoroutine(c1); return "ok"; });
        Try("coroutine.c2.stopAfterFinish", () => { StopCoroutine(c2); return "ok"; });

        // Yielding finished, stopped, and live Coroutines
        var liveTarget = StartCoroutine(TickTwoFrames(() => liveWaitTargetCount++));
        StartCoroutine(YieldCoroutineControl(c2, d => yieldFinishedDelta = d));
        StartCoroutine(YieldCoroutineControl(c1, d => yieldStoppedDelta = d));
        StartCoroutine(YieldCoroutineControl(liveTarget, d => yieldLiveDelta = d));

        yield return null;
        yield return null;
        yield return null;

        Put("coroutine.yieldFinished.delta", yieldFinishedDelta);
        Put("coroutine.yieldStopped.delta", yieldStoppedDelta);
        Put("coroutine.yieldLive.delta", yieldLiveDelta);
        Put("coroutine.yieldLive.targetCount", liveWaitTargetCount);

        Destroy(otherGo);
    }

    void RecordBindingsMarshallerZero(string label, Type type, FieldInfo ptrField, bool hasConvertToNative)
    {
        var m = type.GetNestedType("BindingsMarshaller", BindingFlags.NonPublic);
        var toManaged = m?.GetMethod("ConvertToManaged", BindingFlags.Public | BindingFlags.Static);
        var toNative = m?.GetMethod("ConvertToNative", BindingFlags.Public | BindingFlags.Static);
        Put("async.marshaller." + label + ".toManaged", toManaged != null);
        Put("async.marshaller." + label + ".toNative", toNative != null);
        if (toManaged != null)
        {
            var inst = toManaged.Invoke(null, new object[] { IntPtr.Zero });
            Put("async.marshaller." + label + ".zeroType", inst?.GetType().Name ?? "null");
            Put("async.marshaller." + label + ".zeroPtr", inst != null && (IntPtr)ptrField.GetValue(inst) == IntPtr.Zero);
            if (hasConvertToNative && toNative != null)
                Put("async.marshaller." + label + ".roundTripZero", (IntPtr)toNative.Invoke(null, new object[] { inst }) == IntPtr.Zero);
        }
    }

    IEnumerator RecordAsyncOperationWrappers()
    {
        var ptrField = typeof(AsyncOperation).GetField("m_Ptr", BindingFlags.Instance | BindingFlags.NonPublic);
        var cbField = typeof(AsyncOperation).GetField("m_completeCallback", BindingFlags.Instance | BindingFlags.NonPublic);
        Put("async.hasPtrField", ptrField != null && ptrField.FieldType == typeof(IntPtr));
        Put("async.hasCallbackField", cbField != null && cbField.FieldType == typeof(Action<AsyncOperation>));

        // BindingsMarshaller zero-pointer controls across AsyncOperation hierarchy
        RecordBindingsMarshallerZero("AsyncOperation", typeof(AsyncOperation), ptrField, true);
        RecordBindingsMarshallerZero("ResourceRequest", typeof(ResourceRequest), ptrField, false);
        RecordBindingsMarshallerZero("AssetBundleCreateRequest", typeof(AssetBundleCreateRequest), ptrField, true);
        RecordBindingsMarshallerZero("AssetBundleRecompressOperation", typeof(AssetBundleRecompressOperation), ptrField, true);
        RecordBindingsMarshallerZero("AssetBundleRequest", typeof(AssetBundleRequest), ptrField, true);
        RecordBindingsMarshallerZero("AssetBundleUnloadOperation", typeof(AssetBundleUnloadOperation), ptrField, true);
        RecordBindingsMarshallerZero("AsyncInstantiateOperation", typeof(AsyncInstantiateOperation), ptrField, true);
        RecordBindingsMarshallerZero("UnityWebRequestAsyncOperation", typeof(UnityWebRequestAsyncOperation), ptrField, false);

        // Bare constructors have IntPtr.Zero and throw NullReferenceException on native-backed properties
        var bareTypes = new (string name, AsyncOperation op)[]
        {
            ("AsyncOperation", new AsyncOperation()),
            ("ResourceRequest", new ResourceRequest()),
            ("AssetBundleCreateRequest", new AssetBundleCreateRequest()),
            ("AssetBundleRecompressOperation", new AssetBundleRecompressOperation()),
            ("AssetBundleRequest", new AssetBundleRequest()),
            ("AssetBundleUnloadOperation", new AssetBundleUnloadOperation()),
            ("AsyncInstantiateOperation", new AsyncInstantiateOperation()),
            ("UnityWebRequestAsyncOperation", new UnityWebRequestAsyncOperation()),
        };

        foreach (var (name, op) in bareTypes)
        {
            Put("async.bare." + name + ".ptrIsZero", (IntPtr)ptrField.GetValue(op) == IntPtr.Zero);
            Try("async.bare." + name + ".isDone", () => op.isDone);
            Try("async.bare." + name + ".progress", () => op.progress);
            Try("async.bare." + name + ".priority", () => op.priority);
            Try("async.bare." + name + ".allowSceneActivation", () => op.allowSceneActivation);
        }

        // Subclass-specific bare controls
        Try("async.bare.ResourceRequest.asset", () => ((ResourceRequest)bareTypes[1].op).asset);
        Try("async.bare.AssetBundleCreateRequest.assetBundle", () => ((AssetBundleCreateRequest)bareTypes[2].op).assetBundle);
        Try("async.bare.AssetBundleRequest.asset", () => ((AssetBundleRequest)bareTypes[4].op).asset);
        Try("async.bare.AssetBundleRequest.allAssets", () => ((AssetBundleRequest)bareTypes[4].op).allAssets);
        Try("async.bare.AssetBundleUnloadOperation.wait", () => { ((AssetBundleUnloadOperation)bareTypes[5].op).WaitForCompletion(); return "ok"; });
        Put("async.bare.AsyncInstantiateOperation.resultIsNull", ((AsyncInstantiateOperation)bareTypes[6].op).Result == null);
        Try("async.bare.AsyncInstantiateOperation.cancel", () => { ((AsyncInstantiateOperation)bareTypes[6].op).Cancel(); return "ok"; });
        Try("async.bare.AsyncInstantiateOperation.wait", () => { ((AsyncInstantiateOperation)bareTypes[6].op).WaitForCompletion(); return "ok"; });
        Try("async.bare.AsyncInstantiateOperation.isWaiting", () => ((AsyncInstantiateOperation)bareTypes[6].op).IsWaitingForSceneActivation());
        Put("async.bare.UnityWebRequestAsyncOperation.webRequestIsNull", ((UnityWebRequestAsyncOperation)bareTypes[7].op).webRequest == null);

        // InvokeCompletionEvent invokes and clears m_completeCallback
        var invokeMethod = typeof(AsyncOperation).GetMethod("InvokeCompletionEvent", BindingFlags.Instance | BindingFlags.NonPublic);
        Put("async.invokeCompletionEvent.exists", invokeMethod != null);
        if (invokeMethod != null && cbField != null)
        {
            var bareForEvent = new AsyncOperation();
            int invoked = 0;
            AsyncOperation invokedArg = null;
            cbField.SetValue(bareForEvent, (Action<AsyncOperation>)(o => { invoked++; invokedArg = o; }));
            invokeMethod.Invoke(bareForEvent, null);
            Put("async.invokeCompletionEvent.count", invoked);
            Put("async.invokeCompletionEvent.sameArg", ReferenceEquals(invokedArg, bareForEvent));
            Put("async.invokeCompletionEvent.cleared", cbField.GetValue(bareForEvent) == null);
        }

        // Yielding bare new AsyncOperation()
        var bareYieldOp = new AsyncOperation();
        yield return StartCoroutine(YieldBareAsyncControl(bareYieldOp));
        Put("async.bare.yieldDelta", yieldBareAsyncDelta);

        // Finalizing bare AsyncOperation does not crash
        CreateAndDropBareAsyncOp();
        GC.Collect();
        GC.WaitForPendingFinalizers();
        GC.Collect();
        Put("async.bare.gcClean", true);

        var asyncMarshaller = typeof(AsyncOperation).GetNestedType("BindingsMarshaller", BindingFlags.NonPublic);
        var asyncToNative = asyncMarshaller?.GetMethod("ConvertToNative", BindingFlags.Public | BindingFlags.Static);

        // Live ResourceRequest
        var resReq = Resources.LoadAsync<TextAsset>("nonexistent_yield_marshalling_probe");
        IntPtr resPtr = (IntPtr)ptrField.GetValue(resReq);
        Put("async.resource.ptrNonZero", resPtr != IntPtr.Zero);
        if (asyncToNative != null)
            Put("async.resource.marshallerMatches", (IntPtr)asyncToNative.Invoke(null, new object[] { resReq }) == resPtr);
        var pathField = typeof(ResourceRequest).GetField("m_Path", BindingFlags.Instance | BindingFlags.NonPublic);
        var typeField = typeof(ResourceRequest).GetField("m_Type", BindingFlags.Instance | BindingFlags.NonPublic);
        Put("async.resource.path", pathField?.GetValue(resReq));
        Put("async.resource.type", ((Type)typeField?.GetValue(resReq))?.Name);
        int resCompletedCount = 0;
        resReq.completed += _ => resCompletedCount++;
        yield return resReq;
        Put("async.resource.isDone", resReq.isDone);
        Put("async.resource.assetIsNull", resReq.asset == null);
        Put("async.resource.completedCountImmediate", resCompletedCount);
        yield return null;
        Put("async.resource.completedCountAfterFrame", resCompletedCount);
        Put("async.resource.ptrUnchanged", (IntPtr)ptrField.GetValue(resReq) == resPtr);

        // Live AsyncInstantiateOperation<GameObject>
        var template = new GameObject("TemplateForAsync");
        var instOp = InstantiateAsync(template);
        IntPtr instPtr = (IntPtr)ptrField.GetValue(instOp);
        Put("async.instantiate.ptrNonZero", instPtr != IntPtr.Zero);
        int instCompletedCount = 0;
        instOp.completed += _ => instCompletedCount++;
        yield return instOp;
        Put("async.instantiate.isDone", instOp.isDone);
        Put("async.instantiate.resultLen", instOp.Result != null ? instOp.Result.Length : -1);
        Put("async.instantiate.completedCountImmediate", instCompletedCount);
        yield return null;
        Put("async.instantiate.completedCountAfterFrame", instCompletedCount);
        Put("async.instantiate.ptrUnchanged", (IntPtr)ptrField.GetValue(instOp) == instPtr);
        if (instOp.Result != null)
            foreach (var obj in instOp.Result)
                if (obj != null) Destroy(obj);
        Destroy(template);

        // Live UnityWebRequestAsyncOperation
        var uwr = UnityWebRequest.Get("http://127.0.0.1:1/yieldmarshalling");
        var webOp = uwr.SendWebRequest();
        IntPtr webPtr = (IntPtr)ptrField.GetValue(webOp);
        Put("async.webRequest.ptrNonZero", webPtr != IntPtr.Zero);
        Put("async.webRequest.sameRequest", ReferenceEquals(webOp.webRequest, uwr));
        Put("async.webRequest.priorityZero", webOp.priority == 0);
        Put("async.webRequest.allowSceneActivation", webOp.allowSceneActivation);
        uwr.Abort();
        uwr.Dispose();
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    static void CreateAndDropBareAsyncOp()
    {
        var _ = new AsyncOperation();
    }

    IEnumerator RecordCustomYieldWrappers()
    {
        // WaitForSecondsRealtime
        var wfsr = new WaitForSecondsRealtime(0.25f);
        Put("custom.wfsr.waitTime", wfsr.waitTime);
        Put("custom.wfsr.currentIsNull", wfsr.Current == null);
        var untilField = typeof(WaitForSecondsRealtime).GetField("m_WaitUntilTime", BindingFlags.Instance | BindingFlags.NonPublic);
        Put("custom.wfsr.initialUntil", untilField != null ? (float)untilField.GetValue(wfsr) : -999f);
        bool firstKeep = wfsr.keepWaiting;
        Put("custom.wfsr.firstKeepWaiting", firstKeep);
        Put("custom.wfsr.untilSetPositive", untilField != null && (float)untilField.GetValue(wfsr) >= 0f);
        wfsr.Reset();
        Put("custom.wfsr.afterResetUntil", untilField != null ? (float)untilField.GetValue(wfsr) : -999f);

        // WaitUntil basic & validation
        bool flag = false;
        var wu = new WaitUntil(() => flag);
        Put("custom.waitUntil.currentIsNull", wu.Current == null);
        Put("custom.waitUntil.before", wu.keepWaiting);
        flag = true;
        Put("custom.waitUntil.after", wu.keepWaiting);

        Try("custom.waitUntil.zeroTimeout", () => new WaitUntil(() => false, TimeSpan.Zero, () => { }));
        Try("custom.waitUntil.negTimeout", () => new WaitUntil(() => false, TimeSpan.FromSeconds(-1), () => { }));
        Try("custom.waitUntil.nullCallback", () => new WaitUntil(() => false, TimeSpan.FromSeconds(1), null));
        try { new WaitUntil(() => false, TimeSpan.Zero, () => { }); }
        catch (ArgumentException ex) { Put("custom.waitUntil.zeroTimeout.param", ex.ParamName); }
        try { new WaitUntil(() => false, TimeSpan.FromSeconds(1), null); }
        catch (ArgumentNullException ex) { Put("custom.waitUntil.nullCallback.param", ex.ParamName); }

        // WaitWhile basic & validation
        bool wflag = true;
        var ww = new WaitWhile(() => wflag);
        Put("custom.waitWhile.currentIsNull", ww.Current == null);
        Put("custom.waitWhile.before", ww.keepWaiting);
        wflag = false;
        Put("custom.waitWhile.after", ww.keepWaiting);

        Try("custom.waitWhile.zeroTimeout", () => new WaitWhile(() => true, TimeSpan.Zero, () => { }));
        Try("custom.waitWhile.negTimeout", () => new WaitWhile(() => true, TimeSpan.FromSeconds(-1), () => { }));
        Try("custom.waitWhile.nullCallback", () => new WaitWhile(() => true, TimeSpan.FromSeconds(1), null));
        try { new WaitWhile(() => true, TimeSpan.Zero, () => { }); }
        catch (ArgumentException ex) { Put("custom.waitWhile.zeroTimeout.param", ex.ParamName); }
        try { new WaitWhile(() => true, TimeSpan.FromSeconds(1), null); }
        catch (ArgumentNullException ex) { Put("custom.waitWhile.nullCallback.param", ex.ParamName); }

        // Timeout expiry controls (InGameTime & Realtime)
        int wuTimeoutFired = 0, wuPredCallsAfterExpiry = 0;
        bool wuExpiredCheck = false;
        var wuTimeout = new WaitUntil(() => { if (wuExpiredCheck) wuPredCallsAfterExpiry++; return false; },
            TimeSpan.FromMilliseconds(1), () => wuTimeoutFired++, WaitTimeoutMode.InGameTime);

        int wwTimeoutFired = 0, wwPredCallsAfterExpiry = 0;
        bool wwExpiredCheck = false;
        var wwTimeout = new WaitWhile(() => { if (wwExpiredCheck) wwPredCallsAfterExpiry++; return true; },
            TimeSpan.FromMilliseconds(1), () => wwTimeoutFired++, WaitTimeoutMode.InGameTime);

        int wuRtFired = 0, wwRtFired = 0;
        var wuRt = new WaitUntil(() => false, TimeSpan.FromMilliseconds(2), () => wuRtFired++, WaitTimeoutMode.Realtime);
        var wwRt = new WaitWhile(() => true, TimeSpan.FromMilliseconds(2), () => wwRtFired++, WaitTimeoutMode.Realtime);

        int wuNotExpiredTimeout = 0;
        var wuDoneBeforeTimeout = new WaitUntil(() => true, TimeSpan.FromSeconds(60), () => wuNotExpiredTimeout++, WaitTimeoutMode.InGameTime);
        Put("custom.waitUntil.doneBeforeTimeout.keep", wuDoneBeforeTimeout.keepWaiting);
        Put("custom.waitUntil.doneBeforeTimeout.fired", wuNotExpiredTimeout);

        int wwNotExpiredTimeout = 0;
        var wwDoneBeforeTimeout = new WaitWhile(() => false, TimeSpan.FromSeconds(60), () => wwNotExpiredTimeout++, WaitTimeoutMode.InGameTime);
        Put("custom.waitWhile.doneBeforeTimeout.keep", wwDoneBeforeTimeout.keepWaiting);
        Put("custom.waitWhile.doneBeforeTimeout.fired", wwNotExpiredTimeout);

        // Wait 3 frames and >= 5ms wall time so both InGameTime and Realtime exceed their deadlines
        var sw = Stopwatch.StartNew();
        yield return null;
        yield return null;
        yield return null;
        while (sw.ElapsedMilliseconds < 6) { }

        wuExpiredCheck = true;
        wwExpiredCheck = true;
        Put("custom.waitUntil.timeout.keep", wuTimeout.keepWaiting);
        Put("custom.waitUntil.timeout.fired", wuTimeoutFired);
        Put("custom.waitUntil.timeout.predSkipped", wuPredCallsAfterExpiry == 0);
        Put("custom.waitWhile.timeout.keep", wwTimeout.keepWaiting);
        Put("custom.waitWhile.timeout.fired", wwTimeoutFired);
        Put("custom.waitWhile.timeout.predSkipped", wwPredCallsAfterExpiry == 0);
        Put("custom.waitUntil.rtTimeout.keep", wuRt.keepWaiting);
        Put("custom.waitUntil.rtTimeout.fired", wuRtFired);
        Put("custom.waitWhile.rtTimeout.keep", wwRt.keepWaiting);
        Put("custom.waitWhile.rtTimeout.fired", wwRtFired);
    }
}
