using System;
using System.Collections;
using System.Collections.Generic;
using System.Reflection;
using System.Threading;
using Unbound.Runtime;
using Unity.Collections;
using Unity.Jobs;
using UnityEngine.LowLevel;
using PL = UnityEngine.PlayerLoop;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Frames")]
    public sealed class CorePlayerLoopAndHeapTests : IDisposable
    {
        static readonly FieldInfo MainThreadField = typeof(PlayerLoopDriver).GetField("s_MainThreadId", BindingFlags.Static | BindingFlags.NonPublic);
        readonly object m_PreviousMainThread = MainThreadField.GetValue(null);
        readonly bool m_PreviousPlaying = EditorSession.IsPlaying;
        readonly List<Object> m_Owned = new List<Object>();

        public CorePlayerLoopAndHeapTests()
        {
            MainThreadField.SetValue(null, Environment.CurrentManagedThreadId);
            EditorSession.IsPlaying = true;
        }

        public void Dispose()
        {
            for (int i = m_Owned.Count - 1; i >= 0; i--)
            {
                var obj = m_Owned[i];
                if (obj != null && !obj.m_Destroyed) Object.DestroyImmediate(obj);
            }
            EditorSession.IsPlaying = m_PreviousPlaying;
            MainThreadField.SetValue(null, m_PreviousMainThread);
        }

        T Own<T>(T obj) where T : Object
        {
            m_Owned.Add(obj);
            return obj;
        }

        static Exception RunOnWorkerThread(Action action)
        {
            Exception caught = null;
            var t = new Thread(() =>
            {
                try { action(); }
                catch (Exception e) { caught = e; }
            });
            t.Start();
            Assert.True(t.Join(TimeSpan.FromSeconds(15)));
            return caught;
        }

        // ------------------------------------------------------------------ MainThreadCheck & JobSystem

        struct ApiCheckJob : IJob
        {
            public NativeArray<int> Result;

            public void Execute()
            {
                try
                {
                    _ = Time.frameCount;
                    Result[0] = 1;
                }
                catch (UnityException)
                {
                    Result[0] = 2;
                }
            }
        }

        [Fact]
        public void MainThreadCheckFastPathStillRejectsWorkerThreadsJobsAndConstructors()
        {
            var go = Own(new GameObject("mtc-target"));
            var tr = go.transform;

            // Warm the TLS cache on the main thread.
            Assert.Same(tr, go.transform);
            Assert.Same(tr, tr.GetComponent<Transform>());

            // Background thread must still throw with the exact binding name.
            var workerEx = Assert.IsType<UnityException>(RunOnWorkerThread(() => _ = tr.GetComponent<Transform>()));
            Assert.Contains("GetComponentFastPath can only be called from the main thread.", workerEx.Message);
            Assert.IsType<InvalidOperationException>(RunOnWorkerThread(() => _ = go.GetInstanceID()));

            // Engine scope on worker thread allows calls, and reverts on Dispose.
            Assert.Null(RunOnWorkerThread(() =>
            {
                using (MainThreadCheck.Engine())
                {
                    _ = go.name;
                    _ = go.GetInstanceID();
                }
            }));
            Assert.IsType<UnityException>(RunOnWorkerThread(() => _ = go.name));

            // IJob.Run on main thread must still reject main-thread API calls.
            var result = new NativeArray<int>(1, Allocator.TempJob);
            try
            {
                new ApiCheckJob { Result = result }.Run();
                Assert.Equal(2, result[0]);
            }
            finally { result.Dispose(); }

            // AnimationJob scope rejects on measured release and reverts on Dispose.
            using (Unbound.Runtime.Jobs.JobSystem.AnimationJob())
            {
                if (Compat.MainThreadContextsMeasured)
                    Assert.Throws<UnityException>(() => _ = go.name);
            }
            Assert.Equal("mtc-target", go.name);

            // Construct scope rejects even inside an Engine scope on the measured release.
            using (MainThreadCheck.Engine())
            using (MainThreadCheck.Construct(typeof(OrderedBehaviour), "mtc-target"))
            {
                if (Compat.MainThreadContextsMeasured)
                    Assert.Throws<UnityException>(() => _ = go.name);
            }
            Assert.Equal("mtc-target", go.name);

            // Reflection mutation of s_MainThreadId is observed immediately (including 0 and -1).
            MainThreadField.SetValue(null, 0);
            Assert.Throws<UnityException>(() => _ = go.name);
            Assert.Throws<InvalidOperationException>(() => _ = go.GetInstanceID());
            MainThreadField.SetValue(null, -1);
            Assert.Equal("mtc-target", go.name);
            MainThreadField.SetValue(null, Environment.CurrentManagedThreadId);
            Assert.Equal("mtc-target", go.name);
        }

        // ------------------------------------------------------------------ Lifecycle & ScriptExecutionOrder

        [DefaultExecutionOrder(-100)]
        sealed class EarlyBehaviour : MonoBehaviour
        {
            public List<string> Log;
            void Update() => Log.Add("early:" + name);
            void LateUpdate() => Log.Add("late-early:" + name);
        }

        sealed class OrderedBehaviour : MonoBehaviour
        {
            public List<string> Log;
            public Action OnUpdate;
            void Update()
            {
                Log.Add("mid:" + name);
                OnUpdate?.Invoke();
            }
            void LateUpdate() => Log.Add("late-mid:" + name);
        }

        [DefaultExecutionOrder(100)]
        sealed class LateOrderBehaviour : MonoBehaviour
        {
            public List<string> Log;
            void Update() => Log.Add("last:" + name);
        }

        [Fact]
        public void ReentrantAddDisableAndDestroyDuringUpdatePreservesOrderAndNoDoubleVisit()
        {
            var log = new List<string>();
            var goA = Own(new GameObject("A"));
            var goB = Own(new GameObject("B"));
            var goC = Own(new GameObject("C"));

            var a = goA.AddComponent<OrderedBehaviour>();
            var b = goB.AddComponent<OrderedBehaviour>();
            var c = goC.AddComponent<LateOrderBehaviour>();
            a.Log = log;
            b.Log = log;
            c.Log = log;

            GameObject addedGo = null;
            a.OnUpdate = () =>
            {
                // Re-entrant add with a lower execution order (-100) must NOT shift the active
                // iteration or cause A to run twice; it joins on the next pass before A.
                if (addedGo == null)
                {
                    addedGo = Own(new GameObject("AddedEarly"));
                    var early = addedGo.AddComponent<EarlyBehaviour>();
                    early.Log = log;
                    // Disable B mid-pass: B must be skipped in this pass.
                    b.enabled = false;
                }
            };

            Lifecycle.RunPendingStarts();
            Lifecycle.RunUpdate();
            Assert.Equal(new[] { "mid:A", "last:C" }, log);

            // Second pass: AddedEarly (-100) runs before A (0) before C (100); B stays disabled.
            log.Clear();
            Lifecycle.RunPendingStarts();
            Lifecycle.RunUpdate();
            Assert.Equal(new[] { "early:AddedEarly", "mid:A", "last:C" }, log);

            // Re-enable B and destroy C during A's Update: B runs after A, C is skipped immediately.
            b.enabled = true;
            a.OnUpdate = () => Object.DestroyImmediate(goC);
            log.Clear();
            Lifecycle.RunPendingStarts();
            Lifecycle.RunUpdate();
            Assert.Equal(new[] { "early:AddedEarly", "mid:A", "mid:B" }, log);
        }

        // ------------------------------------------------------------------ Coroutines & Invokes

        sealed class CoroutineHost : MonoBehaviour
        {
            public List<string> Log = new List<string>();
            void InvokeTarget() => Log.Add("invoked");
        }

        static IEnumerator NestedLeaf(List<string> log, string tag)
        {
            log.Add(tag + ":leaf0");
            yield return null;
            log.Add(tag + ":leaf1");
        }

        static IEnumerator NestedOuter(List<string> log, string tag)
        {
            log.Add(tag + ":outer0");
            yield return NestedLeaf(log, tag);
            log.Add(tag + ":outer1");
            yield return null;
            log.Add(tag + ":outer2");
        }

        static IEnumerator SimpleLoop(List<string> log, string tag)
        {
            int i = 0;
            while (true)
            {
                log.Add(tag + ":" + i++);
                yield return null;
            }
        }

        [Fact]
        public void CoroutinesIntrusiveListPreservesOrderNestingAndCancellation()
        {
            var go = Own(new GameObject("coro-host"));
            var host = go.AddComponent<CoroutineHost>();
            int baseFrame = Time.s_FrameCount;

            var c1 = host.StartCoroutine(SimpleLoop(host.Log, "A"));
            var nestedEnum = NestedOuter(host.Log, "N");
            var c2 = host.StartCoroutine(nestedEnum);
            var c3 = host.StartCoroutine(SimpleLoop(host.Log, "B"));

            Assert.Equal(new[] { "A:0", "N:outer0", "N:leaf0", "B:0" }, host.Log);

            // Next frame: resumes in wait order (A, N, B); N finishes leaf and continues outer1 immediately.
            host.Log.Clear();
            Time.s_FrameCount = baseFrame + 1;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Equal(new[] { "A:1", "N:leaf1", "N:outer1", "B:1" }, host.Log);

            // Stop c1 by handle and N by IEnumerator; only B continues.
            host.StopCoroutine(c1);
            host.StopCoroutine(nestedEnum);
            host.Log.Clear();
            Time.s_FrameCount = baseFrame + 2;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Equal(new[] { "B:2" }, host.Log);

            host.StopAllCoroutines();
            host.Log.Clear();
            Time.s_FrameCount = baseFrame + 3;
            Coroutines.Run(Coroutines.Phase.Update);
            Assert.Empty(host.Log);
        }

        [Fact]
        public void InvokesSkipRebuildWhenIdleAndDeliverOnDeadline()
        {
            var go = Own(new GameObject("invoke-host"));
            var host = go.AddComponent<CoroutineHost>();
            double savedTime = Time.s_Time;
            double savedFixed = Time.s_FixedTime;
            try
            {
                Time.s_Time = 10.0;
                Time.s_FixedTime = 10.0;
                host.Invoke("InvokeTarget", 2.0f);
                Assert.True(host.IsInvoking("InvokeTarget"));

                // Before deadline: should not fire.
                Time.s_Time = 11.0;
                Invokes.Run();
                Assert.Empty(host.Log);
                Assert.True(host.IsInvoking("InvokeTarget"));

                // At deadline: fires once.
                Time.s_Time = 12.1;
                Invokes.Run();
                Assert.Equal(new[] { "invoked" }, host.Log);
                Assert.False(host.IsInvoking("InvokeTarget"));

                // Cancelled invoke never fires.
                host.Log.Clear();
                host.Invoke("InvokeTarget", 1.0f);
                host.CancelInvoke("InvokeTarget");
                Assert.False(host.IsInvoking("InvokeTarget"));
                Time.s_Time = 20.0;
                Invokes.Run();
                Assert.Empty(host.Log);
            }
            finally
            {
                Time.s_Time = savedTime;
                Time.s_FixedTime = savedFixed;
                Invokes.Cancel(host, null);
            }
        }

        // ------------------------------------------------------------------ Compact Object/GO/MB & ObjectRegistry

        [Fact]
        public void PackedFlagsLazyRareFieldsAndDenseObjectRegistryPreserveState()
        {
            var go = Own(new GameObject("packed-go"));
            var icon = Own(new Texture2D(2, 2));

            // Default cold values are zero/null without allocating RareData.
            Assert.Null(go.m_Icon);
            Assert.Equal(0u, go.m_NavMeshLayer);
            Assert.Equal(0, go.m_MissingScriptCount);
            Assert.Equal(0, go.m_ActivationTransitionDepth);
            Assert.True(go.m_IsActive);
            Assert.False(go.m_IsPrefabAsset);
            Assert.False(go.IsPersistentAsset);

            // Mutate cold fields and flags independently.
            go.m_Icon = icon;
            go.m_NavMeshLayer = 7u;
            go.m_MissingScriptCount = 3;
            go.m_ActivationTransitionDepth = 2;
            go.IsPersistentAsset = true;
            go.m_InNativeFile = true;
            go.m_AwaitingSceneAwake = true;

            Assert.Same(icon, go.m_Icon);
            Assert.Equal(7u, go.m_NavMeshLayer);
            Assert.Equal(3, go.m_MissingScriptCount);
            Assert.Equal(2, go.m_ActivationTransitionDepth);
            Assert.True(go.IsPersistentAsset);
            Assert.True(go.m_InNativeFile);
            Assert.True(go.m_AwaitingSceneAwake);
            Assert.True(go.m_IsActive);
            Assert.False(go.m_PendingDestroy);

            go.m_ActivationTransitionDepth = 0;
            go.IsPersistentAsset = false;
            Assert.Equal(0, go.m_ActivationTransitionDepth);
            Assert.False(go.IsPersistentAsset);
            Assert.True(go.m_InNativeFile);

            // MonoBehaviour packed flags and lazy CancellationTokenSource.
            var mb = go.AddComponent<CoroutineHost>();
            Assert.True(mb.useGUILayout);
            mb.useGUILayout = false;
            Assert.False(mb.useGUILayout);
            var token = mb.destroyCancellationToken;
            Assert.False(token.IsCancellationRequested);

            // ObjectRegistry dense lookup + overflow ReassignId + FindFirstObjectByType<T>.
            int origId = go.GetInstanceID();
            Assert.Same(go, ObjectRegistry.FindById(origId));
            const int sparseOddId = 900_000_001;
            ObjectRegistry.ReassignId(go, sparseOddId);
            Assert.Null(ObjectRegistry.FindById(origId));
            Assert.Same(go, ObjectRegistry.FindById(sparseOddId));
            Assert.Same(mb, Object.FindFirstObjectByType<CoroutineHost>(FindObjectsInactive.Include));

            Object.DestroyImmediate(go);
            Assert.True(token.IsCancellationRequested);
            Assert.Null(ObjectRegistry.FindById(sparseOddId));
        }

        // ------------------------------------------------------------------ Generic GetComponent* zero-alloc

        interface IMarker { }

        sealed class MarkerA : MonoBehaviour, IMarker { }
        sealed class MarkerB : MonoBehaviour, IMarker { }

        [Fact]
        public void GenericComponentQueriesHandleInterfacesInactiveSubtreesAndZeroAllocListOverloads()
        {
            var root = Own(new GameObject("root"));
            var childActive = Own(new GameObject("active-child"));
            var childInactive = Own(new GameObject("inactive-child"));
            childActive.transform.SetParent(root.transform, false);
            childInactive.transform.SetParent(root.transform, false);
            childInactive.SetActive(false);

            var rootBox = root.AddComponent<BoxCollider>();
            var a = childActive.AddComponent<MarkerA>();
            var b = childInactive.AddComponent<MarkerB>();

            Assert.Same(a, root.GetComponentInChildren<IMarker>(includeInactive: false));
            Assert.Same(a, root.GetComponentInChildren<IMarker>(includeInactive: true));
            Assert.Null(root.GetComponentInChildren<MarkerB>(includeInactive: false));
            Assert.Same(b, root.GetComponentInChildren<MarkerB>(includeInactive: true));
            Assert.Same(childActive.transform, childActive.GetComponentInParent<Transform>(includeInactive: false));
            Assert.Same(rootBox, childActive.GetComponentInParent<BoxCollider>(includeInactive: false));

            var results = new List<IMarker>(8);
            root.GetComponentsInChildren(includeInactive: false, results);
            Assert.Equal(new IMarker[] { a }, results);

            root.GetComponentsInChildren(includeInactive: true, results);
            Assert.Equal(new IMarker[] { a, b }, results);

            // Warmup then verify zero managed allocations on List<T> overloads.
            root.GetComponentsInChildren(true, results);
            childActive.GetComponentsInParent(true, results);
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 100; i++)
            {
                root.GetComponentsInChildren(true, results);
                childActive.GetComponentsInParent(true, results);
                _ = childActive.GetComponent<MarkerA>();
                _ = childActive.transform.GetComponent<MarkerA>();
            }
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.Equal(0L, allocated);
        }

        // ------------------------------------------------------------------ PlayerLoopDriver cached plan

        struct CustomNode { }

        [Fact]
        public void PlayerLoopPlanUpdatesWhenLoopIsReplaced()
        {
            var saved = UnityEngine.LowLevel.PlayerLoop.GetCurrentPlayerLoop();
            try
            {
                Assert.True(PlayerLoopDriver.HasDestroyDeliveryPoints);

                int calls = 0;
                var custom = new PlayerLoopSystem
                {
                    subSystemList = new[]
                    {
                        new PlayerLoopSystem
                        {
                            type = typeof(CustomNode),
                            updateDelegate = () => calls++,
                        }
                    }
                };
                UnityEngine.LowLevel.PlayerLoop.SetPlayerLoop(custom);
                Assert.False(PlayerLoopDriver.HasDestroyDeliveryPoints);

                // Restore and confirm delivery points cache invalidates back to true.
                UnityEngine.LowLevel.PlayerLoop.SetPlayerLoop(saved);
                Assert.True(PlayerLoopDriver.HasDestroyDeliveryPoints);
                Assert.Equal(0, calls);
            }
            finally
            {
                UnityEngine.LowLevel.PlayerLoop.SetPlayerLoop(saved);
            }
        }
    }
}
