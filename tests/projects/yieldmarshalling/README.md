# Yield wrapper marshalling

Unity 6000.0.71f1, recorded twice with the NVIDIA GPU. Both canonical captures are byte-identical. The gate runs only the engine and compares every missing, extra, or unequal value exactly.

Companion to `tests/projects/yieldlayouts` (whose 37-row reference stays unchanged). Covers:

- **Layout and declared instance fields**: `YieldInstruction`, `WaitForSeconds`, `Coroutine`, `AsyncOperation`, `ResourceRequest`, `AssetBundleCreateRequest`, `AssetBundleRecompressOperation`, `AssetBundleRequest`, `AssetBundleUnloadOperation`, `AsyncInstantiateOperation`, `AsyncInstantiateOperation<T>`, `UnityWebRequestAsyncOperation`, `WaitForFixedUpdate`, `WaitForEndOfFrame`, `CustomYieldInstruction`, `WaitForSecondsRealtime`, `WaitUntil`, `WaitWhile`, plus derived `AsyncOperation` and `ResourceRequest` subclasses.
- **`Coroutine` pointer ownership and marshalling**: private parameterless constructor, `m_Ptr` offset zero and `Marshal.SizeOf == 8`, distinct non-zero `m_Ptr` values for live coroutines, `BindingsMarshaller.ConvertToNative`, unmanaged `Marshal.StructureToPtr` / `Marshal.PtrToStructure` round-trip and stopping via a marshalled copy, overwriting `m_Ptr` to zero, zero-constructed `Coroutine` stop no-op, null `StopCoroutine` `NullReferenceException`, cross-`MonoBehaviour` `StopCoroutine(Coroutine)`, GC finalization of a dropped handle without stopping the running coroutine, `m_Ptr` stability after stop and natural finish, and frame deltas when yielding finished, stopped, and live coroutines.
- **`AsyncOperation` hierarchy pointer ownership**: `m_Ptr` and `m_completeCallback` fields, `BindingsMarshaller.ConvertToManaged(IntPtr.Zero)` / `ConvertToNative`, bare constructor `IntPtr.Zero` and `NullReferenceException` guards on native-backed properties/methods, `InvokeCompletionEvent` invocation and clearing, yielding a bare `new AsyncOperation()` (one-frame wait without throwing), finalization of a bare `AsyncOperation`, and live `Resources.LoadAsync`, `Object.InstantiateAsync`, and `UnityWebRequest.SendWebRequest` handles (non-zero `m_Ptr`, unchanged after completion, coroutine resume before `completed` callbacks).
- **`CustomYieldInstruction` wrappers**: `WaitForSecondsRealtime` (`waitTime`, `m_WaitUntilTime`, `Reset`), `WaitUntil`, and `WaitWhile` (predicate evaluation, timeout constructor validation, and `InGameTime` / `Realtime` timeout expiry skipping the predicate). Edit-mode `WaitTimeoutMode.InGameTime` rejection is covered in `managed/UnityEngine.Tests/YieldMarshallingTests.cs` rather than this Play-mode probe.

## Unity contracts and runtime limits

- Documented Unity 6000.0 contracts: [Coroutine](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/Coroutine.html), [AsyncOperation](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/AsyncOperation.html), [MonoBehaviour.StartCoroutine](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/MonoBehaviour.StartCoroutine.html), [MonoBehaviour.StopCoroutine](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/MonoBehaviour.StopCoroutine.html), [WaitUntil](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/WaitUntil.html), [WaitWhile](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/WaitWhile.html), [WaitForSecondsRealtime](https://docs.unity3d.com/6000.0/Documentation/ScriptReference/WaitForSecondsRealtime.html).
- Default packing discrepancy: as recorded in `tests/projects/yieldlayouts/README.md`, Unity 6000.0.71f1 encodes default packing as 0 in metadata while exposing runtime packing 8; CoreCLR exposes 0 unless `Pack = 8` is explicit. All eleven sequential yield wrappers use explicit `Pack = 8` (retaining their exact metadata entries in `ApiCheckAllowList.json`), while `Auto`-layout types omit `Pack` checks because CoreCLR exposes 0 on `Auto` classes where Mono exposes 8.
- Non-blittable `Marshal.SizeOf` / `Marshal.OffsetOf` on `AsyncOperation` and its subclasses: `AsyncOperation` contains `Action<AsyncOperation> m_completeCallback`. CoreCLR rejects `Marshal.SizeOf` / `Marshal.OffsetOf` with `ArgumentException` on sequential classes containing generic delegate fields, whereas Mono computes sizes (16 for `AsyncOperation`, 32 for `ResourceRequest`/`AssetBundleRequest`, 728 for `AsyncInstantiateOperation`, 224 for `UnityWebRequestAsyncOperation`). Only blittable sequential wrappers (`YieldInstruction`, `WaitForSeconds`, `Coroutine`) are tested with `Marshal.SizeOf` / `Marshal.OffsetOf`.

```sh
export UNBOUND_PROBE_UNITY_VERSION=6000.0.71f1
python3 tests/projects/yieldmarshalling/run.py native --label reference-a
python3 tests/projects/yieldmarshalling/run.py native --label reference-b
python3 tests/projects/yieldmarshalling/run.py publish reference-a reference-b
python3 tests/projects/yieldmarshalling/run.py check
```

Captures, raw comparisons, and engine outputs stay in the run cache.
