#define ENABLE_UNITY_COLLECTIONS_CHECKS
using System;
using System.Reflection;
using System.Threading;
using Unbound.Runtime;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using Unity.Jobs;
using Unity.Jobs.LowLevel.Unsafe;
using UnityEngine.Jobs;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>The job system and its safety checks (tests/projects/jobs compares them with the Editor).</summary>
    public class JobsTests
    {
        struct WriteJob : IJob
        {
            public NativeArray<int> Data;

            public void Execute()
            {
                for (int i = 0; i < Data.Length; i++) Data[i] = i;
            }
        }

        struct SquareParallel : IJobParallelFor
        {
            public NativeArray<int> Data;

            public void Execute(int index) => Data[index] = index * index;
        }

        struct CountIndices : IJobParallelFor, IJobFor, IJobParallelForTransform
        {
            public NativeArray<int> Counts;
            public unsafe void Execute(int index) =>
                Interlocked.Increment(ref UnsafeUtility.ArrayElementAsRef<int>(Counts.GetUnsafePtr(), index));
            public void Execute(int index, TransformAccess transform) => Execute(index);
        }

        [Theory]
        [InlineData(int.MaxValue)]
        [InlineData(int.MaxValue - 1)]
        [InlineData(104)]
        [InlineData(4)]
        [InlineData(1)]
        [InlineData(0)]
        [InlineData(-1)]
        public void ParallelBatchSizesVisitEveryIndexOnce(int batch)
        {
            using var counts = new NativeArray<int>(4, Allocator.TempJob);
            var job = new CountIndices { Counts = counts };
            job.Schedule(4, batch).Complete();
            Assert.Equal(new[] { 1, 1, 1, 1 }, counts.ToArray());
            job.ScheduleParallel(4, batch, default).Complete();
            Assert.Equal(new[] { 2, 2, 2, 2 }, counts.ToArray());
            job.Schedule(0, batch).Complete();
            // Invalid negative lengths deliberately stay empty (see COMPATIBILITY_GAPS).
            job.Schedule(-1, batch).Complete();
            Assert.Equal(new[] { 2, 2, 2, 2 }, counts.ToArray());

            var objects = new[] { new GameObject(), new GameObject(), new GameObject(), new GameObject() };
            try
            {
                using var transforms = new TransformAccessArray(Array.ConvertAll(objects, go => go.transform));
                job.ScheduleReadOnly(transforms, batch).Complete();
                Assert.Equal(new[] { 3, 3, 3, 3 }, counts.ToArray());
            }
            finally { foreach (var go in objects) Object.DestroyImmediate(go); }
        }

        struct NoOpParallel : IJobParallelFor
        {
            public void Execute(int index) { }
        }

        [Fact]
        public unsafe void ParallelRangesCoverIntMaxWithoutWrappingTheLastClaim()
        {
            // Inspect the two claims directly without allocating or iterating a multi-GB array.
            const int batch = 1 << 30;
            var handle = new NoOpParallel().Schedule(int.MaxValue, batch);
            try
            {
                ref var ranges = ref *Unbound.Runtime.Jobs.JobSystem.RecordOf(handle).Ranges;
                Assert.True(JobsUtility.GetWorkStealingRange(ref ranges, 0, out int start, out int end));
                Assert.Equal((0, batch), (start, end));
                Assert.True(JobsUtility.GetWorkStealingRange(ref ranges, 0, out start, out end));
                Assert.Equal((batch, int.MaxValue), (start, end));
                Assert.False(JobsUtility.GetWorkStealingRange(ref ranges, 0, out _, out _));
            }
            finally { handle.Complete(); }
        }

        struct AddJob : IJob
        {
            public NativeArray<int> Data;
            public int Amount;

            public void Execute()
            {
                for (int i = 0; i < Data.Length; i++) Data[i] += Amount;
            }
        }

        struct ThreadIdParallel : IJobParallelFor
        {
            [NativeDisableParallelForRestriction] public NativeArray<int> Threads;
            public void Execute(int index) => Threads[index] = Environment.CurrentManagedThreadId;
        }

        struct ThreadIndexParallel : IJobParallelFor
        {
            [NativeDisableParallelForRestriction] public NativeArray<int> Indices;
            [NativeSetThreadIndex] public int ThreadIndex;
            public void Execute(int index) => Indices[index] = ThreadIndex;
        }

        struct RotateTransformJob : IJobParallelForTransform
        {
            public Quaternion Rotation;
            public void Execute(int index, TransformAccess transform) => transform.localRotation = Rotation;
        }

        [Fact]
        public void WorldRotationAssignmentWaitsForTheParentsQueuedTransformJob()
        {
            var mainThread = typeof(PlayerLoopDriver).GetField("s_MainThreadId", BindingFlags.Static | BindingFlags.NonPublic);
            var previousMainThread = mainThread.GetValue(null);
            mainThread.SetValue(null, Environment.CurrentManagedThreadId);
            var parent = new GameObject("parent");
            var child = new GameObject("child");
            var transforms = new TransformAccessArray(new[] { parent.transform });
            JobHandle handle = default;
            try
            {
                child.transform.SetParent(parent.transform, false);
                // Leave this job batched so the setter must complete it before reading the parent.
                handle = new RotateTransformJob { Rotation = Quaternion.Euler(0f, 0f, 90f) }.Schedule(transforms);
                child.transform.rotation = Quaternion.identity;
                handle.Complete();
                Assert.InRange((parent.transform.up - Vector3.left).magnitude, 0f, 1e-6f);
                Assert.InRange((child.transform.up - Vector3.up).magnitude, 0f, 1e-6f);
            }
            finally
            {
                handle.Complete();
                transforms.Dispose();
                Object.DestroyImmediate(child);
                Object.DestroyImmediate(parent);
                mainThread.SetValue(null, previousMainThread);
            }
        }

        /// <summary>An exception from a job's completion work is logged and the job still
        /// completes (before, it left the native callback and ended the process).</summary>
        [Fact]
        public void AThrowingCompletionCallbackIsLoggedAndTheJobStillCompletes()
        {
            var data = new NativeArray<int>(4, Allocator.TempJob);
            var logs = new System.Collections.Generic.List<(string Condition, LogType Type)>();
            Application.LogCallback capture = (condition, _, type) => { lock (logs) logs.Add((condition, type)); };
            Application.logMessageReceivedThreaded += capture;
            try
            {
                var handle = new WriteJob { Data = data }.Schedule();
                Unbound.Runtime.Jobs.JobSystem.RecordOf(handle).OnFinished = () => throw new InvalidOperationException("completion work failed");
                var dependent = new AddJob { Data = data, Amount = 1 }.Schedule(handle);
                dependent.Complete();
                Assert.Equal(4, data[3]);
                lock (logs) Assert.Contains(logs, l => l.Type == LogType.Exception && l.Condition.Contains("completion work failed"));
            }
            finally
            {
                Application.logMessageReceivedThreaded -= capture;
                data.Dispose();
            }
        }

        /// <summary>With JobWorkerCount 0 nothing but the completing thread runs the jobs.</summary>
        [Fact]
        public void WithoutWorkersCompleteRunsEveryParticipantOnTheCompletingThread()
        {
            int workers = JobsUtility.JobWorkerCount;
            var threads = new NativeArray<int>(256, Allocator.TempJob);
            try
            {
                JobsUtility.JobWorkerCount = 0;
                Assert.Equal(0, JobsUtility.JobWorkerCount);
                var handle = new ThreadIdParallel { Threads = threads }.Schedule(threads.Length, 1);
                JobHandle.ScheduleBatchedJobs();
                handle.Complete();
                foreach (int thread in threads) Assert.Equal(Environment.CurrentManagedThreadId, thread);
            }
            finally
            {
                JobsUtility.JobWorkerCount = workers;
                threads.Dispose();
            }
        }

        /// <summary>Jobs handed out while JobWorkerCount is 0 run on the workers once it is raised,
        /// without a Complete (before, they waited for one).</summary>
        [Fact]
        public void RaisingTheWorkerCountRunsJobsScheduledWithoutWorkers()
        {
            int workers = JobsUtility.JobWorkerCount;
            var data = new NativeArray<int>(64, Allocator.TempJob);
            try
            {
                JobsUtility.JobWorkerCount = 0;
                var handle = new SquareParallel { Data = data }.Schedule(data.Length, 4);
                JobHandle.ScheduleBatchedJobs();
                Assert.False(Unbound.Runtime.Jobs.JobSystem.HasRun(handle));
                JobsUtility.JobWorkerCount = JobsUtility.JobWorkerMaximumCount;
                var deadline = DateTime.UtcNow.AddSeconds(10);
                while (!Unbound.Runtime.Jobs.JobSystem.HasRun(handle) && DateTime.UtcNow < deadline) Thread.Sleep(1);
                Assert.True(Unbound.Runtime.Jobs.JobSystem.HasRun(handle));
                handle.Complete();
                Assert.Equal(63 * 63, data[63]);
            }
            finally
            {
                JobsUtility.JobWorkerCount = workers;
                data.Dispose();
            }
        }

        /// <summary>The counts come from the workers themselves (before, the managed side counted
        /// processors on its own, and worker indices could exceed ThreadIndexCount): every
        /// ThreadIndex stays within the current JobWorkerCount.</summary>
        [Fact]
        public void ThreadIndicesFollowTheWorkerCount()
        {
            Assert.Equal(Math.Max(1, Unbound.Runtime.Jobs.JobSystem.ProcessorCount - 1), JobsUtility.JobWorkerMaximumCount);
            Assert.Equal(JobsUtility.JobWorkerMaximumCount + 5, JobsUtility.ThreadIndexCount);
            int workers = JobsUtility.JobWorkerCount;
            var indices = new NativeArray<int>(512, Allocator.TempJob);
            try
            {
                foreach (int count in new[] { 1, JobsUtility.JobWorkerMaximumCount })
                {
                    JobsUtility.JobWorkerCount = count;
                    new ThreadIndexParallel { Indices = indices }.Schedule(indices.Length, 1).Complete();
                    foreach (int index in indices) Assert.InRange(index, 0, count);
                }
            }
            finally
            {
                JobsUtility.JobWorkerCount = workers;
                indices.Dispose();
            }
        }

        [Fact]
        public void ScheduledJobsRunWhenFlushedAndLockTheirContainersUntilCompleted()
        {
            var data = new NativeArray<int>(16, Allocator.TempJob);
            var handle = new WriteJob { Data = data }.Schedule();
            var read = Assert.Throws<InvalidOperationException>(() => data[0]);
            Assert.Contains("You must call JobHandle.Complete()", read.Message);
            var deadline = DateTime.UtcNow.AddSeconds(10);
            while (!handle.IsCompleted && DateTime.UtcNow < deadline) Thread.Sleep(1);
            Assert.True(handle.IsCompleted);
            Assert.Throws<InvalidOperationException>(() => data[0]);
            handle.Complete();
            Assert.Equal(15, data[15]);
            data.Dispose();
        }

        [Fact]
        public void ParallelForCoversEveryIndexAndChainsRunInOrder()
        {
            var data = new NativeArray<int>(1000, Allocator.TempJob);
            new SquareParallel { Data = data }.Schedule(data.Length, 7).Complete();
            Assert.Equal(999 * 999, data[999]);
            var a = new AddJob { Data = data, Amount = 1 }.Schedule();
            var b = new AddJob { Data = data, Amount = 2 }.Schedule(a);
            b.Complete();
            Assert.Equal(3, data[0]);
            Assert.True(a.IsCompleted);
            data.Dispose();
        }

        [Fact]
        public void ConflictingSchedulesAndDisposedContainersThrow()
        {
            var data = new NativeArray<int>(4, Allocator.TempJob);
            var first = new WriteJob { Data = data }.Schedule();
            var conflict = Assert.Throws<InvalidOperationException>(() => new WriteJob { Data = data }.Schedule());
            Assert.Contains("you must include", conflict.Message);
            new WriteJob { Data = data }.Schedule(first).Complete();
            data.Dispose();
            var disposed = Assert.Throws<InvalidOperationException>(() => new WriteJob { Data = data }.Schedule());
            Assert.Contains("has been deallocated. All containers must be valid when scheduling a job.", disposed.Message);
            Assert.Throws<ObjectDisposedException>(() => data[0]);
        }

        [Fact]
        public void TextAssetDataLivesUnderTheAssetsSafetyHandle()
        {
            var asset = new TextAsset("abcd");
            var data = asset.GetData<byte>();
            Assert.Equal((byte)'c', data[2]);
            Assert.Equal(1, asset.GetData<int>().Length);
            var misaligned = Assert.Throws<ArgumentException>(() => new TextAsset("abc").GetData<int>());
            Assert.Equal("Type passed to GetData can't capture the asset data. Data size is 3 which is not a multiple of type size 4", misaligned.Message);
            asset.MarkDestroyed();
            Assert.Throws<ObjectDisposedException>(() => data[0]);
        }

        struct EmptyJob : IJob
        {
            public void Execute() { }
        }

        struct ReadOnlyParallelForJob : IJobParallelFor
        {
            [ReadOnly] public NativeArray<int> Input;
            public NativeArray<int> Output;
            public void Execute(int index) => Output[index] = Input[index];
        }

        struct DeallocateParallelForJob : IJobParallelFor
        {
            [DeallocateOnJobCompletion] public NativeArray<int> Data;
            public void Execute(int index) => Data[index] = index;
        }

        struct UncheckedDeallocateParallelForJob : IJobParallelFor
        {
            [NativeDisableContainerSafetyRestriction]
            [DeallocateOnJobCompletion]
            public NativeArray<int> Data;
            public void Execute(int index) => Data[index] = index;
        }

        struct ManagedFieldParallelForJob : IJobParallelFor
        {
            public string ManagedRef;
            public void Execute(int index) { }
        }

        struct ReadOnlyForJob : IJobFor
        {
            [ReadOnly] public NativeArray<int> Input;
            public void Execute(int index) { _ = Input[index]; }
        }

        struct ReadOnlyTransformJob : IJobParallelForTransform
        {
            [ReadOnly] public NativeArray<int> Input;
            public void Execute(int index, TransformAccess transform) { _ = Input[index]; }
        }

        struct DeallocateTransformJob : IJobParallelForTransform
        {
            [DeallocateOnJobCompletion] public NativeArray<int> Data;
            public void Execute(int index, TransformAccess transform) { Data[index] = index; }
        }

        struct CheckDefaultDeallocateInsideJob : IJob
        {
            public NativeArray<int> Result;
            public void Execute()
            {
                try
                {
                    AtomicSafetyHandle.CheckDeallocateAndThrow(default);
                    Result[0] = 0;
                }
                catch (InvalidOperationException ex) when (ex.Message.Contains("may not be deallocated on a job"))
                {
                    Result[0] = 1;
                }
                try
                {
                    AtomicSafetyHandle.CheckGetSecondaryDataPointerAndThrow(default);
                    Result[1] = 0;
                }
                catch (ObjectDisposedException ex) when (ex.Message.Contains("has been deallocated"))
                {
                    Result[1] = 1;
                }
            }
        }

        [Fact]
        public void ZeroLengthParallelForWithoutDeallocateReturnsDependencyWithoutValidation()
        {
            var upstreamData = new NativeArray<int>(4, Allocator.TempJob);
            JobHandle upstream = default;
            try
            {
                upstream = new WriteJob { Data = upstreamData }.Schedule();

                // Default (unassigned) containers are ignored when arrayLength == 0 and no
                // [DeallocateOnJobCompletion] container is present; dependency is returned directly.
                var zero = new ReadOnlyParallelForJob().Schedule(0, 16, upstream);
                Assert.Equal(upstream, zero);

                // Control: a container locked by an unrelated unsynced writer does not fail safety
                // checks when arrayLength == 0, whereas arrayLength == 1 reports the dependency conflict.
                Assert.Equal(default, new ReadOnlyForJob { Input = upstreamData }.Schedule(0, default));
                var conflict = Assert.Throws<InvalidOperationException>(() =>
                    new ReadOnlyForJob { Input = upstreamData }.Schedule(1, default));
                Assert.Contains("you must include", conflict.Message);

                // Control: direct JobsUtility.ScheduleParallelFor with ScheduleMode.Run, length 0,
                // and a non-default dependency completes the dependency and returns default.
                unsafe
                {
                    var runJob = new ReadOnlyParallelForJob();
                    var runRefl = JobsUtility.CreateJobReflectionData(typeof(ReadOnlyParallelForJob),
                        new IJobParallelForExtensions.ParallelForJobStruct<ReadOnlyParallelForJob>.ExecuteJobFunction(
                            IJobParallelForExtensions.ParallelForJobStruct<ReadOnlyParallelForJob>.Execute));
                    var runParams = new JobsUtility.JobScheduleParameters(
                        UnsafeUtility.AddressOf(ref runJob), runRefl, upstream, ScheduleMode.Run);
                    var runHandle = JobsUtility.ScheduleParallelFor(ref runParams, 0, 16);
                    Assert.Equal(default, runHandle);
                    upstream = default;
                    Assert.Equal(3, upstreamData[3]);
                }

                // IJobFor single/parallel/run and IJobParallelFor.Run also early-out on length 0.
                var upstream2 = new WriteJob { Data = upstreamData }.Schedule();
                upstream = upstream2;
                Assert.Equal(upstream2, new ReadOnlyForJob().Schedule(0, upstream2));
                Assert.Equal(upstream2, new ReadOnlyForJob().ScheduleParallel(0, 16, upstream2));
                new ReadOnlyForJob().Run(0);
                new ReadOnlyParallelForJob().Run(0);

                // Control: layout errors (e.g., managed reference field) are skipped at length 0
                // without [DeallocateOnJobCompletion], and still thrown at length 1.
                Assert.Equal(upstream2, new ManagedFieldParallelForJob { ManagedRef = "x" }.Schedule(0, 16, upstream2));
                var layoutErr = Assert.Throws<InvalidOperationException>(() =>
                    new ManagedFieldParallelForJob { ManagedRef = "x" }.Schedule(1, 16, upstream2));
                Assert.Contains("not a value type", layoutErr.Message);

                upstream2.Complete();
                upstream = default;
                Assert.Equal(3, upstreamData[3]);

                // Controls: positive and negative lengths still validate containers and throw.
                var positive = Assert.Throws<InvalidOperationException>(() => new ReadOnlyParallelForJob().Schedule(1, 16));
                Assert.Contains("has not been assigned or constructed", positive.Message);
                var negative = Assert.Throws<InvalidOperationException>(() => new ReadOnlyParallelForJob().Schedule(-1, 16));
                Assert.Contains("has not been assigned or constructed", negative.Message);
            }
            finally
            {
                upstream.Complete();
                if (upstreamData.IsCreated) upstreamData.Dispose();
            }
        }

        [Fact]
        public void ZeroLengthParallelForWithDeallocateOnJobCompletionStillValidatesAndDeallocates()
        {
            // Control: [DeallocateOnJobCompletion] prevents the zero-length early-out so
            // invalid containers still throw and valid containers are still deallocated.
            var invalid = Assert.Throws<InvalidOperationException>(() => new DeallocateParallelForJob().Schedule(0, 16));
            Assert.Contains("has not been assigned or constructed", invalid.Message);

            var data = new NativeArray<int>(4, Allocator.TempJob);
            var handle = new DeallocateParallelForJob { Data = data }.Schedule(0, 16);
            Assert.NotEqual(default, handle);
            handle.Complete();
            Assert.Throws<ObjectDisposedException>(() => _ = data[0]);

            var runData = new NativeArray<int>(4, Allocator.TempJob);
            new DeallocateParallelForJob { Data = runData }.Run(0);
            Assert.Throws<ObjectDisposedException>(() => _ = runData[0]);

            // Control: [NativeDisableContainerSafetyRestriction] + [DeallocateOnJobCompletion]
            // still prevents the zero-length early-out and deallocates the container on completion.
            var uncheckedData = new NativeArray<int>(4, Allocator.TempJob);
            var uncheckedHandle = new UncheckedDeallocateParallelForJob { Data = uncheckedData }.Schedule(0, 16);
            Assert.NotEqual(default, uncheckedHandle);
            uncheckedHandle.Complete();
            Assert.Throws<ObjectDisposedException>(() => _ = uncheckedData[0]);
        }

        [Fact]
        public void ZeroLengthTransformJobsSkipValidationUnlessDeallocating()
        {
            var empty = new TransformAccessArray(0);
            var go = new GameObject("nonempty");
            var nonEmpty = new TransformAccessArray(new[] { go.transform });
            var upstreamData = new NativeArray<int>(2, Allocator.TempJob);
            JobHandle upstream = default;
            try
            {
                upstream = new WriteJob { Data = upstreamData }.Schedule();

                Assert.Equal(upstream, new ReadOnlyTransformJob().Schedule(empty, upstream));
                Assert.Equal(upstream, new ReadOnlyTransformJob().ScheduleReadOnly(empty, 16, upstream));
                new ReadOnlyTransformJob().RunReadOnly(empty);
                upstream.Complete();
                upstream = default;
                Assert.Equal(1, upstreamData[1]);

                // Control: non-empty TransformAccessArray validates containers and throws.
                var err = Assert.Throws<InvalidOperationException>(() => new ReadOnlyTransformJob().Schedule(nonEmpty));
                Assert.Contains("has not been assigned or constructed", err.Message);

                // Control: default and disposed TransformAccessArray fail before scheduling.
                Assert.Throws<NullReferenceException>(() => new ReadOnlyTransformJob().Schedule(default));
                var disposed = new TransformAccessArray(0);
                disposed.Dispose();
                Assert.Throws<ObjectDisposedException>(() => new ReadOnlyTransformJob().Schedule(disposed));

                // Control: [DeallocateOnJobCompletion] still validates and deallocates even when empty.
                Assert.Throws<InvalidOperationException>(() => new DeallocateTransformJob().Schedule(empty));
                var toFree = new NativeArray<int>(2, Allocator.TempJob);
                var freeHandle = new DeallocateTransformJob { Data = toFree }.Schedule(empty);
                Assert.NotEqual(default, freeHandle);
                freeHandle.Complete();
                Assert.Throws<ObjectDisposedException>(() => _ = toFree[0]);
            }
            finally
            {
                upstream.Complete();
                if (upstreamData.IsCreated) upstreamData.Dispose();
                empty.Dispose();
                nonEmpty.Dispose();
                Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void DefaultSafetyHandleDeallocateInsideJobThrowsInvalidOperationException()
        {
            var result = new NativeArray<int>(2, Allocator.TempJob);
            try
            {
                new CheckDefaultDeallocateInsideJob { Result = result }.Run();
                Assert.Equal(1, result[0]);
                Assert.Equal(1, result[1]);
            }
            finally
            {
                result.Dispose();
            }
        }

        [Fact]
        public void ReclaimFinishedRecordsFreesCompletedChainsWithoutBreakingUnsyncedSafety()
        {
            // Drain any prior finished records to get a clean baseline.
            Unbound.Runtime.Jobs.JobSystem.Flush();
            Unbound.Runtime.Jobs.JobSystem.ReclaimFinishedRecords();
            int baseline = Unbound.Runtime.Jobs.JobSystem.ActiveRecordCountForTests;

            // 1. Containerless job + CombineDependencies + NativeArray.Dispose(writeJob) chain:
            //    all should be reclaimed once finished without caller calling Complete().
            var arr = new NativeArray<int>(8, Allocator.Persistent);
            var hEmpty = new EmptyJob().Schedule();
            var hWrite = new WriteJob { Data = arr }.Schedule();
            var hCombined = JobHandle.CombineDependencies(hEmpty, hWrite);
            var hDispose = arr.Dispose(hCombined);
            Unbound.Runtime.Jobs.JobSystem.Flush();

            var deadline = DateTime.UtcNow.AddSeconds(10);
            while (!hDispose.IsCompleted && DateTime.UtcNow < deadline) Thread.Sleep(1);
            Assert.True(hDispose.IsCompleted);

            Unbound.Runtime.Jobs.JobSystem.ReclaimFinishedRecords();
            Assert.Equal(baseline, Unbound.Runtime.Jobs.JobSystem.ActiveRecordCountForTests);

            // 2. Control: an unsynced completed job that still guards a live NativeArray MUST NOT
            //    be reclaimed — reading the container must still throw until Complete() is called.
            var live = new NativeArray<int>(8, Allocator.TempJob);
            try
            {
                var hLive = new WriteJob { Data = live }.Schedule();
                Unbound.Runtime.Jobs.JobSystem.Flush();
                deadline = DateTime.UtcNow.AddSeconds(10);
                while (!hLive.IsCompleted && DateTime.UtcNow < deadline) Thread.Sleep(1);
                Assert.True(hLive.IsCompleted);

                Unbound.Runtime.Jobs.JobSystem.ReclaimFinishedRecords();
                Assert.True(Unbound.Runtime.Jobs.JobSystem.ActiveRecordCountForTests > baseline);
                Assert.Throws<InvalidOperationException>(() => live[0]);

                hLive.Complete();
                Assert.Equal(7, live[7]);
                Unbound.Runtime.Jobs.JobSystem.ReclaimFinishedRecords();
                Assert.Equal(baseline, Unbound.Runtime.Jobs.JobSystem.ActiveRecordCountForTests);
            }
            finally
            {
                if (live.IsCreated) live.Dispose();
            }
        }

        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, Pack = 1)]
        struct AotPackedStruct { public byte A; public long B; public byte C; }

        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential, Size = 32)]
        struct AotSizedStruct { public int A; }

        [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Explicit, Size = 24)]
        struct AotExplicitStruct { [System.Runtime.InteropServices.FieldOffset(4)] public int A; [System.Runtime.InteropServices.FieldOffset(12)] public byte B; }

        struct AotEmptyStruct { }
        struct AotSmall3Struct { public byte A, B, C; }
        struct AotNestedStruct { public byte X; public AotSmall3Struct S; public NativeArray<int> Arr; public long Y; }
        struct AotNullableStruct { public byte Tag; public int? MaybeCount; public double? MaybeScore; }

        [System.Runtime.CompilerServices.InlineArray(5)]
        struct AotInlineArray5 { private int _elem; }

        sealed class AotLayoutClass { public byte A; public long B; public string C; }

        struct AotJobData { public int Seed; public int Result; }
        delegate void AotExecuteDelegate(ref AotJobData data, IntPtr additional, IntPtr patch, ref JobRanges ranges, int jobIndex);
        delegate int AotNonVoidExecuteDelegate(ref AotJobData data, IntPtr additional, IntPtr patch, ref JobRanges ranges, int jobIndex);
        static void AotStaticJobExecute(ref AotJobData data, IntPtr additional, IntPtr patch, ref JobRanges ranges, int jobIndex)
        {
            data.Result = data.Seed + (int)additional + (int)patch + ranges.TotalIterationCount + jobIndex;
            ranges.TotalIterationCount += 10;
        }
        static int AotNonVoidStaticJobExecute(ref AotJobData data, IntPtr additional, IntPtr patch, ref JobRanges ranges, int jobIndex) => 42;
        struct AotOpenInstanceJobStruct
        {
            public int Seed;
            public void OpenExecute(IntPtr additional, IntPtr patch, ref JobRanges ranges, int jobIndex) { }
        }
        delegate void AotOpenInstanceDelegate(ref AotOpenInstanceJobStruct self, IntPtr additional, IntPtr patch, ref JobRanges ranges, int jobIndex);
        sealed class AotInstanceTarget
        {
            public void InstanceExecute(ref AotJobData data, IntPtr additional, IntPtr patch, ref JobRanges ranges, int jobIndex) { }
        }

        [Fact]
        public void NativeAotUnsafeUtilitySizeOfAndFieldOffsetsMatchCoreClr()
        {
            Assert.Equal(UnsafeUtility.SizeOf<bool>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(bool)));
            Assert.Equal(UnsafeUtility.SizeOf<int>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(int)));
            Assert.Equal(UnsafeUtility.SizeOf<decimal>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(decimal)));
            Assert.Equal(System.Runtime.CompilerServices.Unsafe.SizeOf<byte?>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(byte?)));
            Assert.Equal(System.Runtime.CompilerServices.Unsafe.SizeOf<int?>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(int?)));
            Assert.Equal(System.Runtime.CompilerServices.Unsafe.SizeOf<double?>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(double?)));
            Assert.Equal(UnsafeUtility.SizeOf<AotNullableStruct>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(AotNullableStruct)));
            Assert.Equal(UnsafeUtility.SizeOf<AotEmptyStruct>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(AotEmptyStruct)));
            Assert.Equal(UnsafeUtility.SizeOf<AotSmall3Struct>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(AotSmall3Struct)));
            Assert.Equal(UnsafeUtility.SizeOf<AotPackedStruct>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(AotPackedStruct)));
            Assert.Equal(UnsafeUtility.SizeOf<AotSizedStruct>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(AotSizedStruct)));
            Assert.Equal(UnsafeUtility.SizeOf<AotExplicitStruct>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(AotExplicitStruct)));
            Assert.Equal(UnsafeUtility.SizeOf<AotInlineArray5>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(AotInlineArray5)));
            Assert.Equal(UnsafeUtility.SizeOf<NativeArray<int>>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(NativeArray<int>)));
            Assert.Equal(UnsafeUtility.SizeOf<AotNestedStruct>(), UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(AotNestedStruct)));
            Assert.Equal(IntPtr.Size, UnsafeUtility.ComputeSizeOfNoDynamicCode(typeof(AotLayoutClass)));

            const System.Reflection.BindingFlags Flags =
                System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic;
            foreach (var type in new[] { typeof(NativeArray<int>), typeof(AotNestedStruct), typeof(AotPackedStruct), typeof(AotExplicitStruct), typeof(AotNullableStruct) })
            {
                foreach (var field in type.GetFields(Flags))
                    Assert.Equal(UnsafeUtility.GetFieldOffset(field), UnsafeUtility.ComputeFieldOffsetNoDynamicCode(field));
            }
            foreach (var field in typeof(AotLayoutClass).GetFields(Flags))
                Assert.Equal(UnsafeUtility.GetFieldOffset(field), IntPtr.Size + UnsafeUtility.ComputeFieldOffsetNoDynamicCode(field));
        }

        [Fact]
        public unsafe void NativeAotJobInvokerCallsStaticDelegateAndRejectsInstanceDelegate()
        {
            var invoker = Unbound.Runtime.Jobs.JobSystem.InvokerForNoDynamicCode(new AotExecuteDelegate(AotStaticJobExecute));
            var data = new AotJobData { Seed = 100 };
            var ranges = new JobRanges { TotalIterationCount = 7 };
            invoker(null, (IntPtr)(&data), (IntPtr)20, (IntPtr)3, (IntPtr)(&ranges), 5);
            Assert.Equal(135, data.Result);
            Assert.Equal(17, ranges.TotalIterationCount);

            var target = new AotInstanceTarget();
            Assert.Throws<NotSupportedException>(() =>
                Unbound.Runtime.Jobs.JobSystem.InvokerForNoDynamicCode(new AotExecuteDelegate(target.InstanceExecute)));
            var openInstance = (AotOpenInstanceDelegate)Delegate.CreateDelegate(
                typeof(AotOpenInstanceDelegate),
                typeof(AotOpenInstanceJobStruct).GetMethod(nameof(AotOpenInstanceJobStruct.OpenExecute))!);
            Assert.Throws<NotSupportedException>(() =>
                Unbound.Runtime.Jobs.JobSystem.InvokerForNoDynamicCode(openInstance));
            AotExecuteDelegate multicast = AotStaticJobExecute;
            multicast += AotStaticJobExecute;
            Assert.Throws<NotSupportedException>(() =>
                Unbound.Runtime.Jobs.JobSystem.InvokerForNoDynamicCode(multicast));
            Assert.Throws<InvalidOperationException>(() =>
                Unbound.Runtime.Jobs.JobSystem.InvokerForNoDynamicCode(new AotNonVoidExecuteDelegate(AotNonVoidStaticJobExecute)));
            Assert.Throws<InvalidOperationException>(() =>
                Unbound.Runtime.Jobs.JobSystem.InvokerForNoDynamicCode(new Action(() => { })));
        }

        sealed class GenericJobHost<T> where T : struct
        {
            public struct NestedDeallocJob : IJob
            {
                [DeallocateOnJobCompletion] public NativeArray<ushort> Masks;
                [DeallocateOnJobCompletion] public NativeArray<int> Indices;
                public T Tag;

                public void Execute()
                {
                    if (Masks.Length > 0) Masks[0] = 7;
                    if (Indices.Length > 0) Indices[0] = 42;
                }
            }
        }

        [Fact]
        public void GenericNestedJobDeallocatesMultipleContainersWithoutLeaking()
        {
            var prevMode = Unbound.Runtime.Allocation.LeakDetectionMode;
            Unbound.Runtime.Allocation.LeakDetectionMode = NativeLeakDetectionMode.Enabled;
            try
            {
                Unbound.Runtime.Allocation.CheckForLeaks(forgive: true);
                var layout = Unbound.Runtime.Jobs.JobLayout.For(typeof(GenericJobHost<int>.NestedDeallocJob));
                Assert.True(layout.HasDeallocateOnCompletion);
                Assert.Equal(2, layout.Containers.Count);
                foreach (var c in layout.Containers)
                {
                    Assert.True(c.DeallocateOnCompletion);
                    Assert.True(c.BufferOffset >= 0);
                    Assert.True(c.AllocatorOffset >= 0);
                    Assert.Single(c.Handles);
                }

                for (int i = 0; i < 8; i++)
                {
                    var job = new GenericJobHost<int>.NestedDeallocJob
                    {
                        Masks = new NativeArray<ushort>(128, Allocator.TempJob),
                        Indices = new NativeArray<int>(256, Allocator.TempJob),
                        Tag = i,
                    };
                    job.Schedule().Complete();
                }

                Assert.Equal(0, Unbound.Runtime.Allocation.CheckForLeaks(forgive: false));
            }
            finally
            {
                Unbound.Runtime.Allocation.LeakDetectionMode = prevMode;
            }
        }

        [NativeContainer]
        [NativeContainerSupportsDeallocateOnJobCompletion]
        unsafe struct ZeroHandleDeallocContainer
        {
            [NativeDisableUnsafePtrRestriction] internal void* m_Buffer;
            internal Allocator m_AllocatorLabel;
            internal int m_Length;

            public ZeroHandleDeallocContainer(int length, Allocator allocator)
            {
                m_Buffer = UnsafeUtility.Malloc(length * sizeof(int), 4, allocator);
                m_AllocatorLabel = allocator;
                m_Length = length;
            }
        }

        [NativeContainer]
        [NativeContainerSupportsDeallocateOnJobCompletion]
        unsafe struct TwoHandleDeallocContainer
        {
            [NativeDisableUnsafePtrRestriction] internal void* m_Buffer;
            internal Allocator m_AllocatorLabel;
            internal AtomicSafetyHandle m_Safety;
            internal AtomicSafetyHandle m_SecondarySafety;
            internal int m_Length;

            public TwoHandleDeallocContainer(int length, Allocator allocator)
            {
                m_Buffer = UnsafeUtility.Malloc(length * sizeof(int), 4, allocator);
                m_AllocatorLabel = allocator;
                m_Safety = AtomicSafetyHandle.Create();
                m_SecondarySafety = AtomicSafetyHandle.Create();
                m_Length = length;
            }

            public void ReleaseSafetyHandles()
            {
                AtomicSafetyHandle.Release(m_Safety);
                AtomicSafetyHandle.Release(m_SecondarySafety);
            }
        }

        struct ZeroHandleDeallocJob : IJob
        {
            [DeallocateOnJobCompletion] public ZeroHandleDeallocContainer Data;
            public unsafe void Execute()
            {
                if (Data.m_Length > 0) ((int*)Data.m_Buffer)[0] = 11;
            }
        }

        struct TwoHandleDeallocJob : IJob
        {
            [DeallocateOnJobCompletion] public TwoHandleDeallocContainer Data;
            public unsafe void Execute()
            {
                if (Data.m_Length > 0) ((int*)Data.m_Buffer)[0] = 22;
            }
        }

        [Fact]
        public void DeallocateOnJobCompletionHandlesZeroAndMultiHandleContainersOnceEach()
        {
            var prevMode = Unbound.Runtime.Allocation.LeakDetectionMode;
            Unbound.Runtime.Allocation.LeakDetectionMode = NativeLeakDetectionMode.Enabled;
            try
            {
                Unbound.Runtime.Allocation.CheckForLeaks(forgive: true);

                var zeroLayout = Unbound.Runtime.Jobs.JobLayout.For(typeof(ZeroHandleDeallocJob));
                Assert.True(zeroLayout.HasDeallocateOnCompletion);
                Assert.Single(zeroLayout.Containers);
                Assert.Empty(zeroLayout.Containers[0].Handles);

                var twoLayout = Unbound.Runtime.Jobs.JobLayout.For(typeof(TwoHandleDeallocJob));
                Assert.True(twoLayout.HasDeallocateOnCompletion);
                Assert.Single(twoLayout.Containers);
                Assert.Equal(2, twoLayout.Containers[0].Handles.Count);

                for (int i = 0; i < 4; i++)
                {
                    var zJob = new ZeroHandleDeallocJob
                    {
                        Data = new ZeroHandleDeallocContainer(32, Allocator.TempJob),
                    };
                    zJob.Schedule().Complete();

                    var two = new TwoHandleDeallocContainer(32, Allocator.TempJob);
                    var tJob = new TwoHandleDeallocJob { Data = two };
                    tJob.Schedule().Complete();
                    two.ReleaseSafetyHandles();
                }

                // Zero leaks and zero double-free crashes for both 0-handle and 2-handle containers.
                Assert.Equal(0, Unbound.Runtime.Allocation.CheckForLeaks(forgive: false));
            }
            finally
            {
                Unbound.Runtime.Allocation.LeakDetectionMode = prevMode;
            }
        }

        struct ReadWritePairJob : IJob
        {
            [ReadOnly] public NativeArray<int> Input;
            public NativeArray<int> Output;

            public void Execute()
            {
                Output[0] += Input[0];
            }
        }

        struct ReadOnlyCheckJob : IJob
        {
            [ReadOnly] public NativeArray<int> Data;
            public NativeArray<int> Out;

            public void Execute()
            {
                Out[0] += Data[0];
            }
        }

        /// <summary>Verifies deep linear job chains sharing containers exercise O(1) chain ancestry,
        /// batched sync, and still reject conflicting jobs scheduled off earlier chain nodes.</summary>
        [Fact]
        public void DeepSerialChainPreservesOrderingAndRejectsNonTailConflicts()
        {
            var a = new NativeArray<int>(4, Allocator.TempJob);
            var b = new NativeArray<int>(4, Allocator.TempJob);
            var c = new NativeArray<int>(4, Allocator.TempJob);
            JobHandle tail = default;
            try
            {
                a[0] = 1;
                b[0] = 0;
                c[0] = 0;
                JobHandle midHandle = default;
                const int ChainLen = 1200;
                for (int i = 0; i < ChainLen; i++)
                {
                    if ((i & 1) == 0)
                        tail = new ReadWritePairJob { Input = a, Output = b }.Schedule(tail);
                    else
                        tail = new ReadWritePairJob { Input = b, Output = c }.Schedule(tail);
                    if (i == 100) midHandle = tail;
                    if ((i % 17) == 16) JobHandle.ScheduleBatchedJobs();
                }

                // Control: scheduling a writer to `b` depending only on midHandle (not the latest writer on the chain) must still throw.
                Assert.Throws<InvalidOperationException>(() =>
                    new AddJob { Data = b, Amount = 1 }.Schedule(midHandle));
                // Control: scheduling a writer to `c` with no dependency must still throw.
                Assert.Throws<InvalidOperationException>(() =>
                    new AddJob { Data = c, Amount = 1 }.Schedule());

                tail.Complete();
                Assert.Equal(ChainLen / 2, b[0]);
                // c accumulates b[0] after each even step: sum_{k=1..600} k = 600 * 601 / 2 = 180300.
                Assert.Equal((ChainLen / 2) * (ChainLen / 2 + 1) / 2, c[0]);
                Assert.Equal(0, Unbound.Runtime.Jobs.JobSystem.ActiveRecordCountForTests);
            }
            finally
            {
                tail.Complete();
                a.Dispose();
                b.Dispose();
                c.Dispose();
            }
        }

        /// <summary>Verifies diamond CombineDependencies ancestry (cross-chain MarkAncestors fallback,
        /// WriterVerifiedBy caching, and conflict rejection when a branch is omitted).</summary>
        [Fact]
        public void DiamondCombineDependenciesVerifiesAncestryAndDetectsMissingBranch()
        {
            var shared = new NativeArray<int>(4, Allocator.TempJob);
            var out1 = new NativeArray<int>(4, Allocator.TempJob);
            var out2 = new NativeArray<int>(4, Allocator.TempJob);
            JobHandle finalHandle = default;
            try
            {
                shared[0] = 3;
                var rootWrite = new AddJob { Data = shared, Amount = 4 }.Schedule();
                var branch1 = new ReadOnlyCheckJob { Data = shared, Out = out1 }.Schedule(rootWrite);
                var branch2 = new ReadOnlyCheckJob { Data = shared, Out = out2 }.Schedule(rootWrite);

                // Control: depending on only branch1 cannot write `shared` because branch2 also reads it.
                Assert.Throws<InvalidOperationException>(() =>
                    new AddJob { Data = shared, Amount = 1 }.Schedule(branch1));

                var joined = JobHandle.CombineDependencies(branch1, branch2);
                // Chain after CombineDependencies must verify across the diamond back to rootWrite/branches.
                var post1 = new ReadOnlyCheckJob { Data = shared, Out = out1 }.Schedule(joined);
                var post2 = new AddJob { Data = shared, Amount = 5 }.Schedule(post1);
                var post3 = new ReadOnlyCheckJob { Data = shared, Out = out2 }.Schedule(post2);
                finalHandle = post3;
                finalHandle.Complete();

                Assert.Equal(14, out1[0]); // 7 + 7
                Assert.Equal(19, out2[0]); // 7 + 12
                Assert.Equal(12, shared[0]);
            }
            finally
            {
                finalHandle.Complete();
                shared.Dispose();
                out1.Dispose();
                out2.Dispose();
            }
        }

        /// <summary>Steady-state scheduling and completion of pooled jobs must not allocate per job.</summary>
        [Fact]
        public void SteadyStateJobScheduleAndCompleteAllocatesZeroManagedBytes()
        {
            var mainThread = typeof(PlayerLoopDriver).GetField("s_MainThreadId", BindingFlags.Static | BindingFlags.NonPublic);
            var previousMainThread = mainThread.GetValue(null);
            mainThread.SetValue(null, Environment.CurrentManagedThreadId);
            var a = new NativeArray<int>(16, Allocator.TempJob);
            var b = new NativeArray<int>(16, Allocator.TempJob);
            try
            {
                void RunBurst()
                {
                    JobHandle dep = default;
                    for (int i = 0; i < 64; i++)
                    {
                        dep = new ReadWritePairJob { Input = a, Output = b }.Schedule(dep);
                        if ((i & 15) == 15) JobHandle.ScheduleBatchedJobs();
                    }
                    dep.Complete();
                }

                // Warm up pools and JIT.
                for (int w = 0; w < 3; w++) RunBurst();

                long before = GC.GetAllocatedBytesForCurrentThread();
                for (int iter = 0; iter < 5; iter++) RunBurst();
                long allocated = GC.GetAllocatedBytesForCurrentThread() - before;

                // 320 scheduled+completed jobs on main thread must allocate 0 bytes in steady state.
                Assert.Equal(0L, allocated);
            }
            finally
            {
                a.Dispose();
                b.Dispose();
                mainThread.SetValue(null, previousMainThread);
            }
        }

        [NativeContainer]
        struct SecondaryVersionContainer : IDisposable
        {
            internal AtomicSafetyHandle m_Safety;

            public static SecondaryVersionContainer Create()
            {
                var c = new SecondaryVersionContainer
                {
                    m_Safety = AtomicSafetyHandle.Create(),
                };
                return c;
            }

            public AtomicSafetyHandle CreateSecondaryView()
            {
                var h = m_Safety;
                AtomicSafetyHandle.UseSecondaryVersion(ref h);
                return h;
            }

            public void Dispose()
            {
                AtomicSafetyHandle.CheckDeallocateAndThrow(m_Safety);
                AtomicSafetyHandle.Release(m_Safety);
            }
        }

        struct TouchSecondaryContainerJob : IJob
        {
            public SecondaryVersionContainer Container;
            public bool Bump;

            public void Execute()
            {
                if (Bump) AtomicSafetyHandle.CheckWriteAndBumpSecondaryVersion(Container.m_Safety);
                else AtomicSafetyHandle.CheckWriteAndThrow(Container.m_Safety);
            }
        }

        /// <summary>Verifies concurrent Complete() across a diamond dependency DAG never deadlocks
        /// and never exposes a dependent job as synced while an upstream dependency is still unsynced.</summary>
        [Fact]
        public void ConcurrentCompleteOnSharedDiamondDependenciesPreservesSafetyAndNeverDeadlocks()
        {
            var a = new NativeArray<int>(4, Allocator.TempJob);
            var b = new NativeArray<int>(4, Allocator.TempJob);
            var c = new NativeArray<int>(4, Allocator.TempJob);
            try
            {
                using var barrier = new Barrier(3);
                for (int iter = 0; iter < 150; iter++)
                {
                    a[0] = iter;
                    b[0] = 0;
                    c[0] = 0;
                    var hRoot = new AddJob { Data = a, Amount = 1 }.Schedule();
                    var hA = new AddJob { Data = a, Amount = 2 }.Schedule(hRoot);
                    var hB = new ReadWritePairJob { Input = a, Output = b }.Schedule(hA);
                    var hAB = JobHandle.CombineDependencies(hA, hB);
                    var hC = new ReadWritePairJob { Input = b, Output = c }.Schedule(hAB);
                    JobHandle.ScheduleBatchedJobs();

                    Exception errB = null, errC = null;
                    int expectedA = iter + 3;
                    var tB = new Thread(() =>
                    {
                        try
                        {
                            barrier.SignalAndWait();
                            hB.Complete();
                            // Immediately after Complete(hB), upstream `a` must already be unlocked and synced.
                            if (a[0] != expectedA) throw new InvalidOperationException($"hB saw stale a[0]={a[0]} != {expectedA}");
                            if (b[0] != expectedA) throw new InvalidOperationException($"hB saw stale b[0]={b[0]} != {expectedA}");
                        }
                        catch (Exception ex) { errB = ex; }
                    });
                    var tC = new Thread(() =>
                    {
                        try
                        {
                            barrier.SignalAndWait();
                            hC.Complete();
                            if (a[0] != expectedA) throw new InvalidOperationException($"hC saw stale a[0]={a[0]} != {expectedA}");
                            if (c[0] != expectedA) throw new InvalidOperationException($"hC saw stale c[0]={c[0]} != {expectedA}");
                        }
                        catch (Exception ex) { errC = ex; }
                    });
                    tB.Start();
                    tC.Start();
                    barrier.SignalAndWait();
                    hA.Complete();
                    Assert.Equal(expectedA, a[0]);

                    Assert.True(tB.Join(TimeSpan.FromSeconds(10)), "Concurrent diamond Complete(hB) deadlocked");
                    Assert.True(tC.Join(TimeSpan.FromSeconds(10)), "Concurrent diamond Complete(hC) deadlocked");
                    Assert.Null(errB);
                    Assert.Null(errC);
                }
                Assert.Equal(0, Unbound.Runtime.Jobs.JobSystem.ActiveRecordCountForTests);
            }
            finally
            {
                a.Dispose();
                b.Dispose();
                c.Dispose();
            }
        }

        /// <summary>Verifies JobsSyncedBatch only unlocks jobs belonging to its own batch and never
        /// unlocks a concurrently syncing job before its shadow secondary-version bumps propagate.</summary>
        [Fact]
        public void ConcurrentSyncBatchDoesNotUnlockConcurrentWriterBeforeSecondaryVersionPropagates()
        {
            var dummy = new NativeArray<int>(1, Allocator.TempJob);
            try
            {
                using var barrier = new Barrier(2);
                for (int iter = 0; iter < 150; iter++)
                {
                    var container = SecondaryVersionContainer.Create();
                    try
                    {
                        var staleView = container.CreateSecondaryView();
                        // Give hA a dependency so Complete(hA) runs Sync() -> Safety.JobsSyncedBatch.
                        var hRoot = new AddJob { Data = dummy, Amount = 1 }.Schedule();
                        var hA = new TouchSecondaryContainerJob { Container = container, Bump = false }.Schedule(hRoot);
                        var hC = new TouchSecondaryContainerJob { Container = container, Bump = true }.Schedule(hA);
                        JobHandle.ScheduleBatchedJobs();

                        Exception probeErr = null;
                        int done = 0;
                        var tProbe = new Thread(() =>
                        {
                            while (Volatile.Read(ref done) == 0)
                            {
                                try
                                {
                                    // Must NEVER pass: either hC is still writing (locked) or hC synced
                                    // and bumped the secondary version (staleView invalidated).
                                    AtomicSafetyHandle.CheckReadAndThrow(staleView);
                                    probeErr = new InvalidOperationException("staleView passed CheckReadAndThrow before secondary version bump propagated!");
                                    return;
                                }
                                catch (InvalidOperationException) { }
                            }
                        });
                        Exception errC = null;
                        var tC = new Thread(() =>
                        {
                            try
                            {
                                barrier.SignalAndWait();
                                hC.Complete();
                            }
                            catch (Exception ex) { errC = ex; }
                        });
                        tProbe.Start();
                        tC.Start();
                        barrier.SignalAndWait();
                        hA.Complete();
                        Assert.True(tC.Join(TimeSpan.FromSeconds(10)), "Concurrent Complete(hC) deadlocked");
                        Volatile.Write(ref done, 1);
                        Assert.True(tProbe.Join(TimeSpan.FromSeconds(10)));
                        Assert.Null(errC);
                        Assert.Null(probeErr);

                        // Primary handle is valid after hC completes; stale secondary view must throw.
                        AtomicSafetyHandle.CheckReadAndThrow(container.m_Safety);
                        Assert.ThrowsAny<Exception>(() => AtomicSafetyHandle.CheckReadAndThrow(staleView));
                    }
                    finally
                    {
                        container.Dispose();
                    }
                }
            }
            finally
            {
                dummy.Dispose();
            }
        }

        /// <summary>Verifies concurrent scheduling on a shared dependency chain always publishes
        /// ChainId/ChainDepth before registering safety uses so conflicting schedules are never missed.</summary>
        [Fact]
        public void ConcurrentScheduleOnSharedDependencyChainAlwaysDetectsConflicts()
        {
            var a = new NativeArray<int>(4, Allocator.TempJob);
            var outBuf = new NativeArray<int>(4, Allocator.TempJob);
            try
            {
                using var barrier = new Barrier(2);
                for (int iter = 0; iter < 150; iter++)
                {
                    var h0 = new AddJob { Data = a, Amount = 1 }.Schedule();
                    var h1 = new AddJob { Data = a, Amount = 1 }.Schedule(h0);
                    var h2 = new AddJob { Data = a, Amount = 1 }.Schedule(h1);
                    var h3 = new AddJob { Data = a, Amount = 1 }.Schedule(h2);

                    bool conflictCaught = false;
                    Exception errConflictThread = null;
                    JobHandle rogue = default;
                    var tConflict = new Thread(() =>
                    {
                        try
                        {
                            barrier.SignalAndWait();
                            // Must ALWAYS conflict with h3 (and/or reader B) since h0 is an ancestor, not h3.
                            rogue = new AddJob { Data = a, Amount = 1 }.Schedule(h0);
                        }
                        catch (InvalidOperationException)
                        {
                            conflictCaught = true;
                        }
                        catch (Exception ex)
                        {
                            errConflictThread = ex;
                        }
                    });
                    tConflict.Start();
                    barrier.SignalAndWait();
                    var hRead = new ReadOnlyCheckJob { Data = a, Out = outBuf }.Schedule(h3);
                    Assert.True(tConflict.Join(TimeSpan.FromSeconds(10)));
                    hRead.Complete();
                    rogue.Complete();

                    Assert.Null(errConflictThread);
                    Assert.True(conflictCaught, $"Iteration {iter}: conflicting schedule off ancestor h0 was not rejected!");
                }
            }
            finally
            {
                a.Dispose();
                outBuf.Dispose();
            }
        }

        [Fact]
        public void CombineDependenciesPreservesOrderAndHandlesEdgeCasesAndDiamondDag()
        {
            var arrA = new NativeArray<int>(4, Allocator.TempJob);
            var arrB = new NativeArray<int>(4, Allocator.TempJob);
            var arrC = new NativeArray<int>(4, Allocator.TempJob);
            var arrD = new NativeArray<int>(4, Allocator.TempJob);
            var handles = new NativeArray<JobHandle>(14, Allocator.TempJob);
            try
            {
                // Completed & released job whose slot will be reused.
                var released = new EmptyJob().Schedule();
                released.Complete();
                var reused = new WriteJob { Data = arrD }.Schedule();
                Assert.NotEqual(released, reused);

                // Completed (synced) job.
                var done = new EmptyJob().Schedule();
                done.Complete();

                var hA = new WriteJob { Data = arrA }.Schedule();
                var hB = new WriteJob { Data = arrB }.Schedule();
                var hC = new WriteJob { Data = arrC }.Schedule();

                handles[0] = default;
                handles[1] = released;
                handles[2] = done;
                handles[3] = hC;
                handles[4] = hA;
                handles[5] = hC;
                handles[6] = reused;
                handles[7] = hB;
                handles[8] = hA;
                handles[9] = default;
                handles[10] = reused;
                handles[11] = hB;
                handles[12] = released;
                handles[13] = done;

                var combined = JobHandle.CombineDependencies(handles);
                Assert.Equal((uint)released.jobGroup, (uint)reused.jobGroup);
                Assert.NotEqual(released.jobGroup, reused.jobGroup);
                var rec = Unbound.Runtime.Jobs.JobSystem.RecordOf(combined);
                Assert.NotNull(rec);
                Assert.Equal(4, rec.Dependencies.Count);
                Assert.Equal(hC.jobGroup, rec.Dependencies[0].Id);
                Assert.Equal(hA.jobGroup, rec.Dependencies[1].Id);
                Assert.Equal(reused.jobGroup, rec.Dependencies[2].Id);
                Assert.Equal(hB.jobGroup, rec.Dependencies[3].Id);

                // Diamond DAG + deep chain + wraparound-reset control:
                // First stamp live records `left` and `right` with stamp `1`, then jump the counter
                // to `uint.MaxValue` so the next combine wraps `uint.MaxValue -> 0 -> 1`. Without
                // clearing live records' CombineVisitStamp on wraparound, `left` and `right` would
                // be dropped from `finalHandle`.
                var left = new AddJob { Data = arrA, Amount = 10 }.Schedule(combined);
                var right = new AddJob { Data = arrB, Amount = 20 }.Schedule(combined);
                Unbound.Runtime.Jobs.JobSystem.SetCombineVisitStampForTests(0);
                var diamond = JobHandle.CombineDependencies(left, right);
                var chain = diamond;
                for (int i = 0; i < 64; i++)
                    chain = new EmptyJob().Schedule(chain);
                Unbound.Runtime.Jobs.JobSystem.SetCombineVisitStampForTests(uint.MaxValue);
                var wrappedHandles = new NativeArray<JobHandle>(4, Allocator.TempJob);
                try
                {
                    wrappedHandles[0] = chain;
                    wrappedHandles[1] = left;
                    wrappedHandles[2] = chain;
                    wrappedHandles[3] = right;
                    var finalHandle = JobHandle.CombineDependencies(wrappedHandles);
                    var finalRec = Unbound.Runtime.Jobs.JobSystem.RecordOf(finalHandle);
                    Assert.NotNull(finalRec);
                    Assert.Equal(3, finalRec.Dependencies.Count);
                    Assert.Equal(chain.jobGroup, finalRec.Dependencies[0].Id);
                    Assert.Equal(left.jobGroup, finalRec.Dependencies[1].Id);
                    Assert.Equal(right.jobGroup, finalRec.Dependencies[2].Id);
                    finalHandle.Complete();
                }
                finally
                {
                    wrappedHandles.Dispose();
                }

                Assert.Equal(13, arrA[3]);
                Assert.Equal(23, arrB[3]);
                Assert.Equal(3, arrC[3]);
                Assert.Equal(3, arrD[3]);
            }
            finally
            {
                handles.Dispose();
                arrA.Dispose();
                arrB.Dispose();
                arrC.Dispose();
                arrD.Dispose();
            }
        }

        [Fact]
        public void CombineDependenciesScalesLinearlyAndAllocatesZeroInSteadyState()
        {
            var counts = new[] { 64, 256, 1024, 8192 };
            double t256Ms = 0;
            double t8192Ms = 0;

            foreach (int n in counts)
            {
                var handles = new NativeArray<JobHandle>(n + 16, Allocator.TempJob);
                try
                {
                    // Warmup pass: populate record pools, t_CombineScratch, t_CombineIdScratch,
                    // and the large combine-record pool.
                    for (int i = 0; i < n; i++) handles[i] = new EmptyJob().Schedule();
                    for (int i = 0; i < 16; i++) handles[n + i] = handles[i % n];
                    var warm = JobHandle.CombineDependencies(handles);
                    warm.Complete();

                    // Steady-state measurement: schedule n jobs, then measure CombineDependencies alone
                    // for both wall time and exact managed allocations.
                    for (int i = 0; i < n; i++) handles[i] = new EmptyJob().Schedule();
                    for (int i = 0; i < 16; i++) handles[n + i] = handles[i % n];

                    long allocBefore = GC.GetAllocatedBytesForCurrentThread();
                    long t0 = System.Diagnostics.Stopwatch.GetTimestamp();
                    var combined = JobHandle.CombineDependencies(handles);
                    long t1 = System.Diagnostics.Stopwatch.GetTimestamp();
                    long allocAfter = GC.GetAllocatedBytesForCurrentThread();
                    long allocBytes = allocAfter - allocBefore;
                    double elapsedMs = (t1 - t0) * 1000.0 / System.Diagnostics.Stopwatch.Frequency;

                    var rec = Unbound.Runtime.Jobs.JobSystem.RecordOf(combined);
                    Assert.NotNull(rec);
                    Assert.Equal(n, rec.Dependencies.Count);

                    combined.Complete();

                    Assert.Equal(0L, allocBytes);
                    if (n == 256) t256Ms = elapsedMs;
                    if (n == 8192) t8192Ms = elapsedMs;
                }
                finally
                {
                    handles.Dispose();
                }
            }

            Assert.True(
                t8192Ms < 15.0,
                $"CombineDependencies(8192) took {t8192Ms:F3} ms (t256={t256Ms:F3} ms); expected O(N) < 15 ms");
        }
    }
}
