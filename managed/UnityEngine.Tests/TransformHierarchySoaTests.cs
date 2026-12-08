using System;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using Unity.Collections;
using Unity.Jobs;
using UnityEngine.Jobs;
using Xunit;

namespace UnityEngine.Tests
{
    public unsafe class TransformHierarchySoaTests
    {
        [Fact]
        public void HeaderAbiLayoutMatchesNativeRust()
        {
            Assert.Equal(120, sizeof(TransformHierarchyHeader));
            Assert.Equal(0, (int)Marshal.OffsetOf<TransformHierarchyHeader>("Count"));
            Assert.Equal(4, (int)Marshal.OffsetOf<TransformHierarchyHeader>("Capacity"));
            Assert.Equal(8, (int)Marshal.OffsetOf<TransformHierarchyHeader>("LiveCount"));
            Assert.Equal(12, (int)Marshal.OffsetOf<TransformHierarchyHeader>("Flags"));
            Assert.Equal(16, (int)Marshal.OffsetOf<TransformHierarchyHeader>("HierarchyVersion"));
            Assert.Equal(20, (int)Marshal.OffsetOf<TransformHierarchyHeader>("WorldIndex"));
            Assert.Equal(24, (int)Marshal.OffsetOf<TransformHierarchyHeader>("LocalPos"));
            Assert.Equal(112, (int)Marshal.OffsetOf<TransformHierarchyHeader>("InstanceIds"));
            Assert.True(TransformWorldNative.HasNative);
        }

        static void AssertTopologicalInvariant(Transform root)
        {
            var h = root.m_Header;
            Assert.True(h != null);
            Assert.Equal(0, root.m_Slot);
            Assert.Equal(-1, h->ParentIdx[0]);
            for (int i = 0; i < (int)h->Count; i++)
            {
                if ((h->NodeFlags[i] & TransformHierarchyHeader.NodeFlagAlive) == 0) continue;
                int p = h->ParentIdx[i];
                if (i == 0) Assert.Equal(-1, p);
                else
                {
                    Assert.True(p >= 0 && p < i, $"Slot {i} has non-topological parent {p}");
                    Assert.NotEqual(0u, h->NodeFlags[p] & TransformHierarchyHeader.NodeFlagAlive);
                }
            }
            void Walk(Transform t)
            {
                Assert.True(t.m_Header == h);
                Assert.True(t.m_Slot >= 0 && t.m_Slot < (int)h->Count);
                Assert.NotEqual(0u, h->NodeFlags[t.m_Slot] & TransformHierarchyHeader.NodeFlagAlive);
                if (t.m_Parent != null)
                    Assert.Equal(t.m_Parent.m_Slot, h->ParentIdx[t.m_Slot]);
                for (int c = 0; c < t.childCount; c++) Walk(t.GetChild(c));
            }
            Walk(root);
        }

        [Fact]
        public void StructuralReparentSplitMergeAndCompactionPreserveTopology()
        {
            var r1 = new GameObject("r1").transform;
            var a = new GameObject("a").transform;
            var b = new GameObject("b").transform;
            var a1 = new GameObject("a1").transform;
            var b1 = new GameObject("b1").transform;
            var r2 = new GameObject("r2").transform;
            try
            {
                a.SetParent(r1, false);
                b.SetParent(r1, false);
                a1.SetParent(a, false);
                b1.SetParent(b, false);
                r1.localPosition = new Vector3(1f, 2f, 3f);
                a.localPosition = new Vector3(4f, 0f, 0f);
                a1.localPosition = new Vector3(0f, 5f, 0f);
                b.localPosition = new Vector3(-2f, 0f, 0f);
                b1.localPosition = new Vector3(0f, 0f, 7f);

                AssertTopologicalInvariant(r1);
                Assert.Equal(new Vector3(5f, 7f, 3f), a1.position);
                Assert.Equal(new Vector3(-1f, 2f, 10f), b1.position);

                // Reparent within same hierarchy where newParent.slot > oldSlot (a under b1).
                a.SetParent(b1, false);
                AssertTopologicalInvariant(r1);
                Assert.Equal(new Vector3(3f, 7f, 10f), a1.position);

                // Reparent within same hierarchy where newParent.slot < oldSlot (a1 under r1).
                a1.SetParent(r1, false);
                AssertTopologicalInvariant(r1);
                Assert.Equal(new Vector3(1f, 7f, 3f), a1.position);

                // Split subtree `b` (with child `b1` -> `a`) out into standalone root.
                b.SetParent(null, false);
                AssertTopologicalInvariant(r1);
                AssertTopologicalInvariant(b);
                Assert.True(r1.m_Header != b.m_Header);
                Assert.Equal(2, r1.hierarchyCount);
                Assert.Equal(3, b.hierarchyCount);
                Assert.Equal(new Vector3(2f, 0f, 7f), a.position);

                // Merge `b` into `r2`.
                r2.localPosition = new Vector3(10f, 0f, 0f);
                b.SetParent(r2, false);
                AssertTopologicalInvariant(r2);
                Assert.Equal(4, r2.hierarchyCount);
                Assert.Equal(new Vector3(12f, 0f, 7f), a.position);

                // Compact `r1` to its exact live count after tombstones.
                r1.hierarchyCapacity = r1.hierarchyCount;
                AssertTopologicalInvariant(r1);
                Assert.Equal(2, r1.hierarchyCapacity);
                Assert.Equal(2u, r1.m_Header->Capacity);
                Assert.Equal(2u, r1.m_Header->Count);
                Assert.Equal(new Vector3(1f, 7f, 3f), a1.position);
            }
            finally
            {
                if (r1) Object.DestroyImmediate(r1.gameObject);
                if (r2) Object.DestroyImmediate(r2.gameObject);
                if (b) Object.DestroyImmediate(b.gameObject);
            }
        }

        [Fact]
        public void RectTransformReplacementPreservesNativeSlotAndLayout()
        {
            var root = new GameObject("canvas").transform;
            var child = new GameObject("panel").transform;
            try
            {
                child.SetParent(root, false);
                root.hierarchyCapacity = 16;
                var prevHeader = root.m_Header;
                int prevSlot = child.m_Slot;

                var rect = child.gameObject.AddComponent<RectTransform>();
                Assert.True(rect.m_Header == prevHeader);
                Assert.Equal(prevSlot, rect.m_Slot);
                Assert.NotEqual(0u, prevHeader->NodeFlags[prevSlot] & TransformHierarchyHeader.NodeFlagIsRect);
                Assert.NotEqual(0u, prevHeader->Flags & TransformHierarchyHeader.HierarchyFlagHasRect);
                Assert.Equal(16, root.hierarchyCapacity);

                rect.anchoredPosition = new Vector2(25f, -10f);
                Assert.Equal(new Vector3(25f, -10f, 0f), rect.position);
            }
            finally
            {
                if (root) Object.DestroyImmediate(root.gameObject);
            }
        }

        struct WriteJob : IJobParallelForTransform
        {
            public float Offset;
            public void Execute(int index, TransformAccess transform)
            {
                if (!transform.isValid) return;
                var p = transform.localPosition;
                p.x += Offset;
                transform.localPosition = p;
            }
        }

        struct ReadJob : IJobParallelForTransform
        {
            public NativeArray<Vector3> Positions;
            public void Execute(int index, TransformAccess transform)
            {
                Positions[index] = transform.isValid ? transform.position : new Vector3(-999f, -999f, -999f);
            }
        }

        [Fact]
        public void TransformAccessArrayDirectSoaReadsWritesAndInvalidation()
        {
            const int rootsCount = 8;
            const int perRoot = 4;
            var all = new Transform[rootsCount * perRoot];
            var roots = new GameObject[rootsCount];
            try
            {
                int k = 0;
                for (int r = 0; r < rootsCount; r++)
                {
                    roots[r] = new GameObject($"jr{r}");
                    var rt = roots[r].transform;
                    rt.localPosition = new Vector3(r * 10f, 0f, 0f);
                    all[k++] = rt;
                    for (int c = 1; c < perRoot; c++)
                    {
                        var cg = new GameObject($"jc{r}_{c}");
                        cg.transform.SetParent(rt, false);
                        cg.transform.localPosition = new Vector3(c, 1f, 0f);
                        all[k++] = cg.transform;
                    }
                }

                using var taa = new TransformAccessArray(all);
                new WriteJob { Offset = 2.5f }.Schedule(taa).Complete();
                // Schedule a second time to exercise the cached zero-alloc snapshot path.
                new WriteJob { Offset = 1.5f }.Schedule(taa).Complete();

                using var outPos = new NativeArray<Vector3>(all.Length, Allocator.TempJob);
                // Read-only job across dirty hierarchies propagates safely before workers run.
                new ReadJob { Positions = outPos }.ScheduleReadOnly(taa, 4).Complete();

                for (int i = 0; i < all.Length; i++)
                    Assert.Equal(all[i].position, outPos[i]);
                // Root 0 moved +4, child 1 moved +4 relative to root 0 => world x = 4 + (1 + 4) = 9.
                Assert.Equal(9f, outPos[1].x, 4);

                // Destroy one transform and re-run: snapshot invalidates and reports isValid == false.
                Object.DestroyImmediate(all[1].gameObject);
                new ReadJob { Positions = outPos }.ScheduleReadOnly(taa, 4).Complete();
                Assert.Equal(new Vector3(-999f, -999f, -999f), outPos[1]);
                Assert.Equal(all[2].position, outPos[2]);
            }
            finally
            {
                for (int r = 0; r < rootsCount; r++)
                    if (roots[r]) Object.DestroyImmediate(roots[r]);
            }
        }

        [Fact]
        public void ChainedWriteThenReadOnlyTransformJobsPropagateAfterDependencyAndNotifyListeners()
        {
            const int rootsCount = 4;
            const int perRoot = 4;
            var all = new Transform[rootsCount * perRoot];
            var roots = new GameObject[rootsCount];
            try
            {
                int k = 0;
                for (int r = 0; r < rootsCount; r++)
                {
                    roots[r] = new GameObject($"cr{r}");
                    var rt = roots[r].transform;
                    rt.localPosition = new Vector3(r * 10f, 0f, 0f);
                    all[k++] = rt;
                    for (int c = 1; c < perRoot; c++)
                    {
                        var cg = new GameObject($"cc{r}_{c}");
                        if (r == 0 && c == 1) cg.AddComponent<RectTransform>();
                        cg.transform.SetParent(rt, false);
                        cg.transform.localPosition = new Vector3(c, 2f, 0f);
                        all[k++] = cg.transform;
                    }
                }
                for (int i = 0; i < all.Length; i++) all[i].hasChanged = false;

                using var taa = new TransformAccessArray(all);
                using var outPos = new NativeArray<Vector3>(all.Length, Allocator.TempJob);

                // Chain Schedule (write) -> ScheduleReadOnly (read) via dependsOn without completing first.
                var writeHandle = new WriteJob { Offset = 3.5f }.Schedule(taa);
                var readHandle = new ReadJob { Positions = outPos }.ScheduleReadOnly(taa, 1, writeHandle);
                readHandle.Complete();

                for (int i = 0; i < all.Length; i++)
                {
                    Assert.Equal(all[i].position, outPos[i]);
                    Assert.True(all[i].hasChanged);
                }
                // Root 0 moved +3.5, RectTransform child 1 moved +3.5 => world x = 3.5 + (1 + 3.5) = 8.
                Assert.Equal(8f, outPos[1].x, 4);
                var rect = (RectTransform)all[1];
                Assert.Equal(4.5f, rect.anchoredPosition.x, 4);
            }
            finally
            {
                for (int r = 0; r < rootsCount; r++)
                    if (roots[r]) Object.DestroyImmediate(roots[r]);
            }
        }

        [Fact]
        public void BulkPhysxSoaSyncMovesDynamicAndStaticBodies()
        {
            const int n = 32;
            var gos = new GameObject[n];
            var rbs = new Rigidbody[n];
            try
            {
                for (int i = 0; i < n; i++)
                {
                    var go = new GameObject($"pb{i}");
                    go.transform.position = new Vector3(i * 4f, 0f, 0f);
                    go.AddComponent<BoxCollider>();
                    var rb = go.AddComponent<Rigidbody>();
                    rb.useGravity = false;
                    rb.isKinematic = (i % 2 == 0);
                    gos[i] = go;
                    rbs[i] = rb;
                }
                Physics.SyncTransforms();

                for (int i = 0; i < n; i++)
                    gos[i].transform.position = new Vector3(i * 4f + 1.5f, 3f, -2f);
                Physics.SyncTransforms();

                for (int i = 0; i < n; i++)
                {
                    var expected = new Vector3(i * 4f + 1.5f, 3f, -2f);
                    Assert.True((rbs[i].position - expected).magnitude < 1e-4f,
                        $"Body {i} expected {expected}, got {rbs[i].position}");
                }
            }
            finally
            {
                for (int i = 0; i < n; i++)
                    if (gos[i]) Object.DestroyImmediate(gos[i]);
            }
        }

        struct NoOpJob : IJob
        {
            public void Execute() { }
        }

        [Fact]
        public void ConcurrentFanOutReadOnlyJobsAndDisposedWriteArrayDeliverListenersAndPoseUpdates()
        {
            var rootGo = new GameObject("fanRoot");
            var childGo = new GameObject("fanChild");
            var rectGo = new GameObject("fanRect");
            var unrelatedGo = new GameObject("unrelated");
            try
            {
                var root = rootGo.transform;
                var child = childGo.transform;
                var rect = rectGo.AddComponent<RectTransform>();
                child.SetParent(root, false);
                rect.SetParent(root, false);
                root.localPosition = new Vector3(1f, 0f, 0f);
                child.localPosition = new Vector3(2f, 0f, 0f);
                rect.anchoredPosition = new Vector2(3f, 4f);

                // 1. Dispose TransformAccessArray while write job is in flight; fan out two concurrent
                //    ScheduleReadOnly jobs sharing the same dirty hierarchy via dependsOn.
                var writeArr = new TransformAccessArray(new Transform[] { root, rect });
                using var readArr = new TransformAccessArray(new Transform[] { root, child, rect });
                using var outA = new NativeArray<Vector3>(3, Allocator.TempJob);
                using var outB = new NativeArray<Vector3>(3, Allocator.TempJob);

                var writeHandle = new WriteJob { Offset = 5f }.Schedule(writeArr);
                // Mutate & dispose writeArr while writeHandle is still in flight.
                writeArr.RemoveAtSwapBack(0);
                writeArr.Dispose();

                var readA = new ReadJob { Positions = outA }.ScheduleReadOnly(readArr, 1, writeHandle);
                var readB = new ReadJob { Positions = outB }.ScheduleReadOnly(readArr, 1, writeHandle);
                JobHandle.CombineDependencies(readA, readB).Complete();

                // Both concurrent readers must observe exact propagated world poses.
                Assert.Equal(new Vector3(6f, 0f, 0f), outA[0]);
                Assert.Equal(new Vector3(8f, 0f, 0f), outA[1]);
                Assert.Equal(new Vector3(14f, 4f, 0f), outA[2]);
                for (int i = 0; i < 3; i++)
                    Assert.Equal(outA[i], outB[i]);

                // Post-job listener ran despite RemoveAtSwapBack + Dispose: RectTransform synced,
                // job-written flags cleared, and reverting localPosition bumps PoseVersion.
                Assert.Equal(8f, rect.anchoredPosition.x, 4);
                Assert.Equal(0u, root.m_Header->Flags & TransformHierarchyHeader.HierarchyFlagJobWritten);
                Assert.Equal(0u, root.m_Header->NodeFlags[root.m_Slot] & TransformHierarchyHeader.NodeFlagJobWritten);
                int poseVerAfterJob = root.m_PoseVersion;
                root.localPosition = new Vector3(1f, 0f, 0f);
                Assert.True(root.m_PoseVersion > poseVerAfterJob);

                // 2. Unrelated pending transform job + non-transform IJob dependency must NOT skip
                //    RectTransform SoA sync on another TransformAccessArray.
                rect.anchoredPosition = new Vector2(20f, -5f);
                using var unrelatedArr = new TransformAccessArray(new Transform[] { unrelatedGo.transform });
                var unrelatedJob = new WriteJob { Offset = 1f }.Schedule(unrelatedArr);
                var noop = new NoOpJob().Schedule();
                var readAfterNoop = new ReadJob { Positions = outA }.ScheduleReadOnly(readArr, 1, noop);
                readAfterNoop.Complete();
                unrelatedJob.Complete();
                Assert.Equal(21f, outA[2].x, 4);
                Assert.Equal(-5f, outA[2].y, 4);
            }
            finally
            {
                if (rootGo) Object.DestroyImmediate(rootGo);
                if (unrelatedGo) Object.DestroyImmediate(unrelatedGo);
            }
        }

        sealed class ReparentOnDestroy : MonoBehaviour
        {
            public Transform TargetParent;
            void OnDestroy()
            {
                if (TargetParent != null) transform.SetParent(TargetParent, false);
            }
        }

        [Fact]
        public void ReparentingDescendantDuringOnDestroyLeavesNoGhostNativeSlot()
        {
            var grandParent = new GameObject("grandParent");
            var victimParent = new GameObject("victimParent");
            var child = new GameObject("victimChild");
            var otherRoot = new GameObject("otherRoot");
            try
            {
                victimParent.transform.SetParent(grandParent.transform, false);
                child.transform.SetParent(victimParent.transform, false);
                var hook = child.AddComponent<ReparentOnDestroy>();
                hook.TargetParent = otherRoot.transform;

                var otherHeader = otherRoot.transform.m_Header;
                Assert.Equal(1u, otherHeader->LiveCount);

                Object.DestroyImmediate(victimParent);

                // `child` was reparented to `otherRoot` in OnDestroy, then destroyed by DestroyGameObject.
                // `ReleaseHierarchyStorage` must have tombstoned its slot so `otherRoot` has LiveCount == 1.
                Assert.Equal(1u, otherRoot.transform.m_Header->LiveCount);
            }
            finally
            {
                if (otherRoot)
                {
                    otherRoot.transform.m_Children.Clear();
                    Object.DestroyImmediate(otherRoot);
                }
                if (grandParent) Object.DestroyImmediate(grandParent);
            }
        }

        [Fact]
        public void ChainedWriteJobsSharingHierarchyAndEarlyCompleteDeliverAllListenersAndSyncRectSetters()
        {
            var rootGo = new GameObject("sharedRoot");
            var childRectGo = new GameObject("sharedChildRect");
            var unrelatedRectGo = new GameObject("unrelatedRect");
            try
            {
                var root = rootGo.transform;
                var childRect = childRectGo.AddComponent<RectTransform>();
                var unrelatedRect = unrelatedRectGo.AddComponent<RectTransform>();
                childRect.SetParent(root, false);
                root.localPosition = new Vector3(1f, 0f, 0f);
                childRect.anchoredPosition = new Vector2(2f, 3f);

                // 1. Two chained write jobs on different TransformAccessArrays sharing hierarchy H.
                using var arr1 = new TransformAccessArray(new Transform[] { root });
                using var arr2 = new TransformAccessArray(new Transform[] { childRect });
                var h1 = new WriteJob { Offset = 4f }.Schedule(arr1);
                var h2 = new WriteJob { Offset = 6f }.Schedule(arr2, h1);
                h2.Complete();

                Assert.Equal(5f, root.localPosition.x, 4);
                Assert.Equal(8f, childRect.anchoredPosition.x, 4);
                Assert.Equal(0u, root.m_Header->Flags & TransformHierarchyHeader.HierarchyFlagJobWritten);
                Assert.Equal(0u, root.m_Header->NodeFlags[root.m_Slot] & TransformHierarchyHeader.NodeFlagJobWritten);
                Assert.Equal(0u, root.m_Header->NodeFlags[childRect.m_Slot] & TransformHierarchyHeader.NodeFlagJobWritten);

                // 2. Completing write job before dependent read-only job defers listener delivery until
                //    read-only finishes, and RectTransform on unrelated hierarchy sees main-thread edits.
                unrelatedRect.anchoredPosition = new Vector2(10f, 20f);
                using var unrelatedReadArr = new TransformAccessArray(new Transform[] { unrelatedRect });
                using var sharedReadArr = new TransformAccessArray(new Transform[] { root, childRect });
                using var outUnrelated = new NativeArray<Vector3>(1, Allocator.TempJob);
                using var outShared = new NativeArray<Vector3>(2, Allocator.TempJob);

                var wh = new WriteJob { Offset = 2f }.Schedule(arr2);
                var rhShared = new ReadJob { Positions = outShared }.ScheduleReadOnly(sharedReadArr, 1, wh);
                var rhUnrelated = new ReadJob { Positions = outUnrelated }.ScheduleReadOnly(unrelatedReadArr, 1, wh);
                wh.Complete();
                rhShared.Complete();
                rhUnrelated.Complete();

                Assert.Equal(new Vector3(10f, 20f, 0f), outUnrelated[0]);
                Assert.Equal(new Vector3(15f, 3f, 0f), outShared[1]);
                Assert.Equal(10f, childRect.anchoredPosition.x, 4);

                // 3. RectTransform layout setter (sizeDelta) syncs pending write jobs BEFORE mutating m_SizeDelta.
                childRect.anchorMin = new Vector2(0f, 0f);
                childRect.anchorMax = new Vector2(1f, 1f);
                childRect.pivot = new Vector2(0.5f, 0.5f);
                var parentRect = rootGo.AddComponent<RectTransform>();
                parentRect.sizeDelta = new Vector2(100f, 100f);
                childRect.anchoredPosition = new Vector2(5f, 0f);

                using var arrChild = new TransformAccessArray(new Transform[] { childRect });
                var j = new WriteJob { Offset = 7f }.Schedule(arrChild);
                // Mutating parentRect.sizeDelta must call SyncJobs() BEFORE changing m_SizeDelta so
                // childRect.OnJobWriteComplete recovers anchoredPosition = (12, 0) against old parent size.
                parentRect.sizeDelta = new Vector2(200f, 100f);
                j.Complete();
                Assert.Equal(12f, childRect.anchoredPosition.x, 4);

                // 4. Early wh1.Complete() followed by wh2(dep: rh) while rh is still pending must not
                //    overwrite wh1's RectTransform SoA LocalPos with stale m_AnchoredPosition.
                childRect.anchoredPosition = new Vector2(1f, 0f);
                using var outEarly = new NativeArray<Vector3>(1, Allocator.TempJob);
                var wh1 = new WriteJob { Offset = 6f }.Schedule(arrChild);
                var rh = new ReadJob { Positions = outEarly }.ScheduleReadOnly(arrChild, 1, wh1);
                wh1.Complete();
                var wh2 = new WriteJob { Offset = 4f }.Schedule(arrChild, rh);
                wh2.Complete();
                Assert.Equal(11f, childRect.anchoredPosition.x, 4);
                Assert.Equal(parentRect.position.x + 7f, outEarly[0].x, 4);
            }
            finally
            {
                if (rootGo) Object.DestroyImmediate(rootGo);
                if (unrelatedRectGo) Object.DestroyImmediate(unrelatedRectGo);
            }
        }
    }
}
