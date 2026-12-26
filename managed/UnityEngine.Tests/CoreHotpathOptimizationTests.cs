using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine.Events;
using Xunit;
using Xunit.Abstractions;
using static UnityEngine.Tests.AllocationMeasurement;
using Object = UnityEngine.Object;
using Tools = UnityEditor.Events.UnityEventTools;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Permanent zero-allocation, throughput, memory-bound, and Unity 6000.0 semantic regression
    /// suite for core per-frame and spawn/despawn hot paths:
    /// UnityEvent.Invoke, GetComponent/TryGetComponent/GetComponents*, GameObject.SetActive,
    /// Transform pose/hierarchy/Find, Object.Instantiate + Destroy, and ObjectRegistry.
    /// </summary>
    [Collection("Frames")]
    public sealed class CoreHotpathOptimizationTests : IDisposable
    {
        readonly ITestOutputHelper m_Output;
        readonly string m_PrevRelease = ProjectInfo.UnityVersion;

        public CoreHotpathOptimizationTests(ITestOutputHelper output)
        {
            m_Output = output;
            ProjectInfo.UnityVersion = "6000.0.71f1";
        }

        public void Dispose()
        {
            ProjectInfo.UnityVersion = m_PrevRelease;
        }

        interface ICoreMarker
        {
            int MarkerId { get; }
        }

        class BaseWorker : MonoBehaviour
        {
            public int baseValue;
        }

        sealed class PooledWorker : BaseWorker, ICoreMarker
        {
            public int id;
            public string label = "worker";
            public Vector3 offset;
            public Transform linkedPeer;
            public PooledWorker peerWorker;
            public UnityEvent onTriggered = new UnityEvent();

            internal int awakeCount;
            internal int enableCount;
            internal int disableCount;
            internal int destroyCount;
            internal int eventHits;
            internal int lastInt;
            internal float lastFloat;
            internal bool lastBool;

            public int MarkerId => id;

            void Awake() => awakeCount++;
            void OnEnable() => enableCount++;
            void OnDisable() => disableCount++;
            void OnDestroy() => destroyCount++;

            public void OnPing() => eventHits++;
            public void OnPingInt(int v) { eventHits++; lastInt = v; }
            public void OnPingFloat(float v) { eventHits++; lastFloat = v; }
            public void OnPingBool(bool v) { eventHits++; lastBool = v; }
            public void OnPingIntFloat(int a, float b) { eventHits++; lastInt = a; lastFloat = b; }
        }

        sealed class ReentrantSpawner : MonoBehaviour
        {
            public GameObject childPrefab;
            public int depthRemaining;
            internal GameObject spawnedChild;
            internal static readonly List<string> Trace = new List<string>();

            void Awake()
            {
                Trace.Add($"Awake:{name}:{depthRemaining}");
                if (depthRemaining > 0 && childPrefab != null)
                {
                    spawnedChild = Object.Instantiate(childPrefab);
                    var sub = spawnedChild.GetComponent<ReentrantSpawner>();
                    if (sub != null) sub.depthRemaining = 0;
                }
            }

            void OnEnable() => Trace.Add($"OnEnable:{name}:{depthRemaining}");
            void OnDisable() => Trace.Add($"OnDisable:{name}:{depthRemaining}");
        }

        static long MeasureAlloc(Action action, int warmup, int iterations, out double elapsedMs)
        {
            for (int i = 0; i < warmup; i++) action();
            EmptyAllocationContext();
            var sw = Stopwatch.StartNew();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < iterations; i++) action();
            long after = GC.GetAllocatedBytesForCurrentThread();
            sw.Stop();
            elapsedMs = sw.Elapsed.TotalMilliseconds;
            return after - before;
        }

        [Fact]
        public void UnityEventInvoke_ZeroAlloc_And_ReentrantSemantics()
        {
            var go = new GameObject("EventHost");
            var worker = go.AddComponent<PooledWorker>();
            bool prevPlaying = EditorSession.IsPlaying;
            EditorSession.IsPlaying = true;
            try
            {
                // 1. Parameterless UnityEvent with both persistent (void + fixed int) and runtime listeners.
                var ev0 = new UnityEvent();
                Tools.AddVoidPersistentListener(ev0, worker.OnPing);
                Tools.AddIntPersistentListener(ev0, worker.OnPingInt, 42);
                ev0.AddListener(worker.OnPing);

                const int iters = 20_000;
                long alloc0 = MeasureAlloc(() => ev0.Invoke(), 64, iters, out double ms0);
                m_Output.WriteLine($"UnityEvent.Invoke (2 persistent + 1 runtime): {alloc0 / (double)iters:F2} B/call, {iters / (ms0 / 1000.0):N0} ops/s ({ms0:F2} ms)");
                Assert.Equal(0, alloc0);
                Assert.Equal(42, worker.lastInt);

                // 2. UnityEvent<float> with runtime listener + mismatched persistent int & bool listeners (no arg boxing!).
                var ev1 = new UnityEvent<float>();
                Tools.AddPersistentListener(ev1, worker.OnPingFloat);
                Tools.AddIntPersistentListener(ev1, worker.OnPingInt, 7);
                Tools.AddBoolPersistentListener(ev1, worker.OnPingBool, true);
                ev1.AddListener(worker.OnPingFloat);

                long alloc1 = MeasureAlloc(() => ev1.Invoke(3.5f), 64, iters, out double ms1);
                m_Output.WriteLine($"UnityEvent<float>.Invoke (dynamic + fixed int/bool + runtime): {alloc1 / (double)iters:F2} B/call, {iters / (ms1 / 1000.0):N0} ops/s ({ms1:F2} ms)");
                Assert.Equal(0, alloc1);
                Assert.Equal(7, worker.lastInt);
                Assert.Equal(3.5f, worker.lastFloat);
                Assert.True(worker.lastBool);

                // 3. UnityEvent<int, float> with runtime + persistent dynamic + persistent fixed bool listener.
                var ev2 = new UnityEvent<int, float>();
                Tools.AddPersistentListener(ev2, worker.OnPingIntFloat);
                Tools.AddBoolPersistentListener(ev2, worker.OnPingBool, false);
                ev2.AddListener(worker.OnPingIntFloat);

                long alloc2 = MeasureAlloc(() => ev2.Invoke(9, 1.25f), 64, iters, out double ms2);
                m_Output.WriteLine($"UnityEvent<int,float>.Invoke (dynamic + fixed bool + runtime): {alloc2 / (double)iters:F2} B/call, {iters / (ms2 / 1000.0):N0} ops/s ({ms2:F2} ms)");
                Assert.Equal(0, alloc2);
                Assert.Equal(9, worker.lastInt);
                Assert.Equal(1.25f, worker.lastFloat);
                Assert.False(worker.lastBool);

                // 4. Re-entrant add/remove/clear control (Unity 6000.0 snapshot semantics).
                var trace = new List<string>();
                var reentrant = new UnityEvent();
                int depth = 0;
                UnityAction second = () => trace.Add("B" + depth);
                UnityAction added = () => trace.Add("Added" + depth);
                reentrant.AddListener(() =>
                {
                    trace.Add("A" + depth);
                    if (depth++ == 0)
                    {
                        reentrant.RemoveListener(second);
                        reentrant.AddListener(added);
                        reentrant.Invoke();
                    }
                });
                reentrant.AddListener(second);
                reentrant.AddListener(() => trace.Add("C" + depth));
                reentrant.Invoke();
                // Outer invoke retains its pre-removal list [A, B, C], while inner invoke sees [A, C, Added].
                Assert.Equal("A0,A1,C2,Added2,B2,C2", string.Join(",", trace));

                // 5. Persistent listener toggled Off inside Invoke (outer keeps running, next/inner skips it).
                var pTrace = new List<string>();
                var pEvent = new UnityEvent();
                int pDepth = 0;
                pEvent.AddListener(() =>
                {
                    pTrace.Add("R" + pDepth);
                    if (pDepth++ == 0)
                    {
                        pEvent.SetPersistentListenerState(0, UnityEventCallState.Off);
                        pEvent.Invoke();
                    }
                });
                Tools.AddVoidPersistentListener(pEvent, worker.OnPing);
                int hitsBefore = worker.eventHits;
                pEvent.Invoke();
                // Persistent runs first on outer (hitsBefore + 1), then R0 disables persistent and calls inner Invoke -> only R1 runs.
                Assert.Equal(hitsBefore + 1, worker.eventHits);
                Assert.Equal("R0,R1", string.Join(",", pTrace));

                // 6. Re-entrant RemoveAllListeners inside Invoke preserves outer snapshot, inner sees empty.
                var clearTrace = new List<string>();
                var clearEv = new UnityEvent();
                int clearDepth = 0;
                clearEv.AddListener(() =>
                {
                    clearTrace.Add("First" + clearDepth);
                    if (clearDepth++ == 0)
                    {
                        clearEv.RemoveAllListeners();
                        clearEv.Invoke();
                    }
                });
                clearEv.AddListener(() => clearTrace.Add("Second" + clearDepth));
                clearEv.Invoke();
                Assert.Equal("First0,Second1", string.Join(",", clearTrace));
                clearTrace.Clear();
                clearEv.Invoke();
                Assert.Empty(clearTrace);

                // 7. Non-reentrant RemoveListener + AddListener + Invoke steady-state allocation check.
                var mutEv = new UnityEvent();
                UnityAction pingAction = worker.OnPing;
                mutEv.AddListener(pingAction);
                mutEv.Invoke();
                mutEv.RemoveListener(pingAction);
                long removeOnlyAlloc = MeasureAlloc(() =>
                {
                    mutEv.RemoveListener(pingAction);
                }, 16, 1_000, out _);
                Assert.Equal(0, removeOnlyAlloc);

                // 8. Immediate reference release on RemoveListener when another listener remains (no strong-ref/ALC leak).
                var releaseEv = new UnityEvent();
                int survivorHits = 0;
                UnityAction survivor = () => survivorHits++;
                UnityAction transient = worker.OnPing;
                releaseEv.AddListener(survivor);
                releaseEv.AddListener(transient);
                releaseEv.Invoke();
                releaseEv.RemoveListener(transient);
                var callsField = typeof(UnityEventBase).GetField("m_Calls", BindingFlags.Instance | BindingFlags.NonPublic);
                var callList = callsField.GetValue(releaseEv);
                var execField = callList.GetType().GetField("m_ExecutingCalls", BindingFlags.Instance | BindingFlags.NonPublic);
                var execList = (System.Collections.ICollection)execField.GetValue(callList);
                Assert.Empty(execList);
                releaseEv.Invoke();
                Assert.Equal(2, survivorHits);

                // 9. RemoveListener with >64 listeners (ArrayPool<bool> fallback path) + exception during Invoke unwinds m_ActiveInvokes.
                var largeEv = new UnityEvent();
                int largeHits = 0;
                UnityAction target70 = () => largeHits += 10;
                for (int i = 0; i < 80; i++)
                    largeEv.AddListener(i == 70 ? target70 : () => largeHits++);
                largeEv.Invoke();
                Assert.Equal(79 + 10, largeHits);
                largeEv.RemoveListener(target70);
                largeHits = 0;
                largeEv.Invoke();
                Assert.Equal(79, largeHits);

                var throwingEv = new UnityEvent();
                throwingEv.AddListener(() => throw new InvalidOperationException("boom"));
                Assert.Throws<InvalidOperationException>(() => throwingEv.Invoke());
                var activeField = callList.GetType().GetField("m_ActiveInvokes", BindingFlags.Instance | BindingFlags.NonPublic);
                Assert.Equal(0, (int)activeField.GetValue(callsField.GetValue(throwingEv)));
            }
            finally
            {
                EditorSession.IsPlaying = prevPlaying;
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void GetComponentFamily_ZeroAlloc_And_InterfaceBaseClassControls()
        {
            var root = new GameObject("Root");
            var child = new GameObject("Child");
            var leaf = new GameObject("Leaf");
            child.transform.SetParent(root.transform, false);
            leaf.transform.SetParent(child.transform, false);

            var rootWorker = root.AddComponent<PooledWorker>();
            rootWorker.id = 1;
            child.AddComponent<MeshFilter>();
            var childWorker = child.AddComponent<PooledWorker>();
            childWorker.id = 2;
            var leafWorker = leaf.AddComponent<PooledWorker>();
            leafWorker.id = 3;
            leaf.SetActive(false);

            var compList = new List<PooledWorker>(8);
            var ifaceList = new List<ICoreMarker>(8);
            var baseList = new List<BaseWorker>(8);
            try
            {
                // Semantic controls: exact class, base class, interface, Transform, missing, inactive child.
                Assert.Same(root.transform, root.GetComponent<Transform>());
                Assert.Same(root.transform, root.GetComponent(typeof(Transform)));
                Assert.Same(rootWorker, root.GetComponent<PooledWorker>());
                Assert.Same(rootWorker, root.GetComponent<BaseWorker>());
                Assert.Same(rootWorker, root.GetComponent<ICoreMarker>());
                Assert.True(root.TryGetComponent<PooledWorker>(out var foundExact) && ReferenceEquals(foundExact, rootWorker));
                Assert.True(root.TryGetComponent<BaseWorker>(out var foundBase) && ReferenceEquals(foundBase, rootWorker));
                Assert.True(root.TryGetComponent<ICoreMarker>(out var foundIface) && ReferenceEquals(foundIface, rootWorker));
                Assert.False(root.TryGetComponent<BoxCollider>(out var missing) || missing != null);

                root.GetComponentsInChildren(includeInactive: false, compList);
                Assert.Equal(2, compList.Count);
                root.GetComponentsInChildren(includeInactive: true, compList);
                Assert.Equal(3, compList.Count);

                leaf.GetComponentsInParent(includeInactive: true, baseList);
                Assert.Equal(3, baseList.Count);
                leaf.GetComponentsInParent(includeInactive: false, baseList);
                Assert.Equal(2, baseList.Count);

                const int iters = 20_000;
                int sink = 0;

                long aGet = MeasureAlloc(() =>
                {
                    if (child.GetComponent<PooledWorker>() != null) sink++;
                    if (child.GetComponent<Transform>() != null) sink++;
                    if (child.GetComponent<ICoreMarker>() != null) sink++;
                    if (child.GetComponent(typeof(PooledWorker)) != null) sink++;
                }, 64, iters, out double msGet);

                long aTry = MeasureAlloc(() =>
                {
                    if (child.TryGetComponent<PooledWorker>(out _)) sink++;
                    if (child.TryGetComponent<BaseWorker>(out _)) sink++;
                    if (child.TryGetComponent<ICoreMarker>(out _)) sink++;
                    if (child.TryGetComponent<BoxCollider>(out _)) sink++;
                }, 64, iters, out double msTry);

                long aListSelf = MeasureAlloc(() =>
                {
                    child.GetComponents(compList);
                    sink += compList.Count;
                }, 64, iters, out double msListSelf);

                long aListChildren = MeasureAlloc(() =>
                {
                    root.GetComponentsInChildren(true, compList);
                    root.GetComponentsInChildren(true, ifaceList);
                    sink += compList.Count + ifaceList.Count;
                }, 64, iters, out double msListChildren);

                long aListParent = MeasureAlloc(() =>
                {
                    leaf.GetComponentsInParent(true, baseList);
                    sink += baseList.Count;
                }, 64, iters, out double msListParent);

                m_Output.WriteLine($"GetComponent (4x): {aGet / (double)iters:F2} B/iter ({msGet:F2} ms)");
                m_Output.WriteLine($"TryGetComponent (4x): {aTry / (double)iters:F2} B/iter ({msTry:F2} ms)");
                m_Output.WriteLine($"GetComponents<T>(list): {aListSelf / (double)iters:F2} B/iter ({msListSelf:F2} ms)");
                m_Output.WriteLine($"GetComponentsInChildren<T>(true, list) (2x): {aListChildren / (double)iters:F2} B/iter ({msListChildren:F2} ms)");
                m_Output.WriteLine($"GetComponentsInParent<T>(true, list): {aListParent / (double)iters:F2} B/iter ({msListParent:F2} ms)");

                Assert.True(sink > 0);
                Assert.Equal(0, aGet);
                Assert.Equal(0, aTry);
                Assert.Equal(0, aListSelf);
                Assert.Equal(0, aListChildren);
                Assert.Equal(0, aListParent);
            }
            finally
            {
                Object.DestroyImmediate(root);
            }
        }

        [Fact]
        public void SetActiveToggleLoop_ZeroAlloc_And_LifecycleOrderControl()
        {
            var root = new GameObject("PoolItem");
            var child = new GameObject("PoolChild");
            child.transform.SetParent(root.transform, false);
            var wRoot = root.AddComponent<PooledWorker>();
            var wChild = child.AddComponent<PooledWorker>();

            try
            {
                Assert.Equal(1, wRoot.awakeCount);
                Assert.Equal(1, wRoot.enableCount);
                Assert.Equal(1, wChild.awakeCount);
                Assert.Equal(1, wChild.enableCount);

                const int iters = 5_000;
                long alloc = MeasureAlloc(() =>
                {
                    root.SetActive(false);
                    root.SetActive(true);
                }, 32, iters, out double ms);

                m_Output.WriteLine($"SetActive(false/true) pair (2-node hierarchy): {alloc / (double)iters:F2} B/pair, {iters / (ms / 1000.0):N0} pairs/s ({ms:F2} ms)");
                Assert.Equal(0, alloc);
                Assert.Equal(1, wRoot.awakeCount);
                Assert.Equal(1, wChild.awakeCount);
                Assert.Equal(1 + 32 + iters, wRoot.enableCount);
                Assert.Equal(32 + iters, wRoot.disableCount);
                Assert.Equal(1 + 32 + iters, wChild.enableCount);
                Assert.Equal(32 + iters, wChild.disableCount);

                // Control: nested activation transition depth > 1 overflow path stays balanced back to 0,
                // including simultaneous multi-GameObject depth>=2 (root) + depth==1 (child).
                Assert.Equal(0, root.m_ActivationTransitionDepth);
                Assert.Equal(0, child.m_ActivationTransitionDepth);
                root.m_ActivationTransitionDepth = 1;
                child.m_ActivationTransitionDepth = 1;
                Assert.Equal(1, root.m_ActivationTransitionDepth);
                Assert.Equal(1, child.m_ActivationTransitionDepth);
                root.m_ActivationTransitionDepth = 2;
                Assert.Equal(2, root.m_ActivationTransitionDepth);
                Assert.Equal(1, child.m_ActivationTransitionDepth);
                root.m_ActivationTransitionDepth = 3;
                Assert.Equal(3, root.m_ActivationTransitionDepth);
                Assert.Equal(1, child.m_ActivationTransitionDepth);
                child.m_ActivationTransitionDepth = 0;
                Assert.Equal(0, child.m_ActivationTransitionDepth);
                Assert.Equal(3, root.m_ActivationTransitionDepth);
                root.m_ActivationTransitionDepth = 1;
                Assert.Equal(1, root.m_ActivationTransitionDepth);
                root.m_ActivationTransitionDepth = 0;
                Assert.Equal(0, root.m_ActivationTransitionDepth);

                // Control: toggling a child while its parent is inactive does not fire OnEnable/OnDisable.
                root.SetActive(false);
                int childEnBefore = wChild.enableCount;
                int childDisBefore = wChild.disableCount;
                child.SetActive(false);
                child.SetActive(true);
                Assert.Equal(childEnBefore, wChild.enableCount);
                Assert.Equal(childDisBefore, wChild.disableCount);
            }
            finally
            {
                Object.DestroyImmediate(root);
            }
        }

        [Fact]
        public void TransformHotPaths_ZeroAlloc_And_HierarchyControls()
        {
            var root = new GameObject("TRoot");
            var mid = new GameObject("TMid");
            var leaf = new GameObject("TLeaf");
            mid.transform.SetParent(root.transform, false);
            leaf.transform.SetParent(mid.transform, false);
            root.transform.localPosition = new Vector3(1f, 2f, 3f);
            root.transform.localRotation = Quaternion.Euler(10f, 20f, 30f);
            root.transform.localScale = new Vector3(2f, 2f, 2f);

            try
            {
                // Semantic control: Transform.Find with single, nested, and leading/duplicate slashes.
                Assert.Same(mid.transform, root.transform.Find("TMid"));
                Assert.Same(leaf.transform, root.transform.Find("TMid/TLeaf"));
                Assert.Same(leaf.transform, root.transform.Find("/TMid//TLeaf/"));
                Assert.Same(root.transform, root.transform.Find(""));
                Assert.Same(root.transform, root.transform.Find("/"));
                Assert.Null(root.transform.Find("TMid/Missing"));
                Assert.Throws<ArgumentNullException>(() => root.transform.Find(null));

                // Semantic control: SetPositionAndRotation updates both world position & rotation accurately.
                var targetPos = new Vector3(10f, -4f, 7f);
                var targetRot = Quaternion.Euler(25f, 45f, 15f);
                leaf.transform.SetPositionAndRotation(targetPos, targetRot);
                leaf.transform.GetPositionAndRotation(out var gotPos, out var gotRot);
                Assert.True((gotPos - targetPos).sqrMagnitude < 1e-4f, $"Expected {targetPos}, got {gotPos}");
                Assert.True(Mathf.Abs(Quaternion.Dot(gotRot, targetRot)) > 0.9999f, $"Expected {targetRot}, got {gotRot}");
                leaf.transform.GetLocalPositionAndRotation(out var gotLocalPos, out var gotLocalRot);
                Assert.Equal(leaf.transform.localPosition, gotLocalPos);
                Assert.Equal(leaf.transform.localRotation, gotLocalRot);

                // Semantic control: SetPositionAndRotation with NaN position still applies rotation and leaves position intact.
                var rotAfterNan = Quaternion.Euler(0f, 90f, 0f);
                var posBeforeNan = leaf.transform.position;
                leaf.transform.SetPositionAndRotation(new Vector3(float.NaN, 0f, 0f), rotAfterNan);
                Assert.True((leaf.transform.position - posBeforeNan).sqrMagnitude < 1e-4f);
                Assert.True(Mathf.Abs(Quaternion.Dot(leaf.transform.rotation, rotAfterNan)) > 0.9999f);

                // Semantic control: RectTransform SetPositionAndRotation updates anchoredPosition + rotation cleanly.
                var uiGo = new GameObject("UiNode", typeof(RectTransform));
                try
                {
                    var rt = uiGo.GetComponent<RectTransform>();
                    rt.SetPositionAndRotation(new Vector3(12f, -8f, 3f), Quaternion.Euler(0f, 0f, 30f));
                    Assert.True((rt.position - new Vector3(12f, -8f, 3f)).sqrMagnitude < 1e-4f);
                    Assert.True((rt.anchoredPosition - new Vector2(12f, -8f)).sqrMagnitude < 1e-4f);
                    Assert.True(Mathf.Abs(Quaternion.Dot(rt.rotation, Quaternion.Euler(0f, 0f, 30f))) > 0.9999f);
                }
                finally
                {
                    Object.DestroyImmediate(uiGo);
                }

                const int iters = 20_000;
                float sum = 0f;
                int step = 0;

                long allocPose = MeasureAlloc(() =>
                {
                    float a = (step++ & 255) * 0.01f;
                    leaf.transform.SetPositionAndRotation(new Vector3(a, a * 2f, -a), Quaternion.Euler(a * 10f, a * 20f, 0f));
                    var m = leaf.transform.localToWorldMatrix;
                    sum += m.m03 + m.m13 + m.m23;
                }, 64, iters, out double msPose);

                long allocFind = MeasureAlloc(() =>
                {
                    var f = root.transform.Find("TMid/TLeaf");
                    if (f != null) sum += 1f;
                }, 64, iters, out double msFind);

                m_Output.WriteLine($"Transform.SetPositionAndRotation + localToWorldMatrix: {allocPose / (double)iters:F2} B/iter, {iters / (msPose / 1000.0):N0} ops/s ({msPose:F2} ms)");
                m_Output.WriteLine($"Transform.Find(\"TMid/TLeaf\"): {allocFind / (double)iters:F2} B/iter, {iters / (msFind / 1000.0):N0} ops/s ({msFind:F2} ms)");

                Assert.True(sum != 0f);
                Assert.Equal(0, allocPose);
                Assert.Equal(0, allocFind);
            }
            finally
            {
                Object.DestroyImmediate(root);
            }
        }

        [Fact]
        public void InstantiateDestroyCycles_BoundedMemory_Throughput_And_ReentrancyControl()
        {
            // 1. Re-entrancy control: nested Instantiate called inside Awake() with cross-references.
            var childPrefab = new GameObject("NestedChild");
            childPrefab.SetActive(false);
            var childSpawner = childPrefab.AddComponent<ReentrantSpawner>();
            childSpawner.depthRemaining = 0;

            var parentPrefab = new GameObject("NestedParent");
            parentPrefab.SetActive(false);
            var parentSpawner = parentPrefab.AddComponent<ReentrantSpawner>();
            parentSpawner.childPrefab = childPrefab;
            parentSpawner.depthRemaining = 1;

            try
            {
                ReentrantSpawner.Trace.Clear();
                parentPrefab.SetActive(true);
                childPrefab.SetActive(true);
                ReentrantSpawner.Trace.Clear();

                var clonedParent = Object.Instantiate(parentPrefab);
                var clonedSpawner = clonedParent.GetComponent<ReentrantSpawner>();
                Assert.NotNull(clonedSpawner.spawnedChild);
                // Inner Instantiate's Awake/OnEnable complete inside outer Awake before outer OnEnable!
                Assert.Equal(
                    new[]
                    {
                        "Awake:NestedParent(Clone):1",
                        "Awake:NestedChild(Clone):0",
                        "OnEnable:NestedChild(Clone):0",
                        "OnEnable:NestedParent(Clone):1",
                    },
                    ReentrantSpawner.Trace);
                Object.DestroyImmediate(clonedSpawner.spawnedChild);
                Object.DestroyImmediate(clonedParent);
            }
            finally
            {
                Object.DestroyImmediate(parentPrefab);
                Object.DestroyImmediate(childPrefab);
            }

            // 2. Deep hierarchy + cross-reference remapping + 1,500 Instantiate/Destroy cycles checking ObjectRegistry memory stability.
            var prefab = new GameObject("CyclePrefab");
            var subA = new GameObject("SubA");
            var subB = new GameObject("SubB");
            subA.transform.SetParent(prefab.transform, false);
            subB.transform.SetParent(subA.transform, false);

            var wRoot = prefab.AddComponent<PooledWorker>();
            var wA = subA.AddComponent<PooledWorker>();
            var wB = subB.AddComponent<PooledWorker>();
            wRoot.id = 10;
            wRoot.linkedPeer = subB.transform;
            wRoot.peerWorker = wB;
            wA.id = 20;
            wA.linkedPeer = prefab.transform;
            wA.peerWorker = wRoot;
            wB.id = 30;
            wB.linkedPeer = subA.transform;
            wB.peerWorker = wA;

            try
            {
                // Verify deep cross-reference remapping on one clone.
                var check = Object.Instantiate(prefab, new Vector3(3f, 4f, 5f), Quaternion.identity);
                var cwRoot = check.GetComponent<PooledWorker>();
                var cwA = check.transform.Find("SubA").GetComponent<PooledWorker>();
                var cwB = check.transform.Find("SubA/SubB").GetComponent<PooledWorker>();
                Assert.Same(cwB, cwRoot.peerWorker);
                Assert.Same(cwB.transform, cwRoot.linkedPeer);
                Assert.Same(cwRoot, cwA.peerWorker);
                Assert.Same(cwA, cwB.peerWorker);
                Assert.Equal(1, cwRoot.awakeCount);
                Assert.Equal(1, cwRoot.enableCount);
                Assert.Equal(1, cwA.awakeCount);
                Assert.Equal(1, cwB.awakeCount);
                Assert.Equal(new Vector3(3f, 4f, 5f), check.transform.position);
                Object.DestroyImmediate(check);

                // Warmup + measure 1,500 spawn/destroy cycles (1,500 * 9 Objects = 13,500 ObjectRegistry IDs!).
                const int cycles = 1_500;
                for (int i = 0; i < 32; i++)
                {
                    var tmp = Object.Instantiate(prefab, Vector3.zero, Quaternion.identity);
                    Object.DestroyImmediate(tmp);
                }

                int runtimeSlotsBefore = CountObjectRegistryLiveSlots();
                EmptyAllocationContext();
                long allocBefore = GC.GetAllocatedBytesForCurrentThread();
                var sw = Stopwatch.StartNew();
                for (int i = 0; i < cycles; i++)
                {
                    var inst = Object.Instantiate(prefab, new Vector3(i * 0.1f, 0f, 0f), Quaternion.identity);
                    Object.DestroyImmediate(inst);
                }
                sw.Stop();
                long allocAfter = GC.GetAllocatedBytesForCurrentThread();
                double bytesPerCycle = (allocAfter - allocBefore) / (double)cycles;
                m_Output.WriteLine($"Instantiate+DestroyImmediate 3-node hierarchy ({cycles} cycles): {bytesPerCycle:F1} B/cycle, {cycles / sw.Elapsed.TotalSeconds:N0} cycles/s ({sw.Elapsed.TotalMilliseconds:F1} ms)");

                // Verify ObjectRegistry did not accumulate dead runtime pages/slots across 13,500+ transient IDs.
                int runtimeSlotsAfter = CountObjectRegistryLiveSlots();
                int runtimeSlotDelta = runtimeSlotsAfter - runtimeSlotsBefore;
                m_Output.WriteLine($"ObjectRegistry runtime slots before={runtimeSlotsBefore}, after={runtimeSlotsAfter}, delta={runtimeSlotDelta}");
                Assert.True(runtimeSlotDelta <= 1024, $"Expected bounded ObjectRegistry slot storage delta across {cycles} destroy cycles, got delta={runtimeSlotDelta} (before={runtimeSlotsBefore}, after={runtimeSlotsAfter})");

                // Control: GameObject.InstantiateGameObjects batch path wakes each copy and reuses pooled scratch.
                using var batchIds = new Unity.Collections.NativeArray<int>(4, Unity.Collections.Allocator.Temp);
                using var batchTrIds = new Unity.Collections.NativeArray<int>(4, Unity.Collections.Allocator.Temp);
                GameObject.InstantiateGameObjects(prefab.GetInstanceID(), 4, batchIds, batchTrIds);
                for (int i = 0; i < 4; i++)
                {
                    var batchGo = Assert.IsType<GameObject>(ObjectRegistry.FindById(batchIds[i]));
                    Assert.Equal("CyclePrefab(Clone)", batchGo.name);
                    Assert.Equal(batchTrIds[i], batchGo.transform.GetInstanceID());
                    Assert.Equal(1, batchGo.GetComponent<PooledWorker>().awakeCount);
                    Object.DestroyImmediate(batchGo);
                }

                // Control: captureSourceWorldPose: true preserves world pose when instantiating a child
                // of a transformed parent under a new parent (both instantiateInWorldSpace and InstantiateParameters).
                var srcParent = new GameObject("SrcParent");
                var srcChild = new GameObject("SrcChild");
                var dstParent = new GameObject("DstParent");
                try
                {
                    srcParent.transform.position = new Vector3(10f, 5f, -3f);
                    srcParent.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
                    srcParent.transform.localScale = new Vector3(2f, 2f, 2f);
                    srcChild.transform.SetParent(srcParent.transform, false);
                    srcChild.transform.localPosition = new Vector3(1f, 0f, 0f);
                    dstParent.transform.position = new Vector3(-4f, 2f, 6f);
                    dstParent.transform.rotation = Quaternion.Euler(0f, -45f, 0f);

                    var expectedWorldPos = srcChild.transform.position;
                    var expectedWorldRot = srcChild.transform.rotation;

                    var worldClone = (GameObject)Object.Instantiate(srcChild, dstParent.transform, instantiateInWorldSpace: true);
                    Assert.True((worldClone.transform.position - expectedWorldPos).sqrMagnitude < 1e-4f);
                    Assert.True(Mathf.Abs(Quaternion.Dot(worldClone.transform.rotation, expectedWorldRot)) > 0.9999f);
                    Object.DestroyImmediate(worldClone);

                    var explicitPos = new Vector3(7f, -2f, 9f);
                    var explicitRot = Quaternion.Euler(15f, 30f, 45f);
                    var placedClone = Object.Instantiate(srcChild, explicitPos, explicitRot, dstParent.transform);
                    Assert.True((placedClone.transform.position - explicitPos).sqrMagnitude < 1e-4f);
                    Assert.True(Mathf.Abs(Quaternion.Dot(placedClone.transform.rotation, explicitRot)) > 0.9999f);
                    Object.DestroyImmediate(placedClone);

                    var paramClone = (GameObject)Object.Instantiate(srcChild, new InstantiateParameters { parent = dstParent.transform, worldSpace = true });
                    Assert.True((paramClone.transform.position - expectedWorldPos).sqrMagnitude < 1e-4f);
                    Assert.True(Mathf.Abs(Quaternion.Dot(paramClone.transform.rotation, expectedWorldRot)) > 0.9999f);
                    Object.DestroyImmediate(paramClone);
                }
                finally
                {
                    Object.DestroyImmediate(dstParent);
                    Object.DestroyImmediate(srcParent);
                }

                // Control: ObjectRegistry paged SlotMap boundary releases (min/middle/max pages) + IDictionary save/restore + null write.
                var sObjectsField = typeof(ObjectRegistry).GetField("s_Objects", BindingFlags.Static | BindingFlags.NonPublic);
                var slotMap = (System.Collections.IDictionary)sObjectsField.GetValue(null);
                var savedEntries = new List<System.Collections.DictionaryEntry>(slotMap.Count);
                foreach (System.Collections.DictionaryEntry entry in slotMap)
                    savedEntries.Add(entry);
                var pageObjs = new List<Texture2D>();
                try
                {
                    // Allocate across 4 pages (~3500 objects), then release middle page, max page, and min page.
                    for (int i = 0; i < 3_500; i++)
                        pageObjs.Add(new Texture2D(1, 1));
                    for (int i = 1024; i < 2048; i++) Object.DestroyImmediate(pageObjs[i]);
                    Assert.Same(pageObjs[0], ObjectRegistry.FindById(pageObjs[0].GetInstanceID()));
                    Assert.Same(pageObjs[3499], ObjectRegistry.FindById(pageObjs[3499].GetInstanceID()));
                    for (int i = 2048; i < 3500; i++) Object.DestroyImmediate(pageObjs[i]);
                    Assert.Same(pageObjs[0], ObjectRegistry.FindById(pageObjs[0].GetInstanceID()));
                    for (int i = 0; i < 1024; i++) Object.DestroyImmediate(pageObjs[i]);
                    Assert.Null(ObjectRegistry.FindById(pageObjs[0].GetInstanceID()));

                    // IDictionary Clear + restore + null write guard.
                    var probeObj = new Texture2D(1, 1);
                    int probeId = probeObj.GetInstanceID();
                    slotMap[probeId] = null;
                    Assert.Null(ObjectRegistry.FindById(probeId));
                    Object.DestroyImmediate(probeObj);

                    slotMap.Clear();
                    foreach (var entry in savedEntries)
                        slotMap[entry.Key] = entry.Value;
                    Assert.Same(prefab, ObjectRegistry.FindById(prefab.GetInstanceID()));
                }
                finally
                {
                    for (int i = 0; i < pageObjs.Count; i++)
                        if (pageObjs[i] != null) Object.DestroyImmediate(pageObjs[i]);
                }
            }
            finally
            {
                Object.DestroyImmediate(prefab);
            }
        }

        static int CountObjectRegistryLiveSlots()
        {
            var sObjectsField = typeof(ObjectRegistry).GetField("s_Objects", BindingFlags.Static | BindingFlags.NonPublic);
            Assert.NotNull(sObjectsField);
            var slotMap = sObjectsField.GetValue(null);
            var type = slotMap.GetType();
            var pagesField = type.GetField("m_RuntimePages", BindingFlags.Instance | BindingFlags.NonPublic);
            if (pagesField != null)
            {
                var pages = (Array)pagesField.GetValue(slotMap);
                int allocatedSlots = 0;
                for (int i = 0; i < pages.Length; i++)
                {
                    var page = pages.GetValue(i);
                    if (page != null)
                    {
                        var slots = (Array)page.GetType().GetField("Slots", BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public).GetValue(page);
                        allocatedSlots += slots.Length;
                    }
                }
                return allocatedSlots;
            }
            var flatField = type.GetField("m_Runtime", BindingFlags.Instance | BindingFlags.NonPublic);
            Assert.NotNull(flatField);
            var flat = (Array)flatField.GetValue(slotMap);
            return flat.Length;
        }
    }
}
