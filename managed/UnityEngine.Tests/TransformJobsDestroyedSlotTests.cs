using System;
using System.Reflection;
using Unbound.Runtime;
using Unity.Collections;
using Unity.Jobs;
using UnityEngine.Jobs;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Regression tests for <see cref="IJobParallelForTransform"/> scheduling when a
    /// <see cref="TransformAccessArray"/> contains destroyed or null transform slots:
    /// read-write <c>Schedule</c>/<c>ScheduleByRef</c> skip invalid slots without executing on them,
    /// whereas read-only <c>ScheduleReadOnly</c>/<c>RunReadOnly</c> visit every slot with
    /// <c>transform.isValid == false</c> for invalid entries (matching the Unity 6000.0.71f1 Editor).
    /// </summary>
    public sealed class TransformJobsDestroyedSlotTests : IDisposable
    {
        readonly FieldInfo m_MainThread = typeof(PlayerLoopDriver).GetField("s_MainThreadId", BindingFlags.Static | BindingFlags.NonPublic);
        readonly object m_PreviousMainThread;

        public TransformJobsDestroyedSlotTests()
        {
            m_PreviousMainThread = m_MainThread.GetValue(null);
            m_MainThread.SetValue(null, Environment.CurrentManagedThreadId);
        }

        public void Dispose()
        {
            m_MainThread.SetValue(null, m_PreviousMainThread);
        }

        struct WritePositionJob : IJobParallelForTransform
        {
            public NativeArray<int> Visited;
            public NativeArray<Vector3> ReadPos;

            public void Execute(int index, TransformAccess transform)
            {
                Visited[index] = Visited[index] + 1;
                // Deliberately dereference transform.position unconditionally in RW jobs:
                // Unity skips invalid slots in ScheduleParallelForTransform.
                var p = transform.position;
                ReadPos[index] = p;
                transform.position = p + new Vector3(1f, 0f, 0f);
            }
        }

        struct ReadOnlyValidityJob : IJobParallelForTransform
        {
            public NativeArray<int> Visited;
            public NativeArray<int> IsValid;
            public NativeArray<Vector3> ReadPos;

            public void Execute(int index, TransformAccess transform)
            {
                Visited[index] = Visited[index] + 1;
                IsValid[index] = transform.isValid ? 1 : 0;
                if (transform.isValid)
                    ReadPos[index] = transform.position;
            }
        }

        [Fact]
        public void WriteJobSkipsDestroyedMiddleSlotWhileReadOnlyVisitsWithIsValidFalse()
        {
            var g0 = new GameObject("G0");
            var g1 = new GameObject("G1");
            var g2 = new GameObject("G2");
            g0.transform.position = new Vector3(10f, 0f, 0f);
            g1.transform.position = new Vector3(20f, 0f, 0f);
            g2.transform.position = new Vector3(30f, 0f, 0f);

            var taa = new TransformAccessArray(new[] { g0.transform, g1.transform, g2.transform });
            var visited = new NativeArray<int>(3, Allocator.TempJob);
            var isValid = new NativeArray<int>(3, Allocator.TempJob);
            var readPos = new NativeArray<Vector3>(3, Allocator.TempJob);
            try
            {
                // Populate cached snapshot before destroying g1 to verify cache invalidation too.
                var warmup = new WritePositionJob { Visited = visited, ReadPos = readPos };
                warmup.Schedule(taa).Complete();
                Assert.Equal(new[] { 1, 1, 1 }, visited.ToArray());

                Object.DestroyImmediate(g1);
                Assert.Equal(3, taa.length);
                Assert.Null(taa[1]);

                for (int i = 0; i < 3; i++) { visited[i] = 0; readPos[i] = Vector3.zero; }
                var rwJob = new WritePositionJob { Visited = visited, ReadPos = readPos };
                rwJob.Schedule(taa).Complete();
                Assert.Equal(new[] { 1, 0, 1 }, visited.ToArray());
                Assert.Equal(11f, readPos[0].x);
                Assert.Equal(31f, readPos[2].x);
                Assert.Equal(12f, g0.transform.position.x);
                Assert.Equal(32f, g2.transform.position.x);

                // Control: ScheduleByRef also skips destroyed slot.
                for (int i = 0; i < 3; i++) visited[i] = 0;
                var rwByRef = new WritePositionJob { Visited = visited, ReadPos = readPos };
                rwByRef.ScheduleByRef(taa).Complete();
                Assert.Equal(new[] { 1, 0, 1 }, visited.ToArray());
                Assert.Equal(13f, g0.transform.position.x);
                Assert.Equal(33f, g2.transform.position.x);

                // Control: ReadOnly jobs still visit every slot with isValid == false on the destroyed entry.
                for (int i = 0; i < 3; i++) { visited[i] = 0; isValid[i] = -1; readPos[i] = Vector3.zero; }
                var roJob = new ReadOnlyValidityJob { Visited = visited, IsValid = isValid, ReadPos = readPos };
                roJob.ScheduleReadOnly(taa, 1).Complete();
                Assert.Equal(new[] { 1, 1, 1 }, visited.ToArray());
                Assert.Equal(new[] { 1, 0, 1 }, isValid.ToArray());
                Assert.Equal(13f, readPos[0].x);
                Assert.Equal(33f, readPos[2].x);

                for (int i = 0; i < 3; i++) { visited[i] = 0; isValid[i] = -1; }
                var runRo = new ReadOnlyValidityJob { Visited = visited, IsValid = isValid, ReadPos = readPos };
                runRo.RunReadOnly(taa);
                Assert.Equal(new[] { 1, 1, 1 }, visited.ToArray());
                Assert.Equal(new[] { 1, 0, 1 }, isValid.ToArray());
            }
            finally
            {
                visited.Dispose();
                isValid.Dispose();
                readPos.Dispose();
                taa.Dispose();
                Object.DestroyImmediate(g0);
                if (g1 != null) Object.DestroyImmediate(g1);
                Object.DestroyImmediate(g2);
            }
        }

        [Fact]
        public void WriteJobSkipsNullSlotsAllDestroyedArrayAndDestroyedChildInSharedHierarchy()
        {
            var g0 = new GameObject("N0");
            var g2 = new GameObject("N2");
            g0.transform.position = new Vector3(5f, 0f, 0f);
            g2.transform.position = new Vector3(15f, 0f, 0f);

            var taaNull = new TransformAccessArray(3);
            taaNull.Add(g0.transform);
            taaNull.Add((Transform)null);
            taaNull.Add(g2.transform);

            var g3 = new GameObject("D0");
            var g4 = new GameObject("D1");
            var taaAll = new TransformAccessArray(new[] { g3.transform, g4.transform });
            Object.DestroyImmediate(g3);
            Object.DestroyImmediate(g4);

            var parent = new GameObject("Parent");
            var child = new GameObject("Child");
            parent.transform.position = new Vector3(100f, 0f, 0f);
            child.transform.SetParent(parent.transform);
            child.transform.localPosition = new Vector3(5f, 0f, 0f);
            var taaHier = new TransformAccessArray(new[] { parent.transform, child.transform });
            Object.DestroyImmediate(child);

            var visited3 = new NativeArray<int>(3, Allocator.TempJob);
            var readPos3 = new NativeArray<Vector3>(3, Allocator.TempJob);
            var visited2 = new NativeArray<int>(2, Allocator.TempJob);
            var isValid2 = new NativeArray<int>(2, Allocator.TempJob);
            var readPos2 = new NativeArray<Vector3>(2, Allocator.TempJob);
            try
            {
                // Explicit null slot: skipped by RW write job.
                new WritePositionJob { Visited = visited3, ReadPos = readPos3 }.Schedule(taaNull).Complete();
                Assert.Equal(new[] { 1, 0, 1 }, visited3.ToArray());
                Assert.Equal(6f, g0.transform.position.x);
                Assert.Equal(16f, g2.transform.position.x);

                // All-destroyed array: RW executes zero times; RO visits both with isValid == false.
                new WritePositionJob { Visited = visited2, ReadPos = readPos2 }.Schedule(taaAll).Complete();
                Assert.Equal(new[] { 0, 0 }, visited2.ToArray());

                new ReadOnlyValidityJob { Visited = visited2, IsValid = isValid2, ReadPos = readPos2 }.ScheduleReadOnly(taaAll, 1).Complete();
                Assert.Equal(new[] { 1, 1 }, visited2.ToArray());
                Assert.Equal(new[] { 0, 0 }, isValid2.ToArray());

                // Shared hierarchy with destroyed child: RW executes only on surviving parent.
                visited2[0] = 0; visited2[1] = 0;
                new WritePositionJob { Visited = visited2, ReadPos = readPos2 }.Schedule(taaHier).Complete();
                Assert.Equal(new[] { 1, 0 }, visited2.ToArray());
                Assert.Equal(101f, parent.transform.position.x);
            }
            finally
            {
                visited3.Dispose();
                readPos3.Dispose();
                visited2.Dispose();
                isValid2.Dispose();
                readPos2.Dispose();
                taaNull.Dispose();
                taaAll.Dispose();
                taaHier.Dispose();
                Object.DestroyImmediate(parent);
                Object.DestroyImmediate(g0);
                Object.DestroyImmediate(g2);
            }
        }
    }
}
